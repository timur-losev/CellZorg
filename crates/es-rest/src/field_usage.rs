// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/internal/FieldUsageTrackingDirectoryReader.java (what each reader use notifies)
//   index/shard/IndexShard.java (wrapSearcher: a tracking session per searcher handed out)
//   search/SearchService.java (a single shard's query and fetch on one searcher)
//   index/mapper/NumberFieldMapper.java, DateFieldMapper.java, IpFieldMapper.java (termQuery,
//     termsQuery, rangeQuery: IndexOrDocValuesQuery over the points and the doc values)
//   search/fetch/FetchPhase.java, index/fieldvisitor/StoredFieldLoader.java (the stored fields read)
//   rest/action/admin/indices/RestFieldUsageStatsAction.java, action/admin/indices/stats/
//     {FieldUsageStatsRequest,TransportFieldUsageAction,FieldUsageShardResponse,
//     FieldUsageStatsResponse}.java
//   search/SearchService.java (canMatch, createContext's rewrite), search/sort/FieldSortBuilder.java
//     (getMinMaxOrNull), index/query/RangeQueryBuilder.java (getRelation),
//     index/fielddata/SortedNumericLongValues.java (getLongValues),
//     index/fielddata/plain/SortedNumericIndexFieldData.java,
//     search/aggregations/metrics/GlobalOrdCardinalityAggregator.java (dynamic pruning),
//     index/get/ShardGetService.java, index/termvectors/TermVectorsService.java,
//     search/NestedDocuments.java (the child filters scored in a fetch),
//     action/termvectors/TermVectorsWriter.java (the statistics read)
//   lucene: FieldValueHitQueue.java (the first comparator prunes),
//     search/comparators/TermOrdValComparator.java, SortedSetSortField.java (Apache-2.0,
//     apache/lucene releases/lucene/10.5.2; notice in THIRD_PARTY_LICENSES.md)
//
// Field usage tracking for the operations of one request: each shard the
// request reads has a session (es_index::field_usage::Session), closed
// into the shard's tracker when the request ends. A search over one
// shard queries and fetches with one searcher, so with one session; over
// more shards the fetch phase acquires searchers anew (`next_searchers`).
//
// What a query reads is Lucene's (core_codec_lucene::reader_calls) for
// the queries the mappers build; where this node builds a query in
// another shape than Elasticsearch's mapper (the point queries of a field
// with doc values, which Elasticsearch wraps in an IndexOrDocValuesQuery
// whose doc-values side reads the doc values too), the calls are added
// here.
//
// JVM artifact: the tracking reader wrapping every searcher becomes a
// request-scoped set of sessions the read sites note their uses in, kept
// per thread (a request's shards are read on the thread that serves it).

use std::cell::RefCell;
use std::sync::Arc;

use core_codec_lucene::reader::{IndexReader, SegmentHandle};
use core_codec_lucene::reader_calls::{self, ReaderCall};
use core_codec_lucene::search::Query;
use es_index::blocks::BlockLevel;
use es_index::errors::EsException;
use es_index::field_usage::Session;
use es_index::shard_metrics::ShardMetrics;
use es_index::stats::XContentBuilder;

use crate::action::Node;
use crate::dsl::{FieldKind, FieldMap};
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;

struct Active {
    shards: Vec<Shard>,
    current: Option<usize>,
}

/// One shard of the request: its statistics, the session of its current
/// searcher, and what its fetch searcher's rewrite of the query reads.
struct Shard {
    metrics: Option<Arc<ShardMetrics>>,
    session: Session,
    rewrite: Vec<ReaderCall>,
}

thread_local! {
    static ACTIVE: RefCell<Vec<Active>> = const { RefCell::new(Vec::new()) };
}

/// The sessions of one request; dropping it closes them into the shards'
/// trackers.
pub(crate) struct Tracking(());

impl Drop for Tracking {
    fn drop(&mut self) {
        if let Some(active) = ACTIVE.with(|a| a.borrow_mut().pop()) {
            close(active.shards);
        }
    }
}

fn close(shards: Vec<Shard>) {
    for Shard { metrics, session, .. } in shards {
        if let Some(m) = metrics {
            if !session.is_empty() {
                m.field_usage.close(session);
            }
        }
    }
}

/// A session for each shard of the request (None: a shard that keeps no
/// statistics).
pub(crate) fn track(shards: Vec<Option<Arc<ShardMetrics>>>) -> Tracking {
    let shards = shards.into_iter().map(|metrics| Shard { metrics, session: Session::new(), rewrite: Vec::new() }).collect();
    ACTIVE.with(|a| a.borrow_mut().push(Active { shards, current: None }));
    Tracking(())
}

/// The shard the request reads next (in a later phase, the rewrite of
/// the query its new searcher makes first).
pub(crate) fn enter(slot: usize) {
    ACTIVE.with(|a| {
        if let Some(active) = a.borrow_mut().last_mut() {
            active.current = (slot < active.shards.len()).then_some(slot);
            if let Some(shard) = active.shards.get_mut(slot) {
                let rewrite = std::mem::take(&mut shard.rewrite);
                rewrite.iter().for_each(|c| shard.session.on_reader_call(c));
            }
        }
    });
}

/// The searchers of a later phase over more than one shard (the fetch
/// phase's): the sessions so far closed, fresh ones opened.
pub(crate) fn next_searchers() {
    let closed = ACTIVE.with(|a| {
        let mut a = a.borrow_mut();
        let active = a.last_mut()?;
        let fresh: Vec<_> = active
            .shards
            .iter_mut()
            .map(|s| Shard { metrics: s.metrics.clone(), session: Session::new(), rewrite: std::mem::take(&mut s.rewrite) })
            .collect();
        Some(std::mem::replace(&mut active.shards, fresh))
    });
    if let Some(shards) = closed {
        close(shards);
    }
}

/// The shards that answered the query phase, in their order (the others'
/// sessions closed).
pub(crate) fn retain(keep: impl Fn(usize) -> bool) {
    let dropped = ACTIVE.with(|a| {
        let mut a = a.borrow_mut();
        let active = a.last_mut()?;
        let all = std::mem::take(&mut active.shards);
        let (mut kept, mut dropped) = (Vec::new(), Vec::new());
        for (i, s) in all.into_iter().enumerate() {
            if keep(i) {
                kept.push(s);
            } else {
                dropped.push(s);
            }
        }
        active.shards = kept;
        active.current = None;
        Some(dropped)
    });
    if let Some(d) = dropped {
        close(d);
    }
}

/// What rewriting a search's query against a shard's searcher reads: a
/// range query on a date field asks whether the field's values fall in it
/// (RangeQueryBuilder.getRelation, DateFieldType.isFieldWithinQuery: the
/// points, else the skipper).
fn rewrite_calls(reader: &IndexReader, q: &Query, kinds: &FieldMap, out: &mut Vec<ReaderCall>) {
    match q {
        Query::LongRange { field, .. } | Query::SortedNumericRange { field, .. }
            if kinds.get(field.as_str()).is_some_and(|m| matches!(m.kind, FieldKind::Date(..))) =>
        {
            bounds(reader, field, out)
        }
        _ => reader_calls::children(q).into_iter().for_each(|c| rewrite_calls(reader, c, kinds, out)),
    }
}

/// PointValues.getMinPackedValue over the leaves, else the skippers'
/// global bounds.
fn bounds(reader: &IndexReader, field: &str, out: &mut Vec<ReaderCall>) {
    if reader.leaves.iter().any(|l| reader_calls::has_points(&l.seg, field)) {
        out.push(ReaderCall::PointValues(field.to_string()));
    } else if reader.leaves.iter().any(|l| reader_calls::has_skipper(&l.seg, field)) {
        out.push(ReaderCall::DocValuesSkipper(field.to_string()));
    }
}

/// The query phase's rewrite of the query against the shard's searcher
/// (SearchService.createContext); kept, when the fetch phase takes a
/// searcher of its own, for that searcher's rewrite.
pub(crate) fn query_rewrite(slot: usize, reader: &IndexReader, q: &Query, kinds: &FieldMap, fetch_apart: bool) {
    let mut calls = Vec::new();
    rewrite_calls(reader, q, kinds, &mut calls);
    note_calls(&calls);
    if fetch_apart {
        ACTIVE.with(|a| {
            if let Some(active) = a.borrow_mut().last_mut() {
                if let Some(shard) = active.shards.get_mut(slot) {
                    shard.rewrite = calls;
                }
            }
        });
    }
}

/// SearchService.canMatch on a shard, for the coordinator's can_match
/// round: a searcher, so a session, of its own. The query is rewritten
/// against it, and the primary sort's bounds are read
/// (FieldSortBuilder.getMinMaxOrNull: a numeric or date field's points,
/// else its skipper; a keyword's terms).
pub(crate) fn can_match(slot: usize, reader: &IndexReader, q: &Query, primary_sort: Option<&str>, kinds: &FieldMap) {
    let Some(metrics) = ACTIVE.with(|a| a.borrow().last().and_then(|act| act.shards.get(slot).and_then(|s| s.metrics.clone()))) else {
        return;
    };
    let mut calls = Vec::new();
    rewrite_calls(reader, q, kinds, &mut calls);
    if let Some(field) = primary_sort {
        match kinds.get(field).map(|m| &m.kind) {
            Some(FieldKind::Number(_) | FieldKind::Date(..)) => bounds(reader, field, &mut calls),
            Some(FieldKind::Keyword) if reader.leaves.iter().any(|l| reader_calls::has_terms(&l.seg, field)) => {
                calls.push(ReaderCall::Terms(field.to_string()))
            }
            _ => {}
        }
    }
    let mut session = Session::new();
    calls.iter().for_each(|c| session.on_reader_call(c));
    if !session.is_empty() {
        metrics.field_usage.close(session);
    }
}

thread_local! {
    static GETS: RefCell<Option<Vec<(Arc<ShardMetrics>, Session)>>> = const { RefCell::new(None) };
}

/// The gets of one request (a multi get): one searcher, so one session,
/// per shard; dropping it closes them.
pub(crate) struct GetTracking(bool);

impl Drop for GetTracking {
    fn drop(&mut self) {
        if self.0 {
            if let Some(sessions) = GETS.with(|g| g.borrow_mut().take()) {
                for (m, s) in sessions {
                    if !s.is_empty() {
                        m.field_usage.close(s);
                    }
                }
            }
        }
    }
}

/// Starts the gets of a request (a nested start joins the outer one).
pub(crate) fn gets() -> GetTracking {
    GetTracking(GETS.with(|g| {
        let mut g = g.borrow_mut();
        let fresh = g.is_none();
        if fresh {
            *g = Some(Vec::new());
        }
        fresh
    }))
}

/// A shard-level get (IndexShard.get on a wrapped searcher): the id's
/// terms looked up, and for a found document its postings and the stored
/// fields the visitor takes (_id, the source when no stored fields are
/// asked for, _routing, the stored fields asked for).
pub(crate) fn shard_get(metrics: Option<Arc<ShardMetrics>>, searched: bool, found: Option<&es_index::engine::GetResult>, stored_fields: bool) {
    let Some(metrics) = metrics else { return };
    let mut session = Session::new();
    if searched || found.is_some() {
        session.on_reader_call(&ReaderCall::Terms("_id".into()));
    }
    if let Some(g) = found {
        session.on_reader_call(&ReaderCall::Postings { field: "_id".into(), flags: 0 });
        session.on_stored_fields_used("_id");
        if g.routing.is_some() {
            session.on_stored_fields_used("_routing");
        }
        if stored_fields {
            for (name, _) in &g.stored {
                session.on_stored_fields_used(name);
            }
        } else {
            session.on_stored_fields_used("_source");
        }
    }
    let joined = GETS.with(|g| match g.borrow_mut().as_mut() {
        Some(list) => {
            match list.iter_mut().find(|(m, _)| Arc::ptr_eq(m, &metrics)) {
                Some((_, s)) => s.merge(&session),
                None => list.push((metrics.clone(), std::mem::replace(&mut session, Session::new()))),
            }
            true
        }
        None => false,
    });
    if !joined && !session.is_empty() {
        metrics.field_usage.close(session);
    }
}

/// Whether a request tracks usage on this thread.
fn tracking() -> bool {
    ACTIVE.with(|a| a.borrow().last().is_some_and(|act| act.current.is_some()))
}

/// Notes uses in the current shard's session.
pub(crate) fn note(f: impl FnOnce(&mut Session)) {
    ACTIVE.with(|a| {
        if let Some(active) = a.borrow_mut().last_mut() {
            if let Some(slot) = active.current {
                f(&mut active.shards[slot].session);
            }
        }
    });
}

fn note_calls(calls: &[ReaderCall]) {
    note(|s| calls.iter().for_each(|c| s.on_reader_call(c)));
}

/// The point queries this node builds for a numeric, date or ip field
/// with doc values stand for Elasticsearch's IndexOrDocValuesQuery, whose
/// doc-values query reads the skipper and the doc values.
fn index_or_doc_values(kinds: &FieldMap) -> impl FnMut(&Query, &mut SegmentHandle, bool, &mut Vec<ReaderCall>) -> Result<(), core_codec_lucene::reader::BoxErr> + '_ {
    move |q, seg, _, out| {
        // a function_score's functions read their fields' values
        if let Query::FunctionScore { function, .. } = q {
            if let Some(f) = function.0.as_any().downcast_ref::<crate::function_score::FunctionScore>() {
                for field in f.value_fields() {
                    field_data_calls(seg, field, kinds, out);
                }
            }
            return Ok(());
        }
        let field = match q {
            Query::LongRange { field, .. } | Query::IntRange { field, .. } | Query::PointRange { field, .. } | Query::PointSet { field, .. } => field,
            _ => return Ok(()),
        };
        let wrapped = kinds.get(field.as_str()).is_some_and(|m| {
            m.indexed && m.doc_values && matches!(m.kind, FieldKind::Number(_) | FieldKind::Date(..) | FieldKind::Ip)
        });
        if wrapped && reader_calls::has_doc_values(seg, field) {
            reader_calls::doc_values(seg, field, out);
        }
        Ok(())
    }
}

/// A search's query over the shard's reader (a weight with or without
/// scores; `count_only` when its collector only counts hits).
pub(crate) fn query(reader: &mut IndexReader, q: &Query, needs_scores: bool, count_only: bool, kinds: &FieldMap) {
    if !tracking() {
        return;
    }
    let mut extra = index_or_doc_values(kinds);
    if let Ok(calls) = reader_calls::weight_calls(reader, q, needs_scores, count_only, &mut extra) {
        note_calls(&calls);
    }
}

/// The sort's comparators: each sorted field's doc values. The first
/// one is made with pruning (FieldValueHitQueue), and its leaf
/// comparators look for what can skip documents: a numeric field's
/// points, else its skipper (XNumericComparator
/// .buildCompetitiveDISIBuilder); a keyword's terms when it is indexed,
/// else its skipper (SortedSetSortField's TermOrdValComparator).
pub(crate) fn sort(reader: &IndexReader, fields: &[&str], kinds: &FieldMap) {
    if !tracking() {
        return;
    }
    let mut calls = Vec::new();
    for leaf in &reader.leaves {
        for (i, field) in fields.iter().enumerate() {
            let Some(call) = reader_calls::doc_values_call(&leaf.seg, field) else { continue };
            calls.push(call);
            if i != 0 {
                continue;
            }
            let Some(info) = leaf.seg.field(field) else { continue };
            let skipper = || reader_calls::has_skipper(&leaf.seg, field).then(|| ReaderCall::DocValuesSkipper(field.to_string()));
            let skip = match kinds.get(*field).map(|m| &m.kind) {
                Some(FieldKind::Number(_) | FieldKind::Date(..)) => {
                    if info.point_data_dims > 0 { Some(ReaderCall::PointValues(field.to_string())) } else { skipper() }
                }
                Some(FieldKind::Keyword) => {
                    if info.index_options != core_codec_lucene::field_infos::IndexOptions::None {
                        Some(ReaderCall::Terms(field.to_string()))
                    } else {
                        skipper()
                    }
                }
                _ => None,
            };
            calls.extend(skip);
        }
    }
    note_calls(&calls);
}

/// The fields an aggregation tree reads its values from: their field
/// data on each leaf.
pub(crate) fn aggs(reader: &IndexReader, specs: &[crate::aggs::AggSpec], kinds: &FieldMap) {
    if !tracking() {
        return;
    }
    fn walk(reader: &IndexReader, specs: &[crate::aggs::AggSpec], kinds: &FieldMap, top: bool, out: &mut Vec<ReaderCall>) {
        for spec in specs {
            if !spec.field.is_empty() {
                for leaf in &reader.leaves {
                    field_data_calls(&leaf.seg, &spec.field, kinds, out);
                    // GlobalOrdCardinalityAggregator without a parent: the
                    // dynamic pruning over the field's indexed terms
                    // (taken as attempted on every leaf that has them)
                    let cardinality = matches!(spec.kind, crate::aggs::AggKind::Cardinality(_));
                    let ordinals = kinds.get(spec.field.as_str()).is_some_and(|m| matches!(m.kind, FieldKind::Keyword));
                    if top && cardinality && ordinals && reader_calls::has_terms(&leaf.seg, &spec.field) {
                        out.push(ReaderCall::Terms(spec.field.clone()));
                        out.push(ReaderCall::Postings { field: spec.field.clone(), flags: 0 });
                    }
                }
            }
            walk(reader, &spec.subs, kinds, false, out);
        }
    }
    let mut calls = Vec::new();
    walk(reader, specs, kinds, true, &mut calls);
    note_calls(&calls);
}

/// A field's field data loaded on a leaf: its doc values; for an
/// integral type (SortedNumericIndexFieldData: whole numbers, scaled
/// floats, dates, booleans) whose doc values hold one value a document,
/// what tells whether they are dense: the skipper, else the points
/// (SortedNumericLongValues.getLongValues). A segment whose doc values
/// are in another format than Lucene90 is taken as single-valued.
pub(crate) fn field_data_calls(seg: &SegmentHandle, field: &str, kinds: &FieldMap, out: &mut Vec<ReaderCall>) {
    let integral = kinds.get(field).is_some_and(|m| match m.kind {
        FieldKind::Number(t) => t.is_integral() || matches!(t, crate::number_query::NumberType::ScaledFloat(_)),
        FieldKind::Date(..) | FieldKind::Boolean => true,
        _ => false,
    });
    typed_field_data_calls(seg, field, integral, out);
}

/// `field_data_calls` of a field whose type the caller knows.
pub(crate) fn typed_field_data_calls(seg: &SegmentHandle, field: &str, integral: bool, out: &mut Vec<ReaderCall>) {
    let Some(call) = reader_calls::doc_values_call(seg, field) else { return };
    let sorted_numeric = matches!(call, ReaderCall::DocValues(_));
    out.push(call);
    if !integral || !sorted_numeric || seg.numeric_dv_singleton(field).ok().flatten() == Some(false) {
        return;
    }
    if reader_calls::has_skipper(seg, field) {
        out.push(ReaderCall::DocValuesSkipper(field.to_string()));
    } else if seg.field(field).is_some_and(|f| f.point_data_dims > 0) {
        out.push(ReaderCall::PointValues(field.to_string()));
    }
}

/// The stored fields the fetch phase's visitor takes from a fetched
/// document: `_id`, `_source` when the source is loaded, `_routing` when
/// the document has one.
pub(crate) fn stored_fields(names: &[&str]) {
    note(|s| names.iter().for_each(|n| s.on_stored_fields_used(n)));
}


/// A field's term vectors read (term vectors, highlighting).
pub(crate) fn term_vectors(field: &str) {
    note(|s| s.on_term_vectors_used(field));
}

/// A knn search over a vector field.
pub(crate) fn knn_vectors(field: &str) {
    note(|s| s.on_knn_vectors_used(field));
}

/// Other reader calls a read site makes.
pub(crate) fn calls(calls: &[ReaderCall]) {
    note_calls(calls);
}

/// RestFieldUsageStatsAction, TransportFieldUsageAction: each started
/// shard copy's usage, by index.
pub fn field_usage_stats(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let expressions = split_string_by_comma(&req.param("index").unwrap_or_default());
    let options = IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED)?;
    let fields: Vec<String> = match req.param("fields") {
        Some(f) => split_string_by_comma(&f),
        None => Vec::new(),
    };
    req.finish_prepare()?;
    let project = Project::from_node(node)?;
    let mut names = concrete_index_names(&project, options, true, &expressions)?;
    project.check_blocks(BlockLevel::MetadataRead, &names)?;
    names.sort();
    let indices = node.indices_service()?;
    let (mut total, mut successful) = (0u32, 0u32);
    let mut b = XContentBuilder::new(req.human());
    let mut body = Vec::new();
    for name in &names {
        let Some(svc) = indices.get(name) else {
            return Err(EsException::not_supported(format!(
                "field usage stats of index [{name}], served read-only from its directory, are not supported yet"
            )));
        };
        // allActiveShards: the started copies (replicas stay unassigned)
        let mut shards = Vec::new();
        for id in 0..svc.number_of_shards() {
            if let Ok(m) = svc.shard_metrics(id) {
                shards.push(m);
            }
        }
        total += shards.len() as u32;
        successful += shards.len() as u32;
        if !shards.is_empty() {
            body.push((name.clone(), shards));
        }
    }
    b.start_object(None);
    b.start_object(Some("_shards"));
    b.field_i64("total", total as i64);
    b.field_i64("successful", successful as i64);
    b.field_i64("failed", 0);
    b.end_object();
    for (name, shards) in &body {
        b.start_object(Some(name));
        b.start_array("shards");
        for m in shards {
            let t = &m.field_usage;
            b.start_object(None);
            b.field_str("tracking_id", &t.tracking_id);
            crate::recovery::timestamp_fields(&mut b, "tracking_started_at_millis", "tracking_started_at", t.started_at_millis);
            b.start_object(Some("routing"));
            b.field_str("state", "STARTED");
            b.field_bool("primary", true);
            b.field_str("node", &node.local.id);
            b.field_null("relocating_node");
            b.end_object();
            b.field_raw("stats", &es_index::field_usage::stats_to_json(&t.stats(&fields)));
            b.end_object();
        }
        b.end_array();
        b.end_object();
    }
    b.end_object();
    Ok(Response::json(200, b.into_string()))
}
