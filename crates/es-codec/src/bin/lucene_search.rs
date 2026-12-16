// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the ported search runtime.
//
// Usage: lucene-search <index-dir> <k> <clause>...
//   clause := [must:|should:|not:]<field>:<term>   (default: should)
// Prints "rank docID scoreBitsHex score" per hit; score bits allow bit-exact
// comparison with the Java oracle.

use core_codec_lucene::reader::SegmentHandle;
use core_codec_lucene::search::{search, Query};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: lucene-search <index-dir> <k> <clause>...");
        std::process::exit(2);
    }
    let dir = std::path::Path::new(&args[0]);
    let k: usize = args[1].parse().expect("k");
    let mut must = Vec::new();
    let mut should = Vec::new();
    let mut must_not = Vec::new();
    for clause in &args[2..] {
        let (kind, rest) = if let Some(r) = clause.strip_prefix("must:") {
            ("must", r)
        } else if let Some(r) = clause.strip_prefix("should:") {
            ("should", r)
        } else if let Some(r) = clause.strip_prefix("not:") {
            ("not", r)
        } else {
            ("should", clause.as_str())
        };
        let (field, term) = rest.split_once(':').expect("clause must be field:term");
        let q = Query::Term { field: field.to_string(), term: term.as_bytes().to_vec() };
        match kind {
            "must" => must.push(q),
            "not" => must_not.push(q),
            _ => should.push(q),
        }
    }
    let query = if must.len() == 1 && should.is_empty() && must_not.is_empty() {
        must.pop().expect("one")
    } else if should.len() == 1 && must.is_empty() && must_not.is_empty() {
        should.pop().expect("one")
    } else {
        Query::Bool { must, should, must_not }
    };

    let mut seg = SegmentHandle::open(dir).expect("open index");
    let hits = search(&mut seg, &query, k).expect("search");
    for (rank, h) in hits.iter().enumerate() {
        println!("{} {} {:08x} {}", rank, h.doc, h.score.to_bits(), h.score);
    }
}
