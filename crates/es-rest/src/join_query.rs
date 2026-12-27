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
//
// The joining queries of parent-join. A child document holds its parent's
// id in `<join>#<parent type>`, a parent document its own id there:
// has_child joins the matching children to their parents through that
// field, has_parent the matching parents to their children, and
// parent_id finds the children of one parent by it.

use std::sync::Arc;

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
}

/// HasChildQueryBuilder.fromXContent, minMaxChildren, then doToQuery.
pub(crate) fn parse_has_child(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    const NAME: &str = "has_child";
    let obj = body.as_object().ok_or_else(|| err("parsing_exception", "[has_child] query malformed, no start_object after query name"))?;
    let mut o = JoinOptions { ty: None, query: None, ignore_unmapped: false, boost: 1.0, query_name: None };
    let mut mode = ScoreMode::None;
    let (mut min_children, mut max_children) = (DEFAULT_MIN_CHILDREN, DEFAULT_MAX_CHILDREN);
    for (key, v) in obj {
        match v {
            Value::Object(_) => match key.as_str() {
                "query" => o.query = Some(v),
                "inner_hits" => return Err(unsupported("[has_child] inner_hits are not supported yet")),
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
                let inner = parse_query_in(query, types, cx)?;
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
    let mut o = JoinOptions { ty: None, query: None, ignore_unmapped: false, boost: 1.0, query_name: None };
    let mut score = false;
    for (key, v) in obj {
        match v {
            Value::Object(_) => match key.as_str() {
                "query" => o.query = Some(v),
                "inner_hits" => return Err(unsupported("[has_parent] inner_hits are not supported yet")),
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
                let inner = parse_query_in(query, types, cx)?;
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

fn late_parsing(to: Query, inner: Query, min_children: i32, max_children: i32, join_field: String, score_mode: ScoreMode) -> Query {
    Query::Custom(CustomQuery(Arc::new(LateParsingQuery { to, inner, min_children, max_children, join_field, score_mode })))
}
