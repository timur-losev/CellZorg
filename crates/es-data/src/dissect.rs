// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under libs/dissect/src/main/java/org/elasticsearch/dissect/:
//   DissectParser.java, DissectKey.java, DissectMatch.java,
//   DissectException.java
//
// Dissect: a string split into named parts by the delimiters between the
// keys of a pattern such as `%{a} %{b},%{c}`, with the key modifiers `->`
// (skip repeated delimiters), `+` and `+/n` (append, in order), `*` and `&`
// (a key named by another key's value) and `?` (skip).
//
// The patterns are read with the regular expressions DissectParser and
// DissectKey compile (java.util.regex), written out here as the scans
// those expressions perform. The results come in the iteration order of
// the java.util.HashMap DissectMatch fills, which is the order an ingest
// processor sets the fields in.
//
// JVM artifacts: the result map reused between calls of getResults is
// rebuilt here per match.

use std::collections::HashMap;

use core_codec_lucene::java_hash::JavaHashSet;

/// DissectException and its kinds: the message Java gives each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DissectError {
    /// DissectException.PatternParse
    PatternParse(String),
    /// DissectException.KeyParse
    KeyParse(String),
    /// DissectException.FindMatch
    FindMatch(String),
    /// the NumberFormatException of Short.valueOf over an append position
    NumberFormat(String),
}

impl DissectError {
    /// Throwable.getMessage
    pub fn message(&self) -> &str {
        match self {
            DissectError::PatternParse(m) | DissectError::KeyParse(m) | DissectError::FindMatch(m) | DissectError::NumberFormat(m) => m,
        }
    }

    /// ElasticsearchException.getExceptionName of the Java class (the
    /// nested classes' simple names, underscored)
    pub fn exception_name(&self) -> &'static str {
        match self {
            DissectError::PatternParse(_) => "pattern_parse",
            DissectError::KeyParse(_) => "key_parse",
            DissectError::FindMatch(_) => "find_match",
            DissectError::NumberFormat(_) => "number_format_exception",
        }
    }

    fn pattern_parse(pattern: &str, reason: &str) -> DissectError {
        DissectError::PatternParse(format!("Unable to parse pattern: {pattern} Reason: {reason}"))
    }

    fn key_parse(key: &str, reason: &str) -> DissectError {
        DissectError::KeyParse(format!("Unable to parse key: {key} Reason: {reason}"))
    }
}

/// DissectKey.Modifier
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Modifier {
    None,
    AppendWithOrder,
    Append,
    FieldName,
    FieldValue,
    NamedSkip,
}

impl Modifier {
    /// Modifier.fromString over one character of MODIFIER_PATTERN
    fn from_char(c: char) -> Modifier {
        match c {
            '/' => Modifier::AppendWithOrder,
            '+' => Modifier::Append,
            '*' => Modifier::FieldName,
            '&' => Modifier::FieldValue,
            '?' => Modifier::NamedSkip,
            _ => unreachable!("not a modifier character"),
        }
    }

    /// Modifier.findModifier: every match of `[/+*&?]` sets the modifier;
    /// a second one is refused unless it is the `/` after a `+`
    fn find(key: &str) -> Result<Modifier, DissectError> {
        let mut modifier = Modifier::None;
        let mut matches = 0;
        for c in key.chars().filter(|c| matches!(c, '/' | '+' | '*' | '&' | '?')) {
            let prior = modifier;
            modifier = Modifier::from_char(c);
            matches += 1;
            if matches > 1 && !(prior == Modifier::Append && modifier == Modifier::AppendWithOrder) {
                return Err(DissectError::key_parse(key, "multiple modifiers are not allowed."));
            }
        }
        Ok(modifier)
    }
}

/// Whether `rest` is where java.util.regex's `$` (without MULTILINE)
/// matches: the end of the input, or before a line terminator ending it.
fn at_dollar(rest: &str) -> bool {
    matches!(rest, "" | "\n" | "\r" | "\r\n" | "\u{85}" | "\u{2028}" | "\u{2029}")
}

/// `(.*?)(->)?$` (DOTALL) matched from the start of `s`: the shortest
/// prefix after which an optional `->` reaches `$`; the name and whether
/// the `->` was there.
fn name_and_padding(s: &str) -> (String, bool) {
    for (i, _) in s.char_indices().chain(std::iter::once((s.len(), ' '))) {
        let rest = &s[i..];
        if let Some(after) = rest.strip_prefix("->") {
            if at_dollar(after) {
                return (s[..i].to_string(), true);
            }
        }
        if at_dollar(rest) {
            return (s[..i].to_string(), false);
        }
    }
    unreachable!("the end of the input is always reached")
}

/// DissectKey
#[derive(Clone, Debug)]
struct DissectKey {
    modifier: Modifier,
    skip: bool,
    skip_right_padding: bool,
    append_position: i32,
    name: String,
}

impl DissectKey {
    fn parse(key: &str) -> Result<DissectKey, DissectError> {
        let mut skip = key.is_empty();
        let modifier = Modifier::find(key)?;
        let mut name: Option<String> = None;
        let mut skip_right_padding = false;
        let mut append_position = 0;
        match modifier {
            Modifier::None => {
                // RIGHT_PADDING_PATTERN `^(.*?)(->)?$`
                let (n, padding) = name_and_padding(key);
                skip = n.is_empty();
                name = Some(n);
                skip_right_padding = padding;
            }
            Modifier::NamedSkip | Modifier::Append | Modifier::FieldName | Modifier::FieldValue => {
                // LEFT_MODIFIER_PATTERN `([+*&?])(.*?)(->)?$`, found from
                // the first modifier character
                if let Some(p) = key.find(['+', '*', '&', '?']) {
                    let (n, padding) = name_and_padding(&key[p + 1..]);
                    name = Some(n);
                    skip_right_padding = padding;
                }
                if modifier == Modifier::NamedSkip {
                    skip = true;
                }
            }
            Modifier::AppendWithOrder => {
                // APPEND_WITH_ORDER_PATTERN `[+](.*?)(/)([0-9]+)(->)?$`
                if let Some((n, digits, padding)) = append_with_order(key) {
                    append_position = short_value_of(digits)?;
                    name = Some(n);
                    skip_right_padding = padding;
                }
            }
        }
        match name {
            Some(name) if !(name.is_empty() && !skip) => {
                Ok(DissectKey { modifier, skip, skip_right_padding, append_position, name })
            }
            _ => Err(DissectError::key_parse(key, "The key name could not be determined")),
        }
    }

    /// DissectKey(DissectKey, Modifier)
    fn with_modifier(&self, modifier: Modifier) -> DissectKey {
        DissectKey { modifier, ..self.clone() }
    }
}

/// `[+](.*?)(/)([0-9]+)(->)?$` found in `key`: from each `+` in turn, the
/// shortest name followed by `/`, ASCII digits (as many as there are), an
/// optional `->` and `$`.
fn append_with_order(key: &str) -> Option<(String, &str, bool)> {
    for (p, _) in key.match_indices('+') {
        let tail = &key[p + 1..];
        for (i, c) in tail.char_indices() {
            if c != '/' {
                continue;
            }
            let after = &tail[i + 1..];
            let digits_end = after.bytes().take_while(u8::is_ascii_digit).count();
            if digits_end == 0 {
                continue;
            }
            // greedy digits, backtracking only to let `$` match (a digit
            // never is a line terminator, so only the full run can)
            let rest = &after[digits_end..];
            if let Some(r) = rest.strip_prefix("->") {
                if at_dollar(r) {
                    return Some((tail[..i].to_string(), &after[..digits_end], true));
                }
            }
            if at_dollar(rest) {
                return Some((tail[..i].to_string(), &after[..digits_end], false));
            }
        }
    }
    None
}

/// Short.valueOf(s): Integer.parseInt, then the short range.
fn short_value_of(s: &str) -> Result<i32, DissectError> {
    let v: i64 = match s.parse::<i64>() {
        Ok(v) if v <= i32::MAX as i64 => v,
        _ => return Err(DissectError::NumberFormat(format!("For input string: \"{s}\""))),
    };
    if v > i16::MAX as i64 {
        return Err(DissectError::NumberFormat(format!("Value out of range. Value:\"{s}\" Radix:10")));
    }
    Ok(v as i32)
}

/// DissectParser
#[derive(Clone, Debug)]
pub struct DissectParser {
    pattern: String,
    append_separator: String,
    leading_delimiter: String,
    pairs: Vec<(DissectKey, String)>,
    max_matches: usize,
    max_results: usize,
    append_count: usize,
    reference_count: usize,
}

impl DissectParser {
    /// DissectParser(pattern, appendSeparator)
    pub fn new(pattern: &str, append_separator: Option<&str>) -> Result<DissectParser, DissectError> {
        // LEADING_DELIMITER_PATTERN `^(.*?)%\{`: the text before the
        // first `%{`, unless a line terminator (which `.` does not match)
        // comes first
        let leading_delimiter = match pattern.find("%{") {
            Some(p) if !pattern[..p].contains(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}']) => pattern[..p].to_string(),
            _ => String::new(),
        };
        let mut pairs = Vec::new();
        for (key, delimiter) in key_delimiter_fields(&pattern[leading_delimiter.len()..]) {
            pairs.push((DissectKey::parse(key)?, delimiter.to_string()));
        }
        let max_matches = pairs.len();
        let mut names: Vec<&str> = Vec::new();
        for (key, _) in &pairs {
            if !key.skip && !names.contains(&key.name.as_str()) {
                names.push(&key.name);
            }
        }
        let max_results = names.len();
        if max_matches == 0 || max_results == 0 {
            return Err(DissectError::pattern_parse(pattern, "Unable to find any keys or delimiters."));
        }
        // the keys a `+` names append, whether they carry it or not
        let append_names: Vec<String> = {
            let mut v: Vec<String> = Vec::new();
            for (key, _) in &pairs {
                if matches!(key.modifier, Modifier::Append | Modifier::AppendWithOrder) && !v.contains(&key.name) {
                    v.push(key.name.clone());
                }
            }
            v
        };
        if !append_names.is_empty() {
            for (key, _) in pairs.iter_mut() {
                if key.modifier == Modifier::None && append_names.contains(&key.name) {
                    *key = key.with_modifier(Modifier::Append);
                }
            }
        }
        let append_count = append_names.len();
        // Collectors.groupingBy: a HashMap of the `*` and `&` keys by name,
        // each group to hold one of each
        let mut groups = JavaHashSet::new();
        let mut members: HashMap<String, usize> = HashMap::new();
        for (key, _) in &pairs {
            if matches!(key.modifier, Modifier::FieldName | Modifier::FieldValue) {
                groups.compute_if_absent(&key.name);
                *members.entry(key.name.clone()).or_default() += 1;
            }
        }
        for name in groups.iter() {
            let n = members[name];
            if n != 2 {
                let listed = vec![name; n].join(",");
                return Err(DissectError::pattern_parse(
                    pattern,
                    &format!(
                        "Found invalid key/reference associations: '{listed}' Please ensure each '*<key>' is matched with a matching '&<key>"
                    ),
                ));
            }
        }
        let reference_count = groups.len() * 2;
        Ok(DissectParser {
            pattern: pattern.to_string(),
            append_separator: append_separator.unwrap_or("").to_string(),
            leading_delimiter,
            pairs,
            max_matches,
            max_results,
            append_count,
            reference_count,
        })
    }

    /// DissectParser.parse: the fields and their values in the result
    /// map's iteration order, or None when the input does not match.
    pub fn parse(&self, input: &str) -> Option<Vec<(String, String)>> {
        let mut m = DissectMatch::new(self);
        let leading = self.leading_delimiter.as_str();
        if utf16_len(input) > utf16_len(leading) && input.starts_with(leading) {
            let bytes = input.as_bytes();
            let text = |a: usize, b: usize| String::from_utf8_lossy(&bytes[a..b]).into_owned();
            let mut it = self.pairs.iter();
            let (first, delim) = it.next().expect("a pattern has keys");
            let mut key = first;
            let mut delimiter = delim.as_bytes();
            let mut i = leading.len();
            let mut value_start = i;
            let full_match = |at: usize, d: &[u8]| d.iter().enumerate().filter(|&(j, &b)| at + j < bytes.len() && bytes[at + j] == b).count();
            'walk: while i < bytes.len() {
                if !delimiter.is_empty() && bytes[i] == delimiter[0] {
                    let mut look_ahead = full_match(i, delimiter);
                    if look_ahead == delimiter.len() {
                        m.add(key, text(value_start, i));
                        i += look_ahead;
                        // consecutive delimiters (a,,,,d,e)
                        while i < bytes.len() {
                            look_ahead = full_match(i, delimiter);
                            if look_ahead != delimiter.len() {
                                break;
                            }
                            i += look_ahead;
                            if !key.skip_right_padding {
                                match it.next() {
                                    None => break,
                                    Some((k, _)) => key = k,
                                }
                                m.add(key, String::new());
                            }
                        }
                        match it.next() {
                            None => break 'walk,
                            Some((k, d)) => {
                                key = k;
                                delimiter = d.as_bytes();
                            }
                        }
                        value_start = i;
                    } else {
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            // the last key takes the rest when no trailing delimiter is left
            if !m.fully_matched() && delimiter.is_empty() {
                m.add(key, text(value_start, bytes.len()));
            }
        }
        m.results()
    }

    /// DissectParser.forceParse
    pub fn force_parse(&self, input: &str) -> Result<Vec<(String, String)>, DissectError> {
        self.parse(input).ok_or_else(|| {
            DissectError::FindMatch(format!("Unable to find match for dissect pattern: {} against source: {input}", self.pattern))
        })
    }

    /// DissectParser.outputKeys: the keys other than `?` ones, in pattern
    /// order (a LinkedHashSet)
    /// maxResults: the number of keys a match gives (the capacity of the
    /// HashMap getResults fills)
    pub fn max_results(&self) -> usize {
        self.max_results
    }

    pub fn output_keys(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (key, _) in &self.pairs {
            if key.modifier != Modifier::NamedSkip && !out.contains(&key.name) {
                out.push(key.name.clone());
            }
        }
        out
    }

    /// DissectParser.referenceKeys: the `*` keys, in pattern order
    pub fn reference_keys(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (key, _) in &self.pairs {
            if key.modifier == Modifier::FieldName && !out.contains(&key.name) {
                out.push(key.name.clone());
            }
        }
        out
    }
}

/// String.length: UTF-16 code units
fn utf16_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// KEY_DELIMITER_FIELD_PATTERN `%\{([^}]*?)}(.+?(?=%\{)|.*$)` (DOTALL),
/// found repeatedly: each key (up to its first `}`) and the delimiter after
/// it, up to the next `%{` at least one character on, else the rest.
fn key_delimiter_fields(s: &str) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(p) = s[from..].find("%{").map(|p| p + from) {
        let Some(close) = s[p + 2..].find('}').map(|c| c + p + 2) else { break };
        let key = &s[p + 2..close];
        let q = close + 1;
        let first = s[q..].chars().next().map_or(0, char::len_utf8);
        let end = if first == 0 { None } else { s[q + first..].find("%{").map(|n| n + q + first) };
        let end = end.unwrap_or(s.len());
        out.push((key, &s[q..end]));
        from = end;
        if from >= s.len() {
            break;
        }
    }
    out
}

/// DissectMatch
struct DissectMatch<'p> {
    parser: &'p DissectParser,
    simple: Option<(JavaHashSet, HashMap<String, String>)>,
    /// name -> (key, value)
    references: Option<(JavaHashSet, HashMap<String, (Option<String>, Option<String>)>)>,
    /// name -> (value, order)
    appends: Option<(JavaHashSet, HashMap<String, Vec<(String, i32)>>)>,
    implicit_append_order: i32,
    matches: usize,
}

impl<'p> DissectMatch<'p> {
    fn new(parser: &'p DissectParser) -> DissectMatch<'p> {
        let simple_count = parser.max_matches as i64 - parser.reference_count as i64 - parser.append_count as i64;
        DissectMatch {
            parser,
            simple: (simple_count > 0).then(|| (JavaHashSet::with_capacity(simple_count as usize), HashMap::new())),
            references: (parser.reference_count > 0)
                .then(|| (JavaHashSet::with_capacity(parser.reference_count), HashMap::new())),
            appends: (parser.append_count > 0).then(|| (JavaHashSet::with_capacity(parser.append_count), HashMap::new())),
            implicit_append_order: -1000,
            matches: 0,
        }
    }

    fn add(&mut self, key: &DissectKey, value: String) {
        self.matches += 1;
        if key.skip {
            return;
        }
        match key.modifier {
            Modifier::None => {
                let (order, values) = self.simple.get_or_insert_with(|| (JavaHashSet::new(), HashMap::new()));
                order.insert(&key.name);
                values.insert(key.name.clone(), value);
            }
            Modifier::Append | Modifier::AppendWithOrder => {
                let position = if key.modifier == Modifier::Append {
                    self.implicit_append_order += 1;
                    self.implicit_append_order - 1
                } else {
                    key.append_position
                };
                let (order, values) = self.appends.get_or_insert_with(|| (JavaHashSet::new(), HashMap::new()));
                order.compute_if_absent(&key.name);
                values.entry(key.name.clone()).or_default().push((value, position));
            }
            Modifier::FieldName | Modifier::FieldValue => {
                let (order, values) = self.references.get_or_insert_with(|| (JavaHashSet::new(), HashMap::new()));
                order.compute_if_absent(&key.name);
                let entry = values.entry(key.name.clone()).or_default();
                if key.modifier == Modifier::FieldName {
                    entry.0 = Some(value);
                } else {
                    entry.1 = Some(value);
                }
            }
            Modifier::NamedSkip => unreachable!("a `?` key is skipped"),
        }
    }

    fn fully_matched(&self) -> bool {
        self.matches == self.parser.max_matches
    }

    /// getResults, then isValid: a HashMap(maxResults) filled with putAll
    /// of the simple results, then the references, then the appends
    fn results(self) -> Option<Vec<(String, String)>> {
        if !self.fully_matched() {
            return None;
        }
        // HashMap(maxResults): the table, unallocated, is tableSizeFor(maxResults)
        // slots; putAll of the simple results presizes it for them first
        // (putMapEntries, JDK 19+: tableSizeFor(ceil(s / 0.75)) when larger)
        let mut slots = self.parser.max_results.max(1).next_power_of_two();
        if let Some((_, simple)) = &self.simple {
            let wanted = (simple.len() as f64 / 0.75).ceil() as usize;
            if !simple.is_empty() && wanted > slots {
                slots = wanted.next_power_of_two();
            }
        }
        let mut order = JavaHashSet::with_capacity(slots);
        let mut values: HashMap<String, String> = HashMap::new();
        if let Some((simple_order, simple)) = &self.simple {
            for k in simple_order.iter() {
                order.insert(k);
                values.insert(k.to_string(), simple[k].clone());
            }
        }
        if let Some((ref_order, refs)) = &self.references {
            for name in ref_order.iter() {
                // a fully matched pattern has set both sides of a reference
                let (Some(k), Some(v)) = &refs[name] else { return None };
                order.insert(k);
                values.insert(k.clone(), v.clone());
            }
        }
        if let Some((append_order, appends)) = &self.appends {
            for name in append_order.iter() {
                let mut parts = appends[name].clone();
                // Collections.sort: stable, by order
                parts.sort_by_key(|(_, o)| *o);
                let joined = parts.into_iter().map(|(v, _)| v).collect::<Vec<_>>().join(&self.parser.append_separator);
                order.insert(name);
                values.insert(name.to_string(), joined);
            }
        }
        if order.len() != self.parser.max_results {
            return None;
        }
        Some(order.iter().map(|k| (k.to_string(), values[k].clone())).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(pattern: &str, input: &str) -> Option<Vec<(String, String)>> {
        DissectParser::new(pattern, None).unwrap().parse(input)
    }

    fn sorted(v: Option<Vec<(String, String)>>) -> Vec<(String, String)> {
        let mut v = v.expect("a match");
        v.sort();
        v
    }

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn documented_examples() {
        assert_eq!(sorted(parse("%{a} %{b},%{c}", "foo bar,baz")), pairs(&[("a", "foo"), ("b", "bar"), ("c", "baz")]));
        assert_eq!(parse("%{a} %{b},%{c}", "foo bar baz"), None);
        assert_eq!(sorted(parse("%{a->} %{b} %{c}", "foo         bar baz")), pairs(&[("a", "foo"), ("b", "bar"), ("c", "baz")]));
        assert_eq!(sorted(parse("%{a} %{+a} %{+a}", "foo bar baz")), pairs(&[("a", "foobarbaz")]));
        assert_eq!(sorted(parse("%{a} %{+a/2} %{+a/1}", "foo bar baz")), pairs(&[("a", "foobazbar")]));
        assert_eq!(sorted(parse("%{*a} %{b} %{&a}", "foo bar baz")), pairs(&[("b", "bar"), ("foo", "baz")]));
        assert_eq!(sorted(parse("%{a} %{?skipme} %{c}", "foo bar baz")), pairs(&[("a", "foo"), ("c", "baz")]));
        assert_eq!(sorted(parse("%{a} %{} %{c}", "foo bar baz")), pairs(&[("a", "foo"), ("c", "baz")]));
        assert_eq!(sorted(parse("%{a},%{b},%{c},%{d}", "foo,,,")), pairs(&[("a", "foo"), ("b", ""), ("c", ""), ("d", "")]));
    }

    #[test]
    fn leading_delimiter_and_separator() {
        assert_eq!(sorted(parse("[%{a}] %{b}", "[x] y")), pairs(&[("a", "x"), ("b", "y")]));
        assert_eq!(parse("[%{a}] %{b}", "x] y"), None);
        let p = DissectParser::new("%{a} %{+a}", Some("-")).unwrap();
        assert_eq!(p.parse("x y"), Some(pairs(&[("a", "x-y")])));
    }

    #[test]
    fn pattern_errors() {
        let e = DissectParser::new("bad pattern", None).unwrap_err();
        assert_eq!(e.message(), "Unable to parse pattern: bad pattern Reason: Unable to find any keys or delimiters.");
        let e = DissectParser::new("%{*a} %{b}", None).unwrap_err();
        assert_eq!(
            e.message(),
            "Unable to parse pattern: %{*a} %{b} Reason: Found invalid key/reference associations: 'a' Please ensure each '*<key>' is matched with a matching '&<key>"
        );
        let e = DissectParser::new("%{+*a}", None).unwrap_err();
        assert_eq!(e.message(), "Unable to parse key: +*a Reason: multiple modifiers are not allowed.");
        let e = DissectParser::new("%{a} %{b}", None).unwrap().force_parse("ab").unwrap_err();
        assert_eq!(e.message(), "Unable to find match for dissect pattern: %{a} %{b} against source: ab");
    }

    #[test]
    fn delimiter_runs_to_the_next_key() {
        // `.+?` needs one character: `%{a}%{b}` reads `%{b}` as a's delimiter
        assert_eq!(key_delimiter_fields("%{a}%{b}"), vec![("a", "%{b}")]);
        assert_eq!(key_delimiter_fields("%{a} %{b}"), vec![("a", " "), ("b", "")]);
    }
}
