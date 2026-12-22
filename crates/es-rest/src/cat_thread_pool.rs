// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/rest/action/cat/RestThreadPoolAction.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// GET /_cat/thread_pool[/{thread_pool_patterns}]: a row per node and
// thread pool (sorted by pool name) the patterns match, from the node
// statistics and the node info of the pools (crate::thread_pool).

use es_index::errors::EsException;

use crate::action::Node;
use crate::cat::{build_response, cat_request, Table, Value};
use crate::http::Response;
use crate::rest::RestRequest;
use crate::thread_pool::PoolType;

/// RestThreadPoolAction's table
fn table_with_header(_: &RestRequest) -> Table {
    let mut t = Table::new();
    t.start_headers();
    t.add_cell_attr("node_name", "default:true;alias:nn;desc:node name");
    t.add_cell_attr("node_id", "default:false;alias:id;desc:persistent node id");
    t.add_cell_attr("ephemeral_node_id", "default:false;alias:eid;desc:ephemeral node id");
    t.add_cell_attr("pid", "default:false;alias:p;desc:process id");
    t.add_cell_attr("host", "default:false;alias:h;desc:host name");
    t.add_cell_attr("ip", "default:false;alias:i;desc:ip address");
    t.add_cell_attr("port", "default:false;alias:po;desc:bound transport port");
    t.add_cell_attr("name", "default:true;alias:n;desc:thread pool name");
    t.add_cell_attr("type", "alias:t;default:false;desc:thread pool type");
    t.add_cell_attr("active", "alias:a;default:true;text-align:right;desc:number of active threads");
    t.add_cell_attr("pool_size", "alias:psz;default:false;text-align:right;desc:number of threads");
    t.add_cell_attr("queue", "alias:q;default:true;text-align:right;desc:number of tasks currently in queue");
    t.add_cell_attr("queue_size", "alias:qs;default:false;text-align:right;desc:maximum number of tasks permitted in queue");
    t.add_cell_attr("rejected", "alias:r;default:true;text-align:right;desc:number of rejected tasks");
    t.add_cell_attr("largest", "alias:l;default:false;text-align:right;desc:highest number of seen active threads");
    t.add_cell_attr("completed", "alias:c;default:false;text-align:right;desc:number of completed tasks");
    t.add_cell_attr("core", "alias:cr;default:false;text-align:right;desc:core number of threads in a scaling thread pool");
    t.add_cell_attr("max", "alias:mx;default:false;text-align:right;desc:maximum number of threads in a scaling thread pool");
    t.add_cell_attr("size", "alias:sz;default:false;text-align:right;desc:number of threads in a fixed thread pool");
    t.add_cell_attr("keep_alive", "alias:ka;default:false;text-align:right;desc:thread keep alive time");
    t.end_headers();
    t
}

/// RestUtils.consumeDeprecatedLocalParameter: validated, no effect (its
/// deprecation warning header is DIVERGENCES D-0006).
fn consume_deprecated_local(req: &RestRequest) -> Result<(), EsException> {
    if req.has_param("local") {
        req.param_as_bool("local", false)?;
    }
    Ok(())
}

/// GET /_cat/thread_pool[/{thread_pool_patterns}]
pub fn cat_thread_pool(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    // a response parameter (responseParams), consumed even for help;
    // buildTable: paramAsStringArray, "*" by default
    let patterns: Vec<String> = match req.param("thread_pool_patterns") {
        Some(p) => crate::indices_options::split_string_by_comma(&p),
        None => vec!["*".to_string()],
    };
    cat_request(req, table_with_header, |req| {
        let _master_timeout = req.param_as_time("master_timeout")?;
        consume_deprecated_local(req)?;
        req.finish_prepare()?;
        let local = &node.local;
        let port = local.transport_address.rsplit_once(':').and_then(|(_, p)| p.parse::<i32>().ok());
        let mut table = table_with_header(req);
        for stats in node.thread_pools.stats() {
            if !es_data::glob::simple_match_any(&patterns, stats.name) {
                continue;
            }
            let info = node.thread_pools.infos().iter().find(|i| i.name == stats.name);
            table.start_row();
            table.add_cell(local.name.as_str());
            table.add_cell(local.id.as_str());
            table.add_cell(local.ephemeral_id.as_str());
            table.add_cell(Value::Long(i64::from(std::process::id())));
            table.add_cell(local.host_name.as_str());
            table.add_cell(local.host_address.as_str());
            table.add_cell(Value::opt_int(port));
            table.add_cell(stats.name);
            table.add_cell(Value::opt_str(info.map(|i| i.kind.name())));
            table.add_cell(Value::Int(stats.active as i32));
            table.add_cell(Value::Int(stats.threads as i32));
            table.add_cell(Value::Int(stats.queue as i32));
            table.add_cell(Value::Long(info.and_then(|i| i.queue_size).unwrap_or(-1)));
            table.add_cell(Value::Long(stats.rejected));
            table.add_cell(Value::Int(stats.largest as i32));
            table.add_cell(Value::Long(stats.completed));
            let scaling = info.filter(|i| i.kind == PoolType::Scaling);
            let fixed = info.filter(|i| i.kind == PoolType::Fixed);
            table.add_cell(Value::opt_int(scaling.map(|i| i.min)));
            table.add_cell(Value::opt_int(scaling.map(|i| i.max)));
            table.add_cell(Value::opt_int(fixed.map(|i| i.max)));
            table.add_cell(match info.and_then(|i| i.keep_alive) {
                Some(k) => Value::millis(k),
                None => Value::Null,
            });
            table.end_row();
        }
        build_response(&table, req)
    })
}
