// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   transport/RemoteClusterSettings.java (the cluster.remote.<alias>.*
//     affix settings, their defaults, parsers and validators:
//     StrategyValidator, RemoteConnectionEnabled; getRemoteClusters,
//     isConnectionEnabled, toConfig)
//   transport/RemoteConnectionStrategy.java (parsePort, the
//     ConnectionStrategy enum)
//   transport/Compression.java (the Enabled and Scheme enums)
//   transport/TransportSettings.java (PING_SCHEDULE, CONNECT_TIMEOUT)
//   common/settings/Setting.java (AffixKey: a namespace of word characters
//     and hyphens; listSetting, intSetting, boolSetting, enumSetting)
//   common/settings/Settings.java (getAsList: a string splits at commas)
//
// The settings of each remote cluster, keyed by its alias. Each value is
// parsed as its setting parses it, then the validators that read other
// settings run over the resulting settings: a strategy's settings need
// that strategy's mode, and the connection settings need the cluster to
// be enabled (seeds in sniff mode, a proxy address in proxy mode).

use std::collections::{BTreeMap, BTreeSet};

use es_codec::index_metadata::SettingValue;

use crate::errors::EsException;
use crate::settings::{parse_bool_setting, parse_int_setting};

const PREFIX: &str = "cluster.remote.";

/// The affix settings' suffixes (RemoteClusterSettings and its strategies).
const SUFFIXES: [&str; 11] = [
    "skip_unavailable",
    "transport.ping_schedule",
    "transport.compress",
    "transport.compression_scheme",
    "mode",
    "proxy_address",
    "proxy_socket_connections",
    "server_name",
    "seeds",
    "proxy",
    "node_connections",
];

/// The node settings of remote cluster connections (static).
pub const INITIAL_CONNECT_TIMEOUT: &str = "cluster.remote.initial_connect_timeout";
pub const NODE_ATTRIBUTE: &str = "cluster.remote.node.attr";
pub const CONNECTIONS_PER_CLUSTER: &str = "cluster.remote.connections_per_cluster";

/// The alias and suffix of a remote cluster setting (Setting.AffixKey:
/// prefix, a namespace of word characters and hyphens, a dot, the suffix).
pub fn affix(key: &str) -> Option<(&str, &'static str)> {
    let rest = key.strip_prefix(PREFIX)?;
    SUFFIXES.iter().find_map(|suffix| {
        let alias = rest.strip_suffix(suffix)?.strip_suffix('.')?;
        let valid = !alias.is_empty() && alias.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-');
        valid.then_some((alias, *suffix))
    })
}

/// RemoteConnectionStrategy.ConnectionStrategy
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    Sniff,
    Proxy,
}

impl Strategy {
    fn name(self) -> &'static str {
        match self {
            Strategy::Sniff => "SNIFF",
            Strategy::Proxy => "PROXY",
        }
    }
}

/// Enum.valueOf of an enum setting's upper-cased value
fn enum_value<'a>(text: &str, class: &str, values: &[&'a str]) -> Result<&'a str, EsException> {
    let upper = text.to_uppercase();
    values
        .iter()
        .find(|v| **v == upper)
        .copied()
        .ok_or_else(|| EsException::illegal_argument(format!("No enum constant {class}.{upper}")))
}

fn parse_strategy(text: &str) -> Result<Strategy, EsException> {
    match enum_value(text, "org.elasticsearch.transport.RemoteConnectionStrategy.ConnectionStrategy", &["SNIFF", "PROXY"])? {
        "SNIFF" => Ok(Strategy::Sniff),
        _ => Ok(Strategy::Proxy),
    }
}

/// RemoteConnectionStrategy.parsePort, with its errors.
pub fn parse_port(address: &str) -> Result<i32, EsException> {
    let separator = match address.rfind(':') {
        Some(i) if i != address.len() => i,
        _ => {
            return Err(EsException::illegal_argument(format!(
                "remote hosts need to be configured as [host:port], found [{address}] instead"
            )))
        }
    };
    let text = &address[separator + 1..];
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    let port = (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse::<i32>().ok())
        .flatten()
        .ok_or_else(|| {
            EsException::illegal_argument("failed to parse port")
                .with_cause(EsException::java("number_format_exception", format!("For input string: \"{text}\"")))
        })?;
    if port <= 0 {
        return Err(EsException::illegal_argument(format!("port number must be > 0 but was: [{port}]")));
    }
    Ok(port)
}

/// Settings.getAsList: a list as it is, a string split at its commas
/// (trailing empty parts dropped), each part trimmed.
pub fn as_list(value: &SettingValue) -> Vec<String> {
    match value {
        SettingValue::List(l) => l.clone(),
        SettingValue::Str(s) => {
            let mut parts: Vec<&str> = s.split(',').collect();
            while parts.last().is_some_and(|p| p.is_empty()) {
                parts.pop();
            }
            parts.into_iter().map(|p| p.trim().to_string()).collect()
        }
    }
}

fn text(value: &SettingValue) -> String {
    match value {
        SettingValue::Str(s) => s.clone(),
        SettingValue::List(l) => format!("[{}]", l.join(", ")),
    }
}

/// The parser of the setting a key names (each setting's own validate).
pub fn validate_value(key: &str, value: &SettingValue) -> Result<(), EsException> {
    let Some((_, suffix)) = affix(key) else {
        return Ok(());
    };
    let t = text(value);
    match suffix {
        "seeds" => {
            for seed in as_list(value) {
                parse_port(&seed)?;
            }
            Ok(())
        }
        "proxy" | "proxy_address" => {
            if !t.is_empty() {
                parse_port(&t)?;
            }
            Ok(())
        }
        "node_connections" | "proxy_socket_connections" => parse_int_setting(&t, 1, i32::MAX as i64, key).map(|_| ()),
        "skip_unavailable" => parse_bool_setting(&t).map(|_| ()),
        "mode" => parse_strategy(&t).map(|_| ()),
        "transport.ping_schedule" => crate::rollover::TimeValue::parse(&t, key).map(|_| ()),
        "transport.compress" => {
            enum_value(&t, "org.elasticsearch.transport.Compression.Enabled", &["TRUE", "FALSE", "INDEXING_DATA"]).map(|_| ())
        }
        "transport.compression_scheme" => {
            enum_value(&t, "org.elasticsearch.transport.Compression.Scheme", &["DEFLATE", "LZ4"]).map(|_| ())
        }
        // server_name: any string
        _ => Ok(()),
    }
}

fn get<'a>(settings: &'a BTreeMap<String, SettingValue>, alias: &str, suffix: &str) -> Option<&'a SettingValue> {
    settings.get(&format!("{PREFIX}{alias}.{suffix}"))
}

fn mode(settings: &BTreeMap<String, SettingValue>, alias: &str) -> Strategy {
    get(settings, alias, "mode").and_then(|v| parse_strategy(&text(v)).ok()).unwrap_or(Strategy::Sniff)
}

/// RemoteClusterSettings.isConnectionEnabled
pub fn is_connection_enabled(settings: &BTreeMap<String, SettingValue>, alias: &str) -> bool {
    match mode(settings, alias) {
        Strategy::Sniff => get(settings, alias, "seeds").is_some_and(|v| !as_list(v).is_empty()),
        Strategy::Proxy => get(settings, alias, "proxy_address").is_some_and(|v| !text(v).is_empty()),
    }
}

/// The validators that read other settings, over the resulting settings
/// in key order: StrategyValidator for each strategy's settings,
/// RemoteConnectionEnabled for the connection settings.
pub fn validate_group(settings: &BTreeMap<String, SettingValue>) -> Result<(), EsException> {
    for key in settings.keys() {
        let Some((alias, suffix)) = affix(key) else { continue };
        let required = match suffix {
            "seeds" | "proxy" | "node_connections" => Some(Strategy::Sniff),
            "proxy_address" | "proxy_socket_connections" | "server_name" => Some(Strategy::Proxy),
            _ => None,
        };
        let configured = mode(settings, alias);
        match required {
            Some(r) if r != configured => {
                return Err(EsException::illegal_argument(format!(
                    "Setting \"{key}\" cannot be used with the configured \"{PREFIX}{alias}.mode\" [required={}, configured={}]",
                    r.name(),
                    configured.name()
                )));
            }
            Some(_) => {}
            None => {
                let connection = matches!(
                    suffix,
                    "skip_unavailable" | "transport.ping_schedule" | "transport.compress" | "transport.compression_scheme"
                );
                if connection && !is_connection_enabled(settings, alias) {
                    return Err(EsException::illegal_argument(format!(
                        "Cannot configure setting [{key}] if remote cluster is not enabled."
                    )));
                }
            }
        }
    }
    Ok(())
}

/// RemoteClusterSettings.getRemoteClusters: the aliases with an
/// enablement setting (seeds or proxy_address).
pub fn aliases(settings: &BTreeMap<String, SettingValue>) -> BTreeSet<String> {
    settings
        .keys()
        .filter_map(|k| affix(k))
        .filter(|(_, suffix)| *suffix == "seeds" || *suffix == "proxy_address")
        .map(|(alias, _)| alias.to_string())
        .collect()
}

/// A remote cluster's strategy settings, as toConfig reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModeSettings {
    Sniff { seeds: Vec<String>, proxy: String, node_connections: usize },
    Proxy { address: String, server_name: String, socket_connections: usize },
}

/// RemoteClusterSettings.toConfig over the settings (node settings with
/// the cluster settings over them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteClusterSettings {
    pub alias: String,
    pub mode: ModeSettings,
    pub skip_unavailable: bool,
}

/// toConfig for an alias. `connections_per_cluster` is the node setting
/// cluster.remote.connections_per_cluster, node_connections' default.
pub fn to_config(settings: &BTreeMap<String, SettingValue>, alias: &str, connections_per_cluster: usize) -> RemoteClusterSettings {
    let int = |suffix: &str, default: usize| {
        get(settings, alias, suffix)
            .and_then(|v| parse_int_setting(&text(v), 1, i32::MAX as i64, suffix).ok())
            .map_or(default, |n| n as usize)
    };
    let string = |suffix: &str| get(settings, alias, suffix).map(text).unwrap_or_default();
    let mode = match mode(settings, alias) {
        Strategy::Sniff => ModeSettings::Sniff {
            seeds: get(settings, alias, "seeds").map(as_list).unwrap_or_default(),
            proxy: string("proxy"),
            node_connections: int("node_connections", connections_per_cluster),
        },
        // ProxyConnectionStrategySettings.DEFAULT_REMOTE_SOCKET_CONNECTIONS
        Strategy::Proxy => ModeSettings::Proxy {
            address: string("proxy_address"),
            server_name: string("server_name"),
            socket_connections: int("proxy_socket_connections", 18),
        },
    };
    let skip_unavailable =
        get(settings, alias, "skip_unavailable").and_then(|v| parse_bool_setting(&text(v)).ok()).unwrap_or(true);
    RemoteClusterSettings { alias: alias.to_string(), mode, skip_unavailable }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(pairs: &[(&str, &str)]) -> BTreeMap<String, SettingValue> {
        pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect()
    }

    #[test]
    fn keys_split_into_alias_and_suffix() {
        assert_eq!(affix("cluster.remote.c-1.seeds"), Some(("c-1", "seeds")));
        assert_eq!(affix("cluster.remote.c1.transport.ping_schedule"), Some(("c1", "transport.ping_schedule")));
        assert_eq!(affix("cluster.remote.initial_connect_timeout"), None);
        assert_eq!(affix("cluster.remote.a.b.seeds"), None);
        assert_eq!(affix("cluster.remote..seeds"), None);
    }

    #[test]
    fn values_parse_as_their_settings_parse() {
        let v = |s: &str| SettingValue::Str(s.into());
        assert_eq!(
            validate_value("cluster.remote.a.seeds", &v("127.0.0.1")).unwrap_err().reason,
            "remote hosts need to be configured as [host:port], found [127.0.0.1] instead"
        );
        let e = validate_value("cluster.remote.a.seeds", &v("h:1, h:x")).unwrap_err();
        assert_eq!(e.reason, "failed to parse port");
        assert!(validate_value("cluster.remote.a.seeds", &SettingValue::List(vec!["h:1".into(), "h:2".into()])).is_ok());
        assert_eq!(
            validate_value("cluster.remote.a.mode", &v("bogus")).unwrap_err().reason,
            "No enum constant org.elasticsearch.transport.RemoteConnectionStrategy.ConnectionStrategy.BOGUS"
        );
        assert_eq!(
            validate_value("cluster.remote.a.node_connections", &v("0")).unwrap_err().reason,
            "Failed to parse value [0] for setting [cluster.remote.a.node_connections] must be >= 1"
        );
    }

    #[test]
    fn the_validators_read_the_mode_and_the_enablement() {
        let e = validate_group(&settings(&[("cluster.remote.a.proxy_address", "h:1")])).unwrap_err();
        assert_eq!(
            e.reason,
            "Setting \"cluster.remote.a.proxy_address\" cannot be used with the configured \"cluster.remote.a.mode\" [required=PROXY, configured=SNIFF]"
        );
        let e = validate_group(&settings(&[("cluster.remote.a.skip_unavailable", "true")])).unwrap_err();
        assert_eq!(e.reason, "Cannot configure setting [cluster.remote.a.skip_unavailable] if remote cluster is not enabled.");
        let ok = settings(&[("cluster.remote.a.seeds", "h:1"), ("cluster.remote.a.skip_unavailable", "false")]);
        assert!(validate_group(&ok).is_ok());
        assert_eq!(aliases(&ok).into_iter().collect::<Vec<_>>(), vec!["a"]);
        let c = to_config(&ok, "a", 3);
        assert_eq!(c.mode, ModeSettings::Sniff { seeds: vec!["h:1".into()], proxy: String::new(), node_connections: 3 });
        assert!(!c.skip_unavailable);
    }
}
