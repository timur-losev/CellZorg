// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/support/filtering/FilterPath.java,
//   libs/x-content/impl/src/main/java/org/elasticsearch/xcontent/provider/filtering/FilterPathBasedFilter.java,
//   libs/x-content/impl/src/main/java/org/elasticsearch/xcontent/provider/json/JsonXContentGenerator.java
//     (the include and exclude filters stacked, the root object always written),
//   server/src/main/java/org/elasticsearch/rest/AbstractRestChannel.java (filter_path read into the two sets),
//   server/src/main/java/org/elasticsearch/common/Strings.java (tokenizeByCommaToSet)
//
// `filter_path`: the response's XContent passed through an exclude filter
// and an include filter. Elasticsearch filters while it writes, through
// Jackson's filtering generator; here the rendered JSON is filtered as a
// tree, with that generator's rules as a live 9.6.0 node shows them: a
// property's parents are written only when something under it is, a
// scalar under a path that has not ended is written only by an exclude
// filter, and an object or array left empty is kept only by an exclude
// filter that removed nothing from it. A filtered generator never writes
// raw bytes (JsonXContentGenerator.mayWriteRawData): the raw XContent a
// response embeds, a document's `_source` above all, is parsed and copied
// token by token, so every scalar is written as crate::json::copied_scalar
// gives it (the builder's own tokens come out unchanged).

use std::collections::BTreeMap;

use es_index::errors::EsException;

/// FilterPath.MAX_TREE_DEPTH
const MAX_TREE_DEPTH: usize = 500;

/// A node of the compiled filter tree (FilterPath).
#[derive(Debug, Default)]
struct FilterPath {
    pattern: String,
    is_final: bool,
    terms: BTreeMap<String, FilterPath>,
    wildcards: Vec<FilterPath>,
    is_double_wildcard: bool,
}

/// FilterPathBuilder.BuildNode
#[derive(Default)]
struct BuildNode {
    children: BTreeMap<String, BuildNode>,
    is_final: bool,
}

/// FilterPathBuilder.insertNode: the filter split at its first unescaped
/// dot (`\.` is a dot within a name).
fn insert_node(filter: &str, node: &mut BuildNode, depth: usize) -> Result<(), EsException> {
    if depth > MAX_TREE_DEPTH {
        let shown: String = if filter.encode_utf16().count() > 100 {
            String::from_utf16_lossy(&filter.encode_utf16().take(100).collect::<Vec<u16>>())
        } else {
            filter.to_string()
        };
        return Err(EsException::illegal_argument(format!("Filter exceeds maximum depth at [{shown}]")));
    }
    let b = filter.as_bytes();
    let mut split = None;
    let mut escapes = false;
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'.' {
            split = Some(i);
            break;
        } else if b[i] == b'\\' && i + 1 < b.len() && b[i + 1] == b'.' {
            i += 1;
            escapes = true;
        }
        i += 1;
    }
    let unescape = |s: &str| if escapes { s.replace("\\.", ".") } else { s.to_string() };
    match split {
        Some(p) if p > 0 => {
            let child = node.children.entry(unescape(&filter[..p])).or_default();
            if !child.is_final {
                insert_node(&filter[p + 1..], child, depth + 1)?;
            }
        }
        _ => {
            node.children.insert(unescape(filter), BuildNode { children: BTreeMap::new(), is_final: true });
        }
    }
    Ok(())
}

/// FilterPathBuilder.buildPath
fn build_path(segment: &str, node: BuildNode) -> FilterPath {
    let mut path = FilterPath {
        pattern: segment.to_string(),
        is_final: node.is_final,
        is_double_wildcard: segment == "**",
        ..FilterPath::default()
    };
    for (name, child) in node.children {
        let built = build_path(&name, child);
        if name.contains('*') {
            path.wildcards.push(built);
        } else {
            path.terms.insert(name, built);
        }
    }
    path
}

/// FilterPath.compile: None without a non-blank filter.
fn compile(filters: &[String]) -> Result<Option<FilterPath>, EsException> {
    if filters.is_empty() {
        return Ok(None);
    }
    let mut root = BuildNode::default();
    for f in filters {
        let f = f.trim();
        if !f.is_empty() {
            insert_node(f, &mut root, 0)?;
        }
    }
    Ok(Some(build_path("", root)))
}

impl FilterPath {
    /// FilterPath.matches (matchFieldNamesWithDots is false for REST
    /// responses): true when a final node matches; the nodes to go on with
    /// are added to `next`.
    fn matches<'a>(&'a self, name: &str, next: &mut Vec<&'a FilterPath>) -> bool {
        if let Some(term) = self.terms.get(name) {
            if term.is_final {
                return true;
            }
            next.push(term);
        }
        for w in &self.wildcards {
            if es_data::glob::glob_match(&w.pattern, name) {
                if w.is_final {
                    return true;
                }
                next.push(w);
            }
        }
        if self.is_double_wildcard {
            next.push(self);
        }
        false
    }
}

/// FilterPathBasedFilter.evaluate's outcome for one property name.
enum Evaluated<'a> {
    Matching,
    NoMatching,
    Next(Vec<&'a FilterPath>),
}

fn evaluate<'a>(name: &str, filters: &[&'a FilterPath]) -> Evaluated<'a> {
    let mut next = Vec::new();
    for f in filters {
        if f.matches(name, &mut next) {
            return Evaluated::Matching;
        }
    }
    if next.is_empty() { Evaluated::NoMatching } else { Evaluated::Next(next) }
}

/// A JSON value with its scalar tokens kept as written.
#[derive(Debug, Clone)]
enum Node<'s> {
    /// members: the raw key token (quotes and escapes kept) and its value
    Object(Vec<(&'s str, Node<'s>)>),
    Array(Vec<Node<'s>>),
    Scalar(&'s str),
}

struct Parser<'s> {
    s: &'s str,
    b: &'s [u8],
    i: usize,
}

impl<'s> Parser<'s> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }

    fn string(&mut self) -> Option<&'s str> {
        let start = self.i;
        self.i += 1;
        while self.i < self.b.len() && self.b[self.i] != b'"' {
            self.i += if self.b[self.i] == b'\\' { 2 } else { 1 };
        }
        if self.i >= self.b.len() {
            return None;
        }
        self.i += 1;
        Some(&self.s[start..self.i])
    }

    fn value(&mut self) -> Option<Node<'s>> {
        self.ws();
        match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut members = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Some(Node::Object(members));
                }
                loop {
                    self.ws();
                    if self.b.get(self.i) != Some(&b'"') {
                        return None;
                    }
                    let key = self.string()?;
                    self.ws();
                    if self.b.get(self.i) != Some(&b':') {
                        return None;
                    }
                    self.i += 1;
                    let v = self.value()?;
                    members.push((key, v));
                    self.ws();
                    match self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b'}' => {
                            self.i += 1;
                            return Some(Node::Object(members));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut elements = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Some(Node::Array(elements));
                }
                loop {
                    elements.push(self.value()?);
                    self.ws();
                    match self.b.get(self.i)? {
                        b',' => self.i += 1,
                        b']' => {
                            self.i += 1;
                            return Some(Node::Array(elements));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => self.string().map(Node::Scalar),
            _ => {
                let start = self.i;
                while self.i < self.b.len() && !matches!(self.b[self.i], b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t')
                {
                    self.i += 1;
                }
                (self.i > start).then(|| Node::Scalar(&self.s[start..self.i]))
            }
        }
    }
}

fn parse(s: &str) -> Option<Node<'_>> {
    let mut p = Parser { s, b: s.as_bytes(), i: 0 };
    let v = p.value()?;
    p.ws();
    (p.i == p.b.len()).then_some(v)
}

/// The name a raw key token stands for.
fn key_name(raw: &str) -> String {
    serde_json::from_str::<String>(raw).unwrap_or_else(|_| raw[1..raw.len() - 1].to_string())
}

/// One FilteringGeneratorDelegate pass with a FilterPathBasedFilter.
struct Pass {
    inclusive: bool,
}

impl Pass {
    /// An object's members under `filters`; the flag tells whether any
    /// member was left out.
    fn object<'s>(&self, members: &[(&'s str, Node<'s>)], filters: &[&FilterPath]) -> (Vec<(&'s str, Node<'s>)>, bool) {
        let mut kept = Vec::with_capacity(members.len());
        let mut filtered = false;
        for (key, value) in members {
            let keep = match evaluate(&key_name(key), filters) {
                // includeProperty: INCLUDE_ALL or null
                Evaluated::Matching => self.inclusive.then(|| value.clone()),
                Evaluated::NoMatching => (!self.inclusive).then(|| value.clone()),
                Evaluated::Next(next) => self.value(value, &next),
            };
            match keep {
                Some(v) => kept.push((*key, v)),
                None => filtered = true,
            }
        }
        (kept, filtered)
    }

    /// A value under filters that have not ended.
    fn value<'s>(&self, value: &Node<'s>, filters: &[&FilterPath]) -> Option<Node<'s>> {
        match value {
            Node::Object(members) => {
                let (kept, filtered) = self.object(members, filters);
                // includeEmptyObject
                (!kept.is_empty() || (!self.inclusive && !filtered)).then_some(Node::Object(kept))
            }
            Node::Array(elements) => {
                let mut kept = Vec::with_capacity(elements.len());
                let mut filtered = false;
                for e in elements {
                    match self.value(e, filters) {
                        Some(v) => kept.push(v),
                        None => filtered = true,
                    }
                }
                // includeEmptyArray
                (!kept.is_empty() || (!self.inclusive && !filtered)).then_some(Node::Array(kept))
            }
            // _includeScalar
            Node::Scalar(_) => (!self.inclusive).then(|| value.clone()),
        }
    }

    /// The document's root: a root object is always written; a root
    /// array is filtered like any other (none: nothing is written).
    fn root<'s>(&self, root: &Node<'s>, filter: &FilterPath) -> Option<Node<'s>> {
        match root {
            Node::Object(members) => Some(Node::Object(self.object(members, &[filter]).0)),
            other => self.value(other, &[filter]),
        }
    }
}

fn write(n: &Node<'_>, out: &mut String) {
    match n {
        Node::Object(members) => {
            out.push('{');
            for (i, (k, v)) in members.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(k);
                out.push(':');
                write(v, out);
            }
            out.push('}');
        }
        Node::Array(elements) => {
            out.push('[');
            for (i, e) in elements.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write(e, out);
            }
            out.push(']');
        }
        Node::Scalar(s) => out.push_str(&crate::json::copied_scalar(s)),
    }
}

/// The filters of a `filter_path` value (AbstractRestChannel.newBuilder):
/// its comma-separated, trimmed, non-empty parts; those starting with `-`
/// exclude.
pub struct ResponseFilter {
    includes: Option<FilterPath>,
    excludes: Option<FilterPath>,
}

impl ResponseFilter {
    pub fn new(filter_path: &str) -> Result<ResponseFilter, EsException> {
        // tokenizeByCommaToSet (a HashSet: duplicates collapse)
        let mut includes = Vec::new();
        let mut excludes = Vec::new();
        for token in filter_path.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            match token.strip_prefix('-') {
                Some(rest) => excludes.push(rest.to_string()),
                None => includes.push(token.to_string()),
            }
        }
        Ok(ResponseFilter { includes: compile(&includes)?, excludes: compile(&excludes)? })
    }

    /// The body filtered: the include filter's output goes through the
    /// exclude filter (JsonXContentGenerator stacks the include delegate
    /// over the exclude one). A body that is not JSON is left as it is; a
    /// root array filtered down to nothing leaves an empty body.
    pub fn apply(&self, body: &str) -> String {
        if self.includes.is_none() && self.excludes.is_none() {
            return body.to_string();
        }
        let Some(mut tree) = parse(body) else {
            return body.to_string();
        };
        if let Some(f) = &self.includes {
            match (Pass { inclusive: true }).root(&tree, f) {
                Some(t) => tree = t,
                None => return String::new(),
            }
        }
        if let Some(f) = &self.excludes {
            match (Pass { inclusive: false }).root(&tree, f) {
                Some(t) => tree = t,
                None => return String::new(),
            }
        }
        let mut out = String::with_capacity(body.len());
        write(&tree, &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(filter: &str, body: &str) -> String {
        ResponseFilter::new(filter).unwrap().apply(body)
    }

    #[test]
    fn includes_keep_the_paths_to_what_they_match() {
        let body = r#"{"took":3,"hits":{"total":{"value":2},"hits":[{"_id":"1","_source":{"a":1}},{"_id":"2"}]}}"#;
        assert_eq!(f("took", body), r#"{"took":3}"#);
        assert_eq!(f("hits.hits._id", body), r#"{"hits":{"hits":[{"_id":"1"},{"_id":"2"}]}}"#);
        assert_eq!(f("**.value", body), r#"{"hits":{"total":{"value":2}}}"#);
        assert_eq!(f("hits.*", body), r#"{"hits":{"total":{"value":2},"hits":[{"_id":"1","_source":{"a":1}},{"_id":"2"}]}}"#);
        // a scalar under a path that goes on is not written
        assert_eq!(f("took.x", body), "{}");
        assert_eq!(f("nothing", body), "{}");
    }

    #[test]
    fn excludes_drop_what_they_match_and_keep_untouched_empty_containers() {
        let body = r#"{"a":{"b":1,"c":2},"e":{},"l":[],"x":{"y":{"z":1}}}"#;
        assert_eq!(f("-a.b", body), r#"{"a":{"c":2},"e":{},"l":[],"x":{"y":{"z":1}}}"#);
        assert_eq!(f("-*", body), "{}");
        // y is left empty by the filter, then so is x
        assert_eq!(f("-x.y.z", body), r#"{"a":{"b":1,"c":2},"e":{},"l":[]}"#);
        assert_eq!(f("a,-a.c", body), r#"{"a":{"b":1}}"#);
    }

    #[test]
    fn a_root_array_filtered_to_nothing_leaves_no_body() {
        assert_eq!(f("index", r#"[{"index":"a","health":"green"}]"#), r#"[{"index":"a"}]"#);
        assert_eq!(f("nothing", r#"[{"index":"a"}]"#), "");
    }

    #[test]
    fn escaped_dots_name_one_property() {
        assert_eq!(f(r"a\.b", r#"{"a.b":1,"a":{"b":2}}"#), r#"{"a.b":1}"#);
    }

    #[test]
    fn a_too_deep_filter_fails() {
        let deep = vec!["a"; 502].join(".");
        let e = ResponseFilter::new(&deep).err().unwrap();
        // the part of the filter left at the depth that fails
        assert_eq!(e.reason, "Filter exceeds maximum depth at [a]");
    }
}
