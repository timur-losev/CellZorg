// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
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
//   index/mapper/RangeType.java (dvRangeQuery: the bounds a range field's
//     doc values query keeps)
//   lucene/queries/BinaryDocValuesRangeQuery.java (toString)
//
// Why a hit scored what it did. Lucene's Weight.explain builds the tree
// (core-codec-lucene weight_explain.rs); here the searcher is set up as
// Elasticsearch sets it up (LegacyBM25Similarity under a
// PerFieldSimilarity), the rescorers explain on top, and the tree is
// written as SearchHit and ExplainResponse write it.

use core_codec_lucene::explain::{register_java_numbers, ExplValue, Explanation, JavaNumbers};
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::Query;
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
/// own: a range field with doc values searches with an
/// IndexOrDocValuesQuery, which explains with its doc values weight, a
/// BinaryDocValuesRangeQuery keeping the bounds RangeType.dvRangeQuery
/// moved in (the ones the packed point range holds).
struct EsQueryText<'a> {
    types: FieldTypes<'a>,
}

impl QueryText for EsQueryText<'_> {
    fn text(&self, q: &Query, _field: &str) -> Option<String> {
        let Query::RangeField { field, range, relation } = q else {
            return None;
        };
        let mapped = self.types.mapped(field)?;
        let FieldKind::Range(ty, _) = mapped.kind else {
            return None;
        };
        if !mapped.doc_values {
            return None;
        }
        let (from, to) = range.split_at(range.len() / 2);
        Some(format!(
            "BinaryDocValuesRangeQuery(fieldName={field},queryType={},from={},to={})",
            relation.name(),
            point_bound(ty, from).java_string(),
            point_bound(ty, to).java_string()
        ))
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
    let text = EsQueryText { types: FieldTypes::Mapping(kinds) };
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
    let text = EsQueryText { types: FieldTypes::Mapping(kinds) };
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
