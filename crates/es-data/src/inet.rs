// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/network/InetAddresses.java
//   (a Guava-derived file: its own header carries Apache-2.0, not the
//   triple license of the files around it)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// IP string literals as Elasticsearch reads and prints them: no name
// lookups, IPv4 dotted quads without leading zeros, IPv6 with one "::"
// and an optional trailing dotted quad, a scope ID ("%...") dropped;
// RFC 5952 output (the longest run of two or more zero hextets as "::",
// the leftmost on a tie). Addresses are handled in the 16-byte form
// Lucene's InetAddressPoint indexes (IPv4 as ::ffff:a.b.c.d).
//
// JVM artifacts not carried over: the UTF-8 byte-slice entry points that
// spare a String allocation, and InetAddress objects (java.net folds an
// IPv4-mapped IPv6 address into an Inet4Address; `Addr` records which of
// the two the address is instead).

/// CIDRUtils.IPV4_PREFIX: the first 12 bytes of an IPv4-mapped address.
pub const IPV4_PREFIX: [u8; 12] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff];

const IPV4_PART_COUNT: usize = 4;
const IPV6_PART_COUNT: usize = 8;

/// An address as InetAddress.getByAddress returns it: 4 bytes for IPv4
/// (also for an IPv4-mapped IPv6 literal), else 16.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Addr {
    V4([u8; 4]),
    V6([u8; 16]),
}

impl Addr {
    /// InetAddressPoint.encode: the 16-byte form.
    pub fn encode(self) -> [u8; 16] {
        match self {
            Addr::V4(b) => {
                let mut out = [0u8; 16];
                out[..12].copy_from_slice(&IPV4_PREFIX);
                out[12..].copy_from_slice(&b);
                out
            }
            Addr::V6(b) => b,
        }
    }

    /// InetAddressPoint.decode: an IPv4-mapped encoding decodes as IPv4.
    pub fn decode(bytes: &[u8; 16]) -> Addr {
        if bytes[..12] == IPV4_PREFIX {
            Addr::V4([bytes[12], bytes[13], bytes[14], bytes[15]])
        } else {
            Addr::V6(*bytes)
        }
    }

    /// InetAddress.getAddress().length
    pub fn len(self) -> usize {
        match self {
            Addr::V4(_) => 4,
            Addr::V6(_) => 16,
        }
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Addr::V4(b) => b,
            Addr::V6(b) => b,
        }
    }
}

/// The "'x' is not an IP string literal." failure.
pub fn invalid_ip_string_literal(ip: &str) -> String {
    format!("'{}' is not an IP string literal.", truncate_for_error(ip))
}

/// Strings.truncateForError: at most 1024 UTF-16 units of user input,
/// "..." when cut, a surrogate pair kept whole.
pub fn truncate_for_error(input: &str) -> String {
    const MAX: usize = 1024;
    let units: Vec<u16> = input.encode_utf16().collect();
    if units.len() <= MAX {
        return input.to_string();
    }
    let mut end = MAX;
    if (0xD800..0xDC00).contains(&units[end - 1]) {
        end -= 1;
    }
    String::from_utf16_lossy(&units[..end]) + "..."
}

/// encodeAsIpv6: the 16-byte form of an IP string literal, or the
/// IllegalArgumentException message.
pub fn encode_as_ipv6(ip: &str) -> Result<[u8; 16], String> {
    match ip_string_to_bytes(ip.as_bytes(), true) {
        Some(b) => Ok(b.try_into().expect("16 bytes")),
        None => Err(invalid_ip_string_literal(ip)),
    }
}

/// forString: the address of an IP string literal, or the
/// IllegalArgumentException message.
pub fn for_string(ip: &str) -> Result<Addr, String> {
    match ip_string_to_bytes(ip.as_bytes(), false) {
        Some(b) => Ok(bytes_to_addr(&b)),
        None => Err(invalid_ip_string_literal(ip)),
    }
}

/// InetAddress.getByAddress: a 16-byte IPv4-mapped address becomes IPv4.
fn bytes_to_addr(b: &[u8]) -> Addr {
    if b.len() == 4 {
        Addr::V4(b.try_into().expect("4 bytes"))
    } else {
        let a: [u8; 16] = b.try_into().expect("16 bytes");
        Addr::decode(&a)
    }
}

fn ip_string_to_bytes(ip: &[u8], as_ipv6: bool) -> Option<Vec<u8>> {
    // a first pass categorizes the characters
    let mut index_of_last_colon: Option<usize> = None;
    let mut has_dot = false;
    let mut length = ip.len();
    for (i, &c) in ip.iter().enumerate() {
        if c & 0x80 != 0 {
            return None; // ASCII only
        } else if c == b'.' {
            has_dot = true;
        } else if c == b':' {
            if has_dot {
                return None; // no colon after a dot
            }
            index_of_last_colon = Some(i);
        } else if c == b'%' {
            if i == ip.len() - 1 {
                return None; // an empty scope ID
            }
            length = i; // the scope ID is ignored
            break;
        }
    }
    let ip = &ip[..length];
    if let Some(last_colon) = index_of_last_colon {
        if has_dot {
            let converted = convert_dotted_quad_to_hex(ip, last_colon)?;
            return text_to_numeric_format_v6(&converted);
        }
        text_to_numeric_format_v6(ip)
    } else if has_dot {
        text_to_numeric_format_v4(ip, as_ipv6)
    } else {
        None
    }
}

fn convert_dotted_quad_to_hex(ip: &[u8], index_of_last_colon: usize) -> Option<Vec<u8>> {
    let quad_offset = index_of_last_colon + 1;
    let quad = text_to_numeric_format_v4(&ip[quad_offset..], false)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = ip[..quad_offset].to_vec();
    for (i, pair) in quad.chunks(2).enumerate() {
        if i == 1 {
            result.push(b':');
        }
        for b in pair {
            result.push(HEX[(b >> 4) as usize]);
            result.push(HEX[(b & 0x0f) as usize]);
        }
    }
    Some(result)
}

fn text_to_numeric_format_v4(ip: &[u8], as_ipv6: bool) -> Option<Vec<u8>> {
    let (mut bytes, mut octet) = if as_ipv6 {
        let mut b = vec![0u8; IPV6_PART_COUNT * 2];
        b[..12].copy_from_slice(&IPV4_PREFIX);
        (b, 12usize)
    } else {
        (vec![0u8; IPV4_PART_COUNT], 0usize)
    };
    let mut digits = 0u32;
    let mut current = 0u32;
    for &c in ip {
        if c == b'.' {
            if octet >= bytes.len() || digits == 0 || current > 255 {
                return None;
            }
            bytes[octet] = current as u8;
            octet += 1;
            current = 0;
            digits = 0;
        } else if c.is_ascii_digit() {
            if digits != 0 && current == 0 {
                return None; // a leading 0
            }
            current = current * 10 + (c - b'0') as u32;
            if current > 255 {
                // Java's int keeps counting; anything above 255 fails at the
                // next dot or the end either way
                current = 256;
            }
            digits += 1;
        } else {
            return None;
        }
    }
    if octet != bytes.len() - 1 || digits == 0 || current > 255 {
        return None;
    }
    bytes[octet] = current as u8;
    Some(bytes)
}

fn text_to_numeric_format_v6(ip: &[u8]) -> Option<Vec<u8>> {
    let length = ip.len();
    if length < 2 {
        return None; // "::" at least
    }
    if ip[0] == b':' && ip[1] != b':' {
        return None; // no single leading colon
    }
    if ip[length - 1] == b':' && ip[length - 2] != b':' {
        return None; // no single trailing colon
    }
    let mut bytes: Vec<u8> = Vec::with_capacity(16);
    let mut compressed_hextet_index: Option<usize> = None;
    let mut hextet_index = 0usize;
    let mut current_hextet_start = 0usize;
    let mut current_hextet: u32 = 0;
    let put_hextet = |bytes: &mut Vec<u8>, hextet: u32| -> bool {
        if bytes.len() + 2 > 16 || hextet > 0xffff {
            return false;
        }
        bytes.extend_from_slice(&(hextet as u16).to_be_bytes());
        true
    };
    for (i, &c) in ip.iter().enumerate() {
        if c == b':' {
            if current_hextet_start == i {
                // "::"
                if compressed_hextet_index.is_some() && i != 1 {
                    return None; // a second "::"
                }
                compressed_hextet_index = Some(hextet_index);
            } else {
                if !put_hextet(&mut bytes, current_hextet) {
                    return None;
                }
                current_hextet = 0;
                hextet_index += 1;
            }
            current_hextet_start = i + 1;
        } else {
            let digit = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                b'A'..=b'F' => c - b'A' + 10,
                _ => return None,
            };
            // Java's int arithmetic: values beyond 0xffff fail in putHextet
            current_hextet = (current_hextet.saturating_mul(16)).saturating_add(digit as u32);
        }
    }
    if current_hextet_start < length {
        if !put_hextet(&mut bytes, current_hextet) {
            return None;
        }
        hextet_index += 1;
    }
    bytes.resize(16, 0);
    if let Some(start) = compressed_hextet_index {
        if hextet_index >= IPV6_PART_COUNT {
            return None;
        }
        // shiftHextetsRight
        let shift = IPV6_PART_COUNT - hextet_index;
        for h in (start..hextet_index).rev() {
            let at = h * 2;
            let (hi, lo) = (bytes[at], bytes[at + 1]);
            bytes[at] = 0;
            bytes[at + 1] = 0;
            bytes[at + shift * 2] = hi;
            bytes[at + shift * 2 + 1] = lo;
        }
    } else if hextet_index != IPV6_PART_COUNT {
        return None;
    }
    Some(bytes)
}

/// toAddrString (NetworkAddress.format without a port): IPv4 dotted, IPv6
/// compressed lower-case hex.
pub fn to_addr_string(addr: Addr) -> String {
    match addr {
        Addr::V4(b) => format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3]),
        Addr::V6(b) => {
            let mut hextets = [0i32; IPV6_PART_COUNT];
            for (i, h) in hextets.iter_mut().enumerate() {
                *h = (b[2 * i] as i32) << 8 | b[2 * i + 1] as i32;
            }
            compress_longest_run_of_zeroes(&mut hextets);
            hextets_to_ipv6_string(&hextets)
        }
    }
}

fn compress_longest_run_of_zeroes(hextets: &mut [i32; IPV6_PART_COUNT]) {
    let mut best_run_start: isize = -1;
    let mut best_run_length: isize = -1;
    let mut run_start: isize = -1;
    for i in 0..=hextets.len() {
        if i < hextets.len() && hextets[i] == 0 {
            if run_start < 0 {
                run_start = i as isize;
            }
        } else if run_start >= 0 {
            let run_length = i as isize - run_start;
            if run_length > best_run_length {
                best_run_start = run_start;
                best_run_length = run_length;
            }
            run_start = -1;
        }
    }
    if best_run_length >= 2 {
        for h in &mut hextets[best_run_start as usize..(best_run_start + best_run_length) as usize] {
            *h = -1;
        }
    }
}

fn hextets_to_ipv6_string(hextets: &[i32; IPV6_PART_COUNT]) -> String {
    let mut buf = String::with_capacity(39);
    let mut last_was_number = false;
    for (i, &h) in hextets.iter().enumerate() {
        let this_is_number = h >= 0;
        if this_is_number {
            if last_was_number {
                buf.push(':');
            }
            buf.push_str(&format!("{h:x}"));
        } else if i == 0 || last_was_number {
            buf.push_str("::");
        }
        last_was_number = this_is_number;
    }
    buf
}

/// The failures of parseCidr: (exception type, message).
pub type CidrError = (&'static str, String);

/// parseCidr: address and prefix length of "ip/prefix".
pub fn parse_cidr(masked: &str) -> Result<(Addr, u32), CidrError> {
    // String.split("/") drops trailing empty strings
    let mut fields: Vec<&str> = masked.split('/').collect();
    while fields.last() == Some(&"") {
        fields.pop();
    }
    if fields.len() != 2 {
        return Err((
            "illegal_argument_exception",
            format!("Expected [ip/prefix] but was [{}]", truncate_for_error(masked)),
        ));
    }
    let address_string = fields[0];
    let address = for_string(address_string).map_err(|m| ("illegal_argument_exception", m))?;
    if address_string.contains(':') && address.len() == 4 {
        return Err((
            "illegal_argument_exception",
            format!(
                "CIDR notation is not allowed with IPv6-mapped IPv4 address [{}] as it introduces ambiguity as to whether the prefix length should be interpreted as a v4 prefix length or a v6 prefix length",
                truncate_for_error(address_string)
            ),
        ));
    }
    // Integer.parseInt (Rust's parse agrees on signs and ASCII digits)
    let prefix_length: i32 = fields[1]
        .parse::<i32>()
        .ok()
        .ok_or_else(|| ("number_format_exception", format!("For input string: \"{}\"", truncate_for_error(fields[1]))))?;
    if prefix_length < 0 || prefix_length as usize > 8 * address.len() {
        return Err((
            "illegal_argument_exception",
            format!(
                "Illegal prefix length [{prefix_length}] in [{}]. Must be 0-32 for IPv4 ranges, 0-128 for IPv6 ranges",
                truncate_for_error(masked)
            ),
        ));
    }
    Ok((address, prefix_length as u32))
}

/// parseIpRangeFromCidr: the first and last address of the range, in the
/// address's own length.
pub fn ip_range_from_cidr(masked: &str) -> Result<(Addr, Addr), CidrError> {
    let (address, prefix) = parse_cidr(masked)?;
    let mut lower = address.bytes().to_vec();
    let mut upper = lower.clone();
    for i in prefix as usize..8 * lower.len() {
        let m = 1u8 << (7 - (i & 7));
        lower[i >> 3] &= !m;
        upper[i >> 3] |= m;
    }
    Ok((bytes_to_addr(&lower), bytes_to_addr(&upper)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(s: &str) -> Option<[u8; 16]> {
        encode_as_ipv6(s).ok()
    }

    #[test]
    fn parses_like_inet_addresses() {
        assert_eq!(&enc("192.168.0.1").unwrap()[10..], &[0xff, 0xff, 192, 168, 0, 1]);
        assert_eq!(for_string("192.168.0.1"), Ok(Addr::V4([192, 168, 0, 1])));
        assert_eq!(for_string("::ffff:1.2.3.4"), Ok(Addr::V4([1, 2, 3, 4])));
        assert_eq!(for_string("::1").map(|a| a.len()), Ok(16));
        for bad in ["01.2.3.4", "1.2.3", "1.2.3.4.5", "256.1.1.1", "1..2.3", "a", "", ":1::", "1:2:3:4:5:6:7:8:9", "::1::2", "1.2.3.4:5", "1.2.3.4%", "fe80::1%"] {
            assert!(enc(bad).is_none(), "{bad}");
        }
        assert!(enc("fe80::1%eth0").is_some());
        assert!(enc("::").is_some());
        assert!(enc("1:2:3:4:5:6:7:8").is_some());
        assert!(enc("1::").is_some());
        assert!(enc("::1.2.3.4").is_some());
        assert!(enc("12345::1").is_none());
        assert_eq!(encode_as_ipv6("x").unwrap_err(), "'x' is not an IP string literal.");
    }

    #[test]
    fn formats_rfc5952() {
        let f = |s: &str| to_addr_string(Addr::decode(&enc(s).unwrap()));
        assert_eq!(f("192.168.0.1"), "192.168.0.1");
        assert_eq!(f("2001:0db8:0000:0000:0000:0000:0000:0001"), "2001:db8::1");
        assert_eq!(f("2001:db8:0:1:0:0:0:1"), "2001:db8:0:1::1");
        assert_eq!(f("1:0:0:2:0:0:3:4"), "1::2:0:0:3:4");
        assert_eq!(f("::"), "::");
        assert_eq!(f("1:0:2:3:4:5:6:7"), "1:0:2:3:4:5:6:7");
    }

    #[test]
    fn cidr_ranges() {
        let (lo, hi) = ip_range_from_cidr("192.168.0.0/16").unwrap();
        assert_eq!((lo, hi), (Addr::V4([192, 168, 0, 0]), Addr::V4([192, 168, 255, 255])));
        assert_eq!(parse_cidr("1.2.3.4").unwrap_err().1, "Expected [ip/prefix] but was [1.2.3.4]");
        assert_eq!(parse_cidr("1.2.3.4/33").unwrap_err().1, "Illegal prefix length [33] in [1.2.3.4/33]. Must be 0-32 for IPv4 ranges, 0-128 for IPv6 ranges");
        assert_eq!(parse_cidr("1.2.3.4/x").unwrap_err(), ("number_format_exception", "For input string: \"x\"".into()));
    }
}
