// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestSimulateIndexTemplateAction.java
//   rest/action/admin/indices/RestSimulateTemplateAction.java
//   action/admin/indices/template/post/SimulateIndexTemplateRequest.java (validate)
//   action/admin/indices/template/post/SimulateTemplateAction.java (Request.validate)
//   action/admin/indices/template/post/SimulateIndexTemplateResponse.java (toXContent)
//   action/admin/indices/template/put/TransportPutComposableIndexTemplateAction.java
//     (Request.validateIndexTemplate)
//   cluster/metadata/Template.java (toXContent, reduceMapping)
//
// POST /_index_template/_simulate_index/{name} and POST
// /_index_template/_simulate[/{name}]. The template service:
// es_index::simulate_templates. A body is read only when there is one, and
// `create` and `cause` only with it: without a body they are unrecognized
// parameters, as in Elasticsearch. `include_defaults` adds the default
// rollover to the lifecycle of a data stream template.

use es_data::json::parse_prefix;
use es_index::errors::EsException;
use es_index::simulate_templates::{ResolvedTemplate, SimulateBody};
use es_index::templates::INDEX_HIDDEN;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{alias_xcontent, validate_alias_filter};
use crate::http::Response;
use crate::json::{string, value as json_value};
use crate::resolver::resolve_date_math;
use crate::rest::RestRequest;
use crate::settings_xcontent::to_xcontent_nullable;
use crate::templates::{normalize_template, parse_index_template};

/// The template of the request body, when there is one: parsed as put
/// parses it, then `create` and `cause` read.
fn simulate_body(req: &RestRequest) -> Result<Option<SimulateBody>, EsException> {
    if !req.has_content() {
        return Ok(None);
    }
    // the parser stops at the end of the root object
    let (root, _) = parse_prefix(req.content()).map_err(body_parse_error)?;
    let template = parse_index_template(&root)?;
    if template.registry_installed {
        return Err(EsException::illegal_argument("[registry_installed] is a system-managed field and cannot be set by a user"));
    }
    let create = req.param_as_bool("create", false)?;
    let _cause = req.param("cause");
    let raw_settings = template.template.as_ref().and_then(|t| t.settings.clone());
    Ok(Some(SimulateBody { template, raw_settings, create }))
}

/// TransportPutComposableIndexTemplateAction.Request.validateIndexTemplate
fn validate_index_template(body: &SimulateBody, errors: &mut Vec<String>) {
    let t = &body.template;
    if t.template.is_some() && t.index_patterns.iter().any(|p| p == "*") && body.raw_settings.as_ref().is_some_and(|s| s.contains_key(INDEX_HIDDEN)) {
        errors.push(format!("global composable templates may not specify the setting {INDEX_HIDDEN}"));
    }
    if t.priority.is_some_and(|p| p < 0) {
        errors.push("index template priority must be >= 0".into());
    }
    if let Some(x) = &t.template {
        crate::data_stream_options::validate_template_options(&x.data_stream_options, errors);
    }
}

/// The body's template with settings and mappings normalized, as
/// addIndexTemplateV2 normalizes them.
fn normalized(body: Option<SimulateBody>) -> Result<Option<SimulateBody>, EsException> {
    body.map(|mut b| {
        if let Some(t) = b.template.template.as_mut() {
            normalize_template(t)?;
        }
        Ok(b)
    })
    .transpose()
}

/// RestSimulateIndexTemplateAction: POST /_index_template/_simulate_index/{name}
pub fn simulate_index_template(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let index = req.param("name").unwrap_or_default();
    if index.is_empty() {
        return Err(EsException::illegal_argument("index name cannot be null or empty"));
    }
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let body = simulate_body(req)?;
    req.finish_prepare()?;
    // SimulateIndexTemplateRequest.validate
    let mut errors = Vec::new();
    if let Some(b) = &body {
        validate_index_template(b, &mut errors);
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    let resolved = node.indices_service()?.simulate_index_template(&index, normalized(body)?, &validate_alias_filter, &resolve_date_math)?;
    Ok(Response::json(200, response_xcontent(resolved.as_ref(), include_defaults)))
}

/// RestSimulateTemplateAction: POST /_index_template/_simulate[/{name}]
pub fn simulate_template(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let _master_timeout = req.param_as_time("master_timeout")?;
    let name = req.param("name");
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let body = simulate_body(req)?;
    req.finish_prepare()?;
    // SimulateTemplateAction.Request.validate
    let mut errors = Vec::new();
    if let Some(b) = &body {
        validate_index_template(b, &mut errors);
    }
    if name.is_none() && body.is_none() {
        errors.push("either index name or index template body must be specified for simulation".into());
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    let resolved = node.indices_service()?.simulate_template(name.as_deref(), normalized(body)?, &validate_alias_filter, &resolve_date_math)?;
    Ok(Response::json(200, response_xcontent(Some(&resolved), include_defaults)))
}

/// SimulateIndexTemplateResponse.toXContent: the resolved template
/// (Template.toXContent: settings, the mapping without its type, aliases,
/// the lifecycle with the default rollover under include_defaults), then
/// the overlapping templates; `{}` when no template matched.
fn response_xcontent(resolved: Option<&ResolvedTemplate>, include_defaults: bool) -> String {
    let Some(r) = resolved else { return "{}".into() };
    let mut template = vec![format!(r#""settings":{{{}}}"#, to_xcontent_nullable(r.settings.iter().map(|(k, v)| (k, v.as_ref())), false))];
    if let Some(serde_json::Value::Object(m)) = &r.mapping {
        if !m.is_empty() {
            // reduceMapping: a single `_doc` entry is unwrapped
            let reduced = match m.iter().next() {
                Some((k, v)) if m.len() == 1 && k == "_doc" => json_value(v),
                _ => json_value(&serde_json::Value::Object(m.clone())),
            };
            template.push(format!(r#""mappings":{reduced}"#));
        }
    }
    let aliases: Vec<String> = r.aliases.iter().map(|(n, a)| alias_xcontent(n, a)).collect();
    template.push(format!(r#""aliases":{{{}}}"#, aliases.join(",")));
    // the composed lifecycle with its reset values hidden
    if let Some(l) = &r.lifecycle {
        template.push(format!(r#""lifecycle":{}"#, json_value(&l.to_json(false, include_defaults))));
    }
    // the composed data stream options (a template without reset values)
    if let Some(o) = &r.data_stream_options {
        template.push(format!(r#""data_stream_options":{}"#, json_value(&o.to_json(true))));
    }
    let overlapping: Vec<String> = r
        .overlapping
        .iter()
        .map(|(n, p)| format!(r#"{{"name":{},"index_patterns":[{}]}}"#, string(n), p.iter().map(|x| string(x)).collect::<Vec<_>>().join(",")))
        .collect();
    format!(r#"{{"template":{{{}}},"overlapping":[{}]}}"#, template.join(","), overlapping.join(","))
}
