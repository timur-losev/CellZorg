// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/rest/RestModifyDataStreamsAction.java
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/action/TransportModifyDataStreamsAction.java
//     (checkBlock)
//   server/src/main/java/org/elasticsearch/action/datastreams/ModifyDataStreamsAction.java
//     (Request.PARSER, INDICES_OPTIONS, indices, validate)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStreamAction.java (PARSER and the
//     per-type ObjectParsers)
//   libs/x-content/src/main/java/org/elasticsearch/xcontent/ConstructingObjectParser.java (finish,
//     buildTarget), ObjectParser.java (parseValue, parseSub, the value types)
//
// POST /_data_stream/_modify: actions that add an index to a data stream's
// backing or failure store indices, remove one from them, or remove and
// delete it, applied together (es-index indices.rs modify_data_stream).

use es_data::json::parse_prefix;
use es_index::blocks::BlockLevel;
use es_index::data_streams::{DataStreamAction, DataStreamActionType};
use es_index::errors::EsException;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use crate::http::Response;
use crate::indices_options::IndicesOptions;
use crate::resolver::Project;
use crate::rest::RestRequest;

/// DataStreamAction.PARSER's fields, in declaration order
const ACTION_TYPES: [&str; 3] = ["add_backing_index", "remove_backing_index", "delete_backing_index"];
/// the fields each action type's ObjectParser declares
const ACTION_FIELDS: [&str; 3] = ["data_stream", "index", "failure_store"];

/// ModifyDataStreamsAction.Request.INDICES_OPTIONS:
/// IndicesOptions.fromOptions(true, true, false, false, false, false, true,
/// false): unavailable indices ignored, no wildcard expansion, aliases not
/// resolved.
const MODIFY_OPTIONS: IndicesOptions = IndicesOptions {
    ignore_unavailable: true,
    match_open: false,
    match_closed: false,
    include_hidden: false,
    allow_no_indices: true,
    allow_alias_to_multiple_indices: false,
    allow_closed_indices: true,
    allow_selectors: true,
    include_failure_indices: false,
    ignore_throttled: false,
    ignore_aliases: true,
};

/// One action as its type's ObjectParser fills it (a field left out stays
/// unset).
struct ParsedAction {
    kind: DataStreamActionType,
    data_stream: Option<String>,
    index: Option<String>,
    failure_store: bool,
}

/// RestModifyDataStreamsAction: POST /_data_stream/_modify
pub fn modify_data_stream(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let ack_timeout = req.param_as_time("timeout")?;
    let parsed = parse_request(req.required_content()?)?;
    if parsed.is_empty() {
        return Err(EsException::illegal_argument("no data stream actions specified, at least one must be specified"));
    }
    // the delete_backing_index check: an entry that named no action type
    // is a null action, which stream().anyMatch dereferences unless a
    // delete action comes before it
    for p in &parsed {
        match p {
            None => return Err(null_pointer("Cannot invoke \"org.elasticsearch.cluster.metadata.DataStreamAction.getType()\" because \"action\" is null")),
            Some(a) if a.kind == DataStreamActionType::DeleteBackingIndex => break,
            Some(_) => {}
        }
    }
    req.finish_prepare()?;
    let Some(parsed) = parsed.into_iter().collect::<Option<Vec<ParsedAction>>>() else {
        // Request.validate then reads the null action's data stream
        return Err(EsException::not_supported("a data stream action entry that names no action type is not supported yet"));
    };
    // Request.validate: data stream names are not resolved, so selectors
    // are refused
    for p in &parsed {
        if let Some(data_stream) = p.data_stream.as_deref().filter(|d| d.contains("::")) {
            return Err(EsException::validation(&[format!(
                "selectors [::] are not supported in data stream modification actions but found [{data_stream}]"
            )]));
        }
    }
    // TransportModifyDataStreamsAction.checkBlock: METADATA_WRITE on the
    // concrete indices the actions name (no global block on this node); an
    // action without an index fails the expression resolution
    let mut named: Vec<String> = Vec::with_capacity(parsed.len());
    for p in &parsed {
        let Some(index) = &p.index else {
            return Err(null_pointer("Cannot invoke \"String.startsWith(String)\" because \"originalExpression\" is null"));
        };
        named.push(index.clone());
    }
    let actions: Vec<DataStreamAction> = parsed
        .into_iter()
        .map(|p| DataStreamAction {
            kind: p.kind,
            data_stream: p.data_stream,
            index: p.index.expect("checked above"),
            failure_store: p.failure_store,
        })
        .collect();
    let project = Project::from_node(node)?;
    let concrete = crate::resolver::concrete_index_names(&project, MODIFY_OPTIONS, true, &named)?;
    project.check_blocks(BlockLevel::MetadataWrite, &concrete)?;
    let started = std::time::Instant::now();
    node.indices_service()?.modify_data_stream(&actions)?;
    let acknowledged = crate::ack::acknowledged(ack_timeout, true, started.elapsed());
    Ok(Response::json(200, format!(r#"{{"acknowledged":{acknowledged}}}"#)))
}

/// A NullPointerException the server answers with (status 500).
fn null_pointer(message: &str) -> EsException {
    EsException { status: 500, ..EsException::java("null_pointer_exception", message) }
}

/// ModifyDataStreamsAction.Request.PARSER ("data_stream_actions", strict):
/// `actions`, an array of objects (or one object), required; an entry
/// that names no action type is a null action.
fn parse_request(body: &[u8]) -> Result<Vec<Option<ParsedAction>>, EsException> {
    const P: &str = "data_stream_actions";
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    let mut c = Cursor::new(&root);
    expect_start_object(&mut c, P)?;
    let mut actions: Option<Vec<Option<ParsedAction>>> = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        if name != "actions" {
            return Err(xcp(name_loc, unknown_field(P, &name, &["actions"])));
        }
        if !matches!(kind, Some(Kind::StartObject | Kind::StartArray)) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        let parsed = (|| -> Result<Vec<Option<ParsedAction>>, EsException> {
            let mut list = Vec::new();
            if c.kind() == Some(Kind::StartObject) {
                list.push(parse_action(&mut c)?);
                return Ok(list);
            }
            // parseArray: each item, objects or not, to the item parser
            loop {
                let item = c.next().map(|t| t.kind);
                if item == Some(Kind::EndArray) || item.is_none() {
                    break;
                }
                list.push(parse_action(&mut c)?);
            }
            Ok(list)
        })();
        match parsed {
            Ok(list) => actions = Some(list),
            Err(e) => return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e)),
        }
    }
    // ConstructingObjectParser.finish: the required argument missing
    actions.ok_or_else(|| EsException::illegal_argument("Required [actions]"))
}

/// DataStreamAction.PARSER ("data_stream_action"): one of the action
/// types, as an object; the action built once the object ends (two types
/// in one entry refused then, none giving a null action).
fn parse_action(c: &mut Cursor) -> Result<Option<ParsedAction>, EsException> {
    const P: &str = "data_stream_action";
    expect_start_object(c, P)?;
    let mut found: Vec<ParsedAction> = Vec::new();
    let mut seen = 0usize;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(at) = ACTION_TYPES.iter().position(|t| *t == name) else {
            return Err(xcp(name_loc, unknown_field(P, &name, &ACTION_TYPES)));
        };
        if kind != Some(Kind::StartObject) {
            return Err(xcp(c.loc(), format!("[{P}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name))));
        }
        let kind = [DataStreamActionType::AddBackingIndex, DataStreamActionType::RemoveBackingIndex, DataStreamActionType::DeleteBackingIndex][at];
        let parsed = parse_action_fields(c, ACTION_TYPES[at], kind).and_then(|action| {
            found.push(action);
            seen += 1;
            // all three constructor arguments arrived: the target is built
            if seen == ACTION_TYPES.len() {
                return Err(too_many());
            }
            Ok(())
        });
        if let Err(e) = parsed {
            return Err(xcp(c.loc(), format!("[{P}] failed to parse field [{name}]")).with_cause(e));
        }
    }
    if found.len() > 1 {
        return Err(too_many());
    }
    Ok(found.pop())
}

/// buildTarget's failure: the action constructor refused the entry.
fn too_many() -> EsException {
    EsException::java("x_content_parse_exception", "Failed to build [data_stream_action] after last required field arrived")
        .with_cause(EsException::illegal_argument("too many data stream operations declared on operation entry"))
}

/// The ObjectParser of an action type: data_stream and index strings,
/// failure_store a boolean.
fn parse_action_fields(c: &mut Cursor, parser: &str, kind: DataStreamActionType) -> Result<ParsedAction, EsException> {
    let mut action = ParsedAction { kind, data_stream: None, index: None, failure_store: false };
    while let Some((name, name_loc)) = c.next_field_name() {
        let token = c.next().map(|t| t.kind);
        let Some(field) = ACTION_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(parser, &name, &ACTION_FIELDS)));
        };
        let supported = match field {
            "failure_store" => matches!(token, Some(Kind::Boolean | Kind::String)),
            _ => token == Some(Kind::String),
        };
        if !supported {
            return Err(xcp(c.loc(), format!("[{parser}] {name} doesn't support values of type: {}", token.map_or("null", Kind::name))));
        }
        let parsed = match field {
            "data_stream" => c.text().map(|t| action.data_stream = Some(t)),
            "index" => c.text().map(|t| action.index = Some(t)),
            _ => c.boolean_value().map(|b| action.failure_store = b),
        };
        if let Err(e) = parsed {
            return Err(xcp(c.loc(), format!("[{parser}] failed to parse field [{name}]")).with_cause(e));
        }
    }
    Ok(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(body: &str) -> Vec<Option<DataStreamActionType>> {
        parse_request(body.as_bytes()).unwrap().into_iter().map(|a| a.map(|a| a.kind)).collect()
    }

    #[test]
    fn actions_parse_as_a_list_or_one_object() {
        assert_eq!(
            kinds(r#"{"actions":[{"add_backing_index":{"data_stream":"d","index":"i"}},{"remove_backing_index":{"data_stream":"d","index":"j"}}]}"#),
            [Some(DataStreamActionType::AddBackingIndex), Some(DataStreamActionType::RemoveBackingIndex)]
        );
        assert_eq!(
            kinds(r#"{"actions":{"delete_backing_index":{"index":"i","failure_store":"true"}}}"#),
            [Some(DataStreamActionType::DeleteBackingIndex)]
        );
        // an entry naming no action type is a null action
        assert_eq!(kinds(r#"{"actions":[{}]}"#), [None]);
        let a = parse_request(br#"{"actions":[{"add_backing_index":{"index":"i","failure_store":true}}]}"#).unwrap();
        let a = a[0].as_ref().unwrap();
        assert_eq!((a.data_stream.as_deref(), a.index.as_deref(), a.failure_store), (None, Some("i"), true));
    }

    #[test]
    fn malformed_actions_are_refused() {
        let e = |body: &str| parse_request(body.as_bytes()).err().unwrap();
        assert_eq!(e("{}").reason, "Required [actions]");
        let unknown = e(r#"{"actions":[{"add":{}}]}"#);
        assert!(unknown.reason.ends_with("] [data_stream_actions] failed to parse field [actions]"));
        assert!(unknown.caused_by.unwrap().reason.contains("] [data_stream_action] unknown field [add]"));
        let two = e(r#"{"actions":[{"add_backing_index":{"data_stream":"d","index":"i"},"remove_backing_index":{"data_stream":"d","index":"i"}}]}"#);
        let cause = two.caused_by.unwrap();
        assert_eq!(cause.reason, "Failed to build [data_stream_action] after last required field arrived");
        assert_eq!(cause.caused_by.unwrap().reason, "too many data stream operations declared on operation entry");
        let typed = e(r#"{"actions":[{"add_backing_index":{"index":1}}]}"#);
        let cause = typed.caused_by.unwrap();
        assert!(cause.caused_by.unwrap().reason.contains("[add_backing_index] index doesn't support values of type: VALUE_NUMBER"));
    }
}
