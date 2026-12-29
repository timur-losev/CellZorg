// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources (server/src/main/java/org/elasticsearch/):
//   action/admin/indices/create/TransportCreateIndexAction.java (TYPE)
//   action/admin/indices/create/CreateIndexRequest.java (StreamInput
//     constructor, writeTo)
//   action/admin/indices/create/CreateIndexResponse.java (writeTo)
//   action/admin/indices/alias/Alias.java (StreamInput constructor,
//     writeTo)
//   action/support/ActiveShardCount.java (readFrom)
//   common/settings/Settings.java (readSettingsFromStream)
//
// The index creation a node of the cluster forwards to the elected
// master, and the master's answer.

use std::collections::BTreeMap;

use es_codec::index_metadata::SettingValue;
use es_codec::stream::{Result, StreamError, StreamIn, StreamOut};
use es_index::rollover::TimeValue;

use crate::index_metadata::{read_settings, write_settings};
use crate::master_node::{write_acknowledged, MasterNodeHeader};
use crate::template_metadata::{read_time_value, write_time_value};

/// TransportCreateIndexAction.TYPE
pub const ACTION_NAME: &str = "indices:admin/create";

/// Alias, as a create index request carries it: the filter as JSON
#[derive(Debug, Clone, PartialEq)]
pub struct Alias {
    pub name: String,
    pub filter: Option<String>,
    pub index_routing: Option<String>,
    pub search_routing: Option<String>,
    pub write_index: Option<bool>,
    pub is_hidden: Option<bool>,
}

fn read_optional_bool(input: &mut StreamIn<'_>) -> Result<Option<bool>> {
    // StreamInput.readOptionalBoolean: 0 false, 1 true, 2 null
    match input.read_byte()? {
        0 => Ok(Some(false)),
        1 => Ok(Some(true)),
        2 => Ok(None),
        b => Err(StreamError(format!("unexpected byte [{b:#04x}] for an optional boolean"))),
    }
}

fn write_optional_bool(out: &mut StreamOut, v: Option<bool>) {
    out.write_byte(match v {
        Some(false) => 0,
        Some(true) => 1,
        None => 2,
    });
}

impl Alias {
    /// new Alias(StreamInput)
    pub fn read(input: &mut StreamIn<'_>) -> Result<Alias> {
        Ok(Alias {
            name: input.read_string()?,
            filter: input.read_optional_string()?,
            index_routing: input.read_optional_string()?,
            search_routing: input.read_optional_string()?,
            write_index: read_optional_bool(input)?,
            is_hidden: read_optional_bool(input)?,
        })
    }

    /// Alias.writeTo
    pub fn write(&self, out: &mut StreamOut) {
        out.write_string(&self.name);
        out.write_optional_string(self.filter.as_deref());
        out.write_optional_string(self.index_routing.as_deref());
        out.write_optional_string(self.search_routing.as_deref());
        write_optional_bool(out, self.write_index);
        write_optional_bool(out, self.is_hidden);
    }
}

/// CreateIndexRequest
#[derive(Debug, Clone, PartialEq)]
pub struct CreateIndexRequest {
    pub header: MasterNodeHeader,
    pub ack_timeout: TimeValue,
    pub cause: String,
    pub index: String,
    pub settings: BTreeMap<String, SettingValue>,
    /// the mappings' JSON: `{}`, or the mapping under `_doc`
    pub mappings: String,
    pub aliases: Vec<Alias>,
    /// ActiveShardCount's value: -2 default, -1 all, else the count
    pub wait_for_active_shards: i32,
    pub origin: String,
    pub require_data_stream: bool,
    pub initialize_failure_store: bool,
}

impl CreateIndexRequest {
    /// new CreateIndexRequest(StreamInput)
    pub fn read(body: &[u8]) -> Result<CreateIndexRequest> {
        let mut input = StreamIn::new(body);
        let input = &mut input;
        let header = MasterNodeHeader::read(input)?;
        let ack_timeout = read_time_value(input)?;
        let cause = input.read_string()?;
        let index = input.read_string()?;
        let settings = read_settings(input, &index)?;
        let mappings = input.read_string()?;
        let n = input.read_count()?;
        let mut aliases = Vec::with_capacity(n);
        for _ in 0..n {
            aliases.push(Alias::read(input)?);
        }
        let wait_for_active_shards = input.read_int()?;
        let origin = input.read_string()?;
        let require_data_stream = input.read_bool()?;
        let initialize_failure_store = input.read_bool()?;
        if input.remaining() > 0 {
            return Err(StreamError(format!("the create index request has {} bytes left after its end", input.remaining())));
        }
        Ok(CreateIndexRequest {
            header,
            ack_timeout,
            cause,
            index,
            settings,
            mappings,
            aliases,
            wait_for_active_shards,
            origin,
            require_data_stream,
            initialize_failure_store,
        })
    }

    /// CreateIndexRequest.writeTo (no parent task)
    pub fn write(&self, out: &mut StreamOut) {
        self.header.write(out);
        write_time_value(&self.ack_timeout, out);
        out.write_string(&self.cause);
        out.write_string(&self.index);
        write_settings(&self.settings, out);
        out.write_string(&self.mappings);
        out.write_vint(self.aliases.len() as i32);
        for a in &self.aliases {
            a.write(out);
        }
        out.write_int(self.wait_for_active_shards);
        out.write_string(&self.origin);
        out.write_bool(self.require_data_stream);
        out.write_bool(self.initialize_failure_store);
    }
}

/// CreateIndexResponse.writeTo
pub fn write_response(out: &mut StreamOut, acknowledged: bool, shards_acknowledged: bool, index: &str) {
    write_acknowledged(out, acknowledged, Some(shards_acknowledged));
    out.write_string(index);
}

#[cfg(test)]
mod tests {
    // Method: original.
    use super::*;

    #[test]
    fn a_create_index_request_reads_back() {
        let seconds = |d| TimeValue { duration: d, nanos_per_unit: 1_000_000_000 };
        let request = CreateIndexRequest {
            header: MasterNodeHeader { master_node_timeout: seconds(30), master_term: 0 },
            ack_timeout: seconds(30),
            cause: "api".into(),
            index: "i".into(),
            settings: BTreeMap::from([("index.number_of_shards".to_string(), SettingValue::Str("2".into()))]),
            mappings: r#"{"_doc":{"properties":{"f":{"type":"keyword"}}}}"#.into(),
            aliases: vec![Alias {
                name: "a".into(),
                filter: Some(r#"{"term":{"f":"x"}}"#.into()),
                index_routing: None,
                search_routing: Some("1".into()),
                write_index: Some(true),
                is_hidden: None,
            }],
            wait_for_active_shards: -2,
            origin: String::new(),
            require_data_stream: false,
            initialize_failure_store: false,
        };
        let mut out = StreamOut::new();
        request.write(&mut out);
        assert_eq!(CreateIndexRequest::read(&out.into_bytes()).unwrap(), request);
    }
}
