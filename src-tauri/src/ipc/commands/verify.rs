//! Checking what others published: a record by its transaction, and an inclusion
//! certificate.
//!
//! Neither check has keys or trusts anybody. Both ask public explorers, so they go through
//! the download queue: the window names each before it starts, hears how far it is
//! ([`DownloadProgressChanged`](crate::ipc::events::DownloadProgressChanged)), and can
//! [cancel](super::open::cancel_download) it.

use std::io::Read as _;
use std::path::Path;

use serde::Deserialize;
use specta::Type;
use tauri::{AppHandle, Manager as _, State};

use crate::downloads::DownloadPurpose;
use crate::files::{self, FileId};
use crate::ipc::commands::files::unavailable;
use crate::ipc::commands::open::{announcer, begin_download, map_worker_err, not_stored, WAITING};
use crate::ipc::commands::{shown, with_state};
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::network::DeploymentNetwork;
use crate::state::AppState;
use crate::verify::{
    not_a_certificate, CertificateAnswerDto, VerifyAnswerDto, MAX_CERTIFICATE_BYTES,
};
use crate::watch::{Phase, Step, Watch};

/// Verify a record by the hash of its transaction.
///
/// Public: the verifier holds no keys and answers with public facts. `online` reads the
/// transaction from a public explorer and the content from where the record says it is.
/// Otherwise the copy of the record on this device is verified.
///
/// `network` is the one the transaction is on, as far as the window knows it, and otherwise
/// that of the active gateway.
#[tauri::command]
pub async fn verify_record(
    app: AppHandle,
    state: State<'_, AppState>,
    download_id: String,
    tx_hash: String,
    network: Option<DeploymentNetwork>,
    online: bool,
) -> Result<VerifyAnswerDto, IpcError> {
    let tx_hash = tx_hash.trim().to_lowercase();
    if !is_tx_hash(&tx_hash) {
        return Err(IpcError::new(
            IpcErrorCode::InvalidParams,
            "A transaction hash must be 64 hexadecimal characters.",
        ));
    }
    if online {
        // When the check gets its turn, another gateway may be active.
        let network = match network {
            Some(named) => named,
            None => with_state(&app, |_, state| Ok(state.active_network())).await?,
        };
        let of = format!("{tx_hash} on {}", network.as_str());
        return ask_the_chain(&app, &state, &download_id, &of, move |watch| {
            crate::verify::verify_online(&tx_hash, network, watch)
        })
        .await;
    }
    let download = begin_download(&state, &download_id, DownloadPurpose::Verify)?;
    let job_app = app.clone();
    state
        .worker()
        .run(download.cancel_token().clone(), move |_| {
            let state = job_app.state::<AppState>();
            let conn = state.db().get().map_err(|_| IpcError::internal())?;
            let shown = shown(&conn)?;
            if network.is_some_and(|named| shown.network != Some(named)) {
                return Err(not_stored());
            }
            let stored = crate::db::records::get_with_body(&conn, shown, &tx_hash);
            let stored = stored.map_err(|_| IpcError::internal())?;
            let (record, body) = stored.ok_or_else(not_stored)?;
            drop(conn);
            crate::verify::verify_offline(&record, &body)
        })
        .await
        .map_err(map_worker_err)?
}

/// Where a certificate is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum CertificateSourceDto {
    /// A file the user chose.
    File(FileId),
    /// What the user pasted.
    Text(String),
}

/// Check an inclusion certificate: its own arithmetic, and whether the chain has the list
/// it speaks of.
///
/// Public: it is a file for anyone to check.
///
/// # Errors
///
/// [`IpcErrorCode::InvalidParams`] when it is no certificate, and
/// [`IpcErrorCode::FileUnavailable`] when the file cannot be opened.
#[tauri::command]
pub async fn check_certificate(
    app: AppHandle,
    state: State<'_, AppState>,
    download_id: String,
    source: CertificateSourceDto,
) -> Result<CertificateAnswerDto, IpcError> {
    let path = match &source {
        CertificateSourceDto::File(file) => {
            Some(state.files().get(*file).ok_or_else(unavailable)?.path)
        }
        CertificateSourceDto::Text(_) => None,
    };
    let of = format!("certificate {download_id}");
    ask_the_chain(&app, &state, &download_id, &of, move |watch| {
        let text = match (source, path) {
            (CertificateSourceDto::Text(text), _) => text,
            (_, Some(path)) => read_certificate(&path)?,
            (_, None) => return Err(unavailable()),
        };
        crate::verify::check_certificate(&text, watch)
    })
    .await
}

/// Open a transaction in a public explorer of `network`, or of the active gateway's network
/// if the window knows of none, in the browser of the system. The window has no way of its
/// own to open an address.
#[tauri::command]
pub async fn open_in_explorer(
    app: AppHandle,
    tx_hash: String,
    network: Option<DeploymentNetwork>,
) -> Result<(), IpcError> {
    use tauri_plugin_opener::OpenerExt as _;
    if !is_tx_hash(&tx_hash) {
        return Err(IpcError::new(
            IpcErrorCode::InvalidParams,
            "A transaction hash must be 64 hexadecimal characters.",
        ));
    }
    // The system is waited for until it has the address.
    with_state(&app, move |app, state| {
        let network = network.unwrap_or_else(|| state.active_network());
        let [address, _] = network.explorer_urls(&tx_hash);
        app.opener()
            .open_url(address, None::<&str>)
            .map_err(|_| IpcError::internal())
    })
    .await
}

fn is_tx_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Run a check that asks public explorers in the download queue. `of` names what it is
/// about.
async fn ask_the_chain<T: Send + 'static>(
    app: &AppHandle,
    state: &AppState,
    download_id: &str,
    of: &str,
    check: impl FnOnce(&Watch<'_>) -> Result<T, IpcError> + Send + 'static,
) -> Result<T, IpcError> {
    let download = begin_download(state, download_id, DownloadPurpose::Verify)?;
    let cancel = download.cancel_token().clone();
    let announce = announcer(app, download_id);
    let announce_wait = announce.clone();
    state
        .downloads()
        .run(
            &download,
            of,
            move || announce_wait(WAITING),
            move || {
                announce(Step {
                    phase: Phase::Downloading,
                    ..WAITING
                });
                let may_continue = || !cancel.is_cancelled();
                check(&Watch::new(&may_continue, &announce))
            },
        )
        .await
        .map_err(map_worker_err)?
}

fn read_certificate(path: &Path) -> Result<String, IpcError> {
    let file = files::open_regular(path).map_err(|_| unavailable())?;
    let mut text = String::new();
    // One more, by which one that is too long is known.
    file.take(MAX_CERTIFICATE_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| not_a_certificate())?;
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_can_be_no_certificate_is_not_read_to_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let read = |name: &str, content: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, content).unwrap();
            read_certificate(&path).map_err(|error| error.code)
        };
        assert_eq!(read("small", b"{}"), Ok("{}".to_string()));
        let long = vec![b' '; MAX_CERTIFICATE_BYTES + 9];
        assert_eq!(
            read("long", &long).unwrap().len(),
            MAX_CERTIFICATE_BYTES + 1
        );
        assert_eq!(read("no text", &[0xff]), Err(IpcErrorCode::InvalidParams));
        for elsewhere in [dir.path(), &dir.path().join("gone")] {
            let error = read_certificate(elsewhere).unwrap_err();
            assert_eq!(error.code, IpcErrorCode::FileUnavailable);
        }
    }
}
