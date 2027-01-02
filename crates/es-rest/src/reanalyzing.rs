// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/ReanalyzingTextQuery.java
//     (scansEveryDocument: MATCHED_CLAUSES_SIMILARITY, matchedClausesScorer,
//      walkablePhrase, walkPhraseFreq; approximate)
//   server/src/main/java/org/elasticsearch/index/mapper/ReanalyzingIntervalsSource.java
//   server/src/main/java/org/elasticsearch/index/mapper/TextFamilyFieldType.java
//     (answersTextQueryFromValues, toReanalyzingQuery, *QueryFromValues)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java
//     (TextFieldType.answersFromValues, scansEveryDocument, readingValues)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldValueFetchers.java
//     (fromBinaryDocValues, fromParent, fromStoredFields, concat)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (MatchOnlyTextFieldType.toQuery, readingValues, getValueFetcherProvider,
//      sourceFieldFetcher)
//
// A text field that indexes no terms in a strictly columnar index answers
// its text queries by reading its values from its doc values and analyzing
// them again with its index analyzer. Every document is read, and the
// query is answered against an index of that document's tokens alone
// (MemoryIndex in the Java code; a map of each token to its positions
// here, which answers the same queries). Nothing weighs a term: a clause
// the document answers scores one, a constant-score clause its boost, so a
// match scores the number of its terms a document holds.
//
// JVM artifact: the MemoryIndex reused between documents and the cache of
// the values read are replaced by a map built per document.
//
// The wrap is applied where each clause is built (string_terms_query and
// the multi-term builders), not once around a whole match query: each
// term clause scores one either way. The difference is a boost inside the
// wrapped query, which MATCHED_CLAUSES_SIMILARITY ignores on a term and a
// clause wrapped alone keeps; the match family builds no such boost.
//
// A match_only_text field that indexes terms (without positions) answers
// its phrases the same way under a constant score, but only over the
// documents the phrase's terms name in its postings (approximate: each
// term of a phrase, any of a position's terms of a multi-phrase; every
// document for the other queries), and from its doc values when it has
// them, else from the stored `_source` (SourceValueFetcher.toString over
// the field's source paths). A segment that does not index the field
// matches nothing there. The score being constant, how the Java code
// weighs the matches it confirms does not show.
//
// A strictly columnar index's text field that indexes terms without
// positions answers its phrases the same way over the documents the
// phrase's terms name in its postings, the query first rewritten against
// the index (a phrase prefix expands over the index's terms), but weighs
// them as the wrapped query would be weighed: the field's similarity over
// its collection statistics and the statistics of the query's terms
// (those the index holds, visited in order, each once), fed the frequency
// the document's tokens give the query (FREQ_SIMILARITY: a term's
// frequency, an exact phrase's count of matches, a sloppy phrase's
// SloppyPhraseMatcher frequency) and the document's norm. The documents
// and frequencies are found here; the score is made where the boost the
// query's parents hand down is known (Query::DocFreqs).
//
// Its interval queries read the same values: each interval source of the
// field reads them over a one-document index of a document's tokens
// (ReanalyzingIntervalsSource), under an approximation that holds every
// document the source can match there (a term's postings, every document
// for the other rules). Evaluating the whole source over each document's
// tokens finds the same intervals, so each document of a segment indexing
// the field is read, and scored as IntervalQuery scores its intervals.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;

use core_codec_lucene::intervals::{IntervalsLeaf, IntervalsSource, TermPostings};
use core_codec_lucene::multi_term::{RewriteMethod, TermSelector};
use core_codec_lucene::reader::{BoxErr, IndexReader, SegmentHandle};
use core_codec_lucene::stored_fields::StoredValue;
use core_codec_lucene::search::{BinarySplit, CustomQuery, Query, ReaderRewrite};
use es_data::analysis::NamedAnalyzer;

use crate::multi_phrase_prefix::MultiPhrasePrefixQuery;

/// Where a text field reads its values (getValueFetcherProvider).
#[derive(Debug, Clone, PartialEq)]
pub enum ValuesFrom {
    /// its binary doc values (FieldValueFetchers.fromBinaryDocValues)
    DocValues(BinarySplit),
    /// the stored `_source` at these paths, the field's and those copying
    /// to it (sourceFieldFetcher)
    Source(Vec<String>),
    /// under synthetic source, a keyword's values: a multi-field's parent
    /// (FieldValueFetchers.fromParent) or the field's own keyword
    /// multi-field (delegateFieldFetcher), its stored values, else its doc
    /// values in ordinal order; then the copies of the values it does not
    /// keep (binary SeparateCount doc values when `true`, else a stored
    /// field). No keyword: the field's own copies alone.
    Kept { keyword: Option<String>, stored: bool, fallback: Option<(String, bool)> },
}

/// Where a text field reads its values, and how it analyzes them (the
/// index analyzer with the field's position increment gap).
#[derive(Debug, Clone, PartialEq)]
pub struct Values {
    pub from: ValuesFrom,
    pub analyzer: Arc<NamedAnalyzer>,
    pub position_increment_gap: u32,
    /// MatchOnlyTextFieldType.toQuery: the reading query under a
    /// ConstantScoreQuery
    pub constant_score: bool,
    /// the field indexes terms (scansEveryDocument false): the documents
    /// read are those the query's approximation finds in its postings
    pub approximate: bool,
}

/// How a match_only_text field that indexes terms confirms its phrases
/// (getValueFetcherProvider, once failIfNotIndexedForPhraseQueries passed).
#[derive(Debug, Clone, PartialEq)]
pub enum PhraseValues {
    /// by reading these values
    Read(Values),
    /// it cannot: no doc values and `_source` disabled (an
    /// IllegalArgumentException when the query is built)
    SourceDisabled,
    /// not served here: what is not
    Unsupported(String),
}

impl PhraseValues {
    /// The values to read, or the failure of a field that cannot read them.
    pub fn values(&self, field: &str) -> Result<&Values, crate::dsl::DslError> {
        match self {
            PhraseValues::Read(values) => Ok(values),
            PhraseValues::SourceDisabled => Err(crate::dsl::err(
                "illegal_argument_exception",
                format!("Field [{field}] of type [match_only_text] cannot run positional queries since [_source] is disabled."),
            )),
            PhraseValues::Unsupported(what) => Err(crate::dsl::unsupported(what.clone())),
        }
    }
}

/// ReanalyzingTextQuery: `query` answered over the tokens of each
/// document's values (every document's with scansEveryDocument).
#[derive(Debug)]
pub struct ReanalyzingTextQuery {
    field: String,
    query: Query,
    values: Values,
}

/// What a QueryVisitor meets in a custom query of a field's values: the
/// query a ReanalyzingTextQuery wraps (Ok), the field of a
/// MultiPhrasePrefixQuery or of an interval query reading values (Err);
/// None for any other.
pub fn visited(c: &CustomQuery) -> Option<Result<&Query, &str>> {
    let any = c.0.as_any();
    if let Some(r) = any.downcast_ref::<ReanalyzingTextQuery>() {
        return Some(Ok(&r.query));
    }
    if let Some(r) = any.downcast_ref::<ReanalyzingIntervalsQuery>() {
        return Some(Err(&r.field));
    }
    any.downcast_ref::<MultiPhrasePrefixQuery>().map(|q| Err(q.field()))
}

/// IntervalQuery(field, source) whose sources read the values of the
/// fields they name (ReanalyzingIntervalsSource): the query's field and
/// those of its rules' use_field.
#[derive(Debug)]
pub struct ReanalyzingIntervalsQuery {
    field: String,
    source: Arc<IntervalsSource>,
    /// each field read: the name the sources give it, the field indexed
    /// (an alias resolved) and its values; the query's field first
    fields: Vec<(String, String, Values)>,
}

/// The interval query of `source` whose fields' intervals are read from
/// their values.
pub fn intervals_reading_values(field: &str, source: Arc<IntervalsSource>, fields: Vec<(String, String, Values)>) -> Query {
    Query::Custom(CustomQuery(Arc::new(ReanalyzingIntervalsQuery { field: field.to_string(), source, fields })))
}

/// One document's tokens as the one-document segment a MemoryIndex is,
/// for each field that holds values in it: the field with positions, its
/// terms in order.
struct DocLeaf<'a> {
    fields: Vec<(&'a str, &'a DocTokens)>,
}

impl DocLeaf<'_> {
    fn tokens(&self, field: &str) -> Option<&DocTokens> {
        self.fields.iter().find(|(f, _)| *f == field).map(|(_, t)| *t)
    }
}

impl IntervalsLeaf for DocLeaf<'_> {
    fn terms(&mut self, field: &str) -> Result<Option<bool>, BoxErr> {
        Ok(self.tokens(field).map(|_| true))
    }

    fn accepted_terms(&mut self, field: &str, accept: &dyn Fn(&[u8]) -> bool) -> Result<Vec<Vec<u8>>, BoxErr> {
        Ok(match self.tokens(field) {
            Some(tokens) => tokens.sorted_terms().into_iter().filter(|t| accept(t)).map(<[u8]>::to_vec).collect(),
            None => Vec::new(),
        })
    }

    fn postings(&mut self, field: &str, term: &[u8]) -> Result<Option<Rc<TermPostings>>, BoxErr> {
        Ok(self
            .tokens(field)
            .and_then(|tokens| tokens.positions.get(term))
            .map(|p| Rc::new(TermPostings { docs: vec![0], positions: vec![p.clone()] })))
    }
}

impl ReaderRewrite for ReanalyzingIntervalsQuery {
    /// Each document of each segment indexing one of the fields read, the
    /// values of each field analyzed, and scored as IntervalScorer scores
    /// the intervals the source finds in them (the boost applied by the
    /// query around it).
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
        for leaf in reader.leaves.iter_mut() {
            // each field's values by document, in the segments indexing it
            let mut per_field: Vec<(&str, &Values, BTreeMap<i32, Vec<Option<Vec<u8>>>>)> = Vec::new();
            for (name, field, values) in &self.fields {
                if leaf.seg.field_data(field)?.is_none() {
                    continue;
                }
                if let Some(per_doc) = read_values(&values.from, &leaf.seg, field, |_| true)? {
                    let held = per_doc.into_iter().filter(|(_, v)| v.iter().any(Option::is_some)).collect();
                    per_field.push((name, values, held));
                }
            }
            let docs_read: BTreeSet<i32> = per_field.iter().flat_map(|(_, _, by_doc)| by_doc.keys().copied()).collect();
            let mut docs = Vec::new();
            for doc in docs_read {
                let tokens: Vec<(&str, DocTokens)> = per_field
                    .iter()
                    .filter_map(|(field, values, by_doc)| by_doc.get(&doc).map(|v| (*field, DocTokens::of(v, values))))
                    .collect();
                let mut one = DocLeaf { fields: tokens.iter().map(|(f, t)| (*f, t)).collect() };
                if let Some(&s) = core_codec_lucene::intervals::score_leaf(&mut one, &self.field, &self.source, 1.0)?.get(&0) {
                    docs.push((doc, s));
                }
            }
            if !docs.is_empty() {
                by_segment.insert(leaf.seg.seg_name.clone(), docs);
            }
        }
        Ok(Query::DocScores(Arc::new(by_segment)))
    }

    /// IntervalQuery.equals: the field and the source
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<ReanalyzingIntervalsQuery>().is_some_and(|o| o.field == self.field && o.source == self.source)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Each document's values the reader keeps, for the documents `wanted`
/// takes; None when the segment keeps none (no doc values for the field).
fn read_values(
    from: &ValuesFrom,
    seg: &SegmentHandle,
    field: &str,
    wanted: impl Fn(i32) -> bool,
) -> Result<Option<Vec<(i32, Vec<Option<Vec<u8>>>)>>, BoxErr> {
    Ok(match from {
        ValuesFrom::DocValues(split) => split
            .values_by_doc(seg, field)?
            .map(|per_doc| per_doc.into_iter().enumerate().map(|(d, v)| (d as i32, v)).filter(|(d, _)| wanted(*d)).collect()),
        ValuesFrom::Source(paths) => Some(source_values(seg, paths, wanted)?),
        ValuesFrom::Kept { keyword, stored, fallback } => {
            let mut per_doc: Vec<Vec<Option<Vec<u8>>>> = vec![Vec::new(); seg.max_doc.max(0) as usize];
            let stored_names: Vec<&str> = keyword
                .iter()
                .map(String::as_str)
                .filter(|_| *stored)
                .chain(fallback.iter().filter(|(_, binary)| !binary).map(|(name, _)| name.as_str()))
                .collect();
            if !stored_names.is_empty() {
                stored_values(seg, &stored_names, &mut per_doc)?;
            }
            if let Some(parent) = keyword.as_deref().filter(|_| !*stored) {
                // fromFieldData: the sorted, unique values of the document
                if let Some((ords, terms)) = seg.ordinal_dv_by_doc(parent)? {
                    for (doc, ords) in ords.into_iter().enumerate() {
                        let values: Vec<Option<Vec<u8>>> = ords.iter().map(|&o| terms.get(o as usize).cloned()).collect();
                        // the parent's values come before the fallback's
                        per_doc[doc].splice(0..0, values);
                    }
                }
            }
            if let Some((name, true)) = fallback {
                if let Some(copies) = crate::dsl::separate_count_split().values_by_doc(seg, name)? {
                    for (doc, values) in copies.into_iter().enumerate() {
                        per_doc[doc].extend(values);
                    }
                }
            }
            Some(per_doc.into_iter().enumerate().map(|(d, v)| (d as i32, v)).filter(|(d, _)| wanted(*d)).collect())
        }
    })
}

/// The stored values of the named fields, appended to each document's
/// values: the fields in the order named (fromStoredFields over one field,
/// then concat), each field's values in the order stored.
fn stored_values(seg: &SegmentHandle, names: &[&str], per_doc: &mut [Vec<Option<Vec<u8>>>]) -> Result<(), BoxErr> {
    let numbers: Vec<Option<i32>> = names.iter().map(|n| seg.fields.iter().find(|f| f.name == *n).map(|f| f.number)).collect();
    if numbers.iter().all(Option::is_none) {
        return Ok(());
    }
    for (doc, fields) in seg.stored_documents()?.into_iter().enumerate() {
        for number in numbers.iter().flatten() {
            for sf in fields.iter().filter(|sf| sf.field_number == *number) {
                let bytes = match &sf.value {
                    StoredValue::Str(s) => s.as_bytes().to_vec(),
                    StoredValue::Binary(b) => b.clone(),
                    _ => continue,
                };
                per_doc[doc].push(Some(bytes));
            }
        }
    }
    Ok(())
}

/// TextFamilyFieldType.toReanalyzingQuery: `query`, built as it is over an
/// index of the field's tokens, answered by reading the field's values.
pub fn reading_values(field: &str, query: Query, values: &Values) -> Query {
    match query {
        // a query matching nothing reads nothing (ReanalyzingTextQuery.rewrite)
        Query::MatchNone => Query::MatchNone,
        query => {
            let reading = Query::Custom(CustomQuery(Arc::new(ReanalyzingTextQuery {
                field: field.to_string(),
                query,
                values: values.clone(),
            })));
            match values.constant_score {
                true => Query::ConstantScore(Box::new(reading)),
                false => reading,
            }
        }
    }
}

/// ReanalyzingTextQuery.withoutWrappers: `query` with the queries reading
/// a field's values replaced by the queries they wrap, wherever they sit
/// under boolean, boost, constant-score and disjunction queries.
pub fn without_wrappers(query: &Query) -> Query {
    let all = |qs: &[Query]| qs.iter().map(without_wrappers).collect::<Vec<_>>();
    match query {
        Query::Custom(c) => match c.0.as_any().downcast_ref::<ReanalyzingTextQuery>() {
            Some(r) => without_wrappers(&r.query),
            None => query.clone(),
        },
        Query::ConstantScore(inner) => Query::ConstantScore(Box::new(without_wrappers(inner))),
        Query::Boost { query, boost } => Query::Boost { query: Box::new(without_wrappers(query)), boost: *boost },
        Query::Bool { must, should, must_not, filter, minimum_should_match } => Query::Bool {
            must: all(must),
            should: all(should),
            must_not: all(must_not),
            filter: all(filter),
            minimum_should_match: *minimum_should_match,
        },
        Query::DisMax { disjuncts, tie_breaker } => Query::DisMax { disjuncts: all(disjuncts), tie_breaker: *tie_breaker },
        q => q.clone(),
    }
}

/// One document's tokens: each term with the positions it holds, positions
/// running on from one value to the next past the analyzer's gap
/// (MemoryIndex.addField of each value).
struct DocTokens {
    positions: HashMap<Vec<u8>, Vec<i32>>,
}

impl DocTokens {
    fn of(values: &[Option<Vec<u8>>], v: &Values) -> DocTokens {
        let mut positions: HashMap<Vec<u8>, Vec<i32>> = HashMap::new();
        let mut position = -1i32;
        let mut first = true;
        for value in values.iter().flatten() {
            if !first {
                position += v.position_increment_gap as i32;
            }
            first = false;
            let analyzed = v.analyzer.analyze(&String::from_utf8_lossy(value));
            for t in analyzed.tokens {
                position += t.position_increment as i32;
                positions.entry(t.term.into_bytes()).or_default().push(position);
            }
            position += analyzed.final_position_increment as i32;
        }
        DocTokens { positions }
    }

    fn has(&self, term: &[u8]) -> bool {
        self.positions.contains_key(term)
    }

    /// Whether the document holds the phrase: a token of each of its
    /// terms (any of a position's alternatives) such that, each taken back
    /// by its offset in the phrase, they lie within `slop` of one another,
    /// a term repeated in the phrase taking a different token each time
    /// (PhraseQuery and MultiPhraseQuery: ExactPhraseMatcher for no slop,
    /// SloppyPhraseMatcher's matchLength <= slop otherwise).
    fn holds_phrase(&self, alternatives: &[Vec<&[u8]>], offsets: &[i32], slop: i32) -> bool {
        // each term's tokens: the token's term and its position less the
        // term's offset in the phrase
        let candidates: Vec<Vec<(&[u8], i32, i32)>> = alternatives
            .iter()
            .zip(offsets)
            .map(|(terms, &offset)| {
                terms
                    .iter()
                    .flat_map(|t| self.positions.get(*t).into_iter().flatten().map(move |&p| (*t, p, p - offset)))
                    .collect()
            })
            .collect();
        if candidates.is_empty() || candidates.iter().any(Vec::is_empty) {
            return false;
        }
        fn assign<'a>(
            candidates: &[Vec<(&'a [u8], i32, i32)>],
            i: usize,
            low: i32,
            slop: i32,
            used: &mut Vec<(&'a [u8], i32)>,
        ) -> bool {
            let Some(here) = candidates.get(i) else { return true };
            for &(term, position, shifted) in here {
                if shifted < low || shifted > low + slop || used.contains(&(term, position)) {
                    continue;
                }
                used.push((term, position));
                if assign(candidates, i + 1, low, slop, used) {
                    return true;
                }
                used.pop();
            }
            false
        }
        // the lowest shifted position of a match is one of the candidates'
        candidates.iter().flatten().any(|&(_, _, low)| assign(&candidates, 0, low, slop.max(0), &mut Vec::new()))
    }

    /// The document's terms, sorted (the order a terms enum walks them).
    fn sorted_terms(&self) -> Vec<&[u8]> {
        let mut terms: Vec<&[u8]> = self.positions.keys().map(Vec::as_slice).collect();
        terms.sort_unstable();
        terms
    }

    /// The distinct terms `accepts` takes.
    fn count_matching(&self, accepts: impl Fn(&[u8]) -> bool) -> usize {
        self.positions.keys().filter(|t| accepts(t)).count()
    }

    /// The positions of each phrase position's terms, merged and sorted
    /// (UnionPostingsEnum: duplicates kept); none where a position has no
    /// token.
    fn slot_positions(&self, slots: &[Vec<&[u8]>]) -> Option<Vec<Vec<i32>>> {
        let mut out = Vec::with_capacity(slots.len());
        for slot in slots {
            let mut merged: Vec<i32> = slot.iter().flat_map(|t| self.positions.get(*t).into_iter().flatten().copied()).collect();
            if merged.is_empty() {
                return None;
            }
            merged.sort_unstable();
            out.push(merged);
        }
        Some(out)
    }

    /// The frequency an index of the document's tokens gives a phrase
    /// (PhraseQuery, MultiPhraseQuery) under FREQ_SIMILARITY: without a
    /// slop, ExactPhraseMatcher's matches (each lead position whose
    /// followers sit at their offsets, a duplicate lead position counting
    /// again); with one, SloppyPhraseMatcher's frequency. None: no match.
    fn phrase_freq(&self, slots: &[Vec<&[u8]>], offsets: &[i32], slop: i32) -> Option<f32> {
        let per_slot = self.slot_positions(slots)?;
        if slop != 0 {
            let matcher_slots = slots.iter().zip(offsets).map(|(s, &o)| (o, s.iter().map(|t| t.to_vec()).collect())).collect();
            return core_codec_lucene::sloppy_phrase::SloppyPhraseMatcher::new(matcher_slots, slop).freq(per_slot);
        }
        let mut freq = 0u32;
        for &p in &per_slot[0] {
            if per_slot[1..].iter().zip(&offsets[1..]).all(|(ps, &o)| ps.binary_search(&(p + o - offsets[0])).is_ok()) {
                freq += 1;
            }
        }
        (freq > 0).then_some(freq as f32)
    }
}

/// The frequency the document's tokens give `query` (the wrapped query,
/// rewritten against the index) under FREQ_SIMILARITY, None where it does
/// not match: a term's frequency, a phrase's frequency.
fn freq(query: &Query, doc: &DocTokens) -> Result<Option<f32>, BoxErr> {
    Ok(match query {
        Query::Term { term, .. } | Query::TermWithStates { term, .. } => {
            doc.positions.get(term).map(|p| p.len() as f32).filter(|f| *f > 0.0)
        }
        Query::Phrase { terms, positions, slop, .. } => {
            let slots: Vec<Vec<&[u8]>> = terms.iter().map(|t| vec![t.as_slice()]).collect();
            doc.phrase_freq(&slots, positions, *slop)
        }
        Query::MultiPhrase { terms, positions, slop, .. } => {
            let slots: Vec<Vec<&[u8]>> = terms.iter().map(|ts| ts.iter().map(Vec::as_slice).collect()).collect();
            doc.phrase_freq(&slots, positions, *slop)
        }
        // FREQ_SIMILARITY ignores the boost
        Query::Boost { query, .. } => freq(query, doc)?,
        _ => return Err(unsupported("this query")),
    })
}

/// The terms a QueryVisitor.termCollector collects from the rewritten
/// query, in the order visited, each once (a LinkedHashSet).
fn collected_terms(query: &Query) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut add = |t: &Vec<u8>| {
        if !out.contains(t) {
            out.push(t.clone());
        }
    };
    match query {
        Query::Term { term, .. } | Query::TermWithStates { term, .. } => add(term),
        Query::Phrase { terms, .. } => terms.iter().for_each(add),
        Query::MultiPhrase { terms, .. } => terms.iter().flatten().for_each(add),
        Query::Boost { query, .. } => collected_terms(query).iter().for_each(add),
        _ => {}
    }
    out
}

/// The cost of the approximation on the segment: a term's docFreq; for a
/// phrase, the conjunction's (its cheapest clause), a clause of several
/// terms costing their sum.
fn approximation_cost(query: &Query, seg: &mut SegmentHandle, field: &str) -> Result<u64, BoxErr> {
    let Some(data) = seg.field_data(field)? else { return Ok(0) };
    let df = |t: &Vec<u8>| data.terms.get(t).map_or(0, |s| s.doc_freq as u64);
    Ok(match query {
        Query::Term { term, .. } | Query::TermWithStates { term, .. } => df(term),
        Query::Phrase { terms, .. } => terms.iter().map(df).min().unwrap_or(0),
        Query::MultiPhrase { terms, .. } => terms.iter().map(|ts| ts.iter().map(df).sum::<u64>()).min().unwrap_or(0),
        _ => 0,
    })
}

fn unsupported(what: &str) -> BoxErr {
    format!("{what} answered from the values of a text field is not supported yet").into()
}

/// The documents of a segment holding a term of the field.
fn term_docs(seg: &mut SegmentHandle, field: &str, term: &[u8]) -> Result<BTreeSet<i32>, BoxErr> {
    let state = seg.field_data(field)?.and_then(|d| d.terms.get(term).cloned());
    Ok(match state {
        Some(state) => seg.postings(field, &state)?.into_iter().map(|(doc, _)| doc).collect(),
        None => BTreeSet::new(),
    })
}

/// The documents of a segment holding a term of the field that starts
/// with `prefix`.
fn prefix_docs(seg: &mut SegmentHandle, field: &str, prefix: &[u8]) -> Result<BTreeSet<i32>, BoxErr> {
    let states: Vec<_> = match seg.field_data(field)? {
        Some(d) => d.terms.range(prefix.to_vec()..).take_while(|(t, _)| t.starts_with(prefix)).map(|(_, s)| s.clone()).collect(),
        None => Vec::new(),
    };
    let mut docs = BTreeSet::new();
    for state in states {
        docs.extend(seg.postings(field, &state)?.into_iter().map(|(doc, _)| doc));
    }
    Ok(docs)
}

/// ReanalyzingTextQuery.approximate over a segment: the documents a term
/// names; those holding each term of a phrase, any term of each position
/// of a multi-phrase; for a phrase prefix, those holding any term of each
/// position but the last, or, for one position alone, a term of each of
/// its prefixes (none for no position); None (every document) for any
/// other query.
fn approximation(query: &Query, seg: &mut SegmentHandle, field: &str) -> Result<Option<BTreeSet<i32>>, BoxErr> {
    let clauses: Vec<Vec<&[u8]>> = match query {
        Query::Term { term, .. } => vec![vec![term.as_slice()]],
        Query::Phrase { terms, .. } => terms.iter().map(|t| vec![t.as_slice()]).collect(),
        Query::MultiPhrase { terms, .. } => terms.iter().map(|ts| ts.iter().map(Vec::as_slice).collect()).collect(),
        Query::Custom(c) => match c.0.as_any().downcast_ref::<MultiPhrasePrefixQuery>() {
            Some(q) => match q.parts().0 {
                [] => return Ok(Some(BTreeSet::new())),
                [only] => {
                    let mut docs: Option<BTreeSet<i32>> = None;
                    for prefix in only {
                        let found = prefix_docs(seg, field, prefix)?;
                        docs = Some(match docs {
                            None => found,
                            Some(d) => d.intersection(&found).copied().collect(),
                        });
                    }
                    return Ok(Some(docs.unwrap_or_default()));
                }
                [rest @ .., _] => rest.iter().map(|ts| ts.iter().map(Vec::as_slice).collect()).collect(),
            },
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let mut docs: Option<BTreeSet<i32>> = None;
    for clause in clauses {
        let mut any = BTreeSet::new();
        for term in clause {
            any.extend(term_docs(seg, field, term)?);
        }
        docs = Some(match docs {
            None => any,
            Some(d) => d.intersection(&any).copied().collect(),
        });
    }
    Ok(Some(docs.unwrap_or_default()))
}

/// Each document's values at the source paths, for the documents `wanted`
/// takes: none for a document without a stored `_source`.
fn source_values(seg: &SegmentHandle, paths: &[String], wanted: impl Fn(i32) -> bool) -> Result<Vec<(i32, Vec<Option<Vec<u8>>>)>, BoxErr> {
    let Some(number) = seg.fields.iter().find(|f| f.name == "_source").map(|f| f.number) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for (doc, fields) in seg.stored_documents()?.into_iter().enumerate() {
        let doc = doc as i32;
        if !wanted(doc) {
            continue;
        }
        let bytes = fields.into_iter().find_map(|sf| match sf.value {
            StoredValue::Binary(b) if sf.field_number == number => Some(b),
            _ => None,
        });
        let Some(bytes) = bytes else { continue };
        let source = crate::update::from_node(&es_data::json::parse(&bytes).map_err(|e| e.message)?, false);
        let values: Vec<Option<Vec<u8>>> = paths
            .iter()
            .flat_map(|p| crate::term_vectors::source_values(&source, p))
            .map(|v| Some(v.into_bytes()))
            .collect();
        out.push((doc, values));
    }
    Ok(out)
}

/// The score the document's tokens give `query` under
/// MATCHED_CLAUSES_SIMILARITY, None where it does not match: a term-like
/// clause the document holds scores one whatever its boost, a
/// constant-score one its boost; a boolean query sums its scoring clauses.
fn score(query: &Query, doc: &DocTokens, boost: f32) -> Result<Option<f32>, BoxErr> {
    let hit = |b: bool, s: f32| if b { Some(s) } else { None };
    Ok(match query {
        Query::MatchAll => Some(boost),
        Query::MatchNone => None,
        Query::Term { term, .. } | Query::TermWithStates { term, .. } => hit(doc.has(term), 1.0),
        Query::Synonym { terms, .. } => hit(terms.iter().any(|t| doc.has(t)), 1.0),
        Query::TermSet { terms, .. } => hit(terms.iter().any(|t| doc.has(t)), boost),
        Query::Automaton { automaton, binary, .. } => hit(doc.count_matching(|t| automaton.accepts_term(t, *binary)) > 0, boost),
        Query::MultiTerm { terms: TermSelector::Automaton { automaton, binary }, method, .. } => {
            let n = doc.count_matching(|t| automaton.accepts_term(t, *binary));
            match method {
                _ if n == 0 => None,
                RewriteMethod::ConstantScore | RewriteMethod::ConstantScoreBlended | RewriteMethod::ConstantScoreBoolean => {
                    Some(boost)
                }
                // a TermQuery for each term it expands to, one point each
                RewriteMethod::ScoringBoolean => Some(n as f32),
                _ => return Err(unsupported("a multi-term query under a top-terms rewrite")),
            }
        }
        Query::MultiTerm { .. } => return Err(unsupported("a fuzzy query")),
        // a phrase is one clause, held or not (walkablePhrase for an exact
        // one; the index of the document's tokens for a sloppy one)
        Query::Phrase { terms, positions, slop, .. } => {
            let alternatives: Vec<Vec<&[u8]>> = terms.iter().map(|t| vec![t.as_slice()]).collect();
            hit(doc.holds_phrase(&alternatives, positions, *slop), 1.0)
        }
        Query::MultiPhrase { terms, positions, slop, .. } => {
            let alternatives: Vec<Vec<&[u8]>> = terms.iter().map(|ts| ts.iter().map(Vec::as_slice).collect()).collect();
            hit(doc.holds_phrase(&alternatives, positions, *slop), 1.0)
        }
        // MultiPhrasePrefixQuery rewritten over the document's own terms
        // (getPrefixTerms on the index of its tokens), then its phrase
        Query::Custom(c) => match c.0.as_any().downcast_ref::<MultiPhrasePrefixQuery>() {
            Some(q) => {
                let (arrays, positions, slop, max_expansions) = q.parts();
                let Some((last, rest)) = arrays.split_last() else { return Ok(None) };
                let terms = doc.sorted_terms();
                let mut expansions: Vec<&[u8]> = Vec::new();
                'prefixes: for prefix in last {
                    for t in terms.iter().filter(|t| t.starts_with(prefix)) {
                        if !expansions.contains(t) {
                            expansions.push(t);
                        }
                        if expansions.len() as i64 >= i64::from(max_expansions) {
                            break;
                        }
                    }
                    if expansions.len() as i64 > i64::from(max_expansions) {
                        break 'prefixes;
                    }
                }
                if expansions.is_empty() {
                    return Ok(None);
                }
                let mut alternatives: Vec<Vec<&[u8]>> = rest.iter().map(|ts| ts.iter().map(Vec::as_slice).collect()).collect();
                alternatives.push(expansions);
                hit(doc.holds_phrase(&alternatives, positions, slop), 1.0)
            }
            None => return Err(unsupported("this query")),
        },
        Query::ConstantScore(inner) => hit(score(inner, doc, 1.0)?.is_some(), boost),
        Query::Boost { query, boost: b } => score(query, doc, boost * b)?,
        Query::DisMax { disjuncts, tie_breaker } => {
            let mut scores = Vec::new();
            for d in disjuncts {
                if let Some(s) = score(d, doc, boost)? {
                    scores.push(s);
                }
            }
            let max = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            match scores.is_empty() {
                true => None,
                false => Some(max + tie_breaker * (scores.iter().sum::<f32>() - max)),
            }
        }
        Query::Bool { must, should, must_not, filter, minimum_should_match } => {
            let mut total = 0f32;
            for q in must {
                match score(q, doc, boost)? {
                    Some(s) => total += s,
                    None => return Ok(None),
                }
            }
            for q in filter {
                if score(q, doc, boost)?.is_none() {
                    return Ok(None);
                }
            }
            for q in must_not {
                if score(q, doc, boost)?.is_some() {
                    return Ok(None);
                }
            }
            let mut matched = 0;
            for q in should {
                if let Some(s) = score(q, doc, boost)? {
                    total += s;
                    matched += 1;
                }
            }
            // without a required clause, one optional clause at least
            let required = must.len() + filter.len();
            let min = if required == 0 { (*minimum_should_match).max(1) } else { *minimum_should_match };
            if (matched as i32) < min || (required == 0 && should.is_empty()) {
                return Ok(None);
            }
            Some(total)
        }
        _ => return Err(unsupported("this query")),
    })
}

impl ReanalyzingTextQuery {
    /// ReanalyzingTextQuery.rewrite then createWeight where the field
    /// indexes terms and the query is weighed: the wrapped query rewritten
    /// against the index, then the documents its approximation finds that
    /// it matches once read, each with its frequency, under the weight's
    /// statistics (none: the field or the query's terms are not in the
    /// index, which matches nothing).
    fn rewrite_weighted(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let query = match &self.query {
            // MultiPhrasePrefixQuery.rewrite: the last position expanded
            // over the index's terms
            Query::Custom(c) => match c.0.as_any().downcast_ref::<MultiPhrasePrefixQuery>() {
                Some(q) => q.rewrite(reader)?,
                None => return Err(unsupported("this query")),
            },
            // PhraseQuery.rewrite: one term is a TermQuery
            Query::Phrase { field, terms, .. } if terms.len() == 1 => Query::Term { field: field.clone(), term: terms[0].clone() },
            Query::Phrase { terms, .. } if terms.is_empty() => Query::MatchNone,
            q => q.clone(),
        };
        if matches!(query, Query::MatchNone) {
            return Ok(Query::MatchNone);
        }
        let terms = collected_terms(&query);
        if terms.is_empty() {
            return Err(format!("Query {query:?} doesn't have any term").into());
        }
        // IndexSearcher.collectionStatistics: null where no document has
        // the field
        let Some(collection) = core_codec_lucene::statistics::collection_statistics(reader, &self.field)? else {
            return Ok(Query::MatchNone);
        };
        let mut term_stats = Vec::new();
        for t in &terms {
            let (mut df, mut ttf) = (0u64, 0u64);
            for leaf in reader.leaves.iter_mut() {
                if let Some(state) = leaf.seg.field_data(&self.field)?.and_then(|d| d.terms.get(t)) {
                    df += state.doc_freq as u64;
                    ttf += state.total_term_freq.max(0) as u64;
                }
            }
            if df > 0 {
                term_stats.push(core_codec_lucene::statistics::term_statistics(reader, &self.field, t, df, ttf));
            }
        }
        if term_stats.is_empty() {
            return Ok(Query::MatchNone);
        }
        let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
        let mut costs: BTreeMap<String, u64> = BTreeMap::new();
        for leaf in reader.leaves.iter_mut() {
            if leaf.seg.field_data(&self.field)?.is_none() {
                continue;
            }
            let candidates = approximation(&query, &mut leaf.seg, &self.field)?.unwrap_or_default();
            if candidates.is_empty() {
                continue;
            }
            let cost = approximation_cost(&query, &mut leaf.seg, &self.field)?;
            let Some(per_doc) = read_values(&self.values.from, &leaf.seg, &self.field, |d| candidates.contains(&d))? else {
                continue;
            };
            let mut docs = Vec::new();
            for (doc, values) in per_doc {
                if values.iter().all(Option::is_none) {
                    continue;
                }
                if let Some(f) = freq(&query, &DocTokens::of(&values, &self.values))? {
                    docs.push((doc, f));
                }
            }
            if !docs.is_empty() {
                by_segment.insert(leaf.seg.seg_name.clone(), docs);
                costs.insert(leaf.seg.seg_name.clone(), cost);
            }
        }
        // the searcher's similarity for the field
        let sim = crate::search::ES_DEFAULT_SIMILARITY.field(reader, &self.field);
        Ok(Query::DocFreqs(Arc::new(core_codec_lucene::search::DocFreqs {
            query,
            field: self.field.clone(),
            sim,
            field_stats: core_codec_lucene::statistics::FieldStats::of(&collection),
            term_stats,
            by_segment,
            costs,
        })))
    }
}

impl ReaderRewrite for ReanalyzingTextQuery {
    /// Every document of every segment (or those the approximation
    /// finds) read, its values analyzed, and scored as the query asks of
    /// its tokens.
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        if self.values.approximate && !self.values.constant_score {
            return self.rewrite_weighted(reader);
        }
        let mut by_segment: BTreeMap<String, Vec<(i32, f32)>> = BTreeMap::new();
        for leaf in reader.leaves.iter_mut() {
            let candidates = match self.values.approximate {
                // collectionStatistics null: the segment does not index the field
                true if leaf.seg.field_data(&self.field)?.is_none() => continue,
                true => approximation(&self.query, &mut leaf.seg, &self.field)?,
                false => None,
            };
            if candidates.as_ref().is_some_and(BTreeSet::is_empty) {
                continue;
            }
            let wanted = |doc: i32| candidates.as_ref().is_none_or(|c| c.contains(&doc));
            let Some(per_doc) = read_values(&self.values.from, &leaf.seg, &self.field, wanted)? else {
                continue;
            };
            let mut docs = Vec::new();
            for (doc, values) in per_doc {
                if values.iter().all(Option::is_none) {
                    continue;
                }
                let tokens = DocTokens::of(&values, &self.values);
                if let Some(s) = score(&self.query, &tokens, 1.0)? {
                    docs.push((doc, s));
                }
            }
            if !docs.is_empty() {
                by_segment.insert(leaf.seg.seg_name.clone(), docs);
            }
        }
        Ok(Query::DocScores(Arc::new(by_segment)))
    }

    /// ReanalyzingTextQuery.equals: the query it wraps (the values and the
    /// analyzer are not compared).
    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<ReanalyzingTextQuery>().is_some_and(|o| o.query == self.query)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(values: &[&str]) -> DocTokens {
        let analysis = es_data::analysis::IndexAnalyzers::none();
        let v = Values {
            from: ValuesFrom::DocValues(crate::dsl::columnar_split(false)),
            analyzer: analysis.analyzer("standard"),
            position_increment_gap: 100,
            constant_score: false,
            approximate: false,
        };
        let values: Vec<Option<Vec<u8>>> = values.iter().map(|s| Some(s.as_bytes().to_vec())).collect();
        DocTokens::of(&values, &v)
    }

    fn term(t: &str) -> Query {
        Query::Term { field: "f".into(), term: t.as_bytes().to_vec() }
    }

    #[test]
    fn weighed_queries_read_the_frequency_of_the_document_tokens() {
        let doc = tokens(&["quick brown quick brown fox", "brown quick"]);
        let phrase = |terms: &[&str], positions: &[i32], slop: i32| Query::Phrase {
            field: "f".into(),
            terms: terms.iter().map(|t| t.as_bytes().to_vec()).collect(),
            positions: positions.to_vec(),
            slop,
        };
        // a term: its frequency across the values
        assert_eq!(freq(&term("quick"), &doc).unwrap(), Some(3.0));
        assert_eq!(freq(&term("lazy"), &doc).unwrap(), None);
        // an exact phrase: each of its matches, none across the gap
        assert_eq!(freq(&phrase(&["quick", "brown"], &[0, 1], 0), &doc).unwrap(), Some(2.0));
        assert_eq!(freq(&phrase(&["fox", "brown"], &[0, 1], 0), &doc).unwrap(), None);
        // a sloppy phrase: SloppyPhraseMatcher's weights, 1 / (1 + distance)
        let sloppy = freq(&phrase(&["brown", "quick"], &[0, 1], 1), &doc).unwrap().unwrap();
        assert!(sloppy > 1.0 && sloppy < 3.0, "{sloppy}");
        // a multi-phrase: a position's terms merged
        let multi = Query::MultiPhrase {
            field: "f".into(),
            terms: vec![vec![b"quick".to_vec(), b"brown".to_vec()], vec![b"fox".to_vec()]],
            positions: vec![0, 1],
            slop: 0,
        };
        assert_eq!(freq(&multi, &doc).unwrap(), Some(1.0));
        assert_eq!(collected_terms(&multi), [b"quick".to_vec(), b"brown".to_vec(), b"fox".to_vec()]);
    }

    #[test]
    fn clauses_score_one_each_and_phrases_keep_their_order() {
        let doc = tokens(&["the quick brown fox jumps"]);
        let should = |qs: Vec<Query>| Query::Bool { must: vec![], should: qs, must_not: vec![], filter: vec![], minimum_should_match: 0 };
        assert_eq!(score(&should(vec![term("quick"), term("brown")]), &doc, 1.0).unwrap(), Some(2.0));
        assert_eq!(score(&should(vec![term("quick"), term("nothing")]), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&should(vec![term("nothing")]), &doc, 1.0).unwrap(), None);
        // a term ignores the boost; a constant score keeps it
        assert_eq!(score(&Query::Boost { query: Box::new(term("fox")), boost: 3.0 }, &doc, 1.0).unwrap(), Some(1.0));
        let cs = Query::ConstantScore(Box::new(term("fox")));
        assert_eq!(score(&Query::Boost { query: Box::new(cs), boost: 3.0 }, &doc, 1.0).unwrap(), Some(3.0));
        let phrase = |a: &str, b: &str| Query::Phrase {
            field: "f".into(),
            terms: vec![a.as_bytes().to_vec(), b.as_bytes().to_vec()],
            positions: vec![0, 1],
            slop: 0,
        };
        assert_eq!(score(&phrase("quick", "brown"), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&phrase("brown", "quick"), &doc, 1.0).unwrap(), None);
        // the gap keeps a phrase from spanning two values
        let two = tokens(&["london heathrow", "airport"]);
        assert_eq!(score(&phrase("heathrow", "airport"), &two, 1.0).unwrap(), None);
        // a slop moves the terms apart or reorders them
        let sloppy = |a: &str, b: &str, slop: i32| Query::Phrase {
            field: "f".into(),
            terms: vec![a.as_bytes().to_vec(), b.as_bytes().to_vec()],
            positions: vec![0, 1],
            slop,
        };
        assert_eq!(score(&sloppy("quick", "fox", 1), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&sloppy("quick", "fox", 0), &doc, 1.0).unwrap(), None);
        assert_eq!(score(&sloppy("brown", "quick", 2), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&sloppy("brown", "quick", 1), &doc, 1.0).unwrap(), None);
        // a repeated term takes two tokens
        assert_eq!(score(&sloppy("fox", "fox", 5), &doc, 1.0).unwrap(), None);
    }

    #[test]
    fn phrase_prefixes_expand_over_the_document_terms() {
        let doc = tokens(&["a long story", "small stones"]);
        let prefix = |terms: &[&str], max_expansions: i32| {
            let arrays: Vec<Vec<Vec<u8>>> = terms.iter().map(|t| vec![t.as_bytes().to_vec()]).collect();
            let positions = (0..terms.len() as i32).collect();
            MultiPhrasePrefixQuery::query("f", arrays, positions, 0, max_expansions)
        };
        assert_eq!(score(&prefix(&["long", "st"], 50), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&prefix(&["sto"], 50), &doc, 1.0).unwrap(), Some(1.0));
        assert_eq!(score(&prefix(&["long", "sm"], 50), &doc, 1.0).unwrap(), None);
        // the expansions stop at the limit, in term order: "stones" first
        assert_eq!(score(&prefix(&["long", "st"], 1), &doc, 1.0).unwrap(), None);
        assert_eq!(score(&prefix(&["zz"], 50), &doc, 1.0).unwrap(), None);
    }

    #[test]
    fn intervals_read_the_document_tokens() {
        use core_codec_lucene::intervals as iv;
        let doc = tokens(&["wild animals in the wild"]);
        let phrase = iv::phrase(vec![iv::term(b"wild"), iv::term(b"animals")]);
        let mut leaf = DocLeaf { fields: vec![("f", &doc)] };
        // one interval as long as the phrase: a frequency of one
        assert_eq!(iv::score_leaf(&mut leaf, "f", &phrase, 1.0).unwrap().into_iter().collect::<Vec<_>>(), vec![(0, 0.5)]);
        let reversed = iv::phrase(vec![iv::term(b"animals"), iv::term(b"wild")]);
        assert!(iv::score_leaf(&mut leaf, "f", &reversed, 1.0).unwrap().is_empty());
        // the leaf holds its own field alone
        let mut other = DocLeaf { fields: vec![("g", &doc)] };
        assert!(iv::score_leaf(&mut other, "f", &phrase, 1.0).unwrap().is_empty());
    }
}
