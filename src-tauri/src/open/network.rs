//! Where the content of a record is asked for.

use cardanowall::verifier::fetch::{
    wrap_fetch_outbound, Egress, EgressOptions, FetchTransport, Limit, VerifyLimits,
};
use cardanowall::verifier::{Gateways, ARWEAVE_GATEWAY_DEFAULTS};

use crate::open::MAX_FILE_BYTES;

/// How many requests one download makes at most. A connection that keeps breaking off is
/// taken up again where it stopped, so a poor one needs many. What has arrived by then is
/// kept, and the next attempt goes on from there.
const MAX_REQUESTS: u64 = 10_000;

/// The gateways the content of a record is asked for from, and the hosts that are
/// never contacted.
///
/// Opening a file favours getting it: any gateway may serve it, because content that
/// is not what the record names does not open. That the gateways are independent of
/// the publisher matters when a record is verified, and the verifier has a setup of
/// its own.
pub struct ContentNetwork<'a> {
    /// The transport every request goes through.
    pub transport: &'a dyn FetchTransport,
    /// The gateways for `ar://`, asked in order.
    pub arweave_gateways: Vec<String>,
    /// The gateways for `ipfs://`, asked in order. Without one such an address is not
    /// asked: there is no public gateway everybody may use.
    pub ipfs_gateways: Vec<String>,
    /// The hosts that are never contacted.
    pub deny_hosts: Vec<String>,
}

impl<'a> ContentNetwork<'a> {
    /// The public gateways, over `transport`: those the verifier asks, with its deny
    /// list, which holds this computer and the metadata addresses of cloud hosts.
    ///
    /// A debug build asks a local Arweave node first ([`dev_egress`]). That branch does
    /// not exist in a release build.
    #[must_use]
    pub fn public(transport: &'a dyn FetchTransport) -> Self {
        #[cfg(debug_assertions)]
        let (arweave_gateways, deny_hosts) = dev_egress(&dev_gateway());
        #[cfg(not(debug_assertions))]
        let (arweave_gateways, deny_hosts) = (default_arweave_gateways(), default_deny_hosts());
        Self {
            transport,
            arweave_gateways,
            ipfs_gateways: Vec::new(),
            deny_hosts,
        }
    }

    /// The limits of a download. The person sees how far it is and can give it up, and
    /// a gateway that falls silent is left by its own limit, so its time has none. The
    /// file may have `max_bytes`: a source that has more is left for the next one, which
    /// may have the right file.
    pub(super) fn limits(max_bytes: u64) -> VerifyLimits {
        VerifyLimits {
            max_fetch_bytes: Some(max_bytes),
            run_timeout_ms: Limit::Unlimited,
            max_total_fetch_bytes: Limit::Unlimited,
            max_fetch_attempts: Limit::At(MAX_REQUESTS),
            ..VerifyLimits::default()
        }
    }

    /// The one way out for requests that are not a whole download.
    pub(super) fn egress<'e>(&'e self, cancel: &'e dyn Fn() -> bool) -> Egress<'e> {
        wrap_fetch_outbound(
            self.transport,
            EgressOptions {
                deny_hosts: &self.deny_hosts,
                limits: Self::limits(MAX_FILE_BYTES),
                cancel: Some(cancel),
            },
        )
    }

    /// The gateways as the plan of sources takes them.
    pub(super) fn gateways(&self) -> Gateways {
        Gateways {
            arweave: self.arweave_gateways.clone(),
            ipfs: self.ipfs_gateways.clone(),
        }
    }
}

fn owned(list: &[&str]) -> Vec<String> {
    list.iter().map(|item| (*item).to_string()).collect()
}

/// The gateways the verifier asks for `ar://`.
fn default_arweave_gateways() -> Vec<String> {
    owned(&ARWEAVE_GATEWAY_DEFAULTS)
}

/// The deny list of the verifier.
#[cfg(any(test, not(debug_assertions)))]
fn default_deny_hosts() -> Vec<String> {
    owned(&cardanowall::verifier::fetch::DENY_HOSTS_DEFAULT)
}

/// The local Arweave node a debug build asks first: the one the dev stack uploads to,
/// or the one `CW_DESKTOP_DEV_ARWEAVE_GATEWAY` names.
#[cfg(debug_assertions)]
fn dev_gateway() -> String {
    std::env::var("CW_DESKTOP_DEV_ARWEAVE_GATEWAY")
        .ok()
        .map(|gateway| gateway.trim().to_string())
        .filter(|gateway| !gateway.is_empty())
        .unwrap_or_else(|| "http://localhost:1984".to_string())
}

/// The gateways and the deny list of a debug build: `gateway` first, then the public
/// ones, and a deny list that lets a node on this computer be reached.
///
/// The metadata addresses are named literally. They cannot be had by taking
/// `localhost` out of the default list, because that entry stands for them too.
#[cfg(debug_assertions)]
fn dev_egress(gateway: &str) -> (Vec<String>, Vec<String>) {
    let mut gateways = vec![gateway.to_string()];
    gateways.extend(default_arweave_gateways());
    (gateways, owned(&["0.0.0.0", "169.254.169.254"]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cardanowall::verifier::fetch::matches_deny_list;

    #[test]
    fn a_release_build_reaches_neither_this_computer_nor_the_metadata_addresses() {
        let deny = default_deny_hosts();
        assert!(!default_arweave_gateways().is_empty());
        for host in [
            "localhost",
            "127.0.0.1",
            "127.0.0.5",
            "::1",
            "169.254.169.254",
            "0.0.0.0",
        ] {
            assert!(matches_deny_list(host, &deny), "{host}");
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_debug_build_reaches_a_local_node_but_never_the_metadata_addresses() {
        let (gateways, deny) = dev_egress("http://localhost:1984");
        assert_eq!(gateways[0], "http://localhost:1984");
        assert_eq!(gateways[1..], default_arweave_gateways()[..]);
        for host in ["localhost", "127.0.0.1", "127.0.0.5", "::1"] {
            assert!(!matches_deny_list(host, &deny), "{host}");
        }
        for host in ["169.254.169.254", "0.0.0.0"] {
            assert!(matches_deny_list(host, &deny), "{host}");
        }
    }
}
