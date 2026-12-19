// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/SourceLoader.java (Synthetic, SyntheticLeaf)
//   server/src/main/java/org/elasticsearch/index/mapper/ObjectMapper.java (SyntheticSourceFieldLoader)
//   server/src/main/java/org/elasticsearch/index/mapper/CompositeSyntheticFieldLoader.java
//   server/src/main/java/org/elasticsearch/index/mapper/SortedNumericDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/SortedSetDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/StringStoredFieldFieldLoader.java
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (syntheticSourceMode, syntheticFieldLoader)
//   server/src/main/java/org/elasticsearch/index/mapper/{Keyword,Text,Number,Date,Boolean,Ip,Binary}FieldMapper.java
//     (syntheticSourceSupport and the loader layers each builds)
//   server/src/main/java/org/elasticsearch/index/fielddata/MultiValuedSortableBinaryDocValues.java (SeparateCount reading)
//   server/src/main/java/org/elasticsearch/index/mapper/Mapping.java (syntheticFieldLoader), DocCountFieldMapper.java
//     (SyntheticFieldLoader)
//
// Synthetic _source: an index with index.mapping.source.mode synthetic
// stores no _source; reads rebuild it from each field's doc values or
// stored fields, plus the values document parsing kept verbatim in
// _ignored_source. The rebuilt document lists each object's fields sorted
// by full path (String order), arrays of doc values in doc-values order
// (sorted, and deduplicated for keyword and ip), and a field with several
// values as an array.
//
// JVM artifacts: Elasticsearch's loaders are stateful objects fed by
// stored-field and doc-values iterators per leaf and reset after each
// document. Here a document's values are gathered first (DocView) and the
// loader tree renders it in one pass; nothing is kept between documents.
//
// This port reads indices of the current index version only (coalesced
// _ignored_source entries, separate-count binary doc values, fallback
// copies in stored fields), the only ones this node writes.

use std::collections::{BTreeMap, HashMap};

use core_codec_lucene::indexing_chain::{DocField, DocValue};
use core_codec_lucene::segment_writer::StoredW;
use core_codec_lucene::stored_fields::StoredValue;

use crate::date::DateFormatter;
use crate::ignored_source::{self, NameValue};
use crate::json;
use crate::mapping::{FieldMapping, FloatType, LeafKind, Mapper, Mapping, ObjectMapping, SourceKeepMode, SourceMode};
use crate::xcontent_data::{self, DecodeError};

/// IgnoreMalformedStoredValues.IGNORE_MALFORMED_FIELD_NAME_SUFFIX
pub const IGNORE_MALFORMED_SUFFIX: &str = "._ignore_malformed";
/// TextFamilyFieldType.FALLBACK_FIELD_NAME_SUFFIX: the copy of a value
/// synthetic source cannot rebuild otherwise
pub const FALLBACK_SUFFIX: &str = "._original";
/// MultiValuedBinaryDocValuesField.SeparateCount.COUNT_FIELD_SUFFIX
pub const COUNT_SUFFIX: &str = ".counts";
/// SourceFieldMapper.RECOVERY_SOURCE_SIZE_NAME
pub const RECOVERY_SOURCE_SIZE: &str = "_recovery_source_size";

/// The values of one document a synthetic source reads: stored fields in
/// document order, numeric doc values sorted (as SORTED_NUMERIC holds
/// them), sorted-set doc values sorted and unique, binary doc values.
#[derive(Debug, Default, Clone)]
pub struct DocView {
    pub stored: Vec<(String, StoredValue)>,
    pub numeric: HashMap<String, Vec<i64>>,
    pub sorted_set: HashMap<String, Vec<Vec<u8>>>,
    pub binary: HashMap<String, Vec<u8>>,
}

impl DocView {
    /// The view of a parsed document (TranslogDirectoryReader indexes a
    /// translog operation in memory for the realtime get of a synthetic
    /// source index: doc values come back sorted, sorted sets unique).
    pub fn from_fields(fields: &[DocField]) -> DocView {
        let mut v = DocView::default();
        for f in fields {
            if let Some(s) = &f.stored {
                let value = match s {
                    StoredW::Str(x) => StoredValue::Str(x.clone()),
                    StoredW::Bin(x) => StoredValue::Binary(x.clone()),
                    StoredW::Int(x) => StoredValue::Int(*x),
                    StoredW::Long(x) => StoredValue::Long(*x),
                    StoredW::Float(x) => StoredValue::Float(*x),
                    StoredW::Double(x) => StoredValue::Double(*x),
                };
                v.stored.push((f.name.clone(), value));
            }
            match &f.doc_value {
                Some(DocValue::Numeric(x) | DocValue::SortedNumeric(x)) => v.numeric.entry(f.name.clone()).or_default().push(*x),
                Some(DocValue::Sorted(b) | DocValue::SortedSet(b)) => v.sorted_set.entry(f.name.clone()).or_default().push(b.clone()),
                Some(DocValue::Binary(b)) => {
                    v.binary.insert(f.name.clone(), b.clone());
                }
                None => {}
            }
        }
        for values in v.numeric.values_mut() {
            values.sort_unstable();
        }
        for values in v.sorted_set.values_mut() {
            values.sort();
            values.dedup();
        }
        v
    }

    fn stored_values<'a>(&'a self, field: &'a str) -> impl Iterator<Item = &'a StoredValue> + 'a {
        self.stored.iter().filter(move |(n, _)| n == field).map(|(_, v)| v)
    }
}

/// Why a document's synthetic source cannot be built.
#[derive(Debug, Clone, PartialEq)]
pub enum SynthError {
    /// the index holds values this node cannot read yet
    Unsupported(String),
    /// the stored data does not decode
    Corrupt(String),
}

impl From<DecodeError> for SynthError {
    fn from(e: DecodeError) -> Self {
        match e {
            DecodeError::Unsupported(m) => SynthError::Unsupported(m),
            DecodeError::Invalid(m) => SynthError::Corrupt(m),
        }
    }
}

/// How a numeric doc value prints (NumberType.writeValue and friends).
#[derive(Debug, Clone, Copy)]
enum NumConv {
    Long,
    Double,
    Float,
    HalfFloat,
    Boolean,
    Date(&'static DateFormatter, crate::date::Resolution),
}

/// How a sorted-set doc value prints.
#[derive(Debug, Clone, Copy)]
enum SetConv {
    Utf8,
    /// IpFieldMapper.convert: InetAddresses.toAddrString of the 16 bytes
    Ip,
}

/// How a stored value prints.
#[derive(Debug, Clone, Copy)]
enum StoredConv {
    /// XContentBuilder.utf8Value of a BytesRef
    Utf8Bytes,
    /// a String (text values, value.toString())
    Text,
}

/// How a binary doc value prints.
#[derive(Debug, Clone, Copy)]
enum BinConv {
    /// XContentDataHelper.decodeAndWrite (ignore_malformed values)
    Decode,
}

/// CompositeSyntheticFieldLoader.Layer
#[derive(Debug, Clone)]
enum Layer {
    SortedNumeric { field: String, conv: NumConv },
    SortedSet { field: String, conv: SetConv },
    Stored { field: String, conv: StoredConv },
    /// BinaryDocValuesSyntheticFieldLoaderLayer over SeparateCount values
    Binary { field: String, conv: BinConv },
}

impl Layer {
    fn values(&self, doc: &DocView) -> Result<Vec<String>, SynthError> {
        Ok(match self {
            Layer::SortedNumeric { field, conv } => match doc.numeric.get(field) {
                Some(values) => values.iter().map(|&v| num_text(*conv, v)).collect::<Result<_, _>>()?,
                None => Vec::new(),
            },
            Layer::SortedSet { field, conv } => match doc.sorted_set.get(field) {
                Some(values) => values.iter().map(|v| set_text(*conv, v)).collect::<Result<_, _>>()?,
                None => Vec::new(),
            },
            Layer::Stored { field, conv } => doc.stored_values(field).map(|v| stored_text(*conv, v)).collect(),
            Layer::Binary { field, conv } => match doc.binary.get(field) {
                Some(raw) => {
                    let count = doc.numeric.get(&format!("{field}{COUNT_SUFFIX}")).and_then(|c| c.first().copied()).unwrap_or(1);
                    separate_count_values(raw, count)?
                        .into_iter()
                        .map(|v| match conv {
                            BinConv::Decode => {
                                let mut out = String::new();
                                xcontent_data::decode_and_write(&mut out, v)?;
                                Ok(out)
                            }
                        })
                        .collect::<Result<_, SynthError>>()?
                }
                None => Vec::new(),
            },
        })
    }
}

/// MultiValuedSortableBinaryDocValues.from: a SeparateCount value is the
/// raw bytes when the document has one value, else each value prefixed
/// with its vInt length.
fn separate_count_values(raw: &[u8], count: i64) -> Result<Vec<&[u8]>, SynthError> {
    if count == 1 {
        return Ok(vec![raw]);
    }
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < raw.len() {
        let len = read_vint(raw, &mut pos).ok_or_else(|| SynthError::Corrupt("truncated binary doc value".into()))? as usize;
        out.push(raw.get(pos..pos + len).ok_or_else(|| SynthError::Corrupt("truncated binary doc value".into()))?);
        pos += len;
    }
    Ok(out)
}

fn read_vint(b: &[u8], pos: &mut usize) -> Option<u32> {
    let mut v = 0u32;
    for shift in (0..35).step_by(7) {
        let byte = *b.get(*pos)?;
        *pos += 1;
        v |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

fn num_text(conv: NumConv, v: i64) -> Result<String, SynthError> {
    use core_codec_lucene::segment_writer::{sortable_int_to_float, sortable_long_to_double};
    Ok(match conv {
        NumConv::Long => v.to_string(),
        NumConv::Double => double_text(sortable_long_to_double(v)),
        NumConv::Float => float_text(sortable_int_to_float(v as i32)),
        NumConv::HalfFloat => float_text(core_codec_lucene::half_float::sortable_short_to_half_float(v as i16)),
        NumConv::Boolean => (v == 1).to_string(),
        // DateFieldType.format: Resolution.toInstant, then the formatter
        NumConv::Date(f, resolution) => {
            let (seconds, nanos) = resolution.to_instant(v).map_err(|_| {
                SynthError::Unsupported(format!(
                    "a [date_nanos] value before the epoch ([{v}] nanoseconds) in a synthetic _source is not supported yet"
                ))
            })?;
            json::string(&f.format_instant(seconds, nanos).map_err(SynthError::Unsupported)?)
        }
    })
}

/// Jackson's writeNumber(double): Double.toString, a non-finite value quoted.
fn double_text(d: f64) -> String {
    let t = crate::java_fmt::java_double(d);
    if d.is_finite() {
        t
    } else {
        json::string(&t)
    }
}

fn float_text(f: f32) -> String {
    let t = crate::java_fmt::java_float(f);
    if f.is_finite() {
        t
    } else {
        json::string(&t)
    }
}

fn set_text(conv: SetConv, v: &[u8]) -> Result<String, SynthError> {
    Ok(match conv {
        SetConv::Utf8 => json::string(&String::from_utf8_lossy(v)),
        SetConv::Ip => {
            let bytes: [u8; 16] = v.try_into().map_err(|_| SynthError::Corrupt(format!("an ip doc value of {} bytes", v.len())))?;
            json::string(&crate::inet::to_addr_string(crate::inet::Addr::decode(&bytes)))
        }
    })
}

fn stored_text(conv: StoredConv, v: &StoredValue) -> String {
    match (conv, v) {
        (_, StoredValue::Binary(b)) => json::string(&String::from_utf8_lossy(b)),
        (_, StoredValue::Str(s)) => json::string(s),
        (StoredConv::Utf8Bytes | StoredConv::Text, StoredValue::Int(i)) => json::string(&i.to_string()),
        (StoredConv::Utf8Bytes | StoredConv::Text, StoredValue::Long(i)) => json::string(&i.to_string()),
        (StoredConv::Utf8Bytes | StoredConv::Text, StoredValue::Float(f)) => json::string(&crate::java_fmt::java_float(*f)),
        (StoredConv::Utf8Bytes | StoredConv::Text, StoredValue::Double(f)) => json::string(&crate::java_fmt::java_double(*f)),
    }
}

/// A field's loader: CompositeSyntheticFieldLoader (and
/// StringStoredFieldFieldLoader, which writes the same way), or the
/// binary field's loader over its CustomBinaryDocValuesField.
#[derive(Debug, Clone)]
enum FieldLoader {
    Composite { leaf: String, full: String, layers: Vec<Layer> },
    CustomBinary { leaf: String, full: String },
}

impl FieldLoader {
    fn full(&self) -> &str {
        match self {
            FieldLoader::Composite { full, .. } | FieldLoader::CustomBinary { full, .. } => full,
        }
    }

    /// `"leaf":value` (one value) or `"leaf":[...]`; None without values.
    fn render(&self, doc: &DocView) -> Result<Option<String>, SynthError> {
        let (leaf, values) = match self {
            FieldLoader::Composite { leaf, layers, .. } => {
                let mut values = Vec::new();
                for layer in layers {
                    values.extend(layer.values(doc)?);
                }
                (leaf, values)
            }
            FieldLoader::CustomBinary { leaf, full } => {
                let Some(raw) = doc.binary.get(full) else {
                    return Ok(None);
                };
                // [vInt count][(vInt length, bytes)*], each value base64
                let corrupt = || SynthError::Corrupt(format!("binary doc value of [{full}]"));
                let mut pos = 0;
                let count = read_vint(raw, &mut pos).ok_or_else(corrupt)?;
                let mut values = Vec::new();
                for _ in 0..count {
                    let len = read_vint(raw, &mut pos).ok_or_else(corrupt)? as usize;
                    let bytes = raw.get(pos..pos + len).ok_or_else(corrupt)?;
                    pos += len;
                    values.push(json::string(&xcontent_data::base64(bytes)));
                }
                (leaf, values)
            }
        };
        Ok(match values.len() {
            0 => None,
            1 => Some(format!("{}:{}", json::string(leaf), values[0])),
            _ => Some(format!("{}:[{}]", json::string(leaf), values.join(","))),
        })
    }
}

/// ObjectMapper.SyntheticSourceFieldLoader
#[derive(Debug, Clone)]
struct ObjectLoader {
    /// the key of the object's ignored values (`_doc` for the root)
    full: String,
    leaf: String,
    is_root: bool,
    enabled: bool,
    /// sorted by full path (String order)
    children: Vec<Child>,
}

#[derive(Debug, Clone)]
enum Child {
    Object(ObjectLoader),
    Field(FieldLoader),
}

impl Child {
    fn full(&self) -> &str {
        match self {
            Child::Object(o) => &o.full,
            Child::Field(f) => f.full(),
        }
    }

    fn render(&self, doc: &DocView, ignored: &mut HashMap<String, Vec<NameValue>>) -> Result<Option<String>, SynthError> {
        match self {
            Child::Object(o) => o.render(doc, ignored),
            Child::Field(f) => f.render(doc),
        }
    }
}

/// String.compareTo order
fn java_key(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

impl ObjectLoader {
    /// setIgnoredValues + prepare + write: the object written as
    /// `"leaf":{...}` (the root as `{...}`), None when nothing in it has a
    /// value.
    fn render(&self, doc: &DocView, ignored: &mut HashMap<String, Vec<NameValue>>) -> Result<Option<String>, SynthError> {
        let own = ignored.remove(&self.full).unwrap_or_default();
        // a disabled root's whole source is its single ignored value
        if self.is_root && !self.enabled {
            let Some(value) = own.first().filter(|v| v.has_value()) else {
                return Ok(None);
            };
            let mut out = String::new();
            xcontent_data::decode_and_write(&mut out, &value.value)?;
            return Ok(Some(out));
        }
        let mut written: Vec<String> = Vec::new();
        if own.is_empty() {
            // fields already in name order: no merge needed
            for child in &self.children {
                if let Some(text) = child.render(doc, ignored)? {
                    written.push(text);
                }
            }
        } else {
            enum Writer<'a> {
                Ignored { leaf: String, parts: Vec<&'a [u8]> },
                Rendered(Option<String>),
            }
            let mut writers: BTreeMap<Vec<u16>, Writer> = BTreeMap::new();
            for nv in &own {
                match writers.entry(java_key(&nv.name)).or_insert_with(|| Writer::Ignored { leaf: nv.field_name(), parts: Vec::new() }) {
                    Writer::Ignored { parts, .. } => {
                        if nv.has_value() {
                            parts.push(&nv.value);
                        }
                    }
                    Writer::Rendered(_) => unreachable!("ignored values come first"),
                }
            }
            for child in &self.children {
                let key = java_key(child.full());
                // a field whose source is kept as ignored source is not
                // written twice (its loader is reset)
                if writers.contains_key(&key) {
                    // descendants' ignored values still belong to them
                    if let Child::Object(o) = child {
                        o.discard(ignored);
                    }
                    continue;
                }
                let text = child.render(doc, ignored)?;
                if text.is_some() {
                    writers.insert(key, Writer::Rendered(text));
                }
            }
            for writer in writers.into_values() {
                match writer {
                    Writer::Ignored { leaf, parts } => {
                        if let Some(text) = xcontent_data::write_merged(&leaf, &parts)? {
                            written.push(text);
                        }
                    }
                    Writer::Rendered(Some(text)) => written.push(text),
                    Writer::Rendered(None) => {}
                }
            }
            // an object whose ignored values are all void placeholders and
            // whose fields hold nothing has no value
            if written.is_empty() && !own.iter().any(NameValue::has_value) {
                return Ok(None);
            }
        }
        if written.is_empty() && own.is_empty() {
            return Ok(None);
        }
        let body = format!("{{{}}}", written.join(","));
        Ok(Some(if self.is_root { body } else { format!("{}:{body}", json::string(&self.leaf)) }))
    }

    /// The ignored values of this object and the objects below it, taken
    /// out of the document's map without being written.
    fn discard(&self, ignored: &mut HashMap<String, Vec<NameValue>>) {
        ignored.remove(&self.full);
        for child in &self.children {
            if let Child::Object(o) = child {
                o.discard(ignored);
            }
        }
    }
}

/// The synthetic source loader of a mapping (Mapping.syntheticFieldLoader).
#[derive(Debug, Clone)]
pub struct SyntheticSource {
    root: ObjectLoader,
}

/// What a mapping's synthetic source support is for one field
/// (FieldMapper.SyntheticSourceMode).
enum Support {
    /// the field's values are kept in _ignored_source by document parsing
    Fallback,
    Native(FieldLoader),
}

fn leaf_name(full: &str) -> &str {
    full.rsplit('.').next().unwrap_or(full)
}

/// syntheticSourceSupport of a (top-level) field mapper, or why this node
/// cannot rebuild it yet.
fn field_support(f: &FieldMapping) -> Result<Support, String> {
    let full = f.full_path.clone();
    let leaf = leaf_name(&full).to_string();
    let composite = |layers: Vec<Layer>| Ok(Support::Native(FieldLoader::Composite { leaf: leaf.clone(), full: full.clone(), layers }));
    let malformed = |on: bool| -> Vec<Layer> {
        if on {
            vec![Layer::Binary { field: format!("{full}{IGNORE_MALFORMED_SUFFIX}"), conv: BinConv::Decode }]
        } else {
            Vec::new()
        }
    };
    let numeric = |conv: NumConv, ignore_malformed: bool| -> Result<Support, String> {
        if !f.doc_values {
            return Ok(Support::Fallback);
        }
        let mut layers = vec![Layer::SortedNumeric { field: full.clone(), conv }];
        layers.extend(malformed(ignore_malformed));
        composite(layers)
    };
    match &f.kind {
        LeafKind::Keyword { .. } => match keyword_layers(f) {
            Some(layers) => composite(layers),
            None => Ok(Support::Fallback),
        },
        LeafKind::Text { .. } => {
            if f.store {
                return composite(vec![Layer::Stored { field: full.clone(), conv: StoredConv::Text }]);
            }
            // the fallback copy this field keeps, then the delegate's values
            let mut layers = vec![Layer::Stored { field: format!("{full}{FALLBACK_SUFFIX}"), conv: StoredConv::Text }];
            if let Some(kwd) = text_delegate(f) {
                layers.extend(keyword_layers(kwd).expect("a delegate keeps its values"));
            }
            composite(layers)
        }
        LeafKind::Number { ignore_malformed, .. } => numeric(NumConv::Long, *ignore_malformed),
        LeafKind::FloatingPoint { ty, ignore_malformed, .. } => numeric(
            match ty {
                FloatType::Double => NumConv::Double,
                FloatType::Float => NumConv::Float,
                FloatType::HalfFloat => NumConv::HalfFloat,
            },
            *ignore_malformed,
        ),
        LeafKind::Date { resolution, ignore_malformed, formatter, .. } => {
            numeric(NumConv::Date(formatter, *resolution), *ignore_malformed)
        }
        LeafKind::Boolean { .. } => numeric(NumConv::Boolean, false),
        LeafKind::Ip { ignore_malformed, .. } => {
            if !f.doc_values {
                return Ok(Support::Fallback);
            }
            let mut layers = vec![Layer::SortedSet { field: full.clone(), conv: SetConv::Ip }];
            layers.extend(malformed(*ignore_malformed));
            composite(layers)
        }
        LeafKind::Binary => {
            if f.doc_values {
                Ok(Support::Native(FieldLoader::CustomBinary { leaf, full }))
            } else {
                Ok(Support::Fallback)
            }
        }
        LeafKind::GeoPoint { .. } if !f.doc_values => Ok(Support::Fallback),
        LeafKind::GeoPoint { .. } => Err(format!("synthetic _source of [geo_point] field [{full}] with doc values is not supported yet")),
        LeafKind::DenseVector(_) => Err(format!("synthetic _source of [dense_vector] field [{full}] is not supported yet")),
    }
}

/// KeywordFieldMapper.syntheticFieldLoaderLayers, None when the field
/// keeps its values neither stored nor in doc values (FALLBACK).
fn keyword_layers(f: &FieldMapping) -> Option<Vec<Layer>> {
    let LeafKind::Keyword { ignore_above, .. } = &f.kind else {
        return None;
    };
    let full = &f.full_path;
    let mut layers = if f.store {
        vec![Layer::Stored { field: full.clone(), conv: StoredConv::Utf8Bytes }]
    } else if f.doc_values {
        vec![Layer::SortedSet { field: full.clone(), conv: SetConv::Utf8 }]
    } else {
        return None;
    };
    // IgnoreAbove.valuesPotentiallyIgnored: values over ignore_above keep
    // a stored copy
    if ignore_above.is_some_and(|n| n != i32::MAX as usize) {
        layers.push(Layer::Stored { field: format!("{full}{FALLBACK_SUFFIX}"), conv: StoredConv::Utf8Bytes });
    }
    Some(layers)
}

/// TextFieldMapper.SyntheticSourceHelper.getKeywordFieldMapperForSyntheticSource:
/// the first keyword multi-field that keeps its values (doc values or
/// stored).
pub fn text_delegate(f: &FieldMapping) -> Option<&FieldMapping> {
    f.multi_fields.iter().find(|m| matches!(m.kind, LeafKind::Keyword { .. }) && (m.doc_values || m.store))
}

/// FieldMapper.syntheticSourceMode() == FALLBACK: every value of the field
/// goes to _ignored_source.
pub fn is_fallback(f: &FieldMapping) -> bool {
    matches!(field_support(f), Ok(Support::Fallback))
}

fn object_loader(o: &ObjectMapping, is_root: bool) -> Result<ObjectLoader, String> {
    let mut children = Vec::new();
    for m in o.properties.values() {
        match m {
            Mapper::Object(child) => children.push(Child::Object(object_loader(child, false)?)),
            Mapper::Leaf(f) => match field_support(f)? {
                Support::Native(loader) => children.push(Child::Field(loader)),
                // FALLBACK fields have no loader (NOTHING)
                Support::Fallback => {}
            },
        }
    }
    if is_root {
        // Mapping.syntheticFieldLoader: the metadata mappers sit among the
        // root's fields; DocCountFieldMapper's is the one that writes a
        // value (its numeric doc value, as a long)
        let field = crate::document::DOC_COUNT.to_string();
        let layers = vec![Layer::SortedNumeric { field: field.clone(), conv: NumConv::Long }];
        children.push(Child::Field(FieldLoader::Composite { leaf: field.clone(), full: field, layers }));
    }
    children.sort_by_key(|c| java_key(c.full()));
    Ok(ObjectLoader {
        full: if is_root { "_doc".into() } else { o.full_path.clone() },
        leaf: leaf_name(&o.full_path).to_string(),
        is_root,
        enabled: o.enabled,
        children,
    })
}

/// Why this node cannot serve a mapping under synthetic source yet (the
/// feature_not_supported reason).
pub fn unsupported_reason(mapping: &Mapping) -> Option<String> {
    fn walk(o: &ObjectMapping, keep_default: SourceKeepMode) -> Option<String> {
        // the nested documents' values are read by a loader of their own
        // (SourceLoader.SyntheticFieldLoader of NestedObjectMapper)
        if o.is_nested() {
            return Some(format!("synthetic _source with the nested object [{}] is not supported yet", o.full_path));
        }
        if o.source_keep.unwrap_or(keep_default) == SourceKeepMode::Arrays && !o.full_path.is_empty() {
            return Some(format!("[synthetic_source_keep: arrays] on object [{}] is not supported yet", o.full_path));
        }
        for m in o.properties.values() {
            match m {
                Mapper::Object(child) => {
                    if let Some(reason) = walk(child, keep_default) {
                        return Some(reason);
                    }
                }
                Mapper::Leaf(f) => {
                    if f.source_keep.unwrap_or(keep_default) == SourceKeepMode::Arrays {
                        return Some(format!("[synthetic_source_keep: arrays] on field [{}] is not supported yet", f.full_path));
                    }
                    if let Err(reason) = field_support(f) {
                        return Some(reason);
                    }
                }
            }
        }
        None
    }
    if mapping.source.mode != SourceMode::Synthetic {
        return None;
    }
    walk(&mapping.root, mapping.source.keep)
}

impl SyntheticSource {
    /// The loader of a synthetic source mapping (unsupported_reason says
    /// why one cannot be built).
    pub fn new(mapping: &Mapping) -> Result<SyntheticSource, String> {
        if let Some(reason) = unsupported_reason(mapping) {
            return Err(reason);
        }
        Ok(SyntheticSource { root: object_loader(&mapping.root, true)? })
    }

    /// SyntheticLeaf.write: the document's source as JSON.
    pub fn synthesize(&self, doc: &DocView) -> Result<Vec<u8>, SynthError> {
        // IgnoredSourceFormat.loadIgnoredFields: by parent object
        let mut ignored: HashMap<String, Vec<NameValue>> = HashMap::new();
        for value in doc.stored_values(ignored_source::NAME) {
            let StoredValue::Binary(bytes) = value else {
                return Err(SynthError::Corrupt("an _ignored_source value that is not binary".into()));
            };
            for nv in ignored_source::Format::CoalescedSingle.read(bytes).map_err(SynthError::Corrupt)? {
                ignored.entry(nv.parent_field_name()).or_default().push(nv);
            }
        }
        Ok(match self.root.render(doc, &mut ignored)? {
            Some(text) => text.into_bytes(),
            None => b"{}".to_vec(),
        })
    }

    /// The doc values columns the loader reads (numeric, sorted-set and
    /// binary field names).
    pub fn doc_values_fields(&self) -> (Vec<String>, Vec<String>, Vec<String>) {
        fn walk(o: &ObjectLoader, out: &mut (Vec<String>, Vec<String>, Vec<String>)) {
            for c in &o.children {
                match c {
                    Child::Object(child) => walk(child, out),
                    Child::Field(FieldLoader::CustomBinary { full, .. }) => out.2.push(full.clone()),
                    Child::Field(FieldLoader::Composite { layers, .. }) => {
                        for l in layers {
                            match l {
                                Layer::SortedNumeric { field, .. } => out.0.push(field.clone()),
                                Layer::SortedSet { field, .. } => out.1.push(field.clone()),
                                Layer::Binary { field, .. } => {
                                    out.2.push(field.clone());
                                    out.0.push(format!("{field}{COUNT_SUFFIX}"));
                                }
                                Layer::Stored { .. } => {}
                            }
                        }
                    }
                }
            }
        }
        let mut out = (Vec::new(), Vec::new(), Vec::new());
        walk(&self.root, &mut out);
        out
    }
}

/// The doc values of a segment a synthetic source loader reads, by doc.
#[derive(Debug, Default)]
pub struct SegmentColumns {
    numeric: Vec<(String, Vec<Vec<i64>>)>,
    sorted_set: Vec<(String, Vec<Vec<u64>>, Vec<Vec<u8>>)>,
    binary: Vec<(String, Vec<Option<Vec<u8>>>)>,
}

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

impl SegmentColumns {
    pub fn load(loader: &SyntheticSource, seg: &core_codec_lucene::reader::SegmentHandle) -> Result<SegmentColumns, BoxErr> {
        let (numeric, sorted_set, binary) = loader.doc_values_fields();
        let mut out = SegmentColumns::default();
        for name in numeric {
            if let Some(col) = seg.numeric_dv_by_doc(&name)? {
                out.numeric.push((name, col));
            }
        }
        for name in sorted_set {
            if let Some((ords, terms)) = seg.ordinal_dv_by_doc(&name)? {
                out.sorted_set.push((name, ords, terms));
            }
        }
        for name in binary {
            if let Some(col) = seg.binary_dv_by_doc(&name)? {
                out.binary.push((name, col));
            }
        }
        Ok(out)
    }

    /// The synthetic source of document `doc` from its stored fields as the
    /// segment holds them (`fields`: the segment's field infos).
    pub fn source_of(
        &self,
        loader: &SyntheticSource,
        doc: usize,
        stored: &[core_codec_lucene::stored_fields::StoredField],
        fields: &[core_codec_lucene::field_infos::FieldInfo],
    ) -> Result<Vec<u8>, SynthError> {
        let stored = stored
            .iter()
            .filter_map(|sf| {
                let name = &fields.iter().find(|f| f.number == sf.field_number)?.name;
                Some((name.clone(), sf.value.clone()))
            })
            .collect();
        loader.synthesize(&self.view(doc, stored))
    }

    /// The view of document `doc` with its stored fields.
    pub fn view(&self, doc: usize, stored: Vec<(String, StoredValue)>) -> DocView {
        let mut v = DocView { stored, ..DocView::default() };
        for (name, col) in &self.numeric {
            if let Some(values) = col.get(doc).filter(|x| !x.is_empty()) {
                let mut values = values.clone();
                values.sort_unstable();
                v.numeric.insert(name.clone(), values);
            }
        }
        for (name, ords, terms) in &self.sorted_set {
            if let Some(o) = ords.get(doc).filter(|x| !x.is_empty()) {
                v.sorted_set.insert(name.clone(), o.iter().map(|&i| terms[i as usize].clone()).collect());
            }
        }
        for (name, col) in &self.binary {
            if let Some(Some(b)) = col.get(doc) {
                v.binary.insert(name.clone(), b.clone());
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{parse_document, SeqNos};
    use crate::mapping::SourceConfig;

    fn synthetic(mapping: serde_json::Value) -> Mapping {
        let mut m = Mapping::parse(&mapping).unwrap();
        m.source = SourceConfig { mode: SourceMode::Synthetic, keep: SourceKeepMode::None, synthetic_recovery: true };
        m
    }

    fn round_trip(m: &Mapping, doc: &str) -> String {
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(m, "1", doc.as_bytes(), &seq).unwrap();
        let loader = SyntheticSource::new(m).unwrap();
        String::from_utf8(loader.synthesize(&DocView::from_fields(&parsed.fields)).unwrap()).unwrap()
    }

    #[test]
    fn fields_beyond_the_limit_are_kept_in_ignored_source() {
        // index.mapping.total_fields.limit 1, ignore_dynamic_beyond_limit:
        // the new fields are left out of the mapping and named in _ignored
        let mut m = synthetic(serde_json::json!({"properties": {"name": {"type": "keyword"}}}));
        m.field_limits = crate::mapping::FieldLimits { total: 1, ignore_dynamic_beyond_limit: true };
        let doc = r#"{"name": "aaaa", "some_string": "AaAa", "some_int": 1000, "a.very.deeply.nested.field": "AAAA",
            "object_array": [{"int_value": 10}, {"int_value": 20}], "value_array": [100, 200, 300], "o": {"p": true}}"#;
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(&m, "1", doc.as_bytes(), &seq).unwrap();
        assert!(parsed.dynamic_update.is_none());
        let ignored: Vec<String> = parsed
            .fields
            .iter()
            .filter(|f| f.name == "_ignored")
            .filter_map(|f| match &f.doc_value {
                Some(core_codec_lucene::indexing_chain::DocValue::SortedSet(t)) => Some(String::from_utf8(t.clone()).unwrap()),
                _ => None,
            })
            .collect();
        assert_eq!(ignored, ["some_string", "some_int", "a", "object_array", "value_array", "o"]);
        assert_eq!(
            round_trip(&m, doc),
            r#"{"a":{"very.deeply.nested.field":"AAAA"},"name":"aaaa","o":{"p":true},"object_array":[{"int_value":10},{"int_value":20}],"some_int":1000,"some_string":"AaAa","value_array":[100,200,300]}"#
        );
        // a budget with room for some: the mapped field leaves 3, of which
        // a string (text and its keyword multi-field) takes 2, a long 1
        m.field_limits.total = 4;
        let parsed = parse_document(&m, "1", br#"{"s": "x", "n": 1, "t": "y"}"#, &seq).unwrap();
        let update = parsed.dynamic_update.expect("an update");
        assert_eq!(update.mappers.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), ["s", "n"]);
        // without ignore_dynamic_beyond_limit the document fails, naming the limit
        m.field_limits.ignore_dynamic_beyond_limit = false;
        let e = parse_document(&m, "1", br#"{"s": "x", "n": 1, "t": "y"}"#, &seq).unwrap_err();
        assert!(e.reason.ends_with("failed to parse: Limit of total fields [4] has been exceeded"), "{}", e.reason);
    }

    #[test]
    fn rebuilds_from_doc_values() {
        let m = synthetic(serde_json::json!({"properties": {
            "k": {"type": "keyword"},
            "n": {"type": "long"},
            "d": {"type": "double"},
            "b": {"type": "boolean"},
            "ip": {"type": "ip"},
            "o": {"properties": {"z": {"type": "integer"}, "a": {"type": "keyword"}}}
        }}));
        assert_eq!(
            round_trip(&m, r#"{"n": [3, 1, 3], "k": ["b", "a", "b"], "d": 1.5, "b": [true, false], "ip": "::1", "o": {"z": 5, "a": "x"}}"#),
            r#"{"b":[false,true],"d":1.5,"ip":"::1","k":["a","b"],"n":[1,3,3],"o":{"a":"x","z":5}}"#
        );
        assert_eq!(round_trip(&m, "{}"), "{}");
        // the root's _doc_count among the fields, by name ('_' sorts
        // between upper and lower case letters)
        let m = synthetic(serde_json::json!({"properties": {"k": {"type": "keyword"}, "K": {"type": "keyword"}}}));
        assert_eq!(round_trip(&m, r#"{"k": "x", "_doc_count": 3, "K": "y"}"#), r#"{"K":"y","_doc_count":3,"k":"x"}"#);
    }

    #[test]
    fn ignored_values_merge_in_name_order() {
        let m = synthetic(serde_json::json!({"dynamic": false, "properties": {
            "k": {"type": "keyword", "doc_values": false},
            "m": {"type": "keyword"},
            "off": {"type": "object", "enabled": false}
        }}));
        assert_eq!(
            round_trip(
                &m,
                r#"{"zz": {"x.y": [1, 2]}, "k": ["b", "a"], "m": "v", "off": {"q": [1, {"w": null}]}, "a.b": 1, "c.d.e": 2}"#
            ),
            // a dotted key is captured at its first part, the rest of it one
            // name (dot expansion is off while a value is copied)
            r#"{"a":{"b":1},"c":{"d.e":2},"k":["b","a"],"m":"v","off":{"q":[1,{"w":null}]},"zz":{"x.y":[1,2]}}"#
        );
    }

    #[test]
    fn text_uses_its_delegate_or_a_stored_copy() {
        let m = synthetic(serde_json::json!({"properties": {
            "t": {"type": "text", "fields": {"raw": {"type": "keyword", "ignore_above": 3}}},
            "s": {"type": "text"}
        }}));
        assert_eq!(round_trip(&m, r#"{"t": ["abcd", "ab"], "s": "x y"}"#), r#"{"s":"x y","t":["abcd","ab"]}"#);
    }

    #[test]
    fn captured_values_keep_their_shape() {
        let m = synthetic(serde_json::json!({"properties": {
            "k": {"type": "keyword", "ignore_above": 2},
            "o": {"synthetic_source_keep": "all", "properties": {"x": {"type": "long"}}},
            "f": {"type": "long", "synthetic_source_keep": "all"},
            "off": {"type": "object", "enabled": false},
            "p": {"properties": {"q": {"type": "object", "enabled": false}}}
        }}));
        assert_eq!(
            round_trip(
                &m,
                r#"{"k": ["abc", "a", "b"], "o": {"x": [3, 1]}, "f": [2, 1], "off.q.r": 1, "p.q.s": [1], "p": {"q": null}}"#
            ),
            r#"{"f":[2,1],"k":["a","b","abc"],"o":{"x":[3,1]},"off":{"q.r":1},"p":{"q":[{"s":[1]},null]}}"#
        );
    }

    #[test]
    fn disabled_root_keeps_the_whole_document() {
        let m = synthetic(serde_json::json!({"enabled": false}));
        assert_eq!(round_trip(&m, r#"{"b": 1, "a": [true]}"#), r#"{"b":1,"a":[true]}"#);
    }

    #[test]
    fn unsupported_mappings_say_why() {
        let m = synthetic(serde_json::json!({"properties": {"p": {"type": "geo_point"}}}));
        assert!(unsupported_reason(&m).unwrap().contains("[geo_point]"));
        let m = synthetic(serde_json::json!({"properties": {"p": {"type": "keyword", "synthetic_source_keep": "arrays"}}}));
        assert!(unsupported_reason(&m).unwrap().contains("arrays"));
    }
}
