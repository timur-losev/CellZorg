// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the ported writers.
//
// Usage: es-splice <shard index directory>
// Reads the shard's current commit (user data, generation, counter), then
// writes a Rust-built Elasticsearch96 segment with demo documents and a new
// segments_N that carries the shard's identity (history/translog UUIDs) and
// updated sequence-number checkpoints. Run against a STOPPED Elasticsearch.

use es_codec::es_segment::{build_es_segment, CommitInfo, EsDoc};

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: es-splice <shard index directory>");
        std::process::exit(2);
    });
    let dir = std::path::Path::new(&dir);

    // read the existing commit
    let names: Vec<String> = std::fs::read_dir(dir)
        .expect("read dir")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    let (segments_file, generation) =
        core_codec_lucene::segment_infos::latest_segments_file(&names).expect("segments_N present");
    let bytes = std::fs::read(dir.join(&segments_file)).expect("read segments_N");
    let commit = core_codec_lucene::segment_infos::read_commit(&bytes, generation).expect("parse");
    println!("existing commit: {segments_file} gen={generation} counter={} segments={}",
        commit.counter, commit.segments.len());
    for (k, v) in &commit.user_data {
        println!("  user_data {k} = {v}");
    }

    // demo documents
    let colors = ["red", "green", "blue", "red", "green"];
    let docs: Vec<EsDoc> = colors
        .iter()
        .enumerate()
        .map(|(i, c)| EsDoc {
            id: i.to_string(),
            source: format!("{{\"color\":\"{c}\"}}").into_bytes(),
            keywords: vec![("color".to_string(), c.to_string())],
            seq_no: i as i64,
            primary_term: 1,
            version: 1,
        })
        .collect();
    let max_seq_no = (docs.len() - 1).to_string();

    // carry the shard identity forward, advance the checkpoints
    let mut user_data: Vec<(String, String)> = Vec::new();
    for (k, v) in &commit.user_data {
        let v = match k.as_str() {
            "local_checkpoint" | "max_seq_no" => max_seq_no.clone(),
            "min_retained_seq_no" => "0".to_string(),
            _ => v.clone(),
        };
        user_data.push((k.clone(), v));
    }
    if !user_data.iter().any(|(k, _)| k == "min_retained_seq_no") {
        user_data.push(("min_retained_seq_no".to_string(), "0".to_string()));
    }
    user_data.sort();

    let files = build_es_segment(
        &docs,
        &CommitInfo {
            generation: generation + 1,
            sis_version: commit.version + 1,
            counter: commit.counter as u64,
            user_data,
        },
    );
    for (name, bytes) in &files {
        std::fs::write(dir.join(name), bytes).expect("write file");
        println!("wrote {name} ({} bytes)", bytes.len());
    }

    // Advance the translog global checkpoint so the new commit is "safe":
    // on recovery ES picks the latest commit with max_seq_no <= globalCheckpoint.
    let ckp_path = dir.parent().expect("shard dir").join("translog").join("translog.ckp");
    let ckp_bytes = std::fs::read(&ckp_path).expect("read translog.ckp");
    let mut ckp = es_codec::translog::read(&ckp_bytes).expect("parse translog.ckp");
    println!(
        "translog.ckp: gen={} ops={} globalCheckpoint={} -> {}",
        ckp.generation, ckp.num_ops, ckp.global_checkpoint, docs.len() as i64 - 1
    );
    ckp.global_checkpoint = docs.len() as i64 - 1;
    std::fs::write(&ckp_path, es_codec::translog::write(&ckp)).expect("write translog.ckp");

    println!("spliced {} docs; start Elasticsearch and search the index.", docs.len());
}
