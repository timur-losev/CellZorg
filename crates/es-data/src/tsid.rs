// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/routing/TsidBuilder.java
//   server/src/main/java/org/elasticsearch/cluster/routing/XContentParserTsidFunnel.java
//   server/src/main/java/org/elasticsearch/cluster/routing/IndexRouting.java
//     (ExtractFromSource: its parser configuration; ForIndexDimensions.buildTsid, hashSource, hash)
//   server/src/main/java/org/elasticsearch/common/hash/BufferedMurmur3Hasher.java (addString, addLong,
//     addLongs)
//   server/src/main/java/org/elasticsearch/common/hash/MurmurHash3.java (hashLongToH1)
//   server/src/main/java/org/elasticsearch/index/IndexVersions.java (TSID_CREATED_DURING_ROUTING,
//     TSID_SINGLE_PREFIX_BYTE)
//
// The _tsid of a document in a time_series index whose dimensions are
// listed in index.dimensions (the backing indices of time_series data
// streams). The coordinating node builds it while it routes the document:
// each dimension value of the source, read through an include filter of
// those paths, is hashed with its path; the sorted hashes hash into the
// tsid, whose Murmur3 x86 hash is the routing hash. The data node uses the
// same tsid for _tsid and the _id.
//
// JVM artifacts not carried over: the reusable hasher and its 128-byte
// buffer (its flushes stream the same bytes, so hashing them at once gives
// the same hash) and the coordinating node handing the tsid to the data
// node on the request (the data node builds it again from the source, as
// Elasticsearch does when it replays a translog operation: same bytes).
// Not ported: the snapshot-only feature flag tsid_layout_single_prefix_byte
// (off in release builds, so indices created between its two index
// versions keep the multi-byte prefix layout).

use std::cmp::Ordering;

use crate::json::{JVal, Node};
use crate::source_filter::{FilterError, FilterPath, FilterPathBasedFilter};
use crate::time_series::murmur3_x64_128;
use crate::token_filter::{filter_root, Inclusion, TokenFilter, Tree};

/// IndexVersions.TSID_CREATED_DURING_ROUTING: from this index version on,
/// a time_series index with index.dimensions builds its tsid while routing
/// (IndexRouting.ForIndexDimensions).
pub const TSID_CREATED_DURING_ROUTING: i32 = 9_037_000;
/// IndexVersions.TSID_SINGLE_PREFIX_BYTE
const TSID_SINGLE_PREFIX_BYTE: i32 = 9_091_000;

/// TsidBuilder.MAX_TSID_VALUE_SIMILARITY_FIELDS
const MAX_TSID_VALUE_SIMILARITY_FIELDS: usize = 4;
const OTEL_METRIC_FIELD: &str = "_metric_names_hash";
const PROMETHEUS_LABEL_FIELD: &str = "labels.__name__";

const LONG_VALUE_TAG: u64 = 1;
const DOUBLE_VALUE_TAG: u64 = 2;
const BOOLEAN_VALUE_TAG: u64 = 3;

/// MurmurHash3.Hash128
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hash128 {
    h1: u64,
    h2: u64,
}

fn hash_bytes(bytes: &[u8]) -> Hash128 {
    let (h1, h2) = murmur3_x64_128(bytes, 0);
    Hash128 { h1, h2 }
}

/// TsidBuilder.Dimension: ordered by path (String.compareTo: UTF-16 code
/// units), then by insertion, so an array's values keep their source order.
#[derive(Clone, Debug)]
struct Dimension {
    path: String,
    path_hash: Hash128,
    value_hash: Hash128,
    insertion_order: usize,
}

fn java_string_cmp(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

impl Dimension {
    fn cmp(&self, o: &Dimension) -> Ordering {
        java_string_cmp(&self.path, &o.path).then(self.insertion_order.cmp(&o.insertion_order))
    }
}

/// TsidBuilder
#[derive(Clone, Debug, Default)]
pub struct TsidBuilder {
    dimensions: Vec<Dimension>,
}

/// The little-endian bytes of `words`, as BufferedMurmur3Hasher.addLong(s)
/// lays them out.
fn le_words(words: impl IntoIterator<Item = u64>) -> Vec<u8> {
    words.into_iter().flat_map(u64::to_le_bytes).collect()
}

/// TsidBuilder.similarityByte(h1, h2, scratch): MurmurHash3.hashLongToH1 of
/// h1 ^ h2, its low byte.
fn similarity_byte(value: Hash128) -> u8 {
    hash_bytes(&(value.h1 ^ value.h2).to_le_bytes()).h1 as u8
}

/// TsidBuilder.writeHash128: h2, then h1, little-endian.
fn write_hash128(hash: Hash128, out: &mut Vec<u8>) {
    out.extend_from_slice(&hash.h2.to_le_bytes());
    out.extend_from_slice(&hash.h1.to_le_bytes());
}

impl TsidBuilder {
    fn add_dimension(&mut self, path: &str, value_hash: Hash128) {
        let path_hash = hash_bytes(path.as_bytes());
        let insertion_order = self.dimensions.len();
        self.dimensions.push(Dimension { path: path.to_string(), path_hash, value_hash, insertion_order });
    }

    /// addIntDimension, addLongDimension
    pub fn add_long(&mut self, path: &str, value: i64) {
        self.add_dimension(path, Hash128 { h1: LONG_VALUE_TAG, h2: value as u64 });
    }

    /// addDoubleDimension (Double.doubleToLongBits: NaN is canonical)
    pub fn add_double(&mut self, path: &str, value: f64) {
        let bits = if value.is_nan() { 0x7ff8_0000_0000_0000 } else { value.to_bits() };
        self.add_dimension(path, Hash128 { h1: DOUBLE_VALUE_TAG, h2: bits });
    }

    pub fn add_boolean(&mut self, path: &str, value: bool) {
        self.add_dimension(path, Hash128 { h1: BOOLEAN_VALUE_TAG, h2: value as u64 });
    }

    /// addStringDimension over UTF-8 bytes
    pub fn add_string(&mut self, path: &str, utf8: &[u8]) {
        self.add_dimension(path, hash_bytes(utf8));
    }

    pub fn len(&self) -> usize {
        self.dimensions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.dimensions.is_empty()
    }

    fn sort(&mut self) {
        self.dimensions.sort_by(Dimension::cmp);
    }

    /// The hash of every dimension's path and value hashes, in order.
    fn full_hash(&self) -> Hash128 {
        hash_bytes(&le_words(
            self.dimensions.iter().flat_map(|d| [d.path_hash.h1, d.path_hash.h2, d.value_hash.h1, d.value_hash.h2]),
        ))
    }

    /// The similarity hash of the dimension names (duplicates included).
    fn name_similarity_byte(&self) -> u8 {
        hash_bytes(&le_words(self.dimensions.iter().map(|d| d.path_hash.h1 ^ d.path_hash.h2))).h1 as u8
    }

    /// buildTsid: the layout the index version takes; None without
    /// dimensions (throwIfNoDimensions: "Dimensions are empty").
    pub fn build_tsid(mut self, index_version: i32) -> Option<Vec<u8>> {
        if self.dimensions.is_empty() {
            return None;
        }
        self.sort();
        Some(if index_version >= TSID_SINGLE_PREFIX_BYTE {
            self.single_byte_prefix_tsid()
        } else {
            self.multi_byte_prefix_tsid()
        })
    }

    /// buildMultiBytePrefixTsid: a name similarity byte, a value similarity
    /// byte for each of the first four paths (an array's first value),
    /// then the 16-byte hash of everything.
    fn multi_byte_prefix_tsid(&self) -> Vec<u8> {
        let number_of_values = MAX_TSID_VALUE_SIMILARITY_FIELDS.min(self.dimensions.len());
        let mut out = vec![self.name_similarity_byte()];
        let mut previous: Option<&str> = None;
        for dim in &self.dimensions {
            if out.len() >= number_of_values + 1 {
                break;
            }
            if previous == Some(dim.path.as_str()) {
                continue;
            }
            out.push(similarity_byte(dim.value_hash));
            previous = Some(&dim.path);
        }
        write_hash128(self.full_hash(), &mut out);
        out
    }

    /// buildSingleBytePrefixTsid: the 16-byte hash of everything, its first
    /// byte replaced by the similarity byte of the OpenTelemetry metric
    /// names hash, else of the Prometheus metric name, else of the names.
    fn single_byte_prefix_tsid(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16);
        write_hash128(self.full_hash(), &mut out);
        out[0] = self.single_byte_prefix();
        out
    }

    fn find_dimension(&self, name: &str) -> Option<&Dimension> {
        for dim in &self.dimensions {
            match java_string_cmp(&dim.path, name) {
                Ordering::Greater => return None,
                Ordering::Equal => return Some(dim),
                Ordering::Less => {}
            }
        }
        None
    }

    fn single_byte_prefix(&self) -> u8 {
        if let Some(d) = self.find_dimension(OTEL_METRIC_FIELD) {
            return similarity_byte(d.value_hash);
        }
        if let Some(d) = self.find_dimension(PROMETHEUS_LABEL_FIELD) {
            return similarity_byte(d.value_hash);
        }
        self.name_similarity_byte()
    }
}

/// The ways building a tsid from a source fails (ForIndexDimensions
/// .buildTsid). The coordinating node words them as Elasticsearch does.
#[derive(Debug, Clone, PartialEq)]
pub enum TsidError {
    /// XContentParserTsidFunnel.add: the filtered source has no token
    /// ("Error extracting tsid: source didn't contain any dimension fields")
    NoDimensionFields,
    /// TsidBuilder.throwIfNoDimensions ("Dimensions are empty"): only nulls
    Empty,
    /// a ParsingException of the funnel, wrapped as "Error extracting tsid:
    /// <message>": an array element that is an object or an array, at the
    /// location of the element's first token the filter keeps
    NotAValue { token: &'static str, line: usize, column: usize },
    /// the dimension paths do not compile as a filter
    Filter(FilterError),
    /// a source that is not a JSON object yet keeps dimension values
    NotAnObject,
}

impl TsidError {
    /// The message of the funnel's ParsingException
    pub fn parsing_message(token: &str) -> String {
        format!("Failed to parse object: expecting value token but found [{token}]")
    }
}

/// IndexRouting.ForIndexDimensions.buildTsid over a parsed JSON source: its
/// fields filtered by the index's dimension paths (field names with dots
/// match as paths), each string, number and boolean left added under its
/// dotted path.
pub fn build_tsid(root: &Node, dimensions: &[String], index_version: i32) -> Result<Vec<u8>, TsidError> {
    // withFiltering(null, includePaths, null, true)
    let Some(paths) = FilterPath::compile(dimensions).map_err(TsidError::Filter)? else {
        return Err(TsidError::NoDimensionFields);
    };
    let filter = FilterPathBasedFilter::new(paths.iter().collect(), true, true);
    if filter_root(&Tree::Whole(root), &filter).is_none() {
        return Err(TsidError::NoDimensionFields);
    }
    let mut builder = TsidBuilder::default();
    match root.val {
        JVal::Obj(_) => filter_object(None, root, &filter, &mut builder)?,
        _ => return Err(TsidError::NotAnObject),
    }
    builder.build_tsid(index_version).ok_or(TsidError::Empty)
}

/// IndexRouting.ExtractFromSource.hash: the routing hash of a tsid.
pub fn routing_hash(tsid: &[u8]) -> i32 {
    core_codec_lucene::string_helper::murmurhash3_x86_32(tsid, 0)
}

fn sub_path(path: Option<&str>, name: &str) -> String {
    match path {
        Some(p) => format!("{p}.{name}"),
        None => name.to_string(),
    }
}

/// extractObject over an object the filter reads through.
fn filter_object<F: TokenFilter>(path: Option<&str>, node: &Node, f: &F, b: &mut TsidBuilder) -> Result<(), TsidError> {
    let JVal::Obj(entries) = &node.val else {
        return filter_value(path, node, f, b);
    };
    for (name, value) in entries {
        match f.include_property(name) {
            Inclusion::Exclude => {}
            Inclusion::All => extract_item(&sub_path(path, name), value, b)?,
            Inclusion::Sub(g) => filter_value(Some(&sub_path(path, name)), value, &g, b)?,
        }
    }
    Ok(())
}

/// A value under a filter: an object is read through it; an array's
/// elements are, an object or array the filter keeps something of being an
/// element extractArray refuses; a scalar the filter keeps is added.
fn filter_value<F: TokenFilter>(path: Option<&str>, node: &Node, f: &F, b: &mut TsidBuilder) -> Result<(), TsidError> {
    match &node.val {
        JVal::Obj(_) => filter_object(path, node, f, b),
        JVal::Arr(items) => {
            for item in items {
                match item.val {
                    JVal::Obj(_) | JVal::Arr(_) => {
                        if let Some((line, column)) = first_included(item, f) {
                            return Err(not_a_value(item, line, column));
                        }
                    }
                    _ => filter_value(path, item, f, b)?,
                }
            }
            Ok(())
        }
        _ => {
            if f.include_scalar() {
                extract_item(path.unwrap_or_default(), node, b)?;
            }
            Ok(())
        }
    }
}

/// XContentParserTsidFunnel.extractItem over a value included whole.
fn extract_item(path: &str, node: &Node, b: &mut TsidBuilder) -> Result<(), TsidError> {
    match &node.val {
        JVal::Obj(entries) => {
            for (name, value) in entries {
                extract_item(&sub_path(Some(path), name), value, b)?;
            }
        }
        // extractArray: expectValueToken
        JVal::Arr(items) => {
            for value in items {
                if matches!(value.val, JVal::Obj(_) | JVal::Arr(_)) {
                    return Err(not_a_value(value, value.line, value.column));
                }
                extract_item(path, value, b)?;
            }
        }
        JVal::Str(s) => b.add_string(path, s.as_bytes()),
        JVal::Num { raw, is_int } => add_number(b, path, raw, *is_int),
        JVal::Bool(v) => b.add_boolean(path, *v),
        JVal::Null => {}
    }
    Ok(())
}

/// The number types a JSON parser reports: an integer is INT or LONG when
/// it fits, else BIG_INTEGER (added as its text); anything with a fraction
/// or an exponent is a DOUBLE.
fn add_number(b: &mut TsidBuilder, path: &str, raw: &str, is_int: bool) {
    if is_int {
        match raw.parse::<i64>() {
            Ok(v) => b.add_long(path, v),
            Err(_) => b.add_string(path, raw.as_bytes()),
        }
    } else {
        b.add_double(path, raw.parse::<f64>().unwrap_or(f64::NAN));
    }
}

/// The location of the first token of `node` a filter includes.
fn first_included<F: TokenFilter>(node: &Node, f: &F) -> Option<(usize, usize)> {
    match &node.val {
        JVal::Obj(entries) => entries.iter().find_map(|(name, value)| match f.include_property(name) {
            Inclusion::Exclude => None,
            Inclusion::All => Some(value.key.unwrap_or((value.line, value.column))),
            Inclusion::Sub(g) => first_included(value, &g),
        }),
        JVal::Arr(items) => items.iter().find_map(|item| first_included(item, f)),
        _ => f.include_scalar().then_some((node.line, node.column)),
    }
}

fn not_a_value(node: &Node, line: usize, column: usize) -> TsidError {
    let token = if matches!(node.val, JVal::Obj(_)) { "START_OBJECT" } else { "START_ARRAY" };
    TsidError::NotAValue { token, line, column }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    fn tsid(src: &str, dims: &[&str]) -> Result<Vec<u8>, TsidError> {
        build_tsid(&crate::json::parse(src.as_bytes()).unwrap(), &paths(dims), 9_127_000)
    }

    #[test]
    fn layouts() {
        let mut b = TsidBuilder::default();
        b.add_string("a", b"x");
        b.add_long("b", 7);
        let single = b.clone().build_tsid(TSID_SINGLE_PREFIX_BYTE).unwrap();
        assert_eq!(single.len(), 16);
        let multi = b.clone().build_tsid(TSID_CREATED_DURING_ROUTING).unwrap();
        // a name byte, a value byte per path, the full hash
        assert_eq!(multi.len(), 1 + 2 + 16);
        assert_eq!(single[1..], multi[4..]);
        // an array's values add one similarity byte
        let mut arr = TsidBuilder::default();
        arr.add_string("a", b"x");
        arr.add_string("a", b"y");
        assert_eq!(arr.build_tsid(TSID_CREATED_DURING_ROUTING).unwrap().len(), 1 + 1 + 16);
        assert!(TsidBuilder::default().build_tsid(TSID_SINGLE_PREFIX_BYTE).is_none());
    }

    #[test]
    fn order_and_types_of_the_source() {
        // the order of the source does not matter, the order of an array does
        assert_eq!(tsid(r#"{"a": "x", "b": 1}"#, &["a", "b"]), tsid(r#"{"b": 1, "a": "x"}"#, &["a", "b"]));
        assert_ne!(tsid(r#"{"a": ["x", "y"]}"#, &["a"]), tsid(r#"{"a": ["y", "x"]}"#, &["a"]));
        // a number is typed: 1 and "1" and 1.0 differ
        assert_ne!(tsid(r#"{"a": 1}"#, &["a"]), tsid(r#"{"a": "1"}"#, &["a"]));
        assert_ne!(tsid(r#"{"a": 1}"#, &["a"]), tsid(r#"{"a": 1.0}"#, &["a"]));
        // dotted names match as paths, objects are walked
        assert_eq!(tsid(r#"{"m.x": "v", "t": 1}"#, &["m.*"]), tsid(r#"{"m": {"x": "v"}}"#, &["m.*"]));
        // a big integer is its text
        assert_eq!(tsid(r#"{"a": 99999999999999999999}"#, &["a"]), tsid(r#"{"a": "99999999999999999999"}"#, &["a"]));
    }

    #[test]
    fn tsids_and_routing_hashes_as_an_elasticsearch_node() {
        // a 9.6.0 node's backing index of a time_series data stream
        // (index.dimensions [attrs.*, b, n, host], version 9127000): the
        // synthetic ids of four documents spell out their tsid and routing
        // hash
        let dims = ["attrs.*", "b", "n", "host"];
        for (src, id) in [
            (r#"{"@timestamp":"2026-12-25T15:44:06.000Z","host":"h1","n":5,"b":true,"attrs":{"x":"1","y":["p","q"]},"v":1.5}"#, "v195LHUfKNgA_TjtKjheMn___l1SIFaPZ8WfuQ"),
            (r#"{"@timestamp":"2026-12-25T15:44:06.000Z","host":"h2","labels.__name__":"zz"}"#, "rlXfHXStdZ-oTeulvYpv6n___l1SIFaPT9RVAQ"),
            (r#"{"@timestamp":"2026-12-25T15:44:06.000Z","attrs.z":"only"}"#, "5nnVLyPYfltbvK1N6FucFn___l1SIFaPG1mofw"),
            (r#"{"@timestamp":"2026-12-25T15:44:06.000Z","n":99999999999,"host":["a","b","c","d","e"],"attrs":{"q":1,"r":2,"s":3}}"#, "_ecoYRy20478fpS7CuQlbn___l1SIFaPLtyIlw"),
        ] {
            let (es_tsid, _, es_hash) = crate::time_series::split_synthetic_uid(&es_codec::uid::encode_id(id)).unwrap();
            let ours = tsid(src, &dims).unwrap();
            assert_eq!(ours, es_tsid, "{src}");
            assert_eq!(routing_hash(&ours), es_hash, "{src}");
        }
    }

    #[test]
    fn failures() {
        assert_eq!(tsid(r#"{"other": 1}"#, &["a"]), Err(TsidError::NoDimensionFields));
        assert_eq!(tsid(r#"{}"#, &["a"]), Err(TsidError::NoDimensionFields));
        assert_eq!(tsid(r#"{"a": null}"#, &["a"]), Err(TsidError::Empty));
        assert!(matches!(tsid(r#"{"a": [{"b": 1}]}"#, &["a"]), Err(TsidError::NotAValue { token: "START_OBJECT", .. })));
        assert!(matches!(tsid(r#"{"a": [[1]]}"#, &["a"]), Err(TsidError::NotAValue { token: "START_ARRAY", .. })));
    }
}
