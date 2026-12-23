// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/query/QueryRewriteContext.java
//   (getClient: the node client a query builder fetches other documents with)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The client a query being built runs other actions on this node with
// (SearchExecutionContext.getClient): the more_like_this query fetches its
// liked documents' term vectors through it. The field types of an index
// carry it; a node not yet shared (no Arc around it) has none.
//
// JVM artifact: the injected Client object; here a weak reference to the
// node, which owns the field types that carry it.

use std::sync::{Arc, OnceLock, Weak};

use crate::action::Node;

/// The node's own client, set once the node is shared.
#[derive(Default)]
pub struct NodeSelf(OnceLock<Weak<Node>>);

impl std::fmt::Debug for NodeSelf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NodeSelf")
    }
}

impl NodeSelf {
    /// The client of this node, for the field types of its indices.
    pub fn client(&self) -> NodeClient {
        NodeClient(self.0.get().cloned())
    }
}

/// Lets the node's queries reach it (called once, where the node is put
/// in an Arc).
pub fn install(node: &Arc<Node>) {
    let _ = node.this.0.set(Arc::downgrade(node));
}

/// SearchExecutionContext.getClient: None where queries are built outside
/// a node's search (a query parsed to validate an alias filter).
#[derive(Clone, Default)]
pub struct NodeClient(Option<Weak<Node>>);

impl NodeClient {
    /// The node, while it runs.
    pub fn node(&self) -> Option<Arc<Node>> {
        self.0.as_ref().and_then(Weak::upgrade)
    }
}

impl std::fmt::Debug for NodeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "NodeClient" } else { "NodeClient(none)" })
    }
}

/// Field types compare by what the index maps, not by who can fetch for
/// them.
impl PartialEq for NodeClient {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
