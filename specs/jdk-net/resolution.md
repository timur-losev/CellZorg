# `getByName` / `getAllByName`, literal grammar, `preferIPv6Addresses`, `InetSocketAddress`

Pinned JDK and method: see `README.md`. Probes: `probes/resolve.jsh`,
`probes/ambig.jsh`, `probes/zeros.jsh`, `probes/misc.jsh`, `probes/prefer.jsh`,
`probes/Order.java` with `probes/spi/probe/FixedProvider.java`, `probes/Lh.java`.

## 1. Overview of `getAllByName(host)`

`getByName(host)` returns the first element of `getAllByName(host)`. Both
throw `UnknownHostException` (a checked `IOException`). Processing, as
observed:

1. `host` is `null` or `""`: return a one-element array holding the loopback
   address, the same value as `getLoopbackAddress()`, with host name
   `localhost` (§4). The OS is not consulted.
2. `host` starts with `[`: it must end with `]` and the inside must be an IPv6
   literal (§2.2, §2.3). Otherwise the result is
   `UnknownHostException: <host>: invalid IPv6 address literal`. The message
   quotes the whole original string, brackets included.
3. `host` is an IPv4 literal under the strict grammar (§2.1): return one
   `Inet4Address` without a host name. No lookup is done.
4. `host` contains `:` and parses as an IPv6 literal, optionally with
   `%scope`: return one address without a host name (an `Inet4Address` if
   IPv4-mapped). If it contains `:` but does not parse:
   `UnknownHostException: <host>: invalid IPv6 address literal`. Scope
   errors have their own messages (§2.3).
5. `host` is an "ambiguous" IPv4 literal (§2.4): throw
   `UnknownHostException` whose message is exactly `<host>`, without
   consulting the OS. The system property
   `jdk.net.allowAmbiguousIPAddressLiterals=true` turns this check off, and
   the string then goes to step 6.
6. Anything else is a host name. It goes to the system-wide resolver (§5).
   Results carry the host name as given, and failures carry an OS-dependent
   message.

A literal never triggers a lookup, so `toString()` of its result starts with
`/` (`inetaddress.md` §6).

## 2. Literal grammar

### 2.1 IPv4: strict decimal, 1 to 4 parts

Accepted forms, as in the `Inet4Address` Javadoc:

| Form | Meaning |
|---|---|
| `a.b.c.d` | each part 0..255 is one byte |
| `a.b.c` | a, b are bytes; c (0..65535) fills the last 2 bytes |
| `a.b` | a is a byte; b (0..16777215) fills the last 3 bytes |
| `a` | a (0..4294967295) is the whole 32-bit address |

Further rules observed:

- Parts are **decimal only**. Leading zeros are allowed and ignored: they do
  **not** mean octal. `017.0.0.1` is `17.0.0.1`, `0177.0.0.1` is `177.0.0.1`,
  `08.0.0.1` is `8.0.0.1`, `007.008.009.010` is `7.8.9.10`, `1.2.3.019` is
  `1.2.3.19`.
- **Total length at most 15 characters**, the length of `255.255.255.255`. A
  longer string is not an IPv4 literal even if its value would fit:
  `000000001.2.3.4` (15 characters) parses, `0000000001.2.3.4` (16) does not;
  `000000000000001` (15) parses as `0.0.0.1`, `0000000000000001` (16) does not.
  A rejected over-long string is then checked by §2.4: those examples are
  ambiguous, so the message is just the input.
- Empty parts, a leading or trailing `.`, more than 4 parts, signs,
  whitespace and letters all disqualify the string. It then goes to §2.4 and
  finally to the resolver: `1.2.3.4.`, `127.0.0.1.`, `1..2`, `.1.2.3`,
  `1.2.3.4.5`, `1.2.3.-1`, `" 127.0.0.1"`, `"127.0.0.1 "` and `1.2.3.4a` all
  reach the resolver.
- A part out of range (`1.2.3.256`, `256.1.1.1`, `1.2.65536`, `1.16777216`,
  `4294967296`) disqualifies the string. It is **not** reported as a bad
  literal; it reaches the resolver (§3).
- `1.2.3.4%1`, an IPv4 string with a scope, is not a literal and reaches the
  resolver.

Worked examples (`probes/resolve.out.txt`, `probes/prefer.out.txt`,
`probes/zeros.out.txt`, `probes/misc.out.txt`):

| Input | Result |
|---|---|
| `127.1` | `/127.0.0.1` |
| `1.2.3` | `/1.2.0.3` |
| `1.2` | `/1.0.0.2` |
| `1` | `/0.0.0.1` |
| `127.0.257` | `/127.0.1.1` |
| `2130706433` | `/127.0.0.1` |
| `02130706689` | `/127.0.1.1` |
| `4294967295` | `/255.255.255.255` |
| `1.16777215` | `/1.255.255.255` |
| `1.2.65535` | `/1.2.255.255` |
| `01.02.03.04` | `/1.2.3.4` |
| `00.0.0.0` | `/0.0.0.0` |

### 2.2 IPv6

Accepted: the full form `x:x:x:x:x:x:x:x`, the `::`-compressed form (at most
one `::`, which may stand for leading, inner or trailing zero groups), and the
mixed form with a dotted-quad IPv4 tail in the last 32 bits. Hex is
case-insensitive. The IPv4 tail must be exactly 4 parts: `::ffff:1.2.3`
fails. Observed details:

| Input | Result |
|---|---|
| `::1`, `[::1]` | `/0:0:0:0:0:0:0:1` |
| `1:2:3:4:5:6:7::` | `/1:2:3:4:5:6:7:0` (`::` standing for one group is accepted) |
| `::2:3:4:5:6:7:8` | `/0:2:3:4:5:6:7:8` |
| `1:2:3:4:5:6:1.2.3.4` | `/1:2:3:4:5:6:102:304` |
| `0001:2:3:4:5:6:7:8`, `00001:2:3:4:5:6:7:8` | `/1:2:3:4:5:6:7:8`: extra leading zeros in a group are accepted |
| `::017.0.0.1` | `/0:0:0:0:0:0:1100:1`: the IPv4 tail is decimal, leading zero ignored |
| `::ffff:017.0.0.1` | `Inet4Address /17.0.0.1` |
| `12345::` | invalid (the group value exceeds 16 bits) |
| `1:2:3:4:5:6:7:8::`, `0:0:0:0:0:0:0:1:2`, `1::2::3`, `:::`, `::g` | invalid |
| `::ffff:1.2.3`, `::ffff:1.2.3.256` | invalid |

For how a literal is classified as `Inet4Address` or `Inet6Address`, see
`inetaddress.md` §1.1: `::ffff:a.b.c.d` (and `::ffff:XXXX:XXXX`) gives
Inet4Address, everything else gives Inet6Address with a 16-byte
`getAddress()`.

Brackets: `[` … `]` around an IPv6 literal, with or without `%scope` inside,
is accepted by `getByName` / `getAllByName`. Brackets around an IPv4 literal
are **rejected**: `[127.0.0.1]` gives
`UnknownHostException: [127.0.0.1]: invalid IPv6 address literal`. A port
inside or after the brackets is not accepted: `[::1]:80` is invalid.

### 2.3 Scope suffix `%scope`

| Input | Result |
|---|---|
| `fe80::1%1`, `[fe80::1%1]` | `/fe80:0:0:0:0:0:0:1%1`, `getScopeId()` = 1 |
| `fe80::1%99`, `fe80::1%0`, `::1%2147483647` | accepted. A numeric scope is **not** checked against the machine's interfaces. `%0` is kept in the text (`/fe80:0:0:0:0:0:0:1%0`) |
| `fe80::1%01` | accepted, text `%1` |
| `::1%1`, `2001:db8::1%1`, `fec0::1%1`, `ff02::1%1` | accepted. Despite the Javadoc ("if a scope_id was specified for a global IPv6 address"), no global-address check was observed for numeric scopes |
| `::1%loopback_0` (Windows interface name) | accepted, text `%loopback_0`, `getScopeId()` = 0, `getScopedInterface()` = that interface |
| `fe80::1%loopback_0` | `UnknownHostException: no scope_id found` (the interface has no link-local scope for this address type) |
| `fe80::1%-1`, `fe80::1%+1` | `UnknownHostException: no such interface -1` / `… +1` |
| `::1%2147483648` | `UnknownHostException: no such interface 2147483648` (above `int` range, so treated as a name) |
| `fe80::1%abc`, `fe80::1%eth0` (no such interface on this machine) | `UnknownHostException: no such interface abc` / `… eth0` |
| `fe80::1%1%2` | `UnknownHostException: no such interface 1%2` |
| `fe80::1%` (empty scope) | `UnknownHostException: fe80::1%: invalid IPv6 address literal` |
| `::ffff:1.2.3.4%1` | `UnknownHostException: ::ffff:1.2.3.4%1: invalid IPv4-mapped address` |

So a scope that is a decimal integer in `0..2147483647` is taken as a numeric
scope id without checking. Anything else must be the exact `getName()` of an
interface on the machine (`networkinterface.md`).

### 2.4 Ambiguous IPv4 literals

A string that is **not** a strict literal (§2.1) but **would** be a valid IPv4
address under the classic POSIX `inet_addr` rules is rejected with
`UnknownHostException` whose message is just the input. Under those rules a
part with a leading `0` is octal, a part with `0x` / `0X` is hex, and the
1- to 4-part forms are allowed. This happens by default. The JDK
deliberately refuses to let the OS interpret such a string differently from
itself. With `-Djdk.net.allowAmbiguousIPAddressLiterals=true` the check is
off and these strings go to the resolver instead (`probes/ambig-allow.out.txt`).

| Input | Default | Why |
|---|---|---|
| `0x7f.1`, `0x7f.0.0.1`, `0X7F.0.0.1`, `0x7f000001` | `UnknownHostException: <input>` | valid hex under POSIX |
| `1.2.3.0x4` | `UnknownHostException: 1.2.3.0x4` | |
| `1.2.3.0256`, `1.2.3.0377`, `0377.0.0.1` | `UnknownHostException: <input>` | not strict (part > 255); valid octal (0256 = 174) |
| `017700000001` | `UnknownHostException: 017700000001` | 12 digits: strict would be 17700000001 > 2^32; valid octal |
| `0000000001.2.3.4`, `1.2.3.0000000001`, `0000000000000001` | `UnknownHostException: <input>` | over 15 characters; valid octal |
| `0x100.0.0.1`, `1.2.3.0400`, `0400.0.0.1` | resolver: `No such host is known (<input>)` on Windows | invalid under POSIX too (0x100 = 256, 0400 = 256) |
| `0x`, `0xg.1`, `1.2.3.0256x` | resolver | not numeric |
| `017.0.0.1`, `1.2.3.019` | parsed as strict decimal (§2.1) | strict parse wins |

The property name was observed to have this effect. It is not mentioned in the
Java SE Javadoc.

## 3. Exceptions and messages

All failures are `java.net.UnknownHostException`. Exact `getMessage()` text:

| Input class | Message | OS-dependent? |
|---|---|---|
| bracketed or colon-containing string that is not a valid IPv6 literal (`[::1`, `::1]`, `[]`, `[`, `[127.0.0.1]`, `:::`, `1::2::3`, `::g`, `12345::`, `[::1]:80`, `fe80::1%`) | `<input>: invalid IPv6 address literal` | no |
| IPv4-mapped literal with a scope | `<input>: invalid IPv4-mapped address` | no |
| bad `%scope` name or negative number | `no such interface <scope>` | no |
| interface without a scope for the address type | `no scope_id found` | depends on the interfaces present |
| ambiguous IPv4 literal (§2.4) | `<input>` | no |
| everything that reaches the resolver and fails, including malformed dotted IPv4 (`1.2.3.256`, `256.1.1.1`, `1.2.3.4.5`, `1.2.3.-1`, padded strings), `]` alone, `1.2.3.4%1` and real unknown names | Windows: `No such host is known (<input>)` for most. `no-such-host.invalid` gave just `no-such-host.invalid` | **yes**. On Linux the text comes from the C library resolver (typically `<input>: Name or service not known` or `<input>: Temporary failure in name resolution`) **[Linux, not observed]** |

`Inet4Address.ofLiteral`, `Inet6Address.ofLiteral` and `InetAddress.ofLiteral`
are different: for any bad input they throw
`IllegalArgumentException: Invalid IP address literal: <input>`, and they
never consult the resolver (`InetAddress.ofLiteral("localhost")` throws).

`InetAddress.getByAddress` errors: `inetaddress.md` §1.2.

## 4. Special names

| Call | Result (Windows, default properties) | OS-dependent? |
|---|---|---|
| `getAllByName("")`, `getAllByName(null)` | `[localhost/127.0.0.1]`: one element, the loopback address | no (but see §5 for `preferIPv6Addresses`) |
| `getByName("")`, `getByName(null)`, `getLoopbackAddress()` | `localhost/127.0.0.1` | no |
| `getAllByName("localhost")` | `[localhost/127.0.0.1, localhost/0:0:0:0:0:0:0:1]` | **yes**: the OS resolver answers. The order follows §5 |
| `getAllByName("LOCALHOST")` | `[LOCALHOST/127.0.0.1, LOCALHOST/0:0:0:0:0:0:0:1]`: the name is kept as spelled | yes |
| `getAllByName("localhost.")` | `[localhost./127.0.0.1, localhost./0:0:0:0:0:0:0:1]` | yes |

`getAllByName("")` returns the single loopback address of the preferred
family. It is **not** the same as `getAllByName("localhost")`, which can
return several addresses.

What is OS-dependent for real host names: whether the name resolves at all,
which addresses come back (hosts file, DNS, mDNS and so on), whether both
families come back, the native order before the JDK's reordering (§5), any
caching, the host name a reverse lookup (`getHostName()`) finds, and the
failure message text. Successful results carry the queried name as the host
name: `example/1.2.3.4`.

## 5. `java.net.preferIPv6Addresses` and `java.net.preferIPv4Stack`

### 5.1 Parsing

The documented default is `false`. Both properties are read once, at startup
(Networking Properties page). Observed parsing of `preferIPv6Addresses`
(`probes/prefer-modes.out.txt`, `probes/spi-order.out.txt`):

| Property value | Mode | Lookup policy flags passed to a resolver (public `InetAddressResolver.LookupPolicy` constants) |
|---|---|---|
| unset | IPv4 first | `IPV4 \| IPV6 \| IPV4_FIRST` = 7 |
| `false`, `yes`, `""`, `" true"`, `"true "`, anything else | IPv4 first | 7 |
| `true`, `TRUE`, `TrUe` | IPv6 first | `IPV4 \| IPV6 \| IPV6_FIRST` = 11 |
| `system`, `SYSTEM`, `System` | system order | `IPV4 \| IPV6` = 3 |

So `true` and `system` are compared case-insensitively and **without
trimming**. Every other value, the empty string included, is the default.

`java.net.preferIPv4Stack=true` limits lookups to IPv4 (flags `IPV4` = 1).
`getAllByName("localhost")` then returns only `[localhost/127.0.0.1]`, even
together with `preferIPv6Addresses=true`.

### 5.2 Effect on the observed calls (Windows)

| Call | default / `false` | `true` | `system` |
|---|---|---|---|
| `Arrays.toString(getAllByName("localhost"))` | `[localhost/127.0.0.1, localhost/0:0:0:0:0:0:0:1]` | `[localhost/0:0:0:0:0:0:0:1, localhost/127.0.0.1]` | `[localhost/0:0:0:0:0:0:0:1, localhost/127.0.0.1]` (Windows' own order) |
| `getByName("localhost")` | `localhost/127.0.0.1` | `localhost/0:0:0:0:0:0:0:1` | `localhost/0:0:0:0:0:0:0:1` |
| `getAllByName("")`, `getLoopbackAddress()` | `localhost/127.0.0.1` | `localhost/0:0:0:0:0:0:0:1` | `localhost/0:0:0:0:0:0:0:1` |
| `new InetSocketAddress("localhost", 1).toString()` | `localhost/127.0.0.1:1` | `localhost/[0:0:0:0:0:0:0:1]:1` | `localhost/[0:0:0:0:0:0:0:1]:1` |

The loopback address (and so `getAllByName("")`) is `::1` when the mode is
`true`, and also with `system` on this machine. Whether `system` picks `::1`
on every OS was not established.

### 5.3 Who orders the list

The ordering is the resolver's job. A custom `InetAddressResolverProvider`
that returns `[1.1.1.1, ::2, 2.2.2.2, ::3]` gets exactly that order back from
`getAllByName` in every mode (`probes/spi-order.out.txt`). `InetAddress` does
not reorder a resolver's answer. The built-in resolver applies the policy: on
Windows it put IPv4 first for 7 and IPv6 first for 11 (seen with `localhost`),
and kept the OS order for 3. For lists with several addresses of each family,
the relative order inside each family was not observable here. It is
expected, but not verified, to be preserved.

## 6. `InetSocketAddress`

`getHostString()` returns the host name if the address has one, without a
reverse lookup. Otherwise it returns the literal text of the address
(`getHostAddress()` form: full IPv6, `%scope` included, no brackets).
`toString()` is `<hostname or "">/<address>:<port>`, with the IPv6 address in
`[ ]`. For an unresolved address it is `<host>/<unresolved>:<port>`.

| Construction | `getHostString()` | `toString()` | `isUnresolved()` |
|---|---|---|---|
| `new InetSocketAddress("127.0.0.1", 9200)` | `127.0.0.1` | `/127.0.0.1:9200` | false |
| `new InetSocketAddress("::1", 9200)` | `0:0:0:0:0:0:0:1` | `/[0:0:0:0:0:0:0:1]:9200` | false |
| `new InetSocketAddress("[::1]", 9200)` | `0:0:0:0:0:0:0:1` | `/[0:0:0:0:0:0:0:1]:9200` | false |
| `new InetSocketAddress("fe80::1%1", 9200)` | `fe80:0:0:0:0:0:0:1%1` | `/[fe80:0:0:0:0:0:0:1%1]:9200` | false |
| `new InetSocketAddress("localhost", 9200)` | `localhost` | `localhost/127.0.0.1:9200` | false |
| `new InetSocketAddress(getByName("127.0.0.1"), 9200)` | `127.0.0.1` | `/127.0.0.1:9200` | false |
| `new InetSocketAddress(getByName("::1"), 9200)` | `0:0:0:0:0:0:0:1` | `/[0:0:0:0:0:0:0:1]:9200` | false |
| `new InetSocketAddress(getByName("localhost"), 9200)` | `localhost` | `localhost/127.0.0.1:9200` | false |
| `new InetSocketAddress(getByAddress("myhost", {127,0,0,1}), 9200)` | `myhost` | `myhost/127.0.0.1:9200` | false |
| `InetSocketAddress.createUnresolved("::1", 9200)` | `::1` (verbatim) | `::1/<unresolved>:9200` | true |
| `InetSocketAddress.createUnresolved("example.invalid", 9200)` | `example.invalid` | `example.invalid/<unresolved>:9200` | true |
| `new InetSocketAddress("no-such-host.invalid", 9200)` (lookup fails) | `no-such-host.invalid` | `no-such-host.invalid/<unresolved>:9200` | true |
| `new InetSocketAddress(9200)`, `new InetSocketAddress((InetAddress) null, 9200)` | `0.0.0.0` | `0.0.0.0/0.0.0.0:9200` | false |

Note on the last row: the wildcard address carries the host name `0.0.0.0`,
so `toString()` shows it before the slash.

In short: built from a **literal**, `getHostString()` is the JDK's normalized
literal (full IPv6 form, not the caller's spelling). Built from a **resolved
name**, it is the name as given. Built by `createUnresolved`, it is the string
verbatim.
