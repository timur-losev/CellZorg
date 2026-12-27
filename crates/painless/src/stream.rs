// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.util.stream.txt
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.util.txt
//     (Collection.stream, Optional, OptionalInt/Long/Double, PrimitiveIterator,
//      Spliterator, Int/Long/DoubleSummaryStatistics)
//   modules/lang-painless/src/main/resources/org/elasticsearch/painless/java.util.function.txt
//   modules/lang-painless/src/main/java/org/elasticsearch/painless/api/Augmentation.java
//     (the @script_aware terminal operations: a cancellation poll per element)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The java.util.stream API a script may use. What a script sees of the
// JDK's streams (the order lambdas run in, what a short-circuiting or a
// sized pipeline skips, the classes, strings and failures) was observed
// on a live Elasticsearch 9.6.0 node; no JDK source was consulted.
//
// A pipeline is lazy: its source, the stages added to it, and a terminal
// operation that runs it. Each element is pulled from the source and
// pushed through every stage into the terminal before the next is pulled,
// so lambdas run element by element as the JDK's sinks run them. A sorted
// stage holds the elements until the source is drained, then pushes them
// on. A limit, a findFirst or a match that has its answer stops the pulls.
// A count over a pipeline whose size is known runs nothing.
//
// JVM artifact: the JDK's spliterators, sinks and node buffers; one
// pull-and-push loop over Rust values stands for them.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use crate::error::Cause;
use crate::lookup::Sig;
use crate::types::{Prim, Ty, OBJECT};
use crate::value::{JMap, Value};

type R<T> = Result<T, Cause>;
type ListRef = Rc<RefCell<Vec<Value>>>;

pub const BASE_STREAM: &str = "java.util.stream.BaseStream";
pub const STREAM: &str = "java.util.stream.Stream";
pub const INT_STREAM: &str = "java.util.stream.IntStream";
pub const LONG_STREAM: &str = "java.util.stream.LongStream";
pub const DOUBLE_STREAM: &str = "java.util.stream.DoubleStream";
pub const COLLECTOR: &str = "java.util.stream.Collector";
pub const COLLECTORS: &str = "java.util.stream.Collectors";
pub const OPTIONAL: &str = "java.util.Optional";
pub const OPTIONAL_INT: &str = "java.util.OptionalInt";
pub const OPTIONAL_LONG: &str = "java.util.OptionalLong";
pub const OPTIONAL_DOUBLE: &str = "java.util.OptionalDouble";
pub const PRIMITIVE_ITERATOR: &str = "java.util.PrimitiveIterator";
pub const OF_INT: &str = "java.util.PrimitiveIterator$OfInt";
pub const OF_LONG: &str = "java.util.PrimitiveIterator$OfLong";
pub const OF_DOUBLE: &str = "java.util.PrimitiveIterator$OfDouble";
pub const SPLITERATOR: &str = "java.util.Spliterator";
pub const SPLITERATOR_OF_PRIMITIVE: &str = "java.util.Spliterator$OfPrimitive";
pub const SPLITERATOR_OF_INT: &str = "java.util.Spliterator$OfInt";
pub const SPLITERATOR_OF_LONG: &str = "java.util.Spliterator$OfLong";
pub const SPLITERATOR_OF_DOUBLE: &str = "java.util.Spliterator$OfDouble";
pub const INT_STATS: &str = "java.util.IntSummaryStatistics";
pub const LONG_STATS: &str = "java.util.LongSummaryStatistics";
pub const DOUBLE_STATS: &str = "java.util.DoubleSummaryStatistics";

/// Spliterator's characteristics (constants of the public API)
const DISTINCT: i32 = 0x1;
const SORTED: i32 = 0x4;
const ORDERED: i32 = 0x10;
const SIZED: i32 = 0x40;
const NONNULL: i32 = 0x100;
const IMMUTABLE: i32 = 0x400;
const CONCURRENT: i32 = 0x1000;
const SUBSIZED: i32 = 0x4000;

fn jdk(frames: &[&str]) -> Vec<String> {
    frames.iter().map(|f| format!("java.base/java.util.{f}")).collect()
}

fn fail(kind: &str, reason: Option<&str>, frames: &[&str]) -> Cause {
    let mut c = match reason {
        Some(r) => Cause::new(kind, r),
        None => Cause::null_reason(kind),
    };
    c.frames = jdk(frames);
    c
}

fn unsupported(what: String) -> Cause {
    Cause::new("unsupported_operation_exception", format!("{what} is not supported yet"))
}

/// The kind of element a stream carries: objects, or an int, long or
/// double stream's primitives
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Ref,
    Int,
    Long,
    Double,
}

impl Shape {
    pub fn interface(self) -> &'static str {
        match self {
            Shape::Ref => STREAM,
            Shape::Int => INT_STREAM,
            Shape::Long => LONG_STREAM,
            Shape::Double => DOUBLE_STREAM,
        }
    }

    fn pipeline(self) -> &'static str {
        match self {
            Shape::Ref => "ReferencePipeline",
            Shape::Int => "IntPipeline",
            Shape::Long => "LongPipeline",
            Shape::Double => "DoublePipeline",
        }
    }

    fn optional(self) -> &'static str {
        match self {
            Shape::Ref => OPTIONAL,
            Shape::Int => OPTIONAL_INT,
            Shape::Long => OPTIONAL_LONG,
            Shape::Double => OPTIONAL_DOUBLE,
        }
    }

    fn stats(self) -> &'static str {
        match self {
            Shape::Int => INT_STATS,
            Shape::Long => LONG_STATS,
            _ => DOUBLE_STATS,
        }
    }

    /// Spliterators.iterator's adapter class (Spliterators$NAdapter)
    fn adapter(self) -> (&'static str, u32, &'static str, u32, u32) {
        // the class, nextX's line, nextX, forEachRemaining's line, and the
        // line of PrimitiveIterator$OfX.next calling nextX
        match self {
            Shape::Ref => ("Spliterators$1Adapter", 676, "next", 687, 0),
            Shape::Int => ("Spliterators$2Adapter", 735, "nextInt", 744, 129),
            Shape::Long => ("Spliterators$3Adapter", 790, "nextLong", 799, 197),
            Shape::Double => ("Spliterators$4Adapter", 845, "nextDouble", 854, 264),
        }
    }

    fn wrapping(self) -> &'static str {
        match self {
            Shape::Ref => "java.util.stream.StreamSpliterators$WrappingSpliterator",
            Shape::Int => "java.util.stream.StreamSpliterators$IntWrappingSpliterator",
            Shape::Long => "java.util.stream.StreamSpliterators$LongWrappingSpliterator",
            Shape::Double => "java.util.stream.StreamSpliterators$DoubleWrappingSpliterator",
        }
    }

    fn prim(self) -> Option<Prim> {
        match self {
            Shape::Ref => None,
            Shape::Int => Some(Prim::Int),
            Shape::Long => Some(Prim::Long),
            Shape::Double => Some(Prim::Double),
        }
    }

    /// A lambda's result as an element of this shape (the interface
    /// method's primitive return)
    fn result(self, v: Value) -> R<Value> {
        match self.prim() {
            Some(p) => crate::augmentation::functional_result(v, p),
            None => Ok(v),
        }
    }

    /// asLongStream / asDoubleStream: a primitive widened
    fn widen(self, v: Value) -> Value {
        match self {
            Shape::Long => v.as_i64().map_or(v, Value::Long),
            Shape::Double => v.as_f64().map_or(v, Value::Double),
            _ => v,
        }
    }

    fn of_interface(class: &str) -> Option<Shape> {
        Some(match class {
            STREAM => Shape::Ref,
            INT_STREAM => Shape::Int,
            LONG_STREAM => Shape::Long,
            DOUBLE_STREAM => Shape::Double,
            _ => return None,
        })
    }
}

/// The classes of the stream objects made here: the JDK's pipeline stage
/// classes (the anonymous classes of each operation), by what they are
const PIPELINE_CLASSES: &[(&str, Shape)] = &[
    ("java.util.stream.ReferencePipeline$Head", Shape::Ref),
    ("java.util.stream.ReferencePipeline$1", Shape::Ref),
    ("java.util.stream.ReferencePipeline$2", Shape::Ref),
    ("java.util.stream.ReferencePipeline$3", Shape::Ref),
    ("java.util.stream.ReferencePipeline$7", Shape::Ref),
    ("java.util.stream.ReferencePipeline$15", Shape::Ref),
    ("java.util.stream.SortedOps$OfRef", Shape::Ref),
    ("java.util.stream.DistinctOps$1", Shape::Ref),
    ("java.util.stream.SliceOps$1", Shape::Ref),
    ("java.util.stream.IntPipeline$1", Shape::Ref),
    ("java.util.stream.LongPipeline$1", Shape::Ref),
    ("java.util.stream.DoublePipeline$1", Shape::Ref),
    ("java.util.stream.IntPipeline$Head", Shape::Int),
    ("java.util.stream.IntPipeline$4", Shape::Int),
    ("java.util.stream.IntPipeline$7", Shape::Int),
    ("java.util.stream.IntPipeline$9", Shape::Int),
    ("java.util.stream.IntPipeline$10", Shape::Int),
    ("java.util.stream.IntPipeline$11", Shape::Int),
    ("java.util.stream.SortedOps$OfInt", Shape::Int),
    ("java.util.stream.SliceOps$2", Shape::Int),
    ("java.util.stream.ReferencePipeline$4", Shape::Int),
    ("java.util.stream.ReferencePipeline$8", Shape::Int),
    ("java.util.stream.LongPipeline$4", Shape::Int),
    ("java.util.stream.DoublePipeline$3", Shape::Int),
    ("java.util.stream.LongPipeline$Head", Shape::Long),
    ("java.util.stream.LongPipeline$3", Shape::Long),
    ("java.util.stream.LongPipeline$6", Shape::Long),
    ("java.util.stream.LongPipeline$8", Shape::Long),
    ("java.util.stream.LongPipeline$9", Shape::Long),
    ("java.util.stream.LongPipeline$10", Shape::Long),
    ("java.util.stream.SortedOps$OfLong", Shape::Long),
    ("java.util.stream.SliceOps$3", Shape::Long),
    ("java.util.stream.ReferencePipeline$5", Shape::Long),
    ("java.util.stream.ReferencePipeline$10", Shape::Long),
    ("java.util.stream.IntPipeline$2", Shape::Long),
    ("java.util.stream.IntPipeline$5", Shape::Long),
    ("java.util.stream.DoublePipeline$4", Shape::Long),
    ("java.util.stream.DoublePipeline$Head", Shape::Double),
    ("java.util.stream.DoublePipeline$2", Shape::Double),
    ("java.util.stream.DoublePipeline$5", Shape::Double),
    ("java.util.stream.DoublePipeline$8", Shape::Double),
    ("java.util.stream.DoublePipeline$9", Shape::Double),
    ("java.util.stream.SortedOps$OfDouble", Shape::Double),
    ("java.util.stream.SliceOps$4", Shape::Double),
    ("java.util.stream.ReferencePipeline$6", Shape::Double),
    ("java.util.stream.ReferencePipeline$9", Shape::Double),
    ("java.util.stream.IntPipeline$3", Shape::Double),
    ("java.util.stream.IntPipeline$6", Shape::Double),
    ("java.util.stream.LongPipeline$2", Shape::Double),
    ("java.util.stream.LongPipeline$5", Shape::Double),
];

fn pipeline_class(name: &str) -> Option<(&'static str, Shape)> {
    PIPELINE_CLASSES.iter().find(|(c, _)| *c == name).copied()
}

/// The class of the stage an operation adds: (the stream's own pipeline's
/// anonymous class number, by operation and resulting shape)
fn stage_class(from: Shape, op: &str) -> &'static str {
    let name = match (from, op) {
        (Shape::Ref, "unordered") => "ReferencePipeline$1",
        (Shape::Ref, "filter") => "ReferencePipeline$2",
        (Shape::Ref, "map") => "ReferencePipeline$3",
        (Shape::Ref, "mapToInt") => "ReferencePipeline$4",
        (Shape::Ref, "mapToLong") => "ReferencePipeline$5",
        (Shape::Ref, "mapToDouble") => "ReferencePipeline$6",
        (Shape::Ref, "flatMap") => "ReferencePipeline$7",
        (Shape::Ref, "flatMapToInt") => "ReferencePipeline$8",
        (Shape::Ref, "flatMapToDouble") => "ReferencePipeline$9",
        (Shape::Ref, "flatMapToLong") => "ReferencePipeline$10",
        (Shape::Ref, "peek") => "ReferencePipeline$15",
        (Shape::Ref, "sorted") => "SortedOps$OfRef",
        (Shape::Ref, "distinct") => "DistinctOps$1",
        (Shape::Ref, "slice") => "SliceOps$1",
        (Shape::Int, "mapToObj" | "boxed") => "IntPipeline$1",
        (Shape::Int, "asLongStream") => "IntPipeline$2",
        (Shape::Int, "asDoubleStream") => "IntPipeline$3",
        (Shape::Int, "map") => "IntPipeline$4",
        (Shape::Int, "mapToLong") => "IntPipeline$5",
        (Shape::Int, "mapToDouble") => "IntPipeline$6",
        (Shape::Int, "flatMap") => "IntPipeline$7",
        (Shape::Int, "unordered") => "IntPipeline$9",
        (Shape::Int, "filter") => "IntPipeline$10",
        (Shape::Int, "peek") => "IntPipeline$11",
        (Shape::Int, "sorted") => "SortedOps$OfInt",
        (Shape::Int, "slice") => "SliceOps$2",
        (Shape::Int, "distinct") => "ReferencePipeline$4",
        (Shape::Long, "mapToObj" | "boxed") => "LongPipeline$1",
        (Shape::Long, "asDoubleStream") => "LongPipeline$2",
        (Shape::Long, "map") => "LongPipeline$3",
        (Shape::Long, "mapToInt") => "LongPipeline$4",
        (Shape::Long, "mapToDouble") => "LongPipeline$5",
        (Shape::Long, "flatMap") => "LongPipeline$6",
        (Shape::Long, "unordered") => "LongPipeline$8",
        (Shape::Long, "filter") => "LongPipeline$9",
        (Shape::Long, "peek") => "LongPipeline$10",
        (Shape::Long, "sorted") => "SortedOps$OfLong",
        (Shape::Long, "slice") => "SliceOps$3",
        (Shape::Long, "distinct") => "ReferencePipeline$5",
        (Shape::Double, "mapToObj" | "boxed") => "DoublePipeline$1",
        (Shape::Double, "map") => "DoublePipeline$2",
        (Shape::Double, "mapToInt") => "DoublePipeline$3",
        (Shape::Double, "mapToLong") => "DoublePipeline$4",
        (Shape::Double, "flatMap") => "DoublePipeline$5",
        (Shape::Double, "filter") => "DoublePipeline$8",
        (Shape::Double, "peek") => "DoublePipeline$9",
        (Shape::Double, "sorted") => "SortedOps$OfDouble",
        (Shape::Double, "slice") => "SliceOps$4",
        (Shape::Double, "distinct") => "ReferencePipeline$6",
        _ => return head_class(from),
    };
    PIPELINE_CLASSES
        .iter()
        .find(|(c, _)| c.strip_prefix("java.util.stream.") == Some(name))
        .map(|(c, _)| *c)
        .unwrap_or_else(|| head_class(from))
}

fn head_class(shape: Shape) -> &'static str {
    match shape {
        Shape::Ref => "java.util.stream.ReferencePipeline$Head",
        Shape::Int => "java.util.stream.IntPipeline$Head",
        Shape::Long => "java.util.stream.LongPipeline$Head",
        Shape::Double => "java.util.stream.DoublePipeline$Head",
    }
}

/// Where a pipeline's elements come from
enum Source {
    /// a list, bound late (its size taken when the first element is
    /// pulled), its elements read live; changes to it are counted
    List { list: ListRef, cursor: usize, bound: Option<(usize, crate::iterator::Expect)> },
    /// a map's view: its elements as it has them when the first is pulled,
    /// its size compared once the walk ends (DIVERGENCES D-0100)
    View { view: crate::value::View, map: Rc<RefCell<JMap>>, bound: Option<(Vec<Value>, usize)>, cursor: usize },
    /// an array (IntStream.of) and the elements of anything else, read
    /// from `items` up to `end`
    Array { items: ListRef, cursor: usize, end: usize, class: &'static str },
    /// IntStream.range and LongStream.range: the next value and the last
    Range { next: i64, last: i64 },
    /// Stream.concat: the first stream's elements, then the second's
    Concat(Box<Puller>, Box<Puller>),
    Empty,
}

/// How the source's characteristics read (Spliterator.characteristics)
impl Source {
    fn characteristics(&self) -> i32 {
        match self {
            Source::List { .. } => ORDERED | SIZED | SUBSIZED,
            Source::View { view, map, .. } => {
                let linked = !map.borrow().hashed;
                let distinct = if matches!(view, crate::value::View::Values) { 0 } else { DISTINCT };
                if linked {
                    distinct | ORDERED | SIZED | SUBSIZED
                } else {
                    distinct | SIZED
                }
            }
            Source::Array { .. } => ORDERED | SIZED | SUBSIZED | IMMUTABLE,
            Source::Range { .. } => ORDERED | SIZED | SUBSIZED | IMMUTABLE | NONNULL | DISTINCT | SORTED,
            Source::Concat(a, b) => {
                let (x, y) = (a.characteristics(), b.characteristics());
                let both = x & y & (ORDERED | DISTINCT | SORTED | SIZED | SUBSIZED | NONNULL);
                // two sorted or distinct halves are not so together
                both & !(DISTINCT | SORTED)
            }
            Source::Empty => SIZED | SUBSIZED,
        }
    }

    /// The elements left, when known
    fn size(&self) -> Option<i64> {
        match self {
            Source::List { list, cursor, bound } => {
                let end = bound.as_ref().map_or(list.borrow().len(), |(fence, _)| *fence);
                Some(end.saturating_sub(*cursor) as i64)
            }
            Source::View { map, bound, cursor, .. } => {
                Some(bound.as_ref().map_or(map.borrow().len(), |(items, _)| items.len()).saturating_sub(*cursor) as i64)
            }
            Source::Array { cursor, end, .. } => Some(end.saturating_sub(*cursor) as i64),
            Source::Range { next, last } => Some(if next > last { 0 } else { (*last as i128 - *next as i128 + 1).min(i64::MAX as i128) as i64 }),
            Source::Concat(a, b) => a.exact_size().zip(b.exact_size()).and_then(|(x, y)| x.checked_add(y)),
            Source::Empty => Some(0),
        }
    }

    /// The source spliterator's class
    fn class(&self, shape: Shape) -> &'static str {
        match self {
            Source::List { .. } => "java.util.ArrayList$ArrayListSpliterator",
            Source::View { view, map, .. } => {
                if !map.borrow().hashed {
                    "java.util.Spliterators$IteratorSpliterator"
                } else {
                    match view {
                        crate::value::View::Keys => "java.util.HashMap$KeySpliterator",
                        crate::value::View::Values => "java.util.HashMap$ValueSpliterator",
                        crate::value::View::Entries => "java.util.HashMap$EntrySpliterator",
                    }
                }
            }
            Source::Array { class, .. } => class,
            Source::Range { .. } => {
                if shape == Shape::Long {
                    "java.util.stream.Streams$RangeLongSpliterator"
                } else {
                    "java.util.stream.Streams$RangeIntSpliterator"
                }
            }
            Source::Concat(..) => match shape {
                Shape::Ref => "java.util.stream.Streams$ConcatSpliterator$OfRef",
                Shape::Int => "java.util.stream.Streams$ConcatSpliterator$OfInt",
                Shape::Long => "java.util.stream.Streams$ConcatSpliterator$OfLong",
                Shape::Double => "java.util.stream.Streams$ConcatSpliterator$OfDouble",
            },
            Source::Empty => match shape {
                Shape::Ref => "java.util.Spliterators$EmptySpliterator$OfRef",
                Shape::Int => "java.util.Spliterators$EmptySpliterator$OfInt",
                Shape::Long => "java.util.Spliterators$EmptySpliterator$OfLong",
                Shape::Double => "java.util.Spliterators$EmptySpliterator$OfDouble",
            },
        }
    }

    fn bind(&mut self) {
        match self {
            Source::List { list, bound, .. } if bound.is_none() => {
                let fence = list.borrow().len();
                *bound = Some((fence, crate::iterator::Expect::new(list)));
            }
            Source::View { view, map, bound, .. } if bound.is_none() => {
                let items = Value::View(*view, map.clone()).view_items();
                let size = map.borrow().len();
                *bound = Some((items, size));
            }
            _ => {}
        }
    }

    /// The next element, if any
    fn next(&mut self, interp: &mut crate::interp::Interp) -> R<Option<Value>> {
        self.bind();
        Ok(match self {
            Source::List { list, cursor, bound } => {
                let fence = bound.as_ref().map_or(0, |(f, _)| *f);
                if *cursor >= fence {
                    None
                } else {
                    let v = list.borrow().get(*cursor).cloned().unwrap_or(Value::Null);
                    *cursor += 1;
                    Some(v)
                }
            }
            Source::View { bound, cursor, .. } => {
                let items = bound.as_ref().map(|(items, _)| items);
                match items.and_then(|i| i.get(*cursor)).cloned() {
                    Some(v) => {
                        *cursor += 1;
                        Some(v)
                    }
                    None => None,
                }
            }
            Source::Array { items, cursor, end, .. } => {
                if *cursor >= *end {
                    None
                } else {
                    let v = items.borrow().get(*cursor).cloned().unwrap_or(Value::Null);
                    *cursor += 1;
                    Some(v)
                }
            }
            Source::Range { next, last } => {
                if *next > *last {
                    None
                } else {
                    let v = *next;
                    // past the last value the range is spent
                    if v == *last {
                        *last = v.wrapping_sub(1);
                        if v == i64::MIN {
                            *next = 1;
                            *last = 0;
                        }
                    } else {
                        *next = v + 1;
                    }
                    Some(Value::Long(v))
                }
            }
            Source::Concat(a, b) => match a.pull(interp)? {
                Some(v) => Some(v),
                None => b.pull(interp)?,
            },
            Source::Empty => None,
        })
    }

    /// The failure of a walk over a source changed under it: after each
    /// element (`each`, tryAdvance's check) or once the walk is done
    /// (forEachRemaining's)
    fn check(&self, each: bool) -> R<()> {
        match self {
            Source::List { bound: Some((_, expect)), .. } if expect.changed() => Err(fail(
                "concurrent_modification_exception",
                None,
                &[if each {
                    "ArrayList$ArrayListSpliterator.tryAdvance(ArrayList.java:1703)"
                } else {
                    "ArrayList$ArrayListSpliterator.forEachRemaining(ArrayList.java:1730)"
                }],
            )),
            Source::View { view, map, bound: Some((_, size)), .. } if !each && map.borrow().len() != *size && map.borrow().hashed => {
                Err(fail(
                    "concurrent_modification_exception",
                    None,
                    &[match view {
                        crate::value::View::Keys => "HashMap$KeySpliterator.forEachRemaining(HashMap.java:1746)",
                        crate::value::View::Values => "HashMap$ValueSpliterator.forEachRemaining(HashMap.java:1818)",
                        crate::value::View::Entries => "HashMap$EntrySpliterator.forEachRemaining(HashMap.java:1889)",
                    }],
                ))
            }
            _ => Ok(()),
        }
    }

    /// Spliterator.trySplit of a source walked by itself: a list's, an
    /// array's and a range's first half split off (from two elements
    /// left); None where the JDK's returns null
    fn try_split(&mut self) -> R<Option<Source>> {
        self.bind();
        Ok(match self {
            Source::List { list, cursor, bound } => {
                let fence = bound.as_ref().map_or(0, |(f, _)| *f);
                let mid = (*cursor + fence) / 2;
                if *cursor >= mid {
                    None
                } else {
                    let lo = *cursor;
                    *cursor = mid;
                    let expect = crate::iterator::Expect::new(list);
                    Some(Source::List { list: list.clone(), cursor: lo, bound: Some((mid, expect)) })
                }
            }
            Source::Array { items, cursor, end, class } => {
                let mid = (*cursor + *end) / 2;
                if *cursor >= mid {
                    None
                } else {
                    let lo = *cursor;
                    *cursor = mid;
                    Some(Source::Array { items: items.clone(), cursor: lo, end: mid, class })
                }
            }
            Source::Range { next, last } => {
                let size = (*last as i128) - (*next as i128) + 1;
                if size <= 1 {
                    None
                } else {
                    let lo = *next;
                    let mid = (lo as i128 + size / 2) as i64;
                    *next = mid;
                    Some(Source::Range { next: lo, last: mid - 1 })
                }
            }
            Source::Empty => None,
            Source::View { .. } | Source::Concat(..) => return Err(unsupported("Spliterator.trySplit of this source".into())),
        })
    }
}

/// An operation a pipeline applies to each element
enum Stage {
    Filter(Value),
    /// map, mapToX, mapToObj: the function and the shape of its results
    Map(Value, Shape),
    /// flatMap and flatMapToX: each element's stream (of the shape)
    /// walked in its place
    FlatMap(Value, Shape),
    Peek(Value),
    /// boxed, asLongStream, asDoubleStream
    Widen(Shape),
    /// skip(n): n elements dropped; limit(m): m passed on, then none
    Skip(i64),
    Limit(i64),
    /// the elements passed on so far, by hash
    Distinct(HashMap<i32, Vec<Value>>),
    /// sorted(): held until the source is drained (natural order without
    /// a comparator; the numbers' own in a primitive stream)
    Sorted(Option<Value>, Vec<Value>, bool),
}

/// A pipeline: its source, its stages, and the shape of what it yields
pub struct Pipeline {
    source: Source,
    head: Shape,
    stages: Vec<Stage>,
    shape: Shape,
    ordered: bool,
}

/// What a terminal operation makes of the elements it is given
enum Terminal {
    ForEach(Value),
    /// an iterator's or a spliterator's elements, as they come
    Buffer(VecDeque<Value>),
    Count(i64),
    /// allMatch, anyMatch, noneMatch: the predicate and the answer once
    /// one element decides it
    Match(&'static str, Value, Option<bool>),
    First(Option<Value>),
    /// reduce(op): the operator, the result so far, its shape
    Reduce(Value, Option<Value>, Shape),
    /// reduce(identity, op): the function, the result so far, its shape
    Fold(Value, Value, Shape),
    /// collect(supplier, accumulator, combiner)
    Collect(Value, Value),
    Collector(Rc<Collector>, Acc),
    /// min and max: a comparator (none for a primitive stream's), max?
    MinMax(Option<Value>, bool, Option<Value>),
    Sum(Shape, i64, Kahan),
    Average(Shape, i64, i64, Kahan),
    Stats(Stats),
    ToArray(Vec<Value>),
}

impl Terminal {
    /// Has it the answer it short-circuits with?
    fn done(&self) -> bool {
        match self {
            Terminal::Match(_, _, answer) => answer.is_some(),
            Terminal::First(found) => found.is_some(),
            _ => false,
        }
    }

    /// A terminal operation that stops the source's walk once it is done
    fn short_circuits(&self) -> bool {
        matches!(self, Terminal::Match(..) | Terminal::First(_) | Terminal::Buffer(_))
    }

    fn accept(&mut self, interp: &mut crate::interp::Interp, v: Value) -> R<()> {
        match self {
            Terminal::ForEach(f) => {
                interp.call_lambda(f, vec![v])?;
                interp.poll_element()?;
            }
            Terminal::Buffer(b) => b.push_back(v),
            Terminal::Count(n) => *n += 1,
            Terminal::Match(kind, f, answer) => {
                let matched = interp.test(f, vec![v])?;
                interp.poll_element()?;
                match (*kind, matched) {
                    ("allMatch", false) => *answer = Some(false),
                    ("anyMatch", true) => *answer = Some(true),
                    ("noneMatch", true) => *answer = Some(false),
                    _ => {}
                }
            }
            Terminal::First(found) => {
                if found.is_none() {
                    *found = Some(v);
                }
            }
            Terminal::Reduce(op, acc, shape) => {
                *acc = Some(match acc.take() {
                    None => v,
                    Some(a) => shape.result(interp.call_lambda(op, vec![a, v])?)?,
                });
                interp.poll_element()?;
            }
            Terminal::Fold(f, acc, shape) => {
                let a = std::mem::replace(acc, Value::Null);
                *acc = shape.result(interp.call_lambda(f, vec![a, v])?)?;
                interp.poll_element()?;
            }
            Terminal::Collect(f, container) => {
                interp.call_lambda(f, vec![container.clone(), v])?;
                interp.poll_element()?;
            }
            Terminal::Collector(c, acc) => {
                let c = c.clone();
                acc.accept(interp, &c, v)?;
                interp.poll_element()?;
            }
            Terminal::MinMax(cmp, max, acc) => {
                *acc = Some(match acc.take() {
                    None => v,
                    Some(a) => match cmp {
                        // BinaryOperator.minBy / maxBy
                        Some(c) => {
                            let r = interp.call_lambda(c, vec![a.clone(), v.clone()])?;
                            let r = crate::augmentation::functional_result(r, Prim::Int)?.as_i32().unwrap_or(0);
                            if (*max && r >= 0) || (!*max && r <= 0) {
                                a
                            } else {
                                v
                            }
                        }
                        None => prim_min_max(a, v, *max),
                    },
                });
            }
            Terminal::Sum(shape, total, kahan) => match shape {
                Shape::Int => *total = (*total as i32).wrapping_add(v.as_i32().unwrap_or(0)) as i64,
                Shape::Double => kahan.add(v.as_f64().unwrap_or(0.0)),
                _ => *total = total.wrapping_add(v.as_i64().unwrap_or(0)),
            },
            Terminal::Average(shape, count, total, kahan) => {
                *count += 1;
                match shape {
                    Shape::Double => kahan.add(v.as_f64().unwrap_or(0.0)),
                    _ => *total = total.wrapping_add(v.as_i64().unwrap_or(0)),
                }
            }
            Terminal::Stats(s) => s.accept(&v),
            Terminal::ToArray(items) => items.push(v),
        }
        Ok(())
    }
}

/// Math.min and Math.max of two primitives of a stream (NaN wins; -0.0
/// is below 0.0)
fn prim_min_max(a: Value, b: Value, max: bool) -> Value {
    match (&a, &b) {
        (Value::Double(x), Value::Double(y)) => {
            let (x, y) = (*x, *y);
            if x.is_nan() {
                return a;
            }
            if y.is_nan() {
                return b;
            }
            if x == y {
                // the signed zeros
                let pick_a = if max { !x.is_sign_negative() } else { x.is_sign_negative() };
                return if pick_a { a } else { b };
            }
            if (x > y) == max {
                a
            } else {
                b
            }
        }
        _ => {
            let (x, y) = (a.as_i64().unwrap_or(0), b.as_i64().unwrap_or(0));
            if (x >= y) == max || x == y {
                a
            } else {
                b
            }
        }
    }
}

/// Collectors.sumWithCompensation: Kahan summation, with the plain sum
/// kept for the case it yields NaN where the plain sum is infinite
#[derive(Clone, Copy, Default, Debug)]
pub struct Kahan {
    sum: f64,
    compensation: f64,
    simple: f64,
}

impl Kahan {
    fn add(&mut self, v: f64) {
        let y = v - self.compensation;
        let t = self.sum + y;
        self.compensation = (t - self.sum) - y;
        self.sum = t;
        self.simple += v;
    }

    fn combine(&mut self, other: &Kahan) {
        self.add(other.sum);
        self.add(-other.compensation);
        // the plain sums add up
        self.simple += other.simple - other.sum + other.compensation;
    }

    fn total(&self) -> f64 {
        let tmp = self.sum - self.compensation;
        if tmp.is_nan() && self.simple.is_infinite() {
            self.simple
        } else {
            tmp
        }
    }
}

/// Int-, Long- and DoubleSummaryStatistics
#[derive(Clone, Debug)]
pub struct Stats {
    shape: Shape,
    count: i64,
    sum: i64,
    min: i64,
    max: i64,
    dsum: Kahan,
    dmin: f64,
    dmax: f64,
}

impl Stats {
    pub fn new(shape: Shape) -> Stats {
        let (min, max) = match shape {
            Shape::Int => (i32::MAX as i64, i32::MIN as i64),
            _ => (i64::MAX, i64::MIN),
        };
        Stats { shape, count: 0, sum: 0, min, max, dsum: Kahan::default(), dmin: f64::INFINITY, dmax: f64::NEG_INFINITY }
    }

    fn accept(&mut self, v: &Value) {
        self.count += 1;
        match self.shape {
            Shape::Double => {
                let d = v.as_f64().unwrap_or(0.0);
                self.dsum.add(d);
                self.dmin = min_f64(self.dmin, d);
                self.dmax = max_f64(self.dmax, d);
            }
            _ => {
                let x = v.as_i64().unwrap_or(0);
                self.sum = self.sum.wrapping_add(x);
                self.min = self.min.min(x);
                self.max = self.max.max(x);
            }
        }
    }

    fn combine(&mut self, o: &Stats) {
        self.count += o.count;
        self.sum = self.sum.wrapping_add(o.sum);
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
        self.dsum.combine(&o.dsum);
        self.dmin = min_f64(self.dmin, o.dmin);
        self.dmax = max_f64(self.dmax, o.dmax);
    }

    fn average(&self) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        match self.shape {
            Shape::Double => self.dsum.total() / self.count as f64,
            _ => self.sum as f64 / self.count as f64,
        }
    }

    fn get(&self, name: &str) -> Option<Value> {
        let int = self.shape == Shape::Int;
        Some(match (name, self.shape) {
            ("getCount", _) => Value::Long(self.count),
            ("getAverage", _) => Value::Double(self.average()),
            ("getSum", Shape::Double) => Value::Double(self.dsum.total()),
            ("getMin", Shape::Double) => Value::Double(self.dmin),
            ("getMax", Shape::Double) => Value::Double(self.dmax),
            ("getSum", _) => Value::Long(self.sum),
            ("getMin", _) if int => Value::Int(self.min as i32),
            ("getMax", _) if int => Value::Int(self.max as i32),
            ("getMin", _) => Value::Long(self.min),
            ("getMax", _) => Value::Long(self.max),
            _ => return None,
        })
    }

    fn to_java_string(&self) -> String {
        let class = self.shape.stats().rsplit('.').next().unwrap_or("");
        match self.shape {
            Shape::Double => format!(
                "{class}{{count={}, sum={}, min={}, average={}, max={}}}",
                self.count,
                fixed6(self.dsum.total()),
                fixed6(self.dmin),
                fixed6(self.average()),
                fixed6(self.dmax)
            ),
            _ => format!("{class}{{count={}, sum={}, min={}, average={}, max={}}}", self.count, self.sum, self.min, fixed6(self.average()), self.max),
        }
    }
}

fn min_f64(a: f64, b: f64) -> f64 {
    match prim_min_max(Value::Double(a), Value::Double(b), false) {
        Value::Double(d) => d,
        _ => a,
    }
}

fn max_f64(a: f64, b: f64) -> f64 {
    match prim_min_max(Value::Double(a), Value::Double(b), true) {
        Value::Double(d) => d,
        _ => a,
    }
}

/// String.format("%f", d): six decimals, rounded half up from the
/// double's shortest decimal form
fn fixed6(d: f64) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    // the shortest form's digits and where the point falls in them
    let s = format!("{:e}", d.abs());
    let (mantissa, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    // the value is 0.d1d2... * 10^(exp + 1); scale to an integer count of
    // millionths, rounding half up at the seventh decimal
    let point = exp + 1;
    let keep = point + 6;
    let mut units: Vec<u8> = Vec::new();
    let mut round_up = false;
    if keep >= 0 {
        for i in 0..keep as usize {
            units.push(*digits.get(i).unwrap_or(&0));
        }
        round_up = digits.get(keep as usize).is_some_and(|d| *d >= 5);
    }
    if round_up {
        let mut i = units.len();
        loop {
            if i == 0 {
                units.insert(0, 1);
                break;
            }
            i -= 1;
            if units[i] == 9 {
                units[i] = 0;
            } else {
                units[i] += 1;
                break;
            }
        }
    }
    while units.len() < 7 {
        units.insert(0, 0);
    }
    let split = units.len() - 6;
    let int: String = units[..split].iter().map(|d| (b'0' + d) as char).collect();
    let frac: String = units[split..].iter().map(|d| (b'0' + d) as char).collect();
    // the sign is kept, a negative zero's too
    format!("{}{}.{}", if d.is_sign_negative() { "-" } else { "" }, int, frac)
}

/// A collector Collectors makes: what it does with each element and
/// what it finishes with
#[derive(Debug)]
pub enum Collector {
    ToList,
    ToSet,
    ToCollection(Value),
    Joining(String, String, String),
    Counting,
    Summing(Shape, Value),
    Averaging(Shape, Value),
    Summarizing(Shape, Value),
    /// minBy (false) and maxBy (true)
    MinMaxBy(Value, bool),
    /// reducing: the identity (none: an Optional), the mapper, the operator
    Reducing(Option<Value>, Option<Value>, Value),
    Mapping(Value, Rc<Collector>),
    CollectingAndThen(Rc<Collector>, Value),
    /// groupingBy: the classifier, the map's supplier, the downstream
    GroupingBy(Value, Option<Value>, Rc<Collector>),
    PartitioningBy(Value, Rc<Collector>),
    /// toMap: key and value mappers, the merge function, the map's supplier
    ToMap(Value, Value, Option<Value>, Option<Value>),
}

/// A collector's container while elements are added
pub enum Acc {
    List(ListRef),
    Collection(Value),
    Joining(String, bool),
    Count(i64),
    Sum(Shape, i64, Kahan),
    Average(Shape, i64, i64, Kahan),
    Stats(Stats),
    Opt(Option<Value>),
    Fold(Value),
    Mapping(Box<Acc>),
    Then(Box<Acc>),
    /// the map, its keys' accumulations in the order the keys came
    Group(Value, Vec<(Value, Acc)>),
    Partition(Box<Acc>, Box<Acc>),
    ToMap(Value),
}

fn new_map(interp: &mut crate::interp::Interp, supplier: &Option<Value>) -> R<Value> {
    match supplier {
        None => Ok(Value::map(Vec::new())),
        Some(s) => {
            let m = interp.call_lambda(s, vec![])?;
            match m {
                Value::Map(_) => Ok(m),
                other => Err(crate::augmentation::cast_failure(&other, crate::types::MAP)),
            }
        }
    }
}

impl Acc {
    pub fn new(interp: &mut crate::interp::Interp, c: &Collector) -> R<Acc> {
        Ok(match c {
            Collector::ToList => Acc::List(Rc::new(RefCell::new(Vec::new()))),
            Collector::ToSet => return Err(unsupported("Collectors.toSet() (a java.util.HashSet)".into())),
            Collector::ToCollection(s) => Acc::Collection(interp.call_lambda(s, vec![])?),
            Collector::Joining(..) => Acc::Joining(String::new(), false),
            Collector::Counting => Acc::Count(0),
            Collector::Summing(shape, _) => Acc::Sum(*shape, 0, Kahan::default()),
            Collector::Averaging(shape, _) => Acc::Average(*shape, 0, 0, Kahan::default()),
            Collector::Summarizing(shape, _) => Acc::Stats(Stats::new(*shape)),
            Collector::MinMaxBy(..) => Acc::Opt(None),
            Collector::Reducing(None, _, _) => Acc::Opt(None),
            Collector::Reducing(Some(identity), _, _) => Acc::Fold(identity.clone()),
            Collector::Mapping(_, d) => Acc::Mapping(Box::new(Acc::new(interp, d)?)),
            Collector::CollectingAndThen(d, _) => Acc::Then(Box::new(Acc::new(interp, d)?)),
            Collector::GroupingBy(_, supplier, _) => Acc::Group(new_map(interp, supplier)?, Vec::new()),
            Collector::PartitioningBy(_, d) => Acc::Partition(Box::new(Acc::new(interp, d)?), Box::new(Acc::new(interp, d)?)),
            Collector::ToMap(_, _, _, supplier) => Acc::ToMap(new_map(interp, supplier)?),
        })
    }

    pub fn accept(&mut self, interp: &mut crate::interp::Interp, c: &Collector, v: Value) -> R<()> {
        match (self, c) {
            (Acc::List(l), _) => l.borrow_mut().push(v),
            (Acc::Collection(into), _) => {
                crate::interp::Interp::add_to(into, v)?;
            }
            (Acc::Joining(text, any), Collector::Joining(sep, ..)) => {
                let s = match &v {
                    Value::Str(s) => s.to_string(),
                    Value::Null => "null".to_string(),
                    Value::Obj(crate::time::Obj::StringBuilder(_)) => v.to_java_string(),
                    other => return Err(crate::augmentation::cast_failure(other, "java.lang.CharSequence")),
                };
                if *any {
                    text.push_str(sep);
                }
                text.push_str(&s);
                *any = true;
            }
            (Acc::Count(n), _) => *n += 1,
            (Acc::Sum(shape, total, kahan), Collector::Summing(_, f)) => {
                let x = shape.result(interp.call_lambda(f, vec![v])?)?;
                match shape {
                    Shape::Int => *total = (*total as i32).wrapping_add(x.as_i32().unwrap_or(0)) as i64,
                    Shape::Double => kahan.add(x.as_f64().unwrap_or(0.0)),
                    _ => *total = total.wrapping_add(x.as_i64().unwrap_or(0)),
                }
            }
            (Acc::Average(shape, count, total, kahan), Collector::Averaging(_, f)) => {
                let x = shape.result(interp.call_lambda(f, vec![v])?)?;
                *count += 1;
                match shape {
                    Shape::Double => kahan.add(x.as_f64().unwrap_or(0.0)),
                    _ => *total = total.wrapping_add(x.as_i64().unwrap_or(0)),
                }
            }
            (Acc::Stats(s), Collector::Summarizing(shape, f)) => {
                let x = shape.result(interp.call_lambda(f, vec![v])?)?;
                s.accept(&x);
            }
            (Acc::Opt(acc), Collector::MinMaxBy(cmp, max)) => {
                *acc = Some(match acc.take() {
                    None => v,
                    Some(a) => {
                        let r = interp.call_lambda(cmp, vec![a.clone(), v.clone()])?;
                        let r = crate::augmentation::functional_result(r, Prim::Int)?.as_i32().unwrap_or(0);
                        if (*max && r >= 0) || (!*max && r <= 0) {
                            a
                        } else {
                            v
                        }
                    }
                });
            }
            (Acc::Opt(acc), Collector::Reducing(None, _, op)) => {
                *acc = Some(match acc.take() {
                    None => v,
                    Some(a) => interp.call_lambda(op, vec![a, v])?,
                });
            }
            (Acc::Fold(acc), Collector::Reducing(Some(_), mapper, op)) => {
                let x = match mapper {
                    Some(m) => interp.call_lambda(m, vec![v])?,
                    None => v,
                };
                let a = std::mem::replace(acc, Value::Null);
                *acc = interp.call_lambda(op, vec![a, x])?;
            }
            (Acc::Mapping(d), Collector::Mapping(f, dc)) => {
                let x = interp.call_lambda(f, vec![v])?;
                d.accept(interp, dc, x)?;
            }
            (Acc::Then(d), Collector::CollectingAndThen(dc, _)) => d.accept(interp, dc, v)?,
            (Acc::Group(map, groups), Collector::GroupingBy(classifier, _, dc)) => {
                let key = interp.call_lambda(classifier, vec![v.clone()])?;
                if key.is_null() {
                    return Err(fail(
                        "null_pointer_exception",
                        Some("element cannot be mapped to a null key"),
                        &["Objects.requireNonNull(Objects.java:246)", "stream.Collectors.lambda$groupingBy$0(Collectors.java:1113)"],
                    ));
                }
                let at = groups.iter().position(|(k, _)| k.java_equals(&key));
                let i = match at {
                    Some(i) => i,
                    None => {
                        let acc = Acc::new(interp, dc)?;
                        groups.push((key.clone(), acc));
                        // the key takes its place in the map now
                        if let Value::Map(m) = map {
                            m.borrow_mut().put(key, Value::Null);
                        }
                        groups.len() - 1
                    }
                };
                groups[i].1.accept(interp, dc, v)?;
            }
            (Acc::Partition(f, t), Collector::PartitioningBy(p, dc)) => {
                if interp.test(p, vec![v.clone()])? {
                    t.accept(interp, dc, v)?;
                } else {
                    f.accept(interp, dc, v)?;
                }
            }
            (Acc::ToMap(map), Collector::ToMap(km, vm, merge, _)) => {
                let k = interp.call_lambda(km, vec![v.clone()])?;
                let x = interp.call_lambda(vm, vec![v])?;
                let Value::Map(m) = map else { return Ok(()) };
                match merge {
                    None => {
                        if x.is_null() {
                            return Err(fail(
                                "null_pointer_exception",
                                None,
                                &["Objects.requireNonNull(Objects.java:220)", "stream.Collectors.lambda$uniqKeysMapAccumulator$0(Collectors.java:182)"],
                            ));
                        }
                        let old = m.borrow().get(&k).cloned();
                        match old {
                            Some(u) if !u.is_null() => {
                                return Err(fail(
                                    "illegal_state_exception",
                                    Some(&format!(
                                        "Duplicate key {} (attempted merging values {} and {})",
                                        k.to_java_string(),
                                        u.to_java_string(),
                                        x.to_java_string()
                                    )),
                                    &["stream.Collectors.duplicateKeyException(Collectors.java:137)", "stream.Collectors.lambda$uniqKeysMapAccumulator$0(Collectors.java:184)"],
                                ))
                            }
                            _ => {
                                m.borrow_mut().put(k, x);
                            }
                        }
                    }
                    Some(f) => {
                        // HashMap.merge
                        if x.is_null() {
                            return Err(Cause::null_reason("null_pointer_exception"));
                        }
                        let old = m.borrow().get(&k).cloned().unwrap_or(Value::Null);
                        let nv = if old.is_null() { x } else { interp.call_lambda(f, vec![old, x])? };
                        if nv.is_null() {
                            let at = m.borrow().position(&k);
                            if let Some(i) = at {
                                m.borrow_mut().remove(i);
                            }
                        } else {
                            m.borrow_mut().put(k, nv);
                        }
                    }
                }
            }
            _ => return Err(unsupported("this collector".into())),
        }
        Ok(())
    }

    pub fn finish(self, interp: &mut crate::interp::Interp, c: &Collector) -> R<Value> {
        Ok(match (self, c) {
            (Acc::List(l), _) => Value::List(l),
            (Acc::Collection(v), _) => v,
            (Acc::Joining(text, _), Collector::Joining(_, prefix, suffix)) => Value::str(&format!("{prefix}{text}{suffix}")),
            (Acc::Count(n), _) => Value::Long(n),
            (Acc::Sum(shape, total, kahan), _) => match shape {
                Shape::Int => Value::Int(total as i32),
                Shape::Double => Value::Double(kahan.total()),
                _ => Value::Long(total),
            },
            (Acc::Average(shape, count, total, kahan), _) => Value::Double(if count == 0 {
                0.0
            } else if shape == Shape::Double {
                kahan.total() / count as f64
            } else {
                total as f64 / count as f64
            }),
            (Acc::Stats(s), _) => Value::Obj(crate::time::Obj::Stream(Rc::new(Object::Stats(RefCell::new(s))))),
            (Acc::Opt(v), _) => optional(Shape::Ref, v.filter(|v| !v.is_null())),
            (Acc::Fold(v), _) => v,
            (Acc::Mapping(d), Collector::Mapping(_, dc)) => d.finish(interp, dc)?,
            (Acc::Then(d), Collector::CollectingAndThen(dc, f)) => {
                let r = d.finish(interp, dc)?;
                interp.call_lambda(f, vec![r])?
            }
            (Acc::Group(map, groups), Collector::GroupingBy(_, _, dc)) => {
                for (k, acc) in groups {
                    let v = acc.finish(interp, dc)?;
                    if let Value::Map(m) = &map {
                        m.borrow_mut().put(k, v);
                    }
                }
                map
            }
            (Acc::Partition(f, t), Collector::PartitioningBy(_, dc)) => {
                // Collectors$Partition: false, then true (DIVERGENCES D-0101)
                let f = f.finish(interp, dc)?;
                let t = t.finish(interp, dc)?;
                Value::linked_map(vec![(Value::Bool(false), f), (Value::Bool(true), t)])
            }
            (Acc::ToMap(m), _) => m,
            _ => return Err(unsupported("this collector".into())),
        })
    }
}

/// The stream API's objects
pub enum Object {
    /// a stream: its stage's class, and its pipeline until an operation
    /// links or consumes it
    Stream(&'static str, Shape, RefCell<Option<Pipeline>>),
    Optional(Shape, Option<Value>),
    Collector(Rc<Collector>),
    Stats(RefCell<Stats>),
    /// a stream's iterator (Spliterators$NAdapter)
    Iterator(Shape, RefCell<Option<Puller>>),
    /// a stream's spliterator: its source's own (a stream without stages)
    /// or a wrapping one
    Spliterator(Shape, RefCell<Option<Puller>>),
}

impl std::fmt::Debug for Object {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.class_name())
    }
}

pub fn value(o: Object) -> Value {
    Value::Obj(crate::time::Obj::Stream(Rc::new(o)))
}

pub fn optional(shape: Shape, v: Option<Value>) -> Value {
    value(Object::Optional(shape, v))
}

fn stream(class: &'static str, shape: Shape, p: Pipeline) -> Value {
    value(Object::Stream(class, shape, RefCell::new(Some(p))))
}

/// A new stream over a source
fn head(shape: Shape, source: Source) -> Value {
    let ordered = source.characteristics() & ORDERED != 0;
    stream(head_class(shape), shape, Pipeline { source, head: shape, stages: Vec::new(), shape, ordered })
}

/// Collection.stream()
pub fn of_list(list: ListRef) -> Value {
    head(Shape::Ref, Source::List { list, cursor: 0, bound: None })
}

/// Pattern.splitAsStream: the pieces, over the JDK's iterator spliterator
pub fn of_split(items: Vec<Value>) -> Value {
    of_items(Shape::Ref, Rc::new(RefCell::new(items)), "java.util.Spliterators$IteratorSpliterator")
}

/// A stream over values a script holds (an array's elements)
fn of_items(shape: Shape, items: ListRef, class: &'static str) -> Value {
    let end = items.borrow().len();
    head(shape, Source::Array { items, cursor: 0, end, class })
}

impl Object {
    pub fn class_name(&self) -> &'static str {
        match self {
            Object::Stream(class, ..) => class,
            Object::Optional(shape, _) => shape.optional(),
            Object::Collector(_) => "java.util.stream.Collectors$CollectorImpl",
            Object::Stats(s) => s.borrow().shape.stats(),
            Object::Iterator(shape, _) => match shape {
                Shape::Ref => "java.util.Spliterators$1Adapter",
                Shape::Int => "java.util.Spliterators$2Adapter",
                Shape::Long => "java.util.Spliterators$3Adapter",
                Shape::Double => "java.util.Spliterators$4Adapter",
            },
            Object::Spliterator(shape, p) => match p.borrow().as_ref() {
                Some(p) if p.pipeline.stages.is_empty() => p.pipeline.source.class(*shape),
                _ => shape.wrapping(),
            },
        }
    }

    pub fn to_java_string(self: &Rc<Self>) -> String {
        match &**self {
            Object::Optional(shape, v) => {
                let name = shape.optional().rsplit('.').next().unwrap_or("");
                match v {
                    None => format!("{name}.empty"),
                    Some(v) => format!("{name}[{}]", v.to_java_string()),
                }
            }
            Object::Stats(s) => s.borrow().to_java_string(),
            Object::Spliterator(shape, p) => match p.borrow().as_ref() {
                // WrappingSpliterator.toString: its source's, once bound
                Some(w) if !w.pipeline.stages.is_empty() || w.wrapped => {
                    let inner = if w.started { format!("{}@{:x}", w.pipeline.source.class(w.pipeline.head), identity(self)) } else { "null".into() };
                    format!("{}[{inner}]", shape.wrapping())
                }
                _ => format!("{}@{:x}", self.class_name(), identity(self)),
            },
            _ => format!("{}@{:x}", self.class_name(), identity(self)),
        }
    }

    pub fn equals(&self, other: &Object) -> Option<bool> {
        match (self, other) {
            (Object::Optional(a, x), Object::Optional(b, y)) => Some(
                a == b
                    && match (x, y) {
                        (None, None) => true,
                        (Some(x), Some(y)) => x.java_equals(y),
                        _ => false,
                    },
            ),
            _ => None,
        }
    }

    pub fn hash_code(self: &Rc<Self>) -> i32 {
        match &**self {
            Object::Optional(_, None) => 0,
            Object::Optional(_, Some(v)) => v.java_hash_code(),
            _ => identity(self) as i32,
        }
    }
}

/// Class.getCanonicalName as Painless prints it: a local or anonymous
/// class has none
fn canonical(class: &str) -> String {
    if class.split('$').skip(1).any(|part| part.starts_with(|c: char| c.is_ascii_digit())) {
        return "$anonymous".into();
    }
    class.replace('$', ".")
}

fn identity(o: &Rc<Object>) -> u32 {
    Rc::as_ptr(o) as *const () as usize as u32
}

/// A pipeline pulled one element at a time (a stream's iterator, its
/// spliterator, a concatenated stream's halves, a flatMap's inner
/// stream): each pull runs the source's next elements through the stages
/// until one comes out
pub struct Puller {
    pipeline: Pipeline,
    out: VecDeque<Value>,
    finished: bool,
    /// a spliterator over a stream with stages (the JDK's wrapping one,
    /// though its stages were none)
    wrapped: bool,
    started: bool,
}

impl Puller {
    fn new(pipeline: Pipeline) -> Puller {
        Puller { pipeline, out: VecDeque::new(), finished: false, wrapped: false, started: false }
    }

    pub fn pull(&mut self, interp: &mut crate::interp::Interp) -> R<Option<Value>> {
        self.started = true;
        loop {
            if let Some(v) = self.out.pop_front() {
                return Ok(Some(v));
            }
            if self.finished {
                return Ok(None);
            }
            let mut t = Terminal::Buffer(std::mem::take(&mut self.out));
            let more = !self.pipeline.cancelled(0, &t) && self.pipeline.step(interp, &mut t, true)?;
            if !more {
                self.pipeline.end(interp, &mut t)?;
                self.finished = true;
            }
            if let Terminal::Buffer(b) = t {
                self.out = b;
            }
        }
    }

    /// hasNext: an element pulled and kept for next()
    fn has_next(&mut self, interp: &mut crate::interp::Interp) -> R<bool> {
        match self.pull(interp)? {
            Some(v) => {
                self.out.push_front(v);
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn exact_size(&self) -> Option<i64> {
        if self.started {
            return None;
        }
        self.pipeline.exact_size()
    }

    fn characteristics(&self) -> i32 {
        self.pipeline.characteristics()
    }
}

impl Pipeline {
    /// The number of elements it yields, where the JDK knows it without
    /// running the pipeline (a sized source, stages that keep the size)
    fn exact_size(&self) -> Option<i64> {
        let mut size = self.source.size()?;
        for s in &self.stages {
            match s {
                Stage::Map(..) | Stage::Peek(_) | Stage::Widen(_) | Stage::Sorted(..) => {}
                Stage::Skip(n) => size = (size - n).max(0),
                Stage::Limit(m) => size = size.min(*m),
                Stage::Filter(_) | Stage::FlatMap(..) | Stage::Distinct(_) => return None,
            }
        }
        Some(size)
    }

    /// The characteristics of its spliterator
    fn characteristics(&self) -> i32 {
        if self.stages.is_empty() {
            return self.source.characteristics();
        }
        let source = self.source.characteristics();
        let mut distinct = source & DISTINCT != 0;
        let mut sorted = source & SORTED != 0;
        for s in &self.stages {
            match s {
                Stage::Map(..) | Stage::FlatMap(..) | Stage::Widen(_) => {
                    distinct = false;
                    sorted = false;
                }
                Stage::Distinct(_) => distinct = true,
                Stage::Sorted(cmp, ..) => sorted = cmp.is_none(),
                _ => {}
            }
        }
        let mut c = 0;
        if self.ordered {
            c |= ORDERED;
        }
        if distinct {
            c |= DISTINCT;
        }
        if sorted {
            c |= SORTED;
        }
        if self.exact_size().is_some() {
            c |= SIZED | SUBSIZED;
        }
        c
    }

    /// The next element of the source pushed through the stages; false
    /// once the source is drained
    fn step(&mut self, interp: &mut crate::interp::Interp, t: &mut Terminal, each: bool) -> R<bool> {
        let Some(mut v) = self.source.next(interp)? else { return Ok(false) };
        if self.head == Shape::Int {
            if let Value::Long(x) = v {
                v = Value::Int(x as i32);
            }
        }
        self.push(interp, 0, v, t)?;
        if each {
            self.source.check(true)?;
        }
        Ok(true)
    }

    /// Does the stage `i` on (or the terminal) want no more elements?
    fn cancelled(&self, i: usize, t: &Terminal) -> bool {
        for s in &self.stages[i..] {
            match s {
                // a sorted stage takes every element
                Stage::Sorted(..) => return false,
                Stage::Limit(0) => return true,
                _ => {}
            }
        }
        t.done()
    }

    fn short_circuits(&self, t: &Terminal) -> bool {
        t.short_circuits() || self.stages.iter().any(|s| matches!(s, Stage::Limit(_)))
    }

    /// An element given to stage `i` (the terminal past the last)
    fn push(&mut self, interp: &mut crate::interp::Interp, i: usize, v: Value, t: &mut Terminal) -> R<()> {
        if i == self.stages.len() {
            return t.accept(interp, v);
        }
        match &mut self.stages[i] {
            Stage::Filter(f) => {
                let f = f.clone();
                if interp.test(&f, vec![v.clone()])? {
                    self.push(interp, i + 1, v, t)?;
                }
            }
            Stage::Map(f, to) => {
                let (f, to) = (f.clone(), *to);
                let r = to.result(interp.call_lambda(&f, vec![v])?)?;
                self.push(interp, i + 1, r, t)?;
            }
            Stage::Peek(f) => {
                let f = f.clone();
                interp.call_lambda(&f, vec![v.clone()])?;
                self.push(interp, i + 1, v, t)?;
            }
            Stage::Widen(to) => {
                let to = *to;
                self.push(interp, i + 1, to.widen(v), t)?;
            }
            Stage::Skip(n) => {
                if *n > 0 {
                    *n -= 1;
                } else {
                    self.push(interp, i + 1, v, t)?;
                }
            }
            Stage::Limit(m) => {
                if *m > 0 {
                    *m -= 1;
                    self.push(interp, i + 1, v, t)?;
                }
            }
            Stage::Distinct(seen) => {
                let bucket = seen.entry(v.java_hash_code()).or_default();
                if !bucket.iter().any(|s| s.java_equals(&v)) {
                    bucket.push(v.clone());
                    self.push(interp, i + 1, v, t)?;
                }
            }
            Stage::Sorted(_, held, _) => held.push(v),
            Stage::FlatMap(f, to) => {
                let (f, to) = (f.clone(), *to);
                let inner = interp.call_lambda(&f, vec![v])?;
                if inner.is_null() {
                    return Ok(());
                }
                let mut inner = Puller::new(take_stream(&inner, to)?);
                while !self.cancelled(i + 1, t) {
                    let Some(x) = inner.pull(interp)? else { break };
                    self.push(interp, i + 1, x, t)?;
                }
            }
        }
        Ok(())
    }

    /// The source drained: the sorted stages pass on what they hold
    fn end(&mut self, interp: &mut crate::interp::Interp, t: &mut Terminal) -> R<()> {
        for j in 0..self.stages.len() {
            let Stage::Sorted(cmp, held, prim) = &mut self.stages[j] else { continue };
            let (cmp, held, prim) = (cmp.clone(), std::mem::take(held), *prim);
            let sorted = interp.stream_sort(held, cmp.as_ref(), prim)?;
            for x in sorted {
                if self.cancelled(j + 1, t) {
                    break;
                }
                self.push(interp, j + 1, x, t)?;
            }
        }
        Ok(())
    }

    /// The pipeline run into a terminal operation
    fn evaluate(&mut self, interp: &mut crate::interp::Interp, t: &mut Terminal) -> R<()> {
        if self.short_circuits(t) {
            while !self.cancelled(0, t) {
                if !self.step(interp, t, true)? {
                    break;
                }
            }
        } else {
            while self.step(interp, t, false)? {}
            self.source.check(false)?;
        }
        self.end(interp, t)
    }
}

/// The pipeline of a stream a flatMap's function returned (the stream
/// linked, as the JDK's flatMap closes it)
fn take_stream(v: &Value, shape: Shape) -> R<Pipeline> {
    if let Value::Obj(crate::time::Obj::Stream(o)) = v {
        if let Object::Stream(_, s, p) = &**o {
            if *s == shape {
                return p.borrow_mut().take().ok_or_else(|| fail("illegal_state_exception", Some(LINKED), &[]));
            }
        }
    }
    Err(crate::augmentation::cast_failure(v, shape.interface()))
}

const LINKED: &str = "stream has already been operated upon or closed";

/// The IllegalStateException of an operation on a stream already linked
/// or consumed, with the frames of the JDK's check down to the operation
/// where they were observed
fn linked(class: &str, shape: Shape, name: &str, arity: usize) -> Cause {
    let head = class.ends_with("$Head");
    let pipeline = shape.pipeline();
    let op = |line: u32| format!("stream.{pipeline}.{name}({pipeline}.java:{line})");
    let frames: Vec<String> = match (shape, name, arity) {
        (Shape::Ref, "forEach", 1) if head => vec!["stream.AbstractPipeline.sourceStageSpliterator(AbstractPipeline.java:311)".into(), "stream.ReferencePipeline$Head.forEach(ReferencePipeline.java:803)".into()],
        (Shape::Int, "forEach", 1) if head => vec!["stream.AbstractPipeline.sourceStageSpliterator(AbstractPipeline.java:311)".into(), "stream.IntPipeline$Head.forEach(IntPipeline.java:619)".into()],
        (Shape::Ref, "forEach", 1) => vec!["stream.AbstractPipeline.evaluate(AbstractPipeline.java:260)".into(), op(632)],
        (Shape::Ref, "count", 0) => vec!["stream.AbstractPipeline.evaluate(AbstractPipeline.java:260)".into(), op(750)],
        (Shape::Ref, "collect", 1) => vec!["stream.AbstractPipeline.evaluate(AbstractPipeline.java:260)".into(), op(723)],
        (Shape::Ref, "reduce", 1) => vec!["stream.AbstractPipeline.evaluate(AbstractPipeline.java:260)".into(), op(698)],
        (Shape::Ref, "reduce", 2) => vec!["stream.AbstractPipeline.evaluate(AbstractPipeline.java:260)".into(), op(693)],
        (Shape::Ref, "findFirst", 0) => vec!["stream.AbstractPipeline.evaluate(AbstractPipeline.java:260)".into(), op(683)],
        (Shape::Ref, "anyMatch", 1) => vec!["stream.AbstractPipeline.evaluate(AbstractPipeline.java:260)".into(), op(668)],
        (Shape::Ref, "iterator", 0) => vec!["stream.AbstractPipeline.spliterator(AbstractPipeline.java:378)".into(), op(161)],
        (Shape::Int, "sum", 0) => vec![
            "stream.AbstractPipeline.evaluate(AbstractPipeline.java:260)".into(),
            "stream.IntPipeline.reduce(IntPipeline.java:517)".into(),
            "stream.IntPipeline.sum(IntPipeline.java:475)".into(),
        ],
        (Shape::Ref, "map", 1) => vec![
            "stream.AbstractPipeline.<init>(AbstractPipeline.java:201)".into(),
            "stream.ReferencePipeline.<init>(ReferencePipeline.java:101)".into(),
            "stream.ReferencePipeline$StatelessOp.<init>(ReferencePipeline.java:841)".into(),
            "stream.ReferencePipeline$3.<init>(ReferencePipeline.java:208)".into(),
            op(207),
        ],
        // the frames below the check are known for these alone
        _ => Vec::new(),
    };
    let mut c = Cause::new("illegal_state_exception", LINKED);
    c.frames = frames.iter().map(|f| format!("java.base/java.util.{f}")).collect();
    c
}

/// Objects.requireNonNull's failure on a null function given to a stream
fn null_function() -> Cause {
    fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)"])
}

/// An int, long or double argument of the stream's shape
fn arg_of(shape: Shape, v: &Value) -> Value {
    match shape {
        Shape::Int => v.as_i32().map_or(v.clone(), Value::Int),
        Shape::Long => v.as_i64().map_or(v.clone(), Value::Long),
        Shape::Double => v.as_f64().map_or(v.clone(), Value::Double),
        Shape::Ref => v.clone(),
    }
}

impl crate::interp::Interp<'_> {
    /// A method of the stream API: on a stream object, or Collection.stream
    /// and CharSequence.chars on the values that have them (None: not one)
    pub(crate) fn stream_virtual(&mut self, r: &Value, name: &str, args: &[Value]) -> R<Option<Value>> {
        Ok(Some(match (r, name, args.len()) {
            (Value::Obj(crate::time::Obj::Stream(o)), ..) => {
                let o = o.clone();
                self.stream_object(&o, name, args)?
            }
            (Value::List(l), "stream", 0) => of_list(l.clone()),
            (Value::View(view, map), "stream", 0) => head(Shape::Ref, Source::View { view: *view, map: map.clone(), bound: None, cursor: 0 }),
            (Value::Host(h), "stream", 0) if h.is_list() => {
                let items = self.iterate(r)?;
                of_items(Shape::Ref, Rc::new(RefCell::new(items)), "java.util.Spliterators$IteratorSpliterator")
            }
            (Value::Str(_) | Value::Obj(crate::time::Obj::StringBuilder(_)), "chars" | "codePoints", 0) => {
                let text = r.to_java_string();
                let units: Vec<Value> = if name == "chars" {
                    text.encode_utf16().map(|u| Value::Int(u as i32)).collect()
                } else {
                    text.chars().map(|c| Value::Int(c as i32)).collect()
                };
                of_items(Shape::Int, Rc::new(RefCell::new(units)), "java.util.Spliterators$IntArraySpliterator")
            }
            _ => return Ok(None),
        }))
    }

    fn stream_object(&mut self, o: &Rc<Object>, name: &str, args: &[Value]) -> R<Value> {
        match (name, args.len()) {
            ("toString", 0) => return Ok(Value::str(&o.to_java_string())),
            ("hashCode", 0) => return Ok(Value::Int(o.hash_code())),
            ("equals", 1) => {
                return Ok(Value::Bool(match &args[0] {
                    Value::Obj(crate::time::Obj::Stream(p)) => o.equals(p).unwrap_or_else(|| Rc::ptr_eq(o, p)),
                    _ => false,
                }))
            }
            _ => {}
        }
        // a method the whitelist lacks is not found (the Collector's own
        // methods are not declared yet: its others stay not supported)
        let class = o.class_name();
        if !matches!(&**o, Object::Collector(_)) && crate::lookup::instance_method(class, name, args.len()).is_none() {
            return Err(Cause::new("illegal_argument_exception", format!("dynamic method [{}, {name}/{}] not found", canonical(class), args.len())));
        }
        match &**o {
            Object::Stream(class, shape, p) => self.stream_op(o, class, *shape, p, name, args),
            Object::Optional(shape, v) => self.optional_op(o, *shape, v, name, args),
            Object::Stats(s) => stats_op(s, name, args),
            Object::Iterator(shape, p) => self.iterator_op(*shape, p, name, args),
            Object::Spliterator(shape, p) => self.spliterator_op(*shape, p, name, args),
            Object::Collector(_) => Err(unsupported(format!("the method [{COLLECTOR}, {name}/{}]", args.len()))),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stream_op(&mut self, o: &Rc<Object>, class: &'static str, shape: Shape, p: &RefCell<Option<Pipeline>>, name: &str, args: &[Value]) -> R<Value> {
        let arity = args.len();
        // what neither links nor consumes the stream
        match (name, arity) {
            ("isParallel", 0) => return Ok(Value::Bool(false)),
            ("sequential", 0) => return Ok(Value::Obj(crate::time::Obj::Stream(o.clone()))),
            ("close", 0) => {
                p.borrow_mut().take();
                return Ok(Value::Null);
            }
            ("limit" | "skip", 1) => {
                let n = args[0].as_i64().unwrap_or(0);
                if n < 0 {
                    let line = if name == "limit" { 604 } else { 611 };
                    let frame = format!("stream.{}.{name}({}.java:{line})", shape.pipeline(), shape.pipeline());
                    let mut c = Cause::new("illegal_argument_exception", n.to_string());
                    if shape == Shape::Ref {
                        c.frames = jdk(&[&frame]);
                    }
                    return Err(c);
                }
            }
            ("forEach" | "forEachOrdered", 1) if args[0].is_null() => {
                // the source's walk requires the action
                let head = class.ends_with("$Head");
                let list = matches!(p.borrow().as_ref(), Some(Pipeline { source: Source::List { .. }, .. }));
                if head && list && shape == Shape::Ref {
                    return Err(fail(
                        "null_pointer_exception",
                        None,
                        &["ArrayList$ArrayListSpliterator.forEachRemaining(ArrayList.java:1713)", "stream.ReferencePipeline$Head.forEach(ReferencePipeline.java:803)"],
                    ));
                }
                return Err(null_function());
            }
            _ => {}
        }
        if args.iter().any(Value::is_null) && !matches!(name, "reduce" | "collect") {
            return Err(null_function());
        }
        let Some(mut pl) = p.borrow_mut().take() else {
            return Err(linked(class, shape, name, arity));
        };
        let f = args.first().cloned().unwrap_or(Value::Null);
        // the intermediate operations: a new stage, a new stream
        let staged = |pl: &mut Pipeline, op: &str, stage: Option<Stage>, out: Shape| {
            if let Some(stage) = stage {
                pl.stages.push(stage);
            }
            pl.shape = out;
            stage_class(shape, op)
        };
        let next = match (shape, name, arity) {
            (_, "filter", 1) => Some((staged(&mut pl, "filter", Some(Stage::Filter(f.clone())), shape), shape)),
            (_, "map", 1) => Some((staged(&mut pl, "map", Some(Stage::Map(f.clone(), shape)), shape), shape)),
            (_, "peek", 1) => Some((staged(&mut pl, "peek", Some(Stage::Peek(f.clone())), shape), shape)),
            (Shape::Ref, "mapToInt", 1) | (Shape::Long | Shape::Double, "mapToInt", 1) => Some((staged(&mut pl, "mapToInt", Some(Stage::Map(f.clone(), Shape::Int)), Shape::Int), Shape::Int)),
            (Shape::Ref | Shape::Int | Shape::Double, "mapToLong", 1) => Some((staged(&mut pl, "mapToLong", Some(Stage::Map(f.clone(), Shape::Long)), Shape::Long), Shape::Long)),
            (Shape::Ref | Shape::Int | Shape::Long, "mapToDouble", 1) => Some((staged(&mut pl, "mapToDouble", Some(Stage::Map(f.clone(), Shape::Double)), Shape::Double), Shape::Double)),
            (Shape::Int | Shape::Long | Shape::Double, "mapToObj", 1) => Some((staged(&mut pl, "mapToObj", Some(Stage::Map(f.clone(), Shape::Ref)), Shape::Ref), Shape::Ref)),
            (Shape::Int | Shape::Long | Shape::Double, "boxed", 0) => Some((staged(&mut pl, "boxed", Some(Stage::Widen(Shape::Ref)), Shape::Ref), Shape::Ref)),
            (Shape::Int, "asLongStream", 0) => Some((staged(&mut pl, "asLongStream", Some(Stage::Widen(Shape::Long)), Shape::Long), Shape::Long)),
            (Shape::Int | Shape::Long, "asDoubleStream", 0) => Some((staged(&mut pl, "asDoubleStream", Some(Stage::Widen(Shape::Double)), Shape::Double), Shape::Double)),
            (_, "flatMap", 1) => Some((staged(&mut pl, "flatMap", Some(Stage::FlatMap(f.clone(), shape)), shape), shape)),
            (Shape::Ref, "flatMapToInt", 1) => Some((staged(&mut pl, "flatMapToInt", Some(Stage::FlatMap(f.clone(), Shape::Int)), Shape::Int), Shape::Int)),
            (Shape::Ref, "flatMapToLong", 1) => Some((staged(&mut pl, "flatMapToLong", Some(Stage::FlatMap(f.clone(), Shape::Long)), Shape::Long), Shape::Long)),
            (Shape::Ref, "flatMapToDouble", 1) => Some((staged(&mut pl, "flatMapToDouble", Some(Stage::FlatMap(f.clone(), Shape::Double)), Shape::Double), Shape::Double)),
            (_, "limit", 1) => Some((staged(&mut pl, "slice", Some(Stage::Limit(f.as_i64().unwrap_or(0))), shape), shape)),
            (_, "skip", 1) => Some((staged(&mut pl, "slice", Some(Stage::Skip(f.as_i64().unwrap_or(0))), shape), shape)),
            (_, "distinct", 0) => Some((staged(&mut pl, "distinct", Some(Stage::Distinct(HashMap::new())), shape), shape)),
            (_, "sorted", 0) => Some((staged(&mut pl, "sorted", Some(Stage::Sorted(None, Vec::new(), shape != Shape::Ref)), shape), shape)),
            (Shape::Ref, "sorted", 1) => Some((staged(&mut pl, "sorted", Some(Stage::Sorted(Some(f.clone()), Vec::new(), false)), shape), shape)),
            (_, "unordered", 0) => {
                if !pl.ordered {
                    // already unordered: the stream itself
                    *p.borrow_mut() = Some(pl);
                    return Ok(Value::Obj(crate::time::Obj::Stream(o.clone())));
                }
                pl.ordered = false;
                Some((stage_class(shape, "unordered"), shape))
            }
            _ => None,
        };
        if let Some((class, out)) = next {
            return Ok(stream(class, out, pl));
        }
        self.terminal(shape, pl, name, args)
    }

    /// A terminal operation: the pipeline run
    fn terminal(&mut self, shape: Shape, mut pl: Pipeline, name: &str, args: &[Value]) -> R<Value> {
        let f = args.first().cloned().unwrap_or(Value::Null);
        let run = |interp: &mut Self, pl: &mut Pipeline, mut t: Terminal| -> R<Terminal> {
            pl.evaluate(interp, &mut t)?;
            Ok(t)
        };
        Ok(match (name, args.len()) {
            ("forEach" | "forEachOrdered", 1) => {
                run(self, &mut pl, Terminal::ForEach(f))?;
                Value::Null
            }
            ("collect", 1) => {
                let Value::Obj(crate::time::Obj::Stream(c)) = &f else {
                    return Err(if f.is_null() { null_function() } else { crate::augmentation::cast_failure(&f, COLLECTOR) });
                };
                let Object::Collector(c) = &**c else { return Err(crate::augmentation::cast_failure(&f, COLLECTOR)) };
                let acc = Acc::new(self, c)?;
                match run(self, &mut pl, Terminal::Collector(c.clone(), acc))? {
                    Terminal::Collector(c, acc) => acc.finish(self, &c)?,
                    _ => Value::Null,
                }
            }
            ("collect", 3) => {
                if args.iter().any(Value::is_null) {
                    return Err(null_function());
                }
                let container = self.call_lambda(&args[0], vec![])?;
                run(self, &mut pl, Terminal::Collect(args[1].clone(), container.clone()))?;
                container
            }
            ("reduce", 1) => {
                if f.is_null() {
                    return Err(null_function());
                }
                match run(self, &mut pl, Terminal::Reduce(f, None, shape))? {
                    Terminal::Reduce(_, Some(v), _) if v.is_null() => {
                        return Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)", "Optional.of(Optional.java:117)"]))
                    }
                    Terminal::Reduce(_, v, _) => optional(shape, v),
                    _ => Value::Null,
                }
            }
            ("reduce", 2 | 3) => {
                let op = args[1].clone();
                if op.is_null() || args.get(2).is_some_and(Value::is_null) {
                    return Err(null_function());
                }
                match run(self, &mut pl, Terminal::Fold(op, arg_of(shape, &args[0]), shape))? {
                    Terminal::Fold(_, v, _) => v,
                    _ => Value::Null,
                }
            }
            ("allMatch" | "anyMatch" | "noneMatch", 1) => {
                let kind = match name {
                    "allMatch" => "allMatch",
                    "anyMatch" => "anyMatch",
                    _ => "noneMatch",
                };
                match run(self, &mut pl, Terminal::Match(kind, f, None))? {
                    Terminal::Match(_, _, Some(answer)) => Value::Bool(answer),
                    _ => Value::Bool(kind != "anyMatch"),
                }
            }
            ("count", 0) => match pl.exact_size() {
                Some(n) => Value::Long(n),
                None => match run(self, &mut pl, Terminal::Count(0))? {
                    Terminal::Count(n) => Value::Long(n),
                    _ => Value::Null,
                },
            },
            ("findFirst" | "findAny", 0) => match run(self, &mut pl, Terminal::First(None))? {
                Terminal::First(Some(v)) if v.is_null() => {
                    return Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)", "Optional.of(Optional.java:117)"]))
                }
                Terminal::First(v) => optional(shape, v),
                _ => Value::Null,
            },
            ("min" | "max", 0) if shape != Shape::Ref => match run(self, &mut pl, Terminal::MinMax(None, name == "max", None))? {
                Terminal::MinMax(_, _, v) => optional(shape, v),
                _ => Value::Null,
            },
            ("min" | "max", 1) if shape == Shape::Ref => match run(self, &mut pl, Terminal::MinMax(Some(f), name == "max", None))? {
                Terminal::MinMax(_, _, Some(v)) if v.is_null() => {
                    return Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)", "Optional.of(Optional.java:117)"]))
                }
                Terminal::MinMax(_, _, v) => optional(shape, v),
                _ => Value::Null,
            },
            ("sum", 0) if shape != Shape::Ref => match run(self, &mut pl, Terminal::Sum(shape, 0, Kahan::default()))? {
                Terminal::Sum(Shape::Int, n, _) => Value::Int(n as i32),
                Terminal::Sum(Shape::Double, _, k) => Value::Double(k.total()),
                Terminal::Sum(_, n, _) => Value::Long(n),
                _ => Value::Null,
            },
            ("average", 0) if shape != Shape::Ref => match run(self, &mut pl, Terminal::Average(shape, 0, 0, Kahan::default()))? {
                Terminal::Average(_, 0, _, _) => optional(Shape::Double, None),
                Terminal::Average(Shape::Double, count, _, k) => optional(Shape::Double, Some(Value::Double(k.total() / count as f64))),
                Terminal::Average(_, count, total, _) => optional(Shape::Double, Some(Value::Double(total as f64 / count as f64))),
                _ => Value::Null,
            },
            ("summaryStatistics", 0) if shape != Shape::Ref => match run(self, &mut pl, Terminal::Stats(Stats::new(shape)))? {
                Terminal::Stats(s) => value(Object::Stats(RefCell::new(s))),
                _ => Value::Null,
            },
            ("toArray", 0) if shape != Shape::Ref => match run(self, &mut pl, Terminal::ToArray(Vec::new()))? {
                Terminal::ToArray(items) => Value::PrimArray(shape.prim().unwrap_or(Prim::Int), Rc::new(RefCell::new(items))),
                _ => Value::Null,
            },
            ("iterator", 0) => value(Object::Iterator(shape, RefCell::new(Some(Puller::new(pl))))),
            ("spliterator", 0) => {
                let mut puller = Puller::new(pl);
                puller.wrapped = !puller.pipeline.stages.is_empty();
                value(Object::Spliterator(shape, RefCell::new(Some(puller))))
            }
            (n, a) => return Err(unsupported(format!("the method [{}, {n}/{a}]", shape.interface()))),
        })
    }

    /// A stream's sorted stage: its elements in their natural order (the
    /// numbers' for a primitive stream) or the comparator's
    pub(crate) fn stream_sort(&mut self, items: Vec<Value>, cmp: Option<&Value>, prim: bool) -> R<Vec<Value>> {
        if prim {
            let mut items = items;
            items.sort_by(|a, b| match (a, b) {
                (Value::Double(x), Value::Double(y)) => java_double_compare(*x, *y),
                _ => a.as_i64().unwrap_or(0).cmp(&b.as_i64().unwrap_or(0)),
            });
            return Ok(items);
        }
        let len = items.len();
        let mut first = true;
        match cmp {
            Some(c) => {
                let c = c.clone();
                self.merge_sort(items, &mut |interp: &mut Self, b: &Value, a: &Value| {
                    first = false;
                    let r = interp.call_lambda(&c, vec![b.clone(), a.clone()])?;
                    Ok(crate::augmentation::functional_result(r, Prim::Int)?.as_i32().unwrap_or(0))
                })
            }
            None => self.merge_sort(items, &mut |_: &mut Self, b: &Value, a: &Value| {
                let at_first = std::mem::replace(&mut first, false);
                // Comparators$NaturalOrderComparator.compare(b, a)
                let comparator = ["Comparators$NaturalOrderComparator.compare(Comparators.java:52)", "Comparators$NaturalOrderComparator.compare(Comparators.java:47)"];
                let below: Vec<String> = if at_first {
                    let sort_line = if len < 32 { 220 } else { 234 };
                    jdk(&["TimSort.countRunAndMakeAscending(TimSort.java:355)", &format!("TimSort.sort(TimSort.java:{sort_line})"), "Arrays.sort(Arrays.java:1304)"])
                } else {
                    Vec::new()
                };
                if b.is_null() {
                    let mut e = Cause::new("null_pointer_exception", "Cannot invoke \"java.lang.Comparable.compareTo(Object)\" because \"c1\" is null");
                    e.frames = jdk(&comparator);
                    e.frames.extend(below);
                    return Err(e);
                }
                crate::augmentation::natural_compare(b, a).map_err(|mut e| {
                    e.frames.extend(jdk(&comparator));
                    e.frames.extend(below);
                    e
                })
            }),
        }
    }
}

/// Double.compare: -0.0 below 0.0, NaN above all
fn java_double_compare(x: f64, y: f64) -> std::cmp::Ordering {
    let canon = |d: f64| if d.is_nan() { f64::NAN } else { d };
    canon(x).total_cmp(&canon(y))
}

fn stats_op(s: &RefCell<Stats>, name: &str, args: &[Value]) -> R<Value> {
    if let Some(v) = s.borrow().get(name).filter(|_| args.is_empty()) {
        return Ok(v);
    }
    let shape = s.borrow().shape;
    match (name, args.len()) {
        ("accept", 1) => {
            s.borrow_mut().accept(&arg_of(if shape == Shape::Int { Shape::Int } else { shape }, &args[0]));
            Ok(Value::Null)
        }
        ("combine", 1) => match &args[0] {
            Value::Obj(crate::time::Obj::Stream(o)) => match &**o {
                Object::Stats(other) if other.borrow().shape == shape => {
                    let other = other.borrow().clone();
                    s.borrow_mut().combine(&other);
                    Ok(Value::Null)
                }
                _ => Err(crate::augmentation::cast_failure(&args[0], shape.stats())),
            },
            Value::Null => Err(Cause::null_reason("null_pointer_exception")),
            other => Err(crate::augmentation::cast_failure(other, shape.stats())),
        },
        (n, a) => Err(unsupported(format!("the method [{}, {n}/{a}]", shape.stats()))),
    }
}

impl crate::interp::Interp<'_> {
    fn optional_op(&mut self, o: &Rc<Object>, shape: Shape, v: &Option<Value>, name: &str, args: &[Value]) -> R<Value> {
        let class = shape.optional().rsplit('.').next().unwrap_or("");
        let f = args.first().cloned().unwrap_or(Value::Null);
        let this = || Value::Obj(crate::time::Obj::Stream(o.clone()));
        Ok(match (name, args.len()) {
            ("get" | "getAsInt" | "getAsLong" | "getAsDouble", 0) => match v {
                Some(v) => v.clone(),
                None => {
                    let line = if shape == Shape::Ref { 147 } else { 130 };
                    return Err(fail("no_such_element_exception", Some("No value present"), &[&format!("{class}.{name}({class}.java:{line})")]));
                }
            },
            ("isPresent", 0) => Value::Bool(v.is_some()),
            ("orElse", 1) => v.clone().unwrap_or_else(|| arg_of(shape, &f)),
            ("orElseGet", 1) => match v {
                Some(v) => v.clone(),
                None => {
                    if f.is_null() {
                        return Err(Cause::null_reason("null_pointer_exception"));
                    }
                    shape.result(self.call_lambda(&f, vec![])?)?
                }
            },
            ("orElseThrow", 1) => match v {
                Some(v) => v.clone(),
                None => {
                    if f.is_null() {
                        return Err(Cause::null_reason("null_pointer_exception"));
                    }
                    let thrown = self.call_lambda(&f, vec![])?;
                    return Err(match &thrown {
                        Value::Obj(crate::time::Obj::Exception(t)) => crate::exceptions::thrown_cause(t),
                        Value::Null => {
                            let line = match shape {
                                Shape::Ref => 407,
                                Shape::Double => 274,
                                _ => 273,
                            };
                            fail(
                                "null_pointer_exception",
                                Some("Cannot throw exception because the return value of \"java.util.function.Supplier.get()\" is null"),
                                &[&format!("{class}.orElseThrow({class}.java:{line})")],
                            )
                        }
                        other => crate::augmentation::cast_failure(other, "java.lang.Throwable"),
                    });
                }
            },
            ("ifPresent", 1) => {
                if f.is_null() {
                    return Err(Cause::null_reason("null_pointer_exception"));
                }
                if let Some(v) = v {
                    self.call_lambda(&f, vec![v.clone()])?;
                }
                Value::Null
            }
            ("map", 1) if shape == Shape::Ref => {
                if f.is_null() {
                    return Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)"]));
                }
                match v {
                    Some(v) => {
                        let r = self.call_lambda(&f, vec![v.clone()])?;
                        optional(Shape::Ref, Some(r).filter(|r| !r.is_null()))
                    }
                    None => this(),
                }
            }
            ("filter", 1) if shape == Shape::Ref => {
                if f.is_null() {
                    return Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)"]));
                }
                match v {
                    Some(x) => {
                        if self.test(&f, vec![x.clone()])? {
                            this()
                        } else {
                            optional(Shape::Ref, None)
                        }
                    }
                    None => this(),
                }
            }
            ("flatMap", 1) if shape == Shape::Ref => {
                if f.is_null() {
                    return Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)"]));
                }
                match v {
                    Some(x) => {
                        let r = self.call_lambda(&f, vec![x.clone()])?;
                        match &r {
                            Value::Obj(crate::time::Obj::Stream(p)) if matches!(&**p, Object::Optional(Shape::Ref, _)) => r,
                            Value::Null => return Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)"])),
                            other => return Err(crate::augmentation::cast_failure(other, OPTIONAL)),
                        }
                    }
                    None => this(),
                }
            }
            (n, a) => return Err(unsupported(format!("the method [{}, {n}/{a}]", shape.optional()))),
        })
    }

    /// The puller of an iterator or a spliterator, taken while it runs
    fn with_puller<T>(&mut self, p: &RefCell<Option<Puller>>, f: impl FnOnce(&mut Self, &mut Puller) -> R<T>) -> R<T> {
        let Some(mut puller) = p.borrow_mut().take() else {
            return Err(unsupported("a stream's iterator used from within its own walk".into()));
        };
        let r = f(self, &mut puller);
        *p.borrow_mut() = Some(puller);
        r
    }

    fn iterator_op(&mut self, shape: Shape, p: &RefCell<Option<Puller>>, name: &str, args: &[Value]) -> R<Value> {
        let (adapter, next_line, next_name, fer_line, boxed_line) = shape.adapter();
        let past_end = |boxed: bool| {
            let mut frames = vec![format!("{adapter}.{next_name}(Spliterators.java:{next_line})")];
            if boxed && shape != Shape::Ref {
                let of = match shape {
                    Shape::Int => "OfInt",
                    Shape::Long => "OfLong",
                    _ => "OfDouble",
                };
                frames.push(format!("PrimitiveIterator${of}.next(PrimitiveIterator.java:{boxed_line})"));
            }
            let frames: Vec<&str> = frames.iter().map(String::as_str).collect();
            fail("no_such_element_exception", None, &frames)
        };
        match (name, args.len()) {
            ("hasNext", 0) => self.with_puller(p, |i, pl| pl.has_next(i)).map(Value::Bool),
            ("next" | "nextInt" | "nextLong" | "nextDouble", 0) if name == "next" || name == next_name => {
                match self.with_puller(p, |i, pl| pl.pull(i))? {
                    Some(v) => Ok(v),
                    None => Err(past_end(name == "next")),
                }
            }
            ("remove", 0) => Err(fail("unsupported_operation_exception", Some("remove"), &["Iterator.remove(Iterator.java:102)"])),
            ("forEachRemaining", 1) => {
                let f = args[0].clone();
                if f.is_null() {
                    return Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)", &format!("{adapter}.forEachRemaining(Spliterators.java:{fer_line})")]));
                }
                self.with_puller(p, |i, pl| {
                    while let Some(v) = pl.pull(i)? {
                        i.call_lambda(&f, vec![v])?;
                        i.poll_element()?;
                    }
                    Ok(Value::Null)
                })
            }
            (n, a) => Err(unsupported(format!("the method [{}, {n}/{a}]", shape_iterator(shape)))),
        }
    }

    fn spliterator_op(&mut self, shape: Shape, p: &RefCell<Option<Puller>>, name: &str, args: &[Value]) -> R<Value> {
        match (name, args.len()) {
            ("tryAdvance", 1) => {
                let f = args[0].clone();
                if f.is_null() {
                    return Err(null_function());
                }
                self.with_puller(p, |i, pl| match pl.pull(i)? {
                    Some(v) => {
                        i.call_lambda(&f, vec![v])?;
                        Ok(Value::Bool(true))
                    }
                    None => Ok(Value::Bool(false)),
                })
            }
            ("forEachRemaining", 1) => {
                let f = args[0].clone();
                if f.is_null() {
                    return Err(null_function());
                }
                self.with_puller(p, |i, pl| {
                    while let Some(v) = pl.pull(i)? {
                        i.call_lambda(&f, vec![v])?;
                        i.poll_element()?;
                    }
                    Ok(Value::Null)
                })
            }
            ("estimateSize", 0) => self.with_puller(p, |_, pl| {
                pl.pipeline.source.bind();
                let left = pl.pipeline.source.size().unwrap_or(i64::MAX);
                Ok(Value::Long(left + pl.out.len() as i64))
            }),
            ("getExactSizeIfKnown", 0) => self.with_puller(p, |_, pl| {
                pl.pipeline.source.bind();
                Ok(Value::Long(if pl.characteristics() & SIZED != 0 {
                    pl.pipeline.source.size().unwrap_or(-1) + pl.out.len() as i64
                } else {
                    -1
                }))
            }),
            ("characteristics", 0) => self.with_puller(p, |_, pl| Ok(Value::Int(pl.characteristics()))),
            ("hasCharacteristics", 1) => {
                let c = args[0].as_i32().unwrap_or(0);
                self.with_puller(p, |_, pl| Ok(Value::Bool(pl.characteristics() & c == c)))
            }
            ("trySplit", 0) => self.with_puller(p, |_, pl| {
                if !pl.pipeline.stages.is_empty() || pl.wrapped || pl.started && !pl.out.is_empty() {
                    return Ok(Value::Null);
                }
                Ok(match pl.pipeline.source.try_split()? {
                    Some(source) => {
                        let ordered = source.characteristics() & ORDERED != 0;
                        let pipeline = Pipeline { source, head: pl.pipeline.head, stages: Vec::new(), shape, ordered };
                        value(Object::Spliterator(shape, RefCell::new(Some(Puller::new(pipeline)))))
                    }
                    None => Value::Null,
                })
            }),
            ("getComparator", 0) => self.with_puller(p, |_, pl| {
                if pl.characteristics() & SORTED != 0 {
                    // sorted by the natural order: no comparator
                    Ok(Value::Null)
                } else {
                    Err(fail("illegal_state_exception", None, &["Spliterator.getComparator(Spliterator.java:471)"]))
                }
            }),
            (n, a) => Err(unsupported(format!("the method [{}, {n}/{a}]", shape_spliterator(shape)))),
        }
    }
}

fn shape_iterator(shape: Shape) -> &'static str {
    match shape {
        Shape::Ref => crate::iterator::ITERATOR,
        Shape::Int => OF_INT,
        Shape::Long => OF_LONG,
        Shape::Double => OF_DOUBLE,
    }
}

fn shape_spliterator(shape: Shape) -> &'static str {
    match shape {
        Shape::Ref => SPLITERATOR,
        Shape::Int => SPLITERATOR_OF_INT,
        Shape::Long => SPLITERATOR_OF_LONG,
        Shape::Double => SPLITERATOR_OF_DOUBLE,
    }
}

/// The methods that need no interpreter, for calls that reach a stream
/// object outside a method call's evaluation (a getter's)
pub fn call(o: &Rc<Object>, name: &str, args: &[Value]) -> R<Value> {
    match (&**o, name, args.len()) {
        (_, "toString", 0) => Ok(Value::str(&o.to_java_string())),
        (_, "hashCode", 0) => Ok(Value::Int(o.hash_code())),
        (Object::Stats(s), ..) => stats_op(s, name, args),
        (Object::Optional(_, v), "isPresent", 0) => Ok(Value::Bool(v.is_some())),
        _ => Err(unsupported(format!("the method [{}, {name}/{}]", o.class_name(), args.len()))),
    }
}

/// The functional interfaces of java.util.function.txt the stream API
/// takes, beyond those lookup.rs lists: each one's method (its name, its
/// parameters, its return)
pub fn functional(class: &str) -> Option<(&'static str, &'static [&'static str], &'static str)> {
    let f = "java.util.function.";
    let simple = class.strip_prefix(f)?;
    Some(match simple {
        "IntPredicate" => ("test", &["int"], "boolean"),
        "LongPredicate" => ("test", &["long"], "boolean"),
        "DoublePredicate" => ("test", &["double"], "boolean"),
        "IntFunction" => ("apply", &["int"], "def"),
        "LongFunction" => ("apply", &["long"], "def"),
        "DoubleFunction" => ("apply", &["double"], "def"),
        "IntUnaryOperator" => ("applyAsInt", &["int"], "int"),
        "LongUnaryOperator" => ("applyAsLong", &["long"], "long"),
        "DoubleUnaryOperator" => ("applyAsDouble", &["double"], "double"),
        "IntBinaryOperator" => ("applyAsInt", &["int", "int"], "int"),
        "LongBinaryOperator" => ("applyAsLong", &["long", "long"], "long"),
        "DoubleBinaryOperator" => ("applyAsDouble", &["double", "double"], "double"),
        "IntConsumer" => ("accept", &["int"], "void"),
        "LongConsumer" => ("accept", &["long"], "void"),
        "DoubleConsumer" => ("accept", &["double"], "void"),
        "IntSupplier" => ("getAsInt", &[], "int"),
        "LongSupplier" => ("getAsLong", &[], "long"),
        "DoubleSupplier" => ("getAsDouble", &[], "double"),
        "BooleanSupplier" => ("getAsBoolean", &[], "boolean"),
        "IntToLongFunction" => ("applyAsLong", &["int"], "long"),
        "IntToDoubleFunction" => ("applyAsDouble", &["int"], "double"),
        "LongToIntFunction" => ("applyAsInt", &["long"], "int"),
        "LongToDoubleFunction" => ("applyAsDouble", &["long"], "double"),
        "DoubleToIntFunction" => ("applyAsInt", &["double"], "int"),
        "DoubleToLongFunction" => ("applyAsLong", &["double"], "long"),
        "ToIntFunction" => ("applyAsInt", &["def"], "int"),
        "ToLongFunction" => ("applyAsLong", &["def"], "long"),
        "ObjLongConsumer" => ("accept", &["def", "long"], "void"),
        "ObjDoubleConsumer" => ("accept", &["def", "double"], "void"),
        "ToIntBiFunction" => ("applyAsInt", &["def", "def"], "int"),
        "ToLongBiFunction" => ("applyAsLong", &["def", "def"], "long"),
        "ToDoubleBiFunction" => ("applyAsDouble", &["def", "def"], "double"),
        _ => return None,
    })
}

const FUNCTIONAL: &[&str] = &[
    "IntPredicate", "LongPredicate", "DoublePredicate", "IntFunction", "LongFunction", "DoubleFunction", "IntUnaryOperator", "LongUnaryOperator",
    "DoubleUnaryOperator", "IntBinaryOperator", "LongBinaryOperator", "DoubleBinaryOperator", "IntConsumer", "LongConsumer", "DoubleConsumer",
    "IntSupplier", "LongSupplier", "DoubleSupplier", "BooleanSupplier", "IntToLongFunction", "IntToDoubleFunction", "LongToIntFunction",
    "LongToDoubleFunction", "DoubleToIntFunction", "DoubleToLongFunction", "ToIntFunction", "ToLongFunction", "ObjLongConsumer",
    "ObjDoubleConsumer", "ToIntBiFunction", "ToLongBiFunction", "ToDoubleBiFunction",
];

/// The classes here by the names a script writes
pub fn resolve_class(name: &str) -> Option<&'static str> {
    const CLASSES: &[&str] = &[
        BASE_STREAM, STREAM, INT_STREAM, LONG_STREAM, DOUBLE_STREAM, COLLECTOR, COLLECTORS, OPTIONAL, OPTIONAL_INT, OPTIONAL_LONG,
        OPTIONAL_DOUBLE, PRIMITIVE_ITERATOR, OF_INT, OF_LONG, OF_DOUBLE, SPLITERATOR, SPLITERATOR_OF_PRIMITIVE, SPLITERATOR_OF_INT,
        SPLITERATOR_OF_LONG, SPLITERATOR_OF_DOUBLE, INT_STATS, LONG_STATS, DOUBLE_STATS,
    ];
    for c in CLASSES {
        // the simple name (with its outer class's: PrimitiveIterator.OfInt)
        let simple = c.rsplit('.').next().unwrap_or(c).replace('$', ".");
        if name == simple || name == c.replace('$', ".") || name == *c {
            return Some(c);
        }
    }
    for f in FUNCTIONAL {
        if name == *f || name.strip_prefix("java.util.function.") == Some(f) {
            return functional_class(f);
        }
    }
    None
}

fn functional_class(simple: &str) -> Option<&'static str> {
    Some(match simple {
        "IntPredicate" => "java.util.function.IntPredicate",
        "LongPredicate" => "java.util.function.LongPredicate",
        "DoublePredicate" => "java.util.function.DoublePredicate",
        "IntFunction" => "java.util.function.IntFunction",
        "LongFunction" => "java.util.function.LongFunction",
        "DoubleFunction" => "java.util.function.DoubleFunction",
        "IntUnaryOperator" => "java.util.function.IntUnaryOperator",
        "LongUnaryOperator" => "java.util.function.LongUnaryOperator",
        "DoubleUnaryOperator" => "java.util.function.DoubleUnaryOperator",
        "IntBinaryOperator" => "java.util.function.IntBinaryOperator",
        "LongBinaryOperator" => "java.util.function.LongBinaryOperator",
        "DoubleBinaryOperator" => "java.util.function.DoubleBinaryOperator",
        "IntConsumer" => "java.util.function.IntConsumer",
        "LongConsumer" => "java.util.function.LongConsumer",
        "DoubleConsumer" => "java.util.function.DoubleConsumer",
        "IntSupplier" => "java.util.function.IntSupplier",
        "LongSupplier" => "java.util.function.LongSupplier",
        "DoubleSupplier" => "java.util.function.DoubleSupplier",
        "BooleanSupplier" => "java.util.function.BooleanSupplier",
        "IntToLongFunction" => "java.util.function.IntToLongFunction",
        "IntToDoubleFunction" => "java.util.function.IntToDoubleFunction",
        "LongToIntFunction" => "java.util.function.LongToIntFunction",
        "LongToDoubleFunction" => "java.util.function.LongToDoubleFunction",
        "DoubleToIntFunction" => "java.util.function.DoubleToIntFunction",
        "DoubleToLongFunction" => "java.util.function.DoubleToLongFunction",
        "ToIntFunction" => "java.util.function.ToIntFunction",
        "ToLongFunction" => "java.util.function.ToLongFunction",
        "ObjLongConsumer" => "java.util.function.ObjLongConsumer",
        "ObjDoubleConsumer" => "java.util.function.ObjDoubleConsumer",
        "ToIntBiFunction" => "java.util.function.ToIntBiFunction",
        "ToLongBiFunction" => "java.util.function.ToLongBiFunction",
        "ToDoubleBiFunction" => "java.util.function.ToDoubleBiFunction",
        _ => return None,
    })
}

/// A class this file holds whole (a method it lacks is not found)
pub fn complete_class(class: &str) -> bool {
    resolve_class(class) == Some(class) && class != COLLECTOR && !class.starts_with("java.util.function.")
}

pub fn supertypes(class: &str) -> Option<&'static [&'static str]> {
    if let Some((_, shape)) = pipeline_class(class) {
        return Some(match shape {
            Shape::Ref => &[STREAM, BASE_STREAM, OBJECT],
            Shape::Int => &[INT_STREAM, BASE_STREAM, OBJECT],
            Shape::Long => &[LONG_STREAM, BASE_STREAM, OBJECT],
            Shape::Double => &[DOUBLE_STREAM, BASE_STREAM, OBJECT],
        });
    }
    Some(match class {
        STREAM => &[STREAM, BASE_STREAM, OBJECT],
        INT_STREAM => &[INT_STREAM, BASE_STREAM, OBJECT],
        LONG_STREAM => &[LONG_STREAM, BASE_STREAM, OBJECT],
        DOUBLE_STREAM => &[DOUBLE_STREAM, BASE_STREAM, OBJECT],
        BASE_STREAM => &[BASE_STREAM, OBJECT],
        OPTIONAL => &[OPTIONAL, OBJECT],
        OPTIONAL_INT => &[OPTIONAL_INT, OBJECT],
        OPTIONAL_LONG => &[OPTIONAL_LONG, OBJECT],
        OPTIONAL_DOUBLE => &[OPTIONAL_DOUBLE, OBJECT],
        COLLECTOR | "java.util.stream.Collectors$CollectorImpl" => &[COLLECTOR, OBJECT],
        INT_STATS => &[INT_STATS, "java.util.function.IntConsumer", OBJECT],
        LONG_STATS => &[LONG_STATS, "java.util.function.LongConsumer", "java.util.function.IntConsumer", OBJECT],
        DOUBLE_STATS => &[DOUBLE_STATS, "java.util.function.DoubleConsumer", OBJECT],
        PRIMITIVE_ITERATOR => &[PRIMITIVE_ITERATOR, crate::iterator::ITERATOR, OBJECT],
        OF_INT | "java.util.Spliterators$2Adapter" => &[OF_INT, PRIMITIVE_ITERATOR, crate::iterator::ITERATOR, OBJECT],
        OF_LONG | "java.util.Spliterators$3Adapter" => &[OF_LONG, PRIMITIVE_ITERATOR, crate::iterator::ITERATOR, OBJECT],
        OF_DOUBLE | "java.util.Spliterators$4Adapter" => &[OF_DOUBLE, PRIMITIVE_ITERATOR, crate::iterator::ITERATOR, OBJECT],
        "java.util.Spliterators$1Adapter" => &[crate::iterator::ITERATOR, OBJECT],
        SPLITERATOR
        | "java.util.ArrayList$ArrayListSpliterator"
        | "java.util.HashMap$KeySpliterator"
        | "java.util.HashMap$ValueSpliterator"
        | "java.util.HashMap$EntrySpliterator"
        | "java.util.Spliterators$IteratorSpliterator"
        | "java.util.Spliterators$EmptySpliterator$OfRef"
        | "java.util.stream.StreamSpliterators$WrappingSpliterator"
        | "java.util.stream.Streams$ConcatSpliterator$OfRef" => &[SPLITERATOR, OBJECT],
        SPLITERATOR_OF_PRIMITIVE => &[SPLITERATOR_OF_PRIMITIVE, SPLITERATOR, OBJECT],
        SPLITERATOR_OF_INT
        | "java.util.stream.Streams$RangeIntSpliterator"
        | "java.util.Spliterators$IntArraySpliterator"
        | "java.util.Spliterators$EmptySpliterator$OfInt"
        | "java.util.stream.StreamSpliterators$IntWrappingSpliterator"
        | "java.util.stream.Streams$ConcatSpliterator$OfInt" => &[SPLITERATOR_OF_INT, SPLITERATOR_OF_PRIMITIVE, SPLITERATOR, OBJECT],
        SPLITERATOR_OF_LONG
        | "java.util.stream.Streams$RangeLongSpliterator"
        | "java.util.Spliterators$LongArraySpliterator"
        | "java.util.Spliterators$EmptySpliterator$OfLong"
        | "java.util.stream.StreamSpliterators$LongWrappingSpliterator"
        | "java.util.stream.Streams$ConcatSpliterator$OfLong" => &[SPLITERATOR_OF_LONG, SPLITERATOR_OF_PRIMITIVE, SPLITERATOR, OBJECT],
        SPLITERATOR_OF_DOUBLE
        | "java.util.Spliterators$DoubleArraySpliterator"
        | "java.util.Spliterators$EmptySpliterator$OfDouble"
        | "java.util.stream.StreamSpliterators$DoubleWrappingSpliterator"
        | "java.util.stream.Streams$ConcatSpliterator$OfDouble" => &[SPLITERATOR_OF_DOUBLE, SPLITERATOR_OF_PRIMITIVE, SPLITERATOR, OBJECT],
        _ => return None,
    })
}

/// A type name of the signatures below
fn ty(name: &str) -> Ty {
    match name {
        "void" => Ty::Void,
        "def" => Ty::Def,
        "Object" => Ty::class(OBJECT),
        "Iterator" => Ty::class(crate::iterator::ITERATOR),
        "Comparator" => Ty::class(crate::lookup::COMPARATOR),
        "Predicate" => Ty::class(crate::lookup::PREDICATE),
        "Function" => Ty::class(crate::lookup::FUNCTION),
        "Consumer" => Ty::class(crate::lookup::CONSUMER),
        "BiConsumer" => Ty::class(crate::lookup::BI_CONSUMER),
        "BiFunction" => Ty::class(crate::lookup::BI_FUNCTION),
        "BinaryOperator" => Ty::class(crate::lookup::BINARY_OPERATOR),
        "Supplier" => Ty::class(crate::lookup::SUPPLIER),
        "ToDoubleFunction" => Ty::class(crate::lookup::TO_DOUBLE_FUNCTION),
        "ObjIntConsumer" => Ty::class(crate::lookup::OBJ_INT_CONSUMER),
        "CharSequence" => Ty::class("java.lang.CharSequence"),
        "Integer" => Ty::class(crate::types::INTEGER),
        "Long" => Ty::class(crate::types::LONG),
        "Double" => Ty::class(crate::types::DOUBLE),
        "int[]" | "long[]" | "double[]" => Ty::class(match name {
            "int[]" => "int[]",
            "long[]" => "long[]",
            _ => "double[]",
        }),
        p => match Prim::from_name(p) {
            Some(p) => Ty::Prim(p),
            None => Ty::class(resolve_class(p).unwrap_or(OBJECT)),
        },
    }
}

fn sig(params: &[&str], ret: &str) -> Sig {
    Sig { params: params.iter().map(|p| ty(p)).collect(), ret: ty(ret) }
}

/// The methods of a stream interface, by shape: (name, parameters, return)
fn stream_method(shape: Shape, name: &str, arity: usize) -> Option<Sig> {
    let (me, el, pred, unary, binary, consumer, opt, iter, split, stats, arr) = match shape {
        Shape::Ref => ("Stream", "def", "Predicate", "Function", "BinaryOperator", "Consumer", "Optional", "Iterator", "Spliterator", "", ""),
        Shape::Int => ("IntStream", "int", "IntPredicate", "IntUnaryOperator", "IntBinaryOperator", "IntConsumer", "OptionalInt", "PrimitiveIterator.OfInt", "Spliterator.OfInt", "IntSummaryStatistics", "int[]"),
        Shape::Long => ("LongStream", "long", "LongPredicate", "LongUnaryOperator", "LongBinaryOperator", "LongConsumer", "OptionalLong", "PrimitiveIterator.OfLong", "Spliterator.OfLong", "LongSummaryStatistics", "long[]"),
        Shape::Double => ("DoubleStream", "double", "DoublePredicate", "DoubleUnaryOperator", "DoubleBinaryOperator", "DoubleConsumer", "OptionalDouble", "PrimitiveIterator.OfDouble", "Spliterator.OfDouble", "DoubleSummaryStatistics", "double[]"),
    };
    let prim = shape != Shape::Ref;
    Some(match (name, arity) {
        ("allMatch" | "anyMatch" | "noneMatch", 1) => sig(&[pred], "boolean"),
        ("filter", 1) => sig(&[pred], me),
        ("map", 1) => sig(&[unary], me),
        ("peek", 1) => sig(&[consumer], me),
        ("forEach" | "forEachOrdered", 1) => sig(&[consumer], "void"),
        ("count", 0) => sig(&[], "long"),
        ("distinct" | "sorted" | "sequential", 0) => sig(&[], me),
        ("limit" | "skip", 1) => sig(&["long"], me),
        ("findAny" | "findFirst", 0) => sig(&[], opt),
        ("iterator", 0) => sig(&[], iter),
        ("spliterator", 0) => sig(&[], split),
        ("reduce", 1) => sig(&[binary], opt),
        ("reduce", 2) => sig(&[el, binary], el),
        ("sorted", 1) if !prim => sig(&["Comparator"], me),
        ("min" | "max", 1) if !prim => sig(&["Comparator"], opt),
        ("min" | "max", 0) if prim => sig(&[], opt),
        ("collect", 1) if !prim => sig(&["Collector"], "def"),
        ("collect", 3) if !prim => sig(&["Supplier", "BiConsumer", "BiConsumer"], "def"),
        ("collect", 3) => sig(
            &[
                "Supplier",
                match shape {
                    Shape::Int => "ObjIntConsumer",
                    Shape::Long => "ObjLongConsumer",
                    _ => "ObjDoubleConsumer",
                },
                "BiConsumer",
            ],
            "def",
        ),
        ("reduce", 3) if !prim => sig(&["def", "BiFunction", "BinaryOperator"], "def"),
        ("flatMap", 1) if !prim => sig(&["Function"], "Stream"),
        ("flatMapToInt", 1) if !prim => sig(&["Function"], "IntStream"),
        ("flatMapToLong", 1) if !prim => sig(&["Function"], "LongStream"),
        ("flatMapToDouble", 1) if !prim => sig(&["Function"], "DoubleStream"),
        ("flatMap", 1) => sig(
            &[match shape {
                Shape::Int => "IntFunction",
                Shape::Long => "LongFunction",
                _ => "DoubleFunction",
            }],
            me,
        ),
        ("mapToInt", 1) => sig(
            &[match shape {
                Shape::Ref => "ToIntFunction",
                Shape::Long => "LongToIntFunction",
                Shape::Double => "DoubleToIntFunction",
                Shape::Int => return None,
            }],
            "IntStream",
        ),
        ("mapToLong", 1) => sig(
            &[match shape {
                Shape::Ref => "ToLongFunction",
                Shape::Int => "IntToLongFunction",
                Shape::Double => "DoubleToLongFunction",
                Shape::Long => return None,
            }],
            "LongStream",
        ),
        ("mapToDouble", 1) => sig(
            &[match shape {
                Shape::Ref => "ToDoubleFunction",
                Shape::Int => "IntToDoubleFunction",
                Shape::Long => "LongToDoubleFunction",
                Shape::Double => return None,
            }],
            "DoubleStream",
        ),
        ("mapToObj", 1) if prim => sig(
            &[match shape {
                Shape::Int => "IntFunction",
                Shape::Long => "LongFunction",
                _ => "DoubleFunction",
            }],
            "Stream",
        ),
        ("boxed", 0) if prim => sig(&[], "Stream"),
        ("asLongStream", 0) if shape == Shape::Int => sig(&[], "LongStream"),
        ("asDoubleStream", 0) if matches!(shape, Shape::Int | Shape::Long) => sig(&[], "DoubleStream"),
        ("average", 0) if prim => sig(&[], "OptionalDouble"),
        ("sum", 0) if prim => sig(&[], el),
        ("summaryStatistics", 0) if prim => sig(&[], stats),
        ("toArray", 0) if prim => sig(&[], arr),
        // def[]: an array of objects, which this port does not hold yet
        ("toArray", 0) => sig(&[], "def"),
        ("toArray", 1) if !prim => sig(&["IntFunction"], "def"),
        _ => return None,
    })
}

fn optional_method(shape: Shape, name: &str, arity: usize) -> Option<Sig> {
    let (el, get, consumer, supplier) = match shape {
        Shape::Ref => ("def", "get", "Consumer", "Supplier"),
        Shape::Int => ("int", "getAsInt", "IntConsumer", "IntSupplier"),
        Shape::Long => ("long", "getAsLong", "LongConsumer", "LongSupplier"),
        Shape::Double => ("double", "getAsDouble", "DoubleConsumer", "DoubleSupplier"),
    };
    Some(match (name, arity) {
        (n, 0) if n == get => sig(&[], el),
        ("isPresent", 0) => sig(&[], "boolean"),
        ("ifPresent", 1) => sig(&[consumer], "void"),
        ("orElse", 1) => sig(&[el], el),
        ("orElseGet", 1) => sig(&[supplier], el),
        ("orElseThrow", 1) => sig(&["Supplier"], el),
        ("filter", 1) if shape == Shape::Ref => sig(&["Predicate"], "Optional"),
        ("map" | "flatMap", 1) if shape == Shape::Ref => sig(&["Function"], "Optional"),
        _ => return None,
    })
}

pub fn declared(class: &str, name: &str, arity: usize) -> Option<Sig> {
    // Object.hashCode, which the core whitelist holds for every class
    if (name, arity) == ("hashCode", 0) && resolve_class(class) == Some(class) && !class.starts_with("java.util.function.") {
        return Some(sig(&[], "int"));
    }
    if matches!(class, crate::types::STRING | "java.lang.CharSequence") && matches!((name, arity), ("chars" | "codePoints", 0)) {
        return Some(sig(&[], "IntStream"));
    }
    if let Some(shape) = Shape::of_interface(class) {
        return stream_method(shape, name, arity);
    }
    let stats = |int: bool, el: &str| -> Option<Sig> {
        Some(match (name, arity) {
            ("combine", 1) => sig(&[class.rsplit('.').next().unwrap_or("")], "void"),
            // IntConsumer.accept (and LongConsumer's, DoubleConsumer's)
            ("accept", 1) => sig(&[el], "void"),
            ("getAverage", 0) => sig(&[], "double"),
            ("getCount", 0) => sig(&[], "long"),
            ("getMax" | "getMin", 0) => sig(&[], el),
            ("getSum", 0) => sig(&[], if int { "long" } else { el }),
            _ => return None,
        })
    };
    match class {
        BASE_STREAM => Some(match (name, arity) {
            ("close", 0) => sig(&[], "void"),
            ("isParallel", 0) => sig(&[], "boolean"),
            ("iterator", 0) => sig(&[], "Iterator"),
            ("sequential" | "unordered", 0) => sig(&[], "BaseStream"),
            ("spliterator", 0) => sig(&[], "Spliterator"),
            _ => return None,
        }),
        OPTIONAL => optional_method(Shape::Ref, name, arity),
        OPTIONAL_INT => optional_method(Shape::Int, name, arity),
        OPTIONAL_LONG => optional_method(Shape::Long, name, arity),
        OPTIONAL_DOUBLE => optional_method(Shape::Double, name, arity),
        INT_STATS => stats(true, "int"),
        LONG_STATS => stats(false, "long"),
        DOUBLE_STATS => stats(false, "double"),
        PRIMITIVE_ITERATOR => match (name, arity) {
            ("forEachRemaining", 1) => Some(sig(&["def"], "void")),
            _ => None,
        },
        OF_INT | OF_LONG | OF_DOUBLE => {
            let (boxed, el, consumer, next) = match class {
                OF_INT => ("Integer", "int", "IntConsumer", "nextInt"),
                OF_LONG => ("Long", "long", "LongConsumer", "nextLong"),
                _ => ("Double", "double", "DoubleConsumer", "nextDouble"),
            };
            Some(match (name, arity) {
                ("forEachRemaining", 1) => sig(&[consumer], "void"),
                ("next", 0) => sig(&[], boxed),
                (n, 0) if n == next => sig(&[], el),
                _ => return None,
            })
        }
        SPLITERATOR => Some(match (name, arity) {
            ("characteristics", 0) => sig(&[], "int"),
            ("estimateSize" | "getExactSizeIfKnown", 0) => sig(&[], "long"),
            ("forEachRemaining" | "tryAdvance", 1) => sig(&["Consumer"], if name == "tryAdvance" { "boolean" } else { "void" }),
            ("getComparator", 0) => sig(&[], "Comparator"),
            ("hasCharacteristics", 1) => sig(&["int"], "boolean"),
            ("trySplit", 0) => sig(&[], "Spliterator"),
            _ => return None,
        }),
        SPLITERATOR_OF_PRIMITIVE => Some(match (name, arity) {
            ("forEachRemaining", 1) => sig(&["def"], "void"),
            ("tryAdvance", 1) => sig(&["def"], "boolean"),
            ("trySplit", 0) => sig(&[], "Spliterator.OfPrimitive"),
            _ => return None,
        }),
        SPLITERATOR_OF_INT | SPLITERATOR_OF_LONG | SPLITERATOR_OF_DOUBLE => {
            let (consumer, me) = match class {
                SPLITERATOR_OF_INT => ("IntConsumer", "Spliterator.OfInt"),
                SPLITERATOR_OF_LONG => ("LongConsumer", "Spliterator.OfLong"),
                _ => ("DoubleConsumer", "Spliterator.OfDouble"),
            };
            Some(match (name, arity) {
                ("forEachRemaining", 1) => sig(&[consumer], "void"),
                ("trySplit", 0) => sig(&[], me),
                _ => return None,
            })
        }
        crate::types::COLLECTION => match (name, arity) {
            ("stream", 0) => Some(sig(&[], "Stream")),
            _ => None,
        },
        _ => None,
    }
}

pub fn static_method(class: &str, name: &str, arity: usize) -> Option<Sig> {
    let collectors = |name: &str, arity: usize| -> Option<Sig> {
        Some(match (name, arity) {
            ("averagingDouble" | "summingDouble" | "summarizingDouble", 1) => sig(&["ToDoubleFunction"], "Collector"),
            ("averagingInt" | "summingInt" | "summarizingInt", 1) => sig(&["ToIntFunction"], "Collector"),
            ("averagingLong" | "summingLong" | "summarizingLong", 1) => sig(&["ToLongFunction"], "Collector"),
            ("collectingAndThen", 2) => sig(&["Collector", "Function"], "Collector"),
            ("counting" | "joining" | "toList" | "toSet", 0) => sig(&[], "Collector"),
            ("groupingBy", 1) => sig(&["Function"], "Collector"),
            ("groupingBy", 2) => sig(&["Function", "Collector"], "Collector"),
            ("groupingBy", 3) => sig(&["Function", "Supplier", "Collector"], "Collector"),
            ("joining", 1) => sig(&["CharSequence"], "Collector"),
            ("joining", 3) => sig(&["CharSequence", "CharSequence", "CharSequence"], "Collector"),
            ("mapping", 2) => sig(&["Function", "Collector"], "Collector"),
            ("maxBy" | "minBy", 1) => sig(&["Comparator"], "Collector"),
            ("partitioningBy", 1) => sig(&["Predicate"], "Collector"),
            ("partitioningBy", 2) => sig(&["Predicate", "Collector"], "Collector"),
            ("reducing", 1) => sig(&["BinaryOperator"], "Collector"),
            ("reducing", 2) => sig(&["def", "BinaryOperator"], "Collector"),
            ("reducing", 3) => sig(&["def", "Function", "BinaryOperator"], "Collector"),
            ("toCollection", 1) => sig(&["Supplier"], "Collector"),
            ("toMap", 2) => sig(&["Function", "Function"], "Collector"),
            ("toMap", 3) => sig(&["Function", "Function", "BinaryOperator"], "Collector"),
            ("toMap", 4) => sig(&["Function", "Function", "BinaryOperator", "Supplier"], "Collector"),
            _ => return None,
        })
    };
    let streams = |me: &str, el: &str, arr: &str| -> Option<Sig> {
        Some(match (name, arity) {
            ("concat", 2) => sig(&[me, me], me),
            ("empty", 0) => sig(&[], me),
            ("of", 1) if !arr.is_empty() => sig(&[arr], me),
            ("range" | "rangeClosed", 2) if el == "int" || el == "long" => sig(&[el, el], me),
            _ => return None,
        })
    };
    match class {
        COLLECTORS => collectors(name, arity),
        STREAM => streams("Stream", "def", ""),
        INT_STREAM => streams("IntStream", "int", "int[]"),
        LONG_STREAM => streams("LongStream", "long", "long[]"),
        DOUBLE_STREAM => streams("DoubleStream", "double", "double[]"),
        OPTIONAL => Some(match (name, arity) {
            ("empty", 0) => sig(&[], "Optional"),
            ("of" | "ofNullable", 1) => sig(&["def"], "Optional"),
            _ => return None,
        }),
        OPTIONAL_INT | OPTIONAL_LONG | OPTIONAL_DOUBLE => {
            let (me, el) = match class {
                OPTIONAL_INT => ("OptionalInt", "int"),
                OPTIONAL_LONG => ("OptionalLong", "long"),
                _ => ("OptionalDouble", "double"),
            };
            Some(match (name, arity) {
                ("empty", 0) => sig(&[], me),
                ("of", 1) => sig(&[el], me),
                _ => return None,
            })
        }
        _ => None,
    }
}

pub fn static_field(class: &str, name: &str) -> Option<(Ty, Value)> {
    if class != SPLITERATOR {
        return None;
    }
    let v = match name {
        "CONCURRENT" => CONCURRENT,
        "DISTINCT" => DISTINCT,
        "IMMUTABLE" => IMMUTABLE,
        "NONNULL" => NONNULL,
        "ORDERED" => ORDERED,
        "SIZED" => SIZED,
        "SORTED" => SORTED,
        "SUBSIZED" => SUBSIZED,
        _ => return None,
    };
    Some((Ty::Prim(Prim::Int), Value::Int(v)))
}

pub fn constructor(class: &str, arity: usize) -> Option<Sig> {
    match (class, arity) {
        (INT_STATS | LONG_STATS | DOUBLE_STATS, 0) => Some(sig(&[], "void")),
        _ => None,
    }
}

pub fn construct(class: &str, args: &[Value]) -> Option<Value> {
    let shape = match (class, args.len()) {
        (INT_STATS, 0) => Shape::Int,
        (LONG_STATS, 0) => Shape::Long,
        (DOUBLE_STATS, 0) => Shape::Double,
        _ => return None,
    };
    Some(value(Object::Stats(RefCell::new(Stats::new(shape)))))
}

fn collector(c: Collector) -> Value {
    value(Object::Collector(Rc::new(c)))
}

fn as_collector(v: &Value) -> R<Rc<Collector>> {
    if let Value::Obj(crate::time::Obj::Stream(o)) = v {
        if let Object::Collector(c) = &**o {
            return Ok(c.clone());
        }
    }
    Err(if v.is_null() { null_function() } else { crate::augmentation::cast_failure(v, COLLECTOR) })
}

/// The pipeline of a stream given to Stream.concat (linked by it)
fn concat_half(v: &Value, shape: Shape) -> R<Puller> {
    if v.is_null() {
        return Err(null_function());
    }
    Ok(Puller::new(take_stream(v, shape)?))
}

pub fn call_static(class: &str, name: &str, args: &[Value]) -> Option<R<Value>> {
    let shape = Shape::of_interface(class);
    let text = |i: usize| -> String { args[i].to_java_string() };
    let a = |i: usize| args[i].clone();
    let opt_a = |i: usize| Some(args[i].clone()).filter(|v| !v.is_null());
    Some(Ok(match (class, name, args.len()) {
        (_, "empty", 0) if shape.is_some() => head(shape.unwrap_or(Shape::Ref), Source::Empty),
        (_, "concat", 2) if shape.is_some() => {
            let shape = shape.unwrap_or(Shape::Ref);
            let first = match concat_half(&args[0], shape) {
                Ok(p) => p,
                Err(e) => return Some(Err(e)),
            };
            let second = match concat_half(&args[1], shape) {
                Ok(p) => p,
                Err(e) => return Some(Err(e)),
            };
            head(shape, Source::Concat(Box::new(first), Box::new(second)))
        }
        (INT_STREAM | LONG_STREAM, "range" | "rangeClosed", 2) => {
            let (lo, hi) = (args[0].as_i64().unwrap_or(0), args[1].as_i64().unwrap_or(0));
            let (next, last) = if name == "range" {
                if hi <= lo {
                    (1, 0)
                } else {
                    (lo, hi - 1)
                }
            } else if hi < lo {
                (1, 0)
            } else {
                (lo, hi)
            };
            head(shape.unwrap_or(Shape::Int), Source::Range { next, last })
        }
        (INT_STREAM | LONG_STREAM | DOUBLE_STREAM, "of", 1) => match &args[0] {
            Value::PrimArray(_, items) => {
                let class = match class {
                    INT_STREAM => "java.util.Spliterators$IntArraySpliterator",
                    LONG_STREAM => "java.util.Spliterators$LongArraySpliterator",
                    _ => "java.util.Spliterators$DoubleArraySpliterator",
                };
                of_items(shape.unwrap_or(Shape::Int), items.clone(), class)
            }
            Value::Null => return Some(Err(Cause::new("null_pointer_exception", "Cannot read the array length because \"array\" is null"))),
            other => return Some(Err(crate::augmentation::cast_failure(other, "int[]"))),
        },
        (OPTIONAL, "empty", 0) => optional(Shape::Ref, None),
        (OPTIONAL, "of", 1) => {
            if args[0].is_null() {
                return Some(Err(fail("null_pointer_exception", None, &["Objects.requireNonNull(Objects.java:220)", "Optional.of(Optional.java:117)"])));
            }
            optional(Shape::Ref, opt_a(0))
        }
        (OPTIONAL, "ofNullable", 1) => optional(Shape::Ref, opt_a(0)),
        (OPTIONAL_INT, "empty", 0) => optional(Shape::Int, None),
        (OPTIONAL_LONG, "empty", 0) => optional(Shape::Long, None),
        (OPTIONAL_DOUBLE, "empty", 0) => optional(Shape::Double, None),
        (OPTIONAL_INT, "of", 1) => optional(Shape::Int, Some(arg_of(Shape::Int, &args[0]))),
        (OPTIONAL_LONG, "of", 1) => optional(Shape::Long, Some(arg_of(Shape::Long, &args[0]))),
        (OPTIONAL_DOUBLE, "of", 1) => optional(Shape::Double, Some(arg_of(Shape::Double, &args[0]))),
        (COLLECTORS, _, _) => {
            let downstream = |i: usize| as_collector(&args[i]);
            let made = (|| -> R<Collector> {
                Ok(match (name, args.len()) {
                    ("toList", 0) => Collector::ToList,
                    ("toSet", 0) => Collector::ToSet,
                    ("toCollection", 1) => Collector::ToCollection(a(0)),
                    ("joining", 0) => Collector::Joining(String::new(), String::new(), String::new()),
                    ("joining", 1) => Collector::Joining(text(0), String::new(), String::new()),
                    ("joining", 3) => Collector::Joining(text(0), text(1), text(2)),
                    ("counting", 0) => Collector::Counting,
                    ("summingInt", 1) => Collector::Summing(Shape::Int, a(0)),
                    ("summingLong", 1) => Collector::Summing(Shape::Long, a(0)),
                    ("summingDouble", 1) => Collector::Summing(Shape::Double, a(0)),
                    ("averagingInt", 1) => Collector::Averaging(Shape::Int, a(0)),
                    ("averagingLong", 1) => Collector::Averaging(Shape::Long, a(0)),
                    ("averagingDouble", 1) => Collector::Averaging(Shape::Double, a(0)),
                    ("summarizingInt", 1) => Collector::Summarizing(Shape::Int, a(0)),
                    ("summarizingLong", 1) => Collector::Summarizing(Shape::Long, a(0)),
                    ("summarizingDouble", 1) => Collector::Summarizing(Shape::Double, a(0)),
                    ("minBy", 1) => Collector::MinMaxBy(a(0), false),
                    ("maxBy", 1) => Collector::MinMaxBy(a(0), true),
                    ("reducing", 1) => Collector::Reducing(None, None, a(0)),
                    ("reducing", 2) => Collector::Reducing(Some(a(0)), None, a(1)),
                    ("reducing", 3) => Collector::Reducing(Some(a(0)), Some(a(1)), a(2)),
                    ("mapping", 2) => Collector::Mapping(a(0), downstream(1)?),
                    ("collectingAndThen", 2) => Collector::CollectingAndThen(downstream(0)?, a(1)),
                    ("groupingBy", 1) => Collector::GroupingBy(a(0), None, Rc::new(Collector::ToList)),
                    ("groupingBy", 2) => Collector::GroupingBy(a(0), None, downstream(1)?),
                    ("groupingBy", 3) => Collector::GroupingBy(a(0), Some(a(1)), downstream(2)?),
                    ("partitioningBy", 1) => Collector::PartitioningBy(a(0), Rc::new(Collector::ToList)),
                    ("partitioningBy", 2) => Collector::PartitioningBy(a(0), downstream(1)?),
                    ("toMap", 2) => Collector::ToMap(a(0), a(1), None, None),
                    ("toMap", 3) => Collector::ToMap(a(0), a(1), Some(a(2)), None),
                    ("toMap", 4) => Collector::ToMap(a(0), a(1), Some(a(2)), Some(a(3))),
                    (n, k) => return Err(unsupported(format!("the method [{COLLECTORS}, {n}/{k}]"))),
                })
            })();
            match made {
                Ok(c) => collector(c),
                Err(e) => return Some(Err(e)),
            }
        }
        _ => return None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{compile, Bindings, Context};

    struct NoBindings;

    impl Bindings for NoBindings {
        fn call(&self, _: usize, _: &[Value]) -> R<Value> {
            unreachable!()
        }

        fn host_call(&self, _: u64, _: &str, _: &[Value]) -> Option<R<Value>> {
            None
        }
    }

    /// The script's result as a string (String.valueOf), or its failure's
    /// cause: kind and reason
    fn run(source: &str) -> String {
        let ctx = Context { return_type: Some(Ty::Def), globals: Vec::new(), bindings: Vec::new(), classes: Vec::new(), compile_time: Vec::new() };
        let script = compile(source, &ctx).unwrap_or_else(|e| panic!("{source}: {e:?}"));
        match script.execute(&[], &NoBindings) {
            Ok(v) => v.to_java_string(),
            Err(e) => format!("{}: {}", e.cause.kind, e.cause.reason.clone().unwrap_or_default()),
        }
    }

    #[test]
    fn elements_run_through_every_stage_one_at_a_time() {
        assert_eq!(
            run("List r = []; [1,2,3].stream().peek(x -> r.add('p' + x)).map(x -> { r.add('m' + x); return x }).forEach(x -> r.add('f' + x)); return r"),
            "[p1, m1, f1, p2, m2, f2, p3, m3, f3]"
        );
        assert_eq!(
            run("List r = []; [[1, 2], [3]].stream().flatMap(l -> { r.add('m'); return l.stream().peek(x -> r.add('i' + x)) }).peek(x -> r.add('o' + x)).forEach(x -> r.add('f' + x)); return r"),
            "[m, i1, o1, f1, i2, o2, f2, m, i3, o3, f3]"
        );
        assert_eq!(run("return [1,2,3,4].stream().filter(x -> x % 2 == 0).map(x -> x * 10).collect(Collectors.toList())"), "[20, 40]");
    }

    #[test]
    fn short_circuits_and_sorts_hold_and_known_sizes_run_nothing() {
        assert_eq!(run("List r = []; def l = [1,2,3,4,5].stream().peek(x -> r.add(x)).limit(2).collect(Collectors.toList()); return [l, r]"), "[[1, 2], [1, 2]]");
        assert_eq!(run("List r = []; def f = [3,1,2].stream().peek(x -> r.add('a' + x)).sorted().peek(x -> r.add('b' + x)).findFirst(); return [r, f]"), "[[a3, a1, a2, b1], Optional[1]]");
        assert_eq!(run("List r = []; long c = [1,2,3,4].stream().peek(x -> r.add(x)).skip(1).limit(2).count(); return [c, r]"), "[2, []]");
        assert_eq!(run("List r = []; long c = [1,2,3].stream().peek(x -> r.add(x)).filter(x -> x > 1).count(); return [c, r]"), "[2, [1, 2, 3]]");
        assert_eq!(run("List r = []; boolean b = [1,2,3].stream().peek(x -> r.add(x)).anyMatch(x -> x == 2); return [b, r]"), "[true, [1, 2]]");
        assert_eq!(run("return [2, 1L].stream().sorted().count()"), "2");
        assert!(run("return [2, 1L].stream().sorted().collect(Collectors.toList())").starts_with("class_cast_exception"));
    }

    #[test]
    fn a_stream_is_used_once_and_its_list_fails_fast() {
        assert_eq!(run("def s = [1].stream(); s.count(); return s.count()"), "illegal_state_exception: stream has already been operated upon or closed");
        assert_eq!(run("List l = [1,2,3]; l.stream().forEach(x -> l.add(x)); return l"), "concurrent_modification_exception: ");
        assert_eq!(run("List l = [1,2]; def s = l.stream(); l.add(3); return s.collect(Collectors.toList())"), "[1, 2, 3]");
    }

    #[test]
    fn primitive_streams_sum_average_and_summarize() {
        assert_eq!(run("return [IntStream.range(0, 5).sum(), IntStream.rangeClosed(1, 5).sum(), IntStream.of(new int[] {2147483647, 1}).sum()]"), "[10, 15, -2147483648]");
        assert_eq!(run("return IntStream.range(0, 5).summaryStatistics()"), "IntSummaryStatistics{count=5, sum=10, min=0, average=2.000000, max=4}");
        assert_eq!(run("return DoubleStream.empty().summaryStatistics()"), "DoubleSummaryStatistics{count=0, sum=0.000000, min=Infinity, average=0.000000, max=-Infinity}");
        assert_eq!(run("return [1.123456789].stream().mapToDouble(x -> x).summaryStatistics()"), "DoubleSummaryStatistics{count=1, sum=1.123457, min=1.123457, average=1.123457, max=1.123457}");
        assert_eq!(run("return [IntStream.range(0, 4).average(), IntStream.empty().max(), [-0.0, 0.0].stream().mapToDouble(x -> x).max()]"), "[OptionalDouble[1.5], OptionalInt.empty, OptionalDouble[0.0]]");
    }

    #[test]
    fn double_sums_are_compensated() {
        assert_eq!(
            run("return [[0.1, 0.2, 0.3].stream().mapToDouble(x -> x).sum(), [1e100, 1.0, -1e100].stream().mapToDouble(x -> x).sum(), [0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1, 0.1].stream().mapToDouble(x -> x).sum(), [Double.POSITIVE_INFINITY, 1.0].stream().mapToDouble(x -> x).sum(), [Double.POSITIVE_INFINITY, Double.NEGATIVE_INFINITY].stream().mapToDouble(x -> x).sum()]"),
            "[0.6, 0.0, 1.0, Infinity, NaN]"
        );
        assert_eq!(run("return [0.1, 0.2, 0.3].stream().mapToDouble(x -> x).average()"), "OptionalDouble[0.19999999999999998]");
    }

    #[test]
    fn collectors_group_partition_and_map() {
        assert_eq!(run("return ['aa','b','cc','d','eee'].stream().collect(Collectors.groupingBy(x -> x.length()))"), "{1=[b, d], 2=[aa, cc], 3=[eee]}");
        assert_eq!(run("return ['b','a','b'].stream().collect(Collectors.groupingBy(x -> x, () -> new LinkedHashMap(), Collectors.counting()))"), "{b=2, a=1}");
        assert_eq!(run("return [1,2,3,4].stream().collect(Collectors.partitioningBy(x -> x > 2))"), "{false=[1, 2], true=[3, 4]}");
        assert_eq!(run("return ['a','a'].stream().collect(Collectors.toMap(x -> x, x -> 1))"), "illegal_state_exception: Duplicate key a (attempted merging values 1 and 1)");
        assert_eq!(run("return ['a','a','b'].stream().collect(Collectors.toMap(x -> x, x -> 1, (a, b) -> a + b))"), "{a=2, b=1}");
        assert_eq!(run("return [['a', 'b'].stream().collect(Collectors.joining('-', '<', '>')), [1, 2].stream().collect(Collectors.averagingInt(x -> x))]"), "[<a-b>, 1.5]");
        assert_eq!(run("return [1].stream().collect(Collectors.groupingBy(x -> null))"), "null_pointer_exception: element cannot be mapped to a null key");
    }

    #[test]
    fn iterators_and_spliterators_pull_lazily() {
        assert_eq!(run("List r = []; def it = [1, 2, 3].stream().peek(x -> r.add(x)).filter(x -> x > 1).iterator(); boolean h = it.hasNext(); r.add('h'); def a = it.next(); return [h, a, r]"), "[true, 2, [1, 2, h]]");
        assert_eq!(run("def it = IntStream.range(0, 3).iterator(); return [it.nextInt(), it.next(), it.hasNext(), it.nextInt(), it.hasNext()]"), "[0, 1, true, 2, false]");
        assert_eq!(run("def sp = IntStream.range(0, 10).spliterator(); def a = sp.trySplit(); List r = []; a.forEachRemaining(x -> r.add(x)); return [r, sp.estimateSize(), sp.characteristics()]"), "[[0, 1, 2, 3, 4], 5, 17749]");
        assert_eq!(run("return [[1].stream().filter(x -> true).spliterator().characteristics(), [1].stream().sorted().spliterator().characteristics(), IntStream.of(new int[] {1, 2}).spliterator().characteristics()]"), "[16, 16468, 17488]");
        assert_eq!(run("def it = [1].stream().iterator(); it.next(); return it.next()"), "no_such_element_exception: ");
    }

    #[test]
    fn optionals_hold_one_value_or_none() {
        assert_eq!(run("def o = [4].stream().findFirst(); return [o.isPresent(), o.get(), o.orElse(1), o.map(x -> x * 2), o.filter(x -> x > 9), o.orElseGet(() -> 7)]"), "[true, 4, 4, Optional[8], Optional.empty, 4]");
        assert_eq!(run("return [].stream().findFirst().get()"), "no_such_element_exception: No value present");
        assert_eq!(run("return [Optional.of(1) == Optional.of(1), Optional.empty().hashCode(), OptionalInt.of(3).hashCode()]"), "[true, 0, 3]");
        assert_eq!(run("return [null, 1].stream().findFirst()"), "null_pointer_exception: ");
    }

    #[test]
    fn fixed_six_decimals_round_half_up_from_the_shortest_form() {
        assert_eq!(fixed6(2.0), "2.000000");
        assert_eq!(fixed6(0.0000015), "0.000002");
        assert_eq!(fixed6(0.0000005), "0.000001");
        assert_eq!(fixed6(1.123456789), "1.123457");
        assert_eq!(fixed6(-0.0), "-0.000000");
        assert_eq!(fixed6(1e20), "100000000000000000000.000000");
        assert_eq!(fixed6(f64::NEG_INFINITY), "-Infinity");
    }
}
