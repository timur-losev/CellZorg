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
    // Trie-stressing corpus: ~12k terms with clustered prefixes to force
    // multi-level blocks, floor splitting, and all trie node shapes.
    let docs: Vec<WriteDoc> = (0..20000)
        .map(|i| {
            let mut indexed = vec![
                ("tag".to_string(), format!("t{:02}", i % 61)), // df ~16, < 256
                ("uniq".to_string(), format!("u{i:04}")),
            ];
            for j in 0..10 {
                // shared prefixes: cluster by (i % 37), then sparse labels
                let cluster = i % 37;
                indexed.push((
                    "kw".to_string(),
                    format!("c{cluster:02}-{:03}-{}", i / 37, (b'a' + j as u8) as char),
                ));
            }
            // a couple of shared hot terms for df > 1 in kw
            indexed.push(("kw".to_string(), format!("hot-{}", i % 7)));
            // widely-spaced sibling prefixes (xa/xm/xz) to exercise the
            // ARRAY child-save strategy in the trie
            indexed.push((
                "kw".to_string(),
                format!("x{}{:03}", ['a', 'm', 'z'][i % 3], i / 3),
            ));
            // text: 'common' in every doc (df=1000 -> full doc blocks with
            // freqs+positions), varied intra-doc freqs 1..4, rare terms, and
            // tail-only terms; ttf(common) ~ 2500 -> full PFOR position blocks
            let reps = 1 + i % 4;
            let text = format!(
                "{}lead{} common mid{} {}tail",
                "pre ".repeat(i % 3),
                i % 23,
                i % 7,
                "common ".repeat(reps),
            );
            WriteDoc {
                indexed,
                text: vec![("txt".to_string(), text)],
                stored: vec![("body".to_string(), format!("stored body of document {i}"))],
                dv_numeric: {
                    let mut v = vec![
                        ("seqno".to_string(), i as i64),
                        ("views".to_string(), (i as i64) * 7 - 3000),
                        ("constant".to_string(), 42),
                    ];
                    if i % 3 == 0 {
                        v.push(("sparse_third".to_string(), i as i64 * 11)); // SPARSE DISI
                    }
                    if i % 6 != 0 {
                        v.push(("mostly_there".to_string(), i as i64)); // DENSE DISI (5000/6000)
                    }
                    if i % 37 == 0 {
                        v.push(("rare".to_string(), i as i64)); // very sparse
                    }
                    v
                },
                points_long: vec![
                    ("seqno_pt".to_string(), i as i64),
                    ("scaled_pt".to_string(), (i as i64 % 711) - 300),
                ],
                dv_keyword: {
                    let mut v = vec![
                        ("tag".to_string(), format!("t{:02}", i % 61)), // indexed + dv
                        ("color".to_string(), ["red", "green", "blue"][i % 3].to_string()),
                        ("uniqkw".to_string(), format!("val-{i:04}-x")),
                    ];
                    if i % 5 == 0 {
                        v.push(("sparse_kw".to_string(), format!("sk{}", i % 13)));
                    }
                    v
                },
            }
        })
        .collect();
    let n = docs.len();
    match write_index(std::path::Path::new(&dir), &docs) {
        Ok(files) => {
            println!("wrote {} docs, {} files:", n, files.len());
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
