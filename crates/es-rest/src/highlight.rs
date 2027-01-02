// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (the subfields' analyzers and value fetchers)
//   search/fetch/subphase/highlight/AbstractHighlighterBuilder.java,
//   HighlightBuilder.java, SearchHighlightContext.java, HighlightPhase.java,
//   DefaultHighlighter.java, HighlightUtils.java, HighlightField.java,
//   PlainHighlighter.java, CustomQueryScorer.java,
//   FastVectorHighlighter.java, SourceSimpleFragmentsBuilder.java,
//   SourceScoreOrderFragmentsBuilder.java, SimpleFragmentsBuilder.java,
//   FragmentBuilderHelper.java;
//   lucene/search/vectorhighlight/CustomFieldQuery.java;
//   common/util/set/Sets.java (newHashSetWithExpectedSize);
//   lucene/search/uhighlight/CustomUnifiedHighlighter.java,
//   CustomFieldHighlighter.java, CustomPassageFormatter.java,
//   BoundedBreakIteratorScanner.java, LimitedOffsetsEnum.java,
//   QueryMaxAnalyzedOffset.java; search/SearchHit.java (`highlight`);
//   index/query/SearchExecutionContext.java (getIndexAnalyzer: a masked
//   field's index analyzer, Lucene.KEYWORD_ANALYZER for one without)
//
// The search request's `highlight` section and the fetch phase's unified
// highlighter: the section parsed as its ObjectParsers parse it, the
// options merged (a field's over the section's over the defaults) when a
// shard builds its context, then for each hit and each field the field's
// values joined by U+0000, analyzed into a one-document MemoryIndex beside
// the segment, the query's matches in that field (weight matches mode)
// grouped into passages, the best ones formatted with the tags. When
// weight matches are off (the index setting, require_field_match false, a
// knn or nested query in the highlighted query) the offsets come from
// Lucene's term extraction mode instead (core_codec_lucene::uh_terms),
// with CustomUnifiedHighlighter's hooks for Elasticsearch's own queries
// (preSpanQueryRewrite, the visits of its query classes).
//
// The plain highlighter runs Lucene's Highlighter over each value
// (core_codec_lucene::plain_highlight); the fvh highlighter Lucene's
// FastVectorHighlighter over the hit's term vectors
// (core_codec_lucene::vector_highlight), with CustomFieldQuery's flatten
// cases here.
//
// Not served (explicit errors): stored fields as the value source; break
// iterators of a locale other than the root one; the plain and fvh
// highlighters over a query holding a knn search.
//
// JVM artifacts not carried over: the per-request cache of highlighters
// and the lazily loaded field values (computed per hit here); the
// LinkedHashMap of field context builders.

use core_codec_lucene::break_iterator::{BreakIterator, CustomSeparatorBreakIterator, SplittingBreakIterator};
use core_codec_lucene::indexing_chain::InvertToken;
use core_codec_lucene::java_hash::{hash_map_order, JavaHashSet};
use core_codec_lucene::matches::{self, MemoryField, SegmentDocsCache};
use core_codec_lucene::memory_index::{memory_term_vector, MemoryValue};
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::stored_fields::StoredValue;
use core_codec_lucene::search::{CustomQuery, Query};
use core_codec_lucene::spans::{SpanCustom, SpanQuery};
use core_codec_lucene::uh_terms::{self as uh, QueryVisitor, TermModeHooks};
use core_codec_lucene::multi_term::TermSelector;
use core_codec_lucene::vector_highlight::{self as vh, FlatSet, Flattener};
use core_codec_lucene::uhighlight::{
    highlight_offsets, multi_value_tokens, offsets_of_matches, OffsetMatch, AnalyzedValue, HighlightToken, Passage, PassageScorer,
    MULTIVAL_SEP_CHAR,
};
use core_analysis_lucene::Analyzer;
use es_data::json::{string, JVal, Node as JNode};
use es_data::mapping::{FieldMapping, LeafKind, Mapping};
use es_index::errors::EsException;
use serde_json::Value as Json;

use crate::aliases::{unknown_field, xcp};
use crate::dsl;
use crate::fetch_fields::{FieldFetcher, Fetched, HitData};
use crate::update::Value;

/// HighlightBuilder's defaults (defaultOptions)
pub(crate) const DEFAULT_PRE_TAGS: &[&str] = &["<em>"];
pub(crate) const DEFAULT_POST_TAGS: &[&str] = &["</em>"];
pub(crate) const DEFAULT_STYLED_PRE_TAGS: &[&str] = &[
    "<em class=\"hlt1\">",
    "<em class=\"hlt2\">",
    "<em class=\"hlt3\">",
    "<em class=\"hlt4\">",
    "<em class=\"hlt5\">",
    "<em class=\"hlt6\">",
    "<em class=\"hlt7\">",
    "<em class=\"hlt8\">",
    "<em class=\"hlt9\">",
    "<em class=\"hlt10\">",
];
pub(crate) const DEFAULT_STYLED_POST_TAGS: &[&str] = &["</em>"];
const DEFAULT_FRAGMENT_CHAR_SIZE: i32 = 100;
const DEFAULT_NUMBER_OF_FRAGMENTS: i32 = 5;
const DEFAULT_NO_MATCH_SIZE: i32 = 0;
/// SimpleBoundaryScanner.DEFAULT_MAX_SCAN, DEFAULT_BOUNDARY_CHARS
const DEFAULT_MAX_SCAN: i32 = 20;
const DEFAULT_BOUNDARY_CHARS: &[u16] = &[b'.' as u16, b',' as u16, b'!' as u16, b'?' as u16, b' ' as u16, b'\t' as u16, b'\n' as u16];
/// HighlightBuilder.DEFAULT_PHRASE_LIMIT
const DEFAULT_PHRASE_LIMIT: i32 = 256;
/// FastVectorHighlighter.SETTING_TV_HIGHLIGHT_MULTI_VALUE
/// (search.highlight.term_vector_multi_value), at its default
const TERM_VECTOR_MULTI_VALUE: bool = true;

/// HighlightUtils.PARAGRAPH_SEPARATOR
const PARAGRAPH_SEPARATOR: u16 = 0x2029;

/// The fields AbstractHighlighterBuilder.setupParser declares on the
/// current REST API (`force_source` is declared for version 8's only).
const COMMON_FIELDS: &[&str] = &[
    "pre_tags",
    "post_tags",
    "order",
    "highlight_filter",
    "fragment_size",
    "number_of_fragments",
    "encoder",
    "tags_schema",
    "require_field_match",
    "boundary_scanner",
    "boundary_max_scan",
    "boundary_chars",
    "boundary_scanner_locale",
    "type",
    "fragmenter",
    "no_match_size",
    "phrase_limit",
    "max_analyzed_offset",
    "options",
    "highlight_query",
];

/// HighlightBuilder.BoundaryScannerType
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BoundaryScanner {
    Chars,
    Word,
    Sentence,
}

/// The options of AbstractHighlighterBuilder, each unset until given.
/// The ones only the plain and fvh highlighters read are kept as given.
#[derive(Clone, Debug, Default)]
pub(crate) struct Options {
    pre_tags: Option<Vec<String>>,
    post_tags: Option<Vec<String>>,
    score_ordered: Option<bool>,
    fragment_size: Option<i32>,
    number_of_fragments: Option<i32>,
    encoder: Option<String>,
    require_field_match: Option<bool>,
    boundary_scanner: Option<BoundaryScanner>,
    boundary_scanner_locale: Option<String>,
    highlighter_type: Option<String>,
    fragmenter: Option<String>,
    no_match_size: Option<i32>,
    max_analyzed_offset: Option<i32>,
    boundary_chars: Option<Vec<u16>>,
    boundary_max_scan: Option<i32>,
    phrase_limit: Option<i32>,
    /// the highlight_query as given (built against each index's mapping)
    highlight_query: Option<Json>,
}

/// HighlightBuilder.Field
#[derive(Clone, Debug)]
pub(crate) struct FieldRequest {
    name: String,
    fragment_offset: Option<i32>,
    matched_fields: Option<Vec<String>>,
    options: Options,
}

/// HighlightBuilder: the section's options and its fields.
#[derive(Clone, Debug)]
pub(crate) struct HighlightRequest {
    options: Options,
    fields: Vec<FieldRequest>,
}

impl HighlightRequest {
    /// The fields and field patterns the section highlights, and their
    /// matched fields.
    pub(crate) fn field_patterns(&self) -> Vec<&str> {
        self.fields
            .iter()
            .flat_map(|f| std::iter::once(f.name.as_str()).chain(f.matched_fields.iter().flatten().map(String::as_str)))
            .collect()
    }
}

/// A failure of the parse, where the parser stood.
struct Fail {
    loc: (usize, usize),
    e: EsException,
}

fn at(v: &JNode) -> (usize, usize) {
    (v.line, v.column)
}

/// ObjectParser.ValueType of each declared field: whether it takes a
/// value of this token.
fn supports(name: &str, v: &JVal) -> bool {
    match name {
        "pre_tags" | "post_tags" | "matched_fields" => matches!(v, JVal::Arr(_) | JVal::Str(_)),
        "order" | "encoder" | "tags_schema" | "boundary_scanner" | "boundary_chars" | "boundary_scanner_locale" | "type"
        | "fragmenter" => matches!(v, JVal::Str(_)),
        "highlight_filter" | "require_field_match" => matches!(v, JVal::Bool(_) | JVal::Str(_)),
        "fragment_size" | "number_of_fragments" | "boundary_max_scan" | "no_match_size" | "phrase_limit"
        | "max_analyzed_offset" | "fragment_offset" => matches!(v, JVal::Num { .. } | JVal::Str(_)),
        "options" | "highlight_query" => matches!(v, JVal::Obj(_)),
        "fields" => matches!(v, JVal::Obj(_) | JVal::Arr(_)),
        _ => false,
    }
}

/// declareStringArray: one value or an array of values, each as text.
fn string_array(v: &JNode) -> Result<Vec<String>, Fail> {
    let items: Vec<&JNode> = match &v.val {
        JVal::Arr(items) => items.iter().collect(),
        _ => vec![v],
    };
    items
        .into_iter()
        .map(|item| match &item.val {
            JVal::Str(_) | JVal::Num { .. } | JVal::Bool(_) => Ok(item.val.text().unwrap_or_default()),
            other => Err(Fail {
                loc: at(item),
                e: EsException::java("illegal_state_exception", format!("expected value but got [{}]", other.token_name())),
            }),
        })
        .collect()
}

fn int(v: &JNode) -> Result<i32, Fail> {
    crate::documents::int_value(v).map_err(|e| Fail { loc: at(v), e })
}

fn boolean(v: &JNode) -> Result<bool, Fail> {
    crate::documents::bool_value(&v.val).map_err(|e| Fail { loc: at(v), e })
}

fn text(v: &JNode) -> String {
    v.val.text().unwrap_or_default()
}

/// One declared field of AbstractHighlighterBuilder.setupParser, applied
/// to `o` as its setter applies it.
fn set_common(o: &mut Options, name: &str, v: &JNode) -> Result<(), Fail> {
    let iae = |v: &JNode, reason: String| Fail { loc: at(v), e: EsException::illegal_argument(reason) };
    match name {
        "pre_tags" => o.pre_tags = Some(string_array(v)?),
        "post_tags" => o.post_tags = Some(string_array(v)?),
        // Order.fromString: "score" in any case, anything else NONE
        "order" => o.score_ordered = Some(text(v).to_uppercase() == "SCORE"),
        "highlight_filter" => {
            boolean(v)?;
        }
        "fragment_size" => o.fragment_size = Some(int(v)?),
        "number_of_fragments" => {
            let n = int(v)?;
            if n < 0 {
                return Err(iae(v, "[number_of_fragments] must not be negative".into()));
            }
            o.number_of_fragments = Some(n);
        }
        "encoder" => o.encoder = Some(text(v)),
        "tags_schema" => match text(v).as_str() {
            "default" => {
                o.pre_tags = Some(DEFAULT_PRE_TAGS.iter().map(|s| s.to_string()).collect());
                o.post_tags = Some(DEFAULT_POST_TAGS.iter().map(|s| s.to_string()).collect());
            }
            "styled" => {
                o.pre_tags = Some(DEFAULT_STYLED_PRE_TAGS.iter().map(|s| s.to_string()).collect());
                o.post_tags = Some(DEFAULT_STYLED_POST_TAGS.iter().map(|s| s.to_string()).collect());
            }
            other => return Err(iae(v, format!("Unknown tag schema [{other}]"))),
        },
        "require_field_match" => o.require_field_match = Some(boolean(v)?),
        // BoundaryScannerType.fromString: valueOf of the upper-cased name
        "boundary_scanner" => {
            let name = text(v).to_uppercase();
            o.boundary_scanner = Some(match name.as_str() {
                "CHARS" => BoundaryScanner::Chars,
                "WORD" => BoundaryScanner::Word,
                "SENTENCE" => BoundaryScanner::Sentence,
                _ => {
                    return Err(iae(
                        v,
                        format!("No enum constant org.elasticsearch.search.fetch.subphase.highlight.HighlightBuilder.BoundaryScannerType.{name}"),
                    ))
                }
            });
        }
        "boundary_max_scan" => o.boundary_max_scan = Some(int(v)?),
        "phrase_limit" => o.phrase_limit = Some(int(v)?),
        // String.toCharArray
        "boundary_chars" => o.boundary_chars = Some(text(v).encode_utf16().collect()),
        "fragmenter" => o.fragmenter = Some(text(v)),
        "boundary_scanner_locale" => o.boundary_scanner_locale = Some(text(v)),
        "type" => o.highlighter_type = Some(text(v)),
        "no_match_size" => o.no_match_size = Some(int(v)?),
        "max_analyzed_offset" => {
            let n = int(v)?;
            if n < -1 || n == 0 {
                return Err(iae(v, "[max_analyzed_offset] must be a positive integer, or -1".into()));
            }
            o.max_analyzed_offset = Some(n);
        }
        "options" => {}
        "highlight_query" => o.highlight_query = Some(crate::admin::to_value(v)),
        other => unreachable!("an undeclared field [{other}]"),
    }
    Ok(())
}

/// The ObjectParser loop over `node` with the declared fields, `extra`
/// handling the ones beyond the common fields; then setupParser's checks
/// of the tags.
fn parse_object(
    node: &JNode,
    parser: &str,
    declared: &[&str],
    options: &mut Options,
    extra: &mut dyn FnMut(&str, &JNode, &mut Options) -> Result<(), Fail>,
) -> Result<(), Fail> {
    let JVal::Obj(fields) = &node.val else {
        let reason = format!("[{parser}] Expected START_OBJECT but was: {}", node.val.token_name());
        return Err(Fail { loc: at(node), e: xcp(at(node), reason) });
    };
    for (name, v) in fields {
        // FORCE_SOURCE_FIELD: all deprecated, matched on REST API version 8
        // alone, a boolean ignored; the match warns at the value, before
        // the value's type is checked
        if name == "force_source" && crate::media_type::is_rest_api_v8() {
            let (line, column) = at(v);
            es_data::header_warning::add_warning(&format!(
                "[{parser}][{line}:{column}] Deprecated field [force_source] used, this field is unused and will be removed entirely"
            ));
            if !matches!(v.val, JVal::Bool(_) | JVal::Str(_)) {
                let reason = format!("[{parser}] {name} doesn't support values of type: {}", v.val.token_name());
                return Err(Fail { loc: at(v), e: xcp(at(v), reason) });
            }
            if let Err(Fail { loc, e }) = boolean(v) {
                return Err(Fail { loc, e: xcp(loc, format!("[{parser}] failed to parse field [{name}]")).with_cause(e) });
            }
            continue;
        }
        if !declared.contains(&name.as_str()) {
            // reported at the name; the parser stands on the value
            let key = v.key.unwrap_or(at(v));
            return Err(Fail { loc: at(v), e: xcp(key, unknown_field(parser, name, declared)) });
        }
        if !supports(name, &v.val) {
            let reason = format!("[{parser}] {name} doesn't support values of type: {}", v.val.token_name());
            return Err(Fail { loc: at(v), e: xcp(at(v), reason) });
        }
        let parsed = if COMMON_FIELDS.contains(&name.as_str()) { set_common(options, name, v) } else { extra(name, v, options) };
        if let Err(Fail { loc, e }) = parsed {
            return Err(Fail { loc, e: xcp(loc, format!("[{parser}] failed to parse field [{name}]")).with_cause(e) });
        }
    }
    // the parser stands on the object's end
    let parsing = |reason: &str| Fail { loc: node.end, e: EsException::parsing(node.end.0, node.end.1, reason) };
    match (&options.pre_tags, &options.post_tags) {
        (Some(_), None) => Err(parsing("pre_tags are set but post_tags are not set")),
        (Some(pre), Some(post)) if pre.is_empty() || post.is_empty() => Err(parsing("pre_tags or post_tags must not be empty")),
        _ => Ok(()),
    }
}

/// HighlightBuilder.Field.PARSER for the entry `name`.
fn parse_field(name: &str, node: &JNode) -> Result<FieldRequest, Fail> {
    let mut declared: Vec<&str> = vec!["fragment_offset", "matched_fields"];
    declared.extend_from_slice(COMMON_FIELDS);
    let mut matched_fields = None;
    let mut fragment_offset = None;
    let mut options = Options::default();
    let mut extra = |k: &str, v: &JNode, _: &mut Options| -> Result<(), Fail> {
        match k {
            "fragment_offset" => fragment_offset = Some(int(v)?),
            "matched_fields" => matched_fields = Some(string_array(v)?),
            other => unreachable!("an undeclared field [{other}]"),
        }
        Ok(())
    };
    parse_object(node, "highlight_field", &declared, &mut options, &mut extra)?;
    Ok(FieldRequest { name: name.to_string(), fragment_offset, matched_fields, options })
}

/// ObjectParser.declareNamedObjects for `fields`: an object of named
/// entries, or an array of one-entry objects (useExplicitFieldOrder).
fn parse_fields(v: &JNode) -> Result<Vec<FieldRequest>, Fail> {
    let named = |name: &str, entry: &JNode| -> Result<FieldRequest, Fail> {
        parse_field(name, entry).map_err(|Fail { loc, e }| Fail {
            loc,
            e: xcp(loc, format!("[fields] failed to parse field [{name}]")).with_cause(e),
        })
    };
    let shape = |loc: (usize, usize)| Fail {
        loc,
        e: xcp(
            loc,
            "[fields] can be a single object with any number of fields or an array where each entry is an object with a single field",
        ),
    };
    match &v.val {
        JVal::Obj(entries) => entries.iter().map(|(name, entry)| named(name, entry)).collect(),
        JVal::Arr(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let JVal::Obj(entries) = &item.val else {
                    return Err(shape(at(item)));
                };
                match entries.as_slice() {
                    [] => return Err(shape(item.end)),
                    [(name, entry)] => out.push(named(name, entry)?),
                    [_, (_, second), ..] => return Err(shape(second.key.unwrap_or(at(second)))),
                }
            }
            Ok(out)
        }
        _ => unreachable!("checked"),
    }
}

/// HighlightBuilder.fromXContent of the search body's `highlight` value
/// (an object: SearchSourceBuilder checked the token).
pub(crate) fn parse(node: &JNode) -> Result<HighlightRequest, EsException> {
    let mut declared: Vec<&str> = vec!["fields"];
    declared.extend_from_slice(COMMON_FIELDS);
    let mut fields = Vec::new();
    let mut options = Options::default();
    let mut extra = |k: &str, v: &JNode, _: &mut Options| -> Result<(), Fail> {
        match k {
            "fields" => fields.extend(parse_fields(v)?),
            other => unreachable!("an undeclared field [{other}]"),
        }
        Ok(())
    };
    parse_object(node, "highlight", &declared, &mut options, &mut extra).map_err(|f| f.e)?;
    Ok(HighlightRequest { options, fields })
}

/// SearchHighlightContext.FieldOptions after the merges, as the unified
/// highlighter reads them.
#[derive(Clone, Debug)]
pub(crate) struct FieldOptions {
    pre_tag: String,
    post_tag: String,
    /// every tag (the fvh highlighter's, by the phrase's number)
    pre_tags: Vec<String>,
    post_tags: Vec<String>,
    score_ordered: bool,
    fragment_size: i32,
    number_of_fragments: i32,
    html_encoder: bool,
    require_field_match: bool,
    boundary_scanner: Option<BoundaryScanner>,
    boundary_scanner_locale: Option<String>,
    highlighter_type: Option<String>,
    fragmenter: Option<String>,
    no_match_size: i32,
    max_analyzed_offset: Option<i32>,
    matched_fields: Option<Vec<String>>,
    /// -1: the frag list builder's default margin
    fragment_offset: i32,
    boundary_chars: Vec<u16>,
    boundary_max_scan: i32,
    phrase_limit: i32,
    highlight_query: Option<Query>,
}

/// SearchHighlightContext: each field pattern with its options, and the
/// index settings the highlighter reads.
#[derive(Clone, Debug)]
pub(crate) struct HighlightContext {
    fields: Vec<(String, FieldOptions)>,
    max_analyzed_offset: i32,
    weight_matches: bool,
}

/// HighlightBuilder.build on a shard: each field's options over the
/// section's over the defaults, the highlight queries built, the number
/// of fragments checked against index.highlight.max_number_of_fragments.
pub(crate) fn build(req: &HighlightRequest, types: &dsl::FieldTypes, limits: &dsl::QueryLimits) -> Result<HighlightContext, EsException> {
    let query = |q: &Option<Json>| -> Result<Option<Query>, EsException> {
        match q {
            // HighlightBuilder.build calls QueryBuilder.toQuery itself: a
            // failure is not wrapped as SearchExecutionContext.toQuery
            // wraps it
            Some(v) => {
                dsl::parse_query(v, types).map(Some).map_err(|e| crate::action::dsl_exception(e.without_to_query_wrapping()))
            }
            None => Ok(None),
        }
    };
    let global_query = query(&req.options.highlight_query)?;
    let mut fields = Vec::with_capacity(req.fields.len());
    for f in &req.fields {
        let (o, g) = (&f.options, &req.options);
        let pre_tags = o.pre_tags.as_ref().or(g.pre_tags.as_ref());
        let post_tags = o.post_tags.as_ref().or(g.post_tags.as_ref());
        let options = FieldOptions {
            pre_tag: pre_tags.map_or(DEFAULT_PRE_TAGS[0].to_string(), |t| t[0].clone()),
            post_tag: post_tags.map_or(DEFAULT_POST_TAGS[0].to_string(), |t| t[0].clone()),
            pre_tags: pre_tags.cloned().unwrap_or_else(|| DEFAULT_PRE_TAGS.iter().map(|s| s.to_string()).collect()),
            post_tags: post_tags.cloned().unwrap_or_else(|| DEFAULT_POST_TAGS.iter().map(|s| s.to_string()).collect()),
            score_ordered: o.score_ordered.or(g.score_ordered).unwrap_or(false),
            fragment_size: o.fragment_size.or(g.fragment_size).unwrap_or(DEFAULT_FRAGMENT_CHAR_SIZE),
            number_of_fragments: o.number_of_fragments.or(g.number_of_fragments).unwrap_or(DEFAULT_NUMBER_OF_FRAGMENTS),
            html_encoder: o.encoder.as_ref().or(g.encoder.as_ref()).is_some_and(|e| e == "html"),
            require_field_match: o.require_field_match.or(g.require_field_match).unwrap_or(true),
            boundary_scanner: o.boundary_scanner.or(g.boundary_scanner),
            boundary_scanner_locale: o.boundary_scanner_locale.clone().or(g.boundary_scanner_locale.clone()),
            highlighter_type: o.highlighter_type.clone().or(g.highlighter_type.clone()),
            fragmenter: o.fragmenter.clone().or(g.fragmenter.clone()),
            no_match_size: o.no_match_size.or(g.no_match_size).unwrap_or(DEFAULT_NO_MATCH_SIZE),
            max_analyzed_offset: o.max_analyzed_offset.or(g.max_analyzed_offset),
            matched_fields: f.matched_fields.clone(),
            fragment_offset: f.fragment_offset.unwrap_or(-1),
            boundary_chars: o.boundary_chars.clone().or(g.boundary_chars.clone()).unwrap_or_else(|| DEFAULT_BOUNDARY_CHARS.to_vec()),
            boundary_max_scan: o.boundary_max_scan.or(g.boundary_max_scan).unwrap_or(DEFAULT_MAX_SCAN),
            phrase_limit: o.phrase_limit.or(g.phrase_limit).unwrap_or(DEFAULT_PHRASE_LIMIT),
            highlight_query: match &o.highlight_query {
                Some(_) => query(&o.highlight_query)?,
                None => global_query.clone(),
            },
        };
        // validateNumberOfFragments
        if options.number_of_fragments > limits.highlight_max_fragments {
            return Err(EsException::illegal_argument(format!(
                "The number of fragments requested for highlighting field [{}] is [{}] but the maximum allowed is [{}]. \
                 This maximum can be set by changing the [index.highlight.max_number_of_fragments] index level setting.",
                f.name, options.number_of_fragments, limits.highlight_max_fragments
            )));
        }
        fields.push((f.name.clone(), options));
    }
    Ok(HighlightContext {
        fields,
        max_analyzed_offset: limits.highlight_max_analyzed_offset,
        weight_matches: limits.highlight_weight_matches,
    })
}

/// The query the highlighters read: the request's parsed query.
#[derive(Clone, Debug)]
pub(crate) enum HighlightQuery {
    Query(Query),
    /// a query holding a knn search (CustomUnifiedHighlighter's
    /// weightMatchesUnsupported), its knn parts as KnnScoreDocQuery leaves
    Knn(Query),
}

/// Where the unified highlighter reads offsets from
/// (DefaultHighlighter.getOffsetSource). The matches are the same from
/// each: the field's value re-analyzed gives the tokens the index holds,
/// so they are always found over the one-document MemoryIndex; the source
/// decides whether the index.highlight.max_analyzed_offset check applies
/// (CustomUnifiedHighlighter.highlightField: ANALYSIS only, before
/// getOptimizedOffsetSource) and, in the term extraction mode, which
/// strategy getOptimizedOffsetSource picks (ANALYSIS keeps only the tokens
/// the query may highlight).
#[derive(Clone, Copy, Debug, PartialEq)]
enum OffsetSource {
    Analysis,
    TermVectors,
    /// offsets in the postings (index_options: offsets), without term
    /// vectors (POSTINGS)
    Postings,
    /// POSTINGS_WITH_TERM_VECTORS
    PostingsWithTermVectors,
}

impl OffsetSource {
    fn lucene(self) -> uh::OffsetSource {
        match self {
            OffsetSource::Analysis => uh::OffsetSource::Analysis,
            OffsetSource::TermVectors => uh::OffsetSource::TermVectors,
            OffsetSource::Postings => uh::OffsetSource::Postings,
            OffsetSource::PostingsWithTermVectors => uh::OffsetSource::PostingsWithTermVectors,
        }
    }
}

/// A field to highlight on an index: its name, the highlighter's
/// options, and what its field type tells the highlighter.
struct FieldPlan {
    /// the name the pattern matched (contextBuilders' key), which names
    /// the highlight: a field, or a pass-through alias of one
    key: String,
    /// the field highlighted (FieldHighlightContext.fieldName:
    /// MappedFieldType.name())
    name: String,
    /// the field whose values the fetcher returns: the field's own, but
    /// a search_as_you_type subfield's parent (its source path)
    values_of: String,
    highlighter: HighlighterKind,
    /// term vectors with offsets (FastVectorHighlighter.canHighlight)
    term_vector_offsets: bool,
    options: FieldOptions,
    analyzer: Analyzer,
    position_increment_gap: u32,
    tokenized: bool,
    offset_source: OffsetSource,
    fetcher: FieldFetcher,
    /// the field is stored: its values are the hit's stored values
    /// (HitContext.loadedFields), not the source's
    stored: bool,
    /// a source loader that reorders values (synthetic source)
    synthetic_source: bool,
    /// the index analyzer breaks the fvh highlighter's offsets
    /// (SearchExecutionContext.containsBrokenAnalysis)
    broken_analysis: bool,
    /// the unified highlighter's masked fields (matched_fields, in the
    /// order of their HashSet), each analyzed by its own index analyzer
    masked: Vec<MaskedField>,
}

/// A masked field: its name, index analyzer and position increment gap.
struct MaskedField {
    name: String,
    analyzer: Analyzer,
    position_increment_gap: u32,
}

/// What highlighting reads of a field type: its index analyzer, the
/// analyzer's position increment gap, whether it is tokenized, and the
/// offset source.
struct FieldAnalysis {
    analyzer: Analyzer,
    position_increment_gap: u32,
    tokenized: bool,
    offset_source: OffsetSource,
}

/// The analysis of a field the highlighters read (None: a field type they
/// do not serve).
fn field_analysis(mapping: &Mapping, fm: &FieldMapping) -> Option<FieldAnalysis> {
    let index_analyzer = || fm.index_analyzer(&mapping.analysis);
    let analysis = |analyzer, position_increment_gap, tokenized, offset_source| FieldAnalysis {
        analyzer,
        position_increment_gap,
        tokenized,
        offset_source,
    };
    Some(match &fm.kind {
        LeafKind::Text { position_increment_gap, term_vector, index_options, .. } => {
            // a source loader that reorders values (synthetic source)
            // leaves only ANALYSIS
            let source = if mapping.source.mode == es_data::mapping::SourceMode::Synthetic {
                OffsetSource::Analysis
            } else if *index_options == es_data::mapping::IndexOptionsParam::Offsets {
                if *term_vector != "no" {
                    OffsetSource::PostingsWithTermVectors
                } else {
                    OffsetSource::Postings
                }
            } else if term_vector.contains("offsets") {
                OffsetSource::TermVectors
            } else {
                OffsetSource::Analysis
            };
            analysis(index_analyzer().analyzer.clone(), *position_increment_gap, true, source)
        }
        // SearchAsYouTypeFieldType: a text field's offsets, the analyzer's
        // own gap (no position_increment_gap parameter)
        LeafKind::SearchAsYouType { term_vector, index_options, .. } => {
            let source = if mapping.source.mode == es_data::mapping::SourceMode::Synthetic {
                OffsetSource::Analysis
            } else if *index_options == es_data::mapping::IndexOptionsParam::Offsets {
                if *term_vector != "no" {
                    OffsetSource::PostingsWithTermVectors
                } else {
                    OffsetSource::Postings
                }
            } else if term_vector.contains("offsets") {
                OffsetSource::TermVectors
            } else {
                OffsetSource::Analysis
            };
            let a = index_analyzer();
            analysis(a.analyzer.clone(), a.position_increment_gap.max(0) as u32, true, source)
        }
        LeafKind::MatchOnlyText => {
            let a = index_analyzer();
            analysis(a.analyzer.clone(), a.position_increment_gap.max(0) as u32, true, OffsetSource::Analysis)
        }
        // KeywordFieldMapper's index analyzer: its normalizer, or
        // Lucene.KEYWORD_ANALYZER
        LeafKind::Keyword { normalizer, .. } => match mapping.analysis.keyword_normalizer(normalizer.as_deref()) {
            Some(n) => analysis(n.analyzer.clone(), n.position_increment_gap.max(0) as u32, false, OffsetSource::Analysis),
            None => analysis(Analyzer::Keyword, 0, false, OffsetSource::Analysis),
        },
        _ => return None,
    })
}

/// The highlighters of HighlightPlugin.
#[derive(Clone, Copy, Debug, PartialEq)]
enum HighlighterKind {
    Unified,
    Plain,
    Fvh,
    /// mapper-annotated-text's AnnotatedTextHighlighter: the unified
    /// highlighter over values read as annotated text
    Annotated,
}

/// HighlightPhase.getProcessor on an index: each field pattern's fields.
pub(crate) struct HighlightPlan {
    fields: Vec<FieldPlan>,
    /// the scripts of the runtime fields (and the mapped fields'
    /// index-time scripts) whose values the fields highlighted read
    runtime: Vec<(String, std::sync::Arc<crate::runtime_fields::Compiled>)>,
    index: String,
    max_analyzed_offset: i32,
    weight_matches: bool,
}

/// A name of a search_as_you_type subfield: its parent and shingle size
/// (`{parent}._{n}gram`), or its parent alone (`{parent}._index_prefix`).
fn sayt_subfield_of(name: &str) -> Option<(&str, Option<usize>)> {
    if let Some(parent) = name.strip_suffix("._index_prefix") {
        return Some((parent, None));
    }
    let (parent, last) = name.rsplit_once("._")?;
    let size: usize = last.strip_suffix("gram")?.parse().ok()?;
    (2..=4).contains(&size).then_some((parent, Some(size)))
}

/// HighlightPhase.contextBuilders: the fields each pattern matches, a
/// pattern's fields only of the types a highlighter reads; each with its
/// highlighter (an unknown one fails, the others are not served yet).
pub(crate) fn plan(ctx: &HighlightContext, mapping: &Mapping, index: &str, kinds: &dsl::FieldMap) -> Result<HighlightPlan, EsException> {
    let mapped = crate::fetch_fields::mapped_fields(mapping);
    let aliases = mapping.field_type_aliases();
    let mut fields: Vec<FieldPlan> = Vec::new();
    for (pattern, options) in &ctx.fields {
        let wildcard = pattern.contains('*');
        // getMatchingFieldNames: the fields, and the pass-through aliases,
        // whose field type is their source field's
        let names = mapped
            .iter()
            .map(|&(f, source_path)| (f.full_path.as_str(), f, source_path))
            .chain(aliases.iter().filter_map(|(alias, target)| {
                mapped.iter().find(|(f, _)| f.full_path == target.full_path).map(|&(f, source_path)| (alias.as_str(), f, source_path))
            }));
        let simple = es_index::glob::is_simple_match_pattern(pattern);
        let matches = |name: &str| if simple { es_index::glob::glob_match(pattern, name) } else { name == pattern };
        // a runtime field shadows the mapped field of its name
        let mut matching: Vec<(&str, &FieldMapping, &str)> =
            names.filter(|(name, _, _)| matches(name) && !kinds.runtime.contains_key(*name)).collect();
        let runtime: Vec<&str> = kinds.runtime.keys().map(String::as_str).filter(|n| matches(n)).collect();
        // the subfields of a search_as_you_type field, named in full (a
        // pattern reaches only the types a highlighter reads): their
        // parent's values, through the subfield's analysis
        let mut subfield = None;
        if matching.is_empty() && !wildcard {
            if let Some((parent, size)) = sayt_subfield_of(pattern) {
                let found = mapped.iter().find(|(f, _)| {
                    f.full_path == parent
                        && matches!(f.kind, LeafKind::SearchAsYouType { max_shingle_size, .. } if size.is_none_or(|s| s <= max_shingle_size as usize))
                });
                // (FieldTypeLookup.sourcePaths resolves one level: a
                // search_as_you_type multi-field's subfields read the
                // multi-field's own path, which the source does not hold)
                if let Some(&(fm, _)) = found {
                    matching.push((pattern.as_str(), fm, fm.full_path.as_str()));
                    subfield = Some(size);
                }
            }
        }
        let highlighter_kind = || match options.highlighter_type.as_deref().unwrap_or("unified") {
            "unified" => Ok(HighlighterKind::Unified),
            "plain" => Ok(HighlighterKind::Plain),
            "fvh" => Ok(HighlighterKind::Fvh),
            es_data::mapping::annotated_text::HIGHLIGHTER if es_data::mapping::annotated_text::installed() => Ok(HighlighterKind::Annotated),
            other => Err(EsException::illegal_argument(format!("unknown highlighter type [{other}] for the field [{pattern}]"))),
        };
        // the masked fields: Sets.newHashSetWithExpectedSize of
        // matched_fields
        let masked_fields = || {
            let mut masked = Vec::new();
            if let Some(matched) = options.matched_fields.as_ref().filter(|m| !m.is_empty()) {
                let n = matched.len();
                let mut set = JavaHashSet::with_capacity(if n < 2 { n + 1 } else { (n as f64 / 0.75 + 1.0) as usize });
                for m in matched {
                    set.insert(m);
                }
                for name in set.iter() {
                    let analysis = mapped.iter().find(|(f, _)| f.full_path == name).and_then(|(f, _)| field_analysis(mapping, f));
                    let (analyzer, position_increment_gap) =
                        analysis.map_or((Analyzer::Keyword, 0), |a| (a.analyzer, a.position_increment_gap));
                    masked.push(MaskedField { name: name.to_string(), analyzer, position_increment_gap });
                }
            }
            masked
        };
        for (key, fm, source_path) in matching {
            let kind = highlighter_kind()?;
            let type_name = fm.kind.field_type_name();
            let term_vector_offsets = matches!(
                &fm.kind,
                LeafKind::Text { term_vector, .. } | LeafKind::SearchAsYouType { term_vector, .. } if term_vector.contains("offsets")
            );
            if wildcard && !matches!(type_name, "text" | "keyword" | "match_only_text" | "pattern_text") {
                continue;
            }
            // Highlighter.canHighlight
            if wildcard && kind == HighlighterKind::Fvh && !term_vector_offsets {
                continue;
            }
            let index_analyzer = || fm.index_analyzer(&mapping.analysis);
            let Some(FieldAnalysis { mut analyzer, position_increment_gap, tokenized, offset_source }) = field_analysis(mapping, fm)
            else {
                return Err(EsException::not_supported(format!(
                    "highlighting the [{type_name}] field [{}] is not supported yet",
                    fm.full_path
                )));
            };
            let mut name = fm.full_path.clone();
            match subfield {
                // a shingle field: the root's analyzer wrapped with
                // shingles of its size
                Some(Some(size)) => {
                    analyzer = Analyzer::Wrapped(
                        std::sync::Arc::new(analyzer),
                        std::sync::Arc::new(vec![core_analysis_lucene::chain::TokenFilter::FixedShingle {
                            shingle_size: size,
                            separator: " ".into(),
                            filler: String::new(),
                        }]),
                    );
                    name = key.to_string();
                }
                // the prefix field: the root's analyzer with trailing
                // shingles of the largest size and their edge n-grams
                Some(None) => {
                    let LeafKind::SearchAsYouType { max_shingle_size, .. } = &fm.kind else {
                        return Err(EsException::not_supported(format!("highlighting the [prefix] field [{key}] is not supported yet")));
                    };
                    let max = *max_shingle_size as usize;
                    analyzer = es_data::mapping::sayt_prefix_analyzer(&analyzer, max);
                    name = key.to_string();
                }
                None => {}
            }
            let masked = masked_fields();
            // HighlightUtils.loadFieldValues: the field type's value fetcher
            let fetcher = FieldFetcher::single(mapping, fm, source_path)?;
            let plan = FieldPlan {
                key: key.to_string(),
                name,
                values_of: fm.full_path.clone(),
                highlighter: kind,
                term_vector_offsets,
                options: options.clone(),
                analyzer,
                position_increment_gap,
                tokenized,
                offset_source,
                fetcher,
                // the subfields store nothing
                stored: fm.store && subfield.is_none(),
                synthetic_source: mapping.source.mode == es_data::mapping::SourceMode::Synthetic,
                broken_analysis: index_analyzer().components.as_ref().is_some_and(|c| c.breaks_fvh),
                masked,
            };
            // a LinkedHashMap by the matched name: a later pattern's
            // options replace an earlier one's for the same name
            match fields.iter_mut().find(|f| f.key == plan.key) {
                Some(slot) => *slot = plan,
                None => fields.push(plan),
            }
        }
        // a runtime field: its script's values, analyzed by the context's
        // index analyzer for a field outside the mapping
        // (getIndexAnalyzer(f -> Lucene.KEYWORD_ANALYZER))
        for name in runtime {
            let kind = highlighter_kind()?;
            let type_name = kinds.runtime[name].ty.name();
            // a pattern's fields only of the types a highlighter reads
            if wildcard && type_name != "keyword" {
                continue;
            }
            // (Highlighter.canHighlight: no term vectors)
            if wildcard && kind == HighlighterKind::Fvh {
                continue;
            }
            if type_name != "keyword" {
                return Err(EsException::not_supported(format!(
                    "highlighting the [{type_name}] runtime field [{name}] is not supported yet"
                )));
            }
            if kind != HighlighterKind::Unified {
                let kind = match kind {
                    HighlighterKind::Plain => "plain",
                    HighlighterKind::Fvh => "fvh",
                    _ => es_data::mapping::annotated_text::HIGHLIGHTER,
                };
                return Err(EsException::not_supported(format!(
                    "highlighting runtime field [{name}] with the [{kind}] highlighter is not supported yet"
                )));
            }
            let plan = FieldPlan {
                key: name.to_string(),
                name: name.to_string(),
                values_of: name.to_string(),
                highlighter: kind,
                term_vector_offsets: false,
                options: options.clone(),
                analyzer: Analyzer::Keyword,
                position_increment_gap: 0,
                tokenized: false,
                offset_source: OffsetSource::Analysis,
                fetcher: FieldFetcher::runtime(name),
                stored: false,
                synthetic_source: false,
                broken_analysis: false,
                masked: masked_fields(),
            };
            match fields.iter_mut().find(|f| f.key == plan.key) {
                Some(slot) => *slot = plan,
                None => fields.push(plan),
            }
        }
    }
    let names: Vec<&str> = {
        let mut names = Vec::new();
        for f in &fields {
            for n in f.fetcher.runtime_fields() {
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        names
    };
    let runtime = crate::search::compile_fetched_runtime(&names, kinds, mapping)?;
    Ok(HighlightPlan {
        fields,
        runtime,
        index: index.to_string(),
        max_analyzed_offset: ctx.max_analyzed_offset,
        weight_matches: ctx.weight_matches,
    })
}

/// The `highlight` section of a hit (a leading comma), absent when no
/// field has a fragment: SearchHit's highlightFields, a HashMap by the
/// matched name (an alias and its field met by one pattern are both there)
pub(crate) fn render_fields(highlighted: &[(String, Vec<String>)], out: &mut String) {
    if highlighted.is_empty() {
        return;
    }
    let keys: Vec<&str> = highlighted.iter().map(|(k, _)| k.as_str()).collect();
    let parts: Vec<String> = hash_map_order(&keys)
        .into_iter()
        .map(|i| {
            let (name, fragments) = &highlighted[i];
            let values: Vec<String> = fragments.iter().map(|f| string(f)).collect();
            format!("{}:[{}]", string(name), values.join(","))
        })
        .collect();
    out.push_str(&format!(r#","highlight":{{{}}}"#, parts.join(",")));
}

/// A hit as the highlighter reads it.
pub(crate) struct HitInput<'a> {
    pub(crate) reader: &'a mut IndexReader,
    pub(crate) leaf: usize,
    /// the document within its leaf (HitContext.docId)
    pub(crate) doc: i32,
    /// the hit's source as a map (an ordered parse)
    pub(crate) source: &'a Value,
    pub(crate) hit: &'a HitData<'a>,
    /// the hit's stored values by field name (read for stored fields)
    pub(crate) stored: &'a [(String, StoredValue)],
    /// Some (the index's nested paths) when the index's document at `doc`
    /// is not the one whose source is given: a percolated document beside
    /// nested ones, read at its slot (PercolatorHighlightSubFetchPhase)
    pub(crate) other_doc: Option<&'a [String]>,
}

impl HighlightPlan {
    /// The scripts whose values the fields highlighted read.
    pub(crate) fn runtime(&self) -> &[(String, std::sync::Arc<crate::runtime_fields::Compiled>)] {
        &self.runtime
    }

    /// Whether the phase reads the source (a field to highlight).
    pub(crate) fn needs_source(&self) -> bool {
        !self.fields.is_empty()
    }

    /// A field to highlight is stored: the phase reads the hit's stored
    /// values (HighlightPhase's StoredFieldsSpec).
    pub(crate) fn reads_stored(&self) -> bool {
        self.fields.iter().any(|f| f.stored)
    }

    /// HighlightPhase's processor on one hit: the `highlight` section of
    /// the hit (a leading comma), absent when no field has a fragment.
    pub(crate) fn render(
        &self,
        input: &mut HitInput,
        query: &HighlightQuery,
        cache: &mut SegmentDocsCache,
        out: &mut String,
    ) -> Result<(), EsException> {
        let highlighted = self.fields_of(input, query, cache)?;
        render_fields(&highlighted, out);
        Ok(())
    }

    /// HighlightPhase's processor on one hit: each field with fragments,
    /// by the name a pattern matched
    pub(crate) fn fields_of(
        &self,
        input: &mut HitInput,
        query: &HighlightQuery,
        cache: &mut SegmentDocsCache,
    ) -> Result<Vec<(String, Vec<String>)>, EsException> {
        let mut highlighted: Vec<(String, Vec<String>)> = Vec::new();
        for field in &self.fields {
            let mut q = match (&field.options.highlight_query, query) {
                (Some(q), _) => HighlightQuery::Query(q.clone()),
                (None, q) => q.clone(),
            };
            // a query reading a field's values visits, and matches over the
            // one-document index the highlighter builds, as the query it
            // wraps (ReanalyzingTextQuery.visit, Weight.matches with
            // offsets indexed)
            q = match q {
                HighlightQuery::Query(q) => HighlightQuery::Query(crate::reanalyzing::without_wrappers(&q)),
                HighlightQuery::Knn(q) => HighlightQuery::Knn(crate::reanalyzing::without_wrappers(&q)),
            };
            // offsets read from the index (term vectors, postings) at a
            // document that is not the hit's: one that holds none of a
            // field outside its nested path, so nothing matches
            let reads_index = field.highlighter == HighlighterKind::Fvh
                || (matches!(field.highlighter, HighlighterKind::Unified | HighlighterKind::Annotated)
                    && field.offset_source != OffsetSource::Analysis);
            if let (Some(paths), true) = (input.other_doc, reads_index) {
                if paths.iter().any(|p| field.name.starts_with(&format!("{p}."))) {
                    return Err(EsException::not_supported(format!(
                        "highlighting the nested field [{}] of a percolated document from its offsets in the index is not supported yet",
                        field.name
                    )));
                }
                q = HighlightQuery::Query(Query::MatchNone);
            }
            if let Some(fragments) = self.highlight(field, input, &q, cache)? {
                highlighted.push((field.key.clone(), fragments));
            }
        }
        Ok(highlighted)
    }

    /// DefaultHighlighter.highlight: the field's fragments (None: no
    /// highlight field).
    fn highlight(
        &self,
        field: &FieldPlan,
        input: &mut HitInput,
        query: &HighlightQuery,
        cache: &mut SegmentDocsCache,
    ) -> Result<Option<Vec<String>>, EsException> {
        match field.highlighter {
            HighlighterKind::Plain => return self.highlight_plain(field, input, query),
            HighlighterKind::Fvh => return self.highlight_fvh(field, input, query),
            HighlighterKind::Unified | HighlighterKind::Annotated => {}
        }
        let o = &field.options;
        // buildHighlighter
        if o.matched_fields.as_ref().is_some_and(|m| !m.is_empty()) {
            if !o.require_field_match {
                return Err(EsException::illegal_argument(
                    "Matched fields are not supported when [require_field_match] is set to [false]",
                ));
            }
        }
        let (query, knn) = match query {
            HighlightQuery::Query(q) => (q, false),
            HighlightQuery::Knn(q) => (q, true),
        };
        let failure = |e: core_codec_lucene::reader::BoxErr| {
            crate::search::runtime_failure(e.as_ref(), query).unwrap_or_else(|| highlight_failure(e))
        };
        // CustomUnifiedHighlighter: the WEIGHT_MATCHES flag
        let term_mode = knn
            || !self.weight_matches
            || !o.require_field_match
            || has_script_query(query, input.reader).map_err(failure)?
            || has_nested_query(query);
        let query_max_offset = o.max_analyzed_offset.map(|m| if m < 0 { self.max_analyzed_offset } else { m });
        // the term extraction mode's components of each field the offsets
        // come from (each masked field, else the field), with the offset
        // source getOptimizedOffsetSource picks for it
        let term_components: Option<Vec<(uh::Components, uh::OffsetSource)>> = if term_mode {
            let mut walker = uh::Walker { reader: &mut *input.reader, hooks: &EsTermHooks };
            let all_terms = walker.extract_terms(query).map_err(failure)?;
            let mut list = Vec::with_capacity(field.masked.len() + 1);
            for name in field.masked.iter().map(|m| m.name.as_str()).chain(std::iter::once(field.name.as_str())) {
                let matcher = term_field_matcher(name, field.masked.is_empty() && !o.require_field_match);
                let c = walker.components(query, &matcher, &all_terms).map_err(failure)?;
                let source = uh::optimized_offset_source(field.offset_source.lucene(), &c);
                list.push((c, source));
            }
            Some(list)
        } else {
            None
        };
        // highlightField: NoOpOffsetStrategy (the query reads nothing of
        // the field) and no summary asked for; masked fields make a
        // MultiFieldsOffsetStrategy, never a no-op
        let reads = |i: usize, name: &str| match &term_components {
            Some(list) => list[i].1 != uh::OffsetSource::NoneNeeded,
            None => matches::reads_field(query, name),
        };
        if field.masked.is_empty() && !reads(0, &field.name) && o.no_match_size == 0 {
            return Ok(None);
        }
        // the offset source: with masked fields, the first one's
        // (NONE_NEEDED when the query reads nothing of it)
        let offset_source = match field.masked.first() {
            Some(m) if !reads(0, &m.name) => None,
            _ => Some(field.offset_source),
        };
        let mut values = self.load_values(field, input)?;
        if values.is_empty() {
            return Ok(None);
        }
        // AnnotatedTextHighlighter.loadFieldValues: the values without
        // their markup, their annotations for the analyzer and formatter
        let annotations = match field.highlighter {
            HighlighterKind::Annotated => {
                let mut parsed = Vec::with_capacity(values.len());
                for v in &values {
                    let at = es_data::mapping::annotated_text::parse(v)
                        .map_err(|e| EsException::java(e.error_type, e.reason))?;
                    parsed.push(at);
                }
                values = parsed.iter().map(|at| at.text_minus_markup.clone()).collect();
                Some(parsed)
            }
            _ => None,
        };
        let content: Vec<u16> = values.join("\u{0}").encode_utf16().collect();
        let len = content.len() as i64;
        if query_max_offset.is_none_or(|m| m > self.max_analyzed_offset)
            && offset_source == Some(OffsetSource::Analysis)
            && len > self.max_analyzed_offset as i64
        {
            return Err(EsException::illegal_argument(format!(
                "The length [{len}] of field [{}] in doc[{}]/index[{}] exceeds the [index.highlight.max_analyzed_offset] \
                 limit [{}]. To avoid this error, set the query parameter [max_analyzed_offset] to a value less than index \
                 setting [{}] and this will tolerate long field values by truncating them.",
                field.name, input.doc, self.index, self.max_analyzed_offset, self.max_analyzed_offset
            )));
        }
        // FieldHighlighter.highlightFieldForDoc
        if content.is_empty() {
            return Ok(None);
        }
        // the offset strategy's reads: the field's postings with offsets,
        // or its term vectors (getOptimizedOffsetSource: postings with
        // term vectors only for the multi-term parts of a query)
        let optimized = match (&term_components, offset_source) {
            (Some(list), Some(OffsetSource::PostingsWithTermVectors)) => match list[0].1 {
                uh::OffsetSource::PostingsWithTermVectors => offset_source,
                _ => Some(OffsetSource::Postings),
            },
            (None, Some(OffsetSource::PostingsWithTermVectors)) => Some(OffsetSource::Postings),
            _ => offset_source,
        };
        match optimized {
            Some(OffsetSource::Postings) | Some(OffsetSource::PostingsWithTermVectors) => {
                use core_codec_lucene::reader_calls::{ReaderCall, OFFSETS};
                crate::field_usage::calls(&[
                    ReaderCall::Terms(field.name.clone()),
                    ReaderCall::Postings { field: field.name.clone(), flags: OFFSETS },
                ]);
                if optimized == Some(OffsetSource::PostingsWithTermVectors) {
                    crate::field_usage::term_vectors(&field.name);
                }
            }
            Some(OffsetSource::TermVectors) => crate::field_usage::term_vectors(&field.name),
            _ => {}
        }
        let mut bi = self.break_iterator(field)?;
        bi.set_text(&content);
        // Integer.MAX_VALUE - 1 passages for whole values
        let max_passages = match o.number_of_fragments {
            0 => (i32::MAX - 1) as usize,
            n => n as usize,
        };
        let offsets = {
            // each masked field's offsets, then the field's own
            // (MultiFieldsOffsetStrategy), merged as MultiOffsetsEnum's
            // queue orders them
            let mut lists = Vec::with_capacity(field.masked.len() + 1);
            let sources = field
                .masked
                .iter()
                .map(|m| (m.name.as_str(), &m.analyzer, m.position_increment_gap))
                .chain(std::iter::once((field.name.as_str(), &field.analyzer, field.position_increment_gap)));
            for (i, (name, analyzer, gap)) in sources.enumerate() {
                // AnnotatedHighlighterAnalyzer: the field's own analysis
                // injects each value's annotations
                let annotated_analyzer = match &annotations {
                    Some(parsed) if name == field.name => {
                        Some(es_data::mapping::annotated_text::highlighter_analyzer(analyzer, parsed.clone()))
                    }
                    _ => None,
                };
                let analyzer = annotated_analyzer.as_ref().unwrap_or(analyzer);
                let memory = Self::memory_field(name, analyzer, gap, &content, query_max_offset)?;
                if let Some(list) = &term_components {
                    // FieldOffsetStrategy.getOffsetsEnum of the strategy
                    // the source names
                    let (c, source) = &list[i];
                    let matcher = term_field_matcher(name, field.masked.is_empty() && !o.require_field_match);
                    let mut walker = uh::Walker { reader: &mut *input.reader, hooks: &EsTermHooks };
                    let found = match source {
                        uh::OffsetSource::NoneNeeded => Vec::new(),
                        uh::OffsetSource::Analysis => {
                            let kept = uh::keep_words(&memory, c, &matcher, &mut walker);
                            walker.offsets(c, &kept, &matcher).map_err(failure)?
                        }
                        _ => walker.offsets(c, &memory, &matcher).map_err(failure)?,
                    };
                    lists.push(found);
                    continue;
                }
                let rewritten = matches::rewrite(input.reader, &memory, query).map_err(failure)?;
                let found = matches::field_matches(input.reader, input.leaf, input.doc, &memory, &rewritten, cache).map_err(failure)?;
                lists.push(offsets_of_matches(&found.unwrap_or_default()));
            }
            let mut offsets = if lists.len() == 1 { lists.pop().expect("one") } else { merge_offsets(lists) };
            // LimitedOffsetsEnum: the matches up to the first starting past
            // the limit
            if let Some(max) = query_max_offset {
                if let Some(cut) = offsets.iter().position(|m| m.start_offset > max) {
                    offsets.truncate(cut);
                }
            }
            offsets
        };
        let mut passages =
            highlight_offsets(bi.as_mut(), &offsets, &PassageScorer::default(), max_passages, &field.name).map_err(highlight_failure)?;
        if passages.is_empty() {
            passages = self.summary_passages(field, &content)?;
        }
        if passages.is_empty() {
            return Ok(None);
        }
        let mut snippets = match &annotations {
            Some(parsed) => crate::annotated_highlight::format(&passages, &content, parsed, o.html_encoder),
            None => format(&passages, &content, o),
        };
        // the snippets with text, by score when asked
        snippets.retain(|(text, _)| text.chars().any(|c| !is_java_whitespace(c)));
        if snippets.is_empty() {
            return Ok(None);
        }
        if o.score_ordered {
            snippets.sort_by(|a, b| b.1.total_cmp(&a.1));
        }
        Ok(Some(snippets.into_iter().map(|(text, _)| text).collect()))
    }

    /// FastVectorHighlighter.highlight: Lucene's FastVectorHighlighter
    /// (core_codec_lucene::vector_highlight) over the hit's term vectors,
    /// the fragments cut from the field's values.
    fn highlight_fvh(
        &self,
        field: &FieldPlan,
        input: &mut HitInput,
        query: &HighlightQuery,
    ) -> Result<Option<Vec<String>>, EsException> {
        if !field.term_vector_offsets {
            return Err(EsException::illegal_argument(format!(
                "the field [{}] should be indexed with term vector with position offsets to be used with fast vector highlighter",
                field.name
            )));
        }
        let o = &field.options;
        let query = match query {
            HighlightQuery::Query(q) => q,
            HighlightQuery::Knn(_) => {
                return Err(EsException::not_supported(
                    "highlighting a query holding a knn search with the fvh highlighter is not supported yet",
                ))
            }
        };
        // the frag list builder: SingleFragListBuilder for whole values,
        // else SimpleFragListBuilder with fragment_offset as its margin
        let whole = o.number_of_fragments == 0;
        let margin = if o.fragment_offset == -1 { vh::MARGIN_DEFAULT } else { o.fragment_offset };
        if !whole {
            vh::check_margin(margin).map_err(EsException::illegal_argument)?;
        }
        let failure = |e: BoxErr| crate::search::runtime_failure(e.as_ref(), query).unwrap_or_else(|| highlight_failure(e));
        // CustomFieldQuery(query, topLevelReader, true, requireFieldMatch)
        let mut flat = FlatSet::default();
        Flattener::new(input.reader, custom_flatten).flatten(query, 1.0, &mut flat).map_err(failure)?;
        let field_query = vh::FieldQuery::new(flat, o.require_field_match);
        // a HACK to make highlighter do highlighting, even though its
        // using the single frag list builder
        let (max_num_fragments, frag_char_size) = if whole { (i32::MAX, i32::MAX) } else { (o.number_of_fragments, o.fragment_size) };
        // getFieldFragList: the field's phrases, or the matched fields'
        // merged
        let vectors = Self::term_vectors(input)?;
        let phrases_of = |name: &str| {
            let tv = vectors.iter().find(|(n, _)| n == name).map(|(_, f)| f);
            vh::field_phrase_list(vh::FieldTermStack::new(tv, name, &field_query), &field_query, o.phrase_limit)
        };
        let phrases = match o.matched_fields.as_ref().filter(|m| !m.is_empty()) {
            Some(matched) => {
                // Sets.newHashSetWithExpectedSize
                let n = matched.len();
                let mut set = JavaHashSet::with_capacity(if n < 2 { n + 1 } else { (n as f64 / 0.75 + 1.0) as usize });
                for m in matched {
                    set.insert(m);
                }
                vh::merge_phrase_lists(set.iter().map(phrases_of).collect())
            }
            None => phrases_of(&field.name),
        };
        let frag_infos = if whole {
            vh::single_frag_list(&phrases)
        } else {
            vh::simple_frag_list(&phrases, margin, frag_char_size).map_err(EsException::illegal_argument)?
        };
        let encode = |s: &str| -> String {
            if o.html_encoder {
                core_codec_lucene::uhighlight::html_encode(s)
            } else {
                s.to_string()
            }
        };
        let mut builder = vh::FragmentsBuilder {
            pre_tags: &o.pre_tags,
            post_tags: &o.post_tags,
            encode: &encode,
            boundary_scanner: fvh_boundary_scanner(o)?,
            // ScoreOrderFragmentsBuilder, else SimpleFragmentsBuilder
            score_order: !whole && o.score_ordered,
            discrete_multi_value: TERM_VECTOR_MULTI_VALUE,
            fix: field.broken_analysis.then_some(fix_weighted_frag_info as fn(vh::WeightedFragInfo) -> vh::WeightedFragInfo),
        };
        // SourceSimpleFragmentsBuilder.doGetFields
        let values = self.load_values(field, input)?;
        // SimpleFragmentsBuilder for a stored field
        if values.len() > 1 && field.synthetic_source && !field.stored {
            return Err(EsException::illegal_argument(format!(
                "The fast vector highlighter doesn't support loading multi-valued fields from _source in index [{}] because _source \
                 can reorder field values",
                self.index
            )));
        }
        let fragments_failure = |e: BoxErr| EsException::java("string_index_out_of_bounds_exception", e.to_string());
        let fragments = builder.create_fragments(&values, frag_infos, max_num_fragments).map_err(fragments_failure)?;
        if let Some(fragments) = fragments.filter(|f| !f.is_empty()) {
            return Ok(Some(fragments));
        }
        // a fragment from 0 to no_match_size, the normal fragments
        // builder making it
        if o.no_match_size > 0 {
            let info = vh::WeightedFragInfo { start_offset: 0, end_offset: o.no_match_size, sub_infos: Vec::new(), total_boost: 0.0 };
            let fragments = builder.create_fragments(&values, vec![info], 1).map_err(fragments_failure)?;
            if let Some(fragments) = fragments.filter(|f| !f.is_empty()) {
                return Ok(Some(fragments));
            }
        }
        Ok(None)
    }

    /// The term vectors of the hit (TermVectors.get), by field name.
    fn term_vectors(input: &HitInput) -> Result<Vec<(String, core_codec_lucene::term_vectors::TvField)>, EsException> {
        let leaf = &input.reader.leaves[input.leaf];
        let Some(view) = leaf.seg.term_vectors_view().map_err(|e| EsException::internal(e.to_string()))? else {
            return Ok(Vec::new());
        };
        let doc = view.docs.get(input.doc as usize).cloned().unwrap_or_default();
        Ok(doc
            .into_iter()
            .map(|f| {
                let name = leaf.seg.fields.iter().find(|i| i.number == f.number).map(|i| i.name.clone()).unwrap_or_default();
                (name, f)
            })
            .collect())
    }

    /// PlainHighlighter.highlight: Lucene's Highlighter over each value
    /// in turn (core_codec_lucene::plain_highlight), the best fragments of
    /// them all.
    fn highlight_plain(
        &self,
        field: &FieldPlan,
        input: &mut HitInput,
        query: &HighlightQuery,
    ) -> Result<Option<Vec<String>>, EsException> {
        use core_codec_lucene::plain_highlight::{best_text_fragments, weighted_span_terms, Fragmenter, Token};
        let o = &field.options;
        let query = match query {
            HighlightQuery::Query(q) => q,
            HighlightQuery::Knn(_) => {
                return Err(EsException::not_supported(
                    "highlighting a query holding a knn search with the plain highlighter is not supported yet",
                ))
            }
        };
        let fragmenter = if o.number_of_fragments == 0 {
            Fragmenter::Null
        } else {
            match o.fragmenter.as_deref() {
                None | Some("span") => Fragmenter::Span(o.fragment_size),
                Some("simple") => Fragmenter::Simple(o.fragment_size),
                Some(other) => {
                    return Err(EsException::illegal_argument(format!(
                        "unknown fragmenter option [{other}] for the field [{}]",
                        field.name
                    )))
                }
            }
        };
        // a HACK to make highlighter do highlighting, even though its
        // using the single frag list builder
        let number_of_fragments = if o.number_of_fragments == 0 { 1 } else { o.number_of_fragments as usize };
        let query_max_offset = o.max_analyzed_offset.map(|m| if m < 0 { self.max_analyzed_offset } else { m });
        // the index analyzer, in LimitTokenOffsetAnalyzer when the query
        // sets a max_analyzed_offset
        let tokens_of = |value: &str| -> Vec<Token> {
            let mut tokens = Vec::new();
            for t in field.analyzer.analyze(value).tokens {
                if query_max_offset.is_some_and(|m| t.start_offset as i64 > m as i64) {
                    break;
                }
                tokens.push(Token {
                    term: t.term,
                    position_increment: t.position_increment as i32,
                    start_offset: t.start_offset as i32,
                    end_offset: t.end_offset as i32,
                });
            }
            tokens
        };
        let encode = |s: &str| -> String {
            if o.html_encoder {
                core_codec_lucene::uhighlight::html_encode(s)
            } else {
                s.to_string()
            }
        };
        let field_name = o.require_field_match.then_some(field.name.as_str());
        let values = self.load_values(field, input)?;
        // (fragment, score, fragment number over all values)
        let mut frags: Vec<(String, f32, usize)> = Vec::new();
        let mut frag_num_base = 0;
        for value in &values {
            let units: Vec<u16> = value.encode_utf16().collect();
            let len = units.len() as i64;
            if query_max_offset.is_none_or(|m| m > self.max_analyzed_offset) && len > self.max_analyzed_offset as i64 {
                // the message prints the Field object (Object.toString:
                // its identity hash code, a stand-in here)
                let hash = core_codec_lucene::java_hash::string_hash_code(&field.name) as u32;
                return Err(EsException::illegal_argument(format!(
                    "The length [{len}] of field [org.elasticsearch.search.fetch.subphase.highlight.SearchHighlightContext$Field@{hash:x}] \
                     in doc[{}]/index[{}] exceeds the [index.highlight.max_analyzed_offset] limit [{}]. To avoid this error, set \
                     the query parameter [max_analyzed_offset] to a value less than index setting [{}] and this will tolerate long \
                     field values by truncating them.",
                    input.hit.id, self.index, self.max_analyzed_offset, self.max_analyzed_offset
                )));
            }
            let tokens = tokens_of(value);
            // BytesRefHash.MaxBytesLengthExceededException (a term the
            // MemoryIndex cannot hold): the value is skipped
            if tokens.iter().any(|t| t.term.len() > es_data::mapping::MAX_TERM_LENGTH) {
                continue;
            }
            let failure = |e: core_codec_lucene::reader::BoxErr| {
                crate::search::runtime_failure(e.as_ref(), query).unwrap_or_else(|| highlight_failure(e))
            };
            let terms = weighted_span_terms(query, field_name, &tokens, input.reader).map_err(failure)?;
            // cappedNumberOfFragments
            let max = number_of_fragments.min((units.len()).max(1));
            let best = best_text_fragments(&tokens, &units, &terms, fragmenter, &o.pre_tag, &o.post_tag, &encode, max)
                .map_err(|e| EsException::illegal_argument(e.to_string()))?;
            let count = best.len();
            for f in best {
                if f.score > 0.0 {
                    frags.push((f.text, f.score, f.frag_num + frag_num_base));
                }
            }
            frag_num_base += count;
        }
        // one value's fragments are already ordered by score; else by
        // score or by fragment number (a stable sort)
        if values.len() > 1 || !o.score_ordered {
            if o.score_ordered {
                frags.sort_by(|a, b| b.1.total_cmp(&a.1));
            } else {
                frags.sort_by_key(|f| f.2);
            }
        }
        // number_of_fragments 0 on a multi-valued field: every fragment
        let fragments: Vec<String> = if o.number_of_fragments == 0 && values.len() > 1 && !frags.is_empty() {
            frags.into_iter().map(|f| f.0).collect()
        } else {
            frags.into_iter().take(number_of_fragments).map(|f| f.0).collect()
        };
        if !fragments.is_empty() {
            return Ok(Some(fragments));
        }
        // an excerpt of the first value, split on a term boundary
        // (findGoodEndForNoHighlightExcerpt)
        if o.no_match_size > 0 && !values.is_empty() {
            let units: Vec<u16> = values[0].encode_utf16().collect();
            let no_match_size = o.no_match_size as usize;
            let mut end: i64 = -1;
            if units.len() <= no_match_size {
                end = units.len() as i64;
            } else {
                for t in tokens_of(&values[0]) {
                    let t_end = t.end_offset as usize;
                    if t_end >= no_match_size {
                        // the end of this token if it does not go past
                        // the boundary
                        if t_end == no_match_size {
                            end = no_match_size as i64;
                        }
                        break;
                    }
                    end = t_end as i64;
                }
            }
            if end > 0 {
                return Ok(Some(vec![String::from_utf16_lossy(&units[..end as usize])]));
            }
        }
        Ok(None)
    }

    /// HighlightUtils.loadFieldValues: a stored field's stored values,
    /// else the field's values from the source (its value fetcher), as
    /// strings (convertFieldValue).
    fn load_values(&self, field: &FieldPlan, input: &HitInput) -> Result<Vec<String>, EsException> {
        if field.stored {
            return Ok(input
                .stored
                .iter()
                .filter(|(name, _)| *name == field.name)
                .map(|(_, v)| match v {
                    StoredValue::Str(s) => s.clone(),
                    StoredValue::Binary(b) => String::from_utf8_lossy(b).into_owned(),
                    StoredValue::Int(n) => n.to_string(),
                    StoredValue::Long(n) => n.to_string(),
                    StoredValue::Float(x) => es_data::java_fmt::java_float(*x),
                    StoredValue::Double(x) => es_data::java_fmt::java_double(*x),
                })
                .collect());
        }
        let fetched = field.fetcher.fetch(input.source, input.hit)?;
        let mut out = Vec::new();
        for f in fetched.into_iter().filter(|f| f.name == field.values_of) {
            for v in f.values {
                out.push(match v {
                    Fetched::Str(s) => s,
                    Fetched::Long(n) => n.to_string(),
                    Fetched::Float(x) => es_data::java_fmt::java_float(x),
                    Fetched::Double(x) => es_data::java_fmt::java_double(x),
                    Fetched::Bool(b) => b.to_string(),
                    Fetched::Source(v) => crate::fetch_fields::java_to_string(&v),
                    // a field's own fetcher never groups nested objects,
                    // nor looks fields up
                    Fetched::Nested(_) | Fetched::Lookup(_) => continue,
                });
            }
        }
        Ok(out)
    }

    /// MemoryIndexOffsetStrategy: the content analyzed as one value of the
    /// field (AnalysisOffsetStrategy's multi-value token stream; the index
    /// analyzer limited by LimitTokenOffsetAnalyzer when the query sets a
    /// max_analyzed_offset).
    fn memory_field(
        name: &str,
        analyzer: &Analyzer,
        position_increment_gap: u32,
        content: &[u16],
        query_max_offset: Option<i32>,
    ) -> Result<MemoryField, EsException> {
        let mut analyze = |value: &[u16]| -> Result<AnalyzedValue, String> {
            let text = String::from_utf16_lossy(value);
            let analyzed = analyzer.analyze(&text);
            let mut tokens: Vec<HighlightToken> = Vec::with_capacity(analyzed.tokens.len());
            for t in analyzed.tokens {
                // LimitTokenOffsetFilter: the tokens up to the first one
                // starting past the limit
                if query_max_offset.is_some_and(|m| t.start_offset as i64 > m as i64) {
                    break;
                }
                tokens.push(HighlightToken {
                    term: t.term.into_bytes(),
                    position_increment: t.position_increment,
                    start_offset: t.start_offset as i32,
                    end_offset: t.end_offset as i32,
                });
            }
            Ok(AnalyzedValue { tokens, final_position_increment: analyzed.final_position_increment })
        };
        let tokens = multi_value_tokens(content, position_increment_gap, &mut analyze).map_err(EsException::internal)?;
        let value = MemoryValue {
            tokens: tokens
                .into_iter()
                .map(|t| InvertToken {
                    term: t.term,
                    position_increment: t.position_increment,
                    start_offset: t.start_offset as usize,
                    end_offset: t.end_offset as usize,
                    payload: None,
                })
                .collect(),
            final_offset: content.len(),
        };
        let tv = memory_term_vector(&[value], 0, 1, true);
        Ok(MemoryField::new(name, tv.as_ref()))
    }

    /// buildHighlighter's break iterator, in SplittingBreakIterator over
    /// the value separator (UnifiedHighlighter.getFieldHighlighter).
    fn break_iterator(&self, field: &FieldPlan) -> Result<Box<dyn BreakIterator>, EsException> {
        let o = &field.options;
        if o.number_of_fragments == 0 || !field.tokenized {
            return Ok(Box::new(SplittingBreakIterator::new(CustomSeparatorBreakIterator::new(MULTIVAL_SEP_CHAR), MULTIVAL_SEP_CHAR)));
        }
        // getBreakIterator
        match o.boundary_scanner.unwrap_or(BoundaryScanner::Sentence) {
            // BoundedBreakIteratorScanner.getSentence(locale, fragment_size)
            // when fragment_size > 0, else the sentence instance; the word
            // instance ignores the size
            BoundaryScanner::Sentence => {
                root_locale(o)?;
                if o.fragment_size > 0 {
                    let bounded = BoundedBreakIteratorScanner::new(
                        Box::new(crate::jdk_break::sentence()),
                        Box::new(crate::jdk_break::word()),
                        o.fragment_size,
                    );
                    Ok(Box::new(SplittingBreakIterator::new(bounded, MULTIVAL_SEP_CHAR)))
                } else {
                    Ok(Box::new(SplittingBreakIterator::new(crate::jdk_break::sentence(), MULTIVAL_SEP_CHAR)))
                }
            }
            BoundaryScanner::Word => {
                root_locale(o)?;
                Ok(Box::new(SplittingBreakIterator::new(crate::jdk_break::word(), MULTIVAL_SEP_CHAR)))
            }
            BoundaryScanner::Chars => Err(EsException::illegal_argument("Invalid boundary scanner type: chars")),
        }
    }

    /// CustomFieldHighlighter.getSummaryPassagesNoHighlight: no_match_size
    /// characters of the first value, up to the next word boundary.
    fn summary_passages(&self, field: &FieldPlan, content: &[u16]) -> Result<Vec<Passage>, EsException> {
        let no_match_size = field.options.no_match_size;
        if no_match_size <= 0 {
            return Ok(Vec::new());
        }
        let pos = content.iter().take_while(|&&c| c == MULTIVAL_SEP_CHAR).count();
        if pos >= content.len() {
            return Ok(Vec::new());
        }
        let end = content[pos..].iter().position(|&c| c == MULTIVAL_SEP_CHAR).map_or(content.len(), |i| pos + i);
        let mut end = end as i32;
        if (no_match_size as usize) + pos < end as usize {
            // BreakIterator.getWordInstance(locale).following(noMatchSize +
            // pos) over the content, DONE giving the content's end
            root_locale(&field.options)?;
            let mut bi = crate::jdk_break::word();
            bi.set_text(content);
            end = bi.following(no_match_size + pos as i32);
            if end == core_codec_lucene::break_iterator::DONE {
                end = content.len() as i32;
            }
        }
        Ok(vec![Passage { start_offset: pos as i32, end_offset: end, score: f32::NAN, matches: Vec::new() }])
    }
}

/// BoundedBreakIteratorScanner: the main (sentence) iterator's passages,
/// cut by the inner (word) iterator when longer than `max_len`; for the
/// unified highlighter's use only (preceding, then following).
pub(crate) struct BoundedBreakIteratorScanner {
    main: Box<dyn BreakIterator>,
    inner: Box<dyn BreakIterator>,
    max_len: i32,
    last_preceding_offset: i32,
    window_start: i32,
    window_end: i32,
    inner_start: i32,
    inner_end: i32,
}

impl BoundedBreakIteratorScanner {
    pub(crate) fn new(main: Box<dyn BreakIterator>, inner: Box<dyn BreakIterator>, max_len: i32) -> Self {
        BoundedBreakIteratorScanner {
            main,
            inner,
            max_len,
            last_preceding_offset: -1,
            window_start: -1,
            window_end: -1,
            inner_start: -1,
            inner_end: 0,
        }
    }

    fn reset(&mut self) {
        self.last_preceding_offset = -1;
        self.window_start = -1;
        self.window_end = -1;
        self.inner_start = -1;
        self.inner_end = 0;
    }
}

impl BreakIterator for BoundedBreakIteratorScanner {
    fn set_text(&mut self, text: &[u16]) {
        self.reset();
        self.main.set_text(text);
        self.inner.set_text(text);
    }

    fn text_len(&self) -> i32 {
        self.main.text_len()
    }

    /// the last offset of the current split
    fn current(&self) -> i32 {
        self.inner_end
    }

    fn first(&mut self) -> i32 {
        self.reset();
        self.main.first()
    }

    fn last(&mut self) -> i32 {
        self.reset();
        self.main.last()
    }

    fn next(&mut self) -> i32 {
        self.reset();
        self.main.next()
    }

    fn previous(&mut self) -> i32 {
        self.reset();
        self.main.previous()
    }

    // The IllegalArgumentExceptions of a use unlike the highlighter's
    // (an offset before the last, following before preceding) cannot
    // happen here: FieldHighlighter is the only caller.
    fn preceding(&mut self, offset: i32) -> i32 {
        if offset > self.window_start && offset < self.window_end {
            self.inner_start = self.inner_end;
            self.inner_end = self.window_end;
        } else {
            self.inner_start = self.main.preceding(offset).max(0);
            let target_end_offset = offset as i64 + 0.max(self.max_len - (offset - self.inner_start)) as i64;
            let text_end = self.text_len();
            if target_end_offset + 1 > text_end as i64 {
                self.inner_end = text_end;
            } else {
                self.inner_end = self.main.preceding(target_end_offset as i32 + 1);
            }
            // in case no break was found up to maxLen, find one afterwards
            if self.inner_start == self.inner_end {
                self.inner_end = self.main.following(target_end_offset as i32);
            }
            self.window_start = self.inner_start;
            self.window_end = self.inner_end;
        }
        if self.inner_end - self.inner_start > self.max_len {
            // the current split is too big, so starting from the current
            // term we try to find boundaries on the left first
            if offset - self.max_len > self.inner_start {
                self.inner_start = self.inner_start.max(self.inner.preceding(offset - self.max_len));
            }
            // and then we try to expand the passage to the right with the
            // remaining size
            let remaining = 0.max(self.max_len - (offset - self.inner_start));
            if offset + remaining < self.window_end {
                self.inner_end = self.window_end.min(self.inner.following(offset + remaining));
            }
        }
        self.last_preceding_offset = offset - 1;
        self.inner_start
    }

    fn following(&mut self, offset: i32) -> i32 {
        offset.max(self.inner_end)
    }
}

/// FragmentBuilderHelper.fixWeightedFragInfo: with broken analysis, the
/// phrases sorted by their first offset, the fragment starting at the
/// first of them at the latest.
fn fix_weighted_frag_info(mut info: vh::WeightedFragInfo) -> vh::WeightedFragInfo {
    if info.sub_infos.is_empty() {
        return info;
    }
    core_codec_lucene::sorter::intro_sort_slice(&mut info.sub_infos, |a, b| {
        a.terms_offsets[0].start_offset.cmp(&b.terms_offsets[0].start_offset)
    });
    info.start_offset = info.sub_infos[0].terms_offsets[0].start_offset.min(info.start_offset);
    info
}

/// OffsetsEnum.MultiOffsetsEnum: the head of each list taken in turn, the
/// least by (start offset, end offset, term) first; a tie keeps the
/// earlier list's.
fn merge_offsets(lists: Vec<Vec<OffsetMatch>>) -> Vec<OffsetMatch> {
    let key = |m: &OffsetMatch| (m.start_offset, m.end_offset, m.term.clone());
    let mut heads = vec![0usize; lists.len()];
    let mut out = Vec::with_capacity(lists.iter().map(Vec::len).sum());
    loop {
        let mut best: Option<usize> = None;
        for (i, list) in lists.iter().enumerate() {
            let Some(m) = list.get(heads[i]) else { continue };
            best = match best {
                Some(b) if key(&lists[b][heads[b]]) <= key(m) => Some(b),
                _ => Some(i),
            };
        }
        let Some(b) = best else { return out };
        out.push(lists[b][heads[b]].clone());
        heads[b] += 1;
    }
}

/// FastVectorHighlighter.getBoundaryScanner: CHARS unless asked.
fn fvh_boundary_scanner(o: &FieldOptions) -> Result<vh::BoundaryScanner, EsException> {
    Ok(match o.boundary_scanner.unwrap_or(BoundaryScanner::Chars) {
        BoundaryScanner::Sentence => {
            root_locale(o)?;
            vh::BoundaryScanner::BreakIterator(Box::new(crate::jdk_break::sentence()))
        }
        BoundaryScanner::Word => {
            root_locale(o)?;
            vh::BoundaryScanner::BreakIterator(Box::new(crate::jdk_break::word()))
        }
        BoundaryScanner::Chars => vh::BoundaryScanner::Simple { max_scan: o.boundary_max_scan, chars: o.boundary_chars.clone() },
    })
}

/// CustomFieldQuery.flatten: Elasticsearch's queries, before FieldQuery's
/// own cases.
fn custom_flatten(fl: &mut Flattener, q: &Query, boost: f32, out: &mut FlatSet) -> Result<bool, BoxErr> {
    let term = |field: &str, term: &[u8]| Query::Term { field: field.to_string(), term: term.to_vec() };
    match q {
        Query::Boost { query, boost: b } => fl.flatten(query, boost * b, out)?,
        Query::Span { query } => match vh::span_term(query) {
            Some((field, t)) => fl.lucene_flatten(&term(field, t), boost, out)?,
            None => return Ok(false),
        },
        Query::ConstantScore(inner) => fl.flatten(inner, boost, out)?,
        // a function score query's subquery
        Query::FunctionScore { query, .. } => fl.flatten(query, boost, out)?,
        Query::MultiPhrase { field, terms, positions, slop } => {
            // more than 16 terms: each term alone
            if terms.iter().map(Vec::len).sum::<usize>() > 16 {
                for t in terms.iter().flatten() {
                    fl.lucene_flatten(&term(field, t), 1.0, out)?;
                }
            } else {
                // every path down the positions' terms, a phrase each
                let mut idx = vec![0usize; terms.len()];
                convert_multi_phrase(fl, 0, &mut idx, field, terms, positions, *slop, out)?;
            }
        }
        Query::Synonym { field, terms } => {
            for t in terms {
                fl.flatten(&term(field, t), boost, out)?;
            }
        }
        // CombinedFieldQuery.getTerms: the fields by name (a TreeMap)
        // times the terms (sorted)
        Query::CombinedField { fields, terms } => {
            let mut names: Vec<&str> = fields.iter().map(|(f, _)| f.as_str()).collect();
            names.sort_unstable();
            names.dedup();
            let mut sorted: Vec<&Vec<u8>> = terms.iter().collect();
            sorted.sort();
            sorted.dedup();
            for f in names {
                for t in &sorted {
                    fl.flatten(&term(f, t), boost, out)?;
                }
            }
        }
        // ESToParentBlockJoinQuery: its child query
        Query::ToParentBlockJoin { child, .. } => fl.flatten(child, boost, out)?,
        _ => return Ok(false),
    }
    Ok(true)
}

/// CustomFieldQuery.convertMultiPhraseQuery: a PhraseQuery for each
/// choice of a term at each position, flattened with boost 1.
#[allow(clippy::too_many_arguments)]
fn convert_multi_phrase(
    fl: &mut Flattener,
    current: usize,
    idx: &mut Vec<usize>,
    field: &str,
    terms: &[Vec<Vec<u8>>],
    positions: &[i32],
    slop: i32,
    out: &mut FlatSet,
) -> Result<(), BoxErr> {
    if current == terms.len() {
        let phrase = Query::Phrase {
            field: field.to_string(),
            terms: idx.iter().enumerate().map(|(i, &j)| terms[i][j].clone()).collect(),
            positions: positions.to_vec(),
            slop,
        };
        return fl.flatten(&phrase, 1.0, out);
    }
    for i in 0..terms[current].len() {
        idx[current] = i;
        convert_multi_phrase(fl, current + 1, idx, field, terms, positions, slop, out)?;
    }
    Ok(())
}

/// The JDK break iterators are modelled for Locale.ROOT, which
/// boundary_scanner_locale gives when absent (or as Locale.forLanguageTag
/// of "" or "und"); another locale's instances are not.
fn root_locale(o: &FieldOptions) -> Result<(), EsException> {
    match o.boundary_scanner_locale.as_deref() {
        None | Some("" | "und") => Ok(()),
        Some(locale) => Err(EsException::not_supported(format!(
            "highlighting with the sentence or word break iterator of the locale [{locale}] (boundary_scanner_locale) is not \
             supported yet; only the root locale is"
        ))),
    }
}

fn highlight_failure(e: impl std::fmt::Display) -> EsException {
    EsException::not_supported(format!("highlighting this query is not supported yet: {e}"))
}

/// CustomUnifiedHighlighter.weightMatchesUnsupported: a script query
/// (cz's queries defined outside Lucene other than the ones it can
/// match are reported by the matches themselves).
/// A query this node builds against the reader (a custom query that does
/// not visit itself) is visited as its rewrite, the query Elasticsearch
/// would have built.
fn has_script_query(q: &Query, reader: &mut IndexReader) -> Result<bool, BoxErr> {
    let any = |qs: &mut dyn Iterator<Item = &Query>, reader: &mut IndexReader| -> Result<bool, BoxErr> {
        for q in qs {
            if has_script_query(q, reader)? {
                return Ok(true);
            }
        }
        Ok(false)
    };
    Ok(match q {
        Query::Bool { must, should, must_not, filter, .. } => any(&mut must.iter().chain(should).chain(must_not).chain(filter), reader)?,
        // FunctionScoreQuery.visit: its subquery
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } | Query::FunctionScore { query: inner, .. } => {
            has_script_query(inner, reader)?
        }
        Query::DisMax { disjuncts, .. } | Query::Covering { queries: disjuncts, .. } => any(&mut disjuncts.iter(), reader)?,
        // a runtime field's query consuming terms
        Query::Custom(c) if crate::runtime_fields::is_runtime_query(c) => crate::runtime_fields::consumes_terms(c),
        Query::Custom(c) if !EsTermHooks.visits_itself(c) => {
            let rewritten = c.0.rewrite(reader)?;
            has_script_query(&rewritten, reader)?
        }
        _ => false,
    })
}

/// CustomUnifiedHighlighter.weightMatchesUnsupported: a nested query
/// (an ESToParentBlockJoinQuery parent of a visited query), wherever it
/// sits, must_not clauses included.
fn has_nested_query(q: &Query) -> bool {
    match q {
        Query::ToParentBlockJoin { .. } => true,
        Query::Bool { must, should, must_not, filter, .. } => {
            must.iter().chain(should).chain(must_not).chain(filter).any(has_nested_query)
        }
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } | Query::FunctionScore { query: inner, .. } => {
            has_nested_query(inner)
        }
        Query::DisMax { disjuncts, .. } => disjuncts.iter().any(has_nested_query),
        _ => false,
    }
}

/// The unified highlighter's field matcher: with masked fields the
/// default (the field itself); else DefaultHighlighter.fieldMatcher, the
/// field itself when require_field_match, every field but _id (whose
/// terms are not UTF-8) when not.
fn term_field_matcher(name: &str, any_field: bool) -> impl Fn(&str) -> bool + '_ {
    move |f: &str| if any_field { f != "_id" } else { f == name }
}

/// CustomUnifiedHighlighter's extension points and the visits of
/// Elasticsearch's own query classes, for the term extraction mode.
struct EsTermHooks;

impl TermModeHooks for EsTermHooks {
    fn visits_itself(&self, q: &CustomQuery) -> bool {
        let a = q.0.as_any();
        a.is::<crate::blended_term_query::BlendedTermQuery>()
            || a.is::<crate::multi_phrase_prefix::MultiPhrasePrefixQuery>()
            || crate::runtime_fields::is_runtime_query(q)
    }

    fn visit_custom(&self, q: &CustomQuery, v: &mut dyn QueryVisitor) {
        let a = q.0.as_any();
        if let Some(b) = a.downcast_ref::<crate::blended_term_query::BlendedTermQuery>() {
            b.visit(v);
        } else if let Some(m) = a.downcast_ref::<crate::multi_phrase_prefix::MultiPhrasePrefixQuery>() {
            // the label: the query (its toString)
            m.visit(v, format!("{q:?}").as_bytes());
        } else {
            crate::runtime_fields::visit_query(q, v);
        }
    }

    /// SpanMultiTermQueryWrapper.visit of a span_multi rewritten with
    /// SpanBooleanQueryRewriteWithMaxClause
    fn visit_span_custom(&self, q: &SpanCustom, v: &mut dyn QueryVisitor) {
        if let Some(s) = q.0.as_any().downcast_ref::<crate::span_rewrite::SpanBooleanRewriteWithMaxClause>() {
            uh::visit_span_multi_term(v, &s.field, &s.terms, s.query_string.as_bytes());
        }
    }

    /// preSpanQueryRewrite: a MultiPhrasePrefixQuery's span query, a
    /// nested query's child
    fn pre_span_rewrite(&self, q: &Query) -> Option<Vec<Query>> {
        match q {
            Query::ToParentBlockJoin { child, .. } => Some(vec![(**child).clone()]),
            Query::Custom(c) => c
                .0
                .as_any()
                .downcast_ref::<crate::multi_phrase_prefix::MultiPhrasePrefixQuery>()
                .map(|m| vec![Query::Span { query: m.pre_span_rewrite().into() }]),
            _ => None,
        }
    }

    fn rewrite_span_custom(
        &self,
        q: &SpanCustom,
        terms: &mut dyn FnMut(&str, &TermSelector) -> Result<Vec<Vec<u8>>, BoxErr>,
    ) -> Option<Result<SpanQuery, BoxErr>> {
        let s = q.0.as_any().downcast_ref::<crate::span_rewrite::SpanBooleanRewriteWithMaxClause>()?;
        Some(terms(&s.field, &s.terms).and_then(|t| s.rewrite_terms(t)))
    }
}

/// Character.isWhitespace (Strings.hasText)
fn is_java_whitespace(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | '\u{1c}'..='\u{1f}')
        || (c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}'))
}

/// CustomPassageFormatter.format: each passage's text with its matches in
/// the tags (overlapping matches merged), the value separator as a
/// space, a trailing paragraph separator dropped, trimmed unless whole
/// values are highlighted; with each passage's score.
fn format(passages: &[Passage], content: &[u16], o: &FieldOptions) -> Vec<(String, f32)> {
    let encode = |s: &[u16]| -> String {
        let text = String::from_utf16_lossy(s);
        if o.html_encoder {
            core_codec_lucene::uhighlight::html_encode(&text)
        } else {
            text
        }
    };
    let mut out = Vec::with_capacity(passages.len());
    for passage in passages {
        let mut sb = String::new();
        let mut pos = passage.start_offset;
        let mut i = 0;
        while i < passage.matches.len() {
            let start = passage.matches[i].start_offset;
            sb.push_str(&encode(&content[pos as usize..start as usize]));
            let mut end = passage.matches[i].end_offset;
            // look ahead to expand 'end' past all overlapping
            while i + 1 < passage.matches.len() && passage.matches[i + 1].start_offset < end {
                i += 1;
                end = end.max(passage.matches[i].end_offset);
            }
            // in case match straddles past passage
            end = end.min(passage.end_offset);
            sb.push_str(&o.pre_tag);
            sb.push_str(&encode(&content[start as usize..end as usize]));
            sb.push_str(&o.post_tag);
            pos = end;
            i += 1;
        }
        let tail_end = pos.max(passage.end_offset);
        sb.push_str(&encode(&content[pos as usize..tail_end as usize]));
        let mut units: Vec<u16> = sb.encode_utf16().map(|c| if c == MULTIVAL_SEP_CHAR { b' ' as u16 } else { c }).collect();
        if units.last() == Some(&PARAGRAPH_SEPARATOR) {
            units.pop();
        }
        if o.number_of_fragments > 0 {
            // String.trim: the chars up to U+0020 at either end
            let start = units.iter().position(|&c| c > 0x20).unwrap_or(units.len());
            let end = units.iter().rposition(|&c| c > 0x20).map_or(start, |i| i + 1);
            units = units[start..end].to_vec();
        }
        out.push((String::from_utf16_lossy(&units), passage.score));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(json: &str) -> Result<HighlightRequest, String> {
        let node = es_data::json::parse(json.as_bytes()).unwrap();
        parse(&node).map_err(|e| {
            let mut s = format!("{}: {}", e.error_type, e.reason);
            let mut cause = e.caused_by.as_deref();
            while let Some(c) = cause {
                s.push_str(&format!(" / {}: {}", c.error_type, c.reason));
                cause = c.caused_by.as_deref();
            }
            s
        })
    }

    #[test]
    fn parses_the_section_and_its_fields() {
        let r = parse_str(r#"{"pre_tags":["<b>"],"post_tags":"</b>","fields":{"title":{"number_of_fragments":0},"body":{}}}"#).unwrap();
        assert_eq!(r.fields.len(), 2);
        assert_eq!(r.fields[0].options.number_of_fragments, Some(0));
        let r = parse_str(r#"{"fields":[{"a":{}},{"b":{"type":"unified"}}]}"#).unwrap();
        assert_eq!(r.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn reports_parse_failures_like_object_parser() {
        assert_eq!(
            parse_str(r#"{"fields":{"a":{"bogus":1}}}"#).unwrap_err(),
            "x_content_parse_exception: [1:25] [highlight] failed to parse field [fields] / x_content_parse_exception: [1:25] \
             [fields] failed to parse field [a] / x_content_parse_exception: [1:17] [highlight_field] unknown field [bogus]"
        );
        assert_eq!(
            parse_str(r#"{"number_of_fragments":-1}"#).unwrap_err(),
            "x_content_parse_exception: [1:24] [highlight] failed to parse field [number_of_fragments] / \
             illegal_argument_exception: [number_of_fragments] must not be negative"
        );
        assert_eq!(
            parse_str(r#"{"pre_tags":["<b>"]}"#).unwrap_err(),
            "parsing_exception: pre_tags are set but post_tags are not set"
        );
        assert_eq!(
            parse_str(r#"{"fields":[{"a":{},"b":{}}]}"#).unwrap_err(),
            "x_content_parse_exception: [1:20] [highlight] failed to parse field [fields] / x_content_parse_exception: [1:20] \
             [fields] can be a single object with any number of fields or an array where each entry is an object with a single field"
        );
    }

    #[test]
    fn force_source_is_declared_for_version_8_alone() {
        let body = r#"{"force_source":true,"fields":{"f":{"force_source":"false"}}}"#;
        assert_eq!(
            parse_str(body).unwrap_err(),
            "x_content_parse_exception: [1:2] [highlight] unknown field [force_source]"
        );
        let _version = crate::media_type::RestApiVersionScope::enter(Some(8));
        es_data::header_warning::take_warnings();
        let r = parse_str(body).unwrap();
        assert_eq!(r.fields.len(), 1);
        let unused = "Deprecated field [force_source] used, this field is unused and will be removed entirely";
        assert_eq!(
            es_data::header_warning::take_warnings(),
            [
                es_data::header_warning::format_warning(&format!("[highlight][1:17] {unused}")),
                es_data::header_warning::format_warning(&format!("[highlight_field][1:52] {unused}")),
            ]
        );
        assert_eq!(
            parse_str(r#"{"force_source":{}}"#).unwrap_err(),
            "x_content_parse_exception: [1:17] [highlight] force_source doesn't support values of type: START_OBJECT"
        );
    }

    #[test]
    fn formats_passages_with_tags() {
        use core_codec_lucene::uhighlight::OffsetMatch;
        let content: Vec<u16> = " a quick fox\u{0}".encode_utf16().collect();
        let m = |s: i32, e: i32| OffsetMatch { start_offset: s, end_offset: e, term: Vec::new(), freq: 1 };
        let passage = Passage { start_offset: 0, end_offset: 13, score: 1.0, matches: vec![m(3, 8), m(5, 12)] };
        let options = FieldOptions {
            pre_tag: "<em>".into(),
            post_tag: "</em>".into(),
            pre_tags: vec!["<em>".into()],
            post_tags: vec!["</em>".into()],
            score_ordered: false,
            fragment_size: 100,
            number_of_fragments: 5,
            html_encoder: false,
            require_field_match: true,
            boundary_scanner: None,
            boundary_scanner_locale: None,
            highlighter_type: None,
            fragmenter: None,
            no_match_size: 0,
            max_analyzed_offset: None,
            matched_fields: None,
            fragment_offset: -1,
            boundary_chars: DEFAULT_BOUNDARY_CHARS.to_vec(),
            boundary_max_scan: DEFAULT_MAX_SCAN,
            phrase_limit: DEFAULT_PHRASE_LIMIT,
            highlight_query: None,
        };
        assert_eq!(format(&[passage], &content, &options), vec![("a <em>quick fox</em>".to_string(), 1.0)]);
    }
}
