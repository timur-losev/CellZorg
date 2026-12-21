// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/common/lucene/search/
//     SpanBooleanQueryRewriteWithMaxClause.java
//   server/src/main/java/org/apache/lucene/queries/SpanMatchNoDocsQuery.java
//
// SpanBooleanQueryRewriteWithMaxClause: the span rewrite method
// Elasticsearch gives a SpanMultiTermQueryWrapper (match_phrase_prefix
// over a token graph, span_multi): the terms the wrapped query's terms
// enum returns on each leaf in turn, collected into a set until it holds
// `max_expansions` of them; then, before the next term, the rewrite stops
// (a soft limit) or fails (a hard limit, with IndexSearcher's clause
// count in the message). No term is a SpanMatchNoDocsQuery of the field
// (here a SpanOrQuery of no clauses on the field: no spans, no terms), one
// term its SpanTermQuery, more a SpanOrQuery of them.
//
// Not reproduced: the order of the SpanOrQuery's clauses, which is the
// iteration order of a HashSet of SpanTermQuery (hashed with the JVM's
// per-start seed of BytesRef.hashCode); the clauses are in term order. Two
// clauses only meet at one position of a document as two terms indexed
// at the same position, whose spans are the same (width 0), so the order
// changes neither the hits nor their sloppy frequency.

use std::collections::BTreeSet;

use core_codec_lucene::multi_term::TermSelector;
use core_codec_lucene::reader::{BoxErr, IndexReader};
use core_codec_lucene::spans::{SpanQuery, SpanReaderRewrite};

/// SpanMatchNoDocsQuery(field, reason): a span query of the field that
/// matches no document.
pub(crate) fn span_match_no_docs(field: &str, reason: &str) -> SpanQuery {
    SpanQuery::NoSpans { field: field.to_string(), display: format!("SpanMatchNoDocsQuery(\"{reason}\")") }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpanBooleanRewriteWithMaxClause {
    /// MultiTermQuery.getField
    pub field: String,
    /// the wrapped MultiTermQuery's terms enum
    pub terms: TermSelector,
    /// MultiTermQuery.toString(), which the hard limit's message names
    pub query_string: String,
    pub max_expansions: i32,
    pub hard_limit: bool,
}

impl SpanBooleanRewriteWithMaxClause {
    /// rewrite over the terms the wrapped query's terms enum returns.
    pub(crate) fn rewrite_terms(&self, enumerated: Vec<Vec<u8>>) -> Result<SpanQuery, BoxErr> {
        let mut queries: BTreeSet<Vec<u8>> = BTreeSet::new();
        for term in enumerated {
            if queries.len() as i64 >= self.max_expansions as i64 {
                if self.hard_limit {
                    return Err(Box::new(
                        es_index::errors::EsException::new(
                            "status_exception",
                            format!(
                                "[{} ] exceeds maxClauseCount [ Boolean maxClauseCount is set to {}]",
                                self.query_string,
                                core_codec_lucene::intervals::max_clause_count()
                            ),
                            400,
                        ),
                    ));
                }
                break;
            }
            queries.insert(term);
        }
        let mut clauses: Vec<SpanQuery> =
            queries.into_iter().map(|term| SpanQuery::Term { field: self.field.clone(), term }).collect();
        Ok(match clauses.len() {
            0 => span_match_no_docs(&self.field, &format!("no expansion found for {}", self.query_string)),
            1 => clauses.pop().expect("one"),
            _ => SpanQuery::Or { field: Some(self.field.clone()), clauses },
        })
    }
}

impl SpanReaderRewrite for SpanBooleanRewriteWithMaxClause {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<SpanQuery, BoxErr> {
        self.rewrite_terms(core_codec_lucene::multi_term::enumerated_terms(reader, &self.field, &self.terms)?)
    }

    fn field(&self) -> &str {
        &self.field
    }

    fn equals(&self, other: &dyn SpanReaderRewrite) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    /// SpanMultiTermQueryWrapper.toString(field)
    fn describe(&self) -> String {
        format!("SpanMultiTermQueryWrapper({})", self.query_string)
    }
}
