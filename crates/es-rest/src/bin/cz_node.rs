// SPDX-License-Identifier: AGPL-3.0-only
// Method: original.
//
// Usage: cz-node <listen-addr> <index-name>=<shard-index-dir> ...
// Serves read-only _search/_count over the given single-shard indices. The
// reader reopens the latest commit on every request.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use es_rest::action::Node;
use es_rest::http::serve;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: cz-node <listen-addr> <index>=<shard-index-dir> ...");
        std::process::exit(2);
    }
    let mut indices = BTreeMap::new();
    for spec in &args[1..] {
        let (name, dir) = spec.split_once('=').expect("index spec must be name=dir");
        indices.insert(name.to_string(), PathBuf::from(dir));
    }
    let node = Arc::new(Node { indices });
    eprintln!("cz-node listening on {}", args[0]);
    serve(&args[0], Arc::new(move |req| node.handle(req))).expect("serve");
}
