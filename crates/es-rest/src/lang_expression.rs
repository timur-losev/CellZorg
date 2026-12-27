// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-expression/src/main/java/org/elasticsearch/script/expression/:
//   ExpressionScriptEngine.java (compile, the contexts it serves, the
//     bindings of each context, getDocValueSource, bindFromParams,
//     convertToScriptException, the bucket aggregation scripts)
//   NumericField.java, DateField.java, DateObject.java, GeoField.java
//     (the members and methods of a field, their errors)
//   FieldDataValueSource.java, EmptyMemberValueSource.java,
//   CountMethodValueSource.java, DateMethodValueSource.java,
//   DateObjectValueSource.java, GeoEmptyValueSource.java,
//   GeoLatitudeValueSource.java, GeoLongitudeValueSource.java
//     (what each reads of a document)
//   ExpressionScoreScript.java, ExpressionAggregationScript.java,
//   ExpressionFieldScript.java, ExpressionNumberSortScript.java,
//   ExpressionTermSetQueryScript.java (each context's instance)
// and, under server/src/main/java/org/elasticsearch/: search/MultiValueMode.java
// (MIN, MAX, SUM, AVG, MEDIAN over a document's sorted doubles),
// script/ScriptCache.java (compile: the GeneralScriptException around an
// engine's failure that is not a ScriptException, naming the script).
//
// An expression script compiles with Lucene's JavaScript compiler
// (core_codec_lucene::expressions), then binds each of its variables:
// `_score`, `_value`, a numeric param, or a doc value of a field. JVM
// artifact: Lucene's DoubleValuesSource per variable, advanced document
// by document, becomes a column of the segment's values read once.

use std::cell::OnceCell;
use core_codec_lucene::expressions::{self, CompileError, Expression, VariablePart};
use core_codec_lucene::reader::SegmentHandle;
use es_index::errors::EsException;
use serde_json::Value;

use crate::dsl::FieldKind;
use es_data::mapping::runtime::RuntimeType;
use crate::function_score::NumericData;
use crate::script_score::ScriptContext;

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// ExpressionScriptEngine.NAME
pub(crate) const LANG: &str = "expression";

/// The name a script context goes by (ScriptContext.name)
fn context_name(context: ScriptContext) -> &'static str {
    match context {
        ScriptContext::Score => "score",
        ScriptContext::Field => "field",
        ScriptContext::Filter => "filter",
        ScriptContext::NumberSort => "number_sort",
        ScriptContext::StringSort => "string_sort",
        ScriptContext::BytesRefSort => "bytesref_sort",
        ScriptContext::TermsSet => "terms_set",
        // AbstractFieldScript.newContext: the type's name and "_field"
        ScriptContext::Runtime(ty) => match ty {
            RuntimeType::Boolean => "boolean_field",
            RuntimeType::Date => "date_field",
            RuntimeType::Double => "double_field",
            RuntimeType::GeoPoint => "geo_point_field",
            RuntimeType::Ip => "ip_field",
            RuntimeType::Keyword => "keyword_field",
            RuntimeType::Long => "long_field",
            RuntimeType::Composite => "composite_field",
            RuntimeType::Lookup => "lookup_field",
        },
        ScriptContext::AggsMap => "aggs_map",
        ScriptContext::Aggs => "aggs",
    }
}

/// convertToScriptException: the ScriptException of a compile or link
/// error, its stack the portion and a pointer under the error's offset
/// (none but for a ParseException)
fn script_exception(message: &str, source: &str, portion: &str, cause: EsException, offset: Option<usize>) -> EsException {
    let mut out = EsException::new("script_exception", message, 400);
    let json = |s: &str| Value::String(s.to_string()).to_string();
    let pointer = format!("{}^---- HERE", " ".repeat(offset.unwrap_or(0)));
    out.own_xcontent = Some(format!(
        "\"script_stack\":[{},{}],\"script\":{},\"lang\":{}",
        json(portion),
        json(&pointer),
        json(source),
        json(LANG)
    ));
    out.caused_by = Some(Box::new(cause));
    out
}

/// java.text.ParseException, as ElasticsearchException renders a
/// foreign exception
fn parse_exception(message: impl Into<String>) -> EsException {
    EsException::java("parse_exception", message)
}

fn illegal_argument(message: impl Into<String>) -> EsException {
    EsException::illegal_argument(message)
}

/// ExpressionScriptEngine.compile: the expression, or the compile error;
/// then a context the engine does not serve is refused. `label` names
/// the script as ScriptCache does (`inline script [source]`, `stored
/// script [id]`) where it wraps a failure that is not a ScriptException.
pub(crate) fn compile(source: &str, context: ScriptContext, label: &str) -> Result<Expression, EsException> {
    let expr = compile_source(source, label)?;
    let served = matches!(
        context,
        ScriptContext::Score
            | ScriptContext::Filter
            | ScriptContext::TermsSet
            | ScriptContext::Aggs
            | ScriptContext::NumberSort
            | ScriptContext::Field
    );
    if !served {
        return Err(general(
            label,
            illegal_argument(format!("expression engine does not know how to handle script context [{}]", context_name(context))),
        ));
    }
    Ok(expr)
}

/// JavascriptCompiler.compile, its ParseException the compile error (the
/// bucket_aggregation and aggregation_selector contexts, served both)
pub(crate) fn compile_source(source: &str, label: &str) -> Result<Expression, EsException> {
    match expressions::compile(source) {
        Ok(e) => Ok(e),
        Err(CompileError::Parse { message, offset, cause }) => {
            let mut parse = parse_exception(message);
            // the ANTLR exception the ParseException was initialized with
            parse.caused_by = cause.map(|c| {
                let mut e = EsException::java(c, "");
                e.null_reason = true;
                Box::new(e)
            });
            Err(script_exception("compile error", source, source, parse, Some(offset)))
        }
        // Long.parseLong's failure is not a ParseException: the engine
        // throws it as it is
        Err(CompileError::NumberFormat(message)) => Err(general(label, EsException::java("number_format_exception", message))),
    }
}

/// ExpressionScriptEngine.compile in a context it does not serve, named:
/// the compile error, else the refusal of the context
pub(crate) fn refuse_context(source: &str, label: &str, context: &str) -> EsException {
    match compile_source(source, label) {
        Err(e) => e,
        Ok(_) => general(label, illegal_argument(format!("expression engine does not know how to handle script context [{context}]"))),
    }
}

/// A script as ScriptCache names it in a compile failure: its type, then
/// its source (inline) or id (stored)
pub(crate) fn script_label(script: &crate::script::Script) -> String {
    let ty = match script.script_type {
        crate::script::ScriptType::Inline => "inline",
        crate::script::ScriptType::Stored => "stored",
    };
    format!("{ty} script [{}]", script.id_or_code)
}

/// ScriptCache.compile: an engine's failure that is not a ScriptException
fn general(label: &str, cause: EsException) -> EsException {
    EsException::new("general_script_exception", format!("Failed to compile {label} using lang [{LANG}]"), 400).with_cause(cause)
}

/// MultiValueMode over a document's sorted doubles
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Min,
    Max,
    Sum,
    Avg,
    Median,
}

/// A Calendar field (DateMethodValueSource)
#[derive(Debug, Clone, Copy, PartialEq)]
enum CalendarField {
    Year,
    Month,
    DayOfMonth,
    HourOfDay,
    Minute,
    Second,
}

/// What DateObjectValueSource reads of a ZonedDateTime in UTC
#[derive(Debug, Clone, Copy, PartialEq)]
enum DateObjectField {
    CenturyOfEra,
    DayOfMonth,
    DayOfWeek,
    DayOfYear,
    Era,
    HourOfDay,
    MillisOfDay,
    MillisOfSecond,
    MinuteOfDay,
    MinuteOfHour,
    MonthOfYear,
    SecondOfDay,
    SecondOfMinute,
    WeekOfWeekyear,
    Weekyear,
    Year,
    YearOfCentury,
    YearOfEra,
}

/// What a variable reads of a numeric (or date) field's values
#[derive(Debug, Clone, Copy, PartialEq)]
enum NumericRead {
    /// FieldDataValueSource
    Mode(Mode),
    /// EmptyMemberValueSource: 1 without a value, else 0
    Empty,
    /// CountMethodValueSource
    Count,
    Calendar(CalendarField),
    Object(DateObjectField),
}

/// What a variable reads of a geo_point field: of its first point
#[derive(Debug, Clone, Copy, PartialEq)]
enum GeoRead {
    /// GeoEmptyValueSource: 1 when the document has a point (0 when it
    /// has none, as every unpositioned value reads)
    Empty,
    Lat,
    Lon,
}

/// A variable's binding
#[derive(Debug, Clone, PartialEq)]
enum Binding {
    /// DoubleValuesSource.constant: a param, or `_value` outside the
    /// aggregation context
    Constant(f64),
    /// DoubleValuesSource.SCORES
    Score,
    /// the aggregation context's ReplaceableConstDoubleValueSource
    Value,
    Numeric { field: String, data: NumericData, read: NumericRead },
    Geo { field: String, read: GeoRead },
}

/// An expression bound for a context: each variable's binding
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bound {
    expr: Expression,
    bindings: Vec<Binding>,
}

impl Bound {
    pub(crate) fn source(&self) -> &str {
        &self.expr.source
    }

    /// needs_score: a variable is `_score`
    pub(crate) fn needs_score(&self) -> bool {
        self.bindings.contains(&Binding::Score)
    }

    /// The instance for a segment
    pub(crate) fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> LeafExpr<'a> {
        LeafExpr { bound: self, seg, columns: OnceCell::new() }
    }
}

/// bindFromParams: a param that is a Number, as a double
fn bind_param(params: &serde_json::Map<String, Value>, variable: &str) -> Option<Result<Binding, EsException>> {
    let value = params.get(variable)?;
    Some(match value.as_f64() {
        Some(d) if value.is_number() => Ok(Binding::Constant(d)),
        _ => Err(parse_exception(format!("Parameter [{variable}] must be a numeric type"))),
    })
}

/// The bindings of a compiled expression in a context (newScoreScript,
/// newAggregationScript, newSortScript, newFieldScript,
/// newTermsSetQueryScript, newFilterScript): a failure is the link error
/// of the variable
pub(crate) fn bind(
    expr: Expression,
    context: ScriptContext,
    params: &serde_json::Map<String, Value>,
    map: &crate::dsl::FieldMap,
) -> Result<Bound, EsException> {
    let mut bindings = Vec::with_capacity(expr.variables.len());
    // the score, sort and aggregation scripts read `_score` (and the
    // score and aggregation ones `_value`) before the params
    let scores = matches!(context, ScriptContext::Score | ScriptContext::Filter | ScriptContext::Aggs | ScriptContext::NumberSort);
    let values = matches!(context, ScriptContext::Score | ScriptContext::Filter | ScriptContext::Aggs);
    for variable in &expr.variables {
        let binding = if scores && variable == "_score" {
            Ok(Binding::Score)
        } else if values && variable == "_value" {
            Ok(if context == ScriptContext::Aggs { Binding::Value } else { Binding::Constant(0.0) })
        } else if let Some(param) = bind_param(params, variable) {
            param
        } else {
            doc_value_source(variable, map)
        };
        match binding {
            Ok(b) => bindings.push(b),
            Err(cause) => {
                // only a ParseException carries an offset
                let offset = (cause.error_type == "parse_exception").then(|| link_offset(&cause.reason));
                return Err(script_exception("link error", &expr.source, variable, cause, offset));
            }
        }
    }
    Ok(Bound { expr, bindings })
}

/// The error offsets getDocValueSource's ParseExceptions carry
fn link_offset(reason: &str) -> usize {
    if reason.starts_with("Variable 'doc'") {
        3
    } else if reason.starts_with("Field [") {
        5
    } else {
        0
    }
}

/// getDocValueSource: the field a variable names and what it reads of it
fn doc_value_source(variable: &str, map: &crate::dsl::FieldMap) -> Result<Binding, EsException> {
    let parts = expressions::parse_variable(variable);
    let text = |p: &VariablePart| match p {
        VariablePart::Member(t) | VariablePart::StrIndex(t) | VariablePart::Method(t) => t.clone(),
        VariablePart::IntIndex(i) => i.to_string(),
    };
    if text(&parts[0]) != "doc" {
        return Err(parse_exception(format!("Unknown variable [{}]", text(&parts[0]))));
    }
    let Some(VariablePart::StrIndex(field)) = parts.get(1) else {
        return Err(parse_exception("Variable 'doc' must be used with a specific field like: doc['myfield']"));
    };
    // .value is the default for doc['field']
    let mut variable_name = "value".to_string();
    let mut method: Option<String> = None;
    if parts.len() == 3 {
        match &parts[2] {
            VariablePart::Method(m) => method = Some(m.clone()),
            VariablePart::Member(m) => variable_name = m.clone(),
            _ => {
                return Err(illegal_argument(
                    "Only member variables or member methods may be accessed on a field when not accessing the field directly",
                ))
            }
        }
    }
    let mut date_accessor = false;
    if parts.len() > 3 {
        if parts.len() == 4 && matches!(text(&parts[2]).as_str(), "date" | "getDate") {
            match &parts[3] {
                VariablePart::Method(m) => {
                    method = Some(m.clone());
                    date_accessor = true;
                }
                VariablePart::Member(m) => {
                    variable_name = m.clone();
                    date_accessor = true;
                }
                _ => {}
            }
        }
        if !date_accessor {
            return Err(illegal_argument(format!(
                "Variable [{variable}] does not follow an allowed format of either doc['field'] or doc['field'].method()"
            )));
        }
    }
    // lookup.fieldType, then getForField
    let types = crate::dsl::FieldTypes::Mapping(map);
    let name = types.resolve(field);
    let metadata = matches!(name, "_seq_no" | "_version");
    let mapped = types.mapped(name);
    if mapped.is_none() && !metadata {
        return Err(parse_exception(format!("Field [{field}] does not exist in mappings")));
    }
    let (kind, type_name, doc_values) = match mapped {
        Some(m) => (m.kind, m.type_name, m.doc_values),
        None => (FieldKind::Number(crate::number_query::NumberType::Long), "long", true),
    };
    if let FieldKind::Runtime(_) = kind {
        return Err(EsException::not_supported(format!(
            "an expression script reading the runtime field [{field}] is not supported yet"
        )));
    }
    check_fielddata(field, kind, type_name, doc_values, mapped.is_some_and(|m| m.text_fielddata.is_some()), map)?;
    if type_name == "geo_point" {
        let read = match (method.as_deref(), variable_name.as_str()) {
            (None, "empty") | (Some("isEmpty"), _) => GeoRead::Empty,
            (None, "lat") | (Some("getLat"), _) => GeoRead::Lat,
            (None, "lon") | (Some("getLon"), _) => GeoRead::Lon,
            (None, v) => return Err(illegal_argument(format!("Member variable [{v}] does not exist for geo field [{field}]."))),
            (Some(m), _) => return Err(illegal_argument(format!("Member method [{m}] does not exist for geo field [{field}]."))),
        };
        return Ok(Binding::Geo { field: name.to_string(), read });
    }
    let data = if metadata { Some(NumericData::Long) } else { NumericData::of(kind, name) };
    let Some(data) = data else {
        return Err(parse_exception(format!("Field [{field}] must be numeric, date, or geopoint")));
    };
    let date = matches!(kind, FieldKind::Date(..));
    let read = if date && date_accessor {
        date_object(field, method.as_deref(), &variable_name)?
    } else {
        let what = if date { "date" } else { "numeric" };
        match method.as_deref() {
            None => match variable_name.as_str() {
                "value" => NumericRead::Mode(Mode::Min),
                "empty" => NumericRead::Empty,
                "length" => NumericRead::Count,
                v => return Err(illegal_argument(format!("Member variable [{v}] does not exist for {what} field [{field}]."))),
            },
            Some(m) => match m {
                "getValue" | "min" => NumericRead::Mode(Mode::Min),
                "isEmpty" => NumericRead::Empty,
                "size" | "count" => NumericRead::Count,
                "max" => NumericRead::Mode(Mode::Max),
                "avg" => NumericRead::Mode(Mode::Avg),
                "median" => NumericRead::Mode(Mode::Median),
                "sum" => NumericRead::Mode(Mode::Sum),
                "getYear" if date => NumericRead::Calendar(CalendarField::Year),
                "getMonth" if date => NumericRead::Calendar(CalendarField::Month),
                "getDayOfMonth" if date => NumericRead::Calendar(CalendarField::DayOfMonth),
                "getHourOfDay" if date => NumericRead::Calendar(CalendarField::HourOfDay),
                "getMinutes" if date => NumericRead::Calendar(CalendarField::Minute),
                "getSeconds" if date => NumericRead::Calendar(CalendarField::Second),
                m => return Err(illegal_argument(format!("Member method [{m}] does not exist for {what} field [{field}]."))),
            },
        }
    };
    Ok(Binding::Numeric { field: name.to_string(), data, read })
}

/// DateObject.getVariable and getMethod
fn date_object(field: &str, method: Option<&str>, variable: &str) -> Result<NumericRead, EsException> {
    use DateObjectField as F;
    let name = method.map_or(variable.to_string(), |m| match m.strip_prefix("get") {
        // the methods are the variables' getters
        Some(rest) if !rest.is_empty() => {
            let mut chars = rest.chars();
            let first = chars.next().expect("not empty");
            first.to_lowercase().chain(chars).collect()
        }
        _ => String::new(),
    });
    let read = match name.as_str() {
        "centuryOfEra" => F::CenturyOfEra,
        "dayOfMonth" => F::DayOfMonth,
        "dayOfWeek" => F::DayOfWeek,
        "dayOfYear" => F::DayOfYear,
        "era" => F::Era,
        "hourOfDay" => F::HourOfDay,
        "millisOfDay" => F::MillisOfDay,
        "millisOfSecond" => F::MillisOfSecond,
        "minuteOfDay" => F::MinuteOfDay,
        "minuteOfHour" => F::MinuteOfHour,
        "monthOfYear" => F::MonthOfYear,
        "secondOfDay" => F::SecondOfDay,
        "secondOfMinute" => F::SecondOfMinute,
        "weekOfWeekyear" => F::WeekOfWeekyear,
        "weekyear" => F::Weekyear,
        "year" => F::Year,
        "yearOfCentury" => F::YearOfCentury,
        "yearOfEra" => F::YearOfEra,
        _ => {
            return Err(illegal_argument(match method {
                Some(m) => format!("Member method [{m}] does not exist for date object on field [{field}]."),
                None => format!("Member variable [{variable}] does not exist for date object on field [{field}]."),
            }))
        }
    };
    Ok(NumericRead::Object(read))
}

/// getForField(fieldType, SEARCH): the field data builder's refusals of
/// the field types an expression may name
fn check_fielddata(
    field: &str,
    kind: FieldKind,
    type_name: &str,
    doc_values: bool,
    text_fielddata: bool,
    map: &crate::dsl::FieldMap,
) -> Result<(), EsException> {
    match kind {
        FieldKind::Text if doc_values || text_fielddata => Ok(()),
        FieldKind::Text => Err(illegal_argument(format!(
            "Fielddata is disabled on [{field}] in [{}]. Text fields are not optimised for operations that require per-document field data like aggregations and sorting, so these operations are disabled by default. Please use a keyword field instead. Alternatively, set fielddata=true on [{field}] in order to load field data by uninverting the inverted index. Note that this can use significant memory.",
            map.index_name
        ))),
        FieldKind::Keyword | FieldKind::Ip | FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Boolean if !doc_values => {
            Err(illegal_argument(format!(
                "Can't load fielddata on [{field}] because fielddata is unsupported on fields of type [{type_name}]. Use doc values instead."
            )))
        }
        _ if type_name == "geo_point" && !doc_values => Err(illegal_argument(format!(
            "Can't load fielddata on [{field}] because fielddata is unsupported on fields of type [geo_point]. Use doc values instead."
        ))),
        _ => Ok(()),
    }
}

/// A binding's values in a segment
enum Column {
    Constant(f64),
    Score,
    Value,
    Numeric(Vec<Vec<f64>>, NumericRead),
    Geo(Vec<Option<(f64, f64)>>, GeoRead),
}

/// An expression's instance for a segment: its columns read on first use
pub(crate) struct LeafExpr<'a> {
    bound: &'a Bound,
    seg: &'a SegmentHandle,
    columns: OnceCell<Vec<Column>>,
}

impl LeafExpr<'_> {
    fn columns(&self) -> Result<&Vec<Column>, BoxErr> {
        if let Some(c) = self.columns.get() {
            return Ok(c);
        }
        let mut columns = Vec::with_capacity(self.bound.bindings.len());
        for b in &self.bound.bindings {
            columns.push(match b {
                Binding::Constant(c) => Column::Constant(*c),
                Binding::Score => Column::Score,
                Binding::Value => Column::Value,
                Binding::Numeric { field, data, read } => Column::Numeric(data.doubles(self.seg, field)?, *read),
                Binding::Geo { field, read } => {
                    let points = match self.seg.numeric_dv_by_doc(field)? {
                        Some(per_doc) => per_doc.into_iter().map(|v| v.first().map(|e| crate::script_score::decode_geo(*e))).collect(),
                        None => vec![None; self.seg.max_doc as usize],
                    };
                    Column::Geo(points, *read)
                }
            });
        }
        Ok(self.columns.get_or_init(|| columns))
    }

    /// Whether the expression reads the aggregation's `_value`
    pub(crate) fn reads_value(&self) -> bool {
        self.bound.bindings.contains(&Binding::Value)
    }

    /// The expression's value for a document, its score and, in the
    /// aggregation context, the value it is given
    pub(crate) fn evaluate(&self, doc: i32, score: f64, value: f64) -> Result<f64, BoxErr> {
        let d = doc as usize;
        let values: Vec<Option<f64>> = self
            .columns()?
            .iter()
            .map(|c| match c {
                Column::Constant(v) => Some(*v),
                Column::Score => Some(score),
                Column::Value => Some(value),
                Column::Numeric(per_doc, read) => numeric_value(&per_doc[d], *read),
                Column::Geo(points, read) => points[d].map(|(lat, lon)| match read {
                    GeoRead::Empty => 1.0,
                    GeoRead::Lat => lat,
                    GeoRead::Lon => lon,
                }),
            })
            .collect();
        Ok(self.bound.expr.evaluate_positioned(&values))
    }
}

/// MultiValueMode.pick over a document's sorted doubles
fn pick(values: &[f64], mode: Mode) -> f64 {
    match mode {
        Mode::Min => values[0],
        Mode::Max => values[values.len() - 1],
        Mode::Sum => values.iter().sum(),
        Mode::Avg => values.iter().sum::<f64>() / values.len() as f64,
        Mode::Median => {
            let n = values.len();
            if n % 2 == 0 {
                (values[n / 2 - 1] + values[n / 2]) / 2.0
            } else {
                values[n / 2]
            }
        }
    }
}

/// A document's value of a numeric binding: None where its source's
/// advanceExact is false (no value), but for `empty`, which
/// DoubleValues.withDefault positions on every document
fn numeric_value(values: &[f64], read: NumericRead) -> Option<f64> {
    Some(match read {
        NumericRead::Empty => {
            if values.is_empty() {
                1.0
            } else {
                0.0
            }
        }
        _ if values.is_empty() => return None,
        NumericRead::Count => values.len() as f64,
        NumericRead::Mode(mode) => pick(values, mode),
        // the minimum as epoch millis, `(long) doubleValue()`
        NumericRead::Calendar(f) => calendar_field(values[0] as i64, f) as f64,
        NumericRead::Object(f) => date_object_field(values[0] as i64, f) as f64,
    })
}

const MILLIS_PER_DAY: i64 = 86_400_000;

/// days_from_civil: the days since the epoch of a proleptic Gregorian date
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// civil_from_days: the proleptic Gregorian date of a day since the epoch
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The Julian calendar date of a day since the epoch
fn julian_from_days(z: i64) -> (i64, i64, i64) {
    // the Julian day number, then its Julian calendar date
    let c = z + 2_440_588 + 32_082;
    let d = (4 * c + 3).div_euclid(1461);
    let e = c - (1461 * d).div_euclid(4);
    let m = (5 * e + 2).div_euclid(153);
    let day = e - (153 * m + 2).div_euclid(5) + 1;
    let month = m + 3 - 12 * (m / 10);
    let year = d - 4800 + m / 10;
    (year, month, day)
}

/// GregorianCalendar's default cutover: 1582-10-15T00:00:00Z
const GREGORIAN_CUTOVER: i64 = -12_219_292_800_000;

/// Calendar.get in UTC (a GregorianCalendar: Julian dates before the
/// cutover; YEAR is the year of its era, MONTH counts from 0)
fn calendar_field(millis: i64, f: CalendarField) -> i64 {
    let days = millis.div_euclid(MILLIS_PER_DAY);
    let of_day = millis.rem_euclid(MILLIS_PER_DAY);
    let (y, m, d) = if millis < GREGORIAN_CUTOVER { julian_from_days(days) } else { civil_from_days(days) };
    match f {
        CalendarField::Year => {
            if y <= 0 {
                1 - y
            } else {
                y
            }
        }
        CalendarField::Month => m - 1,
        CalendarField::DayOfMonth => d,
        CalendarField::HourOfDay => of_day / 3_600_000,
        CalendarField::Minute => of_day / 60_000 % 60,
        CalendarField::Second => of_day / 1000 % 60,
    }
}

/// ZonedDateTime.ofInstant(Instant.ofEpochMilli(millis), UTC) and the
/// field read of it (the ISO chronology, proleptic; ISO weeks)
fn date_object_field(millis: i64, f: DateObjectField) -> i64 {
    use DateObjectField as F;
    let days = millis.div_euclid(MILLIS_PER_DAY);
    let of_day = millis.rem_euclid(MILLIS_PER_DAY);
    let (y, m, d) = civil_from_days(days);
    let year_of_era = if y >= 1 { y } else { 1 - y };
    // Monday 1 to Sunday 7; the epoch was a Thursday
    let day_of_week = (days + 3).rem_euclid(7) + 1;
    let day_of_year = |days: i64, y: i64| days - days_from_civil(y, 1, 1) + 1;
    match f {
        F::CenturyOfEra => year_of_era / 100,
        F::DayOfMonth => d,
        F::DayOfWeek => day_of_week,
        F::DayOfYear => day_of_year(days, y),
        F::Era => i64::from(y >= 1),
        F::HourOfDay => of_day / 3_600_000,
        F::MillisOfDay => of_day,
        F::MillisOfSecond => of_day % 1000,
        F::MinuteOfDay => of_day / 60_000,
        F::MinuteOfHour => of_day / 60_000 % 60,
        F::MonthOfYear => m,
        F::SecondOfDay => of_day / 1000,
        F::SecondOfMinute => of_day / 1000 % 60,
        F::WeekOfWeekyear | F::Weekyear => {
            // the ISO week holds its Thursday
            let thursday = days - day_of_week + 4;
            let (wy, ..) = civil_from_days(thursday);
            if f == F::Weekyear {
                wy
            } else {
                (day_of_year(thursday, wy) - 1) / 7 + 1
            }
        }
        F::Year => y,
        F::YearOfCentury => year_of_era % 100,
        F::YearOfEra => year_of_era,
    }
}

/// The generated expression class's name
const COMPILED_EXPRESSION: &str = "org.apache.lucene.expressions.js.JavascriptCompiler$CompiledExpression";

/// An expression as Object.toString names it in errors: the class name,
/// then a hash. The JVM's is its hidden class's address and the object's
/// identity hash, which no node reproduces: the hash here is the class
/// name's String.hashCode (DIVERGENCES D-0119).
pub(crate) fn shown() -> String {
    format!("{COMPILED_EXPRESSION}@{:x}", core_codec_lucene::java_hash::string_hash_code(COMPILED_EXPRESSION))
}

/// newBucketAggregationScriptFactory's execute: each param put in the
/// variable of its name, then the expression's value. The error text
/// names the expression as Object.toString does, whose hash is the JVM's
/// own (not reproduced).
pub(crate) fn bucket_value(expr: &Expression, params: &[(String, Option<f64>)]) -> Result<f64, EsException> {
    let mut values = vec![0.0; expr.variables.len()];
    let shown = shown();
    for (name, value) in params {
        let Some(i) = expr.variables.iter().position(|v| v == name) else {
            return Err(illegal_argument(format!(
                "Error using {shown}. The variable [{name}] does not exist in the executable expressions script."
            )));
        };
        let Some(v) = value else {
            return Err(illegal_argument(format!(
                "Error using {shown}. Executable expressions scripts can only process numbers.  The variable [{name}] is not a number."
            )));
        };
        values[i] = *v;
    }
    Ok(expr.evaluate(&values))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_as_multi_value_mode() {
        assert_eq!(pick(&[1.0, 2.0, 4.0, 8.0], Mode::Median), 3.0);
        assert_eq!(pick(&[1.0, 2.0, 4.0], Mode::Median), 2.0);
        assert_eq!(pick(&[1.0, 2.0], Mode::Avg), 1.5);
        assert_eq!(numeric_value(&[], NumericRead::Empty), Some(1.0));
        assert_eq!(numeric_value(&[], NumericRead::Mode(Mode::Max)), None);
    }

    #[test]
    fn reads_dates_as_calendar_and_zoned_date_time() {
        // 2024-02-29T13:14:15.678Z, a Thursday
        let t = 1_709_212_455_678;
        assert_eq!(calendar_field(t, CalendarField::Year), 2024);
        assert_eq!(calendar_field(t, CalendarField::Month), 1);
        assert_eq!(calendar_field(t, CalendarField::DayOfMonth), 29);
        assert_eq!(calendar_field(t, CalendarField::HourOfDay), 13);
        assert_eq!(date_object_field(t, DateObjectField::DayOfWeek), 4);
        assert_eq!(date_object_field(t, DateObjectField::DayOfYear), 60);
        assert_eq!(date_object_field(t, DateObjectField::MillisOfSecond), 678);
        assert_eq!(date_object_field(t, DateObjectField::WeekOfWeekyear), 9);
        // 2021-01-01 is in ISO week 53 of 2020
        let jan1 = days_from_civil(2021, 1, 1) * MILLIS_PER_DAY;
        assert_eq!(date_object_field(jan1, DateObjectField::Weekyear), 2020);
        assert_eq!(date_object_field(jan1, DateObjectField::WeekOfWeekyear), 53);
        // the day before the cutover is 1582-10-04 in the Julian calendar
        assert_eq!(calendar_field(GREGORIAN_CUTOVER - 1, CalendarField::DayOfMonth), 4);
        assert_eq!(date_object_field(GREGORIAN_CUTOVER - 1, DateObjectField::DayOfMonth), 14);
    }
}
