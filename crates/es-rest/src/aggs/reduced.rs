// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/search/aggregations/:
//   InternalAggregation.java (getProperty, toXContent: the typed_keys name)
//   InternalMultiBucketAggregation.java (getProperty, resolvePropertyFromPath,
//     InternalBucket.getProperty)
//   metrics/InternalNumericMetricsAggregation.java (SingleValue and
//     MultiValue getProperty)
//   metrics/{InternalStats,InternalExtendedStats}.java (value(String))
//   metrics/AbstractInternalTDigestPercentiles.java (value(String))
//   pipeline/{InternalBucketMetricValue,InternalSimpleValue}.java (getProperty)
//   (and modules/aggregations/src/main/java/org/elasticsearch/aggregations/pipeline/Derivative.java: getProperty)
//
// The result of the final reduce, before it is rendered: each aggregation
// a name, the type its typed_keys name shows and either a rendered body
// with what a buckets_path reads from it (a metric) or its buckets (a
// multi-bucket aggregation), each bucket keeping its key, doc count, the
// rendered fields before its aggregations and those aggregations. The
// pipeline aggregations (aggs/pipeline.rs) read and rewrite this tree;
// rendering it gives the response's JSON.

use std::cmp::Ordering;
use std::sync::Arc;

use super::{parsing, string};
use crate::dsl::DslError;

/// The delimiter between a typed_keys name's type and name
/// (Aggregation.TYPED_KEYS_DELIMITER)
const TYPED_KEYS_DELIMITER: &str = "#";

/// A leaf body standing for a doXContentBody that throws: the response
/// cannot be encoded, and Elasticsearch's HTTP layer closes the connection
/// without a reply (reduce turns it into RENDER_FAILED).
pub(crate) const RENDER_FAILS: &str = "\u{0}render fails\u{0}";

/// The kind of the error reduce returns for a response that cannot be
/// encoded.
pub(crate) const RENDER_FAILED: &str = "response_encoding_failed";

/// A failure of NumericMetricsAggregation.MultiValue.value(String): a
/// NumberFormatException (a percentile's name that does not parse) or
/// another exception.
#[derive(Clone, Debug)]
pub(crate) enum ValueError {
    NumberFormat,
    Other(DslError),
}

/// MultiValue.value(String)
pub(crate) type ValueOf = Arc<dyn Fn(&str) -> Result<f64, ValueError> + Send + Sync>;

/// What getProperty reads from an aggregation without buckets.
#[derive(Clone)]
pub(crate) enum Prop {
    /// InternalNumericMetricsAggregation.SingleValue: `value`
    Single(f64),
    /// InternalBucketMetricValue: `value` and `keys`
    BucketMetric(f64),
    /// Derivative: `value` and `normalized_value`
    Derivative { value: f64, normalized: f64 },
    /// NumericMetricsAggregation.MultiValue: value(name)
    Multi(ValueOf),
    /// InternalTopHits (aggs/top_hits.rs)
    TopHits(Arc<super::top_hits::Props>),
    /// InternalMatrixStats (aggs/matrix_stats.rs)
    Matrix(Arc<super::matrix_stats::Props>),
    /// InternalScriptedMetric (aggs/scripted_metric.rs)
    Scripted(super::scripted_metric::Props),
    /// any other aggregation
    Other,
}

/// A bucket's getKey, as the pipelines compare and read it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BucketKey {
    /// a String (StringTerms' getKey, a grid cell's key)
    Text(String),
    /// a Long (LongTerms)
    Long(i64),
    /// a Double (DoubleTerms, InternalHistogram)
    Double(f64),
    /// a ZonedDateTime (InternalDateHistogram): its epoch millis
    Date(i64),
    /// another key (a composite bucket's map), by its class's simple name
    Other(&'static str),
}

impl BucketKey {
    /// getKey as a Number, when it is one
    pub(crate) fn number(&self) -> Option<f64> {
        match self {
            BucketKey::Long(v) => Some(*v as f64),
            BucketKey::Double(v) => Some(*v),
            BucketKey::Text(_) | BucketKey::Date(_) | BucketKey::Other(_) => None,
        }
    }

    /// The key's class's simple name
    pub(crate) fn class(&self) -> &'static str {
        match self {
            BucketKey::Text(_) => "String",
            BucketKey::Long(_) => "Long",
            BucketKey::Double(_) => "Double",
            BucketKey::Date(_) => "ZonedDateTime",
            BucketKey::Other(c) => c,
        }
    }

    /// Comparable.compareTo between two keys of one aggregation: String's
    /// UTF-16 order, Long's and Double's compare, ZonedDateTime's instant
    pub(crate) fn compare(&self, other: &BucketKey) -> Ordering {
        match (self, other) {
            (BucketKey::Text(a), BucketKey::Text(b)) => a.encode_utf16().cmp(b.encode_utf16()),
            (BucketKey::Long(a), BucketKey::Long(b)) | (BucketKey::Date(a), BucketKey::Date(b)) => a.cmp(b),
            (BucketKey::Double(a), BucketKey::Double(b)) => java_double_compare(*a, *b),
            _ => Ordering::Equal,
        }
    }
}

/// Double.compare: by value, then by doubleToLongBits (-0.0 before 0.0,
/// NaN equal to itself and after everything)
pub(crate) fn java_double_compare(a: f64, b: f64) -> Ordering {
    if a < b {
        return Ordering::Less;
    }
    if a > b {
        return Ordering::Greater;
    }
    let bits = |x: f64| if x.is_nan() { 0x7ff8_0000_0000_0000_i64 } else { x.to_bits() as i64 };
    bits(a).cmp(&bits(b))
}

/// One reduced bucket.
#[derive(Clone)]
pub(crate) struct Bucket {
    /// getKeyAsString
    pub key_text: String,
    pub key: BucketKey,
    pub doc_count: u64,
    /// a keyed bucket's rendered name, when the key as string is not one
    /// a String holds (InternalTimeSeries: lone surrogates, which the
    /// generator escapes); otherwise the name is `key_text`
    pub name: Option<String>,
    /// the bucket's rendered fields before its aggregations (its key, key
    /// as string, doc count and any others), without a trailing comma
    pub fields: String,
    pub aggs: Vec<Reduced>,
}

/// An InternalMultiBucketAggregation.
#[derive(Clone)]
pub(crate) struct Multi {
    /// the class's simple name
    pub class: &'static str,
    /// the rendered fields before `buckets`, each followed by a comma
    pub head: String,
    /// the rendered fields after `buckets`, each preceded by a comma
    pub tail: String,
    /// buckets rendered as an object keyed by their key as string
    pub keyed: bool,
    /// a HistogramFactory (histogram, date_histogram)
    pub histogram: Option<Histogram>,
    pub buckets: Vec<Bucket>,
}

/// What a HistogramFactory's aggregation tells its pipelines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Histogram {
    pub min_doc_count: u64,
}

/// An InternalSingleBucketAggregation (filter, global, missing).
#[derive(Clone)]
pub(crate) struct Single {
    /// the class's simple name
    pub class: &'static str,
    /// the rendered fields before `doc_count`, each followed by a comma
    /// (InternalRandomSampler's)
    pub head: String,
    pub doc_count: u64,
    pub aggs: Vec<Reduced>,
}

#[derive(Clone)]
pub(crate) enum Body {
    /// a metric: its rendered object, what a buckets_path reads and its
    /// class's simple name
    Leaf { json: String, prop: Prop, class: &'static str },
    Multi(Multi),
    Single(Single),
}

/// A reduced InternalAggregation.
#[derive(Clone)]
pub(crate) struct Reduced {
    pub name: String,
    /// the aggregation's `meta`, rendered (InternalAggregation.metadata)
    pub meta: Option<String>,
    /// the writeable name the typed_keys name shows
    pub ty: &'static str,
    pub body: Body,
}

impl Reduced {
    pub(crate) fn leaf(name: &str, ty: &'static str, class: &'static str, json: String, prop: Prop) -> Reduced {
        Reduced { name: name.to_string(), ty, meta: None, body: Body::Leaf { json, prop, class } }
    }

    /// `"name":{...}`, the name prefixed by the type with typed_keys
    pub(crate) fn render(&self, typed_keys: bool, out: &mut String) {
        let key = if typed_keys { format!("{}{TYPED_KEYS_DELIMITER}{}", self.ty, self.name) } else { self.name.clone() };
        out.push_str(&string(&key));
        out.push(':');
        // InternalAggregation.toXContent: the metadata before the body
        let start = out.len();
        self.render_body(typed_keys, out);
        if let Some(meta) = &self.meta {
            let rest = if out.len() - start == 2 { "" } else { "," };
            out.insert_str(start + 1, &format!(r#""meta":{meta}{rest}"#));
        }
    }

    fn render_body(&self, typed_keys: bool, out: &mut String) {
        match &self.body {
            Body::Leaf { json, .. } => out.push_str(json),
            Body::Multi(m) => {
                out.push('{');
                out.push_str(&m.head);
                out.push_str(if m.keyed { r#""buckets":{"# } else { r#""buckets":["# });
                for (i, b) in m.buckets.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    if m.keyed {
                        out.push_str(&b.name.clone().unwrap_or_else(|| string(&b.key_text)));
                        out.push(':');
                    }
                    out.push('{');
                    out.push_str(&b.fields);
                    for agg in &b.aggs {
                        out.push(',');
                        agg.render(typed_keys, out);
                    }
                    out.push('}');
                }
                out.push(if m.keyed { '}' } else { ']' });
                out.push_str(&m.tail);
                out.push('}');
            }
            // InternalSingleBucketAggregation.doXContentBody
            Body::Single(s) => {
                out.push_str(&format!(r#"{{{}"doc_count":{}"#, s.head, s.doc_count));
                for agg in &s.aggs {
                    out.push(',');
                    agg.render(typed_keys, out);
                }
                out.push('}');
            }
        }
    }

    /// The class's simple name, as errors print it
    pub(crate) fn class(&self) -> &'static str {
        match &self.body {
            Body::Multi(m) => m.class,
            Body::Single(s) => s.class,
            Body::Leaf { class, .. } => class,
        }
    }
}

/// A property a path reaches (InternalAggregation.getProperty's result).
pub(crate) enum Property<'a> {
    /// a Number
    Number(f64),
    /// a single value metric itself
    Single(f64),
    /// a multi-value metric itself
    Multi(&'a ValueOf),
    /// anything else, by its class's simple name
    Other(&'static str),
}

/// InvalidAggregationPathException (which the pipelines read as no
/// value), or another failure of getProperty.
pub(crate) enum PathError {
    InvalidPath,
    Failure(DslError),
}

fn iae(reason: String) -> DslError {
    DslError { kind: "illegal_argument_exception", ..parsing(reason) }
}

/// Java's List.toString
fn list_text(path: &[String]) -> String {
    format!("[{}]", path.join(", "))
}

/// InternalAggregation.getProperty(List) of a reduced aggregation.
fn agg_property<'a>(agg: &'a Reduced, path: &[String]) -> Result<Property<'a>, PathError> {
    let unsupported = || PathError::Failure(iae(format!("path not supported for [{}]: {}", agg.name, list_text(path))));
    match &agg.body {
        Body::Multi(m) => {
            if path.is_empty() {
                return Ok(Property::Other(m.class));
            }
            // resolvePropertyFromPath
            let first = &path[0];
            if first == "_bucket_count" {
                return Ok(Property::Number(m.buckets.len() as f64));
            }
            if first.len() >= 2 && first.starts_with('\'') && first.ends_with('\'') {
                let wanted = &first[1..first.len() - 1];
                return match m.buckets.iter().find(|b| b.key_text == wanted) {
                    Some(b) => bucket_property(b, &path[1..]),
                    // "Cannot find an key [first] in [name]"
                    None => Err(PathError::InvalidPath),
                };
            }
            // every bucket's property, as an Object[]
            for b in &m.buckets {
                bucket_property(b, path)?;
            }
            Ok(Property::Other("Object[]"))
        }
        // InternalSingleBucketAggregation.getProperty
        Body::Single(s) => match path.split_first() {
            None => Ok(Property::Other(s.class)),
            Some((first, rest)) if first == "_count" => {
                if !rest.is_empty() {
                    return Err(PathError::Failure(iae("_count must be the last element in the path".into())));
                }
                Ok(Property::Number(s.doc_count as f64))
            }
            Some((first, rest)) => match s.aggs.iter().find(|a| a.name == *first) {
                Some(sub) => agg_property(sub, rest),
                None => Err(PathError::Failure(iae(format!("Cannot find an aggregation named [{first}] in [{}]", agg.name)))),
            },
        },
        Body::Leaf { prop, class, .. } => match prop {
            Prop::Single(v) => match path {
                [] => Ok(Property::Single(*v)),
                [p] if p == "value" => Ok(Property::Number(*v)),
                _ => Err(unsupported()),
            },
            Prop::BucketMetric(v) => match path {
                [] => Ok(Property::Single(*v)),
                [p] if p == "value" => Ok(Property::Number(*v)),
                [p] if p == "keys" => Ok(Property::Other("String[]")),
                _ => Err(unsupported()),
            },
            Prop::Derivative { value, normalized } => match path {
                [] => Ok(Property::Single(*value)),
                [p] if p == "value" => Ok(Property::Number(*value)),
                [p] if p == "normalized_value" => Ok(Property::Number(*normalized)),
                _ => Err(unsupported()),
            },
            Prop::Multi(f) => match path {
                [] => Ok(Property::Multi(f)),
                [p] => match f(p) {
                    Ok(v) => Ok(Property::Number(v)),
                    Err(ValueError::NumberFormat) => {
                        Err(PathError::Failure(DslError { kind: "number_format_exception", ..parsing(format!("For input string: \"{p}\"")) }))
                    }
                    Err(ValueError::Other(e)) => Err(PathError::Failure(e)),
                },
                _ => Err(unsupported()),
            },
            Prop::TopHits(props) => super::top_hits::property(&agg.name, props, path),
            Prop::Matrix(results) => super::matrix_stats::property(&agg.name, results, path),
            Prop::Scripted(props) => super::scripted_metric::property(&agg.name, props, path),
            Prop::Other => match path {
                [] => Ok(Property::Other(class)),
                _ => Err(unsupported()),
            },
        },
    }
}

/// InternalMultiBucketAggregation.InternalBucket.getProperty
pub(crate) fn bucket_property<'a>(bucket: &'a Bucket, path: &[String]) -> Result<Property<'a>, PathError> {
    let Some(first) = path.first() else {
        return Ok(Property::Other("InternalBucket"));
    };
    match first.as_str() {
        "_count" => {
            if path.len() > 1 {
                // "_count must be the last element in the path"
                return Err(PathError::InvalidPath);
            }
            Ok(Property::Number(bucket.doc_count as f64))
        }
        "_key" => {
            if path.len() > 1 {
                // "_key must be the last element in the path"
                return Err(PathError::InvalidPath);
            }
            Ok(match bucket.key.number() {
                Some(v) => Property::Number(v),
                None => Property::Other(bucket.key.class()),
            })
        }
        name => match bucket.aggs.iter().find(|a| a.name == name) {
            Some(agg) => agg_property(agg, &path[1..]),
            // "Cannot find an aggregation named [name] in [the aggregation]"
            None => Err(PathError::InvalidPath),
        },
    }
}
