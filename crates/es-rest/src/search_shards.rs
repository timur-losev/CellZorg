// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/
//     RestClusterSearchShardsAction.java (the parameters)
//   server/src/main/java/org/elasticsearch/action/admin/cluster/shards/
//     ClusterSearchShardsRequest.java (lenientExpandOpen, data streams)
//     TransportClusterSearchShardsAction.java (masterOperation)
//     ClusterSearchShardsResponse.java, ClusterSearchShardsGroup.java
//     (toXContent)
//   server/src/main/java/org/elasticsearch/cluster/metadata/
//     IndexNameExpressionResolver.java (allIndexAliases)
//   server/src/main/java/org/elasticsearch/cluster/routing/
//     OperationRouting.java (searchShards, preferenceActiveShardIterator)
//     Preference.java (parse)
//     IndexShardRoutingTable.java (activeInitializingShardsIt,
//       preferNodeActiveInitializingShardsIt, onlyNodeSelectorActiveInitializingShardsIt)
//     RotationShardShuffler.java (the seed counter starting at random)
//   server/src/main/java/org/elasticsearch/common/util/CollectionUtils.java
//     (rotate)
//   server/src/main/java/org/elasticsearch/index/shard/ShardId.java,
//     server/src/main/java/org/elasticsearch/index/Index.java (hashCode)
//   server/src/main/java/org/elasticsearch/cluster/node/DiscoveryNodes.java
//     (resolveNodes)
//   server/src/main/java/org/elasticsearch/search/internal/
//     ShardSearchRequest.java (parseAliasFilter: one filter, or a bool of
//     them as should clauses)
//
// The search shards API: the shards a search would reach, the nodes that
// hold them, and for each index the aliases it was reached through and
// their filter.

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use serde_json::json;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::{filtering_aliases, resolve_expressions};
use crate::rest::RestRequest;

/// RestClusterSearchShardsAction, then TransportClusterSearchShardsAction.
pub fn search_shards(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let index = req.param("index");
    req.param_as_time("master_timeout")?;
    // SliceIndexing.parseParamRoutingOrSliceWithProvenance
    let (routing, routing_from_slice) = crate::search_params::search_routing_or_slice(req)?;
    req.param_as_bool("local", false)?;
    let preference = req.param("preference");
    // ClusterSearchShardsRequest: lenientExpandOpen
    let options = IndicesOptions::from_request(req, IndicesOptions::LENIENT_EXPAND_OPEN)?;
    req.finish_prepare()?;
    let planned = plan(node, index.as_deref(), routing.as_deref(), routing_from_slice, preference.as_deref(), options)?;
    let followers: Vec<es_transport::discovery::DiscoveryNode> =
        crate::node_fanout::followers(node).into_iter().map(|(n, _)| n).collect();
    let shards: Vec<String> = planned
        .groups
        .iter()
        .map(|g| {
            let listed: Vec<&str> = g.copies.iter().map(|c| c.xcontent.as_str()).collect();
            format!("[{}]", listed.join(","))
        })
        .collect();
    let nodes: Vec<String> = planned
        .node_ids
        .iter()
        .map(|id| match followers.iter().find(|n| n.id == *id) {
            Some(n) => crate::cluster_state::discovery_node_xcontent(n),
            None => node.local.to_xcontent(),
        })
        .collect();
    let nodes = nodes.join(",");
    let mut indices = Vec::with_capacity(planned.indices.len());
    for (name, aliases, filter) in &planned.indices {
        let mut fields = Vec::new();
        if !aliases.is_empty() {
            let listed: Vec<String> = aliases.iter().map(|a| string(a)).collect();
            fields.push(format!(r#""aliases":[{}]"#, listed.join(",")));
            if let Some(filter) = filter {
                let printed = crate::query_builder_json::render_query(filter).ok_or_else(|| {
                    EsException::not_supported(format!(
                        "printing the filter of the aliases [{}] of index [{name}] is not supported yet",
                        aliases.join(", ")
                    ))
                })?;
                fields.push(format!(r#""filter":{printed}"#));
            }
        }
        indices.push(format!("{}:{{{}}}", string(name), fields.join(",")));
    }
    Ok(Response::json(
        200,
        format!(r#"{{"nodes":{{{nodes}}},"indices":{{{}}},"shards":[{}]}}"#, indices.join(","), shards.join(",")),
    ))
}

/// A group of the search shards: a shard and the copies the preference
/// picks, in its order
pub(crate) struct Group {
    pub index: String,
    pub uuid: String,
    pub shard: u32,
    pub copies: Vec<Copy>,
}

/// What TransportClusterSearchShardsAction.masterOperation finds
pub(crate) struct Planned {
    /// the groups, sorted by ShardId (the shard number, then the index name)
    pub groups: Vec<Group>,
    /// the ids of the copies' nodes, in a HashSet's order
    pub node_ids: Vec<String>,
    /// indicesAndFilters, a HashMap filled in the concrete indices' order:
    /// each index, the aliases it was reached through (sorted) and the
    /// JSON of their filter
    pub indices: Vec<(String, Vec<String>, Option<serde_json::Value>)>,
}

/// TransportClusterSearchShardsAction.masterOperation over the indices
/// (comma separated, None for all), the routing and the preference
pub(crate) fn plan(
    node: &Node,
    index: Option<&str>,
    routing: Option<&str>,
    routing_from_slice: bool,
    preference: Option<&str>,
    options: IndicesOptions,
) -> Result<Planned, EsException> {
    let expressions = split_string_by_comma(index.unwrap_or(""));
    let (project, targets) = node.search_shard_ids(index, routing, routing_from_slice, options)?;
    let names: Vec<String> = targets.iter().map(|(n, _)| n.clone()).collect();
    if let Some(project) = &project {
        project.check_blocks(BlockLevel::MetadataRead, &names)?;
    }
    // each group's copies: the routing table's, ordered by the preference
    let routings = match &project {
        Some(project) => crate::cluster_state::routing_entries(node, project, Some(&names))?,
        None => Vec::new(),
    };
    let followers: Vec<es_transport::discovery::DiscoveryNode> =
        crate::node_fanout::followers(node).into_iter().map(|(n, _)| n).collect();
    // the groups: OperationRouting.searchShards
    let mut groups: Vec<Group> = Vec::new();
    for (name, shards) in &targets {
        let Some(routing) = routings.iter().find(|r| r.name == *name) else {
            return Err(EsException::not_supported(format!(
                "the search shards of index [{name}], served read-only from its directory, are not supported yet"
            )));
        };
        let uuid = project.as_ref().and_then(|p| p.indices.get(name)).map(|m| m.uuid.clone()).unwrap_or_default();
        for &shard in shards {
            if let Some(copies) = shard_copies(node, &followers, routing, &uuid, shard, preference)? {
                groups.push(Group { index: name.clone(), uuid: uuid.clone(), shard, copies });
            }
        }
    }
    groups.sort_by(|a, b| a.shard.cmp(&b.shard).then_with(|| a.index.cmp(&b.index)));
    // the nodes of the copies: a HashSet of their ids
    let mut ids: Vec<&str> = Vec::new();
    for g in &groups {
        for c in &g.copies {
            if !ids.contains(&c.node.as_str()) {
                ids.push(&c.node);
            }
        }
    }
    let node_ids: Vec<String> =
        core_codec_lucene::java_hash::hash_map_order(&ids).into_iter().map(|i| ids[i].to_string()).collect();
    // indicesAndFilters, a HashMap filled in the concrete indices' order
    let mut indices = Vec::with_capacity(names.len());
    if let Some(project) = &project {
        let resolved = resolve_expressions(project, &expressions)?;
        let all_indices = resolved.is_empty() || (resolved.len() == 1 && resolved.contains("_all"));
        let keys: Vec<&str> = names.iter().map(String::as_str).collect();
        for i in core_codec_lucene::java_hash::hash_map_order(&keys) {
            let name = &names[i];
            // allIndexAliases: the index's aliases among the resolved
            // expressions, sorted
            let meta = project.indices.get(name).ok_or_else(|| EsException::index_not_found(name))?;
            // (of a backing index: the data stream aliases of its data
            // stream among them, `::failures` added for a failure index)
            let mut aliases: Vec<String> = if all_indices {
                Vec::new()
            } else if let Some(ds) = &meta.data_stream {
                let failure = project.data_streams.get(ds).is_some_and(|d| d.failure_indices.contains(name));
                project
                    .aliases
                    .values()
                    .filter(|a| a.data_stream && resolved.contains(&a.name) && a.data_streams.contains(ds))
                    .map(|a| if failure { format!("{}::failures", a.name) } else { a.name.clone() })
                    .collect()
            } else {
                meta.aliases.keys().filter(|a| resolved.contains(*a)).cloned().collect()
            };
            aliases.sort();
            let filter = if aliases.is_empty() { None } else { alias_filter(project, name, &resolved)? };
            indices.push((name.clone(), aliases, filter));
        }
    }
    Ok(Planned { groups, node_ids, indices })
}

/// TransportClusterSearchShardsAction on the elected master, for a node
/// that forwards the request
pub fn master_handler(node: std::sync::Arc<Node>, local: es_transport::discovery::DiscoveryNode) -> es_transport::server::RequestHandler {
    std::sync::Arc::new(move |body: &[u8], version| {
        let r = es_transport::cluster_search_shards::ClusterSearchShardsRequest::read(body, version)
            .map_err(|e| es_transport::exception::WireException::illegal_state(e.0))?;
        master_search_shards(&node, &local, &r, version).map_err(|e| es_transport::exception::from_es_exception(&e))
    })
}

fn master_search_shards(
    node: &Node,
    local: &es_transport::discovery::DiscoveryNode,
    r: &es_transport::cluster_search_shards::ClusterSearchShardsRequest,
    version: es_transport::version::TransportVersion,
) -> Result<Vec<u8>, EsException> {
    use es_transport::cluster_search_shards::{write_response, ClusterSearchShardsGroup};
    use es_transport::get::ShardId;
    use es_transport::search_phases::AliasFilter;
    let options = crate::cluster_state::indices_options_from_wire(&r.indices_options)?;
    let index = if r.indices.is_empty() { None } else { Some(r.indices.join(",")) };
    let planned = plan(node, index.as_deref(), r.routing.as_deref(), r.routing_from_slice, r.preference.as_deref(), options)?;
    // each copy as the routing table holds it: the one on the copy's node
    let tables = crate::cluster_state::wire_routing_tables(node)?;
    let mut groups = Vec::with_capacity(planned.groups.len());
    for g in &planned.groups {
        let copies = tables
            .iter()
            .find(|t| t.index.name == g.index)
            .and_then(|t| t.shards.get(g.shard as usize))
            .ok_or_else(|| EsException::internal(format!("no routing of a copy of [{}][{}]", g.index, g.shard)))?;
        let shards = g
            .copies
            .iter()
            .map(|c| {
                copies
                    .iter()
                    .find(|s| s.current_node_id.as_deref() == Some(c.node.as_str()))
                    .cloned()
                    .ok_or_else(|| EsException::internal(format!("no routing of a copy of [{}][{}]", g.index, g.shard)))
            })
            .collect::<Result<Vec<_>, _>>()?;
        groups.push(ClusterSearchShardsGroup {
            shard_id: ShardId { index: g.index.clone(), index_uuid: g.uuid.clone(), shard: g.shard as i32 },
            shards,
        });
    }
    let followers: Vec<es_transport::discovery::DiscoveryNode> =
        crate::node_fanout::followers(node).into_iter().map(|(n, _)| n).collect();
    let nodes: Vec<es_transport::discovery::DiscoveryNode> = planned
        .node_ids
        .iter()
        .map(|id| followers.iter().find(|n| n.id == *id).cloned().unwrap_or_else(|| local.clone()))
        .collect();
    // AliasFilter.of: the aliases and their filter's query builder
    let filters = planned
        .indices
        .into_iter()
        .map(|(name, aliases, filter)| {
            let filter = filter.as_ref().map(crate::ccs::query_of).transpose()?;
            Ok((name, AliasFilter { aliases, filter }))
        })
        .collect::<Result<Vec<_>, EsException>>()?;
    let mut out = es_codec::stream::StreamOut::new();
    write_response(&mut out, version, &groups, &nodes, &filters).map_err(|e| EsException::internal(e.0))?;
    Ok(out.into_bytes())
}

/// SearchService.buildAliasFilter's query: the filter of the one filtering
/// alias, or a bool query of their filters as should clauses; None when
/// the index is searched unfiltered.
fn alias_filter(
    project: &crate::resolver::Project,
    index: &str,
    resolved: &std::collections::BTreeSet<String>,
) -> Result<Option<serde_json::Value>, EsException> {
    let Some(aliases) = filtering_aliases(project, index, resolved)? else {
        return Ok(None);
    };
    let Some(filters) = crate::aliases::alias_filter_sources(project, index, &aliases)? else {
        return Ok(None);
    };
    Ok(Some(match filters.as_slice() {
        [one] => one.clone(),
        _ => json!({ "bool": { "should": filters } }),
    }))
}

/// OperationRouting.searchShards for one shard: the copies of the routing
/// table (IndexShardRoutingTable's active copies, then its initializing
/// ones, in the table's order) the preference picks, in its order; none
/// when `_shards:` leaves the shard out. `followers` are the nodes that
/// joined this one.
pub(crate) fn shard_copies(
    node: &Node,
    followers: &[es_transport::discovery::DiscoveryNode],
    routing: &crate::cluster_state::IndexRouting,
    uuid: &str,
    shard: u32,
    preference: Option<&str>,
) -> Result<Option<Vec<Copy>>, EsException> {
    let (mut active, mut initializing) = (Vec::new(), Vec::new());
    for (_, copy) in routing.ordered(shard as usize) {
        let (node_id, started) = match copy {
            None if routing.primary_started(shard as usize) => (node.local.id.clone(), true),
            None => continue,
            Some(es_index::indices::ReplicaCopy::Assigned(a)) => (a.node_id.clone(), a.started),
            Some(es_index::indices::ReplicaCopy::Unassigned(_)) => continue,
        };
        let c = Copy { node: node_id, xcontent: routing.copy_xcontent(shard as usize, copy) };
        if started {
            active.push(c);
        } else {
            initializing.push(c);
        }
    }
    // DiscoveryNodes.resolveNodes over this node and those that joined it
    let resolve = |ids: &[String]| -> Result<Vec<String>, EsException> {
        let (local, others) = crate::nodes_info::resolve_cluster_nodes(&node.local, followers, ids)?;
        let mut out: Vec<String> = Vec::new();
        if local {
            out.push(node.local.id.clone());
        }
        out.extend(followers.iter().zip(others).filter(|(_, s)| *s).map(|(n, _)| n.id.clone()));
        Ok(out)
    };
    let id = ShardIdent { index: &routing.name, uuid, shard };
    order_copies(preference, &id, active, initializing, &node.local.id, &resolve)
}

/// A shard copy of a group: its node and its ShardRouting.toXContent
pub(crate) struct Copy {
    pub node: String,
    pub xcontent: String,
}

/// A ShardId: its index name and uuid, and its number
pub(crate) struct ShardIdent<'a> {
    pub index: &'a str,
    pub uuid: &'a str,
    pub shard: u32,
}

impl ShardIdent<'_> {
    /// ShardId.hashCode: 31 * Index.hashCode (31 * the name's hash plus
    /// the uuid's) plus the shard number
    fn hash_code(&self) -> i32 {
        use core_codec_lucene::java_hash::string_hash_code;
        let index = string_hash_code(self.index).wrapping_mul(31).wrapping_add(string_hash_code(self.uuid));
        index.wrapping_mul(31).wrapping_add(self.shard as i32)
    }
}

/// RotationShardShuffler.nextSeed. Elasticsearch keeps a counter per
/// shard routing table, starting at a random int; one counter here,
/// starting at the process's own random point (any rotation is one
/// Elasticsearch may choose).
fn next_seed() -> i32 {
    use std::sync::atomic::{AtomicI32, Ordering};
    static SEED: std::sync::OnceLock<AtomicI32> = std::sync::OnceLock::new();
    SEED.get_or_init(|| {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        AtomicI32::new(nanos as i32 ^ std::process::id() as i32)
    })
    .fetch_add(1, Ordering::SeqCst)
}

/// CollectionUtils.rotate: element i is the list's (distance + i) mod size
fn rotate<T>(list: Vec<T>, distance: i32) -> Vec<T> {
    if list.is_empty() {
        return list;
    }
    let d = distance.rem_euclid(list.len() as i32) as usize;
    let mut list = list;
    list.rotate_left(d);
    list
}

/// OperationRouting.preferenceActiveShardIterator: the copies of a shard
/// a search with this preference goes to, in order (active copies then
/// initializing ones); None when `_shards:` leaves the shard out.
/// `resolve` resolves node selectors (DiscoveryNodes.resolveNodes) to ids.
/// Adaptive replica selection ranks nothing here (no response statistics):
/// the active copies are rotated.
pub(crate) fn order_copies(
    preference: Option<&str>,
    id: &ShardIdent<'_>,
    active: Vec<Copy>,
    initializing: Vec<Copy>,
    local_id: &str,
    resolve: &dyn Fn(&[String]) -> Result<Vec<String>, EsException>,
) -> Result<Option<Vec<Copy>>, EsException> {
    // activeInitializingShardsIt(seed)
    let rotated = |active: Vec<Copy>, initializing: Vec<Copy>, seed: i32| {
        let mut out = rotate(active, seed);
        out.extend(initializing);
        out
    };
    let Some(mut preference) = preference.filter(|p| !p.is_empty()) else {
        return Ok(Some(rotated(active, initializing, next_seed())));
    };
    let kind = |p: &str| -> Result<&'static str, EsException> {
        let name = p.split_once(':').map_or(p, |(t, _)| t);
        Ok(match name {
            "_shards" => "_shards",
            "_prefer_nodes" => "_prefer_nodes",
            "_local" => "_local",
            "_only_local" | "_onlyLocal" => "_only_local",
            "_only_nodes" => "_only_nodes",
            _ => return Err(EsException::illegal_argument(format!("no Preference for [{name}]"))),
        })
    };
    if preference.starts_with('_') {
        if kind(preference)? == "_shards" {
            let rest = substring(preference, "_shards".len() + 1)?;
            let (ids, after) = match rest.split_once('|') {
                Some((ids, after)) => (ids, Some(after)),
                None => (rest, None),
            };
            let mut found = false;
            for n in split_string_by_comma(ids) {
                let n: i32 = n.parse().map_err(|_| EsException::java("number_format_exception", format!("For input string: \"{n}\"")))?;
                if n == id.shard as i32 {
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(None);
            }
            match after {
                // no more preference
                None | Some("") => return Ok(Some(rotated(active, initializing, next_seed()))),
                Some(after) => preference = after,
            }
        }
        if preference.starts_with('_') {
            return match kind(preference)? {
                "_prefer_nodes" => {
                    // String.split: trailing empty strings dropped
                    let given = substring(preference, "_prefer_nodes".len() + 1)?;
                    let mut ids: Vec<&str> = given.split(',').collect();
                    while ids.last() == Some(&"") {
                        ids.pop();
                    }
                    Ok(Some(prefer_nodes(active, initializing, &ids)))
                }
                "_local" => Ok(Some(prefer_nodes(active, initializing, &[local_id]))),
                "_only_local" => Ok(Some(only_nodes(active, initializing, &[local_id.to_string()]))),
                "_only_nodes" => {
                    // onlyNodeSelectorActiveInitializingShardsIt: a
                    // String.split, so an empty list is one empty name
                    let attributes: Vec<String> =
                        substring(preference, "_only_nodes".len() + 1)?.split(',').map(str::to_string).collect();
                    let selected = resolve(&attributes)?;
                    let copies = only_nodes(active, initializing, &selected);
                    if copies.is_empty() {
                        return Err(EsException::illegal_argument(format!(
                            "no data nodes with {} [{}] found for shard: [{}][{}]",
                            if attributes.len() == 1 { "criteria" } else { "criterion" },
                            attributes.join(","),
                            id.index,
                            id.shard,
                        )));
                    }
                    Ok(Some(copies))
                }
                // the enum constant's name (Preference has no toString)
                _ => Err(EsException::illegal_argument("unknown preference [SHARDS]")),
            };
        }
    }
    // a custom string: the rotation its hash and the shard's give
    let seed = 31i32.wrapping_mul(es_index::routing::murmur3_hash(preference)).wrapping_add(id.hash_code());
    Ok(Some(rotated(active, initializing, seed)))
}

/// preferNodeActiveInitializingShardsIt: the active copies, rotated, those
/// on the nodes first; then the initializing ones
fn prefer_nodes(active: Vec<Copy>, initializing: Vec<Copy>, ids: &[&str]) -> Vec<Copy> {
    let (mut preferred, not): (Vec<Copy>, Vec<Copy>) = rotate(active, next_seed()).into_iter().partition(|c| ids.contains(&c.node.as_str()));
    preferred.extend(not);
    preferred.extend(initializing);
    preferred
}

/// onlyNodeActiveInitializingShardsIt and its selector form: the copies on
/// the nodes, the active ones then the initializing ones, each rotated by
/// one seed
fn only_nodes(active: Vec<Copy>, initializing: Vec<Copy>, ids: &[String]) -> Vec<Copy> {
    let seed = next_seed();
    let on = |c: &Copy| ids.contains(&c.node);
    let mut out: Vec<Copy> = rotate(active, seed).into_iter().filter(on).collect();
    out.extend(rotate(initializing, seed).into_iter().filter(on));
    out
}

/// preferenceActiveShardIterator over this node's one copy of a shard
/// (the copy a search here runs on): whether the preference keeps it;
/// `_only_nodes:` fails when its nodes (`selects`: whether they include
/// this node) hold no copy.
pub(crate) fn preferred(
    preference: Option<&str>,
    index: &str,
    shard: u32,
    selects: &dyn Fn(&[String]) -> Result<bool, EsException>,
) -> Result<bool, EsException> {
    const LOCAL: &str = "this node";
    let copy = || vec![Copy { node: LOCAL.to_string(), xcontent: String::new() }];
    let resolve = |ids: &[String]| -> Result<Vec<String>, EsException> { Ok(if selects(ids)? { vec![LOCAL.to_string()] } else { Vec::new() }) };
    let id = ShardIdent { index, uuid: "", shard };
    Ok(order_copies(preference, &id, copy(), Vec::new(), LOCAL, &resolve)?.is_some())
}

/// String.substring(begin): past the end it throws (a 500).
fn substring(s: &str, begin: usize) -> Result<&str, EsException> {
    s.get(begin..).ok_or_else(|| {
        let length = s.encode_utf16().count();
        EsException {
            status: 500,
            ..EsException::java("string_index_out_of_bounds_exception", format!("Range [{begin}, {length}) out of bounds for length {length}"))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the node selector of a one-node cluster that `_local` selects
    const ALL: fn(&[String]) -> Result<bool, EsException> = |ids| Ok(ids.iter().any(|i| i == "_local"));

    #[test]
    fn preferences_pick_shards_as_operation_routing_does() {
        assert!(preferred(None, "i", 3, &ALL).unwrap());
        assert!(preferred(Some("_shards:0,2"), "i", 2, &ALL).unwrap());
        assert!(!preferred(Some("_shards:0,2"), "i", 1, &ALL).unwrap());
        assert!(preferred(Some("_shards:1|_local"), "i", 1, &ALL).unwrap());
        assert!(preferred(Some("custom"), "i", 1, &ALL).unwrap());
        assert_eq!(preferred(Some("_nope"), "i", 0, &ALL).unwrap_err().reason, "no Preference for [_nope]");
        assert_eq!(preferred(Some("_shards:x"), "i", 0, &ALL).unwrap_err().error_type, "number_format_exception");
        assert_eq!(preferred(Some("_shards:0|_shards:1"), "i", 0, &ALL).unwrap_err().reason, "unknown preference [SHARDS]");
        assert_eq!(
            preferred(Some("_only_nodes:a,b"), "i", 2, &ALL).unwrap_err().reason,
            "no data nodes with criterion [a,b] found for shard: [i][2]"
        );
        assert!(preferred(Some("_only_nodes:_local"), "i", 2, &ALL).unwrap());
        let bounds = preferred(Some("_shards"), "i", 0, &ALL).unwrap_err();
        assert_eq!((bounds.status, bounds.reason.as_str()), (500, "Range [8, 7) out of bounds for length 7"));
    }
}
