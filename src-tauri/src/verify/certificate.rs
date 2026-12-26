//! Checking an inclusion certificate: a file by which anyone can prove that one hash was in
//! a published list.
//!
//! First its own arithmetic: every hash it speaks of has to fold to the root of the list.
//! Then the chain: the transaction it names has to carry a record with that root. What the
//! file says of the time or of where to look counts for nothing. The time in the answer is
//! the one the explorers gave.

use cardanowall::certificate::{
    confirm_inclusion_certificate, read_inclusion_certificate, ConfirmInclusionCertificateOptions,
    InclusionCertificateConfirmReason as Reason, InclusionCertificateConfirmResult,
    InclusionCertificateConfirmState as State,
};
use cardanowall::verifier::fetch::{FetchTransport, DENY_HOSTS_DEFAULT};
use cardanowall::verifier::VerifyRunError;
use serde::Serialize;
use specta::Type;

use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::network::DeploymentNetwork;
use crate::watch::Watch;

/// The most bytes that are taken for a certificate: one for ten thousand files of a list as
/// long fits. What is read takes several times as much in memory.
pub const MAX_CERTIFICATE_BYTES: usize = 16 * 1024 * 1024;

/// What is known about a certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum CertificateStateDto {
    /// Everything it says is so.
    Confirmed,
    /// It is wrong.
    Rejected,
    /// Its arithmetic is right, and the chain could not be asked.
    Unconfirmed,
}

/// Why a certificate is not confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum CertificateReasonDto {
    /// Its arithmetic does not lead from each of its hashes to the list it names.
    WrongProof,
    /// The transaction carries no record.
    NoRecord,
    /// The record of the transaction breaks the standard.
    RecordInvalid,
    /// The record of the transaction has no such list.
    ListNotInRecord,
    /// The time it names is not that of the block.
    OtherTime,
    /// The public explorers know no such transaction.
    TxNotFound,
    /// No public explorer answered.
    ExplorersUnreachable,
    /// What the public explorers returned is not the transaction that was asked for.
    ExplorersUntrustworthy,
    /// The record is not deep enough on chain yet.
    NotFinal,
}

/// One hash that the certificate is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct CertificateEntryDto {
    /// The hash, as the file has it.
    pub hash_hex: String,
    /// How it was made of a file, if the certificate says.
    pub hash_alg: Option<String>,
    /// What its author calls it. Nobody but them vouches for it.
    pub label: Option<String>,
    /// Whether the certificate proves that it is in the list. One it does not prove may be
    /// there nevertheless.
    pub is_proven: bool,
}

/// What a check of a certificate found. All of it is public.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct CertificateAnswerDto {
    pub state: CertificateStateDto,
    pub reason: Option<CertificateReasonDto>,
    /// The hashes it is about, at least one.
    pub entries: Vec<CertificateEntryDto>,
    /// How many hashes the list has, by the certificate.
    pub list_size: String,
    /// The root of the list, in hex.
    pub root_hex: String,
    /// The transaction it names, in lowercase hex.
    pub tx_hash: String,
    /// The time of the block in unix seconds, as the explorers gave it. Only when the
    /// record there has the list.
    pub block_time: Option<String>,
    /// How deep the transaction is, known when the time is.
    pub confirmations: Option<u32>,
    /// The network it names, whose explorers were asked.
    pub network: DeploymentNetwork,
}

/// Check the certificate `text` on the network it names.
///
/// # Errors
///
/// [`IpcErrorCode::InvalidParams`] when it is no certificate, and
/// [`IpcErrorCode::Cancelled`] once `watch` said no.
pub fn check_certificate(text: &str, watch: &Watch<'_>) -> Result<CertificateAnswerDto, IpcError> {
    check_over(&crate::web::Transport::new(), text, watch)
}

/// [`check_certificate`], every request of it through `transport`.
pub(super) fn check_over(
    transport: &dyn FetchTransport,
    text: &str,
    watch: &Watch<'_>,
) -> Result<CertificateAnswerDto, IpcError> {
    if text.len() > MAX_CERTIFICATE_BYTES {
        return Err(not_a_certificate());
    }
    let mut value: serde_json::Value =
        serde_json::from_str(text).map_err(|_| not_a_certificate())?;
    let certificate = read_inclusion_certificate(&value).map_err(|_| not_a_certificate())?;
    // Each network has explorers of its own, and those of one say nothing of another.
    let network = DeploymentNetwork::from_health(&certificate.anchor.network);
    let network = network.ok_or_else(not_a_certificate)?;
    // The verifier has one name for all test networks.
    value["anchor"]["network"] = network.cardano_network().name().into();
    let InclusionCertificateConfirmResult {
        math,
        state,
        reason,
        chain,
        ..
    } = confirm(transport, &value, network, watch)?;
    let reason = if math.ok {
        reason.map(reason_of)
    } else {
        Some(CertificateReasonDto::WrongProof)
    };

    // Whether a hash is in the list is what the arithmetic says, not the file.
    let entries = certificate.items.iter().zip(&math.items);
    let entries = entries.map(|(item, verdict)| CertificateEntryDto {
        hash_hex: item.leaf.to_lowercase(),
        hash_alg: item.leaf_alg.clone(),
        label: item.label.clone(),
        is_proven: verdict.verified,
    });
    let depth = |chain: u64| u32::try_from(chain).unwrap_or(u32::MAX);
    Ok(CertificateAnswerDto {
        state: match state {
            State::Confirmed => CertificateStateDto::Confirmed,
            State::Rejected => CertificateStateDto::Rejected,
            State::Unconfirmed => CertificateStateDto::Unconfirmed,
        },
        reason,
        entries: entries.collect(),
        list_size: certificate.merkle.tree_size.to_string(),
        root_hex: certificate.merkle.root.to_lowercase(),
        tx_hash: certificate.anchor.tx_hash.to_lowercase(),
        block_time: chain.as_ref().map(|chain| chain.block_time.to_string()),
        confirmations: chain.map(|chain| depth(chain.confirmation_depth)),
        network,
    })
}

/// Hold the certificate `value` against the chain of `network`.
fn confirm(
    transport: &dyn FetchTransport,
    value: &serde_json::Value,
    network: DeploymentNetwork,
    watch: &Watch<'_>,
) -> Result<InclusionCertificateConfirmResult, IpcError> {
    let cancelled = || !watch.may_continue();
    let options = ConfirmInclusionCertificateOptions {
        cardano_network: network.cardano_network(),
        cardano_gateway_chain: network.koios_chain(),
        deny_hosts: Some(DENY_HOSTS_DEFAULT.map(String::from).to_vec()),
        cancel: Some(&cancelled),
        fetch_outbound: Some(transport),
        ..ConfirmInclusionCertificateOptions::default()
    };
    confirm_inclusion_certificate(value, &options).map_err(|error| match error {
        VerifyRunError::Cancelled => {
            IpcError::new(IpcErrorCode::Cancelled, "The operation was cancelled.")
        }
        VerifyRunError::Input(_) | VerifyRunError::Callback(_) => IpcError::internal(),
    })
}

fn reason_of(reason: Reason) -> CertificateReasonDto {
    match reason {
        Reason::MetadataNotFound => CertificateReasonDto::NoRecord,
        Reason::RecordInvalid => CertificateReasonDto::RecordInvalid,
        Reason::RootNotInRecord | Reason::TreeSizeMismatch => CertificateReasonDto::ListNotInRecord,
        Reason::BlockTimeMismatch => CertificateReasonDto::OtherTime,
        Reason::TxNotFound => CertificateReasonDto::TxNotFound,
        // It is asked on the network it names, so the two never differ.
        Reason::ProviderUnavailable | Reason::NetworkMismatch => {
            CertificateReasonDto::ExplorersUnreachable
        }
        Reason::TxIntegrityMismatch => CertificateReasonDto::ExplorersUntrustworthy,
        Reason::InsufficientConfirmations => CertificateReasonDto::NotFinal,
    }
}

/// The text is not JSON, or a field is missing or malformed, or it is of another format,
/// tree algorithm or chain.
pub(crate) fn not_a_certificate() -> IpcError {
    IpcError::new(
        IpcErrorCode::InvalidParams,
        "This is not an inclusion certificate.",
    )
}
