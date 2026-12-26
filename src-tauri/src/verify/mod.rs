//! The standalone public verifier.
//!
//! It checks the structure of a record, its signatures and, online, its content,
//! and trusts neither the publisher nor any gateway. It has no keys: a sealed file
//! is compared only when a recipient opens it. [`VerifyAnswerDto`] says for every
//! file whether it was compared, and if not, why.

mod answer;
mod bounds;
mod certificate;

#[cfg(test)]
mod tests;

pub use answer::VerifyAnswerDto;
pub(crate) use certificate::not_a_certificate;
pub use certificate::{check_certificate, CertificateAnswerDto, MAX_CERTIFICATE_BYTES};

use cardanowall::verifier::fetch::{FetchTransport, DENY_HOSTS_DEFAULT};
use cardanowall::verifier::{
    verify_resolved, verify_tx, Profile, VerifyProgress, VerifyResolvedInput, VerifyRunError,
    VerifyTxInput,
};

use crate::db::models::DbRecord;
use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::network::DeploymentNetwork;
use crate::watch::{Phase, Watch};

use bounds::Bounds;

/// Verify a transaction from public sources: its metadata from an explorer of
/// `network`, its content from Arweave.
///
/// `watch` is asked before every request and between the pieces of a download, and hears
/// how much of the content has arrived.
///
/// # Errors
///
/// [`IpcErrorCode::Cancelled`] once it said no: a check that was given up has no answer.
pub fn verify_online(
    tx_hash: &str,
    network: DeploymentNetwork,
    watch: &Watch<'_>,
) -> Result<VerifyAnswerDto, IpcError> {
    verify_over(&crate::web::Transport::new(), tx_hash, network, watch)
}

/// [`verify_online`], every request of it through `transport`.
fn verify_over(
    transport: &dyn FetchTransport,
    tx_hash: &str,
    network: DeploymentNetwork,
    watch: &Watch<'_>,
) -> Result<VerifyAnswerDto, IpcError> {
    let cancelled = || !watch.may_continue();
    let bounds = Bounds::new(transport);
    let follow = |progress: VerifyProgress<'_>| {
        bounds.weigh(&progress);
        watch.report(Phase::Downloading, progress.received, progress.total);
    };
    let mut input = VerifyTxInput::new(tx_hash);
    input.profile = PROFILE;
    input.cardano_network = network.cardano_network();
    input.cardano_gateway_chain = network.koios_chain();
    input.deny_hosts = Some(
        DENY_HOSTS_DEFAULT
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    );
    input.limits = Bounds::limits();
    input.fetch_outbound = Some(&bounds);
    input.on_progress = Some(&follow);
    input.cancel = Some(&cancelled);
    match verify_tx(&input) {
        Ok(report) => Ok(VerifyAnswerDto::of(
            &report,
            network,
            Some(&bounds.lists_cut()),
        )),
        Err(VerifyRunError::Cancelled) => Err(IpcError::new(
            IpcErrorCode::Cancelled,
            "The operation was cancelled.",
        )),
        Err(VerifyRunError::Input(_) | VerifyRunError::Callback(_)) => Err(IpcError::internal()),
    }
}

/// Verify the stored copy of a record without any network access.
///
/// The bytes of the record prove its structure and its signatures. Its place on
/// chain is what the gateway reported when the record was synced.
///
/// # Errors
///
/// Returns an internal error if the verifier refuses its input, which it does not
/// for a depth of at least one block.
pub fn verify_offline(record: &DbRecord, body: &[u8]) -> Result<VerifyAnswerDto, IpcError> {
    let depth = u64::try_from(record.num_confirmations).unwrap_or(0);
    // The verifier knows no record outside a block. One block deep is as far from final
    // as it can express.
    let mut input = resolved_input(record, body, depth.max(1));
    input.fetch_content = false;
    let report = verify_resolved(&input).map_err(|_| IpcError::internal())?;

    let mut answer = VerifyAnswerDto::of(&report, record.network, None);
    answer.confirmations = Some(u32::try_from(depth).unwrap_or(u32::MAX));
    answer.block_time = Some(record.block_time.to_string());
    Ok(answer)
}

/// The profile of every run. It covers the structure of an encryption envelope, and no
/// run here decrypts.
const PROFILE: Profile = Profile::Sealed;

/// The record `body` as the row of the mirror places it on chain, `depth` blocks deep.
fn resolved_input(record: &DbRecord, body: &[u8], depth: u64) -> VerifyResolvedInput<'static> {
    let block_time = u64::try_from(record.block_time).unwrap_or(0);
    let mut input = VerifyResolvedInput::new(&record.tx_hash, body.to_vec(), depth, block_time);
    input.profile = PROFILE;
    input.cardano_network = record.network.cardano_network();
    input
}
