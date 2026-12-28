// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-net/networkinterface.md
// No Elastic source code consulted.
//
// The machine's network interfaces as NetworkInterface lists them: names,
// display names, indexes, whether each is up, and each one's addresses in
// the order the JDK reports them (IPv6 before IPv4).

use crate::InetAddress;

/// One NetworkInterface.
#[derive(Debug, Clone)]
pub struct NetworkInterface {
    /// getName()
    pub name: String,
    /// getDisplayName()
    pub display_name: String,
    /// getIndex()
    pub index: u32,
    /// isUp()
    pub up: bool,
    /// getInetAddresses(), in order
    pub addresses: Vec<InetAddress>,
}

impl NetworkInterface {
    /// toString(): `name:<name> (<display name>)`
    pub fn to_java_string(&self) -> String {
        format!("name:{} ({})", self.name, self.display_name)
    }

    /// List<NetworkInterface>.toString()
    pub fn list_to_string(list: &[NetworkInterface]) -> String {
        let items: Vec<String> = list.iter().map(NetworkInterface::to_java_string).collect();
        format!("[{}]", items.join(", "))
    }

    /// NetworkInterface.getNetworkInterfaces(), in its order.
    pub fn all() -> std::io::Result<Vec<NetworkInterface>> {
        os::interfaces()
    }
}

/// IPv6 addresses before IPv4 ones, each family in the order given (§2.4)
fn ipv6_first(addresses: Vec<InetAddress>) -> Vec<InetAddress> {
    let (v6, v4): (Vec<InetAddress>, Vec<InetAddress>) = addresses.into_iter().partition(InetAddress::is_ipv6);
    v6.into_iter().chain(v4).collect()
}

#[cfg(windows)]
mod os {
    //! Windows (§2): every interface the IP helper reports, named by its
    //! interface name (`<type>_<n>`), described by the adapter description,
    //! ordered by interface type then per-type number (the LUID's order).
    //! The loopback ::1 carries no scope; a link-local IPv6 address carries
    //! the interface's name.

    use super::{ipv6_first, NetworkInterface};
    use crate::{InetAddress, Scope};
    use std::ffi::c_void;

    #[repr(C)]
    struct SocketAddress {
        sockaddr: *const u8,
        length: i32,
    }

    #[repr(C)]
    struct UnicastAddress {
        length: u32,
        flags: u32,
        next: *const UnicastAddress,
        address: SocketAddress,
    }

    /// The leading members of IP_ADAPTER_ADDRESSES, up to the LUID
    #[repr(C)]
    struct AdapterAddresses {
        length: u32,
        if_index: u32,
        next: *const AdapterAddresses,
        adapter_name: *const u8,
        first_unicast: *const UnicastAddress,
        first_anycast: *const c_void,
        first_multicast: *const c_void,
        first_dns_server: *const c_void,
        dns_suffix: *const u16,
        description: *const u16,
        friendly_name: *const u16,
        physical_address: [u8; 8],
        physical_address_length: u32,
        flags: u32,
        mtu: u32,
        if_type: u32,
        oper_status: i32,
        ipv6_if_index: u32,
        zone_indices: [u32; 16],
        first_prefix: *const c_void,
        transmit_link_speed: u64,
        receive_link_speed: u64,
        first_wins_server: *const c_void,
        first_gateway: *const c_void,
        ipv4_metric: u32,
        ipv6_metric: u32,
        luid: u64,
    }

    #[link(name = "iphlpapi")]
    extern "system" {
        fn GetAdaptersAddresses(family: u32, flags: u32, reserved: *const c_void, addresses: *mut u8, size: *mut u32) -> u32;
        fn ConvertInterfaceLuidToNameW(luid: *const u64, name: *mut u16, length: usize) -> u32;
    }

    const AF_UNSPEC: u32 = 0;
    const AF_INET: u16 = 2;
    const AF_INET6: u16 = 23;
    // GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_INCLUDE_ALL_INTERFACES
    const FLAGS: u32 = 0x2 | 0x4 | 0x8 | 0x100;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    const IF_OPER_STATUS_UP: i32 = 1;

    fn wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut len = 0;
        // SAFETY: a NUL-terminated wide string of the adapter list
        while unsafe { *p.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` units read above
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
    }

    fn luid_name(luid: u64) -> Option<String> {
        let mut buf = [0u16; 257];
        // SAFETY: a buffer of the length given
        let rc = unsafe { ConvertInterfaceLuidToNameW(&luid, buf.as_mut_ptr(), buf.len()) };
        if rc != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    /// The address of a SOCKADDR, with its scope id for IPv6
    fn sockaddr(p: *const u8, len: i32) -> Option<(InetAddress, u32)> {
        if p.is_null() || len < 2 {
            return None;
        }
        // SAFETY: the SOCKADDR the adapter list points at, of `len` bytes
        let bytes = unsafe { std::slice::from_raw_parts(p, len as usize) };
        let family = u16::from_ne_bytes([bytes[0], bytes[1]]);
        match family {
            AF_INET if bytes.len() >= 8 => Some((InetAddress::from_bytes(&bytes[4..8]), 0)),
            AF_INET6 if bytes.len() >= 28 => {
                let scope = u32::from_ne_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
                Some((InetAddress::from_bytes(&bytes[8..24]), scope))
            }
            _ => None,
        }
    }

    pub(super) fn interfaces() -> std::io::Result<Vec<NetworkInterface>> {
        let mut size: u32 = 32 * 1024;
        let mut buf: Vec<u64> = Vec::new();
        for _ in 0..4 {
            buf = vec![0u64; (size as usize).div_ceil(8)];
            // SAFETY: a buffer of `size` bytes, 8-byte aligned
            let rc = unsafe { GetAdaptersAddresses(AF_UNSPEC, FLAGS, std::ptr::null(), buf.as_mut_ptr().cast(), &mut size) };
            match rc {
                0 => break,
                ERROR_BUFFER_OVERFLOW => continue,
                // ERROR_NO_DATA: no interface at all
                232 => return Ok(Vec::new()),
                other => return Err(std::io::Error::from_raw_os_error(other as i32)),
            }
        }
        let mut out: Vec<(u64, NetworkInterface)> = Vec::new();
        let mut p = buf.as_ptr() as *const AdapterAddresses;
        while !p.is_null() {
            // SAFETY: an element of the list GetAdaptersAddresses filled
            let a = unsafe { &*p };
            let name = luid_name(a.luid).unwrap_or_default();
            let index = if a.if_index != 0 { a.if_index } else { a.ipv6_if_index };
            let mut addresses = Vec::new();
            let mut u = a.first_unicast;
            while !u.is_null() {
                // SAFETY: an element of the adapter's unicast list
                let ua = unsafe { &*u };
                if let Some((address, scope_id)) = sockaddr(ua.address.sockaddr, ua.address.length) {
                    let address = if address.is_ipv6() && address.is_link_local() {
                        address.with_scope(Scope::Interface { name: name.clone(), id: scope_id })
                    } else {
                        address
                    };
                    addresses.push(address);
                }
                u = ua.next;
            }
            out.push((
                a.luid,
                NetworkInterface {
                    name,
                    display_name: wide(a.description),
                    index,
                    up: a.oper_status == IF_OPER_STATUS_UP,
                    addresses: ipv6_first(addresses),
                },
            ));
            p = a.next;
        }
        // the LUID: interface type in the top 16 bits, then the per-type number
        out.sort_by_key(|(luid, _)| (luid >> 48, (luid >> 24) & 0xff_ffff));
        Ok(out.into_iter().map(|(_, i)| i).collect())
    }
}

#[cfg(unix)]
mod os {
    //! Unix (§3): interfaces discovered from their addresses, IPv4 first
    //! then IPv6, each newly found interface and address put at the front;
    //! names are the kernel's, display names the same; every IPv6 address
    //! carries its interface as its scope.

    use super::{ipv6_first, NetworkInterface};
    use crate::{InetAddress, Scope};

    pub(super) fn interfaces() -> std::io::Result<Vec<NetworkInterface>> {
        let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills the list pointer, freed below
        if unsafe { libc::getifaddrs(&mut head) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut v4: Vec<(String, bool, InetAddress)> = Vec::new();
        let mut v6: Vec<(String, bool, InetAddress)> = Vec::new();
        let mut p = head;
        while !p.is_null() {
            // SAFETY: an element of the list getifaddrs returned
            let ifa = unsafe { &*p };
            p = ifa.ifa_next;
            if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
                continue;
            }
            // SAFETY: a NUL-terminated interface name
            let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_string_lossy().into_owned();
            let up = ifa.ifa_flags & libc::IFF_UP as u32 != 0;
            // SAFETY: the address's family field
            let family = i32::from(unsafe { (*ifa.ifa_addr).sa_family });
            if family == libc::AF_INET {
                // SAFETY: an AF_INET address is a sockaddr_in
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                v4.push((name, up, InetAddress::from_bytes(&sin.sin_addr.s_addr.to_ne_bytes())));
            } else if family == libc::AF_INET6 {
                // SAFETY: an AF_INET6 address is a sockaddr_in6
                let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                let address = InetAddress::from_bytes(&sin6.sin6_addr.s6_addr)
                    .with_scope(Scope::Interface { name: name.clone(), id: sin6.sin6_scope_id });
                v6.push((name, up, address));
            }
        }
        // SAFETY: the list getifaddrs returned
        unsafe { libc::freeifaddrs(head) };
        let mut out: Vec<NetworkInterface> = Vec::new();
        for (name, up, address) in v4.into_iter().chain(v6) {
            match out.iter().position(|i| i.name == name) {
                Some(at) => out[at].addresses.insert(0, address),
                None => {
                    let c_name = std::ffi::CString::new(name.clone()).unwrap_or_default();
                    // SAFETY: a NUL-terminated name
                    let index = unsafe { libc::if_nametoindex(c_name.as_ptr()) };
                    out.insert(0, NetworkInterface { display_name: name.clone(), name, index, up, addresses: vec![address] });
                }
            }
        }
        for i in &mut out {
            i.addresses = ipv6_first(std::mem::take(&mut i.addresses));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loopback_interface_has_the_loopback_addresses() {
        let all = NetworkInterface::all().expect("interfaces");
        let lo = all.iter().find(|i| i.addresses.iter().any(InetAddress::is_loopback)).expect("a loopback interface");
        assert!(lo.up);
        assert!(lo.addresses.iter().any(|a| a.host_address() == "127.0.0.1"));
        if cfg!(windows) {
            assert_eq!(lo.name, "loopback_0");
            assert_eq!(lo.index, 1);
            // IPv6 first, ::1 without a scope
            let text: Vec<String> = lo.addresses.iter().map(InetAddress::to_java_string).collect();
            assert_eq!(text, ["/0:0:0:0:0:0:0:1", "/127.0.0.1"]);
            assert_eq!(lo.to_java_string(), "name:loopback_0 (Software Loopback Interface 1)");
        }
    }
}
