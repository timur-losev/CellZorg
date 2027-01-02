// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/ObjectMapper.java (SyntheticSourceFieldLoader below subobjects false: dotted leaf names)
//   server/src/main/java/org/elasticsearch/index/mapper/SourceLoader.java (Synthetic, SyntheticLeaf)
//   server/src/main/java/org/elasticsearch/index/mapper/ObjectMapper.java (SyntheticSourceFieldLoader)
//   server/src/main/java/org/elasticsearch/index/mapper/CompositeSyntheticFieldLoader.java (addFallbackLayers, onFailureValuesLayer)
//   server/src/main/java/org/elasticsearch/index/mapper/OnFailureStoredValues.java
//   server/src/main/java/org/elasticsearch/index/mapper/SortedNumericDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/SortedSetDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/StringStoredFieldFieldLoader.java
//   server/src/main/java/org/elasticsearch/index/mapper/SortedSetWithOffsetsDocValuesSyntheticFieldLoaderLayer.java,
//     ValuesWithOffsetsDocValuesLoader.java, SortedNumericWithOffsetsDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/FieldArrayContext.java (getOffsetsFieldName)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (syntheticSourceMode, syntheticFieldLoader)
//   server/src/main/java/org/elasticsearch/index/mapper/{Keyword,Text,Number,Date,Boolean,Ip,Binary}FieldMapper.java
//     (syntheticSourceSupport and the loader layers each builds)
//   server/src/main/java/org/elasticsearch/index/fielddata/MultiValuedSortableBinaryDocValues.java (SeparateCount reading)
//   server/src/main/java/org/elasticsearch/index/mapper/Mapping.java (syntheticFieldLoader), DocCountFieldMapper.java
//     (SyntheticFieldLoader)
//   server/src/main/java/org/elasticsearch/index/mapper/flattened/{FlattenedDocValuesSyntheticFieldLoader,
//     FlattenedFieldSyntheticWriterHelper}.java (sorted-set doc values and the ignore_above copies; binary
//     doc values, DocumentOrderKeyedFlattenedDocValues, ArrayOrderKeyedValueProducer, OffsetKeyedValueProducer,
//     writeField)
//   server/src/main/java/org/elasticsearch/index/mapper/MultiValuedBinaryDocValuesField.java
//     (KeyedArrayOrderInlineNull.encode and SlotReader)
//   server/src/main/java/org/elasticsearch/index/mapper/ColumnarPayloadBinaryDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/ArrayOrderBinaryDocValuesSyntheticFieldLoaderLayer.java
//   server/src/main/java/org/elasticsearch/index/mapper/MultiValuedBinaryDocValuesField.java (ArrayOrderInlineNull.encode)
//   server/src/main/java/org/elasticsearch/index/mapper/IgnoredSourceFieldMapper.java (ignoredSourceFormat,
//     DOC_VALUES_IGNORED_SOURCE.loadIgnoredFields)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (newSourceLoader under columnar_stored)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (syntheticFieldLoaderFromDocValues, syntheticFieldLoader)
//   server/src/main/java/org/elasticsearch/index/mapper/GeoPointFieldMapper.java (syntheticSourceSupport),
//     common/geo/GeoPoint.java (toXContent)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedObjectMapper.java (syntheticFieldLoader,
//     NestedSyntheticFieldLoader, collectChildren)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (syntheticSourceSupport,
//     SparseVectorSyntheticFieldLoader)
//
// Synthetic _source: an index with index.mapping.source.mode synthetic
// stores no _source; reads rebuild it from each field's doc values or
// stored fields, plus the values document parsing kept verbatim in
// _ignored_source. The rebuilt document lists each object's fields sorted
// by full path (String order), arrays of doc values in doc-values order
// (sorted, and deduplicated for keyword and ip), and a field with several
// values as an array. A field under synthetic_source_keep: arrays that
// recorded its array offsets (field_array) writes its arrays as they were
// sent: in order, with duplicates and nulls, a one-element or empty array
// as an array.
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
use crate::field_array::{self, OffsetKey};
use crate::mapping::{FieldMapping, FloatType, LeafKind, Mapper, Mapping, ObjectMapping, SourceKeepMode, SourceMode};
use crate::xcontent_data::{self, DecodeError};

/// IgnoreMalformedStoredValues.IGNORE_MALFORMED_FIELD_NAME_SUFFIX
pub const IGNORE_MALFORMED_SUFFIX: &str = "._ignore_malformed";
/// TextFamilyFieldType.FALLBACK_FIELD_NAME_SUFFIX: the copy of a value
/// synthetic source cannot rebuild otherwise
pub const FALLBACK_SUFFIX: &str = "._original";
/// OnFailureStoredValues.ON_FAILURE_FIELD_NAME_SUFFIX: the sidecar column
/// a field keeps the values its doc values refused in (on_failure: ignore,
/// and malformed values in a strictly columnar index)
pub const ON_FAILURE_SUFFIX: &str = "._on_failure";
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
    /// each stored sparse_vector's value as its term vectors give it, a
    /// JSON object (an empty one when _field_names alone names the field)
    pub sparse: HashMap<String, String>,
    /// each indexed dense_vector's value as the vector index gives it
    /// (floats multiplied back by a cosine field's magnitude)
    pub dense: HashMap<String, Vec<u8>>,
    /// the nested documents of the root's block in shard index order (each
    /// before its parent), with their nested paths; empty for a nested
    /// document itself
    pub nested: Vec<(String, DocView)>,
}

impl DocView {
    /// The view of a parsed root document and the nested documents of its
    /// block (each holds its path as its NestedPathFieldMapper term).
    pub fn from_block(root: &[DocField], nested: &[Vec<DocField>]) -> DocView {
        let mut v = DocView::from_fields(root);
        v.nested = nested
            .iter()
            .filter_map(|fields| {
                let path = fields.iter().find(|f| f.name == crate::document::NESTED_PATH).and_then(|f| match &f.invert {
                    Some((_, _, core_codec_lucene::indexing_chain::InvertValue::Term(t))) => Some(String::from_utf8_lossy(t).into_owned()),
                    _ => None,
                })?;
                Some((path, DocView::from_fields(fields)))
            })
            .collect();
        v
    }

    /// The view of a parsed document (TranslogDirectoryReader indexes a
    /// translog operation in memory for the realtime get of a synthetic
    /// source index: doc values come back sorted, sorted sets unique).
    pub fn from_fields(fields: &[DocField]) -> DocView {
        let mut v = DocView::default();
        let mut features: HashMap<String, Vec<(Vec<u8>, u32)>> = HashMap::new();
        for f in fields {
            if let Some(knn) = &f.vector {
                v.dense.insert(f.name.clone(), knn.data.clone());
            }
            match &f.invert {
                Some((_, _, core_codec_lucene::indexing_chain::InvertValue::Feature { term, freq })) => {
                    features.entry(f.name.clone()).or_default().push((term.clone(), *freq));
                }
                Some((_, _, core_codec_lucene::indexing_chain::InvertValue::Term(t))) if f.name == "_field_names" => {
                    features.entry(String::from_utf8_lossy(t).into_owned()).or_default();
                }
                _ => {}
            }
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
        // IndexedSyntheticFieldLoader: a normalized float vector times the
        // magnitude its field keeps (only a cosine float or bfloat16
        // vector has one)
        for (name, bytes) in v.dense.iter_mut() {
            let magnitude = format!("{name}{}", crate::vector_value::COSINE_MAGNITUDE_FIELD_SUFFIX);
            if let Some(&bits) = v.numeric.get(&magnitude).and_then(|m| m.first()) {
                let magnitude = f32::from_bits(bits as i32 as u32);
                *bytes = bytes
                    .chunks_exact(4)
                    .flat_map(|p| (f32::from_le_bytes([p[0], p[1], p[2], p[3]]) * magnitude).to_le_bytes())
                    .collect();
            }
        }
        // the term vector's order: the features by term
        for (name, mut terms) in features {
            terms.sort();
            v.sparse.insert(name, crate::vector_value::sparse_vector_json(&terms));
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
    /// ScaledFloatFieldMapper: the scaled long through
    /// decodeForSyntheticSource with the scaling factor
    Scaled(f64),
    Boolean,
    Date(&'static DateFormatter, crate::date::Resolution),
    /// GeoPointFieldMapper's layer: the latitude in the high 32 bits, the
    /// longitude in the low ones (GeoEncodingUtils), as GeoPoint.toXContent
    GeoPoint,
}

/// How a sorted-set doc value prints.
#[derive(Debug, Clone, Copy)]
enum SetConv {
    Utf8,
    /// IpFieldMapper.convert: InetAddresses.toAddrString of the 16 bytes
    Ip,
    /// BinaryFieldMapper's layers: the bytes in base64
    Base64,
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
    /// a keyword's UTF-8 bytes (BINARY_COLUMNAR_SINGLE_VALUE)
    Utf8,
    /// an ip's 16 bytes (IpFieldMapper.convert)
    Ip,
    /// a binary field's bytes in base64 (BinaryFieldMapper, PLAIN)
    Base64,
}

/// CompositeSyntheticFieldLoader.Layer. A doc values layer with an
/// `offsets` field is the WithOffsets variant of its loader.
#[derive(Debug, Clone)]
enum Layer {
    SortedNumeric { field: String, conv: NumConv, offsets: Option<String> },
    SortedSet { field: String, conv: SetConv, offsets: Option<String> },
    Stored { field: String, conv: StoredConv },
    /// BinaryDocValuesSyntheticFieldLoaderLayer over SeparateCount values
    Binary { field: String, conv: BinConv },
    /// ColumnarPayloadBinaryDocValuesSyntheticFieldLoaderLayer: a keyword
    /// payload's slots in order, a null slot as null (a binary field's in
    /// base64)
    Payload { field: String, conv: SetConv },
    /// ArrayOrderBinaryDocValuesSyntheticFieldLoaderLayer: the slots of an
    /// ArrayOrderInlineNull field in document order, a null slot as null;
    /// its `.counts` says the document has the field (an all-null array
    /// writes no blob)
    InOrder { field: String, conv: SetConv },
}

/// The values a layer writes for a document and its valueCount, which
/// may exceed them: a layer that read array offsets counts one more than
/// its slots (an empty array two), so that the field is written as an
/// array whatever its length.
struct LayerValues {
    values: Vec<String>,
    count: usize,
}

impl LayerValues {
    fn plain(values: Vec<String>) -> LayerValues {
        LayerValues { count: values.len(), values }
    }
}

/// The ordinals the `offsets` field of a document holds, when it has one.
fn read_offsets(doc: &DocView, offsets: &str) -> Result<Option<Vec<i32>>, SynthError> {
    match doc.sorted_set.get(offsets).and_then(|v| v.first()) {
        Some(encoded) => field_array::parse_offset_array(encoded)
            .map(Some)
            .ok_or_else(|| SynthError::Corrupt(format!("the array offsets of [{offsets}]"))),
        None => Ok(None),
    }
}

/// ValuesWithOffsetsDocValuesLoader.write and
/// NumericDocValuesWithOffsetsLoader.write: each slot's value (an index
/// into the document's distinct values), or null.
fn values_at(distinct: &[String], offset_to_ord: &[i32], field: &str) -> Result<Vec<String>, SynthError> {
    offset_to_ord
        .iter()
        .map(|&ord| match ord {
            field_array::NULL_ORD => Ok("null".to_string()),
            _ => usize::try_from(ord)
                .ok()
                .and_then(|i| distinct.get(i))
                .cloned()
                .ok_or_else(|| SynthError::Corrupt(format!("an array offset of [{field}] past its values"))),
        })
        .collect()
}

impl Layer {
    fn values(&self, doc: &DocView) -> Result<LayerValues, SynthError> {
        Ok(match self {
            Layer::SortedNumeric { field, conv, offsets: None } => match doc.numeric.get(field) {
                Some(values) => LayerValues::plain(values.iter().map(|&v| num_text(*conv, v)).collect::<Result<_, _>>()?),
                None => LayerValues::plain(Vec::new()),
            },
            // NumericDocValuesWithOffsetsLoader
            Layer::SortedNumeric { field, conv, offsets: Some(offsets) } => {
                let values = doc.numeric.get(field).filter(|v| !v.is_empty());
                let offset_to_ord = read_offsets(doc, offsets)?;
                match (values, offset_to_ord) {
                    (None, None) => LayerValues::plain(Vec::new()),
                    // offsets with values: the doc values deduplicated,
                    // then each slot's
                    (Some(values), Some(o)) if !o.is_empty() => {
                        let mut distinct = values.clone();
                        distinct.dedup();
                        let distinct = distinct.iter().map(|&v| num_text(*conv, v)).collect::<Result<Vec<_>, _>>()?;
                        LayerValues { values: values_at(&distinct, &o, field)?, count: o.len() + 1 }
                    }
                    // no offsets, or an empty array next to values recorded
                    // without offsets: the doc values as they are
                    (Some(values), _) => {
                        LayerValues::plain(values.iter().map(|&v| num_text(*conv, v)).collect::<Result<_, _>>()?)
                    }
                    // only nulls, or an empty array
                    (None, Some(o)) => LayerValues { values: o.iter().map(|_| "null".to_string()).collect(), count: 2 },
                }
            }
            Layer::SortedSet { field, conv, offsets: None } => match doc.sorted_set.get(field) {
                Some(values) => LayerValues::plain(values.iter().map(|v| set_text(*conv, v)).collect::<Result<_, _>>()?),
                None => LayerValues::plain(Vec::new()),
            },
            // ValuesWithOffsetsDocValuesLoader over SortedSetValuesSource
            Layer::SortedSet { field, conv, offsets: Some(offsets) } => {
                let values = doc.sorted_set.get(field).filter(|v| !v.is_empty());
                let offset_to_ord = read_offsets(doc, offsets)?.filter(|o| !(o.is_empty() && values.is_some()));
                let text = |values: &Vec<Vec<u8>>| values.iter().map(|v| set_text(*conv, v)).collect::<Result<Vec<_>, _>>();
                match (values, offset_to_ord) {
                    (None, None) => LayerValues::plain(Vec::new()),
                    (Some(values), Some(o)) => LayerValues { values: values_at(&text(values)?, &o, field)?, count: o.len() + 1 },
                    (Some(values), None) => LayerValues::plain(text(values)?),
                    (None, Some(o)) => LayerValues { values: o.iter().map(|_| "null".to_string()).collect(), count: 2 },
                }
            }
            Layer::Stored { field, conv } => LayerValues::plain(doc.stored_values(field).map(|v| stored_text(*conv, v)).collect()),
            Layer::Payload { field, conv } => match doc.binary.get(field) {
                Some(raw) => {
                    let slots = es_codec::columnar_string::decode_payload(raw)
                        .map_err(|e| SynthError::Corrupt(format!("the payload of [{field}]: {e}")))?;
                    // an empty payload, or one null slot, still reads as an
                    // array: a count of two is what gives the brackets
                    let all_null = slots.is_empty() || (slots.len() == 1 && slots[0].is_none());
                    let count = if all_null { 2 } else { slots.len() };
                    let values = slots
                        .iter()
                        .map(|s| match s {
                            Some(v) => set_text(*conv, v),
                            None => Ok("null".to_string()),
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    LayerValues { values, count }
                }
                None => LayerValues::plain(Vec::new()),
            },
            Layer::InOrder { field, conv } => {
                let Some(count) = doc.numeric.get(&format!("{field}{COUNT_SUFFIX}")).and_then(|c| c.first().copied()) else {
                    return Ok(LayerValues::plain(Vec::new()));
                };
                match doc.binary.get(field) {
                    // a single slot collapses to a scalar, more read as an
                    // array
                    Some(raw) => {
                        let slots = decode_in_order(raw, count as usize)
                            .map_err(|e| SynthError::Corrupt(format!("the binary doc values of [{field}]: {e}")))?;
                        let values = slots
                            .iter()
                            .map(|s| match s {
                                Some(v) => set_text(*conv, v),
                                None => Ok("null".to_string()),
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        LayerValues { values, count: count as usize }
                    }
                    // an all-null or empty array: always an array
                    None => LayerValues { values: (0..count).map(|_| "null".to_string()).collect(), count: 2 },
                }
            }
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
                            BinConv::Utf8 => set_text(SetConv::Utf8, v),
                            BinConv::Ip => set_text(SetConv::Ip, v),
                            BinConv::Base64 => set_text(SetConv::Base64, v),
                        })
                        .collect::<Result<_, SynthError>>()
                        .map(LayerValues::plain)?
                }
                None => LayerValues::plain(Vec::new()),
            },
        })
    }
}

/// The doc values layers of a text or match_only_text field
/// (syntheticFieldLoaderFromDocValues): its payload in a strictly columnar
/// index, else its SeparateCount values, then its failure column when
/// on_failure is ignore (onFailureColumnEnabled).
fn text_doc_values_layers(f: &FieldMapping, full: &str) -> Vec<Layer> {
    let mut layers = vec![match f.columnar_text() {
        true => Layer::Payload { field: full.to_string(), conv: SetConv::Utf8 },
        false => Layer::Binary { field: full.to_string(), conv: BinConv::Utf8 },
    }];
    if on_failure_ignore(f) {
        layers.push(Layer::Binary { field: format!("{full}{ON_FAILURE_SUFFIX}"), conv: BinConv::Decode });
    }
    layers
}

/// MultiValuedSortableBinaryDocValues.from: a SeparateCount value is the
/// raw bytes when the document has one value, else each value prefixed
/// with its vInt length.
pub fn separate_count_values(raw: &[u8], count: i64) -> Result<Vec<&[u8]>, SynthError> {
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

/// A SeparateCount blob of several values read as them (each after its
/// vInt length).
pub fn separate_count_split(raw: &[u8]) -> Result<Vec<Option<Vec<u8>>>, String> {
    separate_count_values(raw, i64::MAX)
        .map(|values| values.into_iter().map(|v| Some(v.to_vec())).collect())
        .map_err(|e| format!("{e:?}"))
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
        NumConv::Scaled(factor) => double_text(crate::mapping::scaled_float::decode_for_synthetic_source(v, factor)),
        NumConv::Boolean => (v == 1).to_string(),
        NumConv::GeoPoint => {
            use core_codec_lucene::geo_encoding::{decode_latitude, decode_longitude};
            let lat = decode_latitude(((v as u64) >> 32) as i32);
            let lon = decode_longitude(v as i32);
            format!("{{\"lat\":{},\"lon\":{}}}", double_text(lat), double_text(lon))
        }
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
        SetConv::Base64 => json::string(&xcontent_data::base64(v)),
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
    /// SparseVectorSyntheticFieldLoader: a stored sparse_vector's features
    /// from its term vectors, each weight decoded from its frequency
    SparseVector { leaf: String, full: String },
    /// DenseVectorFieldMapper's IndexedSyntheticFieldLoader (the vector
    /// index) or DocValuesSyntheticFieldLoader (the binary doc value of a
    /// field not indexed): the vector as an array
    DenseVector { leaf: String, full: String, dv: crate::mapping::dense_vector::DenseVector },
    /// FlattenedDocValuesSyntheticFieldLoader over the field's keyed
    /// sorted-set doc values (`key\0value`), with the stored copies of
    /// the values ignore_above left out when it may leave any out, and
    /// the loaders of its mapped sub-fields (each named by its key)
    Flattened {
        leaf: String,
        full: String,
        ignored: Option<String>,
        subs: Vec<FieldLoader>,
        /// how the index keeps the field's doc values (the root loader
        /// fills it in; None reads SORTED_SET ones)
        layout: Option<crate::mapping::FlattenedLayout>,
    },
    /// RangeFieldMapper's BinaryDocValuesSyntheticFieldLoader: the
    /// ranges of the field's one binary doc value, each Range.toXContent
    Range {
        leaf: String,
        full: String,
        ty: crate::range::RangeType,
        formatter: &'static crate::date::DateFormatter,
    },
}

impl FieldLoader {
    fn full(&self) -> &str {
        match self {
            FieldLoader::Composite { full, .. }
            | FieldLoader::CustomBinary { full, .. }
            | FieldLoader::SparseVector { full, .. }
            | FieldLoader::DenseVector { full, .. }
            | FieldLoader::Flattened { full, .. }
            | FieldLoader::Range { full, .. } => full,
        }
    }

    /// The same loader writing under another name (a mapped sub-field's
    /// leaf name is its key, dots and all).
    fn with_leaf(mut self, name: &str) -> FieldLoader {
        match &mut self {
            FieldLoader::Composite { leaf, .. }
            | FieldLoader::CustomBinary { leaf, .. }
            | FieldLoader::SparseVector { leaf, .. }
            | FieldLoader::DenseVector { leaf, .. }
            | FieldLoader::Flattened { leaf, .. }
            | FieldLoader::Range { leaf, .. } => *leaf = name.to_string(),
        }
        self
    }

    /// The doc values columns the loader reads (numeric, sorted-set and
    /// binary field names).
    fn doc_values_fields(&self, out: &mut (Vec<String>, Vec<String>, Vec<String>)) {
        match self {
            FieldLoader::CustomBinary { full, .. } | FieldLoader::Range { full, .. } => out.2.push(full.clone()),
            // read from the term vectors (sparse_fields) and the vector
            // index or binary doc values (dense_fields)
            FieldLoader::SparseVector { .. } | FieldLoader::DenseVector { .. } => {}
            FieldLoader::Flattened { full, subs, layout, ignored, .. } => {
                let keyed = format!("{full}{}", crate::document::FLATTENED_KEYED_SUFFIX);
                match layout {
                    Some(l) if l.binary => {
                        out.0.push(format!("{keyed}{COUNT_SUFFIX}"));
                        out.2.push(keyed);
                    }
                    _ => out.1.push(keyed),
                }
                // FlattenedFieldArrayContext's per-key offsets
                if layout.is_some_and(|l| l.exact && !l.array_order) {
                    let offsets = crate::field_array::offsets_field_name(full);
                    out.0.push(format!("{offsets}{COUNT_SUFFIX}"));
                    out.2.push(offsets);
                }
                if let (Some(l), Some(ignored)) = (layout, ignored) {
                    if l.ignored_binary && l.ignore_above.is_some() {
                        out.0.push(format!("{ignored}{COUNT_SUFFIX}"));
                        out.2.push(ignored.clone());
                    }
                }
                for sub in subs {
                    sub.doc_values_fields(out);
                }
            }
            FieldLoader::Composite { layers, .. } => {
                for l in layers {
                    match l {
                        Layer::SortedNumeric { field, offsets, .. } => {
                            out.0.push(field.clone());
                            out.1.extend(offsets.iter().cloned());
                        }
                        Layer::SortedSet { field, offsets, .. } => {
                            out.1.push(field.clone());
                            out.1.extend(offsets.iter().cloned());
                        }
                        Layer::Binary { field, .. } => {
                            out.2.push(field.clone());
                            out.0.push(format!("{field}{COUNT_SUFFIX}"));
                        }
                        Layer::Payload { field, .. } => out.2.push(field.clone()),
                        Layer::InOrder { field, .. } => {
                            out.2.push(field.clone());
                            out.0.push(format!("{field}{COUNT_SUFFIX}"));
                        }
                        Layer::Stored { .. } => {}
                    }
                }
            }
        }
    }

    /// `"leaf":value` (a value count of one) or `"leaf":[...]`; None
    /// without values (CompositeSyntheticFieldLoader.write).
    fn render(&self, doc: &DocView) -> Result<Option<String>, SynthError> {
        let (leaf, values, count) = match self {
            FieldLoader::Composite { leaf, layers, .. } => {
                let mut values = Vec::new();
                let mut count = 0;
                for layer in layers {
                    let v = layer.values(doc)?;
                    count += v.count;
                    values.extend(v.values);
                }
                (leaf, values, count)
            }
            FieldLoader::SparseVector { leaf, full } => match doc.sparse.get(full) {
                Some(json) => (leaf, vec![json.clone()], 1),
                None => return Ok(None),
            },
            // the vector index's value, else (a field not indexed) the
            // binary doc value, each element written as Element writes it
            FieldLoader::DenseVector { leaf, full, dv } => match doc.dense.get(full).or_else(|| doc.binary.get(full)) {
                Some(bytes) => match crate::vector_value::doc_value_json(dv, bytes) {
                    Some(json) => (leaf, vec![json], 1),
                    None => return Err(SynthError::Corrupt(format!("the vector of [{full}] does not hold its dimensions"))),
                },
                None => return Ok(None),
            },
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
                let count = values.len();
                (leaf, values, count)
            }
            FieldLoader::Range { leaf, full, ty, formatter } => {
                let Some(raw) = doc.binary.get(full) else {
                    return Ok(None);
                };
                let ranges = crate::range::decode_ranges(*ty, raw).map_err(SynthError::Corrupt)?;
                let mut values = Vec::with_capacity(ranges.len());
                for r in &ranges {
                    values.push(r.to_xcontent(*ty, Some(formatter)).map_err(SynthError::Unsupported)?);
                }
                let count = values.len();
                (leaf, values, count)
            }
            FieldLoader::Flattened { leaf, full, ignored, subs, layout } => {
                // FlattenedFieldSyntheticWriterHelper.writeNested: the
                // keyed values' objects, then each mapped sub-field that
                // has values, in key order
                let mut members: Vec<String> = Vec::new();
                for sub in subs {
                    members.extend(sub.render(doc)?);
                }
                let keyed = flattened_object(doc, full, ignored.as_deref(), *layout)?;
                if keyed.is_none() && members.is_empty() {
                    return Ok(None);
                }
                let mut object = match keyed {
                    Some(mut k) => {
                        k.pop();
                        k
                    }
                    None => String::from("{"),
                };
                for m in members {
                    if object.len() > 1 {
                        object.push(',');
                    }
                    object.push_str(&m);
                }
                object.push('}');
                return Ok(Some(format!("{}:{object}", json::string(leaf))));
            }
        };
        Ok(match count {
            0 => None,
            1 => Some(format!("{}:{}", json::string(leaf), values.concat())),
            _ => Some(format!("{}:[{}]", json::string(leaf), values.join(","))),
        })
    }
}

/// FlattenedDocValuesSyntheticFieldLoader.write: the object of a
/// flattened field rebuilt from its keyed values, None without any.
/// SORTED_SET and SeparateCount doc values come in sorted order, merged
/// with the copies ignore_above kept (each kind sorted, an ignored value
/// first on a tie); KeyedArrayOrderInlineNull slots come per key in
/// document order, nulls included, the key's ignored copies after them
/// (ArrayOrderKeyedValueProducer).
fn flattened_object(
    doc: &DocView,
    full: &str,
    ignored: Option<&str>,
    layout: Option<crate::mapping::FlattenedLayout>,
) -> Result<Option<String>, SynthError> {
    let keyed_name = format!("{full}{}", crate::document::FLATTENED_KEYED_SUFFIX);
    // the copies ignore_above kept (none where it is a no-op)
    let ignored = ignored.filter(|_| layout.is_none_or(|l| l.ignore_above.is_some()));
    let mut copies: Vec<&[u8]> = Vec::new();
    if let Some(name) = ignored {
        if layout.is_some_and(|l| l.ignored_binary) {
            copies.extend(counted_binary_values(doc, name)?);
        } else {
            for v in doc.stored_values(name) {
                match v {
                    StoredValue::Binary(b) => copies.push(b),
                    _ => return Err(SynthError::Corrupt(format!("a stored value of [{name}] that is not binary"))),
                }
            }
        }
        copies.sort();
        if !layout.is_some_and(|l| l.array_order) {
            copies.dedup();
        }
    }
    let split = |kv: &[u8]| -> (String, String) {
        let at = kv.iter().position(|&b| b == 0).unwrap_or(kv.len());
        (String::from_utf8_lossy(&kv[..at]).into_owned(), String::from_utf8_lossy(kv.get(at + 1..).unwrap_or(&[])).into_owned())
    };
    let mut fields: Vec<(String, Vec<Option<String>>)> = Vec::new();
    if layout.is_some_and(|l| l.array_order) {
        let mut by_key: std::collections::BTreeMap<String, Vec<Option<String>>> = std::collections::BTreeMap::new();
        if let Some(blob) = doc.binary.get(&keyed_name) {
            for (key, value) in keyed_in_order_slots(blob).map_err(SynthError::Corrupt)? {
                by_key.entry(String::from_utf8_lossy(&key).into_owned()).or_default().push(
                    value.map(|v| String::from_utf8_lossy(&v).into_owned()),
                );
            }
        }
        for kv in copies {
            let (key, value) = split(kv);
            by_key.entry(key).or_default().push(Some(value));
        }
        fields.extend(by_key);
    } else {
        // DocValuesWithIgnoredSortedKeyedValues: an ignored value goes
        // first on a tie
        let mut keyed: Vec<&[u8]> = copies;
        match layout {
            Some(l) if l.binary => keyed.extend(counted_binary_values(doc, &keyed_name)?),
            _ => {
                if let Some(values) = doc.sorted_set.get(&keyed_name) {
                    keyed.extend(values.iter().map(Vec::as_slice));
                }
            }
        }
        keyed.sort();
        // the fields: each path with its values (consecutive equal paths)
        for kv in keyed {
            let (key, value) = split(kv);
            match fields.last_mut() {
                Some((k, values)) if *k == key => values.push(Some(value)),
                _ => fields.push((key, vec![Some(value)])),
            }
        }
        // OffsetKeyedValueProducer: a key with offsets has its sorted
        // values put back in document order (an ordinal per slot, -1 a
        // null); offsets without values are an array of nulls
        if layout.is_some_and(|l| l.exact) {
            let mut by_key: std::collections::BTreeMap<String, Vec<Option<String>>> = fields.drain(..).collect();
            for raw in counted_binary_values(doc, &crate::field_array::offsets_field_name(full))? {
                let at = raw.iter().position(|&b| b == 0).ok_or_else(|| SynthError::Corrupt("keyed offsets without a key".into()))?;
                let key = String::from_utf8_lossy(&raw[..at]).into_owned();
                let ords = crate::field_array::parse_offset_array(&raw[at + 1..])
                    .ok_or_else(|| SynthError::Corrupt(format!("malformed offsets of key [{key}]")))?;
                let sorted = by_key.remove(&key).unwrap_or_default();
                let mut ordered = Vec::with_capacity(ords.len());
                for ord in ords {
                    ordered.push(match ord {
                        -1 => None,
                        o => sorted.get(o as usize).cloned().flatten(),
                    });
                }
                by_key.insert(key, ordered);
            }
            fields.extend(by_key);
        }
    }
    if fields.is_empty() {
        return Ok(None);
    }
    Ok(Some(write_flattened_nested(&fields)))
}

/// The values of a SeparateCount binary doc value (its `.counts` saying
/// how many), none without one.
fn counted_binary_values<'d>(doc: &'d DocView, name: &str) -> Result<Vec<&'d [u8]>, SynthError> {
    let Some(raw) = doc.binary.get(name) else {
        return Ok(Vec::new());
    };
    let count = doc.numeric.get(&format!("{name}{COUNT_SUFFIX}")).and_then(|c| c.first().copied()).unwrap_or(1);
    separate_count_values(raw, count)
}

/// MultiValuedBinaryDocValuesField.KeyedArrayOrderInlineNull.encode: each
/// slot (`key\0value`, or `key\0` for a null slot) after a vInt that is
/// the value's length plus one, 0 for a null.
pub fn encode_keyed_in_order(slots: &[(Vec<u8>, bool)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (slot, null) in slots {
        let mut v = match null {
            true => 0u32,
            false => {
                let key_len = slot.iter().position(|&b| b == 0).expect("a keyed slot holds the separator");
                (slot.len() - key_len - 1) as u32 + 1
            }
        };
        while v & !0x7f != 0 {
            out.push((v & 0x7f) as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
        out.extend_from_slice(slot);
    }
    out
}

/// A KeyedArrayOrderInlineNull blob's slots in document order: each key,
/// and its value (None for a null slot) (KeyedArrayOrderInlineNull.SlotReader).
pub fn keyed_in_order_slots(blob: &[u8]) -> Result<Vec<(Vec<u8>, Option<Vec<u8>>)>, String> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < blob.len() {
        let prefix = read_vint(blob, &mut at).ok_or("a truncated keyed slot")? as usize;
        let key_len = blob[at..].iter().position(|&b| b == 0).ok_or("a keyed slot without its separator")?;
        let key = blob[at..at + key_len].to_vec();
        at += key_len + 1;
        let value = match prefix {
            0 => None,
            n => {
                let v = blob.get(at..at + n - 1).ok_or("a truncated keyed slot")?.to_vec();
                at += n - 1;
                Some(v)
            }
        };
        out.push((key, value));
    }
    Ok(out)
}

/// The keyed values (`key\0value`) of a KeyedArrayOrderInlineNull blob,
/// in document order, a null slot None (what its queries scan).
pub fn keyed_in_order_values(blob: &[u8]) -> Result<Vec<Option<Vec<u8>>>, String> {
    Ok(keyed_in_order_slots(blob)?
        .into_iter()
        .map(|(mut key, value)| {
            value.map(|v| {
                key.push(0);
                key.extend_from_slice(&v);
                key
            })
        })
        .collect())
}

/// FlattenedFieldSyntheticWriterHelper.writeNested with its
/// NestedFlattenedPathXContentWriter: each key split on `.` (trailing
/// empty parts kept), objects opened along the path and closed as the
/// next key's prefix leaves them; a key below a leaf that already holds a
/// value in the open object is written whole from there as a dotted name.
fn write_flattened_nested(fields: &[(String, Vec<Option<String>>)]) -> String {
    let split = |k: &str| -> Vec<String> { k.split('.').map(str::to_string).collect() };
    let mut out = String::from("{");
    // per open object (the field's own first): whether a member was written
    let mut written: Vec<bool> = vec![false];
    let mut open: Vec<String> = Vec::new();
    let mut last_scalar_leaf: Option<String> = None;
    fn name(out: &mut String, written: &mut [bool], n: &str) {
        let last = written.last_mut().expect("an open object");
        if *last {
            out.push(',');
        }
        *last = true;
        out.push_str(&json::string(n));
        out.push(':');
    }
    // writeField: a null value written as one
    fn field(out: &mut String, written: &mut Vec<bool>, n: &str, values: &[Option<String>]) {
        let text = |v: &Option<String>| v.as_deref().map_or_else(|| "null".to_string(), json::string);
        name(out, written, n);
        if values.len() > 1 {
            out.push('[');
            out.push_str(&values.iter().map(text).collect::<Vec<_>>().join(","));
            out.push(']');
        } else {
            out.push_str(&text(&values[0]));
        }
    }
    for (i, (key, values)) in fields.iter().enumerate() {
        let parts = split(key);
        let (prefix, leaf) = parts.split_at(parts.len() - 1);
        let leaf = &leaf[0];
        // Prefix.diff: the part of the prefix below the open objects
        let common = prefix.iter().zip(&open).take_while(|(a, b)| a == b).count();
        let start: Vec<String> = prefix[common..].to_vec();
        if !start.is_empty() && Some(&start[0]) == last_scalar_leaf.as_ref() {
            let mut dotted = start.join(".");
            dotted.push('.');
            dotted.push_str(leaf);
            field(&mut out, &mut written, &dotted, values);
        } else {
            for part in start {
                name(&mut out, &mut written, &part);
                out.push('{');
                written.push(false);
                open.push(part);
            }
            field(&mut out, &mut written, leaf, values);
            last_scalar_leaf = Some(leaf.clone());
        }
        // Prefix.numObjectsToEnd against the next key's prefix
        let next_prefix: Vec<String> = match fields.get(i + 1) {
            Some((k, _)) => {
                let mut p = split(k);
                p.pop();
                p
            }
            None => Vec::new(),
        };
        let keep = open.iter().zip(&next_prefix).take_while(|(a, b)| a == b).count();
        while open.len() > keep {
            out.push('}');
            written.pop();
            open.pop();
        }
    }
    out.push('}');
    out
}

/// ObjectMapper.SyntheticSourceFieldLoader
#[derive(Debug, Clone)]
struct ObjectLoader {
    /// the key of the object's ignored values (`_doc` for the root)
    full: String,
    leaf: String,
    is_root: bool,
    /// a nested object's loader for one of its documents: written as
    /// `{...}`, without its name
    fragment: bool,
    enabled: bool,
    /// sorted by full path (String order)
    children: Vec<Child>,
}

#[derive(Debug, Clone)]
enum Child {
    Object(ObjectLoader),
    Field(FieldLoader),
    Nested(NestedLoader),
}

/// Where a document stands in its block: the block's nested documents
/// (`at` the document's index among them, their count for the root) and
/// the nested path of the document (None: the root).
#[derive(Clone, Copy)]
struct Block<'a> {
    docs: &'a [(String, DocView)],
    at: usize,
    path: Option<&'a str>,
    format: ignored_source::Format,
    /// the paths the loader's filter excludes (their _ignored_source
    /// entries are not loaded)
    excluded: &'a [String],
}

/// NestedObjectMapper.NestedSyntheticFieldLoader: each document of the
/// nested path between the parent and the previous document of the
/// parent's level (collectChildren), written with the nested object's own
/// loader (SourceLoader.Synthetic over its fields, a fragment) from its
/// own values and _ignored_source entries; one document as an object,
/// several as an array, a document without values as `{}`.
#[derive(Debug, Clone)]
struct NestedLoader {
    object: ObjectLoader,
}

impl NestedLoader {
    fn render(&self, block: Block) -> Result<Option<String>, SynthError> {
        let path = self.object.full.as_str();
        let start = (0..block.at).rev().find(|&i| Some(block.docs[i].0.as_str()) == block.path).map_or(0, |i| i + 1);
        let mut written = Vec::new();
        for i in start..block.at {
            let (doc_path, doc) = &block.docs[i];
            if doc_path != path {
                continue;
            }
            let mut ignored = load_ignored(block.format, doc, block.excluded)?;
            let inner = Block { at: i, path: Some(path), ..block };
            written.push(self.object.render(doc, &mut ignored, inner)?.unwrap_or_else(|| "{}".to_string()));
        }
        let key = json::string(&self.object.leaf);
        Ok(match written.len() {
            0 => None,
            1 => Some(format!("{key}:{}", written[0])),
            _ => Some(format!("{key}:[{}]", written.join(","))),
        })
    }
}

/// SourceFilter.isPathFiltered of a filter that only excludes exact paths:
/// the path or one of the objects above it is excluded.
fn excluded_path(excluded: &[String], path: &str) -> bool {
    excluded.iter().any(|e| path.strip_prefix(e.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
}

/// IgnoredSourceFormat.loadIgnoredFields: a document's entries by parent
/// object, without those the loader's filter excludes.
fn load_ignored(
    format: ignored_source::Format,
    doc: &DocView,
    excluded: &[String],
) -> Result<HashMap<String, Vec<NameValue>>, SynthError> {
    let mut ignored: HashMap<String, Vec<NameValue>> = HashMap::new();
    let mut add = |bytes: &[u8]| -> Result<(), SynthError> {
        for nv in format.read(bytes).map_err(SynthError::Corrupt)? {
            if excluded_path(excluded, &nv.name) {
                continue;
            }
            ignored.entry(nv.parent_field_name()).or_default().push(nv);
        }
        Ok(())
    };
    if format == ignored_source::Format::DocValues {
        if let Some(raw) = doc.binary.get(ignored_source::NAME) {
            let counts = format!("{}{COUNT_SUFFIX}", ignored_source::NAME);
            let count = doc.numeric.get(&counts).and_then(|c| c.first().copied()).unwrap_or(1);
            for value in separate_count_values(raw, count)? {
                add(value)?;
            }
        }
    } else {
        for value in doc.stored_values(ignored_source::NAME) {
            let StoredValue::Binary(bytes) = value else {
                return Err(SynthError::Corrupt("an _ignored_source value that is not binary".into()));
            };
            add(bytes)?;
        }
    }
    Ok(ignored)
}

impl Child {
    fn full(&self) -> &str {
        match self {
            Child::Object(o) => &o.full,
            Child::Field(f) => f.full(),
            Child::Nested(n) => &n.object.full,
        }
    }

    fn render(&self, doc: &DocView, ignored: &mut HashMap<String, Vec<NameValue>>, block: Block) -> Result<Option<String>, SynthError> {
        match self {
            Child::Object(o) => o.render(doc, ignored, block),
            Child::Field(f) => f.render(doc),
            Child::Nested(n) => n.render(block),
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
    fn render(&self, doc: &DocView, ignored: &mut HashMap<String, Vec<NameValue>>, block: Block) -> Result<Option<String>, SynthError> {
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
                if let Some(text) = child.render(doc, ignored, block)? {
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
                let text = child.render(doc, ignored, block)?;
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
        Ok(Some(if self.is_root || self.fragment { body } else { format!("{}:{body}", json::string(&self.leaf)) }))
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

    /// ObjectMapper.innerSyntheticFieldLoader under a filter: the loader of
    /// a field or object the filter excludes is SyntheticFieldLoader.NOTHING.
    fn prune(&mut self, excluded: &[String]) {
        self.children.retain_mut(|child| {
            if excluded_path(excluded, child.full()) {
                return false;
            }
            match child {
                Child::Object(o) => o.prune(excluded),
                Child::Nested(n) => n.object.prune(excluded),
                Child::Field(_) => {}
            }
            true
        });
    }
}

/// The synthetic source loader of a mapping (Mapping.syntheticFieldLoader).
#[derive(Debug, Clone)]
pub struct SyntheticSource {
    root: ObjectLoader,
    /// where the _ignored_source entries are kept
    format: ignored_source::Format,
    /// COLUMNAR_STORED (syntheticFieldLoader with columnarStored): the
    /// source is the root's one _ignored_source entry, written whole
    stored_whole: bool,
    /// the paths the loader's filter excludes (SourceLoader.Synthetic's
    /// filter: the vector fields a fetch leaves out)
    excluded: Vec<String>,
}

/// IgnoredSourceFieldMapper.ignoredSourceFormat of an index served under
/// synthetic source: this node rebuilds the source of indices of its own
/// version only.
pub fn ignored_source_format(mapping: &Mapping) -> ignored_source::Format {
    let version = es_codec::index_metadata::INDEX_VERSION_CURRENT as u32;
    ignored_source::Format::of_index(version, mapping.mode.ts_doc_values_format)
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

/// The offsets field of a mapper (offsets_field), if it records one.
type OffsetsOf<'a> = &'a dyn Fn(&FieldMapping) -> Option<String>;

/// syntheticSourceSupport of a (top-level) field mapper, or why this node
/// cannot rebuild it yet; `offsets` names the offsets field of a mapper
/// (none when only the support mode is asked).
fn field_support(f: &FieldMapping, offsets: OffsetsOf) -> Result<Support, String> {
    // FieldMapper.calculateSyntheticSourceMode: a field with copy_to keeps
    // its source exactly (a reindex would copy the values again)
    if !f.copy_to.is_empty() {
        return Ok(Support::Fallback);
    }
    let full = f.full_path.clone();
    let leaf = leaf_name(&full).to_string();
    let composite = |layers: Vec<Layer>| Ok(Support::Native(FieldLoader::Composite { leaf: leaf.clone(), full: full.clone(), layers }));
    // a field of a strictly columnar index (its doc values parameters
    // resolved), whose malformed values go to the failure column
    // (FallbackPostMapper.malformedUsesOnFailureColumn: every index
    // version written here is past MALFORMED_VALUES_IN_ON_FAILURE_COLUMN)
    let columnar = f.echo.dv_attrs.effective.is_some();
    let on_failure_layer = || Layer::Binary { field: format!("{full}{ON_FAILURE_SUFFIX}"), conv: BinConv::Decode };
    // CompositeSyntheticFieldLoader.addFallbackLayers: the malformed values,
    // then the failure column, last so values keep their order
    let malformed = |ignore_malformed: bool| -> Vec<Layer> {
        let mut layers = Vec::new();
        if ignore_malformed && !columnar {
            layers.push(Layer::Binary { field: format!("{full}{IGNORE_MALFORMED_SUFFIX}"), conv: BinConv::Decode });
        }
        if on_failure_ignore(f) || (ignore_malformed && columnar) {
            layers.push(on_failure_layer());
        }
        layers
    };
    let numeric = |conv: NumConv, ignore_malformed: bool| -> Result<Support, String> {
        if !f.doc_values {
            return Ok(Support::Fallback);
        }
        let mut layers = vec![Layer::SortedNumeric { field: full.clone(), conv, offsets: offsets(f) }];
        layers.extend(malformed(ignore_malformed));
        composite(layers)
    };
    match &f.kind {
        // FieldMapper.syntheticSourceSupport's default: the value kept as
        // ignored source
        LeafKind::Completion(_) | LeafKind::TokenCount(_) | LeafKind::Percolator(_) | LeafKind::Murmur3 => Ok(Support::Fallback),
        LeafKind::Keyword { .. } => match keyword_layers(f, offsets) {
            // KeywordFieldMapper.syntheticFieldLoader: the failure column
            // last
            Some(mut layers) => {
                if on_failure_ignore(f) {
                    layers.push(on_failure_layer());
                }
                composite(layers)
            }
            None => Ok(Support::Fallback),
        },
        // SearchAsYouTypeFieldMapper keeps FieldMapper's default: the value
        // kept as ignored source
        LeafKind::SearchAsYouType { .. } => Ok(Support::Fallback),
        LeafKind::Text { .. } => {
            if f.store {
                return composite(vec![Layer::Stored { field: full.clone(), conv: StoredConv::Text }]);
            }
            // syntheticFieldLoaderFromDocValues: a payload in a strictly
            // columnar index, else SeparateCount binary doc values; the
            // failure column last
            if f.doc_values {
                return composite(text_doc_values_layers(f, &full));
            }
            composite(fallback_then_delegate(f, &full, StoredConv::Text, offsets))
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
        LeafKind::ScaledFloat(sf) => numeric(NumConv::Scaled(sf.scaling_factor), sf.ignore_malformed),
        LeafKind::Date { resolution, ignore_malformed, formatter, .. } => {
            numeric(NumConv::Date(formatter, *resolution), *ignore_malformed)
        }
        LeafKind::Boolean { ignore_malformed, .. } => numeric(NumConv::Boolean, *ignore_malformed),
        LeafKind::Ip { ignore_malformed, .. } => {
            if !f.doc_values {
                return Ok(Support::Fallback);
            }
            let mut layers = match f.binary_ip() {
                Some(true) => vec![Layer::Binary { field: full.clone(), conv: BinConv::Ip }],
                Some(false) => vec![Layer::InOrder { field: full.clone(), conv: SetConv::Ip }],
                None => vec![Layer::SortedSet { field: full.clone(), conv: SetConv::Ip, offsets: offsets(f) }],
            };
            layers.extend(malformed(*ignore_malformed));
            composite(layers)
        }
        // BinaryFieldMapper.syntheticSourceSupport: the ColumNAR layouts of
        // a strictly columnar index (a payload, or one plain value when
        // single-valued), each value in base64, then the failure column
        // when on_failure is ignore; else CustomBinaryDocValuesField's
        LeafKind::Binary => {
            if let Some(single_valued) = f.columnar_binary() {
                let mut layers = vec![match single_valued {
                    true => Layer::Binary { field: full.clone(), conv: BinConv::Base64 },
                    false => Layer::Payload { field: full.clone(), conv: SetConv::Base64 },
                }];
                if on_failure_ignore(f) {
                    layers.push(on_failure_layer());
                }
                return composite(layers);
            }
            if f.doc_values {
                Ok(Support::Native(FieldLoader::CustomBinary { leaf, full }))
            } else {
                Ok(Support::Fallback)
            }
        }
        // RangeFieldMapper.syntheticSourceSupport: native over the doc
        // values, else a fallback
        LeafKind::Range { ty, formatter, .. } => {
            if f.doc_values {
                Ok(Support::Native(FieldLoader::Range { leaf, full, ty: *ty, formatter }))
            } else {
                Ok(Support::Fallback)
            }
        }
        LeafKind::GeoPoint { .. } if !f.doc_values => Ok(Support::Fallback),
        // GeoPointFieldMapper.syntheticSourceSupport: the doc values, then
        // the malformed values
        LeafKind::GeoPoint { ignore_malformed, .. } => {
            let mut layers = vec![Layer::SortedNumeric { field: full.clone(), conv: NumConv::GeoPoint, offsets: None }];
            layers.extend(malformed(*ignore_malformed));
            composite(layers)
        }
        // DenseVectorFieldMapper.syntheticSourceSupport: native, from the
        // vector index or the binary doc values
        LeafKind::DenseVector(dv) => Ok(Support::Native(FieldLoader::DenseVector { leaf, full, dv: (**dv).clone() })),
        // SparseVectorFieldMapper.syntheticSourceSupport: a stored field's
        // term vectors, else the value kept as ignored source
        LeafKind::SparseVector(_) if f.store => Ok(Support::Native(FieldLoader::SparseVector { leaf, full })),
        LeafKind::SparseVector(_) => Ok(Support::Fallback),
        // FieldMapper.syntheticSourceSupport's default: the value kept as
        // ignored source
        LeafKind::RankFeature(_) | LeafKind::RankFeatures { .. } => Ok(Support::Fallback),
        // ParentJoinFieldMapper: FieldMapper's default, the value kept as
        // ignored source; its parent id fields take no value of their own
        LeafKind::Join(_) | LeafKind::ParentId { .. } => Ok(Support::Fallback),
        // MatchOnlyTextFieldMapper.syntheticFieldLoaderFromDocValues, as
        // text's; without doc values syntheticFieldLoader, as text's (its
        // stored copies are UTF-8 bytes)
        LeafKind::MatchOnlyText if f.doc_values => composite(text_doc_values_layers(f, &full)),
        LeafKind::MatchOnlyText => composite(fallback_then_delegate(f, &full, StoredConv::Utf8Bytes, offsets)),
        // FlattenedFieldMapper.syntheticSourceSupport: native over its doc
        // values (and the stored copies of what ignore_above leaves out),
        // else a fallback
        LeafKind::Flattened(_) if !f.doc_values => Ok(Support::Fallback),
        LeafKind::Flattened(fl) => {
            // toSubFieldLoaders: a sub-field without a loader of its own
            // (NOTHING) is left out
            let mut subs = Vec::new();
            for p in &fl.properties {
                if let Support::Native(loader) = field_support(p, offsets)? {
                    let key = p.full_path.strip_prefix(&format!("{full}.")).unwrap_or(&p.full_path);
                    subs.push(loader.with_leaf(key));
                }
            }
            Ok(Support::Native(FieldLoader::Flattened {
                layout: None,
                leaf,
                ignored: fl.ignore_above.is_some_and(|n| n != i32::MAX as usize)
                    .then(|| format!("{full}{}", crate::document::FLATTENED_KEYED_IGNORED_SUFFIX)),
                full,
                subs,
            }))
        }
    }
}

/// KeywordFieldMapper.syntheticFieldLoaderLayers, None when the field
/// keeps its values neither stored nor in doc values, or keeps only what
/// its normalizer made of them and not the original values
/// (syntheticSourceSupport: FALLBACK).
fn keyword_layers(f: &FieldMapping, offsets: OffsetsOf) -> Option<Vec<Layer>> {
    let LeafKind::Keyword { ignore_above, .. } = &f.kind else {
        return None;
    };
    if !keeps_original_values(f) {
        return None;
    }
    let full = &f.full_path;
    let mut layers = if f.store {
        vec![Layer::Stored { field: full.clone(), conv: StoredConv::Utf8Bytes }]
    } else if let Some(single_valued) = f.columnar_string() {
        // BINARY_COLUMNAR_SINGLE_VALUE reads as raw bytes, like a
        // single-valued SeparateCount field
        if single_valued {
            vec![Layer::Binary { field: full.clone(), conv: BinConv::Utf8 }]
        } else {
            vec![Layer::Payload { field: full.clone(), conv: SetConv::Utf8 }]
        }
    } else if f.doc_values {
        vec![Layer::SortedSet { field: full.clone(), conv: SetConv::Utf8, offsets: offsets(f) }]
    } else {
        return None;
    };
    // IgnoreAbove.valuesPotentiallyIgnored: values over ignore_above keep
    // a stored copy
    // (inert in a strictly columnar index: IgnoreAbove.isNoOp)
    if ignore_above.is_some_and(|n| n != i32::MAX as usize) && f.echo.dv_attrs.effective.is_none() {
        let field = format!("{full}{FALLBACK_SUFFIX}");
        // in binary doc values under the time series doc values format
        // (BinaryDocValuesSyntheticFieldLoaderLayer)
        layers.push(match f.echo.ignored_binary {
            true => Layer::Binary { field, conv: BinConv::Utf8 },
            false => Layer::Stored { field, conv: StoredConv::Utf8Bytes },
        });
    }
    Some(layers)
}

/// FieldMapper.onFailureBehavior() == IGNORE: the field keeps the values
/// its doc values refuse in its failure column.
pub fn on_failure_ignore(f: &FieldMapping) -> bool {
    f.echo.dv_attrs.effective.is_some_and(|dv| dv.on_failure == crate::mapping::OnFailure::Ignore)
}

/// TextFieldMapper.SyntheticSourceHelper.getKeywordFieldMapperForSyntheticSource:
/// the first keyword multi-field that keeps its values (doc values or
/// stored).
/// The layers of an unstored text or match_only_text field without doc
/// values: the fallback copies it keeps (BinaryDocValuesSyntheticFieldLoaderLayer
/// under the time series doc values format, else a StoredFieldLayer), then
/// its keyword delegate's values.
fn fallback_then_delegate(f: &FieldMapping, full: &str, stored: StoredConv, offsets: OffsetsOf) -> Vec<Layer> {
    let field = format!("{full}{FALLBACK_SUFFIX}");
    let mut layers = vec![match f.echo.ignored_binary {
        true => Layer::Binary { field, conv: BinConv::Utf8 },
        false => Layer::Stored { field, conv: stored },
    }];
    if let Some(kwd) = text_delegate(f) {
        layers.extend(keyword_layers(kwd, offsets).expect("a delegate keeps its values"));
    }
    layers
}

pub fn text_delegate(f: &FieldMapping) -> Option<&FieldMapping> {
    f.multi_fields
        .iter()
        .find(|m| matches!(m.kind, LeafKind::Keyword { .. }) && keeps_original_values(m) && (m.doc_values || m.store))
}

/// A keyword field without a normalizer, or one that skips storing the
/// original values (normalizer_skip_store_original_value): its doc values
/// or stored values are what synthetic source shows.
fn keeps_original_values(f: &FieldMapping) -> bool {
    match &f.kind {
        LeafKind::Keyword { normalizer, skip_original_value, .. } => normalizer.is_none() || *skip_original_value,
        _ => true,
    }
}

/// FieldMapper.syntheticSourceMode() == FALLBACK: every value of the field
/// goes to _ignored_source.
pub fn is_fallback(f: &FieldMapping) -> bool {
    matches!(field_support(f, &|_| None), Ok(Support::Fallback))
}

/// FieldArrayContext.getOffsetsFieldName: the field a keyword, ip,
/// number, date or boolean mapper records its array offsets in, under
/// synthetic_source_keep: arrays (its own, else the index's) when it keeps
/// its values in doc values only, outside nested objects, without
/// multi-fields or copy_to. The index
/// versions before the one that brought each mapper's offsets are not
/// written here.
/// ArrayOrderInlineNull.encode: two or more slots in document order, each
/// its length plus one as a vInt then its bytes, a null slot a 0 (a single
/// slot is written as its bytes, not through here).
pub fn encode_in_order(slots: &[Option<&[u8]>]) -> Vec<u8> {
    let mut out = Vec::new();
    let vint = |out: &mut Vec<u8>, mut v: u32| {
        while v & !0x7f != 0 {
            out.push((v & 0x7f) as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    };
    for slot in slots {
        match slot {
            None => vint(&mut out, 0),
            Some(v) => {
                vint(&mut out, v.len() as u32 + 1);
                out.extend_from_slice(v);
            }
        }
    }
    out
}

/// One slot of an ArrayOrderInlineNull blob at `at`: its value (None
/// for a null slot) and where the next slot starts.
fn read_in_order_slot(blob: &[u8], mut at: usize) -> Result<(Option<Vec<u8>>, usize), String> {
    let mut v = 0u32;
    let mut shift = 0;
    loop {
        let b = *blob.get(at).ok_or("an in-order blob ends inside a slot length")?;
        at += 1;
        v |= ((b & 0x7f) as u32) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    if v == 0 {
        return Ok((None, at));
    }
    let end = at + v as usize - 1;
    Ok((Some(blob.get(at..end).ok_or("an in-order blob ends inside a slot")?.to_vec()), end))
}

/// An ArrayOrderInlineNull blob of `count` slots (its `.counts` value) as
/// those slots: one slot is the blob itself.
pub fn decode_in_order(blob: &[u8], count: usize) -> Result<Vec<Option<Vec<u8>>>, String> {
    if count == 1 {
        return Ok(vec![Some(blob.to_vec())]);
    }
    let mut out = Vec::with_capacity(count);
    let mut at = 0usize;
    for _ in 0..count {
        let (slot, next) = read_in_order_slot(blob, at)?;
        out.push(slot);
        at = next;
    }
    Ok(out)
}

/// The values of an ip field's binary doc values without its `.counts`: a
/// single slot is the 16 address bytes, any other blob (two or more slots,
/// one of them a value of 17 bytes) its slots up to the blob's end.
pub fn ip_binary_values(blob: &[u8]) -> Result<Vec<Option<Vec<u8>>>, String> {
    if blob.len() == 16 {
        return Ok(vec![Some(blob.to_vec())]);
    }
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < blob.len() {
        let (slot, next) = read_in_order_slot(blob, at)?;
        out.push(slot);
        at = next;
    }
    Ok(out)
}

pub fn offsets_field(mapping: &Mapping, f: &FieldMapping) -> Option<String> {
    let records = matches!(
        f.kind,
        LeafKind::Keyword { .. }
            | LeafKind::Ip { .. }
            | LeafKind::Number { .. }
            | LeafKind::FloatingPoint { .. }
            | LeafKind::ScaledFloat(_)
            | LeafKind::Date { .. }
            | LeafKind::Boolean { .. }
    );
    if mapping.mode.columnar.is_some() {
        // the columnar arm (the arrays arm cannot apply: a strictly
        // columnar index keeps nothing): a multi-valued field with doc
        // values under synthetic source, without copy_to, nested and
        // multi-fields allowed; a keyword's binary doc values keep the
        // order inline instead (arrayOrderBinaryDocValues)
        return (records
            && f.columnar_string().is_none()
            && f.binary_ip().is_none()
            && f.columnar_doc_values().multi_value
            && f.doc_values
            && mapping.source.mode.rebuilt()
            && f.copy_to.is_empty())
        .then(|| field_array::offsets_field_name(&f.full_path));
    }
    (records
        && f.source_keep.unwrap_or(mapping.source.keep) == SourceKeepMode::Arrays
        && mapping.source.mode.rebuilt()
        && f.doc_values
        && !f.store
        && mapping.nested_parent(&f.full_path).is_none()
        && f.copy_to.is_empty()
        && f.multi_fields.is_empty())
    .then(|| field_array::offsets_field_name(&f.full_path))
}

/// The value an offsets slot holds as the mapper's fallback writer writes
/// it (the offsetsFallback of NumberFieldMapper and DateFieldMapper, the
/// OFFSETS_FALLBACK of the keyword, ip and boolean mappers): the array of
/// a field whose offsets are too large to store is rebuilt from them.
pub(crate) fn offsets_value_text(kind: &LeafKind, value: &OffsetKey) -> Result<String, SynthError> {
    match (kind, value) {
        (LeafKind::Keyword { .. }, OffsetKey::Bytes(b)) => set_text(SetConv::Utf8, b),
        (LeafKind::Ip { .. }, OffsetKey::Bytes(b)) => set_text(SetConv::Ip, b),
        (LeafKind::Number { .. }, OffsetKey::Long(v)) => num_text(NumConv::Long, *v),
        (LeafKind::FloatingPoint { ty, .. }, OffsetKey::Long(v)) => num_text(
            match ty {
                FloatType::Double => NumConv::Double,
                FloatType::Float => NumConv::Float,
                FloatType::HalfFloat => NumConv::HalfFloat,
            },
            *v,
        ),
        (LeafKind::ScaledFloat(sf), OffsetKey::Long(v)) => num_text(NumConv::Scaled(sf.scaling_factor), *v),
        (LeafKind::Date { resolution, formatter, .. }, OffsetKey::Long(v)) => num_text(NumConv::Date(formatter, *resolution), *v),
        (LeafKind::Boolean { .. }, OffsetKey::Bool(b)) => Ok(b.to_string()),
        (kind, value) => Err(SynthError::Corrupt(format!("an offsets value {value:?} for a [{}] field", kind.type_name()))),
    }
}

fn object_loader(mapping: &Mapping, o: &ObjectMapping, is_root: bool) -> Result<ObjectLoader, String> {
    let offsets = |f: &FieldMapping| offsets_field(mapping, f);
    let mut children = Vec::new();
    for (name, m) in &o.properties {
        match m {
            // NestedObjectMapper.syntheticFieldLoader: a nested object kept
            // whole (synthetic_source_keep all, its own) has no loader
            Mapper::Object(child) if child.is_nested() => {
                if child.source_keep != Some(SourceKeepMode::All) {
                    let mut object = object_loader(mapping, child, false)?;
                    object.fragment = true;
                    children.push(Child::Nested(NestedLoader { object }));
                }
            }
            Mapper::Object(child) => children.push(Child::Object(object_loader(mapping, child, false)?)),
            // the leaf name is the key (dots and all below an object with
            // subobjects false)
            Mapper::Leaf(f) => match field_support(f, &offsets)? {
                Support::Native(mut loader) => {
                    if let FieldLoader::Flattened { layout, .. } = &mut loader {
                        *layout = mapping.flattened_layout(f);
                    }
                    children.push(Child::Field(loader.with_leaf(name)))
                }
                // FALLBACK fields have no loader (NOTHING)
                Support::Fallback => {}
            },
            // a field alias has no loader (NOTHING)
            Mapper::Alias(_) => {}
        }
    }
    if is_root {
        // Mapping.syntheticFieldLoader: the metadata mappers sit among the
        // root's fields; DocCountFieldMapper's is the one that writes a
        // value (its numeric doc value, as a long)
        let field = crate::document::DOC_COUNT.to_string();
        let layers = vec![Layer::SortedNumeric { field: field.clone(), conv: NumConv::Long, offsets: None }];
        children.push(Child::Field(FieldLoader::Composite { leaf: field.clone(), full: field, layers }));
    }
    children.sort_by_key(|c| java_key(c.full()));
    Ok(ObjectLoader {
        full: if is_root { "_doc".into() } else { o.full_path.clone() },
        leaf: leaf_name(&o.full_path).to_string(),
        is_root,
        fragment: false,
        enabled: o.enabled,
        children,
    })
}

/// Why this node cannot serve a mapping under synthetic source yet (the
/// feature_not_supported reason).
pub fn unsupported_reason(mapping: &Mapping) -> Option<String> {
    fn walk(o: &ObjectMapping) -> Option<String> {
        for m in o.properties.values() {
            match m {
                Mapper::Object(child) => {
                    if let Some(reason) = walk(child) {
                        return Some(reason);
                    }
                }
                Mapper::Leaf(f) => {
                    if let Err(reason) = field_support(f, &|_| None) {
                        return Some(reason);
                    }
                }
                Mapper::Alias(_) => {}
            }
        }
        None
    }
    if !mapping.source.mode.rebuilt() {
        return None;
    }
    walk(&mapping.root)
}

impl SyntheticSource {
    /// The loader of a synthetic source mapping (unsupported_reason says
    /// why one cannot be built).
    pub fn new(mapping: &Mapping) -> Result<SyntheticSource, String> {
        let mut loader = SyntheticSource::rebuilding(mapping)?;
        loader.stored_whole = mapping.source.mode == SourceMode::ColumnarStored;
        Ok(loader)
    }

    /// The loader that rebuilds the source from the fields, whatever the
    /// source mode: a COLUMNAR_STORED index's writer of the whole source
    /// (ColumnarSourceWriter, with mapping.syntheticFieldLoader).
    pub fn rebuilding(mapping: &Mapping) -> Result<SyntheticSource, String> {
        if let Some(reason) = unsupported_reason(mapping) {
            return Err(reason);
        }
        Ok(SyntheticSource {
            root: object_loader(mapping, &mapping.root, true)?,
            format: ignored_source_format(mapping),
            stored_whole: false,
            excluded: Vec::new(),
        })
    }

    /// The loader under a filter excluding `excluded` (exact paths): their
    /// loaders and _ignored_source entries are left out, so an object left
    /// without values is not written and a nested document is written as
    /// `{}` (Mapping.syntheticFieldLoader(filter)). A COLUMNAR_STORED
    /// source's whole entry is not filtered.
    pub fn without(mut self, excluded: &[String]) -> SyntheticSource {
        if excluded.is_empty() || self.stored_whole {
            return self;
        }
        self.root.prune(excluded);
        self.excluded.extend(excluded.iter().cloned());
        self
    }

    /// SyntheticLeaf.write: the document's source as JSON.
    pub fn synthesize(&self, doc: &DocView) -> Result<Vec<u8>, SynthError> {
        let ignored = load_ignored(self.format, doc, &self.excluded)?;
        if self.stored_whole {
            // the root object's loader writes its one entry as it is
            // (decodeAndWriteXContent)
            let mut out = String::new();
            if let Some(whole) = ignored.get("_doc").and_then(|entries| entries.first()) {
                xcontent_data::decode_and_write(&mut out, &whole.value)?;
            }
            return Ok(if out.is_empty() { b"{}".to_vec() } else { out.into_bytes() });
        }
        let mut ignored = ignored;
        let block = Block { docs: &doc.nested, at: doc.nested.len(), path: None, format: self.format, excluded: &self.excluded };
        Ok(match self.root.render(doc, &mut ignored, block)? {
            Some(text) => text.into_bytes(),
            None => b"{}".to_vec(),
        })
    }

    /// Whether the mapping has nested objects the loader reads.
    pub fn has_nested(&self) -> bool {
        fn walk(o: &ObjectLoader) -> bool {
            o.children.iter().any(|c| match c {
                Child::Nested(_) => true,
                Child::Object(o) => walk(o),
                Child::Field(_) => false,
            })
        }
        !self.stored_whole && walk(&self.root)
    }

    /// The stored sparse_vector fields the loader reads from term vectors.
    pub fn sparse_fields(&self) -> Vec<String> {
        fn walk(o: &ObjectLoader, out: &mut Vec<String>) {
            for c in &o.children {
                match c {
                    Child::Object(child) => walk(child, out),
                    Child::Nested(n) => walk(&n.object, out),
                    Child::Field(FieldLoader::SparseVector { full, .. }) => out.push(full.clone()),
                    Child::Field(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        if !self.stored_whole {
            walk(&self.root, &mut out);
        }
        out
    }

    /// The dense_vector fields the loader reads from the vector index or
    /// their binary doc values.
    pub fn dense_fields(&self) -> Vec<(String, crate::mapping::dense_vector::DenseVector)> {
        fn walk(o: &ObjectLoader, out: &mut Vec<(String, crate::mapping::dense_vector::DenseVector)>) {
            for c in &o.children {
                match c {
                    Child::Object(child) => walk(child, out),
                    Child::Nested(n) => walk(&n.object, out),
                    Child::Field(FieldLoader::DenseVector { full, dv, .. }) => out.push((full.clone(), dv.clone())),
                    Child::Field(_) => {}
                }
            }
        }
        let mut out = Vec::new();
        if !self.stored_whole {
            walk(&self.root, &mut out);
        }
        out
    }

    /// The doc values columns the loader reads (numeric, sorted-set and
    /// binary field names).
    pub fn doc_values_fields(&self) -> (Vec<String>, Vec<String>, Vec<String>) {
        fn walk(o: &ObjectLoader, out: &mut (Vec<String>, Vec<String>, Vec<String>)) {
            for c in &o.children {
                match c {
                    Child::Object(child) => walk(child, out),
                    Child::Nested(n) => walk(&n.object, out),
                    Child::Field(f) => f.doc_values_fields(out),
                }
            }
        }
        let mut out = (Vec::new(), Vec::new(), Vec::new());
        if !self.stored_whole {
            walk(&self.root, &mut out);
        }
        if self.format == ignored_source::Format::DocValues {
            out.0.push(format!("{}{COUNT_SUFFIX}", ignored_source::NAME));
            out.2.push(ignored_source::NAME.to_string());
        }
        out
    }
}

/// The doc values of a segment a synthetic source loader reads, by doc.
#[derive(Debug, Default)]
pub struct SegmentColumns {
    numeric: Vec<(String, Vec<Vec<i64>>)>,
    sorted_set: Vec<(String, Vec<Vec<u64>>, Vec<Vec<u8>>)>,
    binary: Vec<(String, Vec<Option<Vec<u8>>>)>,
    /// stored sparse_vector values (JSON objects) from the term vectors
    sparse: Vec<(String, Vec<Option<Vec<u8>>>)>,
    /// dense_vector values (vectors_by_doc)
    dense: Vec<(String, Vec<Option<Vec<u8>>>)>,
    /// each document's nested path (NestedPathFieldMapper's term; None: a
    /// root), empty when the segment holds no nested documents
    paths: Vec<Option<String>>,
}

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

impl SegmentColumns {
    pub fn load(loader: &SyntheticSource, seg: &mut core_codec_lucene::reader::SegmentHandle) -> Result<SegmentColumns, BoxErr> {
        let (numeric, sorted_set, binary) = loader.doc_values_fields();
        let mut out = SegmentColumns::default();
        if loader.has_nested() {
            if let Some(postings) = seg.all_postings(crate::document::NESTED_PATH)? {
                out.paths = vec![None; seg.max_doc as usize];
                for (term, docs) in postings {
                    let path = String::from_utf8_lossy(&term).into_owned();
                    for (d, ..) in docs {
                        out.paths[d as usize] = Some(path.clone());
                    }
                }
            }
        }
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
        for name in loader.sparse_fields() {
            match crate::vector_value::sparse_vectors_by_doc(seg, &name) {
                Ok(Some(col)) => out.sparse.push((name, col)),
                Ok(None) => {}
                Err(e) => return Err(format!("term vectors of [{name}]: {e:?}").into()),
            }
        }
        for (name, dv) in loader.dense_fields() {
            match crate::vector_value::vectors_by_doc(seg, &name, &dv) {
                Ok(Some(col)) => out.dense.push((name, col)),
                Ok(None) => {}
                Err(e) => return Err(format!("vectors of [{name}]: {e}").into()),
            }
        }
        Ok(out)
    }

    /// Whether document `doc` is a nested document (it has no source of
    /// its own).
    pub fn is_nested(&self, doc: usize) -> bool {
        self.paths.get(doc).is_some_and(Option::is_some)
    }

    /// The synthetic source of root document `doc` from the stored fields
    /// of the segment's documents (`fields`: the segment's field infos);
    /// its block's nested documents are the ones since the previous root.
    pub fn source_of(
        &self,
        loader: &SyntheticSource,
        doc: usize,
        stored: &[Vec<core_codec_lucene::stored_fields::StoredField>],
        fields: &[core_codec_lucene::field_infos::FieldInfo],
    ) -> Result<Vec<u8>, SynthError> {
        let named = |d: usize| -> Vec<(String, StoredValue)> {
            stored
                .get(d)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|sf| {
                            let name = &fields.iter().find(|f| f.number == sf.field_number)?.name;
                            Some((name.clone(), sf.value.clone()))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut view = self.view(doc, named(doc));
        if !self.paths.is_empty() {
            let start = (0..doc).rev().find(|&d| self.paths[d].is_none()).map_or(0, |d| d + 1);
            for d in start..doc {
                if let Some(path) = &self.paths[d] {
                    view.nested.push((path.clone(), self.view(d, named(d))));
                }
            }
        }
        loader.synthesize(&view)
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
        for (name, col) in &self.sparse {
            if let Some(Some(b)) = col.get(doc) {
                v.sparse.insert(name.clone(), String::from_utf8_lossy(b).into_owned());
            }
        }
        for (name, col) in &self.dense {
            if let Some(Some(b)) = col.get(doc) {
                v.dense.insert(name.clone(), b.clone());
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

    #[test]
    fn in_order_blobs() {
        let a = [10u8; 16];
        let b = [20u8; 16];
        let blob = encode_in_order(&[Some(&a), None, Some(&b)]);
        assert_eq!(blob.len(), 17 + 1 + 17);
        assert_eq!((blob[0], blob[17], blob[18]), (17, 0, 17));
        let slots = vec![Some(a.to_vec()), None, Some(b.to_vec())];
        assert_eq!(decode_in_order(&blob, 3).unwrap(), slots);
        assert_eq!(ip_binary_values(&blob).unwrap(), slots);
        // one slot is the address itself
        assert_eq!(decode_in_order(&a, 1).unwrap(), vec![Some(a.to_vec())]);
        assert_eq!(ip_binary_values(&a).unwrap(), vec![Some(a.to_vec())]);
        assert!(decode_in_order(&blob[..20], 3).is_err());
    }

    fn synthetic(mapping: serde_json::Value) -> Mapping {
        let mut m = Mapping::parse(&mapping).unwrap();
        m.source = SourceConfig { mode: SourceMode::Synthetic, keep: SourceKeepMode::None, synthetic_recovery: true };
        m
    }

    fn round_trip(m: &Mapping, doc: &str) -> String {
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(m, "1", doc.as_bytes(), &seq).unwrap();
        let loader = SyntheticSource::new(m).unwrap();
        String::from_utf8(loader.synthesize(&DocView::from_block(&parsed.fields, &parsed.nested)).unwrap()).unwrap()
    }

    #[test]
    fn fields_beyond_the_limit_are_kept_in_ignored_source() {
        // index.mapping.total_fields.limit 1, ignore_dynamic_beyond_limit:
        // the new fields are left out of the mapping and named in _ignored
        let mut m = synthetic(serde_json::json!({"properties": {"name": {"type": "keyword"}}}));
        m.field_limits = crate::mapping::FieldLimits { total: 1, ignore_dynamic_beyond_limit: true, ..Default::default() };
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
    fn flattened_objects_rebuilt_from_keyed_values() {
        let m = synthetic(serde_json::json!({"properties": {"field": {"type": "flattened", "ignore_above": 10}}}));
        let doc = r#"{"field": [
            {"key1": {"key2": "key2", "key3": "key3_ignored"}, "key4": "key4_ignored", "key5": {"key6": "key6_ignored"}, "key7": "key7"},
            {"key1": {"key2": "key12", "key13": "key13_ignored"}, "key4": "key14_ignored", "key15": {"key16": "key16_ignored"}, "key17": ["key17", "key18"]}
        ]}"#;
        assert_eq!(
            round_trip(&m, doc),
            r#"{"field":{"key1":{"key13":"key13_ignored","key2":["key12","key2"],"key3":"key3_ignored"},"key15":{"key16":"key16_ignored"},"key17":["key17","key18"],"key4":["key14_ignored","key4_ignored"],"key5":{"key6":"key6_ignored"},"key7":"key7"}}"#
        );
        // a key below a leaf holding a value is written whole, dotted
        let m = synthetic(serde_json::json!({"properties": {"f": {"type": "flattened"}}}));
        assert_eq!(
            round_trip(&m, r#"{"f": {"a": "1", "a.b": "2", "a.b.c": "3", "x": {"y": "4"}}}"#),
            r#"{"f":{"a":"1","a.b":"2","a.b.c":"3","x":{"y":"4"}}}"#
        );
        let m = synthetic(serde_json::json!({"properties": {"f": {"type": "flattened", "doc_values": false}}}));
        assert_eq!(round_trip(&m, r#"{"f": {"b": 1, "a": [true, null]}}"#), r#"{"f":{"b":1,"a":[true,null]}}"#);
    }

    /// FlattenedFieldMapperTests (server/src/test, ES 9.6.0): the
    /// synthetic source cases over sorted-set doc values and stored fields.
    #[test]
    fn flattened_synthetic_source_as_elasticsearch_tests_expect() {
        let plain = synthetic(serde_json::json!({"properties": {"field": {"type": "flattened"}}}));
        let ignore_above = synthetic(serde_json::json!({"properties": {"field": {"type": "flattened", "ignore_above": 1}}}));
        let cases: [(&Mapping, &str, &str); 6] = [
            // testSyntheticSourceWithOnlyIgnoredValuesStoredFields
            (
                &ignore_above,
                r#"{"field": {"key1": "val1", "obj1": {"key2": "val2", "key3": ["val3", "val4"]}}}"#,
                r#"{"field":{"key1":"val1","obj1":{"key2":"val2","key3":["val3","val4"]}}}"#,
            ),
            // testSyntheticSourceWithCommonLeafField
            (&plain, r#"{"field": {"obj1": {"key": "foo"}, "obj2": {"key": "bar"}}}"#, r#"{"field":{"obj1":{"key":"foo"},"obj2":{"key":"bar"}}}"#),
            // testSyntheticSourceWithScalarObjectMismatch
            (
                &plain,
                r#"{"field": {"key1.key2": "foo", "key1": {"key2": {"key3": "bar"}, "key4": "baz"}, "key5": "qux"}}"#,
                r#"{"field":{"key1":{"key2":"foo","key2.key3":"bar","key4":"baz"},"key5":"qux"}}"#,
            ),
            // testSyntheticSourceWithScalarObjectMismatchArray
            (
                &plain,
                r#"{"field": {"key1.key2": ["qux", "foo"], "key1": {"key2.key3": "baz", "key2": "bar"}}}"#,
                r#"{"field":{"key1":{"key2":["bar","foo","qux"],"key2.key3":"baz"}}}"#,
            ),
            // testSyntheticSourceWithEmptyObject
            (&plain, r#"{"field": {"key1": "foo", "key2": {}}}"#, r#"{"field":{"key1":"foo"}}"#),
            // testSyntheticSourceWithMatchesInNestedPath
            (&plain, r#"{"field": {"a": {"b": {"c": "1"}}, "b": {"b": {"d": "2"}}}}"#, r#"{"field":{"a":{"b":{"c":"1"}},"b":{"b":{"d":"2"}}}}"#),
        ];
        for (m, doc, want) in cases {
            assert_eq!(round_trip(m, doc), want, "{doc}");
        }
        // testSyntheticSourceWithMappedProperties
        let m = synthetic(serde_json::json!({"properties": {"field": {"type": "flattened", "properties": {"host.name": {"type": "keyword"}}}}}));
        assert_eq!(
            round_trip(&m, r#"{"field": {"host": {"name": "server-a"}, "unmapped_key": "some_value"}}"#),
            r#"{"field":{"unmapped_key":"some_value","host.name":"server-a"}}"#
        );
        // testSyntheticSourceWithMappedPropertiesOnly
        let m = synthetic(serde_json::json!({"properties": {"field": {"type": "flattened", "properties": {
            "status": {"type": "keyword"}, "code": {"type": "long"}
        }}}}));
        assert_eq!(round_trip(&m, r#"{"field": {"status": "ok", "code": 200}}"#), r#"{"field":{"code":200,"status":"ok"}}"#);
        // testSyntheticSourceMappedPropertyFieldOrdering
        let m = synthetic(serde_json::json!({"properties": {"field": {"type": "flattened", "properties": {"c_mapped": {"type": "keyword"}}}}}));
        assert_eq!(
            round_trip(&m, r#"{"field": {"a_unmapped": "val_a", "c_mapped": "val_c", "e_unmapped": "val_e"}}"#),
            r#"{"field":{"a_unmapped":"val_a","e_unmapped":"val_e","c_mapped":"val_c"}}"#
        );
        // testSyntheticSourceMappedSubFieldStoredValues, with and without
        // the root's ignore_above
        for root in [serde_json::json!({"type": "flattened"}), serde_json::json!({"type": "flattened", "ignore_above": 100})] {
            let mut root = root;
            root["properties"] = serde_json::json!({"name": {"type": "keyword", "ignore_above": 3}, "desc": {"type": "text"}});
            let m = synthetic(serde_json::json!({"properties": {"field": root}}));
            assert_eq!(round_trip(&m, r#"{"field": {"name": "too_long"}}"#), r#"{"field":{"name":"too_long"}}"#);
            assert_eq!(round_trip(&m, r#"{"field": {"desc": "some text"}}"#), r#"{"field":{"desc":"some text"}}"#);
        }
    }

    #[test]
    fn flattened_mapped_sub_fields_are_fields_of_their_own() {
        let m = synthetic(serde_json::json!({"properties": {"labels": {"type": "flattened", "properties": {
            "status_code": {"type": "long"},
            "host.name": {"type": "keyword"}
        }}}}));
        // in key order, by full path, counted as fields
        let f = m.lookup("labels").unwrap();
        let subs: Vec<&str> = f.sub_fields().map(|s| s.full_path.as_str()).collect();
        assert_eq!(subs, ["labels.host.name", "labels.status_code"]);
        assert_eq!(m.total_fields_count(), 3);
        assert!(matches!(m.lookup("labels.host.name").unwrap().kind, LeafKind::Keyword { .. }));
        assert!(m.flattened_child("labels.host.name").is_none());
        assert_eq!(m.flattened_child("labels.region").unwrap().1, "region");
        assert_eq!(
            crate::mapping_source::mapping_source(&m)["_doc"]["properties"]["labels"],
            serde_json::json!({"type": "flattened", "properties": {"host.name": {"type": "keyword"}, "status_code": {"type": "long"}}})
        );
        // a mapped key's values go to its field, not to the keyed values;
        // synthetic source writes it after the keyed objects, by its key
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let src = r#"{"labels": {"host": {"name": "b"}, "status_code": [200, 7], "region": "x", "host.name": "a"}}"#;
        let parsed = parse_document(&m, "1", src.as_bytes(), &seq).unwrap();
        let keyed: Vec<&DocField> = parsed.fields.iter().filter(|f| f.name == "labels._keyed").collect();
        assert_eq!(keyed.len(), 1);
        assert!(parsed.fields.iter().any(|f| f.name == "labels.status_code"));
        assert_eq!(
            round_trip(&m, src),
            r#"{"labels":{"region":"x","host.name":["a","b"],"status_code":[7,200]}}"#
        );
        assert_eq!(round_trip(&m, r#"{"labels": {"status_code": 1}}"#), r#"{"labels":{"status_code":1}}"#);
        // the sub-field's failure, wrapped in the flattened field's
        let e = parse_document(&m, "1", br#"{"labels": {"status_code": "x"}}"#, &seq).unwrap_err();
        assert!(e.reason.contains("failed to parse field [labels] of type [flattened]"), "{}", e.reason);
        let cause = e.caused_by.unwrap();
        assert!(cause.reason.contains("failed to parse field [labels.status_code] of type [long]"), "{}", cause.reason);
    }

    #[test]
    fn objects_without_subobjects_hold_dotted_fields() {
        // ObjectMapper.Builder.buildMappers flattens the object children
        let m = Mapping::parse(&serde_json::json!({"subobjects": false, "properties": {
            "host.name": {"type": "keyword"},
            "metrics": {"properties": {"time": {"type": "long"}, "time.max": {"type": "long"}}}
        }}))
        .unwrap();
        let keys: Vec<&String> = m.root.properties.keys().collect();
        assert_eq!(keys, ["host.name", "metrics.time", "metrics.time.max"]);
        assert_eq!(m.lookup("metrics.time.max").unwrap().full_path, "metrics.time.max");
        assert_eq!(
            crate::mapping_source::mapping_source(&m),
            serde_json::json!({"_doc": {"subobjects": false, "properties": {
                "host.name": {"type": "keyword"},
                "metrics.time": {"type": "long"},
                "metrics.time.max": {"type": "long"}
            }}})
        );
        // ensureBuilderFlattenable
        let refused = |o: serde_json::Value| {
            Mapping::parse(&serde_json::json!({"subobjects": false, "properties": {"o": o}})).unwrap_err().reason
        };
        let prefix = "Object mapper [o] was found in a context where subobjects is set to false. Auto-flattening [o] failed because ";
        assert_eq!(
            refused(serde_json::json!({"dynamic": false, "properties": {"a": {"type": "long"}}})),
            format!("{prefix}the value of [dynamic] (FALSE) is not compatible with the value from its parent context (TRUE)")
        );
        assert_eq!(
            refused(serde_json::json!({"enabled": false})),
            format!("{prefix}the value of [enabled] is [false]; no fields with the prefix [o] are allowed")
        );
        assert_eq!(refused(serde_json::json!({"type": "object", "subobjects": true})), format!("{prefix}the value of [subobjects] is [true]"));
        // a nested object stays, renamed; its fields belong to it
        let e = Mapping::parse(&serde_json::json!({"subobjects": false, "properties": {
            "n": {"type": "nested"}, "n.x": {"type": "long"}
        }}))
        .unwrap_err();
        assert_eq!(
            e.reason,
            "Failed to parse mapping: Field [n.x] cannot be added because [n] is a nested field; its sub-fields must be declared within its [properties]"
        );
    }

    #[test]
    fn documents_below_objects_without_subobjects() {
        let m = synthetic(serde_json::json!({"properties": {"metrics": {"subobjects": false, "properties": {
            "host.name": {"type": "keyword"},
            "time": {"type": "long"},
            "time.max": {"type": "long"}
        }}}}));
        // a dotted key reaching the object names one of its fields; an
        // object below it is flattened, as is a field given an object
        let expected = r#"{"metrics":{"host.name":"localhost","time":10,"time.max":100}}"#;
        assert_eq!(round_trip(&m, r#"{"metrics.host.name": "localhost", "metrics.time": 10, "metrics.time.max": 100}"#), expected);
        assert_eq!(round_trip(&m, r#"{"metrics": {"host": {"name": "localhost"}, "time": 10, "time.max": 100}}"#), expected);
        assert_eq!(
            round_trip(&m, r#"{"metrics": {"host.name": "localhost", "time": {"max": 100}}}"#),
            r#"{"metrics":{"host.name":"localhost","time.max":100}}"#
        );
        // new fields are the object's, dots and all
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(&m, "1", br#"{"metrics": {"time.min": 1, "a": {"b": {"c": "x"}}}}"#, &seq).unwrap();
        let merged = m.merge_dynamic(&parsed.dynamic_update.unwrap()).unwrap();
        let crate::mapping::Mapper::Object(metrics) = &merged.root.properties["metrics"] else { panic!("an object") };
        let keys: Vec<&String> = metrics.properties.keys().collect();
        assert_eq!(keys, ["a.b.c", "host.name", "time", "time.max", "time.min"]);
        assert!(matches!(merged.lookup("metrics.a.b.c").unwrap().kind, LeafKind::Text { .. }));
        assert_eq!(
            round_trip(&merged, r#"{"metrics": {"time.min": 1, "a.b": {"c": "x"}}}"#),
            r#"{"metrics":{"a.b.c":"x","time.min":1}}"#
        );
        // an update's dotted names meet the object's fields
        let root = Mapping::parse(&serde_json::json!({"subobjects": false, "properties": {"user.id": {"type": "long"}}})).unwrap();
        let update = Mapping::parse_put(&serde_json::json!({"properties": {"user.id": {"type": "keyword"}}})).unwrap();
        match root.merge_update(&update) {
            Err(crate::mapping_merge::MergeError::IllegalArgument(e)) => {
                assert_eq!(e, "mapper [user.id] cannot be changed from type [long] to [keyword]")
            }
            other => panic!("{other:?}"),
        }
        let update = Mapping::parse_put(&serde_json::json!({"subobjects": true})).unwrap();
        match root.merge_update(&update) {
            Err(crate::mapping_merge::MergeError::Mapper(e)) => {
                assert_eq!(e, "the [subobjects] parameter can't be updated for the object mapping [_doc]")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn pass_through_objects_alias_their_fields_at_the_root() {
        let m = Mapping::parse(&serde_json::json!({"properties": {
            "status": {"type": "keyword"},
            "attributes": {"type": "passthrough", "priority": 10, "properties": {
                "host.name": {"type": "keyword"}, "status": {"type": "keyword"}, "env": {"type": "keyword"}
            }},
            "resource": {"properties": {"attributes": {"type": "passthrough", "priority": 20, "properties": {
                "env": {"type": "keyword"}
            }}}},
            "labels": {"type": "flattened", "passthrough": {"priority": 5}, "properties": {"env": {"type": "keyword"}, "n": {"type": "long"}}}
        }}))
        .unwrap();
        assert_eq!(
            crate::mapping_source::mapping_source(&m)["_doc"]["properties"]["attributes"],
            serde_json::json!({"type": "passthrough", "priority": 10, "properties": {
                "env": {"type": "keyword"}, "host.name": {"type": "keyword"}, "status": {"type": "keyword"}
            }})
        );
        assert_eq!(
            crate::mapping_source::mapping_source(&m)["_doc"]["properties"]["labels"]["passthrough"],
            serde_json::json!({"priority": 5})
        );
        // the highest priority wins; a concrete field wins over them all
        let aliases: Vec<(String, String)> =
            m.passthrough_aliases().into_iter().map(|(a, f)| (a, f.full_path.clone())).collect();
        assert_eq!(
            aliases,
            [
                ("env".to_string(), "resource.attributes.env".to_string()),
                ("host.name".to_string(), "attributes.host.name".to_string()),
                ("n".to_string(), "labels.n".to_string()),
            ]
        );
        // its fields are named below it, dots and all
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(&m, "1", br#"{"attributes": {"host": {"name": "a"}, "x.y": 1}}"#, &seq).unwrap();
        assert!(parsed.fields.iter().any(|f| f.name == "attributes.host.name"));
        let merged = m.merge_dynamic(&parsed.dynamic_update.unwrap()).unwrap();
        assert!(merged.lookup("attributes.x.y").is_some());
        // refusals: no priority, a priority twice, subobjects
        let e = Mapping::parse(&serde_json::json!({"properties": {"a": {"type": "passthrough"}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Pass-through object [a] is missing a non-negative value for parameter [priority]");
        let e = Mapping::parse(&serde_json::json!({"properties": {
            "a": {"type": "passthrough", "priority": 1}, "b": {"type": "passthrough", "priority": 1}
        }}))
        .unwrap_err();
        assert_eq!(e.reason, "Pass-through source [b] has a conflicting param [priority=1] with source [a]");
        let e = Mapping::parse(&serde_json::json!({"properties": {"a": {"type": "passthrough", "priority": 1, "subobjects": false}}}))
            .unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Mapping definition for [a] has unsupported parameters:  [subobjects : false]");
        // an object becomes a pass-through one, its fields flattened
        let plain = Mapping::parse(&serde_json::json!({"properties": {"o": {"properties": {"p": {"properties": {"q": {"type": "long"}}}}}}}))
            .unwrap();
        let update = Mapping::parse_put(&serde_json::json!({"properties": {"o": {"type": "passthrough", "priority": 3}}})).unwrap();
        let merged = plain.merge_update(&update).unwrap();
        assert_eq!(
            crate::mapping_source::mapping_source(&merged)["_doc"]["properties"]["o"],
            serde_json::json!({"type": "passthrough", "priority": 3, "properties": {"p.q": {"type": "long"}}})
        );
        let update = Mapping::parse_put(&serde_json::json!({"properties": {"o": {"type": "object", "subobjects": true}}})).unwrap();
        match merged.merge_update(&update) {
            Err(crate::mapping_merge::MergeError::IllegalArgument(e)) => assert_eq!(
                e,
                "can't merge a passthrough mapping [o] with an object mapping that is either root or has subobjects enabled"
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn stored_sparse_vectors_from_their_features() {
        // SparseVectorSyntheticFieldLoader: the features in term order, each
        // weight as its term frequency keeps it; an empty object when only
        // _field_names names the field; a field that is not stored is kept
        // as ignored source
        let m = synthetic(serde_json::json!({"properties": {
            "a": {"type": "sparse_vector"}, "b": {"type": "sparse_vector", "store": false}
        }}));
        assert_eq!(unsupported_reason(&m), None);
        assert_eq!(
            round_trip(&m, r#"{"a": [{"run": 2.4097164, "for": 1}, {"run": 3}], "b": {"y": 2}}"#),
            r#"{"a":{"for":1.0,"run":3.0},"b":{"y":2}}"#
        );
        assert_eq!(round_trip(&m, r#"{"a": {"x": 2.4097164}}"#), r#"{"a":{"x":2.40625}}"#);
        assert_eq!(round_trip(&m, r#"{"a": {}}"#), r#"{"a":{}}"#);
    }

    #[test]
    fn dense_vectors_from_the_vector_index_or_doc_values() {
        // DenseVectorFieldMapper's loaders: an indexed vector as the vector
        // index keeps it (a cosine float one times its magnitude), a field
        // not indexed from its binary doc value
        let m = synthetic(serde_json::json!({"properties": {
            "c": {"type": "dense_vector", "dims": 2, "similarity": "cosine"},
            "b": {"type": "dense_vector", "dims": 2, "element_type": "byte", "similarity": "l2_norm"},
            "n": {"type": "dense_vector", "dims": 2, "index": false},
            "k": {"type": "keyword"}
        }}));
        assert_eq!(unsupported_reason(&m), None);
        assert_eq!(
            round_trip(&m, r#"{"c": [3, 4], "b": [-1, 7], "n": [0.5, -2.25], "k": "x"}"#),
            r#"{"b":[-1,7],"c":[3.0,4.0],"k":"x","n":[0.5,-2.25]}"#
        );
        assert_eq!(round_trip(&m, r#"{"k": "y"}"#), r#"{"k":"y"}"#);
    }

    #[test]
    fn a_filtered_loader_leaves_out_the_excluded_fields() {
        // Mapping.syntheticFieldLoader(filter): an excluded field has no
        // loader, an object left without values is not written, a nested
        // document left without values is written as {}
        let m = synthetic(serde_json::json!({"properties": {
            "n": {"type": "nested", "properties": {
                "v": {"type": "dense_vector", "dims": 2, "similarity": "l2_norm"},
                "k": {"type": "keyword"}
            }},
            "o": {"properties": {"v": {"type": "dense_vector", "dims": 2, "index": false}}},
            "z": {"type": "long"}
        }}));
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let doc = r#"{"n": [{"v": [1, 2]}, {"v": [3, 4], "k": "a"}], "o": {"v": [5, 6]}, "z": 1}"#;
        let parsed = parse_document(&m, "1", doc.as_bytes(), &seq).unwrap();
        let view = DocView::from_block(&parsed.fields, &parsed.nested);
        let all = SyntheticSource::new(&m).unwrap();
        assert_eq!(
            String::from_utf8(all.synthesize(&view).unwrap()).unwrap(),
            r#"{"n":[{"v":[1.0,2.0]},{"k":"a","v":[3.0,4.0]}],"o":{"v":[5.0,6.0]},"z":1}"#
        );
        let pruned = SyntheticSource::new(&m).unwrap().without(&["n.v".to_string(), "o.v".to_string()]);
        assert_eq!(String::from_utf8(pruned.synthesize(&view).unwrap()).unwrap(), r#"{"n":[{},{"k":"a"}],"z":1}"#);
        let whole = SyntheticSource::new(&m).unwrap().without(&["n".to_string(), "z".to_string(), "o".to_string()]);
        assert_eq!(String::from_utf8(whole.synthesize(&view).unwrap()).unwrap(), "{}");
    }

    #[test]
    fn nested_objects_from_their_documents() {
        let m = synthetic(serde_json::json!({"properties": {
            "n": {"type": "nested", "properties": {
                "k": {"type": "keyword", "ignore_above": 3},
                "v": {"type": "long"},
                "inner": {"type": "nested", "properties": {"x": {"type": "long"}}}
            }},
            "all": {"type": "nested", "synthetic_source_keep": "all", "properties": {"y": {"type": "long"}}},
            "z": {"type": "long"}
        }}));
        assert_eq!(unsupported_reason(&m), None);
        // each document of the path in order, its values sorted as doc
        // values hold them, a value over ignore_above from its own document's
        // _ignored_source, an empty object as {}
        assert_eq!(
            round_trip(
                &m,
                r#"{"z": 1, "n": [{"v": [3, 1], "k": ["abcd", "a"], "inner": [{"x": 2}, {"x": 1}]}, {}, {"inner": {"x": 5}}],
                    "all": [{"y": 2}, {"y": 1}]}"#
            ),
            r#"{"all":[{"y":2},{"y":1}],"n":[{"inner":[{"x":2},{"x":1}],"k":["a","abcd"],"v":[1,3]},{},{"inner":{"x":5}}],"z":1}"#
        );
        // one document is an object
        assert_eq!(round_trip(&m, r#"{"n": {"v": 7}}"#), r#"{"n":{"v":7}}"#);
    }

    #[test]
    fn geo_points_from_doc_values() {
        // GeoPoint.toXContent of the quantized points, in doc values order
        // (the coordinates the reference's docvalue_fields print)
        let m = synthetic(serde_json::json!({"properties": {"p": {"type": "geo_point"}}}));
        assert_eq!(unsupported_reason(&m), None);
        assert_eq!(
            round_trip(&m, r#"{"p": [{"lat": 41.12, "lon": -71.34}, "POINT (-71.34 41.12)", [1.5, -2.5]]}"#),
            r#"{"p":[{"lat":-2.5000000186264515,"lon":1.4999999944120646},{"lat":41.1199999647215,"lon":-71.34000004269183},{"lat":41.1199999647215,"lon":-71.34000004269183}]}"#
        );
    }

    fn keep_arrays(mapping: serde_json::Value) -> Mapping {
        let mut m = synthetic(mapping);
        m.source.keep = SourceKeepMode::Arrays;
        m
    }

    fn sorted_doc_values(fields: &[DocField]) -> Vec<(String, Vec<u8>)> {
        fields
            .iter()
            .filter_map(|f| match &f.doc_value {
                Some(DocValue::Sorted(b)) => Some((f.name.clone(), b.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn malformed_values_are_kept_in_binary_doc_values() {
        let m = synthetic(serde_json::json!({"properties": {
            "n": {"type": "long", "ignore_malformed": true},
            "d": {"type": "date", "ignore_malformed": true},
            "ip": {"type": "ip", "ignore_malformed": true},
            "f": {"type": "double", "ignore_malformed": true},
            "k": {"type": "integer", "ignore_malformed": true, "synthetic_source_keep": "arrays"},
            "b": {"type": "boolean", "ignore_malformed": true}
        }}));
        // the field's own values, then the malformed ones in their sorted
        // encoded order (ValueOrdering.SORTED: duplicates kept)
        let doc = r#"{"n": "abc", "d": {"a": [1, "x"]}, "ip": "nope", "f": [1.5, "zz", 2, "yy", "zz"], "k": [3, "q", 1],
            "b": ["yes", true, 7]}"#;
        assert_eq!(
            round_trip(&m, doc),
            r#"{"b":[true,7,"yes"],"d":{"a":[1,"x"]},"f":[1.5,2.0,"yy","zz","zz"],"ip":"nope","k":[3,1,"q"],"n":"abc"}"#
        );
        // a boolean field fails on an object whatever ignore_malformed says
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let e = parse_document(&m, "1", br#"{"b": {"x": 1}}"#, &seq).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "[1:8] Current token (START_OBJECT) not of boolean type");
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(&m, "1", doc.as_bytes(), &seq).unwrap();
        let names: Vec<&str> = parsed.fields.iter().map(|f| f.name.as_str()).collect();
        // SeparateCount.addToDoc: the binary field and its count where the
        // first value was met
        let at = names.iter().position(|n| *n == "n._ignore_malformed").unwrap();
        assert_eq!(names[at + 1], "n._ignore_malformed.counts");
        let field = |name: &str| parsed.fields.iter().find(|f| f.name == name).unwrap();
        let enc = |s: &str| xcontent_data::encode_token(&json::parse(s.as_bytes()).unwrap());
        // one value: as it is; more: each after its vInt length
        assert!(matches!(&field("n._ignore_malformed").doc_value, Some(DocValue::Binary(b)) if *b == enc(r#""abc""#)));
        assert!(matches!(field("f._ignore_malformed.counts").doc_value, Some(DocValue::Numeric(3))));
        assert!(field("f._ignore_malformed.counts").dv_skip_index);
        let mut expected = Vec::new();
        for v in [r#""yy""#, r#""zz""#, r#""zz""#] {
            expected.push(enc(v).len() as u8);
            expected.extend(enc(v));
        }
        assert!(matches!(&field("f._ignore_malformed").doc_value, Some(DocValue::Binary(b)) if *b == expected));
    }

    #[test]
    fn arrays_kept_by_their_offsets() {
        // field param - keep root array: only the fields keeping arrays
        // write them as sent
        let m = synthetic(serde_json::json!({"properties": {
            "kw_default": {"type": "keyword"},
            "kw_arrays": {"type": "keyword", "synthetic_source_keep": "arrays"},
            "int_arrays": {"type": "integer", "synthetic_source_keep": "arrays"},
            "d_arrays": {"type": "double", "synthetic_source_keep": "arrays"},
            "b_arrays": {"type": "boolean", "synthetic_source_keep": "arrays"},
            "ip_arrays": {"type": "ip", "synthetic_source_keep": "arrays"},
            "date_arrays": {"type": "date", "synthetic_source_keep": "arrays"}
        }}));
        let doc = r#"{"kw_default": ["B", "A"], "kw_arrays": ["B", "A", "B", null], "int_arrays": [2, 1, 2],
            "d_arrays": [[1.5], [], -2.0], "b_arrays": [true, false, true], "ip_arrays": ["10.0.0.2", "::1", "10.0.0.2"],
            "date_arrays": ["2020-01-02", "2020-01-01"]}"#;
        assert_eq!(
            round_trip(&m, doc),
            r#"{"b_arrays":[true,false,true],"d_arrays":[1.5,-2.0],"date_arrays":["2020-01-02T00:00:00.000Z","2020-01-01T00:00:00.000Z"],"int_arrays":[2,1,2],"ip_arrays":["10.0.0.2","::1","10.0.0.2"],"kw_arrays":["B","A","B",null],"kw_default":["A","B"]}"#
        );
        // a single value in an array, an empty array, only nulls; a value
        // outside an array records nothing
        let doc = r#"{"kw_arrays": ["x"], "int_arrays": [], "b_arrays": [null, null], "d_arrays": 3.0}"#;
        assert_eq!(round_trip(&m, doc), r#"{"b_arrays":[null,null],"d_arrays":3.0,"int_arrays":[],"kw_arrays":["x"]}"#);
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(&m, "1", doc.as_bytes(), &seq).unwrap();
        // the offsets fields in java.util.HashMap order (buckets 0, 1 and 1
        // of 16, the bucket's entries in insertion order), after the
        // document's fields
        assert_eq!(
            sorted_doc_values(&parsed.fields),
            [
                ("kw_arrays.offsets".to_string(), vec![2, 0]),
                ("int_arrays.offsets".to_string(), vec![0]),
                ("b_arrays.offsets".to_string(), vec![4, 1, 1]),
            ]
        );
        let names: Vec<&str> = parsed.fields.iter().map(|f| f.name.as_str()).collect();
        let first_offsets = names.iter().position(|n| n.ends_with(".offsets")).unwrap();
        assert!(names[..first_offsets].contains(&"d_arrays") && names[first_offsets..].contains(&"_seq_no"));
    }

    #[test]
    fn arrays_kept_under_the_index_setting() {
        // index param - field ordering: arrays of objects are kept as sent,
        // leaf arrays by their offsets
        let m = keep_arrays(serde_json::json!({"properties": {
            "a": {"type": "keyword"},
            "b": {"properties": {"aa": {"type": "keyword"}, "bb": {"type": "keyword"}}},
            "c": {"type": "keyword"},
            "d": {"properties": {"aa": {"type": "keyword"}, "bb": {"type": "keyword"}}}
        }}));
        let doc = r#"{ "c": ["30", "20", "10"], "d": [ { "bb": 10, "aa": 20 }, { "aa": 30, "bb": 40 } ], "a": 2, "b": [ { "bb": 100, "aa": 200 }, { "aa": 300, "bb": 400 } ] }"#;
        assert_eq!(
            round_trip(&m, doc),
            r#"{"a":"2","b":[{"bb":100,"aa":200},{"aa":300,"bb":400}],"c":["30","20","10"],"d":[{"bb":10,"aa":20},{"aa":30,"bb":40}]}"#
        );
        // index param - object array within array
        let m = keep_arrays(serde_json::json!({"properties": {"stored": {"properties": {"path": {"properties": {"to": {"properties": {
            "trace": {"type": "keyword"}, "values": {"type": "integer"}
        }}}}}}}}));
        let doc = r#"{ "stored": [ { "path": [{ "to": { "trace": "A", "values": [2, 1] } }, { "to": { "trace": "B", "values": [2, 1] } } ] }, { "path": { "to": { "trace": "C", "values": 3 } } } ] }"#;
        assert_eq!(
            round_trip(&m, doc),
            r#"{"stored":[{"path":[{"to":{"trace":"A","values":[2,1]}},{"to":{"trace":"B","values":[2,1]}}]},{"path":{"to":{"trace":"C","values":3}}}]}"#
        );
    }

    #[test]
    fn values_in_the_array_scope_are_kept_one_by_one() {
        // an array of objects that keeps none: a field keeping arrays below
        // it keeps each of its values (SOURCE_KEEP_ARRAYS_IN_ARRAY), and
        // records no offsets
        let m = synthetic(serde_json::json!({"properties": {"o": {"properties": {
            "f": {"type": "keyword", "synthetic_source_keep": "arrays"},
            "g": {"type": "keyword"}
        }}}}));
        let doc = r#"{"o": [{"f": "b", "g": "y"}, {"f": ["c", "a"], "g": "x"}]}"#;
        assert_eq!(round_trip(&m, doc), r#"{"o":{"f":["b","c","a"],"g":["x","y"]}}"#);
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(&m, "1", doc.as_bytes(), &seq).unwrap();
        assert!(sorted_doc_values(&parsed.fields).is_empty());
    }

    #[test]
    fn fields_without_offsets_keep_their_arrays_in_ignored_source() {
        // a stored keyword and a text field keep arrays whole
        let m = synthetic(serde_json::json!({"properties": {
            "k": {"type": "keyword", "store": true, "synthetic_source_keep": "arrays"},
            "t": {"type": "text", "store": true, "synthetic_source_keep": "arrays"},
            "m": {"type": "keyword", "synthetic_source_keep": "arrays", "fields": {"r": {"type": "keyword"}}}
        }}));
        let doc = r#"{"k": ["b", "a", "b"], "t": ["y", "x"], "m": ["2", "1"]}"#;
        assert_eq!(round_trip(&m, doc), r#"{"k":["b","a","b"],"m":["2","1"],"t":["y","x"]}"#);
    }

    #[test]
    fn oversized_offsets_keep_the_array_in_ignored_source() {
        let m = synthetic(serde_json::json!({"properties": {
            "b": {"type": "boolean", "synthetic_source_keep": "arrays"},
            "k": {"type": "keyword", "ignore_above": 3, "synthetic_source_keep": "arrays"}
        }}));
        // one byte per slot: more slots than a term can hold
        let mut values = vec!["true"; 33_000];
        values[7] = "false";
        values.push("null");
        let doc = format!(r#"{{"b": [{}]}}"#, values.join(","));
        let seq = SeqNos { version: 1, seq_no: 0, primary_term: 1 };
        let parsed = parse_document(&m, "1", doc.as_bytes(), &seq).unwrap();
        assert!(sorted_doc_values(&parsed.fields).is_empty());
        assert_eq!(round_trip(&m, &doc), format!(r#"{{"b":[{}]}}"#, values.join(",")));
        // a value over ignore_above takes no slot but keeps its place
        let mut words = vec![r#""a""#; 33_000];
        words.insert(5, r#""long""#);
        let doc = format!(r#"{{"k": [{}]}}"#, words.join(","));
        assert_eq!(round_trip(&m, &doc), format!(r#"{{"k":[{}]}}"#, words.join(",")));
    }

    #[test]
    fn store_array_source_keeps_arrays() {
        let m = Mapping::parse(&serde_json::json!({"properties": {"o": {"store_array_source": true, "properties": {}}}})).unwrap();
        let Some(Mapper::Object(o)) = m.root.properties.get("o") else { panic!("an object") };
        assert_eq!(o.source_keep, Some(SourceKeepMode::Arrays));
    }
}
