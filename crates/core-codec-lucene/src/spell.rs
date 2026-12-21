// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/suggest/src/java/org/apache/lucene/search/spell/: DirectSpellChecker, SuggestMode,
//   SuggestWord, SuggestWordScoreComparator, SuggestWordFrequencyComparator,
//   LuceneLevenshteinDistance, LevenshteinDistance, JaroWinklerDistance, NGramDistance;
//   lucene/core/src/java/org/apache/lucene/search/FuzzyTermsEnum.java (next, bottomChanged)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// DirectSpellChecker: the terms of a field within one or two edits of a
// word, as FuzzyTermsEnum walks the terms of the whole reader (MultiTerms:
// every term once, its docFreq summed over the leaves), scored by the
// fuzzy boost or a string distance, the best `numSug` kept.
//
// FuzzyTermsEnum's switch to an automaton of fewer edits matters here:
// the spell checker reports its queue's lowest boost (which, with a string
// distance, is that distance's score) as the max non-competitive boost,
// and the enum, one term later, drops the edits whose best boost does not
// beat it, skipping the terms of more edits from then on. The walk is the
// reader's terms in order, the enum's automaton of the moment deciding
// which it returns (seeking the new automaton from the last term returned
// gives the same terms).
//
// JVM artifacts not ported (AGENTS.md §3a): the AttributeSource plumbing,
// ScoreTerm recycling, the CharsRefBuilder scratch, the termAsString
// laziness. java.util.PriorityQueue is a list whose least element (by
// ScoreTerm.compareTo) is found when needed: which element leaves it
// depends only on that order. setLowerCaseTerms is not ported:
// Elasticsearch always turns it off.

use std::cmp::Ordering;

use crate::automaton::Automaton;
use crate::levenshtein::FuzzyAutomatonBuilder;
use crate::reader::{BoxErr, IndexReader};

/// SuggestMode
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestMode {
    /// SUGGEST_WHEN_NOT_IN_INDEX
    WhenNotInIndex,
    /// SUGGEST_MORE_POPULAR
    MorePopular,
    /// SUGGEST_ALWAYS
    Always,
}

/// The comparator of the suggestions: SuggestWordScoreComparator or
/// SuggestWordFrequencyComparator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comparator {
    Score,
    Frequency,
}

/// StringDistance: DirectSpellChecker.INTERNAL_LEVENSHTEIN (the fuzzy
/// boost itself) or a distance of the two strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringDistance {
    Internal,
    /// LuceneLevenshteinDistance (Damerau-Levenshtein over code points)
    LuceneLevenshtein,
    /// LevenshteinDistance (over UTF-16 units)
    Levenshtein,
    /// JaroWinklerDistance (threshold 0.7)
    JaroWinkler,
    /// NGramDistance (n 2)
    NGram,
}

impl StringDistance {
    /// StringDistance.getDistance; the internal distance has none (the
    /// spell checker uses the fuzzy boost).
    pub fn distance(self, target: &str, other: &str) -> f32 {
        match self {
            StringDistance::Internal => unreachable!("INTERNAL_LEVENSHTEIN is not called"),
            StringDistance::LuceneLevenshtein => lucene_levenshtein(target, other),
            StringDistance::Levenshtein => levenshtein(target, other),
            StringDistance::JaroWinkler => jaro_winkler(target, other),
            StringDistance::NGram => ngram(target, other, 2),
        }
    }
}

/// LuceneLevenshteinDistance.getDistance: Damerau-Levenshtein over code
/// points, 1 - distance / the shorter length.
fn lucene_levenshtein(target: &str, other: &str) -> f32 {
    let t: Vec<u32> = target.chars().map(u32::from).collect();
    let o: Vec<u32> = other.chars().map(u32::from).collect();
    let (n, m) = (t.len(), o.len());
    if n == 0 || m == 0 {
        return if n == m { 0.0 } else { n.max(m) as f32 };
    }
    let mut d = vec![vec![0i32; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i as i32;
    }
    for j in 0..=m {
        d[0][j] = j as i32;
    }
    for j in 1..=m {
        let t_j = o[j - 1];
        for i in 1..=n {
            let cost = if t[i - 1] == t_j { 0 } else { 1 };
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && t[i - 1] == o[j - 2] && t[i - 2] == o[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + cost);
            }
        }
    }
    1.0f32 - (d[n][m] as f32 / m.min(n) as f32)
}

/// LevenshteinDistance.getDistance: over UTF-16 units, 1 - distance / the
/// longer length.
fn levenshtein(target: &str, other: &str) -> f32 {
    let sa: Vec<u16> = target.encode_utf16().collect();
    let o: Vec<u16> = other.encode_utf16().collect();
    let (n, m) = (sa.len(), o.len());
    if n == 0 || m == 0 {
        return if n == m { 1.0 } else { 0.0 };
    }
    let mut p: Vec<i32> = (0..=n as i32).collect();
    let mut d = vec![0i32; n + 1];
    for j in 1..=m {
        let t_j = o[j - 1];
        d[0] = j as i32;
        for i in 1..=n {
            let cost = if sa[i - 1] == t_j { 0 } else { 1 };
            d[i] = (d[i - 1] + 1).min(p[i] + 1).min(p[i - 1] + cost);
        }
        std::mem::swap(&mut p, &mut d);
    }
    1.0f32 - (p[n] as f32 / m.max(n) as f32)
}

/// JaroWinklerDistance.getDistance with its default threshold, over UTF-16
/// units.
fn jaro_winkler(s1: &str, s2: &str) -> f32 {
    const THRESHOLD: f32 = 0.7;
    let a: Vec<u16> = s1.encode_utf16().collect();
    let b: Vec<u16> = s2.encode_utf16().collect();
    // matches()
    let (max, min) = if a.len() > b.len() { (&a, &b) } else { (&b, &a) };
    let range = (max.len() as i32 / 2 - 1).max(0) as usize;
    let mut match_indexes = vec![-1i32; min.len()];
    let mut match_flags = vec![false; max.len()];
    let mut matches = 0usize;
    for mi in 0..min.len() {
        let c1 = min[mi];
        let start = mi.saturating_sub(range);
        let end = (mi + range + 1).min(max.len());
        for xi in start..end {
            if !match_flags[xi] && c1 == max[xi] {
                match_indexes[mi] = xi as i32;
                match_flags[xi] = true;
                matches += 1;
                break;
            }
        }
    }
    let ms1: Vec<u16> = (0..min.len()).filter(|&i| match_indexes[i] != -1).map(|i| min[i]).collect();
    let ms2: Vec<u16> = (0..max.len()).filter(|&i| match_flags[i]).map(|i| max[i]).collect();
    let transpositions = ms1.iter().zip(&ms2).filter(|(x, y)| x != y).count();
    let mut prefix = 0usize;
    for mi in 0..min.len() {
        if a[mi] == b[mi] {
            prefix += 1;
        } else {
            break;
        }
    }
    // getDistance
    let m = matches as f32;
    if m == 0.0 {
        return 0.0;
    }
    let half_transpositions = (transpositions / 2) as f32;
    let j = (m / a.len() as f32 + m / b.len() as f32 + (m - half_transpositions) / m) / 3.0;
    if j < THRESHOLD {
        j
    } else {
        j + (0.1f32).min(1.0f32 / max.len() as f32) * prefix as f32 * (1.0 - j)
    }
}

/// NGramDistance.getDistance with n-grams of `n`, over UTF-16 units.
fn ngram(source: &str, target: &str, n: usize) -> f32 {
    let s: Vec<u16> = source.encode_utf16().collect();
    let t: Vec<u16> = target.encode_utf16().collect();
    let (sl, tl) = (s.len(), t.len());
    if sl == 0 || tl == 0 {
        return if sl == tl { 1.0 } else { 0.0 };
    }
    if sl < n || tl < n {
        let cost = (0..sl.min(tl)).filter(|&i| s[i] == t[i]).count();
        return cost as f32 / sl.max(tl) as f32;
    }
    // the source with n - 1 leading zeros
    let mut sa = vec![0u16; sl + n - 1];
    sa[n - 1..].copy_from_slice(&s);
    let mut p: Vec<f32> = (0..=sl).map(|i| i as f32).collect();
    let mut d = vec![0f32; sl + 1];
    let mut t_j = vec![0u16; n];
    for j in 1..=tl {
        if j < n {
            for ti in 0..n - j {
                t_j[ti] = 0;
            }
            for ti in n - j..n {
                t_j[ti] = t[ti - (n - j)];
            }
        } else {
            t_j.copy_from_slice(&t[j - n..j]);
        }
        d[0] = j as f32;
        for i in 1..=sl {
            let mut cost = 0;
            let mut tn = n;
            for ni in 0..n {
                if sa[i - 1 + ni] != t_j[ni] {
                    cost += 1;
                } else if sa[i - 1 + ni] == 0 {
                    // discount matches on prefix
                    tn -= 1;
                }
            }
            let ec = cost as f32 / tn as f32;
            d[i] = java_min(java_min(d[i - 1] + 1.0, p[i] + 1.0), p[i - 1] + ec);
        }
        std::mem::swap(&mut p, &mut d);
    }
    1.0f32 - (p[sl] / tl.max(sl) as f32)
}

/// Math.min(float, float) (NaN never occurs here)
fn java_min(a: f32, b: f32) -> f32 {
    if a <= b {
        a
    } else {
        b
    }
}

/// SuggestWord: a suggested term, its score and document frequency.
#[derive(Debug, Clone, PartialEq)]
pub struct SuggestWord {
    pub string: String,
    pub score: f32,
    pub freq: i32,
}

/// String.compareTo: by UTF-16 units
fn java_string_compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

impl Comparator {
    /// SuggestWordScoreComparator / SuggestWordFrequencyComparator.compare
    pub fn compare(self, first: &SuggestWord, second: &SuggestWord) -> Ordering {
        let score = || {
            if first.score > second.score {
                Ordering::Greater
            } else if first.score < second.score {
                Ordering::Less
            } else {
                Ordering::Equal
            }
        };
        let freq = || first.freq.cmp(&second.freq);
        let primary = match self {
            Comparator::Score => score().then_with(freq),
            Comparator::Frequency => freq().then_with(score),
        };
        primary.then_with(|| java_string_compare(&second.string, &first.string))
    }
}

/// A failure of the spell checker's settings or run: the Java exception
/// type and message.
#[derive(Debug, Clone, PartialEq)]
pub struct SpellError {
    pub java_type: &'static str,
    pub message: String,
}

impl SpellError {
    fn iae(message: &str) -> Self {
        SpellError { java_type: "illegal_argument_exception", message: message.to_string() }
    }
}

/// DirectSpellChecker with its settings (setLowerCaseTerms(false)).
#[derive(Debug, Clone)]
pub struct DirectSpellChecker {
    max_edits: i32,
    min_prefix: i32,
    max_inspections: i32,
    accuracy: f32,
    threshold_frequency: f32,
    min_query_length: i32,
    max_query_length: i32,
    max_query_frequency: f32,
    comparator: Comparator,
    distance: StringDistance,
}

impl Default for DirectSpellChecker {
    fn default() -> Self {
        DirectSpellChecker {
            max_edits: 2,
            min_prefix: 1,
            max_inspections: 5,
            // SpellChecker.DEFAULT_ACCURACY
            accuracy: 0.5,
            threshold_frequency: 0.0,
            min_query_length: 4,
            max_query_length: i32::MAX,
            max_query_frequency: 0.01,
            comparator: Comparator::Score,
            distance: StringDistance::Internal,
        }
    }
}

impl DirectSpellChecker {
    pub fn set_max_edits(&mut self, max_edits: i32) -> Result<(), SpellError> {
        // LevenshteinAutomata.MAXIMUM_SUPPORTED_DISTANCE
        if !(1..=2).contains(&max_edits) {
            return Err(SpellError { java_type: "unsupported_operation_exception", message: "Invalid maxEdits".into() });
        }
        self.max_edits = max_edits;
        Ok(())
    }

    pub fn set_min_prefix(&mut self, min_prefix: i32) {
        self.min_prefix = min_prefix;
    }

    pub fn set_max_inspections(&mut self, max_inspections: i32) {
        self.max_inspections = max_inspections;
    }

    pub fn set_accuracy(&mut self, accuracy: f32) {
        self.accuracy = accuracy;
    }

    /// getThresholdFrequency
    pub fn threshold_frequency(&self) -> f32 {
        self.threshold_frequency
    }

    pub fn set_threshold_frequency(&mut self, threshold_frequency: f32) -> Result<(), SpellError> {
        if threshold_frequency >= 1.0 && threshold_frequency != (threshold_frequency as i32) as f32 {
            return Err(SpellError::iae("Fractional absolute document frequencies are not allowed"));
        }
        self.threshold_frequency = threshold_frequency;
        Ok(())
    }

    pub fn set_min_query_length(&mut self, min_query_length: i32) -> Result<(), SpellError> {
        if min_query_length > self.max_query_length {
            return Err(SpellError::iae("minQueryLength must not be greater than maxQueryLength"));
        }
        self.min_query_length = min_query_length;
        Ok(())
    }

    pub fn set_max_query_frequency(&mut self, max_query_frequency: f32) -> Result<(), SpellError> {
        if max_query_frequency >= 1.0 && max_query_frequency != (max_query_frequency as i32) as f32 {
            return Err(SpellError::iae("Fractional absolute document frequencies are not allowed"));
        }
        self.max_query_frequency = max_query_frequency;
        Ok(())
    }

    pub fn set_comparator(&mut self, comparator: Comparator) {
        self.comparator = comparator;
    }

    pub fn set_distance(&mut self, distance: StringDistance) {
        self.distance = distance;
    }

    /// suggestSimilar(term, numSug, ir, suggestMode) with the checker's
    /// accuracy: at most `num_sug` suggestions, best first.
    pub fn suggest_similar(
        &self,
        reader: &mut IndexReader,
        field: &str,
        text: &str,
        num_sug: i32,
        mode: SuggestMode,
    ) -> Result<Vec<SuggestWord>, SpellCheckFailure> {
        let terms = FieldTerms::of(reader, field)?;
        Ok(self.suggest_similar_in(&terms, text, num_sug, mode)?)
    }

    /// suggest_similar over the field's terms already gathered.
    pub fn suggest_similar_in(&self, terms: &FieldTerms, text: &str, num_sug: i32, mode: SuggestMode) -> Result<Vec<SuggestWord>, SpellError> {
        let text_length = text.chars().count() as i64;
        if text_length < self.min_query_length as i64 || text_length > self.max_query_length as i64 {
            return Ok(Vec::new());
        }
        let mut docfreq = terms.doc_freq(text.as_bytes());
        if mode == SuggestMode::WhenNotInIndex && docfreq > 0 {
            return Ok(Vec::new());
        }
        let max_doc = terms.max_doc;
        if self.max_query_frequency >= 1.0 && docfreq as f32 > self.max_query_frequency {
            return Ok(Vec::new());
        } else if docfreq > (self.max_query_frequency * max_doc as f32).ceil() as i32 {
            return Ok(Vec::new());
        }
        if mode != SuggestMode::MorePopular {
            docfreq = 0;
        }
        if self.threshold_frequency >= 1.0 {
            docfreq = docfreq.max(self.threshold_frequency as i32);
        } else if self.threshold_frequency > 0.0 {
            docfreq = docfreq.max((self.threshold_frequency * max_doc as f32) as i32 - 1);
        }
        let inspections = num_sug.wrapping_mul(self.max_inspections);
        // try ed=1 first, in case we get lucky
        let mut found = self.suggest_similar_ed(terms, text, inspections, docfreq, 1)?;
        if self.max_edits > 1 && (found.len() as i64) < inspections as i64 {
            // a HashSet of both: a term found with one edit kept as found
            let more = self.suggest_similar_ed(terms, text, inspections, docfreq, self.max_edits)?;
            for st in more {
                if !found.iter().any(|f| f.term == st.term) {
                    found.push(st);
                }
            }
        }
        let mut suggestions: Vec<SuggestWord> = found
            .into_iter()
            .map(|s| SuggestWord {
                string: s.term_as_string.unwrap_or_else(|| String::from_utf8_lossy(&s.term).into_owned()),
                score: s.score,
                freq: s.docfreq,
            })
            .collect();
        // timSort by the reversed comparator (a total order)
        suggestions.sort_by(|a, b| self.comparator.compare(b, a));
        if (num_sug as i64) < suggestions.len() as i64 {
            suggestions.truncate(num_sug.max(0) as usize);
        }
        Ok(suggestions)
    }

    /// suggestSimilar(term, numSug, ir, docfreq, editDistance, accuracy,
    /// spare): the queue of the best candidates within `edit_distance`.
    fn suggest_similar_ed(
        &self,
        terms: &FieldTerms,
        text: &str,
        num_sug: i32,
        docfreq: i32,
        edit_distance: i32,
    ) -> Result<Vec<ScoreTerm>, SpellError> {
        if !terms.exists {
            return Ok(Vec::new());
        }
        let prefix = self.min_prefix.max(edit_distance - 1);
        let mut fuzzy = FuzzyEnum::new(text, edit_distance, prefix)?;
        let query_term = text.as_bytes();
        let mut queue: Vec<ScoreTerm> = Vec::new();
        for (candidate, df) in &terms.terms {
            let Some(boost) = fuzzy.next(candidate) else {
                continue;
            };
            let mut score = boost;
            // ignore uncompetitive hits
            if queue.len() as i64 >= num_sug as i64 {
                let Some(least) = least(&queue) else {
                    // `stQueue.peek().boost` on an empty queue: the JVM's
                    // helpful NullPointerException text is what ES reports
                    return Err(SpellError {
                        java_type: "null_pointer_exception",
                        message: "Cannot read field \"boost\" because the return value of \"java.util.PriorityQueue.peek()\" is null"
                            .into(),
                    });
                };
                if score <= queue[least].boost {
                    continue;
                }
            }
            // ignore exact match of the same term
            if candidate.as_slice() == query_term {
                continue;
            }
            let df = df.0;
            if df <= docfreq {
                continue;
            }
            let term_as_string = if self.distance == StringDistance::Internal {
                None
            } else {
                let s = String::from_utf8_lossy(candidate).into_owned();
                score = self.distance.distance(text, &s);
                Some(s)
            };
            if score < self.accuracy {
                continue;
            }
            queue.push(ScoreTerm { term: candidate.clone(), boost: score, docfreq: df, term_as_string, score });
            // possibly drop entries from queue
            if queue.len() as i64 > num_sug as i64 {
                let i = least(&queue).expect("not empty");
                queue.swap_remove(i);
            }
            fuzzy.max_non_competitive_boost =
                if queue.len() as i64 >= num_sug as i64 { least(&queue).map_or(f32::NEG_INFINITY, |i| queue[i].boost) } else { f32::NEG_INFINITY };
        }
        Ok(queue)
    }
}

/// A failure while suggesting: of the settings' use, or of reading the
/// index.
#[derive(Debug)]
pub enum SpellCheckFailure {
    Spell(SpellError),
    Io(BoxErr),
}

impl From<SpellError> for SpellCheckFailure {
    fn from(e: SpellError) -> Self {
        SpellCheckFailure::Spell(e)
    }
}

impl From<BoxErr> for SpellCheckFailure {
    fn from(e: BoxErr) -> Self {
        SpellCheckFailure::Io(e)
    }
}

/// DirectSpellChecker.ScoreTerm
#[derive(Debug, Clone)]
struct ScoreTerm {
    term: Vec<u8>,
    boost: f32,
    docfreq: i32,
    term_as_string: Option<String>,
    score: f32,
}

/// ScoreTerm.compareTo: by boost, then by term descending (equal terms
/// equal)
fn score_term_compare(a: &ScoreTerm, b: &ScoreTerm) -> Ordering {
    if a.term == b.term {
        return Ordering::Equal;
    }
    if a.boost == b.boost {
        b.term.cmp(&a.term)
    } else {
        crate::suggest_lookup::java_float_compare(a.boost, b.boost)
    }
}

/// PriorityQueue.peek: the least element's index
fn least(queue: &[ScoreTerm]) -> Option<usize> {
    (0..queue.len()).reduce(|best, i| if score_term_compare(&queue[i], &queue[best]) == Ordering::Less { i } else { best })
}

/// The terms of a field over the whole reader (MultiTerms): each term once
/// with its docFreq summed over the leaves (deleted documents counted), and
/// the reader's maxDoc.
pub struct FieldTerms {
    /// each term's docFreq and totalTermFreq, summed over the leaves
    terms: std::collections::BTreeMap<Vec<u8>, (i32, i64)>,
    /// a leaf has the field (MultiTerms.getTerms is not null)
    exists: bool,
    max_doc: i32,
    /// Terms.getSumTotalTermFreq (MultiTerms sums the leaves')
    sum_total_term_freq: i64,
    /// Terms.size(): the leaf's number of terms when the reader has one
    /// leaf (getTerms returns its Terms), else -1 (MultiTerms)
    size: i64,
}

impl FieldTerms {
    /// MultiTerms.getTerms(reader, field)
    pub fn of(reader: &mut IndexReader, field: &str) -> Result<Self, BoxErr> {
        let mut terms = std::collections::BTreeMap::new();
        let mut exists = false;
        let mut max_doc = 0i32;
        let mut sum_total_term_freq = 0i64;
        let mut size = -1i64;
        let single = reader.leaves.len() == 1;
        for leaf in reader.leaves.iter_mut() {
            max_doc += leaf.seg.max_doc;
            if let Some(data) = leaf.seg.field_data(field)? {
                exists = true;
                sum_total_term_freq += data.sum_total_term_freq as i64;
                if single {
                    size = data.terms.len() as i64;
                }
                for (term, state) in &data.terms {
                    let e = terms.entry(term.clone()).or_insert((0, 0));
                    e.0 += state.doc_freq;
                    e.1 += state.total_term_freq;
                }
            }
        }
        Ok(FieldTerms { terms, exists, max_doc, sum_total_term_freq, size })
    }

    /// MultiTerms.getTerms is not null: a leaf has the field
    pub fn exists(&self) -> bool {
        self.exists
    }

    /// IndexReader.maxDoc
    pub fn max_doc(&self) -> i32 {
        self.max_doc
    }

    /// Terms.getSumTotalTermFreq
    pub fn sum_total_term_freq(&self) -> i64 {
        self.sum_total_term_freq
    }

    /// Terms.size()
    pub fn size(&self) -> i64 {
        self.size
    }

    /// IndexReader.docFreq
    pub fn doc_freq(&self, term: &[u8]) -> i32 {
        self.terms.get(term).map_or(0, |s| s.0)
    }

    /// TermsEnum.seekExact, then docFreq and totalTermFreq: None when the
    /// term is not in the field
    pub fn stats(&self, term: &[u8]) -> Option<(i32, i64)> {
        self.terms.get(term).copied()
    }
}

/// FuzzyTermsEnum over the reader's terms, fed each term in order: the
/// automata of 0..=maxEdits edits, the current maxEdits, and the max
/// non-competitive boost its user sets.
struct FuzzyEnum {
    automata: Vec<Automaton>,
    term: Vec<u8>,
    term_length: i32,
    max_edits: usize,
    /// the bottom the enum last saw
    bottom: f32,
    /// MaxNonCompetitiveBoostAttribute, set by the enum's user
    max_non_competitive_boost: f32,
    /// a bottom change seen while returning the last term, acted on at the
    /// next call (queuedBottom)
    queued: bool,
}

impl FuzzyEnum {
    fn new(text: &str, max_edits: i32, prefix_length: i32) -> Result<Self, SpellError> {
        let builder = FuzzyAutomatonBuilder::new(text, max_edits, prefix_length, true)
            .map_err(|e| SpellError { java_type: "illegal_argument_exception", message: e.message() })?;
        let automata = builder.build_automaton_set();
        let mut e = FuzzyEnum {
            max_edits: automata.len() - 1,
            automata,
            term: text.as_bytes().to_vec(),
            term_length: builder.term_length(),
            bottom: f32::NEG_INFINITY,
            max_non_competitive_boost: f32::NEG_INFINITY,
            queued: false,
        };
        // the constructor's bottomChanged(null)
        e.bottom_changed();
        Ok(e)
    }

    /// bottomChanged: while the bottom reaches the best boost of maxEdits
    /// edits, drop an edit (no competitive term is ever set: termAfter)
    fn bottom_changed(&mut self) {
        while self.max_edits > 0 {
            let max_boost = 1.0f32 - (self.max_edits as f32 / self.term_length as f32);
            if self.bottom < max_boost {
                break;
            }
            self.max_edits -= 1;
        }
    }

    /// next() when the walk reaches `term`: None when the enum of the
    /// moment does not return it, else its boost.
    fn next(&mut self, term: &[u8]) -> Option<f32> {
        if self.queued {
            self.bottom_changed();
            self.queued = false;
        }
        if !self.automata[self.max_edits].accepts_term(term, false) {
            return None;
        }
        // the exact edit distance
        let mut ed = self.max_edits;
        while ed > 0 {
            let k = ed - 1;
            let matches = if k == 0 { term == self.term.as_slice() } else { self.automata[k].accepts_term(term, false) };
            if matches {
                ed -= 1;
            } else {
                break;
            }
        }
        let boost = if ed == 0 {
            1.0
        } else {
            let code_points = std::str::from_utf8(term).map_or(term.len(), |s| s.chars().count()) as i32;
            1.0f32 - ed as f32 / code_points.min(self.term_length) as f32
        };
        if self.max_non_competitive_boost != self.bottom {
            self.bottom = self.max_non_competitive_boost;
            self.queued = true;
        }
        Some(boost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms(list: &[(&str, i32)], max_doc: i32) -> FieldTerms {
        FieldTerms {
            terms: list.iter().map(|(t, f)| (t.as_bytes().to_vec(), (*f, i64::from(*f)))).collect(),
            exists: true,
            max_doc,
            sum_total_term_freq: list.iter().map(|(_, f)| i64::from(*f)).sum(),
            size: list.len() as i64,
        }
    }

    #[test]
    fn distances() {
        assert_eq!(lucene_levenshtein("abcd", "abdc"), 0.75);
        assert_eq!(lucene_levenshtein("", "ab"), 2.0);
        assert_eq!(levenshtein("kitten", "sitting"), 1.0 - 3.0 / 7.0);
        assert_eq!(levenshtein("", ""), 1.0);
        assert_eq!(ngram("abcd", "abcd", 2), 1.0);
        assert_eq!(ngram("a", "ab", 2), 0.5);
        let jw = jaro_winkler("martha", "marhta");
        assert!((jw - 0.9611111).abs() < 1e-6, "{jw}");
        assert_eq!(jaro_winkler("abc", "xyz"), 0.0);
    }

    #[test]
    fn comparator_orders_score_then_freq_then_text() {
        let w = |s: &str, score: f32, freq: i32| SuggestWord { string: s.into(), score, freq };
        let mut v = vec![w("b", 0.5, 1), w("a", 0.5, 1), w("c", 0.75, 1), w("d", 0.5, 3)];
        v.sort_by(|a, b| Comparator::Score.compare(b, a));
        assert_eq!(v.iter().map(|x| x.string.as_str()).collect::<Vec<_>>(), ["c", "d", "a", "b"]);
        v.sort_by(|a, b| Comparator::Frequency.compare(b, a));
        assert_eq!(v.iter().map(|x| x.string.as_str()).collect::<Vec<_>>(), ["d", "c", "a", "b"]);
    }

    #[test]
    fn suggests_terms_within_two_edits() {
        let t = terms(&[("elastic", 3), ("elasticsearch", 1), ("plastic", 2), ("elastik", 1), ("elk", 4)], 100);
        let sc = DirectSpellChecker::default();
        let got = sc.suggest_similar_in(&t, "elastyc", 5, SuggestMode::Always).unwrap();
        // one edit from "elastyc": elastic and elastik (6/7 each), elastic
        // more frequent; plastic is two edits away (prefix "e" kept: no)
        assert_eq!(
            got.iter().map(|w| (w.string.as_str(), w.freq)).collect::<Vec<_>>(),
            [("elastic", 3), ("elastik", 1)]
        );
        assert_eq!(got[0].score, 1.0 - 1.0 / 7.0);
        // missing mode: nothing for a term in the index
        assert!(sc.suggest_similar_in(&t, "elastic", 5, SuggestMode::WhenNotInIndex).unwrap().is_empty());
        // too short a word
        assert!(sc.suggest_similar_in(&t, "elx", 5, SuggestMode::Always).unwrap().is_empty());
    }

    #[test]
    fn settings_checks() {
        let mut sc = DirectSpellChecker::default();
        assert_eq!(sc.set_max_edits(3).unwrap_err().message, "Invalid maxEdits");
        assert_eq!(sc.set_threshold_frequency(1.5).unwrap_err().message, "Fractional absolute document frequencies are not allowed");
        assert!(sc.set_threshold_frequency(2.0).is_ok());
        assert!(sc.set_max_query_frequency(0.5).is_ok());
    }
}
