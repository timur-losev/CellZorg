// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-net/resolution.md
// No Elastic source code consulted.
//
// The literal grammar of InetAddress.getAllByName: strict decimal IPv4 in
// one to four parts, IPv6 with one `::` and an optional dotted tail, a
// `%scope` suffix, and the POSIX forms refused as ambiguous.

use crate::{InetAddress, NetworkInterface, Scope};

/// A strict IPv4 literal (§2.1): at most 15 characters, one to four
/// decimal parts (leading zeros ignored), the last part filling the bytes
/// the others leave.
pub(crate) fn strict_ipv4(s: &str) -> Option<[u8; 4]> {
    if s.is_empty() || s.len() > 15 {
        return None;
    }
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() > 4 || parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let values: Vec<u64> = parts.iter().map(|p| p.parse::<u64>().ok()).collect::<Option<_>>()?;
    combine(&values)
}

/// The parts of a one- to four-part IPv4 form as one address: each part
/// but the last a byte, the last filling the rest.
fn combine(values: &[u64]) -> Option<[u8; 4]> {
    let (last, leading) = values.split_last()?;
    if leading.iter().any(|&v| v > 255) {
        return None;
    }
    let rest_bytes = 4 - leading.len();
    if *last >= 1u64 << (8 * rest_bytes) {
        return None;
    }
    let mut out = [0u8; 4];
    for (i, &v) in leading.iter().enumerate() {
        out[i] = v as u8;
    }
    let tail = last.to_be_bytes();
    out[leading.len()..].copy_from_slice(&tail[8 - rest_bytes..]);
    Some(out)
}

/// Whether the string is an IPv4 address under the POSIX inet_addr rules
/// (a leading 0 octal, 0x hexadecimal, one to four parts) though not a
/// strict literal (§2.4).
pub(crate) fn ambiguous_ipv4(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return false;
    }
    let mut values = Vec::new();
    for p in parts {
        let v = if let Some(hex) = p.strip_prefix("0x").or_else(|| p.strip_prefix("0X")) {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return false;
            }
            u64::from_str_radix(hex, 16).ok()
        } else if p.len() > 1 && p.starts_with('0') {
            if !p.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
                return false;
            }
            u64::from_str_radix(&p[1..], 8).ok()
        } else {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            p.parse::<u64>().ok()
        };
        match v {
            Some(v) => values.push(v),
            None => return false,
        }
    }
    combine(&values).is_some()
}

/// The 16 bytes of an IPv6 literal without a scope (§2.2), or None.
fn ipv6_bytes(s: &str) -> Option<[u8; 16]> {
    // a dotted IPv4 tail takes the last 32 bits
    let (head, tail) = match s.rfind(':') {
        Some(i) if s[i + 1..].contains('.') => (&s[..=i], Some(&s[i + 1..])),
        _ => (s, None),
    };
    let tail_bytes = match tail {
        Some(t) => {
            let parts: Vec<&str> = t.split('.').collect();
            if parts.len() != 4 {
                return None;
            }
            let mut b = [0u8; 4];
            for (i, p) in parts.iter().enumerate() {
                if p.is_empty() || !p.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                let v: u32 = p.parse().ok()?;
                if v > 255 {
                    return None;
                }
                b[i] = v as u8;
            }
            Some(b)
        }
        None => None,
    };
    // the head as groups; with a tail it ends with the ':' before it
    let head = match tail {
        Some(_) if head.ends_with("::") => head,
        Some(_) => &head[..head.len() - 1],
        None => head,
    };
    let group_count = if tail_bytes.is_some() { 6 } else { 8 };
    let parse_groups = |text: &str| -> Option<Vec<u16>> {
        if text.is_empty() {
            return Some(Vec::new());
        }
        text.split(':')
            .map(|g| {
                if g.is_empty() || !g.bytes().all(|c| c.is_ascii_hexdigit()) {
                    return None;
                }
                let v = u32::from_str_radix(g, 16).ok()?;
                u16::try_from(v).ok()
            })
            .collect()
    };
    let groups: Vec<u16> = match head.find("::") {
        Some(i) => {
            if head[i + 2..].contains("::") {
                return None;
            }
            let left = parse_groups(&head[..i])?;
            let right = parse_groups(&head[i + 2..])?;
            if left.len() + right.len() >= group_count {
                // `::` stands for at least one group
                return None;
            }
            let mut g = left;
            g.resize(group_count - right.len(), 0);
            g.extend(right);
            g
        }
        None => {
            let g = parse_groups(head)?;
            if g.len() != group_count {
                return None;
            }
            g
        }
    };
    let mut out = [0u8; 16];
    for (i, g) in groups.iter().enumerate() {
        out[2 * i..2 * i + 2].copy_from_slice(&g.to_be_bytes());
    }
    if let Some(t) = tail_bytes {
        out[12..].copy_from_slice(&t);
    }
    Some(out)
}

/// An IPv6 literal with an optional `%scope` (§2.2, §2.3); `original` is
/// the string the messages quote.
pub(crate) fn ipv6_with_scope(s: &str, original: &str) -> Result<InetAddress, String> {
    let invalid = || format!("{original}: invalid IPv6 address literal");
    let (text, scope) = match s.split_once('%') {
        Some((t, sc)) => (t, Some(sc)),
        None => (s, None),
    };
    let bytes = ipv6_bytes(text).ok_or_else(invalid)?;
    let address = InetAddress::from_bytes(&bytes);
    let Some(scope) = scope else {
        return Ok(address);
    };
    if scope.is_empty() {
        return Err(invalid());
    }
    if !address.is_ipv6() {
        return Err(format!("{original}: invalid IPv4-mapped address"));
    }
    // a decimal scope id in int range, not checked against the interfaces
    if scope.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(id) = scope.parse::<u32>() {
            if id <= i32::MAX as u32 {
                return Ok(address.with_scope(Scope::Id(id)));
            }
        }
    }
    // otherwise the name of an interface of the machine
    let interfaces = NetworkInterface::all().map_err(|e| e.to_string())?;
    let Some(intf) = interfaces.iter().find(|i| i.name == scope) else {
        return Err(format!("no such interface {scope}"));
    };
    if address.is_link_local() {
        // the interface's own link-local scope
        let id = intf.addresses.iter().find(|a| a.is_ipv6() && a.is_link_local()).map(|_| intf.index);
        return match id {
            Some(id) => Ok(address.with_scope(Scope::Interface { name: intf.name.clone(), id })),
            None => Err("no scope_id found".to_string()),
        };
    }
    Ok(address.with_scope(Scope::Interface { name: intf.name.clone(), id: 0 }))
}
