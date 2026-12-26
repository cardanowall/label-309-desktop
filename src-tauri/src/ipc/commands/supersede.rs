//! Which records replace which, as the detail pane of a record gets it.

use serde::Serialize;
use specta::Type;

use crate::supersede::{SupersedeGraph, SupersedeNode};

/// A record in the graph, or the hash of one that is not on this device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct SupersedeNodeDto {
    /// The transaction hash.
    pub tx_hash: String,
    /// The height of the block (decimal string), if the record is here.
    pub block_height: Option<String>,
    /// How deep the block lies (decimal string). It says how final the record is, not
    /// who made it.
    pub num_confirmations: String,
    /// The first key with a valid signature (hex), when there is one.
    pub signer_ed25519: Option<String>,
    /// The keys (hex) that signed both it and the record the graph is about, checked on
    /// this device. None for that record itself.
    pub shared_signers: Vec<String>,
    /// Whether the record is on this device.
    pub present: bool,
}

impl From<SupersedeNode> for SupersedeNodeDto {
    fn from(node: SupersedeNode) -> Self {
        let record = node.record.as_ref();
        Self {
            block_height: record.map(|r| r.block_height.to_string()),
            num_confirmations: record.map_or(0, |r| r.num_confirmations).to_string(),
            signer_ed25519: record.and_then(|r| r.signer_ed25519.clone()),
            shared_signers: node.shared_signers,
            present: record.is_some(),
            tx_hash: node.tx_hash,
        }
    }
}

/// A record with the one it replaces and those that replace it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct SupersedeGraphDto {
    /// The record the graph is about.
    pub center: SupersedeNodeDto,
    /// The one it says it replaces.
    pub predecessor: Option<SupersedeNodeDto>,
    /// Those that say they replace it: first those with a shared signer, then the newer.
    pub successors: Vec<SupersedeNodeDto>,
    /// Whether there are more of them than are listed.
    pub more_successors: bool,
}

impl From<SupersedeGraph> for SupersedeGraphDto {
    fn from(graph: SupersedeGraph) -> Self {
        Self {
            center: graph.center.into(),
            predecessor: graph.predecessor.map(Into::into),
            successors: graph.successors.into_iter().map(Into::into).collect(),
            more_successors: graph.more_successors,
        }
    }
}
