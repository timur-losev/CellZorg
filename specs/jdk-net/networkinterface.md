# `java.net.NetworkInterface` on Windows and Linux

Pinned JDK and method: see `README.md`. Probe: `probes/nif.jsh`. Its raw
output is not kept because it holds machine-specific addresses. The excerpts
below are redacted: only loopback addresses and generic adapter names are
shown.

## 1. What the API promises

The Javadoc promises no order for `getNetworkInterfaces()`,
`networkInterfaces()`, `getInetAddresses()` or `inetAddresses()`. It promises
only that the interface list contains at least one element, possibly a
loopback interface. Everything about order below is **observed behaviour of
this JDK** and must be treated as an implementation property, not a contract.

Common to both OSes (observed on Windows; documented):

| Member | Behaviour |
|---|---|
| `getName()` | the OS-level short name (§2.1, §3.1) |
| `getDisplayName()` | Windows: the adapter description. Linux: same as the name |
| `toString()` | `name:<getName()> (<getDisplayName()>)` |
| `getIndex()` | the OS interface index, a positive `int` (§2.2, §3.2) |
| `getByName(null)` | `NullPointerException` (message `null`) |
| `getByName("nonexistent")` | `null` |
| `getByIndex(0)` | `null` |
| `getByIndex(-1)` | `IllegalArgumentException: Interface index can't be negative` |
| `getByInetAddress(127.0.0.1)`, `getByInetAddress(::1)` | the loopback interface |
| repeated enumeration | the same order every time on the same machine state. `getNetworkInterfaces()` and `networkInterfaces()` give the same order |

`List<NetworkInterface>.toString()` joins the elements' `toString()` with
`", "` in `[ ]`:

```
[name:loopback_0 (Software Loopback Interface 1), name:tunnel_32512 (Microsoft Teredo Tunneling Adapter)]   (Windows shape)
[name:eth0 (eth0), name:lo (lo)]                                                                             (Linux shape, not observed)
```

## 2. Windows (observed, Windows 10 x86_64)

### 2.1 Names

Names are the Windows interface names of the form `<type>_<n>`, all lowercase.
`<type>` comes from the interface type and `<n>` is a per-type number. The
older JDK names `lo`, `eth0`, `net0`, `ppp0` and `wlan0` are **not** used.
Prefixes observed:

| Prefix | Interfaces seen with it |
|---|---|
| `ethernet_` | physical and virtual Ethernet adapters, WAN miniports, Hyper-V and Bluetooth PAN adapters |
| `wireless_` | Wi-Fi adapters and Wi-Fi Direct virtual adapters |
| `loopback_` | `loopback_0`, the only loopback |
| `tunnel_` | Teredo, 6to4, IP-HTTPS, IKEv2, L2TP, PPTP, SSTP |
| `ppp_` | PPPoE and RAS async adapters |

Numbers: real adapters get numbers from 32768 up (`ethernet_32768`,
`wireless_32768`, `ppp_32768`). System tunnels use 32512 and up
(`tunnel_32512`). Filter-driver pseudo-interfaces stacked on an adapter use
small numbers from 0 up (`ethernet_0` … `ethernet_14`, `wireless_0` …
`wireless_15`). Other Windows interface types would yield other prefixes;
they were not present on the probe machine.

Interface-name scopes in IPv6 literals use these names: `::1%loopback_0`
(`resolution.md` §2.3).

### 2.2 Display name, index, state

- `getDisplayName()` is the adapter description, for example
  `Software Loopback Interface 1`, `Microsoft Teredo Tunneling Adapter`,
  `WAN Miniport (IP)`, `Hyper-V Virtual Ethernet Adapter`. Filter
  pseudo-interfaces have the adapter description plus the filter name and a
  suffix, for example
  `WAN Miniport (IP)-WFP Native MAC Layer LightWeight Filter-0000`.
- `toString()`: `name:loopback_0 (Software Loopback Interface 1)`,
  `name:tunnel_32512 (Microsoft Teredo Tunneling Adapter)`.
- `getIndex()` is the Windows interface index. The loopback interface has
  index **1**, so `getByIndex(1)` returns it. Indexes are small positive
  integers but are not in enumeration order.
- `isUp()` is true for operationally up interfaces. That includes interfaces
  without any address, such as WAN miniports and filter pseudo-interfaces.
  Disconnected adapters report false.
- `isLoopback()` is true only for `loopback_0`.
- The loopback interface: `getMTU()` = 1500, `getHardwareAddress()` = `null`,
  `supportsMulticast()` = true, `isVirtual()` = false, `getParent()` = `null`.

### 2.3 Which interfaces are listed, and in what order

- **All** interfaces are listed, including those with no addresses and those
  that are down. On the probe machine there were 56, most without addresses.
- Order observed: grouped by interface type, then by the per-type number
  ascending. The types came in the order ethernet, ppp, loopback, wireless,
  tunnel, which is the ascending order of the Windows interface-type codes
  (6, 23, 24, 71, 131). Within `ethernet_` the order was 0, 1, …, 14, then
  32768, 32769, …. The order is **not** by `getIndex()`. So `loopback_0` is
  not first: it came after all `ethernet_*` and `ppp_*` entries.

Redacted shape of the observed list:

```
idx=25 name=ethernet_0  … idx=51 name=ethernet_14      (filter pseudo-interfaces, no addresses)
idx=23 name=ethernet_32768 … name=ethernet_32782       (adapters)
idx=11 name=ppp_32768, idx=6 name=ppp_32769
idx=1  name=loopback_0  display=Software Loopback Interface 1  addrs=[/0:0:0:0:0:0:0:1, /127.0.0.1]
idx=5  name=wireless_0 … name=wireless_15, wireless_32768 …
idx=17 name=tunnel_32512 … name=tunnel_32771
```

### 2.4 Addresses of one interface

- The loopback interface reports **both** loopback addresses, **IPv6 first**:
  - `getInetAddresses()` gives `[/0:0:0:0:0:0:0:1, /127.0.0.1]`, and
    `inetAddresses().toList()` gives the same.
  - `getInterfaceAddresses()` gives
    `[/0:0:0:0:0:0:0:1/128 [null], /127.0.0.1/8 [/127.255.255.255]]`. The
    format is `<address>/<prefix length> [<broadcast>]`, and IPv6 has no
    broadcast.
- The loopback `::1` carries **no** scope suffix in its text.
- On every interface that had both families, the IPv6 addresses came before
  the IPv4 addresses. An adapter showed `[/fe80:…%ethernet_32779, /192.168.x.y]`
  (redacted).
- Link-local IPv6 addresses carry the interface **name** as their scope in the
  text: `%ethernet_32779`, `%wireless_32768`.
- No address of any interface was a duplicate of another.

## 3. Linux [Linux, not observed]

No Linux machine was available. Everything in this section comes from the
public OpenJDK source of the Unix network-interface code (master branch, not
the exact 27.0.1.1 tag; see `README.md` for provenance) and from widely
reported runtime output. Confirm it on Linux before relying on it.

### 3.1 Names and display names

- Names are the kernel interface names: `lo`, `eth0`, `enp3s0`, `wlan0`,
  `wlp2s0`, `docker0`, `veth…`, `br-…`. An IPv4 alias such as `eth0:1` appears
  as a sub-interface (`getParent()` = `eth0`, `isVirtual()` = true).
- `getDisplayName()` is the same string as `getName()`, so `toString()` is
  `name:lo (lo)` and `name:eth0 (eth0)`.

### 3.2 Index and state

- `getIndex()` is the kernel ifindex. `lo` is normally **1**.
- `isUp()` reflects the kernel `IFF_UP` flag and is read live.

### 3.3 Which interfaces are listed, and in what order

- Interfaces are discovered from their addresses: IPv4 addresses first, via
  the kernel's interface-configuration list, then IPv6 addresses from
  `/proc/net/if_inet6`. **An interface with no address is not listed.** A down
  interface that still has an address is listed.
- Each newly discovered interface goes to the **front** of the result. So the
  enumeration order is roughly the **reverse** of discovery order. Interfaces
  seen only through IPv6 come first, then the IPv4-bearing interfaces in
  reverse kernel order. A typical machine therefore reports `eth0` before
  `lo`: `[name:eth0 (eth0), name:lo (lo)]`.

### 3.4 Addresses of one interface

- Each newly discovered address goes to the front of its interface's list.
  Because IPv6 addresses are discovered after IPv4 ones, **IPv6 addresses come
  first**, then the IPv4 addresses in reverse kernel order.
- IPv6 addresses carry the interface as their scope, so `lo` typically
  reports `[/0:0:0:0:0:0:0:1%lo, /127.0.0.1]`, with the `%lo` suffix (unlike
  Windows, where loopback `::1` has no suffix). A link-local address reads
  `/fe80:…%eth0`.
- If IPv6 is unavailable (disabled in the kernel, or
  `java.net.preferIPv4Stack=true`), only IPv4 addresses are reported.

## 4. Consequences for `equals` and hashing

The scope suffix does not affect `equals()` or `hashCode()`
(`inetaddress.md` §2.3, §3). `/0:0:0:0:0:0:0:1%lo` from a Linux interface
equals `::1` parsed from text, and both hash to 1. Code that collects
interface addresses into a `HashSet` therefore removes duplicates across
scopes. Its iteration order is fixed by the hash rules of `inetaddress.md` §7,
not by the enumeration order above.
