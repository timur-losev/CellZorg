// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/transport/:
//   ClusterSettingsLinkedProjectConfigService.java (getInitialLinkedProjectConfigs;
//     settingsChangedCallback: the node settings with the cluster settings
//     over them, an enabled cluster updated, another removed)
//   RemoteClusterService.java (updateLinkedProject: waits ten seconds for
//     the connection; initializeRemoteClusters: waits
//     cluster.remote.initial_connect_timeout; their log lines)
//   RemoteClusterSettings.java (REMOTE_INITIAL_CONNECTION_TIMEOUT_SETTING,
//     REMOTE_NODE_ATTRIBUTE, REMOTE_CONNECTIONS_PER_CLUSTER)
//   TransportSettings.java (CONNECT_TIMEOUT: 30s)
//
// The node's remote cluster connections, kept in step with the
// cluster.remote.* settings: at start from the node settings and the
// persistent cluster settings, then after each cluster settings update.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use es_codec::index_metadata::SettingValue;
use es_index::remote_cluster_settings as rcs;
use es_transport::remote::{LocalIdentity, Mode, RemoteClusters, RemoteConfig};

use crate::action::Node;

/// TransportSettings.CONNECT_TIMEOUT's default
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a settings update waits for a connection (updateLinkedProject).
const UPDATE_WAIT: Duration = Duration::from_secs(10);

/// The node's RemoteClusterService.
pub fn service() -> Arc<RemoteClusters> {
    Arc::new(RemoteClusters::new(LocalIdentity {
        version_id: crate::local_node::VERSION_ID,
        build_hash: crate::root::BUILD_HASH.to_string(),
        min_index_version: crate::local_node::MIN_INDEX_VERSION,
        min_read_only_index_version: crate::local_node::MIN_READ_ONLY_INDEX_VERSION,
        max_index_version: crate::local_node::MAX_INDEX_VERSION,
    }))
}

/// A node setting of remote cluster connections: the affix settings, and
/// the node-scoped initial_connect_timeout, node.attr and
/// connections_per_cluster.
pub fn is_node_setting(key: &str) -> bool {
    rcs::affix(key).is_some()
        || [rcs::INITIAL_CONNECT_TIMEOUT, rcs::NODE_ATTRIBUTE, rcs::CONNECTIONS_PER_CLUSTER].contains(&key)
}

/// The node settings' validation at start: each value's parser, then the
/// validators that read other settings.
pub fn validate_node_settings(settings: &BTreeMap<String, SettingValue>) -> Result<(), String> {
    for (k, v) in settings {
        let text = match v {
            SettingValue::Str(s) => s.clone(),
            SettingValue::List(l) => l.join(","),
        };
        match k.as_str() {
            // Setting.positiveTimeSetting
            rcs::INITIAL_CONNECT_TIMEOUT => {
                let t = es_index::rollover::TimeValue::parse(&text, k).map_err(|e| e.reason)?;
                if t.duration < 0 {
                    return Err(format!("failed to parse value [{text}] for setting [{k}], must be >= [0ms]"));
                }
            }
            rcs::CONNECTIONS_PER_CLUSTER => {
                es_index::settings::parse_int_setting(&text, 1, i32::MAX as i64, k).map_err(|e| e.reason)?;
            }
            rcs::NODE_ATTRIBUTE => {}
            _ => rcs::validate_value(k, v).map_err(|e| e.reason)?,
        }
    }
    rcs::validate_group(settings).map_err(|e| e.reason)
}

/// The settings a remote cluster's configuration reads: the node
/// settings, the cluster settings (transient over persistent) over them.
fn merged_settings(node: &Node) -> BTreeMap<String, SettingValue> {
    let mut m = node.settings.remote_clusters.clone();
    if let Ok(svc) = node.indices_service() {
        m.extend(svc.cluster_settings().merged().into_iter().filter(|(k, _)| rcs::affix(k).is_some()));
    }
    m
}

/// RemoteClusterSettings.REMOTE_CLUSTER_COMPRESS of a remote cluster, as
/// its Compression.Enabled value prints in lower case: the cluster's own
/// setting, else transport.compress's default.
pub fn compression(node: &Node, alias: &str) -> String {
    merged_settings(node)
        .get(&format!("cluster.remote.{alias}.transport.compress"))
        .map(|v| match v {
            SettingValue::Str(s) => s.clone(),
            SettingValue::List(l) => l.join(","),
        })
        .unwrap_or_else(|| "indexing_data".to_string())
        .to_ascii_lowercase()
}

fn node_setting(node: &Node, key: &str) -> Option<String> {
    node.settings.remote_clusters.get(key).map(|v| match v {
        SettingValue::Str(s) => s.clone(),
        SettingValue::List(l) => l.join(","),
    })
}

/// cluster.remote.initial_connect_timeout (30s), as TimeValue renders it
fn initial_connect_timeout(node: &Node) -> (String, Duration) {
    let given = node_setting(node, rcs::INITIAL_CONNECT_TIMEOUT)
        .and_then(|t| es_index::rollover::TimeValue::parse(&t, rcs::INITIAL_CONNECT_TIMEOUT).ok());
    match given {
        Some(t) => (t.string_rep(), Duration::from_millis(t.millis().max(0) as u64)),
        None => ("30s".to_string(), Duration::from_secs(30)),
    }
}

/// RemoteClusterSettings.toConfig for an alias.
fn config(node: &Node, settings: &BTreeMap<String, SettingValue>, alias: &str) -> RemoteConfig {
    let per_cluster = node_setting(node, rcs::CONNECTIONS_PER_CLUSTER).and_then(|t| t.parse().ok()).unwrap_or(3);
    let c = rcs::to_config(settings, alias, per_cluster);
    let mode = match c.mode {
        rcs::ModeSettings::Sniff { seeds, proxy, node_connections } => Mode::Sniff { seeds, proxy, node_connections },
        rcs::ModeSettings::Proxy { address, server_name, socket_connections } => {
            Mode::Proxy { address, server_name, socket_connections }
        }
    };
    RemoteConfig {
        alias: alias.to_string(),
        mode,
        skip_unavailable: c.skip_unavailable,
        connect_timeout: CONNECT_TIMEOUT,
        initial_connect_timeout: initial_connect_timeout(node).0,
        node_attribute: node_setting(node, rcs::NODE_ATTRIBUTE).filter(|a| !a.is_empty()),
    }
}

/// updateRemoteCluster for each alias, in a thread each: the caller waits
/// up to `wait` for all of them, the rounds go on past it.
fn update_all(node: &Node, aliases: Vec<String>, wait: Duration) {
    let settings = merged_settings(node);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut count = 0;
    for alias in aliases {
        if !rcs::is_connection_enabled(&settings, &alias) {
            if node.remote_clusters.remove(&alias) {
                eprintln!("[INFO ][o.e.t.RemoteClusterService] project [default] remote cluster connection [{alias}] removed: DISCONNECTED");
            }
            continue;
        }
        let cfg = config(node, &settings, &alias);
        let clusters = node.remote_clusters.clone();
        let tx = tx.clone();
        count += 1;
        std::thread::spawn(move || {
            match clusters.update(cfg) {
                Ok(status) => eprintln!(
                    "[INFO ][o.e.t.RemoteClusterService] project [default] remote cluster connection [{alias}] updated: {}",
                    status.name()
                ),
                Err(e) => eprintln!(
                    "[WARN ][o.e.t.RemoteClusterService] project [default] failed to update remote cluster connection [{alias}]: {e}"
                ),
            }
            let _ = tx.send(());
        });
    }
    let deadline = std::time::Instant::now() + wait;
    for _ in 0..count {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if rx.recv_timeout(left).is_err() {
            eprintln!("[WARN ][o.e.t.RemoteClusterService] project [default] failed to connect to remote clusters within {}", time_string(wait));
            return;
        }
    }
}

fn time_string(d: Duration) -> String {
    let ms = d.as_millis();
    if ms % 1000 == 0 { format!("{}s", ms / 1000) } else { format!("{ms}ms") }
}

/// initializeRemoteClusters: every enabled remote cluster of the node's
/// settings, waited for up to cluster.remote.initial_connect_timeout.
pub fn initialize(node: &Node) {
    let settings = merged_settings(node);
    let aliases: Vec<String> = rcs::aliases(&settings).into_iter().filter(|a| rcs::is_connection_enabled(&settings, a)).collect();
    if aliases.is_empty() {
        return;
    }
    update_all(node, aliases, initial_connect_timeout(node).1);
}

/// settingsChangedCallback after a cluster settings update: each alias
/// whose settings the update named, and each one connected, is brought in
/// step (an unchanged one is left as it is).
pub fn settings_changed(node: &Node, keys: impl IntoIterator<Item = String>) {
    let mut aliases: BTreeSet<String> = keys.into_iter().filter_map(|k| rcs::affix(&k).map(|(a, _)| a.to_string())).collect();
    aliases.extend(node.remote_clusters.aliases());
    if aliases.is_empty() {
        return;
    }
    update_all(node, aliases.into_iter().collect(), UPDATE_WAIT);
}

/// ConcurrentHashMap's iteration order over the aliases, given in the
/// order they were added: the table of a map that held them (16 slots,
/// doubled when the count reaches three quarters of them), slot by slot,
/// each slot's keys in the order they were added.
pub fn concurrent_hash_map_order(keys: &[String]) -> Vec<usize> {
    let mut capacity = 16usize;
    while keys.len() * 4 >= capacity * 3 {
        capacity *= 2;
    }
    let slot = |k: &str| {
        let h = core_codec_lucene::java_hash::string_hash_code(k) as u32;
        ((h ^ (h >> 16)) & 0x7fff_ffff) as usize & (capacity - 1)
    };
    let mut idx: Vec<usize> = (0..keys.len()).collect();
    idx.sort_by_key(|&i| (slot(&keys[i]), i));
    idx
}
