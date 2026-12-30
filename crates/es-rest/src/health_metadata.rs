// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   health/metadata/HealthMetadataService.java (initialHealthMetadata, the
//     settings updates it follows, the state's copy kept equal to it)
//   health/metadata/HealthMetadata.java (toXContentChunked, Disk and
//     ShardLimits toXContent)
//   cluster/routing/allocation/DiskThresholdSettings.java (the frozen flood
//     stage watermark and max headroom defaults)
//
// The "health" custom of the cluster state: the elected master keeps it
// equal to its disk watermark and shard limit settings. Elasticsearch's
// service holds the values its settings updates gave it and submits a task
// whenever the state's copy differs; here the state carries the values the
// settings have when it is published or read, which is the same thing on
// an elected master. The watermarks are node settings here (DIVERGENCES
// D-0036); the frozen flood stage, its max headroom, the frozen shard limit
// and the shard capacity thresholds cannot be set and keep their defaults.

use es_index::byte_size::{ByteSizeValue, Unit};
use es_transport::health_metadata::{Disk, HealthMetadata, ShardLimits};

use crate::action::Node;
use crate::disk_watermarks::Stage;

/// DiskThresholdSettings.CLUSTER_ROUTING_ALLOCATION_DISK_FLOOD_STAGE_FROZEN_WATERMARK_SETTING default
const FROZEN_FLOOD_STAGE_WATERMARK: &str = "95%";
/// CLUSTER_ROUTING_ALLOCATION_DISK_FLOOD_STAGE_FROZEN_MAX_HEADROOM_SETTING default
const FROZEN_FLOOD_STAGE_MAX_HEADROOM_GB: i64 = 20;
/// ShardLimitValidator.SETTING_CLUSTER_MAX_SHARDS_PER_NODE_FROZEN default
const MAX_SHARDS_PER_NODE_FROZEN: i32 = 3000;
/// HealthMetadataService's SETTING_SHARD_CAPACITY_UNHEALTHY_THRESHOLD_YELLOW default
pub(crate) const SHARD_CAPACITY_UNHEALTHY_THRESHOLD_YELLOW: i32 = 10;
/// SETTING_SHARD_CAPACITY_UNHEALTHY_THRESHOLD_RED default
pub(crate) const SHARD_CAPACITY_UNHEALTHY_THRESHOLD_RED: i32 = 5;

/// A stage's max headroom (-1 bytes when it has none)
fn headroom(stage: &Stage) -> ByteSizeValue {
    stage.max_headroom.unwrap_or(ByteSizeValue::MINUS_ONE)
}

/// The HealthMetadata the elected master publishes
pub(crate) fn health_metadata(node: &Node) -> HealthMetadata {
    let w = &node.settings.disk_watermarks;
    let max_shards_per_node = node
        .indices_service()
        .map(|svc| svc.cluster_settings().max_shards_per_node())
        .unwrap_or(es_index::cluster_settings::DEFAULT_MAX_SHARDS_PER_NODE);
    HealthMetadata {
        disk: Disk {
            high_watermark: w.high.watermark.string_rep(),
            high_max_headroom: headroom(&w.high),
            flood_stage_watermark: w.flood_stage.watermark.string_rep(),
            flood_stage_max_headroom: headroom(&w.flood_stage),
            frozen_flood_stage_watermark: FROZEN_FLOOD_STAGE_WATERMARK.to_string(),
            frozen_flood_stage_max_headroom: ByteSizeValue {
                bytes: FROZEN_FLOOD_STAGE_MAX_HEADROOM_GB * Unit::Gb.to_bytes(),
                desired_unit: Unit::Gb,
            },
        },
        shard_limits: Some(ShardLimits {
            max_shards_per_node: i32::try_from(max_shards_per_node).unwrap_or(i32::MAX),
            max_shards_per_node_frozen: MAX_SHARDS_PER_NODE_FROZEN,
            shard_capacity_unhealthy_threshold_yellow: SHARD_CAPACITY_UNHEALTHY_THRESHOLD_YELLOW,
            shard_capacity_unhealthy_threshold_red: SHARD_CAPACITY_UNHEALTHY_THRESHOLD_RED,
        }),
    }
}

/// HealthMetadata.toXContentChunked: the disk thresholds (a ByteSizeValue
/// renders as its toString), then the shard limits
pub(crate) fn xcontent(h: &HealthMetadata) -> String {
    let s = crate::json::string;
    let d = &h.disk;
    let mut out = format!(
        r#"{{"disk":{{"high_watermark":{},"high_max_headroom":{},"flood_stage_watermark":{},"flood_stage_max_headroom":{},"frozen_flood_stage_watermark":{},"frozen_flood_stage_max_headroom":{}}}"#,
        s(&d.high_watermark),
        s(&d.high_max_headroom.to_java_string()),
        s(&d.flood_stage_watermark),
        s(&d.flood_stage_max_headroom.to_java_string()),
        s(&d.frozen_flood_stage_watermark),
        s(&d.frozen_flood_stage_max_headroom.to_java_string()),
    );
    if let Some(l) = &h.shard_limits {
        out.push_str(&format!(
            r#","shard_limits":{{"max_shards_per_node":{},"max_shards_per_node_frozen":{},"shard_capacity_unhealthy_threshold_yellow":{},"shard_capacity_unhealthy_threshold_red":{}}}"#,
            l.max_shards_per_node,
            l.max_shards_per_node_frozen,
            l.shard_capacity_unhealthy_threshold_yellow,
            l.shard_capacity_unhealthy_threshold_red
        ));
    }
    out.push('}');
    out
}
