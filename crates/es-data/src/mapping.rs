// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (scriptParam, onScriptErrorParam,
//     addScriptValidation), NumberFieldMapper.java (NumberType.compile: long and double only),
//     server/src/main/java/org/elasticsearch/script/Script.java (parse, build, toXContent, toString)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (Builder parameters and validators, getShingleFieldName, Defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/ParseFieldLimits.java (checkFieldNameLength, at the
//     sites of ObjectMapper.TypeParser and TypeParsers.parseMultiField)
//   server/src/main/java/org/elasticsearch/index/mapper/ObjectMapper.java (Subobjects.from, Builder.buildMappers, flattenBuildersIfNeeded,
//     asFlattenedFieldBuilders, ensureBuilderFlattenable, the nested-prefix check)
//   server/src/main/java/org/elasticsearch/index/mapper/PassThroughObjectMapper.java (TypeParser, Builder.add, Builder.build, checkForDuplicatePriorities)
//   server/src/main/java/org/elasticsearch/index/mapper/MapperBuilderContext.java (parentObjectContainsDimensions)
//   server/src/main/java/org/elasticsearch/index/mapper/PrefixProperties.java, RootObjectMapper.java (prefix_properties: processField,
//     parsePrefixDynamic/Passthrough/Enabled, resolveDynamic, canRetainUnmappedFields)
//   server/src/main/java/org/elasticsearch/index/mapper/PassThroughFieldSource.java, MappingLookup.java, FieldTypeLookup.java (the pass-through aliases)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldAliasMapper.java (field aliases: TypeParser, Builder.mergeWith, validate),
//     MappingLookup.java and FieldTypeLookup.java (the aliases' names and checks, getDynamicField)
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentParserContext.java (addDynamicMapper below subobjects false)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (Builder.getParameters, the doc_values default)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
//   server/src/main/java/org/elasticsearch/index/mapper/MappingParser.java
//   server/src/main/java/org/elasticsearch/index/mapper/ObjectMapper.java (TypeParser, dotted names,
//     the fields each property claims: MappingParserContext.tryAddFields)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (parameter parsing, MultiFields order)
//   server/src/main/java/org/elasticsearch/index/mapper/KeywordFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java (parameters, defaults, PrefixConfig,
//     parsePrefixConfig, the index_prefixes and index_phrases build checks)
//   server/src/main/java/org/elasticsearch/index/mapper/NumberFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/DateFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/BooleanFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/IpFieldMapper.java (parameters, defaults, null_value)
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryFieldMapper.java (parameters, defaults)
//   server/src/main/java/org/elasticsearch/index/mapper/GeoPointFieldMapper.java (parameters, validators)
//   server/src/main/java/org/elasticsearch/index/mapper/RangeFieldMapper.java (parameters, setupFieldType)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java (lenient values)
//   server/src/main/java/org/elasticsearch/index/mapper/RootObjectMapper.java (root parameters)
//   server/src/main/java/org/elasticsearch/index/mapper/TypeParsers.java (multi-fields, copy_to, meta)
//   server/src/main/java/org/elasticsearch/index/mapper/MapperService.java ("Failed to parse mapping";
//     doMerge: a mapping update's builders merge before they build; getEagerGlobalOrdinalsFields),
//     MappingParser.java (parseToBuilder)
//   server/src/main/java/org/elasticsearch/index/mapper/Mapper.java (SourceKeepMode)
//   server/src/main/java/org/elasticsearch/index/mapper/MetadataFieldMapper.java (config must be an object,
//     Builder.parseMetadataField, FixedTypeParser)
//   server/src/main/java/org/elasticsearch/index/mapper/RoutingFieldMapper.java (Builder parameters)
//   server/src/main/java/org/elasticsearch/index/mapper/SourceFieldMapper.java (Builder parameters, isDefault,
//     enabled, stored, buildSourceFilter), MappingLookup.java (isSourceEnabled)
//   server/src/main/java/org/elasticsearch/index/mapper/DataStreamTimestampFieldMapper.java (Builder)
//   server/src/main/java/org/elasticsearch/index/mapper/IdFieldMapper.java (PARSER), ProvidedIdFieldMapper.java (Builder, Mode)
//   (FieldMapper.java also: the non-columnar doc_values parameter; CopyTo and validate's copy_to checks;
//   ObjectMapper.findParentMapper; FieldTypeLookup.getCopyToDestinationFields)
//   server/src/main/java/org/elasticsearch/index/analysis/AnalysisRegistry.java (built-in analyzers)
//   server/src/main/java/org/elasticsearch/indices/analysis/PreBuiltAnalyzers.java
//   modules/analysis-common/src/main/java/org/elasticsearch/analysis/common/CommonAnalysisPlugin.java
//   server/src/main/java/org/elasticsearch/index/similarity/SimilarityService.java (built-in similarities)
//   server/src/main/java/org/elasticsearch/common/Numbers.java (exact int conversions)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (syntheticVectorFields)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingBuilder.java (isSourceSynthetic under columnar_stored)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedObjectMapper.java (TypeParser, Builder.build)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedLookup.java (getNestedParent)
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesParams.java (dimensionParam,
//     metricParam; the field mappers' doValidate: dimensions in nested fields)
//   server/src/main/java/org/elasticsearch/index/mapper/ParseFieldLimits.java (nested fields limit)
//   server/src/main/java/org/elasticsearch/index/mapper/flattened/FlattenedFieldMapper.java (Builder parameters, build,
//     parseProperties and ALLOWED_SUB_FIELD_TYPES, iterator, getTotalFieldsCount)
//   server/src/main/java/org/elasticsearch/index/mapper/flattened/FlattenedFieldMapper.java (usesBinaryDocValues,
//     hasRootDocValues, usesArrayOrderBinaryDocValues, preserve_leaf_arrays' default, the indexed default,
//     maxKeyedValueLength), Mapper.java (IgnoreAbove.limit), index/IndexSettings.java (maxValueLength)
//   (FieldMapper.java also: Parameter.indexParam, useTimeSeriesDocValuesSkippers; the number, date and
//     geo_point mappers' index defaults and indexType(): the index-mode dependent parts)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (Builder: the store default,
//     isExcludeSourceVectorsFinal; PARSER notInMultiFields)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (vectorEmbeddingFields)
//   server/src/main/java/org/elasticsearch/index/mapper/SeqNoFieldMapper.java (sequence numbers disabled)
//
// Failures surface in Elasticsearch's order: parameters in the order the
// (HashMap-ordered) mapping holds them, each failing as it is parsed, then
// each field's validate(), then build-time checks once the whole mapping is
// parsed; a setting this port does not support yet is reported only for a
// mapping Elasticsearch would accept (Pending).
//
// The mapping model for the field types the write path supports: object,
// text, keyword, long, integer, short, byte, float, double, date, boolean,
// ip, binary, geo_point, dense_vector (its parameters: mapping/dense_vector.rs).
// Every parameter ES accepts for these types is either honoured or rejected
// with an explicit "not supported yet" error; unknown parameters and types
// fail the way ES fails them. Multi-fields are kept sorted by full path
// (MultiFields sorts its mappers so), object properties by name.
//
// JVM artifact not carried over: the Parameter<T> builder machinery. A
// dynamic update adds mappers at paths the mapping does not have
// (merge_dynamic); a put-mapping update merges a parsed mapping into this
// model (mapping_merge.rs), which records each mapper's parse position for
// the order Elasticsearch's HashMaps of builders visit them in.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;

use crate::analysis::{AnalysisMode, IndexAnalyzers, Resolved};
use crate::date::{DateFormatter, FormatError};
use crate::java_time::Locale;

/// Lucene IndexWriter.MAX_TERM_LENGTH, the keyword preflight limit.
pub mod completion;
pub mod dense_vector;
pub mod dynamic_template;
pub mod runtime;
pub mod rank_feature;
pub mod join;
pub mod annotated_text;
pub mod murmur3;
pub mod percolator;
pub mod scaled_float;
pub mod size;
pub mod sparse_vector;
pub mod token_count;

pub const MAX_TERM_LENGTH: usize = 32766;
/// TextFieldMapper.Defaults.POSITION_INCREMENT_GAP
pub const POSITION_INCREMENT_GAP: u32 = 100;
/// The default date format.
pub const DEFAULT_DATE_FORMAT: &str = "strict_date_optional_time||epoch_millis";

#[derive(Debug, Clone)]
pub struct MappingError {
    /// mapper_parsing_exception, or feature_not_supported for valid ES
    /// mappings this port does not handle yet (COMPATIBILITY §5)
    pub error_type: &'static str,
    pub reason: String,
    /// Type of the exception MapperService wrapped into "Failed to parse
    /// mapping: ..." (mapper_parsing_exception, or illegal_argument_exception
    /// for field-name validation).
    pub cause_type: &'static str,
    /// The causes of that exception, outermost first (type, reason).
    pub nested: Vec<(&'static str, String)>,
    /// That exception in full, when it carries more than a type and a
    /// reason (a script's compile error): replaces cause_type and nested.
    pub detail: Option<Box<ErrorCause>>,
}

/// An exception in full, as the REST layer renders it.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorCause {
    pub error_type: String,
    /// None: a Java exception without a message
    pub reason: Option<String>,
    /// an ElasticsearchException (as opposed to a plain Java exception)
    pub is_elasticsearch: bool,
    /// the fields the exception renders itself, as rendered JSON members
    pub own_xcontent: Option<String>,
    pub caused_by: Option<Box<ErrorCause>>,
}

impl MappingError {
    pub fn parse(reason: impl Into<String>) -> Self {
        MappingError {
            error_type: "mapper_parsing_exception",
            reason: reason.into(),
            cause_type: "mapper_parsing_exception",
            nested: Vec::new(),
            detail: None,
        }
    }
    /// An IllegalArgumentException wrapped by MapperService.
    pub fn parse_iae(reason: impl Into<String>) -> Self {
        MappingError { cause_type: "illegal_argument_exception", ..Self::parse(reason) }
    }
    /// An exception thrown while the parsed mapping is built (after
    /// MapperService.parseMapping returned, so not wrapped in its "Failed
    /// to parse mapping: ..."): reported alone, without a cause. Its
    /// cause_type is empty.
    pub fn built(error_type: &'static str, reason: impl Into<String>) -> Self {
        MappingError { error_type, reason: reason.into(), cause_type: "", nested: Vec::new(), detail: None }
    }
    /// MapperService's "Failed to parse mapping: ..." around `cause`.
    pub fn with_cause(cause: ErrorCause) -> Self {
        let cause_type = match cause.error_type.as_str() {
            "script_exception" => "script_exception",
            "general_script_exception" => "general_script_exception",
            "illegal_argument_exception" => "illegal_argument_exception",
            _ => "exception",
        };
        MappingError {
            error_type: "mapper_parsing_exception",
            reason: format!("Failed to parse mapping: {}", cause.reason.as_deref().unwrap_or("null")),
            cause_type,
            nested: Vec::new(),
            detail: Some(Box::new(cause)),
        }
    }
    pub fn not_supported(reason: impl Into<String>) -> Self {
        MappingError {
            error_type: "feature_not_supported",
            reason: reason.into(),
            cause_type: "feature_not_supported",
            nested: Vec::new(),
            detail: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dynamic {
    True,
    False,
    Strict,
    Runtime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberType {
    Long,
    Integer,
    Short,
    Byte,
}

impl NumberType {
    pub fn name(self) -> &'static str {
        match self {
            NumberType::Long => "long",
            NumberType::Integer => "integer",
            NumberType::Short => "short",
            NumberType::Byte => "byte",
        }
    }
}

/// NumberFieldMapper.NumberType FLOAT and DOUBLE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatType {
    HalfFloat,
    Float,
    Double,
}

impl FloatType {
    pub fn name(self) -> &'static str {
        match self {
            FloatType::HalfFloat => "half_float",
            FloatType::Float => "float",
            FloatType::Double => "double",
        }
    }
}

/// Postings detail requested through `index_options`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexOptionsParam {
    Docs,
    Freqs,
    Positions,
    Offsets,
}

#[derive(Clone, Debug)]
pub enum LeafKind {
    /// `term_vector`: TextParams.termVectors' value ("no" by default)
    /// (also mapper-annotated-text's AnnotatedTextFieldMapper, a text
    /// field whose values carry annotations: `annotated`)
    Text { position_increment_gap: u32, norms: bool, index_options: IndexOptionsParam, term_vector: &'static str, annotated: bool },
    /// SearchAsYouTypeFieldMapper: a text field indexed with its shingle
    /// sub-fields (`._2gram` up to `._{max_shingle_size}gram`) and its
    /// edge n-gram prefix sub-field (`._index_prefix`)
    SearchAsYouType { max_shingle_size: u32, norms: bool, index_options: IndexOptionsParam, term_vector: &'static str },
    Keyword {
        ignore_above: Option<usize>,
        null_value: Option<String>,
        norms: bool,
        index_options: IndexOptionsParam,
        /// the normalizer's name (resolved when the mapping is parsed)
        normalizer: Option<String>,
        /// normalizer_skip_store_original_value, and its default (true for
        /// the built-in `lowercase` normalizer)
        skip_original_value: bool,
        skip_original_value_default: bool,
    },
    /// index_terms: the values indexed as sortable-bytes terms of an
    /// inverted index in place of points (integer and long only)
    Number { ty: NumberType, coerce: bool, ignore_malformed: bool, null_value: Option<i64>, index_terms: bool },
    /// null_value: the value parsed in the field's type (a float's or
    /// half_float's Float widened)
    FloatingPoint { ty: FloatType, coerce: bool, ignore_malformed: bool, null_value: Option<f64> },
    /// ScaledFloatFieldMapper (mapper-extras): each value indexed, kept in
    /// doc values and stored as the long Math.round(value * scaling_factor)
    ScaledFloat(scaled_float::ScaledFloat),
    /// TokenCountFieldMapper (mapper-extras): a string analyzed with the
    /// field's analyzer (`echo.analyzer`), the number of positions it
    /// takes indexed as an integer
    TokenCount(token_count::TokenCount),
    /// `date` and `date_nanos` (DateFieldMapper with its Resolution):
    /// `format` as given (the resolution's default unless set), `locale`
    /// (DEFAULT_LOCALE, ENGLISH, unless set) and the formatter built from
    /// both
    Date {
        resolution: crate::date::Resolution,
        ignore_malformed: bool,
        null_value: Option<i64>,
        format: String,
        locale: Locale,
        formatter: &'static DateFormatter,
    },
    Boolean { null_value: Option<bool>, ignore_malformed: bool },
    /// `null_value` in InetAddressPoint's 16-byte encoding
    Ip { ignore_malformed: bool, null_value: Option<[u8; 16]> },
    /// base64 values; never indexed
    Binary,
    /// Murmur3FieldMapper (the mapper-murmur3 plugin): the values' hashes
    /// in sorted numeric doc values, not searchable
    Murmur3,
    /// MatchOnlyTextFieldMapper (mapper-extras): analyzed with the index's
    /// default analyzer, its terms indexed with docs only and no norms;
    /// never stored; doc values off by default
    MatchOnlyText,
    /// LatLonPoint: a 2-dimension point and a SORTED_NUMERIC doc value
    GeoPoint { ignore_malformed: bool, ignore_z_value: bool, null_value: Option<crate::geo::GeoPoint> },
    DenseVector(Box<dense_vector::DenseVector>),
    /// SparseVectorFieldMapper: each feature a FeatureField (its weight in
    /// the term frequency), with a term vector when stored
    SparseVector(Box<sparse_vector::SparseVector>),
    /// RankFeatureFieldMapper (mapper-extras): each value a FeatureField
    /// of the `_feature` field named after the field
    RankFeature(Box<rank_feature::RankFeature>),
    /// ParentJoinFieldMapper (parent-join): the relation name indexed as a
    /// term with a sorted doc value; its parent id fields ride along
    Join(Box<join::Join>),
    /// PercolatorFieldMapper: a stored query and its internal fields
    Percolator(Box<percolator::Percolator>),
    /// ParentIdFieldMapper (parent-join): `<join>#<parent>`, a parent's id
    /// indexed as a term with a sorted doc value
    ParentId { eager_global_ordinals: bool },
    /// RankFeaturesFieldMapper (mapper-extras): each key of the object a
    /// FeatureField of the field; `positive_given`: as given
    RankFeatures { positive_score_impact: bool, positive_given: Option<bool> },
    /// CompletionFieldMapper: each input analyzed into one concatenated
    /// term whose payload holds the input and its weight
    Completion(Box<completion::Completion>),
    /// RangeFieldMapper: `coerce` (explicit, else index.mapping.coerce);
    /// `format` and `locale` as given (a date_range's formatter built from
    /// both; other range types only refuse a format other than the
    /// default)
    Range {
        ty: crate::range::RangeType,
        coerce: bool,
        format: String,
        locale: Locale,
        formatter: &'static DateFormatter,
    },
    /// FlattenedFieldMapper: the leaf values of an object, indexed as
    /// keywords under the field's name and, prefixed with their key, under
    /// `<name>._keyed`
    Flattened(Box<Flattened>),
}

/// FlattenedFieldMapper.Builder's own parameters.
#[derive(Clone, Debug)]
pub struct Flattened {
    /// depth_limit (Defaults.DEPTH_LIMIT)
    pub depth_limit: i32,
    pub null_value: Option<String>,
    /// ignore_above: longer values are not indexed (None: no limit)
    pub ignore_above: Option<usize>,
    /// index_options as given: FlattenedFieldParser indexes its terms as
    /// StringFields (docs only) whatever it says
    pub index_options: IndexOptionsParam,
    /// preserve_leaf_arrays as given: exact (true) or lossy
    pub preserve_leaf_arrays_exact: Option<bool>,
    /// The mapped sub-fields (`properties`): each key (which may hold
    /// dots) a field of its own, full path `<name>.<key>`, in key order
    /// (a TreeMap). Their values are indexed by them, not as keyed values.
    pub properties: Vec<FieldMapping>,
    /// passthrough as given (an object with a priority), and that
    /// priority: a passthrough source when non-negative
    pub passthrough: Option<(serde_json::Map<String, Value>, i32)>,
    /// time_series_dimensions: the keys whose values are dimensions of a
    /// time_series index (the root a dimension when any is given)
    pub time_series_dimensions: Vec<String>,
}

/// How a flattened field keeps its doc values (Mapping.flattened_layout).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlattenedLayout {
    /// usesBinaryDocValues: SeparateCount binary doc values (SORTED_UNIQUE)
    /// rather than SORTED_SET ones
    pub binary: bool,
    /// usesArrayOrderBinaryDocValues: the keyed values are
    /// KeyedArrayOrderInlineNull slots in document order, nulls included
    pub array_order: bool,
    /// hasRootDocValues: the root field keeps doc values of its own; else
    /// its values are read from the keyed ones (RootFlattenedFromKeyedFieldData)
    pub root_doc_values: bool,
    /// preserve_leaf_arrays in force is exact
    pub exact: bool,
    /// storeIgnoredFieldsInBinaryDocValues: the keyed values ignore_above
    /// drops are kept in binary doc values rather than stored fields
    pub ignored_binary: bool,
    /// IgnoreAbove.limit (None: no limit)
    pub ignore_above: Option<usize>,
    /// the longest keyed value (bytes) a document may hold
    pub max_keyed_value_length: usize,
}

impl Flattened {
    /// PassThroughFieldSource.isPassthrough and priority
    pub fn passthrough_priority(&self) -> Option<i32> {
        self.passthrough.as_ref().map(|(_, p)| *p).filter(|p| *p >= 0)
    }

    /// The mapped sub-field of a key (mappedSubFields.get).
    pub fn mapped_sub_field(&self, root: &str, key: &str) -> Option<&FieldMapping> {
        self.properties.iter().find(|p| p.full_path.strip_prefix(root).and_then(|r| r.strip_prefix('.')) == Some(key))
    }
}

/// FlattenedFieldMapper.Defaults.DEPTH_LIMIT
pub const FLATTENED_DEPTH_LIMIT: i32 = 20;

impl Default for Flattened {
    fn default() -> Self {
        Flattened {
            depth_limit: FLATTENED_DEPTH_LIMIT,
            null_value: None,
            ignore_above: None,
            index_options: IndexOptionsParam::Docs,
            preserve_leaf_arrays_exact: None,
            properties: Vec::new(),
            passthrough: None,
            time_series_dimensions: Vec::new(),
        }
    }
}

impl LeafKind {
    pub fn type_name(&self) -> &'static str {
        match self {
            LeafKind::Text { annotated: true, .. } => annotated_text::ANNOTATED_TEXT,
            LeafKind::Text { .. } => "text",
            LeafKind::SearchAsYouType { .. } => SEARCH_AS_YOU_TYPE,
            LeafKind::Keyword { .. } => "keyword",
            LeafKind::Number { ty, .. } => ty.name(),
            LeafKind::FloatingPoint { ty, .. } => ty.name(),
            LeafKind::ScaledFloat(_) => scaled_float::SCALED_FLOAT,
            LeafKind::TokenCount(_) => token_count::TOKEN_COUNT,
            LeafKind::Date { resolution, .. } => resolution.type_name(),
            LeafKind::Boolean { .. } => "boolean",
            LeafKind::Ip { .. } => "ip",
            LeafKind::Binary => "binary",
            LeafKind::Murmur3 => murmur3::MURMUR3,
            LeafKind::MatchOnlyText => "match_only_text",
            LeafKind::GeoPoint { .. } => "geo_point",
            LeafKind::Range { ty, .. } => ty.name(),
            LeafKind::DenseVector(_) => "dense_vector",
            LeafKind::SparseVector(_) => "sparse_vector",
            LeafKind::RankFeature(_) => rank_feature::RANK_FEATURE,
            LeafKind::RankFeatures { .. } => rank_feature::RANK_FEATURES,
            LeafKind::Join(_) => join::JOIN,
            LeafKind::Percolator(_) => percolator::PERCOLATOR,
            LeafKind::ParentId { .. } => join::PARENT,
            LeafKind::Completion(_) => "completion",
            LeafKind::Flattened(_) => "flattened",
        }
    }

    /// MappedFieldType.typeName: the mapper's type, but for a token_count
    /// field, whose field type is NumberFieldType's INTEGER
    pub fn field_type_name(&self) -> &'static str {
        match self {
            LeafKind::TokenCount(_) => "integer",
            _ => self.type_name(),
        }
    }

    /// MappedFieldType.familyTypeName: the type field capabilities report
    /// (a match_only_text field is of the text family).
    pub fn family_type_name(&self) -> &'static str {
        match self {
            LeafKind::MatchOnlyText => "text",
            _ => self.field_type_name(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct FieldMapping {
    pub full_path: String,
    pub kind: LeafKind,
    pub index: bool,
    pub doc_values: bool,
    pub store: bool,
    /// time_series_dimension (TimeSeriesParams.dimensionParam): keyword,
    /// numeric, ip and boolean fields
    pub time_series_dimension: bool,
    /// time_series_metric as given (TimeSeriesParams.metricParam): gauge
    /// or counter on numeric fields, position on geo_point
    pub time_series_metric: Option<&'static str>,
    /// sorted by full path
    pub multi_fields: Vec<FieldMapping>,
    /// parameters that change no indexing behaviour here but are part of
    /// the mapping source Elasticsearch stores and returns
    pub echo: Echo,
    /// synthetic_source_keep as given (FieldMapper.BuilderParams)
    pub source_keep: Option<SourceKeepMode>,
    /// FieldMapper.CopyTo: the fields each value is copied to, in the order
    /// given
    pub copy_to: Vec<String>,
    /// the `script` parameter: an index-time script whose values the
    /// field indexes (FieldMapper.executeScript), with on_script_error
    pub script: Option<IndexScript>,
    /// Position among the mappers parsed from one mapping (MappingParser
    /// order). A put-mapping merge visits incoming siblings in the order a
    /// java.util.HashMap filled in this order iterates
    /// (ObjectMapper.Builder.mergeChildMappers, MultiFields.Builder.mergeFrom).
    pub seq: u32,
}

/// FieldMapper's `script` parameter (Script.parse of an inline script:
/// stored ones are refused) and its on_script_error
#[derive(Clone, Debug, PartialEq)]
pub struct IndexScript {
    pub source: String,
    pub lang: String,
    pub options: serde_json::Map<String, Value>,
    pub params: serde_json::Map<String, Value>,
    /// on_script_error: continue (a failing script leaves the field out
    /// and marks it ignored) rather than fail
    pub on_error_continue: bool,
}

impl IndexScript {
    /// Script.parse of the parameter's value for the field `name`
    fn parse(v: &Value, name: &str) -> Result<IndexScript, MappingError> {
        let parse_exception = |reason: String| failed("parse_exception", reason);
        let entries = match v {
            Value::String(code) => {
                return Ok(IndexScript {
                    source: code.clone(),
                    lang: "painless".into(),
                    options: serde_json::Map::new(),
                    params: serde_json::Map::new(),
                    on_error_continue: false,
                })
            }
            Value::Object(entries) => entries,
            _ => return Err(iae("Script value should be a String or a Map")),
        };
        let (mut source, mut stored, mut lang) = (None, false, None);
        let (mut params, mut options) = (serde_json::Map::new(), serde_json::Map::new());
        for (key, value) in entries {
            let string_value = || match value {
                Value::String(s) => Ok(Some(s.clone())),
                Value::Null => Ok(None),
                _ => Err(parse_exception(format!("Value must be of type String: [{key}]"))),
            };
            match key.as_str() {
                "lang" => lang = string_value()?,
                "params" | "options" => {
                    let map = match value {
                        Value::Object(m) => m.clone(),
                        Value::Null => serde_json::Map::new(),
                        _ => return Err(parse_exception(format!("Value must be of type Map: [{key}]"))),
                    };
                    if key == "params" {
                        params = map;
                    } else {
                        options = map;
                    }
                }
                "source" | "inline" => source = string_value()?,
                "id" | "stored" => {
                    source = string_value()?;
                    stored = true;
                }
                _ => return Err(parse_exception(format!("Unsupported field [{key}]"))),
            }
        }
        let Some(source) = source else {
            return Err(parse_exception("Expected one of [source] or [id] fields, but found none".into()));
        };
        if stored {
            if lang.is_some() {
                return Err(iae("[lang] cannot be specified for stored scripts"));
            }
            return Err(iae(format!("stored scripts are not supported on field [{name}]")));
        }
        if options.keys().any(|k| k != "content_type") {
            return Err(iae(format!("illegal compiler options [{}] specified", java_map_string(&options))));
        }
        Ok(IndexScript { source, lang: lang.unwrap_or_else(|| "painless".into()), options, params, on_error_continue: false })
    }

    /// Script.toXContent: source, lang, options when any, params when any
    pub fn to_json(&self) -> Value {
        let mut out = serde_json::Map::new();
        out.insert("source".into(), self.source.clone().into());
        out.insert("lang".into(), self.lang.clone().into());
        if !self.options.is_empty() {
            out.insert("options".into(), Value::Object(self.options.clone()));
        }
        if !self.params.is_empty() {
            out.insert("params".into(), Value::Object(self.params.clone()));
        }
        Value::Object(out)
    }

    /// Script.toString (a merge conflict prints it)
    pub fn to_java_string(&self) -> String {
        format!(
            "Script{{type=inline, lang='{}', idOrCode='{}', options={}, params={}}}",
            self.lang,
            self.source,
            java_map_string(&self.options),
            java_map_string(&self.params)
        )
    }
}

/// AbstractMap.toString of a map's entries as given
fn java_map_string(m: &serde_json::Map<String, Value>) -> String {
    let entries: Vec<String> = m
        .iter()
        .map(|(k, v)| match v {
            Value::String(s) => format!("{k}={s}"),
            other => format!("{k}={other}"),
        })
        .collect();
    format!("{{{}}}", entries.join(", "))
}

impl Mapping {
    /// MappingLookup.indexTimeScriptMappers: the fields with a script
    pub fn index_time_script_fields(&self) -> Vec<&FieldMapping> {
        fn walk<'a>(o: &'a ObjectMapping, out: &mut Vec<&'a FieldMapping>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) if f.script.is_some() => out.push(f),
                    Mapper::Object(child) => walk(child, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }
}

impl FieldMapping {
    /// MappedFieldType.isDimension: time_series_dimension, or a flattened
    /// root that lists dimension keys (RootFlattenedFieldType).
    pub fn is_dimension(&self) -> bool {
        self.time_series_dimension || matches!(&self.kind, LeafKind::Flattened(fl) if !fl.time_series_dimensions.is_empty())
    }

    /// KeywordFieldMapper.columnarStringOptions: a keyword field with doc
    /// values in a strictly columnar index (whose doc values are always of
    /// high cardinality there) writes them to the ColumNAR codec, as raw
    /// bytes when single-valued (Some(true): BINARY_COLUMNAR_SINGLE_VALUE)
    /// or as a payload of slots (Some(false): BINARY_COLUMNAR_PAYLOAD).
    pub fn columnar_string(&self) -> Option<bool> {
        match (&self.kind, self.echo.dv_attrs.effective) {
            (LeafKind::Keyword { .. }, Some(dv)) if self.doc_values => Some(!dv.multi_value),
            _ => None,
        }
    }

    /// BinaryFieldMapper.Builder.columnarFormat: a binary field with doc
    /// values in a strictly columnar index writes them to the ColumNAR
    /// codec, one plain value when single-valued (Some(true): PLAIN), else
    /// a payload of slots in arrival order (Some(false): COLUMNAR_PAYLOAD).
    pub fn columnar_binary(&self) -> Option<bool> {
        match (&self.kind, self.echo.dv_attrs.effective) {
            (LeafKind::Binary, Some(dv)) if self.doc_values => Some(!dv.multi_value),
            _ => None,
        }
    }

    /// TextFieldType.usesColumnarPayload (and MatchOnlyTextFieldType's): a
    /// text or match_only_text field with doc values in a strictly
    /// columnar index (high cardinality there) writes them to the ColumNAR
    /// codec as a payload of slots, whether multi-valued or not (outside
    /// those modes they are SeparateCount binary doc values).
    /// The analyzer the field is indexed with (the mapper's
    /// indexAnalyzers entry)
    pub fn index_analyzer(&self, analysis: &IndexAnalyzers) -> std::sync::Arc<crate::analysis::NamedAnalyzer> {
        let analyzer = analysis.analyzer(self.echo.index_analyzer_name());
        match self.kind {
            // AnnotatedTextFieldMapper.indexAnalyzers: wrapAnalyzer
            LeafKind::Text { annotated: true, .. } => std::sync::Arc::new(annotated_text::wrap_analyzer(&analyzer)),
            _ => analyzer,
        }
    }

    pub fn columnar_text(&self) -> bool {
        matches!(self.kind, LeafKind::Text { .. } | LeafKind::MatchOnlyText) && self.doc_values && self.echo.dv_attrs.effective.is_some()
    }

    /// IpFieldMapper.usesBinaryDocValues: an ip field with doc values in a
    /// strictly columnar index (high cardinality there) keeps them in
    /// binary doc values, the address bytes alone when single-valued
    /// (Some(true): a BinaryDocValuesField), else the slots in document
    /// order (Some(false): ArrayOrderInlineNull with its `.counts`).
    pub fn binary_ip(&self) -> Option<bool> {
        match (&self.kind, self.echo.dv_attrs.effective) {
            (LeafKind::Ip { .. }, Some(dv)) if self.doc_values => Some(!dv.multi_value),
            _ => None,
        }
    }

    /// The doc_values sub-parameters in force (DocValuesParameter.Values;
    /// the defaults outside the strictly columnar modes).
    pub fn columnar_doc_values(&self) -> ColumnarDocValues {
        self.echo.dv_attrs.effective.unwrap_or(ColumnarDocValues::DEFAULT)
    }

    /// The mapper's null_value is set (its isNullable and
    /// shouldEnforceSingleValue exempt the field when it is).
    pub fn has_null_value(&self) -> bool {
        match &self.kind {
            LeafKind::Keyword { null_value, .. } => null_value.is_some(),
            LeafKind::Number { null_value, .. } | LeafKind::Date { null_value, .. } => null_value.is_some(),
            LeafKind::FloatingPoint { null_value, .. } => null_value.is_some(),
            LeafKind::Boolean { null_value, .. } => null_value.is_some(),
            LeafKind::ScaledFloat(s) => s.null_value.is_some(),
            LeafKind::TokenCount(t) => t.null_value.is_some(),
            LeafKind::Ip { null_value, .. } => null_value.is_some(),
            LeafKind::GeoPoint { null_value, .. } => null_value.is_some(),
            _ => false,
        }
    }

    /// FieldMapper.isNullable of the mappers with the doc_values
    /// sub-parameters: `nullability`, or a null_value.
    pub fn is_nullable(&self) -> bool {
        self.columnar_doc_values().nullability || self.has_null_value()
    }

    /// FieldMapper.DimensionBuilder.setInheritDimensionParameterFromParentObject
    /// and MapperBuilderContext.parentObjectContainsDimensions: a field
    /// built below a pass-through object that contains dimensions is a
    /// dimension when its builder is a DimensionBuilder (keyword, the
    /// number types, ip, boolean), and so are its multi-fields (built in a
    /// child context that keeps the flag); the parameter's validators do
    /// not run on the inherited value.
    pub fn inherit_dimension(&mut self) {
        if matches!(
            self.kind,
            LeafKind::Keyword { .. } | LeafKind::Number { .. } | LeafKind::FloatingPoint { .. } | LeafKind::Ip { .. } | LeafKind::Boolean { .. }
        ) {
            self.time_series_dimension = true;
        }
        for sub in &mut self.multi_fields {
            sub.inherit_dimension();
        }
    }

    /// FieldMapper.iterator: the field mappers below this one, its
    /// multi-fields and then (FlattenedFieldMapper) its mapped sub-fields.
    pub fn sub_fields(&self) -> impl Iterator<Item = &FieldMapping> {
        let props: &[FieldMapping] = match &self.kind {
            LeafKind::Flattened(fl) => &fl.properties,
            LeafKind::Join(j) => &j.parent_ids,
            LeafKind::Percolator(p) => &p.fields,
            _ => &[],
        };
        self.multi_fields.iter().chain(props)
    }

    /// The same, to change them in place.
    pub fn sub_fields_mut(&mut self) -> impl Iterator<Item = &mut FieldMapping> {
        let props: &mut [FieldMapping] = match &mut self.kind {
            LeafKind::Flattened(fl) => &mut fl.properties,
            LeafKind::Join(j) => &mut j.parent_ids,
            LeafKind::Percolator(p) => &mut p.fields,
            _ => &mut [],
        };
        self.multi_fields.iter_mut().chain(props)
    }

    /// Mapper.getTotalFieldsCount of a field mapper: itself, its
    /// multi-fields and its mapped sub-fields.
    pub fn total_fields_count(&self) -> usize {
        1 + self.sub_fields().map(FieldMapping::total_fields_count).sum::<usize>()
    }
}

impl Echo {
    /// TextParams.Analyzers: the index analyzer, `default` unless given.
    pub fn index_analyzer_name(&self) -> &str {
        self.analyzer.as_deref().unwrap_or(crate::analysis::DEFAULT_ANALYZER_NAME)
    }

    /// Parameter.isConfigured of the index analyzer: given, and not the
    /// default (analyzers compare by name).
    pub fn index_analyzer_configured(&self) -> bool {
        self.analyzer.as_deref().is_some_and(|a| a != crate::analysis::DEFAULT_ANALYZER_NAME)
    }

    /// The search analyzer's default: the index's `default_search`
    /// analyzer when the index analyzer is not configured and the index
    /// has one, else the index analyzer.
    fn default_search_analyzer_name(&self, analysis: &IndexAnalyzers) -> &str {
        if !self.index_analyzer_configured() && analysis.configures(crate::analysis::DEFAULT_SEARCH_ANALYZER_NAME) {
            return crate::analysis::DEFAULT_SEARCH_ANALYZER_NAME;
        }
        self.index_analyzer_name()
    }

    /// The search analyzer: its default unless given.
    pub fn search_analyzer_name(&self, analysis: &IndexAnalyzers) -> &str {
        match &self.search_analyzer {
            Some(s) => s,
            None => self.default_search_analyzer_name(analysis),
        }
    }

    /// Parameter.isConfigured of the search analyzer.
    pub fn search_analyzer_configured(&self, analysis: &IndexAnalyzers) -> bool {
        self.search_analyzer.as_deref().is_some_and(|s| s != self.default_search_analyzer_name(analysis))
    }

    /// The search quote analyzer's default: the index's
    /// `default_search_quoted` analyzer when neither other analyzer is
    /// configured and the index has one, else the search analyzer.
    fn default_search_quote_analyzer_name(&self, analysis: &IndexAnalyzers) -> &str {
        if !self.search_analyzer_configured(analysis)
            && !self.index_analyzer_configured()
            && analysis.configures(crate::analysis::DEFAULT_SEARCH_QUOTED_ANALYZER_NAME)
        {
            return crate::analysis::DEFAULT_SEARCH_QUOTED_ANALYZER_NAME;
        }
        self.search_analyzer_name(analysis)
    }

    /// The search quote analyzer: its default unless given.
    pub fn search_quote_analyzer_name(&self, analysis: &IndexAnalyzers) -> &str {
        match &self.search_quote_analyzer {
            Some(q) => q,
            None => self.default_search_quote_analyzer_name(analysis),
        }
    }

    /// Parameter.isConfigured of the search quote analyzer.
    pub fn search_quote_analyzer_configured(&self, analysis: &IndexAnalyzers) -> bool {
        self.search_quote_analyzer.as_deref().is_some_and(|q| q != self.default_search_quote_analyzer_name(analysis))
    }
}

/// Explicitly given parameter values kept for the mapping source
/// (mapping_source.rs). `None` / false = not given or default.
#[derive(Clone, Debug, Default)]
pub struct Echo {
    pub meta: Option<serde_json::Map<String, Value>>,
    pub eager_global_ordinals: bool,
    pub split_queries_on_whitespace: bool,
    pub similarity: Option<String>,
    pub analyzer: Option<String>,
    pub search_analyzer: Option<String>,
    pub search_quote_analyzer: Option<String>,
    /// text: position_increment_gap as given (default: the analyzer's gap)
    pub position_increment_gap: Option<u32>,
    pub fielddata: bool,
    /// text: fielddata_frequency_filter as parsed (min, max,
    /// min_segment_size); None: never given
    pub fielddata_frequency_filter: Option<(f64, f64, i32)>,
    /// date: null_value as given (a string)
    pub null_value_text: Option<String>,
    /// coerce / ignore_malformed were given (Explicit<Boolean> parameters,
    /// those of numbers, booleans and geo_points, are serialized whenever
    /// given, default value or not; the date and ip mappers' boolParam
    /// when it differs from the index default). Without it the parameter
    /// takes the index default (Mapping::apply_index_defaults).
    pub explicit_coerce: bool,
    pub explicit_ignore_malformed: bool,
    /// geo_point: ignore_z_value was given
    pub explicit_ignore_z_value: bool,
    /// `index` as given (Parameter.isSet). Without it the parameter takes
    /// its default, which depends on the index mode
    /// (Mapping::apply_index_defaults).
    pub index_given: Option<bool>,
    /// text: `norms` as given; without it the parameter takes the index
    /// mode's default (Mapping::default_text_norms)
    pub norms_given: Option<bool>,
    /// text: `index_options` was given; without it a strictly columnar
    /// index defaults it to docs (ModeDefaults::text_docs_by_default)
    pub index_options_given: bool,
    /// text: index_prefixes (min_chars, max_chars), when given
    pub index_prefixes: Option<(i32, i32)>,
    /// text: index_phrases
    pub index_phrases: bool,
    /// text: `doc_values` was given; without it the parameter takes its
    /// default, enabled in a strictly columnar index
    /// (DocValuesParameter.defaultValues)
    pub doc_values_given: bool,
    /// the doc_values sub-parameters given (a strictly columnar index)
    pub dv_attrs: DocValuesAttrs,
    /// KeywordFieldMapper.Builder.storeIgnoredFieldsInBinaryDocValues: the
    /// index uses the time series doc values format (set with the index's
    /// defaults), so a keyword keeps the values ignore_above drops in
    /// binary doc values rather than a stored field; a text or
    /// match_only_text field keeps its synthetic source copies there
    /// (usesBinaryDocValuesForFallbackFields)
    pub ignored_binary: bool,
}

#[derive(Clone, Debug)]
pub struct ObjectMapping {
    pub full_path: String,
    pub enabled: bool,
    /// `enabled` was given (Explicit<Boolean>): only a given value is
    /// checked against the existing one when a mapping update merges
    pub explicit_enabled: bool,
    /// None = inherit from the parent (the root inherits `true`)
    pub dynamic: Option<Dynamic>,
    pub properties: BTreeMap<String, Mapper>,
    /// synthetic_source_keep as given
    pub source_keep: Option<SourceKeepMode>,
    /// see FieldMapping::seq
    pub seq: u32,
    /// a nested object's own parameters (None: a plain object)
    pub nested: Option<Nested>,
    /// subobjects as given (Explicit<Subobjects>; None is the implicit
    /// true). Below an object with subobjects false the property names
    /// hold dots: its fields are its own, under their dotted path, and it
    /// holds no plain objects (nested ones only).
    pub subobjects: Option<bool>,
    /// a pass-through object's own parameters (PassThroughObjectMapper),
    /// whose subobjects are always false
    pub passthrough: Option<PassThrough>,
    /// an object of a strictly columnar index, whose subobjects are
    /// implicitly false (ObjectMapper.Defaults.SUBOBJECTS_COLUMNAR, never
    /// serialized)
    pub columnar: bool,
}

/// PassThroughObjectMapper's parameters: the priority (-1 when not
/// given, which building refuses) and time_series_dimension as given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassThrough {
    pub priority: i32,
    pub dimensions: Option<bool>,
}

/// NestedObjectMapper's include_in_parent and include_in_root, each with
/// whether it was given (Explicit<Boolean>).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Nested {
    pub include_in_parent: bool,
    pub explicit_include_in_parent: bool,
    pub include_in_root: bool,
    pub explicit_include_in_root: bool,
}

/// MapperService.INDEX_MAPPING_NESTED_FIELDS_LIMIT_SETTING default (indices
/// created on or after NESTED_PATH_LIMIT)
pub const NESTED_FIELDS_LIMIT: u32 = 100;
/// MapperService.INDEX_MAPPING_NESTED_PARENTS_LIMIT_SETTING default
pub const NESTED_PARENTS_LIMIT: usize = 50;
/// MapperService.INDEX_MAPPING_NESTED_DOCS_LIMIT_SETTING default
pub const NESTED_OBJECTS_LIMIT: u64 = 10_000;
/// MapperService.INDEX_MAPPING_ARRAY_OBJECTS_LIMIT_SETTING default
pub const ARRAY_OBJECTS_LIMIT: u64 = 50_000;

impl ObjectMapping {
    /// The object and field mappers below this object, multi-fields
    /// included (its getTotalFieldsCount is one more).
    pub fn total_fields_count(&self) -> usize {
        self.properties
            .values()
            .map(|m| match m {
                Mapper::Leaf(f) => f.total_fields_count(),
                Mapper::Object(child) => 1 + child.total_fields_count(),
                // FieldAliasMapper.getTotalFieldsCount
                Mapper::Alias(_) => 1,
            })
            .sum()
    }

    /// An object mapper with the defaults and no properties.
    pub fn new(full_path: impl Into<String>) -> Self {
        ObjectMapping {
            full_path: full_path.into(),
            enabled: true,
            explicit_enabled: false,
            dynamic: None,
            properties: BTreeMap::new(),
            source_keep: None,
            seq: 0,
            nested: None,
            subobjects: None,
            passthrough: None,
            columnar: false,
        }
    }

    /// Subobjects.DISABLED (a pass-through object's and a strictly
    /// columnar index's objects' implicit value)
    pub fn subobjects_disabled(&self) -> bool {
        self.subobjects == Some(false) || self.passthrough.is_some() || self.columnar
    }

    /// The child on the way to `rest`, a path below this object: the
    /// mapper whose name is all of it (with "" left), else the object
    /// whose name is a dotted prefix of it (with what follows the dot).
    /// Below an object with subobjects false the names hold dots, and only
    /// a nested object can be on the way.
    pub fn step<'m, 'r>(&'m self, rest: &'r str) -> Option<(&'m Mapper, &'r str)> {
        if let Some(m) = self.properties.get(rest) {
            return Some((m, ""));
        }
        let mut from = 0;
        while let Some(i) = rest[from..].find('.') {
            let dot = from + i;
            if let Some(m @ Mapper::Object(_)) = self.properties.get(&rest[..dot]) {
                return Some((m, &rest[dot + 1..]));
            }
            if !self.subobjects_disabled() {
                return None;
            }
            from = dot + 1;
        }
        None
    }

    /// NestedObjectMapper.isNested
    /// ObjectMapper.findParentMapper: the object below this one (or this
    /// one) that maps the leaf at `leaf_path` under its own name (dots
    /// and all), going down through the objects the path names.
    pub fn find_parent_mapper(&self, leaf_path: &str) -> Option<&ObjectMapping> {
        // String.split drops trailing empty strings
        let mut parts: Vec<&str> = leaf_path.split('.').collect();
        while parts.len() > 1 && parts.last() == Some(&"") {
            parts.pop();
        }
        let mut start = 0;
        let mut current = self;
        let mut in_current = leaf_path;
        loop {
            if current.properties.contains_key(in_current) {
                return Some(current);
            }
            let parent = current;
            let mut next = None;
            let mut name = String::new();
            for (i, part) in parts.iter().enumerate().take(parts.len().saturating_sub(1)).skip(start) {
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(part);
                if let Some(Mapper::Object(o)) = parent.properties.get(&name) {
                    next = Some(o);
                    start = i + 1;
                    in_current = &in_current[name.len() + 1..];
                    break;
                }
            }
            current = next?;
        }
    }

    pub fn is_nested(&self) -> bool {
        self.nested.is_some()
    }
}

#[derive(Clone, Debug)]
pub enum Mapper {
    Leaf(FieldMapping),
    Object(ObjectMapping),
    /// a field alias (FieldAliasMapper)
    Alias(AliasMapping),
}

/// FieldAliasMapper: a name that reaches the field at `path` (its full
/// path) wherever a field type is looked up by name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AliasMapping {
    pub full_path: String,
    /// the target's full path, as given
    pub path: String,
    /// see FieldMapping::seq
    pub seq: u32,
}

/// The mappers parsing a document created (DocumentParserContext
/// .getDynamicMappers): full path and mapper, objects without children,
/// parents before their children, in creation order.
#[derive(Clone, Debug, Default)]
pub struct DynamicUpdate {
    pub mappers: Vec<(String, Mapper)>,
    /// DocumentParserContext.getDynamicRuntimeFields: the runtime fields
    /// dynamic runtime created (DocumentParser.createDynamicUpdate adds
    /// them to the root's runtime section)
    pub runtime: Vec<runtime::RuntimeField>,
}

/// SourceFieldMapper.Mode
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceMode {
    Disabled,
    Stored,
    Synthetic,
    /// the strictly columnar modes' alternative: the synthetic source
    /// rebuilt from a document's own fields when it is indexed, and kept
    /// whole as its single _ignored_source entry
    ColumnarStored,
}

impl SourceMode {
    /// Mode.name()
    pub fn name(self) -> &'static str {
        match self {
            SourceMode::Disabled => "DISABLED",
            SourceMode::Stored => "STORED",
            SourceMode::Synthetic => "SYNTHETIC",
            SourceMode::ColumnarStored => "COLUMNAR_STORED",
        }
    }

    /// isSourceSynthetic() || isSourceColumnarStored(): the source is
    /// rebuilt from the fields (MappingBuilder hands the mappers' builders
    /// a synthetic source context for both), so the fields keep what that
    /// takes (offsets, fallback copies, failure columns).
    pub fn rebuilt(self) -> bool {
        matches!(self, SourceMode::Synthetic | SourceMode::ColumnarStored)
    }
}

/// Mapper.SourceKeepMode
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKeepMode {
    None,
    Arrays,
    All,
}

impl SourceKeepMode {
    /// SourceKeepMode.toString
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKeepMode::None => "none",
            SourceKeepMode::Arrays => "arrays",
            SourceKeepMode::All => "all",
        }
    }
}

/// How documents keep their source: the index settings
/// index.mapping.source.mode, index.mapping.synthetic_source_keep and
/// index.recovery.use_synthetic_source, as the index's SourceFieldMapper
/// and document parsing resolve them. Not part of the mapping source: the
/// index applies them to every mapping it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceConfig {
    pub mode: SourceMode,
    /// IndexSettings.sourceKeepMode: the default of mappers without their
    /// own synthetic_source_keep
    pub keep: SourceKeepMode,
    /// IndexSettings.isRecoverySourceSyntheticEnabled
    pub synthetic_recovery: bool,
}

impl Default for SourceConfig {
    fn default() -> Self {
        SourceConfig { mode: SourceMode::Stored, keep: SourceKeepMode::None, synthetic_recovery: false }
    }
}

/// PrefixProperties: the settings of an object a strictly columnar index
/// flattens away (its fields keep their dotted names in the root), kept
/// in the root's `prefix_properties` under the object's full path. Each
/// facet is None when the object does not declare it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PrefixProperties {
    pub dynamic: Option<Dynamic>,
    /// a pass-through object's priority
    pub passthrough: Option<i32>,
    /// Some(false): a disabled object, whose fields are all dropped
    pub enabled: Option<bool>,
}

impl PrefixProperties {
    /// PrefixProperties.merge: each facet `incoming` gives wins.
    pub fn merge(&mut self, incoming: &PrefixProperties) {
        if incoming.dynamic.is_some() {
            self.dynamic = incoming.dynamic;
        }
        if incoming.passthrough.is_some() {
            self.passthrough = incoming.passthrough;
        }
        if incoming.enabled.is_some() {
            self.enabled = incoming.enabled;
        }
    }
}

/// IndexSettings.getDynamicStringsAutoText and
/// getDynamicStringsAutoKeywordSubfield: what a string value no template
/// maps becomes (text, with a `keyword` multi-field, by default).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicStrings {
    /// a text field, else a keyword one
    pub auto_text: bool,
    /// the text field's keyword multi-field
    pub auto_keyword_subfield: bool,
}

impl Default for DynamicStrings {
    fn default() -> Self {
        DynamicStrings { auto_text: true, auto_keyword_subfield: true }
    }
}

/// The root's prefix_properties, keyed by full path (a TreeMap).
pub type PrefixMap = BTreeMap<String, PrefixProperties>;

/// Merges `incoming` into the entry of `path` (Map.merge with
/// PrefixProperties::merge).
pub(crate) fn merge_prefix(map: &mut PrefixMap, path: &str, incoming: PrefixProperties) {
    map.entry(path.to_string()).or_default().merge(&incoming);
}

#[derive(Clone, Debug)]
pub struct Mapping {
    pub root: ObjectMapping,
    /// RootObjectMapper's prefixProperties: the per-prefix settings of the
    /// objects a strictly columnar index flattened, and those given under
    /// `prefix_properties`
    pub prefix_properties: PrefixMap,
    /// the index's source settings (not parsed from the mapping)
    pub source: SourceConfig,
    /// IndexSettings.useDocValuesSkipper (index.mapping.use_doc_values_skipper,
    /// not parsed from the mapping): doc-values-only fields carry a skip index
    pub doc_values_skipper: bool,
    /// IndexSettings.seqNoIndexOptions() == DOC_VALUES_ONLY (not parsed from
    /// the mapping): _seq_no is written as doc values with a skip index,
    /// without points
    pub seq_no_doc_values_only: bool,
    /// IndexSettings.sequenceNumbersDisabled() (index.disable_sequence_numbers,
    /// not parsed from the mapping): _seq_no is unsearchable
    /// (SeqNoFieldMapper.UNSEARCHABLE) and the sequence numbers stay inside
    /// the engine
    pub seq_no_disabled: bool,
    /// IndexSettings.isSliceEnabled() (index.slice.enabled, not parsed from
    /// the mapping): documents are named by their id and slice
    /// (SliceIdFieldMapper), keep `_routing` (the slice) in doc values and
    /// carry the `_slice_key` (SliceKeyFieldMapper)
    pub slice_enabled: bool,
    /// the root `_meta` object, if given
    pub meta: Option<serde_json::Map<String, Value>>,
    /// RootObjectMapper date_detection / numeric_detection when explicit
    /// (defaults: true / false)
    pub date_detection: Option<bool>,
    pub numeric_detection: Option<bool>,
    /// RootObjectMapper dynamic_templates when explicit, in order
    pub dynamic_templates: Option<Vec<dynamic_template::DynamicTemplate>>,
    /// the configurable metadata field mappers the mapping sets
    pub metadata: MetadataMappers,
    /// the index settings a time_series index parses its documents with
    /// (None: another index mode); not parsed from the mapping
    pub time_series: Option<TimeSeriesSettings>,
    /// the index's total fields limit settings (not parsed from the mapping)
    pub field_limits: FieldLimits,
    /// the index's dynamic_strings settings (not parsed from the mapping)
    pub dynamic_strings: DynamicStrings,
    /// the index settings that give parameters their defaults (not parsed
    /// from the mapping; Mapping::apply_index_defaults)
    pub param_defaults: ParamDefaults,
    /// what the index mode and sort change in the mappers (not parsed from
    /// the mapping)
    pub mode: ModeDefaults,
    /// the fields the parsed definition claims from the parse-time total
    /// fields budget (MappingParserContext.tryAddFields)
    pub declared_fields: usize,
    /// the index's analyzers (IndexAnalyzers; not parsed from the mapping)
    pub analysis: Arc<IndexAnalyzers>,
    /// RootObjectMapper's runtime fields, by name
    pub runtime: BTreeMap<String, runtime::RuntimeField>,
    /// the runtime fields an update sets to null, to be removed
    pub runtime_removed: Vec<String>,
}

/// MappingParserContext.tryAddFields over a definition's properties
/// (ObjectMapper.TypeParser.parseProperties): each property claims itself
/// and its multi-fields (an object, after its own properties); the
/// objects a dotted name implies are not counted, nor a flattened field's
/// mapped sub-fields (its own parser reads them).
fn declared_fields(properties: Option<&Value>) -> usize {
    let Some(Value::Object(props)) = properties else {
        return 0;
    };
    props
        .values()
        .map(|def| match def {
            Value::Object(d) => {
                let object = d.get("type").and_then(Value::as_str).is_none_or(|t| NON_FIELD_TYPES.contains(&t));
                1 + d.get("fields").and_then(Value::as_object).map_or(0, |f| f.len())
                    + if object { declared_fields(d.get("properties")) } else { 0 }
            }
            _ => 0,
        })
        .sum()
}

/// MapperService.INDEX_MAPPING_TOTAL_FIELDS_LIMIT_SETTING's default
pub const DEFAULT_TOTAL_FIELDS_LIMIT: i64 = 1000;

/// What the document parser and the mapping merges read of an index's
/// total fields settings (IndexSettings.getMappingTotalFieldsLimit,
/// isIgnoreDynamicFieldsBeyondLimit).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldLimits {
    /// index.mapping.total_fields.limit
    pub total: i64,
    /// index.mapping.total_fields.ignore_dynamic_beyond_limit: a dynamic
    /// field beyond the limit is left out of the mapping (its value kept in
    /// _ignored_source, its name in _ignored) instead of failing the
    /// document
    pub ignore_dynamic_beyond_limit: bool,
    /// index.mapping.nested_objects.limit: the nested documents one
    /// document may hold
    pub nested_objects: u64,
    /// index.mapping.array_objects.limit: the objects one document's
    /// arrays may hold, all arrays together
    pub array_objects: u64,
    /// index.mapping.field_name_length.limit: the longest leaf name, in
    /// UTF-16 units (String.length)
    pub name_length: u64,
    /// index.mapping.field_name_length.ignore_dynamic_beyond_limit: a
    /// dynamic field whose name is too long is left out of the mapping
    /// (its value kept in _ignored_source, its name in _ignored) instead
    /// of failing the document
    pub ignore_dynamic_names_beyond_limit: bool,
}

impl FieldLimits {
    /// ParseFieldLimits.checkFieldNameLength's condition
    pub fn name_too_long(&self, leaf_name: &str) -> bool {
        leaf_name.encode_utf16().count() as u64 > self.name_length
    }

    /// ParseFieldLimits.checkFieldNameLength's message
    pub fn name_too_long_message(&self, leaf_name: &str) -> String {
        format!("Field name [{leaf_name}] is longer than the limit of [{}] characters", self.name_length)
    }
}

/// The index settings the mappers' builders take parameter defaults from
/// (FieldMapper.IGNORE_MALFORMED_SETTING, NumberFieldMapper.COERCE_SETTING,
/// IndexSettings.IGNORE_ABOVE_SETTING): the settings, else their index
/// mode's defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParamDefaults {
    /// index.mapping.ignore_malformed: number, date, ip, boolean and
    /// geo_point fields
    pub ignore_malformed: bool,
    /// index.mapping.coerce: number fields
    pub coerce: bool,
    /// index.mapping.ignore_above: keyword fields (Integer.MAX_VALUE: no
    /// value is ignored)
    pub ignore_above: i32,
    /// index.mapping.exclude_source_vectors: vector fields' values are
    /// left out of a stored source, and a sparse_vector's `store` default
    pub exclude_source_vectors: bool,
    /// index.percolator.map_unmapped_fields_as_text: a percolator field's
    /// queries read an unmapped field as a text field
    pub map_unmapped_fields_as_text: bool,
}

impl Default for ParamDefaults {
    fn default() -> Self {
        ParamDefaults {
            ignore_malformed: false,
            coerce: true,
            ignore_above: i32::MAX,
            exclude_source_vectors: true,
            map_unmapped_fields_as_text: false,
        }
    }
}

/// What the index mode and the index sort change in the mappers' builders
/// beyond parameter defaults (IndexSettings.getMode, getIndexSortConfig,
/// the version the index was created with). All false for a standard
/// index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeDefaults {
    /// TextFieldMapper's `norms` default is off: a columnar index mode
    /// that is not search-optimized (time_series, logsdb), the index
    /// created on or after DISABLE_NORMS_BY_DEFAULT_FOR_LOGSDB_AND_TSDB
    pub text_norms_off: bool,
    /// TextFieldMapper's `index_options` default is docs: a strictly
    /// columnar index mode that is not search-optimized, created on or
    /// after TEXT_INDEX_OPTIONS_DOCS_BY_DEFAULT_IN_COLUMNAR (and a field
    /// setting neither index_phrases nor position_increment_gap)
    pub text_docs_by_default: bool,
    /// DateFieldMapper.indexType: a logsdb index whose sort has @timestamp
    /// keeps that field in doc values with a skip index (under
    /// index.mapping.use_doc_values_skipper); a time_series index always
    /// sorts on it
    pub timestamp_skipper: bool,
    /// KeywordFieldMapper.shouldUseHostnameSkipper: a logsdb index sorted
    /// on host.name with IndexSettings.useDocValuesSkipperForHostName keeps
    /// that keyword in doc values with a skip index, without terms
    pub host_name_skipper: bool,
    /// IndexSettings.useTimeSeriesDocValuesFormat
    /// (index.use_time_series_doc_values_format, by default on in the
    /// columnar modes): flattened fields keep binary doc values
    pub ts_doc_values_format: bool,
    /// IndexSettings.USE_ES_812_POSTINGS_FORMAT (index.use_legacy_postings_format,
    /// by default on in the columnar modes): the postings are written as
    /// ES812Postings
    pub es812_postings: bool,
    /// what a strictly columnar index mode (columnar, logsdb_columnar)
    /// changes in its mappers; None in other modes
    pub columnar: Option<ColumnarDefaults>,
    /// IndexMode.isVectorDb: float arrays from 32 dimensions are mapped
    /// dynamically as dense_vector fields
    pub vectordb: bool,
}

/// DocValuesParameter.Values.OnFailure: what a document that breaks a
/// field's multi_value or nullability constraint gets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnFailure {
    /// the document is refused
    #[default]
    Fail,
    /// the value goes to the field's failure column
    Ignore,
}

impl OnFailure {
    /// toString(): the lower-case name
    pub fn name(self) -> &'static str {
        match self {
            OnFailure::Fail => "fail",
            OnFailure::Ignore => "ignore",
        }
    }
}

/// The settings of a strictly columnar index its mappers read
/// (IndexSettings.isStrictColumnar and the settings read only then).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnarDefaults {
    /// IndexMode.getName(), as messages print the mode
    pub mode_name: &'static str,
    /// index.mapping.doc_values.multi_value, nullability, on_failure: the
    /// defaults of the doc_values sub-parameters (DocValuesParameter.defaultValues)
    pub multi_value: bool,
    pub nullability: bool,
    pub on_failure: OnFailure,
    /// index.mapping.index_disabled_by_default: fields are left out of the
    /// index unless they say otherwise
    pub index_disabled_by_default: bool,
    /// index.mapping.use_columnar_id_mode_by_default: `_id` is kept in
    /// binary doc values rather than a stored field
    pub columnar_id_by_default: bool,
    /// index.mapping.non_indexed_field.max_value_length (bytes)
    pub non_indexed_max_value_length: i64,
    /// IndexMode.isSearchOptimizedColumnar (vectordb_columnar): relevance
    /// and vector search are its main access patterns, so dense_vector
    /// fields stay indexed by default
    pub search_optimized: bool,
}

/// The doc_values sub-parameters a field gives (DocValuesParameter's
/// multi_value, nullability and on_failure, at the top level or in the
/// legacy object form); a strictly columnar index only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocValuesAttrs {
    pub multi_value: Option<bool>,
    pub nullability: Option<bool>,
    pub on_failure: Option<OnFailure>,
    /// given inside a `doc_values` object (the legacy form)
    pub nested_form: bool,
    /// one of them was parsed (topLevelFormParsed: the nested form sets it too)
    pub top_level: bool,
    /// the values in force, the index's defaults filled in (a strictly
    /// columnar index only; set with the index defaults)
    pub effective: Option<ColumnarDocValues>,
}

/// DocValuesParameter.Values' multi_value, nullability and on_failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnarDocValues {
    pub multi_value: bool,
    pub nullability: bool,
    pub on_failure: OnFailure,
}

impl ColumnarDocValues {
    /// the values outside the strictly columnar modes
    pub const DEFAULT: ColumnarDocValues = ColumnarDocValues { multi_value: true, nullability: true, on_failure: OnFailure::Fail };
}

impl Default for FieldLimits {
    fn default() -> FieldLimits {
        FieldLimits {
            total: DEFAULT_TOTAL_FIELDS_LIMIT,
            ignore_dynamic_beyond_limit: false,
            nested_objects: NESTED_OBJECTS_LIMIT,
            array_objects: ARRAY_OBJECTS_LIMIT,
            name_length: i64::MAX as u64,
            ignore_dynamic_names_beyond_limit: false,
        }
    }
}

/// What the document mappers of a time_series index read from its
/// IndexSettings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeSeriesSettings {
    /// the index name (error messages)
    pub index: String,
    /// IndexSettings.getTimestampBounds: index.time_series.start_time and
    /// end_time, epoch milliseconds
    pub start_ms: i64,
    pub end_ms: i64,
    /// IndexSettings.useTimeSeriesSyntheticId
    pub synthetic_id: bool,
    /// IndexMetadata.getRoutingPaths: index.routing_path
    pub routing_paths: Vec<String>,
    /// IndexRouting.ForIndexDimensions: index.dimensions and the index
    /// version, when the tsid is built from those dimensions of the source
    /// (else the dimension fields gather it while the document is mapped)
    pub tsid_dimensions: Option<(Vec<String>, i32)>,
}

/// The parameters a mapping gives the configurable metadata field mappers
/// (MetadataFieldMapper.Builder; MappingParser keeps a builder for each
/// metadata field the mapping names). A parameter is Some only when given
/// (Parameter.isSet): a mapping update merges only those.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MetadataMappers {
    /// RoutingFieldMapper `required`
    pub routing_required: Option<bool>,
    /// RoutingFieldMapper `doc_values`
    pub routing_doc_values: Option<bool>,
    /// SourceFieldMapper's parameters, when `_source` is given
    pub source: Option<SourceParams>,
    /// DataStreamTimestampFieldMapper `enabled`
    pub data_stream_timestamp: Option<bool>,
    /// ProvidedIdFieldMapper `mode`, when `_id` gives it
    pub id_mode: Option<IdMode>,
    /// SizeFieldMapper (the mapper-size plugin), when `_size` is given:
    /// its `enabled`, None when not given (a merge takes the given mapper
    /// whole: an empty `_size` resets it to the default)
    pub size: Option<Option<bool>>,
}

/// ProvidedIdFieldMapper.Mode: `_id` as a stored field with terms
/// (document), or with terms and binary doc values and nothing stored
/// (columnar).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdMode {
    Document,
    Columnar,
}

impl IdMode {
    /// Mode.toString
    pub fn name(self) -> &'static str {
        match self {
            IdMode::Document => "document",
            IdMode::Columnar => "columnar",
        }
    }
}

impl MetadataMappers {
    /// RoutingFieldMapper.required(): false unless set
    pub fn routing_required(&self) -> bool {
        self.routing_required == Some(true)
    }

    /// MappingLookup.isDataStreamTimestampFieldEnabled: false unless set
    pub fn data_stream_timestamp_enabled(&self) -> bool {
        self.data_stream_timestamp == Some(true)
    }

    /// SizeFieldMapper.enabled(): false unless set
    pub fn size_enabled(&self) -> bool {
        self.size == Some(Some(true))
    }
}

/// SourceFieldMapper.Builder's parameters as a mapping gives them. `mode`
/// is a no-op for indices of this version (sourceModeIsNoop: the index
/// settings resolve the source mode, the mapper never serializes it, and
/// a merge sees no value on either side): it is validated and dropped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceParams {
    /// `enabled` when given (Explicit<Boolean>)
    pub enabled: Option<bool>,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
    /// `mode` was given as `stored`, which a merge into an existing
    /// mapper refuses (see mapping_merge)
    pub stored_mode: bool,
}

impl SourceParams {
    /// Builder.isDefault: enabled, nothing included or excluded
    pub fn is_default(&self) -> bool {
        self.enabled != Some(false) && self.includes.is_empty() && self.excludes.is_empty()
    }

    /// The filter of the stored source (buildSourceFilter: none without
    /// includes and excludes).
    pub fn filter(&self) -> Option<crate::source_filter::SourceFilter> {
        if self.includes.is_empty() && self.excludes.is_empty() {
            return None;
        }
        Some(crate::source_filter::SourceFilter::new(&self.includes, &self.excludes))
    }
}

impl Mapping {
    /// The _source parameters as the mapper builds them: none when they are
    /// all at their defaults (an explicit `enabled: true` alone builds the
    /// default mapper, whose `enabled` is implicit).
    pub fn source_params(&self) -> Option<&SourceParams> {
        self.metadata.source.as_ref().filter(|p| !p.is_default())
    }

    /// SourceFieldMapper.enabled (MappingLookup.isSourceEnabled): an
    /// explicit `enabled`, else whether the source mode keeps a source.
    pub fn source_enabled(&self) -> bool {
        match self.source_params().and_then(|p| p.enabled) {
            Some(enabled) => enabled,
            None => self.source.mode != SourceMode::Disabled,
        }
    }

    /// SourceFieldMapper.stored: an explicit `enabled`, else whether the
    /// source mode stores the source.
    pub fn source_stored(&self) -> bool {
        match self.source_params().and_then(|p| p.enabled) {
            Some(enabled) => enabled,
            None => matches!(self.source.mode, SourceMode::Stored | SourceMode::ColumnarStored),
        }
    }

    /// The filter of the stored source (the `_source` includes and
    /// excludes).
    pub fn source_filter(&self) -> Option<crate::source_filter::SourceFilter> {
        self.source_params().and_then(SourceParams::filter)
    }
}

fn err<T>(msg: impl Into<String>) -> Result<T, MappingError> {
    Err(MappingError::parse(msg))
}

/// MapperService.parseMapping's "Failed to parse mapping: ..." around an
/// exception of type `cause` thrown with `message`.
fn failed(cause: &'static str, message: impl std::fmt::Display) -> MappingError {
    MappingError {
        error_type: "mapper_parsing_exception",
        reason: format!("Failed to parse mapping: {message}"),
        cause_type: cause,
        nested: Vec::new(),
        detail: None,
    }
}

/// A MapperParsingException thrown while parsing.
fn mpe(message: impl std::fmt::Display) -> MappingError {
    failed("mapper_parsing_exception", message)
}

/// An IllegalArgumentException thrown while parsing.
fn iae(message: impl std::fmt::Display) -> MappingError {
    failed("illegal_argument_exception", message)
}

/// A failure of the value parsers document parsing shares.
fn from_doc_error(e: crate::document::DocError) -> MappingError {
    match e.error_type.as_str() {
        "number_format_exception" => failed("number_format_exception", e.reason),
        "feature_not_supported" => MappingError::not_supported(e.reason),
        _ => iae(e.reason),
    }
}

/// What parsing defers. Elasticsearch throws parse-time failures at once
/// (they return at once here too); its builders build once the whole
/// mapping is parsed (MappingParser.parseToBuilder, then build), so their
/// failures come after every parse-time one; and a setting this port does
/// not support yet is reported only for a mapping Elasticsearch accepts.
#[derive(Default)]
struct Pending {
    build: Option<MappingError>,
    unsupported: Option<MappingError>,
    /// the next mapper's FieldMapping::seq
    seq: u32,
    /// ParseFieldLimits.nestedFieldsCount
    nested_fields: u32,
    /// the index's analyzers (MappingParserContext.getIndexAnalyzers)
    analysis: Arc<IndexAnalyzers>,
    /// the properties being parsed are flattened when built (their object
    /// has subobjects false, or is a plain object below one): a dotted
    /// name stays whole, as building renames them all by their dotted
    /// path (ES keeps the builders in a list and merges a name met twice
    /// only when the object is built, which flattening skips)
    flat: bool,
    /// a mapping update's: the objects of the index's mapping with
    /// subobjects false ("" the root). ObjectMapper.Builder.merge flattens
    /// the update's builders below them before it merges a name met twice,
    /// so their properties are flat as well
    flat_paths: std::collections::BTreeSet<String>,
    /// the index is strictly columnar (IndexSettings.getMode().isStrictColumnar())
    columnar: Option<ColumnarDefaults>,
    /// the index mode is a vectordb one (IndexMode.isVectorDb): the
    /// dense_vector builder's defaults
    vectordb: bool,
    /// a mapping update's builders, built outside MapperService
    /// .parseMapping: a failure of their build is not wrapped in its
    /// "Failed to parse mapping: ..."
    update: bool,
    /// the properties being parsed are below a nested object (their
    /// builders are built in a NestedMapperBuilderContext)
    in_nested: bool,
}

impl Pending {
    fn next_seq(&mut self) -> u32 {
        self.seq += 1;
        self.seq
    }

    fn unsupported(&mut self, msg: impl Into<String>) {
        if self.unsupported.is_none() {
            self.unsupported = Some(MappingError::not_supported(msg));
        }
    }

    fn build(&mut self, e: MappingError) {
        if self.build.is_none() {
            self.build = Some(e);
        }
    }

    fn finish<T>(self, value: T) -> Result<T, MappingError> {
        match (self.build, self.unsupported) {
            (Some(e), _) | (None, Some(e)) => Err(e),
            (None, None) => Ok(value),
        }
    }

    /// The parsed value with the failure its build would report held back.
    fn finish_builders<T>(self, value: T) -> Result<(T, Option<MappingError>), MappingError> {
        match (self.build, self.unsupported) {
            (Some(e), _) => Ok((value, Some(e))),
            (None, Some(e)) => Err(e),
            (None, None) => Ok((value, None)),
        }
    }
}

/// Booleans.parseBoolean(node.toString()), as XContentMapValues
/// .nodeBooleanValue(node) applies it: only "true" and "false".
fn parse_boolean_node(v: &Value) -> Result<bool, String> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s == "true" => Ok(true),
        Value::String(s) if s == "false" => Ok(false),
        other => Err(format!(
            "Failed to parse value [{}] as only [true] or [false] are allowed.",
            java_class_and_text(other).1
        )),
    }
}

/// A field mapper's boolean parameter (FieldMapper.Parameter.boolParam):
/// the IllegalArgumentException of Booleans.parseBoolean, wrapped by
/// MapperService.
fn bool_param(v: &Value, _name: &str) -> Result<bool, MappingError> {
    parse_boolean_node(v).map_err(|m| MappingError::parse_iae(format!("Failed to parse mapping: {m}")))
}

/// XContentMapValues.nodeBooleanValue(node, name), the object and root
/// parameters: "Could not convert [name] to boolean", caused by the parse
/// failure.
fn node_bool(v: &Value, name: &str) -> Result<bool, MappingError> {
    parse_boolean_node(v).map_err(|m| MappingError {
        nested: vec![("illegal_argument_exception", m)],
        ..MappingError::parse_iae(format!("Failed to parse mapping: Could not convert [{name}] to boolean"))
    })
}

/// XContentMapValues.nodeIntegerValue, an int parameter: a number must
/// hold an int exactly (Numbers.toIntExact), anything else goes through
/// Integer.parseInt(toString()).
fn int_param(v: &Value) -> Result<i32, MappingError> {
    let long = match v {
        Value::Number(n) => match n.as_i64() {
            Some(i) => i,
            None if n.is_u64() => return Err(failed("arithmetic_exception", "BigInteger out of long range")),
            None => {
                let d = n.as_f64().unwrap_or(f64::NAN);
                // Numbers.toLongExact: d != Math.round(d)
                if d != (d + 0.5).floor() as i64 as f64 {
                    return Err(iae(format!("{} is not an integer value", crate::java_fmt::java_double(d))));
                }
                d as i64
            }
        },
        other => {
            let text = java_text(other);
            return text
                .parse::<i32>()
                .map_err(|_| failed("number_format_exception", format!("For input string: \"{text}\"")));
        }
    };
    i32::try_from(long).map_err(|_| failed("arithmetic_exception", "integer overflow"))
}

/// TextFieldMapper.parseFrequencyFilter: min and max (doubles, defaults 0
/// and Integer.MAX_VALUE) and min_segment_size (an int, default 0), each
/// removed from the map once read (a null reads as absent), then
/// checkNoRemainingFields under the field's name.
fn frequency_filter(o: &serde_json::Map<String, Value>, name: &str) -> Result<(f64, f64, i32), MappingError> {
    let mut entries: Vec<(&String, &Value)> = o.iter().collect();
    let mut remove = |key: &str| {
        let i = entries.iter().position(|(k, _)| k.as_str() == key)?;
        let (_, v) = entries.remove(i);
        (!v.is_null()).then_some(v)
    };
    let min = remove("min").map_or(Ok(0.0), dense_vector::node_double)?;
    let max = remove("max").map_or(Ok(i32::MAX as f64), dense_vector::node_double)?;
    let min_segment_size = remove("min_segment_size").map_or(Ok(0), int_param)?;
    if !entries.is_empty() {
        return Err(mpe(format!("Mapping definition for [{name}] has unsupported parameters: {}", remaining_fields(&entries))));
    }
    Ok((min, max, min_segment_size))
}

/// TextFieldMapper.parsePrefixConfig: min_chars and max_chars (ints,
/// defaults 2 and 5, a null reads as absent), each removed from the map
/// once read, then checkNoRemainingFields under the field's name;
/// PrefixConfig's checks.
fn prefix_config(o: &serde_json::Map<String, Value>, field: &str) -> Result<(i32, i32), MappingError> {
    let mut entries: Vec<(&String, &Value)> = o.iter().collect();
    let mut remove = |key: &str| {
        let i = entries.iter().position(|(k, _)| k.as_str() == key)?;
        let (_, v) = entries.remove(i);
        (!v.is_null()).then_some(v)
    };
    let min = remove("min_chars").map_or(Ok(INDEX_PREFIX_MIN_CHARS), int_param)?;
    let max = remove("max_chars").map_or(Ok(INDEX_PREFIX_MAX_CHARS), int_param)?;
    if !entries.is_empty() {
        return Err(mpe(format!("Mapping definition for [{field}] has unsupported parameters: {}", remaining_fields(&entries))));
    }
    if min > max {
        return Err(iae(format!("min_chars [{min}] must be less than max_chars [{max}]")));
    }
    if min < 1 {
        return Err(iae(format!("min_chars [{min}] must be greater than zero")));
    }
    if max >= 20 {
        return Err(iae(format!("max_chars [{max}] must be less than 20")));
    }
    Ok((min, max))
}

/// TextFieldMapper.Defaults.INDEX_PREFIX_MIN_CHARS, INDEX_PREFIX_MAX_CHARS
pub const INDEX_PREFIX_MIN_CHARS: i32 = 2;
pub const INDEX_PREFIX_MAX_CHARS: i32 = 5;
/// TextFieldMapper.FAST_PREFIX_SUFFIX, FAST_PHRASE_SUFFIX
pub const FAST_PREFIX_SUFFIX: &str = "._index_prefix";
pub const FAST_PHRASE_SUFFIX: &str = "._index_phrase";

/// ObjectMapper.TypeParser.parseObjectOrDocumentTypeProperties: "strict" and
/// "runtime" in any case, otherwise a boolean named [dynamic.dynamic].
/// DocValuesParameter's multi_value, nullability and on_failure: parsed at
/// the top level of a field (checkTopLevelParse) or inside a `doc_values`
/// object.
fn dv_attr(k: &str, v: &Value, attrs: &mut DocValuesAttrs, pending: &Pending) -> Result<(), MappingError> {
    if pending.columnar.is_none() {
        return Err(mpe(format!("parameter [{k}] can only be used in columnar index modes")));
    }
    if attrs.nested_form {
        return Err(mpe(format!("parameter [{k}] cannot be set at top level when [doc_values] is an object")));
    }
    attrs.top_level = true;
    match k {
        "multi_value" => attrs.multi_value = Some(bool_param(v, k)?),
        "nullability" => attrs.nullability = Some(bool_param(v, k)?),
        _ => {
            // parseOnFailure: null stands for the default
            let text = match v {
                Value::Null => return Ok(()),
                Value::String(s) => s.clone(),
                other => java_class_and_text(other).1,
            };
            attrs.on_failure = Some(match text.as_str() {
                "fail" => OnFailure::Fail,
                "ignore" => OnFailure::Ignore,
                _ => return Err(mpe(format!("Unknown value [{text}] for field [on_failure] - accepted values are [fail, ignore]"))),
            });
        }
    }
    Ok(())
}

/// RootObjectMapper.Builder's build and merge in a strictly columnar index.
pub(crate) const ROOT_DISABLED_IN_COLUMNAR: &str =
    "[enabled] cannot be set to [false] on the root object in strict columnar index modes; this would prevent all fields from being indexed";

/// RootObjectMapper.Builder's name (MapperService.SINGLE_MAPPING_NAME), as
/// messages about the root print it.
const ROOT_BUILDER_NAME: &str = "_doc";

/// ObjectMapper.TypeParser.parseSubobjects in a strictly columnar index:
/// only false is taken, and it stays implicit (SUBOBJECTS_COLUMNAR);
/// elsewhere the value as given.
fn columnar_subobjects(given: bool, pending: &Pending) -> Result<Option<bool>, MappingError> {
    match pending.columnar {
        Some(_) if given => Err(mpe("subobjects [true] is not supported in columnar mode")),
        Some(_) => Ok(None),
        None => Ok(Some(given)),
    }
}

/// parseObjectOrDocumentTypeProperties' `dynamic`: runtime is refused in a
/// strictly columnar index.
fn columnar_dynamic(d: Dynamic, pending: &Pending) -> Result<Dynamic, MappingError> {
    if d == Dynamic::Runtime && pending.columnar.is_some() {
        return Err(mpe("dynamic [runtime] is not supported in strict columnar mode"));
    }
    Ok(d)
}

/// RootObjectMapper.parsePrefixDynamic: a string, true, false or strict
/// in any case; runtime and flattened are refused.
fn parse_prefix_dynamic(prefix: &str, v: &Value) -> Result<Dynamic, MappingError> {
    let Some(s) = v.as_str() else {
        return Err(mpe(format!("[prefix_properties.{prefix}.dynamic] must be a string value")));
    };
    match s.to_ascii_uppercase().as_str() {
        "RUNTIME" => Err(mpe(format!("[prefix_properties.{prefix}.dynamic] does not support [runtime]"))),
        "FLATTENED" => Err(mpe(format!("[prefix_properties.{prefix}.dynamic] does not support [flattened]"))),
        "TRUE" => Ok(Dynamic::True),
        "FALSE" => Ok(Dynamic::False),
        "STRICT" => Ok(Dynamic::Strict),
        _ => Err(mpe(format!("unknown value [{s}] for [prefix_properties.{prefix}.dynamic]"))),
    }
}

/// RootObjectMapper.parsePrefixPassthrough: a number (Number.intValue) or
/// a string Integer.parseInt takes.
fn parse_prefix_passthrough(prefix: &str, v: &Value) -> Result<i32, MappingError> {
    let fail = || mpe(format!("[prefix_properties.{prefix}.passthrough] must be an integer value"));
    match v {
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => Ok(i as i32),
            // Double.intValue: a saturating cast, NaN to 0
            (None, Some(d)) => Ok(d as i32),
            _ => Err(fail()),
        },
        Value::String(s) => java_parse_int(s).ok_or_else(fail),
        other => java_parse_int(&other.to_string()).ok_or_else(fail),
    }
}

/// Integer.parseInt: an optional sign and decimal digits within an int.
fn java_parse_int(s: &str) -> Option<i32> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i32>().ok()
}

/// parseObjectOrDocumentTypeProperties' store_array_source and
/// synthetic_source_keep: refused on an object of a strictly columnar
/// index (`name` the object's leaf name).
fn columnar_object_keep(param: &str, name: &str, pending: &Pending) -> Result<(), MappingError> {
    match pending.columnar {
        Some(c) => Err(mpe(format!("parameter [{param}] is not allowed on object [{name}] in index using [{}] index mode", c.mode_name))),
        None => Ok(()),
    }
}

fn parse_dynamic(v: &Value) -> Result<Dynamic, MappingError> {
    // fieldNode.toString()
    if v.is_null() {
        return Err(failed("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"fieldNode\" is null"));
    }
    let text = java_class_and_text(v).1;
    if text.eq_ignore_ascii_case("strict") {
        return Ok(Dynamic::Strict);
    }
    if text.eq_ignore_ascii_case("runtime") {
        return Ok(Dynamic::Runtime);
    }
    Ok(if node_bool(v, "dynamic.dynamic")? { Dynamic::True } else { Dynamic::False })
}

/// Parameter.restrictedStringParam / restrictedEnumParam: one of the
/// accepted values, in the order the message lists them.
fn restricted(v: &Value, param: &str, accepted: &[&str]) -> Result<String, MappingError> {
    let s = java_text(v);
    if !accepted.contains(&s.as_str()) {
        return Err(mpe(format!("Unknown value [{s}] for field [{param}] - accepted values are [{}]", accepted.join(", "))));
    }
    Ok(s)
}

/// ObjectMapper.Subobjects.from
fn parse_subobjects(v: &Value) -> Result<bool, MappingError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s.eq_ignore_ascii_case("true") => Ok(true),
        Value::String(s) if s.eq_ignore_ascii_case("false") => Ok(false),
        other => Err(failed("parse_exception", format!("unknown subobjects value: {}", java_text(other)))),
    }
}

/// Mapper.SourceKeepMode.from
/// SourceKeepMode.from
fn source_keep_mode(v: &Value) -> Result<SourceKeepMode, MappingError> {
    let s = java_text(v);
    match s.as_str() {
        "none" => Ok(SourceKeepMode::None),
        "arrays" => Ok(SourceKeepMode::Arrays),
        "all" => Ok(SourceKeepMode::All),
        _ => Err(iae(format!("Unknown synthetic_source_keep value [{s}], accepted values are [none,arrays,all]"))),
    }
}

/// MetadataFieldMapper.Builder.parseMetadataField: a parameter the mapper
/// does not have.
pub(crate) fn unknown_metadata_param(name: &str, field: &str) -> MappingError {
    mpe(format!("unknown parameter [{name}] on metadata field [{field}]"))
}

/// A metadata field's boolean parameter: Parameter.boolParam's parser
/// (XContentMapValues.nodeBooleanValue), which parseMetadataField calls
/// without the field mappers' null check.
pub(crate) fn metadata_bool(v: &Value) -> Result<bool, MappingError> {
    if v.is_null() {
        return Err(failed("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"node\" is null"));
    }
    bool_param(v, "")
}

/// Parameter.stringArrayParam's parser: the value cast to a List, each
/// item's toString.
fn metadata_string_array(v: &Value) -> Result<Vec<String>, MappingError> {
    match v {
        Value::Array(items) => items
            .iter()
            .map(|item| {
                if item.is_null() {
                    Err(failed("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"item\" is null"))
                } else {
                    Ok(java_text(item))
                }
            })
            .collect(),
        Value::Null => {
            Err(failed("null_pointer_exception", "Cannot invoke \"java.util.List.iterator()\" because \"values\" is null"))
        }
        other => {
            let class = java_class_name(other);
            Err(failed(
                "class_cast_exception",
                format!(
                    "class {class} cannot be cast to class java.util.List ({class} and java.util.List are in module java.base of loader 'bootstrap')"
                ),
            ))
        }
    }
}

/// RoutingFieldMapper.Builder's parameters `required` and `doc_values`,
/// as given (None: not set).
fn parse_routing_params(params: &serde_json::Map<String, Value>) -> Result<(Option<bool>, Option<bool>), MappingError> {
    let (mut required, mut doc_values) = (None, None);
    for (name, v) in params {
        match name.as_str() {
            "required" => required = Some(metadata_bool(v)?),
            "doc_values" => doc_values = Some(metadata_bool(v)?),
            _ => return Err(unknown_metadata_param(name, "_routing")),
        }
    }
    Ok((required, doc_values))
}

/// ProvidedIdFieldMapper.Builder's `mode` (restrictedEnumParam: null is
/// the default), and IdFieldMapper.PARSER's refusal of the document mode
/// in a strictly columnar index.
fn parse_id_params(params: &serde_json::Map<String, Value>, pending: &Pending) -> Result<Option<IdMode>, MappingError> {
    let mut mode = None;
    for (name, v) in params {
        match name.as_str() {
            // set, to the default (a merge then compares it)
            "mode" if v.is_null() => {
                mode = Some(match pending.columnar {
                    Some(c) if c.columnar_id_by_default => IdMode::Columnar,
                    _ => IdMode::Document,
                })
            }
            "mode" => {
                mode = Some(match restricted(v, "mode", &["document", "columnar"])?.as_str() {
                    "document" => IdMode::Document,
                    _ => IdMode::Columnar,
                })
            }
            _ => return Err(unknown_metadata_param(name, "_id")),
        }
    }
    if let (Some(IdMode::Document), Some(c)) = (mode, pending.columnar) {
        return Err(mpe(format!("_id does not support [mode=document] in a strictly columnar index mode [{}]", c.mode_name)));
    }
    Ok(mode)
}

/// SourceFieldMapper.Builder's parameters, and its build-time check of
/// `mode` beside `enabled` (the checks that read the index's settings run
/// where the index is known).
fn parse_source_params(params: &serde_json::Map<String, Value>, pending: &mut Pending) -> Result<SourceParams, MappingError> {
    let mut p = SourceParams::default();
    let mut mode = false;
    for (name, v) in params {
        match name.as_str() {
            "enabled" => p.enabled = Some(metadata_bool(v)?),
            "mode" => {
                // Mode.valueOf(o.toString().toUpperCase(Locale.ROOT))
                if v.is_null() {
                    return Err(failed("null_pointer_exception", "Cannot invoke \"Object.toString()\" because \"o\" is null"));
                }
                let upper = java_text(v).to_uppercase();
                if !["DISABLED", "STORED", "SYNTHETIC", "COLUMNAR_STORED"].contains(&upper.as_str()) {
                    return Err(iae(format!("No enum constant org.elasticsearch.index.mapper.SourceFieldMapper.Mode.{upper}")));
                }
                mode = true;
                p.stored_mode = upper == "STORED";
            }
            "includes" => p.includes = metadata_string_array(v)?,
            "excludes" => p.excludes = metadata_string_array(v)?,
            _ => return Err(unknown_metadata_param(name, "_source")),
        }
    }
    if mode && p.enabled.is_some() {
        pending.build(mpe("Cannot set both [mode] and [enabled] parameters"));
    }
    Ok(p)
}

/// MappingParser.getRemainingFields: " [key : value]" per entry, values
/// as Java prints them.
fn remaining_fields(entries: &[(&String, &Value)]) -> String {
    entries.iter().map(|(k, v)| format!(" [{k} : {}]", java_text(v))).collect()
}

/// The metadata fields the default distribution registers (probed on a
/// live 9.6.0 node, x-pack's included).
pub const METADATA_FIELDS: &[&str] = &[
    "_source", "_routing", "_id", "_index", "_ignored", "_seq_no", "_version", "_field_names", "_doc_count",
    "_nested_path", "_ignored_source", "_tsid", "_ts_routing_hash", "_data_stream_timestamp", "_tier", "_feature",
    "_index_mode",
];

/// MapperRegistry's metadata mappers: the distribution's, and those of the
/// node's installed plugins (mapper-size's `_size`).
pub fn is_registered_metadata_field(name: &str) -> bool {
    METADATA_FIELDS.contains(&name) || (name == size::NAME && size::installed())
}

/// IndexMode.HOST_NAME
pub const HOST_NAME_FIELD: &str = "host.name";

impl Mapping {
    /// FieldMapper.Parameter.useTimeSeriesDocValuesSkippers: with
    /// index.mapping.use_doc_values_skipper, the fields of a time_series
    /// index keep doc values with a skip index instead of terms or points
    /// (dimensions and other fields alike: both version gates pass for the
    /// indices this node creates).
    pub fn time_series_skippers(&self) -> bool {
        self.doc_values_skipper && self.time_series.is_some()
    }

    /// The default of a field's `index` parameter in this index mode:
    /// Parameter.indexParam (keyword, ip, boolean), the number mapper's
    /// (metrics are not indexed in a time_series index without skippers)
    /// and the geo_point mapper's (a position metric is not indexed).
    pub fn default_index(&self, f: &FieldMapping) -> bool {
        let time_series = self.time_series.is_some();
        // IndexSettings.isIndexDisabledByDefault
        let disabled = self.mode.columnar.is_some_and(|c| c.index_disabled_by_default);
        match &f.kind {
            // PercolatorFieldType: IndexType.NONE
            LeafKind::Binary | LeafKind::Percolator(_) => false,
            LeafKind::Keyword { .. } | LeafKind::Ip { .. } | LeafKind::Boolean { .. } => !disabled && !self.time_series_skippers(),
            // the timestamp is indexed unless a strictly columnar index
            // gives it a skipper instead
            LeafKind::Date { .. } if f.full_path == crate::document::TIMESTAMP_FIELD => {
                self.mode.columnar.is_none() || !self.doc_values_skipper
            }
            LeafKind::Date { .. } => !disabled,
            LeafKind::Number { .. } | LeafKind::FloatingPoint { .. } => {
                if disabled || self.time_series_skippers() {
                    false
                } else {
                    !(time_series && matches!(f.time_series_metric, Some("counter" | "gauge")))
                }
            }
            // ScaledFloatFieldMapper.Builder: no time series skippers
            LeafKind::ScaledFloat(_) => !disabled && !(time_series && matches!(f.time_series_metric, Some("counter" | "gauge"))),
            LeafKind::GeoPoint { .. } => !disabled && !(time_series && f.time_series_metric == Some("position")),
            // FlattenedFieldMapper.Builder: indexed unless the index
            // disables it by default
            LeafKind::Flattened(_) => !disabled,
            // SearchAsYouTypeFieldMapper.Builder: indexed unless the index
            // disables it by default
            LeafKind::SearchAsYouType { .. } => !disabled,
            _ => true,
        }
    }

    /// FlattenedFieldMapper.Builder.build: how a flattened field keeps its
    /// doc values in this index (None for another field).
    pub fn flattened_layout(&self, f: &FieldMapping) -> Option<FlattenedLayout> {
        let LeafKind::Flattened(fl) = &f.kind else {
            return None;
        };
        let strict_columnar = self.mode.columnar.is_some();
        // usesBinaryDocValues: the index created on or after
        // FLATTENED_FIELD_TSDB_CODEC_USE_BINARY_DOC_VALUES (as every index
        // here is) with the time series doc values format
        let binary = self.mode.ts_doc_values_format;
        // preserve_leaf_arrays: exact by default where the index keeps
        // arrays in synthetic source, and in a strictly columnar index
        let exact = fl.preserve_leaf_arrays_exact.unwrap_or(self.source.keep != SourceKeepMode::None || strict_columnar);
        Some(FlattenedLayout {
            binary,
            array_order: binary && strict_columnar && exact,
            // hasRootDocValues: the index predates
            // FLATTENED_FIELD_NO_ROOT_DOC_VALUES (none here), or the field
            // indexes terms
            root_doc_values: f.index,
            exact,
            // usesBinaryDocValuesForIgnoredFields: on or after
            // STORE_IGNORED_FLATTENED_FIELDS_IN_BINARY_DOC_VALUES with the
            // time series doc values format
            ignored_binary: binary,
            // IgnoreAbove.isNoOp: a strictly columnar index drops no value
            ignore_above: fl.ignore_above.filter(|_| !strict_columnar),
            // IndexSettings.maxValueLength: a keyed value without terms in
            // binary doc values of a strictly columnar index is held to
            // the non-indexed limit, else to IndexWriter.MAX_TERM_LENGTH
            max_keyed_value_length: match self.mode.columnar {
                Some(c) if !f.index && binary => c.non_indexed_max_value_length as usize,
                _ => MAX_TERM_LENGTH,
            },
        })
    }

    /// TextFieldMapper's `norms` default: off in the columnar index modes
    /// (except the search-optimized ones) for an index created on or after
    /// DISABLE_NORMS_BY_DEFAULT_FOR_LOGSDB_AND_TSDB.
    pub fn default_text_norms(&self) -> bool {
        !self.mode.text_norms_off
    }

    /// TextFieldMapper's `index_options` default: docs in the strictly
    /// columnar modes that are not search-optimized (positions where the
    /// field sets index_phrases or configures position_increment_gap,
    /// which need them).
    pub fn default_text_index_options(&self, needs_positions: bool) -> IndexOptionsParam {
        match self.mode.text_docs_by_default && !needs_positions {
            true => IndexOptionsParam::Docs,
            false => IndexOptionsParam::Positions,
        }
    }

    /// The index-level settings of `from` (the index's mapping), which a
    /// mapping parsed from a definition does not carry.
    pub fn take_index_settings(&mut self, from: &Mapping) {
        self.source = from.source;
        self.doc_values_skipper = from.doc_values_skipper;
        self.seq_no_doc_values_only = from.seq_no_doc_values_only;
        self.seq_no_disabled = from.seq_no_disabled;
        self.time_series = from.time_series.clone();
        self.field_limits = from.field_limits;
        self.param_defaults = from.param_defaults;
        self.mode = from.mode;
    }

    /// The `index` parameter of every field that does not give it takes
    /// this index mode's default (the builders read the index settings
    /// while they parse; this model parses without them and applies the
    /// mode afterwards), and so does a text field's `norms`. A
    /// dense_vector field keeps its own `index` default.
    pub fn apply_index_defaults(&mut self) {
        let mut root = std::mem::replace(&mut self.root, ObjectMapping::new(""));
        for child in root.properties.values_mut() {
            self.apply_index_default_to(child);
        }
        self.root = root;
    }

    /// apply_index_defaults over one mapper and what it holds: a mapper
    /// built outside the mapping (a dynamic one, or an update's).
    pub fn apply_index_default_to(&self, mapper: &mut Mapper) {
        fn apply(m: &Mapping, f: &mut FieldMapping) {
            if f.echo.index_given.is_none() && !matches!(f.kind, LeafKind::DenseVector(_)) {
                f.index = m.default_index(f);
            }
            // (TextFieldMapper.useBinaryDocValuesForFallbackFields and
            // MatchOnlyTextFieldMapper's: the copies synthetic source
            // needs, likewise)
            if matches!(f.kind, LeafKind::Keyword { .. } | LeafKind::Text { .. } | LeafKind::MatchOnlyText) {
                f.echo.ignored_binary = m.mode.ts_doc_values_format;
            }
            // DocValuesParameter.defaultValues: the index's settings
            let a = &mut f.echo.dv_attrs;
            a.effective = m.mode.columnar.map(|c| ColumnarDocValues {
                multi_value: a.multi_value.unwrap_or(c.multi_value),
                nullability: a.nullability.unwrap_or(c.nullability),
                on_failure: a.on_failure.unwrap_or(c.on_failure),
            });
            // the parameters whose defaults the index settings give
            let d = m.param_defaults;
            let given = f.echo.explicit_ignore_malformed;
            let coerce_given = f.echo.explicit_coerce;
            match &mut f.kind {
                LeafKind::Number { ignore_malformed, coerce, .. }
                | LeafKind::FloatingPoint { ignore_malformed, coerce, .. }
                | LeafKind::ScaledFloat(scaled_float::ScaledFloat { ignore_malformed, coerce, .. }) => {
                    if !given {
                        *ignore_malformed = d.ignore_malformed;
                    }
                    if !coerce_given {
                        *coerce = d.coerce;
                    }
                }
                // RangeFieldMapper.COERCE_SETTING
                LeafKind::Range { coerce, .. } => {
                    if !coerce_given {
                        *coerce = d.coerce;
                    }
                }
                LeafKind::Boolean { ignore_malformed, .. }
                | LeafKind::Ip { ignore_malformed, .. }
                | LeafKind::GeoPoint { ignore_malformed, .. } => {
                    if !given {
                        *ignore_malformed = d.ignore_malformed;
                    }
                }
                LeafKind::Date { ignore_malformed, .. } => {
                    if !given {
                        *ignore_malformed = d.ignore_malformed;
                    }
                    // DateFieldMapper.Builder.build: the @timestamp of a
                    // mapping whose _data_stream_timestamp is enabled
                    // (MappingBuilder.isDataStream) keeps no malformed
                    // value unless ignore_malformed is configured, given
                    // and other than the index default
                    let configured = given && *ignore_malformed != d.ignore_malformed;
                    if f.full_path == "@timestamp" && m.metadata.data_stream_timestamp_enabled() && !configured {
                        *ignore_malformed = false;
                    }
                }
                LeafKind::Keyword { ignore_above, .. } => {
                    // Parameter.ignoreAboveParam's default: the index's
                    // ignore_above (no limit at Integer.MAX_VALUE)
                    if ignore_above.is_none() && d.ignore_above != i32::MAX {
                        *ignore_above = Some(d.ignore_above as usize);
                    }
                }
                LeafKind::Flattened(fl) => {
                    if fl.ignore_above.is_none() && d.ignore_above != i32::MAX {
                        fl.ignore_above = Some(d.ignore_above as usize);
                    }
                }
                // SparseVectorFieldMapper.Builder: store's default is
                // index.mapping.exclude_source_vectors
                LeafKind::SparseVector(sv) => {
                    if sv.store_given.is_none() {
                        f.store = d.exclude_source_vectors;
                    }
                }
                _ => {}
            }
            let norms_given = f.echo.norms_given;
            // (an annotated_text field takes its own defaults: norms,
            // positions, no doc values)
            if let (None, LeafKind::Text { norms, annotated: false, .. }) = (norms_given, &mut f.kind) {
                *norms = m.default_text_norms();
            }
            if matches!(f.kind, LeafKind::MatchOnlyText) && !f.echo.doc_values_given {
                f.doc_values = m.mode.columnar.is_some();
            }
            // BinaryFieldMapper.Builder: ENABLED_HIGH_CARDINALITY when the
            // index.mapping.source.mode setting is synthetic
            // (SourceFieldMapper.isSynthetic), and in a strictly columnar
            // index (DocValuesParameter.defaultValues)
            if matches!(f.kind, LeafKind::Binary) && !f.echo.doc_values_given {
                f.doc_values = m.source.mode == SourceMode::Synthetic || m.mode.columnar.is_some();
            }
            if let LeafKind::Text { index_options, annotated: false, .. } = &mut f.kind {
                if !f.echo.index_options_given {
                    *index_options = m.default_text_index_options(f.echo.position_increment_gap.is_some() || f.echo.index_phrases);
                }
                if !f.echo.doc_values_given {
                    f.doc_values = m.mode.columnar.is_some();
                }
            }
        }
        match mapper {
            Mapper::Object(o) => {
                for child in o.properties.values_mut() {
                    self.apply_index_default_to(child);
                }
            }
            Mapper::Leaf(f) => {
                apply(self, f);
                for sub in f.sub_fields_mut() {
                    apply(self, sub);
                }
            }
            Mapper::Alias(_) => {}
        }
    }

    /// IndexType.skippers() of the keyword, number, date, boolean and ip
    /// mappers: with index.mapping.use_doc_values_skipper, a field with
    /// doc values that is not indexed, and the @timestamp of a time_series
    /// index or of a logsdb index sorted on it (DateFieldMapper.indexType),
    /// which keeps no points then whatever `index` says; the host.name
    /// keyword of a logsdb index sorted on it
    /// (KeywordFieldMapper.shouldUseHostnameSkipper), which keeps no terms.
    pub fn doc_values_skip_index(&self, f: &FieldMapping) -> bool {
        if !f.doc_values {
            return false;
        }
        if self.mode.host_name_skipper && f.full_path == HOST_NAME_FIELD && matches!(f.kind, LeafKind::Keyword { .. }) {
            return true;
        }
        if !self.doc_values_skipper {
            return false;
        }
        match &f.kind {
            LeafKind::Date { .. } => {
                !f.index
                    || ((self.time_series.is_some() || self.mode.timestamp_skipper)
                        && f.full_path == crate::document::TIMESTAMP_FIELD)
            }
            LeafKind::Keyword { .. }
            | LeafKind::Number { .. }
            | LeafKind::FloatingPoint { .. }
            | LeafKind::Boolean { .. }
            | LeafKind::Ip { .. } => !f.index,
            _ => false,
        }
    }

    /// The field indexes terms or points (IndexType.hasTerms / hasPoints):
    /// queries read those, else the doc values.
    pub fn indexes_terms_or_points(&self, f: &FieldMapping) -> bool {
        f.index && !self.doc_values_skip_index(f)
    }

    /// Parse a mapping as given to create-index (`{"properties": ...}`) or as
    /// persisted in the cluster state (`{"_doc": {...}}`) the way
    /// MappingParser does, keys in the map's own order (the REST layer
    /// hands request mappings over in the HashMap order Elasticsearch reads
    /// them in). See Pending for the order failures surface in.
    pub fn parse(v: &Value) -> Result<Mapping, MappingError> {
        Self::parse_with(v, &IndexAnalyzers::none())
    }

    /// A mapping of an index with these analyzers.
    pub fn parse_with(v: &Value, analysis: &Arc<IndexAnalyzers>) -> Result<Mapping, MappingError> {
        Self::parse_in(v, analysis, None)
    }

    /// parse_with in an index whose mode is strictly columnar (`columnar`
    /// its settings), or not (None).
    pub fn parse_in(v: &Value, analysis: &Arc<IndexAnalyzers>, columnar: Option<ColumnarDefaults>) -> Result<Mapping, MappingError> {
        Self::parse_in_mode(v, analysis, columnar, false)
    }

    /// parse_in in an index whose mode is a vectordb one (`vectordb`), or
    /// not.
    pub fn parse_in_mode(
        v: &Value,
        analysis: &Arc<IndexAnalyzers>,
        columnar: Option<ColumnarDefaults>,
        vectordb: bool,
    ) -> Result<Mapping, MappingError> {
        let Some(mut obj) = v.as_object() else {
            return err("Failed to parse mapping: mapping must be an object");
        };
        if obj.len() == 1 {
            if let Some(Value::Object(inner)) = obj.get("_doc") {
                obj = inner;
            }
        }
        let mut m = Self::parse_root(obj, analysis, columnar, vectordb)?;
        m.build();
        Ok(m)
    }

    /// ParseFieldLimits.checkFieldNameLength over a parsed mapping, as
    /// ObjectMapper.TypeParser checks each property's name (a dotted one,
    /// split where subobjects are on, part by part) and
    /// TypeParsers.parseMultiField each multi-field's: the limits of the
    /// index's settings, which the parsing does not know here.
    pub fn check_field_name_lengths(&self, limits: &FieldLimits) -> Result<(), MappingError> {
        fn leaf(f: &FieldMapping, limits: &FieldLimits) -> Result<(), MappingError> {
            for mf in &f.multi_fields {
                let name = mf.full_path.strip_prefix(f.full_path.as_str()).and_then(|r| r.strip_prefix('.')).unwrap_or(&mf.full_path);
                if limits.name_too_long(name) {
                    return Err(mpe(limits.name_too_long_message(name)));
                }
                leaf(mf, limits)?;
            }
            Ok(())
        }
        fn object(o: &ObjectMapping, limits: &FieldLimits) -> Result<(), MappingError> {
            for (name, m) in &o.properties {
                if limits.name_too_long(name) {
                    return Err(mpe(limits.name_too_long_message(name)));
                }
                match m {
                    Mapper::Object(child) => object(child, limits)?,
                    Mapper::Leaf(f) => leaf(f, limits)?,
                    Mapper::Alias(_) => {}
                }
            }
            Ok(())
        }
        if limits.name_length >= i64::MAX as u64 {
            return Ok(());
        }
        object(&self.root, limits)
    }

    /// The build steps a parsed or merged mapping goes through
    /// (RootObjectMapper.Builder.build): the nested objects' includes, and
    /// the dimensions the fields of a pass-through object that contains
    /// dimensions inherit.
    pub fn build(&mut self) {
        resolve_nested_includes(&mut self.root, None);
        inherit_passthrough_dimensions(&mut self.root, false);
    }

    /// NestedLookup: whether any object of the mapping is nested.
    pub fn has_nested(&self) -> bool {
        fn any(o: &ObjectMapping) -> bool {
            o.properties.values().any(|m| matches!(m, Mapper::Object(c) if c.is_nested() || any(c)))
        }
        any(&self.root)
    }

    /// The object mapper at a dotted full path ("" is the root).
    pub fn object(&self, path: &str) -> Option<&ObjectMapping> {
        let mut o = &self.root;
        let mut rest = path;
        while !rest.is_empty() {
            match o.step(rest) {
                Some((Mapper::Object(child), next)) => {
                    o = child;
                    rest = next;
                }
                _ => return None,
            }
        }
        Some(o)
    }

    /// The nested object mapper at `path`, if any.
    pub fn nested_object(&self, path: &str) -> Option<&ObjectMapping> {
        self.object(path).filter(|o| o.is_nested())
    }

    /// NestedLookup.getNestedParent: the innermost nested object strictly
    /// above the field or object at `full_path`, if any.
    pub fn nested_parent(&self, full_path: &str) -> Option<&str> {
        let mut o = &self.root;
        let mut found = None;
        let mut rest = full_path;
        // the objects strictly above the path
        while let Some((Mapper::Object(child), next)) = o.step(rest) {
            if next.is_empty() {
                break;
            }
            if child.is_nested() {
                found = Some(child.full_path.as_str());
            }
            o = child;
            rest = next;
        }
        found
    }

    /// Every nested object's full path, parents before their children.
    pub fn nested_paths(&self) -> Vec<String> {
        fn walk(o: &ObjectMapping, out: &mut Vec<String>) {
            for m in o.properties.values() {
                if let Mapper::Object(c) = m {
                    if c.is_nested() {
                        out.push(c.full_path.clone());
                    }
                    walk(c, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// Parse a put-mapping body as MapperService.merge reads it:
    /// XContentHelper.convertToMap keeps the body's key order (a body that
    /// is not an object reads as an empty map), and
    /// MappingParser.parseToBuilder takes the first key's value as the
    /// mapping when that key is the type, `_doc` (the keys after it are
    /// dropped).
    pub fn parse_put(v: &Value) -> Result<Mapping, MappingError> {
        Self::parse_put_with(v, &IndexAnalyzers::none())
    }

    /// A put mapping request's mapping for an index with these analyzers.
    pub fn parse_put_with(v: &Value, analysis: &Arc<IndexAnalyzers>) -> Result<Mapping, MappingError> {
        match Self::parse_put_builders(v, analysis)? {
            (m, None) => Ok(m),
            (_, Some(e)) => Err(e),
        }
    }

    /// MappingParser.parseToBuilder of a mapping update: the update, and
    /// the failure building its mappers would report, which
    /// MapperService.merge reports only once the update's builders merged
    /// into the index's (their conflicts come first).
    pub fn parse_put_builders(
        v: &Value,
        analysis: &Arc<IndexAnalyzers>,
    ) -> Result<(Mapping, Option<MappingError>), MappingError> {
        Self::parse_put_builders_into(v, analysis, None)
    }

    /// parse_put_builders of an update to `existing`, whose objects with
    /// subobjects false keep the update's dotted names below them whole.
    pub fn parse_put_builders_into(
        v: &Value,
        analysis: &Arc<IndexAnalyzers>,
        existing: Option<&Mapping>,
    ) -> Result<(Mapping, Option<MappingError>), MappingError> {
        let flat_paths = existing.map(Mapping::flat_object_paths).unwrap_or_default();
        let columnar = existing.and_then(|m| m.mode.columnar);
        let vectordb = existing.is_some_and(|m| m.mode.vectordb);
        let empty = serde_json::Map::new();
        let obj = v.as_object().unwrap_or(&empty);
        match obj.iter().next() {
            Some((k, inner)) if k == "_doc" => match inner {
                Value::Object(inner) => Self::parse_root_builders(inner, analysis, flat_paths, columnar, vectordb, true),
                // RootObjectMapper.parse removes "subobjects" from the null map
                Value::Null => Err(failed(
                    "null_pointer_exception",
                    "Cannot invoke \"java.util.Map.remove(Object)\" because \"node\" is null",
                )),
                other => {
                    let class = java_class_name(other);
                    Err(failed(
                        "class_cast_exception",
                        format!(
                            "class {class} cannot be cast to class java.util.Map ({class} and java.util.Map are in module java.base of loader 'bootstrap')"
                        ),
                    ))
                }
            },
            _ => Self::parse_root_builders(obj, analysis, flat_paths, columnar, vectordb, true),
        }
    }

    /// The paths of the objects with subobjects false ("" the root).
    fn flat_object_paths(&self) -> std::collections::BTreeSet<String> {
        fn walk(o: &ObjectMapping, out: &mut std::collections::BTreeSet<String>) {
            if o.subobjects_disabled() {
                out.insert(o.full_path.clone());
            }
            for m in o.properties.values() {
                if let Mapper::Object(c) = m {
                    walk(c, out);
                }
            }
        }
        let mut out = std::collections::BTreeSet::new();
        walk(&self.root, &mut out);
        out
    }

    /// RootObjectMapper.parse and MappingParser.parseToBuilder on the root
    /// object's own map, then the build.
    fn parse_root(
        obj: &serde_json::Map<String, Value>,
        analysis: &Arc<IndexAnalyzers>,
        columnar: Option<ColumnarDefaults>,
        vectordb: bool,
    ) -> Result<Mapping, MappingError> {
        match Self::parse_root_builders(obj, analysis, Default::default(), columnar, vectordb, false)? {
            (mut m, None) => {
                // MapperService.applyFieldsBudget merges the builders into
                // an empty root, flattening its children when it has
                // subobjects false (a failure there is not wrapped); then
                // RootObjectMapper.Builder.build: buildMappers, then the
                // MappingLookup of the built mapping
                if m.root.subobjects_disabled() {
                    let dynamic = m.root.dynamic.unwrap_or(Dynamic::True);
                    flatten_children(&mut m.root, dynamic, &mut m.prefix_properties)?;
                }
                flatten_subobjects(&mut m.root, Dynamic::True, &mut m.prefix_properties)?;
                m.check_passthrough_priorities().map_err(|e| MappingError::built("mapper_exception", e))?;
                Ok(m)
            }
            (_, Some(e)) => Err(e),
        }
    }

    /// parse_root with the build's failure held back.
    fn parse_root_builders(
        obj: &serde_json::Map<String, Value>,
        analysis: &Arc<IndexAnalyzers>,
        flat_paths: std::collections::BTreeSet<String>,
        columnar: Option<ColumnarDefaults>,
        vectordb: bool,
        update: bool,
    ) -> Result<(Mapping, Option<MappingError>), MappingError> {
        let mut pending = Pending { analysis: analysis.clone(), flat_paths, columnar, vectordb, update, ..Pending::default() };
        let mut root = ObjectMapping::new("");
        root.columnar = columnar.is_some();
        let mut m = Mapping {
            root: root.clone(),
            prefix_properties: PrefixMap::new(),
            source: SourceConfig::default(),
            doc_values_skipper: false,
            seq_no_doc_values_only: false,
            seq_no_disabled: false,
            slice_enabled: false,
            meta: None,
            date_detection: None,
            numeric_detection: None,
            dynamic_templates: None,
            metadata: MetadataMappers::default(),
            time_series: None,
            field_limits: FieldLimits::default(),
            dynamic_strings: DynamicStrings::default(),
            param_defaults: ParamDefaults::default(),
            mode: ModeDefaults { vectordb, ..ModeDefaults::default() },
            declared_fields: declared_fields(obj.get("properties")),
            analysis: analysis.clone(),
            runtime: BTreeMap::new(),
            runtime_removed: Vec::new(),
        };
        let root_unsupported = |k: &str| format!("root mapping parameter [{k}] is not supported yet");
        // RootObjectMapper.parse: parseSubobjects first
        if let Some(sub) = obj.get("subobjects").filter(|v| !v.is_null()) {
            root.subobjects = columnar_subobjects(parse_subobjects(sub)?, &pending)?;
        }
        let mut remaining: Vec<(&String, &Value)> = Vec::new();
        for (k, val) in obj {
            match k.as_str() {
                "subobjects" => {}
                // parseObjectOrDocumentTypeProperties
                "dynamic" => root.dynamic = Some(columnar_dynamic(parse_dynamic(val)?, &pending)?),
                "enabled" => {
                    root.enabled = node_bool(val, "enabled.enabled")?;
                    root.explicit_enabled = true;
                    // RootObjectMapper.Builder.build
                    if !root.enabled && pending.columnar.is_some() {
                        pending.build(MappingError::built("mapper_parsing_exception", ROOT_DISABLED_IN_COLUMNAR));
                    }
                }
                "properties" => {
                    pending.flat = root.subobjects_disabled() || pending.flat_paths.contains("");
                    parse_properties(val, "", &mut root.properties, &mut pending)?;
                    pending.flat = false;
                }
                "synthetic_source_keep" => {
                    columnar_object_keep(k, ROOT_BUILDER_NAME, &pending)?;
                    let keep = source_keep_mode(val)?;
                    if keep == SourceKeepMode::All {
                        return Err(mpe("root object can't be configured with [synthetic_source_keep:all]"));
                    }
                    root.source_keep = Some(keep);
                }
                // ObjectMapper.TypeParser: the legacy parameter keeps
                // arrays, whatever its value
                "store_array_source" => {
                    columnar_object_keep(k, ROOT_BUILDER_NAME, &pending)?;
                    root.source_keep = Some(SourceKeepMode::Arrays)
                }
                // include_in_all only logs a deprecation warning
                "include_in_all" => pending.unsupported(root_unsupported(k)),
                // RootObjectMapper.processField
                "date_detection" => m.date_detection = Some(node_bool(val, "date_detection")?),
                "numeric_detection" => m.numeric_detection = Some(node_bool(val, "numeric_detection")?),
                "dynamic_templates" => {
                    m.dynamic_templates = Some(dynamic_template::parse_dynamic_templates(val, &mut pending)?)
                }
                "runtime" => match val {
                    Value::Object(fields) => {
                        let section = runtime::parse_section(fields, &mut pending)?;
                        // IndexMode.validateMapping (validateNoMappingRuntimeFields),
                        // once the mapping is built
                        if let (Some(c), false) = (pending.columnar, section.fields.is_empty()) {
                            pending.build(MappingError::built(
                                "illegal_argument_exception",
                                format!("mapping-level runtime fields are not allowed in index using [{}] index mode", c.mode_name),
                            ));
                        }
                        m.runtime = section.fields;
                        m.runtime_removed = section.removed;
                    }
                    _ => return Err(failed("parse_exception", "runtime must be a map type")),
                },
                "prefix_properties" => {
                    let Some(prefixes) = val.as_object() else {
                        return Err(mpe("[prefix_properties] must be an object"));
                    };
                    for (prefix, node) in prefixes {
                        let Some(facets) = node.as_object() else {
                            return Err(mpe(format!("[prefix_properties.{prefix}] must be an object")));
                        };
                        let present = |name: &str| facets.get(name).filter(|v| !v.is_null());
                        let mut pp = PrefixProperties::default();
                        if let Some(v) = present("dynamic") {
                            pp.dynamic = Some(parse_prefix_dynamic(prefix, v)?);
                        }
                        if let Some(v) = present("passthrough") {
                            pp.passthrough = Some(parse_prefix_passthrough(prefix, v)?);
                        }
                        if let Some(v) = present("enabled") {
                            pp.enabled = Some(node_bool(v, &format!("prefix_properties.{prefix}.enabled"))?);
                        }
                        // builder.prefixProperties.put
                        m.prefix_properties.insert(prefix.clone(), pp);
                    }
                }
                "date_formats" | "dynamic_date_formats" => pending.unsupported(root_unsupported(k)),
                _ => remaining.push((k, val)),
            }
        }
        // MappingParser.parseToBuilder: the metadata fields, then _meta,
        // then whatever is left
        let mut rest: Vec<(&String, &Value)> = Vec::new();
        let mut meta = None;
        for (k, val) in remaining {
            if is_registered_metadata_field(k) {
                let Some(params) = val.as_object() else {
                    return Err(iae(format!("[{k}] config must be an object")));
                };
                match k.as_str() {
                    "_routing" => {
                        (m.metadata.routing_required, m.metadata.routing_doc_values) = parse_routing_params(params)?;
                    }
                    "_source" => m.metadata.source = Some(parse_source_params(params, &mut pending)?),
                    size::NAME => m.metadata.size = Some(size::parse_params(params)?),
                    "_data_stream_timestamp" => {
                        let mut enabled = None;
                        for (name, v) in params {
                            match name.as_str() {
                                "enabled" => enabled = Some(metadata_bool(v)?),
                                _ => return Err(unknown_metadata_param(name, k)),
                            }
                        }
                        m.metadata.data_stream_timestamp = enabled;
                    }
                    // IdFieldMapper.PARSER over ProvidedIdFieldMapper.Builder
                    // (the time_series refusal is the index's to make)
                    "_id" => m.metadata.id_mode = parse_id_params(params, &pending)?,
                    // FixedTypeParser
                    "_doc_count" | "_ignored" | "_ignored_source" | "_index" | "_index_mode" | "_nested_path"
                    | "_seq_no" | "_tsid" | "_ts_routing_hash" | "_version" => {
                        return Err(mpe(format!("{k} is not configurable")))
                    }
                    _ => pending.unsupported(root_unsupported(k)),
                }
            } else if k == "_meta" {
                meta = Some(val);
            } else {
                rest.push((k, val));
            }
        }
        match meta {
            None | Some(Value::Null) => {}
            Some(Value::Object(o)) => {
                // new HashMap<>(removed)
                let keys: Vec<&str> = o.keys().map(String::as_str).collect();
                let entries: Vec<(&String, &Value)> = o.iter().collect();
                m.meta = Some(
                    core_codec_lucene::java_hash::hash_map_copy_order(&keys)
                        .into_iter()
                        .map(|i| (entries[i].0.clone(), entries[i].1.clone()))
                        .collect(),
                );
            }
            Some(other) => {
                let class = java_class_name(other);
                return Err(failed(
                    "class_cast_exception",
                    format!(
                        "class {class} cannot be cast to class java.util.Map ({class} and java.util.Map are in module java.base of loader 'bootstrap')"
                    ),
                ));
            }
        }
        if !rest.is_empty() {
            return Err(mpe(format!("Root mapping definition has unsupported parameters: {}", remaining_fields(&rest))));
        }
        m.root = root;
        // MappingLookup: RuntimeField.collectFieldTypes
        if let Err((ty, message)) = runtime::check_field_types(&m.runtime) {
            pending.build(MappingError::built(ty, message));
        }
        pending.finish_builders(m)
    }

    /// Whether a runtime field type of the mapping has the name (the
    /// field types its runtime fields expose).
    pub fn is_runtime_field(&self, name: &str) -> bool {
        self.runtime.values().any(|f| f.field_type_names().iter().any(|n| n == name))
    }

    /// MappingLookup.validateDoesNotShadow for a time_series index: the
    /// first runtime field type (in the order the runtime fields' HashMap
    /// holds them) that shadows a dimension or a metric, as the
    /// MapperParsingException's message.
    pub fn runtime_shadowing(&self) -> Option<String> {
        let names: Vec<&str> = self.runtime.keys().map(String::as_str).collect();
        for i in core_codec_lucene::java_hash::hash_map_order(&names) {
            for name in self.runtime[names[i]].field_type_names() {
                let Some(shadowed) = self.lookup(&name) else { continue };
                if shadowed.is_dimension() {
                    return Some(format!("Field [{name}] attempted to shadow a time_series_dimension"));
                }
                if shadowed.time_series_metric.is_some() {
                    return Some(format!("Field [{name}] attempted to shadow a time_series_metric"));
                }
            }
        }
        None
    }

    /// RootObjectMapper.dateDetection()
    pub fn date_detection(&self) -> bool {
        self.date_detection.unwrap_or(true)
    }

    /// RootObjectMapper.numericDetection()
    pub fn numeric_detection(&self) -> bool {
        self.numeric_detection.unwrap_or(false)
    }

    /// RootObjectMapper.canRetainUnmappedFields: a document may keep a field
    /// no mapper holds, because the root or an object below it is disabled
    /// or has dynamic false or runtime, or a prefix of a strictly columnar
    /// index is (prefix_properties); or the mapping has runtime fields.
    pub fn can_retain_unmapped_fields(&self) -> bool {
        fn retains(o: &ObjectMapping) -> bool {
            !o.enabled
                || matches!(o.dynamic, Some(Dynamic::False | Dynamic::Runtime))
                || o.properties.values().any(|m| matches!(m, Mapper::Object(child) if retains(child)))
        }
        !self.runtime.is_empty()
            || retains(&self.root)
            || self
                .prefix_properties
                .values()
                .any(|p| p.enabled == Some(false) || matches!(p.dynamic, Some(Dynamic::False | Dynamic::Runtime)))
    }

    /// RootObjectMapper.resolveDynamic as DocumentParserContext.resolveDynamic
    /// calls it: in a strictly columnar index, the dynamic of the closest
    /// prefix of `full_path` (itself or a dotted ancestor) that declares
    /// one, false below a disabled prefix; else `fallback`.
    pub fn resolve_dynamic(&self, full_path: &str, fallback: Dynamic) -> Dynamic {
        if !self.root.columnar || self.prefix_properties.is_empty() {
            return fallback;
        }
        // headMap(fullPath, true).descendingMap(): the longest match first
        for (prefix, pp) in self.prefix_properties.range::<str, _>((std::ops::Bound::Unbounded, std::ops::Bound::Included(full_path))).rev() {
            if pp.dynamic.is_none() && pp.enabled != Some(false) {
                continue;
            }
            let matches = full_path == prefix
                || full_path.strip_prefix(prefix.as_str()).is_some_and(|rest| rest.starts_with('.'));
            if matches {
                if pp.enabled == Some(false) {
                    return Dynamic::False;
                }
                return pp.dynamic.expect("checked above");
            }
        }
        fallback
    }

    /// Mapping.getRoot().getTotalFieldsCount(): every object and field
    /// mapper below the root, multi-fields included (no runtime fields).
    /// RootObjectMapper.getTotalFieldsCount: the mappers, and each runtime
    /// field
    pub fn total_fields_count(&self) -> usize {
        self.root.total_fields_count() + self.runtime.len()
    }

    /// MappingLookup.syntheticVectorFields: the full paths of the fields
    /// whose values the stored _source leaves out, to be put back from the
    /// index when fetched. Every dense_vector field: its mapper has a
    /// synthetic vectors loader once index.mapping.exclude_source_vectors
    /// is true (the default on indices of this version) and the source is
    /// stored (always, here).
    pub fn synthetic_vector_fields(&self) -> std::collections::HashSet<String> {
        self.synthetic_vector_field_list().into_iter().collect()
    }

    /// FieldMapper.validate's doValidate of the dimensions (KeywordFieldMapper,
    /// NumberFieldMapper, IpFieldMapper, BooleanFieldMapper): a dimension
    /// inside a nested object fails with this IllegalArgumentException
    /// message. Each
    /// field's multi-fields are checked before it, the fields in name order
    /// (D-0022's caveat on the walk order applies).
    pub fn dimension_in_nested(&self) -> Option<String> {
        fn check(m: &Mapping, f: &FieldMapping) -> Option<String> {
            for sub in f.sub_fields() {
                if let Some(e) = check(m, sub) {
                    return Some(e);
                }
            }
            (f.time_series_dimension && m.nested_parent(&f.full_path).is_some())
                .then(|| format!("time_series_dimension can't be configured in nested field [{}]", f.full_path))
        }
        fn walk(m: &Mapping, o: &ObjectMapping) -> Option<String> {
            o.properties.values().find_map(|child| match child {
                Mapper::Leaf(f) => check(m, f),
                Mapper::Object(c) => walk(m, c),
                Mapper::Alias(_) => None,
            })
        }
        walk(self, &self.root)
    }

    /// FieldTypeLookup.getCopyToDestinationFields: every field some field
    /// mapper copies to.
    pub fn copy_to_destinations(&self) -> std::collections::HashSet<String> {
        fn add(f: &FieldMapping, out: &mut std::collections::HashSet<String>) {
            out.extend(f.copy_to.iter().cloned());
            f.sub_fields().for_each(|s| add(s, out));
        }
        fn walk(o: &ObjectMapping, out: &mut std::collections::HashSet<String>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) => add(f, out),
                    Mapper::Object(c) => walk(c, out),
                    Mapper::Alias(_) => {}
                }
            }
        }
        let mut out = std::collections::HashSet::new();
        walk(&self.root, &mut out);
        out
    }

    /// FieldMapper.validate's copy_to checks, the field mappers walked as
    /// dimension_in_nested walks them (a field, then its multi-fields): a
    /// multi-field copies nothing, a target is neither a multi-field nor
    /// an object, and lies in the source's nested document or one of its
    /// parents.
    pub fn copy_to_error(&self) -> Option<String> {
        fn is_multi_field(o: &ObjectMapping, path: &str) -> bool {
            o.properties.values().any(|m| match m {
                Mapper::Leaf(f) => f.multi_fields.iter().any(|s| s.full_path == path),
                Mapper::Object(c) => is_multi_field(c, path),
                Mapper::Alias(_) => false,
            })
        }
        fn check(m: &Mapping, f: &FieldMapping, multi_field: bool) -> Option<String> {
            if !f.copy_to.is_empty() {
                if multi_field {
                    return Some(format!("[copy_to] may not be used to copy from a multi-field: [{}]", f.full_path));
                }
                let source = m.nested_parent(&f.full_path);
                for target in &f.copy_to {
                    if is_multi_field(&m.root, target) {
                        return Some(format!("[copy_to] may not be used to copy to a multi-field: [{target}]"));
                    }
                    if !target.is_empty() && m.object(target).is_some() {
                        return Some(format!("Cannot copy to field [{target}] since it is mapped as an object"));
                    }
                    // checkNestedScopeCompatibility
                    let scope = m.nested_parent(target);
                    let parent_of_source = match (source, scope) {
                        (Some(s), Some(t)) => s == t || s.starts_with(&format!("{t}.")),
                        (_, t) => t.is_none(),
                    };
                    if !parent_of_source {
                        return Some(format!(
                            "Illegal combination of [copy_to] and [nested] mappings: [copy_to] may only copy data to the current nested \
                             document or any of its parents, however one [copy_to] directive is trying to copy data from nested object [{}] \
                             to [{}]",
                            source.unwrap_or("null"),
                            scope.unwrap_or("null")
                        ));
                    }
                }
            }
            f.multi_fields.iter().find_map(|sub| check(m, sub, true))
        }
        fn walk(m: &Mapping, o: &ObjectMapping) -> Option<String> {
            o.properties.values().find_map(|child| match child {
                Mapper::Leaf(f) => check(m, f, false),
                Mapper::Object(c) => walk(m, c),
                Mapper::Alias(_) => None,
            })
        }
        walk(self, &self.root)
    }

    /// MappingLookup.firstFieldNotReconstructableFromDocValues: a field
    /// (not a multi-field) whose synthetic source is the fallback (all of
    /// its values kept as given), which a strictly columnar index refuses.
    pub fn first_field_not_reconstructable(&self) -> Option<String> {
        fn walk(o: &ObjectMapping) -> Option<String> {
            o.properties.values().find_map(|child| match child {
                Mapper::Leaf(f) => crate::synthetic::is_fallback(f).then(|| f.full_path.clone()),
                Mapper::Object(c) => walk(c),
                Mapper::Alias(_) => None,
            })
        }
        walk(&self.root)
    }

    /// CompletionFieldMapper.doValidate: each geo context mapping's path
    /// must be a mapped geo_point (GeoContextMapping.validateReferences,
    /// an ElasticsearchParseException otherwise); the completion fields
    /// walked as dimension_in_nested walks the fields.
    pub fn geo_context_reference_error(&self) -> Option<String> {
        fn check(m: &Mapping, f: &FieldMapping) -> Option<String> {
            for sub in f.sub_fields() {
                if let Some(e) = check(m, sub) {
                    return Some(e);
                }
            }
            let LeafKind::Completion(c) = &f.kind else { return None };
            c.contexts.as_deref()?.iter().find_map(|ctx| {
                let (completion::ContextKind::Geo { .. }, Some(path)) = (&ctx.kind, &ctx.path) else { return None };
                match m.lookup(path) {
                    None => Some(format!("field [{path}] referenced in context [{}] is not defined in the mapping", ctx.name)),
                    Some(target) if target.kind.type_name() != "geo_point" => Some(format!(
                        "field [{path}] referenced in context [{}] must be mapped to geo_point, found [{}]",
                        ctx.name,
                        target.kind.type_name()
                    )),
                    Some(_) => None,
                }
            })
        }
        fn walk(m: &Mapping, o: &ObjectMapping) -> Option<String> {
            o.properties.values().find_map(|child| match child {
                Mapper::Leaf(f) => check(m, f),
                Mapper::Object(c) => walk(m, c),
                Mapper::Alias(_) => None,
            })
        }
        walk(self, &self.root)
    }

    /// MappingLookup.requiredFields(scope): the [nullability=false] fields
    /// (multi-fields included) whose nearest nested object is `scope` (""
    /// the root), which each document of that scope must give a non-null
    /// value, with their on_failure; by name. Only the strictly columnar
    /// modes have them.
    pub fn required_fields(&self, scope: &str) -> Vec<(&str, OnFailure)> {
        fn add<'m>(f: &'m FieldMapping, out: &mut Vec<(&'m str, OnFailure)>) {
            if !f.is_nullable() {
                out.push((f.full_path.as_str(), f.columnar_doc_values().on_failure));
            }
            for sub in f.sub_fields() {
                add(sub, out);
            }
        }
        fn walk<'m>(o: &'m ObjectMapping, out: &mut Vec<(&'m str, OnFailure)>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) => add(f, out),
                    Mapper::Object(child) => walk(child, out),
                    Mapper::Alias(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        if self.mode.columnar.is_some() {
            walk(&self.root, &mut out);
        }
        // MappingLookup.requiredFields(nestedParent): those whose nearest
        // nested object is `scope` ("" none)
        out.retain(|(name, _)| self.nested_parent(name).unwrap_or("") == scope);
        out.sort_by_key(|(name, _)| *name);
        out
    }

    /// ProvidedIdFieldMapper in Mode.COLUMNAR: `_id` indexed and in binary
    /// doc values, not stored (the `_id` mapping's mode, else the one
    /// index.mapping.use_columnar_id_mode_by_default gives).
    pub fn columnar_id(&self) -> bool {
        self.id_mode() == IdMode::Columnar
    }

    /// The `_id` mapper's mode: the mapping's, else its default (always
    /// the default in a slice-enabled index, whose SliceIdFieldMapper
    /// takes no parameters).
    pub fn id_mode(&self) -> IdMode {
        if self.slice_enabled {
            return self.default_id_mode();
        }
        self.metadata.id_mode.unwrap_or(self.default_id_mode())
    }

    /// RoutingFieldMapper.docValues(): whether `_routing` is kept in
    /// sorted doc values with a skip index rather than as an indexed,
    /// stored term (the mapping's, else its default).
    pub fn routing_doc_values(&self) -> bool {
        self.metadata.routing_doc_values.unwrap_or(self.default_routing_doc_values())
    }

    /// RoutingFieldMapper.PARSER's default: doc values in a slice-enabled
    /// or strictly columnar index.
    pub fn default_routing_doc_values(&self) -> bool {
        self.slice_enabled || self.mode.columnar.is_some()
    }

    /// RoutingFieldMapper.required(): the mapping's, else its default.
    pub fn routing_required(&self) -> bool {
        self.metadata.routing_required.unwrap_or(self.default_routing_required())
    }

    /// RoutingFieldMapper.PARSER's default: required in a slice-enabled
    /// index.
    pub fn default_routing_required(&self) -> bool {
        self.slice_enabled
    }

    /// ProvidedIdFieldMapper.Builder's default mode
    /// (IndexSettings.isUseColumnarIdByDefault).
    pub fn default_id_mode(&self) -> IdMode {
        if self.mode.columnar.is_some_and(|c| c.columnar_id_by_default) {
            IdMode::Columnar
        } else {
            IdMode::Document
        }
    }

    /// MapperService.getEagerGlobalOrdinalsFields: the mapped fields,
    /// multi-fields included, with eager_global_ordinals (keyword, text and
    /// flattened fields), walked depth first in name order.
    pub fn eager_global_ordinals_fields(&self) -> Vec<&FieldMapping> {
        fn add<'m>(f: &'m FieldMapping, out: &mut Vec<&'m FieldMapping>) {
            if f.echo.eager_global_ordinals {
                out.push(f);
            }
            for sub in f.sub_fields() {
                add(sub, out);
            }
        }
        fn walk<'m>(o: &'m ObjectMapping, out: &mut Vec<&'m FieldMapping>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) => add(f, out),
                    Mapper::Object(child) => walk(child, out),
                    Mapper::Alias(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// SimilarityService.similarity with the mapping's field lookup
    /// (PerFieldSimilarity): the similarity of each Lucene field whose
    /// field type names one (TextSearchInfo.similarity), else the index's
    /// default. A search_as_you_type field's prefix and shingle fields
    /// share its similarity; a text field's index_prefixes and
    /// index_phrases fields are not field types of the lookup, and a
    /// flattened field's similarity reaches no field type: those score
    /// with the default. None when every field scores with the default
    /// BM25.
    pub fn similarity(&self) -> Option<core_codec_lucene::search::PerFieldSimilarity> {
        fn add(f: &FieldMapping, sims: &IndexSimilarities, out: &mut Vec<(String, FieldSimilarity)>) {
            if let (Some(name), false) = (&f.echo.similarity, matches!(f.kind, LeafKind::Flattened(_))) {
                if let Some(sim) = sims.get(name) {
                    out.push((f.full_path.clone(), sim.clone()));
                    if let LeafKind::SearchAsYouType { max_shingle_size, .. } = &f.kind {
                        out.push((prefix_field_name(&f.full_path), sim.clone()));
                        for n in 2..=*max_shingle_size as usize {
                            out.push((shingle_field_name(&f.full_path, n), sim.clone()));
                        }
                    }
                }
            }
            for sub in f.sub_fields() {
                add(sub, sims, out);
            }
        }
        fn walk(o: &ObjectMapping, sims: &IndexSimilarities, out: &mut Vec<(String, FieldSimilarity)>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) => add(f, sims, out),
                    Mapper::Object(child) => walk(child, sims, out),
                    Mapper::Alias(_) => {}
                }
            }
        }
        use crate::similarity::IndexSimilarities;
        use core_codec_lucene::search::FieldSimilarity;
        let sims = self.analysis.similarities();
        let mut fields = Vec::new();
        walk(&self.root, sims, &mut fields);
        let bm25 = sims.get(crate::similarity::DEFAULT_SIMILARITY);
        if sims.is_empty() && fields.iter().all(|(_, s)| Some(s) == bm25.as_ref()) {
            return None;
        }
        Some(sims.per_field(fields))
    }

    /// MappingLookup.vectorEmbeddingFields: the dense_vector and
    /// sparse_vector fields (isVectorEmbedding), walked depth first in name
    /// order.
    pub fn vector_embedding_fields(&self) -> Vec<String> {
        fn walk(o: &ObjectMapping, out: &mut Vec<String>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) if matches!(f.kind, LeafKind::DenseVector(_) | LeafKind::SparseVector(_)) => {
                        out.push(f.full_path.clone())
                    }
                    Mapper::Leaf(_) | Mapper::Alias(_) => {}
                    Mapper::Object(child) => walk(child, out),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// The full paths of the mapping's dense_vector (`sparse` false) or
    /// sparse_vector fields, walked depth first in name order
    /// (MappingLookup.fieldMappers filtered by mapper class).
    pub fn vector_fields(&self, sparse: bool) -> Vec<String> {
        fn walk(o: &ObjectMapping, sparse: bool, out: &mut Vec<String>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) => {
                        let hit = match &f.kind {
                            LeafKind::DenseVector(_) => !sparse,
                            LeafKind::SparseVector(_) => sparse,
                            _ => false,
                        };
                        if hit {
                            out.push(f.full_path.clone());
                        }
                    }
                    Mapper::Object(child) => walk(child, sparse, out),
                    Mapper::Alias(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, sparse, &mut out);
        out
    }

    /// MappingLookup.syntheticVectorFields in its iteration order: the
    /// mapping's fields walked depth first, each object's fields in name
    /// order here (Elasticsearch walks an object's fields in the order of
    /// an immutable map, which changes from one JVM to the next; DIVERGENCES
    /// D-0022).
    pub fn synthetic_vector_field_list(&self) -> Vec<String> {
        // index.mapping.exclude_source_vectors false keeps the vectors
        let vectors = self.param_defaults.exclude_source_vectors;
        let source_stored = self.source.mode != SourceMode::Synthetic;
        let columnar_stored = self.source.mode == SourceMode::ColumnarStored;
        let collect = |f: &FieldMapping| match &f.kind {
            LeafKind::DenseVector(_) => vectors,
            // SparseVectorFieldMapper: a stored field's values are left
            // out of a stored (or columnar_stored) source
            // (isExcludeSourceVectorsFinal)
            LeafKind::SparseVector(_) => vectors && f.store && source_stored,
            // BinaryFieldMapper.patchedIntoSource: the ColumNAR layouts
            // keep array order and duplicates; the values an on_failure
            // ignore sets aside only the source blob keeps
            LeafKind::Binary => columnar_stored && f.columnar_binary().is_some() && !crate::synthetic::on_failure_ignore(f),
            _ => false,
        };
        fn walk(o: &ObjectMapping, collect: &dyn Fn(&FieldMapping) -> bool, out: &mut Vec<String>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) if collect(f) => out.push(f.full_path.clone()),
                    Mapper::Leaf(_) | Mapper::Alias(_) => {}
                    Mapper::Object(child) => walk(child, collect, out),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &collect, &mut out);
        out
    }

    /// The mapping a dynamic update gives (MetadataMappingService merging a
    /// MAPPING_AUTO_UPDATE): every new mapper inserted at its path, parents
    /// first. A path the mapping already holds (a concurrent update added
    /// it) keeps its mapper: an auto update never changes a field's type
    /// (FieldMapper.Builder.mergeWith); an object meeting a field is
    /// MapperErrors.throwObjectMappingConflictError. A dense_vector field
    /// meeting itself is the dims its first document set, merged as a
    /// mapping update merges them (validated, conflicts refused).
    pub fn merge_dynamic(&self, update: &DynamicUpdate) -> Result<Mapping, crate::mapping_merge::MergeError> {
        use crate::mapping_merge::MergeError;
        let conflict = |path: &str| MergeError::IllegalArgument(format!("can't merge a non object mapping [{path}] with an object mapping"));
        let mut merged = self.clone();
        for (path, mapper) in &update.mappers {
            // ObjectMapper.Builder.addDynamic: below an object with
            // subobjects false the rest of the path names a field of that
            // object, unless a dotted prefix of it is a nested object
            let mut obj = &mut merged.root;
            let mut rest = path.as_str();
            let leaf = loop {
                let next = if obj.subobjects_disabled() {
                    let nested = (0..rest.len())
                        .filter(|&i| rest.as_bytes()[i] == b'.')
                        .find(|&i| matches!(obj.properties.get(&rest[..i]), Some(Mapper::Object(o)) if o.is_nested()));
                    match nested {
                        Some(i) => (&rest[..i], &rest[i + 1..]),
                        None => break rest,
                    }
                } else {
                    match rest.split_once('.') {
                        Some(split) => split,
                        None => break rest,
                    }
                };
                let at = &path[..path.len() - next.1.len() - 1];
                obj = match obj.properties.get_mut(next.0) {
                    Some(Mapper::Object(o)) => o,
                    _ => return Err(conflict(at)),
                };
                rest = next.1;
            };
            match (obj.properties.get(leaf), mapper) {
                (None, m) => {
                    obj.properties.insert(leaf.to_string(), m.clone());
                }
                (Some(Mapper::Leaf(mine)), Mapper::Leaf(theirs))
                    if matches!((&mine.kind, &theirs.kind), (LeafKind::DenseVector(_), LeafKind::DenseVector(_))) =>
                {
                    let merged_field = crate::mapping_merge::merge_dynamic_field(mine, theirs)?;
                    obj.properties.insert(leaf.to_string(), Mapper::Leaf(merged_field));
                }
                (Some(Mapper::Object(_)), Mapper::Object(_)) | (Some(Mapper::Leaf(_)), Mapper::Leaf(_)) => {}
                (Some(_), _) => return Err(conflict(path)),
            }
        }
        // RootObjectMapper.Builder.addRuntimeField: by name, replacing
        for field in &update.runtime {
            merged.runtime.insert(field.name.clone(), field.clone());
        }
        Ok(merged)
    }

    /// The full path of every field mapper, multi-fields included, with
    /// whether it is a dimension (the field types of MappingLookup, objects
    /// aside), depth first in name order.
    pub fn field_dimensions(&self) -> Vec<(&str, bool)> {
        fn leaf<'m>(f: &'m FieldMapping, out: &mut Vec<(&'m str, bool)>) {
            out.push((&f.full_path, f.is_dimension()));
            for sub in f.sub_fields() {
                leaf(sub, out);
            }
        }
        fn walk<'m>(o: &'m ObjectMapping, out: &mut Vec<(&'m str, bool)>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Leaf(f) => leaf(f, out),
                    Mapper::Object(c) => walk(c, out),
                    Mapper::Alias(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// The number of field aliases (MappingLookup keeps them with the field
    /// mappers, by full path).
    pub fn field_alias_count(&self) -> usize {
        fn walk(o: &ObjectMapping) -> usize {
            o.properties
                .values()
                .map(|m| match m {
                    Mapper::Alias(_) => 1,
                    Mapper::Object(c) => walk(c),
                    Mapper::Leaf(_) => 0,
                })
                .sum()
        }
        walk(&self.root)
    }

    /// Every object mapper's full path, nested ones included
    /// (MappingLookup.objectMappers), parents first.
    pub fn object_paths(&self) -> Vec<&str> {
        fn walk<'m>(o: &'m ObjectMapping, out: &mut Vec<&'m str>) {
            for m in o.properties.values() {
                if let Mapper::Object(c) = m {
                    out.push(&c.full_path);
                    walk(c, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// MappingLookup's passThroughSources: the pass-through objects, and
    /// the flattened fields that pass mapped sub-fields through; each with
    /// its full path, priority and the fields it passes through (an
    /// object's field children, a flattened field's mapped sub-fields)
    /// with the leaf name each is reachable by at the root.
    pub fn passthrough_sources(&self) -> Vec<(&str, i32, Vec<(&str, &FieldMapping)>)> {
        fn walk<'m>(o: &'m ObjectMapping, out: &mut Vec<(&'m str, i32, Vec<(&'m str, &'m FieldMapping)>)>) {
            if let Some(pt) = &o.passthrough {
                let subs = o
                    .properties
                    .iter()
                    .filter_map(|(k, m)| match m {
                        Mapper::Leaf(f) => Some((k.as_str(), f)),
                        Mapper::Object(_) | Mapper::Alias(_) => None,
                    })
                    .collect();
                out.push((&o.full_path, pt.priority, subs));
            }
            for m in o.properties.values() {
                match m {
                    Mapper::Object(c) => walk(c, out),
                    Mapper::Leaf(f) => {
                        if let LeafKind::Flattened(fl) = &f.kind {
                            if let Some(priority) = fl.passthrough_priority().filter(|_| !fl.properties.is_empty()) {
                                let subs = fl
                                    .properties
                                    .iter()
                                    .map(|p| (p.full_path.strip_prefix(&f.full_path).map_or("", |k| &k[1..]), p))
                                    .collect();
                                out.push((&f.full_path, priority, subs));
                            }
                        }
                    }
                    Mapper::Alias(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// PassThroughObjectMapper.checkForDuplicatePriorities: two sources
    /// with one priority (Elasticsearch meets the sources in an order its
    /// immutable maps salt per JVM; here by path).
    pub fn check_passthrough_priorities(&self) -> Result<(), String> {
        let mut sources = self.passthrough_sources();
        sources.sort_by(|a, b| a.0.cmp(b.0));
        let mut seen: std::collections::HashMap<i32, &str> = std::collections::HashMap::new();
        for (path, priority, _) in sources {
            if let Some(conflict) = seen.insert(priority, path) {
                return Err(format!(
                    "Pass-through source [{path}] has a conflicting param [priority={priority}] with source [{conflict}]"
                ));
            }
        }
        Ok(())
    }

    /// FieldTypeLookup's pass-through aliases
    /// (PassThroughFieldSource.resolveConflictingPriorities): each passed
    /// through field by its leaf name, the highest priority winning, a
    /// concrete field of that name winning over them all.
    pub fn passthrough_aliases(&self) -> BTreeMap<String, &FieldMapping> {
        let mut best: BTreeMap<String, (i32, &FieldMapping)> = BTreeMap::new();
        for (_, priority, subs) in self.passthrough_sources() {
            for (leaf, f) in subs {
                match best.get(leaf) {
                    Some((p, _)) if *p >= priority => {}
                    _ => {
                        best.insert(leaf.to_string(), (priority, f));
                    }
                }
            }
        }
        let mut out: BTreeMap<String, &FieldMapping> =
            best.into_iter().filter(|(name, _)| self.lookup(name).is_none()).map(|(name, (_, f))| (name, f)).collect();
        // then the prefix-based aliases of a strictly columnar index's
        // flattened pass-through objects (FieldTypeLookup's ptAliasTypes):
        // each field mapper (multi-fields included) below a prefix with a
        // pass-through priority, any priority, by its path below it; the
        // highest priority wins, a tie keeps the first met (Elasticsearch
        // meets the field mappers in the order its immutable maps salt per
        // JVM, here path order: D-0146); a name taken before wins
        if self.prefix_properties.values().any(|pp| pp.passthrough.is_some()) {
            let mut fields: Vec<&FieldMapping> = Vec::new();
            fn collect<'m>(f: &'m FieldMapping, out: &mut Vec<&'m FieldMapping>) {
                out.push(f);
                for s in f.sub_fields() {
                    collect(s, out);
                }
            }
            for m in self.root.properties.values() {
                if let Mapper::Leaf(f) = m {
                    collect(f, &mut fields);
                }
            }
            fields.sort_by(|a, b| a.full_path.cmp(&b.full_path));
            let mut prefixed: BTreeMap<String, (i32, &FieldMapping)> = BTreeMap::new();
            for f in fields {
                for (prefix, pp) in &self.prefix_properties {
                    let Some(priority) = pp.passthrough else { continue };
                    let Some(alias) = f.full_path.strip_prefix(prefix.as_str()).and_then(|r| r.strip_prefix('.')) else { continue };
                    match prefixed.get(alias) {
                        Some((p, _)) if *p >= priority => {}
                        _ => {
                            prefixed.insert(alias.to_string(), (priority, f));
                        }
                    }
                }
            }
            for (name, (_, f)) in prefixed {
                if self.lookup(&name).is_none() && self.field_alias(&name).is_none() && !self.is_metadata_mapper(&name) {
                    out.entry(name).or_insert(f);
                }
            }
        }
        out
    }

    /// The field aliases (FieldAliasMapper), walked depth first in name
    /// order.
    pub fn field_alias_mappers(&self) -> Vec<&AliasMapping> {
        fn walk<'m>(o: &'m ObjectMapping, out: &mut Vec<&'m AliasMapping>) {
            for m in o.properties.values() {
                match m {
                    Mapper::Alias(a) => out.push(a),
                    Mapper::Object(c) => walk(c, out),
                    Mapper::Leaf(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// The field alias mapped at a full dotted path.
    pub fn field_alias(&self, full_path: &str) -> Option<&AliasMapping> {
        self.field_alias_mappers().into_iter().find(|a| a.full_path == full_path)
    }

    /// Whether a name is one of the index's metadata field mappers', which
    /// are field mappers of its MappingLookup too (_tsid and
    /// _ts_routing_hash those of a time_series index only).
    pub fn is_metadata_mapper(&self, name: &str) -> bool {
        is_registered_metadata_field(name) && (self.time_series.is_some() || !matches!(name, "_tsid" | "_ts_routing_hash"))
    }

    /// The names FieldTypeLookup maps to another field's type, with that
    /// field's name: each field alias whose path is a field mapper
    /// (multi-fields and metadata fields included), then the pass-through
    /// aliases whose names are not taken.
    pub fn field_type_alias_paths(&self) -> BTreeMap<String, String> {
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        for a in self.field_alias_mappers() {
            if self.lookup(&a.path).is_some() || self.is_metadata_mapper(&a.path) {
                out.insert(a.full_path.clone(), a.path.clone());
            }
        }
        for (name, f) in self.passthrough_aliases() {
            if self.field_alias(&name).is_none() {
                out.entry(name).or_insert_with(|| f.full_path.clone());
            }
        }
        out
    }

    /// The names FieldTypeLookup maps to another field's type, with that
    /// field: each field alias whose path is a field mapper of the mapping
    /// (multi-fields included; field_type_alias_paths has those of the
    /// metadata fields too), then the pass-through aliases whose names are
    /// not taken.
    pub fn field_type_aliases(&self) -> BTreeMap<String, &FieldMapping> {
        let mut out: BTreeMap<String, &FieldMapping> = BTreeMap::new();
        for a in self.field_alias_mappers() {
            if let Some(target) = self.lookup(&a.path) {
                out.insert(a.full_path.clone(), target);
            }
        }
        for (name, f) in self.passthrough_aliases() {
            if self.field_alias(&name).is_none() {
                out.entry(name).or_insert(f);
            }
        }
        out
    }

    /// MappingLookup's checks of the field aliases: one defined at an
    /// object's or a field's path (as the lookup is built), then
    /// FieldAliasMapper.validate of each (Mapping.validate); the
    /// exception's type and message. `runtime`: whether a name is a
    /// runtime field, which FieldTypeLookup.get finds too.
    pub fn field_alias_error(&self, runtime: &dyn Fn(&str) -> bool) -> Option<(&'static str, String)> {
        let aliases = self.field_alias_mappers();
        let objects = self.object_paths();
        for a in &aliases {
            if objects.iter().any(|o| o == &a.full_path) {
                return Some(("mapper_parsing_exception", format!("Alias [{}] is defined both as an object and an alias", a.full_path)));
            }
            if self.lookup(&a.full_path).is_some() || self.is_metadata_mapper(&a.full_path) {
                return Some((
                    "mapper_parsing_exception",
                    format!("Alias [{}] is defined both as an alias and a concrete field", a.full_path),
                ));
            }
        }
        let field_type = |name: &str| {
            self.lookup(name).is_some()
                || self.is_metadata_mapper(name)
                || aliases.iter().any(|a| a.full_path == name && (self.lookup(&a.path).is_some() || self.is_metadata_mapper(&a.path)))
                || self.passthrough_aliases().contains_key(name)
                || runtime(name)
                || self.flattened_child(name).is_some()
        };
        for a in &aliases {
            let (name, target) = (&a.full_path, &a.path);
            if target == name {
                return Some((
                    "mapper_parsing_exception",
                    format!("Invalid [path] value [{target}] for field alias [{name}]: an alias cannot refer to itself."),
                ));
            }
            if !field_type(target) {
                return Some((
                    "mapper_parsing_exception",
                    format!(
                        "Invalid [path] value [{target}] for field alias [{name}]: an alias must refer to an existing field in the mappings."
                    ),
                ));
            }
            if aliases.iter().any(|b| &b.full_path == target) {
                return Some((
                    "mapper_parsing_exception",
                    format!("Invalid [path] value [{target}] for field alias [{name}]: an alias cannot refer to another alias."),
                ));
            }
            let (alias_scope, path_scope) = (self.nested_parent(name), self.nested_parent(target));
            if alias_scope != path_scope {
                let first = match alias_scope {
                    None => "The alias is not nested".to_string(),
                    Some(s) => format!("The alias's nested scope is [{s}]"),
                };
                let second = match path_scope {
                    None => "the target is not nested.".to_string(),
                    Some(s) => format!("the target's nested scope is [{s}]."),
                };
                return Some((
                    "illegal_argument_exception",
                    format!(
                        "Invalid [path] value [{target}] for field alias [{name}]: an alias must have the same nested scope as its target. {first}, but {second}"
                    ),
                ));
            }
        }
        None
    }

    /// The mapper at a full dotted path, if mapped (multi-fields included).
    pub fn lookup(&self, full_path: &str) -> Option<&FieldMapping> {
        fn find<'m>(o: &'m ObjectMapping, path: &str) -> Option<&'m FieldMapping> {
            for (name, m) in &o.properties {
                match m {
                    Mapper::Leaf(f) => {
                        if f.full_path == path {
                            return Some(f);
                        }
                        if let Some(sub) = f.sub_fields().find(|s| s.full_path == path) {
                            return Some(sub);
                        }
                    }
                    Mapper::Object(child) => {
                        let prefix = if o.full_path.is_empty() { name.clone() } else { format!("{}.{name}", o.full_path) };
                        if path.starts_with(&format!("{prefix}.")) {
                            if let Some(f) = find(child, path) {
                                return Some(f);
                            }
                        }
                    }
                    Mapper::Alias(_) => {}
                }
            }
            None
        }
        find(&self.root, full_path)
    }

    /// FieldTypeLookup.getDynamicField: a name that is not a mapped field
    /// but lies below a flattened field (the first of its dot-separated
    /// prefixes that is one) is that field's keyed sub-field: the
    /// flattened field and the key.
    pub fn flattened_child<'a>(&self, name: &'a str) -> Option<(&FieldMapping, &'a str)> {
        if self.lookup(name).is_some() {
            return None;
        }
        let aliases = self.field_type_aliases();
        if aliases.contains_key(name) {
            return None;
        }
        name.match_indices('.').find_map(|(dot, _)| {
            // FieldTypeLookup's dynamic field types hold the aliases of
            // flattened fields too
            let root = self.lookup(&name[..dot]).or_else(|| aliases.get(&name[..dot]).copied())?;
            matches!(root.kind, LeafKind::Flattened(_)).then(|| (root, &name[dot + 1..]))
        })
    }
}

/// Character.isWhitespace (what String.isBlank tests): Unicode space,
/// line and paragraph separators except the non-breaking ones, plus the
/// ASCII controls \t \n \u000B \f \r and \u001C-\u001F.
fn java_is_whitespace(c: char) -> bool {
    matches!(c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\u{1C}'..='\u{1F}' | ' ' | '\u{1680}'
        | '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{205F}' | '\u{3000}')
}

/// ObjectMapper.validateFieldName (IllegalArgumentExceptions).
fn validate_field_name(name: &str) -> Result<(), MappingError> {
    if name.is_empty() {
        return Err(MappingError::parse_iae("Failed to parse mapping: field name cannot be an empty string"));
    }
    if name.chars().all(java_is_whitespace) {
        return Err(MappingError::parse_iae("Failed to parse mapping: field name cannot contain only whitespaces"));
    }
    Ok(())
}

/// The mapper types the default distribution registers (server, modules
/// and the bundled plugins; probed against a live 9.6.0 node, since the
/// x-pack registrations cannot be read).
const KNOWN_TYPES: &[&str] = &[
    "object", "text", "keyword", "long", "integer", "short", "byte", "date", "boolean", "double", "float",
    "half_float", "scaled_float", "unsigned_long", "ip", "binary", "nested", "flattened", "geo_point",
    "geo_shape", "point", "shape", "date_nanos", "match_only_text", "wildcard", "constant_keyword", "version",
    "completion", "search_as_you_type", "token_count", "dense_vector", "sparse_vector", "rank_feature",
    "rank_features", "percolator", "join", "alias", "integer_range", "float_range", "long_range",
    "double_range", "date_range", "ip_range", "histogram", "exponential_histogram", "aggregate_metric_double",
    "counted_keyword", "semantic_text", "passthrough", "rank_vectors", "pattern_text", "tdigest",
];

/// The mapper types of the node: the distribution's, and those of its
/// installed plugins (mapper-murmur3's murmur3).
fn is_known_type(ty: &str) -> bool {
    KNOWN_TYPES.contains(&ty) || is_plugin_type(ty)
}

/// The leaf types parse_leaf maps: SUPPORTED_LEAF_TYPES and the installed
/// plugins' types.
fn is_supported_leaf_type(ty: &str) -> bool {
    SUPPORTED_LEAF_TYPES.contains(&ty) || is_plugin_type(ty)
}

/// A field type of an installed plugin
fn is_plugin_type(ty: &str) -> bool {
    (ty == murmur3::MURMUR3 && murmur3::installed()) || (ty == annotated_text::ANNOTATED_TEXT && annotated_text::installed())
}

fn unknown_type<T>(ty: &str, key: &str) -> Result<T, MappingError> {
    err(format!(
        "Failed to parse mapping: The mapper type [{ty}] declared on field [{key}] does not exist. It might have been created within a future version or requires a plugin to be installed. Check the documentation."
    ))
}

/// ObjectMapper.TypeParser.parseProperties: the declared or derived type of
/// one property (`key` as written in the mapping).
fn property_type(key: &str, obj: &serde_json::Map<String, Value>) -> Result<String, MappingError> {
    let ty = match obj.get("type") {
        None | Some(Value::Null) => {
            let has = |k: &str| obj.get(k).is_some_and(|v| !v.is_null());
            if has("properties") || (obj.len() == 1 && has("enabled")) {
                "object".to_string()
            } else {
                return err(format!("Failed to parse mapping: No type specified for field [{key}]"));
            }
        }
        Some(Value::String(t)) => t.clone(),
        Some(other) => java_class_and_text(other).1, // typeNode.toString()
    };
    if !is_known_type(&ty) {
        return unknown_type(&ty, key);
    }
    Ok(ty)
}

/// ObjectMapper.TypeParser.parseProperties. Under subobjects false a
/// dotted name is the name of one mapper (Pending::flat).
fn parse_properties(
    v: &Value,
    parent: &str,
    out: &mut BTreeMap<String, Mapper>,
    pending: &mut Pending,
) -> Result<(), MappingError> {
    let props = match v {
        Value::Object(p) => p,
        // "properties: []" stands for an empty map
        Value::Array(a) if a.is_empty() => return Ok(()),
        _ => return Err(failed("parse_exception", "properties must be a map type")),
    };
    for (key, def) in props {
        validate_field_name(key)?;
        let obj = match def {
            Value::Object(o) => o,
            // an empty array stands for an empty map (clients that cannot send one)
            Value::Array(a) if a.is_empty() => continue,
            // sic: ES prints the class of the field name
            _ => return Err(mpe(format!("Expected map for property [fields] on field [{key}] but got a class java.lang.String"))),
        };
        let ty = property_type(key, obj)?;
        if pending.flat {
            let full = if parent.is_empty() { key.clone() } else { format!("{parent}.{key}") };
            if let Some(mapper) = parse_mapper(&full, key, key, &ty, obj, pending)? {
                insert_path(out, parent, &[key.as_str()], mapper, pending);
            }
            continue;
        }
        // "a.b" in properties means object a with property b; Java's
        // String.split drops trailing empty strings
        let mut parts: Vec<&str> = key.split('.').collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        let Some((leaf, intermediates)) = parts.split_last() else {
            return Err(iae("field name cannot contain only dots"));
        };
        validate_field_name(leaf)?;
        let full = if parent.is_empty() { parts.join(".") } else { format!("{parent}.{}", parts.join(".")) };
        let mapper = parse_mapper(&full, leaf, key, &ty, obj, pending)?;
        for p in intermediates.iter().rev() {
            validate_field_name(p)?;
        }
        if let Some(mapper) = mapper {
            insert_path(out, parent, &parts, mapper, pending);
        }
    }
    Ok(())
}

/// ObjectMapper.Builder.add, merged when built: an object meeting an
/// object merges; anything else meeting a mapper is a build failure.
fn insert_path(out: &mut BTreeMap<String, Mapper>, parent: &str, parts: &[&str], m: Mapper, pending: &mut Pending) {
    let name = parts[0];
    let full = if parent.is_empty() { name.to_string() } else { format!("{parent}.{name}") };
    let conflict = |full: &str| iae(format!("can't merge a non object mapping [{full}] with an object mapping"));
    if parts.len() == 1 {
        match (out.get_mut(name), m) {
            (None, m) => {
                out.insert(name.to_string(), m);
            }
            (Some(Mapper::Object(existing)), Mapper::Object(new)) => {
                for (child, mapper) in new.properties {
                    insert_path(&mut existing.properties, &full, &[child.as_str()], mapper, pending);
                }
            }
            (Some(Mapper::Leaf(_)), Mapper::Leaf(new)) => {
                out.insert(name.to_string(), Mapper::Leaf(new));
            }
            // FieldAliasMapper.Builder.mergeWith: the incoming alias
            (Some(Mapper::Alias(_)), Mapper::Alias(new)) => {
                out.insert(name.to_string(), Mapper::Alias(new));
            }
            (Some(Mapper::Alias(_)), _) => pending.build(alias_merge_conflict(&full)),
            // FieldMapper.Builder.mergeWith: the alias's builder is no
            // field mapper's (named by its simple class name)
            (Some(Mapper::Leaf(f)), Mapper::Alias(_)) => {
                let from = f.kind.type_name();
                pending.build(iae(format!("mapper [{full}] cannot be changed from type [{from}] to [Builder]")))
            }
            (Some(_), _) => pending.build(conflict(&full)),
        }
        return;
    }
    let entry = out
        .entry(name.to_string())
        .or_insert_with(|| Mapper::Object(ObjectMapping { seq: pending.next_seq(), ..ObjectMapping::new(full.clone()) }));
    match entry {
        Mapper::Object(o) => insert_path(&mut o.properties, &full, &parts[1..], m, pending),
        Mapper::Leaf(_) => pending.build(conflict(&full)),
        Mapper::Alias(_) => pending.build(alias_merge_conflict(&full)),
    }
}

/// FieldAliasMapper.Builder.mergeWith meeting anything but an alias
pub(crate) fn alias_merge_conflict(full: &str) -> MappingError {
    iae(format!("Cannot merge a field alias mapping [{full}] with a mapping that is not for a field alias."))
}

/// Dynamic.toString: the enum constant's name.
fn dynamic_constant(d: Dynamic) -> &'static str {
    match d {
        Dynamic::True => "TRUE",
        Dynamic::False => "FALSE",
        Dynamic::Strict => "STRICT",
        Dynamic::Runtime => "RUNTIME",
    }
}

/// ObjectMapper.Builder.buildMappers (flattenBuildersIfNeeded) from `o`
/// down: an object with subobjects false takes the fields of its plain
/// object children as its own, named by their dotted path below it
/// (asFlattenedFieldBuilders), and keeps its nested children, renamed the
/// same way; then each child object builds. `inherited`: the dynamic of
/// the context `o` builds in (the root's is true).
///
/// This is the build (MapperService.buildMapping), whose failures are
/// wrapped in "Failed to parse mapping: ..."; the objects a merge flattens
/// first (flatten_children: the root's children when an index is created,
/// an object on both sides of an update) fail unwrapped. `prefixes`: the
/// root's prefix_properties, which take the settings of the objects a
/// strictly columnar index flattens.
pub(crate) fn flatten_subobjects(o: &mut ObjectMapping, inherited: Dynamic, prefixes: &mut PrefixMap) -> Result<(), MappingError> {
    // the context its children build in (createChildContext)
    let dynamic = o.dynamic.unwrap_or(inherited);
    if o.subobjects_disabled() {
        flatten_children(o, dynamic, prefixes).map_err(|e| match e.cause_type {
            "" => failed(e.error_type, e.reason),
            _ => e,
        })?;
        check_nested_prefixes(o)?;
    }
    for m in o.properties.values_mut() {
        if let Mapper::Object(c) = m {
            flatten_subobjects(c, dynamic, prefixes)?;
        }
    }
    Ok(())
}

/// flattenBuildersIfNeeded on one object's children (the object's own
/// subobjects aside: a merge flattens an update's children when the merged
/// object has subobjects false). `dynamic`: the context they build in.
pub(crate) fn flatten_children(o: &mut ObjectMapping, dynamic: Dynamic, prefixes: &mut PrefixMap) -> Result<(), MappingError> {
    let mut children: Vec<(String, Mapper)> = std::mem::take(&mut o.properties).into_iter().collect();
    children.sort_by_key(|(_, m)| mapper_seq(m));
    let parent = o.full_path.clone();
    for (key, m) in children {
        match m {
            Mapper::Object(c) if !c.is_nested() => flatten_object_into(&parent, c, dynamic, &mut o.properties, prefixes)?,
            m => {
                o.properties.insert(key, m);
            }
        }
    }
    Ok(())
}

fn mapper_seq(m: &Mapper) -> u32 {
    match m {
        Mapper::Leaf(f) => f.seq,
        Mapper::Object(o) => o.seq,
        Mapper::Alias(a) => a.seq,
    }
}

/// ObjectMapper.Builder.asFlattenedFieldBuilders: `c`'s fields (and
/// nested objects) under `parent`, keyed by their path below it; a field
/// met twice keeps the last (HashMap.put). In a strictly columnar index
/// the object's own dynamic and its being disabled go to `prefixes` under
/// its full path, and a disabled object's fields are dropped.
fn flatten_object_into(
    parent: &str,
    mut c: ObjectMapping,
    dynamic: Dynamic,
    out: &mut BTreeMap<String, Mapper>,
    prefixes: &mut PrefixMap,
) -> Result<(), MappingError> {
    ensure_flattenable(&c, dynamic)?;
    if c.columnar {
        if c.dynamic.is_some() {
            merge_prefix(prefixes, &c.full_path, PrefixProperties { dynamic: c.dynamic, ..Default::default() });
        }
        // a pass-through object's priority (ObjectMapper.Builder's
        // prefix capture); the fields of one that contains dimensions are
        // dimensions, as its builder context makes them
        if let Some(pt) = &c.passthrough {
            merge_prefix(prefixes, &c.full_path, PrefixProperties { passthrough: Some(pt.priority), ..Default::default() });
            if pt.dimensions == Some(true) {
                inherit_passthrough_dimensions(&mut c, false);
            }
        }
        if !c.enabled {
            merge_prefix(prefixes, &c.full_path, PrefixProperties { enabled: Some(false), ..Default::default() });
            return Ok(());
        }
    }
    let mut children: Vec<Mapper> = c.properties.into_values().collect();
    children.sort_by_key(mapper_seq);
    let key = |full: &str| full.strip_prefix(parent).and_then(|k| k.strip_prefix('.')).unwrap_or(full).to_string();
    for m in children {
        match m {
            Mapper::Object(child) if !child.is_nested() => flatten_object_into(parent, child, dynamic, out, prefixes)?,
            Mapper::Object(child) => {
                out.insert(key(&child.full_path), Mapper::Object(child));
            }
            Mapper::Leaf(f) => {
                out.insert(key(&f.full_path), Mapper::Leaf(f));
            }
            Mapper::Alias(a) => {
                out.insert(key(&a.full_path), Mapper::Alias(a));
            }
        }
    }
    Ok(())
}

/// ObjectMapper.Builder.ensureBuilderFlattenable
fn ensure_flattenable(c: &ObjectMapping, dynamic: Dynamic) -> Result<(), MappingError> {
    let fail = |reason: String| {
        let full = &c.full_path;
        Err(MappingError::built(
            "mapper_parsing_exception",
            format!(
                "Object mapper [{full}] was found in a context where subobjects is set to false. Auto-flattening [{full}] failed because {reason}"
            ),
        ))
    };
    // a strictly columnar index keeps the object's dynamic and enabled in
    // the root's prefix_properties instead
    if let Some(d) = c.dynamic.filter(|d| *d != dynamic && !c.columnar) {
        return fail(format!(
            "the value of [dynamic] ({}) is not compatible with the value from its parent context ({})",
            dynamic_constant(d),
            dynamic_constant(dynamic)
        ));
    }
    if let Some(keep) = c.source_keep {
        return fail(format!("the value of [synthetic_source_keep] is [ {} ]", keep.as_str()));
    }
    if !c.enabled && !c.columnar {
        return fail(format!("the value of [enabled] is [false]; no fields with the prefix [{}] are allowed", c.full_path));
    }
    if c.subobjects == Some(true) {
        return fail("the value of [subobjects] is [true]".into());
    }
    Ok(())
}

/// The ObjectMapper constructor of an object with subobjects false: a
/// nested child's fields belong in its own properties, so a dotted name
/// below a nested child's is refused.
fn check_nested_prefixes(o: &ObjectMapping) -> Result<(), MappingError> {
    for (key, m) in &o.properties {
        let Mapper::Object(nested) = m else { continue };
        let prefix = format!("{key}.");
        if let Some(conflict) = o.properties.keys().find(|k| k.starts_with(&prefix)) {
            return Err(mpe(format!(
                "Field [{}{}] cannot be added because [{}] is a nested field; its sub-fields must be declared within its [properties]",
                nested.full_path,
                &conflict[key.len()..],
                nested.full_path
            )));
        }
    }
    Ok(())
}

/// The mapper a field definition (`{"type": ..., ...}`) gives at `full`;
/// dynamic mapping builds its mappers from such definitions.
pub fn mapper_from_definition(full: &str, def: &Value, analysis: &Arc<IndexAnalyzers>) -> Result<Mapper, MappingError> {
    mapper_from_definition_in_mode(full, def, analysis, None, false)
}

/// mapper_from_definition with the builder defaults of the index's mode:
/// a strictly columnar mode's (`columnar`), a vectordb one's (`vectordb`).
pub fn mapper_from_definition_in_mode(
    full: &str,
    def: &Value,
    analysis: &Arc<IndexAnalyzers>,
    columnar: Option<ColumnarDefaults>,
    vectordb: bool,
) -> Result<Mapper, MappingError> {
    let Value::Object(obj) = def else {
        return err(format!("Failed to parse mapping: Expected map for property [fields] on field [{full}]"));
    };
    let leaf = full.rsplit('.').next().unwrap_or(full);
    let ty = property_type(leaf, obj)?;
    let mut pending = Pending { analysis: analysis.clone(), columnar, vectordb, ..Pending::default() };
    let mapper = parse_mapper(full, leaf, leaf, &ty, obj, &mut pending)?;
    let mapper = pending.finish(mapper)?;
    Ok(mapper.expect("an unsupported type is a pending failure"))
}

/// IndexService.parseRuntimeMappings: a search request's runtime_mappings
/// parsed as the index's mapper service parses runtime fields, then
/// RuntimeField.collectFieldTypes. A failure is the exception thrown, not
/// wrapped in MapperService's "Failed to parse mapping: ...": its
/// cause_type and the reason after that prefix (a script's compile error
/// in `detail`).
pub fn parse_runtime_mappings(
    node: &serde_json::Map<String, Value>,
    analysis: &Arc<IndexAnalyzers>,
) -> Result<BTreeMap<String, runtime::RuntimeField>, MappingError> {
    let mut pending = Pending { analysis: analysis.clone(), ..Pending::default() };
    let fields = runtime::parse_request_section(node, &mut pending)?;
    let fields = pending.finish(fields)?;
    if let Err((ty, message)) = runtime::check_field_types(&fields) {
        return Err(MappingError::built(ty, message));
    }
    Ok(fields)
}

/// DynamicFieldsBuilder.parseDynamicTemplateMapping: the mapper a dynamic
/// template's mapping (for type `ty`) defines for the field `name` at
/// `full` while a document is parsed.
pub(crate) fn dynamic_template_mapper(
    full: &str,
    name: &str,
    ty: &str,
    obj: &serde_json::Map<String, Value>,
    analysis: &Arc<IndexAnalyzers>,
) -> Result<Mapper, MappingError> {
    if !is_known_type(ty) {
        return Err(mpe(format!("failed to find type parsed [{ty}] for [{name}]")));
    }
    template_mapper(full, name, ty, obj, false, analysis)
}

/// typeParser.parse(name, mapping, parserContext), then build, on a
/// dynamic template's mapping for one field (RootObjectMapper.validate,
/// DynamicFieldsBuilder.parseDynamicTemplateMapping): `ty` the template's
/// mapping type (registered), `obj` the mapping, which may name no type.
/// Field types refuse a parameter they do not know as they parse; the
/// object parsers leave such keys in the map, which validation (`strict`)
/// then refuses once the mapper is built and document parsing ignores.
pub(crate) fn template_mapper(
    full: &str,
    name: &str,
    ty: &str,
    obj: &serde_json::Map<String, Value>,
    strict: bool,
    analysis: &Arc<IndexAnalyzers>,
) -> Result<Mapper, MappingError> {
    let mut pending = Pending { analysis: analysis.clone(), ..Pending::default() };
    let is_object = ty == "object" || ty == "nested";
    let (parsed, leftovers) = if is_object {
        let nested = ty == "nested";
        // parseSubobjects, parseNested and parseObjectOrDocumentTypeProperties
        // consume these; "type" stays, and validate removes it
        let consumed = |k: &str, v: &Value| {
            matches!(
                k,
                "type" | "subobjects" | "dynamic" | "enabled" | "properties" | "synthetic_source_keep"
                    | "store_array_source" | "include_in_all"
            ) || (nested && matches!(k, "include_in_parent" | "include_in_root") && !v.is_null())
        };
        let kept: serde_json::Map<String, Value> =
            obj.iter().filter(|(k, v)| consumed(k, v)).map(|(k, v)| (k.clone(), v.clone())).collect();
        let left: Vec<(&String, &Value)> = obj.iter().filter(|(k, v)| !consumed(k, v)).collect();
        (parse_mapper(full, name, name, ty, &kept, &mut pending), left)
    } else {
        (parse_mapper(full, name, name, ty, obj, &mut pending), Vec::new())
    };
    let parsed = match parsed {
        Ok(p) => p,
        // FieldMapper.Builder.parse names the type it removed from the map
        Err(mut e) if !is_object && !obj.contains_key("type") => {
            e.reason = e.reason.replace(&format!(" of type [{ty}]"), " of type [null]");
            return Err(e);
        }
        Err(e) => return Err(e),
    };
    if let Some(e) = pending.build.take() {
        return Err(e);
    }
    if strict && !leftovers.is_empty() {
        // "Unknown mapping attributes [" + the map + "]": HashMap.toString
        let text: Vec<String> = leftovers.iter().map(|(k, v)| format!("{k}={}", java_class_and_text(v).1)).collect();
        return Err(iae(format!("Unknown mapping attributes [{{{}}}]", text.join(", "))));
    }
    let mapper = pending.finish(parsed)?;
    Ok(mapper.expect("an unsupported type is a pending failure"))
}

/// A float parameter as XContentBuilder writes a Float.
pub fn float_param_value(f: f32) -> Value {
    dense_vector::float_value(f)
}

/// The field types this port maps.
const SUPPORTED_LEAF_TYPES: &[&str] = &[
    "text", "keyword", "long", "integer", "short", "byte", "double", "float", "half_float", "date", "date_nanos",
    "boolean", "ip", "binary", "geo_point", "dense_vector", "match_only_text", "flattened", "integer_range", "long_range",
    "float_range", "double_range", "date_range", "ip_range", "completion", "scaled_float", "token_count",
    "search_as_you_type",
];

/// The field types a strictly columnar index maps here: those whose
/// columns are written as Elasticsearch writes them.
const COLUMNAR_LEAF_TYPES: &[&str] = &[
    "keyword", "long", "integer", "short", "byte", "double", "float", "half_float", "date", "date_nanos", "boolean", "ip", "text",
    "match_only_text", "flattened", "dense_vector", "sparse_vector", "geo_point", "binary", "scaled_float", "integer_range",
    "long_range", "float_range", "double_range", "date_range", "ip_range",
];

/// Types whose synthetic source is FieldMapper's fallback: outside
/// multi-fields a strictly columnar index refuses them once the mapping is
/// built (IndexMode.validateAllFieldsReconstructableFromDocValues), which
/// first_field_not_reconstructable answers here.
const COLUMNAR_REFUSED_TYPES: &[&str] = &["completion", "token_count", "search_as_you_type", "rank_feature", "rank_features"];

/// A field of type `ty` in a strictly columnar index: the other types'
/// columns (payloads, failure columns) are not written here yet.
fn columnar_type_gate(full: &str, ty: &str, pending: &mut Pending) {
    if let Some(c) = pending.columnar {
        if !COLUMNAR_LEAF_TYPES.contains(&ty)
            && !COLUMNAR_REFUSED_TYPES.contains(&ty)
            && (SUPPORTED_LEAF_TYPES.contains(&ty) || matches!(ty, "dense_vector" | "sparse_vector" | "completion" | "rank_feature" | "rank_features"))
        {
            pending.unsupported(format!("field type [{ty}] on field [{full}] in a [{}] index is not supported yet", c.mode_name));
        }
    }
}

/// Registered types whose parser is not a FieldMapper.TypeParser: they
/// cannot be multi-fields.
const NON_FIELD_TYPES: &[&str] = &["object", "nested", "passthrough", "alias"];

/// typeParser.parse for one property (named `name`, written `key`), then
/// checkNoRemainingFields. None: a type this port does not support yet
/// (a pending failure).
fn parse_mapper(
    full: &str,
    name: &str,
    key: &str,
    ty: &str,
    obj: &serde_json::Map<String, Value>,
    pending: &mut Pending,
) -> Result<Option<Mapper>, MappingError> {
    if ty == "object" {
        return parse_object(full, name, key, obj, false, pending).map(|o| Some(Mapper::Object(o)));
    }
    if ty == "passthrough" {
        return parse_passthrough(full, name, key, obj, pending).map(|o| Some(Mapper::Object(o)));
    }
    if ty == "alias" {
        return parse_alias(full, name, key, obj, pending).map(|a| Some(Mapper::Alias(a)));
    }
    if ty == "nested" {
        // NestedObjectMapper.TypeParser: the nested fields limit first
        pending.nested_fields += 1;
        if pending.nested_fields > NESTED_FIELDS_LIMIT {
            return Err(mpe(format!("Limit of nested fields [{NESTED_FIELDS_LIMIT}] has been exceeded")));
        }
        return parse_object(full, name, key, obj, true, pending).map(|o| Some(Mapper::Object(o)));
    }
    columnar_type_gate(full, ty, pending);
    if ty == "dense_vector" {
        return dense_vector::parse(full, name, obj, pending).map(|f| Some(Mapper::Leaf(f)));
    }
    if ty == "completion" {
        return completion::parse(full, name, obj, false, pending).map(|f| Some(Mapper::Leaf(f)));
    }
    if ty == "sparse_vector" {
        return sparse_vector::parse(full, name, obj, pending).map(|f| Some(Mapper::Leaf(f)));
    }
    if ty == rank_feature::RANK_FEATURE || ty == rank_feature::RANK_FEATURES {
        return rank_feature::parse(full, name, ty, obj, false, pending).map(|f| Some(Mapper::Leaf(f)));
    }
    if ty == join::JOIN {
        return join::parse(full, name, obj, false, pending).map(|f| Some(Mapper::Leaf(f)));
    }
    if ty == percolator::PERCOLATOR {
        return percolator::parse(full, name, obj, pending).map(|f| Some(Mapper::Leaf(f)));
    }
    if is_supported_leaf_type(ty) {
        return parse_leaf(full, name, ty, obj, false, pending).map(|f| Some(Mapper::Leaf(f)));
    }
    pending.unsupported(format!("field type [{ty}] on field [{full}] is not supported yet"));
    Ok(None)
}

/// FieldAliasMapper.TypeParser.parse (the path removed from the map,
/// XContentMapValues.nodeStringValue of it), then checkNoRemainingFields.
fn parse_alias(
    full: &str,
    name: &str,
    key: &str,
    obj: &serde_json::Map<String, Value>,
    pending: &mut Pending,
) -> Result<AliasMapping, MappingError> {
    let path = match obj.get("path") {
        None | Some(Value::Null) => return Err(mpe(format!("The [path] property must be specified for field [{name}]."))),
        Some(Value::String(s)) => s.clone(),
        Some(other) => java_class_and_text(other).1,
    };
    let remaining: Vec<(&String, &Value)> = obj.iter().filter(|(k, _)| !matches!(k.as_str(), "type" | "path")).collect();
    if !remaining.is_empty() {
        return Err(mpe(format!("Mapping definition for [{key}] has unsupported parameters: {}", remaining_fields(&remaining))));
    }
    Ok(AliasMapping { full_path: full.to_string(), path, seq: pending.next_seq() })
}

/// ObjectMapper.TypeParser.parse (parseSubobjects, then
/// parseObjectOrDocumentTypeProperties), then checkNoRemainingFields with
/// the key as written; for a nested object (NestedObjectMapper.TypeParser)
/// parseNested comes between the two.
fn parse_object(
    full: &str,
    name: &str,
    key: &str,
    obj: &serde_json::Map<String, Value>,
    nested: bool,
    pending: &mut Pending,
) -> Result<ObjectMapping, MappingError> {
    let mut o = ObjectMapping { seq: pending.next_seq(), columnar: pending.columnar.is_some(), ..ObjectMapping::new(full) };
    let unsupported = |k: &str| format!("[{k}] on object [{full}] is not supported yet");
    if let Some(sub) = obj.get("subobjects").filter(|v| !v.is_null()) {
        o.subobjects = columnar_subobjects(parse_subobjects(sub)?, pending)?;
    }
    // NestedObjectMapper.Builder.build: a strictly columnar index takes a
    // single level of nesting. A mapping update's builders are merged
    // into the built mapping rather than built in a nested context, which
    // lets a deeper level through (as Elasticsearch does)
    if nested && pending.in_nested && pending.columnar.is_some() && !pending.update {
        pending.build(iae(format!(
            "nested object [{full}] is nested inside another nested object, but columnar index modes support only a single level of nesting"
        )));
    }
    if nested {
        let mut n = Nested::default();
        if let Some(v) = obj.get("include_in_parent").filter(|v| !v.is_null()) {
            n.include_in_parent = node_bool(v, &format!("{name}.include_in_parent"))?;
            n.explicit_include_in_parent = true;
        }
        if let Some(v) = obj.get("include_in_root").filter(|v| !v.is_null()) {
            n.include_in_root = node_bool(v, &format!("{name}.include_in_root"))?;
            n.explicit_include_in_root = true;
        }
        o.nested = Some(n);
    }
    let mut remaining: Vec<(&String, &Value)> = Vec::new();
    for (k, v) in obj {
        match k.as_str() {
            "type" | "subobjects" => {}
            "include_in_parent" | "include_in_root" if nested && !v.is_null() => {}
            "dynamic" => o.dynamic = Some(columnar_dynamic(parse_dynamic(v)?, pending)?),
            "enabled" => {
                o.enabled = node_bool(v, "enabled.enabled")?;
                o.explicit_enabled = true;
            }
            "properties" => {
                let outer = pending.flat;
                let outer_nested = pending.in_nested;
                pending.flat = o.subobjects_disabled() || (outer && !nested) || pending.flat_paths.contains(full);
                pending.in_nested |= nested;
                let parsed = parse_properties(v, full, &mut o.properties, pending);
                pending.flat = outer;
                pending.in_nested = outer_nested;
                parsed?
            }
            "synthetic_source_keep" => {
                columnar_object_keep(k, name, pending)?;
                o.source_keep = Some(source_keep_mode(v)?)
            }
            // the legacy parameter keeps arrays, whatever its value
            "store_array_source" => {
                columnar_object_keep(k, name, pending)?;
                o.source_keep = Some(SourceKeepMode::Arrays)
            }
            "include_in_all" => pending.unsupported(unsupported(k)),
            _ => remaining.push((k, v)),
        }
    }
    if !remaining.is_empty() {
        return Err(mpe(format!("Mapping definition for [{key}] has unsupported parameters: {}", remaining_fields(&remaining))));
    }
    // NestedObjectMapper.Builder.build
    if nested && o.source_keep == Some(SourceKeepMode::Arrays) {
        pending.build(failed(
            "mapper_exception",
            format!("parameter [ synthetic_source_keep ] can't be set to [arrays] for nested object [{full}]"),
        ));
    }
    Ok(o)
}

/// PassThroughObjectMapper.TypeParser.parse: parsePassthrough (its
/// time_series_dimension and priority, a null of either left in the map),
/// then parseObjectFields; `subobjects` is not one of its parameters.
/// Built, a priority left out is refused.
fn parse_passthrough(
    full: &str,
    name: &str,
    key: &str,
    obj: &serde_json::Map<String, Value>,
    pending: &mut Pending,
) -> Result<ObjectMapping, MappingError> {
    let mut pt = PassThrough { priority: -1, dimensions: None };
    if let Some(v) = obj.get("time_series_dimension").filter(|v| !v.is_null()) {
        // sic: no dot between the name and the parameter
        pt.dimensions = Some(node_bool(v, &format!("{name}time_series_dimension"))?);
    }
    if let Some(v) = obj.get("priority").filter(|v| !v.is_null()) {
        pt.priority = int_param(v)?;
    }
    let rest: serde_json::Map<String, Value> = obj
        .iter()
        .filter(|(k, v)| !(matches!(k.as_str(), "time_series_dimension" | "priority") && !v.is_null()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let mut o =
        ObjectMapping { seq: pending.next_seq(), passthrough: Some(pt), columnar: pending.columnar.is_some(), ..ObjectMapping::new(full) };
    let mut remaining: Vec<(&String, &Value)> = Vec::new();
    for (k, v) in &rest {
        match k.as_str() {
            "type" => {}
            "dynamic" => o.dynamic = Some(parse_dynamic(v)?),
            "enabled" => {
                o.enabled = node_bool(v, "enabled.enabled")?;
                o.explicit_enabled = true;
            }
            "properties" => {
                let outer = pending.flat;
                pending.flat = true;
                let parsed = parse_properties(v, full, &mut o.properties, pending);
                pending.flat = outer;
                parsed?
            }
            "synthetic_source_keep" => o.source_keep = Some(source_keep_mode(v)?),
            "store_array_source" => o.source_keep = Some(SourceKeepMode::Arrays),
            "include_in_all" => pending.unsupported(format!("[include_in_all] on object [{full}] is not supported yet")),
            _ => remaining.push((k, v)),
        }
    }
    if !remaining.is_empty() {
        return Err(mpe(format!("Mapping definition for [{key}] has unsupported parameters: {}", remaining_fields(&remaining))));
    }
    // the PassThroughObjectMapper constructor (a strictly columnar index
    // flattens the object away unbuilt: its priority, -1 when not given,
    // goes to the root's prefix_properties)
    if pt.priority < 0 && pending.columnar.is_none() {
        pending.build(failed(
            "mapper_exception",
            format!("Pass-through object [{full}] is missing a non-negative value for parameter [priority]"),
        ));
    }
    Ok(o)
}

/// The builder contexts of the mappers below `o`: a pass-through object's
/// children are built in a context that contains dimensions when it does
/// (PassThroughObjectMapper.Builder.build), any other object's in one that
/// keeps its parent's (MapperBuilderContext.createChildContext).
fn inherit_passthrough_dimensions(o: &mut ObjectMapping, contains_dimensions: bool) {
    let contains_dimensions = match &o.passthrough {
        Some(pt) => pt.dimensions == Some(true),
        None => contains_dimensions,
    };
    for m in o.properties.values_mut() {
        match m {
            Mapper::Leaf(f) if contains_dimensions => f.inherit_dimension(),
            Mapper::Object(child) => inherit_passthrough_dimensions(child, contains_dimensions),
            _ => {}
        }
    }
}

/// NestedObjectMapper.Builder.build's adjustment of include_in_root, done
/// whenever a mapping is built (not on a put-mapping body, which is merged
/// as a builder): a top-level nested object included in its parent is not
/// also included in the root, nor is a nested object included in a parent
/// that is included in the root (as the parent's include_in_root read
/// before its own adjustment).
fn resolve_nested_includes(o: &mut ObjectMapping, parent_included_in_root: Option<bool>) {
    for m in o.properties.values_mut() {
        let Mapper::Object(child) = m else { continue };
        let included = match &mut child.nested {
            None => {
                resolve_nested_includes(child, parent_included_in_root);
                continue;
            }
            Some(n) => {
                let mut included = n.include_in_root;
                let adjust = match parent_included_in_root {
                    Some(parent) => parent && n.include_in_parent,
                    None => {
                        included |= n.include_in_parent;
                        n.include_in_parent
                    }
                };
                if adjust {
                    n.include_in_root = false;
                    n.explicit_include_in_root = false;
                }
                included
            }
        };
        resolve_nested_includes(child, Some(included));
    }
}

/// TextParams.termVectors: the accepted values of `term_vector`.
const TERM_VECTOR_VALUES: [&str; 7] = [
    "no",
    "yes",
    "with_positions",
    "with_offsets",
    "with_positions_offsets",
    "with_positions_payloads",
    "with_positions_offsets_payloads",
];

/// TextParams.setTermVectorParams: (storeTermVectors, positions, offsets,
/// payloads) of a `term_vector` value.
pub fn term_vector_flags(value: &str) -> (bool, bool, bool, bool) {
    match value {
        "yes" => (true, false, false, false),
        "with_positions" => (true, true, false, false),
        "with_offsets" => (true, false, true, false),
        "with_positions_offsets" => (true, true, true, false),
        "with_positions_payloads" => (true, true, false, true),
        "with_positions_offsets_payloads" => (true, true, true, true),
        _ => (false, false, false, false),
    }
}

/// The parameters each field type registers, in getParameters() order
/// (the order validate() checks them in).
const KEYWORD_PARAMS: &[&str] = &[
    "index", "doc_values", "multi_value", "nullability", "on_failure", "store", "null_value", "eager_global_ordinals",
    "ignore_above", "index_options", "norms", "similarity", "normalizer", "normalizer_skip_store_original_value",
    "split_queries_on_whitespace", "script", "on_script_error", "meta", "time_series_dimension",
];
const TEXT_PARAMS: &[&str] = &[
    "index", "store", "doc_values", "multi_value", "nullability", "on_failure", "index_options", "norms", "term_vector",
    "analyzer", "search_analyzer", "search_quote_analyzer", "similarity", "position_increment_gap", "fielddata",
    "fielddata_frequency_filter", "eager_global_ordinals", "index_phrases", "index_prefixes", "meta",
];
const NUMBER_PARAMS: &[&str] = &[
    "index", "doc_values", "multi_value", "nullability", "on_failure", "store", "ignore_malformed", "coerce",
    "null_value", "script", "on_script_error", "meta", "time_series_dimension", "time_series_metric", "index_terms",
];
const DATE_PARAMS: &[&str] = &[
    "index", "doc_values", "multi_value", "nullability", "on_failure", "store", "format", "locale", "null_value",
    "ignore_malformed", "script", "on_script_error", "meta",
];
const BOOLEAN_PARAMS: &[&str] = &[
    "meta", "doc_values", "multi_value", "nullability", "on_failure", "index", "null_value", "store", "script",
    "on_script_error", "ignore_malformed", "time_series_dimension",
];
const IP_PARAMS: &[&str] = &[
    "index", "doc_values", "multi_value", "nullability", "on_failure", "store", "ignore_malformed", "null_value", "script",
    "on_script_error", "meta", "time_series_dimension",
];
/// RangeFieldMapper.Builder.getParameters (a plain doc_values parameter,
/// Parameter.docValuesParam: no multi_value, nullability or on_failure)
const RANGE_PARAMS: &[&str] = &["index", "doc_values", "store", "coerce", "format", "locale", "meta"];
const BINARY_PARAMS: &[&str] = &["meta", "store", "doc_values", "multi_value", "nullability", "on_failure"];
/// FlattenedFieldMapper.Builder.getParameters
const FLATTENED_PARAMS: &[&str] = &[
    "index", "doc_values", "depth_limit", "null_value", "eager_global_ordinals", "ignore_above", "index_options",
    "similarity", "split_queries_on_whitespace", "meta", "time_series_dimensions", "properties", "passthrough",
    "preserve_leaf_arrays",
];
/// MatchOnlyTextFieldMapper.Builder.getParameters
const MATCH_ONLY_TEXT_PARAMS: &[&str] = &["meta", "doc_values", "multi_value", "nullability", "on_failure", "index"];
/// SearchAsYouTypeFieldMapper.Builder.getParameters
const SEARCH_AS_YOU_TYPE_PARAMS: &[&str] = &[
    "index", "store", "doc_values", "max_shingle_size", "analyzer", "search_analyzer", "search_quote_analyzer", "similarity",
    "index_options", "norms", "term_vector", "meta",
];
/// SearchAsYouTypeFieldMapper.CONTENT_TYPE
pub const SEARCH_AS_YOU_TYPE: &str = "search_as_you_type";
/// SearchAsYouTypeFieldMapper.Defaults.MAX_SHINGLE_SIZE
pub const DEFAULT_MAX_SHINGLE_SIZE: u32 = 3;
/// SearchAsYouTypeFieldMapper.Defaults.MIN_GRAM and MAX_GRAM: the prefix
/// sub-field's edge n-gram bounds (PrefixFieldType's minChars, maxChars)
pub const SAYT_MIN_GRAM: usize = 1;
pub const SAYT_MAX_GRAM: usize = 20;

/// SearchAsYouTypeFieldMapper.getShingleFieldName
pub fn shingle_field_name(parent: &str, shingle_size: usize) -> String {
    format!("{parent}._{shingle_size}gram")
}

/// The prefix sub-field (SearchAsYouTypeFieldMapper.PREFIX_FIELD_SUFFIX)
pub fn prefix_field_name(parent: &str) -> String {
    format!("{parent}._index_prefix")
}

/// SearchAsYouTypeAnalyzer.withShingleAndPrefix over the root's tokens: the
/// positions TrailingShingleTokenFilter ends the stream with (the shingle
/// size less one, in place of the stream's own), the shingles of the
/// largest size and their edge n-grams, the originals kept: the prefix
/// sub-field's terms.
pub fn sayt_prefix_tokens(analyzed: &core_analysis_lucene::Analyzed, max_shingle_size: usize) -> core_analysis_lucene::Analyzed {
    let mut trailing = analyzed.clone();
    trailing.final_position_increment = (max_shingle_size - 1) as u32;
    let shingles = core_analysis_lucene::fixed_shingle::fixed_shingle_filter(&trailing, max_shingle_size, " ", "");
    core_analysis_lucene::ngram::edge_ngram_filter(shingles, SAYT_MIN_GRAM, SAYT_MAX_GRAM, true)
}

/// The prefix sub-field's index analyzer (the entry Builder.build puts in
/// the index analyzers for it): the root's index analyzer through
/// withShingleAndPrefix.
pub fn sayt_prefix_analyzer(root: &core_analysis_lucene::Analyzer, max_shingle_size: usize) -> core_analysis_lucene::Analyzer {
    core_analysis_lucene::Analyzer::Components(
        Arc::new(root.clone()),
        core_analysis_lucene::ComponentsWrapperRef(Arc::new(SaytPrefixWrapper {
            name: format!("search_as_you_type_prefix_{max_shingle_size}"),
            max_shingle_size,
        })),
    )
}

/// SearchAsYouTypeAnalyzer with shingles and prefixes (named by its
/// shingle size, which decides its equality)
#[derive(Debug)]
struct SaytPrefixWrapper {
    name: String,
    max_shingle_size: usize,
}

impl core_analysis_lucene::ComponentsWrapper for SaytPrefixWrapper {
    fn name(&self) -> &str {
        &self.name
    }

    fn analyze(
        &self,
        wrapped: &core_analysis_lucene::Analyzer,
        filtered: &core_analysis_lucene::char_filter::Filtered,
    ) -> core_analysis_lucene::Analyzed {
        sayt_prefix_tokens(&wrapped.analyze_filtered(filtered), self.max_shingle_size)
    }
}
const GEO_POINT_PARAMS: &[&str] = &[
    "doc_values", "index", "store", "ignore_malformed", "ignore_z_value", "null_value", "script", "on_script_error", "meta",
    "time_series_dimension", "time_series_metric",
];
/// ScaledFloatFieldMapper.Builder.getParameters
const SCALED_FLOAT_PARAMS: &[&str] = &[
    "index", "doc_values", "multi_value", "nullability", "on_failure", "store", "ignore_malformed", "meta",
    "scaling_factor", "coerce", "null_value", "time_series_metric",
];
/// TokenCountFieldMapper.Builder.getParameters
const TOKEN_COUNT_PARAMS: &[&str] = &[
    "index", "doc_values", "multi_value", "nullability", "on_failure", "store", "analyzer", "null_value",
    "enable_position_increments", "meta",
];
/// Parameter.acceptsNull
const NULLABLE_PARAMS: &[&str] =
    &["null_value", "normalizer", "index_prefixes", "script", "similarity", "time_series_metric", "passthrough"];

/// FieldMapper.Builder.parse's own keys, whatever the field type: `type`,
/// the multi-fields, copy_to, boost and synthetic_source_keep. True when
/// `k` is one of them (handled).
#[allow(clippy::too_many_arguments)]
fn builder_param(
    k: &str,
    v: &Value,
    full: &str,
    name: &str,
    in_multi_field: bool,
    multi_fields: &mut Vec<FieldMapping>,
    source_keep: &mut Option<SourceKeepMode>,
    copy_to: &mut Vec<String>,
    pending: &mut Pending,
) -> Result<bool, MappingError> {
    match k {
        "type" => {}
        "fields" => parse_multi_fields(multi_fields, full, name, v, in_multi_field, pending)?,
        "copy_to" => {
            if let Some(c) = pending.columnar {
                return Err(iae(format!("[copy_to] is not allowed on field [{name}] in [{}] index mode", c.mode_name)));
            }
            // TypeParsers.parseCopyFields, then CopyTo.withAddedFields
            // (List.copyOf: a null throws an NPE without a message)
            let has_null = match v {
                Value::Null => true,
                Value::Array(a) => a.iter().any(Value::is_null),
                _ => false,
            };
            if has_null {
                return Err(failed("null_pointer_exception", "null"));
            }
            // nodeStringValue: any value's toString
            match v {
                Value::Array(a) => copy_to.extend(a.iter().map(java_text)),
                v => copy_to.push(java_text(v)),
            }
        }
        "boost" => return Err(mpe(format!("Unknown parameter [boost] on mapper [{name}]"))),
        "synthetic_source_keep" => {
            if let Some(c) = pending.columnar {
                return Err(mpe(format!(
                    "parameter [synthetic_source_keep] is not allowed on field [{name}] in index using [{}] index mode",
                    c.mode_name
                )));
            }
            *source_keep = Some(source_keep_mode(v)?)
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// FieldMapper.Builder.parse for a field named `name` (its leaf name, as
/// messages print it) at `full`: the parameters in the map's order, each
/// failing when parsed; then validate(); build-time checks are pending.
fn parse_leaf(
    full: &str,
    name: &str,
    ty: &str,
    obj: &serde_json::Map<String, Value>,
    in_multi_field: bool,
    pending: &mut Pending,
) -> Result<FieldMapping, MappingError> {
    let mut f = FieldMapping {
        full_path: full.to_string(),
        kind: match ty {
            "text" | annotated_text::ANNOTATED_TEXT => LeafKind::Text {
                position_increment_gap: POSITION_INCREMENT_GAP,
                norms: true,
                index_options: IndexOptionsParam::Positions,
                term_vector: "no",
                annotated: ty == annotated_text::ANNOTATED_TEXT,
            },
            "keyword" => {
                LeafKind::Keyword {
                    ignore_above: None,
                    null_value: None,
                    norms: false,
                    index_options: IndexOptionsParam::Docs,
                    normalizer: None,
                    skip_original_value: false,
                    skip_original_value_default: false,
                }
            }
            "long" | "integer" | "short" | "byte" => LeafKind::Number {
                ty: match ty {
                    "long" => NumberType::Long,
                    "integer" => NumberType::Integer,
                    "short" => NumberType::Short,
                    _ => NumberType::Byte,
                },
                index_terms: false,
                coerce: true,
                ignore_malformed: false,
                null_value: None,
            },
            "double" | "float" | "half_float" => LeafKind::FloatingPoint {
                ty: match ty {
                    "float" => FloatType::Float,
                    "half_float" => FloatType::HalfFloat,
                    _ => FloatType::Double,
                },
                coerce: true,
                ignore_malformed: false,
                null_value: None,
            },
            "scaled_float" => LeafKind::ScaledFloat(scaled_float::ScaledFloat {
                scaling_factor: f64::NAN,
                null_value: None,
                coerce: true,
                ignore_malformed: false,
            }),
            "token_count" => LeafKind::TokenCount(token_count::TokenCount::default()),
            "date" | "date_nanos" => {
                let resolution = match ty {
                    "date" => crate::date::Resolution::Milliseconds,
                    _ => crate::date::Resolution::Nanoseconds,
                };
                LeafKind::Date {
                    resolution,
                    ignore_malformed: false,
                    null_value: None,
                    format: resolution.default_format().to_string(),
                    locale: Locale::English,
                    formatter: resolution.default_formatter(),
                }
            }
            "boolean" => LeafKind::Boolean { null_value: None, ignore_malformed: false },
            "ip" => LeafKind::Ip { ignore_malformed: false, null_value: None },
            "binary" => LeafKind::Binary,
            murmur3::MURMUR3 => LeafKind::Murmur3,
            "match_only_text" => LeafKind::MatchOnlyText,
            SEARCH_AS_YOU_TYPE => LeafKind::SearchAsYouType {
                max_shingle_size: DEFAULT_MAX_SHINGLE_SIZE,
                norms: true,
                index_options: IndexOptionsParam::Positions,
                term_vector: "no",
            },
            "geo_point" => LeafKind::GeoPoint { ignore_malformed: false, ignore_z_value: true, null_value: None },
            "flattened" => LeafKind::Flattened(Box::default()),
            "integer_range" | "long_range" | "float_range" | "double_range" | "date_range" | "ip_range" => LeafKind::Range {
                ty: crate::range::RangeType::from_name(ty).expect("a range type"),
                coerce: true,
                format: crate::date::DEFAULT_FORMAT.to_string(),
                locale: Locale::English,
                formatter: crate::date::default_formatter(),
            },
            _ => return unknown_type(ty, name),
        },
        // Murmur3FieldType: IndexType.docValuesOnly()
        index: !matches!(ty, "binary" | murmur3::MURMUR3),
        doc_values: !matches!(ty, "text" | "binary" | "match_only_text" | SEARCH_AS_YOU_TYPE | annotated_text::ANNOTATED_TEXT),
        store: false,
        time_series_dimension: false,
        time_series_metric: None,
        multi_fields: Vec::new(),
        echo: Echo::default(),
        source_keep: None,
        copy_to: Vec::new(),
        script: None,
        seq: pending.next_seq(),
    };
    let params: &[&str] = match ty {
        "text" => TEXT_PARAMS,
        annotated_text::ANNOTATED_TEXT => annotated_text::PARAMS,
        "keyword" => KEYWORD_PARAMS,
        "date" | "date_nanos" => DATE_PARAMS,
        "boolean" => BOOLEAN_PARAMS,
        "ip" => IP_PARAMS,
        "binary" => BINARY_PARAMS,
        murmur3::MURMUR3 => murmur3::PARAMS,
        "geo_point" => GEO_POINT_PARAMS,
        "match_only_text" => MATCH_ONLY_TEXT_PARAMS,
        SEARCH_AS_YOU_TYPE => SEARCH_AS_YOU_TYPE_PARAMS,
        "flattened" => FLATTENED_PARAMS,
        "scaled_float" => SCALED_FLOAT_PARAMS,
        "token_count" => TOKEN_COUNT_PARAMS,
        "integer_range" | "long_range" | "float_range" | "double_range" | "date_range" | "ip_range" => RANGE_PARAMS,
        _ => NUMBER_PARAMS,
    };
    let unsupported = |k: &str| format!("parameter [{k}] on field [{full}] of type [{ty}] is not supported yet");
    // Parameter.isConfigured (given, and not the default) where validate()
    // asks for it
    let mut configured: Vec<&'static str> = Vec::new();
    let mut script: Option<IndexScript> = None;
    let mut on_script_continue = false;
    let mut ignore_above: Option<i32> = None;
    let mut skip_original_value: Option<bool> = None;
    let mut gap: Option<i32> = None;
    let mut index_terms = false;
    let mut format_supported = true;
    // flattened: passthrough's priority, when given
    let mut passthrough: Option<i32> = None;
    // scaled_float: scaling_factor, when given
    let mut scaling_factor: Option<f64> = None;
    // search_as_you_type: max_shingle_size, when given
    let mut max_shingle_size: Option<i32> = None;
    for (k, v) in obj {
        if builder_param(k, v, full, name, in_multi_field, &mut f.multi_fields, &mut f.source_keep, &mut f.copy_to, pending)? {
            continue;
        }
        let k = k.as_str();
        let Some(&param) = params.iter().find(|p| **p == k) else {
            return Err(mpe(format!("unknown parameter [{k}] on mapper [{name}] of type [{ty}]")));
        };
        if v.is_null() && !NULLABLE_PARAMS.contains(&param) {
            return Err(mpe(format!("[{k}] on mapper [{name}] of type [{ty}] must not have a [null] value")));
        }
        match (param, &mut f.kind) {
            ("index", _) => {
                f.index = bool_param(v, k)?;
                f.echo.index_given = Some(f.index);
            }
            ("store", _) => {
                f.store = bool_param(v, k)?;
                if let (true, Some(c)) = (f.store, pending.columnar) {
                    return Err(iae(format!("[store] cannot be enabled on field [{name}] in [{}] index mode", c.mode_name)));
                }
            }
            // RangeFieldMapper: Parameter.docValuesParam, a plain boolean
            // (nodeBooleanValue)
            ("doc_values", LeafKind::Range { .. }) => f.doc_values = bool_param(v, k)?,
            ("doc_values", kind) => {
                // DocValuesParameter.parse: the object form is columnar only
                if let Value::Object(sub) = v {
                    if pending.columnar.is_none() {
                        return Err(mpe(format!(
                            "unsupported doc_values configuration for field [{name}] in non-columnar index; supported values: [true, false]"
                        )));
                    }
                    if f.echo.dv_attrs.top_level {
                        return Err(mpe(
                            "parameters [multi_value], [nullability] and [on_failure] cannot be set both at top level and inside [doc_values]",
                        ));
                    }
                    let mut any_nested_attribute = false;
                    for attr in ["multi_value", "nullability", "on_failure"] {
                        if let Some(x) = sub.get(attr) {
                            dv_attr(attr, x, &mut f.echo.dv_attrs, pending)?;
                            any_nested_attribute = true;
                        }
                    }
                    // a sub-parameter given here is a deprecation warning
                    // (an index of this version supports the top-level
                    // form); they are serialized at the top level
                    if any_nested_attribute {
                        crate::header_warning::add_warning(&format!(
                            "Specifying [multi_value], [nullability] or [on_failure] inside [doc_values] for field [{name}] is \
                             deprecated, set them at the top level of the field mapping instead"
                        ));
                    }
                    f.echo.dv_attrs.nested_form = true;
                    f.doc_values = true;
                    f.echo.doc_values_given = true;
                    continue;
                }
                let on = node_bool(v, "doc_values")?;
                match kind {
                    // TextFieldMapper: DISABLED_HIGH_CARDINALITY outside the
                    // strictly columnar modes, so `true` keeps the values in
                    // binary doc values (SeparateCount, SORTED_UNIQUE)
                    LeafKind::Text { .. } => {
                        f.doc_values = on;
                        f.echo.doc_values_given = true;
                    }
                    // SearchAsYouTypeFieldMapper: validated below
                    LeafKind::SearchAsYouType { .. } => f.doc_values = on,
                    // MatchOnlyTextFieldMapper: the same defaults;
                    // BinaryFieldMapper: its default follows the source
                    // mode (apply_index_defaults)
                    LeafKind::MatchOnlyText | LeafKind::Binary => {
                        f.doc_values = on;
                        f.echo.doc_values_given = true;
                    }
                    _ => f.doc_values = on,
                }
            }
            ("multi_value" | "nullability" | "on_failure", _) => dv_attr(k, v, &mut f.echo.dv_attrs, pending)?,
            // GeoPointFieldMapper: explicit booleans; null_value is parsed as
            // a geo point when it is read (parseNullValue). The field's
            // parameters reach the builder in a java.util.HashMap's
            // order, where null_value comes before ignore_z_value and
            // ignore_malformed: it is parsed with their defaults
            ("ignore_malformed", LeafKind::GeoPoint { ignore_malformed, .. }) => {
                *ignore_malformed = bool_param(v, k)?;
                f.echo.explicit_ignore_malformed = true;
                configured.push("ignore_malformed");
            }
            ("ignore_z_value", LeafKind::GeoPoint { ignore_z_value, .. }) => {
                *ignore_z_value = bool_param(v, k)?;
                f.echo.explicit_ignore_z_value = true;
                configured.push("ignore_z_value");
            }
            ("null_value", LeafKind::GeoPoint { null_value, .. }) => {
                *null_value = None;
                if !v.is_null() {
                    configured.push("null_value");
                    *null_value = Some(geo_null_value(v)?);
                }
            }
            ("time_series_dimension", LeafKind::GeoPoint { .. }) => {
                if bool_param(v, k)? {
                    configured.push("time_series_dimension");
                }
            }
            ("time_series_metric", LeafKind::GeoPoint { .. }) => {
                if !v.is_null() {
                    restricted(v, k, &["position"])?;
                    f.time_series_metric = Some("position");
                    configured.push("time_series_metric");
                }
            }
            ("depth_limit", LeafKind::Flattened(fl)) => fl.depth_limit = int_param(v)?,
            ("null_value", LeafKind::Flattened(fl)) => fl.null_value = (!v.is_null()).then(|| java_text(v)),
            ("index_options", LeafKind::Flattened(fl)) => {
                fl.index_options = if restricted(v, k, &["docs", "freqs"])? == "docs" {
                    IndexOptionsParam::Docs
                } else {
                    IndexOptionsParam::Freqs
                };
            }
            // dimensions of a time_series index (routing on keys), the
            // mapped sub-fields (properties) and passthrough
            ("time_series_dimensions", LeafKind::Flattened(fl)) => {
                fl.time_series_dimensions = metadata_string_array(v)?;
                if !fl.time_series_dimensions.is_empty() {
                    configured.push("time_series_dimensions");
                }
            }
            ("properties", LeafKind::Flattened(fl)) => fl.properties = parse_flattened_properties(full, name, v, pending)?,
            // FlattenedFieldMapper.Builder.passthrough: an object with a
            // priority, which its validator wants non-negative
            ("passthrough", LeafKind::Flattened(fl)) => match v {
                Value::Null => fl.passthrough = None,
                Value::Object(o) => {
                    let Some(priority) = o.get("priority") else {
                        return Err(mpe("[passthrough] requires a [priority] field"));
                    };
                    let priority = int_param(priority)?;
                    passthrough = Some(priority);
                    fl.passthrough = Some((o.clone(), priority));
                }
                other => {
                    return Err(mpe(format!(
                        "[passthrough] must be an object with a [priority] field, got [{}]",
                        java_class_and_text(other).1
                    )))
                }
            },
            ("preserve_leaf_arrays", LeafKind::Flattened(fl)) => {
                fl.preserve_leaf_arrays_exact = Some(restricted(v, k, &["lossy", "exact"])? == "exact");
            }
            ("meta", _) => f.echo.meta = parse_meta(name, v)?,
            ("eager_global_ordinals", _) => f.echo.eager_global_ordinals = bool_param(v, k)?,
            ("norms", LeafKind::Text { norms, .. } | LeafKind::SearchAsYouType { norms, .. }) => {
                *norms = bool_param(v, k)?;
                f.echo.norms_given = Some(*norms);
            }
            ("max_shingle_size", LeafKind::SearchAsYouType { .. }) => max_shingle_size = Some(int_param(v)?),
            ("norms", LeafKind::Keyword { norms, .. }) => *norms = bool_param(v, k)?,
            ("index_options", LeafKind::Text { index_options: io, .. } | LeafKind::SearchAsYouType { index_options: io, .. }) => {
                *io = match restricted(v, k, &["positions", "docs", "freqs", "offsets"])?.as_str() {
                    "docs" => IndexOptionsParam::Docs,
                    "freqs" => IndexOptionsParam::Freqs,
                    "positions" => IndexOptionsParam::Positions,
                    _ => IndexOptionsParam::Offsets,
                };
                f.echo.index_options_given = true;
            }
            ("index_options", LeafKind::Keyword { index_options: io, .. }) => {
                *io = if restricted(v, k, &["docs", "freqs"])? == "docs" {
                    IndexOptionsParam::Docs
                } else {
                    IndexOptionsParam::Freqs
                };
            }
            // TypeParsers.resolveSimilarity: a similarity of the index
            // (MappingParserContext.getSimilarity)
            ("similarity", _) => {
                if !v.is_null() {
                    let given = java_text(v);
                    if pending.analysis.similarities().get(&given).is_none() {
                        return Err(mpe(format!("Unknown Similarity type [{given}] for field [{name}]")));
                    }
                    f.echo.similarity = Some(given);
                }
            }
            ("ignore_above", _) => ignore_above = Some(int_param(v)?),
            ("null_value", LeafKind::Keyword { null_value, .. }) => *null_value = (!v.is_null()).then(|| java_text(v)),
            ("normalizer", LeafKind::Keyword { normalizer, .. }) => {
                // Parameter.stringParam(...).acceptsNull(): a null is no
                // normalizer
                *normalizer = (!v.is_null()).then(|| java_text(v));
                if normalizer.is_some() {
                    configured.push("normalizer");
                }
            }
            ("normalizer_skip_store_original_value", LeafKind::Keyword { .. }) => {
                skip_original_value = Some(bool_param(v, k)?);
            }
            ("time_series_dimension", _) => {
                f.time_series_dimension = bool_param(v, k)?;
                if f.time_series_dimension {
                    configured.push("time_series_dimension");
                }
            }
            ("index_phrases", _) => f.echo.index_phrases = bool_param(v, k)?,
            ("split_queries_on_whitespace", _) => f.echo.split_queries_on_whitespace = bool_param(v, k)?,
            // FieldMapper.Parameter.scriptParam: Script.parse; compiled when built
            ("script", _) => {
                script = None;
                if !v.is_null() {
                    script = Some(IndexScript::parse(v, name)?);
                    configured.push("script");
                }
            }
            ("on_script_error", _) => {
                on_script_continue = restricted(v, k, &["fail", "continue"])? == "continue";
                if on_script_continue {
                    configured.push("on_script_error");
                }
            }
            ("time_series_metric", _) => {
                f.time_series_metric = match v.is_null() {
                    true => None,
                    false if restricted(v, k, &["gauge", "counter"])? == "gauge" => Some("gauge"),
                    false => Some("counter"),
                };
                if f.time_series_metric.is_some() {
                    configured.push("time_series_metric");
                }
            }
            ("index_terms", _) => index_terms = bool_param(v, k)?,
            ("term_vector", LeafKind::Text { term_vector, .. } | LeafKind::SearchAsYouType { term_vector, .. }) => {
                let value = restricted(v, k, &TERM_VECTOR_VALUES)?;
                *term_vector = TERM_VECTOR_VALUES.iter().find(|a| **a == value).expect("restricted to these");
            }
            // Parameter.analyzerParam: IndexAnalyzers.get(o.toString())
            ("analyzer" | "search_analyzer" | "search_quote_analyzer", _) => {
                let analyzer = java_text(v);
                match pending.analysis.get(&analyzer) {
                    Resolved::Missing => {
                        return Err(iae(format!("analyzer [{analyzer}] has not been configured in mappings")))
                    }
                    Resolved::NotSupported(e) => pending.unsupported(e.reason()),
                    Resolved::Found(a) => {
                        // the analyzer parameters' validators:
                        // NamedAnalyzer.checkAllowedInMode
                        let mode = if k == "analyzer" { AnalysisMode::IndexTime } else { AnalysisMode::SearchTime };
                        if let Err(e) = a.check_allowed_in_mode(mode) {
                            return Err(failed("mapper_exception", e.reason()));
                        }
                        let slot = match k {
                            "analyzer" => &mut f.echo.analyzer,
                            "search_analyzer" => &mut f.echo.search_analyzer,
                            _ => &mut f.echo.search_quote_analyzer,
                        };
                        *slot = Some(analyzer);
                    }
                }
            }
            ("position_increment_gap", _) => gap = Some(int_param(v)?),
            ("fielddata", _) => f.echo.fielddata = bool_param(v, k)?,
            ("fielddata_frequency_filter", _) => match v {
                Value::Object(o) => f.echo.fielddata_frequency_filter = Some(frequency_filter(o, name)?),
                // the (Map) cast of parseFrequencyFilter
                other => return Err(dense_vector::class_cast(other, "java.util.Map")),
            },
            ("index_prefixes", _) => {
                f.echo.index_prefixes = match v {
                    Value::Null => None,
                    Value::Object(o) => Some(prefix_config(o, name)?),
                    // the (Map) cast of parsePrefixConfig
                    other => return Err(dense_vector::class_cast(other, "java.util.Map")),
                }
            }
            // explicit parameters: given = configured
            (
                "coerce",
                LeafKind::Number { coerce, .. }
                | LeafKind::FloatingPoint { coerce, .. }
                | LeafKind::ScaledFloat(scaled_float::ScaledFloat { coerce, .. })
                | LeafKind::Range { coerce, .. },
            ) => {
                *coerce = bool_param(v, k)?;
                f.echo.explicit_coerce = true;
                configured.push("coerce");
            }
            (
                "ignore_malformed",
                LeafKind::Number { ignore_malformed, .. }
                | LeafKind::FloatingPoint { ignore_malformed, .. }
                | LeafKind::ScaledFloat(scaled_float::ScaledFloat { ignore_malformed, .. }),
            ) => {
                *ignore_malformed = bool_param(v, k)?;
                f.echo.explicit_ignore_malformed = true;
                configured.push("ignore_malformed");
            }
            ("ignore_malformed", LeafKind::Date { ignore_malformed, .. }) => {
                *ignore_malformed = bool_param(v, k)?;
                f.echo.explicit_ignore_malformed = true;
                if *ignore_malformed {
                    configured.push("ignore_malformed");
                }
            }
            ("ignore_malformed", LeafKind::Boolean { ignore_malformed, .. }) => {
                *ignore_malformed = bool_param(v, k)?;
                f.echo.explicit_ignore_malformed = true;
                configured.push("ignore_malformed");
            }
            ("null_value", LeafKind::Number { ty, null_value, .. }) => {
                if !v.is_null() {
                    *null_value = Some(number_null_value(v, *ty)?);
                    configured.push("null_value");
                }
            }
            // XContentMapValues.nodeDoubleValue, a null none
            ("null_value", LeafKind::ScaledFloat(s)) => {
                s.null_value = if v.is_null() { None } else { Some(dense_vector::node_double(v)?) };
                if s.null_value.is_some() {
                    configured.push("null_value");
                }
            }
            ("scaling_factor", LeafKind::ScaledFloat(_)) => scaling_factor = Some(dense_vector::node_double(v)?),
            // XContentMapValues.nodeIntegerValue, a null none
            ("null_value", LeafKind::TokenCount(t)) => {
                t.null_value = if v.is_null() { None } else { Some(int_param(v)?) };
                if t.null_value.is_some() {
                    configured.push("null_value");
                }
            }
            ("enable_position_increments", LeafKind::TokenCount(t)) => {
                t.enable_position_increments = bool_param(v, k)?;
            }
            ("null_value", LeafKind::FloatingPoint { ty, null_value, .. }) => {
                if !v.is_null() {
                    *null_value = Some(floating_null_value(v, *ty)?);
                    configured.push("null_value");
                }
            }
            ("ignore_malformed", LeafKind::Ip { ignore_malformed, .. }) => {
                *ignore_malformed = bool_param(v, k)?;
                f.echo.explicit_ignore_malformed = true;
                if *ignore_malformed {
                    configured.push("ignore_malformed");
                }
            }
            ("null_value", LeafKind::Ip { .. }) => {
                // Parameter.stringParam: parsed when built
                if !v.is_null() {
                    f.echo.null_value_text = Some(java_text(v));
                    configured.push("null_value");
                }
            }
            // Parameter.stringParam: the formatter is built with the locale
            ("format", LeafKind::Date { format, .. } | LeafKind::Range { format, .. }) => *format = java_text(v),
            // LocaleUtils.parse: "" and "root" are Locale.ROOT, "en" the
            // default ENGLISH; the others need texts this port lacks
            ("locale", LeafKind::Date { locale, .. } | LeafKind::Range { locale, .. }) => match crate::date::parse_locale(&java_text(v)) {
                Some(l) => *locale = l,
                None => {
                    format_supported = false;
                    pending.unsupported(unsupported(&format!("{k}={v}")));
                }
            },
            ("null_value", LeafKind::Date { .. }) => {
                // parsed with the final formatter when built
                if !v.is_null() {
                    f.echo.null_value_text = Some(java_text(v));
                    configured.push("null_value");
                }
            }
            ("null_value", LeafKind::Boolean { null_value, .. }) => {
                if !v.is_null() {
                    *null_value = Some(bool_param(v, k)?);
                    configured.push("null_value");
                }
            }
            _ => pending.unsupported(unsupported(k)),
        }
    }
    // validate(): each parameter's validator, then its requires/precludes
    let script_precludes: &[&str] = match ty {
        "keyword" => &["null_value"],
        "date" | "date_nanos" => &["null_value", "ignore_malformed"],
        "boolean" => &["ignore_malformed", "null_value"],
        "ip" => &["null_value", "ignore_malformed"],
        "geo_point" => &["null_value", "ignore_malformed", "ignore_z_value"],
        "text" | "binary" => &[],
        _ => &["ignore_malformed", "coerce", "null_value"],
    };
    for &p in params {
        match p {
            // SearchAsYouTypeFieldMapper.Builder: doc_values cannot be set
            // (always serialized as false), and the shingle size bounds
            "doc_values" if f.doc_values && matches!(f.kind, LeafKind::SearchAsYouType { .. }) => {
                return Err(mpe("Cannot set [doc_values] on field of type [search_as_you_type]"));
            }
            "max_shingle_size" => {
                if let (Some(n), LeafKind::SearchAsYouType { max_shingle_size: slot, .. }) = (max_shingle_size, &mut f.kind) {
                    if !(2..=4).contains(&n) {
                        return Err(mpe(format!("[max_shingle_size] must be at least [2] and at most [4], got [{n}]")));
                    }
                    *slot = n as u32;
                }
            }
            // DocValuesParameter's validator (the text family's doc values
            // are on by default in a strictly columnar index)
            "doc_values"
                if !f.doc_values
                    && !(matches!(f.kind, LeafKind::Text { .. } | LeafKind::MatchOnlyText | LeafKind::Binary)
                        && !f.echo.doc_values_given
                        && pending.columnar.is_some()) =>
            {
                if let Some(c) = pending.columnar {
                    let a = f.echo.dv_attrs;
                    if a.multi_value.is_some_and(|v| v != c.multi_value)
                        || a.nullability.is_some_and(|v| v != c.nullability)
                        || a.on_failure.is_some_and(|v| v != c.on_failure)
                    {
                        return Err(iae("parameters [multi_value], [nullability], and [on_failure] cannot be set when [doc_values] is disabled"));
                    }
                }
            }
            // the scaling_factor validator
            "scaling_factor" => match scaling_factor {
                None => return Err(iae("Field [scaling_factor] is required")),
                Some(v) if !v.is_finite() || v <= 0.0 => {
                    return Err(iae(format!(
                        "[scaling_factor] must be a positive number, got [{}]",
                        crate::java_fmt::java_double(v)
                    )))
                }
                Some(v) => {
                    if let LeafKind::ScaledFloat(s) = &mut f.kind {
                        s.scaling_factor = v;
                    }
                }
            },
            "ignore_above" => {
                if let Some(n) = ignore_above {
                    if n < 0 {
                        return Err(iae(format!("[ignore_above] must be positive, got [{n}]")));
                    }
                }
            }
            // FlattenedFieldMapper.Builder: dimensions need terms and doc
            // values (the index default where `index` is not given), and
            // preclude ignore_above (configured: given, and not the
            // Integer.MAX_VALUE default)
            "time_series_dimensions" if configured.contains(&"time_series_dimensions") => {
                let disabled = pending.columnar.is_some_and(|c| c.index_disabled_by_default);
                if !f.echo.index_given.unwrap_or(!disabled) || !f.doc_values {
                    return Err(iae("Field [time_series_dimensions] requires that [index] and [doc_values] are true"));
                }
                if ignore_above.is_some_and(|n| n != i32::MAX) {
                    return Err(iae("Field [ignore_above] cannot be set in conjunction with field [time_series_dimensions]"));
                }
            }
            "depth_limit" => {
                if let LeafKind::Flattened(fl) = &f.kind {
                    if fl.depth_limit < 0 {
                        return Err(iae(format!("[depth_limit] must be positive, got [{}]", fl.depth_limit)));
                    }
                }
            }
            "position_increment_gap" => {
                if let Some(g) = gap {
                    if g < 0 {
                        return Err(mpe(format!("[position_increment_gap] must be positive, got [{g}]")));
                    }
                }
            }
            "index_terms" if index_terms => {
                if !matches!(ty, "integer" | "long") {
                    return Err(iae("[index_terms] is only supported on [integer] and [long] fields"));
                }
                if !f.index {
                    return Err(iae("[index_terms] requires that [index] is true"));
                }
                if let LeafKind::Number { index_terms, .. } = &mut f.kind {
                    *index_terms = true;
                }
            }
            "script" if configured.contains(&"script") => {
                // FieldMapper.Builder.addScriptValidation
                if ty == "geo_point" && !f.index && !f.doc_values {
                    return Err(mpe("Cannot define script on field with index:false and doc_values:false"));
                }
                if ty == "geo_point" && !f.multi_fields.is_empty() {
                    return Err(mpe("Cannot define multifields on a field with a script"));
                }
                if !f.copy_to.is_empty() {
                    return Err(mpe("Cannot define copy_to parameter on a field with a script"));
                }
                if let Some(q) = script_precludes.iter().find(|q| configured.contains(q)) {
                    return Err(iae(format!("Field [{q}] cannot be set in conjunction with field [script]")));
                }
                // NumberType.compile: only long and double fields take one
                if !matches!(ty, "long" | "double" | "keyword" | "date" | "date_nanos" | "boolean" | "ip" | "geo_point") {
                    pending.build(iae(format!("Unknown parameter [script] for mapper [{name}]")));
                }
                f.script = script.take().map(|s| IndexScript { on_error_continue: on_script_continue, ..s });
                // Builder.build: the script compiled in its type's context
                // (the type's compile: LongFieldScript, DoubleFieldScript, ...)
                let context = match ty {
                    "long" => Some(runtime::RuntimeType::Long),
                    "double" => Some(runtime::RuntimeType::Double),
                    "keyword" => Some(runtime::RuntimeType::Keyword),
                    "date" | "date_nanos" => Some(runtime::RuntimeType::Date),
                    "boolean" => Some(runtime::RuntimeType::Boolean),
                    "ip" => Some(runtime::RuntimeType::Ip),
                    "geo_point" => Some(runtime::RuntimeType::GeoPoint),
                    _ => None,
                };
                if let (Some(context), Some(s)) = (context, &f.script) {
                    let compiled = runtime::RuntimeScript {
                        source: s.source.clone(),
                        lang: s.lang.clone(),
                        options: s.options.clone(),
                        params: s.params.clone(),
                    };
                    if let Err(e) = runtime::compile_field_script(context, &compiled, pending) {
                        pending.build(e);
                    }
                }
            }
            "on_script_error" if configured.contains(&"on_script_error") && !configured.contains(&"script") => {
                return Err(iae("Field [on_script_error] requires field [script] to be configured"));
            }
            "time_series_dimension" if ty == "geo_point" && configured.contains(&"time_series_dimension") => {
                return Err(iae("Parameter [time_series_dimension] cannot be set to geo_point"));
            }
            "time_series_metric" if ty == "geo_point" && configured.contains(&"time_series_metric") && !f.doc_values => {
                return Err(iae("Field [time_series_metric] requires that [doc_values] is true"));
            }
            "time_series_dimension" if ty != "geo_point" && f.time_series_dimension => {
                if !f.doc_values {
                    return Err(iae("Field [time_series_dimension] requires that [doc_values] is true"));
                }
                // KeywordFieldMapper: the dimension precludes a normalizer
                if configured.contains(&"normalizer") {
                    return Err(iae("Field [normalizer] cannot be set in conjunction with field [time_series_dimension]"));
                }
            }
            "time_series_metric" if ty != "geo_point" && f.time_series_metric.is_some() => {
                if !f.doc_values {
                    return Err(iae("Field [time_series_metric] requires that [doc_values] is true"));
                }
                // NumberFieldMapper: the metric precludes a dimension
                if f.time_series_dimension {
                    return Err(iae("Field [time_series_dimension] cannot be set in conjunction with field [time_series_metric]"));
                }
            }
            _ => {}
        }
    }
    // TextFieldMapper.doXContentBody writes doc_values alone, not its
    // multi_value, nullability and on_failure: validated here, they are
    // gone once the mapping is parsed again from its source, so a text
    // field keeps the index's defaults
    if let LeafKind::Text { .. } = f.kind {
        let a = &mut f.echo.dv_attrs;
        (a.multi_value, a.nullability, a.on_failure) = (None, None, None);
    }
    // TokenCountFieldMapper.Builder.build
    if matches!(f.kind, LeafKind::TokenCount(_)) && f.echo.analyzer.is_none() {
        pending.build(mpe(format!("Analyzer must be set for field [{name}] but wasn't.")));
    }
    if let (Some(n), LeafKind::Keyword { ignore_above: slot, .. }) = (ignore_above, &mut f.kind) {
        *slot = Some(n as usize);
    }
    if let LeafKind::Flattened(fl) = &mut f.kind {
        if let Some(n) = ignore_above {
            fl.ignore_above = Some(n as usize);
        }
        // FlattenedFieldMapper.Builder.build
        if !f.multi_fields.is_empty() {
            pending.build(iae(format!("flattened field [{name}] does not support [fields]")));
        }
        if !f.copy_to.is_empty() {
            pending.build(iae(format!("flattened field [{name}] does not support [copy_to]")));
        }
        if in_multi_field {
            pending.unsupported(format!("a multi-field [{full}] of type [flattened] is not supported yet"));
        }
        if let Some(priority) = passthrough {
            if priority < 0 {
                pending.build(iae(format!("[passthrough.priority] must be non-negative, got [{priority}]")));
            }
            if fl.properties.is_empty() {
                pending.build(mpe(format!("Flattened field [{name}] has [passthrough] set but no [properties] defined")));
            }
        }
    }
    if let LeafKind::Keyword { normalizer, skip_original_value: skip, skip_original_value_default: default, .. } = &mut f.kind {
        // the boolParam's default, from the normalizer as given
        *default = normalizer.as_deref().is_some_and(|n| pending.analysis.skips_original_value_by_default(n));
        *skip = skip_original_value.unwrap_or(*default);
        // KeywordFieldMapper.Builder.buildFieldType (a build-time failure)
        if let Some(n) = normalizer.as_deref() {
            match pending.analysis.get_normalizer(n) {
                Resolved::Found(_) => {}
                Resolved::NotSupported(e) => pending.unsupported(e.reason()),
                Resolved::Missing => pending.build(mpe(format!("normalizer [{n}] not found for field [{name}]"))),
            }
        }
    }
    if let (Some(g), LeafKind::Text { position_increment_gap, .. }) = (gap, &mut f.kind) {
        *position_increment_gap = g as u32;
        // Parameter.isConfigured: the default (100) is not
        f.echo.position_increment_gap = (g as u32 != POSITION_INCREMENT_GAP).then_some(g as u32);
    }
    // TextParams.Analyzers.wrapAnalyzer: a gap the field does not
    // configure is its index analyzer's
    if let (None, LeafKind::Text { position_increment_gap, .. }) = (f.echo.position_increment_gap, &mut f.kind) {
        if let Resolved::Found(a) = pending.analysis.get(f.echo.index_analyzer_name()) {
            *position_increment_gap = a.position_increment_gap.max(0) as u32;
        }
    }
    if let LeafKind::Text { index_options, .. } = f.kind {
        // TextFieldMapper.Builder.build: buildFieldType first (an
        // unindexed field has no index options)
        let positions = matches!(index_options, IndexOptionsParam::Positions | IndexOptionsParam::Offsets);
        if f.echo.position_increment_gap.is_some() && (!f.index || !positions) {
            pending.build(iae(format!("Cannot set position_increment_gap on field [{name}] without positions enabled")));
        }
    }
    // TextFieldMapper.Builder.build: buildPhraseInfo, buildPrefixInfo and
    // the multi-field names the sub-fields reserve
    if let LeafKind::Text { index_options, .. } = &f.kind {
        if f.echo.index_phrases {
            if !f.index {
                pending.build(iae(format!("Cannot set index_phrases on unindexed field [{name}]")));
            } else if matches!(index_options, IndexOptionsParam::Docs | IndexOptionsParam::Freqs) {
                pending.build(iae(format!("Cannot set index_phrases on field [{name}] if positions are not enabled")));
            }
        }
        if f.echo.index_prefixes.is_some() && !f.index {
            pending.build(iae(format!("Cannot set index_prefixes on unindexed field [{name}]")));
        }
        for sub in &f.multi_fields {
            if sub.full_path.ends_with(FAST_PHRASE_SUFFIX) || sub.full_path.ends_with(FAST_PREFIX_SUFFIX) {
                pending.build(mpe(format!("Cannot use reserved field name [{}]", sub.full_path)));
            }
        }
    }
    // build-time checks
    let null_text = f.echo.null_value_text.clone();
    if let (LeafKind::Date { resolution, null_value, format, locale, formatter, .. }, true) = (&mut f.kind, format_supported) {
        // Builder.buildFormatter
        match crate::date::mapped_formatter(format, *locale) {
            Ok(built) => *formatter = built,
            Err(FormatError::Unsupported(m)) => {
                format_supported = false;
                pending.unsupported(m);
            }
            Err(FormatError::Invalid(m, cause)) => {
                format_supported = false;
                let mut nested = vec![("illegal_argument_exception", m.clone())];
                nested.extend(cause.map(|c| ("illegal_argument_exception", c)));
                pending.build(MappingError {
                    nested,
                    ..MappingError::parse_iae(format!(
                        "Failed to parse mapping: Error parsing [format] on field [{name}]: {m}"
                    ))
                });
            }
        }
        // parseNullValue: DateFieldType.parse with the built formatter, in
        // the field's resolution
        if let (Some(t), true) = (null_text, format_supported) {
            match formatter.parse_field(&t, *resolution) {
                Ok(value) => *null_value = Some(value),
                Err(crate::date::DateParseError::Unsupported(m)) => pending.unsupported(m),
                Err(e) => pending.build(MappingError {
                    nested: e.chain(),
                    ..MappingError::parse(format!(
                        "Failed to parse mapping: Error parsing [null_value] on field [{name}]: {}",
                        e.message()
                    ))
                }),
            }
        }
    }
    if let (LeafKind::Range { ty, format, locale, formatter, .. }, true) = (&mut f.kind, format_supported) {
        // RangeFieldMapper.Builder.setupFieldType: a configured format
        // (other than the default) is a date_range's only (the message
        // prints the RangeType enum's name)
        if format != crate::date::DEFAULT_FORMAT {
            if *ty != crate::range::RangeType::Date {
                pending.build(iae(format!(
                    "field [{name}] of type [range] should not define a dateTimeFormatter unless it is a DATE type"
                )));
            } else {
                // DateFormatter.forPattern(format).withLocale(locale)
                match crate::date::mapped_formatter(format, *locale) {
                    Ok(built) => *formatter = built,
                    Err(FormatError::Unsupported(m)) => pending.unsupported(m),
                    Err(FormatError::Invalid(m, cause)) => {
                        let nested = cause.map(|c| ("illegal_argument_exception", c)).into_iter().collect();
                        pending.build(MappingError { nested, ..MappingError::parse_iae(format!("Failed to parse mapping: {m}")) });
                    }
                }
            }
        }
    }
    if let (LeafKind::Ip { null_value, .. }, Some(t)) = (&mut f.kind, f.echo.null_value_text.clone()) {
        // IpFieldMapper.Builder.parseNullValue
        match crate::inet::for_string(&t) {
            Ok(addr) => *null_value = Some(addr.encode()),
            Err(m) => pending.build(MappingError {
                nested: vec![("illegal_argument_exception", m.clone())],
                ..MappingError::parse(format!("Failed to parse mapping: Error parsing [null_value] on field [{name}]: {m}"))
            }),
        }
    }
    if ty == "geo_point" && in_multi_field {
        pending.unsupported(format!("a multi-field [{full}] of type [geo_point] is not supported yet"));
    }
    if matches!(f.kind, LeafKind::Text { .. }) && !f.index && f.echo.fielddata {
        // TextFieldMapper's constructor check
        pending.build(iae(format!("Cannot enable fielddata on a [text] field that is not indexed: [{full}]")));
    }
    f.multi_fields.sort_by(|a, b| {
        // Java String.compareTo: UTF-16 code unit order
        a.full_path.encode_utf16().cmp(b.full_path.encode_utf16())
    });
    Ok(f)
}

/// FlattenedFieldMapper.ALLOWED_SUB_FIELD_TYPES, as a Set.of (whose
/// iteration order, and so the message listing it, varies from one JVM
/// to the next) prints them.
const FLATTENED_SUB_FIELD_TYPES: &[&str] = &[
    "keyword", "constant_keyword", "wildcard", "text", "long", "integer", "short", "byte", "double", "float", "half_float",
    "scaled_float", "unsigned_long", "date", "date_nanos", "boolean", "ip",
];

/// FlattenedFieldMapper.Builder.parseProperties of the flattened field
/// `name` at `full`: each property a field of an allowed type, without
/// copy_to or multi-fields, named by its key (dots and all), in key order.
fn parse_flattened_properties(
    full: &str,
    name: &str,
    v: &Value,
    pending: &mut Pending,
) -> Result<Vec<FieldMapping>, MappingError> {
    let props = match v {
        Value::Array(a) if a.is_empty() => return Ok(Vec::new()),
        Value::Object(o) => o,
        _ => return Err(mpe(format!("[properties] on flattened field [{name}] must be a map"))),
    };
    let mut out: Vec<FieldMapping> = Vec::new();
    for (key, def) in props {
        let Value::Object(def) = def else {
            return Err(mpe(format!("Expected map for property [{key}] in flattened field [{name}]")));
        };
        let ty = match def.get("type") {
            None | Some(Value::Null) => {
                return Err(mpe(format!("No type specified for property [{key}] in flattened field [{name}]")))
            }
            Some(t) => java_text(t),
        };
        if !FLATTENED_SUB_FIELD_TYPES.contains(&ty.as_str()) {
            return Err(mpe(format!(
                "Type [{ty}] is not supported as a mapped sub-field of flattened field [{name}]. Supported types: [{}]",
                FLATTENED_SUB_FIELD_TYPES.join(", ")
            )));
        }
        if def.contains_key("copy_to") {
            return Err(mpe(format!("[copy_to] is not supported on properties of flattened field [{name}]")));
        }
        if def.contains_key("fields") {
            return Err(mpe(format!("[fields] (multi-fields) is not supported on properties of flattened field [{name}]")));
        }
        let sub_full = format!("{full}.{key}");
        // a range sub-field of a flattened field is not served yet
        if SUPPORTED_LEAF_TYPES.contains(&ty.as_str()) && crate::range::RangeType::from_name(&ty).is_none() {
            out.push(parse_leaf(&sub_full, key, &ty, def, false, pending)?);
        } else {
            pending.unsupported(format!("field type [{ty}] on field [{sub_full}] is not supported yet"));
        }
    }
    // a TreeMap by key: String.compareTo, UTF-16 code unit order
    out.sort_by(|a, b| a.full_path.encode_utf16().cmp(b.full_path.encode_utf16()));
    Ok(out)
}

/// TypeParsers.parseMultiField for the field `name` at `full`.
fn parse_multi_fields(
    out: &mut Vec<FieldMapping>,
    full: &str,
    name: &str,
    v: &Value,
    in_multi_field: bool,
    pending: &mut Pending,
) -> Result<(), MappingError> {
    if in_multi_field {
        return Err(iae(format!(
            "Encountered a multi-field [{name}] which itself contains a multi-field. Defining chained multi-fields is not supported."
        )));
    }
    let subs = match v {
        Value::Array(a) if a.is_empty() => return Ok(()),
        Value::Object(o) => o,
        Value::Null => {
            return Err(failed("null_pointer_exception", "Cannot invoke \"Object.getClass()\" because \"propNode\" is null"))
        }
        other => {
            return Err(mpe(format!(
                "expected map for property [fields] on field [{}] or [fields] but got a class {}",
                java_text(other),
                java_class_name(other)
            )))
        }
    };
    for (sub, def) in subs {
        if sub.contains('.') {
            return Err(mpe(format!("Field name [{sub}] which is a multi field of [{name}] cannot contain '.'")));
        }
        let Value::Object(def) = def else {
            return Err(mpe(format!("illegal field [{sub}], only fields can be specified inside fields")));
        };
        let ty = match def.get("type") {
            None | Some(Value::Null) => return Err(mpe(format!("no type specified for property [{sub}]"))),
            Some(t) => java_text(t),
        };
        if !is_known_type(&ty) {
            return unknown_type(&ty, sub);
        }
        if NON_FIELD_TYPES.contains(&ty.as_str()) {
            return Err(mpe(format!("Type [{ty}] cannot be used in multi field")));
        }
        if ty == "dense_vector" {
            return Err(dense_vector::not_in_multi_fields(sub));
        }
        if ty == "sparse_vector" {
            return Err(sparse_vector::not_in_multi_fields(sub));
        }
        if ty == rank_feature::RANK_FEATURES {
            return Err(rank_feature::not_in_multi_fields(sub));
        }
        let sub_full = format!("{full}.{sub}");
        if ty == "completion" {
            out.push(completion::parse(&sub_full, sub, def, true, pending)?);
        } else if ty == rank_feature::RANK_FEATURE {
            out.push(rank_feature::parse(&sub_full, sub, &ty, def, true, pending)?);
        } else if ty == join::JOIN {
            out.push(join::parse(&sub_full, sub, def, true, pending)?);
        } else if is_supported_leaf_type(&ty) {
            out.push(parse_leaf(&sub_full, sub, &ty, def, true, pending)?);
        } else {
            pending.unsupported(format!("field type [{ty}] on field [{sub_full}] is not supported yet"));
        }
    }
    Ok(())
}

/// Class.getSimpleName() and toString() of a parsed JSON value as Java
/// shows them in error messages.
fn java_class_and_text(v: &Value) -> (&'static str, String) {
    fn text(v: &Value) -> String {
        match v {
            Value::Null => "null".into(),
            Value::String(s) => s.clone(),
            Value::Array(a) => format!("[{}]", a.iter().map(text).collect::<Vec<_>>().join(", ")),
            Value::Object(o) => {
                format!("{{{}}}", o.iter().map(|(k, v)| format!("{k}={}", text(v))).collect::<Vec<_>>().join(", "))
            }
            Value::Number(n) if n.is_f64() => crate::java_fmt::java_double(n.as_f64().unwrap_or(f64::NAN)),
            other => other.to_string(),
        }
    }
    let class = match v {
        Value::Null => "null",
        Value::Bool(_) => "Boolean",
        Value::Number(n) if n.is_f64() => "Double",
        Value::Number(n) if n.as_i64().is_some_and(|i| i32::try_from(i).is_ok()) => "Integer",
        Value::Number(n) if n.as_i64().is_some() => "Long",
        Value::Number(_) => "BigInteger",
        Value::String(_) => "String",
        Value::Array(_) => "ArrayList",
        Value::Object(_) => "LinkedHashMap",
    };
    (class, text(v))
}

/// Object.toString of a parsed JSON value.
fn java_text(v: &Value) -> String {
    java_class_and_text(v).1
}

/// Class.getName of a parsed JSON value.
fn java_class_name(v: &Value) -> &'static str {
    match java_class_and_text(v).0 {
        "Boolean" => "java.lang.Boolean",
        "Double" => "java.lang.Double",
        "Integer" => "java.lang.Integer",
        "Long" => "java.lang.Long",
        "BigInteger" => "java.math.BigInteger",
        "String" => "java.lang.String",
        "ArrayList" => "java.util.ArrayList",
        "LinkedHashMap" => "java.util.LinkedHashMap",
        _ => "null",
    }
}

/// TypeParsers.parseMeta: at most 5 entries, keys up to 20 and values up to
/// 50 code points, string values only; kept sorted by key (a TreeMap).
fn parse_meta(field: &str, v: &Value) -> Result<Option<serde_json::Map<String, Value>>, MappingError> {
    let Value::Object(meta) = v else {
        let (class, text) = java_class_and_text(v);
        return err(format!("Failed to parse mapping: [meta] must be an object, got {class}[{text}] for field [{field}]"));
    };
    if meta.is_empty() {
        return Ok(None);
    }
    if meta.len() > 5 {
        return err(format!("Failed to parse mapping: [meta] can't have more than 5 entries, but got {} on field [{field}]", meta.len()));
    }
    for key in meta.keys() {
        if key.chars().count() > 20 {
            return err(format!("Failed to parse mapping: [meta] keys can't be longer than 20 chars, but got [{key}] for field [{field}]"));
        }
    }
    for value in meta.values() {
        match value {
            Value::String(s) if s.chars().count() > 50 => {
                return err(format!("Failed to parse mapping: [meta] values can't be longer than 50 chars, but got [{s}] for field [{field}]"))
            }
            Value::String(_) => {}
            Value::Null => return err(format!("Failed to parse mapping: [meta] values can't be null (field [{field}])")),
            other => {
                let (class, text) = java_class_and_text(other);
                return err(format!("Failed to parse mapping: [meta] values can only be strings, but got {class}[{text}] for field [{field}]"));
            }
        }
    }
    let mut sorted: Vec<(&String, &Value)> = meta.iter().collect();
    sorted.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    Ok(Some(sorted.into_iter().map(|(k, v)| (k.clone(), v.clone())).collect()))
}

/// GeoPointFieldMapper.Builder.parseNullValue with the default
/// ignore_z_value (true) and ignore_malformed (false; the index's
/// index.mapping.ignore_malformed is not consulted, FEATURE_MATRIX note):
/// GeoUtils.parseGeoPoint of the value, then its range checked. A failure
/// propagates to MapperService's "Failed to parse mapping: ...".
fn geo_null_value(v: &Value) -> Result<crate::geo::GeoPoint, MappingError> {
    let bytes = serde_json::to_vec(v).expect("a JSON value");
    let node = crate::json::parse(&bytes).expect("serialized JSON");
    let point = crate::geo::parse_point(&node, true).map_err(|e| {
        let wrapped = format!("Failed to parse mapping: {}", e.reason);
        if e.error_type == "illegal_argument_exception" {
            return MappingError::parse_iae(wrapped);
        }
        // the exception's own causes under it
        let mut nested = Vec::new();
        let mut cause = e.caused_by.as_deref();
        while let Some(c) = cause {
            let ty: &'static str = match c.error_type.as_str() {
                "illegal_argument_exception" => "illegal_argument_exception",
                "parse_exception" => "parse_exception",
                "number_format_exception" => "number_format_exception",
                _ => "exception",
            };
            nested.push((ty, c.reason.clone()));
            cause = c.caused_by.as_deref();
        }
        let cause_type = if e.error_type == "parse_exception" { "parse_exception" } else { "mapper_parsing_exception" };
        MappingError { cause_type, nested, ..MappingError::parse(wrapped) }
    })?;
    if point.lat > 90.0 || point.lat < -90.0 {
        return Err(MappingError::parse_iae(format!(
            "Failed to parse mapping: illegal latitude value [{}]",
            crate::java_fmt::java_double(point.lat)
        )));
    }
    if point.lon > 180.0 || point.lon < -180.0 {
        return Err(MappingError::parse_iae(format!(
            "Failed to parse mapping: illegal longitude value [{}]",
            crate::java_fmt::java_double(point.lon)
        )));
    }
    Ok(point)
}

/// NumberType.parse(value, coerce=false), an integer type's null_value:
/// objectToDouble (a number's double value, else Double.parseDouble of its
/// text), the type's range, no decimal part; a long goes on through
/// Numbers.toLong for its full precision.
fn number_null_value(v: &Value, ty: NumberType) -> Result<i64, MappingError> {
    if let (NumberType::Long, Some(i)) = (ty, v.as_i64()) {
        return Ok(i);
    }
    let text = java_text(v);
    let d = match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        _ => crate::document::java_parse_double(&text).map_err(from_doc_error)?,
    };
    let (min, max, article) = match ty {
        NumberType::Long => (i64::MIN as f64, i64::MAX as f64, "a long"),
        NumberType::Integer => (i32::MIN as f64, i32::MAX as f64, "an integer"),
        NumberType::Short => (i16::MIN as f64, i16::MAX as f64, "a short"),
        NumberType::Byte => (i8::MIN as f64, i8::MAX as f64, "a byte"),
    };
    if d < min || d > max {
        return Err(iae(format!("Value [{text}] is out of range for {article}")));
    }
    if d % 1.0 != 0.0 {
        return Err(iae(format!("Value [{text}] has a decimal part")));
    }
    match ty {
        NumberType::Long => crate::document::to_long(&text, false).map_err(from_doc_error),
        _ => Ok(d as i64),
    }
}

/// NumberType.parse(value, coerce=false) for double and float: the parsed
/// value must be finite.
fn floating_null_value(v: &Value, ty: FloatType) -> Result<f64, MappingError> {
    let text = java_text(v);
    match ty {
        FloatType::Double => {
            let d = match v {
                Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
                _ => crate::document::java_parse_double(&text).map_err(from_doc_error)?,
            };
            if !d.is_finite() {
                return Err(iae(format!("[double] supports only finite values, but got [{}]", crate::java_fmt::java_double(d))));
            }
            Ok(d)
        }
        FloatType::Float | FloatType::HalfFloat => {
            let f = match v {
                Value::Number(n) => n.as_f64().unwrap_or(f64::NAN) as f32,
                _ => crate::document::java_parse_float(&text).map_err(from_doc_error)?,
            };
            if ty == FloatType::HalfFloat {
                // HALF_FLOAT.parse: the value rounded to a half float,
                // finite once rounded (validateFiniteValue)
                let h = core_codec_lucene::half_float::round_to_half_float(f);
                if !h.is_finite() {
                    return Err(iae(format!(
                        "[half_float] supports only finite values, but got [{}]",
                        crate::java_fmt::java_float(f)
                    )));
                }
                return Ok(f64::from(h));
            } else if !f.is_finite() {
                return Err(iae(format!("[float] supports only finite values, but got [{}]", crate::java_fmt::java_float(f))));
            }
            Ok(f64::from(f))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sayt_prefix_analyzer_gives_the_prefix_field_terms() {
        let root = core_analysis_lucene::Analyzer::Standard;
        let analyzer = sayt_prefix_analyzer(&root, 2);
        let got = analyzer.analyze("Quick fox");
        assert_eq!(got.tokens, sayt_prefix_tokens(&root.analyze("Quick fox"), 2).tokens);
        let terms: Vec<(&str, usize, usize)> = got.tokens.iter().map(|t| (t.term.as_str(), t.start_offset, t.end_offset)).collect();
        // the shingles of two, the trailing one alone, each with its edge
        // n-grams (the shingle's offsets)
        assert_eq!(terms[..3], [("q", 0, 9), ("qu", 0, 9), ("qui", 0, 9)]);
        assert!(terms.contains(&("quick fox", 0, 9)) && terms.contains(&("fox", 6, 9)));
        // the shingle size names the wrapper
        assert_ne!(analyzer, sayt_prefix_analyzer(&root, 3));
    }

    #[test]
    fn pass_through_dimensions_are_inherited() {
        let m = Mapping::parse(&json!({"properties": {
            "attributes": {"type": "passthrough", "time_series_dimension": true, "priority": 0, "properties": {
                "k": {"type": "keyword", "ignore_above": 2},
                "n": {"type": "long", "ignore_malformed": true},
                "t": {"type": "text", "fields": {"raw": {"type": "keyword"}}},
                "d": {"type": "date"}
            }},
            "metrics": {"type": "passthrough", "priority": 1, "properties": {"k": {"type": "keyword"}}}
        }}))
        .unwrap();
        let dim = |p: &str| m.lookup(p).unwrap().time_series_dimension;
        assert!(dim("attributes.k") && dim("attributes.n") && dim("attributes.t.raw"));
        assert!(!dim("attributes.t") && !dim("attributes.d") && !dim("metrics.k"));
        // the inherited value shows in the mapping
        let src = crate::mapping_source::mapping_source(&m);
        assert_eq!(src["_doc"]["properties"]["attributes"]["time_series_dimension"], json!(true));
        assert_eq!(src["_doc"]["properties"]["attributes"]["properties"]["k"]["time_series_dimension"], json!(true));
        assert!(src["_doc"]["properties"]["attributes"]["properties"]["d"].get("time_series_dimension").is_none());
    }

    #[test]
    fn parses_types_defaults_and_multi_fields() {
        let m = Mapping::parse(&json!({"_doc": {"properties": {
            "title": {"type": "text", "fields": {"raw": {"type": "keyword", "ignore_above": 256}, "len": {"type": "integer"}}},
            "a.b": {"type": "long", "doc_values": false},
            "a": {"properties": {"c": {"type": "date"}}},
            "flag": {"type": "boolean", "null_value": "true"}
        }}}))
        .unwrap();
        let t = m.lookup("title").unwrap();
        assert!(!t.doc_values);
        let subs: Vec<&str> = t.multi_fields.iter().map(|s| s.full_path.as_str()).collect();
        assert_eq!(subs, vec!["title.len", "title.raw"]);
        assert!(matches!(m.lookup("title.raw").unwrap().kind, LeafKind::Keyword { ignore_above: Some(256), .. }));
        assert!(!m.lookup("a.b").unwrap().doc_values);
        assert!(m.lookup("a.c").is_some());
        assert!(matches!(m.lookup("flag").unwrap().kind, LeafKind::Boolean { null_value: Some(true), .. }));
    }

    #[test]
    fn completion_multi_fields() {
        let m = Mapping::parse(&json!({"properties": {
            "bar": {"type": "text", "fielddata": true, "fields": {"completion": {"type": "completion", "analyzer": "standard"}}}
        }}))
        .unwrap();
        match &m.lookup("bar.completion").unwrap().kind {
            LeafKind::Completion(c) => assert_eq!(c.analyzer_name(), "standard"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn completion_context_mappings() {
        let m = Mapping::parse(&json!({"properties": {
            "s": {"type": "completion", "contexts": {"name": 1, "type": "Category", "path": "p"}}
        }}))
        .unwrap();
        let LeafKind::Completion(c) = &m.lookup("s").unwrap().kind else { panic!() };
        let contexts = c.contexts.as_ref().unwrap();
        assert_eq!((contexts[0].name.as_str(), contexts[0].path.as_deref()), ("1", Some("p")));
        let reason = |contexts: serde_json::Value| {
            Mapping::parse(&json!({"properties": {"s": {"type": "completion", "contexts": contexts}}})).unwrap_err().reason
        };
        assert_eq!(reason(json!([])), "Failed to parse mapping: expected at least one context mapping");
        assert_eq!(reason(json!([{"type": "category"}])), "Failed to parse mapping: missing [name] in context mapping");
        assert_eq!(reason(json!([{"name": "a", "type": "x"}])), "Failed to parse mapping: No context type for [x]");
        assert_eq!(
            reason(json!([{"name": "a", "type": "category", "z": 1}])),
            "Failed to parse mapping: Mapping definition for [a] has unsupported parameters:  [z : 1]"
        );
        let many: Vec<_> = (0..11).map(|i| json!({"name": format!("c{i}"), "type": "category"})).collect();
        assert_eq!(reason(json!(many)), "Failed to parse mapping: Limit of completion field contexts [10] has been exceeded");
    }

    #[test]
    fn geo_point_parameters_like_es() {
        let geo = |g: serde_json::Value| Mapping::parse(&json!({"properties": {"g": g}}));
        let m = geo(json!({"type": "geo_point", "ignore_z_value": false, "store": true})).unwrap();
        let g = m.lookup("g").unwrap();
        assert!(matches!(g.kind, LeafKind::GeoPoint { ignore_malformed: false, ignore_z_value: false, null_value: None }));
        assert!(g.store && g.index && g.doc_values && g.echo.explicit_ignore_z_value && !g.echo.explicit_ignore_malformed);
        let n = geo(json!({"type": "geo_point", "null_value": "1,2"})).unwrap();
        let g = n.lookup("g").unwrap();
        assert!(matches!(g.kind, LeafKind::GeoPoint { null_value: Some(crate::geo::GeoPoint { lat: 1.0, lon: 2.0 }), .. }));
        // the parameters' defaults, whatever is given beside it
        let n = geo(json!({"type": "geo_point", "ignore_z_value": false, "null_value": [1, 2, 3]})).unwrap();
        let g = n.lookup("g").unwrap();
        assert!(matches!(g.kind, LeafKind::GeoPoint { null_value: Some(crate::geo::GeoPoint { lat: 2.0, lon: 1.0 }), .. }));
        let e = geo(json!({"type": "geo_point", "ignore_malformed": true, "null_value": [200, 10]})).unwrap_err();
        assert_eq!((e.reason.as_str(), e.cause_type), ("Failed to parse mapping: illegal longitude value [200.0]", "illegal_argument_exception"));
        let e = geo(json!({"type": "geo_point", "null_value": "zz!"})).unwrap_err();
        assert_eq!((e.reason.as_str(), e.cause_type), ("Failed to parse mapping: unsupported symbol [!] in geohash [zz!]", "parse_exception"));
        assert_eq!(e.nested, vec![("illegal_argument_exception", "unsupported symbol [!] in geohash [zz!]".to_string())]);
        for (g, reason) in [
            (json!({"type": "geo_point", "time_series_dimension": true}), "Parameter [time_series_dimension] cannot be set to geo_point"),
            (
                json!({"type": "geo_point", "time_series_metric": "gauge"}),
                "Unknown value [gauge] for field [time_series_metric] - accepted values are [position]",
            ),
            (
                json!({"type": "geo_point", "time_series_metric": "position", "doc_values": false}),
                "Field [time_series_metric] requires that [doc_values] is true",
            ),
            (
                json!({"type": "geo_point", "script": "x", "index": false, "doc_values": false}),
                "Cannot define script on field with index:false and doc_values:false",
            ),
            (json!({"type": "geo_point", "script": "x", "ignore_z_value": false}), "Field [ignore_z_value] cannot be set in conjunction with field [script]"),
            (json!({"type": "geo_point", "on_script_error": "continue"}), "Field [on_script_error] requires field [script] to be configured"),
        ] {
            assert_eq!(geo(g).unwrap_err().reason, format!("Failed to parse mapping: {reason}"));
        }
        // the multi-fields of a geo_point take its geohash; a geo_point
        // multi-field is not supported yet
        assert!(geo(json!({"type": "geo_point", "fields": {"k": {"type": "keyword"}}})).is_ok());
        let g = json!({"type": "keyword", "fields": {"g": {"type": "geo_point"}}});
        assert_eq!(geo(g).unwrap_err().cause_type, "feature_not_supported");
    }

    #[test]
    fn flattened_time_series_dimensions() {
        let field = |f: serde_json::Value| Mapping::parse(&json!({"properties": {"d": f}}));
        let m = field(json!({"type": "flattened", "time_series_dimensions": ["a.b", 1]})).unwrap();
        let d = m.lookup("d").unwrap();
        let LeafKind::Flattened(fl) = &d.kind else { panic!() };
        assert_eq!(fl.time_series_dimensions, ["a.b", "1"]);
        assert!(d.is_dimension() && !d.time_series_dimension);
        assert_eq!(m.field_dimensions(), [("d", true)]);
        let src = crate::mapping_source::mapping_source(&m);
        assert_eq!(src["_doc"]["properties"]["d"]["time_series_dimensions"], json!(["a.b", "1"]));
        // an empty list is the default: no dimension, not echoed
        let m = field(json!({"type": "flattened", "time_series_dimensions": [], "ignore_above": 3})).unwrap();
        assert!(!m.lookup("d").unwrap().is_dimension());
        assert!(crate::mapping_source::mapping_source(&m)["_doc"]["properties"]["d"].get("time_series_dimensions").is_none());
        for (f, reason) in [
            (json!({"type": "flattened", "time_series_dimensions": ["a"], "index": false}),
             "Field [time_series_dimensions] requires that [index] and [doc_values] are true"),
            (json!({"type": "flattened", "time_series_dimensions": ["a"], "doc_values": false}),
             "Field [time_series_dimensions] requires that [index] and [doc_values] are true"),
            (json!({"type": "flattened", "time_series_dimensions": ["a"], "ignore_above": 10}),
             "Field [ignore_above] cannot be set in conjunction with field [time_series_dimensions]"),
        ] {
            assert_eq!(field(f).unwrap_err().reason, format!("Failed to parse mapping: {reason}"));
        }
        assert_eq!(field(json!({"type": "flattened", "time_series_dimensions": "a"})).unwrap_err().cause_type, "class_cast_exception");
    }

    #[test]
    fn time_series_parameters_like_es() {
        let field = |f: serde_json::Value| Mapping::parse(&json!({"properties": {"x": f}}));
        let m = field(json!({"type": "long", "time_series_metric": "counter", "time_series_dimension": false})).unwrap();
        let x = m.lookup("x").unwrap();
        assert_eq!((x.time_series_dimension, x.time_series_metric), (false, Some("counter")));
        for ty in ["keyword", "ip", "boolean", "double", "short"] {
            assert!(field(json!({"type": ty, "time_series_dimension": true})).unwrap().lookup("x").unwrap().time_series_dimension);
        }
        let g = field(json!({"type": "geo_point", "time_series_metric": "position"})).unwrap();
        assert_eq!(g.lookup("x").unwrap().time_series_metric, Some("position"));
        assert!(field(json!({"type": "long", "time_series_metric": null})).unwrap().lookup("x").unwrap().time_series_metric.is_none());
        for (f, reason) in [
            (json!({"type": "long", "time_series_dimension": true, "time_series_metric": "gauge"}),
             "Field [time_series_dimension] cannot be set in conjunction with field [time_series_metric]"),
            (json!({"type": "long", "time_series_dimension": true, "time_series_metric": "gauge", "doc_values": false}),
             "Field [time_series_dimension] requires that [doc_values] is true"),
            (json!({"type": "ip", "time_series_dimension": true, "doc_values": false}), "Field [time_series_dimension] requires that [doc_values] is true"),
            (json!({"type": "double", "time_series_metric": "counter", "doc_values": false}), "Field [time_series_metric] requires that [doc_values] is true"),
            (json!({"type": "keyword", "time_series_dimension": true, "normalizer": "lowercase"}),
             "Field [normalizer] cannot be set in conjunction with field [time_series_dimension]"),
            (json!({"type": "long", "time_series_metric": "histogram"}), "Unknown value [histogram] for field [time_series_metric] - accepted values are [gauge, counter]"),
            (json!({"type": "date", "time_series_dimension": true}), "unknown parameter [time_series_dimension] on mapper [x] of type [date]"),
        ] {
            assert_eq!(field(f).unwrap_err().reason, format!("Failed to parse mapping: {reason}"));
        }
        let nested = Mapping::parse(&json!({"properties": {
            "a": {"type": "keyword", "time_series_dimension": true},
            "n": {"type": "nested", "properties": {"t": {"type": "text", "fields": {"raw": {"type": "keyword", "time_series_dimension": true}}}}}
        }}))
        .unwrap();
        assert_eq!(nested.dimension_in_nested().as_deref(), Some("time_series_dimension can't be configured in nested field [n.t.raw]"));
        let ip = Mapping::parse(&json!({"properties": {"n": {"type": "nested", "properties": {"i": {"type": "ip", "time_series_dimension": true}}}}}));
        assert_eq!(ip.unwrap().dimension_in_nested().as_deref(), Some("time_series_dimension can't be configured in nested field [n.i]"));
    }

    #[test]
    fn rejects_unknown_and_unsupported() {
        let e = Mapping::parse(&json!({"properties": {"k": {"type": "keyword", "foo": 1}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: unknown parameter [foo] on mapper [k] of type [keyword]");
        let e = Mapping::parse(&json!({"properties": {"k": {"type": "nope"}}})).unwrap_err();
        assert_eq!(
            e.reason,
            "Failed to parse mapping: The mapper type [nope] declared on field [k] does not exist. It might have been created within a future version or requires a plugin to be installed. Check the documentation."
        );
        let e = Mapping::parse(&json!({"properties": {"o": {"properties": {"x.y": {"type": 5}}}}})).unwrap_err();
        assert!(e.reason.contains("The mapper type [5] declared on field [x.y] does not exist"), "{}", e.reason);
        let e = Mapping::parse(&json!({"properties": {".": {"type": "keyword"}}})).unwrap_err();
        assert_eq!((e.reason.as_str(), e.cause_type), ("Failed to parse mapping: field name cannot contain only dots", "illegal_argument_exception"));
        let e = Mapping::parse(&json!({"properties": {"a..b": {"type": "keyword"}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: field name cannot be an empty string");
        let e = Mapping::parse(&json!({"properties": {"d": {"dynamic": false}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: No type specified for field [d]");
        // a trailing dot is dropped by Java's split; an empty array is an empty map
        let m = Mapping::parse(&json!({"properties": {"a.": {"type": "keyword"}, "e": []}})).unwrap();
        assert!(m.lookup("a").is_some() && m.lookup("e").is_none());
        assert_eq!(Mapping::parse(&json!({"properties": {"k": {"type": "wildcard"}}})).unwrap_err().error_type, "feature_not_supported");
        assert!(Mapping::parse(&json!({"properties": {"k": {"type": "double", "null_value": 1.5}}})).is_ok());
        assert!(Mapping::parse(&json!({"properties": {"k": {"type": "date", "locale": "es"}}})).is_err());
        assert!(Mapping::parse(&json!({"properties": {"k": {"type": "text", "analyzer": "thai"}}})).is_err());
    }

    #[test]
    fn text_fields_take_index_prefixes_and_index_phrases() {
        let m = Mapping::parse(&json!({"properties": {
            "t": {"type": "text", "index_prefixes": {"min_chars": 1, "max_chars": 10}, "index_phrases": true},
            "u": {"type": "text", "index_prefixes": {}}
        }}))
        .unwrap();
        let t = m.lookup("t").unwrap();
        assert_eq!((t.echo.index_prefixes, t.echo.index_phrases), (Some((1, 10)), true));
        assert_eq!(m.lookup("u").unwrap().echo.index_prefixes, Some((INDEX_PREFIX_MIN_CHARS, INDEX_PREFIX_MAX_CHARS)));
        let reason = |def: Value| Mapping::parse(&json!({"properties": {"t": def}})).unwrap_err().reason;
        for (def, message) in [
            (json!({"type": "text", "index_prefixes": {"min_chars": 3, "max_chars": 2}}), "min_chars [3] must be less than max_chars [2]"),
            (json!({"type": "text", "index_prefixes": {"min_chars": 0}}), "min_chars [0] must be greater than zero"),
            (json!({"type": "text", "index_prefixes": {"max_chars": 20}}), "max_chars [20] must be less than 20"),
            (json!({"type": "text", "index_prefixes": {"foo": 1}}), "Mapping definition for [t] has unsupported parameters:  [foo : 1]"),
            (json!({"type": "text", "index": false, "index_prefixes": {}}), "Cannot set index_prefixes on unindexed field [t]"),
            (json!({"type": "text", "index": false, "index_phrases": true}), "Cannot set index_phrases on unindexed field [t]"),
            (json!({"type": "text", "index_options": "freqs", "index_phrases": true}), "Cannot set index_phrases on field [t] if positions are not enabled"),
            // buildFieldType comes before buildPhraseInfo
            (
                json!({"type": "text", "index_options": "freqs", "index_phrases": true, "position_increment_gap": 5}),
                "Cannot set position_increment_gap on field [t] without positions enabled",
            ),
            (json!({"type": "text", "fields": {"_index_prefix": {"type": "keyword"}}}), "Cannot use reserved field name [t._index_prefix]"),
        ] {
            let r = reason(def);
            assert!(r.contains(message), "{r}");
        }
    }

    #[test]
    fn search_as_you_type_fields_take_their_shingle_sizes() {
        let m = Mapping::parse(&json!({"properties": {"s": {"type": "search_as_you_type"}, "t": {"type": "search_as_you_type", "max_shingle_size": 4, "norms": false}}})).unwrap();
        let s = m.lookup("s").unwrap();
        assert!(matches!(s.kind, LeafKind::SearchAsYouType { max_shingle_size: 3, norms: true, .. }) && s.index && !s.doc_values);
        assert!(matches!(m.lookup("t").unwrap().kind, LeafKind::SearchAsYouType { max_shingle_size: 4, norms: false, .. }));
        assert_eq!((shingle_field_name("s", 2), prefix_field_name("s")), ("s._2gram".to_string(), "s._index_prefix".to_string()));
        let e = Mapping::parse(&json!({"properties": {"s": {"type": "search_as_you_type", "max_shingle_size": 5}}})).unwrap_err();
        assert!(e.reason.contains("[max_shingle_size] must be at least [2] and at most [4], got [5]"), "{}", e.reason);
        let e = Mapping::parse(&json!({"properties": {"s": {"type": "search_as_you_type", "doc_values": true}}})).unwrap_err();
        assert!(e.reason.contains("Cannot set [doc_values] on field of type [search_as_you_type]"), "{}", e.reason);
    }

    fn keyword_normalizer_of(m: &Mapping, field: &str) -> (Option<String>, bool, bool) {
        match &m.lookup(field).unwrap().kind {
            LeafKind::Keyword { normalizer, skip_original_value, skip_original_value_default, .. } => {
                (normalizer.clone(), *skip_original_value, *skip_original_value_default)
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn keyword_normalizers() {
        let m = Mapping::parse(&json!({"properties": {
            "k": {"type": "keyword", "normalizer": "lowercase"},
            "k2": {"type": "keyword", "normalizer": "lowercase", "normalizer_skip_store_original_value": false},
            "k3": {"type": "keyword", "normalizer": null},
            "k4": {"type": "keyword", "normalizer_skip_store_original_value": true}}}))
        .unwrap();
        // the built-in lowercase normalizer skips storing the original
        // values by default
        assert_eq!(keyword_normalizer_of(&m, "k"), (Some("lowercase".into()), true, true));
        assert_eq!(keyword_normalizer_of(&m, "k2"), (Some("lowercase".into()), false, true));
        assert_eq!(keyword_normalizer_of(&m, "k3"), (None, false, false));
        assert_eq!(keyword_normalizer_of(&m, "k4"), (None, true, false));
        // a custom normalizer the index names `lowercase` does not
        let settings: BTreeMap<String, es_codec::index_metadata::SettingValue> = [
            ("index.analysis.normalizer.lowercase.type", "custom"),
            ("index.analysis.normalizer.lowercase.filter", "lowercase"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), es_codec::index_metadata::SettingValue::Str(v.to_string())))
        .collect();
        let analysis = Arc::new(IndexAnalyzers::build(&settings, "i").unwrap());
        let m = Mapping::parse_with(&json!({"properties": {"k": {"type": "keyword", "normalizer": "lowercase"}}}), &analysis).unwrap();
        assert_eq!(keyword_normalizer_of(&m, "k"), (Some("lowercase".into()), false, false));
        // a missing normalizer fails the build, after every parse failure
        let e = Mapping::parse(&json!({"properties": {"o": {"properties": {"k": {"type": "keyword", "normalizer": "nope"}}}}}))
            .unwrap_err();
        assert_eq!((e.reason.as_str(), e.cause_type), ("Failed to parse mapping: normalizer [nope] not found for field [k]", "mapper_parsing_exception"));
        let e = Mapping::parse(&json!({"properties": {
            "k": {"type": "keyword", "normalizer": "nope"}, "n": {"type": "long", "bogus": 1}}}))
        .unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: unknown parameter [bogus] on mapper [n] of type [long]");
        // a mapping update holds it back for the merge
        let (update, failure) =
            Mapping::parse_put_builders(&json!({"properties": {"k": {"type": "keyword", "normalizer": "nope"}}}), &IndexAnalyzers::none())
                .unwrap();
        assert_eq!(keyword_normalizer_of(&update, "k"), (Some("nope".into()), false, false));
        assert_eq!(failure.unwrap().reason, "Failed to parse mapping: normalizer [nope] not found for field [k]");
    }

    #[test]
    fn failures_come_in_elasticsearch_order() {
        let reason = |v: Value| Mapping::parse(&v).unwrap_err().reason;
        // a parse failure beats an unsupported setting met before it ...
        assert_eq!(
            reason(json!({"properties": {"a": {"type": "half_float"}, "b": {"type": "keyword", "zz": 1}}})),
            "Failed to parse mapping: unknown parameter [zz] on mapper [b] of type [keyword]"
        );
        // ... and a build failure (once everything is parsed) beats both
        let e = Mapping::parse(&json!({"properties": {
            "x": {"type": "keyword", "copy_to": "y"},
            "a": {"type": "text", "index": false, "fielddata": true}
        }}))
        .unwrap_err();
        assert_eq!(
            (e.reason.as_str(), e.cause_type),
            ("Failed to parse mapping: Cannot enable fielddata on a [text] field that is not indexed: [a]", "illegal_argument_exception")
        );
        // parameters fail in the map's order, validators after all of them,
        // each in getParameters() order
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "keyword", "ignore_above": -1, "index": "x"}}})),
            "Failed to parse mapping: Failed to parse value [x] as only [true] or [false] are allowed."
        );
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "long", "on_script_error": "continue", "script": "s", "coerce": true}}})),
            "Failed to parse mapping: Field [coerce] cannot be set in conjunction with field [script]"
        );
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "long", "on_script_error": "continue"}}})),
            "Failed to parse mapping: Field [on_script_error] requires field [script] to be configured"
        );
        // root: the metadata fields, then _meta, then the rest
        assert_eq!(
            reason(json!({"zz": 1, "_meta": 5, "_routing": 1})),
            "Failed to parse mapping: [_routing] config must be an object"
        );
        assert!(reason(json!({"zz": 1, "_meta": 5})).contains("class java.lang.Integer cannot be cast to class java.util.Map"));
        assert_eq!(
            reason(json!({"zz": [1, "b", null], "ab": {"a": 1.0}})),
            "Failed to parse mapping: Root mapping definition has unsupported parameters:  [zz : [1, b, null]] [ab : {a=1.0}]"
        );
        assert_eq!(
            reason(json!({"properties": {"o": {"properties": {}, "zz": 1}}})),
            "Failed to parse mapping: Mapping definition for [o] has unsupported parameters:  [zz : 1]"
        );
    }

    #[test]
    fn parameter_value_errors() {
        let err = |f: Value| Mapping::parse(&json!({"properties": {"f": f}})).unwrap_err();
        let e = err(json!({"type": "keyword", "ignore_above": 1.5}));
        assert_eq!((e.reason.as_str(), e.cause_type), ("Failed to parse mapping: 1.5 is not an integer value", "illegal_argument_exception"));
        assert_eq!(err(json!({"type": "keyword", "ignore_above": 3000000000u64})).cause_type, "arithmetic_exception");
        let e = err(json!({"type": "keyword", "ignore_above": [1]}));
        assert_eq!((e.reason.as_str(), e.cause_type), ("Failed to parse mapping: For input string: \"[1]\"", "number_format_exception"));
        assert_eq!(err(json!({"type": "keyword", "store": null})).reason, "Failed to parse mapping: [store] on mapper [f] of type [keyword] must not have a [null] value");
        assert_eq!(err(json!({"type": "integer", "null_value": 3e9})).reason, "Failed to parse mapping: Value [3.0E9] is out of range for an integer");
        assert_eq!(err(json!({"type": "long", "null_value": "1.5"})).reason, "Failed to parse mapping: Value [1.5] has a decimal part");
        assert_eq!(err(json!({"type": "double", "null_value": "Infinity"})).reason, "Failed to parse mapping: [double] supports only finite values, but got [Infinity]");
        assert_eq!(
            err(json!({"type": "keyword", "index_options": "offsets"})).reason,
            "Failed to parse mapping: Unknown value [offsets] for field [index_options] - accepted values are [docs, freqs]"
        );
        assert_eq!(err(json!({"type": "keyword", "similarity": "x"})).reason, "Failed to parse mapping: Unknown Similarity type [x] for field [f]");
        assert_eq!(err(json!({"type": "text", "analyzer": "nope"})).reason, "Failed to parse mapping: analyzer [nope] has not been configured in mappings");
        // copy_to: any value's text, in order; serialized as an array
        let m = Mapping::parse(&json!({"properties": {"f": {"type": "keyword", "copy_to": ["a", 1, true]}, "g": {"type": "text", "copy_to": "b"}}}))
            .unwrap();
        assert_eq!(m.lookup("f").unwrap().copy_to, ["a", "1", "true"]);
        let source = crate::mapping_source::mapping_source(&m);
        assert_eq!(source["_doc"]["properties"]["g"], json!({"type": "text", "copy_to": ["b"]}));
        let check = |props: Value| Mapping::parse(&json!({"properties": props})).unwrap().copy_to_error();
        assert_eq!(
            check(json!({"f": {"type": "keyword", "copy_to": "g.raw"}, "g": {"type": "text", "fields": {"raw": {"type": "keyword"}}}})).as_deref(),
            Some("[copy_to] may not be used to copy to a multi-field: [g.raw]")
        );
        assert_eq!(
            check(json!({"f": {"type": "keyword", "copy_to": "o"}, "o": {"type": "object"}})).as_deref(),
            Some("Cannot copy to field [o] since it is mapped as an object")
        );
        assert!(check(json!({"n": {"type": "nested", "properties": {"f": {"type": "keyword", "copy_to": "m.t"}}}, "m": {"type": "nested"}}))
            .unwrap()
            .ends_with("trying to copy data from nested object [n] to [m]"));
        assert_eq!(check(json!({"n": {"type": "nested", "properties": {"f": {"type": "keyword", "copy_to": "t"}}}})), None);
        let e = err(json!({"type": "keyword", "copy_to": [null]}));
        assert_eq!((e.reason.as_str(), e.cause_type), ("Failed to parse mapping: null", "null_pointer_exception"));
        // multi-fields
        assert_eq!(
            err(json!({"type": "text", "fields": {"r": {"type": "keyword", "fields": {}}}})).reason,
            "Failed to parse mapping: Encountered a multi-field [r] which itself contains a multi-field. Defining chained multi-fields is not supported."
        );
        assert_eq!(err(json!({"type": "text", "fields": {"r": {"type": "object"}}})).reason, "Failed to parse mapping: Type [object] cannot be used in multi field");
        assert_eq!(
            err(json!({"type": "text", "fields": {"a.b": {"type": "keyword"}}})).reason,
            "Failed to parse mapping: Field name [a.b] which is a multi field of [f] cannot contain '.'"
        );
    }

    #[test]
    fn boolean_parameter_errors() {
        // a field parameter: Booleans.parseBoolean's message
        let e = Mapping::parse(&json!({"properties": {"k": {"type": "keyword", "index": "x"}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Failed to parse value [x] as only [true] or [false] are allowed.");
        assert_eq!((e.cause_type, e.nested), ("illegal_argument_exception", vec![]));
        // an object parameter names itself, with the parse failure as cause
        let e = Mapping::parse(&json!({"dynamic": "TRUE"})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Could not convert [dynamic.dynamic] to boolean");
        let null = Mapping::parse(&json!({"dynamic": null})).unwrap_err();
        assert_eq!(null.reason, "Failed to parse mapping: Cannot invoke \"Object.toString()\" because \"fieldNode\" is null");
        assert_eq!(
            e.nested,
            vec![("illegal_argument_exception", "Failed to parse value [TRUE] as only [true] or [false] are allowed.".into())]
        );
        let e = Mapping::parse(&json!({"date_detection": "no"})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Could not convert [date_detection] to boolean");
        assert_eq!(Mapping::parse(&json!({"dynamic": "STRICT"})).unwrap().root.dynamic, Some(Dynamic::Strict));
    }

    #[test]
    fn dynamic_update_merges() {
        let m = Mapping::parse(&json!({"_meta": {"v": 1}, "numeric_detection": true, "properties": {"o": {"properties": {}}}})).unwrap();
        let leaf = |p: &str, def: Value| (p.to_string(), mapper_from_definition(p, &def, &IndexAnalyzers::none()).unwrap());
        let update = DynamicUpdate {
            mappers: vec![
                leaf("o.n", json!({"type": "long"})),
                leaf("x", json!({"type": "object"})),
                leaf("x.d", json!({"type": "date", "format": "yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis", "locale": ""})),
            ],
            ..Default::default()
        };
        let merged = m.merge_dynamic(&update).unwrap();
        assert_eq!(merged.total_fields_count(), 4);
        assert_eq!(
            crate::mapping_source::mapping_source(&merged),
            json!({"_doc": {"_meta": {"v": 1}, "numeric_detection": true, "properties": {
                "o": {"properties": {"n": {"type": "long"}}},
                "x": {"properties": {"d": {"type": "date", "format": "yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis", "locale": ""}}}
            }}})
        );
        // a concurrent update that already added the path keeps the existing mapper
        assert!(merged.merge_dynamic(&update).is_ok());
        let clash = DynamicUpdate { mappers: vec![leaf("o.n.z", json!({"type": "long"}))], ..Default::default() };
        match merged.merge_dynamic(&clash).unwrap_err() {
            crate::mapping_merge::MergeError::IllegalArgument(m) => {
                assert_eq!(m, "can't merge a non object mapping [o.n] with an object mapping")
            }
            other => panic!("{other:?}"),
        }
        // the dims a document sets merge into a dense_vector field, once
        let v = Mapping::parse(&json!({"properties": {"v": {"type": "dense_vector", "index": false}}})).unwrap();
        let dims = |d: i64| DynamicUpdate { mappers: vec![leaf("v", json!({"type": "dense_vector", "index": false, "dims": d}))], ..Default::default() };
        let merged = v.merge_dynamic(&dims(3)).unwrap();
        assert_eq!(
            crate::mapping_source::mapping_source(&merged),
            json!({"_doc": {"properties": {"v": {"type": "dense_vector", "dims": 3, "index": false}}}})
        );
        assert!(matches!(
            merged.merge_dynamic(&dims(4)).unwrap_err(),
            crate::mapping_merge::MergeError::IllegalArgument(m) if m.contains("Cannot update parameter [dims] from [3] to [4]")
        ));
    }

    #[test]
    fn nested_objects_parse_build_and_merge_like_es() {
        use crate::mapping_merge::MergeError;
        use crate::mapping_source::mapping_source_bytes;
        let src = |m: &Mapping| String::from_utf8(mapping_source_bytes(m)).unwrap();
        // Builder.build: a top-level nested object included in its parent is
        // not also included in the root, nor one included in a parent that
        // is included in the root
        let m = Mapping::parse(&json!({"properties": {"n": {"type": "nested", "include_in_parent": true, "include_in_root": true,
            "properties": {"m": {"type": "nested", "include_in_parent": true, "include_in_root": true}}}}}))
        .unwrap();
        assert_eq!(
            src(&m),
            r#"{"_doc":{"properties":{"n":{"type":"nested","include_in_parent":true,"properties":{"m":{"type":"nested","include_in_parent":true}}}}}}"#
        );
        assert!(m.has_nested());
        assert_eq!(m.nested_paths(), ["n", "n.m"]);
        assert_eq!(m.nested_parent("n.m.x"), Some("n.m"));
        assert_eq!(m.nested_parent("n.m"), Some("n"));
        assert_eq!(m.nested_parent("n"), None);
        // the put body is merged as given: its include_in_root differs
        let update = |v| Mapping::parse_put(&v).unwrap();
        let e = m.merge_update(&update(json!({"properties": {"n": {"type": "nested", "include_in_parent": true, "include_in_root": true}}})));
        assert!(matches!(e, Err(MergeError::Mapper(r)) if r == "the [include_in_root] parameter can't be updated on a nested object mapping"));
        let e = m.merge_update(&update(json!({"properties": {"n": {"type": "nested"}}})));
        assert!(matches!(e, Err(MergeError::Mapper(r)) if r == "the [include_in_parent] parameter can't be updated on a nested object mapping"));
        let e = m.merge_update(&update(json!({"properties": {"n": {"properties": {"z": {"type": "keyword"}}}}})));
        assert!(matches!(e, Err(MergeError::IllegalArgument(r)) if r == "can't merge a non-nested mapping [n] with a nested mapping"));
        let merged = m
            .merge_update(&update(json!({"properties": {"p": {"type": "nested", "include_in_root": true,
                "properties": {"q": {"type": "nested", "include_in_parent": true}}}}})))
            .unwrap();
        assert_eq!(
            src(&merged),
            r#"{"_doc":{"properties":{"n":{"type":"nested","include_in_parent":true,"properties":{"m":{"type":"nested","include_in_parent":true}}},"p":{"type":"nested","include_in_root":true,"properties":{"q":{"type":"nested","include_in_parent":true}}}}}}"#
        );
        // the parameters' own failures
        let e = Mapping::parse(&json!({"properties": {"n": {"type": "nested", "synthetic_source_keep": "arrays"}}})).unwrap_err();
        assert_eq!(
            (e.cause_type, e.reason.as_str()),
            ("mapper_exception", "Failed to parse mapping: parameter [ synthetic_source_keep ] can't be set to [arrays] for nested object [n]")
        );
        let e = Mapping::parse(&json!({"properties": {"n": {"type": "nested", "include_in_parent": "x"}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Could not convert [n.include_in_parent] to boolean");
        let props: serde_json::Map<String, Value> =
            (0..=NESTED_FIELDS_LIMIT).map(|i| (format!("n{i}"), json!({"type": "nested"}))).collect();
        let e = Mapping::parse(&json!({"properties": props})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Limit of nested fields [100] has been exceeded");
    }

    #[test]
    fn field_name_lengths_are_checked() {
        let m = Mapping::parse(&json!({"properties": {
            "abcdef": {"type": "keyword", "fields": {"rawlong": {"type": "keyword"}}},
            "o.b": {"type": "long"}
        }}))
        .unwrap();
        let limits = |n| FieldLimits { name_length: n, ..FieldLimits::default() };
        assert!(m.check_field_name_lengths(&limits(7)).is_ok());
        let e = m.check_field_name_lengths(&limits(6)).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Field name [rawlong] is longer than the limit of [6] characters");
        assert_eq!(e.cause_type, "mapper_parsing_exception");
        let e = m.check_field_name_lengths(&limits(5)).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Field name [abcdef] is longer than the limit of [5] characters");
        assert!(m.check_field_name_lengths(&limits(1)).is_err());
    }

    /// A strictly columnar index's settings as the index gives them.
    const COLUMNAR: ColumnarDefaults = ColumnarDefaults {
        mode_name: "columnar",
        multi_value: true,
        nullability: true,
        on_failure: OnFailure::Fail,
        index_disabled_by_default: true,
        columnar_id_by_default: true,
        non_indexed_max_value_length: 1 << 20,
        search_optimized: false,
    };

    fn columnar(v: Value) -> Result<Mapping, MappingError> {
        let mut m = Mapping::parse_in(&v, &IndexAnalyzers::none(), Some(COLUMNAR))?;
        m.mode.columnar = Some(COLUMNAR);
        m.mode.text_docs_by_default = true;
        m.apply_index_defaults();
        Ok(m)
    }

    #[test]
    fn columnar_mappings() {
        let src = |m: &Mapping| String::from_utf8(crate::mapping_source::mapping_source_bytes(m)).unwrap();
        // objects are flat, fields are not indexed by default, and the
        // doc_values sub-parameters show when other than the index's
        let m = columnar(json!({"properties": {
            "o": {"properties": {"p": {"properties": {"k": {"type": "keyword", "multi_value": false, "on_failure": "fail"}}}}},
            "n": {"type": "long", "nullability": false},
            "@timestamp": {"type": "date"}
        }}))
        .unwrap();
        assert_eq!(
            src(&m),
            r#"{"_doc":{"properties":{"@timestamp":{"type":"date"},"n":{"type":"long","nullability":false},"o.p.k":{"type":"keyword","multi_value":false}}}}"#
        );
        let k = m.lookup("o.p.k").unwrap();
        assert!(!k.index && k.doc_values);
        assert_eq!(
            k.echo.dv_attrs.effective,
            Some(ColumnarDocValues { multi_value: false, nullability: true, on_failure: OnFailure::Fail })
        );
        // the timestamp is indexed only without a doc values skipper
        assert!(m.lookup("@timestamp").unwrap().index);
        // text defaults to docs, or to positions with index_phrases (which
        // the mapping then shows no index_options for); index_prefixes
        // takes the field's options
        let m = columnar(json!({"properties": {
            "a": {"type": "text", "index_prefixes": {}},
            "b": {"type": "text", "index_phrases": true}
        }}))
        .unwrap();
        let opts = |f: &str| match &m.lookup(f).unwrap().kind {
            LeafKind::Text { index_options, .. } => *index_options,
            _ => unreachable!(),
        };
        assert_eq!((opts("a"), opts("b")), (IndexOptionsParam::Docs, IndexOptionsParam::Positions));
        assert_eq!(
            src(&m),
            r#"{"_doc":{"properties":{"a":{"type":"text","index_prefixes":{"min_chars":2,"max_chars":5}},"b":{"type":"text","index_phrases":true}}}}"#
        );
        // outside a columnar index the sub-parameters are refused
        let e = Mapping::parse(&json!({"properties": {"k": {"type": "keyword", "nullability": false}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: parameter [nullability] can only be used in columnar index modes");
        let fails = |v: Value| columnar(v).unwrap_err();
        let reason = |v: Value| fails(v).reason;
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "keyword", "store": true}}})),
            "Failed to parse mapping: [store] cannot be enabled on field [k] in [columnar] index mode"
        );
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "keyword", "copy_to": "x"}}})),
            "Failed to parse mapping: [copy_to] is not allowed on field [k] in [columnar] index mode"
        );
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "keyword", "synthetic_source_keep": "arrays"}}})),
            "Failed to parse mapping: parameter [synthetic_source_keep] is not allowed on field [k] in index using [columnar] index mode"
        );
        assert_eq!(
            reason(json!({"properties": {"o": {"properties": {}, "store_array_source": true}}})),
            "Failed to parse mapping: parameter [store_array_source] is not allowed on object [o] in index using [columnar] index mode"
        );
        assert_eq!(reason(json!({"subobjects": true})), "Failed to parse mapping: subobjects [true] is not supported in columnar mode");
        assert_eq!(
            reason(json!({"properties": {"o": {"dynamic": "runtime", "properties": {}}}})),
            "Failed to parse mapping: dynamic [runtime] is not supported in strict columnar mode"
        );
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "keyword", "multi_value": false, "doc_values": {"nullability": false}}}})),
            "Failed to parse mapping: parameters [multi_value], [nullability] and [on_failure] cannot be set both at top level and inside [doc_values]"
        );
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "keyword", "doc_values": {}, "multi_value": false}}})),
            "Failed to parse mapping: parameter [multi_value] cannot be set at top level when [doc_values] is an object"
        );
        assert_eq!(
            reason(json!({"properties": {"k": {"type": "keyword", "doc_values": false, "multi_value": false}}})),
            "Failed to parse mapping: parameters [multi_value], [nullability], and [on_failure] cannot be set when [doc_values] is disabled"
        );
        // a range field's doc_values is a plain boolean: no sub-parameters
        assert_eq!(
            reason(json!({"properties": {"r": {"type": "long_range", "multi_value": false}}})),
            "Failed to parse mapping: unknown parameter [multi_value] on mapper [r] of type [long_range]"
        );
        assert_eq!(
            reason(json!({"properties": {"r": {"type": "ip_range", "doc_values": {"multi_value": false}}}})),
            "Failed to parse mapping: Failed to parse value [{multi_value=false}] as only [true] or [false] are allowed."
        );
        let m = columnar(json!({"properties": {"r": {"type": "date_range"}, "s": {"type": "scaled_float", "scaling_factor": 10}}})).unwrap();
        assert!(m.lookup("r").unwrap().index);
        assert!(!m.lookup("s").unwrap().index);
        // build failures: the root may not be disabled, nor runtime fields mapped
        let e = fails(json!({"enabled": false}));
        assert_eq!((e.error_type, e.cause_type), ("mapper_parsing_exception", ""));
        assert_eq!(e.reason, ROOT_DISABLED_IN_COLUMNAR);
        let e = fails(json!({"runtime": {"r": {"type": "keyword"}}}));
        assert_eq!(e.reason, "mapping-level runtime fields are not allowed in index using [columnar] index mode");
        // pass-through objects flatten into prefix_properties (no priority:
        // -1, duplicates allowed); each field below a pass-through prefix
        // answers to its path below it, the highest priority winning, a
        // concrete field of that name over them all
        let m = columnar(json!({"prefix_properties": {"q": {"passthrough": 3}}, "properties": {
            "z": {"type": "keyword"}, "q.k": {"type": "long"},
            "o": {"type": "passthrough", "priority": 10, "properties": {"k": {"type": "keyword", "fields": {"r": {"type": "keyword"}}}, "z": {"type": "long"}, "s": {"properties": {"x": {"type": "long"}}}}},
            "p": {"type": "passthrough", "priority": 5, "properties": {"k": {"type": "long"}, "only": {"type": "keyword"}}},
            "n": {"type": "passthrough", "properties": {"w": {"type": "keyword"}}}
        }}))
        .unwrap();
        assert_eq!(
            src(&m),
            r#"{"_doc":{"prefix_properties":{"n":{"passthrough":-1},"o":{"passthrough":10},"p":{"passthrough":5},"q":{"passthrough":3}},"properties":{"n.w":{"type":"keyword"},"o.k":{"type":"keyword","fields":{"r":{"type":"keyword"}}},"o.s.x":{"type":"long"},"o.z":{"type":"long"},"p.k":{"type":"long"},"p.only":{"type":"keyword"},"q.k":{"type":"long"},"z":{"type":"keyword"}}}}"#
        );
        let aliases: Vec<(String, String)> = m.passthrough_aliases().into_iter().map(|(a, f)| (a, f.full_path.clone())).collect();
        let expected: Vec<(String, String)> =
            [("k", "o.k"), ("k.r", "o.k.r"), ("only", "p.only"), ("s.x", "o.s.x"), ("w", "n.w")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(aliases, expected);
        assert!(columnar(json!({"properties": {"o": {"type": "passthrough", "priority": 1}, "p": {"type": "passthrough", "priority": 1}}})).is_ok());
        // a single level of nesting (a mapping update's merge lets a
        // deeper one through)
        assert!(columnar(json!({"properties": {"n": {"type": "nested", "properties": {"s": {"type": "sparse_vector"}}}}})).is_ok());
        let e = fails(json!({"properties": {"n": {"type": "nested", "properties": {"o": {"properties": {"m": {"type": "nested"}}}}}}}));
        assert_eq!((e.error_type, e.cause_type), ("mapper_parsing_exception", "illegal_argument_exception"));
        assert_eq!(
            e.reason,
            "Failed to parse mapping: nested object [n.o.m] is nested inside another nested object, but columnar index modes support only a single level of nesting"
        );
        // a flattened object's own dynamic and enabled go to the root's
        // prefix_properties, a disabled object's fields are dropped
        let m = columnar(json!({"dynamic": "true", "prefix_properties": {"x": {"dynamic": "STRICT"}}, "properties": {
            "o": {"dynamic": false, "properties": {"k": {"type": "keyword"}, "s": {"dynamic": "strict", "properties": {"c": {"type": "keyword"}}}}},
            "d": {"enabled": false, "properties": {"k": {"type": "keyword"}}}
        }}))
        .unwrap();
        assert_eq!(
            src(&m),
            r#"{"_doc":{"dynamic":"true","prefix_properties":{"d":{"enabled":false},"o":{"dynamic":"false"},"o.s":{"dynamic":"strict"},"x":{"dynamic":"strict"}},"properties":{"o.k":{"type":"keyword"},"o.s.c":{"type":"keyword"}}}}"#
        );
        assert!(m.lookup("d.k").is_none());
        assert!(m.can_retain_unmapped_fields());
        for (path, d) in [
            ("o.z", Dynamic::False),
            ("o.s.z", Dynamic::Strict),
            ("o.sz", Dynamic::False),
            ("d.k", Dynamic::False),
            ("x", Dynamic::Strict),
            ("xy", Dynamic::True),
            ("z", Dynamic::True),
        ] {
            assert_eq!(m.resolve_dynamic(path, Dynamic::True), d, "{path}");
        }
        assert_eq!(
            reason(json!({"prefix_properties": {"o": {"dynamic": "runtime"}}})),
            "Failed to parse mapping: [prefix_properties.o.dynamic] does not support [runtime]"
        );
        assert_eq!(
            reason(json!({"prefix_properties": {"o": {"dynamic": true}}})),
            "Failed to parse mapping: [prefix_properties.o.dynamic] must be a string value"
        );
        assert_eq!(reason(json!({"prefix_properties": []})), "Failed to parse mapping: [prefix_properties] must be an object");
        // a text field keeps its values in a payload, its terms without
        // positions; outside the columnar modes doc values are asked for
        let m = columnar(json!({"properties": {"t": {"type": "text"}, "u": {"type": "text", "index_options": "positions"}}})).unwrap();
        let t = m.lookup("t").unwrap();
        assert!(t.doc_values && t.columnar_text());
        assert!(matches!(t.kind, LeafKind::Text { index_options: IndexOptionsParam::Docs, .. }));
        assert!(matches!(m.lookup("u").unwrap().kind, LeafKind::Text { index_options: IndexOptionsParam::Positions, .. }));
        let m = Mapping::parse(&json!({"properties": {"t": {"type": "text", "doc_values": true}, "u": {"type": "text"}}})).unwrap();
        assert!(m.lookup("t").unwrap().doc_values && !m.lookup("t").unwrap().columnar_text());
        assert!(!m.lookup("u").unwrap().doc_values);
        // a field without doc values cannot rebuild its source
        let m = columnar(json!({"properties": {"n": {"type": "long", "doc_values": false}}})).unwrap();
        assert_eq!(m.first_field_not_reconstructable().as_deref(), Some("n"));
        // binary keeps doc values there (a ColumNAR payload unless
        // single-valued), and outside only under a synthetic source
        let m = columnar(json!({"properties": {"b": {"type": "binary"}, "s": {"type": "binary", "multi_value": false}}})).unwrap();
        assert_eq!((m.lookup("b").unwrap().columnar_binary(), m.lookup("s").unwrap().columnar_binary()), (Some(false), Some(true)));
        let mut m = Mapping::parse(&json!({"properties": {"b": {"type": "binary"}, "c": {"type": "binary", "doc_values": false}}})).unwrap();
        assert!(!m.lookup("b").unwrap().doc_values);
        m.source.mode = SourceMode::Synthetic;
        m.apply_index_defaults();
        assert!(m.lookup("b").unwrap().doc_values && !m.lookup("c").unwrap().doc_values);
        // the types whose synthetic source is the fallback are refused as
        // the mapping is built
        for ty in ["completion", "rank_feature", "rank_features", "search_as_you_type"] {
            let m = columnar(json!({"properties": {"f": {"type": ty}}})).unwrap();
            assert_eq!(m.first_field_not_reconstructable().as_deref(), Some("f"), "{ty}");
        }
    }

    #[test]
    fn field_aliases_parse_validate_and_serialize() {
        let parse = |props: Value| Mapping::parse(&json!({"properties": props}));
        let e = parse(json!({"a": {"type": "alias"}})).unwrap_err();
        assert!(e.reason.ends_with("The [path] property must be specified for field [a]."), "{}", e.reason);
        let e = parse(json!({"a": {"type": "alias", "path": "k", "boost": 2}})).unwrap_err();
        assert!(e.reason.ends_with("Mapping definition for [a] has unsupported parameters:  [boost : 2]"), "{}", e.reason);
        let check = |props: Value| parse(props).unwrap().field_alias_error(&|n| n == "rt");
        assert_eq!(
            check(json!({"a": {"type": "alias", "path": "a"}})).unwrap().1,
            "Invalid [path] value [a] for field alias [a]: an alias cannot refer to itself."
        );
        assert_eq!(
            check(json!({"a": {"type": "alias", "path": "nope"}})).unwrap().1,
            "Invalid [path] value [nope] for field alias [a]: an alias must refer to an existing field in the mappings."
        );
        assert_eq!(
            check(json!({"k": {"type": "keyword"}, "a": {"type": "alias", "path": "k"}, "b": {"type": "alias", "path": "a"}})).unwrap().1,
            "Invalid [path] value [a] for field alias [b]: an alias cannot refer to another alias."
        );
        assert_eq!(
            check(json!({"k": {"type": "keyword"}, "n": {"type": "nested", "properties": {"a": {"type": "alias", "path": "k"}}}})),
            Some((
                "illegal_argument_exception",
                "Invalid [path] value [k] for field alias [n.a]: an alias must have the same nested scope as its target. \
                 The alias's nested scope is [n], but the target is not nested."
                    .to_string()
            ))
        );
        // a multi-field, a metadata field, a key of a flattened field (also
        // through an alias) and a runtime field are fields to point at
        let props = json!({
            "k": {"type": "keyword", "fields": {"t": {"type": "text"}}}, "a": {"type": "alias", "path": "k.t"},
            "f": {"type": "flattened"}, "fa": {"type": "alias", "path": "f"}, "ida": {"type": "alias", "path": "_id"},
            "ka": {"type": "alias", "path": "fa.x"}, "ra": {"type": "alias", "path": "rt"}
        });
        assert_eq!(check(props.clone()), None);
        let m = parse(props).unwrap();
        let paths: Vec<(String, String)> = m.field_type_alias_paths().into_iter().collect();
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(paths, [pair("a", "k.t"), pair("fa", "f"), pair("ida", "_id")]);
        assert_eq!(m.flattened_child("fa.x").map(|(root, key)| (root.full_path.as_str(), key)), Some(("f", "x")));
        assert_eq!(m.total_fields_count(), 8);
        let source = crate::mapping_source::mapping_source(&m);
        assert_eq!(source["_doc"]["properties"]["a"], json!({"type": "alias", "path": "k.t"}));
        // a field and an alias of one name, as one mapping builds them
        let e = parse(json!({"o": {"properties": {"x": {"type": "keyword"}}}, "o.x": {"type": "alias", "path": "o"}})).unwrap_err();
        assert!(e.reason.ends_with("mapper [o.x] cannot be changed from type [keyword] to [Builder]"), "{}", e.reason);
    }
}
