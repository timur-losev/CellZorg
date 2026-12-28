# `InetAddress`, `Inet4Address`, `Inet6Address`: values, hashing, equality, predicates, text

Pinned JDK and method: see `README.md`. Probes: `probes/hash.jsh`,
`probes/equals.jsh`, `probes/mcscope.jsh`, `probes/resolve.jsh`,
`probes/misc.jsh`.

## 1. The value model

An `InetAddress` value is observed through these parts:

| Part | Where it is observed | Inet4Address | Inet6Address |
|---|---|---|---|
| family | the runtime class | IPv4 | IPv6 |
| address bytes | `getAddress()`, a fresh array every call | 4 bytes | 16 bytes |
| host name | `toString()` before the `/`, `getHostName()` | optional | optional |
| scope | `%…` suffix of `getHostAddress()`, `getScopeId()`, `getScopedInterface()` | none | none, a numeric scope id, or an interface |

Only the family and the address bytes take part in `hashCode()` and
`equals()`. The host name and the scope never do (§2, §3).

### 1.1 IPv4-mapped input becomes IPv4

A 16-byte input of the form `::ffff:a.b.c.d`, given as text or as bytes, is
turned into an **`Inet4Address`** holding `a.b.c.d`. `getAddress()` then
returns 4 bytes. This is what the Javadoc says ("Java will never return an
IPv4-mapped address"), and it holds for:

| Input | Result |
|---|---|
| `getByName("::ffff:1.2.3.4")` | `Inet4Address /1.2.3.4`, `bytes4[01 02 03 04]` |
| `getByName("::FFFF:1.2.3.4")`, `getByName("0:0:0:0:0:ffff:1.2.3.4")`, `getByName("[::ffff:1.2.3.4]")` | the same |
| `getByName("::ffff:0:1")` (hex form of the mapped prefix) | `Inet4Address /0.0.0.1` |
| `getByName("::ffff:7f00:1")` | `Inet4Address /127.0.0.1` |
| `InetAddress.getByAddress(new byte[]{0,0,0,0,0,0,0,0,0,0,(byte)0xff,(byte)0xff,1,2,3,4})` | `Inet4Address /1.2.3.4` |
| `InetAddress.ofLiteral("::ffff:1.2.3.4")` | `Inet4Address /1.2.3.4` |

There is one exception. `Inet6Address.getByAddress(host, bytes16, scopeId)`
with mapped bytes keeps an **`Inet6Address`**: `toString` is
`/0:0:0:0:0:ffff:102:304`. That value does not equal `1.2.3.4`, and its hash is
`16908803`, computed with the IPv6 formula of §2.2.

The IPv4-*compatible* form `::a.b.c.d` (96 zero bits followed by the IPv4
address) stays an **`Inet6Address`**. `getByName("::1.2.3.4")` is
`/0:0:0:0:0:0:102:304`, has `bytes16[…01 02 03 04]`, and
`isIPv4CompatibleAddress()` is `true`.

A scope on a mapped literal is rejected:
`getByName("::ffff:1.2.3.4%1")` throws
`UnknownHostException: ::ffff:1.2.3.4%1: invalid IPv4-mapped address`.

### 1.2 Lengths

| Construction | Length rule |
|---|---|
| `InetAddress.getByAddress(byte[])` and `getByAddress(String, byte[])` | 4 bytes gives IPv4. 16 bytes gives IPv6, or IPv4 if mapped (§1.1). Any other length, or `null`, throws `UnknownHostException: addr is of illegal length` |
| `Inet6Address.getByAddress(String, byte[], int)` | exactly 16 bytes, else `UnknownHostException: addr is of illegal length`. A negative scope id is accepted and means "no scope": `getScopeId()` returns 0 and there is no `%` suffix |

## 2. `hashCode()`

The Javadoc says only "Returns a hashcode for this IP address". The exact
function below was inferred from observations and then checked against
100,000 random 4-byte and 16-byte addresses (seed 20261228) with no mismatch:
`probes/hash.out.txt`, last line.

### 2.1 IPv4

`h` = the 4 bytes `b0 b1 b2 b3` read as one big-endian 32-bit `int`, each
byte unsigned:

```
h = (b0 << 24) | (b1 << 16) | (b2 << 8) | b3        (as a signed 32-bit int)
```

So `h` is negative exactly when `b0 >= 128`. The host name never takes part:
`InetAddress.getByAddress("host", {127,0,0,1}).hashCode()` = 2130706433.

### 2.2 IPv6: four words from signed bytes, summed

Split the 16 bytes into four groups of 4: bytes 0–3, 4–7, 8–11 and 12–15. For
each group compute a word `w`, starting from 0. For each of the 4 bytes in
order, take the byte as a **signed** value in -128..127 and set
`w = w * 256 + byte`, with 32-bit wrapping. Then:

```
h = w0 + w1 + w2 + w3        (32-bit wrapping)
```

Equivalent closed form, which is easier to compute by hand. Let `U` be the
group read as an unsigned big-endian word. Every byte at position 1, 2 or 3
of the group (0-based) that is `>= 0x80` subtracts a correction:

| byte position in group | correction subtracted when that byte >= 0x80 |
|---|---|
| 0 | none (its `2^32` vanishes in 32-bit arithmetic) |
| 1 | `0x01000000` |
| 2 | `0x00010000` |
| 3 | `0x00000100` |

`w = U - corrections (mod 2^32)`. When no byte at positions 1–3 is `>= 0x80`,
`w = U`. That is why `::1`, `::` and `fc00::1` look like plain integers.

Contrast: the same computation with unsigned bytes gives a different result
for 50,072 of the random samples, which is essentially every random 16-byte
address. The probe did not count the 16-byte samples separately; about half
of the 100,000 were 16 bytes. So the signed reading is required.

### 2.3 Scope, interface and host name

None of them takes part (`probes/hash.out.txt`, `probes/misc.out.txt`):

| Value | hashCode |
|---|---|
| `fe80::1` | -41943039 |
| `fe80::1%1`, `fe80::1%2`, `fe80::1%99` | -41943039 |
| `Inet6Address.getByAddress(null, fe80::1 bytes, 5)` (`/fe80:0:0:0:0:0:0:1%5`) | -41943039 |
| `Inet6Address.getByAddress("x", fe80::1 bytes, 5)` | -41943039 |
| `::1%loopback_0` (scoped to a named interface) | 1 |

### 2.4 Worked examples

The "Work" column is a hand derivation with §2.1 or §2.2. The "hashCode"
column is the observed value, which matches the derivation in every row.

| Literal given to `getByName` | Class | `getAddress()` | Work | hashCode | hex |
|---|---|---|---|---|---|
| `127.0.0.1` | Inet4 | `7f 00 00 01` | 0x7f000001 | **2130706433** | 7f000001 |
| `::1` | Inet6 | 15×`00`, `01` | w3 = 1 | **1** | 00000001 |
| `0.0.0.0` | Inet4 | `00 00 00 00` | 0 | **0** | 00000000 |
| `::` | Inet6 | 16×`00` | 0 | **0** | 00000000 |
| `10.0.0.1` | Inet4 | `0a 00 00 01` | 0x0a000001 | **167772161** | 0a000001 |
| `192.168.1.10` | Inet4 | `c0 a8 01 0a` | 0xc0a8010a = 3232235786 − 2^32 | **-1062731510** | c0a8010a |
| `172.16.0.5` | Inet4 | `ac 10 00 05` | 0xac100005 = 2886729733 − 2^32 | **-1408237563** | ac100005 |
| `169.254.3.4` | Inet4 | `a9 fe 03 04` | 0xa9fe0304 = 2851996420 − 2^32 | **-1442970876** | a9fe0304 |
| `255.255.255.255` | Inet4 | `ff ff ff ff` | 0xffffffff | **-1** | ffffffff |
| `fe80::1` | Inet6 | `fe 80 00…00 01` | w0 = 0xfe800000 − 0x01000000 (byte1 = 0x80) = 0xfd800000; w3 = 1; sum 0xfd800001 | **-41943039** | fd800001 |
| `fe80::1%1` (any scope) | Inet6 | as above | scope ignored | **-41943039** | fd800001 |
| `2001:db8::ff00:42:8329` | Inet6 | `20 01 0d b8 / 00 00 00 00 / 00 00 ff 00 / 00 42 83 29` | w0 = 0x20010db8 − 0x100 (byte3 = 0xb8) = 0x20010cb8; w1 = 0; w2 = 0x0000ff00 − 0x10000 (byte2 = 0xff) = 0xffffff00; w3 = 0x00428329 − 0x10000 (byte2 = 0x83) = 0x00418329; sum = 0x20428ee1 | **541232865** | 20428ee1 |
| `::ffff:1.2.3.4` | **Inet4** (§1.1) | `01 02 03 04` | 0x01020304 | **16909060** | 01020304 |
| `1.2.3.4` | Inet4 | `01 02 03 04` | 0x01020304 | **16909060** | 01020304 |
| `::ffff:127.0.0.1` | **Inet4** | `7f 00 00 01` | as `127.0.0.1` | **2130706433** | 7f000001 |
| `::1.2.3.4` | Inet6 | 12×`00`, `01 02 03 04` | w3 = 0x01020304 | **16909060** | 01020304 |
| `ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff` | Inet6 | 16×`ff` | each w = 0xffffffff − 0x01010100 = 0xfefefeff; ×4 | **-67372036** | fbfbfbfc |
| `8000::` | Inet6 | `80 00…` | w0 = 0x80000000 (position 0, no correction) | **-2147483648** | 80000000 |
| `::80` | Inet6 | …`00 80` | w3 = 0x80 − 0x100 | **-128** | ffffff80 |
| `::8080` | Inet6 | …`80 80` | w3 = 0x8080 − 0x10000 − 0x100 | **-32896** | ffff7f80 |
| `::80:0` | Inet6 | …`00 80 00 00` | w3 = 0x00800000 − 0x01000000 | **-8388608** | ff800000 |
| `::ff` | Inet6 | …`00 ff` | w3 = 0xff − 0x100 | **-1** | ffffffff |
| `::7f:ff` | Inet6 | …`00 7f 00 ff` | w3 = 0x007f00ff − 0x100 | **8323071** | 007effff |
| `fc00::1` | Inet6 | `fc 00…01` | w0 = 0xfc000000; w3 = 1 | **-67108863** | fc000001 |
| `fec0::1` | Inet6 | `fe c0…01` | w0 = 0xfec00000 − 0x01000000 = 0xfdc00000; +1 | **-37748735** | fdc00001 |
| `ff02::1` | Inet6 | `ff 02…01` | w0 = 0xff020000; +1 | **-16646143** | ff020001 |
| `224.0.0.1` | Inet4 | `e0 00 00 01` | 0xe0000001 | **-536870911** | e0000001 |
| `127.0.0.2` | Inet4 | `7f 00 00 02` | 0x7f000002 | **2130706434** | 7f000002 |
| `128.0.0.0` | Inet4 | `80 00 00 00` | 0x80000000 | **-2147483648** | 80000000 |
| `1.1.1.1` | Inet4 | `01 01 01 01` | 0x01010101 | **16843009** | 01010101 |
| `2001:db8::1` | Inet6 | `20 01 0d b8 … 01` | 0x20010cb8 + 1 | **536939705** | 20010cb9 |
| `Inet6Address.getByAddress(null, ::ffff:1.2.3.4 bytes, -1)` | Inet6 (§1.1) | `…ff ff 01 02 03 04` | w2 = 0x0000ffff − 0x10000 − 0x100 = −257; w3 = 0x01020304; sum | **16908803** | 01020203 |

Collisions to keep in mind: IPv4 `1.2.3.4` and IPv6 `::1.2.3.4` both hash to
16909060, and `0.0.0.0` and `::` both hash to 0. They are not equal (§3), so
they stay distinct in hash sets.

## 3. `equals()`

Javadoc: two `InetAddress` values are equal when "the length of the byte
arrays returned by `getAddress` is the same for both, and each of the array
components is the same". Observed, and symmetric in every case
(`probes/equals.out.txt`):

| a | b | equal? |
|---|---|---|
| `127.0.0.1` | `::ffff:127.0.0.1` | **true**: b is an Inet4Address (§1.1) |
| `1.2.3.4` | `::ffff:1.2.3.4` | **true** |
| `1.2.3.4` | `::1.2.3.4` | false: 4 bytes against 16 |
| `1.2.3.4` | `Inet6Address.getByAddress(null, ::ffff:1.2.3.4 bytes, -1)` | false |
| `fe80::1` | `fe80::1%1` | **true**: the scope is ignored |
| `fe80::1%1` | `fe80::1%2` | **true** |
| `getByAddress(null, fe80::1, 3)` | `getByAddress(null, fe80::1, 4)` | **true** |
| `::1%loopback_0` | `::1` | **true** |
| `::1` | `0:0:0:0:0:0:0:1`, `[::1]` | true |
| `2001:db8::1` | `2001:DB8:0::1` | true |
| `getByAddress("a", 127.0.0.1)` | `getByAddress("b", 127.0.0.1)` | **true**: the host name is ignored |
| `127.0.0.1` | `::1` | false |
| `0.0.0.0` | `::` | false |

Consequences for hash sets: adding `fe80::1%1` and then `fe80::1%2` to a
`HashSet` leaves one element, the first one added (`%1`). Adding
`::ffff:127.0.0.1` and then `127.0.0.1` leaves one element, `/127.0.0.1`.

## 4. `getAddress()`

| Value | Length | Content |
|---|---|---|
| any `Inet4Address`, including one parsed from `::ffff:a.b.c.d` | 4 | network byte order (big-endian) |
| any `Inet6Address`, including IPv4-compatible `::a.b.c.d` | 16 | network byte order |

The scope is not part of the array. Each call returns a new array, so changing
it does not change the address. See `resolution.md` §2 for how each literal
form is classified.

## 5. Predicates

Columns: AL `isAnyLocalAddress`, LB `isLoopbackAddress`, LL
`isLinkLocalAddress`, SL `isSiteLocalAddress`, MC `isMulticastAddress`. The
predicates look at the address bytes only. A scope never changes the result:
`::1%1` is loopback, `fe80::1%1` is link-local, `fec0::%1` is site-local. An
IPv4-mapped literal is an `Inet4Address`, so the **IPv4** rules apply to it.

### 5.1 IPv4 (`Inet4Address`)

| Predicate | Accepts exactly | Boundary evidence |
|---|---|---|
| AL | `0.0.0.0` only | `0.0.0.1`, `0.255.255.255`: false |
| LB | `127.0.0.0/8` (first byte 127) | `127.0.0.2`, `127.255.255.255`: true; `126.255.255.255`, `128.0.0.1`: false |
| LL | `169.254.0.0/16` | `169.254.0.0`, `169.254.255.255`: true; `169.253.255.255`, `169.255.0.0`: false |
| SL | `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16` | `10.255.255.255`, `172.31.255.255`, `192.168.255.255`: true; `9.255.255.255`, `11.0.0.0`, `172.15.255.255`, `172.32.0.0`, `192.167.255.255`, `192.169.0.0`, `100.64.0.1`: false |
| MC | `224.0.0.0/4` (top 4 bits `1110`) | `224.0.0.0`, `239.255.255.255`: true; `223.255.255.255`, `240.0.0.0`, `255.255.255.255`: false |

The multicast scope predicates for IPv4 are false for every non-multicast
address. For multicast addresses:

| Predicate | IPv4 multicast range |
|---|---|
| `isMCNodeLocal` | never (always false for IPv4) |
| `isMCLinkLocal` | `224.0.0.0/24` |
| `isMCSiteLocal` | `239.255.0.0/16` |
| `isMCOrgLocal` | `239.192.0.0` … `239.195.255.255` (`239.192.0.0/14`) |
| `isMCGlobal` | `224.0.1.0` … `238.255.255.255` |
| none of the five | `239.0.0.0` … `239.191.255.255`, `239.196.0.0` … `239.254.255.255` |

Evidence: `224.0.0.255` link; `224.0.1.0` global; `238.255.255.255` global;
`239.0.0.0` none; `239.191.255.255` none; `239.192.0.0` org;
`239.195.255.255` org; `239.196.0.0` none; `239.254.255.255` none;
`239.255.0.0` site.

### 5.2 IPv6 (`Inet6Address`)

| Predicate | Accepts exactly | Boundary evidence |
|---|---|---|
| AL | `::` only | |
| LB | `::1` only | `::2`: false. `::127.0.0.1` (IPv4-compatible, Inet6): **false**. `::0.0.0.1` is `::1`: true |
| LL | `fe80::/10` (first byte `fe`, top 2 bits of second byte `10`) | `fe80::`, `febf:ffff::`, `fe80::ffff:1`: true; `fe7f::1`, `fec0::`: false |
| SL | `fec0::/10` (first byte `fe`, top 2 bits of second byte `11`) | `fec0::`, `fec0::1`, `feff::1`, `feff:ffff::`: true. **`fc00::1`, `fd00::1` (ULA, `fc00::/7`): false** |
| MC | `ff00::/8` | all `ff..` addresses true |

IPv6 multicast scope predicates use the low 4 bits of the second byte (the
scope nibble). The flag nibble (high 4 bits of the second byte) is ignored:
`ff12::1`, `ff32::1` and even `fff2::1` count as link-local.

| scope nibble | predicate true | examples |
|---|---|---|
| 1 | `isMCNodeLocal` | `ff01::1`, `ff11::1`, `ff31::1` |
| 2 | `isMCLinkLocal` | `ff02::1`, `ff12::1`, `ff32::1`, `fff2::1` |
| 5 | `isMCSiteLocal` | `ff05::1`, `ff15::1` |
| 8 | `isMCOrgLocal` | `ff08::1`, `ff18::1` |
| e | `isMCGlobal` | `ff0e::1`, `ff1e::1` |
| any other (0, 3, 4, 6, 7, 9, d, f, …) | none | `ff00::`, `ff03::1`, `ff04::1`, `ff06::1`, `ff07::1`, `ff09::1`, `ff0d::1`, `ff0f::1`, `ff10::` |

### 5.3 Questions from the task, answered

| Question | Answer |
|---|---|
| Is `127.0.0.2` loopback? | yes (all of `127/8`) |
| Is `fec0::/10` site-local? | yes |
| Is `fc00::/7` site-local? | **no** |
| Is `::ffff:127.0.0.1` loopback? | yes: it is the Inet4Address `127.0.0.1` |
| Is `::127.0.0.1` loopback? | no: it stays IPv6 and is not `::1` |
| Is `::ffff:10.0.0.1` site-local? | yes (IPv4 rule) |
| Is `::ffff:169.254.1.1` link-local? | yes (IPv4 rule) |
| Is `::ffff:224.0.0.1` multicast? | yes, and `isMCLinkLocal` |
| Is `::ffff:0.0.0.0` any-local? | yes: it is the Inet4Address `0.0.0.0` |

## 6. Text: `toString()` and `getHostAddress()`

### 6.1 Rules

- `getHostAddress()`:
  - IPv4: dotted decimal without leading zeros, `a.b.c.d`.
  - IPv6: always the **full form**. That means 8 groups of lowercase hex,
    leading zeros dropped, a group of zero written `0`, and **no `::`
    compression**. A mixed IPv4 tail is never printed. If the value has a scope,
    `%` and the scope follow: the decimal scope id, or the interface name when
    the value was built from one.
- `toString()` = host name (or `""` when the value has none) + `/` +
  `getHostAddress()`. No reverse lookup is done to produce it.
- A value built from a literal has no host name, so `toString()` starts with
  `/`. A value returned by name resolution carries the name exactly as the
  caller spelled it (`LOCALHOST/127.0.0.1`, `localhost./127.0.0.1`).
- `getByAddress(host, …)` with a non-empty `host` shows that host. With
  `host = ""` or `null` it shows no host.
- Calling `getHostName()` on a literal-built value does a reverse lookup and
  stores the result (or the literal text if the lookup fails), so **later**
  `toString()` calls include it. Observed on Windows: after
  `getByName("127.0.0.1").getHostName()` returned `127.0.0.1`, `toString()` was
  `127.0.0.1/127.0.0.1`. The name found is OS-dependent.

### 6.2 Worked examples (`probes/resolve.out.txt`, `probes/misc.out.txt`)

| Built from | `toString()` | `getHostAddress()` |
|---|---|---|
| `getByName("127.0.0.1")` | `/127.0.0.1` | `127.0.0.1` |
| `getByName("0.0.0.0")` | `/0.0.0.0` | `0.0.0.0` |
| `getByName("007.008.009.010")` | `/7.8.9.10` | `7.8.9.10` |
| `getByName("::1")` | `/0:0:0:0:0:0:0:1` | `0:0:0:0:0:0:0:1` |
| `getByName("::")` | `/0:0:0:0:0:0:0:0` | `0:0:0:0:0:0:0:0` |
| `getByName("2001:db8::ff00:42:8329")` | `/2001:db8:0:0:0:ff00:42:8329` | `2001:db8:0:0:0:ff00:42:8329` |
| `getByName("2001:0DB8:0000:0000:0000:0000:0000:0001")` | `/2001:db8:0:0:0:0:0:1` | `2001:db8:0:0:0:0:0:1` |
| `getByName("1080::8:800:200C:417A")` | `/1080:0:0:0:8:800:200c:417a` | `1080:0:0:0:8:800:200c:417a` |
| `getByName("fe80::1%1")` and `getByName("[fe80::1%1]")` | `/fe80:0:0:0:0:0:0:1%1` | `fe80:0:0:0:0:0:0:1%1` |
| `getByName("fe80::1%01")` | `/fe80:0:0:0:0:0:0:1%1` | `fe80:0:0:0:0:0:0:1%1` |
| `getByName("::1%loopback_0")` (Windows interface name) | `/0:0:0:0:0:0:0:1%loopback_0` | `0:0:0:0:0:0:0:1%loopback_0` |
| `getByName("::ffff:1.2.3.4")` | `/1.2.3.4` | `1.2.3.4` |
| `getByName("::1.2.3.4")` | `/0:0:0:0:0:0:102:304` | `0:0:0:0:0:0:102:304` |
| `getByAddress("myhost", {127,0,0,1})` | `myhost/127.0.0.1` | `127.0.0.1` |
| `getByAddress("myhost", ::1 bytes)` | `myhost/0:0:0:0:0:0:0:1` | `0:0:0:0:0:0:0:1` |
| `Inet6Address.getByAddress("h6", fe80::1 bytes, 7)` | `h6/fe80:0:0:0:0:0:0:1%7` | `fe80:0:0:0:0:0:0:1%7` |
| `getByAddress("", {127,0,0,1})` | `/127.0.0.1` | `127.0.0.1` |
| `getAllByName("localhost")` elements (Windows) | `localhost/127.0.0.1`, `localhost/0:0:0:0:0:0:0:1` | `127.0.0.1`, `0:0:0:0:0:0:0:1` |
| `getLoopbackAddress()` (default settings) | `localhost/127.0.0.1` | `127.0.0.1` |

### 6.3 Arrays and collections

`Arrays.toString(InetAddress[])` and `List.toString()` join the elements'
`toString()` with `", "` inside `[` `]`:

| Expression | Text |
|---|---|
| `Arrays.toString(new InetAddress[]{getByName("127.0.0.1"), getByName("::1")})` | `[/127.0.0.1, /0:0:0:0:0:0:0:1]` |
| `List.of(getByName("127.0.0.1"), getByName("::1")).toString()` | `[/127.0.0.1, /0:0:0:0:0:0:0:1]` |
| `Arrays.toString(InetAddress.getAllByName("localhost"))` (Windows, defaults) | `[localhost/127.0.0.1, localhost/0:0:0:0:0:0:0:1]` |
| `Arrays.toString(new InetAddress[0])` | `[]` |

## 7. `HashSet<InetAddress>` iteration order

`java.util.HashSet` uses a table of 16 buckets until it holds more than 12
elements. An element goes into bucket `(h ^ (h >>> 16)) & 15`, where `h` is
its `hashCode()`. Iteration visits buckets in ascending order. Within a bucket
it visits elements in insertion order, as long as the bucket holds fewer than 8
elements.

| Address | h | h ^ (h >>> 16) | bucket |
|---|---|---|---|
| `127.0.0.1` | 0x7f000001 | 0x7f000001 ^ 0x00007f00 = 0x7f007f01 | **1** |
| `::1` | 0x00000001 | 0x00000001 | **1** |
| `0.0.0.0`, `::` | 0 | 0 | 0 |
| `fe80::1` (any scope) | 0xfd800001 | 0xfd800001 ^ 0x0000fd80 = 0xfd80fd81 | 1 |

`127.0.0.1` and `::1` share bucket 1, so a `HashSet` holding both iterates them
**in insertion order**, the same as a `LinkedHashSet` (`probes/equals.out.txt`):

| Inserted in order | `HashSet.toString()` |
|---|---|
| `127.0.0.1`, `::1` | `[/127.0.0.1, /0:0:0:0:0:0:0:1]` |
| `::1`, `127.0.0.1` | `[/0:0:0:0:0:0:0:1, /127.0.0.1]` |
| `127.0.0.1`, `::1`, `0.0.0.0`, `::`, `fe80::1%1`, `fe80::1%2` | `[/0.0.0.0, /0:0:0:0:0:0:0:0, /127.0.0.1, /0:0:0:0:0:0:0:1, /fe80:0:0:0:0:0:0:1%1]`. Bucket 0 holds `0.0.0.0` then `::`. Bucket 1 holds `127.0.0.1`, `::1`, `fe80::1%1`. `fe80::1%2` equals `fe80::1%1` and is dropped |
