// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/action/support/IndicesOptions.java
//     (ConcreteTargetOptions, WildcardOptions, GatekeeperOptions, STRICT_EXPAND_OPEN,
//     LENIENT_EXPAND_OPEN, STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED,
//     STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED,
//     fromRequest, fromParameters)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java
//     (nodeBooleanValue, nodeStringArrayValue)
//
// How an index expression resolves: which concrete names may be missing,
// what wildcards expand to, and the per-API gates. Only the four request
// parameters are user-facing; the rest are fixed by each API.
//
// `ignore_throttled` and `expand_wildcards` mixing `none` with other states
// add a deprecation warning.

use es_index::errors::EsException;

use crate::rest::{parse_boolean, RestRequest};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndicesOptions {
    /// ConcreteTargetOptions.allowUnavailableTargets (`ignore_unavailable`)
    pub ignore_unavailable: bool,
    /// WildcardOptions
    pub match_open: bool,
    pub match_closed: bool,
    pub include_hidden: bool,
    /// WildcardOptions.allowEmptyExpressions (`allow_no_indices`)
    pub allow_no_indices: bool,
    /// GatekeeperOptions
    pub allow_alias_to_multiple_indices: bool,
    pub allow_closed_indices: bool,
    pub allow_selectors: bool,
    pub include_failure_indices: bool,
    pub ignore_throttled: bool,
    /// IndexAbstractionOptions.resolveAliases == false
    pub ignore_aliases: bool,
}

impl IndicesOptions {
    /// The options as IndicesOptions.writeIndicesOptions writes them (no
    /// view, dataset or cross-project resolution)
    pub(crate) fn to_wire(self) -> es_transport::search::IndicesOptions {
        es_transport::search::IndicesOptions {
            ignore_unavailable: self.ignore_unavailable,
            allow_no_indices: self.allow_no_indices,
            match_open: self.match_open,
            match_closed: self.match_closed,
            include_hidden: self.include_hidden,
            allow_alias_to_multiple_indices: self.allow_alias_to_multiple_indices,
            allow_closed_indices: self.allow_closed_indices,
            allow_selectors: self.allow_selectors,
            include_failure_indices: self.include_failure_indices,
            ignore_throttled: self.ignore_throttled,
            ignore_aliases: self.ignore_aliases,
            resolve_views: false,
            resolve_datasets: false,
            resolve_cross_project: false,
        }
    }

    /// IndicesOptions.STRICT_EXPAND_OPEN (strictExpandOpen()).
    pub const STRICT_EXPAND_OPEN: IndicesOptions = IndicesOptions {
        ignore_unavailable: false,
        match_open: true,
        match_closed: false,
        include_hidden: false,
        allow_no_indices: true,
        allow_alias_to_multiple_indices: true,
        allow_closed_indices: true,
        allow_selectors: true,
        include_failure_indices: false,
        ignore_throttled: false,
        ignore_aliases: false,
    };

    /// IndicesOptions.STRICT_EXPAND_OPEN_CLOSED_HIDDEN (strictExpandHidden()).
    pub const STRICT_EXPAND_OPEN_CLOSED_HIDDEN: IndicesOptions = IndicesOptions {
        ignore_unavailable: false,
        match_open: true,
        match_closed: true,
        include_hidden: true,
        allow_no_indices: true,
        allow_alias_to_multiple_indices: true,
        allow_closed_indices: true,
        allow_selectors: true,
        include_failure_indices: false,
        ignore_throttled: false,
        ignore_aliases: false,
    };

    /// IndicesOptions.LENIENT_EXPAND_OPEN (lenientExpandOpen()).
    pub const LENIENT_EXPAND_OPEN: IndicesOptions = IndicesOptions {
        ignore_unavailable: true,
        ..IndicesOptions::STRICT_EXPAND_OPEN
    };

    /// IndicesOptions.LENIENT_EXPAND_OPEN_CLOSED (lenientExpand()).
    pub const LENIENT_EXPAND_OPEN_CLOSED: IndicesOptions = IndicesOptions {
        match_closed: true,
        ..IndicesOptions::LENIENT_EXPAND_OPEN
    };

    /// IndicesOptions.LENIENT_EXPAND_OPEN_CLOSED_HIDDEN
    /// (lenientExpandHidden()).
    pub const LENIENT_EXPAND_OPEN_CLOSED_HIDDEN: IndicesOptions = IndicesOptions {
        include_hidden: true,
        ..IndicesOptions::LENIENT_EXPAND_OPEN_CLOSED
    };

    /// IndicesOptions.STRICT_EXPAND_OPEN_FORBID_CLOSED
    /// (BroadcastRequest.DEFAULT_INDICES_OPTIONS).
    pub const STRICT_EXPAND_OPEN_FORBID_CLOSED: IndicesOptions = IndicesOptions {
        allow_closed_indices: false,
        ..IndicesOptions::STRICT_EXPAND_OPEN
    };

    /// IndicesOptions.STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED
    /// (SearchRequest.DEFAULT_INDICES_OPTIONS).
    pub const STRICT_EXPAND_OPEN_FORBID_CLOSED_IGNORE_THROTTLED: IndicesOptions = IndicesOptions {
        allow_closed_indices: false,
        ignore_throttled: true,
        ..IndicesOptions::STRICT_EXPAND_OPEN
    };

    /// IndicesOptions.STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED (single
    /// document requests).
    pub const STRICT_SINGLE_INDEX_NO_EXPAND_FORBID_CLOSED: IndicesOptions = IndicesOptions {
        ignore_unavailable: false,
        match_open: false,
        match_closed: false,
        include_hidden: false,
        allow_no_indices: true,
        allow_alias_to_multiple_indices: false,
        allow_closed_indices: false,
        allow_selectors: false,
        include_failure_indices: false,
        ignore_throttled: false,
        ignore_aliases: false,
    };

    /// expandWildcardExpressions: hidden alone expands nothing.
    pub fn expand_wildcard_expressions(&self) -> bool {
        self.match_open || self.match_closed
    }

    pub fn forbid_closed_indices(&self) -> bool {
        !self.allow_closed_indices
    }

    /// IndicesOptions.fromRequest(request, defaults) -> fromParameters.
    pub fn from_request(req: &RestRequest, defaults: IndicesOptions) -> Result<IndicesOptions, EsException> {
        if req.has_param("ignore_throttled") {
            es_data::header_warning::add_warning(
                "[ignore_throttled] parameter is deprecated because frozen indices have been deprecated. \
                 Consider cold or frozen tiers in place of frozen indices.",
            );
        }
        let expand_wildcards = req.param("expand_wildcards").map(|v| split_string_by_comma(&v));
        let ignore_unavailable = req.param("ignore_unavailable");
        let allow_no_indices = req.param("allow_no_indices");
        let ignore_throttled = req.param("ignore_throttled");
        Self::from_parameters(
            expand_wildcards.as_deref(),
            ignore_unavailable.as_deref(),
            allow_no_indices.as_deref(),
            ignore_throttled.as_deref(),
            defaults,
        )
    }

    /// IndicesOptions.fromParameters: the given values over `defaults`
    /// (the wildcard states as nodeStringArrayValue reads them, the flags
    /// as their text).
    pub fn from_parameters(
        expand_wildcards: Option<&[String]>,
        ignore_unavailable: Option<&str>,
        allow_no_indices: Option<&str>,
        ignore_throttled: Option<&str>,
        defaults: IndicesOptions,
    ) -> Result<IndicesOptions, EsException> {
        if expand_wildcards.is_none() && ignore_unavailable.is_none() && allow_no_indices.is_none() && ignore_throttled.is_none() {
            return Ok(defaults);
        }
        let mut out = defaults;
        // WildcardOptions.parseParameters
        if let Some(states) = expand_wildcards {
            out.expand_states(states)?;
        }
        if let Some(v) = allow_no_indices {
            out.allow_no_indices = node_boolean_value(v, "allow_no_indices")?;
        }
        // GatekeeperOptions.parseParameter
        if let Some(v) = ignore_throttled {
            out.ignore_throttled = node_boolean_value(v, "ignore_throttled")?;
        }
        // ConcreteTargetOptions.fromParameter
        if let Some(v) = ignore_unavailable {
            out.ignore_unavailable = node_boolean_value(v, "ignore_unavailable")?;
        }
        Ok(out)
    }

    /// WildcardOptions.Builder.matchNone + expandStates.
    fn expand_states(&mut self, states: &[String]) -> Result<(), EsException> {
        self.match_none();
        for state in states {
            match state.as_str() {
                "open" => self.match_open = true,
                "closed" => self.match_closed = true,
                "hidden" => self.include_hidden = true,
                "all" => {
                    self.match_open = true;
                    self.match_closed = true;
                    self.include_hidden = true;
                }
                "none" => {
                    self.match_none();
                    if states.len() > 1 {
                        es_data::header_warning::add_warning(
                            "Combining the value 'none' with other options is deprecated because it is order sensitive. \
                             Please revise the expression to work without the 'none' option or only use 'none'.",
                        );
                    }
                }
                other => return Err(EsException::illegal_argument(format!("No valid expand wildcard value [{other}]"))),
            }
        }
        Ok(())
    }

    fn match_none(&mut self) {
        self.match_open = false;
        self.match_closed = false;
        self.include_hidden = false;
    }
}

/// XContentMapValues.nodeBooleanValue(node, name): Booleans.parseBoolean
/// (no empty-means-true rule), wrapped with the parameter's name.
pub fn node_boolean_value(value: &str, name: &str) -> Result<bool, EsException> {
    parse_boolean(value)
        .map_err(|cause| EsException::illegal_argument(format!("Could not convert [{name}] to boolean")).with_cause(cause))
}

/// Strings.splitStringByCommaToArray: String.split(","), which keeps
/// leading and inner empty strings and drops trailing ones; no trimming.
pub fn split_string_by_comma(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = s.split(',').map(str::to_string).collect();
    while parts.last().is_some_and(String::is_empty) {
        parts.pop();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comma_split_follows_java_string_split() {
        assert_eq!(split_string_by_comma(""), Vec::<String>::new());
        assert_eq!(split_string_by_comma(","), Vec::<String>::new());
        assert_eq!(split_string_by_comma("a,,b,"), ["a", "", "b"]);
        assert_eq!(split_string_by_comma(",a"), ["", "a"]);
        assert_eq!(split_string_by_comma(" a"), [" a"]);
    }

    #[test]
    fn boolean_errors_name_the_parameter() {
        let e = node_boolean_value("", "ignore_unavailable").unwrap_err();
        assert_eq!(e.reason, "Could not convert [ignore_unavailable] to boolean");
        assert_eq!(e.caused_by.unwrap().reason, "Failed to parse value [] as only [true] or [false] are allowed.");
    }
}
