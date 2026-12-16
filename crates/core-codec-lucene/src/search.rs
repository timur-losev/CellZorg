// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/core/src/java/org/apache/lucene/search/similarities/BM25Similarity.java
//   lucene/core/src/java/org/apache/lucene/util/SmallFloat.java (byte4ToInt)
//   (TermQuery / BooleanQuery scoring semantics)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// Minimal search runtime: TermQuery and BooleanQuery (must / should /
// must_not) scored with BM25 (k1=1.2, b=0.75), top-k by (score desc, doc
// asc). Float operations mirror Lucene's exactly so scores are bit-equal.

use std::collections::BTreeMap;

use crate::reader::SegmentHandle;

// ---------------- SmallFloat decode ----------------

fn int4_to_long(i: i64) -> i64 {
    let bits = i & 0x07;
    let shift = (i >> 3) - 1;
    if shift == -1 {
        bits
    } else {
        (bits | 0x08) << shift
    }
}

const MAX_INT4: i64 = 231;
const NUM_FREE_VALUES: i64 = 255 - MAX_INT4;

/// SmallFloat.byte4ToInt.
pub fn byte4_to_int(b: u8) -> i64 {
    let i = b as i64;
    if i < NUM_FREE_VALUES {
        i
    } else {
        NUM_FREE_VALUES + int4_to_long(i - NUM_FREE_VALUES)
    }
}

// ---------------- BM25 ----------------

pub struct Bm25Scorer {
    weight: f32,
    cache: [f32; 256],
}

impl Bm25Scorer {
    /// Mirror of BM25Similarity.scorer with boost 1, k1 1.2, b 0.75.
    pub fn new(doc_freq: u64, doc_count: u64, sum_total_term_freq: u64) -> Self {
        let k1 = 1.2f32;
        let b = 0.75f32;
        let idf = (1f64 + (doc_count as f64 - doc_freq as f64 + 0.5) / (doc_freq as f64 + 0.5))
            .ln() as f32;
        let avgdl = (sum_total_term_freq as f64 / doc_count as f64) as f32;
        let mut cache = [0f32; 256];
        for (i, c) in cache.iter_mut().enumerate() {
            let length = byte4_to_int(i as u8) as f32;
            *c = 1f32 / (k1 * ((1f32 - b) + b * length / avgdl));
        }
        Bm25Scorer { weight: idf, cache }
    }

    /// BM25Scorer.score: weight - weight / (1 + freq * normInverse).
    pub fn score(&self, freq: f32, encoded_norm: i64) -> f32 {
        let norm_inverse = self.cache[(encoded_norm as u8) as usize];
        self.weight - self.weight / (1f32 + freq * norm_inverse)
    }
}

// ---------------- queries ----------------

pub enum Query {
    Term { field: String, term: Vec<u8> },
    Bool { must: Vec<Query>, should: Vec<Query>, must_not: Vec<Query> },
}

pub struct Hit {
    pub doc: i32,
    pub score: f32,
}

/// Per-doc scored match set (None score contribution for pure filters).
type Matches = BTreeMap<i32, f32>;

fn execute(
    seg: &mut SegmentHandle,
    fields: &mut BTreeMap<String, crate::reader::FieldSearchData>,
    q: &Query,
) -> Result<Matches, Box<dyn std::error::Error>> {
    match q {
        Query::Term { field, term } => {
            if !fields.contains_key(field) {
                let data = seg.load_field(field)?;
                fields.insert(field.clone(), data);
            }
            let data = &fields[field];
            let mut out = Matches::new();
            if let Some(state) = data.terms.get(term) {
                let scorer = Bm25Scorer::new(
                    state.doc_freq as u64,
                    data.doc_count as u64,
                    data.sum_total_term_freq,
                );
                let plist = seg.postings(field, &state.clone())?;
                let data = &fields[field];
                for (doc, freq) in plist {
                    let norm = data.norms[doc as usize];
                    out.insert(doc, scorer.score(freq as f32, norm));
                }
            }
            Ok(out)
        }
        Query::Bool { must, should, must_not } => {
            let mut acc: Option<Matches> = None;
            // must: intersection, scores summed
            for sub in must {
                let m = execute(seg, fields, sub)?;
                acc = Some(match acc {
                    None => m,
                    Some(prev) => prev
                        .into_iter()
                        .filter_map(|(d, s)| m.get(&d).map(|s2| (d, s + s2)))
                        .collect(),
                });
            }
            // should: union; with must present, only adds score to existing docs
            let mut should_scores = Matches::new();
            for sub in should {
                let m = execute(seg, fields, sub)?;
                for (d, s) in m {
                    *should_scores.entry(d).or_insert(0f32) += s;
                }
            }
            let mut result = match acc {
                Some(musted) => {
                    let mut r = musted;
                    for (d, s) in &should_scores {
                        if let Some(v) = r.get_mut(d) {
                            *v += *s;
                        }
                    }
                    r
                }
                None => should_scores,
            };
            for sub in must_not {
                let m = execute(seg, fields, sub)?;
                for d in m.keys() {
                    result.remove(d);
                }
            }
            Ok(result)
        }
    }
}

/// Run a query, returning the top-k hits (score desc, docID asc).
pub fn search(
    seg: &mut SegmentHandle,
    q: &Query,
    k: usize,
) -> Result<Vec<Hit>, Box<dyn std::error::Error>> {
    let mut fields = BTreeMap::new();
    let matches = execute(seg, &mut fields, q)?;
    let mut hits: Vec<Hit> = matches.into_iter().map(|(doc, score)| Hit { doc, score }).collect();
    hits.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .expect("scores are finite")
            .then(a.doc.cmp(&b.doc))
    });
    hits.truncate(k);
    Ok(hits)
}
