// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/support/single/shard/TransportSingleShardAction.java (the
//     shard action's name: the action's with [s])
//   action/support/single/shard/SingleShardRequest.java (StreamInput
//     constructor, writeTo)
//   action/get/TransportGetAction.java, TransportMultiGetAction.java,
//     TransportShardMultiGetAction.java (the action names)
//   action/get/GetRequest.java, MultiGetRequest.java (Item),
//     MultiGetShardRequest.java (StreamInput constructors, writeTo)
//   action/get/GetResponse.java, MultiGetShardResponse.java,
//     MultiGetResponse.java (Failure) (StreamInput constructors, writeTo)
//   index/get/GetResult.java (StreamInput constructor, writeTo)
//   index/shard/ShardId.java, index/Index.java (writeTo)
//   index/VersionType.java (the byte values)
//   cluster/routing/SplitShardCountSummary.java (a vint)
//
// The shard-level gets a node of the cluster sends to the node holding
// the shard: a get by id, and the items of a multi get that one shard
// holds.

use es_codec::stream::{StreamError, StreamIn, StreamOut};

use crate::exception::WireException;
use crate::search::{read_parent_task, write_parent_task, DocumentField, FetchSource, ParentTask, WireError};
use crate::version::TransportVersion;

type Result<T> = std::result::Result<T, WireError>;

/// TransportGetAction.TYPE with TransportSingleShardAction's [s]
pub const GET_SHARD_ACTION_NAME: &str = "indices:data/read/get[s]";
/// TransportShardMultiGetAction.TYPE with TransportSingleShardAction's [s]
pub const MULTI_GET_SHARD_ACTION_NAME: &str = "indices:data/read/mget[shard][s]";

fn get_split_version() -> TransportVersion {
    TransportVersion::from_name("get_split_shard_count_summary")
}

fn multi_get_split_version() -> TransportVersion {
    TransportVersion::from_name("multi_get_split_shard_count_summary")
}

/// A shard (ShardId): its index's name and UUID, and its number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardId {
    pub index: String,
    pub index_uuid: String,
    pub shard: i32,
}

impl ShardId {
    pub fn read(input: &mut StreamIn<'_>) -> Result<ShardId> {
        Ok(ShardId { index: input.read_string()?, index_uuid: input.read_string()?, shard: input.read_vint()? })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.index);
        out.write_string(&self.index_uuid);
        out.write_vint(self.shard);
    }
}

/// What every SingleShardRequest starts with: the parent task, the shard
/// the coordinating node resolved, and the concrete index.
#[derive(Debug, Clone, PartialEq)]
pub struct SingleShardHeader {
    pub parent_task: ParentTask,
    pub shard_id: Option<ShardId>,
    pub index: Option<String>,
}

impl SingleShardHeader {
    pub fn read(input: &mut StreamIn<'_>) -> Result<SingleShardHeader> {
        let parent_task = read_parent_task(input)?;
        let shard_id = if input.read_bool()? { Some(ShardId::read(input)?) } else { None };
        Ok(SingleShardHeader { parent_task, shard_id, index: input.read_optional_string()? })
    }

    pub fn write(&self, out: &mut StreamOut) {
        write_parent_task(&self.parent_task, out);
        match &self.shard_id {
            Some(s) => {
                out.write_bool(true);
                s.write(out);
            }
            None => out.write_bool(false),
        }
        out.write_optional_string(self.index.as_deref());
    }
}

/// VersionType by its byte value: 0 internal, 1 external, 2 external_gte
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireVersionType {
    Internal,
    External,
    ExternalGte,
}

impl WireVersionType {
    pub(crate) fn read(input: &mut StreamIn<'_>) -> Result<WireVersionType> {
        match input.read_byte()? {
            0 => Ok(WireVersionType::Internal),
            1 => Ok(WireVersionType::External),
            2 => Ok(WireVersionType::ExternalGte),
            b => Err(StreamError(format!("No version type match [{b}]")).into()),
        }
    }

    pub(crate) fn write(self, out: &mut StreamOut) {
        out.write_byte(match self {
            WireVersionType::Internal => 0,
            WireVersionType::External => 1,
            WireVersionType::ExternalGte => 2,
        });
    }
}

fn read_optional_strings(input: &mut StreamIn<'_>) -> Result<Option<Vec<String>>> {
    Ok(if input.read_bool()? { Some(input.read_string_collection()?) } else { None })
}

fn write_optional_strings(v: Option<&[String]>, out: &mut StreamOut) {
    match v {
        Some(v) => {
            out.write_bool(true);
            out.write_string_collection(v);
        }
        None => out.write_bool(false),
    }
}

fn read_fetch_source(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<Option<FetchSource>> {
    Ok(if input.read_bool()? { Some(FetchSource::read(input, version)?) } else { None })
}

fn write_fetch_source(f: Option<&FetchSource>, out: &mut StreamOut, version: TransportVersion) {
    match f {
        Some(f) => {
            out.write_bool(true);
            f.write(out, version);
        }
        None => out.write_bool(false),
    }
}

fn end(input: &StreamIn<'_>, what: &str) -> Result<()> {
    match input.remaining() {
        0 => Ok(()),
        n => Err(StreamError(format!("the {what} has {n} bytes left after its end")).into()),
    }
}

/// GetRequest
#[derive(Debug, Clone, PartialEq)]
pub struct GetRequest {
    pub header: SingleShardHeader,
    pub id: String,
    pub routing: Option<String>,
    pub preference: Option<String>,
    pub refresh: bool,
    pub stored_fields: Option<Vec<String>>,
    pub realtime: bool,
    pub version_type: WireVersionType,
    pub version: i64,
    pub fetch_source: Option<FetchSource>,
    pub force_synthetic_source: bool,
    /// SplitShardCountSummary (absent before the version that sends it)
    pub split_shard_count_summary: Option<i32>,
}

impl GetRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<GetRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let header = SingleShardHeader::read(input)?;
        let id = input.read_string()?;
        let routing = input.read_optional_string()?;
        let preference = input.read_optional_string()?;
        let refresh = input.read_bool()?;
        let stored_fields = read_optional_strings(input)?;
        let realtime = input.read_bool()?;
        let version_type = WireVersionType::read(input)?;
        let doc_version = input.read_long()?;
        let fetch_source = read_fetch_source(input, version)?;
        let force_synthetic_source = input.read_bool()?;
        let split_shard_count_summary = match version.supports(get_split_version()) {
            true => Some(input.read_vint()?),
            false => None,
        };
        end(input, "get request")?;
        Ok(GetRequest {
            header,
            id,
            routing,
            preference,
            refresh,
            stored_fields,
            realtime,
            version_type,
            version: doc_version,
            fetch_source,
            force_synthetic_source,
            split_shard_count_summary,
        })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out);
        out.write_string(&self.id);
        out.write_optional_string(self.routing.as_deref());
        out.write_optional_string(self.preference.as_deref());
        out.write_bool(self.refresh);
        write_optional_strings(self.stored_fields.as_deref(), out);
        out.write_bool(self.realtime);
        self.version_type.write(out);
        out.write_long(self.version);
        write_fetch_source(self.fetch_source.as_ref(), out, version);
        out.write_bool(self.force_synthetic_source);
        if version.supports(get_split_version()) {
            out.write_vint(self.split_shard_count_summary.unwrap_or(0));
        }
    }
}

/// MultiGetRequest.Item
#[derive(Debug, Clone, PartialEq)]
pub struct MultiGetItem {
    pub index: String,
    pub id: String,
    pub routing: Option<String>,
    pub stored_fields: Option<Vec<String>>,
    pub version: i64,
    pub version_type: WireVersionType,
    pub fetch_source: Option<FetchSource>,
}

impl MultiGetItem {
    fn read(input: &mut StreamIn<'_>, version: TransportVersion) -> Result<MultiGetItem> {
        let index = input.read_string()?;
        let id = input.read_string()?;
        let routing = input.read_optional_string()?;
        let stored_fields = read_optional_strings(input)?;
        let doc_version = input.read_long()?;
        let version_type = WireVersionType::read(input)?;
        let fetch_source = read_fetch_source(input, version)?;
        Ok(MultiGetItem { index, id, routing, stored_fields, version: doc_version, version_type, fetch_source })
    }

    fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        out.write_string(&self.index);
        out.write_string(&self.id);
        out.write_optional_string(self.routing.as_deref());
        write_optional_strings(self.stored_fields.as_deref(), out);
        out.write_long(self.version);
        self.version_type.write(out);
        write_fetch_source(self.fetch_source.as_ref(), out, version);
    }
}

/// MultiGetShardRequest: the items of a multi get one shard holds, each
/// with its position in the multi get
#[derive(Debug, Clone, PartialEq)]
pub struct MultiGetShardRequest {
    pub header: SingleShardHeader,
    pub items: Vec<(i32, MultiGetItem)>,
    pub preference: Option<String>,
    pub refresh: bool,
    pub realtime: bool,
    pub force_synthetic_source: bool,
    pub split_shard_count_summary: Option<i32>,
}

impl MultiGetShardRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<MultiGetShardRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let header = SingleShardHeader::read(input)?;
        let n = input.read_vint()?;
        let mut items = Vec::new();
        for _ in 0..n.max(0) {
            let location = input.read_vint()?;
            items.push((location, MultiGetItem::read(input, version)?));
        }
        let preference = input.read_optional_string()?;
        let refresh = input.read_bool()?;
        let realtime = input.read_bool()?;
        let force_synthetic_source = input.read_bool()?;
        let split_shard_count_summary = match version.supports(multi_get_split_version()) {
            true => Some(input.read_vint()?),
            false => None,
        };
        end(input, "multi get shard request")?;
        Ok(MultiGetShardRequest { header, items, preference, refresh, realtime, force_synthetic_source, split_shard_count_summary })
    }

    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out);
        out.write_vint(self.items.len() as i32);
        for (location, item) in &self.items {
            out.write_vint(*location);
            item.write(out, version);
        }
        out.write_optional_string(self.preference.as_deref());
        out.write_bool(self.refresh);
        out.write_bool(self.realtime);
        out.write_bool(self.force_synthetic_source);
        if version.supports(multi_get_split_version()) {
            out.write_vint(self.split_shard_count_summary.unwrap_or(0));
        }
    }
}

/// GetResult (and GetResponse, which writes only it): a found document's
/// source (None: not fetched), its fields and its metadata fields, each
/// in its map's order.
#[derive(Debug, Clone, PartialEq)]
pub struct GetResult {
    pub index: String,
    pub id: String,
    pub seq_no: i64,
    pub primary_term: i64,
    pub version: i64,
    pub exists: bool,
    pub source: Option<Vec<u8>>,
    pub document_fields: Vec<DocumentField>,
    pub meta_fields: Vec<DocumentField>,
}

impl GetResult {
    pub fn read(input: &mut StreamIn<'_>) -> Result<GetResult> {
        let index = input.read_string()?;
        let id = input.read_string()?;
        let seq_no = input.read_zlong()?;
        let primary_term = input.read_vlong()?;
        let version = input.read_long()?;
        let exists = input.read_bool()?;
        let (mut source, mut document_fields, mut meta_fields) = (None, Vec::new(), Vec::new());
        if exists {
            let bytes = input.read_byte_array()?;
            source = (!bytes.is_empty()).then_some(bytes);
            document_fields = read_fields(input)?;
            meta_fields = read_fields(input)?;
        }
        Ok(GetResult { index, id, seq_no, primary_term, version, exists, source, document_fields, meta_fields })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.index);
        out.write_string(&self.id);
        out.write_zlong(self.seq_no);
        out.write_vlong(self.primary_term);
        out.write_long(self.version);
        out.write_bool(self.exists);
        if self.exists {
            // writeBytesReference of a null source: no bytes
            out.write_byte_array(self.source.as_deref().unwrap_or_default());
            write_fields(&self.document_fields, out);
            write_fields(&self.meta_fields, out);
        }
    }
}

fn read_fields(input: &mut StreamIn<'_>) -> Result<Vec<DocumentField>> {
    let n = input.read_vint()?;
    (0..n.max(0)).map(|_| DocumentField::read(input)).collect()
}

/// StreamOutput.writeMapValues: the count, then each field
fn write_fields(fields: &[DocumentField], out: &mut StreamOut) {
    out.write_vint(fields.len() as i32);
    for f in fields {
        f.write(out);
    }
}

/// An item of a MultiGetShardResponse: its position in the multi get, and
/// its result or its failure (MultiGetResponse.Failure)
#[derive(Debug, Clone, PartialEq)]
pub enum MultiGetShardItem {
    Found(i32, GetResult),
    Failed { location: i32, index: String, id: String, error: WireException },
}

/// MultiGetShardResponse.writeTo
pub fn write_multi_get_shard_response(items: &[MultiGetShardItem], out: &mut StreamOut) {
    out.write_vint(items.len() as i32);
    for item in items {
        match item {
            MultiGetShardItem::Found(location, result) => {
                out.write_vint(*location);
                out.write_bool(true);
                result.write(out);
                out.write_bool(false);
            }
            MultiGetShardItem::Failed { location, index, id, error } => {
                out.write_vint(*location);
                out.write_bool(false);
                out.write_bool(true);
                out.write_string(index);
                out.write_string(id);
                error.write(out);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;
    use es_codec::stream::Generic;

    fn shard_header() -> SingleShardHeader {
        SingleShardHeader {
            parent_task: Some(("n1".to_string(), 7)),
            shard_id: Some(ShardId { index: "i".to_string(), index_uuid: "u".to_string(), shard: 0 }),
            index: Some("i".to_string()),
        }
    }

    fn fetch() -> FetchSource {
        FetchSource {
            fetch_source: true,
            exclude_vectors: None,
            exclude_inference_fields: None,
            includes: vec!["a*".to_string()],
            excludes: Vec::new(),
        }
    }

    #[test]
    fn a_get_request_reads_back() {
        let v = TransportVersion::current();
        let r = GetRequest {
            header: shard_header(),
            id: "1".to_string(),
            routing: Some("r".to_string()),
            preference: None,
            refresh: false,
            stored_fields: Some(vec!["f".to_string()]),
            realtime: true,
            version_type: WireVersionType::External,
            version: 3,
            fetch_source: Some(fetch()),
            force_synthetic_source: false,
            split_shard_count_summary: Some(0),
        };
        let mut out = StreamOut::new();
        r.write(&mut out, v);
        assert_eq!(GetRequest::read(&out.into_bytes(), v).unwrap(), r);
    }

    #[test]
    fn a_multi_get_shard_request_reads_back() {
        let v = TransportVersion::current();
        let item = MultiGetItem {
            index: "i".to_string(),
            id: "2".to_string(),
            routing: None,
            stored_fields: None,
            version: -3,
            version_type: WireVersionType::Internal,
            fetch_source: None,
        };
        let r = MultiGetShardRequest {
            header: shard_header(),
            items: vec![(0, item.clone()), (2, MultiGetItem { fetch_source: Some(fetch()), ..item })],
            preference: Some("p".to_string()),
            refresh: true,
            realtime: false,
            force_synthetic_source: false,
            split_shard_count_summary: Some(0),
        };
        let mut out = StreamOut::new();
        r.write(&mut out, v);
        assert_eq!(MultiGetShardRequest::read(&out.into_bytes(), v).unwrap(), r);
    }

    #[test]
    fn get_results_read_back() {
        let found = GetResult {
            index: "i".to_string(),
            id: "1".to_string(),
            seq_no: 0,
            primary_term: 1,
            version: 1,
            exists: true,
            source: Some(br#"{"f":"x"}"#.to_vec()),
            document_fields: vec![DocumentField {
                name: "f".to_string(),
                values: vec![Generic::String("x".to_string())],
                ignored_values: Vec::new(),
            }],
            meta_fields: vec![DocumentField {
                name: "_routing".to_string(),
                values: vec![Generic::String("r".to_string())],
                ignored_values: Vec::new(),
            }],
        };
        let missing = GetResult {
            seq_no: -2,
            primary_term: 0,
            version: -1,
            exists: false,
            source: None,
            document_fields: Vec::new(),
            meta_fields: Vec::new(),
            ..found.clone()
        };
        for r in [found, missing] {
            let mut out = StreamOut::new();
            r.write(&mut out);
            let bytes = out.into_bytes();
            let mut input = StreamIn::new(&bytes);
            assert_eq!(GetResult::read(&mut input).unwrap(), r);
            assert_eq!(input.remaining(), 0);
        }
    }

    #[test]
    fn a_multi_get_shard_response_marks_each_item() {
        let error = WireException::illegal_argument("bad");
        let mut out = StreamOut::new();
        write_multi_get_shard_response(
            &[MultiGetShardItem::Failed { location: 1, index: "i".to_string(), id: "x".to_string(), error }],
            &mut out,
        );
        let bytes = out.into_bytes();
        // one item at 1: no response, a failure of index i and id x
        assert_eq!(&bytes[..8], &[1, 1, 0, 1, 1, b'i', 1, b'x']);
    }
}
