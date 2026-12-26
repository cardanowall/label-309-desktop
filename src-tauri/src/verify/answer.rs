//! What one run of the public verifier found, in the terms the app shows.
//!
//! The SDK's report is written for machines and for every implementation of the
//! standard. A claim it did not check reads `not_checked`, whatever the cause. To a
//! person the causes are different answers: a sealed file can be compared by its
//! recipient, a record of a bare hash has no copy to compare, an offline check never
//! tried. This module tells them apart, so that the app never says more than the run
//! established.

use std::collections::BTreeSet;

use cardanowall::cbor::encode_canonical_cbor;
use cardanowall::poe_standard::{ErrorCode, PathSegment, Severity};
use cardanowall::verifier::fetch::HttpCallRecord;
use cardanowall::verifier::types::{
    ChainFactSource, ContentCheck, SigFailureReason, SignatureCheck, SignerType, Verdict,
    VerifierIssue, VerifyReport,
};
use serde::Serialize;
use specta::Type;

use crate::ipc::commands::record_detail::HashEntryDto;
use crate::network::DeploymentNetwork;
use crate::publish::record::hex_sha256;

/// The overall outcome of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum VerifyVerdictDto {
    /// Nothing that was checked speaks against the record.
    Valid,
    /// The record is not deep enough on chain yet, so nothing about it is final.
    Pending,
    /// The record itself is wrong.
    Failed,
    /// A check that is needed could not be made. This says nothing about the record.
    Unverifiable,
}

/// Why a record failed or could not be verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum VerifyReasonDto {
    /// The content is not the one the record commits to.
    ContentMismatch,
    /// A signature does not verify.
    SignatureInvalid,
    /// The transaction carries no Label 309 record.
    NoRecord,
    /// The record breaks the standard; `VerifyAnswerDto::blocking_issue` says how.
    RecordInvalid,
    /// The public explorers know no such transaction.
    TxNotFound,
    /// No public explorer answered.
    ExplorersUnreachable,
    /// What the public explorers returned is not the transaction that was asked for.
    ExplorersUntrustworthy,
    /// The record's content could not be obtained, so there was nothing to compare.
    ContentUnavailable,
}

/// What is known about one content commitment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum ContentStateDto {
    /// The content was obtained and matches.
    Matches,
    /// The content was obtained and does not match.
    Mismatch,
    /// Sealed: only a recipient can compare it, after opening it.
    Sealed,
    /// The record names no copy of the content.
    NoCopy,
    /// The record is not final yet, so nothing was compared.
    NotFinal,
    /// The check was offline and did not look for a copy.
    Offline,
    /// The copy is larger than this app downloads for a check.
    TooLarge,
    /// The storage gateways returned something else. It cannot be told whether they
    /// or the record are to blame.
    WrongCopy,
    /// The copy is in a storage this app does not download from.
    OtherStorage,
    /// No copy could be downloaded.
    Unavailable,
}

/// What a content commitment stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum ContentKindDto {
    /// One file.
    File,
    /// A Merkle commitment to a list of files or hashes.
    List,
}

/// One content commitment of the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ContentAnswerDto {
    /// A file or a list.
    pub kind: ContentKindDto,
    /// The position among the record's commitments of this kind.
    pub index: u32,
    /// The hashes the record has of it: of a list, its root.
    pub hashes: Vec<HashEntryDto>,
    /// What is known about it.
    pub state: ContentStateDto,
}

/// What is known about one signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum SignatureVerdictDto {
    /// It verifies.
    Valid,
    /// It does not verify.
    Invalid,
    /// It uses an algorithm this app does not implement.
    Unsupported,
    /// The signer's key could not be determined.
    Unresolved,
}

/// Where the key of a verified signature came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum SignerKeySourceDto {
    /// The signature names the key itself.
    Record,
    /// A Cardano wallet signed.
    Wallet,
}

/// One signature of the record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct SignatureAnswerDto {
    /// What is known about it.
    pub verdict: SignatureVerdictDto,
    /// The signer's Ed25519 key in lowercase hex. Only for a valid signature: for
    /// any other the key is a claim nobody has proven.
    pub signer_pub: Option<String>,
    /// Where that key came from.
    pub key_source: Option<SignerKeySourceDto>,
}

/// Whether the record is signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum SignedDto {
    /// At least one signature verifies.
    Signed,
    /// The record carries no signature.
    Unsigned,
    /// It carries signatures, and none of them was verified.
    NotVerified,
}

/// How serious a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum IssueSeverityDto {
    /// It decides the verdict.
    Error,
    /// It does not, but is worth knowing.
    Warning,
    /// A note.
    Info,
}

/// One finding of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct VerifyIssueDto {
    /// The code the standard gives it.
    pub code: String,
    /// How serious it is.
    pub severity: IssueSeverityDto,
    /// The verifier's own English explanation.
    pub message: String,
    /// What in the record it is about, like `items.0.uris.1`. Empty when it is about the
    /// record as a whole or the transaction.
    pub path: String,
}

/// What one public explorer said about when the transaction was published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct ChainSourceDto {
    /// Its address.
    pub url: String,
    /// The time of the block, in unix seconds as a decimal string.
    pub block_time: String,
    /// How deep the transaction is, as a decimal string.
    pub confirmations: String,
}

/// One request of the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct VerifyRequestDto {
    /// The address that was asked.
    pub url: String,
    /// The HTTP status of the answer. `None` when there was none that could be used.
    pub status: Option<u16>,
    /// How many bytes of the answer were read, as a decimal string.
    pub bytes: String,
}

/// What one run of the public verifier found. Holds only public facts: the
/// verifier has no keys and decrypts nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct VerifyAnswerDto {
    /// The transaction, in lowercase hex.
    pub tx_hash: String,
    /// The SHA-256 of the record's bytes (hex). `None` if no record could be read.
    pub record_sha256: Option<String>,
    /// Whether the chain and the storage were asked. If not, the record and its
    /// place on chain are as the gateway reported them.
    pub online: bool,
    /// The overall outcome.
    pub verdict: VerifyVerdictDto,
    /// Why, when the verdict is `failed` or `unverifiable`.
    pub reason: Option<VerifyReasonDto>,
    /// The finding behind a `record-invalid` reason.
    pub blocking_issue: Option<VerifyIssueDto>,
    /// Whether the record is signed. `None` if no record could be read.
    pub signed: Option<SignedDto>,
    /// Every content commitment of the record: files first, then lists.
    pub contents: Vec<ContentAnswerDto>,
    /// Every signature that was looked at.
    pub signatures: Vec<SignatureAnswerDto>,
    /// Every finding of the run.
    pub issues: Vec<VerifyIssueDto>,
    /// The explorers that had the transaction, with what each of them said. None when
    /// nothing was asked.
    pub chain_sources: Vec<ChainSourceDto>,
    /// Every request of the run, in the order they were made.
    pub requests: Vec<VerifyRequestDto>,
    /// The time of the block, in unix seconds as a decimal string.
    pub block_time: Option<String>,
    /// The slot of the block, as a decimal string.
    pub block_slot: Option<String>,
    /// How deep the transaction is.
    pub confirmations: Option<u32>,
    /// How deep it has to be to count as final.
    pub confirmations_needed: u32,
    /// The network the transaction is on, or was looked for on.
    pub network: DeploymentNetwork,
}

impl VerifyAnswerDto {
    /// Project `report` into an answer. `fetched` is given when the run was allowed to
    /// fetch, and holds the positions of the lists it left as too large. `network` is the one
    /// that was asked.
    #[must_use]
    pub fn of(
        report: &VerifyReport,
        network: DeploymentNetwork,
        fetched: Option<&BTreeSet<usize>>,
    ) -> Self {
        let contents = contents_of(report, fetched);
        let signatures: Vec<_> = report
            .record_signatures
            .iter()
            .flatten()
            .map(signature_of)
            .collect();
        // The verifier does not know of the limit for lists. It saw a copy that broke off,
        // which is no more than a warning where something else was compared.
        let is_list_left = contents.iter().any(|content| {
            content.kind == ContentKindDto::List && content.state == ContentStateDto::TooLarge
        });
        let (reason, blocking) = reason_of(report, &contents);
        let (verdict, reason) = if is_list_left && report.verdict == Verdict::Valid {
            let reason = Some(VerifyReasonDto::ContentUnavailable);
            (Verdict::Unverifiable, reason)
        } else {
            (report.verdict, reason)
        };
        Self {
            tx_hash: report.tx_hash.clone(),
            // A record that passed has one encoding only: the bytes it was read from.
            record_sha256: report
                .record
                .as_ref()
                .and_then(|record| encode_canonical_cbor(&record.to_cbor()).ok())
                .map(|bytes| hex_sha256(&bytes)),
            online: fetched.is_some(),
            verdict: match verdict {
                Verdict::Valid => VerifyVerdictDto::Valid,
                Verdict::Pending => VerifyVerdictDto::Pending,
                Verdict::Failed => VerifyVerdictDto::Failed,
                Verdict::Unverifiable => VerifyVerdictDto::Unverifiable,
            },
            reason,
            blocking_issue: blocking.map(issue_of),
            signed: signed_of(report, &signatures),
            contents,
            signatures,
            issues: report.issues.iter().map(issue_of).collect(),
            chain_sources: chain_sources_of(report),
            requests: report.audit_trail.iter().map(request_of).collect(),
            block_time: report.block_time.map(|t| t.to_string()),
            block_slot: report.block_slot.map(|s| s.to_string()),
            confirmations: report
                .confirmation_depth
                .map(|depth| u32::try_from(depth).unwrap_or(u32::MAX)),
            confirmations_needed: report.confirmation_threshold,
            // The report tells no more than whether it is the mainnet.
            network,
        }
    }
}

fn contents_of(report: &VerifyReport, fetched: Option<&BTreeSet<usize>>) -> Vec<ContentAnswerDto> {
    let Some(record) = &report.record else {
        return Vec::new();
    };
    let files = record.items.iter().flatten().zip(&report.items);
    let lists = record.merkle.iter().flatten().zip(&report.merkle);
    let has_copy = |uris: &Option<Vec<String>>| uris.as_ref().is_some_and(|u| !u.is_empty());

    let files = files.enumerate().map(|(index, (item, entry))| {
        let state = match entry.content_check {
            ContentCheck::NotChecked if item.enc.is_some() => ContentStateDto::Sealed,
            check => {
                let of = ("items", index);
                state_of(report, fetched.is_some(), check, has_copy(&item.uris), of)
            }
        };
        (ContentKindDto::File, index, hashes_of(&item.hashes), state)
    });
    let lists = lists.enumerate().map(|(index, (commit, entry))| {
        let has_copy = has_copy(&commit.uris);
        let of = ("merkle", index);
        let state = state_of(report, fetched.is_some(), entry.content_check, has_copy, of);
        // Whatever another gateway gave for it, there was a copy that is only too large.
        let is_cut = fetched.is_some_and(|cut| cut.contains(&index));
        let state = if is_cut && entry.content_check == ContentCheck::NotChecked {
            ContentStateDto::TooLarge
        } else {
            state
        };
        let root = hashes_of(&[(commit.alg.clone(), commit.root.clone())]);
        (ContentKindDto::List, index, root, state)
    });
    files
        .chain(lists)
        .map(|(kind, index, hashes, state)| ContentAnswerDto {
            kind,
            index: u32::try_from(index).unwrap_or(u32::MAX),
            hashes,
            state,
        })
        .collect()
}

fn hashes_of(hashes: &[(String, Vec<u8>)]) -> Vec<HashEntryDto> {
    let entry = |(alg, digest): &(String, Vec<u8>)| HashEntryDto {
        alg: alg.clone(),
        digest_hex: cardanowall::hex::encode(digest),
    };
    hashes.iter().map(entry).collect()
}

/// The state of an unsealed commitment at `section[index]`. The causes are ordered
/// from what would hold in any run to what only this one met.
fn state_of(
    report: &VerifyReport,
    online: bool,
    check: ContentCheck,
    has_copy: bool,
    (section, index): (&str, usize),
) -> ContentStateDto {
    let met = |code: ErrorCode| {
        let here = [
            PathSegment::Key(section.to_string()),
            PathSegment::Index(index),
        ];
        report
            .issues
            .iter()
            .any(|issue| issue.code == code && issue.path.starts_with(&here))
    };
    match check {
        ContentCheck::Checked => ContentStateDto::Matches,
        ContentCheck::Mismatched => ContentStateDto::Mismatch,
        ContentCheck::NotChecked if !has_copy => ContentStateDto::NoCopy,
        ContentCheck::NotChecked if report.verdict == Verdict::Pending => ContentStateDto::NotFinal,
        ContentCheck::NotChecked if !online => ContentStateDto::Offline,
        ContentCheck::NotChecked if met(ErrorCode::ContentFetchLimitExceeded) => {
            ContentStateDto::TooLarge
        }
        ContentCheck::NotChecked if met(ErrorCode::UriProviderIntegrityMismatch) => {
            ContentStateDto::WrongCopy
        }
        ContentCheck::NotChecked
            if met(ErrorCode::UriTargetForbidden) && !met(ErrorCode::UriFetchFailed) =>
        {
            ContentStateDto::OtherStorage
        }
        ContentCheck::NotChecked => ContentStateDto::Unavailable,
    }
}

fn signature_of(check: &SignatureCheck) -> SignatureAnswerDto {
    let verdict = match check.reason {
        None => SignatureVerdictDto::Valid,
        Some(SigFailureReason::SignatureUnsupported) => SignatureVerdictDto::Unsupported,
        Some(SigFailureReason::SignerKeyUnresolved) => SignatureVerdictDto::Unresolved,
        Some(_) => SignatureVerdictDto::Invalid,
    };
    let valid = verdict == SignatureVerdictDto::Valid;
    SignatureAnswerDto {
        verdict,
        signer_pub: check.signer_pub.clone().filter(|_| valid),
        key_source: check.signer_type.filter(|_| valid).map(|t| match t {
            SignerType::InSignatureKid => SignerKeySourceDto::Record,
            SignerType::WalletInlineKey => SignerKeySourceDto::Wallet,
        }),
    }
}

fn signed_of(report: &VerifyReport, signatures: &[SignatureAnswerDto]) -> Option<SignedDto> {
    let record = report.record.as_ref()?;
    let carried = record.sigs.as_ref().map_or(0, Vec::len);
    let verified = signatures
        .iter()
        .any(|s| s.verdict == SignatureVerdictDto::Valid);
    Some(match (carried, verified) {
        (0, _) => SignedDto::Unsigned,
        (_, true) => SignedDto::Signed,
        (_, false) => SignedDto::NotVerified,
    })
}

/// Why a run could not establish anything, if `code` is a finding about the network
/// and not about the record.
fn network_reason(code: ErrorCode) -> Option<VerifyReasonDto> {
    match code {
        ErrorCode::TxNotFound => Some(VerifyReasonDto::TxNotFound),
        ErrorCode::ProviderUnavailable => Some(VerifyReasonDto::ExplorersUnreachable),
        ErrorCode::TxIntegrityMismatch => Some(VerifyReasonDto::ExplorersUntrustworthy),
        ErrorCode::ContentUnavailable
        | ErrorCode::ContentFetchLimitExceeded
        | ErrorCode::CiphertextUnavailable
        | ErrorCode::MerkleLeavesUnavailable
        | ErrorCode::UriTargetForbidden => Some(VerifyReasonDto::ContentUnavailable),
        _ => None,
    }
}

/// The reason for the verdict, with the finding behind it where the reason alone
/// does not say enough.
fn reason_of<'r>(
    report: &'r VerifyReport,
    contents: &[ContentAnswerDto],
) -> (Option<VerifyReasonDto>, Option<&'r VerifierIssue>) {
    let mut errors = report
        .issues
        .iter()
        .filter(|issue| issue.severity == Severity::Error);
    match report.verdict {
        Verdict::Valid | Verdict::Pending => (None, None),
        Verdict::Unverifiable => (errors.find_map(|issue| network_reason(issue.code)), None),
        Verdict::Failed => {
            let mismatch = contents
                .iter()
                .any(|c| c.state == ContentStateDto::Mismatch);
            // A finding about the network may stand beside the one that decided.
            let decisive = errors.find(|issue| network_reason(issue.code).is_none());
            match decisive.map(|issue| issue.code) {
                _ if mismatch => (Some(VerifyReasonDto::ContentMismatch), None),
                Some(ErrorCode::MetadataNotFound) => (Some(VerifyReasonDto::NoRecord), None),
                Some(ErrorCode::SignatureInvalid | ErrorCode::WalletAddressMismatch) => {
                    (Some(VerifyReasonDto::SignatureInvalid), None)
                }
                _ => (Some(VerifyReasonDto::RecordInvalid), decisive),
            }
        }
    }
}

fn issue_of(issue: &VerifierIssue) -> VerifyIssueDto {
    VerifyIssueDto {
        code: issue.code.code().to_string(),
        severity: match issue.severity {
            Severity::Error => IssueSeverityDto::Error,
            Severity::Warning => IssueSeverityDto::Warning,
            Severity::Info => IssueSeverityDto::Info,
        },
        message: issue.message.clone(),
        path: issue
            .path
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("."),
    }
}

fn chain_sources_of(report: &VerifyReport) -> Vec<ChainSourceDto> {
    let sources = report.chain_fact_sources.iter().flatten();
    sources
        .filter_map(|source| match source {
            ChainFactSource::Explorer {
                url,
                confirmation_depth,
                block_time,
                ..
            } => Some(ChainSourceDto {
                url: url.clone(),
                block_time: block_time.to_string(),
                confirmations: confirmation_depth.to_string(),
            }),
            ChainFactSource::Caller { .. } => None,
        })
        .collect()
}

fn request_of(call: &HttpCallRecord) -> VerifyRequestDto {
    VerifyRequestDto {
        url: call.url.clone(),
        status: call.status,
        bytes: call.bytes.to_string(),
    }
}
