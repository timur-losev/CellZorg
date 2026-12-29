// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/cluster/node/info/TransportNodesInfoAction.java (TYPE,
//     NodeInfoRequest)
//   action/admin/cluster/node/info/NodesInfoMetrics.java (StreamInput
//     constructor, writeTo)
//   action/admin/cluster/node/info/NodeInfo.java (writeTo)
//   action/support/nodes/BaseNodeResponse.java (writeTo: the node)
//   action/support/nodes/TransportNodesAction.java (the "[n]" suffix of
//     the node level action)
//   Build.java (writeBuild)
//   monitor/os/OsInfo.java, monitor/process/ProcessInfo.java,
//   threadpool/ThreadPoolInfo.java, threadpool/ThreadPool.java (Info),
//   transport/TransportInfo.java, http/HttpInfo.java,
//   common/transport/BoundTransportAddress.java,
//   action/admin/cluster/node/info/PluginsAndModules.java,
//   plugins/PluginRuntimeInfo.java, plugins/PluginDescriptor.java,
//   ingest/IngestInfo.java, ingest/ProcessorInfo.java,
//   search/aggregations/support/AggregationInfo.java (writeTo)
//   common/unit/Processors.java (writeTo)
//
// The node level nodes info request a node sends every node of the
// cluster, and this node's answer.

use std::collections::BTreeMap;

use es_codec::index_metadata::SettingValue;
use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::cluster_state::CompatibilityVersions;
use crate::discovery::{DiscoveryNode, TransportAddress};
use crate::index_metadata::write_settings;
use crate::template_metadata::write_time_value;

/// TransportNodesInfoAction.TYPE, and its node level action
pub const ACTION_NAME: &str = "cluster:monitor/nodes/info";
pub const NODE_ACTION_NAME: &str = "cluster:monitor/nodes/info[n]";

/// NodeInfoRequest: the parent task, then the requested metrics
pub fn read_request(body: &[u8]) -> Result<Vec<String>> {
    let mut input = StreamIn::new(body);
    let input = &mut input;
    if !input.read_string()?.is_empty() {
        input.read_long()?;
    }
    let metrics = input.read_string_collection()?;
    if input.remaining() > 0 {
        return Err(StreamError(format!("the node info request has {} bytes left after its end", input.remaining())));
    }
    Ok(metrics)
}

/// NodeInfoRequest.writeTo, with no parent task
pub fn write_request(out: &mut StreamOut, metrics: &[String]) {
    out.write_string("");
    out.write_string_collection(metrics);
}

/// Build: what Build.writeBuild puts on the wire
#[derive(Debug, Clone, PartialEq)]
pub struct Build {
    pub flavor: String,
    pub build_type: String,
    pub hash: String,
    pub date: String,
    pub version: String,
    pub qualifier: Option<String>,
    pub snapshot: bool,
    pub min_wire_compat_version: String,
    pub min_index_compat_version: String,
    pub display_string: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OsInfo {
    pub refresh_interval_ms: i64,
    pub available_processors: i32,
    pub allocated_processors: f64,
    pub name: Option<String>,
    pub pretty_name: Option<String>,
    pub arch: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessInfo {
    pub refresh_interval_ms: i64,
    pub id: i64,
    pub mlockall: bool,
}

/// ThreadPool.Info
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadPoolInfo {
    pub name: String,
    pub pool_type: String,
    pub min: i32,
    pub max: i32,
    pub keep_alive: Option<TimeValue>,
    pub queue_size: Option<i64>,
}

/// BoundTransportAddress
#[derive(Debug, Clone, PartialEq)]
pub struct BoundAddress {
    pub bound: Vec<TransportAddress>,
    pub publish: TransportAddress,
}

impl BoundAddress {
    fn write(&self, out: &mut StreamOut) {
        out.write_int(self.bound.len() as i32);
        for a in &self.bound {
            a.write_to(out);
        }
        self.publish.write_to(out);
    }
}

/// PluginDescriptor
#[derive(Debug, Clone, PartialEq)]
pub struct PluginDescriptor {
    pub name: String,
    pub description: String,
    pub version: String,
    pub elasticsearch_version: String,
    pub java_version: String,
    pub classname: Option<String>,
    pub module_name: Option<String>,
    pub extended_plugins: Vec<String>,
    pub has_native_controller: bool,
    pub licensed: bool,
    pub modular: bool,
    pub stable: bool,
}

impl PluginDescriptor {
    fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.name);
        out.write_string(&self.description);
        out.write_string(&self.version);
        out.write_string(&self.elasticsearch_version);
        out.write_string(&self.java_version);
        out.write_optional_string(self.classname.as_deref());
        out.write_optional_string(self.module_name.as_deref());
        out.write_string_collection(&self.extended_plugins);
        out.write_bool(self.has_native_controller);
        out.write_bool(self.licensed);
        out.write_bool(self.modular);
        out.write_bool(self.stable);
    }
}

/// PluginsAndModules: each plugin with its isOfficial flag (no plugin API
/// info), then the modules
#[derive(Debug, Clone, PartialEq)]
pub struct PluginsAndModules {
    pub plugins: Vec<(PluginDescriptor, bool)>,
    pub modules: Vec<PluginDescriptor>,
}

/// NodeInfo, the sections not asked for None. A JVM's information and
/// the remote cluster server's are never sent: this node has neither.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeInfo {
    pub node: DiscoveryNode,
    pub version: String,
    pub compatibility_versions: CompatibilityVersions,
    pub index_version: i32,
    pub build: Build,
    pub total_indexing_buffer: Option<i64>,
    pub settings: Option<BTreeMap<String, SettingValue>>,
    pub os: Option<OsInfo>,
    pub process: Option<ProcessInfo>,
    pub thread_pool: Option<Vec<ThreadPoolInfo>>,
    pub transport: Option<BoundAddress>,
    pub http: Option<(BoundAddress, i64)>,
    pub plugins: Option<PluginsAndModules>,
    /// the ingest processor types, sorted
    pub ingest: Option<Vec<String>>,
    /// each aggregation's value types, sorted
    pub aggregations: Option<BTreeMap<String, Vec<String>>>,
}

fn write_optional<T>(out: &mut StreamOut, value: &Option<T>, write: impl FnOnce(&mut StreamOut, &T)) {
    match value {
        Some(v) => {
            out.write_bool(true);
            write(out, v);
        }
        None => out.write_bool(false),
    }
}

impl NodeInfo {
    /// NodeInfo.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        self.node.write_to(out);
        out.write_string(&self.version);
        self.compatibility_versions.write(out);
        out.write_vint(self.index_version);
        // no plugin declares a component version
        out.write_vint(0);
        let b = &self.build;
        for s in [&b.flavor, &b.build_type, &b.hash, &b.date, &b.version] {
            out.write_string(s);
        }
        out.write_optional_string(b.qualifier.as_deref());
        out.write_bool(b.snapshot);
        out.write_string(&b.min_wire_compat_version);
        out.write_string(&b.min_index_compat_version);
        out.write_string(&b.display_string);
        write_optional(out, &self.total_indexing_buffer, |out, v| out.write_long(*v));
        write_optional(out, &self.settings, |out, s| write_settings(s, out));
        write_optional(out, &self.os, |out, os| {
            out.write_long(os.refresh_interval_ms);
            out.write_int(os.available_processors);
            out.write_double(os.allocated_processors);
            out.write_optional_string(os.name.as_deref());
            out.write_optional_string(os.pretty_name.as_deref());
            out.write_optional_string(os.arch.as_deref());
            out.write_optional_string(os.version.as_deref());
        });
        write_optional(out, &self.process, |out, p| {
            out.write_long(p.refresh_interval_ms);
            out.write_long(p.id);
            out.write_bool(p.mlockall);
        });
        // JvmInfo
        out.write_bool(false);
        write_optional(out, &self.thread_pool, |out, pools| {
            out.write_vint(pools.len() as i32);
            for p in pools {
                out.write_string(&p.name);
                out.write_string(&p.pool_type);
                out.write_int(p.min);
                out.write_int(p.max);
                write_optional(out, &p.keep_alive, |out, t| write_time_value(t, out));
                out.write_optional_vlong(p.queue_size);
            }
        });
        write_optional(out, &self.transport, |out, t| {
            t.write(out);
            // no profile but the default one
            out.write_vint(0);
        });
        write_optional(out, &self.http, |out, (address, max_content_length)| {
            address.write(out);
            out.write_long(*max_content_length);
        });
        write_optional(out, &self.plugins, |out, p| {
            out.write_vint(p.plugins.len() as i32);
            for (descriptor, official) in &p.plugins {
                descriptor.write(out);
                out.write_bool(*official);
                // no plugin API info
                out.write_bool(false);
            }
            out.write_vint(p.modules.len() as i32);
            for m in &p.modules {
                m.write(out);
            }
        });
        write_optional(out, &self.ingest, |out, types| {
            // IngestInfo.writeTo: out.write(size), one byte, which its
            // reader reads as a vint (sic)
            out.write_byte(types.len() as u8);
            for t in types {
                out.write_string(t);
            }
        });
        write_optional(out, &self.aggregations, |out, aggs| {
            out.write_vint(aggs.len() as i32);
            for (name, types) in aggs {
                out.write_string(name);
                out.write_string_collection(types);
            }
        });
        // RemoteClusterServerInfo
        out.write_bool(false);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn a_node_info_request_reads_back() {
        let mut out = StreamOut::new();
        write_request(&mut out, &["os".to_string(), "http".to_string()]);
        assert_eq!(read_request(&out.into_bytes()).unwrap(), vec!["os".to_string(), "http".to_string()]);
    }

    #[test]
    fn ingest_counts_take_one_byte() {
        let node = DiscoveryNode {
            name: "n".into(),
            id: "i".into(),
            ephemeral_id: "e".into(),
            host_name: "h".into(),
            host_address: "127.0.0.1".into(),
            address: TransportAddress { address: vec![127, 0, 0, 1], host_string: "h".into(), port: 9300 },
            attributes: Vec::new(),
            roles: Vec::new(),
            version: 0,
            min_index_version: 0,
            min_read_only_index_version: 0,
            max_index_version: 0,
            external_id: "n".into(),
        };
        let build = Build {
            flavor: "default".into(),
            build_type: "unknown".into(),
            hash: "x".into(),
            date: "d".into(),
            version: "9.6.0".into(),
            qualifier: None,
            snapshot: false,
            min_wire_compat_version: "8.19.0".into(),
            min_index_compat_version: "8.0.0".into(),
            display_string: "[unknown][x][d][9.6.0]".into(),
        };
        let mut info = NodeInfo {
            node,
            version: "9.6.0".into(),
            compatibility_versions: CompatibilityVersions::of(1),
            index_version: 1,
            build,
            total_indexing_buffer: None,
            settings: None,
            os: None,
            process: None,
            thread_pool: None,
            transport: None,
            http: None,
            plugins: None,
            ingest: None,
            aggregations: None,
        };
        let mut out = StreamOut::new();
        info.write(&mut out);
        let without = out.into_bytes().len();
        info.ingest = Some(vec!["set".into()]);
        let mut out = StreamOut::new();
        info.write(&mut out);
        // the present flag in place of the absent one, then one count
        // byte and "set"
        assert_eq!(out.into_bytes().len(), without + 1 + 4);
    }
}
