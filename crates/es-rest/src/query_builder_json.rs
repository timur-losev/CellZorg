// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/query/AbstractQueryBuilder.java
//     (toXContent, toString, checkNegativeBoost, printBoostAndQueryName,
//     boostAndQueryNameToXContent)
//   server/src/main/java/org/elasticsearch/index/query/{BaseTermQueryBuilder,
//   TermQueryBuilder,TermsQueryBuilder,MatchQueryBuilder,MatchPhraseQueryBuilder,
//   MatchPhrasePrefixQueryBuilder,MatchBoolPrefixQueryBuilder,MultiMatchQueryBuilder,FuzzyQueryBuilder,
//   CombinedFieldsQueryBuilder, SimpleQueryStringBuilder and QueryStringQueryBuilder (printed by
//   combined_fields.rs, simple_query_string.rs and query_string.rs),
//   RangeQueryBuilder,ExistsQueryBuilder,MatchAllQueryBuilder,MatchNoneQueryBuilder,
//   IdsQueryBuilder,BoolQueryBuilder,NestedQueryBuilder,ConstantScoreQueryBuilder,
//   DisMaxQueryBuilder,PrefixQueryBuilder,WildcardQueryBuilder,RegexpQueryBuilder}.java
//   (doXContent; fromXContent: what each builder holds when its boost is set)
//   libs/core/src/main/java/org/elasticsearch/core/Strings.java and
//   server/src/main/java/org/elasticsearch/common/Strings.java (toString(ToXContent, pretty, human))
//
// A query builder as AbstractQueryBuilder.toString prints it: its
// toXContent, pretty-printed, without the line feed a REST response ends
// with. ES prints it in the message of a negative boost, which the boost
// setter checks as fromXContent sets it: the builder shows what it holds
// at that moment (the boost still the default, the fields a parser sets
// after the boost missing, an ObjectParser's fields only up to `boost` in
// document order). Rendered from the request's JSON for the queries the
// translator serves, in the subsets it serves; None for anything else.

use core_codec_lucene::java_hash::JavaHashSet;
use serde_json::{Map, Value};

use crate::json::{java_float, string, value as json_value};
use crate::multi_term::MultiTerm;

/// What the builder holds: all it parsed (an inner query), or what it
/// holds when its own boost is set.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stage {
    Built,
    AtBoost,
}

/// The message of the IllegalArgumentException AbstractQueryBuilder
/// .checkNegativeBoost throws as the `name` query's boost is set; None when
/// the builder cannot be printed here.
pub(crate) fn negative_boost_message(name: &str, body: &Value) -> Option<String> {
    let json = render(name, body, Stage::AtBoost)?;
    Some(boost_message(&json))
}

/// checkNegativeBoost's message, of the builder printed as `json`.
pub(crate) fn boost_message(json: &str) -> String {
    let pretty = crate::json::pretty(json);
    format!(
        "negative [boost] are not allowed in [{}], use a value between 0 and 1 to deboost",
        pretty.strip_suffix('\n').unwrap_or(&pretty)
    )
}

/// The message of the negative field boost MultiMatchQueryBuilder.fields
/// checks: the builder then holds its value alone.
pub(crate) fn multi_match_unset_message(value: &Value) -> Option<String> {
    Some(boost_message(&format!("{{\"multi_match\":{{\"query\":{},\"fields\":[]}}}}", scalar(value)?)))
}

/// A query given as `{"name": body}`, as its builder prints it once parsed.
pub(crate) fn render_query(q: &Value) -> Option<String> {
    let o = q.as_object()?;
    if o.len() != 1 {
        return None;
    }
    let (name, body) = o.iter().next()?;
    render(name, body, Stage::Built)
}

/// AbstractQueryBuilder.toXContent: `{"name": doXContent}`, compact.
fn render(name: &str, body: &Value, stage: Stage) -> Option<String> {
    let inner = match name {
        "term" => term(body, stage)?,
        "terms" => terms(body, stage)?,
        "match" => match_query(body, stage)?,
        "match_phrase" => match_phrase(body, stage)?,
        "match_phrase_prefix" => match_phrase_prefix(body, stage)?,
        "match_bool_prefix" => match_bool_prefix(body, stage)?,
        "multi_match" => multi_match(body, stage)?,
        // its builder checks its own boost; printed here as an inner query
        "combined_fields" if stage == Stage::Built => crate::combined_fields::printed_body(body)?,
        "simple_query_string" if stage == Stage::Built => crate::simple_query_string::printed_body(body)?,
        "query_string" if stage == Stage::Built => crate::query_string::printed_body(body)?,
        "fuzzy" => fuzzy(body, stage)?,
        "range" => range(body, stage)?,
        "exists" => exists(body, stage)?,
        "match_all" => standard_only(body, stage)?,
        "match_none" => match_none(body, stage)?,
        "ids" => ids(body, stage)?,
        "bool" => bool_query(body, stage)?,
        "nested" => nested(body, stage)?,
        "constant_score" => constant_score(body, stage)?,
        "dis_max" => dis_max(body, stage)?,
        "boosting" => boosting(body, stage)?,
        "wrapper" => wrapper(body)?,
        "prefix" => multi_term(MultiTerm::Prefix, body, stage)?,
        "wildcard" => multi_term(MultiTerm::Wildcard, body, stage)?,
        "regexp" => multi_term(MultiTerm::Regexp, body, stage)?,
        _ => return None,
    };
    Some(format!("{{{}:{inner}}}", string(name)))
}

/// Members written in order.
struct Obj(Vec<String>);

impl Obj {
    fn new() -> Self {
        Obj(Vec::new())
    }
    fn field(&mut self, k: &str, v: String) -> &mut Self {
        self.0.push(format!("{}:{v}", string(k)));
        self
    }
    fn done(&self) -> String {
        format!("{{{}}}", self.0.join(","))
    }
}

/// The boost a query parsed (parser.floatValue()); 1.0 when absent.
fn parsed_boost(v: Option<&Value>) -> Option<f32> {
    match v {
        None => Some(1.0),
        Some(Value::Number(n)) => Some(match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => i as f32,
            (_, Some(u)) => u as f32,
            _ => n.as_f64()? as f32,
        }),
        Some(Value::String(s)) => es_data::java_fmt::java_parse_float(s).ok(),
        Some(_) => None,
    }
}

/// The `_name` text (parser.text()).
fn name_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(json_value(v).trim_matches('"').to_string()),
        _ => None,
    }
}

/// printBoostAndQueryName: always the boost, then the name if any. At
/// the boost the builder holds the default, and the name when the parser
/// set it before (`name_first`).
fn print_boost_and_name(out: &mut Obj, o: &Map<String, Value>, stage: Stage, name_first: bool) -> Option<()> {
    let boost = if stage == Stage::Built { parsed_boost(o.get("boost"))? } else { 1.0 };
    out.field("boost", java_float(boost));
    if stage == Stage::Built || name_first {
        if let Some(n) = o.get("_name") {
            out.field("_name", string(&name_text(n)?));
        }
    }
    Some(())
}

/// boostAndQueryNameToXContent: the boost unless it is the default, then
/// the name if any.
fn boost_and_name(out: &mut Obj, o: &Map<String, Value>, stage: Stage, name_first: bool) -> Option<()> {
    if stage == Stage::Built {
        let boost = parsed_boost(o.get("boost"))?;
        if boost != 1.0 {
            out.field("boost", java_float(boost));
        }
    }
    if stage == Stage::Built || name_first {
        if let Some(n) = o.get("_name") {
            out.field("_name", string(&name_text(n)?));
        }
    }
    Some(())
}

/// A value the builder keeps as parsed and prints back: a string (a
/// BytesRef converted back), a number, a boolean.
fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(json_value(v)),
        _ => None,
    }
}

/// `{"field": {...}}` or the short form `{"field": value}` of a field query.
fn field_query(body: &Value, value_key: &str) -> Option<(String, Map<String, Value>)> {
    let o = body.as_object()?;
    if o.len() != 1 {
        return None;
    }
    let (field, spec) = o.iter().next()?;
    let opts = match spec {
        Value::Object(m) => m.clone(),
        other => {
            let mut m = Map::new();
            m.insert(value_key.to_string(), other.clone());
            m
        }
    };
    Some((field.clone(), opts))
}

/// BaseTermQueryBuilder.doXContent: the value (given as `value` or `term`,
/// the last one winning); the name and case_insensitive are set after the
/// boost (a built query with case_insensitive is not printed here).
fn term(body: &Value, stage: Stage) -> Option<String> {
    let (field, o) = field_query(body, "value")?;
    if stage == Stage::Built && o.contains_key("case_insensitive") {
        return None;
    }
    let mut f = Obj::new();
    let value = o.iter().filter(|(k, _)| *k == "value" || *k == "term").last()?.1;
    f.field("value", scalar(value)?);
    boost_and_name(&mut f, &o, stage, false)?;
    Some(Obj::new().field(&field, f.done()).done())
}

/// PrefixQueryBuilder, WildcardQueryBuilder and RegexpQueryBuilder
/// .doXContent: the rewrite, the flags and max_determinized_states are set
/// before the boost, case_insensitive and the name after it; the boost is
/// always printed (printBoostAndQueryName).
fn multi_term(kind: MultiTerm, body: &Value, stage: Stage) -> Option<String> {
    let p = crate::multi_term::parse_options(kind, body).ok()?;
    let built = stage == Stage::Built;
    let mut f = Obj::new();
    let value_key = if kind == MultiTerm::Wildcard { "wildcard" } else { "value" };
    f.field(value_key, string(&p.value));
    if kind == MultiTerm::Regexp {
        f.field("flags_value", p.flags.to_string());
        if built && p.case_insensitive {
            f.field("case_insensitive", "true".into());
        }
        f.field("max_determinized_states", p.max_determinized_states.to_string());
        if let Some(r) = &p.rewrite {
            f.field("rewrite", string(r));
        }
    } else {
        if let Some(r) = &p.rewrite {
            f.field("rewrite", string(r));
        }
        if built && p.case_insensitive {
            f.field("case_insensitive", "true".into());
        }
    }
    f.field("boost", java_float(if built { p.boost } else { 1.0 }));
    if let (true, Some(n)) = (built, &p.name) {
        f.field("_name", string(n));
    }
    Some(Obj::new().field(&p.field, f.done()).done())
}

/// TermsQueryBuilder.doXContent (values only, no lookup); boost then name.
fn terms(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let mut out = Obj::new();
    let mut values = None;
    for (k, v) in o {
        if k != "boost" && k != "_name" {
            let items = v.as_array()?.iter().map(scalar).collect::<Option<Vec<_>>>()?;
            values = Some((k.clone(), format!("[{}]", items.join(","))));
        }
    }
    let (field, values) = values?;
    out.field(&field, values);
    print_boost_and_name(&mut out, o, stage, false)?;
    Some(out.done())
}

/// An option the builder keeps as text (parser.text(), textOrNull()).
fn option_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(json_value(v)),
        _ => None,
    }
}

/// An int option (parser.intValue()).
fn option_int(q: &str, key: &str, v: &Value) -> Option<i32> {
    crate::multi_term::int_value(q, key, v).ok()
}

/// A boolean option (parser.booleanValue()).
fn option_bool(q: &str, key: &str, v: &Value) -> Option<bool> {
    crate::multi_term::boolean_value(q, key, v).ok()
}

/// The fuzziness as Fuzziness.toXContent prints it.
fn option_fuzziness(q: &str, v: &Value) -> Option<String> {
    Some(string(&crate::fuzziness::Fuzziness::parse(q, v).ok()?.as_string()))
}

/// Operator.toString of the operator given: Some("AND") when it is not
/// the default.
fn option_and(v: Option<&Value>) -> Option<Option<String>> {
    match v {
        None => Some(None),
        Some(v) => {
            let op = crate::dsl::operator_from_string(v).ok()?;
            Some((op == "and").then(|| string("AND")))
        }
    }
}

/// The zero_terms_query given: Some("ALL") when it is not the default.
fn option_all(v: Option<&Value>) -> Option<Option<String>> {
    match v {
        None => Some(None),
        Some(v) => {
            let t = option_text(v)?;
            if t.eq_ignore_ascii_case("all") {
                Some(Some(string("ALL")))
            } else if t.eq_ignore_ascii_case("none") {
                Some(None)
            } else {
                None
            }
        }
    }
}

/// MatchQueryBuilder.doXContent: every option but the boost and the name
/// is set before the boost, the name too.
fn match_query(body: &Value, stage: Stage) -> Option<String> {
    const Q: &str = "match";
    let (field, o) = field_query(body, "query")?;
    let mut f = Obj::new();
    f.field("query", scalar(o.get("query")?)?);
    if let Some(op) = option_and(o.get("operator"))? {
        f.field("operator", op);
    }
    if let Some(a) = o.get("analyzer") {
        f.field("analyzer", string(&option_text(a)?));
    }
    if let Some(v) = o.get("fuzziness") {
        f.field("fuzziness", option_fuzziness(Q, v)?);
    }
    if let Some(v) = o.get("prefix_length") {
        let n = option_int(Q, "prefix_length", v)?;
        if n != 0 {
            f.field("prefix_length", n.to_string());
        }
    }
    if let Some(v) = o.get("max_expansions") {
        let n = option_int(Q, "max_expansions", v)?;
        if n != 50 {
            f.field("max_expansions", n.to_string());
        }
    }
    for key in ["minimum_should_match", "fuzzy_rewrite"] {
        if let Some(v) = o.get(key).filter(|v| !v.is_null()) {
            f.field(key, string(&option_text(v)?));
        }
    }
    if let Some(v) = o.get("fuzzy_transpositions") {
        if !option_bool(Q, "fuzzy_transpositions", v)? {
            f.field("fuzzy_transpositions", "false".into());
        }
    }
    if let Some(v) = o.get("lenient") {
        if option_bool(Q, "lenient", v)? {
            f.field("lenient", "true".into());
        }
    }
    if let Some(all) = option_all(o.get("zero_terms_query"))? {
        f.field("zero_terms_query", all);
    }
    if let Some(v) = o.get("auto_generate_synonyms_phrase_query") {
        if !option_bool(Q, "auto_generate_synonyms_phrase_query", v)? {
            f.field("auto_generate_synonyms_phrase_query", "false".into());
        }
    }
    boost_and_name(&mut f, &o, stage, true)?;
    Some(Obj::new().field(&field, f.done()).done())
}

/// MatchPhraseQueryBuilder.doXContent: the analyzer, slop, zero terms
/// query and name are set before the boost.
/// MatchPhrasePrefixQueryBuilder.doXContent: zeroTermsQuery is set after
/// the boost.
fn match_phrase_prefix(body: &Value, stage: Stage) -> Option<String> {
    let (field, o) = field_query(body, "query")?;
    let mut f = Obj::new();
    f.field("query", scalar(o.get("query")?)?);
    if let Some(a) = o.get("analyzer") {
        f.field("analyzer", string(&option_text(a)?));
    }
    if let Some(v) = o.get("slop") {
        let n = option_int("match_phrase_prefix", "slop", v)?;
        if n != 0 {
            f.field("slop", n.to_string());
        }
    }
    if let Some(v) = o.get("max_expansions") {
        let n = option_int("match_phrase_prefix", "max_expansions", v)?;
        if n != 50 {
            f.field("max_expansions", n.to_string());
        }
    }
    if stage == Stage::Built {
        if let Some(all) = option_all(o.get("zero_terms_query"))? {
            f.field("zero_terms_query", all);
        }
    }
    boost_and_name(&mut f, &o, stage, true)?;
    Some(Obj::new().field(&field, f.done()).done())
}

/// MultiMatchQueryBuilder.doXContent: the fields (a TreeMap) as
/// `name^boost`, then the options; the name, the fuzzy transpositions,
/// lenient and the fuzziness are set after the boost.
fn multi_match(body: &Value, stage: Stage) -> Option<String> {
    const Q: &str = "multi_match";
    let built = stage == Stage::Built;
    let o = body.as_object()?;
    let mut f = Obj::new();
    f.field("query", scalar(o.get("query")?)?);
    let fields: Vec<String> = crate::multi_match::printed_fields(o)?
        .iter()
        .map(|(name, boost)| string(&format!("{name}^{}", java_float(*boost))))
        .collect();
    f.field("fields", format!("[{}]", fields.join(",")));
    if let Some(v) = o.get("type") {
        let t = crate::multi_match::MultiMatchType::parse(&option_text(v)?).ok()?;
        if t != crate::multi_match::MultiMatchType::BestFields {
            f.field("type", string(t.preferred_name()));
        }
    }
    if let Some(op) = option_and(o.get("operator"))? {
        f.field("operator", op);
    }
    if let Some(a) = o.get("analyzer") {
        f.field("analyzer", string(&option_text(a)?));
    }
    if let Some(v) = o.get("slop") {
        let n = option_int(Q, "slop", v)?;
        if n != 0 {
            f.field("slop", n.to_string());
        }
    }
    if let (true, Some(v)) = (built, o.get("fuzziness")) {
        f.field("fuzziness", option_fuzziness(Q, v)?);
    }
    if let Some(v) = o.get("prefix_length") {
        let n = option_int(Q, "prefix_length", v)?;
        if n != 0 {
            f.field("prefix_length", n.to_string());
        }
    }
    if let Some(v) = o.get("max_expansions") {
        let n = option_int(Q, "max_expansions", v)?;
        if n != 50 {
            f.field("max_expansions", n.to_string());
        }
    }
    for key in ["minimum_should_match", "fuzzy_rewrite"] {
        if let Some(v) = o.get(key).filter(|v| !v.is_null()) {
            f.field(key, string(&option_text(v)?));
        }
    }
    if let Some(v) = o.get("tie_breaker") {
        f.field("tie_breaker", java_float(crate::dsl::boost_value(Q, v).ok()?));
    }
    if let (true, Some(v)) = (built, o.get("lenient")) {
        f.field("lenient", option_bool(Q, "lenient", v)?.to_string());
    }
    if let Some(all) = option_all(o.get("zero_terms_query"))? {
        f.field("zero_terms_query", all);
    }
    if let Some(v) = o.get("auto_generate_synonyms_phrase_query") {
        if !option_bool(Q, "auto_generate_synonyms_phrase_query", v)? {
            f.field("auto_generate_synonyms_phrase_query", "false".into());
        }
    }
    if let (true, Some(v)) = (built, o.get("fuzzy_transpositions")) {
        if !option_bool(Q, "fuzzy_transpositions", v)? {
            f.field("fuzzy_transpositions", "false".into());
        }
    }
    boost_and_name(&mut f, o, stage, false)?;
    Some(f.done())
}

fn match_phrase(body: &Value, stage: Stage) -> Option<String> {
    let (field, o) = field_query(body, "query")?;
    let mut f = Obj::new();
    f.field("query", scalar(o.get("query")?)?);
    if let Some(a) = o.get("analyzer") {
        f.field("analyzer", string(&option_text(a)?));
    }
    if let Some(v) = o.get("slop") {
        let n = option_int("match_phrase", "slop", v)?;
        if n != 0 {
            f.field("slop", n.to_string());
        }
    }
    if let Some(all) = option_all(o.get("zero_terms_query"))? {
        f.field("zero_terms_query", all);
    }
    boost_and_name(&mut f, &o, stage, true)?;
    Some(Obj::new().field(&field, f.done()).done())
}

/// MatchBoolPrefixQueryBuilder.doXContent: the analyzer, operator and
/// minimum should match are set before the boost; the name and the fuzzy
/// options after it.
fn match_bool_prefix(body: &Value, stage: Stage) -> Option<String> {
    const Q: &str = "match_bool_prefix";
    let built = stage == Stage::Built;
    let (field, o) = field_query(body, "query")?;
    let mut f = Obj::new();
    f.field("query", scalar(o.get("query")?)?);
    if let Some(a) = o.get("analyzer") {
        f.field("analyzer", string(&option_text(a)?));
    }
    if let Some(op) = option_and(o.get("operator"))? {
        f.field("operator", op);
    }
    if let Some(v) = o.get("minimum_should_match").filter(|v| !v.is_null()) {
        f.field("minimum_should_match", string(&option_text(v)?));
    }
    if built {
        if let Some(v) = o.get("fuzziness") {
            f.field("fuzziness", option_fuzziness(Q, v)?);
        }
        if let Some(v) = o.get("prefix_length") {
            let n = option_int(Q, "prefix_length", v)?;
            if n != 0 {
                f.field("prefix_length", n.to_string());
            }
        }
        if let Some(v) = o.get("max_expansions") {
            let n = option_int(Q, "max_expansions", v)?;
            if n != 50 {
                f.field("max_expansions", n.to_string());
            }
        }
        if let Some(v) = o.get("fuzzy_transpositions") {
            if !option_bool(Q, "fuzzy_transpositions", v)? {
                f.field("fuzzy_transpositions", "false".into());
            }
        }
        if let Some(v) = o.get("fuzzy_rewrite").filter(|v| !v.is_null()) {
            f.field("fuzzy_rewrite", string(&option_text(v)?));
        }
    }
    boost_and_name(&mut f, &o, stage, false)?;
    Some(Obj::new().field(&field, f.done()).done())
}

/// FuzzyQueryBuilder.doXContent: the value (given as `term` or `value`,
/// the last one winning), the fuzzy options always, the rewrite when
/// given; the name is set after the boost, which is always printed.
fn fuzzy(body: &Value, stage: Stage) -> Option<String> {
    const Q: &str = "fuzzy";
    let (field, o) = field_query(body, "value")?;
    let mut f = Obj::new();
    let value = o.iter().filter(|(k, _)| *k == "value" || *k == "term").last()?.1;
    f.field("value", scalar(value)?);
    let fuzziness = match o.get("fuzziness") {
        Some(v) => option_fuzziness(Q, v)?,
        None => string("AUTO"),
    };
    f.field("fuzziness", fuzziness);
    let prefix_length = o.get("prefix_length").map_or(Some(0), |v| option_int(Q, "prefix_length", v))?;
    f.field("prefix_length", prefix_length.to_string());
    let max_expansions = o.get("max_expansions").map_or(Some(50), |v| option_int(Q, "max_expansions", v))?;
    f.field("max_expansions", max_expansions.to_string());
    let transpositions = o.get("transpositions").map_or(Some(true), |v| option_bool(Q, "transpositions", v))?;
    f.field("transpositions", transpositions.to_string());
    if let Some(v) = o.get("rewrite").filter(|v| !v.is_null()) {
        f.field("rewrite", string(&option_text(v)?));
    }
    print_boost_and_name(&mut f, &o, stage, false)?;
    Some(Obj::new().field(&field, f.done()).done())
}

/// RangeQueryBuilder.doXContent (gt, gte, lt, lte and format served): the
/// last lower and upper bound given win; the boost is set before the
/// name and the format.
fn range(body: &Value, stage: Stage) -> Option<String> {
    let (field, o) = field_query(body, "")?;
    let (mut from, mut to) = (None, None);
    for (k, v) in &o {
        match k.as_str() {
            "gt" | "gte" => from = Some((k.as_str(), v)),
            "lt" | "lte" => to = Some((k.as_str(), v)),
            _ => {}
        }
    }
    let mut f = Obj::new();
    for (key, v) in from.into_iter().chain(to) {
        if !v.is_null() {
            f.field(key, scalar(v)?);
        }
    }
    if stage == Stage::Built {
        // timeZone.getId() of the parsed zone (a normalized offset id,
        // "UTC+01:00", or the region id)
        if let Some(v) = o.get("time_zone") {
            let text = name_text(v)?;
            let id = match es_data::java_time::zone_id_of(&text) {
                Ok(Some(zone)) => zone.id(),
                _ => es_data::java_time::TimeZone::of(&text)?.region_id()?.to_string(),
            };
            f.field("time_zone", string(&id));
        }
        if let Some(Value::String(format)) = o.get("format") {
            if !format.trim().is_empty() {
                f.field("format", string(format));
            }
        }
        // ShapeRelation.getRelationName (getRelationByName ignores case)
        if let Some(v) = o.get("relation") {
            let relation = name_text(v)?.to_lowercase();
            if !matches!(relation.as_str(), "intersects" | "disjoint" | "within" | "contains") {
                return None;
            }
            f.field("relation", string(&relation));
        }
    }
    print_boost_and_name(&mut f, &o, stage, false)?;
    Some(Obj::new().field(&field, f.done()).done())
}

/// ExistsQueryBuilder.doXContent; the name is set before the boost.
fn exists(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let mut out = Obj::new();
    out.field("field", string(&name_text(o.get("field")?)?));
    print_boost_and_name(&mut out, o, stage, true)?;
    Some(out.done())
}

/// MatchNoneQueryBuilder.doXContent; the boost is set before the name.
fn match_none(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let mut out = Obj::new();
    print_boost_and_name(&mut out, o, stage, false)?;
    Some(out.done())
}

/// The members an ObjectParser has applied when it reaches `boost`.
fn before_boost(o: &Map<String, Value>) -> Map<String, Value> {
    o.iter().take_while(|(k, _)| k.as_str() != "boost").map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// MatchAllQueryBuilder.doXContent (an ObjectParser with the standard
/// fields).
fn standard_only(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let seen = if stage == Stage::AtBoost { before_boost(o) } else { o.clone() };
    let mut out = Obj::new();
    print_boost_and_name(&mut out, &seen, Stage::Built, false)?;
    Some(out.done())
}

/// IdsQueryBuilder.doXContent: the ids of its HashSet in its order (an
/// ObjectParser).
fn ids(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let seen = if stage == Stage::AtBoost { before_boost(o) } else { o.clone() };
    let mut set = JavaHashSet::new();
    if let Some(values) = seen.get("values") {
        for v in values.as_array()? {
            set.insert(&name_text(v)?);
        }
    }
    let mut out = Obj::new();
    out.field("values", format!("[{}]", set.iter().map(string).collect::<Vec<_>>().join(",")));
    print_boost_and_name(&mut out, &seen, Stage::Built, false)?;
    Some(out.done())
}

/// BoolQueryBuilder.doXContent: must, filter, must_not, should (each an
/// array when it holds a clause), the boost, the name (an ObjectParser).
fn bool_query(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let seen = if stage == Stage::AtBoost { before_boost(o) } else { o.clone() };
    let mut out = Obj::new();
    for key in ["must", "filter", "must_not", "should"] {
        let clauses: Vec<&Value> = match seen.get(key) {
            None | Some(Value::Null) => continue,
            Some(Value::Array(a)) => a.iter().collect(),
            Some(v) => vec![v],
        };
        if clauses.is_empty() {
            continue;
        }
        let rendered = clauses.into_iter().map(render_query).collect::<Option<Vec<_>>>()?;
        out.field(key, format!("[{}]", rendered.join(",")));
    }
    if let Some(v) = seen.get("adjust_pure_negative") {
        if !option_bool("bool", "adjust_pure_negative", v)? {
            out.field("adjust_pure_negative", "false".into());
        }
    }
    if let Some(v) = seen.get("minimum_should_match").filter(|v| !v.is_null()) {
        out.field("minimum_should_match", string(&option_text(v)?));
    }
    print_boost_and_name(&mut out, &seen, Stage::Built, false)?;
    Some(out.done())
}

/// NestedQueryBuilder.doXContent (no inner_hits: not served); the name is
/// set before the boost.
fn nested(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let mut out = Obj::new();
    out.field("query", render_query(o.get("query")?)?);
    out.field("path", string(&name_text(o.get("path")?)?));
    let ignore_unmapped = match o.get("ignore_unmapped") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) if s == "true" || s == "false" => s == "true",
        Some(_) => return None,
    };
    out.field("ignore_unmapped", ignore_unmapped.to_string());
    let score_mode = match o.get("score_mode") {
        None => "avg".to_string(),
        Some(v) => match name_text(v)?.as_str() {
            "sum" => "sum".to_string(),
            m @ ("none" | "min" | "max" | "avg") => m.to_string(),
            _ => return None,
        },
    };
    out.field("score_mode", string(&score_mode));
    print_boost_and_name(&mut out, o, stage, true)?;
    // InnerHitBuilder.toXContent: an empty one only
    if stage == Stage::Built {
        match o.get("inner_hits") {
            None => {}
            Some(Value::Object(m)) if m.is_empty() => {
                out.field("inner_hits", "{}".to_string());
            }
            Some(_) => return None,
        }
    }
    Some(out.done())
}

/// ConstantScoreQueryBuilder.doXContent; the boost is set before the name.
fn constant_score(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let mut out = Obj::new();
    out.field("filter", render_query(o.get("filter")?)?);
    print_boost_and_name(&mut out, o, stage, false)?;
    Some(out.done())
}

/// BoostingQueryBuilder.doXContent: the positive and negative queries, the
/// negative boost (all set before the boost), the boost, the name (set
/// after it).
fn boosting(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let mut out = Obj::new();
    out.field("positive", render_query(o.get("positive")?)?);
    out.field("negative", render_query(o.get("negative")?)?);
    out.field("negative_boost", java_float(parsed_boost(Some(o.get("negative_boost")?))?));
    print_boost_and_name(&mut out, o, stage, false)?;
    Some(out.done())
}

/// WrapperQueryBuilder.doXContent: the source bytes alone, as base64 (no
/// boost, no name).
fn wrapper(body: &Value) -> Option<String> {
    let source = es_data::document::decode_base64_mime(body.get("query")?.as_str()?).ok()?;
    let mut out = Obj::new();
    out.field("query", string(&es_codec::smile::base64_std(&source)));
    Some(out.done())
}

/// DisMaxQueryBuilder.doXContent: the tie breaker, the queries (added after
/// the boost is set), the boost, the name (set before the boost).
fn dis_max(body: &Value, stage: Stage) -> Option<String> {
    let o = body.as_object()?;
    let mut out = Obj::new();
    let tie_breaker = match o.get("tie_breaker") {
        None => 0.0,
        v => parsed_boost(v)?,
    };
    out.field("tie_breaker", java_float(tie_breaker));
    let queries: Vec<String> = if stage == Stage::Built {
        match o.get("queries")? {
            Value::Array(a) => a.iter().map(render_query).collect::<Option<Vec<_>>>()?,
            q => vec![render_query(q)?],
        }
    } else {
        Vec::new()
    };
    out.field("queries", format!("[{}]", queries.join(",")));
    print_boost_and_name(&mut out, o, stage, true)?;
    Some(out.done())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_builder_prints_what_it_holds_when_its_boost_is_set() {
        assert_eq!(
            negative_boost_message("term", &json!({"f": {"value": "x", "boost": -1}})).unwrap(),
            "negative [boost] are not allowed in [{\n  \"term\" : {\n    \"f\" : {\n      \"value\" : \"x\"\n    }\n  }\n}], use a value between 0 and 1 to deboost"
        );
        // the queries are added after the boost is set
        let m = negative_boost_message("dis_max", &json!({"queries": [{"match_all": {}}], "boost": -2})).unwrap();
        assert!(m.contains("\"tie_breaker\" : 0.0,\n    \"queries\" : [ ],\n    \"boost\" : 1.0"), "{m}");
        // an inner query prints all it parsed
        let m = negative_boost_message(
            "constant_score",
            &json!({"filter": {"term": {"f": {"value": 5, "boost": 2}}}, "boost": -1}),
        )
        .unwrap();
        assert!(m.contains("\"value\" : 5,\n          \"boost\" : 2.0"), "{m}");
        // an ObjectParser has applied what came before `boost`
        let m = negative_boost_message("bool", &json!({"must": {"match_all": {}}, "boost": -1, "should": []})).unwrap();
        assert!(m.contains("\"must\" : [\n      {\n        \"match_all\""), "{m}");
        assert!(!m.contains("should"), "{m}");
    }
}
