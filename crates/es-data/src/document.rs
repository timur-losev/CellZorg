// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentParser.java
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentParserContext.java (ignored fields, _field_names)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (parse, multi-fields, error wrapping)
//   server/src/main/java/org/elasticsearch/index/mapper/KeywordFieldMapper.java (parseCreateField, indexValue)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java (parseCreateField)
//   server/src/main/java/org/elasticsearch/index/mapper/NumberFieldMapper.java (value, addIntFields, addLongFields)
//   server/src/main/java/org/elasticsearch/index/mapper/DateFieldMapper.java (parseCreateField, indexValue)
//   server/src/main/java/org/elasticsearch/index/mapper/BooleanFieldMapper.java (parseCreateField, indexValue)
//   server/src/main/java/org/elasticsearch/index/mapper/ProvidedIdFieldMapper.java, SourceFieldMapper.java,
//   VersionFieldMapper.java, SeqNoFieldMapper.java, IgnoredFieldMapper.java, FieldNamesFieldMapper.java,
//   RoutingFieldMapper.java
//   server/src/main/java/org/elasticsearch/index/mapper/ParsedDocument.java (deleteTombstone, noopTombstone)
//   server/src/main/java/org/elasticsearch/index/similarity/NonZeroNormSimilarity.java
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/support/AbstractXContentParser.java (coercion)
//   libs/core/src/main/java/org/elasticsearch/core/Booleans.java
//
// Turns one JSON document into the Lucene fields ES indexes for it, in ES's
// order, which fixes the field numbers of a new segment:
//   preParse of the metadata mappers (sorted by name): _id, _routing (when
//     the request is routed), _source, _version
//   the document's fields in JSON order (multi-fields after their parent,
//     sorted by full path; _field_names entries right after their field)
//   postParse: _ignored, then _seq_no and _primary_term
// Each value becomes the same Lucene fields its ES mapper creates
// (KeywordField = postings + SORTED_SET; LongField / IntField = point +
// SORTED_NUMERIC; boolean = "T"/"F" term + SORTED_NUMERIC 0/1; text =
// StandardAnalyzer tokens with norms). The version, sequence number and
// primary term are the values InternalEngine assigns before indexing.
//
// Dynamic mapping is not ported yet: a value for an unmapped field under
// dynamic true/runtime fails with feature_not_supported (nulls and empty
// arrays, which create no mapping in ES, pass).
//
// JVM artifact not carried over: the streaming XContentParser cursor and the
// per-document context objects; the document is walked as a tree that keeps
// each token's location for error messages.

use core_analysis_lucene::standard::DEFAULT_MAX_TOKEN_LENGTH;
use core_codec_lucene::indexing_chain::{
    compute_norm, DocField, DocValue, IndexOptions, InvertState, InvertToken, InvertValue,
};
use core_codec_lucene::segment_writer::{long_to_sortable_bytes, StoredW};

use crate::json::{self, JVal, Node};
use crate::mapping::{Dynamic, FieldMapping, IndexOptionsParam, LeafKind, Mapper, Mapping, NumberType, ObjectMapping, MAX_TERM_LENGTH};

/// Lucene Analyzer.getOffsetGap default
const OFFSET_GAP: u32 = 1;
/// AbstractXContentParser.MAX_NUMERIC_STRING_LENGTH
const MAX_NUMERIC_STRING_LENGTH: usize = 1000;

/// Values InternalEngine writes into the metadata fields.
#[derive(Clone, Copy, Debug)]
pub struct SeqNos {
    pub version: i64,
    pub seq_no: i64,
    pub primary_term: i64,
}

/// An ES exception: type (snake_case, as rendered in responses), reason and cause.
#[derive(Clone, Debug, PartialEq)]
pub struct DocError {
    pub error_type: String,
    pub reason: String,
    pub caused_by: Option<Box<DocError>>,
}

impl DocError {
    fn new(error_type: &str, reason: impl Into<String>) -> Self {
        DocError { error_type: error_type.to_string(), reason: reason.into(), caused_by: None }
    }
    fn iae(reason: impl Into<String>) -> Self {
        Self::new("illegal_argument_exception", reason)
    }
    fn parsing(location: &str, reason: impl Into<String>) -> Self {
        Self::new("document_parsing_exception", format!("[{location}] {}", reason.into()))
    }
}

/// The similarity's norm as ES computes it: Lucene's computeNorm wrapped in
/// NonZeroNormSimilarity (0 is reserved for "field absent" and becomes 1).
pub fn es_norm(_field: &str, index_options: IndexOptions, state: &InvertState) -> i64 {
    match compute_norm(index_options, state) {
        0 => 1,
        n => n,
    }
}

struct Ctx<'a> {
    id: &'a str,
    fields: Vec<DocField>,
    /// DocumentParserContext.ignoredFields, in first-seen order
    ignored: Vec<String>,
}

impl Ctx<'_> {
    fn add_ignored(&mut self, name: &str) {
        if !self.ignored.iter().any(|n| n == name) {
            self.ignored.push(name.to_string());
        }
    }

    /// DocumentParserContext.addToFieldNames -> FieldNamesFieldMapper.addFieldNames
    fn add_to_field_names(&mut self, name: &str) {
        let mut f = DocField::new("_field_names");
        f.invert = Some((IndexOptions::Docs, true, InvertValue::Term(name.as_bytes().to_vec())));
        self.fields.push(f);
    }

    fn document_description(&self) -> String {
        format!("document with id '{}'", self.id)
    }
}

/// Parse `source` (the bytes stored as _source) for document `id`.
pub fn parse_document(mapping: &Mapping, id: &str, source: &[u8], seq: &SeqNos) -> Result<Vec<DocField>, DocError> {
    parse_routed_document(mapping, id, None, source, seq)
}

/// parse_document for a request that carries a custom routing value
/// (RoutingFieldMapper.preParse adds `_routing` after `_id`).
pub fn parse_routed_document(
    mapping: &Mapping,
    id: &str,
    routing: Option<&str>,
    source: &[u8],
    seq: &SeqNos,
) -> Result<Vec<DocField>, DocError> {
    if source.is_empty() {
        return Err(DocError::new("document_parsing_exception", "failed to parse, document is empty"));
    }
    let root = json::parse(source).map_err(|e| {
        DocError::parsing(&format!("{}:{}", e.line, e.column), format!("failed to parse: {}", e.message))
    })?;
    let JVal::Obj(entries) = &root.val else {
        return Err(DocError::parsing(&root.location(), "Malformed content, must start with an object"));
    };
    let mut ctx = Ctx { id, fields: Vec::new(), ignored: Vec::new() };

    // preParse, metadata mappers sorted by name
    let uid = es_codec::uid::encode_id(id);
    let mut id_field = DocField::new("_id");
    id_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(uid.clone())));
    id_field.stored = Some(StoredW::Bin(uid));
    ctx.fields.push(id_field);
    if let Some(r) = routing {
        // StringField(_routing, routing, Store.YES), then its _field_names entry
        let mut routing_field = DocField::new("_routing");
        routing_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(r.as_bytes().to_vec())));
        routing_field.stored = Some(StoredW::Str(r.to_string()));
        ctx.fields.push(routing_field);
        ctx.add_to_field_names("_routing");
    }
    let mut source_field = DocField::new("_source");
    source_field.stored = Some(StoredW::Bin(source.to_vec()));
    ctx.fields.push(source_field);
    let mut version = DocField::new("_version");
    version.doc_value = Some(DocValue::Numeric(seq.version));
    ctx.fields.push(version);

    if mapping.root.enabled && !entries.is_empty() {
        parse_object(&mut ctx, &mapping.root, entries, Dynamic::True)?;
    }

    // postParse
    for name in std::mem::take(&mut ctx.ignored) {
        let mut dv = DocField::new("_ignored");
        dv.doc_value = Some(DocValue::SortedSet(name.as_bytes().to_vec()));
        ctx.fields.push(dv);
        let mut term = DocField::new("_ignored");
        term.invert = Some((IndexOptions::Docs, true, InvertValue::Term(name.into_bytes())));
        ctx.fields.push(term);
    }
    let mut seq_no = DocField::new("_seq_no");
    seq_no.point = Some(long_to_sortable_bytes(seq.seq_no));
    seq_no.doc_value = Some(DocValue::Numeric(seq.seq_no));
    ctx.fields.push(seq_no);
    let mut primary_term = DocField::new("_primary_term");
    primary_term.doc_value = Some(DocValue::Numeric(seq.primary_term));
    ctx.fields.push(primary_term);
    Ok(ctx.fields)
}

/// SequenceIDFields.tombstone(POINTS_AND_DOC_VALUES).addFields after
/// updateSeqID: _seq_no, _primary_term, _tombstone.
fn tombstone_seq_fields(seq_no: i64, primary_term: i64) -> Vec<DocField> {
    let mut seq = DocField::new("_seq_no");
    seq.point = Some(long_to_sortable_bytes(seq_no));
    seq.doc_value = Some(DocValue::Numeric(seq_no));
    let mut term = DocField::new("_primary_term");
    term.doc_value = Some(DocValue::Numeric(primary_term));
    let mut tombstone = DocField::new("_tombstone");
    tombstone.doc_value = Some(DocValue::Numeric(1));
    vec![seq, term, tombstone]
}

/// ParsedDocument.deleteTombstone for a standard index (indexed and stored
/// _id), with the engine's sequence number, primary term and version set.
/// The engine appends the soft-deletes marker.
pub fn delete_tombstone(id: &str, seq: &SeqNos) -> Vec<DocField> {
    let mut fields = tombstone_seq_fields(seq.seq_no, seq.primary_term);
    let mut version = DocField::new("_version");
    version.doc_value = Some(DocValue::Numeric(seq.version));
    fields.push(version);
    let uid = es_codec::uid::encode_id(id);
    let mut id_field = DocField::new("_id");
    id_field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(uid.clone())));
    id_field.stored = Some(StoredW::Bin(uid));
    fields.push(id_field);
    fields
}

/// ParsedDocument.noopTombstone: the reason is stored raw in _source; the
/// engine sets version 1 (a dense _version column) and appends the
/// soft-deletes marker.
pub fn noop_tombstone(reason: &str, seq_no: i64, primary_term: i64) -> Vec<DocField> {
    let mut fields = tombstone_seq_fields(seq_no, primary_term);
    let mut version = DocField::new("_version");
    version.doc_value = Some(DocValue::Numeric(1));
    fields.push(version);
    let mut source = DocField::new("_source");
    source.stored = Some(StoredW::Bin(reason.as_bytes().to_vec()));
    fields.push(source);
    fields
}

fn object_name(o: &ObjectMapping) -> &str {
    if o.full_path.is_empty() {
        "_doc"
    } else {
        &o.full_path
    }
}

fn parse_object(ctx: &mut Ctx, obj: &ObjectMapping, entries: &[(String, Node)], inherited: Dynamic) -> Result<(), DocError> {
    let dynamic = obj.dynamic.unwrap_or(inherited);
    for (key, node) in entries {
        if key.is_empty() {
            return Err(DocError::parsing(&node.location(), "field name cannot be an empty string"));
        }
        // DotExpandingXContentParser: "a.b": v is {"a": {"b": v}}
        let parts: Vec<&str> = key.split('.').collect();
        if parts.iter().any(|p| p.trim().is_empty()) {
            return Err(DocError::parsing(
                &node.location(),
                format!("field name cannot contain only whitespace: ['{key}']"),
            ));
        }
        parse_path(ctx, obj, &parts, node, dynamic)?;
    }
    Ok(())
}

fn parse_path(ctx: &mut Ctx, obj: &ObjectMapping, parts: &[&str], node: &Node, dynamic: Dynamic) -> Result<(), DocError> {
    let name = parts[0];
    let rest = &parts[1..];
    match obj.properties.get(name) {
        None => parse_unmapped(obj, name, rest, node, dynamic),
        Some(Mapper::Object(child)) if !rest.is_empty() => {
            let d = child.dynamic.unwrap_or(dynamic);
            parse_path(ctx, child, rest, node, d)
        }
        Some(Mapper::Leaf(f)) if !rest.is_empty() => {
            // a dotted key below a leaf: ES hands the leaf an object
            let mut inner = node.clone();
            for p in rest.iter().rev() {
                inner = Node { val: JVal::Obj(vec![(p.to_string(), inner)]), line: node.line, column: node.column };
            }
            parse_leaf(ctx, f, &inner)
        }
        Some(Mapper::Object(child)) => parse_object_value(ctx, child, node, dynamic),
        Some(Mapper::Leaf(f)) => parse_leaf(ctx, f, node),
    }
}

/// A value for an object mapper: an object, null, or an array of those.
fn parse_object_value(ctx: &mut Ctx, child: &ObjectMapping, node: &Node, dynamic: Dynamic) -> Result<(), DocError> {
    match &node.val {
        JVal::Null => Ok(()),
        JVal::Obj(entries) => {
            if child.enabled {
                parse_object(ctx, child, entries, child.dynamic.unwrap_or(dynamic))
            } else {
                Ok(())
            }
        }
        JVal::Arr(items) => {
            for item in items {
                parse_object_value(ctx, child, item, dynamic)?;
            }
            Ok(())
        }
        _ => Err(DocError::parsing(
            &node.location(),
            format!(
                "object mapping for [{}] tried to parse field [{}] as object, but found a concrete value",
                child.full_path,
                child.full_path.rsplit('.').next().unwrap_or_default()
            ),
        )),
    }
}

/// True if parsing `v` under dynamic mapping would add a mapping (any
/// non-null value or any object); nulls and empty arrays add nothing.
fn creates_mapping(v: &JVal) -> bool {
    match v {
        JVal::Null => false,
        JVal::Arr(items) => items.iter().any(|i| creates_mapping(&i.val)),
        _ => true,
    }
}

fn parse_unmapped(
    obj: &ObjectMapping,
    name: &str,
    rest: &[&str],
    node: &Node,
    dynamic: Dynamic,
) -> Result<(), DocError> {
    match dynamic {
        Dynamic::Strict => Err(DocError::new(
            "strict_dynamic_mapping_exception",
            format!(
                "[{}] mapping set to strict, dynamic introduction of [{name}] within [{}] is not allowed",
                node.location(),
                object_name(obj)
            ),
        )),
        Dynamic::False => Ok(()),
        Dynamic::True | Dynamic::Runtime => {
            if rest.is_empty() && !creates_mapping(&node.val) {
                return Ok(());
            }
            let full = if obj.full_path.is_empty() { name.to_string() } else { format!("{}.{name}", obj.full_path) };
            Err(DocError::new(
                "feature_not_supported",
                format!("dynamic mapping of unmapped field [{full}] is not supported yet; map the field explicitly"),
            ))
        }
    }
}

/// A leaf mapper's value: arrays are flattened into their elements.
fn parse_leaf(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    if let JVal::Arr(items) = &node.val {
        for item in items {
            parse_leaf(ctx, f, item)?;
        }
        return Ok(());
    }
    parse_field(ctx, f, node)?;
    for sub in &f.multi_fields {
        parse_field(ctx, sub, node)?;
    }
    Ok(())
}

/// FieldMapper.parse: parseCreateField, any failure rethrown as a
/// document_parsing_exception with a preview of the value.
fn parse_field(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    parse_create_field(ctx, f, node).map_err(|cause| {
        let mut e = DocError::parsing(
            &node.location(),
            format!(
                "failed to parse field [{}] of type [{}] in {}. Preview of field's value: '{}'",
                f.full_path,
                f.kind.type_name(),
                ctx.document_description(),
                preview(&node.val)
            ),
        );
        e.caused_by = Some(Box::new(cause));
        e
    })
}

/// Value preview: AbstractXContentParser.readValue(parser, HashMap::new).toString()
fn preview(v: &JVal) -> String {
    match v {
        JVal::Null => "null".into(),
        JVal::Bool(b) => b.to_string(),
        JVal::Str(s) => s.clone(),
        JVal::Num { raw, is_int } => java_number_string(raw, *is_int),
        JVal::Arr(items) => {
            let parts: Vec<String> = items.iter().map(|i| preview(&i.val)).collect();
            format!("[{}]", parts.join(", "))
        }
        JVal::Obj(entries) => {
            let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
            let ordered = core_codec_lucene::java_hash::hash_map_order(&keys);
            let parts: Vec<String> = ordered.iter().map(|&i| format!("{}={}", entries[i].0, preview(&entries[i].1.val))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// toString of the Number Jackson reads for a numeric token: Integer/Long/
/// BigInteger print canonical digits, Double prints Double.toString.
fn java_number_string(raw: &str, is_int: bool) -> String {
    if is_int {
        let (neg, digits) = match raw.strip_prefix('-') {
            Some(d) => (true, d),
            None => (false, raw),
        };
        let trimmed = digits.trim_start_matches('0');
        if trimmed.is_empty() {
            "0".into()
        } else if neg {
            format!("-{trimmed}")
        } else {
            trimmed.to_string()
        }
    } else {
        crate::java_fmt::java_double(raw.parse::<f64>().unwrap_or(f64::NAN))
    }
}

// ---------------- value coercion (XContentParser) ----------------

/// Character.isWhitespace
fn java_is_whitespace(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | '\u{1C}'..='\u{1F}')
        || (c.is_whitespace() && !matches!(c, '\u{A0}' | '\u{2007}' | '\u{202F}' | '\u{85}'))
}

/// Booleans.parseBoolean(text, false)
fn parse_boolean_text(text: &str) -> Result<bool, DocError> {
    if !text.chars().any(|c| !java_is_whitespace(c)) {
        return Ok(false);
    }
    match text {
        "false" => Ok(false),
        "true" => Ok(true),
        _ => Err(DocError::iae(format!("Failed to parse value [{text}] as only [true] or [false] are allowed."))),
    }
}

/// Double.parseDouble (decimal forms; hexadecimal floats are rejected as
/// not supported yet).
fn java_parse_double(text: &str) -> Result<f64, DocError> {
    let nfe = |s: &str| DocError::new("number_format_exception", format!("For input string: \"{s}\""));
    let t = text.trim_matches(|c: char| c <= ' ');
    if t.is_empty() {
        return Err(DocError::new("number_format_exception", "empty String"));
    }
    let (neg, body) = match t.as_bytes()[0] {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, t),
    };
    let v = if body == "NaN" {
        f64::NAN
    } else if body == "Infinity" {
        f64::INFINITY
    } else if body.starts_with("0x") || body.starts_with("0X") {
        return Err(DocError::new(
            "feature_not_supported",
            format!("hexadecimal floating-point value [{t}] is not supported yet"),
        ));
    } else {
        let body = body.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(body);
        let b = body.as_bytes();
        let mut i = 0;
        let int_start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let int_digits = i - int_start;
        let mut frac_digits = 0;
        if i < b.len() && b[i] == b'.' {
            i += 1;
            let s = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            frac_digits = i - s;
        }
        if int_digits + frac_digits == 0 {
            return Err(nfe(t));
        }
        if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
            i += 1;
            if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                i += 1;
            }
            let s = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i == s {
                return Err(nfe(t));
            }
        }
        if i != b.len() {
            return Err(nfe(t));
        }
        body.parse::<f64>().map_err(|_| nfe(t))?
    };
    Ok(if neg { -v } else { v })
}

/// AbstractXContentParser.toLong(text, coerce): Long.parseLong, then
/// BigDecimal with ES's scale rules.
fn to_long(text: &str, coerce: bool) -> Result<i64, DocError> {
    let b = text.as_bytes();
    // Long.parseLong: optional sign, then ASCII digits
    let digits_from = usize::from(matches!(b.first(), Some(b'-' | b'+')));
    if b.len() > digits_from && b[digits_from..].iter().all(|c| c.is_ascii_digit()) {
        if let Ok(v) = text.strip_prefix('+').unwrap_or(text).parse::<i64>() {
            return Ok(v);
        }
    }
    let out_of_range = || DocError::iae(format!("Value [{text}] is out of range for a long"));
    let nfe = || DocError::iae(format!("For input string: \"{text}\""));
    // new BigDecimal(text)
    let mut i = 0;
    let neg = match b.first() {
        Some(b'-') => {
            i = 1;
            true
        }
        Some(b'+') => {
            i = 1;
            false
        }
        _ => false,
    };
    let mut digits = String::new();
    while i < b.len() && b[i].is_ascii_digit() {
        digits.push(b[i] as char);
        i += 1;
    }
    let mut frac_len: i64 = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            digits.push(b[i] as char);
            frac_len += 1;
            i += 1;
        }
    }
    if digits.is_empty() {
        return Err(nfe());
    }
    let mut exp: i64 = 0;
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        let s = i;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let ds = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == ds {
            return Err(nfe());
        }
        exp = text[s..i].trim_start_matches('+').parse::<i32>().map_err(|_| nfe())? as i64;
    }
    if i != b.len() {
        return Err(nfe());
    }
    let scale = frac_len - exp;
    if scale < -19 {
        return Err(out_of_range());
    }
    let int_digits: String = if scale > 19 {
        if coerce {
            "0".into()
        } else {
            return Err(DocError::iae(format!("Value [{text}] has a decimal part")));
        }
    } else if scale >= 0 {
        let keep = digits.len().saturating_sub(scale as usize);
        let dropped = &digits[keep..];
        if !coerce && dropped.bytes().any(|c| c != b'0') {
            return Err(DocError::iae(format!("Value [{text}] has a decimal part")));
        }
        digits[..keep].to_string()
    } else {
        format!("{digits}{}", "0".repeat((-scale) as usize))
    };
    let mag = int_digits.trim_start_matches('0');
    if mag.len() > 19 {
        return Err(out_of_range());
    }
    let m: i128 = if mag.is_empty() { 0 } else { mag.parse::<i128>().map_err(|_| out_of_range())? };
    let v = if neg { -m } else { m };
    if v > i64::MAX as i128 || v < i64::MIN as i128 {
        return Err(out_of_range());
    }
    Ok(v as i64)
}

/// The integer value of a numeric string for an integer-family field
/// (longValue / intValue / shortValue with a VALUE_STRING token).
pub fn parse_integer_text(text: &str, coerce: bool, ty: NumberType) -> Result<i64, String> {
    integer_from_string(text, coerce, ty).map_err(|e| e.reason)
}

/// AbstractXContentParser.longValue() on a VALUE_STRING token (coerce on):
/// the length guard, then toLong. Request bodies read numbers this way.
pub fn string_long_value(text: &str) -> Result<i64, DocError> {
    integer_from_string(text, true, NumberType::Long)
}

fn integer_from_string(text: &str, coerce: bool, ty: NumberType) -> Result<i64, DocError> {
    if !coerce {
        let class = match ty {
            NumberType::Long => "Long",
            NumberType::Short => "Short",
            NumberType::Integer | NumberType::Byte => "Integer",
        };
        return Err(DocError::iae(format!("{class} value passed as String")));
    }
    let len = text.encode_utf16().count();
    if len > MAX_NUMERIC_STRING_LENGTH {
        return Err(DocError::iae(format!(
            "Numeric value length [{len}] exceeds the maximum of [{MAX_NUMERIC_STRING_LENGTH}]"
        )));
    }
    let v = match ty {
        NumberType::Long => return to_long(text, coerce),
        NumberType::Integer | NumberType::Byte => {
            let d = java_parse_double(text)?;
            if d < i32::MIN as f64 || d > i32::MAX as f64 {
                return Err(DocError::iae(format!("Value [{text}] is out of range for an integer")));
            }
            d as i32 as i64
        }
        NumberType::Short => {
            let d = java_parse_double(text)?;
            if d < i16::MIN as f64 || d > i16::MAX as f64 {
                return Err(DocError::iae(format!("Value [{text}] is out of range for a short")));
            }
            d as i16 as i64
        }
    };
    if ty == NumberType::Byte && (v < i8::MIN as i64 || v > i8::MAX as i64) {
        return Err(DocError::iae(format!("Value [{v}] is out of range for a byte")));
    }
    Ok(v)
}

/// Jackson's getIntValue/getLongValue/getShortValue for a numeric token,
/// then ensureNumberConversion when coerce is off.
fn integer_from_number(raw: &str, is_int: bool, coerce: bool, ty: NumberType, location: &str) -> Result<i64, DocError> {
    let coercion = |msg: String| DocError::new("x_content_parse_exception", format!("[{location}] {msg}"));
    let (lo, hi, range_name) = match ty {
        NumberType::Long => (i64::MIN as i128, i64::MAX as i128, "long (-9223372036854775808 - 9223372036854775807)"),
        _ => (i32::MIN as i128, i32::MAX as i128, "int (-2147483648 - 2147483647)"),
    };
    let v: i64 = if is_int {
        let parsed = raw.parse::<i128>().ok().filter(|v| (lo..=hi).contains(v));
        match parsed {
            Some(v) => v as i64,
            None => return Err(coercion(format!("Numeric value ({raw}) out of range of {range_name}"))),
        }
    } else {
        let d = raw.parse::<f64>().unwrap_or(f64::NAN);
        if d < lo as f64 || d > hi as f64 {
            return Err(coercion(format!("Numeric value ({raw}) out of range of {range_name}")));
        }
        let v = if ty == NumberType::Long { d as i64 } else { d as i32 as i64 };
        if !coerce && v as f64 != d {
            let class = match ty {
                NumberType::Long => "Long",
                NumberType::Short => "Short",
                NumberType::Integer | NumberType::Byte => "Integer",
            };
            return Err(DocError::iae(format!(
                "{} cannot be converted to {class} without data loss",
                crate::java_fmt::java_double(d)
            )));
        }
        v
    };
    match ty {
        NumberType::Short if v < i16::MIN as i64 || v > i16::MAX as i64 => {
            Err(coercion(format!("Numeric value ({raw}) out of range of Java short")))
        }
        NumberType::Byte if v < i8::MIN as i64 || v > i8::MAX as i64 => {
            Err(DocError::iae(format!("Value [{v}] is out of range for a byte")))
        }
        _ => Ok(v),
    }
}

/// XContentParser.text() for the current token
fn text_of(node: &Node) -> Result<String, DocError> {
    node.val.text().ok_or_else(|| {
        DocError::iae(format!("Expected text at {} but found {}", node.location(), node.val.token_name()))
    })
}

// ---------------- parseCreateField per type ----------------

fn parse_create_field(ctx: &mut Ctx, f: &FieldMapping, node: &Node) -> Result<(), DocError> {
    let name = f.full_path.as_str();
    match &f.kind {
        LeafKind::Keyword { ignore_above, null_value, norms, index_options } => {
            let value = match &node.val {
                JVal::Null => null_value.clone(),
                _ => Some(text_of(node)?),
            };
            let Some(value) = value else { return Ok(()) };
            if !f.index && !f.store && !f.doc_values {
                return Ok(());
            }
            if let Some(limit) = ignore_above {
                if value.encode_utf16().count() > *limit {
                    ctx.add_ignored(name);
                    return Ok(());
                }
            }
            let bytes = value.into_bytes();
            if bytes.len() > MAX_TERM_LENGTH {
                let prefix: Vec<String> = bytes.iter().take(30).map(|b| (*b as i8).to_string()).collect();
                return Err(DocError::iae(format!(
                    "Document contains at least one immense term in field=\"{name}\" (whose UTF8 encoding is longer than the max length {MAX_TERM_LENGTH}), all of which were skipped. Please correct the analyzer to not produce such terms. The prefix of the first immense term is: '[{}]...'",
                    prefix.join(", ")
                )));
            }
            let mut field = DocField::new(name);
            if f.index {
                let opts = match index_options {
                    IndexOptionsParam::Freqs => IndexOptions::DocsAndFreqs,
                    _ => IndexOptions::Docs,
                };
                field.invert = Some((opts, !norms, InvertValue::Term(bytes.clone())));
            }
            if f.doc_values {
                field.doc_value = Some(DocValue::SortedSet(bytes.clone()));
            }
            if f.store {
                field.stored = Some(StoredW::Bin(bytes));
            }
            ctx.fields.push(field);
            if !f.doc_values && !norms {
                ctx.add_to_field_names(name);
            }
        }
        LeafKind::Text { position_increment_gap, norms, index_options } => {
            let value = match &node.val {
                JVal::Null => return Ok(()),
                _ => text_of(node)?,
            };
            if f.index || f.store {
                let mut field = DocField::new(name);
                if f.index {
                    let analyzed = core_analysis_lucene::standard_analyze(&value, DEFAULT_MAX_TOKEN_LENGTH, &|_| false)
                        .map_err(DocError::iae)?;
                    let tokens = analyzed
                        .tokens
                        .into_iter()
                        .map(|t| InvertToken {
                            term: t.term.into_bytes(),
                            position_increment: t.position_increment,
                            start_offset: t.start_offset,
                            end_offset: t.end_offset,
                        })
                        .collect();
                    let opts = match index_options {
                        IndexOptionsParam::Docs => IndexOptions::Docs,
                        IndexOptionsParam::Freqs => IndexOptions::DocsAndFreqs,
                        IndexOptionsParam::Positions => IndexOptions::DocsAndFreqsAndPositions,
                    };
                    field.invert = Some((
                        opts,
                        !norms,
                        InvertValue::Tokens {
                            tokens,
                            final_offset: analyzed.final_offset,
                            final_position_increment: analyzed.final_position_increment,
                            position_increment_gap: *position_increment_gap,
                            offset_gap: OFFSET_GAP,
                        },
                    ));
                }
                if f.store {
                    field.stored = Some(StoredW::Str(value));
                }
                ctx.fields.push(field);
                if !norms {
                    ctx.add_to_field_names(name);
                }
            }
        }
        LeafKind::Number { ty, coerce, ignore_malformed, null_value } => {
            let parsed: Result<Option<i64>, DocError> = match &node.val {
                JVal::Null => Ok(*null_value),
                JVal::Str(s) if *coerce && s.is_empty() => Ok(*null_value),
                JVal::Obj(_) => Err(DocError::iae("Cannot parse object as number")),
                JVal::Str(s) => integer_from_string(s, *coerce, *ty).map(Some),
                JVal::Num { raw, is_int } => integer_from_number(raw, *is_int, *coerce, *ty, &node.location()).map(Some),
                JVal::Bool(b) => Err(DocError::new(
                    "x_content_parse_exception",
                    format!(
                        "[{}] Current token ({}) not numeric, can not use numeric value accessors",
                        node.location(),
                        if *b { "VALUE_TRUE" } else { "VALUE_FALSE" }
                    ),
                )),
                JVal::Arr(_) => unreachable!("arrays are flattened"),
            };
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    let is_value = !matches!(node.val, JVal::Obj(_) | JVal::Arr(_));
                    if *ignore_malformed && is_value && e.error_type != "feature_not_supported" {
                        ctx.add_ignored(name);
                        return Ok(());
                    }
                    return Err(e);
                }
            };
            let Some(v) = value else { return Ok(()) };
            let mut field = DocField::new(name);
            let point = match ty {
                NumberType::Long => long_to_sortable_bytes(v),
                _ => ((v as i32 as u32) ^ 0x8000_0000).to_be_bytes().to_vec(),
            };
            if f.index {
                field.point = Some(point);
            }
            if f.doc_values {
                field.doc_value = Some(DocValue::SortedNumeric(v));
            }
            if field.point.is_some() || field.doc_value.is_some() {
                ctx.fields.push(field);
            }
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(match ty {
                    NumberType::Long => StoredW::Long(v),
                    _ => StoredW::Int(v as i32),
                });
                ctx.fields.push(stored);
            }
            if !f.doc_values && (f.store || f.index) {
                ctx.add_to_field_names(name);
            }
        }
        LeafKind::Date { ignore_malformed, null_value } => {
            let parsed: Result<Option<i64>, DocError> = match &node.val {
                JVal::Null => Ok(*null_value),
                // isEpochMillis: an integer token Jackson types as LONG (outside int range)
                JVal::Num { raw, is_int: true }
                    if raw.parse::<i64>().is_ok_and(|v| v < i32::MIN as i64 || v > i32::MAX as i64) =>
                {
                    Ok(raw.parse::<i64>().ok())
                }
                JVal::Obj(_) | JVal::Arr(_) => Err(DocError::iae("Cannot parse object or array as a date value")),
                _ => {
                    let text = text_of(node)?;
                    crate::date::parse_to_millis(&text, false)
                        .map(Some)
                        .map_err(|e| DocError::iae(e.0))
                }
            };
            let value = match parsed {
                Ok(v) => v,
                Err(e) => {
                    if *ignore_malformed {
                        ctx.add_ignored(name);
                        return Ok(());
                    }
                    return Err(e);
                }
            };
            let Some(ts) = value else { return Ok(()) };
            let mut field = DocField::new(name);
            if f.index {
                field.point = Some(long_to_sortable_bytes(ts));
            }
            if f.doc_values {
                field.doc_value = Some(DocValue::SortedNumeric(ts));
            }
            if field.point.is_some() || field.doc_value.is_some() {
                ctx.fields.push(field);
            }
            if f.store {
                let mut stored = DocField::new(name);
                stored.stored = Some(StoredW::Long(ts));
                ctx.fields.push(stored);
            }
            if !f.doc_values && (f.index || f.store) {
                ctx.add_to_field_names(name);
            }
        }
        LeafKind::Boolean { null_value } => {
            if !f.index && !f.store && !f.doc_values {
                return Ok(());
            }
            let value = match &node.val {
                JVal::Null => *null_value,
                JVal::Bool(b) => Some(*b),
                JVal::Str(s) => Some(parse_boolean_text(s)?),
                other => {
                    let token = match other {
                        JVal::Num { is_int: true, .. } => "VALUE_NUMBER_INT",
                        JVal::Num { .. } => "VALUE_NUMBER_FLOAT",
                        JVal::Obj(_) => "START_OBJECT",
                        _ => "START_ARRAY",
                    };
                    return Err(DocError::new(
                        "x_content_parse_exception",
                        format!("[{}] Current token ({token}) not of boolean type", node.location()),
                    ));
                }
            };
            let Some(b) = value else { return Ok(()) };
            if f.index {
                let mut field = DocField::new(name);
                field.invert = Some((IndexOptions::Docs, true, InvertValue::Term(if b { b"T".to_vec() } else { b"F".to_vec() })));
                ctx.fields.push(field);
            }
            if f.store {
                let mut field = DocField::new(name);
                field.stored = Some(StoredW::Str(if b { "T" } else { "F" }.into()));
                ctx.fields.push(field);
            }
            if f.doc_values {
                let mut field = DocField::new(name);
                field.doc_value = Some(DocValue::SortedNumeric(i64::from(b)));
                ctx.fields.push(field);
            } else {
                ctx.add_to_field_names(name);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mapping(v: serde_json::Value) -> Mapping {
        Mapping::parse(&v).unwrap()
    }

    const SEQ: SeqNos = SeqNos { version: 1, seq_no: 7, primary_term: 1 };

    fn names(fields: &[DocField]) -> Vec<String> {
        fields.iter().map(|f| f.name.clone()).collect()
    }

    #[test]
    fn field_order_and_metadata() {
        let m = mapping(json!({"properties": {
            "title": {"type": "text", "fields": {"raw": {"type": "keyword", "ignore_above": 3}}},
            "n": {"type": "integer", "store": true},
            "o": {"properties": {"d": {"type": "date"}}},
            "b": {"type": "boolean"}
        }}));
        let src = br#"{"o.d": "2026-12-16", "title": "Hello World", "n": "42", "b": ""}"#;
        let fields = parse_document(&m, "1", src, &SEQ).unwrap();
        // title.raw exceeds ignore_above: no field, an _ignored entry instead
        assert_eq!(
            names(&fields),
            vec!["_id", "_source", "_version", "o.d", "title", "n", "n", "b", "b", "_ignored", "_ignored", "_seq_no", "_primary_term"]
        );
        let n = &fields[5];
        assert_eq!(n.point, Some(vec![0x80, 0, 0, 42]));
        assert!(matches!(fields[6].stored, Some(StoredW::Int(42))));
        assert!(matches!(fields[7].invert, Some((IndexOptions::Docs, true, InvertValue::Term(ref t))) if t == b"F"));
        assert!(matches!(fields[9].doc_value, Some(DocValue::SortedSet(ref t)) if t == b"title.raw"));
        assert!(matches!(fields[11].point, Some(ref p) if p == &long_to_sortable_bytes(7)));
    }

    #[test]
    fn numbers_coerce_like_es() {
        assert_eq!(integer_from_string("1.9", true, NumberType::Long).unwrap(), 1);
        assert_eq!(integer_from_string("-1.9e1", true, NumberType::Long).unwrap(), -19);
        assert_eq!(integer_from_string("1e-25", true, NumberType::Long).unwrap(), 0);
        assert!(integer_from_string("1.5", false, NumberType::Long).is_err());
        assert_eq!(integer_from_string("9223372036854775807", true, NumberType::Long).unwrap(), i64::MAX);
        assert!(integer_from_string("9223372036854775808", true, NumberType::Long).is_err());
        assert_eq!(integer_from_string(" 12.7d ", true, NumberType::Integer).unwrap(), 12);
        assert_eq!(integer_from_string("NaN", true, NumberType::Integer).unwrap(), 0);
        assert!(integer_from_string("2147483648", true, NumberType::Integer).is_err());
        assert!(integer_from_string("128", true, NumberType::Byte).is_err());
        assert_eq!(integer_from_number("3.99", false, true, NumberType::Integer, "1:1").unwrap(), 3);
        assert!(integer_from_number("3.5", false, false, NumberType::Integer, "1:1").is_err());
        assert!(integer_from_number("40000", true, true, NumberType::Short, "1:1").is_err());
        assert!(integer_from_number("2147483648", true, true, NumberType::Integer, "1:1").is_err());
    }

    #[test]
    fn errors_and_dynamic() {
        let m = mapping(json!({"properties": {"k": {"type": "keyword"}, "n": {"type": "long", "ignore_malformed": true}}}));
        let e = parse_document(&m, "x", br#"{"k": {"a": 1}}"#, &SEQ).unwrap_err();
        assert_eq!(
            e.reason,
            "[1:7] failed to parse field [k] of type [keyword] in document with id 'x'. Preview of field's value: '{a=1}'"
        );
        // ignore_malformed records _ignored instead of failing
        let fields = parse_document(&m, "x", br#"{"n": "abc"}"#, &SEQ).unwrap();
        assert!(names(&fields).contains(&"_ignored".to_string()));
        // unmapped null passes, unmapped value needs dynamic mapping
        assert!(parse_document(&m, "x", br#"{"u": null, "v": []}"#, &SEQ).is_ok());
        assert_eq!(parse_document(&m, "x", br#"{"u": 1}"#, &SEQ).unwrap_err().error_type, "feature_not_supported");
        let strict = mapping(json!({"dynamic": "strict", "properties": {}}));
        assert_eq!(
            parse_document(&strict, "x", br#"{"u": null}"#, &SEQ).unwrap_err().reason,
            "[1:7] mapping set to strict, dynamic introduction of [u] within [_doc] is not allowed"
        );
    }

    #[test]
    fn java_number_preview() {
        assert_eq!(java_number_string("2e3", false), "2000.0");
        assert_eq!(java_number_string("-007", true), "-7");
    }
}
