// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   cluster/metadata/IndexMetadata.java (readFrom, writeTo, State ids)
//   cluster/metadata/MappingMetadata.java, cluster/metadata/AliasMetadata.java
//     (their StreamInput constructors and writeTo)
//   common/compress/CompressedXContent.java (readCompressedString, writeTo)
//   common/settings/Settings.java (readSettingsFromStream, writeTo,
//     writeSettingValue)
//   cluster/DiffableUtils.java (StringSetValueSerializer)
//   action/admin/indices/rollover/RolloverInfo.java and the ten conditions
//     (MaxAgeCondition.java ... MinPrimaryShardDocsCondition.java: NAME,
//     their StreamInput constructors and writeTo)
//   common/unit/ByteSizeValue.java (readFrom, writeTo, getStringRep),
//   common/unit/ByteSizeUnit.java (readFrom, writeTo)
//   index/shard/IndexLongFieldRange.java (readFrom, writeTo, wire types)
//   cluster/metadata/IndexMetadataStats.java, cluster/metadata/IndexWriteLoad.java
//   TransportVersion.java, index/IndexVersion.java (readVersion, writeVersion)
//
// IndexMetadata as the transport protocol carries it: inside a cluster
// state (a publication, a cluster state response), never alone. The
// model is es-codec's IndexMetadata, the one the persisted cluster state
// loads into, so what this node holds and what it sends are the same
// object.
//
// What the model does not hold is refused in both directions, never
// dropped: custom index metadata, inference fields, a resharding, field
// ranges other than UNKNOWN, null settings. The mapping travels in full
// (writeTo(out, mappingsAsHash=false)) or as its SHA-256 alone, when the
// project writes its mappings once ahead of its indices
// (ProjectMetadata.writeTo). Compressed bytes come from this node's
// deflate encoder (DIVERGENCES D-0005): a receiver decompresses them and
// checks nothing else, the SHA-256 being of the uncompressed source.
//
// Maps Elasticsearch keeps as ImmutableOpenMaps (aliases, rollover infos)
// iterate in the order of a per-JVM hash; here they are written by name.

use std::collections::BTreeMap;

use es_codec::index_metadata::{
    compress, mapping_sha256, AliasMetadata, ConditionValue, IndexMetadata, IndexMetadataStats, IndexState, RolloverInfo,
    SettingValue,
};
use es_codec::stream::{Generic, Result, StreamError, StreamIn, StreamOut};

use crate::version::TransportVersion;

fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(StreamError(message.into()))
}

fn index_created_transport_version() -> TransportVersion {
    TransportVersion::from_name("index_created_transport_version")
}

fn index_resharding_metadata() -> TransportVersion {
    TransportVersion::from_name("index_resharding_metadata")
}

/// IndexMetadata.writeTo(out, mappingsAsHash)
pub fn write_index_metadata(md: &IndexMetadata, out: &mut StreamOut, version: TransportVersion, mappings_as_hash: bool) -> Result<()> {
    out.write_string(&md.name);
    out.write_long(md.version);
    if version.supports(index_created_transport_version()) {
        let id: i32 = match md.transport_version.parse() {
            Ok(id) => id,
            Err(_) => return err(format!("index [{}] has the transport version [{}], not an id", md.name, md.transport_version)),
        };
        out.write_vint(id);
    }
    out.write_vlong(md.mapping_version);
    out.write_vlong(md.settings_version);
    out.write_vlong(md.aliases_version);
    out.write_int(md.routing_num_shards);
    // State.id: OPEN 0, CLOSE 1
    out.write_byte(match md.state {
        IndexState::Open => 0,
        IndexState::Close => 1,
    });
    write_settings(&md.settings, out);
    out.write_vint(md.primary_terms.len() as i32);
    for t in &md.primary_terms {
        out.write_vlong(*t);
    }
    match &md.mapping {
        None => out.write_vint(0),
        Some(source) => {
            out.write_vint(1);
            if mappings_as_hash {
                out.write_string(&mapping_sha256(source));
            } else {
                write_mapping(source, out)?;
            }
        }
    }
    // the inference fields
    out.write_vint(0);
    out.write_vint(md.aliases.len() as i32);
    for (name, alias) in &md.aliases {
        write_alias(name, alias, out);
    }
    // the custom index metadata
    out.write_vint(0);
    out.write_vint(md.in_sync_allocations.len() as i32);
    for (shard, ids) in &md.in_sync_allocations {
        out.write_vint(*shard);
        out.write_string_collection(ids);
    }
    out.write_vint(md.rollover_infos.len() as i32);
    for info in md.rollover_infos.values() {
        write_rollover_info(info, out, version)?;
    }
    out.write_vint(md.mappings_updated_version);
    out.write_bool(md.system);
    // the timestamp range: UNKNOWN
    out.write_byte(WIRE_TYPE_UNKNOWN);
    match &md.stats {
        None => out.write_bool(false),
        Some(stats) => {
            out.write_bool(true);
            write_stats(stats, out, version);
        }
    }
    match md.write_load_forecast {
        None => out.write_bool(false),
        Some(f) => {
            out.write_bool(true);
            out.write_double(f);
        }
    }
    out.write_optional_long(md.shard_size_forecast);
    // the event.ingested range: UNKNOWN
    out.write_byte(WIRE_TYPE_UNKNOWN);
    if version.supports(index_resharding_metadata()) {
        out.write_bool(false);
    }
    Ok(())
}

/// IndexMetadata.readFrom(in, mappingLookup): with a lookup (the mappings
/// a project sent ahead, by SHA-256) the stream holds the mapping's hash.
pub fn read_index_metadata(
    input: &mut StreamIn<'_>,
    version: TransportVersion,
    mapping_lookup: Option<&BTreeMap<String, Vec<u8>>>,
) -> Result<IndexMetadata> {
    let name = input.read_string()?;
    let md_version = input.read_long()?;
    let transport_version = if version.supports(index_created_transport_version()) { input.read_vint()? } else { 0 };
    let mapping_version = input.read_vlong()?;
    let settings_version = input.read_vlong()?;
    let aliases_version = input.read_vlong()?;
    let routing_num_shards = input.read_int()?;
    let state = match input.read_byte()? {
        0 => IndexState::Open,
        1 => IndexState::Close,
        id => return err(format!("No state match for id [{id}]")),
    };
    let settings = read_settings(input, &name)?;
    let n = input.read_count()?;
    let mut primary_terms = Vec::with_capacity(n);
    for _ in 0..n {
        primary_terms.push(input.read_vlong()?);
    }
    let mapping = match input.read_vint()? {
        0 => None,
        1 => match mapping_lookup {
            Some(lookup) => {
                let hash = input.read_string()?;
                match lookup.get(&hash) {
                    Some(source) => Some(source.clone()),
                    None => return err(format!("failed to find mapping [{hash}] for [{name}]")),
                }
            }
            None => Some(read_mapping(input)?),
        },
        n => return err(format!("index [{name}] has [{n}] mappings")),
    };
    if input.read_vint()? != 0 {
        return err(format!("index [{name}] has inference fields, which are not supported yet"));
    }
    let n = input.read_count()?;
    let mut aliases = BTreeMap::new();
    for _ in 0..n {
        let (alias, md) = read_alias(input)?;
        aliases.insert(alias, md);
    }
    if input.read_vint()? != 0 {
        return err(format!("index [{name}] has custom metadata, which is not supported yet"));
    }
    let n = input.read_count()?;
    let mut in_sync_allocations = BTreeMap::new();
    for _ in 0..n {
        let shard = input.read_vint()?;
        in_sync_allocations.insert(shard, input.read_string_collection()?);
    }
    let n = input.read_count()?;
    let mut rollover_infos = BTreeMap::new();
    for _ in 0..n {
        let info = read_rollover_info(input, version)?;
        rollover_infos.insert(info.alias.clone(), info);
    }
    let mappings_updated_version = input.read_vint()?;
    let system = input.read_bool()?;
    read_field_range(input, &name, "timestamp")?;
    let stats = if input.read_bool()? { Some(read_stats(input, version)?) } else { None };
    let write_load_forecast = if input.read_bool()? { Some(input.read_double()?) } else { None };
    let shard_size_forecast = input.read_optional_long()?;
    read_field_range(input, &name, "event.ingested")?;
    if version.supports(index_resharding_metadata()) && input.read_bool()? {
        return err(format!("index [{name}] is being resharded, which is not supported yet"));
    }
    Ok(IndexMetadata {
        name,
        version: md_version,
        transport_version: transport_version.to_string(),
        mapping_version,
        settings_version,
        aliases_version,
        routing_num_shards,
        state,
        settings,
        mapping,
        aliases,
        primary_terms,
        in_sync_allocations,
        mappings_updated_version,
        system,
        rollover_infos,
        stats,
        write_load_forecast,
        shard_size_forecast,
    })
}

/// MappingMetadata.writeTo: the type, the compressed source, whether
/// routing is required
pub fn write_mapping(source: &[u8], out: &mut StreamOut) -> Result<()> {
    out.write_string(mapping_type(source)?);
    write_compressed(source, out);
    out.write_bool(routing_required(source)?);
    Ok(())
}

/// new MappingMetadata(StreamInput): the uncompressed source
pub fn read_mapping(input: &mut StreamIn<'_>) -> Result<Vec<u8>> {
    let _type = input.read_string()?;
    let source = read_compressed(input)?;
    let _routing_required = input.read_bool()?;
    Ok(source)
}

/// Settings.writeTo: each setting's key and value as writeGenericValue
/// writes a string or a list of strings.
pub fn write_settings(settings: &BTreeMap<String, SettingValue>, out: &mut StreamOut) {
    out.write_vint(settings.len() as i32);
    for (key, value) in settings {
        out.write_string(key);
        match value {
            SettingValue::Str(s) => out.write_generic(&Generic::String(s.clone())),
            SettingValue::List(l) => out.write_generic(&Generic::List(l.iter().map(|s| Generic::String(s.clone())).collect())),
        }
    }
}

/// Settings.readSettingsFromStream: a list value as a list, any other
/// value as its toString. A null value is refused: this node's settings
/// model has none.
pub fn read_settings(input: &mut StreamIn<'_>, owner: &str) -> Result<BTreeMap<String, SettingValue>> {
    let mut settings = BTreeMap::new();
    for (key, value) in read_settings_with_nulls(input)? {
        match value {
            Some(value) => {
                settings.insert(key, value);
            }
            None => return err(format!("[{owner}] has the null setting [{key}], which is not supported yet")),
        }
    }
    Ok(settings)
}

/// Settings.readSettingsFromStream keeping null values (None), as the
/// settings of an update request carry them: a null resets the setting
pub fn read_settings_with_nulls(input: &mut StreamIn<'_>) -> Result<BTreeMap<String, Option<SettingValue>>> {
    let n = input.read_count()?;
    let mut settings = BTreeMap::new();
    for _ in 0..n {
        let key = input.read_string()?;
        let value = match input.read_generic()? {
            Generic::Null => None,
            Generic::List(items) => Some(SettingValue::List(items.iter().map(generic_to_string).collect::<Result<_>>()?)),
            other => Some(SettingValue::Str(generic_to_string(&other)?)),
        };
        settings.insert(key, value);
    }
    Ok(settings)
}

/// Settings.writeTo of settings that may hold null values
pub fn write_settings_with_nulls(settings: &BTreeMap<String, Option<SettingValue>>, out: &mut StreamOut) {
    out.write_vint(settings.len() as i32);
    for (key, value) in settings {
        out.write_string(key);
        match value {
            None => out.write_generic(&Generic::Null),
            Some(SettingValue::Str(s)) => out.write_generic(&Generic::String(s.clone())),
            Some(SettingValue::List(l)) => out.write_generic(&Generic::List(l.iter().map(|s| Generic::String(s.clone())).collect())),
        }
    }
}

/// Object.toString of a scalar generic value
fn generic_to_string(v: &Generic) -> Result<String> {
    Ok(match v {
        Generic::String(s) => s.clone(),
        Generic::Int(i) => i.to_string(),
        Generic::Long(l) => l.to_string(),
        Generic::Bool(b) => b.to_string(),
        other => return err(format!("a setting value of the generic type of [{other:?}] is not supported yet")),
    })
}

/// CompressedXContent.writeTo: the SHA-256 of the uncompressed source,
/// then the compressed bytes.
fn write_compressed(source: &[u8], out: &mut StreamOut) {
    out.write_string(&mapping_sha256(source));
    out.write_byte_array(&compress(source));
}

/// CompressedXContent.readCompressedString, uncompressed.
pub(crate) fn read_compressed(input: &mut StreamIn<'_>) -> Result<Vec<u8>> {
    let _sha256 = input.read_string()?;
    let bytes = input.read_byte_array()?;
    if bytes.starts_with(es_codec::cluster_state::DEFLATE_HEADER) {
        es_codec::cluster_state::uncompress(&bytes).map_err(|e| StreamError(format!("can't uncompress a compressed source: {e}")))
    } else {
        // CompressedXContent keeps uncompressed bytes as they are
        Ok(bytes)
    }
}

/// MappingMetadata.type: the one key of the mapping source
fn mapping_type(source: &[u8]) -> Result<&'static str> {
    let v: serde_json::Value = serde_json::from_slice(source).map_err(|e| StreamError(format!("a mapping that is not JSON: {e}")))?;
    match v.as_object().and_then(|o| o.keys().next()) {
        Some(k) if k == "_doc" => Ok("_doc"),
        Some(k) => err(format!("a mapping of the type [{k}] is not supported yet")),
        None => err("an empty mapping source"),
    }
}

/// MappingMetadata's routingRequired: `_routing.required` of the type
fn routing_required(source: &[u8]) -> Result<bool> {
    let v: serde_json::Value = serde_json::from_slice(source).map_err(|e| StreamError(format!("a mapping that is not JSON: {e}")))?;
    let routing = v.get("_doc").and_then(|d| d.get("_routing")).and_then(|r| r.get("required"));
    Ok(match routing {
        None => false,
        Some(serde_json::Value::Bool(b)) => *b,
        // XContentMapValues.nodeBooleanValue
        Some(serde_json::Value::String(s)) => match s.as_str() {
            "true" => true,
            "false" => false,
            other => return err(format!("Failed to parse value [{other}] as only [true] or [false] are allowed.")),
        },
        Some(other) => return err(format!("Failed to parse value [{other}] as only [true] or [false] are allowed.")),
    })
}

/// AliasMetadata.writeTo
pub(crate) fn write_alias(name: &str, alias: &AliasMetadata, out: &mut StreamOut) {
    out.write_string(name);
    match &alias.filter {
        Some(filter) => {
            out.write_bool(true);
            write_compressed(filter, out);
        }
        None => out.write_bool(false),
    }
    out.write_optional_string(alias.index_routing.as_deref());
    out.write_optional_string(alias.search_routing.as_deref());
    out.write_optional_bool(alias.write_index);
    out.write_optional_bool(alias.is_hidden);
}

/// new AliasMetadata(StreamInput)
pub(crate) fn read_alias(input: &mut StreamIn<'_>) -> Result<(String, AliasMetadata)> {
    let name = input.read_string()?;
    let filter = if input.read_bool()? { Some(read_compressed(input)?) } else { None };
    let index_routing = input.read_optional_string()?;
    let search_routing = input.read_optional_string()?;
    let write_index = input.read_optional_bool()?;
    let is_hidden = input.read_optional_bool()?;
    Ok((name, AliasMetadata { filter, index_routing, search_routing, write_index, is_hidden }))
}

/// TimeUnit ordinals and the nanoseconds of each
const TIME_UNIT_NANOS: [i128; 7] = [1, 1_000, 1_000_000, 1_000_000_000, 60_000_000_000, 3_600_000_000_000, 86_400_000_000_000];
const TIME_UNIT_SUFFIXES: [&str; 7] = ["nanos", "micros", "ms", "s", "m", "h", "d"];

/// ByteSizeUnit ordinals: BYTES, KB, MB, GB, TB, PB
const BYTE_UNIT_SUFFIXES: [&str; 6] = ["b", "kb", "mb", "gb", "tb", "pb"];

fn byte_unit_bytes(ordinal: usize) -> i64 {
    1i64 << (10 * ordinal)
}

/// TimeValue.parseTimeValue of a string representation this node wrote:
/// the duration and its unit's ordinal.
fn parse_time_rep(s: &str) -> Result<(i64, u8)> {
    for (i, suffix) in TIME_UNIT_SUFFIXES.iter().enumerate().rev() {
        if let Some(n) = s.strip_suffix(suffix) {
            if let Ok(d) = n.parse::<i64>() {
                // "ms" also ends with "s", "nanos" with "s": an exact
                // number before the suffix decides
                return Ok((d, i as u8));
            }
        }
    }
    // a negative duration in milliseconds is written without a unit
    match s.parse::<i64>() {
        Ok(d) => Ok((d, 2)),
        Err(_) => err(format!("a rollover condition age [{s}] this node can't read back")),
    }
}

/// ByteSizeValue.parseBytesSizeValue of a getStringRep: the size in bytes
/// and the desired unit's ordinal.
fn parse_size_rep(s: &str) -> Result<(i64, usize)> {
    for (i, suffix) in BYTE_UNIT_SUFFIXES.iter().enumerate().rev() {
        if let Some(n) = s.strip_suffix(suffix) {
            if let Ok(d) = n.parse::<i64>() {
                return match d.checked_mul(byte_unit_bytes(i)) {
                    Some(bytes) => Ok((bytes, i)),
                    None => err(format!("a rollover condition size [{s}] beyond a long")),
                };
            }
        }
    }
    match s.parse::<i64>() {
        Ok(d) if d <= 0 => Ok((d, 0)),
        _ => err(format!("a rollover condition size [{s}] this node can't read back")),
    }
}

/// ByteSizeValue.getStringRep
fn size_rep(bytes: i64, unit: usize) -> String {
    if bytes <= 0 {
        return bytes.to_string();
    }
    let per = byte_unit_bytes(unit);
    if bytes % per == 0 {
        format!("{}{}", bytes / per, BYTE_UNIT_SUFFIXES[unit])
    } else {
        format!("{bytes}b")
    }
}

fn byte_size_value_always_uses_bytes() -> TransportVersion {
    TransportVersion::from_name("byte_size_value_always_uses_bytes")
}

/// ByteSizeValue.writeTo: the size in bytes (in its desired unit before
/// byte_size_value_always_uses_bytes), then the unit's ordinal
pub fn write_byte_size_value(out: &mut StreamOut, bytes: i64, unit: usize, version: TransportVersion) {
    if version.supports(byte_size_value_always_uses_bytes()) {
        out.write_zlong(bytes);
    } else {
        out.write_zlong(bytes / byte_unit_bytes(unit));
    }
    out.write_vint(unit as i32);
}

/// RolloverInfo.writeTo: the alias, the time, the met conditions as named
/// writeables.
fn write_rollover_info(info: &RolloverInfo, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    out.write_string(&info.alias);
    out.write_vlong(info.time);
    out.write_vint(info.met_conditions.len() as i32);
    for (name, value) in &info.met_conditions {
        out.write_string(name);
        let text = |v: &ConditionValue| -> Result<String> {
            match v {
                ConditionValue::Text(t) => Ok(t.clone()),
                ConditionValue::Long(l) => err(format!("the rollover condition [{name}] holds the number [{l}], not a string")),
            }
        };
        let long = |v: &ConditionValue| -> Result<i64> {
            match v {
                ConditionValue::Long(l) => Ok(*l),
                ConditionValue::Text(t) => err(format!("the rollover condition [{name}] holds the string [{t}], not a number")),
            }
        };
        match name.as_str() {
            // the age as milliseconds
            "max_age" => {
                let (d, unit) = parse_time_rep(&text(value)?)?;
                out.write_long((d as i128 * TIME_UNIT_NANOS[unit as usize] / 1_000_000) as i64);
            }
            "min_age" => {
                let (d, unit) = parse_time_rep(&text(value)?)?;
                out.write_zlong(d);
                out.write_byte(unit);
            }
            "max_docs" | "max_primary_shard_docs" | "min_docs" | "min_primary_shard_docs" => out.write_long(long(value)?),
            // the size in bytes
            "max_size" | "max_primary_shard_size" => out.write_vlong(parse_size_rep(&text(value)?)?.0),
            // ByteSizeValue.writeTo
            "min_size" | "min_primary_shard_size" => {
                let (bytes, unit) = parse_size_rep(&text(value)?)?;
                write_byte_size_value(out, bytes, unit, version);
            }
            other => return err(format!("unknown rollover condition [{other}]")),
        }
    }
    Ok(())
}

/// new RolloverInfo(StreamInput): each condition as its toXContent would
/// render the value read (getStringRep of a TimeValue or ByteSizeValue).
fn read_rollover_info(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<RolloverInfo> {
    let alias = input.read_string()?;
    let time = input.read_vlong()?;
    let n = input.read_count()?;
    let mut met_conditions = Vec::with_capacity(n);
    for _ in 0..n {
        let name = input.read_string()?;
        let value = match name.as_str() {
            // TimeValue.timeValueMillis
            "max_age" => {
                let ms = input.read_long()?;
                ConditionValue::Text(if ms < 0 { ms.to_string() } else { format!("{ms}ms") })
            }
            "min_age" => {
                let d = input.read_zlong()?;
                let unit = input.read_byte()? as usize;
                if unit >= TIME_UNIT_SUFFIXES.len() {
                    return err(format!("Index {unit} out of bounds for length 7"));
                }
                ConditionValue::Text(if d < 0 && unit == 2 { d.to_string() } else { format!("{d}{}", TIME_UNIT_SUFFIXES[unit]) })
            }
            "max_docs" | "max_primary_shard_docs" | "min_docs" | "min_primary_shard_docs" => ConditionValue::Long(input.read_long()?),
            // ByteSizeValue.ofBytes
            "max_size" | "max_primary_shard_size" => ConditionValue::Text(size_rep(input.read_vlong()?, 0)),
            "min_size" | "min_primary_shard_size" => {
                let size = input.read_zlong()?;
                let unit = input.read_vint()?;
                if !(0..6).contains(&unit) {
                    return err(format!("No byte size unit found for id [{unit}]"));
                }
                let unit = unit as usize;
                let bytes = if version.supports(byte_size_value_always_uses_bytes()) {
                    size
                } else {
                    match size.checked_mul(byte_unit_bytes(unit)) {
                        Some(b) => b,
                        None => return err(format!("Values greater than {} bytes are not supported: {size}{}", i64::MAX, BYTE_UNIT_SUFFIXES[unit])),
                    }
                };
                ConditionValue::Text(size_rep(bytes, unit))
            }
            other => return err(format!("Unknown NamedWriteable [org.elasticsearch.action.admin.indices.rollover.Condition][{other}]")),
        };
        met_conditions.push((name, value));
    }
    Ok(RolloverInfo { alias, met_conditions, time })
}

fn index_metadata_includes_recent_write_load() -> TransportVersion {
    TransportVersion::from_name("index_metadata_includes_recent_write_load")
}

fn index_stats_and_metadata_include_peak_write_load() -> TransportVersion {
    TransportVersion::from_name("index_stats_and_metadata_include_peak_write_load")
}

/// IndexMetadataStats.writeTo: IndexWriteLoad, then AverageShardSize
fn write_stats(stats: &IndexMetadataStats, out: &mut StreamOut, version: TransportVersion) {
    let doubles = |out: &mut StreamOut, values: &[f64]| {
        out.write_vint(values.len() as i32);
        for v in values {
            out.write_double(*v);
        }
    };
    doubles(out, &stats.loads);
    out.write_vint(stats.uptimes.len() as i32);
    for u in &stats.uptimes {
        out.write_long(*u);
    }
    if version.supports(index_metadata_includes_recent_write_load()) {
        doubles(out, &stats.recent_loads);
    }
    if version.supports(index_stats_and_metadata_include_peak_write_load()) {
        doubles(out, &stats.peak_loads);
    }
    out.write_long(stats.total_size_in_bytes);
    out.write_int(stats.shard_count);
}

/// new IndexMetadataStats(StreamInput): a load a version does not carry is
/// unknown (-1), as IndexWriteLoad's constructor fills it.
fn read_stats(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<IndexMetadataStats> {
    fn doubles(input: &mut StreamIn<'_>) -> Result<Vec<f64>> {
        let n = input.read_count()?;
        (0..n).map(|_| input.read_double()).collect()
    }
    let loads = doubles(input)?;
    let n = input.read_count()?;
    let uptimes = (0..n).map(|_| input.read_long()).collect::<Result<Vec<i64>>>()?;
    let recent_loads =
        if version.supports(index_metadata_includes_recent_write_load()) { doubles(input)? } else { vec![-1.0; uptimes.len()] };
    let peak_loads =
        if version.supports(index_stats_and_metadata_include_peak_write_load()) { doubles(input)? } else { vec![-1.0; uptimes.len()] };
    let total_size_in_bytes = input.read_long()?;
    let shard_count = input.read_int()?;
    Ok(IndexMetadataStats { loads, uptimes, recent_loads, peak_loads, total_size_in_bytes, shard_count })
}

/// IndexLongFieldRange wire types
const WIRE_TYPE_OTHER: u8 = 0;
const WIRE_TYPE_NO_SHARDS: u8 = 1;
const WIRE_TYPE_UNKNOWN: u8 = 2;
const WIRE_TYPE_EMPTY: u8 = 3;

/// IndexLongFieldRange.readFrom: only UNKNOWN is a range this node holds.
fn read_field_range(input: &mut StreamIn<'_>, index: &str, field: &str) -> Result<()> {
    match input.read_byte()? {
        WIRE_TYPE_UNKNOWN => Ok(()),
        WIRE_TYPE_NO_SHARDS | WIRE_TYPE_EMPTY | WIRE_TYPE_OTHER => {
            err(format!("index [{index}] has a known [{field}] range, which is not supported yet"))
        }
        t => err(format!("type [{t}] not known")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> IndexMetadata {
        let mut settings = BTreeMap::new();
        settings.insert("index.number_of_shards".to_string(), SettingValue::Str("2".into()));
        settings.insert("index.uuid".to_string(), SettingValue::Str("abc".into()));
        settings.insert("index.routing.allocation.include._tier_preference".to_string(), SettingValue::List(vec!["data_content".into()]));
        let mut aliases = BTreeMap::new();
        aliases.insert(
            "a1".to_string(),
            AliasMetadata {
                filter: Some(br#"{"term":{"f":"x"}}"#.to_vec()),
                index_routing: Some("1".into()),
                search_routing: Some("1,2".into()),
                write_index: Some(true),
                is_hidden: None,
            },
        );
        aliases.insert("a2".to_string(), AliasMetadata::default());
        let mut rollover_infos = BTreeMap::new();
        rollover_infos.insert(
            "a1".to_string(),
            RolloverInfo {
                alias: "a1".into(),
                met_conditions: vec![
                    ("max_age".into(), ConditionValue::Text("7d".into())),
                    ("max_docs".into(), ConditionValue::Long(3)),
                    ("min_size".into(), ConditionValue::Text("2gb".into())),
                    ("max_primary_shard_size".into(), ConditionValue::Text("1kb".into())),
                    ("min_age".into(), ConditionValue::Text("3h".into())),
                ],
                time: 1_700_000_000_000,
            },
        );
        let mut in_sync_allocations = BTreeMap::new();
        in_sync_allocations.insert(0, vec!["id0".to_string()]);
        in_sync_allocations.insert(1, vec!["id1".to_string(), "id2".to_string()]);
        IndexMetadata {
            name: "zz-i".into(),
            version: 7,
            transport_version: "9610006".into(),
            mapping_version: 2,
            settings_version: 3,
            aliases_version: 4,
            routing_num_shards: 1024,
            state: IndexState::Open,
            settings,
            mapping: Some(br#"{"_doc":{"_routing":{"required":true},"properties":{"f":{"type":"keyword"}}}}"#.to_vec()),
            aliases,
            primary_terms: vec![1, 2],
            in_sync_allocations,
            mappings_updated_version: 9_127_000,
            system: false,
            rollover_infos,
            stats: Some(IndexMetadataStats {
                loads: vec![0.5, 1.5],
                uptimes: vec![10, 20],
                recent_loads: vec![0.25, -1.0],
                peak_loads: vec![2.0, 3.0],
                total_size_in_bytes: 4096,
                shard_count: 2,
            }),
            write_load_forecast: Some(0.75),
            shard_size_forecast: Some(1234),
        }
    }

    #[test]
    fn index_metadata_round_trips() {
        let version = TransportVersion::current();
        let md = sample();
        let mut out = StreamOut::new();
        write_index_metadata(&md, &mut out, version, false).unwrap();
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        let back = read_index_metadata(&mut input, version, None).unwrap();
        assert_eq!(input.remaining(), 0);
        // the conditions read back as the receiving node renders them: an
        // age sent as milliseconds, a maximum size sent as bytes
        let mut expected = md.clone();
        let info = expected.rollover_infos.get_mut("a1").unwrap();
        info.met_conditions[0].1 = ConditionValue::Text("604800000ms".into());
        info.met_conditions[3].1 = ConditionValue::Text("1024b".into());
        assert_eq!(back, expected);
        // written again, the same bytes
        let mut again = StreamOut::new();
        write_index_metadata(&back, &mut again, version, false).unwrap();
        let mut first = StreamOut::new();
        write_index_metadata(&expected, &mut first, version, false).unwrap();
        assert_eq!(again.into_bytes(), first.into_bytes());
    }

    #[test]
    fn condition_representations_parse_as_written() {
        assert_eq!(parse_time_rep("5ms").unwrap(), (5, 2));
        assert_eq!(parse_time_rep("10m").unwrap(), (10, 4));
        assert_eq!(parse_time_rep("5nanos").unwrap(), (5, 0));
        assert_eq!(parse_time_rep("7micros").unwrap(), (7, 1));
        assert_eq!(parse_time_rep("-1").unwrap(), (-1, 2));
        assert_eq!(parse_size_rep("2gb").unwrap(), (2 << 30, 3));
        assert_eq!(parse_size_rep("1536b").unwrap(), (1536, 0));
        assert_eq!(parse_size_rep("0").unwrap(), (0, 0));
        assert_eq!(size_rep(1536, 1), "1536b");
        assert_eq!(size_rep(2048, 1), "2kb");
        assert_eq!(size_rep(0, 3), "0");
    }

    #[test]
    fn unsupported_content_is_refused() {
        let version = TransportVersion::current();
        let mut out = StreamOut::new();
        write_index_metadata(&sample(), &mut out, version, true).unwrap();
        let mut bytes = out.into_bytes();
        // the event.ingested range is the byte before the resharding's
        // absent marker, the last one: make it NO_SHARDS
        let n = bytes.len();
        assert_eq!(bytes[n - 2], WIRE_TYPE_UNKNOWN);
        bytes[n - 2] = WIRE_TYPE_NO_SHARDS;
        let source = sample().mapping.unwrap();
        let lookup = BTreeMap::from([(mapping_sha256(&source), source)]);
        let e = read_index_metadata(&mut StreamIn::new(&bytes), version, Some(&lookup)).unwrap_err();
        assert!(e.0.contains("known [event.ingested] range"), "{}", e.0);
    }
}
