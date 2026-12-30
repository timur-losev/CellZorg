// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   AggregatorFactories.java (parseAggregators: each aggregation's name,
//     type, `meta` and sub-aggregations)
//   support/ValuesSourceAggregationBuilder.java (declareFields: field,
//     missing, value_type, format), support/ValueType.java (lenientParse)
//   bucket/terms/TermsAggregationBuilder.java (PARSER, the default bucket
//     count thresholds and order, order(BucketOrder), order(List)),
//     bucket/terms/IncludeExclude.java (parseInclude, parseExclude, merge),
//     InternalOrder.java (Parser.parseOrderParam, CompoundOrder: the key
//     tie-breaker), BucketOrder.java (compound)
//   metrics/{Min,Max,Sum,Avg,ValueCount,Stats,ExtendedStats,Cardinality}AggregationBuilder.java
//     (their parsers; extended_stats' sigma 2.0)
//   bucket/filter/{FilterAggregationBuilder,FiltersAggregationBuilder}.java
//     (parse: keyed filters sorted by key, the other bucket),
//     bucket/missing/MissingAggregationBuilder.java,
//     bucket/global/GlobalAggregationBuilder.java,
//     bucket/nested/{NestedAggregationBuilder,ReverseNestedAggregationBuilder}.java
//
// The aggregations of a search source as the coordinating node's
// SearchSourceBuilder carries them to the shards: the request's
// aggregations object turned into the builders the transport protocol
// writes (es-transport aggregations.rs), with each builder's defaults. The
// request is validated by this node's own parser first (aggs.rs); this
// reads what it accepted. The aggregation types not built here, pipeline
// aggregations and scripts are refused as not supported.

use es_codec::stream::Generic;
use es_index::errors::EsException;
use es_transport::aggregations::{
    AggregationBuilder, AggregationTree, BucketOrder, BuilderKind, FiltersBuilder, IncludeExclude, MetricType, TermsBuilder, ValuesSource,
};
use serde_json::Value;

fn not_supported(what: &str) -> EsException {
    EsException::not_supported(format!("{what} in a search of shard copies on other nodes is not supported yet"))
}

/// The builders of an aggregations object (`aggs` or `aggregations`)
pub(crate) fn tree_of(aggs: &Value) -> Result<AggregationTree, EsException> {
    let Value::Object(members) = aggs else { return Err(EsException::illegal_argument("the aggregations are not an object")) };
    let mut tree = AggregationTree::default();
    for (name, body) in members {
        let Value::Object(fields) = body else { return Err(EsException::illegal_argument(format!("the aggregation [{name}] is not an object"))) };
        let mut subs = AggregationTree::default();
        let mut metadata = Generic::Null;
        let mut kind = None;
        for (key, value) in fields {
            match key.as_str() {
                "aggs" | "aggregations" => subs = tree_of(value)?,
                // parser.map(): a HashMap
                "meta" => metadata = generic(value),
                ty => kind = Some(builder(name, ty, value)?),
            }
        }
        let Some(kind) = kind else { return Err(EsException::illegal_argument(format!("Missing definition for aggregation [{name}]"))) };
        if !subs.pipelines.is_empty() {
            return Err(not_supported("a pipeline aggregation"));
        }
        tree.aggs.push(AggregationBuilder { name: name.clone(), subs, metadata, kind });
    }
    Ok(tree)
}

/// A JSON value as XContentParser.objectText or map() gives it, as a
/// generic value: a number as an Integer, a Long or a Double
fn generic(v: &Value) -> Generic {
    match v {
        Value::Null => Generic::Null,
        Value::Bool(b) => Generic::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(l) => i32::try_from(l).map_or(Generic::Long(l), Generic::Int),
            None => Generic::Double(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::String(s) => Generic::String(s.clone()),
        Value::Array(items) => Generic::List(items.iter().map(generic).collect()),
        Value::Object(m) => {
            Generic::Map { linked: false, entries: m.iter().map(|(k, v)| (Generic::String(k.clone()), generic(v))).collect() }
        }
    }
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn int(v: &Value, what: &str) -> Result<i64, EsException> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
    .ok_or_else(|| EsException::illegal_argument(format!("[{what}] is not a number: {v}")))
}

fn boolean(v: &Value) -> bool {
    matches!(v, Value::Bool(true)) || matches!(v, Value::String(s) if s == "true")
}

/// ValueType.lenientParse: the value type's id
fn value_type(name: &str) -> Result<u8, EsException> {
    Ok(match name {
        "string" => 1,
        "double" | "float" => 3,
        "number" | "numeric" | "long" | "integer" | "short" | "byte" => 2,
        "date" => 5,
        "ip" => 6,
        "boolean" => 9,
        other => return Err(EsException::illegal_argument(format!("Unknown value type [{other}]"))),
    })
}

/// ValuesSourceAggregationBuilder's fields of a body (field, missing,
/// value_type, format, time_zone); the others are left to the caller
fn values_source(body: &serde_json::Map<String, Value>) -> Result<ValuesSource, EsException> {
    if body.contains_key("script") {
        return Err(not_supported("an aggregation's script"));
    }
    Ok(ValuesSource {
        field: body.get("field").map(text),
        value_type: body.get("value_type").map(|v| value_type(&text(v))).transpose()?,
        format: body.get("format").map(text),
        missing: body.get("missing").map(generic).unwrap_or(Generic::Null),
        time_zone: body.get("time_zone").map(text),
    })
}

fn builder(name: &str, ty: &str, value: &Value) -> Result<BuilderKind, EsException> {
    let empty = serde_json::Map::new();
    let body = match value {
        Value::Object(m) => m,
        _ => &empty,
    };
    let metric = |ty: MetricType| -> Result<BuilderKind, EsException> { Ok(BuilderKind::Metric { ty, source: values_source(body)? }) };
    Ok(match ty {
        "min" => metric(MetricType::Min)?,
        "max" => metric(MetricType::Max)?,
        "sum" => metric(MetricType::Sum)?,
        "avg" => metric(MetricType::Avg)?,
        "value_count" => metric(MetricType::ValueCount)?,
        "stats" => metric(MetricType::Stats)?,
        "extended_stats" => BuilderKind::ExtendedStats {
            source: values_source(body)?,
            sigma: body.get("sigma").and_then(Value::as_f64).unwrap_or(2.0),
        },
        "cardinality" => BuilderKind::Cardinality {
            source: values_source(body)?,
            precision_threshold: body.get("precision_threshold").map(|v| int(v, "precision_threshold")).transpose()?,
            execution_hint: body.get("execution_hint").map(text),
        },
        "terms" => BuilderKind::Terms(Box::new(terms(body)?)),
        "filter" => BuilderKind::Filter(Box::new(crate::ccs::query_of(value)?)),
        "filters" => BuilderKind::Filters(Box::new(filters(name, body)?)),
        "missing" => BuilderKind::Missing(values_source(body)?),
        "global" => BuilderKind::Global,
        "nested" => BuilderKind::Nested(body.get("path").map(text).unwrap_or_default()),
        "reverse_nested" => BuilderKind::ReverseNested(body.get("path").map(text)),
        other => return Err(not_supported(&format!("the [{other}] aggregation"))),
    })
}

/// TermsAggregationBuilder.PARSER over its defaults: the bucket count
/// thresholds (size 10, shard_size unset, min_doc_count 1,
/// shard_min_doc_count 0), the order by count descending then key
fn terms(body: &serde_json::Map<String, Value>) -> Result<TermsBuilder, EsException> {
    let mut t = TermsBuilder {
        source: values_source(body)?,
        required_size: 10,
        shard_size: -1,
        min_doc_count: 1,
        shard_min_doc_count: 0,
        collect_mode: None,
        execution_hint: None,
        include_exclude: None,
        order: BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]),
        show_term_doc_count_error: false,
        exclude_deleted_docs: false,
    };
    for (k, v) in body {
        match k.as_str() {
            "size" => t.required_size = int(v, k)? as i32,
            "shard_size" => t.shard_size = int(v, k)? as i32,
            "min_doc_count" => t.min_doc_count = int(v, k)?,
            "shard_min_doc_count" => t.shard_min_doc_count = int(v, k)?,
            "show_term_doc_count_error" => t.show_term_doc_count_error = boolean(v),
            "execution_hint" => t.execution_hint = Some(text(v)),
            "collect_mode" => {
                t.collect_mode = Some(match text(v).as_str() {
                    "depth_first" => "depth_first",
                    "breadth_first" => "breadth_first",
                    other => return Err(EsException::illegal_argument(format!("Unknown collect mode [{other}]"))),
                })
            }
            "order" => t.order = terms_order(v)?,
            _ => {}
        }
    }
    t.include_exclude = include_exclude(body.get("include"), body.get("exclude"))?;
    Ok(t)
}

/// declareObjectArray of InternalOrder.Parser.parseOrderParam, then
/// order(List): one order kept (a key order alone, any other with the key
/// ascending after it); several as a compound order, the key ascending
/// added unless the last is a key order
fn terms_order(v: &Value) -> Result<BucketOrder, EsException> {
    let items: Vec<&Value> = match v {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut orders = Vec::new();
    for item in items {
        let Value::Object(m) = item else { return Err(EsException::illegal_argument(format!("an order is not an object: {item}"))) };
        let Some((key, dir)) = m.iter().next() else { return Err(EsException::illegal_argument("an empty order")) };
        let asc = match text(dir).to_ascii_lowercase().as_str() {
            "asc" => true,
            "desc" => false,
            other => return Err(EsException::illegal_argument(format!("Unknown order direction [{other}]"))),
        };
        orders.push(match (key.as_str(), asc) {
            ("_count", true) => BucketOrder::CountAsc,
            ("_count", false) => BucketOrder::CountDesc,
            ("_key" | "_term", true) => BucketOrder::KeyAsc,
            ("_key" | "_term", false) => BucketOrder::KeyDesc,
            (path, asc) => BucketOrder::Aggregation { path: path.to_string(), asc },
        });
    }
    let is_key = |o: &BucketOrder| matches!(o, BucketOrder::KeyAsc | BucketOrder::KeyDesc);
    Ok(match orders.len() {
        0 => return Err(EsException::illegal_argument("no order")),
        1 if is_key(&orders[0]) => orders.pop().expect("one order"),
        _ => {
            if !orders.last().is_some_and(is_key) {
                orders.push(BucketOrder::KeyAsc);
            }
            BucketOrder::Compound(orders)
        }
    })
}

/// IncludeExclude.parseInclude and parseExclude, merged: regular
/// expressions, term sets, or the include's partitions
fn include_exclude(include: Option<&Value>, exclude: Option<&Value>) -> Result<Option<IncludeExclude>, EsException> {
    let set = |items: &Vec<Value>| -> Vec<Vec<u8>> {
        let mut terms: Vec<Vec<u8>> = items.iter().map(|i| text(i).into_bytes()).collect();
        terms.sort();
        terms.dedup();
        terms
    };
    let mut ie = IncludeExclude { regex: None, include_values: None, exclude_values: None, num_partitions: 0, partition: 0 };
    let mut regex: (Option<String>, Option<String>) = (None, None);
    match include {
        None => {}
        Some(Value::String(s)) => regex.0 = Some(s.clone()),
        Some(Value::Array(items)) => ie.include_values = Some(set(items)),
        Some(Value::Object(m)) => {
            ie.num_partitions = m.get("num_partitions").map(|v| int(v, "num_partitions")).transpose()?.unwrap_or(0) as i32;
            ie.partition = m.get("partition").map(|v| int(v, "partition")).transpose()?.unwrap_or(0) as i32;
        }
        Some(other) => return Err(EsException::illegal_argument(format!("Unrecognized token for an include [{other}]"))),
    }
    match exclude {
        None => {}
        Some(Value::String(s)) => regex.1 = Some(s.clone()),
        Some(Value::Array(items)) => ie.exclude_values = Some(set(items)),
        Some(other) => return Err(EsException::illegal_argument(format!("Unrecognized token for an exclude [{other}]"))),
    }
    if include.is_none() && exclude.is_none() {
        return Ok(None);
    }
    if regex.0.is_some() || regex.1.is_some() {
        if ie.include_values.is_some() || ie.exclude_values.is_some() || ie.num_partitions != 0 {
            return Err(EsException::illegal_argument("Cannot mix a regex-based include/exclude with a set-based or partition-based one"));
        }
        ie.regex = Some(regex);
    }
    Ok(Some(ie))
}

/// FiltersAggregationBuilder.parse: keyed filters (an object, sorted by
/// key) or anonymous ones (an array, keyed by index); the other bucket on
/// when asked or when its key is given; keyed_bucket for keyed filters
fn filters(name: &str, body: &serde_json::Map<String, Value>) -> Result<FiltersBuilder, EsException> {
    let mut f = FiltersBuilder { keyed: false, filters: Vec::new(), other_bucket: false, other_bucket_key: "_other_".into(), keyed_bucket: true };
    let mut other_bucket = None;
    let mut keyed_bucket = None;
    let mut other_bucket_key = None;
    for (k, v) in body {
        match (k.as_str(), v) {
            ("filters", Value::Object(m)) => {
                f.keyed = true;
                for (key, q) in m {
                    f.filters.push((key.clone(), crate::ccs::query_of(q)?));
                }
                // Comparator.comparing(KeyedFilter::key): UTF-16 order
                f.filters.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            }
            ("filters", Value::Array(items)) => {
                for (i, q) in items.iter().enumerate() {
                    f.filters.push((i.to_string(), crate::ccs::query_of(q)?));
                }
            }
            ("other_bucket", v) => other_bucket = Some(boolean(v)),
            ("keyed", v) => keyed_bucket = Some(boolean(v)),
            ("other_bucket_key", v) => other_bucket_key = Some(text(v)),
            (other, _) => return Err(EsException::illegal_argument(format!("Unknown key in [{name}]: [{other}]."))),
        }
    }
    if other_bucket.is_none() && other_bucket_key.is_some() {
        other_bucket = Some(true);
    }
    if let Some(o) = other_bucket {
        f.other_bucket = o;
    }
    if let Some(k) = other_bucket_key {
        f.other_bucket_key = k;
    }
    if f.keyed {
        if let Some(k) = keyed_bucket {
            f.keyed_bucket = k;
        }
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn terms_take_the_builder_defaults_and_order_tie_breakers() {
        let tree = tree_of(&serde_json::json!({"t": {"terms": {"field": "f"}, "aggs": {"m": {"max": {"field": "n", "missing": 3}}}}})).unwrap();
        let BuilderKind::Terms(t) = &tree.aggs[0].kind else { panic!("terms") };
        assert_eq!((t.required_size, t.shard_size, t.min_doc_count, t.shard_min_doc_count), (10, -1, 1, 0));
        assert_eq!(t.order, BucketOrder::Compound(vec![BucketOrder::CountDesc, BucketOrder::KeyAsc]));
        let BuilderKind::Metric { ty: MetricType::Max, source } = &tree.aggs[0].subs.aggs[0].kind else { panic!("max") };
        assert_eq!(source.missing, Generic::Int(3));
        let order = |v| terms_order(&v).unwrap();
        assert_eq!(order(serde_json::json!({"_key": "desc"})), BucketOrder::KeyDesc);
        assert_eq!(order(serde_json::json!({"_count": "asc"})), BucketOrder::Compound(vec![BucketOrder::CountAsc, BucketOrder::KeyAsc]));
        assert_eq!(
            order(serde_json::json!([{"m": "desc"}, {"_key": "asc"}])),
            BucketOrder::Compound(vec![BucketOrder::Aggregation { path: "m".into(), asc: false }, BucketOrder::KeyAsc])
        );
    }

    #[test]
    fn keyed_filters_sort_by_key_and_a_key_enables_the_other_bucket() {
        let tree = tree_of(&serde_json::json!({"f": {"filters": {"filters": {"b": {"match_all": {}}, "a": {"match_all": {}}}, "other_bucket_key": "o"}}}))
            .unwrap();
        let BuilderKind::Filters(f) = &tree.aggs[0].kind else { panic!("filters") };
        assert_eq!(f.filters.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(f.keyed && f.other_bucket && f.keyed_bucket);
        assert_eq!(f.other_bucket_key, "o");
        assert!(tree_of(&serde_json::json!({"h": {"geo_bounds": {"field": "p"}}})).is_err());
    }
}
