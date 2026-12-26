//! A gateway for the tests, behind a connection a test can break.
//!
//! It keeps what it is sent and charges as the real one does: storage when a file
//! arrives, once for the same bytes; the rest when a record is published, once for the
//! same bytes and only under a quote that is good.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cardanowall::client::{ClientResponse, ClientTransport, Clock, RequestBody, ResponseHeaders};
use cardanowall::verifier::fetch::{HttpMethod, OutboundError};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::gate::GatedClient;

/// How much of a file a session takes at once.
pub(super) const CHUNK: usize = 16 * 1024;
/// What publishing a record costs, without what is stored for it.
pub(super) const PUBLISH_COSTS: u64 = 250_000;
/// What storing a file costs.
pub(super) const STORAGE_COSTS: u64 = 30_000;

struct Session {
    sha256: String,
    total: usize,
    received: BTreeSet<usize>,
    chunks: BTreeMap<usize, Vec<u8>>,
}

/// What stands between the app and the gateway for one request.
pub(super) enum Obstacle {
    /// The request does not arrive.
    NoConnection,
    /// The request arrives, and the answer does not.
    NoAnswer,
    /// The request arrives, and the answer is about a file of another length.
    WrongReceipt,
    /// The device refuses to send it.
    NotSent,
    Refusal(u16, &'static str),
}

type Obstacles = Box<dyn FnMut(usize, &str) -> Option<Obstacle> + Send>;

/// A record the gateway has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Record {
    pub(super) id: String,
    pub(super) cbor: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Gateway {
    sessions: Mutex<BTreeMap<String, Session>>,
    /// Every request that was made, the ones that did not get through included.
    requests: Mutex<Vec<String>>,
    /// Asked before every request with the number of requests so far.
    obstacle: Mutex<Option<Obstacles>>,
    /// The content it has, by its SHA-256.
    stored: Mutex<BTreeMap<String, Vec<u8>>>,
    /// When its quotes end, in Unix seconds.
    pub(super) quotes_end: Mutex<Option<u64>>,
    /// The quotes nothing was published under yet, with the price of each.
    quotes: Mutex<BTreeMap<String, u64>>,
    records: Mutex<Vec<Record>>,
    /// Everything that was charged.
    pub(super) charges: Mutex<Vec<u64>>,
    /// How much more than [`PUBLISH_COSTS`] a publish costs now.
    pub(super) dearer_by: Mutex<u64>,
    /// The status of a record in the answer to a publish.
    pub(super) status: Mutex<Option<&'static str>>,
}

impl Gateway {
    pub(super) fn with(
        obstacle: impl FnMut(usize, &str) -> Option<Obstacle> + Send + 'static,
    ) -> Arc<Self> {
        let gateway = Arc::new(Self::default());
        gateway.obstruct(obstacle);
        gateway
    }

    pub(super) fn obstruct(
        &self,
        obstacle: impl FnMut(usize, &str) -> Option<Obstacle> + Send + 'static,
    ) {
        *self.obstacle.lock().unwrap() = Some(Box::new(obstacle));
    }

    pub(super) fn clear_the_way(&self) {
        *self.obstacle.lock().unwrap() = None;
    }

    /// How many requests began with `start`, as `METHOD path`.
    pub(super) fn requests(&self, start: &str) -> usize {
        self.all_requests()
            .iter()
            .filter(|request| request.starts_with(start))
            .count()
    }

    pub(super) fn all_requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }

    pub(super) fn open_sessions(&self) -> Vec<String> {
        self.sessions.lock().unwrap().keys().cloned().collect()
    }

    pub(super) fn forget_sessions(&self) {
        self.sessions.lock().unwrap().clear();
    }

    /// The records it has, in the order they came.
    pub(super) fn records(&self) -> Vec<Record> {
        self.records.lock().unwrap().clone()
    }

    /// No quote it gave is good any more.
    pub(super) fn end_quotes(&self) {
        self.quotes.lock().unwrap().clear();
    }

    /// Everything it stored.
    pub(super) fn stored(&self) -> Vec<Vec<u8>> {
        self.stored.lock().unwrap().values().cloned().collect()
    }

    pub(super) fn charged(&self) -> u64 {
        self.charges.lock().unwrap().iter().sum()
    }

    /// Where it stores the content with this SHA-256.
    pub(super) fn uri(sha256: &str) -> String {
        let id = Sha256::digest(sha256.as_bytes());
        let mut encoded = String::new();
        const DIGITS: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut bits = 0_u32;
        let mut held = 0;
        for byte in id {
            bits = (bits << 8) | u32::from(byte);
            held += 8;
            while held >= 6 {
                held -= 6;
                encoded.push(char::from(DIGITS[(bits >> held) as usize & 63]));
            }
        }
        encoded.push(char::from(DIGITS[(bits << (6 - held)) as usize & 63]));
        format!("ar://{encoded}")
    }

    /// Store a content and return what was charged for it.
    /// Store the content, and say what that costs. `None` if it is stored already.
    fn store(&self, sha256: &str, content: Vec<u8>) -> Option<u64> {
        let is_new = self
            .stored
            .lock()
            .unwrap()
            .insert(sha256.to_string(), content)
            .is_none();
        is_new.then(|| {
            self.charges.lock().unwrap().push(STORAGE_COSTS);
            STORAGE_COSTS
        })
    }

    fn answer(status: u16, body: &Value) -> ClientResponse {
        ClientResponse {
            status,
            body: serde_json::to_vec(body).unwrap(),
            headers: ResponseHeaders::default(),
        }
    }

    fn refusal(status: u16, code: &str) -> ClientResponse {
        Self::answer(
            status,
            &json!({ "type": "about:blank", "title": code, "status": status, "code": code }),
        )
    }

    fn state_of(id: &str, session: &Session) -> Value {
        json!({
            "session_id": id,
            "state": "open",
            "sha256": session.sha256,
            "total_bytes": session.total,
            "chunk_bytes": CHUNK,
            "chunk_count": session.total.div_ceil(CHUNK),
            "received": session.received,
        })
    }

    fn quote(&self, asked: &Value) -> ClientResponse {
        // The sizes are listed only from the second file on.
        let files = match asked["file_sizes"].as_array() {
            Some(sizes) => sizes.len() as u64,
            None => u64::from(asked["file_bytes_total"].as_u64().unwrap() > 0),
        };
        let publish = PUBLISH_COSTS + *self.dearer_by.lock().unwrap();
        let storage = files * STORAGE_COSTS;
        let mut quotes = self.quotes.lock().unwrap();
        let id = format!("quote-{}", self.requests.lock().unwrap().len());
        quotes.insert(id.clone(), publish);
        Self::answer(
            200,
            &json!({
                "quote_id": id,
                "amount": (publish + storage).to_string(),
                "currency": "USD",
                "usd_micros": (publish + storage).to_string(),
                "expires_at": crate::vault::format_iso8601(
                    self.quotes_end.lock().unwrap().unwrap_or_default(),
                ),
                "breakdown": {
                    "network_usd_micros": "200000",
                    "service_usd_micros": (publish - 200_000).to_string(),
                    "storage_usd_micros": storage.to_string(),
                },
            }),
        )
    }

    fn publish(&self, asked: &Value) -> ClientResponse {
        let cbor = cardanowall::hex::decode(asked["record"].as_str().unwrap()).unwrap();
        let mut records = self.records.lock().unwrap();
        let known = records.iter().find(|record| record.cbor == cbor).cloned();
        let (http_status, record) = match known {
            Some(record) => (200, record),
            None => {
                let quote = asked["quote_id"].as_str().unwrap();
                let Some(costs) = self.quotes.lock().unwrap().remove(quote) else {
                    return if quote.starts_with("quote-") {
                        Self::refusal(410, "quote-expired")
                    } else {
                        Self::refusal(404, "quote-not-found")
                    };
                };
                self.charges.lock().unwrap().push(costs);
                let id = format!("poe_{}", records.len());
                records.push(Record { id, cbor });
                (202, records.last().unwrap().clone())
            }
        };
        Self::answer(
            http_status,
            &json!({
                "id": record.id,
                "tx_hash": null,
                "status": self.status.lock().unwrap().unwrap_or("submitting"),
                "balance_after_usd_micros": "9876543",
            }),
        )
    }

    fn serve(&self, request: &str, body: &RequestBody<'_>) -> ClientResponse {
        let path: Vec<&str> = request.split('/').collect();
        let json = || match body {
            RequestBody::Json(json) => serde_json::from_str::<Value>(json).unwrap(),
            _ => panic!("{request} has no JSON"),
        };
        match path.as_slice() {
            ["POST quote"] => return self.quote(&json()),
            ["POST publish"] => return self.publish(&json()),
            _ => {}
        }
        let mut sessions = self.sessions.lock().unwrap();
        match (path.as_slice(), body) {
            (["POST uploads"], RequestBody::Multipart(fields)) => {
                let file = fields.iter().find(|field| field.filename.is_some());
                let content = file.expect("a file is sent").value.to_vec();
                let sha256 = cardanowall::hex::encode(&Sha256::digest(&content));
                let bytes = content.len();
                let mut stored = json!({
                    "idx": 0, "ok": true, "uri": Self::uri(&sha256), "sha256": sha256,
                    "bytes": bytes,
                });
                // It does not say so when it had the file already.
                if let Some(charged) = self.store(&sha256, content) {
                    stored["charged_usd_micros"] = json!(charged);
                }
                Self::answer(200, &json!({ "uploads": [stored] }))
            }
            (["POST uploads", "sessions"], _) => {
                let asked = json();
                let id = format!("session-{}", self.requests.lock().unwrap().len());
                let session = Session {
                    sha256: asked["sha256"].as_str().unwrap().to_string(),
                    total: asked["total_bytes"].as_u64().unwrap() as usize,
                    received: BTreeSet::new(),
                    chunks: BTreeMap::new(),
                };
                let answer = Self::state_of(&id, &session);
                sessions.insert(id, session);
                Self::answer(201, &answer)
            }
            (["GET uploads", "sessions", id], _) => match sessions.get(*id) {
                Some(session) => Self::answer(200, &Self::state_of(id, session)),
                None => Self::refusal(404, "not-found"),
            },
            (["DELETE uploads", "sessions", id], _) => {
                sessions.remove(*id);
                Self::answer(204, &Value::Null)
            }
            (["PUT uploads", "sessions", id, "chunks", index], RequestBody::Bytes(bytes)) => {
                let index: usize = index.parse().unwrap();
                let Some(session) = sessions.get_mut(*id) else {
                    return Self::refusal(404, "not-found");
                };
                session.received.insert(index);
                session.chunks.insert(index, bytes.to_vec());
                Self::answer(200, &json!({ "index": index }))
            }
            (["POST uploads", "sessions", id, "complete"], _) => {
                let Some(session) = sessions.get(*id) else {
                    return Self::refusal(404, "not-found");
                };
                assert_eq!(session.received.len(), session.total.div_ceil(CHUNK));
                let content: Vec<u8> = session.chunks.values().flatten().copied().collect();
                if cardanowall::hex::encode(&Sha256::digest(&content)) != session.sha256 {
                    return Self::refusal(400, "sha256-mismatch");
                }
                let charged = self.store(&session.sha256, content);
                Self::answer(
                    200,
                    &json!({
                        "uri": Self::uri(&session.sha256), "sha256": session.sha256,
                        "bytes": session.total, "charged_usd_micros": charged.unwrap_or(0),
                    }),
                )
            }
            _ => panic!("no such request: {request}"),
        }
    }
}

struct Connection(Arc<Gateway>);

impl ClientTransport for Connection {
    fn send(
        &self,
        url: &str,
        method: HttpMethod,
        _headers: &[(String, String)],
        body: &RequestBody<'_>,
        _timeout: Duration,
    ) -> Result<ClientResponse, OutboundError> {
        let path = url.strip_prefix("https://gw.test/api/v1/poe/").unwrap();
        let request = format!("{} {path}", method.as_str());
        let number = {
            let mut requests = self.0.requests.lock().unwrap();
            requests.push(request.clone());
            requests.len()
        };
        let obstacle = match self.0.obstacle.lock().unwrap().as_mut() {
            Some(obstacle) => obstacle(number, &request),
            None => None,
        };
        let lost = || {
            Err(OutboundError::Transport {
                url: url.to_string(),
                message: "no connection".to_string(),
            })
        };
        match obstacle {
            None => Ok(self.0.serve(&request, body)),
            Some(Obstacle::Refusal(status, code)) => Ok(Gateway::refusal(status, code)),
            Some(Obstacle::NoConnection) => lost(),
            Some(Obstacle::NoAnswer) => {
                self.0.serve(&request, body);
                lost()
            }
            Some(Obstacle::WrongReceipt) => {
                let mut answer = self.0.serve(&request, body);
                let mut told: Value = serde_json::from_slice(&answer.body).unwrap();
                match told.get_mut("uploads") {
                    Some(uploads) => uploads[0]["bytes"] = json!(1),
                    None => told["bytes"] = json!(1),
                }
                answer.body = serde_json::to_vec(&told).unwrap();
                Ok(answer)
            }
            Some(Obstacle::NotSent) => Err(OutboundError::UnsupportedProtocol {
                protocol: "http:".to_string(),
                url: url.to_string(),
            }),
        }
    }
}

struct NoWait;

impl Clock for NoWait {
    fn sleep(&self, _duration: Duration) {}
}

pub(super) fn client(gateway: &Arc<Gateway>) -> GatedClient {
    let way = Connection(Arc::clone(gateway));
    GatedClient::without_a_wait("https://gw.test/api/v1", way, NoWait)
}
