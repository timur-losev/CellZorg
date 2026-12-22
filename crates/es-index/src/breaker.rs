// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   indices/breaker/HierarchyCircuitBreakerService.java (the breakers, their
//     settings, checkParentLimit, buildParentTripMessage, stats)
//   common/breaker/ChildMemoryCircuitBreaker.java (addEstimateBytesAndMaybeBreak,
//     limit, circuitBreak, addWithoutBreaking)
//   common/breaker/CircuitBreaker.java (the names, Durability)
//   common/breaker/CircuitBreakingException.java (status, metadataToXContent)
//   indices/breaker/CircuitBreakerStats.java, indices/breaker/AllCircuitBreakerStats.java
//   common/unit/MemorySizeValue.java (parseBytesSizeValueOrHeapRatio, parseHeapRatio)
//   common/settings/Setting.java (get's error wrapping, parseDouble)
//   common/ReferenceDocs.java (CIRCUIT_BREAKER_ERRORS)
//
// The node's circuit breakers: the fielddata, request and inflight_requests
// children and their parent. A child counts the bytes reserved under its
// name and refuses a reservation that would take its estimate (the bytes
// times its overhead) past its limit; every reservation also asks the
// parent, which refuses when the children's estimates together pass its
// limit.
//
// Elasticsearch sizes the limits as shares of the JVM heap, and its parent
// by default reads the heap's real usage (indices.breaker.total.use_real_memory).
// This node has no heap: the shares are of the heap Elasticsearch would
// give a node with every role on this machine (half its memory, at most
// 31 GB; the request cache is sized from the same figure), and the parent
// always sums its children's estimates, as Elasticsearch does with
// use_real_memory false (DIVERGENCES D-0070).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{OnceLock, RwLock};

use es_data::java_fmt::{java_double, java_parse_double, JavaNumberError};

use crate::byte_size::{parse_bytes_size_value, ByteSizeValue};
use crate::cluster_settings::ClusterSettings;
use crate::errors::EsException;
use crate::settings::parse_bool_setting;

/// CircuitBreaker.PARENT
pub const PARENT: &str = "parent";
/// CircuitBreaker.FIELDDATA
pub const FIELDDATA: &str = "fielddata";
/// CircuitBreaker.REQUEST
pub const REQUEST: &str = "request";
/// CircuitBreaker.IN_FLIGHT_REQUESTS
pub const IN_FLIGHT_REQUESTS: &str = "inflight_requests";

/// HierarchyCircuitBreakerService.USE_REAL_MEMORY_USAGE_SETTING (boolean,
/// default true, Dynamic)
pub const USE_REAL_MEMORY: &str = "indices.breaker.total.use_real_memory";
/// TOTAL_CIRCUIT_BREAKER_LIMIT_SETTING (95% with real memory, else 70%)
pub const TOTAL_LIMIT: &str = "indices.breaker.total.limit";
/// FIELDDATA_CIRCUIT_BREAKER_LIMIT_SETTING / _OVERHEAD_SETTING
pub const FIELDDATA_LIMIT: &str = "indices.breaker.fielddata.limit";
pub const FIELDDATA_OVERHEAD: &str = "indices.breaker.fielddata.overhead";
/// REQUEST_CIRCUIT_BREAKER_LIMIT_SETTING / _OVERHEAD_SETTING
pub const REQUEST_LIMIT: &str = "indices.breaker.request.limit";
pub const REQUEST_OVERHEAD: &str = "indices.breaker.request.overhead";
/// IN_FLIGHT_REQUESTS_CIRCUIT_BREAKER_LIMIT_SETTING / _OVERHEAD_SETTING
pub const IN_FLIGHT_LIMIT: &str = "network.breaker.inflight_requests.limit";
pub const IN_FLIGHT_OVERHEAD: &str = "network.breaker.inflight_requests.overhead";
/// the breakers' type settings (NodeScope, not dynamic)
pub const TYPE_SETTINGS: [&str; 3] =
    ["indices.breaker.fielddata.type", "indices.breaker.request.type", "network.breaker.inflight_requests.type"];

/// The dynamic settings of the breakers.
pub const DYNAMIC_SETTINGS: [&str; 8] = [
    USE_REAL_MEMORY,
    TOTAL_LIMIT,
    FIELDDATA_LIMIT,
    FIELDDATA_OVERHEAD,
    REQUEST_LIMIT,
    REQUEST_OVERHEAD,
    IN_FLIGHT_LIMIT,
    IN_FLIGHT_OVERHEAD,
];

/// ReferenceDocs.CIRCUIT_BREAKER_ERRORS as a 9.6 release renders it
const CIRCUIT_BREAKER_ERRORS_DOCS: &str =
    "https://www.elastic.co/docs/troubleshoot/elasticsearch/circuit-breaker-errors?version=9.6";

/// CircuitBreaker.Durability
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Durability {
    /// the memory is released when the operation that reserved it ends
    Transient,
    /// the memory stays reserved (field data in its cache)
    Permanent,
}

impl Durability {
    pub fn name(self) -> &'static str {
        match self {
            Durability::Transient => "TRANSIENT",
            Durability::Permanent => "PERMANENT",
        }
    }
}

/// CircuitBreakingException: 429 Too Many Requests, with the bytes wanted,
/// the limit and the durability after the metadata.
pub fn circuit_breaking(message: String, bytes_wanted: i64, byte_limit: i64, durability: Durability) -> EsException {
    let mut e = EsException::new("circuit_breaking_exception", message, 429);
    e.own_xcontent = Some(format!(
        "\"bytes_wanted\":{bytes_wanted},\"bytes_limit\":{byte_limit},\"durability\":\"{}\"",
        durability.name()
    ));
    e
}

/// HierarchyCircuitBreakerService.appendBytesSafe: the bytes and their
/// ByteSizeValue form.
fn bytes_safe(bytes: i64) -> String {
    if bytes >= -1 {
        format!("{bytes}/{}", ByteSizeValue::of_bytes(bytes).to_java_string())
    } else {
        bytes.to_string()
    }
}

/// CircuitBreakerStats
#[derive(Clone, Debug, PartialEq)]
pub struct BreakerStats {
    pub name: &'static str,
    pub limit: i64,
    pub estimated: i64,
    pub overhead: f64,
    pub tripped: i64,
}

impl BreakerStats {
    /// Double.toString of the overhead (XContentBuilder.field(double)
    /// and the cat cell)
    pub fn overhead_text(&self) -> String {
        java_double(self.overhead)
    }
}

/// ChildMemoryCircuitBreaker
#[derive(Debug)]
struct Child {
    name: &'static str,
    durability: Durability,
    used: AtomicI64,
    tripped: AtomicI64,
    /// LimitAndOverhead: the limit in bytes (-1 for none) and the overhead
    limit_and_overhead: RwLock<(i64, f64)>,
}

impl Child {
    fn new(name: &'static str, durability: Durability, limit: i64, overhead: f64) -> Child {
        Child {
            name,
            durability,
            used: AtomicI64::new(0),
            tripped: AtomicI64::new(0),
            limit_and_overhead: RwLock::new((limit, overhead)),
        }
    }

    fn limit_and_overhead(&self) -> (i64, f64) {
        *self.limit_and_overhead.read().unwrap()
    }

    /// ChildMemoryCircuitBreaker.circuitBreak
    fn circuit_break(&self, label: &str, bytes_needed: i64, limit: i64) -> EsException {
        self.tripped.fetch_add(1, Ordering::SeqCst);
        circuit_breaking(
            format!(
                "[{}] Data too large, data for [{label}] would be [{}], which is larger than the limit of [{}]; for more information, see {CIRCUIT_BREAKER_ERRORS_DOCS}",
                self.name,
                bytes_safe(bytes_needed),
                bytes_safe(limit)
            ),
            bytes_needed,
            limit,
            self.durability,
        )
    }

    /// The bytes counted times the overhead, as the parent counts them.
    fn estimate(&self) -> i64 {
        (self.used.load(Ordering::SeqCst) as f64 * self.limit_and_overhead().1) as i64
    }
}

/// HierarchyCircuitBreakerService
#[derive(Debug)]
pub struct CircuitBreakerService {
    /// the bytes a 100% limit stands for (the JVM's maximum heap in
    /// Elasticsearch; request_cache::default_heap here)
    memory: i64,
    /// the children, in the order the statistics and the parent's trip
    /// message list them (a Map.copyOf, whose order Elasticsearch varies
    /// from one start to the next)
    children: [Child; 3],
    parent_limit: AtomicI64,
    parent_tripped: AtomicI64,
}

/// The service of this process (one node per process).
static SERVICE: OnceLock<CircuitBreakerService> = OnceLock::new();

/// Installs the node's breakers, sized for `memory` bytes; the first call
/// wins.
pub fn install(memory: i64) -> &'static CircuitBreakerService {
    SERVICE.get_or_init(|| CircuitBreakerService::new(memory))
}

/// The node's breakers. A process that installed none (a unit test) gets
/// breakers sized for 1 TiB, which no test reaches.
pub fn service() -> &'static CircuitBreakerService {
    SERVICE.get_or_init(|| CircuitBreakerService::new(1 << 40))
}

/// MemorySizeValue.parseHeapRatio behind Setting.get: a percentage of the
/// memory, as whole bytes.
fn parse_heap_ratio(value: &str, memory: i64) -> Result<i64, EsException> {
    let percent_text = &value[..value.len() - 1];
    match java_parse_double(percent_text) {
        Ok(percent) if !(0.0..=100.0).contains(&percent) => {
            let message = format!("percentage should be in [0-100], got [{percent_text}]");
            Err(EsException::illegal_argument(message.clone()).with_cause(EsException::new("parse_exception", message, 400)))
        }
        Ok(percent) => Ok(((percent / 100.0) * memory as f64) as i64),
        Err(e) => {
            let message = format!("failed to parse [{percent_text}] as a double");
            let reason = match e {
                JavaNumberError::Format(m) => m,
                JavaNumberError::Unsupported(m) => {
                    return Err(EsException::not_supported(format!("{m} is not supported yet")))
                }
            };
            Err(EsException::illegal_argument(message.clone()).with_cause(
                EsException::new("parse_exception", message, 400)
                    .with_cause(EsException::java("number_format_exception", reason)),
            ))
        }
    }
}

/// MemorySizeValue.parseBytesSizeValueOrHeapRatio (a memorySizeSetting):
/// bytes, or a percentage of the memory.
pub fn parse_memory_size(value: &str, key: &str, memory: i64) -> Result<i64, EsException> {
    if value.ends_with('%') {
        parse_heap_ratio(value, memory)
    } else {
        // Setting.get: an ElasticsearchParseException becomes an
        // IllegalArgumentException with its message, caused by it
        parse_bytes_size_value(value, key).map(|v| v.bytes).map_err(|e| {
            if e.error_type == "parse_exception" {
                EsException::illegal_argument(e.reason.clone()).with_cause(e)
            } else {
                e
            }
        })
    }
}

/// Setting.doubleSetting's parser with a minimum of 0.0.
pub fn parse_overhead(value: &str, key: &str) -> Result<f64, EsException> {
    match java_parse_double(value) {
        Ok(d) if d < 0.0 => Err(EsException::illegal_argument(format!(
            "Failed to parse value [{value}] for setting [{key}] must be >= 0.0"
        ))),
        Ok(d) => Ok(d),
        Err(JavaNumberError::Format(m)) => Err(EsException::illegal_argument(format!(
            "Failed to parse value [{value}] for setting [{key}]"
        ))
        .with_cause(EsException::java("number_format_exception", m))),
        Err(JavaNumberError::Unsupported(m)) => Err(EsException::not_supported(format!("{m} is not supported yet"))),
    }
}

/// Setting.get over a breaker setting's text (any memory: the result is
/// not kept).
pub fn validate_value(key: &str, text: &str) -> Result<(), EsException> {
    match key {
        USE_REAL_MEMORY => parse_bool_setting(text).map(|_| ()),
        FIELDDATA_OVERHEAD | REQUEST_OVERHEAD | IN_FLIGHT_OVERHEAD => parse_overhead(text, key).map(|_| ()),
        _ => parse_memory_size(text, key, 1 << 30).map(|_| ()),
    }
}

/// The limits and overheads the settings give, with their defaults.
struct Limits {
    fielddata: (i64, f64),
    request: (i64, f64),
    in_flight: (i64, f64),
    parent: i64,
}

fn limits(settings: &ClusterSettings, memory: i64) -> Result<Limits, EsException> {
    let size = |key: &str, default: &str| parse_memory_size(&settings.get(key).unwrap_or_else(|| default.into()), key, memory);
    let overhead = |key: &str, default: f64| match settings.get(key) {
        Some(text) => parse_overhead(&text, key),
        None => Ok(default),
    };
    let real_memory = match settings.get(USE_REAL_MEMORY) {
        Some(text) => parse_bool_setting(&text)?,
        None => true,
    };
    Ok(Limits {
        fielddata: (size(FIELDDATA_LIMIT, "40%")?, overhead(FIELDDATA_OVERHEAD, 1.03)?),
        request: (size(REQUEST_LIMIT, "60%")?, overhead(REQUEST_OVERHEAD, 1.0)?),
        in_flight: (size(IN_FLIGHT_LIMIT, "100%")?, overhead(IN_FLIGHT_OVERHEAD, 2.0)?),
        parent: size(TOTAL_LIMIT, if real_memory { "95%" } else { "70%" })?,
    })
}

impl CircuitBreakerService {
    pub fn new(memory: i64) -> CircuitBreakerService {
        let l = limits(&ClusterSettings::default(), memory).expect("the default limits parse");
        CircuitBreakerService {
            memory,
            children: [
                Child::new(REQUEST, Durability::Transient, l.request.0, l.request.1),
                Child::new(FIELDDATA, Durability::Permanent, l.fielddata.0, l.fielddata.1),
                Child::new(IN_FLIGHT_REQUESTS, Durability::Transient, l.in_flight.0, l.in_flight.1),
            ],
            parent_limit: AtomicI64::new(l.parent),
            parent_tripped: AtomicI64::new(0),
        }
    }

    /// The settings update consumers: the limits and overheads the cluster
    /// settings give now (validated before they were stored).
    pub fn apply(&self, settings: &ClusterSettings) {
        let Ok(l) = limits(settings, self.memory) else {
            return;
        };
        for (name, value) in [(REQUEST, l.request), (FIELDDATA, l.fielddata), (IN_FLIGHT_REQUESTS, l.in_flight)] {
            *self.child(name).limit_and_overhead.write().unwrap() = value;
        }
        self.parent_limit.store(l.parent, Ordering::SeqCst);
    }

    fn child(&self, name: &str) -> &Child {
        self.children.iter().find(|c| c.name == name).expect("a breaker of this node")
    }

    /// ChildMemoryCircuitBreaker.addEstimateBytesAndMaybeBreak: reserves
    /// the bytes on the named breaker unless that takes it, or the parent,
    /// past the limit.
    pub fn add_estimate_bytes_and_maybe_break(&self, name: &str, bytes: i64, label: &str) -> Result<(), EsException> {
        let child = self.child(name);
        let (limit, overhead) = child.limit_and_overhead();
        if limit == 0 {
            return Err(child.circuit_break(label, bytes, limit));
        }
        if limit == -1 {
            child.used.fetch_add(bytes, Ordering::SeqCst);
        } else {
            let mut current = child.used.load(Ordering::SeqCst);
            loop {
                let new_used = current + bytes;
                let with_overhead = (new_used as f64 * overhead) as i64;
                if limit > 0 && with_overhead > limit {
                    return Err(child.circuit_break(label, with_overhead, limit));
                }
                match child.used.compare_exchange(current, new_used, Ordering::SeqCst, Ordering::SeqCst) {
                    Ok(_) => break,
                    Err(now) => current = now,
                }
            }
        }
        if let Err(e) = self.check_parent_limit((bytes as f64 * overhead) as i64, label) {
            // the reservation is blocked: the child gives the bytes back
            child.used.fetch_sub(bytes, Ordering::SeqCst);
            return Err(e);
        }
        Ok(())
    }

    /// ChildMemoryCircuitBreaker.addWithoutBreaking: counts (or with a
    /// negative figure releases) bytes whatever the limit.
    pub fn add_without_breaking(&self, name: &str, bytes: i64) {
        self.child(name).used.fetch_add(bytes, Ordering::SeqCst);
    }

    /// The bytes counted on the named breaker.
    pub fn used(&self, name: &str) -> i64 {
        self.child(name).used.load(Ordering::SeqCst)
    }

    /// memoryUsed with use_real_memory false: the children's estimates,
    /// transient and permanent.
    fn memory_used(&self) -> (i64, i64) {
        let mut usage = (0, 0);
        for child in &self.children {
            match child.durability {
                Durability::Transient => usage.0 += child.estimate(),
                Durability::Permanent => usage.1 += child.estimate(),
            }
        }
        usage
    }

    /// HierarchyCircuitBreakerService.checkParentLimit and
    /// buildParentTripMessage. The bytes being reserved are already on
    /// their child, so the children's sum includes them.
    fn check_parent_limit(&self, _new_bytes_reserved: i64, label: &str) -> Result<(), EsException> {
        let (transient, permanent) = self.memory_used();
        let total = transient + permanent;
        let limit = self.parent_limit.load(Ordering::SeqCst);
        if total <= limit {
            return Ok(());
        }
        self.parent_tripped.fetch_add(1, Ordering::SeqCst);
        let usages: Vec<String> = self.children.iter().map(|c| format!("{}={}", c.name, bytes_safe(c.estimate()))).collect();
        let message = format!(
            "[parent] Data too large, data for [{label}] would be [{}], which is larger than the limit of [{}], usages [{}]; for more information, see {CIRCUIT_BREAKER_ERRORS_DOCS}",
            bytes_safe(total),
            bytes_safe(limit),
            usages.join(", ")
        );
        let durability = if transient >= permanent { Durability::Transient } else { Durability::Permanent };
        Err(circuit_breaking(message, total, limit, durability))
    }

    /// HierarchyCircuitBreakerService.stats: each child (its bytes counted,
    /// without the overhead), then the parent (the children's estimates).
    pub fn stats(&self) -> Vec<BreakerStats> {
        let mut all: Vec<BreakerStats> = self
            .children
            .iter()
            .map(|c| {
                let (limit, overhead) = c.limit_and_overhead();
                BreakerStats {
                    name: c.name,
                    limit,
                    estimated: c.used.load(Ordering::SeqCst),
                    overhead,
                    tripped: c.tripped.load(Ordering::SeqCst),
                }
            })
            .collect();
        let (transient, permanent) = self.memory_used();
        all.push(BreakerStats {
            name: PARENT,
            limit: self.parent_limit.load(Ordering::SeqCst),
            estimated: transient + permanent,
            overhead: 1.0,
            tripped: self.parent_tripped.load(Ordering::SeqCst),
        });
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use es_codec::index_metadata::SettingValue;

    fn settings(pairs: &[(&str, &str)]) -> ClusterSettings {
        let mut s = ClusterSettings::default();
        for (k, v) in pairs {
            s.persistent.insert(k.to_string(), SettingValue::Str(v.to_string()));
        }
        s
    }

    #[test]
    fn limits_are_shares_of_the_memory() {
        let svc = CircuitBreakerService::new(1000);
        let stats = svc.stats();
        let by = |n: &str| stats.iter().find(|s| s.name == n).unwrap().clone();
        assert_eq!((by(REQUEST).limit, by(FIELDDATA).limit, by(IN_FLIGHT_REQUESTS).limit, by(PARENT).limit), (600, 400, 1000, 950));
        assert_eq!(by(FIELDDATA).overhead_text(), "1.03");
        svc.apply(&settings(&[(USE_REAL_MEMORY, "false"), (REQUEST_LIMIT, "100b")]));
        let stats = svc.stats();
        assert_eq!(stats.iter().find(|s| s.name == PARENT).unwrap().limit, 700);
        assert_eq!(stats.iter().find(|s| s.name == REQUEST).unwrap().limit, 100);
    }

    #[test]
    fn a_child_trips_past_its_limit_and_the_parent_past_the_sum() {
        let svc = CircuitBreakerService::new(1 << 20);
        svc.apply(&settings(&[(REQUEST_LIMIT, "63000b")]));
        svc.add_estimate_bytes_and_maybe_break(REQUEST, 32512, "msearch[response]").unwrap();
        let e = svc.add_estimate_bytes_and_maybe_break(REQUEST, 32512, "msearch[response]").unwrap_err();
        assert_eq!(e.status, 429);
        assert!(e.reason.starts_with(
            "[request] Data too large, data for [msearch[response]] would be [65024/63.5kb], which is larger than the limit of [63000/61.5kb]"
        ));
        assert_eq!(svc.used(REQUEST), 32512);
        // the parent's limit, in bytes
        svc.add_without_breaking(REQUEST, -32512);
        svc.apply(&settings(&[(TOTAL_LIMIT, "950b"), (FIELDDATA_LIMIT, "400b")]));
        let e = svc.add_estimate_bytes_and_maybe_break(FIELDDATA, 1000, "body").unwrap_err();
        assert!(e.reason.starts_with("[fielddata] Data too large"), "{}", e.reason);
        let e = svc.add_estimate_bytes_and_maybe_break(REQUEST, 960, "x").unwrap_err();
        assert!(e.reason.starts_with("[parent] Data too large, data for [x] would be [960/960b], which is larger than the limit of [950/950b], usages [request=960/960b, fielddata=0/0b, inflight_requests=0/0b]"), "{}", e.reason);
        assert_eq!(svc.used(REQUEST), 0);
        let stats = svc.stats();
        assert_eq!(stats.iter().map(|s| s.tripped).collect::<Vec<_>>(), vec![1, 1, 0, 1]);
    }

    #[test]
    fn settings_are_validated_as_elasticsearch_parses_them() {
        assert!(validate_value(REQUEST_LIMIT, "60%").is_ok());
        assert_eq!(validate_value(REQUEST_LIMIT, "160%").unwrap_err().reason, "percentage should be in [0-100], got [160]");
        let e = validate_value(REQUEST_LIMIT, "abc").unwrap_err();
        assert_eq!((e.error_type.as_str(), e.caused_by.as_ref().map(|c| c.error_type.as_str())), ("illegal_argument_exception", Some("parse_exception")));
        assert_eq!(validate_value(REQUEST_LIMIT, "x%").unwrap_err().reason, "failed to parse [x] as a double");
        assert_eq!(
            validate_value(REQUEST_OVERHEAD, "-1").unwrap_err().reason,
            "Failed to parse value [-1] for setting [indices.breaker.request.overhead] must be >= 0.0"
        );
        assert!(validate_value(USE_REAL_MEMORY, "maybe").is_err());
    }
}
