// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/geo/GeoPolygonDecomposer.java
//   server/src/main/java/org/elasticsearch/common/geo/GeoUtils.java (normalizeLat)
//   libs/geo/src/main/java/org/elasticsearch/geometry/Point.java (equals)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Splits polygons by the dateline: each ring becomes a circular list of
// edges, the edges crossing +180 and -180 are paired by where they cross
// and reconnected along the dateline, and every resulting ring is shifted
// back into the longitude range, with each hole assigned to the part that
// holds it.
//
// JVM artifact: the Java code links Edge objects through references and
// tells some points apart by object identity (an intersection that is the
// next edge's own start point, the shared MAX_COORDINATE marker). Here the
// edges live in one arena, linked by index, and every point carries an
// identity number handed out where Java allocates a Point; `same` compares
// identities, `equals` values (Point.equals).

use crate::document::DocError;
use crate::geometry::{Line, Polygon};
use crate::java_fmt::java_double;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// GeoPolygonDecomposer.DATELINE
const DATELINE: f64 = 180.0;

/// A point with the identity of the Java object it stands for.
#[derive(Clone, Copy, Debug)]
struct P {
    x: f64,
    y: f64,
    /// 0 is Edge.MAX_COORDINATE
    id: u32,
}

impl P {
    /// Point.equals (z is NaN in every point here)
    fn equals(&self, o: &P) -> bool {
        java_compare(self.x, o.x) == Ordering::Equal && java_compare(self.y, o.y) == Ordering::Equal
    }
    /// `==` on the Java objects
    fn same(&self, o: &P) -> bool {
        self.id == o.id
    }
    /// Point.hashCode / equals as a key
    fn key(&self) -> (u64, u64) {
        (canonical_bits(self.x), canonical_bits(self.y))
    }
    /// Point.toString: its WKT
    fn wkt(&self) -> String {
        format!("POINT ({} {})", java_double(self.x), java_double(self.y))
    }
}

/// Double.doubleToLongBits
fn canonical_bits(v: f64) -> u64 {
    if v.is_nan() {
        0x7ff8_0000_0000_0000
    } else {
        v.to_bits()
    }
}

/// Double.compare
fn java_compare(a: f64, b: f64) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => a.total_cmp(&b),
    }
}

const MAX_COORDINATE: P = P { x: f64::INFINITY, y: f64::INFINITY, id: 0 };

const NONE: usize = usize::MAX;

/// GeoPolygonDecomposer.Edge
#[derive(Clone, Debug)]
struct Edge {
    coordinate: P,
    next: usize,
    intersect: P,
    component: i32,
}

fn iae(reason: impl Into<String>) -> DocError {
    DocError::iae(reason)
}

struct Decomposer {
    arena: Vec<Edge>,
    next_id: u32,
}

impl Decomposer {
    fn point(&mut self, x: f64, y: f64) -> P {
        self.next_id += 1;
        P { x, y, id: self.next_id }
    }

    /// Edge(coordinate, next, intersection)
    fn edge_with(&mut self, coordinate: P, next: usize, intersect: P) -> Result<usize, DocError> {
        let i = self.arena.len();
        self.arena.push(Edge { coordinate, next: NONE, intersect, component: -1 });
        self.set_next(i, next)?;
        if next != NONE {
            self.arena[i].component = self.arena[next].component;
        }
        Ok(i)
    }

    /// Edge(coordinate, next)
    fn edge(&mut self, coordinate: P, next: usize) -> Result<usize, DocError> {
        self.edge_with(coordinate, next, MAX_COORDINATE)
    }

    /// Edge.setNext: a self-loop is an invalid shape
    fn set_next(&mut self, e: usize, next: usize) -> Result<(), DocError> {
        if next != NONE {
            if self.arena[e].coordinate.equals(&self.arena[next].coordinate) {
                return Err(iae(format!(
                    "Provided shape has duplicate consecutive coordinates at: {}",
                    self.arena[e].coordinate.wkt()
                )));
            }
            self.arena[e].next = next;
        }
        Ok(())
    }

    fn next(&self, e: usize) -> usize {
        self.arena[e].next
    }

    fn coord(&self, e: usize) -> P {
        self.arena[e].coordinate
    }

    /// Edge.setIntersection
    fn set_intersection(&mut self, e: usize, position: f64, dateline: f64) {
        let next = self.next(e);
        let intersect = if position == 0.0 {
            self.coord(e)
        } else if position == 1.0 {
            self.coord(next)
        } else {
            let (c, n) = (self.coord(e), self.coord(next));
            let y = c.y + position * (n.y - c.y);
            self.point(dateline, y)
        };
        self.arena[e].intersect = intersect;
    }
}

/// GeoPolygonDecomposer.decomposePolygon: the polygon split by the
/// datelines, its parts added to `collector`.
pub(crate) fn decompose_polygon(polygon: &Polygon, orientation: bool, collector: &mut Vec<Polygon>) -> Result<(), DocError> {
    if polygon.is_empty() {
        return Ok(());
    }
    let mut d = Decomposer { arena: Vec::new(), next_id: 0 };
    let shell = filter_ring(&polygon.shell)?;
    let mut holes = Vec::with_capacity(polygon.holes.len());
    let mut num_edges = shell.len() - 1; // the last point is repeated
    for hole in &polygon.holes {
        let hole = filter_ring(hole)?;
        num_edges += hole.len() - 1;
        validate_hole(&shell, &hole)?;
        holes.push(hole);
    }

    let mut edges = vec![NONE; num_edges];
    let mut hole_components = vec![NONE; holes.len()];
    let mut translated = false;
    let mut offset = create_edges(&mut d, 0, orientation, &shell, None, &mut edges, 0, &mut translated)?;
    for (i, hole) in holes.iter().enumerate() {
        let length = create_edges(&mut d, i as i32 + 1, orientation, &shell, Some(hole), &mut edges, offset, &mut translated)?;
        hole_components[i] = edges[offset];
        offset += length;
    }

    let mut num_holes = hole_components.len();
    let n = intersections(&mut d, DATELINE, &mut edges);
    num_holes = merge(&mut d, &edges, n, &mut hole_components, num_holes)?;
    let n = intersections(&mut d, -DATELINE, &mut edges);
    num_holes = merge(&mut d, &edges, n, &mut hole_components, num_holes)?;

    compose(&mut d, &mut edges, &hole_components, num_holes, collector)
}

/// filterRing: duplicated points and collinear points on vertical lines
/// removed (vertical lines do not cross the dateline).
fn filter_ring(ring: &Line) -> Result<Line, DocError> {
    let n = ring.len();
    let mut count = 2;
    for i in 1..n - 1 {
        if !skip_point(ring, i) {
            count += 1;
        }
    }
    if n == count {
        return Ok(Line { x: ring.x.clone(), y: ring.y.clone(), z: ring.z.clone() });
    }
    let mut lons = vec![0.0; count];
    let mut lats = vec![0.0; count];
    lats[0] = ring.y[0];
    lats[count - 1] = ring.y[0];
    lons[0] = ring.x[0];
    lons[count - 1] = ring.x[0];
    let mut c = 0;
    for i in 1..n - 1 {
        if !skip_point(ring, i) {
            c += 1;
            lats[c] = ring.y[i];
            lons[c] = ring.x[i];
        }
    }
    Line::ring(lons, lats, None)
}

fn skip_point(ring: &Line, i: usize) -> bool {
    let (x, y) = (&ring.x, &ring.y);
    if x[i - 1] == x[i] {
        if y[i - 1] == y[i] {
            // the same point
            return true;
        }
        if x[i - 1] == x[i + 1] && ((y[i - 1] > y[i]) != (y[i + 1] > y[i])) {
            // collinear: only points that go on in the same direction
            // (latitudes [1,2,3] drop 2, [1,2,-1] keep it)
            return true;
        }
    }
    false
}

fn validate_hole(shell: &Line, hole: &Line) -> Result<(), DocError> {
    let key = |x: f64, y: f64| (canonical_bits(x), canonical_bits(y));
    let exterior: HashSet<_> = (0..shell.len()).map(|i| key(shell.x[i], shell.y[i])).collect();
    let interior: HashSet<_> = (0..hole.len()).map(|i| key(hole.x[i], hole.y[i])).collect();
    if exterior.intersection(&interior).count() >= 2 {
        return Err(iae("Invalid polygon, interior cannot share more than one point with the exterior"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn create_edges(
    d: &mut Decomposer,
    component: i32,
    orientation: bool,
    shell: &Line,
    hole: Option<&Line>,
    edges: &mut [usize],
    offset: usize,
    translated: &mut bool,
) -> Result<usize, DocError> {
    // holes run the other way round than shells
    let direction = (component == 0) ^ orientation;
    let ring = hole.unwrap_or(shell);
    let mut points: Vec<(f64, f64)> = (0..ring.len()).map(|i| (ring.x[i], ring.y[i])).collect();
    let length = points.len() - 1;
    ring_edges(d, component, direction, !orientation, &mut points, edges, offset, length, translated)?;
    Ok(length)
}

/// ring: the ring's orientation from its signed area, the points
/// translated across the dateline where a shell turns the wrong way and
/// spans more than a hemisphere (and every hole of a translated shell).
#[allow(clippy::too_many_arguments)]
fn ring_edges(
    d: &mut Decomposer,
    component: i32,
    direction: bool,
    handedness: bool,
    points: &mut [(f64, f64)],
    edges: &mut [usize],
    toffset: usize,
    length: usize,
    translated: &mut bool,
) -> Result<(), DocError> {
    let mut signed_area = 0.0;
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    for i in 0..length {
        signed_area += points[i].0 * points[i + 1].1 - points[i].1 * points[i + 1].0;
        min_x = min_x.min(points[i].0);
        max_x = max_x.max(points[i].0);
    }
    // a tiny polygon's area can compute as zero: its orientation is
    // assumed right
    let mut orientation = if signed_area == 0.0 { handedness } else { signed_area < 0.0 };
    let rng = max_x - min_x;
    let incorrect_orientation = component == 0 && handedness != orientation;
    if (incorrect_orientation && (rng > DATELINE && rng != 2.0 * DATELINE)) || (*translated && component != 0) {
        translate(points);
        if component == 0 {
            *translated = true;
        }
        // ccw for shells, cw for holes after the translation
        if component == 0 || handedness == orientation {
            orientation = !orientation;
        }
    }
    concat(d, component, direction ^ orientation, points, edges, toffset, length)
}

/// translate: the eastern hemisphere (-180:0) moved to (180:360)
fn translate(points: &mut [(f64, f64)]) {
    for p in points {
        if p.0 < 0.0 {
            p.0 += 2.0 * DATELINE;
        }
    }
}

/// merge: the intersections pairwise, each pair connected along the
/// dateline; a hole that joins the shell is no longer a hole.
fn merge(d: &mut Decomposer, intersections: &[usize], length: usize, holes: &mut [usize], mut num_holes: usize) -> Result<usize, DocError> {
    let mut i = 0;
    while i < length {
        let e1 = intersections[i];
        let e2 = intersections[i + 1];
        let c2 = d.arena[e2].component;
        if c2 > 0 {
            num_holes -= 1;
            holes[(c2 - 1) as usize] = holes[num_holes];
            holes[num_holes] = NONE;
        }
        // connected only when the intersections pair up, and when the two
        // edges are not already joined by an edge along the dateline
        let (i1, i2) = (d.arena[e1].intersect, d.arena[e2].intersect);
        let e1_next = d.next(e1);
        let already_joined = d.coord(d.next(e1_next)).equals(&d.coord(e2))
            && d.coord(e1_next).x.abs() == DATELINE
            && d.coord(e2).x.abs() == DATELINE;
        if !i1.same(&MAX_COORDINATE) && !i2.same(&MAX_COORDINATE) && !already_joined {
            connect(d, e1, e2)?;
        }
        i += 2;
    }
    Ok(num_holes)
}

/// connect: the dateline intersection points inserted, joined by one edge
/// each way (the order of the edges' creation matters: each takes its
/// next edge's component)
fn connect(d: &mut Decomposer, inn: usize, out: usize) -> Result<(), DocError> {
    let in_intersect = d.arena[inn].intersect;
    let out_intersect = d.arena[out].intersect;
    let in_next = d.next(inn);
    let out_next = d.next(out);
    if !in_intersect.same(&d.coord(in_next)) {
        // the first edge has no point on the dateline
        let e1 = d.edge(in_intersect, in_next)?;
        if !out_intersect.same(&d.coord(out_next)) {
            // nor has the second
            let e2 = d.edge(out_intersect, out_next)?;
            let n = d.edge_with(in_intersect, e2, in_intersect)?;
            d.arena[inn].next = n;
        } else {
            // the second edge ends on the dateline
            let n = d.edge_with(in_intersect, out_next, in_intersect)?;
            d.arena[inn].next = n;
        }
        let n = d.edge_with(out_intersect, e1, out_intersect)?;
        d.arena[out].next = n;
    } else if in_next != out && !d.coord(inn).same(&out_intersect) {
        // the first edge ends on the dateline
        let e2 = d.edge_with(out_intersect, in_next, out_intersect)?;
        if !out_intersect.same(&d.coord(out_next)) {
            // the second has no point on it
            let e1 = d.edge(out_intersect, out_next)?;
            let n = d.edge_with(in_intersect, e1, in_intersect)?;
            d.arena[inn].next = n;
        } else {
            // the second ends on it too
            let n = d.edge_with(in_intersect, out_next, in_intersect)?;
            d.arena[inn].next = n;
        }
        d.arena[out].next = e2;
    }
    Ok(())
}

/// concat: the ring's points as a circular list of edges, written to
/// `edges` from `edge_offset`.
fn concat(
    d: &mut Decomposer,
    component: i32,
    direction: bool,
    points: &[(f64, f64)],
    edges: &mut [usize],
    edge_offset: usize,
    length: usize,
) -> Result<(), DocError> {
    let first = d.point(points[0].0, points[0].1);
    edges[edge_offset] = d.edge(first, NONE)?;
    for i in 1..length {
        let next_point = d.point(points[i].0, points[i].1);
        let prev = edges[edge_offset + i - 1];
        if direction {
            let e = d.edge(next_point, prev)?;
            d.arena[e].component = component;
            edges[edge_offset + i] = e;
        } else if !d.coord(prev).equals(&next_point) {
            let e = d.edge(next_point, NONE)?;
            edges[edge_offset + i] = e;
            d.arena[prev].next = e;
            d.arena[prev].component = component;
        } else {
            return Err(iae(format!("Provided shape has duplicate consecutive coordinates at: ({})", next_point.wkt())));
        }
    }
    if direction {
        d.set_next(edges[edge_offset], edges[edge_offset + length - 1])?;
        d.arena[edges[edge_offset]].component = component;
    } else {
        d.set_next(edges[edge_offset + length - 1], edges[edge_offset])?;
        d.arena[edges[edge_offset + length - 1]].component = component;
    }
    Ok(())
}

/// intersections: every edge's intersection with the vertical line at
/// `dateline` (MAX_COORDINATE when none), a hole that only touches it
/// cleared, then the edges sorted south to north by where they cross.
fn intersections(d: &mut Decomposer, dateline: f64, edges: &mut [usize]) -> usize {
    let mut num = 0;
    let mut max_component = 0;
    for &e in edges.iter() {
        let p1 = d.coord(e);
        let p2 = d.coord(d.next(e));
        d.arena[e].intersect = MAX_COORDINATE;
        let position = intersection(p1.x, p2.x, dateline);
        if !position.is_nan() {
            d.set_intersection(e, position, dateline);
            num += 1;
            max_component = max_component.max(d.arena[e].component);
        }
    }
    if max_component > 0 {
        // polygons touching the dateline are detected as intersections:
        // cleared here
        for i in 0..max_component {
            if clear_component_touching_dateline(d, edges, i + 1) {
                num -= 1;
            }
        }
    }
    // Arrays.sort: stable
    edges.sort_by(|&a, &b| java_compare(d.arena[a].intersect.y, d.arena[b].intersect.y));
    num
}

/// clearComponentTouchingDateline: a component with one intersection only
/// touches the dateline; that intersection is cleared.
fn clear_component_touching_dateline(d: &mut Decomposer, edges: &[usize], component: i32) -> bool {
    let mut found = NONE;
    for &e in edges {
        if !d.arena[e].intersect.same(&MAX_COORDINATE) && d.arena[e].component == component {
            if found == NONE {
                found = e;
            } else {
                return false;
            }
        }
    }
    if found != NONE {
        d.arena[found].intersect = MAX_COORDINATE;
    }
    found != NONE
}

/// edges: every component not visited yet walked, its coordinates its
/// own part's shell.
fn main_edges(d: &mut Decomposer, edges: &[usize], num_holes: usize, components: &mut Vec<Vec<Vec<P>>>) -> Result<Vec<usize>, DocError> {
    let mut main = Vec::with_capacity(edges.len());
    for &e in edges {
        if d.arena[e].component >= 0 {
            let mut partition = [0.0; 3];
            let id = -((components.len() + num_holes + 1) as i32);
            let length = component(d, e, id, Some(&mut main), &mut partition)?;
            components.push(vec![coordinates(d, e, length + 1, &partition)?]);
        }
    }
    Ok(main)
}

fn compose(d: &mut Decomposer, edges: &mut [usize], holes: &[usize], num_holes: usize, collector: &mut Vec<Polygon>) -> Result<(), DocError> {
    let mut components = Vec::new();
    let hole_points = hole_points(d, holes, num_holes)?;
    let mut main = main_edges(d, edges, num_holes, &mut components)?;
    assign(d, holes, &hole_points, num_holes, &mut main, &mut components)?;
    for component in &components {
        collector.push(build_polygon(component)?);
    }
    Ok(())
}

/// assign: each hole to the part whose edge lies next south of one of its
/// vertices on that vertex's line of longitude.
fn assign(
    d: &mut Decomposer,
    holes: &[usize],
    points: &[Vec<P>],
    num_holes: usize,
    edges: &mut [usize],
    components: &mut [Vec<Vec<P>>],
) -> Result<(), DocError> {
    for i in 0..num_holes {
        let h = holes[i];
        let current = d.edge(d.coord(h), d.next(h))?;
        d.arena[current].intersect = d.coord(current);
        let x = d.coord(current).x;
        let intersections = intersections(d, x, edges);
        if intersections == 0 {
            return Err(iae("Invalid shape: Hole is not within polygon"));
        }
        let key = d.arena[current].intersect.y;
        let pos = binary_search(&edges[..intersections], |e| java_compare(d.arena[e].intersect.y, key));
        let mut shared_vertex = false;
        if pos >= 0 {
            shared_vertex = d.arena[edges[pos as usize]].intersect.equals(&d.coord(current));
            if !shared_vertex {
                return Err(iae("Invalid shape: Hole is not within polygon"));
            }
        }
        let index = if shared_vertex || pos == -1 { 0 } else { (-(pos + 2)) as usize };
        let component = -d.arena[edges[index]].component - num_holes as i32 - 1;
        let Some(part) = usize::try_from(component).ok().and_then(|c| components.get_mut(c)) else {
            // Java's IndexOutOfBoundsException
            return Err(DocError {
                java: true,
                ..DocError::new("index_out_of_bounds_exception", format!("Index {component} out of bounds for length {}", components.len()))
            });
        };
        part.push(points[i].clone());
    }
    Ok(())
}

/// Arrays.binarySearch(a, from, to, key, c): an index of a match, else
/// -(insertion point) - 1
fn binary_search(a: &[usize], cmp: impl Fn(usize) -> Ordering) -> i64 {
    let (mut low, mut high) = (0i64, a.len() as i64 - 1);
    while low <= high {
        let mid = (low + high) >> 1;
        match cmp(a[mid as usize]) {
            Ordering::Less => low = mid + 1,
            Ordering::Greater => high = mid - 1,
            Ordering::Equal => return mid,
        }
    }
    -(low + 1)
}

/// component: every edge of the ring given the id and shifted by the
/// dateline; with `edges`, a ring that passes a point twice is split there
/// into two components.
fn component(d: &mut Decomposer, edge: usize, id: i32, mut edges: Option<&mut Vec<usize>>, partition: &mut [f64; 3]) -> Result<usize, DocError> {
    // a coordinate not on the dateline
    let mut any = edge;
    while d.coord(any).x == DATELINE || d.coord(any).x == -DATELINE {
        any = d.next(any);
        if any == edge {
            break;
        }
    }
    let ax = d.coord(any).x;
    let shift_offset = if ax > DATELINE {
        DATELINE
    } else if ax < -DATELINE {
        -DATELINE
    } else {
        0.0
    };

    let mut length = 0;
    let mut connected_components = 0;
    // where to split the edges when there are two connected components;
    // from 1, as the source coordinate is shared
    let mut split_index = 1usize;
    let mut current = edge;
    let mut prev = edge;
    // the source and sink of each visited coordinate
    let mut visited: HashMap<(u64, u64), (usize, usize)> = HashMap::new();
    loop {
        let c = d.coord(current);
        d.arena[current].coordinate = shift(d, c, shift_offset);
        d.arena[current].component = id;

        if let Some(edges) = edges.as_deref_mut() {
            let key = d.coord(current).key();
            if let Some(&(_, first_appearance)) = visited.get(&key) {
                // a closed loop: two connected components, sliced apart
                let cc = d.coord(current);
                partition[0] = cc.x;
                partition[1] = cc.y;
                partition[2] = f64::NAN;
                if connected_components > 0 && d.next(current) != edge {
                    return Err(iae("Shape contains more than one shared point"));
                }
                // a negative id marks the edge visited for edges(...);
                // the separated component is to be visited
                let visit_id = -id;
                let temp = d.next(first_appearance);
                d.arena[first_appearance].next = d.next(current);
                d.arena[current].next = temp;
                d.arena[current].component = visit_id;
                // back to this coordinate, marking the edges not visited
                loop {
                    d.arena[prev].component = visit_id;
                    // (Java's NullPointerException when it is not there)
                    prev = match visited.get(&d.coord(prev).key()) {
                        Some(&(source, _)) => source,
                        None => return Err(DocError { java: true, ..DocError::new("null_pointer_exception", "") }),
                    };
                    split_index += 1;
                    if d.coord(current).equals(&d.coord(prev)) {
                        break;
                    }
                }
                connected_components += 1;
            } else {
                visited.insert(key, (prev, current));
            }
            edges.push(current);
            prev = current;
        }
        length += 1;
        if connected_components != 0 {
            break;
        }
        current = d.next(current);
        if current == edge {
            break;
        }
    }
    Ok(if split_index != 1 { length - split_index } else { length })
}

/// coordinates: the component's coordinates from the edge after the given
/// one; a ring that does not close crosses itself.
fn coordinates(d: &Decomposer, mut component: usize, n: usize, partition: &[f64; 3]) -> Result<Vec<P>, DocError> {
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        component = d.next(component);
        out.push(d.coord(component));
    }
    if !out[0].equals(&out[n - 1]) {
        let at = if partition[2].is_nan() {
            format!("{},{}", java_double(partition[0]), java_double(partition[1]))
        } else {
            format!("{},{},{}", java_double(partition[0]), java_double(partition[1]), java_double(partition[2]))
        };
        return Err(iae(format!("Self-intersection at or near point [{at}]")));
    }
    Ok(out)
}

/// buildPolygon: the shell's longitudes normalized keeping -180 (Lucene's
/// tessellator tells +180 and -180 apart), the holes' as usual.
fn build_polygon(polygon: &[Vec<P>]) -> Result<Polygon, DocError> {
    let mut holes = Vec::with_capacity(polygon.len().saturating_sub(1));
    for coords in &polygon[1..] {
        // no hole is on the dateline: those were merged into the shell
        let x = coords.iter().map(|p| crate::geo::normalize_lon(p.x)).collect();
        let y = coords.iter().map(|p| normalize_lat(p.y)).collect();
        holes.push(Line::ring(x, y, None)?);
    }
    let shell = &polygon[0];
    let x = shell.iter().map(|p| normalize_lon_minus_180_inclusive(p.x)).collect();
    let y = shell.iter().map(|p| normalize_lat(p.y)).collect();
    Polygon::new(Line::ring(x, y, None)?, holes)
}

fn hole_points(d: &mut Decomposer, holes: &[usize], num_holes: usize) -> Result<Vec<Vec<P>>, DocError> {
    let mut points = Vec::with_capacity(num_holes);
    for (i, &h) in holes.iter().enumerate().take(num_holes) {
        let mut partition = [0.0; 3];
        // marked visited by the inverted sign
        let length = component(d, h, -(i as i32 + 1), None, &mut partition)?;
        points.push(coordinates(d, h, length + 1, &partition)?);
    }
    Ok(points)
}

/// normalizeLonMinus180Inclusive
fn normalize_lon_minus_180_inclusive(lon: f64) -> f64 {
    if lon.abs() > 180.0 {
        crate::geo::normalize_lon(lon)
    } else {
        lon
    }
}

/// GeoUtils.normalizeLat
fn normalize_lat(lat: f64) -> f64 {
    let mut lat = lat;
    if !(-90.0..=90.0).contains(&lat) {
        lat = crate::geo::centered_modulus(lat, 360.0);
        if lat < -90.0 {
            lat = -180.0 - lat;
        } else if lat > 90.0 {
            lat = 180.0 - lat;
        }
    }
    // avoid -0.0
    lat + 0.0
}

/// shift: a new point moved by twice the dateline, unless the offset is 0
fn shift(d: &mut Decomposer, coordinate: P, dateline: f64) -> P {
    if dateline == 0.0 {
        coordinate
    } else {
        d.point(-2.0 * dateline + coordinate.x, coordinate.y)
    }
}

/// intersection: where in (0..1] the segment crosses the vertical line at
/// `dateline`, NaN when it does not
fn intersection(p1x: f64, p2x: f64, dateline: f64) -> f64 {
    if p1x == p2x && p1x != dateline {
        f64::NAN
    } else if p1x == p2x && p1x == dateline {
        1.0
    } else {
        let t = (dateline - p1x) / (p2x - p1x);
        if t > 1.0 || t <= 0.0 {
            f64::NAN
        } else {
            t
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(c: [f64; 4]) -> Line {
        let [x0, y0, x1, y1] = c;
        Line::ring(vec![x0, x1, x1, x0, x0], vec![y0, y0, y1, y1, y0], None).unwrap()
    }

    fn decompose(p: Polygon) -> Result<Vec<Polygon>, DocError> {
        let mut out = Vec::new();
        decompose_polygon(&p, true, &mut out)?;
        Ok(out)
    }

    #[test]
    fn a_polygon_inside_the_range_stays_whole() {
        let out = decompose(Polygon::new(square([0.0, 0.0, 10.0, 10.0]), Vec::new()).unwrap()).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].shell.len(), 5);
    }

    #[test]
    fn a_polygon_over_the_dateline_splits_in_two() {
        // 170 .. 190 east: both sides of the dateline
        let out = decompose(Polygon::new(square([170.0, 0.0, 190.0, 20.0]), Vec::new()).unwrap()).unwrap();
        assert_eq!(out.len(), 2);
        for p in &out {
            assert!(p.shell.x.iter().all(|x| (-180.0..=180.0).contains(x)), "{:?}", p.shell.x);
        }
    }

    #[test]
    fn a_clockwise_polygon_wider_than_a_hemisphere_is_translated() {
        // 170 → -170 drawn the short way across the dateline
        let shell = Line::ring(vec![170.0, -170.0, -170.0, 170.0, 170.0], vec![0.0, 0.0, 20.0, 20.0, 0.0], None).unwrap();
        let out = decompose(Polygon::new(shell, Vec::new()).unwrap()).unwrap();
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn duplicate_consecutive_points_are_filtered() {
        let shell = Line::ring(vec![0.0, 10.0, 10.0, 10.0, 0.0, 0.0], vec![0.0, 0.0, 0.0, 10.0, 10.0, 0.0], None).unwrap();
        let out = decompose(Polygon::new(shell, Vec::new()).unwrap()).unwrap();
        assert_eq!(out[0].shell.len(), 5);
    }
}
