// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/ScriptQueryBuilder.java
//     (fromXContent, doToQuery, ScriptQuery: its weight, toString, equals)
//   server/src/main/java/org/elasticsearch/script/FilterScript.java (the
//     filter context: params as given, doc, the field API, a boolean)
//
// The `script` query: a constant score query whose two-phase test runs a
// filter script on each live document of a segment. JVM artifact: the
// ExpensiveMatchAllIterator's cost, which only makes a conjunction lead
// with its other clauses; the predicate query runs its test after the
// other required clauses agree, which is the same order.

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

use core_codec_lucene::explain::{ExplValue, Explanation};
use core_codec_lucene::reader::{BoxErr, IndexReader, SegmentHandle};
use core_codec_lucene::search::{CustomQuery, DocPredicate, LeafPredicate, PredicateQuery, Query, ReaderRewrite};
use es_index::errors::EsException;
use serde_json::Value;

use crate::dsl::{err, Cx, DslError, FieldTypes};
use crate::script_score::{LeafScript, ScoreScript, ScriptContext};

const NAME: &str = "script";

/// ScriptQueryBuilder.fromXContent, then doToQuery on the shard
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")))?;
    let mut script = None;
    let mut boost = 1.0f32;
    let mut query_name = None;
    let does_not_support = |k: &str| err("parsing_exception", format!("[{NAME}] query does not support [{k}]"));
    for (k, v) in obj {
        match v {
            Value::Object(_) if k == "script" => script = Some(parse_script(v)?),
            Value::Object(_) => return Err(does_not_support(k)),
            Value::Array(_) => {
                return Err(err(
                    "parsing_exception",
                    format!("[{NAME}] query does not support an array of scripts. Use a bool query with a clause per script instead."),
                ))
            }
            // a null is no value token
            Value::Null => return Err(err("parsing_exception", format!("[{NAME}] query does not support token [VALUE_NULL]"))),
            _ => match k.as_str() {
                "_name" => query_name = Some(crate::dsl::name_text(NAME, v)?),
                "boost" => boost = crate::dsl::boost_value("boost", v)?,
                "script" => script = Some(parse_script(v)?),
                _ => return Err(does_not_support(k)),
            },
        }
    }
    let Some(script) = script else {
        return Err(err("parsing_exception", "script must be provided with a [script] filter"));
    };
    crate::dsl::check_boost(NAME, body, boost)?;
    let FieldTypes::Mapping(map) = types;
    // the coordinator's mapping-free parse only checks the body
    if map.parse_only || map.coordinator {
        return crate::dsl::named(cx, NAME, query_name, Query::boosted(Query::MatchAll, boost));
    }
    types.check_expensive(|| crate::dsl::expensive::queries(NAME))?;
    // context.compile(script, FilterScript.CONTEXT); a compile error is
    // SearchExecutionContext.toQuery's "failed to create query: " over it
    let compiled = crate::script_score::compile_for(ScriptContext::Filter, NAME, &script, map, |cause| {
        let mut out = EsException::new("query_shard_exception", format!("failed to create query: {}", cause.reason), 400);
        out.caused_by = Some(Box::new(cause));
        DslError { exception: Some(Box::new(out)), ..err("query_shard_exception", "compile error") }
    })?;
    let query = Query::Custom(CustomQuery(Arc::new(ScriptQuery { script: Arc::new(compiled) })));
    crate::dsl::named(cx, NAME, query_name, Query::boosted(query, boost))
}

/// Script.parse, its failure thrown as it is
fn parse_script(v: &Value) -> Result<crate::script::Script, DslError> {
    crate::script::parse_script_json(v).map_err(exception)
}

/// A failure that is a whole exception.
fn exception(e: EsException) -> DslError {
    let kind = crate::script_score::leak_kind(&e.error_type);
    DslError { exception: Some(Box::new(e.clone())), ..err(kind, e.reason) }
}

/// ScriptQuery before the reader is known: rewritten to the two-phase
/// test over the reader's live documents.
#[derive(Debug)]
struct ScriptQuery {
    script: Arc<ScoreScript>,
}

impl ReaderRewrite for ScriptQuery {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let live: BTreeMap<String, Vec<bool>> =
            reader.leaves.iter().filter_map(|l| l.live.as_ref().map(|bits| (l.seg.seg_name.clone(), bits.clone()))).collect();
        let predicate = ScriptFilter { script: self.script.clone() };
        Ok(Query::Predicate(PredicateQuery { predicate: Arc::new(predicate), live: Arc::new(live) }))
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<ScriptQuery>().is_some_and(|o| o.script == self.script)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// ScriptQuery's weight: a filter script instance per segment
#[derive(Debug)]
struct ScriptFilter {
    script: Arc<ScoreScript>,
}

struct LeafFilter<'a> {
    script: LeafScript<'a>,
}

impl LeafPredicate for LeafFilter<'_> {
    /// setDocument, then execute
    fn matches(&mut self, doc: i32) -> Result<bool, BoxErr> {
        self.script.filter(doc)
    }
}

impl DocPredicate for ScriptFilter {
    fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> Result<Box<dyn LeafPredicate + 'a>, BoxErr> {
        Ok(Box::new(LeafFilter { script: self.script.leaf(seg) }))
    }

    /// ConstantScoreWeight.explain
    fn explain_match(&self, boost: f32, description: String) -> Explanation {
        Explanation::matched(ExplValue::Float(boost), description, vec![])
    }

    fn class_name(&self) -> &'static str {
        "ScriptQuery"
    }

    /// visitLeaf: no field
    fn field(&self) -> Option<&str> {
        None
    }

    fn to_string(&self, _: &str) -> String {
        format!("ScriptQuery({})", self.script.display())
    }

    fn equals(&self, other: &dyn DocPredicate) -> bool {
        other.as_any().downcast_ref::<ScriptFilter>().is_some_and(|o| o.script == self.script)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
