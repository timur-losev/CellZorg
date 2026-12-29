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

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use es_codec::stream::{StreamIn, StreamOut};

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
    /// The address of a socket (its host string the IP as text).
    pub fn of(a: &SocketAddr) -> TransportAddress {
        let address = match a.ip() {
            IpAddr::V4(v4) => v4.octets().to_vec(),
            IpAddr::V6(v6) => v6.octets().to_vec(),
        };
        TransportAddress { address, host_string: a.ip().to_string(), port: a.port() as i32 }
    }

    /// TransportAddress(StreamInput)
    pub fn read(input: &mut StreamIn<'_>) -> es_codec::stream::Result<TransportAddress> {
        let len = input.read_byte()? as usize;
        if len != 4 && len != 16 {
            return Err(es_codec::stream::StreamError(format!("addr is of illegal length: {len}")));
        }
        let address = input.read_bytes(len)?.to_vec();
        let host_string = input.read_string()?;
        let port = input.read_int()?;
        Ok(TransportAddress { address, host_string, port })
    }

    /// The socket address it names.
    pub fn socket_addr(&self) -> SocketAddr {
        let ip = match self.address.len() {
            4 => IpAddr::V4(Ipv4Addr::new(self.address[0], self.address[1], self.address[2], self.address[3])),
            _ => {
                let mut b = [0u8; 16];
                b.copy_from_slice(&self.address[..16]);
                IpAddr::V6(Ipv6Addr::from(b))
            }
        };
        SocketAddr::new(ip, self.port as u16)
    }

    /// TransportAddress.toString: NetworkAddress.format
    pub fn describe(&self) -> String {
        match self.socket_addr() {
            SocketAddr::V4(v4) => format!("{}:{}", v4.ip(), v4.port()),
            SocketAddr::V6(v6) => format!("[{}]:{}", v6.ip(), v6.port()),
        }
    }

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
    /// DiscoveryNode(StreamInput): the roles in their sorted set order
    /// (by name; an unknown role keeps its abbreviation, which this node
    /// does not keep: it writes none for it).
    pub fn read(input: &mut StreamIn<'_>) -> es_codec::stream::Result<DiscoveryNode> {
        let name = input.read_string()?;
        let id = input.read_string()?;
        let ephemeral_id = input.read_string()?;
        let host_name = input.read_string()?;
        let host_address = input.read_string()?;
        let address = TransportAddress::read(input)?;
        let n = input.read_vint()?;
        let mut attributes = Vec::new();
        for _ in 0..n.max(0) {
            attributes.push((input.read_string()?, input.read_string()?));
        }
        let n = input.read_vint()?;
        let mut roles = Vec::new();
        for _ in 0..n.max(0) {
            roles.push(input.read_string()?);
            input.read_string()?;
            input.read_bool()?;
        }
        roles.sort();
        Ok(DiscoveryNode {
            name,
            id,
            ephemeral_id,
            host_name,
            host_address,
            address,
            attributes,
            roles,
            version: input.read_vint()?,
            min_index_version: input.read_vint()?,
            min_read_only_index_version: input.read_vint()?,
            max_index_version: input.read_vint()?,
            external_id: input.read_string()?,
        })
    }

    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }

    /// DiscoveryNode.canContainData: a role that can
    pub fn can_contain_data(&self) -> bool {
        self.roles.iter().any(|r| role_info(r).is_some_and(|(_, data)| data))
    }

    /// DiscoveryNode.toString
    pub fn describe(&self) -> String {
        let mut s = self.describe_without_attributes();
        if !self.attributes.is_empty() {
            let pairs: Vec<String> = self.attributes.iter().map(|(k, v)| format!("{k}={v}")).collect();
            s.push_str(&format!("{{{}}}", pairs.join(", ")));
        }
        s
    }

    /// DiscoveryNode.descriptionWithoutAttributes
    pub fn describe_without_attributes(&self) -> String {
        let mut s = String::new();
        if !self.name.is_empty() {
            s.push_str(&format!("{{{}}}", self.name));
        }
        s.push_str(&format!("{{{}}}{{{}}}", self.id, self.ephemeral_id));
        if !self.external_id.is_empty() {
            s.push_str(&format!("{{{}}}", self.external_id));
        }
        s.push_str(&format!("{{{}}}{{{}}}", self.host_name, self.address.describe()));
        if !self.roles.is_empty() {
            let mut abbreviations: Vec<&str> = self.roles.iter().map(|r| role_info(r).map_or("", |(a, _)| a)).collect();
            abbreviations.sort();
            s.push_str(&format!("{{{}}}", abbreviations.concat()));
        }
        s.push_str(&format!(
            "{{{}}}{{{}-{}}}",
            version_string(self.version),
            self.min_index_version,
            self.max_index_version
        ));
        s
    }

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

/// Version.toString of a version id (major, minor, revision; a build
/// below 99 is a pre-release, which no released node has).
pub fn version_string(id: i32) -> String {
    format!("{}.{}.{}", id / 1_000_000, id / 10_000 % 100, id / 100 % 100)
}

/// Version.isCompatible(Version.CURRENT, version) for this 9.6.0 node: a
/// version from the last minor series of the previous major (8.19.0, the
/// minimum compatibility version) up to the next major (whose minimum
/// compatibility version this node computes as its own minor series).
pub fn is_compatible_version(id: i32) -> bool {
    (8_19_00_99..11_00_00_00).contains(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_reads_back() {
        let node = DiscoveryNode {
            name: "n".into(),
            id: "id1".into(),
            ephemeral_id: "e".into(),
            host_name: "127.0.0.1".into(),
            host_address: "127.0.0.1".into(),
            address: TransportAddress::of(&"127.0.0.1:9300".parse().unwrap()),
            attributes: vec![("a".into(), "b".into())],
            roles: vec!["data".into(), "master".into()],
            version: 9_06_00_99,
            min_index_version: 8_00_00_99,
            min_read_only_index_version: 7_00_00_99,
            max_index_version: 9_000_000,
            external_id: "n".into(),
        };
        let mut out = StreamOut::new();
        node.write_to(&mut out);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(DiscoveryNode::read(&mut input).unwrap(), node);
        assert_eq!(input.remaining(), 0);
        assert_eq!(node.describe(), "{n}{id1}{e}{n}{127.0.0.1}{127.0.0.1:9300}{dm}{9.6.0}{8000099-9000000}{a=b}");
        assert!(node.can_contain_data());
        assert!(is_compatible_version(8_19_03_99) && !is_compatible_version(8_18_00_99));
    }
}
