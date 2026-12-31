// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DenseVectorFieldMapper.java
//     (Builder, ElementType, VectorSimilarity, VectorIndexType, the index options classes,
//     RescoreVector, parseIndexOptions, parseOnDiskMerge, parseConfidenceInterval)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (Builder.parse,
//     Parameter.getValue / isConfigured / mergeValue, Builder.mergeFromBuilder, notInMultiFields)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java
//     (nodeBooleanValue, nodeIntegerValue, nodeDoubleValue, nodeMapValue)
//
// The `dense_vector` field mapper's parameters as a mapping defines them:
// parsing (in the map's order, each parameter failing when parsed), the
// defaults Elasticsearch derives from the other parameters, validate(), the
// mapping source, and the merge rules of a mapping update.
//
// The builder's defaults are lazy suppliers in Elasticsearch: a parameter
// left out takes the default the other parameters give once all are parsed,
// but `similarity: null` takes the default of the moment it is parsed (an
// enum parameter's parser returns the default for null), so the parameters
// parsed before it decide (index, element_type). Parameter.isConfigured
// compares a given value with the final default.
//
// JVM artifacts not carried over: the Parameter<T> objects and the index
// options class hierarchy (one struct with the type's fields here). Not
// reproducible: the order Map.of iterates the element type names in, and the
// identity hash codes Object.toString prints for the index options classes
// without a toString of their own (both differ from one JVM to the next;
// DIVERGENCES D-0021).

use serde_json::{Map, Value};

use super::{
    bool_param, builder_param, failed, iae, int_param, java_class_name, java_text, mpe, parse_meta, remaining_fields,
    restricted, Echo, FieldMapping, LeafKind, MappingError, Pending,
};
use crate::java_fmt::java_float;

/// Lucene99HnswVectorsFormat.DEFAULT_MAX_CONN and DEFAULT_BEAM_WIDTH
const DEFAULT_M: i32 = 16;
const DEFAULT_EF_CONSTRUCTION: i32 = 100;
const MAX_DIMS_COUNT: i32 = 4096;
const MAX_DIMS_COUNT_BIT: i32 = 4096 * 8;
const BBQ_MIN_DIMS: i32 = 64;
const DEFAULT_OVERSAMPLE: f32 = 3.0;
/// the dimension count from which bbq_hnsw is the default index type
const BBQ_DIMS_DEFAULT_THRESHOLD: i32 = 384;

/// namesToElementType.keySet() as a 9.6.0 node printed it; a Map.of key set
/// iterates in an order salted per JVM (DIVERGENCES D-0021)
const ELEMENT_TYPE_NAMES: &str = "[float, bit, bfloat16, byte]";
/// EnumSet.allOf(VectorSimilarity.class) order
const SIMILARITIES: [&str; 4] = ["l2_norm", "cosine", "dot_product", "max_inner_product"];
/// Builder.getParameters() order
const PARAMS: [&str; 6] = ["element_type", "dims", "index", "similarity", "index_options", "meta"];

const ON_DISK_RESCORE_UNSUPPORTED: &str = "on_disk_rescore is only supported for indexed and quantized vector types";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementType {
    Byte,
    Float,
    Bfloat16,
    Bit,
}

impl ElementType {
    /// toString: the lower-case name
    pub fn name(self) -> &'static str {
        match self {
            ElementType::Byte => "byte",
            ElementType::Float => "float",
            ElementType::Bfloat16 => "bfloat16",
            ElementType::Bit => "bit",
        }
    }

    fn from_name(s: &str) -> Option<Self> {
        [ElementType::Byte, ElementType::Float, ElementType::Bfloat16, ElementType::Bit].into_iter().find(|e| e.name() == s)
    }

    /// ElementType.defaultSimilarity
    pub fn default_similarity(self) -> VectorSimilarity {
        if self == ElementType::Bit {
            VectorSimilarity::L2Norm
        } else {
            VectorSimilarity::Cosine
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorSimilarity {
    L2Norm,
    Cosine,
    DotProduct,
    MaxInnerProduct,
}

impl VectorSimilarity {
    pub fn name(self) -> &'static str {
        SIMILARITIES[self as usize]
    }

    fn from_name(s: &str) -> Option<Self> {
        [VectorSimilarity::L2Norm, VectorSimilarity::Cosine, VectorSimilarity::DotProduct, VectorSimilarity::MaxInnerProduct]
            .into_iter()
            .find(|v| v.name() == s)
    }
}

/// VectorIndexType, but bbq_disk (refused when parsed: not supported yet).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexType {
    Hnsw,
    Int8Hnsw,
    Int4Hnsw,
    Flat,
    Int8Flat,
    Int4Flat,
    BbqHnsw,
    BbqFlat,
}

impl IndexType {
    const ALL: [IndexType; 8] = [
        IndexType::Hnsw,
        IndexType::Int8Hnsw,
        IndexType::Int4Hnsw,
        IndexType::Flat,
        IndexType::Int8Flat,
        IndexType::Int4Flat,
        IndexType::BbqHnsw,
        IndexType::BbqFlat,
    ];

    pub fn name(self) -> &'static str {
        match self {
            IndexType::Hnsw => "hnsw",
            IndexType::Int8Hnsw => "int8_hnsw",
            IndexType::Int4Hnsw => "int4_hnsw",
            IndexType::Flat => "flat",
            IndexType::Int8Flat => "int8_flat",
            IndexType::Int4Flat => "int4_flat",
            IndexType::BbqHnsw => "bbq_hnsw",
            IndexType::BbqFlat => "bbq_flat",
        }
    }

    fn supports_element_type(self, e: ElementType) -> bool {
        matches!(self, IndexType::Hnsw | IndexType::Flat) || matches!(e, ElementType::Float | ElementType::Bfloat16)
    }

    fn supports_dimension(self, dims: i32) -> bool {
        match self {
            IndexType::Int4Hnsw | IndexType::Int4Flat => dims % 2 == 0,
            IndexType::BbqHnsw | IndexType::BbqFlat => dims >= BBQ_MIN_DIMS,
            _ => true,
        }
    }

    /// the simple name of the options class (Object.toString)
    fn class_name(self) -> &'static str {
        match self {
            IndexType::Hnsw => "HnswIndexOptions",
            IndexType::Int8Hnsw => "Int8HnswIndexOptions",
            IndexType::Int4Hnsw => "Int4HnswIndexOptions",
            IndexType::Flat => "FlatIndexOptions",
            IndexType::Int8Flat => "Int8FlatIndexOptions",
            IndexType::Int4Flat => "Int4FlatIndexOptions",
            IndexType::BbqHnsw => "BBQHnswIndexOptions",
            IndexType::BbqFlat => "BBQFlatIndexOptions",
        }
    }
}

/// A DenseVectorIndexOptions: the fields a type does not have hold their
/// defaults (m 16, ef_construction 100, flat_index_threshold -1, no
/// rescore_vector, no confidence_interval).
#[derive(Clone, Debug)]
pub struct IndexOptions {
    pub ty: IndexType,
    pub m: i32,
    pub ef_construction: i32,
    pub flat_index_threshold: i32,
    pub on_disk_rescore: bool,
    /// RescoreVector.oversample
    pub rescore_oversample: Option<f32>,
    pub confidence_interval: Option<f32>,
    pub on_disk_merge: bool,
}

impl IndexOptions {
    fn new(ty: IndexType) -> Self {
        IndexOptions {
            ty,
            m: DEFAULT_M,
            ef_construction: DEFAULT_EF_CONSTRUCTION,
            flat_index_threshold: -1,
            on_disk_rescore: false,
            rescore_oversample: None,
            confidence_interval: None,
            on_disk_merge: false,
        }
    }

    /// DenseVectorIndexOptions.equals: the type, on_disk_merge and the
    /// type's doEquals (bbq_flat compares nothing else; floats as
    /// Float.compare / Float.equals compare them).
    pub fn same(&self, o: &IndexOptions) -> bool {
        let bits = |f: Option<f32>| f.map(f32::to_bits);
        self.ty == o.ty
            && self.on_disk_merge == o.on_disk_merge
            && (self.ty == IndexType::BbqFlat
                || (self.m == o.m
                    && self.ef_construction == o.ef_construction
                    && self.flat_index_threshold == o.flat_index_threshold
                    && self.on_disk_rescore == o.on_disk_rescore
                    && bits(self.rescore_oversample) == bits(o.rescore_oversample)
                    && bits(self.confidence_interval) == bits(o.confidence_interval)))
    }

    /// updatableTo: the index types a mapping update may switch to (an HNSW
    /// graph never to fewer connections, which merges would break).
    fn updatable_to(&self, u: &IndexOptions) -> bool {
        use IndexType::*;
        let more_connections = u.m >= self.m;
        match self.ty {
            Flat => true,
            Int8Flat => matches!(u.ty, Int8Flat | Hnsw | Int8Hnsw | Int4Hnsw | BbqHnsw | Int4Flat | BbqFlat),
            Int4Flat => matches!(u.ty, Int4Flat | Hnsw | Int8Hnsw | Int4Hnsw | BbqHnsw | BbqFlat),
            Hnsw => matches!(u.ty, Hnsw | Int8Hnsw | Int4Hnsw | BbqHnsw) && more_connections,
            Int8Hnsw => matches!(u.ty, Int8Hnsw | Int4Hnsw | BbqHnsw) && more_connections,
            Int4Hnsw => matches!(u.ty, Int4Hnsw | BbqHnsw) && more_connections,
            BbqHnsw => u.ty == BbqHnsw && more_connections,
            BbqFlat => matches!(u.ty, BbqFlat | BbqHnsw),
        }
    }

    /// Objects.toString, the parameter's conflict serializer.
    pub fn java_string(&self) -> String {
        // RescoreVector, a record: RescoreVector[oversample=3.0]
        let rescore = |absent: &str| match self.rescore_oversample {
            Some(o) => format!("RescoreVector[oversample={}]", java_float(o)),
            None => absent.to_string(),
        };
        match self.ty {
            IndexType::Hnsw => format!(
                "{{type=hnsw, m={}, ef_construction={}, flat_index_threshold={}, on_disk_merge={}}}",
                self.m, self.ef_construction, self.flat_index_threshold, self.on_disk_merge
            ),
            IndexType::Int8Hnsw | IndexType::Int4Hnsw => format!(
                "{{type={}, m={}, ef_construction={}, on_disk_rescore={}, rescore_vector={}, flat_index_threshold={}, on_disk_merge={}}}",
                self.ty.name(),
                self.m,
                self.ef_construction,
                self.on_disk_rescore,
                rescore("none"),
                self.flat_index_threshold,
                self.on_disk_merge
            ),
            IndexType::Int4Flat => format!("{{type=int4_flat, rescore_vector={}, on_disk_merge={}}}", rescore("null"), self.on_disk_merge),
            _ => format!(
                "org.elasticsearch.index.mapper.vectors.DenseVectorFieldMapper${}@{:x}",
                self.ty.class_name(),
                self.java_hash_code()
            ),
        }
    }

    /// hashCode: Objects.hash(type, onDiskMerge, doHashCode()). The enum's
    /// identity hash is not reproducible; its name's String.hashCode stands
    /// in for it.
    fn java_hash_code(&self) -> u32 {
        use core_codec_lucene::java_hash::string_hash_code;
        let hash = |items: &[i32]| items.iter().fold(1i32, |h, &x| h.wrapping_mul(31).wrapping_add(x));
        let float = |f: Option<f32>| f.map_or(0, |f| f.to_bits() as i32);
        let boolean = |b: bool| if b { 1231 } else { 1237 };
        let ty = string_hash_code(self.ty.name());
        let own = match self.ty {
            IndexType::Flat => hash(&[ty]),
            IndexType::BbqFlat => {
                string_hash_code("org.elasticsearch.index.mapper.vectors.DenseVectorFieldMapper$BBQFlatIndexOptions")
            }
            IndexType::BbqHnsw => hash(&[
                self.m,
                self.ef_construction,
                boolean(self.on_disk_rescore),
                float(self.rescore_oversample),
                self.flat_index_threshold,
            ]),
            _ => hash(&[float(self.rescore_oversample), float(self.confidence_interval)]),
        };
        hash(&[ty, boolean(self.on_disk_merge), own]) as u32
    }

    /// toXContent: the type's doXContentFragment, then on_disk_merge when set.
    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("type".into(), self.ty.name().into());
        let hnsw = |o: &mut Map<String, Value>| {
            o.insert("m".into(), self.m.into());
            o.insert("ef_construction".into(), self.ef_construction.into());
        };
        let confidence = |o: &mut Map<String, Value>| {
            if let Some(c) = self.confidence_interval {
                o.insert("confidence_interval".into(), float_value(c));
            }
        };
        let on_disk_rescore = |o: &mut Map<String, Value>| {
            if self.on_disk_rescore {
                o.insert("on_disk_rescore".into(), true.into());
            }
        };
        let rescore = |o: &mut Map<String, Value>| {
            if let Some(r) = self.rescore_oversample {
                let mut v = Map::new();
                v.insert("oversample".into(), float_value(r));
                o.insert("rescore_vector".into(), Value::Object(v));
            }
        };
        let threshold = |o: &mut Map<String, Value>| {
            if self.flat_index_threshold >= 0 {
                o.insert("flat_index_threshold".into(), self.flat_index_threshold.into());
            }
        };
        match self.ty {
            IndexType::Hnsw => {
                hnsw(&mut o);
                threshold(&mut o);
            }
            IndexType::Int8Hnsw | IndexType::Int4Hnsw => {
                hnsw(&mut o);
                confidence(&mut o);
                on_disk_rescore(&mut o);
                rescore(&mut o);
                threshold(&mut o);
            }
            IndexType::Flat => {}
            IndexType::Int8Flat | IndexType::Int4Flat => {
                confidence(&mut o);
                rescore(&mut o);
            }
            IndexType::BbqHnsw => {
                hnsw(&mut o);
                on_disk_rescore(&mut o);
                rescore(&mut o);
                threshold(&mut o);
            }
            IndexType::BbqFlat => rescore(&mut o),
        }
        if self.on_disk_merge {
            o.insert("on_disk_merge".into(), true.into());
        }
        Value::Object(o)
    }
}

/// A float field as XContentBuilder writes it (Float.toString). The f64 of
/// those digits renders them alike in the range the options take.
pub(super) fn float_value(f: f32) -> Value {
    let digits: f64 = java_float(f).parse().expect("Float.toString of a finite float is a number");
    serde_json::Number::from_f64(digits).map_or(Value::Null, Value::Number)
}

/// The parameters of a dense_vector field beyond FieldMapping's `index`.
#[derive(Clone, Debug)]
pub struct DenseVector {
    pub element_type: ElementType,
    /// None until a mapping or the first document sets it
    pub dims: Option<i32>,
    pub similarity: Option<VectorSimilarity>,
    /// None: the codec's default vectors format
    pub index_options: Option<IndexOptions>,
}

impl DenseVector {
    /// The mapping source parameters (Builder.toXContent): element_type
    /// unless float (always in a vectordb index mode), dims once set, index always (alwaysSerialize),
    /// similarity and index_options whenever not null.
    pub fn write_params(&self, index: bool, vectordb: bool, include_defaults: bool, put: &mut impl FnMut(&str, Value)) {
        // the builder's default is bfloat16 in a vectordb index mode, where
        // element_type is always written (alwaysSerialize); dims,
        // similarity and index_options only when set (their serializer
        // checks: not null), with the defaults too
        if vectordb || include_defaults || self.element_type != ElementType::Float {
            put("element_type", self.element_type.name().into());
        }
        if let Some(d) = self.dims {
            put("dims", d.into());
        }
        put("index", index.into());
        if let Some(s) = self.similarity {
            put("similarity", s.name().into());
        }
        if let Some(io) = &self.index_options {
            put("index_options", io.to_json());
        }
    }
}

/// Builder.defaultIndexOptions for an index created on this version: none
/// without float or bfloat16 elements, an index, and the dimension count
/// (the choice waits for it); bbq_hnsw from 384 dimensions, else int8_hnsw.
/// (bbq_disk is the default only where a vectors format provider allows it,
/// which needs a license above trial.)
pub(crate) fn default_index_options(element: ElementType, index: bool, dims: Option<i32>) -> Option<IndexOptions> {
    if !matches!(element, ElementType::Float | ElementType::Bfloat16) || !index {
        return None;
    }
    if dims? >= BBQ_DIMS_DEFAULT_THRESHOLD {
        return Some(IndexOptions { rescore_oversample: Some(DEFAULT_OVERSAMPLE), ..IndexOptions::new(IndexType::BbqHnsw) });
    }
    Some(IndexOptions::new(IndexType::Int8Hnsw))
}

/// The similarity parameter's default: the element type's when indexed.
fn default_similarity(element: ElementType, index: bool) -> Option<VectorSimilarity> {
    index.then(|| element.default_similarity())
}

fn same_options(a: Option<&IndexOptions>, b: Option<&IndexOptions>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.same(b),
        (None, None) => true,
        _ => false,
    }
}

/// What validate() throws.
#[derive(Debug)]
pub enum Invalid {
    /// a MapperParsingException
    Mpe(String),
    /// an IllegalArgumentException
    Iae(String),
}

/// The values validate() looks at, and whether similarity and
/// index_options are configured (given, and not their default).
struct State<'a> {
    element: ElementType,
    dims: Option<i32>,
    index: bool,
    similarity: Option<VectorSimilarity>,
    similarity_configured: bool,
    index_options: Option<&'a IndexOptions>,
    index_options_configured: bool,
}

/// Builder.validate(): each parameter's validators in getParameters() order.
fn validate(s: &State) -> Result<(), Invalid> {
    if let Some(dims) = s.dims {
        let (min, max) = if s.element == ElementType::Bit { (8, MAX_DIMS_COUNT_BIT) } else { (1, MAX_DIMS_COUNT) };
        if dims < min || dims > max {
            return Err(Invalid::Mpe(format!(
                "The number of dimensions should be in the range [{min}, {max}] but was [{dims}]"
            )));
        }
        if s.element == ElementType::Bit && dims % 8 != 0 {
            return Err(Invalid::Mpe(format!("The number of dimensions for should be a multiple of 8 but was [{dims}]")));
        }
    }
    if s.index {
        if s.similarity.is_none() {
            return Err(Invalid::Iae("Field [index] requires field [similarity] to be configured and not null".into()));
        }
    } else {
        if s.similarity_configured && s.similarity.is_some() {
            return Err(Invalid::Iae(
                "Field [similarity] can only be specified for a field of type [dense_vector] when it is indexed".into(),
            ));
        }
        if s.index_options_configured && s.index_options.is_some() {
            return Err(Invalid::Iae(
                "Field [index_options] can only be specified for a field of type [dense_vector] when it is indexed".into(),
            ));
        }
    }
    if s.element == ElementType::Bit && s.similarity.is_some_and(|v| v != VectorSimilarity::L2Norm) {
        return Err(Invalid::Iae("The [l2_norm] similarity is the only supported similarity for bit vectors".into()));
    }
    if let Some(io) = s.index_options {
        if let Some(dims) = s.dims {
            if !io.ty.supports_dimension(dims) {
                let name = io.ty.name();
                return Err(Invalid::Iae(if matches!(io.ty, IndexType::BbqHnsw | IndexType::BbqFlat) {
                    format!("{name} does not support dimensions fewer than {BBQ_MIN_DIMS}; provided={dims}")
                } else {
                    format!("{name} only supports even dimensions; provided={dims}")
                }));
            }
        }
        if !io.ty.supports_element_type(s.element) {
            return Err(Invalid::Iae(format!(
                "[element_type] cannot be [{}] when using index type [{}]",
                s.element.name(),
                io.ty.name()
            )));
        }
    }
    Ok(())
}

/// A ClassCastException of a cast to `target` (a java.base class).
pub(super) fn class_cast(v: &Value, target: &str) -> MappingError {
    let class = java_class_name(v);
    failed(
        "class_cast_exception",
        format!("class {class} cannot be cast to class {target} ({class} and {target} are in module java.base of loader 'bootstrap')"),
    )
}

/// The dense_vector TypeParser's context validator (notInMultiFields).
pub(super) fn not_in_multi_fields(name: &str) -> MappingError {
    mpe(format!("Field [{name}] of type [dense_vector] can't be used in multifields"))
}

/// FieldMapper.Builder.parse with the dense_vector builder's parameters for
/// a field named `name` at `full`, then validate().
pub(super) fn parse(
    full: &str,
    name: &str,
    obj: &Map<String, Value>,
    pending: &mut Pending,
) -> Result<FieldMapping, MappingError> {
    let seq = pending.next_seq();
    let mut multi_fields = Vec::new();
    let mut source_keep = None;
    let mut copy_to = Vec::new();
    // given values (Parameter.isSet); similarity and index_options may be
    // set to null
    let mut element: Option<ElementType> = None;
    let mut dims: Option<i32> = None;
    let mut index: Option<bool> = None;
    let mut similarity: Option<Option<VectorSimilarity>> = None;
    let mut index_options: Option<Option<IndexOptions>> = None;
    let mut meta = None;
    // Builder: bfloat16 elements by default in a vectordb index mode;
    // indexed by default unless the index leaves fields out of the index
    // by default (index.mapping.index_disabled_by_default) and is not
    // search-optimized
    let default_element = if pending.vectordb { ElementType::Bfloat16 } else { ElementType::Float };
    let default_index = !pending.columnar.is_some_and(|c| c.index_disabled_by_default && !c.search_optimized);
    for (k, v) in obj {
        if builder_param(k, v, full, name, false, &mut multi_fields, &mut source_keep, &mut copy_to, pending)? {
            continue;
        }
        let k = k.as_str();
        if !PARAMS.contains(&k) {
            return Err(mpe(format!("unknown parameter [{k}] on mapper [{name}] of type [dense_vector]")));
        }
        if v.is_null() && !matches!(k, "similarity" | "index_options") {
            return Err(mpe(format!("[{k}] on mapper [{name}] of type [dense_vector] must not have a [null] value")));
        }
        match k {
            "element_type" => {
                let Value::String(s) = v else {
                    return Err(class_cast(v, "java.lang.String"));
                };
                element = Some(ElementType::from_name(s).ok_or_else(|| {
                    mpe(format!("invalid element_type [{s}]; available types are {ELEMENT_TYPE_NAMES}"))
                })?);
            }
            "dims" => {
                // only an Integer: a JSON number that fits an int
                let int = match v {
                    Value::Number(n) if !n.is_f64() => n.as_i64().and_then(|i| i32::try_from(i).ok()),
                    _ => None,
                };
                dims = Some(int.ok_or_else(|| {
                    mpe(format!("Property [dims] on field [{name}] must be an integer but got [{}]", java_text(v)))
                })?);
            }
            "index" => index = Some(bool_param(v, k)?),
            "similarity" => {
                similarity = Some(if v.is_null() {
                    default_similarity(element.unwrap_or(default_element), index.unwrap_or(default_index))
                } else {
                    VectorSimilarity::from_name(&restricted(v, k, &SIMILARITIES)?)
                });
            }
            "index_options" => {
                index_options = Some(match v {
                    Value::Null => None,
                    Value::Object(o) => parse_index_options(full, name, o, pending)?,
                    other => return Err(class_cast(other, "java.util.Map")),
                });
            }
            _ => meta = parse_meta(name, v)?,
        }
    }
    let element = element.unwrap_or(default_element);
    let index = index.unwrap_or(default_index);
    let similarity_default = default_similarity(element, index);
    let options_default = default_index_options(element, index, dims);
    let similarity_value = similarity.unwrap_or(similarity_default);
    let options_value = index_options.clone().unwrap_or_else(|| options_default.clone());
    let state = State {
        element,
        dims,
        index,
        similarity: similarity_value,
        similarity_configured: similarity.is_some() && similarity_value != similarity_default,
        index_options: options_value.as_ref(),
        index_options_configured: index_options.is_some()
            && !same_options(options_value.as_ref(), options_default.as_ref()),
    };
    validate(&state).map_err(|e| match e {
        Invalid::Mpe(m) => mpe(m),
        Invalid::Iae(m) => iae(m),
    })?;
    multi_fields.sort_by(|a: &FieldMapping, b: &FieldMapping| a.full_path.encode_utf16().cmp(b.full_path.encode_utf16()));
    Ok(FieldMapping {
        full_path: full.to_string(),
        kind: LeafKind::DenseVector(Box::new(DenseVector {
            element_type: element,
            dims,
            similarity: similarity_value,
            index_options: options_value,
        })),
        index,
        doc_values: false,
        store: false,
        time_series_dimension: false,
        time_series_metric: None,
        multi_fields,
        echo: Echo { meta, ..Echo::default() },
        source_keep,
        copy_to,
        seq,
        script: None,
    })
}

/// The index_options map as parseIndexOptions consumes it: each option
/// removed once read (a null value reads as absent), the rest reported.
struct OptionsMap<'a> {
    entries: Vec<(&'a String, &'a Value)>,
}

impl<'a> OptionsMap<'a> {
    fn remove(&mut self, key: &str) -> Option<&'a Value> {
        let i = self.entries.iter().position(|(k, _)| k.as_str() == key)?;
        let (_, v) = self.entries.remove(i);
        (!v.is_null()).then_some(v)
    }
}

/// XContentMapValues.nodeBooleanValue(node, default)
fn node_bool(v: Option<&Value>, default: bool) -> Result<bool, MappingError> {
    v.map_or(Ok(default), |v| bool_param(v, ""))
}

/// XContentMapValues.nodeIntegerValue(node, default)
fn node_int(v: Option<&Value>, default: i32) -> Result<i32, MappingError> {
    v.map_or(Ok(default), int_param)
}

/// XContentMapValues.nodeDoubleValue: a number's double value, anything
/// else through Double.parseDouble(toString()).
pub(super) fn node_double(v: &Value) -> Result<f64, MappingError> {
    if let Value::Number(n) = v {
        return Ok(n.as_f64().unwrap_or(f64::NAN));
    }
    let text = java_text(v);
    // FloatingDecimal.readJavaFormatString: trimmed, an optional sign,
    // NaN / Infinity or a decimal with an optional f/d suffix
    let t = text.trim_matches(|c: char| c <= ' ');
    if t.is_empty() {
        return Err(failed("number_format_exception", "empty String"));
    }
    let (sign, unsigned) = match t.strip_prefix('-') {
        Some(rest) => (-1.0, rest),
        None => (1.0, t.strip_prefix('+').unwrap_or(t)),
    };
    let parsed = match unsigned {
        "NaN" => Some(f64::NAN),
        "Infinity" => Some(f64::INFINITY),
        _ => {
            let body = unsigned.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(unsigned);
            let decimal = body.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
                && body.bytes().next().is_some_and(|b| b.is_ascii_digit() || b == b'.');
            if decimal {
                body.parse::<f64>().ok()
            } else {
                None
            }
        }
    };
    parsed.map(|d| sign * d).ok_or_else(|| failed("number_format_exception", format!("For input string: \"{t}\"")))
}

/// parseConfidenceInterval: a float when given, any value. The mapping
/// keeps it; no vectors format reads it any more. Given on an index of
/// this version, it is a deprecation warning once it has parsed.
fn confidence_interval(name: &str, v: Option<&Value>) -> Result<Option<f32>, MappingError> {
    let Some(v) = v else {
        return Ok(None);
    };
    let value = node_double(v)? as f32;
    crate::header_warning::add_warning(&format!(
        "Parameter [confidence_interval] in [index_options] for dense_vector field [{name}] is deprecated and will be removed in a future version"
    ));
    Ok(Some(value))
}

/// RescoreVector.fromIndexOptions for an index created on this version
/// (zero allowed: no rescoring).
fn rescore_vector(v: Option<&Value>, full: &str, pending: &mut Pending) -> Result<Option<f32>, MappingError> {
    let Some(v) = v else {
        return Ok(None);
    };
    let Value::Object(o) = v else {
        return Err(failed(
            "parse_exception",
            format!("rescore_vector should be a map but was of type: class {}", java_class_name(v)),
        ));
    };
    let Some(n) = o.get("oversample").filter(|n| !n.is_null()) else {
        return Err(iae("Invalid rescore_vector value. Missing required field oversample"));
    };
    let oversample = node_double(n)? as f32;
    if oversample < 1.0 && oversample != 0.0 {
        return Err(iae("oversample must be greater than 1 or exactly 0"));
    } else if oversample > 10.0 {
        return Err(iae("oversample must be less than or equal to 10"));
    }
    if oversample.is_nan() {
        // the mapping source would need XContentBuilder's NaN rendering
        pending.unsupported(format!("a NaN [rescore_vector.oversample] on field [{full}] is not supported yet"));
    }
    Ok(Some(oversample))
}

/// parseIndexOptions, then the type's parseIndexOptions: the options each
/// type reads, in the order it removes and parses them, then
/// checkNoRemainingFields. None: bbq_disk, not supported yet (pending).
fn parse_index_options(
    full: &str,
    name: &str,
    o: &Map<String, Value>,
    pending: &mut Pending,
) -> Result<Option<IndexOptions>, MappingError> {
    let mut map = OptionsMap { entries: o.iter().collect() };
    let Some(type_node) = map.remove("type") else {
        return Err(mpe("[index_options] requires field [type] to be configured"));
    };
    let type_name = java_text(type_node);
    if type_name == "bbq_disk" {
        pending.unsupported(format!("[index_options] type [bbq_disk] on field [{full}] is not supported yet"));
        return Ok(None);
    }
    let Some(ty) = IndexType::ALL.into_iter().find(|t| t.name() == type_name) else {
        return Err(mpe(format!("Unknown vector index options type [{type_name}] for field [{name}]")));
    };
    let mut io = IndexOptions::new(ty);
    io.on_disk_merge = node_bool(map.remove("on_disk_merge"), false)?;
    match ty {
        IndexType::Hnsw => {
            let (m, ef) = (map.remove("m"), map.remove("ef_construction"));
            let (threshold, on_disk_rescore) = (map.remove("flat_index_threshold"), map.remove("on_disk_rescore"));
            io.m = node_int(m, DEFAULT_M)?;
            io.ef_construction = node_int(ef, DEFAULT_EF_CONSTRUCTION)?;
            io.flat_index_threshold = node_int(threshold, -1)?;
            if node_bool(on_disk_rescore, false)? {
                return Err(iae(ON_DISK_RESCORE_UNSUPPORTED));
            }
        }
        IndexType::Int8Hnsw | IndexType::Int4Hnsw => {
            let (m, ef) = (map.remove("m"), map.remove("ef_construction"));
            io.confidence_interval = confidence_interval(name, map.remove("confidence_interval"))?;
            let (on_disk_rescore, threshold) = (map.remove("on_disk_rescore"), map.remove("flat_index_threshold"));
            io.m = node_int(m, DEFAULT_M)?;
            io.ef_construction = node_int(ef, DEFAULT_EF_CONSTRUCTION)?;
            io.on_disk_rescore = node_bool(on_disk_rescore, false)?;
            io.flat_index_threshold = node_int(threshold, -1)?;
            io.rescore_oversample = rescore_vector(map.remove("rescore_vector"), full, pending)?;
        }
        IndexType::Flat => {
            if node_bool(map.remove("on_disk_rescore"), false)? {
                return Err(iae(ON_DISK_RESCORE_UNSUPPORTED));
            }
        }
        IndexType::Int8Flat | IndexType::Int4Flat => {
            let on_disk_rescore = map.remove("on_disk_rescore");
            io.confidence_interval = confidence_interval(name, map.remove("confidence_interval"))?;
            io.rescore_oversample = rescore_vector(map.remove("rescore_vector"), full, pending)?;
            if node_bool(on_disk_rescore, false)? {
                return Err(iae(ON_DISK_RESCORE_UNSUPPORTED));
            }
        }
        IndexType::BbqHnsw => {
            let (m, ef) = (map.remove("m"), map.remove("ef_construction"));
            let (on_disk_rescore, threshold) = (map.remove("on_disk_rescore"), map.remove("flat_index_threshold"));
            io.m = node_int(m, DEFAULT_M)?;
            io.ef_construction = node_int(ef, DEFAULT_EF_CONSTRUCTION)?;
            io.on_disk_rescore = node_bool(on_disk_rescore, false)?;
            io.flat_index_threshold = node_int(threshold, -1)?;
            io.rescore_oversample =
                Some(rescore_vector(map.remove("rescore_vector"), full, pending)?.unwrap_or(DEFAULT_OVERSAMPLE));
        }
        IndexType::BbqFlat => {
            let on_disk_rescore = map.remove("on_disk_rescore");
            io.rescore_oversample =
                Some(rescore_vector(map.remove("rescore_vector"), full, pending)?.unwrap_or(DEFAULT_OVERSAMPLE));
            if node_bool(on_disk_rescore, false)? {
                return Err(iae(ON_DISK_RESCORE_UNSUPPORTED));
            }
        }
    }
    if !map.entries.is_empty() {
        return Err(mpe(format!(
            "Mapping definition for [{name}] has unsupported parameters: {}",
            remaining_fields(&map.entries)
        )));
    }
    Ok(Some(io))
}

/// A mapping update of a dense_vector field (Builder.mergeFromBuilder):
/// each parameter takes the incoming value when its merge validator
/// accepts it, else keeps its own and reports a conflict. `validate`
/// checks the parameters as merged, which the caller does after merging
/// the multi-fields and before reporting the conflicts.
pub struct Merge<'a> {
    pub conflicts: Vec<String>,
    state: State<'a>,
}

impl Merge<'_> {
    pub fn validate(&self) -> Result<(), Invalid> {
        validate(&self.state)
    }
}

pub fn merge<'a>(existing: &'a FieldMapping, mine: &'a DenseVector, incoming: &'a FieldMapping, theirs: &'a DenseVector) -> Merge<'a> {
    let mut conflicts = Vec::new();
    let mut conflict = |name: &str, from: String, to: String| {
        conflicts.push(format!("Cannot update parameter [{name}] from [{from}] to [{to}]"));
    };
    let shown = |v: Option<String>| v.unwrap_or_else(|| "null".to_string());
    let element = if mine.element_type == theirs.element_type {
        theirs.element_type
    } else {
        conflict("element_type", mine.element_type.name().into(), theirs.element_type.name().into());
        mine.element_type
    };
    // updateable from null once, by a mapping or the first document
    let dims = if mine.dims.is_none() || mine.dims == theirs.dims {
        theirs.dims
    } else {
        conflict("dims", shown(mine.dims.map(|d| d.to_string())), shown(theirs.dims.map(|d| d.to_string())));
        mine.dims
    };
    let index = if existing.index == incoming.index {
        incoming.index
    } else {
        conflict("index", existing.index.to_string(), incoming.index.to_string());
        existing.index
    };
    let similarity = if mine.similarity == theirs.similarity {
        theirs.similarity
    } else {
        let name = |s: Option<VectorSimilarity>| shown(s.map(|s| s.name().to_string()));
        conflict("similarity", name(mine.similarity), name(theirs.similarity));
        mine.similarity
    };
    let accepted = match (&mine.index_options, &theirs.index_options) {
        (None, _) | (_, None) => true,
        (Some(a), Some(b)) => a.same(b) || a.updatable_to(b),
    };
    let index_options = if accepted {
        theirs.index_options.as_ref()
    } else {
        let text = |io: &Option<IndexOptions>| shown(io.as_ref().map(IndexOptions::java_string));
        conflict("index_options", text(&mine.index_options), text(&theirs.index_options));
        mine.index_options.as_ref()
    };
    // every value is frozen before the merge: configured = not the default,
    // which for an unindexed field is null
    let state = State {
        element,
        dims,
        index,
        similarity,
        similarity_configured: true,
        index_options,
        index_options_configured: true,
    };
    Merge { conflicts, state }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::{Mapper, Mapping};
    use serde_json::json;

    fn field(def: Value) -> Result<FieldMapping, MappingError> {
        let m = Mapping::parse(&json!({"properties": {"v": def}}))?;
        match m.root.properties.get("v") {
            Some(Mapper::Leaf(f)) => Ok(f.clone()),
            _ => panic!("not a field"),
        }
    }

    fn vector(def: Value) -> (bool, DenseVector) {
        let f = field(def).unwrap();
        match f.kind {
            LeafKind::DenseVector(dv) => (f.index, *dv),
            _ => panic!("not a dense_vector"),
        }
    }

    fn reason(def: Value) -> String {
        field(def).unwrap_err().reason
    }

    #[test]
    fn defaults_follow_dims_and_element_type() {
        let (index, dv) = vector(json!({"type": "dense_vector"}));
        assert!(index);
        assert_eq!(dv.similarity, Some(VectorSimilarity::Cosine));
        assert!(dv.index_options.is_none(), "chosen once dims are known");
        let (_, dv) = vector(json!({"type": "dense_vector", "dims": 3}));
        assert_eq!(dv.index_options.unwrap().ty, IndexType::Int8Hnsw);
        let (_, dv) = vector(json!({"type": "dense_vector", "dims": 384}));
        let io = dv.index_options.unwrap();
        assert_eq!((io.ty, io.rescore_oversample), (IndexType::BbqHnsw, Some(3.0)));
        let (_, dv) = vector(json!({"type": "dense_vector", "dims": 3, "element_type": "byte"}));
        assert!(dv.index_options.is_none());
        let (_, dv) = vector(json!({"type": "dense_vector", "dims": 8, "element_type": "bit"}));
        assert_eq!(dv.similarity, Some(VectorSimilarity::L2Norm));
        let (index, dv) = vector(json!({"type": "dense_vector", "dims": 3, "index": false}));
        assert!(!index && dv.similarity.is_none() && dv.index_options.is_none());
        let (_, dv) = vector(json!({"type": "dense_vector", "dims": 64, "index_options": null}));
        assert!(dv.index_options.is_none(), "an explicit null is kept");
    }

    #[test]
    fn null_similarity_takes_the_default_of_its_moment() {
        // index parsed first: no default similarity for an unindexed field
        assert!(field(json!({"type": "dense_vector", "index": false, "similarity": null})).is_ok());
        // similarity parsed first: cosine, which index:false refuses
        assert_eq!(
            reason(json!({"type": "dense_vector", "similarity": null, "index": false})),
            "Failed to parse mapping: Field [similarity] can only be specified for a field of type [dense_vector] when it is indexed"
        );
        assert_eq!(
            reason(json!({"type": "dense_vector", "similarity": null, "element_type": "bit", "dims": 8})),
            "Failed to parse mapping: The [l2_norm] similarity is the only supported similarity for bit vectors"
        );
    }

    #[test]
    fn parse_failures_like_es() {
        let r = |def: Value| reason(def).trim_start_matches("Failed to parse mapping: ").to_string();
        assert_eq!(
            r(json!({"type": "dense_vector", "dims": 3.0})),
            "Property [dims] on field [v] must be an integer but got [3.0]"
        );
        assert_eq!(
            r(json!({"type": "dense_vector", "dims": 2147483648i64})),
            "Property [dims] on field [v] must be an integer but got [2147483648]"
        );
        assert_eq!(
            r(json!({"type": "dense_vector", "element_type": 1})),
            "class java.lang.Integer cannot be cast to class java.lang.String (java.lang.Integer and java.lang.String are in module java.base of loader 'bootstrap')"
        );
        assert_eq!(
            r(json!({"type": "dense_vector", "dims": 64, "index_options": {"type": "hnsw", "foo": 1, "bar": 2}})),
            "Mapping definition for [v] has unsupported parameters:  [foo : 1] [bar : 2]"
        );
        assert_eq!(
            r(json!({"type": "dense_vector", "dims": 3, "index_options": {"type": "int4_hnsw"}})),
            "int4_hnsw only supports even dimensions; provided=3"
        );
        assert_eq!(
            r(json!({"type": "dense_vector", "dims": 3, "index_options": {"type": "bbq_flat"}})),
            "bbq_flat does not support dimensions fewer than 64; provided=3"
        );
        assert_eq!(
            r(json!({"type": "dense_vector", "index": false, "index_options": {"type": "int4_hnsw"}, "dims": 3})),
            "Field [index_options] can only be specified for a field of type [dense_vector] when it is indexed"
        );
        assert_eq!(
            r(json!({"type": "dense_vector", "dims": 64, "index_options": {"type": "int8_hnsw", "rescore_vector": 3}})),
            "rescore_vector should be a map but was of type: class java.lang.Integer"
        );
        assert_eq!(
            r(json!({"type": "dense_vector", "dims": 7, "element_type": "bit"})),
            "The number of dimensions should be in the range [8, 32768] but was [7]"
        );
        assert_eq!(field(json!({"type": "dense_vector", "index_options": {"type": "bbq_disk"}})).unwrap_err().error_type, "feature_not_supported");
    }

    #[test]
    fn index_options_render_like_es() {
        let (_, dv) = vector(json!({"type": "dense_vector", "dims": 64,
            "index_options": {"type": "int8_hnsw", "rescore_vector": {"oversample": 1.25}, "on_disk_merge": true}}));
        let io = dv.index_options.unwrap();
        assert_eq!(
            serde_json::to_string(&io.to_json()).unwrap(),
            r#"{"type":"int8_hnsw","m":16,"ef_construction":100,"rescore_vector":{"oversample":1.25},"on_disk_merge":true}"#
        );
        assert_eq!(
            io.java_string(),
            "{type=int8_hnsw, m=16, ef_construction=100, on_disk_rescore=false, rescore_vector=RescoreVector[oversample=1.25], flat_index_threshold=-1, on_disk_merge=true}"
        );
        let (_, dv) = vector(json!({"type": "dense_vector", "dims": 64, "index_options": {"type": "bbq_flat"}}));
        assert_eq!(serde_json::to_string(&dv.index_options.unwrap().to_json()).unwrap(), r#"{"type":"bbq_flat","rescore_vector":{"oversample":3.0}}"#);
    }

    #[test]
    fn updates_follow_updatable_to() {
        let opts = |def: Value| vector(json!({"type": "dense_vector", "dims": 64, "index_options": def})).1.index_options.unwrap();
        let hnsw = opts(json!({"type": "hnsw", "m": 32}));
        assert!(hnsw.updatable_to(&opts(json!({"type": "int8_hnsw", "m": 32}))));
        assert!(!hnsw.updatable_to(&opts(json!({"type": "int8_hnsw"}))));
        assert!(!opts(json!({"type": "int4_hnsw"})).updatable_to(&opts(json!({"type": "int8_hnsw"}))));
        assert!(opts(json!({"type": "flat"})).updatable_to(&opts(json!({"type": "bbq_flat"}))));
        assert!(!opts(json!({"type": "int8_flat"})).updatable_to(&opts(json!({"type": "flat"}))));
        // bbq_flat's equals ignores rescore_vector
        assert!(opts(json!({"type": "bbq_flat"})).same(&opts(json!({"type": "bbq_flat", "rescore_vector": {"oversample": 5}}))));
    }
}
