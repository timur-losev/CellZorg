// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java
//     (Builder.toXContent / fromXContent, FORMAT and its params, KEY_* names)
//   server/src/main/java/org/elasticsearch/cluster/metadata/AliasMetadata.java
//     (Builder.toXContent / fromXContent, searchRoutingValues)
//   server/src/main/java/org/elasticsearch/common/Strings.java (splitStringByCommaToArray)
//   server/src/main/java/org/elasticsearch/index/shard/IndexLongFieldRange.java (toXContent)
//   server/src/main/java/org/elasticsearch/common/compress/DeflateCompressor.java (stream layout)
//   server/src/main/java/org/elasticsearch/env/NodeMetadata.java (FORMAT, toXContent)
//   server/src/main/java/org/elasticsearch/common/compress/CompressedXContent.java (getSha256)
//   server/src/main/java/org/elasticsearch/action/admin/indices/rollover/RolloverInfo.java
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadataStats.java,
//     IndexWriteLoad.java (toXContent, PARSER)
//     (toXContent, PARSER) and the conditions' toXContent
//
// The per-index state file `indices/<uuid>/_state/state-N.st`
// (IndexMetadata.FORMAT, written by IndexService.writeDanglingIndicesInfo)
// and the legacy node file `_state/node-N.st` (NodeMetadata.FORMAT).
// IndexMetadata.FORMAT serializes in the GATEWAY context with binary=true:
// flat settings, the mapping as its compressed bytes inside an array.
//
// The compressed mapping uses the same stream layout as DeflateCompressor
// ("DFL\0", raw deflate, a sync flush, the final empty block) but a
// different deflate encoder than the JDK's zlib, so the compressed bytes
// can differ while the content is identical (DIVERGENCES D-0005). Alias
// filters are compressed the same way.
//
// Aliases and rollover infos are ImmutableOpenMaps in Elasticsearch,
// written in the order of an HPPC hash map with per-JVM hashing; here they
// are written by name.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::cluster_state::{base64_std_decode, uncompress, BoxErr, DEFLATE_HEADER};
use crate::smile_gen::SmileGenerator;
use crate::state_format;

/// IndexMetadata.FORMAT's file prefix
pub const INDEX_STATE_PREFIX: &str = "state-";
/// NodeMetadata.FORMAT's file prefix
pub const NODE_STATE_PREFIX: &str = "node-";
/// TransportVersion.current() of 9.6.0
pub const TRANSPORT_VERSION: &str = "9610006";
/// IndexVersion.current() of 9.6.0
pub const INDEX_VERSION_CURRENT: i32 = 9_127_000;
/// BuildVersion.current() of 9.6.0 (Version id 9.6.0 release)
pub const NODE_VERSION_CURRENT: i32 = 9_060_099;
/// DeflateCompressor.LEVEL
const DEFLATE_LEVEL: u8 = 3;

/// CompressedXContent.getSha256: the base64 SHA-256 of the uncompressed
/// source; the key of a mapping in the persisted cluster state.
pub fn mapping_sha256(source: &[u8]) -> String {
    use sha2::Digest;
    crate::smile::base64_std(&sha2::Sha256::digest(source))
}

/// CompressorFactory.COMPRESSOR.compress: "DFL\0" + raw deflate written,
/// sync-flushed, then finished.
pub fn compress(raw: &[u8]) -> Vec<u8> {
    use miniz_oxide::deflate::core::{compress_to_output, create_comp_flags_from_zip_params, CompressorOxide, TDEFLFlush};
    let mut c = CompressorOxide::new(create_comp_flags_from_zip_params(DEFLATE_LEVEL as i32, -15, 0));
    let mut out = DEFLATE_HEADER.to_vec();
    let mut emit = |b: &[u8]| {
        out.extend_from_slice(b);
        true
    };
    let _ = compress_to_output(&mut c, raw, TDEFLFlush::None, &mut emit);
    let _ = compress_to_output(&mut c, &[], TDEFLFlush::Sync, &mut emit);
    let _ = compress_to_output(&mut c, &[], TDEFLFlush::Finish, &mut emit);
    out
}

/// CompressorFactory.COMPRESSOR.compress(BytesReference), what
/// CompressedXContent(String) / (byte[]) use: the bytes are written to the
/// deflater stream and it is closed without a flush, so no sync-flush
/// marker precedes the final block (compress() is the streamed
/// CompressedXContent(ToXContent) form, whose builder flushes).
pub fn compress_unflushed(raw: &[u8]) -> Vec<u8> {
    use miniz_oxide::deflate::core::{compress_to_output, create_comp_flags_from_zip_params, CompressorOxide, TDEFLFlush};
    let mut c = CompressorOxide::new(create_comp_flags_from_zip_params(DEFLATE_LEVEL as i32, -15, 0));
    let mut out = DEFLATE_HEADER.to_vec();
    let mut emit = |b: &[u8]| {
        out.extend_from_slice(b);
        true
    };
    let _ = compress_to_output(&mut c, raw, TDEFLFlush::None, &mut emit);
    let _ = compress_to_output(&mut c, &[], TDEFLFlush::Finish, &mut emit);
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexState {
    Open,
    Close,
}

impl IndexState {
    pub fn name(self) -> &'static str {
        match self {
            IndexState::Open => "open",
            IndexState::Close => "close",
        }
    }
}

/// A flat setting value: a string or a list of strings.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingValue {
    Str(String),
    List(Vec<String>),
}

/// AliasMetadata: an alias as one index holds it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AliasMetadata {
    /// the filter's JSON (CompressedXContent, uncompressed)
    pub filter: Option<Vec<u8>>,
    pub index_routing: Option<String>,
    pub search_routing: Option<String>,
    pub write_index: Option<bool>,
    pub is_hidden: Option<bool>,
}

/// Strings.splitStringByCommaToArray: empty tokens dropped
pub fn split_by_comma(s: &str) -> Vec<String> {
    s.split(',').filter(|t| !t.is_empty()).map(str::to_string).collect()
}

impl AliasMetadata {
    /// searchRoutingValues: the distinct comma-separated values
    pub fn search_routing_values(&self) -> Vec<String> {
        let mut values: Vec<String> = Vec::new();
        for v in self.search_routing.as_deref().map(split_by_comma).unwrap_or_default() {
            if !values.contains(&v) {
                values.push(v);
            }
        }
        values
    }

    /// AliasMetadata.Builder.toXContent with binary=true
    pub fn to_xcontent(&self, name: &str, g: &mut SmileGenerator) {
        self.to_xcontent_as(name, g, true);
    }

    /// AliasMetadata.Builder.toXContent: a binary filter is its compressed
    /// bytes, otherwise the filter object itself (CompressedXContent.copyTo).
    pub fn to_xcontent_as(&self, name: &str, g: &mut SmileGenerator, binary: bool) {
        g.field_name(name).start_object();
        if let Some(f) = &self.filter {
            if binary {
                g.field_name("filter").binary(&compress(f));
            } else {
                let v: Value = serde_json::from_slice(f).unwrap_or(Value::Null);
                g.field_name("filter").json(&v);
            }
        }
        if let Some(r) = &self.index_routing {
            g.field_string("index_routing", r);
        }
        if let Some(r) = &self.search_routing {
            g.field_string("search_routing", r);
        }
        if let Some(w) = self.write_index {
            g.field_bool("is_write_index", w);
        }
        if let Some(h) = self.is_hidden {
            g.field_bool("is_hidden", h);
        }
        g.end_object();
    }

    /// AliasMetadata.Builder.fromXContent over a decoded alias object: a
    /// binary filter decodes as base64 text and may be compressed; fields it
    /// does not know are skipped, as Elasticsearch skips them.
    pub fn from_value(name: &str, v: &Value) -> Result<AliasMetadata, BoxErr> {
        let obj = v.as_object().ok_or_else(|| format!("alias [{name}] must be an object"))?;
        let mut a = AliasMetadata::default();
        for (k, v) in obj {
            match (k.as_str(), v) {
                ("filter", Value::Object(m)) => {
                    // Builder.filter(Map): an empty map is no filter
                    a.filter = (!m.is_empty()).then(|| serde_json::to_vec(v)).transpose()?;
                }
                ("filter", Value::String(s)) => {
                    let blob = base64_std_decode(s)?;
                    a.filter = Some(if blob.starts_with(DEFLATE_HEADER) { uncompress(&blob)? } else { blob });
                }
                ("routing", Value::String(s)) => {
                    a.index_routing = Some(s.clone());
                    a.search_routing = Some(s.clone());
                }
                ("index_routing" | "indexRouting", Value::String(s)) => a.index_routing = Some(s.clone()),
                ("search_routing" | "searchRouting", Value::String(s)) => a.search_routing = Some(s.clone()),
                ("is_write_index", Value::Bool(b)) => a.write_index = Some(*b),
                ("is_hidden", Value::Bool(b)) => a.is_hidden = Some(*b),
                _ => {}
            }
        }
        Ok(a)
    }
}

/// The `aliases` object of a decoded IndexMetadata document.
pub fn aliases_from_value(v: &Value) -> Result<BTreeMap<String, AliasMetadata>, BoxErr> {
    let mut out = BTreeMap::new();
    for (alias, body) in v.as_object().ok_or("[aliases] must be an object")? {
        out.insert(alias.clone(), AliasMetadata::from_value(alias, body)?);
    }
    Ok(out)
}

/// How IndexMetadata.toXContent renders the mapping and alias filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// GATEWAY, binary: compressed mapping and filters
    Binary,
    /// GATEWAY, binary, the mapping by its hash
    DeduplicatedMappings,
    /// SNAPSHOT, not binary: the mapping and filters as objects
    Snapshot,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexMetadata {
    pub name: String,
    pub version: i64,
    pub transport_version: String,
    pub mapping_version: i64,
    pub settings_version: i64,
    pub aliases_version: i64,
    pub routing_num_shards: i32,
    pub state: IndexState,
    /// flat settings, sorted by key (Settings keeps a TreeMap)
    pub settings: BTreeMap<String, SettingValue>,
    /// the uncompressed mapping source (`{"_doc":{...}}` JSON), if any
    pub mapping: Option<Vec<u8>>,
    /// alias name -> its metadata on this index
    pub aliases: BTreeMap<String, AliasMetadata>,
    pub primary_terms: Vec<i64>,
    /// shard id -> in-sync allocation ids
    pub in_sync_allocations: BTreeMap<i32, Vec<String>>,
    pub mappings_updated_version: i32,
    pub system: bool,
    /// alias name -> the rollover of this index through it
    pub rollover_infos: BTreeMap<String, RolloverInfo>,
    /// IndexMetadataStats: what a data stream rollover recorded of this
    /// index when it stopped being the write index
    pub stats: Option<IndexMetadataStats>,
    /// the write load forecast (the license-gated forecaster's; carried)
    pub write_load_forecast: Option<f64>,
    /// the shard size forecast a data stream rollover gives its new write
    /// index
    pub shard_size_forecast: Option<i64>,
}

/// IndexMetadataStats: IndexWriteLoad per shard (unknown loads and
/// uptimes -1) and AverageShardSize.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexMetadataStats {
    pub loads: Vec<f64>,
    pub uptimes: Vec<i64>,
    pub recent_loads: Vec<f64>,
    pub peak_loads: Vec<f64>,
    pub total_size_in_bytes: i64,
    pub shard_count: i32,
}

impl IndexMetadataStats {
    /// IndexMetadataStats.PARSER (IndexWriteLoad.create: missing recent and
    /// peak loads are unknown)
    fn from_value(v: &Value) -> Result<IndexMetadataStats, BoxErr> {
        let doubles = |v: &Value, what: &str| -> Result<Vec<f64>, BoxErr> {
            v.as_array()
                .ok_or_else(|| format!("[{what}] must be an array"))?
                .iter()
                .map(|x| x.as_f64().ok_or_else(|| BoxErr::from(format!("[{what}] must hold numbers"))))
                .collect()
        };
        let load = v.get("write_load").ok_or("[stats] needs [write_load]")?;
        let loads = doubles(load.get("loads").ok_or("[write_load] needs [loads]")?, "loads")?;
        let uptimes = load
            .get("uptimes")
            .and_then(Value::as_array)
            .ok_or("[write_load] needs [uptimes]")?
            .iter()
            .map(|x| x.as_i64().ok_or("[uptimes] must hold longs"))
            .collect::<Result<Vec<i64>, _>>()?;
        if loads.len() != uptimes.len() || loads.is_empty() {
            return Err("[write_load] needs as many loads as uptimes, at least one".into());
        }
        let optional = |key: &str| -> Result<Vec<f64>, BoxErr> {
            match load.get(key) {
                Some(v) => {
                    let out = doubles(v, key)?;
                    if out.len() != uptimes.len() {
                        return Err(format!("[{key}] needs as many entries as [uptimes]").into());
                    }
                    Ok(out)
                }
                None => Ok(vec![-1.0; uptimes.len()]),
            }
        };
        let recent_loads = optional("recent_loads")?;
        let peak_loads = optional("peak_loads")?;
        let size = v.get("avg_size").ok_or("[stats] needs [avg_size]")?;
        Ok(IndexMetadataStats {
            loads,
            uptimes,
            recent_loads,
            peak_loads,
            total_size_in_bytes: size.get("total_size_in_bytes").and_then(Value::as_i64).ok_or("[avg_size] needs [total_size_in_bytes]")?,
            shard_count: size.get("shard_count").and_then(Value::as_i64).ok_or("[avg_size] needs [shard_count]")? as i32,
        })
    }

    /// IndexMetadataStats.toXContent
    fn to_xcontent(&self, g: &mut SmileGenerator) {
        fn doubles(g: &mut SmileGenerator, name: &str, values: &[f64]) {
            g.field_name(name).start_array();
            for v in values {
                g.double(*v);
            }
            g.end_array();
        }
        g.field_name("write_load").start_object();
        doubles(g, "loads", &self.loads);
        g.field_name("uptimes").start_array();
        for u in &self.uptimes {
            g.long(*u);
        }
        g.end_array();
        doubles(g, "recent_loads", &self.recent_loads);
        doubles(g, "peak_loads", &self.peak_loads);
        g.end_object();
        g.field_name("avg_size").start_object();
        g.field_long("total_size_in_bytes", self.total_size_in_bytes);
        g.field_name("shard_count").int(self.shard_count);
        g.end_object();
    }
}

/// A met condition's value as its toXContent writes it: a time or a byte
/// size as its string representation, a count as a number.
#[derive(Debug, Clone, PartialEq)]
pub enum ConditionValue {
    Text(String),
    Long(i64),
}

/// RolloverInfo: the alias an index was rolled over through, the
/// conditions that were met (in the order the request's conditions held
/// them) and when.
#[derive(Debug, Clone, PartialEq)]
pub struct RolloverInfo {
    pub alias: String,
    pub met_conditions: Vec<(String, ConditionValue)>,
    pub time: i64,
}

impl RolloverInfo {
    /// RolloverInfo.PARSER for the alias's object.
    fn from_value(alias: &str, v: &Value) -> Result<RolloverInfo, BoxErr> {
        let body = v.as_object().ok_or("[rollover_info] entries must be objects")?;
        let mut met_conditions = Vec::new();
        let mut time = None;
        for (k, v) in body {
            match k.as_str() {
                "met_conditions" => {
                    for (name, value) in v.as_object().ok_or("[met_conditions] must be an object")? {
                        let value = match value {
                            Value::String(s) => ConditionValue::Text(s.clone()),
                            other => ConditionValue::Long(other.as_i64().ok_or("a condition value must be a string or a number")?),
                        };
                        met_conditions.push((name.clone(), value));
                    }
                }
                "time" => time = Some(v.as_i64().ok_or("[time] must be a number")?),
                other => return Err(format!("[rollover_info] unknown field [{other}]").into()),
            }
        }
        Ok(RolloverInfo { alias: alias.to_string(), met_conditions, time: time.ok_or("[rollover_info] needs [time]")? })
    }

    fn to_xcontent(&self, g: &mut SmileGenerator) {
        g.field_name(&self.alias).start_object();
        g.field_name("met_conditions").start_object();
        for (name, value) in &self.met_conditions {
            match value {
                ConditionValue::Text(t) => {
                    g.field_string(name, t);
                }
                ConditionValue::Long(l) => {
                    g.field_long(name, *l);
                }
            }
        }
        g.end_object();
        g.field_long("time", self.time);
        g.end_object();
    }
}

impl IndexMetadata {
    pub fn setting(&self, key: &str) -> Option<&str> {
        match self.settings.get(key) {
            Some(SettingValue::Str(s)) => Some(s),
            _ => None,
        }
    }

    pub fn uuid(&self) -> &str {
        self.setting("index.uuid").unwrap_or("_na_")
    }

    pub fn number_of_shards(&self) -> u32 {
        self.setting("index.number_of_shards").and_then(|s| s.parse().ok()).unwrap_or(1)
    }

    pub fn number_of_replicas(&self) -> u32 {
        self.setting("index.number_of_replicas").and_then(|s| s.parse().ok()).unwrap_or(1)
    }

    /// IndexMetadata.FORMAT file bytes.
    pub fn to_state_bytes(&self) -> Vec<u8> {
        state_format::encode(|g| self.to_xcontent(g, Form::Binary))
    }

    /// The SMILE document BlobStoreRepository.INDEX_METADATA_FORMAT writes
    /// into a snapshot: the SNAPSHOT context, binary=false, so the mapping
    /// is its source object and an alias filter its object.
    pub fn to_snapshot_smile(&self) -> Vec<u8> {
        let mut g = SmileGenerator::new();
        g.start_object();
        self.to_xcontent(&mut g, Form::Snapshot);
        g.end_object();
        g.finish()
    }

    /// The SMILE document PersistedClusterStateService stores for this
    /// index: the GATEWAY context with deduplicated mappings, so the mapping
    /// is referenced by its hash (mapping_sha256) and stored on its own.
    pub fn to_gateway_smile(&self) -> Vec<u8> {
        let mut g = SmileGenerator::new();
        g.start_object();
        self.to_xcontent(&mut g, Form::DeduplicatedMappings);
        g.end_object();
        g.finish()
    }

    /// IndexMetadata.Builder.toXContent in the GATEWAY context (binary=true,
    /// the mapping inline or by its hash) or the SNAPSHOT one.
    fn to_xcontent(&self, g: &mut SmileGenerator, form: Form) {
        {
            g.field_name(&self.name).start_object();
            g.field_long("version", self.version);
            g.field_string("transport_version", &self.transport_version);
            g.field_long("mapping_version", self.mapping_version);
            g.field_long("settings_version", self.settings_version);
            g.field_long("aliases_version", self.aliases_version);
            g.field_name("routing_num_shards").int(self.routing_num_shards);
            g.field_string("state", self.state.name());
            g.field_name("settings").start_object();
            for (k, v) in &self.settings {
                match v {
                    SettingValue::Str(s) => {
                        g.field_string(k, s);
                    }
                    SettingValue::List(l) => {
                        g.field_name(k).start_array();
                        for s in l {
                            g.string(s);
                        }
                        g.end_array();
                    }
                }
            }
            g.end_object();
            match form {
                Form::DeduplicatedMappings => {
                    if let Some(m) = &self.mapping {
                        g.field_string("mappings_hash", &mapping_sha256(m));
                    }
                }
                Form::Binary => {
                    g.field_name("mappings").start_array();
                    if let Some(m) = &self.mapping {
                        g.binary(&compress(m));
                    }
                    g.end_array();
                }
                Form::Snapshot => {
                    // the mapping source copied as it is (copyTo)
                    g.field_name("mappings").start_array();
                    if let Some(m) = &self.mapping {
                        let v: Value = serde_json::from_slice(m).unwrap_or(Value::Null);
                        g.json(&v);
                    }
                    g.end_array();
                }
            }
            g.field_name("aliases").start_object();
            for (name, alias) in &self.aliases {
                alias.to_xcontent_as(name, g, form != Form::Snapshot);
            }
            g.end_object();
            g.field_name("primary_terms").start_array();
            for t in &self.primary_terms {
                g.long(*t);
            }
            g.end_array();
            g.field_name("in_sync_allocations").start_object();
            for (shard, ids) in &self.in_sync_allocations {
                g.field_name(&shard.to_string()).start_array();
                for id in ids {
                    g.string(id);
                }
                g.end_array();
            }
            g.end_object();
            g.field_name("rollover_info").start_object();
            for info in self.rollover_infos.values() {
                info.to_xcontent(g);
            }
            g.end_object();
            g.field_name("mappings_updated_version").int(self.mappings_updated_version);
            g.field_bool("system", self.system);
            g.field_name("timestamp_range").start_object();
            g.field_bool("unknown", true);
            g.end_object();
            g.field_name("event_ingested_range").start_object();
            g.field_bool("unknown", true);
            g.end_object();
            if let Some(stats) = &self.stats {
                g.field_name("stats").start_object();
                stats.to_xcontent(g);
                g.end_object();
            }
            if let Some(f) = self.write_load_forecast {
                g.field_name("write_load_forecast").double(f);
            }
            if let Some(f) = self.shard_size_forecast {
                g.field_long("shard_size_forecast", f);
            }
            g.end_object();
        }
    }

    /// IndexMetadata.fromXContent over a decoded state document
    /// (`{"<name>": {...}}`). Content this port cannot carry over unchanged
    /// (rollover info, custom metadata, field ranges, stats, forecasts,
    /// inference fields, resharding) is an error, never dropped.
    /// fromXContent of an index metadata blob of a snapshot (the SNAPSHOT
    /// context: mappings and alias filters as objects). Its timestamp
    /// ranges are dropped: a restore replaces them (NO_SHARDS).
    pub fn from_snapshot_document(doc: &Value) -> Result<IndexMetadata, BoxErr> {
        let mut doc = doc.clone();
        if let Some(body) = doc.as_object_mut().and_then(|o| o.values_mut().next()).and_then(Value::as_object_mut) {
            body.remove("timestamp_range");
            body.remove("event_ingested_range");
        }
        Self::from_gateway_document(&doc, &BTreeMap::new())
    }

    pub fn from_document(doc: &Value) -> Result<IndexMetadata, BoxErr> {
        Self::from_gateway_document(doc, &BTreeMap::new())
    }

    /// fromXContent with the persisted cluster state's mappings: a
    /// `mappings_hash` resolves through `mappings` (mapping_sha256 ->
    /// uncompressed mapping source).
    pub fn from_gateway_document(doc: &Value, mappings: &BTreeMap<String, Vec<u8>>) -> Result<IndexMetadata, BoxErr> {
        let outer = doc.as_object().ok_or("index metadata must be an object")?;
        let (name, body) = outer.iter().next().ok_or("empty index metadata")?;
        let body = body.as_object().ok_or("index metadata body must be an object")?;
        let mut md = IndexMetadata {
            name: name.clone(),
            version: 1,
            transport_version: TRANSPORT_VERSION.to_string(),
            mapping_version: 1,
            settings_version: 1,
            aliases_version: 1,
            routing_num_shards: 0,
            state: IndexState::Open,
            settings: BTreeMap::new(),
            mapping: None,
            aliases: BTreeMap::new(),
            primary_terms: Vec::new(),
            in_sync_allocations: BTreeMap::new(),
            mappings_updated_version: INDEX_VERSION_CURRENT,
            system: false,
            rollover_infos: BTreeMap::new(),
            stats: None,
            write_load_forecast: None,
            shard_size_forecast: None,
        };
        let long = |k: &str, v: &Value| v.as_i64().ok_or_else(|| format!("[{k}] must be a number"));
        let unsupported = |k: &str| -> BoxErr { format!("index metadata [{name}] has [{k}] content, which is not supported yet").into() };
        for (k, v) in body {
            match k.as_str() {
                "version" => md.version = long(k, v)?,
                "transport_version" => {
                    md.transport_version = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())
                }
                "mapping_version" => md.mapping_version = long(k, v)?,
                "settings_version" => md.settings_version = long(k, v)?,
                "aliases_version" => md.aliases_version = long(k, v)?,
                "routing_num_shards" => md.routing_num_shards = long(k, v)? as i32,
                "state" => {
                    md.state = match v.as_str() {
                        Some("open") => IndexState::Open,
                        Some("close") => IndexState::Close,
                        _ => return Err(format!("unknown index state [{v}]").into()),
                    }
                }
                "settings" => {
                    for (sk, sv) in v.as_object().ok_or("[settings] must be an object")? {
                        let value = match sv {
                            Value::String(s) => SettingValue::Str(s.clone()),
                            Value::Array(a) => SettingValue::List(
                                a.iter().map(|x| x.as_str().map(str::to_string).ok_or("non-string list setting")).collect::<Result<_, _>>()?,
                            ),
                            other => SettingValue::Str(other.to_string()),
                        };
                        md.settings.insert(sk.clone(), value);
                    }
                }
                "mappings" => {
                    let arr = v.as_array().ok_or("[mappings] must be an array in a state file")?;
                    if arr.len() > 1 {
                        return Err(unsupported("multiple mappings"));
                    }
                    if let Some(m) = arr.first() {
                        md.mapping = Some(match m {
                            // the SNAPSHOT context's mapping object: new
                            // MappingMetadata(type, mapOrdered) renders it
                            // as JSON again
                            Value::Object(_) => serde_json::to_vec(m)?,
                            _ => {
                                // binary decodes as base64 text
                                let blob = base64_std_decode(m.as_str().ok_or("mapping must be binary")?)?;
                                if blob.starts_with(DEFLATE_HEADER) {
                                    uncompress(&blob)?
                                } else {
                                    blob
                                }
                            }
                        });
                    }
                }
                "mappings_hash" => {
                    let hash = v.as_str().ok_or("[mappings_hash] must be a string")?;
                    let source = mappings.get(hash).ok_or_else(|| format!("index [{name}] references unknown mapping hash [{hash}]"))?;
                    md.mapping = Some(source.clone());
                }
                "aliases" => md.aliases = aliases_from_value(v)?,
                "rollover_info" => {
                    for (alias, info) in v.as_object().ok_or("[rollover_info] must be an object")? {
                        md.rollover_infos.insert(alias.clone(), RolloverInfo::from_value(alias, info)?);
                    }
                }
                "primary_terms" => {
                    md.primary_terms = v
                        .as_array()
                        .ok_or("[primary_terms] must be an array")?
                        .iter()
                        .map(|t| t.as_i64().ok_or("primary term must be a number"))
                        .collect::<Result<_, _>>()?;
                }
                "in_sync_allocations" => {
                    for (shard, ids) in v.as_object().ok_or("[in_sync_allocations] must be an object")? {
                        let ids = ids
                            .as_array()
                            .ok_or("in-sync ids must be an array")?
                            .iter()
                            .map(|i| i.as_str().map(str::to_string).ok_or("in-sync id must be a string"))
                            .collect::<Result<_, _>>()?;
                        md.in_sync_allocations.insert(shard.parse()?, ids);
                    }
                }
                "mappings_updated_version" => md.mappings_updated_version = long(k, v)? as i32,
                "system" => md.system = v.as_bool().ok_or("[system] must be a boolean")?,
                "stats" => md.stats = Some(IndexMetadataStats::from_value(v)?),
                "write_load_forecast" => md.write_load_forecast = Some(v.as_f64().ok_or("[write_load_forecast] must be a number")?),
                "shard_size_forecast" => md.shard_size_forecast = Some(long(k, v)?),
                "timestamp_range" | "event_ingested_range" => {
                    if v.get("unknown") != Some(&Value::Bool(true)) {
                        return Err(unsupported(k));
                    }
                }
                other => return Err(unsupported(other)),
            }
        }
        Ok(md)
    }
}

/// NodeMetadata: the node's persistent identity.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeMetadata {
    pub node_id: String,
    pub node_version: i32,
    pub oldest_index_version: i32,
}

impl NodeMetadata {
    pub fn to_state_bytes(&self) -> Vec<u8> {
        state_format::encode(|g| {
            g.field_string("node_id", &self.node_id);
            g.field_name("node_version").int(self.node_version);
            g.field_name("oldest_index_version").int(self.oldest_index_version);
        })
    }

    pub fn from_document(doc: &Value) -> Result<NodeMetadata, BoxErr> {
        let obj = doc.as_object().ok_or("node metadata must be an object")?;
        let mut node_id = None;
        let mut node_version = None;
        let mut oldest_index_version = 0; // IndexVersions.ZERO
        for (k, v) in obj {
            match k.as_str() {
                "node_id" => node_id = v.as_str().map(str::to_string),
                "node_version" => node_version = v.as_i64().map(|n| n as i32),
                "oldest_index_version" => oldest_index_version = v.as_i64().ok_or("bad oldest_index_version")? as i32,
                other => return Err(format!("[node_meta_data] unknown field [{other}]").into()),
            }
        }
        Ok(NodeMetadata {
            node_id: node_id.ok_or("node metadata without node_id")?,
            node_version: node_version.ok_or("Node version is required in node metadata")?,
            oldest_index_version,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/state");

    #[test]
    fn unflushed_compression_matches_the_one_shot_form() {
        // {"template":{"mappings":{}}} as Elasticsearch 9.6.0 stored it
        assert_eq!(compress_unflushed(b"{}"), b"DFL\0\xab\xae\x05\x00".to_vec());
    }

    #[test]
    fn compressed_mapping_round_trips_with_the_es_stream_layout() {
        let raw = br#"{"_doc":{"properties":{"t":{"type":"keyword"}}}}"#;
        let c = compress(raw);
        assert!(c.starts_with(DEFLATE_HEADER));
        // sync flush marker, then the final empty fixed block
        assert!(c.ends_with(&[0, 0, 0xff, 0xff, 3, 0]), "{c:02x?}");
        assert_eq!(uncompress(&c).unwrap(), raw);
    }

    #[test]
    fn index_state_file_matches_elasticsearch_except_the_deflate_bytes() {
        let es = std::fs::read(format!("{FIXTURES}/index-state-1.st")).unwrap();
        let md = IndexMetadata::from_document(&state_format::decode(&es).unwrap()).unwrap();
        assert_eq!(md.name, "probe2");
        assert_eq!(md.uuid(), "PvTfTKMZQaqwZ9qeAy4u6g");
        assert_eq!(md.mapping.as_deref(), Some(&br#"{"_doc":{"properties":{"t":{"type":"keyword"}}}}"#[..]));
        assert_eq!((md.version, md.primary_terms.clone()), (4, vec![1]));
        // the re-encoded file decodes to the same document, mapping blob aside
        let ours = md.to_state_bytes();
        let ours_doc = state_format::decode(&ours).unwrap();
        let mut expected = state_format::decode(&es).unwrap();
        expected["probe2"]["mappings"] = ours_doc["probe2"]["mappings"].clone();
        assert_eq!(ours_doc, expected);
        assert_eq!(IndexMetadata::from_document(&state_format::decode(&ours).unwrap()).unwrap(), md);
        // without a mapping (probe1) the files are byte-identical
        let es1 = std::fs::read(format!("{FIXTURES}/index-state-nomapping.st")).unwrap();
        let md1 = IndexMetadata::from_document(&state_format::decode(&es1).unwrap()).unwrap();
        assert_eq!(md1.to_state_bytes(), es1);
    }

    #[test]
    fn aliases_round_trip_with_elasticsearch_state_files() {
        // written by Elasticsearch 9.6.0 for an index created with six aliases
        let es = std::fs::read(format!("{FIXTURES}/index-state-aliases.st")).unwrap();
        let es_doc = state_format::decode(&es).unwrap();
        let md = IndexMetadata::from_document(&es_doc).unwrap();
        let names: Vec<&str> = md.aliases.keys().map(String::as_str).collect();
        assert_eq!(names, ["a_filter", "a_hidden", "a_plain", "a_route", "a_split", "a_write"]);
        let a = |n: &str| md.aliases[n].clone();
        // CreateIndexRequest rebuilt the filter from a HashMap: lt before gte
        assert_eq!(
            a("a_filter").filter.as_deref(),
            Some(&br#"{"bool":{"must":[{"term":{"t":"x"}},{"range":{"n":{"lt":10,"gte":1.5}}}]}}"#[..])
        );
        assert_eq!(a("a_hidden"), AliasMetadata { write_index: Some(false), is_hidden: Some(true), ..Default::default() });
        assert_eq!(a("a_plain"), AliasMetadata::default());
        assert_eq!((a("a_route").index_routing, a("a_route").search_routing), (Some("r1".into()), Some("r1".into())));
        assert_eq!(a("a_split").search_routing_values(), ["s1", "s2"]);
        assert_eq!(a("a_write").write_index, Some(true));
        // re-encoded: the same document (alias order and the deflate bytes aside)
        let ours = state_format::decode(&md.to_state_bytes()).unwrap();
        let mut expected = es_doc.clone();
        expected["probe_alias"]["mappings"] = ours["probe_alias"]["mappings"].clone();
        expected["probe_alias"]["aliases"]["a_filter"]["filter"] = ours["probe_alias"]["aliases"]["a_filter"]["filter"].clone();
        assert_eq!(ours, expected);
        assert_eq!(IndexMetadata::from_document(&ours).unwrap(), md);
    }

    #[test]
    fn rollover_info_round_trips() {
        let es = std::fs::read(format!("{FIXTURES}/index-state-1.st")).unwrap();
        let mut md = IndexMetadata::from_document(&state_format::decode(&es).unwrap()).unwrap();
        let info = RolloverInfo {
            alias: "logs".into(),
            met_conditions: vec![("max_docs".into(), ConditionValue::Long(1)), ("max_age".into(), ConditionValue::Text("90s".into()))],
            time: 1_766_400_000_123,
        };
        md.rollover_infos.insert("logs".into(), info);
        let doc = state_format::decode(&md.to_state_bytes()).unwrap();
        let name = md.name.clone();
        assert_eq!(
            doc[&name]["rollover_info"],
            serde_json::json!({"logs": {"met_conditions": {"max_docs": 1, "max_age": "90s"}, "time": 1_766_400_000_123i64}})
        );
        assert_eq!(IndexMetadata::from_document(&doc).unwrap(), md);
    }

    #[test]
    fn stats_and_forecasts_round_trip() {
        let es = std::fs::read(format!("{FIXTURES}/index-state-1.st")).unwrap();
        let mut md = IndexMetadata::from_document(&state_format::decode(&es).unwrap()).unwrap();
        md.stats = Some(IndexMetadataStats {
            loads: vec![0.25],
            uptimes: vec![110],
            recent_loads: vec![0.5],
            peak_loads: vec![0.75],
            total_size_in_bytes: 3850,
            shard_count: 1,
        });
        md.write_load_forecast = Some(1.5);
        md.shard_size_forecast = Some(3850);
        let doc = state_format::decode(&md.to_state_bytes()).unwrap();
        let name = md.name.clone();
        let written = &doc[&name];
        assert_eq!(
            written["stats"],
            serde_json::json!({
                "write_load": {"loads": [0.25], "uptimes": [110], "recent_loads": [0.5], "peak_loads": [0.75]},
                "avg_size": {"total_size_in_bytes": 3850, "shard_count": 1}
            })
        );
        assert_eq!(written["write_load_forecast"], serde_json::json!(1.5));
        assert_eq!(written["shard_size_forecast"], serde_json::json!(3850));
        // IndexMetadata.toXContent: the three come last, in this order
        let keys: Vec<&str> = written.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys[keys.len() - 3..], ["stats", "write_load_forecast", "shard_size_forecast"]);
        assert_eq!(IndexMetadata::from_document(&doc).unwrap(), md);
    }

    #[test]
    fn stats_without_recent_and_peak_loads_read_them_as_unknown() {
        let v = serde_json::json!({
            "write_load": {"loads": [0.5, 1.0], "uptimes": [10, 20]},
            "avg_size": {"total_size_in_bytes": 10, "shard_count": 2}
        });
        let stats = IndexMetadataStats::from_value(&v).unwrap();
        assert_eq!(stats.recent_loads, [-1.0, -1.0]);
        assert_eq!(stats.peak_loads, [-1.0, -1.0]);
        let short = serde_json::json!({"write_load": {"loads": [0.5], "uptimes": [10, 20]}, "avg_size": {"total_size_in_bytes": 1, "shard_count": 1}});
        assert!(IndexMetadataStats::from_value(&short).is_err());
    }

    #[test]
    fn node_state_file_is_byte_identical() {
        let es = std::fs::read(format!("{FIXTURES}/node-16.st")).unwrap();
        let md = NodeMetadata::from_document(&state_format::decode(&es).unwrap()).unwrap();
        assert_eq!(md.node_version, NODE_VERSION_CURRENT);
        assert_eq!(md.to_state_bytes(), es);
    }
}
