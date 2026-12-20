// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   common/Table.java, rest/action/cat/RestTable.java (buildResponse, the text and
//     XContent renderings, getRowOrder, buildDisplayHeaders, expandHeadersFromRequest,
//     buildHelpWidths, buildWidths, pad, renderValue, TableIndexComparator, FormattedDouble)
//   rest/action/cat/AbstractCatAction.java (prepareRequest: help, RESPONSE_PARAMS)
//   rest/action/cat/RestCatAction.java (the /_cat listing)
//   common/unit/ByteSizeValue.java (getKb .. getPb), core/TimeValue.java (nanos .. days)
//   rest/RestResponse.java (TEXT_CONTENT_TYPE)
//
// The cat APIs: a table of cells, each column with its aliases and
// description, rendered as aligned text (or, with `format` or an Accept
// header naming an XContent type, as an array of objects whose values are
// all strings). `h` picks and orders the columns, `s` sorts the rows,
// `v` adds the header line, `help` lists the columns, `bytes` and `time`
// choose the unit of size and time cells.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use es_index::byte_size::{ByteSizeValue, Unit};
use es_index::errors::EsException;

use crate::http::Response;
use crate::indices_options::split_string_by_comma;
use crate::json::string;
use crate::media_type::XContentType;
use crate::rest::RestRequest;

/// RestResponse.TEXT_CONTENT_TYPE
const TEXT_CONTENT_TYPE: &str = "text/plain; charset=UTF-8";

/// AbstractCatAction.RESPONSE_PARAMS
const RESPONSE_PARAMS: [&str; 9] = ["format", "h", "v", "ts", "pri", "bytes", "size", "time", "s"];

/// A cell's value as its Java object: how it renders (toString, or the
/// `bytes` and `time` units) and how it sorts (natural order between
/// values of one class, their strings otherwise).
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Str(String),
    /// java.lang.Integer
    Int(i32),
    /// java.lang.Long
    Long(i64),
    /// java.lang.Double
    Double(f64),
    Bool(bool),
    /// ByteSizeValue, in bytes
    Bytes(i64),
    /// TimeValue: `duration` units of `nanos_per_unit` nanoseconds
    Time { duration: i64, nanos_per_unit: i64 },
    /// RestTable.FormattedDouble: shown as given, sorted by the number
    Formatted(String, f64),
    /// a Java enum constant: shown by name, sorted by ordinal
    Enum { name: &'static str, ordinal: u32 },
}

impl Value {
    pub fn millis(millis: i64) -> Value {
        Value::Time { duration: millis, nanos_per_unit: 1_000_000 }
    }

    pub fn opt_str(s: Option<&str>) -> Value {
        s.map_or(Value::Null, |s| Value::Str(s.to_string()))
    }

    pub fn opt_long(v: Option<i64>) -> Value {
        v.map_or(Value::Null, Value::Long)
    }

    pub fn opt_int(v: Option<i32>) -> Value {
        v.map_or(Value::Null, Value::Int)
    }

    /// FormattedDouble.format2DecimalPlaces
    pub fn two_decimals(v: f64) -> Value {
        Value::Formatted(java_fixed(v, 2), v)
    }

    /// FormattedDouble.formatPercent1Decimal
    pub fn percent_one_decimal(v: f64) -> Value {
        Value::Formatted(format!("{}%", java_fixed(v, 1)), v)
    }

    /// Object.toString
    pub fn to_java_string(&self) -> Option<String> {
        Some(match self {
            Value::Null => return None,
            Value::Str(s) => s.clone(),
            Value::Int(i) => i.to_string(),
            Value::Long(l) => l.to_string(),
            Value::Double(d) => es_data::java_fmt::java_double(*d),
            Value::Bool(b) => b.to_string(),
            Value::Bytes(b) => ByteSizeValue { bytes: *b, desired_unit: Unit::Bytes }.to_java_string(),
            Value::Time { duration, nanos_per_unit } => {
                es_index::settings::human_readable_time(*duration, *nanos_per_unit as i128)
            }
            Value::Formatted(s, _) => s.clone(),
            Value::Enum { name, .. } => name.to_string(),
        })
    }

    fn class(&self) -> u8 {
        match self {
            Value::Null => 0,
            Value::Str(_) => 1,
            Value::Int(_) => 2,
            Value::Long(_) => 3,
            Value::Bool(_) => 4,
            Value::Bytes(_) => 5,
            Value::Time { .. } => 6,
            Value::Formatted(..) => 7,
            Value::Enum { .. } => 8,
            Value::Double(_) => 9,
        }
    }

    /// TimeValue.nanos(): TimeUnit.toNanos, saturating
    fn nanos(duration: i64, nanos_per_unit: i64) -> i64 {
        (duration as i128 * nanos_per_unit as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.to_string())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s)
    }
}

impl From<i32> for Value {
    fn from(v: i32) -> Value {
        Value::Int(v)
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Value {
        Value::Long(v)
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Value {
        Value::Double(v)
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Value {
        Value::Bool(v)
    }
}

/// String.format(Locale.ROOT, "%.Nf", v): HALF_UP on the double's exact
/// decimal value.
pub fn java_fixed(v: f64, decimals: usize) -> String {
    if !v.is_finite() {
        return if v.is_nan() { "NaN".into() } else if v > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    // the exact decimal expansion of the double, then HALF_UP at the digit
    let exact = format!("{:.1100}", v.abs());
    let (int_part, frac) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut digits: Vec<u8> = int_part.bytes().chain(frac.bytes().take(decimals)).map(|b| b - b'0').collect();
    let next = frac.as_bytes().get(decimals).map_or(0, |b| b - b'0');
    if next >= 5 {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, 1);
                break;
            }
            i -= 1;
            if digits[i] == 9 {
                digits[i] = 0;
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let int_len = digits.len() - decimals;
    let mut out = String::new();
    if v.is_sign_negative() && digits.iter().any(|d| *d != 0) {
        out.push('-');
    }
    for d in &digits[..int_len] {
        out.push((b'0' + d) as char);
    }
    if decimals > 0 {
        out.push('.');
        for d in &digits[int_len..] {
            out.push((b'0' + d) as char);
        }
    }
    out
}

/// Table.Cell: a value with its attributes (a row cell inherits its
/// column header's).
#[derive(Clone, Debug)]
pub struct Cell {
    pub value: Value,
    pub attr: BTreeMap<String, String>,
}

/// common.Table
#[derive(Default)]
pub struct Table {
    headers: Vec<Cell>,
    rows: Vec<Vec<Cell>>,
    current: Option<Vec<Cell>>,
    in_headers: bool,
    with_time: bool,
}

/// Table.EPOCH, Table.TIMESTAMP
const EPOCH: &str = "epoch";
const TIMESTAMP: &str = "timestamp";

impl Table {
    pub fn new() -> Table {
        Table::default()
    }

    pub fn start_headers(&mut self) -> &mut Self {
        self.in_headers = true;
        self.current = Some(Vec::new());
        self
    }

    pub fn start_headers_with_timestamp(&mut self) -> &mut Self {
        self.start_headers();
        self.with_time = true;
        self.add_cell_attr(EPOCH, "alias:t,time;desc:seconds since 1970-01-01 00:00:00");
        self.add_cell_attr(TIMESTAMP, "alias:ts,hms,hhmmss;desc:time in HH:MM:SS");
        self
    }

    pub fn end_headers(&mut self) -> &mut Self {
        let cells = self.current.take().expect("headers started");
        assert!(!cells.is_empty(), "no headers added...");
        self.in_headers = false;
        self.headers = cells;
        self
    }

    pub fn start_row(&mut self) -> &mut Self {
        assert!(!self.headers.is_empty(), "no headers added...");
        self.current = Some(Vec::with_capacity(self.headers.len()));
        if self.with_time {
            let millis = es_index::shard::now_millis();
            self.add_cell(Value::Long(millis.div_euclid(1000)));
            self.add_cell(Value::Str(hh_mm_ss(millis)));
        }
        self
    }

    pub fn end_row(&mut self) -> &mut Self {
        let cells = self.current.take().expect("row started");
        assert_eq!(cells.len(), self.headers.len(), "mismatch on number of cells in a row compared to header");
        self.rows.push(cells);
        self
    }

    pub fn add_cell(&mut self, value: impl Into<Value>) -> &mut Self {
        self.add_cell_attr(value, "")
    }

    /// addCell(value, attributes): `key:value` pairs separated by `;`
    /// over the header's attributes.
    pub fn add_cell_attr(&mut self, value: impl Into<Value>, attributes: &str) -> &mut Self {
        let in_headers = self.in_headers;
        let index = self.current.as_ref().expect("block started").len();
        let mut attr = if in_headers { BTreeMap::new() } else { self.headers[index].attr.clone() };
        assert!(in_headers || index < self.headers.len(), "can't add more cells to a row than the header");
        for pair in attributes.split(';').filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once(':').expect("attribute key:value");
            attr.insert(k.to_string(), v.to_string());
        }
        self.current.as_mut().expect("block started").push(Cell { value: value.into(), attr });
        self
    }

    fn header_name(&self, i: usize) -> String {
        self.headers[i].value.to_java_string().unwrap_or_default()
    }

    fn column(&self, name: &str) -> Option<usize> {
        (0..self.headers.len()).find(|i| self.header_name(*i) == name)
    }

    /// getAliasMap: each alias, and each name, to its column's name.
    fn alias_map(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for i in 0..self.headers.len() {
            let name = self.header_name(i);
            if let Some(aliases) = self.headers[i].attr.get("alias") {
                for alias in split_string_by_comma(aliases) {
                    out.insert(alias, name.clone());
                }
            }
            out.insert(name.clone(), name);
        }
        out
    }
}

/// Table's timestamp column: HH:mm:ss in UTC.
fn hh_mm_ss(millis: i64) -> String {
    let secs = millis.div_euclid(1000).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// String.length(): UTF-16 code units.
fn java_len(s: &str) -> i32 {
    s.encode_utf16().count() as i32
}

/// RestTable.DisplayHeader: a column, and the name it is shown under.
struct DisplayHeader {
    column: usize,
    display: String,
}

/// RestTable.renderValue: sizes and times in the `bytes` and `time`
/// units when given.
fn render_value(req: &RestRequest, value: &Value) -> Option<String> {
    match value {
        Value::Bytes(bytes) => {
            let b = *bytes;
            let k = 1024i64;
            Some(match req.peek_param("bytes").as_deref() {
                Some("b") => b.to_string(),
                Some("k" | "kb") => (b / k).to_string(),
                Some("m" | "mb") => (b / k.pow(2)).to_string(),
                Some("g" | "gb") => (b / k.pow(3)).to_string(),
                Some("t" | "tb") => (b / k.pow(4)).to_string(),
                Some("p" | "pb") => (b / k.pow(5)).to_string(),
                _ => return value.to_java_string(),
            })
        }
        Value::Time { duration, nanos_per_unit } => {
            let nanos = Value::nanos(*duration, *nanos_per_unit);
            // TimeUnit conversions from the value's own unit truncate
            let from = |per: i64| -> i64 {
                if *nanos_per_unit >= per {
                    (*duration as i128 * (*nanos_per_unit / per) as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64
                } else {
                    duration / (per / nanos_per_unit)
                }
            };
            Some(match req.peek_param("time").as_deref() {
                Some("nanos") => nanos.to_string(),
                Some("micros") => from(1_000).to_string(),
                Some("ms") => from(1_000_000).to_string(),
                Some("s") => from(1_000_000_000).to_string(),
                Some("m") => from(60_000_000_000).to_string(),
                Some("h") => from(3_600_000_000_000).to_string(),
                Some("d") => from(86_400_000_000_000).to_string(),
                _ => return value.to_java_string(),
            })
        }
        _ => value.to_java_string(),
    }
}

/// RestTable.checkOutputTimestamp
fn check_output_timestamp(req: &RestRequest, name: &str) -> Result<bool, EsException> {
    if name == TIMESTAMP || name == EPOCH {
        bool_param(req, "ts", true)
    } else {
        Ok(true)
    }
}

/// RestRequest.paramAsBoolean without consuming (the response
/// parameters are consumed up front).
fn bool_param(req: &RestRequest, key: &str, default: bool) -> Result<bool, EsException> {
    match req.peek_param(key) {
        Some(v) if v.is_empty() => Ok(true),
        Some(v) => crate::rest::parse_boolean(&v),
        None => Ok(default),
    }
}

/// Regex.isSimpleMatchPattern
fn is_simple_match_pattern(s: &str) -> bool {
    s.contains('*')
}

/// RestTable.expandHeadersFromRequest: the `h` names, patterns expanded
/// to the columns they match (by name or alias), each column once.
fn expand_headers(table: &Table, h: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    for header in split_string_by_comma(h) {
        if is_simple_match_pattern(&header) {
            for i in 0..table.headers.len() {
                let name = table.header_name(i);
                if es_data::glob::glob_match(&header, &name) {
                    add(name);
                } else if let Some(aliases) = table.headers[i].attr.get("alias") {
                    if split_string_by_comma(aliases).iter().any(|a| es_data::glob::glob_match(&header, a)) {
                        add(name);
                    }
                }
            }
        } else {
            add(header);
        }
    }
    out
}

/// RestTable.buildDisplayHeaders
fn display_headers(table: &Table, req: &RestRequest) -> Result<Vec<DisplayHeader>, EsException> {
    let mut display = Vec::new();
    if let Some(h) = req.peek_param("h") {
        for possibility in expand_headers(table, &h) {
            let mut found: Option<DisplayHeader> =
                table.column(&possibility).map(|column| DisplayHeader { column, display: possibility.clone() });
            if found.is_none() {
                // the last column whose aliases name it
                for (i, header) in table.headers.iter().enumerate() {
                    if let Some(aliases) = header.attr.get("alias") {
                        if split_string_by_comma(aliases).iter().any(|a| *a == possibility) {
                            found = Some(DisplayHeader { column: i, display: possibility.clone() });
                        }
                    }
                }
            }
            let Some(header) = found else { continue };
            if !check_output_timestamp(req, &table.header_name(header.column))? {
                continue;
            }
            let name = table.header_name(header.column);
            let sibling_flag = table.headers[header.column].attr.get("sibling").cloned();
            let shown = header.display.clone();
            display.push(header);
            // the accompanying sibling column, when its flag is set
            if let Some(flag) = sibling_flag {
                if let Some(c) = table.column(&format!("{flag}.{name}")) {
                    if bool_param(req, &flag, false)? {
                        display.push(DisplayHeader { column: c, display: format!("{flag}.{shown}") });
                    }
                }
            }
        }
    } else {
        for i in 0..table.headers.len() {
            let default = match table.headers[i].attr.get("default") {
                // Booleans.parseBoolean(d, true)
                Some(d) => crate::rest::parse_boolean(d)?,
                None => true,
            };
            let name = table.header_name(i);
            if default && check_output_timestamp(req, &name)? {
                display.push(DisplayHeader { column: i, display: name });
            }
        }
    }
    Ok(display)
}

/// TableIndexComparator.compareCell
fn compare_cell(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        _ if a.class() == b.class() => match (a, b) {
            (Value::Str(x), Value::Str(y)) => x.encode_utf16().cmp(y.encode_utf16()),
            (Value::Int(x), Value::Int(y)) => x.cmp(y),
            (Value::Long(x), Value::Long(y)) => x.cmp(y),
            (Value::Double(x), Value::Double(y)) => java_double_compare(*x, *y),
            (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
            (Value::Bytes(x), Value::Bytes(y)) => x.cmp(y),
            // TimeValue.compareTo: the nanoseconds as doubles
            (Value::Time { duration: d1, nanos_per_unit: n1 }, Value::Time { duration: d2, nanos_per_unit: n2 }) => {
                java_double_compare(*d1 as f64 * *n1 as f64, *d2 as f64 * *n2 as f64)
            }
            (Value::Formatted(_, x), Value::Formatted(_, y)) => java_double_compare(*x, *y),
            (Value::Enum { ordinal: x, .. }, Value::Enum { ordinal: y, .. }) => x.cmp(y),
            _ => unreachable!("same class"),
        },
        _ => {
            let (x, y) = (a.to_java_string().unwrap_or_default(), b.to_java_string().unwrap_or_default());
            x.encode_utf16().cmp(y.encode_utf16())
        }
    }
}

/// Double.compare
fn java_double_compare(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

/// RestTable.getRowOrder: the rows sorted by the `s` columns (stable).
fn row_order(table: &Table, req: &RestRequest) -> Result<Vec<usize>, EsException> {
    let mut order: Vec<usize> = (0..table.rows.len()).collect();
    let Some(s) = req.peek_param("s") else { return Ok(order) };
    let aliases = table.alias_map();
    let mut ordering: Vec<(usize, bool)> = Vec::new();
    for column in split_string_by_comma(&s) {
        let (name, reverse) = if let Some(n) = column.strip_suffix(":desc") {
            (n, true)
        } else if let Some(n) = column.strip_suffix(":asc") {
            (n, false)
        } else {
            (column.as_str(), false)
        };
        match aliases.get(name).and_then(|n| table.column(n)) {
            Some(c) => ordering.push((c, reverse)),
            None => {
                return Err(EsException::illegal_argument(format!("Unable to sort by unknown sort key `{name}`")));
            }
        }
    }
    order.sort_by(|a, b| {
        for (c, reverse) in &ordering {
            let cmp = compare_cell(&table.rows[*a][*c].value, &table.rows[*b][*c].value);
            if cmp != Ordering::Equal {
                return if *reverse { cmp.reverse() } else { cmp };
            }
        }
        Ordering::Equal
    });
    Ok(order)
}

/// RestTable.pad: `width` columns, right-aligned when the cell says so;
/// the last column of a line gets no trailing spaces. The gap is a Java
/// byte, so a gap past 127 wraps negative and pads nothing.
fn pad(out: &mut String, value: Option<&str>, text_align: Option<&str>, width: i32, is_last: bool) {
    let length = value.map_or(0, java_len);
    let left_over = (width - length) as i8;
    if left_over > 0 && text_align == Some("right") {
        out.extend(std::iter::repeat_n(' ', left_over as usize));
        out.push_str(value.unwrap_or(""));
    } else {
        out.push_str(value.unwrap_or(""));
        if !is_last && left_over > 0 {
            out.extend(std::iter::repeat_n(' ', left_over as usize));
        }
    }
}

/// RestTable.getResponseContentType: the `format` parameter when given,
/// else the Accept header; None renders text.
fn response_content_type(req: &RestRequest) -> Option<XContentType> {
    if req.has_param("format") {
        return req.peek_param("format").and_then(|f| XContentType::from_format(&f));
    }
    req.media.accept.as_ref().and_then(XContentType::from_parsed)
}

/// RestTable.buildResponse
pub fn build_response(table: &Table, req: &RestRequest) -> Result<Response, EsException> {
    let order = row_order(table, req)?;
    let headers = display_headers(table, req)?;
    if response_content_type(req).is_some() {
        // buildXContentBuilder: every value as its rendered string
        let mut body = String::from("[");
        for (n, row) in order.iter().enumerate() {
            if n > 0 {
                body.push(',');
            }
            body.push('{');
            for (i, h) in headers.iter().enumerate() {
                if i > 0 {
                    body.push(',');
                }
                body.push_str(&string(&h.display));
                body.push(':');
                match render_value(req, &table.rows[*row][h.column].value) {
                    Some(v) => body.push_str(&string(&v)),
                    None => body.push_str("null"),
                }
            }
            body.push('}');
        }
        body.push(']');
        return Ok(Response::json(200, body));
    }
    // buildTextPlainResponse
    let verbose = bool_param(req, "v", false)?;
    let mut width = vec![0i32; headers.len()];
    if verbose {
        for (i, h) in headers.iter().enumerate() {
            width[i] = width[i].max(java_len(&h.display));
        }
    }
    for (i, h) in headers.iter().enumerate() {
        for row in &table.rows {
            let v = render_value(req, &row[h.column].value);
            width[i] = width[i].max(v.as_deref().map_or(0, java_len));
        }
    }
    let last = headers.len().saturating_sub(1);
    let mut out = String::new();
    if verbose {
        for (i, h) in headers.iter().enumerate() {
            let align = table.headers[h.column].attr.get("text-align").map(String::as_str);
            pad(&mut out, Some(&h.display), align, width[i], i == last);
            if i != last {
                out.push(' ');
            }
        }
        out.push('\n');
    }
    for row in order {
        for (i, h) in headers.iter().enumerate() {
            let cell = &table.rows[row][h.column];
            let v = render_value(req, &cell.value);
            pad(&mut out, v.as_deref(), cell.attr.get("text-align").map(String::as_str), width[i], i == last);
            if i != last {
                out.push(' ');
            }
        }
        out.push('\n');
    }
    Ok(text(out))
}

/// A text/plain response.
pub fn text(body: String) -> Response {
    let mut r = Response::json(200, body);
    r.headers.push(("content-type".to_string(), TEXT_CONTENT_TYPE.to_string()));
    r
}

/// AbstractCatAction.prepareRequest with `help`: each column's name,
/// aliases and description, left-aligned.
fn help_response(table: &Table, req: &RestRequest) -> Response {
    let columns: Vec<[String; 3]> = table
        .headers
        .iter()
        .map(|c| {
            [
                c.value.to_java_string().unwrap_or_default(),
                c.attr.get("alias").cloned().unwrap_or_default(),
                c.attr.get("desc").cloned().unwrap_or_else(|| "not available".to_string()),
            ]
        })
        .collect();
    let _ = req;
    let mut width = [0i32; 3];
    for c in &columns {
        for i in 0..3 {
            width[i] = width[i].max(java_len(&c[i]));
        }
    }
    let mut out = String::new();
    for c in &columns {
        pad(&mut out, Some(&c[0]), None, width[0], false);
        out.push_str(" | ");
        pad(&mut out, Some(&c[1]), None, width[1], false);
        out.push_str(" | ");
        pad(&mut out, Some(&c[2]), None, width[2], false);
        out.push('\n');
    }
    text(out)
}

/// AbstractCatAction.prepareRequest: the response parameters are the
/// handler's own (never unrecognized); `help` answers the columns,
/// otherwise the action runs.
pub fn cat_request(
    req: &RestRequest,
    table_with_header: impl Fn(&RestRequest) -> Table,
    run: impl FnOnce(&RestRequest) -> Result<Response, EsException>,
) -> Result<Response, EsException> {
    for p in RESPONSE_PARAMS {
        req.param(p);
    }
    if req.param_as_bool("help", false)? {
        req.finish_prepare()?;
        return Ok(help_response(&table_with_header(req), req));
    }
    run(req)
}

/// RestCatAction: GET /_cat lists the cat APIs, in the order the actions
/// are registered (ActionModule.initRestHandlers).
pub fn cat_listing(req: &RestRequest) -> Result<Response, EsException> {
    req.finish_prepare()?;
    let mut out = String::from("=^.^=\n");
    for line in CAT_DOCUMENTATION {
        out.push_str(line);
        out.push('\n');
    }
    // RestResponse(status, String): text/plain
    Ok(text(out))
}

/// Each cat action's documentation(), in registration order.
const CAT_DOCUMENTATION: &[&str] = &[
    "/_cat/allocation",
    "/_cat/shards",
    "/_cat/shards/{index}",
    "/_cat/master",
    "/_cat/nodes",
    "/_cat/tasks",
    "/_cat/indices",
    "/_cat/indices/{index}",
    "/_cat/segments",
    "/_cat/segments/{index}",
    "/_cat/count",
    "/_cat/count/{index}",
    "/_cat/recovery",
    "/_cat/recovery/{index}",
    "/_cat/health",
    "/_cat/pending_tasks",
    "/_cat/aliases",
    "/_cat/aliases/{alias}",
    "/_cat/thread_pool",
    "/_cat/thread_pool/{thread_pools}",
    "/_cat/circuit_breaker",
    "/_cat/circuit_breaker/{circuit_breaker_patterns}",
    "/_cat/plugins",
    "/_cat/fielddata",
    "/_cat/fielddata/{fields}",
    "/_cat/nodeattrs",
    "/_cat/repositories",
    "/_cat/snapshots/{repository}",
    "/_cat/templates",
    "/_cat/component_templates",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_fixed_rounds_half_up_on_the_exact_value() {
        assert_eq!(java_fixed(0.25, 1), "0.3");
        assert_eq!(java_fixed(0.35, 1), "0.3"); // 0.34999999999999997779...
        assert_eq!(java_fixed(100.0, 1), "100.0");
        assert_eq!(java_fixed(9.995, 2), "9.99"); // 9.9949999999999992184...
        assert_eq!(java_fixed(9.96, 1), "10.0");
        assert_eq!(java_fixed(-0.04, 1), "0.0");
        assert_eq!(java_fixed(2.0 / 3.0, 2), "0.67");
    }

    #[test]
    fn padding_gap_is_a_java_byte() {
        let mut out = String::new();
        pad(&mut out, Some("a"), None, 3, false);
        assert_eq!(out, "a  ");
        let mut out = String::new();
        pad(&mut out, Some("a"), Some("right"), 3, false);
        assert_eq!(out, "  a");
        // a gap of 199 is the byte -57: no padding
        let mut out = String::new();
        pad(&mut out, Some("a"), None, 200, false);
        assert_eq!(out, "a");
    }

    #[test]
    fn mixed_classes_compare_as_strings() {
        assert_eq!(compare_cell(&Value::Int(10), &Value::Int(9)), Ordering::Greater);
        assert_eq!(compare_cell(&Value::Int(10), &Value::Long(9)), Ordering::Less);
        assert_eq!(compare_cell(&Value::Null, &Value::Int(1)), Ordering::Less);
    }
}
