// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/bitmap/src/main/java/org/elasticsearch/index/query/bitmapterms/:
//   RoaringBitmapAggregationBuilder.java (PARSER: declareFields, not scriptable)
//   RoaringBitmapAggregatorFactory.java (createInternal, createUnmapped, doCreateInternal)
//   RoaringBitmapAggregator.java (the doc values collector, the terms index path and
//     its smallest term, negativeValue, buildAggregation, buildEmptyAggregation)
//   InternalRoaringBitmap.java (the reducer, doXContentBody, getProperty,
//     IntMutableBitmap.add's range check)
//
// The roaring_bitmap aggregation: the distinct non-negative values of an
// integer or long field, as a run-optimized Roaring bitmap in base64 (the
// formats are the clean-room cr-roaring crate's). JVM artifacts not carried
// over: the circuit breaker accounting of the bitmap's size, measured as
// it grows, and the cancellation checks between steps.

use serde_json::{Map, Value};

use core_codec_lucene::reader::IndexReader;
use cr_roaring::{Bitmap32, Bitmap64};

use super::histogram::string_value;
use super::{internal, unsupported, AggKind, AggSpec, Format, ShardAgg, Source};
use crate::dsl::{DslError, FieldKind, FieldTypes};
use crate::number_query::NumberType;

pub const NAME: &str = "roaring_bitmap";

/// RoaringBitmapAggregationBuilder's parameters
#[derive(Clone, Debug, PartialEq)]
pub struct RoaringBitmapSpec {
    /// the value of the docs without one
    pub missing: Option<Value>,
}

/// A shard's bitmap (InternalRoaringBitmap's width and bytes, kept
/// decoded: the reduce reads the containers' kinds the bytes carry).
#[derive(Clone, Debug, PartialEq)]
pub enum ShardBitmap {
    Int(Bitmap32),
    Long(Bitmap64),
}

fn iae(reason: impl Into<String>) -> DslError {
    DslError { kind: "illegal_argument_exception", reason: reason.into(), to_query_cause: None, caused_by: Vec::new(), exception: None }
}

/// RoaringBitmapAggregationBuilder.PARSER: the fields declareFields
/// declares (not scriptable, not formattable), then the required field.
pub fn parse(name: &str, b: &Map<String, Value>) -> Result<(AggKind, String), DslError> {
    let mut spec = RoaringBitmapSpec { missing: None };
    let mut field = None;
    for (k, v) in b {
        match k.as_str() {
            "field" => field = Some(string_value(NAME, k, v)?.to_string()),
            "missing" => spec.missing = Some(super::missing::parse(NAME, name, v)?),
            "value_type" => return Err(unsupported(format!("[{NAME}] option [{k}] is not supported yet"))),
            _ => {
                return Err(DslError {
                    kind: "x_content_parse_exception",
                    reason: crate::aliases::unknown_field(NAME, k, &["field", "missing", "value_type"]),
                    to_query_cause: None,
                    caused_by: Vec::new(),
                    exception: None,
                });
            }
        }
    }
    let field = field.ok_or_else(|| iae("Required one of fields [field], but none were specified."))?;
    Ok((AggKind::RoaringBitmap(Box::new(spec)), field))
}

/// The registry's NUMERIC sources alone: a date, boolean or range field is
/// not registered for the aggregation.
pub(super) fn unregistered_kind(kind: FieldKind) -> bool {
    matches!(kind, FieldKind::Date(..) | FieldKind::Boolean | FieldKind::Range(..))
}

/// RoaringBitmapAggregatorFactory.createInternal and doCreateInternal: one
/// owning bucket, then (with a values source) a mapped integer or long
/// field.
pub(super) fn check(spec: &AggSpec, r: &RoaringBitmapSpec, source: Source, types: &FieldTypes, ancestors: &[&AggKind]) -> Result<(), DslError> {
    if !super::auto_date_histogram::from_single(ancestors) {
        return Err(iae(format!(
            "[{NAME}] aggregation cannot be nested inside an aggregation that collects more than a single bucket."
        )));
    }
    // createUnmapped: no values source (an unmapped field without missing)
    if matches!(source, Source::Unmapped) && r.missing.is_none() {
        return Ok(());
    }
    if !matches!(source, Source::Long { .. } | Source::Double(_) | Source::Unmapped) {
        return Err(iae(format!("[{NAME}] aggregation requires a numeric field")));
    }
    let field = types.resolve(&spec.field);
    match types.kind(field) {
        FieldKind::Number(NumberType::Integer | NumberType::Long) => Ok(()),
        // ScaledFloatFieldType is no NumberFieldType
        FieldKind::Number(NumberType::ScaledFloat(_)) => Err(iae(format!("[{NAME}] aggregation requires a mapped [integer] or [long] field"))),
        FieldKind::Number(_) => {
            let type_name = types.mapped(field).map_or("", |m| m.type_name);
            Err(iae(format!(
                "[{NAME}] aggregation is not supported on field [{field}] of type [{type_name}]; only [integer] and [long] fields are supported"
            )))
        }
        _ => Err(iae(format!("[{NAME}] aggregation requires a mapped [integer] or [long] field"))),
    }
}

fn negative_value(value: i64) -> DslError {
    iae(format!("[{NAME}] aggregation only supports non-negative values, but field produced [{value}]"))
}

/// RoaringBitmapAggregator: each matching document's values (the missing
/// value for one without), refusing a negative one; at the top level
/// under a match_all query, a field with index_terms is read from each
/// segment without deletions as its terms, whose smallest is checked.
pub fn collect(
    reader: &IndexReader,
    matching: &[Vec<i32>],
    spec: &AggSpec,
    rb: &RoaringBitmapSpec,
    types: &FieldTypes,
    match_all_top: bool,
) -> Result<ShardAgg, DslError> {
    let field = types.resolve(&spec.field);
    let long = match types.kind(field) {
        FieldKind::Number(NumberType::Integer) => false,
        FieldKind::Number(NumberType::Long) => true,
        // createUnmapped
        _ => return Ok(ShardAgg::RoaringBitmap(None)),
    };
    let missing = match &rb.missing {
        Some(v) => Some(super::missing::number(v, Format::Raw)?.long),
        None => None,
    };
    let fallback = missing.map(|m| [m]);
    let terms_path = match_all_top && missing.is_none() && types.mapped(field).is_some_and(|m| m.index_terms);
    let mut values: Vec<i64> = Vec::new();
    for (leaf, docs) in reader.leaves.iter().zip(matching) {
        let by_doc = leaf.seg.numeric_dv_by_doc(field).map_err(internal)?;
        if terms_path && leaf.live.is_none() {
            // collectTerms: every value of the segment (all its documents
            // match), the smallest checked first
            let all: Vec<i64> = by_doc.iter().flatten().flatten().copied().collect();
            if let Some(&min) = all.iter().min() {
                if min < 0 {
                    return Err(negative_value(min));
                }
            }
            values.extend(all);
            continue;
        }
        for d in docs {
            let doc_values = by_doc.as_ref().map_or(&[][..], |v| v[*d as usize].as_slice());
            let doc_values = match (doc_values.is_empty(), &fallback) {
                (true, Some(m)) => &m[..],
                _ => doc_values,
            };
            for &v in doc_values {
                if v < 0 {
                    return Err(negative_value(v));
                }
                // IntMutableBitmap.add
                if !long && v > i32::MAX as i64 {
                    return Err(iae(format!("[{NAME}] integer field produced out-of-range value [{v}]")));
                }
                values.push(v);
            }
        }
    }
    values.sort_unstable();
    values.dedup();
    Ok(ShardAgg::RoaringBitmap(Some(if long {
        ShardBitmap::Long(Bitmap64::from_sorted(&values.iter().map(|&v| v as u64).collect::<Vec<_>>()))
    } else {
        ShardBitmap::Int(Bitmap32::from_sorted(&values.iter().map(|&v| v as u32).collect::<Vec<_>>()))
    })))
}

/// InternalRoaringBitmap's leader reducer: the unmapped results skipped,
/// the others ORed in order (widths must agree), run-optimized and
/// serialized; doXContentBody: the bytes in base64, null when unmapped
/// everywhere.
pub fn reduce(aggs: &[&ShardAgg]) -> Result<String, DslError> {
    let mut reduced: Option<ShardBitmap> = None;
    for a in aggs {
        let ShardAgg::RoaringBitmap(bitmap) = a else { unreachable!("a roaring_bitmap's shard results are bitmaps") };
        let Some(next) = bitmap else { continue };
        match (&mut reduced, next) {
            (None, next) => reduced = Some(next.clone()),
            (Some(ShardBitmap::Int(mine)), ShardBitmap::Int(b)) => mine.or(b),
            (Some(ShardBitmap::Long(mine)), ShardBitmap::Long(b)) => mine.or(b),
            _ => {
                return Err(super::composite::reduce_failure(iae(format!(
                    "[{NAME}] aggregation cannot reduce [integer] and [long] field results together"
                ))))
            }
        }
    }
    Ok(match reduced {
        None => r#"{"value":null}"#.to_string(),
        Some(ShardBitmap::Int(b)) => format!(r#"{{"value":"{}"}}"#, cr_roaring::base64::encode(&b.serialize())),
        Some(ShardBitmap::Long(b)) => format!(r#"{{"value":"{}"}}"#, cr_roaring::base64::encode(&b.serialize_portable())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reduce() {
        let int = |v: &[u32]| ShardAgg::RoaringBitmap(Some(ShardBitmap::Int(Bitmap32::from_sorted(v))));
        let unmapped = ShardAgg::RoaringBitmap(None);
        assert_eq!(reduce(&[&unmapped]).unwrap(), r#"{"value":null}"#);
        assert_eq!(reduce(&[&unmapped, &int(&[5]), &int(&[10])]).unwrap(), r#"{"value":"OjAAAAEAAAAAAAEAEAAAAAUACgA="}"#);
        let long = ShardAgg::RoaringBitmap(Some(ShardBitmap::Long(Bitmap64::from_sorted(&[1]))));
        let e = reduce(&[&int(&[5]), &long]).unwrap_err();
        assert_eq!(e.kind, "search_phase_execution_exception");
    }
}
