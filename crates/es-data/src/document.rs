// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (parse: throwIndexingWithScriptParam;
//     executeScript), DocumentParser.java (executeIndexTimeScripts), {Number,Keyword,Date,Boolean,Ip,
//     GeoPoint}FieldMapper.java (indexScriptValues); GeoPointFieldMapper.java (index: the multi-fields
//     parse the point's geohash, GeoHashMultiFieldParser)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (parseCreateField, SearchAsYouTypeAnalyzer, TrailingShingleTokenFilter)
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentParser.java (parseObject, parseObjectDynamic, parseArray and the
//     withinLeafObject paths below subobjects false; shouldFlattenObject)
//   server/src/main/java/org/elasticsearch/index/mapper/DotExpandingXContentParser.java (no expansion within leaf objects)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/{RankFeatureFieldMapper,
//     RankFeaturesFieldMapper}.java (parseCreateField, parse)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (parseCreateField: DOCS-only tokens without norms, _field_names)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesIdFieldMapper.java (postParse,
//     addSyntheticIdFieldsToNestedDocs)
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesRoutingHashFieldMapper.java (postParse)
//   server/src/main/java/org/elasticsearch/index/mapper/SliceIdFieldMapper.java (preParse, postParse,
//     nestedIdentityTerm)
//   server/src/main/java/org/elasticsearch/index/mapper/SliceKeyFieldMapper.java (postParse)
//   server/src/main/java/org/elasticsearch/index/mapper/TsidExtractingIdFieldMapper.java (createField,
//     documentDescription)
//   server/src/main/java/org/elasticsearch/index/mapper/DataStreamTimestampFieldMapper.java (postParse,
//     storeTimestampValueForReuse, validateTimestampValue)
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentParserContext.java (routing(): none in a
//     time_series index)
//   server/src/main/java/org/elasticsearch/index/mapper/ParsedDocument.java (deleteTombstone with a
//     synthetic id)
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentParser.java
//   server/src/main/java/org/elasticsearch/index/mapper/DotExpandingXContentParser.java (expandDots, doExpandDots)
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentParserContext.java (ignored fields, _field_names,
//   dynamic mappers: addDynamicMapper, getDynamicMapper; createNestedContext, addDoc's nested docs limit)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedPathFieldMapper.java (field)
//   server/src/main/java/org/elasticsearch/index/mapper/DynamicFieldsBuilder.java (newDynamicStringField:
//     a keyword below a pass-through object that contains dimensions, as
//     DocumentParserContext.createDynamicMapperBuilderContext tells)
//   (DocumentParserContext.java also: findDynamicTemplate, getDynamicTemplateParams,
//   createDynamicFieldBudget, fieldBudgetExhausted;
//   DocumentParser.java: parseArrayDynamic, parseObjectDynamic, parseDynamicValue, failIfMatchesRoutingPath,
//   getLeafMapper: a runtime field's NoOpFieldMapper; DocumentParserContext.addDynamicRuntimeField;
//   FallbackPostMapper.java: capture and captureScope for Reason.DYNAMIC_RUNTIME)
//   server/src/main/java/org/elasticsearch/index/mapper/NewFieldsBudget.java (Limited, Throwing)
//   server/src/main/java/org/elasticsearch/index/mapper/RootObjectMapper.java (the root's full path)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingParserContext.java (checkObjectDepthLimit)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (remainingFieldsUntilLimit)
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentParser.java (throwOnCopyToOnFieldAlias)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (parse, multi-fields, error wrapping)
//   server/src/main/java/org/elasticsearch/index/mapper/KeywordFieldMapper.java (parseCreateField, indexValue)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java (parseCreateField; buildPrefixInfo,
//     buildPhraseInfo, PrefixWrappedAnalyzer, PhraseWrappedAnalyzer: the index_prefixes and index_phrases sub-fields)
//   server/src/main/java/org/elasticsearch/index/mapper/NumberFieldMapper.java (value, addIntFields, addLongFields,
//   FLOAT and DOUBLE parse and addFields)
//   server/src/main/java/org/elasticsearch/index/mapper/DateFieldMapper.java (parseCreateField, indexValue)
//   (copy_to: DocumentParser.parseCopyFields and its checks, DocumentParserContext.createCopyToContext,
//   markFieldAsCopyTo, isCopyToDestinationField; FallbackPostMapper's COPY_TO_DESTINATION)
//   server/src/main/java/org/elasticsearch/index/mapper/BooleanFieldMapper.java (parseCreateField, indexValue)
//   server/src/main/java/org/elasticsearch/index/mapper/IpFieldMapper.java (parseCreateField, indexValue)
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryFieldMapper.java (parseCreateField, CustomBinaryDocValuesField)
//   server/src/main/java/org/elasticsearch/index/mapper/flattened/FlattenedFieldParser.java (parse, parseObject,
//     parseFieldValue, addField, addNull: mapped sub-fields), FlattenedFieldMapper.java (parseCreateField)
//   server/src/main/java/org/elasticsearch/index/mapper/flattened/FlattenedFieldParser.java (addField and addNull:
//     binary doc values, keyed slots, the offsets of preserve_leaf_arrays), FlattenedFieldArrayContext.java
//     (addToLuceneDocument, encodeKeyedOffsetsArray)
//   server/src/main/java/org/elasticsearch/index/mapper/MultiValuedBinaryDocValuesField.java
//     (KeyedArrayOrderInlineNull.recordValue, recordNull, getOrCreate)
//   server/src/main/java/org/elasticsearch/index/mapper/FallbackPostMapper.java (parseField)
//   server/src/main/java/org/elasticsearch/index/mapper/CompletionFieldMapper.java (MultiFieldParser:
//     a completion multi-field reads CompletionInputMetadata.toMap)
//   server/src/main/java/org/elasticsearch/index/mapper/RangeFieldMapper.java (parseCreateField, parseRange,
//     BinaryRangesDocValuesField), RangeType.java (parseFrom, parseTo, createFields)
//   (NumberFieldMapper.java also: HALF_FLOAT parse, validateFiniteValue and addFields)
//   server/src/main/java/org/elasticsearch/index/mapper/IndexType.java (skippers; the mappers' standard-mode rule)
//   server/src/main/java/org/elasticsearch/index/mapper/ProvidedIdFieldMapper.java, SourceFieldMapper.java,
//   VersionFieldMapper.java, SeqNoFieldMapper.java, IgnoredFieldMapper.java, FieldNamesFieldMapper.java,
//   RoutingFieldMapper.java
//   server/src/main/java/org/elasticsearch/index/mapper/Mapping.java (findMetadataOrRootMapper), MetadataFieldMapper.java
//     (parseCreateField), DocCountFieldMapper.java (parseCreateField)
//   server/src/main/java/org/elasticsearch/index/mapper/ParsedDocument.java (deleteTombstone, noopTombstone)
//   server/src/main/java/org/elasticsearch/index/similarity/NonZeroNormSimilarity.java
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/support/AbstractXContentParser.java (coercion)
//   server/src/main/java/org/elasticsearch/index/mapper/{GeoPointFieldMapper,AbstractPointGeometryFieldMapper,
//   AbstractGeometryFieldMapper}.java (geo_point: PointParser.parse, parseAndConsumeFromObject, index;
//     GeoPointParser's copy of a malformed value, onMalformedValue), XContentDataHelper.java (encodeXContentBuilder)
//   libs/core/src/main/java/org/elasticsearch/core/Booleans.java
//   server/src/main/java/org/elasticsearch/index/mapper/SourceFieldMapper.java (removeSyntheticVectorFields)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DenseVectorFieldMapper.java (parse,
//     getKnnVectorsFormatForField)
//   server/src/main/java/org/elasticsearch/index/codec/PerFieldFormatSupplier.java (getDefaultKnnVectorsFormat)
//   server/src/main/java/org/elasticsearch/index/mapper/FallbackPostMapper.java (resolvePrecaptureReason, parseField,
//     capture, captureParent, captureScope), IgnoredSourceFieldMapper.java (NameValue.fromContext, postParse),
//     SourceFieldMapper.java (preParse: the stored, filtered or absent source and the recovery source)
//   synthetic_source_keep: arrays: FallbackPostMapper.java (FieldContext.forField, forArrayElements),
//     DocumentParser.java (parseArray, parseArrayElements, parseObject: the immediate parent; parseObjectOrNested),
//     DocumentParserContext.java (maybeCloneForArray, inArrayScope, createNestedContext, getOffSetContext,
//     processArrayOffsets), FieldArrayContext.java (shouldRecordOffsets, addToLuceneDocument,
//     storeArrayInIgnoredSource, oversizedOffsetsMessage), and the record calls of the keyword, number, date,
//     ip and boolean mappers' parseCreateField
//   malformed values under synthetic source: FallbackPostMapper.java (captureMalformed),
//     IgnoreMalformedStoredValues.java (storeMalformedValueForSyntheticSource, saveToBinaryDocValues),
//     MultiValuedBinaryDocValuesField.java (SeparateCount.addToDoc and binaryValue, ValueOrdering)
//   the failure column: OnFailureStoredValues.java, FallbackPostMapper.java (route: MALFORMED to ON_FAILURE),
//     DocumentParserContext.java (enforceSingleValue)
//   server/src/main/java/org/elasticsearch/index/mapper/ProvidedIdFieldMapper.java (Mode.COLUMNAR: columnarIdField)
//   server/src/main/java/org/elasticsearch/index/mapper/ColumnarBinaryDocValuesField.java (payload slots, typeWhenValueless)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (parse: enforceSingleValue, markRequiredSatisfied)
//   server/src/main/java/org/elasticsearch/index/mapper/KeywordFieldMapper.java (diskFormat, the columnar arms of parseCreateField)
//   server/src/main/java/org/elasticsearch/index/mapper/MultiValuedBinaryDocValuesField.java (ArrayOrderInlineNull.recordValue,
//     recordNull, recordSingleValue)
//   _ignored_source in doc values and the columnar_stored source: IgnoredSourceFieldMapper.java (ignoredSourceFormat,
//     DOC_VALUES_IGNORED_SOURCE.writeIgnoredFields), MultiValuedBinaryDocValuesField.java (addIgnoredSourceValues),
//     SourceFieldMapper.java (postParse, encodeColumnarSource, isRedundantInColumnarStoredSource),
//     ColumnarSourceWriter.java (write, blobSourceFilter)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (parse: FeatureField per
//     feature, the duplicate keeping its largest weight, _field_names)
//
// Turns one JSON document into the Lucene fields ES indexes for it, in ES's
// order, which fixes the field numbers of a new segment:
//   preParse of the metadata mappers (sorted by name): _id, _routing (when
//     the request is routed), _source, _version
//   the document's fields in JSON order (multi-fields after their parent,
//     sorted by full path; _field_names entries right after their field)
//   the array offsets of synthetic_source_keep: arrays fields (field_array)
//   postParse: _ignored, then _seq_no and _primary_term
// Each value becomes the same Lucene fields its ES mapper creates
// (KeywordField = postings + SORTED_SET; LongField / IntField / FloatField /
// DoubleField = point + SORTED_NUMERIC; boolean = "T"/"F" term +
// SORTED_NUMERIC 0/1; text = the tokens of its index analyzer, with norms). The
// version, sequence number and primary term are the values InternalEngine
// assigns before indexing.
//
// Dynamic mapping (dynamic: true): a value at a path the mapping does not
// hold gets a mapper from its JSON token (DynamicFieldsBuilder.Concrete),
// objects get object mappers. The first mapper created for a path parses
// every later value at that path in the same document. The new mappers
// come back as the document's dynamic update, which the caller merges into
// the mapping before indexing the document again. A dynamic template (the
// one the request names for the path, else the first that matches the
// value's type, name and path) supplies the mapping instead: for a value,
// an object, or an array whose template's mapper takes arrays whole.
// Under dynamic runtime a value creates a script-less runtime field of its
// type instead (the update's runtime fields), kept for synthetic source in
// _ignored_source; an unmapped object is not mapped. A long float array
// creates a dense_vector field of its length (not in the vectordb modes,
// which fail with feature_not_supported). So does a vector value for an indexed dense_vector field (index: true) whose format
// is not ported (the quantized index types); a `flat` or `hnsw` one indexes
// it into the field's vectors, an unindexed one stores it as a binary doc
// value (vector_value).
//
// When the mapping has dense_vector fields, the stored _source is the
// document re-written through the JSON generator without their values
// (SourceFieldMapper.removeSyntheticVectorFields): fetching puts them back
// from the index. The translog keeps the source as sent.
//
// JVM artifact not carried over: the streaming XContentParser cursor and the
// per-document context objects; the document is walked as a tree that keeps
// each token's location for error messages.

use core_codec_lucene::indexing_chain::{
    compute_norm, DocField, DocValue, IndexOptions, InvertState, InvertToken, InvertValue, KnnVector, TermVectorOptions,
    VectorSchema,
};
use core_codec_lucene::segment_writer::{
    double_to_sortable_long, float_to_sortable_int, int_to_sortable_bytes, long_to_sortable_bytes, StoredW,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::date::DateParseError;
use crate::field_array::{OffsetKey, Offsets};
use crate::ignored_source::{self, NameValue};
use crate::json::{self, JVal, Node};
use crate::mapping::dense_vector::{DenseVector, ElementType, IndexType};
use crate::mapping::dynamic_template::{self, DynamicTemplate, XContentFieldType};
use crate::mapping::{
    Dynamic, DynamicUpdate, FieldMapping, FloatType, IndexOptionsParam, LeafKind, Mapper, Mapping, NumberType,
    ObjectMapping, SourceKeepMode, SourceMode, MAX_TERM_LENGTH,
};
use crate::{vector_value, xcontent_data};

/// Lucene Analyzer.getOffsetGap default
/// NestedPathFieldMapper.NAME (indices created on or after 8.0)
pub const NESTED_PATH: &str = "_nested_path";
/// DataStreamTimestampFieldMapper.DEFAULT_PATH
pub const TIMESTAMP_FIELD: &str = "@timestamp";
/// TimeSeriesIdFieldMapper.NAME
pub const TSID_FIELD: &str = "_tsid";
/// TimeSeriesRoutingHashFieldMapper.NAME
pub const TS_ROUTING_HASH_FIELD: &str = "_ts_routing_hash";
/// AbstractXContentParser.MAX_NUMERIC_STRING_LENGTH
const MAX_NUMERIC_STRING_LENGTH: usize = 1000;
/// MapperService.INDEX_MAPPING_DEPTH_LIMIT_SETTING default
const DEPTH_LIMIT: usize = 20;
/// DenseVectorFieldMapper.MIN_DIMS_FOR_DYNAMIC_FLOAT_MAPPING,
/// MIN_DIMS_FOR_DYNAMIC_FLOAT_MAPPING_VECTORDB and MAX_DIMS_COUNT
const DENSE_VECTOR_MIN_DIMS: usize = 128;
const DENSE_VECTOR_MIN_DIMS_VECTORDB: usize = 32;
const DENSE_VECTOR_MAX_DIMS: usize = 4096;

/// Values InternalEngine writes into the metadata fields.
#[derive(Clone, Copy, Debug)]
pub struct SeqNos {
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
}

/// An ES exception: type (snake_case, as rendered in responses), reason and cause.
#[derive(Clone, Debug, PartialEq)]
pub struct DocError {
    pub error_type: String,
    pub reason: String,
    pub caused_by: Option<Box<DocError>>,
    /// a JDK exception whose type name an ES exception shares (such as
    /// java.text.ParseException beside ElasticsearchParseException): a
    /// root cause only when no ES exception wraps it
    pub java: bool,
    /// a ParsingException's line and column (rendered as `line` and `col`)
    pub parse_location: Option<(usize, usize)>,
    /// an ElasticsearchException's metadata, as EsException carries it (a
    /// failure of an action a parse ran, such as an index not found)
    pub metadata: Vec<(String, Vec<String>)>,
}

impl DocError {
    pub(crate) fn new(error_type: &str, reason: impl Into<String>) -> Self {
        DocError { error_type: error_type.to_string(), reason: reason.into(), caused_by: None, java: false, parse_location: None, metadata: Vec::new() }
    }
    /// A ParsingException at a token.
    pub(crate) fn parsing_at(node: &Node, reason: impl Into<String>) -> Self {
        DocError { parse_location: Some((node.line, node.column)), ..Self::new("parsing_exception", reason) }
    }
    /// An IllegalArgumentException (Java's, rendered as one).
    pub fn iae(reason: impl Into<String>) -> Self {
        Self::new("illegal_argument_exception", reason)
    }
    fn parsing(location: &str, reason: impl Into<String>) -> Self {
        Self::new("document_parsing_exception", format!("[{location}] {}", reason.into()))
    }
}

/// The similarity's norm as ES computes it: Lucene's computeNorm wrapped in
/// NonZeroNormSimilarity (0 is reserved for "field absent" and becomes 1),
/// for an index whose fields all have the default similarity.
pub fn es_norm(field: &str, index_options: IndexOptions, state: &InvertState) -> i64 {
    similarity_norm(None, field, index_options, state)
}

/// The same with the index's per-field similarity (Mapping::similarity;
/// None: the default BM25 for every field): the field's similarity's
/// computeNorm (SimilarityService.similarity, each field's similarity in
/// NonZeroNormSimilarity).
pub fn similarity_norm(
    similarity: Option<&core_codec_lucene::search::PerFieldSimilarity>,
    field: &str,
    index_options: IndexOptions,
    state: &InvertState,
) -> i64 {
    let norm = match similarity {
        Some(s) => s.get(field).compute_norm(index_options, state),
        None => compute_norm(index_options, state),
    };
    match norm {
        0 => 1,
        n => n,
    }
}

/// A parsed document: its Lucene fields, and the mapping update parsing it
/// requires (DocumentParser.createDynamicUpdate) when it introduced fields.
/// A document with an update is indexed only after the update is merged
/// into the mapping and the document is parsed again.
#[derive(Debug)]
pub struct ParsedDocument {
    /// the root document's fields
    pub fields: Vec<DocField>,
    /// the Lucene documents of its nested objects in shard index order
    /// (DocumentParser.shardIndexOrder: each before its parent); the block
    /// is these, then the root document
    pub nested: Vec<Vec<DocField>>,
    pub dynamic_update: Option<DynamicUpdate>,
    /// the document's _id: the request's, or the one a time_series index
    /// derives from the document (TsidExtractingIdFieldMapper.createField)
    pub id: String,
    /// IdFieldMapper.documentDescription(ParsedDocument): how a version
    /// conflict names the document
    pub description: String,
}

impl ParsedDocument {
    /// The block of Lucene documents IndexWriter.addDocuments takes: the
    /// nested documents, then the root.
    pub fn into_block(self) -> Vec<Vec<DocField>> {
        let mut docs = self.nested;
        docs.push(self.fields);
        docs
    }
}

/// The per-Lucene-document state of a document whose parsing a nested
/// object interrupted (DocumentParserContext.switchDoc keeps the parent
/// as LuceneDocument.getParent).
struct DocFrame {
    fields: Vec<DocField>,
    binary_dv: Vec<BinaryDv>,
    vectors: HashSet<String>,
    // FieldArrayContext.offsetsPerDoc and NameValue.doc: the offsets and
    // ignored values of each document go to that document
    offsets: Vec<OffsetsEntry>,
    flattened_offsets: Vec<(String, std::collections::BTreeMap<String, Offsets>)>,
    ignored_source: Vec<NameValue>,
    satisfied: HashSet<String>,
}

/// A binary doc values field gathering the values of a document: the
/// binary mapper's CustomBinaryDocValuesField (`count_slot` None: values
/// sorted and unique, with their count), or a
/// MultiValuedBinaryDocValuesField.SeparateCount (values sorted,
/// duplicates kept) whose count is the numeric doc value of the field at
/// `count_slot`.
/// MultiValuedBinaryDocValuesField.ValueOrdering.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ValueOrdering {
    /// a TreeSet: sorted, each value once
    SortedUnique,
    /// duplicates kept, sorted when encoded
    Sorted,
    /// duplicates kept, in arrival order
    Unsorted,
}

struct BinaryDv {
    slot: usize,
    count_slot: Option<usize>,
    values: Vec<Vec<u8>>,
    /// how a SeparateCount field orders its values
    ordering: ValueOrdering,
    /// RangeFieldMapper.BinaryRangesDocValuesField: the ranges of a range
    /// field (`values` unused)
    ranges: Option<(crate::range::RangeType, Vec<crate::range::Range>)>,
    /// ColumnarBinaryDocValuesField: the slots of a keyword field's
    /// payload (`values` unused)
    payload: Option<ColumnarPayload>,
    /// MultiValuedBinaryDocValuesField.KeyedArrayOrderInlineNull: a
    /// flattened field's keyed slots in document order (`key\0value`, or
    /// `key\0` and true for a null), counted in `count_slot`
    keyed: Option<Vec<(Vec<u8>, bool)>>,
}

/// ColumnarBinaryDocValuesField's slots in arrival order (a null None),
/// and typeWhenValueless: the index options and omit-norms flag the field
/// states when the document gave it no value (an indexed field only).
struct ColumnarPayload {
    slots: Vec<Option<Vec<u8>>>,
    valueless: Option<(IndexOptions, bool)>,
    /// MultiValuedBinaryDocValuesField.ArrayOrderInlineNull instead: the
    /// slot of its `.counts` NumericDocValuesField (with a skip index),
    /// always added; the blob's field stays empty, and is dropped, when
    /// every slot is null
    counts_slot: Option<usize>,
}

struct Ctx<'a> {
    /// the request's _id (None: a time_series index derives it)
    id: Option<&'a str>,
    /// DocumentParserContext.routing: the request's routing
    routing: Option<&'a str>,
    mapping: &'a Mapping,
    /// DocumentParserContext.getRoutingFields: the dimension values of a
    /// time_series document (None in other index modes)
    routing_fields: Option<crate::time_series::RoutingPathFields>,
    /// DataStreamTimestampFieldMapper.TIMESTAMP_VALUE_KEY: the data stream
    /// timestamp of the document, once parsed
    timestamp: Option<i64>,
    /// the mapping's dynamic templates, in order
    templates: &'a [DynamicTemplate],
    /// the dynamic templates the request names
    request: &'a RequestTemplates,
    fields: Vec<DocField>,
    /// DocumentParserContext.ignoredFields, in first-seen order
    ignored: Vec<String>,
    dynamic: DynamicMappers,
    /// binary doc values: the slot of each field's doc value in `fields`
    /// and the values gathered for it
    binary_dv: Vec<BinaryDv>,
    /// the dense_vector fields this document gave a value
    /// (context.doc().getByKey)
    vectors: HashSet<String>,
    /// the index's source is synthetic (MappingLookup.isSourceSynthetic)
    synthetic: bool,
    /// IndexSettings.sourceKeepMode
    keep_default: SourceKeepMode,
    /// DocumentParserContext.recordedSource: the value being parsed is
    /// kept in _ignored_source already, nothing below it is captured again
    recorded: bool,
    /// DocumentParserContext.isImmediateParentAnArray: the value being
    /// parsed is an element of an array (parseArray), not of an object
    /// (parseObject)
    array_parent: bool,
    /// DocumentParserContext.inArrayScope: the value sits in an element of
    /// an array of (non-nested) objects (maybeCloneForArray); a nested
    /// document starts outside it (Scope.NESTED)
    array_scope: bool,
    /// ContentPath.isWithinLeafObject, as DotExpandingXContentParser reads
    /// it: inside an object with subobjects false a dotted field name is
    /// one name (and the rest of a dotted key that reaches such an object
    /// is one name); with the root's subobjects false the parser expands
    /// no dots at all
    no_dots: bool,
    /// FieldArrayContext: the array offsets each field recorded, in the
    /// order the fields first recorded
    offsets: Vec<OffsetsEntry>,
    /// FlattenedFieldArrayContext: the offsets of each flattened field
    /// (preserve_leaf_arrays exact, outside document order) per key
    flattened_offsets: Vec<(String, std::collections::BTreeMap<String, Offsets>)>,
    /// a multi-field is being parsed (FieldType.isWithinMultiField)
    in_multi_field: bool,
    /// DocumentParserContext.ignoredFieldValues, in capture order
    ignored_source: Vec<NameValue>,
    /// the first value this node cannot index yet where Elasticsearch
    /// would (reported once the document parsed without other failures)
    unsupported: Option<String>,
    /// the documents a nested object being parsed sits in, root first
    parents: Vec<DocFrame>,
    /// the finished nested documents, in the order they were completed
    /// (which is shard index order)
    nested_docs: Vec<Vec<DocField>>,
    /// InternalDocumentParserContext.numNestedDocs
    nested_count: u64,
    /// ObjectArrayElementCounter: the objects met in the document's
    /// arrays so far
    array_objects: u64,
    /// the context-enabled completion fields whose documents are not
    /// complete yet
    pending_contexts: Vec<PendingContexts>,
    /// the next pending field's number
    pending_seq: usize,
    /// the paths of the nested documents being parsed, outermost first
    /// (LuceneDocument.getPrefix, less its dot: one per document in
    /// `parents` past the root)
    doc_paths: Vec<String>,
    /// DocumentParserContext.isWithinCopyTo: the value being parsed is a
    /// copy of another field's
    in_copy_to: bool,
    /// DocumentParserContext.copyToFields: the fields this document
    /// copied values to
    copied: HashSet<String>,
    /// FieldTypeLookup.getCopyToDestinationFields, once asked for
    copy_destinations: Option<HashSet<String>>,
    /// DocumentParserContext.singleValuedFields: the multi_value=false
    /// fields that took their one value
    single_valued: HashSet<String>,
    /// LuceneDocument.satisfiedRequiredFields of the document being
    /// parsed (the root, or a nested document): the nullability=false
    /// fields that took a non-null value in it
    satisfied: HashSet<String>,
}

/// The array offsets of one field (FieldArrayContext.offsetsPerDoc) and
/// the kind of its mapper, whose fallback writer rebuilds the array when
/// the offsets are too large to store.
struct OffsetsEntry {
    field: String,
    kind: LeafKind,
    offsets: Offsets,
}

/// The mappers dynamic mapping creates while parsing one document
/// (DocumentParserContext.dynamicMappers and builtDynamicMappers).
struct DynamicMappers {
    date_detection: bool,
    numeric_detection: bool,
    /// in creation order, so parents precede their children
    created: Vec<(String, Rc<Mapper>)>,
    by_path: HashMap<String, usize>,
    /// NewFieldsBudget: fields the mapping can still take
    /// (MappingLookup.remainingFieldsUntilLimit)
    budget: i64,
    /// the index's limit settings: whether the budget drops the fields
    /// beyond it (NewFieldsBudget.dropping) or throws (throwing)
    limits: crate::mapping::FieldLimits,
    /// DocumentParserContext.fieldsAppliedFromTemplates
    from_template: HashSet<String>,
    /// DocumentParserContext.dynamicRuntimeFields: the runtime fields
    /// values under dynamic runtime created, by name in creation order
    runtime: Vec<crate::mapping::runtime::RuntimeField>,
}

impl DynamicMappers {
    fn get(&self, path: &str) -> Option<Rc<Mapper>> {
        self.by_path.get(path).map(|&i| self.created[i].1.clone())
    }

    /// DocumentParserContext.addDynamicMapper: the depth limit for an
    /// object, then the total fields budget (a leaf costs itself and its
    /// multi-fields). None: the budget dropped the mapper.
    fn add(&mut self, path: &str, mapper: Mapper, location: &str) -> Result<Option<Rc<Mapper>>, DocError> {
        let cost = match &mapper {
            Mapper::Object(o) => {
                // MappingParserContext.checkObjectDepthLimit
                if path.matches('.').count() + 2 > DEPTH_LIMIT {
                    return Err(failed_to_parse(
                        location,
                        DocError::new(
                            "mapper_parsing_exception",
                            format!("Limit of mapping depth [{DEPTH_LIMIT}] has been exceeded due to object field [{path}]"),
                        ),
                    ));
                }
                // getTotalFieldsCount: a template's object brings its
                // properties
                1 + o.total_fields_count() as i64
            }
            Mapper::Leaf(f) => f.total_fields_count() as i64,
            // FieldAliasMapper.getTotalFieldsCount
            Mapper::Alias(_) => 1,
        };
        if self.budget < cost {
            if self.limits.ignore_dynamic_beyond_limit {
                return Ok(None);
            }
            return Err(failed_to_parse(
                location,
                DocError::iae(format!("Limit of total fields [{}] has been exceeded", self.limits.total)),
            ));
        }
        self.budget -= cost;
        // then the name, the budget spent: a dynamic name beyond the field
        // name length limit is dropped as the budget drops a mapper
        // (Reason.FIELD_NAME_TOO_LONG)
        let leaf_name = path.rsplit('.').next().unwrap_or(path);
        if self.limits.ignore_dynamic_names_beyond_limit && self.limits.name_too_long(leaf_name) {
            return Ok(None);
        }
        let mapper = Rc::new(mapper);
        self.by_path.insert(path.to_string(), self.created.len());
        self.created.push((path.to_string(), mapper.clone()));
        Ok(Some(mapper))
    }

    /// DocumentParserContext.addDynamicRuntimeField: a new name costs one
    /// field of the budget. false: the dropping budget had none left.
    fn add_runtime(&mut self, field: crate::mapping::runtime::RuntimeField, location: &str) -> Result<bool, DocError> {
        if self.runtime.iter().any(|f| f.name == field.name) {
            return Ok(true);
        }
        if self.budget < 1 {
            if self.limits.ignore_dynamic_beyond_limit {
                return Ok(false);
            }
            return Err(failed_to_parse(
                location,
                DocError::iae(format!("Limit of total fields [{}] has been exceeded", self.limits.total)),
            ));
        }
        self.budget -= 1;
        self.runtime.push(field);
        Ok(true)
    }

    /// DocumentParserContext.fieldBudgetExhausted: not even one more field
    /// fits.
    fn budget_exhausted(&self) -> bool {
        self.budget < 1
    }

    /// DocumentParserContext.addDynamicMapper for a field the mapping
    /// already holds (a dense_vector field's dimension count): no depth
    /// check and no budget, as the field is counted already.
    fn add_update(&mut self, path: &str, mapper: Mapper) {
        match self.by_path.get(path) {
            Some(&i) => self.created[i].1 = Rc::new(mapper),
            None => {
                self.by_path.insert(path.to_string(), self.created.len());
                self.created.push((path.to_string(), Rc::new(mapper)));
            }
        }
    }

    /// DynamicFieldsBuilder.createDynamicFieldFromValue: the type a value
    /// token is matched as, and for a string detected as a date the
    /// dynamic date formatter (its index) that parses it.
    fn value_type(&self, node: &Node) -> Result<(XContentFieldType, Option<usize>), DocError> {
        Ok(match &node.val {
            JVal::Str(s) => {
                let as_long = java_parses_long(s);
                let as_double = java_float_literal(s).is_ok();
                if as_long && self.numeric_detection {
                    (XContentFieldType::Long, None)
                } else if as_double && self.numeric_detection {
                    (XContentFieldType::Double, None)
                } else if !as_long && !as_double && self.date_detection {
                    // pure numbers never become dates (epoch_millis would take them)
                    match detect_date(s)? {
                        Some(i) => (XContentFieldType::Date, Some(i)),
                        None => (XContentFieldType::String, None),
                    }
                } else {
                    (XContentFieldType::String, None)
                }
            }
            JVal::Num { is_int: true, .. } => (XContentFieldType::Long, None),
            JVal::Num { .. } => (XContentFieldType::Double, None),
            JVal::Bool(_) => (XContentFieldType::Boolean, None),
            JVal::Null | JVal::Arr(_) | JVal::Obj(_) => unreachable!("only value tokens get leaf mappers"),
        })
    }
}

/// The Concrete strategy's definition of the mapper a value of a type gets
/// without a template.
fn default_definition(ty: XContentFieldType, date: Option<usize>, strings: crate::mapping::DynamicStrings) -> serde_json::Value {
    use serde_json::json;
    match ty {
        XContentFieldType::Long => json!({"type": "long"}),
        // DynamicFieldsBuilder: float, not double, without a template
        XContentFieldType::Double => json!({"type": "float"}),
        XContentFieldType::Boolean => json!({"type": "boolean"}),
        XContentFieldType::Date => match date {
            // DateFieldMapper.DEFAULT_DATE_TIME_FORMATTER: the default
            // pattern and locale, neither of which is serialized
            None | Some(0) => json!({"type": "date"}),
            // the other dynamic formatter carries Locale.ROOT
            Some(i) => json!({
                "type": "date",
                "format": crate::date::dynamic_formatters()[i].pattern(),
                "locale": ""
            }),
        },
        // strings (objects and binary values never get leaf mappers), by
        // the index's dynamic_strings settings
        _ if !strings.auto_text => json!({"type": "keyword"}),
        _ if !strings.auto_keyword_subfield => json!({"type": "text"}),
        _ => json!({"type": "text", "fields": {"keyword": {"type": "keyword", "ignore_above": 256}}}),
    }
}

/// The dynamic templates an index request names
/// (IndexRequest.getDynamicTemplates, getDynamicTemplateParams): by a
/// field's full path, the template's name, and the values of the template's
/// `{{param}}` placeholders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequestTemplates {
    pub names: HashMap<String, String>,
    pub params: HashMap<String, HashMap<String, String>>,
}

impl RequestTemplates {
    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.params.is_empty()
    }
}

/// A failure of a dynamic template's mapping met while a document is
/// parsed: DocumentParser wraps it ("failed to parse: ..." at the current
/// token); a mapping this port cannot build yet fails as not supported.
fn template_failure(location: &str, e: crate::mapping::MappingError) -> DocError {
    if e.error_type == "feature_not_supported" {
        return DocError::new("feature_not_supported", e.reason);
    }
    let mut chain: Option<DocError> = None;
    for (ty, reason) in e.nested.iter().rev() {
        let mut d = DocError::new(ty, reason.clone());
        d.caused_by = chain.map(Box::new);
        chain = Some(d);
    }
    let reason = e.reason.strip_prefix("Failed to parse mapping: ").unwrap_or(&e.reason).to_string();
    // a failure building the mapping has no cause type of its own
    let ty = if e.cause_type.is_empty() { e.error_type } else { e.cause_type };
    let mut cause = DocError::new(ty, reason);
    cause.caused_by = chain.map(Box::new);
    failed_to_parse(location, cause)
}

impl Ctx<'_> {
    /// DocumentParserContext.addDynamicMapper of a mapper built here: the
    /// builders read the index's mode while they build (the `index`
    /// defaults of a time_series index), which this model applies now. A
    /// mapper the fields budget drops (None) leaves the value being parsed
    /// (`node`, or the made-up object of a dotted key's `rest`) in
    /// _ignored_source (FallbackPostMapper.capture, Reason.FIELD_LIMIT_EXCEEDED,
    /// below the object at `parent`) and its path in _ignored.
    fn add_dynamic(
        &mut self,
        path: &str,
        mut mapper: Mapper,
        location: &str,
        parent: &str,
        node: &Node,
        rest: &[&str],
    ) -> Result<Option<Rc<Mapper>>, DocError> {
        self.mapping.apply_index_default_to(&mut mapper);
        let added = self.dynamic.add(path, mapper, location)?;
        if added.is_none() {
            self.add_ignored_source(path, offset_in(parent), xcontent_data::encode_token(&collapsed(node, rest)));
            self.add_ignored(path);
        }
        Ok(added)
    }

    /// DocumentParser.failIfMatchesRoutingPath: a field `full` of the
    /// object at `parent` in a time_series document the mapping leaves out
    /// (dynamic false, or beyond the fields limit) may not be one the
    /// index routes on. The root object's full path is its name, `_doc`
    /// (RootObjectMapper), so a root field is matched as `_doc.<name>`.
    fn fail_if_matches_routing_path(&self, parent: &str, full: &str, location: &str) -> Result<(), DocError> {
        let Some(ts) = &self.mapping.time_series else {
            return Ok(());
        };
        let path = if parent.is_empty() { format!("_doc.{full}") } else { full.to_string() };
        if !ts.routing_paths.is_empty() && crate::glob::simple_match_any(&ts.routing_paths, &path) {
            return Err(DocError::parsing(
                location,
                format!("All fields matching [routing_path] must be mapped but [{path}] was declared as [dynamic: false]"),
            ));
        }
        Ok(())
    }

    /// DocumentParserContext.findDynamicTemplate, then
    /// DynamicFieldsBuilder.parseDynamicTemplateMapping: the mapper the
    /// template for a value of type `ty` at `full` (named `name`) defines,
    /// if one matches. `date`: the dynamic formatter a date was detected
    /// with, which the date parsers' format and locale default to.
    fn template_mapper(
        &self,
        full: &str,
        name: &str,
        ty: XContentFieldType,
        date: Option<usize>,
        location: &str,
    ) -> Result<Option<Mapper>, DocError> {
        let requested = self.request.names.get(full).map(String::as_str);
        let Some(template) = dynamic_template::find(self.templates, requested, full, name, ty) else {
            return match requested {
                Some(n) => Err(DocError::parsing(
                    location,
                    format!("Can't find dynamic template for dynamic template name [{n}] of field [{full}]"),
                )),
                None => Ok(None),
            };
        };
        // a runtime template is refused when the mapping is parsed
        let dynamic_type = ty.default_mapping_type();
        let mapping_type = template.mapping_type(dynamic_type).map_err(|e| template_failure(location, e))?;
        let no_params = HashMap::new();
        let params = self.request.params.get(full).unwrap_or(&no_params);
        let mut mapping = template.mapping_for_name(name, dynamic_type, params);
        if let Some(i) = date {
            if mapping_type == "date" || mapping_type == "date_nanos" {
                // DateFieldMapper.Builder: the formatter's pattern and
                // locale, unless the mapping gives its own (the first
                // dynamic format is the date default, which a date_nanos
                // field shows; its locale is the default one)
                if !mapping.contains_key("format") {
                    mapping.insert("format".into(), crate::date::dynamic_formatters()[i].pattern().into());
                }
                if i > 0 && !mapping.contains_key("locale") {
                    mapping.insert("locale".into(), "".into());
                }
            }
        }
        crate::mapping::dynamic_template_mapper(full, name, &mapping_type, &mapping, &self.mapping.analysis)
            .map(Some)
            .map_err(|e| template_failure(location, e))
    }

    /// DynamicFieldsBuilder.createDynamicFieldFromValue: the mapper a value
    /// gets, from a template (marked as applied from one) or the Concrete
    /// strategy. Under dynamic runtime the Runtime strategy creates a
    /// script-less runtime field instead (None; Some(false) when the
    /// budget dropped it).
    /// The mapper a value gets dynamically below `parent`; under a
    /// pass-through object that contains dimensions
    /// (DocumentParserContext.createDynamicMapperBuilderContext) a string
    /// without a template is a keyword (newDynamicStringField) and the
    /// field built inherits the dimension.
    fn dynamic_leaf(
        &mut self,
        full: &str,
        name: &str,
        node: &Node,
        location: &str,
        dynamic: Dynamic,
        parent: &ObjectMapping,
    ) -> Result<Result<Mapper, bool>, DocError> {
        let contains_dimensions = parent.passthrough.is_some_and(|pt| pt.dimensions == Some(true));
        let inherit = |mut m: Mapper| {
            if contains_dimensions {
                if let Mapper::Leaf(f) = &mut m {
                    f.inherit_dimension();
                }
            }
            m
        };
        let (ty, date) = self.dynamic.value_type(node)?;
        if let Some(m) = self.template_mapper(full, name, ty, date, location)? {
            self.dynamic.from_template.insert(full.to_string());
            return Ok(Ok(inherit(m)));
        }
        if dynamic == Dynamic::Runtime {
            return self.dynamic.add_runtime(runtime_source_only(full, ty, date), location).map(Err);
        }
        let def = if contains_dimensions && matches!(ty, XContentFieldType::String) {
            serde_json::json!({"type": "keyword"})
        } else {
            default_definition(ty, date, self.mapping.dynamic_strings)
        };
        let mapper = crate::mapping::mapper_from_definition(full, &def, &self.mapping.analysis)
            .unwrap_or_else(|e| panic!("dynamic mapper definition {def} is invalid: {}", e.reason));
        Ok(Ok(inherit(mapper)))
    }
}

/// DynamicFieldsBuilder.Runtime: the script-less runtime field
/// (sourceOnly, reading _source) a value of a type gets: keyword for a
/// string, long, double, boolean, and a date with the dynamic formatter
/// that detected it as its format.
fn runtime_source_only(full: &str, ty: XContentFieldType, date: Option<usize>) -> crate::mapping::runtime::RuntimeField {
    use crate::mapping::runtime::{RuntimeField, RuntimeType};
    let (ty, format) = match ty {
        XContentFieldType::Long => (RuntimeType::Long, None),
        XContentFieldType::Double => (RuntimeType::Double, None),
        XContentFieldType::Boolean => (RuntimeType::Boolean, None),
        XContentFieldType::Date => {
            (RuntimeType::Date, Some(crate::date::dynamic_formatters()[date.unwrap_or(0)].pattern().to_string()))
        }
        _ => (RuntimeType::Keyword, None),
    };
    RuntimeField {
        name: full.to_string(),
        ty,
        meta: None,
        script: None,
        on_script_error: None,
        format,
        locale: None,
        fields_source: None,
        children: Vec::new(),
        lookup: None,
    }
}

/// NoOpFieldMapper.parseCreateField and parseDynamicValue under dynamic
/// runtime: a value at the path of a runtime field is kept in
/// _ignored_source (Reason.DYNAMIC_RUNTIME), an array value by value.
fn capture_runtime_value(ctx: &mut Ctx, full: &str, parent: &str, node: &Node) {
    match &node.val {
        JVal::Arr(items) => {
            for item in items {
                capture_runtime_value(ctx, full, parent, item);
            }
        }
        // an object element is parsed as an object (parse_unmapped)
        JVal::Obj(_) => {}
        _ => ctx.add_ignored_source(full, offset_in(parent), xcontent_data::encode_token(node)),
    }
}

/// An array holding an object, at any depth
fn holds_object(node: &Node) -> bool {
    match &node.val {
        JVal::Obj(_) => true,
        JVal::Arr(items) => items.iter().any(holds_object),
        _ => false,
    }
}

/// parseObjectDynamic under dynamic runtime (FallbackPostMapper.captureScope):
/// the unmapped object (a dotted key's made-up one: `rest` below `node`)
/// kept whole in _ignored_source, then parsed with nothing below it
/// captured again.
fn runtime_scope(
    ctx: &mut Ctx,
    full: &str,
    parent: &str,
    node: &Node,
    rest: &[&str],
    parse: impl FnOnce(&mut Ctx) -> Result<(), DocError>,
) -> Result<(), DocError> {
    if !ctx.can_add_ignored() {
        return parse(ctx);
    }
    ctx.add_ignored_source(full, offset_in(parent), xcontent_data::encode_token(&collapsed(node, rest)));
    ctx.recorded = true;
    let result = parse(ctx);
    ctx.recorded = false;
    result
}

/// DynamicFieldsBuilder: RootObjectMapper.dynamicDateTimeFormatters in
/// order, the first whose parseMillis takes the text (it must convert, so
/// "2020-02-30" stays text) names the new field's format; the index of
/// that formatter.
fn detect_date(text: &str) -> Result<Option<usize>, DocError> {
    for (i, formatter) in crate::date::dynamic_formatters().iter().enumerate() {
        match formatter.parse_millis(text) {
            Ok(_) => return Ok(Some(i)),
            Err(DateParseError::Unsupported(m)) => return Err(DocError::new("feature_not_supported", m)),
            Err(_) => continue,
        }
    }
    Ok(None)
}

/// A date that did not parse, as DateFieldMapper throws it: the exception
/// and its causes.
fn date_error(e: &DateParseError) -> DocError {
    if let DateParseError::Unsupported(m) = e {
        return DocError::new("feature_not_supported", m.clone());
    }
    let mut out: Option<DocError> = None;
    for (ty, reason) in e.chain().into_iter().rev() {
        let mut err = DocError::new(ty, reason);
        err.caused_by = out.map(Box::new);
        out = Some(err);
    }
    out.expect("an exception")
}

/// DocumentParser.wrapInDocumentParsingException for a failure outside a
/// field mapper: "failed to parse: " and the message, at the current token.
pub(crate) fn failed_to_parse(location: &str, cause: DocError) -> DocError {
    let mut e = DocError::parsing(location, format!("failed to parse: {}", cause.reason));
    e.caused_by = Some(Box::new(cause));
    e
}

impl Ctx<'_> {
    /// DocumentParserContext.canAddIgnoredField
    fn can_add_ignored(&self) -> bool {
        // a strictly columnar index keeps no _ignored_source
        self.synthetic && !self.recorded && self.mapping.mode.columnar.is_none()
    }

    /// DocumentParserContext.isCopyToDestinationField: the mapping copies
    /// to the field, or this document did.
    fn is_copy_to_destination(&mut self, name: &str) -> bool {
        if self.copied.contains(name) {
            return true;
        }
        let mapping = self.mapping;
        self.copy_destinations.get_or_insert_with(|| mapping.copy_to_destinations()).contains(name)
    }

    /// DocumentParserContext.addIgnoredField: a value for _ignored_source
    fn add_ignored_source(&mut self, name: &str, parent_offset: usize, value: Vec<u8>) {
        if self.can_add_ignored() {
            self.ignored_source.push(NameValue { name: name.to_string(), parent_offset, value });
        }
    }

    /// A value of `f` ignore_malformed drops (`node`, as the parser stands
    /// on it): named in _ignored, and under synthetic source kept for the
    /// loader (FallbackPostMapper.captureMalformed, Reason.MALFORMED: the
    /// IGNORE_MALFORMED destination, whatever was captured already) in the
    /// SeparateCount binary doc values of `<field>._ignore_malformed`; an
    /// array element takes no offsets slot but is recorded for the
    /// _ignored_source fallback of oversized offsets.
    fn add_malformed(&mut self, f: &FieldMapping, node: &Node) {
        let name = f.full_path.as_str();
        self.add_ignored(name);
        // a strictly columnar index (which keeps no _ignored_source, so no
        // offsets record) routes them to the field's failure column
        // (FallbackPostMapper.route: MALFORMED to ON_FAILURE)
        if self.mapping.mode.columnar.is_some() {
            self.add_on_failure(name, node);
            return;
        }
        if self.synthetic {
            let encoded = xcontent_data::encode_token(node);
            if let Some(offsets) = self.offsets_target(f) {
                self.offsets_of(offsets, &f.kind).record_ignored(encoded.clone());
            }
            self.add_separate_count_value(&format!("{name}{}", crate::synthetic::IGNORE_MALFORMED_SUFFIX), encoded);
        }
    }

    /// OnFailureStoredValues.storeEncoded under synthetic source: the value
    /// (`node`, as the parser stands on it) appended, in encounter order,
    /// to the UNSORTED SeparateCount binary doc values of
    /// `<field>._on_failure`.
    fn add_on_failure(&mut self, name: &str, node: &Node) {
        if self.synthetic {
            let encoded = xcontent_data::encode_token(node);
            self.add_separate_count_value_ordered(&format!("{name}{}", crate::synthetic::ON_FAILURE_SUFFIX), encoded, ValueOrdering::Unsorted);
        }
    }

    /// A malformed geo_point value (GeoPointParser.parseAndConsumeFromObject,
    /// then onMalformedValue): under synthetic source Elasticsearch keeps
    /// what its parser consumed of the value, in a JSON builder
    /// (FallbackPostMapper.capture: the field's failure column in a
    /// strictly columnar index, else IgnoreMalformedStoredValues). A single
    /// value is copied whole (copyCurrentStructure); an object or an array
    /// through CopyingXContentParser, event by event as GenericPointParser
    /// reads them, and its XContentSubParser, closed however the parse
    /// ends, reads the structure to its end: the whole of it is copied.
    fn add_malformed_geo(&mut self, name: &str, node: &Node) {
        self.add_ignored(name);
        if !self.synthetic {
            return;
        }
        let mut text = String::new();
        crate::json::copy_structure(node, &mut text);
        let encoded = xcontent_data::encode_json(&text);
        if self.mapping.mode.columnar.is_some() {
            self.add_separate_count_value_ordered(&format!("{name}{}", crate::synthetic::ON_FAILURE_SUFFIX), encoded, ValueOrdering::Unsorted);
        } else {
            self.add_separate_count_value(&format!("{name}{}", crate::synthetic::IGNORE_MALFORMED_SUFFIX), encoded);
        }
    }

    /// SeparateCount.addToDoc: the first value adds the binary field and
    /// its count field (NumericDocValuesField.indexedField, a skip-indexed
    /// numeric doc value) where the document stands; later values join.
    fn add_separate_count_value(&mut self, name: &str, value: Vec<u8>) {
        self.add_separate_count_value_ordered(name, value, ValueOrdering::Sorted);
    }

    /// The same with the given ordering.
    fn add_separate_count_value_ordered(&mut self, name: &str, value: Vec<u8>, ordering: ValueOrdering) {
        if let Some(dv) =
            self.binary_dv.iter_mut().find(|dv| dv.count_slot.is_some() && dv.keyed.is_none() && self.fields[dv.slot].name == name)
        {
            dv.values.push(value);
            return;
        }
        let slot = self.fields.len();
        self.fields.push(DocField::new(name));
        let mut count = DocField::new(format!("{name}{}", crate::synthetic::COUNT_SUFFIX));
        count.dv_skip_index = true;
        self.fields.push(count);
        self.binary_dv.push(BinaryDv { slot, count_slot: Some(slot + 1), values: vec![value], ordering, ranges: None, payload: None, keyed: None });
    }

    /// KeyedArrayOrderInlineNull.recordValue and recordNull: a slot of the
    /// keyed field `name` in document order; getOrCreate adds the blob and
    /// its `.counts` (NumericDocValuesField.indexedField) with the first.
    fn record_keyed_slot(&mut self, name: &str, slot: Vec<u8>, null: bool) {
        let fields = &self.fields;
        if let Some(dv) = self.binary_dv.iter_mut().find(|dv| dv.keyed.is_some() && fields[dv.slot].name == name) {
            dv.keyed.as_mut().expect("keyed slots").push((slot, null));
            return;
        }
        let at = self.fields.len();
        self.fields.push(DocField::new(name));
        let mut count = DocField::new(format!("{name}{}", crate::synthetic::COUNT_SUFFIX));
        count.dv_skip_index = true;
        self.fields.push(count);
        self.binary_dv.push(BinaryDv {
            slot: at,
            count_slot: Some(at + 1),
            values: Vec::new(),
            ordering: ValueOrdering::Unsorted,
            ranges: None,
            payload: None,
            keyed: Some(vec![(slot, null)]),
        });
    }

    fn add_ignored(&mut self, name: &str) {
        if !self.ignored.iter().any(|n| n == name) {
            self.ignored.push(name.to_string());
        }
    }

    /// FieldArrayContext.shouldRecordOffsets: the offsets field a value of
    /// `f` is recorded in. Only an array element is recorded: a value
    /// outside an array is written as one already, and one inside a value
    /// kept in _ignored_source is not read from doc values.
    fn offsets_target(&self, f: &FieldMapping) -> Option<String> {
        // a strictly columnar index rebuilds arrays from the offsets alone:
        // a multi-valued field records every value
        let every_value = self.mapping.mode.columnar.is_some() && f.columnar_doc_values().multi_value;
        if !every_value && (!self.array_parent || !self.can_add_ignored()) {
            return None;
        }
        crate::synthetic::offsets_field(self.mapping, f)
    }

    /// DocumentParserContext.getOffSetContext, for the field `name`
    fn offsets_of(&mut self, name: String, kind: &LeafKind) -> &mut Offsets {
        let i = match self.offsets.iter().position(|e| e.field == name) {
            Some(i) => i,
            None => {
                self.offsets.push(OffsetsEntry { field: name, kind: kind.clone(), offsets: Offsets::default() });
                self.offsets.len() - 1
            }
        };
        &mut self.offsets[i].offsets
    }

    /// FlattenedFieldArrayContext.recordOffset and recordNull: the offsets
    /// of a key of the flattened field `root`.
    fn flattened_offsets_of(&mut self, root: &str, key: &str) -> &mut Offsets {
        let i = match self.flattened_offsets.iter().position(|(r, _)| r == root) {
            Some(i) => i,
            None => {
                self.flattened_offsets.push((root.to_string(), Default::default()));
                self.flattened_offsets.len() - 1
            }
        };
        self.flattened_offsets[i].1.entry(key.to_string()).or_default()
    }

    /// recordOffset (a value, as the field's doc values sort it) or
    /// recordNull (None) for an array element of `f`
    fn record_offset(&mut self, f: &FieldMapping, value: Option<OffsetKey>) {
        // recordNull(context, ...): a null outside an array takes no slot
        // (MultiValuedBinaryDocValuesField.keepsNullSlot; outside the
        // strictly columnar modes only array elements are recorded anyway)
        if value.is_none() && !self.array_parent {
            return;
        }
        if let Some(name) = self.offsets_target(f) {
            let offsets = self.offsets_of(name, &f.kind);
            match value {
                Some(v) => offsets.record_offset(v),
                None => offsets.record_null(),
            }
        }
    }

    /// The doc values of a field carry a skip index (IndexType.skippers()).
    fn skip_index(&self, f: &FieldMapping) -> bool {
        self.mapping.doc_values_skip_index(f)
    }

    /// The dimension values of a time_series document gather while it is
    /// mapped (the mappers' writeDimensionRouting: the index routes with
    /// IndexRouting.ForRoutingPath, extractDimensionsWhileMapping).
    fn dimension_values(&mut self, f: &FieldMapping) -> Option<&mut crate::time_series::RoutingPathFields> {
        if f.time_series_dimension {
            self.routing_fields.as_mut()
        } else {
            None
        }
    }

    /// DocumentParserContext.addToFieldNames -> FieldNamesFieldMapper.addFieldNames
    fn add_to_field_names(&mut self, name: &str) {
        let mut f = DocField::new("_field_names");
        f.invert = Some((IndexOptions::Docs, true, InvertValue::Term(name.as_bytes().to_vec())));
        self.fields.push(f);
    }

    /// BinaryFieldMapper.indexValue: the first value adds the field (its
    /// place in the document), later values join it.
    fn add_binary_doc_value(&mut self, name: &str, value: Vec<u8>) {
        if let Some(dv) = self
            .binary_dv
            .iter_mut()
            .find(|dv| dv.count_slot.is_none() && dv.ranges.is_none() && self.fields[dv.slot].name == name)
        {
            dv.values.push(value);
            return;
        }
        self.binary_dv.push(BinaryDv { slot: self.fields.len(), count_slot: None, values: vec![value], ordering: ValueOrdering::Sorted, ranges: None, payload: None, keyed: None });
        self.fields.push(DocField::new(name));
    }

    /// ColumnarBinaryDocValuesField.getOrCreate: the payload of keyword
    /// field `f` in this document, its field added where the first slot is
    /// recorded (recordSingleValue, recordValue and recordNull alike).
    fn payload_of(&mut self, f: &FieldMapping) -> &mut ColumnarPayload {
        let name = f.full_path.as_str();
        let fields = &self.fields;
        let i = match self.binary_dv.iter().position(|dv| dv.payload.is_some() && fields[dv.slot].name == name) {
            Some(i) => i,
            None => {
                let valueless = match &f.kind {
                    LeafKind::Keyword { norms, index_options, .. } if f.index => Some((
                        match index_options {
                            IndexOptionsParam::Freqs => IndexOptions::DocsAndFreqs,
                            _ => IndexOptions::Docs,
                        },
                        !norms,
                    )),
                    LeafKind::Text { norms, index_options, .. } if f.index => Some((
                        match index_options {
                            IndexOptionsParam::Docs => IndexOptions::Docs,
                            IndexOptionsParam::Freqs => IndexOptions::DocsAndFreqs,
                            IndexOptionsParam::Positions => IndexOptions::DocsAndFreqsAndPositions,
                            IndexOptionsParam::Offsets => IndexOptions::DocsAndFreqsAndPositionsAndOffsets,
                        },
                        !norms,
                    )),
                    // MatchOnlyTextFieldMapper.Defaults.FIELD_TYPE
                    LeafKind::MatchOnlyText if f.index => Some((IndexOptions::Docs, true)),
                    _ => None,
                };
                self.binary_dv.push(BinaryDv {
                    slot: self.fields.len(),
                    count_slot: None,
                    values: Vec::new(),
                    ordering: ValueOrdering::Sorted,
                    ranges: None,
                    payload: Some(ColumnarPayload { slots: Vec::new(), valueless, counts_slot: None }),
                    keyed: None,
                });
                self.fields.push(DocField::new(name));
                self.binary_dv.len() - 1
            }
        };
        self.binary_dv[i].payload.as_mut().expect("a payload")
    }

    /// MultiValuedBinaryDocValuesField.ArrayOrderInlineNull's slots of
    /// field `f` in this document: recordSingleValue (a value outside an
    /// array) adds the blob, then its `.counts`; getOrCreate (an array
    /// element or a null) adds the `.counts` first, the blob following
    /// with the first value (no other field comes between).
    fn in_order_of(&mut self, f: &FieldMapping) -> &mut ColumnarPayload {
        let name = f.full_path.as_str();
        let fields = &self.fields;
        let i = match self.binary_dv.iter().position(|dv| dv.payload.is_some() && fields[dv.slot].name == name) {
            Some(i) => i,
            None => {
                let counts = DocField::new(&format!("{name}{}", crate::synthetic::COUNT_SUFFIX));
                let (slot, counts_slot) = if self.array_parent {
                    self.fields.push(counts);
                    self.fields.push(DocField::new(name));
                    (self.fields.len() - 1, self.fields.len() - 2)
                } else {
                    self.fields.push(DocField::new(name));
                    self.fields.push(counts);
                    (self.fields.len() - 2, self.fields.len() - 1)
                };
                self.binary_dv.push(BinaryDv {
                    slot,
                    count_slot: None,
                    values: Vec::new(),
                    ordering: ValueOrdering::Sorted,
                    ranges: None,
                    payload: Some(ColumnarPayload { slots: Vec::new(), valueless: None, counts_slot: Some(counts_slot) }),
                    keyed: None,
                });
                self.binary_dv.len() - 1
            }
        };
        self.binary_dv[i].payload.as_mut().expect("a payload")
    }

    /// RangeType.createFields' doc value: the document's
    /// BinaryRangesDocValuesField of the field (getByKey), added where the
    /// first range stands; later ranges join its set.
    fn add_range_doc_value(&mut self, name: &str, ty: crate::range::RangeType, range: crate::range::Range) {
        let fields = &self.fields;
        if let Some((_, ranges)) =
            self.binary_dv.iter_mut().find(|dv| dv.ranges.is_some() && fields[dv.slot].name == name).and_then(|dv| dv.ranges.as_mut())
        {
            ranges.push(range);
            return;
        }
        self.binary_dv.push(BinaryDv { slot: self.fields.len(), count_slot: None, values: Vec::new(), ordering: ValueOrdering::Sorted, ranges: Some((ty, vec![range])), payload: None, keyed: None });
        self.fields.push(DocField::new(name));
    }

    /// IdFieldMapper.documentDescription(DocumentParserContext). A time
    /// series document is named by its @timestamp once the current
    /// document holds it (its _tsid comes only after every field parsed).
    fn document_description(&self) -> String {
        if self.mapping.time_series.is_some() {
            let mut d = String::from("a time series document");
            if let (true, Some(ts)) = (self.parents.is_empty(), self.timestamp) {
                d.push_str(&format!(" at [{}]", format_default_millis(ts)));
            }
            return d;
        }
        format!("document with id '{}'", self.id.unwrap_or_default())
    }
}

/// Parse `source` (the bytes stored as _source) for document `id`.
pub fn parse_document(mapping: &Mapping, id: &str, source: &[u8], seq: &SeqNos) -> Result<ParsedDocument, DocError> {
    parse_routed_document(mapping, Some(id), None, source, seq)
}

/// parse_document for a request that carries a custom routing value
/// (RoutingFieldMapper.preParse adds `_routing` after `_id`).
pub fn parse_routed_document(
    mapping: &Mapping,
    id: Option<&str>,
    routing: Option<&str>,
    source: &[u8],
    seq: &SeqNos,
) -> Result<ParsedDocument, DocError> {
    parse_request_document(mapping, id, routing, source, seq, &RequestTemplates::default())
}

/// parse_routed_document for a request that names dynamic templates. A
/// time_series index takes documents without an id (and, from the
/// coordinating node, the routing hash as the routing); other indices get
/// it from the request.
pub fn parse_request_document(
    mapping: &Mapping,
    id: Option<&str>,
    routing: Option<&str>,
    source: &[u8],
    seq: &SeqNos,
    request: &RequestTemplates,
) -> Result<ParsedDocument, DocError> {
    if source.is_empty() {
        return Err(DocError::new("document_parsing_exception", "failed to parse, document is empty"));
    }
    let root = json::parse(source).map_err(|e| {
        DocError::parsing(&format!("{}:{}", e.line, e.column), format!("failed to parse: {}", e.message))
    })?;
    let JVal::Obj(entries) = &root.val else {
        // throwNoStartOnObject: at XContentLocation.UNKNOWN (no location)
        return Err(DocError::new("document_parsing_exception", "Malformed content, must start with an object"));
    };
    let dynamic = DynamicMappers {
        date_detection: mapping.date_detection(),
        numeric_detection: mapping.numeric_detection(),
        created: Vec::new(),
        by_path: HashMap::new(),
        // MappingLookup.remainingFieldsUntilLimit
        budget: mapping.field_limits.total - mapping.total_fields_count() as i64,
        limits: mapping.field_limits,
        from_template: HashSet::new(),
        runtime: Vec::new(),
    };
    let mut ctx = Ctx {
        id,
        routing,
        mapping,
        // IndexMode.TIME_SERIES.buildRoutingFields: RoutingPathFields for an
        // index routed by its routing path, Noop for one that builds its
        // tsid from its dimensions while routing
        routing_fields: mapping
            .time_series
            .as_ref()
            .filter(|ts| ts.tsid_dimensions.is_none())
            .map(|_| crate::time_series::RoutingPathFields::default()),
        timestamp: None,
        templates: mapping.dynamic_templates.as_deref().unwrap_or(&[]),
        request,
        fields: Vec::new(),
        ignored: Vec::new(),
        dynamic,
        binary_dv: Vec::new(),
        vectors: HashSet::new(),
        synthetic: mapping.source.mode.rebuilt(),
        keep_default: mapping.source.keep,
        recorded: false,
        array_parent: false,
        array_scope: false,
        no_dots: mapping.root.subobjects_disabled(),
        offsets: Vec::new(),
        flattened_offsets: Vec::new(),
        in_multi_field: false,
        ignored_source: Vec::new(),
        unsupported: None,
        parents: Vec::new(),
        nested_docs: Vec::new(),
        nested_count: 0,
        array_objects: 0,
        pending_contexts: Vec::new(),
        pending_seq: 0,
        doc_paths: Vec::new(),
        in_copy_to: false,
        copied: HashSet::new(),
        copy_destinations: None,
        single_valued: HashSet::new(),
        satisfied: HashSet::new(),
    };

    // preParse, metadata mappers sorted by name. A time_series index adds
    // its _id after parsing (TsidExtractingIdFieldMapper) and keeps no
    // _routing (DocumentParserContext.routing(): the request's routing is
    // the routing hash).
    let time_series = mapping.time_series.as_ref();
    if time_series.is_none() {
        // ProvidedIdFieldMapper.preParse, wrapped by DocumentParser where
        // isEmptyDoc left the parser: on the first field name or the end of
        // an empty document, on the start of a disabled root's
        let Some(id) = id else {
            let location = match entries.first() {
                _ if !mapping.root.enabled => root.location(),
                Some((_, first)) => first.key_location(),
                None => root.end_location(),
            };
            let cause = DocError::new("illegal_state_exception", "_id should have been set on the coordinating node");
            return Err(failed_to_parse(&location, cause));
        };
        if mapping.slice_enabled {
            // SliceIdFieldMapper.preParse
            let Some(slice) = routing else {
                return Err(DocError::iae("unable to create _id as slice is enabled but slice is null"));
            };
            ctx.fields.extend(slice_id_fields(mapping, id, slice));
        } else {
            ctx.fields.push(provided_id_field(mapping, id));
        }
    }
    if let Some(r) = routing.filter(|_| time_series.is_none()) {
        ctx.fields.extend(routing_fields(mapping, r));
    }
    if ctx.synthetic {
        // SourceFieldMapper.preParse: no _source; with synthetic recovery
        // only the size of the source (BytesSource.estimatedSizeInBytes),
        // else the source (without its synthetic vectors) as the recovery
        // source
        if mapping.source.synthetic_recovery {
            let mut size = DocField::new(crate::synthetic::RECOVERY_SOURCE_SIZE);
            size.doc_value = Some(DocValue::Numeric(source.len() as i64));
            ctx.fields.push(size);
        } else {
            push_recovery_source(&mut ctx.fields, stored_source_of(mapping, &root, source));
        }
    } else {
        // SourceFieldMapper.preParse of a stored source (or of none, when
        // `enabled: false` or the disabled source mode says so): the
        // source without its synthetic vectors, filtered by the _source
        // includes and excludes. A source left out or altered is kept
        // whole as the recovery source (indices.recovery.recovery_source
        // .enabled is at its default, true).
        let stored = mapping.source_stored();
        let mut altered = !stored;
        if stored {
            let mut bytes = stored_source_of(mapping, &root, source);
            if let Some(filter) = mapping.source_filter() {
                // Source.filter always serializes anew: never the same bytes
                bytes = filter.filter_bytes(&bytes).map_err(|e| match e {
                    crate::source_filter::FilterError::MaxDepth(head) => {
                        DocError::new("illegal_argument_exception", format!("Filter exceeds maximum depth at [{head}]"))
                    }
                    _ => DocError::new("feature_not_supported", "filtering a _source that is not a JSON object is not supported yet"),
                })?;
                altered = true;
            }
            let mut source_field = DocField::new("_source");
            source_field.stored = Some(StoredW::Bin(bytes));
            ctx.fields.push(source_field);
        }
        if altered {
            push_recovery_source(&mut ctx.fields, stored_source_of(mapping, &root, source));
        }
    }
    let mut version = DocField::new("_version");
    version.doc_value = Some(DocValue::Numeric(seq.version));
    ctx.fields.push(version);

    if !mapping.root.enabled {
        // the whole document is kept as the root's single ignored value
        // (FallbackPostMapper.capture, Reason.OBJECT_DISABLED)
        ctx.add_ignored_source("_doc", 0, xcontent_data::encode_token(&root));
    } else if !entries.is_empty() {
        parse_object(&mut ctx, &mapping.root, entries, Dynamic::True)?;
    }
    if let Some(reason) = ctx.unsupported.take() {
        return Err(DocError::new("feature_not_supported", reason));
    }
    // the root document's TypedContextFields read it whole
    let pending = std::mem::take(&mut ctx.pending_contexts);
    resolve_contexts(ctx.mapping, &ctx.dynamic, &mut ctx.fields, pending)?;
    execute_index_time_scripts(&mut ctx, source)?;

    enforce_required_fields(&mut ctx, "").map_err(|e| failed_to_parse(&root.end_location(), e))?;
    process_flattened_offsets(&mut ctx);
    // CustomBinaryDocValuesField.binaryValue, when the document is indexed
    finish_binary_doc_values(&mut ctx.fields, std::mem::take(&mut ctx.binary_dv));
    process_array_offsets(&mut ctx).map_err(|e| failed_to_parse(&root.end_location(), e))?;

    // postParse
    // DataStreamTimestampFieldMapper.postParse (the first mapper by name):
    // the timestamp must be there, inside a time_series index's bounds
    if mapping.metadata.data_stream_timestamp_enabled() {
        check_data_stream_timestamp(&ctx, &root.end_location())?;
    }
    for name in std::mem::take(&mut ctx.ignored) {
        let mut dv = DocField::new("_ignored");
        dv.doc_value = Some(DocValue::SortedSet(name.as_bytes().to_vec()));
        ctx.fields.push(dv);
        let mut term = DocField::new("_ignored");
        term.invert = Some((IndexOptions::Docs, true, InvertValue::Term(name.into_bytes())));
        ctx.fields.push(term);
    }
    // IgnoredSourceFieldMapper.postParse
    if ctx.synthetic && !ctx.ignored_source.is_empty() {
        let entries = std::mem::take(&mut ctx.ignored_source);
        add_ignored_source_fields(&mut ctx.fields, ctx.mapping, &entries)?;
    }
    let dv_only = ctx.mapping.seq_no_doc_values_only;
    ctx.fields.push(seq_no_field(seq.seq_no, dv_only));
    let mut primary_term = DocField::new("_primary_term");
    primary_term.doc_value = Some(DocValue::Numeric(seq.primary_term));
    ctx.fields.push(primary_term);
    // SizeFieldMapper.postParse (mapper-size): the length of the source as
    // given, NumberType.INTEGER.addFields with points, doc values and a
    // stored value
    if ctx.mapping.metadata.size_enabled() {
        ctx.fields.extend(size_fields(source.len()));
    }
    // SliceKeyFieldMapper.postParse: the slice key of the root, and of the
    // nested documents (added to them below, after their _seq_no)
    let slice_key = match (ctx.mapping.slice_enabled, routing) {
        (false, _) => None,
        (true, Some(slice)) => Some(slice_key_field(slice)),
        (true, None) => {
            return Err(DocError::iae(format!(
                "unable to create [{}] as slice is enabled but slice is null",
                crate::slice::SLICE_KEY_FIELD_NAME
            )))
        }
    };
    if let Some(key) = &slice_key {
        ctx.fields.push(key.clone());
    }
    // SourceFieldMapper.postParse; a document that updates the mapping is
    // parsed again once the update is applied, and only then indexed
    if ctx.mapping.source.mode == SourceMode::ColumnarStored && ctx.dynamic.created.is_empty() {
        columnar_stored_post_parse(&mut ctx.fields, &ctx.nested_docs, ctx.mapping)?;
    }
    // SeqNoFieldMapper.postParse, then (a time_series index) the
    // _ts_routing_hash and _tsid mappers', then VersionFieldMapper's: every
    // nested document shares the root's _seq_no and _version fields
    let mut nested = std::mem::take(&mut ctx.nested_docs);
    // ProvidedIdFieldMapper.postParse in Mode.COLUMNAR: the nested
    // documents carry the _id binary doc values too (the documents of one
    // block share a field schema)
    if let (true, Some(id)) = (mapping.columnar_id() && time_series.is_none(), id) {
        // SliceIdFieldMapper.postParse: the compound id
        let uid = match routing.filter(|_| mapping.slice_enabled) {
            Some(slice) => crate::slice::encode_compound_id(id, slice),
            None => es_codec::uid::encode_id(id),
        };
        for doc in &mut nested {
            let mut id_dv = DocField::new("_id");
            id_dv.doc_value = Some(DocValue::Binary(uid.clone()));
            doc.push(id_dv);
        }
    }
    for doc in &mut nested {
        doc.push(seq_no_field(seq.seq_no, dv_only));
        if let Some(key) = &slice_key {
            doc.push(key.clone());
        }
    }
    let (doc_id, description) = match time_series {
        Some(ts) => time_series_post_parse(&mut ctx, ts, id, routing, &mut nested, &root)?,
        None => {
            let id = id.expect("checked in preParse");
            (id.to_string(), format!("[{id}]"))
        }
    };
    for doc in &mut nested {
        let mut version = DocField::new("_version");
        version.doc_value = Some(DocValue::Numeric(seq.version));
        doc.push(version);
    }
    // MapperService.merge(MAPPING_AUTO_UPDATE) parses the update with the
    // index's ParseFieldLimits: a new name (a multi-field's included)
    // beyond the field name length limit fails the document
    if let Some(name) = dynamic_name_too_long(&ctx.dynamic) {
        let message = ctx.dynamic.limits.name_too_long_message(&name);
        let mut e = DocError::new("mapper_parsing_exception", format!("Failed to parse mapping: {message}"));
        e.caused_by = Some(Box::new(DocError::new("mapper_parsing_exception", message)));
        return Err(e);
    }
    let dynamic_update = (!ctx.dynamic.created.is_empty() || !ctx.dynamic.runtime.is_empty()).then(|| DynamicUpdate {
        mappers: std::mem::take(&mut ctx.dynamic.created)
            .into_iter()
            .map(|(path, m)| (path, Rc::try_unwrap(m).unwrap_or_else(|shared| (*shared).clone())))
            .collect(),
        runtime: std::mem::take(&mut ctx.dynamic.runtime),
    });
    Ok(ParsedDocument { fields: ctx.fields, nested, dynamic_update, id: doc_id, description })
}

/// The first name of the dynamic mappers beyond the field name length
/// limit: a mapper's leaf name, then its multi-fields'.
fn dynamic_name_too_long(dynamic: &DynamicMappers) -> Option<String> {
    let limits = &dynamic.limits;
    for (path, mapper) in &dynamic.created {
        let leaf = path.rsplit('.').next().unwrap_or(path);
        if limits.name_too_long(leaf) {
            return Some(leaf.to_string());
        }
        if let Mapper::Leaf(f) = mapper.as_ref() {
            for mf in &f.multi_fields {
                let name = mf.full_path.strip_prefix(f.full_path.as_str()).and_then(|r| r.strip_prefix('.')).unwrap_or(&mf.full_path);
                if limits.name_too_long(name) {
                    return Some(name.to_string());
                }
            }
        }
    }
    None
}

/// DocumentParserContext.processArrayOffsets (FieldArrayContext
/// .addToLuceneDocument): each field's offsets as a SORTED doc value of its
/// offsets field, the fields in the order of the java.util.HashMap that
/// holds them. Offsets that encode past Lucene's term length limit keep the
/// array in _ignored_source instead.
fn process_array_offsets(ctx: &mut Ctx) -> Result<(), DocError> {
    let mut entries = std::mem::take(&mut ctx.offsets);
    let names: Vec<&str> = entries.iter().map(|e| e.field.as_str()).collect();
    for i in core_codec_lucene::java_hash::hash_map_order(&names) {
        let entry = &mut entries[i];
        // an array whose values were all ignored recorded no slot
        if !entry.offsets.has_recorded_slots() {
            continue;
        }
        // a strictly columnar index: one non-null value says nothing the
        // doc values do not (a one-value array reads back as the value)
        if ctx.mapping.mode.columnar.is_some() && entry.offsets.current_offset() <= 1 && !entry.offsets.has_nulls() {
            continue;
        }
        let encoded = entry.offsets.encode();
        if encoded.len() <= MAX_TERM_LENGTH {
            let mut field = DocField::new(entry.field.clone());
            field.doc_value = Some(DocValue::Sorted(encoded));
            ctx.fields.push(field);
        } else {
            store_array_in_ignored_source(ctx, entry, encoded.len())?;
        }
    }
    Ok(())
}

/// FlattenedFieldArrayContext.addToLuceneDocument: each key's offsets,
/// `key\0` then FieldArrayContext.encodeOffsetArray, in the field's
/// `<name>.offsets` SeparateCount binary doc values (SORTED_UNIQUE); a key
/// with one value and no null records none (encodeKeyedOffsetsArray).
fn process_flattened_offsets(ctx: &mut Ctx) {
    for (root, keys) in std::mem::take(&mut ctx.flattened_offsets) {
        let name = crate::field_array::offsets_field_name(&root);
        for (key, mut offsets) in keys {
            if offsets.current_offset() <= 1 && !offsets.has_nulls() {
                continue;
            }
            let mut value = key.into_bytes();
            value.push(0);
            value.extend_from_slice(&offsets.encode());
            ctx.add_separate_count_value_ordered(&name, value, ValueOrdering::SortedUnique);
        }
    }
}

/// DocumentParserContext.enforceRequiredFields for the document being
/// parsed, whose nested scope is `scope` ("" the root): a nullability=false
/// field of that scope without a non-null value in the document fails it,
/// or with on_failure=ignore is named in _ignored.
fn enforce_required_fields(ctx: &mut Ctx, scope: &str) -> Result<(), DocError> {
    let mut to_fail = Vec::new();
    for (name, on_failure) in ctx.mapping.required_fields(scope) {
        if ctx.satisfied.contains(name) {
            continue;
        }
        match on_failure {
            crate::mapping::OnFailure::Ignore => ctx.add_ignored(name),
            crate::mapping::OnFailure::Fail => to_fail.push(name),
        }
    }
    if to_fail.is_empty() {
        return Ok(());
    }
    Err(DocError::iae(format!("Field(s) [{}] are configured with [nullability=false] but no value was provided", to_fail.join(", "))))
}

/// FieldArrayContext.oversizedOffsetsMessage
fn oversized_offsets_message(offsets_field: &str, size: usize) -> String {
    format!("encoded offsets of field [{offsets_field}] are too large to store ([{size}] bytes, limit [{MAX_TERM_LENGTH}])")
}

/// FieldArrayContext.storeArrayInIgnoredSource: the array rebuilt from its
/// slots (a null slot as null) with the values that took none (ignored
/// values, each before the slot it was recorded ahead of), kept in
/// _ignored_source under the field.
fn store_array_in_ignored_source(ctx: &mut Ctx, entry: &mut OffsetsEntry, size: usize) -> Result<(), DocError> {
    let offsets_field = &entry.field;
    let field = &offsets_field[..offsets_field.len() - crate::field_array::OFFSETS_SUFFIX.len()];
    if !ctx.can_add_ignored() {
        return Err(DocError::iae(format!(
            "{} and the array cannot be preserved in [_ignored_source]",
            oversized_offsets_message(offsets_field, size)
        )));
    }
    if entry.offsets.ignored_values().is_empty() && ctx.ignored.iter().any(|n| n == field) {
        return Err(DocError::iae(format!(
            "{} and the array cannot be preserved in [_ignored_source] because some values of [{field}] were ignored",
            oversized_offsets_message(offsets_field, size)
        )));
    }
    let slots = entry.offsets.slot_values();
    let ignored = entry.offsets.ignored_values();
    let corrupt = |e: crate::synthetic::SynthError| DocError::iae(format!("{e:?}"));
    let mut parts: Vec<String> = Vec::with_capacity(slots.len() + ignored.len());
    let mut next = 0;
    for (slot, value) in slots.iter().enumerate() {
        while next < ignored.len() && ignored[next].0 == slot {
            let mut out = String::new();
            xcontent_data::decode_and_write(&mut out, &ignored[next].1).map_err(|e| corrupt(e.into()))?;
            parts.push(out);
            next += 1;
        }
        parts.push(match value {
            Some(v) => crate::synthetic::offsets_value_text(&entry.kind, v).map_err(corrupt)?,
            None => "null".to_string(),
        });
    }
    for (_, encoded) in &ignored[next..] {
        let mut out = String::new();
        xcontent_data::decode_and_write(&mut out, encoded).map_err(|e| corrupt(e.into()))?;
        parts.push(out);
    }
    let value = xcontent_data::encode_json(&format!("[{}]", parts.join(",")));
    let field = field.to_string();
    ctx.add_ignored_source(&field, offset_of(ctx.mapping, &field), value);
    Ok(())
}

/// DateFieldMapper.DEFAULT_DATE_TIME_FORMATTER.formatMillis
fn format_default_millis(ms: i64) -> String {
    crate::date::default_formatter().format_millis(ms).unwrap_or_else(|_| ms.to_string())
}

/// Instant.toString of an instant in milliseconds.
fn instant_text(ms: i64) -> String {
    crate::date::instant_string(ms.div_euclid(1_000), ms.rem_euclid(1_000) * 1_000_000)
}

/// DataStreamTimestampFieldMapper.postParse: extractTimestampValue, then
/// (IndexMode.shouldValidateTimestamp: a time_series index)
/// validateTimestampValue against the index's bounds.
fn check_data_stream_timestamp(ctx: &Ctx, location: &str) -> Result<(), DocError> {
    let fail = |reason: String| failed_to_parse(location, DocError::iae(reason));
    let Some(ts) = ctx.timestamp else {
        return Err(fail(format!("data stream timestamp field [{TIMESTAMP_FIELD}] is missing")));
    };
    if let Some(bounds) = &ctx.mapping.time_series {
        // validateTimestampValue: a date_nanos timestamp is compared in
        // milliseconds and shown in its own resolution
        let resolution = match ctx.mapping.lookup(TIMESTAMP_FIELD).map(|f| &f.kind) {
            Some(LeafKind::Date { resolution, .. }) => *resolution,
            _ => crate::date::Resolution::Milliseconds,
        };
        let value = match resolution {
            crate::date::Resolution::Nanoseconds => ts / 1_000_000,
            crate::date::Resolution::Milliseconds => ts,
        };
        let shown = || {
            resolution.to_instant(ts).map(|(s, n)| crate::date::instant_string(s, n)).map_err(|m| failed_to_parse(location, DocError::iae(m)))
        };
        if value < bounds.start_ms {
            return Err(fail(format!(
                "time series index @timestamp value [{}] must be larger than {}",
                shown()?,
                instant_text(bounds.start_ms)
            )));
        }
        if value >= bounds.end_ms {
            return Err(fail(format!(
                "time series index @timestamp value [{}] must be smaller than {}",
                shown()?,
                instant_text(bounds.end_ms)
            )));
        }
    }
    Ok(())
}

/// SyntheticIdField: the _id indexed without terms, its value in binary
/// doc values (not stored).
fn synthetic_id_field(uid: Vec<u8>) -> DocField {
    let mut f = DocField::new("_id");
    let empty =
        InvertValue::Tokens { tokens: Vec::new(), final_offset: 0, final_position_increment: 0, position_increment_gap: 0, offset_gap: 0 };
    f.invert = Some((IndexOptions::Docs, true, empty));
    f.doc_value = Some(DocValue::Binary(uid));
    f
}

/// The doc values a synthetic _id is read back from (_tsid, @timestamp,
/// _ts_routing_hash), as nested documents and delete tombstones of a
/// time_series index carry them (with skip indexes under
/// index.mapping.use_doc_values_skipper).
fn synthetic_id_doc_values(tsid: &[u8], timestamp: i64, routing_hash_uid: &[u8], skippers: bool) -> Vec<DocField> {
    let mut tsid_field = DocField::new(TSID_FIELD);
    tsid_field.doc_value = Some(DocValue::Sorted(tsid.to_vec()));
    tsid_field.dv_skip_index = skippers;
    // SortedNumericDocValuesField.indexedField, else a LongField
    let mut ts_field = DocField::new(TIMESTAMP_FIELD);
    ts_field.doc_value = Some(DocValue::SortedNumeric(timestamp));
    if skippers {
        ts_field.dv_skip_index = true;
    } else {
        ts_field.point = Some(long_to_sortable_bytes(timestamp));
    }
    let mut hash_field = DocField::new(TS_ROUTING_HASH_FIELD);
    hash_field.doc_value = Some(DocValue::Sorted(routing_hash_uid.to_vec()));
    vec![tsid_field, ts_field, hash_field]
}

/// TimeSeriesRoutingHashFieldMapper.postParse, then
/// TimeSeriesIdFieldMapper.postParse: the _ts_routing_hash, the _tsid
/// built from the dimension values, the _id (TsidExtractingIdFieldMapper
/// .createField) and what the nested documents need to go with it. The
/// routing is the routing hash the coordinating node computed; an
/// operation replayed by id has its id. Returns the id and the document's
/// description.
fn time_series_post_parse(
    ctx: &mut Ctx,
    ts: &crate::mapping::TimeSeriesSettings,
    given_id: Option<&str>,
    routing: Option<&str>,
    nested: &mut [Vec<DocField>],
    root: &json::Node,
) -> Result<(String, String), DocError> {
    use crate::time_series as t;
    let location = &root.end_location();
    let fail = |reason: String| failed_to_parse(location, DocError::iae(reason));
    let missing_hash =
        || fail(format!("_ts_routing_hash was null but must be set because index [{}] is in time_series mode", ts.index));
    let routing_hash = match (routing, given_id) {
        (Some(r), _) => r.to_string(),
        (None, Some(id)) if ts.synthetic_id => {
            let hash = t::synthetic_uid_routing_hash(&es_codec::uid::encode_id(id)).ok_or_else(missing_hash)?;
            t::encode_routing_hash(hash)
        }
        (None, Some(id)) => {
            let bytes = crate::java_codec::base64_url_decode(&crate::java_codec::latin1(id)).map_err(fail)?;
            es_codec::uid::base64_url_nopad(&bytes[..bytes.len().min(4)])
        }
        (None, None) => return Err(missing_hash()),
    };
    let routing_hash_uid = es_codec::uid::encode_id(&routing_hash);
    let mut hash_field = DocField::new(TS_ROUTING_HASH_FIELD);
    hash_field.doc_value = Some(DocValue::Sorted(routing_hash_uid.clone()));
    ctx.fields.push(hash_field);

    // the tsid the coordinating node built while routing, built again from
    // the source here (as RootDocumentParserContext does when it replays a
    // translog operation: the same bytes); else the dimension values the
    // fields gathered
    let tsid = match &ts.tsid_dimensions {
        Some((dimensions, version)) => crate::tsid::build_tsid(root, dimensions, *version).map_err(|e| fail(tsid_failure(e)))?,
        None => ctx.routing_fields.take().unwrap_or_default().build_hash(),
    };
    let skippers = ctx.mapping.doc_values_skipper;
    let mut tsid_field = DocField::new(TSID_FIELD);
    tsid_field.doc_value = Some(DocValue::Sorted(tsid.clone()));
    tsid_field.dv_skip_index = skippers;
    ctx.fields.push(tsid_field);

    let Some(timestamp) = ctx.timestamp else {
        return Err(fail(format!("data stream timestamp field [{TIMESTAMP_FIELD}] is missing")));
    };
    let id = match (routing, given_id) {
        (Some(r), _) => {
            let hash = t::decode_routing_hash(r).map_err(fail)?;
            if ts.synthetic_id {
                t::synthetic_id(&tsid, timestamp, hash)
            } else {
                t::standard_id(hash, &tsid, timestamp)
            }
        }
        // a translog operation: the id was derived when it was indexed
        (None, Some(id)) => id.to_string(),
        (None, None) => return Err(missing_hash()),
    };
    if let Some(given) = given_id.filter(|given| *given != id) {
        return Err(fail(format!(
            "_id must be unset or set to [{id}] but was [{given}] because [{}] is in time_series mode",
            ts.index
        )));
    }
    let uid = es_codec::uid::encode_id(&id);
    if ts.synthetic_id {
        ctx.fields.push(synthetic_id_field(uid.clone()));
        for doc in nested.iter_mut() {
            doc.extend(synthetic_id_doc_values(&tsid, timestamp, &routing_hash_uid, skippers));
            doc.push(synthetic_id_field(uid.clone()));
        }
    } else {
        // IdFieldMapper.standardIdField: indexed and stored, not stored in
        // the nested documents
        let mut id_field = DocField::new("_id");
        id_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(uid.clone())));
        id_field.stored = Some(StoredW::Bin(uid.clone()));
        ctx.fields.push(id_field);
        for doc in nested.iter_mut() {
            let mut id_field = DocField::new("_id");
            id_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(uid.clone())));
            doc.push(id_field);
        }
    }
    let description = format!("[{id}][{}@{}]", t::tsid_description(&tsid), format_default_millis(timestamp));
    Ok((id, description))
}

/// The message of a failure to build a tsid from the source (the
/// coordinating node fails such documents before they get here).
fn tsid_failure(e: crate::tsid::TsidError) -> String {
    use crate::tsid::TsidError;
    match e {
        TsidError::NoDimensionFields => "Error extracting tsid: source didn't contain any dimension fields".into(),
        TsidError::Empty => "Dimensions are empty".into(),
        TsidError::NotAValue { token, .. } => format!("Error extracting tsid: {}", TsidError::parsing_message(token)),
        TsidError::Filter(e) => format!("Error extracting tsid: {e:?}"),
        TsidError::NotAnObject => "Error extracting tsid: source didn't contain any dimension fields".into(),
    }
}

/// CustomBinaryDocValuesField.binaryValue for the binary doc values one
/// Lucene document gathered.
fn finish_binary_doc_values(fields: &mut Vec<DocField>, binary_dv: Vec<BinaryDv>) {
    // the blobs of in-order fields whose every slot is null
    let mut dropped = Vec::new();
    for mut dv in binary_dv {
        if let Some(ColumnarPayload { slots, counts_slot: Some(counts_slot), .. }) = &dv.payload {
            // ArrayOrderInlineNull: the slot count, and the blob when a
            // slot holds a value (a single slot as its bytes)
            fields[*counts_slot].doc_value = Some(DocValue::Numeric(slots.len() as i64));
            fields[*counts_slot].dv_skip_index = true;
            if !slots.iter().any(Option::is_some) {
                dropped.push(dv.slot);
                continue;
            }
            let blob = match slots.as_slice() {
                [Some(only)] => only.clone(),
                _ => {
                    let slots: Vec<Option<&[u8]>> = slots.iter().map(|s| s.as_deref()).collect();
                    crate::synthetic::encode_in_order(&slots)
                }
            };
            fields[dv.slot].doc_value = Some(DocValue::Binary(blob));
            continue;
        }
        if let Some(payload) = &dv.payload {
            let slots: Vec<Option<&[u8]>> = payload.slots.iter().map(|s| s.as_deref()).collect();
            let field = &mut fields[dv.slot];
            field.doc_value = Some(DocValue::Binary(es_codec::columnar_string::encode_payload(&slots)));
            // ColumnarBinaryDocValuesField.fieldType: a document without a
            // value states the index options its values would carry,
            // inverted into nothing
            if let (false, Some((options, omit_norms))) = (slots.iter().any(Option::is_some), payload.valueless) {
                let empty = InvertValue::Tokens {
                    tokens: Vec::new(),
                    final_offset: 0,
                    final_position_increment: 0,
                    position_increment_gap: 0,
                    offset_gap: 0,
                };
                field.invert = Some((options, omit_norms, empty));
            }
            continue;
        }
        if let Some((ty, ranges)) = &dv.ranges {
            fields[dv.slot].doc_value = Some(DocValue::Binary(crate::range::encode_ranges(*ty, ranges)));
            continue;
        }
        if let Some(slots) = &dv.keyed {
            let count_slot = dv.count_slot.expect("a keyed field's count");
            fields[count_slot].doc_value = Some(DocValue::Numeric(slots.len() as i64));
            fields[dv.slot].doc_value = Some(DocValue::Binary(crate::synthetic::encode_keyed_in_order(slots)));
            continue;
        }
        match dv.count_slot {
            None => fields[dv.slot].doc_value = Some(DocValue::Binary(encode_binary_doc_value(dv.values))),
            Some(count_slot) => {
                // SORTED_UNIQUE: a TreeSet of the values
                if dv.ordering == ValueOrdering::SortedUnique {
                    dv.values.sort();
                    dv.values.dedup();
                }
                fields[count_slot].doc_value = Some(DocValue::Numeric(dv.values.len() as i64));
                let sort = dv.ordering != ValueOrdering::Unsorted;
                fields[dv.slot].doc_value = Some(DocValue::Binary(encode_separate_count(dv.values, sort)));
            }
        }
    }
    dropped.sort_unstable();
    for slot in dropped.into_iter().rev() {
        fields.remove(slot);
    }
}

/// SeparateCount.binaryValue with ValueOrdering.SORTED: a single value as
/// it is, else the values sorted (duplicates kept), each after its vInt
/// length.
fn encode_separate_count(mut values: Vec<Vec<u8>>, sort: bool) -> Vec<u8> {
    if values.len() == 1 {
        return values.pop().expect("one value");
    }
    if sort {
        values.sort();
    }
    let mut out = Vec::new();
    for v in &values {
        let mut len = v.len() as u32;
        while len & !0x7f != 0 {
            out.push((len & 0x7f) as u8 | 0x80);
            len >>= 7;
        }
        out.push(len as u8);
        out.extend_from_slice(v);
    }
    out
}

/// IgnoredSourceFormat.writeIgnoredFields for the root document: stored
/// values, or (DOC_VALUES_IGNORED_SOURCE, through
/// MultiValuedBinaryDocValuesField.addIgnoredSourceValues) one SeparateCount
/// binary doc value of the entries in the order they were added
/// (ValueOrdering.UNSORTED) and its count (NumericDocValuesField.indexedField).
fn add_ignored_source_fields(fields: &mut Vec<DocField>, mapping: &Mapping, entries: &[NameValue]) -> Result<(), DocError> {
    let format = crate::synthetic::ignored_source_format(mapping);
    let values = format.write(entries).map_err(DocError::iae)?;
    if format == ignored_source::Format::DocValues {
        let count = values.len() as i64;
        let mut binary = DocField::new(ignored_source::NAME);
        binary.doc_value = Some(DocValue::Binary(encode_separate_count(values, false)));
        fields.push(binary);
        let mut counts = DocField::new(format!("{}{}", ignored_source::NAME, crate::synthetic::COUNT_SUFFIX));
        counts.doc_value = Some(DocValue::Numeric(count));
        counts.dv_skip_index = true;
        fields.push(counts);
        return Ok(());
    }
    for value in values {
        let mut stored = DocField::new(ignored_source::NAME);
        stored.stored = Some(StoredW::Bin(value));
        fields.push(stored);
    }
    Ok(())
}

/// SourceFieldMapper.postParse of a COLUMNAR_STORED source: the document's
/// source rebuilt from its own fields by the synthetic loader
/// (ColumnarSourceWriter.write, under blobSourceFilter: the mapping's
/// source filter, empty as includes and excludes are refused here, and
/// the synthetic vector fields, patched back when fetched), kept
/// in the XContentDataHelper encoding of a JSON builder as the one
/// _ignored_source entry `_source` of the root; the per-field fallback
/// copies the whole source subsumes are dropped first.
fn columnar_stored_post_parse(fields: &mut Vec<DocField>, nested: &[Vec<DocField>], mapping: &Mapping) -> Result<(), DocError> {
    let loader = crate::synthetic::SyntheticSource::rebuilding(mapping)
        .map_err(|reason| DocError::new("feature_not_supported", reason))?
        .without(&mapping.synthetic_vector_field_list());
    // the nested documents of the block: their descendants by path
    // (ColumnarSourceWriter's document tree)
    let view = crate::synthetic::DocView::from_block(fields, nested);
    let source = loader.synthesize(&view).map_err(|e| {
        let reason = match e {
            crate::synthetic::SynthError::Unsupported(r) | crate::synthetic::SynthError::Corrupt(r) => r,
        };
        DocError::new("illegal_state_exception", format!("failed to rebuild the columnar_stored _source: {reason}"))
    })?;
    let source = String::from_utf8(source).map_err(|e| DocError::new("illegal_state_exception", e.to_string()))?;
    fields.retain(|f| !redundant_in_columnar_stored_source(&f.name));
    let whole = NameValue { name: "_source".into(), parent_offset: 0, value: xcontent_data::encode_json(&source) };
    add_ignored_source_fields(fields, mapping, &[whole])
}

/// SourceFieldMapper.isRedundantInColumnarStoredSource: the fields kept
/// only for rebuilding the source field by field (_ignored_source entries,
/// ignore_malformed values, the text and keyword fallback copies, the
/// failure columns, each with its count).
fn redundant_in_columnar_stored_source(name: &str) -> bool {
    use crate::synthetic::{COUNT_SUFFIX, FALLBACK_SUFFIX, IGNORE_MALFORMED_SUFFIX, ON_FAILURE_SUFFIX};
    let base = name.strip_suffix(COUNT_SUFFIX).unwrap_or(name);
    if base == ignored_source::NAME {
        return true;
    }
    [IGNORE_MALFORMED_SUFFIX, FALLBACK_SUFFIX, ON_FAILURE_SUFFIX].iter().any(|suffix| base.ends_with(suffix))
}

/// One instance of a nested object, parsed by `parse` into a Lucene
/// document of its own (DocumentParserContext.createNestedContext): the
/// parent's _id as an unstored StringField, then _nested_path, then the
/// object's fields; once parsed, its fields are copied to the parent and
/// the root documents as include_in_parent and include_in_root ask
/// (DocumentParser.copyNestedFields). `location` is the token the parser
/// stands on when the document is added.
fn in_nested_doc(
    ctx: &mut Ctx,
    nested: &ObjectMapping,
    location: &str,
    end: &str,
    parse: impl FnOnce(&mut Ctx) -> Result<(), DocError>,
) -> Result<(), DocError> {
    let includes = nested.nested.expect("a nested object");
    // createNestedContext: a copy is parsed into the document its target
    // belongs to, which is open already (copyNestedFields: nor is it
    // included in its parents yet)
    if ctx.in_copy_to {
        return parse(ctx);
    }
    ctx.nested_count += 1;
    let limit = ctx.mapping.field_limits.nested_objects;
    if ctx.nested_count > limit {
        return Err(DocError::parsing(
            location,
            format!(
                "The number of nested documents has exceeded the allowed limit of [{limit}]. This limit can be set by changing the [index.mapping.nested_objects.limit] index level setting."
            ),
        ));
    }
    // IdFieldMapper.nestedIdentityTerm: the request's _id (a time_series
    // index adds the derived one after parsing; SliceIdFieldMapper's is
    // the compound id)
    let mut first = Vec::with_capacity(3);
    // createNestedContext: a slice-enabled index's nested documents carry
    // the routing too (RoutingFieldMapper.addRoutingField)
    if let Some(r) = ctx.routing.filter(|_| ctx.mapping.slice_enabled) {
        first.extend(routing_fields(ctx.mapping, r));
    }
    if let (None, Some(id)) = (&ctx.mapping.time_series, ctx.id) {
        let identity = match ctx.routing.filter(|_| ctx.mapping.slice_enabled) {
            Some(slice) => crate::slice::encode_compound_id(id, slice),
            None => es_codec::uid::encode_id(id),
        };
        let mut id_field = DocField::new("_id");
        id_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(identity)));
        first.push(id_field);
    }
    let mut path = DocField::new(NESTED_PATH);
    path.invert = Some((IndexOptions::Docs, true, InvertValue::Term(nested.full_path.as_bytes().to_vec())));
    first.push(path);
    let parent = DocFrame {
        fields: std::mem::replace(&mut ctx.fields, first),
        binary_dv: std::mem::take(&mut ctx.binary_dv),
        vectors: std::mem::take(&mut ctx.vectors),
        offsets: std::mem::take(&mut ctx.offsets),
        flattened_offsets: std::mem::take(&mut ctx.flattened_offsets),
        ignored_source: std::mem::take(&mut ctx.ignored_source),
        satisfied: std::mem::take(&mut ctx.satisfied),
    };
    ctx.parents.push(parent);
    ctx.doc_paths.push(nested.full_path.clone());
    // createNestedContext: Scope.NESTED
    let scope = std::mem::replace(&mut ctx.array_scope, false);
    let mut result = parse(ctx);
    ctx.array_scope = scope;
    // parseObjectOrNested: this nested instance is a Lucene document of
    // its own, whose required fields are enforced once it is parsed (the
    // parser on its last token)
    if result.is_ok() {
        result = enforce_required_fields(ctx, &nested.full_path).map_err(|e| failed_to_parse(end, e));
    }
    if result.is_ok() {
        // DocumentParserContext.processArrayOffsets and
        // IgnoredSourceFieldMapper.postParse, for this document's share
        // (they run once the root is parsed; nothing is added to a closed
        // nested document)
        process_flattened_offsets(ctx);
        result = process_array_offsets(ctx).map_err(|e| failed_to_parse(location, e));
        if result.is_ok() && ctx.synthetic && !ctx.ignored_source.is_empty() {
            let entries = std::mem::take(&mut ctx.ignored_source);
            result = add_ignored_source_fields(&mut ctx.fields, ctx.mapping, &entries);
        }
    }
    ctx.doc_paths.pop();
    let parent = ctx.parents.pop().expect("the parent document");
    let mut doc = std::mem::replace(&mut ctx.fields, parent.fields);
    let binary_dv = std::mem::replace(&mut ctx.binary_dv, parent.binary_dv);
    ctx.vectors = parent.vectors;
    ctx.offsets = parent.offsets;
    ctx.flattened_offsets = parent.flattened_offsets;
    ctx.ignored_source = parent.ignored_source;
    ctx.satisfied = parent.satisfied;
    result?;
    // the nested document's TypedContextFields read it (copies included
    // in a parent keep what they read here)
    let depth = ctx.parents.len() + 1;
    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut ctx.pending_contexts).into_iter().partition(|p| p.depth == depth);
    ctx.pending_contexts = rest;
    resolve_contexts(ctx.mapping, &ctx.dynamic, &mut doc, mine)?;
    finish_binary_doc_values(&mut doc, binary_dv);
    // DocumentParser.addFields: not the nested path, the _id, nor (slice
    // indexing) the _routing
    let slice_enabled = ctx.mapping.slice_enabled;
    let copies = || {
        doc.iter().filter(|f| f.name != NESTED_PATH && f.name != "_id" && !(slice_enabled && f.name == "_routing")).cloned()
    };
    if includes.include_in_parent {
        ctx.fields.extend(copies());
    }
    // the parent is the root when no document is left above it; a field
    // included in a root parent is not added twice
    if includes.include_in_root {
        match ctx.parents.first_mut() {
            Some(root) => root.fields.extend(copies()),
            None if !includes.include_in_parent => ctx.fields.extend(copies()),
            None => {}
        }
    }
    ctx.nested_docs.push(doc);
    Ok(())
}

/// SizeFieldMapper.postParse's fields: an IntPoint, sorted numeric doc
/// values and a stored int (sourceToParse.source().originalBytes().length()).
fn size_fields(len: usize) -> [DocField; 2] {
    let value = len as i32;
    let mut field = DocField::new(crate::mapping::size::NAME);
    field.point = Some(((value as u32) ^ 0x8000_0000).to_be_bytes().to_vec());
    field.doc_value = Some(DocValue::SortedNumeric(i64::from(value)));
    let mut stored = DocField::new(crate::mapping::size::NAME);
    stored.stored = Some(StoredW::Int(value));
    [field, stored]
}

/// SequenceIDFields' _seq_no field: a SingleValueLongField (a point and
/// numeric doc values) for POINTS_AND_DOC_VALUES,
/// NumericDocValuesField.indexedField (doc values with a range skip index)
/// for DOC_VALUES_ONLY.
fn seq_no_field(seq_no: i64, doc_values_only: bool) -> DocField {
    let mut field = DocField::new("_seq_no");
    if doc_values_only {
        field.dv_skip_index = true;
    } else {
        field.point = Some(long_to_sortable_bytes(seq_no));
    }
    field.doc_value = Some(DocValue::Numeric(seq_no));
    field
}

/// SequenceIDFields.tombstone(seqNoIndexOptions).addFields after
/// updateSeqID: _seq_no, _primary_term, _tombstone.
fn tombstone_seq_fields(seq_no: i64, primary_term: i64, seq_no_doc_values_only: bool) -> Vec<DocField> {
    let seq = seq_no_field(seq_no, seq_no_doc_values_only);
    let mut term = DocField::new("_primary_term");
    term.doc_value = Some(DocValue::Numeric(primary_term));
    let mut tombstone = DocField::new("_tombstone");
    tombstone.doc_value = Some(DocValue::Numeric(1));
    vec![seq, term, tombstone]
}

/// ParsedDocument.deleteTombstone for a standard index (indexed and stored
/// _id), with the engine's sequence number, primary term and version set.
/// The engine appends the soft-deletes marker.
pub fn delete_tombstone(id: &str, seq: &SeqNos, seq_no_doc_values_only: bool) -> Vec<DocField> {
    let mut fields = tombstone_seq_fields(seq.seq_no, seq.primary_term, seq_no_doc_values_only);
    let mut version = DocField::new("_version");
    version.doc_value = Some(DocValue::Numeric(seq.version));
    fields.push(version);
    fields.push(standard_id_field(id));
    fields
}

/// ProvidedIdFieldMapper.standardIdField: the uid indexed and stored.
fn standard_id_field(id: &str) -> DocField {
    let uid = es_codec::uid::encode_id(id);
    let mut id_field = DocField::new("_id");
    id_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(uid.clone())));
    id_field.stored = Some(StoredW::Bin(uid));
    id_field
}

/// The `_id` field of the index `mapping` belongs to: standardIdField, or
/// in Mode.COLUMNAR columnarIdField (the uid indexed, docs only, and kept
/// in binary doc values instead of a stored field).
fn provided_id_field(mapping: &Mapping, id: &str) -> DocField {
    if !mapping.columnar_id() {
        return standard_id_field(id);
    }
    let uid = es_codec::uid::encode_id(id);
    let mut id_field = DocField::new("_id");
    id_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(uid.clone())));
    id_field.doc_value = Some(DocValue::Binary(uid));
    id_field
}

/// RoutingFieldMapper.addRoutingField: sorted doc values with a skip index
/// (SortedDocValuesField.indexedField: nothing indexed or stored, no
/// _field_names entry), else StringField(_routing, routing, Store.YES) and
/// its _field_names entry.
fn routing_fields(mapping: &Mapping, routing: &str) -> Vec<DocField> {
    let mut routing_field = DocField::new("_routing");
    if mapping.routing_doc_values() {
        routing_field.doc_value = Some(DocValue::Sorted(routing.as_bytes().to_vec()));
        routing_field.dv_skip_index = true;
        return vec![routing_field];
    }
    routing_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(routing.as_bytes().to_vec())));
    routing_field.stored = Some(StoredW::Str(routing.to_string()));
    let mut names = DocField::new("_field_names");
    names.invert = Some((IndexOptions::Docs, true, InvertValue::Term(b"_routing".to_vec())));
    vec![routing_field, names]
}

/// SliceIdFieldMapper.preParse: the slice-free search term, the compound
/// term (the engine's uid), and the compound kept as a stored field, or as
/// binary doc values when the index uses columnar ids by default.
fn slice_id_fields(mapping: &Mapping, id: &str, slice: &str) -> [DocField; 3] {
    let compound = crate::slice::encode_compound_id(id, slice);
    let mut search = DocField::new("_id");
    search.invert = Some((IndexOptions::Docs, true, InvertValue::Term(crate::slice::search_term(id))));
    let mut term = DocField::new("_id");
    term.invert = Some((IndexOptions::Docs, true, InvertValue::Term(compound.clone())));
    let mut value = DocField::new("_id");
    if mapping.columnar_id() {
        value.doc_value = Some(DocValue::Binary(compound));
    } else {
        value.stored = Some(StoredW::Bin(compound));
    }
    [search, term, value]
}

/// SliceKeyFieldMapper.postParse's field: SortedDocValuesField.indexedField
/// of the slice key.
fn slice_key_field(slice: &str) -> DocField {
    let mut key = DocField::new(crate::slice::SLICE_KEY_FIELD_NAME);
    key.doc_value = Some(DocValue::Sorted(crate::slice::encode_slice_key(slice)));
    key.dv_skip_index = true;
    key
}

/// ParsedDocument.deleteTombstone for the index `mapping` belongs to: a
/// time_series index with synthetic ids writes the synthetic _id and the
/// doc values it is read back from. Err for an id too short to be one.
pub fn delete_tombstone_in(mapping: &Mapping, id: &str, seq: &SeqNos) -> Result<Vec<DocField>, DocError> {
    let Some(ts) = mapping.time_series.as_ref().filter(|ts| ts.synthetic_id) else {
        let mut fields = tombstone_seq_fields(seq.seq_no, seq.primary_term, mapping.seq_no_doc_values_only);
        let mut version = DocField::new("_version");
        version.doc_value = Some(DocValue::Numeric(seq.version));
        fields.push(version);
        fields.push(provided_id_field(mapping, id));
        return Ok(fields);
    };
    let uid = es_codec::uid::encode_id(id);
    let Some((tsid, timestamp, hash)) = crate::time_series::split_synthetic_uid(&uid) else {
        return Err(DocError::iae(format!("invalid id [{id}] for index [{}] in time_series mode", ts.index)));
    };
    let mut fields = tombstone_seq_fields(seq.seq_no, seq.primary_term, mapping.seq_no_doc_values_only);
    let mut version = DocField::new("_version");
    version.doc_value = Some(DocValue::Numeric(seq.version));
    fields.push(version);
    fields.push(synthetic_id_field(uid));
    let hash_uid = es_codec::uid::encode_id(&crate::time_series::encode_routing_hash(hash));
    fields.extend(synthetic_id_doc_values(&tsid, timestamp, &hash_uid, mapping.doc_values_skipper));
    Ok(fields)
}

/// ParsedDocument.noopTombstone (the index's seqNoIndexOptions): the
/// reason is stored raw in _source; the engine sets version 1 (a dense
/// _version column) and appends the soft-deletes marker.
pub fn noop_tombstone(mapping: &Mapping, reason: &str, seq_no: i64, primary_term: i64) -> Vec<DocField> {
    let mut fields = tombstone_seq_fields(seq_no, primary_term, mapping.seq_no_doc_values_only);
    let mut version = DocField::new("_version");
    version.doc_value = Some(DocValue::Numeric(1));
    fields.push(version);
    let mut source = DocField::new("_source");
    source.stored = Some(StoredW::Bin(reason.as_bytes().to_vec()));
    fields.push(source);
    fields
}

fn object_name(o: &ObjectMapping) -> &str {
    if o.full_path.is_empty() {
        "_doc"
    } else {
        &o.full_path
    }
}

/// String.length(): UTF-16 units
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// NameValue.fromContext's parent offset for a field of the object at
/// `parent` (`""` for the root): where the parent's path and its dot end.
fn offset_in(parent: &str) -> usize {
    if parent.is_empty() {
        0
    } else {
        utf16_len(parent) + 1
    }
}

/// The parent offset of a mapper at `full` (path.lastIndexOf(leafName)):
/// below an object with subobjects false the leaf name holds dots, so the
/// parent is that object; else the name ends at the last dot (a parent
/// this document creates is not in the mapping yet).
fn offset_of(mapping: &Mapping, full: &str) -> usize {
    let mut o = &mapping.root;
    let mut rest = full;
    while let Some((Mapper::Object(child), next)) = o.step(rest) {
        if next.is_empty() {
            break;
        }
        o = child;
        rest = next;
    }
    if o.subobjects_disabled() {
        return offset_in(&o.full_path);
    }
    full.rfind('.').map_or(0, |i| utf16_len(&full[..i]) + 1)
}

/// The value the parser hands a mapper for a dotted key's remaining
/// parts: DotExpandingXContentParser turns "a.b": v into {"b": v} below
/// "a" (the made-up tokens located at the key).
fn expanded(node: &Node, rest: &[&str]) -> Node {
    let (line, column) = node.key.unwrap_or((node.line, node.column));
    let mut inner = node.clone();
    for p in rest.iter().rev() {
        inner = Node { val: JVal::Obj(vec![(p.to_string(), inner)]), line, column, end: node.end, key: None, expanded: true };
    }
    inner
}

/// What a capture copies for a dotted key's remaining parts: a copy turns
/// dot expansion off (DocumentParserContext.encodeFlattenedToken,
/// XContentDataHelper.cloneSubContext), so DotExpandingXContentParser
/// names the rest of the key as one field: "a.b.c": v captured at "a" is
/// {"b.c": v}.
fn collapsed(node: &Node, rest: &[&str]) -> Node {
    if rest.is_empty() {
        return node.clone();
    }
    let (line, column) = node.key.unwrap_or((node.line, node.column));
    Node { val: JVal::Obj(vec![(rest.join("."), node.clone())]), line, column, end: node.end, key: None, expanded: true }
}

/// The synthetic_source_keep mode in force for a mapper
/// (FallbackPostMapper.effectiveKeepMode).
fn keep_mode(own: Option<SourceKeepMode>, ctx: &Ctx) -> SourceKeepMode {
    own.unwrap_or(ctx.keep_default)
}

/// DocumentParserContext.addIgnoredFieldFromContext: the value copied as
/// it is (a JSON builder's bytes) under `name`, then parsed by `parse`
/// with nothing below it captured again.
fn precaptured(
    ctx: &mut Ctx,
    name: &str,
    parent_offset: usize,
    node: &Node,
    parse: impl FnOnce(&mut Ctx) -> Result<(), DocError>,
) -> Result<(), DocError> {
    if !ctx.can_add_ignored() {
        return parse(ctx);
    }
    let mut copy = String::new();
    json::copy_structure(node, &mut copy);
    ctx.add_ignored_source(name, parent_offset, xcontent_data::encode_json(&copy));
    ctx.recorded = true;
    let result = parse(ctx);
    ctx.recorded = false;
    result
}

fn parse_object(ctx: &mut Ctx, obj: &ObjectMapping, entries: &[(String, Node)], inherited: Dynamic) -> Result<(), DocError> {
    // parseObject: the object is its values' immediate parent
    let parent = std::mem::replace(&mut ctx.array_parent, false);
    let result = within(ctx, obj, |ctx| parse_object_entries(ctx, obj, entries, inherited));
    ctx.array_parent = parent;
    result
}

/// DocumentParser.doParseObject: below an object with subobjects false
/// the parser is within a leaf object.
fn within<T>(ctx: &mut Ctx, obj: &ObjectMapping, parse: impl FnOnce(&mut Ctx) -> T) -> T {
    let old = ctx.no_dots;
    ctx.no_dots |= obj.subobjects_disabled();
    let result = parse(ctx);
    ctx.no_dots = old;
    result
}

fn parse_object_entries(
    ctx: &mut Ctx,
    obj: &ObjectMapping,
    entries: &[(String, Node)],
    inherited: Dynamic,
) -> Result<(), DocError> {
    let dynamic = obj.dynamic.unwrap_or(inherited);
    for (key, node) in entries {
        // the parser stands on the field name when either check fails
        let at = node.key_location();
        let parts = if ctx.no_dots {
            // innerParseObject's own check (the parser expands nothing)
            if key.is_empty() {
                return Err(failed_to_parse(&at, DocError::iae("Field name cannot be an empty string")));
            }
            vec![key.as_str()]
        } else {
            expand_dots(key).map_err(|reason| failed_to_parse(&at, DocError::iae(reason)))?
        };
        // DocumentParser.innerParseObject: throwFieldNameBlank
        if parts.len() == 1 && java_is_blank(parts[0]) {
            let path = if obj.full_path.is_empty() { parts[0].to_string() } else { format!("{}.{}", obj.full_path, parts[0]) };
            return Err(DocError::parsing(&at, format!("Field name cannot contain only whitespace: [{path}]")));
        }
        parse_path(ctx, obj, &parts, node, dynamic)?;
    }
    Ok(())
}

/// DotExpandingXContentParser.expandDots: the path a field name stands
/// for ("a.b": v is {"a": {"b": v}}; trailing dots are dropped, so "a."
/// is "a"), or the IllegalArgumentException the name raises.
fn expand_dots(field: &str) -> Result<Vec<&str>, String> {
    if field.is_empty() {
        return Err("field name cannot be an empty string".into());
    }
    if !field.contains('.') {
        return Ok(vec![field]);
    }
    let list: Vec<&str> = field.split('.').collect();
    let mut size = list.len();
    while size > 0 && list[size - 1].is_empty() {
        size -= 1;
    }
    if size == 0 {
        return Err("field name cannot contain only dots".into());
    }
    // throwOnBlankOrEmptyPart
    for part in &list[..size] {
        if java_is_blank(part) {
            return Err(if part.is_empty() {
                format!("field name cannot contain only whitespace: ['{field}']")
            } else {
                format!("field name starting or ending with a [.] makes object resolution ambiguous: [{field}]")
            });
        }
    }
    Ok(list[..size].to_vec())
}

/// String.isBlank: empty, or nothing but Character.isWhitespace
fn java_is_blank(s: &str) -> bool {
    s.chars().all(|c| {
        matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\u{1C}'..='\u{1F}' | ' ' | '\u{1680}' | '\u{2000}'..='\u{2006}'
            | '\u{2008}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{205F}' | '\u{3000}')
    })
}

fn parse_path(ctx: &mut Ctx, obj: &ObjectMapping, parts: &[&str], node: &Node, dynamic: Dynamic) -> Result<(), DocError> {
    // DotExpandingXContentParser: the rest of a dotted key that reaches
    // an object with subobjects false is one name
    if ctx.no_dots && parts.len() > 1 {
        let joined = parts.join(".");
        return parse_path(ctx, obj, &[joined.as_str()], node, dynamic);
    }
    if obj.subobjects_disabled() {
        return parse_flat(ctx, obj, parts[0], node, dynamic);
    }
    // Mapping.findMetadataOrRootMapper: at the root, a metadata field's
    // name reaches that field's mapper (a dotted key's made-up object too)
    if obj.full_path.is_empty() {
        if let Some(name) = root_metadata_mapper(parts[0]) {
            return match parts.len() {
                1 => parse_metadata(ctx, name, node),
                _ => parse_metadata(ctx, name, &expanded(node, &parts[1..])),
            };
        }
    }
    match obj.properties.get(parts[0]) {
        Some(m) => parse_mapped(ctx, m, &parts[1..], node, dynamic, false),
        None => parse_unmapped(ctx, obj, parts[0], &parts[1..], node, dynamic, false),
    }
}

/// DocCountFieldMapper.NAME
pub const DOC_COUNT: &str = "_doc_count";
/// SourceFieldMapper.RECOVERY_SOURCE_NAME
pub const RECOVERY_SOURCE: &str = "_recovery_source";

/// The metadata field mapper a root key names: those MappingLookup holds
/// for an index outside the time_series mode (a time_series index's
/// documents are refused before parsing, so its _tsid and
/// _ts_routing_hash mappers are not among them; under those names a
/// document's values are ordinary fields).
fn root_metadata_mapper(name: &str) -> Option<&'static str> {
    if name == crate::mapping::size::NAME && crate::mapping::size::installed() {
        return Some(crate::mapping::size::NAME);
    }
    crate::mapping::METADATA_FIELDS.iter().copied().find(|m| *m == name && !matches!(*m, "_tsid" | "_ts_routing_hash"))
}

/// FieldMapper.parse of a metadata field mapper. An array reaches it one
/// element at a time (DocumentParser.parseArrayElements: no metadata
/// mapper parses arrays whole); a failure is wrapped as any field's
/// (rethrowAsDocumentParsingException), the type name being the field's.
fn parse_metadata(ctx: &mut Ctx, name: &str, node: &Node) -> Result<(), DocError> {
    if let JVal::Arr(items) = &node.val {
        for item in items {
            parse_metadata(ctx, name, item)?;
        }
        return Ok(());
    }
    metadata_create_field(ctx, name, node).map_err(|cause| {
        let mut e = DocError::parsing(
            &node.end_location(),
            format!(
                "failed to parse field [{name}] of type [{name}] in {}. Preview of field's value: '{}'",
                ctx.document_description(),
                preview(&node.val)
            ),
        );
        e.caused_by = Some(Box::new(cause));
        e
    })
}

/// MetadataFieldMapper.parseCreateField: a metadata field takes no value
/// from the document. DocCountFieldMapper's is the exception: the number
/// of documents the document stands for (aggregations count it as that
/// many), a positive int given once, kept as a numeric doc value (indices
/// created on or after DOC_COUNT_FIELD_USES_NUMERIC_DOC_VALUES).
fn metadata_create_field(ctx: &mut Ctx, name: &str, node: &Node) -> Result<(), DocError> {
    if name != DOC_COUNT {
        return Err(DocError::parsing(
            &node.location(),
            format!("Field [{name}] is a metadata field and cannot be added inside a document. Use the index API request parameters."),
        ));
    }
    // XContentParserUtils.ensureExpectedToken
    let JVal::Num { raw, is_int } = &node.val else {
        return Err(DocError::parsing_at(
            node,
            format!("Failed to parse object: expecting token of type [VALUE_NUMBER] but found [{}]", node.val.token_name()),
        ));
    };
    // context.doc().getByKey: one value per document
    if ctx.fields.iter().any(|f| f.name == DOC_COUNT) {
        return Err(DocError::iae(format!("Arrays are not allowed for field [{DOC_COUNT}].")));
    }
    // parser.intValue(false)
    let value = integer_from_number(raw, *is_int, false, NumberType::Integer, &node.location())?;
    if value <= 0 {
        return Err(DocError::iae(format!("Field [{DOC_COUNT}] must be a positive integer. Value [{value}] is not allowed.")));
    }
    let mut field = DocField::new(DOC_COUNT);
    field.doc_value = Some(DocValue::Numeric(value));
    ctx.fields.push(field);
    Ok(())
}

/// A value for a mapper. `rest` is what remains of a dotted key
/// (DotExpandingXContentParser: "a.b": v is {"a": {"b": v}}, its made-up
/// tokens located at the key, the closing ones at the value's last token).
/// `in_array`: the value is an array element.
fn parse_mapped(
    ctx: &mut Ctx,
    m: &Mapper,
    rest: &[&str],
    node: &Node,
    dynamic: Dynamic,
    in_array: bool,
) -> Result<(), DocError> {
    match m {
        // a disabled object skips everything below it (kept whole in
        // _ignored_source: FallbackPostMapper.captureParent)
        Mapper::Object(child) if !rest.is_empty() && !child.enabled => {
            let value = xcontent_data::encode_token(&collapsed(node, rest));
            ctx.add_ignored_source(&child.full_path, offset_of(ctx.mapping, &child.full_path), value);
            Ok(())
        }
        Mapper::Object(child) if !rest.is_empty() => {
            let d = child.dynamic.unwrap_or(dynamic);
            // the made-up object of a dotted key is a nested document of
            // its own, its start token located at the key
            let parse = |ctx: &mut Ctx| {
                if child.is_nested() {
                    let (line, column) = node.key.unwrap_or((node.line, node.column));
                    in_nested_doc(ctx, child, &format!("{line}:{column}"), &node.end_location(), |ctx| {
                        within(ctx, child, |ctx| parse_path(ctx, child, rest, node, d))
                    })
                } else {
                    within(ctx, child, |ctx| parse_path(ctx, child, rest, node, d))
                }
            };
            if captures_object(ctx, child) {
                return precaptured(ctx, &child.full_path, offset_of(ctx.mapping, &child.full_path), &collapsed(node, rest), parse);
            }
            parse(ctx)
        }
        // a dotted key below a leaf: ES hands the leaf an object
        Mapper::Leaf(f) if !rest.is_empty() => parse_leaf(ctx, f, &expanded(node, rest), &collapsed(node, rest)),
        Mapper::Object(child) => parse_object_value(ctx, child, node, dynamic, in_array),
        Mapper::Leaf(f) => parse_leaf(ctx, f, node, node),
        Mapper::Alias(a) => write_to_alias(ctx, a, node),
    }
}

/// parseObjectOrField on a FieldAliasMapper (throwOnCopyToOnFieldAlias):
/// any value fails, where the parser stands; an array's elements are
/// parsed one by one (parseArrayElements), so its first element fails and
/// an empty array passes.
fn write_to_alias(ctx: &Ctx, a: &crate::mapping::AliasMapping, node: &Node) -> Result<(), DocError> {
    match &node.val {
        JVal::Arr(items) => match items.first() {
            Some(first) => write_to_alias(ctx, a, first),
            None => Ok(()),
        },
        _ => Err(DocError::parsing(
            &node.location(),
            format!("Cannot {} to a field alias [{}].", if ctx.in_copy_to { "copy" } else { "write" }, a.full_path),
        )),
    }
}

/// A value for an object mapper: an object, null, or an array of those.
fn parse_object_value(
    ctx: &mut Ctx,
    child: &ObjectMapping,
    node: &Node,
    dynamic: Dynamic,
    in_array: bool,
) -> Result<(), DocError> {
    // parseObjectOrNested skips a disabled object's value before looking
    // at it: an object, a concrete value, or (element by element, through
    // parseArrayElements) an array of anything
    if !child.enabled {
        // kept whole in _ignored_source (captureParent, or capture of the
        // whole array in parseArrayElements), Reason.OBJECT_DISABLED
        ctx.add_ignored_source(&child.full_path, offset_of(ctx.mapping, &child.full_path), xcontent_data::encode_token(node));
        return Ok(());
    }
    // synthetic_source_keep keeps the object (or the array of them) as sent
    // (captureScope): all keeps every one; arrays keeps an array of
    // non-nested objects (parseArrayElements: FieldContext.forArrayElements
    // of an object), and an object inside such an array
    // (parseObjectOrNested)
    let keep = keep_mode(child.source_keep, ctx);
    let capture = match &node.val {
        JVal::Null => false,
        JVal::Arr(_) => keep == SourceKeepMode::All || (keep == SourceKeepMode::Arrays && !child.is_nested()),
        _ => captures_object(ctx, child),
    };
    if capture {
        return precaptured(ctx, &child.full_path, offset_of(ctx.mapping, &child.full_path), node, |ctx| {
            parse_object_contents(ctx, child, node, dynamic, in_array)
        });
    }
    parse_object_contents(ctx, child, node, dynamic, in_array)
}

/// parseObjectOrNested: an object kept whole in _ignored_source, under
/// synthetic_source_keep all, or arrays inside an array of objects.
fn captures_object(ctx: &Ctx, child: &ObjectMapping) -> bool {
    match keep_mode(child.source_keep, ctx) {
        SourceKeepMode::All => true,
        SourceKeepMode::Arrays => ctx.array_scope,
        SourceKeepMode::None => false,
    }
}

fn parse_object_contents(
    ctx: &mut Ctx,
    child: &ObjectMapping,
    node: &Node,
    dynamic: Dynamic,
    in_array: bool,
) -> Result<(), DocError> {
    match &node.val {
        JVal::Null => Ok(()),
        JVal::Obj(entries) if child.is_nested() => in_nested_doc(ctx, child, &node.location(), &node.end_location(), |ctx| {
            parse_object(ctx, child, entries, child.dynamic.unwrap_or(dynamic))
        }),
        JVal::Obj(entries) => parse_object(ctx, child, entries, child.dynamic.unwrap_or(dynamic)),
        JVal::Arr(items) => {
            // parseArray: the array is its elements' immediate parent;
            // maybeCloneForArray: the elements of an array of non-nested
            // objects are in the array scope
            let parent = std::mem::replace(&mut ctx.array_parent, true);
            let scope = ctx.array_scope;
            if ctx.can_add_ignored() && !child.is_nested() {
                ctx.array_scope = true;
            }
            let result = items.iter().try_for_each(|item| {
                count_array_object(ctx, item)?;
                parse_object_value(ctx, child, item, dynamic, true)
            });
            ctx.array_scope = scope;
            ctx.array_parent = parent;
            result
        }
        // the field name is the parser's current name, which a value
        // inside an array does not have
        _ => Err(DocError::parsing(
            &node.location(),
            format!(
                "object mapping for [{}] tried to parse field [{}] as object, but found a concrete value",
                child.full_path,
                if in_array { "null" } else { child.full_path.rsplit('.').next().unwrap_or_default() }
            ),
        )),
    }
}

/// A value at `name` (dots and all) of an object with subobjects false:
/// its mapper's, unless that is a field that does not parse objects and
/// the value is an object, whose fields then are the object's own, named
/// below `name` (DocumentParser.shouldFlattenObject); an unmapped object
/// whose name prefixes mapped fields is flattened the same way, as are
/// the elements of an unmapped array whose name does (parseArray).
fn parse_flat(ctx: &mut Ctx, obj: &ObjectMapping, name: &str, node: &Node, dynamic: Dynamic) -> Result<(), DocError> {
    match (obj.properties.get(name), &node.val) {
        (Some(Mapper::Leaf(f)), JVal::Obj(entries)) if !parses_object(f) => {
            flatten_entries(ctx, obj, name, entries, node, dynamic)?;
            // parseObjectOrField: the parser stands on the object's end
            if !ctx.in_copy_to && !f.copy_to.is_empty() {
                return Err(copy_of_object(f, node));
            }
            Ok(())
        }
        (Some(m), _) => parse_mapped(ctx, m, &[], node, dynamic, false),
        (None, JVal::Obj(entries)) if has_mapped_prefix(obj, name) => flatten_entries(ctx, obj, name, entries, node, dynamic),
        (None, JVal::Arr(items)) if has_mapped_prefix(obj, name) => {
            let parent = std::mem::replace(&mut ctx.array_parent, true);
            let result = items.iter().try_for_each(|item| {
                count_array_object(ctx, item)?;
                parse_flat(ctx, obj, name, item, dynamic)
            });
            ctx.array_parent = parent;
            result
        }
        // parseObjectDynamic does not skip it under dynamic false: its
        // fields are flattened, each meets the dynamic setting itself
        (None, JVal::Obj(entries)) => parse_flat_object(ctx, obj, name, entries, node, dynamic),
        (None, _) => parse_unmapped(ctx, obj, name, &[], node, dynamic, false),
    }
}

/// FieldMapper.supportsParsingObject: the field types that take an object
/// as a value.
fn parses_object(f: &FieldMapping) -> bool {
    matches!(
        f.kind,
        LeafKind::GeoPoint { .. } | LeafKind::Flattened(_) | LeafKind::Range { .. } | LeafKind::Completion(_) | LeafKind::SparseVector(_)
    )
}

/// ObjectMapper.hasMappedFieldsWithPrefix: a field of the object is named
/// below `prefix`.
fn has_mapped_prefix(obj: &ObjectMapping, prefix: &str) -> bool {
    let below = format!("{prefix}.");
    obj.properties.range(below.clone()..).next().is_some_and(|(k, _)| k.starts_with(&below))
}

/// DocumentParser.parseObjectOrNested with a flat parent name: the
/// object's fields are parsed as the parent object's, each name prefixed.
/// The parent is the context's object, so below a nested object (with
/// subobjects false) the object's fields are a nested document of that
/// object of their own, as Elasticsearch writes them.
fn flatten_entries(
    ctx: &mut Ctx,
    obj: &ObjectMapping,
    prefix: &str,
    entries: &[(String, Node)],
    node: &Node,
    dynamic: Dynamic,
) -> Result<(), DocError> {
    let parse = |ctx: &mut Ctx| {
        let parent = std::mem::replace(&mut ctx.array_parent, false);
        let result = entries.iter().try_for_each(|(key, node)| parse_flat(ctx, obj, &format!("{prefix}.{key}"), node, dynamic));
        ctx.array_parent = parent;
        result
    };
    if obj.is_nested() {
        return in_nested_doc(ctx, obj, &node.location(), &node.end_location(), parse);
    }
    parse(ctx)
}

/// parseObjectDynamic below an object with subobjects false: strict
/// refuses it; else only an object template is looked for, and one that
/// maps a field (geo_point, flattened) creates it; a nested template is
/// refused, and anything else (no template, an object one, dynamic
/// runtime or false) flattens the object into its parent.
fn parse_flat_object(
    ctx: &mut Ctx,
    obj: &ObjectMapping,
    name: &str,
    entries: &[(String, Node)],
    node: &Node,
    dynamic: Dynamic,
) -> Result<(), DocError> {
    let location = node.location();
    let full = if obj.full_path.is_empty() { name.to_string() } else { format!("{}.{name}", obj.full_path) };
    // DocumentParserContext.resolveDynamic: a prefix of a strictly
    // columnar index may set its own
    let dynamic = ctx.mapping.resolve_dynamic(&full, dynamic);
    if dynamic == Dynamic::Strict {
        return parse_unmapped(ctx, obj, name, &[], node, dynamic, false);
    }
    if dynamic != Dynamic::Runtime {
        match ctx.template_mapper(&full, name, XContentFieldType::Object, None, &location)? {
            Some(Mapper::Object(o)) if o.is_nested() => {
                return Err(DocError::parsing(
                    &location,
                    format!("Tried to add nested object [{name}] to object [{}] which does not support subobjects", object_name(obj)),
                ));
            }
            Some(Mapper::Leaf(_) | Mapper::Alias(_)) => {
                let Some(m) = dynamic_object(ctx, &full, &location, dynamic, obj, node, &[])? else {
                    return Ok(());
                };
                return parse_mapped(ctx, &m, &[], node, dynamic, false);
            }
            Some(Mapper::Object(_)) | None => {}
        }
    }
    // parseObjectDynamic captures a dynamic runtime object's scope before
    // it flattens it
    if dynamic == Dynamic::Runtime {
        return runtime_scope(ctx, &full, &obj.full_path, node, &[], |ctx| flatten_entries(ctx, obj, name, entries, node, dynamic));
    }
    flatten_entries(ctx, obj, name, entries, node, dynamic)
}

/// A value at a path the parent's mapping does not hold (parseObjectDynamic,
/// parseArrayDynamic, parseNullValue, parseDynamicValue): strict rejects
/// it, false skips it, true maps it with the mapper this document already
/// created for the path or with a new one. Nulls and empty arrays create
/// nothing; an array is its elements, one by one.
fn parse_unmapped(
    ctx: &mut Ctx,
    obj: &ObjectMapping,
    name: &str,
    rest: &[&str],
    node: &Node,
    dynamic: Dynamic,
    in_array: bool,
) -> Result<(), DocError> {
    // the current token: a made-up object of a dotted key, or the value
    let location = if rest.is_empty() { node.location() } else { node.key_location() };
    // getLeafMapper: a value, an array of them or a null at the path of a
    // runtime field the mapping defines is not mapped nor indexed (the
    // NoOpFieldMapper, whose array parseNonDynamicArray hands it value by
    // value); concrete fields take precedence, as this document's own
    // dynamic ones do
    if rest.is_empty() && !matches!(node.val, JVal::Obj(_)) {
        let full = if obj.full_path.is_empty() { name.to_string() } else { format!("{}.{name}", obj.full_path) };
        if ctx.dynamic.get(&full).is_none() && ctx.mapping.is_runtime_field(&full) {
            // parseArrayElements hands the NoOpFieldMapper an array's
            // values one by one (getLeafMapper sees the mapping's mappers
            // only), but parses an object element as an object, which may
            // map the path dynamically; the document, parsed again under
            // the updated mapping, then fails at its first value
            if let JVal::Arr(items) = &node.val {
                for item in items {
                    if holds_object(item) {
                        parse_unmapped(ctx, obj, name, &[], item, dynamic, true)?;
                    } else {
                        capture_runtime_value(ctx, &full, &obj.full_path, item);
                    }
                }
                return Ok(());
            }
            capture_runtime_value(ctx, &full, &obj.full_path, node);
            return Ok(());
        }
    }
    // DocumentParserContext.resolveDynamic
    let dynamic = match obj.full_path.as_str() {
        "" => ctx.mapping.resolve_dynamic(name, dynamic),
        parent => ctx.mapping.resolve_dynamic(&format!("{parent}.{name}"), dynamic),
    };
    match dynamic {
        Dynamic::Strict => {
            return Err(DocError::new(
                "strict_dynamic_mapping_exception",
                format!(
                    "[{location}] mapping set to strict, dynamic introduction of [{name}] within [{}] is not allowed",
                    object_name(obj)
                ),
            ))
        }
        Dynamic::False => {
            let full = if obj.full_path.is_empty() { name.to_string() } else { format!("{}.{name}", obj.full_path) };
            // parseObjectDynamic and parseDynamicValue (not parseArrayDynamic
            // or parseNullValue) check the routing path
            if !rest.is_empty() || !matches!(node.val, JVal::Null | JVal::Arr(_)) {
                ctx.fail_if_matches_routing_path(&obj.full_path, &full, &location)?;
            }
            // kept in _ignored_source (Reason.DYNAMIC_DISABLED); a null
            // (parseNullValue) is not
            if !rest.is_empty() || !matches!(node.val, JVal::Null) {
                let value = xcontent_data::encode_token(&collapsed(node, rest));
                ctx.add_ignored_source(&full, offset_in(&obj.full_path), value);
            }
            return Ok(());
        }
        Dynamic::True | Dynamic::Runtime => {}
    }
    let full = if obj.full_path.is_empty() { name.to_string() } else { format!("{}.{name}", obj.full_path) };
    if !rest.is_empty() {
        let runtime = dynamic == Dynamic::Runtime && ctx.dynamic.get(&full).is_none();
        let Some(m) = dynamic_object(ctx, &full, &location, dynamic, obj, node, rest)? else {
            return Ok(());
        };
        if runtime {
            return runtime_scope(ctx, &full, &obj.full_path, node, rest, |ctx| parse_mapped(ctx, &m, rest, node, dynamic, false));
        }
        return parse_mapped(ctx, &m, rest, node, dynamic, false);
    }
    match &node.val {
        JVal::Null => Ok(()),
        JVal::Arr(items) => {
            // parseArray: a mapper this document created for the path that
            // takes arrays whole gets the array; else parseArrayDynamic: an
            // object template's mapper that takes arrays whole (geo_point,
            // dense_vector) is created for it, any other template's mapper
            // is only built and the elements are parsed one by one
            if let Some(m) = ctx.dynamic.get(&full).filter(|m| parses_array_value(m)) {
                return parse_mapped(ctx, &m, &[], node, dynamic, in_array);
            }
            if ctx.dynamic.get(&full).is_none() {
                match ctx.template_mapper(&full, name, XContentFieldType::Object, None, &location)? {
                    Some(m) if parses_array_value(&m) => {
                        let Some(m) = ctx.add_dynamic(&full, m, &location, &obj.full_path, node, rest)? else {
                            return Ok(());
                        };
                        return parse_mapped(ctx, &m, &[], node, dynamic, in_array);
                    }
                    Some(_) => {}
                    // parseArrayDynamic without a template: once no field
                    // fits the budget, the array is kept whole
                    None if ctx.dynamic.limits.ignore_dynamic_beyond_limit && ctx.dynamic.budget_exhausted() => {
                        ctx.add_ignored_source(&full, offset_in(&obj.full_path), xcontent_data::encode_token(node));
                        ctx.add_ignored(&full);
                        return Ok(());
                    }
                    // the same for a name beyond the field name length
                    // limit (Reason.FIELD_NAME_TOO_LONG)
                    None if ctx.dynamic.limits.ignore_dynamic_names_beyond_limit && ctx.dynamic.limits.name_too_long(name) => {
                        ctx.add_ignored_source(&full, offset_in(&obj.full_path), xcontent_data::encode_token(node));
                        ctx.add_ignored(&full);
                        return Ok(());
                    }
                    None => {}
                }
            }
            let mut values = 0;
            let parent = std::mem::replace(&mut ctx.array_parent, true);
            for item in items {
                if !matches!(item.val, JVal::Null | JVal::Arr(_) | JVal::Obj(_)) {
                    values += 1;
                }
                count_array_object(ctx, item)?;
                parse_unmapped(ctx, obj, name, rest, item, dynamic, true)?;
            }
            ctx.array_parent = parent;
            // DocumentParser.postProcessDynamicArrayMapping (not for a
            // field a template mapped): the float field this array created
            // is replaced by a dense_vector field of its length (a new
            // DenseVectorFieldMapper.Builder with its defaults); the
            // operation runs again once the mapping holds it
            let min_dims = if ctx.mapping.mode.vectordb { DENSE_VECTOR_MIN_DIMS_VECTORDB } else { DENSE_VECTOR_MIN_DIMS };
            if (min_dims..=DENSE_VECTOR_MAX_DIMS).contains(&values)
                && !ctx.dynamic.from_template.contains(&full)
                && !ctx.is_copy_to_destination(&full)
            {
                if let Some(Mapper::Leaf(FieldMapping { kind: LeafKind::FloatingPoint { ty: FloatType::Float, .. }, .. })) =
                    ctx.dynamic.get(&full).as_deref()
                {
                    // the builder's defaults are the index mode's: bfloat16
                    // elements in a vectordb mode, unindexed in a strictly
                    // columnar one that is not search-optimized
                    let def = serde_json::json!({ "type": "dense_vector", "dims": values });
                    let mode = &ctx.mapping.mode;
                    let mapper =
                        crate::mapping::mapper_from_definition_in_mode(&full, &def, &ctx.mapping.analysis, mode.columnar, mode.vectordb)
                            .unwrap_or_else(|e| panic!("dynamic mapper definition {def} is invalid: {}", e.reason));
                    ctx.dynamic.add_update(&full, mapper);
                }
            }
            Ok(())
        }
        JVal::Obj(entries) if obj.subobjects_disabled() => parse_flat_object(ctx, obj, name, entries, node, dynamic),
        JVal::Obj(_) => {
            let runtime = dynamic == Dynamic::Runtime && ctx.dynamic.get(&full).is_none();
            let Some(m) = dynamic_object(ctx, &full, &location, dynamic, obj, node, rest)? else {
                return Ok(());
            };
            if runtime {
                return runtime_scope(ctx, &full, &obj.full_path, node, &[], |ctx| parse_mapped(ctx, &m, &[], node, dynamic, in_array));
            }
            parse_mapped(ctx, &m, &[], node, dynamic, in_array)
        }
        _ => {
            let m = match ctx.dynamic.get(&full) {
                Some(m) => m,
                None => {
                    // parseDynamicValue: under dynamic runtime the value is
                    // kept in _ignored_source (Reason.DYNAMIC_RUNTIME) first
                    if dynamic == Dynamic::Runtime {
                        ctx.add_ignored_source(&full, offset_in(&obj.full_path), xcontent_data::encode_token(node));
                    }
                    match ctx.dynamic_leaf(&full, name, node, &location, dynamic, obj)? {
                        Ok(mapper) => match ctx.add_dynamic(&full, mapper, &location, &obj.full_path, node, rest)? {
                            Some(m) => m,
                            // createDynamicFieldFromValue false
                            None => return ctx.fail_if_matches_routing_path(&obj.full_path, &full, &location),
                        },
                        // a runtime field: not indexed
                        Err(true) => return Ok(()),
                        // addDynamicRuntimeField false: the name is ignored
                        Err(false) => {
                            ctx.add_ignored(&full);
                            return ctx.fail_if_matches_routing_path(&obj.full_path, &full, &location);
                        }
                    }
                }
            };
            parse_mapped(ctx, &m, &[], node, dynamic, in_array)
        }
    }
}

/// The mapper an unmapped object gets: the one this document already
/// created for the path, or a new one (parseObjectDynamic): its template's
/// (DynamicFieldsBuilder.createDynamicObjectMapperBuilder; any type, a
/// leaf then parses the object as its value) or a plain object. Under
/// dynamic runtime objects are not mapped (NoOpObjectMapper). None: the
/// fields budget dropped it (its value, `node` or the made-up object of a
/// dotted key's `rest`, is skipped).
fn dynamic_object(
    ctx: &mut Ctx,
    full: &str,
    location: &str,
    dynamic: Dynamic,
    parent_obj: &ObjectMapping,
    node: &Node,
    rest: &[&str],
) -> Result<Option<Rc<Mapper>>, DocError> {
    let parent = parent_obj.full_path.as_str();
    if let Some(m) = ctx.dynamic.get(full) {
        return Ok(Some(m));
    }
    if dynamic == Dynamic::Runtime {
        return Ok(Some(Rc::new(Mapper::Object(ObjectMapping::new(full)))));
    }
    let name = full.strip_prefix(parent).and_then(|n| n.strip_prefix('.')).unwrap_or(full);
    // createDynamicObjectMapperBuilder: a plain object takes its parent's
    // subobjects as given
    let mapper = match ctx.template_mapper(full, name, XContentFieldType::Object, None, location)? {
        Some(m) => m,
        None => Mapper::Object(ObjectMapping { subobjects: parent_obj.subobjects, ..ObjectMapping::new(full) }),
    };
    let added = ctx.add_dynamic(full, mapper, location, parent, node, rest)?;
    if added.is_none() {
        ctx.fail_if_matches_routing_path(parent, full, location)?;
    }
    // DocumentParser.throwOnCreateDynamicNestedViaCopyTo
    if ctx.in_copy_to && matches!(added.as_deref(), Some(Mapper::Object(o)) if o.is_nested()) {
        return Err(DocError::parsing(
            location,
            format!("It is forbidden to create dynamic nested objects ([{full}]) through `copy_to`"),
        ));
    }
    Ok(added)
}

/// FieldMapper.parsesArrayValue: the mappers that take an array as one
/// value (geo points as [lon, lat], vectors).
fn parses_array_value(m: &Mapper) -> bool {
    matches!(m, Mapper::Leaf(FieldMapping { kind: LeafKind::GeoPoint { .. } | LeafKind::DenseVector(_) | LeafKind::Completion(_), .. }))
}

/// DocumentParserContext.incrementAndCheckObjectArrayElementLimit for an
/// element of an array parsed element by element (parseArray): an object
/// counts towards index.mapping.array_objects.limit, all of the
/// document's arrays together.
fn count_array_object(ctx: &mut Ctx, item: &Node) -> Result<(), DocError> {
    if !matches!(item.val, JVal::Obj(_)) {
        return Ok(());
    }
    ctx.array_objects += 1;
    let limit = ctx.mapping.field_limits.array_objects;
    if ctx.array_objects > limit {
        return Err(DocError::parsing(
            &item.location(),
            format!(
                "The total number of objects across all arrays in the document has exceeded the allowed limit of [{limit}]. This limit can be set by changing the [index.mapping.array_objects.limit] index level setting."
            ),
        ));
    }
    Ok(())
}

/// SourceFieldMapper.preParse's reduced recovery source: the
/// `_recovery_source` stored field, then its numeric doc value 1 (what a
/// merge's PruningMergePolicy looks for).
fn push_recovery_source(fields: &mut Vec<DocField>, source: Vec<u8>) {
    let mut recovery = DocField::new(RECOVERY_SOURCE);
    recovery.stored = Some(StoredW::Bin(source));
    fields.push(recovery);
    let mut marker = DocField::new(RECOVERY_SOURCE);
    marker.doc_value = Some(DocValue::Numeric(1));
    fields.push(marker);
}

/// The _source SourceFieldMapper.preParse stores for a document: the source
/// as sent, or without the synthetic vector fields when the mapping has
/// some. (A realtime get answered from the translog reads the source as
/// sent, vectors included.)
fn stored_source_of(mapping: &Mapping, root: &Node, source: &[u8]) -> Vec<u8> {
    let vectors = mapping.synthetic_vector_fields();
    if vectors.is_empty() {
        return source.to_vec();
    }
    let mut out = String::with_capacity(source.len());
    remove_synthetic_vector_fields(root, "", &vectors, &mut out);
    out.into_bytes()
}

/// SourceFieldMapper.removeSyntheticVectorFields: `node` copied token by
/// token as the JSON generator writes it, without the values of the fields
/// at `vectors` (full paths; array elements share their array's path), the
/// objects around them kept even when left empty.
fn remove_synthetic_vector_fields(node: &Node, path: &str, vectors: &HashSet<String>, out: &mut String) {
    match &node.val {
        JVal::Obj(entries) => {
            out.push('{');
            let mut first = true;
            for (key, value) in entries {
                let full = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                if vectors.contains(&full) {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str(&json::string(key));
                out.push(':');
                remove_synthetic_vector_fields(value, &full, vectors, out);
            }
            out.push('}');
        }
        JVal::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                remove_synthetic_vector_fields(item, path, vectors, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&json::copy_scalar(scalar)),
    }
}

/// One input's metadata (CompletionInputMetadata): its weight and, with
/// context mappings, the contexts the document gave it by name. Without
/// context mappings a container keeps one: the heaviest, the first of
/// equal weights; with them, every one given.
struct CompletionInput {
    weight: i32,
    contexts: Vec<(String, Vec<String>)>,
}

/// CompletionFieldMapper.parse (a parse of its own: its failures reach
/// DocumentParser unwrapped): a string, an object of `input` (a string or
/// an array of them), `weight` and `contexts`, or an array of those; the
/// inputs gathered in a HashMap, then each one indexed in that map's order
/// (a blank input ignored, a long one truncated to max_input_length UTF-16
/// units): a SuggestField, or with context mappings one TypedContextField
/// per metadata (its contexts read once the document is complete); then
/// the multi-fields parse each input (each metadata's).
fn parse_completion(ctx: &mut Ctx, f: &FieldMapping, c: &crate::mapping::completion::Completion, node: &Node) -> Result<(), DocError> {
    let name = f.full_path.as_str();
    if matches!(node.val, JVal::Null) {
        return Ok(());
    }
    let mappings = c.contexts.as_deref();
    // Maps.newMapWithExpectedSize(1): a HashMap of 2 buckets
    let mut order = core_codec_lucene::java_hash::JavaHashSet::with_capacity(2);
    let mut inputs: HashMap<String, Vec<CompletionInput>> = HashMap::new();
    // `metadata` None: a string's input, which replaces the input's
    // container; Some: an object's, added to it
    let mut add = |order: &mut core_codec_lucene::java_hash::JavaHashSet, input: String, metadata: Option<CompletionInput>| {
        order.insert(&input);
        match (inputs.get_mut(&input), metadata) {
            (Some(list), Some(m)) => {
                if mappings.is_some() {
                    list.push(m);
                } else if list[0].weight < m.weight {
                    list[0] = m;
                }
            }
            (_, m) => {
                inputs.insert(input, vec![m.unwrap_or(CompletionInput { weight: 1, contexts: Vec::new() })]);
            }
        }
    };
    // XContentParser.currentName: the value's field name, none for an
    // array's element
    let leaf_name = name.rsplit('.').next().unwrap_or(name);
    let in_array = matches!(node.val, JVal::Arr(_));
    let mut parse_one = |item: &Node| -> Result<(), DocError> {
        match &item.val {
            // inputMap.put: a container of its own (weight 1) in the
            // entry's place
            JVal::Str(s) => {
                add(&mut order, s.clone(), None);
                Ok(())
            }
            JVal::Obj(entries) => {
                // a HashSet of the object's inputs
                let mut input_order = core_codec_lucene::java_hash::JavaHashSet::new();
                let mut weight: i32 = 1;
                let mut contexts: Vec<(String, Vec<String>)> = Vec::new();
                for (key, value) in entries {
                    match key.as_str() {
                        "input" => match &value.val {
                            JVal::Str(s) => input_order.insert(s),
                            JVal::Arr(items) => {
                                for i in items {
                                    match &i.val {
                                        JVal::Str(s) => input_order.insert(s),
                                        other => {
                                            return Err(failed_to_parse(
                                                &i.location(),
                                                DocError::iae(format!(
                                                    "input array must have string values, but was [{}]",
                                                    other.token_name()
                                                )),
                                            ))
                                        }
                                    }
                                }
                            }
                            other => {
                                return Err(failed_to_parse(
                                    &value.location(),
                                    DocError::iae(format!("input must be a string or array, but was [{}]", other.token_name())),
                                ))
                            }
                        },
                        "weight" => {
                            let fail = |shown: String| {
                                failed_to_parse(&value.location(), DocError::iae(format!("weight must be an integer, but was [{shown}]")))
                            };
                            let long: i64 = match &value.val {
                                // Long.parseLong
                                JVal::Str(s) => parse_java_long(s).ok_or_else(|| fail(s.clone()))?,
                                JVal::Num { raw, is_int: true } => {
                                    raw.parse::<i64>().map_err(|_| fail(java_number_string(raw, true)))?
                                }
                                JVal::Num { raw, is_int: false } => return Err(fail(java_number_string(raw, false))),
                                other => {
                                    return Err(failed_to_parse(
                                        &value.location(),
                                        DocError::iae(format!("weight must be a number or string, but was [{}]", other.token_name())),
                                    ))
                                }
                            };
                            if !(0..=i32::MAX as i64).contains(&long) {
                                return Err(failed_to_parse(
                                    &value.location(),
                                    DocError::iae(format!("weight must be in the interval [0..2147483647], but was [{long}]")),
                                ));
                            }
                            weight = long as i32;
                        }
                        "contexts" => {
                            let Some(mappings) = mappings else {
                                return Err(failed_to_parse(
                                    &value.location(),
                                    DocError::iae(format!("contexts field is not supported for field: [{name}]")),
                                ));
                            };
                            let JVal::Obj(by_name) = &value.val else {
                                return Err(failed_to_parse(
                                    &value.location(),
                                    DocError::iae(format!(
                                        "contexts must be an object or an array , but was [{}]",
                                        value.val.token_name()
                                    )),
                                ));
                            };
                            for (context_name, v) in by_name {
                                // ContextMappings.get: the last mapping of the name
                                let Some(m) = mappings.iter().rev().find(|m| &m.name == context_name) else {
                                    return Err(failed_to_parse(&v.key_location(), DocError::iae(unknown_context(mappings, context_name))));
                                };
                                let values = match m.kind {
                                    crate::mapping::completion::ContextKind::Category => category_contexts(v)?,
                                    crate::mapping::completion::ContextKind::Geo { precision } => geo_contexts(v, precision)?,
                                };
                                contexts.push((context_name.clone(), values));
                            }
                        }
                        other => {
                            return Err(failed_to_parse(
                                &value.key_location(),
                                DocError::iae(format!(
                                    "unknown field name [{other}], must be one of {}",
                                    COMPLETION_CONTENT_FIELD_NAMES
                                )),
                            ))
                        }
                    }
                }
                for input in input_order.iter() {
                    add(&mut order, input.to_string(), Some(CompletionInput { weight, contexts: contexts.clone() }));
                }
                Ok(())
            }
            other => {
                let current = if in_array { "null" } else { leaf_name };
                Err(failed_to_parse(
                    &item.location(),
                    DocError::parsing_at(
                        item,
                        format!("failed to parse [{current}]: expected text or object, but got {}", other.token_name()),
                    ),
                ))
            }
        }
    };
    match &node.val {
        JVal::Arr(items) => items.iter().try_for_each(&mut parse_one)?,
        _ => parse_one(node)?,
    }
    let ordered: Vec<(String, Vec<CompletionInput>)> =
        order.iter().map(|k| (k.to_string(), inputs.remove(k).expect("an input of the map"))).collect();
    let analyzer = ctx.mapping.analysis.analyzer(c.analyzer_name());
    let position_increment_gap = analyzer.position_increment_gap.max(0) as u32;
    let offset_gap = analyzer.offset_gap.max(0) as u32;
    for (raw, metadata) in &ordered {
        // String.trim: the UTF-16 units up to U+0020 at either end
        if raw.trim_matches(|ch: char| ch <= ' ').is_empty() {
            ctx.add_ignored(name);
            continue;
        }
        let units: Vec<u16> = raw.encode_utf16().collect();
        let input = if units.len() > c.max_input_length as usize {
            let mut len = c.max_input_length as usize;
            if (0xD800..0xDC00).contains(&units[len - 1]) {
                len += 1;
            }
            String::from_utf16_lossy(&units[..len])
        } else {
            raw.clone()
        };
        core_codec_lucene::completion::check_reserved(&input)
            .map_err(|e| failed_to_parse(&node.end_location(), DocError::iae(e)))?;
        let analyzed = analyzer.analyze(&input);
        let Some(mappings) = mappings else {
            let terms = core_analysis_lucene::concatenate_graph::concatenate_all(
                &analyzed,
                c.preserve_separators,
                c.preserve_position_increments,
            )
            .map_err(|e| DocError::new("feature_not_supported", e))?;
            let payload =
                core_codec_lucene::completion::suggest_payload(&input, metadata[0].weight, core_codec_lucene::completion::SUGGEST_FIELD_TYPE);
            // ConcatenateGraphFilter: a token per string (the first at the
            // next position, the others stacked), offsets (0, the input's
            // end offset); end() leaves no position increment
            let tokens = terms
                .into_iter()
                .enumerate()
                .map(|(i, term)| InvertToken {
                    term,
                    position_increment: if i == 0 { 1 } else { 0 },
                    start_offset: 0,
                    end_offset: analyzed.final_offset,
                    payload: Some(payload.clone()),
                })
                .collect();
            let mut field = DocField::new(name);
            field.invert = Some((
                IndexOptions::DocsAndFreqsAndPositions,
                false,
                InvertValue::Tokens {
                    tokens,
                    final_offset: analyzed.final_offset,
                    final_position_increment: 0,
                    position_increment_gap,
                    offset_gap,
                },
            ));
            ctx.fields.push(field);
            continue;
        };
        // ContextMappings.addField: a TypedContextField per metadata,
        // its tokens made once the document is complete
        for m in metadata {
            let id = ctx.pending_seq;
            ctx.pending_seq += 1;
            let mut field = DocField::new(name);
            field.invert = Some((IndexOptions::DocsAndFreqsAndPositions, false, InvertValue::Failing(pending_marker(id))));
            ctx.fields.push(field);
            ctx.pending_contexts.push(PendingContexts {
                id,
                depth: ctx.parents.len(),
                field: name.to_string(),
                mappings: mappings.to_vec(),
                explicit: m.contexts.clone(),
                input: input.clone(),
                weight: m.weight,
                analyzed: analyzed.clone(),
                preserve_separators: c.preserve_separators,
                preserve_position_increments: c.preserve_position_increments,
                position_increment_gap,
                offset_gap,
            });
        }
    }
    ctx.add_to_field_names(name);
    // the multi-fields parse each input (each metadata) as a string value
    if !f.multi_fields.is_empty() {
        let outer = ctx.in_multi_field;
        ctx.in_multi_field = true;
        let mut result = Ok(());
        'inputs: for (raw, metadata) in &ordered {
            for m in metadata.iter().take(if mappings.is_some() { metadata.len() } else { 1 }) {
                let value = Node { val: JVal::Str(raw.clone()), ..node.clone() };
                for sub in &f.multi_fields {
                    if matches!(sub.kind, LeafKind::GeoPoint { .. }) {
                        result = Err(DocError::new(
                            "feature_not_supported",
                            format!("a multi-field [{}] of type [{}] under a completion field is not supported yet", sub.full_path, sub.kind.type_name()),
                        ));
                        break 'inputs;
                    }
                    // MultiFieldParser: a completion sub-field reads the
                    // input's metadata as an object (CompletionInputMetadata.toMap)
                    if let LeafKind::Completion(_) = sub.kind {
                        let object = Node { val: completion_metadata_object(raw, m, node), ..node.clone() };
                        result = parse_field(ctx, sub, &object);
                        if result.is_err() {
                            break 'inputs;
                        }
                        continue;
                    }
                    result = parse_field(ctx, sub, &value);
                    if result.is_err() {
                        break 'inputs;
                    }
                }
            }
        }
        ctx.in_multi_field = outer;
        result?;
    }
    Ok(())
}

/// CompletionInputMetadata.toMap: `input`, `weight` and, when it has any,
/// `contexts` (each context's values as a list, from its set), in the
/// order of the HashMaps holding them.
fn completion_metadata_object(input: &str, m: &CompletionInput, at: &Node) -> JVal {
    use core_codec_lucene::java_hash::JavaHashSet;
    let node = |val: JVal| Node { val, ..at.clone() };
    let mut entries: Vec<(String, Node)> = vec![
        ("input".to_string(), node(JVal::Str(input.to_string()))),
        ("weight".to_string(), node(JVal::Num { raw: m.weight.to_string(), is_int: true })),
    ];
    if !m.contexts.is_empty() {
        let mut names = JavaHashSet::new();
        for (name, _) in &m.contexts {
            names.insert(name);
        }
        let by_name: Vec<(String, Node)> = names
            .iter()
            .map(|name| {
                let mut values = JavaHashSet::new();
                for (_, vs) in m.contexts.iter().filter(|(n, _)| n == name) {
                    for v in vs {
                        values.insert(v);
                    }
                }
                let list = values.iter().map(|v| node(JVal::Str(v.to_string()))).collect();
                (name.to_string(), node(JVal::Arr(list)))
            })
            .collect();
        entries.push(("contexts".to_string(), node(JVal::Obj(by_name))));
    }
    let mut keys = JavaHashSet::new();
    for (k, _) in &entries {
        keys.insert(k);
    }
    let order: Vec<String> = keys.iter().map(str::to_string).collect();
    JVal::Obj(order.iter().map(|k| entries.iter().find(|(e, _)| e == k).expect("an entry").clone()).collect())
}

/// ContextMappings.get's failure: the context names, sorted.
fn unknown_context(mappings: &[crate::mapping::completion::ContextMapping], name: &str) -> String {
    let mut keys: Vec<&str> = mappings.iter().map(|m| m.name.as_str()).collect();
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    keys.dedup();
    format!("Unknown context name [{name}], must be one of [{}]", keys.join(", "))
}

/// CategoryContextMapping.parseContext of a document's value: a string,
/// number or boolean (its text), or an array of them.
fn category_contexts(v: &Node) -> Result<Vec<String>, DocError> {
    let scalar = |n: &Node| matches!(n.val, JVal::Str(_) | JVal::Num { .. } | JVal::Bool(_));
    match &v.val {
        JVal::Arr(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if !scalar(item) {
                    return Err(failed_to_parse(
                        &item.location(),
                        DocError::new(
                            "parse_exception",
                            format!("context array must have string, number or boolean values, but was [{}]", item.val.token_name()),
                        ),
                    ));
                }
                out.push(item.val.text().expect("a scalar"));
            }
            Ok(out)
        }
        _ if scalar(v) => Ok(vec![v.val.text().expect("a scalar")]),
        other => Err(failed_to_parse(
            &v.location(),
            DocError::new(
                "parse_exception",
                format!(
                    "contexts must be a string, number or boolean or a list of string, number or boolean, but was [{}]",
                    other.token_name()
                ),
            ),
        )),
    }
}

/// GeoContextMapping.parseContext of a document's value: [lon, lat], an
/// array of points, a geohash (cut to the precision), or a point; each
/// point's geohash at the precision. A failure is located where the
/// parser stands: the token it read (for a point, after the point).
fn geo_contexts(v: &Node, precision: i32) -> Result<Vec<String>, DocError> {
    let fail = |n: &Node, e: DocError| failed_to_parse(&n.location(), e);
    let point_fail = |n: &Node, e: DocError| failed_to_parse(&n.end_location(), e);
    let encode = |p: crate::geo::GeoPoint| crate::geo::string_encode(p.lon, p.lat, precision);
    match &v.val {
        JVal::Arr(items) => match items.first().map(|n| &n.val) {
            Some(JVal::Num { raw, .. }) => {
                let lon: f64 = raw.parse().expect("a JSON number");
                let Some(JVal::Num { raw, .. }) = items.get(1).map(|n| &n.val) else {
                    let e = DocError::new("parse_exception", "latitude must be a numeric value");
                    // the second value, or the array's end
                    return Err(match items.get(1) {
                        Some(n) => fail(n, e),
                        None => point_fail(v, e),
                    });
                };
                let lat: f64 = raw.parse().expect("a JSON number");
                if let Some(extra) = items.get(2) {
                    return Err(fail(extra, DocError::new("parse_exception", "only two values [lon, lat] expected")));
                }
                Ok(vec![crate::geo::string_encode(lon, lat, precision)])
            }
            _ => items
                .iter()
                .map(|item| crate::geo::parse_point(item, false).map(encode).map_err(|e| point_fail(item, e)))
                .collect(),
        },
        // the geohash as given, cut to the precision (in UTF-16 units)
        JVal::Str(geohash) => {
            let units: Vec<u16> = geohash.encode_utf16().collect();
            let len = units.len().min(precision.max(0) as usize);
            Ok(vec![String::from_utf16_lossy(&units[..len])])
        }
        _ => Ok(vec![encode(crate::geo::parse_point(v, false).map_err(|e| point_fail(v, e))?)]),
    }
}

/// A TypedContextField waiting for its document: the contexts it reads
/// from the document's fields at indexing time (TypedContextField
/// .contexts) need every field of the document.
#[derive(Clone)]
struct PendingContexts {
    /// its placeholder's number (pending_marker)
    id: usize,
    /// the document it belongs to: the nesting depth (ctx.parents.len())
    depth: usize,
    field: String,
    mappings: Vec<crate::mapping::completion::ContextMapping>,
    explicit: Vec<(String, Vec<String>)>,
    input: String,
    weight: i32,
    analyzed: core_analysis_lucene::standard::Analyzed,
    preserve_separators: bool,
    preserve_position_increments: bool,
    position_increment_gap: u32,
    offset_gap: u32,
}

/// The placeholder value of a pending TypedContextField (replaced before
/// the document reaches the index).
fn pending_marker(id: usize) -> String {
    format!("\u{0}pending completion contexts {id}")
}

/// What CategoryContextMapping.parseContext(LuceneDocument) reads from a
/// path field's Lucene fields, by the field's mapped type.
enum PathValues {
    /// KeywordField: binaryValue, the normalized term
    Keyword,
    /// a Field of a string: stringValue, the value as given
    Text,
    /// a numeric field: LongField, IntField, FloatField, DoubleField or a
    /// SortedNumericDocValuesField hold a Number, the doc value (sortable
    /// bits for the floating point types), whose toString is the
    /// stringValue; a point alone holds bytes (stringValue null), as does
    /// the HalfFloatPoint a half_float adds before its doc value
    Numeric { half_float: bool },
    /// a field whose first Lucene field holds neither (stringValue null)
    Refused,
    /// a field whose Lucene fields are all ignored (doc values of bytes)
    Ignored,
}

fn path_values(mapping: &Mapping, dynamic: &DynamicMappers, path: &str) -> Result<Option<PathValues>, DocError> {
    let found = mapping.lookup(path).cloned().or_else(|| {
        dynamic.created.iter().find_map(|(_, m)| match m.as_ref() {
            Mapper::Leaf(f) if f.full_path == path => Some(f.clone()),
            Mapper::Leaf(f) => f.sub_fields().find(|s| s.full_path == path).cloned(),
            _ => None,
        })
    });
    let Some(f) = found else { return Ok(None) };
    Ok(Some(match &f.kind {
        LeafKind::Keyword { .. } => PathValues::Keyword,
        LeafKind::Text { .. } | LeafKind::MatchOnlyText | LeafKind::SearchAsYouType { .. } => PathValues::Text,
        // IndexTermsIntegerField / IndexTermsLongField: a Field of the
        // term's BytesRef (stringValue null)
        LeafKind::Number { index_terms: true, .. } => PathValues::Refused,
        // a scaled_float adds a long's fields (the scaled value)
        LeafKind::Number { .. } | LeafKind::Date { .. } | LeafKind::ScaledFloat(_) | LeafKind::TokenCount(_) => {
            PathValues::Numeric { half_float: false }
        }
        LeafKind::FloatingPoint { ty, .. } => {
            PathValues::Numeric { half_float: *ty == crate::mapping::FloatType::HalfFloat }
        }
        // StringField of a BytesRef ("T"/"F"), before the doc values
        LeafKind::Boolean { .. } if f.index => PathValues::Refused,
        LeafKind::Boolean { .. } => PathValues::Numeric { half_float: false },
        // InetAddressPoint, before the SortedSetDocValuesField
        LeafKind::Ip { .. } if f.index => PathValues::Refused,
        LeafKind::Ip { .. } => PathValues::Ignored,
        other => {
            return Err(DocError::new(
                "feature_not_supported",
                format!("a context path field [{path}] of type [{}] is not supported yet", other.type_name()),
            ))
        }
    }))
}

/// TypedContextField.contexts and ContextSuggestField.wrapTokenStream for
/// each pending field of the document at `depth`: the typed contexts (the
/// mapping's index as a char, then the value) of every mapping, from its
/// path field in the document and the contexts given; then the field's
/// tokens. A failure there is the field's: thrown when the document is
/// indexed (after its sequence number was assigned).
fn refused(path: &str) -> String {
    format!("Failed to parse context field [{path}], only keyword and text fields are accepted")
}

fn resolve_contexts(
    mapping: &Mapping,
    dynamic: &DynamicMappers,
    fields: &mut [DocField],
    pending: Vec<PendingContexts>,
) -> Result<(), DocError> {
    use crate::mapping::completion::ContextKind;
    for p in pending {
        let value = (|| -> Result<InvertValue, String> {
            let mut typed = core_codec_lucene::java_hash::JavaHashSet::new();
            for (type_id, m) in p.mappings.iter().enumerate() {
                let mut values: Vec<String> = Vec::new();
                if let (ContextKind::Geo { precision }, Some(path)) = (&m.kind, &m.path) {
                    // GeoContextMapping.parseContext(LuceneDocument): each
                    // point's full geohash, cut to the precision
                    for f in fields.iter().filter(|f| &f.name == path) {
                        let geohash = match (&f.doc_value, &f.point) {
                            // LatLonDocValuesField, LatLonPointWithDocValues
                            (Some(DocValue::SortedNumeric(encoded)), _) => crate::geo::geohash_of_encoded(*encoded),
                            // LatLonPoint: its two sortable ints taken as
                            // degrees, as GeoPoint.reset(lat, lon) is called
                            (None, Some(bytes)) if bytes.len() == 8 => {
                                let int = |b: &[u8]| (i32::from_be_bytes(b.try_into().expect("4 bytes")) ^ i32::MIN) as f64;
                                crate::geo::string_encode(int(&bytes[4..8]), int(&bytes[..4]), crate::geo::GEOHASH_PRECISION)
                            }
                            _ => continue,
                        };
                        let len = geohash.len().min((*precision).max(0) as usize);
                        values.push(geohash[..len].to_string());
                    }
                } else if let (ContextKind::Category, Some(path)) = (&m.kind, &m.path) {
                    // CategoryContextMapping.parseContext(LuceneDocument)
                    let kind = path_values(mapping, dynamic, path).map_err(|e| format!("\u{1}{}", e.reason))?;
                    for f in fields.iter().filter(|f| &f.name == path) {
                        match kind {
                            Some(PathValues::Keyword) => {
                                let bytes = match (&f.invert, &f.doc_value) {
                                    (Some((_, _, InvertValue::Term(t))), _) => Some(t),
                                    (None, Some(DocValue::SortedSet(t) | DocValue::Sorted(t))) => Some(t),
                                    _ => None,
                                };
                                values.extend(bytes.map(|b| String::from_utf8_lossy(b).into_owned()));
                            }
                            Some(PathValues::Text) => values.extend(f.text.clone()),
                            Some(PathValues::Numeric { half_float }) => match (&f.point, &f.doc_value) {
                                (Some(_), _) if half_float => return Err(refused(path)),
                                (_, Some(DocValue::SortedNumeric(v))) => values.push(v.to_string()),
                                (Some(_), _) => return Err(refused(path)),
                                _ => {}
                            },
                            Some(PathValues::Refused) if f.invert.is_some() || f.point.is_some() => {
                                return Err(refused(path))
                            }
                            _ => {}
                        }
                    }
                }
                values.extend(p.explicit.iter().filter(|(n, _)| n == &m.name).flat_map(|(_, v)| v.iter().cloned()));
                let type_char = char::from_u32(type_id as u32).expect("a context mapping index");
                for v in values {
                    typed.insert(&format!("{type_char}{v}"));
                }
            }
            if typed.is_empty() {
                return Err(format!("Contexts are mandatory in context enabled completion field [{}]", p.field));
            }
            // ContextSuggestField.wrapTokenStream: each context validated,
            // then the concatenation's strings, one per context, stacked
            // (ConcatenateGraphFilter's tokens), each with the payload
            for context in typed.iter() {
                core_codec_lucene::completion::validate_context(context)?;
            }
            let payload = core_codec_lucene::completion::suggest_payload(
                &p.input,
                p.weight,
                core_codec_lucene::completion::CONTEXT_FIELD_TYPE,
            );
            let terms = core_analysis_lucene::concatenate_graph::concatenate_with_contexts(
                typed.iter(),
                &p.analyzed,
                p.preserve_separators,
                p.preserve_position_increments,
            )
            .map_err(|e| format!("\u{1}{e}"))?;
            let mut tokens = Vec::with_capacity(terms.len());
            for term in terms {
                tokens.push(InvertToken {
                    term,
                    position_increment: if tokens.is_empty() { 1 } else { 0 },
                    start_offset: 0,
                    end_offset: p.analyzed.final_offset,
                    payload: Some(payload.clone()),
                });
            }
            Ok(InvertValue::Tokens {
                tokens,
                final_offset: p.analyzed.final_offset,
                final_position_increment: 0,
                position_increment_gap: p.position_increment_gap,
                offset_gap: p.offset_gap,
            })
        })();
        let value = match value {
            Ok(v) => v,
            // a failure that is this port's (not supported yet), not the
            // index's
            Err(e) if e.starts_with('\u{1}') => return Err(DocError::new("feature_not_supported", &e[1..])),
            Err(e) => InvertValue::Failing(e),
        };
        let marker = pending_marker(p.id);
        let slot = fields
            .iter_mut()
            .find(|f| matches!(&f.invert, Some((_, _, InvertValue::Failing(m))) if *m == marker))
            .expect("the pending field");
        slot.invert.as_mut().expect("inverted").2 = value;
    }
    Ok(())
}

/// CompletionFieldMapper.ALLOWED_CONTENT_FIELD_NAMES as a 9.6.0 node
/// printed it: a Set.of, whose iteration order is salted per JVM
/// (DIVERGENCES D-0021)
const COMPLETION_CONTENT_FIELD_NAMES: &str = "[input, weight, contexts]";

/// Long.parseLong: an optional sign and decimal digits, within a long.
fn parse_java_long(s: &str) -> Option<i64> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

/// DenseVectorFieldMapper.parse (a parse of its own: its failures reach
/// DocumentParser unwrapped). A second value for the field in a document
/// is refused, a null is no value; the first value of a field without a
/// dimension count sets it through a mapping update (the document is
/// parsed again once it is merged); an unindexed field stores the vector
/// as a binary doc value; an indexed one of the `flat` or `hnsw` index type
/// (or a byte or bit field without index_options) indexes it into the
/// field's vectors (the other index types are not ported yet).
fn parse_dense_vector(ctx: &mut Ctx, f: &FieldMapping, dv: &DenseVector, node: &Node) -> Result<(), DocError> {
    if ctx.vectors.contains(&f.full_path) {
        return Err(failed_to_parse(
            &node.location(),
            DocError::iae(format!(
                "Field [{}] of type [dense_vector] doesn't support indexing multiple values for the same field in the same document",
                f.full_path
            )),
        ));
    }
    if matches!(node.val, JVal::Null) {
        return Ok(());
    }
    let Some(dims) = dv.dims else {
        let dims = vector_value::dimension_count(dv.element_type, &f.full_path, node)?;
        if let Some(Mapper::Leaf(FieldMapping { kind: LeafKind::DenseVector(earlier), .. })) = ctx.dynamic.get(&f.full_path).as_deref() {
            if earlier.dims != Some(dims) {
                // two builders for the field, which the dynamic update merges
                return Err(DocError::new(
                    "feature_not_supported",
                    format!(
                        "two values of different dimension counts for dense_vector field [{}] without dims in one document are not supported yet",
                        f.full_path
                    ),
                ));
            }
            return Ok(());
        }
        let mut updated = f.clone();
        // the update is merged as the mapping source it serializes to,
        // parsed again: options left to their default take the default
        // of the now configured dims (Builder.defaultIndexOptions)
        let index_options = dv
            .index_options
            .clone()
            .or_else(|| crate::mapping::dense_vector::default_index_options(dv.element_type, f.index, Some(dims)));
        updated.kind = LeafKind::DenseVector(Box::new(DenseVector { dims: Some(dims), index_options, ..dv.clone() }));
        ctx.dynamic.add_update(&f.full_path, Mapper::Leaf(updated));
        return Ok(());
    };
    let doc = ctx.document_description();
    if f.index {
        return index_knn_vector(ctx, f, dv, dims, &doc, node);
    }
    let value = vector_value::binary_doc_value(&f.full_path, dv, dims, &doc, node)?;
    // BinaryDocValuesField, added with the field's name as key
    let mut field = DocField::new(&f.full_path);
    field.doc_value = Some(DocValue::Binary(value));
    ctx.fields.push(field);
    ctx.vectors.insert(f.full_path.clone());
    Ok(())
}

/// parseKnnVectorAndIndex: the magnitude doc value of a normalized float
/// vector (added first, with its own key), then the vector field, whose
/// format is the one PerFieldFormatSupplier asks the mapper for
/// (getKnnVectorsFormatForField): the index type's format, or for a byte
/// or bit field without index_options ES93HnswVectorsFormat with its
/// defaults (the codec's default format for byte fields, which stores them
/// under the float raw format: the same files). Only the flat and hnsw
/// formats are written so far.
fn index_knn_vector(ctx: &mut Ctx, f: &FieldMapping, dv: &DenseVector, dims: i32, doc: &str, node: &Node) -> Result<(), DocError> {
    let schema = knn_vector_schema(f, dv, dims)?;
    let value = vector_value::knn_vector(&f.full_path, dv, dims, doc, node)?;
    if let Some(length) = value.magnitude {
        // FloatDocValuesField: the float's raw bits as a long
        let name = format!("{}{}", f.full_path, vector_value::COSINE_MAGNITUDE_FIELD_SUFFIX);
        let mut magnitude = DocField::new(&name);
        magnitude.doc_value = Some(DocValue::Numeric(length.to_bits() as i32 as i64));
        ctx.fields.push(magnitude);
    }
    let mut field = DocField::new(&f.full_path);
    field.vector = Some(KnnVector { schema, data: value.data });
    ctx.fields.push(field);
    ctx.vectors.insert(f.full_path.clone());
    Ok(())
}

/// The vectors format and field schema an indexed dense_vector field is
/// written with (a merge writes the field with its current mapping's
/// format too: PerFieldKnnVectorsFormat asks the codec per field).
pub fn knn_vector_schema(f: &FieldMapping, dv: &DenseVector, dims: i32) -> Result<VectorSchema, DocError> {
    use es_codec::hnsw_vectors::{resolve_threshold, HNSW_FORMAT_NAME, HNSW_GRAPH_THRESHOLD};
    use es_codec::bbq_vectors::{BBQ_HNSW_GRAPH_THRESHOLD, BQ_FORMAT_NAME, HNSW_BQ_FORMAT_NAME};
    use es_codec::quantized_vectors::{HNSW_SQ_FORMAT_NAME, SQ_FORMAT_NAME};
    let element = dv.element_type;
    let io = dv.index_options.as_ref();
    let threshold = |io: &crate::mapping::dense_vector::IndexOptions| {
        Some((io.m, io.ef_construction, resolve_threshold(io.flat_index_threshold, HNSW_GRAPH_THRESHOLD)))
    };
    // (format, (maxConn, beam width, graph threshold), (bits, direct I/O reads)): the
    // quantized types take float and bfloat16 vectors (the element type
    // only picks the raw format under them)
    let float = matches!(element, ElementType::Float | ElementType::Bfloat16);
    let (format, hnsw, quantized) = match io.map(|io| (io.ty, io)) {
        Some((IndexType::Flat, _)) => (es_codec::flat_vectors::FLAT_FORMAT_NAME, None, None),
        Some((IndexType::Hnsw, io)) => (HNSW_FORMAT_NAME, threshold(io), None),
        // useDirectIO is on_disk_rescore for the HNSW variants, off for
        // the flat ones
        Some((IndexType::Int8Hnsw, io)) if float => (HNSW_SQ_FORMAT_NAME, threshold(io), Some((7, io.on_disk_rescore))),
        Some((IndexType::Int4Hnsw, io)) if float => (HNSW_SQ_FORMAT_NAME, threshold(io), Some((4, io.on_disk_rescore))),
        Some((IndexType::Int8Flat, _)) if float => (SQ_FORMAT_NAME, None, Some((7, false))),
        Some((IndexType::Int4Flat, _)) if float => (SQ_FORMAT_NAME, None, Some((4, false))),
        // ES93HnswBinaryQuantizedVectorsFormat resolves the threshold
        // against its own default; one bit per dimension
        Some((IndexType::BbqHnsw, io)) if float => (
            HNSW_BQ_FORMAT_NAME,
            Some((io.m, io.ef_construction, resolve_threshold(io.flat_index_threshold, BBQ_HNSW_GRAPH_THRESHOLD))),
            Some((1, io.on_disk_rescore)),
        ),
        Some((IndexType::BbqFlat, _)) if float => (BQ_FORMAT_NAME, None, Some((1, false))),
        // DEFAULT_MAX_CONN, DEFAULT_BEAM_WIDTH, the default threshold
        None if matches!(element, ElementType::Byte | ElementType::Bit | ElementType::Bfloat16) => {
            (HNSW_FORMAT_NAME, Some((16, 100, HNSW_GRAPH_THRESHOLD)), None)
        }
        ty => {
            let ty = ty.map(|(t, _)| t);
            let what = match ty {
                Some(t) => format!("the [{}] index type", t.name()),
                None => "the default vectors format".to_string(),
            };
            return Err(DocError::new(
                "feature_not_supported",
                format!("indexing a vector into dense_vector field [{}] with {what} is not supported yet", f.full_path),
            ));
        }
    };
    let similarity = dv.similarity.expect("an indexed dense_vector field has a similarity");
    // ES93GenericFlatVectorsFormat's writeFormat for the element type
    let raw_format = match element {
        ElementType::Bit => es_codec::flat_vectors::RAW_BIT_FORMAT,
        ElementType::Bfloat16 => es_codec::bfloat16_vectors::RAW_BFLOAT16_FORMAT,
        ElementType::Float | ElementType::Byte => es_codec::flat_vectors::RAW_FLOAT_BYTE_FORMAT,
    };
    let mut format_options = vec![("raw_format".to_string(), raw_format.to_string())];
    if dv.index_options.as_ref().is_some_and(|io| io.on_disk_merge) {
        format_options.push(("on_disk_merge".to_string(), "true".to_string()));
    }
    if let Some((m, beam_width, threshold)) = hnsw {
        format_options.push(("m".to_string(), m.to_string()));
        format_options.push(("beam_width".to_string(), beam_width.to_string()));
        format_options.push(("graph_threshold".to_string(), threshold.to_string()));
    }
    if let Some((bits, direct_io)) = quantized {
        // the binarized formats have a single bit count
        if bits > 1 {
            format_options.push(("bits".to_string(), bits.to_string()));
        }
        if direct_io {
            format_options.push(("direct_io".to_string(), "true".to_string()));
        }
    }
    Ok(VectorSchema {
        dims: vector_value::vector_length(element, dims as usize) as u32,
        // FLOAT32 for float and bfloat16 elements (VectorEncoding of the knn field)
        encoding: if matches!(element, ElementType::Float | ElementType::Bfloat16) { 1 } else { 0 },
        similarity: vector_value::similarity_function(similarity, element),
        format: format.to_string(),
        format_options,
    })
}

/// knn_vector_schema of the indexed dense_vector field at `path` in
/// `mapping` (None: no such field, or one that is not indexed or has no
/// dims yet).
pub fn mapped_vector_schema(mapping: &crate::mapping::Mapping, path: &str) -> Option<VectorSchema> {
    let f = mapping.lookup(path)?;
    let crate::mapping::LeafKind::DenseVector(dv) = &f.kind else {
        return None;
    };
    // a field that is not indexed has no similarity (and no vectors)
    dv.similarity?;
    knn_vector_schema(f, dv, dv.dims?).ok()
}

/// A leaf mapper's value: arrays are flattened into their elements
/// (geo_point and dense_vector read arrays themselves: parsesArrayValue).
/// `captured` is the value as a capture copies it (see collapsed).
fn parse_leaf(ctx: &mut Ctx, f: &FieldMapping, node: &Node, captured: &Node) -> Result<(), DocError> {
    if ctx.can_add_ignored() && precaptures(ctx, f, node) {
        // FallbackPostMapper.parseField: the copies are parsed in the
        // recorded context, adding no _ignored_source of their own
        return precaptured(ctx, &f.full_path, offset_of(ctx.mapping, &f.full_path), captured, |ctx| {
            parse_leaf_values(ctx, f, node)?;
            copy_values(ctx, f, node)
        });
    }
    parse_leaf_values(ctx, f, node)?;
    copy_values(ctx, f, node)
}

/// DocumentParser.parseObjectOrField after a field mapper parsed a value
/// (an array of values reaches it one element at a time): outside a copy,
/// a field with copy_to copies the value, which must be a single value or
/// null (the parser stands on an object's or a whole array's end token
/// otherwise).
fn copy_values(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    if ctx.in_copy_to || f.copy_to.is_empty() {
        return Ok(());
    }
    match &node.val {
        // the elements were copied one by one
        JVal::Arr(_) if !parses_leaf_arrays(f) => Ok(()),
        JVal::Arr(_) | JVal::Obj(_) => Err(copy_of_object(f, node)),
        _ => parse_copy_fields(ctx, f, node),
    }
}

/// DocumentParser.throwOnCopyToOnObject
fn copy_of_object(f: &FieldMapping, node: &Node) -> DocError {
    DocError::parsing(
        &node.end_location(),
        format!(
            "Cannot copy field [{}] to fields [{}]. Copy-to currently only works for value-type fields, not objects.",
            f.full_path,
            f.copy_to.join(", ")
        ),
    )
}

/// DocumentParser.parseCopyFields: the value is parsed again for each
/// target, as `{"<target>": value}` from the root (dots expanded, the
/// root's dynamic setting in force) into the innermost document being
/// parsed whose path prefixes the target. A copy opens no nested document
/// and copies nothing further.
fn parse_copy_fields(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    for target in &f.copy_to {
        // LuceneDocument.getPrefix of the current document and its parents
        let level = (0..=ctx.doc_paths.len())
            .rev()
            .find(|&l| l == 0 || target.starts_with(&format!("{}.", ctx.doc_paths[l - 1])))
            .expect("the root document");
        let current = ctx.doc_paths.len();
        if level < current {
            swap_doc(ctx, level);
        }
        let result = parse_copy(ctx, target, node);
        if level < current {
            swap_doc(ctx, level);
        }
        result?;
        ctx.copied.insert(target.clone());
    }
    Ok(())
}

/// Makes the open document at `level` (0: the root) the current one, or
/// the current one again.
fn swap_doc(ctx: &mut Ctx, level: usize) {
    let frame = &mut ctx.parents[level];
    std::mem::swap(&mut ctx.fields, &mut frame.fields);
    std::mem::swap(&mut ctx.binary_dv, &mut frame.binary_dv);
    std::mem::swap(&mut ctx.vectors, &mut frame.vectors);
    std::mem::swap(&mut ctx.offsets, &mut frame.offsets);
    std::mem::swap(&mut ctx.flattened_offsets, &mut frame.flattened_offsets);
    std::mem::swap(&mut ctx.ignored_source, &mut frame.ignored_source);
}

/// DocumentParserContext.createCopyToContext, then innerParseObject.
fn parse_copy(ctx: &mut Ctx, target: &str, node: &Node) -> Result<(), DocError> {
    // under synthetic source a mapped target's own values are not read
    // back (the copies would come back after a reindex): a void
    // _ignored_source entry stands for it, unless a value of it is kept
    // there already
    if ctx.synthetic {
        if let Some(parent) = ctx.mapping.root.find_parent_mapper(target) {
            let offset = if parent.full_path.is_empty() { 0 } else { utf16_len(&parent.full_path) + 1 };
            if !ctx.ignored_source.iter().any(|e| e.name == target && e.has_value()) {
                ctx.ignored_source.push(NameValue { name: target.to_string(), parent_offset: offset, value: xcontent_data::void_value() });
            }
        }
    }
    let saved = (ctx.in_copy_to, ctx.recorded, ctx.array_parent, ctx.no_dots, ctx.in_multi_field);
    ctx.in_copy_to = true;
    // the source field's value was recorded (a field with copy_to keeps
    // its source in _ignored_source)
    ctx.recorded = ctx.synthetic;
    ctx.in_multi_field = false;
    // a new content path
    ctx.no_dots = ctx.mapping.root.subobjects_disabled();
    // CopyToParser: the field name and the made-up objects of its dots
    // stand where the parser stands, on the value
    let mut value = node.clone();
    value.key = Some((node.line, node.column));
    let entries = [(target.to_string(), value)];
    let mapping = ctx.mapping;
    let result = parse_object(ctx, &mapping.root, &entries, Dynamic::True);
    (ctx.in_copy_to, ctx.recorded, ctx.array_parent, ctx.no_dots, ctx.in_multi_field) = saved;
    result
}

/// FallbackPostMapper.resolvePrecaptureReason for a value of a leaf
/// mapper, an array (FieldContext.forArrayElements) or not (forField): a
/// field without synthetic source of its own (SYNTHETIC_FALLBACK) or
/// keeping all of its source (SOURCE_KEEP_ALL) keeps each value, an array
/// as a whole; one keeping arrays keeps an array it cannot rebuild in
/// order from its doc values, and a value in the array scope
/// (SOURCE_KEEP_ARRAYS_IN_ARRAY).
fn precaptures(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> bool {
    let array = matches!(node.val, JVal::Arr(_)) && !parses_leaf_arrays(f);
    // storesArraysNatively
    if array && crate::synthetic::offsets_field(ctx.mapping, f).is_some() {
        return false;
    }
    // Reason.COPY_TO_DESTINATION: a value given to a field others copy to
    if !ctx.in_copy_to && ctx.is_copy_to_destination(&f.full_path) {
        return true;
    }
    let keep = keep_mode(f.source_keep, ctx);
    if crate::synthetic::is_fallback(f) || keep == SourceKeepMode::All {
        return true;
    }
    keep == SourceKeepMode::Arrays && (array || ctx.array_scope) && !parses_leaf_arrays(f)
}

/// SparseVectorFieldMapper.parse: an object of features, each a
/// FeatureField of the field (a term vector when the field is stored)
/// whose term frequency keeps the weight; a feature given again keeps the
/// larger weight (the document's FeatureField by key); a null weight is
/// skipped. The field's name goes to _field_names, even for an empty
/// object. An array of objects reaches it one object at a time.
fn parse_sparse_vector(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), (DocError, String)> {
    let name = f.full_path.as_str();
    let JVal::Obj(entries) = &node.val else {
        return Err((
            DocError::iae(format!(
                "[sparse_vector] fields must be json objects, expected a START_OBJECT but got: {}",
                node.val.token_name()
            )),
            node.location(),
        ));
    };
    for (feature, value) in entries {
        let at = |e: DocError| (e, value.location());
        let weight = match &value.val {
            JVal::Null => continue,
            JVal::Num { raw, .. } => java_parse_float(raw).map_err(at)?,
            JVal::Str(text) => java_parse_float(text).map_err(at)?,
            _ => {
                return Err(at(DocError::iae(format!(
                    "[sparse_vector] fields take hashes that map a feature to a strictly positive float, but got unexpected token {}",
                    value.val.token_name()
                ))))
            }
        };
        let existing = ctx.fields.iter_mut().position(|d| {
            d.name == name && matches!(&d.invert, Some((_, _, InvertValue::Feature { term, .. })) if term == feature.as_bytes())
        });
        match existing {
            None => {
                let freq = feature_freq(name, feature, weight).map_err(at)?;
                let mut field = DocField::new(name);
                field.invert = Some((IndexOptions::DocsAndFreqs, true, InvertValue::Feature { term: feature.as_bytes().to_vec(), freq }));
                if f.store {
                    field.term_vectors = TermVectorOptions { store: true, ..TermVectorOptions::default() };
                }
                ctx.fields.push(field);
            }
            Some(i) => {
                let Some((_, _, InvertValue::Feature { freq, .. })) = &mut ctx.fields[i].invert else { unreachable!() };
                if decode_feature_value(*freq) < weight {
                    *freq = feature_freq(name, feature, weight).map_err(at)?;
                }
            }
        }
    }
    // SPARSE_VECTOR_IN_FIELD_NAMES_INDEX_VERSION
    ctx.add_to_field_names(name);
    Ok(())
}

/// RankFeaturesFieldMapper.parse: an object of features (no dots in
/// their names), each a FeatureField of the field, inverted without a
/// positive impact; a feature given twice in a document fails; a null is
/// skipped.
fn parse_rank_features(ctx: &mut Ctx, f: &FieldMapping, positive: bool, node: &Node) -> Result<(), (DocError, String)> {
    let name = f.full_path.as_str();
    let JVal::Obj(entries) = &node.val else {
        return Err((
            DocError::iae(format!(
                "[rank_features] fields must be json objects, expected a START_OBJECT but got: {}",
                node.val.token_name()
            )),
            node.location(),
        ));
    };
    for (feature, value) in entries {
        let at = |e: DocError| (e, value.location());
        if feature.contains('.') {
            return Err(at(DocError::iae(format!("[rank_features] fields do not support dots in feature names but found [{feature}]"))));
        }
        let weight = match &value.val {
            JVal::Null => continue,
            JVal::Num { raw, .. } => java_parse_float(raw).map_err(at)?,
            JVal::Str(text) => java_parse_float(text).map_err(at)?,
            _ => {
                return Err(at(DocError::iae(format!(
                    "[rank_features] fields take hashes that map a feature to a strictly positive float, but got unexpected token {}",
                    value.val.token_name()
                ))))
            }
        };
        let seen = ctx.fields.iter().any(|d| {
            d.name == name && matches!(&d.invert, Some((_, _, InvertValue::Feature { term, .. })) if term == feature.as_bytes())
        });
        if seen {
            return Err(at(DocError::iae(format!(
                "[rank_features] fields do not support indexing multiple values for the same rank feature [{name}.{feature}] in the same document"
            ))));
        }
        let weight = if positive { weight } else { 1.0 / weight };
        let freq = feature_freq(name, feature, weight).map_err(at)?;
        let mut field = DocField::new(name);
        field.invert = Some((IndexOptions::DocsAndFreqs, true, InvertValue::Feature { term: feature.as_bytes().to_vec(), freq }));
        ctx.fields.push(field);
    }
    Ok(())
}

/// ParentIdFieldMapper.indexValue (and the join field's own value):
/// StringField(name, value, Store.NO) and a SortedDocValuesField
fn join_term(ctx: &mut Ctx, name: &str, value: &str) {
    let mut field = DocField::new(name);
    field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(value.as_bytes().to_vec())));
    field.doc_value = Some(DocValue::Sorted(value.as_bytes().to_vec()));
    ctx.fields.push(field);
}

/// ParentJoinFieldMapper.parse: a relation name, or an object with the
/// name and (for a child) the parent's id; a child's parent id goes to
/// `<join>#<parent>`, a parent's own id to `<join>#<its name>`, then the
/// name to the join field. Failures stand at the parser's token.
fn parse_join(ctx: &mut Ctx, f: &FieldMapping, j: &crate::mapping::join::Join, node: &Node) -> Result<(), (DocError, String)> {
    let full = f.full_path.as_str();
    let mut name: Option<String> = None;
    let mut parent: Option<String> = None;
    let end = match &node.val {
        JVal::Obj(entries) => {
            // the loop reads every token up to the object's end: array
            // brackets, booleans and nulls are passed over, the strings and
            // numbers of an array count as values of its field
            fn read(
                key: &str,
                v: &Node,
                full: &str,
                name: &mut Option<String>,
                parent: &mut Option<String>,
            ) -> Result<(), (DocError, String)> {
                let unknown = || (DocError::iae(format!("unknown field name [{key}] in join field [{full}]")), v.location());
                match &v.val {
                    JVal::Str(t) => match key {
                        "name" => *name = Some(t.clone()),
                        "parent" => *parent = Some(t.clone()),
                        _ => return Err(unknown()),
                    },
                    JVal::Num { raw, is_int } => match key {
                        "parent" => *parent = Some(java_number_string(raw, *is_int)),
                        _ => return Err(unknown()),
                    },
                    JVal::Arr(items) => items.iter().try_for_each(|i| read(key, i, full, name, parent))?,
                    JVal::Obj(_) => {
                        // the inner object's end would end the loop early,
                        // leaving the rest to the document parser
                        return Err((
                            DocError::new(
                                "feature_not_supported",
                                format!("an object inside the value of join field [{full}] is not supported yet"),
                            ),
                            v.location(),
                        ));
                    }
                    JVal::Null | JVal::Bool(_) => {}
                }
                Ok(())
            }
            for (key, v) in entries {
                read(key, v, full, &mut name, &mut parent)?;
            }
            node.end_location()
        }
        JVal::Str(t) => {
            name = Some(t.clone());
            node.location()
        }
        other => {
            return Err((
                DocError::new(
                    "illegal_state_exception",
                    format!("[{full}] expected START_OBJECT or VALUE_STRING but was: {}", other.token_name()),
                ),
                node.location(),
            ))
        }
    };
    let fail = |m: String| (DocError::iae(m), end.clone());
    let Some(name) = name else {
        return Err(fail(format!("null join name in field [{full}]")));
    };
    if !j.known_relation(&name) {
        return Err(fail(format!("unknown join name [{name}] for field [{full}]")));
    }
    if let Some(of) = j.parent_of(&name) {
        let Some(parent) = parent else {
            return Err(fail(format!("[parent] is missing for join field [{full}]")));
        };
        if ctx.routing.is_none() {
            return Err(fail(format!("[routing] is missing for join field [{full}]")));
        }
        join_term(ctx, &crate::mapping::join::parent_id_field(full, of), &parent);
    }
    if j.parent_type_exists(&name) {
        let id = ctx.id.unwrap_or_default().to_string();
        join_term(ctx, &crate::mapping::join::parent_id_field(full, &name), &id);
    }
    join_term(ctx, full, &name);
    Ok(())
}

/// FeatureField.setFeatureValue's checks, then tokenStream's term
/// frequency: the float's bits shifted right by 15.
fn feature_freq(field: &str, feature: &str, value: f32) -> Result<u32, DocError> {
    if !value.is_finite() {
        return Err(DocError::iae(format!(
            "featureValue must be finite, got: {} for feature {feature} on field {field}",
            crate::java_fmt::java_float(value)
        )));
    }
    if value < f32::MIN_POSITIVE {
        return Err(DocError::iae(format!(
            "featureValue must be a positive normal float, got: {} for feature {feature} on field {field} which is less than the minimum positive normal float: {}",
            crate::java_fmt::java_float(value),
            crate::java_fmt::java_float(f32::MIN_POSITIVE)
        )));
    }
    Ok(value.to_bits() >> 15)
}

/// FeatureField.decodeFeatureValue: the term frequency back to the weight
/// (the low 15 bits of the float are lost).
pub fn decode_feature_value(freq: u32) -> f32 {
    // MAX_FREQ: Float.MAX_VALUE's encoding
    if freq > f32::MAX.to_bits() >> 15 {
        return f32::MAX;
    }
    f32::from_bits(freq << 15)
}

/// FieldMapper.parsesArrayValue of a leaf mapper
fn parses_leaf_arrays(f: &FieldMapping) -> bool {
    matches!(f.kind, LeafKind::GeoPoint { .. } | LeafKind::DenseVector(_) | LeafKind::Completion(_))
}

fn parse_leaf_values(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    // a field with a script fails on any value (parse_field)
    if f.script.is_some() {
        return parse_field(ctx, f, node);
    }
    if let LeafKind::DenseVector(dv) = &f.kind {
        return parse_dense_vector(ctx, f, dv, node);
    }
    if let LeafKind::Completion(c) = &f.kind {
        return parse_completion(ctx, f, c, node);
    }
    if let LeafKind::GeoPoint { ignore_malformed, ignore_z_value, .. } = f.kind {
        return parse_geo_point(ctx, f, node, ignore_malformed, ignore_z_value);
    }
    if let JVal::Arr(items) = &node.val {
        // parseArray: the array is its elements' immediate parent; each
        // element is parsed as a value of its own (parseArrayElements)
        let parent = std::mem::replace(&mut ctx.array_parent, true);
        let result = items.iter().try_for_each(|item| {
            count_array_object(ctx, item)?;
            parse_leaf(ctx, f, item, item)
        });
        // an empty array is recorded as one (maybeRecordEmptyArray)
        if result.is_ok() && items.is_empty() && ctx.can_add_ignored() {
            if let Some(name) = crate::synthetic::offsets_field(ctx.mapping, f) {
                ctx.offsets_of(name, &f.kind).mark_empty_array();
            }
        }
        ctx.array_parent = parent;
        return result;
    }
    parse_field(ctx, f, node)?;
    let outer = ctx.in_multi_field;
    ctx.in_multi_field = true;
    let result = f.multi_fields.iter().try_for_each(|sub| parse_field(ctx, sub, node));
    ctx.in_multi_field = outer;
    result
}

/// AbstractGeometryFieldMapper.parse with GeoPointParser (PointParser
/// .parse): an array starting with a number is one [lon, lat(, z)] point
/// read straight from the parser, so its failures are not malformed
/// values; any other array holds values, each read like a single value.
/// The parser stops after a third number (the z value): the elements
/// after it reach the mapper again as values of their own.
fn parse_geo_point(
    ctx: &mut Ctx,
    f: &FieldMapping,
    node: &Node,
    ignore_malformed: bool,
    ignore_z_value: bool,
) -> Result<(), DocError> {
    match &node.val {
        JVal::Arr(items) if matches!(items.first().map(|i| &i.val), Some(JVal::Num { .. })) => {
            let number = |i: usize| match items.get(i).map(|n| &n.val) {
                Some(JVal::Num { raw, .. }) => Some(raw.parse::<f64>().expect("a JSON number")),
                _ => None,
            };
            let x = number(0).expect("a number first");
            // parser.doubleValue() of the next token: a string's text
            // through Double.parseDouble (the parser's coercion). Its
            // failure escapes PointParser.parse, past the malformed value
            // handler, so ignore_malformed does not keep the document:
            // DocumentParser wraps it as `failed to parse` where the
            // parser stands (Jackson's message located at the token's
            // start, D-0001)
            let y = match items.get(1) {
                Some(Node { val: JVal::Num { raw, .. }, .. }) => raw.parse::<f64>().expect("a JSON number"),
                Some(second @ Node { val: JVal::Str(s), .. }) => match java_parse_double(s) {
                    Ok(y) => y,
                    Err(e) if e.error_type == "feature_not_supported" => return Err(e),
                    Err(e) => return Err(failed_to_parse(&second.location(), e)),
                },
                second => {
                    // the token, where it starts, and its length: Jackson
                    // reports its own failure just after the token
                    let (at, (line, column), token, len) = match second {
                        Some(n) => {
                            let (token, len) = match &n.val {
                                JVal::Bool(true) => ("VALUE_TRUE", 4),
                                JVal::Bool(false) => ("VALUE_FALSE", 5),
                                JVal::Null => ("VALUE_NULL", 4),
                                v => (v.token_name(), 1),
                            };
                            (n.location(), (n.line, n.column), token, len)
                        }
                        None => (node.end_location(), node.end, "END_ARRAY", 1),
                    };
                    let e = DocError::new(
                        "x_content_parse_exception",
                        format!(
                            "[{line}:{}] Current token ({token}) not numeric, can not use numeric value accessors",
                            column + len
                        ),
                    );
                    return Err(failed_to_parse(&at, e));
                }
            };
            // the token the parser stands on when the point is complete
            let mut at = node.end_location();
            let mut rest: &[Node] = &[];
            if let Some(third) = items.get(2) {
                at = third.location();
                if !matches!(third.val, JVal::Num { .. }) {
                    let e = DocError::new("parse_exception", "field type does not accept > 3 dimensions");
                    return Err(failed_to_parse(&at, e));
                }
                if !ignore_z_value {
                    let z = number(2).expect("a number");
                    return Err(failed_to_parse(&at, crate::geo::assert_z_value(false, z).unwrap_err()));
                }
                rest = &items[3..];
            }
            let leaf = f.full_path.rsplit('.').next().unwrap_or_default();
            let point = crate::geo::validate(crate::geo::GeoPoint { lat: y, lon: x }, ignore_malformed, leaf)
                .map_err(|e| failed_to_parse(&at, e))?;
            index_geo_point(ctx, f, point, node).map_err(|e| failed_to_parse(&at, e))?;
            for item in rest {
                parse_geo_point(ctx, f, item, ignore_malformed, ignore_z_value)?;
            }
            Ok(())
        }
        JVal::Arr(items) => {
            // a position metric's parser does not allow multiple values
            // (named by the mapper's leaf name)
            let single = f.time_series_metric == Some("position");
            for (i, item) in items.iter().enumerate() {
                if single && i > 0 {
                    let leaf = f.full_path.rsplit('.').next().unwrap_or_default();
                    let e = DocError::new(
                        "parse_exception",
                        format!("field type for [{leaf}] does not accept more than single value"),
                    );
                    return Err(failed_to_parse(&item.location(), e));
                }
                // a null takes the null_value, if any
                if matches!(item.val, JVal::Null) {
                    geo_null_value(ctx, f, item)?;
                } else {
                    consume_geo_value(ctx, f, item, ignore_malformed, ignore_z_value)?;
                }
            }
            Ok(())
        }
        JVal::Null => geo_null_value(ctx, f, node),
        _ => consume_geo_value(ctx, f, node, ignore_malformed, ignore_z_value),
    }
}

/// PointParser: a null value indexes the mapper's null_value (validated
/// when the mapping was parsed), if it has one.
fn geo_null_value(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    match f.kind {
        LeafKind::GeoPoint { null_value: Some(p), .. } => index_geo_point(ctx, f, p, node).map_err(|e| failed_to_parse(&node.end_location(), e)),
        _ => Ok(()),
    }
}

/// PointParser.parseAndConsumeFromObject: a failure reading, validating
/// or indexing the value is a malformed value, located where the parser
/// stands after it (an object's or array's closing bracket).
fn consume_geo_value(
    ctx: &mut Ctx,
    f: &FieldMapping,
    node: &Node,
    ignore_malformed: bool,
    ignore_z_value: bool,
) -> Result<(), DocError> {
    let leaf = f.full_path.rsplit('.').next().unwrap_or_default();
    let result = crate::geo::parse_point(node, ignore_z_value)
        .and_then(|p| crate::geo::validate(p, ignore_malformed, leaf))
        .and_then(|p| index_geo_point(ctx, f, p, node));
    match result {
        Ok(()) => Ok(()),
        Err(e) if e.error_type == "feature_not_supported" => Err(e),
        Err(_) if ignore_malformed => {
            ctx.add_malformed_geo(&f.full_path, node);
            Ok(())
        }
        Err(cause) => {
            let mut e = DocError::parsing(
                &node.end_location(),
                format!("failed to parse field [{}] of type [geo_point]", f.full_path),
            );
            e.caused_by = Some(Box::new(cause));
            Err(e)
        }
    }
}

/// GeoPointFieldMapper.index: LatLonPointWithDocValues (point and doc
/// value in one field), LatLonDocValuesField or LatLonPoint; the stored
/// value is GeoPoint.toString; without doc values the field name goes to
/// _field_names.
/// DateFieldMapper.indexValue: the point, the doc value and the stored
/// value of a timestamp (in the field's resolution)
fn index_date(ctx: &mut Ctx, f: &FieldMapping, ts: i64) -> Result<(), DocError> {
    let name = f.full_path.as_str();
    // the data stream timestamp is kept for its mapper and the _id
    // (storeTimestampValueForReuse), once
    if f.full_path == TIMESTAMP_FIELD && ctx.mapping.metadata.data_stream_timestamp_enabled() {
        if ctx.timestamp.is_some() {
            return Err(DocError::iae(format!("data stream timestamp field [{TIMESTAMP_FIELD}] encountered multiple values")));
        }
        ctx.timestamp = Some(ts);
    }
    let skip = ctx.skip_index(f);
    let mut field = DocField::new(name);
    if f.index && !skip {
        field.point = Some(long_to_sortable_bytes(ts));
    }
    if f.doc_values {
        field.doc_value = Some(DocValue::SortedNumeric(ts));
        field.dv_skip_index = skip;
    }
    if field.point.is_some() || field.doc_value.is_some() {
        ctx.fields.push(field);
    }
    if f.store {
        let mut stored = DocField::new(name);
        stored.stored = Some(StoredW::Long(ts));
        ctx.fields.push(stored);
    }
    if !f.doc_values && (f.index || f.store) {
        ctx.add_to_field_names(name);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// PercolatorFieldMapper.parse

/// What turns a percolator field's query into the fields it indexes (the
/// query parser lives above this crate, which the node installs once).
pub trait PercolatorQueries: Send + Sync {
    /// The query (the field's value as sent) parsed, rewritten, checked
    /// against the mapping and indexed: the Lucene fields of the internal
    /// fields of `percolator`. A failure is the mapper's exception and the
    /// location the parser stood at when it was thrown.
    fn parse(
        &self,
        mapping: &Mapping,
        percolator: &crate::mapping::percolator::Percolator,
        query: &Node,
    ) -> Result<Vec<DocField>, (DocError, String)>;
}

static PERCOLATOR_QUERIES: std::sync::OnceLock<Box<dyn PercolatorQueries>> = std::sync::OnceLock::new();

/// Install what indexes percolator queries (once; later calls are ignored).
pub fn install_percolator_queries(queries: Box<dyn PercolatorQueries>) {
    let _ = PERCOLATOR_QUERIES.set(queries);
}

/// PercolatorFieldMapper.parse: one query per document (a second, as in an
/// array of objects, fails), its fields indexed by the installed query
/// parser; processQuery adds the field's name to _field_names when it
/// indexes the minimum_should_match field (an analyzed query), not when
/// the extraction failed.
fn parse_percolator(
    ctx: &mut Ctx,
    f: &FieldMapping,
    p: &crate::mapping::percolator::Percolator,
    node: &Node,
) -> Result<(), (DocError, String)> {
    let at = node.location();
    if ctx.fields.iter().any(|d| d.name == p.query_builder_field()) {
        return Err((DocError::iae("a document can only contain one percolator query"), at));
    }
    let Some(queries) = PERCOLATOR_QUERIES.get() else {
        return Err((DocError::new("feature_not_supported", format!("indexing the percolator field [{}] is not supported yet", f.full_path)), at));
    };
    let fields = queries.parse(ctx.mapping, p, node)?;
    let analyzed = fields.iter().any(|d| d.name == p.minimum_should_match_field());
    ctx.fields.extend(fields);
    if analyzed {
        ctx.add_to_field_names(&f.full_path);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// DocumentParser.executeIndexTimeScripts

/// What runs the field scripts of a mapping (FieldMapper.executeScript) on
/// a document being parsed: the script service lives above this crate,
/// which the node installs once.
pub trait IndexTimeScripts: Send + Sync {
    fn execute(&self, doc: &mut ScriptedDocument<'_, '_>) -> Result<(), DocError>;
}

static INDEX_TIME_SCRIPTS: std::sync::OnceLock<Box<dyn IndexTimeScripts>> = std::sync::OnceLock::new();

/// Install what runs index-time scripts (once; later calls are ignored).
pub fn install_index_time_scripts(scripts: Box<dyn IndexTimeScripts>) {
    let _ = INDEX_TIME_SCRIPTS.set(scripts);
}

/// The values a field script emits, as its field type indexes them
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptValues {
    Longs(Vec<i64>),
    Doubles(Vec<f64>),
    Strings(Vec<String>),
    /// a date's timestamps (DateFieldScript: milliseconds)
    Dates(Vec<i64>),
    Booleans(Vec<bool>),
    /// an ip's addresses as text
    Ips(Vec<String>),
    /// geo points as (lat, lon)
    Points(Vec<(f64, f64)>),
}

/// The document being parsed, as an index-time script sees it: the
/// root document's fields so far (DocumentLeafReader's document) and the
/// source as sent; its scripts' values are indexed into it.
pub struct ScriptedDocument<'a, 'm> {
    ctx: &'a mut Ctx<'m>,
    source: &'a [u8],
}

impl<'a, 'm> ScriptedDocument<'a, 'm> {
    pub fn mapping(&self) -> &Mapping {
        self.ctx.mapping
    }

    /// SourceToParse.source: the document as sent
    pub fn source(&self) -> &[u8] {
        self.source
    }

    /// the root document's Lucene fields so far
    pub fn fields(&self) -> &[DocField] {
        &self.ctx.fields
    }

    /// MappingLookup.indexTimeScriptMappers
    pub fn script_fields(&self) -> Vec<&'m FieldMapping> {
        let mapping: &'m Mapping = self.ctx.mapping;
        mapping.index_time_script_fields()
    }

    /// The field's indexValue of each value (the mapper's
    /// indexScriptValues): as a parsed value would be, without the
    /// source's offsets.
    pub fn index_values(&mut self, f: &FieldMapping, values: ScriptValues) -> Result<(), DocError> {
        let number = |raw: String, is_int: bool| Node::synthetic(JVal::Num { raw, is_int });
        match values {
            ScriptValues::Dates(v) => v.into_iter().try_for_each(|ts| index_date(self.ctx, f, ts)),
            ScriptValues::Points(v) => {
                v.into_iter().try_for_each(|(lat, lon)| {
                    index_geo_point(self.ctx, f, crate::geo::GeoPoint { lat, lon }, &Node::synthetic(JVal::Null))
                })
            }
            ScriptValues::Longs(v) => v.into_iter().try_for_each(|n| parse_create_field(self.ctx, f, &number(n.to_string(), true))),
            ScriptValues::Doubles(v) => v.into_iter().try_for_each(|d| {
                let node = match d.is_finite() {
                    true => number(format!("{d:?}"), false),
                    false => Node::synthetic(JVal::Str(crate::java_fmt::java_double(d))),
                };
                parse_create_field(self.ctx, f, &node)
            }),
            ScriptValues::Strings(v) | ScriptValues::Ips(v) => {
                v.into_iter().try_for_each(|s| parse_create_field(self.ctx, f, &Node::synthetic(JVal::Str(s))))
            }
            ScriptValues::Booleans(v) => v.into_iter().try_for_each(|b| parse_create_field(self.ctx, f, &Node::synthetic(JVal::Bool(b)))),
        }
    }

    /// DocumentParserContext.addIgnoredField (on_script_error continue)
    pub fn add_ignored(&mut self, field: &str) {
        self.ctx.add_ignored(field);
    }
}

/// executeIndexTimeScripts: the installed scripts run on the document
/// when its mapping has fields with scripts
fn execute_index_time_scripts(ctx: &mut Ctx, source: &[u8]) -> Result<(), DocError> {
    if ctx.mapping.index_time_script_fields().is_empty() {
        return Ok(());
    }
    let Some(scripts) = INDEX_TIME_SCRIPTS.get() else {
        return Err(DocError::new("feature_not_supported", "index-time scripts are not supported here"));
    };
    scripts.execute(&mut ScriptedDocument { ctx, source })
}

/// GeoPointFieldMapper.index: the point's fields, then each multi-field
/// parsing the point's geohash (GeoHashMultiFieldParser: a string token
/// at the parser's place, `at`).
fn index_geo_point(ctx: &mut Ctx, f: &FieldMapping, p: crate::geo::GeoPoint, at: &Node) -> Result<(), DocError> {
    use core_codec_lucene::geo_encoding as enc;
    let name = f.full_path.as_str();
    if f.index || f.doc_values {
        let lat = enc::encode_latitude(p.lat).map_err(DocError::iae)?;
        let lon = enc::encode_longitude(p.lon).map_err(DocError::iae)?;
        let mut field = DocField::new(name);
        if f.index {
            field.point = Some(enc::lat_lon_point(lat, lon));
            field.point_dims = 2;
        }
        if f.doc_values {
            field.doc_value = Some(DocValue::SortedNumeric(enc::lat_lon_doc_value(lat, lon)));
        }
        ctx.fields.push(field);
    }
    if f.store {
        let mut stored = DocField::new(name);
        stored.stored = Some(StoredW::Str(p.to_java_string()));
        ctx.fields.push(stored);
    }
    if !f.doc_values && (f.index || f.store) {
        ctx.add_to_field_names(name);
    }
    if !f.multi_fields.is_empty() {
        let geohash = Node { val: JVal::Str(crate::geo::string_encode(p.lon, p.lat, 12)), ..at.clone() };
        let outer = std::mem::replace(&mut ctx.in_multi_field, true);
        let result = f.multi_fields.iter().try_for_each(|sub| parse_field(ctx, sub, &geohash));
        ctx.in_multi_field = outer;
        result?;
    }
    Ok(())
}

/// FieldMapper.parse: parseCreateField, any failure rethrown as a
/// document_parsing_exception with a preview of the value.
/// The error is located where the parser stands after reading the value
/// for the preview: at an object's closing bracket.
fn parse_field(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    // a flattened value fails at the token its parser stands on (the
    // object past the depth limit, the leaf value)
    let mut node = node;
    // the parser stands on a range's closing bracket: the preview reads
    // nothing ("null")
    let mut at_end = false;
    let result = match &f.kind {
        // FieldMapper.parse: a field with a script takes no value
        _ if f.script.is_some() => {
            Err(DocError::new("illegal_argument_exception", "Cannot index data directly into a field with a [script] parameter"))
        }
        // a parse of its own: unwrapped failures
        LeafKind::Completion(c) => return parse_completion(ctx, f, c, node),
        // SparseVectorFieldMapper.parse: its failures reach DocumentParser
        // unwrapped, at the token they stood on
        LeafKind::SparseVector(_) => {
            return parse_sparse_vector(ctx, f, node).map_err(|(cause, at)| failed_to_parse(&at, cause))
        }
        // RankFeaturesFieldMapper.parse: likewise
        LeafKind::RankFeatures { positive_score_impact, .. } => {
            return parse_rank_features(ctx, f, *positive_score_impact, node).map_err(|(cause, at)| failed_to_parse(&at, cause))
        }
        // ParentJoinFieldMapper.parse: likewise
        LeafKind::Join(j) => return parse_join(ctx, f, j, node).map_err(|(cause, at)| failed_to_parse(&at, cause)),
        // PercolatorFieldMapper.parse: likewise
        LeafKind::Percolator(p) => return parse_percolator(ctx, f, p, node).map_err(|(cause, at)| failed_to_parse(&at, cause)),
        LeafKind::Range { .. } => parse_range_field(ctx, f, node).map_err(|(cause, at)| {
            match at {
                Some(n) => node = n,
                None => at_end = true,
            }
            cause
        }),
        LeafKind::Flattened(fl) => match parse_flattened(ctx, f, fl, node) {
            // what this port does not serve is not a parse failure (a
            // mapped sub-field's failure is wrapped like any other: the
            // value it stood on previewed)
            Err((cause, _)) if cause.error_type == "feature_not_supported" => return Err(cause),
            other => other.map_err(|(cause, at)| {
                node = at;
                cause
            }),
        },
        _ => match enforce_doc_values(ctx, f, node) {
            Ok(true) => Ok(()),
            Ok(false) => parse_create_field(ctx, f, node),
            Err(e) => Err(e),
        },
    };
    result.map_err(|cause| {
        let shown = match (&f.kind, &node.val) {
            _ if at_end => "null".to_string(),
            // Jackson hands out the number as the type last read from it: a
            // float field read a decimal token as a float
            (
                LeafKind::FloatingPoint { ty: FloatType::Float, .. }
                | LeafKind::Range { ty: crate::range::RangeType::Float, .. }
                | LeafKind::RankFeature(_),
                JVal::Num { raw, is_int: false },
            ) => crate::java_fmt::java_float(raw.parse::<f32>().expect("a JSON number")),
            (_, v) => preview(v),
        };
        let mut e = DocError::parsing(
            &node.end_location(),
            format!(
                "failed to parse field [{}] of type [{}] in {}. Preview of field's value: '{shown}'",
                f.full_path,
                // fieldType().typeName()
                f.kind.field_type_name(),
                ctx.document_description(),
            ),
        );
        e.caused_by = Some(Box::new(cause));
        e
    })
}

/// FieldMapper.parse before parseCreateField: a multi_value=false field
/// takes one value a document (a null counts when null_value stands in for
/// it), and a non-null value satisfies nullability=false. Ok(true): the
/// value goes to the failure column instead of the field (on_failure:
/// ignore; the field is named in _ignored).
fn enforce_doc_values(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<bool, DocError> {
    let Some(dv) = f.echo.dv_attrs.effective else { return Ok(false) };
    if !matches!(
        f.kind,
        LeafKind::Keyword { .. }
            | LeafKind::Number { .. }
            | LeafKind::FloatingPoint { .. }
            | LeafKind::ScaledFloat(_)
            | LeafKind::TokenCount(_)
            | LeafKind::Date { .. }
            | LeafKind::Boolean { .. }
            | LeafKind::Ip { .. }
            | LeafKind::Binary
            | LeafKind::Text { .. }
            | LeafKind::MatchOnlyText
    ) {
        return Ok(false);
    }
    let is_null = matches!(node.val, JVal::Null);
    if !dv.multi_value && (!is_null || f.has_null_value()) && !ctx.single_valued.insert(f.full_path.clone()) {
        match dv.on_failure {
            crate::mapping::OnFailure::Fail => {
                return Err(DocError::iae(format!(
                    "Field [{}] is configured with [multi_value=false] but encountered multiple values in the same document",
                    f.full_path
                )))
            }
            crate::mapping::OnFailure::Ignore => {
                ctx.add_ignored(&f.full_path);
                ctx.add_on_failure(&f.full_path, node);
                return Ok(true);
            }
        }
    }
    if !f.is_nullable() && !is_null {
        ctx.satisfied.insert(f.full_path.clone());
    }
    Ok(false)
}

/// Object.toString of a value XContentParser.map() read (HashMaps, ArrayLists,
/// Jackson's numbers), as messages and String.valueOf print it.
pub fn java_value_string(v: &JVal) -> String {
    preview(v)
}

/// Value preview: AbstractXContentParser.readValue(parser, HashMap::new).toString()
fn preview(v: &JVal) -> String {
    match v {
        JVal::Null => "null".into(),
        JVal::Bool(b) => b.to_string(),
        JVal::Str(s) => s.clone(),
        JVal::Num { raw, is_int } => java_number_string(raw, *is_int),
        JVal::Arr(items) => {
            let parts: Vec<String> = items.iter().map(|i| preview(&i.val)).collect();
            format!("[{}]", parts.join(", "))
        }
        JVal::Obj(entries) => {
            let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
            let ordered = core_codec_lucene::java_hash::hash_map_order(&keys);
            let parts: Vec<String> = ordered.iter().map(|&i| format!("{}={}", entries[i].0, preview(&entries[i].1.val))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// toString of the Number Jackson reads for a numeric token: Integer/Long/
/// BigInteger print canonical digits, Double prints Double.toString.
fn java_number_string(raw: &str, is_int: bool) -> String {
    if is_int {
        let (neg, digits) = match raw.strip_prefix('-') {
            Some(d) => (true, d),
            None => (false, raw),
        };
        let trimmed = digits.trim_start_matches('0');
        if trimmed.is_empty() {
            "0".into()
        } else if neg {
            format!("-{trimmed}")
        } else {
            trimmed.to_string()
        }
    } else {
        crate::java_fmt::java_double(raw.parse::<f64>().unwrap_or(f64::NAN))
    }
}

// ---------------- value coercion (XContentParser) ----------------

/// Character.isWhitespace
fn java_is_whitespace(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\u{1C}'..='\u{1F}')
        || (c.is_whitespace() && !matches!(c, '\u{A0}' | '\u{2007}' | '\u{202F}' | '\u{85}'))
}

/// Booleans.parseBoolean(text, false)
fn parse_boolean_text(text: &str) -> Result<bool, DocError> {
    if !text.chars().any(|c| !java_is_whitespace(c)) {
        return Ok(false);
    }
    match text {
        "false" => Ok(false),
        "true" => Ok(true),
        _ => Err(DocError::iae(format!("Failed to parse value [{text}] as only [true] or [false] are allowed."))),
    }
}

/// A Java floating-point literal as FloatingDecimal.readJavaFormatString
/// reads it: surrounding whitespace (chars <= ' ') trimmed, an optional
/// sign, then NaN, Infinity, a decimal or a hexadecimal significand.
enum JavaFloat<'a> {
    NaN,
    Infinity { neg: bool },
    /// the digits, without sign and type suffix
    Decimal { neg: bool, body: &'a str },
    Hex,
}

fn java_float_literal(text: &str) -> Result<JavaFloat<'_>, DocError> {
    let nfe = |s: &str| DocError::new("number_format_exception", format!("For input string: \"{s}\""));
    let t = text.trim_matches(|c: char| c <= ' ');
    if t.is_empty() {
        return Err(DocError::new("number_format_exception", "empty String"));
    }
    let (neg, body) = match t.as_bytes()[0] {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, t),
    };
    if body == "NaN" {
        return Ok(JavaFloat::NaN);
    }
    if body == "Infinity" {
        return Ok(JavaFloat::Infinity { neg });
    }
    let digits_from = |b: &[u8], mut i: usize, hex: bool| {
        while i < b.len() && (if hex { b[i].is_ascii_hexdigit() } else { b[i].is_ascii_digit() }) {
            i += 1;
        }
        i
    };
    let hex = body.starts_with("0x") || body.starts_with("0X");
    let significand = if hex { &body[2..] } else { body };
    let unsuffixed = significand.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(significand);
    let b = unsuffixed.as_bytes();
    let mut i = digits_from(b, 0, hex);
    let mut digits = i;
    if i < b.len() && b[i] == b'.' {
        let s = i + 1;
        i = digits_from(b, s, hex);
        digits += i - s;
    }
    if digits == 0 {
        return Err(nfe(t));
    }
    // a hexadecimal significand needs a binary exponent, a decimal one may
    // have a decimal exponent
    let exponent_mark: &[u8] = if hex { b"pP" } else { b"eE" };
    if i < b.len() && exponent_mark.contains(&b[i]) {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let s = i;
        i = digits_from(b, i, false);
        if i == s {
            return Err(nfe(t));
        }
    } else if hex {
        return Err(nfe(t));
    }
    if i != b.len() {
        return Err(nfe(t));
    }
    Ok(if hex { JavaFloat::Hex } else { JavaFloat::Decimal { neg, body: unsuffixed } })
}

/// Double.parseDouble (hexadecimal floats are rejected as not supported yet).
pub fn java_parse_double(text: &str) -> Result<f64, DocError> {
    Ok(match java_float_literal(text)? {
        JavaFloat::NaN => f64::NAN,
        JavaFloat::Infinity { neg } => if neg { f64::NEG_INFINITY } else { f64::INFINITY },
        JavaFloat::Decimal { neg, body } => {
            let v = body.parse::<f64>().expect("a validated decimal literal");
            if neg { -v } else { v }
        }
        JavaFloat::Hex => return Err(hex_not_supported(text)),
    })
}

/// Float.parseFloat: rounded once, straight from the decimal digits.
pub fn java_parse_float(text: &str) -> Result<f32, DocError> {
    Ok(match java_float_literal(text)? {
        JavaFloat::NaN => f32::NAN,
        JavaFloat::Infinity { neg } => if neg { f32::NEG_INFINITY } else { f32::INFINITY },
        JavaFloat::Decimal { neg, body } => {
            let v = body.parse::<f32>().expect("a validated decimal literal");
            if neg { -v } else { v }
        }
        JavaFloat::Hex => return Err(hex_not_supported(text)),
    })
}

fn hex_not_supported(text: &str) -> DocError {
    DocError::new(
        "feature_not_supported",
        format!("hexadecimal floating-point value [{}] is not supported yet", text.trim_matches(|c: char| c <= ' ')),
    )
}

/// Long.parseLong succeeds: an optional sign, decimal digits, in range.
/// (Long.parseLong also takes non-ASCII Unicode digits; such strings are
/// not numbers here, which changes the outcome only under numeric_detection.)
fn java_parses_long(text: &str) -> bool {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    !digits.is_empty()
        && digits.bytes().all(|c| c.is_ascii_digit())
        && text.strip_prefix('+').unwrap_or(text).parse::<i64>().is_ok()
}

/// NumberType.FLOAT / DOUBLE parse of a string (AbstractXContentParser
/// floatValue / doubleValue with a VALUE_STRING token).
fn floating_from_string(text: &str, coerce: bool, ty: FloatType) -> Result<f64, DocError> {
    if !coerce {
        let class = match ty {
            FloatType::HalfFloat | FloatType::Float => "Float",
            FloatType::Double => "Double",
        };
        return Err(DocError::iae(format!("{class} value passed as String")));
    }
    let len = text.encode_utf16().count();
    if len > MAX_NUMERIC_STRING_LENGTH {
        return Err(DocError::iae(format!(
            "Numeric value length [{len}] exceeds the maximum of [{MAX_NUMERIC_STRING_LENGTH}]"
        )));
    }
    match ty {
        FloatType::HalfFloat | FloatType::Float => java_parse_float(text).map(f64::from),
        FloatType::Double => java_parse_double(text),
    }
}

/// Jackson's getFloatValue / getDoubleValue for a numeric token: each is
/// one correctly rounded conversion of the token's digits.
fn floating_from_number(raw: &str, ty: FloatType) -> f64 {
    match ty {
        FloatType::HalfFloat | FloatType::Float => f64::from(raw.parse::<f32>().expect("a JSON number")),
        FloatType::Double => raw.parse::<f64>().expect("a JSON number"),
    }
}

/// NumberType.HALF_FLOAT / FLOAT validateFiniteValue, DOUBLE validateParsed
/// (half_float: the value must stay finite once rounded to a half float)
fn validate_finite(v: f64, ty: FloatType) -> Result<f64, DocError> {
    let finite = match ty {
        FloatType::HalfFloat => core_codec_lucene::half_float::round_to_half_float(v as f32).is_finite(),
        _ => v.is_finite(),
    };
    if finite {
        return Ok(v);
    }
    let shown = match ty {
        FloatType::HalfFloat | FloatType::Float => crate::java_fmt::java_float(v as f32),
        FloatType::Double => crate::java_fmt::java_double(v),
    };
    Err(DocError::iae(format!("[{}] supports only finite values, but got [{shown}]", ty.name())))
}

/// AbstractXContentParser.toLong(text, coerce): Long.parseLong, then
/// BigDecimal with ES's scale rules.
pub fn to_long(text: &str, coerce: bool) -> Result<i64, DocError> {
    let b = text.as_bytes();
    // Long.parseLong: optional sign, then ASCII digits
    let digits_from = usize::from(matches!(b.first(), Some(b'-' | b'+')));
    if b.len() > digits_from && b[digits_from..].iter().all(|c| c.is_ascii_digit()) {
        if let Ok(v) = text.strip_prefix('+').unwrap_or(text).parse::<i64>() {
            return Ok(v);
        }
    }
    let out_of_range = || DocError::iae(format!("Value [{text}] is out of range for a long"));
    let nfe = || DocError::iae(format!("For input string: \"{text}\""));
    // new BigDecimal(text)
    let mut i = 0;
    let neg = match b.first() {
        Some(b'-') => {
            i = 1;
            true
        }
        Some(b'+') => {
            i = 1;
            false
        }
        _ => false,
    };
    let mut digits = String::new();
    while i < b.len() && b[i].is_ascii_digit() {
        digits.push(b[i] as char);
        i += 1;
    }
    let mut frac_len: i64 = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            digits.push(b[i] as char);
            frac_len += 1;
            i += 1;
        }
    }
    if digits.is_empty() {
        return Err(nfe());
    }
    let mut exp: i64 = 0;
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        let s = i;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let ds = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == ds {
            return Err(nfe());
        }
        exp = text[s..i].trim_start_matches('+').parse::<i32>().map_err(|_| nfe())? as i64;
    }
    if i != b.len() {
        return Err(nfe());
    }
    let scale = frac_len - exp;
    if scale < -19 {
        return Err(out_of_range());
    }
    let int_digits: String = if scale > 19 {
        if coerce {
            "0".into()
        } else {
            return Err(DocError::iae(format!("Value [{text}] has a decimal part")));
        }
    } else if scale >= 0 {
        let keep = digits.len().saturating_sub(scale as usize);
        let dropped = &digits[keep..];
        if !coerce && dropped.bytes().any(|c| c != b'0') {
            return Err(DocError::iae(format!("Value [{text}] has a decimal part")));
        }
        digits[..keep].to_string()
    } else {
        format!("{digits}{}", "0".repeat((-scale) as usize))
    };
    let mag = int_digits.trim_start_matches('0');
    if mag.len() > 19 {
        return Err(out_of_range());
    }
    let m: i128 = if mag.is_empty() { 0 } else { mag.parse::<i128>().map_err(|_| out_of_range())? };
    let v = if neg { -m } else { m };
    if v > i64::MAX as i128 || v < i64::MIN as i128 {
        return Err(out_of_range());
    }
    Ok(v as i64)
}

/// The integer value of a numeric string for an integer-family field
/// (longValue / intValue / shortValue with a VALUE_STRING token).
pub fn parse_integer_text(text: &str, coerce: bool, ty: NumberType) -> Result<i64, String> {
    integer_from_string(text, coerce, ty).map_err(|e| e.reason)
}

/// AbstractXContentParser.longValue() on a VALUE_STRING token (coerce on):
/// the length guard, then toLong. Request bodies read numbers this way.
pub fn string_long_value(text: &str) -> Result<i64, DocError> {
    integer_from_string(text, true, NumberType::Long)
}

fn integer_from_string(text: &str, coerce: bool, ty: NumberType) -> Result<i64, DocError> {
    if !coerce {
        let class = match ty {
            NumberType::Long => "Long",
            NumberType::Short => "Short",
            NumberType::Integer | NumberType::Byte => "Integer",
        };
        return Err(DocError::iae(format!("{class} value passed as String")));
    }
    let len = text.encode_utf16().count();
    if len > MAX_NUMERIC_STRING_LENGTH {
        return Err(DocError::iae(format!(
            "Numeric value length [{len}] exceeds the maximum of [{MAX_NUMERIC_STRING_LENGTH}]"
        )));
    }
    let v = match ty {
        NumberType::Long => return to_long(text, coerce),
        NumberType::Integer | NumberType::Byte => {
            let d = java_parse_double(text)?;
            if d < i32::MIN as f64 || d > i32::MAX as f64 {
                return Err(DocError::iae(format!("Value [{text}] is out of range for an integer")));
            }
            d as i32 as i64
        }
        NumberType::Short => {
            let d = java_parse_double(text)?;
            if d < i16::MIN as f64 || d > i16::MAX as f64 {
                return Err(DocError::iae(format!("Value [{text}] is out of range for a short")));
            }
            d as i16 as i64
        }
    };
    if ty == NumberType::Byte && (v < i8::MIN as i64 || v > i8::MAX as i64) {
        return Err(DocError::iae(format!("Value [{v}] is out of range for a byte")));
    }
    Ok(v)
}

/// Jackson's getIntValue/getLongValue/getShortValue for a numeric token,
/// then ensureNumberConversion when coerce is off.
fn integer_from_number(raw: &str, is_int: bool, coerce: bool, ty: NumberType, location: &str) -> Result<i64, DocError> {
    let coercion = |msg: String| DocError::new("x_content_parse_exception", format!("[{location}] {msg}"));
    let (lo, hi, range_name) = match ty {
        NumberType::Long => (i64::MIN as i128, i64::MAX as i128, "long (-9223372036854775808 - 9223372036854775807)"),
        _ => (i32::MIN as i128, i32::MAX as i128, "int (-2147483648 - 2147483647)"),
    };
    let v: i64 = if is_int {
        let parsed = raw.parse::<i128>().ok().filter(|v| (lo..=hi).contains(v));
        match parsed {
            Some(v) => v as i64,
            None => return Err(coercion(format!("Numeric value ({raw}) out of range of {range_name}"))),
        }
    } else {
        let d = raw.parse::<f64>().unwrap_or(f64::NAN);
        if d < lo as f64 || d > hi as f64 {
            return Err(coercion(format!("Numeric value ({raw}) out of range of {range_name}")));
        }
        let v = if ty == NumberType::Long { d as i64 } else { d as i32 as i64 };
        if !coerce && v as f64 != d {
            let class = match ty {
                NumberType::Long => "Long",
                NumberType::Short => "Short",
                NumberType::Integer | NumberType::Byte => "Integer",
            };
            return Err(DocError::iae(format!(
                "{} cannot be converted to {class} without data loss",
                crate::java_fmt::java_double(d)
            )));
        }
        v
    };
    match ty {
        NumberType::Short if v < i16::MIN as i64 || v > i16::MAX as i64 => {
            Err(coercion(format!("Numeric value ({raw}) out of range of Java short")))
        }
        NumberType::Byte if v < i8::MIN as i64 || v > i8::MAX as i64 => {
            Err(DocError::iae(format!("Value [{v}] is out of range for a byte")))
        }
        _ => Ok(v),
    }
}

/// XContentParser.text() for the current token: the JSON parser refuses a
/// non-value token with an IllegalArgumentException, the made-up object of
/// a dotted key (DotExpandingXContentParser) with an IllegalStateException
/// canUseSyntheticSourceDelegateForSyntheticSource: the text field's
/// keyword delegate keeps the value (none over its ignore_above, which a
/// strictly columnar index does not apply: IgnoreAbove.isNoOp).
fn delegate_keeps(f: &FieldMapping, value: &str, columnar: bool) -> bool {
    crate::synthetic::text_delegate(f).is_some_and(|d| match &d.kind {
        LeafKind::Keyword { ignore_above, .. } => columnar || ignore_above.is_none_or(|l| value.encode_utf16().count() <= l),
        _ => false,
    })
}

fn text_of(node: &Node) -> Result<String, DocError> {
    node.val.text().ok_or_else(|| {
        let (at, token) = (node.location(), node.val.token_name());
        if node.expanded {
            DocError::new("illegal_state_exception", format!("Can't get text on a {token} at {at}"))
        } else {
            DocError::iae(format!("Expected text at {at} but found {token}"))
        }
    })
}

/// RangeType.parseFrom (`from`) or parseTo of one bound: NumberType.parse
/// with the field's coerce, a date through the field's date math parser
/// (rounding up an exclusive `from` and an inclusive `to`; "now" refused),
/// an address; an exclusive bound moved in by one step.
fn parse_range_bound(
    ty: crate::range::RangeType,
    coerce: bool,
    formatter: &crate::date::DateFormatter,
    node: &Node,
    from: bool,
    included: bool,
) -> Result<crate::range::Bound, DocError> {
    use crate::range::{Bound, RangeType};
    // Jackson's numeric accessors on a token that is not a number
    let not_numeric = |node: &Node| {
        let token = match &node.val {
            JVal::Bool(true) => "VALUE_TRUE",
            JVal::Bool(false) => "VALUE_FALSE",
            v => v.token_name(),
        };
        DocError::new(
            "x_content_parse_exception",
            format!("[{}] Current token ({token}) not numeric, can not use numeric value accessors", node.location()),
        )
    };
    let value = match ty {
        RangeType::Integer | RangeType::Long => {
            let nt = if ty == RangeType::Integer { NumberType::Integer } else { NumberType::Long };
            let v = match &node.val {
                JVal::Str(s) => integer_from_string(s, coerce, nt)?,
                JVal::Num { raw, is_int } => integer_from_number(raw, *is_int, coerce, nt, &node.location())?,
                _ => return Err(not_numeric(node)),
            };
            if ty == RangeType::Integer {
                Bound::Int(v as i32)
            } else {
                Bound::Long(v)
            }
        }
        RangeType::Float | RangeType::Double => {
            let ft = if ty == RangeType::Float { FloatType::Float } else { FloatType::Double };
            let v = match &node.val {
                JVal::Str(s) => floating_from_string(s, coerce, ft)?,
                JVal::Num { raw, .. } => floating_from_number(raw, ft),
                _ => return Err(not_numeric(node)),
            };
            let v = validate_finite(v, ft)?;
            if ty == RangeType::Float {
                Bound::Float(v as f32)
            } else {
                Bound::Double(v)
            }
        }
        RangeType::Date => {
            let text = text_of(node)?;
            let round_up = if from { !included } else { included };
            let ms = formatter
                .parse_date_math_now(&text, crate::date::Now::Indexing, round_up, crate::date::Resolution::Milliseconds, 0)
                .map_err(|e| match e {
                    crate::date::DateMathError::Parse(reason, cause) => {
                        let mut out = DocError::new("parse_exception", reason);
                        out.caused_by = cause.map(|c| Box::new(date_error(&c)));
                        out
                    }
                    crate::date::DateMathError::Convert(c) => date_error(&c),
                    crate::date::DateMathError::Unsupported(m) => DocError::new("feature_not_supported", m),
                })?;
            Bound::Long(ms)
        }
        RangeType::Ip => {
            let text = text_of(node)?;
            Bound::Ip(crate::inet::for_string(&text).map_err(DocError::iae)?.encode())
        }
    };
    let moved = match (included, from) {
        (true, _) => Ok(value),
        (false, true) => ty.next_up(value),
        (false, false) => ty.next_down(value),
    };
    moved.map_err(|(t, m)| DocError::new(t, m))
}

/// RangeFieldMapper.parseCreateField: a range (an object of gt/gte/lt/lte,
/// or an ip_range's CIDR string), then RangeType.createFields: the range
/// as a two-dimension point (Lucene's checks failing the document), its
/// doc value, its stored Range.toString. A failure comes with the node
/// the parser stood on (None: the range's closing bracket).
fn parse_range_field<'n>(ctx: &mut Ctx, f: &FieldMapping, node: &'n Node) -> Result<(), (DocError, Option<&'n Node>)> {
    use crate::range::{Bound, Range, RangeType};
    let LeafKind::Range { ty, coerce, formatter, .. } = &f.kind else {
        unreachable!("a range field")
    };
    let (ty, coerce) = (*ty, *coerce);
    let name = f.full_path.as_str();
    let range = match &node.val {
        JVal::Null => return Ok(()),
        // parseIpRangeFromCidr
        JVal::Str(s) if ty == RangeType::Ip => {
            let (lower, upper) = crate::inet::ip_range_from_cidr(s).map_err(|(t, m)| (DocError::new(t, m), Some(node)))?;
            Range { from: Bound::Ip(lower.encode()), to: Bound::Ip(upper.encode()), include_from: true, include_to: true }
        }
        JVal::Obj(entries) => {
            let (mut parsed_from, mut parsed_to) = (None, None);
            let (mut include_from, mut include_to) = (true, true);
            for (k, v) in entries {
                match k.as_str() {
                    "gt" | "gte" => {
                        include_from = k == "gte";
                        if !matches!(v.val, JVal::Null) {
                            let b = parse_range_bound(ty, coerce, formatter, v, true, include_from).map_err(|e| (e, Some(v)))?;
                            parsed_from = Some(b);
                        }
                    }
                    "lt" | "lte" => {
                        include_to = k == "lte";
                        if !matches!(v.val, JVal::Null) {
                            let b = parse_range_bound(ty, coerce, formatter, v, false, include_to).map_err(|e| (e, Some(v)))?;
                            parsed_to = Some(b);
                        }
                    }
                    _ => {
                        return Err((
                            DocError::parsing(&v.location(), format!("error parsing field [{name}], with unknown parameter [{k}]")),
                            Some(v),
                        ))
                    }
                }
            }
            let ends = |e: (&str, String)| (DocError::new(e.0, e.1), None);
            let from = match parsed_from {
                Some(b) => b,
                None => ty.default_from(include_from).map_err(ends)?,
            };
            let to = match parsed_to {
                Some(b) => b,
                None => ty.default_to(include_to).map_err(ends)?,
            };
            Range { from, to, include_from, include_to }
        }
        _ => {
            // parser.currentName(): the value's field name, none for an
            // array element
            let current = if ctx.array_parent { "null" } else { name.rsplit('.').next().unwrap_or(name) };
            return Err((
                DocError::parsing(&node.location(), format!("error parsing field [{name}], expected an object but got {current}")),
                Some(node),
            ));
        }
    };
    // getRangeField: LongRange, IntRange, FloatRange, DoubleRange,
    // InetAddressRange (their verifyAndEncode)
    let point = if f.index {
        use core_codec_lucene::range_field as rf;
        let encoded = match (range.from, range.to) {
            (Bound::Int(a), Bound::Int(b)) => rf::encode_int_range(a, b),
            (Bound::Long(a), Bound::Long(b)) => rf::encode_long_range(a, b),
            (Bound::Float(a), Bound::Float(b)) => rf::encode_float_range(a, b, crate::java_fmt::java_float),
            (Bound::Double(a), Bound::Double(b)) => rf::encode_double_range(a, b, crate::java_fmt::java_double),
            (Bound::Ip(a), Bound::Ip(b)) => rf::encode_inet_range(&a, &b),
            _ => unreachable!("bounds of one type"),
        };
        Some(encoded.map_err(|m| (DocError::iae(m), None))?)
    } else {
        None
    };
    if f.doc_values {
        ctx.add_range_doc_value(name, ty, range);
    }
    if let Some(p) = point {
        let mut field = DocField::new(name);
        field.point = Some(p);
        field.point_dims = 2;
        ctx.fields.push(field);
    }
    if f.store {
        let mut stored = DocField::new(name);
        stored.stored = Some(StoredW::Str(range.to_java_string(ty)));
        ctx.fields.push(stored);
    }
    if !f.doc_values && (f.index || f.store) {
        ctx.add_to_field_names(name);
    }
    Ok(())
}

/// FlattenedFieldMapper.parseCreateField; a failure comes with the node
/// the parser stood on (FieldMapper.parse previews the value read from
/// there).
fn parse_flattened<'n>(
    ctx: &mut Ctx,
    f: &FieldMapping,
    fl: &crate::mapping::Flattened,
    node: &'n Node,
) -> Result<(), (DocError, &'n Node)> {
    let name = f.full_path.as_str();
    if matches!(node.val, JVal::Null) {
        return Ok(());
    }
    // IndexType.NONE: the value is skipped
    if !f.index && !f.doc_values {
        return Ok(());
    }
    // FlattenedFieldParser.parse: ensureExpectedToken(START_OBJECT)
    let JVal::Obj(entries) = &node.val else {
        return Err((
            DocError::parsing_at(
                node,
                format!("Failed to parse object: expecting token of type [START_OBJECT] but found [{}]", node.val.token_name()),
            ),
            node,
        ));
    };
    let mut path = Vec::new();
    flatten_object(ctx, f, fl, entries, &mut path)?;
    if !f.doc_values {
        ctx.add_to_field_names(name);
    }
    Ok(())
}

/// FlattenedFieldParser.parseObject: each entry of an object under the
/// keys of the objects above it (`path`).
fn flatten_object<'n>(
    ctx: &mut Ctx,
    f: &FieldMapping,
    fl: &crate::mapping::Flattened,
    entries: &'n [(String, Node)],
    path: &mut Vec<String>,
) -> Result<(), (DocError, &'n Node)> {
    for (name, value) in entries {
        flatten_value(ctx, f, fl, name, value, path)?;
    }
    Ok(())
}

/// FlattenedFieldParser.parseFieldValue: an object adds its key to the
/// path (within the depth limit), an array's elements are values of the
/// same key, and a leaf value (its text, as the parser gives it) or a null
/// is added under its key.
fn flatten_value<'n>(
    ctx: &mut Ctx,
    f: &FieldMapping,
    fl: &crate::mapping::Flattened,
    name: &str,
    node: &'n Node,
    path: &mut Vec<String>,
) -> Result<(), (DocError, &'n Node)> {
    let at = |e: DocError| (e, node);
    match &node.val {
        JVal::Obj(entries) => {
            path.push(name.to_string());
            // validateDepthLimit
            if path.len() as i64 + 1 > fl.depth_limit as i64 {
                return Err(at(DocError::iae(format!(
                    "The provided [flattened] field [{}] exceeds the maximum depth limit of [{}].",
                    f.full_path, fl.depth_limit
                ))));
            }
            flatten_object(ctx, f, fl, entries, path)?;
            path.pop();
            Ok(())
        }
        JVal::Arr(items) => items.iter().try_for_each(|item| flatten_value(ctx, f, fl, name, item, path)),
        JVal::Null => {
            let key = flattened_key(path, name).map_err(at)?;
            if let Some(sub) = fl.mapped_sub_field(&f.full_path, &key) {
                return parse_mapped_sub_field(ctx, sub, node).map_err(at);
            }
            match &fl.null_value {
                Some(v) => add_flattened_value(ctx, f, &key, v).map_err(at),
                // a null slot with its key, in document order
                None if ctx.mapping.flattened_layout(f).is_some_and(|l| l.array_order) => {
                    let keyed_name = format!("{}{FLATTENED_KEYED_SUFFIX}", f.full_path);
                    ctx.record_keyed_slot(&keyed_name, format!("{key}\0").into_bytes(), true);
                    Ok(())
                }
                // preserve_leaf_arrays exact: a null slot of the key
                None if ctx.mapping.flattened_layout(f).is_some_and(|l| l.exact) => {
                    ctx.flattened_offsets_of(&f.full_path, &key).record_null();
                    Ok(())
                }
                None => Ok(()),
            }
        }
        _ => {
            let key = flattened_key(path, name).map_err(at)?;
            if let Some(sub) = fl.mapped_sub_field(&f.full_path, &key) {
                return parse_mapped_sub_field(ctx, sub, node).map_err(at);
            }
            add_flattened_value(ctx, f, &key, &text_of(node).map_err(at)?).map_err(at)
        }
    }
}

/// FlattenedFieldParser.addField and addNull of a key that is a mapped
/// sub-field: FallbackPostMapper.parseField, the sub-field's mapper
/// parsing the value (or null) the parser stands on, kept for synthetic
/// source first when the sub-field cannot rebuild it. An array's
/// elements come one by one.
fn parse_mapped_sub_field(ctx: &mut Ctx, sub: &FieldMapping, node: &Node) -> Result<(), DocError> {
    parse_leaf(ctx, sub, node, node)
}

/// ContentPath.pathAsText: the keys joined by dots; a key may not hold
/// the separator of keyed values.
fn flattened_key(path: &[String], name: &str) -> Result<String, DocError> {
    let mut key = path.join(".");
    if !key.is_empty() {
        key.push('.');
    }
    key.push_str(name);
    if key.contains('\0') {
        return Err(DocError::iae(format!(
            "Keys in [flattened] fields cannot contain the reserved character \\0. Offending key: [{key}]."
        )));
    }
    Ok(key)
}

/// FlattenedFieldParser.addField: the value under the field's name and
/// `key\0value` under `<name>._keyed`, both indexed as StringFields (docs,
/// no norms) when the field indexes terms, and kept in doc values: sorted
/// sets, or (usesBinaryDocValues) SeparateCount binary doc values of the
/// sorted unique values, the keyed ones as KeyedArrayOrderInlineNull slots
/// in a strictly columnar index; the root's only with its terms
/// (hasRootDocValues). A value longer than ignore_above is only kept (as
/// its keyed form) for synthetic source.
fn add_flattened_value(
    ctx: &mut Ctx,
    f: &FieldMapping,
    key: &str,
    value: &str,
) -> Result<(), DocError> {
    let layout = ctx.mapping.flattened_layout(f).expect("a flattened field");
    let root = f.full_path.as_str();
    let keyed_name = format!("{root}{FLATTENED_KEYED_SUFFIX}");
    let mut keyed = Vec::with_capacity(key.len() + 1 + value.len());
    keyed.extend_from_slice(key.as_bytes());
    keyed.push(0);
    keyed.extend_from_slice(value.as_bytes());
    if layout.ignore_above.is_some_and(|limit| value.encode_utf16().count() > limit) {
        if ctx.synthetic {
            // (the slot it takes in the key's array, outside document order)
            if layout.exact && !layout.array_order {
                ctx.flattened_offsets_of(root, key).record_offset(OffsetKey::Bytes(value.as_bytes().to_vec()));
            }
            let name = format!("{root}{FLATTENED_KEYED_IGNORED_SUFFIX}");
            if layout.ignored_binary {
                // SORTED where the slots keep duplicates, else SORTED_UNIQUE
                let ordering = if layout.array_order { ValueOrdering::Sorted } else { ValueOrdering::SortedUnique };
                ctx.add_separate_count_value_ordered(&name, keyed, ordering);
            } else {
                let mut copy = DocField::new(name);
                copy.stored = Some(StoredW::Bin(keyed));
                ctx.fields.push(copy);
            }
        }
        return Ok(());
    }
    // the keyed value within IndexWriter.MAX_TERM_LENGTH, or the
    // non-indexed limit (IndexSettings.maxValueLength)
    let limit = layout.max_keyed_value_length;
    if keyed.len() > limit {
        let shown: String = key.chars().take(50).collect();
        return Err(DocError::iae(format!(
            "Flattened field [{root}] contains a field whose keyed encoding is longer than the allowed max length of {limit} bytes. Key length: {}, value length: {} for key starting with [{shown}]",
            key.encode_utf16().count(),
            value.encode_utf16().count()
        )));
    }
    // preserve_leaf_arrays exact, outside document order: the value's
    // slot in its key's array
    if f.doc_values && layout.exact && !layout.array_order {
        ctx.flattened_offsets_of(root, key).record_offset(OffsetKey::Bytes(value.as_bytes().to_vec()));
    }
    if !layout.binary || !f.doc_values {
        for (name, bytes, doc_values) in
            [(root.to_string(), value.as_bytes().to_vec(), f.doc_values && layout.root_doc_values), (keyed_name, keyed, f.doc_values)]
        {
            if !f.index && !doc_values {
                continue;
            }
            let mut field = DocField::new(name);
            if f.index {
                field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(bytes.clone())));
            }
            if doc_values {
                field.doc_value = Some(DocValue::SortedSet(bytes));
            }
            ctx.fields.push(field);
        }
        return flattened_dimension(ctx, f, key, value);
    }
    if f.index {
        for (name, bytes) in [(root.to_string(), value.as_bytes().to_vec()), (keyed_name.clone(), keyed.clone())] {
            let mut field = DocField::new(name);
            field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(bytes)));
            ctx.fields.push(field);
        }
    }
    if layout.root_doc_values {
        ctx.add_separate_count_value_ordered(root, value.as_bytes().to_vec(), ValueOrdering::SortedUnique);
    }
    match layout.array_order {
        true => ctx.record_keyed_slot(&keyed_name, keyed, false),
        false => ctx.add_separate_count_value_ordered(&keyed_name, keyed, ValueOrdering::SortedUnique),
    }
    flattened_dimension(ctx, f, key, value)
}

/// FlattenedFieldParser.addField's writeDimensionRouting: the value of a
/// key the field lists in time_series_dimensions is a dimension of a
/// time_series document, named <root>.<key>.
fn flattened_dimension(ctx: &mut Ctx, f: &FieldMapping, key: &str, value: &str) -> Result<(), DocError> {
    let LeafKind::Flattened(fl) = &f.kind else { return Ok(()) };
    if !fl.time_series_dimensions.iter().any(|d| d == key) {
        return Ok(());
    }
    if let Some(dims) = ctx.routing_fields.as_mut() {
        let name = format!("{}.{key}", f.full_path);
        dims.add_string(&name, value.as_bytes()).map_err(|e| DocError::new("feature_not_supported", e))?;
    }
    Ok(())
}

/// FlattenedFieldMapper.KEYED_FIELD_SUFFIX
pub const FLATTENED_KEYED_SUFFIX: &str = "._keyed";
/// FlattenedFieldMapper.KEYED_IGNORED_VALUES_FIELD_SUFFIX
pub const FLATTENED_KEYED_IGNORED_SUFFIX: &str = "._keyed._ignored";

/// CustomBinaryDocValuesField.binaryValue: the values sorted (unsigned)
/// and unique, as vInt count then vInt length + bytes each.
fn encode_binary_doc_value(mut values: Vec<Vec<u8>>) -> Vec<u8> {
    values.sort();
    values.dedup();
    let mut out = Vec::new();
    let vint = |out: &mut Vec<u8>, mut v: u32| {
        while v & !0x7f != 0 {
            out.push((v & 0x7f) as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    };
    vint(&mut out, values.len() as u32);
    for v in &values {
        vint(&mut out, v.len() as u32);
        out.extend_from_slice(v);
    }
    out
}

/// Jackson's getBinaryValue on a VALUE_STRING with Base64Variants'
/// default MIME-NO-LINEFEEDS variant (Jackson is not mirrored here; the
/// rules were taken from a live 9.6.0 node): the standard alphabet in
/// 4-character units, padding required, whitespace (any char <= 0x20)
/// only between units, units after a padded one decoded on.
pub fn decode_base64_mime(s: &str) -> Result<Vec<u8>, String> {
    const PREFIX: &str = "Failed to decode VALUE_STRING as base64 (MIME-NO-LINEFEEDS)";
    fn value(c: char) -> Option<u32> {
        Some(match c {
            'A'..='Z' => c as u32 - 'A' as u32,
            'a'..='z' => c as u32 - 'a' as u32 + 26,
            '0'..='9' => c as u32 - '0' as u32 + 52,
            '+' => 62,
            '/' => 63,
            _ => return None,
        })
    }
    let illegal = |c: char| format!("{PREFIX}: Illegal character '{c}' (code 0x{:x}) in base64 content", c as u32);
    let end_quote = || illegal('"');
    let missing_padding = || {
        "Unexpected end of base64-encoded String: base64 variant 'MIME-NO-LINEFEEDS' expects padding (one or more '=' characters) at the end. This Base64Variant might have been incorrectly configured".to_string()
    };
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    loop {
        // the first char of a unit; whitespace between units is skipped
        let c0 = loop {
            match chars.next() {
                None => return Ok(out),
                Some(c) if c as u32 <= 0x20 => continue,
                Some(c) => break c,
            }
        };
        let mut bits = value(c0).ok_or_else(|| illegal(c0))?;
        let unit = |n: u32, chars: &mut std::iter::Peekable<std::str::Chars>| -> Result<Option<char>, String> {
            match chars.next() {
                None => Ok(None),
                Some(c) if c as u32 <= 0x20 => Err(format!(
                    "{PREFIX}: Illegal white space character (code 0x{:x}) as character #{n} of 4-char base64 unit: can only used between units",
                    c as u32
                )),
                Some(c) => Ok(Some(c)),
            }
        };
        // #2: a base64 char
        let c1 = unit(2, &mut chars)?.ok_or_else(end_quote)?;
        if c1 == '=' {
            return Err(format!("{PREFIX}: Unexpected padding character ('=') as character #2 of 4-char base64 unit: padding only legal as 3rd or 4th character"));
        }
        bits = (bits << 6) | value(c1).ok_or_else(|| illegal(c1))?;
        // #3: a base64 char or padding
        let Some(c2) = unit(3, &mut chars)? else { return Err(missing_padding()) };
        if c2 == '=' {
            // #4 must be padding too
            match unit(4, &mut chars)? {
                Some('=') => {
                    out.push((bits >> 4) as u8);
                    continue;
                }
                Some(c) => return Err(illegal(c)),
                None => return Err(end_quote()),
            }
        }
        bits = (bits << 6) | value(c2).ok_or_else(|| illegal(c2))?;
        // #4: a base64 char or padding
        let Some(c3) = unit(4, &mut chars)? else { return Err(missing_padding()) };
        if c3 == '=' {
            out.push((bits >> 10) as u8);
            out.push((bits >> 2) as u8);
            continue;
        }
        bits = (bits << 6) | value(c3).ok_or_else(|| illegal(c3))?;
        out.push((bits >> 16) as u8);
        out.push((bits >> 8) as u8);
        out.push(bits as u8);
    }
}

// ---------------- parseCreateField per type ----------------

/// KeywordFieldMapper.normalizeValue: the one token the field's normalizer
/// makes of the value. The ported normalizers (the keyword tokenizer and
/// filters that map a token to one token) always make one; the failure's
/// message would print the analyzer's Java toString, which has no
/// counterpart here.
pub fn normalize_keyword(normalizer: &crate::analysis::NamedAnalyzer, value: &str) -> Result<String, DocError> {
    normalizer.normalize_value(value).map_err(|n| {
        let got = if n == 0 { "0" } else { "2+" };
        DocError::new(
            "illegal_state_exception",
            format!(
                "The normalization token stream is expected to produce exactly 1 token, but got {got} for analyzer [{}] and input \"{value}\"",
                normalizer.name
            ),
        )
    })
}

fn parse_create_field(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    let name = f.full_path.as_str();
    match &f.kind {
        LeafKind::Flattened(fl) => parse_flattened(ctx, f, fl, node).map_err(|(cause, _)| cause)?,
        LeafKind::Range { .. } => parse_range_field(ctx, f, node).map_err(|(cause, _)| cause)?,
        LeafKind::SparseVector(_) => unreachable!("sparse_vector values are parsed by parse_sparse_vector"),
        LeafKind::RankFeatures { .. } => unreachable!("rank_features values are parsed by parse_rank_features"),
        LeafKind::Join(_) => unreachable!("join values are parsed by parse_join"),
        LeafKind::Percolator(_) => unreachable!("percolator values are parsed by parse_percolator"),
        // ParentIdFieldMapper: no value of its own (the join field indexes
        // into it)
        LeafKind::ParentId { .. } => {
            return Err(DocError::new("feature_not_supported", format!("indexing a value into the parent id field [{name}] is not supported yet")))
        }
        // RankFeatureFieldMapper.parseCreateField: the float (the null
        // value for a null, else nothing), one per document, inverted
        // without a positive impact, as a feature of _feature named after
        // the field
        LeafKind::RankFeature(rf) => {
            let value = match &node.val {
                JVal::Null => match rf.null_value {
                    Some(v) => v,
                    None => return Ok(()),
                },
                JVal::Num { raw, .. } => java_parse_float(raw)?,
                JVal::Str(text) => java_parse_float(text)?,
                other => {
                    let token = match other {
                        JVal::Bool(true) => "VALUE_TRUE",
                        JVal::Bool(false) => "VALUE_FALSE",
                        v => v.token_name(),
                    };
                    return Err(DocError::new(
                        "x_content_parse_exception",
                        format!("[{}] Current token ({token}) not numeric, can not use numeric value accessors", node.location()),
                    ));
                }
            };
            let feature_field = crate::mapping::rank_feature::FEATURE_FIELD;
            let seen = ctx.fields.iter().any(|d| {
                d.name == feature_field
                    && matches!(&d.invert, Some((_, _, InvertValue::Feature { term, .. })) if term == name.as_bytes())
            });
            if seen {
                return Err(DocError::iae(format!(
                    "[rank_feature] fields do not support indexing multiple values for the same field [{name}] in the same document"
                )));
            }
            let value = if rf.positive_score_impact { value } else { 1.0 / value };
            let freq = feature_freq(feature_field, name, value)?;
            let mut field = DocField::new(feature_field);
            field.invert = Some((IndexOptions::DocsAndFreqs, true, InvertValue::Feature { term: name.as_bytes().to_vec(), freq }));
            ctx.fields.push(field);
        }
        LeafKind::Keyword { ignore_above, null_value, norms, index_options, normalizer, .. } => {
            let value = match &node.val {
                JVal::Null => null_value.clone(),
                _ => Some(text_of(node)?),
            };
            // KeywordFieldType.diskFormat: BINARY_COLUMNAR_SINGLE_VALUE
            // (Some(true)) or BINARY_COLUMNAR_PAYLOAD (Some(false))
            let columnar = f.columnar_string();
            let Some(value) = value else {
                match columnar {
                    // storesArrayOrderInline: a payload under synthetic
                    // source keeps a null's slot where the immediate parent
                    // is an array (keepsNullSlot)
                    Some(false) if ctx.synthetic => {
                        if ctx.array_parent {
                            ctx.payload_of(f).slots.push(None);
                        }
                    }
                    Some(_) => {}
                    None => ctx.record_offset(f, None),
                }
                return Ok(());
            };
            if !f.index && !f.store && !f.doc_values {
                return Ok(());
            }
            // IgnoreAbove.isNoOp: a strictly columnar index drops no value
            if let Some(limit) = ignore_above.filter(|_| ctx.mapping.mode.columnar.is_none()) {
                if value.encode_utf16().count() > limit {
                    ctx.add_ignored(name);
                    // a value over ignore_above takes no slot; it is kept
                    // for the _ignored_source fallback of oversized offsets
                    if let Some(offsets) = ctx.offsets_target(f) {
                        ctx.offsets_of(offsets, &f.kind).record_ignored(xcontent_data::encode_string(value.as_bytes()));
                    }
                    // storeIgnoredValuesForSyntheticSource: a copy, in
                    // SeparateCount binary doc values (sorted, duplicates
                    // kept: keepDuplicatesInBinaryDocValues) under the time
                    // series doc values format, else in a stored field
                    if ctx.synthetic && !ctx.in_multi_field {
                        let copy_name = format!("{name}{}", crate::synthetic::FALLBACK_SUFFIX);
                        if f.echo.ignored_binary {
                            ctx.add_separate_count_value_ordered(&copy_name, value.into_bytes(), ValueOrdering::Sorted);
                        } else {
                            let mut copy = DocField::new(copy_name);
                            copy.stored = Some(StoredW::Bin(value.into_bytes()));
                            ctx.fields.push(copy);
                        }
                    }
                    return Ok(());
                }
            }
            // indexValue: the value the normalizer makes of it is what the
            // field indexes, keeps in doc values and stores; the array
            // offsets record the value as sent (parseCreateField)
            let (bytes, original) = match ctx.mapping.analysis.keyword_normalizer(normalizer.as_deref()) {
                Some(n) => (normalize_keyword(&n, &value)?.into_bytes(), Some(value.into_bytes())),
                None => (value.into_bytes(), None),
            };
            if let Some(dims) = ctx.dimension_values(f) {
                dims.add_string(name, &bytes).map_err(|e| DocError::new("feature_not_supported", e))?;
            }
            // IndexSettings.maxValueLength: a value without terms in a
            // strictly columnar index is held to the non-indexed limit
            let max_length = match ctx.mapping.mode.columnar {
                Some(c) if columnar.is_some() && !f.index => c.non_indexed_max_value_length as usize,
                _ => MAX_TERM_LENGTH,
            };
            if bytes.len() > max_length {
                let prefix: Vec<String> = bytes.iter().take(30).map(|b| (*b as i8).to_string()).collect();
                return Err(DocError::iae(format!(
                    "Document contains at least one immense term in field=\"{name}\" (whose UTF8 encoding is longer than the max length {max_length}), all of which were skipped. Please correct the analyzer to not produce such terms. The prefix of the first immense term is: '[{}]...'",
                    prefix.join(", ")
                )));
            }
            match columnar {
                // a BinaryDocValuesField of the raw bytes
                Some(true) => {
                    let mut dv = DocField::new(name);
                    dv.doc_value = Some(DocValue::Binary(bytes.clone()));
                    ctx.fields.push(dv);
                }
                // the slots in arrival order
                Some(false) => ctx.payload_of(f).slots.push(Some(bytes.clone())),
                None => {}
            }
            let mut field = DocField::new(name);
            if f.index {
                let opts = match index_options {
                    IndexOptionsParam::Freqs => IndexOptions::DocsAndFreqs,
                    _ => IndexOptions::Docs,
                };
                field.invert = Some((opts, !norms, InvertValue::Term(bytes.clone())));
            }
            if f.doc_values && columnar.is_none() {
                field.doc_value = Some(DocValue::SortedSet(bytes.clone()));
                field.dv_skip_index = ctx.skip_index(f);
            }
            let key = OffsetKey::Bytes(original.unwrap_or_else(|| bytes.clone()));
            if f.store {
                field.stored = Some(StoredW::Bin(bytes));
            }
            // the KeywordField: binary doc values live on their own field
            if field.invert.is_some() || field.doc_value.is_some() || field.stored.is_some() {
                ctx.fields.push(field);
            }
            if !f.doc_values && !norms {
                ctx.add_to_field_names(name);
            }
            ctx.record_offset(f, Some(key));
        }
        LeafKind::Text { position_increment_gap, norms, index_options, term_vector, annotated } => {
            let value = match &node.val {
                // keepsNullSlot: a payload under synthetic source keeps a
                // null's slot where the immediate parent is an array
                JVal::Null => {
                    if f.columnar_text() && ctx.synthetic && ctx.array_parent {
                        ctx.payload_of(f).slots.push(None);
                    }
                    return Ok(());
                }
                _ => text_of(node)?,
            };
            // parseCreateField's doc values: the payload's slots in arrival
            // order (ColumnarBinaryDocValuesField, UNSORTED) in a strictly
            // columnar index, else SeparateCount with SORTED_UNIQUE
            if f.doc_values {
                match f.columnar_text() {
                    true => ctx.payload_of(f).slots.push(Some(value.clone().into_bytes())),
                    false => ctx.add_separate_count_value_ordered(name, value.clone().into_bytes(), ValueOrdering::SortedUnique),
                }
            }
            if f.index || f.store {
                let mut field = DocField::new(name);
                // the index_prefixes and index_phrases sub-fields, added
                // after the field
                let mut sub_fields = Vec::new();
                let mut sub_fields_out = Vec::new();
                if f.index {
                    let analyzer = f.index_analyzer(&ctx.mapping.analysis);
                    // an annotated_text value whose markup fails to parse:
                    // its analysis throws in Lucene's inversion, once the
                    // document is parsed (an analysis failure the engine
                    // reports)
                    if *annotated {
                        if let Err(e) = crate::mapping::annotated_text::parse(&analyzer.analyzer.filter_chars(&value).text) {
                            crate::analysis_filters::record_failure(e.into_analysis_error());
                        }
                    }
                    let analyzed = analyzer.analyze(&value);
                    let sub_analyzed = (f.echo.index_prefixes.is_some() || f.echo.index_phrases).then(|| analyzed.clone());
                    let tokens: Vec<InvertToken> = analyzed
                        .tokens
                        .into_iter()
                        .map(|t| InvertToken {
                            term: t.term.into_bytes(),
                            position_increment: t.position_increment,
                            start_offset: t.start_offset,
                            end_offset: t.end_offset,
                            payload: t.payload,
                        })
                        .collect();
                    let opts = match index_options {
                        IndexOptionsParam::Docs => IndexOptions::Docs,
                        IndexOptionsParam::Freqs => IndexOptions::DocsAndFreqs,
                        IndexOptionsParam::Positions => IndexOptions::DocsAndFreqsAndPositions,
                        IndexOptionsParam::Offsets => IndexOptions::DocsAndFreqsAndPositionsAndOffsets,
                    };
                    field.invert = Some((
                        opts,
                        !norms,
                        InvertValue::Tokens {
                            tokens,
                            final_offset: analyzed.final_offset,
                            final_position_increment: analyzed.final_position_increment,
                            position_increment_gap: *position_increment_gap,
                            offset_gap: analyzer.offset_gap.max(0) as u32,
                        },
                    ));
                    field.text = Some(value.clone());
                    if let Some(analyzed) = sub_analyzed {
                        if let Some((min, max)) = f.echo.index_prefixes {
                            let prefix_opts = if opts == IndexOptions::DocsAndFreqs { IndexOptions::Docs } else { opts };
                            let prefixes =
                                core_analysis_lucene::ngram::edge_ngram_filter(analyzed.clone(), min as usize, max as usize, false);
                            sub_fields.push(((format!("{name}{}", crate::mapping::FAST_PREFIX_SUFFIX), prefix_opts, true), prefixes));
                        }
                        if f.echo.index_phrases {
                            let shingles = core_analysis_lucene::fixed_shingle::fixed_shingle_filter(&analyzed, 2, " ", "_");
                            sub_fields.push(((format!("{name}{}", crate::mapping::FAST_PHRASE_SUFFIX), opts, !norms), shingles));
                        }
                    }
                }
                // TextParams.buildFieldType: the term vector options go on
                // the field type indexed or not (the index writer refuses
                // them on a field it does not index)
                let (store, positions, offsets, payloads) = crate::mapping::term_vector_flags(term_vector);
                field.term_vectors = TermVectorOptions { store, positions, offsets, payloads };
                if f.store {
                    field.stored = Some(StoredW::Str(value.clone()));
                }
                // TextFieldMapper.buildPrefixInfo / buildPhraseInfo: copies
                // of the field's type (stored and with term vectors as it
                // is), the prefix field without norms and, where the field
                // indexes frequencies but not positions, docs only; the
                // index analyzer through EdgeNGramTokenFilter(min_chars,
                // max_chars) (PrefixWrappedAnalyzer), or through
                // FixedShingleFilter(2) (PhraseWrappedAnalyzer), each with
                // the field's position_increment_gap
                for (sub, analyzed) in sub_fields.drain(..) {
                    let (sub_name, sub_opts, omit_norms): (String, IndexOptions, bool) = sub;
                    let analyzed: core_analysis_lucene::Analyzed = analyzed;
                    let analyzer = f.index_analyzer(&ctx.mapping.analysis);
                    let mut s = DocField::new(sub_name);
                    let tokens = analyzed
                        .tokens
                        .into_iter()
                        .map(|t| InvertToken {
                            term: t.term.into_bytes(),
                            position_increment: t.position_increment,
                            start_offset: t.start_offset,
                            end_offset: t.end_offset,
                            payload: t.payload,
                        })
                        .collect();
                    s.invert = Some((
                        sub_opts,
                        omit_norms,
                        InvertValue::Tokens {
                            tokens,
                            final_offset: analyzed.final_offset,
                            final_position_increment: analyzed.final_position_increment,
                            position_increment_gap: *position_increment_gap,
                            offset_gap: analyzer.offset_gap.max(0) as u32,
                        },
                    ));
                    s.text = Some(value.clone());
                    s.term_vectors = field.term_vectors;
                    if f.store {
                        s.stored = Some(StoredW::Str(value.clone()));
                    }
                    sub_fields_out.push(s);
                }
                ctx.fields.push(field);
                // omitNorms without doc values of its own
                if !norms && !f.doc_values {
                    ctx.add_to_field_names(name);
                }
                ctx.fields.append(&mut sub_fields_out);
            }
            // needsFallbackStorageForSyntheticSource: an unstored text field
            // outside a multi-field rebuilds from its keyword delegate when
            // that keeps the value, else from a copy: in SeparateCount
            // binary doc values (SORTED) under the time series doc values
            // format, else a stored string
            if ctx.synthetic && !f.store && !f.doc_values && !ctx.in_multi_field && !delegate_keeps(f, &value, ctx.mapping.mode.columnar.is_some()) {
                let copy_name = format!("{name}{}", crate::synthetic::FALLBACK_SUFFIX);
                if f.echo.ignored_binary {
                    ctx.add_separate_count_value_ordered(&copy_name, value.into_bytes(), ValueOrdering::Sorted);
                } else {
                    let mut copy = DocField::new(copy_name);
                    copy.stored = Some(StoredW::Str(value));
                    ctx.fields.push(copy);
                }
            }
        }
        // SearchAsYouTypeFieldMapper.parseCreateField: the value as the
        // root field (stored when asked), and, indexed, as each shingle
        // sub-field (the index analyzer's stream through
        // FixedShingleFilter(n, " ", "")) and the prefix sub-field (through
        // TrailingShingleTokenFilter's extra positions, the largest
        // shingles and EdgeNGramTokenFilter(1, 20, preserveOriginal)); a
        // root without norms puts its name in _field_names
        LeafKind::SearchAsYouType { max_shingle_size, norms, index_options, term_vector } => {
            let value = match &node.val {
                JVal::Null => return Ok(()),
                _ => text_of(node)?,
            };
            if !f.index && !f.store {
                return Ok(());
            }
            let opts = match index_options {
                IndexOptionsParam::Docs => IndexOptions::Docs,
                IndexOptionsParam::Freqs => IndexOptions::DocsAndFreqs,
                IndexOptionsParam::Positions => IndexOptions::DocsAndFreqsAndPositions,
                IndexOptionsParam::Offsets => IndexOptions::DocsAndFreqsAndPositionsAndOffsets,
            };
            let analyzer = f.index_analyzer(&ctx.mapping.analysis);
            let analyzed = analyzer.analyze(&value);
            let invert = |field_name: String, analyzed: core_analysis_lucene::Analyzed, omit_norms: bool, term_vectors: TermVectorOptions| {
                let mut field = DocField::new(field_name);
                let tokens = analyzed
                    .tokens
                    .into_iter()
                    .map(|t| InvertToken {
                        term: t.term.into_bytes(),
                        position_increment: t.position_increment,
                        start_offset: t.start_offset,
                        end_offset: t.end_offset,
                        payload: t.payload,
                    })
                    .collect();
                field.invert = Some((
                    opts,
                    omit_norms,
                    InvertValue::Tokens {
                        tokens,
                        final_offset: analyzed.final_offset,
                        final_position_increment: analyzed.final_position_increment,
                        position_increment_gap: analyzer.position_increment_gap.max(0) as u32,
                        offset_gap: analyzer.offset_gap.max(0) as u32,
                    },
                ));
                field.term_vectors = term_vectors;
                field.text = Some(value.clone());
                field
            };
            let (tv_store, tv_positions, tv_offsets, tv_payloads) = crate::mapping::term_vector_flags(term_vector);
            let term_vectors = TermVectorOptions { store: tv_store, positions: tv_positions, offsets: tv_offsets, payloads: tv_payloads };
            let mut root = if f.index {
                invert(name.to_string(), analyzed.clone(), !norms, term_vectors)
            } else {
                // a stored-only root: its term vector options stay on the
                // field type, which the index writer refuses unindexed
                let mut field = DocField::new(name);
                field.term_vectors = term_vectors;
                field
            };
            if f.store {
                root.stored = Some(StoredW::Str(value.clone()));
            }
            ctx.fields.push(root);
            if f.index {
                // the shingle fields: the root's field type, not stored
                for size in 2..=*max_shingle_size as usize {
                    let shingles = core_analysis_lucene::fixed_shingle::fixed_shingle_filter(&analyzed, size, " ", "");
                    ctx.fields.push(invert(crate::mapping::shingle_field_name(name, size), shingles, !norms, term_vectors));
                }
                // the prefix field: the root's index options, no norms, no
                // term vectors
                let max = *max_shingle_size as usize;
                let mut trailing = analyzed.clone();
                trailing.final_position_increment = (max - 1) as u32;
                let shingles = core_analysis_lucene::fixed_shingle::fixed_shingle_filter(&trailing, max, " ", "");
                let prefixes = core_analysis_lucene::ngram::edge_ngram_filter(
                    shingles,
                    crate::mapping::SAYT_MIN_GRAM,
                    crate::mapping::SAYT_MAX_GRAM,
                    true,
                );
                ctx.fields.push(invert(crate::mapping::prefix_field_name(name), prefixes, true, TermVectorOptions::default()));
            }
            if !norms {
                ctx.add_to_field_names(name);
            }
        }
        // MatchOnlyTextFieldMapper.parseCreateField: the value analyzed into
        // a docs-only, norms-free field, then its doc values (a payload's
        // slots in arrival order in a strictly columnar index, else
        // SeparateCount with SORTED_UNIQUE); without doc values the field's
        // name goes to _field_names
        LeafKind::MatchOnlyText => {
            let value = match &node.val {
                // keepsNullSlot: a payload under synthetic source keeps a
                // null's slot where the immediate parent is an array
                JVal::Null => {
                    if f.columnar_text() && ctx.synthetic && ctx.array_parent {
                        ctx.payload_of(f).slots.push(None);
                    }
                    return Ok(());
                }
                _ => text_of(node)?,
            };
            if f.index {
                let mut field = DocField::new(name);
                let analyzer = f.index_analyzer(&ctx.mapping.analysis);
                let analyzed = analyzer.analyze(&value);
                let tokens = analyzed
                    .tokens
                    .into_iter()
                    .map(|t| InvertToken {
                        term: t.term.into_bytes(),
                        position_increment: t.position_increment,
                        start_offset: t.start_offset,
                        end_offset: t.end_offset,
                        payload: t.payload,
                    })
                    .collect();
                field.invert = Some((
                    IndexOptions::Docs,
                    true,
                    InvertValue::Tokens {
                        tokens,
                        final_offset: analyzed.final_offset,
                        final_position_increment: analyzed.final_position_increment,
                        position_increment_gap: analyzer.position_increment_gap.max(0) as u32,
                        offset_gap: analyzer.offset_gap.max(0) as u32,
                    },
                ));
                field.text = Some(value.clone());
                ctx.fields.push(field);
            }
            match (f.doc_values, f.columnar_text()) {
                (true, true) => ctx.payload_of(f).slots.push(Some(value.into_bytes())),
                (true, false) => ctx.add_separate_count_value_ordered(name, value.into_bytes(), ValueOrdering::SortedUnique),
                (false, _) => {
                    ctx.add_to_field_names(name);
                    // needsFallbackStorageForSyntheticSource, as text's: the
                    // delegate's value, else a copy (binary SeparateCount
                    // doc values, SORTED, under the time series doc values
                    // format; else a stored field of the UTF-8 bytes:
                    // storedFieldInBinaryFormat)
                    if ctx.synthetic && !ctx.in_multi_field && !delegate_keeps(f, &value, ctx.mapping.mode.columnar.is_some()) {
                        let copy_name = format!("{name}{}", crate::synthetic::FALLBACK_SUFFIX);
                        if f.echo.ignored_binary {
                            ctx.add_separate_count_value_ordered(&copy_name, value.into_bytes(), ValueOrdering::Sorted);
                        } else {
                            let mut copy = DocField::new(copy_name);
                            copy.stored = Some(StoredW::Bin(value.into_bytes()));
                            ctx.fields.push(copy);
                        }
                    }
                }
            }
        }
        LeafKind::Number { ty, coerce, ignore_malformed, null_value, index_terms } => {
            let parsed: Result<Option<i64>, DocError> = match &node.val {
                JVal::Null => Ok(*null_value),
                JVal::Str(s) if *coerce && s.is_empty() => Ok(*null_value),
                JVal::Obj(_) => Err(DocError::iae("Cannot parse object as number")),
                JVal::Str(s) => integer_from_string(s, *coerce, *ty).map(Some),
                JVal::Num { raw, is_int } => integer_from_number(raw, *is_int, *coerce, *ty, &node.location()).map(Some),
                JVal::Bool(b) => Err(DocError::new(
                    "x_content_parse_exception",
                    format!(
                        "[{}] Current token ({}) not numeric, can not use numeric value accessors",
                        node.location(),
                        if *b { "VALUE_TRUE" } else { "VALUE_FALSE" }
                    ),
                )),
                JVal::Arr(_) => unreachable!("arrays are flattened"),
            };
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    let is_value = !matches!(node.val, JVal::Obj(_) | JVal::Arr(_));
                    if *ignore_malformed && is_value && e.error_type != "feature_not_supported" {
                        ctx.add_malformed(f, node);
                        return Ok(());
                    }
                    return Err(e);
                }
            };
            let Some(v) = value else {
                ctx.record_offset(f, None);
                return Ok(());
            };
            if let Some(dims) = ctx.dimension_values(f) {
                dims.add_long(name, v).map_err(|e| DocError::new("feature_not_supported", e))?;
            }
            let mut field = DocField::new(name);
            // NumericUtils.intToSortableBytes / longToSortableBytes: the
            // point, or the term of an index_terms field (encodeIntIndexTerm,
            // encodeLongIndexTerm) whose unsigned byte order is the numbers'
            let sortable = match ty {
                NumberType::Long => long_to_sortable_bytes(v),
                _ => ((v as i32 as u32) ^ 0x8000_0000).to_be_bytes().to_vec(),
            };
            if *index_terms {
                // INDEX_TERMS_FIELD_TYPE(_INDEX_ONLY): docs only, no norms,
                // untokenized (index_terms requires index: true)
                field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(sortable)));
            } else if f.index {
                field.point = Some(sortable);
            }
            if f.doc_values {
                field.doc_value = Some(DocValue::SortedNumeric(v));
                // IndexType.terms: no doc values skipper
                field.dv_skip_index = !*index_terms && ctx.skip_index(f);
            }
            if field.invert.is_some() || field.point.is_some() || field.doc_value.is_some() {
                ctx.fields.push(field);
            }
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(match ty {
                    NumberType::Long => StoredW::Long(v),
                    _ => StoredW::Int(v as i32),
                });
                ctx.fields.push(stored);
            }
            if !f.doc_values && (f.store || f.index) {
                ctx.add_to_field_names(name);
            }
            // NumberType.toSortableLong
            ctx.record_offset(f, Some(OffsetKey::Long(v)));
        }
        // TokenCountFieldMapper.parseCreateField: textOrNull, a null the
        // null_value (none: nothing indexed), else the positions the
        // field's analyzer gives the text; NumberType.INTEGER.addFields
        // with IndexType.points (no skipper)
        LeafKind::TokenCount(tc) => {
            let count = match &node.val {
                JVal::Null => match tc.null_value {
                    Some(n) => n,
                    None => return Ok(()),
                },
                _ => {
                    let value = text_of(node)?;
                    let analyzer = f.index_analyzer(&ctx.mapping.analysis);
                    crate::mapping::token_count::count_positions(&analyzer.analyze(&value), tc.enable_position_increments)
                }
            };
            let mut field = DocField::new(name);
            if f.index {
                field.point = Some(((count as u32) ^ 0x8000_0000).to_be_bytes().to_vec());
            }
            if f.doc_values {
                field.doc_value = Some(DocValue::SortedNumeric(count as i64));
            }
            if field.point.is_some() || field.doc_value.is_some() {
                ctx.fields.push(field);
            }
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(StoredW::Int(count));
                ctx.fields.push(stored);
            }
            // NumberFieldMapper.indexValue's _field_names entry is not
            // reached: the mapper adds the fields itself
        }
        LeafKind::FloatingPoint { ty, coerce, ignore_malformed, null_value } => {
            // NumberFieldMapper.parseCreateField: a null, or an empty
            // string with coerce, takes the null_value
            let parsed: Result<Option<f64>, DocError> = match &node.val {
                JVal::Null => Ok(*null_value),
                JVal::Str(s) if *coerce && s.is_empty() => Ok(*null_value),
                JVal::Obj(_) => Err(DocError::iae("Cannot parse object as number")),
                JVal::Str(s) => floating_from_string(s, *coerce, *ty).map(Some),
                JVal::Num { raw, .. } => Ok(Some(floating_from_number(raw, *ty))),
                JVal::Bool(b) => Err(DocError::new(
                    "x_content_parse_exception",
                    format!(
                        "[{}] Current token ({}) not numeric, can not use numeric value accessors",
                        node.location(),
                        if *b { "VALUE_TRUE" } else { "VALUE_FALSE" }
                    ),
                )),
                JVal::Arr(_) => unreachable!("arrays are flattened"),
            }
            .and_then(|v| v.map(|v| validate_finite(v, *ty)).transpose());
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    let is_value = !matches!(node.val, JVal::Obj(_) | JVal::Arr(_));
                    if *ignore_malformed && is_value && e.error_type != "feature_not_supported" {
                        ctx.add_malformed(f, node);
                        return Ok(());
                    }
                    return Err(e);
                }
            };
            let Some(v) = value else {
                ctx.record_offset(f, None);
                return Ok(());
            };
            // FloatField / DoubleField: the sortable bits as point and doc value
            let (point, sortable) = match ty {
                // HalfFloatPoint and the sortable short as doc value
                FloatType::HalfFloat => {
                    let h = v as f32;
                    (
                        core_codec_lucene::half_float::encode_dimension(h).to_vec(),
                        i64::from(core_codec_lucene::half_float::half_float_to_sortable_short(h)),
                    )
                }
                FloatType::Float => {
                    let s = float_to_sortable_int(v as f32);
                    (int_to_sortable_bytes(s), i64::from(s))
                }
                FloatType::Double => {
                    let s = double_to_sortable_long(v);
                    (long_to_sortable_bytes(s), s)
                }
            };
            let mut field = DocField::new(name);
            if f.index {
                field.point = Some(point);
            }
            if f.doc_values {
                field.doc_value = Some(DocValue::SortedNumeric(sortable));
                field.dv_skip_index = ctx.skip_index(f);
            }
            if field.point.is_some() || field.doc_value.is_some() {
                ctx.fields.push(field);
            }
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(match ty {
                    FloatType::HalfFloat | FloatType::Float => StoredW::Float(v as f32),
                    FloatType::Double => StoredW::Double(v),
                });
                ctx.fields.push(stored);
            }
            if !f.doc_values && (f.store || f.index) {
                ctx.add_to_field_names(name);
            }
            // NumberType.toSortableLong: the doc value
            ctx.record_offset(f, Some(OffsetKey::Long(sortable)));
        }
        // ScaledFloatFieldMapper.parseCreateField
        LeafKind::ScaledFloat(sf) => {
            // parser.doubleValue(coerce): every failure an
            // IllegalArgumentException (XContentParseException is one),
            // which ignore_malformed ignores
            let parsed: Result<Option<f64>, DocError> = match &node.val {
                JVal::Null => Ok(None),
                JVal::Str(s) if sf.coerce && s.is_empty() => Ok(None),
                JVal::Str(s) => floating_from_string(s, sf.coerce, FloatType::Double).map(Some),
                JVal::Num { raw, .. } => Ok(Some(floating_from_number(raw, FloatType::Double))),
                JVal::Bool(b) => Err(DocError::new(
                    "x_content_parse_exception",
                    format!(
                        "[{}] Current token ({}) not numeric, can not use numeric value accessors",
                        node.location(),
                        if *b { "VALUE_TRUE" } else { "VALUE_FALSE" }
                    ),
                )),
                JVal::Obj(_) if sf.ignore_malformed => Err(DocError::new(
                    "feature_not_supported",
                    format!("an object value for the [scaled_float] field [{name}] with [ignore_malformed] is not supported yet"),
                )),
                JVal::Obj(_) => Err(DocError::new(
                    "x_content_parse_exception",
                    format!("[{}] Current token (START_OBJECT) not numeric, can not use numeric value accessors", node.location()),
                )),
                JVal::Arr(_) => unreachable!("arrays are flattened"),
            };
            let value = match parsed {
                Ok(v) => v,
                Err(e) if sf.ignore_malformed && e.error_type != "feature_not_supported" => {
                    ctx.add_malformed(f, node);
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            let Some(v) = value.or(sf.null_value) else {
                ctx.record_offset(f, None);
                return Ok(());
            };
            if !v.is_finite() {
                if sf.ignore_malformed {
                    ctx.add_malformed(f, node);
                    return Ok(());
                }
                // the value is encoded to a long, which holds no NaN or
                // infinity
                return Err(DocError::iae(format!(
                    "[scaled_float] only supports finite values, but got [{}]",
                    crate::java_fmt::java_double(v)
                )));
            }
            let scaled = crate::mapping::scaled_float::encode(v, sf.scaling_factor);
            // NumberType.LONG.addFields with IndexType.points(index,
            // doc_values): no skip index
            let mut field = DocField::new(name);
            if f.index {
                field.point = Some(long_to_sortable_bytes(scaled));
            }
            if f.doc_values {
                field.doc_value = Some(DocValue::SortedNumeric(scaled));
            }
            if field.point.is_some() || field.doc_value.is_some() {
                ctx.fields.push(field);
            }
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(StoredW::Long(scaled));
                ctx.fields.push(stored);
            }
            ctx.record_offset(f, Some(OffsetKey::Long(scaled)));
            if !f.doc_values && (f.index || f.store) {
                ctx.add_to_field_names(name);
            }
        }
        LeafKind::Date { resolution, ignore_malformed, null_value, formatter, .. } => {
            // isEpochMillis: an integer token Jackson types as LONG
            // (outside int range), for a field whose formatter equals
            // DEFAULT_DATE_TIME_FORMATTER, DEFAULT_DATE_TIME_NANOS_FORMATTER
            // or epoch_millis (the format and the locale)
            let epoch_formatter = formatter.locale() == crate::java_time::Locale::English
                && matches!(formatter.pattern(), crate::date::DEFAULT_FORMAT | crate::date::DEFAULT_NANOS_FORMAT | "epoch_millis");
            let parsed: Result<Option<i64>, DocError> = match &node.val {
                JVal::Null => Ok(*null_value),
                // Resolution.convert(long): milliseconds as they are, or
                // in nanoseconds (saturating)
                JVal::Num { raw, is_int: true }
                    if epoch_formatter && raw.parse::<i64>().is_ok_and(|v| v < i32::MIN as i64 || v > i32::MAX as i64) =>
                {
                    Ok(raw.parse::<i64>().ok().map(|v| resolution.of_epoch_millis(v)))
                }
                JVal::Obj(_) | JVal::Arr(_) => Err(DocError::iae("Cannot parse object or array as a date value")),
                _ => {
                    // DateFieldMapper.parseCreateField: the field's formatter,
                    // without date math, in the field's resolution
                    let text = text_of(node)?;
                    formatter.parse_field(&text, *resolution).map(Some).map_err(|e| date_error(&e))
                }
            };
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    if *ignore_malformed && e.error_type != "feature_not_supported" {
                        ctx.add_malformed(f, node);
                        return Ok(());
                    }
                    return Err(e);
                }
            };
            let Some(ts) = value else {
                ctx.record_offset(f, None);
                return Ok(());
            };
            index_date(ctx, f, ts)?;
            ctx.record_offset(f, Some(OffsetKey::Long(ts)));
        }
        LeafKind::Ip { ignore_malformed, null_value } => {
            // IpFieldMapper.parseCreateField: only the address itself may be
            // malformed (a token without text fails whatever ignore_malformed says)
            let address = match &node.val {
                JVal::Null => *null_value,
                _ => {
                    let text = text_of(node)?;
                    match crate::inet::encode_as_ipv6(&text) {
                        Ok(b) => Some(b),
                        Err(m) => {
                            if *ignore_malformed {
                                ctx.add_malformed(f, node);
                                return Ok(());
                            }
                            return Err(DocError::iae(m));
                        }
                    }
                }
            };
            // IpFieldMapper.usesBinaryDocValues (a strictly columnar index)
            let binary = f.binary_ip();
            let Some(b) = address else {
                match binary {
                    // usesArrayOrderBinaryDocValues: a null keeps its slot
                    // where the immediate parent is an array (keepsNullSlot)
                    Some(false) => {
                        if ctx.array_parent {
                            ctx.in_order_of(f).slots.push(None);
                        }
                    }
                    Some(true) => {}
                    None => ctx.record_offset(f, None),
                }
                return Ok(());
            };
            if let Some(dims) = ctx.dimension_values(f) {
                // addIp: NetworkAddress.format
                let text = crate::inet::to_addr_string(crate::inet::Addr::decode(&b));
                dims.add_string(name, text.as_bytes()).map_err(|e| DocError::new("feature_not_supported", e))?;
            }
            // indexValue: the point, the SortedSet doc value, the stored bytes
            let mut field = DocField::new(name);
            if f.index {
                field.point = Some(b.to_vec());
            }
            if f.doc_values && binary.is_none() {
                field.doc_value = Some(DocValue::SortedSet(b.to_vec()));
                field.dv_skip_index = ctx.skip_index(f);
            }
            if field.point.is_some() || field.doc_value.is_some() {
                ctx.fields.push(field);
            }
            match binary {
                // DocValuesFieldFactory.addBinaryField, single-valued: a
                // BinaryDocValuesField of the address bytes
                Some(true) => {
                    let mut dv = DocField::new(name);
                    dv.doc_value = Some(DocValue::Binary(b.to_vec()));
                    ctx.fields.push(dv);
                }
                // ArrayOrderInlineNull: the value in document order
                Some(false) => ctx.in_order_of(f).slots.push(Some(b.to_vec())),
                None => {}
            }
            if !f.doc_values && (f.store || f.index) {
                ctx.add_to_field_names(name);
            }
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(StoredW::Bin(b.to_vec()));
                ctx.fields.push(stored);
            }
            // the address's 16 bytes (ESInetAddressPoint.binaryValue);
            // binary doc values keep the order themselves
            if binary.is_none() {
                ctx.record_offset(f, Some(OffsetKey::Bytes(b.to_vec())));
            }
        }
        // parsed by parse_geo_point, never through parseCreateField
        LeafKind::GeoPoint { .. } => unreachable!("geo_point values go through parse_geo_point"),
        LeafKind::DenseVector(_) => unreachable!("dense_vector values are refused in parse_leaf"),
        LeafKind::Completion(_) => unreachable!("completion values are parsed by parse_completion"),
        LeafKind::Murmur3 => {
            // Murmur3FieldMapper.parseCreateField: textOrNull, hashed into
            // sorted numeric doc values and, with `store`, a stored long
            if matches!(node.val, JVal::Null) {
                return Ok(());
            }
            let hash = crate::mapping::murmur3::hash(&text_of(node)?);
            let mut dv = DocField::new(name);
            dv.doc_value = Some(DocValue::SortedNumeric(hash));
            ctx.fields.push(dv);
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(StoredW::Long(hash));
                ctx.fields.push(stored);
            }
        }
        LeafKind::Binary => {
            // BinaryFieldMapper.parseCreateField
            if !f.store && !f.doc_values {
                return Ok(());
            }
            let bytes = match &node.val {
                JVal::Null => return Ok(()),
                JVal::Str(s) => decode_base64_mime(s).map_err(|m| {
                    DocError::new("x_content_parse_exception", format!("[{}] {m}", node.location()))
                })?,
                other => {
                    return Err(DocError::new(
                        "x_content_parse_exception",
                        format!(
                            "[{}] Current token ({}) not VALUE_STRING or VALUE_EMBEDDED_OBJECT, can not access as binary",
                            node.location(),
                            match other {
                                JVal::Bool(true) => "VALUE_TRUE",
                                JVal::Bool(false) => "VALUE_FALSE",
                                JVal::Num { is_int: true, .. } => "VALUE_NUMBER_INT",
                                JVal::Num { .. } => "VALUE_NUMBER_FLOAT",
                                other => other.token_name(),
                            }
                        ),
                    ))
                }
            };
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(StoredW::Bin(bytes.clone()));
                ctx.fields.push(stored);
            }
            if let Some(single_valued) = f.columnar_binary() {
                // the ColumNAR layouts (BinaryFieldMapper.indexValue): a
                // BinaryDocValuesField of the bytes (PLAIN), else the slots
                // in arrival order (COLUMNAR_PAYLOAD, UNSORTED)
                match single_valued {
                    true => {
                        let mut dv = DocField::new(name);
                        dv.doc_value = Some(DocValue::Binary(bytes));
                        ctx.fields.push(dv);
                    }
                    false => ctx.payload_of(f).slots.push(Some(bytes)),
                }
            } else if f.doc_values {
                // CustomBinaryDocValuesField: one doc value per document
                // holding all of its values (sorted, unique)
                ctx.add_binary_doc_value(name, bytes);
            } else {
                ctx.add_to_field_names(name);
            }
        }
        LeafKind::Boolean { null_value, ignore_malformed } => {
            if !f.index && !f.store && !f.doc_values {
                return Ok(());
            }
            let value = match &node.val {
                JVal::Null => *null_value,
                JVal::Bool(b) => Some(*b),
                // Booleans.parseBoolean's IllegalArgumentException, which
                // ignore_malformed catches
                JVal::Str(s) => match parse_boolean_text(s) {
                    Ok(b) => Some(b),
                    Err(_) if *ignore_malformed => {
                        ctx.add_malformed(f, node);
                        return Ok(());
                    }
                    Err(e) => return Err(e),
                },
                // Jackson's getBooleanValue fails with an
                // XContentParseException, an IllegalArgumentException
                // ignore_malformed catches on a value token
                JVal::Num { .. } if *ignore_malformed => {
                    ctx.add_malformed(f, node);
                    return Ok(());
                }
                other => {
                    let (token, width) = match other {
                        JVal::Num { is_int: true, raw } => ("VALUE_NUMBER_INT", raw.chars().count()),
                        JVal::Num { raw, .. } => ("VALUE_NUMBER_FLOAT", raw.chars().count()),
                        JVal::Obj(_) => ("START_OBJECT", 1),
                        _ => ("START_ARRAY", 1),
                    };
                    // located where Jackson stands, after the token; the
                    // message leaves out Jackson's `at [Source: ...]`
                    // suffix (DIVERGENCES D-0001)
                    let message = format!("Current token ({token}) not of boolean type");
                    let mut e = DocError::new(
                        "x_content_parse_exception",
                        format!("[{}:{}] {message}", node.line, node.column + width),
                    );
                    e.caused_by = Some(Box::new(DocError::new("json_parse_exception", message)));
                    return Err(e);
                }
            };
            let Some(b) = value else {
                ctx.record_offset(f, None);
                return Ok(());
            };
            if let Some(dims) = ctx.dimension_values(f) {
                dims.add_boolean(name, b).map_err(|e| DocError::new("feature_not_supported", e))?;
            }
            if f.index {
                let mut field = DocField::new(name);
                field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(if b { b"T".to_vec() } else { b"F".to_vec() })));
                ctx.fields.push(field);
            }
            if f.store {
                let mut field = DocField::new(name);
                field.stored = Some(StoredW::Str(if b { "T" } else { "F" }.into()));
                ctx.fields.push(field);
            }
            if f.doc_values {
                let mut field = DocField::new(name);
                field.doc_value = Some(DocValue::SortedNumeric(i64::from(b)));
                field.dv_skip_index = ctx.skip_index(f);
                ctx.fields.push(field);
            } else {
                ctx.add_to_field_names(name);
            }
            ctx.record_offset(f, Some(OffsetKey::Bool(b)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mapping(v: serde_json::Value) -> Mapping {
        Mapping::parse(&v).unwrap()
    }

    const SEQ: SeqNos = SeqNos { version: 1, seq_no: 7, primary_term: 1 };

    fn names(fields: &[DocField]) -> Vec<String> {
        fields.iter().map(|f| f.name.clone()).collect()
    }

    /// The time_series index of tsprobe1 (routing_path [metricset,
    /// k8s.pod.u*], 2021-04-28 to 2021-04-29), as an Elasticsearch node
    /// created it.
    fn time_series_mapping(synthetic_id: bool, skippers: bool) -> Mapping {
        let mut m = mapping(json!({
            "_data_stream_timestamp": {"enabled": true},
            "properties": {
                "@timestamp": {"type": "date"},
                "metricset": {"type": "keyword", "time_series_dimension": true},
                "k8s": {"properties": {"pod": {"properties": {
                    "uid": {"type": "keyword", "time_series_dimension": true},
                    "name": {"type": "keyword"},
                    "n": {"type": "long", "time_series_dimension": true},
                    "v": {"type": "long", "time_series_metric": "gauge"}
                }}}}
            }
        }));
        m.time_series = Some(crate::mapping::TimeSeriesSettings {
            index: "zz-ts1".into(),
            start_ms: 1_619_568_000_000,
            end_ms: 1_619_654_400_000,
            synthetic_id,
            routing_paths: vec!["metricset".into(), "k8s.pod.uid".into(), "k8s.pod.n".into()],
            tsid_dimensions: None,
        });
        m.doc_values_skipper = skippers;
        m.apply_index_defaults();
        m
    }

    /// A strictly columnar index's mapping (synthetic source, its
    /// settings' defaults).
    fn columnar_mapping(v: serde_json::Value) -> Mapping {
        let defaults = crate::mapping::ColumnarDefaults {
            mode_name: "columnar",
            multi_value: true,
            nullability: true,
            on_failure: crate::mapping::OnFailure::Fail,
            index_disabled_by_default: true,
            columnar_id_by_default: true,
            non_indexed_max_value_length: 8,
            search_optimized: false,
        };
        let mut m = Mapping::parse_in(&v, &crate::analysis::IndexAnalyzers::none(), Some(defaults)).unwrap();
        m.mode.columnar = Some(defaults);
        m.source = crate::mapping::SourceConfig {
            mode: crate::mapping::SourceMode::Synthetic,
            keep: crate::mapping::SourceKeepMode::None,
            synthetic_recovery: true,
        };
        m.apply_index_defaults();
        m
    }

    #[test]
    fn columnar_on_failure_column() {
        let m = columnar_mapping(json!({"properties": {
            "kw": {"type": "keyword", "multi_value": false, "on_failure": "ignore"},
            "n": {"type": "long", "ignore_malformed": true},
        }}));
        let parsed = parse_document(&m, "1", br#"{"kw": ["c", "a", "c"], "n": [1, "x"]}"#, &SEQ).unwrap();
        let dv = |name: &str| parsed.fields.iter().find(|f| f.name == name).and_then(|f| f.doc_value.clone());
        // the first value is the field's, the others go to its failure
        // column in arrival order, duplicates kept (UNSORTED)
        assert!(matches!(dv("kw"), Some(DocValue::Binary(b)) if b == b"c"));
        let enc = |v: &str| crate::xcontent_data::encode_token(&crate::json::parse(v.as_bytes()).unwrap());
        let mut expected = Vec::new();
        for v in [enc(r#""a""#), enc(r#""c""#)] {
            expected.push(v.len() as u8);
            expected.extend(v);
        }
        assert!(matches!(dv("kw._on_failure"), Some(DocValue::Binary(b)) if b == expected));
        assert!(matches!(dv("kw._on_failure.counts"), Some(DocValue::Numeric(2))));
        // a malformed value goes there too, not to ._ignore_malformed
        assert!(matches!(dv("n._on_failure"), Some(DocValue::Binary(b)) if b == enc(r#""x""#)));
        assert!(dv("n._ignore_malformed").is_none());
    }

    #[test]
    fn columnar_binary() {
        let mut m = columnar_mapping(json!({"properties": {
            "b": {"type": "binary"},
            "s": {"type": "binary", "multi_value": false, "on_failure": "ignore"},
        }}));
        let parsed = parse_document(&m, "1", br#"{"b": ["AQI=", "AAA=", "AQI="], "s": ["AAE=", "AgM="]}"#, &SEQ).unwrap();
        let dv = |name: &str| parsed.fields.iter().find(|f| f.name == name && f.doc_value.is_some()).and_then(|f| f.doc_value.clone());
        // a payload of the slots in arrival order, duplicates kept
        let Some(DocValue::Binary(payload)) = dv("b") else { panic!("no payload") };
        let slots = es_codec::columnar_string::decode_payload(&payload).unwrap();
        assert_eq!(slots, vec![Some(vec![1, 2]), Some(vec![0, 0]), Some(vec![1, 2])]);
        // single-valued: the plain bytes, the extra value in the failure column
        assert!(matches!(dv("s"), Some(DocValue::Binary(b)) if b == [0, 1]));
        assert!(dv("s._on_failure").is_some());
        let loader = crate::synthetic::SyntheticSource::new(&m).unwrap();
        let source = loader.synthesize(&crate::synthetic::DocView::from_fields(&parsed.fields)).unwrap();
        assert_eq!(String::from_utf8(source).unwrap(), r#"{"b":["AQI=","AAA=","AQI="],"s":["AAE=","AgM="]}"#);
        // columnar_stored leaves the ColumNAR values out of the blob, to be
        // patched back; not the ones on_failure ignore sets aside
        m.source.mode = crate::mapping::SourceMode::ColumnarStored;
        assert_eq!(m.synthetic_vector_field_list(), vec!["b".to_string()]);
    }

    #[test]
    fn columnar_multi_fields() {
        let m = columnar_mapping(json!({"properties": {
            "k": {"type": "keyword", "fields": {"l": {"type": "long"}, "c": {"type": "completion"}}},
            "t": {"type": "text", "fields": {"tc": {"type": "token_count", "analyzer": "standard"}}},
        }}));
        let parsed = parse_document(&m, "1", br#"{"k": ["3", "1", "3"], "t": "a b c"}"#, &SEQ).unwrap();
        let has = |name: &str| parsed.fields.iter().any(|f| f.name == name);
        // a multi-valued multi-field records its own offsets (the columnar
        // arm of getOffsetsFieldName lets multi-fields through)
        assert!(has("k.l") && has("k.l.offsets") && has("k.c") && has("t.tc"));
        // _field_names: the completion field, not a text field with doc
        // values of its own
        let mut names: Vec<&[u8]> = parsed
            .fields
            .iter()
            .filter(|f| f.name == "_field_names")
            .filter_map(|f| match &f.invert {
                Some((_, _, InvertValue::Term(t))) => Some(t.as_slice()),
                _ => None,
            })
            .collect();
        // one term per value (a document's postings keep it once)
        names.dedup();
        assert_eq!(names, vec![b"k.c".as_slice()]);
    }

    #[test]
    fn columnar_malformed_geo_point() {
        let m = columnar_mapping(json!({"properties": {"g": {"type": "geo_point", "ignore_malformed": true}}}));
        let parsed = parse_document(&m, "1", br#"{"g": ["bad", [1, 2], 91.5]}"#, &SEQ).unwrap();
        let dv = |name: &str| parsed.fields.iter().find(|f| f.name == name).and_then(|f| f.doc_value.clone());
        // each malformed value as a JSON builder copied it, in arrival order
        let mut expected = Vec::new();
        for v in [r#""bad""#, "91.5"] {
            let e = crate::xcontent_data::encode_json(v);
            expected.push(e.len() as u8);
            expected.extend(e);
        }
        assert!(matches!(dv("g._on_failure"), Some(DocValue::Binary(b)) if b == expected));
        assert!(matches!(dv("g._on_failure.counts"), Some(DocValue::Numeric(2))));
        assert!(dv("g._ignore_malformed").is_none());
        // an object or an inner array: the whole structure, as
        // CopyingXContentParser copied it while its sub-parser read it out
        let parsed = parse_document(&m, "2", br#"{"g": [{"lat": {"a": [1]}, "lon": 1}, [1, "x"]]}"#, &SEQ).unwrap();
        let dv = |name: &str| parsed.fields.iter().find(|f| f.name == name).and_then(|f| f.doc_value.clone());
        let mut expected = Vec::new();
        for v in [r#"{"lat":{"a":[1]},"lon":1}"#, r#"[1,"x"]"#] {
            let e = crate::xcontent_data::encode_json(v);
            expected.push(e.len() as u8);
            expected.extend(e);
        }
        assert!(matches!(dv("g._on_failure"), Some(DocValue::Binary(b)) if b == expected));
        assert!(matches!(dv("g._on_failure.counts"), Some(DocValue::Numeric(2))));
    }

    #[test]
    fn geo_point_array_second_value_errors() {
        // PointParser.parse reads [x, y] itself: a y that is no number
        // fails the document, ignore_malformed or not
        let m = mapping(json!({"properties": {"g": {"type": "geo_point", "ignore_malformed": true}}}));
        let fails = |doc: &str| {
            let e = parse_document(&m, "1", doc.as_bytes(), &SEQ).unwrap_err();
            let cause = e.caused_by.expect("a cause");
            (e.error_type, e.reason, cause.error_type, cause.reason)
        };
        let jackson = |at: &str, token: &str| format!("[{at}] Current token ({token}) not numeric, can not use numeric value accessors");
        let cases = [
            (r#"{"g":[1,"a"]}"#, "1:9", "number_format_exception", "For input string: \"a\"".to_string()),
            (r#"{"g":[1,""]}"#, "1:9", "number_format_exception", "empty String".to_string()),
            (r#"{"g":[1,true]}"#, "1:9", "x_content_parse_exception", jackson("1:13", "VALUE_TRUE")),
            (r#"{"g":[1,false]}"#, "1:9", "x_content_parse_exception", jackson("1:14", "VALUE_FALSE")),
            (r#"{"g":[1,null]}"#, "1:9", "x_content_parse_exception", jackson("1:13", "VALUE_NULL")),
            (r#"{"g":[1]}"#, "1:8", "x_content_parse_exception", jackson("1:9", "END_ARRAY")),
            (r#"{"g":[1,{"a":1}]}"#, "1:9", "x_content_parse_exception", jackson("1:10", "START_OBJECT")),
        ];
        for (doc, at, cause_type, cause) in cases {
            let (t, reason, ct, cr) = fails(doc);
            assert_eq!(t, "document_parsing_exception", "{doc}");
            assert_eq!(reason, format!("[{at}] failed to parse: {cause}"), "{doc}");
            assert_eq!((ct.as_str(), cr), (cause_type, cause), "{doc}");
        }
        // a string y is coerced through Double.parseDouble
        assert!(parse_document(&m, "1", br#"{"g":[1," 2 "]}"#, &SEQ).is_ok());
    }

    #[test]
    fn ignored_source_doc_values() {
        let v = json!({"properties": {"k": {"type": "keyword"}, "off": {"type": "object", "enabled": false}}});
        let mut m = Mapping::parse_in(&v, &crate::analysis::IndexAnalyzers::none(), None).unwrap();
        m.source = crate::mapping::SourceConfig {
            mode: crate::mapping::SourceMode::Synthetic,
            keep: crate::mapping::SourceKeepMode::None,
            synthetic_recovery: true,
        };
        m.mode.ts_doc_values_format = true;
        m.apply_index_defaults();
        let parsed = parse_document(&m, "1", br#"{"off": {"b": [2, 1]}, "k": "v"}"#, &SEQ).unwrap();
        // the time-series doc values format keeps the entries in binary doc
        // values, each in the singular encoding, nothing stored
        assert!(parsed.fields.iter().all(|f| f.name != "_ignored_source" || f.stored.is_none()));
        let dv = |name: &str| parsed.fields.iter().find(|f| f.name == name).and_then(|f| f.doc_value.clone());
        let Some(DocValue::Binary(raw)) = dv("_ignored_source") else { panic!("no _ignored_source doc value") };
        let entry = ignored_source::decode_singular(&raw).unwrap();
        assert_eq!((entry.name.as_str(), entry.parent_offset), ("off", 0));
        assert!(matches!(dv("_ignored_source.counts"), Some(DocValue::Numeric(1))));
        let loader = crate::synthetic::SyntheticSource::new(&m).unwrap();
        let (numeric, _, binary) = loader.doc_values_fields();
        assert!(numeric.contains(&"_ignored_source.counts".to_string()) && binary.contains(&"_ignored_source".to_string()));
        let source = loader.synthesize(&crate::synthetic::DocView::from_fields(&parsed.fields)).unwrap();
        assert_eq!(String::from_utf8(source).unwrap(), r#"{"k":"v","off":{"b":[2,1]}}"#);
    }

    #[test]
    fn columnar_stored_source() {
        let mut m = columnar_mapping(json!({"properties": {
            "kw": {"type": "keyword", "multi_value": false, "on_failure": "ignore"},
            "n": {"type": "long", "ignore_malformed": true},
        }}));
        m.mode.ts_doc_values_format = true;
        let doc = br#"{"n": [1, "x"], "kw": ["c", "a"]}"#;
        let rebuilt = parse_document(&m, "1", doc, &SEQ).unwrap();
        let expected = crate::synthetic::SyntheticSource::new(&m)
            .unwrap()
            .synthesize(&crate::synthetic::DocView::from_fields(&rebuilt.fields))
            .unwrap();
        m.source.mode = crate::mapping::SourceMode::ColumnarStored;
        let parsed = parse_document(&m, "1", doc, &SEQ).unwrap();
        // the failure columns the whole source subsumes are gone
        assert!(parsed.fields.iter().all(|f| !f.name.contains("._on_failure")));
        assert!(parsed.fields.iter().any(|f| f.name == "kw"));
        // the one entry: `_source` of the root, the JSON builder's bytes
        let dv = |name: &str| parsed.fields.iter().find(|f| f.name == name).and_then(|f| f.doc_value.clone());
        let Some(DocValue::Binary(raw)) = dv("_ignored_source") else { panic!("no _ignored_source doc value") };
        let entry = ignored_source::decode_singular(&raw).unwrap();
        assert_eq!((entry.name.as_str(), entry.parent_offset), ("_source", 0));
        assert_eq!(entry.value, xcontent_data::encode_json(std::str::from_utf8(&expected).unwrap()));
        assert!(matches!(dv("_ignored_source.counts"), Some(DocValue::Numeric(1))));
        // read back whole, from those two columns only
        let loader = crate::synthetic::SyntheticSource::new(&m).unwrap();
        assert_eq!(
            loader.doc_values_fields(),
            (vec!["_ignored_source.counts".to_string()], Vec::new(), vec!["_ignored_source".to_string()])
        );
        let source = loader.synthesize(&crate::synthetic::DocView::from_fields(&parsed.fields)).unwrap();
        assert_eq!(source, expected);
        let text = String::from_utf8(source).unwrap();
        assert!(text.contains(r#""x""#) && text.contains(r#""a""#), "{text}");
    }

    #[test]
    fn match_only_text_doc_values() {
        let dv = |p: &ParsedDocument, name: &str| p.fields.iter().find(|f| f.name == name).and_then(|f| f.doc_value.clone());
        // outside the columnar modes: SeparateCount binary doc values,
        // SORTED_UNIQUE, and no _field_names entry
        let m = Mapping::parse(&json!({"properties": {"m": {"type": "match_only_text", "index": false, "doc_values": true}}})).unwrap();
        let parsed = parse_document(&m, "1", br#"{"m": ["b", "a", "b"]}"#, &SEQ).unwrap();
        assert!(matches!(dv(&parsed, "m"), Some(DocValue::Binary(b)) if b == b"\x01a\x01b"));
        assert!(matches!(dv(&parsed, "m.counts"), Some(DocValue::Numeric(2))));
        assert!(parsed.fields.iter().all(|f| f.name != "_field_names"));
        // a strictly columnar index: on by default, a payload of slots in
        // arrival order, read back by synthetic source
        let m = columnar_mapping(json!({"properties": {"m": {"type": "match_only_text", "index": false}}}));
        assert!(m.lookup("m").unwrap().columnar_text());
        let parsed = parse_document(&m, "1", br#"{"m": ["b x", "a", "b x"]}"#, &SEQ).unwrap();
        assert!(matches!(dv(&parsed, "m"), Some(DocValue::Binary(_))));
        let source = crate::synthetic::SyntheticSource::new(&m)
            .unwrap()
            .synthesize(&crate::synthetic::DocView::from_fields(&parsed.fields))
            .unwrap();
        assert_eq!(String::from_utf8(source).unwrap(), r#"{"m":["b x","a","b x"]}"#);
        // multi_value false holds for match_only_text, extra values going
        // to the failure column under on_failure ignore; a text field
        // drops the sub-parameters (its mapping source never shows them)
        let m = columnar_mapping(json!({"properties": {
            "t": {"type": "text", "multi_value": false},
            "m": {"type": "match_only_text", "multi_value": false, "on_failure": "ignore"},
        }}));
        assert!(parse_document(&m, "1", br#"{"t": ["a", "b"]}"#, &SEQ).is_ok());
        let e = parse_document(&m, "1", br#"{"m": ["a", "b"], "t": "x"}"#, &SEQ).map(|p| p.fields.iter().any(|f| f.name == "m._on_failure"));
        assert!(matches!(e, Ok(true)));
        let parsed = parse_document(&m, "1", br#"{"m": ["p", "q"]}"#, &SEQ).unwrap();
        assert!(dv(&parsed, "m._on_failure").is_some());
        let source = crate::synthetic::SyntheticSource::new(&m)
            .unwrap()
            .synthesize(&crate::synthetic::DocView::from_fields(&parsed.fields))
            .unwrap();
        assert_eq!(String::from_utf8(source).unwrap(), r#"{"m":["p","q"]}"#);
    }

    #[test]
    fn dynamic_fields_below_pass_through_dimensions() {
        let m = mapping(json!({"properties": {
            "attributes": {"type": "passthrough", "dynamic": true, "time_series_dimension": true, "priority": 0},
            "metrics": {"type": "passthrough", "priority": 1}
        }}));
        let doc = br#"{"attributes.s": "x", "attributes.n": 1, "attributes.b": true, "attributes.another.d": 1.5, "metrics.s": "y"}"#;
        let update = parse_document(&m, "1", doc, &SEQ).unwrap().dynamic_update.expect("a dynamic update");
        let found: Vec<(String, String, bool)> = update
            .mappers
            .iter()
            .map(|(n, mapper)| match mapper {
                Mapper::Leaf(f) => (n.clone(), f.kind.type_name().to_string(), f.time_series_dimension),
                _ => (n.clone(), "object".into(), false),
            })
            .collect();
        let expect = |n: &str, t: &str, d: bool| (n.to_string(), t.to_string(), d);
        // a string is a keyword below the dimensions, text elsewhere
        for e in [
            expect("attributes.s", "keyword", true),
            expect("attributes.n", "long", true),
            expect("attributes.b", "boolean", true),
            expect("attributes.another.d", "float", true),
            expect("metrics.s", "text", false),
        ] {
            assert!(found.contains(&e), "{e:?} in {found:?}");
        }
    }

    #[test]
    fn columnar_prefix_dynamic() {
        let m = columnar_mapping(json!({"dynamic": "false", "properties": {
            "attrs": {"dynamic": "true", "properties": {"host": {"type": "keyword"}}},
            "res": {"dynamic": "strict", "properties": {"svc": {"type": "keyword"}}},
            "off": {"enabled": false, "properties": {"k": {"type": "keyword"}}},
        }}));
        // a dynamic true prefix maps its new fields under a dynamic false
        // root, whose own new fields are dropped
        let parsed = parse_document(&m, "1", br#"{"attrs": {"host": "h", "zone": "z"}, "other": 1}"#, &SEQ).unwrap();
        let names: Vec<String> = parsed.dynamic_update.expect("a dynamic update").mappers.into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["attrs.zone"]);
        // a strict prefix refuses its new fields, objects included
        for doc in [&br#"{"res": {"svc": "s", "x": 1}}"#[..], br#"{"res": {"inner": {"x": 1}}}"#, br#"{"res.x": [1]}"#] {
            let e = parse_document(&m, "2", doc, &SEQ).unwrap_err();
            assert_eq!(e.error_type, "strict_dynamic_mapping_exception", "{}", e.reason);
        }
        // a disabled prefix drops every field below it, declared or not
        let parsed = parse_document(&m, "3", br#"{"off": {"k": "v", "q": {"r": 1}}}"#, &SEQ).unwrap();
        assert!(parsed.dynamic_update.is_none());
        assert!(parsed.fields.iter().all(|f| !f.name.starts_with("off.")));
    }

    #[test]
    fn columnar_documents() {
        let m = columnar_mapping(json!({"properties": {
            "kw": {"type": "keyword", "multi_value": false},
            "mv": {"type": "keyword"},
            "ix": {"type": "keyword", "index": true},
            "req": {"type": "long", "nullability": false},
        }}));
        let parsed = parse_document(&m, "1", br#"{"kw": "a", "mv": ["x", null, "y", "x"], "ix": [null], "req": 1}"#, &SEQ).unwrap();
        let binary = |f: &DocField| match &f.doc_value {
            Some(DocValue::Binary(b)) => Some(b.clone()),
            _ => None,
        };
        let field = |name: &str| parsed.fields.iter().filter(|f| f.name == name).collect::<Vec<_>>();
        // the columnar _id: terms and binary doc values, nothing stored
        let id = field("_id");
        assert_eq!(id.len(), 1);
        assert_eq!(binary(id[0]), Some(es_codec::uid::encode_id("1")));
        assert!(id[0].stored.is_none() && id[0].invert.is_some());
        // BINARY_COLUMNAR_SINGLE_VALUE: the raw bytes, no KeywordField
        let kw = field("kw");
        assert_eq!(kw.len(), 1);
        assert_eq!(binary(kw[0]), Some(b"a".to_vec()));
        assert!(kw[0].invert.is_none());
        // BINARY_COLUMNAR_PAYLOAD: the slots in order, nulls kept under
        // an array, and no offsets field
        let mv = field("mv");
        assert_eq!(mv.len(), 1);
        let slots = [Some(&b"x"[..]), None, Some(b"y"), Some(b"x")];
        assert_eq!(binary(mv[0]), Some(es_codec::columnar_string::encode_payload(&slots)));
        assert!(field("mv.offsets").is_empty());
        // an indexed field whose payload holds only nulls states its index
        // options, inverted into nothing
        let ix = field("ix");
        assert_eq!(ix.len(), 1);
        assert_eq!(binary(ix[0]), Some(es_codec::columnar_string::encode_payload(&[None])));
        assert!(matches!(&ix[0].invert, Some((IndexOptions::Docs, true, InvertValue::Tokens { tokens, .. })) if tokens.is_empty()));

        // multi_value=false takes one value a document
        let e = parse_document(&m, "2", br#"{"kw": ["a", "b"], "req": 1}"#, &SEQ).unwrap_err();
        assert_eq!(e.reason, "[1:14] failed to parse field [kw] of type [keyword] in document with id '2'. Preview of field's value: 'b'");
        assert_eq!(
            e.caused_by.unwrap().reason,
            "Field [kw] is configured with [multi_value=false] but encountered multiple values in the same document"
        );
        // nullability=false wants a non-null value
        let e = parse_document(&m, "3", br#"{"req": null}"#, &SEQ).unwrap_err();
        assert!(e.reason.ends_with("failed to parse: Field(s) [req] are configured with [nullability=false] but no value was provided"), "{}", e.reason);
        // ip fields: the address bytes alone (multi_value false), else
        // the slots in document order with their .counts
        let m2 = columnar_mapping(json!({"properties": {
            "ip": {"type": "ip"},
            "one": {"type": "ip", "multi_value": false},
        }}));
        let parsed = parse_document(&m2, "5", br#"{"ip": ["10.0.0.2", null], "one": "10.0.0.1"}"#, &SEQ).unwrap();
        let addr = |s: &str| crate::inet::encode_as_ipv6(s).unwrap().to_vec();
        let of = |name: &str| parsed.fields.iter().filter(|f| f.name == name).collect::<Vec<_>>();
        assert_eq!(binary(of("one")[0]), Some(addr("10.0.0.1")));
        let (a, ip, counts) = (addr("10.0.0.2"), of("ip"), of("ip.counts"));
        assert_eq!(binary(ip[0]), Some(crate::synthetic::encode_in_order(&[Some(&a), None])));
        assert!(matches!(counts[0].doc_value, Some(DocValue::Numeric(2))) && counts[0].dv_skip_index);
        // the .counts come first for an array, the blob first for a value
        let order: Vec<&str> = parsed.fields.iter().map(|f| f.name.as_str()).filter(|n| n.starts_with("ip") || *n == "one").collect();
        assert_eq!(order, ["ip.counts", "ip", "one"]);
        // every slot null: the .counts alone
        let parsed = parse_document(&m2, "6", br#"{"ip": [null, null]}"#, &SEQ).unwrap();
        assert!(parsed.fields.iter().all(|f| f.name != "ip"));
        assert!(parsed.fields.iter().any(|f| f.name == "ip.counts" && matches!(f.doc_value, Some(DocValue::Numeric(2)))));

        // a value longer than the non-indexed limit
        let e = parse_document(&m, "4", br#"{"kw": "123456789", "req": 1}"#, &SEQ).unwrap_err();
        assert!(e.caused_by.unwrap().reason.contains("longer than the max length 8"));
    }

    /// The document tsprobe1 indexes first, as json.dumps writes it.
    const TS_DOC: &[u8] = br#"{"@timestamp": "2021-04-28T18:50:04.467Z", "metricset": "pod", "k8s": {"pod": {"uid": "abc", "name": "cat", "n": 5, "v": 1}}}"#;
    /// The synthetic _id Elasticsearch derived for it.
    const TS_ID: &str = "LKPxkuOhN6mELzmiyu5FowVGZCAxfWgdYvvqqMgyplK-3kXQU2S6e4Yayb4Tf__-huYu5szhulkL";

    fn ts_routing() -> String {
        let hash = crate::time_series::synthetic_uid_routing_hash(&es_codec::uid::encode_id(TS_ID)).unwrap();
        crate::time_series::encode_routing_hash(hash)
    }

    #[test]
    fn documents_of_a_data_stream_backing_index_get_the_id_elasticsearch_derives() {
        // a 9.6.0 node's backing index of a time_series data stream: its
        // tsid built from index.dimensions while routing
        let mut m = mapping(json!({
            "_data_stream_timestamp": {"enabled": true},
            "properties": {
                "@timestamp": {"type": "date"},
                "host": {"type": "keyword", "time_series_dimension": true},
                "n": {"type": "long", "time_series_dimension": true},
                "b": {"type": "boolean", "time_series_dimension": true},
                "v": {"type": "double", "time_series_metric": "gauge"}
            }
        }));
        let dimensions: Vec<String> = ["attrs.*", "b", "n", "host"].iter().map(|s| s.to_string()).collect();
        m.time_series = Some(crate::mapping::TimeSeriesSettings {
            index: ".ds-zz-tsdb-a-2026.12.25-000001".into(),
            start_ms: 0,
            end_ms: i64::MAX,
            synthetic_id: true,
            routing_paths: Vec::new(),
            tsid_dimensions: Some((dimensions.clone(), 9_127_000)),
        });
        m.apply_index_defaults();
        // (the index's attrs pass-through object of dimensions is left out:
        // this document has none)
        let src = br#"{"@timestamp":"2026-12-25T15:44:06.000Z","host":"h2","labels.__name__":"zz"}"#;
        let root = crate::json::parse(src).unwrap();
        let tsid = crate::tsid::build_tsid(&root, &dimensions, 9_127_000).unwrap();
        let routing = crate::time_series::encode_routing_hash(crate::tsid::routing_hash(&tsid));
        let parsed = parse_routed_document(&m, None, Some(&routing), src, &SEQ).unwrap();
        assert_eq!(parsed.id, "rlXfHXStdZ-oTeulvYpv6n___l1SIFaPT9RVAQ");
    }

    #[test]
    fn time_series_documents_get_the_id_elasticsearch_derives() {
        let m = time_series_mapping(true, false);
        let routing = ts_routing();
        let parsed = parse_routed_document(&m, None, Some(&routing), TS_DOC, &SEQ).unwrap();
        assert_eq!(parsed.id, TS_ID);
        assert_eq!(
            parsed.description,
            format!("[{TS_ID}][LKPxkuOhN6mELzmiyu5FowVGZCAxfWgdYvvqqMgyplK-3kXQU2S6e4Yayb4T@2021-04-28T18:50:04.467Z]")
        );
        // no _id or _routing before the source; _ts_routing_hash, _tsid
        // and the synthetic _id after the fields, in metadata mapper order
        let n = names(&parsed.fields);
        assert_eq!(n[0], "_source");
        assert!(!n.iter().any(|f| f == "_routing"));
        let at = |name: &str| n.iter().position(|f| f == name).unwrap();
        assert!(at("_version") < at("_seq_no") && at("_seq_no") < at(TS_ROUTING_HASH_FIELD));
        assert_eq!(at(TS_ROUTING_HASH_FIELD) + 1, at(TSID_FIELD));
        assert_eq!(at(TSID_FIELD) + 1, at("_id"));
        let id = &parsed.fields[at("_id")];
        assert!(id.stored.is_none());
        assert!(matches!(&id.doc_value, Some(DocValue::Binary(v)) if *v == es_codec::uid::encode_id(TS_ID)));
        let Some(DocValue::Sorted(tsid)) = &parsed.fields[at(TSID_FIELD)].doc_value else { panic!("a sorted _tsid") };
        assert_eq!(crate::time_series::tsid_description(tsid), "LKPxkuOhN6mELzmiyu5FowVGZCAxfWgdYvvqqMgyplK-3kXQU2S6e4Yayb4T");
        // a replayed operation (by id, no routing) gives the same document
        let replayed = parse_routed_document(&m, Some(TS_ID), None, TS_DOC, &SEQ).unwrap();
        assert_eq!(names(&replayed.fields), n);
        assert_eq!(replayed.id, TS_ID);
    }

    #[test]
    fn time_series_documents_fail_as_elasticsearch_does() {
        let m = time_series_mapping(true, false);
        let routing = ts_routing();
        let parse = |id: Option<&str>, src: &[u8]| parse_routed_document(&m, id, Some(&routing), src, &SEQ).unwrap_err();
        let e = parse(Some("abc"), TS_DOC);
        assert_eq!(e.error_type, "document_parsing_exception");
        assert_eq!(
            e.reason,
            format!("[1:125] failed to parse: _id must be unset or set to [{TS_ID}] but was [abc] because [zz-ts1] is in time_series mode")
        );
        assert_eq!(e.caused_by.unwrap().error_type, "illegal_argument_exception");
        let e = parse(None, br#"{"metricset": "pod"}"#);
        assert_eq!(e.reason, "[1:20] failed to parse: data stream timestamp field [@timestamp] is missing");
        let e = parse(None, br#"{"@timestamp": "2021-04-27T18:50:04.467Z", "metricset": "pod"}"#);
        assert_eq!(
            e.reason,
            "[1:62] failed to parse: time series index @timestamp value [2021-04-27T18:50:04.467Z] must be larger than 2021-04-28T00:00:00Z"
        );
        let e = parse(None, br#"{"@timestamp": "2021-04-29T00:00:00Z", "metricset": "pod"}"#);
        assert!(e.reason.ends_with("value [2021-04-29T00:00:00Z] must be smaller than 2021-04-29T00:00:00Z"), "{}", e.reason);
        let e = parse(None, br#"{"@timestamp": ["2021-04-28T18:50:04.467Z", "2021-04-28T18:50:05Z"], "metricset": "pod"}"#);
        assert_eq!(
            e.reason,
            "[1:45] failed to parse field [@timestamp] of type [date] in a time series document at [2021-04-28T18:50:04.467Z]. \
             Preview of field's value: '2021-04-28T18:50:05Z'"
        );
        assert_eq!(e.caused_by.unwrap().reason, "data stream timestamp field [@timestamp] encountered multiple values");
        // a standard index wants its id from the coordinating node
        let e = parse_routed_document(&mapping(json!({})), None, None, br#"{"foo": "abcd"}"#, &SEQ).unwrap_err();
        assert_eq!(
            (e.error_type.as_str(), e.reason.as_str()),
            ("document_parsing_exception", "[1:2] failed to parse: _id should have been set on the coordinating node")
        );
        let cause = e.caused_by.unwrap();
        assert_eq!((cause.error_type.as_str(), cause.reason.as_str()), ("illegal_state_exception", "_id should have been set on the coordinating node"));
        let e = parse_routed_document(&mapping(json!({})), None, None, b"{ }", &SEQ).unwrap_err();
        assert_eq!(e.reason, "[1:3] failed to parse: _id should have been set on the coordinating node");
    }

    #[test]
    fn geo_point_multi_fields_parse_the_geohash() {
        let m = mapping(json!({"properties": {"g": {"type": "geo_point", "fields": {"k": {"type": "keyword"}}}}}));
        // the point read from any form, the multi-field takes its geohash
        // of 12 characters
        let parsed = parse_document(&m, "1", br#"{"g": [{"lat": 41.12, "lon": -71.34}, "hgjhrwysvqw7"]}"#, &SEQ).unwrap();
        let terms: Vec<Vec<u8>> = parsed
            .fields
            .iter()
            .filter(|f| f.name == "g.k")
            .filter_map(|f| match &f.doc_value {
                Some(DocValue::SortedSet(t)) => Some(t.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(terms, vec![b"drm3btev3e86".to_vec(), b"hgjhrwysvqw7".to_vec()]);
    }

    #[test]
    fn time_series_index_defaults_follow_the_mode() {
        let lookup = |m: &Mapping, path: &str| m.lookup(path).unwrap().clone();
        let m = time_series_mapping(true, false);
        // without skippers: gauges and counters are not indexed
        assert!(lookup(&m, "k8s.pod.n").index);
        assert!(!lookup(&m, "k8s.pod.v").index);
        let source = crate::mapping_source::mapping_source(&m);
        assert_eq!(
            source["_doc"]["properties"]["k8s"]["properties"]["pod"]["properties"]["v"],
            json!({"type": "long", "time_series_metric": "gauge"})
        );
        // with skippers: keyword, number, ip and boolean fields are not
        // indexed unless they say so, and @timestamp keeps no points
        let m = time_series_mapping(true, true);
        assert!(!lookup(&m, "metricset").index);
        assert!(!lookup(&m, "k8s.pod.n").index);
        assert!(lookup(&m, "@timestamp").index);
        assert!(m.doc_values_skip_index(&lookup(&m, "@timestamp")));
        let parsed = parse_routed_document(&m, None, Some(&ts_routing()), TS_DOC, &SEQ).unwrap();
        let ts = parsed.fields.iter().find(|f| f.name == TIMESTAMP_FIELD).unwrap();
        assert!(ts.point.is_none() && ts.dv_skip_index);
        // a dynamic string's keyword multi-field takes the mode's default too
        let src = br#"{"@timestamp": 1619635804467, "metricset": "pod", "x": "y"}"#;
        let parsed = parse_routed_document(&m, None, Some(&ts_routing()), src, &SEQ).unwrap();
        let update = parsed.dynamic_update.expect("a dynamic update");
        let Mapper::Leaf(x) = &update.mappers[0].1 else { panic!("a leaf") };
        assert!(x.index && !x.multi_fields[0].index);
        // given: kept, and serialized as given
        let mut v = crate::mapping_source::mapping_source(&m);
        v["_doc"]["properties"]["metricset"]["index"] = json!(true);
        let mut explicit = Mapping::parse(&v["_doc"]).unwrap();
        explicit.time_series = m.time_series.clone();
        explicit.doc_values_skipper = true;
        explicit.apply_index_defaults();
        assert!(lookup(&explicit, "metricset").index);
        assert_eq!(crate::mapping_source::mapping_source(&explicit)["_doc"]["properties"]["metricset"]["index"], json!(true));
        assert_eq!(crate::mapping_source::mapping_source(&m)["_doc"]["properties"]["metricset"].get("index"), None);
    }

    #[test]
    fn slice_enabled_documents_carry_the_compound_id_and_the_slice_key() {
        let mut m = Mapping::parse(&json!({"properties": {"v": {"type": "keyword"}, "n": {"type": "nested"}}})).unwrap();
        m.slice_enabled = true;
        let parsed = parse_routed_document(&m, Some("1"), Some("a"), br#"{"v":"x","n":[{"k":"y"}]}"#, &SEQ).unwrap();
        let root = names(&parsed.fields);
        assert_eq!(&root[..4], ["_id", "_id", "_id", "_routing"]);
        assert_eq!(root.last().map(String::as_str), Some(crate::slice::SLICE_KEY_FIELD_NAME));
        let term = |f: &DocField| match &f.invert {
            Some((_, _, InvertValue::Term(t))) => t.clone(),
            _ => panic!("a term"),
        };
        assert_eq!(term(&parsed.fields[0]), es_codec::uid::encode_id("1#"));
        assert_eq!(term(&parsed.fields[1]), es_codec::uid::encode_id("1#a"));
        assert!(matches!(&parsed.fields[2].stored, Some(StoredW::Bin(b)) if b == &es_codec::uid::encode_id("1#a")));
        // the nested document: the routing and the compound identity first,
        // the slice key after its _seq_no; no _routing copied to the root
        let nested = names(&parsed.nested[0]);
        assert_eq!(&nested[..3], ["_routing", "_id", NESTED_PATH]);
        assert_eq!(term(&parsed.nested[0][1]), es_codec::uid::encode_id("1#a"));
        assert_eq!(nested.iter().rev().take(3).collect::<Vec<_>>(), ["_version", crate::slice::SLICE_KEY_FIELD_NAME, "_seq_no"]);
        assert_eq!(root.iter().filter(|n| *n == "_routing").count(), 1);
        let Some(DocValue::Sorted(key)) = &parsed.fields.last().unwrap().doc_value else { panic!("a sorted slice key") };
        assert_eq!(key, &crate::slice::encode_slice_key("a"));
        // no slice: refused
        let e = parse_routed_document(&m, Some("1"), None, br#"{"v":"x"}"#, &SEQ).unwrap_err();
        assert_eq!(e.reason, "unable to create _id as slice is enabled but slice is null");
        // the tombstone of the uid key
        let tombstone = delete_tombstone_in(&m, "1#a", &SEQ).unwrap();
        assert_eq!(term(tombstone.last().unwrap()), es_codec::uid::encode_id("1#a"));
    }

    #[test]
    fn time_series_tombstones_carry_the_synthetic_id_doc_values() {
        let m = time_series_mapping(true, false);
        let fields = delete_tombstone_in(&m, TS_ID, &SEQ).unwrap();
        assert_eq!(
            names(&fields),
            ["_seq_no", "_primary_term", "_tombstone", "_version", "_id", TSID_FIELD, TIMESTAMP_FIELD, TS_ROUTING_HASH_FIELD]
        );
        let ts = &fields[6];
        assert!(matches!(ts.doc_value, Some(DocValue::SortedNumeric(1_619_635_804_467))));
        assert!(ts.point.is_some());
        let Some(DocValue::Sorted(hash)) = &fields[7].doc_value else { panic!("a sorted _ts_routing_hash") };
        assert_eq!(hash, &es_codec::uid::encode_id(&ts_routing()));
        assert!(delete_tombstone_in(&m, "abc", &SEQ).is_err());
        // without synthetic ids: the standard tombstone
        let m = time_series_mapping(false, false);
        assert_eq!(names(&delete_tombstone_in(&m, "abc", &SEQ).unwrap()), ["_seq_no", "_primary_term", "_tombstone", "_version", "_id"]);
        let seq_no = &delete_tombstone_in(&m, "abc", &SEQ).unwrap()[0];
        assert!(seq_no.point.is_some() && !seq_no.dv_skip_index);
        // DOC_VALUES_ONLY (a time_series index's default): doc values with a
        // skip index, no point, on documents and tombstones alike
        let mut m = time_series_mapping(true, false);
        m.seq_no_doc_values_only = true;
        let parsed = parse_routed_document(&m, None, Some(&ts_routing()), TS_DOC, &SEQ).unwrap();
        let tombstone = delete_tombstone_in(&m, TS_ID, &SEQ).unwrap();
        let noop = noop_tombstone(&m, "r", 3, 1);
        for seq_no in [parsed.fields.iter().find(|f| f.name == "_seq_no").unwrap(), &tombstone[0], &noop[0]] {
            assert!(seq_no.point.is_none() && seq_no.dv_skip_index);
            assert!(matches!(seq_no.doc_value, Some(DocValue::Numeric(_))));
        }
    }

    #[test]
    fn nested_objects_are_documents_of_their_own() {
        let m = mapping(json!({"properties": {
            "k": {"type": "keyword"},
            "n": {"type": "nested", "properties": {
                "k": {"type": "keyword"},
                "m": {"type": "nested", "include_in_parent": true, "properties": {"v": {"type": "long"}}}
            }},
            "p": {"type": "nested", "include_in_root": true, "properties": {"k": {"type": "keyword"}}}
        }}));
        let src = br#"{"k": "a", "n": [{"k": "x", "m": [{"v": 1}, {"v": 2}]}, {"k": "y"}], "p": {"k": "z"}, "n.k": "w"}"#;
        let parsed = parse_document(&m, "1", src, &SEQ).unwrap();
        assert!(parsed.dynamic_update.is_none());
        let terms = |doc: &[DocField], name: &str| -> Vec<String> {
            doc.iter()
                .filter(|f| f.name == name)
                .filter_map(|f| match &f.invert {
                    Some((_, _, InvertValue::Term(t))) => Some(String::from_utf8_lossy(t).into_owned()),
                    _ => None,
                })
                .collect()
        };
        // shard index order: each nested document before its parent, the
        // root last; the dotted key is a nested document of its own
        let paths: Vec<Vec<String>> = parsed.nested.iter().map(|d| terms(d, NESTED_PATH)).collect();
        assert_eq!(paths, [vec!["n.m"], vec!["n.m"], vec!["n"], vec!["n"], vec!["p"], vec!["n"]]);
        let first = &parsed.nested[0];
        assert_eq!(names(first), ["_id", NESTED_PATH, "n.m.v", "_seq_no", "_version"]);
        // the parent's _id, indexed but not stored
        assert!(first[0].stored.is_none());
        assert_eq!(terms(first, "_id"), terms(&parsed.fields, "_id"));
        // include_in_parent: the n.m values are copied into their n document
        let n0 = &parsed.nested[2];
        assert_eq!(names(n0), ["_id", NESTED_PATH, "n.k", "n.m.v", "n.m.v", "_seq_no", "_version"]);
        assert_eq!(terms(n0, "n.k"), ["x"]);
        // include_in_root: p's values are copied into the root, which has
        // no _nested_path
        assert_eq!(terms(&parsed.fields, "p.k"), ["z"]);
        assert_eq!(terms(&parsed.fields, "n.k"), Vec::<String>::new());
        assert_eq!(terms(&parsed.fields, NESTED_PATH), Vec::<String>::new());
        assert_eq!(
            names(&parsed.fields),
            ["_id", "_source", "_version", "k", "p.k", "_seq_no", "_primary_term"]
        );
        // the block: nested documents, then the root
        let block = parsed.into_block();
        assert_eq!(block.len(), 7);
        assert_eq!(block[6][0].name, "_id");
        assert!(block[6][0].stored.is_some());
    }

    #[test]
    fn copy_to_copies_each_value_into_the_targets_document() {
        let m = mapping(json!({"properties": {
            "k": {"type": "keyword", "copy_to": ["all", "made.up"]},
            "all": {"type": "keyword"},
            "n": {"type": "nested", "properties": {
                "a": {"type": "keyword", "copy_to": ["n.b", "top"]},
                "b": {"type": "keyword"}
            }},
            "top": {"type": "keyword"}
        }}));
        let src = br#"{"k": ["x", null, "y"], "n": [{"a": "p"}, {"a": "q"}]}"#;
        let parsed = parse_document(&m, "1", src, &SEQ).unwrap();
        let terms = |doc: &[DocField], name: &str| -> Vec<String> {
            doc.iter()
                .filter(|f| f.name == name)
                .filter_map(|f| match &f.invert {
                    Some((_, _, InvertValue::Term(t))) => Some(String::from_utf8_lossy(t).into_owned()),
                    _ => None,
                })
                .collect()
        };
        // each element is copied (a null too, which indexes nothing)
        assert_eq!(terms(&parsed.fields, "all"), ["x", "y"]);
        // a target nothing maps is mapped dynamically, from the root
        assert_eq!(terms(&parsed.fields, "made.up.keyword"), ["x", "y"]);
        assert!(parsed.dynamic_update.is_some());
        // a target inside the nested object goes to its document, one
        // outside it to the root
        assert_eq!(terms(&parsed.nested[0], "n.b"), ["p"]);
        assert_eq!(terms(&parsed.nested[1], "n.b"), ["q"]);
        assert_eq!(terms(&parsed.fields, "top"), ["p", "q"]);
    }

    #[test]
    fn copy_to_takes_single_values_only() {
        let m = mapping(json!({"properties": {
            "r": {"type": "long_range", "copy_to": "c"},
            "c": {"type": "keyword"}
        }}));
        let e = parse_document(&m, "1", br#"{"r": {"gte": 10}}"#, &SEQ).unwrap_err();
        assert_eq!(e.error_type, "document_parsing_exception");
        assert_eq!(e.reason, "[1:17] Cannot copy field [r] to fields [c]. Copy-to currently only works for value-type fields, not objects.");
    }

    #[test]
    fn nested_documents_have_a_limit() {
        let m = mapping(json!({"properties": {"n": {"type": "nested"}}}));
        let mut src = String::from(r#"{"n": ["#);
        for i in 0..=crate::mapping::NESTED_OBJECTS_LIMIT {
            if i > 0 {
                src.push(',');
            }
            src.push_str("{}");
        }
        src.push_str("]}");
        let e = parse_document(&m, "1", src.as_bytes(), &SEQ).unwrap_err();
        assert_eq!(e.error_type, "document_parsing_exception");
        assert_eq!(
            e.reason,
            format!("[1:{}] The number of nested documents has exceeded the allowed limit of [10000]. This limit can be set by changing the [index.mapping.nested_objects.limit] index level setting.", 8 + 3 * crate::mapping::NESTED_OBJECTS_LIMIT)
        );
    }

    #[test]
    fn array_objects_count_across_the_documents_arrays() {
        let mut m = mapping(json!({"properties": {"o": {"properties": {"k": {"type": "keyword"}}}, "n": {"type": "nested"}}}));
        m.field_limits.array_objects = 3;
        // mapped, nested and unmapped arrays and arrays in arrays all count
        assert!(parse_document(&m, "1", br#"{"o": [{"k": "a"}], "n": [{}], "u": [[{}]]}"#, &SEQ).is_ok());
        let e = parse_document(&m, "1", br#"{"o": [{"k": "a"}, {"k": "b"}], "u": [{"x": 1}, {}]}"#, &SEQ).unwrap_err();
        assert_eq!(e.error_type, "document_parsing_exception");
        assert_eq!(
            e.reason,
            "[1:49] The total number of objects across all arrays in the document has exceeded the allowed limit of [3]. This limit can be set by changing the [index.mapping.array_objects.limit] index level setting."
        );
        // an object outside an array does not count
        assert!(parse_document(&m, "1", br#"{"o": {"k": "a"}, "n": {}, "u": {"v": {}}}"#, &SEQ).is_ok());
        m.field_limits.nested_objects = 1;
        let e = parse_document(&m, "1", br#"{"n": [{}, {}]}"#, &SEQ).unwrap_err();
        assert!(e.reason.contains("allowed limit of [1]"), "{}", e.reason);
    }

    #[test]
    fn flattened_values_index_under_the_root_and_their_keys() {
        let m = mapping(json!({"properties": {
            "f": {"type": "flattened", "ignore_above": 4, "null_value": "N", "depth_limit": 2},
            "dv": {"type": "flattened", "index": false},
            "nd": {"type": "flattened", "doc_values": false},
        }}));
        let src = br#"{"f": {"a": "x", "b": {"c": [1, null, "long value"]}}, "dv": {"k": "v"}, "nd": {"k": "v"}}"#;
        let doc = parse_document(&m, "1", src, &SEQ).unwrap();
        let flat: Vec<(String, Vec<u8>, bool, bool)> = doc
            .fields
            .iter()
            .filter(|f| ["f", "f._keyed", "dv", "dv._keyed", "nd", "nd._keyed"].contains(&f.name.as_str()))
            .map(|f| {
                let bytes = match (&f.invert, &f.doc_value) {
                    (Some((_, _, InvertValue::Term(b))), _) | (None, Some(DocValue::SortedSet(b))) => b.clone(),
                    other => panic!("unexpected {other:?}"),
                };
                (f.name.clone(), bytes, f.invert.is_some(), f.doc_value.is_some())
            })
            .collect();
        let want: Vec<(String, Vec<u8>, bool, bool)> = vec![
            ("f".into(), b"x".to_vec(), true, true),
            ("f._keyed".into(), b"a\0x".to_vec(), true, true),
            ("f".into(), b"1".to_vec(), true, true),
            ("f._keyed".into(), b"b.c\01".to_vec(), true, true),
            // null_value; "long value" is over ignore_above
            ("f".into(), b"N".to_vec(), true, true),
            ("f._keyed".into(), b"b.c\0N".to_vec(), true, true),
            // doc values only: no root field at all
            ("dv._keyed".into(), b"k\0v".to_vec(), false, true),
            ("nd".into(), b"v".to_vec(), true, false),
            ("nd._keyed".into(), b"k\0v".to_vec(), true, false),
        ];
        assert_eq!(flat, want);
        // only the field without doc values is in _field_names
        let field_names: Vec<Vec<u8>> = doc
            .fields
            .iter()
            .filter(|f| f.name == "_field_names")
            .filter_map(|f| match &f.invert {
                Some((_, _, InvertValue::Term(b))) => Some(b.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(field_names, vec![b"nd".to_vec()]);
    }

    #[test]
    fn flattened_binary_doc_values() {
        let bin = |p: &ParsedDocument, name: &str| {
            p.fields.iter().find_map(|f| match &f.doc_value {
                Some(DocValue::Binary(b)) if f.name == name => Some(b.clone()),
                _ => None,
            })
        };
        let num = |p: &ParsedDocument, name: &str| {
            p.fields.iter().find_map(|f| match &f.doc_value {
                Some(DocValue::Numeric(n)) if f.name == name => Some(*n),
                _ => None,
            })
        };
        let synthesize = |m: &Mapping, p: &ParsedDocument| {
            let source = crate::synthetic::SyntheticSource::new(m)
                .unwrap()
                .synthesize(&crate::synthetic::DocView::from_fields(&p.fields))
                .unwrap();
            String::from_utf8(source).unwrap()
        };
        // the time series doc values format: SeparateCount values, sorted
        // and unique, the root's with its terms
        let mut m = mapping(json!({"properties": {"f": {"type": "flattened", "ignore_above": 4}}}));
        m.mode.ts_doc_values_format = true;
        m.source.mode = crate::mapping::SourceMode::Synthetic;
        let layout = m.flattened_layout(m.lookup("f").unwrap()).unwrap();
        assert!(layout.binary && !layout.array_order && layout.root_doc_values);
        let parsed = parse_document(&m, "1", br#"{"f": {"b": ["y", "x", "y", "toolong"], "a": "z"}}"#, &SEQ).unwrap();
        assert_eq!(bin(&parsed, "f._keyed").as_deref(), Some(&b"\x03a\0z\x03b\0x\x03b\0y"[..]));
        assert_eq!(num(&parsed, "f._keyed.counts"), Some(3));
        assert_eq!(bin(&parsed, "f").as_deref(), Some(&b"\x01x\x01y\x01z"[..]));
        // ignore_above's copies in binary doc values too
        assert_eq!(bin(&parsed, "f._keyed._ignored").as_deref(), Some(&b"b\0toolong"[..]));
        assert_eq!(synthesize(&m, &parsed), r#"{"f":{"a":"z","b":["toolong","x","y"]}}"#);
        // preserve_leaf_arrays exact (synthetic_source_keep arrays): each
        // key's offsets put its sorted values back in document order
        let mut m = mapping(json!({"properties": {"f": {"type": "flattened", "ignore_above": 4}}}));
        m.mode.ts_doc_values_format = true;
        m.source.mode = crate::mapping::SourceMode::Synthetic;
        m.source.keep = crate::mapping::SourceKeepMode::Arrays;
        let parsed = parse_document(&m, "1", br#"{"f": {"b": ["y", null, "toolong", "x", "y"], "a": "z", "n": [null]}}"#, &SEQ).unwrap();
        assert_eq!(num(&parsed, "f.offsets.counts"), Some(2));
        assert_eq!(synthesize(&m, &parsed), r#"{"f":{"a":"z","b":["y",null,"toolong","x","y"],"n":null}}"#);
        // a strictly columnar index: no terms by default, the keyed values
        // as slots in document order, nulls kept; ignore_above inert
        let mut m = columnar_mapping(json!({"properties": {"f": {"type": "flattened", "ignore_above": 1}}}));
        m.mode.ts_doc_values_format = true;
        let f = m.lookup("f").unwrap();
        assert!(!f.index);
        let layout = m.flattened_layout(f).unwrap();
        assert!(layout.array_order && !layout.root_doc_values && layout.ignore_above.is_none());
        let parsed = parse_document(&m, "1", br#"{"f": {"b": ["y", null, "y"], "a": "zz"}}"#, &SEQ).unwrap();
        assert_eq!(bin(&parsed, "f._keyed").as_deref(), Some(&b"\x02b\0y\x00b\0\x02b\0y\x03a\0zz"[..]));
        assert_eq!(num(&parsed, "f._keyed.counts"), Some(4));
        assert!(parsed.fields.iter().all(|f| f.name != "f" && (f.invert.is_none() || !f.name.starts_with("f."))));
        assert_eq!(synthesize(&m, &parsed), r#"{"f":{"a":"zz","b":["y",null,"y"]}}"#);
        // the non-indexed limit holds the keyed value
        let e = parse_document(&m, "1", br#"{"f": {"key": "value"}}"#, &SEQ).unwrap_err();
        assert!(format!("{e:?}").contains("allowed max length of 8 bytes"), "{e:?}");
    }

    #[test]
    fn flattened_failures_point_at_the_token_the_parser_stood_on() {
        let m = mapping(json!({"properties": {"f": {"type": "flattened", "depth_limit": 2}}}));
        let fail = |src: &str| {
            let e = parse_document(&m, "1", src.as_bytes(), &SEQ).unwrap_err();
            (e.reason, e.caused_by.map(|c| c.reason).unwrap_or_default())
        };
        // past the depth limit: the object, previewed and located at its end
        assert_eq!(
            fail(r#"{"f":{"a":{"b":{"c":"d"}}}}"#),
            (
                "[1:24] failed to parse field [f] of type [flattened] in document with id '1'. Preview of field's value: '{c=d}'".into(),
                "The provided [flattened] field [f] exceeds the maximum depth limit of [2].".into()
            )
        );
        // a key with the separator: the value
        assert_eq!(
            fail("{\"f\":{\"a\\u0000b\":\"c\"}}"),
            (
                "[1:18] failed to parse field [f] of type [flattened] in document with id '1'. Preview of field's value: 'c'".into(),
                "Keys in [flattened] fields cannot contain the reserved character \\0. Offending key: [a\u{0}b].".into()
            )
        );
        // not an object
        let e = parse_document(&m, "1", br#"{"f": "x"}"#, &SEQ).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "Failed to parse object: expecting token of type [START_OBJECT] but found [VALUE_STRING]");
    }

    #[test]
    fn field_order_and_metadata() {
        let m = mapping(json!({"properties": {
            "title": {"type": "text", "fields": {"raw": {"type": "keyword", "ignore_above": 3}}},
            "n": {"type": "integer", "store": true},
            "o": {"properties": {"d": {"type": "date"}}},
            "b": {"type": "boolean"}
        }}));
        let src = br#"{"o.d": "2026-12-16", "title": "Hello World", "n": "42", "b": ""}"#;
        let parsed = parse_document(&m, "1", src, &SEQ).unwrap();
        assert!(parsed.dynamic_update.is_none());
        let fields = parsed.fields;
        // title.raw exceeds ignore_above: no field, an _ignored entry instead
        assert_eq!(
            names(&fields),
            vec!["_id", "_source", "_version", "o.d", "title", "n", "n", "b", "b", "_ignored", "_ignored", "_seq_no", "_primary_term"]
        );
        let n = &fields[5];
        assert_eq!(n.point, Some(vec![0x80, 0, 0, 42]));
        assert!(matches!(fields[6].stored, Some(StoredW::Int(42))));
        assert!(matches!(fields[7].invert, Some((IndexOptions::Docs, true, InvertValue::Term(ref t))) if t == b"F"));
        assert!(matches!(fields[9].doc_value, Some(DocValue::SortedSet(ref t)) if t == b"title.raw"));
        assert!(matches!(fields[11].point, Some(ref p) if p == &long_to_sortable_bytes(7)));
    }

    #[test]
    fn root_metadata_fields_reach_their_mappers() {
        let m = mapping(json!({"properties": {"a": {"properties": {}}}}));
        let parsed = parse_document(&m, "1", br#"{"_doc_count": 3, "foo": "bar"}"#, &SEQ).unwrap();
        let fields = &parsed.fields;
        let i = fields.iter().position(|f| f.name == DOC_COUNT).unwrap();
        // in document order, ahead of the dynamic field
        assert_eq!(names(fields)[i + 1], "foo");
        assert!(matches!(fields[i].doc_value, Some(DocValue::Numeric(3))));
        // only the root names metadata fields; _tsid is no mapper here
        let parsed = parse_document(&m, "1", br#"{"a": {"_doc_count": 1}, "_tsid": "x"}"#, &SEQ).unwrap();
        assert!(names(&parsed.fields).iter().any(|n| n == "a._doc_count"));
        assert!(names(&parsed.fields).iter().any(|n| n == "_tsid"));
        let fails = |src: &str| {
            let e = parse_document(&m, "1", src.as_bytes(), &SEQ).unwrap_err();
            let cause = e.caused_by.as_deref().unwrap().clone();
            (e.error_type, e.reason, cause.error_type, cause.reason, cause.parse_location)
        };
        let wrapped = |at: &str, field: &str, preview: &str| {
            format!("[{at}] failed to parse field [{field}] of type [{field}] in document with id '1'. Preview of field's value: '{preview}'")
        };
        let (t, r, ct, cr, _) = fails(r#"{"_doc_count": [1, 2]}"#);
        assert_eq!((t.as_str(), r), ("document_parsing_exception", wrapped("1:20", "_doc_count", "2")));
        assert_eq!((ct.as_str(), cr.as_str()), ("illegal_argument_exception", "Arrays are not allowed for field [_doc_count]."));
        let (_, r, _, cr, _) = fails(r#"{"_doc_count": 0}"#);
        assert_eq!(r, wrapped("1:16", "_doc_count", "0"));
        assert_eq!(cr, "Field [_doc_count] must be a positive integer. Value [0] is not allowed.");
        let (_, _, _, cr, _) = fails(r#"{"_doc_count": 2.7}"#);
        assert_eq!(cr, "2.7 cannot be converted to Integer without data loss");
        let (_, r, ct, cr, at) = fails(r#"{"_doc_count.x": 1}"#);
        assert_eq!(r, wrapped("1:18", "_doc_count", "{x=1}"));
        assert_eq!(ct, "parsing_exception");
        assert_eq!(cr, "Failed to parse object: expecting token of type [VALUE_NUMBER] but found [START_OBJECT]");
        assert_eq!(at, Some((1, 2)));
        let (_, r, ct, cr, _) = fails(r#"{"_source": {}}"#);
        assert_eq!(r, wrapped("1:14", "_source", "{}"));
        assert_eq!(ct, "document_parsing_exception");
        assert_eq!(
            cr,
            "[1:13] Field [_source] is a metadata field and cannot be added inside a document. Use the index API request parameters."
        );
    }

    #[test]
    fn base64_like_jackson_mime_no_linefeeds() {
        assert_eq!(decode_base64_mime("").unwrap(), b"");
        assert_eq!(decode_base64_mime("YWJjZGUxMjM0").unwrap(), b"abcde1234");
        assert_eq!(decode_base64_mime(" YWJj\nZGUx\r\nMjM0 ").unwrap(), b"abcde1234");
        assert_eq!(decode_base64_mime("YWI=").unwrap(), b"ab");
        assert_eq!(decode_base64_mime("YW==YQ==").unwrap(), b"aa");
        let e = decode_base64_mime("YWI").unwrap_err();
        assert!(e.starts_with("Unexpected end of base64-encoded String"), "{e}");
        let e = decode_base64_mime("YW I=").unwrap_err();
        assert!(e.ends_with("Illegal white space character (code 0x20) as character #3 of 4-char base64 unit: can only used between units"), "{e}");
        let e = decode_base64_mime("YWJjZA=").unwrap_err();
        assert!(e.ends_with("Illegal character '\"' (code 0x22) in base64 content"), "{e}");
        let e = decode_base64_mime("Y*==").unwrap_err();
        assert!(e.ends_with("Illegal character '*' (code 0x2a) in base64 content"), "{e}");
    }

    #[test]
    fn new_field_types_index_like_es() {
        let m = mapping(json!({"properties": {
            "ip": {"type": "ip"},
            "ip_nodv": {"type": "ip", "doc_values": false, "ignore_malformed": true},
            "h": {"type": "half_float", "store": true},
            "b": {"type": "binary", "doc_values": true, "store": true}
        }}));
        let src = br#"{"ip": "::ffff:10.0.0.1", "ip_nodv": "nope", "h": 0.1, "b": ["YWI=", "YQ==", "YWI="]}"#;
        let fields = parse_document(&m, "1", src, &SEQ).unwrap().fields;
        let by = |n: &str| fields.iter().filter(|f| f.name == n).collect::<Vec<_>>();
        // ip: the IPv4-mapped address as 16 bytes, in points and doc values
        let mut v4 = [0u8; 16];
        v4[10] = 0xff;
        v4[11] = 0xff;
        v4[12..].copy_from_slice(&[10, 0, 0, 1]);
        assert!(by("ip").iter().any(|f| f.point.as_deref() == Some(&v4[..])));
        assert!(by("ip").iter().any(|f| matches!(f.doc_value, Some(DocValue::SortedSet(ref t)) if t[..] == v4[..])));
        // a malformed ip is ignored: no field, an _ignored entry
        assert!(by("ip_nodv").is_empty());
        assert!(by("_ignored").iter().any(|f| matches!(f.doc_value, Some(DocValue::SortedSet(ref t)) if t == b"ip_nodv")));
        // half_float: 2-byte point and sortable short of the rounded value,
        // the stored float keeps the parsed value
        let half = core_codec_lucene::half_float::half_float_to_sortable_short(0.1);
        assert!(by("h").iter().any(|f| f.point.as_deref() == Some(&core_codec_lucene::half_float::encode_dimension(0.1)[..])));
        assert!(by("h").iter().any(|f| matches!(f.doc_value, Some(DocValue::SortedNumeric(v)) if v == half as i64)));
        assert!(by("h").iter().any(|f| matches!(f.stored, Some(StoredW::Float(v)) if v == 0.1f32)));
        // binary: one doc value per doc, sorted and deduplicated values
        let dv: Vec<_> = by("b").iter().filter_map(|f| f.doc_value.clone()).collect();
        assert_eq!(dv.len(), 1);
        assert!(matches!(&dv[0], DocValue::Binary(v) if v == &[2, 1, b'a', 2, b'a', b'b']));
        assert_eq!(by("b").iter().filter(|f| f.stored.is_some()).count(), 3);
    }

    #[test]
    fn match_only_text_indexes_docs_without_norms() {
        let m = mapping(json!({"properties": {
            "t": {"type": "match_only_text"},
            "u": {"type": "match_only_text", "index": false}
        }}));
        let src = br#"{"t": "Hello World", "u": "not indexed"}"#;
        let fields = parse_document(&m, "1", src, &SEQ).unwrap().fields;
        let by = |n: &str| fields.iter().filter(|f| f.name == n).collect::<Vec<_>>();
        let t = by("t");
        assert_eq!(t.len(), 1);
        assert!(matches!(&t[0].invert, Some((IndexOptions::Docs, true, InvertValue::Tokens { tokens, .. })) if tokens.len() == 2));
        assert!(t[0].stored.is_none() && t[0].doc_value.is_none());
        // without doc values both names go to _field_names, indexed or not
        assert!(by("u").is_empty());
        for name in [&b"t"[..], b"u"] {
            assert!(by("_field_names").iter().any(|f| matches!(&f.invert, Some((_, _, InvertValue::Term(x))) if x == name)));
        }
        assert_eq!(
            String::from_utf8(crate::mapping_source::mapping_source_bytes(&m)).unwrap(),
            r#"{"_doc":{"properties":{"t":{"type":"match_only_text"},"u":{"type":"match_only_text","index":false}}}}"#
        );
    }

    #[test]
    fn token_count_indexes_the_positions_as_an_integer() {
        let m = mapping(json!({"properties": {
            "t": {"type": "token_count", "analyzer": "standard", "null_value": 0, "store": true},
            "u": {"type": "token_count", "analyzer": "standard", "doc_values": false}
        }}));
        let src = br#"{"t": ["Anna Ott", null, 42, ""], "u": "a b c"}"#;
        let fields = parse_document(&m, "1", src, &SEQ).unwrap().fields;
        let counts = |n: &str| -> Vec<i64> {
            fields
                .iter()
                .filter(|f| f.name == n)
                .filter_map(|f| match f.doc_value {
                    Some(DocValue::SortedNumeric(v)) => Some(v),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(counts("t"), vec![2, 0, 1, 0]);
        let stored: Vec<i32> = fields
            .iter()
            .filter(|f| f.name == "t")
            .filter_map(|f| match f.stored {
                Some(StoredW::Int(v)) => Some(v),
                _ => None,
            })
            .collect();
        assert_eq!(stored, vec![2, 0, 1, 0]);
        // points only, and no _field_names entry (the mapper adds its
        // fields itself)
        let u: Vec<_> = fields.iter().filter(|f| f.name == "u").collect();
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].point.as_deref(), Some(&(3u32 ^ 0x8000_0000).to_be_bytes()[..]));
        assert!(!fields.iter().any(|f| f.name == "_field_names"));
        // the analyzer is required
        let err = Mapping::parse(&json!({"properties": {"t": {"type": "token_count"}}})).unwrap_err();
        assert_eq!(err.reason, "Failed to parse mapping: Analyzer must be set for field [t] but wasn't.");
    }

    #[test]
    fn completion_inputs_index_as_suggest_fields() {
        let m = mapping(json!({"properties": {"s": {"type": "completion", "max_input_length": 3}}}));
        // a string replaces an object's input (weight 1 again), an object
        // keeps the heavier of its inputs' weights; blank inputs are ignored
        let src = br#"{"s": [{"input": ["Ab Cd", "x"], "weight": 5}, {"input": "x", "weight": 2}, "Ab Cd", " "]}"#;
        let doc = parse_document(&m, "1", src, &SEQ).unwrap();
        let tokens: Vec<(Vec<u8>, Vec<u8>)> = doc
            .fields
            .iter()
            .filter(|f| f.name == "s")
            .map(|f| match &f.invert {
                Some((IndexOptions::DocsAndFreqsAndPositions, false, InvertValue::Tokens { tokens, final_position_increment: 0, .. })) => {
                    (tokens[0].term.clone(), tokens[0].payload.clone().unwrap())
                }
                other => panic!("{other:?}"),
            })
            .collect();
        // HashMap(2) order: "x" then "Ab Cd" (truncated to "Ab "), " "
        // ignored; the simple analyzer's tokens joined by the separator
        assert_eq!(
            tokens,
            vec![(b"x".to_vec(), vec![1, b'x', 6, 0]), (b"ab".to_vec(), vec![3, b'A', b'b', b' ', 2, 0])]
        );
        assert!(doc.fields.iter().any(|f| f.name == "_field_names"));
        let e = parse_document(&m, "2", br#"{"s": {"input": "a", "weight": -1}}"#, &SEQ).unwrap_err();
        assert_eq!(e.reason, "[1:32] failed to parse: weight must be in the interval [0..2147483647], but was [-1]");
    }

    #[test]
    fn completion_contexts_prefix_each_input() {
        let m = mapping(json!({"properties": {
            "color": {"type": "keyword"},
            "s": {"type": "completion", "contexts": [{"name": "c", "type": "category", "path": "color"}, {"name": "t", "type": "category"}]}
        }}));
        // the path is read once the document is complete
        let src = br#"{"s": {"input": "Ab", "weight": 3, "contexts": {"t": [7, true]}}, "color": "red"}"#;
        let doc = parse_document(&m, "1", src, &SEQ).unwrap();
        let s: Vec<&DocField> = doc.fields.iter().filter(|f| f.name == "s").collect();
        assert_eq!(s.len(), 1);
        let Some((_, _, InvertValue::Tokens { tokens, .. })) = &s[0].invert else { panic!("{:?}", s[0].invert) };
        let mut terms: Vec<&[u8]> = tokens.iter().map(|t| &t.term[..]).collect();
        terms.sort();
        // type id, context, the context separator, the separator label
        // before the first input token, then the input
        assert_eq!(terms, vec![&b"\x00red\x1d\x1fab"[..], &b"\x017\x1d\x1fab"[..], &b"\x01true\x1d\x1fab"[..]]);
        assert_eq!(tokens.iter().map(|t| t.position_increment).collect::<Vec<_>>(), vec![1, 0, 0]);
        // ContextSuggestField.TYPE in the payload
        assert_eq!(tokens[0].payload.as_deref(), Some(&[2, b'A', b'b', 4, 1][..]));
        // no context: the field fails when indexed
        let doc = parse_document(&m, "2", br#"{"s": "x"}"#, &SEQ).unwrap();
        assert!(doc.fields.iter().any(|f| matches!(&f.invert,
            Some((_, _, InvertValue::Failing(e))) if e == "Contexts are mandatory in context enabled completion field [s]")));
        let e = parse_document(&m, "3", br#"{"s": {"input": "x", "contexts": {"x": "a"}}}"#, &SEQ).unwrap_err();
        assert_eq!(e.reason, "[1:35] failed to parse: Unknown context name [x], must be one of [c, t]");
    }

    #[test]
    fn geo_point_array_coerces_a_string_latitude() {
        use core_codec_lucene::geo_encoding as enc;
        let m = mapping(json!({"properties": {"g": {"type": "geo_point"}}}));
        let fields = parse_document(&m, "1", br#"{"g": [9.5, "20.25"]}"#, &SEQ).unwrap().fields;
        let (la, lo) = (enc::encode_latitude(20.25).unwrap(), enc::encode_longitude(9.5).unwrap());
        let g: Vec<_> = fields.iter().filter(|f| f.name == "g").collect();
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].point.as_deref(), Some(&enc::lat_lon_point(la, lo)[..]));
    }

    #[test]
    fn geo_points_index_like_es() {
        use core_codec_lucene::geo_encoding as enc;
        let m = mapping(json!({"properties": {
            "g": {"type": "geo_point"},
            "g_s": {"type": "geo_point", "store": true, "doc_values": false},
            "g_im": {"type": "geo_point", "ignore_malformed": true},
            "g_noz": {"type": "geo_point", "ignore_z_value": false},
            "pos": {"type": "geo_point", "time_series_metric": "position"},
            "g_null": {"type": "geo_point", "null_value": "7,8"}
        }}));
        let src = br#"{"g": [1.5, 2.5, 3, "4,5"], "g_s": {"lat": 10, "lon": 20}, "g_im": [[200, 1], "x!"], "g_null": [null, "1,2", null]}"#;
        let fields = parse_document(&m, "1", src, &SEQ).unwrap().fields;
        let by = |n: &str| fields.iter().filter(|f| f.name == n).collect::<Vec<_>>();
        // [lon, lat, z] is one point; the value after z is a point of its own
        let point = |lat: f64, lon: f64| {
            let (la, lo) = (enc::encode_latitude(lat).unwrap(), enc::encode_longitude(lon).unwrap());
            (enc::lat_lon_point(la, lo), enc::lat_lon_doc_value(la, lo))
        };
        let g = by("g");
        assert_eq!(g.len(), 2);
        for (f, (lat, lon)) in g.iter().zip([(2.5, 1.5), (4.0, 5.0)]) {
            let (p, dv) = point(lat, lon);
            assert_eq!(f.point.as_deref(), Some(&p[..]));
            assert_eq!(f.point_dims, 2);
            assert!(matches!(f.doc_value, Some(DocValue::SortedNumeric(v)) if v == dv));
        }
        // stored as GeoPoint.toString; no doc values: _field_names
        assert!(by("g_s").iter().any(|f| matches!(f.stored, Some(StoredW::Str(ref s)) if s == "10.0, 20.0")));
        assert!(by("g_s").iter().all(|f| f.doc_value.is_none()));
        assert!(by("_field_names").iter().any(|f| matches!(&f.invert, Some((_, _, InvertValue::Term(t))) if t == b"g_s")));
        // ignore_malformed: out-of-range points are normalized, others ignored
        let (p, _) = point(1.0, -160.0);
        assert_eq!(by("g_im").len(), 1);
        assert_eq!(by("g_im")[0].point.as_deref(), Some(&p[..]));
        assert!(by("_ignored").iter().any(|f| matches!(f.doc_value, Some(DocValue::SortedSet(ref t)) if t == b"g_im")));
        // null_value: each null of the field, in an array or alone
        let points: Vec<_> = by("g_null").iter().map(|f| f.point.clone()).collect();
        let expected: Vec<_> = [(7.0, 8.0), (1.0, 2.0), (7.0, 8.0)].iter().map(|&(lat, lon)| Some(point(lat, lon).0)).collect();
        assert_eq!(points, expected);
        let alone = parse_document(&m, "1", br#"{"g_null": null}"#, &SEQ).unwrap().fields;
        assert_eq!(alone.iter().filter(|f| f.name == "g_null").count(), 1);

        let err = |src: &[u8]| parse_document(&m, "1", src, &SEQ).unwrap_err();
        // the number-array path is not a malformed value
        let e = err(br#"{"g_noz": [1, 2, 3]}"#);
        assert_eq!(e.reason, "[1:18] failed to parse: Exception parsing coordinates: found Z value [3.0] but [ignore_z_value] parameter is [false]");
        let e = err(br#"{"g": [1, 2, "x"]}"#);
        assert_eq!(e.reason, "[1:14] failed to parse: field type does not accept > 3 dimensions");
        let e = err(br#"{"g": [1, 100]}"#);
        assert_eq!(e.reason, "[1:14] failed to parse: illegal latitude value [100.0] for g");
        // others are, located after the value
        let e = err(br#"{"g": {"lat": 1}}"#);
        assert_eq!(e.reason, "[1:16] failed to parse field [g] of type [geo_point]");
        assert_eq!(e.caused_by.unwrap().reason, "Required [lon]");
        // a position metric takes one point
        assert!(parse_document(&m, "1", br#"{"pos": [{"lat":1,"lon":2}]}"#, &SEQ).is_ok());
        let e = err(br#"{"pos": [{"lat":1,"lon":2},{"lat":3,"lon":4}]}"#);
        assert_eq!(e.reason, "[1:28] failed to parse: field type for [pos] does not accept more than single value");
    }

    #[test]
    fn disabled_objects_skip_any_value() {
        let m = mapping(json!({"properties": {"f1": {"type": "object", "enabled": false}, "o": {"type": "object"}}}));
        for src in [
            &br#"{"f1": ["some text", {"a": "b"}, [1, 2, 3]]}"#[..],
            br#"{"f1": "text"}"#,
            br#"{"f1": [[{"x": 1}], null, true]}"#,
        ] {
            let parsed = parse_document(&m, "1", src, &SEQ).unwrap();
            assert!(parsed.dynamic_update.is_none());
            assert_eq!(names(&parsed.fields), vec!["_id", "_source", "_version", "_seq_no", "_primary_term"]);
        }
        // an enabled object still rejects a concrete value
        let e = parse_document(&m, "1", br#"{"o": ["x"]}"#, &SEQ).unwrap_err();
        assert!(e.reason.contains("object mapping for [o] tried to parse field [null] as object"), "{}", e.reason);
    }

    #[test]
    fn numbers_coerce_like_es() {
        assert_eq!(integer_from_string("1.9", true, NumberType::Long).unwrap(), 1);
        assert_eq!(integer_from_string("-1.9e1", true, NumberType::Long).unwrap(), -19);
        assert_eq!(integer_from_string("1e-25", true, NumberType::Long).unwrap(), 0);
        assert!(integer_from_string("1.5", false, NumberType::Long).is_err());
        assert_eq!(integer_from_string("9223372036854775807", true, NumberType::Long).unwrap(), i64::MAX);
        assert!(integer_from_string("9223372036854775808", true, NumberType::Long).is_err());
        assert_eq!(integer_from_string(" 12.7d ", true, NumberType::Integer).unwrap(), 12);
        assert_eq!(integer_from_string("NaN", true, NumberType::Integer).unwrap(), 0);
        assert!(integer_from_string("2147483648", true, NumberType::Integer).is_err());
        assert!(integer_from_string("128", true, NumberType::Byte).is_err());
        assert_eq!(integer_from_number("3.99", false, true, NumberType::Integer, "1:1").unwrap(), 3);
        assert!(integer_from_number("3.5", false, false, NumberType::Integer, "1:1").is_err());
        assert!(integer_from_number("40000", true, true, NumberType::Short, "1:1").is_err());
        assert!(integer_from_number("2147483648", true, true, NumberType::Integer, "1:1").is_err());
    }

    #[test]
    fn errors_and_dynamic() {
        let m = mapping(json!({"properties": {"k": {"type": "keyword"}, "n": {"type": "long", "ignore_malformed": true}}}));
        let e = parse_document(&m, "x", br#"{"k": {"a": 1}}"#, &SEQ).unwrap_err();
        assert_eq!(
            e.reason,
            "[1:14] failed to parse field [k] of type [keyword] in document with id 'x'. Preview of field's value: '{a=1}'"
        );
        // ignore_malformed records _ignored instead of failing
        let fields = parse_document(&m, "x", br#"{"n": "abc"}"#, &SEQ).unwrap().fields;
        assert!(names(&fields).contains(&"_ignored".to_string()));
        // unmapped nulls and empty arrays create no mapping
        assert!(parse_document(&m, "x", br#"{"u": null, "v": [], "w": [null]}"#, &SEQ).unwrap().dynamic_update.is_none());
        let strict = mapping(json!({"dynamic": "strict", "properties": {}}));
        assert_eq!(
            parse_document(&strict, "x", br#"{"u": null}"#, &SEQ).unwrap_err().reason,
            "[1:7] mapping set to strict, dynamic introduction of [u] within [_doc] is not allowed"
        );
    }

    fn update_paths(m: &Mapping, src: &[u8]) -> Vec<(String, String)> {
        let update = parse_document(m, "x", src, &SEQ).unwrap().dynamic_update.expect("an update");
        update
            .mappers
            .iter()
            .map(|(p, m)| {
                let ty = match m {
                    Mapper::Object(_) => "object".to_string(),
                    Mapper::Leaf(f) => match &f.kind {
                        LeafKind::Date { format, .. } => format!("date {format}"),
                        k => k.type_name().to_string(),
                    },
                    Mapper::Alias(_) => "alias".to_string(),
                };
                (p.clone(), ty)
            })
            .collect()
    }

    #[test]
    fn dynamic_mappers_by_token() {
        let m = mapping(json!({"properties": {"k": {"type": "keyword"}}}));
        let got = update_paths(
            &m,
            br#"{"s": "x", "d": "2015-01-01", "sd": "2015/01/01", "n": " 12 ", "l": 5, "f": 2.5, "b": true,
                "o": {"i": {}}, "a.b": null, "arr": [1, 2.5], "k": "mapped"}"#,
        );
        let want: Vec<(String, String)> = [
            ("s", "text"),
            ("d", "date strict_date_optional_time||epoch_millis"),
            ("sd", "date yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis"),
            ("n", "text"),
            ("l", "long"),
            ("f", "float"),
            ("b", "boolean"),
            ("o", "object"),
            ("o.i", "object"),
            ("a", "object"),
            ("arr", "long"),
        ]
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
        assert_eq!(got, want);
        // the text mapper's keyword multi-field is indexed with it
        let fields = parse_document(&m, "x", br#"{"s": "x"}"#, &SEQ).unwrap().fields;
        assert_eq!(names(&fields)[3..5], ["s".to_string(), "s.keyword".to_string()]);
    }

    #[test]
    fn dynamic_templates_supply_mappings() {
        let m = mapping(json!({"dynamic_templates": [
            {"loc": {"mapping": {"type": "geo_point"}}},
            {"ids": {"match": "*_id", "match_mapping_type": "long", "mapping": {"type": "keyword"}}},
            {"strings": {"match_mapping_type": "string", "unmatch": "raw*", "mapping": {"type": "keyword", "meta": {"unit": "{{unit}}"}}}},
            {"dates": {"match_mapping_type": "date", "mapping": {"type": "date", "doc_values": false}}},
            {"objs": {"path_match": "kv.*", "match_mapping_type": "object", "mapping": {"type": "object", "enabled": false}}}
        ]}));
        let got = update_paths(
            &m,
            br#"{"user_id": 5, "n": 5, "s": "x", "raw_s": "y", "d": "2015/01/01", "kv": {"o": {"a": 1}}}"#,
        );
        let want: Vec<(String, String)> = [
            ("user_id", "keyword"),
            ("n", "long"),
            ("s", "keyword"),
            ("raw_s", "text"),
            // the detected formatter is the template's default format
            ("d", "date yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis"),
            ("kv", "object"),
            ("kv.o", "object"),
        ]
        .iter()
        .map(|(p, t)| (p.to_string(), t.to_string()))
        .collect();
        assert_eq!(got, want);
        // a template named by the request, for a value or an array
        let request = RequestTemplates {
            names: HashMap::from([("a".to_string(), "loc".to_string()), ("b".to_string(), "loc".to_string())]),
            params: HashMap::from([("s".to_string(), HashMap::from([("unit".to_string(), "ms".to_string())]))]),
        };
        let parsed =
            parse_request_document(&m, Some("x"), None, br#"{"a": "41.12,-71.34", "b": [-71.34, 41.12], "s": "z"}"#, &SEQ, &request)
                .unwrap();
        let update = parsed.dynamic_update.unwrap();
        let kinds: Vec<(&str, &str)> = update
            .mappers
            .iter()
            .map(|(p, m)| match m {
                Mapper::Leaf(f) => (p.as_str(), f.kind.type_name()),
                Mapper::Object(_) => (p.as_str(), "object"),
                Mapper::Alias(_) => (p.as_str(), "alias"),
            })
            .collect();
        assert_eq!(kinds, [("a", "geo_point"), ("b", "geo_point"), ("s", "keyword")]);
        let request = RequestTemplates { names: HashMap::from([("q".to_string(), "nope".to_string())]), ..Default::default() };
        let e = parse_request_document(&m, Some("x"), None, br#"{"q": [1]}"#, &SEQ, &request).unwrap_err();
        assert_eq!(e.reason, "[1:7] Can't find dynamic template for dynamic template name [nope] of field [q]");
        // an object a leaf template maps is that leaf's value
        let request = RequestTemplates { names: HashMap::from([("o".to_string(), "strings".to_string())]), ..Default::default() };
        let e = parse_request_document(&m, Some("x"), None, br#"{"o.p": "v"}"#, &SEQ, &request).unwrap_err();
        assert!(e.reason.contains("failed to parse field [o] of type [keyword]"), "{}", e.reason);
    }

    #[test]
    fn dynamic_template_failures() {
        let e = Mapping::parse(&json!({"dynamic_templates": [{"t": {"match": "*", "mapping": {"type": "keyword", "foo": 1}}}]}))
            .unwrap_err();
        assert_eq!(
            e.reason,
            "Failed to parse mapping: dynamic template [t] has invalid content [{\"match\":\"*\",\"mapping\":{\"foo\":1,\"type\":\"keyword\"}}], attempted to validate it with the following match_mapping_type: [object, string, long, double, boolean, date, binary]"
        );
        assert_eq!(e.cause_type, "illegal_argument_exception");
        assert_eq!(e.nested, [("mapper_parsing_exception", "unknown parameter [foo] on mapper [__dynamic__t] of type [keyword]".to_string())]);
        // valid for one type is enough; a mapping naming the field is not checked
        assert!(Mapping::parse(&json!({"dynamic_templates": [{"t": {"match": "*", "mapping": {"type": "{dynamic_type}"}}}]})).is_ok());
        assert!(Mapping::parse(&json!({"dynamic_templates": [{"t": {"match": "*", "mapping": {"type": "keyword", "x{name}": 1}}}]})).is_ok());
        let e = Mapping::parse(&json!({"dynamic_templates": [{"t": {"match_mapping_type": "object", "mapping": {"foo": "bar"}}}]}))
            .unwrap_err();
        assert_eq!(e.nested, [("illegal_argument_exception", "Unknown mapping attributes [{foo=bar}]".to_string())]);
        let e = Mapping::parse(&json!({"dynamic_templates": [{"t": {"match_mapping_type": "long", "mapping": {"foo": 1}}}]}))
            .unwrap_err();
        assert_eq!(e.nested, [("mapper_parsing_exception", "unknown parameter [foo] on mapper [__dynamic__t] of type [null]".to_string())]);
        let e = Mapping::parse(&json!({"dynamic_templates": [{"t": {"match": "*", "mapping": {"type": "nope"}}}]})).unwrap_err();
        assert_eq!(e.nested, [("illegal_argument_exception", "No mapper found for type [nope]".to_string())]);
        let e = Mapping::parse(&json!({"dynamic_templates": [{"t": {"match": "a", "match_pattern": "regex", "mapping": {}}}]}))
            .unwrap_err();
        assert_eq!(e.error_type, "feature_not_supported");
        let e = Mapping::parse(&json!({"dynamic_templates": [{"t": {"match": "a", "mapping": {"type": "wildcard"}}}]}));
        assert!(e.is_ok(), "a type Elasticsearch builds is valid");
        let e = Mapping::parse(&json!({"dynamic_templates": {"t": {}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Dynamic template syntax error. An array of named objects is expected.");
        let e = Mapping::parse(&json!({"dynamic_templates": [{"t": {"mapping": {}}, "u": {"mapping": {}}}]})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: A dynamic template must be defined with a name");
        // the document parse fails once a template that cannot be built applies
        let m = mapping(json!({"dynamic_templates": [{"t": {"match": "a", "mapping": {"type": "wildcard"}}}]}));
        let e = parse_document(&m, "x", br#"{"a": "v"}"#, &SEQ).unwrap_err();
        assert_eq!(e.error_type, "feature_not_supported");
    }

    #[test]
    fn dynamic_detection_settings() {
        let m = mapping(json!({"numeric_detection": true, "date_detection": false}));
        let got = update_paths(&m, br#"{"a": "5", "b": "5.5", "c": "1e3", "d": "2015-01-01"}"#);
        let types: Vec<&str> = got.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(types, ["long", "float", "float", "text"]);
    }

    #[test]
    fn dynamic_first_mapper_wins() {
        let m = mapping(json!({}));
        let e = parse_document(&m, "x", br#"{"a": [1, "x"]}"#, &SEQ).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "For input string: \"x\"");
        let e = parse_document(&m, "x", br#"{"q1": 1, "q1.r": 2}"#, &SEQ).unwrap_err();
        assert!(e.reason.contains("failed to parse field [q1] of type [long]"), "{}", e.reason);
        // an object array reuses the object it created
        let got = update_paths(&m, br#"{"o": [{"x": 1}, {"x": 2, "y": "z"}]}"#);
        assert_eq!(got.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["o", "o.x", "o.y"]);
    }

    #[test]
    fn dynamic_limits_and_unsupported() {
        let m = mapping(json!({}));
        // 20 objects: the deepest, a.a...a with 19 dots, is depth 21
        let mut deep = String::new();
        for _ in 0..21 {
            deep.push_str("{\"a\":");
        }
        deep.push('1');
        deep.push_str(&"}".repeat(21));
        let e = parse_document(&m, "x", deep.as_bytes(), &SEQ).unwrap_err();
        assert_eq!(e.error_type, "document_parsing_exception");
        let cause = e.caused_by.unwrap();
        assert_eq!(cause.error_type, "mapper_parsing_exception");
        assert!(cause.reason.starts_with("Limit of mapping depth [20] has been exceeded due to object field [a.a.a"));
        let many: Vec<String> = (0..1001).map(|i| format!("\"f{i}\": 1")).collect();
        let e = parse_document(&m, "x", format!("{{{}}}", many.join(",")).as_bytes(), &SEQ).unwrap_err();
        assert!(e.reason.ends_with("failed to parse: Limit of total fields [1000] has been exceeded"), "{}", e.reason);
        let runtime = mapping(json!({"dynamic": "runtime"}));
        assert!(parse_document(&runtime, "x", br#"{"o": {"n": null}}"#, &SEQ).unwrap().dynamic_update.is_none());
        // dynamic runtime: a value creates a script-less runtime field of
        // its type, nothing mapped; the same name costs one field
        let update = parse_document(&runtime, "x", br#"{"o": {"n": [1, 2], "s": "x", "d": 1.5, "b": true, "t": "2020-01-01"}}"#, &SEQ)
            .unwrap()
            .dynamic_update
            .expect("a mapping update");
        assert!(update.mappers.is_empty());
        let got: Vec<(String, serde_json::Value)> = update.runtime.iter().map(|f| (f.name.clone(), f.to_xcontent())).collect();
        assert_eq!(
            got,
            [
                ("o.n".to_string(), json!({"type": "long"})),
                ("o.s".to_string(), json!({"type": "keyword"})),
                ("o.d".to_string(), json!({"type": "double"})),
                ("o.b".to_string(), json!({"type": "boolean"})),
                ("o.t".to_string(), json!({"type": "date"})),
            ]
        );
        // a value at a runtime field's path is neither mapped nor indexed
        // (getLeafMapper's NoOpFieldMapper), under strict mapping too
        let shadowing = mapping(json!({"dynamic": "strict", "runtime": {"plain": {"type": "long"}}}));
        let parsed = parse_document(&shadowing, "x", br#"{"plain": ["x", 1, null]}"#, &SEQ).unwrap();
        assert!(parsed.dynamic_update.is_none());
        // but an object in its array is parsed as an object, which maps the
        // path dynamically; parsed again under the update, the document
        // fails at its first value
        let shadowed = mapping(json!({"runtime": {"r": {"type": "keyword"}}}));
        let src = br#"{"r": ["x", null, {"a": 1}]}"#;
        let update = parse_document(&shadowed, "x", src, &SEQ).unwrap().dynamic_update.expect("a mapping update");
        assert_eq!(update.mappers[0].0, "r");
        let merged = shadowed.merge_dynamic(&update).unwrap();
        let e = parse_document(&merged, "x", src, &SEQ).unwrap_err();
        assert_eq!(e.reason, "[1:8] object mapping for [r] tried to parse field [null] as object, but found a concrete value");
        // a float array of 128 to 4096 values is mapped as a dense_vector
        // field of its length, with the defaults of that dimension count
        let floats: Vec<String> = (0..128).map(|i| format!("{i}.5")).collect();
        let update = parse_document(&m, "x", format!("{{\"v\": [{}]}}", floats.join(",")).as_bytes(), &SEQ)
            .unwrap()
            .dynamic_update
            .expect("a mapping update");
        let Mapper::Leaf(FieldMapping { kind: LeafKind::DenseVector(dv), .. }) = &update.mappers[0].1 else { panic!("a dense_vector") };
        assert_eq!(dv.dims, Some(128));
        assert_eq!(dv.index_options.as_ref().map(|io| io.ty), Some(crate::mapping::dense_vector::IndexType::Int8Hnsw));
        let short: Vec<String> = (0..127).map(|i| format!("{i}.5")).collect();
        let update = parse_document(&m, "x", format!("{{\"v\": [{}]}}", short.join(",")).as_bytes(), &SEQ)
            .unwrap()
            .dynamic_update
            .expect("a mapping update");
        assert!(matches!(&update.mappers[0].1, Mapper::Leaf(FieldMapping { kind: LeafKind::FloatingPoint { .. }, .. })));
    }

    #[test]
    fn floating_point_fields() {
        let m = mapping(json!({"properties": {"f": {"type": "float", "store": true}, "d": {"type": "double"}}}));
        let fields = parse_document(&m, "x", br#"{"f": "1.5", "d": -2}"#, &SEQ).unwrap().fields;
        let f = &fields[3];
        assert_eq!(f.point, Some(int_to_sortable_bytes(float_to_sortable_int(1.5))));
        assert!(matches!(f.doc_value, Some(DocValue::SortedNumeric(v)) if v == i64::from(1.5f32.to_bits())));
        assert!(matches!(fields[4].stored, Some(StoredW::Float(v)) if v == 1.5));
        assert_eq!(fields[5].point, Some(long_to_sortable_bytes(double_to_sortable_long(-2.0))));
        let e = parse_document(&m, "x", br#"{"f": "1e40"}"#, &SEQ).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "[float] supports only finite values, but got [Infinity]");
        assert!(java_float_literal("0x1p3").is_ok() && java_float_literal("0x1").is_err());
        assert!(java_parses_long("-5") && !java_parses_long("9223372036854775808") && !java_parses_long("+"));
    }

    #[test]
    fn java_number_preview() {
        assert_eq!(java_number_string("2e3", false), "2000.0");
        assert_eq!(java_number_string("-007", true), "-7");
    }

    #[test]
    fn sparse_vector_features() {
        let m = Mapping::parse(&serde_json::json!({"properties": {
            "a": {"type": "sparse_vector"}, "b": {"type": "sparse_vector", "store": false}
        }}))
        .unwrap();
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parse = |doc: &str| parse_document(&m, "1", doc.as_bytes(), &seq);
        let features = |doc: &str, field: &str| -> Vec<(String, f32, bool)> {
            parse(doc)
                .unwrap()
                .fields
                .iter()
                .filter(|f| f.name == field)
                .filter_map(|f| match &f.invert {
                    Some((IndexOptions::DocsAndFreqs, true, InvertValue::Feature { term, freq })) => Some((
                        String::from_utf8(term.clone()).unwrap(),
                        decode_feature_value(*freq),
                        f.term_vectors.store,
                    )),
                    _ => None,
                })
                .collect()
        };
        // a repeated feature keeps its largest weight; null weights are
        // skipped; a stored field keeps term vectors
        assert_eq!(
            features(r#"{"a": [{"x": 1, "y": null}, {"x": 3, "z": "0.5"}], "b": {"x": 2}}"#, "a"),
            vec![("x".to_string(), 3.0, true), ("z".to_string(), 0.5, true)]
        );
        assert_eq!(features(r#"{"b": {"x": 2}}"#, "b"), vec![("x".to_string(), 2.0, false)]);
        // the field is named in _field_names, an empty object too
        let parsed = parse(r#"{"a": {}}"#).unwrap();
        assert!(parsed.fields.iter().any(|f| f.name == "_field_names"
            && matches!(&f.invert, Some((_, _, InvertValue::Term(t))) if t == b"a")));
        // failures reach DocumentParser unwrapped, at the token they stood on
        let reason = |doc: &str| parse(doc).unwrap_err().reason;
        assert_eq!(
            reason(r#"{"a": 5}"#),
            "[1:7] failed to parse: [sparse_vector] fields must be json objects, expected a START_OBJECT but got: VALUE_NUMBER"
        );
        assert_eq!(reason(r#"{"a": {"x": "abc"}}"#), "[1:13] failed to parse: For input string: \"abc\"");
        assert_eq!(
            reason(r#"{"a": {"x": [1]}}"#),
            "[1:13] failed to parse: [sparse_vector] fields take hashes that map a feature to a strictly positive float, but got unexpected token START_ARRAY"
        );
        assert_eq!(
            reason(r#"{"a": {"x": 0}}"#),
            "[1:13] failed to parse: featureValue must be a positive normal float, got: 0.0 for feature x on field a which is less than the minimum positive normal float: 1.1754944E-38"
        );
    }
    #[test]
    fn routing_goes_to_sorted_doc_values_when_the_mapping_asks() {
        let names_routing = |fields: &[DocField]| {
            fields.iter().any(|f| {
                f.name == "_field_names" && matches!(&f.invert, Some((_, _, InvertValue::Term(t))) if t == b"_routing")
            })
        };
        // RoutingFieldMapper by default: StringField(Store.YES) and its
        // _field_names entry
        let parsed = parse_routed_document(&mapping(json!({})), Some("1"), Some("r"), b"{}", &SEQ).unwrap();
        let f = parsed.fields.iter().find(|f| f.name == "_routing").unwrap();
        assert!(f.stored.is_some() && f.invert.is_some() && f.doc_value.is_none());
        assert!(names_routing(&parsed.fields));
        // with doc_values: SortedDocValuesField.indexedField only
        let dv = mapping(json!({"_routing": {"doc_values": true}}));
        let parsed = parse_routed_document(&dv, Some("1"), Some("r"), b"{}", &SEQ).unwrap();
        let f = parsed.fields.iter().find(|f| f.name == "_routing").unwrap();
        assert!(f.stored.is_none() && f.invert.is_none() && f.dv_skip_index);
        assert!(matches!(&f.doc_value, Some(DocValue::Sorted(v)) if v == b"r"));
        assert!(!names_routing(&parsed.fields));
        // the mapping shows the parameter where it differs from its default
        let source = String::from_utf8(crate::mapping_source::mapping_source_bytes(&dv)).unwrap();
        assert!(source.contains(r#""_routing":{"doc_values":true}"#), "{source}");
        let off = mapping(json!({"_routing": {"doc_values": false}}));
        assert!(!String::from_utf8(crate::mapping_source::mapping_source_bytes(&off)).unwrap().contains("_routing"));
    }

    #[test]
    fn field_aliases_take_no_values() {
        let m = mapping(json!({"properties": {
            "k": {"type": "keyword"}, "a": {"type": "alias", "path": "k"}, "t": {"type": "text", "copy_to": "a"}
        }}));
        let reason = |doc: &str| parse_document(&m, "1", doc.as_bytes(), &SEQ).unwrap_err().reason;
        assert_eq!(reason(r#"{"a": "x"}"#), "[1:7] Cannot write to a field alias [a].");
        assert_eq!(reason(r#"{"a": [null, "x"]}"#), "[1:8] Cannot write to a field alias [a].");
        assert_eq!(reason(r#"{"t": "x"}"#), "[1:7] Cannot copy to a field alias [a].");
        // an empty array has no element to parse
        assert!(parse_document(&m, "1", br#"{"a": []}"#, &SEQ).is_ok());
    }

    #[test]
    fn keyword_ignore_above_copies_in_binary_doc_values() {
        let mut m = mapping(json!({"properties": {"k": {"type": "keyword", "ignore_above": 5}}}));
        m.mode.ts_doc_values_format = true;
        m.source.mode = crate::mapping::SourceMode::Synthetic;
        m.apply_index_defaults();
        let parsed = parse_document(&m, "1", br#"{"k": ["longer2", "ok", "longer1", "longer2"]}"#, &SEQ).unwrap();
        let doc_value = |name: &str| parsed.fields.iter().find(|f| f.name == name).and_then(|f| f.doc_value.clone());
        // SeparateCount values, sorted, duplicates kept; no stored copy
        assert!(matches!(doc_value("k._original"), Some(DocValue::Binary(b)) if b == b"\x07longer1\x07longer2\x07longer2"));
        assert!(matches!(doc_value("k._original.counts"), Some(DocValue::Numeric(3))));
        assert!(parsed.fields.iter().all(|f| f.name != "k._original" || f.stored.is_none()));
        let source = crate::synthetic::SyntheticSource::new(&m)
            .unwrap()
            .synthesize(&crate::synthetic::DocView::from_fields(&parsed.fields))
            .unwrap();
        assert_eq!(String::from_utf8(source).unwrap(), r#"{"k":["ok","longer1","longer2","longer2"]}"#);
    }

    #[test]
    fn match_only_text_keeps_copies_for_synthetic_source() {
        let props = json!({"properties": {
            "a": {"type": "match_only_text", "doc_values": false},
            "b": {"type": "match_only_text", "doc_values": false, "fields": {"kw": {"type": "keyword", "ignore_above": 5}}}
        }});
        let doc = br#"{"a": ["lazy dog", "fox"], "b": ["abc", "quick brown fox"]}"#;
        for binary in [false, true] {
            let mut m = mapping(props.clone());
            m.mode.ts_doc_values_format = binary;
            m.source.mode = crate::mapping::SourceMode::Synthetic;
            m.apply_index_defaults();
            let parsed = parse_document(&m, "1", doc, &SEQ).unwrap();
            let copies = |name: &str| parsed.fields.iter().filter(|f| f.name == name).cloned().collect::<Vec<_>>();
            // every value of a, the value b's delegate drops
            if binary {
                assert!(matches!(&copies("a._original")[..], [f] if matches!(&f.doc_value, Some(DocValue::Binary(b)) if b == b"\x03fox\x08lazy dog")));
                // (one value: written bare, its count 1)
                assert!(matches!(&copies("b._original")[..], [f] if matches!(&f.doc_value, Some(DocValue::Binary(b)) if b == b"quick brown fox")));
            } else {
                let stored = |name: &str| copies(name).into_iter().map(|f| f.stored).collect::<Vec<_>>();
                assert!(matches!(&stored("a._original")[..], [Some(StoredW::Bin(x)), Some(StoredW::Bin(y))] if x == b"lazy dog" && y == b"fox"));
                assert!(matches!(&stored("b._original")[..], [Some(StoredW::Bin(x))] if x == b"quick brown fox"));
            }
            let source = crate::synthetic::SyntheticSource::new(&m)
                .unwrap()
                .synthesize(&crate::synthetic::DocView::from_fields(&parsed.fields))
                .unwrap();
            // the copies first, then the delegate's values
            let a = if binary { r#"["fox","lazy dog"]"# } else { r#"["lazy dog","fox"]"# };
            assert_eq!(String::from_utf8(source).unwrap(), format!(r#"{{"a":{a},"b":["quick brown fox","abc"]}}"#));
        }
    }

    #[test]
    fn text_fields_index_their_prefix_and_phrase_sub_fields() {
        let m = mapping(json!({"properties": {"t": {"type": "text", "index_prefixes": {"min_chars": 2, "max_chars": 3}, "index_phrases": true, "store": true}}}));
        let parsed = parse_document(&m, "1", br#"{"t": "A quick fox"}"#, &SEQ).unwrap();
        let names: Vec<&str> = parsed.fields.iter().map(|f| f.name.as_str()).filter(|n| n.starts_with('t')).collect();
        assert_eq!(names, ["t", "t._index_prefix", "t._index_phrase"]);
        let field = |name: &str| parsed.fields.iter().find(|f| f.name == name).unwrap();
        let terms = |name: &str| -> Vec<(String, u32)> {
            match &field(name).invert {
                Some((_, _, InvertValue::Tokens { tokens, .. })) => {
                    tokens.iter().map(|t| (String::from_utf8(t.term.clone()).unwrap(), t.position_increment)).collect()
                }
                other => panic!("{name}: {other:?}"),
            }
        };
        // the edge ngrams of min_chars to max_chars characters ("a" is too
        // short: its position goes to the next token)
        let s = |v: &[(&str, u32)]| v.iter().map(|(t, i)| (t.to_string(), *i)).collect::<Vec<_>>();
        assert_eq!(terms("t._index_prefix"), s(&[("qu", 2), ("qui", 0), ("fo", 1), ("fox", 0)]));
        assert_eq!(terms("t._index_phrase"), s(&[("a quick", 1), ("quick fox", 1)]));
        // the prefix field omits norms; both are stored as the field is
        assert_eq!(field("t._index_prefix").invert.as_ref().map(|i| i.1), Some(true));
        assert_eq!(field("t._index_phrase").invert.as_ref().map(|i| i.1), Some(false));
        assert!(field("t._index_prefix").stored.is_some() && field("t._index_phrase").stored.is_some());
    }

    #[test]
    fn search_as_you_type_indexes_shingles_and_prefixes() {
        let m = mapping(json!({"properties": {"s": {"type": "search_as_you_type", "max_shingle_size": 3, "store": true}}}));
        let parsed = parse_document(&m, "1", br#"{"s": "Quick brown fox"}"#, &SEQ).unwrap();
        let terms = |name: &str| -> Vec<String> {
            let f = parsed.fields.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("{name}"));
            match &f.invert {
                Some((_, _, InvertValue::Tokens { tokens, .. })) => tokens.iter().map(|t| String::from_utf8(t.term.clone()).unwrap()).collect(),
                other => panic!("{name}: {other:?}"),
            }
        };
        let norms = |name: &str| parsed.fields.iter().find(|f| f.name == name).and_then(|f| f.invert.as_ref()).map(|i| !i.1);
        assert_eq!(terms("s"), ["quick", "brown", "fox"]);
        assert_eq!(terms("s._2gram"), ["quick brown", "brown fox"]);
        assert_eq!(terms("s._3gram"), ["quick brown fox"]);
        // the largest shingles, completed by two trailing positions, and
        // their edge ngrams up to 20 characters (the originals kept)
        let prefixes = terms("s._index_prefix");
        for t in ["q", "qu", "quick brown fox", "b", "brown fox ", "f", "fox  "] {
            assert!(prefixes.iter().any(|p| p == t), "{t}: {prefixes:?}");
        }
        assert_eq!((norms("s"), norms("s._2gram"), norms("s._index_prefix")), (Some(true), Some(true), Some(false)));
        // only the root is stored
        let stored = |name: &str| parsed.fields.iter().any(|f| f.name == name && f.stored.is_some());
        assert!(stored("s") && !stored("s._2gram") && !stored("s._3gram") && !stored("s._index_prefix"));
    }
}
