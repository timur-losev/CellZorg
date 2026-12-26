// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/RestController.java (registerHandler, tryAllHandlers, handleNoHandlerFound,
//     getValidHandlerMethodSet, handleUnsupportedHttpMethod, handleOptionsRequest)
//   rest/MethodHandlers.java, rest/RestRequest.java (Method)
//   rest/action/admin/indices/RestDeleteIndexAction.java,
//     RestGetMappingAction.java, RestGetSettingsAction.java, RestGetAliasesAction.java,
//     RestIndexPutAliasAction.java, RestCloseIndexAction.java, RestOpenIndexAction.java (routes())
//   action/search/RestOpenPointInTimeAction.java (routes())
//
// Which Elasticsearch API a request reaches. Every route of the REST API
// specification (rest_api_routes.rs, generated) and the routes cz serves
// that the specification leaves out are registered in a PathTrie, keyed by
// method as MethodHandlers are; a request is resolved the way
// RestController.tryAllHandlers resolves it, so cz names the API
// Elasticsearch would run, answers 405 with the methods a path allows, and
// answers OPTIONS. Routes Elasticsearch registers beyond the specification
// for APIs cz does not serve are not known here: such a request gets the
// "no handler found" answer instead of naming its API.

use crate::http::Response;
use crate::path_trie::{PathTrie, ALL_MODES};
use crate::rest_api_routes::SPEC_ROUTES;
use std::sync::OnceLock;

/// One route: its path pattern, methods and API name.
#[derive(Debug, PartialEq, Eq)]
pub struct SpecRoute {
    pub path: &'static str,
    pub methods: &'static [&'static str],
    pub api: &'static str,
}

/// Routes of handlers cz serves that the specification does not list
/// (from each handler's routes()).
const EXTRA_ROUTES: &[SpecRoute] = &[
    // RestDeleteIndexAction
    SpecRoute { path: "/", methods: &["DELETE"], api: "indices.delete" },
    // RestGetMappingAction
    SpecRoute { path: "/_mappings", methods: &["GET"], api: "indices.get_mapping" },
    SpecRoute { path: "/{index}/_mappings", methods: &["GET"], api: "indices.get_mapping" },
    // RestPutMappingAction
    SpecRoute { path: "/{index}/_mappings", methods: &["POST", "PUT"], api: "indices.put_mapping" },
    // RestCloseIndexAction, RestOpenIndexAction
    SpecRoute { path: "/_close", methods: &["POST"], api: "indices.close" },
    SpecRoute { path: "/_open", methods: &["POST"], api: "indices.open" },
    // RestOpenPointInTimeAction
    SpecRoute { path: "/_pit", methods: &["POST"], api: "open_point_in_time" },
    // RestGetSettingsAction
    SpecRoute { path: "/{index}/_setting/{name}", methods: &["GET"], api: "indices.get_settings" },
    // RestGetAliasesAction
    SpecRoute { path: "/_aliases", methods: &["GET"], api: "indices.get_alias" },
    SpecRoute { path: "/{index}/_alias", methods: &["HEAD"], api: "indices.exists_alias" },
    // RestIndexPutAliasAction
    SpecRoute { path: "/_alias/{name}", methods: &["POST", "PUT"], api: "indices.put_alias" },
    SpecRoute { path: "/_aliases/{name}", methods: &["POST", "PUT"], api: "indices.put_alias" },
    SpecRoute { path: "/{index}/_alias", methods: &["PUT"], api: "indices.put_alias" },
    SpecRoute { path: "/{index}/_aliases", methods: &["PUT"], api: "indices.put_alias" },
    SpecRoute { path: "/_alias", methods: &["PUT"], api: "indices.put_alias" },
    // cat RestCountAction
    SpecRoute { path: "/_cat/count", methods: &["POST"], api: "cat.count" },
    SpecRoute { path: "/_cat/count/{index}", methods: &["POST"], api: "cat.count" },
];

/// RestRequest.Method, in declaration order (EnumSet order)
pub const METHODS: [&str; 9] = ["GET", "POST", "PUT", "DELETE", "OPTIONS", "HEAD", "PATCH", "TRACE", "CONNECT"];

/// MethodHandlers: the route each method of one path reaches
#[derive(Default)]
struct MethodHandlers {
    by_method: [Option<&'static SpecRoute>; 9],
}

fn method_ordinal(method: &str) -> Option<usize> {
    METHODS.iter().position(|m| *m == method)
}

/// The trie keys wildcards by position; the specification names a path
/// part per API (`/{alias}/_rollover` beside `/{index}/_doc`), which
/// Elasticsearch's own registration would refuse at one position, so the
/// names are dropped for matching.
fn trie_path(path: &str) -> String {
    path.split('/').map(|s| if s.starts_with('{') && s.ends_with('}') { "{_}" } else { s }).collect::<Vec<_>>().join("/")
}

fn trie() -> &'static PathTrie<MethodHandlers> {
    static TRIE: OnceLock<PathTrie<MethodHandlers>> = OnceLock::new();
    TRIE.get_or_init(|| {
        let mut t = PathTrie::default();
        for route in SPEC_ROUTES.iter().chain(EXTRA_ROUTES) {
            let mut handlers = MethodHandlers::default();
            for m in route.methods {
                handlers.by_method[method_ordinal(m).expect("a RestRequest.Method")] = Some(route);
            }
            // the first API registered for a (path, method) keeps it
            t.insert_or_update(&trie_path(route.path), handlers, &|old: &mut MethodHandlers, new: MethodHandlers| {
                for (o, n) in old.by_method.iter_mut().zip(new.by_method) {
                    if o.is_none() {
                        *o = n;
                    }
                }
            })
            .expect("wildcards are unnamed");
        }
        t
    })
}

/// How RestController answers a request, before any handler runs.
#[derive(Debug, PartialEq, Eq)]
pub enum Routed {
    /// the route the request reaches
    Api(&'static SpecRoute),
    /// 405: the path exists for these methods only
    NotAllowed(Vec<&'static str>),
    /// OPTIONS: 200 with the methods the path allows
    Options(Vec<&'static str>),
    /// 400 "no handler found"
    NoHandler,
    /// 405: a path token bound to a wildcard does not decode (the
    /// IllegalArgumentException's message), with the methods the path
    /// allows
    BadPath(String, Vec<&'static str>),
}

/// getValidHandlerMethodSet: every method any matching mode allows
fn valid_methods(raw_path: &str) -> Vec<&'static str> {
    let mut valid = [false; 9];
    for handlers in trie().retrieve_all(raw_path).flatten() {
        for (v, h) in valid.iter_mut().zip(&handlers.by_method) {
            *v |= h.is_some();
        }
    }
    METHODS.iter().zip(valid).filter(|(_, v)| *v).map(|(m, _)| *m).collect()
}

/// RestController.checkSupported's lookup (getAllHandlers, then
/// MethodHandlers.getHandler): the first path any matching mode finds
/// whose handlers take the method.
pub fn first_handler(method: &str, path: &str) -> Option<&'static SpecRoute> {
    let ordinal = method_ordinal(method)?;
    trie().retrieve_all(path).flatten().find_map(|h| h.by_method[ordinal])
}

/// RestController.tryAllHandlers: the matching modes in order; the first
/// path whose handlers take the method wins. Where a mode finds none and no
/// mode allows the method, the answer is OPTIONS or 405 at once.
pub fn route(method: &str, raw_path: &str) -> Routed {
    let ordinal = method_ordinal(method);
    let mut decode = |token: &str| crate::rest::decode_component(token, false).map(|_| ()).map_err(|e| e.reason);
    for mode in ALL_MODES {
        let handlers = match trie().retrieve_with(raw_path, mode, &mut decode) {
            Ok(handlers) => handlers,
            Err(message) => return Routed::BadPath(message, valid_methods(raw_path)),
        };
        if let Some(route) = handlers.and_then(|h| ordinal.and_then(|o| h.by_method[o])) {
            return Routed::Api(route);
        }
        // handleNoHandlerFound
        let valid = valid_methods(raw_path);
        if !valid.contains(&method) {
            if method == "OPTIONS" {
                return Routed::Options(valid);
            }
            if !valid.is_empty() {
                return Routed::NotAllowed(valid);
            }
        }
    }
    Routed::NoHandler
}

/// handleUnsupportedHttpMethod (RestResponse.createSimpleErrorResponse)
/// handleUnsupportedHttpMethod with the exception of a path that does not
/// decode: its message, the allowed methods when there are any
pub fn bad_path(message: &str, valid: &[&str]) -> Response {
    let mut msg = message.to_string();
    if !valid.is_empty() {
        msg.push_str(&format!(", allowed: [{}]", valid.join(", ")));
    }
    let mut r = Response::error_json(405, format!(r#"{{"error":{},"status":405}}"#, crate::json::string(&msg)));
    if !valid.is_empty() {
        r.headers.push(("Allow".into(), valid.join(",")));
    }
    r
}

pub fn method_not_allowed(uri: &str, method: &str, valid: &[&str]) -> Response {
    let msg = format!("Incorrect HTTP method for uri [{uri}] and method [{method}], allowed: [{}]", valid.join(", "));
    let mut r = Response::error_json(405, format!(r#"{{"error":{},"status":405}}"#, crate::json::string(&msg)));
    r.headers.push(("Allow".into(), valid.join(",")));
    r
}

/// handleOptionsRequest: 200, empty text body, Allow when the path exists
pub fn options(valid: &[&str]) -> Response {
    let mut r = Response::json(200, String::new());
    r.headers.push(("content-type".into(), "text/plain; charset=UTF-8".into()));
    if !valid.is_empty() {
        r.headers.push(("Allow".into(), valid.join(",")));
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(method: &str, path: &str) -> &'static str {
        match route(method, path) {
            Routed::Api(r) => r.api,
            other => panic!("{method} {path}: {other:?}"),
        }
    }

    #[test]
    fn requests_reach_the_api_elasticsearch_runs() {
        assert_eq!(api("GET", "/"), "info");
        assert_eq!(api("HEAD", "/"), "ping");
        assert_eq!(api("DELETE", "/"), "indices.delete");
        assert_eq!(api("GET", "/_cat"), "cat.help");
        assert_eq!(api("GET", "/_cat/indices/foo"), "cat.indices");
        assert_eq!(api("GET", "/my-index"), "indices.get");
        assert_eq!(api("HEAD", "/my-index"), "indices.exists");
        assert_eq!(api("PUT", "/my-index"), "indices.create");
        assert_eq!(api("GET", "/_nodes"), "nodes.info");
        assert_eq!(api("GET", "/_search"), "search");
        assert_eq!(api("GET", "/i/_doc/1"), "get");
        assert_eq!(api("PUT", "/i/_create/1"), "create");
        assert_eq!(api("POST", "/i/_update/1"), "update");
        assert_eq!(api("GET", "/i/_mappings"), "indices.get_mapping");
        assert_eq!(api("GET", "/_settings/_settings"), "indices.get_settings");
        assert_eq!(api("POST", "/my-alias/_rollover"), "indices.rollover");
        assert_eq!(api("PUT", "/_inference/completion/x"), "inference.put");
        // the explicit /_cluster/health beats the get-index wildcard
        assert_eq!(api("GET", "/_cluster/health"), "cluster.health");
    }

    #[test]
    fn other_methods_get_405_and_options() {
        assert_eq!(route("PATCH", "/"), Routed::NotAllowed(vec!["GET", "DELETE", "HEAD"]));
        assert_eq!(route("OPTIONS", "/"), Routed::Options(vec!["GET", "DELETE", "HEAD"]));
        assert_eq!(route("DELETE", "/_cluster/health"), Routed::NotAllowed(vec!["GET"]));
        assert_eq!(route("OPTIONS", "/a/b/c/d/e/f"), Routed::Options(vec![]));
        assert_eq!(route("GET", "/a/b/c/d/e/f"), Routed::NoHandler);
        let r = method_not_allowed("/x?pretty", "PATCH", &["GET", "HEAD"]);
        assert_eq!(r.status, 405);
        assert_eq!(r.body, r#"{"error":"Incorrect HTTP method for uri [/x?pretty] and method [PATCH], allowed: [GET, HEAD]","status":405}"#);
        assert!(r.headers.contains(&("Allow".to_string(), "GET,HEAD".to_string())));
    }

    #[test]
    fn tokens_a_wildcard_stands_for_must_decode() {
        let bad = |method: &str, path: &str| match route(method, path) {
            Routed::BadPath(message, valid) => (message, valid),
            other => panic!("{method} {path}: {other:?}"),
        };
        let (message, valid) = bad("GET", "/i%/_search");
        assert_eq!(message, "unterminated escape sequence at end of string: i%");
        assert_eq!(valid, ["GET", "POST"]);
        assert_eq!(bad("GET", "/i%zz/_search").0, "invalid escape sequence `%zz' at index 1 of: i%zz");
        // the explicit-only walk decodes nothing, and a method the path does
        // not allow is answered there
        assert_eq!(route("PATCH", "/i%zz/_search"), Routed::NotAllowed(vec!["GET", "POST"]));
        // a token no wildcard stands for is never decoded
        assert_eq!(route("GET", "/a/b/c/d/e/f%"), Routed::NoHandler);
        assert_eq!(api("GET", "/i%25/_search"), "search");
        let r = bad_path("m", &[]);
        assert_eq!((r.status, r.body.as_str()), (405, r#"{"error":"m","status":405}"#));
        assert!(r.headers.is_empty());
    }
}
