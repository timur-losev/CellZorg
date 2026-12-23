// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   rest/action/admin/indices/RestGetIndicesAction.java (prepareRequest, responseParams)
//   action/admin/indices/get/GetIndexRequest.java (Feature.fromRequest)
//   action/admin/indices/get/TransportGetIndexAction.java (localClusterStateOperation)
//   action/admin/indices/get/GetIndexResponse.java (sorted names, toXContentChunked)
//   rest/action/admin/indices/RestGetMappingAction.java
//   action/admin/indices/mapping/get/TransportGetMappingsAction.java
//   action/admin/indices/mapping/get/GetMappingsResponse.java (toXContentChunked)
//   cluster/metadata/MappingMetadata.java (sourceAsMap)
//   rest/action/admin/indices/RestGetSettingsAction.java
//   action/admin/indices/settings/get/TransportGetSettingsAction.java
//   action/admin/indices/settings/get/GetSettingsResponse.java (toXContentChunked)
//   rest/RestUtils.java (consumeDeprecatedLocalParameter)
//   rest/RestRequest.java (paramAsStringArrayOrEmptyIfAll)
//
// GET /{index}, GET /_mapping[s], GET /{index}/_mapping[s], GET /_settings
// [/{name}], GET /{index}/_settings[/{name}].
//
// Response map orders: get index sorts its names. Get settings fills a
// java.util.HashMap sized for the indices (modelled here, names inserted in
// resolution order). Get mapping fills an HPPC map whose iteration order
// depends on per-JVM hashes in Elasticsearch (the same request can come back
// in different orders), so names come in resolution order here.
//
// `include_defaults=true` adds the registered settings an index does not
// hold with their defaults (IndexScopedSettings.diff over the index's
// settings: es_index::setting_defaults); x-pack plugins' settings are not
// registered here (DIVERGENCES).

use core_codec_lucene::java_hash::JavaHashSet;
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use serde_json::Value;

use crate::action::Node;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::{string, value as json_value};
use crate::resolver::{concrete_index_names, data_stream_of, IndexMeta, Project};
use crate::rest::{parse_boolean, RestRequest};
use crate::settings_xcontent::{add_human_readable, remove_filtered, retain_matching, to_xcontent, Settings};

/// IndexSettings.RETAINS_UNMAPPED_FIELDS_SETTING: a Property.Filtered
/// setting, which no settings API returns.
const RETAINS_UNMAPPED_FIELDS: &str = "index.mapping.retains_unmapped_fields";

/// RestUtils.consumeDeprecatedLocalParameter: validated, no effect (its
/// deprecation warning header is DIVERGENCES D-0006).
fn consume_deprecated_local(req: &RestRequest) -> Result<(), EsException> {
    if req.has_param("local") {
        req.param_as_bool("local", false)?;
    }
    Ok(())
}

/// GetIndexRequest.Feature
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Feature {
    Aliases,
    Mappings,
    Settings,
}

/// Feature.fromRequest
fn features_from_request(req: &RestRequest) -> Result<Vec<Feature>, EsException> {
    let Some(value) = req.param("features") else {
        return Ok(vec![Feature::Aliases, Feature::Mappings, Feature::Settings]);
    };
    // String.split(","): without a comma the string itself, else the
    // pieces with trailing empty strings dropped (",".split is empty)
    let names: Vec<&str> = if value.contains(',') {
        let mut parts: Vec<&str> = value.split(',').collect();
        while parts.last() == Some(&"") {
            parts.pop();
        }
        parts
    } else {
        vec![value.as_str()]
    };
    let mut features = Vec::new();
    let mut invalid = Vec::new();
    for n in names {
        // Feature.valueOf(name.toUpperCase(Locale.ROOT))
        match n.to_uppercase().as_str() {
            "ALIASES" => features.push(Feature::Aliases),
            "MAPPINGS" => features.push(Feature::Mappings),
            "SETTINGS" => features.push(Feature::Settings),
            _ => invalid.push(n),
        }
    }
    if !invalid.is_empty() {
        return Err(EsException::illegal_argument(format!("Invalid features specified [{}]", invalid.join(","))));
    }
    Ok(features)
}

/// MappingMetadata.sourceAsMap: the mapping without its type wrapper.
fn mapping_as_map(meta: &IndexMeta) -> String {
    match &meta.mapping {
        Some(Value::Object(root)) if root.len() == 1 => json_value(root.values().next().expect("one entry")),
        Some(other) => json_value(other),
        None => "{}".into(),
    }
}

/// The settings an index API returns: the index's settings without the
/// filtered setting.
fn returned_settings(meta: &IndexMeta) -> Settings {
    let mut s = meta.settings.clone();
    s.remove(RETAINS_UNMAPPED_FIELDS);
    s
}

/// Arrays.sort on String[]: UTF-16 code unit order.
fn utf16_sort(names: &mut [String]) {
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
}

/// IndexScopedSettings.diff(index settings, Settings.EMPTY) through the
/// SettingsFilter: the registered settings the index does not hold.
fn default_settings(settings: &Settings) -> Settings {
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
    es_index::setting_defaults::index_defaults(settings, processors)
}

/// RestGetIndicesAction (GET and HEAD /{index}).
pub fn get_index(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN)?;
    consume_deprecated_local(req)?;
    let human = req.param_as_bool("human", false)?;
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let features = features_from_request(req)?;
    // responseParams = Settings.FORMAT_PARAMS: read while the response
    // renders, not validated before
    let flat_settings = req.param("flat_settings");
    let settings_filter = req.param("settings_filter");
    req.finish_prepare()?;

    let project = Project::from_node(node)?;
    let mut names = concrete_index_names(&project, options, true, &expressions)?;
    // TransportGetIndexAction.checkBlock
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    utf16_sort(&mut names);
    let (aliases, mappings, settings) =
        (features.contains(&Feature::Aliases), features.contains(&Feature::Mappings), features.contains(&Feature::Settings));

    // Settings.toXContent reads flat_settings with paramAsBoolean while the
    // first index is encoded; a bad value fails that chunk and the HTTP
    // layer drops the connection without a response
    let flat = match flat_settings.as_deref() {
        None => false,
        Some("") => true,
        Some(v) => match parse_boolean(v) {
            Ok(b) => b,
            Err(_) if settings && !names.is_empty() => return Ok(Response::close_without_reply()),
            Err(_) => false,
        },
    };
    let filter_patterns: Vec<String> = settings_filter
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(|p| p.split(',').map(str::to_string).collect())
        .unwrap_or_default();

    let mut out = Vec::new();
    for name in &names {
        let meta = &project.indices[name];
        // ProjectMetadata.findAllAliases: by alias name
        let alias_fields: Vec<String> = if aliases {
            meta.aliases.iter().map(|(a, am)| crate::aliases::alias_xcontent(a, am)).collect()
        } else {
            Vec::new()
        };
        let mut body = format!(r#"{}:{{"aliases":{{{}}}"#, string(name), alias_fields.join(","));
        body.push_str(r#","mappings":"#);
        body.push_str(&if mappings { mapping_as_map(meta) } else { "{}".into() });
        body.push_str(r#","settings":{"#);
        if settings {
            let mut s = returned_settings(meta);
            if human {
                s = add_human_readable(&s);
            }
            // TransportGetIndexAction: the defaults of the settings returned
            // (the filtered and human readable ones included)
            let mut defaults = if include_defaults { default_settings(&s) } else { Settings::new() };
            if !filter_patterns.is_empty() {
                s = remove_filtered(&s, &filter_patterns);
                defaults = remove_filtered(&defaults, &filter_patterns);
            }
            body.push_str(&to_xcontent(&s, flat));
            body.push('}');
            // GetIndexResponse: a defaults object when it holds any
            if !defaults.is_empty() {
                body.push_str(&format!(r#","defaults":{{{}}}"#, to_xcontent(&defaults, flat)));
            }
        } else {
            body.push('}');
        }
        if let Some(ds) = data_stream_of(&project, name) {
            body.push_str(&format!(r#","data_stream":{}"#, string(ds)));
        }
        body.push('}');
        out.push(body);
    }
    Ok(Response::json(200, format!("{{{}}}", out.join(","))))
}

/// RestGetMappingAction.
pub fn get_mapping(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let _master_timeout = req.param_as_time("master_timeout")?;
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN)?;
    consume_deprecated_local(req)?;
    req.finish_prepare()?;

    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, &expressions)?;
    // TransportGetMappingsAction.checkBlock
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    let out: Vec<String> = names
        .iter()
        .map(|name| format!(r#"{}:{{"mappings":{}}}"#, string(name), mapping_as_map(&project.indices[name])))
        .collect();
    Ok(Response::json(200, format!("{{{}}}", out.join(","))))
}

/// RestGetSettingsAction.
pub fn get_settings(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // paramAsStringArrayOrEmptyIfAll("name")
    let names_filter = match req.param("name") {
        None => Vec::new(),
        Some(v) => {
            let parts = split_string_by_comma(&v);
            if parts.is_empty() || (parts.len() == 1 && (parts[0] == "_all" || parts[0] == "*")) {
                Vec::new()
            } else {
                parts
            }
        }
    };
    let include_defaults = req.param_as_bool("include_defaults", false)?;
    let flat = req.param_as_bool("flat_settings", false)?;
    let _master_timeout = req.param_as_time("master_timeout")?;
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN)?;
    // humanReadable(request.hasParam("human")): present means human, even
    // human=false
    let human = req.has_param("human");
    consume_deprecated_local(req)?;
    req.finish_prepare()?;

    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, options, true, &expressions)?;
    // TransportGetSettingsAction.checkBlock
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    // Maps.newHashMapWithExpectedSize(concreteIndices.length)
    let expected = names.len();
    let capacity = if expected < 2 { expected + 1 } else { (expected as f64 / 0.75 + 1.0) as usize };
    let mut order = JavaHashSet::with_capacity(capacity);
    let mut by_name = std::collections::HashMap::new();
    let mut defaults_by_name = std::collections::HashMap::new();
    for name in &names {
        let meta = &project.indices[name];
        let mut s = returned_settings(meta);
        if human {
            s = add_human_readable(&s);
        }
        if !names_filter.is_empty() {
            s = retain_matching(&s, &names_filter);
        }
        // the defaults over the index's own settings (not the filtered or
        // human readable ones), then filtered by name
        if include_defaults {
            let mut d = default_settings(&meta.settings);
            if !names_filter.is_empty() {
                d = retain_matching(&d, &names_filter);
            }
            defaults_by_name.insert(name.clone(), d);
        }
        order.insert(name);
        by_name.insert(name.clone(), s);
    }
    // without defaults, indices whose (filtered) settings are empty are
    // left out; with them, every index has both objects
    let out: Vec<String> = order
        .iter()
        .filter(|n| include_defaults || !by_name[*n].is_empty())
        .map(|n| {
            let mut body = format!(r#"{}:{{"settings":{{{}}}"#, string(n), to_xcontent(&by_name[n], flat));
            if let Some(d) = defaults_by_name.get(&n.to_string()) {
                body.push_str(&format!(r#","defaults":{{{}}}"#, to_xcontent(d, flat)));
            }
            body.push('}');
            body
        })
        .collect();
    Ok(Response::json(200, format!("{{{}}}", out.join(","))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Request;

    fn req(uri: &str) -> RestRequest {
        RestRequest::from_http(Request { method: "GET".into(), raw_uri: uri.into(), headers: vec![], body: vec![] }).unwrap()
    }

    #[test]
    fn features_parse_like_elasticsearch() {
        let f = features_from_request(&req("/x?features=Mappings,settings")).unwrap();
        assert!(f == vec![Feature::Mappings, Feature::Settings]);
        let e = features_from_request(&req("/x?features=bogus,x")).unwrap_err();
        assert_eq!(e.reason, "Invalid features specified [bogus,x]");
        // "".split(",") is [""]: an invalid feature named ""
        let e = features_from_request(&req("/x?features=")).unwrap_err();
        assert_eq!(e.reason, "Invalid features specified []");
        assert!(features_from_request(&req("/x?features=,")).unwrap().is_empty());
    }
}
