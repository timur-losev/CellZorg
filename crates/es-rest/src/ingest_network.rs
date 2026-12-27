// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/CommunityIdProcessor.java
//   server/src/main/java/org/elasticsearch/ingest/ConfigurationUtils.java (readIntProperty)
//   modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/NetworkDirectionProcessor.java
//   server/src/main/java/org/elasticsearch/common/network/NetworkDirectionUtils.java
//   server/src/main/java/org/elasticsearch/common/network/CIDRUtils.java (isInRange)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The community_id processor and Processors.communityId: the Community ID
// flow hash (version 1) of a network flow's addresses, transport protocol
// and ports (or ICMP type and code), seeded. The network_direction
// processor: whether a flow is internal, inbound, outbound or external,
// given the internal networks (CIDR ranges, addresses or named networks).
//
// JVM artifact: the thread-local MessageDigest is a reused SHA-1 instance;
// the digest is computed afresh here.

use es_data::inet::Addr;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::ingest::{configuration_exception, java_to_string, read_boolean, read_optional_string, ConfigMap};
use crate::ingest_doc::{class_name, compile_template, string_node, IngestDoc, MediaType, Template};
use crate::ingest_parse::{read_optional_list, string_list};
use crate::ingest_pipeline::Kind;

fn illegal(msg: String) -> EsException {
    EsException::illegal_argument(msg)
}

/// A value of a flow's field as the processor sees it: a Number (its
/// intValue), a String, or another object; each with its toString.
#[derive(Clone, Debug)]
pub(crate) enum FlowValue {
    Null,
    Number { int_value: i32, text: String },
    Str(String),
    Other { class: String, text: String },
}

impl FlowValue {
    /// The value of a document's field.
    pub(crate) fn of_node(n: Option<&JNode>) -> FlowValue {
        let Some(n) = n else { return FlowValue::Null };
        match &n.val {
            JVal::Null => FlowValue::Null,
            JVal::Str(s) => FlowValue::Str(s.clone()),
            JVal::Num { raw, is_int: true } => {
                // Integer/Long.intValue: the low 32 bits
                let int_value = raw.parse::<i128>().map(|v| v as i32).unwrap_or(0);
                FlowValue::Number { int_value, text: java_to_string(n) }
            }
            JVal::Num { raw, .. } => {
                // Double.intValue: the (int) cast
                let int_value = raw.parse::<f64>().map(|d| d as i32).unwrap_or(0);
                FlowValue::Number { int_value, text: java_to_string(n) }
            }
            _ => FlowValue::Other { class: class_name(n).to_string(), text: java_to_string(n) },
        }
    }

    fn text(&self) -> String {
        match self {
            FlowValue::Null => "null".into(),
            FlowValue::Number { text, .. } | FlowValue::Other { text, .. } => text.clone(),
            FlowValue::Str(s) => s.clone(),
        }
    }
}

/// Integer.parseInt over ASCII digits with an optional sign.
fn parse_int(s: &str) -> Option<i32> {
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i32>().ok()
}

/// parseIntFromObjectOrString
fn parse_int_value(v: &FlowValue, field_name: &str) -> Result<i32, EsException> {
    match v {
        FlowValue::Null => Ok(0),
        FlowValue::Number { int_value, .. } => Ok(*int_value),
        FlowValue::Str(s) => parse_int(s).ok_or_else(|| illegal(format!("unable to parse {field_name} [{s}]"))),
        other => Err(illegal(format!("unable to parse {field_name} [{}]", other.text()))),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum TransportType {
    Unknown,
    Icmp,
    Igmp,
    Tcp,
    Udp,
    Gre,
    IcmpIpV6,
    Eigrp,
    Ospf,
    Pim,
    Sctp,
}

impl TransportType {
    fn number(self) -> i32 {
        match self {
            TransportType::Unknown => -1,
            TransportType::Icmp => 1,
            TransportType::Igmp => 2,
            TransportType::Tcp => 6,
            TransportType::Udp => 17,
            TransportType::Gre => 47,
            TransportType::IcmpIpV6 => 58,
            TransportType::Eigrp => 88,
            TransportType::Ospf => 89,
            TransportType::Pim => 103,
            TransportType::Sctp => 132,
        }
    }

    fn of_name(name: &str) -> Option<TransportType> {
        Some(match name {
            "icmp" => TransportType::Icmp,
            "igmp" => TransportType::Igmp,
            "tcp" => TransportType::Tcp,
            "udp" => TransportType::Udp,
            "gre" => TransportType::Gre,
            "ipv6-icmp" | "icmpv6" => TransportType::IcmpIpV6,
            "eigrp" => TransportType::Eigrp,
            "ospf" => TransportType::Ospf,
            "pim" => TransportType::Pim,
            "sctp" => TransportType::Sctp,
            _ => return None,
        })
    }

    fn is_icmp(self) -> bool {
        matches!(self, TransportType::Icmp | TransportType::IcmpIpV6)
    }
}

/// Transport.fromNumber: (number, type)
fn transport_of_number(n: i32) -> Result<(i32, TransportType), EsException> {
    if !(0..255).contains(&n) {
        return Err(illegal(format!("invalid transport protocol number [{n}]")));
    }
    let t = [
        TransportType::Icmp,
        TransportType::Igmp,
        TransportType::Tcp,
        TransportType::Udp,
        TransportType::Gre,
        TransportType::IcmpIpV6,
        TransportType::Eigrp,
        TransportType::Ospf,
        TransportType::Pim,
        TransportType::Sctp,
    ]
    .into_iter()
    .find(|t| t.number() == n)
    .unwrap_or(TransportType::Unknown);
    Ok((n, t))
}

/// Transport.fromObject
fn transport_of(v: &FlowValue) -> Result<(i32, TransportType), EsException> {
    match v {
        FlowValue::Number { int_value, .. } => transport_of_number(*int_value),
        FlowValue::Str(s) => {
            if let Some(t) = TransportType::of_name(&s.to_lowercase()) {
                return Ok((t.number(), t));
            }
            match parse_int(s) {
                Some(n) => transport_of_number(n),
                None => Err(illegal(format!("could not convert string [{s}] to transport protocol"))),
            }
        }
        FlowValue::Other { class, .. } => Err(illegal(format!("could not convert value of type [{class}] to transport protocol"))),
        FlowValue::Null => unreachable!("a null protocol ends the flow"),
    }
}

/// IcmpType.codeEquivalent
fn icmp_code_equivalent(icmp_type: i32, v6: bool) -> Option<i32> {
    const V4: [(i32, i32); 9] = [(8, 0), (0, 8), (13, 14), (14, 13), (15, 16), (10, 9), (9, 10), (17, 18), (18, 17)];
    const V6: [(i32, i32); 11] =
        [(128, 129), (129, 128), (133, 134), (134, 133), (136, 135), (135, 136), (130, 131), (139, 140), (140, 139), (144, 145), (145, 144)];
    let table: &[(i32, i32)] = if v6 { &V6 } else { &V4 };
    table.iter().find(|(k, _)| *k == icmp_type).map(|(_, v)| *v)
}

/// toUint16: the number's two bytes, big-endian
fn to_uint16(n: i32) -> Result<[u8; 2], EsException> {
    if !(0..=65535).contains(&n) {
        return Err(EsException {
            status: 500,
            ..EsException::java("illegal_state_exception", format!("number [{n}] must be a value between 0 and 65535"))
        });
    }
    Ok([(n >> 8) as u8, n as u8])
}

fn address_bytes(a: &Addr) -> Vec<u8> {
    match a {
        Addr::V4(b) => b.to_vec(),
        Addr::V6(b) => b.to_vec(),
    }
}

fn magnitude(bytes: &[u8]) -> u128 {
    bytes.iter().fold(0u128, |acc, b| acc << 8 | *b as u128)
}

/// The values a flow is built from; the transport and ports are read
/// only when they are needed (the processor's suppliers).
pub(crate) struct FlowInput<'a> {
    pub(crate) source_ip: Option<String>,
    pub(crate) destination_ip: Option<String>,
    pub(crate) iana_number: FlowValue,
    pub(crate) transport: &'a mut dyn FnMut() -> Result<FlowValue, EsException>,
    pub(crate) source_port: &'a mut dyn FnMut() -> Result<FlowValue, EsException>,
    pub(crate) destination_port: &'a mut dyn FnMut() -> Result<FlowValue, EsException>,
    pub(crate) icmp_type: FlowValue,
    pub(crate) icmp_code: FlowValue,
}

/// buildFlow then Flow.toCommunityId: None when the flow lacks an
/// address or a protocol.
pub(crate) fn community_id(input: FlowInput, seed: [u8; 2]) -> Result<Option<String>, EsException> {
    let (Some(source_ip), Some(destination_ip)) = (&input.source_ip, &input.destination_ip) else {
        return Ok(None);
    };
    let source = es_data::inet::for_string(source_ip).map_err(illegal)?;
    let destination = es_data::inet::for_string(destination_ip).map_err(illegal)?;
    let protocol = match input.iana_number {
        FlowValue::Null => match (input.transport)()? {
            FlowValue::Null => return Ok(None),
            t => t,
        },
        n => n,
    };
    let (number, kind) = transport_of(&protocol)?;
    let (mut source_port, mut destination_port, mut icmp_type, mut icmp_code) = (0, 0, 0, 0);
    match kind {
        TransportType::Tcp | TransportType::Udp | TransportType::Sctp => {
            let sp = (input.source_port)()?;
            source_port = parse_int_value(&sp, "source port")?;
            if !(1..=65535).contains(&source_port) {
                return Err(illegal(format!("invalid source port [{}]", (input.source_port)()?.text())));
            }
            let dp = (input.destination_port)()?;
            destination_port = parse_int_value(&dp, "destination port")?;
            if !(1..=65535).contains(&destination_port) {
                return Err(illegal(format!("invalid destination port [{}]", (input.destination_port)()?.text())));
            }
        }
        TransportType::Icmp | TransportType::IcmpIpV6 => {
            icmp_type = parse_int_value(&input.icmp_type, "icmp type")?;
            icmp_code = parse_int_value(&input.icmp_code, "icmp code")?;
        }
        _ => {}
    }
    // Flow.toBytes
    let has_port = matches!(kind, TransportType::Tcp | TransportType::Udp | TransportType::Sctp | TransportType::Icmp | TransportType::IcmpIpV6);
    let mut one_way = false;
    if kind.is_icmp() {
        let equivalent = icmp_code_equivalent(icmp_type, kind == TransportType::IcmpIpV6);
        one_way = equivalent.is_none();
        source_port = icmp_type;
        destination_port = equivalent.unwrap_or(icmp_code);
    }
    let (src, dst) = (address_bytes(&source), address_bytes(&destination));
    let ordered = match magnitude(&src).cmp(&magnitude(&dst)) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Equal => source_port < destination_port,
        std::cmp::Ordering::Greater => false,
    };
    let keep_order = ordered || (kind.is_icmp() && one_way);
    let mut bytes = Vec::with_capacity(src.len() + dst.len() + 6);
    bytes.extend_from_slice(if keep_order { &src } else { &dst });
    bytes.extend_from_slice(if keep_order { &dst } else { &src });
    bytes.extend_from_slice(&to_uint16(number << 8)?);
    if has_port {
        let (first, second) = if keep_order { (source_port, destination_port) } else { (destination_port, source_port) };
        bytes.extend_from_slice(&to_uint16(first)?);
        bytes.extend_from_slice(&to_uint16(second)?);
    }
    let digest = es_data::digest::sha1(&[&seed, &bytes]);
    Ok(Some(format!("1:{}", es_data::digest::base64(&digest))))
}

/// Processors.communityId: the flow of the given values, the seed checked
/// (a failure the IllegalStateException of toUint16).
pub(crate) fn community_id_of(
    source_ip: Option<String>,
    destination_ip: Option<String>,
    values: [FlowValue; 6],
    seed: i32,
) -> Result<String, EsException> {
    let [iana_number, transport, source_port, destination_port, icmp_type, icmp_code] = values;
    let input = FlowInput {
        source_ip,
        destination_ip,
        iana_number,
        transport: &mut || Ok(transport.clone()),
        source_port: &mut || Ok(source_port.clone()),
        destination_port: &mut || Ok(destination_port.clone()),
        icmp_type,
        icmp_code,
    };
    match community_id(input, to_uint16(seed)?)? {
        Some(id) => Ok(id),
        None => Err(illegal("unable to construct flow from document".into())),
    }
}

// ------------------------------------------------------------ the processor

#[derive(Debug)]
pub(crate) struct CommunityIdProcessor {
    source_ip: String,
    source_port: String,
    destination_ip: String,
    destination_port: String,
    iana_number: String,
    transport: String,
    icmp_type: String,
    icmp_code: String,
    target_field: String,
    seed: [u8; 2],
    ignore_missing: bool,
}

/// CommunityIdProcessor.Factory.create
pub(crate) fn create_community_id(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "community_id";
    let mut read = |property: &str, default: &str| -> Result<String, EsException> {
        Ok(read_optional_string(Some(TYPE), tag, config, property)?.unwrap_or_else(|| default.to_string()))
    };
    let source_ip = read("source_ip", "source.ip")?;
    let source_port = read("source_port", "source.port")?;
    let destination_ip = read("destination_ip", "destination.ip")?;
    let destination_port = read("destination_port", "destination.port")?;
    let iana_number = read("iana_number", "network.iana_number")?;
    let transport = read("transport", "network.transport")?;
    let icmp_type = read("icmp_type", "icmp.type")?;
    let icmp_code = read("icmp_code", "icmp.code")?;
    let target_field = read("target_field", "network.community_id")?;
    // readIntProperty: Integer.parseInt of the value's toString
    let seed = match config.remove("seed") {
        None | Some(JNode { val: JVal::Null, .. }) => 0,
        Some(v) => {
            let text = java_to_string(v);
            parse_int(&text).ok_or_else(|| {
                configuration_exception(Some(TYPE), tag, Some("seed"), &format!("property cannot be converted to an int [{text}]"))
            })?
        }
    };
    if !(0..=65535).contains(&seed) {
        return Err(configuration_exception(Some(TYPE), tag, Some("seed"), "must be a value between 0 and 65535"));
    }
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", true)?;
    Ok(Kind::Network(Box::new(CommunityIdProcessor {
        source_ip,
        source_port,
        destination_ip,
        destination_port,
        iana_number,
        transport,
        icmp_type,
        icmp_code,
        target_field,
        seed: to_uint16(seed)?,
        ignore_missing,
    })))
}

impl CommunityIdProcessor {
    pub(crate) fn processor_type(&self) -> &'static str {
        "community_id"
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let ignore = self.ignore_missing;
        let source_ip = doc.get_field_string(&self.source_ip, ignore)?;
        let destination_ip = doc.get_field_string(&self.destination_ip, ignore)?;
        let iana_number = FlowValue::of_node(doc.get_field_value(&self.iana_number, true)?.as_ref());
        let read = |path: &str| -> Result<FlowValue, EsException> { Ok(FlowValue::of_node(doc.get_field_value(path, ignore)?.as_ref())) };
        let icmp_type = FlowValue::of_node(doc.get_field_value(&self.icmp_type, true)?.as_ref());
        let icmp_code = FlowValue::of_node(doc.get_field_value(&self.icmp_code, true)?.as_ref());
        let input = FlowInput {
            source_ip,
            destination_ip,
            iana_number,
            transport: &mut || read(&self.transport),
            source_port: &mut || read(&self.source_port),
            destination_port: &mut || read(&self.destination_port),
            icmp_type,
            icmp_code,
        };
        match community_id(input, self.seed)? {
            Some(id) => doc.set_field_value(&self.target_field, string_node(&id)),
            None if ignore => Ok(()),
            None => Err(illegal("unable to construct flow from document".into())),
        }
    }
}

// ------------------------------------------------------------ network_direction

/// The network_direction processor's internal networks: templates, or a
/// field holding them
#[derive(Debug)]
enum InternalNetworks {
    Templates(Vec<Template>),
    Field(String),
}

#[derive(Debug)]
pub(crate) struct NetworkDirectionProcessor {
    source_ip: String,
    destination_ip: String,
    target_field: String,
    internal_networks: InternalNetworks,
    ignore_missing: bool,
}

/// NetworkDirectionProcessor.Factory.create
pub(crate) fn create_network_direction(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "network_direction";
    let source_ip = read_optional_string(Some(TYPE), tag, config, "source_ip")?.unwrap_or_else(|| "source.ip".into());
    let destination_ip = read_optional_string(Some(TYPE), tag, config, "destination_ip")?.unwrap_or_else(|| "destination.ip".into());
    let target_field = read_optional_string(Some(TYPE), tag, config, "target_field")?.unwrap_or_else(|| "network.direction".into());
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", true)?;
    let networks = read_optional_list(TYPE, tag, config, "internal_networks")?;
    let networks_field = read_optional_string(Some(TYPE), tag, config, "internal_networks_field")?;
    let internal_networks = match (networks, networks_field) {
        (None, None) => {
            return Err(configuration_exception(Some(TYPE), tag, Some("internal_networks"), "or [internal_networks_field] must be specified"))
        }
        (Some(_), Some(_)) => {
            return Err(configuration_exception(
                Some(TYPE),
                tag,
                Some("internal_networks"),
                "and [internal_networks_field] cannot both be used in the same processor",
            ))
        }
        (Some(items), None) => InternalNetworks::Templates(
            string_list("internal_networks", items)?
                .iter()
                .map(|n| compile_template(TYPE, tag, "internal_networks", n, MediaType::Json))
                .collect::<Result<_, _>>()?,
        ),
        (None, Some(field)) => InternalNetworks::Field(field),
    };
    Ok(Kind::NetworkDirection(Box::new(NetworkDirectionProcessor { source_ip, destination_ip, target_field, internal_networks, ignore_missing })))
}

impl NetworkDirectionProcessor {
    pub(crate) fn processor_type(&self) -> &'static str {
        "network_direction"
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        match self.direction(doc)? {
            Some(direction) => doc.set_field_value(&self.target_field, string_node(direction)),
            None if self.ignore_missing => Ok(()),
            None => Err(illegal("unable to calculate network direction from document".into())),
        }
    }

    /// getDirection
    fn direction(&self, doc: &IngestDoc) -> Result<Option<&'static str>, EsException> {
        let networks: Vec<String> = match &self.internal_networks {
            InternalNetworks::Field(field) => match doc.get_field_value(field, self.ignore_missing)? {
                None | Some(JNode { val: JVal::Null, .. }) => return Ok(None),
                // getFieldValue(field, ArrayList.class, ignoreMissing)
                Some(JNode { val: JVal::Arr(items), .. }) => string_list(field, &items)?,
                Some(other) => {
                    return Err(illegal(format!(
                        "field [{field}] of type [{}] cannot be cast to [java.util.ArrayList]",
                        class_name(&other)
                    )))
                }
            },
            InternalNetworks::Templates(templates) => templates.iter().map(|t| doc.render(t)).collect::<Result<_, _>>()?,
        };
        let Some(source) = doc.get_field_string(&self.source_ip, self.ignore_missing)? else {
            return Ok(None);
        };
        let Some(destination) = doc.get_field_string(&self.destination_ip, self.ignore_missing)? else {
            return Ok(None);
        };
        let source_internal = is_internal(&networks, &source)?;
        let destination_internal = is_internal(&networks, &destination)?;
        Ok(Some(match (source_internal, destination_internal) {
            (true, true) => "internal",
            (true, false) => "outbound",
            (false, true) => "inbound",
            (false, false) => "external",
        }))
    }
}

/// InetAddresses.forString, its failure an IllegalArgumentException
fn inet(ip: &str) -> Result<Addr, EsException> {
    es_data::inet::for_string(ip).map_err(illegal)
}

/// NetworkDirectionUtils.isInternal: the address is read once per network
/// (not at all when there is none)
fn is_internal(networks: &[String], ip: &str) -> Result<bool, EsException> {
    for network in networks {
        if in_network(inet(ip)?, network)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// NetworkDirectionUtils.inNetwork
fn in_network(address: Addr, network: &str) -> Result<bool, EsException> {
    Ok(match network {
        "loopback" => is_loopback(address),
        "global_unicast" | "unicast" => is_unicast(address),
        "link_local_unicast" => is_link_local(address),
        "interface_local_multicast" => is_mc_node_local(address),
        "link_local_multicast" => is_mc_link_local(address),
        "multicast" => is_multicast(address),
        "unspecified" => is_unspecified(address),
        "private" => is_private(address)?,
        "public" => !is_local_or_private(address)?,
        _ => cidr_in_range(address, network)?,
    })
}

// InetAddress's predicates (java.net.Inet4Address and Inet6Address as
// documented: the IPv6 multicast scope is the low nibble of the second
// byte)

fn is_loopback(a: Addr) -> bool {
    match a {
        Addr::V4(b) => b[0] == 127,
        Addr::V6(b) => b == [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1],
    }
}

fn is_link_local(a: Addr) -> bool {
    match a {
        Addr::V4(b) => b[0] == 169 && b[1] == 254,
        Addr::V6(b) => b[0] == 0xfe && b[1] & 0xc0 == 0x80,
    }
}

fn is_mc_node_local(a: Addr) -> bool {
    match a {
        Addr::V4(_) => false,
        Addr::V6(b) => b[0] == 0xff && b[1] & 0x0f == 0x01,
    }
}

fn is_mc_link_local(a: Addr) -> bool {
    match a {
        Addr::V4(b) => b[0] == 224 && b[1] == 0 && b[2] == 0,
        Addr::V6(b) => b[0] == 0xff && b[1] & 0x0f == 0x02,
    }
}

fn is_multicast(a: Addr) -> bool {
    match a {
        Addr::V4(b) => b[0] & 0xf0 == 0xe0,
        Addr::V6(b) => b[0] == 0xff,
    }
}

fn is_unspecified(a: Addr) -> bool {
    match a {
        Addr::V4(b) => b == [0; 4],
        Addr::V6(b) => b == [0; 16],
    }
}

fn is_broadcast(a: Addr) -> bool {
    a == Addr::V4([0xff; 4])
}

fn is_unicast(a: Addr) -> bool {
    !is_broadcast(a) && !is_unspecified(a) && !is_loopback(a) && !is_multicast(a) && !is_link_local(a)
}

fn is_private(a: Addr) -> Result<bool, EsException> {
    for range in ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "fd00::/8"] {
        if cidr_in_range(a, range)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_local_or_private(a: Addr) -> Result<bool, EsException> {
    Ok(is_private(a)?
        || is_loopback(a)
        || is_unspecified(a)
        || is_link_local(a)
        || is_mc_link_local(a)
        || is_mc_node_local(a)
        || is_broadcast(a))
}

/// CIDRUtils.isInRange(addr, cidrAddress): within a CIDR range, or equal
/// to an address; addresses of different lengths compare in their
/// 16-byte form (as all do here, in the same order)
fn cidr_in_range(a: Addr, cidr: &str) -> Result<bool, EsException> {
    let (lower, upper) = if cidr.contains('/') {
        es_data::inet::ip_range_from_cidr(cidr).map_err(|(kind, message)| EsException::java(kind, message))?
    } else {
        let exact = inet(cidr)?;
        (exact, exact)
    };
    let addr = a.encode();
    Ok(lower.encode() <= addr && addr <= upper.encode())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(v: i32) -> FlowValue {
        FlowValue::Number { int_value: v, text: v.to_string() }
    }

    #[test]
    fn named_networks_and_ranges() {
        let a = |s: &str| es_data::inet::for_string(s).unwrap();
        assert!(in_network(a("10.1.2.3"), "private").unwrap());
        assert!(!in_network(a("8.8.8.8"), "private").unwrap());
        assert!(in_network(a("8.8.8.8"), "public").unwrap());
        assert!(in_network(a("fd12::1"), "private").unwrap());
        assert!(in_network(a("::1"), "loopback").unwrap());
        assert!(in_network(a("ff02::1"), "link_local_multicast").unwrap());
        assert!(in_network(a("ff01::1"), "interface_local_multicast").unwrap());
        assert!(!in_network(a("255.255.255.255"), "unicast").unwrap());
        assert!(in_network(a("192.168.1.7"), "192.168.1.0/24").unwrap());
        assert!(in_network(a("::ffff:192.168.1.7"), "192.168.1.7").unwrap());
        assert!(in_network(a("1.2.3.4"), "1.2.3.4/33").is_err());
        assert_eq!(is_internal(&[], "not an ip"), Ok(false));
    }

    #[test]
    fn community_ids() {
        // the Community ID specification's TCP example
        let id = community_id_of(
            Some("128.232.110.120".into()),
            Some("66.35.250.204".into()),
            [FlowValue::Null, FlowValue::Str("TCP".into()), n(34855), n(80), FlowValue::Null, FlowValue::Null],
            0,
        )
        .unwrap();
        assert_eq!(id, "1:LQU9qZlK+B5F3KDmev6m5PMibrg=");
        let seeded = community_id_of(
            Some("128.232.110.120".into()),
            Some("66.35.250.204".into()),
            [FlowValue::Null, FlowValue::Str("TCP".into()), n(34855), n(80), FlowValue::Null, FlowValue::Null],
            123,
        )
        .unwrap();
        assert_eq!(seeded, "1:hTSGlFQnR58UCk+NfKRZzA32dPg=");
        assert!(community_id_of(None, Some("1.2.3.4".into()), [FlowValue::Null, FlowValue::Null, n(1), n(2), FlowValue::Null, FlowValue::Null], 0).is_err());
    }
}
