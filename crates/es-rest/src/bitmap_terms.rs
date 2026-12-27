// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/bitmap/src/main/java/org/elasticsearch/index/query/bitmapterms/BitmapTermsQueryBuilder.java
//     (fromXContent, the constructor's checks, doToQuery, integerValues, longValues)
//   modules/bitmap/src/main/java/org/elasticsearch/index/query/bitmapterms/{BitmapTermsQuery,BitmapBKDQuery}.java
//     (the constant score weight, toString, equals)
//   modules/bitmap/src/main/java/org/elasticsearch/index/query/bitmapterms/{IntBitmap,LongBitmap}.java
//     (deserialize, deserializePortable and its trailing bytes, hasNegativeValues, toString)
//
// The `bitmap_terms` query: the documents whose integer or long field holds
// a value of a base64 Roaring bitmap. The bitmap formats are read by the
// clean-room cr-roaring crate. JVM artifact: the merge scans of the two
// queries (a streaming walk of the terms or the BKD tree beside the
// bitmap's iterator, its cost estimates and caching rules) only choose how
// the matching documents are found; each segment's matches here are the
// field's terms (index_terms) or points whose value the bitmap holds.

use std::any::Any;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use core_codec_lucene::explain::{ExplValue, Explanation};
use core_codec_lucene::reader::{BoxErr, IndexReader, SegmentHandle};
use core_codec_lucene::search::{CustomQuery, DocPredicate, LeafPredicate, PredicateQuery, Query, ReaderRewrite};
use cr_roaring::{Bitmap32, Bitmap64, JavaError};
use es_index::errors::EsException;
use serde_json::Value;

use crate::dsl::{err, Cx, DslError, FieldKind, FieldTypes};
use crate::number_query::NumberType;

const NAME: &str = "bitmap_terms";

/// BitmapTermsQueryBuilder.fromXContent, then doToQuery on the shard
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")))?;
    let (mut field, mut value, mut boost, mut query_name) = (None, None, 1.0f32, None);
    for (k, v) in obj {
        let token = match v {
            Value::Object(_) => Some("START_OBJECT"),
            Value::Array(_) => Some("START_ARRAY"),
            Value::Null => Some("VALUE_NULL"),
            _ => None,
        };
        if let Some(token) = token {
            return Err(err("parsing_exception", format!("[{NAME}] unknown token [{token}] after [{k}]")));
        }
        match k.as_str() {
            "field" => field = Some(crate::dsl::value_to_string(v)?),
            "value" => value = Some(crate::dsl::value_to_string(v)?),
            "boost" => boost = crate::dsl::boost_value(NAME, v)?,
            "_name" => query_name = Some(crate::dsl::name_text(NAME, v)?),
            _ => return Err(err("parsing_exception", format!("[{NAME}] query does not support [{k}]"))),
        }
    }
    let field = field.ok_or_else(|| err("parsing_exception", format!("[{NAME}] requires a [field]")))?;
    let value = value.ok_or_else(|| err("parsing_exception", format!("[{NAME}] requires a [value]")))?;
    // the constructor (String.isBlank: whitespace up to U+0020 and the
    // Unicode white space)
    if field.chars().all(char::is_whitespace) {
        return Err(err("illegal_argument_exception", format!("[{NAME}] field name cannot be null or empty")));
    }
    crate::dsl::check_boost(NAME, body, boost)?;
    let FieldTypes::Mapping(map) = types;
    // the coordinator's mapping-free parse only checks the body
    if map.parse_only || map.coordinator {
        return crate::dsl::named(cx, NAME, query_name, Query::boosted(Query::MatchAll, boost));
    }
    let query = to_query(&field, &value, types)?;
    crate::dsl::named(cx, NAME, query_name, Query::boosted(query, boost))
}

/// doToQuery
fn to_query(field_name: &str, value: &str, types: &FieldTypes) -> Result<Query, DslError> {
    // getFieldType: an unmapped name fails first where the context
    // disallows unmapped fields (the percolator's)
    types.require_mapped(field_name)?;
    let field = types.resolve(field_name);
    let mapped = types.mapped(field);
    let long = match (types.kind(field), mapped) {
        (FieldKind::Number(NumberType::Integer), Some(m)) if m.indexed => false,
        (FieldKind::Number(NumberType::Long), Some(m)) if m.indexed => true,
        _ => {
            return Err(failure(
                format!(
                    "[{NAME}] query is not supported on field [{field_name}]: only supported on [integer] and [long] fields \
                     indexed with points or terms"
                ),
                None,
            ))
        }
    };
    let bytes = cr_roaring::base64::decode(value)
        .map_err(|e| failure(format!("[{NAME}] query expects a base64-encoded RoaringBitmap value"), Some(e)))?;
    let values = if long { long_values(&bytes)? } else { integer_values(&bytes)? };
    let terms = mapped.is_some_and(|m| m.index_terms);
    // the queries read the field as the request names it: an alias's own
    // name, which indexes nothing, so it matches no document
    Ok(Query::Custom(CustomQuery(Arc::new(BitmapQuery { field: field_name.to_string(), terms, values: Arc::new(values) }))))
}

/// SearchExecutionContext.toQuery's QueryShardException over the
/// IllegalArgumentException doToQuery throws, and what that wraps.
fn failure(reason: String, cause: Option<JavaError>) -> DslError {
    let mut thrown = EsException::new("illegal_argument_exception", reason.clone(), 400);
    thrown.is_elasticsearch = false;
    thrown.caused_by = cause.map(|c| {
        let mut e = EsException::new(c.error_type, c.reason.clone().unwrap_or_default(), 400);
        e.is_elasticsearch = false;
        e.null_reason = c.reason.is_none();
        Box::new(e)
    });
    let failed = crate::multi_term::failed(&reason);
    let mut whole = EsException::new("query_shard_exception", failed.reason.clone(), 400);
    whole.caused_by = Some(Box::new(thrown));
    DslError { to_query_cause: Some("illegal_argument_exception"), exception: Some(Box::new(whole)), ..failed }
}

/// The values of a bitmap as the queries read them, with what
/// IntBitmap.toString / LongBitmap.toString print.
#[derive(Debug, PartialEq, Eq)]
struct Values {
    long: bool,
    cardinality: u64,
    first: i64,
    last: i64,
    /// ascending (none is negative)
    sorted: Vec<i64>,
}

impl fmt::Display for Values {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let class = if self.long { "LongBitmap" } else { "IntBitmap" };
        if self.cardinality == 0 {
            return write!(f, "{class}(cardinality=0)");
        }
        write!(f, "{class}(cardinality={}, first={}, last={})", self.cardinality, self.first, self.last)
    }
}

/// integerValues: IntBitmap.deserialize (read, then validate), then the
/// negative values' refusal.
fn integer_values(bytes: &[u8]) -> Result<Values, DslError> {
    let invalid = |cause| failure(format!("[{NAME}] query value is not a valid serialized RoaringBitmap"), Some(cause));
    let bitmap = Bitmap32::read(bytes).map_err(invalid)?;
    if !bitmap.validate() {
        return Err(invalid(JavaError {
            error_type: "illegal_argument_exception",
            reason: Some("the bitmap's internal structure is not valid".into()),
        }));
    }
    // hasNegativeValues: the unsigned maximum has its sign bit set
    if !bitmap.is_empty() && bitmap.last().is_some_and(|v| (v as i32) < 0) {
        return Err(failure(
            format!("[{NAME}] query on [integer] field only supports non-negative values (0 to 2147483647)"),
            None,
        ));
    }
    Ok(Values {
        long: false,
        cardinality: bitmap.cardinality(),
        first: bitmap.first().map_or(0, |v| v as i32 as i64),
        last: bitmap.last().map_or(0, |v| v as i32 as i64),
        sorted: bitmap.values().into_iter().map(i64::from).collect(),
    })
}

/// longValues: LongBitmap.deserializePortable (read, refuse trailing
/// bytes, then the constructor's first value), then the negative values'
/// refusal.
fn long_values(bytes: &[u8]) -> Result<Values, DslError> {
    let invalid =
        |cause| failure(format!("[{NAME}] query value is not a valid serialized 64-bit RoaringBitmap in the portable format"), Some(cause));
    let (bitmap, trailing) = Bitmap64::read_portable(bytes).map_err(invalid)?;
    if trailing != 0 {
        return Err(invalid(JavaError {
            error_type: "illegal_argument_exception",
            reason: Some(format!("found {trailing} trailing byte(s) after a valid 64-bit RoaringBitmap; the value is malformed")),
        }));
    }
    let cardinality = bitmap.cardinality();
    let (first, last) = if cardinality == 0 {
        (0, 0)
    } else {
        (bitmap.first().map_err(invalid)?.unwrap_or(0) as i64, bitmap.last().unwrap_or(0) as i64)
    };
    if cardinality != 0 && last < 0 {
        return Err(failure(
            format!("[{NAME}] query on [long] field only supports non-negative values (0 to 9223372036854775807)"),
            None,
        ));
    }
    Ok(Values { long: true, cardinality, first, last, sorted: bitmap.values().into_iter().map(|v| v as i64).collect() })
}

/// BitmapTermsQuery (a field with index_terms) or BitmapBKDQuery (points)
/// before the reader is known: rewritten to the test over the reader's
/// live documents.
#[derive(Debug)]
struct BitmapQuery {
    field: String,
    terms: bool,
    values: Arc<Values>,
}

impl ReaderRewrite for BitmapQuery {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let live: BTreeMap<String, Vec<bool>> =
            reader.leaves.iter().filter_map(|l| l.live.as_ref().map(|bits| (l.seg.seg_name.clone(), bits.clone()))).collect();
        let predicate = BitmapMatch { field: self.field.clone(), terms: self.terms, values: self.values.clone() };
        Ok(Query::Predicate(PredicateQuery { predicate: Arc::new(predicate), live: Arc::new(live) }))
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other
            .as_any()
            .downcast_ref::<BitmapQuery>()
            .is_some_and(|o| o.field == self.field && o.terms == self.terms && o.values == self.values)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The queries' constant score weight.
#[derive(Debug)]
struct BitmapMatch {
    field: String,
    terms: bool,
    values: Arc<Values>,
}

impl BitmapMatch {
    /// The documents of a segment whose field holds a value of the bitmap.
    fn matching(&self, seg: &SegmentHandle) -> Result<Vec<bool>, BoxErr> {
        let mut hits = vec![false; seg.max_doc as usize];
        if self.values.sorted.is_empty() {
            return Ok(hits);
        }
        let width = if self.values.long { 8 } else { 4 };
        // NumericUtils.sortableBytesToInt / sortableBytesToLong
        let decode = |b: &[u8]| -> Option<i64> {
            match b.len() {
                4 => Some((u32::from_be_bytes([b[0], b[1], b[2], b[3]]) ^ 0x8000_0000) as i32 as i64),
                8 => {
                    let mut a = [0u8; 8];
                    a.copy_from_slice(b);
                    Some((u64::from_be_bytes(a) ^ 0x8000_0000_0000_0000) as i64)
                }
                _ => None,
            }
        };
        let held = |v: i64| self.values.sorted.binary_search(&v).is_ok();
        if self.terms {
            let mut handle = seg.fresh();
            let states: Vec<_> = match handle.field_data(&self.field)? {
                Some(data) => data
                    .terms
                    .iter()
                    .filter(|(t, _)| t.len() == width && decode(t).is_some_and(held))
                    .map(|(_, s)| s.clone())
                    .collect(),
                None => return Ok(hits),
            };
            for state in states {
                for (doc, _) in handle.postings(&self.field, &state)? {
                    hits[doc as usize] = true;
                }
            }
        } else if let Some(points) = seg.points(&self.field)? {
            for (packed, doc) in points {
                if packed.len() == width && decode(&packed).is_some_and(held) {
                    hits[doc as usize] = true;
                }
            }
        }
        Ok(hits)
    }
}

struct LeafMatch {
    hits: Vec<bool>,
}

impl LeafPredicate for LeafMatch {
    fn matches(&mut self, doc: i32) -> Result<bool, BoxErr> {
        Ok(self.hits.get(doc as usize).copied().unwrap_or(false))
    }
}

impl DocPredicate for BitmapMatch {
    fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> Result<Box<dyn LeafPredicate + 'a>, BoxErr> {
        Ok(Box::new(LeafMatch { hits: self.matching(seg)? }))
    }

    /// ConstantScoreWeight.explain
    fn explain_match(&self, boost: f32, description: String) -> Explanation {
        Explanation::matched(ExplValue::Float(boost), description, vec![])
    }

    fn class_name(&self) -> &'static str {
        if self.terms {
            "BitmapTermsQuery"
        } else {
            "BitmapBKDQuery"
        }
    }

    /// visit: the field
    fn field(&self) -> Option<&str> {
        Some(&self.field)
    }

    fn to_string(&self, _: &str) -> String {
        format!("{}(field={}, {})", self.class_name(), self.field, self.values)
    }

    fn equals(&self, other: &dyn DocPredicate) -> bool {
        other
            .as_any()
            .downcast_ref::<BitmapMatch>()
            .is_some_and(|o| o.field == self.field && o.terms == self.terms && o.values == self.values)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(b64: &str) -> Vec<u8> {
        cr_roaring::base64::decode(b64).unwrap()
    }

    fn chain(e: DslError) -> Vec<(String, Option<String>)> {
        let mut out = Vec::new();
        let mut cur = e.exception.map(|b| *b);
        while let Some(x) = cur {
            out.push((x.error_type.clone(), (!x.null_reason).then(|| x.reason.clone())));
            cur = x.caused_by.map(|b| *b);
        }
        out
    }

    #[test]
    fn integer_values_and_their_refusals() {
        let v = integer_values(&bytes("OjAAAAEAAAAAAAEAEAAAAAUACgA=")).unwrap();
        assert_eq!((v.sorted.clone(), v.to_string()), (vec![5, 10], "IntBitmap(cardinality=2, first=5, last=10)".to_string()));
        assert_eq!(integer_values(&bytes("OjAAAAAAAAA=")).unwrap().to_string(), "IntBitmap(cardinality=0)");
        // {5, -1}: a negative value
        let e = chain(integer_values(&bytes("OjAAAAIAAAAAAAAA//8AABgAAAAaAAAABQD//w==")).unwrap_err());
        assert_eq!(e.len(), 2);
        assert_eq!(e[1].1.as_deref(), Some("[bitmap_terms] query on [integer] field only supports non-negative values (0 to 2147483647)"));
        // a truncated bitmap: a buffer underflow with a null reason
        let e = chain(integer_values(&[0x3a, 0x30]).unwrap_err());
        assert_eq!(e[2], ("buffer_underflow_exception".to_string(), None));
    }

    #[test]
    fn long_values_and_their_refusals() {
        let v = long_values(&bytes(
            "AwAAAAAAAAAAAAAAOjAAAAEAAAAAAAAAEAAAAAEAAAEAADowAAABAAAAAAAAABAAAAAAAP///386MAAAAQAAAP//AAAQAAAA//8=",
        ))
        .unwrap();
        assert_eq!(v.sorted, vec![1, 1 << 40, i64::MAX]);
        assert_eq!(v.to_string(), format!("LongBitmap(cardinality=3, first=1, last={})", i64::MAX));
        let mut trailing = 0u64.to_le_bytes().to_vec();
        trailing.push(0);
        let e = chain(long_values(&trailing).unwrap_err());
        assert_eq!(
            e[2].1.as_deref(),
            Some("found 1 trailing byte(s) after a valid 64-bit RoaringBitmap; the value is malformed")
        );
    }
}
