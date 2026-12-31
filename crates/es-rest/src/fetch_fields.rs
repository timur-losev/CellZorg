// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/mapper/AbstractScriptFieldType.java (valueFetcher: the doc
//     values of the script, docValueFormat)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (valueFetcher: SourceValueFetcher.toString; fielddataBuilder: the
//     synthetic source fallback copies a script reads)
//   index/mapper/{TextFieldMapper,KeywordFieldMapper}.java (fielddataBuilder
//     under synthetic source: stored values, the keyword delegate)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//     (valueFetcher: adjustSourceValue, null_value)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
//     (valueFetcher: a DocValueFetcher)
//   index/mapper/{FieldTypeLookup,PassThroughFieldSource}.java (the pass-through aliases)
//   search/fetch/subphase/{FetchFieldsPhase,FieldFetcher,FieldAndFormat,UnmappedFieldFetcher}.java
// and modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/
//   {RankFeatureFieldMapper,RankFeaturesFieldMapper,RankFeatureMetaFieldMapper}.java (valueFetcher)
//   index/mapper/NestedValueFetcher.java, search/NestedUtils.java (partitionByChildren),
//   index/mapper/NestedLookup.java (getImmediateChildMappers)
//   search/builder/SearchSourceBuilder.java (the `fields` key)
//   index/mapper/{ValueFetcher,SourceValueFetcher,DocValueFetcher,StoredValueFetcher}.java
//   index/mapper/{Keyword,Text,Number,Date,Boolean,Ip,Binary}FieldMapper.java (valueFetcher)
//   index/mapper/{AbstractGeometryFieldMapper,AbstractPointGeometryFieldMapper,GeoPointFieldMapper}.java
//     (valueFetcher, Parser.fetchFromSource, PointParser), common/geo/{GeoFormatterFactory,
//     GeometryFormatterFactory,GeoJson}.java; (from the repository root) libs/geo/src/main/java/
//     org/elasticsearch/geometry/utils/{WellKnownText,WellKnownBinary}.java (a point's formats)
//   index/mapper/Mapper.java (IgnoreAbove), common/Numbers.java (toLong), core/Booleans.java
//   index/mapper/vectors/{DenseVectorFieldMapper,DenseVectorSourceValueFetcher}.java
//   index/mapper/{Id,Index,Ignored,Version,Source,SeqNo,FieldNames,NestedPath}FieldMapper.java
//   index/mapper/{TimeSeriesIdFieldMapper,TimeSeriesRoutingHashFieldMapper}.java (valueFetcher,
//     docValueFormat)
//   index/mapper/FieldTypeLookup.java (getMatchingFieldNames, sourcePaths)
//   common/xcontent/support/XContentMapValues.java (extractValue, extractRawValues)
//   common/document/DocumentField.java, search/SearchHit.java (fields, ignored_field_values)
//   common/time/{DateFormatters,EpochTime}.java (the printers of the named formats served)
//   index/mapper/vectors/SparseVectorFieldMapper.java (valueFetcher: SourceValueFetcher.identity)
//   index/mapper/UnsearchableFieldType.java (valueFetcher)
//
// The `fields` option of a search: each requested name or pattern resolves
// against the index's mapping to fields, each read through its type's
// value fetcher — from the hit's _source (the loaded source, vectors put
// back), parsed the way the type parses document values; values that do not
// parse are the field's ignored values. Patterns with include_unmapped also
// collect source values no mapped field holds. The fields come out in the
// order of the HashMap the hit holds them in.
//
// Not served, each an explicit error: geo_point fields, metadata fields
// other than _id, _index, _ignored and _version (and _routing, which is
// rendered with the hit's metadata), date formats that need what
// es-data's java.time lacks (named time zones, locales other than ROOT and
// ENGLISH), and the fields of read-only indices served from a directory
// (they have no mapping). The mapping model has no alias or runtime fields.
//
// The fields of a nested object come grouped under its path: one map per
// nested object of the hit's source, holding the values of the requested
// fields the object has (NestedValueFetcher, nested objects within nested
// objects grouped again).
//
// JVM artifacts not carried over: the per-segment setNextReader plumbing
// and StoredFieldsSpec; the hit's doc values are read with its segment.

use core_codec_lucene::java_hash::hash_map_order;
use std::borrow::Cow;

use es_data::date::{DateFormatter, DateParseError, FormatError};
use es_data::java_time::Locale;
use es_data::json::{string, JVal, Node as JNode};
use es_data::mapping::dense_vector::ElementType;
use es_data::mapping::{FieldMapping, FloatType, LeafKind, Mapper, Mapping, NumberType, ObjectMapping, METADATA_FIELDS};
use es_index::errors::EsException;
use es_index::glob::{glob_match, is_match_all_pattern, is_simple_match_pattern};

use crate::aliases::{unknown_field, xcp};
use crate::update::{write_value, Value};

const PARSER_NAME: &str = "fetch_field_and_format";
const DECLARED: &[&str] = &["field", "format", "include_unmapped"];

/// One entry of the `fields` option.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldAndFormat {
    pub field: String,
    pub format: Option<String>,
    pub include_unmapped: Option<bool>,
}

/// SearchSourceBuilder.parseXContent's `fields` key: an array whose
/// entries are FieldAndFormat.fromXContent (a value is the field name,
/// anything else goes through the object parser).
pub(crate) fn parse_fields(v: &JNode) -> Result<Vec<FieldAndFormat>, EsException> {
    parse_field_list("fields", v)
}

/// An array of FieldAndFormat entries under `key` (`fields`,
/// `docvalue_fields`).
pub(crate) fn parse_field_list(key: &str, v: &JNode) -> Result<Vec<FieldAndFormat>, EsException> {
    let JVal::Arr(items) = &v.val else {
        return Err(EsException::parsing(v.line, v.column, format!("Unknown key for a {} in [{key}].", v.val.token_name())));
    };
    let expected = |loc: (usize, usize), token: &str| {
        xcp(loc, format!("[{PARSER_NAME}] Expected START_OBJECT but was: {token}"))
    };
    let mut out = Vec::with_capacity(items.len());
    let mut i = 0;
    while i < items.len() {
        let item = &items[i];
        match &item.val {
            JVal::Str(_) | JVal::Num { .. } | JVal::Bool(_) => out.push(FieldAndFormat {
                field: item.val.text().expect("a value token"),
                format: None,
                include_unmapped: None,
            }),
            JVal::Obj(_) => out.push(parse_object(item)?),
            // ObjectParser.parse steps past a current token that does not
            // start an object: the next token must, and is parsed as the
            // entry
            JVal::Null => match items.get(i + 1) {
                Some(next) if matches!(next.val, JVal::Obj(_)) => {
                    out.push(parse_object(next)?);
                    i += 1;
                }
                Some(next) => return Err(expected((next.line, next.column), next.val.token_name())),
                None => return Err(expected(v.end, "END_ARRAY")),
            },
            JVal::Arr(inner) => match inner.first() {
                Some(first) if matches!(first.val, JVal::Obj(_)) => {
                    return Err(EsException::not_supported(format!("an array nested in the [{key}] array is not supported yet")))
                }
                Some(first) => return Err(expected((first.line, first.column), first.val.token_name())),
                None => return Err(expected(item.end, "END_ARRAY")),
            },
        }
        i += 1;
    }
    Ok(out)
}

/// FieldAndFormat's ConstructingObjectParser: `field` (a string, required),
/// `format` (a string or null), `include_unmapped` (a boolean).
fn parse_object(node: &JNode) -> Result<FieldAndFormat, EsException> {
    let JVal::Obj(entries) = &node.val else { unreachable!("an object") };
    let (mut field, mut format, mut include_unmapped) = (None, None, None);
    for (name, v) in entries {
        let at = (v.line, v.column);
        let unsupported = || xcp(at, format!("[{PARSER_NAME}] {name} doesn't support values of type: {}", v.val.token_name()));
        match name.as_str() {
            "field" => match &v.val {
                JVal::Str(s) => field = Some(s.clone()),
                _ => return Err(unsupported()),
            },
            "format" => match &v.val {
                JVal::Str(s) => format = Some(s.clone()),
                JVal::Null => format = None,
                _ => return Err(unsupported()),
            },
            "include_unmapped" => match &v.val {
                JVal::Bool(b) => include_unmapped = Some(*b),
                // XContentParser.booleanValue: Booleans.parseBoolean
                JVal::Str(s) if s == "true" || s == "false" => include_unmapped = Some(s == "true"),
                JVal::Str(s) => {
                    return Err(xcp(at, format!("[{PARSER_NAME}] failed to parse field [{name}]")).with_cause(
                        EsException::illegal_argument(format!("Failed to parse value [{s}] as only [true] or [false] are allowed.")),
                    ))
                }
                _ => return Err(unsupported()),
            },
            _ => return Err(xcp(v.key.unwrap_or(at), unknown_field(PARSER_NAME, name, DECLARED))),
        }
    }
    let field = field.ok_or_else(|| EsException::illegal_argument("Required [field]"))?;
    Ok(FieldAndFormat { field, format, include_unmapped })
}

/// A value a fetcher returns, as XContentBuilder writes it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Fetched {
    Str(String),
    /// an Integer, Long, Short or Byte
    Long(i64),
    Float(f32),
    Double(f64),
    Bool(bool),
    /// a value of the source as it is (an unmapped or binary field, an
    /// ignored value)
    Source(Value),
    /// one nested object's fields (NestedValueFetcher's HashMap of field
    /// name below the nested path to values), in HashMap order
    Nested(Vec<(String, Vec<Fetched>)>),
    /// a lookup of a lookup runtime field (DocumentField's lookupFields),
    /// which the search resolves once its hits are fetched
    /// (lookup_fields.rs)
    Lookup(std::sync::Arc<crate::lookup_fields::LookupField>),
}

/// A field of a hit: its values and its ignored values (DocumentField).
#[derive(Clone, Debug)]
pub(crate) struct DocumentField {
    pub(crate) name: String,
    pub(crate) values: Vec<Fetched>,
    pub(crate) ignored: Vec<Value>,
}

/// The doc-value and stored data of a hit some fetchers read.
pub(crate) struct HitData<'a> {
    pub(crate) id: &'a str,
    /// the _ignored values of the doc (sorted set doc values)
    pub(crate) ignored: &'a [String],
    /// the _version doc value
    pub(crate) version: Option<i64>,
    /// the _tsid and _ts_routing_hash doc values (sorted doc values)
    pub(crate) tsid: Option<&'a [u8]>,
    pub(crate) routing_hash: Option<&'a [u8]>,
    /// the values of the runtime fields the fetcher reads, computed for
    /// the doc
    pub(crate) runtime: &'a [(String, crate::runtime_fields::Emitted)],
    /// the doc values of the fields the fetcher reads through a
    /// DocValueFetcher (FieldFetcher::doc_values), by field name
    pub(crate) doc_values: &'a [DocumentField],
}

/// How a source value of one field type is parsed.
#[derive(Debug)]
enum SourceParse {
    /// SourceValueFetcher.toString (text)
    ToString,
    /// SourceValueFetcher.identity (binary)
    Identity,
    /// KeywordFieldType: toString, then ignore_above, then the normalizer
    /// (applyIgnoreAboveAndNormalizer)
    Keyword { ignore_above: Option<usize>, normalizer: Option<std::sync::Arc<es_data::analysis::NamedAnalyzer>> },
    /// NumberType.parse(value, coerce) of the integer types ("" is the
    /// null value)
    Integer { ty: NumberType, coerce: bool, null_value: Option<i64> },
    /// NumberType.parse of the floating-point types; "" is the null value
    /// (the second field: NumberFieldType's, None for a rank_feature)
    Floating(FloatType, Option<f64>),
    /// ScaledFloatFieldType.sourceValueFetcher: objectToDouble ("" the
    /// null value), then adjustSourceValue with the scaling factor
    Scaled { factor: f64, null_value: Option<f64> },
    /// DateFieldType: parsed with the field's formatter, printed by
    /// `printer` (the field's, or the requested format with its locale)
    /// a date printed by the printer, or (no printer) the parsed long a
    /// script reads (DateFieldType's script source fetcher)
    Date { field: &'static DateFormatter, printer: Option<Cow<'static, DateFormatter>>, resolution: es_data::date::Resolution },
    Boolean,
    Ip,
    /// RootFlattenedFieldType.valueFetcher: a non-empty map without the
    /// values ignore_above ignores, a string unless ignored
    FlattenedRoot { ignore_above: Option<usize> },
    /// RangeFieldType.valueFetcher: each bound of a map through
    /// RangeType.parseValue (a date with the field's formatter) and
    /// formatValue (a date by `printer`, at UTC), into a HashMap; anything
    /// else read as a CIDR and printed back
    Range { ty: es_data::range::RangeType, coerce: bool, field: &'static DateFormatter, printer: Cow<'static, DateFormatter> },
}

#[derive(Debug)]
enum ValueFetcher {
    /// SourceValueFetcher: the values at each source path, in turn
    Source { paths: Vec<String>, null_value: Option<Value>, parse: SourceParse },
    /// DenseVectorSourceValueFetcher: one vector, from the field's own
    /// path before a copy_to source's (the others ignored values)
    Vector { field: String, paths: Vec<String>, element: ElementType, dims: usize, binary: bool },
    /// CompletionFieldType's ArraySourceValueFetcher: the source value as
    /// read, a list's elements one by one, at each source path in turn
    RawArray { paths: Vec<String> },
    /// ValueFetcher.EMPTY
    Empty,
    /// AbstractScriptFieldType.valueFetcher: a DocValueFetcher over the
    /// script's values (sorted as doc values), a date's in its format;
    /// GeoPointScriptFieldType.valueFetcher: the script's points in the
    /// order emitted, in the geometry format
    /// `emitted`: a mapped field's index-time script (FieldValues
    /// .valueFetcher) shows the values in the order its script emits them
    Runtime { name: String, date: Option<DateFormatter>, geo: Option<GeoFormat>, emitted: bool },
    /// StoredValueFetcher(_id)
    Id,
    /// IndexFieldType: the index name
    Index(String),
    /// DocValueFetcher(_ignored)
    Ignored,
    /// DocValueFetcher(_version)
    Version,
    /// DocValueFetcher(_tsid), DocValueFormat.TIME_SERIES_ID
    Tsid,
    /// DocValueFetcher(_ts_routing_hash), Uid.decodeId
    RoutingHash,
    /// NestedValueFetcher: the fields of a nested object's scope, read
    /// from each of its objects in the source
    Nested { path: String, fetcher: Box<FieldFetcher> },
    /// DocValueFetcher over a mapped field's doc values
    /// (TokenCountFieldType), read for the hit's own doc: DocValueFormat
    /// .RAW, or the Decimal format of the requested pattern
    DocValues { field: String, decimal: Option<&'static es_data::java_text::DecimalFormat> },
    /// LookupRuntimeFieldType's LookupFieldValueFetcher: a lookup for each
    /// value of the input field (its own fetcher); none outside the hits
    /// of a search, which alone resolves them (SearchHit.hasLookupFields
    /// reads the top-level hits only)
    Lookup { params: std::sync::Arc<es_data::mapping::runtime::LookupParams>, input: Box<FieldFetcher>, resolve: bool },
    /// AbstractGeometryFieldType's ArraySourceValueFetcher for geo_point:
    /// each source value read by the field's point parser, formatted
    GeoPoint { paths: Vec<String>, parser: GeoPointParser, format: GeoFormat },
}

/// GeoPointFieldMapper.GeoPointParser's settings, as the mapper built it.
#[derive(Debug, Clone)]
struct GeoPointParser {
    /// the mapper's leaf name, which its messages name
    leaf: String,
    null_value: Option<es_data::geo::GeoPoint>,
    ignore_z_value: bool,
    ignore_malformed: bool,
    /// a position metric's parser takes one value
    allow_multiple_values: bool,
}

/// GeometryFormatterFactory's formats.
#[derive(Debug, Clone, Copy)]
enum GeoFormat {
    GeoJson,
    Wkt,
    Wkb,
}

/// FieldFetcher: the requested fields of one index, with their fetchers.
#[derive(Debug)]
pub(crate) struct FieldFetcher {
    /// fieldContexts, sorted by field name (a name resolved twice keeps its
    /// first place and its last fetcher, as LinkedHashMap.put does)
    contexts: Vec<(String, ValueFetcher)>,
    unmapped: UnmappedFetcher,
    /// the doc-value fields the DocValues fetchers read, nested scopes'
    /// included (on the top-level fetcher only)
    doc_values: Option<crate::fetch_doc_fields::DocFieldsPlan>,
}

/// A failure building a fetcher: IllegalArgumentException("error fetching
/// [field] which matched [pattern]: message").
fn fetch_error(field: &str, pattern: Option<&str>, message: impl std::fmt::Display) -> EsException {
    let matched = pattern.map(|p| format!(" which matched [{p}]")).unwrap_or_default();
    EsException::illegal_argument(format!("error fetching [{field}]{matched}: {message}"))
}

/// The mapped fields, with the source path each reads (a multi-field
/// reads its parent's, a flattened field's mapped sub-field its own), in
/// mapping order.
pub(crate) fn mapped_fields(mapping: &Mapping) -> Vec<(&FieldMapping, &str)> {
    fn walk<'m>(o: &'m ObjectMapping, out: &mut Vec<(&'m FieldMapping, &'m str)>) {
        for m in o.properties.values() {
            match m {
                Mapper::Leaf(f) => {
                    out.push((f, f.full_path.as_str()));
                    for sub in &f.multi_fields {
                        out.push((sub, f.full_path.as_str()));
                    }
                    if let LeafKind::Flattened(fl) = &f.kind {
                        out.extend(fl.properties.iter().map(|sub| (sub, sub.full_path.as_str())));
                    }
                    // a join field's parent id fields
                    if let LeafKind::Join(j) = &f.kind {
                        out.extend(j.parent_ids.iter().map(|sub| (sub, sub.full_path.as_str())));
                    }
                    // a percolator field's internal fields
                    if let LeafKind::Percolator(p) = &f.kind {
                        out.extend(p.fields.iter().map(|sub| (sub, sub.full_path.as_str())));
                    }
                }
                Mapper::Object(child) => walk(child, out),
                Mapper::Alias(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(&mapping.root, &mut out);
    out
}

/// FieldTypeLookup.sourcePaths of a field reading `resolved` (itself, or
/// a multi-field's parent): the field and the fields copying to it, or
/// just the field when nothing copies to it. Elasticsearch keeps them in
/// a Set.copyOf, whose order is salted per JVM start: here the field
/// comes first, then its sources in mapping order (DIVERGENCES D-0057).
pub(crate) fn source_paths(mapping: &Mapping, resolved: &str) -> Vec<String> {
    let mut paths = vec![resolved.to_string()];
    for (fm, _) in mapped_fields(mapping) {
        if fm.copy_to.iter().any(|t| t == resolved) && !paths.contains(&fm.full_path) {
            paths.push(fm.full_path.clone());
        }
    }
    paths
}

impl FieldFetcher {
    /// FetchFieldsPhase.getProcessor's field fetcher, then
    /// FieldFetcher.create: stored metadata fields other than _id and
    /// _source are left to the hit's metadata; each pattern resolves to
    /// the mapped fields it matches (metadata fields only by their exact
    /// name), sorted by name, each with its type's fetcher.
    pub(crate) fn create(
        mapping: &Mapping,
        index: &str,
        fields: &[FieldAndFormat],
        runtime: &std::collections::BTreeMap<String, std::sync::Arc<crate::runtime_fields::RuntimeFieldType>>,
        lookup: &std::collections::BTreeMap<String, std::sync::Arc<es_data::mapping::runtime::LookupParams>>,
        resolve_lookups: bool,
    ) -> Result<FieldFetcher, EsException> {
        // a runtime field shadows the mapped field of its name
        let mapped: Vec<(&FieldMapping, &str)> = mapped_fields(mapping)
            .into_iter()
            .filter(|(fm, _)| !runtime.contains_key(&fm.full_path) && !lookup.contains_key(&fm.full_path))
            .collect();
        // LookupRuntimeFieldType.valueFetcher: the input field's own
        // fetcher (an unmapped input refused)
        let lookup_fetcher = |name: &str, params: &std::sync::Arc<es_data::mapping::runtime::LookupParams>| -> Result<Resolved, EsException> {
            let input = FieldAndFormat { field: params.input_field.clone(), format: None, include_unmapped: None };
            let fetcher = FieldFetcher::create(mapping, index, std::slice::from_ref(&input), runtime, lookup, false)?;
            match fetcher.contexts.as_slice() {
                [] => Err(EsException::new(
                    "query_shard_exception",
                    format!("No field mapping can be found for the field with name [{}]", params.input_field),
                    400,
                )),
                [(_, ValueFetcher::Nested { .. })] => Err(EsException::not_supported(format!(
                    "a lookup field [{name}] whose input field [{}] is inside a nested object is not supported yet",
                    params.input_field
                ))),
                _ => Ok(Resolved::Lookup(params.clone(), Box::new(fetcher))),
            }
        };
        // FieldTypeLookup's aliases (field aliases, pass-through aliases):
        // fetched as their fields, named as asked
        let aliases: Vec<(String, &FieldMapping, &str)> = mapping
            .field_type_aliases()
            .into_iter()
            .filter_map(|(alias, target)| {
                mapped.iter().find(|(fm, _)| fm.full_path == target.full_path).map(|&(fm, path)| (alias, fm, path))
            })
            .collect();
        // field aliases of metadata fields: no metadata fields themselves
        // (by name), so wildcards match them
        let metadata_aliases: Vec<(String, String)> =
            mapping.field_type_alias_paths().into_iter().filter(|(_, target)| mapping.is_metadata_mapper(target)).collect();
        // _tsid and _ts_routing_hash are field types of time_series
        // indices only (elsewhere unmapped names)
        let time_series = mapping.time_series.is_some();
        let mut unmapped_patterns: Vec<String> = Vec::new();
        // (field, matching pattern, format, fetcher source)
        let mut resolved: Vec<(String, Option<String>, Option<String>, Resolved)> = Vec::new();
        for f in fields {
            let pattern = f.field.as_str();
            let is_metadata = METADATA_FIELDS.contains(&pattern)
                && (time_series
                    || (pattern != es_data::document::TSID_FIELD && pattern != es_data::document::TS_ROUTING_HASH_FIELD));
            // FetchFieldsPhase: stored metadata fields (_routing,
            // _ignored_source) go to the metadata fetcher
            if matches!(pattern, "_routing" | "_ignored_source") {
                continue;
            }
            // ... and so does mapper-size's stored _size
            if pattern == es_data::mapping::size::NAME && mapping.is_metadata_mapper(pattern) {
                continue;
            }
            if f.include_unmapped == Some(true) {
                unmapped_patterns.push(f.field.clone());
            }
            if is_metadata {
                resolved.push((f.field.clone(), None, f.format.clone(), Resolved::Metadata(f.field.clone())));
            } else if is_simple_match_pattern(pattern) {
                let all = is_match_all_pattern(pattern);
                for &(fm, source_path) in &mapped {
                    if all || glob_match(pattern, &fm.full_path) {
                        resolved.push((fm.full_path.clone(), Some(f.field.clone()), f.format.clone(), Resolved::Mapped(fm, source_path)));
                    }
                }
                for (alias, fm, source_path) in &aliases {
                    if all || glob_match(pattern, alias) {
                        resolved.push((alias.clone(), Some(f.field.clone()), f.format.clone(), Resolved::Mapped(fm, source_path)));
                    }
                }
                for (alias, target) in &metadata_aliases {
                    if all || glob_match(pattern, alias) {
                        resolved.push((alias.clone(), Some(f.field.clone()), f.format.clone(), Resolved::Metadata(target.clone())));
                    }
                }
                for (name, rt) in runtime {
                    if all || glob_match(pattern, name) {
                        resolved.push((name.clone(), Some(f.field.clone()), f.format.clone(), Resolved::Runtime(rt.clone())));
                    }
                }
                for (name, params) in lookup {
                    if all || glob_match(pattern, name) {
                        resolved.push((name.clone(), Some(f.field.clone()), f.format.clone(), lookup_fetcher(name, params)?));
                    }
                }
            } else if let Some(rt) = runtime.get(pattern) {
                resolved.push((pattern.to_string(), None, f.format.clone(), Resolved::Runtime(rt.clone())));
            } else if let Some(params) = lookup.get(pattern) {
                resolved.push((pattern.to_string(), None, f.format.clone(), lookup_fetcher(pattern, params)?));
            } else if let Some(&(fm, source_path)) = mapped.iter().find(|(fm, _)| fm.full_path == pattern) {
                resolved.push((fm.full_path.clone(), None, f.format.clone(), Resolved::Mapped(fm, source_path)));
            } else if let Some((alias, fm, source_path)) = aliases.iter().find(|(alias, _, _)| alias == pattern) {
                resolved.push((alias.clone(), None, f.format.clone(), Resolved::Mapped(fm, source_path)));
            } else if let Some((alias, target)) = metadata_aliases.iter().find(|(alias, _)| alias == pattern) {
                resolved.push((alias.clone(), None, f.format.clone(), Resolved::Metadata(target.clone())));
            } else if let Some((root, key)) = mapping.flattened_child(pattern) {
                // a concrete name only: wildcards match mapped fields
                let path = format!("{}.{key}", root.full_path);
                resolved.push((pattern.to_string(), None, f.format.clone(), Resolved::Keyed(path)));
            }
        }
        // a stable sort: names resolved twice keep the request's order
        resolved.sort_by(|a, b| a.0.cmp(&b.0));
        let mut contexts = Self::contexts(mapping, index, "", resolved, &unmapped_patterns)?;
        for (_, f) in contexts.iter_mut() {
            if let ValueFetcher::Lookup { resolve, .. } = f {
                *resolve = resolve_lookups;
            }
        }
        let mapped_names: Vec<String> = contexts.iter().map(|(n, _)| n.clone()).collect();
        let mut dv_fields: Vec<String> = Vec::new();
        doc_value_fields(&contexts, &mut dv_fields);
        let doc_values = crate::fetch_doc_fields::DocFieldsPlan::for_fields(mapping, index, &dv_fields)?;
        let unmapped = UnmappedFetcher::new(mapped_names, &immediate_children(mapping, ""), &unmapped_patterns);
        Ok(FieldFetcher { contexts, unmapped, doc_values })
    }

    /// The doc-value fields the fetcher reads for each hit (their columns
    /// loaded per leaf, their values passed in HitData::doc_values).
    pub(crate) fn doc_values(&self) -> Option<&crate::fetch_doc_fields::DocFieldsPlan> {
        self.doc_values.as_ref()
    }

    /// buildFieldContexts: the fetchers of the resolved fields (sorted by
    /// name) of one nested scope ("" for the root): the scope's own fields
    /// directly, those of each immediate child nested object under one
    /// NestedValueFetcher (partitionByChildren; the scopes in the order of
    /// its HashMap, a scope's fields in name order). A child with no
    /// requested field gets one too when `unmapped` (the include_unmapped
    /// patterns) is not empty, its unmapped fields collected within it.
    fn contexts(
        mapping: &Mapping,
        index: &str,
        scope: &str,
        resolved: Vec<(String, Option<String>, Option<String>, Resolved)>,
        unmapped: &[String],
    ) -> Result<Vec<(String, ValueFetcher)>, EsException> {
        let children = immediate_children(mapping, scope);
        let mut groups: Vec<(String, Vec<(String, Option<String>, Option<String>, Resolved)>)> =
            std::iter::once(scope.to_string()).chain(children.iter().cloned()).map(|s| (s, Vec::new())).collect();
        for r in resolved {
            let at = children.iter().position(|c| r.0.starts_with(&format!("{c}."))).map_or(0, |i| i + 1);
            groups[at].1.push(r);
        }
        let order: Vec<usize> = if children.is_empty() {
            vec![0]
        } else {
            let keys: Vec<&str> = groups.iter().map(|(s, _)| s.as_str()).collect();
            hash_map_order(&keys)
        };
        let mut slots: Vec<Option<(String, Vec<_>)>> = groups.into_iter().map(Some).collect();
        let mut contexts: Vec<(String, ValueFetcher)> = Vec::new();
        for i in order {
            let (group_scope, fields) = slots[i].take().expect("each scope once");
            if i == 0 {
                Self::own_contexts(mapping, index, fields, &mut contexts)?;
            } else if !unmapped.is_empty() || !fields.is_empty() {
                if let Some((name, ..)) = fields.iter().find(|r| matches!(r.3, Resolved::Lookup(..))) {
                    return Err(EsException::not_supported(format!(
                        "fetching the lookup field [{name}] inside the nested object [{group_scope}] is not supported yet"
                    )));
                }
                let nested = Self::contexts(mapping, index, &group_scope, fields, unmapped)?;
                let names: Vec<String> = nested.iter().map(|(n, _)| n.clone()).collect();
                let unmapped = UnmappedFetcher::new(names, &immediate_children(mapping, &group_scope), unmapped);
                let fetcher = FieldFetcher { contexts: nested, unmapped, doc_values: None };
                contexts.push((group_scope.clone(), ValueFetcher::Nested { path: group_scope, fetcher: Box::new(fetcher) }));
            }
        }
        Ok(contexts)
    }

    /// The fetchers of a scope's own fields.
    fn own_contexts(
        mapping: &Mapping,
        index: &str,
        resolved: Vec<(String, Option<String>, Option<String>, Resolved)>,
        contexts: &mut Vec<(String, ValueFetcher)>,
    ) -> Result<(), EsException> {
        for (field, pattern, format, source) in resolved {
            let fetcher = match source {
                // UnsearchableFieldType.valueFetcher (SeqNoFieldMapper.UNSEARCHABLE)
                Resolved::Metadata(m) if m == "_seq_no" && mapping.seq_no_disabled => {
                    return Err(fetch_error(
                        &field,
                        pattern.as_deref(),
                        "Cannot fetch values for field [_seq_no]: _seq_no cannot be queried when [index.disable_sequence_numbers] is [true]",
                    ))
                }
                Resolved::Metadata(m) => metadata_fetcher(&m, format.as_deref(), index)?,
                // KeyedFlattenedFieldType.valueFetcher:
                // SourceValueFetcher.identity(root.key)
                Resolved::Keyed(path) => match format {
                    Some(_) => {
                        return Err(fetch_error(&field, None, format!("Field [{field}] of type [flattened] doesn't support formats.")))
                    }
                    None => ValueFetcher::Source { paths: vec![path], null_value: None, parse: SourceParse::Identity },
                },
                Resolved::Runtime(rt) => runtime_fetcher(&rt, pattern.as_deref(), format.as_deref())?,
                // MappedFieldType.valueFetcher's format check is the
                // type's own: LookupRuntimeFieldType ignores the format
                Resolved::Lookup(params, input) => ValueFetcher::Lookup { params, input, resolve: false },
                Resolved::Mapped(fm, source_path) => {
                    value_fetcher(fm, mapping, source_path, format.as_deref()).map_err(|e| match e {
                        BuildError::Invalid(message) => fetch_error(&field, pattern.as_deref(), message),
                        BuildError::NotSupported(reason) => EsException::not_supported(reason),
                    })?
                }
            };
            match contexts.iter_mut().find(|(name, _)| *name == field) {
                Some(entry) => entry.1 = fetcher,
                None => contexts.push((field, fetcher)),
            }
        }
        Ok(())
    }

    /// One mapped field's own value fetcher (MappedFieldType.valueFetcher),
    /// as the highlighter loads a field's values: a field inside a nested
    /// object reads every value along its path, without the nested
    /// grouping of the fields option.
    pub(crate) fn single(mapping: &Mapping, fm: &FieldMapping, source_path: &str) -> Result<FieldFetcher, EsException> {
        let fetcher = value_fetcher(fm, mapping, source_path, None).map_err(|e| match e {
            BuildError::Invalid(message) => fetch_error(&fm.full_path, None, message),
            BuildError::NotSupported(reason) => EsException::not_supported(reason),
        })?;
        // a DocValues fetcher reads nothing here (the highlighter passes no
        // doc values)
        Ok(FieldFetcher {
            contexts: vec![(fm.full_path.clone(), fetcher)],
            unmapped: UnmappedFetcher::new(vec![fm.full_path.clone()], &[], &[]),
            doc_values: None,
        })
    }

    /// A runtime field's own value fetcher (AbstractScriptFieldType
    /// .valueFetcher), as the highlighter loads its values: the script's
    /// values, sorted as doc values.
    pub(crate) fn runtime(name: &str) -> FieldFetcher {
        FieldFetcher {
            contexts: vec![(name.to_string(), ValueFetcher::Runtime { name: name.to_string(), date: None, geo: None, emitted: false })],
            unmapped: UnmappedFetcher::new(vec![name.to_string()], &[], &[]),
            doc_values: None,
        }
    }

    /// The fetch reads the hit's source as a map (Source.source()): a
    /// mapped field read from the source (every one but the metadata
    /// fields and ValueFetcher.EMPTY), or an include_unmapped pattern.
    /// FetchSourcePhase then filters that map (SourceFilter.filterMap,
    /// keys in HashMap order) instead of the bytes.
    pub(crate) fn reads_source(&self) -> bool {
        self.contexts.iter().any(|(_, f)| {
            matches!(
                f,
                ValueFetcher::Source { .. }
                    | ValueFetcher::Vector { .. }
                    | ValueFetcher::RawArray { .. }
                    | ValueFetcher::Nested { .. }
                    | ValueFetcher::Runtime { .. }
            )
        })
            || !self.unmapped.wildcards.is_empty()
            || !self.unmapped.concrete.is_empty()
    }

    /// The runtime fields the fetcher reads (the hit's `runtime` values).
    pub(crate) fn runtime_fields(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for (_, f) in &self.contexts {
            match f {
                ValueFetcher::Runtime { name, .. } if !out.contains(&name.as_str()) => out.push(name.as_str()),
                ValueFetcher::Lookup { input, resolve: true, .. } => {
                    for name in input.runtime_fields() {
                        if !out.contains(&name) {
                            out.push(name);
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// The lookup runtime fields whose lookups the hits carry
    pub(crate) fn lookup_fields(&self) -> Vec<&str> {
        self.contexts
            .iter()
            .filter_map(|(name, f)| matches!(f, ValueFetcher::Lookup { resolve: true, .. }).then_some(name.as_str()))
            .collect()
    }

    /// The hit reads its _version doc value.
    pub(crate) fn needs_version(&self) -> bool {
        self.contexts.iter().any(|(_, f)| matches!(f, ValueFetcher::Version))
    }

    /// The hit reads its _tsid and _ts_routing_hash doc values.
    pub(crate) fn needs_time_series(&self) -> bool {
        self.contexts.iter().any(|(_, f)| matches!(f, ValueFetcher::Tsid | ValueFetcher::RoutingHash))
    }

    /// FieldFetcher.fetch: the fields with values or ignored values, in
    /// the order of the HashMap it fills (in field order, then the
    /// unmapped fields); fetch_doc_fields::hit_fields orders them as the
    /// hit holds them. `source`: the hit's loaded source as a map.
    pub(crate) fn fetch(&self, source: &Value, hit: &HitData) -> Result<Vec<DocumentField>, EsException> {
        let mut fields: Vec<DocumentField> = Vec::new();
        for (name, fetcher) in &self.contexts {
            let mut ignored: Vec<Value> = Vec::new();
            let values = fetcher.fetch_values(source, hit, &mut ignored)?;
            if !values.is_empty() || !ignored.is_empty() {
                fields.push(DocumentField { name: name.clone(), values, ignored });
            }
        }
        self.unmapped.collect(&mut fields, source);
        let keys: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
        let order = hash_map_order(&keys);
        let mut slots: Vec<Option<DocumentField>> = fields.into_iter().map(Some).collect();
        Ok(order.into_iter().map(|i| slots[i].take().expect("each field once")).collect())
    }
}

/// NestedLookup.getImmediateChildMappers: the nested objects directly
/// below a nested scope ("" for the root), sorted.
fn immediate_children(mapping: &Mapping, scope: &str) -> Vec<String> {
    let mut children: Vec<String> =
        mapping.nested_paths().into_iter().filter(|p| mapping.nested_parent(p).unwrap_or("") == scope).collect();
    children.sort();
    children
}

/// What a resolved name is fetched from.
enum Resolved<'m> {
    /// a metadata field, by its name (an alias's field when the alias is
    /// asked for)
    Metadata(String),
    Mapped(&'m FieldMapping, &'m str),
    /// a runtime field (AbstractScriptFieldType.valueFetcher)
    Runtime(std::sync::Arc<crate::runtime_fields::RuntimeFieldType>),
    /// a lookup runtime field, with its input field's fetcher
    Lookup(std::sync::Arc<es_data::mapping::runtime::LookupParams>, Box<FieldFetcher>),
    /// a key of a flattened field (KeyedFlattenedFieldType), with the
    /// source path it reads (the key under the root field's name, the
    /// alias's field for a key under a field alias)
    Keyed(String),
}

/// Why a mapped field's fetcher cannot be built.
pub(crate) enum BuildError {
    /// an IllegalArgumentException of valueFetcher (wrapped by FieldFetcher)
    Invalid(String),
    NotSupported(String),
}

/// The fetcher of a metadata field requested by its name.
fn metadata_fetcher(field: &str, format: Option<&str>, index: &str) -> Result<ValueFetcher, EsException> {
    let no_custom_format = |ty: &str| match format {
        Some(_) => Err(fetch_error(field, None, format!("Field [{field}] of type [{ty}] does not support custom formats"))),
        None => Ok(()),
    };
    match field {
        "_id" => Ok(ValueFetcher::Id),
        "_index" => Ok(ValueFetcher::Index(index.to_string())),
        "_ignored" => no_custom_format("_ignored").map(|_| ValueFetcher::Ignored),
        "_version" => no_custom_format("_version").map(|_| ValueFetcher::Version),
        // TimeSeriesIdFieldType.docValueFormat refuses any format;
        // TimeSeriesRoutingHashFieldType's ignores it
        "_tsid" => match format {
            Some(_) => Err(fetch_error(field, None, "Field [_tsid] of type [_tsid] doesn't support formats.")),
            None => Ok(ValueFetcher::Tsid),
        },
        "_ts_routing_hash" => Ok(ValueFetcher::RoutingHash),
        "_source" | "_seq_no" | "_field_names" | "_nested_path" | "_feature" => {
            Err(fetch_error(field, None, format!("Cannot fetch values for internal field [{field}].")))
        }
        _ => Err(EsException::not_supported(format!(
            "fetching the metadata field [{field}] through the [fields] option is not supported yet"
        ))),
    }
}

/// What a script's field API reads of a field without doc values: the
/// SourceValueFetcher*IndexFieldData its type's fielddataBuilder gives a
/// script (FielddataOperation.SCRIPT), the source values parsed as the
/// type's source value fetcher parses them (its null value for a null,
/// ignore_above and the normalizer for a keyword, the scaling of a
/// scaled_float, a value that does not parse left out). Their order is
/// the reader's: unsorted here.
#[derive(Debug, Clone)]
pub(crate) struct ScriptSource(std::sync::Arc<ValueFetcher>);

impl PartialEq for ScriptSource {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl ScriptSource {
    /// The field's values in a document's source.
    pub(crate) fn values(&self, source: &Value) -> Result<Vec<Fetched>, EsException> {
        let hit = HitData { id: "", ignored: &[], version: None, tsid: None, routing_hash: None, runtime: &[], doc_values: &[] };
        self.0.fetch_values(source, &hit, &mut Vec::new())
    }
}

/// The source fallback of a field without doc values whose type reads
/// its values from the source in scripts (the numbers, scaled_float,
/// boolean, keyword, text, match_only_text and dates served here); None
/// for any other.
pub(crate) fn script_source(fm: &FieldMapping, mapping: &Mapping) -> Option<ScriptSource> {
    if let LeafKind::Date { formatter, resolution, .. } = &fm.kind {
        // DateFieldType.sourceValueFetcher: each value parsed (a number
        // printed first), the parsed null value for a null
        let null_value = fm.echo.null_value_text.clone().map(Value::Str);
        let parse = SourceParse::Date { field: formatter, printer: None, resolution: *resolution };
        let paths = source_paths(mapping, &fm.full_path);
        return Some(ScriptSource(std::sync::Arc::new(ValueFetcher::Source { paths, null_value, parse })));
    }
    match fm.kind {
        // GeoPointFieldType: the points as GeoJSON, whose coordinates
        // SourceValueFetcherMultiGeoPointDocValues reads
        LeafKind::Number { .. }
        | LeafKind::FloatingPoint { .. }
        | LeafKind::ScaledFloat(_)
        | LeafKind::Boolean { .. }
        | LeafKind::Keyword { .. }
        | LeafKind::Text { .. }
        | LeafKind::MatchOnlyText
        | LeafKind::GeoPoint { .. } => {
            value_fetcher(fm, mapping, &fm.full_path, None).ok().map(|f| ScriptSource(std::sync::Arc::new(f)))
        }
        _ => None,
    }
}

/// What a script's field API reads of a field without doc values in an
/// index with synthetic source, where no _source is stored
/// (fielddataBuilder for FielddataOperation.SCRIPT)
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SyntheticRead {
    /// StoredFieldSortedBinaryIndexFieldData: a stored field's values,
    /// sorted, duplicates kept; `keyword` when a keyword field's factory
    /// (KeywordDocValuesField) serves them
    Stored { field: String, keyword: bool },
    /// a text field's synthetic source delegate's doc values
    /// (KeywordFieldType.fieldDataFromDocValues)
    DocValues(String),
    /// BytesBinaryIndexFieldData over a match_only_text field's fallback
    /// copies
    Binary(String),
    /// StoredFieldSortedBinaryIndexFieldData over a match_only_text field's
    /// fallback copies (stored UTF-8 bytes)
    Fallback(String),
    /// the field type's refusal: (exception type, reason)
    Refused(&'static str, String),
}

/// The SyntheticRead of a keyword, text or match_only_text field without
/// doc values in an index with synthetic source; None for any other.
pub(crate) fn synthetic_read(fm: &FieldMapping, mapping: &Mapping) -> Option<SyntheticRead> {
    if mapping.source.mode != es_data::mapping::SourceMode::Synthetic || fm.doc_values {
        return None;
    }
    let name = &fm.full_path;
    Some(match &fm.kind {
        // KeywordFieldType.fielddataBuilder
        LeafKind::Keyword { .. } if fm.store => SyntheticRead::Stored { field: name.clone(), keyword: true },
        LeafKind::Keyword { .. } => SyntheticRead::Refused(
            "illegal_state_exception",
            format!("keyword field [{name}] is only supported in synthetic _source index if it creates doc values or stored fields"),
        ),
        // TextFieldType.fielddataBuilder: the stored values, else the
        // synthetic source delegate's field data
        LeafKind::Text { .. } if fm.store => SyntheticRead::Stored { field: name.clone(), keyword: false },
        LeafKind::Text { .. } => match es_data::synthetic::text_delegate(fm) {
            Some(kwd) if kwd.doc_values => SyntheticRead::DocValues(kwd.full_path.clone()),
            Some(kwd) => SyntheticRead::Stored { field: kwd.full_path.clone(), keyword: true },
            None => SyntheticRead::Refused(
                "illegal_argument_exception",
                format!(
                    "fetching values from a text field [{name}] is not supported because synthetic _source is enabled and we don't have a way to load the fields"
                ),
            ),
        },
        // MatchOnlyTextFieldType.fielddataBuilder: the fallback copies, in
        // binary doc values in the newer indices
        LeafKind::MatchOnlyText => {
            let field = format!("{name}{}", es_data::synthetic::FALLBACK_SUFFIX);
            match fm.echo.ignored_binary {
                true => SyntheticRead::Binary(field),
                false => SyntheticRead::Fallback(field),
            }
        }
        _ => return None,
    })
}

/// MappedFieldType.valueFetcher(context, format) of a mapped field.
fn value_fetcher(
    fm: &FieldMapping,
    mapping: &Mapping,
    source_path: &str,
    format: Option<&str>,
) -> Result<ValueFetcher, BuildError> {
    let analysis = &*mapping.analysis;
    let paths = source_paths(mapping, source_path);
    let name = fm.full_path.as_str();
    let ty = fm.kind.field_type_name();
    let no_format = |with_type: bool| -> Result<(), BuildError> {
        match format {
            None => Ok(()),
            Some(_) if with_type => Err(BuildError::Invalid(format!("Field [{name}] of type [{ty}] doesn't support formats."))),
            // SourceValueFetcher.identity / toString
            Some(_) => Err(BuildError::Invalid(format!("Field [{name}] doesn't support formats."))),
        }
    };
    let source = |null_value: Option<Value>, parse: SourceParse| ValueFetcher::Source { paths: paths.clone(), null_value, parse };
    // a field with a script: its type's format check, then
    // FieldValues.valueFetcher (the script's values as emitted)
    if fm.script.is_some() {
        let runtime = |date: Option<DateFormatter>, geo: Option<GeoFormat>| ValueFetcher::Runtime {
            name: name.to_string(),
            date,
            geo,
            emitted: true,
        };
        return Ok(match &fm.kind {
            LeafKind::Date { formatter, .. } => match format {
                None => runtime(Some((*formatter).clone()), None),
                Some(f) => runtime(Some(custom_date_formatter(f, formatter.locale())?), None),
            },
            LeafKind::GeoPoint { .. } => runtime(None, Some(geo_format(format, name)?)),
            _ => {
                no_format(true)?;
                runtime(None, None)
            }
        });
    }
    Ok(match &fm.kind {
        // MatchOnlyTextFieldType, SearchAsYouTypeFieldType and
        // Murmur3FieldType.valueFetcher: SourceValueFetcher.toString
        LeafKind::Text { .. } | LeafKind::MatchOnlyText | LeafKind::SearchAsYouType { .. } | LeafKind::Murmur3 => {
            no_format(false)?;
            source(None, SourceParse::ToString)
        }
        // SparseVectorFieldType.valueFetcher: SourceValueFetcher.identity
        LeafKind::Binary | LeafKind::SparseVector(_) | LeafKind::RankFeatures { .. } => {
            no_format(false)?;
            source(None, SourceParse::Identity)
        }
        // JoinFieldType.valueFetcher: SourceValueFetcher.identity
        LeafKind::Join(_) => {
            no_format(true)?;
            source(None, SourceParse::Identity)
        }
        // ParentIdFieldType.valueFetcher: ValueFetcher.EMPTY
        LeafKind::ParentId { .. } => ValueFetcher::Empty,
        // RankFeatureFieldType.valueFetcher: the source values as floats
        // (objectToFloat), the null value for a null
        LeafKind::RankFeature(rf) => {
            no_format(true)?;
            let nv = rf.null_value.map(|n| Value::Double(f64::from(n)));
            source(nv, SourceParse::Floating(FloatType::Float, None))
        }
        LeafKind::Keyword { ignore_above, null_value, normalizer, .. } => {
            no_format(true)?;
            let normalizer = analysis.keyword_normalizer(normalizer.as_deref());
            // IgnoreAbove.isNoOp: inert in a strictly columnar index
            let ignore_above = ignore_above.filter(|_| mapping.mode.columnar.is_none());
            source(null_value.clone().map(Value::Str), SourceParse::Keyword { ignore_above, normalizer })
        }
        LeafKind::Number { ty: nt, coerce, null_value, .. } => {
            no_format(true)?;
            let nv = null_value.map(|n| Value::Integer(n.to_string()));
            source(nv, SourceParse::Integer { ty: *nt, coerce: *coerce, null_value: *null_value })
        }
        LeafKind::FloatingPoint { ty: ft, null_value, .. } => {
            no_format(true)?;
            source(null_value.map(Value::Double), SourceParse::Floating(*ft, *null_value))
        }
        // TokenCountFieldType.valueFetcher: nothing without doc values,
        // else a DocValueFetcher in docValueFormat(format)
        LeafKind::TokenCount(_) if !fm.doc_values => ValueFetcher::Empty,
        LeafKind::TokenCount(_) => ValueFetcher::DocValues {
            field: name.to_string(),
            // DocValueFormat.Decimal: a java.text.DecimalFormat pattern
            decimal: format.map(decimal_format).transpose()?,
        },
        LeafKind::ScaledFloat(sf) => {
            no_format(true)?;
            source(sf.null_value.map(Value::Double), SourceParse::Scaled { factor: sf.scaling_factor, null_value: sf.null_value })
        }
        LeafKind::Boolean { null_value, .. } => {
            no_format(true)?;
            source(null_value.map(Value::Bool), SourceParse::Boolean)
        }
        LeafKind::Ip { null_value, .. } => {
            no_format(true)?;
            let nv = null_value.map(|b| Value::Str(es_data::inet::to_addr_string(es_data::inet::Addr::decode(&b))));
            source(nv, SourceParse::Ip)
        }
        LeafKind::Date { formatter, locale, resolution, .. } => {
            let printer = match format {
                None => Cow::Borrowed(*formatter),
                Some(f) => Cow::Owned(custom_date_formatter(f, *locale)?),
            };
            let nv = fm.echo.null_value_text.clone().map(Value::Str);
            source(nv, SourceParse::Date { field: formatter, printer: Some(printer), resolution: *resolution })
        }
        LeafKind::DenseVector(dv) => {
            let binary = match format {
                None | Some("array") => false,
                Some("binary") => true,
                Some(other) => {
                    return Err(BuildError::Invalid(format!(
                        "Field [{name}] of type [{ty}] doesn't support format [{other}]. Supported formats are [array, binary]."
                    )))
                }
            };
            match dv.dims {
                // no value indexed yet
                None => ValueFetcher::Empty,
                Some(dims) => {
                    ValueFetcher::Vector { field: name.to_string(), paths, element: dv.element_type, dims: dims.max(0) as usize, binary }
                }
            }
        }
        // PercolatorFieldType.valueFetcher: SourceValueFetcher.identity
        LeafKind::Completion(_) | LeafKind::Percolator(_) => {
            no_format(true)?;
            ValueFetcher::RawArray { paths }
        }
        LeafKind::GeoPoint { ignore_malformed, ignore_z_value, null_value } => {
            // GeoFormatterFactory.getFormatter: a format with parameters
            // is an extension's (SimpleVectorTileFormatter's mvt)
            let format = geo_format(format, name)?;
            let parser = GeoPointParser {
                leaf: name.rsplit('.').next().unwrap_or_default().to_string(),
                null_value: *null_value,
                ignore_z_value: *ignore_z_value,
                ignore_malformed: *ignore_malformed,
                allow_multiple_values: fm.time_series_metric != Some("position"),
            };
            ValueFetcher::GeoPoint { paths, parser, format }
        }
        LeafKind::Flattened(fl) => {
            no_format(true)?;
            source(None, SourceParse::FlattenedRoot { ignore_above: fl.ignore_above })
        }
        LeafKind::Range { ty: rt, coerce, formatter, locale, .. } => {
            let printer = match (format, *rt) {
                (None, _) => Cow::Borrowed(*formatter),
                (Some(f), es_data::range::RangeType::Date) => Cow::Owned(custom_date_formatter(f, *locale)?),
                // the field type has no date formatter whose locale the
                // requested format would take
                (Some(_), _) => {
                    return Err(BuildError::NotSupported(format!(
                        "a [format] for the [{ty}] field [{name}] in [fields] is not supported yet"
                    )))
                }
            };
            source(None, SourceParse::Range { ty: *rt, coerce: *coerce, field: formatter, printer })
        }
    })
}

/// GeoFormatterFactory.getFormatter of a geo_point's format (GeoJSON by
/// default); a format with parameters is an extension's
/// (SimpleVectorTileFormatter's mvt).
fn geo_format(format: Option<&str>, name: &str) -> Result<GeoFormat, BuildError> {
    Ok(match format.unwrap_or("geojson") {
        "geojson" => GeoFormat::GeoJson,
        "wkt" => GeoFormat::Wkt,
        "wkb" => GeoFormat::Wkb,
        f if f.starts_with("mvt(") => {
            return Err(BuildError::NotSupported(format!(
                "the [{f}] format of the geo_point field [{name}] (vector tiles) is not supported yet"
            )))
        }
        f => match f.find('(') {
            Some(start) => return Err(BuildError::Invalid(format!("Invalid format: {}", &f[..start]))),
            None => return Err(BuildError::Invalid(format!("Unrecognized geometry format [{f}]."))),
        },
    })
}

/// DateFormatter.forPattern(format).withLocale(the field's locale): a
/// requested format, the formatter that prints the values.
/// AbstractScriptFieldType.valueFetcher: the docValueFormat of the
/// format asked for (a date's pattern; the numeric types' DecimalFormat
/// is not served; the other types refuse one).
fn runtime_fetcher(
    rt: &crate::runtime_fields::RuntimeFieldType,
    pattern: Option<&str>,
    format: Option<&str>,
) -> Result<ValueFetcher, EsException> {
    use es_data::mapping::runtime::RuntimeType;
    let name = rt.name.clone();
    let date = match (rt.ty, format) {
        (RuntimeType::Date, None) => Some(rt.formatter.clone()),
        (RuntimeType::Date, Some(f)) => Some(custom_date_formatter(f, Locale::English).map_err(|e| match e {
            BuildError::Invalid(m) => fetch_error(&name, pattern, m),
            BuildError::NotSupported(m) => EsException::not_supported(m),
        })?),
        (RuntimeType::GeoPoint, _) => {
            let geo = geo_format(format, &name).map_err(|e| match e {
                BuildError::Invalid(m) => fetch_error(&name, pattern, m),
                BuildError::NotSupported(m) => EsException::not_supported(m),
            })?;
            return Ok(ValueFetcher::Runtime { name, date: None, geo: Some(geo), emitted: false });
        }
        (RuntimeType::Long | RuntimeType::Double, Some(_)) => {
            return Err(EsException::not_supported(format!(
                "the [format] option of [fields] on runtime field [{name}] of type [{}] is not supported yet",
                rt.type_name()
            )))
        }
        (_, Some(_)) => {
            return Err(fetch_error(&name, pattern, format!("Field [{name}] of type [{}] does not support custom formats", rt.type_name())))
        }
        (_, None) => None,
    };
    Ok(ValueFetcher::Runtime { name, date, geo: None, emitted: false })
}

pub(crate) fn custom_date_formatter(format: &str, locale: Locale) -> Result<DateFormatter, BuildError> {
    DateFormatter::for_pattern_locale(format, locale).map_err(|e| match e {
        FormatError::Invalid(m, _) => BuildError::Invalid(m),
        FormatError::Unsupported(m) => BuildError::NotSupported(m),
    })
}

/// DocValueFormat.Decimal: the java.text.DecimalFormat of a numeric
/// field's format (its constructor's IllegalArgumentException as is).
pub(crate) fn decimal_format(format: &str) -> Result<&'static es_data::java_text::DecimalFormat, BuildError> {
    es_data::java_text::interned(format).map_err(|e| match e {
        es_data::java_text::PatternError::Illegal(m) => BuildError::Invalid(m),
        es_data::java_text::PatternError::NotSupported(m) => BuildError::NotSupported(m),
    })
}

/// A source value a fetcher could not take: ignored, or a parse this port
/// does not run yet.
enum Bad {
    Ignore,
    NotSupported(String),
}

impl From<es_data::document::DocError> for Bad {
    fn from(e: es_data::document::DocError) -> Bad {
        if e.error_type == "feature_not_supported" {
            Bad::NotSupported(e.reason)
        } else {
            Bad::Ignore
        }
    }
}

/// The fields DocValues fetchers read, nested scopes' included, each once.
fn doc_value_fields(contexts: &[(String, ValueFetcher)], out: &mut Vec<String>) {
    for (_, f) in contexts {
        match f {
            ValueFetcher::DocValues { field, .. } if !out.contains(field) => out.push(field.clone()),
            ValueFetcher::Nested { fetcher, .. } => doc_value_fields(&fetcher.contexts, out),
            ValueFetcher::Lookup { input, .. } => doc_value_fields(&input.contexts, out),
            _ => {}
        }
    }
}

impl ValueFetcher {
    fn fetch_values(&self, source: &Value, hit: &HitData, ignored: &mut Vec<Value>) -> Result<Vec<Fetched>, EsException> {
        match self {
            ValueFetcher::Lookup { resolve: false, .. } => Ok(Vec::new()),
            // LookupFieldValueFetcher.fetchDocumentField: a lookup for each
            // value of the input (its toString)
            ValueFetcher::Lookup { params, input, resolve: true } => {
                let values: Vec<String> = input.fetch(source, hit)?.into_iter().flat_map(|f| f.values).map(|v| fetched_to_string(&v)).collect();
                Ok(crate::lookup_fields::lookups(params, &values).into_iter().map(Fetched::Lookup).collect())
            }
            ValueFetcher::DocValues { field, decimal } => {
                let values = hit.doc_values.iter().find(|f| f.name == *field).map(|f| f.values.clone()).unwrap_or_default();
                Ok(match decimal {
                    Some(f) => values
                        .into_iter()
                        .map(|v| match v {
                            Fetched::Long(n) => Fetched::Str(f.format_long(n)),
                            other => other,
                        })
                        .collect(),
                    None => values,
                })
            }
            ValueFetcher::Runtime { name, date, geo, emitted } => {
                use crate::runtime_fields::Emitted;
                let Some((_, values)) = hit.runtime.iter().find(|(n, _)| n == name) else { return Ok(Vec::new()) };
                let sorted = !*emitted;
                Ok(match values.clone() {
                    Emitted::Strings(mut v) => {
                        if sorted {
                            v.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
                        }
                        v.into_iter().map(Fetched::Str).collect()
                    }
                    Emitted::Longs(mut v) => {
                        if sorted {
                            v.sort();
                        }
                        match date {
                            Some(f) => v
                                .into_iter()
                                .map(|m| f.format_millis(m).map(Fetched::Str).map_err(EsException::illegal_argument))
                                .collect::<Result<_, _>>()?,
                            None => v.into_iter().map(Fetched::Long).collect(),
                        }
                    }
                    Emitted::Doubles(mut v) => {
                        if sorted {
                            v.sort_by(|a, b| a.total_cmp(b));
                        }
                        v.into_iter().map(Fetched::Double).collect()
                    }
                    Emitted::Booleans { falses, trues } => std::iter::repeat_n(Fetched::Bool(false), falses as usize)
                        .chain(std::iter::repeat_n(Fetched::Bool(true), trues as usize))
                        .collect(),
                    Emitted::Ips(mut v) => {
                        if sorted {
                            v.sort();
                        }
                        v.iter().map(|b| Fetched::Str(es_data::inet::to_addr_string(es_data::inet::Addr::decode(b)))).collect()
                    }
                    // the points as emitted, each formatted
                    Emitted::GeoPoints(v) => {
                        let format = geo.unwrap_or(GeoFormat::GeoJson);
                        v.into_iter().map(|(lat, lon)| format_geo_point(es_data::geo::GeoPoint { lat, lon }, format)).collect()
                    }
                })
            }
            ValueFetcher::Source { paths, null_value, parse } => {
                let mut values = Vec::new();
                for path in paths {
                    let Some(found) = extract_value(path, source, null_value.as_ref()) else {
                        continue;
                    };
                    // arrays may nest: `"field": [[1, 2]]`; nulls inside are skipped
                    let mut queue: std::collections::VecDeque<Value> = std::collections::VecDeque::from([found]);
                    while let Some(v) = queue.pop_front() {
                        match v {
                            Value::List(items) => queue.extend(items.into_iter().filter(|i| !matches!(i, Value::Null))),
                            v => match parse.parse(&v) {
                                Ok(Some(parsed)) => values.push(parsed),
                                Ok(None) | Err(Bad::Ignore) => ignored.push(v),
                                Err(Bad::NotSupported(reason)) => return Err(EsException::not_supported(reason)),
                            },
                        }
                    }
                }
                Ok(values)
            }
            ValueFetcher::Vector { field, paths, element, dims, binary } => {
                let mut values: Option<Vec<Fetched>> = None;
                let mut winner: Option<Value> = None;
                for path in paths {
                    let Some(found) = extract_value(path, source, None) else {
                        continue;
                    };
                    if values.is_some() && path != field {
                        ignored.push(found);
                        continue;
                    }
                    match vector_values(&found, *element, *dims, *binary) {
                        Ok(parsed) => {
                            ignored.extend(winner.take());
                            values = Some(parsed);
                            winner = Some(found);
                        }
                        Err(Bad::Ignore) => ignored.push(found),
                        Err(Bad::NotSupported(reason)) => return Err(EsException::not_supported(reason)),
                    }
                }
                Ok(values.unwrap_or_default())
            }
            ValueFetcher::RawArray { paths } => Ok(paths
                .iter()
                .flat_map(|path| match extract_value(path, source, None) {
                    None => Vec::new(),
                    Some(Value::List(items)) => items.into_iter().map(Fetched::Source).collect(),
                    Some(one) => vec![Fetched::Source(one)],
                })
                .collect()),
            ValueFetcher::GeoPoint { paths, parser, format } => {
                let mut values = Vec::new();
                for path in paths {
                    // ArraySourceValueFetcher(name, context): no null value
                    // in place of an explicit null
                    if let Some(found) = extract_value(path, source, None) {
                        let mut points = Vec::new();
                        geo_points_from_source(&found, parser, &mut points)?;
                        values.extend(points.into_iter().map(|p| format_geo_point(p, *format)));
                    }
                }
                Ok(values)
            }
            ValueFetcher::Empty => Ok(Vec::new()),
            ValueFetcher::Id => Ok(vec![Fetched::Str(hit.id.to_string())]),
            ValueFetcher::Index(name) => Ok(vec![Fetched::Str(name.clone())]),
            ValueFetcher::Ignored => Ok(hit.ignored.iter().map(|s| Fetched::Str(s.clone())).collect()),
            ValueFetcher::Version => Ok(hit.version.map(Fetched::Long).into_iter().collect()),
            ValueFetcher::Tsid => hit
                .tsid
                .map(|t| {
                    es_data::time_series::format_tsid(t).map(Fetched::Str).ok_or_else(|| {
                        EsException::not_supported(
                            "a [_tsid] value that reads as a dimension map (as written before 8.13) is not supported yet",
                        )
                    })
                })
                .into_iter()
                .collect(),
            ValueFetcher::RoutingHash => {
                Ok(hit.routing_hash.filter(|h| !h.is_empty()).map(|h| Fetched::Str(es_codec::uid::decode_id(h))).into_iter().collect())
            }
            ValueFetcher::Nested { path, fetcher } => nested_values(path, fetcher, source, hit),
        }
    }
}

/// DenseVectorSourceValueFetcher.arrayValues / binaryValues for the one
/// source value of the field (a failure ignores the whole value).
fn vector_values(v: &Value, element: ElementType, dims: usize, binary: bool) -> Result<Vec<Fetched>, Bad> {
    let Value::List(items) = v else {
        let Value::Str(text) = v else {
            // unsupportedSourceValue
            return Err(Bad::Ignore);
        };
        // DecodedVector.decode: a value that does not decode is ignored
        let decoded = es_data::vector_value::decode_source_vector(text, element, dims).map_err(|_| Bad::Ignore)?;
        return Ok(match (decoded, binary) {
            (es_data::vector_value::SourceVector::Bytes(b), false) => b.into_iter().map(|b| Fetched::Long(b as i8 as i64)).collect(),
            (es_data::vector_value::SourceVector::Floats(f), false) => f.into_iter().map(Fetched::Float).collect(),
            // toBase64: the canonical binary form
            (es_data::vector_value::SourceVector::Bytes(b), true) => vec![Fetched::Str(base64_encode(&b))],
            (es_data::vector_value::SourceVector::Floats(f), true) => {
                let raw: Vec<u8> = f.iter().flat_map(|x| x.to_be_bytes()).collect();
                vec![Fetched::Str(base64_encode(&raw))]
            }
        });
    };
    let bytes = matches!(element, ElementType::Byte | ElementType::Bit);
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(if bytes {
            Fetched::Long(parse_integer(item, NumberType::Byte, false)?)
        } else {
            Fetched::Float(parse_float(item, FloatType::Float)?)
        });
    }
    if !binary {
        return Ok(values);
    }
    let mut raw: Vec<u8> = Vec::with_capacity(values.len() * 4);
    for value in &values {
        match value {
            Fetched::Long(b) => raw.push(*b as i8 as u8),
            Fetched::Float(f) => raw.extend_from_slice(&f.to_be_bytes()),
            _ => unreachable!("vector components"),
        }
    }
    Ok(vec![Fetched::Str(base64_encode(&raw))])
}

/// Base64.getEncoder().encodeToString
pub(crate) fn base64_encode(b: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

impl SourceParse {
    /// parseSourceValue: the parsed value, None when it parses to null
    /// (both a null and a failure make the value an ignored one).
    fn parse(&self, v: &Value) -> Result<Option<Fetched>, Bad> {
        Ok(Some(match self {
            SourceParse::ToString => Fetched::Str(java_to_string(v)),
            SourceParse::Identity => Fetched::Source(v.clone()),
            SourceParse::FlattenedRoot { ignore_above } => {
                let ignored = |s: &str| ignore_above.is_some_and(|limit| s.encode_utf16().count() > limit);
                match v {
                    // filterIgnoredValues: a HashMap of the top-level
                    // entries; a list keeps its other values (one is
                    // unwrapped), a string or null alone is dropped
                    Value::Map(m) if !m.entries.is_empty() => {
                        let mut entries = Vec::new();
                        for (key, value) in &m.entries {
                            let kept = match value {
                                Value::List(items) => {
                                    let mut valid: Vec<Value> =
                                        items.iter().filter(|i| !matches!(i, Value::Str(s) if ignored(s))).cloned().collect();
                                    match valid.len() {
                                        0 => None,
                                        1 => valid.pop(),
                                        _ => Some(Value::List(valid)),
                                    }
                                }
                                Value::Str(s) if ignored(s) => None,
                                Value::Null => None,
                                other => Some(other.clone()),
                            };
                            if let Some(kept) = kept {
                                entries.push((key.clone(), kept));
                            }
                        }
                        if entries.is_empty() {
                            return Ok(None);
                        }
                        Fetched::Source(Value::Map(crate::update::JMap { entries, hashed: true }))
                    }
                    Value::Str(s) if !ignored(s) => Fetched::Str(s.clone()),
                    _ => return Ok(None),
                }
            }
            SourceParse::Keyword { ignore_above, normalizer } => {
                let s = java_to_string(v);
                // IgnoreAbove.isIgnored: more UTF-16 units than the limit
                if ignore_above.is_some_and(|limit| s.encode_utf16().count() > limit) {
                    return Ok(None);
                }
                match normalizer {
                    Some(n) => Fetched::Str(es_data::document::normalize_keyword(n, &s)?),
                    None => Fetched::Str(s),
                }
            }
            SourceParse::Integer { ty, coerce, null_value } => {
                if matches!(v, Value::Str(s) if s.is_empty()) {
                    return Ok(null_value.map(Fetched::Long));
                }
                Fetched::Long(parse_integer(v, *ty, *coerce)?)
            }
            SourceParse::Floating(ty, null_value) => {
                if matches!(v, Value::Str(s) if s.is_empty()) {
                    return Ok(null_value.map(|n| match ty {
                        FloatType::Double => Fetched::Double(n),
                        _ => Fetched::Float(n as f32),
                    }));
                }
                match ty {
                    FloatType::Double => {
                        let d = object_to_double(v)?;
                        if !d.is_finite() {
                            return Err(Bad::Ignore);
                        }
                        Fetched::Double(d)
                    }
                    _ => Fetched::Float(parse_float(v, *ty)?),
                }
            }
            SourceParse::Scaled { factor, null_value } => {
                let d = match v {
                    Value::Str(s) if s.is_empty() => match null_value {
                        None => return Ok(None),
                        Some(n) => *n,
                    },
                    other => object_to_double(other)?,
                };
                Fetched::Double(es_data::mapping::scaled_float::adjust_source_value(d, *factor))
            }
            SourceParse::Date { field, printer, resolution } => {
                // a number is printed by NumberFormat (no grouping, at most
                // six fraction digits) before the date parser reads it
                let text = match v {
                    Value::Integer(s) => s.clone(),
                    Value::Double(d) => number_format(*d)?,
                    other => java_to_string(other),
                };
                // DateFieldType.parse (in the field's resolution), then
                // format at UTC (Resolution.toInstant); SourceValueFetcher
                // ignores a value that fails either
                let value = field.parse_field(&text, *resolution).map_err(|e| match e {
                    DateParseError::Unsupported(m) => Bad::NotSupported(m),
                    _ => Bad::Ignore,
                })?;
                let Some(printer) = printer else {
                    return Ok(Some(Fetched::Long(value)));
                };
                let (seconds, nanos) = resolution.to_instant(value).map_err(|_| Bad::Ignore)?;
                Fetched::Str(printer.format_instant(seconds, nanos).map_err(|_| Bad::Ignore)?)
            }
            SourceParse::Boolean => match v {
                Value::Bool(b) => Fetched::Bool(*b),
                other => {
                    // Booleans.parseBoolean(text, false): no text is false
                    let s = java_to_string(other);
                    if !s.chars().any(|c| !core_analysis_lucene::core::java_is_whitespace(c)) {
                        Fetched::Bool(false)
                    } else if s == "true" || s == "false" {
                        Fetched::Bool(s == "true")
                    } else {
                        return Err(Bad::Ignore);
                    }
                }
            },
            SourceParse::Ip => {
                let addr = es_data::inet::for_string(&java_to_string(v)).map_err(|_| Bad::Ignore)?;
                Fetched::Str(es_data::inet::to_addr_string(addr))
            }
            SourceParse::Range { ty, coerce, field, printer } => {
                use es_data::range::RangeType;
                let Value::Map(m) = v else {
                    // InetAddresses.parseCidr, then toCidrString
                    let (addr, prefix) = es_data::inet::parse_cidr(&java_to_string(v)).map_err(|_| Bad::Ignore)?;
                    return Ok(Some(Fetched::Str(format!("{}/{prefix}", es_data::inet::to_addr_string(addr)))));
                };
                let mut entries = Vec::with_capacity(m.entries.len());
                for (key, bound) in &m.entries {
                    // a null bound fails parseValue (and so the value)
                    if matches!(bound, Value::Null) {
                        return Err(Bad::Ignore);
                    }
                    let formatted = match ty {
                        RangeType::Integer => Value::Integer((parse_integer(bound, NumberType::Integer, *coerce)? as i32).to_string()),
                        RangeType::Long => Value::Integer(parse_integer(bound, NumberType::Long, *coerce)?.to_string()),
                        RangeType::Float => Value::Raw(es_data::java_fmt::java_float(parse_float(bound, FloatType::Float)?)),
                        RangeType::Double => {
                            let d = object_to_double(bound)?;
                            if !d.is_finite() {
                                return Err(Bad::Ignore);
                            }
                            Value::Double(d)
                        }
                        RangeType::Ip => {
                            let addr = es_data::inet::for_string(&java_to_string(bound)).map_err(|_| Bad::Ignore)?;
                            Value::Str(es_data::inet::to_addr_string(addr))
                        }
                        RangeType::Date => {
                            let ms = field
                                .parse_date_math_now(
                                    &java_to_string(bound),
                                    es_data::date::Now::Indexing,
                                    false,
                                    es_data::date::Resolution::Milliseconds,
                                    0,
                                )
                                .map_err(|e| match e {
                                    es_data::date::DateMathError::Unsupported(m) => Bad::NotSupported(m),
                                    _ => Bad::Ignore,
                                })?;
                            Value::Str(printer.format_millis(ms).map_err(|_| Bad::Ignore)?)
                        }
                    };
                    entries.push((key.clone(), formatted));
                }
                Fetched::Source(Value::Map(crate::update::JMap { entries, hashed: true }))
            }
        }))
    }
}

/// Double.toString: NaN and the infinities by name.
fn java_double_string(d: f64) -> String {
    if d.is_nan() {
        "NaN".into()
    } else if d.is_infinite() {
        if d > 0.0 { "Infinity".into() } else { "-Infinity".into() }
    } else {
        es_data::java_fmt::java_double(d)
    }
}

/// Object.toString of a source value: maps as AbstractMap prints them
/// ({k=v, ...}), lists as AbstractCollection does ([a, b]).
pub(crate) fn java_to_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Integer(s) | Value::Str(s) => s.clone(),
        Value::Double(d) => java_double_string(*d),
        Value::List(items) => format!("[{}]", items.iter().map(java_to_string).collect::<Vec<_>>().join(", ")),
        Value::Map(m) => {
            let parts: Vec<String> = m.entries.iter().map(|(k, v)| format!("{k}={}", java_to_string(v))).collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Raw(json) => json.clone(),
    }
}

/// NumberFieldMapper.objectToDouble: a number's double value, else
/// Double.parseDouble of its text.
fn object_to_double(v: &Value) -> Result<f64, Bad> {
    match v {
        // Integer / Long / BigInteger.doubleValue: the nearest double
        Value::Integer(s) => s.parse::<f64>().map_err(|_| Bad::Ignore),
        Value::Double(d) => Ok(*d),
        other => Ok(es_data::document::java_parse_double(&java_to_string(other))?),
    }
}

/// NumberType.parse(value, coerce) of the integer types.
fn parse_integer(v: &Value, ty: NumberType, coerce: bool) -> Result<i64, Bad> {
    if ty == NumberType::Long {
        return object_to_long(v, coerce);
    }
    let d = object_to_double(v)?;
    let (min, max) = match ty {
        NumberType::Integer => (i32::MIN as f64, i32::MAX as f64),
        NumberType::Short => (i16::MIN as f64, i16::MAX as f64),
        _ => (i8::MIN as f64, i8::MAX as f64),
    };
    if d < min || d > max {
        return Err(Bad::Ignore);
    }
    if !coerce && d % 1.0 != 0.0 {
        return Err(Bad::Ignore);
    }
    // a number's intValue / shortValue / byteValue, else the double cast
    // ((int) d: toward zero, NaN is 0); in range either way
    Ok(match v {
        Value::Integer(s) => s.parse::<i64>().map_err(|_| Bad::Ignore)?,
        _ => i64::from(d as i32),
    })
}

/// NumberFieldMapper.objectToLong
fn object_to_long(v: &Value, coerce: bool) -> Result<i64, Bad> {
    if let Value::Integer(s) = v {
        if let Ok(n) = s.parse::<i64>() {
            return Ok(n);
        }
    }
    let d = object_to_double(v)?;
    if d < i64::MIN as f64 || d > i64::MAX as f64 {
        return Err(Bad::Ignore);
    }
    if !coerce && d % 1.0 != 0.0 {
        return Err(Bad::Ignore);
    }
    numbers_to_long(&java_to_string(v), coerce).ok_or(Bad::Ignore)
}

/// NumberType.objectToLong(v, true), None where it throws.
pub(crate) fn object_to_long_coerced(v: &Value) -> Option<i64> {
    object_to_long(v, true).ok()
}

/// Numbers.toLong(text, coerce): Long.parseLong, else the BigDecimal of
/// the text, truncated (coerce) or required to be integral, within the
/// long range; None where it throws.
fn numbers_to_long(text: &str, coerce: bool) -> Option<i64> {
    let b = text.as_bytes();
    let digits_from = usize::from(matches!(b.first(), Some(b'-' | b'+')));
    if b.len() > digits_from && b[digits_from..].iter().all(u8::is_ascii_digit) {
        if let Ok(v) = text.strip_prefix('+').unwrap_or(text).parse::<i64>() {
            return Some(v);
        }
    }
    // new BigDecimal(text): sign, digits with an optional point, exponent
    let mut i = digits_from;
    let neg = b.first() == Some(&b'-');
    let (mut int_digits, mut frac_digits) = (String::new(), String::new());
    while i < b.len() && b[i].is_ascii_digit() {
        int_digits.push(b[i] as char);
        i += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            frac_digits.push(b[i] as char);
            i += 1;
        }
    }
    if int_digits.is_empty() && frac_digits.is_empty() {
        return None;
    }
    let mut exp: i64 = 0;
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        let exp_neg = match b.get(i) {
            Some(b'-') => {
                i += 1;
                true
            }
            Some(b'+') => {
                i += 1;
                false
            }
            _ => false,
        };
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            exp = exp.checked_mul(10)?.checked_add(i64::from(b[i] - b'0'))?;
            if exp > i64::from(i32::MAX) {
                return None;
            }
            i += 1;
        }
        if i == start {
            return None;
        }
        if exp_neg {
            exp = -exp;
        }
    }
    if i != b.len() {
        return None;
    }
    // value = digits * 10^(exp - fraction length)
    let digits = format!("{int_digits}{frac_digits}");
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return Some(0);
    }
    let shift = exp - frac_digits.len() as i64;
    let (int_part, frac_part): (String, &str) = if shift >= 0 {
        if digits.len() as i64 + shift > 19 {
            return None;
        }
        (format!("{digits}{}", "0".repeat(shift as usize)), "")
    } else {
        let keep = digits.len() as i64 + shift;
        if keep <= 0 {
            (String::new(), digits)
        } else {
            (digits[..keep as usize].to_string(), &digits[keep as usize..])
        }
    };
    if !coerce && frac_part.bytes().any(|c| c != b'0') {
        return None;
    }
    if int_part.len() > 19 {
        return None;
    }
    let magnitude: i128 = if int_part.is_empty() { 0 } else { int_part.parse().ok()? };
    let value = if neg { -magnitude } else { magnitude };
    i64::try_from(value).ok()
}

/// NumberType.FLOAT / HALF_FLOAT parse: a number's floatValue, else
/// Float.parseFloat of its text; finite once rounded to the type.
fn parse_float(v: &Value, ty: FloatType) -> Result<f32, Bad> {
    let f = match v {
        Value::Integer(s) => s.parse::<f32>().map_err(|_| Bad::Ignore)?,
        Value::Double(d) => *d as f32,
        other => es_data::document::java_parse_float(&java_to_string(other))?,
    };
    let f = if ty == FloatType::HalfFloat { core_codec_lucene::half_float::round_to_half_float(f) } else { f };
    if !f.is_finite() {
        return Err(Bad::Ignore);
    }
    Ok(f)
}

/// DateFieldMapper's NUMBER_FORMAT (NumberFormat.getInstance(ROOT), no
/// grouping, at most six fraction digits, HALF_EVEN) of a double.
fn number_format(d: f64) -> Result<String, Bad> {
    if !d.is_finite() {
        return Err(Bad::NotSupported("a non-finite date value in _source is not supported yet".into()));
    }
    let s = format!("{d:.6}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    // DecimalFormat keeps the sign of negative zero
    Ok(if s == "0" && d.is_sign_negative() { "-0".into() } else { s })
}

/// AbstractGeometryFieldMapper.Parser.fetchFromSource with
/// GeoPointParser (PointParser.parse over the source value as read): an
/// array starting with a number is one [lon, lat(, z)] point whose
/// failures fail the fetch (the parser stops after a z value); any other
/// array's elements, and a single value, are read by the point's object
/// parser, whose failures are dropped (NoopMalformedValueHandler); a
/// null in an array is the null value, if any.
fn geo_points_from_source(value: &Value, parser: &GeoPointParser, out: &mut Vec<es_data::geo::GeoPoint>) -> Result<(), EsException> {
    let mut text = String::new();
    write_value(value, &mut text);
    let node = es_data::json::parse(text.as_bytes()).map_err(|e| EsException::internal(format!("{e:?}")))?;
    let failure = |e: es_data::document::DocError| EsException::new(&e.error_type, e.reason, 400);
    let validate = |p: es_data::geo::GeoPoint| es_data::geo::validate(p, parser.ignore_malformed, &parser.leaf);
    let from_object = |n: &JNode, out: &mut Vec<es_data::geo::GeoPoint>| {
        if let Ok(p) = es_data::geo::parse_point(n, parser.ignore_z_value).and_then(validate) {
            out.push(p);
        }
    };
    match &node.val {
        JVal::Arr(items) if matches!(items.first().map(|i| &i.val), Some(JVal::Num { .. })) => {
            let number = |i: usize| match items.get(i).map(|n| &n.val) {
                Some(JVal::Num { raw, .. }) => raw.parse::<f64>().ok(),
                // parser.doubleValue() of a string: Double.parseDouble
                Some(JVal::Str(s)) => es_data::java_fmt::java_parse_double(s).ok(),
                _ => None,
            };
            let (Some(x), Some(y)) = (number(0), number(1)) else {
                return Err(EsException::not_supported(format!(
                    "fetching a [geo_point] array whose second value is not a number is not supported yet (field [{}])",
                    parser.leaf
                )));
            };
            match items.get(2).map(|n| &n.val) {
                None => {}
                Some(JVal::Num { raw, .. }) => {
                    if !parser.ignore_z_value {
                        let z = raw.parse::<f64>().unwrap_or(f64::NAN);
                        return Err(failure(es_data::geo::assert_z_value(false, z).unwrap_err()));
                    }
                }
                Some(_) => return Err(EsException::new("parse_exception", "field type does not accept > 3 dimensions", 400)),
            }
            out.push(validate(es_data::geo::GeoPoint { lat: y, lon: x }).map_err(failure)?);
        }
        JVal::Arr(items) => {
            for (i, item) in items.iter().enumerate() {
                if !parser.allow_multiple_values && i > 0 {
                    return Err(EsException::new(
                        "parse_exception",
                        format!("field type for [{}] does not accept more than single value", parser.leaf),
                        400,
                    ));
                }
                match item.val {
                    JVal::Null => out.extend(parser.null_value),
                    _ => from_object(item, out),
                }
            }
        }
        JVal::Null => out.extend(parser.null_value),
        _ => from_object(&node, out),
    }
    Ok(())
}

/// GeoUtils.parseGeoPoint(Object, true): a point in any of the forms
/// GeoPoint reads (no range check); None when it cannot be read
pub(crate) fn parse_geo_point_object(value: &Value) -> Option<es_data::geo::GeoPoint> {
    let mut text = String::new();
    write_value(value, &mut text);
    let node = es_data::json::parse(text.as_bytes()).ok()?;
    es_data::geo::parse_point(&node, true).ok()
}

/// The GeoJSON coordinates of a fetched point: (lat, lon)
pub(crate) fn geojson_lat_lon(v: &Fetched) -> Option<(f64, f64)> {
    let Fetched::Source(Value::Map(m)) = v else { return None };
    let Some((_, Value::List(c))) = m.entries.iter().find(|(k, _)| k == "coordinates") else { return None };
    match c.as_slice() {
        [Value::Double(lon), Value::Double(lat)] => Some((*lat, *lon)),
        _ => None,
    }
}

/// GeometryFormatterFactory's formatter of a point (GeoPoint as
/// Point(lon, lat)): GeoJson.toMap (a HashMap of its type and
/// coordinates), WellKnownText.toWKT, or WellKnownBinary.toWKB in little
/// endian order (written as base64).
fn format_geo_point(p: es_data::geo::GeoPoint, format: GeoFormat) -> Fetched {
    match format {
        GeoFormat::GeoJson => Fetched::Source(Value::Map(crate::update::JMap {
            entries: vec![
                ("type".to_string(), Value::Str("Point".to_string())),
                ("coordinates".to_string(), Value::List(vec![Value::Double(p.lon), Value::Double(p.lat)])),
            ],
            hashed: true,
        })),
        GeoFormat::Wkt => Fetched::Str(format!(
            "POINT ({} {})",
            es_data::java_fmt::java_double(p.lon),
            es_data::java_fmt::java_double(p.lat)
        )),
        GeoFormat::Wkb => {
            let mut wkb = vec![1u8];
            wkb.extend_from_slice(&1u32.to_le_bytes());
            wkb.extend_from_slice(&p.lon.to_le_bytes());
            wkb.extend_from_slice(&p.lat.to_le_bytes());
            Fetched::Str(base64_encode(&wkb))
        }
    }
}

/// XContentMapValues.extractValue(path, map, nullValue): the value at a
/// dotted path, through dotted keys and arrays of objects; an explicit
/// null at the path is `null_value`. None: nothing there (Java null).
pub(crate) fn extract_value(path: &str, source: &Value, null_value: Option<&Value>) -> Option<Value> {
    let elements = java_split_dots(path);
    if elements.is_empty() {
        return None;
    }
    extract(&elements, 0, Some(source), null_value)
}

/// String.split("\\."): trailing empty strings dropped.
fn java_split_dots(path: &str) -> Vec<&str> {
    let mut elements: Vec<&str> = path.split('.').collect();
    while elements.last().is_some_and(|e| e.is_empty()) {
        elements.pop();
    }
    elements
}

fn extract(elements: &[&str], index: usize, current: Option<&Value>, null_value: Option<&Value>) -> Option<Value> {
    if let Some(Value::List(items)) = current {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let item = if matches!(item, Value::Null) { None } else { Some(item) };
            if let Some(found) = extract(elements, index, item, null_value) {
                // arrays stay elements only at the leaf
                match found {
                    Value::List(list) if index != elements.len() => out.extend(list),
                    other => out.push(other),
                }
            }
        }
        return Some(Value::List(out));
    }
    if index == elements.len() {
        return current.cloned().or_else(|| null_value.cloned());
    }
    let Some(Value::Map(map)) = current else {
        return None;
    };
    let mut key = elements[index].to_string();
    let mut next = index + 1;
    // Java null entries of the list (an explicit null without a null value)
    let mut found: Vec<Option<Value>> = Vec::new();
    loop {
        if let Some((_, v)) = map.entries.iter().find(|(k, _)| *k == key) {
            if matches!(v, Value::Null) {
                found.push(null_value.cloned());
            } else if let Some(val) = extract(elements, next, Some(v), null_value) {
                found.push(Some(val));
            }
        }
        if next == elements.len() {
            return match found.len() {
                0 => None,
                1 => found.pop().expect("one"),
                _ => Some(Value::List(found.into_iter().map(|v| v.unwrap_or(Value::Null)).collect())),
            };
        }
        key = format!("{key}.{}", elements[next]);
        next += 1;
    }
}

/// UnmappedFieldFetcher: source values no mapped field holds, at paths
/// the include_unmapped patterns match.
#[derive(Debug)]
struct UnmappedFetcher {
    /// the patterns with a wildcard (one automaton in Elasticsearch)
    wildcards: Vec<Vec<char>>,
    /// the patterns without one
    concrete: Vec<String>,
    /// the fetched mapped fields and the scope's immediate nested
    /// children, skipped (a nested child's fields are collected within it)
    mapped: Vec<String>,
}

/// A state of the wildcard automaton: the positions reached in each
/// pattern (a `*` also matches nothing).
type GlobState = Vec<(usize, usize)>;

impl UnmappedFetcher {
    fn new(mut mapped: Vec<String>, nested_children: &[String], patterns: &[String]) -> UnmappedFetcher {
        let (mut wildcards, mut concrete) = (Vec::new(), Vec::new());
        for p in patterns {
            if is_simple_match_pattern(p) {
                wildcards.push(p.chars().collect());
            } else if !nested_children.iter().any(|c| p.len() > c.len() && p.starts_with(c.as_str()) && p.as_bytes()[c.len()] == b'.') {
                // a concrete name within a nested child is collected
                // by the child's fetcher
                concrete.push(p.clone());
            }
        }
        mapped.extend(nested_children.iter().cloned());
        UnmappedFetcher { wildcards, concrete, mapped }
    }

    fn closure(&self, mut state: GlobState) -> GlobState {
        let mut i = 0;
        while i < state.len() {
            let (p, pos) = state[i];
            if pos < self.wildcards[p].len() && self.wildcards[p][pos] == '*' && !state.contains(&(p, pos + 1)) {
                state.push((p, pos + 1));
            }
            i += 1;
        }
        state
    }

    fn initial(&self) -> GlobState {
        self.closure((0..self.wildcards.len()).map(|p| (p, 0)).collect())
    }

    /// The state after `text`; empty: no pattern can match any more.
    fn step(&self, state: &GlobState, text: &str) -> GlobState {
        let mut state = state.clone();
        for c in text.chars() {
            if state.is_empty() {
                break;
            }
            let mut next: GlobState = Vec::new();
            for &(p, pos) in &state {
                let pat = &self.wildcards[p];
                if pos < pat.len() {
                    let to = if pat[pos] == '*' { Some((p, pos)) } else if pat[pos] == c { Some((p, pos + 1)) } else { None };
                    if let Some(t) = to {
                        if !next.contains(&t) {
                            next.push(t);
                        }
                    }
                }
            }
            state = self.closure(next);
        }
        state
    }

    fn accepts(&self, state: &GlobState) -> bool {
        state.iter().any(|&(p, pos)| pos == self.wildcards[p].len())
    }

    fn collect(&self, fields: &mut Vec<DocumentField>, source: &Value) {
        if self.wildcards.is_empty() && self.concrete.is_empty() {
            return;
        }
        if let Value::Map(_) = source {
            self.collect_map(fields, source, "", &self.initial());
        }
    }

    fn put(fields: &mut Vec<DocumentField>, path: &str, values: Vec<Value>, replace: bool) {
        let fetched = values.into_iter().map(Fetched::Source);
        match fields.iter_mut().find(|f| f.name == path) {
            Some(f) if replace => {
                f.values = fetched.collect();
                f.ignored.clear();
            }
            Some(f) => f.values.extend(fetched),
            None => fields.push(DocumentField { name: path.to_string(), values: fetched.collect(), ignored: Vec::new() }),
        }
    }

    fn collect_map(&self, fields: &mut Vec<DocumentField>, map: &Value, parent: &str, last: &GlobState) {
        let Value::Map(m) = map else { return };
        if !self.wildcards.is_empty() {
            for (key, value) in &m.entries {
                let path = format!("{parent}{key}");
                if self.mapped.contains(&path) {
                    continue;
                }
                let state = self.step(last, key);
                if state.is_empty() {
                    continue;
                }
                match value {
                    Value::Map(_) => self.collect_map(fields, value, &format!("{path}."), &self.step(&state, ".")),
                    Value::List(items) => self.collect_list(fields, items, &path, &state),
                    Value::Null => {}
                    leaf => {
                        if self.accepts(&state) {
                            Self::put(fields, &path, vec![leaf.clone()], false);
                        }
                    }
                }
            }
        }
        for path in &self.concrete {
            if self.mapped.contains(&format!("{parent}{path}")) {
                continue;
            }
            let values = extract_raw_values(path, map);
            if !values.is_empty() {
                Self::put(fields, path, values, true);
            }
        }
    }

    fn collect_list(&self, fields: &mut Vec<DocumentField>, items: &[Value], parent: &str, last: &GlobState) {
        let mut list = Vec::new();
        for value in items {
            match value {
                Value::Map(_) => self.collect_map(fields, value, &format!("{parent}."), &self.step(last, ".")),
                Value::List(inner) => self.collect_list(fields, inner, parent, last),
                v if self.accepts(last) && !self.mapped.iter().any(|m| m == parent) => list.push(v.clone()),
                _ => {}
            }
        }
        if !list.is_empty() {
            Self::put(fields, parent, list, false);
        }
    }
}

/// XContentMapValues.extractRawValues: the scalar values at a dotted path.
pub(crate) fn extract_raw_values(path: &str, map: &Value) -> Vec<Value> {
    fn from_map(out: &mut Vec<Value>, part: &Value, elements: &[&str], index: usize) {
        let Value::Map(m) = part else { return };
        if index == elements.len() {
            return;
        }
        let mut key = elements[index].to_string();
        let mut next = index + 1;
        loop {
            match m.entries.iter().find(|(k, _)| *k == key).map(|(_, v)| v) {
                None | Some(Value::Null) => {}
                Some(v @ Value::Map(_)) => from_map(out, v, elements, next),
                Some(Value::List(items)) => from_list(out, items, elements, next),
                Some(v) => {
                    if next == elements.len() {
                        out.push(v.clone());
                    }
                }
            }
            if next == elements.len() {
                return;
            }
            key = format!("{key}.{}", elements[next]);
            next += 1;
        }
    }
    fn from_list(out: &mut Vec<Value>, items: &[Value], elements: &[&str], index: usize) {
        for v in items {
            match v {
                Value::Null => {}
                Value::Map(_) => from_map(out, v, elements, index),
                Value::List(inner) => from_list(out, inner, elements, index),
                v => {
                    if index == elements.len() {
                        out.push(v.clone());
                    }
                }
            }
        }
    }
    let elements = java_split_dots(path);
    let mut out = Vec::new();
    if !elements.is_empty() {
        from_map(&mut out, map, &elements, 0);
    }
    out
}

/// A fetched value's toString.
fn fetched_to_string(v: &Fetched) -> String {
    match v {
        Fetched::Str(s) => s.clone(),
        Fetched::Long(n) => n.to_string(),
        Fetched::Float(f) => es_data::java_fmt::java_float(*f),
        Fetched::Double(d) => es_data::java_fmt::java_double(*d),
        Fetched::Bool(b) => b.to_string(),
        Fetched::Source(value) => java_to_string(value),
        Fetched::Nested(_) | Fetched::Lookup(_) => unreachable!("an input field's own values"),
    }
}

/// XContentBuilder.value of a fetched value.
pub(crate) fn write_fetched(v: &Fetched, out: &mut String) {
    match v {
        Fetched::Str(s) => out.push_str(&string(s)),
        Fetched::Long(n) => out.push_str(&n.to_string()),
        Fetched::Float(f) => out.push_str(&es_data::java_fmt::java_float(*f)),
        Fetched::Double(d) => write_value(&Value::Double(*d), out),
        Fetched::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Fetched::Source(value) => write_value(value, out),
        Fetched::Lookup(l) => out.push_str(&l.placeholder()),
        Fetched::Nested(entry) => {
            out.push('{');
            for (i, (key, values)) in entry.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&string(key));
                out.push_str(":[");
                for (j, v) in values.iter().enumerate() {
                    if j > 0 {
                        out.push(',');
                    }
                    write_fetched(v, out);
                }
                out.push(']');
            }
            out.push('}');
        }
    }
}

/// NestedValueFetcher.fetchValues: for each object at the nested path
/// (extractNestedSources), the scope's fields fetched from a source
/// holding that object alone at the path; the objects with values, each a
/// map of the field names below the path to their values.
fn nested_values(path: &str, fetcher: &FieldFetcher, source: &Value, hit: &HitData) -> Result<Vec<Fetched>, EsException> {
    let entries = match extract_value(path, source, None) {
        None => return Ok(Vec::new()),
        Some(Value::Map(m)) => vec![Value::Map(m)],
        Some(Value::List(items)) => {
            fn objects(items: Vec<Value>, out: &mut Vec<Value>) {
                for item in items {
                    match item {
                        Value::Map(_) => out.push(item),
                        Value::List(inner) => objects(inner, out),
                        _ => {}
                    }
                }
            }
            let mut out = Vec::new();
            objects(items, &mut out);
            out
        }
        Some(other) => {
            let mut text = String::new();
            write_value(&other, &mut text);
            return Err(EsException::internal(format!("Cannot extract nested source from path [{path}]: got [{text}]")));
        }
    };
    let parts = java_split_dots(path);
    let mut out = Vec::new();
    for entry in entries {
        // createSourceMapStub: the entry under the path's parts
        let mut stub = entry;
        for part in parts.iter().rev() {
            stub = Value::Map(crate::update::JMap { entries: vec![(part.to_string(), stub)], hashed: true });
        }
        let fields = fetcher.fetch(&stub, hit)?;
        let nested: Vec<(String, Vec<Fetched>)> = fields
            .into_iter()
            .filter(|f| !f.values.is_empty())
            .map(|f| (f.name[path.len() + 1..].to_string(), f.values))
            .collect();
        if !nested.is_empty() {
            // a HashMap filled in the fetch's order
            let keys: Vec<&str> = nested.iter().map(|(k, _)| k.as_str()).collect();
            let order = hash_map_order(&keys);
            let mut slots: Vec<Option<(String, Vec<Fetched>)>> = nested.into_iter().map(Some).collect();
            out.push(Fetched::Nested(order.into_iter().map(|i| slots[i].take().expect("each key once")).collect()));
        }
    }
    Ok(out)
}

/// SearchHit.toInnerXContent's `fields` and `ignored_field_values`, each
/// present when a field has such values (a leading comma before each).
pub(crate) fn render(fields: &[DocumentField], out: &mut String) {
    render_keeping(fields, out, false)
}

/// `render`, with `keep_empty` the fields without values kept in
/// `fields` (as `[]`), for a node that reads them back as SearchHit holds
/// them
pub(crate) fn render_keeping(fields: &[DocumentField], out: &mut String, keep_empty: bool) {
    let section = |out: &mut String, key: &str, pick: &dyn Fn(&DocumentField) -> Vec<String>| {
        let parts: Vec<String> = fields
            .iter()
            .filter_map(|f| {
                let values = pick(f);
                let keep = !values.is_empty() || (keep_empty && key == "fields" && f.ignored.is_empty());
                keep.then(|| format!("{}:[{}]", string(&f.name), values.join(",")))
            })
            .collect();
        if !parts.is_empty() {
            out.push_str(&format!(",{}:{{{}}}", string(key), parts.join(",")));
        }
    };
    section(out, "fields", &|f| {
        f.values
            .iter()
            .map(|v| {
                let mut s = String::new();
                write_fetched(v, &mut s);
                s
            })
            .collect()
    });
    section(out, "ignored_field_values", &|f| {
        f.ignored
            .iter()
            .map(|v| {
                let mut s = String::new();
                write_value(v, &mut s);
                s
            })
            .collect()
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::from_node;

    fn source(json: &str) -> Value {
        from_node(&es_data::json::parse(json.as_bytes()).unwrap(), false)
    }

    fn fields(json: &str) -> Result<Vec<FieldAndFormat>, String> {
        let root = es_data::json::parse(json.as_bytes()).unwrap();
        parse_fields(&root).map_err(|e| e.reason)
    }

    #[test]
    fn parses_the_fields_option() {
        let f = fields(r#"["a", 1, {"field": "d", "format": "yyyy", "include_unmapped": "true"}, null, {"field": "x"}]"#).unwrap();
        let names: Vec<&str> = f.iter().map(|f| f.field.as_str()).collect();
        assert_eq!(names, ["a", "1", "d", "x"]);
        assert_eq!(f[2].format.as_deref(), Some("yyyy"));
        assert_eq!(f[2].include_unmapped, Some(true));
        assert_eq!(fields(r#"[null]"#).unwrap_err(), "[1:6] [fetch_field_and_format] Expected START_OBJECT but was: END_ARRAY");
        assert_eq!(fields(r#"[["a"]]"#).unwrap_err(), "[1:3] [fetch_field_and_format] Expected START_OBJECT but was: VALUE_STRING");
        assert_eq!(fields(r#"[{}]"#).unwrap_err(), "Required [field]");
        assert_eq!(fields(r#"[{"field": 1}]"#).unwrap_err(), "[1:12] [fetch_field_and_format] field doesn't support values of type: VALUE_NUMBER");
        assert_eq!(fields(r#""a""#).unwrap_err(), "Unknown key for a VALUE_STRING in [fields].");
    }

    #[test]
    fn extracts_values_like_xcontent_map_values() {
        let s = source(r#"{"a": {"b": 1}, "a.b": [2, null], "c": [{"d": 3}, {"d": [4, 5]}], "e": null}"#);
        let null = Value::Str("N".into());
        let list = |v: Option<Value>| match v {
            Some(Value::List(items)) => items.iter().map(java_to_string).collect::<Vec<_>>(),
            Some(other) => vec![java_to_string(&other)],
            None => vec![],
        };
        assert_eq!(list(extract_value("a.b", &s, Some(&null))), ["1", "[2, N]"]);
        // arrays met above the leaf are flattened
        assert_eq!(list(extract_value("c.d", &s, None)), ["3", "4", "5"]);
        assert_eq!(list(extract_value("e", &s, Some(&null))), ["N"]);
        assert_eq!(extract_value("e", &s, None), None);
        assert_eq!(list(extract_value("x", &s, Some(&null))), Vec::<String>::new());
        let raw: Vec<String> = extract_raw_values("c.d", &s).iter().map(java_to_string).collect();
        assert_eq!(raw, ["3", "4", "5"]);
    }

    #[test]
    fn parses_numbers_like_number_field_mapper() {
        let int = |json: &str, coerce| parse_integer(&source(json), NumberType::Integer, coerce).ok();
        assert_eq!(int("12", false), Some(12));
        assert_eq!(int("12.7", true), Some(12));
        assert_eq!(int("12.7", false), None);
        assert_eq!(int(r#""-3.9""#, true), Some(-3));
        assert_eq!(int("2147483648", true), None);
        assert_eq!(int(r#""NaN""#, true), Some(0));
        let long = |json: &str, coerce| parse_integer(&source(json), NumberType::Long, coerce).ok();
        assert_eq!(long("9223372036854775807", false), Some(i64::MAX));
        assert_eq!(long("9223372036854775808", true), None);
        assert_eq!(long("1.0E10", false), Some(10_000_000_000));
        assert_eq!(long(r#""1e3""#, false), Some(1000));
        assert_eq!(long(r#""12.5""#, true), Some(12));
        assert_eq!(long(r#""0E+40""#, false), Some(0));
        assert_eq!(numbers_to_long("1d", true), None);
        let float = |json: &str, ty| parse_float(&source(json), ty).ok();
        assert_eq!(float("1.1", FloatType::Float), Some(1.1f32));
        assert_eq!(float("1.1", FloatType::HalfFloat), Some(1.0996094f32));
        assert_eq!(float("1e39", FloatType::Float), None);
        assert_eq!(float("70000", FloatType::HalfFloat), None);
    }

    #[test]
    fn date_values_print_with_the_requested_format() {
        let p = custom_date_formatter("yyyy/MM/dd||epoch_millis", Locale::English).ok().unwrap();
        let parse = SourceParse::Date {
            field: es_data::date::default_formatter(),
            printer: Some(Cow::Owned(p)),
            resolution: es_data::date::Resolution::Milliseconds,
        };
        assert_eq!(parse.parse(&source(r#""1990-12-29T22:30:00.000Z""#)).ok().flatten(), Some(Fetched::Str("1990/12/29".into())));
        assert_eq!(parse.parse(&source("662509800000")).ok().flatten(), Some(Fetched::Str("1990/12/29".into())));
        assert!(parse.parse(&source(r#""not a date""#)).is_err());
        assert_eq!(number_format(1.5e12).ok(), Some("1500000000000".into()));
        assert_eq!(number_format(0.1234567).ok(), Some("0.123457".into()));
        assert!(custom_date_formatter("date_time", Locale::English).is_ok());
        assert!(matches!(custom_date_formatter("yyyy-MM-ddd", Locale::English), Err(BuildError::Invalid(_))));
    }

    #[test]
    fn unmapped_fields_follow_the_patterns() {
        let s = source(r#"{"a": 1, "obj": {"x": "v", "y": [1, {"z": 2}]}, "m": 3}"#);
        let fetcher = UnmappedFetcher::new(vec!["m".into()], &[], &["o*".into(), "a".into()]);
        let mut fields = Vec::new();
        fetcher.collect(&mut fields, &s);
        let got: Vec<(String, Vec<String>)> = fields
            .iter()
            .map(|f| {
                let vals = f
                    .values
                    .iter()
                    .map(|v| match v {
                        Fetched::Source(v) => java_to_string(v),
                        _ => unreachable!(),
                    })
                    .collect();
                (f.name.clone(), vals)
            })
            .collect();
        assert_eq!(
            got,
            [
                ("obj.x".to_string(), vec!["v".to_string()]),
                ("obj.y.z".to_string(), vec!["2".to_string()]),
                ("obj.y".to_string(), vec!["1".to_string()]),
                ("a".to_string(), vec!["1".to_string()]),
            ]
        );
    }

    #[test]
    fn vectors_fetch_as_arrays_or_base64() {
        let v = source("[1.5, -2, 3]");
        assert_eq!(
            vector_values(&v, ElementType::Float, 3, false).ok(),
            Some(vec![Fetched::Float(1.5), Fetched::Float(-2.0), Fetched::Float(3.0)])
        );
        assert_eq!(vector_values(&v, ElementType::Byte, 3, false).ok(), None);
        let bytes = source("[1, -2, 127]");
        assert_eq!(vector_values(&bytes, ElementType::Byte, 3, true).ok(), Some(vec![Fetched::Str("Af5/".into())]));
        assert_eq!(base64_encode(b"ab"), "YWI=");
        // strings decode as DecodedVector does: big-endian floats or
        // bfloat16 values, hex or base64 bytes
        let floats = |s: &str| vector_values(&Value::Str(s.into()), ElementType::Float, 4, false).ok();
        let f = |v: [f32; 4]| Some(v.iter().map(|x| Fetched::Float(*x)).collect::<Vec<_>>());
        assert_eq!(floats("AAAAAD+AAAAAAAAAAAAAAA=="), f([0.0, 1.0, 0.0, 0.0]));
        assert_eq!(floats("AAAAAD+AAAA="), f([0.0, 0.0, 1.0, 0.0]));
        assert_eq!(floats("not a vector"), None);
        let bytes = |s: &str| vector_values(&Value::Str(s.into()), ElementType::Byte, 4, false).ok();
        let b = |v: [i64; 4]| Some(v.iter().map(|x| Fetched::Long(*x)).collect::<Vec<_>>());
        assert_eq!(bytes("007f0000"), b([0, 127, 0, 0]));
        assert_eq!(bytes("AAB/AA=="), b([0, 0, 127, 0]));
        let binary = vector_values(&Value::Str("AAAAAD+AAAA=".into()), ElementType::Float, 4, true).ok();
        assert_eq!(binary, Some(vec![Fetched::Str("AAAAAAAAAAA/gAAAAAAAAA==".into())]));
    }

    #[test]
    fn geo_points_parse_as_the_point_parser_reads_source_values() {
        let parser = |ignore_malformed: bool| GeoPointParser {
            leaf: "p".into(),
            null_value: None,
            ignore_z_value: true,
            ignore_malformed,
            allow_multiple_values: true,
        };
        let points = |json: &str, p: &GeoPointParser| {
            let mut out = Vec::new();
            geo_points_from_source(&source(json), p, &mut out).map(|_| out.iter().map(|g| (g.lon, g.lat)).collect::<Vec<_>>())
        };
        // one [lon, lat(, z)] point; elements after a z value are not read
        assert_eq!(points("[12, 13, 1, 99]", &parser(false)).unwrap(), [(12.0, 13.0)]);
        // values one by one, a malformed one dropped
        assert_eq!(points(r#"[[1.5, 2.5], "3.5,4.5", "bad", {"lat": 6, "lon": 5}]"#, &parser(false)).unwrap(), [
            (1.5, 2.5),
            (4.5, 3.5),
            (5.0, 6.0)
        ]);
        // an out of range [lon, lat] fails the fetch unless malformed values are ignored, which normalizes it
        assert!(points("[200, 100]", &parser(false)).is_err());
        assert_eq!(points("[200, 100]", &parser(true)).unwrap(), [(20.0, 80.0)]);
        let single = GeoPointParser { allow_multiple_values: false, ..parser(false) };
        assert!(points("[[1, 2], [3, 4]]", &single).is_err());
        let p = es_data::geo::GeoPoint { lat: 41.12, lon: -71.34 };
        assert_eq!(format_geo_point(p, GeoFormat::Wkt), Fetched::Str("POINT (-71.34 41.12)".into()));
        assert_eq!(
            format_geo_point(es_data::geo::GeoPoint { lat: 2.0, lon: 1.0 }, GeoFormat::Wkb),
            Fetched::Str("AQEAAAAAAAAAAADwPwAAAAAAAABA".into())
        );
    }
}
