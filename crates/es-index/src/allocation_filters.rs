// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/node/DiscoveryNodeFilters.java (validateIpValue, buildFromKeyValues, match, matchByIP,
//     trimTier, toString), common/settings/Settings.java (getAsList)
//   cluster/routing/allocation/decider/FilterAllocationDecider.java (shouldIndexFilter)
//   cluster/metadata/IndexMetadata.java (INDEX_ROUTING_REQUIRE/INCLUDE/EXCLUDE_GROUP_SETTING)
//   common/network/InetAddresses.java (getIpOrHost)
//
// The index allocation filters: index.routing.allocation.require.*,
// include.* and exclude.* name node attributes (or _id, _name, _host,
// _ip, _host_ip, _publish_ip) and the values a node must, may or must
// not have. On this single node a filter decides whether the primaries of
// a new index can be assigned at all; a started copy whose filters change
// stays where it is (FilterAllocationDecider.canRemain says NO, and there
// is no other node to move it to).

use std::collections::BTreeMap;
use std::net::IpAddr;

use es_codec::index_metadata::SettingValue;

use crate::errors::EsException;

pub const INDEX_ROUTING_REQUIRE_GROUP_PREFIX: &str = "index.routing.allocation.require";
pub const INDEX_ROUTING_INCLUDE_GROUP_PREFIX: &str = "index.routing.allocation.include";
pub const INDEX_ROUTING_EXCLUDE_GROUP_PREFIX: &str = "index.routing.allocation.exclude";

/// The node a filter is matched against (DiscoveryNode's id, name, host,
/// addresses and attributes).
#[derive(Debug, Clone, Default)]
pub struct NodeView {
    pub id: String,
    pub name: String,
    pub host_name: String,
    pub host_address: String,
    /// the publish address's IP, formatted (NetworkAddress.format)
    pub publish_address: String,
    pub attributes: BTreeMap<String, String>,
}

/// Whether `key` is one of the three filter groups' settings: the prefix
/// and a non-empty attribute after it.
pub fn is_filter_setting(key: &str) -> bool {
    [INDEX_ROUTING_REQUIRE_GROUP_PREFIX, INDEX_ROUTING_INCLUDE_GROUP_PREFIX, INDEX_ROUTING_EXCLUDE_GROUP_PREFIX]
        .iter()
        .any(|p| key.strip_prefix(p).and_then(|r| r.strip_prefix('.')).is_some_and(|attr| !attr.is_empty()))
}

/// Settings.getAsList of a group's value: a list as given, a string
/// split at commas (Strings.splitStringByCommaToArray: the tokens trimmed,
/// empty ones dropped).
pub fn list_value(value: &SettingValue) -> Vec<String> {
    match value {
        SettingValue::List(l) => l.clone(),
        SettingValue::Str(s) => s.split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect(),
    }
}

/// DiscoveryNodeFilters.validateIpValue
pub fn validate_ip_value(key: &str, values: &[String]) -> Result<(), EsException> {
    if key.ends_with("._ip") || key.ends_with("._host_ip") || key.ends_with("_publish_ip") {
        for value in values {
            if !es_data::glob::is_simple_match_pattern(value) && value.parse::<IpAddr>().is_err() {
                return Err(EsException::illegal_argument(format!("invalid IP address [{value}] for [{key}]")));
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpType {
    And,
    Or,
}

/// DiscoveryNodeFilters over one group, `_tier_preference` trimmed
/// (trimTier); None when no filter is left.
struct Filters {
    op: OpType,
    filters: Vec<(String, Vec<String>)>,
}

impl Filters {
    fn of(settings: &BTreeMap<String, SettingValue>, prefix: &str, op: OpType) -> Option<Filters> {
        let filters: Vec<(String, Vec<String>)> = settings
            .iter()
            .filter_map(|(k, v)| {
                let attr = k.strip_prefix(prefix)?.strip_prefix('.')?;
                let values = list_value(v);
                (!attr.is_empty() && !values.is_empty() && attr != "_tier_preference").then(|| (attr.to_string(), values))
            })
            .collect();
        (!filters.is_empty()).then_some(Filters { op, filters })
    }

    /// DiscoveryNodeFilters.match
    fn matches(&self, node: &NodeView) -> bool {
        let (and, or) = (self.op == OpType::And, self.op == OpType::Or);
        for (attr, values) in &self.filters {
            let ip_match = |host_ip: Option<&str>, publish_ip: Option<&str>| {
                values.iter().any(|v| {
                    let value = ip_or_host(v);
                    host_ip.is_some_and(|h| simple_match(&value, h)) || publish_ip.is_some_and(|p| simple_match(&value, p))
                })
            };
            let ip = match attr.as_str() {
                "_ip" => Some(ip_match(Some(&node.host_address), Some(&node.publish_address))),
                "_host_ip" => Some(ip_match(Some(&node.host_address), None)),
                "_publish_ip" => Some(ip_match(Some(&node.publish_address), None)),
                _ => None,
            };
            if let Some(matched) = ip {
                if and && !matched {
                    return false;
                }
                if or && matched {
                    return true;
                }
                continue;
            }
            let each = |hit: &dyn Fn(&str) -> bool| -> Option<bool> {
                for value in values {
                    if hit(value) {
                        if or {
                            return Some(true);
                        }
                    } else if and {
                        return Some(false);
                    }
                }
                None
            };
            let decided = match attr.as_str() {
                "_host" => each(&|v| simple_match(v, &node.host_name) || simple_match(v, &node.host_address)),
                "_id" => each(&|v| v == node.id),
                "_name" | "name" => each(&|v| simple_match(v, &node.name)),
                other => match node.attributes.get(other) {
                    None if and => return false,
                    None => continue,
                    Some(value) => each(&|v| simple_match(v, value)),
                },
            };
            if let Some(result) = decided {
                return result;
            }
        }
        and
    }
}

fn simple_match(pattern: &str, s: &str) -> bool {
    es_data::glob::simple_match_any(&[pattern.to_string()], s)
}

/// InetAddresses.getIpOrHost: an address in its canonical form, else the
/// value as given
fn ip_or_host(value: &str) -> String {
    match value.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => v4.to_string(),
        Ok(IpAddr::V6(v6)) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => v6.to_string(),
        },
        Err(_) => value.to_string(),
    }
}

/// FilterAllocationDecider.shouldIndexFilter: why the index's filters
/// keep its copies off `node` (the decision's explanation), None when
/// they allow it.
pub fn index_filter_refusal(settings: &BTreeMap<String, SettingValue>, node: &NodeView) -> Option<String> {
    // DiscoveryNodeFilters.toString: the values joined by the operation,
    // the attributes by commas (Map.copyOf's order is salted per JVM:
    // sorted here)
    let render = |f: &Filters| {
        let op = match f.op {
            OpType::And => " AND ",
            OpType::Or => " OR ",
        };
        let parts: Vec<String> = f.filters.iter().map(|(k, v)| format!("{k}:\"{}\"", v.join(op))).collect();
        parts.join(",")
    };
    if let Some(f) = Filters::of(settings, INDEX_ROUTING_REQUIRE_GROUP_PREFIX, OpType::And) {
        if !f.matches(node) {
            return Some(format!(
                "node does not match index setting [{INDEX_ROUTING_REQUIRE_GROUP_PREFIX}] filters [{}]",
                render(&f)
            ));
        }
    }
    if let Some(f) = Filters::of(settings, INDEX_ROUTING_INCLUDE_GROUP_PREFIX, OpType::Or) {
        if !f.matches(node) {
            return Some(format!(
                "node does not match index setting [{INDEX_ROUTING_INCLUDE_GROUP_PREFIX}] filters [{}]",
                render(&f)
            ));
        }
    }
    if let Some(f) = Filters::of(settings, INDEX_ROUTING_EXCLUDE_GROUP_PREFIX, OpType::Or) {
        if f.matches(node) {
            return Some(format!("node matches index setting [{INDEX_ROUTING_EXCLUDE_GROUP_PREFIX}.] filters [{}]", render(&f)));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> NodeView {
        NodeView {
            id: "abc".into(),
            name: "node-1".into(),
            host_name: "127.0.0.1".into(),
            host_address: "127.0.0.1".into(),
            publish_address: "127.0.0.1".into(),
            attributes: [("zone".to_string(), "a".to_string())].into(),
        }
    }

    fn s(pairs: &[(&str, &str)]) -> BTreeMap<String, SettingValue> {
        pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect()
    }

    #[test]
    fn filters_decide_by_node_identity_and_attributes() {
        let n = node();
        assert!(index_filter_refusal(&s(&[("index.routing.allocation.include._id", "abc")]), &n).is_none());
        assert!(index_filter_refusal(&s(&[("index.routing.allocation.include._id", "x,abc")]), &n).is_none());
        assert!(index_filter_refusal(&s(&[("index.routing.allocation.require._name", "node-*")]), &n).is_none());
        assert!(index_filter_refusal(&s(&[("index.routing.allocation.require.zone", "b")]), &n).is_some());
        assert!(index_filter_refusal(&s(&[("index.routing.allocation.exclude._ip", "127.0.0.1")]), &n).is_some());
        assert!(index_filter_refusal(&s(&[("index.routing.allocation.include._tier_preference", "data_hot")]), &n).is_none());
        assert!(index_filter_refusal(&s(&[("index.routing.allocation.exclude.rack", "r1")]), &n).is_none());
        assert_eq!(
            validate_ip_value("index.routing.allocation.include._ip", &["nope".into()]).unwrap_err().reason,
            "invalid IP address [nope] for [index.routing.allocation.include._ip]"
        );
        assert_eq!(
            index_filter_refusal(&s(&[("index.routing.allocation.require.zone", "b, c,"), ("index.routing.allocation.require._id", "abc")]), &n),
            Some("node does not match index setting [index.routing.allocation.require] filters [_id:\"abc\",zone:\"b AND c\"]".into())
        );
        assert!(is_filter_setting("index.routing.allocation.include._id"));
        assert!(!is_filter_setting("index.routing.allocation.include."));
    }
}
