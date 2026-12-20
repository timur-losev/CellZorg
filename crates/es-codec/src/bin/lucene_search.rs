// SPDX-License-Identifier: AGPL-3.0-only
// Method: original CLI around the ported search runtime.
//
// Usage: lucene-search <index-dir> <k> <clause>...
//        lucene-search <index-dir> count <clause>...
//   clause := [must:|should:|not:|filter:]<spec>   (default: should)
//   spec   := <field>:<term> | <field>@<lo>..<hi> (long range) | <field>#<lo>..<hi> (int range)
//          | <field>~<w1>+<w2>+... (exact phrase)
// Opens the index like Elasticsearch (soft deletes on "__soft_deletes",
// fully-deleted segments dropped). Prints "rank docID scoreBitsHex score".

use core_codec_lucene::reader::IndexReader;
use core_codec_lucene::search::{count, search, Query};

fn parse_spec(spec: &str) -> Query {
    if let Some((field, words)) = spec.split_once('~') {
        let terms: Vec<Vec<u8>> = words.split('+').map(|w| w.as_bytes().to_vec()).collect();
        if terms.len() == 1 {
            // PhraseQuery.rewrite: single term -> TermQuery
            return Query::Term { field: field.to_string(), term: terms[0].clone() };
        }
        let positions = (0..terms.len() as i32).collect();
        return Query::Phrase { field: field.to_string(), terms, positions, slop: 0 };
    }
    if let Some((field, range)) = spec.split_once('#') {
        let (lo, hi) = range.split_once("..").expect("range must be lo..hi");
        return Query::IntRange {
            field: field.to_string(),
            lo: lo.parse().expect("lo"),
            hi: hi.parse().expect("hi"),
        };
    }
    if let Some((field, range)) = spec.split_once('@') {
        let (lo, hi) = range.split_once("..").expect("range must be lo..hi");
        return Query::LongRange {
            field: field.to_string(),
            lo: lo.parse().expect("lo"),
            hi: hi.parse().expect("hi"),
        };
    }
    let (field, term) = spec.split_once(':').expect("clause must be field:term");
    Query::Term { field: field.to_string(), term: term.as_bytes().to_vec() }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: lucene-search <index-dir> <k|count> <clause>...");
        std::process::exit(2);
    }
    let dir = std::path::Path::new(&args[0]);
    let (mut must, mut should, mut must_not, mut filter) = (vec![], vec![], vec![], vec![]);
    let mut kinds = Vec::new();
    for clause in &args[2..] {
        let (kind, rest) = ["must:", "should:", "not:", "filter:"]
            .iter()
            .find_map(|p| clause.strip_prefix(p).map(|r| (p.trim_end_matches(':'), r)))
            .unwrap_or(("should", clause.as_str()));
        kinds.push(kind);
        let q = parse_spec(rest);
        match kind {
            "must" => must.push(q),
            "not" => must_not.push(q),
            "filter" => filter.push(q),
            _ => should.push(q),
        }
    }
    // single must/should clause: Lucene rewrites the BooleanQuery to the clause
    let query = if kinds.len() == 1 && kinds[0] == "must" {
        must.pop().expect("one")
    } else if kinds.len() == 1 && kinds[0] == "should" {
        should.pop().expect("one")
    } else {
        Query::Bool { must, should, must_not, filter, minimum_should_match: 0 }
    };

    let mut reader = IndexReader::open(dir, Some("__soft_deletes")).expect("open index");
    if args[1] == "count" {
        println!("{}", count(&mut reader, &query).expect("count"));
        return;
    }
    let k: usize = args[1].parse().expect("k");
    let hits = search(&mut reader, &query, k).expect("search");
    for (rank, h) in hits.iter().enumerate() {
        println!("{} {} {:08x} {}", rank, h.doc, h.score.to_bits(), h.score);
    }
}
