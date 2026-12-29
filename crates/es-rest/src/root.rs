// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/rest-root/src/main/java/org/elasticsearch/rest/root/RestMainAction.java
//   modules/rest-root/src/main/java/org/elasticsearch/rest/root/MainResponse.java (toXContent)
//   modules/rest-root/src/main/java/org/elasticsearch/rest/root/TransportMainAction.java
//   server/src/main/java/org/elasticsearch/Build.java (flavor, type, unknown hash/date)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// `GET /` and `HEAD /`: the node's name, its cluster's name and UUID, and
// the version block clients use to recognize a 9.6.0-compatible server.
//
// The version block states the compatibility contract this node implements
// (number, Lucene version, wire and index compatibility as of 9.6.0); the
// build fields describe this node's own build: the commit it was built from
// and that commit's date (`unknown` when built outside a git checkout, as
// Build falls back to), and type `unknown`, the type of a distribution that
// is none of Elasticsearch's packages.

use crate::action::Node;
use crate::http::Response;
use crate::json::{pretty, string};
use crate::rest::RestRequest;
use es_index::errors::EsException;

/// Version.CURRENT of the compatibility target
pub const VERSION_NUMBER: &str = "9.6.0";
/// IndexVersion.current().luceneVersion()
pub const LUCENE_VERSION: &str = "10.5.2";
/// Build.minWireCompatVersion() of 9.6.0
pub(crate) const MIN_WIRE_COMPAT_VERSION: &str = "8.19.0";
/// Build.minIndexCompatVersion() of 9.6.0
pub(crate) const MIN_INDEX_COMPAT_VERSION: &str = "8.0.0";
/// Build.Type.UNKNOWN
pub(crate) const BUILD_TYPE: &str = "unknown";
pub(crate) const BUILD_HASH: &str = env!("CZ_BUILD_HASH");
pub(crate) const BUILD_DATE: &str = env!("CZ_BUILD_DATE");
/// Metadata.UNKNOWN_CLUSTER_UUID
const UNKNOWN_CLUSTER_UUID: &str = "_na_";

/// RestMainAction (TransportMainAction + convertMainResponse).
pub fn main_action(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    req.finish_prepare()?;
    let cluster_uuid = node.indices.as_ref().map(|i| i.cluster_uuid()).unwrap_or_else(|| UNKNOWN_CLUSTER_UUID.into());
    let body = format!(
        concat!(
            r#"{{"name":{},"cluster_name":{},"cluster_uuid":{},"version":{{"number":{},"build_flavor":"default","#,
            r#""build_type":{},"build_hash":{},"build_date":{},"build_snapshot":false,"lucene_version":{},"#,
            r#""minimum_wire_compatibility_version":{},"minimum_index_compatibility_version":{}}},"#,
            r#""tagline":"You Know, for Search"}}"#
        ),
        string(&node.settings.node_name),
        string(&node.settings.cluster_name),
        string(&cluster_uuid),
        string(VERSION_NUMBER),
        string(BUILD_TYPE),
        string(BUILD_HASH),
        string(BUILD_DATE),
        string(LUCENE_VERSION),
        string(MIN_WIRE_COMPAT_VERSION),
        string(MIN_INDEX_COMPAT_VERSION),
    );
    // pretty by default; any `pretty` parameter leaves it to the channel
    let body = if req.has_param("pretty") { body } else { pretty(&body) };
    Ok(Response::json(200, body))
}
