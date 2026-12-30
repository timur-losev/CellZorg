// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/Metadata.java (toXContentChunked,
//     toXContentChunkedWithSingleProjectFormat, the customs' contexts)
//   cluster/metadata/ProjectMetadata.java (toXContentChunked)
//   cluster/metadata/Template.java (toXContent, reduceMapping)
//   cluster/metadata/AliasMetadata.java (Builder.toXContent)
//   cluster/metadata/DataStreamMetadata.java, ComponentTemplateMetadata.java,
//     ComposableIndexTemplateMetadata.java, IndexGraveyard.java,
//     RepositoriesMetadata.java, DesiredNodesMetadata.java (context())
//   snapshots/SnapshotsService.java (metadataForSnapshot)
//   snapshots/SnapshotsServiceUtils.java (projectForSnapshot, filterDataStreamAliases)
//   cluster/metadata/DataStream.java (snapshot, isAnyIndexMissing, toXContent)
//   cluster/metadata/DataStreamAlias.java (intersect, toXContent)
//   ingest/IngestMetadata.java (context, toXContentChunked)
//   persistent/PersistentTasksCustomMetadata.java (combine; the tasks
//     outside the API context)
//
// The global metadata a snapshot stores (meta-<snapshot uuid>.dat): the
// cluster's metadata in the SNAPSHOT context, rendered without the binary
// flag, so template mappings and alias filters are objects. Without the
// global state it is a fresh Metadata holding only the snapshot's project
// (its indices, which the SNAPSHOT context leaves out, and its data
// streams).
//
// The node keeps the metadata in its persisted form (the GATEWAY context,
// binary); this module rewrites that form. Customs whose context this port
// does not know are refused rather than guessed into or out of the blob.

use es_codec::cluster_state::{uncompress, DEFLATE_HEADER};
use es_codec::smile::{self, SmileValue};
use es_codec::smile_gen::SmileGenerator;
use serde_json::Value;

use crate::errors::EsException;

/// Project customs in Metadata.API_AND_GATEWAY: not in a snapshot.
const PROJECT_CUSTOMS_NOT_SNAPSHOTTED: [&str; 2] = ["index-graveyard", "repositories"];
/// Project customs in Metadata.ALL_CONTEXTS whose rendering does not
/// depend on the binary flag beyond templates and filters.
const TEMPLATE_CUSTOMS: [&str; 2] = ["component_template", "index_template"];
/// Project customs in Metadata.ALL_CONTEXTS rendered the same in every
/// context: IngestMetadata.
const VERBATIM_CUSTOMS: [&str; 1] = [crate::ingest::INGEST_CUSTOM];
/// DataStreamMetadata.TYPE
pub const DATA_STREAM_CUSTOM: &str = "data_stream";
/// Cluster customs in Metadata.API_AND_GATEWAY.
const CLUSTER_CUSTOMS_NOT_SNAPSHOTTED: [&str; 1] = ["desired_nodes"];
/// Metadata's own fields, before the projects.
const METADATA_FIELDS: [&str; 5] = ["version", "cluster_uuid", "cluster_uuid_committed", "cluster_coordination", "settings"];

fn unsupported_custom(name: &str) -> EsException {
    EsException::not_supported(format!("writing the cluster state custom [{name}] into a snapshot is not supported yet"))
}

/// A compressed or plain JSON object (CompressedXContent) as a tree.
fn json_tree(bytes: &[u8]) -> Result<Value, EsException> {
    let raw = if bytes.starts_with(DEFLATE_HEADER) {
        uncompress(bytes).map_err(|e| EsException::internal(format!("cannot read a compressed mapping: {e}")))?
    } else {
        bytes.to_vec()
    };
    serde_json::from_slice(&raw).map_err(|e| EsException::internal(format!("cannot read a stored mapping: {e}")))
}

fn smile_of(v: &Value) -> SmileValue {
    let mut g = SmileGenerator::new();
    g.json(v);
    smile::decode_tree(&g.finish()).expect("generated smile decodes")
}

/// Template.reduceMapping: a lone `_doc` type is unwrapped.
fn reduce_mapping(v: Value) -> Value {
    match v {
        Value::Object(mut m) if m.len() == 1 && m.contains_key("_doc") => m.remove("_doc").expect("checked"),
        other => other,
    }
}

/// Binary (GATEWAY) renderings rewritten as SNAPSHOT ones: an alias's
/// `filter` (AliasMetadata.Builder.toXContent, copyTo) and a template's
/// `mappings` (Template.toXContent: reduced, left out when empty).
fn unbinary(v: &SmileValue, in_template: bool) -> Result<SmileValue, EsException> {
    Ok(match v {
        SmileValue::Object(fields) => {
            let mut out = Vec::with_capacity(fields.len());
            for (k, x) in fields {
                match (k.as_str(), x) {
                    ("filter", SmileValue::Binary(b)) => out.push((k.clone(), smile_of(&json_tree(b)?))),
                    ("mappings", SmileValue::Binary(b)) if in_template => {
                        let mapping = json_tree(b)?;
                        if mapping.as_object().is_some_and(|m| !m.is_empty()) {
                            out.push((k.clone(), smile_of(&reduce_mapping(mapping))));
                        }
                    }
                    (_, SmileValue::Binary(_)) => {
                        return Err(EsException::not_supported(format!(
                            "writing the binary cluster state field [{k}] into a snapshot is not supported yet"
                        )))
                    }
                    _ => out.push((k.clone(), unbinary(x, in_template || k == "template")?)),
                }
            }
            SmileValue::Object(out)
        }
        SmileValue::Array(items) => SmileValue::Array(items.iter().map(|x| unbinary(x, in_template)).collect::<Result<_, _>>()?),
        other => other.clone(),
    })
}

/// DataStreamMetadata of a snapshot holding no data streams (a clone's).
pub fn empty_data_streams() -> SmileValue {
    SmileValue::Object(vec![
        (DATA_STREAM_CUSTOM.into(), SmileValue::Object(Vec::new())),
        ("data_stream_aliases".into(), SmileValue::Object(Vec::new())),
    ])
}

/// projectForSnapshot's data streams: each data stream the snapshot was
/// asked for (in the request's order) that is still in `custom` (the
/// stored DataStreamMetadata), reconciled with the snapshot's indices
/// (DataStream.snapshot: left out when none of its backing indices is in
/// the snapshot), and the data stream aliases pointing to one of them,
/// intersected (filterDataStreamAliases), as the SNAPSHOT context renders
/// DataStreamMetadata. Returns that custom and the names it holds, in the
/// request's order (SnapshotInfo.dataStreams). Its map is written in name
/// order (Elasticsearch's HashMap order depends on per-JVM hashing).
pub fn data_streams_for_snapshot(
    custom: Option<&SmileValue>,
    requested: &[String],
    indices_in_snapshot: &[String],
) -> Result<(SmileValue, Vec<String>), EsException> {
    let entries = |key: &str| match custom.and_then(|c| c.get(key)) {
        Some(SmileValue::Object(fields)) => fields.clone(),
        _ => Vec::new(),
    };
    let stored = entries(DATA_STREAM_CUSTOM);
    let mut names = Vec::new();
    let mut streams: Vec<(String, SmileValue)> = Vec::new();
    for name in requested {
        // a data stream deleted while a partial snapshot ran is left out
        let Some((_, ds)) = stored.iter().find(|(k, _)| k == name) else { continue };
        if let Some(reconciled) = reconciled_data_stream(ds, indices_in_snapshot) {
            names.push(name.clone());
            streams.push((name.clone(), snapshot_data_stream(&reconciled)?));
        }
    }
    streams.sort_by(|a, b| a.0.cmp(&b.0));
    let mut aliases = Vec::new();
    for (alias, a) in entries("data_stream_aliases") {
        let members: Vec<&str> = match a.get("data_streams") {
            Some(SmileValue::Array(items)) => items.iter().filter_map(SmileValue::as_str).collect(),
            _ => Vec::new(),
        };
        if !members.iter().any(|m| names.iter().any(|n| n == m)) {
            continue;
        }
        aliases.push((alias.clone(), snapshot_alias(&a, &names)?));
    }
    let custom = SmileValue::Object(vec![
        (DATA_STREAM_CUSTOM.into(), SmileValue::Object(streams)),
        ("data_stream_aliases".into(), SmileValue::Object(aliases)),
    ]);
    Ok((custom, names))
}

/// The names of a stored data stream's backing or failure indices.
fn stored_index_names(ds: &SmileValue, key: &str) -> Vec<String> {
    match ds.get(key) {
        Some(SmileValue::Array(items)) => {
            items.iter().filter_map(|i| i.get("index_name").and_then(SmileValue::as_str)).map(str::to_string).collect()
        }
        _ => Vec::new(),
    }
}

/// DataStream.snapshot: the data stream without the backing and failure
/// indices the snapshot does not hold, None when it holds none of its
/// backing indices.
fn reconciled_data_stream(ds: &SmileValue, indices_in_snapshot: &[String]) -> Option<SmileValue> {
    let held = |name: &str| indices_in_snapshot.iter().any(|i| i == name);
    if stored_index_names(ds, "indices").iter().all(|n| !held(n)) {
        return None;
    }
    let SmileValue::Object(fields) = ds else { return Some(ds.clone()) };
    let fields = fields
        .iter()
        .map(|(k, v)| match (k.as_str(), v) {
            ("indices" | "failure_indices", SmileValue::Array(items)) => {
                let kept = items
                    .iter()
                    .filter(|i| i.get("index_name").and_then(SmileValue::as_str).is_some_and(held))
                    .cloned()
                    .collect();
                (k.clone(), SmileValue::Array(kept))
            }
            _ => (k.clone(), v.clone()),
        })
        .collect();
    Some(SmileValue::Object(fields))
}

/// DataStream.toXContent outside the binary GATEWAY context: its mappings
/// as an object, left out when empty.
fn snapshot_data_stream(ds: &SmileValue) -> Result<SmileValue, EsException> {
    let SmileValue::Object(fields) = ds else { return Ok(ds.clone()) };
    let mut out = Vec::with_capacity(fields.len());
    for (k, v) in fields {
        match (k.as_str(), v) {
            ("mappings", SmileValue::Binary(b)) => {
                let mapping = json_tree(b)?;
                if mapping.as_object().is_some_and(|m| !m.is_empty()) {
                    out.push((k.clone(), smile_of(&mapping)));
                }
            }
            (_, SmileValue::Binary(_)) => {
                return Err(EsException::not_supported(format!(
                    "writing the binary data stream field [{k}] into a snapshot is not supported yet"
                )))
            }
            _ => out.push((k.clone(), v.clone())),
        }
    }
    Ok(SmileValue::Object(out))
}

/// DataStreamAlias.intersect with the snapshot's data streams, rendered
/// outside the binary context: its data streams among them (their order
/// kept), its write data stream when it is one of them, every filter as an
/// object.
fn snapshot_alias(alias: &SmileValue, names: &[String]) -> Result<SmileValue, EsException> {
    let kept = |v: &SmileValue| v.as_str().is_some_and(|d| names.iter().any(|n| n == d));
    let mut out = Vec::new();
    let members = match alias.get("data_streams") {
        Some(SmileValue::Array(items)) => items.iter().filter(|v| kept(v)).cloned().collect(),
        _ => Vec::new(),
    };
    out.push(("data_streams".to_string(), SmileValue::Array(members)));
    if let Some(w) = alias.get("write_data_stream").filter(|w| kept(w)) {
        out.push(("write_data_stream".to_string(), w.clone()));
    }
    let mut filters = Vec::new();
    if let Some(SmileValue::Object(entries)) = alias.get("filters") {
        for (ds, f) in entries {
            let filter = match f {
                SmileValue::Binary(b) => smile_of(&json_tree(b)?),
                other => other.clone(),
            };
            filters.push((ds.clone(), filter));
        }
    }
    out.push(("filters".to_string(), SmileValue::Object(filters)));
    Ok(SmileValue::Object(out))
}

/// ProjectMetadata.toXContentChunked (SNAPSHOT context) of the snapshot's
/// project (projectForSnapshot): its legacy templates and its customs,
/// `data_streams` (data_streams_for_snapshot) in place of the stored data
/// streams.
fn project_fields(project: &[(String, SmileValue)], data_streams: &SmileValue) -> Result<Vec<(String, SmileValue)>, EsException> {
    let mut out = Vec::new();
    let templates = project.iter().find(|(k, _)| k == "templates").map(|(_, v)| v.clone()).unwrap_or(SmileValue::Object(Vec::new()));
    out.push(("templates".to_string(), unbinary(&templates, false)?));
    let mut data_streams_written = false;
    for (k, v) in project {
        match k.as_str() {
            "templates" => {}
            name if PROJECT_CUSTOMS_NOT_SNAPSHOTTED.contains(&name) => {}
            name if TEMPLATE_CUSTOMS.contains(&name) => out.push((k.clone(), unbinary(v, false)?)),
            name if VERBATIM_CUSTOMS.contains(&name) => out.push((k.clone(), v.clone())),
            DATA_STREAM_CUSTOM => {
                out.push((k.clone(), data_streams.clone()));
                data_streams_written = true;
            }
            other => return Err(unsupported_custom(other)),
        }
    }
    if !data_streams_written {
        // ProjectMetadata.Builder.dataStreams always puts the custom
        out.push((DATA_STREAM_CUSTOM.to_string(), data_streams.clone()));
    }
    Ok(out)
}

/// Metadata.toXContentChunked in the SNAPSHOT context, single-project
/// format, of metadataForSnapshot: with the global state, the cluster's
/// metadata; without it, Metadata.builder() (version 0, no cluster UUID, an
/// empty coordination state) holding the snapshot's project. `global` is
/// the stored `meta-data` object, `project` the default project's stored
/// fields, `data_streams` the snapshot's DataStreamMetadata
/// (data_streams_for_snapshot). Returns the blob's SMILE body.
pub fn snapshot_global_metadata(
    global: Option<&SmileValue>,
    project: &[(String, SmileValue)],
    include_global_state: bool,
    data_streams: &SmileValue,
) -> Result<Vec<u8>, EsException> {
    let mut fields: Vec<(String, SmileValue)> = Vec::new();
    if include_global_state {
        let Some(SmileValue::Object(stored)) = global else {
            return Err(EsException::internal("the cluster state holds no global metadata"));
        };
        for name in METADATA_FIELDS {
            if let Some((_, v)) = stored.iter().find(|(k, _)| k == name) {
                // persistent settings only when there are some, as stored
                fields.push((name.to_string(), v.clone()));
            }
        }
        fields.extend(project_fields(project, data_streams)?);
        let mut reserved = SmileValue::Object(Vec::new());
        let mut persistent_tasks = None;
        for (k, v) in stored {
            match k.as_str() {
                name if METADATA_FIELDS.contains(&name) => {}
                "projects" => {}
                "reserved_state" => reserved = v.clone(),
                name if CLUSTER_CUSTOMS_NOT_SNAPSHOTTED.contains(&name) => {}
                // the stored form is the SNAPSHOT context's (no allocation
                // ids or assignments)
                crate::persistent_tasks::TYPE => persistent_tasks = Some(v.clone()),
                other => return Err(unsupported_custom(other)),
            }
        }
        // the cluster's persistent tasks, combined with the project's (it
        // has none here) under PersistentTasksCustomMetadata.TYPE, after
        // the other customs
        if let Some(tasks) = persistent_tasks {
            fields.push(("persistent_tasks".to_string(), tasks));
        }
        // "make order deterministic": reserved state sorted by namespace
        if let SmileValue::Object(entries) = &mut reserved {
            entries.sort_by(|a, b| a.0.cmp(&b.0));
        }
        fields.push(("reserved_state".to_string(), reserved));
    } else {
        fields.push(("version".into(), SmileValue::Long(0)));
        fields.push(("cluster_uuid".into(), SmileValue::String("_na_".into())));
        fields.push(("cluster_uuid_committed".into(), SmileValue::Bool(false)));
        fields.push((
            "cluster_coordination".into(),
            SmileValue::Object(vec![
                ("term".into(), SmileValue::Long(0)),
                ("last_committed_config".into(), SmileValue::Array(Vec::new())),
                ("last_accepted_config".into(), SmileValue::Array(Vec::new())),
                ("voting_config_exclusions".into(), SmileValue::Array(Vec::new())),
            ]),
        ));
        // ProjectMetadata.builder(id) with the indices only: no templates,
        // no customs but the data streams
        fields.push(("templates".into(), SmileValue::Object(Vec::new())));
        fields.push((DATA_STREAM_CUSTOM.into(), data_streams.clone()));
        fields.push(("reserved_state".into(), SmileValue::Object(Vec::new())));
    }
    let mut g = SmileGenerator::new();
    g.start_object().field_name("meta-data");
    g.tree(&SmileValue::Object(fields));
    g.end_object();
    Ok(g.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> Value {
        smile::decode(bytes).unwrap()
    }

    #[test]
    fn without_global_state_is_a_fresh_metadata() {
        let v = decode(&snapshot_global_metadata(None, &[], false, &empty_data_streams()).unwrap());
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"meta-data":{"version":0,"cluster_uuid":"_na_","cluster_uuid_committed":false,"cluster_coordination":{"term":0,"last_committed_config":[],"last_accepted_config":[],"voting_config_exclusions":[]},"templates":{},"data_stream":{"data_stream":{},"data_stream_aliases":{}},"reserved_state":{}}}"#
        );
    }

    #[test]
    fn global_state_drops_gateway_customs_and_unbinaries_templates() {
        let mapping = es_codec::index_metadata::compress(br#"{"_doc":{"properties":{"f":{"type":"long"}}}}"#);
        let global = SmileValue::Object(vec![
            ("version".into(), SmileValue::Long(7)),
            ("cluster_uuid".into(), SmileValue::String("c".into())),
            ("cluster_uuid_committed".into(), SmileValue::Bool(true)),
            ("cluster_coordination".into(), SmileValue::Object(vec![("term".into(), SmileValue::Long(1))])),
            ("projects".into(), SmileValue::Array(Vec::new())),
            ("desired_nodes".into(), SmileValue::Object(Vec::new())),
            ("reserved_state".into(), SmileValue::Object(Vec::new())),
        ]);
        let template = SmileValue::Object(vec![(
            "component_template".into(),
            SmileValue::Object(vec![(
                "t".into(),
                SmileValue::Object(vec![("template".into(), SmileValue::Object(vec![("mappings".into(), SmileValue::Binary(mapping))]))]),
            )]),
        )]);
        let project = vec![
            ("templates".to_string(), SmileValue::Object(Vec::new())),
            ("index-graveyard".to_string(), SmileValue::Object(Vec::new())),
            ("component_template".to_string(), template),
        ];
        let v = decode(&snapshot_global_metadata(Some(&global), &project, true, &empty_data_streams()).unwrap());
        assert_eq!(
            serde_json::to_string(&v).unwrap(),
            r#"{"meta-data":{"version":7,"cluster_uuid":"c","cluster_uuid_committed":true,"cluster_coordination":{"term":1},"templates":{},"component_template":{"component_template":{"t":{"template":{"mappings":{"properties":{"f":{"type":"long"}}}}}}},"data_stream":{"data_stream":{},"data_stream_aliases":{}},"reserved_state":{}}}"#
        );
        let unknown = vec![("persistent_tasks".to_string(), SmileValue::Object(Vec::new()))];
        assert!(snapshot_global_metadata(Some(&global), &unknown, true, &empty_data_streams()).is_err());
    }

    #[test]
    fn data_streams_are_reconciled_with_the_snapshot_indices() {
        let index = |n: &str| {
            SmileValue::Object(vec![
                ("index_name".into(), SmileValue::String(n.into())),
                ("index_uuid".into(), SmileValue::String(format!("{n}-uuid"))),
            ])
        };
        let ds = |name: &str, indices: &[&str]| {
            SmileValue::Object(vec![
                ("name".into(), SmileValue::String(name.into())),
                ("indices".into(), SmileValue::Array(indices.iter().map(|i| index(i)).collect())),
                ("failure_indices".into(), SmileValue::Array(Vec::new())),
                ("mappings".into(), SmileValue::Binary(es_codec::index_metadata::compress(b"{}"))),
            ])
        };
        let custom = SmileValue::Object(vec![
            (
                DATA_STREAM_CUSTOM.into(),
                SmileValue::Object(vec![("b".into(), ds("b", &[".ds-b-1", ".ds-b-2"])), ("a".into(), ds("a", &[".ds-a-1"]))]),
            ),
            (
                "data_stream_aliases".into(),
                SmileValue::Object(vec![(
                    "al".into(),
                    SmileValue::Object(vec![
                        ("data_streams".into(), SmileValue::Array(vec![SmileValue::String("a".into()), SmileValue::String("b".into())])),
                        ("write_data_stream".into(), SmileValue::String("a".into())),
                        (
                            "filters".into(),
                            SmileValue::Object(vec![(
                                "b".into(),
                                SmileValue::Binary(es_codec::index_metadata::compress(br#"{"term":{"f":"v"}}"#)),
                            )]),
                        ),
                    ]),
                )]),
            ),
        ]);
        let held: Vec<String> = [".ds-b-2", "other"].iter().map(|s| s.to_string()).collect();
        let requested: Vec<String> = ["b", "a", "gone"].iter().map(|s| s.to_string()).collect();
        let (custom, names) = data_streams_for_snapshot(Some(&custom), &requested, &held).unwrap();
        // a holds none of its backing indices in the snapshot: left out
        assert_eq!(names, ["b"]);
        assert_eq!(
            serde_json::to_string(&custom.to_json()).unwrap(),
            r#"{"data_stream":{"b":{"name":"b","indices":[{"index_name":".ds-b-2","index_uuid":".ds-b-2-uuid"}],"failure_indices":[]}},"data_stream_aliases":{"al":{"data_streams":["b"],"filters":{"b":{"term":{"f":"v"}}}}}}"#
        );
    }
}
