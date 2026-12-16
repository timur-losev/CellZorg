// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
//
// Usage: cz-node <listen-addr> --data <path.data>
//        cz-node <listen-addr> <index-name>=<shard-index-dir> ...
// With --data the node locks the data path and leads its persisted cluster
// state (bootstrapping one on an empty path): the indices it can serve are
// writable (index, bulk, get, refresh, flush, delete), the others are served
// read-only. The name=dir
// form serves read-only _search/_count from each directory's latest commit.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use es_rest::action::{IndexEntry, Node};
use es_rest::http::serve;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: cz-node <listen-addr> --data <path.data>\n       cz-node <listen-addr> <index>=<shard-index-dir> ...");
        std::process::exit(2);
    }
    let node = if args[1] == "--data" {
        let data = args.get(2).expect("--data <path.data>");
        let node = Node::from_data_path(std::path::Path::new(data)).expect("read cluster state");
        if let Some(indices) = &node.indices {
            eprintln!("  node id {}", indices.node_id());
            for idx in indices.all() {
                eprintln!("  index {} [{}] (writable)", idx.name(), idx.uuid());
            }
        }
        for (name, e) in &node.statics {
            eprintln!("  index {name} -> {} ({} mapped fields, read-only)", e.dir.display(),
                e.kinds.as_ref().map(|k| k.len()).unwrap_or(0));
        }
        node
    } else {
        let mut indices = BTreeMap::new();
        for spec in &args[1..] {
            let (name, dir) = spec.split_once('=').expect("index spec must be name=dir");
            indices.insert(
                name.to_string(),
                IndexEntry { dir: PathBuf::from(dir), kinds: None, number_of_shards: 1, replicas: 0, hidden: false },
            );
        }
        Node { indices: None, statics: indices }
    };
    let node = Arc::new(node);
    eprintln!("cz-node listening on {}", args[0]);
    serve(&args[0], Arc::new(move |req| node.handle(req))).expect("serve");
}
