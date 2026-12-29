// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/mapping/put/TransportPutMappingAction.java (TYPE)
//   action/admin/indices/mapping/put/PutMappingRequest.java (StreamInput
//     constructor, writeTo, MAPPINGS_AS_BYTESREFERENCE)
//   index/Index.java (StreamInput constructor, writeTo)
// and libs/x-content/src/main/java/org/elasticsearch/xcontent/
//   XContentType.java (the ordinals)
//
// The put mapping request a node forwards to the elected master; the
// response is an AcknowledgedResponse.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::master_node::MasterNodeHeader;
use crate::search::IndicesOptions;
use crate::template_metadata::{read_time_value, write_time_value};
use crate::version::TransportVersion;

/// TransportPutMappingAction.TYPE
pub const ACTION_NAME: &str = "indices:admin/mapping/put";

/// XContentType's values, in ordinal order
pub const XCONTENT_TYPES: [&str; 8] = ["JSON", "SMILE", "YAML", "CBOR", "VND_JSON", "VND_SMILE", "VND_YAML", "VND_CBOR"];

/// PutMappingRequest.MAPPINGS_AS_BYTESREFERENCE
fn mappings_as_bytes(version: TransportVersion) -> bool {
    version.supports(TransportVersion::from_name("mappings_as_bytesreference"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct PutMappingRequest {
    pub header: MasterNodeHeader,
    pub ack_timeout: TimeValue,
    pub indices: Vec<String>,
    pub indices_options: IndicesOptions,
    /// the mapping source, in the XContentType of `xcontent_type`
    pub source: Vec<u8>,
    /// the ordinal in XCONTENT_TYPES
    pub xcontent_type: usize,
    /// the concrete index (name, uuid) a node's own services name
    pub concrete_index: Option<(String, String)>,
    pub origin: Option<String>,
    pub write_index_only: bool,
}

impl PutMappingRequest {
    pub fn read(body: &[u8], version: TransportVersion) -> Result<PutMappingRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let header = MasterNodeHeader::read(input)?;
        let ack_timeout = read_time_value(input)?;
        let indices = input.read_string_collection()?;
        let indices_options = IndicesOptions::read(input, version).map_err(|e| StreamError(e.to_string()))?;
        let (source, xcontent_type) = if mappings_as_bytes(version) {
            let source = input.read_byte_array()?;
            (source, input.read_enum(XCONTENT_TYPES.len())?)
        } else {
            (input.read_string()?.into_bytes(), 0)
        };
        let concrete_index = if input.read_bool()? { Some((input.read_string()?, input.read_string()?)) } else { None };
        let origin = input.read_optional_string()?;
        let write_index_only = input.read_bool()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the put mapping request has {} bytes left after its end", input.remaining())));
        }
        Ok(PutMappingRequest {
            header,
            ack_timeout,
            indices,
            indices_options,
            source,
            xcontent_type,
            concrete_index,
            origin,
            write_index_only,
        })
    }

    /// writeTo, for a JSON source
    pub fn write(&self, out: &mut StreamOut, version: TransportVersion) {
        self.header.write(out);
        write_time_value(&self.ack_timeout, out);
        out.write_string_collection(&self.indices);
        self.indices_options.write(out, version);
        if mappings_as_bytes(version) {
            out.write_byte_array(&self.source);
            out.write_vint(self.xcontent_type as i32);
        } else {
            out.write_string(&String::from_utf8_lossy(&self.source));
        }
        match &self.concrete_index {
            Some((name, uuid)) => {
                out.write_bool(true);
                out.write_string(name);
                out.write_string(uuid);
            }
            None => out.write_bool(false),
        }
        out.write_optional_string(self.origin.as_deref());
        out.write_bool(self.write_index_only);
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn a_put_mapping_request_reads_back() {
        let request = PutMappingRequest {
            header: MasterNodeHeader { master_node_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }, master_term: 0 },
            ack_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 },
            indices: vec!["a".into()],
            indices_options: IndicesOptions {
                ignore_unavailable: false,
                allow_no_indices: true,
                match_open: true,
                match_closed: true,
                include_hidden: false,
                allow_alias_to_multiple_indices: true,
                allow_closed_indices: true,
                allow_selectors: false,
                include_failure_indices: false,
                ignore_throttled: false,
                ignore_aliases: false,
                resolve_views: false,
                resolve_datasets: false,
                resolve_cross_project: false,
            },
            source: br#"{"properties":{"f":{"type":"keyword"}}}"#.to_vec(),
            xcontent_type: 0,
            concrete_index: None,
            origin: None,
            write_index_only: true,
        };
        let version = TransportVersion::current();
        let mut out = StreamOut::new();
        request.write(&mut out, version);
        let bytes = out.into_bytes();
        assert_eq!(PutMappingRequest::read(&bytes, version).unwrap(), request);
    }
}
