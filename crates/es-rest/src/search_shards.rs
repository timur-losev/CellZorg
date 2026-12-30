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
    let routing = crate::search_params::search_routing(req)?;
    req.param_as_bool("local", false)?;
    let preference = req.param("preference");
    // ClusterSearchShardsRequest: lenientExpandOpen
    let options = IndicesOptions::from_request(req, IndicesOptions::LENIENT_EXPAND_OPEN)?;
    req.finish_prepare()?;
    let expressions = split_string_by_comma(index.as_deref().unwrap_or(""));
    let (project, targets) = node.search_shard_ids(index.as_deref(), routing.as_deref(), options)?;
    let names: Vec<String> = targets.iter().map(|(n, _)| n.clone()).collect();
    if let Some(project) = &project {
        project.check_blocks(BlockLevel::MetadataRead, &names)?;
    }
    // the groups: OperationRouting.searchShards, sorted by ShardId (the
    // shard number, then the index name)
    let mut groups: Vec<(u32, usize)> = Vec::new();
    for (t, (_, shards)) in targets.iter().enumerate() {
        for &shard in shards {
            let selects = |ids: &[String]| crate::nodes_info::resolve_nodes(&node.local, ids);
            if preferred(preference.as_deref(), &targets[t].0, shard, &selects)? {
                groups.push((shard, t));
            }
        }
    }
    groups.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| targets[a.1].0.cmp(&targets[b.1].0)));
    // each group's copy: the primary, started on this node
    let routings = match &project {
        Some(project) => crate::cluster_state::routing_entries(node, project, Some(&names))?,
        None => Vec::new(),
    };
    let mut shards = Vec::with_capacity(groups.len());
    for &(shard, t) in &groups {
        let Some(routing) = routings.iter().find(|r| r.name == targets[t].0) else {
            return Err(EsException::not_supported(format!(
                "the search shards of index [{}], served read-only from its directory, are not supported yet",
                targets[t].0
            )));
        };
        if routing.copies[shard as usize].iter().any(|c| c.assigned().is_some_and(|a| a.started)) {
            return Err(EsException::not_supported(format!(
                "the search shards of [{}][{shard}], which has started copies on other nodes, are not supported yet",
                routing.name
            )));
        }
        // a shard group holds the active copies: none for an unassigned
        // primary
        if routing.primary_started(shard as usize) {
            shards.push(format!("[{}]", routing.started(shard as usize)));
        } else {
            shards.push("[]".to_string());
        }
    }
    let nodes = if groups.is_empty() { String::new() } else { node.local.to_xcontent() };
    // indicesAndFilters, a HashMap filled in the concrete indices' order
    let mut indices = Vec::with_capacity(names.len());
    if let Some(project) = &project {
        let resolved = resolve_expressions(project, &expressions)?;
        let all_indices = resolved.is_empty() || (resolved.len() == 1 && resolved.contains("_all"));
        let keys: Vec<&str> = names.iter().map(String::as_str).collect();
        for i in core_codec_lucene::java_hash::hash_map_order(&keys) {
            let name = &names[i];
            let mut fields = Vec::new();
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
            if !aliases.is_empty() {
                let listed: Vec<String> = aliases.iter().map(|a| string(a)).collect();
                fields.push(format!(r#""aliases":[{}]"#, listed.join(",")));
                if let Some(filter) = alias_filter(project, name, &resolved)? {
                    fields.push(format!(r#""filter":{filter}"#));
                }
            }
            indices.push(format!("{}:{{{}}}", string(name), fields.join(",")));
        }
    }
    Ok(Response::json(
        200,
        format!(r#"{{"nodes":{{{nodes}}},"indices":{{{}}},"shards":[{}]}}"#, indices.join(","), shards.join(",")),
    ))
}

/// SearchService.buildAliasFilter's query, as its builder prints it: the
/// filter of the one filtering alias, or a bool query of their filters as
/// should clauses; None when the index is searched unfiltered.
fn alias_filter(
    project: &crate::resolver::Project,
    index: &str,
    resolved: &std::collections::BTreeSet<String>,
) -> Result<Option<String>, EsException> {
    let Some(aliases) = filtering_aliases(project, index, resolved)? else {
        return Ok(None);
    };
    let Some(filters) = crate::aliases::alias_filter_sources(project, index, &aliases)? else {
        return Ok(None);
    };
    let query = match filters.as_slice() {
        [one] => one.clone(),
        _ => json!({ "bool": { "should": filters } }),
    };
    crate::query_builder_json::render_query(&query).map(Some).ok_or_else(|| {
        EsException::not_supported(format!("printing the filter of the aliases [{}] of index [{index}] is not supported yet", aliases.join(", ")))
    })
}

/// preferenceActiveShardIterator over this node's one copy of a shard:
/// `_shards:` keeps the shards it lists (then the preference after `|`
/// applies); `_only_nodes:` fails when its nodes (`selects`: whether
/// they include this node) hold no copy; the other preferences pick among
/// copies (one here).
pub(crate) fn preferred(
    preference: Option<&str>,
    index: &str,
    shard: u32,
    selects: &dyn Fn(&[String]) -> Result<bool, EsException>,
) -> Result<bool, EsException> {
    let Some(mut preference) = preference.filter(|p| !p.is_empty()) else {
        return Ok(true);
    };
    if !preference.starts_with('_') {
        return Ok(true);
    }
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
    if kind(preference)? == "_shards" {
        let rest = substring(preference, "_shards".len() + 1)?;
        let (ids, after) = match rest.split_once('|') {
            Some((ids, after)) => (ids, Some(after)),
            None => (rest, None),
        };
        let mut found = false;
        for id in split_string_by_comma(ids) {
            let n: i32 = id.parse().map_err(|_| EsException::java("number_format_exception", format!("For input string: \"{id}\"")))?;
            found |= n == shard as i32;
            if found {
                break;
            }
        }
        if !found {
            return Ok(false);
        }
        match after {
            None | Some("") => return Ok(true),
            Some(after) => preference = after,
        }
    }
    if preference.starts_with('_') {
        match kind(preference)? {
            "_prefer_nodes" => {
                substring(preference, "_prefer_nodes".len() + 1)?;
            }
            "_local" | "_only_local" => {}
            "_only_nodes" => {
                // onlyNodeSelectorActiveInitializingShardsIt: a String.split,
                // so an empty list is one empty name
                let attributes: Vec<String> = substring(preference, "_only_nodes".len() + 1)?.split(',').map(str::to_string).collect();
                if !selects(&attributes)? {
                    return Err(EsException::illegal_argument(format!(
                        "no data nodes with {} [{}] found for shard: [{index}][{shard}]",
                        if attributes.len() == 1 { "criteria" } else { "criterion" },
                        attributes.join(","),
                    )));
                }
            }
            // the enum constant's name (Preference has no toString)
            _ => return Err(EsException::illegal_argument("unknown preference [SHARDS]")),
        }
    }
    Ok(true)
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
