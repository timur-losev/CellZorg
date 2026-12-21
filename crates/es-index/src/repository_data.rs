// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   repositories/RepositoryData.java (snapshotsFromXContent, parseSnapshots,
//     parseIndices, parseLegacySnapshotUUID, parseIndexVersion,
//     snapshotsToXContent, SnapshotDetails)
//   repositories/ShardGeneration.java (fromXContent)
//   snapshots/SnapshotState.java (the state bytes)
//
// The root of a blob store repository: the JSON document of its index-N
// blob, listing the repository's snapshots (with the details kept beside
// each), the indices they hold with each index's shard generations, and
// the index metadata blobs' identifiers.
//
// JVM artifact: the string deduplicator the parser keeps for the index
// metadata lookups only saves heap.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::errors::EsException;

/// RepositoryData.MISSING_UUID
pub const MISSING_UUID: &str = "_na_";

/// SnapshotId
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotId {
    pub name: String,
    pub uuid: String,
}

/// SnapshotId.toString
impl std::fmt::Display for SnapshotId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.name, self.uuid)
    }
}

/// RepositoryData.SnapshotDetails (state as SnapshotState's byte, version
/// as an IndexVersion id)
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SnapshotDetails {
    pub state: Option<u8>,
    pub version: Option<i64>,
    pub start_time_millis: i64,
    pub end_time_millis: i64,
    pub slm_policy: Option<String>,
}

/// An index of the repository (IndexId) with its snapshots and its
/// shards' generations (None: a legacy generation not tracked here).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryIndex {
    pub name: String,
    pub id: String,
    /// the uuids of the snapshots holding it
    pub snapshots: Vec<String>,
    pub shard_generations: Vec<Option<String>>,
}

/// RepositoryData
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryData {
    pub uuid: String,
    pub cluster_uuid: String,
    pub gen_id: i64,
    /// in document order
    pub snapshots: Vec<SnapshotId>,
    pub details: HashMap<String, SnapshotDetails>,
    pub indices: Vec<RepositoryIndex>,
    /// snapshot uuid -> index id -> index metadata identifier key
    pub index_metadata_lookup: HashMap<String, Vec<(String, String)>>,
    /// identifier key -> blob uuid
    pub index_metadata_identifiers: Vec<(String, String)>,
}

/// SnapshotsService's repository format versions as min_version strings.
const KNOWN_MIN_VERSIONS: [&str; 3] = ["7.12.0", "7.9.0", "7.6.0"];

/// RepositoryData's placeholder version string for numeric index versions
const NUMERIC_INDEX_VERSION_MARKER_STRING: &str = "8.11.0";
/// IndexVersion.fromId(8_11_00_99)
const NUMERIC_INDEX_VERSION_MARKER: i64 = 8_11_00_99;
/// IndexVersions.FIRST_DETACHED_INDEX_VERSION
const FIRST_DETACHED_INDEX_VERSION: i64 = 8_500_000;

impl RepositoryData {
    /// RepositoryData.EMPTY
    pub fn empty() -> RepositoryData {
        RepositoryData {
            uuid: MISSING_UUID.into(),
            cluster_uuid: MISSING_UUID.into(),
            gen_id: -1,
            snapshots: Vec::new(),
            details: HashMap::new(),
            indices: Vec::new(),
            index_metadata_lookup: HashMap::new(),
            index_metadata_identifiers: Vec::new(),
        }
    }

    /// The snapshot of that name.
    pub fn snapshot_named(&self, name: &str) -> Option<&SnapshotId> {
        self.snapshots.iter().find(|s| s.name == name)
    }

    /// RepositoryData.snapshotsToXContent in the current format (uuids,
    /// index metadata generations and shard generations): the index-N
    /// document.
    pub fn to_json(&self) -> Vec<u8> {
        let mut root = Map::new();
        // SnapshotsService.UUIDS_IN_REPO_DATA_VERSION, as a version string
        root.insert("min_version".into(), Value::from(KNOWN_MIN_VERSIONS[0]));
        if self.uuid != MISSING_UUID {
            root.insert("uuid".into(), Value::from(self.uuid.as_str()));
        }
        if self.cluster_uuid != MISSING_UUID {
            root.insert("cluster_id".into(), Value::from(self.cluster_uuid.as_str()));
        }
        let mut snapshots = Vec::with_capacity(self.snapshots.len());
        for id in &self.snapshots {
            let mut o = Map::new();
            o.insert("name".into(), Value::from(id.name.as_str()));
            o.insert("uuid".into(), Value::from(id.uuid.as_str()));
            let empty = SnapshotDetails { start_time_millis: -1, end_time_millis: -1, ..Default::default() };
            let d = self.details.get(&id.uuid).unwrap_or(&empty);
            if let Some(state) = d.state {
                o.insert("state".into(), Value::from(state));
            }
            let lookup: Map<String, Value> = self
                .index_metadata_lookup
                .get(&id.uuid)
                .into_iter()
                .flatten()
                .map(|(index_id, key)| (index_id.clone(), Value::from(key.as_str())))
                .collect();
            o.insert("index_metadata_lookup".into(), Value::Object(lookup));
            if let Some(version) = d.version {
                if version == NUMERIC_INDEX_VERSION_MARKER {
                    o.insert("version".into(), Value::from(NUMERIC_INDEX_VERSION_MARKER_STRING));
                } else if version >= FIRST_DETACHED_INDEX_VERSION {
                    o.insert("version".into(), Value::from(NUMERIC_INDEX_VERSION_MARKER_STRING));
                    o.insert("index_version".into(), Value::from(version));
                } else {
                    // Version.fromId(id).toString()
                    let v = format!("{}.{}.{}", version / 1_000_000, version / 10_000 % 100, version / 100 % 100);
                    o.insert("version".into(), Value::from(v));
                }
            }
            if d.start_time_millis != -1 {
                o.insert("start_time_millis".into(), Value::from(d.start_time_millis));
            }
            if d.end_time_millis != -1 {
                o.insert("end_time_millis".into(), Value::from(d.end_time_millis));
            }
            if let Some(p) = &d.slm_policy {
                o.insert("slm_policy".into(), Value::from(p.as_str()));
            }
            snapshots.push(Value::Object(o));
        }
        root.insert("snapshots".into(), Value::Array(snapshots));
        let mut indices = Map::new();
        for index in &self.indices {
            let mut o = Map::new();
            o.insert("id".into(), Value::from(index.id.as_str()));
            o.insert("snapshots".into(), Value::Array(index.snapshots.iter().map(|u| Value::from(u.as_str())).collect()));
            let gens = index.shard_generations.iter().map(|g| g.as_deref().map_or(Value::Null, Value::from)).collect();
            o.insert("shard_generations".into(), Value::Array(gens));
            indices.insert(index.name.clone(), Value::Object(o));
        }
        root.insert("indices".into(), Value::Object(indices));
        let identifiers: Map<String, Value> =
            self.index_metadata_identifiers.iter().map(|(k, v)| (k.clone(), Value::from(v.as_str()))).collect();
        root.insert("index_metadata_identifiers".into(), Value::Object(identifiers));
        serde_json::to_vec(&Value::Object(root)).expect("a JSON tree serializes")
    }
}

fn parse_error(msg: impl Into<String>) -> EsException {
    EsException::new("parse_exception", msg, 400)
}

/// Version.fromString(...).id: major * 1000000 + minor * 10000 + revision
/// * 100 + 99 (a release build).
fn version_id(s: &str) -> Result<i64, EsException> {
    let parts: Vec<&str> = s.split('.').collect();
    let num = |p: &str| p.parse::<i64>().map_err(|_| EsException::illegal_argument(format!("Invalid version format: {s}")));
    if parts.len() != 3 {
        return Err(EsException::illegal_argument(format!("Invalid version format: {s}")));
    }
    Ok(num(parts[0])? * 1_000_000 + num(parts[1])? * 10_000 + num(parts[2])? * 100 + 99)
}

/// parser.text() of a scalar
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn long(v: &Value) -> Result<i64, EsException> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).ok_or_else(|| parse_error("not a long")),
        Value::String(s) => s.parse().map_err(|_| parse_error(format!("For input string: \"{s}\""))),
        _ => Err(parse_error("not a number")),
    }
}

/// RepositoryData.snapshotsFromXContent over an index-N document.
pub fn from_json(body: &[u8], gen_id: i64) -> Result<RepositoryData, EsException> {
    let root: Value = serde_json::from_slice(body).map_err(|e| parse_error(e.to_string()))?;
    let Value::Object(root) = root else {
        return Err(parse_error("expected an object"));
    };
    let mut data = RepositoryData::empty();
    data.gen_id = gen_id;
    let mut snapshot_uuids: HashMap<String, usize> = HashMap::new();
    // parsed in document order: the indices refer to the snapshots before
    for (field, v) in &root {
        match field.as_str() {
            "snapshots" => {
                let Value::Array(items) = v else { return Err(parse_error("[snapshots] is not an array")) };
                for item in items {
                    let Value::Object(o) = item else { return Err(parse_error("a snapshot is not an object")) };
                    let mut name = None;
                    let mut uuid = None;
                    let mut d = SnapshotDetails { start_time_millis: -1, end_time_millis: -1, ..Default::default() };
                    let mut index_version = None;
                    let mut meta = None;
                    for (k, x) in o {
                        match k.as_str() {
                            "name" => name = text(x),
                            "uuid" => uuid = text(x),
                            "state" => d.state = Some(long(x)? as u8),
                            "index_metadata_lookup" => {
                                let Value::Object(m) = x else { return Err(parse_error("[index_metadata_lookup] is not an object")) };
                                meta = Some(m.iter().map(|(a, b)| (a.clone(), text(b).unwrap_or_default())).collect::<Vec<_>>());
                            }
                            "version" => {
                                d.version = Some(match x {
                                    Value::Number(_) => long(x)?,
                                    Value::String(s) if s == NUMERIC_INDEX_VERSION_MARKER_STRING => NUMERIC_INDEX_VERSION_MARKER,
                                    Value::String(s) => version_id(s)?,
                                    _ => return Err(parse_error("[version] is not a string")),
                                })
                            }
                            "index_version" => index_version = Some(long(x)?),
                            "start_time_millis" => d.start_time_millis = long(x)?,
                            "end_time_millis" => d.end_time_millis = long(x)?,
                            "slm_policy" => d.slm_policy = text(x),
                            _ => {}
                        }
                    }
                    if index_version.is_some() {
                        d.version = index_version;
                    }
                    let (Some(name), Some(uuid)) = (name, uuid) else {
                        return Err(parse_error("a snapshot without its name or uuid"));
                    };
                    if d.state.is_some() || d.version.is_some() {
                        data.details.insert(uuid.clone(), d);
                    }
                    if let Some(m) = meta.filter(|m| !m.is_empty()) {
                        data.index_metadata_lookup.insert(uuid.clone(), m);
                    }
                    // a HashMap keyed by uuid: a repeated uuid replaces
                    match snapshot_uuids.get(&uuid) {
                        Some(&i) => data.snapshots[i] = SnapshotId { name, uuid },
                        None => {
                            snapshot_uuids.insert(uuid.clone(), data.snapshots.len());
                            data.snapshots.push(SnapshotId { name, uuid });
                        }
                    }
                }
            }
            "indices" => {
                let Value::Object(m) = v else { return Err(parse_error("[indices] is not an object")) };
                parse_indices(m, &snapshot_uuids, &mut data)?;
            }
            "index_metadata_identifiers" => {
                let Value::Object(m) = v else { return Err(parse_error("[index_metadata_identifiers] is not an object")) };
                data.index_metadata_identifiers = m.iter().map(|(a, b)| (a.clone(), text(b).unwrap_or_default())).collect();
            }
            "min_version" => {
                let Value::String(s) = v else { return Err(parse_error("[min_version] is not a string")) };
                if !KNOWN_MIN_VERSIONS.contains(&s.as_str()) {
                    return Err(EsException::java(
                        "illegal_state_exception",
                        format!("this snapshot repository format requires Elasticsearch version [{s}] or later"),
                    ));
                }
            }
            "uuid" => data.uuid = text(v).ok_or_else(|| parse_error("[uuid] is not a string"))?,
            "cluster_id" => data.cluster_uuid = text(v).ok_or_else(|| parse_error("[cluster_id] is not a string"))?,
            other => return Err(parse_error(format!("unknown field [{other}]"))),
        }
    }
    Ok(data)
}

fn parse_indices(m: &Map<String, Value>, snapshot_uuids: &HashMap<String, usize>, data: &mut RepositoryData) -> Result<(), EsException> {
    for (index_name, v) in m {
        let Value::Object(o) = v else { return Err(parse_error("an index is not an object")) };
        let mut id = None;
        let mut snapshots = Vec::new();
        let mut gens = Vec::new();
        for (k, x) in o {
            match k.as_str() {
                "id" => id = text(x),
                "snapshots" => {
                    let Value::Array(items) = x else { return Err(parse_error("[snapshots] is not an array")) };
                    for item in items {
                        let uuid = match item {
                            // parseLegacySnapshotUUID
                            Value::Object(legacy) => legacy.get("uuid").and_then(text),
                            other => text(other),
                        }
                        .unwrap_or_default();
                        if !snapshot_uuids.contains_key(&uuid) {
                            return Err(parse_error(format!(
                                "Detected a corrupted repository, index [{index_name}/{}] references an unknown snapshot uuid [{uuid}]",
                                id.as_deref().unwrap_or("null")
                            )));
                        }
                        snapshots.push(uuid);
                    }
                }
                "shard_generations" => {
                    let Value::Array(items) = x else { return Err(parse_error("[shard_generations] is not an array")) };
                    // ShardGeneration.fromXContent: null for legacy ones;
                    // fixShardGeneration drops the broken ones (numeric)
                    gens = items.iter().map(|g| text(g).filter(|s| s.parse::<i64>().is_err())).collect();
                }
                _ => {}
            }
        }
        data.indices.push(RepositoryIndex { name: index_name.clone(), id: id.unwrap_or_default(), snapshots, shard_generations: gens });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_empty_repository_root() {
        let body = br#"{"min_version":"7.12.0","uuid":"JEnph5FSRMyzuqMQbplpmw","cluster_id":"X-031KAORwyB15GIqoFjQw","snapshots":[],"indices":{},"index_metadata_identifiers":{}}"#;
        let d = from_json(body, 53).unwrap();
        assert_eq!(d.uuid, "JEnph5FSRMyzuqMQbplpmw");
        assert_eq!(d.cluster_uuid, "X-031KAORwyB15GIqoFjQw");
        assert_eq!(d.gen_id, 53);
        assert!(d.snapshots.is_empty() && d.indices.is_empty());
    }

    #[test]
    fn parses_snapshots_and_indices() {
        let body = br#"{"min_version":"7.12.0","uuid":"u","cluster_id":"c","snapshots":[{"name":"s1","uuid":"a","state":1,"index_metadata_lookup":{"i1":"k1"},"version":"8.11.0","index_version":9039000,"start_time_millis":5,"end_time_millis":7}],"indices":{"idx":{"id":"i1","snapshots":["a"],"shard_generations":["g0",null]}},"index_metadata_identifiers":{"k1":"m1"}}"#;
        let d = from_json(body, 2).unwrap();
        assert_eq!(d.snapshots, vec![SnapshotId { name: "s1".into(), uuid: "a".into() }]);
        let det = &d.details["a"];
        assert_eq!((det.state, det.version, det.start_time_millis, det.end_time_millis), (Some(1), Some(9039000), 5, 7));
        assert_eq!(d.indices[0].shard_generations, vec![Some("g0".to_string()), None]);
        assert_eq!(d.index_metadata_lookup["a"], vec![("i1".to_string(), "k1".to_string())]);
        assert_eq!(d.index_metadata_identifiers, vec![("k1".to_string(), "m1".to_string())]);
    }

    #[test]
    fn writes_what_it_reads() {
        let body = br#"{"min_version":"7.12.0","uuid":"u","cluster_id":"c","snapshots":[{"name":"s1","uuid":"a","state":1,"index_metadata_lookup":{"i1":"k1"},"version":"8.11.0","index_version":9127000,"start_time_millis":5,"end_time_millis":7}],"indices":{"idx":{"id":"i1","snapshots":["a"],"shard_generations":["g0",null]}},"index_metadata_identifiers":{"k1":"m1"}}"#;
        let d = from_json(body, 2).unwrap();
        assert_eq!(String::from_utf8(d.to_json()).unwrap(), std::str::from_utf8(body).unwrap());
        let old = br#"{"min_version":"7.12.0","uuid":"u","cluster_id":"c","snapshots":[{"name":"s1","uuid":"a","state":1,"index_metadata_lookup":{},"version":"7.17.3"}],"indices":{},"index_metadata_identifiers":{}}"#;
        assert_eq!(String::from_utf8(from_json(old, 2).unwrap().to_json()).unwrap(), std::str::from_utf8(old).unwrap());
    }

    #[test]
    fn rejects_newer_formats_and_unknown_snapshots() {
        let e = from_json(br#"{"min_version":"9.0.0"}"#, 1).unwrap_err();
        assert_eq!(e.reason, "this snapshot repository format requires Elasticsearch version [9.0.0] or later");
        let e = from_json(br#"{"snapshots":[],"indices":{"x":{"id":"i","snapshots":["zz"]}}}"#, 1).unwrap_err();
        assert!(e.reason.contains("references an unknown snapshot uuid [zz]"));
    }
}
