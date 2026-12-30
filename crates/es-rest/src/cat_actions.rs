// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/cat/RestAliasAction.java, rest/action/cat/RestCountAction.java,
//   rest/action/cat/RestHealthAction.java, rest/action/cat/RestTemplatesAction.java,
//   rest/action/cat/RestCatComponentTemplateAction.java,
//   action/admin/indices/template/get/TransportGetIndexTemplatesAction.java (the lookup),
//   action/admin/indices/template/get/TransportGetComposableIndexTemplateAction.java,
//   action/admin/indices/template/get/GetComposableIndexTemplateAction.java (Request)
//   rest/action/cat/RestFielddataAction.java
//
// The cat APIs over aliases, document counts, cluster health and
// templates: each builds its table from the transport response the
// matching JSON API answers with.

use std::time::Instant;

use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::index_templates::ComposableIndexTemplate;
use es_index::legacy_templates::IndexTemplateMetadata;
use es_index::templates::{ComponentTemplate, Template};
use serde_json::Value as Json;

use crate::action::Node;
use crate::aliases::{aliases_by_index, GET_ALIASES_OPTIONS};
use crate::cat::{build_response, cat_request, java_fixed, Table, Value};
use crate::glob::{glob_match, is_simple_match_pattern};
use crate::http::Response;
use crate::indices_options::IndicesOptions;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

/// Strings.commaDelimitedListToStringArray: empty tokens kept (a trailing
/// comma adds one); no value, no tokens.
fn comma_delimited_list(s: Option<&str>) -> Vec<String> {
    match s {
        None | Some("") => Vec::new(),
        Some(s) => s.split(',').map(str::to_string).collect(),
    }
}

/// RestUtils.consumeDeprecatedLocalParameter: validated, no effect (and a
/// deprecation warning).
fn consume_local(req: &RestRequest) -> Result<(), EsException> {
    req.consume_deprecated_local_parameter()?;
    Ok(())
}

// ---- aliases

fn alias_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("alias", "alias:a;desc:alias name");
    table.add_cell_attr("index", "alias:i,idx;desc:index alias points to");
    table.add_cell_attr("filter", "alias:f,fi;desc:filter");
    table.add_cell_attr("routing.index", "alias:ri,routingIndex;desc:index routing");
    table.add_cell_attr("routing.search", "alias:rs,routingSearch;desc:search routing");
    table.add_cell_attr("is_write_index", "alias:w,isWriteIndex;desc:write index");
    table.end_headers();
    table
}

/// RestAliasAction: GET /_cat/aliases[/{alias}]. The aliases of indices;
/// data stream aliases, which the response holds apart, are not listed.
pub fn aliases(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, alias_table, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        let aliases = comma_delimited_list(req.param("alias").as_deref());
        let options = IndicesOptions::from_request(req, GET_ALIASES_OPTIONS)?;
        req.finish_prepare()?;
        let project = Project::from_node(node)?;
        let concrete = concrete_index_names(&project, options, true, &[])?;
        // TransportGetAliasesAction.checkBlock
        project.check_blocks(BlockLevel::MetadataRead, &concrete)?;
        let mut table = alias_table(req);
        for (index, list) in aliases_by_index(&project, &aliases, &concrete) {
            for (alias, am) in list {
                let has_length = |s: &Option<String>| s.as_deref().filter(|s| !s.is_empty()).unwrap_or("-").to_string();
                table.start_row();
                table.add_cell(alias.as_str());
                table.add_cell(index);
                table.add_cell(if am.filter.is_some() { "*" } else { "-" });
                table.add_cell(has_length(&am.index_routing));
                table.add_cell(has_length(&am.search_routing));
                table.add_cell(am.write_index.map_or("-".to_string(), |w| w.to_string()));
                table.end_row();
            }
        }
        build_response(&table, req)
    })
}

// ---- count

fn count_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers_with_timestamp();
    table.add_cell_attr("count", "alias:dc,docs.count,docsCount;desc:the document count");
    table.end_headers();
    table
}

/// cat RestCountAction: GET|POST /_cat/count[/{index}]. A search of size 0
/// counting every hit, with the query of the body or of the URL.
pub fn count(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, count_table, |req| {
        let started = Instant::now();
        let index = req.param("index");
        let params = crate::search_params::read_cat_count_params(req)?;
        req.finish_prepare()?;
        let counted = node.run_search_or_count(req, false, index, params, started)?;
        let total = serde_json::from_str::<Json>(&counted.body)
            .ok()
            .and_then(|v| v.get("count").and_then(Json::as_i64))
            .ok_or_else(|| EsException::internal("the count response holds no count"))?;
        let mut table = count_table(req);
        table.start_row();
        table.add_cell(Value::Long(total));
        table.end_row();
        build_response(&table, req)
    })
}

// ---- fielddata

fn fielddata_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("id", "desc:node id");
    table.add_cell_attr("host", "alias:h;desc:host name");
    table.add_cell_attr("ip", "desc:ip address");
    table.add_cell_attr("node", "alias:n;desc:node name");
    table.add_cell_attr("field", "alias:f;desc:field name");
    table.add_cell_attr("size", "text-align:right;alias:s;desc:field data usage");
    table.end_headers();
    table
}

/// RestFielddataAction: GET /_cat/fielddata[/{fields}]. The node's
/// indices statistics with the field data of the fields named (all of
/// them by default), a row per field.
pub fn fielddata(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, fielddata_table, |req| {
        let fields = req.param("fields").map(|v| crate::indices_options::split_string_by_comma(&v));
        req.finish_prepare()?;
        let mut flags = es_index::stats::CommonStatsFlags::none();
        flags.set(es_index::stats::Flag::FieldData, true);
        flags.field_data_fields = fields.unwrap_or_else(|| vec!["*".to_string()]);
        let stats = node.indices_service()?.node_indices_stats(&flags)?;
        let mut table = fielddata_table(req);
        let local = &node.local;
        if let Some(per_field) = stats.stats.field_data.as_ref().and_then(|f| f.fields.as_ref()) {
            for (field, size) in per_field.stats.iter() {
                table.start_row();
                table.add_cell(local.id.as_str());
                table.add_cell(local.host_name.as_str());
                table.add_cell(local.host_address.as_str());
                table.add_cell(local.name.as_str());
                table.add_cell(field);
                table.add_cell(Value::Bytes(*size));
                table.end_row();
            }
        }
        build_response(&table, req)
    })
}

// ---- health

fn health_table(_: &RestRequest) -> Table {
    let mut t = Table::new();
    t.start_headers_with_timestamp();
    t.add_cell_attr("cluster", "alias:cl;desc:cluster name");
    t.add_cell_attr("status", "alias:st;desc:health status");
    t.add_cell_attr("node.total", "alias:nt,nodeTotal;text-align:right;desc:total number of nodes");
    t.add_cell_attr("node.data", "alias:nd,nodeData;text-align:right;desc:number of nodes that can store data");
    t.add_cell_attr("shards", "alias:t,sh,shards.total,shardsTotal;text-align:right;desc:total number of shards");
    t.add_cell_attr("pri", "alias:p,shards.primary,shardsPrimary;text-align:right;desc:number of primary shards");
    t.add_cell_attr("relo", "alias:r,shards.relocating,shardsRelocating;text-align:right;desc:number of relocating nodes");
    t.add_cell_attr(
        "init",
        "alias:i,shards.initializing,shardsInitializing;text-align:right;desc:number of initializing nodes",
    );
    t.add_cell_attr("unassign", "alias:u,shards.unassigned,shardsUnassigned;text-align:right;desc:number of unassigned shards");
    t.add_cell_attr(
        "unassign.pri",
        "alias:up,shards.unassigned.primary,shardsUnassignedPrimary;text-align:right;desc:number of unassigned primary shards",
    );
    t.add_cell_attr("pending_tasks", "alias:pt,pendingTasks;text-align:right;desc:number of pending tasks");
    t.add_cell_attr("max_task_wait_time", "alias:mtwt,maxTaskWaitTime;text-align:right;desc:wait time of longest task pending");
    t.add_cell_attr(
        "active_shards_percent",
        "alias:asp,activeShardsPercent;text-align:right;desc:active number of shards in percent",
    );
    t.end_headers();
    t
}

/// RestHealthAction: GET /_cat/health. The cluster health of a request
/// naming no index and waiting for nothing; on a single node nothing
/// relocates, initializes or waits, and every primary is assigned.
pub fn health(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, health_table, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        req.finish_prepare()?;
        let h = crate::health::cluster_health_summary(node);
        let mut t = health_table(req);
        t.start_row();
        let (nodes, data_nodes) = crate::coordinator::node_counts(node);
        t.add_cell(node.settings.cluster_name.as_str());
        t.add_cell(h.status);
        t.add_cell(nodes as i32);
        t.add_cell(data_nodes as i32);
        t.add_cell(h.active_shards as i32);
        t.add_cell(h.active_primary_shards as i32);
        // relocating, initializing
        t.add_cell(0);
        t.add_cell(h.initializing_shards as i32);
        t.add_cell(h.unassigned_shards as i32);
        t.add_cell(0);
        t.add_cell(0);
        // the longest a pending task waited: none waits
        t.add_cell("-");
        t.add_cell(format!("{}%", java_fixed(h.active_shards_percent, 1)));
        t.end_row();
        build_response(&t, req)
    })
}

// ---- templates

fn templates_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("name", "alias:n;desc:template name");
    table.add_cell_attr("index_patterns", "alias:t;desc:template index patterns");
    table.add_cell_attr("order", "alias:o,p;desc:template application order/priority number");
    table.add_cell_attr("version", "alias:v;desc:version");
    table.add_cell_attr("composed_of", "alias:c;desc:component templates comprising index template");
    table.end_headers();
    table
}

/// TransportGetIndexTemplatesAction: every legacy template when no name
/// is given, else those each name matches (a pattern) or names, in turn.
fn legacy_templates(node: &Node, names: &[String]) -> Result<Vec<(String, IndexTemplateMetadata)>, EsException> {
    let stored = node.indices_service()?.legacy_templates();
    let mut positions: Vec<usize> = Vec::new();
    if names.is_empty() {
        positions.extend(0..stored.len());
    }
    for name in names {
        if is_simple_match_pattern(name) {
            positions.extend((0..stored.len()).filter(|&i| glob_match(name, &stored[i].0)));
        } else if let Some(i) = stored.iter().position(|(k, _)| k == name) {
            positions.push(i);
        }
    }
    let mut out = Vec::with_capacity(positions.len());
    for i in positions {
        let (k, t) = &stored[i];
        out.push((k.clone(), t.as_ref().map_err(|u| u.clone().into_legacy_template_exception(k))?.clone()));
    }
    Ok(out)
}

/// TransportGetComposableIndexTemplateAction: every composable template
/// when no name is given; those a pattern matches, in a new HashMap's
/// order; the one named, or none (its ResourceNotFoundException, which
/// the cat action takes for an empty response).
fn composable_templates(node: &Node, name: Option<&str>) -> Result<Vec<(String, ComposableIndexTemplate)>, EsException> {
    let stored = node.indices_service()?.index_templates();
    let results = match name {
        None => stored,
        Some(n) if is_simple_match_pattern(n) => {
            let matched: Vec<_> = stored.into_iter().filter(|(k, _)| glob_match(n, k)).collect();
            let keys: Vec<&str> = matched.iter().map(|(k, _)| k.as_str()).collect();
            core_codec_lucene::java_hash::hash_map_order(&keys).into_iter().map(|i| matched[i].clone()).collect()
        }
        Some(n) => stored.into_iter().filter(|(k, _)| k == n).collect(),
    };
    let mut out = Vec::with_capacity(results.len());
    for (k, v) in results {
        let t = ComposableIndexTemplate::from_gateway(&v);
        t.modelled(&k)?;
        out.push((k, t));
    }
    Ok(out)
}

/// RestTemplatesAction: GET /_cat/templates[/{name}]. The legacy templates,
/// then the composable ones.
pub fn templates(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, templates_table, |req| {
        let match_pattern = if req.has_param("name") { req.param("name") } else { None };
        let _master_timeout = req.param_as_time("master_timeout")?;
        consume_local(req)?;
        // GetComposableIndexTemplateAction.Request
        if match_pattern.as_deref().is_some_and(|n| n.contains(',')) {
            return Err(EsException::illegal_argument("template name may not contain ','"));
        }
        req.finish_prepare()?;
        let names: Vec<String> = match_pattern.iter().cloned().collect();
        // GetIndexTemplatesRequest.validate
        if names.iter().any(|n| !n.chars().any(|c| !c.is_whitespace())) {
            return Err(EsException::validation(&["name is missing".to_string()]));
        }
        let legacy = legacy_templates(node, &names)?;
        let composable = composable_templates(node, match_pattern.as_deref())?;
        let mut table = templates_table(req);
        for (name, t) in &legacy {
            table.start_row();
            table.add_cell(name.as_str());
            table.add_cell(format!("[{}]", t.patterns.join(", ")));
            table.add_cell(t.order);
            table.add_cell(Value::opt_int(t.version));
            table.add_cell("");
            table.end_row();
        }
        for (name, t) in &composable {
            table.start_row();
            table.add_cell(name.as_str());
            table.add_cell(format!("[{}]", t.index_patterns.join(", ")));
            table.add_cell(Value::Long(t.priority_or_zero()));
            table.add_cell(Value::opt_long(t.version));
            table.add_cell(format!("[{}]", t.composed_of.join(", ")));
            table.end_row();
        }
        build_response(&table, req)
    })
}

// ---- component templates

fn component_templates_table(_: &RestRequest) -> Table {
    let mut table = Table::new();
    table.start_headers();
    table.add_cell_attr("name", "alias:n;desc:component template name");
    table.add_cell_attr("version", "alias:v;desc:version");
    table.add_cell_attr("alias_count", "alias:a;desc:alias count");
    table.add_cell_attr("mapping_count", "alias:m;desc:mapping count");
    table.add_cell_attr("settings_count", "alias:s;desc:settings count");
    table.add_cell_attr("metadata_count", "alias:me;desc:metadata count");
    table.add_cell_attr("included_in", "alias:i;desc:included in");
    table.end_headers();
    table
}

/// RestCatComponentTemplateAction.countSubAttributes: a list counts its
/// items' counts, an object its entries, anything else one.
fn count_sub_attributes(v: &Json) -> i32 {
    match v {
        Json::Array(items) => items.iter().map(count_sub_attributes).sum(),
        Json::Object(entries) => entries.len() as i32,
        _ => 1,
    }
}

/// RestCatComponentTemplateAction.countMappingInTemplate: the counts of
/// the values under the mapping's `_doc` (stored mappings always have
/// that single root).
fn count_mapping_in_template(template: &Template) -> Result<i32, EsException> {
    let Some(m) = &template.mappings else { return Ok(0) };
    let root: Json =
        serde_json::from_slice(m).map_err(|e| EsException::internal(format!("mapping source is not JSON: {e}")))?;
    Ok(match root.get("_doc") {
        Some(Json::Object(doc)) => doc.values().map(count_sub_attributes).sum(),
        _ => 0,
    })
}

/// RestCatComponentTemplateAction: GET /_cat/component_templates[/{name}].
pub fn component_templates(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    cat_request(req, component_templates_table, |req| {
        let match_pattern = if req.has_param("name") { req.param("name") } else { None };
        let _master_timeout = req.param_as_time("master_timeout")?;
        consume_local(req)?;
        req.finish_prepare()?;
        let service = node.indices_service()?;
        // buildReverseIndexOnComposedOfToIndexName: each component
        // template's HashSet of the composable templates composed of it
        let mut included_in: Vec<(String, core_codec_lucene::java_hash::JavaHashSet)> = Vec::new();
        for (name, v) in service.index_templates() {
            let t = ComposableIndexTemplate::from_gateway(&v);
            for composed in &t.composed_of {
                match included_in.iter_mut().find(|(c, _)| c == composed) {
                    Some((_, set)) => set.insert(&name),
                    None => {
                        let mut set = core_codec_lucene::java_hash::JavaHashSet::new();
                        set.insert(&name);
                        included_in.push((composed.clone(), set));
                    }
                }
            }
        }
        let mut table = component_templates_table(req);
        for (name, v) in service.component_templates() {
            if match_pattern.as_deref().is_some_and(|p| !glob_match(p, &name)) {
                continue;
            }
            let ct = ComponentTemplate::from_gateway(&v).map_err(|u| u.into_exception(&name))?;
            let template = &ct.template;
            let included: Vec<&str> =
                included_in.iter().find(|(c, _)| *c == name).map(|(_, s)| s.iter().collect()).unwrap_or_default();
            table.start_row();
            table.add_cell(name.as_str());
            table.add_cell(Value::opt_long(ct.version));
            table.add_cell(template.aliases.as_ref().map_or(0, |a| a.len() as i32));
            table.add_cell(count_mapping_in_template(template)?);
            table.add_cell(template.settings.as_ref().map_or(0, |s| s.len() as i32));
            table.add_cell(ct.meta.as_ref().and_then(Json::as_object).map_or(0, |m| m.len() as i32));
            // AbstractCollection.toString
            table.add_cell(format!("[{}]", included.join(", ")));
            table.end_row();
        }
        build_response(&table, req)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapping_count_counts_the_entries_under_doc() {
        let t = |m: &str| Template { mappings: Some(m.as_bytes().to_vec()), ..Template::default() };
        let c = |m: &str| count_mapping_in_template(&t(m)).unwrap();
        assert_eq!(c(r#"{"_doc":{"properties":{"a":{"type":"keyword"},"b":{"type":"long"}}}}"#), 2);
        assert_eq!(c(r#"{"_doc":{"dynamic":"strict","properties":{"a":{}}}}"#), 2);
        assert_eq!(c(r#"{"_doc":{"dynamic_templates":[{"x":{}},{"y":{}}]}}"#), 2);
        assert_eq!(c(r#"{}"#), 0);
    }

    #[test]
    fn comma_delimited_list_keeps_empty_tokens() {
        assert_eq!(comma_delimited_list(None), Vec::<String>::new());
        assert_eq!(comma_delimited_list(Some("a,,b,")), vec!["a", "", "b", ""]);
    }
}
