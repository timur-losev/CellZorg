# Miscellaneous: `String.substring` bounds message

Pinned JDK and method: see `README.md`. Probe: the `String.substring` section
of `probes/resolve.jsh` and `probes/resolve.out.txt`.

## 1. `StringIndexOutOfBoundsException` from `substring`

`s.substring(begin, end)` throws `java.lang.StringIndexOutOfBoundsException`
when `begin < 0`, `end > s.length()`, or `begin > end`. The message names the
half-open range that was requested and the string length:

```
Range [<begin>, <end>) out of bounds for length <length>
```

`s.substring(begin)` behaves as `s.substring(begin, s.length())`, and its
message uses that implied `end`.

| Expression | Result |
|---|---|
| `"_".substring(1, 0)` | `StringIndexOutOfBoundsException: Range [1, 0) out of bounds for length 1` |
| `"_".substring(2)` | `StringIndexOutOfBoundsException: Range [2, 1) out of bounds for length 1` |
| `"_".substring(-1)` | `StringIndexOutOfBoundsException: Range [-1, 1) out of bounds for length 1` |
| `"abc".substring(2, 1)` | `StringIndexOutOfBoundsException: Range [2, 1) out of bounds for length 3` |
| `"abc".substring(0, 4)` | `StringIndexOutOfBoundsException: Range [0, 4) out of bounds for length 3` |
| `"abc".substring(-1, 2)` | `StringIndexOutOfBoundsException: Range [-1, 2) out of bounds for length 3` |
| `"".substring(1, 0)` | `StringIndexOutOfBoundsException: Range [1, 0) out of bounds for length 0` |
| `"_".substring(1, 1)` | `""`: no exception, an empty range at the end is valid |

Full `toString()` of the exception, as a stack trace prints it:
`java.lang.StringIndexOutOfBoundsException: Range [1, 0) out of bounds for length 1`.
