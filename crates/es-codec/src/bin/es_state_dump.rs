// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the cluster-state reader.
//
// Usage: es-state-dump <path.data>/_state [index-name]
// Prints index names, UUIDs and decoded mappings from the persisted
// cluster state; with an index name, the full decoded metadata of it.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args.first().expect("usage: es-state-dump <state-dir> [index]");
    let state = es_codec::cluster_state::read(std::path::Path::new(dir)).expect("read state");
    match args.get(1) {
        None => {
            for idx in &state.indices {
                println!(
                    "{} {} mapping={}",
                    idx.name,
                    idx.uuid,
                    idx.mapping.as_ref().map(|m| m.to_string()).unwrap_or_else(|| "-".into())
                );
            }
        }
        Some(name) => {
            let idx = state.indices.iter().find(|i| &i.name == name).expect("no such index");
            println!("{}", serde_json::to_string_pretty(&idx.metadata).expect("json"));
        }
    }
}
