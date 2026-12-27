// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2 (sources listed below)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
// Sources, under lucene/core/src/java/org/apache/lucene/:
//   geo/{Point,Line,Polygon,Rectangle}.java (constructor checks, toString)
//   geo/LatLonGeometry.java (create)
//   geo/Component2D.java (WithinRelation)
//   geo/Rectangle2D.java (contains, relate, withinPoint, create)
//   geo/Point2D.java (contains, relate, withinPoint, create)
//   geo/Line2D.java (contains, relate, withinPoint)
//   geo/Polygon2D.java (contains, relate, withinPoint, numberOfCorners, create)
//   geo/EdgeTree.java (contains, containsPnPoly, isPointOnLine, crossesBox,
//     createTree)
//   geo/ComponentTree.java (contains, relate, withinPoint, create, createTree)
//   geo/Circle2D.java (withinPoint)
//   geo/GeoUtils.java (orient, lineCrossesLine, lineCrossesLineWithBoundary)
//   geo/GeoEncodingUtils.java (createComponentPredicate)
//   document/ShapeField.java (QueryRelation)
//   document/LatLonPoint.java (newGeometryQuery, makeContainsGeometryQuery)
//   document/LatLonPointQuery.java (validateGeometry, the spatial visitor's
//     intersects, within and contains, toString)
//   document/SpatialQuery.java (the per-relation leaf predicates and how
//     the scorers combine a document's values)
//   document/LatLonDocValuesField.java (newSlowGeometryQuery)
//   document/LatLonDocValuesQuery.java (constructor checks, intersects,
//     within, disjoint, contains, toString)
//
// Queries over a LatLonPoint field for any LatLonGeometry and any
// relation, as LatLonPoint (points) and LatLonDocValuesField (doc values)
// build them. Only points are ever tested against the geometries here, so
// the Component2D methods that relate lines and triangles (used by shape
// fields) are not ported.
//
// The points query walks the BKD tree and decides whole cells by their
// relation to the geometry; a cell inside it passes every point the
// per-point predicate would pass, so here every point is tested alone,
// and a document's values are combined as SpatialQuery's scorers combine
// them: INTERSECTS, any value inside; WITHIN, every value inside;
// DISJOINT, no value inside; CONTAINS, some value on the query point.
// JVM artifact: the tree walk and its dense and sparse bit sets - a
// traversal for speed, replaced by testing every value.

use crate::explain::java_double;
use crate::geo_encoding::{check_latitude, check_longitude, decode_latitude, decode_longitude, encode_latitude, encode_longitude};
use crate::lat_lon_query::{
    check_circle, check_rectangle, contains_point, disjoint, encode_latitude_ceil, encode_longitude_ceil, sortable_bytes_to_int, within, Grid,
    HaversinCircle, LatLonQuery, Relation,
};
use crate::reader::BoxErr;
use crate::search::{Matches, Query};
use std::collections::BTreeMap;

/// ShapeField.QueryRelation
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryRelation {
    Intersects,
    Within,
    Disjoint,
    Contains,
}

impl QueryRelation {
    /// the enum constant's name
    pub fn name(self) -> &'static str {
        match self {
            QueryRelation::Intersects => "INTERSECTS",
            QueryRelation::Within => "WITHIN",
            QueryRelation::Disjoint => "DISJOINT",
            QueryRelation::Contains => "CONTAINS",
        }
    }
}

/// geo.Polygon: a closed shell of at least four points and its holes
/// (which have none of their own).
#[derive(Clone, Debug, PartialEq)]
pub struct Polygon {
    lats: Vec<f64>,
    lons: Vec<f64>,
    holes: Vec<Polygon>,
    min_lat: f64,
    max_lat: f64,
    min_lon: f64,
    max_lon: f64,
}

impl Polygon {
    /// The Polygon constructor's checks; the bounds come from every point
    /// but the closing one.
    pub fn new(lats: Vec<f64>, lons: Vec<f64>, holes: Vec<Polygon>) -> Result<Polygon, String> {
        if lats.len() != lons.len() {
            return Err("polyLats and polyLons must be equal length".into());
        }
        if lats.len() < 4 {
            return Err("at least 4 polygon points required".into());
        }
        let last = lats.len() - 1;
        if lats[0] != lats[last] {
            return Err(format!(
                "first and last points of the polygon must be the same (it must close itself): polyLats[0]={} polyLats[{last}]={}",
                java_double(lats[0]),
                java_double(lats[last])
            ));
        }
        if lons[0] != lons[last] {
            return Err(format!(
                "first and last points of the polygon must be the same (it must close itself): polyLons[0]={} polyLons[{last}]={}",
                java_double(lons[0]),
                java_double(lons[last])
            ));
        }
        for i in 0..lats.len() {
            check_latitude(lats[i])?;
            check_longitude(lons[i])?;
        }
        if holes.iter().any(|h| !h.holes.is_empty()) {
            return Err("holes may not contain holes: polygons may not nest.".into());
        }
        let (mut min_lat, mut max_lat, mut min_lon, mut max_lon) = (lats[0], lats[0], lons[0], lons[0]);
        for i in 1..last {
            min_lat = min_lat.min(lats[i]);
            max_lat = max_lat.max(lats[i]);
            min_lon = min_lon.min(lons[i]);
            max_lon = max_lon.max(lons[i]);
        }
        Ok(Polygon { lats, lons, holes, min_lat, max_lat, min_lon, max_lon })
    }

    /// Polygon.toString
    fn render(&self) -> String {
        let mut sb = String::from("Polygon");
        for i in 0..self.lats.len() {
            sb.push_str(&format!("[{}, {}] ", java_double(self.lats[i]), java_double(self.lons[i])));
        }
        if !self.holes.is_empty() {
            sb.push_str(", holes=");
            sb.push_str(&array_to_string(self.holes.iter().map(|h| h.render())));
        }
        sb
    }

    /// Polygon2D.create
    fn component(&self) -> Component {
        let holes = if self.holes.is_empty() {
            None
        } else {
            Some(Box::new(create(self.holes.iter().map(|h| h.component()).collect())))
        };
        Component::Polygon {
            min_x: self.min_lon,
            max_x: self.max_lon,
            min_y: self.min_lat,
            max_y: self.max_lat,
            tree: EdgeTree::create(&self.lons, &self.lats),
            holes,
        }
    }
}

/// A LatLonGeometry: Point, Rectangle, Line, Polygon or Circle.
#[derive(Clone, Debug, PartialEq)]
pub enum LatLonGeometry {
    Point { lat: f64, lon: f64 },
    Rectangle { min_lat: f64, max_lat: f64, min_lon: f64, max_lon: f64 },
    Line { lats: Vec<f64>, lons: Vec<f64> },
    Polygon(Polygon),
    Circle { lat: f64, lon: f64, radius: f64 },
}

impl LatLonGeometry {
    /// The Point constructor's checks.
    pub fn point(lat: f64, lon: f64) -> Result<LatLonGeometry, String> {
        check_latitude(lat)?;
        check_longitude(lon)?;
        Ok(LatLonGeometry::Point { lat, lon })
    }

    /// The Rectangle constructor's checks.
    pub fn rectangle(min_lat: f64, max_lat: f64, min_lon: f64, max_lon: f64) -> Result<LatLonGeometry, String> {
        check_rectangle(min_lat, max_lat, min_lon, max_lon)?;
        Ok(LatLonGeometry::Rectangle { min_lat, max_lat, min_lon, max_lon })
    }

    /// The Line constructor's checks.
    pub fn line(lats: Vec<f64>, lons: Vec<f64>) -> Result<LatLonGeometry, String> {
        if lats.len() != lons.len() {
            return Err("lats and lons must be equal length".into());
        }
        if lats.len() < 2 {
            return Err("at least 2 line points required".into());
        }
        for i in 0..lats.len() {
            check_latitude(lats[i])?;
            check_longitude(lons[i])?;
        }
        Ok(LatLonGeometry::Line { lats, lons })
    }

    /// The Circle constructor's checks.
    pub fn circle(lat: f64, lon: f64, radius: f64) -> Result<LatLonGeometry, String> {
        check_circle(lat, lon, radius)?;
        Ok(LatLonGeometry::Circle { lat, lon, radius })
    }

    /// toString of each geometry class.
    pub fn render(&self) -> String {
        match self {
            LatLonGeometry::Point { lat, lon } => format!("Point({},{})", java_double(*lon), java_double(*lat)),
            LatLonGeometry::Rectangle { min_lat, max_lat, min_lon, max_lon } => {
                let mut b = format!(
                    "Rectangle(lat={} TO {} lon={} TO {}",
                    java_double(*min_lat),
                    java_double(*max_lat),
                    java_double(*min_lon),
                    java_double(*max_lon)
                );
                if max_lon < min_lon {
                    b.push_str(" [crosses dateline!]");
                }
                b.push(')');
                b
            }
            LatLonGeometry::Line { lats, lons } => {
                let mut sb = String::from("Line(");
                for i in 0..lats.len() {
                    sb.push_str(&format!("[{}, {}]", java_double(lons[i]), java_double(lats[i])));
                }
                sb.push(')');
                sb
            }
            LatLonGeometry::Polygon(p) => p.render(),
            LatLonGeometry::Circle { lat, lon, radius } => {
                format!("Circle([{},{}] radius = {} meters)", java_double(*lat), java_double(*lon), java_double(*radius))
            }
        }
    }

    /// toComponent2D
    fn component(&self) -> Component {
        match self {
            LatLonGeometry::Point { lat, lon } => {
                // Point2D.create: points behave as rectangles
                let q_lat = if *lat == 90.0 { *lat } else { decode_latitude(encode_latitude_ceil(*lat).expect("a checked latitude")) };
                let q_lon =
                    if *lon == 180.0 { *lon } else { decode_longitude(encode_longitude_ceil(*lon).expect("a checked longitude")) };
                Component::Point { x: q_lon, y: q_lat }
            }
            LatLonGeometry::Rectangle { min_lat, max_lat, min_lon, max_lon } => rectangle_component(*min_lat, *max_lat, *min_lon, *max_lon),
            LatLonGeometry::Line { lats, lons } => {
                let fold = |v: &[f64], f: fn(f64, f64) -> f64| v.iter().copied().fold(v[0], f);
                Component::Line {
                    min_x: fold(lons, f64::min),
                    max_x: fold(lons, f64::max),
                    min_y: fold(lats, f64::min),
                    max_y: fold(lats, f64::max),
                    tree: EdgeTree::create(lons, lats),
                }
            }
            LatLonGeometry::Polygon(p) => p.component(),
            LatLonGeometry::Circle { lat, lon, radius } => Component::Circle(Box::new(HaversinCircle::new(*lon, *lat, *radius))),
        }
    }
}

/// Arrays.toString of rendered elements
fn array_to_string(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(", "))
}

/// Rectangle2D.create(Rectangle): quantized as LatLonPoint.newBoxQuery
/// does, two rectangles across the dateline.
fn rectangle_component(min_lat: f64, max_lat: f64, min_lon: f64, max_lon: f64) -> Component {
    let mut min_longitude = min_lon;
    let mut crosses_dateline = min_lon > max_lon;
    if min_longitude == 180.0 && crosses_dateline {
        min_longitude = -180.0;
        crosses_dateline = false;
    }
    let q_min_lat = decode_latitude(encode_latitude_ceil(min_lat).expect("a checked latitude"));
    let q_max_lat = decode_latitude(encode_latitude(max_lat).expect("a checked latitude"));
    let q_min_lon = decode_longitude(encode_longitude_ceil(min_longitude).expect("a checked longitude"));
    let q_max_lon = decode_longitude(encode_longitude(max_lon).expect("a checked longitude"));
    let rect = |min_x, max_x| Component::Rect { min_x, max_x, min_y: q_min_lat, max_y: q_max_lat };
    if crosses_dateline {
        // MIN_LON_INCL_QUANTIZE and MAX_LON_INCL_QUANTIZE
        let min_incl = decode_longitude(i32::MIN);
        let max_incl = decode_longitude(i32::MAX);
        create(vec![rect(min_incl, q_max_lon), rect(q_min_lon, max_incl)])
    } else {
        rect(q_min_lon, q_max_lon)
    }
}

/// Component2D.WithinRelation
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WithinRelation {
    Candidate,
    NotWithin,
    Disjoint,
}

/// A Component2D, x being the longitude and y the latitude.
enum Component {
    /// Rectangle2D
    Rect { min_x: f64, max_x: f64, min_y: f64, max_y: f64 },
    /// Point2D
    Point { x: f64, y: f64 },
    /// Line2D
    Line { min_x: f64, max_x: f64, min_y: f64, max_y: f64, tree: Box<EdgeTree> },
    /// Polygon2D
    Polygon { min_x: f64, max_x: f64, min_y: f64, max_y: f64, tree: Box<EdgeTree>, holes: Option<Box<Component>> },
    /// Circle2D over HaversinDistance
    Circle(Box<HaversinCircle>),
    /// ComponentTree
    Tree(Box<ComponentTree>),
}

impl Component {
    fn min_x(&self) -> f64 {
        match self {
            Component::Rect { min_x, .. } | Component::Line { min_x, .. } | Component::Polygon { min_x, .. } => *min_x,
            Component::Point { x, .. } => *x,
            Component::Circle(c) => c.min_x(),
            Component::Tree(t) => t.min_x,
        }
    }

    fn max_x(&self) -> f64 {
        match self {
            Component::Rect { max_x, .. } | Component::Line { max_x, .. } | Component::Polygon { max_x, .. } => *max_x,
            Component::Point { x, .. } => *x,
            Component::Circle(c) => c.max_x(),
            Component::Tree(t) => t.max_x,
        }
    }

    fn min_y(&self) -> f64 {
        match self {
            Component::Rect { min_y, .. } | Component::Line { min_y, .. } | Component::Polygon { min_y, .. } => *min_y,
            Component::Point { y, .. } => *y,
            Component::Circle(c) => c.min_y(),
            Component::Tree(t) => t.min_y,
        }
    }

    fn max_y(&self) -> f64 {
        match self {
            Component::Rect { max_y, .. } | Component::Line { max_y, .. } | Component::Polygon { max_y, .. } => *max_y,
            Component::Point { y, .. } => *y,
            Component::Circle(c) => c.max_y(),
            Component::Tree(t) => t.max_y,
        }
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        match self {
            Component::Rect { min_x, max_x, min_y, max_y } => contains_point(x, y, *min_x, *max_x, *min_y, *max_y),
            Component::Point { x: px, y: py } => x == *px && y == *py,
            Component::Line { min_x, max_x, min_y, max_y, tree } => {
                contains_point(x, y, *min_x, *max_x, *min_y, *max_y) && tree.is_point_on_line(x, y)
            }
            Component::Polygon { min_x, max_x, min_y, max_y, tree, holes } => {
                if contains_point(x, y, *min_x, *max_x, *min_y, *max_y) && tree.contains(x, y) {
                    return holes.as_ref().is_none_or(|h| !h.contains(x, y));
                }
                false
            }
            Component::Circle(c) => c.contains(x, y),
            Component::Tree(t) => t.contains(x, y, false),
        }
    }

    fn relate(&self, min_x: f64, max_x: f64, min_y: f64, max_y: f64) -> Relation {
        match self {
            Component::Rect { min_x: a, max_x: b, min_y: c, max_y: d } => {
                if disjoint(*a, *b, *c, *d, min_x, max_x, min_y, max_y) {
                    return Relation::Outside;
                }
                if within(min_x, max_x, min_y, max_y, *a, *b, *c, *d) {
                    return Relation::Inside;
                }
                Relation::Crosses
            }
            Component::Point { x, y } => {
                if contains_point(*x, *y, min_x, max_x, min_y, max_y) {
                    Relation::Crosses
                } else {
                    Relation::Outside
                }
            }
            Component::Line { min_x: a, max_x: b, min_y: c, max_y: d, tree } => {
                if disjoint(*a, *b, *c, *d, min_x, max_x, min_y, max_y) {
                    return Relation::Outside;
                }
                if within(*a, *b, *c, *d, min_x, max_x, min_y, max_y) {
                    return Relation::Crosses;
                }
                if tree.crosses_box(min_x, max_x, min_y, max_y, true) {
                    return Relation::Crosses;
                }
                Relation::Outside
            }
            Component::Polygon { min_x: a, max_x: b, min_y: c, max_y: d, tree, holes } => {
                if disjoint(*a, *b, *c, *d, min_x, max_x, min_y, max_y) {
                    return Relation::Outside;
                }
                if within(*a, *b, *c, *d, min_x, max_x, min_y, max_y) {
                    return Relation::Crosses;
                }
                if let Some(holes) = holes {
                    match holes.relate(min_x, max_x, min_y, max_y) {
                        Relation::Crosses => return Relation::Crosses,
                        Relation::Inside => return Relation::Outside,
                        Relation::Outside => {}
                    }
                }
                match self.number_of_corners(min_x, max_x, min_y, max_y) {
                    4 => {
                        if tree.crosses_box(min_x, max_x, min_y, max_y, true) {
                            Relation::Crosses
                        } else {
                            Relation::Inside
                        }
                    }
                    0 => {
                        if contains_point(tree.x1, tree.y1, min_x, max_x, min_y, max_y) || tree.crosses_box(min_x, max_x, min_y, max_y, true) {
                            Relation::Crosses
                        } else {
                            Relation::Outside
                        }
                    }
                    _ => Relation::Crosses,
                }
            }
            Component::Circle(c) => c.relate(min_x, max_x, min_y, max_y),
            Component::Tree(t) => t.relate(min_x, max_x, min_y, max_y, false),
        }
    }

    /// Polygon2D.numberOfCorners: stops counting at one or two of the
    /// corners when the next one already decides the relation.
    fn number_of_corners(&self, min_x: f64, max_x: f64, min_y: f64, max_y: f64) -> u32 {
        let mut count = 0;
        if self.contains(min_x, min_y) {
            count += 1;
        }
        if self.contains(max_x, min_y) {
            count += 1;
        }
        if count == 1 {
            return count;
        }
        if self.contains(max_x, max_y) {
            count += 1;
        }
        if count == 2 {
            return count;
        }
        if self.contains(min_x, max_y) {
            count += 1;
        }
        count
    }

    /// withinPoint: a point query component answers CANDIDATE for the
    /// point itself; the area components NOTWITHIN for a point they hold.
    fn within_point(&self, x: f64, y: f64) -> Result<WithinRelation, String> {
        match self {
            Component::Point { .. } => Ok(if self.contains(x, y) { WithinRelation::Candidate } else { WithinRelation::Disjoint }),
            Component::Tree(t) => {
                if t.left.is_some() || t.right.is_some() {
                    return Err("withinPoint is not supported for shapes with more than one component".into());
                }
                t.component.within_point(x, y)
            }
            _ => Ok(if self.contains(x, y) { WithinRelation::NotWithin } else { WithinRelation::Disjoint }),
        }
    }
}

/// LatLonGeometry.create: one geometry's component, or a ComponentTree
/// of all of them.
fn create_component(geometries: &[LatLonGeometry]) -> Result<Component, String> {
    match geometries {
        [] => Err("geometries must not be empty".into()),
        [one] => Ok(one.component()),
        many => Ok(create(many.iter().map(|g| g.component()).collect())),
    }
}

/// ComponentTree: a tree of components over their bounding boxes, split
/// on y at the root and on x and y alternately below.
struct ComponentTree {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
    component: Component,
    left: Option<Box<ComponentTree>>,
    right: Option<Box<ComponentTree>>,
}

/// ComponentTree.create: a single component as it is, else the tree, its
/// root holding the bounds of them all.
fn create(components: Vec<Component>) -> Component {
    let mut components = components;
    if components.len() == 1 {
        return components.pop().expect("one component");
    }
    let mut mins = (f64::INFINITY, f64::INFINITY);
    for c in &components {
        mins = (mins.0.min(c.min_y()), mins.1.min(c.min_x()));
    }
    let mut slots: Vec<Option<Component>> = components.into_iter().map(Some).collect();
    let mut root = create_tree(&mut slots, false).expect("components");
    // pull up min values for the root node so it contains a consistent
    // bounding box
    root.min_y = root.min_y.min(mins.0);
    root.min_x = root.min_x.min(mins.1);
    Component::Tree(root)
}

/// ComponentTree.createTree over a slice: the median by the split
/// dimension's minimum then maximum, its two halves below it.
/// ArrayUtil.select only partitions around the median; a full sort
/// partitions the same way, and which components share a subtree changes
/// no relation the tree reports, only how much of it a test visits.
fn create_tree(components: &mut [Option<Component>], split_x: bool) -> Option<Box<ComponentTree>> {
    if components.is_empty() {
        return None;
    }
    let key = |c: &Option<Component>| {
        let c = c.as_ref().expect("an unplaced component");
        if split_x {
            (c.min_x(), c.max_x())
        } else {
            (c.min_y(), c.max_y())
        }
    };
    components.sort_by(|a, b| {
        let (a, b) = (key(a), key(b));
        a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    let mid = (components.len() - 1) / 2;
    let (low, rest) = components.split_at_mut(mid);
    let (mid_slot, high) = rest.split_first_mut().expect("the median");
    let component = mid_slot.take().expect("the median component");
    let mut node = ComponentTree {
        min_x: component.min_x(),
        max_x: component.max_x(),
        min_y: component.min_y(),
        max_y: component.max_y(),
        component,
        left: create_tree(low, !split_x),
        right: create_tree(high, !split_x),
    };
    // pull up max values to this node
    for child in [&node.left, &node.right].into_iter().flatten() {
        node.max_x = node.max_x.max(child.max_x);
        node.max_y = node.max_y.max(child.max_y);
    }
    Some(Box::new(node))
}

impl ComponentTree {
    fn contains(&self, x: f64, y: f64, split_x: bool) -> bool {
        if y <= self.max_y && x <= self.max_x {
            if self.component.contains(x, y) {
                return true;
            }
            if let Some(left) = &self.left {
                if left.contains(x, y, !split_x) {
                    return true;
                }
            }
            if let Some(right) = &self.right {
                if (!split_x && y >= self.component.min_y()) || (split_x && x >= self.component.min_x()) {
                    return right.contains(x, y, !split_x);
                }
            }
        }
        false
    }

    fn relate(&self, min_x: f64, max_x: f64, min_y: f64, max_y: f64, split_x: bool) -> Relation {
        if min_y <= self.max_y && min_x <= self.max_x {
            let relation = self.component.relate(min_x, max_x, min_y, max_y);
            if relation != Relation::Outside {
                return relation;
            }
            if let Some(left) = &self.left {
                let relation = left.relate(min_x, max_x, min_y, max_y, !split_x);
                if relation != Relation::Outside {
                    return relation;
                }
            }
            if let Some(right) = &self.right {
                if (!split_x && max_y >= self.component.min_y()) || (split_x && max_x >= self.component.min_x()) {
                    return right.relate(min_x, max_x, min_y, max_y, !split_x);
                }
            }
        }
        Relation::Outside
    }
}

/// EdgeTree: the edges of a line or ring in an interval tree over their
/// latitudes.
struct EdgeTree {
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    low: f64,
    max: f64,
    left: Option<Box<EdgeTree>>,
    right: Option<Box<EdgeTree>>,
}

/// containsPnPoly's answers
const FALSE: u8 = 0x00;
const TRUE: u8 = 0x01;
const ON_EDGE: u8 = 0x02;

impl EdgeTree {
    /// EdgeTree.createTree: the edges sorted by their lowest then highest
    /// latitude, the median at each node.
    fn create(x: &[f64], y: &[f64]) -> Box<EdgeTree> {
        let mut edges: Vec<Option<EdgeTree>> = (1..x.len())
            .map(|i| {
                let (x1, y1, x2, y2) = (x[i - 1], y[i - 1], x[i], y[i]);
                Some(EdgeTree { x1, y1, x2, y2, low: y1.min(y2), max: y1.max(y2), left: None, right: None })
            })
            .collect();
        edges.sort_by(|a, b| {
            let (a, b) = (a.as_ref().expect("an edge"), b.as_ref().expect("an edge"));
            a.low.total_cmp(&b.low).then(a.max.total_cmp(&b.max))
        });
        Self::build(&mut edges).expect("a line has an edge")
    }

    fn build(edges: &mut [Option<EdgeTree>]) -> Option<Box<EdgeTree>> {
        if edges.is_empty() {
            return None;
        }
        let mid = (edges.len() - 1) / 2;
        let (low, rest) = edges.split_at_mut(mid);
        let (mid_slot, high) = rest.split_first_mut().expect("the median");
        let mut node = Box::new(mid_slot.take().expect("the median edge"));
        node.left = Self::build(low);
        node.right = Self::build(high);
        for child in [&node.left, &node.right].into_iter().flatten() {
            node.max = node.max.max(child.max);
        }
        Some(node)
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        self.contains_pn_poly(x, y) > FALSE
    }

    /// The crossings of a ray from the point, as a parity (TRUE: odd), or
    /// ON_EDGE for a point on an edge.
    fn contains_pn_poly(&self, x: f64, y: f64) -> u8 {
        let mut res = FALSE;
        if y <= self.max {
            if (y == self.y1 && y == self.y2) || ((y <= self.y1 && y >= self.y2) != (y >= self.y1 && y <= self.y2)) {
                if (x == self.x1 && x == self.x2)
                    || (((x <= self.x1 && x >= self.x2) != (x >= self.x1 && x <= self.x2))
                        && orient(self.x1, self.y1, self.x2, self.y2, x, y) == 0)
                {
                    return ON_EDGE;
                } else if (self.y1 > y) != (self.y2 > y) {
                    res = if x < (self.x2 - self.x1) * (y - self.y1) / (self.y2 - self.y1) + self.x1 { TRUE } else { FALSE };
                }
            }
            if let Some(left) = &self.left {
                res ^= left.contains_pn_poly(x, y);
                if res & 0x02 == 0x02 {
                    return ON_EDGE;
                }
            }
            if let Some(right) = &self.right {
                if y >= self.low {
                    res ^= right.contains_pn_poly(x, y);
                    if res & 0x02 == 0x02 {
                        return ON_EDGE;
                    }
                }
            }
        }
        res
    }

    fn is_point_on_line(&self, x: f64, y: f64) -> bool {
        if y <= self.max {
            let (a1x, a1y, b1x, b1y) = (self.x1, self.y1, self.x2, self.y2);
            let outside = (a1y < y && b1y < y) || (a1y > y && b1y > y) || (a1x < x && b1x < x) || (a1x > x && b1x > x);
            if !outside && orient(a1x, a1y, b1x, b1y, x, y) == 0 {
                return true;
            }
            if self.left.as_ref().is_some_and(|l| l.is_point_on_line(x, y)) {
                return true;
            }
            if y >= self.low && self.right.as_ref().is_some_and(|r| r.is_point_on_line(x, y)) {
                return true;
            }
        }
        false
    }

    fn crosses_box(&self, min_x: f64, max_x: f64, min_y: f64, max_y: f64, include_boundary: bool) -> bool {
        if min_y <= self.max {
            let (cy, dy, cx, dx) = (self.y1, self.y2, self.x1, self.x2);
            // Rectangle.containsPoint(lat, lon, minLat, maxLat, minLon, maxLon)
            let inside = |lat: f64, lon: f64| lat >= min_y && lat <= max_y && lon >= min_x && lon <= max_x;
            if inside(cy, cx) || inside(dy, dx) {
                return true;
            }
            let outside = (cy < min_y && dy < min_y) || (cy > max_y && dy > max_y) || (cx < min_x && dx < min_x) || (cx > max_x && dx > max_x);
            if !outside {
                let crosses: fn(f64, f64, f64, f64, f64, f64, f64, f64) -> bool =
                    if include_boundary { line_crosses_line_with_boundary } else { line_crosses_line };
                if crosses(cx, cy, dx, dy, min_x, min_y, max_x, min_y)
                    || crosses(cx, cy, dx, dy, max_x, min_y, max_x, max_y)
                    || crosses(cx, cy, dx, dy, max_x, max_y, min_x, max_y)
                    || crosses(cx, cy, dx, dy, min_x, max_y, min_x, min_y)
                {
                    return true;
                }
            }
            if self.left.as_ref().is_some_and(|l| l.crosses_box(min_x, max_x, min_y, max_y, include_boundary)) {
                return true;
            }
            if max_y >= self.low && self.right.as_ref().is_some_and(|r| r.crosses_box(min_x, max_x, min_y, max_y, include_boundary)) {
                return true;
            }
        }
        false
    }
}

/// GeoUtils.orient: 1 for counter-clockwise, -1 for clockwise, 0 for
/// collinear.
fn orient(ax: f64, ay: f64, bx: f64, by: f64, cx: f64, cy: f64) -> i32 {
    let v1 = (bx - ax) * (cy - ay);
    let v2 = (cx - ax) * (by - ay);
    if v1 > v2 {
        1
    } else if v1 < v2 {
        -1
    } else {
        0
    }
}

/// GeoUtils.lineCrossesLine
#[allow(clippy::too_many_arguments)]
fn line_crosses_line(a1x: f64, a1y: f64, b1x: f64, b1y: f64, a2x: f64, a2y: f64, b2x: f64, b2y: f64) -> bool {
    orient(a2x, a2y, b2x, b2y, a1x, a1y) * orient(a2x, a2y, b2x, b2y, b1x, b1y) < 0
        && orient(a1x, a1y, b1x, b1y, a2x, a2y) * orient(a1x, a1y, b1x, b1y, b2x, b2y) < 0
}

/// GeoUtils.lineCrossesLineWithBoundary
#[allow(clippy::too_many_arguments)]
fn line_crosses_line_with_boundary(a1x: f64, a1y: f64, b1x: f64, b1y: f64, a2x: f64, a2y: f64, b2x: f64, b2y: f64) -> bool {
    orient(a2x, a2y, b2x, b2y, a1x, a1y) * orient(a2x, a2y, b2x, b2y, b1x, b1y) <= 0
        && orient(a1x, a1y, b1x, b1y, a2x, a2y) * orient(a1x, a1y, b1x, b1y, b2x, b2y) <= 0
}

/// GeoEncodingUtils.createComponentPredicate: the grid of the component's
/// sub-boxes, then the component itself for a cell it crosses.
struct ComponentPredicate {
    grid: Grid,
    component: Component,
}

impl ComponentPredicate {
    fn new(component: Component) -> ComponentPredicate {
        let grid = Grid::new(component.min_y(), component.max_y(), component.min_x(), component.max_x(), |b| {
            component.relate(b.min_lon, b.max_lon, b.min_lat, b.max_lat)
        });
        ComponentPredicate { grid, component }
    }

    fn test(&self, lat: i32, lon: i32) -> bool {
        self.grid.test(lat, lon, || self.component.contains(decode_longitude(lon), decode_latitude(lat)))
    }
}

/// GeoEncodingUtils.createComponentPredicate over LatLonGeometry.create
/// of the geometries: whether an encoded point lies in any of them.
pub struct EncodedPointPredicate(ComponentPredicate);

impl EncodedPointPredicate {
    pub fn new(geometries: &[LatLonGeometry]) -> Result<EncodedPointPredicate, String> {
        Ok(EncodedPointPredicate(ComponentPredicate::new(create_component(geometries)?)))
    }

    /// Component2DPredicate.test of an encoded latitude and longitude
    pub fn test(&self, lat: i32, lon: i32) -> bool {
        self.0.test(lat, lon)
    }
}

/// LatLonGeometry.create of one geometry: its Component2D, whose
/// withinPoint a caller asks.
pub struct GeometryComponent(Component);

impl GeometryComponent {
    pub fn new(geometry: &LatLonGeometry) -> GeometryComponent {
        GeometryComponent(geometry.component())
    }

    /// Component2D.withinPoint(x, y), x the longitude and y the latitude
    pub fn within_point(&self, x: f64, y: f64) -> Result<WithinRelation, String> {
        self.0.within_point(x, y)
    }
}

/// LatLonPoint.newGeometryQuery: a box query or a distance query for one
/// rectangle or circle that intersects; for CONTAINS, every geometry a
/// point that a document must hold (else no document); else a
/// LatLonPointQuery.
pub fn new_geometry_query(field: &str, relation: QueryRelation, geometries: Vec<LatLonGeometry>) -> Result<Query, String> {
    if relation == QueryRelation::Intersects && geometries.len() == 1 {
        match &geometries[0] {
            LatLonGeometry::Rectangle { min_lat, max_lat, min_lon, max_lon } => {
                return crate::lat_lon_query::new_box_query(field, *min_lat, *max_lat, *min_lon, *max_lon);
            }
            LatLonGeometry::Circle { lat, lon, radius } => {
                return crate::lat_lon_query::new_distance_query(field, *lat, *lon, *radius);
            }
            _ => {}
        }
    }
    if relation == QueryRelation::Contains {
        // makeContainsGeometryQuery: each point a MUST clause (a
        // ConstantScoreQuery's rewrite makes them FILTER clauses)
        let mut must = Vec::with_capacity(geometries.len());
        for geometry in geometries {
            if !matches!(geometry, LatLonGeometry::Point { .. }) {
                // MatchNoDocsQuery("Contains LatLonPoint.newGeometryQuery with non-point geometries")
                return Ok(Query::MatchNone);
            }
            must.push(Query::LatLon(LatLonQuery::PointGeometry {
                field: field.to_string(),
                relation,
                geometries: vec![geometry],
            }));
        }
        let q = Query::Bool { must, should: Vec::new(), must_not: Vec::new(), filter: Vec::new(), minimum_should_match: 0 };
        return Ok(Query::ConstantScore(Box::new(q)));
    }
    validate("LatLonPointQuery", relation, &geometries)?;
    Ok(Query::LatLon(LatLonQuery::PointGeometry { field: field.to_string(), relation, geometries }))
}

/// LatLonDocValuesField.newSlowGeometryQuery: a box query for one
/// rectangle that intersects; no document for CONTAINS with a geometry
/// that is not a point; else a LatLonDocValuesQuery.
pub fn new_slow_geometry_query(field: &str, relation: QueryRelation, geometries: Vec<LatLonGeometry>) -> Result<Query, String> {
    if relation == QueryRelation::Intersects && geometries.len() == 1 {
        match &geometries[0] {
            LatLonGeometry::Rectangle { min_lat, max_lat, min_lon, max_lon } => {
                return crate::lat_lon_query::new_slow_box_query(field, *min_lat, *max_lat, *min_lon, *max_lon);
            }
            LatLonGeometry::Circle { lat, lon, radius } => {
                // the LatLonDocValuesQuery of one circle
                return crate::lat_lon_query::new_slow_distance_query(field, *lat, *lon, *radius);
            }
            _ => {}
        }
    }
    if relation == QueryRelation::Contains && geometries.iter().any(|g| !matches!(g, LatLonGeometry::Point { .. })) {
        // MatchNoDocsQuery("Contains LatLonDocValuesField.newSlowGeometryQuery with non-point geometries")
        return Ok(Query::MatchNone);
    }
    validate("LatLonDocValuesPointQuery", relation, &geometries)?;
    Ok(Query::LatLon(LatLonQuery::DocValuesGeometry { field: field.to_string(), relation, geometries }))
}

/// The constructors' checks: no line within, only points contained.
fn validate(query: &str, relation: QueryRelation, geometries: &[LatLonGeometry]) -> Result<(), String> {
    if geometries.is_empty() {
        return Err("geometries must not be empty".into());
    }
    if relation == QueryRelation::Within && geometries.iter().any(|g| matches!(g, LatLonGeometry::Line { .. })) {
        return Err(format!("{query} does not support WITHIN queries with line geometries"));
    }
    if relation == QueryRelation::Contains && geometries.iter().any(|g| !matches!(g, LatLonGeometry::Point { .. })) {
        return Err(format!("{query} does not support CONTAINS queries with non-points geometries"));
    }
    Ok(())
}

/// LatLonPointQuery.toString after the field (`field` None: the default
/// field).
pub(crate) fn point_query_string(field: Option<&str>, geometries: &[LatLonGeometry]) -> String {
    let mut sb = String::from("LatLonPointQuery:");
    if let Some(field) = field {
        sb.push_str(" field=");
        sb.push_str(field);
        sb.push(':');
    }
    sb.push('[');
    for g in geometries {
        sb.push_str(&g.render());
        sb.push(',');
    }
    sb.push(']');
    sb
}

/// LatLonDocValuesQuery.toString after the field prefix.
pub(crate) fn doc_values_query_string(relation: QueryRelation, geometries: &[LatLonGeometry]) -> String {
    format!("{}:geometries({})", relation.name(), array_to_string(geometries.iter().map(|g| g.render())))
}

/// How a document's values decide a match.
struct DocTest {
    relation: QueryRelation,
    predicate: Option<ComponentPredicate>,
    /// CONTAINS: one component per geometry (the doc values query) or the
    /// query's one component (the points query)
    contains: Vec<Component>,
}

impl DocTest {
    fn new(relation: QueryRelation, geometries: &[LatLonGeometry], per_geometry: bool) -> Result<DocTest, BoxErr> {
        if relation == QueryRelation::Contains {
            let contains =
                if per_geometry { geometries.iter().map(|g| g.component()).collect() } else { vec![create_component(geometries)?] };
            return Ok(DocTest { relation, predicate: None, contains });
        }
        Ok(DocTest { relation, predicate: Some(ComponentPredicate::new(create_component(geometries)?)), contains: Vec::new() })
    }

    /// The document's encoded values (lat, lon) decide: INTERSECTS, any
    /// inside; WITHIN, all inside; DISJOINT, none inside; CONTAINS, none
    /// NOTWITHIN and one a CANDIDATE.
    fn matches(&self, values: &[(i32, i32)]) -> Result<bool, BoxErr> {
        if values.is_empty() {
            return Ok(false);
        }
        if let Some(p) = &self.predicate {
            return Ok(match self.relation {
                QueryRelation::Intersects => values.iter().any(|&(lat, lon)| p.test(lat, lon)),
                QueryRelation::Within => values.iter().all(|&(lat, lon)| p.test(lat, lon)),
                _ => !values.iter().any(|&(lat, lon)| p.test(lat, lon)),
            });
        }
        let mut answer = WithinRelation::Disjoint;
        for &(lat, lon) in values {
            let (lat, lon) = (decode_latitude(lat), decode_longitude(lon));
            for component in &self.contains {
                match component.within_point(lon, lat)? {
                    WithinRelation::NotWithin => return Ok(false),
                    WithinRelation::Disjoint => {}
                    relation => answer = relation,
                }
            }
        }
        Ok(answer == WithinRelation::Candidate)
    }
}

/// The matches of a LatLonPointQuery in one segment.
pub(crate) fn point_matches(
    seg: &crate::reader::SegmentHandle,
    field: &str,
    relation: QueryRelation,
    geometries: &[LatLonGeometry],
    boost: f32,
) -> Result<Matches, BoxErr> {
    let mut out = Matches::new();
    let Some(points) = seg.points(field)? else { return Ok(out) };
    let test = DocTest::new(relation, geometries, false)?;
    let mut per_doc: BTreeMap<i32, Vec<(i32, i32)>> = BTreeMap::new();
    for (value, doc) in points {
        per_doc.entry(doc).or_default().push((sortable_bytes_to_int(&value[0..4]), sortable_bytes_to_int(&value[4..8])));
    }
    for (doc, values) in per_doc {
        if test.matches(&values)? {
            out.insert(doc, boost);
        }
    }
    Ok(out)
}

/// The matches of a LatLonDocValuesQuery in one segment.
pub(crate) fn doc_values_matches(
    seg: &crate::reader::SegmentHandle,
    field: &str,
    relation: QueryRelation,
    geometries: &[LatLonGeometry],
    boost: f32,
) -> Result<Matches, BoxErr> {
    let mut out = Matches::new();
    let Some(per_doc) = seg.numeric_dv_by_doc(field)? else { return Ok(out) };
    let test = DocTest::new(relation, geometries, true)?;
    for (doc, values) in per_doc.iter().enumerate() {
        let values: Vec<(i32, i32)> = values.iter().map(|&v| ((v >> 32) as i32, v as i32)).collect();
        if test.matches(&values)? {
            out.insert(doc as i32, boost);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(lat: f64, lon: f64) -> (i32, i32) {
        (encode_latitude(lat).unwrap(), encode_longitude(lon).unwrap())
    }

    fn square(min: f64, max: f64) -> Polygon {
        Polygon::new(vec![min, min, max, max, min], vec![min, max, max, min, min], Vec::new()).unwrap()
    }

    #[test]
    fn polygon_with_a_hole_holds_the_points_around_the_hole() {
        let p = Polygon::new(
            vec![0.0, 0.0, 10.0, 10.0, 0.0],
            vec![0.0, 10.0, 10.0, 0.0, 0.0],
            vec![square(4.0, 6.0)],
        )
        .unwrap();
        let test = DocTest::new(QueryRelation::Intersects, &[LatLonGeometry::Polygon(p)], false).unwrap();
        assert!(test.matches(&[encoded(2.0, 2.0)]).unwrap());
        assert!(!test.matches(&[encoded(5.0, 5.0)]).unwrap());
        assert!(!test.matches(&[encoded(11.0, 5.0)]).unwrap());
    }

    #[test]
    fn relations_combine_a_documents_values() {
        let g = [LatLonGeometry::rectangle(0.0, 10.0, 0.0, 10.0).unwrap()];
        let inside = encoded(5.0, 5.0);
        let outside = encoded(20.0, 20.0);
        let check = |relation, values: &[(i32, i32)]| DocTest::new(relation, &g, false).unwrap().matches(values).unwrap();
        assert!(check(QueryRelation::Intersects, &[inside, outside]));
        assert!(!check(QueryRelation::Within, &[inside, outside]));
        assert!(check(QueryRelation::Within, &[inside]));
        assert!(!check(QueryRelation::Disjoint, &[inside, outside]));
        assert!(check(QueryRelation::Disjoint, &[outside]));
        assert!(!check(QueryRelation::Disjoint, &[]));
    }

    #[test]
    fn contains_wants_the_point_itself() {
        // the query point is quantized as the values are
        let point = LatLonGeometry::point(decode_latitude(encoded(5.0, 5.0).0), decode_longitude(encoded(5.0, 5.0).1)).unwrap();
        let test = DocTest::new(QueryRelation::Contains, &[point], false).unwrap();
        assert!(test.matches(&[encoded(5.0, 5.0), encoded(7.0, 7.0)]).unwrap());
        assert!(!test.matches(&[encoded(7.0, 7.0)]).unwrap());
    }

    #[test]
    fn lines_hold_the_points_on_them() {
        let line = LatLonGeometry::line(vec![0.0, 0.0], vec![0.0, 10.0]).unwrap();
        let test = DocTest::new(QueryRelation::Intersects, &[line], false).unwrap();
        assert!(test.matches(&[encoded(0.0, 5.0)]).unwrap());
        assert!(!test.matches(&[encoded(1.0, 5.0)]).unwrap());
    }

    #[test]
    fn a_dateline_rectangle_is_two_components() {
        let g = [LatLonGeometry::rectangle(-10.0, 10.0, 170.0, -170.0).unwrap()];
        let test = DocTest::new(QueryRelation::Within, &g, false).unwrap();
        assert!(test.matches(&[encoded(0.0, 175.0), encoded(0.0, -175.0)]).unwrap());
        assert!(!test.matches(&[encoded(0.0, 0.0)]).unwrap());
    }

    #[test]
    fn queries_check_their_geometries() {
        let line = LatLonGeometry::line(vec![0.0, 1.0], vec![0.0, 1.0]).unwrap();
        assert_eq!(
            new_geometry_query("f", QueryRelation::Within, vec![line.clone()]).unwrap_err(),
            "LatLonPointQuery does not support WITHIN queries with line geometries"
        );
        assert_eq!(new_slow_geometry_query("f", QueryRelation::Contains, vec![line]).unwrap(), Query::MatchNone);
        assert_eq!(
            Polygon::new(vec![0.0, 1.0, 0.0], vec![0.0, 1.0, 0.0], Vec::new()).unwrap_err(),
            "at least 4 polygon points required"
        );
    }

    #[test]
    fn geometries_render_as_lucene_does() {
        let p = Polygon::new(vec![0.0, 0.0, 1.0, 0.0], vec![0.0, 1.0, 1.0, 0.0], Vec::new()).unwrap();
        assert_eq!(LatLonGeometry::Polygon(p).render(), "Polygon[0.0, 0.0] [0.0, 1.0] [1.0, 1.0] [0.0, 0.0] ");
        assert_eq!(LatLonGeometry::point(1.5, 2.0).unwrap().render(), "Point(2.0,1.5)");
        assert_eq!(
            point_query_string(Some("f"), &[LatLonGeometry::point(1.0, 2.0).unwrap()]),
            "LatLonPointQuery: field=f:[Point(2.0,1.0),]"
        );
    }
}
