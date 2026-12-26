//! The way to the gateway for a publication, which an upload can be held back on.
//!
//! An upload that stops is not over: the user can continue it, and so does the app once it
//! has looked at the price again. But the client deletes the session of an upload that is
//! cancelled, and gigabytes would have to be sent again. So it is not told of a cancel. What
//! it sends next is held back here, which ends the upload and leaves the session as it is.

use std::ops::Deref;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cardanowall::client::{
    ClientError, ClientResponse, ClientTransport, Clock, Label309Client, Label309ClientConfig,
    RequestBody, ReqwestClientTransport, ResumableUploadError, ResumableUploadErrorKind,
    ResumableUploadInput, ResumableUploadResult,
};
use cardanowall::verifier::fetch::{HttpMethod, OutboundError};

use crate::ipc::error::IpcError;
use crate::worker::CancellationToken;

/// How often a wait looks for a cancel.
const CANCEL_CHECK: Duration = Duration::from_millis(100);

/// Whether what the user agreed to pay has to be looked at again.
pub(super) type IsPriceOld = Arc<dyn Fn() -> bool + Send + Sync>;

/// The upload that is under way.
struct Passing {
    cancel: CancellationToken,
    is_price_old: IsPriceOld,
    /// Whether the request was let through that has the file stored and paid for.
    was_end_sent: bool,
}

#[derive(Default)]
struct Gate(Mutex<Option<Passing>>);

impl Gate {
    fn passing(&self) -> MutexGuard<'_, Option<Passing>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_cancelled(&self) -> bool {
        let passing = self.passing();
        passing
            .as_ref()
            .is_some_and(|upload| upload.cancel.is_cancelled())
    }

    /// Whether a request may be sent now. `is_end` is whether it is the one that has the
    /// file stored and paid for.
    fn lets_through(&self, is_end: bool) -> bool {
        let mut passing = self.passing();
        let Some(upload) = passing.as_mut() else {
            return true;
        };
        if upload.cancel.is_cancelled() || (is_end && (upload.is_price_old)()) {
            return false;
        }
        upload.was_end_sent |= is_end;
        true
    }
}

struct Gated<T> {
    gate: Arc<Gate>,
    way: T,
}

impl<T: ClientTransport> ClientTransport for Gated<T> {
    fn send(
        &self,
        url: &str,
        method: HttpMethod,
        headers: &[(String, String)],
        body: &RequestBody<'_>,
        timeout: Duration,
    ) -> Result<ClientResponse, OutboundError> {
        // A small file is one request. A large one is paid for when its session is completed.
        let is_end = matches!(method, HttpMethod::Post)
            && (url.ends_with("/poe/uploads") || url.ends_with("/complete"));
        if self.gate.lets_through(is_end) {
            self.way.send(url, method, headers, body, timeout)
        } else {
            Err(OutboundError::Cancelled)
        }
    }
}

/// Waits like any other clock, and no longer than until the upload is cancelled.
struct GatedClock(Arc<Gate>);

impl Clock for GatedClock {
    fn sleep(&self, duration: Duration) {
        let mut left = duration;
        while !left.is_zero() && !self.0.is_cancelled() {
            let slice = left.min(CANCEL_CHECK);
            std::thread::sleep(slice);
            left -= slice;
        }
    }
}

/// A client of a gateway whose uploads can be stopped and continued.
pub struct GatedClient {
    client: Label309Client,
    gate: Arc<Gate>,
}

impl Deref for GatedClient {
    type Target = Label309Client;

    fn deref(&self) -> &Label309Client {
        &self.client
    }
}

impl GatedClient {
    /// The client of the gateway at `base_url`.
    ///
    /// # Errors
    ///
    /// An internal error for an address or a key that cannot be used.
    pub fn new(base_url: &str, api_key: Option<String>) -> Result<Self, IpcError> {
        Self::over(base_url, api_key, ReqwestClientTransport::new(), |gate| {
            Box::new(GatedClock(gate))
        })
    }

    /// The same without a wait, over a way of its own.
    #[cfg(test)]
    pub(super) fn without_a_wait(
        base_url: &str,
        way: impl ClientTransport + 'static,
        clock: impl Clock + 'static,
    ) -> Self {
        Self::over(base_url, Some("k".to_string()), way, |_| Box::new(clock)).unwrap()
    }

    fn over(
        base_url: &str,
        api_key: Option<String>,
        way: impl ClientTransport + 'static,
        clock: impl FnOnce(Arc<Gate>) -> Box<dyn Clock>,
    ) -> Result<Self, IpcError> {
        let gate = Arc::new(Gate::default());
        let config = Label309ClientConfig {
            api_key: api_key.filter(|key| !key.is_empty()),
            base_url: Some(base_url.to_string()),
            ..Label309ClientConfig::default()
        };
        let way = Gated {
            gate: Arc::clone(&gate),
            way,
        };
        let client = Label309Client::with_transport(config, Box::new(way))
            .map_err(|_| IpcError::internal())?
            .with_clock(clock(Arc::clone(&gate)));
        Ok(Self { client, gate })
    }

    /// Upload until that is over, `cancel` is cancelled, or the file is all there and would
    /// be paid for while `is_price_old`. Returns how it ended, and whether the request was
    /// sent that has the file stored and paid for.
    pub(super) fn upload(
        &self,
        input: &ResumableUploadInput,
        cancel: &CancellationToken,
        is_price_old: &IsPriceOld,
    ) -> (Result<ResumableUploadResult, ResumableUploadError>, bool) {
        *self.gate.passing() = Some(Passing {
            cancel: cancel.clone(),
            is_price_old: Arc::clone(is_price_old),
            was_end_sent: false,
        });
        let result = self.client.poe().upload_resumable(input);
        let passed = self.gate.passing().take();
        (result, passed.is_some_and(|upload| upload.was_end_sent))
    }
}

/// Whether an upload ended because its next request was held back.
pub(super) fn was_held_back(ended_by: &ResumableUploadErrorKind) -> bool {
    match ended_by {
        ResumableUploadErrorKind::Interrupted(cause) => was_held_back(cause),
        ResumableUploadErrorKind::Http(ClientError::Outbound(OutboundError::Cancelled)) => true,
        _ => false,
    }
}
