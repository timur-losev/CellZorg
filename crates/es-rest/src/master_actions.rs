// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/master/TransportMasterNodeAction.java (the elected
//     master runs the action a node of the cluster forwards)
//   action/admin/indices/create/TransportCreateIndexAction.java
//     (masterOperation)
//   action/admin/indices/create/CreateIndexRequest.java (mapping: the
//     mapping wrapped under _doc)
//   libs/core/src/main/java/org/elasticsearch/core/TimeValue.java
//     (getStringRep; under libs/, not server/)
//
// The master node actions a node that joined this one forwards: each
// request is read off the wire, run as this node runs the REST request
// that asks for the same, and answered in the wire form of the action's
// response.

use std::sync::Arc;

use es_codec::index_metadata::SettingValue;
use es_codec::stream::StreamOut;
use es_index::errors::EsException;
use es_index::rollover::TimeValue;
use es_transport::create_index::CreateIndexRequest;
use es_transport::exception::{from_es_exception, WireException};
use es_transport::server::RequestHandler;
use serde_json::{Map, Value};

use crate::action::Node;
use crate::rest::RestRequest;

/// TimeValue.getStringRep: the duration and its unit's suffix
fn time_value_string(t: &TimeValue) -> String {
    let suffix = match t.nanos_per_unit {
        1 => "nanos",
        1_000 => "micros",
        1_000_000 => "ms",
        1_000_000_000 => "s",
        60_000_000_000 => "m",
        3_600_000_000_000 => "h",
        _ => "d",
    };
    format!("{}{suffix}", t.duration)
}

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} over the transport protocol is not supported yet"))
}

/// The JSON object of a response body
fn response_fields(body: &str) -> Result<Map<String, Value>, EsException> {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(EsException::internal(format!("the response [{body}] is not a JSON object"))),
    }
}

fn flag(fields: &Map<String, Value>, key: &str) -> bool {
    fields.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// TransportCreateIndexAction on the elected master
pub fn create_index_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], _version| {
        let request = CreateIndexRequest::read(body).map_err(|e| WireException::illegal_state(e.0))?;
        create_index(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn create_index(node: &Node, r: &CreateIndexRequest) -> Result<Vec<u8>, EsException> {
    if r.require_data_stream {
        return Err(not_supported("a create index request that requires a data stream"));
    }
    if r.initialize_failure_store {
        return Err(not_supported("a create index request that initializes a failure store"));
    }
    let mut body = Map::new();
    if !r.settings.is_empty() {
        let settings: Map<String, Value> = r
            .settings
            .iter()
            .map(|(k, v)| {
                let value = match v {
                    SettingValue::Str(s) => Value::String(s.clone()),
                    SettingValue::List(l) => Value::Array(l.iter().cloned().map(Value::String).collect()),
                };
                (k.clone(), value)
            })
            .collect();
        body.insert("settings".into(), Value::Object(settings));
    }
    // CreateIndexRequest.mapping: `{}`, or the mapping under `_doc`
    match serde_json::from_str::<Value>(&r.mappings) {
        Ok(Value::Object(m)) if m.is_empty() => {}
        Ok(Value::Object(mut m)) if m.len() == 1 && m.contains_key("_doc") => {
            body.insert("mappings".into(), m.remove("_doc").expect("checked"));
        }
        _ => return Err(EsException::illegal_argument(format!("the mappings [{}] are not a mapping under [_doc]", r.mappings))),
    }
    if !r.aliases.is_empty() {
        let mut aliases = Map::new();
        for a in &r.aliases {
            let mut alias = Map::new();
            if let Some(filter) = &a.filter {
                let filter: Value = serde_json::from_str(filter)
                    .map_err(|e| EsException::illegal_argument(format!("failed to parse filter for alias [{}]: {e}", a.name)))?;
                alias.insert("filter".into(), filter);
            }
            if let Some(routing) = &a.index_routing {
                alias.insert("index_routing".into(), Value::String(routing.clone()));
            }
            if let Some(routing) = &a.search_routing {
                alias.insert("search_routing".into(), Value::String(routing.clone()));
            }
            if let Some(w) = a.write_index {
                alias.insert("is_write_index".into(), Value::Bool(w));
            }
            if let Some(h) = a.is_hidden {
                alias.insert("is_hidden".into(), Value::Bool(h));
            }
            aliases.insert(a.name.clone(), Value::Object(alias));
        }
        body.insert("aliases".into(), Value::Object(aliases));
    }
    let mut uri = format!(
        "/_transport_create_index?timeout={}&master_timeout={}",
        time_value_string(&r.ack_timeout),
        time_value_string(&r.header.master_node_timeout)
    );
    match r.wait_for_active_shards {
        -2 => {}
        -1 => uri.push_str("&wait_for_active_shards=all"),
        n => uri.push_str(&format!("&wait_for_active_shards={n}")),
    }
    let body = (!body.is_empty()).then(|| Value::Object(body).to_string());
    let mut req = RestRequest::internal("PUT", &uri, &[("index", r.index.as_str())], body, "transport");
    // a user's request, forwarded: no system index access
    req.origin = None;
    let response = crate::admin::create_index(node, &req)?;
    let fields = response_fields(&response.body)?;
    let index = fields.get("index").and_then(Value::as_str).unwrap_or(&r.index).to_string();
    let mut out = StreamOut::new();
    es_transport::create_index::write_response(&mut out, flag(&fields, "acknowledged"), flag(&fields, "shards_acknowledged"), &index);
    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn time_values_print_with_their_unit() {
        assert_eq!(time_value_string(&TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }), "30s");
        assert_eq!(time_value_string(&TimeValue { duration: -1, nanos_per_unit: 1_000_000 }), "-1ms");
        assert_eq!(time_value_string(&TimeValue { duration: 2, nanos_per_unit: 86_400_000_000_000 }), "2d");
    }
}
