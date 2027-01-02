// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/mapper/SliceIdFieldMapper.java (fielddataBuilder),
//   index/mapper/AbstractScriptFieldType.java (valueFetcher, docValueFormat: a runtime field's doc values)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (fielddataBuilder; docValueFormat)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//     (valueForDisplay; ScaledFloatLeafFieldData.getDoubleValues)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
//     (TokenCountFieldType: NumberFieldType of INTEGER)
//   search/fetch/StoredFieldsContext.java (fromList, fromXContent, fromRestRequest)
//   index/get/ShardGetService.java (normalizeFetchSourceContent, innerGetFetch: stored fields of a get)
//   index/get/GetResult.java (toXContentEmbedded), index/fieldvisitor/{FieldsVisitor,CustomFieldsVisitor}.java
//   search/fetch/FetchContext.java (buildFetchSourceContext)
//   search/fetch/subphase/{StoredFieldsPhase,FetchDocValuesPhase,FetchDocValuesContext}.java
//   search/builder/SearchSourceBuilder.java (stored_fields, docvalue_fields, validate)
//   index/mapper/{Keyword,Text,Number,Date,Boolean,Ip,Binary}FieldMapper.java
//     (valueForDisplay, docValueFormat, fielddataBuilder; CustomBinaryDocValuesField)
//   index/mapper/{DocValueFetcher,FieldTypeLookup}.java, search/DocValueFormat.java
//   search/SearchHit.java (setDocumentField, addDocumentFields), common/io/stream/StreamInput.java
//   index/mapper/TsidExtractingIdFieldMapper.java (the _id field type's fielddataBuilder)
//   index/mapper/flattened/FlattenedFieldMapper.java (RootFlattenedFieldType.fielddataBuilder:
//     RootFlattenedFromKeyedFieldData)
//   index/fielddata/plain/SortedNumericIndexFieldData.java (NanoSecondFieldData.getFormattedValues)
//   index/mapper/{TimeSeriesIdFieldMapper,TimeSeriesRoutingHashFieldMapper}.java (docValueFormat,
//     fielddataBuilder), search/DocValueFormat.java (TimeSeriesIdDocValueFormat)
//     (readMapValues), common/util/Maps.java (newMapWithExpectedSize), index/mapper/FieldTypeLookup.java
//   index/fielddata/SortingArrayOrderBinaryDocValues.java
//   index/mapper/UnsearchableFieldType.java (fielddataBuilder)
//   index/mapper/vectors/DenseVectorFieldMapper.java (DenseVectorFieldType.docValueFormat,
//     parseFormat, VectorFormat; the elements' fielddataBuilder), index/mapper/vectors/
//     {VectorIndexFieldData,VectorDVLeafFieldData}.java (getFormattedValues: ByteDocValues,
//     FloatDocValues, BFloat16DocValues)
//   index/fielddata/plain/LeafGeoPointFieldData.java (getBytesValues), index/fielddata/FieldData.java
//     (toString of MultiGeoPointValues), index/fielddata/SortingBinaryDocValues.java
//
// The `stored_fields` and `docvalue_fields` options of a search: stored
// fields are read from the hit's stored document and shown through their
// type's valueForDisplay; doc-value fields are read from the hit's
// segment and formatted by their type's DocValueFormat. Both land in the
// hit's `fields`, before the `fields` option's values.
//
// A dense_vector's doc value is its vector, read where it lives (the
// vector index when the field is indexed, a cosine vector multiplied back
// by its magnitude; its binary doc values otherwise), as an array of its
// elements (floats for float and bfloat16 vectors, bytes for byte and bit
// ones) or, with the `binary` format, base64 of the float elements in big
// endian order or of the bytes.
//
// A numeric field's `format` is a java.text.DecimalFormat pattern
// (DocValueFormat.Decimal, es_data::java_text): its values print as text.
//
// Not served, each an explicit error: doc values of geo_point fields and
// of metadata fields other than _index, _seq_no,
// _version, _ignored and a time_series index's _tsid and _ts_routing_hash,
// stored geo_point values, and read-only indices served from a directory
// (they have no mapping). A _tsid renders as its base64 form: the dimension
// map of a _tsid written before tsid hashing (8.13) is not decoded.
//
// JVM artifacts not carried over: the per-segment setNextReader plumbing
// and StoredFieldsSpec; the hit's doc values are read with its segment.

use core_codec_lucene::half_float::sortable_short_to_half_float;
use core_codec_lucene::java_hash::JavaHashSet;
use core_codec_lucene::segment_writer::{sortable_int_to_float, sortable_long_to_double};
use core_codec_lucene::stored_fields::StoredValue;
use es_data::date::{DateFormatter, Resolution};
use es_data::json::{JVal, Node as JNode};
use es_data::mapping::{FieldMapping, FloatType, LeafKind, Mapping};
use es_index::errors::EsException;
use es_index::glob::{glob_match, is_match_all_pattern, is_simple_match_pattern};

use crate::fetch_fields::{custom_date_formatter, mapped_fields, BuildError, DocumentField, FieldAndFormat, Fetched};
use es_data::java_text::DecimalFormat;
use crate::source_filter::FetchSourceContext;

/// StoredFieldsContext._NONE_
const NONE: &str = "_none_";

/// The `stored_fields` of a search: `_none_` fetches no stored field at
/// all (not even the metadata), a list fetches those fields.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredFieldsContext {
    pub fetch_fields: bool,
    pub field_names: Option<Vec<String>>,
}

impl StoredFieldsContext {
    /// StoredFieldsContext.fromList.
    pub fn from_list(names: Vec<String>) -> Result<Self, EsException> {
        if names.len() == 1 && names[0] == NONE {
            return Ok(StoredFieldsContext { fetch_fields: false, field_names: None });
        }
        if names.iter().any(|n| n == NONE) {
            return Err(EsException::illegal_argument("cannot combine _none_ with other fields"));
        }
        Ok(StoredFieldsContext { fetch_fields: true, field_names: Some(names) })
    }

    /// StoredFieldsContext.fromXContent: a string, or an array of values
    /// (each entry's text). A null or an object is a key the builder does
    /// not read for that token.
    pub fn from_xcontent(node: &JNode) -> Result<Self, EsException> {
        match &node.val {
            JVal::Str(s) => Self::from_list(vec![s.clone()]),
            JVal::Arr(items) => {
                let mut names = Vec::with_capacity(items.len());
                for item in items {
                    match item.val.text() {
                        Some(t) => names.push(t),
                        None => {
                            return Err(EsException::not_supported(format!(
                                "a [{}] entry in the [stored_fields] array is not supported yet",
                                item.val.token_name()
                            )))
                        }
                    }
                }
                Self::from_list(names)
            }
            JVal::Null | JVal::Obj(_) => Err(EsException::parsing(
                node.line,
                node.column,
                format!("Unknown key for a {} in [stored_fields].", node.val.token_name()),
            )),
            other => Err(EsException::parsing(
                node.line,
                node.column,
                format!("Expected [VALUE_STRING] or [START_ARRAY] in [stored_fields] but found [{}]", other.token_name()),
            )),
        }
    }

    /// StoredFieldsContext.fromRestRequest: the comma-separated names.
    pub fn from_rest_request(param: Option<String>) -> Result<Option<Self>, EsException> {
        match param {
            None => Ok(None),
            Some(s) => Self::from_list(crate::indices_options::split_string_by_comma(&s)).map(Some),
        }
    }

    /// SearchContext.hasStoredFields: names were given (an empty list too).
    pub fn has_names(&self) -> bool {
        self.field_names.is_some()
    }

    fn names_source(&self) -> bool {
        self.field_names.as_ref().is_some_and(|n| n.iter().any(|f| f == "_source"))
    }
}

/// SearchSourceBuilder.validate's stored_fields checks.
pub fn validation_errors(stored: Option<&StoredFieldsContext>, fetch_source: Option<bool>, has_fields: bool) -> Vec<String> {
    let mut errors = Vec::new();
    if let Some(sfc) = stored {
        if !sfc.fetch_fields {
            if fetch_source == Some(true) {
                errors.push("[stored_fields] cannot be disabled if [_source] is requested".to_string());
            }
            if has_fields {
                errors.push("[stored_fields] cannot be disabled when using the [fields] option".to_string());
            }
        }
    }
    errors
}

/// FetchContext.buildFetchSourceContext: what the source phase is asked.
pub enum SourceRequest<'a> {
    /// the request's own context, or none (the default fetch)
    AsGiven,
    /// no source (stored fields asked without `_source`, or `_none_`)
    Skip,
    /// `_source` among the stored fields: fetched, with the request's
    /// filters when it gave a context
    Forced(Option<&'a FetchSourceContext>),
}

pub fn source_request<'a>(
    fetch: Option<&'a FetchSourceContext>,
    stored: Option<&StoredFieldsContext>,
) -> SourceRequest<'a> {
    let Some(sfc) = stored else { return SourceRequest::AsGiven };
    if !sfc.fetch_fields {
        return SourceRequest::Skip;
    }
    if sfc.names_source() {
        return SourceRequest::Forced(fetch);
    }
    if fetch.is_none() && sfc.has_names() {
        return SourceRequest::Skip;
    }
    SourceRequest::AsGiven
}

/// How a stored value is shown (MappedFieldType.valueForDisplay).
#[derive(Debug)]
enum Display {
    /// keyword: the UTF-8 bytes; text: the string
    Text,
    /// byte, short, integer, long
    Integer,
    /// half_float, float
    Float,
    Double,
    /// ScaledFloatFieldType.valueForDisplay: the stored long divided by
    /// the scaling factor
    Scaled(f64),
    Date(&'static DateFormatter, Resolution),
    /// "T" / "F"
    Boolean,
    Ip,
    /// base64, as XContent writes bytes
    Binary,
}

/// How a doc value is read and formatted (DocValueFetcher with the
/// type's DocValueFormat).
#[derive(Debug)]
enum DocValue {
    /// SORTED_SET terms (keyword: RAW, ip: IP)
    Terms { field: String, ip: bool },
    /// a text field's uninverted field data (PagedBytesIndexFieldData,
    /// through the shard's field data cache), as strings
    TextFieldData { field: String, filter: es_index::fielddata::FrequencyFilter },
    /// SORTED_NUMERIC longs (RAW, or DocValueFormat.Decimal.format(long))
    Long(String, Option<&'static DecimalFormat>),
    /// SORTED_NUMERIC sortable floats and doubles (RAW, as a double, or
    /// DocValueFormat.Decimal.format(double))
    Floating(String, FloatType, Option<&'static DecimalFormat>),
    /// ScaledFloatLeafFieldData.getDoubleValues: each scaled long times
    /// the inverse of the scaling factor (RAW, as a double, or formatted)
    Scaled(String, f64, Option<&'static DecimalFormat>),
    Boolean(String),
    /// a geo_point's SORTED_NUMERIC encoded points, each printed as
    /// GeoPoint.toString ("lat, lon")
    GeoPoint(String),
    /// a date: its values in the field's resolution
    /// (NanoSecondFieldData.getFormattedValues: withNanosecondResolution)
    Date { field: String, printer: DateFormatter, resolution: Resolution },
    /// IndexFieldType: the index name
    Index(String),
    /// BINARY values of a binary field (CustomBinaryDocValuesField: the
    /// count, then each value's length and bytes), as base64
    Binary(String),
    /// the SORTED _tsid of a time_series index (DocValueFormat
    /// .TIME_SERIES_ID: URL-safe base64)
    Tsid(String),
    /// the SORTED _ts_routing_hash (its Uid-decoded text)
    RoutingHash(String),
    /// a flattened field's values (flattened_query::ordinals): the
    /// root's (`key` None), or its keyed values under one key, the key
    /// stripped (KeyedFlattenedFieldData)
    Flattened { root: String, layout: es_data::mapping::FlattenedLayout, key: Option<String> },
    /// RangeFormattedDocValues: the ranges of a range field's BINARY doc
    /// value, each Range.toDocValueMap (a date_range's bounds printed by
    /// DocValueFormat.DateTime in milliseconds at UTC)
    Range { field: String, ty: es_data::range::RangeType, printer: Option<DateFormatter> },
    /// BinaryIndexFieldData of a ColumNAR keyword or the columnar _id: the
    /// document's values as its blob reads (a payload's in slot order,
    /// duplicates kept, nulls left out)
    Columnar { field: String, split: core_codec_lucene::search::BinarySplit, render: ColumnarRender },
    /// VectorDVLeafFieldData: a dense_vector's vector, as an array
    /// (DocValueFormat.DENSE_VECTOR) or base64 (DocValueFormat.BINARY)
    Vector { field: String, dv: es_data::mapping::dense_vector::DenseVector, base64: bool },
    /// a runtime field's ScriptFieldData: its script's values of the
    /// fetched document, sorted as its ScriptDocValues, shown as `shown`
    /// shows its type's doc values
    Runtime { compiled: std::sync::Arc<crate::runtime_fields::Compiled>, shown: Box<DocValue> },
}

/// How a ColumNAR column's values print: as UTF-8 text (a keyword, a text,
/// the columnar _id), as an address (an ip's 16 bytes), or in base64 (a
/// binary field's, DocValueFormat.BINARY).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColumnarRender {
    Utf8,
    Ip,
    Base64,
}

impl DocValue {
    /// The field whose doc values the column reads (none for field data,
    /// flattened keys, the index name, vectors and runtime fields).
    fn read_field(&self) -> Option<&str> {
        match self {
            DocValue::Terms { field, .. }
            | DocValue::Long(field, _)
            | DocValue::Floating(field, ..)
            | DocValue::Scaled(field, ..)
            | DocValue::Boolean(field)
            | DocValue::GeoPoint(field)
            | DocValue::Date { field, .. }
            | DocValue::Binary(field)
            | DocValue::Tsid(field)
            | DocValue::RoutingHash(field)
            | DocValue::Range { field, .. }
            | DocValue::Columnar { field, .. } => Some(field),
            DocValue::TextFieldData { .. }
            | DocValue::Index(_)
            | DocValue::Flattened { .. }
            | DocValue::Vector { .. }
            | DocValue::Runtime { .. } => None,
        }
    }
}

/// One leaf's doc values of a field, by document.
pub(crate) enum LeafColumn {
    Numeric(Option<Vec<Vec<i64>>>),
    Terms(Option<(Vec<Vec<u64>>, Vec<Vec<u8>>)>),
    Binary(Option<Vec<Option<Vec<u8>>>>),
    /// binary doc values read through their split, per document
    Split(Option<Vec<Vec<Option<Vec<u8>>>>>),
    Constant,
    /// a runtime field's values, computed as each document is fetched
    Runtime,
}

/// The stored and doc-value fields of one index's hits.
#[derive(Debug)]
pub(crate) struct DocFieldsPlan {
    /// the name a stored field is shown under, the field whose stored
    /// values it shows (MappedFieldType.name(): a pass-through alias's
    /// source field) and how
    stored: Vec<(String, String, Display)>,
    doc_values: Vec<(String, DocValue)>,
    /// the `_size` metadata field (mapper-size) is asked for: a metadata
    /// field of the hit (SearchHit.metaFields), not one of its fields
    pub(crate) size: bool,
}

/// FieldTypeLookup.getMatchingFieldNames: every field for `*`, the fields
/// a simple pattern matches, else the name if a field has it. Metadata
/// fields are fields (the server's built-in ones, as get field mapping
/// lists them: DIVERGENCES D-0030); multi-fields too. Patterns resolve in
/// name order.
fn matching_field_names<'m>(mapping: &'m Mapping, pattern: &str) -> Vec<(String, Option<&'m FieldMapping>)> {
    let mut all: Vec<(String, Option<&FieldMapping>)> = Vec::new();
    for (fm, _) in mapped_fields(mapping) {
        all.push((fm.full_path.clone(), Some(fm)));
    }
    // the aliases (field aliases, pass-through aliases) are names of
    // FieldTypeLookup too, whose field type is their field's
    for (alias, target) in mapping.field_type_alias_paths() {
        let fm = mapping.lookup(&target);
        all.push((alias, fm));
    }
    for m in crate::get_field_mapping::METADATA_FIELDS {
        all.push((m.to_string(), None));
    }
    // the metadata mappers a time_series index registers
    if mapping.time_series.is_some() {
        for m in [es_data::document::TS_ROUTING_HASH_FIELD, es_data::document::TSID_FIELD] {
            all.push((m.to_string(), None));
        }
    }
    // the installed plugins' metadata mappers (mapper-size)
    if mapping.is_metadata_mapper(es_data::mapping::size::NAME) {
        all.push((es_data::mapping::size::NAME.to_string(), None));
    }
    if is_match_all_pattern(pattern) {
        all.sort_by(|a, b| a.0.cmp(&b.0));
        return all;
    }
    if is_simple_match_pattern(pattern) {
        let mut out: Vec<_> = all.into_iter().filter(|(n, _)| glob_match(pattern, n)).collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        return out;
    }
    let mut out: Vec<_> = all.into_iter().filter(|(n, _)| n == pattern).collect();
    // FieldTypeLookup.get: a key of a flattened field
    if out.is_empty() && mapping.flattened_child(pattern).is_some() {
        out.push((pattern.to_string(), None));
    }
    out
}

impl DocFieldsPlan {
    /// A plan that reads nothing yet.
    pub(crate) fn empty() -> DocFieldsPlan {
        DocFieldsPlan { stored: Vec::new(), doc_values: Vec::new(), size: false }
    }

    /// The stored fields the plan reads (StoredFieldsPhase's
    /// StoredFieldsSpec).
    pub(crate) fn stored_field_names(&self) -> impl Iterator<Item = &str> {
        self.stored.iter().map(|(_, field, _)| field.as_str()).chain(self.size.then_some(es_data::mapping::size::NAME))
    }

    /// FetchDocValuesPhase runs: doc values fields are asked for.
    pub(crate) fn has_doc_values(&self) -> bool {
        !self.doc_values.is_empty()
    }

    /// StoredFieldsPhase and FetchDocValuesPhase getProcessor over the
    /// index's mapping. The doc-value fields were resolved and counted by
    /// `resolve_doc_values` already; the fielddata of each is built here.
    pub(crate) fn create(
        mapping: &Mapping,
        index: &str,
        stored: Option<&StoredFieldsContext>,
        doc_values: &[FieldAndFormat],
        types: &crate::dsl::FieldMap,
    ) -> Result<Option<DocFieldsPlan>, EsException> {
        let mut plan = DocFieldsPlan { stored: Vec::new(), doc_values: Vec::new(), size: false };
        if let Some(names) = stored.filter(|s| s.fetch_fields).and_then(|s| s.field_names.as_ref()) {
            for pattern in names {
                // _id and _source are fetched anyway (the pattern itself)
                if pattern == "_id" || pattern == "_source" {
                    continue;
                }
                for (name, fm) in matching_field_names(mapping, pattern) {
                    // SizeFieldType: stored, shown as a metadata field
                    if name == es_data::mapping::size::NAME && fm.is_none() {
                        plan.size = true;
                        continue;
                    }
                    // a stored sparse_vector keeps term vectors, no stored
                    // field (FeatureField is never stored)
                    let Some(fm) = fm.filter(|f| f.store && !matches!(f.kind, LeafKind::SparseVector(_))) else { continue };
                    plan.stored.push((name, fm.full_path.clone(), display(fm)?));
                }
            }
        }
        let aliases = mapping.field_type_alias_paths();
        for f in resolve_doc_values(mapping, &types.runtime, doc_values) {
            // a runtime field (it shadows a mapped field of its name)
            if let Some(rt) = types.runtime.get(&f.field) {
                plan.doc_values.push((f.field.clone(), runtime_doc_values(rt, types, f.format.as_deref())?));
                continue;
            }
            // getFieldType: an alias reads its field, shown under the alias
            let read = aliases.get(&f.field).map_or(f.field.as_str(), String::as_str);
            let fetcher = match mapping.flattened_child(read) {
                Some((root, key)) => keyed_doc_values(mapping, root, key, f.format.as_deref())?,
                None => doc_value_fetcher(mapping, index, read, f.format.as_deref())?,
            };
            plan.doc_values.push((f.field.clone(), fetcher));
        }
        Ok((!plan.stored.is_empty() || !plan.doc_values.is_empty() || plan.size).then_some(plan))
    }

    /// The doc values the fields option's DocValueFetchers read (no
    /// format: DocValueFormat.RAW), named by field.
    pub(crate) fn for_fields(mapping: &Mapping, index: &str, fields: &[String]) -> Result<Option<DocFieldsPlan>, EsException> {
        let mut plan = DocFieldsPlan { stored: Vec::new(), doc_values: Vec::new(), size: false };
        for f in fields {
            plan.doc_values.push((f.clone(), doc_value_fetcher(mapping, index, f, None)?));
        }
        Ok((!plan.doc_values.is_empty()).then_some(plan))
    }

    /// The leaf columns the doc-value fields read; a text field's field
    /// data through the shard's field data cache when there is one.
    pub(crate) fn load_columns(
        &self,
        seg: &mut core_codec_lucene::reader::SegmentHandle,
        field_data: Option<&es_index::fielddata::FieldDataCache>,
    ) -> Result<Vec<LeafColumn>, EsException> {
        let internal = |e: core_codec_lucene::reader::BoxErr| EsException::internal(e.to_string());
        // field usage: the getter each column is read with
        let mut calls = Vec::new();
        for (_, dv) in &self.doc_values {
            match dv {
                DocValue::Vector { field, .. } if core_codec_lucene::reader_calls::has_vectors(seg, field) => {
                    calls.push(core_codec_lucene::reader_calls::ReaderCall::VectorValues(field.clone()))
                }
                dv => {
                    if let Some(f) = dv.read_field() {
                        let integral = matches!(
                            dv,
                            DocValue::Long(..) | DocValue::Scaled(..) | DocValue::Boolean(_) | DocValue::GeoPoint(_) | DocValue::Date { .. }
                        );
                        crate::field_usage::typed_field_data_calls(seg, f, integral, &mut calls);
                    }
                }
            }
        }
        crate::field_usage::calls(&calls);
        self.doc_values
            .iter()
            .map(|(_, dv)| {
                Ok(match dv {
                    DocValue::TextFieldData { field, filter } => {
                        let data = match field_data {
                            Some(cache) => cache.load(seg, field, *filter).map_err(EsException::from_error)?,
                            None => std::sync::Arc::new(es_index::fielddata::load_direct(seg, field, *filter).map_err(internal)?),
                        };
                        LeafColumn::Terms(Some((data.ords.clone(), data.terms.clone())))
                    }
                    DocValue::Terms { field, .. } | DocValue::Tsid(field) | DocValue::RoutingHash(field) => {
                        LeafColumn::Terms(seg.ordinal_dv_by_doc(field).map_err(internal)?)
                    }
                    DocValue::Flattened { root, layout, key } => LeafColumn::Terms(
                        crate::flattened_query::ordinals(seg, root, *layout, key.as_deref()).map_err(internal)?,
                    ),
                    DocValue::Long(field, _)
                    | DocValue::Floating(field, ..)
                    | DocValue::Scaled(field, ..)
                    | DocValue::Boolean(field)
                    | DocValue::GeoPoint(field)
                    | DocValue::Date { field, .. } => {
                        LeafColumn::Numeric(seg.numeric_dv_by_doc(field).map_err(internal)?)
                    }
                    DocValue::Binary(field) | DocValue::Range { field, .. } => {
                        LeafColumn::Binary(seg.binary_dv_by_doc(field).map_err(internal)?)
                    }
                    DocValue::Columnar { field, split, .. } => LeafColumn::Split(split.values_by_doc(seg, field).map_err(internal)?),
                    DocValue::Vector { field, dv, .. } => LeafColumn::Binary(
                        es_data::vector_value::vectors_by_doc(seg, field, dv).map_err(|e| match e {
                            es_data::vector_value::VectorsError::NotSupported(m) => EsException::not_supported(m),
                            es_data::vector_value::VectorsError::Read(m) => EsException::internal(m),
                        })?,
                    ),
                    DocValue::Index(_) => LeafColumn::Constant,
                    DocValue::Runtime { .. } => LeafColumn::Runtime,
                })
            })
            .collect()
    }

    /// The stored fields, then the doc-value fields, of one hit, as
    /// setDocumentField puts them (a doc-value field already there gets
    /// its values appended). `stored`: the hit's stored values by field
    /// name, in stored order.
    /// `seg`: the hit's segment, whose runtime fields' scripts run on
    /// the hit (None: a nested document, whose runtime fields are not
    /// served)
    pub(crate) fn fetch(
        &self,
        stored: &[(&str, &StoredValue)],
        columns: &[LeafColumn],
        doc: usize,
        seg: Option<&core_codec_lucene::reader::SegmentHandle>,
    ) -> Result<Vec<DocumentField>, EsException> {
        let mut out: Vec<DocumentField> = Vec::new();
        for (name, read, display) in &self.stored {
            let values: Vec<Fetched> =
                stored.iter().filter(|(n, _)| n == read).map(|(_, v)| display.show(v)).collect::<Result<_, _>>()?;
            if !values.is_empty() {
                // setDocumentField replaces a field given twice
                match out.iter_mut().find(|f| f.name == *name) {
                    Some(f) => f.values = values,
                    None => out.push(DocumentField { name: name.clone(), values, ignored: Vec::new() }),
                }
            }
        }
        for ((name, dv), column) in self.doc_values.iter().zip(columns) {
            let values = match dv {
                DocValue::Runtime { compiled, shown } => {
                    let Some(seg) = seg else {
                        return Err(EsException::not_supported(format!(
                            "docvalue_fields on runtime field [{name}] in nested inner hits is not supported yet"
                        )));
                    };
                    let emitted = compiled.leaf(seg).values(doc as i32).map_err(crate::runtime_fields::read_failure)?;
                    let column = match &**shown {
                        DocValue::Terms { .. } => {
                            let values = crate::runtime_fields::doc_bytes(emitted).map_err(crate::runtime_fields::read_failure)?;
                            LeafColumn::Terms(Some((vec![(0..values.len() as u64).collect()], values)))
                        }
                        _ => LeafColumn::Numeric(Some(vec![
                            crate::runtime_fields::doc_numerics(emitted).map_err(crate::runtime_fields::read_failure)?,
                        ])),
                    };
                    shown.fetch(&column, 0)?
                }
                _ => dv.fetch(column, doc)?,
            };
            match out.iter_mut().find(|f| f.name == *name) {
                Some(f) => f.values.extend(values),
                None => out.push(DocumentField { name: name.clone(), values, ignored: Vec::new() }),
            }
        }
        Ok(out)
    }
}

/// FetchDocValuesContext: each pattern's matching fields (unmapped ones
/// drop out), the last matching entry's format winning while the field
/// keeps its first place.
pub(crate) fn resolve_doc_values(
    mapping: &Mapping,
    runtime: &std::collections::BTreeMap<String, std::sync::Arc<crate::runtime_fields::RuntimeFieldType>>,
    fields: &[FieldAndFormat],
) -> Vec<FieldAndFormat> {
    let mut out: Vec<FieldAndFormat> = Vec::new();
    for f in fields {
        // the runtime fields are names of FieldTypeLookup too
        let mut names: Vec<String> = matching_field_names(mapping, &f.field).into_iter().map(|(n, _)| n).collect();
        let runtime_match = |n: &&String| match is_match_all_pattern(&f.field) || is_simple_match_pattern(&f.field) {
            true => glob_match(&f.field, n),
            false => **n == f.field,
        };
        let extra: Vec<String> = runtime.keys().filter(runtime_match).filter(|n| !names.contains(n)).cloned().collect();
        if !extra.is_empty() {
            names.extend(extra);
            if is_match_all_pattern(&f.field) || is_simple_match_pattern(&f.field) {
                names.sort();
            }
        }
        for name in names {
            let entry = FieldAndFormat { field: name.clone(), format: f.format.clone(), include_unmapped: f.include_unmapped };
            match out.iter_mut().find(|e| e.field == name) {
                Some(e) => *e = entry,
                None => out.push(entry),
            }
        }
    }
    out
}

/// A runtime field's doc values (AbstractScriptFieldType's
/// fielddataBuilder and docValueFormat): a keyword's strings, an ip's
/// addresses, a long's and a double's numbers (or a decimal format's
/// text), a date's text in its formatter (or the requested one), a
/// boolean's true and false.
fn runtime_doc_values(
    rt: &std::sync::Arc<crate::runtime_fields::RuntimeFieldType>,
    types: &crate::dsl::FieldMap,
    format: Option<&str>,
) -> Result<DocValue, EsException> {
    use es_data::mapping::runtime::RuntimeType;
    let field = rt.name.clone();
    let decimal = || -> Result<Option<&'static DecimalFormat>, EsException> {
        match format {
            Some(pattern) => crate::fetch_fields::decimal_format(pattern).map(Some).map_err(|e| match e {
                BuildError::Invalid(m) => EsException::illegal_argument(m),
                BuildError::NotSupported(m) => EsException::not_supported(m),
            }),
            None => Ok(None),
        }
    };
    let no_custom_format = || {
        EsException::illegal_argument(format!("Field [{field}] of type [{}] does not support custom formats", rt.ty.name()))
    };
    let shown = match rt.ty {
        RuntimeType::Keyword | RuntimeType::Ip | RuntimeType::Boolean if format.is_some() => return Err(no_custom_format()),
        RuntimeType::Keyword => DocValue::Terms { field: field.clone(), ip: false },
        RuntimeType::Ip => DocValue::Terms { field: field.clone(), ip: true },
        RuntimeType::Boolean => DocValue::Boolean(field.clone()),
        RuntimeType::Long => DocValue::Long(field.clone(), decimal()?),
        RuntimeType::Double => DocValue::Floating(field.clone(), FloatType::Double, decimal()?),
        RuntimeType::Date => {
            let printer = match format {
                None => rt.formatter.clone(),
                Some(custom) => custom_date_formatter(custom, rt.formatter.locale()).map_err(|e| match e {
                    BuildError::Invalid(m) => EsException::illegal_argument(m),
                    BuildError::NotSupported(m) => EsException::not_supported(m),
                })?,
            };
            DocValue::Date { field: field.clone(), printer, resolution: Resolution::Milliseconds }
        }
        RuntimeType::GeoPoint => {
            return Err(EsException::not_supported(format!("docvalue_fields on runtime field [{field}] of type [geo_point] is not supported yet")))
        }
        RuntimeType::Lookup | RuntimeType::Composite => {
            return Err(EsException::illegal_argument(crate::lookup_fields::no_fielddata(&field)))
        }
    };
    let compiled = crate::runtime_fields::Compiled::new(rt.clone(), types).map_err(crate::action::dsl_exception)?;
    Ok(DocValue::Runtime { compiled: std::sync::Arc::new(compiled), shown: Box::new(shown) })
}

/// FetchDocValuesContext's limit (IndexSettings.MAX_DOCVALUE_FIELDS_SEARCH_SETTING).
pub(crate) fn check_doc_value_limit(count: usize, max: usize) -> Result<(), EsException> {
    if count > max {
        return Err(EsException::illegal_argument(format!(
            "Trying to retrieve too many docvalue_fields. Must be less than or equal to: [{max}] but was [{count}]. \
             This limit can be set by changing the [index.max_docvalue_fields_search] index level setting."
        )));
    }
    Ok(())
}

fn display(fm: &FieldMapping) -> Result<Display, EsException> {
    Ok(match &fm.kind {
        // a flattened field stores nothing
        // a range stores Range.toString
        LeafKind::Text { .. }
        | LeafKind::SearchAsYouType { .. }
        | LeafKind::Keyword { .. }
        | LeafKind::MatchOnlyText
        | LeafKind::Flattened(_)
        | LeafKind::Join(_)
        | LeafKind::ParentId { .. }
        | LeafKind::Range { .. } => Display::Text,
        // Murmur3FieldType: the stored long as it is
        LeafKind::Number { .. } | LeafKind::TokenCount(_) | LeafKind::Murmur3 => Display::Integer,
        LeafKind::FloatingPoint { ty: FloatType::Double, .. } => Display::Double,
        LeafKind::FloatingPoint { .. } => Display::Float,
        LeafKind::ScaledFloat(sf) => Display::Scaled(sf.scaling_factor),
        LeafKind::Date { formatter, resolution, .. } => Display::Date(formatter, *resolution),
        LeafKind::Boolean { .. } => Display::Boolean,
        LeafKind::Ip { .. } => Display::Ip,
        LeafKind::Binary => Display::Binary,
        // FeatureField is never stored: no stored value reaches here
        LeafKind::SparseVector(_) | LeafKind::RankFeature(_) | LeafKind::RankFeatures { .. } => {
            return Err(EsException::internal(format!("the {} field [{}] stores no values", fm.kind.type_name(), fm.full_path)))
        }
        // a percolator field stores nothing itself (its query builder
        // field keeps doc values only)
        LeafKind::Percolator(_) => {
            return Err(EsException::internal(format!("the percolator field [{}] stores no values", fm.full_path)))
        }
        LeafKind::GeoPoint { .. } | LeafKind::DenseVector(_) | LeafKind::Completion(_) => {
            return Err(EsException::not_supported(format!(
                "the stored values of the [{}] field [{}] are not supported yet",
                fm.kind.type_name(),
                fm.full_path
            )))
        }
    })
}

impl Display {
    fn show(&self, v: &StoredValue) -> Result<Fetched, EsException> {
        let bad = || EsException::internal(format!("unexpected stored value {v:?} for a {self:?} field"));
        Ok(match (self, v) {
            (Display::Text, StoredValue::Str(s)) => Fetched::Str(s.clone()),
            (Display::Text, StoredValue::Binary(b)) => Fetched::Str(String::from_utf8_lossy(b).into_owned()),
            (Display::Integer, StoredValue::Int(n)) => Fetched::Long(*n as i64),
            (Display::Integer, StoredValue::Long(n)) => Fetched::Long(*n),
            (Display::Float, StoredValue::Float(f)) => Fetched::Float(*f),
            (Display::Double, StoredValue::Double(d)) => Fetched::Double(*d),
            (Display::Scaled(factor), StoredValue::Long(v)) => Fetched::Double(*v as f64 / factor),
            // DateFieldType.valueForDisplay: Resolution.toInstant, then the
            // field's formatter
            (Display::Date(f, resolution), StoredValue::Long(v)) => {
                Fetched::Str(crate::aggs::date_value_string_in(f, *v, *resolution).map_err(crate::action::dsl_exception)?)
            }
            (Display::Boolean, StoredValue::Str(s)) => match s.as_str() {
                "T" => Fetched::Bool(true),
                "F" => Fetched::Bool(false),
                _ => return Err(bad()),
            },
            (Display::Ip, StoredValue::Binary(b)) => {
                let bytes: &[u8; 16] = b.as_slice().try_into().map_err(|_| bad())?;
                Fetched::Str(es_data::inet::to_addr_string(es_data::inet::Addr::decode(bytes)))
            }
            (Display::Binary, StoredValue::Binary(b)) => Fetched::Str(crate::fetch_fields::base64_encode(b)),
            _ => return Err(bad()),
        })
    }
}

/// MappedFieldType.docValueFormat(format, null) and getForField(SEARCH).
fn doc_value_fetcher(mapping: &Mapping, index: &str, name: &str, format: Option<&str>) -> Result<DocValue, EsException> {
    let no_custom_format = |ty: &str| {
        EsException::illegal_argument(format!("Field [{name}] of type [{ty}] does not support custom formats"))
    };
    if mapping.time_series.is_some() {
        match name {
            es_data::document::TSID_FIELD if format.is_some() => {
                return Err(EsException::illegal_argument(format!("Field [{name}] of type [{name}] doesn't support formats.")))
            }
            es_data::document::TSID_FIELD => return Ok(DocValue::Tsid(name.to_string())),
            // its DocValueFormat whatever the format
            es_data::document::TS_ROUTING_HASH_FIELD => return Ok(DocValue::RoutingHash(name.to_string())),
            _ => {}
        }
    }
    // SizeFieldType (mapper-size): an integer's sorted numeric doc values
    if name == es_data::mapping::size::NAME && mapping.is_metadata_mapper(name) {
        return match format {
            Some(_) => Err(EsException::not_supported(format!(
                "the [format] option of [docvalue_fields] on the field [{name}] is not supported yet"
            ))),
            None => Ok(DocValue::Long(name.to_string(), None)),
        };
    }
    if crate::get_field_mapping::METADATA_FIELDS.contains(&name) {
        return match name {
            // SliceIdFieldMapper's field type
            "_id" if mapping.slice_enabled => Err(EsException::illegal_argument("Fielddata is not supported on [_id] field in slice-enabled indices.")),
            // TsidExtractingIdFieldMapper's field type
            "_id" if mapping.time_series.is_some() => Err(EsException::illegal_argument("Fielddata is not supported on [_id] field in [time_series] indices")),
            // ColumnarIdFieldType's BinaryIndexFieldData (its format:
            // MappedFieldType.docValueFormat's)
            "_id" if mapping.columnar_id() && format.is_some() => Err(no_custom_format("_id")),
            "_id" if mapping.columnar_id() => {
                Ok(DocValue::Columnar { field: "_id".into(), split: crate::dsl::columnar_id_split(), render: ColumnarRender::Utf8 })
            }
            "_id" => Err(EsException::illegal_argument(
                "Fielddata access on the _id field is disallowed, you can re-enable it by updating the dynamic cluster setting: indices.id_field_data.enabled",
            )),
            "_index" if format.is_some() => Err(no_custom_format("_index")),
            "_index" => Ok(DocValue::Index(index.to_string())),
            // SeqNoFieldMapper.UNSEARCHABLE: UnsearchableFieldType.fielddataBuilder
            "_seq_no" if mapping.seq_no_disabled => Err(EsException::illegal_argument(
                "Cannot query field [_seq_no]: _seq_no cannot be queried when [index.disable_sequence_numbers] is [true]",
            )),
            "_seq_no" | "_version" if format.is_some() => Err(EsException::not_supported(format!(
                "the [format] option of [docvalue_fields] on the field [{name}] is not supported yet"
            ))),
            "_seq_no" | "_version" => Ok(DocValue::Long(name.to_string(), None)),
            "_ignored" if format.is_some() => Err(no_custom_format("_ignored")),
            "_ignored" => Ok(DocValue::Terms { field: name.to_string(), ip: false }),
            other => Err(EsException::not_supported(format!(
                "the doc values of the metadata field [{other}] in [docvalue_fields] are not supported yet"
            ))),
        };
    }
    let fm = mapping.lookup(name).ok_or_else(|| EsException::internal(format!("no mapping for [{name}]")))?;
    let ty = fm.kind.field_type_name();
    let unsupported = || {
        EsException::not_supported(format!("the doc values of the [{ty}] field [{name}] in [docvalue_fields] are not supported yet"))
    };
    // DenseVectorFieldType.docValueFormat (VectorFormat.fromString), then
    // the element's fielddataBuilder (VectorIndexFieldData, whatever the
    // doc values: the vector index or the binary doc values)
    if let LeafKind::DenseVector(dv) = &fm.kind {
        let base64 = match format {
            None | Some("array") => false,
            Some("binary") => true,
            Some(other) => {
                return Err(EsException::illegal_argument(format!(
                    "Field [{name}] of type [{ty}] doesn't support format [{other}]. Supported formats are [array, binary]."
                )))
            }
        };
        return Ok(DocValue::Vector { field: fm.full_path.clone(), dv: (**dv).clone(), base64 });
    }
    // SparseVectorFieldType.fielddataBuilder
    // RankFeatureFieldType / RankFeaturesFieldType.fielddataBuilder
    if matches!(fm.kind, LeafKind::SparseVector(_) | LeafKind::RankFeature(_) | LeafKind::RankFeatures { .. }) {
        return Err(EsException::illegal_argument(format!(
            "[{}] fields do not support sorting, scripting or aggregating",
            fm.kind.type_name()
        )));
    }
    // docValueFormat runs first: it checks the format
    let mut decimal = None;
    let date_printer = match (&fm.kind, format) {
        (LeafKind::Date { formatter, .. }, None) => Some((*formatter).clone()),
        (LeafKind::Date { locale, .. }, Some(custom)) => Some(custom_date_formatter(custom, *locale).map_err(|e| match e {
            BuildError::Invalid(m) => EsException::illegal_argument(m),
            BuildError::NotSupported(m) => EsException::not_supported(m),
        })?),
        // RangeFieldType.docValueFormat: a date_range's formatter, or the
        // requested format with its locale
        (LeafKind::Range { ty: es_data::range::RangeType::Date, formatter, .. }, None) => Some((*formatter).clone()),
        (LeafKind::Range { ty: es_data::range::RangeType::Date, locale, .. }, Some(custom)) => {
            Some(custom_date_formatter(custom, *locale).map_err(|e| match e {
                BuildError::Invalid(m) => EsException::illegal_argument(m),
                BuildError::NotSupported(m) => EsException::not_supported(m),
            })?)
        }
        // NumberFieldType / TokenCountFieldType / ScaledFloatFieldType
        // .docValueFormat: DocValueFormat.Decimal, a DecimalFormat pattern
        (
            LeafKind::Number { .. } | LeafKind::TokenCount(_) | LeafKind::FloatingPoint { .. } | LeafKind::ScaledFloat(_),
            Some(pattern),
        ) => {
            decimal = Some(crate::fetch_fields::decimal_format(pattern).map_err(|e| match e {
                BuildError::Invalid(m) => EsException::illegal_argument(m),
                BuildError::NotSupported(m) => EsException::not_supported(m),
            })?);
            None
        }
        // BinaryFieldType.docValueFormat: DocValueFormat.BINARY, whatever the format
        (LeafKind::Binary, _) => None,
        (_, Some(_)) => return Err(no_custom_format(ty)),
        (_, None) => None,
    };
    // TextFieldType.fielddataBuilder, after docValueFormat: field data
    // when enabled
    // MatchOnlyTextFieldType.fielddataBuilder: its doc values, as text's
    if matches!(fm.kind, LeafKind::MatchOnlyText) && fm.doc_values {
        let split = if fm.columnar_text() { crate::dsl::columnar_split(false) } else { crate::dsl::separate_count_split() };
        return Ok(DocValue::Columnar { field: fm.full_path.clone(), split, render: ColumnarRender::Utf8 });
    }
    if let LeafKind::Text { .. } = fm.kind {
        // fieldDataFromDocValues: its binary doc values first
        if fm.doc_values {
            let split = if fm.columnar_text() { crate::dsl::columnar_split(false) } else { crate::dsl::separate_count_split() };
            return Ok(DocValue::Columnar { field: fm.full_path.clone(), split, render: ColumnarRender::Utf8 });
        }
        if !fm.echo.fielddata {
            return Err(EsException::illegal_argument(format!(
                "Fielddata is disabled on [{name}] in [{index}]. Text fields are not optimised for operations that require per-document field data like aggregations and sorting, so these operations are disabled by default. Please use a keyword field instead. Alternatively, set fielddata=true on [{name}] in order to load field data by uninverting the inverted index. Note that this can use significant memory."
            )));
        }
        let filter = match fm.echo.fielddata_frequency_filter {
            Some((min, max, min_segment_size)) => es_index::fielddata::FrequencyFilter { min, max, min_segment_size },
            None => es_index::fielddata::FrequencyFilter::default(),
        };
        return Ok(DocValue::TextFieldData { field: fm.full_path.clone(), filter });
    }
    // MatchOnlyTextFieldType.fielddataBuilder (no doc values here), after
    // docValueFormat
    if let LeafKind::MatchOnlyText = fm.kind {
        return Err(EsException::illegal_argument("match_only_text fields do not support sorting and aggregations"));
    }
    if !fm.doc_values {
        return Err(EsException::illegal_argument(format!(
            "Can't load fielddata on [{name}] because fielddata is unsupported on fields of type [{ty}]. Use doc values instead."
        )));
    }
    let field = fm.full_path.clone();
    Ok(match &fm.kind {
        // a ColumNAR keyword's BinaryIndexFieldData
        LeafKind::Keyword { .. } if fm.columnar_string().is_some() => {
            DocValue::Columnar { field, split: crate::dsl::columnar_split(fm.columnar_string().expect("a column")), render: ColumnarRender::Utf8 }
        }
        // BinaryFieldType.fielddataBuilder over a ColumNAR layout:
        // BytesBinaryIndexFieldData, each value under DocValueFormat.BINARY
        LeafKind::Binary if fm.columnar_binary().is_some() => DocValue::Columnar {
            field,
            split: crate::dsl::columnar_split(fm.columnar_binary().expect("a column")),
            render: ColumnarRender::Base64,
        },
        // IpFieldType.fielddataBuilder with binary doc values
        LeafKind::Ip { .. } if fm.binary_ip().is_some() => DocValue::Columnar { field, split: crate::dsl::ip_split(), render: ColumnarRender::Ip },
        LeafKind::Keyword { .. } => DocValue::Terms { field, ip: false },
        // JoinFieldType / ParentIdFieldType: SortedSetOrdinalsIndexFieldData
        // over their SORTED doc values
        LeafKind::Join(_) | LeafKind::ParentId { .. } => DocValue::Terms { field, ip: false },
        LeafKind::Ip { .. } => DocValue::Terms { field, ip: true },
        LeafKind::Number { .. } | LeafKind::TokenCount(_) => DocValue::Long(field, decimal),
        // LatLonPointIndexFieldData: LeafGeoPointFieldData.getBytesValues,
        // each point's GeoPoint.toString under DocValueFormat.RAW
        LeafKind::GeoPoint { .. } => DocValue::GeoPoint(field),
        // Murmur3FieldType: DocValueFormat.RAW over the hashes
        LeafKind::Murmur3 => DocValue::Long(field, None),
        LeafKind::FloatingPoint { ty, .. } => DocValue::Floating(field, *ty, decimal),
        LeafKind::ScaledFloat(sf) => DocValue::Scaled(field, sf.scaling_factor, decimal),
        LeafKind::Boolean { .. } => DocValue::Boolean(field),
        LeafKind::Date { resolution, .. } => {
            DocValue::Date { field, printer: date_printer.expect("a date printer"), resolution: *resolution }
        }
        LeafKind::Binary => DocValue::Binary(field),
        LeafKind::Range { ty, .. } => DocValue::Range { field, ty: *ty, printer: date_printer },
        // the root's own doc values, written when it indexes terms
        // (hasRootDocValues); else RootFlattenedFromKeyedFieldData
        LeafKind::Flattened(_) => {
            DocValue::Flattened { root: field, layout: mapping.flattened_layout(fm).expect("a flattened field"), key: None }
        }
        _ => return Err(unsupported()),
    })
}

/// KeyedFlattenedFieldType.docValueFormat and fielddataBuilder (the
/// field type's name is the keyed field's).
fn keyed_doc_values(mapping: &Mapping, root: &FieldMapping, key: &str, format: Option<&str>) -> Result<DocValue, EsException> {
    let field = format!("{}{}", root.full_path, crate::flattened_query::KEYED_FIELD_SUFFIX);
    if format.is_some() {
        return Err(EsException::illegal_argument(format!("Field [{field}] of type [flattened] does not support custom formats")));
    }
    if !root.doc_values {
        return Err(EsException::illegal_argument(format!(
            "Can't load fielddata on [{field}] because fielddata is unsupported on fields of type [flattened]. Use doc values instead."
        )));
    }
    let layout = mapping.flattened_layout(root).expect("a flattened field");
    Ok(DocValue::Flattened { root: root.full_path.clone(), layout, key: Some(key.to_string()) })
}

impl DocValue {
    fn fetch(&self, column: &LeafColumn, doc: usize) -> Result<Vec<Fetched>, EsException> {
        Ok(match (self, column) {
            (DocValue::Index(name), _) => vec![Fetched::Str(name.clone())],
            (DocValue::Tsid(_), LeafColumn::Terms(Some((ords, terms)))) => ords[doc]
                .iter()
                .map(|&o| {
                    es_data::time_series::format_tsid(&terms[o as usize]).map(Fetched::Str).ok_or_else(|| {
                        EsException::not_supported(
                            "a [_tsid] value that reads as a dimension map (as written before 8.13) is not supported yet",
                        )
                    })
                })
                .collect::<Result<_, _>>()?,
            (DocValue::RoutingHash(_), LeafColumn::Terms(Some((ords, terms)))) => ords[doc]
                .iter()
                .map(|&o| Fetched::Str(es_codec::uid::decode_id(&terms[o as usize])))
                .collect(),
            (DocValue::Flattened { .. }, LeafColumn::Terms(Some((ords, terms)))) => ords[doc]
                .iter()
                .map(|&o| Fetched::Str(String::from_utf8_lossy(&terms[o as usize]).into_owned()))
                .collect(),
            (DocValue::TextFieldData { .. }, LeafColumn::Terms(Some((ords, terms)))) => ords[doc]
                .iter()
                .map(|&o| Fetched::Str(String::from_utf8_lossy(&terms[o as usize]).into_owned()))
                .collect(),
            (DocValue::Terms { ip, .. }, LeafColumn::Terms(Some((ords, terms)))) => ords[doc]
                .iter()
                .map(|&o| {
                    let term = &terms[o as usize];
                    match <&[u8; 16]>::try_from(term.as_slice()) {
                        Ok(bytes) if *ip => Fetched::Str(es_data::inet::to_addr_string(es_data::inet::Addr::decode(bytes))),
                        _ => Fetched::Str(String::from_utf8_lossy(term).into_owned()),
                    }
                })
                .collect(),
            (_, LeafColumn::Numeric(Some(values))) => {
                let values = &values[doc];
                match self {
                    DocValue::Long(_, None) => values.iter().map(|&v| Fetched::Long(v)).collect(),
                    DocValue::Long(_, Some(f)) => values.iter().map(|&v| Fetched::Str(f.format_long(v))).collect(),
                    DocValue::Floating(_, ty, decimal) => values
                        .iter()
                        .map(|&v| {
                            let v = match ty {
                                FloatType::Double => sortable_long_to_double(v),
                                FloatType::Float => sortable_int_to_float(v as i32) as f64,
                                FloatType::HalfFloat => sortable_short_to_half_float(v as i16) as f64,
                            };
                            match decimal {
                                Some(f) => Fetched::Str(f.format_double(v)),
                                None => Fetched::Double(v),
                            }
                        })
                        .collect(),
                    DocValue::Scaled(_, factor, decimal) => {
                        let inverse = 1.0 / factor;
                        values
                            .iter()
                            .map(|&v| {
                                let v = v as f64 * inverse;
                                match decimal {
                                    Some(f) => Fetched::Str(f.format_double(v)),
                                    None => Fetched::Double(v),
                                }
                            })
                            .collect()
                    }
                    DocValue::Boolean(_) => values.iter().map(|&v| Fetched::Bool(v != 0)).collect(),
                    // FieldData.toString(MultiGeoPointValues): the strings
                    // of a document's points, sorted as bytes
                    // (SortingBinaryDocValues), not in the encoded order
                    DocValue::GeoPoint(_) => {
                        let mut points: Vec<String> = values
                            .iter()
                            .map(|&v| {
                                let lat = core_codec_lucene::geo_encoding::decode_latitude((v >> 32) as i32);
                                let lon = core_codec_lucene::geo_encoding::decode_longitude(v as i32);
                                format!("{}, {}", es_data::java_fmt::java_double(lat), es_data::java_fmt::java_double(lon))
                            })
                            .collect();
                        points.sort_unstable();
                        points.into_iter().map(Fetched::Str).collect()
                    }
                    // DocValueFormat.DateTime.format: Long.MIN_VALUE and
                    // Long.MAX_VALUE (the sort's missing values) print null
                    DocValue::Date { printer, resolution, .. } => values
                        .iter()
                        .map(|&v| {
                            if v == i64::MIN || v == i64::MAX {
                                return Ok(Fetched::Source(crate::update::Value::Null));
                            }
                            crate::aggs::date_value_string_in(printer, v, *resolution)
                                .map(Fetched::Str)
                                .map_err(crate::action::dsl_exception)
                        })
                        .collect::<Result<_, _>>()?,
                    _ => Vec::new(),
                }
            }
            (DocValue::Columnar { render, .. }, LeafColumn::Split(Some(values))) => match values[doc].is_empty() {
                false => {
                    let mut values: Vec<Vec<u8>> = values[doc].iter().flatten().cloned().collect();
                    // SortingArrayOrderBinaryDocValues: an ip's values in
                    // byte order, duplicates kept
                    if *render == ColumnarRender::Ip {
                        values.sort();
                    }
                    values
                        .into_iter()
                        .map(|v| match (render, <&[u8; 16]>::try_from(v.as_slice())) {
                            (ColumnarRender::Ip, Ok(bytes)) => {
                                Fetched::Str(es_data::inet::to_addr_string(es_data::inet::Addr::decode(bytes)))
                            }
                            (ColumnarRender::Base64, _) => Fetched::Str(crate::fetch_fields::base64_encode(&v)),
                            _ => Fetched::Str(String::from_utf8_lossy(&v).into_owned()),
                        })
                        .collect()
                }
                true => Vec::new(),
            },
            (DocValue::Range { ty, printer, .. }, LeafColumn::Binary(Some(values))) => match &values[doc] {
                Some(bytes) => {
                    use crate::update::{JMap, Value};
                    use es_data::range::Bound;
                    let ranges = es_data::range::decode_ranges(*ty, bytes).map_err(EsException::internal)?;
                    let bound = |b: Bound| -> Result<Value, EsException> {
                        Ok(match b {
                            Bound::Long(v) if *ty == es_data::range::RangeType::Date => {
                                let p = printer.as_ref().expect("a date_range printer");
                                Value::Str(
                                    crate::aggs::date_value_string_in(p, v, Resolution::Milliseconds)
                                        .map_err(crate::action::dsl_exception)?,
                                )
                            }
                            Bound::Int(v) => Value::Integer(v.to_string()),
                            Bound::Long(v) => Value::Integer(v.to_string()),
                            Bound::Float(f) => Value::Raw(es_data::java_fmt::java_float(f)),
                            Bound::Double(d) => Value::Double(d),
                            Bound::Ip(b) => Value::Str(es_data::inet::to_addr_string(es_data::inet::Addr::decode(&b))),
                        })
                    };
                    let mut out = Vec::with_capacity(ranges.len());
                    for r in ranges {
                        let gte = if r.from == ty.min_value() { Value::Null } else { bound(r.from)? };
                        let lte = if r.to == ty.max_value() { Value::Null } else { bound(r.to)? };
                        let entries = vec![("gte".to_string(), gte), ("lte".to_string(), lte)];
                        out.push(Fetched::Source(Value::Map(JMap { entries, hashed: false })));
                    }
                    out
                }
                None => Vec::new(),
            },
            (DocValue::Vector { dv, base64, .. }, LeafColumn::Binary(Some(values))) => match &values[doc] {
                Some(bytes) if *base64 => vec![Fetched::Str(crate::fetch_fields::base64_encode(&vector_binary(dv, bytes)))],
                Some(bytes) => match es_data::vector_value::doc_value_json(dv, bytes) {
                    Some(json) => vec![Fetched::Source(crate::update::Value::Raw(json))],
                    None => Vec::new(),
                },
                None => Vec::new(),
            },
            (DocValue::Binary(_), LeafColumn::Binary(Some(values))) => match &values[doc] {
                Some(bytes) => binary_values(bytes)?
                    .into_iter()
                    .map(|v| Fetched::Str(crate::fetch_fields::base64_encode(v)))
                    .collect(),
                None => Vec::new(),
            },
            // a segment without the field's doc values
            _ => Vec::new(),
        })
    }
}

/// The bytes the BINARY format encodes of a vector as vectors_by_doc reads
/// it: FloatDocValues' float elements (a bfloat16 vector's widened)
/// written big endian; ByteDocValues' bytes as they are.
fn vector_binary(dv: &es_data::mapping::dense_vector::DenseVector, bytes: &[u8]) -> Vec<u8> {
    use es_data::mapping::dense_vector::ElementType;
    let dims = dv.dims.unwrap_or(0).max(0) as usize;
    let length = es_data::vector_value::vector_length(dv.element_type, dims);
    let indexed = dv.similarity.is_some();
    match dv.element_type {
        ElementType::Float | ElementType::Bfloat16 if dv.element_type == ElementType::Float || indexed => bytes
            .chunks_exact(4)
            .take(length)
            .flat_map(|p| f32::from_le_bytes([p[0], p[1], p[2], p[3]]).to_be_bytes())
            .collect(),
        ElementType::Float | ElementType::Bfloat16 => bytes
            .chunks_exact(2)
            .take(length)
            .flat_map(|p| es_data::vector_value::bfloat16_to_float(u16::from_le_bytes([p[0], p[1]])).to_be_bytes())
            .collect(),
        ElementType::Byte | ElementType::Bit => bytes.iter().take(length).copied().collect(),
    }
}

/// CustomBinaryDVLeafFieldData's reading of a document's value: a vint
/// count, then each value as a vint length and its bytes.
fn binary_values(bytes: &[u8]) -> Result<Vec<&[u8]>, EsException> {
    let corrupt = |e: core_codec_lucene::CorruptIndex| EsException::internal(e.to_string());
    let mut input = core_codec_lucene::input::ByteSliceInput::new(bytes);
    let count = input.read_vint().map_err(corrupt)? as usize;
    let mut out = Vec::with_capacity(count.min(bytes.len()));
    for _ in 0..count {
        let length = input.read_vint().map_err(corrupt)? as usize;
        out.push(input.read_bytes(length).map_err(corrupt)?);
    }
    Ok(out)
}

/// The order of a hit's `fields` (SearchHit.documentFields, a HashMap):
/// the stored and doc-value fields put one at a time into a new map, then
/// the `fields` option's map put all at once (`fetched`, in that map's
/// iteration order; putAll pre-sizes a map that has no table yet). A
/// name in both keeps its first place and the `fields` option's values.
/// A `serialized` hit is read back into a map sized for its fields
/// (StreamInput.readMapValues: Maps.newMapWithExpectedSize), filled in
/// the first map's order.
pub(crate) fn hit_fields(early: Vec<DocumentField>, fetched: Vec<DocumentField>, serialized: bool) -> Vec<DocumentField> {
    let mut map = JavaHashSet::new();
    let mut by_name: Vec<DocumentField> = Vec::with_capacity(early.len() + fetched.len());
    for f in early {
        map.insert(&f.name);
        by_name.push(f);
    }
    if !fetched.is_empty() {
        if by_name.is_empty() {
            // putAll into a map without a table pre-sizes it
            map = JavaHashSet::with_capacity((fetched.len() as f64 / 0.75).ceil() as usize);
        } else {
            map.grow_for_put_all(fetched.len());
        }
        for f in fetched {
            map.insert(&f.name);
            match by_name.iter_mut().find(|x| x.name == f.name) {
                Some(x) => *x = f,
                None => by_name.push(f),
            }
        }
    }
    if serialized && !map.is_empty() {
        // Maps.capacity: n + 1 below two, else (int) (n / 0.75 + 1.0)
        let n = map.len();
        let capacity = if n < 2 { n + 1 } else { (n as f64 / 0.75 + 1.0) as usize };
        let mut copy = JavaHashSet::with_capacity(capacity);
        for k in map.iter() {
            copy.insert(k);
        }
        map = copy;
    }
    let mut slots: Vec<Option<DocumentField>> = by_name.into_iter().map(Some).collect();
    map.iter()
        .map(|name| {
            let i = slots.iter().position(|s| s.as_ref().is_some_and(|f| f.name == name)).expect("each field once");
            slots[i].take().expect("each field once")
        })
        .collect()
}

/// ShardGetService.normalizeFetchSourceContent: a get fetches the source
/// it was asked for; without such a request, when it names no stored
/// field or names `_source` among them (`Some(false)`: not fetched).
pub(crate) fn get_fetch_source(fetch: Option<&FetchSourceContext>, stored: Option<&[String]>) -> Option<FetchSourceContext> {
    match (fetch, stored) {
        (Some(f), _) => Some(f.clone()),
        (None, None) => None,
        (None, Some(names)) if names.iter().any(|n| n == "_source") => None,
        (None, Some(_)) => Some(FetchSourceContext::of(false, Vec::new(), Vec::new())),
    }
}

/// The fields of a get's result (GetResult.metaFields and
/// documentFields), each in its HashMap's order.
#[derive(Debug, Default)]
pub(crate) struct GetFields {
    pub meta: Vec<DocumentField>,
    pub doc: Vec<DocumentField>,
}

/// ShardGetService.innerGetFetch for a found document: a requested name
/// that is an object fails the get; with neither the source nor a stored
/// field to load, nothing is read (StoredFieldLoader.empty: not even
/// _routing); otherwise the stored values of the requested fields and of
/// _routing, as the fields visitor collects them (a HashMap filled by
/// computeIfAbsent, value by value in stored order), each shown through
/// its type (unmapped names drop out), metadata fields apart; then
/// _ignored from its doc values when asked for. `stored`: the document's
/// stored fields other than _id and _source (read when names were
/// given); `routing`: its _routing; `slice`: a slice-enabled index's
/// slice, always shown as the `_slice` metadata field.
pub(crate) fn get_fields(
    mapping: &Mapping,
    requested: Option<&[String]>,
    fetch_source: bool,
    stored: &[(String, StoredValue)],
    routing: Option<&str>,
    slice: Option<&str>,
    ignored: &[String],
) -> Result<GetFields, EsException> {
    for name in requested.unwrap_or_default() {
        if mapping.lookup(name).is_none() && !name.is_empty() && mapping.object(name).is_some() {
            return Err(EsException::illegal_argument(format!("field [{name}] isn't a leaf field")));
        }
    }
    if !fetch_source && requested.is_none_or(|r| r.is_empty()) {
        let mut out = GetFields::default();
        if let Some(s) = slice {
            out.meta.push(slice_field(s));
        }
        return Ok(out);
    }
    let routing_only: Vec<(String, StoredValue)>;
    let (requested, stored) = match requested {
        Some(names) => (names, stored),
        None => {
            routing_only = routing.map(|r| ("_routing".to_string(), StoredValue::Str(r.to_string()))).into_iter().collect();
            (&[][..], &routing_only[..])
        }
    };
    let needed = |n: &str| n == "_routing" || requested.iter().any(|r| r == n);
    let mut visited = JavaHashSet::new();
    for (name, _) in stored.iter().filter(|(n, _)| needed(n)) {
        visited.compute_if_absent(name);
    }
    let values_of = |name: &str, display: &Display| -> Result<Vec<Fetched>, EsException> {
        stored.iter().filter(|(n, _)| n == name).map(|(_, v)| display.show(v)).collect()
    };
    let (mut meta, mut doc) = (JavaHashSet::new(), JavaHashSet::new());
    let mut out = GetFields::default();
    for name in visited.iter() {
        // _ignored is read from its doc values (indices since 8.15)
        if name == "_ignored" {
            continue;
        }
        // SizeFieldMapper's field type (mapper-size): an integer
        if name == es_data::mapping::size::NAME && mapping.is_metadata_mapper(name) {
            meta.insert(name);
            out.meta.push(DocumentField { name: name.to_string(), values: values_of(name, &Display::Integer)?, ignored: Vec::new() });
        } else if crate::get_field_mapping::METADATA_FIELDS.contains(&name) {
            // _routing, the one stored metadata field visited here
            meta.insert(name);
            out.meta.push(DocumentField { name: name.to_string(), values: values_of(name, &Display::Text)?, ignored: Vec::new() });
        } else if let Some(fm) = mapping.lookup(name) {
            doc.insert(name);
            out.doc.push(DocumentField { name: name.to_string(), values: values_of(name, &display(fm)?)?, ignored: Vec::new() });
        }
    }
    if requested.iter().any(|r| r == "_ignored") && !ignored.is_empty() {
        meta.insert("_ignored");
        let values = ignored.iter().map(|s| Fetched::Str(s.clone())).collect();
        out.meta.push(DocumentField { name: "_ignored".to_string(), values, ignored: Vec::new() });
    }
    // ShardGetService: a slice-enabled index surfaces its slice (the
    // _routing doc values) as `_slice`, and never `_routing`
    if let Some(s) = slice {
        meta.insert(es_data::slice::FIELD_NAME);
        out.meta.push(slice_field(s));
    }
    let order = |set: &JavaHashSet, fields: Vec<DocumentField>| -> Vec<DocumentField> {
        let mut slots: Vec<Option<DocumentField>> = fields.into_iter().map(Some).collect();
        set.iter()
            .map(|n| {
                let i = slots.iter().position(|s| s.as_ref().is_some_and(|f| f.name == n)).expect("each field once");
                slots[i].take().expect("each field once")
            })
            .collect()
    };
    Ok(GetFields { meta: order(&meta, out.meta), doc: order(&doc, out.doc) })
}

/// The `_slice` metadata field of a get
fn slice_field(slice: &str) -> DocumentField {
    DocumentField { name: es_data::slice::FIELD_NAME.to_string(), values: vec![Fetched::Str(slice.to_string())], ignored: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(json: &str) -> JNode {
        es_data::json::parse(json.as_bytes()).unwrap()
    }

    #[test]
    fn stored_fields_context_parses() {
        let none = StoredFieldsContext::from_xcontent(&node(r#""_none_""#)).unwrap();
        assert!(!none.fetch_fields && none.field_names.is_none());
        let list = StoredFieldsContext::from_xcontent(&node(r#"["a", 5, true]"#)).unwrap();
        assert_eq!(list.field_names, Some(vec!["a".to_string(), "5".to_string(), "true".to_string()]));
        let e = StoredFieldsContext::from_xcontent(&node(r#"["a", "_none_"]"#)).unwrap_err();
        assert_eq!(e.reason, "cannot combine _none_ with other fields");
        let e = StoredFieldsContext::from_xcontent(&node("5")).unwrap_err();
        assert_eq!(e.reason, "Expected [VALUE_STRING] or [START_ARRAY] in [stored_fields] but found [VALUE_NUMBER]");
        assert!(StoredFieldsContext::from_xcontent(&node("[]")).unwrap().has_names());
        assert_eq!(StoredFieldsContext::from_rest_request(Some("a,b".into())).unwrap().unwrap().field_names.unwrap().len(), 2);
    }

    #[test]
    fn validation() {
        let none = StoredFieldsContext { fetch_fields: false, field_names: None };
        assert_eq!(validation_errors(Some(&none), Some(true), true).len(), 2);
        assert!(validation_errors(Some(&none), Some(false), false).is_empty());
    }

    #[test]
    fn get_fields_split_metadata_and_follow_their_maps() {
        let mapping = Mapping::parse(&serde_json::json!({"properties": {
            "k": {"type": "keyword", "store": true}, "l": {"type": "long", "store": true},
            "o": {"properties": {"x": {"type": "keyword", "store": true}}},
        }}))
        .unwrap();
        let stored = vec![
            ("_routing".to_string(), StoredValue::Str("r".into())),
            ("l".to_string(), StoredValue::Long(3)),
            ("k".to_string(), StoredValue::Str("a".into())),
            ("l".to_string(), StoredValue::Long(1)),
        ];
        let names = |fields: &[DocumentField]| fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        let asked = ["l".to_string(), "k".to_string(), "_ignored".to_string(), "nope".to_string()];
        let got = get_fields(&mapping, Some(&asked), false, &stored, Some("r"), None, &["x".to_string()]).unwrap();
        assert_eq!(names(&got.meta), vec!["_routing", "_ignored"]);
        assert_eq!(names(&got.doc), vec!["k", "l"]);
        assert!(matches!(got.doc[1].values[..], [Fetched::Long(3), Fetched::Long(1)]));
        // the routing comes along unasked, unless nothing is loaded
        assert_eq!(names(&get_fields(&mapping, Some(&[]), true, &stored, Some("r"), None, &[]).unwrap().meta), vec!["_routing"]);
        assert_eq!(names(&get_fields(&mapping, None, true, &[], Some("r"), None, &[]).unwrap().meta), vec!["_routing"]);
        assert!(get_fields(&mapping, Some(&[]), false, &stored, Some("r"), None, &[]).unwrap().meta.is_empty());
        assert!(get_fields(&mapping, None, false, &[], Some("r"), None, &[]).unwrap().meta.is_empty());
        // an object fails the get
        let e = get_fields(&mapping, Some(&["o".to_string()]), false, &stored, None, None, &[]).unwrap_err();
        assert_eq!(e.reason, "field [o] isn't a leaf field");
        // computeIfAbsent puts a new key at the head of its bucket: four
        // names of one bucket come back reversed
        let four: Vec<(String, StoredValue)> =
            ["t", "d", "T", "D"].iter().map(|n| (n.to_string(), StoredValue::Str("v".into()))).collect();
        let m = Mapping::parse(&serde_json::json!({"properties": {
            "t": {"type": "keyword"}, "d": {"type": "keyword"}, "T": {"type": "keyword"}, "D": {"type": "keyword"},
        }}))
        .unwrap();
        let asked: Vec<String> = ["t", "d", "T", "D"].iter().map(|s| s.to_string()).collect();
        assert_eq!(names(&get_fields(&m, Some(&asked), false, &four, None, None, &[]).unwrap().doc), vec!["D", "T", "d", "t"]);
        // the source of a get naming stored fields
        assert!(get_fetch_source(None, None).is_none());
        assert!(get_fetch_source(None, Some(&["_source".to_string()])).is_none());
        assert_eq!(get_fetch_source(None, Some(&[])).map(|f| f.fetch), Some(false));
    }

    #[test]
    fn hit_field_order_is_the_hit_map() {
        let f = |n: &str| DocumentField { name: n.into(), values: vec![Fetched::Long(1)], ignored: Vec::new() };
        // without early fields: the fetched map put into a pre-sized table
        let names: Vec<String> = hit_fields(Vec::new(), vec![f("b"), f("a")], false).into_iter().map(|d| d.name).collect();
        assert_eq!(names, vec!["a", "b"]);
        // put one at a time: 16 buckets ("k2" and "ip" share a hash; a
        // table pre-sized for six would put "i" first)
        let six = ["k2", "l", "i", "d", "b", "ip"].map(f).to_vec();
        let names: Vec<String> = hit_fields(six, Vec::new(), false).into_iter().map(|d| d.name).collect();
        assert_eq!(names, vec!["b", "d", "k2", "ip", "i", "l"]);
        // serialized: two fields read back into 4 buckets, three into 8
        let names: Vec<String> = hit_fields(vec![f("k"), f("l")], Vec::new(), true).into_iter().map(|d| d.name).collect();
        assert_eq!(names, vec!["l", "k"]);
        let three = vec![f("l"), f("k2"), f("k")];
        let names: Vec<String> = hit_fields(three, Vec::new(), true).into_iter().map(|d| d.name).collect();
        assert_eq!(names, vec!["k", "l", "k2"]);
        // a name in both keeps one place and the later values
        let mut late = f("a");
        late.values = vec![Fetched::Long(2)];
        let merged = hit_fields(vec![f("a"), f("c")], vec![late], false);
        assert_eq!(merged.len(), 2);
        assert!(matches!(merged.iter().find(|d| d.name == "a").unwrap().values[0], Fetched::Long(2)));
    }
}
