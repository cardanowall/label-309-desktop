//! Storing the files of a publication through the gateway.
//!
//! - What is stored is what the record commits to. A file is sent with the SHA-256 it had
//!   when the record took it. One that changed since is refused before the first request;
//!   one that changes while its chunks go out is refused by the gateway, which compares
//!   the whole before it stores or charges anything.
//! - A lost connection does not end an upload. The gateway keeps what it received, and
//!   keeps passing it on to the storage network by itself, so an upload waits and goes on
//!   from where it was, until the user cancels it.
//! - What the gateway has stored is found again by its SHA-256, and is not charged twice.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cardanowall::client::{
    ClientError, Label309Client, ResumableSource, ResumableUploadError, ResumableUploadErrorKind,
    ResumableUploadInput, UploadProgress, DEFAULT_RESUMABLE_THRESHOLD_BYTES,
};

use super::errors::{
    account_refusal, cancelled, file_changed, file_unavailable, insufficient_funds,
    is_no_price_for_now, may_have_been_done, storage_not_funded, storage_unavailable,
};
use super::gate::{was_held_back, GatedClient, IsPriceOld};
use super::STORAGE_TARGET;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::worker::CancellationToken;

/// The chunk size handed to the SDK. The SDK holds a whole chunk in memory while it
/// sends it, so its default (~48 MiB) keeps tens of MiB resident; 8 MiB is a tight,
/// predictable bound for a desktop while the number of requests of a multi-GiB
/// upload stays reasonable.
pub(super) const UPLOAD_CHUNK_BYTES: u64 = 8 * 1024 * 1024;

/// Up to this size a file goes to the gateway in one request; a larger one in chunks,
/// which an interrupted upload does not have to send again.
const ONE_REQUEST_BYTES: u64 = if cfg!(test) {
    32 * 1024
} else {
    DEFAULT_RESUMABLE_THRESHOLD_BYTES
};

/// How long to wait before an interrupted upload is tried again. The SDK has already
/// repeated the request a few times by then.
const WAIT_BEFORE_TRYING_AGAIN: Duration = if cfg!(test) {
    Duration::from_millis(2)
} else {
    Duration::from_secs(5)
};

/// How often that wait looks whether the user cancelled.
const CANCEL_CHECK: Duration = if cfg!(test) {
    Duration::from_millis(1)
} else {
    Duration::from_millis(200)
};

/// The storage network will not have the file, now or later.
const STORAGE_REJECTED: &str = "storage-rejected";
/// The storage network cannot take the file right now.
const SERVICE_UNAVAILABLE: &str = "service-unavailable";
/// The gateway failed inside, before the file was stored.
const INTERNAL_ERROR: &str = "internal-error";
/// The gateway took the file and lost it before the storage network had it.
const LOST_BEFORE_STORED: &str = "unrecoverable_staged_content_lost";
/// A session was completed before all its chunks were there.
const INCOMPLETE_UPLOAD: &str = "incomplete-upload";
/// What a session received is not the file it was opened for.
const SHA256_MISMATCH: &str = "sha256-mismatch";
/// A chunk was cut short or altered on the way. The gateway kept nothing of it.
const DAMAGED_CHUNK: [&str; 2] = ["invalid-body", "chunk-digest-mismatch"];
const SESSION_EXPIRED: &str = "session-expired";
const NOT_FOUND: &str = "not-found";

/// What is to be stored.
pub(super) struct Upload<'a> {
    /// The bytes themselves, or the file they are in.
    pub(super) source: ResumableSource,
    /// The SHA-256 (hex) the stored bytes must have.
    pub(super) sha256: &'a str,
    /// The session of an earlier try, to go on from where that was.
    pub(super) session_id: Option<String>,
    /// All of it was sent in an earlier try, and nobody heard what became of it.
    pub(super) may_be_stored: bool,
    /// Told the id of a new session, before anything is sent to it.
    pub(super) on_session: Arc<dyn Fn(&str) + Send + Sync>,
    /// Told how far the upload is, from its first moment on.
    pub(super) tell: Arc<dyn Fn(Sent) + Send + Sync>,
    /// See that the file may be paid for. Asked before every try, and again when
    /// `is_price_old` once all of the file is there: the gateway charges for it then.
    pub(super) check_price: &'a dyn Fn() -> Result<(), IpcError>,
    pub(super) is_price_old: IsPriceOld,
    pub(super) cancel: CancellationToken,
}

/// How far an upload is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sent {
    /// How much of it the gateway has.
    pub(super) bytes: u64,
    /// The gateway does not answer. The upload goes on when it does.
    pub(super) waiting: bool,
}

/// What the gateway has stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Stored {
    /// Its `ar://` address.
    pub(super) uri: String,
    /// What was charged for it. Nothing, for what the gateway had already; `None` when that
    /// may have come from an earlier try, and been charged for then.
    pub(super) charged_usd_micros: Option<u64>,
}

/// Why a file is not stored.
#[derive(Debug)]
pub(super) struct NotStored {
    pub(super) reason: IpcError,
    /// All of it was sent, and nobody heard what became of it. It may be stored, and paid
    /// for.
    pub(super) may_be_stored: bool,
}

/// Store the bytes, and wait out a lost connection.
///
/// A session a later try can go on with is left open: when the upload is cancelled, when
/// the account cannot pay or its key is refused, when it costs more than the user agreed to,
/// and when the file cannot be read now.
pub(super) fn store(client: &GatedClient, upload: Upload<'_>) -> Result<Stored, NotStored> {
    let Upload {
        source,
        sha256,
        session_id,
        mut may_be_stored,
        on_session,
        tell,
        check_price,
        is_price_old,
        cancel,
    } = upload;
    let total_bytes = match &source {
        ResumableSource::Bytes(bytes) => bytes.len() as u64,
        ResumableSource::Path(path) => std::fs::metadata(path)
            .map_err(|_| NotStored {
                reason: file_unavailable(),
                may_be_stored,
            })?
            .len(),
    };
    let sent = Arc::new(AtomicU64::new(0));
    let is_one_request = total_bytes <= ONE_REQUEST_BYTES;
    let mut input = ResumableUploadInput {
        target: STORAGE_TARGET.to_string(),
        source,
        content_type: Some("application/octet-stream".to_string()),
        threshold_bytes: Some(ONE_REQUEST_BYTES),
        chunk_bytes: Some(UPLOAD_CHUNK_BYTES),
        resume_session_id: session_id,
        expected_sha256: Some(sha256.to_string()),
        // What answers a second request with the file does not say that the first one was
        // paid for. The steps of a session can be repeated: its end tells every time.
        max_retries: is_one_request.then_some(0),
        idempotency_key: None,
        on_progress: Some({
            let (tell, sent) = (Arc::clone(&tell), Arc::clone(&sent));
            Arc::new(move |progress: UploadProgress| {
                sent.store(progress.bytes_sent, Ordering::SeqCst);
                tell(Sent {
                    bytes: progress.bytes_sent,
                    waiting: false,
                });
            })
        }),
        // It would delete the session. The gate stops it instead.
        cancel: None,
        on_session_created: Some(on_session),
    };

    tell(Sent {
        bytes: 0,
        waiting: false,
    });
    let mut arrived_different = false;
    let mut damaged_at = None;
    let stored = loop {
        match check_price() {
            Ok(()) => {}
            // The upload is no further, and waits like for any other answer.
            Err(reason) if is_no_price_for_now(&reason) => {
                tell(Sent {
                    bytes: sent.load(Ordering::SeqCst),
                    waiting: true,
                });
                if wait(&cancel) {
                    continue;
                }
                return Err(NotStored {
                    reason: cancelled(),
                    may_be_stored,
                });
            }
            Err(reason) => {
                return Err(NotStored {
                    reason,
                    may_be_stored,
                });
            }
        }
        let (result, was_end_sent) = client.upload(&input, &cancel, &is_price_old);
        let error = match result {
            Ok(result) => break result,
            Err(error) => error,
        };
        let step = next(&error);
        let is_for_later = goes_on_later(&error.kind);
        let session_id = error.session_id.or(input.resume_session_id.take());
        let arrived = Some(sent.load(Ordering::SeqCst));
        may_be_stored = !is_not_stored(&error.kind)
            && (may_be_stored
                || error.attempt_id.is_some()
                || (was_end_sent && is_without_an_answer(&error.kind)));
        // It stopped for its price, which is looked at first thing.
        if was_held_back(&error.kind) && !cancel.is_cancelled() {
            input.resume_session_id = session_id;
            continue;
        }
        match step {
            Next::GoOn => input.resume_session_id = session_id,
            // Twice in a row at the same place is no accident: something on the way
            // damages it every time.
            Next::SendAgain if damaged_at != arrived => {
                damaged_at = arrived;
                input.resume_session_id = session_id;
            }
            Next::StartOver => sent.store(0, Ordering::SeqCst),
            // The file is read again from the start, which finds out whether it
            // changed. If it did not, something on the way damages it: once is enough.
            Next::Compare if !arrived_different => {
                arrived_different = true;
                sent.store(0, Ordering::SeqCst);
            }
            Next::SendAgain | Next::Compare | Next::GiveUp => {
                if !is_for_later {
                    drop_session(client, session_id.as_deref());
                }
                return Err(NotStored {
                    reason: refusal(error.kind),
                    may_be_stored,
                });
            }
        }
        tell(Sent {
            bytes: sent.load(Ordering::SeqCst),
            waiting: true,
        });
        if !wait(&cancel) {
            return Err(NotStored {
                reason: cancelled(),
                may_be_stored,
            });
        }
    };
    // The answer can come without another chunk, and must not leave the upload waiting.
    tell(Sent {
        bytes: total_bytes,
        waiting: false,
    });
    // Of a file sent in one request the gateway names no charge when it had it already.
    let charged = stored.charged_usd_micros.or(is_one_request.then_some(0));
    Ok(Stored {
        uri: stored.uri,
        charged_usd_micros: charged.filter(|charged| *charged > 0 || !may_be_stored),
    })
}

/// Whether the gateway has said that it does not have the file: it looks for it before it
/// asks for money or gives it to the storage network, and it pays back what it could not
/// store.
fn is_not_stored(ended_by: &ResumableUploadErrorKind) -> bool {
    let says_so = |code: &str| {
        matches!(code, "insufficient-funds" | STORAGE_REJECTED) || storage_not_funded(code)
    };
    match ended_by {
        ResumableUploadErrorKind::Failed(_) => true,
        ResumableUploadErrorKind::UploadRejected(entry) => says_so(&entry.code),
        ResumableUploadErrorKind::InsufficientFunds(refused)
        | ResumableUploadErrorKind::Http(ClientError::Http(refused)) => says_so(refused.code()),
        ResumableUploadErrorKind::Interrupted(cause) => is_not_stored(cause),
        _ => false,
    }
}

/// Whether an upload ended without a word from the gateway about what was sent last, or
/// with one that says nothing: it calls something else stored than what it was sent.
fn is_without_an_answer(ended_by: &ResumableUploadErrorKind) -> bool {
    match ended_by {
        ResumableUploadErrorKind::AttemptPollTimeout
        | ResumableUploadErrorKind::InvalidReceipt(_) => true,
        ResumableUploadErrorKind::Interrupted(cause) => is_without_an_answer(cause),
        ResumableUploadErrorKind::Http(error) => {
            was_held_back(ended_by) || may_have_been_done(error)
        }
        _ => false,
    }
}

/// Whether the same upload can succeed later without starting from the beginning.
fn goes_on_later(ended_by: &ResumableUploadErrorKind) -> bool {
    match ended_by {
        ResumableUploadErrorKind::Source(_)
        | ResumableUploadErrorKind::InsufficientFunds(_)
        | ResumableUploadErrorKind::InvalidReceipt(_) => true,
        ResumableUploadErrorKind::Interrupted(cause) => goes_on_later(cause),
        ResumableUploadErrorKind::Http(ClientError::Outbound(_)) => was_held_back(ended_by),
        ResumableUploadErrorKind::Http(ClientError::Http(refused)) => {
            matches!(refused.http_status(), 401..=403)
        }
        _ => false,
    }
}

/// What an upload that stopped does next.
enum Next {
    /// The gateway did not answer, or it is still storing: go on from there.
    GoOn,
    /// A chunk arrived damaged: go on from there, it is sent again.
    SendAgain,
    /// The session has nothing left to continue: send the file again.
    StartOver,
    /// What arrived is not the file: compare the file with what the record commits to.
    Compare,
    /// It was refused.
    GiveUp,
}

fn next(error: &ResumableUploadError) -> Next {
    // A refusal that is about the storage attempt says nothing about the session.
    let of_a_session = error.session_id.is_some() && error.attempt_id.is_none();
    match &error.kind {
        ResumableUploadErrorKind::AttemptPollTimeout => Next::GoOn,
        ResumableUploadErrorKind::Interrupted(cause) => match &**cause {
            ResumableUploadErrorKind::Source(_) => Next::GiveUp,
            // It never left this device, and will not the next time either.
            ResumableUploadErrorKind::Http(cause @ ClientError::Outbound(_))
                if !cause.is_transient() =>
            {
                Next::GiveUp
            }
            _ => Next::GoOn,
        },
        ResumableUploadErrorKind::UploadRejected(entry)
            if [SERVICE_UNAVAILABLE, INTERNAL_ERROR].contains(&entry.code.as_str()) =>
        {
            Next::GoOn
        }
        ResumableUploadErrorKind::Failed(reason) if reason == LOST_BEFORE_STORED => Next::StartOver,
        ResumableUploadErrorKind::Failed(_) if of_a_session => Next::StartOver,
        ResumableUploadErrorKind::Http(refused) if refused.is_transient() => Next::GoOn,
        ResumableUploadErrorKind::Http(ClientError::Http(refused)) if of_a_session => {
            match refused.code() {
                INCOMPLETE_UPLOAD => Next::GoOn,
                code if DAMAGED_CHUNK.contains(&code) => Next::SendAgain,
                SESSION_EXPIRED | NOT_FOUND => Next::StartOver,
                SHA256_MISMATCH => Next::Compare,
                _ => Next::GiveUp,
            }
        }
        _ => Next::GiveUp,
    }
}

/// Wait before the next try. `false` when the upload was cancelled.
fn wait(cancel: &CancellationToken) -> bool {
    let mut left = WAIT_BEFORE_TRYING_AGAIN;
    while !left.is_zero() {
        if cancel.is_cancelled() {
            return false;
        }
        let slice = left.min(CANCEL_CHECK);
        std::thread::sleep(slice);
        left -= slice;
    }
    !cancel.is_cancelled()
}

/// Delete the session of an upload that nobody will continue. Deleting one that is gone
/// is fine, and one that cannot be deleted now expires on the gateway by itself.
pub(super) fn drop_session(client: &Label309Client, session_id: Option<&str>) {
    if let Some(session_id) = session_id {
        let _ = client.poe().abandon_upload_session(session_id);
    }
}

/// Why an upload ended without the file being stored. Every request of an upload can
/// be the one that is refused, and a small file is refused inside a `200` answer, by
/// the code of its entry.
fn refusal(kind: ResumableUploadErrorKind) -> IpcError {
    match kind {
        held_back if was_held_back(&held_back) => cancelled(),
        ResumableUploadErrorKind::Source(_) => file_unavailable(),
        ResumableUploadErrorKind::SourceMismatch(_) => file_changed(),
        ResumableUploadErrorKind::Interrupted(cause) => refusal(*cause),
        ResumableUploadErrorKind::UploadRejected(entry) => refusal_by_code(&entry.code),
        ResumableUploadErrorKind::InsufficientFunds(error)
        | ResumableUploadErrorKind::Http(ClientError::Http(error)) => {
            account_refusal(&error).unwrap_or_else(|| refusal_by_code(error.code()))
        }
        ResumableUploadErrorKind::Http(ClientError::Outbound(_)) => IpcError::new(
            IpcErrorCode::ProviderUnreachable,
            "The gateway could not be reached.",
        ),
        _ => upload_failed(),
    }
}

fn refusal_by_code(code: &str) -> IpcError {
    match code {
        "insufficient-funds" => insufficient_funds(),
        code if storage_not_funded(code) => storage_unavailable(),
        STORAGE_REJECTED => IpcError::new(
            IpcErrorCode::StorageRejected,
            "The storage network does not accept this file.",
        ),
        _ => upload_failed(),
    }
}

fn upload_failed() -> IpcError {
    IpcError::new(
        IpcErrorCode::UploadFailed,
        "The content could not be uploaded to storage.",
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    use cardanowall::client::UploadError;
    use sha2::{Digest, Sha256};
    use tempfile::TempDir;

    use super::super::stand_in_gateway::{client, Gateway, Obstacle, CHUNK, STORAGE_COSTS};
    use super::*;

    /// A file of `chunks` chunks and its digest.
    fn file(dir: &TempDir, chunks: usize) -> (PathBuf, String) {
        let bytes: Vec<u8> = (0..CHUNK * chunks).map(|i| (i % 251) as u8).collect();
        let path = dir.path().join("file");
        std::fs::write(&path, &bytes).unwrap();
        (path, cardanowall::hex::encode(&Sha256::digest(&bytes)))
    }

    /// An upload of a file nobody follows or cancels.
    fn upload<'a>(path: &Path, sha256: &'a str) -> Upload<'a> {
        Upload {
            source: ResumableSource::Path(path.to_path_buf()),
            sha256,
            session_id: None,
            may_be_stored: false,
            on_session: Arc::new(|_| {}),
            tell: Arc::new(|_| {}),
            check_price: &|| Ok(()),
            is_price_old: Arc::new(|| false),
            cancel: CancellationToken::new(),
        }
    }

    /// Store a file and return the answer with everything that was told meanwhile.
    fn store_file(
        gateway: &Arc<Gateway>,
        path: &Path,
        sha256: &str,
        cancel_when_waiting: bool,
    ) -> (Result<Stored, IpcError>, Vec<Sent>) {
        let told = Arc::new(Mutex::new(Vec::new()));
        let cancel = CancellationToken::new();
        let result = store(
            &client(gateway),
            Upload {
                cancel: cancel.clone(),
                tell: Arc::new({
                    let told = Arc::clone(&told);
                    move |sent: Sent| {
                        told.lock().unwrap().push(sent);
                        if cancel_when_waiting && sent.waiting {
                            cancel.cancel();
                        }
                    }
                }),
                ..upload(path, sha256)
            },
        );
        let told = told.lock().unwrap().clone();
        (result.map_err(|error| error.reason), told)
    }

    #[test]
    fn an_upload_goes_on_from_where_the_connection_was_lost() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 4);
        // Lost after the second chunk, for longer than the client repeats a request.
        let gateway =
            Gateway::with(|number, _| (4..14).contains(&number).then_some(Obstacle::NoConnection));
        let (result, told) = store_file(&gateway, &path, &sha256, false);

        assert_eq!(result.unwrap().uri, Gateway::uri(&sha256));
        assert_eq!(
            gateway.requests("POST uploads/sessions"),
            2,
            "one create, one complete"
        );
        for sent_before in ["0", "1"] {
            let chunk = gateway.all_requests();
            let sent = chunk
                .iter()
                .filter(|r| r.ends_with(&format!("/chunks/{sent_before}")));
            assert_eq!(sent.count(), 1, "chunk {sent_before} is not sent again");
        }
        let at = |chunks: usize, waiting: bool| Sent {
            bytes: (CHUNK * chunks) as u64,
            waiting,
        };
        assert_eq!(
            told,
            [
                at(0, false),
                at(1, false),
                at(2, false),
                at(2, true),
                at(2, true),
                at(3, false),
                at(4, false),
                at(4, false)
            ]
        );
    }

    #[test]
    fn a_file_sent_in_one_request_waits_for_the_connection_too() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 1);
        let gateway = Gateway::with(|number, _| (number <= 12).then_some(Obstacle::NoConnection));
        let (result, told) = store_file(&gateway, &path, &sha256, false);
        assert_eq!(result.unwrap().uri, Gateway::uri(&sha256));
        assert!(told.iter().any(|progress| progress.waiting));
        assert!(!told.last().unwrap().waiting);
    }

    #[test]
    fn a_session_that_ran_out_meanwhile_is_replaced() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let gateway =
            Gateway::with(|number, _| (3..8).contains(&number).then_some(Obstacle::NoConnection));
        gateway.obstruct({
            let expired = Arc::downgrade(&gateway);
            move |number, _| {
                if number == 7 {
                    expired.upgrade().unwrap().forget_sessions();
                }
                (3..8).contains(&number).then_some(Obstacle::NoConnection)
            }
        });
        let (result, _) = store_file(&gateway, &path, &sha256, false);
        assert_eq!(result.unwrap().uri, Gateway::uri(&sha256));
        assert_eq!(
            gateway.requests("POST uploads/sessions"),
            3,
            "two creates, one complete"
        );
    }

    #[test]
    fn a_storage_that_is_busy_for_long_does_not_end_the_upload() {
        // Each answer comes more often than the client itself repeats a request.
        for (chunks, asked, status, code) in [
            (3, "/complete", 409, "incomplete-upload"),
            (3, "/complete", 503, "service-unavailable"),
            (3, "/chunks/1", 410, "session-expired"),
            (3, "/chunks/1", 404, "not-found"),
            (1, "POST uploads", 503, "service-unavailable"),
        ] {
            let dir = TempDir::new().unwrap();
            let (path, sha256) = file(&dir, chunks);
            let mut left = if status == 410 || status == 404 {
                1
            } else {
                12
            };
            let gateway = Gateway::with(move |_, request| {
                (request.ends_with(asked) && left > 0).then(|| {
                    left -= 1;
                    Obstacle::Refusal(status, code)
                })
            });
            let (result, told) = store_file(&gateway, &path, &sha256, false);
            assert_eq!(
                result.unwrap().uri,
                Gateway::uri(&sha256),
                "{code} to {asked}"
            );
            assert!(told.iter().any(|progress| progress.waiting), "{code}");
            assert!(!told.last().unwrap().waiting, "{code}");
            assert!(gateway.open_sessions().len() <= 1, "{code} to {asked}");
        }
    }

    #[test]
    fn a_small_file_waits_for_a_storage_that_is_busy() {
        let error = |code: &str| {
            ResumableUploadError::from(ResumableUploadErrorKind::UploadRejected(UploadError {
                code: code.to_string(),
                detail: String::new(),
            }))
        };
        assert!(matches!(next(&error("service-unavailable")), Next::GoOn));
        assert!(matches!(next(&error("internal-error")), Next::GoOn));
        assert!(matches!(next(&error("storage-rejected")), Next::GiveUp));
    }

    #[test]
    fn a_file_the_gateway_lost_before_it_was_stored_is_sent_again() {
        let released = |reason: &str| ResumableUploadError {
            attempt_id: Some("a-1".to_string()),
            ..ResumableUploadErrorKind::Failed(reason.to_string()).into()
        };
        let lost = released("unrecoverable_staged_content_lost");
        assert!(matches!(next(&lost), Next::StartOver));
        // The storage network was asked and did not take it.
        assert!(matches!(next(&released("provider_rejected")), Next::GiveUp));
    }

    #[test]
    fn a_chunk_that_arrives_damaged_is_sent_again() {
        for code in ["invalid-body", "chunk-digest-mismatch"] {
            let dir = TempDir::new().unwrap();
            let (path, sha256) = file(&dir, 3);
            let mut is_damaged = false;
            let gateway = Gateway::with(move |_, request| {
                (request.ends_with("/chunks/1") && !std::mem::replace(&mut is_damaged, true))
                    .then_some(Obstacle::Refusal(400, code))
            });
            let (result, _) = store_file(&gateway, &path, &sha256, false);
            assert_eq!(result.unwrap().uri, Gateway::uri(&sha256), "{code}");
            assert_eq!(
                gateway.requests("POST uploads/sessions"),
                2,
                "one create, one complete"
            );
        }
    }

    #[test]
    fn a_request_this_device_refuses_to_send_is_not_tried_forever() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let gateway =
            Gateway::with(|_, request| request.contains("/chunks/").then_some(Obstacle::NotSent));
        let (result, told) = store_file(&gateway, &path, &sha256, false);
        assert_eq!(result.unwrap_err().code, IpcErrorCode::ProviderUnreachable);
        assert!(told.iter().all(|progress| !progress.waiting));
        assert_eq!(gateway.open_sessions().len(), 0);
    }

    #[test]
    fn a_file_that_changes_while_the_upload_waits_is_not_stored() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let edited = path.clone();
        let mut is_edited = false;
        let gateway = Gateway::with(move |number, request| {
            if request.contains("/chunks/2") && !is_edited {
                is_edited = true;
                std::fs::write(&edited, vec![7u8; CHUNK * 3]).unwrap();
            }
            (4..14).contains(&number).then_some(Obstacle::NoConnection)
        });
        let (result, _) = store_file(&gateway, &path, &sha256, false);
        assert_eq!(result.unwrap_err().code, IpcErrorCode::FileChanged);
        assert_eq!(
            gateway.requests("POST uploads/sessions/"),
            1,
            "one complete"
        );
        assert_eq!(gateway.open_sessions().len(), 0);
    }

    #[test]
    fn a_file_that_is_damaged_on_its_way_every_time_is_not_sent_forever() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let gateway = Gateway::with(|_, request| {
            request
                .ends_with("/complete")
                .then_some(Obstacle::Refusal(400, "sha256-mismatch"))
        });
        let (result, _) = store_file(&gateway, &path, &sha256, false);
        assert_eq!(result.unwrap_err().code, IpcErrorCode::UploadFailed);
        assert_eq!(gateway.requests("PUT "), 6);
    }

    #[test]
    fn a_cancel_that_meets_a_session_being_read_again_ends_the_upload() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let cancel = CancellationToken::new();
        let trip = cancel.clone();
        // The connection is back; the user cancels while the app asks for the state.
        let gateway = Gateway::with(move |number, request| {
            if request.starts_with("GET ") {
                trip.cancel();
                return Some(Obstacle::NoConnection);
            }
            (3..8).contains(&number).then_some(Obstacle::NoConnection)
        });
        let upload = Upload {
            cancel,
            ..upload(&path, &sha256)
        };
        let error = store(&client(&gateway), upload).unwrap_err();
        assert_eq!(error.reason.code, IpcErrorCode::Cancelled);
    }

    #[test]
    fn a_cancel_ends_the_wait() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 4);
        let gateway = Gateway::with(|_, request| {
            request
                .contains("/chunks/2")
                .then_some(Obstacle::NoConnection)
        });
        let (result, _) = store_file(&gateway, &path, &sha256, true);
        assert_eq!(result.unwrap_err().code, IpcErrorCode::Cancelled);
    }

    #[test]
    fn a_cancel_says_whether_the_file_may_be_stored_already() {
        for (chunks, lost, may_be_stored) in [
            // All of it was sent, and the answer did not come.
            (1, "POST uploads", true),
            (3, "/complete", true),
            // Only the first chunk of it was.
            (3, "/chunks/1", false),
        ] {
            let dir = TempDir::new().unwrap();
            let (path, sha256) = file(&dir, chunks);
            let gateway = Gateway::with(move |_, request| {
                request.ends_with(lost).then_some(Obstacle::NoAnswer)
            });
            let cancel = CancellationToken::new();
            let upload = Upload {
                cancel: cancel.clone(),
                tell: Arc::new(move |sent: Sent| {
                    if sent.waiting {
                        cancel.cancel();
                    }
                }),
                ..upload(&path, &sha256)
            };
            let error = store(&client(&gateway), upload).unwrap_err();
            assert_eq!(error.reason.code, IpcErrorCode::Cancelled);
            assert_eq!(error.may_be_stored, may_be_stored, "{lost}");
            assert_eq!(gateway.stored().len(), usize::from(may_be_stored));
        }
    }

    #[test]
    fn a_refusal_ends_the_upload_with_its_reason() {
        for (status, code, expected) in [
            (401, "unauthorized", IpcErrorCode::KeyRejected),
            (402, "insufficient-funds", IpcErrorCode::InsufficientFunds),
            (402, "account-in-arrears", IpcErrorCode::AccountInArrears),
            (402, "no-funding-grant", IpcErrorCode::StorageUnavailable),
            (
                402,
                "insufficient-storage-credit",
                IpcErrorCode::StorageUnavailable,
            ),
            (422, "storage-rejected", IpcErrorCode::StorageRejected),
            (400, "chunk-size-mismatch", IpcErrorCode::UploadFailed),
        ] {
            for refused in ["POST uploads/sessions", "PUT ", "/complete"] {
                let dir = TempDir::new().unwrap();
                let (path, sha256) = file(&dir, 3);
                let gateway = Gateway::with(move |_, request| {
                    (request == refused
                        || (refused != "POST uploads/sessions" && request.contains(refused)))
                    .then_some(Obstacle::Refusal(status, code))
                });
                let (result, told) = store_file(&gateway, &path, &sha256, false);
                assert_eq!(result.unwrap_err().code, expected, "{code} to {refused}");
                assert!(told.iter().all(|progress| !progress.waiting));
                let is_of_the_account = matches!(status, 401 | 402);
                let is_kept = is_of_the_account && refused != "POST uploads/sessions";
                assert_eq!(
                    gateway.open_sessions().len(),
                    usize::from(is_kept),
                    "{code} to {refused}"
                );
            }
        }
    }

    #[test]
    fn a_chunk_that_is_damaged_every_time_ends_the_upload() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let gateway = Gateway::with(|_, request| {
            request
                .ends_with("/chunks/1")
                .then_some(Obstacle::Refusal(400, "invalid-body"))
        });
        let (result, _) = store_file(&gateway, &path, &sha256, false);
        assert_eq!(result.unwrap_err().code, IpcErrorCode::UploadFailed);
        assert_eq!(gateway.open_sessions().len(), 0);
    }

    #[test]
    fn a_small_file_is_refused_by_the_code_of_its_entry() {
        for (code, expected) in [
            ("insufficient-funds", IpcErrorCode::InsufficientFunds),
            ("no-funding-grant", IpcErrorCode::StorageUnavailable),
            ("storage-rejected", IpcErrorCode::StorageRejected),
            ("other", IpcErrorCode::UploadFailed),
        ] {
            let kind = ResumableUploadErrorKind::UploadRejected(UploadError {
                code: code.to_string(),
                detail: String::new(),
            });
            assert_eq!(refusal(kind).code, expected);
        }
    }

    #[test]
    fn a_file_that_changed_is_not_sent() {
        for chunks in [1, 3] {
            let dir = TempDir::new().unwrap();
            let (path, sha256) = file(&dir, chunks);
            std::fs::write(&path, vec![7u8; CHUNK * chunks]).unwrap();
            let gateway = Arc::new(Gateway::default());
            let (result, _) = store_file(&gateway, &path, &sha256, false);
            assert_eq!(result.unwrap_err().code, IpcErrorCode::FileChanged);
            assert_eq!(gateway.requests(""), 0);
        }
    }

    // --- the price ----------------------------------------------------------

    #[test]
    fn a_price_that_grows_old_on_the_way_is_looked_at_again() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 4);
        let is_old = Arc::new(AtomicBool::new(false));
        let gateway = Gateway::with({
            let is_old = Arc::clone(&is_old);
            move |_, request| {
                if request.ends_with("/chunks/1") {
                    is_old.store(true, Ordering::SeqCst);
                }
                None
            }
        });
        let looks = Cell::new(0);
        let upload = Upload {
            check_price: &|| {
                looks.set(looks.get() + 1);
                is_old.store(false, Ordering::SeqCst);
                Ok(())
            },
            is_price_old: Arc::new({
                let is_old = Arc::clone(&is_old);
                move || is_old.load(Ordering::SeqCst)
            }),
            ..upload(&path, &sha256)
        };
        let stored = store(&client(&gateway), upload).unwrap();
        assert_eq!(stored.uri, Gateway::uri(&sha256));
        // Before it began, and before it was paid for.
        assert_eq!(looks.get(), 2);
        assert_eq!(gateway.requests("PUT "), 4, "no chunk is sent twice");
        assert_eq!(gateway.requests("POST uploads/sessions/"), 1);
    }

    #[test]
    fn an_upload_that_became_too_dear_can_go_on_later() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let gateway = Arc::new(Gateway::default());
        let looks = Cell::new(0);
        let upload = Upload {
            check_price: &|| {
                looks.set(looks.get() + 1);
                if looks.get() == 1 {
                    Ok(())
                } else {
                    Err(super::super::errors::price_changed())
                }
            },
            is_price_old: Arc::new({
                let gateway = Arc::clone(&gateway);
                move || gateway.requests("PUT ") > 0
            }),
            ..upload(&path, &sha256)
        };
        let error = store(&client(&gateway), upload).unwrap_err();
        assert_eq!(error.reason.code, IpcErrorCode::PriceChanged);
        assert!(!error.may_be_stored);
        assert_eq!(gateway.open_sessions().len(), 1);
        assert_eq!(gateway.charged(), 0);
    }

    #[test]
    fn a_price_that_cannot_be_learnt_now_is_waited_for() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 1);
        let gateway = Arc::new(Gateway::default());
        let looks = Cell::new(0);
        let has_waited = Arc::new(AtomicBool::new(false));
        let upload = Upload {
            check_price: &|| {
                looks.set(looks.get() + 1);
                if looks.get() < 3 {
                    let code = IpcErrorCode::QuoteUnavailable;
                    Err(IpcError::new(code, "not now"))
                } else {
                    Ok(())
                }
            },
            tell: Arc::new({
                let has_waited = Arc::clone(&has_waited);
                move |sent: Sent| {
                    has_waited.fetch_or(sent.waiting, Ordering::SeqCst);
                }
            }),
            ..upload(&path, &sha256)
        };
        assert!(store(&client(&gateway), upload).is_ok());
        assert_eq!(looks.get(), 3);
        assert!(has_waited.load(Ordering::SeqCst));
    }

    #[test]
    fn what_a_small_file_cost_is_not_known_after_an_answer_was_lost() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 1);
        for (is_lost, charged) in [(false, Some(STORAGE_COSTS)), (true, None)] {
            let mut left = usize::from(is_lost);
            let gateway = Gateway::with(move |_, _| {
                (std::mem::take(&mut left) > 0).then_some(Obstacle::NoAnswer)
            });
            let stored = store(&client(&gateway), upload(&path, &sha256)).unwrap();
            assert_eq!(stored.charged_usd_micros, charged);
            // It had the file before this upload.
            let stored = store(&client(&gateway), upload(&path, &sha256)).unwrap();
            assert_eq!(stored.charged_usd_micros, Some(0));
        }
    }

    // --- a later try --------------------------------------------------------

    #[test]
    fn a_later_try_goes_on_with_the_session_of_the_first() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let gateway = Gateway::with(|_, request| {
            request
                .ends_with("/chunks/2")
                .then_some(Obstacle::Refusal(401, "unauthorized"))
        });
        let session = Arc::new(Mutex::new(None));
        let first = Upload {
            on_session: Arc::new({
                let session = Arc::clone(&session);
                move |id: &str| *session.lock().unwrap() = Some(id.to_string())
            }),
            ..upload(&path, &sha256)
        };
        let error = store(&client(&gateway), first).unwrap_err();
        assert_eq!(error.reason.code, IpcErrorCode::KeyRejected);

        gateway.clear_the_way();
        let later = Upload {
            session_id: session.lock().unwrap().clone(),
            on_session: Arc::new(|_| panic!("the session is there")),
            ..upload(&path, &sha256)
        };
        assert_eq!(
            store(&client(&gateway), later).unwrap().uri,
            Gateway::uri(&sha256)
        );
        assert_eq!(gateway.requests("PUT "), 4, "only the last chunk again");
    }

    #[test]
    fn an_upload_that_was_cancelled_can_go_on_from_there() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 4);
        let gateway = Arc::new(Gateway::default());
        let cancel = CancellationToken::new();
        gateway.obstruct({
            let cancel = cancel.clone();
            move |_, request| {
                if request.ends_with("/chunks/2") {
                    cancel.cancel();
                }
                None
            }
        });
        let first = Upload {
            cancel,
            ..upload(&path, &sha256)
        };
        let error = store(&client(&gateway), first).unwrap_err();
        assert_eq!(error.reason.code, IpcErrorCode::Cancelled);
        assert!(!error.may_be_stored);
        let sessions = gateway.open_sessions();
        assert_eq!(sessions.len(), 1);

        gateway.clear_the_way();
        let later = Upload {
            session_id: sessions.first().cloned(),
            ..upload(&path, &sha256)
        };
        assert!(store(&client(&gateway), later).is_ok());
        assert_eq!(gateway.requests("PUT "), 4, "no chunk is sent twice");
    }

    #[test]
    fn a_later_try_after_the_session_ran_out_opens_a_new_one_and_tells_it() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let gateway = Arc::new(Gateway::default());
        let told = Arc::new(Mutex::new(None));
        let later = Upload {
            session_id: Some("before".to_string()),
            on_session: Arc::new({
                let told = Arc::clone(&told);
                move |id: &str| *told.lock().unwrap() = Some(id.to_string())
            }),
            ..upload(&path, &sha256)
        };
        assert_eq!(
            store(&client(&gateway), later).unwrap().uri,
            Gateway::uri(&sha256)
        );
        let told = told.lock().unwrap().clone().unwrap();
        assert!(gateway.open_sessions().contains(&told));
    }

    #[test]
    fn a_file_that_changed_since_its_first_chunks_is_not_stored() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        let gateway = Gateway::with(|_, request| {
            request
                .contains("/chunks/2")
                .then_some(Obstacle::NoConnection)
        });
        let (result, _) = store_file(&gateway, &path, &sha256, true);
        assert_eq!(result.unwrap_err().code, IpcErrorCode::Cancelled);
        let session_id = gateway.open_sessions().pop();
        assert!(session_id.is_some());

        gateway.clear_the_way();
        std::fs::write(&path, vec![7u8; CHUNK * 3]).unwrap();
        let later = Upload {
            session_id,
            ..upload(&path, &sha256)
        };
        let error = store(&client(&gateway), later).unwrap_err();
        assert_eq!(error.reason.code, IpcErrorCode::FileChanged);
        assert_eq!(gateway.open_sessions().len(), 0);
    }

    #[test]
    fn a_file_that_is_gone_is_told_as_that() {
        let dir = TempDir::new().unwrap();
        let (path, sha256) = file(&dir, 3);
        std::fs::remove_file(&path).unwrap();
        let gateway = Arc::new(Gateway::default());
        let (result, _) = store_file(&gateway, &path, &sha256, false);
        assert_eq!(result.unwrap_err().code, IpcErrorCode::FileUnavailable);
        assert_eq!(gateway.requests(""), 0);
    }
}
