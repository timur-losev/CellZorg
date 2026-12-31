// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/search/suggest/: term/{TermSuggestionBuilder, TermSuggester,
//   TermSuggestion, TermSuggestionContext}, DirectSpellcheckerSettings, SortBy, SuggestionBuilder
//   (populateCommonFields), Suggest (Suggestion.reduce and trim, Entry.reduce, Option.mergeInto,
//   toXContent), phrase/DirectCandidateGenerator (analyze)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The term suggester: each token of the analyzed text, with the terms of
// the field Lucene's DirectSpellChecker finds near it on the shard,
// merged across shards by text (the best score, the frequencies summed)
// and sorted by score or frequency.

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::spell::{self, Comparator, DirectSpellChecker, StringDistance, SuggestMode};
use core_analysis_lucene::Analyzer;
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::json::{java_float, string};

/// TermSuggestionBuilder.SUGGESTION_NAME
pub(crate) const SUGGESTION_NAME: &str = "term";

/// TermSuggestionBuilder: the suggester's own settings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TermSpec {
    pub(crate) field: String,
    pub(crate) analyzer: Option<String>,
    pub(crate) size: Option<i32>,
    pub(crate) shard_size: Option<i32>,
    mode: SuggestMode,
    accuracy: f32,
    sort: Comparator,
    distance: StringDistance,
    max_edits: i32,
    max_inspections: i32,
    max_term_freq: f32,
    prefix_length: i32,
    min_word_length: i32,
    min_doc_freq: f32,
}

impl TermSpec {
    /// TermSuggestionBuilder.doWriteTo's options, the enums by ordinal
    pub(crate) fn wire_options(&self) -> es_transport::search::TermSuggestionOptions {
        es_transport::search::TermSuggestionOptions {
            suggest_mode: match self.mode {
                SuggestMode::WhenNotInIndex => 0,
                SuggestMode::MorePopular => 1,
                SuggestMode::Always => 2,
            },
            accuracy: self.accuracy,
            sort: match self.sort {
                Comparator::Score => 0,
                Comparator::Frequency => 1,
            },
            string_distance: match self.distance {
                StringDistance::Internal => 0,
                StringDistance::LuceneLevenshtein => 1,
                StringDistance::Levenshtein => 2,
                StringDistance::JaroWinkler => 3,
                StringDistance::NGram => 4,
            },
            max_edits: self.max_edits,
            max_inspections: self.max_inspections,
            max_term_freq: self.max_term_freq,
            prefix_length: self.prefix_length,
            min_word_length: self.min_word_length,
            min_doc_freq: self.min_doc_freq,
        }
    }
}

fn parsing(v: &JNode, reason: String) -> EsException {
    EsException::parsing(v.line, v.column, reason)
}

/// XContentParser.floatValue (coercing): Float.parseFloat of a number's or
/// a string's text
pub(crate) fn float_value(v: &JNode) -> Result<f32, EsException> {
    match &v.val {
        JVal::Num { raw, .. } => es_data::document::java_parse_float(raw).map_err(Into::into),
        JVal::Str(s) => es_data::document::java_parse_float(s).map_err(Into::into),
        // not numeric: the error intValue gives too
        _ => Err(crate::documents::int_value(v).expect_err("not a number")),
    }
}

/// Enum.valueOf on the upper-cased text (SuggestMode.resolve, SortBy.resolve)
pub(crate) fn value_of<T: Copy>(class: &str, text: &str, constants: &[(&str, T)]) -> Result<T, EsException> {
    let upper = text.to_uppercase();
    constants
        .iter()
        .find(|(name, _)| *name == upper)
        .map(|(_, v)| *v)
        .ok_or_else(|| EsException::illegal_argument(format!("No enum constant {class}.{upper}")))
}

/// TermSuggestionBuilder.fromXContent: values only, each set through its
/// checked setter.
pub(crate) fn parse(node: &JNode) -> Result<TermSpec, EsException> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut spec = TermSpec {
        field: String::new(),
        analyzer: None,
        size: None,
        shard_size: None,
        mode: SuggestMode::WhenNotInIndex,
        accuracy: 0.5,
        sort: Comparator::Score,
        distance: StringDistance::Internal,
        max_edits: 2,
        max_inspections: 5,
        max_term_freq: 0.01,
        prefix_length: 1,
        min_word_length: 4,
        min_doc_freq: 0.0,
    };
    let mut field = None;
    for (name, v) in fields {
        // Token.isValue: strings, numbers and booleans
        if !matches!(v.val, JVal::Str(_) | JVal::Num { .. } | JVal::Bool(_)) {
            return Err(parsing(v, format!("suggester[term] parsing failed on [{name}]")));
        }
        let text = || v.val.text().unwrap_or_default();
        let int = || crate::documents::int_value(v);
        let iae = |m: &str| Err(EsException::illegal_argument(m));
        match name.as_str() {
            "analyzer" => spec.analyzer = Some(text()),
            "field" => field = Some(text()),
            "size" => {
                let size = int()?;
                if size <= 0 {
                    return iae("size must be positive");
                }
                spec.size = Some(size);
            }
            "shard_size" => spec.shard_size = Some(int()?),
            "suggest_mode" => {
                spec.mode = value_of(
                    "org.elasticsearch.search.suggest.term.TermSuggestionBuilder.SuggestMode",
                    &text(),
                    &[("MISSING", SuggestMode::WhenNotInIndex), ("POPULAR", SuggestMode::MorePopular), ("ALWAYS", SuggestMode::Always)],
                )?
            }
            "accuracy" => {
                let accuracy = float_value(v)?;
                if !(0.0..=1.0).contains(&accuracy) {
                    return iae("accuracy must be between 0 and 1");
                }
                spec.accuracy = accuracy;
            }
            "sort" => {
                spec.sort = value_of(
                    "org.elasticsearch.search.suggest.SortBy",
                    &text(),
                    &[("SCORE", Comparator::Score), ("FREQUENCY", Comparator::Frequency)],
                )?
            }
            "string_distance" => {
                let given = text();
                spec.distance = match given.to_lowercase().as_str() {
                    "internal" => StringDistance::Internal,
                    "damerau_levenshtein" => StringDistance::LuceneLevenshtein,
                    "levenshtein" => StringDistance::Levenshtein,
                    "ngram" => StringDistance::NGram,
                    "jaro_winkler" => StringDistance::JaroWinkler,
                    _ => return iae(&format!("Illegal distance option {given}")),
                }
            }
            "max_edits" => {
                let max_edits = int()?;
                if !(1..=2).contains(&max_edits) {
                    return iae("maxEdits must be between 1 and 2");
                }
                spec.max_edits = max_edits;
            }
            "max_inspections" => {
                let max_inspections = int()?;
                if max_inspections < 0 {
                    return iae("maxInspections must be positive");
                }
                spec.max_inspections = max_inspections;
            }
            "max_term_freq" => {
                let f = float_value(v)?;
                if f < 0.0 {
                    return iae("maxTermFreq must be positive");
                }
                if f > 1.0 && f as f64 != (f as f64).floor() {
                    return iae("if maxTermFreq is greater than 1, it must not be a fraction");
                }
                spec.max_term_freq = f;
            }
            "prefix_length" => {
                let p = int()?;
                if p < 0 {
                    return iae("prefixLength must be positive");
                }
                spec.prefix_length = p;
            }
            "min_word_length" => {
                let m = int()?;
                if m < 1 {
                    return iae("minWordLength must be greater or equal to 1");
                }
                spec.min_word_length = m;
            }
            "min_doc_freq" => {
                let f = float_value(v)?;
                if f < 0.0 {
                    return iae("minDocFreq must be positive");
                }
                if f > 1.0 && f as f64 != (f as f64).floor() {
                    return iae("if minDocFreq is greater than 1, it must not be a fraction");
                }
                spec.min_doc_freq = f;
            }
            _ => return Err(parsing(v, format!("suggester[term] doesn't support field [{name}]"))),
        }
    }
    let Some(field) = field else {
        return Err(EsException::new("parse_exception", "the required field option [field] is missing", 400));
    };
    // SuggestionBuilder(field)
    if field.is_empty() {
        return Err(EsException::illegal_argument("suggestion field name is empty"));
    }
    spec.field = field;
    Ok(spec)
}

/// TermSuggestionContext once built on a shard.
pub(crate) struct TermContext {
    pub(crate) name: String,
    field: String,
    analyzer: Analyzer,
    text: String,
    size: usize,
    shard_size: i32,
    spec: TermSpec,
}

/// TermSuggestionBuilder.build: the common fields resolved by the caller
/// (the field's name, its analyzer, size, shard size and text) beside the
/// DirectSpellcheckerSettings.
pub(crate) fn build(name: &str, spec: &TermSpec, field: String, analyzer: Analyzer, text: String, size: usize, shard_size: i32) -> TermContext {
    TermContext { name: name.to_string(), field, analyzer, text, size, shard_size, spec: spec.clone() }
}

/// DirectSpellcheckerSettings.createDirectSpellChecker, its setters'
/// checks failing the shard's suggest phase
fn create_checker(spec: &TermSpec) -> Result<DirectSpellChecker, EsException> {
    let spell_error = |e: spell::SpellError| EsException::java(e.java_type, e.message);
    let mut checker = DirectSpellChecker::default();
    checker.set_accuracy(spec.accuracy);
    checker.set_comparator(spec.sort);
    checker.set_distance(spec.distance);
    checker.set_max_edits(spec.max_edits).map_err(spell_error)?;
    checker.set_max_inspections(spec.max_inspections);
    checker.set_max_query_frequency(spec.max_term_freq).map_err(spell_error)?;
    checker.set_min_prefix(spec.prefix_length);
    checker.set_min_query_length(spec.min_word_length).map_err(spell_error)?;
    checker.set_threshold_frequency(spec.min_doc_freq).map_err(spell_error)?;
    Ok(checker)
}

/// TermSuggestion.Entry.Option
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TermOption {
    text: String,
    score: f32,
    freq: i32,
}

/// TermSuggestion.Entry: a token of the text, its offset and length (in
/// UTF-16 units of the text), and its options.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TermEntry {
    text: String,
    offset: usize,
    length: usize,
    options: Vec<TermOption>,
}

/// A shard's (or the reduced) TermSuggestion.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TermSuggestion {
    pub(crate) name: String,
    size: usize,
    sort: Comparator,
    entries: Vec<TermEntry>,
}

impl TermContext {
    /// TermSuggester.queryTerms: the analyzer's tokens of the text
    fn tokens(&self) -> Vec<TermEntry> {
        self.analyzer
            .analyze(&self.text)
            .tokens
            .into_iter()
            .map(|t| TermEntry { text: t.term, offset: t.start_offset, length: t.end_offset - t.start_offset, options: Vec::new() })
            .collect()
    }

    /// Suggester.execute: an empty suggestion on an empty shard, else
    /// TermSuggester.innerExecute.
    pub(crate) fn execute(&self, reader: &mut IndexReader) -> Result<TermSuggestion, EsException> {
        let mut entries = self.tokens();
        if reader.num_docs() > 0 {
            let checker = create_checker(&self.spec)?;
            for entry in &mut entries {
                let words = checker
                    .suggest_similar(reader, &self.field, &entry.text, self.shard_size, self.spec.mode)
                    .map_err(|e| match e {
                        // ExceptionsHelper.status: an IllegalArgumentException
                        // is a bad request, any other runtime exception a 500
                        spell::SpellCheckFailure::Spell(e) => EsException {
                            status: if e.java_type == "illegal_argument_exception" { 400 } else { 500 },
                            ..EsException::java(e.java_type, e.message)
                        },
                        spell::SpellCheckFailure::Io(e) => {
                            EsException::internal(format!("I/O exception during suggest phase: {e}"))
                        }
                    })?;
                entry.options = words.into_iter().map(|w| TermOption { text: w.string, score: w.score, freq: w.freq }).collect();
            }
        }
        Ok(TermSuggestion { name: self.name.clone(), size: self.size, sort: self.spec.sort, entries })
    }
}

/// TermSuggestion.SCORE / FREQUENCY: the better option first (Text
/// compared by its UTF-8 bytes)
fn option_compare(sort: Comparator, a: &TermOption, b: &TermOption) -> std::cmp::Ordering {
    let score = || java_float_compare(b.score, a.score);
    let freq = || b.freq.cmp(&a.freq);
    let text = || a.text.as_bytes().cmp(b.text.as_bytes());
    match sort {
        Comparator::Score => score().then_with(freq).then_with(score).then_with(text),
        Comparator::Frequency => freq().then_with(score).then_with(text),
    }
}

/// Float.compare: by value, -0.0 before 0.0, NaN last
impl TermSuggestion {
    /// The suggestion in its wire form (a shard's, unreduced)
    /// A shard's TermSuggestion as another node sent it
    pub(crate) fn from_wire(r: es_transport::search::SuggestionResult, sort: usize) -> TermSuggestion {
        TermSuggestion {
            name: r.name,
            size: r.size.max(0) as usize,
            sort: if sort == 1 { Comparator::Frequency } else { Comparator::Score },
            entries: r
                .entries
                .into_iter()
                .map(|e| TermEntry {
                    text: e.text,
                    offset: e.offset.max(0) as usize,
                    length: e.length.max(0) as usize,
                    options: e.options.into_iter().map(|o| TermOption { text: o.text, score: o.score, freq: o.freq }).collect(),
                })
                .collect(),
        }
    }

    pub(crate) fn wire(&self) -> es_transport::search::SuggestionResult {
        es_transport::search::SuggestionResult {
            name: self.name.clone(),
            size: self.size as i32,
            entries: self
                .entries
                .iter()
                .map(|e| es_transport::search::SuggestionEntry {
                    text: e.text.clone(),
                    offset: e.offset as i32,
                    length: e.length as i32,
                    options: e
                        .options
                        .iter()
                        .map(|o| es_transport::search::SuggestionOption {
                            text: o.text.clone(),
                            highlighted: None,
                            score: o.score,
                            collate_match: None,
                            freq: o.freq,
                            doc: 0,
                            contexts: Vec::new(),
                        })
                        .collect(),
                    cutoff: 0.0,
                })
                .collect(),
            // SortBy's ordinals: SCORE, FREQUENCY
            kind: es_transport::search::SuggestionKind::Term {
                sort: match self.sort {
                    Comparator::Score => 0,
                    Comparator::Frequency => 1,
                },
            },
        }
    }
}

pub(crate) fn java_float_compare(a: f32, b: f32) -> std::cmp::Ordering {
    match a.partial_cmp(&b) {
        Some(std::cmp::Ordering::Equal) | None => {
            let bits = |f: f32| if f.is_nan() { 0x7fc0_0000i32 } else { f.to_bits() as i32 };
            bits(a).cmp(&bits(b))
        }
        Some(o) => o,
    }
}

/// Suggestion.reduce (then trim): one shard's suggestion as it is; else
/// each entry's options merged by text (Option.mergeInto: the best score,
/// the frequencies summed) and sorted.
pub(crate) fn reduce(mut list: Vec<TermSuggestion>) -> Result<TermSuggestion, EsException> {
    let mut leader = list.remove(0);
    if !list.is_empty() {
        let size = leader.entries.len();
        for i in 0..size {
            let mut options: Vec<TermOption> = std::mem::take(&mut leader.entries[i].options);
            for other in &list {
                if other.entries.len() != size {
                    return Err(EsException::illegal_argument(format!(
                        "Can't merge suggest result, this might be caused by suggest calls across multiple indices with different analysis chains. Suggest entries have different sizes actual [{}] expected [{size}]",
                        other.entries.len()
                    )));
                }
                let entry = &other.entries[i];
                if entry.text != leader.entries[i].text {
                    return Err(EsException::illegal_argument(format!(
                        "Can't merge suggest entries, this might be caused by suggest calls across multiple indices with different analysis chains. Suggest entries have different text actual [{}] expected [{}]",
                        entry.text, leader.entries[i].text
                    )));
                }
                for o in &entry.options {
                    match options.iter_mut().find(|m| m.text == o.text) {
                        Some(m) => {
                            m.score = m.score.max(o.score);
                            m.freq += o.freq;
                        }
                        None => options.push(o.clone()),
                    }
                }
            }
            options.sort_by(|a, b| option_compare(leader.sort, a, b));
            leader.entries[i].options = options;
        }
    }
    for entry in &mut leader.entries {
        entry.options.truncate(leader.size);
    }
    Ok(leader)
}

/// Suggestion.toXContent of a TermSuggestion: each entry's text, offset,
/// length and options (text, score, freq).
pub(crate) fn render(s: &TermSuggestion, key: &str) -> String {
    let entries: Vec<String> = s
        .entries
        .iter()
        .map(|e| {
            let options: Vec<String> = e
                .options
                .iter()
                .map(|o| format!(r#"{{"text":{},"score":{},"freq":{}}}"#, string(&o.text), java_float(o.score), o.freq))
                .collect();
            format!(
                r#"{{"text":{},"offset":{},"length":{},"options":[{}]}}"#,
                string(&e.text),
                e.offset,
                e.length,
                options.join(",")
            )
        })
        .collect();
    format!("{}:[{}]", string(key), entries.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(json: &str) -> JNode {
        es_data::json::parse(json.as_bytes()).unwrap()
    }

    #[test]
    fn parses_and_checks_settings() {
        let spec = parse(&node(r#"{"field":"f","suggest_mode":"popular","sort":"frequency","string_distance":"NGRAM","max_edits":1}"#)).unwrap();
        assert_eq!((spec.mode, spec.sort, spec.distance, spec.max_edits), (SuggestMode::MorePopular, Comparator::Frequency, StringDistance::NGram, 1));
        let err = |json: &str| parse(&node(json)).unwrap_err().reason;
        assert_eq!(err(r#"{"field":"f","accuracy":2}"#), "accuracy must be between 0 and 1");
        assert_eq!(err(r#"{"field":"f","sort":"x"}"#), "No enum constant org.elasticsearch.search.suggest.SortBy.X");
        assert_eq!(err(r#"{"field":"f","string_distance":"x"}"#), "Illegal distance option x");
        assert_eq!(err(r#"{"field":"f","min_doc_freq":1.5}"#), "if minDocFreq is greater than 1, it must not be a fraction");
        assert_eq!(err(r#"{"accuracy":0.5}"#), "the required field option [field] is missing");
        assert_eq!(err(r#"{"field":"f","x":1}"#), "suggester[term] doesn't support field [x]");
        assert_eq!(err(r#"{"field":"f","x":{}}"#), "suggester[term] parsing failed on [x]");
    }

    #[test]
    fn reduce_merges_options_by_text() {
        let opt = |t: &str, score: f32, freq: i32| TermOption { text: t.into(), score, freq };
        let shard = |opts: Vec<TermOption>| TermSuggestion {
            name: "s".into(),
            size: 2,
            sort: Comparator::Score,
            entries: vec![TermEntry { text: "abcd".into(), offset: 0, length: 4, options: opts }],
        };
        let r = reduce(vec![shard(vec![opt("abce", 0.75, 1), opt("abdd", 0.75, 2)]), shard(vec![opt("abce", 0.5, 3), opt("xbcd", 0.8, 1)])]).unwrap();
        assert_eq!(r.entries[0].options, vec![opt("xbcd", 0.8, 1), opt("abce", 0.75, 4)]);
        assert_eq!(
            render(&r, "s"),
            r#""s":[{"text":"abcd","offset":0,"length":4,"options":[{"text":"xbcd","score":0.8,"freq":1},{"text":"abce","score":0.75,"freq":4}]}]"#
        );
    }
}
