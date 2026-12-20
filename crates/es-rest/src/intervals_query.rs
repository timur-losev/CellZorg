// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/{IntervalQueryBuilder,
//   IntervalsSourceProvider,IntervalBuilder,ExpansionLimitIntervalsSource}.java
//   server/src/main/java/org/elasticsearch/index/mapper/{TextFieldMapper,
//   TextFamilyFieldType}.java (the interval sources of a text field)
//   server/src/main/java/org/elasticsearch/common/unit/Fuzziness.java
//   server/src/main/java/org/elasticsearch/search/SearchUtils.java
//     (DEFAULT_MAX_CLAUSE_COUNT)
//
// The `intervals` query: its rules (match, any_of, all_of, prefix,
// wildcard, regexp, fuzzy, range) and their filters, parsed as
// IntervalQueryBuilder.fromXContent does, then built into a Lucene
// IntervalQuery over a text field (core_codec_lucene::intervals).
//
// The parsers' token-located failures (an unknown option, a value of a
// type a field does not take) cannot be reproduced from the parsed body:
// they answer the unsupported_query_exception this DSL uses for options it
// does not take. Not ported: the `script` filter (Painless), text fields
// that answer positional queries from their values (columnar indices),
// match_only_text and the index_prefixes subfield (their mappings are not
// served here).

use std::sync::Arc;

use core_analysis_lucene::graph::TokenGraph;
use core_analysis_lucene::Token;
use core_codec_lucene::automaton::{self as ops, DEFAULT_DETERMINIZE_WORK_LIMIT};
use core_codec_lucene::intervals::{self as iv, IntervalsSource};
use core_codec_lucene::search::Query;
use es_data::analysis::{NamedAnalyzer, Resolved};
use serde_json::{Map, Value};

use crate::dsl::{err, unsupported, DslError, FieldKind, FieldTypes};

/// IndexSearcher.getMaxClauseCount on this node: Lucene's default, which
/// is SearchUtils.DEFAULT_MAX_CLAUSE_COUNT, the floor Elasticsearch puts
/// under the value it derives from its heap (DIVERGENCES D-0045).
fn max_clause_count() -> usize {
    iv::max_clause_count()
}

/// IntervalsSourceProvider: a rule, as parsed.
#[derive(Debug, Clone, PartialEq)]
enum Rule {
    Match {
        query: String,
        max_gaps: i32,
        ordered: bool,
        analyzer: Option<String>,
        filter: Option<Box<Filter>>,
        use_field: Option<String>,
    },
    AnyOf {
        rules: Vec<Rule>,
        filter: Option<Box<Filter>>,
    },
    AllOf {
        rules: Vec<Rule>,
        ordered: bool,
        max_gaps: i32,
        filter: Option<Box<Filter>>,
    },
    Prefix {
        prefix: String,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
    Wildcard {
        pattern: String,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
    Regexp {
        pattern: String,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
    Fuzzy {
        term: String,
        prefix_length: i32,
        transpositions: bool,
        fuzziness: Fuzziness,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
    Range {
        lower: String,
        upper: String,
        include_lower: bool,
        include_upper: bool,
        analyzer: Option<String>,
        use_field: Option<String>,
    },
}

/// IntervalFilter: its type (lower-cased) and the rule it filters with.
#[derive(Debug, Clone, PartialEq)]
struct Filter {
    kind: String,
    rule: Rule,
}

/// org.elasticsearch.common.unit.Fuzziness: an edit distance, or AUTO
/// with its bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fuzziness {
    Edits(i32),
    Auto { low: i32, high: i32 },
}

const DEFAULT_LOW_DISTANCE: i32 = 3;
const DEFAULT_HIGH_DISTANCE: i32 = 6;

impl Fuzziness {
    const AUTO: Fuzziness = Fuzziness::Auto { low: DEFAULT_LOW_DISTANCE, high: DEFAULT_HIGH_DISTANCE };

    /// Fuzziness.fromEdits
    fn from_edits(edits: i64) -> Result<Fuzziness, DslError> {
        match edits {
            0..=2 => Ok(Fuzziness::Edits(edits as i32)),
            _ => Err(err("illegal_argument_exception", format!("Valid edit distances are [0, 1, 2] but was [{edits}]"))),
        }
    }

    /// Fuzziness.fromString
    fn from_string(text: &str) -> Result<Fuzziness, DslError> {
        if text.is_empty() {
            return Err(err("illegal_argument_exception", "fuzziness cannot be null or empty."));
        }
        let upper = text.to_uppercase();
        if upper == "AUTO" {
            return Ok(Fuzziness::AUTO);
        }
        if upper.starts_with("AUTO:") {
            return Self::parse_custom_auto(&upper);
        }
        match es_data::java_fmt::java_parse_float(&upper) {
            Ok(f) => {
                if f % 1.0 > 0.0 {
                    return Err(err(
                        "illegal_argument_exception",
                        format!("fuzziness needs to be one of 0.0, 1.0 or 2.0 but was {}", es_data::java_fmt::java_float(f)),
                    ));
                }
                Self::from_edits(f as i32 as i64)
            }
            Err(_) => Err(err("illegal_argument_exception", format!("fuzziness cannot be [{text}]."))),
        }
    }

    /// Fuzziness.parseCustomAuto (String.split drops trailing empty
    /// strings)
    fn parse_custom_auto(upper: &str) -> Result<Fuzziness, DslError> {
        let mut limits: Vec<&str> = upper["AUTO:".len()..].split(',').collect();
        while limits.last() == Some(&"") {
            limits.pop();
        }
        if limits.len() != 2 {
            return Err(err("parse_exception", "failed to find low and high distance values"));
        }
        match (limits[0].parse::<i32>(), limits[1].parse::<i32>()) {
            (Ok(low), Ok(high)) => {
                if low < 0 || high < 0 || low > high {
                    return Err(err(
                        "parse_exception",
                        format!("fuzziness wrongly configured [{upper}]. Must be 0 < lower value <= higher value."),
                    ));
                }
                Ok(Fuzziness::Auto { low, high })
            }
            _ => Err(err("parse_exception", format!("failed to parse [{upper}] as a \"auto:int,int\""))),
        }
    }

    /// Fuzziness.parse: a string, or a number as an int
    fn parse(v: &Value) -> Result<Fuzziness, DslError> {
        match v {
            Value::String(s) => Self::from_string(s),
            Value::Number(n) => match n.as_i64().or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64)) {
                Some(i) => Self::from_edits(i),
                None => Err(unsupported(format!("[fuzzy] a [fuzziness] of [{n}] is not supported yet"))),
            },
            other => Err(err(
                "illegal_argument_exception",
                format!("Can't parse fuzziness on token: [{}]", token_name(other)),
            )),
        }
    }

    /// Fuzziness.asDistance(text): AUTO by the text's code points
    fn as_distance(&self, text: &str) -> i32 {
        match *self {
            Fuzziness::Auto { low, high } => {
                let len = text.chars().count() as i32;
                if len < low {
                    0
                } else if len < high {
                    1
                } else {
                    2
                }
            }
            Fuzziness::Edits(e) => e.min(2),
        }
    }
}

/// The token a value starts with, as XContentParser.Token names it.
fn token_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "VALUE_NULL",
        Value::Bool(_) => "VALUE_BOOLEAN",
        Value::Number(_) => "VALUE_NUMBER",
        Value::String(_) => "VALUE_STRING",
        Value::Array(_) => "START_ARRAY",
        Value::Object(_) => "START_OBJECT",
    }
}

fn parsing(reason: impl Into<String>) -> DslError {
    err("parsing_exception", reason)
}

fn illegal(reason: impl Into<String>) -> DslError {
    err("illegal_argument_exception", reason)
}

// ---------------- parsing ----------------

/// IntervalQueryBuilder.fromXContent, then doToQuery: the query (boosted)
/// and its name.
pub(crate) fn parse(body: &Value, types: &FieldTypes) -> Result<(Query, Option<String>), DslError> {
    let obj = body
        .as_object()
        .ok_or_else(|| parsing("[intervals] query malformed, no start_object after query name"))?;
    let mut entries = obj.iter();
    let Some((field, spec)) = entries.next() else {
        return Err(parsing("Expected [FIELD_NAME] but got [END_OBJECT]"));
    };
    let spec = spec
        .as_object()
        .ok_or_else(|| parsing(format!("Expected [START_OBJECT] but got [{}]", token_name(spec))))?;
    let mut name = None;
    let mut boost = 1.0f32;
    let mut rule: Option<(String, Rule)> = None;
    for (k, v) in spec {
        match k.as_str() {
            "_name" => name = Some(crate::dsl::name_text("intervals", v)?),
            "boost" => boost = crate::dsl::boost_value("intervals", v)?,
            _ => {
                if let Some((found, _)) = &rule {
                    return Err(parsing(format!("Only one interval rule can be specified, found [{found}] and [{k}]")));
                }
                rule = Some((k.clone(), parse_rule(k, v)?));
            }
        }
    }
    if entries.next().is_some() {
        return Err(parsing("Expected [END_OBJECT] but got [FIELD_NAME]"));
    }
    let Some((_, rule)) = rule else {
        return Err(parsing("Missing intervals from interval query definition"));
    };
    crate::dsl::check_boost("intervals", body, boost)?;
    let query = to_query(field, &rule, types).map_err(crate::dsl::to_query_failure)?;
    Ok((Query::boosted(query, boost), name))
}

/// IntervalsSourceProvider.fromXContent: the rule under its name.
fn parse_rule(name: &str, v: &Value) -> Result<Rule, DslError> {
    let opts = |allowed: &[&str]| -> Result<Opts<'_>, DslError> {
        let o = v
            .as_object()
            .ok_or_else(|| unsupported(format!("[{name}] an interval rule of [{v}] is not supported yet")))?;
        for k in o.keys() {
            if !allowed.contains(&k.as_str()) {
                return Err(unsupported(format!("[{name}] option [{k}] is not supported yet")));
            }
        }
        Ok(Opts { rule: rule_name(name), o })
    };
    match name {
        "match" => {
            let o = opts(&["query", "max_gaps", "ordered", "analyzer", "filter", "use_field"])?;
            o.required(&["query"])?;
            Ok(Rule::Match {
                query: o.string("query")?.expect("required"),
                max_gaps: o.int("max_gaps")?.unwrap_or(-1),
                ordered: o.boolean("ordered")?.unwrap_or(false),
                analyzer: o.string("analyzer")?,
                filter: o.filter()?,
                use_field: o.string("use_field")?,
            })
        }
        "any_of" => {
            let o = opts(&["intervals", "filter"])?;
            o.required(&["intervals"])?;
            Ok(Rule::AnyOf { rules: o.rules("intervals")?, filter: o.filter()? })
        }
        "all_of" => {
            let o = opts(&["ordered", "intervals", "max_gaps", "filter"])?;
            o.required(&["intervals"])?;
            Ok(Rule::AllOf {
                rules: o.rules("intervals")?,
                ordered: o.boolean("ordered")?.unwrap_or(false),
                max_gaps: o.int("max_gaps")?.unwrap_or(-1),
                filter: o.filter()?,
            })
        }
        "prefix" => {
            let o = opts(&["prefix", "analyzer", "use_field"])?;
            o.required(&["prefix"])?;
            Ok(Rule::Prefix {
                prefix: o.string("prefix")?.expect("required"),
                analyzer: o.string("analyzer")?,
                use_field: o.string("use_field")?,
            })
        }
        "wildcard" | "regexp" => {
            let o = opts(&["pattern", "analyzer", "use_field"])?;
            o.required(&["pattern"])?;
            let pattern = o.string("pattern")?.expect("required");
            let (analyzer, use_field) = (o.string("analyzer")?, o.string("use_field")?);
            Ok(if name == "wildcard" {
                Rule::Wildcard { pattern, analyzer, use_field }
            } else {
                Rule::Regexp { pattern, analyzer, use_field }
            })
        }
        "fuzzy" => {
            let o = opts(&["term", "prefix_length", "transpositions", "fuzziness", "analyzer", "use_field"])?;
            o.required(&["term"])?;
            Ok(Rule::Fuzzy {
                term: o.string("term")?.expect("required"),
                // FuzzyQueryBuilder.DEFAULT_PREFIX_LENGTH, DEFAULT_TRANSPOSITIONS,
                // DEFAULT_FUZZINESS
                prefix_length: o.int("prefix_length")?.unwrap_or(0),
                transpositions: o.boolean("transpositions")?.unwrap_or(true),
                fuzziness: match o.o.get("fuzziness") {
                    Some(v) => Fuzziness::parse(v)?,
                    None => Fuzziness::AUTO,
                },
                analyzer: o.string("analyzer")?,
                use_field: o.string("use_field")?,
            })
        }
        "range" => {
            let o = opts(&["gte", "gt", "lte", "lt", "analyzer", "use_field"])?;
            let (gte, gt, lte, lt) = (o.string("gte")?, o.string("gt")?, o.string("lte")?, o.string("lt")?);
            let (analyzer, use_field) = (o.string("analyzer")?, o.string("use_field")?);
            if gte.is_some() == gt.is_some() {
                return Err(illegal("Either [gte] or [gt], one of them must be provided"));
            }
            if lte.is_some() == lt.is_some() {
                return Err(illegal("Either [lte] or [lt], one of them must be provided"));
            }
            Ok(Rule::Range {
                include_lower: gte.is_some(),
                lower: gte.or(gt).expect("one"),
                include_upper: lte.is_some(),
                upper: lte.or(lt).expect("one"),
                analyzer,
                use_field,
            })
        }
        other => Err(parsing(format!(
            "Unknown interval type [{other}], expecting one of [match, any_of, all_of, prefix, wildcard, regexp, range]"
        ))),
    }
}

fn rule_name(name: &str) -> &'static str {
    match name {
        "match" => "match",
        "any_of" => "any_of",
        "all_of" => "all_of",
        "prefix" => "prefix",
        "wildcard" => "wildcard",
        "regexp" => "regexp",
        "fuzzy" => "fuzzy",
        _ => "range",
    }
}

/// A rule's options, as its ConstructingObjectParser reads them.
struct Opts<'a> {
    rule: &'static str,
    o: &'a Map<String, Value>,
}

impl Opts<'_> {
    fn bad(&self, key: &str, v: &Value) -> DslError {
        unsupported(format!("[{}] a [{key}] of [{v}] is not supported yet", self.rule))
    }

    /// ConstructingObjectParser: the constructor arguments it never saw
    fn required(&self, keys: &[&str]) -> Result<(), DslError> {
        let missing: Vec<&str> = keys.iter().copied().filter(|k| !self.o.contains_key(*k)).collect();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(illegal(format!("Required [{}]", missing.join(", "))))
        }
    }

    /// declareString
    fn string(&self, key: &str) -> Result<Option<String>, DslError> {
        match self.o.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(v) => Err(self.bad(key, v)),
        }
    }

    /// declareInt: parser.intValue(), a number (a fraction truncated) or
    /// its text
    fn int(&self, key: &str) -> Result<Option<i32>, DslError> {
        let Some(v) = self.o.get(key) else { return Ok(None) };
        let d = match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => es_data::java_fmt::java_parse_double(s).ok(),
            _ => None,
        };
        match d {
            Some(d) if d.is_finite() && d >= i32::MIN as f64 && d <= i32::MAX as f64 => Ok(Some(d as i32)),
            _ => Err(self.bad(key, v)),
        }
    }

    /// declareBoolean
    fn boolean(&self, key: &str) -> Result<Option<bool>, DslError> {
        self.o.get(key).map(|v| crate::multi_term::boolean_value(self.rule, key, v)).transpose()
    }

    /// declareObjectArray of parseInnerIntervals: an array of rules, or one
    fn rules(&self, key: &str) -> Result<Vec<Rule>, DslError> {
        match self.o.get(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => items.iter().map(|item| self.inner_rule(key, item)).collect(),
            Some(item @ Value::Object(_)) => Ok(vec![self.inner_rule(key, item)?]),
            Some(v) => Err(self.bad(key, v)),
        }
    }

    /// IntervalsSourceProvider.parseInnerIntervals
    fn inner_rule(&self, key: &str, item: &Value) -> Result<Rule, DslError> {
        let o = item.as_object().ok_or_else(|| self.bad(key, item))?;
        let mut entries = o.iter();
        let Some((name, v)) = entries.next() else {
            return Err(parsing("Expected [FIELD_NAME] but got [END_OBJECT]"));
        };
        let rule = parse_rule(name, v)?;
        if entries.next().is_some() {
            return Err(parsing("Expected [END_OBJECT] but got [FIELD_NAME]"));
        }
        Ok(rule)
    }

    /// IntervalFilter.fromXContent
    fn filter(&self) -> Result<Option<Box<Filter>>, DslError> {
        let Some(v) = self.o.get("filter") else { return Ok(None) };
        let o = v.as_object().ok_or_else(|| self.bad("filter", v))?;
        let mut entries = o.iter();
        let Some((kind, spec)) = entries.next() else {
            return Err(parsing("Expected [FIELD_NAME] but got [END_OBJECT]"));
        };
        if kind == "script" {
            return Err(unsupported("[intervals] a [script] filter is not supported yet"));
        }
        let inner = spec
            .as_object()
            .ok_or_else(|| parsing(format!("Expected [START_OBJECT] but got [{}]", token_name(spec))))?;
        let mut inner_entries = inner.iter();
        let Some((name, rule)) = inner_entries.next() else {
            return Err(parsing("Expected [FIELD_NAME] but got [END_OBJECT]"));
        };
        let rule = parse_rule(name, rule)?;
        if inner_entries.next().is_some() || entries.next().is_some() {
            return Err(parsing("Expected [END_OBJECT] but got [FIELD_NAME]"));
        }
        Ok(Some(Box::new(Filter { kind: kind.to_lowercase(), rule })))
    }
}

// ---------------- building ----------------

/// The text field type a rule reads (TextFieldType): its name, whether it
/// indexes positions and its search analyzer.
#[derive(Clone)]
struct TextType {
    name: String,
    has_positions: bool,
    search_analyzer: Arc<NamedAnalyzer>,
}

/// IntervalQueryBuilder.doToQuery
fn to_query(field: &str, rule: &Rule, types: &FieldTypes) -> Result<Query, DslError> {
    // lenient with unmapped fields, the use_field ones of the rules too
    // (not of their filters: extractFields does not visit them)
    if types.kind(field) == FieldKind::Unmapped {
        return Ok(Query::MatchNone);
    }
    let mut masked = Vec::new();
    rule.extract_fields(&mut masked);
    if masked.iter().any(|f| types.kind(f) == FieldKind::Unmapped) {
        return Ok(Query::MatchNone);
    }
    let ft = text_type(field, types)?;
    let source = rule.source(&ft, types)?;
    // what a Lucene builder threw while the source was built
    if let Some(e) = source.build_error() {
        let kind = match e.java_type() {
            "IndexOutOfBoundsException" => "index_out_of_bounds_exception",
            _ => "illegal_argument_exception",
        };
        return Err(err(kind, e.to_string()));
    }
    Ok(Query::Intervals { field: field.to_string(), source: Arc::new(source) })
}

/// ExpansionLimitIntervalsSource.translate: a rule that expanded to more
/// terms than it may in a segment fails the shard with an
/// IllegalArgumentException naming the field of its interval query (the
/// first of the query's interval queries over that pattern, in the order
/// their scorers are made). None for any other failure.
pub(crate) fn search_failure(
    e: &(dyn std::error::Error + Send + Sync + 'static),
    query: &Query,
) -> Option<es_index::errors::EsException> {
    let t = e.downcast_ref::<iv::TooManyTerms>()?;
    let mut fields = Vec::new();
    interval_queries(query, &mut fields);
    let pattern = format!("({})", t.pattern);
    let field = fields
        .iter()
        .find(|(_, s)| s.to_string().contains(&pattern))
        .or(fields.first())
        .map(|(f, _)| f.as_str())?;
    Some(es_index::errors::EsException::illegal_argument(format!(
        "[intervals] rule on field [{field}] {t}; use a more selective pattern"
    )))
}

/// The interval queries of a query, in clause order.
fn interval_queries<'q>(q: &'q Query, out: &mut Vec<(&'q String, &'q IntervalsSource)>) {
    match q {
        Query::Intervals { field, source } => out.push((field, source)),
        Query::Bool { must, should, must_not, filter } => {
            must.iter().chain(should).chain(must_not).chain(filter).for_each(|c| interval_queries(c, out))
        }
        Query::ConstantScore(inner) | Query::Boost { query: inner, .. } => interval_queries(inner, out),
        Query::DisMax { disjuncts, .. } => disjuncts.iter().for_each(|d| interval_queries(d, out)),
        Query::ToParentBlockJoin { child, parents, .. } => {
            interval_queries(child, out);
            interval_queries(parents, out);
        }
        _ => {}
    }
}

/// The field a rule names as a TextFamilyFieldType, or the failure of the
/// other field types' interval methods (TextFamilyFieldType, useField).
fn text_type(name: &str, types: &FieldTypes) -> Result<TextType, DslError> {
    let not_text = |type_name: &str| {
        illegal(format!(
            "Can only use interval queries on text fields - not on [{name}] which is of type [{type_name}]"
        ))
    };
    match types.kind(name) {
        FieldKind::Unmapped => Err(unsupported(format!(
            "[intervals] a filter rule whose [use_field] [{name}] is unmapped is not supported yet"
        ))),
        FieldKind::FlattenedKeyed => Err(not_text("flattened")),
        FieldKind::Id => Err(not_text("_id")),
        _ => match types.mapped(name) {
            Some(m) if m.type_name == "text" => match &m.search_named {
                // a text field indexing no terms has no positions either
                Some(a) => Ok(TextType {
                    name: name.to_string(),
                    has_positions: m.indexed && m.has_positions,
                    search_analyzer: a.clone(),
                }),
                None => Err(unsupported(format!("[intervals] on field [{name}] is not supported yet"))),
            },
            Some(m) if !m.type_name.is_empty() => Err(not_text(m.type_name)),
            _ => Err(unsupported(format!("[intervals] on field [{name}] is not supported yet"))),
        },
    }
}

/// IndexAnalyzers.get: the named analyzer, None when the index has none
/// of that name (the rule then uses the field's search analyzer).
fn lookup_analyzer(name: &Option<String>, types: &FieldTypes) -> Result<Option<Arc<NamedAnalyzer>>, DslError> {
    let Some(name) = name else { return Ok(None) };
    match types.analyzers().get(name) {
        Resolved::Found(a) => Ok(Some(a)),
        Resolved::Missing => Ok(None),
        Resolved::NotSupported(_) => Err(unsupported(format!("[intervals] the analyzer [{name}] is not supported yet"))),
    }
}

/// The analyzer and field type of a rule with `analyzer` and `use_field`:
/// the named analyzer (looked up first), else the search analyzer of the
/// field read, which is the use_field's when there is one.
fn analyzer_and_type(
    analyzer: &Option<String>,
    use_field: &Option<String>,
    ft: &TextType,
    types: &FieldTypes,
) -> Result<(Arc<NamedAnalyzer>, TextType), DslError> {
    let named = lookup_analyzer(analyzer, types)?;
    let ft = match use_field {
        Some(u) => text_type(u, types)?,
        None => ft.clone(),
    };
    Ok((named.unwrap_or_else(|| ft.search_analyzer.clone()), ft))
}

/// Intervals.fixField when the rule reads another field.
fn fixed(use_field: &Option<String>, source: IntervalsSource) -> IntervalsSource {
    match use_field {
        Some(u) => iv::fix_field(u, source),
        None => source,
    }
}

/// IntervalsSourceProvider.checkRegexLength (String.length: UTF-16 units)
fn check_regex_length(pattern: &str, rule: &str, types: &FieldTypes) -> Result<(), DslError> {
    let max = types.limits().max_regex_length;
    let len = pattern.encode_utf16().count();
    if len > max {
        return Err(illegal(format!(
            "The length of [{len}] used in the [{rule}] rule of the Intervals Query request has exceeded the allowed maximum of [{max}]. This maximum can be set by changing the [index.max_regex_length] index level setting."
        )));
    }
    Ok(())
}

/// TextFieldType.reanalyzeIntervals: a field without positions answers no
/// interval (nor from its values: that is the columnar modes')
fn with_positions(ft: &TextType, source: IntervalsSource) -> Result<IntervalsSource, DslError> {
    if ft.has_positions {
        Ok(source)
    } else {
        Err(illegal(format!("Cannot create intervals over field [{}] with no positions indexed", ft.name)))
    }
}

fn automaton_failure(e: ops::AutomatonError) -> DslError {
    crate::multi_term::automaton_error(e)
}

impl Rule {
    /// extractFields: the use_field of every rule, but those of filters
    fn extract_fields(&self, out: &mut Vec<String>) {
        match self {
            Rule::AnyOf { rules, .. } | Rule::AllOf { rules, .. } => rules.iter().for_each(|r| r.extract_fields(out)),
            Rule::Match { use_field, .. }
            | Rule::Prefix { use_field, .. }
            | Rule::Wildcard { use_field, .. }
            | Rule::Regexp { use_field, .. }
            | Rule::Fuzzy { use_field, .. }
            | Rule::Range { use_field, .. } => out.extend(use_field.iter().cloned()),
        }
    }

    /// IntervalsSourceProvider.getSource
    fn source(&self, ft: &TextType, types: &FieldTypes) -> Result<IntervalsSource, DslError> {
        match self {
            Rule::Match { query, max_gaps, ordered, analyzer, filter, use_field } => {
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let tokens = analyzer.analyze(query).tokens;
                let source = fixed(use_field, analyze_text(&ft, &tokens, *max_gaps, *ordered)?);
                match filter {
                    Some(f) => f.apply(source, &ft, types),
                    None => Ok(source),
                }
            }
            Rule::AnyOf { rules, filter } => {
                let sources = rules.iter().map(|r| r.source(ft, types)).collect::<Result<Vec<_>, _>>()?;
                let source = iv::or(sources);
                match filter {
                    Some(f) => f.apply(source, ft, types),
                    None => Ok(source),
                }
            }
            Rule::AllOf { rules, ordered, max_gaps, filter } => {
                let sources = rules.iter().map(|r| r.source(ft, types)).collect::<Result<Vec<_>, _>>()?;
                let source = combine_sources(sources, *max_gaps, *ordered);
                match filter {
                    Some(f) => f.apply(source, ft, types),
                    None => Ok(source),
                }
            }
            Rule::Prefix { prefix, analyzer, use_field } => {
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let term = analyzer.normalize(prefix);
                // TextFieldType.prefixIntervals: Intervals.prefix
                let automaton = ops::prefix_automaton(term.as_bytes());
                let source = iv::multiterm(Arc::new(automaton), true, max_clause_count(), &format!("{term}*"));
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
            Rule::Wildcard { pattern, analyzer, use_field } => {
                check_regex_length(pattern, "wildcard", types)?;
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let pattern = analyzer.normalize(pattern);
                // Intervals.wildcard: WildcardQuery.toAutomaton
                let automaton = ops::wildcard_automaton(&pattern, DEFAULT_DETERMINIZE_WORK_LIMIT).map_err(automaton_failure)?;
                let source = iv::multiterm(Arc::new(automaton), false, max_clause_count(), &pattern);
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
            Rule::Regexp { pattern, analyzer, use_field } => {
                check_regex_length(pattern, "regexp", types)?;
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let pattern = analyzer.normalize(pattern);
                // Intervals.regexp: new RegExp(text) (every syntax flag),
                // determinized
                let automaton = core_codec_lucene::regexp::regexp_automaton(
                    &pattern,
                    core_codec_lucene::regexp::ALL,
                    0,
                    DEFAULT_DETERMINIZE_WORK_LIMIT,
                )
                .map_err(automaton_failure)?;
                let source = iv::multiterm(Arc::new(automaton), false, max_clause_count(), &pattern);
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
            Rule::Fuzzy { term, prefix_length, transpositions, fuzziness, analyzer, use_field } => {
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let normalized = analyzer.normalize(term);
                let max_edits = fuzziness.as_distance(term);
                // FuzzyQuery's checks (maxEdits within [0, 2] by asDistance)
                if *prefix_length < 0 {
                    return Err(illegal("prefixLength cannot be negative."));
                }
                // FuzzyQuery.getAutomata: a code point automaton
                let automaton = core_codec_lucene::levenshtein::fuzzy_automaton(
                    &normalized,
                    max_edits,
                    *prefix_length,
                    *transpositions,
                );
                let source = iv::multiterm(Arc::new(automaton), false, max_clause_count(), &normalized);
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
            Rule::Range { lower, upper, include_lower, include_upper, analyzer, use_field } => {
                let (analyzer, ft) = analyzer_and_type(analyzer, use_field, ft, types)?;
                let (lower, upper) = (analyzer.normalize(lower), analyzer.normalize(upper));
                // Intervals.range: TermRangeQuery.toAutomaton, binary
                let automaton = ops::term_range_automaton(
                    Some(lower.as_bytes()),
                    Some(upper.as_bytes()),
                    *include_lower,
                    *include_upper,
                );
                let source =
                    iv::multiterm(Arc::new(automaton), true, max_clause_count(), &format!("{{{lower},{upper}}}"));
                Ok(fixed(use_field, with_positions(&ft, source)?))
            }
        }
    }
}

impl Filter {
    /// IntervalFilter.filter: the filter's own source first, then the
    /// relation its type names
    fn apply(&self, input: IntervalsSource, ft: &TextType, types: &FieldTypes) -> Result<IntervalsSource, DslError> {
        let filter = self.rule.source(ft, types)?;
        Ok(match self.kind.as_str() {
            "containing" => iv::containing(input, filter),
            "contained_by" => iv::contained_by(input, filter),
            "not_containing" => iv::not_containing(input, filter),
            "not_contained_by" => iv::not_contained_by(input, filter),
            "overlapping" => iv::overlapping(input, filter),
            "not_overlapping" => iv::non_overlapping(input, filter),
            "before" => iv::before(input, filter),
            "after" => iv::after(input, filter),
            other => return Err(illegal(format!("Unknown filter type [{other}]"))),
        })
    }
}

// ---------------- IntervalBuilder ----------------

/// IntervalBuilder.NO_INTERVALS
fn no_intervals() -> IntervalsSource {
    iv::es_no_intervals()
}

/// TextFieldType.termIntervals
fn term_intervals(ft: &TextType, term: &str) -> Result<IntervalsSource, DslError> {
    with_positions(ft, iv::term(term.as_bytes()))
}

/// IntervalBuilder.analyzeText over the analyzer's tokens
fn analyze_text(ft: &TextType, tokens: &[Token], max_gaps: i32, ordered: bool) -> Result<IntervalsSource, DslError> {
    // phase 1: the tokens, and whether any is stacked or spans positions
    let has_synonyms = tokens.iter().any(|t| t.position_increment == 0);
    let is_graph = tokens.iter().any(|t| t.position_length > 1);
    // phase 2: a term, a graph, or a phrase
    match tokens {
        [] => Ok(no_intervals()),
        [t] => term_intervals(ft, &t.term),
        _ if is_graph => Ok(combine_sources(analyze_graph(ft, tokens)?, max_gaps, ordered)),
        _ if has_synonyms => analyze_synonyms(ft, tokens, max_gaps, ordered),
        _ => Ok(combine_sources(analyze_terms(ft, tokens)?, max_gaps, ordered)),
    }
}

/// IntervalBuilder.combineSources
fn combine_sources(mut sources: Vec<IntervalsSource>, max_gaps: i32, ordered: bool) -> IntervalsSource {
    match sources.len() {
        0 => return no_intervals(),
        1 => return sources.pop().expect("one"),
        _ => {}
    }
    if max_gaps == 0 && ordered {
        return iv::phrase(sources);
    }
    let inner = if ordered { iv::ordered(sources) } else { iv::unordered(sources) };
    if max_gaps == -1 {
        return inner;
    }
    iv::maxgaps(max_gaps, inner)
}

/// IntervalBuilder.analyzeTerms: each token's term, extended back over the
/// positions before it the analysis left empty
fn analyze_terms(ft: &TextType, tokens: &[Token]) -> Result<Vec<IntervalsSource>, DslError> {
    tokens
        .iter()
        .map(|t| Ok(extend(term_intervals(ft, &t.term)?, t.position_increment as i32 - 1)))
        .collect()
}

/// IntervalBuilder.extend
fn extend(source: IntervalsSource, preceding_spaces: i32) -> IntervalsSource {
    if preceding_spaces == 0 {
        return source;
    }
    iv::extend(source, preceding_spaces, 0)
}

/// IntervalBuilder.analyzeSynonyms: a disjunction of the terms stacked at
/// each position
fn analyze_synonyms(ft: &TextType, tokens: &[Token], max_gaps: i32, ordered: bool) -> Result<IntervalsSource, DslError> {
    let mut terms = Vec::new();
    let mut synonyms: Vec<IntervalsSource> = Vec::new();
    let mut spaces = 0;
    for t in tokens {
        let inc = t.position_increment as i32;
        if inc > 0 {
            match synonyms.len() {
                0 => {}
                1 => terms.push(extend(synonyms.pop().expect("one"), spaces)),
                _ => terms.push(extend(iv::or(std::mem::take(&mut synonyms)), spaces)),
            }
            synonyms.clear();
            spaces = inc - 1;
        }
        synonyms.push(term_intervals(ft, &t.term)?);
    }
    if synonyms.len() == 1 {
        terms.push(extend(synonyms.pop().expect("one"), spaces));
    } else {
        terms.push(extend(iv::or(synonyms), spaces));
    }
    Ok(combine_sources(terms, max_gaps, ordered))
}

/// A failure of GraphTokenStreamFiniteStrings (as match_query reports it)
fn graph_failure(reason: String) -> DslError {
    let kind = if reason.starts_with("Malformed") { "illegal_state_exception" } else { "illegal_argument_exception" };
    err(kind, reason)
}

/// IntervalBuilder.analyzeGraph: per stretch between articulation points,
/// a disjunction of the phrases of its paths where it has side paths,
/// else the terms of its one path
fn analyze_graph(ft: &TextType, tokens: &[Token]) -> Result<Vec<IntervalsSource>, DslError> {
    let graph = TokenGraph::new(tokens).map_err(graph_failure)?;
    let points = graph.articulation_points().map_err(graph_failure)?;
    let mut clauses = Vec::new();
    let mut last_state = 0;
    for i in 0..=points.len() {
        let start = last_state;
        let end = points.get(i).copied();
        if let Some(e) = end {
            last_state = e;
        }
        let paths = graph.finite_strings(start, end).map_err(graph_failure)?;
        if graph.has_side_path(start) {
            let mut phrases = Vec::new();
            for path in &paths {
                let phrase = combine_sources(analyze_terms(ft, path)?, 0, true);
                if phrases.len() >= max_clause_count() {
                    return Err(err("too_many_clauses", format!("maxClauseCount is set to {}", max_clause_count())));
                }
                phrases.push(phrase);
            }
            if !phrases.is_empty() {
                clauses.push(iv::or(phrases));
            }
        } else if let Some(path) = paths.first() {
            clauses.extend(analyze_terms(ft, path)?);
        }
    }
    Ok(clauses)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzziness_parses_as_elasticsearch_does() {
        let p = |v: Value| Fuzziness::parse(&v).map_err(|e| (e.kind, e.reason));
        assert_eq!(p(Value::from("AUTO")), Ok(Fuzziness::AUTO));
        assert_eq!(p(Value::from("auto")), Ok(Fuzziness::AUTO));
        assert_eq!(p(Value::from("AUTO:3,6")), Ok(Fuzziness::AUTO));
        assert_eq!(p(Value::from("auto:2,4,")), Ok(Fuzziness::Auto { low: 2, high: 4 }));
        assert_eq!(p(Value::from("AUTO:4,2")).unwrap_err().1, "fuzziness wrongly configured [AUTO:4,2]. Must be 0 < lower value <= higher value.");
        assert_eq!(p(Value::from("AUTO:a,2")).unwrap_err().1, "failed to parse [AUTO:A,2] as a \"auto:int,int\"");
        assert_eq!(p(Value::from("AUTO:2")).unwrap_err().1, "failed to find low and high distance values");
        assert_eq!(p(Value::from("1")), Ok(Fuzziness::Edits(1)));
        assert_eq!(p(Value::from("2.0")), Ok(Fuzziness::Edits(2)));
        assert_eq!(p(Value::from(1.7)), Ok(Fuzziness::Edits(1)));
        assert_eq!(p(Value::from("1.5")).unwrap_err().1, "fuzziness needs to be one of 0.0, 1.0 or 2.0 but was 1.5");
        assert_eq!(p(Value::from("3")).unwrap_err().1, "Valid edit distances are [0, 1, 2] but was [3]");
        assert_eq!(p(Value::from("x")).unwrap_err().1, "fuzziness cannot be [x].");
        assert_eq!(p(Value::from("")).unwrap_err().1, "fuzziness cannot be null or empty.");
        assert_eq!(p(Value::Bool(true)).unwrap_err().1, "Can't parse fuzziness on token: [VALUE_BOOLEAN]");
        // AUTO by code points: below 3 exact, below 6 one edit, else two
        assert_eq!(Fuzziness::AUTO.as_distance("ab"), 0);
        assert_eq!(Fuzziness::AUTO.as_distance("cald"), 1);
        assert_eq!(Fuzziness::AUTO.as_distance("outside"), 2);
        assert_eq!(Fuzziness::Edits(2).as_distance("a"), 2);
    }

    #[test]
    fn rules_parse_with_their_defaults_and_failures() {
        let rule = |v: Value| {
            let (k, v) = v.as_object().unwrap().iter().next().map(|(k, v)| (k.clone(), v.clone())).unwrap();
            parse_rule(&k, &v).map_err(|e| e.reason)
        };
        assert_eq!(
            rule(serde_json::json!({"match": {"query": "a b"}})),
            Ok(Rule::Match { query: "a b".into(), max_gaps: -1, ordered: false, analyzer: None, filter: None, use_field: None })
        );
        assert_eq!(rule(serde_json::json!({"match": {"ordered": true}})).unwrap_err(), "Required [query]");
        assert_eq!(
            rule(serde_json::json!({"nope": {}})).unwrap_err(),
            "Unknown interval type [nope], expecting one of [match, any_of, all_of, prefix, wildcard, regexp, range]"
        );
        assert_eq!(
            rule(serde_json::json!({"range": {"gte": "a", "gt": "b", "lt": "c"}})).unwrap_err(),
            "Either [gte] or [gt], one of them must be provided"
        );
        assert_eq!(rule(serde_json::json!({"range": {"gte": "a"}})).unwrap_err(), "Either [lte] or [lt], one of them must be provided");
        assert_eq!(
            rule(serde_json::json!({"all_of": {"intervals": [{"match": {"query": "a"}, "prefix": {"prefix": "b"}}]}})).unwrap_err(),
            "Expected [END_OBJECT] but got [FIELD_NAME]"
        );
        assert_eq!(
            rule(serde_json::json!({"match": {"query": "a", "filter": {"Containing": {"match": {"query": "b"}}}}})),
            Ok(Rule::Match {
                query: "a".into(),
                max_gaps: -1,
                ordered: false,
                analyzer: None,
                filter: Some(Box::new(Filter {
                    kind: "containing".into(),
                    rule: Rule::Match { query: "b".into(), max_gaps: -1, ordered: false, analyzer: None, filter: None, use_field: None },
                })),
                use_field: None,
            })
        );
        assert_eq!(
            rule(serde_json::json!({"match": {"query": "a", "filter": {"containing": {}}}})).unwrap_err(),
            "Expected [FIELD_NAME] but got [END_OBJECT]"
        );
        assert_eq!(
            rule(serde_json::json!({"match": {"query": "a", "filter": {"script": {"source": "true"}}}})).unwrap_err(),
            "[intervals] a [script] filter is not supported yet"
        );
    }
}
