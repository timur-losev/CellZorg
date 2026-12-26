// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/SearchService.java (canMatch, queryStillMatchesAfterRewrite, canRewriteToMatchNone)
//   action/search/TransportSearchAction.java (shouldPreFilterSearchShards, adjustSearchType)
//   action/search/CanMatchPreFilterSearchPhase.java (getResult)
//   index/query/{AbstractQueryBuilder,BoolQueryBuilder,TermQueryBuilder,TermsQueryBuilder,RangeQueryBuilder,
//     ExistsQueryBuilder,IdsQueryBuilder,MatchQueryBuilder,MatchPhraseQueryBuilder,ConstantScoreQueryBuilder,
//     PrefixQueryBuilder,WildcardQueryBuilder,Rewriteable}.java,
//     search/vectors/KnnVectorQueryBuilder.java (the rewrites), search/internal/ShardSearchRequest.java
//     (RequestRewritable, parseAliasFilter), index/mapper/DateFieldMapper.java (isFieldWithinQuery)
//   index/mapper/{ConstantFieldType,IndexFieldMapper,IndexModeFieldMapper}.java (matches),
//     index/query/SearchIndexNameMatcher.java, transport/RemoteClusterAware.java (splitIndexName)
//
// The can_match pre-filter. Before the query phase, the coordinator asks
// each shard whether the request can match anything there, and leaves out
// the shards that cannot (`_shards.skipped`). It runs only when
// shouldPreFilterSearchShards says so: a query-then-fetch search (a knn
// section makes it DFS) of more shards than pre_filter_shard_size (128,
// or 1 when a field is the primary sort or an index is write-blocked),
// whose query can rewrite to match_none or whose primary sort is a field.
//
// A shard answers by rewriting the request, as SearchService.canMatch
// does: first against the index metadata (the mapping), then against a
// searcher of the shard. The shard can match unless the filter of the
// aliases it was reached through, or the query, rewrites to match_none; a
// shard with a refresh pending (search idle) always can, and so does one
// whose rewrite fails. The query was rewritten on the coordinator before
// (with no mapping), which decides whether it can rewrite to match_none at
// all: a query that became match_all cannot.
//
// The rewrites, per query: `bool` (no clause: match_all; a mandatory
// clause that is match_none, or a must_not clause that is match_all:
// match_none; only should clauses, all match_none: match_none), `terms`
// with no values and `ids` with no ids (match_none in every context),
// `knn` with a filter that is match_none; against the mapping, `term`,
// `terms`, `prefix`, `wildcard` and `exists` on a field it does not have
// (match_none; `match`
// and `match_phrase` turn into a term query only under a keyword
// analyzer, which leaves a mapped field mapped), and the same four term
// queries on the constant fields `_index` and `_index_mode` (match_all
// or match_none, by the index's name or mode); against a searcher,
// `range` on an unmapped field or on a date field whose values on the
// shard (its points) lie outside the range, and `ids` on an index with no
// mapping at all. Each QueryBuilder.doRewrite rewrites its clauses
// recursively, so one pass reaches the fixpoint Rewriteable.rewrite loops
// for. What a rewrite yields matters here only as match_all, match_none
// or anything else.
//
// The execution order CanMatchPreFilterSearchPhase gives the remaining
// shards (by the primary sort field's range) is a JVM-side scheduling
// choice; results are merged by shard index, which follows the natural
// order of the remaining shards.

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::segment_writer::sortable_bytes_to_long;
use es_data::glob::glob_match;
use serde_json::Value;

use crate::dsl::{self, FieldKind, FieldTypes, Relation};
use crate::indices_options::IndicesOptions;
use crate::resolver::{concrete_index_names, Project};

/// What a query rewrites to, as far as can_match reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rewritten {
    MatchAll,
    MatchNone,
    Other,
}

use Rewritten::{MatchAll, MatchNone, Other};

/// A rewrite that failed (a range bound that does not parse, an unreadable
/// shard): SearchService.canMatch then answers that the shard can match.
#[derive(Debug)]
pub struct Failed;

type Rewrite = Result<Rewritten, Failed>;

/// An index as its rewrite contexts see it.
pub struct IndexContext<'a> {
    /// the mapping's field types
    pub types: &'a FieldTypes<'a>,
    /// the mapping (whether a date field is indexed or has doc values)
    pub mapping: &'a es_data::mapping::Mapping,
    /// MappingLookup.hasMappings: the index has a mapping at all
    pub has_mappings: bool,
    /// what the constant field types match (None: they stay as they are)
    pub constants: Option<Constants<'a>>,
}

/// The values of an index's constant field types (ConstantFieldType):
/// `_index` matches its name, resolving a pattern as an index expression
/// over the project; `_index_mode` matches its mode's name.
pub struct Constants<'a> {
    pub index: &'a str,
    pub mode: &'static str,
    pub project: &'a Project,
}

/// IndexMode.getName of an index's `index.mode` setting (standard when
/// unset).
pub fn index_mode_name(setting: Option<String>) -> &'static str {
    setting.and_then(|m| es_index::settings::index_mode_from_string(&m).ok()).map_or("standard", |m| m.name())
}

/// The QueryRewriteContext a rewrite runs in, by what it converts to
/// (AbstractQueryBuilder.doRewrite).
pub enum Context<'a> {
    /// the coordinator's, without mappings: only the rewrites every
    /// context runs
    Coordinator,
    /// IndexService.newQueryRewriteContext (doIndexMetadataRewrite)
    IndexMetadata(&'a IndexContext<'a>),
    /// a SearchExecutionContext over a shard's searcher (doSearchRewrite)
    Search(&'a IndexContext<'a>, &'a IndexReader),
}

impl<'a> Context<'a> {
    fn index(&self) -> Option<&IndexContext<'a>> {
        match self {
            Context::Coordinator => None,
            Context::IndexMetadata(index) | Context::Search(index, _) => Some(index),
        }
    }
}

/// The query of a search request (RestSearchAction: `q` replaces the
/// body's query).
pub enum SourceQuery<'a> {
    None,
    /// the `q` parameter: a query_string query, which never rewrites
    QueryString,
    Dsl(&'a Value),
}

/// SearchService.canRewriteToMatchNone over the request as the coordinator
/// rewrote it: a query is given and did not become match_all. (No
/// aggregation served here must visit every document, and suggesters are
/// not served.)
pub fn can_rewrite_to_match_none(query: &SourceQuery) -> bool {
    match query {
        SourceQuery::None => false,
        SourceQuery::QueryString => true,
        SourceQuery::Dsl(q) => rewrite(q, &Context::Coordinator).map_or(true, |r| r != MatchAll),
    }
}

/// SearchService.queryStillMatchesAfterRewrite in one context: the filter
/// of the aliases (one alias's filter, or several as the should clauses of
/// a bool: ShardSearchRequest.parseAliasFilter) must not rewrite to
/// match_none, nor the query, when it can rewrite at all.
pub fn query_still_matches(query: &SourceQuery, alias_filters: Option<&[Value]>, ctx: &Context) -> Result<bool, Failed> {
    if let Some(filters) = alias_filters {
        let filter = match filters {
            [one] => rewrite(one, ctx)?,
            several => rewrite_bool(&serde_json::json!({ "should": several }), ctx)?,
        };
        if filter == MatchNone {
            return Ok(false);
        }
    }
    Ok(match query {
        SourceQuery::None | SourceQuery::QueryString => true,
        SourceQuery::Dsl(q) => rewrite(q, ctx)? != MatchNone,
    })
}

/// QueryBuilder.rewrite to its fixpoint. The request was parsed before the
/// first rewrite (TransportSearchAction), so a shape this does not know is
/// a query that rewrites to itself.
pub fn rewrite(query: &Value, ctx: &Context) -> Rewrite {
    let Some((name, body)) = single_entry(query) else {
        return Ok(Other);
    };
    match name {
        "match_all" => Ok(MatchAll),
        "match_none" => Ok(MatchNone),
        "bool" => rewrite_bool(body, ctx),
        // TermQueryBuilder, PrefixQueryBuilder, WildcardQueryBuilder
        // .doIndexMetadataRewrite
        "term" | "prefix" | "wildcard" => {
            let Some((field, spec)) = single_entry(body) else {
                return Ok(Other);
            };
            if let Some((pattern, case_insensitive)) = constant_pattern(name, spec) {
                if let Some(matches) = constant_matches(field, &pattern, case_insensitive, ctx)? {
                    return Ok(if matches { MatchAll } else { MatchNone });
                }
            }
            Ok(unmapped_to_none(field, ctx))
        }
        "terms" => rewrite_terms(body, ctx),
        "range" => rewrite_range(body, ctx),
        "exists" => rewrite_exists(body, ctx),
        "ids" => Ok(rewrite_ids(body, ctx)),
        "knn" => rewrite_knn(body, ctx),
        // ConstantScoreQueryBuilder.doRewrite: a filter that matches
        // nothing is the query; anything else stays a constant_score
        "constant_score" => Ok(match body.as_object().and_then(|o| o.get("filter")) {
            Some(filter) if rewrite(filter, ctx)? == MatchNone => MatchNone,
            _ => Other,
        }),
        // match, match_phrase: a keyword analyzer turns them into a term
        // query, of a field that is then mapped; every other query keeps
        // AbstractQueryBuilder's rewrite to itself
        _ => Ok(Other),
    }
}

/// The one member of an object (a query's name, a field query's field).
fn single_entry(v: &Value) -> Option<(&str, &Value)> {
    let o = v.as_object()?;
    if o.len() != 1 {
        return None;
    }
    o.iter().next().map(|(k, v)| (k.as_str(), v))
}

/// A bool clause list: one query or an array of them.
fn clauses(v: Option<&Value>) -> Vec<&Value> {
    match v {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().collect(),
        Some(one) => vec![one],
    }
}

/// BoolQueryBuilder.doRewrite, in every context.
fn rewrite_bool(body: &Value, ctx: &Context) -> Rewrite {
    let Some(o) = body.as_object() else {
        return Ok(Other);
    };
    let rewrite_all = |key: &str| clauses(o.get(key)).into_iter().map(|q| rewrite(q, ctx)).collect::<Result<Vec<_>, _>>();
    let must = rewrite_all("must")?;
    let must_not = rewrite_all("must_not")?;
    let filter = rewrite_all("filter")?;
    let should = rewrite_all("should")?;
    if must.len() + must_not.len() + filter.len() + should.len() == 0 {
        return Ok(MatchAll);
    }
    // only optional clauses, each match_none
    if must.is_empty() && filter.is_empty() && must_not.is_empty() && should.iter().all(|r| *r == MatchNone) {
        return Ok(MatchNone);
    }
    if must.contains(&MatchNone) || filter.contains(&MatchNone) || must_not.contains(&MatchAll) {
        return Ok(MatchNone);
    }
    Ok(Other)
}

/// The pattern a term-level query hands a constant field type: the term
/// (ConstantFieldType.internalTermQuery), the prefix followed by `*`
/// (prefixQuery) or the wildcard pattern (wildcardQuery), each as Java's
/// toString prints the value, with the query's case_insensitive flag.
fn constant_pattern(query: &str, spec: &Value) -> Option<(String, bool)> {
    let (value, case_insensitive) = match spec {
        Value::Object(o) => {
            let value = match query {
                "wildcard" => o.get("value").or_else(|| o.get("wildcard")),
                _ => o.get("value"),
            };
            (value?, o.get("case_insensitive").and_then(Value::as_bool).unwrap_or(false))
        }
        v => (v, false),
    };
    let text = java_to_string(value)?;
    Some(if query == "prefix" { (format!("{text}*"), case_insensitive) } else { (text, case_insensitive) })
}

/// Object.toString of a parsed term value: a string, a number or a
/// boolean.
fn java_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) if n.is_f64() => n.as_f64().map(es_data::java_fmt::java_double),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The field is a constant field type the context can evaluate.
fn is_constant(field: &str, ctx: &Context) -> bool {
    (field == "_index" || field == "_index_mode") && ctx.index().is_some_and(|i| i.constants.is_some())
}

/// ConstantFieldType.matches, for the index the context describes:
/// IndexFieldType lower-cases a case-insensitive pattern and resolves it
/// as an index expression (SearchIndexNameMatcher), IndexModeFieldType
/// simple-matches the mode's name. None when the field is no constant
/// field or the context has no index; a pattern that fails to resolve is
/// a failed rewrite.
fn constant_matches(field: &str, pattern: &str, case_insensitive: bool, ctx: &Context) -> Result<Option<bool>, Failed> {
    let Some(c) = ctx.index().and_then(|i| i.constants.as_ref()) else {
        return Ok(None);
    };
    match field {
        "_index" if case_insensitive => index_name_matches(c, &pattern.to_ascii_lowercase()).map(Some),
        "_index" => index_name_matches(c, pattern).map(Some),
        "_index_mode" if case_insensitive => Ok(Some(glob_match(&pattern.to_lowercase(), &c.mode.to_lowercase()))),
        "_index_mode" => Ok(Some(glob_match(pattern, c.mode))),
        _ => Ok(None),
    }
}

/// SearchIndexNameMatcher.test on the local cluster: a pattern naming a
/// remote cluster (RemoteClusterAware.splitIndexName: a colon that is not
/// a `::` selector, outside date math) matches no local index; the others
/// resolve with lenientExpandOpen, and match when they reach this index.
fn index_name_matches(c: &Constants, pattern: &str) -> Result<bool, Failed> {
    index_expression_matches(c.project, c.index, pattern).map_err(|_| Failed)
}

/// SearchIndexNameMatcher.test for the local index `index`, its failures
/// as thrown (RemoteClusterAware.splitIndexName's, the resolver's).
pub(crate) fn index_expression_matches(project: &Project, index: &str, pattern: &str) -> Result<bool, es_index::errors::EsException> {
    if !(pattern.is_empty() || pattern.starts_with('<') || pattern.starts_with("-<")) {
        match pattern.find(':') {
            Some(0) => {
                return Err(es_index::errors::EsException::illegal_argument(format!(
                    "index name [{pattern}] is invalid because the remote part is empty"
                )))
            }
            Some(i) if !pattern[i..].starts_with("::") => return Ok(false),
            _ => {}
        }
    }
    let names = concrete_index_names(project, IndicesOptions::LENIENT_EXPAND_OPEN, true, &[pattern.to_string()])?;
    Ok(names.iter().any(|n| glob_match(n, index)))
}

/// TermQueryBuilder / TermsQueryBuilder.doIndexMetadataRewrite: a field the
/// mapping does not have matches nothing (with
/// index.query.parse.allow_unmapped_fields false getFieldType fails
/// instead: left to the shard's query, which fails the same way).
fn unmapped_to_none(field: &str, ctx: &Context) -> Rewritten {
    match ctx.index() {
        Some(index) if index.types.kind(field) == FieldKind::Unmapped && index.types.limits().allow_unmapped_fields => MatchNone,
        _ => Other,
    }
}

/// TermsQueryBuilder.doRewrite (no values: match_none, in every context),
/// then its index metadata rewrite.
fn rewrite_terms(body: &Value, ctx: &Context) -> Rewrite {
    let Some(o) = body.as_object() else {
        return Ok(Other);
    };
    let mut fields = o.iter().filter(|(k, _)| k.as_str() != "boost" && k.as_str() != "_name");
    let (Some((field, values)), None) = (fields.next(), fields.next()) else {
        return Ok(Other);
    };
    if values.as_array().is_some_and(|v| v.is_empty()) {
        return Ok(MatchNone);
    }
    // ConstantFieldType.innerTermsQuery: one matching value is enough (a
    // terms lookup has no values yet)
    if let (Value::Array(values), true) = (values, is_constant(field, ctx)) {
        for v in values {
            let Some(text) = java_to_string(v) else {
                return Ok(Other);
            };
            if constant_matches(field, &text, false, ctx)? == Some(true) {
                return Ok(MatchAll);
            }
        }
        return Ok(MatchNone);
    }
    Ok(unmapped_to_none(field, ctx))
}

/// RangeQueryBuilder.doSearchRewrite: match_none when getRelation finds
/// the shard's values disjoint from the range (an unmapped field always
/// is; MappedFieldType.isFieldWithinQuery answers INTERSECTS for every
/// type but date).
fn rewrite_range(body: &Value, ctx: &Context) -> Rewrite {
    let Context::Search(index, reader) = ctx else {
        return Ok(Other);
    };
    let Some((field, spec)) = single_entry(body) else {
        return Ok(Other);
    };
    let relation = match index.types.kind(field) {
        FieldKind::Unmapped if !index.types.limits().allow_unmapped_fields => Relation::Intersects,
        FieldKind::Unmapped => Relation::Disjoint,
        FieldKind::Date(formatter, resolution) => date_relation(field, spec, formatter, resolution, index, reader)?,
        _ => Relation::Intersects,
    };
    Ok(if relation == Relation::Disjoint { MatchNone } else { Other })
}

/// DateFieldType.isFieldWithinQuery(IndexReader, ...): a field with doc
/// values but no points spans the global bounds of its doc-values skippers
/// (a shard without segments matches nothing; one whose segments have no
/// skipper keeps the empty bounds, which every range contains), or, without
/// a skip index, has no quick check; otherwise the shard's values span its
/// points' bounds, and a shard without points matches nothing.
fn date_relation(
    field: &str,
    spec: &Value,
    formatter: &es_data::date::DateFormatter,
    resolution: es_data::date::Resolution,
    index: &IndexContext,
    reader: &IndexReader,
) -> Result<Relation, Failed> {
    // IndexType.hasPointsMetadata, hasDocValuesSkipper: the skippers of
    // index.mapping.use_doc_values_skipper on a field without points, and
    // a time_series index's @timestamp
    let m = index.mapping;
    let (points, skipper, doc_values) =
        m.lookup(field).map_or((true, false, true), |f| (m.indexes_terms_or_points(f), m.doc_values_skip_index(f), f.doc_values));
    if !points && doc_values {
        if !skipper {
            return Ok(Relation::Intersects);
        }
        if reader.leaves.is_empty() {
            return Ok(Relation::Disjoint);
        }
        let (mut min, mut max) = (i64::MAX, i64::MIN);
        for leaf in &reader.leaves {
            if let Some(skipper) = leaf.seg.dv_skipper(field).map_err(|_| Failed)? {
                min = min.min(skipper.min_value);
                max = max.max(skipper.max_value);
            }
        }
        return dsl::date_range_relation(spec, formatter, resolution, min, max).map_err(|_| Failed);
    }
    let Some((min, max)) = reader.point_bounds(field).map_err(|_| Failed)? else {
        return Ok(Relation::Disjoint);
    };
    dsl::date_range_relation(spec, formatter, resolution, sortable_bytes_to_long(&min), sortable_bytes_to_long(&max))
        .map_err(|_| Failed)
}

/// ExistsQueryBuilder.doIndexMetadataRewrite: no mapped field matches the
/// name or pattern, nor (an object) the pattern under it.
fn rewrite_exists(body: &Value, ctx: &Context) -> Rewrite {
    let Some(index) = ctx.index() else {
        return Ok(Other);
    };
    let Some(field) = body.get("field").and_then(Value::as_str) else {
        return Ok(Other);
    };
    let mut names = index.types.matching_field_names(field).map_err(|_| Failed)?;
    if names.is_empty() {
        names = index.types.matching_field_names(&format!("{field}.*")).map_err(|_| Failed)?;
    }
    Ok(if names.is_empty() { MatchNone } else { Other })
}

/// IdsQueryBuilder.doRewrite: no ids match nothing in any context, nor
/// does any id in a search context over an index without a mapping.
fn rewrite_ids(body: &Value, ctx: &Context) -> Rewritten {
    match body.get("values") {
        None => return MatchNone,
        Some(Value::Array(ids)) if ids.is_empty() => return MatchNone,
        Some(Value::Array(_)) => {}
        Some(_) => return Other,
    }
    match ctx {
        Context::Search(index, _) if !index.has_mappings => MatchNone,
        _ => Other,
    }
}

/// KnnVectorQueryBuilder.doRewrite: a filter that rewrites to match_none
/// makes the query match_none, in every context.
fn rewrite_knn(body: &Value, ctx: &Context) -> Rewrite {
    for filter in clauses(body.get("filter")) {
        if rewrite(filter, ctx)? == MatchNone {
            return Ok(MatchNone);
        }
    }
    Ok(Other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::{ExistsVia, FieldMap, MappedField};
    use serde_json::json;

    fn kinds() -> FieldMap {
        let mut m = FieldMap::new();
        m.insert("k".into(), MappedField::new(FieldKind::Keyword, ExistsVia::FieldExists));
        m.insert("obj.x".into(), MappedField::new(FieldKind::Keyword, ExistsVia::FieldExists));
        m
    }

    fn metadata(q: Value) -> Rewritten {
        let m = kinds();
        let types = FieldTypes::Mapping(&m);
        let mapping = es_data::mapping::Mapping::parse(&json!({})).unwrap();
        let index = IndexContext { types: &types, mapping: &mapping, has_mappings: true, constants: None };
        rewrite(&q, &Context::IndexMetadata(&index)).unwrap()
    }

    fn coordinator(q: Value) -> Rewritten {
        rewrite(&q, &Context::Coordinator).unwrap()
    }

    #[test]
    fn bool_rewrites() {
        assert_eq!(coordinator(json!({"bool": {}})), MatchAll);
        assert_eq!(coordinator(json!({"bool": {"must": {"match_all": {}}}})), Other);
        assert_eq!(coordinator(json!({"bool": {"must_not": [{"bool": {}}]}})), MatchNone);
        assert_eq!(coordinator(json!({"bool": {"filter": [{"match_none": {}}], "should": [{"match_all": {}}]}})), MatchNone);
        assert_eq!(coordinator(json!({"bool": {"should": [{"match_none": {}}, {"ids": {"values": []}}]}})), MatchNone);
        // a should clause beside a mandatory one is not considered
        assert_eq!(coordinator(json!({"bool": {"must": [{"match_all": {}}], "should": [{"match_none": {}}]}})), Other);
        assert_eq!(coordinator(json!({"bool": {"must_not": [{"match_none": {}}]}})), Other);
    }

    #[test]
    fn coordinator_rewrites_need_no_mapping() {
        assert_eq!(coordinator(json!({"terms": {"k": [], "boost": 2}})), MatchNone);
        assert_eq!(coordinator(json!({"ids": {"values": []}})), MatchNone);
        assert_eq!(coordinator(json!({"term": {"nope": "x"}})), Other);
        assert_eq!(coordinator(json!({"exists": {"field": "nope"}})), Other);
        assert_eq!(coordinator(json!({"knn": {"field": "v", "filter": [{"terms": {"k": []}}]}})), MatchNone);
        assert!(!can_rewrite_to_match_none(&SourceQuery::Dsl(&json!({"bool": {}}))));
        assert!(!can_rewrite_to_match_none(&SourceQuery::Dsl(&json!({"match_all": {"boost": 2}}))));
        assert!(can_rewrite_to_match_none(&SourceQuery::Dsl(&json!({"term": {"k": "x"}}))));
        assert!(can_rewrite_to_match_none(&SourceQuery::QueryString));
        assert!(!can_rewrite_to_match_none(&SourceQuery::None));
    }

    #[test]
    fn metadata_rewrites() {
        assert_eq!(metadata(json!({"term": {"nope": "x"}})), MatchNone);
        assert_eq!(metadata(json!({"term": {"k": {"value": "x"}}})), Other);
        assert_eq!(metadata(json!({"term": {"_id": "1"}})), Other);
        assert_eq!(metadata(json!({"terms": {"nope": ["a"]}})), MatchNone);
        assert_eq!(metadata(json!({"exists": {"field": "nope"}})), MatchNone);
        assert_eq!(metadata(json!({"exists": {"field": "obj"}})), Other);
        assert_eq!(metadata(json!({"exists": {"field": "o*"}})), Other);
        assert_eq!(metadata(json!({"match": {"nope": "x"}})), Other);
        // a range rewrites only against a searcher
        assert_eq!(metadata(json!({"range": {"nope": {"gte": 1}}})), Other);
        assert_eq!(metadata(json!({"bool": {"should": [{"term": {"nope": 1}}, {"exists": {"field": "zz"}}]}})), MatchNone);
    }

    #[test]
    fn alias_filters_and_query() {
        let m = kinds();
        let types = FieldTypes::Mapping(&m);
        let mapping = es_data::mapping::Mapping::parse(&json!({})).unwrap();
        let index = IndexContext { types: &types, mapping: &mapping, has_mappings: true, constants: None };
        let ctx = Context::IndexMetadata(&index);
        let none = json!({"term": {"nope": "x"}});
        let some = json!({"term": {"k": "x"}});
        assert!(!query_still_matches(&SourceQuery::None, Some(&[none.clone()]), &ctx).unwrap());
        assert!(query_still_matches(&SourceQuery::None, Some(&[none.clone(), some.clone()]), &ctx).unwrap());
        assert!(!query_still_matches(&SourceQuery::None, Some(&[none.clone(), none.clone()]), &ctx).unwrap());
        assert!(!query_still_matches(&SourceQuery::Dsl(&none), None, &ctx).unwrap());
        assert!(query_still_matches(&SourceQuery::QueryString, None, &ctx).unwrap());
        assert!(query_still_matches(&SourceQuery::Dsl(&json!({"bool": {}})), None, &ctx).unwrap());
    }
}
