// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-net/
// No Elastic source code consulted.
//
// The java.net values a Java server shows when it resolves and binds
// addresses: an InetAddress (its family and bytes, an optional host name
// and scope, the hash code, equality, the address-class predicates and the
// text forms), InetAddress.getAllByName over literals and the system
// resolver, and the machine's network interfaces as NetworkInterface lists
// them. The behaviour is that of the JDK bundled with the server
// (specs/jdk-net/README.md pins it).

pub mod idn;
mod interfaces;
mod literal;
pub mod url_codec;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};

pub use interfaces::NetworkInterface;

/// The scope of an IPv6 address (inetaddress.md §1): a numeric scope id,
/// or the interface the address was built from or names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Id(u32),
    /// the interface's name, and the scope id a socket needs for it
    Interface { name: String, id: u32 },
}

/// An Inet4Address or Inet6Address.
#[derive(Debug, Clone)]
pub struct InetAddress {
    /// 4 bytes for IPv4, 16 for IPv6
    bytes: Vec<u8>,
    host: Option<String>,
    scope: Option<Scope>,
}

/// Equality takes the family and the bytes only (inetaddress.md §3).
impl PartialEq for InetAddress {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

impl Eq for InetAddress {}

impl InetAddress {
    /// An address from its bytes without a host name: 16 bytes of an
    /// IPv4-mapped address become the IPv4 address (§1.1).
    pub fn from_bytes(bytes: &[u8]) -> InetAddress {
        let bytes = match bytes {
            [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, a, b, c, d] => vec![*a, *b, *c, *d],
            other => other.to_vec(),
        };
        InetAddress { bytes, host: None, scope: None }
    }

    pub fn from_ip(ip: IpAddr) -> InetAddress {
        match ip {
            IpAddr::V4(v4) => InetAddress::from_bytes(&v4.octets()),
            IpAddr::V6(v6) => InetAddress::from_bytes(&v6.octets()),
        }
    }

    pub fn with_host(mut self, host: &str) -> InetAddress {
        self.host = Some(host.to_string());
        self
    }

    pub fn with_scope(mut self, scope: Scope) -> InetAddress {
        if self.is_ipv6() {
            self.scope = Some(scope);
        }
        self
    }

    /// getAddress()
    pub fn address(&self) -> Vec<u8> {
        self.bytes.clone()
    }

    pub fn address_len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_ipv6(&self) -> bool {
        self.bytes.len() == 16
    }

    pub fn scope(&self) -> Option<&Scope> {
        self.scope.as_ref()
    }

    /// hashCode() (§2): IPv4 the bytes as a big-endian int; IPv6 the sum of
    /// four words, each built from its four bytes taken as signed values.
    pub fn hash_code(&self) -> i32 {
        if !self.is_ipv6() {
            return i32::from_be_bytes([self.bytes[0], self.bytes[1], self.bytes[2], self.bytes[3]]);
        }
        let mut hash = 0i32;
        for group in self.bytes.chunks(4) {
            let mut w = 0i32;
            for &b in group {
                w = w.wrapping_mul(256).wrapping_add(b as i8 as i32);
            }
            hash = hash.wrapping_add(w);
        }
        hash
    }

    /// isAnyLocalAddress
    pub fn is_any_local(&self) -> bool {
        self.bytes.iter().all(|&b| b == 0)
    }

    /// isLoopbackAddress: 127/8, or ::1 exactly
    pub fn is_loopback(&self) -> bool {
        if self.is_ipv6() {
            self.bytes[..15].iter().all(|&b| b == 0) && self.bytes[15] == 1
        } else {
            self.bytes[0] == 127
        }
    }

    /// isLinkLocalAddress: 169.254/16, fe80::/10
    pub fn is_link_local(&self) -> bool {
        if self.is_ipv6() {
            self.bytes[0] == 0xfe && self.bytes[1] & 0xc0 == 0x80
        } else {
            self.bytes[0] == 169 && self.bytes[1] == 254
        }
    }

    /// isSiteLocalAddress: 10/8, 172.16/12, 192.168/16, fec0::/10
    pub fn is_site_local(&self) -> bool {
        if self.is_ipv6() {
            self.bytes[0] == 0xfe && self.bytes[1] & 0xc0 == 0xc0
        } else {
            let b = &self.bytes;
            b[0] == 10 || (b[0] == 172 && b[1] & 0xf0 == 16) || (b[0] == 192 && b[1] == 168)
        }
    }

    /// isMulticastAddress: 224/4, ff00::/8
    pub fn is_multicast(&self) -> bool {
        if self.is_ipv6() {
            self.bytes[0] == 0xff
        } else {
            self.bytes[0] & 0xf0 == 0xe0
        }
    }

    /// getHostAddress() (§6.1): dotted IPv4; IPv6 in full form (eight
    /// lowercase hex groups, no compression), then `%` and the scope.
    pub fn host_address(&self) -> String {
        if !self.is_ipv6() {
            let b = &self.bytes;
            return format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]);
        }
        let groups: Vec<String> =
            self.bytes.chunks(2).map(|g| format!("{:x}", u16::from_be_bytes([g[0], g[1]]))).collect();
        let mut s = groups.join(":");
        match &self.scope {
            Some(Scope::Id(id)) => s.push_str(&format!("%{id}")),
            Some(Scope::Interface { name, .. }) => s.push_str(&format!("%{name}")),
            None => {}
        }
        s
    }

    /// toString(): the host name (or nothing), `/`, getHostAddress()
    pub fn to_java_string(&self) -> String {
        format!("{}/{}", self.host.as_deref().unwrap_or(""), self.host_address())
    }

    /// InetSocketAddress.getHostString(): the host name, else the literal
    /// text (resolution.md §6)
    pub fn host_string(&self) -> String {
        self.host.clone().unwrap_or_else(|| self.host_address())
    }

    pub fn ip(&self) -> IpAddr {
        if self.is_ipv6() {
            let mut b = [0u8; 16];
            b.copy_from_slice(&self.bytes);
            IpAddr::V6(Ipv6Addr::from(b))
        } else {
            IpAddr::V4(Ipv4Addr::new(self.bytes[0], self.bytes[1], self.bytes[2], self.bytes[3]))
        }
    }

    /// The socket address of this address and a port, with the scope id
    /// an IPv6 socket needs.
    pub fn socket_addr(&self, port: u16) -> SocketAddr {
        match self.ip() {
            IpAddr::V4(v4) => SocketAddr::V4(SocketAddrV4::new(v4, port)),
            IpAddr::V6(v6) => {
                let scope_id = match &self.scope {
                    Some(Scope::Id(id)) | Some(Scope::Interface { id, .. }) => *id,
                    None => 0,
                };
                SocketAddr::V6(SocketAddrV6::new(v6, port, 0, scope_id))
            }
        }
    }

    /// InetAddress.getAllByName (resolution.md §1): the empty name is the
    /// loopback address; literals are parsed without a lookup; an
    /// ambiguous IPv4 literal is refused; anything else goes to the
    /// system resolver. Errors are UnknownHostException messages.
    pub fn get_all_by_name(host: &str) -> Result<Vec<InetAddress>, String> {
        if host.is_empty() {
            return Ok(vec![loopback_address()]);
        }
        if let Some(inner) = host.strip_prefix('[') {
            let Some(inner) = inner.strip_suffix(']') else {
                return Err(format!("{host}: invalid IPv6 address literal"));
            };
            if !inner.contains(':') {
                return Err(format!("{host}: invalid IPv6 address literal"));
            }
            return literal::ipv6_with_scope(inner, host).map(|a| vec![a]);
        }
        if let Some(b) = literal::strict_ipv4(host) {
            return Ok(vec![InetAddress::from_bytes(&b)]);
        }
        if host.contains(':') {
            return literal::ipv6_with_scope(host, host).map(|a| vec![a]);
        }
        if literal::ambiguous_ipv4(host) {
            return Err(host.to_string());
        }
        resolve(host)
    }
}

/// getLoopbackAddress() with the default address preference: localhost/127.0.0.1
pub fn loopback_address() -> InetAddress {
    InetAddress::from_bytes(&[127, 0, 0, 1]).with_host("localhost")
}

/// The java.net.preferIPv6Addresses system property: this process has no
/// system properties, so its default (false: IPv4 addresses first).
pub fn prefer_ipv6_addresses() -> bool {
    false
}

/// The system resolver under the default lookup policy (IPv4 addresses
/// first, each family in the resolver's order); each result carries the
/// name as given.
fn resolve(host: &str) -> Result<Vec<InetAddress>, String> {
    use std::net::ToSocketAddrs;
    let found: Vec<IpAddr> = match (host, 0u16).to_socket_addrs() {
        Ok(addrs) => addrs.map(|a| a.ip()).collect(),
        Err(_) => return Err(resolver_failure(host)),
    };
    if found.is_empty() {
        return Err(resolver_failure(host));
    }
    let mut out: Vec<InetAddress> = Vec::new();
    for ip in found.iter().filter(|ip| ip.is_ipv4()).chain(found.iter().filter(|ip| ip.is_ipv6())) {
        let a = InetAddress::from_ip(*ip).with_host(host);
        if !out.iter().any(|o| o == &a && o.is_ipv6() == a.is_ipv6()) {
            out.push(a);
        }
    }
    Ok(out)
}

/// The resolver's failure message (resolution.md §3)
fn resolver_failure(host: &str) -> String {
    if cfg!(windows) {
        format!("No such host is known ({host})")
    } else {
        format!("{host}: Name or service not known")
    }
}

/// Arrays.toString of an InetAddress[] (inetaddress.md §6.3)
pub fn array_to_string(addresses: &[InetAddress]) -> String {
    let items: Vec<String> = addresses.iter().map(InetAddress::to_java_string).collect();
    format!("[{}]", items.join(", "))
}

/// The message of String.substring's StringIndexOutOfBoundsException (misc.md §1)
pub fn substring_out_of_bounds(begin: usize, end: usize, length: usize) -> String {
    format!("Range [{begin}, {end}) out of bounds for length {length}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(host: &str) -> InetAddress {
        let mut all = InetAddress::get_all_by_name(host).unwrap_or_else(|e| panic!("{host}: {e}"));
        assert_eq!(all.len(), 1, "{host}");
        all.remove(0)
    }

    #[test]
    fn hash_codes_follow_the_spec_table() {
        for (literal, hash) in [
            ("127.0.0.1", 2130706433),
            ("::1", 1),
            ("0.0.0.0", 0),
            ("::", 0),
            ("10.0.0.1", 167772161),
            ("192.168.1.10", -1062731510),
            ("172.16.0.5", -1408237563),
            ("169.254.3.4", -1442970876),
            ("255.255.255.255", -1),
            ("fe80::1", -41943039),
            ("fe80::1%1", -41943039),
            ("2001:db8::ff00:42:8329", 541232865),
            ("::ffff:1.2.3.4", 16909060),
            ("::1.2.3.4", 16909060),
            ("ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", -67372036),
            ("::80", -128),
            ("::ff", -1),
            ("2001:db8::1", 536939705),
        ] {
            assert_eq!(one(literal).hash_code(), hash, "{literal}");
        }
    }

    #[test]
    fn values_and_text_follow_the_spec() {
        assert!(!one("::ffff:1.2.3.4").is_ipv6());
        assert!(one("::1.2.3.4").is_ipv6());
        assert_eq!(one("fe80::1%1"), one("fe80::1%2"));
        assert_eq!(one("127.0.0.1"), one("::ffff:127.0.0.1"));
        assert_ne!(one("1.2.3.4"), one("::1.2.3.4"));
        for (literal, text) in [
            ("127.0.0.1", "/127.0.0.1"),
            ("007.008.009.010", "/7.8.9.10"),
            ("::1", "/0:0:0:0:0:0:0:1"),
            ("[::1]", "/0:0:0:0:0:0:0:1"),
            ("2001:0DB8:0000:0000:0000:0000:0000:0001", "/2001:db8:0:0:0:0:0:1"),
            ("1080::8:800:200C:417A", "/1080:0:0:0:8:800:200c:417a"),
            ("fe80::1%01", "/fe80:0:0:0:0:0:0:1%1"),
            ("fe80::1%0", "/fe80:0:0:0:0:0:0:1%0"),
            ("::1.2.3.4", "/0:0:0:0:0:0:102:304"),
            ("127.1", "/127.0.0.1"),
            ("1.2.3", "/1.2.0.3"),
            ("1", "/0.0.0.1"),
            ("127.0.257", "/127.0.1.1"),
            ("2130706433", "/127.0.0.1"),
            ("4294967295", "/255.255.255.255"),
            ("1:2:3:4:5:6:7::", "/1:2:3:4:5:6:7:0"),
            ("1:2:3:4:5:6:1.2.3.4", "/1:2:3:4:5:6:102:304"),
            ("00001:2:3:4:5:6:7:8", "/1:2:3:4:5:6:7:8"),
            ("::017.0.0.1", "/0:0:0:0:0:0:1100:1"),
            ("::ffff:017.0.0.1", "/17.0.0.1"),
            ("::ffff:7f00:1", "/127.0.0.1"),
        ] {
            assert_eq!(one(literal).to_java_string(), text, "{literal}");
        }
        assert_eq!(one("").to_java_string(), "localhost/127.0.0.1");
        assert_eq!(one("::1").host_string(), "0:0:0:0:0:0:0:1");
    }

    #[test]
    fn bad_literals_fail_as_the_spec_lists() {
        for (input, message) in [
            ("[::1", "[::1: invalid IPv6 address literal"),
            ("::1]", "::1]: invalid IPv6 address literal"),
            ("[127.0.0.1]", "[127.0.0.1]: invalid IPv6 address literal"),
            ("[]", "[]: invalid IPv6 address literal"),
            (":::", ":::: invalid IPv6 address literal"),
            ("1::2::3", "1::2::3: invalid IPv6 address literal"),
            ("12345::", "12345::: invalid IPv6 address literal"),
            ("::ffff:1.2.3", "::ffff:1.2.3: invalid IPv6 address literal"),
            ("[::1]:80", "[::1]:80: invalid IPv6 address literal"),
            ("fe80::1%", "fe80::1%: invalid IPv6 address literal"),
            ("::ffff:1.2.3.4%1", "::ffff:1.2.3.4%1: invalid IPv4-mapped address"),
            ("fe80::1%-1", "no such interface -1"),
            ("::1%2147483648", "no such interface 2147483648"),
            ("fe80::1%1%2", "no such interface 1%2"),
            ("0x7f.0.0.1", "0x7f.0.0.1"),
            ("1.2.3.0256", "1.2.3.0256"),
            ("017700000001", "017700000001"),
            ("0000000001.2.3.4", "0000000001.2.3.4"),
        ] {
            assert_eq!(InetAddress::get_all_by_name(input), Err(message.to_string()), "{input}");
        }
        // not literals, not ambiguous: the resolver's
        assert!(!literal::ambiguous_ipv4("1.2.3.256"));
        assert!(!literal::ambiguous_ipv4("0x100.0.0.1"));
        assert!(!literal::ambiguous_ipv4("0x"));
        assert!(literal::strict_ipv4("000000001.2.3.4").is_some());
        assert!(literal::strict_ipv4("1.2.3.4.").is_none());
    }

    #[test]
    fn predicates_take_the_bytes_only() {
        assert!(one("127.0.0.2").is_loopback());
        assert!(!one("::127.0.0.1").is_loopback());
        assert!(one("::ffff:127.0.0.1").is_loopback());
        assert!(one("fec0::1").is_site_local());
        assert!(!one("fc00::1").is_site_local());
        assert!(one("172.31.255.255").is_site_local());
        assert!(!one("172.32.0.0").is_site_local());
        assert!(one("febf:ffff::").is_link_local());
        assert!(!one("fec0::").is_link_local());
        assert!(one("239.255.255.255").is_multicast());
        assert!(!one("240.0.0.0").is_multicast());
        assert!(one("::ffff:0.0.0.0").is_any_local());
        assert_eq!(substring_out_of_bounds(1, 0, 1), "Range [1, 0) out of bounds for length 1");
        assert_eq!(array_to_string(&[one("127.0.0.1"), one("::1")]), "[/127.0.0.1, /0:0:0:0:0:0:0:1]");
    }
}
