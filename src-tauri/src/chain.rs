//! What a public explorer says of a transaction.
//!
//! What is in the transaction is certain, for the bytes are bound to its hash. That it is in
//! a block, since when and how deep, is the word of the explorer. No gateway has a say in
//! either.

use cardanowall::poe_standard::ErrorCode;
use cardanowall::verifier::fetch::{FetchTransport, DENY_HOSTS_DEFAULT};
use cardanowall::verifier::{
    extract_label_309_metadata, resolve_cardano_tx, ResolveCardanoTxInput, ResolveFailure,
    VerifyRunError, CONFIRMATION_DEPTH_THRESHOLD_DEFAULT,
};

use crate::ipc::error::{IpcError, IpcErrorCode};
use crate::network::DeploymentNetwork;

/// From this depth on a transaction counts as final: its block, and the time of it, is not
/// expected to be replaced any more.
pub const FINAL_DEPTH: u64 = CONFIRMATION_DEPTH_THRESHOLD_DEFAULT as u64;

/// A transaction on the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnChain {
    /// What it has under the label of the standard.
    pub carries: Carries,
    /// When its block was made (unix seconds).
    pub block_time: u64,
    /// The slot of its block.
    pub block_slot: u64,
    /// How many blocks deep it is. One in the newest block is 1 deep.
    pub depth: u64,
}

/// What a transaction has under the label of the standard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Carries {
    /// These bytes. Whether they are a record is another question.
    Bytes(Vec<u8>),
    /// Nothing.
    Nothing,
    /// Something that is not put together as the standard says.
    Malformed,
}

/// Read the transaction `tx_hash` of `network` from its public explorers, through
/// `transport`. `is_cancelled` is asked between the steps.
///
/// # Errors
///
/// [`IpcErrorCode::TxNotFound`] when the explorers know no such transaction,
/// [`IpcErrorCode::VerifyUnavailable`] when none gave a usable answer, and
/// [`IpcErrorCode::Cancelled`].
pub fn read(
    transport: &dyn FetchTransport,
    tx_hash: &str,
    network: DeploymentNetwork,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<OnChain, IpcError> {
    let mut input = ResolveCardanoTxInput::new(tx_hash);
    input.cardano_network = network.cardano_network();
    input.cardano_gateway_chain = network.koios_chain();
    input.deny_hosts = Some(DENY_HOSTS_DEFAULT.map(String::from).to_vec());
    input.cancel = Some(is_cancelled);
    input.fetch_outbound = Some(transport);
    let resolved = match resolve_cardano_tx(&input) {
        Ok(outcome) => outcome.result.map_err(|failure| not_resolved(&failure))?,
        Err(VerifyRunError::Cancelled) => {
            return Err(IpcError::new(
                IpcErrorCode::Cancelled,
                "The operation was cancelled.",
            ))
        }
        Err(VerifyRunError::Input(_) | VerifyRunError::Callback(_)) => {
            return Err(IpcError::internal())
        }
    };
    Ok(OnChain {
        carries: match extract_label_309_metadata(&resolved.tx_cbor) {
            Ok(Some(bytes)) => Carries::Bytes(bytes),
            Ok(None) => Carries::Nothing,
            Err(_) => Carries::Malformed,
        },
        block_time: resolved.block_time,
        block_slot: resolved.block_slot,
        depth: resolved.confirmation_depth,
    })
}

/// None of this says anything about what is on the chain, so it can be tried again.
fn not_resolved(failure: &ResolveFailure) -> IpcError {
    match failure.code {
        ErrorCode::TxNotFound => IpcError::new(
            IpcErrorCode::TxNotFound,
            "The public explorers know no transaction with this hash.",
        ),
        _ => IpcError::new(
            IpcErrorCode::VerifyUnavailable,
            "No public explorer gave a usable answer.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Chain, CHAIN_TIME};
    use cardanowall::cbor::CborValue;
    use cardanowall::verifier::fetch::{OutboundError, TransportAnswer, TransportRequest};

    const NETWORK: DeploymentNetwork = DeploymentNetwork::Mainnet;

    #[test]
    fn a_transaction_is_read_with_what_it_carries() {
        let read = |chain: &Chain| read(chain, &chain.tx_hash, NETWORK, &|| false).unwrap();
        // More than fits in one piece of metadata.
        let bytes: Vec<u8> = (0..200).collect();
        assert_eq!(
            read(&Chain::with(&bytes, 7)),
            OnChain {
                carries: Carries::Bytes(bytes),
                block_time: CHAIN_TIME,
                block_slot: 5,
                depth: 7,
            }
        );
        let of_another_label = vec![(CborValue::Unsigned(674), CborValue::Unsigned(1))];
        let nothing = read(&Chain::with_metadata(of_another_label, 7));
        assert_eq!(nothing.carries, Carries::Nothing);
        let no_pieces = vec![(CborValue::Unsigned(309), CborValue::Unsigned(1))];
        let malformed = read(&Chain::with_metadata(no_pieces, 7));
        assert_eq!(malformed.carries, Carries::Malformed);
    }

    /// An explorer that answers everything with this.
    struct Always(u16, &'static str);

    impl FetchTransport for Always {
        fn fetch(
            &self,
            _: &str,
            _: &TransportRequest<'_>,
        ) -> Result<TransportAnswer, OutboundError> {
            Ok(TransportAnswer::new(self.0, self.1.as_bytes().to_vec()))
        }
    }

    #[test]
    fn an_explorer_that_knows_nothing_is_told_from_one_that_does_not_answer() {
        let code = |explorer: Always, is_cancelled: bool| {
            read(&explorer, &"ab".repeat(32), NETWORK, &|| is_cancelled)
                .unwrap_err()
                .code
        };
        assert_eq!(code(Always(200, "[]"), false), IpcErrorCode::TxNotFound);
        assert_eq!(
            code(Always(503, ""), false),
            IpcErrorCode::VerifyUnavailable
        );
        assert_eq!(code(Always(200, "[]"), true), IpcErrorCode::Cancelled);
        // The bytes of another transaction are no answer either.
        let other = Chain::with(b"record", 7);
        let error = read(&other, &"ab".repeat(32), NETWORK, &|| false).unwrap_err();
        assert_eq!(error.code, IpcErrorCode::VerifyUnavailable);
    }
}
