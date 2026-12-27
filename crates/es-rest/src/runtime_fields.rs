// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/AbstractScriptFieldType.java
//   server/src/main/java/org/elasticsearch/search/lookup/SearchLookup.java (forkAndTrackFieldReferences,
//     getForField: every use of a runtime field forks the lookup for it)
//   server/src/main/java/org/elasticsearch/index/mapper/{Keyword,Long,Double,Date,Ip,
//     Boolean}ScriptFieldType.java (termQuery, termsQuery, rangeQuery, existsQuery)
//   server/src/main/java/org/elasticsearch/search/runtime/AbstractScriptFieldQuery.java
//   server/src/main/java/org/elasticsearch/search/runtime/{String,Long,Double,Boolean,
//     Ip}ScriptField{Term,Terms,Range,Exists}Query.java (matches, toString, visit)
//   server/src/main/java/org/elasticsearch/search/runtime/{StringScriptFieldPrefixQuery,
//     AbstractStringScriptFieldAutomatonQuery,StringScriptFieldFuzzyQuery}.java (visit)
//   server/src/main/java/org/elasticsearch/script/AbstractFieldScript.java
//     (runForDoc, emitFromSource, on_script_error continue)
//   server/src/main/java/org/elasticsearch/script/{String,AbstractLong,Double,Boolean,
//     Date,Ip}FieldScript.java (emitFromObject, the values a document keeps)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java
//     (extractRawValues)
//   server/src/main/java/org/elasticsearch/script/GeoPointFieldScript.java (emit,
//     extractFromSource, emitFromObject: a point it cannot parse is 0, 0)
//   server/src/main/java/org/elasticsearch/index/mapper/GeoPointScriptFieldType.java
//     (termQuery and rangeQuery refused, existsQuery, geoShapeQuery)
//   server/src/main/java/org/elasticsearch/search/runtime/GeoPointScriptFieldGeoShapeQuery.java
//     (matches per relation)
//   server/src/main/java/org/elasticsearch/index/mapper/CompositeRuntimeField.java
//     (asMappedFieldTypes: the sub-fields, each run by the parent's script)
//   server/src/main/java/org/elasticsearch/script/CompositeFieldScript.java
//     (getValues: the values emitted for a sub-field's full name)
//   server/src/main/java/org/elasticsearch/script/{Long,String,...}FieldScript.java
//     (leafAdapter; emitFromCompositeScript, StringFieldScript's
//     emitValueFromCompositeScript)
//   server/src/main/java/org/elasticsearch/index/fielddata/{Long,Double,Boolean,
//     String,Ip,GeoPoint}ScriptDocValues.java (advanceExact: each document's
//     values sorted, duplicates kept), BooleanScriptFieldData.java,
//     StringScriptFieldData.java, IpScriptFieldData.java (the doc values an
//     aggregation reads)
//
// A runtime field's values are computed per document as its query reads
// them: its script's emits, or, without a script, the values of its name
// in the document's _source. Its queries are constant-score two-phase
// queries over all documents (core-codec-lucene's Query::Predicate).
//
// JVM artifact: the scripts' value arrays grown and reused per document
// (AbstractLongFieldScript.values, the BytesRef[] of the ip script) are
// a fresh vector per document here; the values each document keeps, and
// their order, are the same.

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;

use core_codec_lucene::explain::{ExplValue, Explanation};
use core_codec_lucene::reader::{IndexReader, SegmentHandle};
use core_codec_lucene::search::{CustomQuery, DocPredicate, LeafPredicate, PredicateQuery, Query, ReaderRewrite};
use core_codec_lucene::stored_fields::StoredValue;
use es_data::date::DateFormatter;
use es_data::mapping::runtime::{OnScriptError, RuntimeField, RuntimeType};
use es_index::errors::EsException;
use painless::Value as PValue;
use serde_json::Value;

use crate::dsl::{err, unsupported, value_to_string, DslError, FieldMap, FieldTypes};
use crate::script_score::{LeafScript, ScoreScript, ScriptContext};
use crate::update::Value as SValue;

type BoxErr = Box<dyn std::error::Error + Send + Sync>;

/// A runtime field of the mapping or of the request's runtime_mappings
/// (AbstractScriptFieldType): its type, its script (none: its values are
/// read from _source), whether a script failure is ignored, and a date's
/// formatter.
#[derive(Debug, Clone)]
pub struct RuntimeFieldType {
    pub name: String,
    pub ty: RuntimeType,
    pub(crate) script: Option<crate::script::Script>,
    pub on_error_continue: bool,
    pub formatter: &'static DateFormatter,
    /// a composite's sub-field: the composite's name, whose script (the
    /// field's) emits the values of all its sub-fields
    pub parent: Option<String>,
}

impl PartialEq for RuntimeFieldType {
    fn eq(&self, o: &Self) -> bool {
        self.name == o.name
            && self.ty == o.ty
            && self.parent == o.parent
            && self.script == o.script
            && self.on_error_continue == o.on_error_continue
            && std::ptr::eq(self.formatter, o.formatter)
    }
}

impl RuntimeFieldType {
    /// The field type of a parsed runtime field (createFieldType). The
    /// kinds this node does not serve in searches yet are refused.
    pub fn from_definition(f: &RuntimeField) -> Result<RuntimeFieldType, String> {
        match f.ty {
            // a composite is no field type: its sub-fields are
            // (sub_fields)
            RuntimeType::Composite | RuntimeType::Lookup => {
                return Err(format!("searching runtime fields of type [{}] is not supported yet", f.ty.name()));
            }
            _ => {}
        }
        let format = f.format.as_deref().unwrap_or(es_data::date::Resolution::Milliseconds.default_format());
        let locale = f.locale.unwrap_or(es_data::java_time::Locale::English);
        let formatter = es_data::date::mapped_formatter(format, locale)
            .map_err(|_| format!("the format [{format}] of runtime field [{}] is not supported yet", f.name))?;
        let script = match &f.script {
            None => None,
            Some(s) => {
                if !s.options.is_empty() {
                    return Err("script compile options are not supported yet".into());
                }
                Some(crate::script::Script {
                    script_type: crate::script::ScriptType::Inline,
                    lang: Some(s.lang.clone()),
                    id_or_code: s.source.clone(),
                    params: s.params.clone(),
                    options: Some(Vec::new()),
                    stored: None,
                })
            }
        };
        Ok(RuntimeFieldType {
            name: f.name.clone(),
            ty: f.ty,
            script,
            on_error_continue: f.on_script_error == Some(OnScriptError::Continue),
            formatter,
            parent: None,
        })
    }

    /// CompositeRuntimeField.asMappedFieldTypes: a field type for each
    /// sub-field, named parent.child, run by the composite's script (each
    /// sub-field takes the parent's on_script_error)
    pub fn sub_fields(f: &RuntimeField) -> Result<Vec<RuntimeFieldType>, String> {
        f.children
            .iter()
            .map(|child| {
                let mut c = child.clone();
                c.script = f.script.clone();
                let mut rt = RuntimeFieldType::from_definition(&c)?;
                rt.name = format!("{}.{}", f.name, child.name);
                rt.parent = Some(f.name.clone());
                Ok(rt)
            })
            .collect()
    }

    /// MappedFieldType.typeName
    pub fn type_name(&self) -> &'static str {
        self.ty.name()
    }
}

/// A runtime field's script failing on a document: its ScriptException,
/// kept whole so a script that read the field can carry it as its cause
#[derive(Debug)]
pub(crate) struct ScriptFailure(pub(crate) painless::ScriptException);

impl std::fmt::Display for ScriptFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0.reason)
    }
}

impl std::error::Error for ScriptFailure {}

impl ScriptFailure {
    pub(crate) fn exception(&self) -> EsException {
        crate::script_score::script_exception(self.0.clone())
    }
}

/// The values a runtime field's script keeps for a document.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Emitted {
    Strings(Vec<String>),
    /// long and date (epoch millis)
    Longs(Vec<i64>),
    Doubles(Vec<f64>),
    /// BooleanFieldScript keeps counts
    Booleans { falses: u32, trues: u32 },
    /// InetAddressPoint encodings
    Ips(Vec<[u8; 16]>),
    /// the emitted (lat, lon) pairs, as GeoPointFieldScript keeps them
    /// (unsorted, not yet encoded)
    GeoPoints(Vec<(f64, f64)>),
}

impl Emitted {
    pub(crate) fn empty(ty: RuntimeType) -> Emitted {
        match ty {
            RuntimeType::Long | RuntimeType::Date => Emitted::Longs(Vec::new()),
            RuntimeType::Double => Emitted::Doubles(Vec::new()),
            RuntimeType::Boolean => Emitted::Booleans { falses: 0, trues: 0 },
            RuntimeType::Ip => Emitted::Ips(Vec::new()),
            RuntimeType::GeoPoint => Emitted::GeoPoints(Vec::new()),
            _ => Emitted::Strings(Vec::new()),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        match self {
            Emitted::Strings(v) => v.is_empty(),
            Emitted::Longs(v) => v.is_empty(),
            Emitted::Doubles(v) => v.is_empty(),
            Emitted::Booleans { falses, trues } => falses + trues == 0,
            Emitted::Ips(v) => v.is_empty(),
            Emitted::GeoPoints(v) => v.is_empty(),
        }
    }
}

/// The doc values an aggregation reads of a runtime field over a segment
/// (the type's ScriptFieldData): the values of each document of `docs`
/// as its ScriptDocValues sorts them, duplicates kept, the other
/// documents without values. Numbers are longs: a date's epoch
/// milliseconds, a double as NumericUtils.doubleToSortableLong, a
/// boolean 0 or 1 (the falses first), a geo_point its encoded latitude
/// and longitude. The script runs on the documents in order; the first
/// failure is the read's.
pub(crate) fn leaf_numerics(compiled: &Compiled, seg: &SegmentHandle, docs: &[i32]) -> Result<Vec<Vec<i64>>, BoxErr> {
    let mut leaf = compiled.leaf(seg);
    let mut out = vec![Vec::new(); seg.max_doc as usize];
    for &doc in docs {
        out[doc as usize] = doc_numerics(leaf.values(doc)?)?;
    }
    Ok(out)
}

/// One document's values as leaf_numerics reads them.
pub(crate) fn doc_numerics(values: Emitted) -> Result<Vec<i64>, BoxErr> {
    Ok(match values {
        Emitted::Longs(mut v) => {
            v.sort_unstable();
            v
        }
        // DoubleScriptDocValues: Arrays.sort, whose order the sortable
        // longs keep
        Emitted::Doubles(v) => {
            let mut v: Vec<i64> = v.into_iter().map(double_to_sortable_long).collect();
            v.sort_unstable();
            v
        }
        Emitted::Booleans { falses, trues } => {
            std::iter::repeat_n(0, falses as usize).chain(std::iter::repeat_n(1, trues as usize)).collect()
        }
        // GeoPointScriptDocValues: sorted by Double.compare of the
        // latitudes, then of the longitudes, each encoded as read
        Emitted::GeoPoints(mut v) => {
            v.sort_by(|a, b| java_double_compare(a.0, b.0).then(java_double_compare(a.1, b.1)));
            let mut encoded = Vec::with_capacity(v.len());
            for (lat, lon) in v {
                let lat = core_codec_lucene::geo_encoding::encode_latitude(lat).map_err(|m| EsException::illegal_argument(m))?;
                let lon = core_codec_lucene::geo_encoding::encode_longitude(lon).map_err(|m| EsException::illegal_argument(m))?;
                encoded.push(core_codec_lucene::geo_encoding::lat_lon_doc_value(lat, lon));
            }
            encoded
        }
        Emitted::Strings(_) | Emitted::Ips(_) => return Err("a runtime field of bytes read as numbers".into()),
    })
}

/// The doc values an aggregation reads of a keyword or ip runtime field
/// over a segment, as ordinals: each document of `docs` its values'
/// ordinals (sorted, duplicates kept: SortingBinaryDocValues), and the
/// terms they number (a keyword's UTF-8 bytes, an ip's 16-byte encoding,
/// in byte order).
#[allow(clippy::type_complexity)]
pub(crate) fn leaf_bytes(compiled: &Compiled, seg: &SegmentHandle, docs: &[i32]) -> Result<(Vec<Vec<u64>>, Vec<Vec<u8>>), BoxErr> {
    let mut leaf = compiled.leaf(seg);
    let mut per_doc: Vec<(i32, Vec<Vec<u8>>)> = Vec::with_capacity(docs.len());
    for &doc in docs {
        per_doc.push((doc, doc_bytes(leaf.values(doc)?)?));
    }
    let mut terms: Vec<Vec<u8>> = per_doc.iter().flat_map(|(_, v)| v.iter().cloned()).collect();
    terms.sort_unstable();
    terms.dedup();
    let mut ords = vec![Vec::new(); seg.max_doc as usize];
    for (doc, values) in per_doc {
        ords[doc as usize] = values.iter().map(|v| terms.binary_search(v).expect("a term") as u64).collect();
    }
    Ok((ords, terms))
}

/// A failure reading a runtime field's values: its script's exception
/// (ScriptException, with its script stack), else the exception as it is.
pub(crate) fn read_failure(e: BoxErr) -> EsException {
    match e.downcast::<ScriptFailure>() {
        Ok(f) => f.exception(),
        Err(e) => match e.downcast::<EsException>() {
            Ok(x) => *x,
            Err(e) => EsException::internal(e.to_string()),
        },
    }
}

/// A date or long runtime field's values, or a geo_point's encoded, in
/// the order the script emitted them (AbstractLongFieldScript.values(),
/// GeoPointScriptFieldType.valuesEncodedAsLong).
pub(crate) fn emitted_longs(values: Emitted) -> Result<Vec<i64>, BoxErr> {
    Ok(match values {
        Emitted::Longs(v) => v,
        Emitted::GeoPoints(v) => {
            let mut encoded = Vec::with_capacity(v.len());
            for (lat, lon) in v {
                let lat = core_codec_lucene::geo_encoding::encode_latitude(lat).map_err(EsException::illegal_argument)?;
                let lon = core_codec_lucene::geo_encoding::encode_longitude(lon).map_err(EsException::illegal_argument)?;
                encoded.push(core_codec_lucene::geo_encoding::lat_lon_doc_value(lat, lon));
            }
            encoded
        }
        _ => return Err("a runtime field read as longs".into()),
    })
}

/// One document's values as leaf_bytes reads them: sorted by their bytes.
pub(crate) fn doc_bytes(values: Emitted) -> Result<Vec<Vec<u8>>, BoxErr> {
    let mut values: Vec<Vec<u8>> = match values {
        Emitted::Strings(v) => v.into_iter().map(String::into_bytes).collect(),
        Emitted::Ips(v) => v.into_iter().map(|a| a.to_vec()).collect(),
        _ => return Err("a numeric runtime field read as bytes".into()),
    };
    values.sort_unstable();
    Ok(values)
}

/// NumericUtils.doubleToSortableLong (Double.doubleToLongBits: every NaN
/// the canonical one)
fn double_to_sortable_long(d: f64) -> i64 {
    let bits = double_to_long_bits(d) as i64;
    bits ^ ((bits >> 63) & 0x7fff_ffff_ffff_ffff)
}

/// A runtime field ready to compute its values on a shard: the field
/// type and its script compiled (the LeafFactory).
#[derive(Debug)]
pub(crate) struct Compiled {
    pub(crate) field: Arc<RuntimeFieldType>,
    script: Option<ScoreScript>,
    source_stored: bool,
    /// the loader rebuilding the source when it is not stored
    synthetic: Option<crate::dsl::SyntheticLoader>,
}

impl PartialEq for Compiled {
    fn eq(&self, o: &Self) -> bool {
        self.field == o.field
    }
}

impl Compiled {
    /// The field compiled for a query, an aggregation, a sort or a fetch:
    /// SearchLookup.getForField forks the lookup for it, its chain
    /// starting with itself.
    pub(crate) fn new(field: Arc<RuntimeFieldType>, map: &FieldMap) -> Result<Compiled, DslError> {
        let chain = vec![field.name.clone()];
        Compiled::new_in_chain(field, map, chain)
    }

    /// The field compiled for a script that reads it: its script runs in
    /// the lookup forked for `chain` (the fields that led to it, itself
    /// last)
    pub(crate) fn new_in_chain(field: Arc<RuntimeFieldType>, map: &FieldMap, chain: Vec<String>) -> Result<Compiled, DslError> {
        let script = match &field.script {
            None => None,
            Some(s) => {
                // a sub-field's script is its composite's, compiled in the
                // composite_field context under the composite's name
                let context = match field.parent {
                    Some(_) => ScriptContext::Runtime(RuntimeType::Composite),
                    None => ScriptContext::Runtime(field.ty),
                };
                let mut compiled = crate::script_score::compile_for(context, "runtime field", s, map, |e| {
                    DslError { exception: Some(Box::new(e)), ..err("script_exception", "compile error") }
                })?;
                compiled.set_runtime_field(field.parent.as_deref().unwrap_or(&field.name));
                compiled.set_chain(chain);
                Some(compiled)
            }
        };
        let compiled = Compiled { field, script, source_stored: map.source_stored, synthetic: map.synthetic_source.clone() };
        if compiled.reads_source() && !compiled.source_stored && compiled.synthetic.is_none() {
            return Err(unsupported(format!(
                "runtime field [{}] reading the _source of an index whose source is not stored is not supported yet",
                compiled.field.name
            )));
        }
        Ok(compiled)
    }

    fn reads_source(&self) -> bool {
        self.script.as_ref().is_none_or(ScoreScript::reads_source)
    }

    pub(crate) fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> LeafValues<'a> {
        LeafValues { compiled: self, seg, script: self.script.as_ref().map(|s| s.leaf(seg)), sources: None }
    }
}

/// A runtime field's values over one segment (the script's newInstance
/// for a leaf).
pub(crate) struct LeafValues<'a> {
    compiled: &'a Compiled,
    seg: &'a SegmentHandle,
    script: Option<LeafScript<'a>>,
    /// the segment's stored sources, read on the first document that
    /// needs one
    sources: Option<Vec<Option<Vec<u8>>>>,
}

impl LeafValues<'_> {
    /// LeafScript::set_unresolved
    pub(crate) fn set_unresolved(&self, fields: Vec<String>) {
        if let Some(script) = &self.script {
            script.set_unresolved(fields);
        }
    }

    /// The document's _source, parsed: the stored one, else the one the
    /// synthetic source loader rebuilds (ConcurrentSegmentSourceProvider
    /// over the mapping's source loader).
    fn source(&mut self, doc: i32) -> Result<Option<SValue>, BoxErr> {
        if self.sources.is_none() {
            let docs = self.seg.stored_documents()?;
            self.sources = Some(match (&self.compiled.synthetic, self.compiled.source_stored) {
                (Some(loader), false) => {
                    let mut seg = self.seg.fresh();
                    let columns = es_data::synthetic::SegmentColumns::load(&loader.0, &mut seg)?;
                    let mut out = Vec::with_capacity(docs.len());
                    for d in 0..docs.len() {
                        if columns.is_nested(d) {
                            out.push(None);
                            continue;
                        }
                        let source = columns.source_of(&loader.0, d, &docs, &self.seg.fields).map_err(crate::search::synth_exception)?;
                        out.push(Some(source));
                    }
                    out
                }
                _ => {
                    let number = self.seg.fields.iter().find(|f| f.name == "_source").map(|f| f.number);
                    docs.into_iter()
                        .map(|fields| {
                            fields.into_iter().find_map(|sf| match sf.value {
                                StoredValue::Binary(b) if Some(sf.field_number) == number => Some(b),
                                _ => None,
                            })
                        })
                        .collect()
                }
            });
        }
        let bytes = self.sources.as_ref().and_then(|s| s.get(doc as usize)).and_then(Option::as_ref);
        Ok(match bytes {
            Some(b) => Some(crate::update::from_node(&es_data::json::parse(b).map_err(|e| e.message)?, false)),
            None => None,
        })
    }

    /// runForDoc: the document's values, sorted as the doc values a
    /// script reads them (the order a query does not depend on).
    pub(crate) fn values(&mut self, doc: i32) -> Result<Emitted, BoxErr> {
        let source = match self.compiled.reads_source() {
            true => self.source(doc)?,
            false => None,
        };
        self.values_with_source(doc, source.as_ref())
    }

    /// A composite field script's runForDoc: each emit's arguments, in
    /// order (CompositeFieldScript keeps them by sub-field)
    pub(crate) fn emitted_args(&mut self, doc: i32) -> Result<Vec<Vec<PValue>>, BoxErr> {
        let source = match self.compiled.reads_source() {
            true => self.source(doc)?,
            false => None,
        };
        let source = match self.script.as_ref().is_some_and(LeafScript::reads_source) {
            true => Some(source.as_ref().map(source_to_painless).unwrap_or_else(|| PValue::map(Vec::new()))),
            false => None,
        };
        let Some(script) = self.script.as_mut() else { return Ok(Vec::new()) };
        let (emits, failure) = script.run_emits(doc, source);
        if let Some(failure) = failure {
            return Err(Box::new(ScriptFailure(failure)));
        }
        Ok(emits)
    }

    /// The document's values, its _source given (the fetch phase's).
    pub(crate) fn values_with_source(&mut self, doc: i32, source: Option<&SValue>) -> Result<Emitted, BoxErr> {
        let field = self.compiled.field.clone();
        let mut out = Emitted::empty(field.ty);
        if self.script.is_none() {
            // GeoPointFieldScript.extractFromSource: the value at the path;
            // an array starting with a number is one point, any other
            // array's elements are each one
            if let (Emitted::GeoPoints(points), Some(source)) = (&mut out, source) {
                match crate::fetch_fields::extract_value(&field.name, source, None) {
                    Some(SValue::List(items)) if !matches!(items.first(), Some(SValue::Integer(_) | SValue::Double(_))) => {
                        for item in &items {
                            geo_from_object(item, points);
                        }
                    }
                    Some(v) => geo_from_object(&v, points),
                    None => {}
                }
                return Ok(out);
            }
            // emitFromSource: each raw value of the field's path
            if let Some(source) = source {
                for v in crate::fetch_fields::extract_raw_values(&field.name, source) {
                    emit_from_object(&field, &v, &mut out);
                }
            }
            return Ok(out);
        }
        let source = match self.script.as_ref().is_some_and(LeafScript::reads_source) {
            true => Some(source.map(source_to_painless).unwrap_or_else(|| PValue::map(Vec::new()))),
            false => None,
        };
        let script = self.script.as_mut().expect("a script");
        let (emits, failure) = script.run_emits(doc, source);
        if let Some(failure) = failure {
            if !field.on_error_continue {
                return Err(Box::new(ScriptFailure(failure)));
            }
        }
        if let Some(parent) = &field.parent {
            // emitFromCompositeScript: the values emitted under this
            // sub-field's name, each through emitFromObject
            for args in &emits {
                let mut take = |name: &PValue, v: &PValue| {
                    if format!("{parent}.{}", name.to_java_string()) == field.name {
                        emit_composite_value(&field, v, &mut out);
                    }
                };
                match args.as_slice() {
                    [name, value] => take(name, value),
                    // EmitMap.emit: each entry (a null map emits none)
                    [PValue::Map(map)] => {
                        let map = map.borrow();
                        for at in map.iteration_order() {
                            let (k, v) = &map[at];
                            take(k, v);
                        }
                    }
                    _ => {}
                }
            }
            return Ok(out);
        }
        for args in emits {
            emit_value(&field, &args, &mut out);
        }
        Ok(out)
    }
}

/// A value a composite's script emitted for a sub-field, as the
/// sub-field's script takes it: a keyword's toString (null skipped), a
/// date's Objects.toString parsed, the others' emitFromObject
fn emit_composite_value(field: &RuntimeFieldType, v: &PValue, out: &mut Emitted) {
    match out {
        Emitted::Strings(o) => {
            if !v.is_null() {
                o.push(v.to_java_string())
            }
        }
        Emitted::Longs(o) if field.ty == RuntimeType::Date => {
            if let Ok(n) = field.formatter.parse_millis(&v.to_java_string()) {
                o.push(n)
            }
        }
        Emitted::GeoPoints(points) => geo_from_object(&painless_to_source(v), points),
        _ => emit_from_object(field, &painless_to_source(v), out),
    }
}

/// A script's value as the Java object emitFromObject reads (a whole
/// number's text, a map's entries in its iteration order; any other
/// object by its toString)
fn painless_to_source(v: &PValue) -> SValue {
    match v {
        PValue::Null => SValue::Null,
        PValue::Bool(b) => SValue::Bool(*b),
        PValue::Byte(_) | PValue::Short(_) | PValue::Int(_) | PValue::Long(_) => SValue::Integer(v.to_java_string()),
        PValue::Float(f) => SValue::Double(*f as f64),
        PValue::Double(d) => SValue::Double(*d),
        PValue::List(l) => SValue::List(l.borrow().iter().map(painless_to_source).collect()),
        PValue::Map(m) => {
            let m = m.borrow();
            let entries = m.iteration_order().into_iter().map(|i| (m[i].0.to_java_string(), painless_to_source(&m[i].1))).collect();
            SValue::Map(crate::update::JMap { entries, hashed: m.hashed })
        }
        other => SValue::Str(other.to_java_string()),
    }
}

/// A script's emit of a value of the context's parameter type (a
/// geo_point script's of a latitude and a longitude).
fn emit_value(field: &RuntimeFieldType, args: &[PValue], out: &mut Emitted) {
    let v = args.first().unwrap_or(&PValue::Null);
    match (out, v) {
        (Emitted::GeoPoints(o), _) => {
            let d = |i: usize| args.get(i).and_then(painless_double).unwrap_or(0.0);
            o.push((d(0), d(1)))
        }
        (Emitted::Strings(o), PValue::Str(s)) => o.push(s.to_string()),
        (Emitted::Longs(o), v) => {
            if let Some(n) = painless_long(v) {
                o.push(n)
            }
        }
        (Emitted::Doubles(o), v) => {
            if let Some(n) = painless_double(v) {
                o.push(n)
            }
        }
        (Emitted::Booleans { falses, trues }, PValue::Bool(b)) => {
            if *b {
                *trues += 1
            } else {
                *falses += 1
            }
        }
        (Emitted::Ips(o), PValue::Str(s)) => {
            // the emit checked the address
            if let Ok(a) = es_data::inet::for_string(s) {
                o.push(a.encode())
            }
        }
        _ => {
            let _ = field;
        }
    }
}

fn painless_long(v: &PValue) -> Option<i64> {
    match v {
        PValue::Long(n) => Some(*n),
        PValue::Int(n) => Some(*n as i64),
        _ => None,
    }
}

fn painless_double(v: &PValue) -> Option<f64> {
    match v {
        PValue::Double(n) => Some(*n),
        PValue::Float(n) => Some(*n as f64),
        PValue::Long(n) => Some(*n as f64),
        PValue::Int(n) => Some(*n as f64),
        _ => None,
    }
}

/// The *FieldScript's emitFromObject of a raw _source value (a value it
/// cannot read is skipped).
fn emit_from_object(field: &RuntimeFieldType, v: &SValue, out: &mut Emitted) {
    match out {
        // StringFieldScript: v.toString()
        Emitted::Strings(o) => o.push(crate::fetch_fields::java_to_string(v)),
        // NumberType.objectToLong(v, true), failures ignored
        Emitted::Longs(o) if field.ty == RuntimeType::Long => {
            if let Some(n) = crate::fetch_fields::object_to_long_coerced(v) {
                o.push(n)
            }
        }
        // DateFieldScript: formatter.parseMillis(v.toString())
        Emitted::Longs(o) => {
            if let Ok(n) = field.formatter.parse_millis(&crate::fetch_fields::java_to_string(v)) {
                o.push(n)
            }
        }
        // DoubleFieldScript: a Number's doubleValue, a String parsed
        Emitted::Doubles(o) => match v {
            SValue::Integer(s) => {
                if let Ok(n) = s.parse::<f64>() {
                    o.push(n)
                }
            }
            SValue::Double(d) => o.push(*d),
            SValue::Str(s) => {
                if let Ok(n) = es_data::document::java_parse_double(s) {
                    o.push(n)
                }
            }
            _ => {}
        },
        // BooleanFieldScript: a Boolean, a String through
        // Booleans.parseBoolean
        Emitted::Booleans { falses, trues } => {
            let b = match v {
                SValue::Bool(b) => Some(*b),
                SValue::Str(s) if s == "true" => Some(true),
                SValue::Str(s) if s == "false" => Some(false),
                _ => None,
            };
            match b {
                Some(true) => *trues += 1,
                Some(false) => *falses += 1,
                None => {}
            }
        }
        Emitted::GeoPoints(o) => geo_from_object(v, o),
        // IpFieldScript: a String's address
        Emitted::Ips(o) => {
            if let SValue::Str(s) = v {
                if let Ok(a) = es_data::inet::for_string(s) {
                    o.push(a.encode())
                }
            }
        }
    }
}

/// GeoPointFieldScript.emitFromObject: an array starting with a number is
/// one point, any other array's elements are each one; emitPoint parses
/// each (GeoUtils.parseGeoPoint), a null skipped and a failure emitted as
/// 0, 0.
fn geo_from_object(v: &SValue, out: &mut Vec<(f64, f64)>) {
    let mut point = |p: &SValue| {
        if !matches!(p, SValue::Null) {
            out.push(crate::fetch_fields::parse_geo_point_object(p).map_or((0.0, 0.0), |g| (g.lat, g.lon)));
        }
    };
    match v {
        SValue::List(items) if !matches!(items.first(), Some(SValue::Integer(_) | SValue::Double(_))) => items.iter().for_each(point),
        _ => point(v),
    }
}

/// params._source as the script reads it (SourceLookup's map: whole
/// numbers as Integer when they fit, else Long; decimals as Double).
pub(crate) fn source_to_painless(v: &SValue) -> PValue {
    match v {
        SValue::Null => PValue::Null,
        SValue::Bool(b) => PValue::Bool(*b),
        SValue::Integer(s) => match s.parse::<i64>() {
            Ok(i) => match i32::try_from(i) {
                Ok(i) => PValue::Int(i),
                Err(_) => PValue::Long(i),
            },
            Err(_) => PValue::Double(s.parse::<f64>().unwrap_or(0.0)),
        },
        SValue::Double(d) => PValue::Double(*d),
        SValue::Str(s) => PValue::str(s),
        SValue::List(items) => PValue::list(items.iter().map(source_to_painless).collect()),
        // Source.source(): an ordered parse, LinkedHashMaps
        SValue::Map(m) => PValue::linked_map(m.entries.iter().map(|(k, v)| (PValue::str(k), source_to_painless(v))).collect()),
        SValue::Raw(r) => match serde_json::from_str::<Value>(r) {
            Ok(Value::Array(items)) => PValue::list(
                items.iter().map(|i| i.as_f64().map(PValue::Double).unwrap_or(PValue::Null)).collect(),
            ),
            _ => PValue::Null,
        },
    }
}

/// MappingLookup's runtime field types: each runtime field over the
/// mapped field of its name (a field type this node does not search
/// refuses the search).
pub(crate) fn install(kinds: &mut FieldMap, fields: &BTreeMap<String, RuntimeField>) -> Result<(), EsException> {
    for (name, f) in fields {
        let refused = |reason: String| EsException::not_supported(format!("{reason} (field [{name}])"));
        if f.ty == RuntimeType::Composite {
            let mut f = f.clone();
            f.name = name.clone();
            for rt in RuntimeFieldType::sub_fields(&f).map_err(refused)? {
                let mut mapped = crate::dsl::MappedField::new(crate::dsl::FieldKind::Runtime(rt.ty), crate::dsl::ExistsVia::FieldExists);
                mapped.type_name = rt.type_name();
                mapped.has_positions = false;
                kinds.insert(rt.name.clone(), mapped);
                kinds.runtime.insert(rt.name.clone(), Arc::new(rt));
            }
            continue;
        }
        if let Some(params) = f.lookup.as_ref().filter(|_| f.ty == RuntimeType::Lookup) {
            // a MappedFieldType of no index, no doc values and no text
            // search: MappedFieldType's defaults answer its queries
            let mut mapped = crate::dsl::MappedField::new(crate::dsl::FieldKind::Unsupported, crate::dsl::ExistsVia::FieldNames);
            mapped.type_name = crate::lookup_fields::TYPE;
            mapped.indexed = false;
            mapped.doc_values = false;
            mapped.has_positions = false;
            kinds.insert(name.clone(), mapped);
            kinds.runtime.remove(name);
            kinds.lookup.insert(name.clone(), Arc::new(params.clone()));
            continue;
        }
        let mut rt = RuntimeFieldType::from_definition(f).map_err(refused)?;
        rt.name = name.clone();
        kinds.lookup.remove(name);
        let mut mapped = crate::dsl::MappedField::new(crate::dsl::FieldKind::Runtime(rt.ty), crate::dsl::ExistsVia::FieldExists);
        mapped.type_name = rt.type_name();
        mapped.has_positions = false;
        kinds.insert(name.clone(), mapped);
        kinds.runtime.insert(name.clone(), Arc::new(rt));
    }
    Ok(())
}

/// IndexService.parseRuntimeMappings: the request's runtime_mappings
/// parsed (RuntimeField.parseRuntimeFields, removal not supported), none
/// of them matching the index's routing_path, none shadowing a time
/// series dimension or metric; then installed over the index's.
pub(crate) fn apply_request(
    kinds: &mut FieldMap,
    mapping: &es_data::mapping::Mapping,
    node: &serde_json::Map<String, Value>,
) -> Result<(), EsException> {
    if node.is_empty() {
        return Ok(());
    }
    let fields = parse_request(mapping, node)?;
    install(kinds, &fields)
}

/// The request's runtime fields as SearchExecutionContext takes them
/// (IndexService.parseRuntimeMappings, then the time series checks).
pub(crate) fn parse_request(
    mapping: &es_data::mapping::Mapping,
    node: &serde_json::Map<String, Value>,
) -> Result<BTreeMap<String, RuntimeField>, EsException> {
    let fields = es_data::mapping::parse_runtime_mappings(node, &mapping.analysis).map_err(|e| {
        // thrown as it is, not wrapped as a mapping update's failure
        let ex = es_index::indices::mapping_exception(e);
        match ex.caused_by {
            Some(cause) if ex.reason.starts_with("Failed to parse mapping: ") => *cause,
            _ => ex,
        }
    })?;
    let keys: Vec<&str> = node.keys().map(String::as_str).collect();
    if let Some(ts) = &mapping.time_series {
        if !ts.routing_paths.is_empty() {
            for i in core_codec_lucene::java_hash::hash_map_order(&keys) {
                if ts.routing_paths.iter().any(|p| es_data::glob::glob_match(p, keys[i])) {
                    return Err(EsException::illegal_argument(format!(
                        "runtime fields may not match [routing_path] but [{}] matched",
                        keys[i]
                    )));
                }
            }
        }
        // MappingLookup.validateDoesNotShadow
        let names: Vec<String> = fields.values().flat_map(RuntimeField::field_type_names).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        for i in core_codec_lucene::java_hash::hash_map_order(&refs) {
            let Some(shadowed) = mapping.lookup(refs[i]) else { continue };
            let what = if shadowed.is_dimension() {
                "time_series_dimension"
            } else if shadowed.time_series_metric.is_some() {
                "time_series_metric"
            } else {
                continue;
            };
            return Err(EsException::new("mapper_parsing_exception", format!("Field [{}] attempted to shadow a {what}", refs[i]), 400));
        }
    }
    Ok(fields)
}

/// What a runtime field query tests of a document's values.
#[derive(Debug, Clone, PartialEq)]
enum Test {
    StringTerm { term: String, case_insensitive: bool },
    /// the distinct terms, in the order given
    StringTerms(Vec<String>),
    StringRange { lower: Option<String>, upper: Option<String>, include_lower: bool, include_upper: bool },
    StringPrefix { prefix: String, case_insensitive: bool },
    /// a value's UTF-8 run through the automaton (the wildcard and regexp
    /// queries: their class and the text toString prints)
    StringAutomaton { automaton: Arc<core_codec_lucene::automaton::Automaton>, class: &'static str, display: String },
    LongTerm(i64),
    LongTerms(Vec<i64>),
    LongRange(i64, i64),
    DoubleTerm(f64),
    /// Double.doubleToLongBits of each term
    DoubleTerms(Vec<u64>),
    DoubleRange(f64, f64),
    BooleanTerm(bool),
    IpTerm([u8; 16]),
    IpTerms(Vec<[u8; 16]>),
    IpRange([u8; 16], [u8; 16]),
    Exists,
    /// GeoPointScriptFieldGeoShapeQuery
    GeoShape(Arc<GeoShapeTest>),
}

/// GeoPointScriptFieldGeoShapeQuery's predicate of a relation over its
/// geometries: INTERSECTS, a point inside; DISJOINT, points and none
/// inside; WITHIN, points and all inside (each point encoded, through
/// the geometries' component predicate); CONTAINS, every geometry's
/// withinPoint of each point's encoded longitude and latitude, as the
/// numbers they are (Component2D.withinPoint takes doubles), none
/// NOTWITHIN and one a CANDIDATE.
pub(crate) struct GeoShapeTest {
    relation: core_codec_lucene::lat_lon_geometry::QueryRelation,
    geometries: Vec<core_codec_lucene::lat_lon_geometry::LatLonGeometry>,
    predicate: Option<core_codec_lucene::lat_lon_geometry::EncodedPointPredicate>,
    components: Vec<core_codec_lucene::lat_lon_geometry::GeometryComponent>,
}

impl std::fmt::Debug for GeoShapeTest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GeoShapeTest").field("relation", &self.relation).field("geometries", &self.geometries).finish()
    }
}

impl PartialEq for GeoShapeTest {
    fn eq(&self, o: &Self) -> bool {
        self.relation == o.relation && self.geometries == o.geometries
    }
}

impl GeoShapeTest {
    fn matches(&self, points: &[(f64, f64)]) -> Result<bool, BoxErr> {
        use core_codec_lucene::geo_encoding::{encode_latitude, encode_longitude};
        use core_codec_lucene::lat_lon_geometry::{QueryRelation, WithinRelation};
        let encode = |&(lat, lon): &(f64, f64)| -> Result<(i32, i32), BoxErr> {
            Ok((
                encode_latitude(lat).map_err(|m| -> BoxErr { Box::new(EsException::illegal_argument(m)) })?,
                encode_longitude(lon).map_err(|m| -> BoxErr { Box::new(EsException::illegal_argument(m)) })?,
            ))
        };
        if let Some(p) = &self.predicate {
            for point in points {
                let (lat, lon) = encode(point)?;
                let inside = p.test(lat, lon);
                match self.relation {
                    QueryRelation::Intersects if inside => return Ok(true),
                    QueryRelation::Disjoint if inside => return Ok(false),
                    QueryRelation::Within if !inside => return Ok(false),
                    _ => {}
                }
            }
            return Ok(self.relation != QueryRelation::Intersects && !points.is_empty());
        }
        let mut answer = WithinRelation::Disjoint;
        for point in points {
            let (lat, lon) = encode(point)?;
            for c in &self.components {
                match c.within_point(lon as f64, lat as f64).map_err(|m| -> BoxErr { Box::new(EsException::illegal_argument(m)) })? {
                    WithinRelation::NotWithin => return Ok(false),
                    WithinRelation::Disjoint => {}
                    relation => answer = relation,
                }
            }
        }
        Ok(answer == WithinRelation::Candidate)
    }
}

impl Test {
    /// matches, and the geo shape test, which fails on a point it cannot
    /// encode
    fn try_matches(&self, values: &Emitted) -> Result<bool, BoxErr> {
        match (self, values) {
            (Test::GeoShape(t), Emitted::GeoPoints(points)) => t.matches(points),
            _ => Ok(self.matches(values)),
        }
    }

    fn matches(&self, values: &Emitted) -> bool {
        match (self, values) {
            (Test::Exists, v) => !v.is_empty(),
            (Test::StringTerm { term, case_insensitive }, Emitted::Strings(v)) => {
                v.iter().any(|s| if *case_insensitive { core_codec_lucene::java_char::equals_ignore_case(term, s) } else { term == s })
            }
            (Test::StringPrefix { prefix, case_insensitive }, Emitted::Strings(v)) => {
                v.iter().any(|s| core_codec_lucene::java_char::starts_with(s, prefix, *case_insensitive))
            }
            (Test::StringAutomaton { automaton, .. }, Emitted::Strings(v)) => v.iter().any(|s| automaton.accepts_term(s.as_bytes(), false)),
            (Test::StringTerms(terms), Emitted::Strings(v)) => v.iter().any(|s| terms.contains(s)),
            (Test::StringRange { lower, upper, include_lower, include_upper }, Emitted::Strings(v)) => v.iter().any(|s| {
                let lower_ok = lower.as_ref().is_none_or(|l| {
                    let c = java_compare(l, s);
                    if *include_lower { c.is_le() } else { c.is_lt() }
                });
                lower_ok
                    && upper.as_ref().is_none_or(|u| {
                        let c = java_compare(u, s);
                        if *include_upper { c.is_ge() } else { c.is_gt() }
                    })
            }),
            (Test::LongTerm(t), Emitted::Longs(v)) => v.contains(t),
            (Test::LongTerms(t), Emitted::Longs(v)) => v.iter().any(|x| t.contains(x)),
            (Test::LongRange(lo, hi), Emitted::Longs(v)) => v.iter().any(|x| lo <= x && x <= hi),
            (Test::DoubleTerm(t), Emitted::Doubles(v)) => v.iter().any(|x| t == x),
            (Test::DoubleTerms(bits), Emitted::Doubles(v)) => v.iter().any(|x| bits.contains(&double_to_long_bits(*x))),
            // Double.compare: NaN above everything, -0.0 below 0.0
            (Test::DoubleRange(lo, hi), Emitted::Doubles(v)) => {
                v.iter().any(|x| java_double_compare(*lo, *x).is_le() && java_double_compare(*x, *hi).is_le())
            }
            (Test::BooleanTerm(t), Emitted::Booleans { falses, trues }) => {
                if *t {
                    *trues > 0
                } else {
                    *falses > 0
                }
            }
            (Test::IpTerm(t), Emitted::Ips(v)) => v.contains(t),
            (Test::IpTerms(t), Emitted::Ips(v)) => v.iter().any(|x| t.contains(x)),
            (Test::IpRange(lo, hi), Emitted::Ips(v)) => v.iter().any(|x| lo <= x && x <= hi),
            _ => false,
        }
    }

    /// The query's class (getClass().getSimpleName()).
    fn class_name(&self, ty: RuntimeType) -> &'static str {
        match (self, ty) {
            (Test::StringTerm { .. }, _) => "StringScriptFieldTermQuery",
            (Test::StringTerms(_), _) => "StringScriptFieldTermsQuery",
            (Test::StringRange { .. }, _) => "StringScriptFieldRangeQuery",
            (Test::StringPrefix { .. }, _) => "StringScriptFieldPrefixQuery",
            (Test::StringAutomaton { class, .. }, _) => class,
            (Test::LongTerm(_), _) => "LongScriptFieldTermQuery",
            (Test::LongTerms(_), _) => "LongScriptFieldTermsQuery",
            (Test::LongRange(..), _) => "LongScriptFieldRangeQuery",
            (Test::DoubleTerm(_), _) => "DoubleScriptFieldTermQuery",
            (Test::DoubleTerms(_), _) => "DoubleScriptFieldTermsQuery",
            (Test::DoubleRange(..), _) => "DoubleScriptFieldRangeQuery",
            (Test::BooleanTerm(_), _) => "BooleanScriptFieldTermQuery",
            (Test::IpTerm(_), _) => "IpScriptFieldTermQuery",
            (Test::IpTerms(_), _) => "IpScriptFieldTermsQuery",
            (Test::IpRange(..), _) => "IpScriptFieldRangeQuery",
            (Test::Exists, RuntimeType::Long | RuntimeType::Date) => "LongScriptFieldExistsQuery",
            (Test::Exists, RuntimeType::Double) => "DoubleScriptFieldExistsQuery",
            (Test::Exists, RuntimeType::Boolean) => "BooleanScriptFieldExistsQuery",
            (Test::Exists, RuntimeType::Ip) => "IpScriptFieldExistsQuery",
            (Test::Exists, RuntimeType::GeoPoint) => "GeoPointScriptFieldExistsQuery",
            (Test::Exists, _) => "StringScriptFieldExistsQuery",
            (Test::GeoShape(_), _) => "GeoPointScriptFieldGeoShapeQuery",
        }
    }

    /// Query.toString(field): the field's name and a colon unless it is
    /// `field`, then the test.
    fn to_string(&self, ty: RuntimeType, name: &str, field: &str) -> String {
        let prefix = if name == field { String::new() } else { format!("{name}:") };
        let ip = |b: &[u8; 16]| es_data::inet::to_addr_string(es_data::inet::Addr::decode(b));
        let body = match self {
            Test::StringTerm { term, .. } => term.clone(),
            // a HashSet's toString
            Test::StringTerms(terms) => {
                let keys: Vec<&str> = terms.iter().map(String::as_str).collect();
                let order = core_codec_lucene::java_hash::hash_map_order(&keys);
                format!("[{}]", order.iter().map(|&i| keys[i]).collect::<Vec<_>>().join(", "))
            }
            Test::StringRange { lower, upper, include_lower, include_upper } => format!(
                "{}{} TO {}{}",
                if *include_lower { '[' } else { '{' },
                lower.as_deref().unwrap_or("*"),
                upper.as_deref().unwrap_or("*"),
                if *include_upper { ']' } else { '}' }
            ),
            Test::StringPrefix { prefix, .. } => format!("{prefix}*"),
            Test::StringAutomaton { display, .. } => display.clone(),
            Test::LongTerm(t) => t.to_string(),
            // a HashSet<Long>'s toString
            Test::LongTerms(terms) => {
                let hashes: Vec<i32> = terms.iter().map(|&v| (v ^ ((v as u64) >> 32) as i64) as i32).collect();
                let order = core_codec_lucene::java_hash::hash_code_order(&hashes);
                format!("[{}]", order.iter().map(|&i| terms[i].to_string()).collect::<Vec<_>>().join(", "))
            }
            Test::LongRange(lo, hi) => format!("[{lo} TO {hi}]"),
            Test::DoubleTerm(t) => es_data::java_fmt::java_double(*t),
            // the terms sorted (Arrays.toString of the sorted array)
            Test::DoubleTerms(bits) => {
                let mut terms: Vec<f64> = bits.iter().map(|&b| f64::from_bits(b)).collect();
                terms.sort_by(|a, b| java_double_compare(*a, *b));
                format!("[{}]", terms.iter().map(|&d| es_data::java_fmt::java_double(d)).collect::<Vec<_>>().join(", "))
            }
            Test::DoubleRange(lo, hi) => {
                format!("[{} TO {}]", es_data::java_fmt::java_double(*lo), es_data::java_fmt::java_double(*hi))
            }
            Test::BooleanTerm(t) => t.to_string(),
            Test::IpTerm(t) => ip(t),
            Test::IpTerms(terms) => {
                // IpScriptFieldTermsQuery prints its prefix itself
                let mut b = format!("{prefix}[");
                let mut i = 0;
                while i < terms.len() && b.len() < 5000 {
                    if i != 0 {
                        b.push_str(", ");
                    }
                    b.push_str(&ip(&terms[i]));
                    i += 1;
                }
                if i < terms.len() {
                    b.push_str("...");
                }
                b.push(']');
                return b;
            }
            Test::IpRange(lo, hi) => format!("[{} TO {}]", ip(lo), ip(hi)),
            // toString: the class alone, after the field's name and a
            // colon unless it is the default field
            Test::Exists | Test::GeoShape(_) => self.class_name(ty).to_string(),
        };
        format!("{prefix}{body}")
    }
}

/// String.compareTo: UTF-16 code units.
fn java_compare(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Double.doubleToLongBits: every NaN as the canonical one
fn double_to_long_bits(d: f64) -> u64 {
    if d.is_nan() {
        0x7ff8000000000000
    } else {
        d.to_bits()
    }
}

/// Double.compare
fn java_double_compare(a: f64, b: f64) -> std::cmp::Ordering {
    if a < b {
        return std::cmp::Ordering::Less;
    }
    if a > b {
        return std::cmp::Ordering::Greater;
    }
    let (x, y) = (double_to_long_bits(a) as i64, double_to_long_bits(b) as i64);
    x.cmp(&y)
}

/// Whether a custom query is a runtime field's (AbstractScriptFieldQuery).
pub(crate) fn is_runtime_query(c: &core_codec_lucene::search::CustomQuery) -> bool {
    c.0.as_any().is::<RuntimeQuery>()
}

/// Query.visit of a runtime field's query, if `c` is one
/// (AbstractScriptFieldQuery.visit, a leaf of its field): a keyword
/// field's term query consumes its term (StringScriptFieldTermQuery, the
/// field unchecked), its terms query each term; its prefix, range,
/// wildcard, regexp and fuzzy queries the terms their automaton matches.
pub(crate) fn visit_query(c: &CustomQuery, v: &mut dyn core_codec_lucene::uh_terms::QueryVisitor) -> bool {
    use core_codec_lucene::automaton as ops;
    use core_codec_lucene::uh_terms::{LeafKind, TermMatcher};
    let Some(q) = c.0.as_any().downcast_ref::<RuntimeQuery>() else { return false };
    let field = q.compiled.field.name.as_str();
    // the label: the query's toString()
    let label = || q.test.to_string(q.compiled.field.ty, field, "");
    let automaton = |a: ops::Automaton, binary: bool| TermMatcher::Automaton { automaton: Arc::new(a), binary };
    let matcher = match &q.test {
        Test::StringTerm { term, .. } => {
            v.consume_term(field, term.as_bytes());
            return true;
        }
        _ if !v.accept_field(field) => return true,
        Test::StringTerms(terms) => {
            for t in terms {
                v.consume_term(field, t.as_bytes());
            }
            return true;
        }
        // StringScriptFieldPrefixQuery.buildAutomaton
        Test::StringPrefix { prefix, case_insensitive: false } => automaton(ops::prefix_automaton(prefix.as_bytes()), true),
        Test::StringPrefix { prefix, case_insensitive: true } => match crate::multi_term::case_insensitive_prefix(prefix) {
            Ok(a) => automaton(a, false),
            Err(_) => {
                v.visit_leaf(LeafKind::Other);
                return true;
            }
        },
        Test::StringRange { lower, upper, include_lower, include_upper } => automaton(
            ops::make_binary_interval(lower.as_deref().map(str::as_bytes), *include_lower, upper.as_deref().map(str::as_bytes), *include_upper),
            true,
        ),
        Test::StringAutomaton { automaton: a, .. } => TermMatcher::Automaton { automaton: a.clone(), binary: false },
        _ => {
            v.visit_leaf(LeafKind::Other);
            return true;
        }
    };
    v.consume_terms_matching(label().as_bytes(), field, matcher);
    true
}

/// CustomUnifiedHighlighter.weightMatchesUnsupported: a runtime field's
/// query that consumes terms (a keyword field's, other than its exists
/// query) leaves the matches API out.
pub(crate) fn consumes_terms(c: &CustomQuery) -> bool {
    c.0.as_any().downcast_ref::<RuntimeQuery>().is_some_and(|q| {
        matches!(
            q.test,
            Test::StringTerm { .. } | Test::StringTerms(_) | Test::StringPrefix { .. } | Test::StringRange { .. } | Test::StringAutomaton { .. }
        )
    })
}

/// A runtime field's query (AbstractScriptFieldQuery) before the reader is
/// known: rewritten to the two-phase predicate over the reader's live
/// documents.
#[derive(Debug)]
struct RuntimeQuery {
    compiled: Arc<Compiled>,
    test: Test,
}

impl ReaderRewrite for RuntimeQuery {
    fn rewrite(&self, reader: &mut IndexReader) -> Result<Query, BoxErr> {
        let live: BTreeMap<String, Vec<bool>> =
            reader.leaves.iter().filter_map(|l| l.live.as_ref().map(|bits| (l.seg.seg_name.clone(), bits.clone()))).collect();
        let predicate = ScriptFieldQuery { compiled: self.compiled.clone(), test: self.test.clone() };
        Ok(Query::Predicate(PredicateQuery { predicate: Arc::new(predicate), live: Arc::new(live) }))
    }

    fn equals(&self, other: &dyn ReaderRewrite) -> bool {
        other.as_any().downcast_ref::<RuntimeQuery>().is_some_and(|o| o.compiled == self.compiled && o.test == self.test)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// AbstractScriptFieldQuery: the script run on each document the other
/// clauses let through, its values tested.
#[derive(Debug)]
struct ScriptFieldQuery {
    compiled: Arc<Compiled>,
    test: Test,
}

struct LeafTest<'a> {
    values: LeafValues<'a>,
    test: &'a Test,
}

impl LeafPredicate for LeafTest<'_> {
    fn matches(&mut self, doc: i32) -> Result<bool, BoxErr> {
        self.test.try_matches(&self.values.values(doc)?)
    }
}

impl DocPredicate for ScriptFieldQuery {
    fn leaf<'a>(&'a self, seg: &'a SegmentHandle) -> Result<Box<dyn LeafPredicate + 'a>, BoxErr> {
        Ok(Box::new(LeafTest { values: self.compiled.leaf(seg), test: &self.test }))
    }

    /// explainMatch
    fn explain_match(&self, boost: f32, description: String) -> Explanation {
        let b = ExplValue::Float(boost);
        Explanation::matched(
            b,
            description,
            vec![Explanation::matched(
                b,
                "boost * runtime_field_score",
                vec![Explanation::matched(b, "boost", vec![]), Explanation::matched(ExplValue::Double(1.0), "runtime_field_score is always 1", vec![])],
            )],
        )
    }

    fn class_name(&self) -> &'static str {
        self.test.class_name(self.compiled.field.ty)
    }

    fn field(&self) -> Option<&str> {
        Some(&self.compiled.field.name)
    }

    fn to_string(&self, field: &str) -> String {
        self.test.to_string(self.compiled.field.ty, &self.compiled.field.name, field)
    }

    fn equals(&self, other: &dyn DocPredicate) -> bool {
        other.as_any().downcast_ref::<ScriptFieldQuery>().is_some_and(|o| o.compiled == self.compiled && o.test == self.test)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The runtime field `field` of the types.
fn field_type(field: &str, types: &FieldTypes) -> Arc<RuntimeFieldType> {
    let FieldTypes::Mapping(map) = types;
    map.runtime.get(field).cloned().expect("a runtime field")
}

/// A date runtime field's formatter (its docValueFormat).
pub(crate) fn formatter(field: &str, types: &FieldTypes) -> &'static DateFormatter {
    field_type(field, types).formatter
}

/// The runtime field `field` compiled for the shard (its LeafFactory), for
/// an aggregation or a sort to read its values.
pub(crate) fn compiled(field: &str, types: &FieldTypes) -> Result<Arc<Compiled>, DslError> {
    let FieldTypes::Mapping(map) = types;
    Ok(Arc::new(Compiled::new(field_type(field, types), map)?))
}

/// The query of `test` over the field (applyScriptContext, then the
/// query over the field's LeafFactory).
fn query(field: &str, types: &FieldTypes, test: Test) -> Result<Query, DslError> {
    types.check_expensive(crate::dsl::expensive::runtime)?;
    let FieldTypes::Mapping(map) = types;
    let compiled = Compiled::new(field_type(field, types), map)?;
    Ok(Query::Custom(CustomQuery(Arc::new(RuntimeQuery { compiled: Arc::new(compiled), test }))))
}

fn illegal(reason: impl Into<String>) -> DslError {
    err("illegal_argument_exception", reason)
}

/// termQuery (and KeywordScriptFieldType.termQueryCaseInsensitive).
pub(crate) fn term_query(field: &str, value: &Value, case_insensitive: bool, types: &FieldTypes) -> Result<Query, DslError> {
    let rt = field_type(field, types);
    let test = match rt.ty {
        RuntimeType::Keyword => Test::StringTerm { term: value_to_string(value)?, case_insensitive },
        RuntimeType::Long => match crate::number_query::whole_long(value)? {
            Some(n) => Test::LongTerm(n),
            None => return Ok(Query::MatchNone),
        },
        RuntimeType::Double => Test::DoubleTerm(crate::number_query::object_to_double(value)?),
        RuntimeType::Date => Test::LongTerm(date_value(&rt, value, false, types)?),
        RuntimeType::Boolean => Test::BooleanTerm(parse_boolean(value)?),
        RuntimeType::GeoPoint => return Err(geo_exact_search(field)),
        RuntimeType::Ip => {
            let term = value_to_string(value)?;
            if term.contains('/') {
                let (lo, hi) = crate::ip_query::cidr_bounds(&term)?;
                Test::IpRange(lo, hi)
            } else {
                Test::IpTerm(crate::ip_query::parse(value)?)
            }
        }
        _ => unreachable!("a searchable runtime type"),
    };
    query(field, types, test)
}

/// GeoPointScriptFieldType.termQuery (MappedFieldType.termsQuery builds
/// one per term)
fn geo_exact_search(field: &str) -> DslError {
    illegal(format!("Geometry fields do not support exact searching, use dedicated geometry queries instead: [{field}]"))
}

/// DateFieldType.parseToLong of a value with the field's date math parser.
fn date_value(rt: &RuntimeFieldType, value: &Value, round_up: bool, types: &FieldTypes) -> Result<i64, DslError> {
    let parser = crate::dsl::date_math_parser(rt.formatter, None, value.is_number());
    crate::dsl::date_bound(value, round_up, parser, es_data::date::Resolution::Milliseconds, Some(types))
}

/// termsQuery
pub(crate) fn terms_query(field: &str, values: &[Value], types: &FieldTypes) -> Result<Query, DslError> {
    let rt = field_type(field, types);
    let test = match rt.ty {
        RuntimeType::Keyword => {
            let mut terms: Vec<String> = Vec::new();
            for v in values {
                let t = value_to_string(v)?;
                if !terms.contains(&t) {
                    terms.push(t);
                }
            }
            Test::StringTerms(terms)
        }
        RuntimeType::Long | RuntimeType::Date if values.is_empty() => return Ok(Query::MatchAll),
        // MappedFieldType.termsQuery: a should clause of each termQuery,
        // which GeoPointScriptFieldType refuses
        RuntimeType::GeoPoint if values.is_empty() => return Ok(Query::MatchNone),
        RuntimeType::GeoPoint => return Err(geo_exact_search(field)),
        RuntimeType::Long => {
            let mut terms = Vec::new();
            for v in values {
                if let Some(n) = crate::number_query::whole_long(v)? {
                    if !terms.contains(&n) {
                        terms.push(n);
                    }
                }
            }
            if terms.is_empty() {
                return Ok(Query::MatchNone);
            }
            Test::LongTerms(terms)
        }
        RuntimeType::Date => {
            let mut terms = Vec::new();
            for v in values {
                let n = date_value(&rt, v, false, types)?;
                if !terms.contains(&n) {
                    terms.push(n);
                }
            }
            Test::LongTerms(terms)
        }
        RuntimeType::Double if values.is_empty() => return Ok(Query::MatchAll),
        RuntimeType::Double => {
            let mut bits = Vec::new();
            for v in values {
                let b = double_to_long_bits(crate::number_query::object_to_double(v)?);
                if !bits.contains(&b) {
                    bits.push(b);
                }
            }
            Test::DoubleTerms(bits)
        }
        RuntimeType::Boolean => {
            if values.is_empty() {
                return Ok(Query::MatchNone);
            }
            let (mut t, mut f) = (false, false);
            for v in values {
                if parse_boolean(v)? {
                    t = true
                } else {
                    f = true
                }
            }
            return boolean_terms(field, t, f, types);
        }
        RuntimeType::Ip => {
            let mut terms = Vec::new();
            let mut cidrs = Vec::new();
            for v in values {
                let term = value_to_string(v)?;
                if !term.contains('/') {
                    let a = crate::ip_query::parse(v)?;
                    if !terms.contains(&a) {
                        terms.push(a);
                    }
                    continue;
                }
                let (lo, hi) = crate::ip_query::cidr_bounds(&term)?;
                cidrs.push(query(field, types, Test::IpRange(lo, hi))?);
            }
            let terms = query(field, types, Test::IpTerms(terms))?;
            if cidrs.is_empty() {
                return Ok(terms);
            }
            let mut should = vec![terms];
            should.extend(cidrs);
            return Ok(Query::Bool { must: vec![], should, must_not: vec![], filter: vec![], minimum_should_match: 0 });
        }
        _ => unreachable!("a searchable runtime type"),
    };
    query(field, types, test)
}

/// BooleanScriptFieldType.termsQuery(trueAllowed, falseAllowed)
fn boolean_terms(field: &str, true_allowed: bool, false_allowed: bool, types: &FieldTypes) -> Result<Query, DslError> {
    match (true_allowed, false_allowed) {
        (true, true) => query(field, types, Test::Exists),
        (true, false) => query(field, types, Test::BooleanTerm(true)),
        (false, true) => query(field, types, Test::BooleanTerm(false)),
        // NEITHER_TRUE_NOR_FALSE_QUERY
        (false, false) => Ok(Query::MatchNone),
    }
}

/// BooleanScriptFieldType.rangeQuery's truth table: whether true and
/// whether false lie within the bounds.
fn boolean_range_allows(lower: bool, include_lower: bool, upper: bool, include_upper: bool) -> (bool, bool) {
    // gte: true -- true; gt: true -- none; gte: false -- both; gt: false -- true
    let (mut t, mut f) = match (lower, include_lower) {
        (true, true) => (true, false),
        (true, false) => (false, false),
        (false, true) => (true, true),
        (false, false) => (true, false),
    };
    // lte: true -- both; lt: true -- false; lte: false -- false; lt: false -- none
    match (upper, include_upper) {
        (true, true) => {}
        (true, false) | (false, true) => t = false,
        (false, false) => (t, f) = (false, false),
    }
    (t, f)
}

/// BooleanScriptFieldType.toBoolean: a boolean, else its text through
/// Booleans.parseBoolean.
fn parse_boolean(value: &Value) -> Result<bool, DslError> {
    let text = match value {
        Value::Bool(b) => return Ok(*b),
        other => value_to_string(other)?,
    };
    match text.as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(illegal(format!("Failed to parse value [{text}] as only [true] or [false] are allowed."))),
    }
}

/// KeywordScriptFieldType.prefixQuery
pub(crate) fn prefix_query(field: &str, prefix: &str, case_insensitive: bool, types: &FieldTypes) -> Result<Query, DslError> {
    query(field, types, Test::StringPrefix { prefix: prefix.to_string(), case_insensitive })
}

/// KeywordScriptFieldType's wildcard and regexp queries over their
/// automaton.
pub(crate) fn automaton_query(
    field: &str,
    automaton: core_codec_lucene::automaton::Automaton,
    class: &'static str,
    display: String,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    query(field, types, Test::StringAutomaton { automaton: Arc::new(automaton), class, display })
}

/// GeoPointScriptFieldType.geoShapeQuery over the quantized geometries:
/// no document for CONTAINS with a geometry other than a point, else the
/// script's points tested (no applyScriptContext: the query is served
/// when expensive queries are not allowed).
pub(crate) fn geo_shape_query(
    field: &str,
    relation: core_codec_lucene::lat_lon_geometry::QueryRelation,
    geometries: Vec<core_codec_lucene::lat_lon_geometry::LatLonGeometry>,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    use core_codec_lucene::lat_lon_geometry::{EncodedPointPredicate, GeometryComponent, LatLonGeometry, QueryRelation};
    if relation == QueryRelation::Contains && geometries.iter().any(|g| !matches!(g, LatLonGeometry::Point { .. })) {
        return Ok(Query::MatchNone);
    }
    let (predicate, components) = match relation {
        QueryRelation::Contains => (None, geometries.iter().map(GeometryComponent::new).collect()),
        _ => (Some(EncodedPointPredicate::new(&geometries).map_err(illegal)?), Vec::new()),
    };
    let test = Test::GeoShape(Arc::new(GeoShapeTest { relation, geometries, predicate, components }));
    let FieldTypes::Mapping(map) = types;
    let compiled = Compiled::new(field_type(field, types), map)?;
    Ok(Query::Custom(CustomQuery(Arc::new(RuntimeQuery { compiled: Arc::new(compiled), test }))))
}

/// existsQuery
pub(crate) fn exists_query(field: &str, types: &FieldTypes) -> Result<Query, DslError> {
    query(field, types, Test::Exists)
}

/// A range bound: the value and whether it is inclusive.
pub(crate) type Bound<'a> = Option<(&'a Value, bool)>;

/// rangeQuery. `forced` is the range's own date format.
pub(crate) fn range_query(
    field: &str,
    from: Bound,
    to: Bound,
    forced: Option<&DateFormatter>,
    zone: es_data::java_time::TimeZone,
    types: &FieldTypes,
) -> Result<Query, DslError> {
    let rt = field_type(field, types);
    let test = match rt.ty {
        RuntimeType::Keyword => {
            let text = |b: Bound| b.map(|(v, _)| value_to_string(v)).transpose();
            let (include_lower, include_upper) = (from.is_none_or(|(_, i)| i), to.is_none_or(|(_, i)| i));
            Test::StringRange { lower: text(from)?, upper: text(to)?, include_lower, include_upper }
        }
        RuntimeType::Long => match crate::number_query::long_range_bounds(from, to)? {
            Some((lo, hi)) => Test::LongRange(lo, hi),
            None => return Ok(Query::MatchNone),
        },
        RuntimeType::Double => {
            let (lo, hi) = crate::number_query::double_range_bounds(from, to)?;
            Test::DoubleRange(lo, hi)
        }
        RuntimeType::Date => {
            let has_number = [from, to].iter().flatten().any(|(v, _)| v.is_number());
            let parser = crate::dsl::date_math_parser(rt.formatter, forced, has_number);
            let mut lo = i64::MIN;
            let mut hi = i64::MAX;
            if let Some((v, inclusive)) = from {
                lo = crate::dsl::date_bound_in(v, !inclusive, parser, es_data::date::Resolution::Milliseconds, zone, Some(types))?;
                if !inclusive {
                    if lo == i64::MAX {
                        return Ok(Query::MatchNone);
                    }
                    lo += 1;
                }
            }
            if let Some((v, inclusive)) = to {
                hi = crate::dsl::date_bound_in(v, inclusive, parser, es_data::date::Resolution::Milliseconds, zone, Some(types))?;
                if !inclusive {
                    if hi == i64::MIN {
                        return Ok(Query::MatchNone);
                    }
                    hi -= 1;
                }
            }
            if lo > hi {
                return Ok(Query::MatchNone);
            }
            Test::LongRange(lo, hi)
        }
        RuntimeType::Boolean => {
            // the truth table of BooleanScriptFieldType.rangeQuery (an
            // open bound reads as false: toBoolean(null))
            let value = |b: Bound| b.map(|(v, _)| parse_boolean(v)).transpose().map(|b| b.unwrap_or(false));
            let (lower, upper) = (value(from)?, value(to)?);
            // RangeQueryBuilder: an open end is inclusive
            let (include_lower, include_upper) = (from.is_none_or(|(_, i)| i), to.is_none_or(|(_, i)| i));
            let (t, f) = boolean_range_allows(lower, include_lower, upper, include_upper);
            return boolean_terms(field, t, f, types);
        }
        RuntimeType::Ip => match crate::ip_query::range_bounds(from, to)? {
            Some((lo, hi)) => Test::IpRange(lo, hi),
            None => return Ok(Query::MatchNone),
        },
        // GeoPointScriptFieldType.rangeQuery
        RuntimeType::GeoPoint => {
            return Err(illegal(format!("Runtime field [{field}] of type [geo_point] does not support range queries")))
        }
        _ => unreachable!("a searchable runtime type"),
    };
    query(field, types, test)
}

/// AbstractScriptFieldType's refusal of a query its type does not serve:
/// the query's name and the types it serves.
pub(crate) fn not_on_runtime(query: &str, serving: &str, field: &str, types: &FieldTypes) -> DslError {
    let rt = field_type(field, types);
    crate::dsl::to_query_failure(illegal(format!(
        "Can only use {query} queries on {serving} fields - not on [{field}] which is a runtime field of type [{}]",
        rt.type_name()
    )))
}

/// A use of a runtime field this node does not serve yet.
pub(crate) fn not_supported(what: &str, field: &str) -> DslError {
    unsupported(format!("{what} on runtime field [{field}] is not supported yet"))
}

/// A query on a runtime field this node does not build: when the cluster
/// disallows expensive queries, applyScriptContext's refusal, which every
/// query of the field's type meets first; else not supported.
pub(crate) fn query_not_supported(what: &str, field: &str, types: &FieldTypes) -> DslError {
    match types.check_expensive(crate::dsl::expensive::runtime) {
        Err(refused) => refused,
        Ok(()) => not_supported(what, field),
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Emitted {
        Emitted::Strings(v.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn a_composite_value_reaches_its_sub_field_as_an_object() {
        let field = |ty| RuntimeFieldType {
            name: "r.k".into(),
            ty,
            script: None,
            on_error_continue: false,
            formatter: es_data::date::default_formatter(),
            parent: Some("r".into()),
        };
        let emit = |ty, values: Vec<PValue>| {
            let f = field(ty);
            let mut out = Emitted::empty(ty);
            for v in &values {
                emit_composite_value(&f, v, &mut out);
            }
            out
        };
        // a keyword's toString of any object, null skipped
        let list = PValue::list(vec![PValue::Int(1), PValue::Int(2)]);
        let map = PValue::map(vec![(PValue::str("a"), PValue::Int(1))]);
        match emit(RuntimeType::Keyword, vec![PValue::Double(2.5), list, map, PValue::Null]) {
            Emitted::Strings(v) => assert_eq!(v, ["2.5", "[1, 2]", "{a=1}"]),
            _ => panic!("strings"),
        }
        // a long's objectToLong, coerced; what it cannot read skipped
        match emit(RuntimeType::Long, vec![PValue::str("7"), PValue::Double(2.9), PValue::str("x"), PValue::Bool(true)]) {
            Emitted::Longs(v) => assert_eq!(v, [7, 2]),
            _ => panic!("longs"),
        }
    }

    #[test]
    fn string_tests_follow_java_string_semantics() {
        let ci = Test::StringTerm { term: "abc".into(), case_insensitive: true };
        assert!(ci.matches(&strings(&["x", "ABC"])));
        assert!(!Test::StringTerm { term: "abc".into(), case_insensitive: false }.matches(&strings(&["ABC"])));
        // String.compareTo: UTF-16 units, a supplementary character below U+FFFF
        let range = Test::StringRange { lower: Some("\u{ffff}".into()), upper: None, include_lower: true, include_upper: true };
        assert!(!range.matches(&strings(&["\u{10000}"])));
        assert!(range.matches(&strings(&["\u{ffff}"])));
        let exclusive = Test::StringRange { lower: Some("a".into()), upper: Some("c".into()), include_lower: false, include_upper: false };
        assert!(!exclusive.matches(&strings(&["a", "c"])));
        assert!(exclusive.matches(&strings(&["b"])));
        assert!(Test::StringPrefix { prefix: "Ab".into(), case_insensitive: true }.matches(&strings(&["abc"])));
        assert!(Test::Exists.matches(&strings(&["x"])));
        assert!(!Test::Exists.matches(&strings(&[])));
        assert!(!Test::Exists.matches(&Emitted::Booleans { falses: 0, trues: 0 }));
    }

    #[test]
    fn geo_shape_relations_test_the_scripts_points() {
        use core_codec_lucene::lat_lon_geometry::{EncodedPointPredicate, GeometryComponent, LatLonGeometry, QueryRelation};
        let rect = LatLonGeometry::rectangle(0.0, 10.0, 0.0, 10.0).unwrap();
        let test = |relation| GeoShapeTest {
            relation,
            geometries: vec![rect.clone()],
            predicate: Some(EncodedPointPredicate::new(&[rect.clone()]).unwrap()),
            components: Vec::new(),
        };
        let (inside, outside) = ((5.0, 5.0), (20.0, 20.0));
        assert!(test(QueryRelation::Intersects).matches(&[outside, inside]).unwrap());
        assert!(!test(QueryRelation::Intersects).matches(&[outside]).unwrap());
        assert!(test(QueryRelation::Disjoint).matches(&[outside]).unwrap());
        assert!(!test(QueryRelation::Disjoint).matches(&[outside, inside]).unwrap());
        // DISJOINT and WITHIN need a point
        assert!(!test(QueryRelation::Disjoint).matches(&[]).unwrap());
        assert!(!test(QueryRelation::Within).matches(&[]).unwrap());
        assert!(test(QueryRelation::Within).matches(&[inside]).unwrap());
        assert!(!test(QueryRelation::Within).matches(&[inside, outside]).unwrap());
        // CONTAINS hands withinPoint the encoded integers as numbers: only
        // the origin's encoding (0, 0) equals its own coordinates
        let contains = |lat, lon| {
            let point = LatLonGeometry::point(lat, lon).unwrap();
            GeoShapeTest {
                relation: QueryRelation::Contains,
                geometries: vec![point.clone()],
                predicate: None,
                components: vec![GeometryComponent::new(&point)],
            }
        };
        assert!(contains(0.0, 0.0).matches(&[(0.0, 0.0)]).unwrap());
        assert!(!contains(5.0, 5.0).matches(&[(5.0, 5.0)]).unwrap());
        // a point the script emits out of range fails the query
        assert!(test(QueryRelation::Intersects).matches(&[(95.0, 0.0)]).is_err());
    }

    #[test]
    fn aggregations_read_each_documents_values_sorted() {
        // LongScriptDocValues and DoubleScriptDocValues: sorted, duplicates kept
        assert_eq!(doc_numerics(Emitted::Longs(vec![3, -1, 3])).unwrap(), vec![-1, 3, 3]);
        let d = doc_numerics(Emitted::Doubles(vec![2.5, -0.0, 0.0, -7.0])).unwrap();
        let back: Vec<f64> = d.iter().map(|&l| f64::from_bits((l ^ ((l >> 63) & 0x7fff_ffff_ffff_ffff)) as u64)).collect();
        assert_eq!(back.iter().map(|x| x.to_string()).collect::<Vec<_>>(), ["-7", "-0", "0", "2.5"]);
        // BooleanScriptDocValues: the falses, then the trues
        assert_eq!(doc_numerics(Emitted::Booleans { falses: 1, trues: 2 }).unwrap(), vec![0, 1, 1]);
        // GeoPointScriptDocValues: by latitude, then longitude
        let g = doc_numerics(Emitted::GeoPoints(vec![(10.0, 5.0), (-3.0, 1.0), (10.0, -5.0)])).unwrap();
        let lats: Vec<i32> = g.iter().map(|v| (v >> 32) as i32).collect();
        assert!(lats[0] < lats[1] && lats[1] == lats[2] && (g[1] as i32) < (g[2] as i32));
        // SortingBinaryDocValues: by bytes, duplicates kept
        let b = doc_bytes(Emitted::Strings(vec!["b".into(), "B".into(), "b".into()])).unwrap();
        assert_eq!(b, vec![b"B".to_vec(), b"b".to_vec(), b"b".to_vec()]);
        assert!(doc_bytes(Emitted::Longs(vec![1])).is_err());
    }

    #[test]
    fn numeric_tests_compare_as_java_does() {
        assert!(Test::LongRange(3, 7).matches(&Emitted::Longs(vec![1, 7])));
        assert!(!Test::LongTerms(vec![2, 5]).matches(&Emitted::Longs(vec![1, 3])));
        // Double.compare: NaN above every value, -0.0 below 0.0
        assert!(Test::DoubleRange(1.0, f64::NAN).matches(&Emitted::Doubles(vec![f64::NAN])));
        assert!(!Test::DoubleRange(0.0, 1.0).matches(&Emitted::Doubles(vec![-0.0])));
        assert!(Test::DoubleTerms(vec![double_to_long_bits(f64::NAN)]).matches(&Emitted::Doubles(vec![f64::NAN])));
        assert!(Test::BooleanTerm(false).matches(&Emitted::Booleans { falses: 1, trues: 0 }));
        assert!(!Test::BooleanTerm(true).matches(&Emitted::Booleans { falses: 1, trues: 0 }));
    }

    #[test]
    fn queries_print_as_their_classes_do() {
        let t = |test: Test, ty| test.to_string(ty, "f", "");
        assert_eq!(t(Test::StringTerm { term: "a".into(), case_insensitive: false }, RuntimeType::Keyword), "f:a");
        assert_eq!(Test::StringTerm { term: "a".into(), case_insensitive: false }.to_string(RuntimeType::Keyword, "f", "f"), "a");
        let range = Test::StringRange { lower: None, upper: Some("b".into()), include_lower: true, include_upper: false };
        assert_eq!(t(range, RuntimeType::Keyword), "f:[* TO b}");
        assert_eq!(t(Test::LongRange(1, 5), RuntimeType::Long), "f:[1 TO 5]");
        assert_eq!(t(Test::DoubleTerm(1.0), RuntimeType::Double), "f:1.0");
        let bits = vec![double_to_long_bits(2.5), double_to_long_bits(-1.0)];
        assert_eq!(t(Test::DoubleTerms(bits), RuntimeType::Double), "f:[-1.0, 2.5]");
        assert_eq!(t(Test::Exists, RuntimeType::Date), "f:LongScriptFieldExistsQuery");
        assert_eq!(Test::Exists.class_name(RuntimeType::Boolean), "BooleanScriptFieldExistsQuery");
        let ip = es_data::inet::for_string("10.0.0.1").unwrap().encode();
        assert_eq!(t(Test::IpTerms(vec![ip, ip]), RuntimeType::Ip), "f:[10.0.0.1, 10.0.0.1]");
        assert_eq!(t(Test::StringPrefix { prefix: "ab".into(), case_insensitive: false }, RuntimeType::Keyword), "f:ab*");
    }

    #[test]
    fn boolean_ranges_keep_the_truth_table() {
        // gte: false, lte: true -- both; gt: false -- true only
        assert_eq!(boolean_range_allows(false, true, true, true), (true, true));
        assert_eq!(boolean_range_allows(false, false, true, true), (true, false));
        // lt: true -- false only; lt: false -- none
        assert_eq!(boolean_range_allows(false, true, true, false), (false, true));
        assert_eq!(boolean_range_allows(false, true, false, false), (false, false));
        // an open upper end reads as false, inclusive: true never allowed
        assert_eq!(boolean_range_allows(true, true, false, true), (false, false));
    }

    #[test]
    fn source_values_emit_as_the_field_scripts_do() {
        let field = |ty| RuntimeFieldType {
            name: "f".into(),
            ty,
            script: None,
            on_error_continue: false,
            formatter: es_data::date::mapped_formatter("strict_date_optional_time||epoch_millis", es_data::java_time::Locale::English)
                .unwrap(),
            parent: None,
        };
        let emit = |ty, v: SValue| {
            let mut out = Emitted::empty(ty);
            emit_from_object(&field(ty), &v, &mut out);
            out
        };
        assert_eq!(emit(RuntimeType::Long, SValue::Str("7".into())), Emitted::Longs(vec![7]));
        assert_eq!(emit(RuntimeType::Long, SValue::Str("x".into())), Emitted::Longs(vec![]));
        assert_eq!(emit(RuntimeType::Long, SValue::Double(2.9)), Emitted::Longs(vec![2]));
        assert_eq!(emit(RuntimeType::Keyword, SValue::Integer("12".into())), strings(&["12"]));
        assert_eq!(emit(RuntimeType::Double, SValue::Str("1.5".into())), Emitted::Doubles(vec![1.5]));
        assert_eq!(emit(RuntimeType::Boolean, SValue::Str("TRUE".into())), Emitted::Booleans { falses: 0, trues: 0 });
        assert_eq!(emit(RuntimeType::Boolean, SValue::Bool(true)), Emitted::Booleans { falses: 0, trues: 1 });
        assert_eq!(emit(RuntimeType::Date, SValue::Integer("86400000".into())), Emitted::Longs(vec![86_400_000]));
        assert_eq!(emit(RuntimeType::Ip, SValue::Integer("1".into())), Emitted::Ips(vec![]));
    }
}
