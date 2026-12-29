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
//   monitor/jvm/JvmInfo.java (StreamInput constructor, Mem),
//   transport/RemoteClusterServerInfo.java, plugins/PluginApiInfo.java
//   (StreamInput constructors: what a node's answer carries)
//
// The node level nodes info request a node sends every node of the
// cluster, this node's answer, and the answers of the other nodes.

use std::collections::BTreeMap;

use es_codec::index_metadata::SettingValue;
use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::cluster_state::CompatibilityVersions;
use crate::discovery::{DiscoveryNode, TransportAddress};
use crate::index_metadata::write_settings;
use crate::template_metadata::{read_time_value, write_time_value};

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

    /// BoundTransportAddress(StreamInput)
    fn read(input: &mut StreamIn<'_>) -> Result<BoundAddress> {
        let n = input.read_int()?;
        if n < 0 {
            return Err(StreamError(format!("a bound address count of [{n}]")));
        }
        let mut bound = Vec::with_capacity(n as usize);
        for _ in 0..n {
            bound.push(TransportAddress::read(input)?);
        }
        Ok(BoundAddress { bound, publish: TransportAddress::read(input)? })
    }
}

/// JvmInfo.Mem
#[derive(Debug, Clone, PartialEq)]
pub struct JvmMem {
    pub heap_init: i64,
    pub heap_max: i64,
    pub non_heap_init: i64,
    pub non_heap_max: i64,
    pub direct_memory_max: i64,
}

/// JvmInfo: what a node running in a JVM reports of it (the system
/// properties, the boot class path and the class path are on the wire
/// but never rendered)
#[derive(Debug, Clone, PartialEq)]
pub struct JvmInfo {
    pub pid: i64,
    pub version: String,
    pub vm_name: String,
    pub vm_version: String,
    pub vm_vendor: String,
    pub using_bundled_jdk: Option<bool>,
    pub start_time: i64,
    pub input_arguments: Vec<String>,
    pub boot_class_path: String,
    pub class_path: String,
    pub system_properties: Vec<(String, String)>,
    pub mem: JvmMem,
    pub gc_collectors: Vec<String>,
    pub memory_pools: Vec<String>,
    pub use_compressed_oops: String,
}

impl JvmInfo {
    /// JvmInfo(StreamInput)
    fn read(input: &mut StreamIn<'_>) -> Result<JvmInfo> {
        let pid = input.read_long()?;
        let version = input.read_string()?;
        let vm_name = input.read_string()?;
        let vm_version = input.read_string()?;
        let vm_vendor = input.read_string()?;
        let using_bundled_jdk = input.read_optional_bool()?;
        let start_time = input.read_long()?;
        let n = input.read_int()?;
        if n < 0 {
            return Err(StreamError(format!("an input argument count of [{n}]")));
        }
        let mut input_arguments = Vec::with_capacity(n as usize);
        for _ in 0..n {
            input_arguments.push(input.read_string()?);
        }
        let boot_class_path = input.read_string()?;
        let class_path = input.read_string()?;
        let n = input.read_count()?;
        let mut system_properties = Vec::with_capacity(n);
        for _ in 0..n {
            system_properties.push((input.read_string()?, input.read_string()?));
        }
        let mem = JvmMem {
            heap_init: input.read_vlong()?,
            heap_max: input.read_vlong()?,
            non_heap_init: input.read_vlong()?,
            non_heap_max: input.read_vlong()?,
            direct_memory_max: input.read_vlong()?,
        };
        Ok(JvmInfo {
            pid,
            version,
            vm_name,
            vm_version,
            vm_vendor,
            using_bundled_jdk,
            start_time,
            input_arguments,
            boot_class_path,
            class_path,
            system_properties,
            mem,
            gc_collectors: input.read_string_collection()?,
            memory_pools: input.read_string_collection()?,
            use_compressed_oops: input.read_string()?,
        })
    }

    /// JvmInfo.writeTo
    fn write(&self, out: &mut StreamOut) {
        out.write_long(self.pid);
        for s in [&self.version, &self.vm_name, &self.vm_version, &self.vm_vendor] {
            out.write_string(s);
        }
        out.write_optional_bool(self.using_bundled_jdk);
        out.write_long(self.start_time);
        out.write_int(self.input_arguments.len() as i32);
        for a in &self.input_arguments {
            out.write_string(a);
        }
        out.write_string(&self.boot_class_path);
        out.write_string(&self.class_path);
        out.write_vint(self.system_properties.len() as i32);
        for (k, v) in &self.system_properties {
            out.write_string(k);
            out.write_string(v);
        }
        let m = &self.mem;
        for v in [m.heap_init, m.heap_max, m.non_heap_init, m.non_heap_max, m.direct_memory_max] {
            out.write_vlong(v);
        }
        out.write_string_collection(&self.gc_collectors);
        out.write_string_collection(&self.memory_pools);
        out.write_string(&self.use_compressed_oops);
    }
}

/// TransportInfo: the default profile's addresses, then each other
/// profile's
#[derive(Debug, Clone, PartialEq)]
pub struct TransportInfo {
    pub address: BoundAddress,
    pub profiles: Vec<(String, BoundAddress)>,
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
    /// PluginDescriptor(StreamInput)
    fn read(input: &mut StreamIn<'_>) -> Result<PluginDescriptor> {
        Ok(PluginDescriptor {
            name: input.read_string()?,
            description: input.read_string()?,
            version: input.read_string()?,
            elasticsearch_version: input.read_string()?,
            java_version: input.read_string()?,
            classname: input.read_optional_string()?,
            module_name: input.read_optional_string()?,
            extended_plugins: input.read_string_collection()?,
            has_native_controller: input.read_bool()?,
            licensed: input.read_bool()?,
            modular: input.read_bool()?,
            stable: input.read_bool()?,
        })
    }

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

/// PluginApiInfo: the legacy interfaces and methods a stable plugin
/// uses
#[derive(Debug, Clone, PartialEq)]
pub struct PluginApiInfo {
    pub legacy_interfaces: Vec<String>,
    pub legacy_methods: Vec<String>,
}

/// PluginRuntimeInfo: a plugin, its isOfficial flag and its API info
#[derive(Debug, Clone, PartialEq)]
pub struct PluginRuntimeInfo {
    pub descriptor: PluginDescriptor,
    pub official: bool,
    pub api: Option<PluginApiInfo>,
}

/// PluginsAndModules: the plugins, then the modules
#[derive(Debug, Clone, PartialEq)]
pub struct PluginsAndModules {
    pub plugins: Vec<PluginRuntimeInfo>,
    pub modules: Vec<PluginDescriptor>,
}

/// NodeInfo, the sections not asked for None. This node never sends a
/// JVM's information or the remote cluster server's: it has neither.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeInfo {
    pub node: DiscoveryNode,
    pub version: String,
    pub compatibility_versions: CompatibilityVersions,
    pub index_version: i32,
    /// the component versions, in the order read
    pub component_versions: Vec<(String, i32)>,
    pub build: Build,
    pub total_indexing_buffer: Option<i64>,
    pub settings: Option<BTreeMap<String, SettingValue>>,
    pub os: Option<OsInfo>,
    pub process: Option<ProcessInfo>,
    pub jvm: Option<JvmInfo>,
    pub thread_pool: Option<Vec<ThreadPoolInfo>>,
    pub transport: Option<TransportInfo>,
    pub http: Option<(BoundAddress, i64)>,
    pub plugins: Option<PluginsAndModules>,
    /// the ingest processor types, sorted
    pub ingest: Option<Vec<String>>,
    /// each aggregation's value types, sorted
    pub aggregations: Option<BTreeMap<String, Vec<String>>>,
    pub remote_cluster_server: Option<BoundAddress>,
}

fn read_optional<T>(input: &mut StreamIn<'_>, read: impl FnOnce(&mut StreamIn<'_>) -> Result<T>) -> Result<Option<T>> {
    if input.read_bool()? {
        Ok(Some(read(input)?))
    } else {
        Ok(None)
    }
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
        out.write_vint(self.component_versions.len() as i32);
        for (name, version) in &self.component_versions {
            out.write_string(name);
            out.write_vint(*version);
        }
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
        write_optional(out, &self.jvm, |out, jvm| jvm.write(out));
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
            t.address.write(out);
            out.write_vint(t.profiles.len() as i32);
            for (name, address) in &t.profiles {
                out.write_string(name);
                address.write(out);
            }
        });
        write_optional(out, &self.http, |out, (address, max_content_length)| {
            address.write(out);
            out.write_long(*max_content_length);
        });
        write_optional(out, &self.plugins, |out, p| {
            out.write_vint(p.plugins.len() as i32);
            for p in &p.plugins {
                p.descriptor.write(out);
                out.write_bool(p.official);
                write_optional(out, &p.api, |out, api| {
                    out.write_string_collection(&api.legacy_interfaces);
                    out.write_string_collection(&api.legacy_methods);
                });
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
        write_optional(out, &self.remote_cluster_server, |out, a| a.write(out));
    }

    /// NodeInfo(StreamInput): a node's answer to the node level request
    pub fn read(body: &[u8]) -> Result<NodeInfo> {
        let mut input = StreamIn::new(body);
        let info = Self::read_from(&mut input)?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the node info of [{}] has {} bytes left after its end", info.node.name, input.remaining())));
        }
        Ok(info)
    }

    /// NodeInfo(StreamInput) within a message
    pub fn read_from(input: &mut StreamIn<'_>) -> Result<NodeInfo> {
        let node = DiscoveryNode::read(input)?;
        let version = input.read_string()?;
        let compatibility_versions = CompatibilityVersions::read(input)?;
        let index_version = input.read_vint()?;
        let n = input.read_count()?;
        let mut component_versions = Vec::with_capacity(n);
        for _ in 0..n {
            component_versions.push((input.read_string()?, input.read_vint()?));
        }
        let build = Build {
            flavor: input.read_string()?,
            build_type: input.read_string()?,
            hash: input.read_string()?,
            date: input.read_string()?,
            version: input.read_string()?,
            qualifier: input.read_optional_string()?,
            snapshot: input.read_bool()?,
            min_wire_compat_version: input.read_string()?,
            min_index_compat_version: input.read_string()?,
            display_string: input.read_string()?,
        };
        let total_indexing_buffer = read_optional(input, |i| i.read_long())?;
        let settings = read_optional(input, |i| crate::index_metadata::read_settings(i, "the node settings"))?;
        let os = read_optional(input, |i| {
            Ok(OsInfo {
                refresh_interval_ms: i.read_long()?,
                available_processors: i.read_int()?,
                allocated_processors: i.read_double()?,
                name: i.read_optional_string()?,
                pretty_name: i.read_optional_string()?,
                arch: i.read_optional_string()?,
                version: i.read_optional_string()?,
            })
        })?;
        let process =
            read_optional(input, |i| Ok(ProcessInfo { refresh_interval_ms: i.read_long()?, id: i.read_long()?, mlockall: i.read_bool()? }))?;
        let jvm = read_optional(input, JvmInfo::read)?;
        let thread_pool = read_optional(input, |i| {
            let n = i.read_count()?;
            let mut pools = Vec::with_capacity(n);
            for _ in 0..n {
                pools.push(ThreadPoolInfo {
                    name: i.read_string()?,
                    pool_type: i.read_string()?,
                    min: i.read_int()?,
                    max: i.read_int()?,
                    keep_alive: read_optional(i, read_time_value)?,
                    queue_size: i.read_optional_vlong()?,
                });
            }
            Ok(pools)
        })?;
        let transport = read_optional(input, |i| {
            let address = BoundAddress::read(i)?;
            let n = i.read_count()?;
            let mut profiles = Vec::with_capacity(n);
            for _ in 0..n {
                profiles.push((i.read_string()?, BoundAddress::read(i)?));
            }
            Ok(TransportInfo { address, profiles })
        })?;
        let http = read_optional(input, |i| Ok((BoundAddress::read(i)?, i.read_long()?)))?;
        let plugins = read_optional(input, |i| {
            let n = i.read_count()?;
            let mut plugins = Vec::with_capacity(n);
            for _ in 0..n {
                let descriptor = PluginDescriptor::read(i)?;
                let official = i.read_bool()?;
                let api = read_optional(i, |i| {
                    Ok(PluginApiInfo { legacy_interfaces: i.read_string_collection()?, legacy_methods: i.read_string_collection()? })
                })?;
                plugins.push(PluginRuntimeInfo { descriptor, official, api });
            }
            let n = i.read_count()?;
            let mut modules = Vec::with_capacity(n);
            for _ in 0..n {
                modules.push(PluginDescriptor::read(i)?);
            }
            Ok(PluginsAndModules { plugins, modules })
        })?;
        // IngestInfo: a TreeSet of the processor types
        let ingest = read_optional(input, |i| {
            let n = i.read_count()?;
            let mut types = Vec::with_capacity(n);
            for _ in 0..n {
                types.push(i.read_string()?);
            }
            types.sort();
            types.dedup();
            Ok(types)
        })?;
        // AggregationInfo: a TreeMap of TreeSets
        let aggregations = read_optional(input, |i| {
            let n = i.read_count()?;
            let mut aggs = BTreeMap::new();
            for _ in 0..n {
                let name = i.read_string()?;
                let mut types = i.read_string_collection()?;
                types.sort();
                types.dedup();
                aggs.insert(name, types);
            }
            Ok(aggs)
        })?;
        let remote_cluster_server = read_optional(input, BoundAddress::read)?;
        Ok(NodeInfo {
            node,
            version,
            compatibility_versions,
            index_version,
            component_versions,
            build,
            total_indexing_buffer,
            settings,
            os,
            process,
            jvm,
            thread_pool,
            transport,
            http,
            plugins,
            ingest,
            aggregations,
            remote_cluster_server,
        })
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    // A node info request and answer an Elasticsearch 9.6.0 node sent
    // and gave (all metrics). The answer was read, stripped of the
    // host's own details, extension names and most pools, modules and
    // processors, and written back: writing the answer as read gave its
    // bytes unchanged.
    #[test]
    fn a_node_info_request_of_all_metrics_reads() {
        let metrics = read_request(include_bytes!("../testdata/node_info_request.bin")).unwrap();
        assert_eq!(metrics.len(), 12);
        for m in ["jvm", "settings", "indices", "remote_cluster_server", "aggregations"] {
            assert!(metrics.iter().any(|x| x == m), "{m}");
        }
    }

    #[test]
    fn a_node_s_answer_reads_and_writes_back() {
        let bytes = include_bytes!("../testdata/node_info_response.bin");
        let info = NodeInfo::read(bytes).unwrap();
        assert_eq!(info.node.name, "es3");
        assert_eq!(info.version, "9.6.0");
        assert_eq!(info.build.build_type, "zip");
        assert_eq!(info.component_versions, vec![("component_version".to_string(), 1000099)]);
        assert!(info.total_indexing_buffer.unwrap() > 0);
        let jvm = info.jvm.as_ref().unwrap();
        assert_eq!(jvm.vm_name, "OpenJDK 64-Bit Server VM");
        assert_eq!(jvm.mem.heap_max, 536_870_912);
        assert_eq!(jvm.gc_collectors, vec!["G1 Young Generation", "G1 Concurrent GC", "G1 Old Generation"]);
        assert_eq!(jvm.using_bundled_jdk, Some(true));
        let transport = info.transport.as_ref().unwrap();
        assert_eq!(transport.address.publish.port, 9362);
        assert!(transport.profiles.is_empty());
        assert_eq!(info.http.as_ref().unwrap().1, 104_857_600);
        let pools = info.thread_pool.as_ref().unwrap();
        let search = pools.iter().find(|p| p.name == "search").unwrap();
        assert_eq!(search.pool_type, "fixed");
        assert_eq!(search.queue_size, Some(31_000));
        let generic = pools.iter().find(|p| p.name == "generic").unwrap();
        assert_eq!(generic.keep_alive, Some(TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }));
        assert_eq!(info.plugins.as_ref().unwrap().modules.len(), 4);
        assert_eq!(info.ingest.as_ref().unwrap(), &vec!["remove".to_string(), "rename".to_string(), "set".to_string(), "split".to_string()]);
        assert_eq!(info.aggregations.as_ref().unwrap()["terms"], vec!["boolean", "date", "keyword", "numeric"]);
        assert!(info.remote_cluster_server.is_none());
        let mut out = StreamOut::new();
        info.write(&mut out);
        assert!(out.into_bytes() == bytes.to_vec());
    }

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
            component_versions: Vec::new(),
            build,
            total_indexing_buffer: None,
            settings: None,
            os: None,
            process: None,
            jvm: None,
            thread_pool: None,
            transport: None,
            http: None,
            plugins: None,
            ingest: None,
            aggregations: None,
            remote_cluster_server: None,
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
