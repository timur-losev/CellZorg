// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the ported readers.
//
// Usage: lucene-dump <index-directory>
// Dumps the latest commit of a Lucene/Elasticsearch shard index directory.

use std::collections::BTreeMap;
use std::path::Path;

use core_codec_lucene::{compound, field_infos, segment_info, segment_infos};

fn main() {
    let arg = std::env::args().nth(1).unwrap_or_else(|| usage());
    if let Err(e) = run(Path::new(&arg)) {
        eprintln!("ERROR: {e}");
        std::process::exit(1);
    }
}

fn usage() -> ! {
    eprintln!("usage: lucene-dump <index-directory>");
    std::process::exit(2);
}

fn run(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let names: Vec<String> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    let (segments_file, generation) = segment_infos::latest_segments_file(&names)
        .ok_or("no segments_N file found in directory")?;

    let bytes = std::fs::read(dir.join(&segments_file))?;
    let commit = segment_infos::read_commit(&bytes, generation)?;

    println!("=== {segments_file} (generation {generation}) ===");
    println!("format version : {}", commit.format);
    println!("written by     : Lucene {}", commit.lucene_version);
    println!("created major  : {}", commit.index_created_version_major);
    println!("commit id      : {}", hex(&commit.id));
    println!("sis version    : {}", commit.version);
    println!("name counter   : {}", commit.counter);
    println!("segments       : {}", commit.segments.len());
    if !commit.user_data.is_empty() {
        println!("user data      :");
        for (k, v) in &commit.user_data {
            println!("  {k} = {v}");
        }
    }

    for sci in &commit.segments {
        println!("\n--- segment {} (codec: {}) ---", sci.name, sci.codec);
        println!("id          : {}", hex(&sci.id));
        println!(
            "deletes     : hard={} soft={} delGen={}",
            sci.del_count, sci.soft_del_count, sci.del_gen
        );

        let si_bytes = std::fs::read(dir.join(format!("{}.si", sci.name)))?;
        let si = segment_info::read(&si_bytes, &sci.id)?;
        println!("maxDoc      : {}", si.max_doc);
        println!("luceneVer   : {} (min {})", si.version,
            si.min_version.map(|v| v.to_string()).unwrap_or_else(|| "-".into()));
        println!("compound    : {}  hasBlocks: {}  sortFields: {}",
            si.is_compound_file, si.has_blocks, si.num_sort_fields);
        if !si.attributes.is_empty() {
            println!("attributes  : {:?}", si.attributes);
        }
        if let Some(src) = si.diagnostics.get("source") {
            println!("diagnostics : source={src}, lucene.version={}",
                si.diagnostics.get("lucene.version").map(String::as_str).unwrap_or("?"));
        }
        println!("files       : {}", si.files.join(" "));

        // Field infos: either <seg>.fnm on disk, or inside <seg>.cfs via <seg>.cfe
        let fnm = load_virtual_file(dir, &sci.name, ".fnm", si.is_compound_file, &sci.id)?;
        let fields = field_infos::read(&fnm, &sci.id, "")?;
        println!("fields      : {}", fields.len());
        for f in &fields {
            let mut extras: Vec<String> = Vec::new();
            if f.doc_values != field_infos::DocValuesType::None {
                extras.push(format!("dv={:?}", f.doc_values));
            }
            if f.point_data_dims > 0 {
                extras.push(format!("points={}d/{}B", f.point_data_dims, f.point_num_bytes));
            }
            if f.vector_dimension > 0 {
                extras.push(format!("knn={}d", f.vector_dimension));
            }
            if f.soft_deletes {
                extras.push("soft-deletes".into());
            }
            if f.parent_field {
                extras.push("parent".into());
            }
            println!(
                "  #{:<3} {:<30} {:?} {}",
                f.number,
                f.name,
                f.index_options,
                extras.join(" ")
            );
        }
    }
    println!("\nOK: all headers, ids, suffixes and CRC32 footers verified.");
    Ok(())
}

/// Read `<segment><ext>` either directly or out of the compound file.
fn load_virtual_file(
    dir: &Path,
    segment: &str,
    ext: &str,
    compound: bool,
    seg_id: &[u8; 16],
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let direct = dir.join(format!("{segment}{ext}"));
    if direct.exists() {
        return Ok(std::fs::read(direct)?);
    }
    if !compound {
        return Err(format!("{segment}{ext}: not found and segment is not compound").into());
    }
    let cfe = std::fs::read(dir.join(format!("{segment}.cfe")))?;
    let entries: BTreeMap<String, compound::FileEntry> = compound::read_entries(&cfe, seg_id)?;
    let entry = entries
        .get(ext)
        .ok_or_else(|| format!("{ext} not in compound entries: {:?}", entries.keys()))?;
    let cfs = std::fs::read(dir.join(format!("{segment}.cfs")))?;
    let start = entry.offset as usize;
    let end = start + entry.length as usize;
    Ok(cfs.get(start..end).ok_or("cfs slice out of range")?.to_vec())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
