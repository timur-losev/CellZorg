// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   usage/SearchUsage.java, usage/SearchUsageHolder.java
//   action/admin/cluster/stats/SearchUsageStats.java (add, toXContent)
//   action/admin/cluster/stats/ExtendedSearchUsageStats.java (merge, toXContent)
//   action/admin/cluster/stats/ExtendedSearchUsageLongCounter.java (toXContent)
//
// What the search requests of this node used: each search body parsed
// (RestSearchAction, RestMultiSearchAction) collects the names of its
// queries, sections, rescorers and retrievers in a SearchUsage, which the
// node's holder counts once the body has parsed. `GET /_cluster/stats`
// reports the counts under indices.search.
//
// The holder keeps its counters in ConcurrentHashMaps and the response
// copies them into HashMaps: the iteration orders of both are modelled
// here, as they decide the order of the keys in the response.
//
// JVM artifact: the LongAdder counters and the concurrent maps exist for
// lock-free updates from many threads; one mutex over plain counters
// counts the same.

use std::collections::BTreeMap;
use std::sync::Mutex;

use core_codec_lucene::java_hash::{string_hash_code, JavaHashSet};
use es_index::stats::{JavaHashMap, XContentBuilder};

/// SearchUsage.SECTION_NAME / RETRIEVERS_NAME
const SECTION_NAME: &str = "section";
const RETRIEVERS_NAME: &str = "retrievers";

/// SearchUsage: what one search body used. Sets as HashSets, filled in
/// the order the body's parse met them (the order the holder counts them
/// in).
#[derive(Default)]
pub struct SearchUsage {
    queries: JavaHashSet,
    rescorers: JavaHashSet,
    sections: JavaHashSet,
    retrievers: JavaHashSet,
    /// category -> name -> values (ExtendedUsageTracker)
    extended: JavaHashMap<JavaHashMap<JavaHashSet>>,
}

impl SearchUsage {
    pub fn track_query_usage(&mut self, query: &str) {
        self.queries.insert(query);
    }

    pub fn track_section_usage(&mut self, section: &str) {
        self.sections.insert(section);
    }

    /// trackSectionUsage(section, extra): the section, and `extra` under
    /// the extended "section" category.
    pub fn track_section_usage_with(&mut self, section: &str, extra: &str) {
        self.sections.insert(section);
        self.extended_names(SECTION_NAME, section).insert(extra);
    }

    pub fn track_rescorer_usage(&mut self, name: &str) {
        self.rescorers.insert(name);
    }

    /// trackRetrieverUsage, then trackRetrieverExtendedDataUsage with the
    /// retriever's extended usage fields (none for the server's
    /// retrievers): the retriever's entry exists, without values.
    pub fn track_retriever_usage(&mut self, retriever: &str) {
        self.retrievers.insert(retriever);
        self.extended_names(RETRIEVERS_NAME, retriever);
    }

    /// computeIfAbsent(category, HashMap::new).computeIfAbsent(name, HashSet::new)
    fn extended_names(&mut self, category: &str, name: &str) -> &mut JavaHashSet {
        if !self.extended.contains_key(category) {
            self.extended.merge(category, JavaHashMap::new(), |old, _| old);
        }
        let names = self.extended.get_mut(category).expect("present");
        if !names.contains_key(name) {
            names.merge(name, JavaHashSet::new(), |old, _| old);
        }
        names.get_mut(name).expect("present")
    }
}

/// The iteration order of a ConcurrentHashMap's keys: a table of 16 bins
/// at first, a new key appended to its bin, the table doubled once the
/// count reaches 3/4 of it (addCount: `s >= sizeCtl`). A resize splits
/// each bin into its low and high halves as transfer does: the bin's
/// last run of nodes that go to the same half stays in order at the end
/// of that half, the nodes before it are prepended to their half one by
/// one (so they come out reversed).
#[derive(Debug, Clone)]
struct ChmOrder {
    bins: Vec<Vec<String>>,
    count: usize,
}

impl ChmOrder {
    fn new() -> Self {
        Self { bins: vec![Vec::new(); 16], count: 0 }
    }

    fn spread(k: &str) -> usize {
        let h = string_hash_code(k) as u32;
        ((h ^ (h >> 16)) & 0x7fff_ffff) as usize
    }

    fn insert(&mut self, k: &str) {
        let n = self.bins.len();
        let bin = &mut self.bins[Self::spread(k) & (n - 1)];
        if bin.iter().any(|x| x == k) {
            return;
        }
        bin.push(k.to_string());
        self.count += 1;
        // sizeCtl = n - (n >>> 2)
        if self.count >= n - (n >> 2) {
            self.transfer();
        }
    }

    fn transfer(&mut self) {
        let n = self.bins.len();
        let mut next: Vec<Vec<String>> = vec![Vec::new(); 2 * n];
        for (i, bin) in self.bins.iter().enumerate() {
            if bin.is_empty() {
                continue;
            }
            let high = |k: &String| Self::spread(k) & n != 0;
            // lastRun: where the bin's final run of same-half nodes starts
            let mut last_run = 0;
            for j in 1..bin.len() {
                if high(&bin[j]) != high(&bin[j - 1]) {
                    last_run = j;
                }
            }
            let (mut low, mut hi): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
            if high(&bin[last_run]) {
                hi.extend(bin[last_run..].iter().cloned());
            } else {
                low.extend(bin[last_run..].iter().cloned());
            }
            for k in &bin[..last_run] {
                if high(k) {
                    hi.insert(0, k.clone());
                } else {
                    low.insert(0, k.clone());
                }
            }
            next[i] = low;
            next[i + n] = hi;
        }
        self.bins = next;
    }

    fn iter(&self) -> impl Iterator<Item = &str> {
        self.bins.iter().flat_map(|b| b.iter().map(String::as_str))
    }

    fn len(&self) -> usize {
        self.count
    }
}

/// A ConcurrentHashMap<String, V>: its values, iterated in its order.
#[derive(Debug, Clone)]
struct Chm<V> {
    order: ChmOrder,
    values: BTreeMap<String, V>,
}

impl<V> Chm<V> {
    fn new() -> Self {
        Self { order: ChmOrder::new(), values: BTreeMap::new() }
    }

    /// computeIfAbsent(key, k -> make())
    fn compute_if_absent(&mut self, key: &str, make: impl FnOnce() -> V) -> &mut V {
        if !self.values.contains_key(key) {
            self.order.insert(key);
            self.values.insert(key.to_string(), make());
        }
        self.values.get_mut(key).expect("present")
    }

    fn iter(&self) -> impl Iterator<Item = (&str, &V)> + '_ {
        self.order.iter().map(move |k| (k, &self.values[k]))
    }

    fn len(&self) -> usize {
        self.order.len()
    }
}

#[derive(Debug)]
struct Counters {
    total: i64,
    queries: Chm<i64>,
    rescorers: Chm<i64>,
    sections: Chm<i64>,
    retrievers: Chm<i64>,
    extended: Chm<Chm<Chm<i64>>>,
}

/// SearchUsageHolder: the node's search usage counts.
#[derive(Debug)]
pub struct SearchUsageHolder {
    counters: Mutex<Counters>,
}

impl Default for SearchUsageHolder {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchUsageHolder {
    pub fn new() -> Self {
        Self {
            counters: Mutex::new(Counters {
                total: 0,
                queries: Chm::new(),
                rescorers: Chm::new(),
                sections: Chm::new(),
                retrievers: Chm::new(),
                extended: Chm::new(),
            }),
        }
    }

    /// updateUsage: one more search, each of its names counted once.
    pub fn update_usage(&self, usage: &SearchUsage) {
        let mut c = self.counters.lock().unwrap();
        c.total += 1;
        for s in usage.sections.iter() {
            *c.sections.compute_if_absent(s, || 0) += 1;
        }
        for q in usage.queries.iter() {
            *c.queries.compute_if_absent(q, || 0) += 1;
        }
        for r in usage.rescorers.iter() {
            *c.rescorers.compute_if_absent(r, || 0) += 1;
        }
        for r in usage.retrievers.iter() {
            *c.retrievers.compute_if_absent(r, || 0) += 1;
        }
        // updateExtendedUsage: only the values are counted
        for (category, names) in usage.extended.iter() {
            for (name, values) in names.iter() {
                for value in values.iter() {
                    let names = c.extended.compute_if_absent(category, Chm::new);
                    let values = names.compute_if_absent(name, Chm::new);
                    *values.compute_if_absent(value, || 0) += 1;
                }
            }
        }
    }

    /// getSearchUsageStats, then what ClusterStatsIndices makes of the
    /// node's stats: `new SearchUsageStats().add(...)`.
    pub fn cluster_stats(&self) -> SearchUsageStats {
        let c = self.counters.lock().unwrap();
        // getSearchUsageStats: Maps.newMapWithExpectedSize(size), filled
        // in the concurrent map's order
        let node_map = |m: &Chm<i64>| {
            let mut out = JavaHashMap::with_expected_size(m.len());
            for (k, v) in m.iter() {
                out.put(k, *v);
            }
            out
        };
        let mut node_extended: Vec<(String, JavaHashMap<JavaHashMap<i64>>)> = Vec::new();
        for (category, names) in c.extended.iter() {
            let mut name_map = sized_map(names.len());
            for (name, values) in names.iter() {
                let mut value_map = sized_map(values.len());
                for (value, n) in values.iter() {
                    value_map.put(value, *n);
                }
                name_map.put(name, value_map);
            }
            node_extended.push((category.to_string(), name_map));
        }
        let mut node_extended_map = sized_map(node_extended.len());
        for (category, names) in node_extended {
            node_extended_map.put(&category, names);
        }

        // SearchUsageStats.add into empty HashMaps: merge
        let add = |from: &JavaHashMap<i64>| {
            let mut out: JavaHashMap<i64> = JavaHashMap::new();
            for (k, v) in from.iter() {
                out.merge(k, *v, |a, b| a + b);
            }
            out
        };
        // ExtendedSearchUsageStats.merge: a new category takes the node's
        // map as it is
        let mut extended: JavaHashMap<JavaHashMap<JavaHashMap<i64>>> = JavaHashMap::new();
        for (category, names) in node_extended_map.iter() {
            extended.merge(category, names.clone(), |old, _| old);
        }
        SearchUsageStats {
            total: c.total,
            queries: add(&node_map(&c.queries)),
            rescorers: add(&node_map(&c.rescorers)),
            sections: add(&node_map(&c.sections)),
            retrievers: add(&node_map(&c.retrievers)),
            extended,
        }
    }
}

/// SearchUsageStats as the cluster stats response holds it.
#[derive(Debug, Clone)]
pub struct SearchUsageStats {
    total: i64,
    queries: JavaHashMap<i64>,
    rescorers: JavaHashMap<i64>,
    sections: JavaHashMap<i64>,
    retrievers: JavaHashMap<i64>,
    extended: JavaHashMap<JavaHashMap<JavaHashMap<i64>>>,
}

/// SearchUsageHolder.unmodifiableMap(in, mapper): `new HashMap<>(in.size())`
fn sized_map<V>(len: usize) -> JavaHashMap<V> {
    JavaHashMap::with_capacity(len)
}

fn counts(b: &mut XContentBuilder, name: &str, map: &JavaHashMap<i64>) {
    b.start_object(Some(name));
    for (k, v) in map.iter() {
        b.field_i64(k, *v);
    }
    b.end_object();
}

impl SearchUsageStats {
    /// SearchUsageStats.writeTo of this node's: each map in its order
    pub fn to_wire(&self) -> es_transport::cluster_stats::SearchUsage {
        let pairs = |m: &JavaHashMap<i64>| m.iter().map(|(k, v)| (k.to_string(), *v)).collect::<Vec<_>>();
        es_transport::cluster_stats::SearchUsage {
            queries: pairs(&self.queries),
            sections: pairs(&self.sections),
            total_search_count: self.total,
            rescorers: pairs(&self.rescorers),
            retrievers: pairs(&self.retrievers),
            extended: self
                .extended
                .iter()
                .map(|(category, names)| {
                    (category.to_string(), names.iter().map(|(name, values)| (name.to_string(), pairs(values))).collect())
                })
                .collect(),
        }
    }

    /// add of a node's SearchUsageStats read off the wire: its maps the
    /// HashMaps readMap sizes for their entries, iterated in their order;
    /// ExtendedSearchUsageStats.merge takes a new category's map as read
    /// and merges a known one into a copy, each name's counter into a copy
    /// of the values (ExtendedSearchUsageLongCounter.merge)
    pub fn add_node(&mut self, w: &es_transport::cluster_stats::SearchUsage) {
        let read = |m: &[(String, i64)]| {
            let mut out = JavaHashMap::with_expected_size(m.len());
            for (k, v) in m {
                out.put(k, *v);
            }
            out
        };
        let add = |into: &mut JavaHashMap<i64>, from: &JavaHashMap<i64>| {
            for (k, v) in from.iter() {
                into.merge(k, *v, |a, b| a + b);
            }
        };
        add(&mut self.queries, &read(&w.queries));
        add(&mut self.rescorers, &read(&w.rescorers));
        add(&mut self.sections, &read(&w.sections));
        add(&mut self.retrievers, &read(&w.retrievers));
        let mut categories: JavaHashMap<JavaHashMap<JavaHashMap<i64>>> = JavaHashMap::with_expected_size(w.extended.len());
        for (category, names) in &w.extended {
            let mut by_name = JavaHashMap::with_expected_size(names.len());
            for (name, values) in names {
                by_name.put(name, read(values));
            }
            categories.put(category, by_name);
        }
        for (category, names) in categories.iter() {
            match self.extended.get(category) {
                None => self.extended.merge(category, names.clone(), |old, _| old),
                Some(existing) => {
                    let mut merged = existing.copy();
                    for (name, values) in names.iter() {
                        let counter = match merged.get(name) {
                            None => values.clone(),
                            Some(mine) => {
                                let mut sum = mine.copy();
                                for (k, v) in values.iter() {
                                    sum.merge(k, *v, |a, b| a + b);
                                }
                                sum
                            }
                        };
                        merged.merge(name, counter, |_, new| new);
                    }
                    self.extended.merge(category, merged, |_, new| new);
                }
            }
        }
        self.total += w.total_search_count;
    }

    /// SearchUsageStats.toXContent
    pub fn to_xcontent(&self, b: &mut XContentBuilder) {
        b.start_object(Some("search"));
        b.field_i64("total", self.total);
        counts(b, "queries", &self.queries);
        counts(b, "rescorers", &self.rescorers);
        counts(b, "sections", &self.sections);
        counts(b, "retrievers", &self.retrievers);
        // ExtendedSearchUsageStats, its metrics ExtendedSearchUsageLongCounter
        b.start_object(Some("extended"));
        for (category, names) in self.extended.iter() {
            b.start_object(Some(category));
            for (name, values) in names.iter() {
                counts(b, name, values);
            }
            b.end_object();
        }
        b.end_object();
        b.end_object();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(h: &SearchUsageHolder) -> String {
        let mut b = XContentBuilder::new(false);
        b.start_object(None);
        h.cluster_stats().to_xcontent(&mut b);
        b.end_object();
        b.into_string()
    }

    #[test]
    fn counts_each_name_once_per_search() {
        let h = SearchUsageHolder::new();
        assert_eq!(
            render(&h),
            r#"{"search":{"total":0,"queries":{},"rescorers":{},"sections":{},"retrievers":{},"extended":{}}}"#
        );
        let mut u = SearchUsage::default();
        u.track_query_usage("match");
        u.track_query_usage("bool");
        u.track_query_usage("match");
        u.track_section_usage("query");
        u.track_section_usage_with("sort", "field_sort");
        u.track_retriever_usage("standard");
        h.update_usage(&u);
        h.update_usage(&SearchUsage::default());
        assert_eq!(
            render(&h),
            r#"{"search":{"total":2,"queries":{"bool":1,"match":1},"rescorers":{},"sections":{"query":1,"sort":1},"retrievers":{"standard":1},"extended":{"section":{"sort":{"field_sort":1}}}}}"#
        );
    }

    #[test]
    fn a_resize_reverses_the_nodes_before_the_last_run() {
        // four keys of one 16-table bin: "Aa", "BB" share a hash; pick keys
        // by hash so the bin splits low, high, low, low on doubling
        let mut keys: Vec<String> = Vec::new();
        let mut i = 0u32;
        while keys.len() < 4 {
            let k = format!("k{i}");
            let h = ChmOrder::spread(&k);
            let want_high = keys.len() == 1;
            if h & 15 == 3 && (h & 16 != 0) == want_high {
                keys.push(k);
            }
            i += 1;
        }
        let mut o = ChmOrder::new();
        for k in &keys {
            o.insert(k);
        }
        o.transfer();
        // last run: keys[2..] (both low); before it keys[0] (low) and
        // keys[1] (high) are prepended to their halves
        let order: Vec<&str> = o.iter().collect();
        assert_eq!(order, vec![keys[0].as_str(), keys[2].as_str(), keys[3].as_str(), keys[1].as_str()]);
    }
}
