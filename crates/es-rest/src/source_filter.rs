// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/FetchSourceContext.java
//     (of, fromXContent, parseStringArray, parseFromRestRequest, filter, hasFilter, excludeVectors)
//   server/src/main/java/org/elasticsearch/search/lookup/SourceFilter.java
//     (excludesAll, isExplicitlyIncluded, isPathFiltered too)
//   server/src/main/java/org/elasticsearch/search/lookup/Source.java (filter, empty)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/XContentFactory.java (xContentType)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java
//     (filter, compileAutomaton, makeMatchDotsInFieldNames)
//   server/src/main/java/org/elasticsearch/common/regex/Regex.java (simpleMatchToNonDeterminizedAutomaton)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/support/filtering/FilterPath.java
//   libs/x-content/impl/src/main/java/org/elasticsearch/xcontent/provider/filtering/FilterPathBasedFilter.java
//   libs/x-content/impl/src/main/java/org/elasticsearch/xcontent/provider/json/JsonXContentParser.java
//     (applyFiltering: excludes first, then includes; text, throwOnNoText)
//
// _source includes and excludes. A source is filtered as bytes - its tokens
// read through the exclude filter, then the include filter, and copied -
// unless an exclude holds a wildcard or a pattern holds an escaped dot; then
// it is filtered as the map it parses into, and every map the filter builds
// is a HashMap (so its keys come out in HashMap order).
//
// JVM artifact: the map filter's patterns compile to a determinized Lucene
// automaton stepped one code point at a time; the automaton here is the
// pattern set itself, stepped as a set of positions, which accepts the same
// strings and is dead at the same points.

use std::collections::HashMap;

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::{parse, JVal, Node};
use es_index::errors::EsException;
use es_index::glob::glob_match;

use crate::indices_options::split_string_by_comma;
use crate::rest::RestRequest;
use crate::token_filter::{filter_root, write, write_node, Inclusion, TokenFilter, Tree};

/// FetchSourceContext: whether the source is fetched, and the filter
/// applied to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FetchSourceContext {
    pub fetch: bool,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
    /// excludeVectors: whether dense vector values are left out of the
    /// source (None: index.mapping.exclude_source_vectors decides)
    pub exclude_vectors: Option<bool>,
}

impl FetchSourceContext {
    pub fn of(fetch: bool, includes: Vec<String>, excludes: Vec<String>) -> FetchSourceContext {
        FetchSourceContext { fetch, includes, excludes, exclude_vectors: None }
    }

    /// FetchSourceContext.parseFromRestRequest: `_source` (true, false or
    /// includes), `_source_includes`, `_source_excludes`,
    /// `_source_exclude_vectors`; None when none is given.
    pub fn parse_from_rest_request(req: &RestRequest) -> Result<Option<FetchSourceContext>, EsException> {
        let mut fetch: Option<bool> = None;
        let mut includes: Option<Vec<String>> = None;
        let mut excludes: Option<Vec<String>> = None;
        if let Some(s) = req.param("_source") {
            // Booleans.isTrue / isFalse: exactly "true" or "false"
            match s.as_str() {
                "true" => fetch = Some(true),
                "false" => fetch = Some(false),
                _ => includes = Some(split_string_by_comma(&s)),
            }
        }
        if let Some(s) = req.param("_source_includes") {
            includes = Some(split_string_by_comma(&s));
        }
        if let Some(s) = req.param("_source_excludes") {
            excludes = Some(split_string_by_comma(&s));
        }
        let exclude_vectors = req.param_as_opt_bool("_source_exclude_vectors")?;
        if exclude_vectors.is_some() || fetch.is_some() || includes.is_some() || excludes.is_some() {
            let mut ctx = FetchSourceContext::of(fetch.unwrap_or(true), includes.unwrap_or_default(), excludes.unwrap_or_default());
            ctx.exclude_vectors = exclude_vectors;
            return Ok(Some(ctx));
        }
        Ok(None)
    }

    /// FetchSourceContext.fromXContent on the value of a `_source` key: a
    /// boolean, a string or an array of values (the includes), or an object
    /// of `includes` / `excludes` (deprecated `include` / `exclude`: ES adds
    /// a deprecation warning, DIVERGENCES D-0006) and `exclude_vectors`.
    pub fn from_xcontent(node: &Node) -> Result<FetchSourceContext, EsException> {
        FetchSourceContext::from_xcontent_located(node).map_err(|(e, _)| e)
    }

    /// from_xcontent, a failure with the location of the token the parser
    /// was on when it failed (where an ObjectParser wraps it).
    pub fn from_xcontent_located(node: &Node) -> Result<FetchSourceContext, (EsException, (usize, usize))> {
        let at = |token: &Node| (token.line, token.column);
        let unknown_key = |token: &Node, field: &str| {
            (EsException::parsing(token.line, token.column, format!("Unknown key for a {} in [{field}].", token.val.token_name())), at(token))
        };
        let mut ctx = FetchSourceContext::of(true, Vec::new(), Vec::new());
        match &node.val {
            JVal::Bool(b) => ctx.fetch = *b,
            JVal::Str(s) => ctx.includes = vec![s.clone()],
            JVal::Arr(items) => {
                ctx.includes = items.iter().map(|i| text(i).map_err(|e| (e, at(i)))).collect::<Result<_, _>>()?;
            }
            JVal::Obj(entries) => {
                for (field, value) in entries {
                    let includes = field == "includes" || field == "include";
                    let excludes = field == "excludes" || field == "exclude";
                    match &value.val {
                        JVal::Arr(items) if includes || excludes => {
                            // parseStringArray: strings only
                            let mut list = Vec::with_capacity(items.len());
                            for item in items {
                                match &item.val {
                                    JVal::Str(s) => list.push(s.clone()),
                                    _ => return Err(unknown_key(item, field)),
                                }
                            }
                            if includes {
                                ctx.includes = list;
                            } else {
                                ctx.excludes = list;
                            }
                        }
                        JVal::Str(s) if includes => ctx.includes = vec![s.clone()],
                        JVal::Str(s) if excludes => ctx.excludes = vec![s.clone()],
                        // booleanValue on a string: Booleans.parseBoolean
                        JVal::Str(s) if field == "exclude_vectors" => {
                            if s != "true" && s != "false" {
                                return Err((
                                    EsException::illegal_argument(format!("Failed to parse value [{s}] as only [true] or [false] are allowed.")),
                                    at(value),
                                ));
                            }
                            ctx.exclude_vectors = Some(s == "true");
                        }
                        JVal::Bool(b) if field == "exclude_vectors" => ctx.exclude_vectors = Some(*b),
                        _ => return Err(unknown_key(value, field)),
                    }
                }
            }
            other => {
                return Err((
                    EsException::parsing(
                        node.line,
                        node.column,
                        format!(
                            "Expected one of [VALUE_BOOLEAN, VALUE_STRING, START_ARRAY, START_OBJECT] but found [{}]",
                            other.token_name()
                        ),
                    ),
                    at(node),
                ))
            }
        }
        Ok(ctx)
    }

    /// FetchSourceContext.filter, which is null where has_filter is false
    /// (an empty filter here, which leaves a source as it is).
    pub fn filter(&self) -> SourceFilter {
        SourceFilter::new(&self.includes, &self.excludes)
    }

    /// FetchSourceContext.hasFilter
    pub fn has_filter(&self) -> bool {
        !self.includes.is_empty() || !self.excludes.is_empty()
    }
}

/// XContentParser.text: a scalar's text (a number as written, a boolean
/// as true / false); anything else is refused.
fn text(node: &Node) -> Result<String, EsException> {
    match &node.val {
        JVal::Str(s) => Ok(s.clone()),
        JVal::Num { raw, .. } => Ok(raw.clone()),
        JVal::Bool(b) => Ok(b.to_string()),
        other => Err(EsException::illegal_argument(format!(
            "Expected text at {} but found {}",
            node.location(),
            other.token_name()
        ))),
    }
}

/// The source a get returns (ShardGetService.innerGetFetch): None when it
/// is not fetched, else the stored source through the context's filter. A
/// source led by a comment is refused (see detected_as_json).
pub fn fetched_source(source: &[u8], fetch: Option<&FetchSourceContext>) -> Result<Option<Vec<u8>>, EsException> {
    match fetch {
        Some(f) if !f.fetch => Ok(None),
        _ if !detected_as_json(source) => Err(undetected_source()),
        None => Ok(Some(source.to_vec())),
        Some(f) => f.filter().filter_bytes(source).map(Some),
    }
}

/// XContentFactory.xContentType on a stored JSON source (no other content
/// type is stored here): `{` first, or, as the last chance for JSON, an
/// optional UTF-8 BOM, bytes Character.isWhitespace accepts, then `{`. A
/// document led by a comment is indexed and stored as sent, but its source
/// is not detected as any content type, and ES fails wherever it renders or
/// filters it.
pub fn detected_as_json(source: &[u8]) -> bool {
    let body = source.strip_prefix(b"\xEF\xBB\xBF".as_slice()).filter(|_| source.len() > 3).unwrap_or(source);
    let java_whitespace = |b: u8| matches!(b, b'\t' | b'\n' | 0x0B | 0x0C | b'\r' | 0x1C..=0x1F | b' ');
    source.first() == Some(&b'{') || body.iter().find(|&&b| !java_whitespace(b)) == Some(&b'{')
}

/// What ES's raw rendering of an undetected source fails with
/// (XContentHelper.writeRawField, via CompressorFactory.compressor), status
/// 500.
pub fn not_x_content() -> EsException {
    let mut e = EsException::java(
        "not_x_content_exception",
        "Compressor detection can only be called on some xcontent bytes or compressed xcontent bytes",
    );
    e.status = 500;
    e
}

/// The other paths over an undetected source (filtering it, get_source,
/// mget), where ES fails with a NullPointerException or by closing the
/// connection: refused explicitly here.
pub fn undetected_source() -> EsException {
    EsException::not_supported("returning or filtering a _source that does not start with an object (a leading comment) is not supported yet")
}

/// SourceFilter
#[derive(Clone, Debug)]
pub struct SourceFilter {
    includes: Vec<String>,
    excludes: Vec<String>,
    can_filter_bytes: bool,
    empty: bool,
}

impl SourceFilter {
    pub fn new(includes: &[String], excludes: &[String]) -> SourceFilter {
        let includes = expand_filters(includes);
        let excludes = expand_filters(excludes);
        let excludes_have_wildcard = excludes.iter().any(|f| f.contains('*'));
        let has_backslash_before_dot = includes.iter().chain(excludes.iter()).any(|f| f.contains("\\."));
        SourceFilter {
            can_filter_bytes: !excludes_have_wildcard && !has_backslash_before_dot,
            empty: includes.is_empty() && excludes.is_empty(),
            includes,
            excludes,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.empty
    }

    /// SourceFilter.excludesAll: an exclude of exactly `*`, which the fetch
    /// phase answers with an empty source without filtering (so without
    /// compiling the other patterns).
    pub fn excludes_all(&self) -> bool {
        self.excludes.iter().any(|e| e == "*")
    }

    /// SourceFilter.isExplicitlyIncluded: an include pattern matches the
    /// path (none when there are no includes).
    pub fn is_explicitly_included(&self, path: &str) -> bool {
        if self.includes.is_empty() {
            return false;
        }
        let include = Automaton::compile(&self.includes, Automaton::any());
        include.is_accept(&include.step_key(&include.start(), path))
    }

    /// SourceFilter.isPathFiltered: whether the filter drops the path (an
    /// object's path is kept while an include pattern can still match
    /// below it).
    pub fn is_path_filtered(&self, path: &str, is_object: bool) -> bool {
        let included = if self.includes.is_empty() {
            true
        } else {
            let include = Automaton::compile(&self.includes, Automaton::any());
            let state = include.step_key(&include.start(), path);
            state.is_some() && (is_object || include.is_accept(&state))
        };
        if !self.excludes.is_empty() {
            let exclude = Automaton::compile(&self.excludes, Automaton::empty());
            if exclude.is_accept(&exclude.step_key(&exclude.start(), path)) {
                return true;
            }
        }
        !included
    }

    /// Source.filter on a source read as bytes: filterBytes.
    pub fn filter_bytes(&self, source: &[u8]) -> Result<Vec<u8>, EsException> {
        if self.empty {
            return Ok(source.to_vec());
        }
        let root = parse(source).map_err(|_| EsException::not_supported("filtering a _source that is not JSON is not supported yet"))?;
        if !matches!(root.val, JVal::Obj(_)) {
            return Err(EsException::not_supported("filtering a _source that is not a JSON object is not supported yet"));
        }
        if !self.can_filter_bytes {
            return Ok(filter_map_root(&root, &self.includes, &self.excludes).into_bytes());
        }
        let include_paths = FilterPath::compile(&self.includes)?;
        let exclude_paths = FilterPath::compile(&self.excludes)?;
        let mut tree = Some(Tree::Whole(&root));
        if let (Some(paths), Some(t)) = (&exclude_paths, &tree) {
            tree = filter_root(t, &FilterPathBasedFilter::new(paths.iter().collect(), false, true));
        }
        if let (Some(paths), Some(t)) = (&include_paths, &tree) {
            tree = filter_root(t, &FilterPathBasedFilter::new(paths.iter().collect(), true, true));
        }
        let mut out = String::new();
        match tree {
            // the filtered parser had no token: Source.empty
            None => out.push_str("{}"),
            Some(t) => write(&t, &mut out),
        }
        Ok(out.into_bytes())
    }

    /// Source.filter on a source held as a map (Source.fromMap): filterMap,
    /// over the map's JSON as XContentBuilder wrote it (so in the map's
    /// iteration order).
    pub fn filter_map_bytes(&self, source: &[u8]) -> Result<Vec<u8>, EsException> {
        if self.empty {
            return Ok(source.to_vec());
        }
        let root = parse(source).map_err(|_| EsException::not_supported("filtering a _source that is not JSON is not supported yet"))?;
        if !matches!(root.val, JVal::Obj(_)) {
            return Err(EsException::not_supported("filtering a _source that is not a JSON object is not supported yet"));
        }
        Ok(filter_map_root(&root, &self.includes, &self.excludes).into_bytes())
    }
}

/// SourceFilter.filterMap: XContentMapValues.filter over the root object.
fn filter_map_root(root: &Node, includes: &[String], excludes: &[String]) -> String {
    let match_all = Automaton::any();
    let include = Automaton::compile(includes, Automaton::any());
    let exclude = Automaton::compile(excludes, Automaton::empty());
    let JVal::Obj(fields) = &root.val else { unreachable!("checked by the caller") };
    let filtered = filter_map(fields, &include, include.start(), &exclude, exclude.start(), &match_all);
    let mut out = String::new();
    write_out(&Out::Map(filtered), &mut out);
    out
}

/// SourceFilter.expandFilters: each filter, then its escaped-dot reading,
/// without repeats.
fn expand_filters(filters: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in filters {
        for g in [f.clone(), normalize_filter(f)] {
            if !out.contains(&g) {
                out.push(g);
            }
        }
    }
    out
}

/// SourceFilter.normalizeFilter: drops a backslash before a dot unless it
/// follows a dot or another backslash or starts the filter.
fn normalize_filter(filter: &str) -> String {
    if !filter.contains("\\.") {
        return filter.to_string();
    }
    let c: Vec<char> = filter.chars().collect();
    let mut out = String::with_capacity(filter.len());
    for i in 0..c.len() {
        if c[i] == '\\' && i > 0 && c[i - 1] != '.' && c[i - 1] != '\\' && i + 1 < c.len() && c[i + 1] == '.' {
            continue;
        }
        out.push(c[i]);
    }
    out
}

// ------------------------------------------------------------- FilterPath

const WILDCARD: &str = "*";
const DOUBLE_WILDCARD: &str = "**";
/// FilterPath.MAX_TREE_DEPTH
const MAX_TREE_DEPTH: usize = 500;

/// FilterPath: one node of the compiled filter tree.
#[derive(Debug)]
pub(crate) struct FilterPath {
    pattern: String,
    is_final: bool,
    terms: HashMap<String, FilterPath>,
    wildcards: Vec<FilterPath>,
    is_double_wildcard: bool,
}

#[derive(Default)]
struct BuildNode {
    children: HashMap<String, BuildNode>,
    is_final: bool,
}

impl FilterPath {
    /// FilterPath.compile: None for no filters; each filter trimmed, empty
    /// ones left out.
    pub(crate) fn compile(filters: &[String]) -> Result<Option<Vec<FilterPath>>, EsException> {
        if filters.is_empty() {
            return Ok(None);
        }
        let mut root = BuildNode::default();
        for f in filters {
            let f = f.trim_matches(|c: char| c <= ' ');
            if !f.is_empty() {
                insert_node(f, &mut root, 0)?;
            }
        }
        Ok(Some(vec![build_path("", root)]))
    }

    /// FilterPath.matches: true when `name` reaches a final node; the nodes
    /// to match the name's children against are added to `next`.
    fn matches<'p>(&'p self, name: &str, next: &mut Vec<&'p FilterPath>, dots: bool) -> bool {
        if dots {
            if let Some(dot) = name.find('.') {
                if dot != 0 && dot != name.len() - 1 {
                    return self.match_field_names_with_dots(name, dot, next);
                }
            }
        }
        if let Some(term) = self.terms.get(name) {
            if term.is_final {
                return true;
            }
            next.push(term);
        }
        for w in &self.wildcards {
            if glob_match(&w.pattern, name) {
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

    fn match_field_names_with_dots<'p>(&'p self, name: &str, dot: usize, next: &mut Vec<&'p FilterPath>) -> bool {
        let (prefix, suffix) = (&name[..dot], &name[dot + 1..]);
        let mut prefix_next = Vec::new();
        if self.matches(prefix, &mut prefix_next, true) {
            return true;
        }
        for f in prefix_next {
            if f.matches(suffix, next, true) {
                return true;
            }
        }
        false
    }
}

/// FilterPathBuilder.insertNode: split at the first dot not escaped by a
/// backslash; a final node is never descended into or replaced by a
/// longer path, and a filter ending at a node makes it final.
fn insert_node(filter: &str, node: &mut BuildNode, depth: usize) -> Result<(), EsException> {
    if depth > MAX_TREE_DEPTH {
        let head: String = filter.encode_utf16().take(100).collect::<Vec<u16>>().iter().map(|&u| char::from_u32(u as u32).unwrap_or('\u{FFFD}')).collect();
        return Err(EsException::illegal_argument(format!("Filter exceeds maximum depth at [{head}]")));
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
            node.children.insert(unescape(filter), BuildNode { children: HashMap::new(), is_final: true });
        }
    }
    Ok(())
}

fn build_path(segment: &str, node: BuildNode) -> FilterPath {
    let mut terms = HashMap::new();
    let mut wildcards = Vec::new();
    for (name, child) in node.children {
        let path = build_path(&name, child);
        if name.contains(WILDCARD) {
            wildcards.push(path);
        } else {
            terms.insert(name, path);
        }
    }
    FilterPath { is_double_wildcard: segment == DOUBLE_WILDCARD, pattern: segment.to_string(), is_final: node.is_final, terms, wildcards }
}

/// FilterPathBasedFilter
pub(crate) struct FilterPathBasedFilter<'p> {
    filters: Vec<&'p FilterPath>,
    inclusive: bool,
    match_field_names_with_dots: bool,
}

impl<'p> FilterPathBasedFilter<'p> {
    pub(crate) fn new(filters: Vec<&'p FilterPath>, inclusive: bool, match_field_names_with_dots: bool) -> Self {
        FilterPathBasedFilter { filters, inclusive, match_field_names_with_dots }
    }
}

impl<'p> TokenFilter for FilterPathBasedFilter<'p> {
    /// includeProperty over evaluate: a match includes (or, excluding,
    /// excludes) the property whole; no match the opposite; a partial
    /// match passes the remaining paths on.
    fn include_property(&self, name: &str) -> Inclusion<Self> {
        let mut next = Vec::new();
        for f in &self.filters {
            if f.matches(name, &mut next, self.match_field_names_with_dots) {
                return if self.inclusive { Inclusion::All } else { Inclusion::Exclude };
            }
        }
        if next.is_empty() {
            return if self.inclusive { Inclusion::Exclude } else { Inclusion::All };
        }
        Inclusion::Sub(FilterPathBasedFilter::new(next, self.inclusive, self.match_field_names_with_dots))
    }

    fn include_scalar(&self) -> bool {
        !self.inclusive
    }

    /// keeps empty arrays and objects of the document when excluding, not
    /// those the filter emptied
    fn include_empty_array(&self, contents_filtered: bool) -> bool {
        !self.inclusive && !contents_filtered
    }

    fn include_empty_object(&self, contents_filtered: bool) -> bool {
        !self.inclusive && !contents_filtered
    }
}

// ------------------------------------------------- XContentMapValues.filter

/// The automaton of compileAutomaton: the union of the simple-match
/// patterns, each followed by nothing or by a dot and anything
/// (makeMatchDotsInFieldNames).
struct Automaton {
    patterns: Vec<Vec<char>>,
    /// Automata.makeEmpty: no string at all
    empty: bool,
}

/// A state: the positions reached in the patterns, and whether a pattern
/// was completed and followed by a dot (after which anything matches).
/// None is the dead state (-1).
#[derive(Clone, Debug)]
struct State {
    positions: Vec<(usize, usize)>,
    tail: bool,
}

impl Automaton {
    /// Automata.makeAnyString
    fn any() -> Automaton {
        Automaton { patterns: vec![vec!['*']], empty: false }
    }

    fn empty() -> Automaton {
        Automaton { patterns: Vec::new(), empty: true }
    }

    /// compileAutomaton: the default for no patterns
    fn compile(patterns: &[String], default: Automaton) -> Automaton {
        if patterns.is_empty() {
            return default;
        }
        Automaton { patterns: patterns.iter().map(|p| p.chars().collect()).collect(), empty: false }
    }

    fn closure(&self, mut positions: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
        let mut i = 0;
        while i < positions.len() {
            let (p, pos) = positions[i];
            if pos < self.patterns[p].len() && self.patterns[p][pos] == '*' && !positions.contains(&(p, pos + 1)) {
                positions.push((p, pos + 1));
            }
            i += 1;
        }
        positions.sort_unstable();
        positions.dedup();
        positions
    }

    fn start(&self) -> Option<State> {
        let positions = if self.empty { Vec::new() } else { self.closure((0..self.patterns.len()).map(|p| (p, 0)).collect()) };
        Some(State { positions, tail: false })
    }

    fn step(&self, state: &Option<State>, c: char) -> Option<State> {
        let s = state.as_ref()?;
        let mut next = Vec::new();
        let mut tail = s.tail;
        for &(p, pos) in &s.positions {
            let pat = &self.patterns[p];
            if pos == pat.len() {
                if c == '.' {
                    tail = true;
                }
            } else if pat[pos] == '*' {
                next.push((p, pos));
            } else if pat[pos] == c {
                next.push((p, pos + 1));
            }
        }
        let positions = self.closure(next);
        if positions.is_empty() && !tail {
            return None;
        }
        Some(State { positions, tail })
    }

    fn step_key(&self, state: &Option<State>, key: &str) -> Option<State> {
        let mut s = state.clone();
        for c in key.chars() {
            if s.is_none() {
                break;
            }
            s = self.step(&s, c);
        }
        s
    }

    fn is_accept(&self, state: &Option<State>) -> bool {
        state.as_ref().is_some_and(|s| s.tail || s.positions.iter().any(|&(p, pos)| pos == self.patterns[p].len()))
    }
}

/// A filtered value: one of the source kept as it is (a LinkedHashMap
/// of the parse, in document order), or a map or list the filter built.
enum Out<'a> {
    Node(&'a Node),
    Map(Vec<(&'a str, Out<'a>)>),
    List(Vec<Out<'a>>),
}

/// XContentMapValues.filter over a map: the members kept, in the order
/// the HashMap holding them iterates.
fn filter_map<'a>(
    map: &'a [(String, Node)],
    include: &Automaton,
    include_start: Option<State>,
    exclude: &Automaton,
    exclude_start: Option<State>,
    match_all: &Automaton,
) -> Vec<(&'a str, Out<'a>)> {
    let mut filtered: Vec<(&'a str, Out<'a>)> = Vec::new();
    for (key, value) in map {
        let include_state = include.step_key(&include_start, key);
        if include_state.is_none() {
            continue;
        }
        let mut exclude_state = exclude.step_key(&exclude_start, key);
        if exclude.is_accept(&exclude_state) {
            continue;
        }
        let included = include.is_accept(&include_state);
        let (sub_include, mut sub_state) = if included {
            if exclude_state.is_none() || exclude.step(&exclude_state, '.').is_none() {
                // the exclude has no chance to match inner properties
                filtered.push((key, Out::Node(value)));
                continue;
            }
            // the object matched: the include matches every inner property
            (match_all, match_all.start())
        } else {
            (include, include_state.clone())
        };
        match &value.val {
            JVal::Obj(fields) => {
                sub_state = sub_include.step(&sub_state, '.');
                if sub_state.is_none() {
                    continue;
                }
                if exclude_state.is_some() {
                    exclude_state = exclude.step(&exclude_state, '.');
                }
                let v = filter_map(fields, sub_include, sub_state, exclude, exclude_state, match_all);
                if included || !v.is_empty() {
                    filtered.push((key, Out::Map(v)));
                }
            }
            JVal::Arr(items) => {
                let v = filter_list(items, sub_include, sub_state, exclude, exclude_state, match_all);
                if included || !v.is_empty() {
                    filtered.push((key, Out::List(v)));
                }
            }
            _ => {
                if included && !exclude.is_accept(&exclude_state) {
                    filtered.push((key, Out::Node(value)));
                }
            }
        }
    }
    // a new HashMap<>() filled in document order
    let keys: Vec<&str> = filtered.iter().map(|(k, _)| *k).collect();
    let order = hash_map_order(&keys);
    let mut slots: Vec<Option<(&'a str, Out<'a>)>> = filtered.into_iter().map(Some).collect();
    order.into_iter().map(|i| slots[i].take().expect("each index once")).collect()
}

/// XContentMapValues.filter over a list
fn filter_list<'a>(
    items: &'a [Node],
    include: &Automaton,
    include_start: Option<State>,
    exclude: &Automaton,
    exclude_start: Option<State>,
    match_all: &Automaton,
) -> Vec<Out<'a>> {
    let mut filtered = Vec::new();
    let is_include = include.is_accept(&include_start);
    for value in items {
        match &value.val {
            JVal::Obj(fields) => {
                let include_state = include.step(&include_start, '.');
                let exclude_state = if exclude_start.is_some() { exclude.step(&exclude_start, '.') } else { None };
                let v = filter_map(fields, include, include_state, exclude, exclude_state, match_all);
                if !v.is_empty() {
                    filtered.push(Out::Map(v));
                }
            }
            JVal::Arr(inner) => {
                let v = filter_list(inner, include, include_start.clone(), exclude, exclude_start.clone(), match_all);
                if !v.is_empty() {
                    filtered.push(Out::List(v));
                }
            }
            // #22557: an array value only when the key it is under is accepted
            _ if is_include => filtered.push(Out::Node(value)),
            _ => {}
        }
    }
    filtered
}

/// XContentBuilder.value(map) over the filtered map.
fn write_out(o: &Out, out: &mut String) {
    match o {
        Out::Node(n) => write_node(n, out),
        Out::Map(members) => {
            out.push('{');
            for (i, (k, v)) in members.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&crate::json::string(k));
                out.push(':');
                write_out(v, out);
            }
            out.push('}');
        }
        Out::List(items) => {
            out.push('[');
            for (i, v) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_out(v, out);
            }
            out.push(']');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(inc: &[&str], exc: &[&str], src: &str) -> String {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        String::from_utf8(SourceFilter::new(&s(inc), &s(exc)).filter_bytes(src.as_bytes()).unwrap()).unwrap()
    }

    #[test]
    fn bytes_filtering() {
        let doc = r#"{"a":{"b":1,"c":{"d":"x"}},"f":[{"g":1,"h":2},{"g":3},5,[{"g":4}],[],{}],"i":{},"r":1e2}"#;
        assert_eq!(f(&["a.b"], &[], doc), r#"{"a":{"b":1}}"#);
        assert_eq!(f(&["f.g"], &[], doc), r#"{"f":[{"g":1},{"g":3},[{"g":4}]]}"#);
        assert_eq!(f(&[], &["f.g"], doc), r#"{"a":{"b":1,"c":{"d":"x"}},"f":[{"h":2},5,[],{}],"i":{},"r":100.0}"#);
        assert_eq!(f(&["**.d"], &[], doc), r#"{"a":{"c":{"d":"x"}}}"#);
        assert_eq!(f(&["nope"], &[], doc), "{}");
        assert_eq!(f(&["a"], &["a"], doc), "{}");
        assert_eq!(f(&[], &[], "  {  }  "), "  {  }  ");
    }

    #[test]
    fn map_filtering_orders_like_a_hash_map() {
        let doc = r#"{"a":{"b":1,"c":{"d":"x","e":[1,2]}},"aa":1,"f":[{"g":1},5,[],{}],"i":{}}"#;
        // a(97) aa(3104): buckets 1 and 0 in a 16-slot table
        assert_eq!(f(&[], &["*.d"], doc), r#"{"aa":1,"a":{"b":1,"c":{"e":[1,2]}},"f":[{"g":1},5],"i":{}}"#);
        assert_eq!(f(&[], &["a.*"], doc), r#"{"aa":1,"a":{},"f":[{"g":1},5,[],{}],"i":{}}"#);
    }

    #[test]
    fn filter_paths() {
        let paths = FilterPath::compile(&["a.b".into(), "x*.y".into(), "**.z".into()]).unwrap().unwrap();
        let mut next = Vec::new();
        // "a" goes on to the node of a.b and to the ** node
        assert!(!paths[0].matches("a", &mut next, true));
        assert_eq!(next.len(), 2);
        assert!(next.iter().any(|n| n.matches("b", &mut Vec::new(), true)));
        assert!(paths[0].matches("a.b", &mut Vec::new(), true));
        let deep = vec!["a."; 502].concat() + "b";
        assert!(FilterPath::compile(&[deep]).is_err());
    }
}
