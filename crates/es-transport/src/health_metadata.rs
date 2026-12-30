// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/health/metadata/HealthMetadata.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Also: server/src/main/java/org/elasticsearch/common/unit/ByteSizeValue.java
//   (readFrom/writeTo), common/unit/ByteSizeUnit.java (the unit ordinals)
//
// HealthMetadata, the "health" custom of the cluster state: the disk
// watermarks and the shard limits the elected master publishes, which every
// node's health monitoring reads (its disk health, the shards capacity
// indicator).

use es_codec::stream::{Result, StreamIn, StreamOut};
use es_index::byte_size::{ByteSizeValue, Unit};

use crate::index_metadata::write_byte_size_value;
use crate::version::TransportVersion;

/// HealthMetadata.TYPE
pub const TYPE: &str = "health";

/// HealthMetadata.Disk: each watermark as its string representation (a
/// percentage, or bytes), and the max headrooms
#[derive(Debug, Clone, PartialEq)]
pub struct Disk {
    pub high_watermark: String,
    pub high_max_headroom: ByteSizeValue,
    pub flood_stage_watermark: String,
    pub flood_stage_max_headroom: ByteSizeValue,
    pub frozen_flood_stage_watermark: String,
    pub frozen_flood_stage_max_headroom: ByteSizeValue,
}

/// HealthMetadata.ShardLimits
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShardLimits {
    pub max_shards_per_node: i32,
    pub max_shards_per_node_frozen: i32,
    pub shard_capacity_unhealthy_threshold_yellow: i32,
    pub shard_capacity_unhealthy_threshold_red: i32,
}

/// HealthMetadata
#[derive(Debug, Clone, PartialEq)]
pub struct HealthMetadata {
    pub disk: Disk,
    pub shard_limits: Option<ShardLimits>,
}

fn shard_capacity_unhealthy_thresholds() -> TransportVersion {
    TransportVersion::from_name("shard_capacity_unhealthy_thresholds")
}

/// ByteSizeUnit's ordinal
fn unit_ordinal(unit: Unit) -> usize {
    match unit {
        Unit::Bytes => 0,
        Unit::Kb => 1,
        Unit::Mb => 2,
        Unit::Gb => 3,
        Unit::Tb => 4,
        Unit::Pb => 5,
    }
}

fn write_size(out: &mut StreamOut, value: &ByteSizeValue, version: TransportVersion) {
    write_byte_size_value(out, value.bytes, unit_ordinal(value.desired_unit), version);
}

/// ByteSizeValue.readFrom: the size (in bytes, or in the unit before
/// byte_size_value_always_uses_bytes) and the unit's ordinal
fn read_size(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ByteSizeValue> {
    let size = input.read_zlong()?;
    let unit = match input.read_vint()? {
        0 => Unit::Bytes,
        1 => Unit::Kb,
        2 => Unit::Mb,
        3 => Unit::Gb,
        4 => Unit::Tb,
        5 => Unit::Pb,
        n => return Err(es_codec::stream::StreamError(format!("No enum constant for ByteSizeUnit ordinal [{n}]"))),
    };
    let bytes = if version.supports(TransportVersion::from_name("byte_size_value_always_uses_bytes")) {
        size
    } else {
        size.saturating_mul(unit.to_bytes())
    };
    Ok(ByteSizeValue { bytes, desired_unit: unit })
}

impl HealthMetadata {
    /// HealthMetadata.writeTo: Disk.writeTo, then the optional shard limits
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        let d = &self.disk;
        out.write_string(&d.high_watermark);
        out.write_string(&d.flood_stage_watermark);
        out.write_string(&d.frozen_flood_stage_watermark);
        write_size(out, &d.frozen_flood_stage_max_headroom, version);
        write_size(out, &d.high_max_headroom, version);
        write_size(out, &d.flood_stage_max_headroom, version);
        match &self.shard_limits {
            None => out.write_bool(false),
            Some(l) => {
                out.write_bool(true);
                out.write_int(l.max_shards_per_node);
                out.write_int(l.max_shards_per_node_frozen);
                if version.supports(shard_capacity_unhealthy_thresholds()) {
                    out.write_int(l.shard_capacity_unhealthy_threshold_yellow);
                    out.write_int(l.shard_capacity_unhealthy_threshold_red);
                }
            }
        }
    }

    /// HealthMetadata(StreamInput)
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<HealthMetadata> {
        let high_watermark = input.read_string()?;
        let flood_stage_watermark = input.read_string()?;
        let frozen_flood_stage_watermark = input.read_string()?;
        let frozen_flood_stage_max_headroom = read_size(input, version)?;
        let high_max_headroom = read_size(input, version)?;
        let flood_stage_max_headroom = read_size(input, version)?;
        let shard_limits = if input.read_bool()? {
            let max_shards_per_node = input.read_int()?;
            let max_shards_per_node_frozen = input.read_int()?;
            let (yellow, red) = if version.supports(shard_capacity_unhealthy_thresholds()) {
                (input.read_int()?, input.read_int()?)
            } else {
                (10, 5)
            };
            Some(ShardLimits {
                max_shards_per_node,
                max_shards_per_node_frozen,
                shard_capacity_unhealthy_threshold_yellow: yellow,
                shard_capacity_unhealthy_threshold_red: red,
            })
        } else {
            None
        };
        Ok(HealthMetadata {
            disk: Disk {
                high_watermark,
                high_max_headroom,
                flood_stage_watermark,
                flood_stage_max_headroom,
                frozen_flood_stage_watermark,
                frozen_flood_stage_max_headroom,
            },
            shard_limits,
        })
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn health_metadata_round_trips() {
        let gb = |n: i64| ByteSizeValue { bytes: n * Unit::Gb.to_bytes(), desired_unit: Unit::Gb };
        let m = HealthMetadata {
            disk: Disk {
                high_watermark: "90%".into(),
                high_max_headroom: gb(150),
                flood_stage_watermark: "1b".into(),
                flood_stage_max_headroom: ByteSizeValue::MINUS_ONE,
                frozen_flood_stage_watermark: "95%".into(),
                frozen_flood_stage_max_headroom: gb(20),
            },
            shard_limits: Some(ShardLimits {
                max_shards_per_node: 1000,
                max_shards_per_node_frozen: 3000,
                shard_capacity_unhealthy_threshold_yellow: 10,
                shard_capacity_unhealthy_threshold_red: 5,
            }),
        };
        let version = TransportVersion::current();
        let mut out = StreamOut::new();
        m.write(&mut out, version);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(HealthMetadata::read(&mut input, version).unwrap(), m);
        assert_eq!(input.remaining(), 0);
    }
}
