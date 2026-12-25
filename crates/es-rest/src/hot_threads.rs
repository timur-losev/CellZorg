// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/admin/cluster/RestNodesHotThreadsAction.java
//   server/src/main/java/org/elasticsearch/monitor/jvm/HotThreads.java (ReportType.of, SortOrder.of)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// GET /_nodes/hot_threads and /_nodes/{nodeId}/hot_threads: the request
// is read and validated as RestNodesHotThreadsAction reads it, then
// refused. The report samples what the JVM keeps per thread (CPU time,
// blocked and waited time, allocated bytes, Java stack frames); this node
// keeps none of it, so it states no report rather than an empty one.

use es_index::errors::EsException;

use crate::rest::RestRequest;

/// HotThreads.ReportType.of
fn report_type(t: &str) -> Result<(), EsException> {
    match t {
        "cpu" | "wait" | "block" | "mem" => Ok(()),
        _ => Err(EsException::illegal_argument(format!("type not supported [{t}]"))),
    }
}

/// HotThreads.SortOrder.of
fn sort_order(o: &str) -> Result<(), EsException> {
    match o {
        "total" | "cpu" => Ok(()),
        _ => Err(EsException::illegal_argument(format!("sort order not supported [{o}]"))),
    }
}

/// RestNodesHotThreadsAction.prepareRequest: the options in the order it
/// reads them, then the timeout (RestUtils.getTimeout).
pub(crate) fn hot_threads(r: &RestRequest) -> Result<crate::http::Response, EsException> {
    r.param_as_int("threads")?;
    report_type(r.param("type").as_deref().unwrap_or("cpu"))?;
    sort_order(r.param("sort").as_deref().unwrap_or("total"))?;
    r.param_as_time("interval")?;
    r.param_as_int("snapshots")?;
    r.param_as_bool("ignore_idle_threads", true)?;
    r.param_as_time("timeout")?;
    Err(EsException::not_supported(
        "the [nodes.hot_threads] API is not supported yet: the report samples per-thread JVM counters this node does not keep",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_and_orders() {
        for t in ["cpu", "wait", "block", "mem"] {
            assert!(report_type(t).is_ok());
        }
        assert_eq!(report_type("gpu").unwrap_err().reason, "type not supported [gpu]");
        assert!(sort_order("total").is_ok() && sort_order("cpu").is_ok());
        assert_eq!(sort_order("wait").unwrap_err().reason, "sort order not supported [wait]");
    }
}
