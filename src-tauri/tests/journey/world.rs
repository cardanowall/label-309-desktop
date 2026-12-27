//! The world around the app, in one server on this computer: a gateway that publishes for
//! its account, the chain the records land on, and the explorers and storage anybody may
//! ask. It has the records and files it was sent, and no others.
//!
//! It also writes down who knocks at an address that nobody has a reason to know but a
//! document that is being shown.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::prelude::{Engine as _, BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use cardanowall::cbor::{encode_canonical_cbor, CborValue};
use cardanowall::hash::blake2b256;
use cardanowall::hex;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

/// The key of the one account the gateway has.
pub const KEY: &str = "cw_journey";

const FIRST_BLOCK: u64 = 12_000_000;
const BLOCK_TIME: u64 = 20;
const PUBLISHING_COSTS: u64 = 250_000;
const STORING_COSTS: u64 = 30_000;

/// A record in a transaction.
struct Published {
    id: String,
    cbor: Vec<u8>,
    tx: Vec<u8>,
    tx_hash: String,
    /// None while the transaction waits for a block.
    height: Option<u64>,
}

struct State {
    balance: u64,
    quotes: u64,
    /// What is stored, by its `ar://` id.
    files: BTreeMap<String, Vec<u8>>,
    records: Vec<Published>,
    tip: u64,
    /// When the first block was made: long enough ago that no block is of the future, and not
    /// so long that a message in one is no news any more.
    begun: u64,
    knocks: Vec<String>,
    /// All that was in the requests, one after the other: what each asked for, its headers
    /// and its body, and a record that was in it also as anybody can read it.
    heard: Vec<u8>,
    /// Whether the gateway gives no answers any more.
    is_gateway_gone: bool,
}

pub struct World {
    address: String,
    bell: String,
    state: Arc<Mutex<State>>,
}

type Shared = Mutex<State>;

fn locked(state: &Shared) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl World {
    pub fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = format!("http://{}", listener.local_addr().expect("address"));
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("a time");
        let state = Arc::new(Mutex::new(State {
            balance: 5_000_000,
            quotes: 0,
            files: BTreeMap::new(),
            records: Vec::new(),
            tip: FIRST_BLOCK,
            begun: now.as_secs() - 1800,
            knocks: Vec::new(),
            heard: Vec::new(),
            is_gateway_gone: false,
        }));
        let shared = Arc::downgrade(&state);
        std::thread::spawn(move || {
            for stream in listener.incoming().map_while(Result::ok) {
                let state = Weak::clone(&shared);
                std::thread::spawn(move || {
                    // A connection the app gave up is no failure of the test.
                    let _ = serve(stream, &state);
                });
            }
        });
        let bell = TcpListener::bind("127.0.0.1:0").expect("bind");
        let bells_address = format!("http://{}", bell.local_addr().expect("address"));
        let shared = Arc::downgrade(&state);
        std::thread::spawn(move || {
            for _ in bell.incoming() {
                let Some(state) = shared.upgrade() else { break };
                locked(&state).knocks.push("bell".to_string());
            }
        });
        Self {
            address,
            bell: bells_address,
            state,
        }
    }

    /// The address the user types in the settings.
    pub fn gateway(&self) -> String {
        format!("{}/gateway/api/v1", self.address)
    }

    /// The address that stands for all public servers.
    pub fn public_servers(&self) -> String {
        format!("{}/public", self.address)
    }

    /// An address at which every request is written down.
    pub fn door(&self) -> String {
        format!("{}/knock", self.address)
    }

    /// Another one, where it is enough to connect.
    pub fn bell(&self) -> &str {
        &self.bell
    }

    /// What was asked for at the [`door`](Self::door).
    pub fn knocks(&self) -> Vec<String> {
        locked(&self.state).knocks.clone()
    }

    /// Whether anybody out here was told `what`.
    pub fn has_heard(&self, what: &[u8]) -> bool {
        let state = locked(&self.state);
        state.heard.windows(what.len()).any(|part| part == what)
    }

    /// From now on the gateway answers nothing.
    pub fn take_the_gateway_away(&self) {
        locked(&self.state).is_gateway_gone = true;
    }

    /// Put what waits into a block, with some blocks on top, and return the transactions
    /// that are in it.
    pub fn make_blocks(&self) -> Vec<String> {
        let mut state = locked(&self.state);
        state.tip += 1;
        let height = state.tip;
        state.tip += 20;
        let waiting = state.records.iter_mut().filter(|one| one.height.is_none());
        waiting
            .map(|one| {
                one.height = Some(height);
                one.tx_hash.clone()
            })
            .collect()
    }
}

struct Request {
    method: String,
    target: String,
    path: String,
    query: BTreeMap<String, String>,
    /// The names in lower case.
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

impl Request {
    fn read(stream: &TcpStream) -> Option<Self> {
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let mut first = line.split_whitespace();
        let method = first.next()?.to_string();
        let asked = first.next()?.to_string();
        let target = url::Url::parse("http://world").ok()?.join(&asked).ok()?;
        let mut headers = BTreeMap::new();
        for line in reader.by_ref().lines() {
            let line = line.ok()?;
            let Some((name, value)) = line.split_once(':') else {
                break;
            };
            headers.insert(name.to_ascii_lowercase(), value.trim().to_string());
        }
        let length = headers.get("content-length").and_then(|n| n.parse().ok());
        let mut body = vec![0; length.unwrap_or(0)];
        reader.read_exact(&mut body).ok()?;
        Some(Self {
            method,
            target: asked,
            path: target.path().to_string(),
            query: target.query_pairs().into_owned().collect(),
            headers,
            body,
        })
    }

    /// All that whoever gets it can read in it.
    fn says(&self) -> Vec<u8> {
        let mut says = self.target.clone().into_bytes();
        for (name, value) in &self.headers {
            says.extend([b"\n", name.as_bytes(), b": ", value.as_bytes()].concat());
        }
        says.push(b'\n');
        says.extend(&self.body);
        let body: Value = serde_json::from_slice(&self.body).unwrap_or_default();
        let record = body["record"].as_str().and_then(|it| hex::decode(it).ok());
        says.extend(record.unwrap_or_default());
        says
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("JSON")
    }

    fn number(&self, name: &str) -> Option<u64> {
        self.query.get(name)?.parse().ok()
    }

    /// The file in a form of files.
    fn uploaded(&self) -> Vec<u8> {
        let (_, boundary) = self.headers["content-type"]
            .split_once("boundary=")
            .expect("a form");
        let find = |from: usize, what: &[u8]| {
            let found = self.body[from..]
                .windows(what.len())
                .position(|part| part == what);
            from + found.expect("a part of a form")
        };
        let part = find(0, b"filename=");
        let begin = find(part, b"\r\n\r\n") + 4;
        let end = find(
            begin,
            format!("\r\n--{}", boundary.trim_matches('"')).as_bytes(),
        );
        self.body[begin..end].to_vec()
    }
}

struct Answer {
    status: u16,
    kind: &'static str,
    body: Vec<u8>,
}

impl Answer {
    fn json(status: u16, body: &Value) -> Self {
        let body = serde_json::to_vec(body).expect("JSON");
        Self {
            status,
            kind: "application/json",
            body,
        }
    }

    fn refusal(status: u16, code: &str) -> Self {
        Self::json(
            status,
            &json!({ "type": "about:blank", "title": code, "status": status, "code": code }),
        )
    }
}

fn serve(mut stream: TcpStream, state: &Weak<Shared>) -> std::io::Result<()> {
    let (Some(request), Some(shared)) = (Request::read(&stream), state.upgrade()) else {
        return Ok(());
    };
    locked(&shared).heard.extend(request.says());
    let answer = match request
        .path
        .split('/')
        .skip(1)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["gateway", ..] if locked(&shared).is_gateway_gone => Answer::refusal(503, "unavailable"),
        ["gateway", "api", "v1", path @ ..] => {
            let is_allowed = request.headers.get("authorization").map(String::as_str)
                == Some(&format!("Bearer {KEY}"));
            match path {
                ["poe" | "account", ..] if !is_allowed => Answer::refusal(401, "unauthorized"),
                ["poe", "events", id] => {
                    drop(shared);
                    return tell(stream, state, "poe_status_changed", |state| {
                        state.status_of(id)
                    });
                }
                ["account", "balance", "events"] => {
                    drop(shared);
                    return tell(stream, state, "balance_changed", State::balance);
                }
                path => locked(&shared).gateway(&request, path),
            }
        }
        ["public", host, path @ ..] => locked(&shared).public(&request, host, path),
        ["knock", what @ ..] => {
            locked(&shared).knocks.push(what.join("/"));
            Answer {
                status: 200,
                kind: "text/plain",
                body: b"come in".to_vec(),
            }
        }
        _ => Answer::refusal(404, "not-found"),
    };
    let head = format!(
        "HTTP/1.1 {} Answer\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        answer.status,
        answer.kind,
        answer.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&answer.body)
}

/// Tell how something is, and again whenever it has changed.
fn tell(
    mut stream: TcpStream,
    state: &Weak<Shared>,
    event: &str,
    what: impl Fn(&State) -> Value,
) -> std::io::Result<()> {
    stream.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
    )?;
    let mut told = Value::Null;
    let mut number = 0;
    while let Some(shared) = state.upgrade() {
        let now = what(&locked(&shared));
        drop(shared);
        if now != told {
            number += 1;
            write!(stream, "id: {number}\nevent: {event}\ndata: {now}\n\n")?;
            told = now;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

impl State {
    fn time_of(&self, height: u64) -> u64 {
        self.begun + BLOCK_TIME * (height - FIRST_BLOCK)
    }

    fn balance(&self) -> Value {
        json!({ "balance_usd_micros": self.balance.to_string() })
    }

    fn status_of(&self, id: &str) -> Value {
        let one = self
            .records
            .iter()
            .find(|one| one.id == id)
            .expect("a record of the account");
        let status = if one.height.is_some() {
            "confirmed"
        } else {
            "confirming"
        };
        json!({ "id": one.id, "status": status, "tx_hash": one.tx_hash })
    }

    fn gateway(&mut self, request: &Request, path: &[&str]) -> Answer {
        match (request.method.as_str(), path) {
            ("GET", ["health"]) => Answer::json(
                200,
                &json!({
                    "status": "ok", "version": "1.0.0", "network": "mainnet",
                    "cardano_tip_height": self.tip, "cardano_tip_age_seconds": 5, "db_ok": true,
                }),
            ),
            ("GET", ["openapi.json"]) => Answer::json(
                200,
                &json!({
                    "openapi": "3.1.0",
                    "info": { "title": "Label 309 Gateway API", "version": "1.0.0" },
                    "paths": {
                        "/poe/uploads": {}, "/poe/uploads/sessions": {}, "/poe/publish-batch": {},
                        "/poe/events/{poe_id}": {}, "/account/balance/events": {},
                        "/records/count": {}, "/webhooks": {},
                    },
                }),
            ),
            ("GET", ["records"]) => self.feed(request),
            ("GET", ["account", "balance"]) => Answer::json(200, &self.balance()),
            ("POST", ["poe", "quote"]) => self.quote(&request.json()),
            ("POST", ["poe", "uploads"]) => self.store(request.uploaded()),
            ("POST", ["poe", "publish"]) => self.publish(&request.json()),
            _ => Answer::refusal(404, "not-found"),
        }
    }

    /// The records of everybody, the newest first.
    fn feed(&self, request: &Request) -> Answer {
        let from = request.number("from_block").unwrap_or(0);
        let to = request.number("to_block").unwrap_or(u64::MAX);
        let limit = request.number("limit").unwrap_or(25).min(100) as usize;
        let mut rows: Vec<(u64, &Published)> = self
            .records
            .iter()
            .filter_map(|one| Some((one.height?, one)))
            .filter(|(height, _)| (from..=to).contains(height))
            .collect();
        rows.sort_by_key(|(height, one)| std::cmp::Reverse((*height, &one.tx_hash)));
        let begin = request.number("cursor").unwrap_or(0) as usize;
        let rest = &rows[begin.min(rows.len())..];
        let page = &rest[..limit.min(rest.len())];
        let next = (page.len() < rest.len()).then(|| (begin + page.len()).to_string());
        let data: Vec<Value> = page
            .iter()
            .map(|(height, one)| self.row(*height, one))
            .collect();
        Answer::json(
            200,
            &json!({
                "object": "list", "data": data, "has_more": next.is_some(), "next_cursor": next,
                "url": "/api/v1/records", "tip_block_height": self.tip,
            }),
        )
    }

    fn row(&self, height: u64, one: &Published) -> Value {
        json!({
            "object": "record", "id": one.id, "tx_hash": one.tx_hash, "status": "confirmed",
            "block_height": height, "block_time": iso(self.time_of(height)),
            "num_confirmations": self.tip - height + 1, "scheme": 0, "item_count": 1,
            "metadata_cbor_base64": BASE64_STANDARD.encode(&one.cbor),
        })
    }

    fn quote(&mut self, asked: &Value) -> Answer {
        self.quotes += 1;
        let files = match asked["file_sizes"].as_array() {
            Some(sizes) => sizes.len() as u64,
            None => u64::from(asked["file_bytes_total"].as_u64().expect("a size") > 0),
        };
        let storage = files * STORING_COSTS;
        let amount = (PUBLISHING_COSTS + storage).to_string();
        Answer::json(
            200,
            &json!({
                "quote_id": format!("quote-{}", self.quotes),
                "amount": amount, "currency": "USD", "usd_micros": amount,
                "expires_at": "2099-01-01T00:00:00Z",
                "breakdown": {
                    "network_usd_micros": "200000",
                    "service_usd_micros": (PUBLISHING_COSTS - 200_000).to_string(),
                    "storage_usd_micros": storage.to_string(),
                },
            }),
        )
    }

    fn store(&mut self, file: Vec<u8>) -> Answer {
        let sha256 = Sha256::digest(&file);
        let id = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(sha256));
        let mut stored = json!({
            "idx": 0, "ok": true, "uri": format!("ar://{id}"), "sha256": hex::encode(&sha256),
            "bytes": file.len(),
        });
        if self.files.insert(id, file).is_none() {
            self.balance -= STORING_COSTS;
            stored["charged_usd_micros"] = json!(STORING_COSTS);
        }
        Answer::json(200, &json!({ "uploads": [stored] }))
    }

    fn publish(&mut self, asked: &Value) -> Answer {
        let cbor = hex::decode(asked["record"].as_str().expect("a record")).expect("hex");
        let known = self.records.iter().position(|one| one.cbor == cbor);
        let index = known.unwrap_or_else(|| {
            self.balance -= PUBLISHING_COSTS;
            let (tx, tx_hash) = transaction(&cbor);
            let id = format!("poe_{}", self.records.len() + 1);
            self.records.push(Published {
                id,
                cbor,
                tx,
                tx_hash,
                height: None,
            });
            self.records.len() - 1
        });
        let status = if known.is_some() { 200 } else { 202 };
        Answer::json(
            status,
            &json!({
                "id": self.records[index].id, "tx_hash": null, "status": "submitting",
                "balance_after_usd_micros": self.balance.to_string(),
            }),
        )
    }

    /// The servers anybody may ask: one explorer of the main network, and one gateway of
    /// the storage. The others do not have what is asked for.
    fn public(&self, request: &Request, host: &str, path: &[&str]) -> Answer {
        match (host, path) {
            ("arweave.net", [id]) => match self.files.get(*id) {
                Some(file) => Answer {
                    status: 200,
                    kind: "application/octet-stream",
                    body: file.clone(),
                },
                None => Answer::refusal(404, "not-found"),
            },
            ("api.koios.rest", ["api", "v1", "tip"]) => {
                Answer::json(200, &json!([{ "block_height": self.tip }]))
            }
            ("api.koios.rest", ["api", "v1", what]) => {
                let asked = request.json();
                let of = asked["_tx_hashes"][0].as_str().expect("a transaction");
                let found = self.records.iter().find(|one| one.tx_hash == of);
                let Some((height, one)) = found.and_then(|one| Some((one.height?, one))) else {
                    return Answer::json(200, &json!([]));
                };
                Answer::json(
                    200,
                    &match *what {
                        "tx_cbor" => json!([{ "tx_hash": of, "cbor": hex::encode(&one.tx) }]),
                        "tx_info" => json!([{
                            "tx_hash": of, "tx_timestamp": self.time_of(height),
                            "absolute_slot": self.time_of(height), "block_height": height,
                        }]),
                        _ => return Answer::refusal(404, "not-found"),
                    },
                )
            }
            _ => Answer::refusal(404, "not-found"),
        }
    }
}

/// A transaction that carries `record`, and its hash.
fn transaction(record: &[u8]) -> (Vec<u8>, String) {
    let encoded = |value| encode_canonical_cbor(&value).expect("CBOR");
    let chunks = record
        .chunks(64)
        .map(|chunk| CborValue::bytes(chunk.to_vec()));
    let metadata = CborValue::Map(vec![(
        CborValue::Unsigned(309),
        CborValue::Array(chunks.collect()),
    )]);
    let metadata = encoded(metadata);
    let hash = CborValue::bytes(blake2b256(&metadata).to_vec());
    let body = encoded(CborValue::Map(vec![(CborValue::Unsigned(7), hash)]));
    // The body and the metadata as they were hashed, no witnesses, and valid.
    let tx = [&[0x84], &body[..], &[0xa0, 0xf5], &metadata].concat();
    (tx, hex::encode(&blake2b256(&body)))
}

/// A moment as the gateway writes it.
fn iso(time: u64) -> String {
    let (day, second) = (time / 86_400, time % 86_400);
    // Counted from the March of a year 400 years of the calendar before 1970.
    let day = day + 719_468;
    let (era, day) = (day / 146_097, day % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = era * 400 + year + next;
    let (hour, minute, second) = (second / 3600, second / 60 % 60, second % 60);
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}
