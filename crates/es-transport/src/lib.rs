// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/transport/ (the package)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The binary transport protocol nodes and remote clusters speak: the
// transport versions they negotiate, the message framing, the handshakes.

pub mod action_proxy;
pub mod aggregations;
pub mod allocation_stats;
pub mod blocks;
pub mod broadcast_by_node;
pub mod bulk;
pub mod client;
pub mod cluster_health;
pub mod cluster_state;
pub mod cluster_stats;
pub mod compression;
pub mod coordination;
pub mod create_index;
pub mod data_stream_metadata;
pub mod delete_index;
pub mod dfs;
pub mod discovery;
pub mod exception;
mod exception_ids;
pub mod framing;
pub mod get;
pub mod handshake;
pub mod health_info;
pub mod health_metadata;
pub mod indices_segments;
pub mod index_metadata;
pub mod indices_aliases;
pub mod master_node;
pub mod metadata;
pub mod node_info;
pub mod node_stats;
pub mod node_stats_answer;
pub mod open_close;
pub mod put_mapping;
pub mod remote;
pub mod recovery;
pub mod recovery_state;
pub mod shard_state;
pub mod remote_cluster_stats;
pub mod replication;
pub mod routing_table;
pub mod search;
pub mod search_coordination;
pub mod search_phases;
pub mod search_shards;
pub mod cluster_search_shards;
pub mod server;
pub mod shard_stores;
pub mod started_shards;
pub mod stats;
pub mod template_metadata;
pub mod update;
pub mod update_settings;
pub mod version;
mod version_data;

/// Build.current().version(): the release this node speaks for.
pub const RELEASE_VERSION: &str = "9.6.0";
