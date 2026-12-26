//! The way to the public servers: the explorers of the chain, and the gateways that serve
//! what records refer to. The gateway the user publishes through has ways of its own
//! ([`provider::egress`](crate::provider::egress)).

#[cfg(feature = "e2e")]
pub(crate) use crate::remote::Detour as Transport;
/// The transport that every request to a public server goes through.
#[cfg(not(feature = "e2e"))]
pub(crate) use cardanowall::verifier::fetch::ReqwestTransport as Transport;
