// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/cluster/RestReloadSecureSettingsAction.java
//   action/admin/cluster/node/reload/TransportNodesReloadSecureSettingsAction.java
//     (resolveRequest, nodeOperation, failsafeSha256Digest,
//     failsafeLastModifiedTime)
//   action/admin/cluster/node/reload/NodesReloadSecureSettingsRequest.java
//     (hasPassword)
//   action/admin/cluster/node/reload/NodesReloadSecureSettingsResponse.java
//     (toXContent)
//   rest/action/RestActions.java (buildNodesHeader)
//
// POST /_nodes/reload_secure_settings and /_nodes/{nodeId}/reload_secure_settings:
// each selected node reads its keystore again, decrypts it with the
// password of the request (none: the empty password), validates its
// secure settings and hands them to its reloadable plugins - this node
// has none: the repository and discovery plugins that reload their
// clients are not ported. A node's failure is its `reload_exception`, not
// the request's.

use std::path::Path;

use es_data::keystore::{self, KeyStore, KeystoreException};
use es_index::errors::EsException;

use crate::action::Node;
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, unknown_field, xcp, Cursor, Kind};
use crate::http::Response;
use crate::json::string;
use crate::rest::{exception_fields, RestRequest};
use crate::search_params::content_or_source_param;

const PARSER: &str = "reload_secure_settings";
const FIELDS: [&str; 1] = ["secure_settings_password"];

/// RestReloadSecureSettingsAction.PARSER: `secure_settings_password`, a
/// string.
fn parse_password(c: &mut Cursor) -> Result<Option<String>, EsException> {
    expect_start_object(c, PARSER)?;
    let mut password = None;
    let mut field: Option<(String, (usize, usize))> = None;
    loop {
        let Some(t) = c.next() else { break };
        let (tk, text, loc) = (t.kind, t.text.clone(), t.loc);
        match tk {
            Kind::EndObject => break,
            Kind::FieldName => field = Some((text.unwrap_or_default(), loc)),
            _ => {
                let Some((name, name_loc)) = field.take() else {
                    return Err(xcp(loc, format!("[{PARSER}] no field found")));
                };
                if !FIELDS.contains(&name.as_str()) {
                    return Err(xcp(name_loc, unknown_field(PARSER, &name, &FIELDS)));
                }
                if tk != Kind::String {
                    return Err(xcp(loc, format!("[{PARSER}] {name} doesn't support values of type: {}", tk.name())));
                }
                password = Some(c.text()?);
            }
        }
    }
    Ok(password)
}

/// Strings.splitStringByCommaToArray: String.split(","), trailing empty
/// strings dropped.
fn split_by_comma(s: &str) -> Vec<String> {
    let mut parts: Vec<String> = s.split(',').map(str::to_string).collect();
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

/// A keystore failure as the throwable it is.
fn to_es(e: &KeystoreException) -> EsException {
    let mut out = EsException::java(&e.error_type, e.reason.clone().unwrap_or_default());
    out.null_reason = e.reason.is_none();
    out.caused_by = e.cause.as_deref().map(|c| Box::new(to_es(c)));
    out
}

/// What a node answers: its failure, or its keystore's settings, path,
/// digest and modification time.
enum NodeResult {
    Failed(EsException),
    Reloaded { names: Vec<String>, path: String, digest: Option<String>, modified_millis: Option<i64> },
}

/// TransportNodesReloadSecureSettingsAction.nodeOperation.
fn node_operation(password: Option<&str>) -> NodeResult {
    let Some(env) = es_data::environment::installed() else {
        return NodeResult::Failed(EsException::not_supported(
            "[nodes.reload_secure_settings] needs the node's config directory, and this node was started without \
             path.home or ES_PATH_CONF",
        ));
    };
    let config = env.config_dir();
    let mut ks = match KeyStore::load(config) {
        Ok(Some(ks)) => ks,
        Ok(None) => return NodeResult::Failed(EsException::java("illegal_state_exception", "Keystore is missing")),
        Err(e) => return NodeResult::Failed(to_es(&e)),
    };
    // the empty password when the request has none (pre-7.3 behaviour)
    if let Err(e) = ks.decrypt(password.unwrap_or("")) {
        return NodeResult::Failed(to_es(&e));
    }
    // clusterSettings.validate(settingsWithKeystore, true): the first
    // failure, the others suppressed; here the secure settings this node
    // does not serve (D-0134)
    let mut failures = keystore::unsupported_secure_settings(&ks).into_iter().map(|k| EsException::not_supported(keystore::unsupported_message(k)));
    if let Some(mut first) = failures.next() {
        first.suppressed = failures.collect();
        return NodeResult::Failed(first);
    }
    let path = keystore::keystore_path(config);
    NodeResult::Reloaded {
        names: ks.setting_names().into_iter().map(str::to_string).collect(),
        path: path.display().to_string(),
        digest: failsafe_sha256_digest(&path),
        modified_millis: failsafe_last_modified_time(&path),
    }
}

/// The keystore file's SHA-256 in hex; None when it cannot be read.
fn failsafe_sha256_digest(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let digest = es_data::digest::sha256(&[&bytes]);
    Some(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// The keystore file's last modification, in milliseconds since the epoch.
fn failsafe_last_modified_time(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i64,
        Err(e) => -(e.duration().as_millis() as i64),
    })
}

/// XContentBuilder.timestampValue of an Instant: strict_date_optional_time_nanos in UTC.
fn instant(millis: i64) -> Result<String, EsException> {
    let formatter = es_data::date::DateFormatter::for_pattern("strict_date_optional_time_nanos")
        .map_err(|e| EsException::internal(format!("{e:?}")))?;
    formatter
        .format_instant(millis.div_euclid(1000), millis.rem_euclid(1000) * 1_000_000)
        .map_err(EsException::internal)
}

/// RestReloadSecureSettingsAction.prepareRequest, then the nodes' operations.
pub(crate) fn reload_secure_settings(node: &Node, r: &RestRequest) -> Result<Response, EsException> {
    let node_ids = r.param("nodeId").map(|s| split_by_comma(&s)).unwrap_or_default();
    r.param_as_time("timeout")?;
    // withContentOrSourceParamParserOrNull
    let mut password = None;
    if r.has_content() || r.has_param("source") {
        let body = content_or_source_param(r)?;
        if !body.is_empty() {
            let root = es_data::json::parse_prefix(&body).map_err(body_parse_error)?.0;
            password = parse_password(&mut Cursor::new(&root))?;
        }
    }
    r.finish_prepare()?;
    // resolveRequest: a password goes to the local node alone unless the
    // transport layer has TLS (it has none here)
    let selected = crate::nodes_info::resolve_nodes(&node.local, &node_ids)?;
    let has_password = password.as_deref().is_some_and(|p| !p.is_empty());
    if has_password && !selected {
        return Err(EsException::new(
            "exception",
            "Secure settings cannot be updated cluster wide when TLS for the transport layer is not enabled. Enable TLS \
             or use the API with a `_local` filter on each node.",
            500,
        ));
    }
    let mut nodes = Vec::new();
    if selected {
        let mut fields = vec![format!(r#""name":{}"#, string(&node.local.name))];
        match node_operation(password.as_deref()) {
            NodeResult::Failed(e) => fields.push(format!(r#""reload_exception":{{{}}}"#, exception_fields(&e, false))),
            NodeResult::Reloaded { names, path, digest, modified_millis } => {
                let names: Vec<String> = names.iter().map(|n| string(n)).collect();
                fields.push(format!(r#""secure_setting_names":[{}]"#, names.join(",")));
                fields.push(format!(r#""keystore_path":{}"#, string(&path)));
                if let Some(d) = digest {
                    fields.push(format!(r#""keystore_digest":{}"#, string(&d)));
                }
                if let Some(m) = modified_millis {
                    fields.push(format!(r#""keystore_last_modified_time":{}"#, string(&instant(m)?)));
                }
            }
        }
        nodes.push(format!("{}:{{{}}}", string(&node.local.id), fields.join(",")));
    }
    let n = nodes.len();
    Ok(Response::json(
        200,
        format!(
            r#"{{"_nodes":{{"total":{n},"successful":{n},"failed":0}},"cluster_name":{},"nodes":{{{}}}}}"#,
            string(&node.settings.cluster_name),
            nodes.join(",")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_ids_split_as_java_splits() {
        assert_eq!(split_by_comma("a,,b,,"), vec!["a", "", "b"]);
        assert!(split_by_comma("").is_empty());
    }

    #[test]
    fn instants_print_with_milliseconds() {
        assert_eq!(instant(1_797_364_065_616).unwrap(), "2026-12-15T19:47:45.616Z");
        assert_eq!(instant(1_797_364_065_000).unwrap(), "2026-12-15T19:47:45.000Z");
    }
}
