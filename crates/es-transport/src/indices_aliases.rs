// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/alias/TransportIndicesAliasesAction.java (NAME)
//   action/admin/indices/alias/IndicesAliasesRequest.java (StreamInput
//     constructors and writeTo of the request and its AliasActions,
//     AliasActions.Type)
//   action/admin/indices/alias/IndicesAliasesResponse.java (writeTo of
//     the response and its AliasActionResult)
//
// The alias actions a node forwards to the elected master, and the
// response with each action's result.

use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::exception::WireException;
use crate::master_node::{write_acknowledged, MasterNodeHeader};
use crate::template_metadata::{read_time_value, write_time_value};

/// TransportIndicesAliasesAction.NAME
pub const ACTION_NAME: &str = "indices:admin/aliases";

/// AliasActions on the wire. `kind` is AliasActions.Type's value:
/// 0 ADD, 1 REMOVE, 2 REMOVE_INDEX.
#[derive(Debug, Clone, PartialEq)]
pub struct AliasAction {
    pub kind: u8,
    pub indices: Vec<String>,
    pub aliases: Vec<String>,
    pub filter: Option<String>,
    pub routing: Option<String>,
    pub search_routing: Option<String>,
    pub index_routing: Option<String>,
    pub write_index: Option<bool>,
    pub is_hidden: Option<bool>,
    pub original_aliases: Vec<String>,
    pub must_exist: Option<bool>,
}

impl AliasAction {
    pub fn read(input: &mut StreamIn<'_>) -> Result<AliasAction> {
        let kind = input.read_byte()?;
        if kind > 2 {
            // AliasActions.Type.fromValue
            return Err(StreamError(format!("No type for action [{kind}]")));
        }
        Ok(AliasAction {
            kind,
            indices: input.read_string_collection()?,
            aliases: input.read_string_collection()?,
            filter: input.read_optional_string()?,
            routing: input.read_optional_string()?,
            search_routing: input.read_optional_string()?,
            index_routing: input.read_optional_string()?,
            write_index: input.read_optional_bool()?,
            is_hidden: input.read_optional_bool()?,
            original_aliases: input.read_string_collection()?,
            must_exist: input.read_optional_bool()?,
        })
    }

    pub fn write(&self, out: &mut StreamOut) {
        out.write_byte(self.kind);
        out.write_string_collection(&self.indices);
        out.write_string_collection(&self.aliases);
        out.write_optional_string(self.filter.as_deref());
        out.write_optional_string(self.routing.as_deref());
        out.write_optional_string(self.search_routing.as_deref());
        out.write_optional_string(self.index_routing.as_deref());
        out.write_optional_bool(self.write_index);
        out.write_optional_bool(self.is_hidden);
        out.write_string_collection(&self.original_aliases);
        out.write_optional_bool(self.must_exist);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndicesAliasesRequest {
    pub header: MasterNodeHeader,
    pub ack_timeout: TimeValue,
    pub actions: Vec<AliasAction>,
    pub origin: Option<String>,
}

impl IndicesAliasesRequest {
    pub fn read(body: &[u8]) -> Result<IndicesAliasesRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let header = MasterNodeHeader::read(input)?;
        let ack_timeout = read_time_value(input)?;
        let n = input.read_count()?;
        let mut actions = Vec::with_capacity(n);
        for _ in 0..n {
            actions.push(AliasAction::read(input)?);
        }
        let origin = input.read_optional_string()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the aliases request has {} bytes left after its end", input.remaining())));
        }
        Ok(IndicesAliasesRequest { header, ack_timeout, actions, origin })
    }

    pub fn write(&self, out: &mut StreamOut) {
        self.header.write(out);
        write_time_value(&self.ack_timeout, out);
        out.write_vint(self.actions.len() as i32);
        for action in &self.actions {
            action.write(out);
        }
        out.write_optional_string(self.origin.as_deref());
    }
}

/// AliasActionResult: the indices the action resolved to, the action, its
/// error
pub struct ActionResult<'a> {
    pub indices: Vec<String>,
    pub action: &'a AliasAction,
    pub error: Option<WireException>,
}

/// IndicesAliasesResponse.writeTo
pub fn write_response(out: &mut StreamOut, acknowledged: bool, results: &[ActionResult<'_>]) {
    write_acknowledged(out, acknowledged, None);
    out.write_bool(results.iter().any(|r| r.error.is_some()));
    out.write_vint(results.len() as i32);
    for r in results {
        out.write_string_collection(&r.indices);
        r.action.write(out);
        match &r.error {
            Some(e) => e.write(out),
            None => out.write_bool(false),
        }
    }
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn an_aliases_request_reads_back() {
        let request = IndicesAliasesRequest {
            header: MasterNodeHeader { master_node_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 }, master_term: 0 },
            ack_timeout: TimeValue { duration: 30, nanos_per_unit: 1_000_000_000 },
            actions: vec![
                AliasAction {
                    kind: 0,
                    indices: vec!["i".into()],
                    aliases: vec!["a".into()],
                    filter: Some(r#"{"term":{"f":"x"}}"#.into()),
                    routing: Some("r".into()),
                    search_routing: None,
                    index_routing: Some("ir".into()),
                    write_index: Some(true),
                    is_hidden: None,
                    original_aliases: vec!["a".into()],
                    must_exist: None,
                },
                AliasAction {
                    kind: 1,
                    indices: vec!["i*".into()],
                    aliases: vec!["b*".into()],
                    filter: None,
                    routing: None,
                    search_routing: None,
                    index_routing: None,
                    write_index: None,
                    is_hidden: None,
                    original_aliases: vec!["b*".into()],
                    must_exist: Some(false),
                },
            ],
            origin: None,
        };
        let mut out = StreamOut::new();
        request.write(&mut out);
        let bytes = out.into_bytes();
        assert_eq!(IndicesAliasesRequest::read(&bytes).unwrap(), request);
        let mut bad = bytes.clone();
        // the first action's type byte follows the header, the ack timeout
        // and the action count
        let at = bytes.len() - {
            let mut tail = StreamOut::new();
            for a in &request.actions {
                a.write(&mut tail);
            }
            tail.write_optional_string(None);
            tail.into_bytes().len()
        };
        bad[at] = 3;
        assert!(IndicesAliasesRequest::read(&bad).is_err());
    }
}
