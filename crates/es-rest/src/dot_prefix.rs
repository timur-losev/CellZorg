// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/dot-prefix-validation/src/main/java/org/elasticsearch/validation/DotPrefixValidator.java
//   modules/dot-prefix-validation/src/main/java/org/elasticsearch/validation/CreateIndexDotValidator.java
//   modules/dot-prefix-validation/src/main/java/org/elasticsearch/validation/AutoCreateDotValidator.java
//   modules/dot-prefix-validation/src/main/java/org/elasticsearch/validation/IndexTemplateDotValidator.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The dot-prefix validation module: an action filter on create index,
// auto-create and composable index template puts. A name (or pattern)
// that starts with a dot, outside the system indices and the ignored
// names and patterns, is a deprecation warning unless the request is
// internal. The node runs as a stateful node with the module enabled:
// `cluster.indices.validate_dot_prefixes` and
// `cluster.indices.validate_ignored_dot_patterns` keep their defaults (a
// node or cluster setting naming them is refused as unsupported).
//
// JVM artifact: isInternalRequest reads the ThreadContext; the request's
// X-elastic-product-origin header is kept in a thread-local for the
// request's thread instead.

use std::cell::Cell;
use std::sync::OnceLock;

use core_codec_lucene::java_hash::hash_map_order;
use regex::Regex;

use crate::rest::RestRequest;

thread_local! {
    static PRODUCT_ORIGIN: Cell<bool> = const { Cell::new(false) };
}

/// The request's X-elastic-product-origin header has text
/// (Strings.hasText); set for each request before it is handled.
pub(crate) fn set_product_origin(has_text: bool) {
    PRODUCT_ORIGIN.with(|p| p.set(has_text));
}

/// IGNORED_INDEX_NAMES
const IGNORED_INDEX_NAMES: [&str; 3] = [".elastic-connectors-v1", ".elastic-connectors-sync-jobs-v1", ".ml-state"];

/// IGNORED_INDEX_PATTERNS_SETTING's default (java.util.regex patterns,
/// matched against the whole name)
const IGNORED_INDEX_PATTERNS: [&str; 22] = [
    r"\.ml-anomalies-.*",
    r"\.ml-annotations-\d+",
    r"\.ml-notifications-.*",
    r"\.ml-state.*",
    r"\.ml-stats-.*",
    r"\.slo-observability\.sli-v\d+.*",
    r"\.slo-observability\.summary-v\d+.*",
    r"\.evaluation-.*",
    r"\.entities\.v\d+\..*",
    r"\.ai-index-.*",
    r"\.monitoring-es-8-.*",
    r"\.monitoring-logstash-8-.*",
    r"\.monitoring-kibana-8-.*",
    r"\.monitoring-beats-8-.*",
    r"\.monitoring-ent-search-8-.*",
    r"\.fleet-fileds-fromhost-data-.*",
    r"\.fleet-fileds-fromhost-meta-.*",
    r"\.fleet-fileds-tohost-data-.*",
    r"\.fleet-fileds-tohost-meta-.*",
    r"\.kibana-reporting.*",
    r"\.slm-history-7.*",
    r"\.search-acl-filter-.*",
];

/// The ignored patterns as Matcher.matches applies them: anchored at both
/// ends, `\d` an ASCII digit as in java.util.regex.
fn ignored_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        IGNORED_INDEX_PATTERNS
            .iter()
            .map(|p| Regex::new(&format!("^(?:{})$", p.replace(r"\d", "[0-9]"))).expect("a default pattern compiles"))
            .collect()
    })
}

/// isInternalRequest: an internal origin or the product origin header.
/// (No security here: no operator privilege category.)
fn is_internal_request(req: Option<&RestRequest>) -> bool {
    req.is_some_and(|r| r.origin.is_some()) || PRODUCT_ORIGIN.with(Cell::get)
}

/// CreateIndexDotValidator and AutoCreateDotValidator: the request's index.
pub(crate) fn validate_index(req: Option<&RestRequest>, index: &str) {
    validate_indices(req, &[index]);
}

/// IndexTemplateDotValidator: the template's index patterns, as the
/// java.util.HashSet of them iterates.
pub(crate) fn validate_template_patterns(req: Option<&RestRequest>, patterns: &[String]) {
    let mut distinct: Vec<&str> = Vec::new();
    for p in patterns {
        if !distinct.contains(&p.as_str()) {
            distinct.push(p);
        }
    }
    let ordered: Vec<&str> = hash_map_order(&distinct).into_iter().map(|i| distinct[i]).collect();
    validate_indices(req, &ordered);
}

/// DotPrefixValidator.validateIndices (stateful: a warning, never an error)
fn validate_indices(req: Option<&RestRequest>, indices: &[&str]) {
    if is_internal_request(req) {
        return;
    }
    for index in indices {
        if index.is_empty() || first_char(index) != Some('.') {
            continue;
        }
        let stripped = strip_date_math(index);
        if IGNORED_INDEX_NAMES.contains(&stripped) || crate::features::is_system_name(stripped) {
            continue;
        }
        if ignored_patterns().iter().any(|p| p.is_match(stripped)) {
            continue;
        }
        es_data::header_warning::add_warning(&format!(
            "Index [{index}] name begins with a dot (.), which is deprecated, and will not be allowed in a future Elasticsearch version."
        ));
    }
}

/// getFirstChar: past a leading `<` of date math when something follows it
fn first_char(index: &str) -> Option<char> {
    let mut chars = index.chars();
    let c = chars.next()?;
    if c == '<' {
        if let Some(next) = chars.next() {
            return Some(next);
        }
    }
    Some(c)
}

/// stripDateMath: `<...>` loses its brackets
fn strip_date_math(index: &str) -> &str {
    if index.starts_with('<') && index.len() >= 2 && index.ends_with('>') {
        &index[1..index.len() - 1]
    } else {
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn warned(f: impl FnOnce()) -> Vec<String> {
        let _ = es_data::header_warning::take_warnings();
        f();
        es_data::header_warning::take_warnings()
    }

    #[test]
    fn dot_names_warn_unless_ignored_or_system() {
        set_product_origin(false);
        assert_eq!(warned(|| validate_index(None, ".zz")).len(), 1);
        assert!(warned(|| validate_index(None, "<.zz-{now/d}>"))[0].contains("Index [<.zz-{now/d}>] name begins with a dot"));
        assert!(warned(|| validate_index(None, "zz")).is_empty());
        assert!(warned(|| validate_index(None, ".ml-state")).is_empty());
        assert!(warned(|| validate_index(None, ".ml-annotations-6")).is_empty());
        assert_eq!(warned(|| validate_index(None, ".ml-annotations-x")).len(), 1);
        assert!(warned(|| validate_index(None, ".synonyms-2")).is_empty());
        set_product_origin(true);
        assert!(warned(|| validate_index(None, ".zz")).is_empty());
        set_product_origin(false);
    }
}
