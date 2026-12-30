// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/segments/IndicesSegmentsAction.java (NAME)
//   action/admin/indices/segments/IndicesSegmentsRequest.java (StreamInput
//     constructor, writeTo)
//   action/admin/indices/segments/ShardSegments.java (StreamInput
//     constructor, writeTo)
//   index/engine/Segment.java (StreamInput constructor, writeTo,
//     readSegmentSort, writeSegmentSort)
//
// The indices segments action's node level forms: the request, and each
// shard copy's segments a node answers with.

use es_codec::stream::{Generic, StreamError, StreamIn, StreamOut};

use core_codec_lucene::index_sort::{NumericMissing, NumericSelector, NumericType, PlainKind, SetSelector, SortField, StringMissing};

use crate::broadcast_by_node::BroadcastRequest;
use crate::routing_table::{Index, ShardRouting};
use crate::search::WireError;
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// IndicesSegmentsAction.NAME
pub const INDICES_SEGMENTS_ACTION_NAME: &str = "indices:monitor/segments";

fn auto_calibration() -> TransportVersion {
    TransportVersion::from_name("segment_auto_calibration")
}

/// IndicesSegmentsRequest: the broadcast request, then whether the
/// vector formats and (since segment_auto_calibration) the auto
/// calibration are asked for
#[derive(Debug, Clone, PartialEq)]
pub struct IndicesSegmentsRequest {
    pub broadcast: BroadcastRequest,
    pub include_vector_formats_info: bool,
    pub include_auto_calibration: bool,
}

impl IndicesSegmentsRequest {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<IndicesSegmentsRequest> {
        let broadcast = BroadcastRequest::read(input, version)?;
        let include_vector_formats_info = input.read_bool()?;
        let include_auto_calibration = version.supports(auto_calibration()) && input.read_bool()?;
        Ok(IndicesSegmentsRequest { broadcast, include_vector_formats_info, include_auto_calibration })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.broadcast.write(out, version);
        out.write_bool(self.include_vector_formats_info);
        if version.supports(auto_calibration()) {
            out.write_bool(self.include_auto_calibration);
        }
    }
}

/// Segment as the wire carries it
#[derive(Debug, Clone, PartialEq)]
pub struct WireSegment {
    pub name: String,
    pub committed: bool,
    pub search: bool,
    pub doc_count: i32,
    pub del_doc_count: i32,
    pub size_in_bytes: i64,
    /// the Lucene version's toString (absent when unknown)
    pub version: Option<String>,
    pub compound: Option<bool>,
    pub merge_id: Option<String>,
    /// the index sort (empty: none)
    pub sort: Vec<SortField>,
    /// the attributes in the order they were read (absent: none written)
    pub attributes: Option<Vec<(String, String)>>,
}

impl WireSegment {
    /// Segment.getGeneration: the name's number, in base 36
    pub fn generation(&self) -> Result<i64> {
        self.name
            .get(1..)
            .and_then(|n| i64::from_str_radix(n, 36).ok())
            .ok_or_else(|| StreamError(format!("the segment name [{}] has no generation", self.name)).into())
    }
}

// Segment's sort field types
const SORT_STRING_SET: u8 = 0;
const SORT_INT: u8 = 1;
const SORT_FLOAT: u8 = 2;
const SORT_DOUBLE: u8 = 3;
const SORT_LONG: u8 = 4;
const SORT_STRING_SINGLE: u8 = 5;

fn string_missing(first: Option<bool>) -> Option<StringMissing> {
    first.map(|f| if f { StringMissing::First } else { StringMissing::Last })
}

/// Segment.readSegmentSort
fn read_sort(input: &mut StreamIn<'_>) -> Result<Vec<SortField>> {
    let n = input.read_vint()?;
    let mut fields = Vec::with_capacity(n.clamp(0, 64) as usize);
    for _ in 0..n {
        let field = input.read_string()?;
        let kind = input.read_byte()?;
        fields.push(match kind {
            SORT_STRING_SET => {
                let missing = string_missing(input.read_optional_bool()?);
                let max = input.read_bool()?;
                let reverse = input.read_bool()?;
                SortField::SortedSet { field, reverse, selector: if max { SetSelector::Max } else { SetSelector::Min }, missing }
            }
            SORT_STRING_SINGLE => {
                let missing = string_missing(input.read_optional_bool()?);
                let reverse = input.read_bool()?;
                SortField::Plain { field, kind: PlainKind::String(missing), reverse }
            }
            SORT_INT | SORT_FLOAT | SORT_DOUBLE | SORT_LONG => {
                let missing = match input.read_generic()? {
                    Generic::Null => None,
                    Generic::Int(v) => Some(NumericMissing::Int(v)),
                    Generic::Long(v) => Some(NumericMissing::Long(v)),
                    Generic::Float(v) => Some(NumericMissing::Float(v)),
                    Generic::Double(v) => Some(NumericMissing::Double(v)),
                    other => return Err(StreamError(format!("a sort missing value [{other:?}] of field [{field}]")).into()),
                };
                let max = input.read_bool()?;
                let reverse = input.read_bool()?;
                let numeric_type = match kind {
                    SORT_INT => NumericType::Int,
                    SORT_FLOAT => NumericType::Float,
                    SORT_DOUBLE => NumericType::Double,
                    _ => NumericType::Long,
                };
                let selector = if max { NumericSelector::Max } else { NumericSelector::Min };
                SortField::SortedNumeric { field, numeric_type, reverse, selector, missing }
            }
            other => return Err(StreamError(format!("invalid index sort type:[{other}] for numeric field:[{field}]")).into()),
        });
    }
    Ok(fields)
}

/// Segment.writeSegmentSort
fn write_sort(out: &mut StreamOut, sort: &[SortField]) -> Result<()> {
    out.write_vint(sort.len() as i32);
    let first = |m: &Option<StringMissing>| m.map(|m| m == StringMissing::First);
    for f in sort {
        out.write_string(f.field());
        match f {
            SortField::SortedSet { reverse, selector, missing, .. } => {
                out.write_byte(SORT_STRING_SET);
                out.write_optional_bool(first(missing));
                out.write_bool(*selector == SetSelector::Max);
                out.write_bool(*reverse);
            }
            SortField::SortedNumeric { numeric_type, reverse, selector, missing, .. } => {
                out.write_byte(match numeric_type {
                    NumericType::Int => SORT_INT,
                    NumericType::Float => SORT_FLOAT,
                    NumericType::Double => SORT_DOUBLE,
                    NumericType::Long => SORT_LONG,
                });
                out.write_generic(&match missing {
                    None => Generic::Null,
                    Some(NumericMissing::Int(v)) => Generic::Int(*v),
                    Some(NumericMissing::Long(v)) => Generic::Long(*v),
                    Some(NumericMissing::Float(v)) => Generic::Float(*v),
                    Some(NumericMissing::Double(v)) => Generic::Double(*v),
                });
                out.write_bool(*selector == NumericSelector::Max);
                out.write_bool(*reverse);
            }
            SortField::Plain { kind: PlainKind::String(missing), reverse, .. } => {
                out.write_byte(SORT_STRING_SINGLE);
                out.write_optional_bool(first(missing));
                out.write_bool(*reverse);
            }
            _ => return Err(StreamError(format!("invalid index sort field:{}", f.field())).into()),
        }
    }
    Ok(())
}

impl WireSegment {
    /// Segment(StreamInput)
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<WireSegment> {
        let name = input.read_string()?;
        let committed = input.read_bool()?;
        let search = input.read_bool()?;
        let doc_count = input.read_int()?;
        let del_doc_count = input.read_int()?;
        let size_in_bytes = input.read_long()?;
        let lucene_version = input.read_optional_string()?;
        let compound = input.read_optional_bool()?;
        let merge_id = input.read_optional_string()?;
        if input.read_bool()? {
            return Err(StreamError(format!("the RAM tree of segment [{name}] is not supported yet")).into());
        }
        let sort = read_sort(input)?;
        let attributes = if input.read_bool()? {
            let n = input.read_count()?;
            let mut map = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                let k = input.read_string()?;
                map.push((k, input.read_string()?));
            }
            Some(map)
        } else {
            None
        };
        if version.supports(auto_calibration()) {
            for map in ["parameters", "vector counts", "sizes"] {
                if input.read_bool()? {
                    return Err(StreamError(format!("the auto calibration {map} of segment [{name}] are not supported yet")).into());
                }
            }
        }
        let segment = WireSegment {
            name,
            committed,
            search,
            doc_count,
            del_doc_count,
            size_in_bytes,
            version: lucene_version,
            compound,
            merge_id,
            sort,
            attributes,
        };
        segment.generation()?;
        Ok(segment)
    }

    /// Segment.writeTo (no RAM tree, no auto calibration)
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        out.write_string(&self.name);
        out.write_bool(self.committed);
        out.write_bool(self.search);
        out.write_int(self.doc_count);
        out.write_int(self.del_doc_count);
        out.write_long(self.size_in_bytes);
        out.write_optional_string(self.version.as_deref());
        out.write_optional_bool(self.compound);
        out.write_optional_string(self.merge_id.as_deref());
        out.write_bool(false);
        write_sort(out, &self.sort)?;
        match &self.attributes {
            Some(map) => {
                out.write_bool(true);
                out.write_vint(map.len() as i32);
                for (k, v) in map {
                    out.write_string(k);
                    out.write_string(v);
                }
            }
            None => out.write_bool(false),
        }
        if version.supports(auto_calibration()) {
            for _ in 0..3 {
                out.write_bool(false);
            }
        }
        Ok(())
    }
}

/// ShardSegments: the copy's ShardRouting (its shard id, then the
/// routing) and its segments
#[derive(Debug, Clone, PartialEq)]
pub struct ShardSegments {
    pub index: Index,
    pub shard: i32,
    pub routing: ShardRouting,
    pub segments: Vec<WireSegment>,
}

impl ShardSegments {
    pub fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<ShardSegments> {
        let index = Index::read(input)?;
        let shard = input.read_vint()?;
        let routing = ShardRouting::read(input, version)?;
        let n = input.read_count()?;
        let mut segments = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            segments.push(WireSegment::read(input, version)?);
        }
        Ok(ShardSegments { index, shard, routing, segments })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) -> Result<()> {
        self.index.write(out);
        out.write_vint(self.shard);
        self.routing.write(out, version)?;
        out.write_vint(self.segments.len() as i32);
        for s in &self.segments {
            s.write(out, version)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn shard_segments_read_back() {
        let version = TransportVersion::current();
        let segments = ShardSegments {
            index: Index { name: "i".to_string(), uuid: "u".to_string() },
            shard: 0,
            routing: ShardRouting {
                current_node_id: Some("n".to_string()),
                relocating_node_id: None,
                primary: false,
                state: crate::routing_table::ShardState::Started,
                recovery_source: None,
                recovery_priority: None,
                unassigned_info: None,
                failed_relocations: 0,
                allocation_id: Some(("a".to_string(), None)),
                expected_shard_size: -1,
                role: crate::routing_table::Role::Default,
            },
            segments: vec![WireSegment {
                name: "_a".to_string(),
                committed: true,
                search: true,
                doc_count: 3,
                del_doc_count: 1,
                size_in_bytes: 1234,
                version: Some("10.3.2".to_string()),
                compound: Some(true),
                merge_id: None,
                sort: vec![
                    SortField::SortedNumeric {
                        field: "@timestamp".to_string(),
                        numeric_type: NumericType::Long,
                        reverse: true,
                        selector: NumericSelector::Max,
                        missing: Some(NumericMissing::Long(i64::MIN)),
                    },
                    SortField::SortedSet {
                        field: "host".to_string(),
                        reverse: false,
                        selector: SetSelector::Min,
                        missing: Some(StringMissing::Last),
                    },
                ],
                attributes: Some(vec![("Lucene90StoredFieldsFormat.mode".to_string(), "BEST_SPEED".to_string())]),
            }],
        };
        let mut out = StreamOut::new();
        segments.write(&mut out, version).unwrap();
        let bytes = out.into_bytes();
        let read = ShardSegments::read(&mut StreamIn::new(&bytes), version).unwrap();
        assert_eq!(read, segments);
        assert_eq!(read.segments[0].generation().unwrap(), 10);
    }
}
