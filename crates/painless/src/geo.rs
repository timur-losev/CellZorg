// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/org.elasticsearch.txt
//     (GeoPoint, GeoBoundingBox)
//   server/src/main/java/org/elasticsearch/common/geo/GeoPoint.java
//   server/src/main/java/org/elasticsearch/common/geo/BoundingBox.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The geo values a script sees: GeoPoint (a latitude and a longitude,
// equal by value, printed as "lat, lon") and GeoBoundingBox (its top left
// and bottom right points, printed as BBOX (left, right, top, bottom)).
// The whitelist gives GeoPoint its two constructors and getLat/getLon,
// GeoBoundingBox topLeft and bottomRight; their equals, hashCode and
// toString are Object's, as the classes override them.
//
// JVM artifact: GeoPoint is mutable in Java (reset), and the doc values
// hand out the same instances again; no whitelisted method mutates one,
// so the values here are immutable.

use std::rc::Rc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT};
use crate::value::Value;

pub const GEO_POINT: &str = "org.elasticsearch.common.geo.GeoPoint";
pub const GEO_BOUNDING_BOX: &str = "org.elasticsearch.common.geo.GeoBoundingBox";

/// A GeoPoint's coordinates
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub lat: f64,
    pub lon: f64,
}

/// GeoPoint.equals: Double.compare of each coordinate (NaN equals NaN,
/// -0.0 differs from 0.0)
impl PartialEq for Point {
    fn eq(&self, o: &Point) -> bool {
        let same = |a: f64, b: f64| (a.is_nan() && b.is_nan()) || a.total_cmp(&b).is_eq();
        same(self.lat, o.lat) && same(self.lon, o.lon)
    }
}

impl Point {
    /// GeoPoint.hashCode
    pub fn java_hash_code(&self) -> i32 {
        let bits = |v: f64| -> i64 {
            if v == 0.0 {
                // `v != +0.0d` is false for both zeros
                0
            } else if v.is_nan() {
                0x7ff8000000000000
            } else {
                v.to_bits() as i64
            }
        };
        let long_hash = |t: i64| (t ^ ((t as u64) >> 32) as i64) as i32;
        let result = long_hash(bits(self.lat));
        result.wrapping_mul(31).wrapping_add(long_hash(bits(self.lon)))
    }

    /// GeoPoint.toString
    pub fn to_java_string(&self) -> String {
        format!("{}, {}", es_data::java_fmt::java_double(self.lat), es_data::java_fmt::java_double(self.lon))
    }
}

/// A GeoBoundingBox's corners
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundingBox {
    pub top_left: Point,
    pub bottom_right: Point,
}

impl BoundingBox {
    /// BoundingBox.toString: left, right, top, bottom
    pub fn to_java_string(&self) -> String {
        let d = es_data::java_fmt::java_double;
        format!(
            "BBOX ({}, {}, {}, {})",
            d(self.top_left.lon),
            d(self.bottom_right.lon),
            d(self.top_left.lat),
            d(self.bottom_right.lat)
        )
    }

    /// BoundingBox.hashCode: Objects.hash(topLeft, bottomRight)
    pub fn java_hash_code(&self) -> i32 {
        31i32.wrapping_add(self.top_left.java_hash_code()).wrapping_mul(31).wrapping_add(self.bottom_right.java_hash_code())
    }
}

pub fn resolve_class(name: &str) -> Option<&'static str> {
    match name {
        "GeoPoint" | GEO_POINT => Some(GEO_POINT),
        "GeoBoundingBox" | GEO_BOUNDING_BOX => Some(GEO_BOUNDING_BOX),
        _ => None,
    }
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    match class {
        GEO_POINT => Some(&[GEO_POINT, OBJECT]),
        GEO_BOUNDING_BOX => Some(&[GEO_BOUNDING_BOX, OBJECT]),
        _ => None,
    }
}

pub fn constructor(class: &str, arity: usize) -> Option<Sig> {
    match (class, arity) {
        (GEO_POINT, 0) => Some(Sig { params: Vec::new(), ret: Ty::Void }),
        (GEO_POINT, 2) => Some(Sig { params: vec![Ty::Prim(Prim::Double), Ty::Prim(Prim::Double)], ret: Ty::Void }),
        _ => None,
    }
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let point = || Ty::class(GEO_POINT);
    match (class, name, arity) {
        (GEO_POINT, "getLat" | "getLon", 0) => Some(Sig { params: Vec::new(), ret: Ty::Prim(Prim::Double) }),
        (GEO_POINT | GEO_BOUNDING_BOX, "hashCode", 0) => Some(Sig { params: Vec::new(), ret: Ty::Prim(Prim::Int) }),
        (GEO_BOUNDING_BOX, "topLeft" | "bottomRight", 0) => Some(Sig { params: Vec::new(), ret: point() }),
        _ => None,
    }
}

pub fn point_value(lat: f64, lon: f64) -> Value {
    Value::Obj(crate::time::Obj::GeoPoint(Rc::new(Point { lat, lon })))
}

pub fn box_value(top_left: Point, bottom_right: Point) -> Value {
    Value::Obj(crate::time::Obj::GeoBox(Rc::new(BoundingBox { top_left, bottom_right })))
}

/// new GeoPoint() and new GeoPoint(double, double)
pub fn construct(args: &[Value]) -> Result<Value, Cause> {
    match args {
        [] => Ok(point_value(0.0, 0.0)),
        [lat, lon] => Ok(point_value(lat.as_f64().unwrap_or(0.0), lon.as_f64().unwrap_or(0.0))),
        _ => unreachable!("the constructors take none or two arguments"),
    }
}

pub fn point_call(this: &Point, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match (name, args.len()) {
        ("getLat", 0) => Ok(Value::Double(this.lat)),
        ("getLon", 0) => Ok(Value::Double(this.lon)),
        ("hashCode", 0) => Ok(Value::Int(this.java_hash_code())),
        (n, a) => Err(Cause::new("unsupported_operation_exception", format!("method [{GEO_POINT}, {n}/{a}] is not supported yet"))),
    }
}

pub fn box_call(this: &BoundingBox, name: &str, args: &[Value]) -> Result<Value, Cause> {
    match (name, args.len()) {
        ("topLeft", 0) => Ok(point_value(this.top_left.lat, this.top_left.lon)),
        ("bottomRight", 0) => Ok(point_value(this.bottom_right.lat, this.bottom_right.lon)),
        ("hashCode", 0) => Ok(Value::Int(this.java_hash_code())),
        (n, a) => {
            Err(Cause::new("unsupported_operation_exception", format!("method [{GEO_BOUNDING_BOX}, {n}/{a}] is not supported yet")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_print_compare_and_hash_as_java_does() {
        let p = Point { lat: 41.12, lon: -71.34 };
        assert_eq!(p.to_java_string(), "41.12, -71.34");
        assert_eq!(Point { lat: 1.0, lon: 2.0 }.to_java_string(), "1.0, 2.0");
        assert_eq!(p, Point { lat: 41.12, lon: -71.34 });
        assert_ne!(Point { lat: 0.0, lon: 0.0 }, Point { lat: -0.0, lon: 0.0 });
        assert_eq!(Point { lat: 0.0, lon: 0.0 }.java_hash_code(), 0);
        // Long.hashCode(doubleToLongBits(1.0)) = 0x3ff00000 = 1072693248
        assert_eq!(Point { lat: 1.0, lon: 0.0 }.java_hash_code(), 1072693248i32.wrapping_mul(31));
        let b = BoundingBox { top_left: Point { lat: 2.0, lon: 1.0 }, bottom_right: Point { lat: -2.0, lon: 3.0 } };
        assert_eq!(b.to_java_string(), "BBOX (1.0, 3.0, 2.0, -2.0)");
    }
}
