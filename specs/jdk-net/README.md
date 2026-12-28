# JDK `java.net` address and interface behaviour: behavioural spec

Scope: the observable behaviour of `java.net.InetAddress`, `Inet4Address`,
`Inet6Address`, `InetSocketAddress` and `NetworkInterface` that
Elasticsearch-compatible code depends on: hash codes, equality, the address
predicates, the textual forms, literal parsing and resolution, the
`java.net.preferIPv6Addresses` switch, and how network interfaces are named
and listed on Windows and Linux. Also `java.net.IDN.toUnicode` /
`toASCII` with flag 0 (`idn.md`), which Apache httpclient's public suffix
matching depends on. One unrelated message (`String.substring` bounds) is
recorded in `misc.md` because it surfaced in the same work. `urlcodec.md`
covers `java.net.URLDecoder.decode` and `URLEncoder.encode` with UTF-8, used
by the mapper-annotated-text plugin and the `urldecode` ingest processor; its
own "Method and provenance" section lists the sources it used.

## Pinned JDK

All observations are of the JDK bundled with the Elasticsearch 9.6.0
distribution, `sources/es-dist/elasticsearch-9.6.0/jdk`. Its `release` file:

```
IMPLEMENTOR="Oracle Corporation"
JAVA_RUNTIME_VERSION="27.0.1.1+4-22"
JAVA_VERSION="27.0.1.1"
JAVA_VERSION_DATE="2026-11-17"
OS_ARCH="x86_64"
OS_NAME="Windows"
SOURCE=".:git:03d8fb0da157"
```

`java -version`:

```
openjdk version "27.0.1.1" 2026-11-17
OpenJDK Runtime Environment (build 27.0.1.1+4-22)
OpenJDK 64-Bit Server VM (build 27.0.1.1+4-22, mixed mode, sharing)
```

The distribution has no `lib/src.zip`.

## Method and provenance

Method: **black-box observation plus public documentation**, written by a
research agent. Nothing here describes the internal structure of the JDK.

Sources consulted:

1. The observed behaviour of the pinned JDK on Windows 10 (x86_64), probed with
   its `jshell` and `java`. Every exact value in these documents comes from a
   probe in `probes/` unless it is marked otherwise.
2. The public Java SE 25 API Javadoc on docs.oracle.com: `InetAddress`,
   `Inet4Address`, `Inet6Address`, and the "Networking Properties" page
   (`java/net/doc-files/net-properties.html`), and `IDN`.
3. For `idn.md`: RFC 3490 (IDNA), RFC 3491 (Nameprep), RFC 3492 (Punycode) and
   RFC 3454 (stringprep).
4. For the **Linux** `NetworkInterface` behaviour only, which could not be
   observed here because no Linux environment was available: the public
   OpenJDK source file `src/java.base/unix/native/libnet/NetworkInterface.c`
   on the `openjdk/jdk` master branch (not the exact 27.0.1.1 tag), read only
   to learn the observable ordering and naming. Those statements are marked
   **[Linux, not observed]** and need confirming on a Linux machine.

The JDK's Java source code was not read.

Where Javadoc and observation disagree, both are recorded and the observed
behaviour wins.

## Documents

| File | Contents |
|---|---|
| `inetaddress.md` | `hashCode()` (exact formula, 30+ worked values), `equals()`, `getAddress()` and the IPv4/IPv6 class split, the predicates `isAnyLocalAddress` … `isMulticastAddress` and the `isMC*` scopes, `toString()` / `getHostAddress()` text, `HashSet<InetAddress>` iteration order |
| `resolution.md` | `getByName` / `getAllByName` on IPv4 and IPv6 literals (brackets, `%scope`), on `localhost`, `""` and `null`; the strict IPv4 literal grammar and the "ambiguous literal" rejection; every observed exception message; `java.net.preferIPv6Addresses` and `java.net.preferIPv4Stack`; `InetSocketAddress.getHostString()` and `toString()` |
| `networkinterface.md` | `NetworkInterface` names, display names, `toString()`, `getIndex()`, `isUp()`, enumeration order and per-interface address order on Windows (observed) and Linux (not observed) |
| `idn.md` | `IDN.toUnicode` and `IDN.toASCII` with flag 0: the four label separators and the re-join with `.`, ACE prefix detection, Punycode decoding, the IDNA2003 round-trip check, what is returned on each failure (the original label), non-ASCII and over-long labels, `toASCII` exception messages, and a check of every non-ASCII label of the public suffix list bundled in httpclient 4.5.14 |
| `misc.md` | The `StringIndexOutOfBoundsException` message of `String.substring` |
| `urlcodec.md` | `URLEncoder.encode` and `URLDecoder.decode` with UTF-8: safe characters, upper-case `%XX`, unpaired surrogates as `%3F`, `+`, escape runs, ASCII-only hex digits, U+FFFD counts for malformed UTF-8 (with the `ED A0..BF` exception), every exception message, the `String` overloads |

## Conventions

- `probes/` holds the probe scripts and their raw outputs. `probes/run.sh NAME
  [jshell options]` runs `NAME.jsh` with the bundled `jshell` and writes
  `NAME.out.txt` (LF). Every `.jsh` file starts with `/open prelude.jsh`.
  Lines are `expression<TAB>result`; a thrown exception prints as
  `EX <class>: <getMessage()>`. `bytesN[..]` is the `getAddress()` array in
  hex, with N its length.
- `probes/Order.java`, `probes/Lh.java` and `probes/spi/probe/FixedProvider.java`
  are the plain-`java` probes for the `preferIPv6Addresses` modes. Build:
  `javac -d out spi/probe/FixedProvider.java`, add
  `META-INF/services/java.net.spi.InetAddressResolverProvider` containing
  `probe.FixedProvider`, jar it as `fixed.jar`, compile `Order.java` and
  `Lh.java`, and run as recorded in `spi-order.out.txt`.
- `probes/nif.jsh` lists this machine's interfaces. Its raw output is
  deliberately **not** kept, because it holds machine-specific addresses.
  `networkinterface.md` quotes a redacted excerpt.
- `probes/idn.jsh` and `probes/psl.jsh` print strings in double quotes, with
  every UTF-16 unit outside U+0020..U+007E (and `"` and `\`) written as
  `\uXXXX`. `(=input)` marks a result equal to the input. `psl.jsh` reads
  `mozilla/public-suffix-list.txt` straight from
  `sources/es-dist/elasticsearch-9.6.0/modules/ingest-common/httpclient-4.5.14.jar`
  and builds ACE forms with its own encoder, written from RFC 3492 §6.3.
- "Message" always means the exact `getMessage()` text.
- `int` arithmetic is 32-bit two's complement and wraps. `0x…` values are
  written as unsigned hex of the 32-bit pattern.
- "OS-dependent" means the result comes from the operating system's resolver
  or interface tables and differs between machines; the observed Windows
  value is given as an example only.

## Summary of the main facts

1. `Inet4Address.hashCode()` = the 4 address bytes as a big-endian `int`.
   `Inet6Address.hashCode()` = the sum of four 32-bit words, each built from 4
   address bytes taken **as signed bytes**. The scope id, scoped interface and
   host name never take part. See `inetaddress.md` §2.
2. `equals()` compares the address family and bytes only. `fe80::1%1` equals
   `fe80::1%2`, and a `HashSet` keeps only the first. `::ffff:1.2.3.4` parses to
   an `Inet4Address` and equals `1.2.3.4`. `::1.2.3.4` (IPv4-compatible) stays
   IPv6 and does not.
3. Loopback is all of `127.0.0.0/8` but only `::1` exactly. Site-local IPv6 is
   `fec0::/10`, not `fc00::/7`. `::ffff:127.0.0.1` is loopback because it is an
   `Inet4Address`.
4. `HashSet<InetAddress>` with `127.0.0.1` and `::1` iterates in insertion
   order: both hash into bucket 1 of 16.
5. `getAllByName` on a literal returns one element without a lookup.
   `getAllByName("")` and `getAllByName(null)` return one element, the
   loopback address. `localhost` is resolved by the OS. With the default
   `preferIPv6Addresses=false` the order is IPv4 first:
   `[localhost/127.0.0.1, localhost/0:0:0:0:0:0:0:1]` on Windows.
6. Malformed bracketed or colon literals fail with
   `UnknownHostException: <input>: invalid IPv6 address literal`. A malformed
   dotted IPv4 string such as `1.2.3.256` is not a literal at all: it goes to
   the OS resolver, so the message is OS-dependent (Windows:
   `No such host is known (1.2.3.256)`).
7. `java.net.preferIPv6Addresses`: default `false`. `true` and `system` are
   matched case-insensitively, with no trimming. Any other value means `false`.
8. On Windows, interface names are `ethernet_32779`, `loopback_0`,
   `wireless_32768`, `tunnel_32512` and `ppp_32768`, not the `lo` / `eth0` /
   `net0` names of older JDKs. The loopback interface reports both addresses,
   IPv6 first: `[/0:0:0:0:0:0:0:1, /127.0.0.1]`.
9. `IDN.toUnicode` never throws (except NPE on `null`). It splits at U+002E,
   U+3002, U+FF0E and U+FF61, converts each label on its own and always
   re-joins with `.`. A label decodes only if it is `xn--…` (any case) and
   passes the IDNA2003 round trip. Any other label, failed or not ACE, is
   returned as it was in the input. See `idn.md`.

## Open points

- The Linux `NetworkInterface` behaviour (`networkinterface.md` §3) and Linux
  resolver messages were not observed.
- How the built-in resolver reorders a mixed list of a real host name with
  more than one address of each family. Only `localhost` was observed: 1 + 1
  addresses. It is very likely a stable partition, but that is not verified.
  See `resolution.md` §5.3.
- The full set of Windows interface-name prefixes. Only the five listed in
  `networkinterface.md` §2.1 were seen.
