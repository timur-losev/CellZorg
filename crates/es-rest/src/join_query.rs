// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/parent-join/src/main/java/org/elasticsearch/join/:
//   query/ParentIdQueryBuilder.java (fromXContent, doToQuery)
//   query/HasChildQueryBuilder.java (fromXContent, minMaxChildren, doToQuery,
//     LateParsingQuery)
//   query/HasParentQueryBuilder.java (fromXContent, doToQuery)
//   mapper/Joiner.java (getJoiner, filter, parentFilter, childrenFilter,
//     parentJoinField, childJoinField)
//   query/ParentChildInnerHitContextBuilder.java (doBuild, and
//     JoinFieldInnerHitSubContext.topDocs, which search.rs ports as
//     render_join_inner_hits)
// and, for the profiled names of the joins, apache/lucene 10.5.2
// lucene/join/src/java/org/apache/lucene/search/join/
// {GlobalOrdinalsQuery,GlobalOrdinalsWithScoreQuery}.java (toString;
// Apache-2.0, notice in THIRD_PARTY_LICENSES.md)
//
// The joining queries of parent-join. A child document holds its parent's
// id in `<join>#<parent type>`, a parent document its own id there:
// has_child joins the matching children to their parents through that
// field, has_parent the matching parents to their children, and
// parent_id finds the children of one parent by it.

use std::collections::BTreeMap;
use std::sync::Arc;

use core_codec_lucene::global_ordinals_join::JoinShape;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::search::{CustomQuery, Query, ReaderRewrite, ScoreMode};
use serde_json::Value;

use crate::dsl::{boost_value, check_boost, err, name_text, named, parse_query_in, unsupported, value_to_string, Cx, DslError, FieldTypes};

/// HasChildQueryBuilder.DEFAULT_MIN_CHILDREN / DEFAULT_MAX_CHILDREN
const DEFAULT_MIN_CHILDREN: i32 = 1;
const DEFAULT_MAX_CHILDREN: i32 = i32::MAX;

/// The index's Joiner: its join field and relations (each parent with its
/// children, in their HashSet's order), from the join field's mapping.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JoinInfo {
    pub field: String,
    pub relations: Vec<(String, Vec<String>)>,
}

impl JoinInfo {
    fn parent_of(&self, child: &str) -> Option<&str> {
        self.relations.iter().find(|(_, c)| c.iter().any(|c| c == child)).map(|(p, _)| p.as_str())
    }

    fn children_of(&self, parent: &str) -> Option<&[String]> {
        self.relations.iter().find(|(p, _)| p == parent).map(|(_, c)| c.as_slice())
    }

    /// Joiner.filter: the documents of a relation
    fn filter(&self, relation: &str) -> Query {
        Query::Term { field: self.field.clone(), term: relation.as_bytes().to_vec() }
    }

    /// Joiner.parentJoinField / childJoinField: `<join>#<parent type>`
    fn join_field(&self, parent: &str) -> String {
        es_data::mapping::join::parent_id_field(&self.field, parent)
    }
}

/// HasChildQueryBuilder.LateParsingQuery: JoinUtil.createJoinQuery over
/// the shard's reader once the search rewrites it (an IndexSearcher of
/// its own: no query cache, the shard's statistics).
#[derive(Debug)]
struct LateParsingQuery {
    to: Query,
    inner: Query,
    min_children: i32,
    max_children: i32,
    join_field: String,
    score_mode: ScoreMode,
}

impl ReaderRewrite for LateParsingQuery {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        core_codec_lucene::global_ordinals_join::create_join_query(
            reader,
            &self.join_field,
            &self.inner,
            &self.to,
            crate::search::ES_DEFAULT_SIMILARITY,
            self.score_mode,
            self.min_children,
            self.max_children,
        )
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<LateParsingQuery>().is_some_and(|o| {
            o.min_children == self.min_children
                && o.max_children == self.max_children
                && o.to == self.to
                && o.inner == self.inner
                && o.join_field == self.join_field
                && o.score_mode == self.score_mode
        })
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// XContentParser.booleanValue of a value token
fn boolean(name: &str, key: &str, v: &Value) -> Result<bool, DslError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::String(s) if s == "true" || s == "false" => Ok(s == "true"),
        other => Err(unsupported(format!("[{name}] a [{key}] of [{other}] is not supported yet"))),
    }
}

/// XContentParser.intValue(coerce) of a value token
fn int_value(name: &str, key: &str, v: &Value) -> Result<i32, DslError> {
    let n = match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    match n.and_then(|n| i32::try_from(n).ok()) {
        Some(n) => Ok(n),
        None => Err(unsupported(format!("[{name}] a [{key}] of [{v}] is not supported yet"))),
    }
}

/// NestedQueryBuilder.parseScoreMode
fn score_mode(v: &Value) -> Result<ScoreMode, DslError> {
    Ok(match value_to_string(v)?.as_str() {
        "none" => ScoreMode::None,
        "min" => ScoreMode::Min,
        "max" => ScoreMode::Max,
        "avg" => ScoreMode::Avg,
        "sum" => ScoreMode::Total,
        other => return Err(err("illegal_argument_exception", format!("No score mode for child query [{other}] found"))),
    })
}

/// The index's join field (Joiner.getJoiner), if it has one.
fn joiner<'a>(types: &'a FieldTypes<'_>) -> Option<&'a JoinInfo> {
    let FieldTypes::Mapping(m) = types;
    m.join.as_ref()
}

/// ParentIdQueryBuilder.fromXContent, then doToQuery: the children of a
/// type with the parent's id, the type as a filter.
pub(crate) fn parse_parent_id(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    const NAME: &str = "parent_id";
    let obj = body.as_object().ok_or_else(|| err("parsing_exception", "[parent_id] query malformed, no start_object after query name"))?;
    let (mut ty, mut id, mut ignore_unmapped, mut boost, mut query_name) = (None, None, false, 1.0f32, None);
    for (key, v) in obj {
        if v.is_object() || v.is_array() {
            return Err(err("parsing_exception", format!("[{NAME}] query does not support [{key}]")));
        }
        match key.as_str() {
            "type" => ty = Some(value_to_string(v)?),
            "id" => id = Some(value_to_string(v)?),
            "ignore_unmapped" => ignore_unmapped = boolean(NAME, key, v)?,
            "boost" => boost = boost_value(NAME, v)?,
            "_name" => query_name = Some(name_text(NAME, v)?),
            other => return Err(err("parsing_exception", format!("[{NAME}] query does not support [{other}]"))),
        }
    }
    let ty = ty.ok_or_else(|| err("illegal_argument_exception", "[parent_id] requires 'type' field"))?;
    let id = id.ok_or_else(|| err("illegal_argument_exception", "[parent_id] requires 'id' field"))?;
    check_boost(NAME, body, boost)?;
    types.check_expensive(crate::dsl::expensive::joining)?;
    let FieldTypes::Mapping(m) = types;
    let q = match joiner(types) {
        None if ignore_unmapped => Query::MatchNone,
        None => {
            return Err(err("query_shard_exception", format!("[{NAME}] no join field found for index [{}]", m.index_name)));
        }
        Some(j) => match j.parent_of(&ty) {
            None if ignore_unmapped => Query::MatchNone,
            None => return Err(err("query_shard_exception", format!("[{NAME}] no relation found for child [{ty}]"))),
            Some(parent) => Query::Bool {
                must: vec![Query::Term { field: j.join_field(parent), term: id.into_bytes() }],
                should: Vec::new(),
                must_not: Vec::new(),
                // a child of another type with the same parent id would
                // match otherwise
                filter: vec![j.filter(&ty)],
                minimum_should_match: 0,
            },
        },
    };
    named(cx, NAME, query_name, Query::boosted(q, boost))
}

/// The options shared by has_child and has_parent.
struct JoinOptions<'a> {
    ty: Option<String>,
    query: Option<&'a Value>,
    ignore_unmapped: bool,
    boost: f32,
    query_name: Option<String>,
    inner_hit: Option<crate::inner_hits::InnerHitOptions>,
}

/// The inner query, built with the inner hits found in it set apart; then
/// extractInnerHitBuilders: with inner hits of its own, the query's
/// definition (named after the type unless named), holding those as its
/// children (lost without).
fn inner_with_hits(
    query: &Value,
    types: &FieldTypes,
    cx: &mut Cx,
    inner_hit: Option<crate::inner_hits::InnerHitOptions>,
    join: crate::inner_hits::JoinInnerHit,
) -> Result<Query, DslError> {
    let outer = cx.take_inner_hits();
    let inner = parse_query_in(query, types, cx);
    let children = cx.take_inner_hits();
    let mut all = outer;
    let inner = match inner {
        Ok(q) => q,
        Err(e) => {
            cx.restore_inner_hits(all);
            return Err(e);
        }
    };
    if let Some(options) = inner_hit {
        all.push(crate::inner_hits::InnerHitDef {
            name: options.name.clone().unwrap_or_else(|| join.type_name.clone()),
            path: String::new(),
            query: inner.clone(),
            options,
            children,
            join: Some(join),
        });
    }
    cx.restore_inner_hits(all);
    Ok(inner)
}

/// HasChildQueryBuilder.fromXContent, minMaxChildren, then doToQuery.
pub(crate) fn parse_has_child(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    const NAME: &str = "has_child";
    let obj = body.as_object().ok_or_else(|| err("parsing_exception", "[has_child] query malformed, no start_object after query name"))?;
    let mut o = JoinOptions { ty: None, query: None, ignore_unmapped: false, boost: 1.0, query_name: None, inner_hit: None };
    let mut mode = ScoreMode::None;
    let (mut min_children, mut max_children) = (DEFAULT_MIN_CHILDREN, DEFAULT_MAX_CHILDREN);
    for (key, v) in obj {
        match v {
            Value::Object(_) => match key.as_str() {
                "query" => o.query = Some(v),
                "inner_hits" => o.inner_hit = Some(crate::dsl::parse_inner_hit_builder(v)?),
                other => return Err(err("parsing_exception", format!("[{NAME}] query does not support [{other}]"))),
            },
            Value::Array(_) => return Err(unsupported(format!("[{NAME}] an array for [{key}] is not supported yet"))),
            _ => match key.as_str() {
                "type" => o.ty = Some(value_to_string(v)?),
                "score_mode" => mode = score_mode(v)?,
                "boost" => o.boost = boost_value(NAME, v)?,
                "min_children" => min_children = int_value(NAME, key, v)?,
                "max_children" => max_children = int_value(NAME, key, v)?,
                "ignore_unmapped" => o.ignore_unmapped = boolean(NAME, key, v)?,
                "_name" => o.query_name = Some(name_text(NAME, v)?),
                other => return Err(err("parsing_exception", format!("[{NAME}] query does not support [{other}]"))),
            },
        }
    }
    let ty = o.ty.take().ok_or_else(|| err("illegal_argument_exception", "[has_child] requires 'type' field"))?;
    let query = o.query.ok_or_else(|| err("illegal_argument_exception", "[has_child] requires 'query' field"))?;
    if min_children <= 0 {
        return Err(err("illegal_argument_exception", "[has_child] requires positive 'min_children' field"));
    }
    if max_children <= 0 {
        return Err(err("illegal_argument_exception", "[has_child] requires positive 'max_children' field"));
    }
    if max_children < min_children {
        return Err(err("illegal_argument_exception", "[has_child] 'max_children' is less than 'min_children'"));
    }
    check_boost(NAME, body, o.boost)?;
    types.check_expensive(crate::dsl::expensive::joining)?;
    let q = match joiner(types) {
        None if o.ignore_unmapped => Query::MatchNone,
        None => return Err(err("query_shard_exception", "[has_child] no join field has been configured")),
        Some(j) => match j.parent_of(&ty) {
            None if o.ignore_unmapped => Query::MatchNone,
            None => {
                return Err(err(
                    "query_shard_exception",
                    format!("[{NAME}] join field [{}] doesn't hold [{ty}] as a child", j.field),
                ))
            }
            Some(parent) => {
                let j = j.clone();
                let join = crate::inner_hits::JoinInnerHit {
                    join_field: j.field.clone(),
                    type_name: ty.clone(),
                    children: true,
                    field: j.join_field(parent),
                };
                let inner = inner_with_hits(query, types, cx, o.inner_hit.take(), join)?;
                late_parsing(
                    j.filter(parent),
                    crate::nested_helper::filtered(inner, j.filter(&ty)),
                    min_children,
                    max_children,
                    j.join_field(parent),
                    mode,
                )
            }
        },
    };
    named(cx, NAME, o.query_name, Query::boosted(q, o.boost))
}

/// HasParentQueryBuilder.fromXContent, then doToQuery: the children of
/// the matching parents, scored by their parent's score (Max) or not.
pub(crate) fn parse_has_parent(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    const NAME: &str = "has_parent";
    let obj = body.as_object().ok_or_else(|| err("parsing_exception", "[has_parent] query malformed, no start_object after query name"))?;
    let mut o = JoinOptions { ty: None, query: None, ignore_unmapped: false, boost: 1.0, query_name: None, inner_hit: None };
    let mut score = false;
    for (key, v) in obj {
        match v {
            Value::Object(_) => match key.as_str() {
                "query" => o.query = Some(v),
                "inner_hits" => o.inner_hit = Some(crate::dsl::parse_inner_hit_builder(v)?),
                other => return Err(err("parsing_exception", format!("[{NAME}] query does not support [{other}]"))),
            },
            Value::Array(_) => return Err(unsupported(format!("[{NAME}] an array for [{key}] is not supported yet"))),
            _ => match key.as_str() {
                "parent_type" => o.ty = Some(value_to_string(v)?),
                "score" => score = boolean(NAME, key, v)?,
                "ignore_unmapped" => o.ignore_unmapped = boolean(NAME, key, v)?,
                "boost" => o.boost = boost_value(NAME, v)?,
                "_name" => o.query_name = Some(name_text(NAME, v)?),
                other => return Err(err("parsing_exception", format!("[{NAME}] query does not support [{other}]"))),
            },
        }
    }
    let ty = o.ty.take().ok_or_else(|| err("illegal_argument_exception", "[has_parent] requires 'parent_type' field"))?;
    let query = o.query.ok_or_else(|| err("illegal_argument_exception", "[has_parent] requires 'query' field"))?;
    check_boost(NAME, body, o.boost)?;
    types.check_expensive(crate::dsl::expensive::joining)?;
    let q = match joiner(types) {
        None if o.ignore_unmapped => Query::MatchNone,
        None => return Err(err("query_shard_exception", "[has_parent] no join field has been configured")),
        Some(j) => match j.children_of(&ty) {
            None if o.ignore_unmapped => Query::MatchNone,
            None => {
                return Err(err(
                    "query_shard_exception",
                    format!("[{NAME}] join field [{}] doesn't hold [{ty}] as a parent", j.field),
                ))
            }
            Some(children) => {
                let j = j.clone();
                // Joiner.childrenFilter: the children's types, as a
                // constant score
                let children_filter = Query::ConstantScore(Box::new(Query::Bool {
                    must: Vec::new(),
                    should: children.iter().map(|c| j.filter(c)).collect(),
                    must_not: Vec::new(),
                    filter: Vec::new(),
                    minimum_should_match: 0,
                }));
                let join = crate::inner_hits::JoinInnerHit {
                    join_field: j.field.clone(),
                    type_name: ty.clone(),
                    children: false,
                    field: j.join_field(&ty),
                };
                let inner = inner_with_hits(query, types, cx, o.inner_hit.take(), join)?;
                late_parsing(
                    children_filter,
                    crate::nested_helper::filtered(inner, j.filter(&ty)),
                    DEFAULT_MIN_CHILDREN,
                    DEFAULT_MAX_CHILDREN,
                    j.join_field(&ty),
                    if score { ScoreMode::Max } else { ScoreMode::None },
                )
            }
        },
    };
    named(cx, NAME, o.query_name, Query::boosted(q, o.boost))
}

/// A join a profiled search ran ahead of the searcher's rewrite: the hits
/// it rewrote to, and what JoinUtil's query would print.
#[derive(Debug, Clone)]
pub(crate) struct JoinedQuery {
    pub docs: Arc<BTreeMap<String, Vec<(i32, f32)>>>,
    pub shape: JoinShape,
    pub join_field: String,
    pub min: i32,
    pub max: i32,
    /// the from query as JoinUtil rewrote it (IndexSearcher.rewrite)
    pub from: Query,
    /// the to query as JoinUtil rewrote it
    pub to: Query,
}

impl JoinedQuery {
    /// the class of JoinUtil's query
    pub(crate) fn class_name(&self) -> &'static str {
        match self.shape {
            JoinShape::Constant => "GlobalOrdinalsQuery",
            JoinShape::Scored => "GlobalOrdinalsWithScoreQuery",
            JoinShape::NoSegments | JoinShape::NoJoinValues => "MatchNoDocsQuery",
        }
    }

    /// GlobalOrdinalsQuery.toString and GlobalOrdinalsWithScoreQuery.toString
    /// (whose from query `from_text` prints)
    pub(crate) fn text(&self, from_text: impl FnOnce(&Query) -> String) -> String {
        match self.shape {
            JoinShape::Constant => format!("GlobalOrdinalsQuery{{joinField={}}}", self.join_field),
            JoinShape::Scored => format!(
                "GlobalOrdinalsQuery{{joinField={},min={},max={},fromQuery={}}}",
                self.join_field,
                self.min,
                self.max,
                from_text(&self.from)
            ),
            JoinShape::NoSegments | JoinShape::NoJoinValues => {
                format!("MatchNoDocsQuery(\"{}\")", self.shape.no_match_reason().unwrap_or_default())
            }
        }
    }
}

/// The joins of a query a profile names, run before the profiled rewrite:
/// LateParsingQuery.rewrite builds JoinUtil's query under the searcher's
/// rewrite, which the profiler times, but JoinUtil's query has a class
/// and a text of its own, which the hits it is here do not tell. A join
/// inside another's from query runs first, as JoinUtil's rewrite of the
/// from query runs it. Joins under queries other than the boolean,
/// constant-score, boost, dis-max, block-join and function-score ones
/// stay as they are, and profiling refuses the hits they become.
pub(crate) fn rewrite_joins(reader: &mut IndexReader, q: &Query, joins: &mut Vec<JoinedQuery>) -> Result<Query, BoxErr> {
    fn all(reader: &mut IndexReader, qs: &[Query], joins: &mut Vec<JoinedQuery>) -> Result<Vec<Query>, BoxErr> {
        qs.iter().map(|q| rewrite_joins(reader, q, joins)).collect()
    }
    Ok(match q {
        Query::Custom(CustomQuery(c)) => match c.as_any().downcast_ref::<LateParsingQuery>() {
            Some(l) => {
                let inner = rewrite_joins(reader, &l.inner, joins)?;
                let (joined, shape) = core_codec_lucene::global_ordinals_join::create_join_query_shaped(
                    reader,
                    &l.join_field,
                    &inner,
                    &l.to,
                    crate::search::ES_DEFAULT_SIMILARITY,
                    l.score_mode,
                    l.min_children,
                    l.max_children,
                )?;
                if let Query::DocScores(docs) = &joined {
                    let from = core_codec_lucene::search::searcher_rewrite(reader, &inner)?;
                    let to = core_codec_lucene::search::searcher_rewrite(reader, &l.to)?;
                    joins.push(JoinedQuery {
                        docs: docs.clone(),
                        shape,
                        join_field: l.join_field.clone(),
                        min: l.min_children,
                        max: l.max_children,
                        from,
                        to,
                    });
                }
                joined
            }
            None => q.clone(),
        },
        Query::Bool { must, should, must_not, filter, minimum_should_match } => Query::Bool {
            must: all(reader, must, joins)?,
            should: all(reader, should, joins)?,
            must_not: all(reader, must_not, joins)?,
            filter: all(reader, filter, joins)?,
            minimum_should_match: *minimum_should_match,
        },
        Query::ConstantScore(inner) => Query::ConstantScore(Box::new(rewrite_joins(reader, inner, joins)?)),
        Query::Boost { query, boost } => Query::Boost { query: Box::new(rewrite_joins(reader, query, joins)?), boost: *boost },
        Query::DisMax { disjuncts, tie_breaker } => Query::DisMax { disjuncts: all(reader, disjuncts, joins)?, tie_breaker: *tie_breaker },
        Query::ToParentBlockJoin { child, parents, score_mode } => Query::ToParentBlockJoin {
            child: Box::new(rewrite_joins(reader, child, joins)?),
            parents: parents.clone(),
            score_mode: *score_mode,
        },
        Query::FunctionScore { query, function } => {
            Query::FunctionScore { query: Box::new(rewrite_joins(reader, query, joins)?), function: function.clone() }
        }
        _ => q.clone(),
    })
}

fn late_parsing(to: Query, inner: Query, min_children: i32, max_children: i32, join_field: String, score_mode: ScoreMode) -> Query {
    Query::Custom(CustomQuery(Arc::new(LateParsingQuery { to, inner, min_children, max_children, join_field, score_mode })))
}

#[cfg(test)]
mod tests {
    use crate::dsl::{parse_search_query, FieldMap, FieldTypes};
    use serde_json::json;

    fn mapping() -> FieldMap {
        let mut m = FieldMap::default();
        m.join = Some(super::JoinInfo {
            field: "j".into(),
            relations: vec![("q".into(), vec!["a".into()]), ("a".into(), vec!["v".into()])],
        });
        m.limits.allow_expensive_queries = true;
        m
    }

    fn reason(query: serde_json::Value) -> (String, String) {
        let m = mapping();
        match parse_search_query(&query, &FieldTypes::Mapping(&m)) {
            Err(e) => (e.kind.to_string(), e.reason),
            Ok(_) => panic!("refused"),
        }
    }

    #[test]
    fn joins_print_as_their_lucene_queries() {
        use core_codec_lucene::global_ordinals_join::JoinShape;
        use core_codec_lucene::search::Query;
        let mut j = super::JoinedQuery {
            docs: Default::default(),
            shape: JoinShape::Constant,
            join_field: "j#q".into(),
            min: 1,
            max: i32::MAX,
            from: Query::MatchAll,
            to: Query::MatchAll,
        };
        assert_eq!((j.class_name(), j.text(|_| unreachable!())), ("GlobalOrdinalsQuery", "GlobalOrdinalsQuery{joinField=j#q}".to_string()));
        j.shape = JoinShape::Scored;
        assert_eq!(j.class_name(), "GlobalOrdinalsWithScoreQuery");
        assert_eq!(j.text(|_| "+t:x #j:a".to_string()), "GlobalOrdinalsQuery{joinField=j#q,min=1,max=2147483647,fromQuery=+t:x #j:a}");
        j.shape = JoinShape::NoJoinValues;
        assert_eq!(j.text(|_| unreachable!()), "MatchNoDocsQuery(\"JoinUtil.createJoinQuery: no join values\")");
    }

    #[test]
    fn refuses_as_the_builders_do() {
        let q = json!({"has_child": {"query": {"match_all": {}}}});
        assert_eq!(reason(q).1, "[has_child] requires 'type' field");
        let q = json!({"has_child": {"type": "a", "query": {"match_all": {}}, "min_children": 0}});
        assert_eq!(reason(q).1, "[has_child] requires positive 'min_children' field");
        let q = json!({"has_child": {"type": "a", "query": {"match_all": {}}, "min_children": 3, "max_children": 2}});
        assert_eq!(reason(q).1, "[has_child] 'max_children' is less than 'min_children'");
        let q = json!({"has_child": {"type": "q", "query": {"match_all": {}}}});
        assert_eq!(reason(q), ("query_shard_exception".into(), "[has_child] join field [j] doesn't hold [q] as a child".into()));
        let q = json!({"has_parent": {"parent_type": "v", "query": {"match_all": {}}}});
        assert_eq!(reason(q).1, "[has_parent] join field [j] doesn't hold [v] as a parent");
        let q = json!({"parent_id": {"type": "q", "id": "1"}});
        assert_eq!(reason(q).1, "[parent_id] no relation found for child [q]");
    }

    #[test]
    fn inner_hits_are_named_after_the_type_and_hold_their_children() {
        let m = mapping();
        let q = json!({"has_child": {"type": "a", "query": {"has_child": {"type": "v", "query": {"match_all": {}}, "inner_hits": {}}}, "inner_hits": {"name": "kids"}}});
        let parsed = parse_search_query(&q, &FieldTypes::Mapping(&m)).unwrap();
        assert_eq!(parsed.inner_hits.len(), 1);
        let def = &parsed.inner_hits[0];
        let join = def.join.as_ref().unwrap();
        assert_eq!((def.name.as_str(), join.children, join.field.as_str()), ("kids", true, "j#q"));
        assert_eq!(def.children.len(), 1);
        let child = &def.children[0];
        assert_eq!((child.name.as_str(), child.join.as_ref().unwrap().field.as_str()), ("v", "j#a"));
        let q = json!({"has_parent": {"parent_type": "q", "query": {"match_all": {}}, "inner_hits": {}}});
        let parsed = parse_search_query(&q, &FieldTypes::Mapping(&m)).unwrap();
        let join = parsed.inner_hits[0].join.as_ref().unwrap();
        assert_eq!((parsed.inner_hits[0].name.as_str(), join.children, join.field.as_str()), ("q", false, "j#q"));
    }
}
