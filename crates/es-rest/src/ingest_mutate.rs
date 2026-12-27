// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/:
//   AbstractStringProcessor.java, LowercaseProcessor.java, UppercaseProcessor.java,
//   TrimProcessor.java, URLDecodeProcessor.java, BytesProcessor.java,
//   GsubProcessor.java, HtmlStripProcessor.java, SplitProcessor.java, JoinProcessor.java, SortProcessor.java,
//   AppendProcessor.java, RemoveProcessor.java, RenameProcessor.java,
//   DissectProcessor.java, ScriptProcessor.java (Factory.create, execute)
// and server/src/main/java/org/elasticsearch/ingest/DropProcessor.java,
//   server/src/main/java/org/elasticsearch/ingest/ConfigurationUtils.java
//   (newConfigurationException over a cause, readStringProperty with a default)
//
// The ingest processors that reshape a document's fields: the string
// processors (lowercase, uppercase, trim, urldecode, bytes, gsub,
// html_strip), split,
// join, sort, append, remove, rename, dissect and drop. Each reads its
// configuration as its factory does and changes the document as its
// execute does, failing with the same messages.
//
// URLDecoder.decode (the JDK's) is written out here from its documented
// contract: `+` is a space, each run of `%XX` escapes is a run of UTF-8
// bytes. Character.digit is taken over ASCII and the full-width Latin
// letters and digits; the other Unicode decimal digits it accepts in an
// escape are refused as illegal hex characters.

use std::cmp::Ordering;

use cr_java_regex::{CompileError, MatchError, Pattern};
use es_data::dissect::{DissectError, DissectParser};
use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::ingest::{configuration_exception, java_to_string, read_boolean, read_media_type, read_object, read_optional_string, read_string, ConfigMap};
use crate::ingest_doc::{all_fields, class_name, compile_template, node, string_node, IngestDoc, MediaType, Template, ValueSource};
use crate::ingest_pipeline::Kind;

/// ConfigurationUtils.readStringProperty with a default value.
fn read_string_or(processor_type: &str, tag: Option<&str>, config: &mut ConfigMap, property: &str, default: &str) -> Result<String, EsException> {
    Ok(read_optional_string(Some(processor_type), tag, config, property)?.unwrap_or_else(|| default.to_string()))
}

fn illegal(msg: String) -> EsException {
    EsException::illegal_argument(msg)
}

/// IngestDocument.Errors.cannotCast
fn cannot_cast(path: &str, value: &JNode, class: &str) -> EsException {
    illegal(format!("field [{path}] of type [{}] cannot be cast to [{class}]", class_name(value)))
}

/// A processor of this module.
#[derive(Debug)]
pub(crate) enum Common {
    String(StringProcessor),
    Split { field: String, separator: String, ignore_missing: bool, preserve_trailing: bool, target_field: String },
    Join { field: String, separator: String, target_field: String },
    Sort { field: String, descending: bool, target_field: String },
    Append(AppendProcessor),
    Remove { remove: Vec<Template>, keep: Vec<Template>, ignore_missing: bool },
    Rename { field: Template, target_field: Template, ignore_missing: bool, override_enabled: bool },
    Dissect { field: String, parser: DissectParser, ignore_missing: bool },
    Drop,
    /// ScriptProcessor: an IngestScript over the document's ctx
    Script(Box<crate::write_script::Applier>),
}

impl Common {
    pub(crate) fn processor_type(&self) -> &'static str {
        match self {
            Common::String(p) => p.op.processor_type(),
            Common::Split { .. } => "split",
            Common::Join { .. } => "join",
            Common::Sort { .. } => "sort",
            Common::Append(_) => "append",
            Common::Remove { .. } => "remove",
            Common::Rename { .. } => "rename",
            Common::Dissect { .. } => "dissect",
            Common::Drop => "drop",
            Common::Script(_) => "script",
        }
    }

    /// Process.execute: false when the document is dropped.
    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<bool, EsException> {
        match self {
            Common::String(p) => p.execute(doc)?,
            Common::Split { field, separator, ignore_missing, preserve_trailing, target_field } => {
                let Some(value) = doc.get_field_string(field, *ignore_missing)? else {
                    if *ignore_missing {
                        return Ok(true);
                    }
                    return Err(illegal(format!("field [{field}] is null, cannot split.")));
                };
                let parts = java_split(&value, separator, if *preserve_trailing { -1 } else { 0 })?;
                doc.set_field_value(target_field, node(JVal::Arr(parts.iter().map(|s| string_node(s)).collect())))?;
            }
            Common::Join { field, separator, target_field } => {
                let items = list_field(doc, field, "join")?;
                let mut parts = Vec::with_capacity(items.len());
                for item in &items {
                    if matches!(item.val, JVal::Null) {
                        // Object::toString of a null element: a NullPointerException
                        return Err(EsException::not_supported(format!("joining a list holding null in field [{field}] is not supported")));
                    }
                    parts.push(java_to_string(item));
                }
                doc.set_field_value(target_field, string_node(&parts.join(separator)))?;
            }
            Common::Sort { field, descending, target_field } => {
                let mut items = list_field(doc, field, "sort")?;
                sort_comparables(&mut items, *descending, field)?;
                doc.set_field_value(target_field, node(JVal::Arr(items)))?;
            }
            Common::Append(p) => p.execute(doc)?,
            Common::Remove { remove, keep, ignore_missing } => {
                if !keep.is_empty() {
                    let keep: Vec<String> = keep.iter().map(|t| doc.render(t)).collect::<Result<_, _>>()?;
                    let mut fields = Vec::new();
                    all_fields(doc.source_fields(), "", &mut fields);
                    for field in fields {
                        let kept = keep.iter().any(|path| field == *path || path.starts_with(&format!("{field}.")) || field.starts_with(&format!("{path}.")));
                        if !kept {
                            doc.remove_field(&field, true)?;
                        }
                    }
                } else {
                    for template in remove {
                        let path = doc.render(template)?;
                        doc.remove_field(&path, *ignore_missing)?;
                    }
                }
            }
            Common::Rename { field, target_field, ignore_missing, override_enabled } => {
                let path = doc.render(field)?;
                if path.is_empty() || !doc.has_field_checked(&path, true)? {
                    if *ignore_missing {
                        return Ok(true);
                    }
                    return Err(illegal(format!("field [{path}] doesn't exist")));
                }
                let target = doc.render(target_field)?;
                if doc.has_field_checked(&target, true)? && !override_enabled {
                    return Err(illegal(format!("field [{target}] already exists")));
                }
                let value = doc.get_field_value(&path, false)?.unwrap_or_else(|| node(JVal::Null));
                doc.remove_field(&path, false)?;
                if let Err(e) = doc.set_field_value(&target, value.clone()) {
                    doc.set_field_value(&path, value)?;
                    return Err(e);
                }
            }
            Common::Dissect { field, parser, ignore_missing } => {
                let Some(input) = doc.get_field_string(field, *ignore_missing)? else {
                    if *ignore_missing {
                        return Ok(true);
                    }
                    return Err(illegal(format!("field [{field}] is null, cannot process it.")));
                };
                for (key, value) in parser.force_parse(&input).map_err(|e| dissect_exception(&e))? {
                    doc.set_field_value(&key, string_node(&value))?;
                }
            }
            Common::Drop => return Ok(false),
            Common::Script(script) => script.ingest(doc)?,
        }
        Ok(true)
    }
}

/// getFieldValue(field, List.class) for join and sort: a null value fails
/// with "cannot <verb>".
fn list_field(doc: &IngestDoc, field: &str, verb: &str) -> Result<Vec<JNode>, EsException> {
    match doc.get_field_value(field, false)? {
        None => Err(illegal(format!("field [{field}] is null, cannot {verb}."))),
        Some(JNode { val: JVal::Arr(items), .. }) => Ok(items),
        Some(other) => Err(cannot_cast(field, &other, "java.util.List")),
    }
}

/// Collections.sort over Comparable values (in reverse order for desc):
/// strings by their UTF-16 units, numbers of one class by value, booleans
/// false first. A stable sort, as Java's.
fn sort_comparables(items: &mut [JNode], descending: bool, field: &str) -> Result<(), EsException> {
    let class = items.first().map(class_name);
    let comparable = items.iter().all(|i| Some(class_name(i)) == class && matches!(i.val, JVal::Str(_) | JVal::Num { .. } | JVal::Bool(_)));
    if !comparable {
        // a ClassCastException (or a NullPointerException) in Java
        return Err(EsException::not_supported(format!(
            "sorting field [{field}] holding values that are not all strings, all booleans or all numbers of one type is not supported"
        )));
    }
    let cmp = |a: &JNode, b: &JNode| -> Ordering {
        match (&a.val, &b.val) {
            (JVal::Str(x), JVal::Str(y)) => x.encode_utf16().cmp(y.encode_utf16()),
            (JVal::Bool(x), JVal::Bool(y)) => x.cmp(y),
            (JVal::Num { raw: x, is_int: true }, JVal::Num { raw: y, is_int: true }) => match (x.parse::<i128>(), y.parse::<i128>()) {
                (Ok(x), Ok(y)) => x.cmp(&y),
                _ => big_integer_cmp(x, y),
            },
            (JVal::Num { raw: x, .. }, JVal::Num { raw: y, .. }) => {
                // Double.compareTo: -0.0 before 0.0, NaN last
                let (x, y) = (x.parse::<f64>().unwrap_or(f64::NAN), y.parse::<f64>().unwrap_or(f64::NAN));
                x.total_cmp(&y)
            }
            _ => Ordering::Equal,
        }
    };
    if descending {
        items.sort_by(|a, b| cmp(b, a));
    } else {
        items.sort_by(cmp);
    }
    Ok(())
}

/// BigInteger.compareTo over decimal strings.
fn big_integer_cmp(x: &str, y: &str) -> Ordering {
    let neg = |s: &str| s.starts_with('-');
    let digits = |s: &str| s.trim_start_matches(['-', '+']).trim_start_matches('0').to_string();
    match (neg(x), neg(y)) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (n, _) => {
            let (a, b) = (digits(x), digits(y));
            let o = a.len().cmp(&b.len()).then_with(|| a.cmp(&b));
            if n {
                o.reverse()
            } else {
                o
            }
        }
    }
}

/// String.split(regex, limit)
pub(crate) fn java_split(value: &str, separator: &str, limit: i32) -> Result<Vec<String>, EsException> {
    let pattern = compile_pattern(separator)?;
    pattern_split(&pattern, value, limit)
}

/// Pattern.compile, a syntax error a PatternSyntaxException.
pub(crate) fn compile_pattern(pattern: &str) -> Result<Pattern, EsException> {
    compile(pattern, |e| EsException::java("pattern_syntax_exception", e))
}

/// Pattern.split(value, limit)
pub(crate) fn pattern_split(pattern: &Pattern, value: &str, limit: i32) -> Result<Vec<String>, EsException> {
    let units: Vec<u16> = value.encode_utf16().collect();
    let parts = pattern.split(&units, limit, None).map_err(match_error)?;
    Ok(parts.iter().map(|p| String::from_utf16_lossy(p)).collect())
}

pub(crate) fn regex_match_error(e: MatchError) -> EsException {
    match_error(e)
}

/// Pattern.compile, a syntax error made by `on_syntax` from its message.
fn compile(pattern: &str, on_syntax: impl Fn(String) -> EsException) -> Result<Pattern, EsException> {
    match Pattern::compile(pattern, 0) {
        Ok(p) => Ok(p),
        Err(CompileError::Syntax(pse)) => Err(on_syntax(pse.message())),
        Err(CompileError::Unsupported(what)) => {
            Err(EsException::not_supported(format!("the regular expression [{pattern}] uses {what}, which is not supported yet")))
        }
    }
}

fn match_error(e: MatchError) -> EsException {
    match e {
        MatchError::IllegalArgument(m) => EsException::java("illegal_argument_exception", m),
        MatchError::IndexOutOfBounds(m) => EsException { status: 500, ..EsException::java("index_out_of_bounds_exception", m) },
        MatchError::IllegalState(m) => EsException { status: 500, ..EsException::java("illegal_state_exception", m) },
        // no budget is given
        MatchError::LimitExceeded => EsException { status: 500, ..EsException::java("illegal_state_exception", "regex read limit exceeded") },
    }
}

/// The Java exception a DissectException is: a RuntimeException (500)
/// but for the NumberFormatException of an append position.
fn dissect_exception(e: &DissectError) -> EsException {
    let status = if matches!(e, DissectError::NumberFormat(_)) { 400 } else { 500 };
    EsException { status, ..EsException::java(e.exception_name(), e.message()) }
}

/// The class Throwable.toString names.
fn dissect_class(e: &DissectError) -> &'static str {
    match e {
        DissectError::PatternParse(_) => "org.elasticsearch.dissect.DissectException$PatternParse",
        DissectError::KeyParse(_) => "org.elasticsearch.dissect.DissectException$KeyParse",
        DissectError::FindMatch(_) => "org.elasticsearch.dissect.DissectException$FindMatch",
        DissectError::NumberFormat(_) => "java.lang.NumberFormatException",
    }
}

// ------------------------------------------------------------ string processors

#[derive(Debug)]
pub(crate) enum StringOp {
    Lowercase,
    Uppercase,
    Trim,
    UrlDecode,
    Bytes,
    Gsub { pattern: Pattern, replacement: String },
    HtmlStrip,
}

impl StringOp {
    fn processor_type(&self) -> &'static str {
        match self {
            StringOp::Lowercase => "lowercase",
            StringOp::Uppercase => "uppercase",
            StringOp::Trim => "trim",
            StringOp::UrlDecode => "urldecode",
            StringOp::Bytes => "bytes",
            StringOp::Gsub { .. } => "gsub",
            StringOp::HtmlStrip => "html_strip",
        }
    }

    /// AbstractStringProcessor.process
    fn process(&self, value: &str) -> Result<JNode, EsException> {
        Ok(match self {
            // toLowerCase(Locale.ROOT) / toUpperCase(Locale.ROOT)
            StringOp::Lowercase => string_node(&value.to_lowercase()),
            StringOp::Uppercase => string_node(&value.to_uppercase()),
            // String.trim: the characters up to U+0020 at both ends
            StringOp::Trim => string_node(value.trim_matches(|c: char| c <= ' ')),
            StringOp::UrlDecode => string_node(&url_decode(value)?),
            StringOp::Bytes => node(JVal::Num { raw: parse_bytes(value)?.to_string(), is_int: true }),
            StringOp::Gsub { pattern, replacement } => {
                let mut m = pattern.matcher(value.encode_utf16().collect(), None);
                string_node(&String::from_utf16_lossy(&m.replace_all(replacement).map_err(match_error)?))
            }
            // only a value with both a '<' and a '>' goes through the char
            // filter, so a text with character references alone keeps them
            StringOp::HtmlStrip if !(value.contains('<') && value.contains('>')) => string_node(value),
            StringOp::HtmlStrip => {
                let units: Vec<u16> = value.encode_utf16().collect();
                let escaped = core_analysis_lucene::html_strip::EscapedTags::default();
                string_node(&String::from_utf16_lossy(&core_analysis_lucene::html_strip::html_strip(&escaped, &units).0))
            }
        })
    }
}

/// AbstractStringProcessor
#[derive(Debug)]
pub(crate) struct StringProcessor {
    op: StringOp,
    field: String,
    ignore_missing: bool,
    target_field: String,
}

impl StringProcessor {
    /// AbstractStringProcessor.Factory.create and newProcessor
    pub(crate) fn create(processor_type: &'static str, tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
        let field = read_string(Some(processor_type), tag, config, "field")?;
        let ignore_missing = read_boolean(Some(processor_type), tag, config, "ignore_missing", false)?;
        let target_field = read_string_or(processor_type, tag, config, "target_field", &field)?;
        let op = match processor_type {
            "lowercase" => StringOp::Lowercase,
            "uppercase" => StringOp::Uppercase,
            "trim" => StringOp::Trim,
            "urldecode" => StringOp::UrlDecode,
            "bytes" => StringOp::Bytes,
            "html_strip" => StringOp::HtmlStrip,
            "gsub" => {
                let pattern = read_string(Some(processor_type), tag, config, "pattern")?;
                let replacement = read_string(Some(processor_type), tag, config, "replacement")?;
                let pattern = compile(&pattern, |m| configuration_exception(Some(processor_type), tag, Some("pattern"), &format!("Invalid regex pattern. {m}")))?;
                StringOp::Gsub { pattern, replacement }
            }
            other => unreachable!("not a string processor: {other}"),
        };
        Ok(Kind::Common(Common::String(StringProcessor { op, field, ignore_missing, target_field })))
    }

    fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let field = &self.field;
        let value = match doc.get_field_value(field, self.ignore_missing)? {
            None if self.ignore_missing => return Ok(()),
            None => return Err(illegal(format!("field [{field}] is null, cannot process it."))),
            Some(v) => v,
        };
        let new_value = match &value.val {
            JVal::Arr(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    match &item.val {
                        JVal::Str(s) => out.push(self.op.process(s)?),
                        _ => {
                            return Err(illegal(format!(
                                "value [{}] of type [{}] in list field [{field}] cannot be cast to [java.lang.String]",
                                java_to_string(item),
                                class_name(item)
                            )))
                        }
                    }
                }
                node(JVal::Arr(out))
            }
            JVal::Str(s) => self.op.process(s)?,
            _ => return Err(illegal(format!("field [{field}] of type [{}] cannot be cast to [java.lang.String]", class_name(&value)))),
        };
        doc.set_field_value(&self.target_field, new_value)
    }
}

/// Character.digit(c, 16) over ASCII and the full-width Latin forms.
fn hex_digit(c: u16) -> Option<u32> {
    match c {
        0x30..=0x39 => Some((c - 0x30) as u32),
        0x41..=0x46 => Some((c - 0x41 + 10) as u32),
        0x61..=0x66 => Some((c - 0x61 + 10) as u32),
        0xFF10..=0xFF19 => Some((c - 0xFF10) as u32),
        0xFF21..=0xFF26 => Some((c - 0xFF21 + 10) as u32),
        0xFF41..=0xFF46 => Some((c - 0xFF41 + 10) as u32),
        _ => None,
    }
}

/// Integer.parseInt(s, begin, begin + 2, 16), with its error message.
fn parse_hex_pair(units: &[u16], begin: usize) -> Result<i32, String> {
    let text = String::from_utf16_lossy(&units[begin..begin + 2]);
    let error = |at: usize| format!("Error at index {at} in: \"{text}\"");
    let (negative, start) = match units[begin] {
        0x2D => (true, 1),
        0x2B => (false, 1),
        c if c < 0x30 => return Err(error(0)),
        _ => (false, 0),
    };
    let mut v: i32 = 0;
    for (i, &c) in units[begin + start..begin + 2].iter().enumerate() {
        match hex_digit(c) {
            Some(d) => v = v * 16 + d as i32,
            None => return Err(error(start + i)),
        }
    }
    Ok(if negative { -v } else { v })
}

/// BytesProcessor.apply: ByteSizeValue.parseBytesSizeValue(value, null,
/// "Ingest Field").getBytes()
pub(crate) fn parse_bytes(value: &str) -> Result<i64, EsException> {
    Ok(es_index::byte_size::parse_bytes_size_value(value, "Ingest Field")?.bytes)
}

/// URLDecoder.decode(value, UTF-8)
pub(crate) fn url_decode(value: &str) -> Result<String, EsException> {
    let units: Vec<u16> = value.encode_utf16().collect();
    let n = units.len();
    let mut out: Vec<u16> = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let mut c = units[i];
        match c {
            0x2B => {
                out.push(0x20);
                i += 1;
            }
            0x25 => {
                let mut bytes: Vec<u8> = Vec::new();
                while i + 2 < n && c == 0x25 {
                    let v = parse_hex_pair(&units, i + 1)
                        .map_err(|m| illegal(format!("URLDecoder: Illegal hex characters in escape (%) pattern - {m}")))?;
                    if v < 0 {
                        return Err(illegal("URLDecoder: Illegal hex characters in escape (%) pattern - negative value".into()));
                    }
                    bytes.push(v as u8);
                    i += 3;
                    if i < n {
                        c = units[i];
                    }
                }
                if i < n && c == 0x25 {
                    return Err(illegal("URLDecoder: Incomplete trailing escape (%) pattern".into()));
                }
                out.extend(String::from_utf8_lossy(&bytes).encode_utf16());
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    Ok(String::from_utf16_lossy(&out))
}

// ------------------------------------------------------------ factories

/// SplitProcessor.Factory.create
pub(crate) fn create_split(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "split";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    let preserve_trailing = read_boolean(Some(TYPE), tag, config, "preserve_trailing", false)?;
    let target_field = read_string_or(TYPE, tag, config, "target_field", &field)?;
    let separator = read_string(Some(TYPE), tag, config, "separator")?;
    Ok(Kind::Common(Common::Split { field, separator, ignore_missing, preserve_trailing, target_field }))
}

/// JoinProcessor.Factory.create
pub(crate) fn create_join(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "join";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let separator = read_string(Some(TYPE), tag, config, "separator")?;
    let target_field = read_string_or(TYPE, tag, config, "target_field", &field)?;
    Ok(Kind::Common(Common::Join { field, separator, target_field }))
}

/// SortProcessor.Factory.create
pub(crate) fn create_sort(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "sort";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let target_field = read_string_or(TYPE, tag, config, "target_field", &field)?;
    let order = read_string_or(TYPE, tag, config, "order", "asc")?;
    let descending = match order.as_str() {
        "asc" => false,
        "desc" => true,
        _ => {
            return Err(configuration_exception(
                Some(TYPE),
                tag,
                Some("order"),
                &format!("Sort direction [{order}] not recognized. Valid values are: [asc, desc]"),
            ))
        }
    };
    Ok(Kind::Common(Common::Sort { field, descending, target_field }))
}

/// AppendProcessor
#[derive(Debug)]
pub(crate) struct AppendProcessor {
    field: Template,
    value: Option<ValueSource>,
    copy_from: Option<String>,
    allow_duplicates: bool,
    ignore_empty_values: bool,
}

impl AppendProcessor {
    /// AppendProcessor.Factory.create
    pub(crate) fn create(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
        const TYPE: &str = "append";
        let field = read_string(Some(TYPE), tag, config, "field")?;
        let copy_from = read_optional_string(Some(TYPE), tag, config, "copy_from")?;
        let media_type = read_media_type(Some(TYPE), tag, config, "media_type", "application/json")?;
        let value = match &copy_from {
            None => Some(ValueSource::wrap(read_object(Some(TYPE), tag, config, "value")?, media_type)?),
            Some(_) => {
                if config.remove("value").is_some() {
                    return Err(configuration_exception(
                        Some(TYPE),
                        tag,
                        Some("copy_from"),
                        "cannot set both `copy_from` and `value` in the same processor",
                    ));
                }
                None
            }
        };
        let allow_duplicates = read_boolean(Some(TYPE), tag, config, "allow_duplicates", true)?;
        let ignore_empty_values = read_boolean(Some(TYPE), tag, config, "ignore_empty_values", false)?;
        let field = compile_template(TYPE, tag, "field", &field, MediaType::Json)?;
        Ok(Kind::Common(Common::Append(AppendProcessor { field, value, copy_from, allow_duplicates, ignore_empty_values })))
    }

    fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let path = doc.render(&self.field)?;
        let value = match (&self.copy_from, &self.value) {
            // getFieldValue(copyFrom, Object.class, ignoreEmptyValues), deep-copied
            (Some(copy_from), _) => doc.get_field_value(copy_from, self.ignore_empty_values)?.unwrap_or_else(|| node(JVal::Null)),
            (None, Some(source)) => source.resolve(doc)?,
            (None, None) => unreachable!("an append processor has a value or copy_from"),
        };
        doc.append_field_value(&path, value, self.allow_duplicates, self.ignore_empty_values)
    }
}

/// RemoveProcessor.Factory.getFields: a string or a list of them, compiled.
fn remove_templates(tag: Option<&str>, config: &mut ConfigMap, property: &str) -> Result<Vec<Template>, EsException> {
    const TYPE: &str = "remove";
    if !config.contains_key(property) {
        return Ok(Vec::new());
    }
    let fields: Vec<String> = match &read_object(Some(TYPE), tag, config, property)?.val {
        JVal::Str(s) => vec![s.clone()],
        JVal::Arr(items) => items
            .iter()
            .map(|i| match &i.val {
                JVal::Str(s) => Ok(s.clone()),
                _ => Err(EsException::not_supported(format!("a [{property}] list holding a value other than a string is not supported"))),
            })
            .collect::<Result<_, _>>()?,
        // a ClassCastException in Java
        _ => return Err(EsException::not_supported(format!("a [{property}] that is neither a string nor a list is not supported"))),
    };
    fields.iter().map(|f| compile_template(TYPE, tag, property, f, MediaType::Json)).collect()
}

/// RemoveProcessor.Factory.create
pub(crate) fn create_remove(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "remove";
    let remove = remove_templates(tag, config, "field")?;
    let keep = remove_templates(tag, config, "keep")?;
    if remove.is_empty() && keep.is_empty() {
        return Err(configuration_exception(Some(TYPE), tag, Some("keep"), "or [field] must be specified"));
    }
    if !remove.is_empty() && !keep.is_empty() {
        return Err(configuration_exception(Some(TYPE), tag, Some("keep"), "and [field] cannot both be used in the same processor"));
    }
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    Ok(Kind::Common(Common::Remove { remove, keep, ignore_missing }))
}

/// RenameProcessor.Factory.create
pub(crate) fn create_rename(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "rename";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let field = compile_template(TYPE, tag, "field", &field, MediaType::Json)?;
    let target_field = read_string(Some(TYPE), tag, config, "target_field")?;
    let target_field = compile_template(TYPE, tag, "target_field", &target_field, MediaType::Json)?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    let override_enabled = read_boolean(Some(TYPE), tag, config, "override", false)?;
    Ok(Kind::Common(Common::Rename { field, target_field, ignore_missing, override_enabled }))
}

/// DissectProcessor.Factory.create: a pattern DissectParser refuses fails
/// the factory with the parser's exception, which newConfigurationException
/// wraps in an ElasticsearchException (ExceptionsHelper.convertToElastic).
pub(crate) fn create_dissect(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "dissect";
    let field = read_string(Some(TYPE), tag, config, "field")?;
    let pattern = read_string(Some(TYPE), tag, config, "pattern")?;
    let append_separator = read_string_or(TYPE, tag, config, "append_separator", "")?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing", false)?;
    let parser = DissectParser::new(&pattern, Some(&append_separator)).map_err(|e| {
        let cause = dissect_exception(&e);
        let reason = format!("{}: {}", dissect_class(&e), e.message());
        EsException { status: cause.status, ..EsException::new("exception", reason, cause.status) }.with_cause(cause)
    })?;
    Ok(Kind::Common(Common::Dissect { field, parser, ignore_missing }))
}

/// ScriptProcessor.Factory.create: the configuration read as a Script
/// (Script.parse over the map written as JSON), its keys taken out, the
/// script compiled in the ingest context (a failure is the
/// ScriptException, which the processor's metadata is added to). A stored
/// script is refused as not supported.
pub(crate) fn create_script(_tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    let mut json = serde_json::Map::new();
    for (k, v) in config.entries() {
        json.insert(k.to_string(), crate::admin::to_value(v));
    }
    let script = crate::script::parse_script_json(&serde_json::Value::Object(json))?;
    for key in ["id", "source", "inline", "lang", "params", "options"] {
        config.remove(key);
    }
    let compiled = crate::write_script::Applier::compile_ingest(&script, false)?;
    Ok(Kind::Common(Common::Script(Box::new(compiled))))
}

/// DropProcessor.Factory.create: no configuration.
pub(crate) fn create_drop(_tag: Option<&str>, _config: &mut ConfigMap) -> Result<Kind, EsException> {
    Ok(Kind::Common(Common::Drop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_decoding() {
        assert_eq!(url_decode("a+b%20c%C3%A9").unwrap(), "a b cé");
        assert_eq!(url_decode("%").unwrap_err().reason, "URLDecoder: Incomplete trailing escape (%) pattern");
        assert_eq!(url_decode("%4").unwrap_err().reason, "URLDecoder: Incomplete trailing escape (%) pattern");
        assert_eq!(url_decode("%41%").unwrap_err().reason, "URLDecoder: Incomplete trailing escape (%) pattern");
        assert_eq!(url_decode("%zz1").unwrap_err().reason, "URLDecoder: Illegal hex characters in escape (%) pattern - Error at index 0 in: \"zz\"");
        assert_eq!(url_decode("%4z1").unwrap_err().reason, "URLDecoder: Illegal hex characters in escape (%) pattern - Error at index 1 in: \"4z\"");
        assert_eq!(url_decode("%-1x").unwrap_err().reason, "URLDecoder: Illegal hex characters in escape (%) pattern - negative value");
        assert_eq!(url_decode("%FF").unwrap(), "\u{FFFD}");
    }

    #[test]
    fn splitting() {
        assert_eq!(java_split("a,b,,", ",", 0).unwrap(), vec!["a", "b"]);
        assert_eq!(java_split("a,b,,", ",", -1).unwrap(), vec!["a", "b", "", ""]);
        assert_eq!(java_split("127.0.0.1", "\\.", 0).unwrap(), vec!["127", "0", "0", "1"]);
    }

    #[test]
    fn sorting() {
        let n = |raw: &str, is_int| node(JVal::Num { raw: raw.into(), is_int });
        let mut v = vec![n("3", true), n("-1", true), n("2", true)];
        sort_comparables(&mut v, false, "f").unwrap();
        assert_eq!(v.iter().map(java_to_string).collect::<Vec<_>>(), vec!["-1", "2", "3"]);
        sort_comparables(&mut v, true, "f").unwrap();
        assert_eq!(v.iter().map(java_to_string).collect::<Vec<_>>(), vec!["3", "2", "-1"]);
        let mut s = vec![string_node("b"), string_node("B"), string_node("a")];
        sort_comparables(&mut s, false, "f").unwrap();
        assert_eq!(s.iter().map(java_to_string).collect::<Vec<_>>(), vec!["B", "a", "b"]);
        let mut mixed = vec![string_node("b"), n("1", true)];
        assert!(sort_comparables(&mut mixed, false, "f").is_err());
        assert_eq!(big_integer_cmp("-99999999999999999999999", "-1"), Ordering::Less);
    }
}
