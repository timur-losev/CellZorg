// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/SearchTemplateRequest.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/SearchTemplateResponse.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/RestSearchTemplateAction.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/RestRenderSearchTemplateAction.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/TransportSearchTemplateAction.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/RestMultiSearchTemplateAction.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/TransportMultiSearchTemplateAction.java
//   modules/lang-mustache/src/main/java/org/elasticsearch/script/mustache/MultiSearchTemplateResponse.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Search templates: _search/template renders a Mustache template into a
// search body and runs it, _render/template renders one and answers the
// rendered body, _msearch/template does the former for each of its items.
//
// JVM artifacts: the reference counting of the responses and the circuit
// breaker accounting of the multi-search's rendered items (the items are
// rendered and searched one after another here, nothing is retained).

use std::time::Instant;

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::did_you_mean;
use crate::http::Response;
use crate::mustache_es::{self, Value as MV};
use crate::rest::RestRequest;
use crate::search_params::{body_source_and_fields, content_or_source_param, read_search_params, SearchParams};

/// SearchTemplateRequest.PARSER's fields (source's deprecated names
/// included)
const FIELDS: [&str; 8] = ["params", "id", "explain", "profile", "source", "inline", "template", "project_routing"];

/// ScriptType: how the template is given
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ScriptType {
    Inline,
    Stored,
}

/// SearchTemplateRequest, as its parser fills it
#[derive(Debug, Default)]
pub(crate) struct TemplateRequest {
    pub(crate) script_type: Option<ScriptType>,
    pub(crate) script: Option<String>,
    pub(crate) params: Option<JNode>,
    pub(crate) explain: bool,
    pub(crate) profile: bool,
    pub(crate) project_routing: Option<String>,
}

/// XContentParseException at a token's location
fn xcp(at: (usize, usize), message: impl std::fmt::Display) -> EsException {
    EsException::java("x_content_parse_exception", format!("[{}:{}] {message}", at.0, at.1))
}

fn token_name(n: &JNode) -> &'static str {
    match &n.val {
        JVal::Obj(_) => "START_OBJECT",
        JVal::Arr(_) => "START_ARRAY",
        JVal::Str(_) => "VALUE_STRING",
        JVal::Num { .. } => "VALUE_NUMBER",
        JVal::Bool(_) => "VALUE_BOOLEAN",
        JVal::Null => "VALUE_NULL",
    }
}

fn at(n: &JNode) -> (usize, usize) {
    (n.line, n.column)
}

/// SearchTemplateRequest.fromXContent over a body
pub(crate) fn parse_request(body: &[u8]) -> Result<TemplateRequest, EsException> {
    let root = es_data::json::parse(body).map_err(body_parse_error)?;
    parse_template(&root)
}

/// SearchTemplateRequest.fromXContent over a parsed value
pub(crate) fn parse_template(root: &JNode) -> Result<TemplateRequest, EsException> {
    let JVal::Obj(fields) = &root.val else {
        return Err(xcp(at(root), format!("[search_template] Expected START_OBJECT but was: {}", token_name(root))));
    };
    let mut r = TemplateRequest::default();
    for (key, value) in fields {
        if !FIELDS.contains(&key.as_str()) {
            let key_at = value.key.unwrap_or(at(value));
            return Err(xcp(key_at, format!("[search_template] unknown field [{key}]{}", did_you_mean(key, &FIELDS))));
        }
        let unsupported = || xcp(at(value), format!("[search_template] {key} doesn't support values of type: {}", token_name(value)));
        match key.as_str() {
            // ValueType.OBJECT
            "params" => match &value.val {
                JVal::Obj(_) => r.params = Some(value.clone()),
                _ => return Err(unsupported()),
            },
            // declareString
            "id" => match &value.val {
                JVal::Str(s) => {
                    r.script_type = Some(ScriptType::Stored);
                    r.script = Some(s.clone());
                }
                _ => return Err(unsupported()),
            },
            // declareBoolean: a boolean, or a string read as one
            "explain" | "profile" => {
                let b = match &value.val {
                    JVal::Bool(b) => *b,
                    JVal::Str(s) => match s.as_str() {
                        "true" => true,
                        "false" => false,
                        _ => {
                            return Err(xcp(at(value), format!("[search_template] failed to parse field [{key}]")).with_cause(
                                EsException::illegal_argument(format!("Failed to parse value [{s}] as only [true] or [false] are allowed.")),
                            ))
                        }
                    },
                    _ => return Err(unsupported()),
                };
                if key == "explain" {
                    r.explain = b;
                } else {
                    r.profile = b;
                }
            }
            // ValueType.OBJECT_OR_STRING: an object is copied as JSON
            "source" | "inline" | "template" => {
                r.script_type = Some(ScriptType::Inline);
                r.script = Some(match &value.val {
                    JVal::Obj(_) => {
                        let mut json = String::new();
                        es_data::json::copy_structure(value, &mut json);
                        json
                    }
                    JVal::Str(s) => s.clone(),
                    _ => return Err(unsupported()),
                });
            }
            "project_routing" => match &value.val {
                JVal::Str(s) => r.project_routing = Some(s.clone()),
                _ => return Err(unsupported()),
            },
            _ => unreachable!("a known field"),
        }
    }
    Ok(r)
}

/// SearchTemplateRequest.validate's own errors (a search template's search
/// request validates as a search's)
pub(crate) fn validation_errors(r: &TemplateRequest) -> Vec<String> {
    let mut errors = Vec::new();
    if r.script.as_deref().is_none_or(str::is_empty) {
        errors.push("template is missing".to_string());
    }
    if r.script_type.is_none() {
        errors.push("template's script type is missing".to_string());
    }
    errors
}

/// RestRequest.contentOrSourceParamParser: the body, or the `source`
/// parameter; one of them is required
fn required_body(req: &RestRequest) -> Result<Vec<u8>, EsException> {
    if !req.has_content() && !req.has_param("source") {
        return Err(EsException::new("parse_exception", "request body or source parameter is required", 400));
    }
    content_or_source_param(req)
}

/// TransportSearchTemplateAction.convert's rendering: the template, inline
/// or stored, compiled (ScriptService.compile in the template context) and
/// run over the request's params.
pub(crate) fn render(node: &Node, r: &TemplateRequest) -> Result<String, EsException> {
    let id = r.script.as_deref().unwrap_or_default();
    let (source, options, label) = match r.script_type {
        Some(ScriptType::Stored) => {
            let Some(stored) = node.indices_service()?.stored_script(id) else {
                return Err(EsException::new("resource_not_found_exception", format!("unable to find script [{id}] in cluster state"), 404));
            };
            if stored.lang != mustache_es::LANG {
                return Err(EsException::not_supported(format!(
                    "the stored [{}] script [{id}] cannot be run as a search template here: only [mustache] templates are",
                    stored.lang
                )));
            }
            (stored.source, stored.options, format!("stored script [{id}]"))
        }
        _ => (id.to_string(), Vec::new(), format!("inline script [{id}]")),
    };
    let template = mustache_es::compile(&source, &options, &label)?;
    let empty;
    let params = match &r.params {
        Some(p) => p,
        None => {
            empty = es_data::json::parse(b"{}").map_err(body_parse_error)?;
            &empty
        }
    };
    let rendered = mustache_es::Model::new(MV::Node(params), &template).execute(&template);
    rendered
}

/// Where an error's location says it was raised: its line and column,
/// or the `[line:column]` its reason starts with.
fn error_location(e: &EsException) -> Option<(usize, usize)> {
    if let Some(at) = e.parse_location {
        return Some(at);
    }
    let rest = e.reason.strip_prefix('[')?;
    let (pos, _) = rest.split_once(']')?;
    let (line, column) = pos.split_once(':')?;
    Some((line.parse().ok()?, column.parse().ok()?))
}

/// convert's parse of the rendered source (SearchSourceBuilder.parseXContent
/// over a fresh parser): its first value, which must be an object, read as
/// a search source; what follows it is never read. Returns where the value
/// ends. A parser reads the source as a stream: a search source that fails
/// before a syntax error later in the input fails with its own error.
fn parse_rendered(source: &str) -> Result<usize, EsException> {
    let bytes = source.as_bytes();
    let start = es_data::json::skip_insignificant(bytes, 0).map_err(body_parse_error)?;
    if start == bytes.len() {
        return Err(EsException::parsing(1, 0, "Expected [START_OBJECT] but found [null]"));
    }
    match es_data::json::parse_prefix(bytes) {
        Ok((root, end)) => {
            if !matches!(root.val, JVal::Obj(_)) {
                return Err(EsException::parsing(root.line, root.column, format!("Expected [START_OBJECT] but found [{}]", root.val.token_name())));
            }
            crate::search::parse_source_only(&root)?;
            Ok(end)
        }
        Err(syntax) => {
            if let Some((partial, cut, _)) = es_data::json::parse_recovering(bytes) {
                if matches!(partial.val, JVal::Obj(_)) {
                    if let Err(e) = crate::search::parse_source_only(&partial) {
                        // an error the read part raises before the syntax
                        // error, not one of a container cut short
                        if let Some(at) = error_location(&e) {
                            if at < (syntax.line, syntax.column) && !cut.contains(&at) {
                                return Err(e);
                            }
                        }
                    }
                }
            }
            Err(body_parse_error(syntax))
        }
    }
}

impl Node {
    /// RestRenderSearchTemplateAction: GET|POST /_render/template[/{id}]
    pub(crate) fn render_search_template(&self, req: &RestRequest) -> Result<Response, EsException> {
        let body = required_body(req)?;
        let mut r = parse_request(&body)?;
        if let Some(id) = req.param("id") {
            r.script_type = Some(ScriptType::Stored);
            r.script = Some(id);
        }
        req.finish_prepare()?;
        let errors = validation_errors(&r);
        if !errors.is_empty() {
            return Err(EsException::validation(&errors));
        }
        let source = render(self, &r)?;
        parse_rendered(&source)?;
        // the rendered source as it is (rawField)
        Ok(Response::json(200, format!(r#"{{"template_output":{source}}}"#)))
    }

    /// RestSearchTemplateAction: GET|POST [/{index}[/{_slice}]]/_search/template
    pub(crate) fn search_template(&self, req: &RestRequest) -> Result<Response, EsException> {
        let started = Instant::now();
        // RestSearchAction.parseSearchRequest over no body: the URL's
        // parameters, the search source's among them
        let url = req.item(req.params().clone(), Vec::new());
        let params = read_search_params(&url)?;
        req.absorb_consumed(&url);
        let body = required_body(req)?;
        let mut r = parse_request(&body)?;
        if r.project_routing.is_some() {
            return Err(EsException::illegal_argument("Unknown key for a VALUE_STRING in [project_routing]"));
        }
        // the explain the search source holds, the URL's
        if let Some(explain) = params.explain {
            r.explain = explain;
        }
        req.finish_prepare()?;
        let errors = validation_errors(&r);
        if !errors.is_empty() {
            return Err(EsException::validation(&errors));
        }
        let index = req.param("index");
        self.run_search_template(req, index, params, &r, started)
    }

    /// TransportSearchTemplateAction: convert, then the search, whose
    /// response (and status) the template's is
    pub(crate) fn run_search_template(
        &self,
        req: &RestRequest,
        index: Option<String>,
        params: SearchParams,
        r: &TemplateRequest,
        started: Instant,
    ) -> Result<Response, EsException> {
        let source = render(self, r)?;
        let end = parse_rendered(&source)?;
        let body = source.as_bytes()[..end].to_vec();
        let params = template_search_params(params, body, r)?;
        let search = req.item(req.params().clone(), params.body.clone());
        self.run_search_or_count(&search, true, index, params, started)
    }
}

/// The search request convert builds: the URL's request-level parameters,
/// the rendered source in place of the URL's (SearchRequest.source(builder))
/// with the request's explain and profile, and checkRestTotalHitsAsInt.
fn template_search_params(url: SearchParams, body: Vec<u8>, r: &TemplateRequest) -> Result<SearchParams, EsException> {
    let keys = body_source_and_fields(&body)?;
    // the URL's track_total_hits (accurate under rest_total_hits_as_int)
    // carries over to a source without one; a source's own must then be
    // accurate or disabled
    let track_total_hits_up_to = match (url.track_total_hits_up_to, keys.track_total_hits) {
        (Some(up_to), None) => Some(up_to),
        (Some(_), Some(n)) if n != crate::search_params::TRACK_TOTAL_HITS_ACCURATE && n != crate::search_params::TRACK_TOTAL_HITS_DISABLED => {
            return Err(EsException::illegal_argument(format!(
                "[rest_total_hits_as_int] cannot be used if the tracking of total hits is not accurate, got {n}"
            )))
        }
        (_, own) => own,
    };
    Ok(SearchParams {
        body,
        q: None,
        size: None,
        from: None,
        sort: None,
        stats: None,
        track_scores: None,
        version: None,
        seq_no_primary_term: None,
        terminate_after: None,
        timeout: None,
        explain: Some(r.explain),
        profile: Some(r.profile),
        fetch_source: keys.source,
        fetch_fields: keys.fields,
        stored_fields: keys.stored_fields,
        docvalue_fields: keys.docvalue_fields,
        track_total_hits_up_to,
        // rendered without RestSearchAction.serializationParams
        seq_no_render: Some(false),
        ..url
    })
}
