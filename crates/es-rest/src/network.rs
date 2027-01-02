// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/network/NetworkService.java,
//   server/src/main/java/org/elasticsearch/common/network/NetworkUtils.java,
//   server/src/main/java/org/elasticsearch/common/network/NetworkAddress.java,
//   server/src/main/java/org/elasticsearch/common/transport/PortsRange.java,
//   server/src/main/java/org/elasticsearch/common/transport/BoundTransportAddress.java,
//   server/src/main/java/org/elasticsearch/http/HttpTransportSettings.java,
//   server/src/main/java/org/elasticsearch/http/HttpInfo.java,
//   server/src/main/java/org/elasticsearch/http/AbstractHttpServerTransport.java
//     (bindServer, bindAddress, resolvePublishPort)
//   server/src/main/java/org/elasticsearch/transport/TransportSettings.java,
//   server/src/main/java/org/elasticsearch/transport/TransportInfo.java,
//   server/src/main/java/org/elasticsearch/transport/TcpTransport.java
//     (bindServer, bindToPort, createBoundTransportAddress,
//     resolvePublishPort, ProfileSettings)
//   server/src/main/java/org/elasticsearch/common/network/NetworkModule.java
//     (the type settings, getTransportSupplier, getHttpServerTransportSupplier)
//   server/src/main/java/org/elasticsearch/node/Node.java (mergePluginSettings)
//   modules/transport-netty4/src/main/java/org/elasticsearch/transport/netty4/Netty4Plugin.java
//     (getSettings, additionalSettings, the netty4 type names)
//
// Where the transport layer listens follows the same rules with the
// `transport.*` settings, its default port range 9300-9399.
//
// Where the HTTP server listens and the address it publishes: the host
// settings (`http.bind_host` and `http.publish_host`, falling back to
// `http.host`, then to `network.bind_host` and `network.publish_host`,
// which fall back to `network.host`) resolved into addresses, each bound
// on the first free port of `http.port`. The JDK's part (address
// predicates, hash codes, name lookups, the machine's interfaces) comes
// from cr-java-net.

use std::net::{SocketAddr, TcpListener};

use cr_java_net::{InetAddress, NetworkInterface};

/// NetworkService.DEFAULT_NETWORK_HOST
pub const DEFAULT_NETWORK_HOST: &str = "_local_";
/// HttpTransportSettings.SETTING_HTTP_PORT's default
pub const DEFAULT_HTTP_PORT: &str = "9200-9300";

/// The node settings that place the HTTP server.
#[derive(Debug, Clone)]
pub struct HttpNetworkSettings {
    pub network_host: Option<String>,
    pub network_bind_host: Option<String>,
    pub network_publish_host: Option<String>,
    pub http_host: Option<String>,
    pub http_bind_host: Option<String>,
    pub http_publish_host: Option<String>,
    /// `http.port`, a PortsRange
    pub port: Option<String>,
    /// `http.publish_port` (-1: the bound port)
    pub publish_port: i32,
}

impl Default for HttpNetworkSettings {
    fn default() -> Self {
        HttpNetworkSettings {
            network_host: None,
            network_bind_host: None,
            network_publish_host: None,
            http_host: None,
            http_bind_host: None,
            http_publish_host: None,
            port: None,
            publish_port: -1,
        }
    }
}

/// The node setting keys this module reads.
pub const KEYS: &[&str] = &[
    "network.host",
    "network.bind_host",
    "network.publish_host",
    "http.host",
    "http.bind_host",
    "http.publish_host",
    "http.port",
    "http.publish_port",
];

/// Settings.getAsList of a value given as one string: split on commas
/// (String.split, trailing empty parts dropped), each part trimmed. A YAML
/// list reaches the node settings joined with commas.
fn as_list(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw.filter(|r| !r.is_empty()) else {
        return Vec::new();
    };
    let mut parts: Vec<&str> = raw.split(',').collect();
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts.into_iter().map(|p| p.trim().to_string()).collect()
}

impl HttpNetworkSettings {
    /// Takes the setting if it is one of [`KEYS`]; false otherwise.
    pub fn accept(&mut self, key: &str, value: &str) -> Result<bool, String> {
        let slot = match key {
            "network.host" => &mut self.network_host,
            "network.bind_host" => &mut self.network_bind_host,
            "network.publish_host" => &mut self.network_publish_host,
            "http.host" => &mut self.http_host,
            "http.bind_host" => &mut self.http_bind_host,
            "http.publish_host" => &mut self.http_publish_host,
            "http.port" => &mut self.port,
            "http.publish_port" => {
                self.publish_port = es_index::settings::parse_int_setting(value, -1, i32::MAX as i64, key)
                    .map_err(|e| e.reason)? as i32;
                return Ok(true);
            }
            _ => return Ok(false),
        };
        *slot = Some(value.to_string());
        Ok(true)
    }

    /// SETTING_HTTP_BIND_HOST (falling back to http.host), else
    /// GLOBAL_NETWORK_BIND_HOST_SETTING (falling back to network.host)
    pub fn bind_hosts(&self) -> Vec<String> {
        Self::host_list(&self.http_bind_host, &self.http_host, &self.network_bind_host, &self.network_host)
    }

    /// SETTING_HTTP_PUBLISH_HOST, else GLOBAL_NETWORK_PUBLISH_HOST_SETTING,
    /// each with its fallback
    pub fn publish_hosts(&self) -> Vec<String> {
        Self::host_list(&self.http_publish_host, &self.http_host, &self.network_publish_host, &self.network_host)
    }

    fn host_list(own: &Option<String>, own_fallback: &Option<String>, global: &Option<String>, global_fallback: &Option<String>) -> Vec<String> {
        let pick = |a: &Option<String>, b: &Option<String>| {
            let first = as_list(a.as_deref());
            if first.is_empty() { as_list(b.as_deref()) } else { first }
        };
        let http = pick(own, own_fallback);
        if http.is_empty() { pick(global, global_fallback) } else { http }
    }

    pub fn ports(&self) -> &str {
        self.port.as_deref().unwrap_or(DEFAULT_HTTP_PORT)
    }
}

/// TransportSettings.PORT's default
pub const DEFAULT_TRANSPORT_PORT: &str = "9300-9399";

/// Netty4Plugin's transport and HTTP type (NETTY_TRANSPORT_NAME,
/// NETTY_HTTP_TRANSPORT_NAME): the one each registry holds here
pub const NETTY4: &str = "netty4";

/// Netty4Plugin.additionalSettings: the default types, under the node's
/// own settings (Node.mergePluginSettings: they override the plugins')
pub const PLUGIN_ADDITIONAL_SETTINGS: [(&str, &str); 2] = [("http.type.default", NETTY4), ("transport.type.default", NETTY4)];

/// NetworkModule's type settings and Netty4Plugin.getSettings: whether
/// `key` is one of them, its value checked as Setting.get parses it. The
/// netty settings tune Netty's event loops and buffers, which this node
/// does not run: they are read and checked, and change nothing
/// (DIVERGENCES D-0147).
pub fn accept_netty_setting(key: &str, value: &str) -> Result<bool, String> {
    let int = |min: i64| {
        es_index::settings::parse_int_setting(value, min, i32::MAX as i64, key).map(|_| true).map_err(|e| e.reason)
    };
    match key {
        // Setting.simpleString: any value (the types are checked once the
        // settings are merged, check_network_types)
        "transport.type" | "transport.type.default" | "http.type" | "http.type.default" => Ok(true),
        // Setting.intSetting without a minimum
        "http.netty.worker_count" => int(i32::MIN as i64),
        "transport.netty.worker_count" | "transport.netty.boss_count" => int(1),
        "http.netty.max_composite_buffer_components" => int(2),
        "http.netty.tls_handshakes.max_in_progress" | "http.netty.tls_handshakes.max_delayed" => int(0),
        // Setting.byteSizeSetting: ByteSizeValue.parseBytesSizeValue
        "http.netty.receive_predictor_size"
        | "transport.netty.receive_predictor_size"
        | "transport.netty.receive_predictor_min"
        | "transport.netty.receive_predictor_max" => {
            es_index::byte_size::parse_bytes_size_value(value, key).map(|_| true).map_err(|e| e.reason)
        }
        _ => Ok(false),
    }
}

/// NetworkModule.getTransportSupplier, then
/// getHttpServerTransportSupplier: the type setting when it exists, else
/// its default, names a registered type.
pub fn check_network_types(get: impl Fn(&str) -> Option<String>) -> Result<(), String> {
    for (key, default_key) in [("transport.type", "transport.type.default"), ("http.type", "http.type.default")] {
        let name = get(key).or_else(|| get(default_key)).unwrap_or_default();
        if name != NETTY4 {
            return Err(format!("Unsupported {key} [{name}]"));
        }
    }
    Ok(())
}

/// The transport settings of the default profile (TransportSettings and
/// TcpTransport.ProfileSettings): `transport.bind_host` and
/// `transport.publish_host`, falling back to `transport.host`, then to the
/// network settings; `transport.port` and `transport.publish_port`.
#[derive(Debug, Clone)]
pub struct TransportNetworkSettings {
    pub host: Option<String>,
    pub bind_host: Option<String>,
    pub publish_host: Option<String>,
    /// `transport.port`, a PortsRange
    pub port: Option<String>,
    /// `transport.publish_port` (-1: the bound port)
    pub publish_port: i32,
}

impl Default for TransportNetworkSettings {
    fn default() -> Self {
        TransportNetworkSettings { host: None, bind_host: None, publish_host: None, port: None, publish_port: -1 }
    }
}

/// The transport setting keys this module reads.
pub const TRANSPORT_KEYS: &[&str] =
    &["transport.host", "transport.bind_host", "transport.publish_host", "transport.port", "transport.publish_port"];

impl TransportNetworkSettings {
    /// Takes the setting if it is one of [`TRANSPORT_KEYS`]; false otherwise.
    pub fn accept(&mut self, key: &str, value: &str) -> Result<bool, String> {
        let slot = match key {
            "transport.host" => &mut self.host,
            "transport.bind_host" => &mut self.bind_host,
            "transport.publish_host" => &mut self.publish_host,
            "transport.port" => &mut self.port,
            "transport.publish_port" => {
                self.publish_port = es_index::settings::parse_int_setting(value, -1, i32::MAX as i64, key)
                    .map_err(|e| e.reason)? as i32;
                return Ok(true);
            }
            _ => return Ok(false),
        };
        *slot = Some(value.to_string());
        Ok(true)
    }

    pub fn ports(&self) -> &str {
        self.port.as_deref().unwrap_or(DEFAULT_TRANSPORT_PORT)
    }
}

/// PortsRange.iterate: the ports of a comma-separated list of ports and
/// ranges, in order, until `f` accepts one. Integer.parseInt failures are
/// NumberFormatExceptions.
pub fn iterate_ports(range: &str, mut f: impl FnMut(i32) -> bool) -> Result<bool, String> {
    let parse = |s: &str| -> Result<i32, String> {
        crate::ingest_doc::java_parse_int(s).ok_or_else(|| format!("java.lang.NumberFormatException: For input string: \"{s}\""))
    };
    // StringTokenizer: empty tokens are skipped
    for token in range.split(',').filter(|t| !t.is_empty()) {
        let token = token.trim();
        match token.find('-') {
            None => {
                if f(parse(token.trim())?) {
                    return Ok(true);
                }
            }
            Some(i) => {
                let start = parse(token[..i].trim())?;
                let end = parse(token[i + 1..].trim())?;
                if end < start {
                    return Err(format!("Start port [{start}] must be greater than end port [{end}]"));
                }
                for p in start..=end {
                    if f(p) {
                        return Ok(true);
                    }
                }
            }
        }
    }
    Ok(false)
}

/// InetAddresses.toAddrString (NetworkAddress.format(InetAddress))
fn addr_string(a: &InetAddress) -> String {
    let b = a.address();
    match b.len() {
        4 => es_data::inet::to_addr_string(es_data::inet::Addr::V4([b[0], b[1], b[2], b[3]])),
        _ => {
            let mut v6 = [0u8; 16];
            v6.copy_from_slice(&b[..16]);
            es_data::inet::to_addr_string(es_data::inet::Addr::V6(v6))
        }
    }
}

/// InetAddresses.toUriString: an IPv6 address in brackets
fn uri_string(a: &InetAddress) -> String {
    if a.is_ipv6() { format!("[{}]", addr_string(a)) } else { addr_string(a) }
}

/// NetworkAddress.format(InetAddress, int), TransportAddress.toString
pub fn format_with_port(a: &InetAddress, port: u16) -> String {
    format!("{}:{port}", uri_string(a))
}

/// NetworkAddress.format(InetAddress, PortsRange)
fn format_range(address: &InetAddress, range: &str) -> String {
    let mut ports = 0;
    let counted = iterate_ports(range, |_| {
        ports += 1;
        false
    });
    let mut s = if counted.is_ok() && ports != 0 && address.is_ipv6() { uri_string(address) } else { addr_string(address) };
    if counted.is_ok() && ports != 0 {
        s.push(':');
        if ports == 1 {
            s.push_str(range);
        } else {
            s.push_str(&format!("[{range}]"));
        }
    }
    s
}

/// InetAddress[] of a resolution, deduplicated as a java.util.HashSet
/// does and in its iteration order.
fn hash_set(addresses: Vec<InetAddress>) -> Vec<InetAddress> {
    let mut kept: Vec<InetAddress> = Vec::new();
    for a in addresses {
        if !kept.contains(&a) {
            kept.push(a);
        }
    }
    let hashes: Vec<i32> = kept.iter().map(InetAddress::hash_code).collect();
    let order = core_codec_lucene::java_hash::hash_code_order(&hashes);
    order.into_iter().map(|i| kept[i].clone()).collect()
}

/// NetworkUtils.getInterfaces: every interface (sub-interfaces are listed
/// by cr-java-net with their parents), sorted by index (a stable sort)
fn interfaces() -> Result<Vec<NetworkInterface>, String> {
    let mut all = NetworkInterface::all().map_err(|e| e.to_string())?;
    all.sort_by_key(|i| i.index);
    Ok(all)
}

fn filter_all_addresses(pred: impl Fn(&InetAddress) -> bool, message: &str) -> Result<Vec<InetAddress>, String> {
    let interfaces = interfaces()?;
    let mut list = Vec::new();
    for intf in &interfaces {
        for address in &intf.addresses {
            if pred(address) && intf.up {
                list.push(address.clone());
            }
        }
    }
    if list.is_empty() {
        return Err(format!("{message}, got {}", NetworkInterface::list_to_string(&interfaces)));
    }
    Ok(list)
}

fn loopback_addresses() -> Result<Vec<InetAddress>, String> {
    filter_all_addresses(InetAddress::is_loopback, "no up-and-running loopback addresses found")
}

fn site_local_addresses() -> Result<Vec<InetAddress>, String> {
    filter_all_addresses(InetAddress::is_site_local, "No up-and-running site-local (private) addresses found")
}

fn global_addresses() -> Result<Vec<InetAddress>, String> {
    filter_all_addresses(
        |a| !a.is_loopback() && !a.is_site_local() && !a.is_link_local(),
        "no up-and-running global-scope (public) addresses found",
    )
}

/// NetworkUtils.getAllAddresses
pub fn all_addresses() -> Result<Vec<InetAddress>, String> {
    filter_all_addresses(|_| true, "no up-and-running addresses found")
}

fn addresses_for_interface(setting: &str, suffix: &str, name: &str) -> Result<Vec<InetAddress>, String> {
    let interfaces = interfaces()?;
    let Some(intf) = interfaces.iter().find(|i| i.name == name) else {
        let valid: Vec<String> = interfaces.iter().map(|i| format!("_{}{suffix}_", i.name)).collect();
        return Err(format!("setting [{setting}] matched no network interfaces; valid values include [{}]", valid.join(", ")));
    };
    if !intf.up {
        return Err(format!("setting [{setting}] matched network interface [{}] but this interface is not up and running", intf.name));
    }
    if intf.addresses.is_empty() {
        return Err(format!("setting [{setting}] matched network interface [{}] but this interface has no internet addresses", intf.name));
    }
    Ok(intf.addresses.clone())
}

fn filter_family(addresses: Vec<InetAddress>, v6: bool) -> Result<Vec<InetAddress>, String> {
    let all = cr_java_net::array_to_string(&addresses);
    let list: Vec<InetAddress> = addresses.into_iter().filter(|a| a.is_ipv6() == v6).collect();
    if list.is_empty() {
        return Err(format!("No ipv{} addresses found in {all}", if v6 { 6 } else { 4 }));
    }
    Ok(list)
}

/// NetworkService.resolveInternal (no custom name resolvers: those come
/// from plugins, the cloud discovery ones)
fn resolve_internal(host: &str) -> Result<Vec<InetAddress>, String> {
    if (host.starts_with('#') && host.ends_with('#')) || (host.starts_with('_') && host.ends_with('_')) {
        if host.len() < 2 {
            // String.substring(1, 0)
            return Err(cr_java_net::substring_out_of_bounds(1, 0, host.encode_utf16().count()));
        }
        let spec = &host[1..host.len() - 1];
        return match spec {
            "local" => loopback_addresses(),
            "local:ipv4" => filter_family(loopback_addresses()?, false),
            "local:ipv6" => filter_family(loopback_addresses()?, true),
            "site" => site_local_addresses(),
            "site:ipv4" => filter_family(site_local_addresses()?, false),
            "site:ipv6" => filter_family(site_local_addresses()?, true),
            "global" => global_addresses(),
            "global:ipv4" => filter_family(global_addresses()?, false),
            "global:ipv6" => filter_family(global_addresses()?, true),
            _ => {
                if let Some(name) = spec.strip_suffix(":ipv4") {
                    filter_family(addresses_for_interface(host, ":ipv4", name)?, false)
                } else if let Some(name) = spec.strip_suffix(":ipv6") {
                    filter_family(addresses_for_interface(host, ":ipv6", name)?, true)
                } else {
                    addresses_for_interface(host, "", spec)
                }
            }
        };
    }
    InetAddress::get_all_by_name(host)
}

fn resolve_inet_addresses(hosts: &[String]) -> Result<Vec<InetAddress>, String> {
    if hosts.is_empty() {
        return Err("empty host specification".to_string());
    }
    let mut all = Vec::new();
    for host in hosts {
        all.extend(resolve_internal(host)?);
    }
    Ok(hash_set(all))
}

/// NetworkService.resolveBindHostAddresses
pub fn resolve_bind_host_addresses(hosts: &[String]) -> Result<Vec<InetAddress>, String> {
    let defaults = [DEFAULT_NETWORK_HOST.to_string()];
    let hosts = if hosts.is_empty() { &defaults[..] } else { hosts };
    let addresses = resolve_inet_addresses(hosts)?;
    for a in &addresses {
        if a.is_multicast() {
            return Err(format!("bind address: {{{}}} is invalid: multicast address", addr_string(a)));
        }
        if a.is_any_local() && addresses.len() > 1 {
            return Err(format!(
                "bind address: {{{}}} is wildcard, but multiple addresses specified: this makes no sense",
                addr_string(a)
            ));
        }
    }
    Ok(addresses)
}

/// NetworkUtils.sortKey
fn sort_key(a: &InetAddress, prefer_v6: bool) -> i32 {
    let mut key = a.address_len() as i32;
    if prefer_v6 {
        key = -key;
    }
    if a.is_any_local() {
        key += 5;
    }
    if a.is_multicast() {
        key += 4;
    }
    if a.is_loopback() {
        key += 3;
    }
    if a.is_link_local() {
        key += 2;
    }
    if a.is_site_local() {
        key += 1;
    }
    key
}

/// NetworkUtils.sortAddresses: by sort key, then by the address bytes
/// (BytesRef order: unsigned, shorter first on a common prefix)
fn sort_addresses(list: &mut [InetAddress]) {
    let prefer_v6 = cr_java_net::prefer_ipv6_addresses();
    list.sort_by(|l, r| sort_key(l, prefer_v6).cmp(&sort_key(r, prefer_v6)).then_with(|| l.address().cmp(&r.address())));
}

/// NetworkService.resolvePublishHostAddresses
pub fn resolve_publish_host_addresses(hosts: &[String]) -> Result<InetAddress, String> {
    let defaults = [DEFAULT_NETWORK_HOST.to_string()];
    let hosts = if hosts.is_empty() { &defaults[..] } else { hosts };
    let mut addresses = resolve_inet_addresses(hosts)?;
    // a single wildcard address: every interface address
    if addresses.len() == 1 && addresses[0].is_any_local() {
        addresses = hash_set(all_addresses()?);
    }
    for a in &addresses {
        if a.is_multicast() {
            return Err(format!("publish address: {{{}}} is invalid: multicast address", addr_string(a)));
        }
        if a.is_any_local() {
            return Err(format!(
                "publish address: {{{}}} is wildcard, but multiple addresses specified: this makes no sense",
                addr_string(a)
            ));
        }
    }
    if addresses.len() > 1 {
        sort_addresses(&mut addresses);
    }
    Ok(addresses.swap_remove(0))
}

/// The HTTP server's sockets and the addresses they give the node.
pub struct BoundHttp {
    pub listeners: Vec<TcpListener>,
    pub addresses: HttpAddresses,
}

/// The node's BoundTransportAddress for HTTP and the publish host the
/// node describes itself with.
#[derive(Debug, Clone)]
pub struct HttpAddresses {
    /// TransportAddress.toString of each bound socket
    pub bound: Vec<String>,
    /// HttpInfo's publish_address: `host/ip:port` when the publish address
    /// came from a host name
    pub publish: String,
    /// NetworkAddress.format of the publish address (the cat nodes column)
    pub publish_address: String,
    /// InetSocketAddress.getHostString of the publish address
    pub host_name: String,
    /// InetAddress.getHostAddress of the publish address
    pub host_address: String,
}

impl HttpAddresses {
    /// BoundTransportAddress.toString, as the server logs it
    pub fn description(&self) -> String {
        let bound: Vec<String> = self.bound.iter().map(|b| format!("{{{b}}}")).collect();
        format!("publish_address {{{}}}, bound_addresses {}", self.publish, bound.join(", "))
    }
}

/// AbstractHttpServerTransport.bindServer: every bind address on the first
/// port of the range it can bind, then the publish address. Errors are
/// those of a BindHttpException (or BindTransportException) with their
/// cause.
pub fn bind_server(settings: &HttpNetworkSettings) -> Result<BoundHttp, String> {
    let bind_hosts = settings.bind_hosts();
    let addresses = resolve_bind_host_addresses(&bind_hosts)
        .map_err(|e| format!("Failed to resolve host [{}]: {e}", java_array(&bind_hosts)))?;
    let range = settings.ports();
    let (listeners, bound, bound_ports) = bind_all(&addresses, range)?;
    let publish_hosts = settings.publish_hosts();
    let publish_ip = resolve_publish_host_addresses(&publish_hosts).map_err(|e| format!("Failed to resolve publish address: {e}"))?;
    let publish_port = resolve_publish_port(settings.publish_port, &bound_ports, &publish_ip)?;
    let address = format_with_port(&publish_ip, publish_port);
    // HttpInfo and BoundTransportAddress: a publish address from a host
    // name is written `name/address`
    let host_string = publish_ip.host_string();
    let publish = if es_data::inet::for_string(&host_string).is_ok() { address.clone() } else { format!("{host_string}/{address}") };
    let addresses = HttpAddresses {
        bound,
        publish,
        publish_address: address,
        host_name: host_string,
        host_address: publish_ip.host_address(),
    };
    Ok(BoundHttp { listeners, addresses })
}

/// The transport's sockets and the addresses they give the node.
pub struct BoundTransport {
    pub listeners: Vec<TcpListener>,
    /// TransportAddress.toString of each bound socket
    pub bound: Vec<String>,
    /// TransportInfo's publish_address: `host/ip:port` when the publish
    /// address came from a host name
    pub publish: String,
    /// TransportAddress.toString of the publish address: the node's
    /// transport address
    pub publish_address: String,
    /// InetSocketAddress.getHostString of the publish address
    pub host_name: String,
    /// InetAddress.getHostAddress of the publish address
    pub host_address: String,
}

impl BoundTransport {
    /// BoundTransportAddress.toString, as the server logs it
    pub fn description(&self) -> String {
        let bound: Vec<String> = self.bound.iter().map(|b| format!("{{{b}}}")).collect();
        format!("publish_address {{{}}}, bound_addresses {}", self.publish_address, bound.join(", "))
    }
}

/// TcpTransport.bindServer and createBoundTransportAddress for the default
/// profile: every bind address on the first port of the range it can
/// bind, then the publish address. The network settings are those the
/// HTTP settings took.
pub fn bind_transport(settings: &TransportNetworkSettings, network: &HttpNetworkSettings) -> Result<BoundTransport, String> {
    let pick = |own: &Option<String>| {
        let first = as_list(own.as_deref());
        if first.is_empty() { as_list(settings.host.as_deref()) } else { first }
    };
    let mut bind_hosts = pick(&settings.bind_host);
    if bind_hosts.is_empty() {
        bind_hosts = HttpNetworkSettings::host_list(&None, &None, &network.network_bind_host, &network.network_host);
    }
    let addresses = resolve_bind_host_addresses(&bind_hosts)
        .map_err(|e| format!("Failed to resolve host {}: {e}", java_array(&bind_hosts)))?;
    let range = settings.ports();
    let (listeners, bound, bound_ports) = bind_all(&addresses, range)?;
    let mut publish_hosts = pick(&settings.publish_host);
    if publish_hosts.is_empty() {
        publish_hosts = HttpNetworkSettings::host_list(&None, &None, &network.network_publish_host, &network.network_host);
    }
    let publish_ip = resolve_publish_host_addresses(&publish_hosts).map_err(|e| format!("Failed to resolve publish address: {e}"))?;
    let publish_port = resolve_transport_publish_port(settings.publish_port, &bound_ports, &publish_ip)?;
    let address = format_with_port(&publish_ip, publish_port);
    let host_string = publish_ip.host_string();
    let publish = if es_data::inet::for_string(&host_string).is_ok() { address.clone() } else { format!("{host_string}/{address}") };
    Ok(BoundTransport {
        listeners,
        bound,
        publish,
        publish_address: address,
        host_name: host_string,
        host_address: publish_ip.host_address(),
    })
}

/// TcpTransport.resolvePublishPort for the default profile
fn resolve_transport_publish_port(setting: i32, bound: &[(InetAddress, u16)], publish: &InetAddress) -> Result<u16, String> {
    if setting >= 0 {
        return u16::try_from(setting).map_err(|_| format!("port out of range:{setting}"));
    }
    for (address, port) in bound {
        if address.is_any_local() || address == publish {
            return Ok(*port);
        }
    }
    let mut ports: Vec<u16> = bound.iter().map(|(_, p)| *p).collect();
    ports.sort_unstable();
    ports.dedup();
    if ports.len() == 1 {
        return Ok(ports[0]);
    }
    // the bound addresses as InetSocketAddress.toString writes them
    let addresses: Vec<String> = bound
        .iter()
        .map(|(a, p)| if a.is_ipv6() { format!("/[{}]:{p}", a.host_address()) } else { format!("/{}:{p}", a.host_address()) })
        .collect();
    Err(format!(
        "Failed to auto-resolve publish port, multiple bound addresses [{}] with distinct ports and none of them matched the publish address ({}). Please specify a unique port by setting transport.port or transport.publish_port",
        addresses.join(", "),
        publish.to_java_string()
    ))
}

/// The bind loop of bindServer (HTTP) and bindToPort (transport): each
/// address on the first port of the range it can bind. The sockets, their
/// TransportAddress strings and their addresses and ports.
#[allow(clippy::type_complexity)]
fn bind_all(addresses: &[InetAddress], range: &str) -> Result<(Vec<TcpListener>, Vec<String>, Vec<(InetAddress, u16)>), String> {
    let mut listeners = Vec::new();
    let mut bound = Vec::new();
    let mut bound_ports = Vec::new();
    for address in addresses {
        let mut last: Option<std::io::Error> = None;
        let mut got: Option<TcpListener> = None;
        let ok = iterate_ports(range, |port| {
            let Ok(port16) = u16::try_from(port) else {
                // InetSocketAddress refuses it
                last = Some(std::io::Error::other(format!("port out of range:{port}")));
                return false;
            };
            match TcpListener::bind(address.socket_addr(port16)) {
                Ok(l) => {
                    got = Some(l);
                    true
                }
                Err(e) => {
                    last = Some(e);
                    false
                }
            }
        })?;
        let listener = match (ok, got) {
            (true, Some(l)) => l,
            _ => {
                let cause = last.map(|e| format!(": {e}")).unwrap_or_default();
                return Err(format!("Failed to bind to {}{cause}", format_range(address, range)));
            }
        };
        let local: SocketAddr = listener.local_addr().map_err(|e| e.to_string())?;
        bound.push(format_with_port(address, local.port()));
        bound_ports.push((address.clone(), local.port()));
        listeners.push(listener);
    }
    Ok((listeners, bound, bound_ports))
}

/// Arrays.toString of the host strings
fn java_array(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

/// AbstractHttpServerTransport.resolvePublishPort
fn resolve_publish_port(setting: i32, bound: &[(InetAddress, u16)], publish: &InetAddress) -> Result<u16, String> {
    if setting >= 0 {
        return u16::try_from(setting).map_err(|_| format!("port out of range:{setting}"));
    }
    for (address, port) in bound {
        if address.is_any_local() || address == publish {
            return Ok(*port);
        }
    }
    let mut ports: Vec<u16> = bound.iter().map(|(_, p)| *p).collect();
    ports.sort_unstable();
    ports.dedup();
    if ports.len() == 1 {
        return Ok(ports[0]);
    }
    let addresses: Vec<String> = bound.iter().map(|(a, p)| format_with_port(a, *p)).collect();
    Err(format!(
        "Failed to auto-resolve http publish port, multiple bound addresses [{}] with distinct ports and none of them matched the publish address ({}). Please specify a unique port by setting http.port or http.publish_port",
        addresses.join(", "),
        publish.to_java_string()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_ranges_iterate_in_order() {
        let mut seen = Vec::new();
        assert_eq!(iterate_ports("9200-9202, 9300,,9400", |p| {
            seen.push(p);
            false
        }), Ok(false));
        assert_eq!(seen, [9200, 9201, 9202, 9300, 9400]);
        assert_eq!(iterate_ports("9300-9200", |_| false), Err("Start port [9300] must be greater than end port [9200]".into()));
        assert_eq!(iterate_ports("x", |_| false), Err("java.lang.NumberFormatException: For input string: \"x\"".into()));
        assert_eq!(iterate_ports("1-5", |p| p == 3), Ok(true));
    }

    #[test]
    fn host_settings_fall_back_in_order() {
        let mut s = HttpNetworkSettings::default();
        assert_eq!(s.publish_port, -1);
        assert!(s.bind_hosts().is_empty());
        s.accept("network.host", "a, b").unwrap();
        assert_eq!(s.bind_hosts(), ["a", "b"]);
        assert_eq!(s.publish_hosts(), ["a", "b"]);
        s.accept("network.publish_host", "p").unwrap();
        assert_eq!(s.publish_hosts(), ["p"]);
        s.accept("http.host", "h").unwrap();
        assert_eq!(s.bind_hosts(), ["h"]);
        assert_eq!(s.publish_hosts(), ["h"]);
        s.accept("http.bind_host", "hb,").unwrap();
        assert_eq!(s.bind_hosts(), ["hb"]);
        assert_eq!(s.accept("http.publish_port", "-2"), Err("Failed to parse value [-2] for setting [http.publish_port] must be >= -1".into()));
        assert_eq!(s.accept("http.other", "1"), Ok(false));
    }
}
