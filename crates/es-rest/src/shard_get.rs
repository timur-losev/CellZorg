// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/single/shard/TransportSingleShardAction.java (the
//     shard handler runs the shard operation, no block check)
//   action/get/TransportGetAction.java (shardOperation, asyncGet)
//   action/get/TransportShardMultiGetAction.java (shardOperation,
//     getAndAddToResponse: an item's failure names the shard request's
//     index)
//   index/get/ShardGetService.java (the result of a missing document)
//   indices/IndicesService.java (indexServiceSafe)
//
// The shard-level gets a node that joined this one sends for the shards
// this node holds: each runs as the shard part of this node's own get,
// answered in the wire form of GetResult.

use std::sync::Arc;

use es_codec::stream::{Generic, StreamOut};
use es_codec::translog_ops::UNASSIGNED_SEQ_NO;
use es_index::errors::EsException;
use es_index::indices::IndexService;
use es_transport::exception::{from_es_exception, WireException};
use es_transport::get::{
    write_multi_get_shard_response, GetRequest, GetResult, MultiGetShardItem, MultiGetShardRequest, ShardId, WireVersionType,
};
use es_transport::search::{DocumentField, FetchSource};
use es_transport::server::RequestHandler;

use crate::action::{Node, Resolved};
use crate::documents::{shard_get_fetch, ShardGot, VersionType, UNASSIGNED_PRIMARY_TERM};
use crate::fetch_fields::Fetched;
use crate::remote_search::json_generic;
use crate::source_filter::FetchSourceContext;
use crate::update::Value;

/// TransportGetAction's shard handler: asyncGet, then shardOperation
pub fn get_shard_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = GetRequest::read(body, version).map_err(|e| WireException::illegal_state(e.to_string()))?;
        get_shard(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn get_shard(node: &Node, r: &GetRequest) -> Result<Vec<u8>, EsException> {
    let shard = shard_of(&r.header.shard_id)?;
    let svc = index_service_safe(node, shard)?;
    // the split shard count summary checks the routing of an index being
    // resharded in place, which no index of this node is
    let got = shard_get_fetch(
        &svc,
        &r.id,
        r.routing.as_deref(),
        r.realtime,
        r.refresh,
        r.version,
        version_type(r.version_type),
        r.stored_fields.as_deref(),
        fetch_source(r.fetch_source.as_ref()).as_ref(),
        r.force_synthetic_source,
    )?;
    let mut out = StreamOut::new();
    get_result(&shard.index, &r.id, got)?.write(&mut out);
    Ok(out.into_bytes())
}

/// TransportShardMultiGetAction's shard handler: each item's get, a
/// failure of the shard not being available failing the whole request
pub fn multi_get_shard_handler(node: Arc<Node>) -> RequestHandler {
    Arc::new(move |body: &[u8], version| {
        let request = MultiGetShardRequest::read(body, version).map_err(|e| WireException::illegal_state(e.to_string()))?;
        multi_get_shard(&node, &request).map_err(|e| from_es_exception(&e))
    })
}

fn multi_get_shard(node: &Node, r: &MultiGetShardRequest) -> Result<Vec<u8>, EsException> {
    let shard = shard_of(&r.header.shard_id)?;
    let svc = index_service_safe(node, shard)?;
    let _field_usage = crate::field_usage::gets();
    let index = r.header.index.clone().unwrap_or_else(|| shard.index.clone());
    let mut items = Vec::new();
    for (location, item) in &r.items {
        let got = shard_get_fetch(
            &svc,
            &item.id,
            item.routing.as_deref(),
            r.realtime,
            r.refresh,
            item.version,
            version_type(item.version_type),
            item.stored_fields.as_deref(),
            fetch_source(item.fetch_source.as_ref()).as_ref(),
            r.force_synthetic_source,
        )
        .and_then(|got| get_result(&shard.index, &item.id, got));
        items.push(match got {
            Ok(result) => MultiGetShardItem::Found(*location, result),
            Err(e) if e.error_type == "no_shard_available_action_exception" || e.error_type == "shard_not_found_exception" => {
                return Err(e)
            }
            Err(e) => MultiGetShardItem::Failed {
                location: *location,
                index: index.clone(),
                id: item.id.clone(),
                error: from_es_exception(&e),
            },
        });
    }
    let mut out = StreamOut::new();
    write_multi_get_shard_response(&items, &mut out);
    Ok(out.into_bytes())
}

/// The shard the coordinating node resolved (always set on a shard
/// request)
pub(crate) fn shard_of(shard: &Option<ShardId>) -> Result<&ShardId, EsException> {
    shard.as_ref().ok_or_else(|| EsException::java("illegal_state_exception", "a shard request without its shard"))
}

/// IndicesService.indexServiceSafe: the index of this node with that
/// name and UUID
pub(crate) fn index_service_safe(node: &Node, shard: &ShardId) -> Result<Arc<IndexService>, EsException> {
    let not_found = || {
        EsException::new("index_not_found_exception", format!("no such index [{}]", shard.index), 404)
            .with_resource("index_or_alias", &shard.index)
            .with_index(&shard.index, &shard.index_uuid)
    };
    match node.resolve(&shard.index) {
        Some(Resolved::Managed(svc)) if svc.uuid() == shard.index_uuid => Ok(svc),
        _ => Err(not_found()),
    }
}

pub(crate) fn version_type(v: WireVersionType) -> VersionType {
    match v {
        WireVersionType::Internal => VersionType::Internal,
        WireVersionType::External => VersionType::External,
        WireVersionType::ExternalGte => VersionType::ExternalGte,
    }
}

/// FetchSourceContext off the wire; excludeInferenceFields leaves out the
/// inference fields of semantic_text fields, which no mapping of this
/// node has, so it changes nothing here
pub(crate) fn fetch_source(f: Option<&FetchSource>) -> Option<FetchSourceContext> {
    f.map(|f| FetchSourceContext {
        fetch: f.fetch_source,
        includes: f.includes.clone(),
        excludes: f.excludes.clone(),
        exclude_vectors: f.exclude_vectors,
    })
}

/// The GetResult a shard's get answers: a missing document's
/// (ShardGetService: no sequence number, no version), or the found one's
/// source and fields
fn get_result(index: &str, id: &str, (found, source, fields): ShardGot) -> Result<GetResult, EsException> {
    let Some(g) = found else {
        return Ok(GetResult {
            index: index.to_string(),
            id: id.to_string(),
            seq_no: UNASSIGNED_SEQ_NO,
            primary_term: UNASSIGNED_PRIMARY_TERM,
            version: -1,
            exists: false,
            source: None,
            document_fields: Vec::new(),
            meta_fields: Vec::new(),
        });
    };
    let fields = fields.unwrap_or_default();
    Ok(GetResult {
        index: index.to_string(),
        id: id.to_string(),
        seq_no: g.seq_no,
        primary_term: g.primary_term,
        version: g.version,
        exists: true,
        source,
        document_fields: wire_fields(&fields.doc)?,
        meta_fields: wire_fields(&fields.meta)?,
    })
}

fn wire_fields(fields: &[crate::fetch_fields::DocumentField]) -> Result<Vec<DocumentField>, EsException> {
    fields
        .iter()
        .map(|f| {
            Ok(DocumentField {
                name: f.name.clone(),
                values: f.values.iter().map(fetched_generic).collect::<Result<_, _>>()?,
                ignored_values: f.ignored.iter().map(java_generic).collect::<Result<_, _>>()?,
            })
        })
        .collect()
}

/// A stored field's value as the generic value DocumentField writes
fn fetched_generic(v: &Fetched) -> Result<Generic, EsException> {
    Ok(match v {
        Fetched::Str(s) => Generic::String(s.clone()),
        Fetched::Long(l) => Generic::Long(*l),
        Fetched::Float(f) => Generic::Float(*f),
        Fetched::Double(d) => Generic::Double(*d),
        Fetched::Bool(b) => Generic::Bool(*b),
        Fetched::Source(v) => java_generic(v)?,
        Fetched::Nested(_) | Fetched::Lookup(_) => {
            return Err(EsException::not_supported("nested and lookup fields of a get over the transport protocol are not supported yet"))
        }
    })
}

/// A value of a parsed source (a Java map's value) as the generic value
/// StreamOutput.writeGenericValue writes: a HashMap in its iteration
/// order, a LinkedHashMap in its insertion order
fn java_generic(v: &Value) -> Result<Generic, EsException> {
    Ok(match v {
        Value::Null => Generic::Null,
        Value::Bool(b) => Generic::Bool(*b),
        Value::Integer(text) => match text.parse::<i64>() {
            Ok(i) => match i32::try_from(i) {
                Ok(i) => Generic::Int(i),
                Err(_) => Generic::Long(i),
            },
            Err(_) => return Err(EsException::not_supported("a number beyond the long range over the transport protocol is not supported yet")),
        },
        Value::Double(d) => Generic::Double(*d),
        Value::Str(s) => Generic::String(s.clone()),
        Value::List(l) => Generic::List(l.iter().map(java_generic).collect::<Result<_, _>>()?),
        Value::Map(m) => Generic::Map {
            linked: !m.hashed,
            entries: m
                .iteration_order()
                .into_iter()
                .map(|i| Ok((Generic::String(m.entries[i].0.clone()), java_generic(&m.entries[i].1)?)))
                .collect::<Result<_, EsException>>()?,
        },
        Value::Raw(json) => match serde_json::from_str::<serde_json::Value>(json) {
            Ok(v) => json_generic(&v),
            Err(e) => return Err(EsException::java("illegal_state_exception", format!("a raw value that is not JSON: {e}"))),
        },
    })
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn stored_values_become_generic_values() {
        assert_eq!(fetched_generic(&Fetched::Long(5)).unwrap(), Generic::Long(5));
        assert_eq!(fetched_generic(&Fetched::Str("a".into())).unwrap(), Generic::String("a".into()));
        assert!(fetched_generic(&Fetched::Nested(Vec::new())).is_err());
    }

    #[test]
    fn a_missing_document_has_no_version() {
        let r = get_result("i", "1", (None, None, None)).unwrap();
        assert_eq!((r.exists, r.seq_no, r.primary_term, r.version), (false, -2, 0, -1));
    }
}
