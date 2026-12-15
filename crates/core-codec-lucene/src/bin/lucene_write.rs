// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the ported writers.
//
// Usage: lucene-write <output-directory>
// Writes a small single-segment vanilla-Lucene104 index for differential
// validation: Java must open it, CheckIndex must pass, and TermsDump must
// print exactly what we indexed.

use core_codec_lucene::segment_writer::{write_index, WriteDoc};

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: lucene-write <output-directory>");
        std::process::exit(2);
    });
    let docs: Vec<WriteDoc> = (0..60)
        .map(|i| WriteDoc {
            indexed: vec![
                ("tag".to_string(), if i % 2 == 0 { "even" } else { "odd" }.to_string()),
                ("uniq".to_string(), format!("u{i:03}")),
            ],
            stored: vec![("body".to_string(), format!("stored body of document {i}"))],
        })
        .collect();
    match write_index(std::path::Path::new(&dir), &docs) {
        Ok(files) => {
            println!("wrote {} docs, {} files:", 60, files.len());
            for f in files {
                println!("  {f}");
            }
        }
        Err(e) => {
            eprintln!("ERROR: {e}");
            std::process::exit(1);
        }
    }
}
