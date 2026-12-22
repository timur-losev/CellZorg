// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestResolveIndexAction.java (prepareRequest,
//     parseXContent)
//   action/admin/indices/resolve/ResolveIndexAction.java (Request
//     .DEFAULT_INDICES_OPTIONS, ResolvedIndex, ResolvedAlias,
//     ResolvedDataStream, Response.toXContent, TransportAction.doExecute,
//     resolveIndices, indexModeFilter, enrichIndexAbstraction,
//     getAliasIndexStream, Attribute)
//   index/IndexMode.java (fromString, getName)
//
// GET /_resolve/index/{name}: the indices, aliases and data streams the
// expressions name, each listed once and sorted by name. Remote cluster
// expressions (cluster:index) are refused: this node has no remote
// clusters to fan out to.

use es_index::errors::EsException;
use es_index::settings::IndexMode;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::{is_remote_index_name, resolve_abstractions, Project, Selector};
use crate::rest::RestRequest;

/// IndexMode.values() in declaration order
const INDEX_MODES: [IndexMode; 8] = [
    IndexMode::Standard,
    IndexMode::TimeSeries,
    IndexMode::Logsdb,
    IndexMode::Lookup,
    IndexMode::Columnar,
    IndexMode::LogsdbColumnar,
    IndexMode::VectordbDocument,
    IndexMode::VectordbColumnar,
];

/// IndexMode.fromString: the name, case ignored
fn index_mode_from_string(value: &str) -> Result<IndexMode, EsException> {
    let lower = value.to_lowercase();
    INDEX_MODES.iter().copied().find(|m| m.name() == lower).ok_or_else(|| {
        EsException::illegal_argument(format!(
            "[{value}] is an invalid index mode, valid modes are: [{}]",
            INDEX_MODES.iter().map(|m| m.name()).collect::<Vec<_>>().join(",")
        ))
    })
}

/// An index's mode: its index.mode setting, standard when unset
fn mode_of(project: &Project, index: &str) -> IndexMode {
    project
        .indices
        .get(index)
        .and_then(|m| match m.settings.get("index.mode") {
            Some(es_codec::index_metadata::SettingValue::Str(v)) => es_index::settings::parse_index_mode(v).ok(),
            _ => None,
        })
        .unwrap_or(IndexMode::Standard)
}

struct ResolvedIndex {
    name: String,
    aliases: Vec<String>,
    attributes: Vec<&'static str>,
    data_stream: Option<String>,
    mode: IndexMode,
}

/// RestResolveIndexAction + ResolveIndexAction.TransportAction
pub fn resolve_index(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    let modes: Option<Vec<IndexMode>> = match req.param("mode") {
        None => None,
        Some(m) => Some(m.split(',').map(index_mode_from_string).collect::<Result<_, _>>()?),
    };
    // Request.DEFAULT_INDICES_OPTIONS: strictExpandOpen
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN)?;
    // withContentOrSourceParamParserOrNull + parseXContent: no field is
    // accepted outside cross-project mode
    let body = crate::search_params::content_or_source_param(req)?;
    if !body.is_empty() {
        let (root, _) = es_data::json::parse_prefix(&body).map_err(crate::admin::body_parse_error)?;
        match &root.val {
            es_data::json::JVal::Obj(fields) => {
                if let Some((name, field)) = fields.first() {
                    let (line, column) = field.key.unwrap_or((field.line, field.column));
                    return Err(EsException::parsing(line, column, format!("request does not support [{name}]")));
                }
            }
            other => {
                return Err(EsException::parsing(
                    root.line,
                    root.column,
                    format!("Expected [START_OBJECT] but found [{}]", token_name(other)),
                ));
            }
        }
    }
    req.finish_prepare()?;
    // RemoteClusterService.groupIndices
    if let Some(remote) = names.iter().find(|n| is_remote_index_name(n)) {
        return Err(EsException::not_supported(format!("remote index expressions such as [{remote}] are not supported yet")));
    }
    let project = Project::from_node(node)?;
    let mut indices: Vec<ResolvedIndex> = Vec::new();
    let mut aliases: Vec<(String, Vec<String>)> = Vec::new();
    let mut data_streams: Vec<(String, Vec<String>)> = Vec::new();
    if !names.is_empty() {
        // a standalone match-all resolves as "**", which keeps aliases
        let names = if names.len() == 1 && (names[0] == "_all" || names[0] == "*") { vec!["**".to_string()] } else { names };
        let wanted = |index: &str| modes.as_ref().is_none_or(|m| m.contains(&mode_of(&project, index)));
        for (resource, selector) in resolve_abstractions(&project, options, &names)? {
            if let Some(meta) = project.indices.get(&resource) {
                if !wanted(&resource) {
                    continue;
                }
                let mut attributes = vec![if meta.open { "open" } else { "closed" }];
                if meta.hidden {
                    attributes.push("hidden");
                }
                if meta.system {
                    attributes.push("system");
                }
                if meta.frozen {
                    attributes.push("frozen");
                }
                attributes.sort();
                indices.push(ResolvedIndex {
                    name: resource.clone(),
                    aliases: meta.aliases.keys().cloned().collect(),
                    attributes,
                    data_stream: meta.data_stream.clone(),
                    mode: mode_of(&project, &resource),
                });
            } else if let Some(alias) = project.aliases.get(&resource) {
                // the project model does not track the data streams of a
                // data stream alias, whose backing indices it would list
                if alias.data_stream {
                    return Err(EsException::not_supported(format!(
                        "resolving the data stream alias [{resource}] is not supported yet"
                    )));
                }
                let mut members: Vec<String> = alias.indices.iter().filter(|i| wanted(i)).cloned().collect();
                if modes.is_some() && members.is_empty() {
                    continue;
                }
                members.sort();
                aliases.push((resource.clone(), members));
            } else if let Some(ds) = project.data_streams.get(&resource) {
                // DataStream.getIndices (the backing indices), or those of
                // the selected component
                let members = match selector {
                    None | Some(Selector::Data) => ds.indices.clone(),
                    Some(Selector::Failures) => ds.failure_indices.clone(),
                };
                let members: Vec<String> = members.into_iter().filter(|i| wanted(i)).collect();
                if modes.is_some() && members.is_empty() {
                    continue;
                }
                data_streams.push((resource.clone(), members));
            }
        }
        indices.sort_by(|a, b| a.name.cmp(&b.name));
        aliases.sort_by(|a, b| a.0.cmp(&b.0));
        data_streams.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let list = |v: &[String]| v.iter().map(|s| string(s)).collect::<Vec<_>>().join(",");
    let indices: Vec<String> = indices
        .iter()
        .map(|i| {
            let mut out = format!(r#"{{"name":{}"#, string(&i.name));
            if !i.aliases.is_empty() {
                out.push_str(&format!(r#","aliases":[{}]"#, list(&i.aliases)));
            }
            let attributes: Vec<String> = i.attributes.iter().map(|a| string(a)).collect();
            out.push_str(&format!(r#","attributes":[{}]"#, attributes.join(",")));
            if let Some(ds) = i.data_stream.as_deref().filter(|d| !d.is_empty()) {
                out.push_str(&format!(r#","data_stream":{}"#, string(ds)));
            }
            out.push_str(&format!(r#","mode":{}}}"#, string(i.mode.name())));
            out
        })
        .collect();
    let aliases: Vec<String> = aliases
        .iter()
        .map(|(name, members)| {
            if members.is_empty() {
                format!(r#"{{"name":{}}}"#, string(name))
            } else {
                format!(r#"{{"name":{},"indices":[{}]}}"#, string(name), list(members))
            }
        })
        .collect();
    let data_streams: Vec<String> = data_streams
        .iter()
        .map(|(name, members)| {
            format!(r#"{{"name":{},"backing_indices":[{}],"timestamp_field":"@timestamp"}}"#, string(name), list(members))
        })
        .collect();
    Ok(Response::json(
        200,
        format!(r#"{{"indices":[{}],"aliases":[{}],"data_streams":[{}]}}"#, indices.join(","), aliases.join(","), data_streams.join(",")),
    ))
}

/// XContentParser.Token's name for a body's first token
fn token_name(v: &es_data::json::JVal) -> &'static str {
    use es_data::json::JVal;
    match v {
        JVal::Obj(_) => "START_OBJECT",
        JVal::Arr(_) => "START_ARRAY",
        JVal::Str(_) => "VALUE_STRING",
        JVal::Null => "VALUE_NULL",
        JVal::Bool(_) => "VALUE_BOOLEAN",
        _ => "VALUE_NUMBER",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_modes_parse_as_index_mode_from_string() {
        assert_eq!(index_mode_from_string("TIME_SERIES").unwrap(), IndexMode::TimeSeries);
        assert_eq!(
            index_mode_from_string("nope").unwrap_err().reason,
            "[nope] is an invalid index mode, valid modes are: \
             [standard,time_series,logsdb,lookup,columnar,logsdb_columnar,vectordb_document,vectordb_columnar]"
        );
    }
}
