// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/query/GeoShapeQueryBuilder.java (fromXContent, ParsedGeoShapeQueryParams,
//     relation, strategy, buildShapeQuery)
//   index/query/AbstractGeometryQueryBuilder.java (parsedParamsFromXContent, the
//     constructors' checks, doToQuery, doRewrite, fetch)
//   common/geo/ShapeRelation.java (getRelationByName, getLuceneRelation)
//   common/geo/SpatialStrategy.java (fromString)
//   common/geo/LuceneGeometriesUtils.java (toLatLonGeometry with its quantizer)
//   index/mapper/GeoShapeQueryable.java (geoShapeQuery: the WITHIN checker, the
//     QueryShardException over a geometry Lucene refuses)
//   index/mapper/GeoPointFieldMapper.java (GeoPointFieldType.geoShapeQuery)
//
// The geo_shape query over a geo_point field: the shape given inline
// (GeoJSON or WKT) or read from another document's source
// (`indexed_shape`), normalized and quantized as the field's values are,
// then Lucene's LatLonPoint query for the geometries and the relation
// (points), its doc values query, or both in an IndexOrDocValuesQuery.
// The builder's boost defaults to 0 (fromXContent passes on the parsed
// boost, which is 0 when the request names none).

use core_codec_lucene::lat_lon_geometry::{self as lucene, LatLonGeometry, QueryRelation};
use core_codec_lucene::search::Query;
use es_data::geometry::{Geometry, NormalizeError};
use es_index::errors::EsException;
use serde_json::Value;

use crate::dsl::{err, named, Cx, DslError, FieldTypes};
use crate::geo_query::{creating_failure, quantize_lat, quantize_lon};

const NAME: &str = "geo_shape";

/// AbstractGeometryQueryBuilder.DEFAULT_SHAPE_INDEX_NAME
const DEFAULT_SHAPE_INDEX: &str = "shapes";
/// AbstractGeometryQueryBuilder.DEFAULT_SHAPE_FIELD_NAME
const DEFAULT_SHAPE_PATH: &str = "shape";

/// ShapeRelation
#[derive(Clone, Copy, Debug, PartialEq)]
enum ShapeRelation {
    Intersects,
    Disjoint,
    Within,
    Contains,
}

impl ShapeRelation {
    /// getRelationByName: the name in any case
    fn by_name(name: &str) -> Option<ShapeRelation> {
        match name.to_lowercase().as_str() {
            "intersects" => Some(ShapeRelation::Intersects),
            "disjoint" => Some(ShapeRelation::Disjoint),
            "within" => Some(ShapeRelation::Within),
            "contains" => Some(ShapeRelation::Contains),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            ShapeRelation::Intersects => "intersects",
            ShapeRelation::Disjoint => "disjoint",
            ShapeRelation::Within => "within",
            ShapeRelation::Contains => "contains",
        }
    }

    fn lucene(self) -> QueryRelation {
        match self {
            ShapeRelation::Intersects => QueryRelation::Intersects,
            ShapeRelation::Disjoint => QueryRelation::Disjoint,
            ShapeRelation::Within => QueryRelation::Within,
            ShapeRelation::Contains => QueryRelation::Contains,
        }
    }
}

/// The parsed parameters (ParsedGeoShapeQueryParams).
#[derive(Default)]
struct Params {
    field: Option<String>,
    relation: Option<ShapeRelation>,
    shape: Option<Geometry>,
    /// SpatialStrategy: true for TERM
    strategy_term: Option<bool>,
    id: Option<String>,
    index: Option<String>,
    path: Option<String>,
    routing: Option<String>,
    boost: f32,
    name: Option<String>,
    ignore_unmapped: bool,
}

/// GeoShapeQueryBuilder.fromXContent, then doRewrite (the indexed shape's
/// fetch) and doToQuery.
pub(crate) fn parse(body: &Value, types: &FieldTypes, cx: &mut Cx) -> Result<Query, DslError> {
    let (mut p, field, relation) = read_params(body)?;
    crate::dsl::check_boost(NAME, body, p.boost)?;
    let shape = match p.shape.take() {
        Some(shape) => shape,
        None => match indexed_shape(&p, types)? {
            Some(shape) => shape,
            None => return Ok(Query::MatchNone),
        },
    };
    let q = to_query(&field, relation, &shape, p.ignore_unmapped, types)?;
    named(cx, NAME, p.name, Query::boosted(q, p.boost))
}

/// doRewrite's fetch of a query's indexed shape (the query's object, as
/// read_spec read it without a shape)
pub(crate) fn fetch_shape(body: &Value, types: &FieldTypes) -> Result<Option<Geometry>, DslError> {
    let (p, _, _) = read_params(body)?;
    indexed_shape(&p, types)
}

/// parsedParamsFromXContent and the builder's constructors: the
/// parameters, the field and the relation
fn read_params(body: &Value) -> Result<(Params, String, ShapeRelation), DslError> {
    let Some(o) = body.as_object() else {
        return Err(err("parsing_exception", format!("[{NAME}] query malformed, no start_object after query name")));
    };
    let mut p = Params::default();
    for (k, v) in o {
        read_field(&mut p, k, v)?;
    }
    let Some(field) = p.field.clone() else { return Err(iae("fieldName is required")) };
    if p.shape.is_none() && p.id.is_none() {
        return Err(iae("either shape or indexedShapeId is required"));
    }
    let relation = p.relation.unwrap_or(ShapeRelation::Intersects);
    if p.strategy_term == Some(true) && relation != ShapeRelation::Intersects {
        // strategy(TERM) set after the relation
        return Err(iae(format!(
            "strategy [term] only supports relation [intersects] found relation [{}]",
            relation.name()
        )));
    }
    Ok((p, field, relation))
}

/// GeoShapeQueryBuilder's state as fromXContent builds it
pub(crate) struct ShapeSpec {
    pub field: String,
    /// None: an indexed shape
    pub shape: Option<Geometry>,
    /// ShapeRelation's ordinal
    pub relation: i32,
    /// SpatialStrategy's ordinal (TERM, RECURSIVE), if given
    pub strategy: Option<i32>,
    pub ignore_unmapped: bool,
}

pub(crate) fn read_spec(body: &Value) -> Result<ShapeSpec, DslError> {
    let (p, field, relation) = read_params(body)?;
    let relation = match relation {
        ShapeRelation::Intersects => 0,
        ShapeRelation::Disjoint => 1,
        ShapeRelation::Within => 2,
        ShapeRelation::Contains => 3,
    };
    Ok(ShapeSpec { field, shape: p.shape, relation, strategy: p.strategy_term.map(|t| if t { 0 } else { 1 }), ignore_unmapped: p.ignore_unmapped })
}

/// One field of the query's object, as parsedParamsFromXContent's token
/// loop reads it: an object names the field, a value is one of the
/// standard options. The elements of an array are read as if each were
/// the field's value.
fn read_field(p: &mut Params, k: &str, v: &Value) -> Result<(), DslError> {
    match v {
        Value::Object(inner) => {
            if p.field.is_some() {
                return Err(err("parsing_exception", format!("point specified twice. [{k}]")));
            }
            p.field = Some(k.to_string());
            for (ik, iv) in inner {
                read_option(p, ik, iv)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                read_field(p, k, item)?;
            }
            Ok(())
        }
        _ => match k {
            "boost" => {
                p.boost = crate::dsl::boost_value(NAME, v)?;
                Ok(())
            }
            "_name" => {
                p.name = Some(crate::dsl::name_text(NAME, v)?);
                Ok(())
            }
            "ignore_unmapped" => {
                p.ignore_unmapped = crate::geo_query::boolean_value(NAME, v)?;
                Ok(())
            }
            _ => Err(err("parsing_exception", format!("query does not support [{k}]"))),
        },
    }
}

/// One option of the field's object.
fn read_option(p: &mut Params, k: &str, v: &Value) -> Result<(), DslError> {
    match k {
        "relation" => {
            let Some(text) = crate::geo_query::text(v) else {
                return Err(crate::dsl::unsupported(format!("[{NAME}] a [relation] of [{v}] is not supported yet")));
            };
            p.relation = Some(
                ShapeRelation::by_name(&text).ok_or_else(|| err("parsing_exception", format!("Unknown shape operation [{text} ]")))?,
            );
        }
        "shape" => p.shape = parse_shape(v)?,
        "strategy" => {
            let Some(text) = crate::geo_query::text(v) else {
                return Err(crate::dsl::unsupported(format!("[{NAME}] a [strategy] of [{v}] is not supported yet")));
            };
            p.strategy_term = Some(match text.as_str() {
                "term" => true,
                "recursive" => false,
                _ => return Err(iae(format!("Unknown strategy [{text}]"))),
            });
        }
        "indexed_shape" => {
            let Value::Object(lookup) = v else {
                return Err(crate::dsl::unsupported(format!("[{NAME}] an [indexed_shape] of [{v}] is not supported yet")));
            };
            for (lk, lv) in lookup {
                if matches!(lv, Value::Object(_) | Value::Array(_)) {
                    let token = if lv.is_object() { "START_OBJECT" } else { "START_ARRAY" };
                    return Err(err("parsing_exception", format!("unknown token [{token}] after [{lk}]")));
                }
                let text = crate::geo_query::text(lv);
                match lk.as_str() {
                    "id" => p.id = text,
                    "index" => p.index = text,
                    "path" => p.path = text,
                    "routing" => p.routing = text,
                    _ => {}
                }
            }
        }
        _ => return Err(err("parsing_exception", format!("query does not support [{k}]"))),
    }
    Ok(())
}

/// GeometryParser(true, true, true).parse of the `shape` value; a WKT
/// text that does not parse is ParsedGeoShapeQueryParams' IOException over
/// the ParseException.
fn parse_shape(v: &Value) -> Result<Option<Geometry>, DslError> {
    let node = crate::geo_query::node(v)?;
    es_data::geometry::parse_geometry(&node, true, true).map_err(|e| {
        if e.java && e.error_type == "parse_exception" {
            let cause = EsException::from(e.clone());
            let mut io = EsException::new("i_o_exception", format!("java.text.ParseException: {}", e.reason), 500).with_cause(cause);
            io.is_elasticsearch = false;
            return exception(io);
        }
        exception(EsException::from(e))
    })
}

/// A failure that is a whole exception.
fn exception(e: EsException) -> DslError {
    DslError { exception: Some(Box::new(e.clone())), ..err("exception", e.reason) }
}

fn iae(reason: impl Into<String>) -> DslError {
    err("illegal_argument_exception", reason)
}

/// doRewrite's fetch of the indexed shape: a get of the document, then
/// the value at the path in its source, as the fetch walks the source's
/// tokens (None: a query only parsed, whose shard builds it again).
fn indexed_shape(p: &Params, types: &FieldTypes) -> Result<Option<Geometry>, DslError> {
    let FieldTypes::Mapping(m) = types;
    if m.parse_only || m.coordinator {
        return Ok(None);
    }
    let id = p.id.clone().expect("checked by the constructor");
    let key = (p.index.clone().unwrap_or_else(|| DEFAULT_SHAPE_INDEX.to_string()), id.clone(), p.routing.clone());
    let path = p.path.clone().unwrap_or_else(|| DEFAULT_SHAPE_PATH.to_string());
    let source = types.client().document_source(&key).map_err(exception)?;
    let Some(source) = source else {
        return Err(exception(EsException::illegal_argument(format!("Shape with ID [{id}] not found"))));
    };
    if source.is_empty() {
        return Err(exception(EsException::illegal_argument(format!("Shape with ID [{id}] source disabled"))));
    }
    if !crate::source_filter::detected_as_json(&source) {
        return Err(crate::dsl::unsupported(format!(
            "an [indexed_shape] of document [{id}], whose source is not JSON, is not supported yet"
        )));
    }
    let root = es_data::json::parse(&source).map_err(|e| exception(EsException::internal(e.message)))?;
    let Some(value) = find_at_path(&root, &path) else {
        return Err(exception(EsException::illegal_argument(format!("Shape with name [{id}] found but missing {path} field"))));
    };
    match es_data::geometry::parse_geometry(value, true, true) {
        Ok(Some(g)) => Ok(Some(g)),
        // a supplier that gives null: the builder is never rewritten
        Ok(None) => Err(crate::dsl::unsupported("an [indexed_shape] whose value is null is not supported yet")),
        Err(e) => {
            let mut ex = EsException::from(e.clone());
            if e.java && e.error_type == "parse_exception" {
                // the fetch's listener fails with the ParseException itself
                ex.status = 500;
            }
            Err(exception(ex))
        }
    }
}

/// One token of a source, as the fetch's parser reads it; a value's first
/// token carries the value.
enum Tok<'a> {
    Start(&'a es_data::json::Node),
    End,
    Field(&'a str),
    Value(&'a es_data::json::Node),
}

fn tokens<'a>(n: &'a es_data::json::Node, out: &mut Vec<Tok<'a>>) {
    use es_data::json::JVal;
    match &n.val {
        JVal::Obj(fields) => {
            out.push(Tok::Start(n));
            for (k, v) in fields {
                out.push(Tok::Field(k));
                tokens(v, out);
            }
            out.push(Tok::End);
        }
        JVal::Arr(items) => {
            out.push(Tok::Start(n));
            for v in items {
                tokens(v, out);
            }
            out.push(Tok::End);
        }
        _ => out.push(Tok::Value(n)),
    }
}

/// The fetch's walk: field names matched against the path's parts in
/// turn, descending into each match, skipping the other fields' values,
/// until the first end of an object.
fn find_at_path<'a>(root: &'a es_data::json::Node, path: &str) -> Option<&'a es_data::json::Node> {
    // String.split: trailing empty parts dropped
    let mut parts: Vec<&str> = path.split('.').collect();
    while parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    let mut toks = Vec::new();
    tokens(root, &mut toks);
    let mut slot = 0;
    let mut i = 0;
    while i < toks.len() {
        match &toks[i] {
            Tok::End => return None,
            Tok::Field(name) => {
                i += 1;
                if parts.get(slot) == Some(name) {
                    slot += 1;
                    if slot == parts.len() {
                        return match &toks[i] {
                            Tok::Start(n) | Tok::Value(n) => Some(n),
                            _ => None,
                        };
                    }
                } else if let Tok::Start(_) = toks[i] {
                    // skipChildren
                    let mut depth = 0;
                    loop {
                        match toks[i] {
                            Tok::Start(_) => depth += 1,
                            Tok::End => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// doToQuery and buildShapeQuery: the field's checks, then
/// GeoShapeQueryable.geoShapeQuery, in a ConstantScoreQuery.
fn to_query(field_name: &str, relation: ShapeRelation, shape: &Geometry, ignore_unmapped: bool, types: &FieldTypes) -> Result<Query, DslError> {
    let field = crate::geo_query::geo_field_type(NAME, field_name, ignore_unmapped, types, || {
        format!("failed to find type for field [{field_name}]")
    })?;
    let Some(field) = field else { return Ok(Query::MatchNone) };
    let creating = |m: String| creating_failure(&field.name, m);
    let geometries = match to_lat_lon_geometries(shape, relation == ShapeRelation::Within) {
        Ok(g) => g,
        Err(Converted::Refused(m)) => return Err(creating(m)),
        Err(Converted::Failed(e)) => return Err(exception(e)),
    };
    if geometries.is_empty() {
        return Ok(Query::ConstantScore(Box::new(Query::MatchNone)));
    }
    field.check_searchable(types)?;
    // GeoPointScriptFieldType.geoShapeQuery
    if field.runtime {
        let q = crate::runtime_fields::geo_shape_query(&field.name, relation.lucene(), geometries, types)?;
        return Ok(Query::ConstantScore(Box::new(q)));
    }
    // GeoPointFieldType.geoShapeQuery: a point that intersects is a point
    // contained, as Lucene's predicate for INTERSECTS misses points at the
    // largest encoded values
    let lucene_relation = if relation == ShapeRelation::Intersects
        && geometries.len() == 1
        && matches!(geometries[0], LatLonGeometry::Point { .. })
    {
        QueryRelation::Contains
    } else {
        relation.lucene()
    };
    let index = || lucene::new_geometry_query(&field.name, lucene_relation, geometries.clone());
    let dv = || lucene::new_slow_geometry_query(&field.name, lucene_relation, geometries.clone());
    let q = field.query(index, dv).map_err(|m| crate::multi_term::failed(m).with_cause_iae())?;
    Ok(Query::ConstantScore(Box::new(q)))
}

trait WithCauseIae {
    fn with_cause_iae(self) -> DslError;
}

impl WithCauseIae for DslError {
    /// thrown as an IllegalArgumentException
    fn with_cause_iae(self) -> DslError {
        DslError { to_query_cause: Some("illegal_argument_exception"), ..self }
    }
}

/// Why the geometry has no Lucene geometries.
enum Converted {
    /// an IllegalArgumentException's message (reported in a
    /// QueryShardException naming the field)
    Refused(String),
    /// a failure of another type than IllegalArgumentException, which
    /// escapes the QueryShardException (a decomposer's null pointer)
    Failed(EsException),
}

/// LuceneGeometriesUtils.toLatLonGeometry(geometry, true, checker):
/// normalized when it needs it, then each part quantized as the field's
/// values are; a line under WITHIN refused (`within`).
fn to_lat_lon_geometries(geometry: &Geometry, within: bool) -> Result<Vec<LatLonGeometry>, Converted> {
    if geometry.is_empty() {
        return Ok(Vec::new());
    }
    let refused = |e: es_data::document::DocError| Converted::Refused(e.reason);
    let normalized;
    let geometry = if es_data::geometry::needs_normalize(geometry).map_err(refused)? {
        normalized = es_data::geometry::normalize(geometry).map_err(|NormalizeError::Invalid(e)| {
            if e.error_type == "illegal_argument_exception" {
                Converted::Refused(e.reason)
            } else {
                Converted::Failed(EsException::from(e))
            }
        })?;
        &normalized
    } else {
        geometry
    };
    let mut out = Vec::new();
    visit(geometry, within, &mut out).map_err(Converted::Refused)?;
    Ok(out)
}

/// The GeometryVisitor of toLatLonGeometry, the checker called for every
/// geometry it visits.
fn visit(g: &Geometry, within: bool, out: &mut Vec<LatLonGeometry>) -> Result<(), String> {
    let check_line = || if within { Err("found an unsupported shape Line".to_string()) } else { Ok(()) };
    match g {
        Geometry::Circle(c) => {
            if let Some(c) = c {
                out.push(LatLonGeometry::circle(quantize_lat(c.y)?, quantize_lon(c.x)?, c.radius_meters)?);
            }
        }
        Geometry::Collection(v) => {
            for s in v {
                visit(s, within, out)?;
            }
        }
        Geometry::Line(l) => {
            check_line()?;
            if !l.is_empty() {
                out.push(lat_lon_line(l)?);
            }
        }
        Geometry::LinearRing(_) => return Err("Found an unsupported shape LinearRing".into()),
        Geometry::MultiLine(v) => {
            for l in v {
                visit(&Geometry::Line(l.clone()), within, out)?;
            }
        }
        Geometry::MultiPoint(v) => {
            for p in v {
                visit(&Geometry::Point(Some(*p)), within, out)?;
            }
        }
        Geometry::MultiPolygon(v) => {
            for p in v {
                visit(&Geometry::Polygon(p.clone()), within, out)?;
            }
        }
        Geometry::Point(p) => {
            if let Some(p) = p {
                out.push(LatLonGeometry::point(quantize_lat(p.y)?, quantize_lon(p.x)?)?);
            }
        }
        Geometry::Polygon(p) => {
            if !p.is_empty() {
                let mut holes = Vec::with_capacity(p.holes.len());
                for hole in &p.holes {
                    let (lats, lons) = quantized(hole)?;
                    holes.push(lucene::Polygon::new(lats, lons, Vec::new())?);
                }
                let (lats, lons) = quantized(&p.shell)?;
                out.push(LatLonGeometry::Polygon(lucene::Polygon::new(lats, lons, holes)?));
            }
        }
        Geometry::Rectangle(r) => {
            if let Some(r) = r {
                out.push(LatLonGeometry::rectangle(
                    quantize_lat(r.min_y)?,
                    quantize_lat(r.max_y)?,
                    quantize_lon(r.min_x)?,
                    quantize_lon(r.max_x)?,
                )?);
            }
        }
    }
    Ok(())
}

/// quantizeLats then quantizeLons of a line's coordinates
fn quantized(l: &es_data::geometry::Line) -> Result<(Vec<f64>, Vec<f64>), String> {
    let lats = l.y.iter().map(|&v| quantize_lat(v)).collect::<Result<Vec<_>, _>>()?;
    let lons = l.x.iter().map(|&v| quantize_lon(v)).collect::<Result<Vec<_>, _>>()?;
    Ok((lats, lons))
}

fn lat_lon_line(l: &es_data::geometry::Line) -> Result<LatLonGeometry, String> {
    let (lats, lons) = quantized(l)?;
    LatLonGeometry::line(lats, lons)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(s: &str) -> es_data::json::Node {
        es_data::json::parse(s.as_bytes()).unwrap()
    }

    #[test]
    fn the_fetch_walks_the_source_as_its_parser_does() {
        let root = node(r#"{"a":{"x":1},"shape":{"type":"point"},"other":{"deep":"POINT (1 1)"},"num":5}"#);
        assert!(matches!(find_at_path(&root, "shape").map(|n| &n.val), Some(es_data::json::JVal::Obj(_))));
        assert!(matches!(find_at_path(&root, "other.deep").map(|n| &n.val), Some(es_data::json::JVal::Str(_))));
        assert!(find_at_path(&root, "missing").is_none());
        // the end of `other` ends the walk
        assert!(find_at_path(&root, "other.num").is_none());
    }

    #[test]
    fn lines_are_refused_within() {
        let line = es_data::geometry::Line::new(vec![0.0, 1.0], vec![0.0, 1.0], None).unwrap();
        let g = Geometry::MultiLine(vec![line]);
        assert!(matches!(to_lat_lon_geometries(&g, true), Err(Converted::Refused(m)) if m == "found an unsupported shape Line"));
        assert_eq!(to_lat_lon_geometries(&g, false).ok().map(|v| v.len()), Some(1));
    }

    #[test]
    fn relations_by_name() {
        assert_eq!(ShapeRelation::by_name("INTERSECTS"), Some(ShapeRelation::Intersects));
        assert_eq!(ShapeRelation::by_name("bogus"), None);
    }
}
