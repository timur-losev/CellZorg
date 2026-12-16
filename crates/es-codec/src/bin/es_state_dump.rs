// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the cluster-state reader.
//
// Usage: es-state-dump <path.data>/_state [index-name | --global | --roundtrip]
// Prints index names, UUIDs and decoded mappings from the persisted
// cluster state; with an index name, the full decoded metadata of it;
// with --global, the decoded global metadata document; with --roundtrip,
// whether each index document parses and re-encodes byte for byte (what
// adopting an index as writable requires) or why it does not.

use std::collections::BTreeMap;

use es_codec::cluster_state::DocKind;
use es_codec::index_metadata::{mapping_sha256, IndexMetadata};

fn roundtrip(dir: &std::path::Path) {
    let state = es_codec::cluster_state::load(dir).expect("load state").expect("no state");
    let mut mappings = BTreeMap::new();
    for d in state.docs.iter().filter(|d| d.kind == DocKind::Mapping) {
        let tree = es_codec::smile::decode_tree(&d.smile).expect("mapping doc");
        let Some(es_codec::smile::SmileValue::Binary(content)) = tree.get("content") else {
            panic!("mapping doc without binary content");
        };
        let source = es_codec::cluster_state::uncompress(content).expect("mapping content");
        mappings.insert(mapping_sha256(&source), source);
    }
    for d in state.docs.iter().filter(|d| d.kind == DocKind::Index) {
        let v = es_codec::smile::decode(&d.smile).expect("index doc");
        let name = v.as_object().and_then(|o| o.keys().next().cloned()).unwrap_or_default();
        match IndexMetadata::from_gateway_document(&v, &mappings) {
            Ok(meta) if meta.to_gateway_smile() == d.smile => println!("{name} identical"),
            Ok(meta) => {
                let ours = es_codec::smile::decode(&meta.to_gateway_smile()).expect("ours");
                println!("{name} DIFFERS\n  es: {v}\n  cz: {ours}");
            }
            Err(e) => println!("{name} refused: {e}"),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args.first().expect("usage: es-state-dump <state-dir> [index]");
    if args.get(1).map(String::as_str) == Some("--roundtrip") {
        return roundtrip(std::path::Path::new(dir));
    }
    let state = es_codec::cluster_state::read(std::path::Path::new(dir)).expect("read state");
    match args.get(1) {
        Some(flag) if flag == "--global" => {
            println!("{}", serde_json::to_string_pretty(&state.global).expect("json"));
        }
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
