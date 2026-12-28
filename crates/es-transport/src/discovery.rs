// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/node/DiscoveryNode.java (writeTo)
//   cluster/node/DiscoveryNodeRole.java (the built-in roles' names,
//     abbreviations and whether they hold data)
//   common/transport/TransportAddress.java (writeTo)
//   cluster/ClusterName.java (writeTo)
//   Version.java, index/IndexVersion.java (writeVersion: a vint id)
//
// A node as the transport protocol describes it: names, ids, host,
// transport address, attributes, roles and versions.

use es_codec::stream::StreamOut;

/// DiscoveryNodeRole: the abbreviation and canContainData of a built-in
/// role.
pub fn role_info(name: &str) -> Option<(&'static str, bool)> {
    Some(match name {
        "data" => ("d", true),
        "data_content" => ("s", true),
        "data_hot" => ("h", true),
        "data_warm" => ("w", true),
        "data_cold" => ("c", true),
        "data_frozen" => ("f", true),
        "ingest" => ("i", false),
        "master" => ("m", false),
        "voting_only" => ("v", false),
        "remote_cluster_client" => ("r", false),
        "ml" => ("l", false),
        "transform" => ("t", false),
        "index" => ("I", true),
        "search" => ("S", true),
        _ => return None,
    })
}

/// A TransportAddress: the address bytes (4 or 16), the host string and
/// the port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportAddress {
    pub address: Vec<u8>,
    pub host_string: String,
    pub port: i32,
}

impl TransportAddress {
    /// TransportAddress.writeTo: no scope id goes on the wire
    pub fn write_to(&self, out: &mut StreamOut) {
        out.write_byte(self.address.len() as u8);
        out.write_bytes(&self.address);
        out.write_string(&self.host_string);
        out.write_int(self.port);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryNode {
    pub name: String,
    pub id: String,
    pub ephemeral_id: String,
    pub host_name: String,
    pub host_address: String,
    pub address: TransportAddress,
    /// in the order the node holds them
    pub attributes: Vec<(String, String)>,
    /// role names, sorted
    pub roles: Vec<String>,
    pub version: i32,
    pub min_index_version: i32,
    pub min_read_only_index_version: i32,
    pub max_index_version: i32,
    pub external_id: String,
}

impl DiscoveryNode {
    /// DiscoveryNode.writeTo
    pub fn write_to(&self, out: &mut StreamOut) {
        out.write_string(&self.name);
        out.write_string(&self.id);
        out.write_string(&self.ephemeral_id);
        out.write_string(&self.host_name);
        out.write_string(&self.host_address);
        self.address.write_to(out);
        out.write_vint(self.attributes.len() as i32);
        for (k, v) in &self.attributes {
            out.write_string(k);
            out.write_string(v);
        }
        out.write_vint(self.roles.len() as i32);
        for role in &self.roles {
            let (abbreviation, data) = role_info(role).unwrap_or(("", false));
            out.write_string(role);
            out.write_string(abbreviation);
            out.write_bool(data);
        }
        out.write_vint(self.version);
        out.write_vint(self.min_index_version);
        out.write_vint(self.min_read_only_index_version);
        out.write_vint(self.max_index_version);
        out.write_string(&self.external_id);
    }
}
