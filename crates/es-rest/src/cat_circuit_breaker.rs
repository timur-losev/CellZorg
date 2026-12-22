// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/cat/RestCatCircuitBreakerAction.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// GET /_cat/circuit_breaker[/{circuit_breaker_patterns}]: a row per node
// and circuit breaker the patterns match, from the node statistics of the
// breakers (es_index::breaker).

use es_index::errors::EsException;

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::http::Response;
use crate::rest::RestRequest;

/// RestCatCircuitBreakerAction's table
fn table_with_header(_: &RestRequest) -> Table {
    let mut t = Table::new();
    t.start_headers();
    t.add_cell_attr("node_id", "default:true;alias:id;desc:persistent node id");
    t.add_cell_attr("node_name", "default:false;alias:nn;desc:node name");
    t.add_cell_attr("breaker", "default:true;alias:br;desc:breaker name");
    t.add_cell_attr("limit", "default:true;alias:l;desc:limit size");
    t.add_cell_attr("limit_bytes", "default:false;alias:lb;desc:limit size in bytes");
    t.add_cell_attr("estimated", "default:true;alias:e;desc:estimated size");
    t.add_cell_attr("estimated_bytes", "default:false;alias:eb;desc:estimated size in bytes");
    t.add_cell_attr("tripped", "default:true;alias:t;desc:tripped count");
    t.add_cell_attr("overhead", "default:false;alias:o;desc:overhead");
    t.end_headers();
    t
}

/// GET /_cat/circuit_breaker[/{circuit_breaker_patterns}]
pub fn cat_circuit_breaker(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // a response parameter (responseParams), consumed even for help;
    // buildTable: paramAsStringArray, "*" by default
    let patterns: Vec<String> = match req.param("circuit_breaker_patterns") {
        Some(p) => crate::indices_options::split_string_by_comma(&p),
        None => vec!["*".to_string()],
    };
    cat_request(req, table_with_header, |req| {
        req.finish_prepare()?;
        let local = &node.local;
        let mut table = table_with_header(req);
        for stats in es_index::breaker::service().stats() {
            if !es_data::glob::simple_match_any(&patterns, stats.name) {
                continue;
            }
            table.start_row();
            table.add_cell(local.id.as_str());
            table.add_cell(local.name.as_str());
            table.add_cell(stats.name);
            table.add_cell(Value::Bytes(stats.limit));
            table.add_cell(Value::Long(stats.limit));
            table.add_cell(Value::Bytes(stats.estimated));
            table.add_cell(Value::Long(stats.estimated));
            table.add_cell(Value::Long(stats.tripped));
            table.add_cell(Value::Double(stats.overhead));
            table.end_row();
        }
        build_response(&table, req)
    })
}
