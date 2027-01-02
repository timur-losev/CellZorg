// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below), and
//   apache/lucene 10.5.2 lucene/core/src/java/org/apache/lucene/
//   search/{IndexOrDocValuesQuery,PointRangeQuery,
//   SortedNumericDocValuesRangeQuery}.java, document/{RangeFieldQuery,
//   LongRange,DoubleRange}.java (toString; Apache-2.0, notice in
//   THIRD_PARTY_LICENSES.md)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/fetch/subphase/ExplainPhase.java (the query's explanation, then
//     each rescorer's)
//   search/SearchHit.java (buildExplanation; _shard and _node beside an
//     explanation)
//   index/shard/ShardId.java (toString)
//   index/similarity/SimilarityService.java (PerFieldSimilarity, the
//     searcher's similarity whose class the weights name)
//   index/mapper/RangeType.java (rangeQuery, dvRangeQuery: the bounds a
//     range field's doc values query keeps)
//   index/mapper/{NumberFieldMapper,DateFieldMapper}.java (rangeQuery: an
//     IndexOrDocValuesQuery over points and doc values)
//   lucene/queries/BinaryDocValuesRangeQuery.java (toString)
//   lucene/queries/XSortedSetDocValuesRangeQuery.java (the slow sorted set
//     range and exact queries every mapper builds in place of Lucene's)
//
// Why a hit scored what it did. Lucene's Weight.explain builds the tree
// (core-codec-lucene weight_explain.rs); here the searcher is set up as
// Elasticsearch sets it up (LegacyBM25Similarity under a
// PerFieldSimilarity), the rescorers explain on top, and the tree is
// written as SearchHit and ExplainResponse write it.

use core_codec_lucene::explain::{register_java_numbers, ExplValue, Explanation, JavaNumbers};
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::{DvMatcher, Query};
use core_codec_lucene::segment_writer::{sortable_int_to_float, sortable_long_to_double};
use es_data::range::{Bound, RangeType};
use core_codec_lucene::weight_explain::{explain_docs, ExplainContext, QueryText};
use es_index::errors::EsException;

use crate::dsl::{FieldKind, FieldMap, FieldTypes};
use crate::json::string;
use crate::rescore::{explain_failure, QueryRescorer};

/// The simple class name of the searcher's similarity
/// (SimilarityService.PerFieldSimilarity).
const SIMILARITY_NAME: &str = "PerFieldSimilarity";

/// How Lucene's explanations print numbers: as Java does.
fn java_numbers() {
    register_java_numbers(JavaNumbers { float: es_data::java_fmt::java_float, double: es_data::java_fmt::java_double });
}

/// The context explanations are built in: the searcher's similarity.
fn context<'a>(text: &'a EsQueryText<'a>) -> ExplainContext<'a> {
    java_numbers();
    // the shard searcher carries the node's query cache
    // (index.queries.cache.enabled is true by default, and no setting
    // turns it off here)
    ExplainContext {
        sim: crate::search::ES_DEFAULT_SIMILARITY,
        sim_name: SIMILARITY_NAME,
        text,
        query_cache: true,
    }
}

/// Query.toString of the queries Elasticsearch builds as classes of its
/// own, or as one of several Lucene classes the query tree does not tell
/// apart: a numeric, date or range field indexed with doc values searches
/// with an IndexOrDocValuesQuery (LongField.newRangeQuery and its kin,
/// RangeType.rangeQuery), which explains with its doc values weight; a
/// range field's doc values query is a BinaryDocValuesRangeQuery keeping
/// the bounds RangeType.dvRangeQuery moved in (the ones the packed point
/// range holds).
pub(crate) struct EsQueryText<'a> {
    types: FieldTypes<'a>,
}

/// The texts of a range query over points and doc values: the point
/// query's, the doc values query's, each where the field has them.
struct RangeTexts {
    index: Option<String>,
    dv: Option<String>,
}

impl<'a> EsQueryText<'a> {
    pub(crate) fn new(kinds: &'a FieldMap) -> Self {
        EsQueryText { types: FieldTypes::Mapping(kinds) }
    }

    fn range_texts(&self, q: &Query, default_field: &str) -> Option<RangeTexts> {
        let prefix = |f: &str| if f == default_field { String::new() } else { format!("{f}:") };
        match q {
            Query::RangeField { field, range, relation } => {
                let mapped = self.types.mapped(field)?;
                let FieldKind::Range(ty, _) = mapped.kind else {
                    return None;
                };
                let (from, to) = range.split_at(range.len() / 2);
                let (from, to) = (point_bound(ty, from).java_string(), point_bound(ty, to).java_string());
                Some(RangeTexts {
                    // RangeFieldQuery.toString over one dimension
                    index: mapped.indexed.then(|| format!("{}<ranges:[{from} : {to}]>", prefix(field))),
                    dv: mapped.doc_values.then(|| {
                        format!("BinaryDocValuesRangeQuery(fieldName={field},queryType={},from={from},to={to})", relation.name())
                    }),
                })
            }
            Query::PointRange { field, .. } | Query::LongRange { field, .. } | Query::IntRange { field, .. } => {
                let mapped = self.types.mapped(field)?;
                if !matches!(mapped.kind, FieldKind::Number(_) | FieldKind::Date(..)) && !is_float_type(mapped.type_name) {
                    return None;
                }
                let (index, dv) = numeric_bounds(q, mapped.type_name)?;
                Some(RangeTexts {
                    // PointRangeQuery.toString and
                    // SortedNumericDocValuesRangeQuery.toString
                    index: mapped.indexed.then(|| format!("{}[{} TO {}]", prefix(field), index.0, index.1)),
                    dv: mapped.doc_values.then(|| format!("{}[{} TO {}]", prefix(field), dv.0, dv.1)),
                })
            }
            _ => None,
        }
    }
}

fn is_float_type(type_name: &str) -> bool {
    matches!(type_name, "double" | "float")
}

/// The bounds of a numeric point range as its point type prints them and
/// as the doc values (sortable longs) hold them.
fn numeric_bounds(q: &Query, type_name: &str) -> Option<((String, String), (String, String))> {
    let longs = |lo: i64, hi: i64| ((lo.to_string(), hi.to_string()), (lo.to_string(), hi.to_string()));
    match q {
        Query::LongRange { lo, hi, .. } => Some(longs(*lo, *hi)),
        Query::IntRange { lo, hi, .. } => Some(longs(*lo as i64, *hi as i64)),
        Query::PointRange { lower, upper, .. } => {
            let int = |b: &[u8]| i32::from_be_bytes(b.try_into().expect("4 bytes")) ^ i32::MIN;
            let long = |b: &[u8]| i64::from_be_bytes(b.try_into().expect("8 bytes")) ^ i64::MIN;
            match (type_name, lower.len()) {
                ("double", 8) => Some((
                    (
                        es_data::java_fmt::java_double(sortable_long_to_double(long(lower))),
                        es_data::java_fmt::java_double(sortable_long_to_double(long(upper))),
                    ),
                    (long(lower).to_string(), long(upper).to_string()),
                )),
                ("float", 4) => Some((
                    (
                        crate::json::java_float(sortable_int_to_float(int(lower))),
                        crate::json::java_float(sortable_int_to_float(int(upper))),
                    ),
                    (int(lower).to_string(), int(upper).to_string()),
                )),
                ("double" | "float", _) => None,
                (_, 8) => Some(longs(long(lower), long(upper))),
                (_, 4) => Some(longs(int(lower) as i64, int(upper) as i64)),
                _ => None,
            }
        }
        _ => None,
    }
}

impl QueryText for EsQueryText<'_> {
    fn text(&self, q: &Query, field: &str) -> Option<String> {
        let texts = self.range_texts(q, field)?;
        match (texts.index, texts.dv) {
            // IndexOrDocValuesQuery.toString
            (Some(index), Some(dv)) => Some(format!("IndexOrDocValuesQuery(indexQuery={index}, dvQuery={dv})")),
            (index, dv) => index.or(dv),
        }
    }

    fn leaf_text(&self, q: &Query, field: &str) -> Option<String> {
        let texts = self.range_texts(q, field)?;
        texts.dv.or(texts.index)
    }

    fn class_name(&self, q: &Query) -> Option<&'static str> {
        match q {
            Query::ToParentBlockJoin { .. } => Some("ESToParentBlockJoinQuery"),
            // the keyword, ip, flattened, _routing and text fields' slow
            // range and exact queries over sorted set doc values
            Query::DocValues { matcher: DvMatcher::Range { .. }, .. } => Some("XSortedSetDocValuesRangeQuery"),
            Query::FunctionScore { function, .. } => {
                Some(if let Some(d) = function.0.as_any().downcast_ref::<crate::distance_feature::ScriptFieldDistance>() {
                    d.class_name()
                } else if function.0.as_any().is::<crate::script_score::ScriptScore>() {
                    "ScriptScoreQuery"
                } else if crate::percolator::is_percolate_weight(function) {
                    "PercolateQuery"
                } else {
                    "FunctionScoreQuery"
                })
            }
            _ => {
                let texts = self.range_texts(q, "")?;
                match (texts.index.is_some(), texts.dv.is_some(), q) {
                    (true, true, _) => Some("IndexOrDocValuesQuery"),
                    (false, true, Query::RangeField { .. }) => Some("BinaryDocValuesRangeQuery"),
                    (false, true, _) => Some("SortedNumericDocValuesRangeQuery"),
                    _ => None,
                }
            }
        }
    }
}

/// One end of a packed point range (LongRange, IntRange, FloatRange,
/// DoubleRange, InetAddressRange.encode) as the range type's value.
fn point_bound(ty: RangeType, b: &[u8]) -> Bound {
    let int = || i32::from_be_bytes(b[..4].try_into().expect("4 bytes")) ^ i32::MIN;
    let long = || i64::from_be_bytes(b[..8].try_into().expect("8 bytes")) ^ i64::MIN;
    match ty {
        RangeType::Integer => Bound::Int(int()),
        RangeType::Long | RangeType::Date => Bound::Long(long()),
        RangeType::Float => Bound::Float(sortable_int_to_float(int())),
        RangeType::Double => Bound::Double(sortable_long_to_double(long())),
        RangeType::Ip => Bound::Ip(b[..16].try_into().expect("16 bytes")),
    }
}

/// ExplainPhase.process for a hit (a shard-global doc): the searched
/// query's explanation, then each rescorer's over it.
pub(crate) fn explain_hit(
    reader: &mut IndexReader,
    query: &Query,
    kinds: &FieldMap,
    rescorers: &[QueryRescorer],
    rescored: &[Vec<i32>],
    doc: i32,
) -> Result<Explanation, EsException> {
    let text = EsQueryText::new(kinds);
    let cx = context(&text);
    let explanation = explain_doc(reader, query, doc, &cx)?;
    crate::rescore::explain(reader, rescorers, rescored, doc, explanation, &cx)
}

/// IndexSearcher.explain of a shard-global doc.
pub(crate) fn explain_doc(
    reader: &mut IndexReader,
    query: &Query,
    doc: i32,
    cx: &ExplainContext,
) -> Result<Explanation, EsException> {
    let leaf = reader.leaves.partition_point(|l| l.doc_base <= doc) - 1;
    let local = doc - reader.leaves[leaf].doc_base;
    let mut out = explain_docs(reader, query, cx, &[(leaf, local)]).map_err(|e| explain_failure(e, query))?;
    Ok(out.remove(0))
}

/// IndexSearcher.explain of a shard-global doc in the searcher's context.
pub(crate) fn explain_in_searcher(
    reader: &mut IndexReader,
    query: &Query,
    kinds: &FieldMap,
    doc: i32,
) -> Result<Explanation, EsException> {
    let text = EsQueryText::new(kinds);
    explain_doc(reader, query, doc, &context(&text))
}

/// XContentBuilder.value of the explanation's Number.
fn value(v: ExplValue) -> String {
    match v {
        ExplValue::Float(f) => crate::json::java_float(f),
        ExplValue::Double(d) => es_data::java_fmt::java_double(d),
        ExplValue::Long(l) => l.to_string(),
        ExplValue::Int(i) => i.to_string(),
    }
}

/// buildExplanation: value, description and the details, as an object's
/// fields (without its braces).
pub(crate) fn render_fields(e: &Explanation, out: &mut String) {
    out.push_str(r#""value":"#);
    out.push_str(&value(e.value));
    out.push_str(r#","description":"#);
    out.push_str(&string(&e.description));
    out.push_str(r#","details":["#);
    for (i, d) in e.details.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('{');
        render_fields(d, out);
        out.push('}');
    }
    out.push(']');
}

/// The explanation as an object.
pub(crate) fn render(e: &Explanation) -> String {
    let mut out = String::from("{");
    render_fields(e, &mut out);
    out.push('}');
    out
}

/// ShardId.toString: "[index][shard]".
pub(crate) fn shard_id(index: &str, shard: u32) -> String {
    format!("[{index}][{shard}]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explanations_render_as_search_hits_write_them() {
        java_numbers();
        let e = Explanation::float(
            1.5,
            "sum of:",
            vec![Explanation::matched(ExplValue::Long(3), "N, total number of documents with field", vec![])],
        );
        assert_eq!(
            render(&e),
            r#"{"value":1.5,"description":"sum of:","details":[{"value":3,"description":"N, total number of documents with field","details":[]}]}"#
        );
        assert_eq!(shard_id("i", 0), "[i][0]");
    }
}
