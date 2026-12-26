//! The Cardano network a connected gateway serves, and the public explorer the
//! standalone verifier resolves a transaction on for that network.
//!
//! The app is mainnet-only in production, but a user can point it at any
//! gateway-conformant provider, including a preprod/preview one for testing. A
//! verification that fetches a transaction from a PUBLIC explorer must hit the
//! explorer for the RIGHT network, or every preprod record reads as
//! "unverifiable" against the mainnet explorer. The network is learned from the
//! provider's `/health` `network` field (see [`crate::provider::dto::HealthSnapshot`])
//! and selects the explorer here — knowing the network is not a trust concession:
//! the verifier still fetches the bytes from the public explorer itself and
//! re-checks every claim, it just consults the correct chain's explorer.

use cardanowall::verifier::types::CardanoNetwork;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::{Deserialize, Serialize};
use specta::Type;

/// The preprod public Koios explorer base URL.
const KOIOS_PREPROD_URL: &str = "https://preprod.koios.rest/api/v1";
/// The preview public Koios explorer base URL.
const KOIOS_PREVIEW_URL: &str = "https://preview.koios.rest/api/v1";

/// A deployment's Cardano network. Distinct from [`CardanoNetwork`] (which has a
/// single shared testnet class) because preprod and preview resolve on DIFFERENT
/// public explorers even though they verify under the same testnet signature class.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DeploymentNetwork {
    /// The production network — the safe default when a provider reports no network.
    #[default]
    Mainnet,
    /// The pre-production test network.
    Preprod,
    /// The preview test network.
    Preview,
}

impl DeploymentNetwork {
    /// Parse the `network` value a gateway reports on `/health`. An unrecognised
    /// value yields `None`: nobody here knows that chain.
    #[must_use]
    pub fn from_health(value: &str) -> Option<Self> {
        match value {
            "mainnet" => Some(Self::Mainnet),
            "preprod" => Some(Self::Preprod),
            "preview" => Some(Self::Preview),
            _ => None,
        }
    }

    /// The stable lowercase identifier (matches the gateway's `/health` value).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mainnet => "mainnet",
            Self::Preprod => "preprod",
            Self::Preview => "preview",
        }
    }

    /// The network class record-level signature verification runs under.
    ///
    /// Wallet-path (CIP-30) record signatures bind a CIP-19 stake address whose
    /// header byte derives from the carrying transaction's network. CIP-19 splits
    /// that header into mainnet and one SHARED testnet class, so every test network
    /// (preprod, preview) verifies under the testnet class. Path-1 (`kid`/`cose_key`)
    /// Ed25519 signatures verify network-independently, so this only changes the
    /// verdict for wallet-signed records on a test network.
    #[must_use]
    pub fn cardano_network(self) -> CardanoNetwork {
        match self {
            Self::Mainnet => CardanoNetwork::Mainnet,
            Self::Preprod | Self::Preview => CardanoNetwork::Preprod,
        }
    }

    /// The public Koios explorer chain used to RESOLVE a transaction for
    /// verification. Mainnet returns `None` — the SDK resolver's baked-in default is
    /// already mainnet Koios — while a test network names its own Koios host so a
    /// preprod/preview record resolves on the matching explorer instead of failing
    /// to be found on mainnet.
    #[must_use]
    pub fn koios_chain(self) -> Option<Vec<String>> {
        match self {
            Self::Mainnet => None,
            Self::Preprod => Some(vec![KOIOS_PREPROD_URL.to_string()]),
            Self::Preview => Some(vec![KOIOS_PREVIEW_URL.to_string()]),
        }
    }

    /// The pages of a transaction in the public explorers of this network. An inclusion
    /// certificate names them for whoever holds it, two of them so that it is no loss when
    /// one goes away.
    #[must_use]
    pub fn explorer_urls(self, tx_hash: &str) -> [String; 2] {
        let prefix = match self {
            Self::Mainnet => "",
            Self::Preprod => "preprod.",
            Self::Preview => "preview.",
        };
        [
            format!("https://{prefix}cardanoscan.io/transaction/{tx_hash}"),
            format!("https://{prefix}adastat.net/transactions/{tx_hash}"),
        ]
    }
}

/// Stored by its [`as_str`](DeploymentNetwork::as_str) name.
impl ToSql for DeploymentNetwork {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl FromSql for DeploymentNetwork {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Self::from_health(value.as_str()?).ok_or(FromSqlError::InvalidType)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_three_known_networks_and_rejects_others() {
        assert_eq!(
            DeploymentNetwork::from_health("mainnet"),
            Some(DeploymentNetwork::Mainnet)
        );
        assert_eq!(
            DeploymentNetwork::from_health("preprod"),
            Some(DeploymentNetwork::Preprod)
        );
        assert_eq!(
            DeploymentNetwork::from_health("preview"),
            Some(DeploymentNetwork::Preview)
        );
        assert_eq!(DeploymentNetwork::from_health("testnet"), None);
        assert_eq!(DeploymentNetwork::from_health(""), None);
    }

    #[test]
    fn default_is_mainnet() {
        assert_eq!(DeploymentNetwork::default(), DeploymentNetwork::Mainnet);
    }

    #[test]
    fn mainnet_uses_the_default_explorer_chain_and_class() {
        // Mainnet resolves on the SDK's baked-in default (None) and verifies under
        // the mainnet signature class.
        assert_eq!(DeploymentNetwork::Mainnet.koios_chain(), None);
        assert_eq!(
            DeploymentNetwork::Mainnet.cardano_network(),
            CardanoNetwork::Mainnet
        );
    }

    #[test]
    fn test_networks_name_distinct_explorers_under_one_testnet_class() {
        // Preprod and preview resolve on DIFFERENT explorers...
        assert_eq!(
            DeploymentNetwork::Preprod.koios_chain().as_deref(),
            Some(["https://preprod.koios.rest/api/v1".to_string()].as_slice())
        );
        assert_eq!(
            DeploymentNetwork::Preview.koios_chain().as_deref(),
            Some(["https://preview.koios.rest/api/v1".to_string()].as_slice())
        );
        // ...but both verify signatures under the single shared testnet class.
        assert_eq!(
            DeploymentNetwork::Preprod.cardano_network(),
            CardanoNetwork::Preprod
        );
        assert_eq!(
            DeploymentNetwork::Preview.cardano_network(),
            CardanoNetwork::Preprod
        );
    }
}
