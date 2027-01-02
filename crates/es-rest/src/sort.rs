// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/mapper/SliceIdFieldMapper.java (fielddataBuilder),
//   index/mapper/AbstractScriptFieldType.java and the {Keyword,Long,Double,Date,Boolean,Ip}ScriptFieldType
//     fielddataBuilder (a runtime field's sort), search/lookup/SearchLookup.java (getForField)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (fielddataBuilder)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//     (ScaledFloatIndexFieldData, ScaledFloatLeafFieldData: doubles from the scaled longs)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
//     (TokenCountFieldType: NumberFieldType of INTEGER)
//   index/mapper/{FieldTypeLookup,PassThroughFieldSource,FieldAliasMapper}.java (the aliases)
//   search/sort/{SortBuilder,FieldSortBuilder,ScoreSortBuilder,SortOrder,SortMode}.java
//   search/sort/NestedSortBuilder.java (the nested option; SortBuilder.resolveNested)
//   search/sort/{SortFieldValidation,ShardDocSortField}.java
//   search/rescore/RescorePhase.java (validateSortFields)
//   search/searchafter/SearchAfterBuilder.java
//   search/{MultiValueMode,DocValueFormat,SearchSortValues}.java
//   index/fielddata/{IndexFieldData,IndexNumericFieldData}.java (missing values, reduced types)
//   index/fielddata/fieldcomparator/{BytesRef,Long,Int,Float,HalfFloat,Double}*ComparatorSource.java
//   index/mapper/{MappedFieldType,TextFieldMapper,BinaryFieldMapper,IdFieldMapper,
//     TsidExtractingIdFieldMapper,TimeSeriesIdFieldMapper,TimeSeriesRoutingHashFieldMapper}.java,
//     index/fielddata/plain/{AbstractPointIndexFieldData,BytesBinaryIndexFieldData,
//     SortedNumericIndexFieldData}.java,
//     index/mapper/vectors/VectorIndexFieldData.java (the fielddata and sort errors)
//   index/query/SearchExecutionContext.java (buildAnonymousFieldType)
//   action/search/SearchPhaseController.java (mergeTopDocs, getHits)
//   search/sort/MinAndMax.java, FieldSortBuilder.java (getMinMaxOrNull: a shard's
//     bounds of the primary sort field)
//   rest/action/search/RestSearchAction.java (the `sort` URL parameter)
//   search/builder/SearchSourceBuilder.java (the sort, track_scores and search_after keys)
//   index/mapper/ProvidedIdFieldMapper.java (ColumnarIdFieldType, WrappingIdFieldData)
//   index/mapper/flattened/FlattenedFieldMapper.java (RootFlattenedFieldType and KeyedFlattenedFieldType
//     fielddataBuilder: the field data a flattened root or key sorts on)
//   index/mapper/vectors/SparseVectorFieldMapper.java (fielddataBuilder: the refusal)
//   search/sort/GeoDistanceSortBuilder.java, common/geo/GeoDistance.java,
//     index/query/GeoValidationMethod.java, common/geo/GeoPoint.java (resetFromString),
//     common/geo/GeoUtils.java (parseGeoPoint, distanceValues, arcDistance, planeDistance,
//     normalizePoint), common/unit/DistanceUnit.java (convert)
//   search/searchafter/SearchAfterBuilder.java and common/lucene/Lucene.java (the single-point
//     distance sort: a DOUBLE)
//   index/mapper/UnsearchableFieldType.java (fielddataBuilder)
//   search/sort/ScriptSortBuilder.java (its parser, the sort mode check,
//     the number, string and version comparator sources), script/NumberSortScript.java,
//     script/StringSortScript.java, script/BytesRefSortScript.java, script/AbstractSortScript.java
//
// Sorted search. Each shard turns the request's sort into one comparator
// per sort entry (SortBuilder.buildSort), collects its matching docs in
// that order (ties: doc id) keeping the first from+size, with each hit's
// sort values; the coordinator merges the shards' hits by those values
// (ties: shard index, then doc), after checking that every shard sorted
// each entry with a compatible type (SortFieldValidation), and renders the
// values through each entry's DocValueFormat.
//
// A field's sort value comes from its doc values through its fielddata's
// comparator source: a numeric field's values are reduced to one per doc by
// the sort mode (MultiValueMode), in the comparator's type (INT for
// integer, short and byte, LONG for long, date and boolean, FLOAT for float
// and half_float, DOUBLE for double); a keyword or ip field's by its lowest
// or highest term. A doc without a value sorts as the `missing` value:
// `_last` (the default) and `_first` stand for the type's extreme in the
// right direction (for terms: a null value ordered before or after every
// term), any other value is parsed in the comparator's type.
//
// JVM artifacts not carried over: Lucene's FieldComparator slots and
// priority queues, global ordinals and the ord-based term comparison.
// Each hit's sort values are computed once and hits are compared by value;
// terms compare as bytes, the order their ordinals follow, so every
// comparison and every rendered value is the same.

use std::cmp::Ordering;

use core_codec_lucene::geo_encoding::{decode_latitude, decode_longitude};
use core_codec_lucene::half_float::sortable_short_to_half_float;
use core_codec_lucene::sloppy_math::haversin_meters;
use core_codec_lucene::reader::{IndexReader, SegmentHandle};
use core_codec_lucene::search::{BinarySplit, Hit, Query};
use core_codec_lucene::segment_writer::{sortable_int_to_float, sortable_long_to_double};
use es_index::fielddata::{FieldDataCache, FrequencyFilter, LeafOrdinals};
use es_data::date::{DateFormatter, Resolution};
use es_data::java_time::Locale;
use es_data::json::{JVal, Node as JNode};
use es_data::mapping::{FieldMapping, FloatType, LeafKind, Mapping, NumberType};
use es_index::errors::EsException;

use crate::aliases::{unknown_field, xcp};
use crate::fetch_fields::{custom_date_formatter, BuildError};
use crate::indices_options::split_string_by_comma;
use crate::json::{java_double, java_float, string};

// ---------------------------------------------------------------------------
// The request's sort entries
// ---------------------------------------------------------------------------

/// SortOrder
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Asc,
    Desc,
}

impl Order {
    /// SortOrder.fromString: Enum.valueOf of the upper-cased text.
    fn from_text(text: &str) -> Result<Order, EsException> {
        match text.to_uppercase().as_str() {
            "ASC" => Ok(Order::Asc),
            "DESC" => Ok(Order::Desc),
            other => Err(EsException::illegal_argument(format!("No enum constant org.elasticsearch.search.sort.SortOrder.{other}"))),
        }
    }
}

/// SortMode, as MultiValueMode picks values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Min,
    Max,
    Sum,
    Avg,
    Median,
}

impl Mode {
    /// SortMode.toString
    fn name(self) -> &'static str {
        match self {
            Mode::Min => "min",
            Mode::Max => "max",
            Mode::Sum => "sum",
            Mode::Avg => "avg",
            Mode::Median => "median",
        }
    }

    /// SortMode.fromString
    fn from_text(text: &str) -> Result<Mode, EsException> {
        match text.to_lowercase().as_str() {
            "min" => Ok(Mode::Min),
            "max" => Ok(Mode::Max),
            "sum" => Ok(Mode::Sum),
            "avg" => Ok(Mode::Avg),
            "median" => Ok(Mode::Median),
            _ => Err(EsException::illegal_argument(format!("Unknown SortMode [{text}]"))),
        }
    }
}

/// FieldSortBuilder.missing, as XContentParser.objectText gives it.
#[derive(Clone, Debug, PartialEq)]
pub enum MissingParam {
    Text(String),
    Num { raw: String, is_int: bool },
    Bool(bool),
}

impl MissingParam {
    /// IndexFieldData.XFieldComparatorSource.sortMissingFirst
    fn is_first(&self) -> bool {
        matches!(self, MissingParam::Text(s) if s == "_first")
    }
}

/// XFieldComparatorSource.sortMissingLast: no value, or `_last`.
fn sort_missing_last(missing: Option<&MissingParam>) -> bool {
    match missing {
        None => true,
        Some(MissingParam::Text(s)) => s == "_last",
        Some(_) => false,
    }
}

/// FieldSortBuilder
#[derive(Clone, Debug, PartialEq)]
pub struct FieldSort {
    pub field: String,
    pub order: Order,
    pub missing: Option<MissingParam>,
    pub unmapped_type: Option<String>,
    pub mode: Option<Mode>,
    pub numeric_type: Option<String>,
    pub format: Option<String>,
    pub nested: Option<NestedSort>,
}

/// NestedSortBuilder: the nested objects a field sort reads its values
/// from (its path; none: no nested context), a filter of them, the most
/// children of a document that give values, and the next level down.
#[derive(Clone, Debug, PartialEq)]
pub struct NestedSort {
    pub path: Option<String>,
    pub filter: Option<serde_json::Value>,
    pub max_children: i32,
    pub nested: Option<Box<NestedSort>>,
}

/// ShardDocSortField.NAME
pub(crate) const SHARD_DOC: &str = "_shard_doc";

impl FieldSort {
    /// SortBuilders.pitTiebreaker().unmappedType("long")
    pub(crate) fn pit_tiebreaker() -> FieldSort {
        FieldSort { unmapped_type: Some("long".to_string()), ..FieldSort::new(SHARD_DOC) }
    }

    pub(crate) fn new(field: &str) -> FieldSort {
        FieldSort {
            field: field.to_string(),
            order: Order::Asc,
            missing: None,
            unmapped_type: None,
            mode: None,
            numeric_type: None,
            format: None,
            nested: None,
        }
    }
}

/// GeoValidationMethod
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeoValidation {
    Coerce,
    IgnoreMalformed,
    Strict,
}

impl GeoValidation {
    /// GeoValidationMethod.fromString: the name, ignoring case.
    fn from_text(text: &str) -> Result<GeoValidation, EsException> {
        match text.to_ascii_uppercase().as_str() {
            "COERCE" => Ok(GeoValidation::Coerce),
            "IGNORE_MALFORMED" => Ok(GeoValidation::IgnoreMalformed),
            "STRICT" => Ok(GeoValidation::Strict),
            _ => Err(EsException::illegal_argument(format!(
                "operator needs to be either [COERCE, IGNORE_MALFORMED, STRICT], but not [{text}]"
            ))),
        }
    }
}

/// GeoDistanceSortBuilder
#[derive(Clone, Debug, PartialEq)]
pub struct GeoDistanceSort {
    pub field: String,
    pub points: Vec<es_data::geo::GeoPoint>,
    /// GeoDistance.PLANE (else ARC, the default)
    pub plane: bool,
    /// the unit's meters (DistanceUnit.DEFAULT: METERS)
    pub unit: f64,
    pub order: Order,
    pub mode: Option<Mode>,
    pub validation: Option<GeoValidation>,
    pub ignore_unmapped: bool,
    pub nested: Option<NestedSort>,
}

/// One sort entry: ScoreSortBuilder, FieldSortBuilder or
/// GeoDistanceSortBuilder.
#[derive(Clone, Debug, PartialEq)]
pub enum SortSpec {
    Score(Order),
    Field(FieldSort),
    GeoDistance(GeoDistanceSort),
    Script(ScriptSort),
}

/// ScriptSortBuilder.ScriptSortType
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptSortType {
    Number,
    String,
    /// a BytesRefSortScript's value, read by the version field type's
    /// format
    Version,
}

/// ScriptSortBuilder: the script, its type, order and mode
#[derive(Clone, Debug, PartialEq)]
pub struct ScriptSort {
    pub script: crate::script::Script,
    pub ty: ScriptSortType,
    pub order: Order,
    pub mode: Option<Mode>,
    pub nested: Option<NestedSort>,
}

const SCRIPT_SORT_FIELDS: &[&str] = &["script", "type", "order", "mode", "nested"];

/// SortBuilder.fieldOrScoreSort
fn field_or_score(name: &str) -> SortSpec {
    if name == "_score" {
        SortSpec::Score(Order::Desc)
    } else {
        SortSpec::Field(FieldSort::new(name))
    }
}

fn with_order(spec: SortSpec, order: Order) -> SortSpec {
    match spec {
        SortSpec::Score(_) => SortSpec::Score(order),
        SortSpec::Field(f) => SortSpec::Field(FieldSort { order, ..f }),
        SortSpec::GeoDistance(g) => SortSpec::GeoDistance(GeoDistanceSort { order, ..g }),
        SortSpec::Script(s) => SortSpec::Script(ScriptSort { order, ..s }),
    }
}

fn at(v: &JNode) -> (usize, usize) {
    (v.line, v.column)
}

/// SearchSourceBuilder.throwUnknownKey
fn unknown_key(node: &JNode, key: &str) -> EsException {
    EsException::parsing(node.line, node.column, format!("Unknown key for a {} in [{key}].", node.val.token_name()))
}

/// The body's `sort`: a value sorts on that name (SearchSourceBuilder.sort),
/// an array or an object goes to SortBuilder.fromXContent.
pub fn parse_body(node: &JNode) -> Result<Vec<SortSpec>, EsException> {
    let mut out = Vec::new();
    match &node.val {
        JVal::Arr(items) => {
            for item in items {
                match &item.val {
                    JVal::Obj(_) => parse_compound(item, &mut out)?,
                    JVal::Str(s) => out.push(field_or_score(s)),
                    _ => {
                        return Err(EsException::illegal_argument(
                            "malformed sort format, within the sort array, an object, or an actual string are allowed",
                        ))
                    }
                }
            }
        }
        JVal::Obj(_) => parse_compound(node, &mut out)?,
        JVal::Null => return Err(unknown_key(node, "sort")),
        v => out.push(field_or_score(&v.text().expect("a value token"))),
    }
    Ok(out)
}

/// SortBuilder.parseCompoundSortField: each key a field (or `_score`), its
/// value an order or the entry's options.
fn parse_compound(node: &JNode, out: &mut Vec<SortSpec>) -> Result<(), EsException> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    for (i, (name, v)) in fields.iter().enumerate() {
        if let JVal::Str(s) = &v.val {
            out.push(with_order(field_or_score(name), Order::from_text(s)?));
            continue;
        }
        // the token after the value: where ObjectParser stands when the
        // value is not an object
        let next = match fields.get(i + 1) {
            Some((_, n)) => (n.key.unwrap_or(at(n)), "FIELD_NAME"),
            None => (node.end, "END_OBJECT"),
        };
        match name.as_str() {
            "_score" => {
                let options = object_to_parse("_score", v, next)?;
                out.push(SortSpec::Score(parse_score_options(options)?));
            }
            "_script" => {
                let options = object_to_parse("_script", v, next)?;
                out.push(SortSpec::Script(parse_script_sort(options)?));
            }
            // GeoDistanceSortBuilder.fromXContent reads the tokens from the
            // value on; only an object's are its own
            "_geo_distance" | "_geoDistance" if matches!(v.val, JVal::Obj(_)) => {
                out.push(SortSpec::GeoDistance(parse_geo_distance(v)?));
            }
            "_geo_distance" | "_geoDistance" => {
                return Err(EsException::not_supported(format!(
                    "a [{name}] sort given as a [{}] is not supported yet",
                    v.val.token_name()
                )))
            }
            _ => {
                let options = object_to_parse("field_sort", v, next)?;
                out.push(SortSpec::Field(parse_field_options(name, options)?));
            }
        }
    }
    Ok(())
}

/// ScriptSortBuilder's ConstructingObjectParser: script and type construct
/// the builder; order and mode set on it, queued until both arrived
fn parse_script_sort(node: &JNode) -> Result<ScriptSort, EsException> {
    const NAME: &str = "_script";
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let (mut script, mut number) = (None, None);
    let mut order = Order::Asc;
    let mut mode: Option<(Mode, &JNode)> = None;
    let mut nested = None;
    for (k, v) in fields {
        if !SCRIPT_SORT_FIELDS.contains(&k.as_str()) {
            return Err(xcp(v.key.unwrap_or(at(v)), unknown_field(NAME, k, SCRIPT_SORT_FIELDS)));
        }
        let supported = match k.as_str() {
            // ValueType.OBJECT_OR_STRING
            "script" => matches!(v.val, JVal::Obj(_) | JVal::Str(_)),
            "nested" => matches!(v.val, JVal::Obj(_)),
            _ => matches!(v.val, JVal::Str(_)),
        };
        if !supported {
            return Err(xcp(at(v), format!("[{NAME}] {k} doesn't support values of type: {}", v.val.token_name())));
        }
        if k == "nested" {
            // its setter may be queued; the value is parsed as it comes
            nested = Some(parse_nested_sort(v).map_err(|(loc, e)| xcp(loc, format!("[{NAME}] failed to parse field [nested]")).with_cause(e))?);
            continue;
        }
        let text = || match &v.val {
            JVal::Str(s) => s.clone(),
            _ => String::new(),
        };
        let applied: Result<(), EsException> = (|| {
            match k.as_str() {
                "script" => script = Some(crate::script::parse_script_node(v)?),
                // ScriptSortType.fromString
                "type" => {
                    number = Some(match text().as_str() {
                        "number" => ScriptSortType::Number,
                        "string" => ScriptSortType::String,
                        "version" => ScriptSortType::Version,
                        other => return Err(EsException::illegal_argument(format!("Unknown ScriptSortType [{other}]"))),
                    })
                }
                "order" => order = Order::from_text(&text())?,
                "mode" => mode = Some((Mode::from_text(&text())?, v)),
                _ => unreachable!("declared"),
            }
            Ok(())
        })();
        if let Err(e) = applied {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(at(v), format!("[{NAME}] failed to parse field [{k}]")).with_cause(e));
        }
        // sortMode, applied once the builder exists (on its arrival when
        // the constructor's arguments came before it)
        if let (Some((m, at_mode)), Some(ScriptSortType::String), true) = (mode, number, script.is_some()) {
            if matches!(m, Mode::Sum | Mode::Avg | Mode::Median) {
                let refused = EsException::illegal_argument(format!("script sort of type [string] doesn't support mode [{}]", m.name()));
                let mode_failed = xcp(at(at_mode), format!("[{NAME}] failed to parse field [mode]")).with_cause(refused);
                // a queued setter fails as the builder is built, under the
                // parse of the field that completed its arguments
                return Err(match k == "mode" {
                    true => mode_failed,
                    false => xcp(at(v), format!("[{NAME}] failed to parse field [{k}]")).with_cause(
                        xcp(at(at_mode), format!("failed to build [{NAME}] after last required field arrived")).with_cause(mode_failed),
                    ),
                });
            }
        }
    }
    let missing: Vec<&str> = [("script", script.is_none()), ("type", number.is_none())].iter().filter(|(_, m)| *m).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        return Err(EsException::illegal_argument(format!("Required [{}]", missing.join(", "))));
    }
    Ok(ScriptSort { script: script.expect("checked"), ty: number.expect("checked"), order, mode: mode.map(|(m, _)| m), nested })
}

/// ObjectParser.parse on a value that is not START_OBJECT: the parser moves
/// to the next token, which must be one (an array's first element can be).
fn object_to_parse<'a>(parser: &str, v: &'a JNode, next: ((usize, usize), &str)) -> Result<&'a JNode, EsException> {
    let expected = |loc, token: &str| xcp(loc, format!("[{parser}] Expected START_OBJECT but was: {token}"));
    match &v.val {
        JVal::Obj(_) => Ok(v),
        JVal::Arr(items) => match items.first() {
            Some(first) if matches!(first.val, JVal::Obj(_)) => {
                if items.len() > 1 {
                    // ES goes on reading the following elements' tokens as
                    // sort entries
                    return Err(EsException::not_supported(format!(
                        "sort options given as an array of {} objects are not supported yet",
                        items.len()
                    )));
                }
                Ok(first)
            }
            Some(first) => Err(expected(at(first), first.val.token_name())),
            None => Err(expected(v.end, "END_ARRAY")),
        },
        _ => Err(expected(next.0, next.1)),
    }
}

/// GeoDistanceSortBuilder.fromXContent: each array or object (or string)
/// a field's points, each other value an option.
fn parse_geo_distance(node: &JNode) -> Result<GeoDistanceSort, EsException> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut field_name: Option<String> = None;
    let mut points = Vec::new();
    let mut g = GeoDistanceSort {
        field: String::new(),
        points: Vec::new(),
        plane: false,
        unit: es_data::geo::DistanceUnit::METERS.0,
        order: Order::Asc,
        mode: None,
        validation: None,
        ignore_unmapped: false,
        nested: None,
    };
    let reset = |field_name: &Option<String>, name: &str, v: &JNode| match field_name {
        Some(f) if f != name => Err(EsException::parsing(
            v.line,
            v.column,
            format!("Trying to reset fieldName to [{name}], already set to [{f}]."),
        )),
        _ => Ok(()),
    };
    for (name, v) in fields {
        match &v.val {
            JVal::Arr(items) => {
                parse_geo_points(items, &mut points)?;
                field_name = Some(name.clone());
            }
            // NestedSortBuilder.fromXContent, its failure unwrapped
            JVal::Obj(_) if name == "nested" => g.nested = Some(parse_nested_sort(v).map_err(|(_, e)| e)?),
            JVal::Obj(_) => {
                reset(&field_name, name, v)?;
                field_name = Some(name.clone());
                points.push(es_data::geo::parse_point(v, false).map_err(EsException::from)?);
            }
            // not a value token: skipped
            JVal::Null => {}
            val => {
                let text = val.text().expect("a value");
                match name.as_str() {
                    "order" => g.order = Order::from_text(&text)?,
                    "unit" => g.unit = es_data::geo::DistanceUnit::from_string(&text).map_err(EsException::from)?.0,
                    // GeoDistance.fromString
                    "distance_type" => {
                        g.plane = match text.to_lowercase().as_str() {
                            "plane" => true,
                            "arc" => false,
                            other => return Err(EsException::illegal_argument(format!("No geo distance for [{other}]"))),
                        }
                    }
                    "validation_method" => g.validation = Some(GeoValidation::from_text(&text)?),
                    "mode" => g.mode = Some(Mode::from_text(&text)?),
                    // a deprecated name, whose use ES warns about
                    "sort_mode" => {
                        return Err(EsException::not_supported(
                            "the deprecated [sort_mode] option of a [_geo_distance] sort is not supported yet, use [mode]",
                        ))
                    }
                    // parser.booleanValue()
                    "ignore_unmapped" => {
                        g.ignore_unmapped = match val {
                            JVal::Bool(b) => *b,
                            JVal::Str(s) if s == "true" => true,
                            JVal::Str(s) if s == "false" => false,
                            JVal::Str(s) => {
                                return Err(EsException::illegal_argument(format!(
                                    "Failed to parse value [{}] as only [true] or [false] are allowed.",
                                    es_data::inet::truncate_for_error(s)
                                )))
                            }
                            _ => {
                                return Err(EsException::not_supported(format!(
                                    "an [ignore_unmapped] of [{text}] in a [_geo_distance] sort is not supported yet"
                                )))
                            }
                        }
                    }
                    // GeoPoint.resetFromString
                    _ if matches!(val, JVal::Str(_)) => {
                        reset(&field_name, name, v)?;
                        points.push(es_data::geo::reset_from_string(&text, false).map_err(EsException::from)?);
                        field_name = Some(name.clone());
                    }
                    _ => match &field_name {
                        Some(f) if f == name => {
                            return Err(EsException::parsing(
                                v.line,
                                v.column,
                                format!("Only geohashes of type string supported for field [{name}]"),
                            ))
                        }
                        Some(_) => {
                            return Err(EsException::parsing(v.line, v.column, format!("[_geo_distance] does not support [{name}]")))
                        }
                        // fieldName.equals on a null fieldName
                        None => {
                            return Err(EsException {
                                status: 500,
                                ..EsException::java(
                                    "null_pointer_exception",
                                    "Cannot invoke \"String.equals(Object)\" because \"fieldName\" is null",
                                )
                            })
                        }
                    },
                }
            }
        }
    }
    // the GeoDistanceSortBuilder constructor
    if points.is_empty() {
        return Err(EsException::illegal_argument("Geo distance sorting needs at least one point."));
    }
    // the sortMode setter
    if g.mode == Some(Mode::Sum) {
        return Err(EsException::illegal_argument("sort_mode [sum] isn't supported for sorting by geo distance"));
    }
    g.field = field_name.expect("a field with its points");
    g.points = points;
    Ok(g)
}

/// GeoDistanceSortBuilder.parseGeoPoints: a number and the next one are a
/// point's longitude and latitude, any other element a point.
fn parse_geo_points(items: &[JNode], points: &mut Vec<es_data::geo::GeoPoint>) -> Result<(), EsException> {
    let mut i = 0;
    while i < items.len() {
        if let JVal::Num { raw, .. } = &items[i].val {
            let lon = java_parse_double(raw)?;
            let lat = match items.get(i + 1).map(|n| &n.val) {
                Some(JVal::Num { raw, .. }) => java_parse_double(raw)?,
                next => {
                    return Err(EsException::new(
                        "parse_exception",
                        format!(
                            "geo point parsing: expected second number but got [{}] instead",
                            next.map_or("END_ARRAY", JVal::token_name)
                        ),
                        400,
                    ))
                }
            };
            points.push(es_data::geo::GeoPoint { lat, lon });
            i += 2;
        } else {
            points.push(es_data::geo::parse_point(&items[i], false).map_err(EsException::from)?);
            i += 1;
        }
    }
    Ok(())
}

const SCORE_FIELDS: &[&str] = &["order"];
const FIELD_SORT_FIELDS: &[&str] = &["missing", "unmapped_type", "order", "mode", "nested", "numeric_type", "format"];

/// ScoreSortBuilder's ObjectParser.
fn parse_score_options(node: &JNode) -> Result<Order, EsException> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut order = Order::Desc;
    for (k, v) in fields {
        if k != "order" {
            return Err(xcp(v.key.unwrap_or(at(v)), unknown_field("_score", k, SCORE_FIELDS)));
        }
        let JVal::Str(s) = &v.val else {
            return Err(xcp(at(v), format!("[_score] {k} doesn't support values of type: {}", v.val.token_name())));
        };
        order = Order::from_text(s).map_err(|e| xcp(at(v), format!("[_score] failed to parse field [{k}]")).with_cause(e))?;
    }
    Ok(order)
}

/// FieldSortBuilder's ObjectParser.
fn parse_field_options(name: &str, node: &JNode) -> Result<FieldSort, EsException> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut f = FieldSort::new(name);
    for (k, v) in fields {
        if !FIELD_SORT_FIELDS.contains(&k.as_str()) {
            return Err(xcp(v.key.unwrap_or(at(v)), unknown_field("field_sort", k, FIELD_SORT_FIELDS)));
        }
        let supported = match k.as_str() {
            // ValueType.VALUE
            "missing" => !matches!(v.val, JVal::Obj(_) | JVal::Arr(_)),
            "nested" => matches!(v.val, JVal::Obj(_)),
            _ => matches!(v.val, JVal::Str(_)),
        };
        if !supported {
            return Err(xcp(at(v), format!("[field_sort] {k} doesn't support values of type: {}", v.val.token_name())));
        }
        if k == "nested" {
            // ObjectParser.declareObject: NestedSortBuilder.fromXContent,
            // its failure located where the parser stood
            let nested = parse_nested_sort(v).map_err(|(loc, e)| xcp(loc, "[field_sort] failed to parse field [nested]").with_cause(e))?;
            f.nested = Some(nested);
            continue;
        }
        let text = || match &v.val {
            JVal::Str(s) => s.clone(),
            _ => unreachable!("checked"),
        };
        let applied: Result<(), EsException> = (|| {
            match k.as_str() {
                "missing" => {
                    f.missing = match &v.val {
                        JVal::Null => None,
                        JVal::Str(s) => Some(MissingParam::Text(s.clone())),
                        JVal::Num { raw, is_int } => Some(MissingParam::Num { raw: raw.clone(), is_int: *is_int }),
                        JVal::Bool(b) => Some(MissingParam::Bool(*b)),
                        _ => unreachable!("checked"),
                    }
                }
                "unmapped_type" => f.unmapped_type = Some(text()),
                "order" => f.order = Order::from_text(&text())?,
                "mode" => f.mode = Some(Mode::from_text(&text())?),
                "numeric_type" => {
                    // FieldSortBuilder.setNumericType
                    let lower = text().to_lowercase();
                    if !matches!(lower.as_str(), "long" | "double" | "date" | "date_nanos") {
                        return Err(EsException::illegal_argument(format!(
                            "invalid value for [numeric_type], must be [long, double, date, date_nanos], got {lower}"
                        )));
                    }
                    f.numeric_type = Some(lower);
                }
                "format" => f.format = Some(text()),
                _ => unreachable!("declared"),
            }
            Ok(())
        })();
        if let Err(e) = applied {
            if e.error_type == "feature_not_supported" {
                return Err(e);
            }
            return Err(xcp(at(v), format!("[field_sort] failed to parse field [{k}]")).with_cause(e));
        }
    }
    Ok(f)
}

/// NestedSortBuilder.fromXContent (the value is an object); a failure
/// comes with the location of the token the parser stood on.
fn parse_nested_sort(node: &JNode) -> Result<NestedSort, ((usize, usize), EsException)> {
    let JVal::Obj(fields) = &node.val else {
        return Err((at(node), EsException::illegal_argument("malformed nested sort format, must start with an object")));
    };
    let mut nested = NestedSort { path: None, filter: None, max_children: i32::MAX, nested: None };
    for (k, v) in fields {
        match k.as_str() {
            // parser.text()
            "path" => {
                nested.path = Some(match &v.val {
                    JVal::Str(s) => s.clone(),
                    JVal::Num { raw, .. } => raw.clone(),
                    JVal::Bool(b) => b.to_string(),
                    other => {
                        return Err((
                            at(v),
                            EsException::illegal_argument(format!("Expected text at {}:{} but found {}", v.line, v.column, other.token_name())),
                        ))
                    }
                })
            }
            "filter" => nested.filter = Some(parse_nested_filter(v)?),
            // parser.intValue(): numbers truncated, strings parsed
            "max_children" => {
                nested.max_children = match &v.val {
                    JVal::Num { raw, .. } => match raw.parse::<i32>() {
                        Ok(i) => i,
                        Err(_) => java_parse_double(raw).map_err(|e| (at(v), e))? as i32,
                    },
                    JVal::Str(s) => java_parse_integer(s, i32::MIN as i64, i32::MAX as i64).map_err(|e| (at(v), e))? as i32,
                    // Jackson's failure, located after the token (its
                    // `at [Source: ...]` suffix left out: DIVERGENCES D-0001)
                    other => {
                        let message = format!(
                            "Current token ({}) not numeric, can not use numeric value accessors",
                            other.token_name()
                        );
                        let width = match other {
                            JVal::Null | JVal::Bool(true) => 4,
                            JVal::Bool(false) => 5,
                            _ => 1,
                        };
                        return Err((
                            at(v),
                            EsException::java("x_content_parse_exception", format!("[{}:{}] {message}", v.line, v.column + width))
                                .with_cause(EsException::java("json_parse_exception", message)),
                        ));
                    }
                }
            }
            "nested" => nested.nested = Some(Box::new(parse_nested_sort(v)?)),
            _ => {
                return Err((at(v), EsException::illegal_argument(format!("malformed nested sort format, unknown field name [{k}]"))))
            }
        }
    }
    Ok(nested)
}

/// SortBuilder.parseNestedFilter: parseTopLevelQuery, its failure a
/// ParsingException where the parser stood. The query is parsed here as
/// no index's mapping sees it; it is built for each index with its own.
fn parse_nested_filter(node: &JNode) -> Result<serde_json::Value, ((usize, usize), EsException)> {
    let value = crate::admin::to_value(node);
    let mut kinds = crate::dsl::FieldMap::new();
    kinds.parse_only = true;
    match crate::dsl::parse_query(&value, &crate::dsl::FieldTypes::Mapping(&kinds)).map_err(crate::action::dsl_exception) {
        // a failure that needs a mapping is the shards' (as in a retriever)
        Ok(_) => Ok(value),
        Err(e) if e.error_type == "query_shard_exception" => Ok(value),
        Err(e) => {
            let e = crate::search::locate_unknown_query(e, node);
            // a value that is no object: parseInnerQueryBuilder has read
            // the next token
            let next = match &node.val {
                JVal::Obj(_) => at(node),
                JVal::Arr(items) => items.first().map_or(node.end, at),
                JVal::Null => (node.line, node.column + 4),
                JVal::Bool(b) => (node.line, node.column + if *b { 4 } else { 5 }),
                JVal::Num { raw, .. } => (node.line, node.column + raw.len()),
                JVal::Str(s) => (node.line, node.column + s.len() + 2),
            };
            let (loc, e) = match e.parse_location {
                Some(loc) => (loc, e),
                None if e.error_type == "parsing_exception" => {
                    (next, EsException { parse_location: Some(next), ..e })
                }
                None => (next, e),
            };
            Err((loc, EsException::parsing(loc.0, loc.1, "Expected filter element.").with_cause(e)))
        }
    }
}

/// RestSearchAction: the `sort` URL parameter, comma-separated `field`,
/// `field:asc` or `field:desc` (any other suffix drops the entry).
pub fn parse_url(param: &str) -> Vec<SortSpec> {
    let mut out = Vec::new();
    for entry in split_string_by_comma(param) {
        match entry.rfind(':') {
            Some(i) => {
                let order = match &entry[i + 1..] {
                    "asc" => Order::Asc,
                    "desc" => Order::Desc,
                    _ => continue,
                };
                out.push(with_order(field_or_score(&entry[..i]), order));
            }
            None => out.push(field_or_score(&entry)),
        }
    }
    out
}

/// The body's `track_scores` (XContentParser.booleanValue).
pub fn parse_track_scores(node: &JNode) -> Result<bool, EsException> {
    match &node.val {
        JVal::Bool(b) => Ok(*b),
        // Booleans.parseBoolean
        JVal::Str(s) => match s.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(EsException::illegal_argument(format!("Failed to parse value [{s}] as only [true] or [false] are allowed."))),
        },
        JVal::Num { raw, is_int } => {
            // Jackson's getBooleanValue on a number token, located after the
            // token (Jackson's current location); the `at [Source: ...]`
            // suffix is left out (DIVERGENCES D-0001)
            let token = if *is_int { "VALUE_NUMBER_INT" } else { "VALUE_NUMBER_FLOAT" };
            let message = format!("Current token ({token}) not of boolean type");
            let after = (node.line, node.column + raw.chars().count());
            Err(xcp(after, &message).with_cause(EsException::java("json_parse_exception", message)))
        }
        _ => Err(unknown_key(node, "track_scores")),
    }
}

/// A search_after value as SearchAfterBuilder.fromXContent reads it: a JSON
/// number as Integer, Long or Double (a bigger integer as its text), a
/// string, a boolean or null.
#[derive(Clone, Debug, PartialEq)]
pub enum AfterValue {
    Int(i32),
    Long(i64),
    Double(f64),
    Text(String),
    Bool(bool),
    Null,
}

impl AfterValue {
    /// Object.toString
    fn java_string(&self) -> String {
        match self {
            AfterValue::Int(i) => i.to_string(),
            AfterValue::Long(l) => l.to_string(),
            AfterValue::Double(d) => java_double(*d),
            AfterValue::Text(s) => s.clone(),
            AfterValue::Bool(b) => b.to_string(),
            AfterValue::Null => "null".to_string(),
        }
    }
}

/// The body's `search_after` (only an array reaches SearchAfterBuilder).
pub fn parse_search_after(node: &JNode) -> Result<Vec<AfterValue>, EsException> {
    let JVal::Arr(items) = &node.val else {
        return Err(unknown_key(node, "search_after"));
    };
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        values.push(match &item.val {
            JVal::Num { raw, is_int: true } => match raw.parse::<i64>() {
                Ok(l) => match i32::try_from(l) {
                    Ok(i) => AfterValue::Int(i),
                    Err(_) => AfterValue::Long(l),
                },
                Err(_) => AfterValue::Text(raw.clone()),
            },
            JVal::Num { raw, is_int: false } => AfterValue::Double(raw.parse::<f64>().unwrap_or(f64::NAN)),
            JVal::Str(s) => AfterValue::Text(s.clone()),
            JVal::Bool(b) => AfterValue::Bool(*b),
            JVal::Null => AfterValue::Null,
            other => {
                return Err(EsException::parsing(
                    item.line,
                    item.column,
                    format!(
                        "Expected [VALUE_STRING] or [VALUE_NUMBER] or [VALUE_BOOLEAN] or [VALUE_NULL] but found [{}] inside search_after.",
                        other.token_name()
                    ),
                ))
            }
        });
    }
    if values.is_empty() {
        return Err(EsException::illegal_argument("Values must contains at least one value."));
    }
    Ok(values)
}

// ---------------------------------------------------------------------------
// Java number conversions
// ---------------------------------------------------------------------------

fn number_format(s: &str) -> EsException {
    EsException::java("number_format_exception", format!("For input string: \"{s}\""))
}

/// Long.parseLong / Integer.parseInt over ASCII digits.
fn java_parse_integer(s: &str, min: i64, max: i64) -> Result<i64, EsException> {
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(number_format(s));
    }
    match s.strip_prefix('+').unwrap_or(s).parse::<i64>() {
        Ok(v) if v >= min && v <= max => Ok(v),
        _ => Err(number_format(s)),
    }
}

fn java_parse_long(s: &str) -> Result<i64, EsException> {
    java_parse_integer(s, i64::MIN, i64::MAX)
}

fn java_parse_int(s: &str) -> Result<i32, EsException> {
    java_parse_integer(s, i32::MIN as i64, i32::MAX as i64).map(|v| v as i32)
}

fn java_parse_double(s: &str) -> Result<f64, EsException> {
    es_data::document::java_parse_double(s).map_err(EsException::from)
}

fn java_parse_float(s: &str) -> Result<f32, EsException> {
    es_data::document::java_parse_float(s).map_err(EsException::from)
}

/// Math.round(double)
fn java_round(x: f64) -> i64 {
    if x.is_nan() {
        return 0;
    }
    let f = x.floor();
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    r as i64
}

/// A JSON number token as java.lang.Number: an integer that fits a long
/// (Integer or Long), a bigger one (BigInteger), or a Double.
enum JavaNumber {
    Long(i64),
    Big(i128),
    Double(f64),
}

impl JavaNumber {
    fn of(raw: &str, is_int: bool) -> JavaNumber {
        if is_int {
            if let Ok(l) = raw.parse::<i64>() {
                return JavaNumber::Long(l);
            }
            if let Ok(b) = raw.parse::<i128>() {
                return JavaNumber::Big(b);
            }
        }
        JavaNumber::Double(raw.parse::<f64>().unwrap_or(f64::NAN))
    }

    fn int_value(&self) -> i32 {
        match self {
            JavaNumber::Long(l) => *l as i32,
            JavaNumber::Big(b) => *b as i32,
            JavaNumber::Double(d) => *d as i32,
        }
    }

    fn long_value(&self) -> i64 {
        match self {
            JavaNumber::Long(l) => *l,
            JavaNumber::Big(b) => *b as i64,
            JavaNumber::Double(d) => *d as i64,
        }
    }

    fn float_value(&self) -> f32 {
        match self {
            JavaNumber::Long(l) => *l as f32,
            JavaNumber::Big(b) => *b as f32,
            JavaNumber::Double(d) => *d as f32,
        }
    }

    fn double_value(&self) -> f64 {
        match self {
            JavaNumber::Long(l) => *l as f64,
            JavaNumber::Big(b) => *b as f64,
            JavaNumber::Double(d) => *d,
        }
    }

    fn java_string(&self) -> String {
        match self {
            JavaNumber::Long(l) => l.to_string(),
            JavaNumber::Big(b) => b.to_string(),
            JavaNumber::Double(d) => java_double(*d),
        }
    }
}

// ---------------------------------------------------------------------------
// Sort fields: what each shard sorts by
// ---------------------------------------------------------------------------

/// SortField.Type, as the comparator sources reduce it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortType {
    Score,
    Doc,
    Int,
    Long,
    Float,
    Double,
    String,
    /// LatLonPointSortField (a single point's distance sort): its values
    /// are doubles, its type one the shards' sorts are not checked against
    Custom,
}

impl SortType {
    fn name(self) -> &'static str {
        match self {
            SortType::Score => "SCORE",
            SortType::Doc => "DOC",
            SortType::Int => "INT",
            SortType::Long => "LONG",
            SortType::Float => "FLOAT",
            SortType::Double => "DOUBLE",
            SortType::String => "STRING",
            SortType::Custom => "CUSTOM",
        }
    }

    /// SearchAfterBuilder.extractSortType: a LatLonPointSortField is DOUBLE
    fn after_type(self) -> SortType {
        match self {
            SortType::Custom => SortType::Double,
            other => other,
        }
    }

    fn is_numeric(self) -> bool {
        matches!(self, SortType::Int | SortType::Long | SortType::Float | SortType::Double)
    }

    fn is_floating(self) -> bool {
        matches!(self, SortType::Float | SortType::Double)
    }
}

/// A hit's value for one sort field (a FieldDoc's field): Integer, Long,
/// Float, Double or BytesRef (null for a term-sorted doc without a value).
#[derive(Clone, Debug, PartialEq)]
pub enum SortValue {
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Bytes(Option<Vec<u8>>),
}

/// How a field's numeric doc values encode its values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumData {
    /// the long itself (long, integer, short, byte, date, boolean, _seq_no)
    Long,
    /// NumericUtils.doubleToSortableLong
    Double,
    /// NumericUtils.floatToSortableInt
    Float,
    /// HalfFloatPoint.halfFloatToSortableShort
    HalfFloat,
    /// ScaledFloatLeafFieldData: the scaled long times the inverse of the
    /// scaling factor (its bits)
    Scaled(u64),
}

impl NumData {
    /// SortedNumericLongValues of the fielddata (a floating-point field's
    /// values cast to long: FieldData.castToLong)
    fn to_long(self, v: i64) -> i64 {
        match self {
            NumData::Long => v,
            _ => self.to_double(v) as i64,
        }
    }

    /// SortedNumericDoubleValues of the fielddata
    fn to_double(self, v: i64) -> f64 {
        match self {
            NumData::Long => v as f64,
            NumData::Double => sortable_long_to_double(v),
            NumData::Float => sortable_int_to_float(v as i32) as f64,
            NumData::HalfFloat => sortable_short_to_half_float(v as i16) as f64,
            NumData::Scaled(inverse) => v as f64 * f64::from_bits(inverse),
        }
    }
}

/// SortedNumericIndexFieldData's conversion of a date field's values to
/// the sort's resolution (each value of a doc, before the sort mode picks
/// one; a value the conversion refuses fails the shard).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Convert {
    None,
    /// DateUtils.toMilliSeconds: a date_nanos field sorted as `date` (or
    /// as `double`, through NanoSecondFieldData.getLongValues)
    NanosToMillis,
    /// DateUtils.toNanoSeconds: a date field sorted as `date_nanos`
    MillisToNanos,
}

impl Convert {
    fn apply(self, v: i64) -> Result<i64, EsException> {
        match self {
            Convert::None => Ok(v),
            Convert::NanosToMillis => es_data::date::nanos_to_millis(v).map_err(EsException::illegal_argument),
            Convert::MillisToNanos => es_data::date::millis_to_nanos(v).map_err(EsException::illegal_argument),
        }
    }
}

/// Where a sort field's values come from.
#[derive(Clone, Debug)]
enum Source {
    Score,
    Doc,
    /// ShardDocSortField: the shard request index and the doc
    ShardDoc,
    Numeric {
        /// the doc-values field; None: a field type built for unmapped_type
        field: Option<String>,
        data: NumData,
        /// a date's values in the target resolution (convertNumeric)
        convert: Convert,
        mode: Mode,
        /// missingObject, failing at comparator creation
        missing: Result<SortValue, EsException>,
        /// a runtime field's script, whose values of the sorted documents
        /// are the doc values (its ScriptFieldData)
        runtime: Option<std::sync::Arc<crate::runtime_fields::Compiled>>,
    },
    Terms {
        field: Option<String>,
        /// the highest term (MAX) instead of the lowest
        max: bool,
        /// a custom missing value, substituted (ReplaceMissing)
        missing: Option<Vec<u8>>,
        /// every doc's value (ConstantIndexFieldData: the _index field)
        constant: Option<Vec<u8>>,
        /// a flattened field's key: the keyed field's values of that key
        /// (KeyedFlattenedFieldData)
        key: Option<String>,
        /// a text field's terms uninverted (PagedBytesIndexFieldData), with
        /// its frequency filter, instead of doc values
        uninvert: Option<FrequencyFilter>,
        /// binary doc values (BinaryIndexFieldData) and how a document's
        /// blob reads as its values: a ColumNAR keyword, a columnar _id
        split: Option<BinarySplit>,
        /// a flattened field (its root, or one of its keys): the root's
        /// name and how the index keeps its doc values
        flattened: Option<(String, es_data::mapping::FlattenedLayout)>,
        /// a runtime field's script (as Numeric's)
        runtime: Option<std::sync::Arc<crate::runtime_fields::Compiled>>,
    },
    /// ScriptSortBuilder's comparator source: the script's value of each
    /// document (one value, so the sort mode never picks among several);
    /// computed for a segment's hits at once (`script_values`)
    Script {
        script: std::sync::Arc<crate::script_score::ScoreScript>,
        ty: ScriptSortType,
        /// the collector scores the documents (the sort has a _score
        /// entry, or track_scores): else the script's _score reads 0
        scores: bool,
        /// the value mode (sortMode, else MAX descending and MIN
        /// ascending), which only a nested context's children use
        mode: Mode,
    },
    /// GeoDistanceSortBuilder's comparator source: each of a doc's points'
    /// distances to each of the sort's points, reduced by the mode; a doc
    /// without a point sorts as +Infinity, whatever the order
    GeoDistance {
        /// the geo_point field; None: an unmapped field (ignore_unmapped)
        field: Option<String>,
        points: Vec<es_data::geo::GeoPoint>,
        plane: bool,
        unit: f64,
        mode: Mode,
        /// a geo_point runtime field's script (GeoPointScriptFieldData)
        runtime: Option<std::sync::Arc<crate::runtime_fields::Compiled>>,
    },
}

/// DocValueFormat of a sort field, both ways: how its values render and how
/// search_after values parse.
#[derive(Clone, Debug)]
enum ValueFormat {
    Raw,
    Boolean,
    Ip,
    /// DateTime: the field's formatter, or the requested format's
    /// (which also turns on formatSortValues), in milliseconds or
    /// (withNanosecondResolution) nanoseconds
    Date { field: &'static DateFormatter, custom: Option<DateFormatter>, resolution: Resolution },
    /// DocValueFormat.TIME_SERIES_ID
    Tsid,
    /// TimeSeriesRoutingHashFieldMapper's (Uid.decodeId)
    RoutingHash,
}

/// One entry of a shard's sort (SortField and its DocValueFormat).
#[derive(Clone, Debug)]
pub struct SortField {
    /// SortField.getField(): None for _score and _doc
    name: Option<String>,
    pub ty: SortType,
    reverse: bool,
    /// a null term sorts after every term (TermOrdValComparator's
    /// sortMissingLast: XFieldComparatorSource.sortMissingLast ^ reversed)
    missing_last: bool,
    source: Source,
    format: ValueFormat,
    /// what FieldSortBuilder.getMinMaxOrNull reads of the field
    shortcut: Shortcut,
    /// the nested context the values come from (IndexFieldData.Nested)
    nested: Option<Box<NestedPlan>>,
}

/// IndexFieldData.Nested: the documents the sorted ones are (the root
/// filter's bitset), the nested documents whose values they take (the
/// inner query) and the most children that give values.
#[derive(Clone, Debug)]
struct NestedPlan {
    root: Query,
    inner: Query,
    max_children: i32,
}

/// What FieldSortBuilder.getMinMaxOrNull reads of a mapped field: a
/// keyword field's terms, a number field's points (NumberFieldType
/// parsePoint: LongPoint, IntPoint for integer, short and byte, DoublePoint,
/// FloatPoint; a half_float's comparator source has the CUSTOM sort type)
/// or a date field's (LongPoint); nothing for the others
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shortcut {
    None,
    Keyword,
    Long,
    Int,
    Double,
    Float,
    Date,
}

impl SortField {
    fn score(reverse: bool) -> SortField {
        SortField {
            name: None,
            ty: SortType::Score,
            reverse,
            missing_last: false,
            source: Source::Score,
            format: ValueFormat::Raw,
            shortcut: Shortcut::None,
            nested: None,
        }
    }

    fn name_text(&self) -> &str {
        self.name.as_deref().unwrap_or("null")
    }

    /// SortField.getField(): the field's name (None for _score and _doc)
    pub fn field_name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

/// A shard's sort (SortAndFormats).
#[derive(Clone, Debug)]
pub struct ShardSort {
    pub fields: Vec<SortField>,
}

/// What a sorted field's fielddata is.
#[derive(Clone, Debug)]
enum Kind {
    Text { fielddata: bool },
    Keyword,
    Ip,
    Number(NumberType),
    Floating(FloatType),
    /// ScaledFloatIndexFieldData: doubles from the scaled longs (the
    /// scaling factor)
    Scaled(f64),
    Date { formatter: &'static DateFormatter, locale: Locale, resolution: Resolution },
    Boolean,
    Binary,
    /// RangeFieldType (BinaryIndexFieldData with a sortField that refuses)
    Range,
    /// MatchOnlyTextFieldType without doc values
    MatchOnlyText,
    GeoPoint,
    DenseVector,
    /// CompletionFieldType and PercolatorFieldType: MappedFieldType's
    /// fielddataBuilder (the type's name)
    NoFielddata(&'static str),
    /// SearchAsYouTypeFieldType: MappedFieldType's fielddataBuilder
    SearchAsYouType,
    /// SparseVectorFieldType.fielddataBuilder refuses
    SparseVector,
    /// rank_feature or rank_features (the type name)
    RankFeature(&'static str),
    SeqNo,
    Index,
    /// TimeSeriesIdFieldType (sorted doc values)
    Tsid,
    /// TimeSeriesRoutingHashFieldType (sorted doc values)
    RoutingHash,
    /// ColumnarIdFieldType (binary doc values of the encoded ids)
    Id,
}

impl Kind {
    fn of(kind: &LeafKind, fm: &FieldMapping) -> Kind {
        match kind {
            LeafKind::Text { .. } => Kind::Text { fielddata: fm.echo.fielddata },
            LeafKind::Keyword { .. } => Kind::Keyword,
            LeafKind::Number { ty, .. } => Kind::Number(*ty),
            // TokenCountFieldType: NumberFieldType's INTEGER
            LeafKind::TokenCount(_) => Kind::Number(es_data::mapping::NumberType::Integer),
            // Murmur3FieldType: SortedNumericIndexFieldData of NumericType.LONG
            LeafKind::Murmur3 => Kind::Number(es_data::mapping::NumberType::Long),
            LeafKind::FloatingPoint { ty, .. } => Kind::Floating(*ty),
            LeafKind::ScaledFloat(sf) => Kind::Scaled(sf.scaling_factor),
            LeafKind::Date { formatter, locale, resolution, .. } => {
                Kind::Date { formatter, locale: *locale, resolution: *resolution }
            }
            LeafKind::Boolean { .. } => Kind::Boolean,
            LeafKind::Ip { .. } => Kind::Ip,
            LeafKind::Binary => Kind::Binary,
            LeafKind::Range { .. } => Kind::Range,
            LeafKind::MatchOnlyText => Kind::MatchOnlyText,
            LeafKind::SearchAsYouType { .. } => Kind::SearchAsYouType,
            LeafKind::GeoPoint { .. } => Kind::GeoPoint,
            LeafKind::DenseVector(_) => Kind::DenseVector,
            LeafKind::SparseVector(_) => Kind::SparseVector,
            LeafKind::RankFeature(_) => Kind::RankFeature("rank_feature"),
            LeafKind::RankFeatures { .. } => Kind::RankFeature("rank_features"),
            LeafKind::Completion(_) => Kind::NoFielddata("completion"),
            LeafKind::Percolator(_) => Kind::NoFielddata("percolator"),
            // RootFlattenedFieldType.fielddataBuilder with root doc values:
            // SortedSetOrdinalsIndexFieldData, as a keyword's
            LeafKind::Flattened(_) => Kind::Keyword,
            // JoinFieldType / ParentIdFieldType: SortedSetOrdinalsIndexFieldData
            LeafKind::Join(_) | LeafKind::ParentId { .. } => Kind::Keyword,
        }
    }

    /// IndexNumericFieldData
    fn is_numeric(&self) -> bool {
        matches!(self, Kind::Number(_) | Kind::Floating(_) | Kind::Scaled(_) | Kind::Date { .. } | Kind::Boolean | Kind::SeqNo)
    }
}

/// The field type a sort entry resolved to (MappedFieldType).
struct Resolved {
    /// its name (the fielddata's field name)
    name: String,
    type_name: String,
    kind: Kind,
    doc_values: bool,
    /// its values are in the index (not a type built for unmapped_type)
    stored: bool,
}

/// Types of the default distribution's mapper registry that have no
/// anonymous form here.
const OTHER_FIELD_TYPES: &[&str] = &[
    "scaled_float", "unsigned_long", "search_as_you_type", "token_count", "wildcard",
    "constant_keyword", "version", "flattened", "completion", "sparse_vector",
    "semantic_text", "geo_shape", "point", "shape", "histogram", "exponential_histogram", "aggregate_metric_double",
    "counted_keyword", "integer_range", "long_range", "float_range", "double_range", "date_range", "ip_range",
    "percolator", "join", "murmur3", "annotated_text", "icu_collation_keyword", "alias", "rank_vectors", "patterned_text",
];

/// SearchExecutionContext.buildAnonymousFieldType: a mapper of the type,
/// named `__anonymous_`, built from no parameters.
fn anonymous(ty: &str) -> Result<Resolved, EsException> {
    let (kind, doc_values) = match ty {
        "text" => (Kind::Text { fielddata: false }, false),
        "keyword" => (Kind::Keyword, true),
        "long" => (Kind::Number(NumberType::Long), true),
        "integer" => (Kind::Number(NumberType::Integer), true),
        "short" => (Kind::Number(NumberType::Short), true),
        "byte" => (Kind::Number(NumberType::Byte), true),
        "double" => (Kind::Floating(FloatType::Double), true),
        "float" => (Kind::Floating(FloatType::Float), true),
        "half_float" => (Kind::Floating(FloatType::HalfFloat), true),
        "date" | "date_nanos" => {
            let resolution = if ty == "date" { Resolution::Milliseconds } else { Resolution::Nanoseconds };
            (Kind::Date { formatter: resolution.default_formatter(), locale: Locale::English, resolution }, true)
        }
        "boolean" => (Kind::Boolean, true),
        "ip" => (Kind::Ip, true),
        "binary" => (Kind::Binary, false),
        "integer_range" | "long_range" | "float_range" | "double_range" | "date_range" | "ip_range" => (Kind::Range, true),
        "match_only_text" => (Kind::MatchOnlyText, false),
        "geo_point" => (Kind::GeoPoint, true),
        "dense_vector" => (Kind::DenseVector, false),
        "sparse_vector" => (Kind::SparseVector, false),
        "rank_feature" => (Kind::RankFeature("rank_feature"), false),
        "rank_features" => (Kind::RankFeature("rank_features"), false),
        "object" | "nested" | "passthrough" => {
            return Err(EsException::illegal_argument(format!("Mapper for type [{ty}] must be a leaf field")))
        }
        _ if OTHER_FIELD_TYPES.contains(&ty) => {
            return Err(EsException::not_supported(format!("an [unmapped_type] of [{ty}] is not supported yet")))
        }
        _ => return Err(EsException::illegal_argument(format!("No mapper found for type [{ty}]"))),
    };
    Ok(Resolved { name: "__anonymous_".to_string(), type_name: ty.to_string(), kind, doc_values, stored: false })
}

/// Metadata fields a sort can name (MapperService's metadata mappers).
const METADATA_FIELDS: &[&str] = &[
    "_id", "_index", "_routing", "_source", "_seq_no", "_version", "_ignored", "_ignored_source", "_field_names",
    "_nested_path", "_data_stream_timestamp", "_doc_count", "_tier", "_tsid", "_ts_routing_hash", "_feature",
];

/// SortBuilder.buildSort for one index: each entry's SortField and format;
/// None when the request does not sort, or sorts by score alone
/// (descending), which is no sort.
/// `nested_scope`: the nested object a nested aggregation around the
/// sort scoped it to (NestedScope.getObjectMapper), which spares the
/// nested fields validateMissingNestedPath and is a nested sort's root.
pub fn build(
    specs: &[SortSpec],
    mapping: Option<&Mapping>,
    types: &crate::dsl::FieldMap,
    index: &str,
    uuid: &str,
    nested_scope: Option<&str>,
) -> Result<Option<ShardSort>, EsException> {
    if specs.is_empty() {
        return Ok(None);
    }
    let mut fields = Vec::with_capacity(specs.len());
    for spec in specs {
        fields.push(match spec {
            // ScoreSortBuilder.build: SORT_SCORE (relevance first), reversed when ascending
            SortSpec::Score(order) => SortField::score(*order == Order::Asc),
            SortSpec::Field(f) => {
                let runtime = match types.runtime.get(&f.field) {
                    Some(rt) if !matches!(f.field.as_str(), "_doc" | "_shard_doc") => Some(rt),
                    _ => None,
                };
                build_field(f, mapping, runtime, types, index, uuid, types.limits.allow_unmapped_fields, nested_scope)?
            }
            SortSpec::GeoDistance(g) => {
                build_geo_distance(g, mapping, types, index, uuid, types.limits.allow_unmapped_fields, nested_scope)?
            }
            SortSpec::Script(s) => build_script(s, types, index, uuid, nested_scope)?,
        });
    }
    if fields.len() == 1 && fields[0].ty == SortType::Score && !fields[0].reverse {
        return Ok(None);
    }
    Ok(Some(ShardSort { fields }))
}

/// FieldSortBuilder.build
/// `allow_unmapped`: index.query.parse.allow_unmapped_fields; when false
/// an unmapped field fails as SearchExecutionContext.getFieldType does,
/// unmapped_type or not.
#[allow(clippy::too_many_arguments)]
fn build_field(
    f: &FieldSort,
    mapping: Option<&Mapping>,
    runtime_type: Option<&std::sync::Arc<crate::runtime_fields::RuntimeFieldType>>,
    types: &crate::dsl::FieldMap,
    index: &str,
    uuid: &str,
    allow_unmapped: bool,
    nested_scope: Option<&str>,
) -> Result<SortField, EsException> {
    let reverse = f.order == Order::Desc;
    let base = |name: Option<String>, ty: SortType, source: Source| SortField {
        name,
        ty,
        reverse,
        missing_last: false,
        source,
        format: ValueFormat::Raw,
        shortcut: Shortcut::None,
        nested: None,
    };
    match f.field.as_str() {
        "_doc" => return Ok(base(None, SortType::Doc, Source::Doc)),
        "_shard_doc" => return Ok(base(Some("_shard_doc".into()), SortType::Long, Source::ShardDoc)),
        _ => {}
    }
    // a runtime field (it shadows a mapped field of its name): its
    // ScriptFieldData, the doc values of its type
    if let Some(rt) = runtime_type {
        if f.nested.is_some() {
            return Err(EsException::not_supported(format!(
                "the [nested] option of the sort on the runtime field [{}] is not supported yet",
                f.field
            )));
        }
        return build_runtime(f, rt, types, index, uuid);
    }
    let Some(mapping) = mapping else {
        return Err(EsException::not_supported(format!(
            "sorting read-only index [{index}] by field [{}] is not supported yet",
            f.field
        )));
    };
    build_mapped(f, mapping, types, index, uuid, allow_unmapped, nested_scope)
}

/// FieldSortBuilder.build on a runtime field: AbstractScriptFieldType's
/// fielddataBuilder, its type's ScriptFieldData (a keyword's and an ip's
/// sort as bytes, a long's, double's, date's and boolean's as numbers),
/// over the field's script.
fn build_runtime(
    f: &FieldSort,
    rt: &std::sync::Arc<crate::runtime_fields::RuntimeFieldType>,
    types: &crate::dsl::FieldMap,
    index: &str,
    uuid: &str,
) -> Result<SortField, EsException> {
    use es_data::mapping::runtime::RuntimeType;
    let kind = match rt.ty {
        RuntimeType::Keyword => Kind::Keyword,
        RuntimeType::Ip => Kind::Ip,
        RuntimeType::Long => Kind::Number(NumberType::Long),
        RuntimeType::Double => Kind::Floating(FloatType::Double),
        RuntimeType::Date => {
            Kind::Date { formatter: rt.formatter, locale: rt.formatter.locale(), resolution: Resolution::Milliseconds }
        }
        RuntimeType::Boolean => Kind::Boolean,
        RuntimeType::GeoPoint => Kind::GeoPoint,
        // LookupRuntimeFieldType: MappedFieldType.fielddataBuilder
        RuntimeType::Lookup | RuntimeType::Composite => {
            return Err(EsException::illegal_argument(crate::lookup_fields::no_fielddata(&f.field)))
        }
    };
    let compiled = crate::runtime_fields::Compiled::new(rt.clone(), types).map_err(crate::action::dsl_exception)?;
    let resolved = Resolved { name: f.field.clone(), type_name: rt.ty.name().to_string(), kind, doc_values: true, stored: true };
    build_resolved(f, resolved, None, Some(std::sync::Arc::new(compiled)), index, uuid)
}

/// FieldSortBuilder.build on a mapped field (or an unmapped one).
fn build_mapped(
    f: &FieldSort,
    mapping: &Mapping,
    types: &crate::dsl::FieldMap,
    index: &str,
    uuid: &str,
    allow_unmapped: bool,
    nested_scope: Option<&str>,
) -> Result<SortField, EsException> {
    let shard_exception = |reason: String| EsException::new("query_shard_exception", reason, 400).with_index(index, uuid);

    // context.getFieldType, else resolveUnmappedType (_tsid and
    // _ts_routing_hash are field types of time_series indices only)
    // (a field alias of a metadata field reaches that field)
    let alias_paths = mapping.field_type_alias_paths();
    let meta = alias_paths.get(&f.field).filter(|t| mapping.is_metadata_mapper(t)).map_or(f.field.as_str(), String::as_str);
    let time_series_field = meta == es_data::document::TSID_FIELD || meta == es_data::document::TS_ROUTING_HASH_FIELD;
    // a key of a flattened field (FieldTypeLookup.getDynamicField)
    let mut flattened_key: Option<String> = None;
    let metadata = METADATA_FIELDS.contains(&meta) && (mapping.time_series.is_some() || !time_series_field);
    let size = f.field == es_data::mapping::size::NAME && mapping.is_metadata_mapper(&f.field);
    let mapped = mapping.lookup(&f.field).is_some() || alias_paths.contains_key(&f.field);
    // FieldSortBuilder.nested: nothing for a field without a type; without
    // a nested sort, validateMissingNestedPath outside a nested scope
    let has_type = metadata || size || mapped || mapping.flattened_child(&f.field).is_some();
    let nested = match &f.nested {
        _ if !has_type => None,
        None => {
            if let Some(parent) = (mapped && nested_scope.is_none()).then(|| mapping.nested_parent(&f.field)).flatten() {
                let in_root = mapping.nested_object(parent).and_then(|o| o.nested).is_some_and(|n| n.include_in_root);
                if !in_root {
                    return Err(shard_exception(format!(
                        "it is mandatory to set the [nested] context on the nested sort field: [{}].",
                        f.field
                    )));
                }
            }
            None
        }
        Some(ns) => {
            check_nested_max_children(ns, &shard_exception)?;
            resolve_nested(ns, types, nested_scope, &shard_exception)?
        }
    };
    let resolved = if metadata {
        match meta {
            // TsidExtractingIdFieldMapper's field type in a time_series
            // index, else IdFieldMapper's (indices.id_field_data.enabled);
            // SliceIdFieldMapper's in a slice-enabled one
            "_id" if mapping.slice_enabled => {
                return Err(EsException::illegal_argument("Fielddata is not supported on [_id] field in slice-enabled indices."))
            }
            "_id" if mapping.time_series.is_some() => {
                return Err(EsException::illegal_argument("Fielddata is not supported on [_id] field in [time_series] indices"))
            }
            "_id" if mapping.columnar_id() => {
                Resolved { name: meta.to_string(), type_name: "_id".into(), kind: Kind::Id, doc_values: true, stored: true }
            }
            "_id" => {
                return Err(EsException::illegal_argument(
                    "Fielddata access on the _id field is disallowed, you can re-enable it by updating the dynamic cluster setting: indices.id_field_data.enabled",
                ))
            }
            // SeqNoFieldMapper.UNSEARCHABLE: UnsearchableFieldType.fielddataBuilder
            "_seq_no" if mapping.seq_no_disabled => {
                return Err(EsException::illegal_argument(
                    "Cannot query field [_seq_no]: _seq_no cannot be queried when [index.disable_sequence_numbers] is [true]",
                ))
            }
            "_seq_no" => Resolved { name: meta.to_string(), type_name: "_seq_no".into(), kind: Kind::SeqNo, doc_values: true, stored: true },
            "_index" => Resolved { name: meta.to_string(), type_name: "_index".into(), kind: Kind::Index, doc_values: true, stored: true },
            "_tsid" => Resolved { name: meta.to_string(), type_name: "_tsid".into(), kind: Kind::Tsid, doc_values: true, stored: true },
            "_ts_routing_hash" => Resolved {
                name: meta.to_string(),
                type_name: "_ts_routing_hash".into(),
                kind: Kind::RoutingHash,
                doc_values: true,
                stored: true,
            },
            // IgnoredFieldType.fielddataBuilder: the sorted set doc values of
            // an index created since 8.15 (every index this node creates)
            "_ignored" => Resolved { name: meta.to_string(), type_name: "_ignored".into(), kind: Kind::Keyword, doc_values: true, stored: true },
            other => return Err(EsException::not_supported(format!("sorting on the metadata field [{other}] is not supported yet"))),
        }
    } else if size {
        // SizeFieldType (mapper-size): an integer with doc values
        Resolved {
            name: f.field.clone(),
            type_name: "integer".into(),
            kind: Kind::Number(es_data::mapping::NumberType::Integer),
            doc_values: true,
            stored: true,
        }
    } else {
        // an alias (field alias, pass-through alias) sorts on its field
        let aliases = mapping.field_type_aliases();
        match mapping.lookup(&f.field).or_else(|| aliases.get(&f.field).copied()) {
            // KeyedFlattenedFieldType: named <root>._keyed
            None if mapping.flattened_child(&f.field).is_some() => {
                let (root, key) = mapping.flattened_child(&f.field).expect("a key");
                flattened_key = Some(key.to_string());
                Resolved {
                    name: format!("{}{}", root.full_path, crate::flattened_query::KEYED_FIELD_SUFFIX),
                    type_name: "flattened".into(),
                    kind: Kind::Keyword,
                    doc_values: root.doc_values,
                    stored: true,
                }
            }
            Some(fm) => Resolved {
                name: fm.full_path.clone(),
                type_name: fm.kind.field_type_name().to_string(),
                kind: Kind::of(&fm.kind, fm),
                doc_values: fm.doc_values,
                stored: true,
            },
            None if !allow_unmapped => return Err(shard_exception(crate::dsl::no_field_mapping(&f.field))),
            None => match &f.unmapped_type {
                None => return Err(shard_exception(format!("No mapping found for [{}] in order to sort on", f.field))),
                Some(ty) => anonymous(ty)?,
            },
        }
    };
    let mut sort_field = build_resolved(f, resolved, Some((mapping, flattened_key)), None, index, uuid)?;
    sort_field.nested = nested.map(Box::new);
    Ok(sort_field)
}

/// FieldSortBuilder.validateMaxChildrenExistOnlyInTopLevelNestedSort
fn check_nested_max_children(nested: &NestedSort, shard_exception: &dyn Fn(String) -> EsException) -> Result<(), EsException> {
    let mut child = nested.nested.as_deref();
    while let Some(c) = child {
        if c.max_children != i32::MAX {
            return Err(shard_exception("max_children is only supported on top level of nested sort".into()));
        }
        child = c.nested.as_deref();
    }
    Ok(())
}

/// SortBuilder.resolveNested: the root documents are the nested scope's
/// (the non-nested documents outside one); the inner query is
/// resolveNestedQuery's. None without a path.
fn resolve_nested(
    nested: &NestedSort,
    types: &crate::dsl::FieldMap,
    nested_scope: Option<&str>,
    shard_exception: &dyn Fn(String) -> EsException,
) -> Result<Option<NestedPlan>, EsException> {
    let mut scope: Vec<String> = nested_scope.map(str::to_string).into_iter().collect();
    let Some(inner) = resolve_nested_query(nested, types, &mut scope, None, shard_exception)? else {
        return Ok(None);
    };
    let root = match nested_scope {
        None => crate::nested_helper::non_nested_filter(),
        Some(path) => crate::nested_helper::nested_type_filter(path),
    };
    Ok(Some(NestedPlan { root, inner, max_children: nested.max_children }))
}

/// SortBuilder.resolveNestedQuery: a level's nested documents (its filter
/// alone at the top level, a back-compat quirk: no nested type filter),
/// below the top joined to the level above's, then the next level's.
/// `scope`: the nested scope (NestedScope), innermost last.
fn resolve_nested_query(
    nested: &NestedSort,
    types: &crate::dsl::FieldMap,
    scope: &mut Vec<String>,
    parent_query: Option<Query>,
    shard_exception: &dyn Fn(String) -> EsException,
) -> Result<Option<Query>, EsException> {
    use crate::nested_helper::{filtered, nested_type_filter};
    let Some(path) = &nested.path else {
        return Ok(None);
    };
    if !types.nested.contains_key(path) {
        return Err(shard_exception(format!("[nested] failed to find nested object under path [{path}]")));
    }
    let parent_mapper = scope.last().cloned();
    let top = parent_query.is_none();
    scope.push(path.clone());
    let built = match &nested.filter {
        Some(filter) => crate::dsl::parse_query_scoped(filter, &crate::dsl::FieldTypes::Mapping(types), scope)
            .map_err(crate::action::dsl_exception)
            .map(|q| if top { q } else { filtered(nested_type_filter(path), q) }),
        None => Ok(nested_type_filter(path)),
    };
    scope.pop();
    let mut child = built?;
    // the filters of the level above
    if let (Some(parent), Some(parent_mapper)) = (parent_query, parent_mapper) {
        child = filtered(
            child,
            Query::ToChildBlockJoin { parent: Box::new(parent), parents: Box::new(nested_type_filter(&parent_mapper)) },
        );
    }
    match &nested.nested {
        Some(next) => {
            scope.push(path.clone());
            let out = resolve_nested_query(next, types, scope, Some(child), shard_exception);
            scope.pop();
            out
        }
        None => Ok(Some(child)),
    }
}

/// The comparator source and format of a sort on a resolved field type
/// (fieldData.sortField and docValueFormat); `mapping`: a mapped field's
/// mapping, with the key of a flattened field's sort.
fn build_resolved(
    f: &FieldSort,
    resolved: Resolved,
    mapping: Option<(&Mapping, Option<String>)>,
    runtime: Option<std::sync::Arc<crate::runtime_fields::Compiled>>,
    index: &str,
    uuid: &str,
) -> Result<SortField, EsException> {
    let reverse = f.order == Order::Desc;
    let shard_exception = |reason: String| EsException::new("query_shard_exception", reason, 400).with_index(index, uuid);
    let (mapping, flattened_key) = match mapping {
        Some((m, key)) => (Some(m), key),
        None => (None, None),
    };
    let name = resolved.name.clone();

    // getForField(fieldType, SEARCH): the fielddata builder
    check_fielddata(&resolved, index)?;
    let numeric = resolved.kind.is_numeric();
    if !numeric && matches!(f.mode, Some(Mode::Sum | Mode::Avg | Mode::Median)) {
        return Err(shard_exception("we only support AVG, MEDIAN and SUM on number based fields".into()));
    }
    if f.numeric_type.is_some() && !numeric {
        return Err(shard_exception(format!(
            "[numeric_type] option cannot be set on a non-numeric field, got {}",
            resolved.type_name
        )));
    }
    // localSortMode
    let mode = f.mode.unwrap_or(if reverse { Mode::Max } else { Mode::Min });
    // isNanosecond: the sort's target numeric type is DATE_NANOSECONDS
    let nanosecond = match f.numeric_type.as_deref() {
        Some(t) => t == "date_nanos",
        None => matches!(resolved.kind, Kind::Date { resolution: Resolution::Nanoseconds, .. }),
    };
    let field = resolved.stored.then(|| name.clone());

    // fieldData.sortField: the comparator source
    let (ty, source) = match &resolved.kind {
        Kind::Binary => return Err(EsException::illegal_argument("can't sort on binary field")),
        Kind::Range => return Err(EsException::illegal_argument(format!("Sorting by range field [{name}] is not supported"))),
        Kind::GeoPoint => {
            return Err(EsException::illegal_argument(
                "can't sort on geo_point or point field without using specific sorting feature, like geo_distance",
            ))
        }
        Kind::DenseVector => {
            return Err(EsException::illegal_argument(format!("Field [{name}] of type [dense_vector] doesn't support sort")))
        }
        Kind::Text { fielddata: false } if !resolved.doc_values => unreachable!("refused above"),
        Kind::MatchOnlyText | Kind::NoFielddata(_) | Kind::SearchAsYouType | Kind::SparseVector | Kind::RankFeature(_) => {
            unreachable!("refused above")
        }
        Kind::Keyword | Kind::Ip | Kind::Index | Kind::Tsid | Kind::RoutingHash | Kind::Id | Kind::Text { .. } => {
            let missing = match &f.missing {
                Some(m) if !m.is_first() && !matches!(m, MissingParam::Text(s) if s == "_last") => Some(missing_text(m).into_bytes()),
                _ => None,
            };
            let constant = matches!(resolved.kind, Kind::Index).then(|| index.as_bytes().to_vec());
            // BytesRefFieldComparatorSource over the field data, with the
            // text field's frequency filter
            let uninvert = (matches!(resolved.kind, Kind::Text { .. }) && !resolved.doc_values).then(|| {
                match mapping.and_then(|m| m.lookup(&name)).and_then(|fm| fm.echo.fielddata_frequency_filter) {
                    Some((min, max, min_segment_size)) => FrequencyFilter { min, max, min_segment_size },
                    None => FrequencyFilter::default(),
                }
            });
            let split = match resolved.kind {
                // ColumnarIdFieldType: BinaryIndexFieldData, each value the
                // decoded id (WrappingIdFieldData)
                Kind::Id => Some(crate::dsl::columnar_id_split()),
                // TextFieldType.fieldDataFromDocValues: its binary doc values
                Kind::Text { .. } if resolved.doc_values => mapping.and_then(|m| m.lookup(&name)).map(|fm| match fm.columnar_text() {
                    true => crate::dsl::columnar_split(false),
                    false => crate::dsl::separate_count_split(),
                }),
                _ => mapping.and_then(|m| m.lookup(&name)).and_then(|fm| {
                    fm.columnar_string().map(crate::dsl::columnar_split).or_else(|| fm.binary_ip().map(|_| crate::dsl::ip_split()))
                }),
            };
            let flattened = mapping.and_then(|mapping| {
                match mapping.flattened_child(&f.field) {
                    Some((root, _)) if flattened_key.is_some() => Some(root),
                    _ => mapping.lookup(&name).filter(|fm| matches!(fm.kind, LeafKind::Flattened(_))),
                }
                .and_then(|root| Some((root.full_path.clone(), mapping.flattened_layout(root)?)))
            });
            (
                SortType::String,
                Source::Terms {
                    field,
                    max: mode == Mode::Max,
                    missing,
                    constant,
                    key: flattened_key.clone(),
                    uninvert,
                    split,
                    flattened,
                    runtime: runtime.clone(),
                },
            )
        }
        Kind::Number(_) | Kind::Floating(_) | Kind::Scaled(_) | Kind::Date { .. } | Kind::Boolean | Kind::SeqNo => {
            let data = match &resolved.kind {
                Kind::Scaled(factor) => NumData::Scaled((1.0 / factor).to_bits()),
                Kind::Floating(FloatType::Double) => NumData::Double,
                Kind::Floating(FloatType::Float) => NumData::Float,
                Kind::Floating(FloatType::HalfFloat) => NumData::HalfFloat,
                _ => NumData::Long,
            };
            let ty = match f.numeric_type.as_deref() {
                Some("long" | "date" | "date_nanos") => SortType::Long,
                Some("double") => SortType::Double,
                Some(other) => unreachable!("numeric_type [{other}] is refused at parse time"),
                None => match &resolved.kind {
                    Kind::Number(NumberType::Long) | Kind::Date { .. } | Kind::Boolean | Kind::SeqNo => SortType::Long,
                    Kind::Number(_) => SortType::Int,
                    // ScaledFloatIndexFieldData: NumericType.DOUBLE
                    Kind::Floating(FloatType::Double) | Kind::Scaled(_) => SortType::Double,
                    _ => SortType::Float,
                },
            };
            // SortedNumericIndexFieldData.dateComparatorSource and
            // dateNanosComparatorSource convert a date field's values
            // between the resolutions
            let field_resolution = match &resolved.kind {
                Kind::Date { resolution, .. } => Some(*resolution),
                _ => None,
            };
            let convert = match (field_resolution, f.numeric_type.as_deref()) {
                (Some(Resolution::Nanoseconds), Some("date" | "double")) => Convert::NanosToMillis,
                (Some(Resolution::Milliseconds), Some("date_nanos")) => Convert::MillisToNanos,
                _ => Convert::None,
            };
            let mut missing = missing_object(f.missing.as_ref(), reverse, ty);
            // LongValuesComparatorSource.missingObject: a DATE_NANOSECONDS
            // sort keeps missing values in the nanosecond range
            if nanosecond && (f.missing.as_ref().is_some_and(MissingParam::is_first) || sort_missing_last(f.missing.as_ref())) {
                let min = f.missing.as_ref().is_some_and(MissingParam::is_first) ^ reverse;
                missing = Ok(SortValue::Long(if min { 0 } else { i64::MAX }));
            }
            (ty, Source::Numeric { field, data, convert, mode, missing, runtime: runtime.clone() })
        }
    };

    // fieldType.docValueFormat(format), then enableFormatSortValues
    let no_custom_format = || {
        EsException::illegal_argument(format!("Field [{name}] of type [{}] does not support custom formats", resolved.type_name))
    };
    // (DateFieldType.docValueFormat is in milliseconds, whatever the
    // field's resolution)
    let format = match (&resolved.kind, f.format.as_deref()) {
        (Kind::Date { formatter, .. }, None) => {
            ValueFormat::Date { field: formatter, custom: None, resolution: Resolution::Milliseconds }
        }
        (Kind::Date { formatter, locale, .. }, Some(custom)) => {
            let custom = custom_date_formatter(custom, *locale).map_err(|e| match e {
                BuildError::Invalid(m) => EsException::illegal_argument(m),
                BuildError::NotSupported(m) => EsException::not_supported(m),
            })?;
            ValueFormat::Date { field: formatter, custom: Some(custom), resolution: Resolution::Milliseconds }
        }
        (Kind::Number(_) | Kind::Floating(_) | Kind::Scaled(_), Some(_)) => {
            // DocValueFormat.Decimal is not a date_time formatter
            return Err(EsException::illegal_argument("require a date_time formatter; got [decimal]"));
        }
        // TimeSeriesIdFieldType.docValueFormat refuses a format;
        // TimeSeriesRoutingHashFieldType's ignores it, and a format turns
        // on formatSortValues, which wants a DateTime
        (Kind::Tsid, Some(_)) => {
            return Err(EsException::illegal_argument("Field [_tsid] of type [_tsid] doesn't support formats."))
        }
        (Kind::RoutingHash, Some(_)) => {
            return Err(EsException::illegal_argument("require a date_time formatter; got [_ts_routing_hash]"))
        }
        (_, Some(_)) => return Err(no_custom_format()),
        (Kind::Tsid, None) => ValueFormat::Tsid,
        (Kind::RoutingHash, None) => ValueFormat::RoutingHash,
        (Kind::Boolean, None) => ValueFormat::Boolean,
        (Kind::Ip, None) => ValueFormat::Ip,
        (_, None) => ValueFormat::Raw,
    };
    // DocValueFormat.withNanosecondResolution
    let format = match format {
        ValueFormat::Date { field, custom, .. } if nanosecond => {
            ValueFormat::Date { field, custom, resolution: Resolution::Nanoseconds }
        }
        _ if nanosecond => {
            return Err(EsException::illegal_argument(
                "trying to convert a known date time formatter to a nanosecond one, wrong field used?",
            ))
        }
        other => other,
    };

    let shortcut = match (&resolved.kind, &source) {
        (_, Source::Numeric { runtime: Some(_), .. } | Source::Terms { runtime: Some(_), .. }) => Shortcut::None,
        (Kind::Keyword, Source::Terms { constant: None, key: None, flattened: None, .. }) => Shortcut::Keyword,
        (Kind::Number(NumberType::Long), _) => Shortcut::Long,
        (Kind::Number(_), _) => Shortcut::Int,
        (Kind::Floating(FloatType::Double), _) => Shortcut::Double,
        (Kind::Floating(FloatType::Float), _) => Shortcut::Float,
        (Kind::Date { .. }, _) => Shortcut::Date,
        _ => Shortcut::None,
    };
    Ok(SortField {
        name: Some(name),
        ty,
        reverse,
        missing_last: sort_missing_last(f.missing.as_ref()) ^ reverse,
        source,
        format,
        shortcut,
        nested: None,
    })
}

/// getForField(fieldType, SEARCH): the fielddata builder's refusals.
fn check_fielddata(resolved: &Resolved, index: &str) -> Result<(), EsException> {
    let name = &resolved.name;
    let no_doc_values = || {
        EsException::illegal_argument(format!(
            "Can't load fielddata on [{name}] because fielddata is unsupported on fields of type [{}]. Use doc values instead.",
            resolved.type_name
        ))
    };
    match &resolved.kind {
        // TextFieldType.fielddataBuilder: its doc values first
        Kind::Text { .. } if resolved.doc_values => {}
        Kind::Text { fielddata: false } => {
            return Err(EsException::illegal_argument(format!(
                "Fielddata is disabled on [{name}] in [{index}]. Text fields are not optimised for operations that require per-document field data like aggregations and sorting, so these operations are disabled by default. Please use a keyword field instead. Alternatively, set fielddata=true on [{name}] in order to load field data by uninverting the inverted index. Note that this can use significant memory."
            )))
        }
        // TextFieldType.fielddataBuilder: PagedBytesIndexFieldData
        Kind::Text { fielddata: true } => {}
        // MatchOnlyTextFieldType.fielddataBuilder
        Kind::MatchOnlyText => return Err(EsException::illegal_argument("match_only_text fields do not support sorting and aggregations")),
        Kind::NoFielddata(ty) => {
            return Err(EsException::illegal_argument(format!("Fielddata is not supported on field [{name}] of type [{ty}]")))
        }
        Kind::SearchAsYouType => {
            return Err(EsException::illegal_argument(format!(
                "Fielddata is not supported on field [{name}] of type [search_as_you_type]"
            )))
        }
        Kind::SparseVector => {
            return Err(EsException::illegal_argument("[sparse_vector] fields do not support sorting, scripting or aggregating"))
        }
        // RankFeatureFieldType / RankFeaturesFieldType.fielddataBuilder
        Kind::RankFeature(ty) => {
            return Err(EsException::illegal_argument(format!("[{ty}] fields do not support sorting, scripting or aggregating")))
        }
        Kind::DenseVector | Kind::Index | Kind::SeqNo => {}
        _ if !resolved.doc_values => return Err(no_doc_values()),
        _ => {}
    }
    Ok(())
}

/// GeoDistanceSortBuilder.build: the points (validated, or coerced), the
/// field's geo point field data, then the nested check. A single point's
/// ascending MIN sort in meters is LatLonDocValuesField.newDistanceSort,
/// which sorts by the same distances.
/// ScriptSortBuilder.build: the script compiled in its type's context, a
/// `_script` SortField of doubles (DoubleValuesComparatorSource) or of
/// strings (BytesRefFieldComparatorSource), its values formatted RAW. A
/// version script's values are bytes too, those it does not give as
/// bytes encoded by the version field type's format; a doc without one
/// sorts last (the comparator source's null missing value).
fn build_script(
    s: &ScriptSort,
    types: &crate::dsl::FieldMap,
    index: &str,
    uuid: &str,
    nested_scope: Option<&str>,
) -> Result<SortField, EsException> {
    use crate::script_score::ScriptContext;
    let shard_exception = |reason: String| EsException::new("query_shard_exception", reason, 400).with_index(index, uuid);
    // fieldComparatorSource: the nested context first
    let nested = match &s.nested {
        Some(ns) => {
            check_nested_max_children(ns, &shard_exception)?;
            resolve_nested(ns, types, nested_scope, &shard_exception)?
        }
        None => None,
    };
    let context = match s.ty {
        ScriptSortType::Number => ScriptContext::NumberSort,
        ScriptSortType::String => ScriptContext::StringSort,
        ScriptSortType::Version => ScriptContext::BytesRefSort,
    };
    let script = crate::script_score::compile_for(context, "_script", &s.script, types, |e| crate::dsl::DslError {
        exception: Some(Box::new(e)),
        ..crate::dsl::err("script_exception", "compile error")
    })
    .map_err(crate::action::dsl_exception)?;
    Ok(SortField {
        name: Some("_script".to_string()),
        ty: if s.ty == ScriptSortType::Number { SortType::Double } else { SortType::String },
        reverse: s.order == Order::Desc,
        // BytesRefFieldComparatorSource with no missing value: last
        // (a root without children, the only document without a value)
        missing_last: s.ty != ScriptSortType::Number && s.order != Order::Desc,
        source: Source::Script {
            script: std::sync::Arc::new(script),
            ty: s.ty,
            scores: false,
            mode: s.mode.unwrap_or(if s.order == Order::Desc { Mode::Max } else { Mode::Min }),
        },
        format: ValueFormat::Raw,
        shortcut: Shortcut::None,
        nested: nested.map(Box::new),
    })
}

#[allow(clippy::too_many_arguments)]
fn build_geo_distance(
    g: &GeoDistanceSort,
    mapping: Option<&Mapping>,
    types: &crate::dsl::FieldMap,
    index: &str,
    uuid: &str,
    allow_unmapped: bool,
    nested_scope: Option<&str>,
) -> Result<SortField, EsException> {
    let reverse = g.order == Order::Desc;
    // localPoints
    let mut points = g.points.clone();
    if !matches!(g.validation, Some(GeoValidation::IgnoreMalformed | GeoValidation::Coerce)) {
        for p in &points {
            for (valid, axis, value) in [
                (p.lat.is_finite() && (-90.0..=90.0).contains(&p.lat), "latitude", p.lat),
                (p.lon.is_finite() && (-180.0..=180.0).contains(&p.lon), "longitude", p.lon),
            ] {
                if !valid {
                    return Err(EsException::new(
                        "parse_exception",
                        format!(
                            "illegal {axis} value [{}] for [GeoDistanceSort] for field [{}].",
                            es_data::java_fmt::java_double(value),
                            g.field
                        ),
                        400,
                    ));
                }
            }
        }
    }
    if g.validation == Some(GeoValidation::Coerce) {
        for p in &mut points {
            *p = es_data::geo::normalize_point_with(*p, true, true);
        }
    }
    // localSortMode
    let mode = g.mode.unwrap_or(if reverse { Mode::Max } else { Mode::Min });
    // fieldData: a runtime field's ScriptFieldData (a geo_point's is an
    // IndexGeoPointFieldData, never LatLonPointIndexFieldData: the
    // distances as doubles)
    if let Some(rt) = types.runtime.get(&g.field) {
        if g.nested.is_some() {
            return Err(EsException::not_supported(format!(
                "the [nested] option of a [_geo_distance] sort on the runtime field [{}] is not supported yet",
                g.field
            )));
        }
        if rt.ty != es_data::mapping::runtime::RuntimeType::GeoPoint {
            return Err(EsException::illegal_argument(format!(
                "unable to apply geo distance sort to field [{}] of type [{}]",
                g.field,
                rt.ty.name()
            )));
        }
        let compiled = crate::runtime_fields::Compiled::new(rt.clone(), types).map_err(crate::action::dsl_exception)?;
        return Ok(SortField {
            name: Some(g.field.clone()),
            ty: SortType::Double,
            reverse,
            missing_last: false,
            source: Source::GeoDistance {
                field: Some(g.field.clone()),
                points,
                plane: g.plane,
                unit: g.unit,
                mode,
                runtime: Some(std::sync::Arc::new(compiled)),
            },
            format: ValueFormat::Raw,
            shortcut: Shortcut::None,
            nested: None,
        });
    }
    let Some(mapping) = mapping else {
        return Err(EsException::not_supported(format!(
            "sorting read-only index [{index}] by the distance to field [{}] is not supported yet",
            g.field
        )));
    };
    if METADATA_FIELDS.contains(&g.field.as_str()) {
        return Err(EsException::not_supported(format!(
            "a [_geo_distance] sort on the metadata field [{}] is not supported yet",
            g.field
        )));
    }
    let unable = |type_name: &str| {
        EsException::illegal_argument(format!(
            "unable to apply geo distance sort to field [{}] of type [{type_name}]",
            g.field
        ))
    };
    let aliases = mapping.field_type_aliases();
    let data_field = match mapping.lookup(&g.field).or_else(|| aliases.get(&g.field).copied()) {
        Some(fm) => {
            let resolved = Resolved {
                name: fm.full_path.clone(),
                type_name: fm.kind.field_type_name().to_string(),
                kind: Kind::of(&fm.kind, fm),
                doc_values: fm.doc_values,
                stored: true,
            };
            check_fielddata(&resolved, index)?;
            if !matches!(resolved.kind, Kind::GeoPoint) {
                return Err(unable(&resolved.type_name));
            }
            Some(fm.full_path.clone())
        }
        // KeyedFlattenedFieldType: keyed field data
        None if mapping.flattened_child(&g.field).is_some() => {
            let (root, _) = mapping.flattened_child(&g.field).expect("a key");
            check_fielddata(
                &Resolved {
                    name: format!("{}{}", root.full_path, crate::flattened_query::KEYED_FIELD_SUFFIX),
                    type_name: "flattened".into(),
                    kind: Kind::Keyword,
                    doc_values: root.doc_values,
                    stored: true,
                },
                index,
            )?;
            return Err(unable("flattened"));
        }
        // SearchExecutionContext.getFieldType with
        // index.query.parse.allow_unmapped_fields false
        None if !allow_unmapped => {
            return Err(EsException::new("query_shard_exception", crate::dsl::no_field_mapping(&g.field), 400).with_index(index, uuid))
        }
        // an unmapped field's LatLonPointIndexFieldData: no values
        None if g.ignore_unmapped => None,
        None => {
            return Err(EsException::illegal_argument(format!(
                "failed to find mapper for [{}] for geo distance based sort",
                g.field
            )))
        }
    };
    // nested: without a nested sort, validateMissingNestedPath outside a
    // nested scope (an unmapped field's too: it resolves its nested sort)
    let shard_exception = |reason: String| EsException::new("query_shard_exception", reason, 400).with_index(index, uuid);
    let nested = match &g.nested {
        None => {
            if let Some(parent) = mapping.lookup(&g.field).and(mapping.nested_parent(&g.field)).filter(|_| nested_scope.is_none()) {
                let in_root = mapping.nested_object(parent).and_then(|o| o.nested).is_some_and(|n| n.include_in_root);
                if !in_root {
                    return Err(shard_exception(format!(
                        "it is mandatory to set the [nested] context on the nested sort field: [{}].",
                        g.field
                    )));
                }
            }
            None
        }
        Some(ns) => {
            check_nested_max_children(ns, &shard_exception)?;
            resolve_nested(ns, types, nested_scope, &shard_exception)?
        }
    };
    let single =
        nested.is_none() && mode == Mode::Min && g.unit == es_data::geo::DistanceUnit::METERS.0 && !reverse && points.len() == 1;
    if single {
        // the LatLonPointSortField constructor checks the point (Lucene's
        // GeoUtils, whatever the validation method)
        core_codec_lucene::geo_encoding::check_latitude(points[0].lat).map_err(EsException::illegal_argument)?;
        core_codec_lucene::geo_encoding::check_longitude(points[0].lon).map_err(EsException::illegal_argument)?;
    }
    Ok(SortField {
        name: Some(g.field.clone()),
        ty: if single { SortType::Custom } else { SortType::Double },
        reverse,
        missing_last: false,
        source: Source::GeoDistance {
            // LatLonPointSortField reads the doc values of the field as the
            // request names it
            field: if single { data_field.map(|_| g.field.clone()) } else { data_field },
            points,
            // LatLonPointSortField: the haversine distance, whatever the
            // distance type
            plane: g.plane && !single,
            unit: g.unit,
            mode,
            runtime: None,
        },
        format: ValueFormat::Raw,
        shortcut: Shortcut::None,
        nested: nested.map(Box::new),
    })
}

/// The missing value's toString (BytesRef of a custom term).
fn missing_text(m: &MissingParam) -> String {
    match m {
        MissingParam::Text(s) => s.clone(),
        MissingParam::Num { raw, is_int } => JavaNumber::of(raw, *is_int).java_string(),
        MissingParam::Bool(b) => b.to_string(),
    }
}

/// XFieldComparatorSource.missingObject for a numeric reduced type.
fn missing_object(missing: Option<&MissingParam>, reversed: bool, ty: SortType) -> Result<SortValue, EsException> {
    let first = missing.is_some_and(MissingParam::is_first);
    if first || sort_missing_last(missing) {
        let min = first ^ reversed;
        return Ok(match ty {
            SortType::Int => SortValue::Int(if min { i32::MIN } else { i32::MAX }),
            SortType::Long => SortValue::Long(if min { i64::MIN } else { i64::MAX }),
            SortType::Float => SortValue::Float(if min { f32::NEG_INFINITY } else { f32::INFINITY }),
            SortType::Double => SortValue::Double(if min { f64::NEG_INFINITY } else { f64::INFINITY }),
            _ => unreachable!("a numeric type"),
        });
    }
    let m = missing.expect("a custom value");
    let number = match m {
        MissingParam::Num { raw, is_int } => Some(JavaNumber::of(raw, *is_int)),
        _ => None,
    };
    let text = missing_text(m);
    Ok(match ty {
        SortType::Int => SortValue::Int(match &number {
            Some(n) => n.int_value(),
            None => java_parse_int(&text)?,
        }),
        SortType::Long => SortValue::Long(match &number {
            Some(n) => n.long_value(),
            None => java_parse_long(&text)?,
        }),
        SortType::Float => SortValue::Float(match &number {
            Some(n) => n.float_value(),
            None => java_parse_float(&text)?,
        }),
        SortType::Double => SortValue::Double(match &number {
            Some(n) => n.double_value(),
            None => java_parse_double(&text)?,
        }),
        _ => unreachable!("a numeric type"),
    })
}

// ---------------------------------------------------------------------------
// Comparing values
// ---------------------------------------------------------------------------

/// Float.compare: -0.0 before 0.0, NaN after everything and equal to itself.
fn java_float_cmp(a: f32, b: f32) -> Ordering {
    if a < b {
        return Ordering::Less;
    }
    if a > b {
        return Ordering::Greater;
    }
    let bits = |f: f32| if f.is_nan() { 0x7fc0_0000_i32 } else { f.to_bits() as i32 };
    bits(a).cmp(&bits(b))
}

/// Double.compare
fn java_double_cmp(a: f64, b: f64) -> Ordering {
    if a < b {
        return Ordering::Less;
    }
    if a > b {
        return Ordering::Greater;
    }
    let bits = |f: f64| if f.is_nan() { 0x7ff8_0000_0000_0000_i64 } else { f.to_bits() as i64 };
    bits(a).cmp(&bits(b))
}

/// FieldComparator.compareValues of a field's comparator.
fn compare_values(ty: SortType, missing_last: bool, a: &SortValue, b: &SortValue) -> Ordering {
    match (a, b) {
        (SortValue::Int(x), SortValue::Int(y)) => x.cmp(y),
        (SortValue::Long(x), SortValue::Long(y)) => x.cmp(y),
        // RelevanceComparator: the higher score first
        (SortValue::Float(x), SortValue::Float(y)) if ty == SortType::Score => java_float_cmp(*y, *x),
        (SortValue::Float(x), SortValue::Float(y)) => java_float_cmp(*x, *y),
        (SortValue::Double(x), SortValue::Double(y)) => java_double_cmp(*x, *y),
        // TermOrdValComparator / TermValComparator: missingSortCmp for null
        (SortValue::Bytes(x), SortValue::Bytes(y)) => match (x, y) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => {
                if missing_last {
                    Ordering::Greater
                } else {
                    Ordering::Less
                }
            }
            (Some(_), None) => {
                if missing_last {
                    Ordering::Less
                } else {
                    Ordering::Greater
                }
            }
            (Some(x), Some(y)) => x.cmp(y),
        },
        _ => {
            debug_assert!(false, "values of different types: {a:?} {b:?}");
            Ordering::Equal
        }
    }
}

/// How the merge compares one sort entry (the merge Sort's SortField).
#[derive(Clone, Debug)]
struct MergeField {
    ty: SortType,
    reverse: bool,
    missing_last: bool,
}

fn compare_all(fields: &[MergeField], a: &[SortValue], b: &[SortValue]) -> Ordering {
    for (i, f) in fields.iter().enumerate() {
        let c = compare_values(f.ty, f.missing_last, &a[i], &b[i]);
        let c = if f.reverse { c.reverse() } else { c };
        if c != Ordering::Equal {
            return c;
        }
    }
    Ordering::Equal
}

// ---------------------------------------------------------------------------
// The query phase: a shard's sorted hits
// ---------------------------------------------------------------------------

/// A hit of a shard's sorted top docs (FieldDoc).
#[derive(Clone, Debug)]
pub struct SortedHit {
    /// the shard-global doc id
    pub doc: i32,
    /// the query's score (kept for track_scores)
    pub score: f32,
    pub values: Vec<SortValue>,
}

/// A segment's doc values for one sort field.
enum LeafData {
    Empty,
    Numeric(Vec<Vec<i64>>),
    Terms(Vec<Vec<u64>>, Vec<Vec<u8>>),
    /// a text field's field data, as the shard's cache holds it
    Uninverted(std::sync::Arc<LeafOrdinals>),
}

/// A segment's binary doc values as the ordinals of its distinct values
/// in byte order (BytesRefFieldComparatorSource compares the values: the
/// lowest, or highest, of a document's), nulls left out.
pub(crate) fn binary_ordinals(split_values: Vec<Vec<Option<Vec<u8>>>>) -> (Vec<Vec<u64>>, Vec<Vec<u8>>) {
    let mut per_doc = Vec::with_capacity(split_values.len());
    let mut all = std::collections::BTreeSet::new();
    for values in split_values {
        let values: Vec<Vec<u8>> = values.into_iter().flatten().collect();
        all.extend(values.iter().cloned());
        per_doc.push(values);
    }
    let terms: Vec<Vec<u8>> = all.into_iter().collect();
    let ords = per_doc
        .into_iter()
        .map(|values| {
            let mut ords: Vec<u64> = values.iter().map(|v| terms.binary_search(v).expect("a collected value") as u64).collect();
            ords.sort_unstable();
            ords.dedup();
            ords
        })
        .collect();
    (ords, terms)
}

fn internal(e: impl std::fmt::Display) -> EsException {
    EsException::internal(e.to_string())
}

/// MultiValueMode.pick over a doc's longs (sorted ascending).
fn pick_long(values: &[i64], mode: Mode) -> i64 {
    match mode {
        Mode::Min => values[0],
        Mode::Max => values[values.len() - 1],
        Mode::Sum => values.iter().fold(0i64, |t, v| t.wrapping_add(*v)),
        Mode::Avg => {
            let total = values.iter().fold(0i64, |t, v| t.wrapping_add(*v));
            if values.len() > 1 {
                java_round(total as f64 / values.len() as f64)
            } else {
                total
            }
        }
        Mode::Median => {
            let count = values.len();
            let i = (count - 1) / 2;
            if count % 2 == 0 {
                java_round((values[i] as f64 + values[i + 1] as f64) / 2.0)
            } else {
                values[i]
            }
        }
    }
}

/// MultiValueMode.pick over a doc's doubles (sorted ascending).
fn pick_double(values: &[f64], mode: Mode) -> f64 {
    match mode {
        Mode::Min => values[0],
        Mode::Max => values[values.len() - 1],
        Mode::Sum => values.iter().fold(0.0, |t, v| t + v),
        Mode::Avg => values.iter().fold(0.0, |t, v| t + v) / values.len() as f64,
        Mode::Median => {
            let count = values.len();
            let i = (count - 1) / 2;
            if count % 2 == 0 {
                (values[i] + values[i + 1]) / 2.0
            } else {
                values[i]
            }
        }
    }
}

impl SortField {
    /// The segment's values of the field: its doc values, or its field
    /// data through the shard's cache (loaded directly for a read-only
    /// index, which keeps no cache).
    /// A runtime field's values are its script's, of the sorted documents
    /// alone (`docs`, in doc order).
    fn load(&self, seg: &mut SegmentHandle, cache: Option<&FieldDataCache>, docs: &[i32]) -> Result<LeafData, EsException> {
        Ok(match &self.source {
            Source::Numeric { runtime: Some(c), .. } | Source::GeoDistance { runtime: Some(c), .. } => LeafData::Numeric(
                crate::runtime_fields::leaf_numerics(c, seg, docs).map_err(crate::runtime_fields::read_failure)?,
            ),
            Source::Terms { runtime: Some(c), .. } => {
                let (ords, terms) = crate::runtime_fields::leaf_bytes(c, seg, docs).map_err(crate::runtime_fields::read_failure)?;
                LeafData::Terms(ords, terms)
            }
            Source::Terms { field: Some(f), uninvert: Some(filter), .. } => {
                let data = match cache {
                    Some(cache) => cache.load(seg, f, *filter),
                    None if seg.field(f).is_none() => Ok(std::sync::Arc::new(LeafOrdinals::empty(seg.max_doc as usize))),
                    None => es_index::fielddata::load_direct(seg, f, *filter).map(std::sync::Arc::new),
                };
                LeafData::Uninverted(data.map_err(EsException::from_error)?)
            }
            Source::Numeric { field: Some(f), .. } | Source::GeoDistance { field: Some(f), .. } => match seg.numeric_dv_by_doc(f).map_err(internal)? {
                Some(v) => LeafData::Numeric(v),
                None => LeafData::Empty,
            },
            // a flattened root or key, whichever doc values hold it
            Source::Terms { field: Some(_), constant: None, flattened: Some((root, layout)), key, .. } => {
                match crate::flattened_query::ordinals(seg, root, *layout, key.as_deref()).map_err(internal)? {
                    Some((ords, terms)) => LeafData::Terms(ords, terms),
                    None => LeafData::Empty,
                }
            }
            Source::Terms { field: Some(f), constant: None, split: Some(split), .. } => match split.values_by_doc(seg, f).map_err(internal)? {
                Some(values) => {
                    let (ords, terms) = binary_ordinals(values);
                    LeafData::Terms(ords, terms)
                }
                None => LeafData::Empty,
            },
            Source::Terms { field: Some(f), constant: None, key, .. } => match seg.ordinal_dv_by_doc(f).map_err(internal)? {
                Some((ords, terms)) => match key {
                    Some(key) => {
                        let (ords, terms) = crate::flattened_query::key_filtered_ordinals(ords, terms, key);
                        LeafData::Terms(ords, terms)
                    }
                    None => LeafData::Terms(ords, terms),
                },
                None => LeafData::Empty,
            },
            _ => LeafData::Empty,
        })
    }

    /// A script sort's values of a segment's hits, in their order: the
    /// leaf script's execute on each (setDocument, with the hit's score
    /// for a script that reads _score); None for any other sort field
    /// With a nested context (`nested`: the leaf's root and inner docs),
    /// a hit's value comes from its children's (`nested_script_value`).
    fn script_values(
        &self,
        seg: &SegmentHandle,
        doc_base: i32,
        hits: &[&Hit],
        nested: Option<(&[i32], &[i32])>,
    ) -> Result<Option<Vec<SortValue>>, EsException> {
        let Source::Script { script, ty, mode, .. } = &self.source else {
            return Ok(None);
        };
        let leaf = script.leaf(seg);
        let mut out = Vec::with_capacity(hits.len());
        if let Some((roots, inner)) = nested {
            for h in hits {
                let local = (h.doc - doc_base) as usize;
                out.push(self.nested_script_value(&leaf, *ty, *mode, local, nested_children(roots, inner, local), h.score)?);
            }
            return Ok(Some(out));
        }
        for h in hits {
            // the hits carry the unscored scores when the collector does
            // not score (`scripts_read_unscored`)
            let value = leaf.sort_value(h.doc - doc_base, h.score).map_err(EsException::from_error)?;
            out.push(match (ty, value) {
                (ScriptSortType::Number, v) => SortValue::Double(v.as_f64().unwrap_or(0.0)),
                (ScriptSortType::String, painless::Value::Str(s)) => SortValue::Bytes(Some(s.as_bytes().to_vec())),
                (ScriptSortType::Version, painless::Value::Null) => SortValue::Bytes(None),
                // DocValueFormat.parseBytesRef of the version field type
                (ScriptSortType::Version, _) => {
                    return Err(EsException::not_supported(
                        "a [_script] sort of type [version] whose script returns a value is not supported yet",
                    ))
                }
                // BytesRefBuilder.copyChars(null)
                (ScriptSortType::String, _) => {
                    return Err(EsException::not_supported("a [_script] sort of type [string] whose script returns null is not supported yet"))
                }
            });
        }
        Ok(Some(out))
    }

    /// A script sort's value of a root document from its children, the
    /// script run on each (every child has a value): NUMBER through
    /// DoubleValuesComparatorSource (missing Double.MAX_VALUE), STRING as
    /// the lowest or highest bytes (missing null).
    fn nested_script_value(
        &self,
        leaf: &crate::script_score::LeafScript<'_>,
        ty: ScriptSortType,
        mode: Mode,
        local: usize,
        children: &[i32],
        score: f32,
    ) -> Result<SortValue, EsException> {
        let max_children = self.nested.as_ref().map_or(i32::MAX, |n| n.max_children).max(0) as usize;
        let taken = &children[..children.len().min(max_children)];
        match ty {
            ScriptSortType::Number => {
                if local == 0 || taken.is_empty() {
                    return Ok(SortValue::Double(f64::MAX));
                }
                if mode == Mode::Median {
                    return Err(EsException::illegal_argument("Unsupported sort mode: MEDIAN"));
                }
                let mut values = Vec::with_capacity(taken.len());
                for &c in taken {
                    values.push(leaf.sort_value(c, score).map_err(EsException::from_error)?.as_f64().unwrap_or(0.0));
                }
                Ok(SortValue::Double(match mode {
                    Mode::Min => values.iter().fold(f64::INFINITY, |m, v| java_min(m, *v)),
                    Mode::Max => values.iter().fold(f64::NEG_INFINITY, |m, v| java_max(m, *v)),
                    Mode::Sum => values.iter().sum(),
                    _ => values.iter().sum::<f64>() / values.len() as f64,
                }))
            }
            ScriptSortType::String => {
                let mut picked: Option<Vec<u8>> = None;
                for &c in taken {
                    let bytes = match leaf.sort_value(c, score).map_err(EsException::from_error)? {
                        painless::Value::Str(s) => s.as_bytes().to_vec(),
                        _ => {
                            return Err(EsException::not_supported(
                                "a [_script] sort of type [string] whose script returns null is not supported yet",
                            ))
                        }
                    };
                    picked = Some(match picked {
                        Some(p) if (mode == Mode::Max) == (p >= bytes) => p,
                        _ => bytes,
                    });
                }
                Ok(SortValue::Bytes(picked))
            }
            ScriptSortType::Version => Err(EsException::not_supported(
                "the [nested] option of a [_script] sort of type [version] is not supported yet",
            )),
        }
    }

    /// The comparator's value of one doc.
    fn value(&self, data: &LeafData, local: usize, hit: &Hit, shard_index: usize) -> Result<SortValue, EsException> {
        Ok(match &self.source {
            Source::Script { .. } => return Err(EsException::internal("a script sort value outside its segment's".to_string())),
            Source::Score => SortValue::Float(hit.score),
            Source::Doc => SortValue::Int(hit.doc),
            // ShardDocSortField.encodeShardAndDoc
            Source::ShardDoc => SortValue::Long(((shard_index as i64) << 32) | (hit.doc as u32 as i64)),
            Source::Numeric { data: nd, convert, mode, missing, .. } => {
                let stored: &[i64] = match data {
                    LeafData::Numeric(v) => &v[local],
                    _ => &[],
                };
                if stored.is_empty() {
                    return missing.clone();
                }
                let converted: Vec<i64>;
                let raw: &[i64] = if *convert == Convert::None {
                    stored
                } else {
                    converted = stored.iter().map(|&v| convert.apply(v)).collect::<Result<_, _>>()?;
                    &converted
                };
                match self.ty {
                    SortType::Long | SortType::Int => {
                        let longs: Vec<i64> = raw.iter().map(|&v| nd.to_long(v)).collect();
                        let v = pick_long(&longs, *mode);
                        // IntComparator reads the picked long as an int
                        if self.ty == SortType::Int {
                            SortValue::Int(v as i32)
                        } else {
                            SortValue::Long(v)
                        }
                    }
                    _ => {
                        let doubles: Vec<f64> = raw.iter().map(|&v| nd.to_double(v)).collect();
                        let v = pick_double(&doubles, *mode);
                        if self.ty == SortType::Float {
                            SortValue::Float(v as f32)
                        } else {
                            SortValue::Double(v)
                        }
                    }
                }
            }
            Source::Terms { max, missing, constant, .. } => {
                if let Some(c) = constant {
                    return Ok(SortValue::Bytes(Some(c.clone())));
                }
                let picked = match data {
                    LeafData::Terms(ords, terms) => {
                        let doc_ords = &ords[local];
                        let ord = if *max { doc_ords.last() } else { doc_ords.first() };
                        ord.map(|&o| terms[o as usize].clone())
                    }
                    LeafData::Uninverted(data) => {
                        let doc_ords = &data.ords[local];
                        let ord = if *max { doc_ords.last() } else { doc_ords.first() };
                        ord.map(|&o| data.terms[o as usize].clone())
                    }
                    _ => None,
                };
                SortValue::Bytes(picked.or_else(|| missing.clone()))
            }
            Source::GeoDistance { points, plane, unit, mode, .. } => {
                let stored: &[i64] = match data {
                    LeafData::Numeric(v) => &v[local],
                    _ => &[],
                };
                if stored.is_empty() {
                    // FieldData.replaceMissing
                    return Ok(SortValue::Double(f64::INFINITY));
                }
                SortValue::Double(pick_double(&geo_distances(points, *plane, *unit, stored), *mode))
            }
        })
    }
}

/// GeoUtils.distanceValues: GeoDistance.calculate from each sort point to
/// each of a doc's points (encoded lat/lon longs), sorted.
fn geo_distances(points: &[es_data::geo::GeoPoint], plane: bool, unit: f64, stored: &[i64]) -> Vec<f64> {
    let mut distances = Vec::with_capacity(stored.len() * points.len());
    for &v in stored {
        let lat = decode_latitude((v >> 32) as i32);
        let lon = decode_longitude(v as i32);
        for from in points {
            let meters = if plane { plane_distance(from.lat, from.lon, lat, lon) } else { haversin_meters(from.lat, from.lon, lat, lon) };
            // DistanceUnit.convert from METERS
            distances.push(if unit == es_data::geo::DistanceUnit::METERS.0 { meters } else { meters * 1.0 / unit });
        }
    }
    distances.sort_by(|a, b| java_double_cmp(*a, *b));
    distances
}

/// The inner documents of a root document: those after the root before
/// it (BitSet.prevSetBit), up to it (the block's children).
fn nested_children<'a>(roots: &[i32], inner: &'a [i32], local: usize) -> &'a [i32] {
    let doc = local as i32;
    let before = roots.partition_point(|&r| r < doc);
    let prev_root = if before == 0 { -1 } else { roots[before - 1] };
    let start = inner.partition_point(|&d| d <= prev_root);
    let end = inner.partition_point(|&d| d < doc);
    &inner[start..end.max(start)]
}

/// Math.min over doubles (NaN wins, -0.0 is below 0.0).
fn java_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { a } else { b }
    } else {
        a.min(b)
    }
}

/// Math.max over doubles (NaN wins, 0.0 is above -0.0).
fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() { b } else { a }
    } else {
        a.max(b)
    }
}

impl SortField {
    /// The comparator's value of a root document from its inner documents
    /// (MultiValueMode.select over parent and child docs): each child with
    /// values counts towards max_children; MIN and MAX take a child's
    /// lowest or highest value, SUM and AVG all of them; a root without
    /// such children has the missing value.
    fn nested_value(&self, data: &LeafData, local: usize, children: &[i32]) -> Result<SortValue, EsException> {
        let max_children = self.nested.as_ref().map_or(i32::MAX, |n| n.max_children) as i64;
        Ok(match &self.source {
            Source::Numeric { data: nd, convert, mode, missing, .. } => {
                // the first root document has no children (doAdvanceExact)
                if local == 0 {
                    return missing.clone();
                }
                if *mode == Mode::Median {
                    return Err(EsException::illegal_argument("Unsupported sort mode: MEDIAN"));
                }
                let mut child_values: Vec<Vec<i64>> = Vec::new();
                for &c in children {
                    let stored: &[i64] = match data {
                        LeafData::Numeric(v) => &v[c as usize],
                        _ => &[],
                    };
                    if stored.is_empty() {
                        continue;
                    }
                    if child_values.len() as i64 + 1 > max_children {
                        break;
                    }
                    child_values.push(stored.iter().map(|&v| convert.apply(v)).collect::<Result<_, _>>()?);
                }
                if child_values.is_empty() {
                    return missing.clone();
                }
                match self.ty {
                    SortType::Long | SortType::Int => {
                        let longs: Vec<Vec<i64>> = child_values.iter().map(|vs| vs.iter().map(|&v| nd.to_long(v)).collect()).collect();
                        let v = match mode {
                            Mode::Min => longs.iter().map(|vs| vs[0]).min().unwrap_or(i64::MAX),
                            Mode::Max => longs.iter().map(|vs| vs[vs.len() - 1]).max().unwrap_or(i64::MIN),
                            Mode::Sum | Mode::Avg => {
                                let total = longs.iter().flatten().fold(0i64, |t, v| t.wrapping_add(*v));
                                let count = longs.iter().map(Vec::len).sum::<usize>();
                                if *mode == Mode::Avg && count > 1 {
                                    java_round(total as f64 / count as f64)
                                } else {
                                    total
                                }
                            }
                            Mode::Median => unreachable!("refused"),
                        };
                        if self.ty == SortType::Int {
                            SortValue::Int(v as i32)
                        } else {
                            SortValue::Long(v)
                        }
                    }
                    _ => {
                        let doubles: Vec<Vec<f64>> =
                            child_values.iter().map(|vs| vs.iter().map(|&v| nd.to_double(v)).collect()).collect();
                        let v = match mode {
                            Mode::Min => doubles.iter().fold(f64::INFINITY, |m, vs| java_min(m, vs[0])),
                            Mode::Max => doubles.iter().fold(f64::NEG_INFINITY, |m, vs| java_max(m, vs[vs.len() - 1])),
                            Mode::Sum | Mode::Avg => {
                                let total = doubles.iter().flatten().fold(0.0, |t, v| t + v);
                                let count = doubles.iter().map(Vec::len).sum::<usize>();
                                if *mode == Mode::Avg {
                                    total / count as f64
                                } else {
                                    total
                                }
                            }
                            Mode::Median => unreachable!("refused"),
                        };
                        if self.ty == SortType::Float {
                            SortValue::Float(v as f32)
                        } else {
                            SortValue::Double(v)
                        }
                    }
                }
            }
            Source::Terms { max, missing, constant, .. } => {
                // each child's lowest (highest) ordinal, then the lowest
                // (highest) of those
                let (ords, terms): (&[Vec<u64>], &[Vec<u8>]) = match data {
                    LeafData::Terms(ords, terms) => (ords, terms),
                    LeafData::Uninverted(data) => (&data.ords, &data.terms),
                    _ => (&[], &[]),
                };
                let mut picked: Option<u64> = None;
                let mut count = 0i64;
                for &c in children {
                    let child = match constant {
                        // ConstantIndexFieldData: every document has the value
                        Some(_) => Some(0),
                        None => {
                            let doc_ords = ords.get(c as usize).map_or(&[][..], Vec::as_slice);
                            if *max { doc_ords.last().copied() } else { doc_ords.first().copied() }
                        }
                    };
                    let Some(ord) = child else { continue };
                    count += 1;
                    if count > max_children {
                        break;
                    }
                    picked = Some(match picked {
                        None => ord,
                        Some(p) if *max => p.max(ord),
                        Some(p) => p.min(ord),
                    });
                }
                let value = match (picked, constant) {
                    (Some(_), Some(c)) => Some(c.clone()),
                    (Some(o), None) => Some(terms[o as usize].clone()),
                    (None, _) => None,
                };
                SortValue::Bytes(value.or_else(|| missing.clone()))
            }
            // the distances of each child with points, missing +Infinity
            Source::GeoDistance { points, plane, unit, mode, .. } => {
                if local == 0 {
                    return Ok(SortValue::Double(f64::INFINITY));
                }
                if *mode == Mode::Median {
                    return Err(EsException::illegal_argument("Unsupported sort mode: MEDIAN"));
                }
                let mut child_distances: Vec<Vec<f64>> = Vec::new();
                for &c in children {
                    let stored: &[i64] = match data {
                        LeafData::Numeric(v) => v.get(c as usize).map_or(&[][..], Vec::as_slice),
                        _ => &[],
                    };
                    if stored.is_empty() {
                        continue;
                    }
                    if child_distances.len() as i64 + 1 > max_children {
                        break;
                    }
                    child_distances.push(geo_distances(points, *plane, *unit, stored));
                }
                if child_distances.is_empty() {
                    return Ok(SortValue::Double(f64::INFINITY));
                }
                SortValue::Double(match mode {
                    Mode::Min => child_distances.iter().fold(f64::INFINITY, |m, d| java_min(m, d[0])),
                    Mode::Max => child_distances.iter().fold(f64::NEG_INFINITY, |m, d| java_max(m, d[d.len() - 1])),
                    Mode::Sum => child_distances.iter().flatten().sum(),
                    _ => {
                        let count = child_distances.iter().map(Vec::len).sum::<usize>();
                        child_distances.iter().flatten().sum::<f64>() / count as f64
                    }
                })
            }
            _ => return Err(EsException::internal("a nested sort on a field without field data values".to_string())),
        })
    }
}

/// GeoUtils.EARTH_MEAN_RADIUS (meters, WGS 84)
const EARTH_MEAN_RADIUS: f64 = 6371008.7714;

/// GeoUtils.planeDistance: on a tangential plane, in meters.
pub(crate) fn plane_distance(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let x = (lon2 - lon1).to_radians() * ((lat2 + lat1) / 2.0).to_radians().cos();
    let y = (lat2 - lat1).to_radians();
    (x * x + y * y).sqrt() * EARTH_MEAN_RADIUS
}

/// A shard's can-match answer: whether the request can match there, and
/// the bounds of its primary sort field (MinAndMax)
pub type CanMatch = (bool, Option<(SortValue, SortValue)>);

/// What a search of one shard collected for a sorted request: the shard's
/// sort and its top hits with their sort values (the query phase of a node
/// that joined this one; SearchParams.wire_sort).
#[derive(Clone, Debug)]
pub struct WireSorted {
    pub sort: ShardSort,
    pub hits: Vec<SortedHit>,
}

impl SortValue {
    /// A FieldDoc's value as Lucene.readSortValue reads it
    pub fn from_wire(v: &es_transport::search_phases::SortFieldValue) -> Result<SortValue, EsException> {
        use es_transport::search_phases::SortFieldValue as W;
        Ok(match v {
            W::Int(i) => SortValue::Int(*i),
            W::Long(l) => SortValue::Long(*l),
            W::Float(f) => SortValue::Float(*f),
            W::Double(d) => SortValue::Double(*d),
            W::BytesRef(b) => SortValue::Bytes(Some(b.clone())),
            W::Null => SortValue::Bytes(None),
            other => return Err(EsException::internal(format!("a sort value of a field doc: {other:?}"))),
        })
    }

    /// The value as Lucene.writeSortValue writes it
    pub fn wire(&self) -> es_transport::search_phases::SortFieldValue {
        use es_transport::search_phases::SortFieldValue as W;
        match self {
            SortValue::Int(i) => W::Int(*i),
            SortValue::Long(l) => W::Long(*l),
            SortValue::Float(f) => W::Float(*f),
            SortValue::Double(d) => W::Double(*d),
            SortValue::Bytes(Some(b)) => W::BytesRef(b.clone()),
            SortValue::Bytes(None) => W::Null,
        }
    }
}

impl SortField {
    /// Lucene.rewriteMergeSortField: the generic SortField the coordinator
    /// merges by. A comparator source's reduced type and missing value
    /// (XFieldComparatorSource.missingValue: none for the numeric ones;
    /// BytesRefFieldComparatorSource: STRING_LAST or STRING_FIRST for
    /// `_last` and `_first`, none for a value of its own); the score and
    /// the doc unnamed.
    fn merge_sort_field(&self) -> Result<es_transport::search_phases::MergeSortField, EsException> {
        use es_transport::search_phases::{LuceneSortType as T, MergeSortField, SortMissing};
        match &self.source {
            // a single point's LatLonPointSortField: a DOUBLE, never
            // reversed, missing as Double.POSITIVE_INFINITY; else the
            // comparator source's reduced type (DOUBLE) and no missing value
            Source::GeoDistance { .. } => {
                let single = self.ty == SortType::Custom;
                return Ok(MergeSortField {
                    field: self.name.clone(),
                    ty: T::Double,
                    missing: if single { SortMissing::Value(es_codec::stream::Generic::Double(f64::INFINITY)) } else { SortMissing::Null },
                    reverse: !single && self.reverse,
                });
            }
            // ScriptSortBuilder: a DoubleValuesComparatorSource (DOUBLE, no
            // missing value), or a BytesRefFieldComparatorSource without a
            // missing value (STRING, missing last unless reversed)
            Source::Script { .. } if self.ty == SortType::String => {
                let missing = if self.reverse { SortMissing::StringFirst } else { SortMissing::StringLast };
                return Ok(MergeSortField { field: self.name.clone(), ty: T::String, missing, reverse: self.reverse });
            }
            Source::Script { .. } => return Ok(MergeSortField { field: self.name.clone(), ty: T::Double, missing: SortMissing::Null, reverse: self.reverse }),
            _ => {}
        }
        let ty = match self.ty {
            SortType::Score => T::Score,
            SortType::Doc => T::Doc,
            SortType::Int => T::Int,
            SortType::Long => T::Long,
            SortType::Float => T::Float,
            SortType::Double => T::Double,
            SortType::String => T::String,
            SortType::Custom => return Err(EsException::not_supported("a geo distance sort over the transport protocol is not supported yet")),
        };
        let missing = match &self.source {
            Source::Score | Source::Doc | Source::ShardDoc | Source::Numeric { .. } => SortMissing::Null,
            Source::Terms { missing: Some(_), .. } => SortMissing::Null,
            Source::Terms { missing: None, .. } if self.missing_last => SortMissing::StringLast,
            Source::Terms { missing: None, .. } => SortMissing::StringFirst,
            Source::Script { .. } | Source::GeoDistance { .. } => unreachable!("merged above"),
        };
        Ok(MergeSortField { field: self.name.clone(), ty, missing, reverse: self.reverse })
    }

    /// The entry's DocValueFormat as a named writeable
    fn doc_value_format(&self) -> Result<es_transport::search_phases::DocValueFormat, EsException> {
        use es_transport::search_phases::DocValueFormat as F;
        Ok(match &self.format {
            ValueFormat::Raw => F::Raw,
            ValueFormat::Boolean => F::Bool,
            ValueFormat::Ip => F::Ip,
            ValueFormat::Tsid => F::Tsid,
            // DateFieldType.docValueFormat: the requested format (which
            // formats sort values) or the field's, in UTC
            ValueFormat::Date { field, custom, resolution } => {
                let f: &DateFormatter = custom.as_ref().unwrap_or(*field);
                F::DateTime {
                    pattern: f.pattern().to_string(),
                    locale: es_data::date::locale_string(f.locale()).to_string(),
                    zone: "Z".to_string(),
                    nanos: *resolution == Resolution::Nanoseconds,
                    format_sort_values: custom.is_some(),
                }
            }
            ValueFormat::RoutingHash => {
                return Err(EsException::not_supported("a sort on [_ts_routing_hash] over the transport protocol is not supported yet"))
            }
        })
    }
}

impl ShardSort {
    /// Each entry's merged sort field (Lucene.writeSortField)
    pub fn merge_sort_fields(&self) -> Result<Vec<es_transport::search_phases::MergeSortField>, EsException> {
        self.fields.iter().map(SortField::merge_sort_field).collect()
    }

    /// FieldSortBuilder.getMinMaxOrNull over a shard's reader, for a
    /// request whose first sort is by a field: the lowest and highest
    /// indexed value of a keyword field (its terms) or a number or date
    /// field (its points, deleted documents' included), in the sort field's
    /// type; None for the other fields and the score and doc sorts, and
    /// when no segment has terms or points of the field (a field indexed
    /// with a doc values skipper and no points included: the skipper is
    /// not read here). A failure along the way gives None, as
    /// SearchService.canMatch's answer to it carries none.
    pub fn min_and_max(&self, reader: &mut IndexReader) -> Option<(SortValue, SortValue)> {
        let f = self.fields.first()?;
        let field = match &f.source {
            Source::Numeric { field: Some(field), .. } | Source::Terms { field: Some(field), .. } => field.clone(),
            _ => return None,
        };
        if f.shortcut == Shortcut::Keyword {
            // MultiTerms.getMin / getMax: over the segments' dictionaries
            let mut bounds: Option<(Vec<u8>, Vec<u8>)> = None;
            for leaf in &mut reader.leaves {
                let Ok(Some(data)) = leaf.seg.field_data(&field) else { continue };
                let (Some((lo, _)), Some((hi, _))) = (data.terms.first_key_value(), data.terms.last_key_value()) else { continue };
                bounds = Some(match bounds {
                    None => (lo.clone(), hi.clone()),
                    Some((a, b)) => (a.min(lo.clone()), b.max(hi.clone())),
                });
            }
            let (lo, hi) = bounds?;
            return Some((SortValue::Bytes(Some(lo)), SortValue::Bytes(Some(hi))));
        }
        let (min, max) = reader.point_bounds(&field).ok()??;
        use core_codec_lucene::segment_writer::{sortable_bytes_to_long, sortable_int_to_float, sortable_long_to_double};
        // the point as its Java Number
        enum N {
            L(i64),
            I(i32),
            D(f64),
            F(f32),
        }
        let int = |b: &[u8]| i32::from_be_bytes(b[..4].try_into().expect("an int point")) ^ i32::MIN;
        let decode = |b: &[u8]| match f.shortcut {
            Shortcut::Long | Shortcut::Date => Some(N::L(sortable_bytes_to_long(b))),
            Shortcut::Int => Some(N::I(int(b))),
            Shortcut::Double => Some(N::D(sortable_long_to_double(sortable_bytes_to_long(b)))),
            Shortcut::Float => Some(N::F(sortable_int_to_float(int(b)))),
            Shortcut::None | Shortcut::Keyword => None,
        };
        let (min, max) = (decode(&min)?, decode(&max)?);
        if f.shortcut == Shortcut::Date {
            // dateResolutionConverter: to the resolution the sort's
            // numeric_type asks for (date or date_nanos)
            let convert = match &f.source {
                Source::Numeric { convert, .. } if f.ty == SortType::Long => *convert,
                _ => Convert::None,
            };
            let (N::L(min), N::L(max)) = (min, max) else { return None };
            return Some((SortValue::Long(convert.apply(min).ok()?), SortValue::Long(convert.apply(max).ok()?)));
        }
        // Number.longValue, intValue, doubleValue and floatValue (Java's
        // narrowing casts)
        let typed = |n: N| -> Option<SortValue> {
            let (l, d) = match n {
                N::L(l) => (Some(l), l as f64),
                N::I(i) => (Some(i as i64), i as f64),
                N::D(d) => (None, d),
                N::F(x) => (None, x as f64),
            };
            Some(match f.ty {
                SortType::Long => SortValue::Long(l.unwrap_or(d as i64)),
                SortType::Int => SortValue::Int(match l {
                    Some(l) => l as i32,
                    None => d as i32,
                }),
                SortType::Double => SortValue::Double(d),
                SortType::Float => SortValue::Float(d as f32),
                _ => return None,
            })
        };
        Some((typed(min)?, typed(max)?))
    }

    /// Each entry's format (QuerySearchResult.sortValueFormats)
    pub fn doc_value_formats(&self) -> Result<Vec<es_transport::search_phases::DocValueFormat>, EsException> {
        self.fields.iter().map(SortField::doc_value_format).collect()
    }

    /// Sort.RELEVANCE: the score, best first (what a collapse groups by
    /// when the request does not sort).
    pub fn relevance() -> ShardSort {
        ShardSort { fields: vec![SortField::score(false)] }
    }

    /// The comparators over two docs' values, in sort order (Less: `a`
    /// comes first).
    pub fn compare(&self, a: &[SortValue], b: &[SortValue]) -> Ordering {
        compare_all(&self.merge_fields(), a, b)
    }

    /// QueryPhaseCollectorManager's score mode: the documents are scored
    /// when the sort needs scores (a _score entry) or with track_scores;
    /// otherwise a script sort's script reads a _score of 0
    pub fn track_scores(mut self, track: bool) -> ShardSort {
        let scored = track || self.fields.iter().any(|f| f.ty == SortType::Score);
        for f in &mut self.fields {
            if let Source::Script { scores, .. } = &mut f.source {
                *scores = scored;
            }
        }
        self
    }

    /// A script sort reads _score while the collector does not score: its
    /// scorer's score is what the query's weights give without scores
    /// (ScoreMode.COMPLETE_NO_SCORES)
    pub fn scripts_read_unscored(&self) -> bool {
        self.fields.iter().any(|f| matches!(&f.source, Source::Script { script, scores: false, .. } if script.sort_needs_score()))
    }

    fn merge_fields(&self) -> Vec<MergeField> {
        self.fields.iter().map(|f| MergeField { ty: f.ty, reverse: f.reverse, missing_last: f.missing_last }).collect()
    }

    /// RescorePhase.validateSortFields: the score first (relevance order),
    /// then nothing or `_shard_doc` ascending as the tiebreaker.
    pub fn rescorable(&self) -> bool {
        match self.fields.as_slice() {
            [first, rest @ ..] if first.ty == SortType::Score && !first.reverse => match rest {
                [] => true,
                [second, ..] => matches!(second.source, Source::ShardDoc) && !second.reverse,
            },
            _ => false,
        }
    }

    /// The position of the _score entry (SearchPhaseController.getHits:
    /// the hit's score is that value).
    pub fn score_index(&self) -> Option<usize> {
        self.fields.iter().position(|f| f.ty == SortType::Score)
    }

    /// The comparators' missing values, created with the shard's top-docs
    /// collector: a custom value that does not parse fails the shard.
    pub fn check_missing(&self) -> Result<(), EsException> {
        for f in &self.fields {
            if let Source::Numeric { missing: Err(e), .. } = &f.source {
                return Err(e.clone());
            }
        }
        Ok(())
    }

    /// TopFieldCollector over a shard's matching docs (`hits`): every doc's
    /// sort values, the docs after `after` (search_after, or a scroll's last
    /// emitted FieldDoc with its doc `after_doc`), in sort order (ties: doc
    /// id), the first `k`.
    #[allow(clippy::too_many_arguments)]
    pub fn top_docs(
        &self,
        reader: &mut IndexReader,
        field_data: Option<&FieldDataCache>,
        hits: &[Hit],
        after: Option<&[SortValue]>,
        after_doc: Option<i32>,
        shard_index: usize,
        k: usize,
    ) -> Result<Vec<SortedHit>, EsException> {
        let mut by_leaf: Vec<Vec<&Hit>> = vec![Vec::new(); reader.leaves.len()];
        for h in hits {
            let li = reader.leaves.partition_point(|l| l.doc_base <= h.doc) - 1;
            by_leaf[li].push(h);
        }
        let mut out: Vec<SortedHit> = Vec::with_capacity(hits.len());
        // IndexSearcher.searchLeaf takes the leaf collector, and with it
        // each comparator's leaf values, of every segment: field data loads
        // (and gets cached) even where no document matches
        let uninverts = self.fields.iter().any(|f| matches!(f.source, Source::Terms { uninvert: Some(_), .. }));
        // each nested sort's root and inner documents by leaf, deleted
        // ones included (the root filter's bitset, the inner weight's
        // iterator)
        let mut nested_docs: Vec<Option<(Vec<Vec<i32>>, Vec<Vec<i32>>)>> = Vec::with_capacity(self.fields.len());
        for f in &self.fields {
            nested_docs.push(match &f.nested {
                Some(n) => Some((
                    core_codec_lucene::search::matching_docs_with_deleted(reader, &n.root).map_err(EsException::from_error)?,
                    core_codec_lucene::search::matching_docs_with_deleted(reader, &n.inner).map_err(EsException::from_error)?,
                )),
                None => None,
            });
        }
        for (li, leaf_hits) in by_leaf.iter().enumerate() {
            if leaf_hits.is_empty() && !uninverts {
                continue;
            }
            let leaf = &mut reader.leaves[li];
            let mut docs: Vec<i32> = leaf_hits.iter().map(|h| h.doc - leaf.doc_base).collect();
            docs.sort_unstable();
            let data = self.fields.iter().map(|f| f.load(&mut leaf.seg, field_data, &docs)).collect::<Result<Vec<_>, _>>()?;
            let scripted = self
                .fields
                .iter()
                .zip(&nested_docs)
                .map(|(f, n)| {
                    let nested = n.as_ref().map(|(roots, inner)| (roots[li].as_slice(), inner[li].as_slice()));
                    f.script_values(&leaf.seg, leaf.doc_base, leaf_hits, nested)
                })
                .collect::<Result<Vec<_>, _>>()?;
            for (i, h) in leaf_hits.iter().enumerate() {
                let local = (h.doc - leaf.doc_base) as usize;
                let mut values = Vec::with_capacity(self.fields.len());
                for (((f, d), s), n) in self.fields.iter().zip(&data).zip(&scripted).zip(&nested_docs) {
                    values.push(match (s, n) {
                        (Some(script_values), _) => script_values[i].clone(),
                        (None, Some((roots, inner))) => f.nested_value(d, local, nested_children(&roots[li], &inner[li], local))?,
                        (None, None) => f.value(d, local, h, shard_index)?,
                    });
                }
                out.push(SortedHit { doc: h.doc, score: h.score, values });
            }
        }
        let fields = self.merge_fields();
        if let Some(top) = after {
            // PagingFieldCollector: only docs after the top; on equal values
            // the docs after its doc (search_after's is Integer.MAX_VALUE, so
            // an equal doc was collected before)
            out.retain(|h| match compare_all(&fields, top, &h.values) {
                Ordering::Less => true,
                Ordering::Equal => after_doc.is_some_and(|d| h.doc > d),
                Ordering::Greater => false,
            });
        }
        out.sort_by(|a, b| compare_all(&fields, &a.values, &b.values).then(a.doc.cmp(&b.doc)));
        out.truncate(k);
        Ok(out)
    }

    /// SearchAfterBuilder.buildFieldDoc: the search_after values in each
    /// sort field's type.
    pub fn after_values(sort: Option<&ShardSort>, values: &[AfterValue]) -> Result<Vec<SortValue>, EsException> {
        let Some(sort) = sort else {
            return Err(EsException::illegal_argument("Sort must contain at least one field."));
        };
        if sort.fields.len() != values.len() {
            return Err(EsException::illegal_argument(format!(
                "search_after has {} value(s) but sort has {}.",
                values.len(),
                sort.fields.len()
            )));
        }
        let mut out = Vec::with_capacity(values.len());
        for (i, (f, v)) in sort.fields.iter().zip(values).enumerate() {
            if *v == AfterValue::Null {
                if f.ty != SortType::String {
                    return Err(EsException::illegal_argument(format!(
                        "[search_after] value at position {i} cannot be null for sort field [{}] of type [{}].",
                        f.name_text(),
                        f.ty.after_type().name()
                    )));
                }
                out.push(SortValue::Bytes(None));
                continue;
            }
            out.push(convert_after(f, v).map_err(|e| {
                if e.error_type == "number_format_exception" {
                    EsException::illegal_argument(format!("Failed to parse search_after value for field [{}].", f.name_text())).with_cause(e)
                } else {
                    e
                }
            })?);
        }
        Ok(out)
    }
}

/// SearchAfterBuilder.convertValueFromSortType
fn convert_after(f: &SortField, v: &AfterValue) -> Result<SortValue, EsException> {
    let number = match v {
        AfterValue::Int(i) => Some(JavaNumber::Long(*i as i64)),
        AfterValue::Long(l) => Some(JavaNumber::Long(*l)),
        AfterValue::Double(d) => Some(JavaNumber::Double(*d)),
        _ => None,
    };
    let text = v.java_string();
    Ok(match f.ty {
        SortType::Doc => SortValue::Int(match &number {
            Some(n) => n.int_value(),
            None => java_parse_int(&text)?,
        }),
        SortType::Int => SortValue::Int(match &number {
            // a value of a LONG sort of another index caps at Integer.MAX_VALUE
            Some(n) if n.long_value() > i32::MAX as i64 => i32::MAX,
            Some(n) => n.int_value(),
            None => java_parse_int(&text)?,
        }),
        SortType::Score | SortType::Float => SortValue::Float(match &number {
            Some(n) => n.float_value(),
            None => java_parse_float(&text)?,
        }),
        SortType::Double | SortType::Custom => SortValue::Double(match &number {
            Some(n) => n.double_value(),
            None => java_parse_double(&text)?,
        }),
        SortType::Long => SortValue::Long(match &number {
            Some(n) => n.long_value(),
            None => parse_long_format(&f.format, &text)?,
        }),
        SortType::String => SortValue::Bytes(Some(match &f.format {
            ValueFormat::Ip => {
                es_data::inet::encode_as_ipv6(&text).map_err(EsException::illegal_argument)?.to_vec()
            }
            // TimeSeriesIdDocValueFormat.parseBytesRef: Base64.getUrlDecoder
            ValueFormat::Tsid => es_codec::uid::url_base64_decode(&text).ok_or_else(|| {
                EsException::not_supported(format!(
                    "a [search_after] value [{text}] of the sort on [_tsid] that is not URL-safe base64 with no bits past its last byte is not supported yet"
                ))
            })?,
            // its parseBytesRef: Uid.encodeId
            ValueFormat::RoutingHash if text.is_empty() => return Err(EsException::illegal_argument("Ids can't be empty")),
            ValueFormat::RoutingHash => es_codec::uid::encode_id(&text),
            _ => text.into_bytes(),
        })),
    })
}

/// DocValueFormat.parseLong (roundUp false; `now` not allowed).
fn parse_long_format(format: &ValueFormat, text: &str) -> Result<i64, EsException> {
    match format {
        ValueFormat::Raw | ValueFormat::Ip => {
            // RawDocValueFormat: a long, else a double rounded down
            if let Ok(l) = java_parse_long(text) {
                return Ok(l);
            }
            Ok(java_round(java_parse_double(text)?.floor()))
        }
        ValueFormat::Boolean => match text {
            "false" => Ok(0),
            "true" => Ok(1),
            _ => Err(EsException::illegal_argument(format!(
                "Cannot parse boolean [{}], expected either [true] or [false]",
                es_data::inet::truncate_for_error(text)
            ))),
        },
        // DateTime.parseLong: its formatter's date math parser, then
        // Resolution.convert
        ValueFormat::Date { field, custom, resolution } => {
            crate::dsl::parse_date_in(custom.as_ref().unwrap_or(field), text, false, *resolution, None)
                .map_err(crate::action::dsl_exception)
        }
        // the formats of bytes sorts (they never sort as longs)
        ValueFormat::Tsid | ValueFormat::RoutingHash => {
            Err(EsException::not_supported(format!("a numeric [search_after] value [{text}] of a bytes sort is not supported yet")))
        }
    }
}

// ---------------------------------------------------------------------------
// The coordinator: merging the shards' hits, rendering the values
// ---------------------------------------------------------------------------

/// SortFieldValidation.validateAndMaybeRewrite, then TopDocs.merge: the
/// shards' sorted hits (one list per shard, in shard order, with each
/// shard's sort) in merged order (ties: shard index, then doc), `from`
/// skipped, `size` kept. Returns (shard index, hit).
pub fn merge(sorts: &[&ShardSort], hits: Vec<Vec<SortedHit>>, from: usize, size: usize) -> Result<Vec<(usize, SortedHit)>, EsException> {
    Ok(merge_all(sorts, hits)?.into_iter().skip(from).take(size).collect())
}

/// TopDocs.merge's order over every shard hit (the comparators of the
/// first shard with hits, then the shard, then the doc): what
/// TopFieldGroups.merge walks for a collapse.
pub fn merge_all(sorts: &[&ShardSort], hits: Vec<Vec<SortedHit>>) -> Result<Vec<(usize, SortedHit)>, EsException> {
    let entries: Vec<Vec<MergeEntry>> = sorts
        .iter()
        .map(|s| s.fields.iter().map(|f| MergeEntry { ty: f.ty, reverse: f.reverse, missing_last: f.missing_last, name: f.name_text() }).collect())
        .collect();
    Ok(merge_entries(&entries, hits)?.1)
}

/// A shard's sort entry as the merge checks and compares it
struct MergeEntry<'a> {
    ty: SortType,
    reverse: bool,
    missing_last: bool,
    /// SortField.getField(), "null" for none
    name: &'a str,
}

/// TopDocs.merge over shards' sorted top docs as a data node's reduce
/// gets them, each shard's sort by its merged sort fields
/// (InternalTopHits' reducer): the fields the docs merged by (the first
/// shard with docs', their types as SortFieldValidation rewrote them;
/// the first shard's without docs) and each doc of the window, with its
/// shard and its values as rewritten.
pub fn merge_wire(
    shard_fields: &[Vec<es_transport::search_phases::MergeSortField>],
    hits: Vec<Vec<SortedHit>>,
    from: usize,
    size: usize,
) -> Result<(Vec<es_transport::search_phases::MergeSortField>, Vec<(usize, SortedHit)>), EsException> {
    use es_transport::search_phases::{LuceneSortType as T, MergeSortField, SortMissing};
    let first = (0..hits.len()).find(|&s| !hits[s].is_empty());
    let entries: Vec<Vec<MergeEntry>> = shard_fields
        .iter()
        .map(|fields| {
            fields
                .iter()
                .map(|f| MergeEntry {
                    ty: match f.ty {
                        T::Score => SortType::Score,
                        T::Doc => SortType::Doc,
                        T::String => SortType::String,
                        T::Int => SortType::Int,
                        T::Float => SortType::Float,
                        T::Long => SortType::Long,
                        T::Double => SortType::Double,
                    },
                    reverse: f.reverse,
                    missing_last: f.missing == SortMissing::StringLast,
                    name: f.field.as_deref().unwrap_or("null"),
                })
                .collect()
        })
        .collect();
    let (fields, merged) = merge_entries(&entries, hits)?;
    let out = match first {
        Some(first) => shard_fields[first]
            .iter()
            .zip(&fields)
            .map(|(f, m)| {
                let ty = match m.ty {
                    SortType::Int => T::Int,
                    SortType::Long => T::Long,
                    SortType::Double => T::Double,
                    _ => f.ty,
                };
                MergeSortField { ty, ..f.clone() }
            })
            .collect(),
        None => shard_fields.first().cloned().unwrap_or_default(),
    };
    Ok((out, merged.into_iter().skip(from).take(size).collect()))
}

fn merge_entries(entries: &[Vec<MergeEntry>], mut hits: Vec<Vec<SortedHit>>) -> Result<(Vec<MergeField>, Vec<(usize, SortedHit)>), EsException> {
    let non_empty: Vec<usize> = (0..hits.len()).filter(|&s| !hits[s].is_empty()).collect();
    let Some(&first) = non_empty.first() else {
        return Ok((Vec::new(), Vec::new()));
    };
    let mut fields: Vec<MergeField> =
        entries[first].iter().map(|f| MergeField { ty: f.ty, reverse: f.reverse, missing_last: f.missing_last }).collect();
    // SortFieldValidation: a CUSTOM type ends the check, with nothing
    // rewritten
    let custom = |s: usize| entries[s].iter().any(|f| f.ty == SortType::Custom);
    let first_custom = custom(first);
    let custom_shard = non_empty[1..].iter().position(|&s| {
        entries[s].iter().zip(&entries[first]).any(|(f, a)| f.ty != a.ty && f.ty == SortType::Custom)
    });
    if hits.len() >= 2 && !first_custom {
        let checked = &non_empty[1..custom_shard.map_or(non_empty.len(), |c| c + 1)];
        let first_types: Vec<SortType> = entries[first].iter().map(|f| f.ty).collect();
        let mut floating: Vec<usize> = (0..first_types.len()).filter(|&i| first_types[i].is_floating()).collect();
        let mut int_and_long: Vec<usize> = Vec::new();
        let mut mixed_numeric: Vec<usize> = Vec::new();
        'shards: for &s in checked {
            for (i, f) in entries[s].iter().enumerate() {
                let (a, b) = (first_types[i], f.ty);
                if a == b {
                    continue;
                }
                if b == SortType::Custom {
                    int_and_long.clear();
                    mixed_numeric.clear();
                    break 'shards;
                }
                if b.is_floating() && !floating.contains(&i) {
                    floating.push(i);
                }
                let int_long = matches!((a, b), (SortType::Int, SortType::Long) | (SortType::Long, SortType::Int));
                if int_long {
                    let set = if floating.contains(&i) { &mut mixed_numeric } else { &mut int_and_long };
                    if !set.contains(&i) {
                        set.push(i);
                    }
                } else if a.is_numeric() && b.is_numeric() && (a.is_floating() || b.is_floating()) {
                    if !mixed_numeric.contains(&i) {
                        mixed_numeric.push(i);
                    }
                } else {
                    return Err(EsException::illegal_argument(format!(
                        "Can't sort on field [{}]; the field has incompatible sort types: [{}] and [{}] across shards!",
                        f.name,
                        a.name(),
                        b.name()
                    )));
                }
            }
        }
        int_and_long.retain(|i| !mixed_numeric.contains(i));
        for &i in &int_and_long {
            // rewriteSortAndResultsToLong
            for &s in &non_empty {
                if entries[s][i].ty == SortType::Int {
                    for h in &mut hits[s] {
                        if let SortValue::Int(v) = h.values[i] {
                            h.values[i] = SortValue::Long(v as i64);
                        }
                    }
                } else {
                    fields[i].ty = SortType::Long;
                }
            }
        }
        for &i in &mixed_numeric {
            // rewriteSortAndResultsToDouble
            fields[i].ty = SortType::Double;
            for &s in &non_empty {
                for h in &mut hits[s] {
                    h.values[i] = match h.values[i] {
                        SortValue::Int(v) => SortValue::Double(v as f64),
                        SortValue::Long(v) => SortValue::Double(v as f64),
                        SortValue::Float(v) => SortValue::Double(v as f64),
                        ref other => other.clone(),
                    };
                }
            }
        }
    }
    let mut all: Vec<(usize, SortedHit)> =
        hits.into_iter().enumerate().flat_map(|(s, shard_hits)| shard_hits.into_iter().map(move |h| (s, h))).collect();
    all.sort_by(|(sa, a), (sb, b)| compare_all(&fields, &a.values, &b.values).then(sa.cmp(sb)).then(a.doc.cmp(&b.doc)));
    Ok((fields, all))
}

/// A float in a JSON response: non-finite values as strings.
fn json_float(f: f32) -> String {
    if f.is_finite() {
        java_float(f)
    } else {
        string(&java_float(f))
    }
}

/// A double in a JSON response: non-finite values as strings (Jackson's
/// WRITE_NAN_AS_STRINGS).
pub(crate) fn json_double(d: f64) -> String {
    if d.is_finite() {
        java_double(d)
    } else {
        string(&java_double(d))
    }
}

/// SearchSortValues.toXContent: `"sort":[...]`, each value through its
/// entry's DocValueFormat.formatSortValue (the formats of the shard
/// reduced last).
pub fn render(values: &[SortValue], formats: &ShardSort) -> Result<String, EsException> {
    Ok(render_formatted(&formatted(values, formats)?))
}

/// `"sort":[...]` of values already formatted.
pub fn render_formatted(values: &[String]) -> String {
    format!("\"sort\":[{}]", values.join(","))
}

/// Each sort value through its entry's DocValueFormat.formatSortValue,
/// rendered as JSON.
pub fn formatted(values: &[SortValue], formats: &ShardSort) -> Result<Vec<String>, EsException> {
    let mut out = Vec::with_capacity(values.len());
    for (i, v) in values.iter().enumerate() {
        let format = formats.fields.get(i).map(|f| &f.format).unwrap_or(&ValueFormat::Raw);
        out.push(match v {
            SortValue::Int(x) => x.to_string(),
            SortValue::Long(x) => match format {
                // DateTime.format: the missing values' extremes print null
                ValueFormat::Date { custom: Some(p), resolution, .. } => {
                    if *x == i64::MIN || *x == i64::MAX {
                        "null".to_string()
                    } else {
                        string(&crate::aggs::date_value_string_in(p, *x, *resolution).map_err(crate::action::dsl_exception)?)
                    }
                }
                _ => x.to_string(),
            },
            SortValue::Float(x) => json_float(*x),
            SortValue::Double(x) => json_double(*x),
            SortValue::Bytes(None) => "null".to_string(),
            SortValue::Bytes(Some(b)) => match (format, <&[u8; 16]>::try_from(b.as_slice())) {
                (ValueFormat::Ip, Ok(bytes)) => string(&es_data::inet::to_addr_string(es_data::inet::Addr::decode(bytes))),
                (ValueFormat::Tsid, _) => string(&es_data::time_series::format_tsid(b).ok_or_else(|| {
                    EsException::not_supported(
                        "a [_tsid] value that reads as a dimension map (as written before 8.13) is not supported yet",
                    )
                })?),
                (ValueFormat::RoutingHash, _) if b.is_empty() => string(""),
                (ValueFormat::RoutingHash, _) => string(&es_codec::uid::decode_id(b)),
                _ => string(&String::from_utf8_lossy(b)),
            },
        });
    }
    Ok(out)
}

/// Each sort value through DocValueFormat.formatSortValue of the format
/// the shards sent (a BytesRef formatted, a date when its format formats
/// sort values, the others as they are), rendered as JSON
pub fn formatted_wire(values: &[SortValue], formats: &[es_transport::search_phases::DocValueFormat]) -> Result<Vec<String>, EsException> {
    use es_transport::search_phases::DocValueFormat as F;
    let mut out = Vec::with_capacity(values.len());
    for (i, v) in values.iter().enumerate() {
        let format = formats.get(i).unwrap_or(&F::Raw);
        out.push(match v {
            SortValue::Int(x) => x.to_string(),
            SortValue::Long(x) => match format {
                F::DateTime { zone, .. } if zone != "UTC" && zone != "Z" => {
                    return Err(EsException::not_supported(format!("a sort value formatted in the time zone [{zone}]")));
                }
                F::DateTime { pattern, locale, nanos, format_sort_values: true, .. } => {
                    // DateTime.format: the missing values' extremes print null
                    if *x == i64::MIN || *x == i64::MAX {
                        "null".to_string()
                    } else {
                        let locale = es_data::date::parse_locale(locale)
                            .ok_or_else(|| EsException::illegal_argument(format!("Unknown locale [{locale}]")))?;
                        let f = DateFormatter::for_pattern_locale(pattern, locale)
                            .map_err(|e| EsException::illegal_argument(format!("Invalid format: [{pattern}]: {e:?}")))?;
                        let resolution = if *nanos { Resolution::Nanoseconds } else { Resolution::Milliseconds };
                        string(&crate::aggs::date_value_string_in(&f, *x, resolution).map_err(crate::action::dsl_exception)?)
                    }
                }
                _ => x.to_string(),
            },
            SortValue::Float(x) => json_float(*x),
            SortValue::Double(x) => json_double(*x),
            SortValue::Bytes(None) => "null".to_string(),
            SortValue::Bytes(Some(b)) => match (format, <&[u8; 16]>::try_from(b.as_slice())) {
                (F::Ip, Ok(bytes)) => string(&es_data::inet::to_addr_string(es_data::inet::Addr::decode(bytes))),
                (F::Tsid, _) => string(&es_data::time_series::format_tsid(b).ok_or_else(|| {
                    EsException::not_supported("a [_tsid] value that reads as a dimension map (as written before 8.13) is not supported yet")
                })?),
                _ => string(&String::from_utf8_lossy(b)),
            },
        });
    }
    Ok(out)
}

/// A sort as its SortBuilder goes on the wire (FieldSortBuilder: its
/// order always set, its missing value as the parser read it - a JSON
/// number as an Integer, a Long or a Double; ScoreSortBuilder); a script
/// or geo distance sort is not written here
pub fn to_wire(spec: &SortSpec) -> Result<es_transport::search::SortBuilder, EsException> {
    use es_codec::stream::Generic;
    use es_transport::search::{SortBuilder, SortOrder};
    let order = |o: Order| match o {
        Order::Asc => SortOrder::Asc,
        Order::Desc => SortOrder::Desc,
    };
    Ok(match spec {
        SortSpec::Score(o) => SortBuilder::Score { order: order(*o) },
        SortSpec::Field(f) if f.nested.is_some() => {
            return Err(EsException::not_supported(format!(
                "the [nested] option of the sort on [{}] over the transport protocol is not supported yet",
                f.field
            )))
        }
        SortSpec::GeoDistance(g) if g.nested.is_some() => {
            return Err(EsException::not_supported(
                "the [nested] option of a [_geo_distance] sort over the transport protocol is not supported yet",
            ))
        }
        SortSpec::Script(s) if s.nested.is_some() => {
            return Err(EsException::not_supported("the [nested] option of a [_script] sort over the transport protocol is not supported yet"))
        }
        SortSpec::Field(f) => SortBuilder::Field {
            field: f.field.clone(),
            missing: match &f.missing {
                None => Generic::Null,
                Some(MissingParam::Text(s)) => Generic::String(s.clone()),
                Some(MissingParam::Bool(b)) => Generic::Bool(*b),
                Some(MissingParam::Num { raw, is_int: true }) => match raw.parse::<i64>() {
                    Ok(l) => match i32::try_from(l) {
                        Ok(i) => Generic::Int(i),
                        Err(_) => Generic::Long(l),
                    },
                    Err(_) => return Err(EsException::not_supported(format!("the missing value [{raw}] of a sort over the transport protocol"))),
                },
                Some(MissingParam::Num { raw, is_int: false }) => Generic::Double(
                    raw.parse::<f64>().map_err(|_| EsException::not_supported(format!("the missing value [{raw}] of a sort over the transport protocol")))?,
                ),
            },
            order: Some(order(f.order)),
            mode: f.mode.map(Mode::name),
            unmapped_type: f.unmapped_type.clone(),
            numeric_type: f.numeric_type.clone(),
            format: f.format.clone(),
        },
        SortSpec::GeoDistance(g) => SortBuilder::GeoDistance {
            field: g.field.clone(),
            points: g.points.iter().map(|p| (p.lat, p.lon)).collect(),
            // GeoDistance: PLANE, ARC
            distance_type: if g.plane { 0 } else { 1 },
            unit: es_data::geo::DistanceUnit(g.unit)
                .ordinal()
                .ok_or_else(|| EsException::internal(format!("a distance unit of [{}] meters", g.unit)))?,
            order: order(g.order),
            mode: g.mode.map(Mode::name),
            // GeoValidationMethod: COERCE, IGNORE_MALFORMED, STRICT (the
            // default)
            validation: match g.validation {
                Some(GeoValidation::Coerce) => 0,
                Some(GeoValidation::IgnoreMalformed) => 1,
                Some(GeoValidation::Strict) | None => 2,
            },
            ignore_unmapped: g.ignore_unmapped,
        },
        SortSpec::Script(s) => SortBuilder::Script {
            script: crate::agg_builders::script_wire(&s.script),
            // ScriptSortType: STRING, NUMBER, VERSION
            ty: match s.ty {
                ScriptSortType::String => 0,
                ScriptSortType::Number => 1,
                ScriptSortType::Version => 2,
            },
            order: order(s.order),
            mode: s.mode.map(Mode::name),
        },
    })
}

/// DocValueFormat.RAW.formatSortValue of a value that is no BytesRef,
/// rendered as JSON (InternalTopHits re-renders the reduced numbers so).
pub fn raw(v: &SortValue) -> String {
    match v {
        SortValue::Int(x) => x.to_string(),
        SortValue::Long(x) => x.to_string(),
        SortValue::Float(x) => json_float(*x),
        SortValue::Double(x) => json_double(*x),
        SortValue::Bytes(None) => "null".to_string(),
        SortValue::Bytes(Some(b)) => string(&String::from_utf8_lossy(b)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_sort_parse_and_children() {
        let node = es_data::json::parse(br#"[{"a.b":{"nested":{"path":"a","max_children":"2","nested":{"path":"a.c"}}}}]"#).unwrap();
        let specs = parse_body(&node).unwrap();
        let SortSpec::Field(f) = &specs[0] else { panic!("a field sort") };
        let n = f.nested.as_ref().unwrap();
        assert_eq!((n.path.as_deref(), n.max_children), (Some("a"), 2));
        assert_eq!(n.nested.as_ref().unwrap().path.as_deref(), Some("a.c"));
        let bad = es_data::json::parse(br#"[{"a.b":{"nested":{"path":"a","foo":1}}}]"#).unwrap();
        let e = parse_body(&bad).unwrap_err();
        assert_eq!(e.reason, "[1:37] [field_sort] failed to parse field [nested]");
        assert_eq!(e.caused_by.unwrap().reason, "malformed nested sort format, unknown field name [foo]");
        // roots 2 and 5; children 0, 1 of root 2 and 3, 4 of root 5
        assert_eq!(nested_children(&[2, 5], &[0, 1, 3, 4], 2), &[0, 1]);
        assert_eq!(nested_children(&[2, 5], &[0, 1, 3, 4], 5), &[3, 4]);
        assert!(nested_children(&[2, 5], &[0, 1], 5).is_empty());
        assert_eq!(java_min(0.0, -0.0).to_bits(), (-0.0f64).to_bits());
        assert!(java_max(1.0, f64::NAN).is_nan());
    }

    #[test]
    fn binary_doc_values_read_as_ordinals() {
        let payload = |slots: &[Option<&[u8]>]| Some(es_codec::columnar_string::encode_payload(slots));
        let split = |blobs: Vec<Option<Vec<u8>>>, s: BinarySplit| -> Vec<Vec<Option<Vec<u8>>>> {
            blobs.iter().map(|b| b.as_ref().map_or(Vec::new(), |b| (s.0)(b, None).unwrap())).collect()
        };
        let blobs = vec![payload(&[Some(b"z"), None, Some(b"a"), Some(b"z")]), None, payload(&[None]), payload(&[Some(b"m")])];
        let (ords, terms) = binary_ordinals(split(blobs, crate::dsl::columnar_split(false)));
        assert_eq!(terms, vec![b"a".to_vec(), b"m".to_vec(), b"z".to_vec()]);
        assert_eq!(ords, vec![vec![0, 2], vec![], vec![], vec![1]]);
        let ids = vec![Some(es_codec::uid::encode_id("7")), Some(es_codec::uid::encode_id("10"))];
        let (ords, terms) = binary_ordinals(split(ids, crate::dsl::columnar_id_split()));
        assert_eq!(terms, vec![b"10".to_vec(), b"7".to_vec()]);
        assert_eq!(ords, vec![vec![1], vec![0]]);
    }

    fn node(json: &str) -> JNode {
        es_data::json::parse(json.as_bytes()).unwrap()
    }

    fn body_sort(json: &str) -> Result<Vec<SortSpec>, EsException> {
        let root = node(json);
        let JVal::Obj(fields) = &root.val else { panic!() };
        parse_body(&fields[0].1)
    }

    #[test]
    fn parses_sort_shapes() {
        let specs = body_sort(r#"{"sort":["a",{"b":"desc"},{"_score":{"order":"asc"}},"_score",{"c":{"missing":"_first","mode":"MAX"}}]}"#).unwrap();
        assert_eq!(specs[0], SortSpec::Field(FieldSort::new("a")));
        assert_eq!(specs[1], SortSpec::Field(FieldSort { order: Order::Desc, ..FieldSort::new("b") }));
        assert_eq!(specs[2], SortSpec::Score(Order::Asc));
        assert_eq!(specs[3], SortSpec::Score(Order::Desc));
        assert_eq!(
            specs[4],
            SortSpec::Field(FieldSort { missing: Some(MissingParam::Text("_first".into())), mode: Some(Mode::Max), ..FieldSort::new("c") })
        );
        // a value sorts on its text; a one-object array holds the options
        assert_eq!(body_sort(r#"{"sort":5}"#).unwrap(), vec![SortSpec::Field(FieldSort::new("5"))]);
        assert_eq!(
            body_sort(r#"{"sort":[{"l":[{"order":"desc"}]}]}"#).unwrap(),
            vec![SortSpec::Field(FieldSort { order: Order::Desc, ..FieldSort::new("l") })]
        );
    }

    #[test]
    fn sort_parse_errors_like_elasticsearch() {
        let e = body_sort(r#"{"sort": null}"#).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str()), ("parsing_exception", "Unknown key for a VALUE_NULL in [sort]."));
        let e = body_sort(r#"{"sort": [5]}"#).unwrap_err();
        assert_eq!(e.reason, "malformed sort format, within the sort array, an object, or an actual string are allowed");
        let e = body_sort(r#"{"sort": [{"l": "up"}]}"#).unwrap_err();
        assert_eq!(e.reason, "No enum constant org.elasticsearch.search.sort.SortOrder.UP");
        let e = body_sort(r#"{"sort": [{"l": {"order": "up"}}]}"#).unwrap_err();
        assert_eq!(e.reason, "[1:27] [field_sort] failed to parse field [order]");
        assert_eq!(e.caused_by.unwrap().reason, "No enum constant org.elasticsearch.search.sort.SortOrder.UP");
        let e = body_sort(r#"{"sort": [{"l": {"mode": "x"}}]}"#).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "Unknown SortMode [x]");
        let e = body_sort(r#"{"sort": [{"l": {"foo": 1}}]}"#).unwrap_err();
        assert_eq!(e.reason, "[1:18] [field_sort] unknown field [foo]");
        let e = body_sort(r#"{"sort": [{"l": 1}]}"#).unwrap_err();
        assert_eq!(e.reason, "[1:18] [field_sort] Expected START_OBJECT but was: END_OBJECT");
        let e = body_sort(r#"{"sort": [{"l": 1, "k": "asc"}]}"#).unwrap_err();
        assert_eq!(e.reason, "[1:20] [field_sort] Expected START_OBJECT but was: FIELD_NAME");
        let e = body_sort(r#"{"sort": [{"l": []}]}"#).unwrap_err();
        assert_eq!(e.reason, "[1:18] [field_sort] Expected START_OBJECT but was: END_ARRAY");
        let e = body_sort(r#"{"sort": [{"l": {"numeric_type": "int"}}]}"#).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "invalid value for [numeric_type], must be [long, double, date, date_nanos], got int");
    }

    #[test]
    fn url_sort_parameter() {
        let specs = parse_url("l:desc,k,_score:asc,x:up");
        assert_eq!(
            specs,
            vec![
                SortSpec::Field(FieldSort { order: Order::Desc, ..FieldSort::new("l") }),
                SortSpec::Field(FieldSort::new("k")),
                SortSpec::Score(Order::Asc),
            ]
        );
    }

    #[test]
    fn search_after_and_track_scores_parse() {
        let root = node(r#"{"a":[1, 3000000000, 99999999999999999999, 1.5, "x", true, null]}"#);
        let JVal::Obj(f) = &root.val else { panic!() };
        assert_eq!(
            parse_search_after(&f[0].1).unwrap(),
            vec![
                AfterValue::Int(1),
                AfterValue::Long(3_000_000_000),
                AfterValue::Text("99999999999999999999".into()),
                AfterValue::Double(1.5),
                AfterValue::Text("x".into()),
                AfterValue::Bool(true),
                AfterValue::Null
            ]
        );
        let root = node(r#"{"a":[], "b": 1, "c": [{}]}"#);
        let JVal::Obj(f) = &root.val else { panic!() };
        assert_eq!(parse_search_after(&f[0].1).unwrap_err().reason, "Values must contains at least one value.");
        assert_eq!(parse_search_after(&f[1].1).unwrap_err().reason, "Unknown key for a VALUE_NUMBER in [search_after].");
        assert_eq!(
            parse_search_after(&f[2].1).unwrap_err().reason,
            "Expected [VALUE_STRING] or [VALUE_NUMBER] or [VALUE_BOOLEAN] or [VALUE_NULL] but found [START_OBJECT] inside search_after."
        );
        let root = node(r#"{"a":"yes","b":"true"}"#);
        let JVal::Obj(f) = &root.val else { panic!() };
        assert_eq!(parse_track_scores(&f[0].1).unwrap_err().reason, "Failed to parse value [yes] as only [true] or [false] are allowed.");
        assert!(parse_track_scores(&f[1].1).unwrap());
        // located after the number token, as Jackson's current location
        let root = node(r#"{"a":10}"#);
        let JVal::Obj(f) = &root.val else { panic!() };
        let e = parse_track_scores(&f[0].1).unwrap_err();
        assert_eq!(e.reason, "[1:8] Current token (VALUE_NUMBER_INT) not of boolean type");
        assert_eq!(e.caused_by.as_ref().unwrap().reason, "Current token (VALUE_NUMBER_INT) not of boolean type");
    }

    #[test]
    fn multi_value_modes() {
        assert_eq!(pick_long(&[1, 7], Mode::Avg), 4);
        assert_eq!(pick_long(&[1, 2], Mode::Avg), 2); // Math.round(1.5)
        assert_eq!(pick_long(&[-2, -1], Mode::Avg), -1); // Math.round(-1.5)
        assert_eq!(pick_long(&[1, 2, 9], Mode::Median), 2);
        assert_eq!(pick_long(&[1, 2, 4, 9], Mode::Median), 3);
        assert_eq!(pick_long(&[1, 2, 4], Mode::Sum), 7);
        assert_eq!(pick_double(&[1.0, 2.0], Mode::Avg), 1.5);
        assert_eq!(pick_double(&[1.0, 2.0, 4.0, 9.0], Mode::Median), 3.0);
        assert_eq!(java_round(0.49999999999999994), 0);
        assert_eq!(java_round(2.5), 3);
    }

    #[test]
    fn missing_values_by_type() {
        let text = |s: &str| MissingParam::Text(s.into());
        assert_eq!(missing_object(None, false, SortType::Long).unwrap(), SortValue::Long(i64::MAX));
        assert_eq!(missing_object(None, true, SortType::Long).unwrap(), SortValue::Long(i64::MIN));
        assert_eq!(missing_object(Some(&text("_first")), false, SortType::Int).unwrap(), SortValue::Int(i32::MIN));
        assert_eq!(missing_object(Some(&text("_first")), true, SortType::Float).unwrap(), SortValue::Float(f32::INFINITY));
        assert_eq!(missing_object(Some(&text("12")), false, SortType::Long).unwrap(), SortValue::Long(12));
        let num = MissingParam::Num { raw: "1.7".into(), is_int: false };
        assert_eq!(missing_object(Some(&num), false, SortType::Int).unwrap(), SortValue::Int(1));
        let e = missing_object(Some(&text("abc")), false, SortType::Long).unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str()), ("number_format_exception", "For input string: \"abc\""));
        assert_eq!(missing_text(&MissingParam::Num { raw: "12".into(), is_int: true }), "12");
    }

    #[test]
    fn term_values_compare_with_missing_order() {
        let a = SortValue::Bytes(Some(b"a".to_vec()));
        let none = SortValue::Bytes(None);
        assert_eq!(compare_values(SortType::String, true, &none, &a), Ordering::Greater);
        assert_eq!(compare_values(SortType::String, false, &none, &a), Ordering::Less);
        assert_eq!(compare_values(SortType::Score, false, &SortValue::Float(2.0), &SortValue::Float(1.0)), Ordering::Less);
        assert_eq!(java_float_cmp(-0.0, 0.0), Ordering::Less);
        assert_eq!(java_double_cmp(f64::NAN, f64::INFINITY), Ordering::Greater);
    }

    fn numeric_sort(ty: SortType) -> ShardSort {
        ShardSort {
            fields: vec![SortField {
                name: Some("n".into()),
                ty,
                reverse: false,
                missing_last: true,
                source: Source::Numeric {
                    field: None,
                    data: NumData::Long,
                    convert: Convert::None,
                    mode: Mode::Min,
                    missing: Ok(SortValue::Long(0)),
                    runtime: None,
                },
                format: ValueFormat::Raw,
                shortcut: Shortcut::None,
                nested: None,
            }],
        }
    }

    #[test]
    fn merged_sort_fields_carry_the_comparators_missing_values() {
        use es_transport::search_phases::{DocValueFormat, LuceneSortType, MergeSortField, SortMissing};
        // a numeric comparator source gives no missing value
        let longs = numeric_sort(SortType::Long);
        assert_eq!(
            longs.merge_sort_fields().unwrap(),
            [MergeSortField { field: Some("n".into()), ty: LuceneSortType::Long, missing: SortMissing::Null, reverse: false }]
        );
        assert_eq!(longs.doc_value_formats().unwrap(), [DocValueFormat::Raw]);
        // a terms one STRING_LAST or STRING_FIRST, none for its own value
        let terms = |missing_last, missing: Option<Vec<u8>>| ShardSort {
            fields: vec![SortField {
                ty: SortType::String,
                missing_last,
                source: Source::Terms {
                    field: Some("k".into()),
                    max: false,
                    missing,
                    constant: None,
                    key: None,
                    uninvert: None,
                    split: None,
                    flattened: None,
                    runtime: None,
                },
                ..longs.fields[0].clone()
            }],
        };
        let missing_of = |s: ShardSort| s.merge_sort_fields().unwrap()[0].missing.clone();
        assert_eq!(missing_of(terms(true, None)), SortMissing::StringLast);
        assert_eq!(missing_of(terms(false, None)), SortMissing::StringFirst);
        assert_eq!(missing_of(terms(true, Some(b"m".to_vec()))), SortMissing::Null);
        // the score is unnamed
        let score = ShardSort { fields: vec![SortField::score(true)] };
        assert_eq!(
            score.merge_sort_fields().unwrap(),
            [MergeSortField { field: None, ty: LuceneSortType::Score, missing: SortMissing::Null, reverse: true }]
        );
        // a single point's geo distance sort is LatLonPointSortField's
        // (never reversed, missing as +Infinity); more points, a mode or a
        // unit make it the comparator source's (no missing value)
        let geo = |ty, reverse| ShardSort {
            fields: vec![SortField {
                name: Some("p".into()),
                ty,
                reverse,
                source: Source::GeoDistance {
                    field: Some("p".into()),
                    points: vec![es_data::geo::GeoPoint { lat: 40.0, lon: -70.0 }],
                    plane: false,
                    unit: 1.0,
                    mode: Mode::Min,
                    runtime: None,
                },
                ..longs.fields[0].clone()
            }],
        };
        assert_eq!(geo(SortType::Custom, false).merge_sort_fields().unwrap(), [MergeSortField {
            field: Some("p".into()),
            ty: LuceneSortType::Double,
            missing: SortMissing::Value(es_codec::stream::Generic::Double(f64::INFINITY)),
            reverse: false
        }]);
        assert_eq!(geo(SortType::Double, true).merge_sort_fields().unwrap(), [MergeSortField {
            field: Some("p".into()),
            ty: LuceneSortType::Double,
            missing: SortMissing::Null,
            reverse: true
        }]);
        // a FieldDoc's values as Lucene.writeSortValue takes them
        use es_transport::search_phases::SortFieldValue as W;
        assert_eq!(SortValue::Bytes(None).wire(), W::Null);
        assert_eq!(SortValue::Bytes(Some(b"a".to_vec())).wire(), W::BytesRef(b"a".to_vec()));
        assert_eq!(SortValue::Int(-3).wire(), W::Int(-3));
    }

    #[test]
    fn merge_rewrites_mixed_numeric_types() {
        let ints = numeric_sort(SortType::Int);
        let longs = numeric_sort(SortType::Long);
        let floats = numeric_sort(SortType::Float);
        let hit = |doc, v: SortValue| SortedHit { doc, score: 1.0, values: vec![v] };
        let merged =
            merge(&[&ints, &longs], vec![vec![hit(0, SortValue::Int(5))], vec![hit(0, SortValue::Long(3))]], 0, 10).unwrap();
        assert_eq!(merged.iter().map(|(s, h)| (*s, h.values[0].clone())).collect::<Vec<_>>(), vec![
            (1, SortValue::Long(3)),
            (0, SortValue::Long(5))
        ]);
        let merged =
            merge(&[&floats, &longs], vec![vec![hit(0, SortValue::Float(1.1))], vec![hit(0, SortValue::Long(1))]], 0, 10).unwrap();
        assert_eq!(merged[0].1.values[0], SortValue::Double(1.0));
        assert_eq!(merged[1].1.values[0], SortValue::Double(1.1f32 as f64));
        let terms = ShardSort {
            fields: vec![SortField { ty: SortType::String, ..numeric_sort(SortType::Long).fields[0].clone() }],
        };
        let e = merge(&[&longs, &terms], vec![vec![hit(0, SortValue::Long(1))], vec![hit(0, SortValue::Bytes(None))]], 0, 10)
            .unwrap_err();
        assert_eq!(e.reason, "Can't sort on field [n]; the field has incompatible sort types: [LONG] and [STRING] across shards!");
        // an empty shard decides nothing; ties go by shard, then doc
        let merged = merge(&[&ints, &terms, &ints], vec![vec![hit(3, SortValue::Int(1))], vec![], vec![hit(1, SortValue::Int(1))]], 0, 10)
            .unwrap();
        assert_eq!(merged.iter().map(|(s, h)| (*s, h.doc)).collect::<Vec<_>>(), vec![(0, 3), (2, 1)]);
    }

    #[test]
    fn search_after_conversions() {
        let longs = numeric_sort(SortType::Long);
        assert_eq!(ShardSort::after_values(Some(&longs), &[AfterValue::Text("2.7".into())]).unwrap(), vec![SortValue::Long(2)]);
        assert_eq!(
            ShardSort::after_values(Some(&longs), &[AfterValue::Text("99999999999999999999".into())]).unwrap(),
            vec![SortValue::Long(i64::MAX)]
        );
        let e = ShardSort::after_values(Some(&longs), &[AfterValue::Text("x".into())]).unwrap_err();
        assert_eq!(e.reason, "Failed to parse search_after value for field [n].");
        let e = ShardSort::after_values(Some(&longs), &[AfterValue::Null]).unwrap_err();
        assert_eq!(e.reason, "[search_after] value at position 0 cannot be null for sort field [n] of type [LONG].");
        let e = ShardSort::after_values(Some(&longs), &[AfterValue::Int(1), AfterValue::Int(2)]).unwrap_err();
        assert_eq!(e.reason, "search_after has 2 value(s) but sort has 1.");
        assert_eq!(ShardSort::after_values(None, &[AfterValue::Int(1)]).unwrap_err().reason, "Sort must contain at least one field.");
        let ints = numeric_sort(SortType::Int);
        assert_eq!(ShardSort::after_values(Some(&ints), &[AfterValue::Long(5_000_000_000)]).unwrap(), vec![SortValue::Int(i32::MAX)]);
    }

    #[test]
    fn renders_sort_values() {
        let sort = numeric_sort(SortType::Double);
        assert_eq!(render(&[SortValue::Double(f64::INFINITY)], &sort).unwrap(), r#""sort":["Infinity"]"#);
        assert_eq!(render(&[SortValue::Float(1.1)], &sort).unwrap(), r#""sort":[1.1]"#);
        assert_eq!(render(&[SortValue::Bytes(None)], &sort).unwrap(), r#""sort":[null]"#);
        assert_eq!(render(&[SortValue::Bytes(Some(b"b".to_vec()))], &sort).unwrap(), r#""sort":["b"]"#);
    }

    #[test]
    fn parses_geo_distance_sorts() {
        let geo = |json: &str| match body_sort(json) {
            Ok(mut specs) => match specs.remove(0) {
                SortSpec::GeoDistance(g) => Ok(g),
                other => panic!("{other:?}"),
            },
            Err(e) => Err(e.reason),
        };
        let g = geo(r#"{"sort":[{"_geo_distance":{"p":[5,52,180,0],"unit":"km","mode":"max","order":"desc"}}]}"#).unwrap();
        assert_eq!(g.field, "p");
        assert_eq!(g.points, vec![es_data::geo::GeoPoint { lat: 52.0, lon: 5.0 }, es_data::geo::GeoPoint { lat: 0.0, lon: 180.0 }]);
        assert_eq!((g.unit, g.mode, g.order), (1000.0, Some(Mode::Max), Order::Desc));
        let g = geo(r#"{"sort":{"_geoDistance":{"p":"52,5","distance_type":"PLANE"}}}"#).unwrap();
        assert!(g.plane);
        assert_eq!(g.points, vec![es_data::geo::GeoPoint { lat: 52.0, lon: 5.0 }]);
        assert_eq!(geo(r#"{"sort":{"_geo_distance":{"p":[]}}}"#).unwrap_err(), "Geo distance sorting needs at least one point.");
        assert_eq!(
            geo(r#"{"sort":{"_geo_distance":{"p":{"lat":1,"lon":2},"mode":"sum"}}}"#).unwrap_err(),
            "sort_mode [sum] isn't supported for sorting by geo distance"
        );
        assert_eq!(
            geo(r#"{"sort":{"_geo_distance":{"p":"1,2","q":"3,4"}}}"#).unwrap_err(),
            "Trying to reset fieldName to [q], already set to [p]."
        );
        assert_eq!(
            geo(r#"{"sort":{"_geo_distance":{"p":"1,2","foo":5}}}"#).unwrap_err(),
            "[_geo_distance] does not support [foo]"
        );
        assert_eq!(
            geo(r#"{"sort":{"_geo_distance":{"p":[5]}}}"#).unwrap_err(),
            "geo point parsing: expected second number but got [END_ARRAY] instead"
        );
        assert_eq!(geo(r#"{"sort":{"_geo_distance":{"p":"1,2","distance_type":"x"}}}"#).unwrap_err(), "No geo distance for [x]");
    }

    #[test]
    fn plane_distance_follows_the_tangential_plane() {
        // one degree of latitude on the mean radius
        let d = plane_distance(0.0, 0.0, 1.0, 0.0);
        assert_eq!(d, 0.017453292519943295 * 6371008.7714);
        assert_eq!(plane_distance(10.0, 20.0, 10.0, 20.0), 0.0);
    }
}
