// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestUpdateDesiredNodesAction.java,
//     RestGetDesiredNodesAction.java, RestDeleteDesiredNodesAction.java
//   action/admin/cluster/desirednodes/UpdateDesiredNodesRequest.java (PARSER,
//     validate), UpdateDesiredNodesResponse.java, GetDesiredNodesAction.java
//   cluster/metadata/DesiredNode.java (PARSER, configureParser,
//     ProcessorsRange.PROCESSORS_RANGE_PARSER, toInnerXContent),
//     DesiredNodes.java and DesiredNodeWithStatus.java (toXContent and its
//     serialization contexts)
//   common/unit/Processors.java (fromXContent, toXContent)
//   rest/action/EmptyResponseListener.java (the plain-text empty response)
// and under libs/x-content/src/main/java/org/elasticsearch/xcontent/:
//   ConstructingObjectParser.java (constructor arguments: the target built
//     when the last one arrives or at the end, "Required [...]", "Failed to
//     build [...] after last required field arrived"), ObjectParser.java
//     (parse, parseSub, parseValue), AbstractObjectParser.java (parseArray)
//
// The _internal/desired_nodes APIs: replace the desired nodes (or try it,
// dry_run), read the latest ones, delete them. Parsing follows the
// ConstructingObjectParsers field by field, so failures nest as
// Elasticsearch nests them.

use es_data::java_fmt::{java_double, java_parse_double, JavaDecimal, JavaNumberError};
use es_data::json::{parse_prefix, Node as JNode};
use es_index::byte_size::{parse_bytes_size_value, ByteSizeValue};
use es_index::desired_nodes::{processors, DesiredNode, DesiredNodes, ProcessorsRange};
use es_index::errors::EsException;
use es_index::templates::TemplateSettings;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use crate::http::Response;
use crate::json::string;
use crate::rest::RestRequest;
use crate::settings_xcontent::to_xcontent_nullable;
use crate::templates::{check_sub, parse_settings};

const REQUEST_PARSER: &str = "update_desired_nodes_request";
const NODE_PARSER: &str = "desired_node";
const RANGE_PARSER: &str = "processors_range";
const NODE_FIELDS: [&str; 5] = ["settings", "processors", "processors_range", "memory", "storage"];
const RANGE_FIELDS: [&str; 2] = ["min", "max"];

/// RestUpdateDesiredNodesAction: PUT _internal/desired_nodes/{history_id}/{version}
pub fn update_desired_nodes(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let history_id = req.param("history_id").unwrap_or_default();
    let version = req.param_as_long("version", i64::MIN)?;
    let dry_run = req.param_as_bool("dry_run", false)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    let body = req.required_content()?;
    // the parser stops at the end of the root object
    let (root, _) = parse_prefix(body).map_err(body_parse_error)?;
    let nodes = parse_request(&root)?;
    req.finish_prepare()?;
    // UpdateDesiredNodesRequest.validate
    let mut errors = Vec::new();
    if history_id.chars().all(char::is_whitespace) {
        errors.push("historyID should not be empty".to_string());
    }
    if version < 0 {
        errors.push("version must be positive".to_string());
    }
    if !nodes.iter().any(|n| n.has_master_role) {
        errors.push("nodes must contain at least one master node".to_string());
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    // DiscoveryNode.getExternalId of the cluster's one node
    let external_id = node.local.external_id.as_str();
    let replaced = node.indices_service()?.update_desired_nodes(&history_id, version, nodes, dry_run, &[external_id])?;
    Ok(Response::json(200, format!(r#"{{"replaced_existing_history_id":{replaced},"dry_run":{dry_run}}}"#)))
}

/// RestGetDesiredNodesAction: GET _internal/desired_nodes/_latest
pub fn get_desired_nodes(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    req.finish_prepare()?;
    match node.indices_service()?.latest_desired_nodes()? {
        None => Err(EsException::new("resource_not_found_exception", "Desired nodes not found", 404)),
        // the GET_DESIRED_NODES_API context: no status
        Some(d) => Ok(Response::json(200, desired_nodes_xcontent(&d, false, false))),
    }
}

/// RestDeleteDesiredNodesAction: DELETE _internal/desired_nodes, answered
/// by EmptyResponseListener (plain_text_empty_response): 200, no body.
pub fn delete_desired_nodes(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let _ack_timeout = req.param_as_time("timeout")?;
    req.finish_prepare()?;
    node.indices_service()?.delete_desired_nodes()?;
    let mut resp = Response::json(200, String::new());
    resp.headers.push(("content-type".into(), "text/plain; charset=UTF-8".into()));
    Ok(resp)
}

/// DesiredNodes.toXContent: in the CLUSTER_STATE context (the cluster
/// state API) each node carries its status; settings nested unless flat.
pub fn desired_nodes_xcontent(d: &DesiredNodes, with_status: bool, flat: bool) -> String {
    let nodes: Vec<String> = d
        .nodes
        .iter()
        .map(|n| {
            let node = &n.node;
            let mut fields = vec![format!(
                r#""settings":{{{}}}"#,
                to_xcontent_nullable(node.settings.iter().map(|(k, v)| (k, v.as_ref())), flat)
            )];
            if let Some(p) = node.processors {
                fields.push(format!(r#""processors":{}"#, java_double(p)));
            }
            if let Some(r) = &node.processors_range {
                let mut range = vec![format!(r#""min":{}"#, java_double(r.min))];
                if let Some(max) = r.max {
                    range.push(format!(r#""max":{}"#, java_double(max)));
                }
                fields.push(format!(r#""processors_range":{{{}}}"#, range.join(",")));
            }
            fields.push(format!(r#""memory":{}"#, string(&node.memory.to_java_string())));
            fields.push(format!(r#""storage":{}"#, string(&node.storage.to_java_string())));
            if with_status {
                fields.push(format!(r#""status":{}"#, n.status as i32));
            }
            format!("{{{}}}", fields.join(","))
        })
        .collect();
    format!(r#"{{"history_id":{},"version":{},"nodes":[{}]}}"#, string(&d.history_id), d.version, nodes.join(","))
}

// ---------------------------------------------------------------- parsing

/// UpdateDesiredNodesRequest.PARSER: `nodes`, its only (required)
/// constructor argument; the target is built as soon as it arrives.
fn parse_request(root: &JNode) -> Result<Vec<DesiredNode>, EsException> {
    let mut c = Cursor::new(root);
    expect_start_object(&mut c, REQUEST_PARSER)?;
    let mut built: Option<Vec<DesiredNode>> = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        if name != "nodes" {
            return Err(xcp(name_loc, unknown_field(REQUEST_PARSER, &name, &["nodes"])));
        }
        // OBJECT_ARRAY
        if !matches!(kind, Some(Kind::StartObject | Kind::StartArray)) {
            return Err(doesnt_support(&c, REQUEST_PARSER, &name, kind));
        }
        let nodes = object_array(&mut c, parse_desired_node).map_err(|e| failed_to_parse_field(&c, REQUEST_PARSER, &name, e))?;
        must_end_on(&c, &name, kind)?;
        // the constructor argument: the first arrival builds the target
        if built.is_none() {
            built = Some(nodes);
        }
    }
    built.ok_or_else(|| EsException::illegal_argument("Required [nodes]"))
}

/// AbstractObjectParser.parseArray: one item for an object or a value,
/// else each item of the array.
fn object_array<T>(c: &mut Cursor, item: fn(&mut Cursor) -> Result<T, EsException>) -> Result<Vec<T>, EsException> {
    if c.kind() != Some(Kind::StartArray) {
        return Ok(vec![item(c)?]);
    }
    let mut out = Vec::new();
    loop {
        match c.next().map(|t| t.kind) {
            Some(Kind::EndArray) | None => break,
            Some(k) if k.is_value() || k == Kind::Null || k == Kind::StartObject => out.push(item(c)?),
            Some(k) => {
                return Err(EsException {
                    status: 500,
                    ..EsException::java("illegal_state_exception", format!("expected value but got [{}]", k.name()))
                })
            }
        }
    }
    Ok(out)
}

/// DesiredNode.PARSER: settings, memory and storage required; processors
/// and processors_range optional constructor arguments.
fn parse_desired_node(c: &mut Cursor) -> Result<DesiredNode, EsException> {
    expect_start_object(c, NODE_PARSER)?;
    let mut settings: Option<TemplateSettings> = None;
    let mut count: Option<f64> = None;
    let mut range: Option<ProcessorsRange> = None;
    let mut memory: Option<ByteSizeValue> = None;
    let mut storage: Option<ByteSizeValue> = None;
    let mut collected = 0;
    let mut built: Option<DesiredNode> = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = NODE_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(NODE_PARSER, &name, &NODE_FIELDS)));
        };
        let supported = match field {
            // OBJECT
            "settings" => kind == Some(Kind::StartObject),
            // DOUBLE
            "processors" => matches!(kind, Some(Kind::Number { .. } | Kind::String)),
            // OBJECT_OR_NULL
            "processors_range" => matches!(kind, Some(Kind::StartObject | Kind::Null)),
            // STRING
            _ => kind == Some(Kind::String),
        };
        if !supported {
            return Err(doesnt_support(c, NODE_PARSER, &name, kind));
        }
        check_sub(c, NODE_PARSER)?;
        let parsed = (|| -> Result<(), EsException> {
            match field {
                "settings" => settings = Some(parse_settings(c)?),
                "processors" => count = Some(processors_from_xcontent(c, "processors")?),
                "processors_range" => {
                    range = if kind == Some(Kind::Null) { None } else { Some(parse_processors_range(c)?) };
                }
                "memory" => memory = Some(parse_bytes_size_value(&c.text()?, "memory")?),
                _ => storage = Some(parse_bytes_size_value(&c.text()?, "storage")?),
            }
            // the constructor argument arrived (a null one too)
            collected += 1;
            if collected == NODE_FIELDS.len() && built.is_none() {
                built = Some(build_node(settings.clone(), count, range, memory, storage)?);
            }
            Ok(())
        })();
        parsed.map_err(|e| failed_to_parse_field(c, NODE_PARSER, &name, e))?;
        must_end_on(c, &name, kind)?;
    }
    if let Some(node) = built {
        return Ok(node);
    }
    // finish: the required arguments missing, in their declaration order
    let missing: Vec<&str> = [("settings", settings.is_none()), ("memory", memory.is_none()), ("storage", storage.is_none())]
        .into_iter()
        .filter(|(_, m)| *m)
        .map(|(f, _)| f)
        .collect();
    if !missing.is_empty() {
        return Err(EsException::illegal_argument(format!("Required [{}]", missing.join(", "))));
    }
    build_node(settings, count, range, memory, storage)
}

fn build_node(
    settings: Option<TemplateSettings>,
    count: Option<f64>,
    range: Option<ProcessorsRange>,
    memory: Option<ByteSizeValue>,
    storage: Option<ByteSizeValue>,
) -> Result<DesiredNode, EsException> {
    let (Some(settings), Some(memory), Some(storage)) = (settings, memory, storage) else {
        unreachable!("the required arguments arrived")
    };
    DesiredNode::new(settings, count, range, memory, storage).map_err(|e| failed_to_build(NODE_PARSER, e))
}

/// ProcessorsRange.PROCESSORS_RANGE_PARSER: min required, max optional;
/// both given, the range is built when the second arrives.
fn parse_processors_range(c: &mut Cursor) -> Result<ProcessorsRange, EsException> {
    expect_start_object(c, RANGE_PARSER)?;
    let mut min: Option<f64> = None;
    let mut max: Option<f64> = None;
    let mut collected = 0;
    let mut built: Option<ProcessorsRange> = None;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        let Some(field) = RANGE_FIELDS.iter().copied().find(|f| *f == name) else {
            return Err(xcp(name_loc, unknown_field(RANGE_PARSER, &name, &RANGE_FIELDS)));
        };
        // DOUBLE
        if !matches!(kind, Some(Kind::Number { .. } | Kind::String)) {
            return Err(doesnt_support(c, RANGE_PARSER, &name, kind));
        }
        let parsed = (|| -> Result<(), EsException> {
            let v = processors_from_xcontent(c, field)?;
            if field == "min" {
                min = Some(v);
            } else {
                max = Some(v);
            }
            collected += 1;
            if collected == RANGE_FIELDS.len() && built.is_none() {
                built = Some(ProcessorsRange::new(min.expect("arrived"), max).map_err(|e| failed_to_build(RANGE_PARSER, e))?);
            }
            Ok(())
        })();
        parsed.map_err(|e| failed_to_parse_field(c, RANGE_PARSER, &name, e))?;
    }
    if let Some(r) = built {
        return Ok(r);
    }
    let Some(min) = min else {
        return Err(EsException::illegal_argument("Required [min]"));
    };
    ProcessorsRange::new(min, max).map_err(|e| failed_to_build(RANGE_PARSER, e))
}

/// Processors.fromXContent: doubleValue() (a string coerced with
/// Double.parseDouble), finite and positive, rounded to five decimals.
fn processors_from_xcontent(c: &Cursor, current_name: &str) -> Result<f64, EsException> {
    let t = c.current().expect("on the value");
    let text = t.text.clone().unwrap_or_default();
    let count = match t.kind {
        Kind::Number { .. } => text.parse::<f64>().map_err(|_| EsException::internal(format!("unreadable number [{text}]")))?,
        _ => java_parse_double(&text).map_err(|e| match e {
            JavaNumberError::Format(m) => EsException::java("number_format_exception", m),
            JavaNumberError::Unsupported(m) => EsException::not_supported(format!("[{current_name}] given as a {m} is not supported yet")),
        })?,
    };
    if !(count.is_finite() && count > 0.0) {
        return Err(EsException::illegal_argument(format!(
            "Only a positive number of [{current_name}] are allowed and [{}] was provided",
            java_format_f6(count)
        )));
    }
    Ok(processors(count))
}

/// String.format(Locale.ROOT, "%f", d): six decimals, rounded half up
/// from the shortest decimal form.
fn java_format_f6(d: f64) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let negative = d.is_sign_negative();
    let Ok(dec) = JavaDecimal::parse(&java_double(d.abs())) else { return java_double(d) };
    // digits * 10^exponent, to six decimals
    let mut digits: Vec<u8> = dec.digits.iter().map(|b| b - b'0').collect();
    let mut exponent = dec.exponent;
    if exponent < -6 {
        let drop = (-6 - exponent) as usize;
        let round_up = digits.len() >= drop && digits[digits.len() - drop] >= 5;
        digits.truncate(digits.len().saturating_sub(drop));
        exponent = -6;
        if round_up {
            let mut i = digits.len();
            loop {
                if i == 0 {
                    digits.insert(0, 1);
                    break;
                }
                i -= 1;
                if digits[i] == 9 {
                    digits[i] = 0;
                } else {
                    digits[i] += 1;
                    break;
                }
            }
        }
    }
    while exponent > -6 {
        digits.push(0);
        exponent -= 1;
    }
    while digits.len() < 7 {
        digits.insert(0, 0);
    }
    let split = digits.len() - 6;
    let int: String = digits[..split].iter().map(|d| (b'0' + d) as char).collect();
    let frac: String = digits[split..].iter().map(|d| (b'0' + d) as char).collect();
    format!("{}{int}.{frac}", if negative { "-" } else { "" })
}

/// FieldParser.assertSupports
fn doesnt_support(c: &Cursor, parser: &str, name: &str, kind: Option<Kind>) -> EsException {
    xcp(c.loc(), format!("[{parser}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name)))
}

/// ObjectParser.parseValue: any failure of a field's parser, at the
/// parser's location when it failed. An unsupported feature is passed on
/// as it is.
fn failed_to_parse_field(c: &Cursor, parser: &str, name: &str, e: EsException) -> EsException {
    if e.error_type == "feature_not_supported" {
        return e;
    }
    xcp(c.loc(), format!("[{parser}] failed to parse field [{name}]")).with_cause(e)
}

/// ObjectParser.parseSub: an object or array field must end where it
/// started.
fn must_end_on(c: &Cursor, name: &str, started: Option<Kind>) -> Result<(), EsException> {
    let expected = match started {
        Some(Kind::StartObject) => Kind::EndObject,
        Some(Kind::StartArray) => Kind::EndArray,
        _ => return Ok(()),
    };
    if c.kind() != Some(expected) {
        return Err(xcp(c.loc(), format!("parser for [{name}] did not end on {}", expected.name())));
    }
    Ok(())
}

/// ConstructingObjectParser.Target.buildTarget: a failure of the builder,
/// an XContentParseException without a location unless it carried one.
fn failed_to_build(parser: &str, e: EsException) -> EsException {
    EsException::java("x_content_parse_exception", format!("Failed to build [{parser}] after last required field arrived")).with_cause(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_data::json::parse as parse_json;

    fn parse(body: &str) -> Result<Vec<DesiredNode>, String> {
        let root = parse_json(body.as_bytes()).unwrap();
        parse_request(&root).map_err(|e| {
            let mut chain = vec![format!("{}: {}", e.error_type, e.reason)];
            let mut cause = e.caused_by.as_deref();
            while let Some(c) = cause {
                chain.push(format!("{}: {}", c.error_type, c.reason));
                cause = c.caused_by.as_deref();
            }
            chain.join(" / ")
        })
    }

    #[test]
    fn requests_parse() {
        let nodes = parse(r#"{"nodes":[{"settings":{"node.name":"i1"},"processors":8.5,"memory":"64gb","storage":"128gb"}]}"#).unwrap();
        assert_eq!(nodes[0].external_id, "i1");
        assert_eq!(nodes[0].processors, Some(8.5));
        assert!(nodes[0].has_master_role);
        let nodes = parse(r#"{"nodes":{"settings":{"node":{"external_id":"x"}},"processors_range":{"min":1,"max":2.5},"memory":"1gb","storage":"1gb"}}"#).unwrap();
        assert_eq!(nodes[0].processors_range, Some(ProcessorsRange { min: 1.0, max: Some(2.5) }));
    }

    #[test]
    fn failures_nest_like_elasticsearch() {
        assert_eq!(
            parse(r#"{"nodes":[{"settings":{},"processors":8,"memory":"64gb","storage":"128gb"}]}"#).unwrap_err(),
            "x_content_parse_exception: [1:74] [update_desired_nodes_request] failed to parse field [nodes] / \
             x_content_parse_exception: Failed to build [desired_node] after last required field arrived / \
             illegal_argument_exception: [node.name] or [node.external_id] is missing or empty"
        );
        assert_eq!(
            parse(r#"{"nodes":[{"settings":{"node.name":"a"},"processors":"NaN","memory":"1gb","storage":"1gb"}]}"#).unwrap_err(),
            "x_content_parse_exception: [1:54] [update_desired_nodes_request] failed to parse field [nodes] / \
             x_content_parse_exception: [1:54] [desired_node] failed to parse field [processors] / \
             illegal_argument_exception: Only a positive number of [processors] are allowed and [NaN] was provided"
        );
        assert_eq!(
            parse(r#"{"nodes":[{"settings":{"node.name":"a"},"processors":1,"memory":"1gb"}]}"#).unwrap_err(),
            "x_content_parse_exception: [1:70] [update_desired_nodes_request] failed to parse field [nodes] / \
             illegal_argument_exception: Required [storage]"
        );
        assert_eq!(
            parse(r#"{"nodes":[{"settings":null,"processors":1,"memory":"1gb","storage":"1gb"}]}"#).unwrap_err(),
            "x_content_parse_exception: [1:23] [update_desired_nodes_request] failed to parse field [nodes] / \
             x_content_parse_exception: [1:23] [desired_node] settings doesn't support values of type: VALUE_NULL"
        );
        assert_eq!(parse(r#"{}"#).unwrap_err(), "illegal_argument_exception: Required [nodes]");
    }

    #[test]
    fn formats_like_java_percent_f() {
        assert_eq!(java_format_f6(-1.5), "-1.500000");
        assert_eq!(java_format_f6(0.0), "0.000000");
        assert_eq!(java_format_f6(5e-7), "0.000001");
        assert_eq!(java_format_f6(f64::NEG_INFINITY), "-Infinity");
        assert_eq!(java_format_f6(-1234.5678), "-1234.567800");
    }
}
