// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/search/SearchRequest.java (SearchRequest(StreamInput), writeTo)
//   action/search/SearchType.java (fromId)
//   action/support/IndicesOptions.java (writeIndicesOptions,
//     readIndicesOptions, Option, WildcardStates, CrossProjectModeOptions)
//   search/builder/SearchSourceBuilder.java (SearchSourceBuilder(StreamInput), writeTo)
//   search/builder/SubSearchSourceBuilder.java
//   search/builder/SearchSourceBuilder.java (IndexBoost)
//   search/builder/SearchSourceBuilder.java (ScriptField), search/searchafter/SearchAfterBuilder.java
//   search/rescore/{RescorerBuilder,QueryRescorerBuilder,QueryRescoreMode,ScriptRescorerBuilder}.java
//   search/collapse/CollapseBuilder.java, index/query/InnerHitBuilder.java
//   search/suggest/{SuggestBuilder,SuggestionBuilder,SortBy,Suggest}.java,
//     search/suggest/term/{TermSuggestionBuilder,TermSuggestion}.java,
//     search/suggest/phrase/{PhraseSuggestionBuilder,PhraseSuggestion,
//     DirectCandidateGeneratorBuilder,SmoothingModel,StupidBackoff,Laplace,
//     LinearInterpolation,NoisyChannelSpellChecker}.java,
//     search/suggest/completion/{CompletionSuggestionBuilder,CompletionSuggestion,
//     FuzzyOptions,RegexOptions}.java, common/lucene/Lucene.java (readScoreDoc)
//   search/fetch/subphase/FetchSourceContext.java (readFrom, writeTo)
//   search/fetch/StoredFieldsContext.java
//   search/fetch/subphase/highlight/{AbstractHighlighterBuilder,HighlightBuilder,
//     HighlightField}.java (their stream forms)
//   search/fetch/subphase/FieldAndFormat.java
//   index/query/AbstractQueryBuilder.java (writeTo: boost, query name)
//   index/query/MatchAllQueryBuilder.java, MatchNoneQueryBuilder.java,
//     MatchQueryBuilder.java, BaseTermQueryBuilder.java, TermQueryBuilder.java,
//     TermsQueryBuilder.java (BinaryValues), RangeQueryBuilder.java,
//     BoolQueryBuilder.java, ExistsQueryBuilder.java, IdsQueryBuilder.java (doWriteTo)
//   index/query/Operator.java, index/query/ZeroTermsQueryOption.java,
//     common/unit/Fuzziness.java (writeTo)
//   action/search/SearchResponse.java (writeTo, SearchResponse(StreamInput),
//     Clusters and Cluster writeTo)
//   search/SearchHits.java, search/SearchHit.java (writeTo, readFrom)
//   search/SearchShardTarget.java, index/shard/ShardId.java, index/Index.java
//   search/SearchSortValues.java, common/lucene/Lucene.java (writeTotalHits,
//     writeSortValue, readExplanation, writeExplanation)
//   common/document/DocumentField.java (writeTo)
//   action/search/ShardSearchFailure.java (writeTo)
//   tasks/TaskId.java (readFromStream, writeTo)
//   search/sort/FieldSortBuilder.java, search/sort/ScoreSortBuilder.java
//     (StreamInput constructors, writeTo), search/sort/SortOrder.java,
//     search/sort/SortMode.java
//
// The cross-cluster search action's request and response on the wire
// (indices:data/read/search). A search request carries its search source
// (SearchSourceBuilder), whose parts are written in a fixed order, each
// absent part as a marker; the queries are named writeables, written as
// their name, boost and query name, then their own fields.
//
// What is read or written here is a subset: score-ordered searches whose
// queries are among match_all, match_none, match, term, terms, range,
// bool, exists and ids, with field and score sorts and the aggregations
// of crate::aggregations (read; the search action itself refuses them),
// without highlighting,
// suggesters, rescorers, script fields, collapse, search_after, slices,
// points in time, knn, rank builders, ext sections or profiling. A request
// with any other part fails as "not supported yet" (WireError::NotSupported)
// rather than being answered without it; the same parts are refused before
// a request is written.

use es_codec::stream::{Generic, StreamError, StreamIn, StreamOut};

use crate::version::TransportVersion;

/// SearchAction.NAME
pub const ACTION_NAME: &str = "indices:data/read/search";

/// Why a search request or response could not be read or written: the
/// stream failed, or it holds a part the node does not handle yet.
#[derive(Debug, Clone, PartialEq)]
pub enum WireError {
    Stream(StreamError),
    /// what is not supported, e.g. "the [knn] section of a search source"
    NotSupported(String),
}

impl From<StreamError> for WireError {
    fn from(e: StreamError) -> WireError {
        WireError::Stream(e)
    }
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WireError::Stream(e) => write!(f, "{e}"),
            WireError::NotSupported(what) => write!(f, "{what} over the transport protocol is not supported yet"),
        }
    }
}

pub(crate) type Result<T> = std::result::Result<T, WireError>;

pub(crate) fn not_supported<T>(what: impl Into<String>) -> Result<T> {
    Err(WireError::NotSupported(what.into()))
}

/// A TimeValue: its duration and TimeUnit ordinal (NANOSECONDS 0 through
/// DAYS 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeValue {
    pub duration: i64,
    pub unit: u8,
}

impl TimeValue {
    pub fn read(input: &mut StreamIn<'_>) -> Result<TimeValue> {
        let duration = input.read_zlong()?;
        let unit = input.read_byte()?;
        if unit > 6 {
            return Err(StreamError(format!("Index {unit} out of bounds for length 7")).into());
        }
        Ok(TimeValue { duration, unit })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_zlong(self.duration);
        out.write_byte(self.unit);
    }

    pub(crate) fn read_optional(input: &mut StreamIn<'_>) -> Result<Option<TimeValue>> {
        Ok(if input.read_bool()? { Some(TimeValue::read(input)?) } else { None })
    }

    fn write_optional(v: Option<&TimeValue>, out: &mut StreamOut) {
        match v {
            Some(v) => {
                out.write_bool(true);
                v.write(out);
            }
            None => out.write_bool(false),
        }
    }

    /// TimeValue.getStringRep: the duration and the unit's suffix
    pub fn string_rep(&self) -> String {
        let suffix = ["nanos", "micros", "ms", "s", "m", "h", "d"][self.unit as usize];
        format!("{}{suffix}", self.duration)
    }

    pub fn millis(&self) -> i64 {
        let per_unit_nanos: i128 = [1, 1_000, 1_000_000, 1_000_000_000, 60_000_000_000, 3_600_000_000_000, 86_400_000_000_000][self.unit as usize];
        (self.duration as i128 * per_unit_nanos / 1_000_000) as i64
    }
}

/// IndicesOptions as the wire carries it: the options set, the wildcard
/// states and the cross-project mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndicesOptions {
    /// ConcreteTargetOptions.allowUnavailableTargets
    pub ignore_unavailable: bool,
    /// WildcardOptions
    pub allow_no_indices: bool,
    pub match_open: bool,
    pub match_closed: bool,
    pub include_hidden: bool,
    /// GatekeeperOptions
    pub allow_alias_to_multiple_indices: bool,
    pub allow_closed_indices: bool,
    pub allow_selectors: bool,
    pub include_failure_indices: bool,
    pub ignore_throttled: bool,
    /// IndexAbstractionOptions: resolveAliases == false, resolveViews,
    /// resolveDatasets
    pub ignore_aliases: bool,
    pub resolve_views: bool,
    pub resolve_datasets: bool,
    /// CrossProjectModeOptions.resolveIndexExpression
    pub resolve_cross_project: bool,
}

// IndicesOptions.Option ordinals
const ALLOW_UNAVAILABLE_CONCRETE_TARGETS: i32 = 0;
const EXCLUDE_ALIASES: i32 = 1;
const ALLOW_EMPTY_WILDCARD_EXPRESSIONS: i32 = 2;
const ERROR_WHEN_ALIASES_TO_MULTIPLE_INDICES: i32 = 3;
const ERROR_WHEN_CLOSED_INDICES: i32 = 4;
const IGNORE_THROTTLED: i32 = 5;
const ALLOW_SELECTORS: i32 = 7;
const INCLUDE_FAILURE_INDICES: i32 = 8;
const RESOLVE_VIEWS: i32 = 9;
const RESOLVE_DATASETS: i32 = 10;

impl IndicesOptions {
    /// IndicesOptions.readIndicesOptions
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<IndicesOptions> {
        let options = read_enum_set(input, 11)?;
        let states = read_enum_set(input, 3)?;
        let has = |o: i32| options.contains(&o);
        let resolve_cross_project = if version.supports(TransportVersion::from_name("indices_options_resolution_mode")) {
            input.read_bool()?
        } else {
            false
        };
        Ok(IndicesOptions {
            ignore_unavailable: has(ALLOW_UNAVAILABLE_CONCRETE_TARGETS),
            allow_no_indices: has(ALLOW_EMPTY_WILDCARD_EXPRESSIONS),
            match_open: states.contains(&0),
            match_closed: states.contains(&1),
            include_hidden: states.contains(&2),
            allow_alias_to_multiple_indices: !has(ERROR_WHEN_ALIASES_TO_MULTIPLE_INDICES),
            allow_closed_indices: !has(ERROR_WHEN_CLOSED_INDICES),
            allow_selectors: has(ALLOW_SELECTORS),
            include_failure_indices: has(INCLUDE_FAILURE_INDICES),
            ignore_throttled: has(IGNORE_THROTTLED),
            ignore_aliases: has(EXCLUDE_ALIASES),
            resolve_views: has(RESOLVE_VIEWS),
            resolve_datasets: has(RESOLVE_DATASETS),
            resolve_cross_project,
        })
    }

    /// IndicesOptions.writeIndicesOptions
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        let mut options = Vec::new();
        if self.ignore_unavailable {
            options.push(ALLOW_UNAVAILABLE_CONCRETE_TARGETS);
        }
        if self.ignore_aliases {
            options.push(EXCLUDE_ALIASES);
        }
        if self.allow_no_indices {
            options.push(ALLOW_EMPTY_WILDCARD_EXPRESSIONS);
        }
        if !self.allow_alias_to_multiple_indices {
            options.push(ERROR_WHEN_ALIASES_TO_MULTIPLE_INDICES);
        }
        if !self.allow_closed_indices {
            options.push(ERROR_WHEN_CLOSED_INDICES);
        }
        if self.ignore_throttled {
            options.push(IGNORE_THROTTLED);
        }
        if self.allow_selectors {
            options.push(ALLOW_SELECTORS);
        }
        if self.include_failure_indices {
            options.push(INCLUDE_FAILURE_INDICES);
        }
        if self.resolve_views && version.supports(TransportVersion::from_name("esql_resolve_fields_response_views")) {
            options.push(RESOLVE_VIEWS);
        }
        if self.resolve_datasets && version.supports(TransportVersion::from_name("indices_options_resolve_datasets")) {
            options.push(RESOLVE_DATASETS);
        }
        // writeEnumSet: the count, then the ordinals in order
        out.write_vint(options.len() as i32);
        for o in options {
            out.write_vint(o);
        }
        let states: Vec<i32> =
            [(self.match_open, 0), (self.match_closed, 1), (self.include_hidden, 2)].iter().filter(|s| s.0).map(|s| s.1).collect();
        out.write_vint(states.len() as i32);
        for s in states {
            out.write_vint(s);
        }
        if version.supports(TransportVersion::from_name("indices_options_resolution_mode")) {
            out.write_bool(self.resolve_cross_project);
        }
    }
}

/// StreamInput.readEnumSet: a count, then each ordinal.
fn read_enum_set(input: &mut StreamIn<'_>, values: usize) -> Result<Vec<i32>> {
    let n = input.read_vint()?;
    let mut set = Vec::new();
    for _ in 0..n.max(0) {
        set.push(input.read_enum(values)? as i32);
    }
    Ok(set)
}

pub(crate) fn read_strings(input: &mut StreamIn<'_>) -> Result<Vec<String>> {
    Ok(input.read_string_collection()?)
}

/// A field and its format (FieldAndFormat).
#[derive(Debug, Clone, PartialEq)]
pub struct FieldAndFormat {
    pub field: String,
    pub format: Option<String>,
    pub include_unmapped: Option<bool>,
}

impl FieldAndFormat {
    fn read(input: &mut StreamIn<'_>) -> Result<FieldAndFormat> {
        let field = input.read_string()?;
        let format = input.read_optional_string()?;
        Ok(FieldAndFormat { field, format, include_unmapped: input.read_optional_bool()? })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.field);
        out.write_optional_string(self.format.as_deref());
        out.write_optional_bool(self.include_unmapped);
    }

    pub(crate) fn read_list(input: &mut StreamIn<'_>) -> Result<Option<Vec<FieldAndFormat>>> {
        if !input.read_bool()? {
            return Ok(None);
        }
        let n = input.read_vint()?;
        (0..n.max(0)).map(|_| FieldAndFormat::read(input)).collect::<Result<Vec<_>>>().map(Some)
    }

    pub(crate) fn write_list(list: Option<&[FieldAndFormat]>, out: &mut StreamOut) {
        match list {
            Some(list) => {
                out.write_bool(true);
                out.write_vint(list.len() as i32);
                for f in list {
                    f.write(out);
                }
            }
            None => out.write_bool(false),
        }
    }
}

/// FetchSourceContext
#[derive(Debug, Clone, PartialEq)]
pub struct FetchSource {
    pub fetch_source: bool,
    pub exclude_vectors: Option<bool>,
    pub exclude_inference_fields: Option<bool>,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
}

fn exclude_vectors_version() -> TransportVersion {
    TransportVersion::from_name("search_source_exclude_vectors_param")
}

fn exclude_inference_version() -> TransportVersion {
    TransportVersion::from_name("search_source_exclude_inference_fields_param")
}

impl FetchSource {
    pub(crate) fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<FetchSource> {
        let fetch_source = input.read_bool()?;
        let exclude_vectors = if version.supports(exclude_vectors_version()) { input.read_optional_bool()? } else { None };
        let exclude_inference_fields =
            if version.supports(exclude_inference_version()) { input.read_optional_bool()? } else { None };
        let includes = read_strings(input)?;
        let excludes = read_strings(input)?;
        Ok(FetchSource { fetch_source, exclude_vectors, exclude_inference_fields, includes, excludes })
    }

    pub(crate) fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_bool(self.fetch_source);
        if version.supports(exclude_vectors_version()) {
            out.write_optional_bool(self.exclude_vectors);
        }
        if version.supports(exclude_inference_version()) {
            out.write_optional_bool(self.exclude_inference_fields);
        }
        out.write_string_collection(&self.includes);
        out.write_string_collection(&self.excludes);
    }
}

/// StoredFieldsContext: whether stored fields are fetched, and which.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredFields {
    pub fetch_fields: bool,
    pub field_names: Vec<String>,
}

impl StoredFields {
    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<StoredFields> {
        let fetch_fields = input.read_bool()?;
        let mut field_names = Vec::new();
        if fetch_fields {
            // writeGenericValue of the names list
            match input.read_generic()? {
                Generic::List(values) => {
                    for v in values {
                        match v {
                            Generic::String(s) => field_names.push(s),
                            other => return Err(StreamError(format!("a stored field name of {other:?}")).into()),
                        }
                    }
                }
                Generic::Null => {}
                other => return Err(StreamError(format!("stored field names as {other:?}")).into()),
            }
        }
        Ok(StoredFields { fetch_fields, field_names })
    }

    pub(crate) fn write(&self, out: &mut StreamOut) {
        out.write_bool(self.fetch_fields);
        if self.fetch_fields {
            out.write_generic(&Generic::List(self.field_names.iter().map(|s| Generic::String(s.clone())).collect()));
        }
    }
}

fn read_optional_strings(input: &mut StreamIn<'_>) -> Result<Option<Vec<String>>> {
    Ok(if input.read_bool()? { Some(read_strings(input)?) } else { None })
}

fn write_optional_strings(v: Option<&[String]>, out: &mut StreamOut) {
    out.write_bool(v.is_some());
    if let Some(v) = v {
        out.write_string_collection(v);
    }
}

/// AbstractHighlighterBuilder: the options a highlight request and each
/// of its fields share. `order` is an Order ordinal (NONE 0, SCORE 1),
/// `boundary_scanner_type` a BoundaryScannerType one (CHARS, WORD,
/// SENTENCE), `options` a generic map.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HighlightOptions {
    pub pre_tags: Option<Vec<String>>,
    pub post_tags: Option<Vec<String>>,
    pub fragment_size: Option<i32>,
    pub number_of_fragments: Option<i32>,
    pub encoder: Option<String>,
    pub highlighter_type: Option<String>,
    pub fragmenter: Option<String>,
    pub highlight_query: Option<Box<Query>>,
    pub order: Option<usize>,
    pub highlight_filter: Option<bool>,
    pub boundary_scanner_type: Option<usize>,
    pub boundary_max_scan: Option<i32>,
    pub boundary_chars: Option<String>,
    pub boundary_scanner_locale: Option<String>,
    pub no_match_size: Option<i32>,
    pub phrase_limit: Option<i32>,
    pub options: Option<Generic>,
    pub require_field_match: Option<bool>,
    pub max_analyzed_offset: Option<i32>,
}

impl HighlightOptions {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<HighlightOptions> {
        let pre_tags = read_optional_strings(input)?;
        let post_tags = read_optional_strings(input)?;
        let fragment_size = input.read_optional_vint()?;
        let number_of_fragments = input.read_optional_vint()?;
        let encoder = input.read_optional_string()?;
        let highlighter_type = input.read_optional_string()?;
        let fragmenter = input.read_optional_string()?;
        let highlight_query = if input.read_bool()? { Some(Box::new(Query::read(input, version)?)) } else { None };
        let order = if input.read_bool()? { Some(input.read_enum(2)?) } else { None };
        let highlight_filter = input.read_optional_bool()?;
        let boundary_scanner_type = if input.read_bool()? { Some(input.read_enum(3)?) } else { None };
        let boundary_max_scan = input.read_optional_vint()?;
        let boundary_chars = if input.read_bool()? { Some(input.read_string()?) } else { None };
        let boundary_scanner_locale = if input.read_bool()? { Some(input.read_string()?) } else { None };
        let no_match_size = input.read_optional_vint()?;
        let phrase_limit = input.read_optional_vint()?;
        let options = if input.read_bool()? { Some(input.read_generic()?) } else { None };
        let require_field_match = input.read_optional_bool()?;
        let max_analyzed_offset = input.read_optional_int()?;
        Ok(HighlightOptions {
            pre_tags,
            post_tags,
            fragment_size,
            number_of_fragments,
            encoder,
            highlighter_type,
            fragmenter,
            highlight_query,
            order,
            highlight_filter,
            boundary_scanner_type,
            boundary_max_scan,
            boundary_chars,
            boundary_scanner_locale,
            no_match_size,
            phrase_limit,
            options,
            require_field_match,
            max_analyzed_offset,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        write_optional_strings(self.pre_tags.as_deref(), out);
        write_optional_strings(self.post_tags.as_deref(), out);
        out.write_optional_vint(self.fragment_size);
        out.write_optional_vint(self.number_of_fragments);
        out.write_optional_string(self.encoder.as_deref());
        out.write_optional_string(self.highlighter_type.as_deref());
        out.write_optional_string(self.fragmenter.as_deref());
        out.write_bool(self.highlight_query.is_some());
        if let Some(q) = &self.highlight_query {
            q.write(out);
        }
        out.write_bool(self.order.is_some());
        if let Some(o) = self.order {
            out.write_enum(o);
        }
        out.write_optional_bool(self.highlight_filter);
        out.write_bool(self.boundary_scanner_type.is_some());
        if let Some(b) = self.boundary_scanner_type {
            out.write_enum(b);
        }
        out.write_optional_vint(self.boundary_max_scan);
        for v in [&self.boundary_chars, &self.boundary_scanner_locale] {
            out.write_bool(v.is_some());
            if let Some(v) = v {
                out.write_string(v);
            }
        }
        out.write_optional_vint(self.no_match_size);
        out.write_optional_vint(self.phrase_limit);
        out.write_bool(self.options.is_some());
        if let Some(o) = &self.options {
            out.write_generic(o);
        }
        out.write_optional_bool(self.require_field_match);
        out.write_optional_int(self.max_analyzed_offset);
    }
}

/// HighlightBuilder.Field: its options, name, fragment offset (-1 for
/// none) and matched fields
#[derive(Debug, Clone, PartialEq)]
pub struct HighlightFieldBuilder {
    pub options: HighlightOptions,
    pub name: String,
    pub fragment_offset: i32,
    pub matched_fields: Option<Vec<String>>,
}

/// HighlightBuilder: its options, whether its fields keep their order
/// (given as an array) and its fields
#[derive(Debug, Clone, PartialEq)]
pub struct Highlight {
    pub options: HighlightOptions,
    pub use_explicit_field_order: bool,
    pub fields: Vec<HighlightFieldBuilder>,
}

impl Highlight {
    pub(crate) fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Highlight> {
        let options = HighlightOptions::read(input, version)?;
        let use_explicit_field_order = input.read_bool()?;
        let n = input.read_vint()?;
        let mut fields = Vec::new();
        for _ in 0..n.max(0) {
            let options = HighlightOptions::read(input, version)?;
            let name = input.read_string()?;
            let fragment_offset = input.read_vint()?;
            fields.push(HighlightFieldBuilder { options, name, fragment_offset, matched_fields: read_optional_strings(input)? });
        }
        Ok(Highlight { options, use_explicit_field_order, fields })
    }

    pub(crate) fn write(&self, out: &mut StreamOut) {
        self.options.write(out);
        out.write_bool(self.use_explicit_field_order);
        out.write_vint(self.fields.len() as i32);
        for f in &self.fields {
            f.options.write(out);
            out.write_string(&f.name);
            out.write_vint(f.fragment_offset);
            write_optional_strings(f.matched_fields.as_deref(), out);
        }
    }
}

/// A query builder: its boost, query name and kind.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub boost: f32,
    pub name: Option<String>,
    pub kind: QueryKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QueryKind {
    MatchAll,
    MatchNone { rewrite_reason: Option<String> },
    Match(Box<MatchQuery>),
    Term { field: String, value: Generic, case_insensitive: bool },
    /// a terms query of values (a terms lookup is not supported)
    Terms { field: String, values: Vec<Generic> },
    Range(Box<RangeQuery>),
    Bool(Box<BoolQuery>),
    Exists { field: String },
    Ids { ids: Vec<String> },
    /// a query builder this crate does not model, read by the node's reader
    Foreign(Box<ForeignQuery>),
}

/// A query builder read by the reader the node registers for the builders
/// this crate does not model: its whole named writeable as it was read
/// (written back as it is) and its toXContent
#[derive(Debug, Clone, PartialEq)]
pub struct ForeignQuery {
    pub name: String,
    pub bytes: Vec<u8>,
    pub json: serde_json::Value,
}

/// The query builders' readers of NamedWriteableRegistry that this crate
/// does not hold: one reader, which reads a query's whole named writeable
/// (its name first) and gives the builder's toXContent
pub type ForeignQueryReader = fn(&mut StreamIn<'_>, TransportVersion) -> Result<serde_json::Value>;

static FOREIGN_QUERIES: std::sync::OnceLock<ForeignQueryReader> = std::sync::OnceLock::new();

/// Registers the reader of the query builders this crate does not model
/// (the node does it once, as its plugins register their named writeables)
pub fn register_foreign_queries(reader: ForeignQueryReader) {
    let _ = FOREIGN_QUERIES.set(reader);
}

/// The query builders this crate models
const MODELED_QUERIES: [&str; 9] = ["match_all", "match_none", "match", "term", "terms", "range", "bool", "exists", "ids"];

/// MatchQueryBuilder's fields
#[derive(Debug, Clone, PartialEq)]
pub struct MatchQuery {
    pub field: String,
    pub value: Generic,
    /// Operator ordinal: OR 0, AND 1
    pub operator: i32,
    pub prefix_length: i32,
    pub max_expansions: i32,
    pub fuzzy_transpositions: bool,
    pub lenient: bool,
    /// ZeroTermsQueryOption: NONE 0, ALL 1, NULL 2
    pub zero_terms_query: i32,
    pub analyzer: Option<String>,
    pub minimum_should_match: Option<String>,
    pub fuzzy_rewrite: Option<String>,
    /// Fuzziness: its text and, for AUTO with custom bounds, the bounds
    pub fuzziness: Option<(String, Option<(i32, i32)>)>,
    pub auto_generate_synonyms_phrase_query: bool,
}

/// RangeQueryBuilder's fields
#[derive(Debug, Clone, PartialEq)]
pub struct RangeQuery {
    pub field: String,
    pub from: Generic,
    pub to: Generic,
    pub include_lower: bool,
    pub include_upper: bool,
    /// the ZoneId's id
    pub time_zone: Option<String>,
    pub format: Option<String>,
    pub relation: Option<String>,
}

/// BoolQueryBuilder's fields
#[derive(Debug, Clone, PartialEq)]
pub struct BoolQuery {
    pub must: Vec<Query>,
    pub must_not: Vec<Query>,
    pub should: Vec<Query>,
    pub filter: Vec<Query>,
    pub adjust_pure_negative: bool,
    pub minimum_should_match: Option<String>,
}

impl Query {
    /// StreamInput.readNamedWriteable(QueryBuilder.class)
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Query> {
        let start = input.clone();
        let name = input.read_string()?;
        if !MODELED_QUERIES.contains(&name.as_str()) {
            let Some(reader) = FOREIGN_QUERIES.get() else {
                return not_supported(format!("the [{name}] query"));
            };
            let mut probe = start.clone();
            let json = reader(&mut probe, version)?;
            let bytes = start.clone().read_bytes(probe.position() - start.position())?.to_vec();
            *input = probe;
            let mut head = StreamIn::new(&bytes);
            head.read_string()?;
            let boost = head.read_float()?;
            let query_name = head.read_optional_string()?;
            return Ok(Query { boost, name: query_name, kind: QueryKind::Foreign(Box::new(ForeignQuery { name, bytes, json })) });
        }
        let boost = input.read_float()?;
        let query_name = input.read_optional_string()?;
        let kind = match name.as_str() {
            "match_all" => QueryKind::MatchAll,
            "match_none" => QueryKind::MatchNone { rewrite_reason: input.read_optional_string()? },
            "match" => {
                let field = input.read_string()?;
                let value = input.read_generic()?;
                let operator = input.read_enum(2)? as i32;
                let prefix_length = input.read_vint()?;
                let max_expansions = input.read_vint()?;
                let fuzzy_transpositions = input.read_bool()?;
                let lenient = input.read_bool()?;
                let zero_terms_query = input.read_vint()?;
                if !(0..=2).contains(&zero_terms_query) {
                    return Err(StreamError(format!("unknown serialized type [{zero_terms_query}]")).into());
                }
                let analyzer = input.read_optional_string()?;
                let minimum_should_match = input.read_optional_string()?;
                let fuzzy_rewrite = input.read_optional_string()?;
                let fuzziness = if input.read_bool()? {
                    let text = input.read_string()?;
                    let bounds = if input.read_bool()? { Some((input.read_vint()?, input.read_vint()?)) } else { None };
                    Some((text, bounds))
                } else {
                    None
                };
                let auto_generate_synonyms_phrase_query = input.read_bool()?;
                QueryKind::Match(Box::new(MatchQuery {
                    field,
                    value,
                    operator,
                    prefix_length,
                    max_expansions,
                    fuzzy_transpositions,
                    lenient,
                    zero_terms_query,
                    analyzer,
                    minimum_should_match,
                    fuzzy_rewrite,
                    fuzziness,
                    auto_generate_synonyms_phrase_query,
                }))
            }
            "term" => {
                let field = input.read_string()?;
                let value = input.read_generic()?;
                QueryKind::Term { field, value, case_insensitive: input.read_bool()? }
            }
            "terms" => {
                let field = input.read_string()?;
                if input.read_bool()? {
                    return not_supported("a terms lookup");
                }
                let mut values = Vec::new();
                if input.read_bool()? {
                    // BinaryValues: the serialized length, the list header,
                    // then the generic values
                    input.read_vint()?;
                    input.read_byte()?;
                    let n = input.read_vint()?;
                    for _ in 0..n.max(0) {
                        values.push(input.read_generic()?);
                    }
                }
                QueryKind::Terms { field, values }
            }
            "range" => {
                let field = input.read_string()?;
                let from = input.read_generic()?;
                let to = input.read_generic()?;
                let include_lower = input.read_bool()?;
                let include_upper = input.read_bool()?;
                let time_zone = if input.read_bool()? { Some(input.read_string()?) } else { None };
                let format = input.read_optional_string()?;
                let relation = input.read_optional_string()?;
                QueryKind::Range(Box::new(RangeQuery { field, from, to, include_lower, include_upper, time_zone, format, relation }))
            }
            "bool" => {
                let must = read_queries(input, version)?;
                let must_not = read_queries(input, version)?;
                let should = read_queries(input, version)?;
                let filter = read_queries(input, version)?;
                let adjust_pure_negative = input.read_bool()?;
                let minimum_should_match = input.read_optional_string()?;
                QueryKind::Bool(Box::new(BoolQuery { must, must_not, should, filter, adjust_pure_negative, minimum_should_match }))
            }
            "exists" => QueryKind::Exists { field: input.read_string()? },
            "ids" => QueryKind::Ids { ids: read_strings(input)? },
            other => return not_supported(format!("the [{other}] query")),
        };
        Ok(Query { boost, name: query_name, kind })
    }

    /// StreamOutput.writeNamedWriteable of the query builder
    pub fn write(&self, out: &mut StreamOut) {
        if let QueryKind::Foreign(f) = &self.kind {
            out.write_bytes(&f.bytes);
            return;
        }
        out.write_string(self.kind.name());
        out.write_float(self.boost);
        out.write_optional_string(self.name.as_deref());
        match &self.kind {
            QueryKind::MatchAll => {}
            QueryKind::MatchNone { rewrite_reason } => out.write_optional_string(rewrite_reason.as_deref()),
            QueryKind::Match(m) => {
                out.write_string(&m.field);
                out.write_generic(&m.value);
                out.write_vint(m.operator);
                out.write_vint(m.prefix_length);
                out.write_vint(m.max_expansions);
                out.write_bool(m.fuzzy_transpositions);
                out.write_bool(m.lenient);
                out.write_vint(m.zero_terms_query);
                out.write_optional_string(m.analyzer.as_deref());
                out.write_optional_string(m.minimum_should_match.as_deref());
                out.write_optional_string(m.fuzzy_rewrite.as_deref());
                match &m.fuzziness {
                    Some((text, bounds)) => {
                        out.write_bool(true);
                        out.write_string(text);
                        match bounds {
                            Some((low, high)) => {
                                out.write_bool(true);
                                out.write_vint(*low);
                                out.write_vint(*high);
                            }
                            None => out.write_bool(false),
                        }
                    }
                    None => out.write_bool(false),
                }
                out.write_bool(m.auto_generate_synonyms_phrase_query);
            }
            QueryKind::Term { field, value, case_insensitive } => {
                out.write_string(field);
                out.write_generic(value);
                out.write_bool(*case_insensitive);
            }
            QueryKind::Terms { field, values } => {
                out.write_string(field);
                // no terms lookup, then the values as BinaryValues
                out.write_bool(false);
                out.write_bool(true);
                let mut serialized = StreamOut::new();
                // StreamOutput.GENERIC_LIST_HEADER
                serialized.write_byte(7);
                serialized.write_vint(values.len() as i32);
                for v in values {
                    serialized.write_generic(v);
                }
                out.write_byte_array(&serialized.into_bytes());
            }
            QueryKind::Range(r) => {
                out.write_string(&r.field);
                out.write_generic(&r.from);
                out.write_generic(&r.to);
                out.write_bool(r.include_lower);
                out.write_bool(r.include_upper);
                match &r.time_zone {
                    Some(z) => {
                        out.write_bool(true);
                        out.write_string(z);
                    }
                    None => out.write_bool(false),
                }
                out.write_optional_string(r.format.as_deref());
                out.write_optional_string(r.relation.as_deref());
            }
            QueryKind::Bool(b) => {
                for clauses in [&b.must, &b.must_not, &b.should, &b.filter] {
                    out.write_vint(clauses.len() as i32);
                    for q in clauses {
                        q.write(out);
                    }
                }
                out.write_bool(b.adjust_pure_negative);
                out.write_optional_string(b.minimum_should_match.as_deref());
            }
            QueryKind::Exists { field } => out.write_string(field),
            QueryKind::Ids { ids } => out.write_string_collection(ids),
            QueryKind::Foreign(_) => unreachable!("written whole above"),
        }
    }
}

impl QueryKind {
    /// the query builder's NAME
    pub fn name(&self) -> &str {
        match self {
            QueryKind::MatchAll => "match_all",
            QueryKind::MatchNone { .. } => "match_none",
            QueryKind::Match(_) => "match",
            QueryKind::Term { .. } => "term",
            QueryKind::Terms { .. } => "terms",
            QueryKind::Range(_) => "range",
            QueryKind::Bool(_) => "bool",
            QueryKind::Exists { .. } => "exists",
            QueryKind::Ids { .. } => "ids",
            QueryKind::Foreign(f) => &f.name,
        }
    }
}

/// StreamInput.readNamedWriteableCollectionAsList of queries
fn read_queries(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Vec<Query>> {
    let n = input.read_vint()?;
    (0..n.max(0)).map(|_| Query::read(input, version)).collect()
}

/// The parts of a search source (SearchSourceBuilder) this node reads
/// and writes. from and size are -1 when unset, terminate_after 0.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchSource {
    pub explain: Option<bool>,
    pub fetch_source: Option<FetchSource>,
    pub docvalue_fields: Option<Vec<FieldAndFormat>>,
    pub stored_fields: Option<StoredFields>,
    pub from: i32,
    /// IndexBoost: index name and boost
    pub index_boosts: Vec<(String, f32)>,
    pub min_score: Option<f32>,
    pub post_filter: Option<Query>,
    /// the sub-searches' queries (one at most without a rank builder)
    pub query: Option<Query>,
    pub size: i32,
    pub stats: Option<Vec<String>>,
    pub terminate_after: i32,
    pub timeout: Option<TimeValue>,
    pub track_scores: bool,
    pub version: Option<bool>,
    pub seq_no_primary_term: Option<bool>,
    pub track_total_hits_up_to: Option<i32>,
    pub fetch_fields: Option<Vec<FieldAndFormat>>,
    /// the runtime mappings, a generic map
    pub runtime_mappings: Vec<(Generic, Generic)>,
    pub skip_inner_hits: bool,
    /// the sorts, in order (none: by score)
    pub sorts: Vec<SortBuilder>,
    /// the aggregations (crate::aggregations)
    pub aggregations: Option<crate::aggregations::AggregationTree>,
    pub highlight: Option<Highlight>,
    /// SearchAfterBuilder's sort values (generic values)
    pub search_after: Option<Vec<Generic>>,
    pub script_fields: Option<Vec<ScriptField>>,
    pub rescorers: Option<Vec<Rescorer>>,
    pub collapse: Option<Collapse>,
    pub suggest: Option<Suggest>,
    /// PointInTimeBuilder: the point in time's encoded id and the keep
    /// alive a search gives it
    pub pit: Option<(Vec<u8>, Option<TimeValue>)>,
}

/// A SuggestBuilder: the global text and each named suggestion, in order
#[derive(Debug, Clone, PartialEq)]
pub struct Suggest {
    pub global_text: Option<String>,
    pub suggestions: Vec<(String, SuggestionBuilder)>,
}

/// TermSuggestionBuilder.SuggestMode's names, by ordinal
pub const SUGGEST_MODES: [&str; 3] = ["missing", "popular", "always"];
/// SortBy's names, by ordinal
pub const SUGGEST_SORTS: [&str; 2] = ["score", "frequency"];
/// TermSuggestionBuilder.StringDistanceImpl's names, by ordinal
pub const STRING_DISTANCES: [&str; 5] = ["internal", "damerau_levenshtein", "levenshtein", "jaro_winkler", "ngram"];

/// A SuggestionBuilder: its common options, then its suggester's
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionBuilder {
    pub field: String,
    pub text: Option<String>,
    pub prefix: Option<String>,
    pub regex: Option<String>,
    pub analyzer: Option<String>,
    pub size: Option<i32>,
    pub shard_size: Option<i32>,
    pub options: SuggesterOptions,
}

/// The suggester of a SuggestionBuilder (its writeable name) and its own
/// options
#[derive(Debug, Clone, PartialEq)]
pub enum SuggesterOptions {
    Term(TermSuggestionOptions),
    Phrase(PhraseSuggestionOptions),
    Completion(CompletionSuggestionOptions),
}

/// CompletionSuggestionBuilder's own options
#[derive(Debug, Clone, PartialEq)]
pub struct CompletionSuggestionOptions {
    pub fuzzy: Option<CompletionFuzzyOptions>,
    /// RegexOptions: the flags value and the most determinized states
    pub regex: Option<(i32, i32)>,
    /// the query contexts as JSON bytes
    pub contexts: Option<Vec<u8>>,
    pub skip_duplicates: bool,
}

/// FuzzyOptions
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompletionFuzzyOptions {
    pub transpositions: bool,
    pub unicode_aware: bool,
    pub edit_distance: i32,
    pub min_length: i32,
    pub prefix_length: i32,
    pub max_determinized_states: i32,
}

impl CompletionSuggestionOptions {
    fn read(input: &mut StreamIn<'_>) -> Result<CompletionSuggestionOptions> {
        let fuzzy = if input.read_bool()? {
            Some(CompletionFuzzyOptions {
                transpositions: input.read_bool()?,
                unicode_aware: input.read_bool()?,
                edit_distance: input.read_vint()?,
                min_length: input.read_vint()?,
                prefix_length: input.read_vint()?,
                max_determinized_states: input.read_vint()?,
            })
        } else {
            None
        };
        let regex = if input.read_bool()? { Some((input.read_vint()?, input.read_vint()?)) } else { None };
        // readOptionalBytesReference: the length plus one, 0 for null
        let n = input.read_vint()?;
        let contexts = if n <= 0 { None } else { Some(input.read_bytes((n - 1) as usize)?.to_vec()) };
        Ok(CompletionSuggestionOptions { fuzzy, regex, contexts, skip_duplicates: input.read_bool()? })
    }

    fn write(&self, out: &mut StreamOut) {
        match &self.fuzzy {
            None => out.write_bool(false),
            Some(f) => {
                out.write_bool(true);
                out.write_bool(f.transpositions);
                out.write_bool(f.unicode_aware);
                out.write_vint(f.edit_distance);
                out.write_vint(f.min_length);
                out.write_vint(f.prefix_length);
                out.write_vint(f.max_determinized_states);
            }
        }
        match self.regex {
            None => out.write_bool(false),
            Some((flags, states)) => {
                out.write_bool(true);
                out.write_vint(flags);
                out.write_vint(states);
            }
        }
        match &self.contexts {
            None => out.write_vint(0),
            Some(b) => {
                out.write_vint(b.len() as i32 + 1);
                out.write_bytes(b);
            }
        }
        out.write_bool(self.skip_duplicates);
    }
}

/// PhraseSuggestionBuilder's own options (a collate query is not read or
/// written here)
#[derive(Debug, Clone, PartialEq)]
pub struct PhraseSuggestionOptions {
    pub max_errors: f32,
    pub real_word_error_likelihood: f32,
    pub confidence: f32,
    pub gram_size: Option<i32>,
    pub model: Option<SmoothingModel>,
    pub force_unigrams: bool,
    pub token_limit: i32,
    pub pre_tag: Option<String>,
    pub post_tag: Option<String>,
    pub separator: String,
    /// the "direct_generator" candidate generators
    pub generators: Vec<DirectCandidateGenerator>,
}

/// A SmoothingModel (a named writeable)
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SmoothingModel {
    StupidBackoff { discount: f64 },
    Laplace { alpha: f64 },
    Linear { trigram: f64, bigram: f64, unigram: f64 },
}

/// DirectCandidateGeneratorBuilder: each option as given (None: unset)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DirectCandidateGenerator {
    pub field: String,
    pub suggest_mode: Option<String>,
    pub accuracy: Option<f32>,
    pub size: Option<i32>,
    pub sort: Option<String>,
    pub string_distance: Option<String>,
    pub max_edits: Option<i32>,
    pub max_inspections: Option<i32>,
    pub max_term_freq: Option<f32>,
    pub prefix_length: Option<i32>,
    pub min_word_length: Option<i32>,
    pub min_doc_freq: Option<f32>,
    pub pre_filter: Option<String>,
    pub post_filter: Option<String>,
}

impl DirectCandidateGenerator {
    fn read(input: &mut StreamIn<'_>) -> Result<DirectCandidateGenerator> {
        Ok(DirectCandidateGenerator {
            field: input.read_string()?,
            suggest_mode: input.read_optional_string()?,
            accuracy: input.read_optional_float()?,
            size: input.read_optional_vint()?,
            sort: input.read_optional_string()?,
            string_distance: input.read_optional_string()?,
            max_edits: input.read_optional_vint()?,
            max_inspections: input.read_optional_vint()?,
            max_term_freq: input.read_optional_float()?,
            prefix_length: input.read_optional_vint()?,
            min_word_length: input.read_optional_vint()?,
            min_doc_freq: input.read_optional_float()?,
            pre_filter: input.read_optional_string()?,
            post_filter: input.read_optional_string()?,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.field);
        out.write_optional_string(self.suggest_mode.as_deref());
        out.write_optional_float(self.accuracy);
        out.write_optional_vint(self.size);
        out.write_optional_string(self.sort.as_deref());
        out.write_optional_string(self.string_distance.as_deref());
        out.write_optional_vint(self.max_edits);
        out.write_optional_vint(self.max_inspections);
        out.write_optional_float(self.max_term_freq);
        out.write_optional_vint(self.prefix_length);
        out.write_optional_vint(self.min_word_length);
        out.write_optional_float(self.min_doc_freq);
        out.write_optional_string(self.pre_filter.as_deref());
        out.write_optional_string(self.post_filter.as_deref());
    }
}

impl PhraseSuggestionOptions {
    /// PhraseSuggestionBuilder(StreamInput), past SuggestionBuilder's
    /// common fields
    fn read(input: &mut StreamIn<'_>) -> Result<PhraseSuggestionOptions> {
        let max_errors = input.read_float()?;
        let real_word_error_likelihood = input.read_float()?;
        let confidence = input.read_float()?;
        let gram_size = input.read_optional_vint()?;
        let model = if input.read_bool()? {
            Some(match input.read_string()?.as_str() {
                "stupid_backoff" => SmoothingModel::StupidBackoff { discount: input.read_double()? },
                "laplace" => SmoothingModel::Laplace { alpha: input.read_double()? },
                "linear" => SmoothingModel::Linear {
                    trigram: input.read_double()?,
                    bigram: input.read_double()?,
                    unigram: input.read_double()?,
                },
                other => return not_supported(format!("the [{other}] smoothing model")),
            })
        } else {
            None
        };
        let force_unigrams = input.read_bool()?;
        // the reader clamps a larger token limit to the checker's maximum
        let token_limit = input.read_vint()?.min(PHRASE_MAX_TOKEN_LIMIT);
        let pre_tag = input.read_optional_string()?;
        let post_tag = input.read_optional_string()?;
        let separator = input.read_string()?;
        if input.read_bool()? {
            return not_supported("the [collate] option of the phrase suggester");
        }
        // the collate params (null without a collate query), then the
        // prune flag, always sent and meaningless without a collate query
        if input.read_generic()? != Generic::Null {
            return not_supported("the [collate] option of the phrase suggester");
        }
        input.read_optional_bool()?;
        let mut generators = Vec::new();
        for _ in 0..input.read_vint()?.max(0) {
            let kind = input.read_string()?;
            if kind != "direct_generator" {
                return not_supported(format!("the [{kind}] candidate generator"));
            }
            for _ in 0..input.read_vint()?.max(0) {
                generators.push(DirectCandidateGenerator::read(input)?);
            }
        }
        Ok(PhraseSuggestionOptions {
            max_errors,
            real_word_error_likelihood,
            confidence,
            gram_size,
            model,
            force_unigrams,
            token_limit,
            pre_tag,
            post_tag,
            separator,
            generators,
        })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_float(self.max_errors);
        out.write_float(self.real_word_error_likelihood);
        out.write_float(self.confidence);
        out.write_optional_vint(self.gram_size);
        match self.model {
            None => out.write_bool(false),
            Some(m) => {
                out.write_bool(true);
                match m {
                    SmoothingModel::StupidBackoff { discount } => {
                        out.write_string("stupid_backoff");
                        out.write_double(discount);
                    }
                    SmoothingModel::Laplace { alpha } => {
                        out.write_string("laplace");
                        out.write_double(alpha);
                    }
                    SmoothingModel::Linear { trigram, bigram, unigram } => {
                        out.write_string("linear");
                        out.write_double(trigram);
                        out.write_double(bigram);
                        out.write_double(unigram);
                    }
                }
            }
        }
        out.write_bool(self.force_unigrams);
        out.write_vint(self.token_limit);
        out.write_optional_string(self.pre_tag.as_deref());
        out.write_optional_string(self.post_tag.as_deref());
        out.write_string(&self.separator);
        // no collate query, no collate params (writeMapWithConsistentOrder
        // of null), the prune flag's default (the reader takes it as a
        // primitive: never null)
        out.write_bool(false);
        out.write_byte(0xff);
        out.write_optional_bool(Some(false));
        // writeMap of the generators by type
        if self.generators.is_empty() {
            out.write_vint(0);
        } else {
            out.write_vint(1);
            out.write_string("direct_generator");
            out.write_vint(self.generators.len() as i32);
            self.generators.iter().for_each(|g| g.write(out));
        }
    }
}

/// NoisyChannelSpellChecker.MAX_TOKEN_LIMIT
const PHRASE_MAX_TOKEN_LIMIT: i32 = 1000;

/// TermSuggestionBuilder's own options (the enums by ordinal)
#[derive(Debug, Clone, PartialEq)]
pub struct TermSuggestionOptions {
    pub suggest_mode: usize,
    pub accuracy: f32,
    pub sort: usize,
    pub string_distance: usize,
    pub max_edits: i32,
    pub max_inspections: i32,
    pub max_term_freq: f32,
    pub prefix_length: i32,
    pub min_word_length: i32,
    pub min_doc_freq: f32,
}

impl Suggest {
    fn read(input: &mut StreamIn<'_>) -> Result<Suggest> {
        let global_text = input.read_optional_string()?;
        let n = input.read_vint()?;
        let mut suggestions = Vec::new();
        for _ in 0..n.max(0) {
            let name = input.read_string()?;
            // readNamedWriteable(SuggestionBuilder.class)
            let suggester = input.read_string()?;
            if suggester != "term" && suggester != "phrase" && suggester != "completion" {
                return not_supported(format!("the [{suggester}] suggester"));
            }
            let field = input.read_string()?;
            let text = input.read_optional_string()?;
            let prefix = input.read_optional_string()?;
            let regex = input.read_optional_string()?;
            let analyzer = input.read_optional_string()?;
            let size = input.read_optional_vint()?;
            let shard_size = input.read_optional_vint()?;
            if suggester == "phrase" || suggester == "completion" {
                let options = if suggester == "phrase" {
                    SuggesterOptions::Phrase(PhraseSuggestionOptions::read(input)?)
                } else {
                    SuggesterOptions::Completion(CompletionSuggestionOptions::read(input)?)
                };
                suggestions.push((name, SuggestionBuilder { field, text, prefix, regex, analyzer, size, shard_size, options }));
                continue;
            }
            let suggest_mode = input.read_enum(SUGGEST_MODES.len())?;
            let accuracy = input.read_float()?;
            let sort = input.read_enum(SUGGEST_SORTS.len())?;
            let string_distance = input.read_enum(STRING_DISTANCES.len())?;
            let term = TermSuggestionOptions {
                suggest_mode,
                accuracy,
                sort,
                string_distance,
                max_edits: input.read_vint()?,
                max_inspections: input.read_vint()?,
                max_term_freq: input.read_float()?,
                prefix_length: input.read_vint()?,
                min_word_length: input.read_vint()?,
                min_doc_freq: input.read_float()?,
            };
            let options = SuggesterOptions::Term(term);
            suggestions.push((name, SuggestionBuilder { field, text, prefix, regex, analyzer, size, shard_size, options }));
        }
        Ok(Suggest { global_text, suggestions })
    }

    fn write(&self, out: &mut StreamOut) {
        out.write_optional_string(self.global_text.as_deref());
        out.write_vint(self.suggestions.len() as i32);
        for (name, s) in &self.suggestions {
            out.write_string(name);
            out.write_string(match s.options {
                SuggesterOptions::Term(_) => "term",
                SuggesterOptions::Phrase(_) => "phrase",
                SuggesterOptions::Completion(_) => "completion",
            });
            out.write_string(&s.field);
            out.write_optional_string(s.text.as_deref());
            out.write_optional_string(s.prefix.as_deref());
            out.write_optional_string(s.regex.as_deref());
            out.write_optional_string(s.analyzer.as_deref());
            out.write_optional_vint(s.size);
            out.write_optional_vint(s.shard_size);
            let t = match &s.options {
                SuggesterOptions::Term(t) => t,
                SuggesterOptions::Phrase(p) => {
                    p.write(out);
                    continue;
                }
                SuggesterOptions::Completion(c) => {
                    c.write(out);
                    continue;
                }
            };
            out.write_enum(t.suggest_mode);
            out.write_float(t.accuracy);
            out.write_enum(t.sort);
            out.write_enum(t.string_distance);
            out.write_vint(t.max_edits);
            out.write_vint(t.max_inspections);
            out.write_float(t.max_term_freq);
            out.write_vint(t.prefix_length);
            out.write_vint(t.min_word_length);
            out.write_float(t.min_doc_freq);
        }
    }
}

/// A shard's suggestion: its name, size, entries (each token or phrase of
/// the text with its offset, length and options) and its suggester's own
/// field
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionResult {
    pub name: String,
    pub size: i32,
    pub entries: Vec<SuggestionEntry>,
    pub kind: SuggestionKind,
}

/// The suggester of a SuggestionResult (its writeable name)
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SuggestionKind {
    /// TermSuggestion: the SortBy ordinal
    Term { sort: usize },
    Phrase,
    Completion { skip_duplicates: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionEntry {
    pub text: String,
    pub offset: i32,
    pub length: i32,
    pub options: Vec<SuggestionOption>,
    /// PhraseSuggestion.Entry's cutoff score (0 for a term entry, which
    /// has none)
    pub cutoff: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionOption {
    pub text: String,
    pub highlighted: Option<String>,
    pub score: f32,
    pub collate_match: Option<bool>,
    /// a term option's doc frequency (0 for another option)
    pub freq: i32,
    /// a completion option's document (its ScoreDoc's doc; its score is
    /// the option's) and named contexts (each name's values in the order
    /// of their HashSet)
    pub doc: i32,
    pub contexts: Vec<(String, Vec<String>)>,
}

fn read_optional_text(input: &mut StreamIn<'_>) -> Result<Option<String>> {
    let n = input.read_int()?;
    if n == -1 {
        return Ok(None);
    }
    if n < 0 {
        return Err(StreamError(format!("negative text length {n}")).into());
    }
    Ok(Some(String::from_utf8_lossy(input.read_bytes(n as usize)?).into_owned()))
}

fn write_optional_text(s: Option<&str>, out: &mut StreamOut) {
    match s {
        None => out.write_int(-1),
        Some(s) => write_text(s, out),
    }
}

impl SuggestionResult {
    /// Suggest(StreamInput): readNamedWriteableCollectionAsList of the
    /// suggestions, each a term, phrase or completion suggestion
    pub fn read_all(input: &mut StreamIn<'_>) -> Result<Vec<SuggestionResult>> {
        let n = input.read_vint()?;
        let mut suggestions = Vec::new();
        for _ in 0..n.max(0) {
            let suggester = input.read_string()?;
            let (term, completion) = match suggester.as_str() {
                "term" => (true, false),
                "phrase" => (false, false),
                "completion" => (false, true),
                _ => return not_supported(format!("the [{suggester}] suggestion of a shard's query result")),
            };
            let name = input.read_string()?;
            let size = input.read_vint()?;
            let m = input.read_vint()?;
            let mut entries = Vec::new();
            for _ in 0..m.max(0) {
                let text = read_text(input)?;
                let offset = input.read_vint()?;
                let length = input.read_vint()?;
                let k = input.read_vint()?;
                let mut options = Vec::new();
                for _ in 0..k.max(0) {
                    // Suggestion.Entry.Option: the text, score,
                    // highlighted text and collate match
                    let text = read_text(input)?;
                    let score = input.read_float()?;
                    let highlighted = read_optional_text(input)?;
                    let collate_match = input.read_optional_bool()?;
                    let freq = if term { input.read_vint()? } else { 0 };
                    let (mut doc, mut contexts) = (0, Vec::new());
                    if completion {
                        // Lucene.readScoreDoc, then the hit (a query
                        // result's options have none yet), then the contexts
                        doc = input.read_vint()?;
                        input.read_float()?;
                        if input.read_bool()? {
                            return not_supported("the hit of a completion suggestion's option");
                        }
                        for _ in 0..input.read_int()?.max(0) {
                            let name = input.read_string()?;
                            contexts.push((name, input.read_string_collection()?));
                        }
                    }
                    options.push(SuggestionOption { text, highlighted, score, collate_match, freq, doc, contexts });
                }
                let cutoff = if term || completion { 0.0 } else { input.read_double()? };
                entries.push(SuggestionEntry { text, offset, length, options, cutoff });
            }
            let kind = if term {
                SuggestionKind::Term { sort: input.read_enum(SUGGEST_SORTS.len())? }
            } else if completion {
                SuggestionKind::Completion { skip_duplicates: input.read_bool()? }
            } else {
                SuggestionKind::Phrase
            };
            suggestions.push(SuggestionResult { name, size, entries, kind });
        }
        Ok(suggestions)
    }

    /// Suggest.writeTo: writeNamedWriteableCollection of the suggestions
    pub fn write_all(suggestions: &[SuggestionResult], out: &mut StreamOut) {
        out.write_vint(suggestions.len() as i32);
        for s in suggestions {
            let (term, completion) = match s.kind {
                SuggestionKind::Term { .. } => (true, false),
                SuggestionKind::Phrase => (false, false),
                SuggestionKind::Completion { .. } => (false, true),
            };
            out.write_string(match s.kind {
                SuggestionKind::Term { .. } => "term",
                SuggestionKind::Phrase => "phrase",
                SuggestionKind::Completion { .. } => "completion",
            });
            out.write_string(&s.name);
            out.write_vint(s.size);
            out.write_vint(s.entries.len() as i32);
            for e in &s.entries {
                write_text(&e.text, out);
                out.write_vint(e.offset);
                out.write_vint(e.length);
                out.write_vint(e.options.len() as i32);
                for o in &e.options {
                    write_text(&o.text, out);
                    out.write_float(o.score);
                    write_optional_text(o.highlighted.as_deref(), out);
                    out.write_optional_bool(o.collate_match);
                    if term {
                        out.write_vint(o.freq);
                    }
                    if completion {
                        out.write_vint(o.doc);
                        out.write_float(o.score);
                        out.write_bool(false);
                        out.write_int(o.contexts.len() as i32);
                        for (name, values) in &o.contexts {
                            out.write_string(name);
                            out.write_string_collection(values);
                        }
                    }
                }
                if !term && !completion {
                    out.write_double(e.cutoff);
                }
            }
            match s.kind {
                SuggestionKind::Term { sort } => out.write_enum(sort),
                SuggestionKind::Completion { skip_duplicates } => out.write_bool(skip_duplicates),
                SuggestionKind::Phrase => {}
            }
        }
    }
}

/// A CollapseBuilder: the field, the most group searches run at once (0:
/// the default) and the inner hits each group fetches
#[derive(Debug, Clone, PartialEq)]
pub struct Collapse {
    pub field: String,
    pub max_concurrent_group_requests: i32,
    pub inner_hits: Vec<InnerHit>,
}

impl Collapse {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Collapse> {
        let field = input.read_string()?;
        let max_concurrent_group_requests = input.read_vint()?;
        let n = input.read_vint()?;
        let inner_hits = (0..n.max(0)).map(|_| InnerHit::read(input, version)).collect::<Result<Vec<_>>>()?;
        Ok(Collapse { field, max_concurrent_group_requests, inner_hits })
    }

    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_string(&self.field);
        out.write_vint(self.max_concurrent_group_requests);
        out.write_vint(self.inner_hits.len() as i32);
        self.inner_hits.iter().for_each(|h| h.write(out, version));
    }
}

/// An InnerHitBuilder (here, a collapse's group search)
#[derive(Debug, Clone, PartialEq)]
pub struct InnerHit {
    pub name: Option<String>,
    pub ignore_unmapped: bool,
    pub from: i32,
    pub size: i32,
    pub explain: bool,
    pub version: bool,
    pub seq_no_primary_term: bool,
    pub track_scores: bool,
    pub stored_fields: Option<StoredFields>,
    pub docvalue_fields: Option<Vec<FieldAndFormat>>,
    /// a HashSet, written sorted by name; held in its order as read
    pub script_fields: Option<Vec<ScriptField>>,
    pub fetch_source: Option<FetchSource>,
    pub sorts: Option<Vec<SortBuilder>>,
    pub highlight: Option<Highlight>,
    pub collapse: Option<Box<Collapse>>,
    pub fetch_fields: Option<Vec<FieldAndFormat>>,
}

impl InnerHit {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<InnerHit> {
        let name = input.read_optional_string()?;
        let ignore_unmapped = input.read_bool()?;
        let from = input.read_vint()?;
        let size = input.read_vint()?;
        let explain = input.read_bool()?;
        let hit_version = input.read_bool()?;
        let seq_no_primary_term = input.read_bool()?;
        let track_scores = input.read_bool()?;
        let stored_fields = if input.read_bool()? { Some(StoredFields::read(input)?) } else { None };
        let docvalue_fields = FieldAndFormat::read_list(input)?;
        let script_fields = ScriptField::read_list(input)?;
        let fetch_source = if input.read_bool()? { Some(FetchSource::read(input, version)?) } else { None };
        let sorts = if input.read_bool()? {
            let n = input.read_vint()?;
            Some((0..n.max(0)).map(|_| SortBuilder::read(input)).collect::<Result<Vec<_>>>()?)
        } else {
            None
        };
        let highlight = if input.read_bool()? { Some(Highlight::read(input, version)?) } else { None };
        let collapse = if input.read_bool()? { Some(Box::new(Collapse::read(input, version)?)) } else { None };
        let fetch_fields = FieldAndFormat::read_list(input)?;
        Ok(InnerHit {
            name,
            ignore_unmapped,
            from,
            size,
            explain,
            version: hit_version,
            seq_no_primary_term,
            track_scores,
            stored_fields,
            docvalue_fields,
            script_fields,
            fetch_source,
            sorts,
            highlight,
            collapse,
            fetch_fields,
        })
    }

    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_optional_string(self.name.as_deref());
        out.write_bool(self.ignore_unmapped);
        out.write_vint(self.from);
        out.write_vint(self.size);
        out.write_bool(self.explain);
        out.write_bool(self.version);
        out.write_bool(self.seq_no_primary_term);
        out.write_bool(self.track_scores);
        out.write_bool(self.stored_fields.is_some());
        if let Some(f) = &self.stored_fields {
            f.write(out);
        }
        FieldAndFormat::write_list(self.docvalue_fields.as_deref(), out);
        ScriptField::write_list(self.script_fields.as_deref(), out);
        out.write_bool(self.fetch_source.is_some());
        if let Some(f) = &self.fetch_source {
            f.write(out, version);
        }
        out.write_bool(self.sorts.is_some());
        if let Some(sorts) = &self.sorts {
            out.write_vint(sorts.len() as i32);
            sorts.iter().for_each(|s| s.write(out));
        }
        out.write_bool(self.highlight.is_some());
        if let Some(h) = &self.highlight {
            h.write(out);
        }
        out.write_bool(self.collapse.is_some());
        if let Some(c) = &self.collapse {
            c.write(out, version);
        }
        FieldAndFormat::write_list(self.fetch_fields.as_deref(), out);
    }
}

/// QueryRescoreMode's names, by ordinal
pub const RESCORE_MODES: [&str; 5] = ["avg", "max", "min", "total", "multiply"];

/// A RescorerBuilder: its window size (none: the default) and kind
#[derive(Debug, Clone, PartialEq)]
pub struct Rescorer {
    pub window_size: Option<i32>,
    pub kind: RescorerKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RescorerKind {
    /// QueryRescorerBuilder: the rescore query, the score mode (an ordinal
    /// of RESCORE_MODES) and the two weights
    Query { query: Box<Query>, score_mode: usize, rescore_query_weight: f32, query_weight: f32 },
    /// ScriptRescorerBuilder: its script
    Script(crate::update::Script),
}

impl Rescorer {
    /// a flag, then readNamedWriteableCollectionAsList(RescorerBuilder.class)
    fn read_list(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Option<Vec<Rescorer>>> {
        if !input.read_bool()? {
            return Ok(None);
        }
        let n = input.read_vint()?;
        let mut rescorers = Vec::new();
        for _ in 0..n.max(0) {
            let name = input.read_string()?;
            if name != "query" && name != "script" {
                return not_supported(format!("the [{name}] rescorer"));
            }
            let window_size = input.read_optional_vint()?;
            let kind = match name.as_str() {
                "query" => {
                    let query = Box::new(Query::read(input, version)?);
                    let score_mode = input.read_enum(RESCORE_MODES.len())?;
                    let rescore_query_weight = input.read_float()?;
                    RescorerKind::Query { query, score_mode, rescore_query_weight, query_weight: input.read_float()? }
                }
                _ => RescorerKind::Script(crate::update::Script::read(input)?),
            };
            rescorers.push(Rescorer { window_size, kind });
        }
        Ok(Some(rescorers))
    }

    fn write_list(rescorers: Option<&[Rescorer]>, out: &mut StreamOut) {
        let Some(rescorers) = rescorers else {
            out.write_bool(false);
            return;
        };
        out.write_bool(true);
        out.write_vint(rescorers.len() as i32);
        for r in rescorers {
            out.write_string(match r.kind {
                RescorerKind::Query { .. } => "query",
                RescorerKind::Script(_) => "script",
            });
            out.write_optional_vint(r.window_size);
            match &r.kind {
                RescorerKind::Query { query, score_mode, rescore_query_weight, query_weight } => {
                    query.write(out);
                    out.write_enum(*score_mode);
                    out.write_float(*rescore_query_weight);
                    out.write_float(*query_weight);
                }
                RescorerKind::Script(s) => s.write(out),
            }
        }
    }
}

/// SearchSourceBuilder.ScriptField: the field's name, its script and
/// whether a failure of the script is ignored
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptField {
    pub name: String,
    pub script: crate::update::Script,
    pub ignore_failure: bool,
}

impl ScriptField {
    /// a flag, then readCollectionAsList(ScriptField::new)
    pub(crate) fn read_list(input: &mut StreamIn<'_>) -> Result<Option<Vec<ScriptField>>> {
        if !input.read_bool()? {
            return Ok(None);
        }
        let n = input.read_vint()?;
        let mut fields = Vec::new();
        for _ in 0..n.max(0) {
            let name = input.read_string()?;
            let script = crate::update::Script::read(input)?;
            fields.push(ScriptField { name, script, ignore_failure: input.read_bool()? });
        }
        Ok(Some(fields))
    }

    pub(crate) fn write_list(fields: Option<&[ScriptField]>, out: &mut StreamOut) {
        let Some(fields) = fields else {
            out.write_bool(false);
            return;
        };
        out.write_bool(true);
        out.write_vint(fields.len() as i32);
        for f in fields {
            out.write_string(&f.name);
            f.script.write(out);
            out.write_bool(f.ignore_failure);
        }
    }
}

/// SortOrder, by its ordinal
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Asc,
    Desc,
}

impl SortOrder {
    fn read(input: &mut StreamIn<'_>) -> Result<SortOrder> {
        Ok(if input.read_enum(2)? == 0 { SortOrder::Asc } else { SortOrder::Desc })
    }

    fn write(self, out: &mut StreamOut) {
        out.write_enum(self as usize);
    }

    /// SortOrder.toString
    pub fn name(self) -> &'static str {
        match self {
            SortOrder::Asc => "asc",
            SortOrder::Desc => "desc",
        }
    }
}

/// SortMode's names, by ordinal
const SORT_MODES: [&str; 5] = ["min", "max", "sum", "avg", "median"];

/// A sort of a search source (a SortBuilder, a named writeable): the sorts
/// by a field (`_doc` and `_shard_doc` among them) and by score. The
/// others (script, geo distance) and nested field sorts are refused.
#[derive(Debug, Clone, PartialEq)]
pub enum SortBuilder {
    /// FieldSortBuilder
    Field {
        field: String,
        /// the missing value (null: the default, `_last`)
        missing: Generic,
        order: Option<SortOrder>,
        /// SortMode's name
        mode: Option<&'static str>,
        unmapped_type: Option<String>,
        numeric_type: Option<String>,
        format: Option<String>,
    },
    /// ScoreSortBuilder
    Score { order: SortOrder },
    /// ScriptSortBuilder: the script, its ScriptSortType (an ordinal of
    /// SCRIPT_SORT_TYPES), the order and the SortMode's name
    Script { script: crate::update::Script, ty: usize, order: SortOrder, mode: Option<&'static str> },
    /// GeoDistanceSortBuilder: the field, the points (lat, lon), the
    /// GeoDistance (PLANE 0, ARC 1), the DistanceUnit's ordinal, the
    /// order, the SortMode's name, the GeoValidationMethod (COERCE 0,
    /// IGNORE_MALFORMED 1, STRICT 2) and ignore_unmapped
    GeoDistance {
        field: String,
        points: Vec<(f64, f64)>,
        distance_type: usize,
        unit: u8,
        order: SortOrder,
        mode: Option<&'static str>,
        validation: usize,
        ignore_unmapped: bool,
    },
}

/// ScriptSortBuilder.ScriptSortType's names, by ordinal
pub const SCRIPT_SORT_TYPES: [&str; 3] = ["string", "number", "version"];
/// DistanceUnit's first names, by ordinal
pub const DISTANCE_UNITS: [&str; 9] = ["in", "yd", "ft", "km", "NM", "mm", "cm", "mi", "m"];

impl SortBuilder {
    /// StreamInput.readNamedWriteable(SortBuilder.class)
    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<SortBuilder> {
        let name = input.read_string()?;
        match name.as_str() {
            "field_sort" => SortBuilder::read_field_sort(input),
            "_score" => Ok(SortBuilder::Score { order: SortOrder::read(input)? }),
            "_script" => {
                let script = crate::update::Script::read(input)?;
                let ty = input.read_enum(SCRIPT_SORT_TYPES.len())?;
                let order = SortOrder::read(input)?;
                let mode = read_sort_mode(input)?;
                if input.read_bool()? {
                    return not_supported("the nested sort of a script sort");
                }
                Ok(SortBuilder::Script { script, ty, order, mode })
            }
            "_geo_distance" => {
                let field = input.read_string()?;
                let points = match input.read_generic()? {
                    Generic::List(items) => items
                        .into_iter()
                        .map(|p| match p {
                            Generic::GeoPoint(lat, lon) => Ok((lat, lon)),
                            other => not_supported(format!("the point {other:?} of a geo distance sort")),
                        })
                        .collect::<Result<Vec<_>>>()?,
                    other => return not_supported(format!("the points {other:?} of a geo distance sort")),
                };
                let distance_type = input.read_vint()?;
                if !(0..2).contains(&distance_type) {
                    return Err(StreamError(format!("Unknown GeoDistance ordinal [{distance_type}]")).into());
                }
                let unit = input.read_byte()?;
                if usize::from(unit) >= DISTANCE_UNITS.len() {
                    return Err(StreamError(format!("No type for distance unit matching [{unit}]")).into());
                }
                let order = SortOrder::read(input)?;
                let mode = read_sort_mode(input)?;
                if input.read_bool()? {
                    return not_supported("the nested sort of a geo distance sort");
                }
                let validation = input.read_vint()?;
                if !(0..3).contains(&validation) {
                    return Err(StreamError(format!("Unknown GeoValidationMethod ordinal [{validation}]")).into());
                }
                let ignore_unmapped = input.read_bool()?;
                Ok(SortBuilder::GeoDistance {
                    field,
                    points,
                    distance_type: distance_type as usize,
                    unit,
                    order,
                    mode,
                    validation: validation as usize,
                    ignore_unmapped,
                })
            }
            other => not_supported(format!("the [{other}] sort of a search source")),
        }
    }

    /// FieldSortBuilder(StreamInput)
    pub(crate) fn read_field_sort(input: &mut StreamIn<'_>) -> Result<SortBuilder> {
        let field = input.read_string()?;
        let missing = input.read_generic()?;
        let order = if input.read_bool()? { Some(SortOrder::read(input)?) } else { None };
        let mode = read_sort_mode(input)?;
        let unmapped_type = input.read_optional_string()?;
        if input.read_bool()? {
            return not_supported("the nested sort of a field sort");
        }
        let numeric_type = input.read_optional_string()?;
        let format = input.read_optional_string()?;
        Ok(SortBuilder::Field { field, missing, order, mode, unmapped_type, numeric_type, format })
    }

    /// StreamOutput.writeNamedWriteable
    pub(crate) fn write(&self, out: &mut StreamOut) {
        match self {
            SortBuilder::Field { .. } => {
                out.write_string("field_sort");
                self.write_unnamed(out);
            }
            SortBuilder::Score { order } => {
                out.write_string("_score");
                order.write(out);
            }
            SortBuilder::Script { .. } => {
                out.write_string("_script");
                self.write_unnamed(out);
            }
            SortBuilder::GeoDistance { .. } => {
                out.write_string("_geo_distance");
                self.write_unnamed(out);
            }
        }
    }

    /// The builder's own writeTo, without its writeable name (as a
    /// collection of FieldSortBuilders writes each)
    pub fn write_unnamed(&self, out: &mut StreamOut) {
        match self {
            SortBuilder::Field { field, missing, order, mode, unmapped_type, numeric_type, format } => {
                out.write_string(field);
                out.write_generic(missing);
                out.write_bool(order.is_some());
                if let Some(o) = order {
                    o.write(out);
                }
                write_sort_mode(*mode, out);
                out.write_optional_string(unmapped_type.as_deref());
                // no nested sort
                out.write_bool(false);
                out.write_optional_string(numeric_type.as_deref());
                out.write_optional_string(format.as_deref());
            }
            SortBuilder::Score { order } => order.write(out),
            SortBuilder::Script { script, ty, order, mode } => {
                script.write(out);
                out.write_enum(*ty);
                order.write(out);
                write_sort_mode(*mode, out);
                // no nested sort
                out.write_bool(false);
            }
            SortBuilder::GeoDistance { field, points, distance_type, unit, order, mode, validation, ignore_unmapped } => {
                out.write_string(field);
                out.write_generic(&Generic::List(points.iter().map(|&(lat, lon)| Generic::GeoPoint(lat, lon)).collect()));
                out.write_vint(*distance_type as i32);
                out.write_byte(*unit);
                order.write(out);
                write_sort_mode(*mode, out);
                // no nested sort
                out.write_bool(false);
                out.write_vint(*validation as i32);
                out.write_bool(*ignore_unmapped);
            }
        }
    }
}

/// readOptionalWriteable(SortMode::readFromStream)
fn read_sort_mode(input: &mut StreamIn<'_>) -> Result<Option<&'static str>> {
    Ok(if input.read_bool()? { Some(SORT_MODES[input.read_enum(SORT_MODES.len())?]) } else { None })
}

/// writeOptionalWriteable of a SortMode
fn write_sort_mode(mode: Option<&'static str>, out: &mut StreamOut) {
    out.write_bool(mode.is_some());
    if let Some(m) = mode {
        out.write_enum(SORT_MODES.iter().position(|x| *x == m).expect("a sort mode"));
    }
}

impl Default for SearchSource {
    fn default() -> SearchSource {
        SearchSource {
            explain: None,
            fetch_source: None,
            docvalue_fields: None,
            stored_fields: None,
            from: -1,
            index_boosts: Vec::new(),
            min_score: None,
            post_filter: None,
            query: None,
            size: -1,
            stats: None,
            terminate_after: 0,
            timeout: None,
            track_scores: false,
            version: None,
            seq_no_primary_term: None,
            track_total_hits_up_to: None,
            fetch_fields: None,
            runtime_mappings: Vec::new(),
            skip_inner_hits: false,
            sorts: Vec::new(),
            aggregations: None,
            highlight: None,
            search_after: None,
            script_fields: None,
            rescorers: None,
            collapse: None,
            suggest: None,
            pit: None,
        }
    }
}

fn source_part<T>(part: &str) -> Result<T> {
    not_supported(format!("the [{part}] section of a search source"))
}

fn embeddings_version() -> TransportVersion {
    TransportVersion::from_name("search_source_embeddings_fields")
}

impl SearchSource {
    /// SearchSourceBuilder(StreamInput), refusing the parts not handled
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SearchSource> {
        let aggregations =
            if input.read_bool()? { Some(crate::aggregations::AggregationTree::read(input, version)?) } else { None };
        let explain = input.read_optional_bool()?;
        let fetch_source = if input.read_bool()? { Some(FetchSource::read(input, version)?) } else { None };
        let docvalue_fields = FieldAndFormat::read_list(input)?;
        let stored_fields = if input.read_bool()? { Some(StoredFields::read(input)?) } else { None };
        let from = input.read_vint()?;
        let highlight = if input.read_bool()? { Some(Highlight::read(input, version)?) } else { None };
        let n = input.read_vint()?;
        let mut index_boosts = Vec::new();
        for _ in 0..n.max(0) {
            let index = input.read_string()?;
            index_boosts.push((index, input.read_float()?));
        }
        let min_score = input.read_optional_float()?;
        let post_filter = if input.read_bool()? { Some(Query::read(input, version)?) } else { None };
        let mut queries = read_queries(input, version)?;
        if queries.len() > 1 {
            return source_part("sub_searches");
        }
        let query = queries.pop();
        let rescorers = Rescorer::read_list(input, version)?;
        let script_fields = ScriptField::read_list(input)?;
        let size = input.read_vint()?;
        let sorts = if input.read_bool()? {
            let n = input.read_vint()?;
            (0..n.max(0)).map(|_| SortBuilder::read(input)).collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        let stats = if input.read_bool()? { Some(read_strings(input)?) } else { None };
        let suggest = if input.read_bool()? { Some(Suggest::read(input)?) } else { None };
        let terminate_after = input.read_vint()?;
        let timeout = TimeValue::read_optional(input)?;
        let track_scores = input.read_bool()?;
        let version_requested = input.read_optional_bool()?;
        let seq_no_primary_term = input.read_optional_bool()?;
        if input.read_vint()? != 0 {
            return source_part("ext");
        }
        if input.read_bool()? {
            return source_part("profile");
        }
        let search_after = if input.read_bool()? {
            let n = input.read_vint()?;
            Some((0..n.max(0)).map(|_| input.read_generic()).collect::<std::result::Result<Vec<_>, _>>()?)
        } else {
            None
        };
        if input.read_bool()? {
            return source_part("slice");
        }
        let collapse = if input.read_bool()? { Some(Collapse::read(input, version)?) } else { None };
        let track_total_hits_up_to = input.read_optional_int()?;
        let fetch_fields = FieldAndFormat::read_list(input)?;
        // PointInTimeBuilder(StreamInput)
        let pit = if input.read_bool()? { Some((input.read_byte_array()?, TimeValue::read_optional(input)?)) } else { None };
        let runtime_mappings = match input.read_generic()? {
            Generic::Map { entries, .. } => entries,
            other => return Err(StreamError(format!("runtime mappings as {other:?}")).into()),
        };
        if input.read_vint()? != 0 {
            return source_part("knn");
        }
        if input.read_bool()? {
            return source_part("rank");
        }
        let skip_inner_hits = input.read_bool()?;
        if version.supports(embeddings_version()) && input.read_vint()? != 0 {
            return source_part("fetch_embeddings");
        }
        Ok(SearchSource {
            explain,
            fetch_source,
            docvalue_fields,
            stored_fields,
            from,
            index_boosts,
            min_score,
            post_filter,
            query,
            size,
            stats,
            terminate_after,
            timeout,
            track_scores,
            version: version_requested,
            seq_no_primary_term,
            track_total_hits_up_to,
            fetch_fields,
            runtime_mappings,
            skip_inner_hits,
            sorts,
            aggregations,
            highlight,
            search_after,
            script_fields,
            rescorers,
            collapse,
            suggest,
            pit,
        })
    }

    /// SearchSourceBuilder.writeTo
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        match &self.aggregations {
            Some(a) => {
                out.write_bool(true);
                a.write(out, version);
            }
            None => out.write_bool(false),
        }
        out.write_optional_bool(self.explain);
        match &self.fetch_source {
            Some(f) => {
                out.write_bool(true);
                f.write(out, version);
            }
            None => out.write_bool(false),
        }
        FieldAndFormat::write_list(self.docvalue_fields.as_deref(), out);
        match &self.stored_fields {
            Some(s) => {
                out.write_bool(true);
                s.write(out);
            }
            None => out.write_bool(false),
        }
        out.write_vint(self.from);
        out.write_bool(self.highlight.is_some());
        if let Some(h) = &self.highlight {
            h.write(out);
        }
        out.write_vint(self.index_boosts.len() as i32);
        for (index, boost) in &self.index_boosts {
            out.write_string(index);
            out.write_float(*boost);
        }
        out.write_optional_float(self.min_score);
        match &self.post_filter {
            Some(q) => {
                out.write_bool(true);
                q.write(out);
            }
            None => out.write_bool(false),
        }
        match &self.query {
            Some(q) => {
                out.write_vint(1);
                q.write(out);
            }
            None => out.write_vint(0),
        }
        Rescorer::write_list(self.rescorers.as_deref(), out);
        ScriptField::write_list(self.script_fields.as_deref(), out);
        out.write_vint(self.size);
        out.write_bool(!self.sorts.is_empty());
        if !self.sorts.is_empty() {
            out.write_vint(self.sorts.len() as i32);
            self.sorts.iter().for_each(|s| s.write(out));
        }
        match &self.stats {
            Some(s) => {
                out.write_bool(true);
                out.write_string_collection(s);
            }
            None => out.write_bool(false),
        }
        out.write_bool(self.suggest.is_some());
        if let Some(s) = &self.suggest {
            s.write(out);
        }
        out.write_vint(self.terminate_after);
        TimeValue::write_optional(self.timeout.as_ref(), out);
        out.write_bool(self.track_scores);
        out.write_optional_bool(self.version);
        out.write_optional_bool(self.seq_no_primary_term);
        // no ext builders, no profile
        out.write_vint(0);
        out.write_bool(false);
        match &self.search_after {
            Some(values) => {
                out.write_bool(true);
                out.write_vint(values.len() as i32);
                values.iter().for_each(|v| out.write_generic(v));
            }
            None => out.write_bool(false),
        }
        // no slice
        out.write_bool(false);
        out.write_bool(self.collapse.is_some());
        if let Some(c) = &self.collapse {
            c.write(out, version);
        }
        out.write_optional_int(self.track_total_hits_up_to);
        FieldAndFormat::write_list(self.fetch_fields.as_deref(), out);
        out.write_bool(self.pit.is_some());
        if let Some((id, keep_alive)) = &self.pit {
            out.write_byte_array(id);
            TimeValue::write_optional(keep_alive.as_ref(), out);
        }
        // writeGenericMap of the runtime mappings (a HashMap)
        out.write_generic(&Generic::Map { linked: false, entries: self.runtime_mappings.clone() });
        // no knn searches, no rank builder
        out.write_vint(0);
        out.write_bool(false);
        out.write_bool(self.skip_inner_hits);
        if version.supports(embeddings_version()) {
            out.write_vint(0);
        }
    }
}

/// A parent task (TaskId): none, or a node id and task id.
pub type ParentTask = Option<(String, i64)>;

pub(crate) fn read_parent_task(input: &mut StreamIn<'_>) -> Result<ParentTask> {
    let node = input.read_string()?;
    if node.is_empty() {
        return Ok(None);
    }
    Ok(Some((node, input.read_long()?)))
}

pub(crate) fn write_parent_task(task: &ParentTask, out: &mut StreamOut) {
    match task {
        Some((node, id)) => {
            out.write_string(node);
            out.write_long(*id);
        }
        None => out.write_string(""),
    }
}

/// The search type's id (SearchType.fromId)
pub const DFS_QUERY_THEN_FETCH: u8 = 0;
pub const QUERY_THEN_FETCH: u8 = 1;

/// A SearchRequest
#[derive(Debug, Clone, PartialEq)]
pub struct SearchRequest {
    pub parent_task: ParentTask,
    pub search_type: u8,
    pub indices: Vec<String>,
    pub routing: Option<String>,
    pub preference: Option<String>,
    pub scroll: Option<TimeValue>,
    pub source: Option<SearchSource>,
    pub indices_options: IndicesOptions,
    pub request_cache: Option<bool>,
    pub batched_reduce_size: i32,
    pub max_concurrent_shard_requests: i32,
    pub pre_filter_shard_size: Option<i32>,
    pub allow_partial_search_results: Option<bool>,
    /// the cluster alias the remote cluster prefixes its indices with,
    /// the start time and whether its reduction is the final one
    pub local_cluster_alias: Option<String>,
    pub absolute_start_millis: i64,
    pub final_reduce: bool,
    pub ccs_minimize_roundtrips: bool,
    pub wait_for_checkpoints: Vec<(String, Vec<i64>)>,
    pub wait_for_checkpoints_timeout: TimeValue,
    pub force_synthetic_source: bool,
    pub project_routing: Option<String>,
    pub routing_from_slice: bool,
}

/// SearchRequest.DEFAULT_ABSOLUTE_START_MILLIS
pub const DEFAULT_ABSOLUTE_START_MILLIS: i64 = -1;

impl SearchRequest {
    /// SearchRequest(StreamInput)
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SearchRequest> {
        let parent_task = read_parent_task(input)?;
        let search_type = input.read_byte()?;
        if search_type > 1 {
            return Err(StreamError(format!("No search type for [{search_type}]")).into());
        }
        let indices = read_strings(input)?;
        let routing = input.read_optional_string()?;
        let preference = input.read_optional_string()?;
        let scroll = TimeValue::read_optional(input)?;
        let source = if input.read_bool()? { Some(SearchSource::read(input, version)?) } else { None };
        let indices_options = IndicesOptions::read(input, version)?;
        let request_cache = input.read_optional_bool()?;
        let batched_reduce_size = input.read_vint()?;
        let max_concurrent_shard_requests = input.read_vint()?;
        let pre_filter_shard_size = input.read_optional_vint()?;
        let allow_partial_search_results = input.read_optional_bool()?;
        let local_cluster_alias = input.read_optional_string()?;
        let (absolute_start_millis, final_reduce) = if local_cluster_alias.is_some() {
            let start = input.read_vlong()?;
            (start, input.read_bool()?)
        } else {
            (DEFAULT_ABSOLUTE_START_MILLIS, true)
        };
        let ccs_minimize_roundtrips = input.read_bool()?;
        if !version.supports(TransportVersion::from_name("re_remove_min_compatible_shard_node")) && input.read_bool()? {
            // Version.readVersion, dropped
            input.read_vint()?;
        }
        let n = input.read_vint()?;
        let mut wait_for_checkpoints = Vec::new();
        for _ in 0..n.max(0) {
            let index = input.read_string()?;
            let m = input.read_vint()?;
            let mut checkpoints = Vec::new();
            for _ in 0..m.max(0) {
                checkpoints.push(input.read_long()?);
            }
            wait_for_checkpoints.push((index, checkpoints));
        }
        let wait_for_checkpoints_timeout = TimeValue::read(input)?;
        let force_synthetic_source = input.read_bool()?;
        let project_routing =
            if version.supports(TransportVersion::from_name("search_project_routing")) { input.read_optional_string()? } else { None };
        let routing_from_slice = if version.supports(TransportVersion::from_name("search_slice_routing_state")) {
            let from_slice = input.read_bool()?;
            if !version.supports(TransportVersion::from_name("slice_routing_state_derived")) {
                // the slice an older peer also sends, derived here
                input.read_optional_string()?;
            }
            from_slice
        } else {
            false
        };
        Ok(SearchRequest {
            parent_task,
            search_type,
            indices,
            routing,
            preference,
            scroll,
            source,
            indices_options,
            request_cache,
            batched_reduce_size,
            max_concurrent_shard_requests,
            pre_filter_shard_size,
            allow_partial_search_results,
            local_cluster_alias,
            absolute_start_millis,
            final_reduce,
            ccs_minimize_roundtrips,
            wait_for_checkpoints,
            wait_for_checkpoints_timeout,
            force_synthetic_source,
            project_routing,
            routing_from_slice,
        })
    }

    /// SearchRequest.writeTo
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        write_parent_task(&self.parent_task, out);
        out.write_byte(self.search_type);
        out.write_string_collection(&self.indices);
        out.write_optional_string(self.routing.as_deref());
        out.write_optional_string(self.preference.as_deref());
        TimeValue::write_optional(self.scroll.as_ref(), out);
        match &self.source {
            Some(s) => {
                out.write_bool(true);
                s.write(out, version);
            }
            None => out.write_bool(false),
        }
        self.indices_options.write(out, version);
        out.write_optional_bool(self.request_cache);
        out.write_vint(self.batched_reduce_size);
        out.write_vint(self.max_concurrent_shard_requests);
        out.write_optional_vint(self.pre_filter_shard_size);
        out.write_optional_bool(self.allow_partial_search_results);
        out.write_optional_string(self.local_cluster_alias.as_deref());
        if self.local_cluster_alias.is_some() {
            out.write_vlong(self.absolute_start_millis);
            out.write_bool(self.final_reduce);
        }
        out.write_bool(self.ccs_minimize_roundtrips);
        if !version.supports(TransportVersion::from_name("re_remove_min_compatible_shard_node")) {
            out.write_bool(false);
        }
        out.write_vint(self.wait_for_checkpoints.len() as i32);
        for (index, checkpoints) in &self.wait_for_checkpoints {
            out.write_string(index);
            out.write_vint(checkpoints.len() as i32);
            for c in checkpoints {
                out.write_long(*c);
            }
        }
        self.wait_for_checkpoints_timeout.write(out);
        out.write_bool(self.force_synthetic_source);
        if version.supports(TransportVersion::from_name("search_project_routing")) {
            out.write_optional_string(self.project_routing.as_deref());
        }
        if version.supports(TransportVersion::from_name("search_slice_routing_state")) {
            out.write_bool(self.routing_from_slice);
            if !version.supports(TransportVersion::from_name("slice_routing_state_derived")) {
                // SliceIndexing.toSearchSlice: the routing when it came
                // from the slice
                out.write_optional_string(if self.routing_from_slice { self.routing.as_deref() } else { None });
            }
        }
    }
}

/// A shard a hit or failure came from (SearchShardTarget).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardTarget {
    pub node_id: Option<String>,
    pub index: String,
    pub index_uuid: String,
    pub shard: i32,
    pub cluster_alias: Option<String>,
}

impl ShardTarget {
    pub fn read(input: &mut StreamIn<'_>) -> Result<ShardTarget> {
        let node_id = if input.read_bool()? { Some(read_text(input)?) } else { None };
        let index = input.read_string()?;
        let index_uuid = input.read_string()?;
        let shard = input.read_vint()?;
        Ok(ShardTarget { node_id, index, index_uuid, shard, cluster_alias: input.read_optional_string()? })
    }

    pub fn write(&self, out: &mut StreamOut) {
        match &self.node_id {
            Some(n) => {
                out.write_bool(true);
                write_text(n, out);
            }
            None => out.write_bool(false),
        }
        out.write_string(&self.index);
        out.write_string(&self.index_uuid);
        out.write_vint(self.shard);
        out.write_optional_string(self.cluster_alias.as_deref());
    }
}

/// StreamOutput.writeText: the UTF-8 length as an int, then the bytes
fn write_text(s: &str, out: &mut StreamOut) {
    out.write_int(s.len() as i32);
    out.write_bytes(s.as_bytes());
}

fn read_text(input: &mut StreamIn<'_>) -> Result<String> {
    let n = input.read_int()?;
    if n < 0 {
        return Err(StreamError(format!("negative text length {n}")).into());
    }
    Ok(String::from_utf8_lossy(input.read_bytes(n as usize)?).into_owned())
}

/// A DocumentField: its name, values and ignored values (lookup fields
/// are not supported).
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentField {
    pub name: String,
    pub values: Vec<Generic>,
    pub ignored_values: Vec<Generic>,
}

impl DocumentField {
    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<DocumentField> {
        let name = input.read_string()?;
        let values = input.read_generics()?;
        let ignored_values = input.read_generics()?;
        if input.read_vint()? != 0 {
            return not_supported("the lookup fields of a hit");
        }
        Ok(DocumentField { name, values, ignored_values })
    }

    pub(crate) fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.name);
        out.write_vint(self.values.len() as i32);
        for v in &self.values {
            out.write_generic(v);
        }
        out.write_vint(self.ignored_values.len() as i32);
        for v in &self.ignored_values {
            out.write_generic(v);
        }
        out.write_vint(0);
    }
}

fn doc_fields_as_list() -> TransportVersion {
    TransportVersion::from_name("doc_fields_as_list")
}

fn read_document_fields(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Vec<DocumentField>> {
    let n = input.read_vint()?;
    let mut fields = Vec::new();
    for _ in 0..n.max(0) {
        if !version.supports(doc_fields_as_list()) {
            // writeMap: the key, then the field
            input.read_string()?;
        }
        fields.push(DocumentField::read(input)?);
    }
    Ok(fields)
}

fn write_document_fields(fields: &[DocumentField], out: &mut StreamOut, version: TransportVersion) {
    out.write_vint(fields.len() as i32);
    for f in fields {
        if !version.supports(doc_fields_as_list()) {
            out.write_string(&f.name);
        }
        f.write(out);
    }
}

/// SearchHit.NO_RANK
pub const NO_RANK: i32 = -1;
/// SequenceNumbers.UNASSIGNED_SEQ_NO and UNASSIGNED_PRIMARY_TERM
pub const UNASSIGNED_SEQ_NO: i64 = -2;
pub const UNASSIGNED_PRIMARY_TERM: i64 = 0;

/// A SearchHit, for score-ordered searches (no sort values, explanation,
/// highlight, nested identity or inner hits).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHit {
    /// NaN when not scored
    pub score: f32,
    pub rank: i32,
    pub id: Option<String>,
    /// -1 when not requested
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
    pub source: Option<Vec<u8>>,
    pub document_fields: Vec<DocumentField>,
    pub meta_fields: Vec<DocumentField>,
    /// the matched queries' names and scores (NaN unscored), in order
    pub matched_queries: Vec<(String, f32)>,
    pub shard: Option<ShardTarget>,
    /// SearchSortValues: the formatted values and the raw ones (both
    /// empty without a sort)
    pub sort_formatted: Vec<crate::search_phases::SortFieldValue>,
    pub sort_raw: Vec<crate::search_phases::SortFieldValue>,
    /// HighlightField: each field's name and fragments (none: null), in
    /// the order of the map that holds them
    pub highlight_fields: Vec<(String, Option<Vec<String>>)>,
    /// the hit's explanation (ExplainPhase)
    pub explanation: Option<Explanation>,
}

/// Lucene's Explanation, as Lucene.writeExplanation writes it: whether it
/// matches, its description, its details, then a match's value
#[derive(Debug, Clone, PartialEq)]
pub struct Explanation {
    pub matched: bool,
    pub description: String,
    pub details: Vec<Explanation>,
    /// a match's value (a no match's is 0f, not written)
    pub value: ExplanationValue,
}

/// An explanation's Number: a Float (0), a Double (1), any other as its
/// long value (2)
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExplanationValue {
    Float(f32),
    Double(f64),
    Long(i64),
}

impl Explanation {
    /// Lucene.readExplanation
    pub fn read(input: &mut StreamIn<'_>) -> Result<Explanation> {
        let matched = input.read_bool()?;
        let description = input.read_string()?;
        let n = input.read_vint()?;
        let details = (0..n.max(0)).map(|_| Explanation::read(input)).collect::<Result<Vec<_>>>()?;
        let value = if matched {
            match input.read_byte()? {
                0 => ExplanationValue::Float(input.read_float()?),
                1 => ExplanationValue::Double(input.read_double()?),
                2 => ExplanationValue::Long(input.read_zlong()?),
                other => return Err(StreamError(format!("Unexpected number type: {other}")).into()),
            }
        } else {
            ExplanationValue::Float(0.0)
        };
        Ok(Explanation { matched, description, details, value })
    }

    /// Lucene.writeExplanation
    pub fn write(&self, out: &mut StreamOut) {
        out.write_bool(self.matched);
        out.write_string(&self.description);
        out.write_vint(self.details.len() as i32);
        self.details.iter().for_each(|d| d.write(out));
        if self.matched {
            match self.value {
                ExplanationValue::Float(v) => {
                    out.write_byte(0);
                    out.write_float(v);
                }
                ExplanationValue::Double(v) => {
                    out.write_byte(1);
                    out.write_double(v);
                }
                ExplanationValue::Long(v) => {
                    out.write_byte(2);
                    out.write_zlong(v);
                }
            }
        }
    }
}

impl SearchHit {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SearchHit> {
        let score = input.read_float()?;
        let rank = input.read_vint()?;
        let id = {
            let n = input.read_int()?;
            if n < 0 {
                None
            } else {
                Some(String::from_utf8_lossy(input.read_bytes(n as usize)?).into_owned())
            }
        };
        if input.read_bool()? {
            return not_supported("the nested identity of a hit");
        }
        let hit_version = input.read_long()?;
        let seq_no = input.read_zlong()?;
        let primary_term = input.read_vlong()?;
        let source = input.read_byte_array()?;
        let source = if source.is_empty() { None } else { Some(source) };
        let explanation = if input.read_bool()? { Some(Explanation::read(input)?) } else { None };
        let document_fields = read_document_fields(input, version)?;
        let meta_fields = read_document_fields(input, version)?;
        let n = input.read_vint()?;
        let mut highlight_fields = Vec::new();
        for _ in 0..n.max(0) {
            let name = input.read_string()?;
            let fragments = if input.read_bool()? {
                let m = input.read_vint()?;
                Some((0..m.max(0)).map(|_| read_text(input)).collect::<Result<Vec<_>>>()?)
            } else {
                None
            };
            highlight_fields.push((name, fragments));
        }
        // SearchSortValues: the formatted and the raw values
        let read_values = |input: &mut StreamIn<'_>| -> Result<Vec<crate::search_phases::SortFieldValue>> {
            let n = input.read_vint()?;
            (0..n.max(0)).map(|_| crate::search_phases::SortFieldValue::read(input)).collect()
        };
        let sort_formatted = read_values(input)?;
        let sort_raw = read_values(input)?;
        let n = input.read_vint()?;
        let mut matched_queries = Vec::new();
        for _ in 0..n.max(0) {
            let name = input.read_string()?;
            matched_queries.push((name, input.read_float()?));
        }
        let shard = if input.read_bool()? { Some(ShardTarget::read(input)?) } else { None };
        if input.read_vint()? != 0 {
            return not_supported("the inner hits of a hit");
        }
        Ok(SearchHit {
            score,
            rank,
            id,
            version: hit_version,
            seq_no,
            primary_term,
            source,
            document_fields,
            meta_fields,
            matched_queries,
            shard,
            sort_formatted,
            sort_raw,
            highlight_fields,
            explanation,
        })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_float(self.score);
        out.write_vint(self.rank);
        match &self.id {
            Some(id) => write_text(id, out),
            None => out.write_int(-1),
        }
        // no nested identity
        out.write_bool(false);
        out.write_long(self.version);
        out.write_zlong(self.seq_no);
        out.write_vlong(self.primary_term);
        out.write_byte_array(self.source.as_deref().unwrap_or_default());
        match &self.explanation {
            Some(e) => {
                out.write_bool(true);
                e.write(out);
            }
            None => out.write_bool(false),
        }
        write_document_fields(&self.document_fields, out, version);
        write_document_fields(&self.meta_fields, out, version);
        out.write_vint(self.highlight_fields.len() as i32);
        for (name, fragments) in &self.highlight_fields {
            out.write_string(name);
            out.write_bool(fragments.is_some());
            if let Some(fragments) = fragments {
                out.write_vint(fragments.len() as i32);
                fragments.iter().for_each(|f| write_text(f, out));
            }
        }
        for values in [&self.sort_formatted, &self.sort_raw] {
            out.write_vint(values.len() as i32);
            values.iter().for_each(|v| v.write(out));
        }
        out.write_vint(self.matched_queries.len() as i32);
        for (name, score) in &self.matched_queries {
            out.write_string(name);
            out.write_float(*score);
        }
        match &self.shard {
            Some(s) => {
                out.write_bool(true);
                s.write(out);
            }
            None => out.write_bool(false),
        }
        // no inner hits
        out.write_vint(0);
    }
}

/// SearchHits without sort fields or collapse: the total hits (value and
/// whether it is a lower bound), the maximum score (NaN for none) and the
/// hits.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchHits {
    pub total: Option<(i64, bool)>,
    pub max_score: f32,
    pub hits: Vec<SearchHit>,
}

impl SearchHits {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SearchHits> {
        let total = if input.read_bool()? {
            let value = input.read_vlong()?;
            // TotalHits.Relation: EQUAL_TO 0, GREATER_THAN_OR_EQUAL_TO 1
            Some((value, input.read_enum(2)? == 1))
        } else {
            None
        };
        let max_score = input.read_float()?;
        let n = input.read_vint()?;
        let hits = (0..n.max(0)).map(|_| SearchHit::read(input, version)).collect::<Result<Vec<_>>>()?;
        if input.read_bool()? {
            return not_supported("the sort fields of search hits");
        }
        if input.read_optional_string()?.is_some() || input.read_bool()? {
            return not_supported("the collapse of search hits");
        }
        Ok(SearchHits { total, max_score, hits })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        match self.total {
            Some((value, lower_bound)) => {
                out.write_bool(true);
                out.write_vlong(value);
                out.write_vint(lower_bound as i32);
            }
            None => out.write_bool(false),
        }
        out.write_float(self.max_score);
        out.write_vint(self.hits.len() as i32);
        for h in &self.hits {
            h.write(out, version);
        }
        // no sort fields, collapse field or collapse values
        out.write_bool(false);
        out.write_bool(false);
        out.write_bool(false);
    }
}

/// A ShardSearchFailure to write: the shard, the reason, the RestStatus
/// name and the cause.
#[derive(Debug, Clone, PartialEq)]
pub struct ShardFailure {
    pub shard: Option<ShardTarget>,
    pub reason: String,
    pub status: String,
    pub cause: crate::exception::WireException,
}

impl ShardFailure {
    fn write(&self, out: &mut StreamOut) {
        match &self.shard {
            Some(s) => {
                out.write_bool(true);
                s.write(out);
            }
            None => out.write_bool(false),
        }
        out.write_string(&self.reason);
        out.write_string(&self.status);
        self.cause.write(out);
    }
}

/// A ShardSearchFailure as read: the shard, the reason, the RestStatus
/// name and the cause read in full.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadShardFailure {
    pub shard: Option<ShardTarget>,
    pub reason: String,
    pub status: String,
    pub cause: Option<crate::exception::FullException>,
}

impl ReadShardFailure {
    /// ShardSearchFailure.readShardSearchFailure
    pub fn read(input: &mut StreamIn<'_>) -> Result<ReadShardFailure> {
        let shard = if input.read_bool()? { Some(ShardTarget::read(input)?) } else { None };
        let reason = input.read_string()?;
        let status = input.read_string()?;
        let cause = crate::exception::read_full_exception(input)?;
        Ok(ReadShardFailure { shard, reason, status, cause })
    }
}

/// One cluster of a response's Clusters (SearchResponse.Cluster), without
/// failures.
#[derive(Debug, Clone, PartialEq)]
pub struct Cluster {
    pub alias: String,
    pub index_expression: String,
    /// Status.toString(): successful, skipped, running, partial, failed
    pub status: String,
    pub total_shards: Option<i32>,
    pub successful_shards: Option<i32>,
    pub skipped_shards: Option<i32>,
    pub failed_shards: Option<i32>,
    pub took_millis: Option<i64>,
    pub timed_out: bool,
    pub skip_unavailable: bool,
    pub origin_cluster_label: Option<String>,
}

/// A response's Clusters: total, successful and skipped, with each
/// cluster's details when there are any.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Clusters {
    pub total: i32,
    pub successful: i32,
    pub skipped: i32,
    pub clusters: Vec<Cluster>,
}

impl Clusters {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Clusters> {
        let total = input.read_vint()?;
        let successful = input.read_vint()?;
        let skipped = input.read_vint()?;
        let n = input.read_vint()?;
        let mut clusters = Vec::new();
        for _ in 0..n.max(0) {
            let alias = input.read_string()?;
            let index_expression = input.read_string()?;
            let status = input.read_string()?;
            let total_shards = input.read_optional_int()?;
            let successful_shards = input.read_optional_int()?;
            let skipped_shards = input.read_optional_int()?;
            let failed_shards = input.read_optional_int()?;
            let took_millis = input.read_optional_long()?;
            let timed_out = input.read_bool()?;
            if input.read_vint()? != 0 {
                return not_supported("the failures of a cluster in a search response");
            }
            let skip_unavailable = input.read_bool()?;
            let origin_cluster_label = if version.supports(origin_label_version()) { input.read_optional_string()? } else { None };
            clusters.push(Cluster {
                alias,
                index_expression,
                status,
                total_shards,
                successful_shards,
                skipped_shards,
                failed_shards,
                took_millis,
                timed_out,
                skip_unavailable,
                origin_cluster_label,
            });
        }
        Ok(Clusters { total, successful, skipped, clusters })
    }

    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_vint(self.total);
        out.write_vint(self.successful);
        out.write_vint(self.skipped);
        out.write_vint(self.clusters.len() as i32);
        for c in &self.clusters {
            out.write_string(&c.alias);
            out.write_string(&c.index_expression);
            out.write_string(&c.status);
            out.write_optional_int(c.total_shards);
            out.write_optional_int(c.successful_shards);
            out.write_optional_int(c.skipped_shards);
            out.write_optional_int(c.failed_shards);
            out.write_optional_long(c.took_millis);
            out.write_bool(c.timed_out);
            out.write_vint(0);
            out.write_bool(c.skip_unavailable);
            if version.supports(origin_label_version()) {
                out.write_optional_string(c.origin_cluster_label.as_deref());
            }
        }
    }
}

fn origin_label_version() -> TransportVersion {
    TransportVersion::from_name("search_response_origin_cluster_label")
}

fn directory_metrics_version() -> TransportVersion {
    TransportVersion::from_name("search_directory_metrics")
}

/// A SearchResponse without aggregations, suggestions or profile results.
/// The shard failures written are the node's own exceptions; those read
/// are the exceptions as read (read_failures).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchResponse {
    pub hits: SearchHits,
    pub timed_out: bool,
    pub terminated_early: Option<bool>,
    pub num_reduce_phases: i32,
    pub total_shards: i32,
    pub successful_shards: i32,
    pub skipped_shards: i32,
    pub shard_failures: Vec<ShardFailure>,
    /// the shard failures of a response read
    pub read_failures: Vec<ReadShardFailure>,
    pub clusters: Clusters,
    pub scroll_id: Option<String>,
    pub took_millis: i64,
}

impl SearchResponse {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<SearchResponse> {
        let hits = SearchHits::read(input, version)?;
        if input.read_bool()? {
            return not_supported("the aggregations of a search response");
        }
        if input.read_bool()? {
            return not_supported("the suggestions of a search response");
        }
        let timed_out = input.read_bool()?;
        let terminated_early = input.read_optional_bool()?;
        if input.read_bool()? {
            return not_supported("the profile results of a search response");
        }
        let num_reduce_phases = input.read_vint()?;
        let total_shards = input.read_vint()?;
        let successful_shards = input.read_vint()?;
        let n = input.read_count()?;
        let read_failures = (0..n).map(|_| ReadShardFailure::read(input)).collect::<Result<Vec<_>>>()?;
        let clusters = Clusters::read(input, version)?;
        let scroll_id = input.read_optional_string()?;
        let took_millis = input.read_vlong()?;
        let skipped_shards = input.read_vint()?;
        if input.read_bool()? {
            return not_supported("the point in time of a search response");
        }
        if version.supports(directory_metrics_version()) && input.read_vint()? != 0 {
            return not_supported("the directory metrics of a search response");
        }
        Ok(SearchResponse {
            hits,
            timed_out,
            terminated_early,
            num_reduce_phases,
            total_shards,
            successful_shards,
            skipped_shards,
            shard_failures: Vec::new(),
            read_failures,
            clusters,
            scroll_id,
            took_millis,
        })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.hits.write(out, version);
        // no aggregations, no suggest
        out.write_bool(false);
        out.write_bool(false);
        out.write_bool(self.timed_out);
        out.write_optional_bool(self.terminated_early);
        // no profile results
        out.write_bool(false);
        out.write_vint(self.num_reduce_phases);
        out.write_vint(self.total_shards);
        out.write_vint(self.successful_shards);
        out.write_vint(self.shard_failures.len() as i32);
        for f in &self.shard_failures {
            f.write(out);
        }
        self.clusters.write(out, version);
        out.write_optional_string(self.scroll_id.as_deref());
        out.write_vlong(self.took_millis);
        out.write_vint(self.skipped_shards);
        // no point in time id
        out.write_bool(false);
        if version.supports(directory_metrics_version()) {
            out.write_vint(0);
        }
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn v9610006() -> TransportVersion {
        TransportVersion::from_id(9610006)
    }

    #[test]
    fn a_source_carries_its_query_and_script_rescorers() {
        let rescorers = vec![
            Rescorer {
                window_size: Some(3),
                kind: RescorerKind::Query {
                    query: Box::new(Query {
                        boost: 2.0,
                        name: Some("r".into()),
                        kind: QueryKind::Term { field: "tag".into(), value: Generic::String("a".into()), case_insensitive: false },
                    }),
                    score_mode: 4,
                    rescore_query_weight: 1.5,
                    query_weight: 0.5,
                },
            },
            Rescorer {
                window_size: None,
                kind: RescorerKind::Script(crate::update::Script {
                    script_type: crate::update::SCRIPT_INLINE,
                    lang: Some("painless".into()),
                    id_or_code: "_score * 2".into(),
                    options: Generic::Map { linked: false, entries: Vec::new() },
                    params: Generic::Map { linked: false, entries: Vec::new() },
                }),
            },
        ];
        let source = SearchSource { rescorers: Some(rescorers), ..Default::default() };
        let mut out = StreamOut::new();
        source.write(&mut out, v9610006());
        let bytes = out.into_bytes();
        let back = SearchSource::read(&mut StreamIn::new(&bytes), v9610006()).unwrap();
        assert_eq!(back, source);
        assert_eq!(RESCORE_MODES[4], "multiply");

        // another rescorer is refused by its name
        let mut out = StreamOut::new();
        Rescorer::write_list(None, &mut out);
        let mut list = StreamOut::new();
        list.write_bool(true);
        list.write_vint(1);
        list.write_string("learning_to_rank");
        let bytes = list.into_bytes();
        let err = Rescorer::read_list(&mut StreamIn::new(&bytes), v9610006()).unwrap_err();
        assert!(format!("{err:?}").contains("the [learning_to_rank] rescorer"), "{err:?}");
        assert_eq!(out.into_bytes(), vec![0]);
    }

    #[test]
    fn a_source_carries_its_point_in_time() {
        for keep_alive in [None, Some(TimeValue { duration: 5, unit: 4 })] {
            let source = SearchSource { pit: Some((b"pit-id".to_vec(), keep_alive)), ..Default::default() };
            let mut out = StreamOut::new();
            source.write(&mut out, v9610006());
            let bytes = out.into_bytes();
            assert_eq!(SearchSource::read(&mut StreamIn::new(&bytes), v9610006()).unwrap(), source);
        }
    }

    #[test]
    fn script_and_geo_distance_sorts_read_and_write_back() {
        let script = crate::update::Script {
            script_type: crate::update::SCRIPT_INLINE,
            lang: Some("painless".into()),
            id_or_code: "doc['n'].value".into(),
            options: Generic::Map { linked: false, entries: Vec::new() },
            params: Generic::Map { linked: false, entries: Vec::new() },
        };
        let sorts = vec![
            SortBuilder::Script { script, ty: 1, order: SortOrder::Desc, mode: Some("max") },
            SortBuilder::GeoDistance {
                field: "p".into(),
                points: vec![(40.0, -70.0), (41.5, -72.25)],
                distance_type: 0,
                unit: 3,
                order: SortOrder::Asc,
                mode: None,
                validation: 2,
                ignore_unmapped: true,
            },
        ];
        let source = SearchSource { sorts, ..Default::default() };
        let mut out = StreamOut::new();
        source.write(&mut out, v9610006());
        let bytes = out.into_bytes();
        let back = SearchSource::read(&mut StreamIn::new(&bytes), v9610006()).unwrap();
        assert_eq!(back, source);
        assert_eq!((SCRIPT_SORT_TYPES[1], DISTANCE_UNITS[3]), ("number", "km"));
    }

    #[test]
    fn completion_suggestions_read_and_write_back() {
        let completion = CompletionSuggestionOptions {
            fuzzy: Some(CompletionFuzzyOptions {
                transpositions: true,
                unicode_aware: false,
                edit_distance: 2,
                min_length: 3,
                prefix_length: 1,
                max_determinized_states: 10000,
            }),
            regex: Some((0xffff, 10000)),
            contexts: Some(br#"{"cat":["x"]}"#.to_vec()),
            skip_duplicates: true,
        };
        let builder = SuggestionBuilder {
            field: "s".into(),
            text: None,
            prefix: Some("ne".into()),
            regex: None,
            analyzer: None,
            size: None,
            shard_size: None,
            options: SuggesterOptions::Completion(completion),
        };
        let bare = SuggestionBuilder {
            options: SuggesterOptions::Completion(CompletionSuggestionOptions {
                fuzzy: None,
                regex: None,
                contexts: None,
                skip_duplicates: false,
            }),
            ..builder.clone()
        };
        let suggest = Suggest { global_text: None, suggestions: vec![("a".into(), builder), ("b".into(), bare)] };
        let source = SearchSource { suggest: Some(suggest), ..Default::default() };
        let mut out = StreamOut::new();
        source.write(&mut out, v9610006());
        let bytes = out.into_bytes();
        assert_eq!(SearchSource::read(&mut StreamIn::new(&bytes), v9610006()).unwrap(), source);

        // a shard's completion options: each with its document and
        // contexts, no hit yet; the suggestion's skip_duplicates last
        let results = vec![SuggestionResult {
            name: "a".into(),
            size: 5,
            entries: vec![SuggestionEntry {
                text: "ne".into(),
                offset: 0,
                length: 2,
                options: vec![SuggestionOption {
                    text: "nemo".into(),
                    highlighted: None,
                    score: 8.0,
                    collate_match: None,
                    freq: 0,
                    doc: 7,
                    contexts: vec![("cat".into(), vec!["y".into()])],
                }],
                cutoff: 0.0,
            }],
            kind: SuggestionKind::Completion { skip_duplicates: true },
        }];
        let mut out = StreamOut::new();
        SuggestionResult::write_all(&results, &mut out);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(SuggestionResult::read_all(&mut input).unwrap(), results);
        assert_eq!(input.remaining(), 0);
    }

    #[test]
    fn phrase_suggestions_read_and_write_back() {
        let phrase = PhraseSuggestionOptions {
            max_errors: 2.0,
            real_word_error_likelihood: 0.95,
            confidence: 0.0,
            gram_size: Some(2),
            model: Some(SmoothingModel::Linear { trigram: 0.5, bigram: 0.3, unigram: 0.2 }),
            force_unigrams: false,
            token_limit: 10,
            pre_tag: Some("<em>".into()),
            post_tag: Some("</em>".into()),
            separator: " ".into(),
            generators: vec![DirectCandidateGenerator {
                field: "t".into(),
                suggest_mode: Some("always".into()),
                min_word_length: Some(2),
                ..Default::default()
            }],
        };
        let builder = |options| SuggestionBuilder {
            field: "t".into(),
            text: Some("rad fax".into()),
            prefix: None,
            regex: None,
            analyzer: None,
            size: Some(3),
            shard_size: None,
            options,
        };
        let suggest = Suggest {
            global_text: None,
            suggestions: vec![
                ("p".into(), builder(SuggesterOptions::Phrase(phrase.clone()))),
                ("q".into(), builder(SuggesterOptions::Phrase(PhraseSuggestionOptions { model: None, generators: Vec::new(), ..phrase }))),
            ],
        };
        let source = SearchSource { suggest: Some(suggest), ..Default::default() };
        let mut out = StreamOut::new();
        source.write(&mut out, v9610006());
        let bytes = out.into_bytes();
        assert_eq!(SearchSource::read(&mut StreamIn::new(&bytes), v9610006()).unwrap(), source);

        // a phrase result: each option's highlighted text, each entry's
        // cutoff score, no doc frequencies and no sort
        let results = vec![SuggestionResult {
            name: "p".into(),
            size: 3,
            entries: vec![SuggestionEntry {
                text: "rad fax".into(),
                offset: 0,
                length: 7,
                options: vec![SuggestionOption {
                    text: "red fox".into(),
                    highlighted: Some("<em>red fox</em>".into()),
                    score: 0.5,
                    collate_match: None,
                    freq: 0,
                    doc: 0,
                    contexts: Vec::new(),
                }],
                cutoff: 4.9e-324,
            }],
            kind: SuggestionKind::Phrase,
        }];
        let mut out = StreamOut::new();
        SuggestionResult::write_all(&results, &mut out);
        let bytes = out.into_bytes();
        let mut input = StreamIn::new(&bytes);
        assert_eq!(SuggestionResult::read_all(&mut input).unwrap(), results);
        assert_eq!(input.remaining(), 0);
    }

    // the body of a search request an Elasticsearch 9.6.0 node sent to a
    // remote cluster for `zz-r:zz-cc1` with a match query
    const MATCH_REQUEST: &str = "1679586d6934484c675130717071435430625a58755967000000000006c7ed0101067a7a2d636331000000010002000000ffffffff0f0000000001056d617463683f8000000003666f6f000362617200003201000000000000010000ffffffff0f000000000000020200000000000000000a0000000000040204050701000002800400000101047a7a2d7299d1f9f2ab340101003c03000000";

    // a bool query of term, exists, ids and range clauses, with
    // track_total_hits, version and seq_no_primary_term
    const BOOL_REQUEST: &str = "1679586d6934484c675130717071435430625a58755967000000000006c8110101067a7a2d636331000000010002000000ffffffff0f000000000104626f6f6c3f8000000001047465726d3f8000000003666f6f15036261720001066578697374733f80000000027a7a01036964733f80000000010131010572616e67653f80000000016e0100000003010000000a010000000001000000ffffffff0f00000000000001010000000000017fffffff00000a0000000000040204050701000002800400000101047a7a2d7290b7faf2ab340101003c03000000";

    // match_all with _source false, docvalue_fields, stored_fields and fields
    const FIELDS_REQUEST: &str = "1679586d6934484c675130717071435430625a58755967000000000006c8360101067a7a2d6363310000000100020100020200000101016e0002010107010003666f6fffffffff0f0000000001096d617463685f616c6c40000000000000ffffffff0f00000000000002020000000000000101016e0002000a0000000000040204050701000002800400000101047a7a2d72d696fbf2ab340101003c03000000";

    // a terms query with _source includes, from and size
    const TERMS_REQUEST: &str = "1679586d6934484c675130717071435430625a58755967000000000006c80c0101067a7a2d6363310000000100020101020201016e000000010000000001057465726d733f8000000003666f6f00010c07021503626172150362617a000001000000000000020200000000000000000a0000000000040204050701000002800400000101047a7a2d72a3b2faf2ab340101003c03000000";

    // the remote cluster's response to MATCH_REQUEST
    const MATCH_RESPONSE: &str = "0102003e582d02023e582d02ffffffff0f000000013100ffffffffffffffff0300137b22666f6f223a22626172222c226e223a357d0000000000000001010000001679586d6934484c675130717071435430625a58755967067a7a2d636331167a3364784a394c545441365f354445633759315834670101047a7a2d72003e244b2bffffffff0f000000013200ffffffffffffffff0300177b22666f6f223a226261722062617a222c226e223a377d0000000000000001010000001679586d6934484c675130717071435430625a58755967067a7a2d636331167a3364784a394c545441365f354445633759315834670101047a7a2d7200000000000000020001020200000000000002000000";

    fn round_trip_request(hex: &str) -> SearchRequest {
        let bytes = unhex(hex);
        let mut input = StreamIn::new(&bytes);
        let request = SearchRequest::read(&mut input, v9610006()).unwrap();
        assert_eq!(input.remaining(), 0);
        let mut out = StreamOut::new();
        request.write(&mut out, v9610006());
        assert_eq!(out.into_bytes(), bytes);
        request
    }

    #[test]
    fn a_match_request_reads_and_writes_back() {
        let r = round_trip_request(MATCH_REQUEST);
        assert_eq!(r.parent_task, Some(("yXmi4HLgQ0qpqCT0bZXuYg".to_string(), 444397)));
        assert_eq!(r.search_type, QUERY_THEN_FETCH);
        assert_eq!(r.indices, ["zz-cc1"]);
        assert_eq!(r.local_cluster_alias.as_deref(), Some("zz-r"));
        assert!(r.final_reduce && r.ccs_minimize_roundtrips);
        assert_eq!(r.batched_reduce_size, 512);
        assert_eq!(r.allow_partial_search_results, Some(true));
        assert_eq!(r.wait_for_checkpoints_timeout.string_rep(), "30s");
        // strictExpandOpenAndForbidClosedIgnoreThrottled
        let o = r.indices_options;
        assert!(o.allow_no_indices && o.match_open && !o.allow_closed_indices && o.ignore_throttled && o.allow_selectors);
        assert!(!o.ignore_unavailable && !o.match_closed && !o.include_hidden);
        let source = r.source.unwrap();
        assert_eq!((source.from, source.size), (-1, -1));
        let query = source.query.unwrap();
        match query.kind {
            QueryKind::Match(m) => {
                assert_eq!(m.field, "foo");
                assert_eq!(m.value, Generic::String("bar".into()));
                assert_eq!((m.operator, m.max_expansions, m.fuzzy_transpositions), (0, 50, true));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn bool_terms_and_fields_requests_read_and_write_back() {
        let r = round_trip_request(BOOL_REQUEST);
        let source = r.source.unwrap();
        assert_eq!(source.track_total_hits_up_to, Some(i32::MAX));
        assert_eq!((source.version, source.seq_no_primary_term), (Some(true), Some(true)));
        let QueryKind::Bool(b) = source.query.unwrap().kind else { panic!() };
        assert_eq!(b.must[0].kind, QueryKind::Term { field: "foo".into(), value: Generic::BytesRef(b"bar".to_vec()), case_insensitive: false });
        let QueryKind::Range(range) = &b.filter[0].kind else { panic!() };
        assert_eq!((&range.from, &range.to, range.include_lower, range.include_upper), (&Generic::Int(3), &Generic::Int(10), true, false));
        assert_eq!(b.must_not[0].kind, QueryKind::Exists { field: "zz".into() });
        assert_eq!(b.should[0].kind, QueryKind::Ids { ids: vec!["1".into()] });

        let r = round_trip_request(FIELDS_REQUEST);
        let source = r.source.unwrap();
        assert!(!source.fetch_source.unwrap().fetch_source);
        assert_eq!(source.stored_fields, Some(StoredFields { fetch_fields: true, field_names: vec!["foo".into()] }));
        assert_eq!(source.fetch_fields.unwrap()[0].field, "n");
        assert_eq!(source.query.unwrap().boost, 2.0);

        let r = round_trip_request(TERMS_REQUEST);
        let source = r.source.unwrap();
        assert_eq!((source.from, source.size), (1, 1));
        assert_eq!(source.fetch_source.unwrap().includes, ["n"]);
        assert_eq!(
            source.query.unwrap().kind,
            QueryKind::Terms { field: "foo".into(), values: vec![Generic::BytesRef(b"bar".to_vec()), Generic::BytesRef(b"baz".to_vec())] }
        );
    }

    #[test]
    fn a_response_reads_and_writes_back() {
        let bytes = unhex(MATCH_RESPONSE);
        let mut input = StreamIn::new(&bytes);
        let response = SearchResponse::read(&mut input, v9610006()).unwrap();
        assert_eq!(input.remaining(), 0);
        assert_eq!(response.hits.total, Some((2, false)));
        assert_eq!(response.hits.hits.len(), 2);
        let hit = &response.hits.hits[0];
        assert_eq!(hit.id.as_deref(), Some("1"));
        assert_eq!(hit.source.as_deref(), Some(&br#"{"foo":"bar","n":5}"#[..]));
        assert_eq!((hit.version, hit.seq_no, hit.primary_term, hit.rank), (-1, UNASSIGNED_SEQ_NO, UNASSIGNED_PRIMARY_TERM, NO_RANK));
        let shard = hit.shard.as_ref().unwrap();
        assert_eq!((shard.index.as_str(), shard.shard, shard.cluster_alias.as_deref()), ("zz-cc1", 1, Some("zz-r")));
        assert_eq!((response.num_reduce_phases, response.total_shards, response.successful_shards), (1, 2, 2));
        assert_eq!(response.clusters, Clusters::default());
        let mut out = StreamOut::new();
        response.write(&mut out, v9610006());
        assert_eq!(out.into_bytes(), bytes);
    }

    #[test]
    fn unsupported_parts_fail_explicitly() {
        // the match request with its query renamed to an unknown one
        let mut bytes = unhex(MATCH_REQUEST);
        let at = bytes.windows(6).position(|w| w == b"\x05match").unwrap();
        bytes[at + 1..at + 6].copy_from_slice(b"fuzzy");
        let e = SearchRequest::read(&mut StreamIn::new(&bytes), v9610006()).unwrap_err();
        assert_eq!(e.to_string(), "the [fuzzy] query over the transport protocol is not supported yet");
    }
}
