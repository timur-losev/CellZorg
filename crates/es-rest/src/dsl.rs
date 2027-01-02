// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/RoutingFieldMapper.java (RoutingFieldType.termQuery,
//     termsQuery), index/mapper/SliceIdFieldMapper.java (SliceIdFieldType.termsQuery)
//   server/src/main/java/org/elasticsearch/search/SearchService.java (ALLOW_EXPENSIVE_QUERIES), index/mapper/
//     {StringFieldType,MappedFieldType,TextFamilyFieldType}.java and index/query/{NestedQueryBuilder,
//     SearchExecutionContext}.java (allowExpensiveQueries and its refusals)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (Builder.build: the subfields' search analyzers)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/{RankFeatureFieldMapper,
//     RankFeaturesFieldMapper,RankFeatureMetaFieldMapper}.java (termQuery, existsQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldTypeLookup.java (pass-through aliases resolved to their source field)
//   server/src/main/java/org/elasticsearch/index/query/SearchExecutionContext.java (defaultFields,
//     nowInMillis)
//   server/src/main/java/org/elasticsearch/index/query/{BoolQueryBuilder,
//   TermQueryBuilder,TermsQueryBuilder,MatchQueryBuilder,MatchPhraseQueryBuilder,
//   RangeQueryBuilder,MatchAllQueryBuilder,MatchNoneQueryBuilder,
//   IdsQueryBuilder,ExistsQueryBuilder,NestedQueryBuilder,Operator,
//   ConstantScoreQueryBuilder,DisMaxQueryBuilder}.java
//   server/src/main/java/org/elasticsearch/index/query/AbstractQueryBuilder.java
//     (toQuery: the BoostQuery a boost wraps around, the named query it
//     registers; boost, checkNegativeBoost)
//   server/src/main/java/org/elasticsearch/index/query/SearchExecutionContext.java
//     (toQuery: "failed to create query")
//   server/src/main/java/org/elasticsearch/index/query/QueryRewriteContext.java
//     (getFieldType, failIfFieldMappingNotFound)
//   server/src/main/java/org/elasticsearch/index/query/support/NestedScope.java (nearestAncestorOf)
//   server/src/main/java/org/elasticsearch/index/query/InnerHitBuilder.java (PARSER, setFrom, setSize)
//   server/src/main/java/org/elasticsearch/index/query/InnerHitContextBuilder.java (extractInnerHits)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedLookup.java (getNestedParent)
//   server/src/main/java/org/elasticsearch/index/mapper/MappedFieldType.java (existsQuery,
//     termsQuery, defaultTermsQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/DateFieldMapper.java (rangeQuery, isFieldWithinQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldTypeLookup.java (getMatchingFieldNames, sourcePaths)
//   server/src/main/java/org/elasticsearch/index/mapper/{SourceFieldMapper,FieldNamesFieldMapper,IndexFieldMapper,
//   RoutingFieldMapper,SeqNoFieldMapper,VersionFieldMapper,IgnoredFieldMapper}.java
//     (the metadata field types' existsQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/{ConstantFieldType,IndexFieldMapper,
//     IndexModeFieldMapper}.java, index/query/{QueryRewriteContext,SearchIndexNameMatcher}.java
//     (the constant field types' queries, indexMatches)
//   server/src/main/java/org/elasticsearch/common/lucene/search/Queries.java
//   server/src/main/java/org/elasticsearch/search/DefaultSearchContext.java
//     (preProcess: the alias filter built after the named queries are copied)
//   server/src/main/java/org/elasticsearch/index/mapper/IdFieldMapper.java
//     (AbstractIdFieldType.termsQuery / termQuery)
//   server/src/main/java/org/elasticsearch/indices/IndicesModule.java
//     (initBuiltInMetadataMappers: the metadata field names)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (getMaxResultWindow,
//     getMaxTermsCount, getMaxRegexLength: the limits a query reads as it is built)
//   server/src/main/java/org/elasticsearch/index/mapper/{TextFieldMapper,BooleanFieldMapper,
//     KeywordFieldMapper}.java (the term queries of a field that indexes no terms;
//     BooleanFieldType.termsQuery; KeywordFieldType.indexedValueForSearch)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (MatchOnlyTextFieldType: the queries of a field that indexes no terms, answersTextQueryFromValues)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
//   server/src/main/java/org/elasticsearch/index/search/MatchQueryParser.java (getAnalyzer, parse:
//     the keyword analyzer's single term, the term queries of other analyzers' tokens)
//   server/src/main/java/org/elasticsearch/index/mapper/SimpleMappedFieldType.java
//     (rangeQuery: no relation, the time zone and format ignored; the default refusal)
//   server/src/main/java/org/elasticsearch/index/mapper/{TimeSeriesIdFieldMapper,
//     TimeSeriesRoutingHashFieldMapper,BinaryFieldMapper,AbstractGeometryFieldMapper,
//     vectors/DenseVectorFieldMapper}.java (termQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (SparseVectorFieldType
//     termQuery), server/src/main/java/org/elasticsearch/index/mapper/MappedFieldType.java (termsQuery,
//     defaultTermsQuery)
//   server/src/main/java/org/elasticsearch/search/SearchModule.java,
//   modules/{parent-join,percolator,mapper-extras,bitmap}: the registered
//     query names
//   server/src/main/java/org/elasticsearch/index/mapper/UnsearchableFieldType.java (query failures, existsQuery)
//   server/src/main/java/org/elasticsearch/index/mapper/SeqNoFieldMapper.java (UNSEARCHABLE)
//
// Query DSL subset -> Lucene query tree, building exactly what ES builds:
// empty bool -> MatchAllDocs; purely negative bool -> + MatchAllDocs FILTER
// (fixNegativeQueryIfNeeded); match on text -> analyzed term / boolean
// (operator or|and); term on numbers -> exact point range; terms on
// keywords -> TermInSet (constant score); range on long/int -> point range;
// a boost other than 1 -> BoostQuery around what the query builds (not
// around match_none).
// Field types come from the index mapping (persisted cluster state); only
// the explicit name=dir serving mode falls back to inferring them from
// Lucene field infos. Text analysis is the standard analyzer restricted to
// ASCII alphanumeric input (explicit error otherwise).

use std::sync::Arc;

use core_analysis_lucene::Analyzer;
use es_data::analysis::{IndexAnalyzers, NamedAnalyzer, Resolved};
use es_data::java_time::TimeZone;
use es_data::mapping::Echo;
use core_codec_lucene::field_infos::{DocValuesType, IndexOptions};
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::{BinarySplit, DvMatcher, Query};
use serde_json::Value;

use crate::multi_term::{failed, field_lookup, Lookup};
pub use crate::number_query::NumberType;

/// IndicesModule.initBuiltInMetadataMappers: every metadata field a 9.6.0
/// index has, and `_feature`, which the mapper-extras module adds
/// (MapperExtrasPlugin: RankFeatureMetaFieldMapper). `_id` is queryable
/// here; a query on any other one is refused explicitly (they are not in
/// the mapping's properties, and treating them as unmapped would silently
/// match nothing).
const METADATA_FIELDS: &[&str] = &[
    "_ignored",
    "_id",
    "_routing",
    "_tsid",
    "_ts_routing_hash",
    "_slice_key",
    "_index",
    "_index_mode",
    "_source",
    "_ignored_source",
    "_nested_path",
    "_version",
    "_seq_no",
    "_doc_count",
    "_data_stream_timestamp",
    "_unmapped",
    "_field_names",
    "_feature",
];

/// The query names SearchModule and the bundled modules register: a name
/// among them that the translator does not implement is refused as not
/// supported, not as unknown. (Names registered only by x-pack plugins
/// cannot be listed from this repository's sources; they answer as
/// unknown.)
const REGISTERED_QUERIES: &[&str] = &[
    "bitmap_terms",
    "bool",
    "boosting",
    "combined_fields",
    "constant_score",
    "dense_vector",
    "dis_max",
    "distance_feature",
    "exact_knn",
    "exists",
    "field_masking_span",
    "function_score",
    "fuzzy",
    "geo_bounding_box",
    "geo_distance",
    "geo_shape",
    "has_child",
    "has_parent",
    "ids",
    "intervals",
    "knn",
    "knn_score_doc",
    "match",
    "match_all",
    "match_bool_prefix",
    "match_none",
    "match_phrase",
    "match_phrase_prefix",
    "more_like_this",
    "multi_match",
    "nested",
    "parent_id",
    "percolate",
    "prefix",
    "query_string",
    "random_sampling",
    "range",
    "rank_feature",
    "regexp",
    "script",
    "script_score",
    "simple_query_string",
    "span_containing",
    "span_field_masking",
    "span_first",
    "span_gap",
    "span_multi",
    "span_near",
    "span_not",
    "span_or",
    "span_term",
    "span_within",
    "term",
    "terms",
    "terms_set",
    "wildcard",
    "wrapper",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldKind {
    /// the `_id` metadata field: terms are Uid.encodeId bytes
    Id,
    Text,
    Keyword,
    /// a numeric field type indexed with points
    Number(NumberType),
    Boolean,
    /// ES `date` and `date_nanos`: epoch millis or nanos (the resolution)
    /// in 1D long points, and the field's formatter (its `format` with its
    /// `locale`)
    Date(&'static es_data::date::DateFormatter, es_data::date::Resolution),
    /// ES `ip`: 16-byte InetAddressPoint points (ip_query.rs)
    Ip,
    /// a key of a flattened field (`root.key`, KeyedFlattenedFieldType):
    /// queries run against the root's keyed field (flattened_query.rs)
    FlattenedKeyed,
    /// the range field types (RangeFieldType, range_query.rs) and a
    /// date_range's formatter (the default one for the other types)
    Range(es_data::range::RangeType, &'static es_data::date::DateFormatter),
    /// a runtime field (AbstractScriptFieldType) of the mapping or the
    /// request: its values computed per document (runtime_fields.rs)
    Runtime(es_data::mapping::runtime::RuntimeType),
    Unmapped,
    Unsupported,
}

/// How MappedFieldType.existsQuery finds the docs of a field: a
/// FieldExistsQuery when the field has doc values, or indexed terms with
/// norms; otherwise a term of the `_field_names` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExistsVia {
    FieldExists,
    FieldNames,
    /// RootFlattenedFieldType: a FieldExistsQuery of the keyed field
    FlattenedRoot,
    /// RankFeatureFieldType: the term of the field's name in `_feature`
    FeatureTerm,
    /// RankFeaturesFieldType: an IllegalArgumentException
    Refused,
}

/// A mapped field (an entry of MappingLookup's field types): its query
/// kind, how `exists` finds it, for text fields the analyzers of its
/// TextSearchInfo, whether it indexes terms (or points) and has doc
/// values, and its type's name (MappedFieldType.typeName; empty when not
/// known, a field inferred from field infos).
#[derive(Debug, Clone, PartialEq)]
pub struct MappedField {
    pub kind: FieldKind,
    pub exists: ExistsVia,
    pub search_analyzer: Analyzer,
    pub search_quote_analyzer: Analyzer,
    /// the search and search quote analyzers' streams carry a
    /// DisableGraphAttribute
    pub search_disables_graph: bool,
    pub quote_disables_graph: bool,
    /// a keyword field's search and quote analyzers when they are not
    /// Lucene.KEYWORD_ANALYZER (a normalizer, or the whitespace analyzer
    /// of split_queries_on_whitespace)
    pub keyword_search: Option<Arc<NamedAnalyzer>>,
    pub keyword_quote: Option<Arc<NamedAnalyzer>>,
    /// a text field's search analyzer as the index names it (its
    /// normalize() included: TextSearchInfo.searchAnalyzer)
    pub search_named: Option<Arc<NamedAnalyzer>>,
    pub indexed: bool,
    pub doc_values: bool,
    /// the field's doc values keep a skip index (IndexType.skippers:
    /// DateFieldType.hasDocValuesSkipper)
    pub dv_skipper: bool,
    pub type_name: &'static str,
    /// TextSearchInfo.hasPositions: a text field indexes positions (its
    /// index_options are positions or offsets)
    pub has_positions: bool,
    /// TextSearchInfo.similarity: the mapping names a similarity for the
    /// field
    pub similarity: bool,
    /// a text field with `fielddata: true`: its frequency filter
    /// (TextFieldType.fielddataBuilder's PagedBytesIndexFieldData)
    pub text_fielddata: Option<es_index::fielddata::FrequencyFilter>,
    /// a keyword field's values kept in ColumNAR binary doc values
    /// (KeywordFieldType.binaryQueries): how a document's blob reads as
    /// its values
    pub binary_split: Option<BinarySplit>,
    /// a flattened field: how the index keeps its doc values
    pub flattened: Option<es_data::mapping::FlattenedLayout>,
    /// TextFieldType.answersTextQueryFromValues: a text field indexing no
    /// terms in a strictly columnar index answers its text queries by
    /// analyzing the values its doc values keep
    pub values: Option<crate::reanalyzing::Values>,
    /// TextFieldType.answersFromValues of a field that indexes terms: a
    /// strictly columnar index's text field without positions
    pub positions_from_values: bool,
    /// such a field's values, which its interval queries reanalyze
    /// (TextFieldType.reanalyzeIntervals: ReanalyzingIntervalsSource)
    pub positions_values: Option<crate::reanalyzing::Values>,
    /// a match_only_text field (MatchOnlyTextFieldType)
    pub match_only_text: bool,
    /// a match_only_text field that indexes terms: how it confirms its
    /// phrases (MatchOnlyTextFieldType.toQuery)
    pub phrase_values: Option<crate::reanalyzing::PhraseValues>,
    /// a dense_vector field: its element type, dimensions and similarity
    /// (scripts read its vectors)
    pub dense_vector: Option<DenseVectorInfo>,
    /// a geo_point field that is a time_series index's position metric
    /// (its values source type is TimeSeriesValuesSourceType.POSITION)
    pub position_metric: bool,
    /// a rank_feature field's positive_score_impact
    pub positive_score_impact: bool,
    /// the analyzer the field indexes its values with (Mapper
    /// .indexAnalyzers, which MappingLookup.indexAnalyzer reads): a text
    /// field's analyzer, a keyword field's normalizer or the keyword
    /// analyzer; None for the field types that index none
    pub index_analyzer: Option<Analyzer>,
    /// a field of a search_as_you_type structure: the root or one of the
    /// subfields its queries are routed to
    pub sayt: Option<SaytField>,
    /// a text field's index_prefixes (min_chars, max_chars): its
    /// `._index_prefix` sub-field (TextFieldType.prefixFieldType)
    pub index_prefixes: Option<(i32, i32)>,
    /// a text field's index_phrases: its `._index_phrase` sub-field
    pub index_phrases: bool,
    /// an integer or long field's index_terms (NumberFieldType
    /// .isIndexedWithTerms): sortable-bytes terms in place of points
    pub index_terms: bool,
    /// a field without doc values: what a script's field API reads of it
    /// from the source (fielddataBuilder for FielddataOperation.SCRIPT)
    pub(crate) script_source: Option<crate::fetch_fields::ScriptSource>,
    /// a field without doc values in an index with synthetic source: what
    /// a script's field API reads of it instead
    pub(crate) script_synthetic: Option<crate::fetch_fields::SyntheticRead>,
}

/// The fields of a search_as_you_type structure
/// (SearchAsYouTypeFieldMapper).
#[derive(Debug, Clone, PartialEq)]
pub enum SaytField {
    /// SearchAsYouTypeFieldType: shingle subfields of sizes 2 up to
    /// max_shingle_size
    Root { max_shingle_size: u32 },
    /// ShingleFieldType: `{parent}._{size}gram`
    Shingle { parent: String, size: u32 },
    /// PrefixFieldType: `{parent}._index_prefix`
    Prefix { parent: String },
}

impl SaytField {
    /// The search_as_you_type field the structure belongs to.
    pub fn parent<'a>(&'a self, field: &'a str) -> &'a str {
        match self {
            SaytField::Root { .. } => field,
            SaytField::Shingle { parent, .. } | SaytField::Prefix { parent } => parent,
        }
    }
}

/// The parameters of a dense_vector field a script reads its vectors by.
#[derive(Debug, Clone, PartialEq)]
pub struct DenseVectorInfo {
    pub element: es_data::mapping::dense_vector::ElementType,
    pub dims: Option<i32>,
    pub similarity: Option<es_data::mapping::dense_vector::VectorSimilarity>,
    pub indexed: bool,
}

impl MappedField {
    pub fn new(kind: FieldKind, exists: ExistsVia) -> Self {
        MappedField {
            kind,
            exists,
            search_analyzer: Analyzer::Standard,
            search_quote_analyzer: Analyzer::Standard,
            search_disables_graph: false,
            quote_disables_graph: false,
            keyword_search: None,
            keyword_quote: None,
            search_named: None,
            indexed: true,
            doc_values: true,
            type_name: "",
            dv_skipper: false,
            has_positions: true,
            similarity: false,
            text_fielddata: None,
            binary_split: None,
            flattened: None,
            values: None,
            positions_from_values: false,
            positions_values: None,
            match_only_text: false,
            phrase_values: None,
            dense_vector: None,
            position_metric: false,
            positive_score_impact: true,
            index_analyzer: None,
            sayt: None,
            index_prefixes: None,
            index_phrases: false,
            index_terms: false,
            script_source: None,
            script_synthetic: None,
        }
    }
}

/// The names of the field types a mapping served here holds.
const TYPE_NAMES: &[&str] = &[
    "text", "keyword", "long", "integer", "short", "byte", "double", "float", "half_float", "date", "date_nanos",
    "boolean", "ip", "binary", "geo_point", "dense_vector", "flattened", "integer_range", "long_range", "float_range",
    "double_range", "date_range", "ip_range", "match_only_text", "sparse_vector", "rank_feature", "rank_features",
    "scaled_float", "search_as_you_type", "prefix", "join", "parent", "percolator", "murmur3", "annotated_text",
];

/// A nested object's includes, as its mapping source shows them (the
/// values NestedObjectMapper.Builder.build settled on).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NestedInfo {
    pub include_in_parent: bool,
    pub include_in_root: bool,
}

/// Full field path -> mapped field (a map of them), the nested objects
/// by path (NestedLookup), and the index settings a query reads as it is
/// built (SearchExecutionContext.getIndexSettings).
/// A mapping's synthetic source loader, shared (equal when the same).
#[derive(Debug, Clone)]
pub struct SyntheticLoader(pub Arc<es_data::synthetic::SyntheticSource>);

impl PartialEq for SyntheticLoader {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FieldMap {
    fields: std::collections::BTreeMap<String, MappedField>,
    /// QueryRewriteContext.mapUnmappedFieldAsString (a percolator field's
    /// queries with index.percolator.map_unmapped_fields_as_text): the
    /// text field type an unmapped name reads as
    pub(crate) unmapped_text: Option<Arc<MappedField>>,
    pub nested: std::collections::BTreeMap<String, NestedInfo>,
    /// the index's join field and its relations (Joiner.getJoiner)
    pub(crate) join: Option<crate::join_query::JoinInfo>,
    pub limits: QueryLimits,
    /// a time_series index: only its mappings hold the _tsid and
    /// _ts_routing_hash field types (IndexMode.TIME_SERIES)
    pub time_series: bool,
    /// IndexSortConfig's primary sort field (SearchExecutionContext
    /// .indexSortedOnField), if the index is sorted
    pub primary_sort: Option<String>,
    /// SearchExecutionContext.dimensionFields: the field mappers whose type
    /// is a dimension (MappedFieldType.isDimension), by name
    pub dimensions: Vec<String>,
    /// ProvidedIdFieldMapper Mode.COLUMNAR: _id has binary doc values
    pub columnar_id: bool,
    /// RoutingFieldMapper with doc values: _routing in sorted doc values
    pub routing_doc_values: bool,
    /// IndexSettings.isSliceEnabled: _id is SliceIdFieldMapper's, and a
    /// term query on _routing reads _slice_key
    pub slice_enabled: bool,
    /// IndexSettings.sequenceNumbersDisabled: _seq_no is
    /// SeqNoFieldMapper.UNSEARCHABLE
    pub seq_no_disabled: bool,
    /// the index's runtime fields, the request's runtime_mappings over
    /// them (MappingLookup's runtime field types)
    pub runtime: std::collections::BTreeMap<String, Arc<crate::runtime_fields::RuntimeFieldType>>,
    /// the lookup runtime fields among them (LookupRuntimeFieldType: no
    /// script; a plain MappedFieldType whose values the fetch looks up)
    pub lookup: std::collections::BTreeMap<String, Arc<es_data::mapping::runtime::LookupParams>>,
    /// SourceFieldMapper.isStored: a runtime field reads the stored source
    pub source_stored: bool,
    /// the index's synthetic source loader (MappingLookup.newSourceLoader),
    /// which rebuilds the source a runtime field reads when it is not
    /// stored; none when the source is stored, or when this node cannot
    /// rebuild it
    pub synthetic_source: Option<SyntheticLoader>,
    /// SearchExecutionContext.defaultFields in a strictly columnar index:
    /// the all-fields wildcard index.query.default_field expanded to the
    /// fields with terms or points
    pub columnar_default_fields: Option<Vec<String>>,
    /// the index's analyzers (SearchExecutionContext.getIndexAnalyzers)
    pub analyzers: Arc<IndexAnalyzers>,
    /// SearchExecutionContext.getClient: the node a query fetches other
    /// documents from (more_like_this's liked documents)
    pub client: crate::node_client::NodeClient,
    /// a query is parsed only, not built against an index: every field,
    /// metadata ones included, reads as unmapped, so that only what
    /// QueryBuilder.fromXContent rejects fails (the field caps index
    /// filter, which Elasticsearch parses on the coordinator and only
    /// rewrites)
    pub parse_only: bool,
    /// the body is parsed on the coordinator before any index is
    /// resolved (RestSearchAction: SearchSourceBuilder.parseXContent):
    /// no mapping is at hand, and a query whose build raises a shard's
    /// failure other than a query_shard_exception (function_score's
    /// unknown decay field) leaves its build to the shards
    pub coordinator: bool,
    /// FieldTypeLookup's pass-through aliases: a name reaching a passed
    /// through field (the alias, its full path)
    pub aliases: std::collections::BTreeMap<String, String>,
    /// the index's name (SearchExecutionContext.index), empty when not
    /// known
    pub index_name: String,
    /// the index's uuid (with its name, Index.toString's `[name/uuid]`),
    /// empty when not known
    pub index_uuid: String,
    /// IndexMode.getName of the index's mode (the `_index_mode` field
    /// type's constant), empty when not known
    pub index_mode: &'static str,
    /// SearchExecutionContext.nowInMillis: the current time the request
    /// fixed when it started, which "now" in date math reads; None where
    /// a query is built outside a request that fixes one (date math with
    /// "now" is then refused)
    pub now_millis: Option<i64>,
    /// SearchExecutionContext.nowInMillisUsed: whether a query built
    /// against these types read `now_millis` (isCacheable is then false)
    pub now_used: NowUsed,
    /// Build the wrappers Elasticsearch's queries carry that only the
    /// percolator's QueryAnalyzer tells apart from the query they wrap
    /// (the searcher rewrites them away): a date range that reads `now`
    /// as DateRangeIncludingNowQuery (DateFieldType.handleNow)
    pub analysis_wrappers: bool,
    /// PercolateSearchExecutionContext.fieldExistsInIndex: every field
    /// may exist in the index, so field patterns expand to every mapped
    /// field whatever the segments hold (a stored query's fields may hold
    /// no terms yet)
    pub all_fields_exist: bool,
    /// FieldTypeLookup.fullSubfieldNameToParentPath: a multi-field's
    /// parent, whose source path it reads
    pub subfield_parents: std::collections::BTreeMap<String, String>,
    /// FieldTypeLookup.fieldToCopiedFields: the fields that copy_to a
    /// field, in mapping order
    pub copied_from: std::collections::BTreeMap<String, Vec<String>>,
}

/// Whether the current time was read, shared by the copies of the field
/// types one request builds its queries against. Compared as always
/// equal: it is a record of what building did, not part of the types.
#[derive(Debug, Clone, Default)]
pub struct NowUsed(Arc<std::sync::atomic::AtomicBool>);

impl NowUsed {
    /// isCacheable is false from now on (`now` was read, or
    /// SearchExecutionContext.compile met a script whose result is not
    /// deterministic: failIfFrozen)
    pub(crate) fn mark(&self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn get(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl PartialEq for NowUsed {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// The search limits of an index (index.max_result_window,
/// index.max_terms_count).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QueryLimits {
    pub max_result_window: usize,
    pub max_terms_count: usize,
    /// index.max_docvalue_fields_search
    pub max_docvalue_fields: usize,
    /// index.max_regex_length
    pub max_regex_length: usize,
    /// index.query_string.lenient
    pub query_string_lenient: bool,
    /// index.highlight.max_analyzed_offset
    pub highlight_max_analyzed_offset: i32,
    /// index.highlight.max_number_of_fragments
    pub highlight_max_fragments: i32,
    /// index.highlight.weight_matches_mode.enabled
    pub highlight_weight_matches: bool,
    /// index.max_slices_per_scroll
    pub max_slices_per_scroll: usize,
    /// index.max_rescore_window
    pub max_rescore_window: usize,
    /// index.version.created (IndexSettings.getIndexVersionCreated)
    pub version_created: i32,
    /// search.allow_expensive_queries, the cluster's
    /// (SearchExecutionContext.allowExpensiveQueries)
    pub allow_expensive_queries: bool,
    /// search.aggs.rewrite_to_filter_by_filter, the cluster's
    /// (AggregationContext.enableRewriteToFilterByFilter)
    pub rewrite_to_filter_by_filter: bool,
    /// index.query.parse.allow_unmapped_fields
    /// (IndexSettings.isDefaultAllowUnmappedFields)
    pub allow_unmapped_fields: bool,
}

impl Default for QueryLimits {
    /// IndexSettings' defaults
    fn default() -> Self {
        QueryLimits {
            max_result_window: 10_000,
            max_terms_count: 65_536,
            max_docvalue_fields: 100,
            max_regex_length: 1_000,
            query_string_lenient: false,
            highlight_max_analyzed_offset: 1_000_000,
            highlight_max_fragments: 10_000,
            highlight_weight_matches: true,
            max_slices_per_scroll: 1_024,
            max_rescore_window: 10_000,
            version_created: es_codec::index_metadata::INDEX_VERSION_CURRENT,
            allow_expensive_queries: true,
            rewrite_to_filter_by_filter: true,
            allow_unmapped_fields: true,
        }
    }
}

impl FieldMap {
    pub fn new() -> Self {
        Self::default()
    }

    /// FieldTypeLookup.sourcePaths: a multi-field reads its parent's path;
    /// a field that others copy_to reads itself and them (Elasticsearch
    /// keeps them in a Set.copyOf, whose order is salted per JVM start:
    /// here the field first, then its sources in mapping order, as
    /// DIVERGENCES D-0057 records); any other field its own path.
    pub fn source_paths(&self, field: &str) -> Vec<String> {
        // (one level: a search_as_you_type multi-field's own subfields
        // read the multi-field's path, which the source does not hold)
        let resolved = self.subfield_parents.get(field).map_or(field, String::as_str);
        let mut paths = vec![resolved.to_string()];
        if let Some(sources) = self.copied_from.get(resolved) {
            paths.extend(sources.iter().filter(|s| *s != resolved).cloned());
        }
        paths
    }

    /// The empty mapping a body is parsed against on the coordinator
    pub fn coordinator() -> Self {
        FieldMap { coordinator: true, ..Self::default() }
    }
}

impl std::ops::Deref for FieldMap {
    type Target = std::collections::BTreeMap<String, MappedField>;
    fn deref(&self) -> &Self::Target {
        &self.fields
    }
}

impl std::ops::DerefMut for FieldMap {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.fields
    }
}

/// Where field types come from.
pub enum FieldTypes<'a> {
    /// flattened mapping (or field infos, name=dir serving mode)
    Mapping(&'a FieldMap),
}

impl FieldTypes<'_> {
    /// SearchExecutionContext.nowInMillis, when the request fixed it;
    /// reading it makes the request uncacheable (nowInMillisUsed).
    pub fn now_millis(&self) -> Option<i64> {
        let FieldTypes::Mapping(m) = self;
        if m.now_millis.is_some() {
            m.now_used.mark();
        }
        m.now_millis
    }

    pub fn kind(&self, field: &str) -> FieldKind {
        let FieldTypes::Mapping(m) = self;
        if m.parse_only {
            return FieldKind::Unmapped;
        }
        if field == "_id" {
            return FieldKind::Id;
        }
        if self.is_metadata(field) {
            return FieldKind::Unsupported;
        }
        // a pass-through alias reaches its field's type; the queries that
        // do not resolve it (FieldTypes::resolve) refuse it
        if m.aliases.contains_key(field) {
            return FieldKind::Unsupported;
        }
        match self {
            FieldTypes::Mapping(m) => m
                .get(field)
                .map(|f| f.kind)
                .or_else(|| self.flattened_key(field).map(|_| FieldKind::FlattenedKeyed))
                .or_else(|| self.unmapped_as_text(field).map(|f| f.kind))
                .unwrap_or(FieldKind::Unmapped),
        }
    }

    /// failIfFieldMappingNotFound with mapUnmappedFieldAsString: a name no
    /// field type has (no mapping, alias, metadata or flattened key) is a
    /// text field built with the index's analyzers
    fn unmapped_as_text(&self, field: &str) -> Option<&MappedField> {
        let FieldTypes::Mapping(m) = self;
        let text = m.unmapped_text.as_deref()?;
        let typed = m.parse_only
            || field == "_id"
            || self.is_metadata(field)
            || m.aliases.contains_key(field)
            || m.contains_key(field)
            || self.flattened_key(field).is_some();
        (!typed).then_some(text)
    }

    /// A murmur3 field (mapper-murmur3's Murmur3FieldType).
    pub(crate) fn is_murmur3(&self, field: &str) -> bool {
        self.mapped(field).is_some_and(|m| m.type_name == es_data::mapping::murmur3::MURMUR3)
    }

    /// The field a name reaches (FieldTypeLookup.get then
    /// MappedFieldType.name): a pass-through alias's field, else the name.
    pub fn resolve<'s>(&'s self, field: &'s str) -> &'s str {
        let FieldTypes::Mapping(m) = self;
        m.aliases.get(field).map_or(field, String::as_str)
    }

    /// FieldTypeLookup.getDynamicField: a key of a flattened field, under
    /// the first of the name's dot-prefixes that is one (a mapped name is
    /// never a key).
    pub(crate) fn flattened_key<'s>(&'s self, field: &'s str) -> Option<crate::flattened_query::KeyedField<'s>> {
        let FieldTypes::Mapping(m) = self;
        if m.parse_only || m.contains_key(field) || m.aliases.contains_key(field) {
            return None;
        }
        field.match_indices('.').find_map(|(i, _)| {
            // the dynamic field types hold the aliases of flattened fields
            // too, whose keys are keys of their fields
            let root = m.aliases.get(&field[..i]).map_or(&field[..i], String::as_str);
            m.get(root).filter(|f| f.type_name == "flattened").map(|f| crate::flattened_query::KeyedField {
                root,
                key: &field[i + 1..],
                indexed: f.indexed,
                doc_values: f.doc_values,
                split: f.flattened.and_then(crate::flattened_query::keyed_split),
                expensive_refused: !(m.parse_only || m.coordinator || m.limits.allow_expensive_queries),
            })
        })
    }

    pub fn limits(&self) -> QueryLimits {
        let FieldTypes::Mapping(m) = self;
        m.limits
    }

    /// QueryRewriteContext.getFieldType's failIfFieldMappingNotFound: with
    /// index.query.parse.allow_unmapped_fields false (the context takes
    /// the index's default), a name the mapping does not have fails the
    /// query instead of reaching no field type. The queries that only ask
    /// whether a field is mapped (exists, the multi-field text queries)
    /// do not go through it.
    pub(crate) fn require_mapped(&self, field: &str) -> Result<(), DslError> {
        let FieldTypes::Mapping(m) = self;
        if m.parse_only || m.limits.allow_unmapped_fields || self.kind(field) != FieldKind::Unmapped {
            return Ok(());
        }
        Err(err("query_shard_exception", no_field_mapping(field)))
    }

    /// SearchExecutionContext.allowExpensiveQueries: `refusal`'s
    /// ElasticsearchException when the cluster disallows the queries that
    /// read every document (none for a body parsed on the coordinator,
    /// which builds no query).
    pub(crate) fn check_expensive(&self, refusal: impl FnOnce() -> String) -> Result<(), DslError> {
        let FieldTypes::Mapping(m) = self;
        if m.parse_only || m.coordinator || m.limits.allow_expensive_queries {
            return Ok(());
        }
        Err(expensive::refused(refusal()))
    }

    /// SearchExecutionContext.getClient
    pub(crate) fn client(&self) -> &crate::node_client::NodeClient {
        let FieldTypes::Mapping(m) = self;
        &m.client
    }

    /// The index's runtime field of a name.
    pub(crate) fn is_runtime(&self, field: &str) -> bool {
        let FieldTypes::Mapping(m) = self;
        m.runtime.contains_key(field)
    }

    /// SearchExecutionContext.getIndexAnalyzers
    pub(crate) fn analyzers(&self) -> &IndexAnalyzers {
        let FieldTypes::Mapping(m) = self;
        &m.analyzers
    }

    /// The index is in the time_series mode.
    pub fn time_series(&self) -> bool {
        let FieldTypes::Mapping(m) = self;
        m.time_series
    }

    /// SearchExecutionContext.dimensionFields, by name
    pub(crate) fn dimensions(&self) -> &[String] {
        let FieldTypes::Mapping(m) = self;
        &m.dimensions
    }

    /// The index is slice-enabled (index.slice.enabled)
    pub fn slice_enabled(&self) -> bool {
        let FieldTypes::Mapping(m) = self;
        m.slice_enabled
    }

    /// The index keeps _id in binary doc values (ProvidedIdFieldMapper
    /// Mode.COLUMNAR)
    pub fn columnar_id(&self) -> bool {
        let FieldTypes::Mapping(m) = self;
        m.columnar_id
    }

    /// The default fields of a query that names none (parseFieldsAndWeights
    /// of SearchExecutionContext.defaultFields): `*`, or in a strictly
    /// columnar index the fields with terms or points. Either way the
    /// setting is the all-fields wildcard
    /// (hasAllFieldsWildcardDefaultField), which makes the query lenient
    /// unless it says otherwise.
    pub fn default_fields(&self) -> Vec<(String, f32)> {
        let FieldTypes::Mapping(m) = self;
        match &m.columnar_default_fields {
            Some(fields) => fields.iter().map(|f| (f.clone(), 1.0)).collect(),
            None => vec![("*".to_string(), 1.0)],
        }
    }

    /// A metadata field type of this index: _tsid and _ts_routing_hash
    /// exist only in time_series indices (elsewhere they are unmapped).
    pub(crate) fn is_metadata(&self, field: &str) -> bool {
        let FieldTypes::Mapping(m) = self;
        !m.parse_only
            && METADATA_FIELDS.contains(&field)
            && (self.time_series()
                || (field != es_data::document::TSID_FIELD && field != es_data::document::TS_ROUTING_HASH_FIELD))
    }

    /// A constant field type of this index (ConstantFieldType): `_index`
    /// and `_index_mode`.
    pub(crate) fn is_constant(&self, field: &str) -> bool {
        matches!(field, "_index" | "_index_mode") && self.is_metadata(field)
    }

    /// ConstantFieldType.matches: IndexFieldType lower-cases a
    /// case-insensitive pattern and resolves it as an index expression
    /// over the cluster state, matching when it reaches this index
    /// (QueryRewriteContext.indexMatches: SearchIndexNameMatcher);
    /// IndexModeFieldType simple-matches the mode's name.
    pub(crate) fn constant_matches(&self, field: &str, pattern: &str, case_insensitive: bool) -> Result<bool, DslError> {
        let FieldTypes::Mapping(m) = self;
        // a query parsed on the coordinator, before any index: the shards
        // build it against their index
        if m.coordinator {
            return Ok(false);
        }
        if field == "_index_mode" {
            if m.index_mode.is_empty() {
                return Err(unsupported("a query on the [_index_mode] field of this index is not supported yet"));
            }
            return Ok(match case_insensitive {
                true => crate::glob::glob_match(&pattern.to_lowercase(), &m.index_mode.to_lowercase()),
                false => crate::glob::glob_match(pattern, m.index_mode),
            });
        }
        let node = m.client.node().filter(|_| !m.index_name.is_empty());
        let Some(node) = node else {
            return Err(unsupported("a query on the [_index] field of an index given by its directory is not supported yet"));
        };
        let whole = |e: es_index::errors::EsException| DslError { exception: Some(Box::new(e)), ..err("exception", "") };
        let project = crate::resolver::Project::from_node(&node).map_err(whole)?;
        let pattern = if case_insensitive { pattern.to_ascii_lowercase() } else { pattern.to_string() };
        crate::can_match::index_expression_matches(&project, &m.index_name, &pattern).map_err(whole)
    }

    /// ConstantFieldType's queries: match_all when the constant matches
    /// the pattern, else match_none.
    pub(crate) fn constant_query(&self, field: &str, pattern: &str, case_insensitive: bool) -> Result<Query, DslError> {
        Ok(if self.constant_matches(field, pattern, case_insensitive)? { Query::MatchAll } else { Query::MatchNone })
    }

    pub(crate) fn mapped(&self, field: &str) -> Option<&MappedField> {
        let FieldTypes::Mapping(m) = self;
        m.get(field).or_else(|| self.unmapped_as_text(field))
    }

    /// MappingLookup.hasMappings: the index maps fields
    pub(crate) fn has_mappings(&self) -> bool {
        let FieldTypes::Mapping(m) = self;
        !m.fields.is_empty()
    }

    /// SearchExecutionContext.isFieldMapped (a pass-through alias is one
    /// of FieldTypeLookup's names)
    pub fn is_field_mapped(&self, field: &str) -> bool {
        let FieldTypes::Mapping(m) = self;
        self.mapped(field).is_some() || self.flattened_key(field).is_some() || (!m.parse_only && m.aliases.contains_key(field))
    }

    /// NestedLookup != NestedLookup.EMPTY
    pub fn has_nested(&self) -> bool {
        let FieldTypes::Mapping(m) = self;
        !m.nested.is_empty()
    }

    /// The integer, long and date types' range queries over a field with
    /// doc values where SearchExecutionContext.canUseIndexSortRangeQuery
    /// (the index sorted first on the field, no nested mappings): an
    /// IndexSortSortedNumericDocValuesRangeQuery around the range over
    /// points or doc values; any other query as it is.
    pub(crate) fn index_sort_range(&self, field: &str, q: Query) -> Query {
        let FieldTypes::Mapping(m) = self;
        let sorted = m.primary_sort.as_deref() == Some(field) && !self.has_nested();
        if !sorted || !self.mapped(field).is_some_and(|f| f.doc_values) {
            return q;
        }
        let (lo, hi) = match &q {
            Query::IntRange { lo, hi, .. } => (*lo as i64, *hi as i64),
            Query::LongRange { lo, hi, .. } | Query::SortedNumericRange { lo, hi, .. } => (*lo, *hi),
            _ => return q,
        };
        Query::IndexSortRange { field: field.into(), lo, hi, fallback: Box::new(q) }
    }

    /// The nested object at `path` (NestedLookup.getNestedMappers().get)
    pub fn nested(&self, path: &str) -> Option<&NestedInfo> {
        let FieldTypes::Mapping(m) = self;
        m.nested.get(path)
    }

    /// NestedLookup.getNestedParent: the longest nested path the field
    /// sits under.
    pub fn nested_parent(&self, field: &str) -> Option<&str> {
        let FieldTypes::Mapping(m) = self;
        m.nested
            .keys()
            .filter(|p| field.len() > p.len() && field.starts_with(p.as_str()) && field.as_bytes()[p.len()] == b'.')
            .max_by_key(|p| p.len())
            .map(String::as_str)
    }

    /// FieldTypeLookup.getMatchingFieldNames: the field itself when the
    /// pattern has no wildcard, else every field the simple-match pattern
    /// matches. Metadata fields are field types too; a pattern reaching one
    /// is refused (their exists queries differ; see `metadata_exists`).
    pub(crate) fn matching_field_names(&self, pattern: &str) -> Result<Vec<String>, DslError> {
        let FieldTypes::Mapping(m) = self;
        // a pass-through alias is one of FieldTypeLookup's names, whose
        // field type is its source field's: it stands here as that field
        if !crate::glob::is_simple_match_pattern(pattern) {
            if let Some(target) = m.aliases.get(pattern) {
                return Ok(vec![target.clone()]);
            }
            let known = self.is_metadata(pattern) || m.contains_key(pattern) || self.flattened_key(pattern).is_some();
            return Ok(if known { vec![pattern.to_string()] } else { Vec::new() });
        }
        if let Some(meta) = METADATA_FIELDS.iter().find(|f| self.is_metadata(f) && crate::glob::glob_match(pattern, f)) {
            return Err(unsupported(format!(
                "a field pattern [{pattern}] that matches the metadata field [{meta}] is not supported yet"
            )));
        }
        let mut names: Vec<String> = m.keys().filter(|f| crate::glob::glob_match(pattern, f)).cloned().collect();
        names.extend(m.aliases.iter().filter(|(a, _)| crate::glob::glob_match(pattern, a)).map(|(_, t)| t.clone()));
        Ok(names)
    }

    /// SeqNoFieldMapper.UNSEARCHABLE (an UnsearchableFieldType): the
    /// _seq_no of an index whose sequence numbers are disabled refuses its
    /// term and range queries and its field data.
    pub(crate) fn unsearchable(&self, field: &str) -> Option<DslError> {
        let FieldTypes::Mapping(m) = self;
        (field == "_seq_no" && m.seq_no_disabled && !m.parse_only).then(|| {
            err(
                "illegal_argument_exception",
                format!("Cannot query field [{field}]: _seq_no cannot be queried when [index.disable_sequence_numbers] is [true]"),
            )
        })
    }

    /// A query on _seq_no parsed on the coordinator, which has no mapping:
    /// its field type (SeqNoFieldType, or UNSEARCHABLE where the index's
    /// sequence numbers are disabled) is the shards' to build.
    pub(crate) fn seq_no_on_coordinator(&self, field: &str) -> bool {
        let FieldTypes::Mapping(m) = self;
        field == "_seq_no" && m.coordinator
    }

    /// The `exists` query of one field (MappedFieldType.existsQuery and the
    /// metadata field types' overrides).
    fn field_exists(&self, field: &str) -> Result<Query, DslError> {
        let FieldTypes::Mapping(m) = self;
        // UnsearchableFieldType: no doc values and no index, the default
        // existsQuery's term on _field_names
        if self.unsearchable(field).is_some() {
            return Ok(Query::Term { field: "_field_names".into(), term: field.as_bytes().to_vec() });
        }
        if METADATA_FIELDS.contains(&field) {
            return metadata_exists(field, m.routing_doc_values);
        }
        if let Some(keyed) = self.flattened_key(field) {
            return Ok(keyed.exists());
        }
        let mapped = m.get(field).expect("a matching field name");
        if let FieldKind::Runtime(_) = mapped.kind {
            return crate::runtime_fields::exists_query(field, self);
        }
        Ok(match mapped.exists {
            ExistsVia::FieldExists => Query::FieldExists { field: field.into() },
            ExistsVia::FieldNames => Query::Term { field: "_field_names".into(), term: field.as_bytes().to_vec() },
            ExistsVia::FlattenedRoot => {
                Query::FieldExists { field: format!("{field}{}", crate::flattened_query::KEYED_FIELD_SUFFIX) }
            }
            ExistsVia::FeatureTerm => Query::Term {
                field: es_data::mapping::rank_feature::FEATURE_FIELD.into(),
                term: field.as_bytes().to_vec(),
            },
            ExistsVia::Refused => {
                return Err(to_query_failure(err(
                    "illegal_argument_exception",
                    format!("[{}] fields do not support [exists] queries", mapped.type_name),
                )))
            }
        })
    }
}

/// The metadata field types' existsQuery.
fn metadata_exists(field: &str, routing_doc_values: bool) -> Result<Query, DslError> {
    match field {
        // IdFieldMapper, IndexFieldMapper: every document has them
        "_id" | "_index" => Ok(Query::MatchAll),
        // SourceFieldMapper.SourceFieldType
        "_source" => Err(err("query_shard_exception", "The _source field is not searchable")),
        // doc values: _seq_no (points + doc values), _version (doc values
        // only), _ignored (IgnoredFieldType with doc values)
        "_seq_no" | "_version" | "_ignored" => Ok(Query::FieldExists { field: field.into() }),
        // TimeSeriesIdFieldType and TimeSeriesRoutingHashFieldType: doc
        // values (every document of a time_series index; other modes map
        // neither, an unmapped field that matches nothing, as no document
        // there has their doc values)
        "_tsid" | "_ts_routing_hash" => Ok(Query::FieldExists { field: field.into() }),
        // FieldNamesFieldType: UnsupportedOperationException, wrapped by
        // SearchExecutionContext.toQuery
        "_field_names" => {
            Err(err("query_shard_exception", "failed to create query: Cannot run exists query on _field_names"))
        }
        // RoutingFieldMapper: sorted doc values (FieldExistsQuery), else
        // indexed without norms or doc values (_field_names)
        "_routing" if routing_doc_values => Ok(Query::FieldExists { field: field.into() }),
        "_routing" => Ok(Query::Term { field: "_field_names".into(), term: b"_routing".to_vec() }),
        // RankFeatureMetaFieldType.existsQuery
        "_feature" => Err(to_query_failure(err("unsupported_operation_exception", "Cannot run exists query on [_feature]"))),
        other => Err(unsupported(format!("[exists] on the metadata field [{other}] is not supported yet"))),
    }
}

/// ExistsQueryBuilder.fromXContent: `field`, `_name` and `boost`.
fn parse_exists(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", "[exists] query malformed, no start_object after query name"))?;
    let mut field: Option<String> = None;
    for (key, v) in obj {
        let text = match v {
            Value::Object(_) => {
                return Err(err("parsing_exception", format!("[exists] unknown token [START_OBJECT] after [{key}]")));
            }
            Value::Array(_) => {
                return Err(err("parsing_exception", format!("[exists] unknown token [START_ARRAY] after [{key}]")));
            }
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        };
        match key.as_str() {
            "field" => field = text,
            "_name" | "boost" => {}
            other => {
                return Err(err("parsing_exception", format!("[exists] query does not support [{other}]")));
            }
        }
    }
    let Some(field) = field else {
        return Err(err("parsing_exception", "[exists] must be provided with a [field]"));
    };
    let (boost, name) = standard_fields("exists", obj, body)?;
    named(cx, "exists", name, Query::boosted(exists_query(&field, types)?, boost))
}

/// ExistsQueryBuilder.newFilter: the mapped fields the pattern names (as
/// an object path when it names no field); none rewrites to match_none,
/// one is that field's exists query, more are their disjunction.
pub(crate) fn exists_query(pattern: &str, types: &FieldTypes) -> Result<Query, DslError> {
    let mut fields = types.matching_field_names(pattern)?;
    if fields.is_empty() {
        fields = types.matching_field_names(&format!("{pattern}.*"))?;
    }
    let mut queries = fields.iter().map(|f| types.field_exists(f)).collect::<Result<Vec<_>, _>>()?;
    Ok(match queries.len() {
        0 => Query::MatchNone,
        1 => Query::ConstantScore(Box::new(queries.pop().expect("one"))),
        _ => Query::ConstantScore(Box::new(Query::Bool {
            must: vec![],
            should: queries,
            must_not: vec![],
            filter: vec![],
            minimum_should_match: 0,
        })),
    })
}

/// Flatten an ES mapping ({"_doc":{"properties":..}} or {"properties":..})
/// into field path -> mapped field, including object sub-properties and
/// multi-fields.
/// Whether a mapping (as stored in index metadata) has a dense_vector
/// field anywhere in its properties.
pub fn mapping_has_dense_vector(mapping: &Value) -> bool {
    fn walk(props: &serde_json::Map<String, Value>) -> bool {
        props.values().any(|def| {
            def.get("type").and_then(Value::as_str) == Some("dense_vector")
                || def.get("properties").and_then(Value::as_object).is_some_and(walk)
        })
    }
    let root = mapping.get("_doc").unwrap_or(mapping);
    root.get("properties").and_then(Value::as_object).is_some_and(walk)
}

pub fn kinds_from_mapping(mapping: &Value) -> FieldMap {
    kinds_from_mapping_with(mapping, &IndexAnalyzers::none())
}

/// The field map of a mapping source, for an index with these analyzers.
pub fn kinds_from_mapping_with(mapping: &Value, analysis: &IndexAnalyzers) -> FieldMap {
    let mut out = FieldMap::new();
    out.analyzers = Arc::new(analysis.clone());
    let root = mapping.get("_doc").unwrap_or(mapping);
    if let Some(props) = root.get("properties").and_then(Value::as_object) {
        flatten_props("", props, analysis, &mut out);
    }
    // SizeFieldType (the mapper-size plugin's metadata mapper, whether
    // enabled or not): an integer with points and doc values
    if es_data::mapping::size::installed() {
        let size = serde_json::json!({ es_data::mapping::size::NAME: {"type": "integer"} });
        flatten_props("", size.as_object().expect("an object"), analysis, &mut out);
    }
    out
}

/// How a mapped field answers `exists` (MappedFieldType.existsQuery):
/// doc values default on except for text and binary; text indexes norms
/// by default, keyword only with `norms: true`; numbers, dates, ips and
/// points index no terms, so no norms either.
fn mapped_exists(ty: &str, def: &Value) -> ExistsVia {
    let flag = |k: &str, default: bool| def.get(k).and_then(Value::as_bool).unwrap_or(default);
    // a completion field has neither doc values nor (in its
    // TextSearchInfo) norms, nor has a sparse_vector one (SIMPLE_MATCH_ONLY)
    // nor has a percolator one (MappedFieldType.existsQuery's term on
    // _field_names)
    if ty == "completion" || ty == "sparse_vector" || ty == "percolator" {
        return ExistsVia::FieldNames;
    }
    if ty == "rank_feature" {
        return ExistsVia::FeatureTerm;
    }
    if ty == "rank_features" {
        return ExistsVia::Refused;
    }
    let doc_values = flag("doc_values", !matches!(ty, "text" | "binary" | "match_only_text" | "search_as_you_type" | es_data::mapping::annotated_text::ANNOTATED_TEXT));
    let indexed = ty != "binary" && flag("index", true);
    let norms = match ty {
        "text" | "search_as_you_type" | es_data::mapping::annotated_text::ANNOTATED_TEXT => flag("norms", true),
        "keyword" => flag("norms", false),
        _ => false,
    };
    if doc_values || (indexed && norms) {
        ExistsVia::FieldExists
    } else {
        ExistsVia::FieldNames
    }
}

/// Whether a mapped field indexes terms or points (`index`, true by
/// default).
fn mapped_indexed(def: &Value) -> bool {
    !matches!(def.get("index"), Some(Value::Bool(false))) && def.get("index").and_then(Value::as_str) != Some("false")
}

/// MatchOnlyTextFieldType.getValueFetcherProvider of a field that indexes
/// terms: its binary doc values when it has them; else the stored
/// `_source` (an IllegalArgumentException when the source is disabled).
/// Not served: the synthetic source's fetchers (a multi-field's parent, a
/// keyword delegate, the fallback field), and the source of a field in a
/// nested object, whose Lucene documents keep none.
fn mot_phrase_values(
    mapping: &es_data::mapping::Mapping,
    path: &str,
    m: &es_data::mapping::FieldMapping,
) -> crate::reanalyzing::PhraseValues {
    use crate::reanalyzing::{PhraseValues, Values, ValuesFrom};
    let analyzer = m.index_analyzer(&mapping.analysis);
    let position_increment_gap = analyzer.position_increment_gap.max(0) as u32;
    let read = |from| PhraseValues::Read(Values { from, analyzer: analyzer.clone(), position_increment_gap, constant_score: true, approximate: true });
    if m.doc_values {
        let split = if m.columnar_text() { columnar_split(false) } else { separate_count_split() };
        return read(ValuesFrom::DocValues(split));
    }
    if !mapping.source_enabled() {
        return PhraseValues::SourceDisabled;
    }
    // SourceValueFetcher.toString(name()): the source path of a
    // multi-field is its parent's
    let source_path = crate::fetch_fields::mapped_fields(mapping)
        .into_iter()
        .find(|(fm, _)| fm.full_path == path)
        .map_or(path, |(_, source_path)| source_path);
    if mapping.source.mode != es_data::mapping::SourceMode::Stored {
        let unsupported = || {
            PhraseValues::Unsupported(format!(
                "a positional query on the match_only_text field [{path}] of an index whose source is synthetic is not supported yet"
            ))
        };
        if mapping.source.mode != es_data::mapping::SourceMode::Synthetic {
            return unsupported();
        }
        // IgnoreAbove.valuesPotentiallyIgnored (a strictly columnar index
        // drops no value)
        let ignores = |k: &es_data::mapping::FieldMapping| match &k.kind {
            es_data::mapping::LeafKind::Keyword { ignore_above, .. } => ignore_above.is_some() && mapping.mode.columnar.is_none(),
            _ => false,
        };
        // isSourceSynthetic: a multi-field reads its parent
        // (parentFieldFetcher), a keyword parent here
        if source_path != path {
            return match mapping.lookup(source_path) {
                Some(p) if matches!(p.kind, es_data::mapping::LeafKind::Keyword { .. }) && (p.store || p.doc_values) => {
                    let fallback = ignores(p).then(|| (format!("{source_path}{}", es_data::synthetic::FALLBACK_SUFFIX), p.echo.ignored_binary));
                    read(ValuesFrom::Kept { keyword: Some(source_path.to_string()), stored: p.store, fallback })
                }
                _ => unsupported(),
            };
        }
        // else its keyword delegate (delegateFieldFetcher), with the
        // field's own copies of the values the delegate may drop; else
        // those copies alone (fromBinaryDocValues SEPARATE_COUNT under the
        // time series doc values format, else fromStoredFields)
        let own = (format!("{path}{}", es_data::synthetic::FALLBACK_SUFFIX), m.echo.ignored_binary);
        return match es_data::synthetic::text_delegate(m) {
            Some(d) => {
                let fallback = ignores(d).then_some(own);
                read(ValuesFrom::Kept { keyword: Some(d.full_path.clone()), stored: d.store, fallback })
            }
            None => read(ValuesFrom::Kept { keyword: None, stored: false, fallback: Some(own) }),
        };
    }
    if mapping.nested_parent(path).is_some() {
        return PhraseValues::Unsupported(format!(
            "a positional query on the match_only_text field [{path}] inside a nested object is not supported yet"
        ));
    }
    read(ValuesFrom::Source(crate::fetch_fields::source_paths(mapping, source_path)))
}

/// MappedFieldType.isIndexed as the mapping built it, for the field types
/// whose `index` default the index mode decides: the mapping source shows
/// `index` only where it differs from that default (a time_series index's
/// metrics and, with doc values skippers, its keywords, numbers, booleans
/// and ips index nothing), and a skipper leaves a date without points;
/// likewise a text field's `norms`, which decide how it answers `exists`
/// (off by default in a time_series index).
pub fn index_flags_from(fields: &mut FieldMap, mapping: &es_data::mapping::Mapping) {
    fields.time_series = mapping.time_series.is_some();
    fields.dimensions = fields
        .keys()
        .filter(|path| mapping.lookup(path).is_some_and(|m| m.full_path == **path && m.is_dimension()))
        .cloned()
        .collect();
    fields.columnar_id = mapping.columnar_id();
    fields.routing_doc_values = mapping.routing_doc_values();
    fields.slice_enabled = mapping.slice_enabled;
    fields.seq_no_disabled = mapping.seq_no_disabled;
    fields.source_stored = mapping.source_stored();
    fields.synthetic_source = match fields.source_stored || !mapping.source.mode.rebuilt() {
        true => None,
        false => es_data::synthetic::SyntheticSource::new(mapping).ok().map(|s| SyntheticLoader(Arc::new(s))),
    };
    // SearchExecutionContext.defaultFields: the field mappers (no metadata
    // ones) whose index type has a dense index (terms or points)
    let indexed: Vec<String> = fields
        .keys()
        .filter(|path| mapping.lookup(path).is_some_and(|m| m.full_path == **path && mapping.indexes_terms_or_points(m)))
        .cloned()
        .collect();
    fields.columnar_default_fields = mapping.mode.columnar.map(|_| indexed);
    fields.aliases = mapping.field_type_alias_paths();
    // the shingle and prefix subfields of the unindexed search_as_you_type
    // fields (cloned from their root)
    let unindexed_sayt = |path: &str| {
        mapping
            .lookup(path)
            .is_some_and(|m| m.full_path == path && matches!(m.kind, es_data::mapping::LeafKind::SearchAsYouType { .. }) && !m.index)
    };
    // (PrefixFieldType and ShingleFieldType: IndexType.terms(true, ...)
    // whatever the root's index options, so their queries run and find
    // no terms; their TextSearchInfo copies the root's index options, so
    // spans refuse them for want of positions, while a shingle field's
    // phrases check none)
    let unindexed_sayt_subfields: Vec<String> =
        fields.subfield_parents.iter().filter(|(_, parent)| unindexed_sayt(parent)).map(|(sub, _)| sub.clone()).collect();
    for sub in &unindexed_sayt_subfields {
        if let Some(f) = fields.get_mut(sub).filter(|f| f.sayt.is_some()) {
            f.kind = FieldKind::Text;
            f.indexed = true;
            f.has_positions = false;
        }
    }
    for (path, f) in fields.iter_mut() {
        if let Some(m) = mapping.lookup(path).filter(|m| m.full_path == *path) {
            // a script's field API reads a field without doc values from
            // the source
            if !f.doc_values {
                f.script_source = crate::fetch_fields::script_source(m, mapping);
                f.script_synthetic = crate::fetch_fields::synthetic_read(m, mapping);
            }
            if let es_data::mapping::LeafKind::RankFeature(rf) = &m.kind {
                f.positive_score_impact = rf.positive_score_impact;
            }
            f.dv_skipper = mapping.doc_values_skip_index(m);
            // BinaryFieldType: its doc values as the index's source mode
            // and mode default them (FieldExistsQuery), else the
            // _field_names term
            if matches!(m.kind, es_data::mapping::LeafKind::Binary) {
                f.doc_values = m.doc_values;
                f.exists = if m.doc_values { ExistsVia::FieldExists } else { ExistsVia::FieldNames };
            }
            // a search_as_you_type field that indexes no terms (also one
            // the index mode leaves unindexed by default, its mapping
            // source showing no `index`): SearchAsYouTypeFieldType, a
            // StringFieldType without doc values whose term queries fail
            // in failIfNotIndexed and whose phrases fail for want of
            // positions
            if matches!(m.kind, es_data::mapping::LeafKind::SearchAsYouType { .. }) && !m.index {
                f.kind = FieldKind::Text;
                f.indexed = false;
                f.doc_values = false;
                f.has_positions = false;
            }
            if let es_data::mapping::LeafKind::DenseVector(dv) = &m.kind {
                f.dense_vector =
                    Some(DenseVectorInfo { element: dv.element_type, dims: dv.dims, similarity: dv.similarity, indexed: m.index });
            }
        }
        // a text field, indexed or not (an unindexed one is Unsupported
        // until its doc values make it queryable)
        let text = mapping
            .lookup(path)
            .filter(|m| matches!(f.type_name, "text" | es_data::mapping::annotated_text::ANNOTATED_TEXT) && matches!(m.kind, es_data::mapping::LeafKind::Text { .. }));
        if let Some(m) = text {
            if let es_data::mapping::LeafKind::Text { norms, index_options, position_increment_gap, .. } = m.kind {
                use es_data::mapping::IndexOptionsParam;
                // TextSearchInfo.hasPositions, of the field as built (a
                // strictly columnar index defaults index_options to docs)
                f.has_positions = m.index && matches!(index_options, IndexOptionsParam::Positions | IndexOptionsParam::Offsets);
                f.indexed = m.index;
                f.doc_values = m.doc_values;
                if m.doc_values {
                    // TextFieldType.binaryQueries: ColumNAR payloads, else
                    // SeparateCount values with their count
                    let split = if m.columnar_text() { columnar_split(false) } else { separate_count_split() };
                    f.binary_split = Some(split);
                    // a field searching with an analyzer this port has
                    if f.search_named.is_some() {
                        f.kind = FieldKind::Text;
                    }
                    f.positions_from_values = m.columnar_text() && m.index && !f.has_positions;
                    if f.positions_from_values && f.kind == FieldKind::Text {
                        f.positions_values = Some(crate::reanalyzing::Values {
                            from: crate::reanalyzing::ValuesFrom::DocValues(split),
                            analyzer: m.index_analyzer(&mapping.analysis),
                            position_increment_gap,
                            constant_score: false,
                            approximate: true,
                        });
                    }
                    if m.columnar_text() && !m.index && f.kind == FieldKind::Text {
                        f.values = Some(crate::reanalyzing::Values {
                            from: crate::reanalyzing::ValuesFrom::DocValues(split),
                            analyzer: m.index_analyzer(&mapping.analysis),
                            position_increment_gap,
                            constant_score: false,
                            approximate: false,
                        });
                    }
                }
                let via_norms = m.index && norms;
                f.exists = if m.doc_values || via_norms { ExistsVia::FieldExists } else { ExistsVia::FieldNames };
                f.text_fielddata = m.echo.fielddata.then(|| match m.echo.fielddata_frequency_filter {
                    Some((min, max, min_segment_size)) => es_index::fielddata::FrequencyFilter { min, max, min_segment_size },
                    None => es_index::fielddata::FrequencyFilter::default(),
                });
            }
            continue;
        }
        // a match_only_text field that indexes no terms answers its queries
        // from its doc values, as a text field does (its doc values hold
        // the same values); one that indexes terms answers them from its
        // postings, its phrases confirmed against its values
        let mot = mapping.lookup(path).filter(|m| f.match_only_text && matches!(m.kind, es_data::mapping::LeafKind::MatchOnlyText));
        if let Some(m) = mot {
            f.indexed = m.index;
            f.doc_values = m.doc_values;
            if m.index && f.search_named.is_some() {
                f.kind = FieldKind::Text;
                f.phrase_values = Some(mot_phrase_values(mapping, path, m));
                // its doc values, which aggregations read (fielddataBuilder)
                if m.doc_values {
                    f.binary_split = Some(if m.columnar_text() { columnar_split(false) } else { separate_count_split() });
                }
            } else if !m.index && m.doc_values && f.search_named.is_some() {
                let split = if m.columnar_text() { columnar_split(false) } else { separate_count_split() };
                f.binary_split = Some(split);
                f.kind = FieldKind::Text;
                f.exists = ExistsVia::FieldExists;
                // MatchOnlyTextFieldType.answersTextQueryFromValues; its
                // queries read the values under a constant score (toQuery)
                if m.columnar_text() {
                    let analyzer = m.index_analyzer(&mapping.analysis);
                    let position_increment_gap = analyzer.position_increment_gap.max(0) as u32;
                    f.values = Some(crate::reanalyzing::Values {
                        from: crate::reanalyzing::ValuesFrom::DocValues(split),
                        analyzer,
                        position_increment_gap,
                        constant_score: true,
                        approximate: false,
                    });
                }
            }
            continue;
        }
        // a geo_point field's index type as built (a position metric in a
        // time_series index has no points by default)
        if f.type_name == "geo_point" {
            if let Some(m) = mapping.lookup(path).filter(|m| m.full_path == *path) {
                f.indexed = mapping.indexes_terms_or_points(m);
                f.doc_values = m.doc_values;
                f.position_metric = mapping.time_series.is_some() && m.time_series_metric == Some("position");
            }
            continue;
        }
        if !matches!(
            f.kind,
            FieldKind::Keyword | FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean | FieldKind::Ip | FieldKind::Range(..)
        ) {
            continue;
        }
        if let Some(m) = mapping.lookup(path) {
            f.indexed = mapping.indexes_terms_or_points(m);
            f.binary_split = m.columnar_string().map(columnar_split).or_else(|| m.binary_ip().map(|_| ip_split()));
            f.flattened = mapping.flattened_layout(m);
        }
    }
}

/// How a ColumNAR keyword's blob reads as its values: the value itself
/// (BINARY_COLUMNAR_SINGLE_VALUE, `single_valued`), or the payload's slots
/// (BINARY_COLUMNAR_PAYLOAD).
pub(crate) fn columnar_split(single_valued: bool) -> BinarySplit {
    match single_valued {
        true => BinarySplit(|blob, _| Ok(vec![Some(blob.to_vec())]), false),
        false => BinarySplit(|blob, _| es_codec::columnar_string::decode_payload(blob), false),
    }
}

/// How a text field's SeparateCount binary doc values read as its values:
/// the value itself when the document has one, else each value after its
/// vInt length (MultiValuedSortableBinaryDocValues.from).
pub(crate) fn separate_count_split() -> BinarySplit {
    BinarySplit(
        |blob, count| match count {
            None | Some(..=1) => Ok(vec![Some(blob.to_vec())]),
            Some(_) => es_data::synthetic::separate_count_split(blob),
        },
        true,
    )
}

/// How an ip field's binary doc values read as its addresses (the
/// address bytes, or an ArrayOrderInlineNull blob's slots).
pub(crate) fn ip_split() -> BinarySplit {
    BinarySplit(|blob, _| es_data::synthetic::ip_binary_values(blob), false)
}

/// How a columnar _id's blob reads as its value: the decoded id
/// (ProvidedIdFieldMapper's WrappingIdFieldData).
pub(crate) fn columnar_id_split() -> BinarySplit {
    BinarySplit(|blob, _| Ok(vec![Some(es_codec::uid::decode_id(blob).into_bytes())]), false)
}

/// The query kind of a mapped field. A keyword, numeric, date or boolean
/// field without terms or points (`index: false`) is queried through its
/// doc values (multi_term::field_lookup); a text field that indexes no
/// terms is not queryable yet (Elasticsearch answers its queries by
/// re-analyzing its values), nor is a match_only_text field (its queries
/// score as constants and verify phrases against _source).
fn mapped_kind(ty: &str, def: &Value) -> FieldKind {
    let indexed = mapped_indexed(def);
    match ty {
        "text" | "search_as_you_type" if indexed => FieldKind::Text,
        // AnnotatedTextFieldType: a TextFieldType, always indexed
        es_data::mapping::annotated_text::ANNOTATED_TEXT => FieldKind::Text,
        // RootFlattenedFieldType: a StringFieldType over the root's terms;
        // JoinFieldType and ParentIdFieldType likewise (SIMPLE_MATCH_ONLY)
        "keyword" | "flattened" | "join" | "parent" => FieldKind::Keyword,
        "boolean" => FieldKind::Boolean,
        "date" | "date_nanos" => date_kind(ty, def),
        "ip" => FieldKind::Ip,
        // Murmur3FieldType (mapper-murmur3): long doc values, the hashes
        // (its queries are refused: murmur3_refusal)
        es_data::mapping::murmur3::MURMUR3 => FieldKind::Number(NumberType::Long),
        // ScaledFloatFieldType: its scaling factor, as the source shows it
        "scaled_float" => match def.get("scaling_factor").and_then(Value::as_f64) {
            Some(factor) => FieldKind::Number(NumberType::scaled_float(factor)),
            None => FieldKind::Unsupported,
        },
        other => match (NumberType::from_name(other), es_data::range::RangeType::from_name(other)) {
            (Some(t), _) => FieldKind::Number(t),
            (_, Some(r)) => range_kind(r, def),
            _ => FieldKind::Unsupported,
        },
    }
}

/// A range field's kind: a date_range's formatter from the `format` and
/// `locale` its mapping source shows (the defaults when absent).
fn range_kind(ty: es_data::range::RangeType, def: &Value) -> FieldKind {
    if ty != es_data::range::RangeType::Date {
        return FieldKind::Range(ty, es_data::date::default_formatter());
    }
    let format = def.get("format").and_then(Value::as_str).unwrap_or(es_data::date::DEFAULT_FORMAT);
    let locale = match def.get("locale").and_then(Value::as_str) {
        None => Some(es_data::java_time::Locale::English),
        Some(l) => es_data::date::parse_locale(l),
    };
    match locale.map(|l| es_data::date::mapped_formatter(format, l)) {
        Some(Ok(f)) => FieldKind::Range(ty, f),
        _ => FieldKind::Unsupported,
    }
}

/// A date field's kind: its resolution (the type), its formatter, from
/// the `format` and `locale` its mapping source shows (the defaults when
/// absent).
fn date_kind(ty: &str, def: &Value) -> FieldKind {
    let resolution = match ty {
        "date_nanos" => es_data::date::Resolution::Nanoseconds,
        _ => es_data::date::Resolution::Milliseconds,
    };
    let format = def.get("format").and_then(Value::as_str).unwrap_or(resolution.default_format());
    let locale = match def.get("locale").and_then(Value::as_str) {
        None => Some(es_data::java_time::Locale::English),
        Some(l) => es_data::date::parse_locale(l),
    };
    match locale.map(|l| es_data::date::mapped_formatter(format, l)) {
        Some(Ok(f)) => FieldKind::Date(f, resolution),
        _ => FieldKind::Unsupported,
    }
}

/// A mapped field from its mapping source. A text field's analyzers follow
/// the defaults of TextParams.Analyzers (the source names every analyzer
/// that differs from them); one cz does not port makes it unqueryable.
fn mapped_field(ty: &str, def: &Value, analysis: &IndexAnalyzers) -> MappedField {
    // TokenCountFieldType: a NumberFieldType of INTEGER, the type it names
    let ty = if ty == es_data::mapping::token_count::TOKEN_COUNT { "integer" } else { ty };
    let mut f = MappedField::new(mapped_kind(ty, def), mapped_exists(ty, def));
    f.indexed = !matches!(ty, "binary" | es_data::mapping::murmur3::MURMUR3) && mapped_indexed(def);
    f.doc_values =
        def.get("doc_values").and_then(Value::as_bool).unwrap_or(!matches!(ty, "text" | "binary" | "match_only_text" | "search_as_you_type" | es_data::mapping::annotated_text::ANNOTATED_TEXT));
    f.type_name = TYPE_NAMES.iter().find(|t| **t == ty).copied().unwrap_or("");
    f.similarity = def.get("similarity").is_some_and(|v| !v.is_null());
    f.match_only_text = ty == "match_only_text";
    f.index_terms = matches!(ty, "integer" | "long") && def.get("index_terms").and_then(Value::as_bool) == Some(true);
    if ty == "text" {
        // PrefixConfig as the mapping source shows it (both values always
        // written), and index_phrases when set
        f.index_prefixes = def.get("index_prefixes").and_then(Value::as_object).map(|p| {
            let chars = |k: &str, default: i32| p.get(k).and_then(Value::as_i64).map_or(default, |v| v as i32);
            (
                chars("min_chars", es_data::mapping::INDEX_PREFIX_MIN_CHARS),
                chars("max_chars", es_data::mapping::INDEX_PREFIX_MAX_CHARS),
            )
        });
        f.index_phrases = def.get("index_phrases").and_then(Value::as_bool).unwrap_or(false);
    }
    let annotated = ty == es_data::mapping::annotated_text::ANNOTATED_TEXT;
    if ty == "text" || ty == "match_only_text" || ty == "search_as_you_type" || annotated {
        // MatchOnlyTextFieldMapper.Defaults.FIELD_TYPE: docs only
        f.has_positions = ty != "match_only_text" && !matches!(def.get("index_options").and_then(Value::as_str), Some("docs" | "freqs"));
        let given = |k: &str| def.get(k).and_then(Value::as_str).map(str::to_string);
        let echo = Echo {
            analyzer: given("analyzer"),
            search_analyzer: given("search_analyzer"),
            search_quote_analyzer: given("search_quote_analyzer"),
            ..Echo::default()
        };
        // AnnotatedTextFieldMapper.wrapAnalyzer: every analyzer of the
        // field parses annotations
        let wrap = |a: Arc<es_data::analysis::NamedAnalyzer>| match annotated {
            true => Arc::new(es_data::mapping::annotated_text::wrap_analyzer(&a)),
            false => a,
        };
        if let Resolved::Found(a) = analysis.get(echo.index_analyzer_name()) {
            f.index_analyzer = Some(wrap(a).analyzer.clone());
        }
        match (analysis.get(echo.search_analyzer_name(analysis)), analysis.get(echo.search_quote_analyzer_name(analysis))) {
            (Resolved::Found(s), Resolved::Found(q)) => {
                let (s, q) = (wrap(s), wrap(q));
                f.search_analyzer = s.analyzer.clone();
                f.search_quote_analyzer = q.analyzer.clone();
                f.search_disables_graph = s.disables_graph();
                f.quote_disables_graph = q.disables_graph();
                f.search_named = Some(s);
            }
            _ => f.kind = FieldKind::Unsupported,
        }
    }
    if ty == "keyword" {
        let normalizer = def.get("normalizer").and_then(Value::as_str);
        let split = def.get("split_queries_on_whitespace").and_then(Value::as_bool).unwrap_or(false);
        f.keyword_search = analysis.keyword_search_analyzer(normalizer, split);
        f.keyword_quote = analysis.keyword_quote_analyzer(normalizer);
        // KeywordFieldMapper's index analyzer: Lucene.KEYWORD_ANALYZER
        // unless a normalizer is named
        f.index_analyzer = match normalizer {
            None => Some(Analyzer::Keyword),
            Some(_) => f.keyword_quote.as_ref().map(|n| n.analyzer.clone()),
        };
    }
    if ty == "flattened" {
        // TextSearchInfo.SIMPLE_MATCH_ONLY (the keyword analyzer), or
        // WHITESPACE_MATCH_ONLY (the whitespace analyzer, for phrases too)
        let split = def.get("split_queries_on_whitespace").and_then(Value::as_bool).unwrap_or(false);
        f.keyword_search = analysis.keyword_search_analyzer(None, split);
        f.keyword_quote = f.keyword_search.clone();
        if f.doc_values {
            f.exists = ExistsVia::FlattenedRoot;
        }
    }
    f
}

/// KeywordFieldType.indexedValueForSearch: a keyword field's value through
/// its search analyzer's normalize() unless that is the keyword analyzer;
/// other string fields search for the value as it is.
pub(crate) fn indexed_value_for_search(field: &str, text: String, types: &FieldTypes) -> String {
    match types.mapped(field).and_then(|m| m.keyword_search.as_deref()) {
        Some(a) => a.normalize(&text),
        None => text,
    }
}

/// A keyword (or text) field's term query for a value
/// (TermBasedFieldType.termQuery over indexedValueForSearch).
fn string_term_query(field: &str, text: String, types: &FieldTypes) -> Result<Query, DslError> {
    crate::multi_term::string_terms_query(field, vec![indexed_value_for_search(field, text, types).into_bytes()], true, types)
}

fn flatten_props(prefix: &str, props: &serde_json::Map<String, Value>, analysis: &IndexAnalyzers, out: &mut FieldMap) {
    let field = |ty: &str, def: &Value| mapped_field(ty, def, analysis);
    for (name, def) in props {
        let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}.{name}") };
        match def.get("type").and_then(Value::as_str) {
            Some("nested") => {
                let flag = |k: &str| def.get(k).and_then(Value::as_bool).unwrap_or(false);
                out.nested.insert(
                    path.clone(),
                    NestedInfo { include_in_parent: flag("include_in_parent"), include_in_root: flag("include_in_root") },
                );
            }
            Some(ty) if ty != "object" => {
                let targets = match def.get("copy_to") {
                    Some(Value::String(t)) => vec![t.clone()],
                    Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                    _ => Vec::new(),
                };
                for t in targets {
                    let sources = out.copied_from.entry(t).or_default();
                    if !sources.contains(&path) {
                        sources.push(path.clone());
                    }
                }
                let mut f = field(ty, def);
                if ty == es_data::mapping::SEARCH_AS_YOU_TYPE {
                    sayt_fields(&path, def, &mut f, out);
                }
                // ParentJoinFieldMapper's parent id fields, `<join>#<parent>`
                if ty == es_data::mapping::join::JOIN {
                    let mut relations = Vec::new();
                    for (parent, children) in def.get("relations").and_then(Value::as_object).into_iter().flatten() {
                        let id_field = es_data::mapping::join::parent_id_field(&path, parent);
                        out.insert(id_field, field(es_data::mapping::join::PARENT, &Value::Object(Default::default())));
                        // the rendered relations: one child as a string,
                        // several as an array in their HashSet's order
                        let children = match children {
                            Value::Array(items) => items.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                            other => other.as_str().map(str::to_string).into_iter().collect(),
                        };
                        relations.push((parent.clone(), children));
                    }
                    out.join = Some(crate::join_query::JoinInfo { field: path.clone(), relations });
                }
                // PercolatorFieldMapper's internal fields (its mapper's
                // iterator), as Builder.build makes them
                if ty == es_data::mapping::percolator::PERCOLATOR {
                    use es_data::mapping::percolator as p;
                    let subs = [
                        (p::EXTRACTED_TERMS, "keyword", serde_json::json!({"doc_values": false})),
                        (p::EXTRACTION_RESULT, "keyword", serde_json::json!({"doc_values": false})),
                        (p::QUERY_BUILDER_FIELD, "binary", serde_json::json!({"doc_values": true})),
                        (p::MINIMUM_SHOULD_MATCH_FIELD, "integer", serde_json::json!({"index": false})),
                        (p::RANGE_FIELD, "ip_range", serde_json::json!({"doc_values": false})),
                    ];
                    for (name, sub_ty, sdef) in subs {
                        out.insert(format!("{path}.{name}"), field(sub_ty, &sdef));
                    }
                }
                out.insert(path.clone(), f);
            }
            _ => {}
        }
        if let Some(sub) = def.get("properties").and_then(Value::as_object) {
            flatten_props(&path, sub, analysis, out);
        }
        if let Some(multi) = def.get("fields").and_then(Value::as_object) {
            for (sub, sdef) in multi {
                if let Some(ty) = sdef.get("type").and_then(Value::as_str) {
                    let sub_path = format!("{path}.{sub}");
                    let mut f = field(ty, sdef);
                    // a search_as_you_type multi-field builds its own
                    // subfields under its path
                    if ty == es_data::mapping::SEARCH_AS_YOU_TYPE {
                        sayt_fields(&sub_path, sdef, &mut f, out);
                    }
                    out.subfield_parents.insert(sub_path.clone(), path.clone());
                    out.insert(sub_path, f);
                }
            }
        }
    }
}

/// SearchAsYouTypeFieldMapper.Builder.build: the root's search analyzer
/// wrapped with shingles (SearchAsYouTypeAnalyzer.withShingle) searches
/// each shingle subfield, its search and quote analyzer both; the prefix
/// subfield searches with the analyzer wrapped with shingles of the
/// largest size, and quotes with the root's search analyzer.
fn sayt_fields(path: &str, def: &Value, root: &mut MappedField, out: &mut FieldMap) {
    use core_analysis_lucene::chain::TokenFilter;
    let max = def.get("max_shingle_size").and_then(Value::as_u64).unwrap_or(u64::from(es_data::mapping::DEFAULT_MAX_SHINGLE_SIZE)) as u32;
    root.sayt = Some(SaytField::Root { max_shingle_size: max });
    let root = &*root;
    let wrap = |a: &Analyzer, size: u32| {
        Analyzer::Wrapped(
            Arc::new(a.clone()),
            Arc::new(vec![TokenFilter::FixedShingle { shingle_size: size as usize, separator: " ".into(), filler: String::new() }]),
        )
    };
    for size in 2..=max {
        let mut f = root.clone();
        f.sayt = Some(SaytField::Shingle { parent: path.to_string(), size });
        f.search_analyzer = wrap(&root.search_analyzer, size);
        f.search_quote_analyzer = f.search_analyzer.clone();
        f.quote_disables_graph = root.search_disables_graph;
        f.index_analyzer = root.index_analyzer.as_ref().map(|a| wrap(a, size));
        // SearchAsYouTypeFieldMapper.sourcePathUsedBy: its subfields read
        // the root's source path
        out.subfield_parents.insert(es_data::mapping::shingle_field_name(path, size as usize), path.to_string());
        out.insert(es_data::mapping::shingle_field_name(path, size as usize), f);
    }
    let mut prefix = root.clone();
    prefix.sayt = Some(SaytField::Prefix { parent: path.to_string() });
    prefix.type_name = "prefix";
    prefix.search_analyzer = wrap(&root.search_analyzer, max);
    prefix.search_quote_analyzer = root.search_analyzer.clone();
    prefix.quote_disables_graph = root.search_disables_graph;
    // omitNorms: no norms, no doc values
    prefix.exists = ExistsVia::FieldNames;
    // the trailing shingles and edge ngrams the prefix field indexes
    // with are not a search-side analyzer here
    prefix.index_analyzer = None;
    out.subfield_parents.insert(es_data::mapping::prefix_field_name(path), path.to_string());
    out.insert(es_data::mapping::prefix_field_name(path), prefix);
}

/// Snapshot inferred fields of every Lucene field (name=dir serving mode):
/// metadata fields and `_primary_term` (a Lucene field, not a mapped one)
/// are left out.
pub fn infer_kinds(reader: &IndexReader) -> FieldMap {
    let mut out = FieldMap::new();
    for leaf in &reader.leaves {
        for f in &leaf.seg.fields {
            if METADATA_FIELDS.contains(&f.name.as_str()) || f.name == "_primary_term" {
                continue;
            }
            let has_norms = f.index_options != IndexOptions::None && !f.omit_norms;
            out.entry(f.name.clone()).or_insert_with(|| {
                MappedField::new(
                    field_kind(reader, &f.name),
                    if f.doc_values != DocValuesType::None || has_norms {
                        ExistsVia::FieldExists
                    } else {
                        ExistsVia::FieldNames
                    },
                )
            });
        }
    }
    out
}

pub fn field_kind(reader: &IndexReader, field: &str) -> FieldKind {
    for leaf in &reader.leaves {
        if let Some(f) = leaf.seg.field(field) {
            if f.point_data_dims == 1 {
                return match f.point_num_bytes {
                    8 => FieldKind::Number(NumberType::Long),
                    4 => FieldKind::Number(NumberType::Integer),
                    _ => FieldKind::Unsupported,
                };
            }
            return match f.index_options {
                IndexOptions::DocsAndFreqsAndPositions
                | IndexOptions::DocsAndFreqsAndPositionsAndOffsets => FieldKind::Text,
                IndexOptions::Docs | IndexOptions::DocsAndFreqs => FieldKind::Keyword,
                _ => FieldKind::Unsupported,
            };
        }
    }
    FieldKind::Unmapped
}

#[derive(Debug, Clone)]
pub struct DslError {
    pub kind: &'static str,
    pub reason: String,
    /// A failure a field type threw while building its query, which
    /// SearchExecutionContext.toQuery wrapped into this
    /// query_shard_exception ("failed to create query: " and its message):
    /// the type it was thrown as. Code that builds the query without that
    /// wrapping (an alias filter's validation) reports it bare
    /// (`without_to_query_wrapping`).
    pub to_query_cause: Option<&'static str>,
    /// The exceptions this one wraps, outermost first, as (type, reason):
    /// e.g. ObjectParser's "[terms] failed to parse field [order]" over
    /// the parser's own failure. DIVERGENCES D-0001: no positions.
    pub caused_by: Vec<(&'static str, String)>,
    /// A failure that is a whole exception of its own (a circuit breaker's
    /// trip while field data loads), reported as it is in place of the
    /// fields above.
    pub exception: Option<Box<es_index::errors::EsException>>,
}

impl DslError {
    /// The failure as QueryBuilder.toQuery threw it, before
    /// SearchExecutionContext.toQuery's wrapping.
    pub fn without_to_query_wrapping(self) -> DslError {
        match self.to_query_cause {
            Some(kind) => DslError {
                kind,
                reason: self.reason.strip_prefix("failed to create query: ").unwrap_or(&self.reason).to_string(),
                to_query_cause: None,
                caused_by: self.caused_by,
                // the whole exception a QueryShardException wraps (a
                // search.allow_expensive_queries refusal) as it is
                exception: self.exception.filter(|w| w.error_type == "query_shard_exception").and_then(|w| w.caused_by),
            },
            None => self,
        }
    }
}

/// A query failure raised while a query is rewritten against a reader
/// (a query built per shard, as Elasticsearch builds every query), which
/// the search runtime reports as it is (`search::runtime_failure`).
impl std::fmt::Display for DslError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind, self.reason)
    }
}

impl std::error::Error for DslError {}

/// QueryRewriteContext.failIfFieldMappingNotFound's message.
pub(crate) fn no_field_mapping(field: &str) -> String {
    format!("No field mapping can be found for the field with name [{field}]")
}

pub(crate) fn err(kind: &'static str, reason: impl Into<String>) -> DslError {
    DslError { kind, reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

pub(crate) fn unsupported(reason: impl Into<String>) -> DslError {
    err("unsupported_query_exception", reason)
}

pub(crate) fn value_to_string(v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        other => Err(err("parsing_exception", format!("unsupported value [{other}]"))),
    }
}

/// The single (field, body) entry of a leaf query object like {"term":{"f":..}}.
fn single_field<'a>(name: &str, body: &'a Value) -> Result<(&'a str, &'a Value), DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{name}] query malformed")))?;
    // BaseTermQueryBuilder's and RangeQueryBuilder's constructors, given
    // the field the empty body never named
    if obj.is_empty() && matches!(name, "term" | "range") {
        return Err(err("illegal_argument_exception", "field name is null or empty"));
    }
    if obj.len() != 1 {
        return Err(err(
            "parsing_exception",
            format!("[{name}] query doesn't support multiple fields"),
        ));
    }
    let (k, v) = obj.iter().next().expect("one entry");
    Ok((k.as_str(), v))
}

/// How a query's parser refuses a key it does not know.
#[derive(Clone, Copy)]
enum KeyStyle {
    /// a hand-written fromXContent: ParsingException "[q] query does not
    /// support [k]"
    Manual,
    /// an ObjectParser: XContentParseException "[q] unknown field [k]",
    /// with the declared fields it is close to (SuggestingErrorOnUnknown)
    ObjectParser,
}

/// The keys of a query's body: those this node serves, those Elasticsearch
/// knows and this node does not serve (refused as such), and any other one
/// refused as Elasticsearch's parser refuses it.
fn check_keys(
    name: &str,
    obj: &serde_json::Map<String, Value>,
    style: KeyStyle,
    served: &[&str],
    unserved: &[&str],
) -> Result<(), DslError> {
    for k in obj.keys() {
        if served.contains(&k.as_str()) {
            continue;
        }
        if unserved.contains(&k.as_str()) {
            return Err(unsupported(format!("[{name}] option [{k}] is not supported yet")));
        }
        return Err(match style {
            KeyStyle::Manual => err("parsing_exception", format!("[{name}] query does not support [{k}]")),
            KeyStyle::ObjectParser => {
                let fields: Vec<&str> = served.iter().chain(unserved).copied().collect();
                err("x_content_parse_exception", crate::aliases::unknown_field(name, k, &fields))
            }
        });
    }
    Ok(())
}

/// AbstractQueryBuilder.BOOST_FIELD as a query's parser reads it
/// (parser.floatValue()): a number, or text Float.parseFloat reads.
pub(crate) fn boost_value(name: &str, v: &Value) -> Result<f32, DslError> {
    match v {
        Value::Number(n) => Ok(match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i as f32,
            (_, Some(u)) => u as f32,
            _ => n.as_f64().unwrap_or(0.0) as f32,
        }),
        Value::String(s) => es_data::java_fmt::java_parse_float(s).map_err(crate::number_query::java_number_error),
        other => Err(unsupported(format!("[{name}] a [boost] of [{other}] is not supported yet"))),
    }
}

/// AbstractQueryBuilder.boost: a negative boost (by Float.compare, so -0.0
/// too) fails as the parser sets it, the message printing the builder as
/// it is then.
pub(crate) fn check_boost(name: &str, body: &Value, boost: f32) -> Result<(), DslError> {
    if boost < 0.0 || (boost == 0.0 && boost.is_sign_negative()) {
        return Err(match crate::query_builder_json::negative_boost_message(name, body) {
            Some(m) => err("illegal_argument_exception", m),
            None => unsupported(format!("a negative [boost] on a [{name}] query holding queries that cannot be printed is not supported yet")),
        });
    }
    Ok(())
}

/// The standard fields of a query (AbstractQueryBuilder's boost and
/// _name) among its options, once the parser read the rest: the boost,
/// checked, and the name.
pub(crate) fn standard_fields(name: &str, o: &serde_json::Map<String, Value>, body: &Value) -> Result<(f32, Option<String>), DslError> {
    let boost = match o.get("boost") {
        None => 1.0,
        Some(v) => boost_value(name, v)?,
    };
    check_boost(name, body, boost)?;
    let query_name = o.get("_name").map(|v| name_text(name, v)).transpose()?;
    Ok((boost, query_name))
}

/// The `_name` text (parser.text() of a value).
pub(crate) fn name_text(name: &str, v: &Value) -> Result<String, DslError> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(_) | Value::Bool(_) => Ok(crate::json::value(v)),
        other => Err(unsupported(format!("[{name}] a [_name] of [{other}] is not supported yet"))),
    }
}

/// AbstractQueryBuilder.toQuery: a named query is registered with the
/// query it built, its boost included (SearchExecutionContext
/// .addNamedQuery; a later one of the same name replaces it). Where named
/// queries are not collected (alias filters, a knn query's filters) a name
/// is refused.
pub(crate) fn named(cx: &mut Cx, qname: &str, name: Option<String>, q: Query) -> Result<Query, DslError> {
    let Some(name) = name else { return Ok(q) };
    let q = if cx.wrap_named { crate::query_analyzer::named_query(&name, q) } else { q };
    match &mut cx.named {
        Some(list) => list.push((name, q.clone())),
        None => return Err(unsupported(format!("[{qname}] option [_name] is not supported yet"))),
    }
    Ok(q)
}

pub fn parse_query(v: &Value, types: &FieldTypes) -> Result<Query, DslError> {
    parse_query_in(v, types, &mut Cx { knn: None, nested_scope: Vec::new(), named: None, depth: 0, clauses: 0, inner_hits: Vec::new(), knn_scopes: Vec::new(), wrap_named: false })
}

/// A query built in a nested scope (the paths of the nested queries around
/// it, innermost last), as a knn query's filters are built.
pub fn parse_query_scoped(v: &Value, types: &FieldTypes, scope: &[String]) -> Result<Query, DslError> {
    let mut cx = Cx {
        knn: None,
        nested_scope: scope.to_vec(),
        named: None,
        depth: 0,
        clauses: 0,
        inner_hits: Vec::new(),
        knn_scopes: Vec::new(),
        wrap_named: false,
    };
    parse_query_in(v, types, &mut cx)
}

/// An alias filter. Its names are accepted and dropped:
/// DefaultSearchContext.preProcess builds the filter after the search's
/// ParsedQuery copied the named queries, so they never reach
/// matched_queries.
pub fn parse_alias_filter(v: &Value, types: &FieldTypes) -> Result<Query, DslError> {
    parse_alias_filter_scoped(v, types, &[])
}

/// A knn query's filter, built in the knn query's nested scope: the knn
/// queries it holds become `Query::Rewrite(i)` as a search's do, with
/// their nested scopes (names are refused, as in any knn filter).
pub fn parse_knn_filter(v: &Value, types: &FieldTypes, scope: &[String]) -> Result<(Query, Vec<Vec<String>>), DslError> {
    let mut cx = Cx {
        knn: Some(0),
        nested_scope: scope.to_vec(),
        named: None,
        depth: 0,
        clauses: 0,
        inner_hits: Vec::new(),
        knn_scopes: Vec::new(),
        wrap_named: false,
    };
    let query = parse_query_in(v, types, &mut cx)?;
    Ok((query, cx.knn_scopes))
}

/// A query whose named queries are accepted, not kept: one built only
/// for its matches (a percolator's stored query).
pub(crate) fn parse_query_names_dropped(v: &Value, types: &FieldTypes) -> Result<Query, DslError> {
    parse_alias_filter_scoped(v, types, &[])
}

/// parse_alias_filter in a nested scope (an aggregation's filter under
/// nested and reverse_nested aggregations; an empty level is the root).
pub fn parse_alias_filter_scoped(v: &Value, types: &FieldTypes, scope: &[String]) -> Result<Query, DslError> {
    parse_names_dropped(v, types, scope, false)
}

/// A percolator's stored query as the percolate context builds it at
/// index time (PercolatorFieldMapper: setRewriteToNamedQueries): each
/// named query wrapped as NamedMatches.wrapQuery wraps it, which the
/// QueryAnalyzer sees. Its names are dropped.
pub(crate) fn parse_query_named_wrapped(v: &Value, types: &FieldTypes) -> Result<Query, DslError> {
    parse_names_dropped(v, types, &[], true)
}

fn parse_names_dropped(v: &Value, types: &FieldTypes, scope: &[String], wrap_named: bool) -> Result<Query, DslError> {
    parse_query_in(
        v,
        types,
        &mut Cx {
            knn: None,
            nested_scope: scope.to_vec(),
            named: Some(Vec::new()),
            depth: 0,
            clauses: 0,
            inner_hits: Vec::new(),
            knn_scopes: Vec::new(),
            wrap_named,
        },
    )
}

/// What translating a query carries from one clause to the next: the knn
/// queries met so far (None: refused here), the paths of the nested
/// queries the clause sits in, innermost last (NestedScope), the named
/// queries built so far (None: refused here), and what the parser of
/// AbstractQueryBuilder.parseTopLevelQuery counts: the depth of the query
/// being parsed and the leaf queries parsed so far.
pub(crate) struct Cx {
    knn: Option<usize>,
    nested_scope: Vec<String>,
    named: Option<Vec<(String, Query)>>,
    depth: usize,
    clauses: usize,
    /// InnerHitContextBuilder.extractInnerHits: the inner hits of the
    /// nested queries met so far that the query builders above them pass
    /// on (bool, constant_score, dis_max, and a nested query with inner
    /// hits of its own, whose children they become)
    inner_hits: Vec<crate::inner_hits::InnerHitDef>,
    /// the nested scope of each knn query met (NestedScope when
    /// KnnVectorQueryBuilder.doToQuery runs), in the order counted
    knn_scopes: Vec<Vec<String>>,
    /// SearchExecutionContext.rewriteToNamedQuery: a named query wrapped
    /// (NamedMatches.wrapQuery) before it is registered
    wrap_named: bool,
}

impl Cx {
    /// The inner hits found so far, taken away (a query that does not pass
    /// on its clauses' inner hits restores them after its clause).
    pub(crate) fn take_inner_hits(&mut self) -> Vec<crate::inner_hits::InnerHitDef> {
        std::mem::take(&mut self.inner_hits)
    }

    pub(crate) fn restore_inner_hits(&mut self, inner_hits: Vec<crate::inner_hits::InnerHitDef>) {
        self.inner_hits = inner_hits;
    }

    /// How many named queries were registered so far.
    pub(crate) fn named_len(&self) -> usize {
        self.named.as_ref().map_or(0, Vec::len)
    }

    /// The named queries registered after the first `before`.
    pub(crate) fn named_after(&self, before: usize) -> Option<&[(String, Query)]> {
        self.named.as_ref().and_then(|list| list.get(before..)).filter(|l| !l.is_empty())
    }

    /// Unregisters the last named query of a name (a query renamed after
    /// it was built).
    pub(crate) fn forget_last_named(&mut self, name: &str) {
        if let Some(list) = &mut self.named {
            if let Some(i) = list.iter().rposition(|(n, _)| n == name) {
                list.remove(i);
            }
        }
    }
}

/// indices.query.bool.max_nested_depth's default (SearchModule): a node
/// setting this node does not take.
const MAX_NESTED_DEPTH: usize = 30;

/// AbstractQueryBuilder.PARSE_CLAUSE_LIMIT_FLOOR: the leaf queries one
/// parse accepts are at least this many, else the node's max clause count.
const PARSE_CLAUSE_LIMIT_FLOOR: usize = 1 << 16;

/// A failure Elasticsearch raises while it parses a query
/// (QueryBuilder.fromXContent), not while it builds one against a shard:
/// what an ObjectParser wraps, and what comes before any build failure of
/// the same request.
pub(crate) fn is_parse_failure(e: &DslError) -> bool {
    e.to_query_cause.is_none()
        && matches!(
            e.kind,
            "parsing_exception" | "x_content_parse_exception" | "illegal_argument_exception" | "number_format_exception"
        )
}

/// The value types an ObjectParser field takes (ObjectParser.ValueType).
#[derive(Clone, Copy)]
pub(crate) enum ValueType {
    /// declareObjectArrayOrNull
    ObjectArrayOrNull,
    /// declareFloat
    Float,
    /// declareString
    String,
    /// declareBoolean
    Boolean,
    /// declareField(.., VALUE)
    Value,
    /// declareStringArray
    StringArray,
    /// declareObject, declareField(.., OBJECT)
    Object,
    /// declareField(.., OBJECT_ARRAY)
    ObjectArray,
}

/// ObjectParser.parseSub: a value of a type the field does not take fails
/// before it is parsed (not wrapped).
pub(crate) fn check_value_type(parser: &str, field: &str, ty: ValueType, v: &Value) -> Result<(), DslError> {
    let takes = match ty {
        ValueType::ObjectArrayOrNull => matches!(v, Value::Object(_) | Value::Array(_) | Value::Null),
        ValueType::Float => matches!(v, Value::Number(_) | Value::String(_)),
        ValueType::String => matches!(v, Value::String(_)),
        ValueType::Boolean => matches!(v, Value::Bool(_) | Value::String(_)),
        ValueType::Value => matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_) | Value::Null),
        ValueType::StringArray => matches!(v, Value::Array(_) | Value::String(_)),
        ValueType::Object => matches!(v, Value::Object(_)),
        ValueType::ObjectArray => matches!(v, Value::Object(_) | Value::Array(_)),
    };
    if takes {
        return Ok(());
    }
    Err(err(
        "x_content_parse_exception",
        format!("[{parser}] {field} doesn't support values of type: {}", crate::match_builders::token_name(v)),
    ))
}

/// The fromXContent of a query built on an ObjectParser that rethrows its
/// IllegalArgumentException (an XContentParseException among them) as a
/// ParsingException of the same message (match_all, ids).
fn object_parser_query<T>(r: Result<T, DslError>) -> Result<T, DslError> {
    r.map_err(|e| match e.kind {
        "illegal_argument_exception" | "x_content_parse_exception" if e.to_query_cause.is_none() => {
            let mut caused_by = vec![(e.kind, e.reason.clone())];
            caused_by.extend(e.caused_by);
            DslError { kind: "parsing_exception", reason: e.reason, to_query_cause: None, caused_by, exception: None }
        }
        _ => e,
    })
}

/// The standard fields of a query built on an ObjectParser
/// (declareStandardFields: boost and _name), in document order, after the
/// query's own keys were checked: each value of its type, a failure to
/// parse wrapped.
fn object_parser_standard_fields(name: &str, o: &serde_json::Map<String, Value>, body: &Value) -> Result<(f32, Option<String>), DslError> {
    let (mut boost, mut query_name) = (1.0, None);
    for (key, v) in o {
        let field = |e: DslError| failed_to_parse_field(name, key, e);
        match key.as_str() {
            "boost" => {
                check_value_type(name, key, ValueType::Float, v)?;
                boost = boost_value(name, v).map_err(field)?;
                check_boost(name, body, boost).map_err(field)?;
            }
            "_name" => {
                check_value_type(name, key, ValueType::String, v)?;
                query_name = v.as_str().map(str::to_string);
            }
            _ => {}
        }
    }
    Ok((boost, query_name))
}

/// ObjectParser.parseValue: a field whose value fails to parse is an
/// XContentParseException "[parser] failed to parse field [field]" over
/// the failure (DIVERGENCES D-0001: without its position). A value of a
/// type the field does not take fails before (not wrapped), and so does
/// a failure to build.
fn failed_to_parse_field(parser: &str, field: &str, e: DslError) -> DslError {
    if e.kind == "unsupported_query_exception" || !is_parse_failure(&e) {
        return e;
    }
    let mut caused_by = vec![(e.kind, e.reason)];
    caused_by.extend(e.caused_by);
    DslError {
        kind: "x_content_parse_exception",
        reason: format!("[{parser}] failed to parse field [{field}]"),
        to_query_cause: None,
        caused_by,
        exception: None,
    }
}

/// A search's query as parse_search_query translates it: the query, the
/// number of knn queries in it, its named queries in the order they were
/// built, and its inner hits.
#[derive(Debug)]
pub struct SearchQuery {
    pub query: Query,
    pub knn_count: usize,
    pub named: Vec<(String, Query)>,
    /// the inner hits definitions extractInnerHits reaches
    pub inner_hits: Vec<crate::inner_hits::InnerHitDef>,
    /// each knn query's nested scope: the paths of the nested queries it
    /// sits in, innermost last
    pub knn_scopes: Vec<Vec<String>>,
}

/// A search's query, whose knn queries the caller builds against each
/// shard: each becomes `Query::Rewrite(i)`, `i` counting them in the order
/// met here (a bool's clauses in document order); with the named queries.
/// Elsewhere (alias filters, a knn query's own filters) a knn query and a
/// name are refused.
pub fn parse_search_query(v: &Value, types: &FieldTypes) -> Result<SearchQuery, DslError> {
    let mut cx =
        Cx { knn: Some(0), nested_scope: Vec::new(), named: Some(Vec::new()), depth: 0, clauses: 0, inner_hits: Vec::new(), knn_scopes: Vec::new(), wrap_named: false };
    let query = parse_query_in(v, types, &mut cx)?;
    Ok(SearchQuery {
        query,
        knn_count: cx.knn.expect("counting"),
        named: cx.named.expect("collecting"),
        inner_hits: cx.inner_hits,
        knn_scopes: cx.knn_scopes,
    })
}

thread_local! {
    /// The names of the queries parsed while a search body's usage is
    /// collected, in the order their parses ended (parseTopLevelQuery's
    /// parser hands each to SearchUsage.trackQueryUsage); None: not
    /// collecting.
    static QUERY_USAGE: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// parseTopLevelQuery inside a request being parsed (a wrapper query's
/// source, which its rewrite reads): a nested depth and a clause count of
/// its own, and none of its queries tracked as the search's usage (its
/// queryNameConsumer does nothing).
pub(crate) fn parse_top_level_in(v: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let (depth, clauses) = (std::mem::take(&mut cx.depth), std::mem::take(&mut cx.clauses));
    let usage = QUERY_USAGE.with(|u| u.replace(None));
    let q = parse_query_in(v, types, cx);
    QUERY_USAGE.with(|u| u.replace(usage));
    (cx.depth, cx.clauses) = (depth, clauses);
    q
}

/// Runs `f`, collecting the names of the queries it parses (as
/// parseTopLevelQuery's queryNameConsumer receives them).
pub(crate) fn collecting_query_usage<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    let outer = QUERY_USAGE.with(|u| u.replace(Some(Vec::new())));
    let out = f();
    let names = QUERY_USAGE.with(|u| u.replace(outer)).unwrap_or_default();
    (out, names)
}

/// SearchUsage.trackQueryUsage for a query parsed outside the translator
/// (a knn query as the whole query), when collecting.
pub(crate) fn track_query_usage(name: &str) {
    QUERY_USAGE.with(|u| {
        if let Some(names) = u.borrow_mut().as_mut() {
            names.push(name.to_string());
        }
    });
}

pub(crate) fn parse_query_in(v: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    // a failure left on this thread by an earlier analysis is not this
    // query's (an inner query's own is taken before this one goes on)
    let _ = es_data::analysis_filters::take_failure();
    let query = parse_inner(v, cx, |name, body, cx| parse_named(name, body, types, cx));
    // an analysis script that failed while the query analyzed its text:
    // thrown out of the field type's query, under toQuery's wrapping
    match es_data::analysis_filters::take_failure() {
        Some(e) => Err(analysis_script_failure(e)),
        None => query,
    }
}

/// SearchExecutionContext.toQuery's QueryShardException around the
/// failure of an analysis script.
fn analysis_script_failure(e: es_data::analysis::AnalysisError) -> DslError {
    let thrown = es_index::settings::analysis_exception(e);
    let failed = crate::multi_term::failed(&thrown.reason);
    let mut whole = es_index::errors::EsException::new("query_shard_exception", failed.reason.clone(), 400);
    let kind: &'static str = match thrown.error_type.as_str() {
        "script_exception" => "script_exception",
        _ => "exception",
    };
    whole.caused_by = Some(Box::new(thrown));
    DslError { to_query_cause: Some(kind), exception: Some(Box::new(whole)), ..failed }
}

/// AbstractQueryBuilder.parseInnerQueryBuilder around the parse of the
/// query `parse` reads (its name and body): the shape checks, the depth
/// and clause counts of parseTopLevelQuery's parser, then the check that
/// the query object ends after it.
pub(crate) fn parse_inner<T>(
    v: &Value,
    cx: &mut Cx,
    parse: impl FnOnce(&String, &Value, &mut Cx) -> Result<T, DslError>,
) -> Result<T, DslError> {
    let obj = v
        .as_object()
        .ok_or_else(|| err("parsing_exception", "[_na] query malformed, must start with start_object"))?;
    // parseInnerQueryBuilder: `{}` was deprecated in 5.0 and removed in 6.0
    // (DIVERGENCES D-0001: the message without its position); the query's
    // body is an object; a second key fails once the first query parsed
    let Some((name, body)) = obj.iter().next() else {
        return Err(err("illegal_argument_exception", "query malformed, empty clause found"));
    };
    if !body.is_object() {
        return Err(err("parsing_exception", format!("[{name}] query malformed, no start_object after query name")));
    }
    // parseTopLevelQuery's parser counts each query it parses: deeper than
    // the limit fails before the query is parsed, and a query holding no
    // query is one clause more
    cx.depth += 1;
    if cx.depth > MAX_NESTED_DEPTH {
        cx.depth -= 1;
        return Err(err(
            "illegal_argument_exception",
            "The nested depth of the query exceeds the maximum nested depth for queries set in [indices.query.bool.max_nested_depth]",
        ));
    }
    let clauses_before = cx.clauses;
    let parsed = parse(name, body, cx);
    cx.depth -= 1;
    let q = parsed?;
    if cx.clauses == clauses_before {
        cx.clauses += 1;
        let max = PARSE_CLAUSE_LIMIT_FLOOR.max(core_codec_lucene::intervals::max_clause_count());
        if cx.clauses > max {
            return Err(err(
                "illegal_argument_exception",
                format!("The number of clauses in the query exceeds the maximum of [{max}]"),
            ));
        }
    }
    QUERY_USAGE.with(|u| {
        if let Some(names) = u.borrow_mut().as_mut() {
            names.push(name.clone());
        }
    });
    if obj.len() > 1 {
        return Err(err("parsing_exception", format!("[{name}] malformed query, expected [END_OBJECT] but found [FIELD_NAME]")));
    }
    Ok(q)
}

/// A query by its name: its body parsed and built.
pub(crate) fn parse_named(name: &String, body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    match name.as_str() {
        "match_all" => {
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[match_all] malformed"))?;
            let (boost, name) = object_parser_query(
                check_keys("match_all", o, KeyStyle::ObjectParser, &["boost", "_name"], &[])
                    .and_then(|()| object_parser_standard_fields("match_all", o, body)),
            )?;
            named(cx, "match_all", name, Query::boosted(Query::MatchAll, boost))
        }
        "match_none" => {
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[match_none] malformed"))?;
            check_keys("match_none", o, KeyStyle::Manual, &["boost", "_name"], &[])?;
            let (_, name) = standard_fields("match_none", o, body)?;
            named(cx, "match_none", name, Query::MatchNone)
        }
        "exists" => parse_exists(body, types, cx),
        "term" => {
            let (field, spec) = single_field("term", body)?;
            let field = types.resolve(field);
            let (value, (boost, name), case_insensitive) = match spec {
                Value::Object(o) => {
                    check_keys("term", o, KeyStyle::Manual, &["value", "term", "boost", "_name", "case_insensitive"], &[])?;
                    // TermQueryBuilder: `term` and `value` both set the
                    // value, the last one given winning
                    let value = o
                        .iter()
                        .filter(|(k, _)| *k == "value" || *k == "term")
                        .last()
                        .map(|(_, v)| v)
                        .ok_or_else(|| err("parsing_exception", "[term] value missing"))?;
                    let case_insensitive = match o.get("case_insensitive") {
                        Some(v) => crate::multi_term::boolean_value("term", "case_insensitive", v)?,
                        None => false,
                    };
                    (value, standard_fields("term", o, body)?, case_insensitive)
                }
                other => (other, (1.0, None), false),
            };
            types.require_mapped(field)?;
            let q = if case_insensitive {
                crate::multi_term::term_query_case_insensitive(field, value, types)?
            } else {
                term_query(field, value, types)?
            };
            named(cx, "term", name, Query::boosted(q, boost))
        }
        "constant_score" => parse_constant_score(body, types, cx),
        "boosting" => crate::boosting_query::parse(body, types, cx),
        "wrapper" => crate::wrapper_query::parse(body, types, cx),
        "random_sampling" => crate::random_sampling_query::parse(body),
        "function_score" => crate::function_score::parse(body, types, cx),
        "script_score" => crate::script_score::parse(body, types, cx),
        "distance_feature" => crate::distance_feature::parse(body, types, cx),
        "rank_feature" => crate::rank_feature_query::parse(body, types, cx),
        "geo_bounding_box" => crate::geo_query::parse_bounding_box(body, types, cx),
        "geo_distance" => crate::geo_query::parse_distance(body, types, cx),
        "geo_shape" => crate::geo_shape_query::parse(body, types, cx),
        "dis_max" => parse_dis_max(body, types, cx),
        "terms" => {
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[terms] query malformed"))?;
            // TermsQueryBuilder.fromXContent: the field's array or lookup
            // object, and the standard fields as values
            let mut field_spec: Option<(&str, &Value)> = None;
            for (k, v) in o {
                match v {
                    Value::Array(_) => {
                        if field_spec.is_some() {
                            return Err(err("parsing_exception", "[terms] query does not support multiple fields"));
                        }
                    }
                    Value::Object(_) => {
                        if let Some((got, _)) = field_spec {
                            return Err(err(
                                "parsing_exception",
                                format!("[terms] query does not support more than one field. Already got: [{got}] but also found [{k}]"),
                            ));
                        }
                    }
                    _ if matches!(k.as_str(), "boost" | "_name") => continue,
                    _ => return Err(err("parsing_exception", format!("[terms] query does not support [{k}]"))),
                }
                field_spec = Some((k.as_str(), v));
            }
            let Some((field, spec)) = field_spec else {
                return Err(err(
                    "parsing_exception",
                    "[terms] query requires a field name, followed by array of terms or a document lookup specification",
                ));
            };
            let looked_up: Vec<Value>;
            let arr = match spec {
                Value::Object(lookup) => {
                    let lookup = crate::terms_lookup::TermsLookup::parse(lookup)?;
                    let FieldTypes::Mapping(m) = types;
                    // doRewrite: the coordinator fetches the document once
                    // the indices are resolved; a query only parsed, or
                    // parsed before then, has no values yet
                    looked_up = if m.parse_only || m.coordinator {
                        Vec::new()
                    } else {
                        types.client().terms_lookup(&lookup, types.limits().max_terms_count).map_err(|e| DslError { exception: Some(Box::new(e)), ..err("exception", "") })?
                    };
                    &looked_up
                }
                _ => spec.as_array().expect("an array or an object"),
            };
            let (boost, name) = standard_fields("terms", o, body)?;
            let field = types.resolve(field);
            types.require_mapped(field)?;
            let kind = types.kind(field);
            // doToQuery, once doRewrite left a mapped field with values;
            // wrapped by SearchExecutionContext.toQuery
            let max = types.limits().max_terms_count;
            if kind != FieldKind::Unmapped && arr.len() > max {
                return Err(err(
                    "query_shard_exception",
                    format!(
                        "failed to create query: The number of terms [{}] used in the Terms Query request has exceeded the allowed maximum of [{max}]. \
                         This maximum can be set by changing the [index.max_terms_count] index level setting.",
                        arr.len()
                    ),
                ));
            }
            let q = match kind {
                FieldKind::FlattenedKeyed => {
                    let keyed = types.flattened_key(field).expect("a key");
                    keyed.terms(&arr.iter().map(value_to_string).collect::<Result<Vec<_>, _>>()?)?
                }
                FieldKind::Keyword | FieldKind::Text => crate::multi_term::string_terms_query(
                    field,
                    arr.iter()
                        .map(|v| value_to_string(v).map(|s| indexed_value_for_search(field, s, types).into_bytes()))
                        .collect::<Result<_, _>>()?,
                    false,
                    types,
                )?,
                FieldKind::Id => id_terms(arr, types)?,
                FieldKind::Unsupported if field == ROUTING_FIELD => routing_terms_query(
                    arr.iter().map(value_to_string).collect::<Result<_, _>>()?,
                    false,
                    types,
                )?,
                // MappedFieldType.termsQuery: termQuery of each value
                FieldKind::Number(_) if types.is_murmur3(field) && !arr.is_empty() => return Err(murmur3_refusal(field, false)),
                FieldKind::Number(t) if types.mapped(field).is_some_and(|m| m.index_terms) => {
                    crate::number_query::index_terms_terms_query(t, field, arr).map_err(to_query_failure)?
                }
                FieldKind::Number(t) => match field_lookup(field, types)? {
                    Lookup::Terms => crate::number_query::terms_query(t, field, arr).map_err(to_query_failure)?,
                    Lookup::DocValues(_) => crate::number_query::dv_terms_query(t, field, arr).map_err(to_query_failure)?,
                },
                // DateFieldType: MappedFieldType.termsQuery
                FieldKind::Date(formatter, resolution) => {
                    let lookup = field_lookup(field, types)?;
                    default_terms_query(arr, |v| date_term(field, v, formatter, resolution, lookup, Some(types)))?
                }
                // BooleanFieldType.termsQuery: a TermInSetQuery over the
                // indexed values, else the doc-values term query of each
                // distinct value
                FieldKind::Boolean => match field_lookup(field, types)? {
                    Lookup::Terms => Query::TermSet {
                        field: field.into(),
                        terms: arr
                            .iter()
                            .map(|v| boolean_value(v).map(boolean_term))
                            .collect::<Result<_, _>>()
                            .map_err(to_query_failure)?,
                    },
                    Lookup::DocValues(_) => default_terms_query(arr, |v| {
                        let b = boolean_value(v).map_err(to_query_failure)? as i64;
                        Ok(Query::SortedNumericRange { field: field.into(), lo: b, hi: b })
                    })?,
                },
                FieldKind::Ip => {
                    crate::ip_query::terms_query(field, arr, field_lookup(field, types)?).map_err(to_query_failure)?
                }
                // MappedFieldType.termsQuery: the termQuery of each value
                FieldKind::Range(rt, formatter) => {
                    let indexed = types.mapped(field).is_some_and(|m| m.indexed);
                    default_terms_query(arr, |v| crate::range_query::term_query(field, rt, indexed, formatter, v))?
                }
                FieldKind::Unmapped => Query::MatchNone,
                // MappedFieldType.termsQuery over UnsearchableFieldType's
                // termQuery
                FieldKind::Unsupported if types.unsearchable(field).is_some() => {
                    return Err(to_query_failure(types.unsearchable(field).expect("a failure")))
                }
                FieldKind::Unsupported if types.seq_no_on_coordinator(field) => Query::MatchNone,
                // IgnoredFieldType (a StringFieldType indexed with terms):
                // TermBasedFieldType.termsQuery, a TermInSetQuery
                FieldKind::Unsupported if field == "_ignored" => Query::TermSet {
                    field: field.into(),
                    terms: arr.iter().map(|v| value_to_string(v).map(String::into_bytes)).collect::<Result<_, _>>()?,
                },
                // ConstantFieldType.termsQuery: one matching value is enough
                FieldKind::Unsupported if types.is_constant(field) => {
                    let mut q = Query::MatchNone;
                    for v in arr {
                        if types.constant_matches(field, &value_to_string(v)?, false)? {
                            q = Query::MatchAll;
                            break;
                        }
                    }
                    q
                }
                // MappedFieldType.termsQuery: the termQuery of each value,
                // which these two refuse
                FieldKind::Unsupported
                    if field == es_data::document::TSID_FIELD || field == es_data::document::TS_ROUTING_HASH_FIELD =>
                {
                    return Err(err("query_shard_exception", format!("failed to create query: [{field}] is not searchable")))
                }
                // SparseVectorFieldType: MappedFieldType.termsQuery over its
                // termQuery (FeatureField.newLinearQuery of each feature)
                FieldKind::Unsupported
                    if types.mapped(field).is_some_and(|m| m.type_name == "sparse_vector" || m.type_name == "rank_features") =>
                {
                    default_terms_query(arr, |v| {
                        core_codec_lucene::feature_field::new_linear_query(field, value_to_string(v)?.as_bytes(), 1.0)
                            .map_err(|m| to_query_failure(err("illegal_argument_exception", m)))
                    })?
                }
                FieldKind::Runtime(_) => crate::runtime_fields::terms_query(field, arr, types).map_err(to_query_failure)?,
                // MappedFieldType.termsQuery over LookupRuntimeFieldType.termQuery
                FieldKind::Unsupported if types.mapped(field).is_some_and(|m| m.type_name == crate::lookup_fields::TYPE) => {
                    return Err(to_query_failure(crate::lookup_fields::not_searchable(field)))
                }
                // MappedFieldType.termsQuery over RankFeatureMetaFieldType.termQuery
                FieldKind::Unsupported if field == es_data::mapping::rank_feature::FEATURE_FIELD => return Err(feature_meta_query()),
                // TextFieldType and MatchOnlyTextFieldType.termsQuery: as
                // their termQuery
                FieldKind::Unsupported if crate::match_builders::is_unindexed_text(field, types) => {
                    return Err(crate::match_builders::not_indexed_nor_doc_values(field))
                }
                k => return Err(unsupported(format!("[terms] on {k:?} fields is not supported yet"))),
            };
            named(cx, "terms", name, Query::boosted(q, boost))
        }
        "match" => {
            let (q, name) = crate::match_builders::match_query(body, types)?;
            named(cx, "match", name, q)
        }
        "match_phrase" => {
            let (q, name) = crate::match_builders::match_phrase_query(body, types)?;
            named(cx, "match_phrase", name, q)
        }
        "match_phrase_prefix" => {
            let (q, name) = crate::match_builders::match_phrase_prefix_query(body, types)?;
            named(cx, "match_phrase_prefix", name, q)
        }
        "match_bool_prefix" => {
            let (q, name) = crate::match_builders::match_bool_prefix_query(body, types)?;
            named(cx, "match_bool_prefix", name, q)
        }
        "multi_match" => {
            let (q, name) = crate::multi_match::multi_match_query(body, types)?;
            named(cx, "multi_match", name, q)
        }
        "combined_fields" => {
            let (q, name) = crate::combined_fields::combined_fields_query(body, types)?;
            named(cx, "combined_fields", name, q)
        }
        "more_like_this" => {
            let (q, name) = crate::more_like_this::more_like_this_query(body, types)?;
            named(cx, "more_like_this", name, q)
        }
        "simple_query_string" => {
            let (q, name) = crate::simple_query_string::simple_query_string_query(body, types)?;
            named(cx, "simple_query_string", name, q)
        }
        "query_string" => {
            let (q, name) = crate::query_string::query_string_query(body, types)?;
            named(cx, "query_string", name, q)
        }
        "range" => {
            let (field, spec) = single_field("range", body)?;
            let field = types.resolve(field);
            let o = spec.as_object().ok_or_else(|| err("parsing_exception", "[range] malformed"))?;
            check_keys(
                "range",
                o,
                KeyStyle::Manual,
                &["gte", "gt", "lte", "lt", "format", "boost", "_name", "relation", "time_zone"],
                &[],
            )?;
            let (boost, name) = standard_fields("range", o, body)?;
            // RangeQueryBuilder.relation: checked as the query is parsed;
            // only the range field types read it
            let relation = o.get("relation").map(crate::range_query::parse_relation).transpose()?;
            let forced = range_format(o)?;
            let zone = range_zone(o)?;
            types.require_mapped(field)?;
            let kind = types.kind(field);
            let unbounded = {
                let bounds = range_bounds(o);
                bounds.from.is_none() && bounds.to.is_none()
            };
            let q = match kind {
                // the shard's rewrite first (DateFieldType.isFieldWithinQuery):
                // a field with neither points nor doc values is disjoint
                // from every range
                FieldKind::Date(..) if types.mapped(field).is_some_and(|m| !m.indexed && !m.doc_values) => {
                    Query::MatchNone
                }
                FieldKind::Unmapped => Query::MatchNone,
                // RangeQueryBuilder.doToQuery: a range without bounds is
                // the exists query of the field (the _field_names field is
                // enabled on every index this node serves)
                _ if unbounded => exists_query(field, types)?,
                FieldKind::Date(formatter, resolution) => {
                    let lookup = field_lookup(field, types)?;
                    date_range(field, range_bounds(o), formatter, resolution, forced.as_ref(), zone, lookup, Some(types))?
                }
                FieldKind::Number(_) if types.is_murmur3(field) => return Err(murmur3_refusal(field, true)),
                FieldKind::Number(t) if types.mapped(field).is_some_and(|m| m.index_terms) => {
                    let bounds = range_bounds(o);
                    crate::number_query::index_terms_range_query(t, field, bounds.from, bounds.to).map_err(to_query_failure)?
                }
                FieldKind::Number(t) => {
                    let points = field_lookup(field, types)? == Lookup::Terms;
                    let bounds = range_bounds(o);
                    let q = crate::number_query::range_query(t, field, bounds.from, bounds.to, points).map_err(to_query_failure)?;
                    number_index_sort_range(t, field, q, types)
                }
                FieldKind::Ip => {
                    let bounds = range_bounds(o);
                    crate::ip_query::range_query(field, bounds.from, bounds.to, field_lookup(field, types)?).map_err(to_query_failure)?
                }
                // RangeFieldType.rangeQuery: an end's inclusion is kept
                // whether or not it has a value; the query's format, else
                // the field's, reads a date
                FieldKind::Range(rt, formatter) => {
                    let (mut from, mut to): (crate::range_query::RangeEnd, crate::range_query::RangeEnd) = ((None, true), (None, true));
                    for (key, v) in o {
                        let value = (!v.is_null()).then_some(v);
                        match key.as_str() {
                            "gt" | "gte" => from = (value, key == "gte"),
                            "lt" | "lte" => to = (value, key == "lte"),
                            _ => {}
                        }
                    }
                    let indexed = types.mapped(field).is_some_and(|m| m.indexed);
                    let parser = forced.as_ref().unwrap_or(formatter);
                    let relation = relation.unwrap_or(core_codec_lucene::range_field::RangeRelation::Intersects);
                    crate::range_query::range_query(field, rt, indexed, parser, from, to, relation, zone)?
                }
                FieldKind::Boolean => {
                    let bounds = range_bounds(o);
                    boolean_range_query(
                        field,
                        bounds.from.map(|(v, _)| v),
                        bounds.to.map(|(v, _)| v),
                        bounds.from.is_some_and(|(_, incl)| incl),
                        bounds.to.is_some_and(|(_, incl)| incl),
                        types,
                    )
                    .map_err(to_query_failure)?
                }
                // RangeQueryBuilder.doToQuery: no bound is an exists query;
                // else the key's or the root's TermRangeQuery
                FieldKind::FlattenedKeyed => {
                    let keyed = types.flattened_key(field).expect("a key");
                    let bounds = range_bounds(o);
                    let from = bounds.from.map(|(v, incl)| value_to_string(v).map(|s| (s, incl))).transpose()?;
                    let to = bounds.to.map(|(v, incl)| value_to_string(v).map(|s| (s, incl))).transpose()?;
                    match (&from, &to) {
                        (None, None) => exists_query(field, types)?,
                        _ => keyed.range(
                            from.as_ref().map(|(s, _)| s.as_str()),
                            to.as_ref().map(|(s, _)| s.as_str()),
                            from.as_ref().is_some_and(|(_, incl)| *incl),
                            to.as_ref().is_some_and(|(_, incl)| *incl),
                        )?,
                    }
                }
                FieldKind::Keyword if types.mapped(field).is_some_and(|m| m.type_name == "flattened") => {
                    let indexed = types.mapped(field).is_some_and(|m| m.indexed);
                    let bounds = range_bounds(o);
                    let from = bounds.from.map(|(v, incl)| value_to_string(v).map(|s| (s, incl))).transpose()?;
                    let to = bounds.to.map(|(v, incl)| value_to_string(v).map(|s| (s, incl))).transpose()?;
                    match (&from, &to) {
                        (None, None) => exists_query(field, types)?,
                        _ => {
                            // StringFieldType.rangeQuery
                            crate::multi_term::check_string_query(field, types, |_| true, expensive::range)?;
                            crate::flattened_query::root_range(
                                field,
                                indexed,
                                from.as_ref().map(|(s, _)| s.as_str()),
                                to.as_ref().map(|(s, _)| s.as_str()),
                                from.as_ref().is_none_or(|(_, incl)| *incl),
                                to.as_ref().is_none_or(|(_, incl)| *incl),
                            )?
                        }
                    }
                }
                // StringFieldType.rangeQuery: a TermRangeQuery over the
                // bounds' text
                // (an unindexed text field's too)
                FieldKind::Keyword | FieldKind::Text | FieldKind::Unsupported
                    if !matches!(kind, FieldKind::Unsupported) || crate::match_builders::is_unindexed_text(field, types) =>
                {
                    let bounds = range_bounds(o);
                    let from = bounds.from.map(|(v, incl)| value_to_string(v).map(|s| (s, incl))).transpose()?;
                    let to = bounds.to.map(|(v, incl)| value_to_string(v).map(|s| (s, incl))).transpose()?;
                    crate::multi_term::string_range_query(
                        field,
                        from.as_ref().map(|(s, _)| s.as_str()),
                        to.as_ref().map(|(s, _)| s.as_str()),
                        from.as_ref().is_none_or(|(_, incl)| *incl),
                        to.as_ref().is_none_or(|(_, incl)| *incl),
                        types,
                    )
                    .map_err(to_query_failure)?
                }
                // SimpleMappedFieldType.rangeQuery's default (the _id field
                // type's), an IllegalArgumentException
                // SearchExecutionContext.toQuery wraps
                FieldKind::Id => {
                    return Err(err("query_shard_exception", "failed to create query: Field [_id] of type [_id] does not support range queries"))
                }
                FieldKind::Unsupported if no_range_queries(field, types).is_some() => {
                    return Err(to_query_failure(no_range_queries(field, types).expect("a failure")))
                }
                FieldKind::Unsupported if types.seq_no_on_coordinator(field) => Query::MatchNone,
                FieldKind::Runtime(_) => {
                    let bounds = range_bounds(o);
                    crate::runtime_fields::range_query(field, bounds.from, bounds.to, forced.as_ref(), zone, types).map_err(to_query_failure)?
                }
                k => return Err(unsupported(format!("[range] on {k:?} fields is not supported yet"))),
            };
            named(cx, "range", name, Query::boosted(q, boost))
        }
        "ids" => {
            // IdsQueryBuilder: a set of ids; none rewrites to match_none
            // (so does an index without mappings, which holds no documents
            // either); toQuery is the _id field type's termsQuery
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[ids] malformed"))?;
            let parsed = object_parser_query((|| {
                check_keys("ids", o, KeyStyle::ObjectParser, &["values", "boost", "_name"], &[])?;
                // declareStringArray: an array, or one string for a list of one
                let values = match o.get("values") {
                    None => &[][..],
                    Some(v) => {
                        check_value_type("ids", "values", ValueType::StringArray, v)?;
                        match v {
                            Value::Array(a) => &a[..],
                            _ => std::slice::from_ref(v),
                        }
                    }
                };
                let mut ids: Vec<String> = Vec::new();
                for v in values {
                    // XContentParser.text(): a value token's text (DIVERGENCES
                    // D-0001: the message without the parser's position)
                    let id = match v {
                        Value::Null | Value::Object(_) | Value::Array(_) => {
                            let e = err(
                                "illegal_argument_exception",
                                format!("Expected text but found {}", crate::match_builders::token_name(v)),
                            );
                            return Err(failed_to_parse_field("ids", "values", e));
                        }
                        _ => value_to_string(v)?,
                    };
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                Ok((ids, object_parser_standard_fields("ids", o, body)?))
            })())?;
            let (ids, (boost, name)) = parsed;
            if ids.is_empty() {
                return named(cx, "ids", name, Query::MatchNone);
            }
            // doToQuery's IllegalArgumentException, wrapped by
            // SearchExecutionContext.toQuery
            let max = types.limits().max_result_window;
            if ids.len() > max {
                return Err(to_query_failure(err(
                    "illegal_argument_exception",
                    format!("Too many ids specified, allowed max result window is [{max}]"),
                )));
            }
            named(cx, "ids", name, Query::boosted(encoded_ids(&ids, types)?, boost))
        }
        "bool" => {
            let o = body.as_object().ok_or_else(|| err("parsing_exception", "[bool] malformed"))?;
            check_keys(
                "bool",
                o,
                KeyStyle::ObjectParser,
                &["must", "should", "must_not", "filter", "adjust_pure_negative", "minimum_should_match", "_name", "boost"],
                &[],
            )?;
            // an ObjectParser: the fields in document order, the boost
            // checked where it stands, a failure to parse a field wrapped
            // (failed_to_parse_field). Elasticsearch parses the whole
            // query before it builds any of it: a clause that fails only
            // to build fails once the rest has parsed, so that a later
            // failure to parse comes first
            let (mut must, mut should, mut must_not, mut filter) = (vec![], vec![], vec![], vec![]);
            let mut boost = 1.0;
            let mut minimum_should_match = None;
            let mut adjust_pure_negative = true;
            let mut unbuilt: Option<DslError> = None;
            let mut query_name = None;
            // BoolQueryBuilder.extractInnerHitBuilders: the inner hits of
            // the filter clauses, then the must, then the should ones
            // (none of must_not)
            let outer_inner_hits = std::mem::take(&mut cx.inner_hits);
            let mut clause_inner_hits: [Vec<crate::inner_hits::InnerHitDef>; 3] = Default::default();
            for (key, v) in o {
                let field = |e: DslError| failed_to_parse_field("bool", key, e);
                let clauses = match key.as_str() {
                    "must" => &mut must,
                    "should" => &mut should,
                    "must_not" => &mut must_not,
                    "filter" => &mut filter,
                    "boost" => {
                        check_value_type("bool", key, ValueType::Float, v)?;
                        boost = boost_value("bool", v).map_err(field)?;
                        check_boost("bool", body, boost).map_err(field)?;
                        continue;
                    }
                    // declareField(textOrNull, VALUE)
                    "minimum_should_match" => {
                        check_value_type("bool", key, ValueType::Value, v)?;
                        minimum_should_match = crate::multi_term::text_or_null("bool", key, v).map_err(field)?;
                        continue;
                    }
                    "adjust_pure_negative" => {
                        check_value_type("bool", key, ValueType::Boolean, v)?;
                        adjust_pure_negative = crate::multi_term::boolean_value("bool", key, v).map_err(field)?;
                        continue;
                    }
                    "_name" => {
                        check_value_type("bool", key, ValueType::String, v)?;
                        query_name = v.as_str().map(str::to_string);
                        continue;
                    }
                    _ => continue,
                };
                check_value_type("bool", key, ValueType::ObjectArrayOrNull, v)?;
                let one: &[Value] = match v {
                    Value::Array(a) => a,
                    Value::Object(_) => std::slice::from_ref(v),
                    _ => &[],
                };
                for q in one {
                    let parsed = parse_query_in(q, types, cx);
                    let found = std::mem::take(&mut cx.inner_hits);
                    match key.as_str() {
                        "filter" => clause_inner_hits[0].extend(found),
                        "must" => clause_inner_hits[1].extend(found),
                        "should" => clause_inner_hits[2].extend(found),
                        _ => {}
                    }
                    match parsed {
                        Ok(q) => clauses.push(q),
                        Err(e) if is_parse_failure(&e) => return Err(field(e)),
                        Err(e) => {
                            unbuilt.get_or_insert(e);
                        }
                    }
                }
            }
            if let Some(e) = unbuilt {
                return Err(e);
            }
            cx.inner_hits = outer_inner_hits;
            cx.inner_hits.extend(clause_inner_hits.into_iter().flatten());
            let name = query_name;
            let q = bool_query(must, should, must_not, filter, minimum_should_match.as_deref(), adjust_pure_negative)?;
            named(cx, "bool", name, Query::boosted(q, boost))
        }
        "nested" => parse_nested(body, types, cx),
        "parent_id" => crate::join_query::parse_parent_id(body, types, cx),
        "bitmap_terms" => crate::bitmap_terms::parse(body, types, cx),
        "percolate" => crate::percolator::parse(body, types, cx),
        "has_child" => crate::join_query::parse_has_child(body, types, cx),
        "has_parent" => crate::join_query::parse_has_parent(body, types, cx),
        "prefix" | "wildcard" | "regexp" => {
            use crate::multi_term::MultiTerm;
            let kind = match name.as_str() {
                "prefix" => MultiTerm::Prefix,
                "wildcard" => MultiTerm::Wildcard,
                _ => MultiTerm::Regexp,
            };
            let parsed = crate::multi_term::parse(kind, body)?;
            let q = crate::multi_term::to_query(&parsed, types)?;
            named(cx, kind.name(), parsed.name, Query::boosted(q, parsed.boost))
        }
        "script" => crate::script_query::parse(body, types, cx),
        "terms_set" => crate::terms_set::parse(body, types, cx),
        "knn" => match &mut cx.knn {
            // AbstractQueryBuilder.parseInnerQueryBuilder
            Some(_) if !body.is_object() => {
                Err(err("parsing_exception", "[knn] query malformed, no start_object after query name"))
            }
            Some(count) => {
                *count += 1;
                let q = Query::Rewrite(*count - 1);
                cx.knn_scopes.push(cx.nested_scope.clone());
                // KnnVectorQueryBuilder's name (a string; any other value
                // fails its parse, which the caller runs)
                let name = body.get("_name").and_then(Value::as_str).map(str::to_string);
                named(cx, "knn", name, q)
            }
            None => Err(unsupported("the [knn] query is not supported yet")),
        },
        // DenseVectorQueryBuilder: numbered with the knn queries, whose
        // shard-level search it shares
        "dense_vector" => match &mut cx.knn {
            Some(_) if !body.is_object() => {
                Err(err("parsing_exception", "[dense_vector] query malformed, no start_object after query name"))
            }
            Some(count) => {
                *count += 1;
                let q = Query::Rewrite(*count - 1);
                cx.knn_scopes.push(cx.nested_scope.clone());
                let name = body.get("_name").and_then(Value::as_str).map(str::to_string);
                named(cx, "dense_vector", name, q)
            }
            None => Err(unsupported("the [dense_vector] query is not supported yet")),
        },
        "intervals" => {
            let (q, name) = crate::intervals_query::parse(body, types)?;
            named(cx, "intervals", name, q)
        }
        "fuzzy" => {
            let (q, name) = crate::match_builders::fuzzy_query(body, types)?;
            named(cx, "fuzzy", name, q)
        }
        span if crate::span_query::SPAN_QUERIES.contains(&span) => crate::span_query::parse(span, body, types, cx),
        other if REGISTERED_QUERIES.contains(&other) => Err(unsupported(format!("the [{other}] query is not supported yet"))),
        // parseInnerQueryBuilder: the registry's NamedObjectNotFoundException
        // as the cause, the registered names close to the name suggested
        // (DIVERGENCES D-0049: the names x-pack registers are not among them)
        other => Err(DslError {
            caused_by: vec![("named_object_not_found_exception", format!("unknown field [{other}]"))],
            ..err(
                "parsing_exception",
                format!("unknown query [{other}]{}", crate::aliases::did_you_mean(other, REGISTERED_QUERIES)),
            )
        }),
    }
}

/// InnerHitBuilder.fromXContent (its ObjectParser): the fields this node
/// serves read here, the fetch options kept for the search to parse
/// (their parsers read located nodes), the others refused.
pub(crate) fn parse_inner_hit_builder(v: &Value) -> Result<crate::inner_hits::InnerHitOptions, DslError> {
    parse_inner_hit_builder_in(v, false)
}

/// InnerHitBuilder.fromXContent for a collapse's inner hits
/// (ExpandSearchPhase), whose group searches also serve its sort,
/// highlight and inner collapse: kept as given, the sort and highlight
/// parsed by the caller.
pub(crate) fn parse_expand_inner_hit_builder(v: &Value) -> Result<crate::inner_hits::InnerHitOptions, DslError> {
    parse_inner_hit_builder_in(v, true)
}

fn parse_inner_hit_builder_in(v: &Value, expand: bool) -> Result<crate::inner_hits::InnerHitOptions, DslError> {
    const BASE: &[&str] = &[
        "name", "ignore_unmapped", "from", "size", "explain", "version", "seq_no_primary_term", "track_scores",
        "stored_fields", "docvalue_fields", "fields", "_source", "highlight",
    ];
    const EXPANDED: &[&str] = &[
        "name", "ignore_unmapped", "from", "size", "explain", "version", "seq_no_primary_term", "track_scores",
        "stored_fields", "docvalue_fields", "fields", "_source", "sort", "highlight", "collapse",
    ];
    let (served, unserved): (&[&str], &[&str]) =
        if expand { (EXPANDED, &["script_fields"]) } else { (BASE, &["script_fields", "sort", "collapse"]) };
    const P: &str = "inner_hits";
    let obj = v.as_object().expect("an object");
    let mut o = crate::inner_hits::InnerHitOptions::default();
    for (key, v) in obj {
        if !served.contains(&key.as_str()) {
            check_keys(P, &serde_json::Map::from_iter([(key.clone(), v.clone())]), KeyStyle::ObjectParser, served, unserved)?;
        }
        let field = |e: DslError| failed_to_parse_field(P, key, e);
        let int = |v: &Value| -> Result<i32, DslError> {
            check_value_type_int(P, key, v)?;
            crate::simple_query_string::int_param(P, v).map_err(field)
        };
        let boolean = |v: &Value| -> Result<bool, DslError> {
            check_value_type(P, key, ValueType::Boolean, v)?;
            crate::simple_query_string::bool_param(P, key, v).map_err(field)
        };
        match key.as_str() {
            "name" => {
                check_value_type(P, key, ValueType::String, v)?;
                o.name = v.as_str().map(str::to_string);
            }
            // the nested query's own ignore_unmapped replaces it
            "ignore_unmapped" => {
                boolean(v)?;
            }
            "from" => {
                let n = int(v)?;
                if n < 0 {
                    return Err(field(err("illegal_argument_exception", "illegal from value, at least 0 or higher")));
                }
                o.from = n;
            }
            "size" => {
                let n = int(v)?;
                if n < 0 {
                    return Err(field(err("illegal_argument_exception", "illegal size value, at least 0 or higher")));
                }
                o.size = n;
            }
            "explain" => o.explain = boolean(v)?,
            "version" => o.version = boolean(v)?,
            "seq_no_primary_term" => o.seq_no_primary_term = boolean(v)?,
            "track_scores" => o.track_scores = boolean(v)?,
            "stored_fields" => {
                check_value_type(P, key, ValueType::StringArray, v)?;
                o.stored_fields = Some(v.clone());
            }
            "docvalue_fields" | "fields" => {
                if !matches!(v, Value::Object(_) | Value::Array(_)) {
                    return Err(err(
                        "x_content_parse_exception",
                        format!("[{P}] {key} doesn't support values of type: {}", crate::match_builders::token_name(v)),
                    ));
                }
                let list = match v {
                    Value::Object(_) => Value::Array(vec![v.clone()]),
                    _ => v.clone(),
                };
                if key == "fields" {
                    o.fields = Some(list);
                } else {
                    o.docvalue_fields = Some(list);
                }
            }
            "_source" => {
                if matches!(v, Value::Number(_) | Value::Null) {
                    return Err(err(
                        "x_content_parse_exception",
                        format!("[{P}] _source doesn't support values of type: {}", crate::match_builders::token_name(v)),
                    ));
                }
                o.source = Some(v.clone());
            }
            // declareField(.., OBJECT_ARRAY): SortBuilder.fromXContent
            "sort" => {
                check_value_type(P, key, ValueType::ObjectArray, v)?;
                o.sort = Some(v.clone());
            }
            "highlight" => {
                check_value_type(P, key, ValueType::Object, v)?;
                o.highlight = Some(v.clone());
            }
            // the inner collapse: an object holding a `field` string and
            // nothing else
            "collapse" => {
                check_value_type(P, key, ValueType::Object, v)?;
                let inner = match v.as_object() {
                    Some(m) if m.len() == 1 => m.get("field").and_then(Value::as_str),
                    _ => None,
                };
                match inner {
                    Some(f) => o.collapse = Some(f.to_string()),
                    None => return Err(field(err("parsing_exception", "Invalid token in the inner collapse"))),
                }
            }
            _ => unreachable!("checked"),
        }
    }
    Ok(o)
}

/// ObjectParser.ValueType.INT: a number or a string.
fn check_value_type_int(parser: &str, field: &str, v: &Value) -> Result<(), DslError> {
    check_value_type(parser, field, ValueType::Float, v)
}

/// NestedQueryBuilder.fromXContent, then toQuery: the inner query (built
/// with the path as the current nested level) joined to the parents of
/// the path's documents: the nearest enclosing nested query's path that
/// is an ancestor of it, else the root documents. A query that might
/// match other documents than the path's is filtered by the path first.
fn parse_nested(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    use core_codec_lucene::search::ScoreMode;
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", "[nested] query malformed, no start_object after query name"))?;
    let mut path: Option<String> = None;
    let mut query: Option<&Value> = None;
    let mut score_mode = ScoreMode::Avg;
    let mut ignore_unmapped = false;
    let mut boost = 1.0f32;
    let mut query_name = None;
    let mut inner_hit: Option<crate::inner_hits::InnerHitOptions> = None;
    for (key, v) in obj {
        match v {
            Value::Object(_) => match key.as_str() {
                "query" => query = Some(v),
                "inner_hits" => inner_hit = Some(parse_inner_hit_builder(v)?),
                other => return Err(err("parsing_exception", format!("[nested] query does not support [{other}]"))),
            },
            Value::Array(_) => {
                return Err(unsupported(format!("[nested] an array for [{key}] is not supported yet")));
            }
            _ => match key.as_str() {
                "path" => path = Some(value_to_string(v)?),
                "score_mode" => {
                    score_mode = match value_to_string(v)?.as_str() {
                        "none" => ScoreMode::None,
                        "min" => ScoreMode::Min,
                        "max" => ScoreMode::Max,
                        "avg" => ScoreMode::Avg,
                        "sum" => ScoreMode::Total,
                        other => {
                            return Err(err(
                                "illegal_argument_exception",
                                format!("No score mode for child query [{other}] found"),
                            ))
                        }
                    }
                }
                "ignore_unmapped" => {
                    ignore_unmapped = match v {
                        Value::Bool(b) => *b,
                        Value::String(s) if s == "true" || s == "false" => s == "true",
                        other => return Err(unsupported(format!("[nested] an [ignore_unmapped] of [{other}] is not supported yet"))),
                    }
                }
                "boost" => boost = boost_value("nested", v)?,
                "_name" => query_name = Some(name_text("nested", v)?),
                other => return Err(err("parsing_exception", format!("[nested] query does not support [{other}]"))),
            },
        }
    }
    let Some(path) = path else {
        return Err(err("illegal_argument_exception", "[nested] requires 'path' field"));
    };
    let Some(query) = query else {
        return Err(err("illegal_argument_exception", "[nested] requires 'query' field"));
    };
    // NestedQueryBuilder.toQuery refuses before it builds the inner query
    // (whose parse failures the coordinator's parse already reported)
    types.check_expensive(expensive::joining)?;
    // NestedScope.nearestAncestorOf, taken before the path becomes the level
    let ancestor = crate::nested_helper::nearest_ancestor_of(&cx.nested_scope, &path).map(str::to_string);
    // the inner hits under the query: this one's children, or lost when
    // it has none (NestedQueryBuilder.extractInnerHitBuilders)
    let outer_inner_hits = std::mem::take(&mut cx.inner_hits);
    cx.nested_scope.push(path.clone());
    let inner = parse_query_in(query, types, cx);
    cx.nested_scope.pop();
    let children = std::mem::replace(&mut cx.inner_hits, outer_inner_hits);
    let inner = inner?;
    check_boost("nested", body, boost)?;
    if types.nested(&path).is_none() {
        if ignore_unmapped {
            // NestedInnerHitContextBuilder.doBuild: no nested mapper, its
            // inner hits ignored as unmapped
            return named(cx, "nested", query_name, Query::MatchNone);
        }
        return Err(err("query_shard_exception", format!("[nested] failed to find nested object under path [{path}]")));
    }
    if let Some(options) = inner_hit {
        cx.inner_hits.push(crate::inner_hits::InnerHitDef {
            name: options.name.clone().unwrap_or_else(|| path.clone()),
            path: path.clone(),
            query: inner.clone(),
            options,
            children,
            join: None,
        });
    }
    let parents = match &ancestor {
        None => crate::nested_helper::non_nested_filter(),
        Some(level) => crate::nested_helper::nested_type_filter(level),
    };
    // ToParentBlockJoinQuery requires that the inner query only matches
    // documents in its child space
    let child = if crate::nested_helper::might_match_non_nested_docs(&inner, &path, types) {
        crate::nested_helper::filtered(inner, crate::nested_helper::nested_type_filter(&path))
    } else {
        inner
    };
    let q = Query::boosted(Query::ToParentBlockJoin { child: Box::new(child), parents: Box::new(parents), score_mode }, boost);
    named(cx, "nested", query_name, q)
}

/// BoolQueryBuilder.doToQuery: no clause matches everything; the minimum
/// should match (Queries.applyMinimumShouldMatch, its failure wrapped by
/// SearchExecutionContext.toQuery); a pure negative query matching every
/// other document (fixNegativeQueryIfNeeded, with adjust_pure_negative).
/// One clause stands for the query as BooleanQuery.rewrite would let it: a
/// SHOULD or MUST clause with no minimum, a SHOULD clause with a minimum
/// of 1.
fn bool_query(
    must: Vec<Query>,
    should: Vec<Query>,
    must_not: Vec<Query>,
    mut filter: Vec<Query>,
    minimum_should_match: Option<&str>,
    adjust_pure_negative: bool,
) -> Result<Query, DslError> {
    if must.is_empty() && should.is_empty() && must_not.is_empty() && filter.is_empty() {
        return Ok(Query::MatchAll); // ALL_DOCS_INSTANCE
    }
    let msm = match minimum_should_match {
        None => 0,
        Some(spec) => crate::queries::calculate_min_should_match(should.len() as i32, spec).map_err(to_query_failure)?.max(0),
    };
    if adjust_pure_negative && must.is_empty() && should.is_empty() && filter.is_empty() {
        filter.push(Query::MatchAll); // fixNegativeQueryIfNeeded
    }
    if must.len() + should.len() + must_not.len() + filter.len() == 1 {
        let single_should = should.len() == 1;
        match msm {
            0 => {
                if let Some(q) = must.into_iter().chain(should).next() {
                    return Ok(q);
                }
            }
            1 if single_should => return Ok(should.into_iter().next().expect("one")),
            _ => {}
        }
        return Ok(Query::Bool { must: vec![], should: vec![], must_not, filter, minimum_should_match: msm });
    }
    Ok(Query::Bool { must, should, must_not, filter, minimum_should_match: msm })
}

/// ConstantScoreQueryBuilder.fromXContent, then doToQuery: the filter's
/// matches, each scoring the boost.
fn parse_constant_score(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", "[constant_score] query malformed, no start_object after query name"))?;
    let mut filter = None;
    for (key, v) in obj {
        match v {
            Value::Object(_) if key == "filter" => filter = Some(parse_query_in(v, types, cx)?),
            Value::Object(_) => {
                return Err(err("parsing_exception", format!("[constant_score] query does not support [{key}]")));
            }
            Value::Array(_) => return Err(err("parsing_exception", "unexpected token [START_ARRAY]")),
            _ if key == "boost" || key == "_name" => {}
            _ => return Err(err("parsing_exception", format!("[constant_score] query does not support [{key}]"))),
        }
    }
    let Some(filter) = filter else {
        return Err(err("parsing_exception", "[constant_score] requires a 'filter' element"));
    };
    let (boost, name) = standard_fields("constant_score", obj, body)?;
    named(cx, "constant_score", name, Query::boosted(Query::ConstantScore(Box::new(filter)), boost))
}

/// DisMaxQueryBuilder.fromXContent, then doToQuery: a DisjunctionMaxQuery
/// over the queries (none: match_none), its tie breaker checked as Lucene
/// builds it (a failure to create the query).
fn parse_dis_max(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", "[dis_max] query malformed, no start_object after query name"))?;
    let mut queries: Option<Vec<Query>> = None;
    let mut tie_breaker = 0.0f32;
    for (key, v) in obj {
        match v {
            Value::Object(_) | Value::Array(_) if key == "queries" => {
                let list = queries.get_or_insert_with(Vec::new);
                match v {
                    // the parser reads a query at every token up to the
                    // array's end, the end of an empty one included
                    Value::Array(a) if a.is_empty() => {
                        return Err(err("parsing_exception", "[_na] query malformed, must start with start_object"));
                    }
                    Value::Array(a) => {
                        for q in a {
                            list.push(parse_query_in(q, types, cx)?);
                        }
                    }
                    q => list.push(parse_query_in(q, types, cx)?),
                }
            }
            Value::Object(_) | Value::Array(_) => {
                return Err(err("parsing_exception", format!("[dis_max] query does not support [{key}]")));
            }
            _ => match key.as_str() {
                "tie_breaker" => tie_breaker = boost_value("dis_max", v)?,
                "boost" | "_name" => {}
                _ => return Err(err("parsing_exception", format!("[dis_max] query does not support [{key}]"))),
            },
        }
    }
    let Some(queries) = queries else {
        return Err(err("parsing_exception", "[dis_max] requires 'queries' field with at least one clause"));
    };
    let (boost, name) = standard_fields("dis_max", obj, body)?;
    if queries.is_empty() {
        // "no clauses for dismax query."
        return named(cx, "dis_max", name, Query::MatchNone);
    }
    let q = Query::dis_max(queries, tie_breaker)
        .map_err(|e| err("query_shard_exception", format!("failed to create query: {e}")))?;
    named(cx, "dis_max", name, Query::boosted(q, boost))
}

/// Operator.fromString on the parser's text: valueOf of the upper-cased
/// name ("or" or "and" here).
pub(crate) fn operator_from_string(v: &Value) -> Result<String, DslError> {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => return Err(unsupported("a [match] [operator] that is not a value is not supported yet")),
    };
    let upper = text.to_uppercase();
    match upper.as_str() {
        "OR" | "AND" => Ok(upper.to_lowercase()),
        _ => Err(err("illegal_argument_exception", format!("No enum constant org.elasticsearch.index.query.Operator.{upper}"))),
    }
}

/// AbstractIdFieldType.termsQuery: a TermInSetQuery over the encoded ids.
fn id_terms(values: &[Value], types: &FieldTypes) -> Result<Query, DslError> {
    let ids: Vec<String> = values.iter().map(value_to_string).collect::<Result<_, _>>()?;
    encoded_ids(&ids, types)
}

/// Uid.encodeId of each id. An empty one fails query creation, which
/// SearchExecutionContext.toQuery wraps (ES reports it as a shard failure;
/// the bare cause here, DIVERGENCES D-0001). On a slice-enabled index,
/// SliceIdFieldType.termsQuery: each id's slice-free search term.
pub(crate) fn encoded_ids(ids: &[String], types: &FieldTypes) -> Result<Query, DslError> {
    let FieldTypes::Mapping(m) = types;
    if m.slice_enabled {
        return Ok(Query::TermSet { field: "_id".into(), terms: ids.iter().map(|i| es_data::slice::search_term(i)).collect() });
    }
    if ids.iter().any(String::is_empty) {
        return Err(err("query_shard_exception", "failed to create query: Ids can't be empty"));
    }
    Ok(Query::TermSet { field: "_id".into(), terms: ids.iter().map(|i| es_codec::uid::encode_id(i)).collect() })
}

/// Murmur3FieldType: termQuery's IllegalArgumentException, and
/// MappedFieldType.rangeQuery's for a range, as query creation fails.
fn murmur3_refusal(field: &str, range: bool) -> DslError {
    let reason = if range {
        format!("Field [{field}] of type [murmur3] does not support range queries")
    } else {
        format!("Murmur3 fields are not searchable: [{field}]")
    };
    to_query_failure(err("illegal_argument_exception", reason))
}

pub(crate) fn term_query(field: &str, value: &Value, types: &FieldTypes) -> Result<Query, DslError> {
    match types.kind(field) {
        // termQuery is termsQuery of the one value
        FieldKind::Id => id_terms(std::slice::from_ref(value), types),
        FieldKind::Keyword | FieldKind::Text => string_term_query(field, value_to_string(value)?, types),
        FieldKind::FlattenedKeyed => types.flattened_key(field).expect("a key").term(&value_to_string(value)?),
        FieldKind::Number(_) if types.is_murmur3(field) => Err(murmur3_refusal(field, false)),
        FieldKind::Number(t) if types.mapped(field).is_some_and(|m| m.index_terms) => {
            crate::number_query::index_terms_term_query(t, field, value).map_err(to_query_failure)
        }
        FieldKind::Number(t) => {
            let points = field_lookup(field, types)? == Lookup::Terms;
            let q = crate::number_query::term_query(t, field, value, points).map_err(to_query_failure)?;
            // NumberType.termQuery over points and doc values: the
            // integer types (byte and short through INTEGER) and long (and
            // scaled_float through it) build IntField and LongField
            // .newExactQuery, an IndexSortSortedNumericDocValuesRangeQuery;
            // FloatField and DoubleField's exact query, and half_float's,
            // is the IndexOrDocValuesQuery alone
            let wrapped = matches!(t, NumberType::Byte | NumberType::Short | NumberType::Integer | NumberType::Long | NumberType::ScaledFloat(_));
            let exact = wrapped && points && types.mapped(field).is_some_and(|f| f.doc_values);
            Ok(if exact { crate::number_query::index_sort_exact(field, q) } else { q })
        }
        FieldKind::Date(formatter, resolution) => date_term(field, value, formatter, resolution, field_lookup(field, types)?, Some(types)),
        FieldKind::Boolean => {
            // BooleanFieldType.termQuery: the indexed value (T or F), else
            // the doc value (1 or 0)
            let lookup = field_lookup(field, types)?;
            let b = boolean_value(value).map_err(to_query_failure)?;
            Ok(match lookup {
                Lookup::Terms => Query::Term { field: field.into(), term: boolean_term(b) },
                Lookup::DocValues(_) => Query::SortedNumericRange { field: field.into(), lo: b as i64, hi: b as i64 },
            })
        }
        FieldKind::Ip => {
            crate::ip_query::term_query(field, value, field_lookup(field, types)?).map_err(to_query_failure)
        }
        FieldKind::Range(rt, formatter) => {
            let indexed = types.mapped(field).is_some_and(|m| m.indexed);
            crate::range_query::term_query(field, rt, indexed, formatter, value)
        }
        FieldKind::Runtime(_) => crate::runtime_fields::term_query(field, value, false, types).map_err(to_query_failure),
        FieldKind::Unmapped => Ok(Query::MatchNone),
        FieldKind::Unsupported if types.unsearchable(field).is_some() => {
            Err(to_query_failure(types.unsearchable(field).expect("a failure")))
        }
        FieldKind::Unsupported if types.seq_no_on_coordinator(field) => Ok(Query::MatchNone),
        FieldKind::Unsupported if field == ROUTING_FIELD => routing_terms_query(vec![value_to_string(value)?], true, types),
        // ConstantFieldType.termQuery
        FieldKind::Unsupported if types.is_constant(field) => types.constant_query(field, &value_to_string(value)?, false),
        // IgnoredFieldType (a StringFieldType indexed with terms):
        // TermBasedFieldType.termQuery
        FieldKind::Unsupported if field == "_ignored" => {
            Ok(Query::Term { field: field.into(), term: value_to_string(value)?.into_bytes() })
        }
        // TimeSeriesIdFieldType and TimeSeriesRoutingHashFieldType.termQuery
        // (an IllegalArgumentException SearchExecutionContext.toQuery wraps)
        FieldKind::Unsupported if field == es_data::document::TSID_FIELD || field == es_data::document::TS_ROUTING_HASH_FIELD => {
            Err(err("query_shard_exception", format!("failed to create query: [{field}] is not searchable")))
        }
        // TextFieldType and MatchOnlyTextFieldType.termQuery of a field
        // with neither terms nor values: failIfNotIndexedNorDocValuesFallback
        FieldKind::Unsupported if crate::match_builders::is_unindexed_text(field, types) => {
            Err(crate::match_builders::not_indexed_nor_doc_values(field))
        }
        // RankFeatureMetaFieldType.termQuery
        FieldKind::Unsupported if field == es_data::mapping::rank_feature::FEATURE_FIELD => Err(feature_meta_query()),
        // BinaryFieldType, AbstractGeometryFieldType and
        // DenseVectorFieldType.termQuery refuse every value
        FieldKind::Unsupported => match types.mapped(field).map(|m| m.type_name) {
            Some("binary") => Err(to_query_failure(err("illegal_argument_exception", "Binary fields do not support searching"))),
            // LookupRuntimeFieldType.termQuery
            Some(crate::lookup_fields::TYPE) => Err(to_query_failure(crate::lookup_fields::not_searchable(field))),
            Some("geo_point") => Err(to_query_failure(err(
                "illegal_argument_exception",
                format!("Geometry fields do not support exact searching, use dedicated geometry queries instead: [{field}]"),
            ))),
            Some("dense_vector") => Err(to_query_failure(err(
                "illegal_argument_exception",
                format!("Field [{field}] of type [dense_vector] doesn't support term queries"),
            ))),
            // SparseVectorFieldType.termQuery: FeatureField.newLinearQuery
            // of the feature with the weight 1
            // RankFeaturesFieldType.termQuery likewise
            Some("sparse_vector" | "rank_features") => {
                core_codec_lucene::feature_field::new_linear_query(field, value_to_string(value)?.as_bytes(), 1.0)
                    .map_err(|m| to_query_failure(err("illegal_argument_exception", m)))
            }
            // RankFeatureFieldType.termQuery
            Some("rank_feature") => Err(to_query_failure(err(
                "illegal_argument_exception",
                "Queries on [rank_feature] fields are not supported",
            ))),
            // PercolatorFieldType.termQuery
            Some("percolator") => {
                Err(err("query_shard_exception", "Percolator fields are not searchable directly, use a percolate query instead"))
            }
            _ => Err(unsupported(format!("term query on field [{field}] of this type is not supported yet"))),
        },
    }
}

const ROUTING_FIELD: &str = "_routing";

/// RoutingFieldType.termQuery (`single`) and termsQuery. Over terms: a
/// TermQuery or a TermInSetQuery. With doc values: the slow exact (set)
/// query on them, but on a slice-enabled index the exact query on
/// `_slice_key` (the index's primary sort, holding the same content): one
/// value's alone, several as a constant-score disjunction of them (a set
/// query on the encoded keys past the clause limit).
pub(crate) fn routing_terms_query(values: Vec<String>, single: bool, types: &FieldTypes) -> Result<Query, DslError> {
    let FieldTypes::Mapping(m) = types;
    if !m.routing_doc_values {
        let mut terms: Vec<Vec<u8>> = values.into_iter().map(String::into_bytes).collect();
        return Ok(match single {
            true => Query::Term { field: ROUTING_FIELD.into(), term: terms.pop().expect("one value") },
            false => Query::TermSet { field: ROUTING_FIELD.into(), terms },
        });
    }
    // failIfNotIndexedNorDocValuesFallback: a field of only doc values
    types.check_expensive(|| expensive::not_indexed(ROUTING_FIELD))?;
    if m.slice_enabled && es_data::feature_flags::slice_indexing() {
        let mut distinct: Vec<String> = Vec::new();
        for v in values {
            if !distinct.contains(&v) {
                distinct.push(v);
            }
        }
        // XSortedSetDocValuesRangeQuery.newSlowExactQuery: the range of the
        // one encoded key
        let key = |v: &str| {
            DvMatcher::exact(es_data::slice::encode_slice_key(v))
        };
        let exact = |v: &str| Query::DocValues { field: es_data::slice::SLICE_KEY_FIELD_NAME.into(), matcher: key(v) };
        if single || distinct.len() == 1 {
            return Ok(exact(&distinct[0]));
        }
        if distinct.len() > core_codec_lucene::intervals::max_clause_count() {
            let keys = distinct.iter().map(|v| es_data::slice::encode_slice_key(v)).collect();
            return Ok(Query::DocValues { field: es_data::slice::SLICE_KEY_FIELD_NAME.into(), matcher: DvMatcher::Terms(keys) });
        }
        let should = distinct.iter().map(|v| exact(v)).collect();
        let disjunction = Query::Bool { must: Vec::new(), should, must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 };
        return Ok(Query::ConstantScore(Box::new(disjunction)));
    }
    let terms = values.into_iter().map(String::into_bytes).collect();
    Ok(Query::DocValues { field: ROUTING_FIELD.into(), matcher: DvMatcher::Terms(terms) })
}

/// RankFeatureMetaFieldType.termQuery's refusal, wrapped by
/// SearchExecutionContext.toQuery.
fn feature_meta_query() -> DslError {
    to_query_failure(err("unsupported_operation_exception", "The [_feature] field may not be queried directly"))
}

/// DateFieldType.termQuery -> rangeQuery(v, v, true, true): [parse(v),
/// parse_up(v)], a number through the epoch_millis parser; over the
/// points, else the doc values.
fn date_term(
    field: &str,
    value: &Value,
    formatter: &es_data::date::DateFormatter,
    resolution: es_data::date::Resolution,
    lookup: Lookup,
    now: Option<&FieldTypes>,
) -> Result<Query, DslError> {
    // (inside SearchExecutionContext.toQuery: an instant outside the
    // resolution's range fails as "failed to create query")
    let parser = date_math_parser(formatter, None, value.is_number());
    let lo = date_bound(value, false, parser, resolution, now).map_err(to_query_failure)?;
    let hi = date_bound(value, true, parser, resolution, now).map_err(to_query_failure)?;
    let q = match lookup {
        Lookup::Terms => Query::LongRange { field: field.into(), lo, hi },
        Lookup::DocValues(_) => Query::SortedNumericRange { field: field.into(), lo, hi },
    };
    // DateFieldType.termQuery is its rangeQuery over the one value
    Ok(match now {
        Some(types) => types.index_sort_range(field, q),
        None => q,
    })
}

/// BooleanFieldType.indexedValueForSearch: a boolean, or its text
/// (BytesRef.utf8ToString, Object.toString of anything else), which must
/// be `true` or `false`.
fn boolean_value(value: &Value) -> Result<bool, DslError> {
    let text = match value {
        Value::Bool(b) => return Ok(*b),
        other => value_to_string(other)?,
    };
    match text.as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(err(
            "illegal_argument_exception",
            format!(
                "Can't parse boolean value [{}], expected [true] or [false]",
                es_data::inet::truncate_for_error(&text)
            ),
        )),
    }
}

/// The messages of the search.allow_expensive_queries refusals
/// (SearchService.ALLOW_EXPENSIVE_QUERIES' key in each).
pub(crate) mod expensive {
    use super::DslError;

    /// The ElasticsearchException a field type or query builder throws,
    /// under SearchExecutionContext.toQuery's QueryShardException: the
    /// root cause a response names (a plain Java exception of the same
    /// type name would not be)
    pub(crate) fn refused(message: String) -> DslError {
        let mut thrown = es_index::errors::EsException::new("exception", message.clone(), 500);
        thrown.is_elasticsearch = true;
        let failed = crate::multi_term::failed(message);
        let mut whole = es_index::errors::EsException::new("query_shard_exception", failed.reason.clone(), 400);
        whole.caused_by = Some(Box::new(thrown));
        DslError { to_query_cause: Some("exception"), exception: Some(Box::new(whole)), ..failed }
    }

    /// StringFieldType.fuzzyQuery, wildcardQuery, regexpQuery: `kind` is
    /// fuzzy, wildcard or regexp
    pub(crate) fn queries(kind: &str) -> String {
        format!("[{kind}] queries cannot be executed when 'search.allow_expensive_queries' is set to false.")
    }

    /// StringFieldType.prefixQuery
    pub(crate) fn prefix() -> String {
        "[prefix] queries cannot be executed when 'search.allow_expensive_queries' is set to false. For optimised prefix \
         queries on text fields please enable [index_prefixes]."
            .to_string()
    }

    /// StringFieldType.rangeQuery
    pub(crate) fn range() -> String {
        "[range] queries on [text] or [keyword] fields cannot be executed when 'search.allow_expensive_queries' is set to false."
            .to_string()
    }

    /// MappedFieldType.failIfNotIndexedNorDocValuesFallback (a field with
    /// only doc values) and TextFamilyFieldType.failIfExpensiveQueriesDisallowed
    pub(crate) fn not_indexed(field: &str) -> String {
        format!("Cannot search on field [{field}] since it is not indexed and 'search.allow_expensive_queries' is set to false.")
    }

    /// AbstractScriptFieldType.applyScriptContext
    pub(crate) fn runtime() -> String {
        "queries cannot be executed against runtime fields while [search.allow_expensive_queries] is set to [false].".to_string()
    }

    /// NestedQueryBuilder.toQuery
    pub(crate) fn joining() -> String {
        queries("joining")
    }

    /// ScriptScoreQueryBuilder.doToQuery
    pub(crate) fn script_score() -> String {
        queries("script score")
    }
}

/// SearchExecutionContext.toQuery: a failure other than a
/// QueryShardException or a ParsingException while a field type builds
/// its query becomes "failed to create query: {message}"; an
/// Elasticsearch exception inside stays the root cause the response
/// names, which is all this node reports of the wrapping (DIVERGENCES
/// D-0001).
pub(crate) fn to_query_failure(e: DslError) -> DslError {
    if es_index::errors::is_java_exception(e.kind) {
        DslError { to_query_cause: Some(e.kind), ..failed(e.reason) }
    } else {
        e
    }
}

/// BooleanFieldMapper.Values: the indexed term of a boolean.
fn boolean_term(b: bool) -> Vec<u8> {
    if b { b"T".to_vec() } else { b"F".to_vec() }
}

/// NumberType.rangeQuery of INTEGER (BYTE and SHORT through it) and LONG
/// (scaled_float through it): the range wrapped for an index sorted on
/// the field (FieldTypes::index_sort_range); the floating point types'
/// ranges as they are.
fn number_index_sort_range(t: NumberType, field: &str, q: Query, types: &FieldTypes) -> Query {
    match t {
        NumberType::Byte | NumberType::Short | NumberType::Integer | NumberType::Long | NumberType::ScaledFloat(_) => {
            types.index_sort_range(field, q)
        }
        _ => q,
    }
}

/// MappedFieldType.defaultTermsQuery: a constant-score disjunction of the
/// term query of each distinct value. Elasticsearch walks the values of a
/// HashSet (a string's hash is seeded per JVM); the request's order here,
/// which only decides which of several failing values is reported.
pub(crate) fn default_terms_query(
    values: &[Value],
    mut term: impl FnMut(&Value) -> Result<Query, DslError>,
) -> Result<Query, DslError> {
    let mut distinct: Vec<&Value> = Vec::new();
    for v in values {
        if !distinct.contains(&v) {
            distinct.push(v);
        }
    }
    if distinct.is_empty() {
        // a BooleanQuery without clauses
        return Ok(Query::MatchNone);
    }
    let should = distinct.into_iter().map(&mut term).collect::<Result<Vec<_>, _>>()?;
    Ok(Query::ConstantScore(Box::new(Query::Bool { must: vec![], should, must_not: vec![], filter: vec![], minimum_should_match: 0 })))
}

/// A range query's bounds as RangeQueryBuilder.fromXContent keeps them:
/// `gt` and `gte` set the lower bound, `lt` and `lte` the upper one, the
/// last of each pair in the body winning; a null bound is unbounded.
struct RangeBounds<'v> {
    /// the value and whether it is inclusive
    from: Option<(&'v Value, bool)>,
    to: Option<(&'v Value, bool)>,
}

fn range_bounds(o: &serde_json::Map<String, Value>) -> RangeBounds<'_> {
    let mut bounds = RangeBounds { from: None, to: None };
    for (key, v) in o {
        let bound = (!v.is_null()).then_some((v, key == "gte" || key == "lte"));
        match key.as_str() {
            "gt" | "gte" => bounds.from = bound,
            "lt" | "lte" => bounds.to = bound,
            _ => {}
        }
    }
    bounds
}

impl RangeBounds<'_> {
    /// whether a bound is a JSON number (a Number for
    /// resolveDateMathParser)
    fn has_number(&self) -> bool {
        [self.from, self.to].iter().flatten().any(|(v, _)| v.is_number())
    }
}

/// RangeQueryBuilder.format: the `format` option, checked as it is read
/// (DateFormatter.forPattern), the parser of every date bound when it has
/// text (getForceDateParser).
fn range_format(o: &serde_json::Map<String, Value>) -> Result<Option<es_data::date::DateFormatter>, DslError> {
    let text = match o.get("format") {
        None => return Ok(None),
        Some(Value::String(s)) => s.clone(),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
        Some(_) => return Err(unsupported("[range] a [format] that is not a string is not supported yet")),
    };
    match es_data::date::DateFormatter::for_pattern(&text) {
        Ok(f) => Ok((!text.trim().is_empty()).then_some(f)),
        Err(es_data::date::FormatError::Invalid(m, _)) => Err(err("illegal_argument_exception", m)),
        Err(es_data::date::FormatError::Unsupported(m)) => Err(unsupported(m)),
    }
}

/// RangeQueryBuilder.timeZone: ZoneId.of the `time_zone` text (UTC when
/// absent), whose DateTimeException fails as an IllegalArgumentException
/// wrapping it.
fn range_zone(o: &serde_json::Map<String, Value>) -> Result<TimeZone, DslError> {
    let text = match o.get("time_zone") {
        None => return Ok(TimeZone::UTC),
        Some(Value::String(s)) => s.clone(),
        Some(v @ (Value::Number(_) | Value::Bool(_))) => v.to_string(),
        Some(_) => return Err(unsupported("[range] a [time_zone] that is not a string is not supported yet")),
    };
    match TimeZone::of(&text) {
        Some(zone) => Ok(zone),
        None => Err(zone_failure(&text)),
    }
}

/// The IllegalArgumentException(DateTimeException) of ZoneId.of: an
/// unknown region id's ZoneRulesException; other malformed ids are not
/// modeled.
pub(crate) fn zone_failure(text: &str) -> DslError {
    if !es_data::java_time::is_region_id(text) || text.starts_with("SystemV/") {
        return unsupported(format!("the [time_zone] [{text}] is not supported yet"));
    }
    let reason = format!("Unknown time-zone ID: {text}");
    DslError {
        kind: "illegal_argument_exception",
        reason: format!("java.time.zone.ZoneRulesException: {reason}"),
        to_query_cause: None,
        caused_by: vec![("zone_rules_exception", reason)],
        exception: None,
    }
}

/// DateFieldType.resolveDateMathParser: the range's forced parser, else
/// epoch_millis when a bound is a number, else the field's.
pub(crate) fn date_math_parser<'f>(
    field: &'f es_data::date::DateFormatter,
    forced: Option<&'f es_data::date::DateFormatter>,
    has_number: bool,
) -> &'f es_data::date::DateFormatter {
    match forced {
        Some(f) => f,
        None if has_number => es_data::date::epoch_millis_formatter(),
        None => field,
    }
}

/// DateFieldType.parseToLong of a bound: its text (BytesRefs.toString, a
/// number in Java's notation) through the date math parser, in the
/// field's resolution.
pub(crate) fn date_bound(
    v: &Value,
    round_up: bool,
    parser: &es_data::date::DateFormatter,
    resolution: es_data::date::Resolution,
    now: Option<&FieldTypes>,
) -> Result<i64, DslError> {
    let text = match v {
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i.to_string(),
            (None, Some(u)) => u.to_string(),
            _ => es_data::java_fmt::java_double(n.as_f64().unwrap_or(0.0)),
        },
        other => value_to_string(other)?,
    };
    parse_date_in(parser, &text, round_up, resolution, now)
}

/// date_bound in the range's time zone
pub(crate) fn date_bound_in(
    v: &Value,
    round_up: bool,
    parser: &es_data::date::DateFormatter,
    resolution: es_data::date::Resolution,
    zone: TimeZone,
    now: Option<&FieldTypes>,
) -> Result<i64, DslError> {
    let text = match v {
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i.to_string(),
            (None, Some(u)) => u.to_string(),
            _ => es_data::java_fmt::java_double(n.as_f64().unwrap_or(0.0)),
        },
        other => value_to_string(other)?,
    };
    parse_date_in_zone(parser, &text, round_up, resolution, zone, now)
}

/// JavaDateMathParser.parse, then Resolution.convert: a date and its date
/// math ("now" reads the request's fixed current time; without one it is
/// refused as not supported), its failure a parse_exception that repeats the formatter's
/// message, an instant beyond a long (or outside the nanosecond range) an
/// illegal_argument_exception.
pub(crate) fn parse_date_in(
    parser: &es_data::date::DateFormatter,
    text: &str,
    round_up: bool,
    resolution: es_data::date::Resolution,
    now: Option<&FieldTypes>,
) -> Result<i64, DslError> {
    parse_date_in_zone(parser, text, round_up, resolution, TimeZone::UTC, now)
}

/// parse_date_in with the parser's time zone `zone`
pub(crate) fn parse_date_in_zone(
    parser: &es_data::date::DateFormatter,
    text: &str,
    round_up: bool,
    resolution: es_data::date::Resolution,
    zone: TimeZone,
    now: Option<&FieldTypes>,
) -> Result<i64, DslError> {
    use es_data::date::DateMathError;
    // the request's time is read (and the request then not cached) only
    // when the text starts with "now", as JavaDateMathParser calls its
    // supplier
    let now = match now.filter(|_| text.starts_with("now")).and_then(FieldTypes::now_millis) {
        Some(millis) => es_data::date::Now::At(millis),
        None => es_data::date::Now::Unsupported,
    };
    parser.parse_date_math_now_in(text, now, round_up, resolution, zone).map_err(|e| match e {
        DateMathError::Parse(reason, _) => err("parse_exception", reason),
        DateMathError::Convert(e) => err("illegal_argument_exception", e.message()),
        DateMathError::Unsupported(m) => unsupported(m),
    })
}

/// DateFieldType.dateRangeQuery: lower bound parsed with roundUp =
/// !includeLower (then +1 if exclusive), upper with roundUp = includeUpper
/// (then -1 if exclusive), in Java's wrapping long arithmetic.
fn date_range(
    field: &str,
    bounds: RangeBounds,
    formatter: &es_data::date::DateFormatter,
    resolution: es_data::date::Resolution,
    forced: Option<&es_data::date::DateFormatter>,
    zone: TimeZone,
    lookup: Lookup,
    now: Option<&FieldTypes>,
) -> Result<Query, DslError> {
    let parser = date_math_parser(formatter, forced, bounds.has_number());
    let mut lo = i64::MIN;
    let mut hi = i64::MAX;
    if let Some((v, inclusive)) = bounds.from {
        lo = date_bound_in(v, !inclusive, parser, resolution, zone, now)?;
        if !inclusive {
            lo = lo.wrapping_add(1);
        }
    }
    if let Some((v, inclusive)) = bounds.to {
        hi = date_bound_in(v, inclusive, parser, resolution, zone, now)?;
        if !inclusive {
            hi = hi.wrapping_sub(1);
        }
    }
    let query = if lo > hi {
        Query::MatchNone
    } else {
        let q = match lookup {
            Lookup::Terms => Query::LongRange { field: field.into(), lo, hi },
            Lookup::DocValues(_) => Query::SortedNumericRange { field: field.into(), lo, hi },
        };
        match now {
            Some(types) => types.index_sort_range(field, q),
            None => q,
        }
    };
    // handleNow: JavaDateMathParser read the request's time for a bound
    // starting with "now"
    let reads_now = |b: Option<(&Value, bool)>| matches!(b, Some((Value::String(t), _)) if t.starts_with("now"));
    Ok(match now {
        Some(FieldTypes::Mapping(m)) if m.analysis_wrappers && (reads_now(bounds.from) || reads_now(bounds.to)) => {
            crate::query_analyzer::including_now(query)
        }
        _ => query,
    })
}

/// MappedFieldType.rangeQuery(lower, upper, includeLower, includeUpper,
/// null, null, null, context) of a field over bounds given as text, as
/// the query_string query's ranges call it (an open bound is None): the
/// date, numeric and ip types parse the text, the string types take it as
/// a term (a flattened key refuses two open bounds), the types without
/// ranges fail.
pub(crate) fn text_range_query(
    field: &str,
    lower: Option<&str>,
    upper: Option<&str>,
    include_lower: bool,
    include_upper: bool,
    zone: TimeZone,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    let lower_value = lower.map(|t| Value::String(t.to_string()));
    let upper_value = upper.map(|t| Value::String(t.to_string()));
    let bounds = RangeBounds {
        from: lower_value.as_ref().map(|v| (v, include_lower)),
        to: upper_value.as_ref().map(|v| (v, include_upper)),
    };
    match types.kind(field) {
        FieldKind::Date(formatter, resolution) => {
            let lookup = field_lookup(field, types)?;
            date_range(field, bounds, formatter, resolution, None, zone, lookup, Some(types))
        }
        FieldKind::Number(_) if types.is_murmur3(field) => Err(murmur3_refusal(field, true)),
        FieldKind::Number(t) if types.mapped(field).is_some_and(|m| m.index_terms) => {
            crate::number_query::index_terms_range_query(t, field, bounds.from, bounds.to)
        }
        FieldKind::Number(t) => {
            let points = field_lookup(field, types)? == Lookup::Terms;
            crate::number_query::range_query(t, field, bounds.from, bounds.to, points).map(|q| number_index_sort_range(t, field, q, types))
        }
        FieldKind::Ip => {
            crate::ip_query::range_query(field, bounds.from, bounds.to, field_lookup(field, types)?)
        }
        FieldKind::FlattenedKeyed => {
            let keyed = types.flattened_key(field).expect("a key");
            keyed.range(lower, upper, include_lower, include_upper)
        }
        // a null relation: RangeType.createRangeQuery's intersects
        FieldKind::Range(rt, formatter) => {
            let indexed = types.mapped(field).is_some_and(|m| m.indexed);
            crate::range_query::range_query(
                field,
                rt,
                indexed,
                formatter,
                (lower_value.as_ref(), include_lower),
                (upper_value.as_ref(), include_upper),
                core_codec_lucene::range_field::RangeRelation::Intersects,
                zone,
            )
        }
        FieldKind::Keyword if types.mapped(field).is_some_and(|m| m.type_name == "flattened") => {
            let indexed = types.mapped(field).is_some_and(|m| m.indexed);
            crate::multi_term::check_string_query(field, types, |_| true, expensive::range)?;
            crate::flattened_query::root_range(field, indexed, lower, upper, include_lower || lower.is_none(), include_upper || upper.is_none())
        }
        FieldKind::Keyword | FieldKind::Text => {
            crate::multi_term::string_range_query(field, lower, upper, include_lower, include_upper, types)
        }
        FieldKind::Boolean => {
            boolean_range_query(field, lower_value.as_ref(), upper_value.as_ref(), include_lower, include_upper, types)
        }
        FieldKind::Id => Err(err("illegal_argument_exception", "Field [_id] of type [_id] does not support range queries")),
        FieldKind::Unsupported if no_range_queries(field, types).is_some() => Err(no_range_queries(field, types).expect("a failure")),
        FieldKind::Runtime(_) => crate::runtime_fields::range_query(field, bounds.from, bounds.to, None, zone, types),
        k => Err(unsupported(format!("[query_string] ranges on {k:?} fields are not supported yet"))),
    }
}

/// MappedFieldType.rangeQuery's default, an IllegalArgumentException, for
/// the served field types that keep it (binary, geo_point, dense_vector
/// and sparse_vector fields).
fn no_range_queries(field: &str, types: &FieldTypes) -> Option<DslError> {
    // UnsearchableFieldType.rangeQuery
    if let Some(e) = types.unsearchable(field) {
        return Some(e);
    }
    // ConstantFieldType keeps MappedFieldType's default
    if types.is_constant(field) {
        return Some(err("illegal_argument_exception", format!("Field [{field}] of type [{field}] does not support range queries")));
    }
    let ty = types
        .mapped(field)
        .map(|m| m.type_name)
        .filter(|t| {
            matches!(*t, "binary" | "geo_point" | "dense_vector" | "sparse_vector" | "rank_feature" | "rank_features" | crate::lookup_fields::TYPE)
        })?;
    Some(err("illegal_argument_exception", format!("Field [{field}] of type [{ty}] does not support range queries")))
}

/// BooleanFieldType.rangeQuery: a TermRangeQuery over the indexed values
/// (F and T); without terms, the slow doc values range over 0 and 1,
/// whose bounds keep Elasticsearch's arithmetic, an exclusive upper bound
/// moving the lower one (`lt: true` matches false and true alike).
pub(crate) fn boolean_range_query(
    field: &str,
    lower: Option<&Value>,
    upper: Option<&Value>,
    include_lower: bool,
    include_upper: bool,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    match field_lookup(field, types)? {
        Lookup::Terms => {
            let lower = lower.map(boolean_value).transpose()?.map(boolean_term);
            let upper = upper.map(boolean_value).transpose()?.map(boolean_term);
            Ok(crate::multi_term::term_range_query(
                field,
                Lookup::Terms,
                lower.as_deref(),
                upper.as_deref(),
                include_lower,
                include_upper,
            ))
        }
        Lookup::DocValues(_) => {
            let (mut l, mut u) = (0i64, 1i64);
            if let Some(v) = lower {
                l = boolean_value(v)? as i64;
                if !include_lower {
                    l = (l + 1).max(1);
                }
            }
            if let Some(v) = upper {
                u = boolean_value(v)? as i64;
                if !include_upper {
                    l = (l - 1).min(0);
                }
            }
            Ok(if l > u { Query::MatchNone } else { Query::SortedNumericRange { field: field.into(), lo: l, hi: u } })
        }
    }
}

/// MappedFieldType.Relation: how a shard's values of a field relate to a
/// range query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Within,
    Intersects,
    Disjoint,
}

/// DateFieldType.isFieldWithinQuery over a shard whose values of the field
/// lie in [min, max]: the range spec's bounds parsed as the range query
/// parses them, then compared.
pub(crate) fn date_range_relation(
    spec: &Value,
    formatter: &es_data::date::DateFormatter,
    resolution: es_data::date::Resolution,
    min: i64,
    max: i64,
) -> Result<Relation, DslError> {
    let o = spec.as_object().ok_or_else(|| err("parsing_exception", "[range] malformed"))?;
    let bounds = range_bounds(o);
    let forced = range_format(o)?;
    let zone = range_zone(o)?;
    let parser = date_math_parser(formatter, forced.as_ref(), bounds.has_number());
    let mut from = i64::MIN;
    if let Some((v, inclusive)) = bounds.from {
        from = date_bound_in(v, !inclusive, parser, resolution, zone, None)?;
        if !inclusive {
            if from == i64::MAX {
                return Ok(Relation::Disjoint);
            }
            from += 1;
        }
    }
    let mut to = i64::MAX;
    if let Some((v, inclusive)) = bounds.to {
        to = date_bound_in(v, inclusive, parser, resolution, zone, None)?;
        if !inclusive {
            if to == i64::MIN {
                return Ok(Relation::Disjoint);
            }
            to -= 1;
        }
    }
    Ok(if min >= from && max <= to {
        Relation::Within
    } else if max < from || min > to {
        Relation::Disjoint
    } else {
        Relation::Intersects
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse(q: Value) -> Result<Query, DslError> {
        let mut m = FieldMap::new();
        m.insert("k".to_string(), MappedField::new(FieldKind::Keyword, ExistsVia::FieldExists));
        parse_query(&q, &FieldTypes::Mapping(&m))
    }

    fn failure(q: Value) -> DslError {
        match parse(q) {
            Err(e) => e,
            Ok(_) => panic!("expected an error"),
        }
    }

    /// the (encoded) terms of a TermInSet on _id
    fn id_set(q: Value) -> Vec<Vec<u8>> {
        match parse(q).unwrap() {
            Query::TermSet { field, terms } if field == "_id" => terms,
            _ => panic!("expected a TermInSet on _id"),
        }
    }

    fn encoded(ids: &[&str]) -> Vec<Vec<u8>> {
        ids.iter().map(|i| es_codec::uid::encode_id(i)).collect()
    }

    fn matches_none(q: Value) -> bool {
        matches!(parse(q).unwrap(), Query::MatchNone)
    }

    #[test]
    fn index_limits_bound_terms_and_ids() {
        let mut m = FieldMap::new();
        m.insert("k".to_string(), MappedField::new(FieldKind::Keyword, ExistsVia::FieldExists));
        m.limits = QueryLimits { max_result_window: 2, max_terms_count: 2, ..QueryLimits::default() };
        let types = FieldTypes::Mapping(&m);
        assert!(parse_query(&json!({"terms": {"k": ["a", "b"]}}), &types).is_ok());
        let e = parse_query(&json!({"terms": {"k": ["a", "b", "a"]}}), &types).unwrap_err();
        assert_eq!(
            e.reason,
            "failed to create query: The number of terms [3] used in the Terms Query request has exceeded the allowed \
             maximum of [2]. This maximum can be set by changing the [index.max_terms_count] index level setting."
        );
        // an unmapped field rewrites to match_none first
        assert!(matches!(parse_query(&json!({"terms": {"u": ["a", "b", "c"]}}), &types), Ok(Query::MatchNone)));
        let e = parse_query(&json!({"ids": {"values": ["1", "2", "3"]}}), &types).unwrap_err();
        assert_eq!(e.reason, "failed to create query: Too many ids specified, allowed max result window is [2]");
    }

    #[test]
    fn unmapped_fields_fail_when_the_index_disallows_them() {
        let mut m = FieldMap::new();
        m.insert("k".to_string(), MappedField::new(FieldKind::Keyword, ExistsVia::FieldExists));
        m.limits = QueryLimits { allow_unmapped_fields: false, ..QueryLimits::default() };
        let types = FieldTypes::Mapping(&m);
        assert!(parse_query(&json!({"term": {"k": "a"}}), &types).is_ok());
        for q in [json!({"term": {"u": "a"}}), json!({"match": {"u": "a"}}), json!({"range": {"u": {"gte": 1}}})] {
            let e = parse_query(&q, &types).unwrap_err();
            assert_eq!((e.kind, e.reason.as_str()), ("query_shard_exception", "No field mapping can be found for the field with name [u]"));
        }
        // exists only asks whether the field is mapped
        assert!(matches!(parse_query(&json!({"exists": {"field": "u"}}), &types), Ok(Query::MatchNone)));
        // the default: an unmapped field matches nothing
        m.limits = QueryLimits::default();
        assert!(matches!(parse_query(&json!({"term": {"u": "a"}}), &FieldTypes::Mapping(&m)), Ok(Query::MatchNone)));
    }

    #[test]
    fn knn_queries_of_a_search_are_numbered() {
        let types = FieldTypes::Mapping(&FieldMap::new());
        let knn = json!({"knn": {"field": "v", "query_vector": [1]}});
        let q = json!({"bool": {"filter": knn, "should": [knn, {"bool": {"must": knn}}], "must_not": [knn]}});
        let rw = Query::Rewrite;
        let parsed = parse_search_query(&q, &types).unwrap();
        assert_eq!(parsed.knn_count, 4);
        assert_eq!(
            parsed.query,
            // an ObjectParser: the clauses in document order
            Query::Bool { must: vec![], should: vec![rw(1), rw(2)], must_not: vec![rw(3)], filter: vec![rw(0)], minimum_should_match: 0 }
        );
        let one = parse_search_query(&knn, &types).unwrap();
        assert_eq!((one.query, one.knn_count), (rw(0), 1));
        let e = parse_search_query(&json!({"knn": 5}), &types).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "[knn] query malformed, no start_object after query name"));
        // alias filters
        let e = parse_query(&q, &types).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("unsupported_query_exception", "the [knn] query is not supported yet"));
        // a knn query's filters: numbered in their own scope, names refused
        let scope = vec!["a".to_string()];
        let m = kinds_from_mapping(&json!({"_doc": {"properties": {"a": {"type": "nested", "properties": {
            "b": {"type": "nested", "properties": {"x": {"type": "keyword"}}}
        }}}}}));
        let nested_types = FieldTypes::Mapping(&m);
        let nested = json!({"nested": {"path": "a.b", "query": knn}});
        let (q, scopes) = parse_knn_filter(&json!({"bool": {"filter": [knn, nested]}}), &nested_types, &scope).unwrap();
        assert_eq!(scopes, vec![vec!["a".to_string()], vec!["a".to_string(), "a.b".to_string()]]);
        assert!(matches!(&q, Query::Bool { filter, .. } if filter[0] == rw(0)));
        let named = json!({"knn": {"field": "v", "query_vector": [1], "_name": "n"}});
        let e = parse_knn_filter(&named, &types, &scope).unwrap_err();
        assert_eq!(e.reason, "[knn] option [_name] is not supported yet");
    }

    #[test]
    fn named_queries_are_registered_with_their_boost() {
        let types = FieldTypes::Mapping(&FieldMap::new());
        let q = json!({"bool": {"should": [
            {"match_all": {"_name": "all", "boost": 2}},
            {"match_none": {"_name": 5}},
            {"constant_score": {"filter": {"match_all": {"_name": "inner"}}, "_name": true}},
        ], "_name": "outer"}});
        let parsed = parse_search_query(&q, &types).unwrap();
        let names: Vec<&str> = parsed.named.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["all", "5", "inner", "true", "outer"]);
        assert_eq!(parsed.named[0].1, Query::Boost { query: Box::new(Query::MatchAll), boost: 2.0 });
        assert_eq!(parsed.named[1].1, Query::MatchNone);
        // alias filters do not collect them
        let e = parse_query(&json!({"term": {"k": {"value": "a", "_name": "n"}}}), &types).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("unsupported_query_exception", "[term] option [_name] is not supported yet"));
    }

    #[test]
    fn id_queries_are_term_in_set_over_encoded_ids() {
        // "1" is numeric, "x" base64-like: two different Uid encodings
        assert_eq!(id_set(json!({"term": {"_id": "1"}})), encoded(&["1"]));
        assert_eq!(id_set(json!({"term": {"_id": {"value": 12}}})), encoded(&["12"]));
        assert_eq!(id_set(json!({"match": {"_id": "9"}})), encoded(&["9"]));
        assert_eq!(id_set(json!({"terms": {"_id": ["1", "x"]}})), encoded(&["1", "x"]));
        assert_eq!(id_set(json!({"ids": {"values": ["5", "5", 6]}})), encoded(&["5", "6"]));
        assert!(matches_none(json!({"ids": {"values": []}})));
        assert!(matches_none(json!({"ids": {}})));
        let e = failure(json!({"ids": {"values": ["1", ""]}}));
        assert_eq!((e.kind, e.reason.as_str()), ("query_shard_exception", "failed to create query: Ids can't be empty"));
        assert_eq!(failure(json!({"term": {"_id": ""}})).reason, "failed to create query: Ids can't be empty");
        let many: Vec<String> = (0..=QueryLimits::default().max_result_window).map(|i| i.to_string()).collect();
        let e = failure(json!({"ids": {"values": many}}));
        assert_eq!(e.kind, "query_shard_exception");
        assert_eq!(e.reason, "failed to create query: Too many ids specified, allowed max result window is [10000]");
    }

    #[test]
    fn id_keeps_the_field_type_defaults_of_other_queries() {
        // TermBasedFieldType: the automaton reads the value's UTF-8, so it
        // accepts the term of a base64 id decoding to those bytes ("YWJj"
        // is "abc"), never the term of the id itself
        let Query::Automaton { field, automaton, binary, .. } =
            parse(json!({"term": {"_id": {"value": "ABC", "case_insensitive": true}}})).unwrap()
        else {
            panic!("expected an automaton on _id")
        };
        assert_eq!((field.as_str(), binary), ("_id", false));
        assert!(automaton.accepts_term(&es_codec::uid::encode_id("YWJj"), binary));
        assert!(!automaton.accepts_term(&es_codec::uid::encode_id("abc"), binary));
        let e = failure(json!({"term": {"_id": {"value": "", "case_insensitive": true}}}));
        assert_eq!(e.reason, "failed to create query: Ids can't be empty");
        // MappedFieldType and SimpleMappedFieldType refuse the rest
        for (q, reason) in [
            (json!({"prefix": {"_id": "a"}}), "Can only use prefix queries on keyword, text and wildcard fields - not on [_id] which is of type [_id]"),
            (json!({"wildcard": {"_id": "a*"}}), "Can only use wildcard queries on keyword, text and wildcard fields - not on [_id] which is of type [_id]"),
            (json!({"regexp": {"_id": "a.*"}}), "Can only use regexp queries on keyword and text fields - not on [_id] which is of type [_id]"),
            (json!({"range": {"_id": {"gte": "a"}}}), "failed to create query: Field [_id] of type [_id] does not support range queries"),
        ] {
            let e = failure(q);
            assert_eq!((e.kind, e.reason.as_str()), ("query_shard_exception", reason));
        }
    }

    #[test]
    fn constant_field_queries_match_all_or_none() {
        let m = FieldMap { index_mode: "logsdb", ..FieldMap::new() };
        let q = |v: Value| parse_query(&v, &FieldTypes::Mapping(&m));
        assert!(matches!(q(json!({"term": {"_index_mode": "logsdb"}})), Ok(Query::MatchAll)));
        assert!(matches!(q(json!({"term": {"_index_mode": {"value": "LOGSDB", "case_insensitive": true}}})), Ok(Query::MatchAll)));
        assert!(matches!(q(json!({"term": {"_index_mode": "standard"}})), Ok(Query::MatchNone)));
        assert!(matches!(q(json!({"terms": {"_index_mode": ["x", "logs*"]}})), Ok(Query::MatchAll)));
        assert!(matches!(q(json!({"prefix": {"_index_mode": "log"}})), Ok(Query::MatchAll)));
        assert!(matches!(q(json!({"wildcard": {"_index_mode": "*db"}})), Ok(Query::MatchAll)));
        assert!(matches!(q(json!({"wildcard": {"_index_mode": "time*"}})), Ok(Query::MatchNone)));
        let e = q(json!({"range": {"_index_mode": {"gte": "a"}}})).unwrap_err();
        assert_eq!(e.reason, "failed to create query: Field [_index_mode] of type [_index_mode] does not support range queries");
        let e = q(json!({"regexp": {"_index_mode": "l.*"}})).unwrap_err();
        assert_eq!(
            (e.kind, e.reason.as_str()),
            ("query_shard_exception", "Can only use regexp queries on keyword and text fields - not on [_index_mode] which is of type [_index_mode]")
        );
        // the coordinator leaves them to the shards
        let c = FieldMap::coordinator();
        assert!(parse_query(&json!({"term": {"_index": "i"}}), &FieldTypes::Mapping(&c)).is_ok());
    }

    #[test]
    fn metadata_fields_and_registered_queries_are_refused_explicitly() {
        // a metadata field is not unmapped: matching nothing would be wrong
        assert_eq!(failure(json!({"term": {"_nested_path": "r"}})).kind, "unsupported_query_exception");
        assert_eq!(failure(json!({"terms": {"_index": ["i"]}})).kind, "unsupported_query_exception");
        // a field that is merely unmapped still matches nothing
        assert!(matches_none(json!({"term": {"_other": "v"}})));
        let e = failure(json!({"nested": {"path": "p", "query": {"match_all": {}}}}));
        assert_eq!((e.kind, e.reason.as_str()), ("query_shard_exception", "[nested] failed to find nested object under path [p]"));
        assert!(matches_none(json!({"nested": {"path": "p", "query": {"match_all": {}}, "ignore_unmapped": true}})));
        let e = failure(json!({"bogus": {}}));
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "unknown query [bogus]"));
    }

    #[test]
    fn exists_follows_the_mapping() {
        let mapping = json!({"properties": {
            "t": {"type": "text", "fields": {"raw": {"type": "keyword"}}},
            "t_nonorms": {"type": "text", "norms": false},
            "k_nodv": {"type": "keyword", "doc_values": false},
            "k_norms": {"type": "keyword", "doc_values": false, "norms": true, "index": false},
            "b": {"type": "binary"},
            "b_dv": {"type": "binary", "doc_values": true},
            "ip": {"type": "ip"},
            "o": {"properties": {"x": {"type": "long"}, "y": {"type": "long", "doc_values": false}}}
        }});
        let m = kinds_from_mapping(&mapping);
        let types = FieldTypes::Mapping(&m);
        let q = |f: &str| parse_query(&json!({"exists": {"field": f}}), &types);
        let exists = |f: &str| Query::ConstantScore(Box::new(Query::FieldExists { field: f.into() }));
        let names = |f: &str| {
            Query::Term { field: "_field_names".into(), term: f.as_bytes().to_vec() }
        };
        assert_eq!(q("t").unwrap(), exists("t"));
        assert_eq!(q("t.raw").unwrap(), exists("t.raw"));
        assert_eq!(q("t_nonorms").unwrap(), Query::ConstantScore(Box::new(names("t_nonorms"))));
        assert_eq!(q("k_nodv").unwrap(), Query::ConstantScore(Box::new(names("k_nodv"))));
        // norms count only for an indexed field
        assert_eq!(q("k_norms").unwrap(), Query::ConstantScore(Box::new(names("k_norms"))));
        assert_eq!(q("b").unwrap(), Query::ConstantScore(Box::new(names("b"))));
        assert_eq!(q("b_dv").unwrap(), exists("b_dv"));
        assert_eq!(q("ip").unwrap(), exists("ip"));
        // an object path: its sub-fields, in a disjunction
        let both = Query::ConstantScore(Box::new(Query::Bool {
            must: vec![],
            should: vec![Query::FieldExists { field: "o.x".into() }, names("o.y")],
            must_not: vec![],
            filter: vec![],
            minimum_should_match: 0,
        }));
        assert_eq!(q("o").unwrap(), both);
        assert_eq!(q("o.*").unwrap(), both);
        assert_eq!(q("missing").unwrap(), Query::MatchNone);
        assert_eq!(q("_id").unwrap(), Query::ConstantScore(Box::new(Query::MatchAll)));
        assert_eq!(q("_routing").unwrap(), Query::ConstantScore(Box::new(names("_routing"))));
        assert_eq!(q("_seq_no").unwrap(), exists("_seq_no"));
        let e = q("_source").unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("query_shard_exception", "The _source field is not searchable"));
        assert_eq!(q("*").unwrap_err().kind, "unsupported_query_exception");
    }

    #[test]
    fn exists_parse_errors() {
        let e = failure(json!({"exists": {}}));
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "[exists] must be provided with a [field]"));
        let e = failure(json!({"exists": {"field": "k", "foo": 1}}));
        assert_eq!(e.reason, "[exists] query does not support [foo]");
        let e = failure(json!({"exists": {"field": ["k"]}}));
        assert_eq!(e.reason, "[exists] unknown token [START_ARRAY] after [field]");
        let e = failure(json!({"exists": {"field": null}}));
        assert_eq!(e.reason, "[exists] must be provided with a [field]");
        assert!(parse(json!({"exists": {"field": "k", "boost": 1}})).is_ok());
        assert!(parse(json!({"exists": {"field": "k", "boost": 2}})).is_ok());
        let e = failure(json!({"exists": {"field": "k", "boost": -2, "_name": "n"}}));
        assert_eq!(e.kind, "illegal_argument_exception");
        assert!(e.reason.starts_with("negative [boost] are not allowed in [{\n  \"exists\" : {\n    \"field\" : \"k\",\n    \"boost\" : 1.0,\n    \"_name\" : \"n\""), "{}", e.reason);
        assert_eq!(failure(json!({"exists": {"field": "k", "_name": "n"}})).kind, "unsupported_query_exception");
    }

    #[test]
    fn now_reads_the_requests_time_and_makes_it_uncacheable() {
        let mut m = FieldMap::new();
        let props = json!({
            "d": {"type": "date", "index": false},
            "dx": {"type": "date", "index": false},
            "g": {"type": "geo_point"},
            "k": {"type": "keyword"},
        });
        flatten_props("", props.as_object().unwrap(), &IndexAnalyzers::none(), &mut m);
        let dv = |f: &str, lo, hi| Query::SortedNumericRange { field: f.into(), lo, hi };
        // without a request's time "now" is refused
        let e = parse_query(&json!({"range": {"d": {"gte": "now-1d"}}}), &FieldTypes::Mapping(&m)).unwrap_err();
        assert_eq!(e.kind, "unsupported_query_exception");
        m.now_millis = Some(86_400_000 * 3 + 5);
        let types = FieldTypes::Mapping(&m);
        // a date that does not read it leaves the request cacheable
        assert_eq!(parse_query(&json!({"range": {"d": {"gte": 10}}}), &types).unwrap(), dv("d", 10, i64::MAX));
        assert!(!m.now_used.get());
        // "now-1d/d" rounds down to the start of day 2; "lte now/d" rounds up
        assert_eq!(
            parse_query(&json!({"range": {"d": {"gte": "now-1d/d", "lte": "now/d"}}}), &types).unwrap(),
            dv("d", 86_400_000 * 2, 86_400_000 * 4 - 1)
        );
        assert!(m.now_used.get());
        // distance_feature: a date origin is parsed rounding up, its pivot
        // in the field's resolution; doc values alone take the script query
        let q = parse_query(&json!({"distance_feature": {"field": "dx", "origin": "1970-01-02", "pivot": "1h"}}), &types).unwrap();
        let Query::FunctionScore { query, function } = &q else { panic!("{q:?}") };
        assert_eq!(**query, Query::MatchAll);
        assert_eq!(function.0.query_string(""), "dx:LongScriptFieldDistanceFeatureQuery(origin=172799999,pivot=3600000)");
        assert_eq!(
            parse_query(&json!({"distance_feature": {"field": "g", "origin": [2.5, 1.5], "pivot": "2km", "boost": 3}}), &types).unwrap(),
            Query::Boost {
                query: Box::new(Query::LatLonDistanceFeature { field: "g".into(), lat: 1.5, lon: 2.5, pivot: 2000.0 }),
                boost: 3.0
            }
        );
        assert_eq!(parse_query(&json!({"distance_feature": {"field": "nope", "origin": 1, "pivot": "1h"}}), &types).unwrap(), Query::MatchNone);
        let fail = |v: Value| parse_query(&v, &types).unwrap_err();
        assert_eq!(fail(json!({"distance_feature": {"pivot": "1h"}})).reason, "Required [field, origin]");
        assert_eq!(
            fail(json!({"distance_feature": {"field": "k", "origin": 1, "pivot": "1h"}})).reason,
            "failed to create query: Illegal data type of [keyword]![distance_feature] query can only be run on a date, date_nanos or geo_point field type!"
        );
        assert_eq!(
            fail(json!({"distance_feature": {"field": "d", "origin": true, "pivot": "1h"}})).reason,
            "[distance_feature] origin doesn't support values of type: VALUE_BOOLEAN"
        );
    }

    #[test]
    fn unindexed_text_fields_without_values_refuse_their_queries() {
        let mut m = FieldMap::new();
        let props = json!({
            "mu": {"type": "match_only_text", "index": false},
            "t": {"type": "text", "index": false},
        });
        flatten_props("", props.as_object().unwrap(), &IndexAnalyzers::none(), &mut m);
        let types = FieldTypes::Mapping(&m);
        let reason = |v: Value| {
            let e = parse_query(&v, &types).unwrap_err();
            assert_eq!(e.kind, "query_shard_exception", "{v}");
            e.reason.strip_prefix("failed to create query: ").expect("wrapped").to_string()
        };
        for f in ["mu", "t"] {
            let neither = format!("Cannot search on field [{f}] since it is not indexed nor has doc values.");
            let not_indexed = format!("Cannot search on field [{f}] since it is not indexed.");
            // failIfNotIndexedNorDocValuesFallback
            for q in [
                json!({"term": {f: "quick"}}),
                json!({"terms": {f: ["quick", "x"]}}),
                json!({"prefix": {f: "qu"}}),
                json!({"wildcard": {f: "qu*"}}),
                json!({"regexp": {f: "qu.*"}}),
                json!({"match": {f: "quick"}}),
            ] {
                assert_eq!(reason(q), neither);
            }
            // StringFieldType's failIfNotIndexed
            assert_eq!(reason(json!({"range": {f: {"gte": "a"}}})), not_indexed);
            assert_eq!(reason(json!({"fuzzy": {f: "quack"}})), not_indexed);
        }
        // MatchOnlyTextFieldType.failIfNotIndexedForPhraseQueries
        let phrases = |what: &str| {
            format!("Cannot run {what} on field [mu] since it is not indexed; set [index] to true on the field mapping to enable them")
        };
        assert_eq!(reason(json!({"match_phrase": {"mu": "quick brown"}})), phrases("phrase queries"));
        assert_eq!(reason(json!({"match_phrase_prefix": {"mu": "quick br"}})), phrases("phrase prefix queries"));
    }

    #[test]
    fn unindexed_search_as_you_type_fields_fail_as_string_fields() {
        let mapping = json!({"properties": {"s": {"type": "search_as_you_type", "index": false}}});
        let mut m = kinds_from_mapping(&mapping);
        index_flags_from(&mut m, &es_data::mapping::Mapping::parse(&mapping).unwrap());
        let types = FieldTypes::Mapping(&m);
        let reason = |v: Value| {
            let e = parse_query(&v, &types).unwrap_err();
            assert_eq!(e.kind, "query_shard_exception", "{v}");
            e.reason.strip_prefix("failed to create query: ").expect("wrapped").to_string()
        };
        // StringFieldType's failIfNotIndexed: no doc values fallback
        let not_indexed = "Cannot search on field [s] since it is not indexed.";
        for q in [
            json!({"term": {"s": "quick"}}),
            json!({"match": {"s": "quick"}}),
            json!({"wildcard": {"s": "qu*"}}),
            json!({"range": {"s": {"gte": "a"}}}),
            json!({"fuzzy": {"s": "quack"}}),
        ] {
            assert_eq!(reason(q), not_indexed);
        }
        // SearchAsYouTypeFieldType.checkForPositions
        let positions = "field:[s] was indexed without position data; cannot run PhraseQuery";
        assert_eq!(reason(json!({"match_phrase": {"s": "quick brown"}})), positions);
        assert_eq!(reason(json!({"match_phrase_prefix": {"s": "quick br"}})), positions);
        // the subfields search their (absent) terms; spans want positions
        assert!(parse_query(&json!({"match": {"s._2gram": "quick brown"}}), &types).is_ok());
        assert!(parse_query(&json!({"prefix": {"s": "qu"}}), &types).is_ok());
        assert_eq!(
            reason(json!({"span_multi": {"match": {"prefix": {"s._2gram": "qu"}}}})),
            "Span multi term query requires position data, but field s._2gram was indexed without position data"
        );
        assert_eq!(
            reason(json!({"combined_fields": {"query": "quick", "fields": ["s"]}})),
            "Field [s] of type [search_as_you_type] does not support [combined_fields] queries"
        );
    }

    #[test]
    fn disallowed_expensive_queries_are_refused() {
        let mut m = FieldMap::new();
        let props = json!({
            "k": {"type": "keyword"},
            "kdv": {"type": "keyword", "index": false},
            "t": {"type": "text"},
            "tp": {"type": "text", "index_prefixes": {}},
            "n": {"type": "long", "index": false},
            "nested1": {"type": "nested", "properties": {"foo": {"type": "keyword"}}},
        });
        flatten_props("", props.as_object().unwrap(), &IndexAnalyzers::none(), &mut m);
        m.limits.allow_expensive_queries = false;
        let types = FieldTypes::Mapping(&m);
        let refusal = |v: Value| {
            let e = parse_query(&v, &types).unwrap_err();
            assert_eq!((e.kind, e.to_query_cause), ("query_shard_exception", Some("exception")), "{v}");
            e.reason.strip_prefix("failed to create query: ").expect("wrapped").to_string()
        };
        let key = "'search.allow_expensive_queries' is set to false.";
        assert!(refusal(json!({"prefix": {"k": "o"}})).starts_with(&format!("[prefix] queries cannot be executed when {key} For")));
        assert_eq!(refusal(json!({"wildcard": {"t": "o?"}})), format!("[wildcard] queries cannot be executed when {key}"));
        assert_eq!(refusal(json!({"regexp": {"k": "o.*"}})), format!("[regexp] queries cannot be executed when {key}"));
        assert_eq!(refusal(json!({"fuzzy": {"t": "ox"}})), format!("[fuzzy] queries cannot be executed when {key}"));
        assert_eq!(
            refusal(json!({"range": {"k": {"gte": "a"}}})),
            format!("[range] queries on [text] or [keyword] fields cannot be executed when {key}")
        );
        // a field with only doc values, whichever query reads them
        for q in [json!({"term": {"kdv": "a"}}), json!({"prefix": {"kdv": "a"}}), json!({"term": {"n": 1}})] {
            let field = q.as_object().unwrap().values().next().unwrap().as_object().unwrap().keys().next().unwrap().clone();
            assert_eq!(refusal(q), format!("Cannot search on field [{field}] since it is not indexed and {key}"));
        }
        assert_eq!(
            refusal(json!({"nested": {"path": "nested1", "query": {"match_all": {}}}})),
            format!("[joining] queries cannot be executed when {key}")
        );
        // what the index answers stays allowed: terms, and a prefix the
        // index_prefixes sub-field holds
        assert!(parse_query(&json!({"term": {"k": "a"}}), &types).is_ok());
        assert!(parse_query(&json!({"prefix": {"tp": "ab"}}), &types).is_ok());
        // the refusal a response names as its root cause, bare where the
        // query is built without toQuery's wrapping (an aggregation's filter)
        let e = parse_query(&json!({"prefix": {"k": "o"}}), &types).unwrap_err();
        let whole = crate::action::dsl_exception(e.clone());
        assert_eq!((whole.root_cause().error_type.as_str(), whole.status), ("exception", 400));
        let bare = crate::action::dsl_exception(e.without_to_query_wrapping());
        assert_eq!((bare.error_type.as_str(), bare.status, bare.caused_by.is_none()), ("exception", 500, true));
        // the coordinator's parse builds no query
        let coordinator = FieldMap { limits: m.limits, ..FieldMap::coordinator() };
        assert!(parse_query(&json!({"prefix": {"k": "o"}}), &FieldTypes::Mapping(&coordinator)).is_ok());
    }

    #[test]
    fn doc_values_only_fields_query_their_doc_values() {
        let mut m = FieldMap::new();
        let props = json!({
            "n": {"type": "integer", "index": false},
            "d": {"type": "date", "index": false},
            "b": {"type": "boolean", "index": false},
            "bi": {"type": "boolean"},
            "x": {"type": "long", "index": false, "doc_values": false},
            "xd": {"type": "date", "index": false, "doc_values": false},
        });
        flatten_props("", props.as_object().unwrap(), &IndexAnalyzers::none(), &mut m);
        let types = FieldTypes::Mapping(&m);
        let q = |v: Value| parse_query(&v, &types);
        let dv = |f: &str, lo, hi| Query::SortedNumericRange { field: f.into(), lo, hi };
        let constant_or = |should: Vec<Query>| {
            Query::ConstantScore(Box::new(Query::Bool { must: vec![], should, must_not: vec![], filter: vec![], minimum_should_match: 0 }))
        };
        assert_eq!(q(json!({"term": {"n": 5}})).unwrap(), dv("n", 5, 5));
        assert_eq!(q(json!({"range": {"n": {"gt": 1, "lte": 9}}})).unwrap(), dv("n", 2, 9));
        assert_eq!(q(json!({"terms": {"n": [1, 2, 1]}})).unwrap(), constant_or(vec![dv("n", 1, 1), dv("n", 2, 2)]));
        assert_eq!(q(json!({"term": {"d": 1000}})).unwrap(), dv("d", 1000, 1000));
        assert_eq!(q(json!({"range": {"d": {"gte": 10, "lt": 20}}})).unwrap(), dv("d", 10, 19));
        assert_eq!(q(json!({"terms": {"d": [7]}})).unwrap(), constant_or(vec![dv("d", 7, 7)]));
        assert_eq!(q(json!({"term": {"b": "true"}})).unwrap(), dv("b", 1, 1));
        assert_eq!(q(json!({"terms": {"b": [false]}})).unwrap(), constant_or(vec![dv("b", 0, 0)]));
        // an indexed boolean: a TermInSetQuery of its indexed values
        assert_eq!(
            q(json!({"terms": {"bi": [true, "false"]}})).unwrap(),
            Query::TermSet { field: "bi".into(), terms: vec![b"T".to_vec(), b"F".to_vec()] }
        );
        let e = q(json!({"term": {"b": "yes"}})).unwrap_err();
        assert_eq!(e.reason, "failed to create query: Can't parse boolean value [yes], expected [true] or [false]");
        let e = q(json!({"terms": {"n": ["abc"]}})).unwrap_err();
        assert_eq!((e.kind, e.reason.as_str()), ("query_shard_exception", "failed to create query: For input string: \"abc\""));
        // as QueryBuilder.toQuery threw it (an alias filter's validation)
        let bare = e.without_to_query_wrapping();
        assert_eq!((bare.kind, bare.reason.as_str()), ("number_format_exception", "For input string: \"abc\""));
        // neither points nor doc values
        let e = q(json!({"term": {"x": 1}})).unwrap_err();
        assert_eq!(
            (e.kind, e.reason.as_str()),
            ("query_shard_exception", "failed to create query: Cannot search on field [x] since it is not indexed nor has doc values.")
        );
        assert!(q(json!({"range": {"x": {"gte": 1}}})).is_err());
        assert!(q(json!({"term": {"xd": 1}})).is_err());
        // a date range is disjoint from such a field in the shard's rewrite
        assert_eq!(q(json!({"range": {"xd": {"gte": 1}}})).unwrap(), Query::MatchNone);
    }

    #[test]
    fn text_fields_analyze_with_their_search_analyzers() {
        let mut m = FieldMap::new();
        let props = json!({
            "t": {"type": "text", "analyzer": "whitespace", "search_analyzer": "stop", "search_quote_analyzer": "stop"},
            "w": {"type": "text", "analyzer": "whitespace"},
            "x": {"type": "text", "analyzer": "thai"},
        });
        flatten_props("", props.as_object().unwrap(), &IndexAnalyzers::none(), &mut m);
        // StopAnalyzerProvider: the stop analyzer as a chain
        assert_eq!(m["t"].search_analyzer.analyze("The Fox, a hound"), Analyzer::Stop.analyze("The Fox, a hound"));
        assert_eq!(m["w"].search_quote_analyzer, Analyzer::Whitespace);
        assert_eq!(m["x"].kind, FieldKind::Unsupported);
        let types = FieldTypes::Mapping(&m);
        let term = |f: &str, t: &str| Query::Term { field: f.into(), term: t.as_bytes().to_vec() };
        // the stop words leave a gap of one position
        assert_eq!(
            parse_query(&json!({"match_phrase": {"t": "Quick and Fox"}}), &types).unwrap(),
            Query::Phrase { field: "t".into(), terms: vec![b"quick".to_vec(), b"fox".to_vec()], positions: vec![0, 2], slop: 0 }
        );
        assert_eq!(parse_query(&json!({"match": {"w": "Fox"}}), &types).unwrap(), term("w", "Fox"));
        assert_eq!(parse_query(&json!({"match": {"t": "the"}}), &types).unwrap(), Query::MatchNone);
    }

    fn nested_bools(depth: usize, leaf: Value) -> Value {
        (1..depth).fold(leaf, |q, _| json!({"bool": {"must": q}}))
    }

    #[test]
    fn a_parse_counts_its_depth_and_clauses() {
        let term = json!({"term": {"k": "a"}});
        // 30 levels parse (the bool around the term is the 30th)
        assert!(parse(nested_bools(30, term.clone())).is_ok());
        let e = failure(nested_bools(32, term.clone()));
        assert_eq!(e.kind, "x_content_parse_exception");
        assert_eq!(e.reason, "[bool] failed to parse field [must]");
        let inner = e.caused_by.last().unwrap();
        assert_eq!(
            *inner,
            (
                "illegal_argument_exception",
                "The nested depth of the query exceeds the maximum nested depth for queries set in \
                 [indices.query.bool.max_nested_depth]"
                    .to_string()
            )
        );
        // leaves count across levels; a bool with clauses is no leaf
        let leaves: Vec<Value> = (0..PARSE_CLAUSE_LIMIT_FLOOR).map(|i| json!({"term": {"k": format!("v{i}")}})).collect();
        let max = PARSE_CLAUSE_LIMIT_FLOOR.max(core_codec_lucene::intervals::max_clause_count());
        let mut over: Vec<Value> = leaves.chunks(1000).map(|c| json!({"bool": {"should": c}})).collect();
        over.extend((0..=max - PARSE_CLAUSE_LIMIT_FLOOR).map(|_| term.clone()));
        let e = failure(json!({"bool": {"should": over}}));
        assert_eq!(e.caused_by.last().unwrap().1, format!("The number of clauses in the query exceeds the maximum of [{max}]"));
    }

    #[test]
    fn a_bool_parses_all_its_clauses_before_it_builds_one() {
        // a clause that fails to build waits for the rest to parse
        let e = failure(json!({"bool": {"must": [{"regexp": {"k": "[a"}}, {"nope": {}}]}}));
        assert_eq!((e.kind, e.reason.as_str()), ("x_content_parse_exception", "[bool] failed to parse field [must]"));
        assert_eq!(e.caused_by[0], ("parsing_exception", "unknown query [nope]".to_string()));
        assert_eq!(e.caused_by[1], ("named_object_not_found_exception", "unknown field [nope]".to_string()));
        let e = failure(json!({"bool": {"must": {"regexp": {"k": "[a"}}}}));
        assert_eq!(e.kind, "query_shard_exception");
    }

    #[test]
    fn object_parser_fields_check_their_value_types() {
        let cases = [
            (json!({"bool": {"boost": {}}}), "[bool] boost doesn't support values of type: START_OBJECT"),
            (json!({"bool": {"minimum_should_match": [1]}}), "[bool] minimum_should_match doesn't support values of type: START_ARRAY"),
            (json!({"bool": {"adjust_pure_negative": 1}}), "[bool] adjust_pure_negative doesn't support values of type: VALUE_NUMBER"),
            (json!({"bool": {"_name": 1}}), "[bool] _name doesn't support values of type: VALUE_NUMBER"),
            (json!({"bool": {"filter": true}}), "[bool] filter doesn't support values of type: VALUE_BOOLEAN"),
        ];
        for (q, reason) in cases {
            let e = failure(q);
            assert_eq!((e.kind, e.reason.as_str()), ("x_content_parse_exception", reason));
        }
        // a value of the right type that fails to parse is wrapped
        let e = failure(json!({"bool": {"boost": "x"}}));
        assert_eq!((e.kind, e.reason.as_str()), ("x_content_parse_exception", "[bool] failed to parse field [boost]"));
        assert_eq!(e.caused_by[0].0, "number_format_exception");
        // match_all and ids rethrow as a parsing_exception of the same message
        let e = failure(json!({"match_all": {"boost": "x"}}));
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "[match_all] failed to parse field [boost]"));
        assert_eq!(e.caused_by[0], ("x_content_parse_exception", "[match_all] failed to parse field [boost]".to_string()));
        let e = failure(json!({"ids": {"values": 1}}));
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "[ids] values doesn't support values of type: VALUE_NUMBER"));
        let e = failure(json!({"ids": {"values": [null]}}));
        assert_eq!(e.caused_by[1], ("illegal_argument_exception", "Expected text but found VALUE_NULL".to_string()));
        // one string is a list of one
        assert_eq!(id_set(json!({"ids": {"values": "1"}})), encoded(&["1"]));
    }

    #[test]
    fn unknown_keys_fail_in_their_parser_style() {
        let e = failure(json!({"bool": {"bogus": 1}}));
        assert_eq!(e.kind, "x_content_parse_exception");
        assert!(e.reason.starts_with("[bool] unknown field [bogus]"), "{}", e.reason);
        let e = failure(json!({"match_all": {"bogus": 1}}));
        assert_eq!(e.kind, "parsing_exception");
        assert!(e.reason.starts_with("[match_all] unknown field [bogus]"), "{}", e.reason);
        let e = failure(json!({"term": {"k": {"value": "a", "bogus": 1}}}));
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "[term] query does not support [bogus]"));
    }

    #[test]
    fn a_query_object_has_one_query() {
        let cases = [
            (json!({}), "illegal_argument_exception", "query malformed, empty clause found"),
            (json!({"term": 1}), "parsing_exception", "[term] query malformed, no start_object after query name"),
            (json!([]), "parsing_exception", "[_na] query malformed, must start with start_object"),
            (
                json!({"term": {"k": "a"}, "match_all": {}}),
                "parsing_exception",
                "[term] malformed query, expected [END_OBJECT] but found [FIELD_NAME]",
            ),
            (json!({"term": {}}), "illegal_argument_exception", "field name is null or empty"),
            (json!({"range": {}}), "illegal_argument_exception", "field name is null or empty"),
        ];
        for (q, kind, reason) in cases {
            let e = failure(q);
            assert_eq!((e.kind, e.reason.as_str()), (kind, reason));
        }
        let e = failure(json!({"nope": {}}));
        assert_eq!((e.kind, e.reason.as_str()), ("parsing_exception", "unknown query [nope]"));
        assert_eq!(e.caused_by, vec![("named_object_not_found_exception", "unknown field [nope]".to_string())]);
    }

    #[test]
    fn disabled_sequence_numbers_make_seq_no_unsearchable() {
        let mut m = FieldMap::new();
        m.seq_no_disabled = true;
        let types = FieldTypes::Mapping(&m);
        let unsearchable = "failed to create query: Cannot query field [_seq_no]: _seq_no cannot be queried when [index.disable_sequence_numbers] is [true]";
        for q in [json!({"term": {"_seq_no": 0}}), json!({"terms": {"_seq_no": [0, 1]}}), json!({"range": {"_seq_no": {"gte": 0}}})] {
            let e = parse_query(&q, &types).unwrap_err();
            assert_eq!((e.kind, e.reason.as_str()), ("query_shard_exception", unsearchable), "{q}");
        }
        let e = parse_query(&json!({"match": {"_seq_no": 0}}), &types).unwrap_err();
        assert_eq!(e.reason, "failed to create query: Field [_seq_no] of type [_seq_no] does not support match queries");
        // UnsearchableFieldType.existsQuery: a term on _field_names, which
        // _seq_no never has
        assert!(parse_query(&json!({"exists": {"field": "_seq_no"}}), &types).is_ok());
        // the coordinator leaves the field type to the shards
        let coordinator = FieldMap::coordinator();
        let types = FieldTypes::Mapping(&coordinator);
        for q in [json!({"term": {"_seq_no": 0}}), json!({"terms": {"_seq_no": [0, 1]}}), json!({"range": {"_seq_no": {"gte": 0}}})] {
            assert!(parse_query(&q, &types).is_ok(), "{q}");
        }
    }
}
