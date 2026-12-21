// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   lucene/suggest/src/java/org/apache/lucene/search/suggest/document/: NRTSuggester (lookup,
//   ScoringPathComparator, getMaxTopNSearcherQueueSize), CompletionScorer (accept, score),
//   TopSuggestDocsCollector, SuggestScoreDocPriorityQueue, FuzzyCompletionQuery (automaton, boost),
//   RegexCompletionQuery, ContextQuery (createWeight, toContextAutomaton, ContextCompletionWeight);
//   lucene/suggest/.../analyzing/FSTUtil.java (intersectPrefixPaths);
//   lucene/core/src/java/org/apache/lucene/util/fst/Util.java (TopNSearcher, FSTPath);
//   lucene/suggest/.../Lookup.java (CHARSEQUENCE_COMPARATOR)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port
//
// The search side of the completion postings format: a query automaton
// intersected with a segment's suggester FST gives the prefix paths, from
// which a top-N search over the FST's weights (lowest encoded weight
// first) collects (doc, surface form, score) suggestions.
//
// JVM artifacts replaced: FST.Arc objects reused through copyFrom and a
// scratch arc are an arc cursor here (the arcs of one node, read once, and
// an index into them); IntsRefBuilder copies are Vec<i32>. The TreeSet
// of paths keeps its comparator semantics (an equal path is not added).

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use crate::automaton::{self, Automaton, AutomatonError};
use crate::completion::{Suggester, WeightPayloadOutputs};
use crate::fst::{self, Outputs};
use crate::input::ByteSliceInput;
use crate::CorruptIndex;

type Out = (i64, Vec<u8>);
type Result<T> = std::result::Result<T, CorruptIndex>;

/// FST.END_LABEL
const END_LABEL: i32 = -1;
/// NRTSuggester.MAX_TOP_N_QUEUE_SIZE
const MAX_TOP_N_QUEUE_SIZE: i64 = 5000;

/// One arc as FST.Arc holds it: a node's real arc, or the END_LABEL arc of
/// a final arc's target.
#[derive(Clone, Debug)]
struct ArcInfo {
    label: i32,
    output: Out,
    next_final_output: Out,
    is_final: bool,
    /// the node it leads to (> 0), none otherwise
    target: i64,
}

/// An arc among its siblings (readFirstTargetArc / readNextArc).
#[derive(Clone, Debug)]
struct Arc {
    siblings: Rc<Vec<ArcInfo>>,
    idx: usize,
}

impl Arc {
    fn info(&self) -> &ArcInfo {
        &self.siblings[self.idx]
    }
    fn label(&self) -> i32 {
        self.info().label
    }
    fn output(&self) -> &Out {
        &self.info().output
    }
    fn is_last(&self) -> bool {
        self.idx + 1 == self.siblings.len()
    }
    fn next(&self) -> Arc {
        Arc { siblings: self.siblings.clone(), idx: self.idx + 1 }
    }
}

struct FstReader<'a> {
    suggester: &'a Suggester,
}

impl FstReader<'_> {
    /// FST.getFirstArc: the virtual arc into the start node.
    fn first_arc(&self) -> Arc {
        let fst = &self.suggester.fst;
        let no = WeightPayloadOutputs::no_output();
        let info = ArcInfo {
            label: 0,
            output: no.clone(),
            next_final_output: fst.empty_output.clone().unwrap_or_else(WeightPayloadOutputs::no_output),
            is_final: fst.empty_output.is_some(),
            target: fst.start_node,
        };
        Arc { siblings: Rc::new(vec![info]), idx: 0 }
    }

    /// FST.readFirstTargetArc: the END_LABEL arc of a final arc first,
    /// then the target node's arcs.
    fn first_target_arc(&self, follow: &Arc) -> Result<Arc> {
        let f = follow.info();
        let mut arcs = Vec::new();
        if f.is_final {
            arcs.push(ArcInfo {
                label: END_LABEL,
                output: f.next_final_output.clone(),
                next_final_output: WeightPayloadOutputs::no_output(),
                is_final: false,
                target: 0,
            });
        }
        if f.target > 0 {
            arcs.extend(self.real_arcs(f.target)?);
        }
        Ok(Arc { siblings: Rc::new(arcs), idx: 0 })
    }

    fn real_arcs(&self, node: i64) -> Result<Vec<ArcInfo>> {
        Ok(fst::read_node::<WeightPayloadOutputs>(&self.suggester.fst.bytes, node)?
            .into_iter()
            .map(|a| {
                let is_final = a.is_final();
                ArcInfo { label: a.label as i32, output: a.output, next_final_output: a.next_final_output, is_final, target: a.target }
            })
            .collect())
    }

    /// FST.findTargetArc for a real label.
    fn find_target_arc(&self, label: i32, follow: &Arc) -> Result<Option<Arc>> {
        let first = self.first_target_arc(follow)?;
        Ok(first.siblings.iter().position(|a| a.label == label).map(|idx| Arc { siblings: first.siblings.clone(), idx }))
    }

    /// Util.readCeilArc: the first real arc whose label is at least `label`.
    fn ceil_arc(&self, label: i32, follow: &Arc) -> Result<Option<Arc>> {
        let first = self.first_target_arc(follow)?;
        Ok(first
            .siblings
            .iter()
            .position(|a| a.label != END_LABEL && a.label >= label)
            .map(|idx| Arc { siblings: first.siblings.clone(), idx }))
    }
}

fn add(a: &Out, b: &Out) -> Out {
    WeightPayloadOutputs::add(a, b)
}

/// FSTUtil.Path
struct PrefixPath {
    state: i32,
    arc: Arc,
    output: Out,
    input: Vec<i32>,
}

/// FSTUtil.intersectPrefixPaths: the paths of the FST the automaton
/// accepts as prefixes, each where the automaton first accepts.
fn intersect_prefix_paths(a: &Automaton, fst: &FstReader) -> Result<Vec<PrefixPath>> {
    let mut end_nodes = Vec::new();
    if a.num_states() == 0 {
        return Ok(end_nodes);
    }
    let mut queue = vec![PrefixPath { state: 0, arc: fst.first_arc(), output: WeightPayloadOutputs::no_output(), input: Vec::new() }];
    while let Some(path) = queue.pop() {
        if a.is_accept(path.state) {
            end_nodes.push(path);
            continue;
        }
        for t in a.transitions(path.state) {
            if t.min == t.max {
                if let Some(next) = fst.find_target_arc(t.min, &path.arc)? {
                    let mut input = path.input.clone();
                    input.push(t.min);
                    let output = add(&path.output, next.output());
                    queue.push(PrefixPath { state: t.dest, arc: next, output, input });
                }
            } else {
                let mut next = fst.ceil_arc(t.min, &path.arc)?;
                while let Some(arc) = next {
                    if arc.label() > t.max {
                        break;
                    }
                    let mut input = path.input.clone();
                    input.push(arc.label());
                    let output = add(&path.output, arc.output());
                    let last = arc.is_last();
                    let following = (!last).then(|| arc.next());
                    queue.push(PrefixPath { state: t.dest, arc, output, input });
                    next = following;
                }
            }
        }
    }
    Ok(end_nodes)
}

/// Util.FSTPath
#[derive(Clone)]
struct FstPath {
    arc: Arc,
    output: Out,
    input: Vec<i32>,
    boost: f32,
    /// the context the path's prefix matched (ContextQuery), if any
    context: Option<Rc<str>>,
    /// the length of the surface form in the output, once seen (-1 before)
    payload: i32,
}

/// CompletionScorer.score
fn completion_score(weight: f32, boost: f32) -> f32 {
    if boost == 0.0 {
        return weight;
    }
    if weight == 0.0 {
        return boost;
    }
    weight * boost
}

/// NRTSuggester.decode
fn decode(output: i64) -> i64 {
    i32::MAX as i64 - output
}

fn path_score(p: &FstPath) -> f32 {
    completion_score(decode(p.output.0) as f32, p.boost)
}

/// The key of a path in the TreeSet: NRTSuggester.ScoringPathComparator
/// (the higher score first, then the input).
#[derive(Clone, Debug)]
struct PathKey {
    score: f32,
    input: Vec<i32>,
}

impl PartialEq for PathKey {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for PathKey {}
impl PartialOrd for PathKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for PathKey {
    fn cmp(&self, other: &Self) -> Ordering {
        // Float.compare(second, first)
        java_float_compare(other.score, self.score).then_with(|| self.input.cmp(&other.input))
    }
}

/// Float.compare: by value, -0.0 before 0.0, NaN last
pub(crate) fn java_float_compare(a: f32, b: f32) -> Ordering {
    match a.partial_cmp(&b) {
        Some(Ordering::Equal) | None => {
            let bits = |f: f32| if f.is_nan() { 0x7fc0_0000i32 } else { f.to_bits() as i32 };
            bits(a).cmp(&bits(b))
        }
        Some(o) => o,
    }
}

fn key(p: &FstPath) -> PathKey {
    PathKey { score: path_score(p), input: p.input.clone() }
}

/// Why a lookup stopped before it ran out of paths.
#[derive(Debug, PartialEq, Eq)]
pub struct CollectionTerminated;

/// A suggestion: the document (doc base included), its surface form, the
/// context its path matched (ContextQuery), and its score
/// (TopSuggestDocs.SuggestScoreDoc).
#[derive(Clone, Debug, PartialEq)]
pub struct SuggestScoreDoc {
    pub doc: i32,
    pub key: String,
    pub context: Option<String>,
    pub score: f32,
}

/// What a subclass overriding TopSuggestDocsCollector.collect decides:
/// whether a suggestion of the document (doc base included) goes on to
/// the queue. Every suggestion the lookup accepts is shown to it first.
pub trait CollectHook {
    fn collect(&mut self, doc: i32, key: &str, context: Option<&str>, score: f32) -> bool;
}

/// The collector itself: every suggestion goes to the queue.
impl CollectHook for () {
    fn collect(&mut self, _doc: i32, _key: &str, _context: Option<&str>, _score: f32) -> bool {
        true
    }
}

/// Lookup.CHARSEQUENCE_COMPARATOR: char by char (UTF-16 units)
fn char_sequence_compare(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// SuggestScoreDocPriorityQueue.lessThan
fn suggest_less_than(a: &SuggestScoreDoc, b: &SuggestScoreDoc) -> bool {
    if a.score == b.score {
        let cmp = char_sequence_compare(&a.key, &b.key);
        return if cmp != Ordering::Equal { cmp == Ordering::Greater } else { a.doc > b.doc };
    }
    a.score < b.score
}

/// TopSuggestDocsCollector, its collect overridable through the hook
/// (JVM artifact: subclassing, replaced by a hook the collector owns).
pub struct TopSuggestDocsCollector<H: CollectHook = ()> {
    num: usize,
    /// SuggestScoreDocPriorityQueue: a heap whose top is its least element
    heap: Vec<SuggestScoreDoc>,
    seen_surface_forms: Option<HashSet<String>>,
    pending: Vec<SuggestScoreDoc>,
    doc_base: i32,
    hook: H,
}

impl TopSuggestDocsCollector {
    /// `num` > 0
    pub fn new(num: usize, skip_duplicates: bool) -> Self {
        TopSuggestDocsCollector::with_hook(num, skip_duplicates, ())
    }
}

impl<H: CollectHook> TopSuggestDocsCollector<H> {
    /// `num` > 0
    pub fn with_hook(num: usize, skip_duplicates: bool, hook: H) -> Self {
        assert!(num > 0, "'num' must be > 0");
        TopSuggestDocsCollector {
            num,
            heap: Vec::new(),
            seen_surface_forms: skip_duplicates.then(HashSet::new),
            pending: Vec::new(),
            doc_base: 0,
            hook,
        }
    }

    pub fn hook(&self) -> &H {
        &self.hook
    }

    fn skip_duplicates(&self) -> bool {
        self.seen_surface_forms.is_some()
    }

    /// doSetNextReader
    pub fn set_doc_base(&mut self, doc_base: i32) {
        self.doc_base = doc_base;
    }

    /// collect: what the hook lets through, then insertWithOverflow; a
    /// suggestion the full queue rejects ends the segment's collection
    fn collect(&mut self, doc: i32, key: String, context: Option<&str>, score: f32) -> std::result::Result<(), CollectionTerminated> {
        let global = doc + self.doc_base;
        if !self.hook.collect(global, &key, context, score) {
            return Ok(());
        }
        let current = SuggestScoreDoc { doc: global, key, context: context.map(str::to_string), score };
        if self.heap.len() < self.num {
            self.heap_push(current);
            return Ok(());
        }
        if !suggest_less_than(&current, &self.heap[0]) {
            self.heap[0] = current;
            self.sift_down(0);
            return Ok(());
        }
        Err(CollectionTerminated)
    }

    fn heap_push(&mut self, e: SuggestScoreDoc) {
        self.heap.push(e);
        let mut i = self.heap.len() - 1;
        while i > 0 {
            let parent = (i - 1) / 2;
            if suggest_less_than(&self.heap[i], &self.heap[parent]) {
                self.heap.swap(i, parent);
                i = parent;
            } else {
                break;
            }
        }
    }

    fn sift_down(&mut self, mut i: usize) {
        let n = self.heap.len();
        loop {
            let (l, r) = (2 * i + 1, 2 * i + 2);
            let mut least = i;
            if l < n && suggest_less_than(&self.heap[l], &self.heap[least]) {
                least = l;
            }
            if r < n && suggest_less_than(&self.heap[r], &self.heap[least]) {
                least = r;
            }
            if least == i {
                return;
            }
            self.heap.swap(i, least);
            i = least;
        }
    }

    /// SuggestScoreDocPriorityQueue.getResults: the queue emptied, best first
    fn take_results(&mut self) -> Vec<SuggestScoreDoc> {
        let mut out = Vec::with_capacity(self.heap.len());
        while !self.heap.is_empty() {
            let last = self.heap.len() - 1;
            self.heap.swap(0, last);
            out.push(self.heap.pop().expect("non-empty"));
            self.sift_down(0);
        }
        out.reverse();
        out
    }

    /// finish (LeafCollector.finish after each segment): with duplicates
    /// skipped, the segment's results move to the pending ones
    pub fn finish_leaf(&mut self) {
        if let Some(seen) = &mut self.seen_surface_forms {
            seen.clear();
            let results = self.take_results();
            self.pending.extend(results);
        }
    }

    /// get: the best suggestions, a surface form once with duplicates
    /// skipped
    pub fn get(&mut self) -> Vec<SuggestScoreDoc> {
        if self.skip_duplicates() {
            let mut pending = std::mem::take(&mut self.pending);
            pending.sort_by(|a, b| {
                java_float_compare(b.score, a.score)
                    .then_with(|| char_sequence_compare(&a.key, &b.key))
                    .then_with(|| a.doc.cmp(&b.doc))
            });
            let mut seen = HashSet::new();
            let mut hits = Vec::new();
            for hit in pending {
                if seen.insert(hit.key.clone()) {
                    hits.push(hit);
                    if hits.len() == self.num {
                        break;
                    }
                }
            }
            hits
        } else {
            self.take_results()
        }
    }
}

/// How a query scores its matches (CompletionWeight.setNextMatch / boost
/// / context).
pub enum CompletionWeight {
    /// PrefixCompletionQuery, RegexCompletionQuery: no boost
    Plain,
    /// FuzzyCompletionQuery: the boost is the longest common prefix of the
    /// matched path and an analyzed form of the query
    Fuzzy { refs: Vec<Vec<i32>> },
    /// ContextQuery's ContextCompletionWeight: the boost of the longest
    /// query context the path starts with (0 without one) plus the inner
    /// query's over the rest of the path, after the context separator
    /// (and the separator label after it)
    Context {
        /// each query context's bytes and boost
        boosts: HashMap<Vec<i32>, f32>,
        /// their distinct lengths, longest first
        lengths: Vec<usize>,
        inner: Box<CompletionWeight>,
    },
}

/// ContextSuggestField.CONTEXT_SEPARATOR
pub const CONTEXT_SEPARATOR: i32 = 0x1d;
/// ConcatenateGraphFilter.SEP_LABEL
const SEP_LABEL: i32 = 0x1f;

impl CompletionWeight {
    /// setNextMatch, then boost() and context()
    fn set_next_match(&self, path_prefix: &[i32]) -> (f32, Option<Rc<str>>) {
        match self {
            CompletionWeight::Plain => (0.0, None),
            CompletionWeight::Fuzzy { refs } => {
                let mut max_count = 0;
                for r in refs {
                    let count = r.iter().zip(path_prefix).take_while(|(a, b)| a == b).count();
                    max_count = max_count.max(count);
                }
                (max_count as f32, None)
            }
            CompletionWeight::Context { boosts, lengths, inner } => {
                let (boost, offset) = lengths
                    .iter()
                    .filter(|&&len| len <= path_prefix.len())
                    .find_map(|&len| boosts.get(&path_prefix[..len]).map(|&b| (b, len)))
                    .unwrap_or((0.0, 0));
                // setInnerWeight: the context up to the separator, the rest
                // to the inner weight (a path without the separator leaves
                // the weight as it was: none here reach it)
                let Some(i) = path_prefix[offset..].iter().position(|&l| l == CONTEXT_SEPARATOR).map(|i| i + offset) else {
                    return (boost, None);
                };
                let context = (i > 0).then(|| {
                    let bytes: Vec<u8> = path_prefix[..i].iter().map(|&l| l as u8).collect();
                    Rc::from(String::from_utf8_lossy(&bytes).as_ref())
                });
                let mut rest = i + 1;
                if path_prefix.get(rest) == Some(&SEP_LABEL) {
                    rest += 1;
                }
                let (inner_boost, _) = inner.set_next_match(&path_prefix[rest.min(path_prefix.len())..]);
                (boost + inner_boost, context)
            }
        }
    }
}

/// ContextQuery.createWeight over an inner query's automaton and weight,
/// with the query contexts (bytes, boost, exact) added in order (a context
/// added again replaces the first): the union of each context (followed by
/// any string unless exact) and the context separator, an optional
/// separator label, then the inner automaton, determinized. An inner
/// automaton that accepts nothing makes a weight that matches nothing.
pub fn context_query(
    inner_automaton: Automaton,
    inner: CompletionWeight,
    contexts: &[(Vec<u8>, f32, bool)],
) -> std::result::Result<(Automaton, CompletionWeight), AutomatonError> {
    if automaton::is_empty(&inner_automaton) {
        return Ok((automaton::make_empty(), CompletionWeight::Plain));
    }
    let mut by_bytes: Vec<(Vec<i32>, f32, bool)> = Vec::with_capacity(contexts.len());
    for (bytes, boost, exact) in contexts {
        let key: Vec<i32> = bytes.iter().map(|&b| b as i32).collect();
        match by_bytes.iter_mut().find(|(k, _, _)| *k == key) {
            Some(slot) => *slot = (key, *boost, *exact),
            None => by_bytes.push((key, *boost, *exact)),
        }
    }
    let sep = automaton::make_char(CONTEXT_SEPARATOR);
    let match_all = automaton::repeat(automaton::make_any_string());
    let context_automaton = if by_bytes.is_empty() {
        automaton::concatenate(&[&match_all, &sep])?
    } else {
        let mut list = Vec::with_capacity(by_bytes.len());
        for (key, _, exact) in &by_bytes {
            let string = automaton::make_string(key);
            list.push(if *exact {
                automaton::concatenate(&[&string, &sep])?
            } else {
                automaton::concatenate(&[&string, &match_all, &sep])?
            });
        }
        automaton::union(&list.iter().collect::<Vec<_>>())?
    };
    let optional_sep_label = automaton::optional(automaton::make_char(SEP_LABEL));
    let a = automaton::concatenate(&[&context_automaton, &optional_sep_label, &inner_automaton])?;
    let a = automaton::determinize(a, automaton::DEFAULT_DETERMINIZE_WORK_LIMIT)?;
    let mut lengths: Vec<usize> = by_bytes.iter().map(|(k, _, _)| k.len()).collect();
    lengths.sort_unstable_by(|a, b| b.cmp(a));
    lengths.dedup();
    let boosts = by_bytes.into_iter().map(|(k, b, _)| (k, b)).collect();
    Ok((a, CompletionWeight::Context { boosts, lengths, inner: Box::new(inner) }))
}

/// One segment's leaf as the lookup reads it.
pub struct LeafSuggest<'a> {
    pub suggester: &'a Suggester,
    /// the live documents (None: all)
    pub live_docs: Option<&'a [bool]>,
    pub num_docs: i32,
    pub max_doc: i32,
}

/// NRTSuggester.lookup over one segment, collecting into `collector`.
pub fn lookup<H: CollectHook>(
    leaf: &LeafSuggest,
    automaton: &Automaton,
    weight: &CompletionWeight,
    collector: &mut TopSuggestDocsCollector<H>,
) -> Result<std::result::Result<(), CollectionTerminated>> {
    // calculateLiveDocRatio
    if leaf.num_docs <= 0 {
        return Ok(Ok(()));
    }
    let live_docs_ratio = leaf.num_docs as f64 / leaf.max_doc as f64;
    let fst = FstReader { suggester: leaf.suggester };
    let prefix_paths = intersect_prefix_paths(automaton, &fst)?;
    let top_n = collector.num * prefix_paths.len();
    // getMaxTopNSearcherQueueSize (no filter in Elasticsearch's queries)
    let mut max_queue_size = top_n as i64 * leaf.suggester.max_analyzed_paths_per_output as i64;
    max_queue_size = (max_queue_size as f64 / live_docs_ratio) as i64;
    let queue_size = MAX_TOP_N_QUEUE_SIZE.min(max_queue_size) as usize;
    let payload_sep = leaf.suggester.payload_sep as u8;
    let mut searcher = TopNSearcher { fst, top_n, max_queue_depth: queue_size, queue: Some(BTreeMap::new()), scratch: None };
    for path in &prefix_paths {
        let (boost, context) = weight.set_next_match(&path.input);
        let mut payload = -1;
        if collector.skip_duplicates() {
            if let Some(j) = path.output.1.iter().position(|&b| b == payload_sep) {
                payload = j as i32;
            }
        }
        searcher.add_start_paths(&path.arc, path.output.clone(), &path.input, boost, context, payload, collector, payload_sep)?;
    }
    searcher.search(collector, leaf.live_docs, payload_sep)
}

struct TopNSearcher<'a> {
    fst: FstReader<'a>,
    top_n: usize,
    max_queue_depth: usize,
    queue: Option<BTreeMap<PathKey, FstPath>>,
    /// the scratch arc of Util.TopNSearcher (kept across iterations)
    scratch: Option<Arc>,
}

/// NRTSuggester's acceptPartialPath: with duplicates skipped, a path
/// whose surface form is complete and already collected is dropped.
fn accept_partial_path<H: CollectHook>(path: &mut FstPath, collector: &TopSuggestDocsCollector<H>, payload_sep: u8) -> bool {
    let Some(seen) = &collector.seen_surface_forms else {
        return true;
    };
    if path.payload == -1 {
        let arc_output = &path.arc.output().1;
        let output = &path.output.1;
        if let Some(i) = arc_output.iter().position(|&b| b == payload_sep) {
            path.payload = (output.len() - arc_output.len() + i) as i32;
        }
    }
    if path.payload != -1 {
        let surface = String::from_utf8_lossy(&path.output.1[..path.payload as usize]);
        if seen.contains(surface.as_ref()) {
            return false;
        }
    }
    true
}

impl TopNSearcher<'_> {
    /// Util.TopNSearcher.addIfCompetitive: compared as the path stands
    /// before the arc (its parent's output and input)
    fn add_if_competitive<H: CollectHook>(&mut self, path: &FstPath, collector: &TopSuggestDocsCollector<H>, payload_sep: u8) {
        let queue = self.queue.as_mut().expect("a queue");
        let output = add(&path.output, path.arc.output());
        if queue.len() == self.max_queue_depth {
            if let Some((bottom, _)) = queue.iter().next_back() {
                let comp = key(path).cmp(bottom);
                if comp == Ordering::Greater {
                    return;
                } else if comp == Ordering::Equal {
                    let mut extended = path.input.clone();
                    extended.push(path.arc.label());
                    if bottom.input.cmp(&extended) == Ordering::Less {
                        return;
                    }
                }
            }
        }
        let mut input = path.input.clone();
        input.push(path.arc.label());
        let mut new_path =
            FstPath { arc: path.arc.clone(), output, input, boost: path.boost, context: path.context.clone(), payload: path.payload };
        if accept_partial_path(&mut new_path, collector, payload_sep) {
            // TreeSet.add: an equal path is not added
            queue.entry(key(&new_path)).or_insert(new_path);
            if queue.len() == self.max_queue_depth + 1 {
                queue.pop_last();
            }
        }
    }

    fn add_start_paths<H: CollectHook>(
        &mut self,
        node: &Arc,
        start_output: Out,
        input: &[i32],
        boost: f32,
        context: Option<Rc<str>>,
        payload: i32,
        collector: &TopSuggestDocsCollector<H>,
        payload_sep: u8,
    ) -> Result<()> {
        let mut path =
            FstPath { arc: self.fst.first_target_arc(node)?, output: start_output, input: input.to_vec(), boost, context, payload };
        if path.arc.siblings.is_empty() {
            return Ok(());
        }
        loop {
            // allowEmptyString false
            if path.arc.label() != END_LABEL {
                self.add_if_competitive(&path, collector, payload_sep);
            }
            if path.arc.is_last() {
                break;
            }
            path.arc = path.arc.next();
        }
        Ok(())
    }

    /// Util.TopNSearcher.search with NRTSuggester's acceptResult
    fn search<H: CollectHook>(
        &mut self,
        collector: &mut TopSuggestDocsCollector<H>,
        live_docs: Option<&[bool]>,
        payload_sep: u8,
    ) -> Result<std::result::Result<(), CollectionTerminated>> {
        let mut results = 0usize;
        while results < self.top_n {
            let Some(queue) = self.queue.as_mut() else {
                break;
            };
            let Some((_, mut path)) = queue.pop_first() else {
                break;
            };
            if !accept_partial_path(&mut path, collector, payload_sep) {
                continue;
            }
            if path.arc.label() == END_LABEL {
                path.input.pop();
                results += 1;
                continue;
            }
            if results == self.top_n - 1 && self.max_queue_depth == self.top_n {
                self.queue = None;
            }
            loop {
                path.arc = self.fst.first_target_arc(&path.arc)?;
                let mut found_zero = false;
                let mut arc_copy_pending = false;
                loop {
                    if path.arc.output().0 == 0 {
                        if self.queue.is_none() {
                            found_zero = true;
                            break;
                        } else if !found_zero {
                            arc_copy_pending = true;
                            found_zero = true;
                        } else {
                            self.add_if_competitive(&path, collector, payload_sep);
                        }
                    } else if self.queue.is_some() {
                        self.add_if_competitive(&path, collector, payload_sep);
                    }
                    if path.arc.is_last() {
                        break;
                    }
                    if arc_copy_pending {
                        self.scratch = Some(path.arc.clone());
                        arc_copy_pending = false;
                    }
                    path.arc = path.arc.next();
                }
                debug_assert!(found_zero);
                if self.queue.is_some() && !arc_copy_pending {
                    path.arc = self.scratch.clone().expect("the zero-output arc");
                }
                if path.arc.label() == END_LABEL {
                    path.output = add(&path.output, path.arc.output());
                    match accept_result(&mut path, collector, live_docs, payload_sep)? {
                        Accepted::Yes => results += 1,
                        Accepted::No => {}
                        Accepted::Terminated => return Ok(Err(CollectionTerminated)),
                    }
                    break;
                } else {
                    path.input.push(path.arc.label());
                    path.output = add(&path.output, path.arc.output());
                    if !accept_partial_path(&mut path, collector, payload_sep) {
                        break;
                    }
                }
            }
        }
        Ok(Ok(()))
    }
}

enum Accepted {
    Yes,
    No,
    Terminated,
}

/// NRTSuggester's acceptResult: the document after the surface form, if
/// live; with duplicates skipped, a surface form once per segment.
fn accept_result<H: CollectHook>(
    path: &mut FstPath,
    collector: &mut TopSuggestDocsCollector<H>,
    live_docs: Option<&[bool]>,
    payload_sep: u8,
) -> Result<Accepted> {
    let output = &path.output.1;
    let sep_index = if path.payload != -1 {
        path.payload as usize
    } else {
        output.iter().position(|&b| b == payload_sep).ok_or_else(|| CorruptIndex::msg(0, "a suggestion without its payload separator"))?
    };
    let surface = String::from_utf8_lossy(&output[..sep_index]).into_owned();
    let mut input = ByteSliceInput::new(&output[sep_index + 1..]);
    let doc = input.read_vint()?;
    if live_docs.is_some_and(|live| !live.get(doc as usize).copied().unwrap_or(false)) {
        return Ok(Accepted::No);
    }
    if let Some(seen) = &mut collector.seen_surface_forms {
        if !seen.insert(surface.clone()) {
            return Ok(Accepted::No);
        }
    }
    let score = completion_score(decode(path.output.0) as f32, path.boost);
    Ok(match collector.collect(doc, surface, path.context.as_deref(), score) {
        Ok(()) => Accepted::Yes,
        Err(CollectionTerminated) => Accepted::Terminated,
    })
}

/// PrefixCompletionQuery's automaton for a linear analyzed form: the
/// bytes themselves (None, no token: an automaton that accepts nothing).
pub fn prefix_automaton(analyzed: Option<&[u8]>) -> Automaton {
    match analyzed {
        Some(bytes) => automaton::make_string(&bytes.iter().map(|&b| b as i32).collect::<Vec<_>>()),
        // TokenStreamToAutomaton of no token accepts nothing
        None => automaton::make_empty(),
    }
}

/// FuzzyCompletionQuery.toLevenshteinAutomata over the analyzed form (not
/// unicode aware: byte labels), and the weight that boosts by the common
/// prefix with it.
pub fn fuzzy_automaton(
    analyzed: Option<&[u8]>,
    max_edits: i32,
    transpositions: bool,
    non_fuzzy_prefix: usize,
    min_fuzzy_length: usize,
) -> (Automaton, CompletionWeight) {
    let Some(bytes) = analyzed else {
        // no finite string: makeEmpty
        return (automaton::make_empty(), CompletionWeight::Fuzzy { refs: Vec::new() });
    };
    let string: Vec<i32> = bytes.iter().map(|&b| b as i32).collect();
    let a = if string.len() <= non_fuzzy_prefix || string.len() < min_fuzzy_length {
        automaton::make_string(&string)
    } else {
        let lev = crate::levenshtein::LevenshteinAutomata::new(&string[non_fuzzy_prefix..], 255, transpositions);
        // UnicodeUtil.newString of the prefix ints: each byte a code point
        let prefix: String = string[..non_fuzzy_prefix].iter().map(|&c| char::from_u32(c as u32).expect("a byte")).collect();
        lev.to_automaton_with_prefix(max_edits, &prefix).unwrap_or_else(automaton::make_empty)
    };
    (a, CompletionWeight::Fuzzy { refs: vec![string] })
}

/// RegexCompletionQuery's automaton: the regular expression over code
/// points, determinized (an empty expression matches nothing).
pub fn regex_automaton(regex: &str, flags: i32, determinize_work_limit: i32) -> std::result::Result<Automaton, AutomatonError> {
    if regex.is_empty() {
        return Ok(automaton::make_empty());
    }
    let a = crate::regexp::RegExp::parse(regex, flags, 0)?.to_automaton()?;
    automaton::determinize(a, determinize_work_limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::completion::{self, CompletionFieldIn};
    use crate::postings_writer::Posting;
    use std::collections::BTreeMap as Map;

    /// A segment of one field: (analyzed form, surface, weight, doc).
    fn suggester(entries: &[(&[u8], &str, i32, i32)]) -> Suggester {
        let mut terms: Map<Vec<u8>, Vec<Posting>> = Map::new();
        for (analyzed, surface, weight, doc) in entries {
            let postings = terms.entry(analyzed.to_vec()).or_default();
            let payload = completion::suggest_payload(surface, *weight, completion::SUGGEST_FIELD_TYPE);
            postings.push(Posting {
                doc: *doc,
                freq: 1,
                positions: vec![0],
                payloads: vec![payload],
                offsets: Vec::new(),
                norm: 1,
            });
        }
        for p in terms.values_mut() {
            p.sort_by_key(|p| p.doc);
        }
        let id = [7u8; 16];
        let (cmp, lkp) =
            completion::write_files(&id, "Completion104_0", &[CompletionFieldIn { number: 0, name: "s", terms: &terms }]).unwrap();
        let meta = completion::read_index(&cmp, &id, "Completion104_0").unwrap();
        completion::load_suggester(&lkp, &id, "Completion104_0", meta[0].file_pointer).unwrap()
    }

    fn run(s: &Suggester, a: &Automaton, w: &CompletionWeight, num: usize, skip: bool) -> Vec<(i32, String, f32)> {
        let leaf = LeafSuggest { suggester: s, live_docs: None, num_docs: 10, max_doc: 10 };
        let mut c = TopSuggestDocsCollector::new(num, skip);
        let _ = lookup(&leaf, a, w, &mut c).unwrap();
        c.finish_leaf();
        c.get().into_iter().map(|d| (d.doc, d.key, d.score)).collect()
    }

    #[test]
    fn prefix_lookup_ranks_by_weight() {
        let s = suggester(&[
            (b"nirvana", "Nirvana", 5, 0),
            (b"nevermind", "Nevermind", 10, 1),
            (b"nevermore", "Nevermore", 3, 2),
            (b"x", "x", 50, 3),
        ]);
        let a = prefix_automaton(Some(b"ne"));
        let got = run(&s, &a, &CompletionWeight::Plain, 5, false);
        assert_eq!(got, vec![(1, "Nevermind".to_string(), 10.0), (2, "Nevermore".to_string(), 3.0)]);
        let got = run(&s, &a, &CompletionWeight::Plain, 1, false);
        assert_eq!(got, vec![(1, "Nevermind".to_string(), 10.0)]);
        // the empty prefix: everything, by weight
        let all = run(&s, &prefix_automaton(Some(b"")), &CompletionWeight::Plain, 3, false);
        assert_eq!(all.iter().map(|d| d.0).collect::<Vec<_>>(), vec![3, 1, 0]);
        // no token: nothing
        assert!(run(&s, &prefix_automaton(None), &CompletionWeight::Plain, 3, false).is_empty());
    }

    #[test]
    fn duplicates_are_skipped_and_the_hook_decides() {
        let s = suggester(&[(b"abc", "abc", 5, 0), (b"abc", "abc", 4, 1), (b"abd", "abd", 3, 2), (b"abe", "abd", 2, 0)]);
        let a = prefix_automaton(Some(b"ab"));
        let plain = run(&s, &a, &CompletionWeight::Plain, 5, false);
        assert_eq!(plain.iter().map(|d| (d.0, d.2)).collect::<Vec<_>>(), vec![(0, 5.0), (1, 4.0), (2, 3.0), (0, 2.0)]);
        let skip = run(&s, &a, &CompletionWeight::Plain, 5, true);
        assert_eq!(skip.iter().map(|d| d.1.as_str()).collect::<Vec<_>>(), vec!["abc", "abd"]);
        // a hook sees every accepted suggestion and keeps what it refuses
        // from the queue
        struct NotDoc1(Vec<i32>);
        impl CollectHook for NotDoc1 {
            fn collect(&mut self, doc: i32, _key: &str, _context: Option<&str>, _score: f32) -> bool {
                self.0.push(doc);
                doc != 1
            }
        }
        let leaf = LeafSuggest { suggester: &s, live_docs: None, num_docs: 10, max_doc: 10 };
        let mut c = TopSuggestDocsCollector::with_hook(5, false, NotDoc1(Vec::new()));
        let _ = lookup(&leaf, &a, &CompletionWeight::Plain, &mut c).unwrap();
        c.finish_leaf();
        assert_eq!(c.get().iter().map(|d| d.doc).collect::<Vec<_>>(), vec![0, 2, 0]);
        assert_eq!(c.hook().0, vec![0, 1, 2, 0]);
    }

    #[test]
    fn context_weight_boosts_by_the_longest_context() {
        let prefix_query = prefix_automaton(Some(b"ab"));
        let (a, w) = context_query(
            prefix_query,
            CompletionWeight::Plain,
            &[(b"\x00re".to_vec(), 2.0, false), (b"\x00red".to_vec(), 5.0, true), (b"\x00re".to_vec(), 3.0, false)],
        )
        .unwrap();
        let path = |s: &[u8]| s.iter().map(|&b| b as i32).collect::<Vec<_>>();
        assert!(a.run(path(b"\x00red\x1d\x1fab").into_iter()));
        assert!(a.run(path(b"\x00rex\x1dab").into_iter()));
        assert!(!a.run(path(b"\x00blue\x1dab").into_iter()));
        // the longest query context the path starts with; the context up
        // to the separator
        let (boost, context) = w.set_next_match(&path(b"\x00red\x1d\x1fab"));
        assert_eq!((boost, context.as_deref()), (5.0, Some("\u{0}red")));
        // the prefix context added again replaces the first one's boost
        let (boost, context) = w.set_next_match(&path(b"\x00rex\x1dab"));
        assert_eq!((boost, context.as_deref()), (3.0, Some("\u{0}rex")));
    }

    #[test]
    fn fuzzy_lookup_boosts_by_common_prefix() {
        let s = suggester(&[(b"nirvana", "Nirvana", 5, 0), (b"nevermind", "Nevermind", 10, 1)]);
        let (a, w) = fuzzy_automaton(Some(b"nirv"), 1, true, 1, 3);
        let got = run(&s, &a, &w, 5, false);
        // the automaton first accepts at "nir" (one deletion from "nirv"):
        // the boost is that prefix's length
        assert_eq!(got, vec![(0, "Nirvana".to_string(), 15.0)]);
        let (a, w) = fuzzy_automaton(Some(b"nerv"), 1, true, 1, 3);
        let got = run(&s, &a, &w, 5, false);
        // "nev" is one deletion from "nerv" (common prefix 2), "nirv" one
        // substitution (common prefix 1)
        assert_eq!(got, vec![(1, "Nevermind".to_string(), 20.0), (0, "Nirvana".to_string(), 5.0)]);
    }

    #[test]
    fn regex_lookup() {
        let s = suggester(&[(b"nirvana", "Nirvana", 5, 0), (b"nevermind", "Nevermind", 10, 1), (b"abc", "abc", 1, 2)]);
        let a = regex_automaton("n[ei]", crate::regexp::ALL, automaton::DEFAULT_DETERMINIZE_WORK_LIMIT).unwrap();
        let got = run(&s, &a, &CompletionWeight::Plain, 5, false);
        assert_eq!(got.iter().map(|d| d.0).collect::<Vec<_>>(), vec![1, 0]);
    }
}
