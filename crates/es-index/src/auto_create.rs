// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/action/support/AutoCreateIndex.java
//     (AUTO_CREATE_INDEX_SETTING, AutoCreate, shouldAutoCreate)
//   libs/core/src/main/java/org/elasticsearch/core/Strings.java via
//   server/src/main/java/org/elasticsearch/common/Strings.java (commaDelimitedListToStringArray)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Whether a write to a missing index may create it: `action.auto_create_index`
// is true, false, or a comma-separated list of `+pattern` / `-pattern`
// expressions, the first match deciding. The allow_auto_create of the
// composable template that matches overrides the setting (es-rest
// documents.rs asks it first); system indices (always created) are not
// served by this node. The setting is a node setting and a dynamic cluster
// setting, the cluster's value winning (es-rest Node::auto_create_index).

use crate::errors::EsException;

use crate::glob::glob_match;
use crate::settings::parse_bool_setting as parse_boolean;

/// AutoCreateIndex.AutoCreate: the parsed setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoCreate {
    auto_create_index: bool,
    /// (pattern, include)
    expressions: Vec<(String, bool)>,
    /// toString(): the setting as given
    string: String,
}

impl Default for AutoCreate {
    /// the setting's default, "true"
    fn default() -> Self {
        AutoCreate::parse("true").expect("the default parses")
    }
}

/// Strings.commaDelimitedListToStringArray: every field between commas,
/// empty ones included; nothing for an empty string.
fn comma_delimited(value: &str) -> Vec<&str> {
    if value.is_empty() {
        return Vec::new();
    }
    value.split(',').collect()
}

impl AutoCreate {
    pub fn parse(value: &str) -> Result<AutoCreate, String> {
        let mut expressions = Vec::new();
        let auto_create_index = match parse_boolean(value) {
            Ok(b) => b,
            Err(_) => {
                for pattern in comma_delimited(value) {
                    if pattern.trim().is_empty() {
                        return Err(format!(
                            "Can't parse [{value}] for setting [action.auto_create_index] must be either [true, false, or a comma separated list of index patterns]"
                        ));
                    }
                    let pattern = pattern.trim();
                    let expression = if let Some(rest) = pattern.strip_prefix('-') {
                        if rest.is_empty() {
                            return Err(format!(
                                "Can't parse [{value}] for setting [action.auto_create_index] must contain an index name after [-]"
                            ));
                        }
                        (rest.to_string(), false)
                    } else if let Some(rest) = pattern.strip_prefix('+') {
                        if rest.is_empty() {
                            return Err(format!(
                                "Can't parse [{value}] for setting [action.auto_create_index] must contain an index name after [+]"
                            ));
                        }
                        (rest.to_string(), true)
                    } else {
                        (pattern.to_string(), true)
                    };
                    expressions.push(expression);
                }
                true
            }
        };
        Ok(AutoCreate { auto_create_index, expressions, string: value.to_string() })
    }

    /// shouldAutoCreate for an index that does not exist: Ok when the
    /// setting allows creating it, else the IndexNotFoundException that
    /// fails the writes to it.
    pub fn check(&self, index: &str) -> Result<(), EsException> {
        const KEY: &str = "action.auto_create_index";
        if !self.auto_create_index {
            return Err(not_found_because(index, &format!("[{KEY}] is [false]")));
        }
        if self.expressions.is_empty() {
            return Ok(());
        }
        for (pattern, include) in &self.expressions {
            if glob_match(pattern, index) {
                if *include {
                    return Ok(());
                }
                return Err(not_found_because(
                    index,
                    &format!("[{KEY}] contains [-{pattern}] which forbids automatic creation of the index"),
                ));
            }
        }
        Err(not_found_because(index, &format!("[{KEY}] ([{}]) doesn't match", self.string)))
    }
}

/// IndexNotFoundException(String message, String index)
pub fn not_found_because(index: &str, message: &str) -> EsException {
    EsException::new("index_not_found_exception", format!("no such index [{index}] and {message}"), 404).with_index(index, "_na_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setting_parses_like_elasticsearch() {
        assert!(AutoCreate::default().check("anything").is_ok());
        let off = AutoCreate::parse("false").unwrap();
        assert_eq!(off.check("logs").unwrap_err().reason, "no such index [logs] and [action.auto_create_index] is [false]");
        let p = AutoCreate::parse("+logs-*, -logs-secret*,metrics*").unwrap();
        assert!(p.check("logs-a").is_ok());
        assert!(p.check("metrics1").is_ok());
        // the first matching expression decides
        assert!(p.check("logs-secret").is_ok());
        let q = AutoCreate::parse("-logs-secret*,+logs-*").unwrap();
        assert_eq!(
            q.check("logs-secret1").unwrap_err().reason,
            "no such index [logs-secret1] and [action.auto_create_index] contains [-logs-secret*] which forbids automatic creation of the index"
        );
        assert_eq!(
            q.check("other").unwrap_err().reason,
            "no such index [other] and [action.auto_create_index] ([-logs-secret*,+logs-*]) doesn't match"
        );
        assert_eq!(
            AutoCreate::parse("a,").unwrap_err(),
            "Can't parse [a,] for setting [action.auto_create_index] must be either [true, false, or a comma separated list of index patterns]"
        );
        assert_eq!(
            AutoCreate::parse("-").unwrap_err(),
            "Can't parse [-] for setting [action.auto_create_index] must contain an index name after [-]"
        );
        assert!(AutoCreate::parse("").unwrap().check("x").is_ok());
    }
}
