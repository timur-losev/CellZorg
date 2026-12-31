// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/search/suggest/phrase/ (PhraseSuggestionBuilder,
//   PhraseSuggestionContext, PhraseSuggester, PhraseSuggestion, NoisyChannelSpellChecker, CandidateScorer,
//   Correction, CandidateGenerator, DirectCandidateGenerator, MultiCandidateGeneratorWrapper,
//   DirectCandidateGeneratorBuilder, WordScorer and its scorers, SmoothingModel and its models);
//   server/src/main/java/org/elasticsearch/search/suggest/ (SuggestionBuilder, Suggest,
//   DirectSpellcheckerSettings); libs/x-content/.../xcontent/ConstructingObjectParser.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The phrase suggester: the text's tokens, each with the terms near it that
// candidate generators (Lucene's DirectSpellChecker over a field) find, and
// the best combinations of them by a noisy channel model: an n-gram
// language model over the suggest field (stupid backoff, Laplace or linear
// interpolation smoothing) times the error likelihood of each change.
//
// JVM artifacts: the BytesRefBuilder and CharsRefBuilder spares are owned
// strings here, but for the generator's own spare (`byte_spare`): a pre or
// post filter that emits no token leaves the term it last held, which is
// observable, so it is kept as state of the generator. The circuit breaker
// reservation for the queues is not modeled (the node has no request
// breaker).

use core_analysis_lucene::{Analyzer, TokenType};
use core_codec_lucene::priority_queue::PriorityQueue;
use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::spell::{self, Comparator, DirectSpellChecker, FieldTerms, StringDistance, SuggestMode};
use es_data::analysis::{IndexAnalyzers, Resolved, ShingleSizes};
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::aliases::{unknown_field, xcp};
use crate::json::{java_float, string};

/// PhraseSuggestionBuilder.SUGGESTION_NAME
pub(crate) const SUGGESTION_NAME: &str = "phrase";

/// NoisyChannelSpellChecker.DEFAULT_TOKEN_LIMIT and MAX_TOKEN_LIMIT
const DEFAULT_TOKEN_LIMIT: i32 = 10;
const MAX_TOKEN_LIMIT: i32 = 1000;

/// CandidateScorer.MAX_SCORED_PATHS
const MAX_SCORED_PATHS: u64 = 10_000_000;

/// Double.MIN_VALUE: the cutoff score of an entry without one
const DOUBLE_MIN_VALUE: f64 = 4.9e-324;

/// A smoothing model (SmoothingModel) and its parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Model {
    StupidBackoff(f64),
    Laplace(f64),
    Linear { trigram: f64, bigram: f64, unigram: f64 },
}

/// PhraseSuggestionContext.DEFAULT_SCORER: stupid backoff with the float
/// discount 0.4f
const DEFAULT_MODEL: Model = Model::StupidBackoff(0.4f32 as f64);

/// DirectCandidateGeneratorBuilder: the settings given, each applied when
/// built on a shard.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GeneratorSpec {
    field: String,
    pre_filter: Option<String>,
    post_filter: Option<String>,
    suggest_mode: Option<String>,
    sort: Option<String>,
    string_distance: Option<String>,
    size: Option<i32>,
    accuracy: Option<f32>,
    max_edits: Option<i32>,
    max_inspections: Option<i32>,
    max_term_freq: Option<f32>,
    prefix_length: Option<i32>,
    min_word_length: Option<i32>,
    min_doc_freq: Option<f32>,
}

/// PhraseSuggestionBuilder: the suggester's own settings.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PhraseSpec {
    pub(crate) field: String,
    pub(crate) analyzer: Option<String>,
    pub(crate) size: Option<i32>,
    pub(crate) shard_size: Option<i32>,
    max_errors: f32,
    separator: String,
    real_word_error_likelihood: f32,
    confidence: f32,
    gram_size: Option<i32>,
    force_unigrams: bool,
    token_limit: i32,
    pre_tag: Option<String>,
    post_tag: Option<String>,
    model: Option<Model>,
    generators: Vec<GeneratorSpec>,
}

impl Default for PhraseSpec {
    fn default() -> Self {
        PhraseSpec {
            field: String::new(),
            analyzer: None,
            size: None,
            shard_size: None,
            max_errors: 0.5,
            separator: " ".to_string(),
            real_word_error_likelihood: 0.95,
            confidence: 1.0,
            gram_size: None,
            force_unigrams: true,
            token_limit: DEFAULT_TOKEN_LIMIT,
            pre_tag: None,
            post_tag: None,
            model: None,
            generators: Vec::new(),
        }
    }
}

impl PhraseSpec {
    /// PhraseSuggestionBuilder.doWriteTo's options
    pub(crate) fn wire_options(&self) -> es_transport::search::PhraseSuggestionOptions {
        use es_transport::search::SmoothingModel as W;
        es_transport::search::PhraseSuggestionOptions {
            max_errors: self.max_errors,
            real_word_error_likelihood: self.real_word_error_likelihood,
            confidence: self.confidence,
            gram_size: self.gram_size,
            model: self.model.map(|m| match m {
                Model::StupidBackoff(discount) => W::StupidBackoff { discount },
                Model::Laplace(alpha) => W::Laplace { alpha },
                Model::Linear { trigram, bigram, unigram } => W::Linear { trigram, bigram, unigram },
            }),
            force_unigrams: self.force_unigrams,
            token_limit: self.token_limit,
            pre_tag: self.pre_tag.clone(),
            post_tag: self.post_tag.clone(),
            separator: self.separator.clone(),
            generators: self
                .generators
                .iter()
                .map(|g| es_transport::search::DirectCandidateGenerator {
                    field: g.field.clone(),
                    suggest_mode: g.suggest_mode.clone(),
                    accuracy: g.accuracy,
                    size: g.size,
                    sort: g.sort.clone(),
                    string_distance: g.string_distance.clone(),
                    max_edits: g.max_edits,
                    max_inspections: g.max_inspections,
                    max_term_freq: g.max_term_freq,
                    prefix_length: g.prefix_length,
                    min_word_length: g.min_word_length,
                    min_doc_freq: g.min_doc_freq,
                    pre_filter: g.pre_filter.clone(),
                    post_filter: g.post_filter.clone(),
                })
                .collect(),
        }
    }
}

// ---------------------------------------------------------------------
// Parsing: PhraseSuggestionBuilder.fromXContent walks the parser's tokens
// by hand, and its nested loops end at the first END_OBJECT they meet, so
// the object is read here as the token stream it is.
// ---------------------------------------------------------------------

/// An XContentParser token and the value it belongs to.
#[derive(Clone, Copy)]
enum Tok<'a> {
    StartObj(&'a JNode),
    EndObj(&'a JNode),
    StartArr(&'a JNode),
    EndArr(&'a JNode),
    Field(&'a str, &'a JNode),
    Value(&'a JNode),
}

impl Tok<'_> {
    /// XContentParser.getTokenLocation
    fn loc(&self) -> (usize, usize) {
        match self {
            Tok::StartObj(n) | Tok::StartArr(n) | Tok::Value(n) => (n.line, n.column),
            Tok::EndObj(n) | Tok::EndArr(n) => n.end,
            Tok::Field(_, n) => n.key.unwrap_or((n.line, n.column)),
        }
    }

    /// XContentParser.Token's name
    fn name(&self) -> &'static str {
        match self {
            Tok::StartObj(_) => "START_OBJECT",
            Tok::EndObj(_) => "END_OBJECT",
            Tok::StartArr(_) => "START_ARRAY",
            Tok::EndArr(_) => "END_ARRAY",
            Tok::Field(..) => "FIELD_NAME",
            Tok::Value(n) => n.val.token_name(),
        }
    }

    /// Token.isValue: a string, number or boolean (not null)
    fn value(&self) -> Option<&JNode> {
        match self {
            Tok::Value(n) if !matches!(n.val, JVal::Null) => Some(n),
            _ => None,
        }
    }
}

fn flatten<'a>(node: &'a JNode, out: &mut Vec<Tok<'a>>) {
    match &node.val {
        JVal::Obj(fields) => {
            out.push(Tok::StartObj(node));
            for (k, v) in fields {
                out.push(Tok::Field(k, v));
                flatten(v, out);
            }
            out.push(Tok::EndObj(node));
        }
        JVal::Arr(items) => {
            out.push(Tok::StartArr(node));
            for v in items {
                flatten(v, out);
            }
            out.push(Tok::EndArr(node));
        }
        _ => out.push(Tok::Value(node)),
    }
}

/// The number of tokens of a value
fn token_count(node: &JNode) -> usize {
    match &node.val {
        JVal::Obj(fields) => 2 + fields.iter().map(|(_, v)| 1 + token_count(v)).sum::<usize>(),
        JVal::Arr(items) => 2 + items.iter().map(token_count).sum::<usize>(),
        _ => 1,
    }
}

/// Where the hand-written loops leave the phrase object unbalanced, the
/// enclosing parser would read on from inside it.
fn unbalanced() -> EsException {
    EsException::not_supported(
        "a [phrase] suggestion whose nested objects or arrays end the suggester's parsing before its object ends is not supported",
    )
}

struct Tokens<'a> {
    toks: Vec<Tok<'a>>,
    pos: usize,
}

impl<'a> Tokens<'a> {
    fn next(&mut self) -> Result<Tok<'a>, EsException> {
        let tok = *self.toks.get(self.pos).ok_or_else(unbalanced)?;
        self.pos += 1;
        Ok(tok)
    }
}

fn parsing(loc: (usize, usize), reason: String) -> EsException {
    EsException::parsing(loc.0, loc.1, reason)
}

fn text(v: &JNode) -> String {
    v.val.text().unwrap_or_default()
}

/// XContentParser.doubleValue (coercing): Double.parseDouble of a
/// number's or a string's text
fn double_value(v: &JNode) -> Result<f64, EsException> {
    match &v.val {
        JVal::Num { raw, .. } => es_data::document::java_parse_double(raw).map_err(Into::into),
        JVal::Str(s) => es_data::document::java_parse_double(s).map_err(Into::into),
        _ => Err(crate::documents::int_value(v).expect_err("not a number")),
    }
}

/// PhraseSuggestionBuilder.fromXContent
pub(crate) fn parse(node: &JNode) -> Result<PhraseSpec, EsException> {
    let mut toks = Vec::new();
    flatten(node, &mut toks);
    let mut s = Tokens { toks, pos: 1 };
    let mut spec = PhraseSpec::default();
    let mut current: Option<&str> = None;
    let mut field = None;
    let iae = |m: &str| Err(EsException::illegal_argument(m));
    loop {
        let tok = s.next()?;
        let name = current.unwrap_or("null");
        if let Some(v) = tok.value() {
            match name {
                "analyzer" => spec.analyzer = Some(text(v)),
                "field" => field = Some(text(v)),
                "size" => {
                    let size = crate::documents::int_value(v)?;
                    if size <= 0 {
                        return iae("size must be positive");
                    }
                    spec.size = Some(size);
                }
                "shard_size" => spec.shard_size = Some(crate::documents::int_value(v)?),
                "real_word_error_likelihood" => {
                    let f = crate::term_suggest::float_value(v)?;
                    if f <= 0.0 {
                        return iae("real_word_error_likelihood must be > 0.0");
                    }
                    spec.real_word_error_likelihood = f;
                }
                "confidence" => {
                    let f = crate::term_suggest::float_value(v)?;
                    if f < 0.0 {
                        return iae("confidence must be >= 0.0");
                    }
                    spec.confidence = f;
                }
                "separator" => spec.separator = text(v),
                "max_errors" => {
                    let f = crate::term_suggest::float_value(v)?;
                    if f <= 0.0 {
                        return iae("max_error must be > 0.0");
                    }
                    spec.max_errors = f;
                }
                "gram_size" => {
                    let g = crate::documents::int_value(v)?;
                    if g < 1 {
                        return iae("gramSize must be >= 1");
                    }
                    spec.gram_size = Some(g);
                }
                "force_unigrams" => spec.force_unigrams = crate::documents::bool_value(&v.val)?,
                "token_limit" => {
                    let t = crate::documents::int_value(v)?;
                    if t <= 0 {
                        return iae("token_limit must be >= 1");
                    }
                    if t > MAX_TOKEN_LIMIT {
                        return iae(&format!("token_limit must be <= {MAX_TOKEN_LIMIT}"));
                    }
                    spec.token_limit = t;
                }
                _ => return Err(parsing(tok.loc(), format!("suggester[phrase] doesn't support field [{name}]"))),
            }
            continue;
        }
        match tok {
            Tok::EndObj(_) => break,
            Tok::Field(n, _) => current = Some(n),
            Tok::StartArr(_) if name == "direct_generator" => {
                // for now we only have a single type of generators
                while let Tok::StartObj(g) = s.next()? {
                    spec.generators.push(parse_generator(g)?);
                    s.pos += token_count(g) - 1;
                }
            }
            Tok::StartArr(_) => {
                return Err(parsing(tok.loc(), format!("suggester[phrase]  doesn't support array field [{name}]")));
            }
            Tok::StartObj(_) if name == "smoothing" => {
                // ensureNoSmoothing
                if spec.model.is_some() {
                    return iae("only one smoothing model supported");
                }
                spec.model = parse_smoothing(&mut s)?;
            }
            Tok::StartObj(_) if name == "highlight" => {
                let (mut pre, mut post) = (None, None);
                loop {
                    let tok = s.next()?;
                    if let Some(v) = tok.value() {
                        let name = current.unwrap_or("null");
                        match name {
                            "pre_tag" => pre = Some(text(v)),
                            "post_tag" => post = Some(text(v)),
                            _ => {
                                return Err(parsing(
                                    tok.loc(),
                                    format!("suggester[phrase][highlight] doesn't support field [{name}]"),
                                ))
                            }
                        }
                        continue;
                    }
                    match tok {
                        Tok::EndObj(_) => break,
                        Tok::Field(n, _) => current = Some(n),
                        _ => {}
                    }
                }
                if pre.is_some() != post.is_some() {
                    return iae("Pre and post tag must both be null or both not be null.");
                }
                spec.pre_tag = pre;
                spec.post_tag = post;
            }
            Tok::StartObj(_) if name == "collate" => {
                return Err(EsException::not_supported("the [collate] option of the phrase suggester is not supported yet"));
            }
            Tok::StartObj(_) => {
                return Err(parsing(tok.loc(), format!("suggester[phrase]  doesn't support array field [{name}]")));
            }
            _ => return Err(parsing(tok.loc(), format!("suggester[phrase] doesn't support field [{name}]"))),
        }
    }
    if s.pos != s.toks.len() {
        return Err(unbalanced());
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

/// SmoothingModel.fromXContent: the last model given (none for an empty
/// object).
fn parse_smoothing(s: &mut Tokens) -> Result<Option<Model>, EsException> {
    let mut field_name: Option<&str> = None;
    let mut model = None;
    loop {
        let tok = s.next()?;
        match tok {
            Tok::EndObj(_) => break,
            Tok::Field(n, _) => field_name = Some(n),
            Tok::StartObj(_) => {
                model = Some(match field_name.unwrap_or("null") {
                    "linear" => parse_linear(s)?,
                    "laplace" => Model::Laplace(parse_one_value(s, "alpha", 0.5)?),
                    "stupid_backoff" => Model::StupidBackoff(parse_one_value(s, "discount", 0.4)?),
                    other => {
                        return Err(EsException::illegal_argument(format!(
                            "suggester[phrase] doesn't support object field [{other}]"
                        )))
                    }
                })
            }
            _ => {
                return Err(parsing(
                    tok.loc(),
                    format!("[smoothing] unknown token [{}] after [{}]", tok.name(), field_name.unwrap_or("null")),
                ))
            }
        }
    }
    Ok(model)
}

/// Laplace.fromXContent and StupidBackoff.fromXContent: the value of the
/// one field they read, any other token passed over
fn parse_one_value(s: &mut Tokens, key: &str, default: f64) -> Result<f64, EsException> {
    let mut field_name: Option<&str> = None;
    let mut value = default;
    loop {
        let tok = s.next()?;
        match tok {
            Tok::EndObj(_) => break,
            Tok::Field(n, _) => field_name = Some(n),
            _ => {
                if let Some(v) = tok.value() {
                    if field_name == Some(key) {
                        value = double_value(v)?;
                    }
                }
            }
        }
    }
    Ok(value)
}

/// LinearInterpolation.fromXContent
fn parse_linear(s: &mut Tokens) -> Result<Model, EsException> {
    let mut field_name: Option<&str> = None;
    let (mut trigram, mut bigram, mut unigram) = (0.0, 0.0, 0.0);
    loop {
        let tok = s.next()?;
        let name = field_name.unwrap_or("null");
        if let Some(v) = tok.value() {
            let lambda = |which: &str| -> Result<f64, EsException> {
                let d = double_value(v)?;
                if d < 0.0 {
                    return Err(EsException::illegal_argument(format!("{which} must be positive")));
                }
                Ok(d)
            };
            match name {
                "trigram_lambda" => trigram = lambda("trigram_lambda")?,
                "bigram_lambda" => bigram = lambda("bigram_lambda")?,
                "unigram_lambda" => unigram = lambda("unigram_lambda")?,
                _ => {
                    return Err(EsException::illegal_argument(format!(
                        "suggester[phrase][smoothing][linear] doesn't support field [{name}]"
                    )))
                }
            }
            continue;
        }
        match tok {
            Tok::EndObj(_) => break,
            Tok::Field(n, _) => field_name = Some(n),
            _ => return Err(parsing(tok.loc(), format!("[linear] unknown token [{}] after [{name}]", tok.name()))),
        }
    }
    // LinearInterpolation(trigram, bigram, unigram)
    let sum: f64 = trigram + bigram + unigram;
    if (sum - 1.0).abs() > 0.001 {
        return Err(EsException::illegal_argument("linear smoothing lambdas must sum to 1"));
    }
    Ok(Model::Linear { trigram, bigram, unigram })
}

/// A value of a direct generator's field, parsed by its declared type.
enum Parsed {
    Str(String),
    Int(i32),
    Float(f32),
}

/// DirectCandidateGeneratorBuilder's setters
fn apply(g: &mut GeneratorSpec, name: &str, value: Parsed) -> Result<(), EsException> {
    match (name, value) {
        ("pre_filter", Parsed::Str(s)) => g.pre_filter = Some(s),
        ("post_filter", Parsed::Str(s)) => g.post_filter = Some(s),
        ("suggest_mode", Parsed::Str(s)) => g.suggest_mode = Some(s),
        ("sort", Parsed::Str(s)) => g.sort = Some(s),
        ("string_distance", Parsed::Str(s)) => g.string_distance = Some(s),
        ("min_doc_freq", Parsed::Float(f)) => g.min_doc_freq = Some(f),
        ("accuracy", Parsed::Float(f)) => g.accuracy = Some(f),
        ("max_term_freq", Parsed::Float(f)) => g.max_term_freq = Some(f),
        ("size", Parsed::Int(n)) => {
            if n <= 0 {
                return Err(EsException::illegal_argument("Size must be positive"));
            }
            g.size = Some(n);
        }
        ("max_edits", Parsed::Int(n)) => {
            if !(1..=2).contains(&n) {
                return Err(EsException::illegal_argument(format!("Illegal max_edits value {n}")));
            }
            g.max_edits = Some(n);
        }
        ("max_inspections", Parsed::Int(n)) => g.max_inspections = Some(n),
        ("min_word_length", Parsed::Int(n)) => g.min_word_length = Some(n),
        ("prefix_length", Parsed::Int(n)) => g.prefix_length = Some(n),
        (other, _) => unreachable!("an undeclared field [{other}]"),
    }
    Ok(())
}

/// DirectCandidateGeneratorBuilder.PARSER, a ConstructingObjectParser
/// whose one constructor argument is `field`: a setter met before it is
/// queued and applied (the last queued first) once it arrives; a missing
/// `field` fails once the object is read.
fn parse_generator(node: &JNode) -> Result<GeneratorSpec, EsException> {
    const PARSER: &str = "direct_generator";
    const DECLARED: &[&str] = &[
        "field",
        "pre_filter",
        "post_filter",
        "suggest_mode",
        "min_doc_freq",
        "accuracy",
        "size",
        "sort",
        "string_distance",
        "max_inspections",
        "max_term_freq",
        "max_edits",
        "min_word_length",
        "prefix_length",
    ];
    let at = |v: &JNode| (v.line, v.column);
    let failed = |loc: (usize, usize), name: &str, e: EsException| {
        xcp(loc, format!("[{PARSER}] failed to parse field [{name}]")).with_cause(e)
    };
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut g = GeneratorSpec::default();
    let mut built = false;
    let mut queue: Vec<((usize, usize), &str, Parsed)> = Vec::new();
    for (name, v) in fields {
        let name = name.as_str();
        if !DECLARED.contains(&name) {
            return Err(xcp(v.key.unwrap_or(at(v)), unknown_field(PARSER, name, DECLARED)));
        }
        let string = matches!(v.val, JVal::Str(_));
        let supported = match name {
            "min_doc_freq" | "accuracy" | "max_term_freq" | "size" | "max_inspections" | "max_edits" | "min_word_length"
            | "prefix_length" => string || matches!(v.val, JVal::Num { .. }),
            _ => string,
        };
        if !supported {
            return Err(xcp(at(v), format!("[{PARSER}] {name} doesn't support values of type: {}", v.val.token_name())));
        }
        let parsed = match name {
            "min_doc_freq" | "accuracy" | "max_term_freq" => crate::term_suggest::float_value(v).map(Parsed::Float),
            "size" | "max_inspections" | "max_edits" | "min_word_length" | "prefix_length" => {
                crate::documents::int_value(v).map(Parsed::Int)
            }
            _ => Ok(Parsed::Str(text(v))),
        }
        .map_err(|e| failed(at(v), name, e))?;
        if name == "field" {
            let Parsed::Str(field) = parsed else { unreachable!("a string") };
            // the second `field` counts past the one constructor argument
            if built {
                continue;
            }
            g.field = field;
            built = true;
            // Target.buildTarget: the queued setters, the last one first
            while let Some((loc, queued, value)) = queue.pop() {
                if let Err(e) = apply(&mut g, queued, value) {
                    let build =
                        xcp(loc, format!("failed to build [{PARSER}] after last required field arrived")).with_cause(failed(loc, queued, e));
                    return Err(failed(at(v), name, build));
                }
            }
        } else if built {
            apply(&mut g, name, parsed).map_err(|e| failed(at(v), name, e))?;
        } else {
            queue.push((at(v), name, parsed));
        }
    }
    if !built {
        return Err(EsException::illegal_argument("Required [field]"));
    }
    Ok(g)
}

// ---------------------------------------------------------------------
// Building on a shard: PhraseSuggestionBuilder.build.
// ---------------------------------------------------------------------

/// PhraseSuggestionContext.DirectCandidateGenerator: DirectSpellchecker
/// settings, the generator's field, filters and size.
#[derive(Clone, Debug)]
struct GeneratorContext {
    field: String,
    pre_filter: Option<Analyzer>,
    post_filter: Option<Analyzer>,
    size: i32,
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

impl GeneratorContext {
    /// DirectSpellcheckerSettings' defaults, size 5, over `field`
    fn new(field: String) -> Self {
        GeneratorContext {
            field,
            pre_filter: None,
            post_filter: None,
            size: 5,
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
        }
    }

    /// DirectSpellcheckerSettings.createDirectSpellChecker, its setters'
    /// checks failing the shard's suggest phase
    fn create_checker(&self) -> Result<DirectSpellChecker, EsException> {
        let mut checker = DirectSpellChecker::default();
        checker.set_accuracy(self.accuracy);
        checker.set_comparator(self.sort);
        checker.set_distance(self.distance);
        checker.set_max_edits(self.max_edits).map_err(spell_error)?;
        checker.set_max_inspections(self.max_inspections);
        checker.set_max_query_frequency(self.max_term_freq).map_err(spell_error)?;
        checker.set_min_prefix(self.prefix_length);
        checker.set_min_query_length(self.min_word_length).map_err(spell_error)?;
        checker.set_threshold_frequency(self.min_doc_freq).map_err(spell_error)?;
        Ok(checker)
    }
}

/// A Lucene spell checker's exception, as the search phase answers it
/// (ExceptionsHelper.status: an IllegalArgumentException is a bad request,
/// any other runtime exception a 500)
fn spell_error(e: spell::SpellError) -> EsException {
    EsException { status: if e.java_type == "illegal_argument_exception" { 400 } else { 500 }, ..EsException::java(e.java_type, e.message) }
}

fn io_error(e: impl std::fmt::Display) -> EsException {
    EsException::internal(format!("I/O exception during suggest phase: {e}"))
}

/// PhraseSuggestionContext once built on a shard.
pub(crate) struct PhraseContext {
    pub(crate) name: String,
    field: String,
    analyzer: Analyzer,
    text: String,
    size: usize,
    shard_size: i32,
    max_errors: f32,
    separator: String,
    real_word_error_likelihood: f32,
    confidence: f32,
    gram_size: i32,
    require_unigram: bool,
    token_limit: i32,
    pre_tag: Option<String>,
    post_tag: Option<String>,
    model: Model,
    generators: Vec<GeneratorContext>,
}

/// IndexAnalyzers.get for a generator's filter
fn filter_analyzer(analyzers: &IndexAnalyzers, name: &str) -> Result<Analyzer, EsException> {
    match analyzers.get(name) {
        Resolved::Found(a) => Ok(a.analyzer.clone()),
        Resolved::NotSupported(e) => Err(EsException::not_supported(e.to_string())),
        Resolved::Missing => Err(EsException::illegal_argument(format!("Analyzer [{name}] doesn't exists"))),
    }
}

/// DirectCandidateGeneratorBuilder.build
fn build_generator(g: &GeneratorSpec, analyzers: &IndexAnalyzers) -> Result<GeneratorContext, EsException> {
    let iae = |m: String| Err(EsException::illegal_argument(m));
    let mut out = GeneratorContext::new(g.field.clone());
    if let Some(size) = g.size {
        out.size = size;
    }
    if let Some(name) = &g.pre_filter {
        out.pre_filter = Some(filter_analyzer(analyzers, name)?);
    }
    if let Some(name) = &g.post_filter {
        out.post_filter = Some(filter_analyzer(analyzers, name)?);
    }
    if let Some(accuracy) = g.accuracy {
        out.accuracy = accuracy;
    }
    if let Some(mode) = &g.suggest_mode {
        // resolveSuggestMode (Locale.US)
        out.mode = match mode.to_lowercase().as_str() {
            "missing" => SuggestMode::WhenNotInIndex,
            "popular" => SuggestMode::MorePopular,
            "always" => SuggestMode::Always,
            other => return iae(format!("Illegal suggest mode {other}")),
        };
    }
    if let Some(sort) = &g.sort {
        out.sort = crate::term_suggest::value_of(
            "org.elasticsearch.search.suggest.SortBy",
            sort,
            &[("SCORE", Comparator::Score), ("FREQUENCY", Comparator::Frequency)],
        )?;
    }
    if let Some(distance) = &g.string_distance {
        // resolveDistance (Locale.ROOT)
        out.distance = match distance.to_lowercase().as_str() {
            "internal" => StringDistance::Internal,
            "damerau_levenshtein" => StringDistance::LuceneLevenshtein,
            "levenshtein" => StringDistance::Levenshtein,
            "jaro_winkler" => StringDistance::JaroWinkler,
            "ngram" => StringDistance::NGram,
            other => return iae(format!("Illegal distance option {other}")),
        };
    }
    if let Some(max_edits) = g.max_edits {
        out.max_edits = max_edits;
    }
    if let Some(v) = g.max_inspections {
        out.max_inspections = v;
    }
    if let Some(v) = g.max_term_freq {
        out.max_term_freq = v;
    }
    if let Some(v) = g.prefix_length {
        out.prefix_length = v;
    }
    if let Some(v) = g.min_word_length {
        out.min_word_length = v;
    }
    if let Some(v) = g.min_doc_freq {
        out.min_doc_freq = v;
    }
    Ok(out)
}

/// PhraseSuggestionBuilder.build after populateCommonFields: `field` is the
/// field's name, `analyzer` the one named or the field's search analyzer,
/// `shingle` the sizes of the first shingle filter factory of that
/// analyzer (getShingleFilterFactory).
#[allow(clippy::too_many_arguments)]
pub(crate) fn build(
    name: &str,
    spec: &PhraseSpec,
    field: String,
    analyzer: Analyzer,
    shingle: Option<ShingleSizes>,
    analyzers: &IndexAnalyzers,
    size: usize,
    shard_size: i32,
) -> Result<PhraseContext, EsException> {
    let mut generators = Vec::with_capacity(spec.generators.len());
    for g in &spec.generators {
        generators.push(build_generator(g, analyzers)?);
    }
    let mut gram_size = 1;
    if let Some(g) = spec.gram_size {
        gram_size = g;
    } else if let Some(sh) = shingle {
        // try to detect the shingle size (the analyzer is never null here)
        gram_size = sh.max_shingle_size;
    }
    if generators.is_empty() {
        if let Some(sh) = shingle {
            if sh.min_shingle_size > 1 && !sh.output_unigrams && spec.force_unigrams {
                return Err(EsException::illegal_argument(format!(
                    "The default candidate generator for phrase suggest can't operate on field: [{field}] since it doesn't emit unigrams. If this is intentional try to set the candidate generator field explicitly"
                )));
            }
        }
        // use a default generator on the same field
        generators.push(GeneratorContext::new(field.clone()));
    }
    Ok(PhraseContext {
        name: name.to_string(),
        field,
        analyzer,
        text: String::new(),
        size,
        shard_size,
        max_errors: spec.max_errors,
        separator: spec.separator.clone(),
        real_word_error_likelihood: spec.real_word_error_likelihood,
        confidence: spec.confidence,
        gram_size,
        require_unigram: spec.force_unigrams,
        token_limit: spec.token_limit,
        pre_tag: spec.pre_tag.clone(),
        post_tag: spec.post_tag.clone(),
        model: spec.model.unwrap_or(DEFAULT_MODEL),
        generators,
    })
}

impl PhraseContext {
    /// SuggestBuilder.build: the suggestion's text, or the global one
    pub(crate) fn set_text(&mut self, text: String) {
        self.text = text;
    }
}

// ---------------------------------------------------------------------
// Candidates and their generation.
// ---------------------------------------------------------------------

/// TermStats: docFreq and totalTermFreq
#[derive(Clone, Copy, Debug, PartialEq)]
struct TermStats {
    doc_freq: i32,
    total_term_freq: i64,
}

/// DirectCandidateGenerator.Candidate
#[derive(Clone, Debug)]
struct Candidate {
    term: String,
    stats: TermStats,
    string_distance: f64,
    score: f64,
    user_input: bool,
}

/// Double.compare
fn double_compare(a: f64, b: f64) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if a < b {
        Ordering::Less
    } else if a > b {
        Ordering::Greater
    } else {
        let bits = |f: f64| if f.is_nan() { 0x7ff8_0000_0000_0000i64 } else { f.to_bits() as i64 };
        bits(a).cmp(&bits(b))
    }
}

/// Candidate.compareTo: lower scores first; equal scores, later terms
/// first
fn candidate_compare(a: &Candidate, b: &Candidate) -> std::cmp::Ordering {
    if a.score == b.score {
        b.term.as_bytes().cmp(a.term.as_bytes())
    } else {
        double_compare(a.score, b.score)
    }
}

/// DirectCandidateGenerator.CandidateSet
struct CandidateSet {
    candidates: Vec<Candidate>,
    original: Candidate,
}

impl CandidateSet {
    /// addCandidates: a HashSet of the new candidates and the old ones
    /// (equal by term, the first added kept), strongest first
    fn add_candidates(&mut self, new: Vec<Candidate>) {
        let mut merged: Vec<Candidate> = Vec::with_capacity(new.len() + self.candidates.len());
        for c in new.into_iter().chain(std::mem::take(&mut self.candidates)) {
            if !merged.iter().any(|m| m.term == c.term) {
                merged.push(c);
            }
        }
        merged.sort_by(|a, b| candidate_compare(b, a));
        self.candidates = merged;
    }
}

/// DirectCandidateGenerator over a shard's reader.
struct DirectGenerator {
    checker: DirectSpellChecker,
    terms: FieldTerms,
    mode: SuggestMode,
    sum_total_term_freq: i64,
    frequency_plateau: i64,
    pre_filter: Option<Analyzer>,
    post_filter: Option<Analyzer>,
    non_error_likelihood: f64,
    num_candidates: i32,
    /// the BytesRefBuilder the pre and post filters write their tokens to
    byte_spare: String,
}

/// DirectCandidateGenerator.LOG_BASE
const LOG_BASE: f64 = 5.0;

/// Math.round(double), saturating
fn java_round(x: f64) -> i64 {
    if x.is_nan() {
        return 0;
    }
    let f = x.floor();
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    r as i64
}

/// Math.round(float)
fn java_round_f32(x: f32) -> i32 {
    if x.is_nan() {
        return 0;
    }
    let f = x.floor();
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    r as i32
}

/// DirectCandidateGenerator.score: the error score times the term's
/// frequency in the dictionary
fn candidate_score(stats: TermStats, error_score: f64, dictionary_size: i64) -> f64 {
    error_score * ((stats.total_term_freq as f64 + 1.0) / (dictionary_size as f64 + 1.0))
}

impl DirectGenerator {
    fn new(checker: DirectSpellChecker, terms: FieldTerms, g: &GeneratorContext, non_error_likelihood: f64) -> Self {
        let threshold = checker.threshold_frequency();
        let frequency_plateau =
            if threshold >= 1.0 { threshold as i32 as i64 } else { (terms.max_doc() as f32 * threshold) as i32 as i64 };
        DirectGenerator {
            checker,
            sum_total_term_freq: terms.sum_total_term_freq(),
            terms,
            mode: g.mode,
            frequency_plateau,
            pre_filter: g.pre_filter.clone(),
            post_filter: g.post_filter.clone(),
            non_error_likelihood,
            num_candidates: g.size,
            byte_spare: String::new(),
        }
    }

    /// termStats: the pre-filtered term's
    fn term_stats(&mut self, term: &str) -> TermStats {
        let term = self.pre_filter(term);
        self.internal_term_stats(&term)
    }

    fn internal_term_stats(&self, term: &str) -> TermStats {
        match self.terms.stats(term.as_bytes()) {
            Some((doc_freq, total_term_freq)) => TermStats { doc_freq, total_term_freq },
            None => TermStats { doc_freq: 0, total_term_freq: 0 },
        }
    }

    /// preFilter: the last token the filter emits (the spare's old content
    /// when it emits none)
    fn pre_filter(&mut self, term: &str) -> String {
        let tokens = match &self.pre_filter {
            None => return term.to_string(),
            Some(filter) => filter.analyze(term).tokens,
        };
        for token in tokens {
            self.byte_spare = token.term;
        }
        self.byte_spare.clone()
    }

    /// postFilter: each token the filter makes of the candidate
    fn post_filter(&mut self, candidate: Candidate, out: &mut Vec<Candidate>) {
        let tokens = match &self.post_filter {
            None => {
                out.push(candidate);
                return;
            }
            Some(filter) => filter.analyze(&candidate.term).tokens,
        };
        let score = candidate_score(candidate.stats, candidate.string_distance, self.sum_total_term_freq);
        for token in tokens {
            self.byte_spare = token.term.clone();
            if token.position_increment > 0 && token.term == candidate.term {
                let stats = self.internal_term_stats(&token.term);
                out.push(Candidate { term: token.term, stats, string_distance: candidate.string_distance, score, user_input: false });
            } else {
                out.push(Candidate {
                    term: token.term,
                    stats: candidate.stats,
                    string_distance: self.non_error_likelihood,
                    score,
                    user_input: false,
                });
            }
        }
    }

    /// thresholdTermFrequency
    fn threshold_term_frequency(&self, doc_freq: i32) -> i32 {
        if doc_freq > 0 {
            let v = doc_freq as f64 * (((doc_freq as i64 - self.frequency_plateau) as f64).log10() * (1.0 / LOG_BASE.log10())) + 1.0;
            return java_round(v).max(0).min(i32::MAX as i64) as i32;
        }
        0
    }

    /// drawCandidates: the spell checker's suggestions for the original
    /// term, the threshold raised to the term's own frequency unless
    /// suggesting always
    fn draw_candidates(&mut self, set: &mut CandidateSet) -> Result<(), EsException> {
        let term = self.pre_filter(&set.original.term);
        let original_threshold = self.checker.threshold_frequency();
        if self.mode != SuggestMode::Always {
            let threshold = self.threshold_term_frequency(set.original.stats.doc_freq);
            if threshold == i32::MAX {
                // the threshold is the max possible frequency so we can skip the search
                return Ok(());
            }
            if self.checker.threshold_frequency() < threshold as f32 {
                self.checker.set_threshold_frequency(threshold as f32).map_err(spell_error)?;
            }
        }
        let words = self.checker.suggest_similar_in(&self.terms, &term, self.num_candidates, self.mode);
        // restore the original value back
        self.checker.set_threshold_frequency(original_threshold).map_err(spell_error)?;
        let words = words.map_err(spell_error)?;
        let mut candidates = Vec::with_capacity(words.len());
        for word in words {
            let stats = self.internal_term_stats(&word.string);
            let distance = word.score as f64;
            let score = candidate_score(stats, distance, self.sum_total_term_freq);
            self.post_filter(
                Candidate { term: word.string, stats, string_distance: distance, score, user_input: false },
                &mut candidates,
            );
        }
        set.add_candidates(candidates);
        Ok(())
    }

    fn create_candidate(&self, term: String, stats: TermStats, channel_score: f64, user_input: bool) -> Candidate {
        let score = candidate_score(stats, channel_score, self.sum_total_term_freq);
        Candidate { term, stats, string_distance: channel_score, score, user_input }
    }
}

/// MultiCandidateGeneratorWrapper: the generators in turn, the set cut to
/// the best `num_candidates` by score.
struct Generators {
    generators: Vec<DirectGenerator>,
    num_candidates: usize,
}

impl Generators {
    fn term_stats(&mut self, term: &str) -> TermStats {
        self.generators[0].term_stats(term)
    }

    fn create_candidate(&self, term: String, stats: TermStats, channel_score: f64, user_input: bool) -> Candidate {
        self.generators[0].create_candidate(term, stats, channel_score, user_input)
    }

    fn draw_candidates(&mut self, set: &mut CandidateSet) -> Result<(), EsException> {
        for g in &mut self.generators {
            g.draw_candidates(set)?;
        }
        if set.candidates.len() > self.num_candidates {
            set.candidates.sort_by(|l, r| double_compare(r.score, l.score));
            set.candidates.truncate(self.num_candidates);
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------
// The language model.
// ---------------------------------------------------------------------

/// WordScorer and its smoothed subclasses over the suggest field.
struct WordScorer<'t> {
    terms: &'t FieldTerms,
    vocabulary_size: i64,
    num_terms: i64,
    real_word_likelihood: f64,
    separator: String,
    model: Model,
}

impl<'t> WordScorer<'t> {
    fn new(terms: &'t FieldTerms, real_word_likelihood: f64, separator: &str, model: Model) -> Self {
        // terms.size() is -1 for a MultiTerms: the reader's maxDoc instead
        let num_terms = if terms.size() == -1 { terms.max_doc() as i64 } else { terms.size() };
        let model = match model {
            // LinearInterpolatingScorer: the lambdas normalized
            Model::Linear { trigram, bigram, unigram } => {
                let sum = unigram + bigram + trigram;
                Model::Linear { trigram: trigram / sum, bigram: bigram / sum, unigram: unigram / sum }
            }
            other => other,
        };
        WordScorer {
            terms,
            vocabulary_size: terms.sum_total_term_freq(),
            num_terms,
            real_word_likelihood,
            separator: separator.to_string(),
            model,
        }
    }

    /// frequency: the term's totalTermFreq in the field
    fn frequency(&self, words: &[&str]) -> i64 {
        let joined = words.join(&self.separator);
        self.terms.stats(joined.as_bytes()).map_or(0, |s| s.1)
    }

    fn channel_score(&self, c: &Candidate) -> f64 {
        if c.string_distance == 1.0 {
            self.real_word_likelihood
        } else {
            c.string_distance
        }
    }

    fn score(&self, path: &[&Candidate], at: usize, gram_size: i32) -> f64 {
        let w = path[at];
        let p = if at == 0 || gram_size == 1 {
            self.unigram(w)
        } else if at == 1 || gram_size == 2 {
            self.bigram(w, path[at - 1])
        } else {
            self.trigram(w, path[at - 1], path[at - 2])
        };
        (self.channel_score(w) * p).log10()
    }

    fn unigram(&self, w: &Candidate) -> f64 {
        let freq = self.frequency(&[&w.term]);
        match self.model {
            Model::Laplace(alpha) => (alpha + freq as f64) / (self.vocabulary_size as f64 + alpha * self.num_terms as f64),
            _ => (1.0 + freq as f64) / (self.vocabulary_size + self.num_terms) as f64,
        }
    }

    fn bigram(&self, w: &Candidate, w1: &Candidate) -> f64 {
        match self.model {
            Model::StupidBackoff(discount) => {
                let count = self.frequency(&[&w1.term, &w.term]);
                if count < 1 {
                    return discount * self.unigram(w);
                }
                count as f64 / (w1.stats.total_term_freq as f64 + 0.00000000001)
            }
            Model::Laplace(alpha) => {
                (alpha + self.frequency(&[&w1.term, &w.term]) as f64)
                    / (w1.stats.total_term_freq as f64 + alpha * self.num_terms as f64)
            }
            Model::Linear { bigram, unigram, .. } => {
                let count = self.frequency(&[&w1.term, &w.term]);
                if count < 1 {
                    return unigram * self.unigram(w);
                }
                bigram * (count as f64 / (0.5 + w1.stats.total_term_freq as f64)) + unigram * self.unigram(w)
            }
        }
    }

    fn trigram(&self, w: &Candidate, w1: &Candidate, w2: &Candidate) -> f64 {
        match self.model {
            Model::StupidBackoff(discount) => {
                // no bigram: no trigram lookup
                let bigram_count = self.frequency(&[&w1.term, &w.term]);
                if bigram_count < 1 {
                    return discount * self.unigram(w);
                }
                let trigram_count = self.frequency(&[&w2.term, &w1.term, &w.term]);
                if trigram_count < 1 {
                    return discount * (bigram_count as f64 / (w1.stats.total_term_freq as f64 + 0.00000000001));
                }
                trigram_count as f64 / (bigram_count as f64 + 0.00000000001)
            }
            Model::Laplace(alpha) => {
                let trigram_count = self.frequency(&[&w2.term, &w1.term, &w.term]);
                (alpha + trigram_count as f64) / (self.frequency(&[&w1.term, &w.term]) as f64 + alpha * self.num_terms as f64)
            }
            Model::Linear { trigram, .. } => {
                // the trigram and bigram as LinearInterpolatingScorer joins
                // them: the word first
                let count = self.frequency(&[&w.term, &w1.term, &w2.term]);
                if count < 1 {
                    return self.bigram(w, w1);
                }
                trigram * (count as f64 / (1.0 + self.frequency(&[&w.term, &w1.term]) as f64)) + self.bigram(w, w1)
            }
        }
    }
}

// ---------------------------------------------------------------------
// Scoring the combinations: CandidateScorer and Correction.
// ---------------------------------------------------------------------

/// Correction: a score and a candidate per token
#[derive(Clone, Debug)]
struct Correction {
    score: f64,
    candidates: Vec<Candidate>,
}

/// Correction.compareTo(score, candidates): lower scores first; equal
/// scores, later terms first, then the shorter path
fn correction_compare<'x>(
    score: f64,
    candidates: &[Candidate],
    other_score: f64,
    other: impl ExactSizeIterator<Item = &'x Candidate>,
) -> std::cmp::Ordering {
    if score == other_score {
        let other_len = other.len();
        for (a, b) in candidates.iter().zip(other) {
            let cmp = a.term.as_bytes().cmp(b.term.as_bytes());
            if cmp != std::cmp::Ordering::Equal {
                return cmp.reverse();
            }
        }
        candidates.len().cmp(&other_len)
    } else {
        double_compare(score, other_score)
    }
}

fn correction_less(a: &Correction, b: &Correction) -> bool {
    correction_compare(a.score, &a.candidates, b.score, b.candidates.iter()) == std::cmp::Ordering::Less
}

type Corrections = PriorityQueue<Correction, fn(&Correction, &Correction) -> bool>;

struct CandidateScorer<'s, 't> {
    scorer: &'s WordScorer<'t>,
    max_num_corrections: usize,
    gram_size: i32,
    scored_paths: u64,
}

impl CandidateScorer<'_, '_> {
    fn find_best_candidates(&mut self, sets: &[CandidateSet], error_fraction: f32, cutoff: f64) -> Result<Vec<Correction>, EsException> {
        if sets.is_empty() {
            return Ok(Vec::new());
        }
        let mut corrections: Corrections = PriorityQueue::new(correction_less);
        let num_misspellings =
            if error_fraction >= 1.0 { error_fraction as i32 } else { java_round_f32(error_fraction * sets.len() as f32) };
        self.scored_paths = 0;
        let mut path: Vec<&Candidate> = sets.iter().map(|s| &s.original).collect();
        self.find_candidates(sets, &mut path, 0, num_misspellings.max(1), &mut corrections, cutoff, 0.0)?;
        let mut result = Vec::with_capacity(corrections.len());
        while let Some(c) = corrections.pop() {
            result.push(c);
        }
        result.reverse();
        Ok(result)
    }

    fn ensure_within_budget(&self) -> Result<(), EsException> {
        if self.scored_paths > MAX_SCORED_PATHS {
            return Err(EsException::illegal_argument(format!(
                "phrase suggester query is too complex and exceeded maximum combinations [{MAX_SCORED_PATHS}]; reduce token_limit"
            )));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn find_candidates<'a>(
        &mut self,
        sets: &'a [CandidateSet],
        path: &mut Vec<&'a Candidate>,
        ord: usize,
        misspellings_left: i32,
        corrections: &mut Corrections,
        cutoff: f64,
        path_score: f64,
    ) -> Result<(), EsException> {
        // every entry scores the term at `ord` once
        self.scored_paths += 1;
        self.ensure_within_budget()?;
        let current = &sets[ord];
        if ord == sets.len() - 1 {
            path[ord] = &current.original;
            let score = path_score + self.scorer.score(path, ord, self.gram_size);
            self.update_top(path, corrections, cutoff, score);
            if misspellings_left > 0 {
                for c in &current.candidates {
                    self.scored_paths += 1;
                    self.ensure_within_budget()?;
                    path[ord] = c;
                    let score = path_score + self.scorer.score(path, ord, self.gram_size);
                    self.update_top(path, corrections, cutoff, score);
                }
            }
        } else if misspellings_left > 0 {
            path[ord] = &current.original;
            let score = path_score + self.scorer.score(path, ord, self.gram_size);
            self.find_candidates(sets, path, ord + 1, misspellings_left, corrections, cutoff, score)?;
            for c in &current.candidates {
                path[ord] = c;
                let score = path_score + self.scorer.score(path, ord, self.gram_size);
                self.find_candidates(sets, path, ord + 1, misspellings_left - 1, corrections, cutoff, score)?;
            }
        } else {
            path[ord] = &current.original;
            let score = path_score + self.scorer.score(path, ord, self.gram_size);
            self.find_candidates(sets, path, ord + 1, 0, corrections, cutoff, score)?;
        }
        Ok(())
    }

    fn update_top(&self, path: &[&Candidate], corrections: &mut Corrections, cutoff: f64, score: f64) {
        let score = score.exp();
        if score > cutoff {
            if corrections.len() < self.max_num_corrections {
                corrections.add(Correction { score, candidates: path.iter().map(|c| (*c).clone()).collect() });
            } else {
                let top = corrections.top().expect("a full queue");
                if correction_compare(top.score, &top.candidates, score, path.iter().copied()) == std::cmp::Ordering::Less {
                    let top = corrections.top_mut().expect("a full queue");
                    top.candidates = path.iter().map(|c| (*c).clone()).collect();
                    top.score = score;
                    corrections.update_top();
                }
            }
        }
    }

    /// score: the path's probability
    fn score(&self, path: &[&Candidate]) -> f64 {
        let mut score = 0.0f64;
        for i in 0..path.len() {
            score += self.scorer.score(path, i, self.gram_size);
        }
        score.exp()
    }
}

/// Correction.join with the phrase suggester's " " separator, the tags
/// around each run of changed terms when highlighting
fn join(c: &Correction, tags: Option<(&str, &str)>) -> String {
    let n = c.candidates.len();
    let parts: Vec<String> = c
        .candidates
        .iter()
        .enumerate()
        .map(|(i, cand)| match tags {
            Some((pre, post)) if !cand.user_input => {
                let mut s = String::new();
                if i == 0 || c.candidates[i - 1].user_input {
                    s.push_str(pre);
                }
                s.push_str(&cand.term);
                if n == i + 1 || c.candidates[i + 1].user_input {
                    s.push_str(post);
                }
                s
            }
            _ => cand.term.clone(),
        })
        .collect();
    parts.join(" ")
}

// ---------------------------------------------------------------------
// The suggestion.
// ---------------------------------------------------------------------

/// Suggestion.Entry.Option
#[derive(Clone, Debug, PartialEq)]
struct PhraseOption {
    text: String,
    highlighted: Option<String>,
    score: f32,
}

/// PhraseSuggestion.Entry: the text, its offset and length (UTF-16
/// units), the cutoff score its options passed, and the options.
#[derive(Clone, Debug, PartialEq)]
struct PhraseEntry {
    text: String,
    offset: usize,
    length: usize,
    cutoff: f64,
    options: Vec<PhraseOption>,
}

impl PhraseEntry {
    /// addOption: only an option scoring above the cutoff
    fn add_option(&mut self, option: PhraseOption) {
        if option.score as f64 > self.cutoff {
            self.options.push(option);
        }
    }
}

/// A shard's (or the reduced) PhraseSuggestion.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PhraseSuggestion {
    pub(crate) name: String,
    size: usize,
    entries: Vec<PhraseEntry>,
}

impl PhraseSuggestion {
    /// A shard's PhraseSuggestion as another node sent it
    pub(crate) fn from_wire(r: es_transport::search::SuggestionResult) -> PhraseSuggestion {
        PhraseSuggestion {
            name: r.name,
            size: r.size.max(0) as usize,
            entries: r
                .entries
                .into_iter()
                .map(|e| PhraseEntry {
                    text: e.text,
                    offset: e.offset.max(0) as usize,
                    length: e.length.max(0) as usize,
                    cutoff: e.cutoff,
                    options: e
                        .options
                        .into_iter()
                        .map(|o| PhraseOption { text: o.text, highlighted: o.highlighted, score: o.score })
                        .collect(),
                })
                .collect(),
        }
    }

    /// The suggestion in its wire form (a shard's, unreduced)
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
                            highlighted: o.highlighted.clone(),
                            score: o.score,
                            collate_match: None,
                            freq: 0,
                            doc: 0,
                            contexts: Vec::new(),
                        })
                        .collect(),
                    cutoff: e.cutoff,
                })
                .collect(),
            kind: es_transport::search::SuggestionKind::Phrase,
        }
    }
}

impl PhraseContext {
    /// Suggester.execute: an empty suggestion on an empty shard, else
    /// PhraseSuggester.innerExecute.
    pub(crate) fn execute(&self, reader: &mut IndexReader) -> Result<PhraseSuggestion, EsException> {
        let mut entry = PhraseEntry {
            text: self.text.clone(),
            offset: 0,
            length: self.text.encode_utf16().count(),
            cutoff: DOUBLE_MIN_VALUE,
            options: Vec::new(),
        };
        if reader.num_docs() > 0 {
            self.inner_execute(reader, &mut entry)?;
        }
        Ok(PhraseSuggestion { name: self.name.clone(), size: self.size, entries: vec![entry] })
    }

    fn inner_execute(&self, reader: &mut IndexReader, entry: &mut PhraseEntry) -> Result<(), EsException> {
        let rwe = self.real_word_error_likelihood as f64;
        let mut gens = Vec::with_capacity(self.generators.len());
        for g in &self.generators {
            let checker = g.create_checker()?;
            let terms = FieldTerms::of(reader, &g.field).map_err(io_error)?;
            if terms.exists() {
                gens.push(DirectGenerator::new(checker, terms, g, rwe));
            }
        }
        let suggest_terms = FieldTerms::of(reader, &self.field).map_err(io_error)?;
        if gens.is_empty() || !suggest_terms.exists() {
            return Ok(());
        }
        let mut generators = Generators { generators: gens, num_candidates: self.shard_size as usize };
        let scorer = WordScorer::new(&suggest_terms, rwe, &self.separator, self.model);
        let (corrections, cutoff) = self.corrections(&mut generators, &scorer)?;
        entry.cutoff = cutoff;
        for c in &corrections {
            let highlighted = match (&self.pre_tag, &self.post_tag) {
                (Some(pre), Some(post)) => Some(join(c, Some((pre, post)))),
                _ => None,
            };
            entry.add_option(PhraseOption { text: join(c, None), highlighted, score: c.score as f32 });
        }
        Ok(())
    }

    /// NoisyChannelSpellChecker.getCorrections: the corrections, best
    /// first, and the cutoff score
    fn corrections(&self, generators: &mut Generators, scorer: &WordScorer) -> Result<(Vec<Correction>, f64), EsException> {
        let rwe = self.real_word_error_likelihood as f64;
        let token_limit = self.token_limit.min(MAX_TOKEN_LIMIT);
        let mut sets: Vec<CandidateSet> = Vec::new();
        let mut current: Option<CandidateSet> = None;
        let (mut any_unigram, mut any_tokens) = (false, false);
        for token in self.analyzer.analyze(&self.text).tokens {
            any_tokens = true;
            if self.require_unigram && token.token_type == TokenType::Shingle {
                continue;
            }
            any_unigram = true;
            if token.position_increment == 0 && token.token_type == TokenType::Synonym {
                let stats = generators.term_stats(&token.term);
                if stats.doc_freq > 0 {
                    let candidate = generators.create_candidate(token.term, stats, rwe, false);
                    let Some(set) = current.as_mut() else {
                        return Err(EsException::internal(
                            "Cannot invoke \"org.elasticsearch.search.suggest.phrase.DirectCandidateGenerator$CandidateSet.addOneCandidate(org.elasticsearch.search.suggest.phrase.DirectCandidateGenerator$Candidate)\" because \"this.currentSet\" is null",
                        ));
                    };
                    // addOneCandidate
                    set.candidates.push(candidate);
                }
            } else {
                if let Some(set) = current.take() {
                    sets.push(set);
                }
                let stats = generators.term_stats(&token.term);
                let original = generators.create_candidate(token.term, stats, 1.0, true);
                current = Some(CandidateSet { candidates: Vec::new(), original });
            }
        }
        if let Some(set) = current.take() {
            sets.push(set);
        }
        if self.require_unigram && !any_unigram && any_tokens {
            return Err(EsException::illegal_argument("At least one unigram is required but all tokens were ngrams"));
        }
        if sets.is_empty() || sets.len() >= token_limit as usize {
            return Ok((Vec::new(), DOUBLE_MIN_VALUE));
        }
        for set in &mut sets {
            generators.draw_candidates(set)?;
        }
        let mut cutoff = DOUBLE_MIN_VALUE;
        let mut candidate_scorer =
            CandidateScorer { scorer, max_num_corrections: self.shard_size as usize, gram_size: self.gram_size, scored_paths: 0 };
        if self.confidence > 0.0 {
            let originals: Vec<&Candidate> = sets.iter().map(|s| &s.original).collect();
            cutoff = candidate_scorer.score(&originals) * self.confidence as f64;
        }
        let corrections = candidate_scorer.find_best_candidates(&sets, self.max_errors, cutoff)?;
        Ok((corrections, cutoff))
    }
}

/// Suggest.COMPARATOR: the higher score first, then the text
fn option_compare(a: &PhraseOption, b: &PhraseOption) -> std::cmp::Ordering {
    crate::term_suggest::java_float_compare(b.score, a.score).then_with(|| a.text.as_bytes().cmp(b.text.as_bytes()))
}

/// Suggestion.reduce (then trim): one shard's suggestion as it is; else
/// each entry's options merged by text (Option.mergeInto: the best score),
/// the cutoff the highest of the shards', the options above it sorted.
pub(crate) fn reduce(mut list: Vec<PhraseSuggestion>) -> Result<PhraseSuggestion, EsException> {
    let mut leader = list.remove(0);
    if !list.is_empty() {
        let size = leader.entries.len();
        for i in 0..size {
            for other in &list {
                if other.entries.len() != size {
                    return Err(EsException::illegal_argument(format!(
                        "Can't merge suggest result, this might be caused by suggest calls across multiple indices with different analysis chains. Suggest entries have different sizes actual [{}] expected [{size}]",
                        other.entries.len()
                    )));
                }
            }
            let mut options: Vec<PhraseOption> = Vec::new();
            let mut cutoff = leader.entries[i].cutoff;
            let leader_text = leader.entries[i].text.clone();
            let entries = std::iter::once(&leader.entries[i]).chain(list.iter().map(|s| &s.entries[i]));
            for entry in entries {
                if entry.text != leader_text {
                    return Err(EsException::illegal_argument(format!(
                        "Can't merge suggest entries, this might be caused by suggest calls across multiple indices with different analysis chains. Suggest entries have different text actual [{}] expected [{leader_text}]",
                        entry.text
                    )));
                }
                cutoff = cutoff.max(entry.cutoff);
                for o in &entry.options {
                    match options.iter_mut().find(|m| m.text == o.text) {
                        Some(m) => m.score = m.score.max(o.score),
                        None => options.push(o.clone()),
                    }
                }
            }
            let reduced = &mut leader.entries[i];
            reduced.cutoff = cutoff;
            reduced.options.clear();
            for o in options {
                reduced.add_option(o);
            }
            reduced.options.sort_by(option_compare);
        }
    }
    for entry in &mut leader.entries {
        entry.options.truncate(leader.size);
    }
    Ok(leader)
}

/// Suggestion.toXContent of a PhraseSuggestion: each entry's text, offset,
/// length and options (text, highlighted when highlighting, score).
pub(crate) fn render(s: &PhraseSuggestion, key: &str) -> String {
    let entries: Vec<String> = s
        .entries
        .iter()
        .map(|e| {
            let options: Vec<String> = e
                .options
                .iter()
                .map(|o| {
                    let highlighted = o.highlighted.as_ref().map(|h| format!(r#","highlighted":{}"#, string(h))).unwrap_or_default();
                    format!(r#"{{"text":{}{highlighted},"score":{}}}"#, string(&o.text), java_float(o.score))
                })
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

    fn err(json: &str) -> String {
        parse(&node(json)).unwrap_err().reason
    }

    #[test]
    fn parses_settings_and_generators() {
        let spec = parse(&node(
            r#"{"field":"f","max_errors":2,"confidence":0,"gram_size":3,"highlight":{"pre_tag":"<b>","post_tag":"</b>"},
                "smoothing":{"laplace":{"alpha":0.7}},"direct_generator":[{"size":3,"field":"g","suggest_mode":"always"}]}"#,
        ))
        .unwrap();
        assert_eq!(spec.max_errors, 2.0);
        assert_eq!(spec.confidence, 0.0);
        assert_eq!(spec.gram_size, Some(3));
        assert_eq!(spec.pre_tag.as_deref(), Some("<b>"));
        assert_eq!(spec.model, Some(Model::Laplace(0.7)));
        assert_eq!(spec.generators.len(), 1);
        assert_eq!((spec.generators[0].field.as_str(), spec.generators[0].size), ("g", Some(3)));
    }

    #[test]
    fn checks_settings() {
        assert_eq!(err(r#"{"field":"f","max_errors":0}"#), "max_error must be > 0.0");
        assert_eq!(err(r#"{"field":"f","token_limit":1001}"#), "token_limit must be <= 1000");
        assert_eq!(err(r#"{"field":"f","x":1}"#), "suggester[phrase] doesn't support field [x]");
        assert_eq!(err(r#"{"field":"f","x":[]}"#), "suggester[phrase]  doesn't support array field [x]");
        assert_eq!(err(r#"{"field":"f","x":{}}"#), "suggester[phrase]  doesn't support array field [x]");
        assert_eq!(err(r#"{"field":"f","highlight":{"pre_tag":"a"}}"#), "Pre and post tag must both be null or both not be null.");
        assert_eq!(err(r#"{"max_errors":1}"#), "the required field option [field] is missing");
        assert_eq!(
            err(r#"{"field":"f","smoothing":{"linear":{"trigram_lambda":0.5}}}"#),
            "linear smoothing lambdas must sum to 1"
        );
        assert_eq!(err(r#"{"field":"f","smoothing":{"x":{}}}"#), "suggester[phrase] doesn't support object field [x]");
    }

    #[test]
    fn generator_setters_wait_for_the_field() {
        assert_eq!(err(r#"{"field":"f","direct_generator":[{"size":0}]}"#), "Required [field]");
        let e = parse(&node(r#"{"field":"f","direct_generator":[{"size":0,"field":"g"}]}"#)).unwrap_err();
        assert!(e.reason.ends_with("[direct_generator] failed to parse field [field]"), "{}", e.reason);
        let e = parse(&node(r#"{"field":"f","direct_generator":[{"field":"g","size":0}]}"#)).unwrap_err();
        assert!(e.reason.ends_with("[direct_generator] failed to parse field [size]"), "{}", e.reason);
    }

    fn cand(term: &str, score: f64, user_input: bool) -> Candidate {
        Candidate {
            term: term.to_string(),
            stats: TermStats { doc_freq: 1, total_term_freq: 1 },
            string_distance: 1.0,
            score,
            user_input,
        }
    }

    #[test]
    fn candidates_merge_by_term_strongest_first() {
        let mut set = CandidateSet { candidates: vec![cand("b", 0.5, false), cand("a", 0.2, false)], original: cand("x", 1.0, true) };
        set.add_candidates(vec![cand("a", 0.9, false), cand("c", 0.5, false)]);
        let terms: Vec<(&str, f64)> = set.candidates.iter().map(|c| (c.term.as_str(), c.score)).collect();
        assert_eq!(terms, [("a", 0.9), ("b", 0.5), ("c", 0.5)]);
    }

    #[test]
    fn joins_with_highlighted_runs() {
        let c = Correction {
            score: 1.0,
            candidates: vec![cand("xorr", 1.0, false), cand("the", 1.0, true), cand("god", 1.0, false), cand("jewel", 1.0, false)],
        };
        assert_eq!(join(&c, None), "xorr the god jewel");
        assert_eq!(join(&c, Some(("<em>", "</em>"))), "<em>xorr</em> the <em>god jewel</em>");
    }
}
