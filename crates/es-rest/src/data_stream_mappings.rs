// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/data-streams/src/main/java/org/elasticsearch/datastreams/:
//   rest/RestGetDataStreamMappingsAction.java, rest/RestUpdateDataStreamMappingsAction.java,
//   action/TransportGetDataStreamMappingsAction.java, action/TransportUpdateDataStreamMappingsAction.java
// and server/src/main/java/org/elasticsearch/:
//   action/datastreams/GetDataStreamMappingsAction.java (Response, DataStreamMappingsResponse.toXContent),
//   action/datastreams/UpdateDataStreamMappingsAction.java (Response, DataStreamMappingsResponse.toXContent),
//   cluster/metadata/Template.java (parseMappings)
//
// The data stream mappings API: GET and PUT /_data_stream/{name}/_mappings.
// The names resolve with IndicesOptions.DEFAULT; each data stream's update
// succeeds or fails on its own, a failure reported in its entry.

use es_data::json::{parse_prefix, JVal};
use es_index::errors::EsException;
use serde_json::Value;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::Project;
use crate::rest::RestRequest;

/// Mapping.EMPTY.toCompressedXContent(): what a failed update reports as
/// both mappings
const EMPTY_MAPPING: &str = r#"{"_doc":{}}"#;

/// A mapping source as XContentHelper.convertToMap reads it: none when it
/// is an empty map.
fn non_empty(source: &[u8]) -> Option<String> {
    match serde_json::from_slice::<Value>(source) {
        Ok(Value::Object(m)) if m.is_empty() => None,
        Ok(v) => Some(v.to_string()),
        Err(_) => Some(String::from_utf8_lossy(source).into_owned()),
    }
}

/// The data stream names a request's expression resolves to
/// (IndexNameExpressionResolver.dataStreamNames with IndicesOptions.DEFAULT).
fn data_stream_names(node: &Node, names: &[String]) -> Result<Vec<String>, EsException> {
    let project = Project::from_node(node)?;
    crate::data_streams::data_stream_names(&project, IndicesOptions::STRICT_EXPAND_OPEN, names)
}

/// RestGetDataStreamMappingsAction: GET /_data_stream/{name}/_mappings
pub fn get_data_stream_mappings(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    req.finish_prepare()?;
    let selected = data_stream_names(node, &names)?;
    let indices = node.indices_service()?;
    let mut entries = Vec::with_capacity(selected.len());
    for name in &selected {
        let (own, effective) = indices.data_stream_mappings(name)?;
        let own = serde_json::from_slice::<Value>(&own).map(|v| v.to_string()).unwrap_or_else(|_| "{}".into());
        entries.push(format!(r#"{{"name":{},"mappings":{own},"effective_mappings":{effective}}}"#, string(name)));
    }
    Ok(Response::json(200, format!(r#"{{"data_streams":[{}]}}"#, entries.join(","))))
}

/// RestUpdateDataStreamMappingsAction: PUT /_data_stream/{name}/_mappings
pub fn put_data_stream_mappings(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // Template.parseMappings at the body's first token: an object is read
    // with mapOrdered and written back as JSON
    let (root, _) = parse_prefix(req.required_content()?).map_err(body_parse_error)?;
    let mappings = match &root.val {
        JVal::Obj(_) => {
            let crate::update::Value::Map(m) = crate::update::from_node(&root, false) else { unreachable!("an object reads as a map") };
            let mut out = String::new();
            crate::update::write_map(&m, &mut out);
            out.into_bytes()
        }
        JVal::Str(_) => {
            return Err(EsException::not_supported("mappings given as a base64 string to the data stream mappings API are not supported yet"))
        }
        _ => return Err(EsException::illegal_argument(format!("Unexpected token: {}", root.val.token_name()))),
    };
    let dry_run = req.param_as_bool("dry_run", false)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let names = split_string_by_comma(&req.param("name").unwrap_or_default());
    req.finish_prepare()?;
    let selected = data_stream_names(node, &names)?;
    let indices = node.indices_service()?;
    let streams = indices.data_stream_custom();
    let mut entries = Vec::with_capacity(selected.len());
    for name in &selected {
        let system = streams
            .as_ref()
            .and_then(|c| c.get(es_index::data_streams::DATA_STREAM_CUSTOM))
            .and_then(|d| d.get(name))
            .is_some_and(|ds| matches!(ds.get("system"), Some(es_codec::smile::SmileValue::Bool(true))));
        let outcome = match system {
            true => Err("Cannot update a system data stream".to_string()),
            false => indices.update_data_stream_mappings(name, &mappings, dry_run).map_err(|e| e.reason),
        };
        // UpdateDataStreamMappingsAction.DataStreamMappingsResponse.toXContent
        let mut fields = vec![format!(r#""name":{}"#, string(name))];
        match outcome {
            Ok(effective) => {
                fields.push(r#""applied_to_data_stream":true"#.to_string());
                if let Some(m) = non_empty(&mappings) {
                    fields.push(format!(r#""mappings":{m}"#));
                }
                if effective.as_object().is_some_and(|m| !m.is_empty()) {
                    fields.push(format!(r#""effective_mappings":{effective}"#));
                }
            }
            Err(message) => {
                fields.push(r#""applied_to_data_stream":false"#.to_string());
                fields.push(format!(r#""error":{}"#, string(&message)));
                fields.push(format!(r#""mappings":{EMPTY_MAPPING}"#));
                fields.push(format!(r#""effective_mappings":{EMPTY_MAPPING}"#));
            }
        }
        entries.push(format!("{{{}}}", fields.join(",")));
    }
    Ok(Response::json(200, format!(r#"{{"data_streams":[{}]}}"#, entries.join(","))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_mappings_are_left_out() {
        assert_eq!(non_empty(b"{}"), None);
        assert_eq!(non_empty(br#"{"properties":{}}"#).as_deref(), Some(r#"{"properties":{}}"#));
    }
}
