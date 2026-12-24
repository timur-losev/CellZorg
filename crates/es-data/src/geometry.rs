// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   libs/geo/src/main/java/org/elasticsearch/geometry/{Point,MultiPoint,Line,MultiLine,LinearRing,
//     Polygon,MultiPolygon,Rectangle,Circle,GeometryCollection,ShapeType}.java (constructor
//     checks, hasZ, isEmpty, type names)
//   server/src/main/java/org/elasticsearch/common/geo/GeoJson.java (fromXContent: the
//     geojson ConstructingObjectParser, createGeometry, verifyNulls, parseCoordinates,
//     parseCoordinate, orientationFromString, CoordinateNode)
//   server/src/main/java/org/elasticsearch/common/geo/GeometryParser.java (parse)
//   server/src/main/java/org/elasticsearch/common/geo/GeometryParserFormat.java (geometryFormat)
//   server/src/main/java/org/elasticsearch/common/geo/GeometryNormalizer.java (apply,
//     needsNormalize)
//   server/src/main/java/org/elasticsearch/common/geo/GeoLineDecomposer.java
//   server/src/main/java/org/elasticsearch/common/geo/GeoPolygonDecomposer.java (needsDecomposing)
//   server/src/main/java/org/elasticsearch/common/geo/GeoUtils.java (needsNormalizeLat,
//     needsNormalizeLon)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/ConstructingObjectParser.java and
//     ObjectParser.java (the value types the geojson fields accept, how their failures are
//     wrapped)
//
// Elasticsearch's geometries as a query or a document gives them: GeoJSON
// (an object) or WKT (a string, read by geo.rs). A geometry is built with
// the checks of its class; the GeoJSON parser reports failures as its
// ConstructingObjectParser does (a field's failure inside `[geojson]
// failed to parse field [f]`, the geometry's inside `Failed to build
// [geojson] after last required field arrived`), without positions
// (DIVERGENCES D-0001).

use crate::document::DocError;
use crate::geo_polygon_decomposer::decompose_polygon;
use crate::java_fmt::java_double;
use crate::json::{JVal, Node};

/// A point; `z` NaN when it has none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Point {
    pub fn has_z(&self) -> bool {
        !self.z.is_nan()
    }

    /// Point.equals: Double.compare of each coordinate
    fn java_equals(&self, o: &Point) -> bool {
        java_double_equals(self.x, o.x) && java_double_equals(self.y, o.y) && java_double_equals(self.z, o.z)
    }
}

/// Double.equals and Double.compare == 0: the same bits, every NaN equal.
fn java_double_equals(a: f64, b: f64) -> bool {
    (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits()
}

/// A line or a linear ring (empty: Line.EMPTY).
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub x: Vec<f64>,
    pub y: Vec<f64>,
    pub z: Option<Vec<f64>>,
}

impl Line {
    /// Line(x, y, z): two points at least, z as long as x.
    pub fn new(x: Vec<f64>, y: Vec<f64>, z: Option<Vec<f64>>) -> Result<Line, DocError> {
        if x.len() != y.len() {
            return Err(DocError::iae("x and y must be equal length"));
        }
        if x.len() < 2 {
            return Err(DocError::iae("at least two points in the line is required"));
        }
        if z.as_ref().is_some_and(|z| z.len() != x.len()) {
            return Err(DocError::iae("z and x must be equal length"));
        }
        Ok(Line { x, y, z })
    }

    /// LinearRing(x, y, z): a closed line (coordinates compared with !=,
    /// so a NaN never closes one).
    pub fn ring(x: Vec<f64>, y: Vec<f64>, z: Option<Vec<f64>>) -> Result<Line, DocError> {
        let line = Line::new(x, y, z)?;
        let last = line.x.len() - 1;
        let (x, y) = (&line.x, &line.y);
        let z_differs = line.z.as_ref().is_some_and(|z| z[0] != z[last]);
        if x[0] != x[last] || y[0] != y[last] || z_differs {
            let z = match &line.z {
                Some(z) => format!(" z[0]={} z[{last}]={}", java_double(z[0]), java_double(z[last])),
                None => String::new(),
            };
            return Err(DocError::iae(format!(
                "first and last points of the linear ring must be the same (it must close itself): x[0]={} x[{last}]={} y[0]={} y[{last}]={}{z}",
                java_double(x[0]),
                java_double(x[last]),
                java_double(y[0]),
                java_double(y[last])
            )));
        }
        Ok(line)
    }

    pub fn len(&self) -> usize {
        self.x.len()
    }

    pub fn is_empty(&self) -> bool {
        self.x.is_empty()
    }

    pub fn has_z(&self) -> bool {
        self.z.is_some()
    }
}

/// A polygon: its shell and holes, each a closed ring of four points at
/// least (Polygon.EMPTY: an empty shell).
#[derive(Clone, Debug, PartialEq)]
pub struct Polygon {
    pub shell: Line,
    pub holes: Vec<Line>,
}

impl Polygon {
    /// Polygon(shell, holes): every ring four points at least, the holes
    /// with the shell's dimensions.
    pub fn new(shell: Line, holes: Vec<Line>) -> Result<Polygon, DocError> {
        let check_ring = |ring: &Line| {
            if ring.len() < 4 {
                return Err(DocError::iae("at least 4 polygon points required"));
            }
            Ok(())
        };
        check_ring(&shell)?;
        for hole in &holes {
            if hole.has_z() != shell.has_z() {
                return Err(DocError::iae("holes must have the same number of dimensions as the polygon"));
            }
            check_ring(hole)?;
        }
        Ok(Polygon { shell, holes })
    }

    /// Polygon.EMPTY
    pub fn empty() -> Polygon {
        Polygon { shell: Line { x: Vec::new(), y: Vec::new(), z: None }, holes: Vec::new() }
    }

    pub fn is_empty(&self) -> bool {
        self.shell.is_empty()
    }
}

/// Rectangle(minX, maxX, maxY, minY)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rectangle {
    pub min_x: f64,
    pub max_x: f64,
    pub max_y: f64,
    pub min_y: f64,
}

impl Rectangle {
    pub fn new(min_x: f64, max_x: f64, max_y: f64, min_y: f64) -> Result<Rectangle, DocError> {
        if max_y < min_y {
            return Err(DocError::iae("max y cannot be less than min y"));
        }
        Ok(Rectangle { min_x, max_x, max_y, min_y })
    }
}

/// Circle(x, y, z, radiusMeters)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Circle {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub radius_meters: f64,
}

impl Circle {
    pub fn new(x: f64, y: f64, z: f64, radius_meters: f64) -> Result<Circle, DocError> {
        if radius_meters < 0.0 {
            return Err(DocError::iae(format!("Circle radius [{}] cannot be negative", java_double(radius_meters))));
        }
        Ok(Circle { x, y, z, radius_meters })
    }
}

/// A geometry; None, empty vectors and empty lines and polygons are the
/// classes' EMPTY instances.
#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    Point(Option<Point>),
    MultiPoint(Vec<Point>),
    Line(Line),
    MultiLine(Vec<Line>),
    LinearRing(Line),
    Polygon(Polygon),
    MultiPolygon(Vec<Polygon>),
    Rectangle(Option<Rectangle>),
    Circle(Option<Circle>),
    Collection(Vec<Geometry>),
}

/// WellKnownText.MAX_NESTED_DEPTH
pub const MAX_NESTED_DEPTH: usize = 1000;

impl Geometry {
    /// ShapeType's name
    pub fn type_name(&self) -> &'static str {
        match self {
            Geometry::Point(_) => "POINT",
            Geometry::MultiPoint(_) => "MULTIPOINT",
            Geometry::Line(_) => "LINESTRING",
            Geometry::MultiLine(_) => "MULTILINESTRING",
            Geometry::LinearRing(_) => "LINEARRING",
            Geometry::Polygon(_) => "POLYGON",
            Geometry::MultiPolygon(_) => "MULTIPOLYGON",
            Geometry::Rectangle(_) => "ENVELOPE",
            Geometry::Circle(_) => "CIRCLE",
            Geometry::Collection(_) => "GEOMETRYCOLLECTION",
        }
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Geometry::Point(p) => p.is_none(),
            Geometry::MultiPoint(v) => v.is_empty(),
            Geometry::Line(l) | Geometry::LinearRing(l) => l.is_empty(),
            Geometry::MultiLine(v) => v.is_empty(),
            Geometry::Polygon(p) => p.is_empty(),
            Geometry::MultiPolygon(v) => v.is_empty(),
            Geometry::Rectangle(r) => r.is_none(),
            Geometry::Circle(c) => c.is_none(),
            Geometry::Collection(v) => v.is_empty(),
        }
    }

    pub fn has_z(&self) -> bool {
        match self {
            Geometry::Point(p) => p.is_some_and(|p| p.has_z()),
            Geometry::MultiPoint(v) => v.first().is_some_and(|p| p.has_z()),
            Geometry::Line(l) | Geometry::LinearRing(l) => l.has_z(),
            Geometry::MultiLine(v) => v.first().is_some_and(|l| l.has_z()),
            Geometry::Polygon(p) => p.shell.has_z(),
            Geometry::MultiPolygon(v) => v.first().is_some_and(|p| p.shell.has_z()),
            Geometry::Rectangle(_) => false,
            Geometry::Circle(c) => c.is_some_and(|c| !c.z.is_nan()),
            Geometry::Collection(v) => v.first().is_some_and(|g| g.has_z()),
        }
    }

    /// GeometryCollection.depth: one for a collection of non-collections
    fn depth(&self) -> usize {
        match self {
            Geometry::MultiPoint(_) | Geometry::MultiLine(_) | Geometry::MultiPolygon(_) => 1,
            Geometry::Collection(v) => 1 + v.iter().map(|g| g.depth()).max().unwrap_or(0),
            _ => 0,
        }
    }

    /// GeometryCollection(shapes) (MultiPoint, MultiLine and MultiPolygon
    /// alike): not empty, one dimension count for all, a bounded nesting
    /// depth.
    pub fn collection(shapes: Vec<Geometry>) -> Result<Geometry, DocError> {
        check_collection(&shapes)?;
        let g = Geometry::Collection(shapes);
        if g.depth() > MAX_NESTED_DEPTH {
            return Err(DocError::iae(format!("maximum nested depth of {MAX_NESTED_DEPTH} exceeded")));
        }
        Ok(g)
    }

    pub fn multi_point(points: Vec<Point>) -> Result<Geometry, DocError> {
        check_collection(&points.iter().map(|p| Geometry::Point(Some(*p))).collect::<Vec<_>>())?;
        Ok(Geometry::MultiPoint(points))
    }

    pub fn multi_line(lines: Vec<Line>) -> Result<Geometry, DocError> {
        if lines.is_empty() {
            return Err(DocError::iae("the list of shapes cannot be null or empty"));
        }
        if lines.iter().any(|l| l.has_z() != lines[0].has_z()) {
            return Err(DocError::iae("all elements of the collection should have the same number of dimension"));
        }
        Ok(Geometry::MultiLine(lines))
    }

    pub fn multi_polygon(polygons: Vec<Polygon>) -> Result<Geometry, DocError> {
        if polygons.is_empty() {
            return Err(DocError::iae("the list of shapes cannot be null or empty"));
        }
        if polygons.iter().any(|p| p.shell.has_z() != polygons[0].shell.has_z()) {
            return Err(DocError::iae("all elements of the collection should have the same number of dimension"));
        }
        Ok(Geometry::MultiPolygon(polygons))
    }
}

fn check_collection(shapes: &[Geometry]) -> Result<(), DocError> {
    let Some(first) = shapes.first() else {
        return Err(DocError::iae("the list of shapes cannot be null or empty"));
    };
    if shapes.iter().any(|s| s.has_z() != first.has_z()) {
        return Err(DocError::iae("all elements of the collection should have the same number of dimension"));
    }
    Ok(())
}

// ---------------- GeometryParser ----------------

/// GeometryParser(rightOrientation, coerce, ignoreZValue).parse with
/// StandardValidator (which checks nothing once z values are ignored, as
/// every caller here ignores them): GeoJSON for an object (None for
/// null), WKT for a string. A WKT text that does not parse fails with its
/// java.text.ParseException (`java` set); the callers wrap it as they do.
pub fn parse_geometry(node: &Node, coerce: bool, right_orientation: bool) -> Result<Option<Geometry>, DocError> {
    match &node.val {
        JVal::Null => Ok(None),
        JVal::Obj(_) => parse_geojson(node, coerce, right_orientation, 0).map(Some),
        JVal::Str(s) => crate::geo::parse_wkt_geometry(s, coerce).map(Some),
        _ => Err(parse_exception("shape must be an object consisting of type and coordinates")),
    }
}

/// ElasticsearchParseException
fn parse_exception(reason: impl Into<String>) -> DocError {
    DocError::new("parse_exception", reason)
}

/// ElasticsearchException (its own type name)
fn es_exception(reason: impl Into<String>) -> DocError {
    DocError::new("exception", reason)
}

/// XContentParseException over its cause
fn xcontent(reason: impl Into<String>, cause: DocError) -> DocError {
    DocError { caused_by: Some(Box::new(cause)), ..DocError::new("x_content_parse_exception", reason) }
}

/// The ObjectParser.ValueType a field accepts, by the token it found.
fn wrong_type(field: &str, node: &Node) -> DocError {
    DocError::new("x_content_parse_exception", format!("[geojson] {field} doesn't support values of type: {}", node.val.token_name()))
}

/// The geojson parser's arguments: type, coordinates, geometries,
/// orientation and radius.
#[derive(Default)]
struct Args {
    ty: Option<String>,
    coordinates: Option<CoordinateNode>,
    geometries: Option<Vec<Geometry>>,
    orientation: Option<String>,
    radius: Option<f64>,
}

/// The geojson ConstructingObjectParser over one object: its fields in
/// order (unknown fields ignored), `type` required, then createGeometry.
/// `depth`: how deep in `geometries` the object is.
fn parse_geojson(node: &Node, coerce: bool, right_orientation: bool, depth: usize) -> Result<Geometry, DocError> {
    let JVal::Obj(fields) = &node.val else { unreachable!("an object") };
    let mut args = Args::default();
    let failed = |field: &str, cause: DocError| xcontent(format!("[geojson] failed to parse field [{field}]"), cause);
    for (key, value) in fields {
        match key.as_str() {
            "type" => match &value.val {
                JVal::Str(s) => args.ty = Some(s.clone()),
                _ => return Err(wrong_type("type", value)),
            },
            "coordinates" => match &value.val {
                // ValueType.VALUE_ARRAY: an array or any value token
                JVal::Obj(_) => return Err(wrong_type("coordinates", value)),
                _ => args.coordinates = Some(parse_coordinates(value).map_err(|e| failed("coordinates", e))?),
            },
            "geometries" => {
                // ValueType.OBJECT_ARRAY: an object or an array of them
                let items: Vec<&Node> = match &value.val {
                    JVal::Obj(_) => vec![value],
                    JVal::Arr(items) => items.iter().collect(),
                    _ => return Err(wrong_type("geometries", value)),
                };
                let mut geometries = Vec::with_capacity(items.len());
                for item in items {
                    if !matches!(item.val, JVal::Obj(_)) {
                        return Err(failed(
                            "geometries",
                            DocError::new("parsing_exception", format!("[geojson] expected an object but found {}", item.val.token_name())),
                        ));
                    }
                    if depth + 1 > MAX_NESTED_DEPTH {
                        return Err(failed("geometries", DocError::iae(format!("maximum nested depth of {MAX_NESTED_DEPTH} exceeded"))));
                    }
                    geometries.push(parse_geojson(item, coerce, right_orientation, depth + 1).map_err(|e| failed("geometries", e))?);
                }
                args.geometries = Some(geometries);
            }
            "orientation" => match &value.val {
                JVal::Str(s) => args.orientation = Some(s.clone()),
                _ => return Err(wrong_type("orientation", value)),
            },
            "radius" => match &value.val {
                JVal::Str(s) => {
                    // DistanceUnit.Distance.parseDistance, in meters
                    let meters = crate::geo::parse_distance_meters(s).map_err(|e| {
                        let reason = match e {
                            crate::java_fmt::JavaNumberError::Format(m) | crate::java_fmt::JavaNumberError::Unsupported(m) => m,
                        };
                        failed("radius", DocError { java: true, ..DocError::new("number_format_exception", reason) })
                    })?;
                    args.radius = Some(meters);
                }
                _ => return Err(wrong_type("radius", value)),
            },
            _ => {}
        }
    }
    let Some(ty) = args.ty.take() else { return Err(DocError::iae("Required [type]")) };
    create_geometry(&ty, args, coerce, right_orientation)
        .map_err(|e| DocError { caused_by: Some(Box::new(e)), ..DocError::new("x_content_parse_exception", "Failed to build [geojson] after last required field arrived") })
}

/// GeoJson.createGeometry
fn create_geometry(ty: &str, args: Args, coerce: bool, default_orientation: bool) -> Result<Geometry, DocError> {
    let orientation = match &args.orientation {
        None => None,
        Some(o) => Some(match o.to_lowercase().as_str() {
            "right" | "counterclockwise" | "ccw" => true,
            "left" | "clockwise" | "cw" => false,
            other => return Err(DocError::iae(format!("Unknown orientation [{other}]"))),
        }),
    };
    let shape_type = if ty.eq_ignore_ascii_case("bbox") {
        "ENVELOPE".to_string()
    } else {
        // ShapeType.forName: valueOf of the upper-cased name
        let upper = ty.to_uppercase();
        const NAMES: [&str; 10] = [
            "POINT", "MULTIPOINT", "LINESTRING", "MULTILINESTRING", "POLYGON", "MULTIPOLYGON", "GEOMETRYCOLLECTION", "LINEARRING",
            "ENVELOPE", "CIRCLE",
        ];
        if !NAMES.contains(&upper.as_str()) {
            return Err(DocError::iae(format!("No enum constant org.elasticsearch.geometry.ShapeType.{upper}")));
        }
        upper
    };
    let verify_nulls = |geometries: bool, orientation: bool, radius: bool| {
        if geometries && args.geometries.is_some() {
            return Err(parse_exception(format!("parameter geometries is not supported for type {ty}")));
        }
        if orientation && args.orientation.is_some() {
            return Err(parse_exception(format!("parameter orientation is not supported for type {ty}")));
        }
        if radius && args.radius.is_some() {
            return Err(parse_exception(format!("parameter radius is not supported for type {ty}")));
        }
        Ok(())
    };
    if shape_type == "GEOMETRYCOLLECTION" {
        let Some(geometries) = args.geometries.clone() else { return Err(parse_exception("geometries not included")) };
        if args.coordinates.is_some() {
            return Err(parse_exception(format!("parameter coordinates is not supported for type {ty}")));
        }
        verify_nulls(false, true, true)?;
        return Geometry::collection(geometries);
    }
    let Some(coordinates) = &args.coordinates else { return Err(parse_exception("coordinates not included")) };
    match shape_type.as_str() {
        "CIRCLE" => {
            let Some(radius) = args.radius else { return Err(parse_exception("radius is not specified")) };
            verify_nulls(true, true, false)?;
            let p = coordinates.as_point()?;
            Ok(Geometry::Circle(Some(Circle::new(p.x, p.y, p.z, radius)?)))
        }
        "POINT" => {
            verify_nulls(true, true, true)?;
            Ok(Geometry::Point(Some(coordinates.as_point()?)))
        }
        "MULTIPOINT" => {
            verify_nulls(true, true, true)?;
            Geometry::multi_point(coordinates.as_multi_point()?)
        }
        "LINESTRING" => {
            verify_nulls(true, true, true)?;
            Ok(Geometry::Line(coordinates.as_line_string(coerce)?))
        }
        "MULTILINESTRING" => {
            verify_nulls(true, true, true)?;
            let lines = coordinates.children()?.iter().map(|c| c.as_line_string(coerce)).collect::<Result<Vec<_>, _>>()?;
            Geometry::multi_line(lines)
        }
        "POLYGON" => {
            verify_nulls(true, false, true)?;
            Ok(Geometry::Polygon(coordinates.as_polygon(orientation.unwrap_or(default_orientation), coerce)?))
        }
        "MULTIPOLYGON" => {
            verify_nulls(true, false, true)?;
            let orientation = orientation.unwrap_or(default_orientation);
            let polygons = coordinates.children()?.iter().map(|c| c.as_polygon(orientation, coerce)).collect::<Result<Vec<_>, _>>()?;
            Geometry::multi_polygon(polygons)
        }
        "ENVELOPE" => {
            verify_nulls(true, true, true)?;
            Ok(Geometry::Rectangle(Some(coordinates.as_rectangle()?)))
        }
        _ => Err(parse_exception(format!("unsupported shape type {ty}"))),
    }
}

/// GeoJson.CoordinateNode: a coordinate or a list of nodes.
#[derive(Debug)]
enum CoordinateNode {
    Coordinate(Point),
    List(Vec<CoordinateNode>),
}

impl CoordinateNode {
    fn num_dimensions(&self) -> Result<usize, DocError> {
        match self {
            CoordinateNode::Coordinate(p) => Ok(if p.has_z() { 3 } else { 2 }),
            CoordinateNode::List(v) => match v.first() {
                None => Err(es_exception("attempting to get number of dimensions on an empty coordinate node")),
                Some(first) => first.num_dimensions(),
            },
        }
    }

    fn as_point(&self) -> Result<Point, DocError> {
        match self {
            CoordinateNode::Coordinate(p) => Ok(*p),
            CoordinateNode::List(_) => Err(es_exception("expected a single points but got a list")),
        }
    }

    fn children(&self) -> Result<&[CoordinateNode], DocError> {
        match self {
            CoordinateNode::Coordinate(_) => Err(es_exception("expected a list of points but got a point")),
            CoordinateNode::List(v) => Ok(v),
        }
    }

    fn as_multi_point(&self) -> Result<Vec<Point>, DocError> {
        self.children()?.iter().map(|c| c.as_point()).collect()
    }

    /// asLineComponents: the points in order (reversed for a left-handed
    /// ring), closed when coerce asks for it.
    fn as_line_components(&self, orientation: bool, coerce: bool, close: bool) -> Result<(Vec<f64>, Vec<f64>, Option<Vec<f64>>), DocError> {
        let children = self.children()?;
        if children.len() < 2 {
            return Err(es_exception("not enough points to build a line"));
        }
        let first = children[0].as_point()?;
        let needs_closing = close && coerce && !first.java_equals(&children[children.len() - 1].as_point()?);
        let three = self.num_dimensions()? == 3;
        let mut points = children.iter().map(|c| c.as_point()).collect::<Result<Vec<_>, _>>()?;
        if !orientation {
            points.reverse();
        }
        if needs_closing {
            points.push(points[0]);
        }
        let x = points.iter().map(|p| p.x).collect();
        let y = points.iter().map(|p| p.y).collect();
        let z = three.then(|| points.iter().map(|p| p.z).collect());
        Ok((x, y, z))
    }

    fn as_line_string(&self, coerce: bool) -> Result<Line, DocError> {
        let (x, y, z) = self.as_line_components(true, coerce, false)?;
        Line::new(x, y, z)
    }

    fn as_linear_ring(&self, orientation: bool, coerce: bool) -> Result<Line, DocError> {
        let (x, y, z) = self.as_line_components(orientation, coerce, true)?;
        Line::ring(x, y, z)
    }

    fn as_polygon(&self, orientation: bool, coerce: bool) -> Result<Polygon, DocError> {
        let mut rings = self.children()?.iter().map(|c| c.as_linear_ring(orientation, coerce)).collect::<Result<Vec<_>, _>>()?;
        if rings.is_empty() {
            // lines.get(0) of an empty list
            return Err(DocError {
                java: true,
                ..DocError::new("index_out_of_bounds_exception", "Index 0 out of bounds for length 0")
            });
        }
        let shell = rings.remove(0);
        Polygon::new(shell, rings)
    }

    fn as_rectangle(&self) -> Result<Rectangle, DocError> {
        let n = match self {
            CoordinateNode::List(v) => v.len(),
            // children.size() of a coordinate's null children
            CoordinateNode::Coordinate(_) => {
                return Err(DocError { java: true, ..DocError::new("null_pointer_exception", "Cannot invoke \"java.util.List.size()\" because \"this.children\" is null") });
            }
        };
        if n != 2 {
            return Err(parse_exception(format!(
                "invalid number of points [{n}] provided for geo_shape [ENVELOPE] when expecting an array of 2 coordinates"
            )));
        }
        let children = self.children()?;
        let (ul, lr) = (children[0].corner()?, children[1].corner()?);
        Rectangle::new(ul.x, lr.x, ul.y, lr.y)
    }

    /// a corner's `coordinate` field (null for a list)
    fn corner(&self) -> Result<Point, DocError> {
        match self {
            CoordinateNode::Coordinate(p) => Ok(*p),
            CoordinateNode::List(_) => Err(DocError {
                java: true,
                ..DocError::new("null_pointer_exception", "Cannot invoke \"org.elasticsearch.geometry.Point.getX()\" because \"uL\" is null")
            }),
        }
    }
}

/// The tokens GeoJson.parseCoordinates reads: those of the coordinates
/// value, then whatever follows it in the object (here one token that is
/// no number and no array).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok {
    StartArray,
    EndArray,
    Null,
    Number(f64),
    Other,
}

fn flatten(node: &Node, out: &mut Vec<Tok>) {
    match &node.val {
        JVal::Arr(items) => {
            out.push(Tok::StartArray);
            for item in items {
                flatten(item, out);
            }
            out.push(Tok::EndArray);
        }
        JVal::Null => out.push(Tok::Null),
        JVal::Num { raw, .. } => out.push(Tok::Number(crate::java_fmt::java_parse_double(raw).unwrap_or(f64::NAN))),
        _ => out.push(Tok::Other),
    }
}

/// GeoJson.parseCoordinates over the field's value (the parser on its
/// first token).
fn parse_coordinates(node: &Node) -> Result<CoordinateNode, DocError> {
    let mut tokens = Vec::new();
    flatten(node, &mut tokens);
    tokens.push(Tok::Other);
    let mut cursor = Cursor { tokens, pos: 0 };
    parse_coordinates_at(&mut cursor)
}

struct Cursor {
    tokens: Vec<Tok>,
    pos: usize,
}

impl Cursor {
    fn current(&self) -> Tok {
        self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn next(&mut self) -> Tok {
        self.pos += 1;
        self.current()
    }
}

/// parseCoordinates: a coordinate for a value token, else a list up to its
/// END_ARRAY, each node with the first one's dimensions.
/// JVM artifact: the recursion as deep as the arrays nest - bounded here
/// by the JSON reader's depth limit, which the request body already met.
fn parse_coordinates_at(c: &mut Cursor) -> Result<CoordinateNode, DocError> {
    let mut token = c.next();
    match token {
        Tok::Null => return Err(DocError::iae("coordinates cannot contain NULL values)")),
        Tok::StartArray | Tok::EndArray => {}
        _ => return parse_coordinate(c).map(CoordinateNode::Coordinate),
    }
    let mut nodes: Vec<CoordinateNode> = Vec::new();
    while token != Tok::EndArray {
        if c.pos >= c.tokens.len() - 1 {
            // read past the object: Jackson's end of input
            return Err(parse_exception("geo coordinates must be numbers"));
        }
        let node = parse_coordinates_at(c)?;
        if let Some(first) = nodes.first() {
            if first.num_dimensions()? != node.num_dimensions()? {
                return Err(parse_exception("Exception parsing coordinates: number of dimensions do not match"));
            }
        }
        nodes.push(node);
        token = c.next();
    }
    Ok(CoordinateNode::List(nodes))
}

/// parseCoordinate: two or three numbers.
fn parse_coordinate(c: &mut Cursor) -> Result<Point, DocError> {
    let Tok::Number(lon) = c.current() else { return Err(parse_exception("geo coordinates must be numbers")) };
    let Tok::Number(lat) = c.next() else { return Err(parse_exception("geo coordinates must be numbers")) };
    let mut alt = f64::NAN;
    if let Tok::Number(z) = c.next() {
        alt = z;
        c.next();
    }
    if let Tok::Number(_) = c.current() {
        return Err(parse_exception("geo coordinates greater than 3 dimensions are not supported"));
    }
    Ok(Point { x: lon, y: lat, z: alt })
}

// ---------------- GeometryNormalizer ----------------

/// GeoUtils.needsNormalizeLat
fn needs_normalize_lat(lat: f64) -> bool {
    lat > 90.0 || lat < -90.0
}

/// GeoUtils.needsNormalizeLon
fn needs_normalize_lon(lon: f64) -> bool {
    lon > 180.0 || lon < -180.0
}

/// GeoPolygonDecomposer.DATELINE
const DATELINE: f64 = 180.0;

/// GeometryNormalizer.needsNormalize (any orientation: it is not read)
pub fn needs_normalize(g: &Geometry) -> Result<bool, DocError> {
    Ok(match g {
        Geometry::Circle(None) => false,
        Geometry::Circle(Some(c)) => needs_normalize_lat(c.y) || needs_normalize_lon(c.x),
        Geometry::Collection(v) => {
            for s in v {
                if needs_normalize(s)? {
                    return Ok(true);
                }
            }
            false
        }
        Geometry::Line(l) => line_needs_decomposing(l),
        Geometry::LinearRing(_) => return Err(DocError::iae("invalid shape type found [LinearRing]")),
        Geometry::MultiLine(v) => v.iter().any(line_needs_decomposing),
        Geometry::MultiPoint(v) => v.iter().any(|p| needs_normalize_lat(p.y) || needs_normalize_lon(p.x)),
        Geometry::MultiPolygon(v) => v.iter().any(polygon_needs_decomposing),
        Geometry::Point(p) => p.is_some_and(|p| needs_normalize_lat(p.y) || needs_normalize_lon(p.x)),
        Geometry::Polygon(p) => polygon_needs_decomposing(p),
        // TODO in Elasticsearch: rectangles over the dateline
        Geometry::Rectangle(_) => false,
    })
}

/// GeoLineDecomposer.needsDecomposing
fn line_needs_decomposing(line: &Line) -> bool {
    (0..line.len()).any(|i| needs_normalize_lat(line.y[i]) || needs_normalize_lon(line.x[i]))
}

/// GeoPolygonDecomposer.needsDecomposing: a coordinate out of range, or
/// a shell wider than a hemisphere but not exactly two.
fn polygon_needs_decomposing(polygon: &Polygon) -> bool {
    let ring = &polygon.shell;
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    for i in 0..ring.len() {
        if needs_normalize_lat(ring.y[i]) || needs_normalize_lon(ring.x[i]) {
            return true;
        }
        min_x = min_x.min(ring.x[i]);
        max_x = max_x.max(ring.x[i]);
    }
    let rng = max_x - min_x;
    rng > DATELINE && rng != 2.0 * DATELINE
}

/// GeometryNormalizer.apply with Orientation.CCW (the orientation
/// LuceneGeometriesUtils normalizes with): points and circles normalized,
/// lines and polygons split at the dateline, collections flattened by one
/// level.
pub fn normalize(g: &Geometry) -> Result<Geometry, NormalizeError> {
    Ok(match g {
        Geometry::Circle(None) => Geometry::Collection(Vec::new()),
        Geometry::Circle(Some(c)) => {
            let (x, y) = normalize_lon_lat(c.x, c.y);
            Geometry::Circle(Some(Circle { x, y, z: f64::NAN, radius_meters: c.radius_meters }))
        }
        Geometry::Collection(v) => {
            let mut shapes = Vec::with_capacity(v.len());
            for s in v {
                let n = normalize(s)?;
                if !n.is_empty() {
                    shapes.push(n);
                }
            }
            if v.is_empty() {
                Geometry::Collection(Vec::new())
            } else if shapes.len() == 1 {
                shapes.pop().expect("one shape")
            } else {
                Geometry::collection(shapes).map_err(NormalizeError::Invalid)?
            }
        }
        Geometry::Line(l) => {
            let mut lines = Vec::new();
            decompose_line(l, &mut lines).map_err(NormalizeError::Invalid)?;
            lines_geometry(lines, Geometry::Line)
        }
        Geometry::LinearRing(_) => return Err(NormalizeError::Invalid(DocError::iae("invalid shape type found [LinearRing]"))),
        Geometry::MultiLine(v) => {
            let mut lines = Vec::new();
            for l in v {
                decompose_line(l, &mut lines).map_err(NormalizeError::Invalid)?;
            }
            lines_geometry(lines, |_| Geometry::MultiLine(Vec::new()))
        }
        Geometry::MultiPoint(v) => match v.len() {
            0 => Geometry::MultiPoint(Vec::new()),
            1 => normalize(&Geometry::Point(Some(v[0])))?,
            _ => Geometry::MultiPoint(
                v.iter()
                    .map(|p| {
                        let (x, y) = normalize_lon_lat(p.x, p.y);
                        Point { x, y, z: f64::NAN }
                    })
                    .collect(),
            ),
        },
        Geometry::MultiPolygon(v) => {
            let mut polygons = Vec::new();
            for p in v {
                decompose_polygon(p, true, &mut polygons).map_err(NormalizeError::Invalid)?;
            }
            polygons_geometry(polygons, Geometry::MultiPolygon(Vec::new()))
        }
        Geometry::Polygon(p) => {
            let mut polygons = Vec::new();
            decompose_polygon(p, true, &mut polygons).map_err(NormalizeError::Invalid)?;
            polygons_geometry(polygons, Geometry::Polygon(Polygon::empty()))
        }
        Geometry::Point(None) => {
            // new Point(normalized x, y) of Point.EMPTY's coordinates
            let (x, y) = normalize_lon_lat(0.0, 0.0);
            Geometry::Point(Some(Point { x, y, z: f64::NAN }))
        }
        Geometry::Point(Some(p)) => {
            let (x, y) = normalize_lon_lat(p.x, p.y);
            Geometry::Point(Some(Point { x, y, z: f64::NAN }))
        }
        Geometry::Rectangle(r) => Geometry::Rectangle(*r),
    })
}

/// Why a geometry was not normalized.
#[derive(Debug)]
pub enum NormalizeError {
    /// a geometry its classes refuse
    Invalid(DocError),
}

/// The decomposed polygons as one geometry: `empty` for none, the one
/// polygon, or a MultiPolygon.
fn polygons_geometry(mut polygons: Vec<Polygon>, empty: Geometry) -> Geometry {
    match polygons.len() {
        0 => empty,
        1 => Geometry::Polygon(polygons.pop().expect("one polygon")),
        _ => Geometry::MultiPolygon(polygons),
    }
}

/// The decomposed lines as one geometry: none, one line, or a MultiLine.
fn lines_geometry(mut lines: Vec<Line>, empty: impl Fn(Line) -> Geometry) -> Geometry {
    match lines.len() {
        0 => empty(Line { x: Vec::new(), y: Vec::new(), z: None }),
        1 => Geometry::Line(lines.pop().expect("one line")),
        _ => Geometry::MultiLine(lines),
    }
}

/// GeoUtils.normalizePoint(lonLat): both coordinates
fn normalize_lon_lat(x: f64, y: f64) -> (f64, f64) {
    let p = crate::geo::normalize_point(crate::geo::GeoPoint { lat: y, lon: x });
    (p.lon, p.lat)
}

/// GeoLineDecomposer.decomposeLine: latitudes normalized (the longitudes
/// stay as they are), then the line split where it crosses the dateline.
fn decompose_line(line: &Line, collector: &mut Vec<Line>) -> Result<(), DocError> {
    if line.is_empty() {
        return Ok(());
    }
    let mut lons = Vec::with_capacity(line.len());
    let mut lats = Vec::with_capacity(line.len());
    for i in 0..line.len() {
        let p = crate::geo::normalize_point_with(crate::geo::GeoPoint { lat: line.y[i], lon: line.x[i] }, true, false);
        lons.push(p.lon);
        lats.push(p.lat);
    }
    decompose(lons, lats, collector)
}

/// GeoLineDecomposer.decompose
fn decompose(mut lons: Vec<f64>, mut lats: Vec<f64>, collector: &mut Vec<Line>) -> Result<(), DocError> {
    let mut offset = 0;
    let mut shift = 0.0;
    let mut i = 1;
    // dateline crossings for the current segment; a line crosses it once,
    // the bound guards against effectively endless loops
    let mut segment_crossings = 0;
    let line = |x: Vec<f64>, y: Vec<f64>| Line::new(x, y, None);
    while i < lons.len() {
        // where the line goes: east (1), west (-1), or north or south (0)
        let direction = java_compare(lons[i], lons[i - 1]);
        let new_shift = calculate_shift(lons[i - 1], direction < 0);
        // first point lon + shift is always between -180.0 and +180.0
        if i - offset > 1 && new_shift != shift {
            // jumping over the anti-meridian: a new segment starts
            let mut part_lons = lons[offset..i].to_vec();
            let part_lats = lats[offset..i].to_vec();
            perform_shift(shift, &mut part_lons);
            shift = new_shift;
            offset = i - 1;
            collector.push(line(part_lons, part_lats)?);
        } else {
            // does the new point cross the anti-meridian?
            shift = new_shift;
            let t = intersection(lons[i - 1] + shift, lons[i] + shift);
            if !t.is_nan() {
                segment_crossings += 1;
                if segment_crossings > 10_000 {
                    return Err(DocError::iae(format!(
                        "Longitude value [{}] is out of valid range for geo_shape; consider normalizing coordinates to [-180, 180]",
                        java_double(lons[i])
                    )));
                }
                // found the crossing: the segments so far are one line
                let mut part_lons = lons[offset..=i].to_vec();
                let mut part_lats = lats[offset..=i].to_vec();
                let end_lon = (if direction > 0 { DATELINE } else { -DATELINE }) - shift;
                let end_lat = lats[i - 1] + (lats[i] - lats[i - 1]) * t;
                lons[i - 1] = end_lon;
                lats[i - 1] = end_lat;
                let last = part_lons.len() - 1;
                part_lons[last] = end_lon;
                part_lats[last] = end_lat;
                perform_shift(shift, &mut part_lons);
                offset = i - 1;
                collector.push(line(part_lons, part_lats)?);
            } else {
                // no crossing: go on
                segment_crossings = 0;
                i += 1;
            }
        }
    }
    if offset == 0 {
        perform_shift(shift, &mut lons);
        collector.push(line(lons, lats)?);
    } else if offset < lons.len() - 1 {
        let mut part_lons = lons[offset..].to_vec();
        let part_lats = lats[offset..].to_vec();
        perform_shift(shift, &mut part_lons);
        collector.push(line(part_lons, part_lats)?);
    }
    Ok(())
}

/// Double.compare's sign
fn java_compare(a: f64, b: f64) -> i32 {
    match a.total_cmp(&b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

fn perform_shift(shift: f64, lons: &mut [f64]) {
    if shift != 0.0 {
        for lon in lons {
            *lon += shift;
        }
    }
}

/// GeoLineDecomposer.calculateShift
fn calculate_shift(lon: f64, include_180: bool) -> f64 {
    let normalized = crate::geo::centered_modulus(lon, 360.0);
    // Math.round: half up
    let mut shift = (normalized - lon + 0.5).floor();
    if !include_180 && normalized == 180.0 {
        shift -= 360.0;
    }
    shift
}

/// GeoLineDecomposer.intersection: where the segment crosses the
/// dateline, as a fraction of it (NaN: it does not).
fn intersection(p1x: f64, p2x: f64) -> f64 {
    if p1x == p2x {
        return f64::NAN;
    }
    let t = ((if p1x < p2x { DATELINE } else { -DATELINE }) - p1x) / (p2x - p1x);
    if t >= 1.0 || t <= 0.0 {
        f64::NAN
    } else {
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geojson(s: &str) -> Result<Option<Geometry>, DocError> {
        parse_geometry(&crate::json::parse(s.as_bytes()).unwrap(), true, true)
    }

    fn chain(e: &DocError) -> Vec<(String, String)> {
        let mut out = vec![(e.error_type.clone(), e.reason.clone())];
        let mut c = &e.caused_by;
        while let Some(x) = c {
            out.push((x.error_type.clone(), x.reason.clone()));
            c = &x.caused_by;
        }
        out
    }

    #[test]
    fn parses_geojson_shapes() {
        let g = geojson(r#"{"type":"envelope","coordinates":[[0,50],[4,45]]}"#).unwrap().unwrap();
        assert_eq!(g, Geometry::Rectangle(Some(Rectangle { min_x: 0.0, max_x: 4.0, max_y: 50.0, min_y: 45.0 })));
        let g = geojson(r#"{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1]]]}"#).unwrap().unwrap();
        let Geometry::Polygon(p) = g else { panic!() };
        assert_eq!(p.shell.x, vec![0.0, 1.0, 1.0, 0.0, 0.0]);
        let g = geojson(r#"{"type":"polygon","orientation":"cw","coordinates":[[[0,0],[1,0],[1,1],[0,0]]]}"#).unwrap().unwrap();
        let Geometry::Polygon(p) = g else { panic!() };
        assert_eq!(p.shell.x, vec![0.0, 1.0, 1.0, 0.0]);
        assert_eq!(p.shell.y, vec![0.0, 1.0, 0.0, 0.0]);
        let g = geojson(r#"{"type":"circle","coordinates":[1,2],"radius":"1km"}"#).unwrap().unwrap();
        let Geometry::Circle(Some(c)) = g else { panic!("{g:?}") };
        assert_eq!((c.x, c.y, c.radius_meters, c.z.is_nan()), (1.0, 2.0, 1000.0, true));
        assert_eq!(geojson("null").unwrap(), None);
    }

    #[test]
    fn geojson_failures_are_wrapped_as_the_parser_does() {
        let e = geojson(r#"{"type":"point","coordinates":[1,null]}"#).unwrap_err();
        assert_eq!(
            chain(&e),
            vec![
                ("x_content_parse_exception".into(), "[geojson] failed to parse field [coordinates]".into()),
                ("parse_exception".into(), "geo coordinates must be numbers".into())
            ]
        );
        let e = geojson(r#"{"type":"envelope","coordinates":[[0,0],[1,1]]}"#).unwrap_err();
        assert_eq!(chain(&e)[1], ("illegal_argument_exception".into(), "max y cannot be less than min y".into()));
        let e = geojson(r#"{"type":"foo","coordinates":[1,1]}"#).unwrap_err();
        assert_eq!(chain(&e)[1].1, "No enum constant org.elasticsearch.geometry.ShapeType.FOO");
        let e = geojson(r#"{"coordinates":[1,1]}"#).unwrap_err();
        assert_eq!(chain(&e), vec![("illegal_argument_exception".into(), "Required [type]".into())]);
        let e = geojson(r#"{"type":5}"#).unwrap_err();
        assert_eq!(e.reason, "[geojson] type doesn't support values of type: VALUE_NUMBER");
        let e = geojson(r#"{"type":"point","coordinates":5}"#).unwrap_err();
        assert_eq!(chain(&e)[1].1, "geo coordinates must be numbers");
        let e = geojson(r#"{"type":"point","coordinates":[]}"#).unwrap_err();
        assert_eq!(chain(&e)[1], ("exception".into(), "expected a single points but got a list".into()));
        let e = geojson(r#"{"type":"multipoint","coordinates":[]}"#).unwrap_err();
        assert_eq!(chain(&e)[1].1, "the list of shapes cannot be null or empty");
        let e = geojson(r#"{"type":"polygon","coordinates":[[[0,0],[1,0],[1,1,3],[0,0]]]}"#).unwrap_err();
        assert_eq!(chain(&e)[1].1, "Exception parsing coordinates: number of dimensions do not match");
        let e = geojson(r#"{"type":"circle","coordinates":[1,1],"radius":"bogus"}"#).unwrap_err();
        assert_eq!(chain(&e)[1], ("number_format_exception".into(), "For input string: \"bogus\"".into()));
        let e = geojson("5").unwrap_err();
        assert_eq!(e.reason, "shape must be an object consisting of type and coordinates");
    }

    #[test]
    fn lines_split_at_the_dateline() {
        let line = Line::new(vec![170.0, 190.0], vec![10.0, 10.0], None).unwrap();
        let g = normalize(&Geometry::Line(line)).unwrap();
        let Geometry::MultiLine(lines) = g else { panic!("{g:?}") };
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].x, vec![170.0, 180.0]);
        assert_eq!(lines[1].x, vec![-180.0, -170.0]);
        assert!(needs_normalize(&Geometry::Point(Some(Point { x: 190.0, y: 5.0, z: f64::NAN }))).unwrap());
    }
}
