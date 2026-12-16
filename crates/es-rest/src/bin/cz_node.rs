// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
//
// Usage: cz-node <listen-addr> --data <path.data>
//        cz-node <listen-addr> <index-name>=<shard-index-dir> ...
// Serves read-only _search/_count. With --data, indices, UUIDs and mappings
// come from the node's persisted cluster state. The
// reader reopens the latest commit on every request.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use es_rest::action::{IndexEntry, Node};
use es_rest::http::serve;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: cz-node <listen-addr> <index>=<shard-index-dir> ...");
        std::process::exit(2);
    }
    let node = if args[1] == "--data" {
        let data = args.get(2).expect("--data <path.data>");
        let node = Node::from_data_path(std::path::Path::new(data)).expect("read cluster state");
        for (name, e) in &node.indices {
            eprintln!("  index {name} -> {} ({} mapped fields)", e.dir.display(),
                e.kinds.as_ref().map(|k| k.len()).unwrap_or(0));
        }
        node
    } else {
        let mut indices = BTreeMap::new();
        for spec in &args[1..] {
            let (name, dir) = spec.split_once('=').expect("index spec must be name=dir");
            indices.insert(
                name.to_string(),
                IndexEntry { dir: PathBuf::from(dir), kinds: None, number_of_shards: 1 },
            );
        }
        Node { indices }
    };
    let node = Arc::new(node);
    eprintln!("cz-node listening on {}", args[0]);
    serve(&args[0], Arc::new(move |req| node.handle(req))).expect("serve");
}
