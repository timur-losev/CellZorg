// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   cluster/metadata/DataStreamMetadata.java (StreamInput constructor,
//     writeTo)
//   cluster/metadata/DataStream.java (read, writeTo, readName, readIndices)
//   cluster/metadata/DataStreamAlias.java (StreamInput constructor, writeTo)
//   cluster/metadata/DataStreamLifecycle.java (StreamInput constructor,
//     writeTo, DownsamplingRound)
//   cluster/metadata/DataStreamOptions.java, DataStreamFailureStore.java
//   cluster/metadata/DataStreamAutoShardingEvent.java
//   index/IndexMode.java (the constants' order: their ordinals)
//
// The data_stream project custom as the transport protocol carries it:
// the data streams and the data stream aliases, each by name.

use std::collections::BTreeMap;

use es_codec::index_metadata::{compress, mapping_sha256, SettingValue};
use es_codec::stream::{Generic, Result, StreamError, StreamIn, StreamOut};
use es_index::lifecycle_template::{DownsamplingRound, SamplingMethod};
use es_index::rollover::TimeValue;
use serde_json::Value;

use crate::index_metadata::{read_settings, write_settings};
use crate::routing_table::Index;
use crate::template_metadata::{generic_json, meta_generic, read_time_value, write_time_value, LifecycleType};
use crate::version::TransportVersion;

fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(StreamError(message.into()))
}

fn supports(version: TransportVersion, name: &str) -> bool {
    version.supports(TransportVersion::from_name(name))
}

/// DataStream.TIMESTAMP_FIELD_NAME, still written after the name
const TIMESTAMP_FIELD_NAME: &str = "@timestamp";

/// IndexMode's constants in declaration order: the ordinal of each
pub const INDEX_MODES: [&str; 8] =
    ["standard", "time_series", "logsdb", "lookup", "columnar", "logsdb_columnar", "vectordb_document", "vectordb_columnar"];

/// DataStreamLifecycle (a data stream's or its failure store's)
#[derive(Debug, Clone, PartialEq)]
pub struct Lifecycle {
    pub enabled: bool,
    pub data_retention: Option<TimeValue>,
    pub downsampling: Option<Vec<DownsamplingRound>>,
    pub downsampling_method: Option<SamplingMethod>,
    pub frozen_after: Option<TimeValue>,
}

/// DataStreamAutoShardingEvent
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoShardingEvent {
    pub trigger_index_name: String,
    pub target_number_of_shards: i32,
    pub timestamp_millis: i64,
}

/// DataStreamFailureStore
#[derive(Debug, Clone, PartialEq)]
pub struct FailureStore {
    pub enabled: Option<bool>,
    pub lifecycle: Option<Lifecycle>,
}

/// DataStream
#[derive(Debug, Clone, PartialEq)]
pub struct DataStream {
    pub name: String,
    pub indices: Vec<Index>,
    pub generation: i64,
    /// `_meta`, a HashMap read from XContent
    pub metadata: Option<Value>,
    pub hidden: bool,
    pub replicated: bool,
    pub system: bool,
    pub allow_custom_routing: bool,
    /// an IndexMode's name, None for none
    pub index_mode: Option<String>,
    pub lifecycle: Option<Lifecycle>,
    pub failure_indices: Vec<Index>,
    pub rollover_on_write: bool,
    pub auto_sharding: Option<AutoShardingEvent>,
    pub failure_rollover_on_write: bool,
    pub failure_auto_sharding: Option<AutoShardingEvent>,
    /// DataStreamOptions' failure store (None: empty options)
    pub failure_store: Option<FailureStore>,
    pub settings: BTreeMap<String, SettingValue>,
    /// CompressedXContent: the uncompressed source and the compressed bytes
    pub mappings: Vec<u8>,
    pub mappings_compressed: Vec<u8>,
}

/// DataStreamAlias
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataStreamAlias {
    pub name: String,
    pub data_streams: Vec<String>,
    pub write_data_stream: Option<String>,
    /// each data stream's filter: (data stream, uncompressed source)
    pub filters: Vec<(String, Vec<u8>)>,
}

fn require_modern(version: TransportVersion) -> Result<()> {
    for name in [
        "introduce_lifecycle_template",
        "introduce_failures_lifecycle",
        "add_sample_method_downsample_dlm",
        "settings_in_data_streams",
        "mappings_in_data_streams",
    ] {
        if !supports(version, name) {
            return err(format!("data streams for transport version [{version}] are not supported yet"));
        }
    }
    Ok(())
}

fn write_optional_time_value(t: &Option<TimeValue>, out: &mut StreamOut) {
    match t {
        Some(t) => {
            out.write_bool(true);
            write_time_value(t, out);
        }
        None => out.write_bool(false),
    }
}

fn read_optional_time_value(input: &mut StreamIn<'_>) -> Result<Option<TimeValue>> {
    if input.read_bool()? {
        Ok(Some(read_time_value(input)?))
    } else {
        Ok(None)
    }
}

/// DataStreamLifecycle.writeTo
fn write_lifecycle(l: &Lifecycle, kind: LifecycleType, out: &mut StreamOut, version: TransportVersion) {
    write_optional_time_value(&l.data_retention, out);
    match &l.downsampling {
        Some(rounds) => {
            out.write_bool(true);
            out.write_vint(rounds.len() as i32);
            for r in rounds {
                write_time_value(&r.after, out);
                out.write_string(&r.fixed_interval);
            }
        }
        None => out.write_bool(false),
    }
    out.write_bool(l.enabled);
    out.write_vint(kind as i32);
    match l.downsampling_method {
        Some(m) => {
            out.write_bool(true);
            out.write_byte(match m {
                SamplingMethod::Aggregate => 0,
                SamplingMethod::LastValue => 1,
            });
        }
        None => out.write_bool(false),
    }
    // the searchable snapshots feature flag is off, as in a release build
    if supports(version, "dlm_frozen_tier_ga") {
        write_optional_time_value(&l.frozen_after, out);
    }
}

/// new DataStreamLifecycle(StreamInput)
fn read_lifecycle(input: &mut StreamIn<'_>, kind: LifecycleType, version: TransportVersion) -> Result<Lifecycle> {
    let data_retention = read_optional_time_value(input)?;
    let downsampling = if input.read_bool()? {
        let n = input.read_count()?;
        let mut rounds = Vec::with_capacity(n);
        for _ in 0..n {
            let after = read_time_value(input)?;
            let fixed_interval = input.read_string()?;
            rounds.push(DownsamplingRound::new(after, fixed_interval).map_err(|e| StreamError(e.reason.clone()))?);
        }
        Some(rounds)
    } else {
        None
    };
    let enabled = input.read_bool()?;
    let read_kind = match input.read_vint()? {
        0 => LifecycleType::Data,
        1 => LifecycleType::Failures,
        other => return err(format!("unknown lifecycle type ordinal [{other}]")),
    };
    if read_kind != kind {
        return err(format!("a lifecycle of type [{read_kind:?}] where one of type [{kind:?}] belongs"));
    }
    let downsampling_method = if input.read_bool()? {
        Some(match input.read_byte()? {
            0 => SamplingMethod::Aggregate,
            1 => SamplingMethod::LastValue,
            id => return err(format!("Sampling method id [{id}] is not one of the accepted ids [0, 1].")),
        })
    } else {
        None
    };
    let frozen_after = if supports(version, "dlm_frozen_tier_ga") { read_optional_time_value(input)? } else { None };
    Ok(Lifecycle { enabled, data_retention, downsampling, downsampling_method, frozen_after })
}

fn write_auto_sharding(e: &Option<AutoShardingEvent>, out: &mut StreamOut) {
    match e {
        Some(e) => {
            out.write_bool(true);
            out.write_string(&e.trigger_index_name);
            out.write_vint(e.target_number_of_shards);
            out.write_vlong(e.timestamp_millis);
        }
        None => out.write_bool(false),
    }
}

fn read_auto_sharding(input: &mut StreamIn<'_>) -> Result<Option<AutoShardingEvent>> {
    if !input.read_bool()? {
        return Ok(None);
    }
    Ok(Some(AutoShardingEvent {
        trigger_index_name: input.read_string()?,
        target_number_of_shards: input.read_vint()?,
        timestamp_millis: input.read_vlong()?,
    }))
}

fn write_indices(indices: &[Index], out: &mut StreamOut) {
    out.write_vint(indices.len() as i32);
    for i in indices {
        i.write(out);
    }
}

fn read_indices(input: &mut StreamIn<'_>) -> Result<Vec<Index>> {
    let n = input.read_count()?;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        out.push(Index::read(input)?);
    }
    Ok(out)
}

/// CompressedXContent.writeTo
fn write_compressed(source: &[u8], compressed: &[u8], out: &mut StreamOut) {
    out.write_string(&mapping_sha256(source));
    out.write_byte_array(compressed);
}

/// CompressedXContent.readCompressedString: (uncompressed, as received)
fn read_compressed(input: &mut StreamIn<'_>) -> Result<(Vec<u8>, Vec<u8>)> {
    let _sha256 = input.read_string()?;
    let bytes = input.read_byte_array()?;
    if bytes.starts_with(es_codec::cluster_state::DEFLATE_HEADER) {
        let source = es_codec::cluster_state::uncompress(&bytes).map_err(|e| StreamError(format!("can't uncompress a compressed source: {e}")))?;
        Ok((source, bytes))
    } else {
        Ok((bytes.clone(), bytes))
    }
}

/// DataStreamMetadata.writeTo: the data streams, then the aliases
pub fn write_data_streams(streams: &[DataStream], aliases: &[DataStreamAlias], out: &mut StreamOut, version: TransportVersion) -> Result<()> {
    require_modern(version)?;
    out.write_vint(streams.len() as i32);
    for ds in streams {
        out.write_string(&ds.name);
        // DataStream.writeTo
        out.write_string(&ds.name);
        out.write_string(TIMESTAMP_FIELD_NAME);
        write_indices(&ds.indices, out);
        out.write_vlong(ds.generation);
        out.write_generic(&ds.metadata.as_ref().map_or(Generic::Null, meta_generic));
        out.write_bool(ds.hidden);
        out.write_bool(ds.replicated);
        out.write_bool(ds.system);
        out.write_bool(ds.allow_custom_routing);
        match &ds.index_mode {
            Some(mode) => {
                let Some(ordinal) = INDEX_MODES.iter().position(|m| m == mode) else {
                    return err(format!("unknown index mode [{mode}]"));
                };
                out.write_bool(true);
                out.write_vint(ordinal as i32);
            }
            None => out.write_bool(false),
        }
        match &ds.lifecycle {
            Some(l) => {
                out.write_bool(true);
                write_lifecycle(l, LifecycleType::Data, out, version);
            }
            None => out.write_bool(false),
        }
        write_indices(&ds.failure_indices, out);
        out.write_bool(ds.rollover_on_write);
        write_auto_sharding(&ds.auto_sharding, out);
        out.write_bool(ds.failure_rollover_on_write);
        write_auto_sharding(&ds.failure_auto_sharding, out);
        // DataStreamOptions, null when empty; its failure store
        match &ds.failure_store {
            Some(f) => {
                out.write_bool(true);
                out.write_bool(true);
                out.write_optional_bool(f.enabled);
                match &f.lifecycle {
                    Some(l) => {
                        out.write_bool(true);
                        write_lifecycle(l, LifecycleType::Failures, out, version);
                    }
                    None => out.write_bool(false),
                }
            }
            None => out.write_bool(false),
        }
        write_settings(&ds.settings, out);
        write_compressed(&ds.mappings, &ds.mappings_compressed, out);
    }
    out.write_vint(aliases.len() as i32);
    for a in aliases {
        out.write_string(&a.name);
        // DataStreamAlias.writeTo
        out.write_string(&a.name);
        out.write_string_collection(&a.data_streams);
        out.write_optional_string(a.write_data_stream.as_deref());
        out.write_vint(a.filters.len() as i32);
        for (ds, filter) in &a.filters {
            out.write_string(ds);
            write_compressed(filter, &compress(filter), out);
        }
    }
    Ok(())
}

/// new DataStreamMetadata(StreamInput)
pub fn read_data_streams(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<(Vec<DataStream>, Vec<DataStreamAlias>)> {
    require_modern(version)?;
    let n = input.read_count()?;
    let mut streams = Vec::with_capacity(n);
    for _ in 0..n {
        let _key = input.read_string()?;
        let name = input.read_string()?;
        let _timestamp_field = input.read_string()?;
        let indices = read_indices(input)?;
        let generation = input.read_vlong()?;
        let metadata = match input.read_generic()? {
            Generic::Null => None,
            g => Some(generic_json(g)?),
        };
        let hidden = input.read_bool()?;
        let replicated = input.read_bool()?;
        let system = input.read_bool()?;
        let allow_custom_routing = input.read_bool()?;
        let index_mode = if input.read_bool()? {
            let ordinal = input.read_vint()?;
            match INDEX_MODES.get(ordinal as usize) {
                Some(m) => Some(m.to_string()),
                None => return err(format!("unknown index mode ordinal [{ordinal}]")),
            }
        } else {
            None
        };
        let lifecycle = if input.read_bool()? { Some(read_lifecycle(input, LifecycleType::Data, version)?) } else { None };
        let failure_indices = read_indices(input)?;
        let rollover_on_write = input.read_bool()?;
        let auto_sharding = read_auto_sharding(input)?;
        // forced on when there are no failure indices and the data stream
        // is not replicated
        let failure_rollover_on_write = input.read_bool()? || (!replicated && failure_indices.is_empty());
        let failure_auto_sharding = read_auto_sharding(input)?;
        let failure_store = if input.read_bool()? && input.read_bool()? {
            let enabled = input.read_optional_bool()?;
            let lifecycle = if input.read_bool()? { Some(read_lifecycle(input, LifecycleType::Failures, version)?) } else { None };
            Some(FailureStore { enabled, lifecycle })
        } else {
            None
        };
        let settings = read_settings(input, &name)?;
        let (mappings, mappings_compressed) = read_compressed(input)?;
        streams.push(DataStream {
            name,
            indices,
            generation,
            metadata,
            hidden,
            replicated,
            system,
            allow_custom_routing,
            index_mode,
            lifecycle,
            failure_indices,
            rollover_on_write,
            auto_sharding,
            failure_rollover_on_write,
            failure_auto_sharding,
            failure_store,
            settings,
            mappings,
            mappings_compressed,
        });
    }
    let n = input.read_count()?;
    let mut aliases = Vec::with_capacity(n);
    for _ in 0..n {
        let _key = input.read_string()?;
        let name = input.read_string()?;
        let data_streams = input.read_string_collection()?;
        let write_data_stream = input.read_optional_string()?;
        let m = input.read_count()?;
        let mut filters = Vec::with_capacity(m);
        for _ in 0..m {
            let ds = input.read_string()?;
            filters.push((ds, read_compressed(input)?.0));
        }
        aliases.push(DataStreamAlias { name, data_streams, write_data_stream, filters });
    }
    Ok((streams, aliases))
}
