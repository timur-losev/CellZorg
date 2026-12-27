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
        NodeClient { node: self.0.get().cloned(), lookups: Default::default() }
    }
}

/// Lets the node's queries reach it (called once, where the node is put
/// in an Arc).
pub fn install(node: &Arc<Node>) {
    let _ = node.this.0.set(Arc::downgrade(node));
    let _ = INSTALLED.set(Arc::downgrade(node));
}

/// The node of this process, for what runs below the node's own
/// requests (the percolator field's parse of a document)
static INSTALLED: OnceLock<Weak<Node>> = OnceLock::new();

/// The client of this process's node (none before it is installed) with
/// lookups of its own: PercolatorFieldMapper.parse's QueryRewriteContext,
/// whose fetches resolve no indices (resolveMaxTermsCount gives
/// Integer.MAX_VALUE)
pub(crate) fn installed_client() -> NodeClient {
    NodeClient {
        node: INSTALLED.get().cloned(),
        lookups: Arc::new(crate::terms_lookup::RequestLookups::with_max_terms_count(i32::MAX as usize)),
    }
}

/// SearchExecutionContext.getClient: None where queries are built outside
/// a node's search (a query parsed to validate an alias filter). It
/// carries the terms lookups of the request the query belongs to, which
/// the request fetches once (QueryRewriteContext's unique async actions).
#[derive(Clone, Default)]
pub struct NodeClient {
    node: Option<Weak<Node>>,
    lookups: Arc<crate::terms_lookup::RequestLookups>,
}

impl NodeClient {
    /// The node, while it runs.
    pub fn node(&self) -> Option<Arc<Node>> {
        self.node.as_ref().and_then(Weak::upgrade)
    }

    /// This client for one request, whose lookups it shares.
    pub(crate) fn for_request(&self, lookups: &Arc<crate::terms_lookup::RequestLookups>) -> NodeClient {
        NodeClient { node: self.node.clone(), lookups: lookups.clone() }
    }

    /// The terms lookup's values: the request's fetch of the document.
    pub(crate) fn terms_lookup(
        &self,
        lookup: &crate::terms_lookup::TermsLookup,
        index_max_terms_count: usize,
    ) -> Result<Vec<serde_json::Value>, es_index::errors::EsException> {
        let node = self.node().ok_or_else(|| {
            es_index::errors::EsException::not_supported("a [terms] lookup where no node runs the query is not supported yet")
        })?;
        self.lookups.values(&node, lookup, index_max_terms_count)
    }

    /// The source of the document a query reads a shape from (None: no
    /// such document).
    pub(crate) fn document_source(&self, key: &crate::terms_lookup::SourceKey) -> Result<Option<Vec<u8>>, es_index::errors::EsException> {
        let node = self.node().ok_or_else(|| {
            es_index::errors::EsException::not_supported("an [indexed_shape] where no node runs the query is not supported yet")
        })?;
        self.lookups.source(&node, key)
    }
}

impl std::fmt::Debug for NodeClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.node.is_some() { "NodeClient" } else { "NodeClient(none)" })
    }
}

/// Field types compare by what the index maps, not by who can fetch for
/// them.
impl PartialEq for NodeClient {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
