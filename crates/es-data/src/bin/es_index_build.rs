// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the ported document parser, indexing chain and
// Elasticsearch96 segment writer.
//
// es-index-build [--loose] <mapping.json> <bulk.ndjson> <out-dir> [segment-id-hex]
//
// Indexes the `index` actions of a _bulk body (action line + source line,
// explicit `_id`s) into one Elasticsearch96 segment the way a fresh shard
// would after a flush: sequence numbers 0.. in request order, primary term
// 1, version 1. Writes the segment files and segments_1 into <out-dir>:
// a compound segment (.cfs/.cfe/.si) like ES's default, or with --loose the
// individual format files (index.use_compound_file: false).
// With a segment id (32 hex digits, e.g. taken from the ES shard) the file
// headers and checksums can be compared byte for byte with ES's files.
// Used by the write-path oracle to compare against a real ES shard.

use std::path::Path;
use std::process::ExitCode;

use core_codec_lucene::indexing_chain::IndexingChain;
use core_codec_lucene::segment_writer::{build_segments_n, new_segment_id, CommitParams, CommitSegment};
use es_data::document::{es_norm, parse_document, SeqNos};
use es_data::mapping::Mapping;

fn parse_id(hex: &str) -> Result<[u8; 16], String> {
    if hex.len() != 32 {
        return Err(format!("segment id must be 32 hex digits: {hex}"));
    }
    let mut id = [0u8; 16];
    for (i, b) in id.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|e| format!("{hex}: {e}"))?;
    }
    Ok(id)
}

fn run(mapping_path: &str, bulk_path: &str, out_dir: &str, seg_id: Option<&str>, compound: bool) -> Result<(), String> {
    let mapping_text = std::fs::read(mapping_path).map_err(|e| format!("{mapping_path}: {e}"))?;
    let mapping_json: serde_json::Value = serde_json::from_slice(&mapping_text).map_err(|e| e.to_string())?;
    let mapping = Mapping::parse(&mapping_json).map_err(|e| format!("{}: {}", e.error_type, e.reason))?;
    let bulk = std::fs::read(bulk_path).map_err(|e| format!("{bulk_path}: {e}"))?;
    let lines: Vec<&[u8]> = bulk.split(|b| *b == b'\n').filter(|l| !l.is_empty()).collect();
    if lines.len() % 2 != 0 {
        return Err("bulk body must hold action/source line pairs".into());
    }
    let mut chain = IndexingChain::new();
    for (seq_no, pair) in lines.chunks(2).enumerate() {
        let action: serde_json::Value = serde_json::from_slice(pair[0]).map_err(|e| e.to_string())?;
        let id = action
            .get("index")
            .and_then(|a| a.get("_id"))
            .and_then(|v| v.as_str())
            .ok_or("only {\"index\":{\"_id\":...}} actions are supported")?;
        let seq = SeqNos { version: 1, seq_no: seq_no as i64, primary_term: 1 };
        let parsed = parse_document(&mapping, id, pair[1], &seq)
            .map_err(|e| format!("doc [{id}]: {}: {} {:?}", e.error_type, e.reason, e.caused_by))?;
        // the segment is built against a fixed mapping
        if let Some(update) = &parsed.dynamic_update {
            let paths: Vec<&str> = update.mappers.iter().map(|(p, _)| p.as_str()).collect();
            return Err(format!("doc [{id}]: unmapped fields {paths:?}; map them in the mapping file"));
        }
        // the nested documents first, then the root (a block)
        for doc in parsed.into_block() {
            chain.add_document(&doc, &es_norm).map_err(|e| format!("doc [{id}]: {e}"))?;
        }
    }
    let segment = chain.finish();
    let seg_id = match seg_id {
        Some(hex) => parse_id(hex)?,
        None => new_segment_id(1),
    };
    let commit_id = new_segment_id(2);
    let mut files = es_codec::es_writer::write_es96_segment(&segment, "_0", &seg_id, compound, Default::default(), &|_| Default::default());
    let (sis_name, sis) = build_segments_n(&CommitParams {
        commit_id: &commit_id,
        generation: 1,
        sis_version: 1,
        counter: 1,
        segments: &[CommitSegment {
            name: "_0".into(),
            id: seg_id,
            sci_id: new_segment_id(3),
            codec: "Elasticsearch96".into(),
            ..Default::default()
        }],
        user_data: Vec::new(),
    });
    files.push((sis_name, sis));
    std::fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    for (name, bytes) in &files {
        std::fs::write(Path::new(out_dir).join(name), bytes).map_err(|e| format!("{name}: {e}"))?;
    }
    println!("{} docs, {} files", segment.max_doc, files.len());
    Ok(())
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().collect();
    let loose = args.iter().any(|a| a == "--loose");
    args.retain(|a| a != "--loose");
    if args.len() != 4 && args.len() != 5 {
        eprintln!("usage: es-index-build [--loose] <mapping.json> <bulk.ndjson> <out-dir> [segment-id-hex]");
        return ExitCode::from(2);
    }
    match run(&args[1], &args[2], &args[3], args.get(4).map(String::as_str), !loose) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
