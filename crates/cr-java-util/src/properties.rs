// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-util/properties.md
// No Elastic source code consulted.
//
// `new Properties()` then `load(InputStream)`: the key/value pairs a byte
// stream holds. Each byte is one ISO 8859-1 char (no BOM, no UTF-8);
// logical lines are joined at odd runs of backslashes before a line
// terminator; comments and blank lines are dropped; each line splits into
// a key and a value at the first unescaped separator; escapes are
// processed last. Keys and values are UTF-16 code units, as Java strings
// hold them (an escape may give an unpaired surrogate).

/// The one exception the input can cause (properties.md §6.1, §8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MalformedEscape;

impl MalformedEscape {
    /// Throwable.getClass().getName()
    pub fn class_name(&self) -> &'static str {
        "java.lang.IllegalArgumentException"
    }

    /// Throwable.getMessage()
    pub fn message(&self) -> &'static str {
        "Malformed \\uxxxx encoding."
    }
}

impl std::fmt::Display for MalformedEscape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.class_name(), self.message())
    }
}

impl std::error::Error for MalformedEscape {}

/// A Java string: UTF-16 code units.
pub type JavaString = Vec<u16>;

/// The pairs of a properties file, each key once (the last occurrence's
/// value), in the order the keys first appear.
pub fn load(bytes: &[u8]) -> Result<Vec<(JavaString, JavaString)>, MalformedEscape> {
    // §2: each byte is the char of the same value
    let chars: Vec<u16> = bytes.iter().map(|&b| u16::from(b)).collect();
    let mut out: Vec<(JavaString, JavaString)> = Vec::new();
    let mut store = |key: JavaString, value: JavaString| match out.iter_mut().find(|(k, _)| *k == key) {
        Some(pair) => pair.1 = value,
        None => out.push((key, value)),
    };
    let mut r = Reader { c: &chars, pos: 0 };
    'lines: loop {
        // the start of a logical line: its leading white space, blank
        // lines, comments and empty-prefix continuations
        loop {
            r.skip_white_space();
            let Some(c) = r.peek() else { break 'lines };
            if is_terminator(c) {
                r.consume_terminator();
                continue;
            }
            // §4.3: a comment runs to the end of its natural line
            if c == u16::from(b'#') || c == u16::from(b'!') {
                while r.peek().is_some_and(|c| !is_terminator(c)) {
                    r.pos += 1;
                }
                continue;
            }
            // §4.4, §4.5: a lone backslash before a terminator (or the end
            // of the input) with nothing before it on the logical line
            if c == BACKSLASH && r.backslash_run() == 1 && r.at(r.pos + 1).is_none_or(is_terminator) {
                r.pos += 1;
                if r.peek().is_none() {
                    // the quirk: the input ends right after the backslash
                    store(Vec::new(), Vec::new());
                    break 'lines;
                }
                let two = r.consume_terminator();
                if r.peek().is_none() {
                    // ... or right after its one terminator char
                    if !two {
                        store(Vec::new(), Vec::new());
                    }
                    break 'lines;
                }
                // the next line's leading white space; a blank one ends the
                // (empty) logical line, which the loop then skips like any
                r.skip_white_space();
                if r.peek().is_none() {
                    break 'lines;
                }
                continue;
            }
            break;
        }
        // the logical line's raw text, continuations removed
        let mut line: Vec<u16> = Vec::new();
        while let Some(c) = r.peek() {
            if is_terminator(c) {
                r.consume_terminator();
                break;
            }
            if c != BACKSLASH {
                line.push(c);
                r.pos += 1;
                continue;
            }
            let n = r.backslash_run();
            let after = r.at(r.pos + n);
            r.pos += n;
            if n % 2 == 1 && after.is_none_or(is_terminator) {
                line.extend(std::iter::repeat_n(BACKSLASH, n - 1));
                if after.is_none() {
                    // a dangling backslash at the end of the input is dropped
                    break;
                }
                r.consume_terminator();
                r.skip_white_space();
                match r.peek() {
                    None => break,
                    // a blank continuation line ends the logical line
                    Some(c) if is_terminator(c) => break,
                    Some(_) => {}
                }
            } else {
                line.extend(std::iter::repeat_n(BACKSLASH, n));
            }
        }
        let (key, value) = split(&line);
        store(unescape(key)?, unescape(value)?);
    }
    Ok(out)
}

const BACKSLASH: u16 = b'\\' as u16;

fn is_terminator(c: u16) -> bool {
    c == u16::from(b'\n') || c == u16::from(b'\r')
}

/// §3: space, tab and form feed, nothing else
fn is_white_space(c: u16) -> bool {
    c == u16::from(b' ') || c == u16::from(b'\t') || c == 0x0C
}

fn is_separator(c: u16) -> bool {
    c == u16::from(b'=') || c == u16::from(b':')
}

struct Reader<'a> {
    c: &'a [u16],
    pos: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u16> {
        self.at(self.pos)
    }

    fn at(&self, i: usize) -> Option<u16> {
        self.c.get(i).copied()
    }

    fn skip_white_space(&mut self) {
        while self.peek().is_some_and(is_white_space) {
            self.pos += 1;
        }
    }

    /// The contiguous backslashes from the current position.
    fn backslash_run(&self) -> usize {
        self.c[self.pos..].iter().take_while(|&&c| c == BACKSLASH).count()
    }

    /// One line terminator (CR LF is one); whether it was two chars.
    fn consume_terminator(&mut self) -> bool {
        match self.peek() {
            Some(c) if c == u16::from(b'\r') => {
                self.pos += 1;
                if self.peek() == Some(u16::from(b'\n')) {
                    self.pos += 1;
                    return true;
                }
                false
            }
            Some(c) if c == u16::from(b'\n') => {
                self.pos += 1;
                false
            }
            _ => false,
        }
    }
}

/// §5: the raw key up to the first unescaped separator or white space,
/// then white space, at most one `=` or `:`, white space, and the rest as
/// the raw value.
fn split(line: &[u16]) -> (&[u16], &[u16]) {
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        if c == BACKSLASH {
            i += 2;
            continue;
        }
        if is_separator(c) || is_white_space(c) {
            break;
        }
        i += 1;
    }
    let key_end = i.min(line.len());
    let mut j = key_end;
    while j < line.len() && is_white_space(line[j]) {
        j += 1;
    }
    if j < line.len() && is_separator(line[j]) {
        j += 1;
        while j < line.len() && is_white_space(line[j]) {
            j += 1;
        }
    }
    (&line[..key_end], &line[j..])
}

/// §6: `\t \n \r \f`, `\u` and four hex digits, else the char after the
/// backslash; a backslash at the very end is dropped.
fn unescape(raw: &[u16]) -> Result<JavaString, MalformedEscape> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let c = raw[i];
        i += 1;
        if c != BACKSLASH {
            out.push(c);
            continue;
        }
        let Some(&e) = raw.get(i) else { break };
        i += 1;
        out.push(match e {
            0x74 => 0x09, // t
            0x6E => 0x0A, // n
            0x72 => 0x0D, // r
            0x66 => 0x0C, // f
            0x75 => {
                // u: exactly four hex digits
                let digits = raw.get(i..i + 4).ok_or(MalformedEscape)?;
                let mut v: u16 = 0;
                for &d in digits {
                    let digit = char::from_u32(u32::from(d)).and_then(|c| c.to_digit(16)).ok_or(MalformedEscape)?;
                    v = v * 16 + digit as u16;
                }
                i += 4;
                v
            }
            other => other,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn j(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn pairs(input: &[u8]) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = load(input)
            .unwrap()
            .into_iter()
            .map(|(k, v)| (String::from_utf16_lossy(&k), String::from_utf16_lossy(&v)))
            .collect();
        v.sort();
        v
    }

    fn p(list: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        v.sort();
        v
    }

    #[test]
    fn decoding_is_latin1() {
        assert_eq!(load(b"k=\xC3\xA9").unwrap(), vec![(j("k"), vec![0xC3, 0xA9])]);
        assert_eq!(load(b"\xEF\xBB\xBFk=v").unwrap(), vec![(vec![0xEF, 0xBB, 0xBF, 0x6B], j("v"))]);
        assert_eq!(pairs(b"\xEF\xBB\xBF#c\nk=v"), p(&[("k", "v"), ("\u{EF}\u{BB}\u{BF}#c", "")]));
        assert_eq!(pairs(b"\xEF\xBB\xBF k=v"), p(&[("\u{EF}\u{BB}\u{BF}", "k=v")]));
    }

    #[test]
    fn lines_and_white_space() {
        for input in [&b"a=1\nb=2"[..], b"a=1\rb=2", b"a=1\r\nb=2", b"a=1\n\rb=2", b"a=1\r\r\nb=2"] {
            assert_eq!(pairs(input), p(&[("a", "1"), ("b", "2")]));
        }
        assert_eq!(pairs(b"\x0Bk=v"), p(&[("\u{B}k", "v")]));
        assert_eq!(pairs(b"k\x0Bv"), p(&[("k\u{B}v", "")]));
        assert_eq!(pairs(b"\x0B\nk=v"), p(&[("\u{B}", ""), ("k", "v")]));
        assert_eq!(pairs(b"k\x0Cv"), p(&[("k", "v")]));
        for input in [&b""[..], b"\n", b"\r\n\r\n", b"   ", b" \t\x0C\n \t\x0C"] {
            assert_eq!(pairs(input), p(&[]));
        }
    }

    #[test]
    fn comments() {
        assert_eq!(pairs(b"#c\n!d\n  #e\\\nk=v"), p(&[("k", "v")]));
        assert_eq!(pairs(b"  \\\n#c"), p(&[]));
        assert_eq!(pairs(b"k=a\\\n#c"), p(&[("k", "a#c")]));
        // a comment is not escape-processed
        assert_eq!(pairs(b"#\\uZZ\nk=v"), p(&[("k", "v")]));
    }

    #[test]
    fn continuation() {
        assert_eq!(pairs(b"k=a\\\n   b"), p(&[("k", "ab")]));
        assert_eq!(pairs(b"k=a\\\r\n b"), p(&[("k", "ab")]));
        assert_eq!(pairs(b"k=a\\\\\nb=2"), p(&[("k", "a\\"), ("b", "2")]));
        assert_eq!(pairs(b"k\\\n v"), p(&[("kv", "")]));
        assert_eq!(pairs(b"k=a\\\n\nb=2"), p(&[("k", "a"), ("b", "2")]));
        assert_eq!(load(b"k=\\u12\\\n34").unwrap(), vec![(j("k"), vec![0x1234])]);
        for input in [&b"k=a\\"[..], b"k=a\\\n", b"k=a\\\r\n", b"k=a\\\r", b"k=a\\\n   ", b"k=a\\\n\\"] {
            assert_eq!(pairs(input), p(&[("k", "a")]), "{input:?}");
        }
        assert_eq!(pairs(b"\\\\"), p(&[("\\", "")]));
        assert_eq!(pairs(b"\\\\\\"), p(&[("\\", "")]));
        assert_eq!(pairs(b"k \\\n"), p(&[("k", "")]));
    }

    #[test]
    fn the_end_of_input_quirk() {
        for input in [
            &b"\\"[..],
            b" \\",
            b"\t\\",
            b"\\\n",
            b"\\\r",
            b" \\\n",
            b"\\\n\\",
            b"\\\n\\\n",
            b"\\\n \\",
            b"\\\n \\\n",
            b"\\\n\\\r",
            b"#c\n\\",
            b"#c\\\n\\",
            b"\\\n#c\n\\",
        ] {
            assert_eq!(pairs(input), p(&[("", "")]), "{input:?}");
        }
        for input in
            [&b"\\\r\n"[..], b" \\\r\n", b"\\\n\\\r\n", b"\\\n ", b"\\\n\t", b"\\\n\n", b"\\\n \n", b"\\\n \\\n "]
        {
            assert_eq!(pairs(input), p(&[]), "{input:?}");
        }
        assert_eq!(pairs(b"a=1\n\\"), p(&[("", ""), ("a", "1")]));
        assert_eq!(pairs(b"a=1\n\\\r\n"), p(&[("a", "1")]));
        assert_eq!(pairs(b"k=v\\\n"), p(&[("k", "v")]));
        assert_eq!(pairs(b"\\ "), p(&[(" ", "")]));
        assert_eq!(pairs(b"\\\t"), p(&[("\t", "")]));
    }

    #[test]
    fn keys_and_separators() {
        assert_eq!(pairs(b"k==v"), p(&[("k", "=v")]));
        assert_eq!(pairs(b"k :=v"), p(&[("k", "=v")]));
        assert_eq!(pairs(b"k = v  "), p(&[("k", "v  ")]));
        assert_eq!(pairs(b"k\\=x=v"), p(&[("k=x", "v")]));
        assert_eq!(pairs(b"k\\\\=v"), p(&[("k\\", "v")]));
        assert_eq!(pairs(b"k\\u003dx=v"), p(&[("k=x", "v")]));
        assert_eq!(pairs(b"=v"), p(&[("", "v")]));
        assert_eq!(pairs(b":v"), p(&[("", "v")]));
        assert_eq!(pairs(b"k"), p(&[("k", "")]));
        assert_eq!(pairs(b"k=\\ v"), p(&[("k", " v")]));
        assert_eq!(pairs(b"a=1\na=2\nb=3"), p(&[("a", "2"), ("b", "3")]));
        assert_eq!(pairs(b"ab=1\na\\u0062=2"), p(&[("ab", "2")]));
    }

    #[test]
    fn escapes() {
        assert_eq!(pairs(b"k=\\t\\n\\r\\f"), p(&[("k", "\t\n\r\x0C")]));
        assert_eq!(pairs(b"k=\\b\\0\\U0041\\N"), p(&[("k", "b0U0041N")]));
        assert_eq!(pairs(b"k=\\u00410"), p(&[("k", "A0")]));
        assert_eq!(pairs(b"k=\\u005cu0041"), p(&[("k", "\\u0041")]));
        assert_eq!(load(b"k=\\uD800").unwrap(), vec![(j("k"), vec![0xD800])]);
    }

    #[test]
    fn malformed_escapes() {
        for input in [&b"k=\\u12"[..], b"k=\\uZZZZ", b"k=\\u", b"k=\\uu0041", b"k=\\u00\n41", b"k\\u00=x", b"a=1\nb=\\uZZZZ\nc=3"] {
            let e = load(input).unwrap_err();
            assert_eq!(e.to_string(), "java.lang.IllegalArgumentException: Malformed \\uxxxx encoding.", "{input:?}");
        }
    }

    /// The probe notation's input: `\\`, `\"` and `\xHH` in double quotes.
    fn probe_input(q: &str) -> Vec<u8> {
        let b = q.as_bytes();
        assert!(b[0] == b'"' && b[b.len() - 1] == b'"', "{q}");
        let b = &b[1..b.len() - 1];
        let mut out = Vec::new();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'\\' {
                match b[i + 1] {
                    b'x' => {
                        out.push(u8::from_str_radix(std::str::from_utf8(&b[i + 2..i + 4]).unwrap(), 16).unwrap());
                        i += 4;
                    }
                    c => {
                        out.push(c);
                        i += 2;
                    }
                }
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        out
    }

    /// The probes' dump: `{N}` then each pair in key order, every unit
    /// outside 0x20..0x7E as `\uXXXX`.
    fn probe_dump(pairs: &[(JavaString, JavaString)]) -> String {
        let q = |s: &[u16]| {
            let mut out = String::from("\"");
            for &c in s {
                match c {
                    0x5C => out.push_str("\\\\"),
                    0x22 => out.push_str("\\\""),
                    0x20..=0x7E => out.push(c as u8 as char),
                    _ => out.push_str(&format!("\\u{c:04X}")),
                }
            }
            out.push('"');
            out
        };
        let mut sorted: Vec<&(JavaString, JavaString)> = pairs.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out = format!("{{{}}}", sorted.len());
        for (k, v) in sorted {
            out.push_str(&format!(" {}={}", q(k), q(v)));
        }
        out
    }

    /// Every case the spec's probes recorded.
    #[test]
    fn the_probe_cases() {
        let files = [
            include_str!("../../../specs/jdk-util/probes/decode.out.txt"),
            include_str!("../../../specs/jdk-util/probes/lines.out.txt"),
            include_str!("../../../specs/jdk-util/probes/keys.out.txt"),
            include_str!("../../../specs/jdk-util/probes/edge.out.txt"),
            include_str!("../../../specs/jdk-util/probes/errors.out.txt"),
            include_str!("../../../specs/jdk-util/probes/descriptor.out.txt"),
        ];
        let mut checked = 0;
        for line in files.iter().flat_map(|f| f.lines()) {
            let Some((input, expected)) = line.split_once('\t') else { continue };
            // (the large inputs of edge.jsh are summarized, not literal)
            if !input.starts_with('"') || input.contains("\" + ") {
                continue;
            }
            let got = match load(&probe_input(input)) {
                Ok(pairs) => probe_dump(&pairs),
                Err(e) => format!("EX {e}"),
            };
            // the pairs stored before an exception are not a contract
            let expected = expected.split("  partial=").next().unwrap();
            assert_eq!(got, expected, "{input}");
            checked += 1;
        }
        assert!(checked > 300, "{checked}");
    }

    #[test]
    fn descriptors() {
        let text = b"# Elasticsearch plugin descriptor file\ndescription=The Mapper Size plugin\nversion=9.6.0\nname=mapper-size\nclassname=org.example.Plugin\njava.version=21\nelasticsearch.version=9.6.0\nextended.plugins=\nhas.native.controller=false\n";
        let got = pairs(text);
        assert_eq!(got.len(), 8);
        assert!(got.contains(&("extended.plugins".to_string(), String::new())));
        assert_eq!(
            pairs(b"\xEF\xBB\xBF# plugin descriptor file\nname=x\n"),
            p(&[("name", "x"), ("\u{EF}\u{BB}\u{BF}#", "plugin descriptor file")])
        );
    }
}
