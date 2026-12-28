// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   index/search/stats/ShardFieldUsageTracker.java (createSession, stats, the session's close)
//   index/search/stats/FieldUsageStats.java (PerFieldUsageStats, total, toXContent)
//   index/shard/IndexShard.java (shardUuid, shardCreationTime, fieldUsageStats)
//   search/internal/FieldUsageTrackingDirectoryReader.java (FieldUsageNotifier: which reader
//     calls count as which use)
//
// A shard's field usage: each searcher handed out for an external
// operation (a search, its fetch, a term vectors or get request) carries
// a session that notes which structures of which fields it used; closing
// the session counts each noted use once, and `any` once for a field it
// used at all (`proximity` for positions, offsets or payloads).
//
// JVM artifact: LongAdder counters and concurrent maps become one mutex
// over the per-field counts, taken once per closed session.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use core_codec_lucene::reader_calls::{ReaderCall, FREQS, OFFSETS, PAYLOADS, POSITIONS};

/// FieldUsageStats.UsageContext: what a session noted for a field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PerField {
    pub terms: bool,
    pub postings: bool,
    pub term_frequencies: bool,
    pub positions: bool,
    pub offsets: bool,
    pub doc_values: bool,
    pub stored_fields: bool,
    pub norms: bool,
    pub payloads: bool,
    pub term_vectors: bool,
    pub points: bool,
    pub knn_vectors: bool,
    pub doc_values_skipper: bool,
}

/// FieldUsageStatsTrackingSession: the fields one searcher used.
#[derive(Clone, Debug, Default)]
pub struct Session {
    usages: BTreeMap<String, PerField>,
}

impl Session {
    pub fn new() -> Self {
        Session::default()
    }

    fn field(&mut self, name: &str) -> &mut PerField {
        self.usages.entry(name.to_string()).or_default()
    }

    pub fn on_stored_fields_used(&mut self, field: &str) {
        self.field(field).stored_fields = true;
    }

    pub fn on_term_vectors_used(&mut self, field: &str) {
        self.field(field).term_vectors = true;
    }

    pub fn on_doc_values_used(&mut self, field: &str) {
        self.field(field).doc_values = true;
    }

    pub fn on_knn_vectors_used(&mut self, field: &str) {
        self.field(field).knn_vectors = true;
    }

    /// FieldUsageTrackingLeafReader: the notification a reader call makes
    /// (FieldUsageTrackingTermsEnum.checkPostingsFlags for postings).
    pub fn on_reader_call(&mut self, call: &ReaderCall) {
        match call {
            ReaderCall::Terms(f) => self.field(f).terms = true,
            ReaderCall::TermFrequencies(f) => self.field(f).term_frequencies = true,
            ReaderCall::Postings { field, flags } => {
                let pf = self.field(field);
                pf.postings = true;
                // PostingsEnum.featureRequested
                let requested = |feature: u8| flags & feature == feature;
                if requested(FREQS) {
                    pf.term_frequencies = true;
                }
                if requested(POSITIONS) {
                    pf.positions = true;
                }
                if requested(OFFSETS) {
                    pf.offsets = true;
                }
                if requested(PAYLOADS) {
                    pf.payloads = true;
                }
            }
            ReaderCall::Norms(f) => self.field(f).norms = true,
            ReaderCall::PointValues(f) => self.field(f).points = true,
            ReaderCall::DocValues(f) => self.field(f).doc_values = true,
            // the tracking reader leaves getNumericDocValues to its
            // delegate: single-valued numeric doc values (_version,
            // _seq_no, _primary_term) are not counted
            ReaderCall::NumericDocValues(_) => {}
            ReaderCall::DocValuesSkipper(f) => self.field(f).doc_values_skipper = true,
            ReaderCall::VectorValues(f) => self.field(f).knn_vectors = true,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.usages.is_empty()
    }

    /// Notes another session's uses in this one (one searcher's uses
    /// noted in parts).
    pub fn merge(&mut self, other: &Session) {
        for (name, u) in &other.usages {
            let mine = self.field(name);
            mine.terms |= u.terms;
            mine.postings |= u.postings;
            mine.term_frequencies |= u.term_frequencies;
            mine.positions |= u.positions;
            mine.offsets |= u.offsets;
            mine.doc_values |= u.doc_values;
            mine.stored_fields |= u.stored_fields;
            mine.norms |= u.norms;
            mine.payloads |= u.payloads;
            mine.term_vectors |= u.term_vectors;
            mine.points |= u.points;
            mine.knn_vectors |= u.knn_vectors;
            mine.doc_values_skipper |= u.doc_values_skipper;
        }
    }
}

/// FieldUsageStats.PerFieldUsageStats
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PerFieldUsageStats {
    pub any: i64,
    pub proximity: i64,
    pub terms: i64,
    pub postings: i64,
    pub term_frequencies: i64,
    pub positions: i64,
    pub offsets: i64,
    pub doc_values: i64,
    pub stored_fields: i64,
    pub norms: i64,
    pub payloads: i64,
    pub term_vectors: i64,
    pub points: i64,
    pub knn_vectors: i64,
    pub doc_values_skipper: i64,
}

impl PerFieldUsageStats {
    /// PerFieldUsageStats.add
    pub fn add(&self, o: &PerFieldUsageStats) -> PerFieldUsageStats {
        PerFieldUsageStats {
            any: self.any + o.any,
            proximity: self.proximity + o.proximity,
            terms: self.terms + o.terms,
            postings: self.postings + o.postings,
            term_frequencies: self.term_frequencies + o.term_frequencies,
            positions: self.positions + o.positions,
            offsets: self.offsets + o.offsets,
            doc_values: self.doc_values + o.doc_values,
            stored_fields: self.stored_fields + o.stored_fields,
            norms: self.norms + o.norms,
            payloads: self.payloads + o.payloads,
            term_vectors: self.term_vectors + o.term_vectors,
            points: self.points + o.points,
            knn_vectors: self.knn_vectors + o.knn_vectors,
            doc_values_skipper: self.doc_values_skipper + o.doc_values_skipper,
        }
    }

    /// PerFieldUsageStats.toXContent (a fragment: the members of the
    /// object the caller opens)
    pub fn to_json_members(&self) -> String {
        format!(
            "\"any\":{},\"inverted_index\":{{\"terms\":{},\"postings\":{},\"term_frequencies\":{},\"positions\":{},\
             \"offsets\":{},\"payloads\":{},\"proximity\":{}}},\"stored_fields\":{},\"doc_values\":{},\
             \"doc_values_skipper\":{},\"points\":{},\"norms\":{},\"term_vectors\":{},\"knn_vectors\":{}",
            self.any,
            self.terms,
            self.postings,
            self.term_frequencies,
            self.positions,
            self.offsets,
            self.payloads,
            self.proximity,
            self.stored_fields,
            self.doc_values,
            self.doc_values_skipper,
            self.points,
            self.norms,
            self.term_vectors,
            self.knn_vectors
        )
    }
}

/// FieldUsageStats.toXContent: the totals over every field
/// (`all_fields`), then each field by name.
pub fn stats_to_json(stats: &BTreeMap<String, PerFieldUsageStats>) -> String {
    let total = stats.values().fold(PerFieldUsageStats::default(), |t, v| t.add(v));
    let fields: Vec<String> = stats.iter().map(|(k, v)| format!("{}:{{{}}}", json_string(k), v.to_json_members())).collect();
    format!("{{\"all_fields\":{{{}}},\"fields\":{{{}}}}}", total.to_json_members(), fields.join(","))
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).expect("a string serializes")
}

/// ShardFieldUsageTracker, with the shard instance's identity
/// (IndexShard.shardUuid, a random id per shard instance, and
/// shardCreationTime).
#[derive(Debug)]
pub struct ShardFieldUsageTracker {
    pub tracking_id: String,
    pub started_at_millis: i64,
    per_field: Mutex<HashMap<String, PerFieldUsageStats>>,
}

impl Default for ShardFieldUsageTracker {
    fn default() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        ShardFieldUsageTracker {
            tracking_id: crate::uuids::random_base64_uuid(),
            started_at_millis: now,
            per_field: Mutex::new(HashMap::new()),
        }
    }
}

impl ShardFieldUsageTracker {
    /// FieldUsageStatsTrackingSession.close: each use once, `any` for a
    /// field with a use, `proximity` for one with positions, offsets or
    /// payloads.
    pub fn close(&self, session: Session) {
        let mut per_field = self.per_field.lock().unwrap();
        for (name, pf) in session.usages {
            let s = per_field.entry(name).or_default();
            let mut any = false;
            let mut proximity = false;
            let mut count = |used: bool, counter: &mut i64| {
                if used {
                    any = true;
                    *counter += 1;
                }
            };
            count(pf.terms, &mut s.terms);
            count(pf.postings, &mut s.postings);
            count(pf.term_frequencies, &mut s.term_frequencies);
            count(pf.positions, &mut s.positions);
            count(pf.offsets, &mut s.offsets);
            count(pf.doc_values, &mut s.doc_values);
            count(pf.doc_values_skipper, &mut s.doc_values_skipper);
            count(pf.stored_fields, &mut s.stored_fields);
            count(pf.norms, &mut s.norms);
            count(pf.payloads, &mut s.payloads);
            count(pf.points, &mut s.points);
            count(pf.term_vectors, &mut s.term_vectors);
            count(pf.knn_vectors, &mut s.knn_vectors);
            proximity |= pf.positions || pf.offsets || pf.payloads;
            if any {
                s.any += 1;
            }
            if proximity {
                s.proximity += 1;
            }
        }
    }

    /// ShardFieldUsageTracker.stats: every field, or those the patterns
    /// match (Regex.simpleMatch)
    pub fn stats(&self, fields: &[String]) -> BTreeMap<String, PerFieldUsageStats> {
        self.per_field
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| fields.is_empty() || es_data::glob::simple_match_any(fields, name))
            .map(|(k, v)| (k.clone(), *v))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_sessions_count_as_one() {
        let tracker = ShardFieldUsageTracker::default();
        let mut first = Session::new();
        first.on_stored_fields_used("_id");
        let mut second = Session::new();
        second.on_stored_fields_used("_id");
        second.on_reader_call(&ReaderCall::Terms("_id".into()));
        first.merge(&second);
        tracker.close(first);
        let stats = tracker.stats(&[]);
        let id = &stats["_id"];
        assert_eq!((id.any, id.stored_fields, id.terms), (1, 1, 1));
    }

    #[test]
    fn a_session_counts_each_use_once() {
        let tracker = ShardFieldUsageTracker::default();
        let mut session = Session::new();
        session.on_reader_call(&ReaderCall::Terms("name".into()));
        session.on_reader_call(&ReaderCall::Postings { field: "name".into(), flags: POSITIONS });
        session.on_reader_call(&ReaderCall::Postings { field: "name".into(), flags: 0 });
        session.on_stored_fields_used("_id");
        tracker.close(session);
        let mut second = Session::new();
        second.on_reader_call(&ReaderCall::Norms("name".into()));
        tracker.close(second);
        let stats = tracker.stats(&[]);
        let name = stats["name"];
        assert_eq!((name.any, name.terms, name.postings, name.term_frequencies, name.positions), (2, 1, 1, 1, 1));
        assert_eq!((name.proximity, name.norms, name.offsets), (1, 1, 0));
        assert_eq!(stats["_id"].stored_fields, 1);
        assert_eq!(tracker.stats(&["_*".to_string()]).keys().collect::<Vec<_>>(), ["_id"]);
    }

    #[test]
    fn stats_render_with_the_totals_first() {
        let mut stats = BTreeMap::new();
        stats.insert("b".to_string(), PerFieldUsageStats { any: 1, doc_values: 1, ..Default::default() });
        stats.insert("a".to_string(), PerFieldUsageStats { any: 2, points: 2, ..Default::default() });
        let v: serde_json::Value = serde_json::from_str(&stats_to_json(&stats)).unwrap();
        assert_eq!(v["all_fields"]["any"], 3);
        assert_eq!(v["fields"]["a"]["points"], 2);
        assert_eq!(v["fields"]["b"]["inverted_index"]["proximity"], 0);
        assert!(stats_to_json(&stats).find("\"a\"").unwrap() < stats_to_json(&stats).find("\"b\"").unwrap());
    }
}
