// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   search/collapse/{CollapseBuilder,CollapseContext}.java
//   lucene/grouping/{SinglePassGroupingCollector,GroupingDocValuesSelector,TopFieldGroups}.java
//   search/query/QueryPhaseCollectorManager.java (forCollapsing, getMaxScore)
//   action/search/SearchPhaseController.java (sortDocs over TopFieldGroups, getHits)
//   action/search/ExpandSearchPhase.java (the group searches of the inner hits)
//   search/fetch/FetchContext.java (docValuesContext: the collapse field fetched)
//   search/searchafter/SearchAfterBuilder.java (buildFieldDoc: search_after with collapse)
//   index/query/InnerHitBuilder.java (the inner collapse)
//   index/mapper/{KeywordFieldMapper,NumberFieldMapper,MappedFieldType}.java (collapseType)
//
// Field collapsing. The body's `collapse` (CollapseBuilder: a field, inner
// hits, max_concurrent_group_searches) is built on each shard against the
// index's mapping: a keyword field groups by its terms, a numeric field
// (byte to double; scaled_float and the rest cannot collapse) by its raw
// doc values, each document by its single value (a document with several
// fails the shard once it is competitive), the documents without one in a
// group of their own. The shard's top docs are then the best document of
// each of its best from+size groups, in the request's sort (relevance
// when it does not sort), collected the way SinglePassGroupingCollector
// collects them: in doc order, a group keeping its first best document.
// The coordinator merges the shards' groups in sort order (shard, then
// position, breaking ties), keeping the first document of each group
// value, and fetches the collapse field's doc values with each hit. A
// sort on the score alone (ascending too) shows no `sort` values; the max
// score is the best group's under relevance, the best of every match with
// a sort and track_scores, none otherwise.
//
// With inner hits, ExpandSearchPhase searches each returned hit's group
// once per inner hits definition: the request's indices and options, a
// new source of the definition's window and fetch options (its inner
// collapse included) over a bool query of the request's query (must) and
// the group's value (a match query, or no value: must_not exists). The
// group searches' hits join the hit's inner hits (a nested query's), by
// name in the order of a HashMap.
//
// Not served, each an explicit error: a collapse over a point in time with
// inner hits (the group searches would read its contexts), and what the
// group searches themselves do not serve (explain, script_fields).

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use core_codec_lucene::reader::IndexReader;
use es_data::json::{JVal, Node as JNode};
use es_data::mapping::{LeafKind, Mapping};
use es_index::errors::EsException;
use es_index::stats::JavaHashMap;
use serde_json::Value;

use crate::aliases::{unknown_field, xcp};
use crate::inner_hits::InnerHitOptions;
use crate::sort::{ShardSort, SortValue, SortedHit};

/// CollapseBuilder as the body gives it.
#[derive(Debug, Clone)]
pub(crate) struct CollapseSpec {
    pub field: Option<String>,
    pub inner_hits: Vec<InnerHitOptions>,
}

/// CollapseBuilder.fromXContent (an ObjectParser).
pub(crate) fn parse(node: &JNode) -> Result<CollapseSpec, EsException> {
    const DECLARED: &[&str] = &["field", "max_concurrent_group_searches", "inner_hits"];
    let JVal::Obj(fields) = &node.val else { unreachable!("the body reads `collapse` from an object only") };
    let mut spec = CollapseSpec { field: None, inner_hits: Vec::new() };
    for (name, v) in fields {
        let at = (v.line, v.column);
        if !DECLARED.contains(&name.as_str()) {
            return Err(xcp(v.key.unwrap_or(at), unknown_field("collapse", name, DECLARED)));
        }
        // ObjectParser.ValueType: STRING, INT (a number or a string),
        // OBJECT_ARRAY
        let supported = match name.as_str() {
            "field" => matches!(v.val, JVal::Str(_)),
            "max_concurrent_group_searches" => matches!(v.val, JVal::Num { .. } | JVal::Str(_)),
            _ => matches!(v.val, JVal::Obj(_) | JVal::Arr(_)),
        };
        if !supported {
            return Err(xcp(at, format!("[collapse] {name} doesn't support values of type: {}", v.val.token_name())));
        }
        // ObjectParser.parseValue wraps a failure where the parser stands
        let (set, failed_at) = match name.as_str() {
            "field" => {
                let field = v.val.text().unwrap_or_default();
                let set = if field.is_empty() {
                    Err(EsException::illegal_argument("field name is null or empty"))
                } else {
                    spec.field = Some(field);
                    Ok(())
                };
                (set, at)
            }
            "max_concurrent_group_searches" => {
                let set = crate::documents::int_value(v).and_then(|n| {
                    if n < 1 {
                        Err(EsException::illegal_argument("maxConcurrentGroupRequests` must be positive"))
                    } else {
                        Ok(())
                    }
                });
                (set, at)
            }
            _ => match parse_inner_hits(v) {
                Ok(hits) => {
                    spec.inner_hits = hits;
                    (Ok(()), at)
                }
                Err((e, failed_at)) => (Err(e), failed_at),
            },
        };
        set.map_err(|e| xcp(failed_at, format!("[collapse] failed to parse field [{name}]")).with_cause(e))?;
    }
    Ok(spec)
}

/// The `inner_hits` of a collapse: one InnerHitBuilder or an array of
/// them, each with a name (setInnerHits). A failure comes with where the
/// parser stands then.
fn parse_inner_hits(v: &JNode) -> Result<Vec<InnerHitOptions>, (EsException, (usize, usize))> {
    let items: Vec<&JNode> = match &v.val {
        JVal::Obj(_) => vec![v],
        JVal::Arr(items) => {
            if let Some(bad) = items.iter().find(|i| !matches!(i.val, JVal::Obj(_))) {
                let at = (bad.line, bad.column);
                return Err((EsException::parsing(at.0, at.1, "Invalid token in inner_hits array"), at));
            }
            items.iter().collect()
        }
        _ => unreachable!("checked"),
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let options = crate::dsl::parse_expand_inner_hit_builder(&crate::admin::to_value(item))
            .map_err(|e| (crate::action::dsl_exception(e), item.end))?;
        // SortBuilder.fromXContent, HighlightBuilder.fromXContent and
        // StoredFieldsContext.fromList (the names read first), as the
        // builder's parser reads them
        let JVal::Obj(fields) = &item.val else { unreachable!("an object") };
        for (key, child) in fields {
            let checked = match key.as_str() {
                "sort" => crate::sort::parse_body(child).map(|_| ()),
                "highlight" => crate::highlight::parse(child).map(|_| ()),
                "stored_fields" => crate::fetch_doc_fields::StoredFieldsContext::from_xcontent(child).map(|_| ()),
                _ => Ok(()),
            };
            if let Err(e) = checked {
                let at = if key == "stored_fields" { child.end } else { (child.line, child.column) };
                return Err((xcp(at, format!("[inner_hits] failed to parse field [{key}]")).with_cause(e), at));
            }
        }
        out.push(options);
    }
    if out.iter().any(|o| o.name.is_none()) {
        let e = EsException::illegal_argument("inner_hits must have a [name]; set the [name] field in the inner_hits definition");
        return Err((e, v.end));
    }
    Ok(out)
}

/// MappedFieldType.collapseType of the field collapsed on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CollapseType {
    Keyword,
    Numeric,
    /// a ColumNAR keyword: its binary doc values read through the split
    Columnar(core_codec_lucene::search::BinarySplit),
}

/// CollapseContext: the field as requested, the field it reads and how
/// it groups, with the request's inner hits.
#[derive(Debug, Clone)]
pub(crate) struct CollapsePlan {
    pub field: String,
    pub concrete: String,
    pub ty: CollapseType,
    pub inner_hits: Vec<InnerHitOptions>,
}

/// The metadata fields a mapping always has, each of its own type (none
/// can collapse).
const METADATA_FIELDS: &[&str] =
    &["_id", "_index", "_routing", "_seq_no", "_version", "_source", "_ignored", "_field_names", "_doc_count", "_nested_path"];

/// CollapseBuilder.build against the index's mapping.
/// `allow_unmapped`: index.query.parse.allow_unmapped_fields; when false
/// an unmapped field fails as SearchExecutionContext.getFieldType does.
pub(crate) fn build(
    spec: &CollapseSpec,
    mapping: Option<&Mapping>,
    index: &str,
    uuid: &str,
    allow_unmapped: bool,
) -> Result<CollapsePlan, EsException> {
    let Some(field) = &spec.field else {
        return Err(EsException::illegal_argument("no collapse field specified"));
    };
    let Some(mapping) = mapping else {
        return Err(EsException::not_supported(format!("collapsing a search of read-only index [{index}] is not supported yet")));
    };
    // getFieldType: an alias reaches its field (MappedFieldType.name)
    let alias_paths = mapping.field_type_alias_paths();
    let target = alias_paths.get(field.as_str()).map_or(field.as_str(), String::as_str);
    if METADATA_FIELDS.contains(&target) {
        return Err(EsException::illegal_argument(format!(
            "collapse is not supported for the field [{target}] of the type [{target}]"
        )));
    }
    let aliases = mapping.field_type_aliases();
    let Some(fm) = mapping.lookup(field).or_else(|| aliases.get(field).copied()) else {
        if !allow_unmapped {
            return Err(EsException::new("query_shard_exception", crate::dsl::no_field_mapping(field), 400).with_index(index, uuid));
        }
        return Err(EsException::illegal_argument(format!("no mapping found for `{field}` in order to collapse on")));
    };
    let ty = match &fm.kind {
        // a ColumNAR keyword's BinaryIndexFieldData
        LeafKind::Keyword { .. } if fm.columnar_string().is_some() => {
            CollapseType::Columnar(crate::dsl::columnar_split(fm.columnar_string().expect("a column")))
        }
        LeafKind::Keyword { .. } => CollapseType::Keyword,
        // TokenCountFieldType: NumberFieldType's NUMERIC collapse
        LeafKind::Number { .. } | LeafKind::TokenCount(_) | LeafKind::FloatingPoint { .. } => CollapseType::Numeric,
        other => {
            return Err(EsException::illegal_argument(format!(
                "collapse is not supported for the field [{}] of the type [{}]",
                fm.full_path,
                other.field_type_name()
            )))
        }
    };
    if !fm.doc_values {
        return Err(EsException::illegal_argument(format!("cannot collapse on field `{field}` without `doc_values`")));
    }
    // IndexType.hasDenseIndex: the terms or points of an indexed field
    if !fm.index && !spec.inner_hits.is_empty() {
        return Err(EsException::illegal_argument(format!(
            "cannot expand `inner_hits` for collapse field `{field}`, only indexed field can retrieve `inner_hits`"
        )));
    }
    Ok(CollapsePlan { field: field.clone(), concrete: fm.full_path.clone(), ty, inner_hits: spec.inner_hits.clone() })
}

/// SearchAfterBuilder.buildFieldDoc: a collapsed search continues after a
/// value of the field it collapses on, its only sort.
pub(crate) fn check_search_after(sort: &ShardSort, field: &str) -> Result<(), EsException> {
    if sort.fields.len() > 1 || sort.fields[0].field_name() != Some(field) {
        return Err(EsException::illegal_argument(
            "Cannot use [collapse] in conjunction with [search_after] unless the search is sorted on the same field. Multiple sort fields are not allowed.",
        ));
    }
    Ok(())
}

/// A group's value (GroupSelector.currentValue): the raw long of a numeric
/// doc value, the bytes of a term, or none.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum GroupKey {
    Missing,
    Long(i64),
    Bytes(Vec<u8>),
}

impl GroupKey {
    /// The group value as Lucene.writeSortValue writes it: a Long, a
    /// BytesRef or null
    pub(crate) fn wire(&self) -> es_transport::search_phases::SortFieldValue {
        use es_transport::search_phases::SortFieldValue as W;
        match self {
            GroupKey::Missing => W::Null,
            GroupKey::Long(v) => W::Long(*v),
            GroupKey::Bytes(b) => W::BytesRef(b.clone()),
        }
    }
}

/// What the query phase of a node that joined this one takes from a
/// collapsed search of one shard (its TopFieldGroups): the sort the groups
/// are in (Sort.RELEVANCE when the request does not sort) with each group
/// doc's sort values, each group's value, and whether the request sorts
/// (SearchContext.sort() is then set)
#[derive(Debug)]
pub(crate) struct WireGroups {
    pub(crate) sorted: crate::sort::WireSorted,
    pub(crate) keys: Vec<GroupKey>,
    pub(crate) by_request_sort: bool,
}

/// A segment's doc values of the collapse field.
enum LeafGroups {
    Empty,
    Numeric(Vec<Vec<i64>>),
    Terms(Vec<Vec<u64>>, Vec<Vec<u8>>),
    /// each doc's values as its blob reads (duplicates kept, nulls left
    /// out)
    Values(Vec<Vec<Vec<u8>>>),
}

/// GroupingDocValuesSelector over a shard: each segment's doc values,
/// loaded when the collector first reaches it.
pub(crate) struct GroupSelector<'p> {
    plan: &'p CollapsePlan,
    leaves: HashMap<usize, LeafGroups>,
}

impl<'p> GroupSelector<'p> {
    pub(crate) fn new(plan: &'p CollapsePlan) -> Self {
        GroupSelector { plan, leaves: HashMap::new() }
    }

    /// advanceTo and currentValue: the doc's single value, if any.
    pub(crate) fn key(&mut self, reader: &IndexReader, doc: i32) -> Result<GroupKey, EsException> {
        let li = reader.leaves.partition_point(|l| l.doc_base <= doc) - 1;
        let local = (doc - reader.leaves[li].doc_base) as usize;
        if !self.leaves.contains_key(&li) {
            let seg = &reader.leaves[li].seg;
            let field = &self.plan.concrete;
            let internal = |e: core_codec_lucene::reader::BoxErr| EsException::internal(e.to_string());
            let data = match self.plan.ty {
                CollapseType::Numeric => seg.numeric_dv_by_doc(field).map_err(internal)?.map_or(LeafGroups::Empty, LeafGroups::Numeric),
                CollapseType::Keyword => {
                    seg.ordinal_dv_by_doc(field).map_err(internal)?.map_or(LeafGroups::Empty, |(o, t)| LeafGroups::Terms(o, t))
                }
                CollapseType::Columnar(split) => match split.values_by_doc(seg, field).map_err(internal)? {
                    None => LeafGroups::Empty,
                    Some(per_doc) => LeafGroups::Values(per_doc.into_iter().map(|v| v.into_iter().flatten().collect()).collect()),
                },
            };
            self.leaves.insert(li, data);
        }
        let multi = || {
            EsException::illegal_argument(format!("failed to extract doc:{local}, the grouping field must be single valued"))
        };
        Ok(match &self.leaves[&li] {
            LeafGroups::Empty => GroupKey::Missing,
            LeafGroups::Numeric(values) => match values[local].as_slice() {
                [] => GroupKey::Missing,
                [v] => GroupKey::Long(*v),
                _ => return Err(multi()),
            },
            LeafGroups::Terms(ords, terms) => match ords[local].as_slice() {
                [] => GroupKey::Missing,
                [o] => GroupKey::Bytes(terms[*o as usize].clone()),
                _ => return Err(multi()),
            },
            LeafGroups::Values(values) => match values[local].as_slice() {
                [] => GroupKey::Missing,
                [v] => GroupKey::Bytes(v.clone()),
                _ => return Err(multi()),
            },
        })
    }
}

/// SinglePassGroupingCollector over a shard's collected docs (`docs`, each
/// with its sort values; any order): the docs in doc order, each group
/// keeping its best doc (the first of equal ones), the best `top_n`
/// groups kept as they come (a group pushed out may come back with a
/// better doc), after `after` (search_after: the first sort value only);
/// the groups in sort order, then doc.
pub(crate) fn top_groups(
    sort: &ShardSort,
    mut docs: Vec<SortedHit>,
    key_of: &mut dyn FnMut(i32) -> Result<GroupKey, EsException>,
    after: Option<&[SortValue]>,
    top_n: usize,
) -> Result<Vec<(SortedHit, GroupKey)>, EsException> {
    use std::cmp::Ordering;
    docs.sort_by_key(|h| h.doc);
    let order = |a: &SortedHit, b: &SortedHit| sort.compare(&a.values, &b.values).then(a.doc.cmp(&b.doc));
    // the groups (their slots), the slot of each value, and once top_n
    // groups are held, the slots in order (the TreeSet)
    let mut groups: Vec<(SortedHit, GroupKey)> = Vec::new();
    let mut by_key: HashMap<GroupKey, usize> = HashMap::new();
    let mut ordered: Option<Vec<usize>> = None;
    let insert = |ordered: &mut Vec<usize>, groups: &[(SortedHit, GroupKey)], slot: usize| {
        let at = ordered.partition_point(|&s| order(&groups[s].0, &groups[slot].0) == Ordering::Less);
        ordered.insert(at, slot);
    };
    for h in docs {
        // isCompetitive: past the search_after value, then better than the
        // bottom group (an equal doc is not)
        if let Some(top) = after {
            if sort.compare(&top[..1], &h.values[..1]) != Ordering::Less {
                continue;
            }
        }
        if let Some(ordered) = &ordered {
            let bottom = &groups[*ordered.last().expect("top_n groups")].0;
            if sort.compare(&bottom.values, &h.values) != Ordering::Greater {
                continue;
            }
        }
        let key = key_of(h.doc)?;
        match by_key.get(&key).copied() {
            None if groups.len() < top_n => {
                by_key.insert(key.clone(), groups.len());
                groups.push((h, key));
                if groups.len() == top_n {
                    let mut slots: Vec<usize> = (0..groups.len()).collect();
                    slots.sort_by(|&a, &b| order(&groups[a].0, &groups[b].0));
                    ordered = Some(slots);
                }
            }
            None => {
                // the bottom group makes room
                let slots = ordered.as_mut().expect("top_n groups");
                let slot = slots.pop().expect("top_n groups");
                by_key.remove(&groups[slot].1);
                by_key.insert(key.clone(), slot);
                groups[slot] = (h, key);
                insert(slots, &groups, slot);
            }
            Some(slot) => {
                if sort.compare(&groups[slot].0.values, &h.values) != Ordering::Greater {
                    continue;
                }
                if let Some(slots) = ordered.as_mut() {
                    slots.retain(|&s| s != slot);
                }
                groups[slot].0 = h;
                if let Some(slots) = ordered.as_mut() {
                    insert(slots, &groups, slot);
                }
            }
        }
    }
    let slots = match ordered {
        Some(slots) => slots,
        None => {
            let mut slots: Vec<usize> = (0..groups.len()).collect();
            slots.sort_by(|&a, &b| order(&groups[a].0, &groups[b].0));
            slots
        }
    };
    let mut taken: Vec<Option<(SortedHit, GroupKey)>> = groups.into_iter().map(Some).collect();
    Ok(slots.into_iter().map(|s| taken[s].take().expect("each slot once")).collect())
}

/// TopFieldGroups.merge over the shards' groups (already in
/// TopDocs.merge's order): the first doc of each group value, the
/// window's from those after `from`.
pub(crate) fn dedup_window<T>(merged: Vec<(usize, T)>, key: impl Fn(usize, &T) -> GroupKey, from: usize, size: usize) -> Vec<(usize, T)> {
    let mut seen: HashSet<GroupKey> = HashSet::new();
    let mut out = Vec::new();
    let mut upto = 0;
    for (shard, hit) in merged {
        if upto >= from + size {
            break;
        }
        if !seen.insert(key(shard, &hit)) {
            continue;
        }
        if upto >= from {
            out.push((shard, hit));
        }
        upto += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// ExpandSearchPhase
// ---------------------------------------------------------------------------

/// The source of a group search (buildExpandSearchSourceBuilder, then the
/// group's query): the definition's window and fetch options, its inner
/// collapse, and a bool query of the request's query (`query`, as JSON)
/// and the group's value (`value`: the hit's first value of the collapse
/// field); the request's post filter (`post_filter`, as JSON) is kept.
pub(crate) fn group_body(
    field: &str,
    value: Option<&Value>,
    query: Option<&str>,
    post_filter: Option<&str>,
    o: &InnerHitOptions,
) -> String {
    let json = |v: &Value| serde_json::to_string(v).expect("JSON");
    let mut members: Vec<String> = vec![format!(r#""from":{}"#, o.from), format!(r#""size":{}"#, o.size)];
    if let Some(sort) = &o.sort {
        members.push(format!(r#""sort":{}"#, json(sort)));
    }
    if let Some(source) = &o.source {
        members.push(format!(r#""_source":{}"#, json(source)));
    }
    if let Some(fields) = &o.fields {
        members.push(format!(r#""fields":{}"#, json(fields)));
    }
    if let Some(fields) = &o.docvalue_fields {
        members.push(format!(r#""docvalue_fields":{}"#, json(fields)));
    }
    // storedField(name) for each name: `_none_` (no names) sets none
    if let Some(fields) = &o.stored_fields {
        let names: Vec<&Value> = match fields {
            Value::Array(items) => items.iter().collect(),
            one => vec![one],
        };
        if !names.is_empty() && names != [&Value::String("_none_".into())] {
            members.push(format!(r#""stored_fields":{}"#, json(&Value::Array(names.into_iter().cloned().collect()))));
        }
    }
    if let Some(h) = &o.highlight {
        members.push(format!(r#""highlight":{}"#, json(h)));
    }
    // explain, version and seq_no_primary_term are set either way; their
    // default (false) changes nothing
    for (key, set) in [("explain", o.explain), ("track_scores", o.track_scores), ("version", o.version), ("seq_no_primary_term", o.seq_no_primary_term)] {
        if set {
            members.push(format!(r#""{key}":true"#));
        }
    }
    if let Some(inner) = &o.collapse {
        members.push(format!(r#""collapse":{{"field":{}}}"#, crate::json::string(inner)));
    }
    let name = crate::json::string(field);
    let group = match value {
        Some(v) => format!(r#""filter":[{{"match":{{{name}:{{"query":{}}}}}}}]"#, json(v)),
        None => format!(r#""must_not":[{{"exists":{{"field":{name}}}}}]"#),
    };
    let bool_query = match query {
        Some(q) => format!(r#"{{"bool":{{"must":[{q}],{group}}}}}"#),
        None => format!(r#"{{"bool":{{{group}}}}}"#),
    };
    members.push(format!(r#""query":{bool_query}"#));
    if let Some(filter) = post_filter {
        members.push(format!(r#""post_filter":{filter}"#));
    }
    format!("{{{}}}", members.join(","))
}

/// The members of a JSON object's text: each key with the byte ranges of
/// the whole member (from the key) and of its value.
pub(crate) fn members(json: &str) -> Vec<(String, Range<usize>, Range<usize>)> {
    let b = json.as_bytes();
    let ws = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        i
    };
    let mut out = Vec::new();
    let mut i = ws(ws(0) + 1);
    while i < b.len() && b[i] != b'}' {
        if b[i] == b',' {
            i = ws(i + 1);
        }
        let key_start = i;
        let key_end = skip_value(b, i);
        let key: String = serde_json::from_str(&json[key_start..key_end]).expect("a JSON string");
        i = ws(key_end);
        debug_assert_eq!(b[i], b':');
        i = ws(i + 1);
        let value_end = skip_value(b, i);
        out.push((key, key_start..value_end, i..value_end));
        i = ws(value_end);
    }
    out
}

/// The end of the JSON value starting at `i`.
fn skip_value(b: &[u8], mut i: usize) -> usize {
    match b[i] {
        b'"' => {
            i += 1;
            while b[i] != b'"' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i + 1
        }
        b'{' | b'[' => {
            let mut depth = 0usize;
            loop {
                match b[i] {
                    b'"' => {
                        i = skip_value(b, i);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return i + 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
        }
        _ => {
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']') && !b[i].is_ascii_whitespace() {
                i += 1;
            }
            i
        }
    }
}

/// SearchHit.setInnerHits: the hit's text with the group searches' hits
/// (`incoming`, each name's `{"hits":..}` text, in the order of the
/// phase's map) as its inner hits; a hit that has inner hits already
/// (the query's nested queries') gets a map of both, its own put first.
pub(crate) fn set_inner_hits(hit: &str, incoming: &JavaHashMap<String>) -> String {
    let render = |entries: Vec<(&str, &str)>| {
        let inner: Vec<String> = entries.into_iter().map(|(k, v)| format!("{}:{v}", crate::json::string(k))).collect();
        format!("{{{}}}", inner.join(","))
    };
    let (end, inner) = match members(hit).into_iter().find(|(k, _, _)| k == "inner_hits") {
        // the inner hits come last, after their comma
        Some((_, member, value)) => {
            let own = &hit[value.clone()];
            let own: Vec<(String, Range<usize>)> = members(own).into_iter().map(|(k, _, v)| (k, v)).collect();
            let mut merged: JavaHashMap<String> = JavaHashMap::with_expected_size(own.len() + incoming.len());
            for (k, v) in &own {
                merged.put(k, hit[value.start + v.start..value.start + v.end].to_string());
            }
            for (k, v) in incoming.iter() {
                merged.put(k, v.clone());
            }
            let end = hit[..member.start].rfind(',').expect("a member before");
            (end, render(merged.iter().map(|(k, v)| (k, v.as_str())).collect()))
        }
        None => (hit.len() - 1, render(incoming.iter().map(|(k, v)| (k, v.as_str())).collect())),
    };
    format!(r#"{},"inner_hits":{inner}}}"#, &hit[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// docs scored by their number (best last), by relevance
    fn scored(docs: impl Iterator<Item = (i32, f32)>) -> Vec<SortedHit> {
        docs.map(|(doc, score)| SortedHit { doc, score, values: vec![SortValue::Float(score)] }).collect()
    }

    #[test]
    fn groups_keep_their_best_doc_and_the_best_groups() {
        let sort = ShardSort::relevance();
        let docs = scored((0..6).map(|d| (d, d as f32)));
        let groups = [1i64, 2, 1, 3, 2, 4];
        let mut key = |doc: i32| Ok(GroupKey::Long(groups[doc as usize]));
        let top = top_groups(&sort, docs, &mut key, None, 3).unwrap();
        let got: Vec<(i32, GroupKey)> = top.into_iter().map(|(h, k)| (h.doc, k)).collect();
        assert_eq!(got, vec![(5, GroupKey::Long(4)), (4, GroupKey::Long(2)), (3, GroupKey::Long(3))]);
    }

    #[test]
    fn a_multi_valued_doc_fails_only_when_competitive() {
        let sort = ShardSort::relevance();
        let docs = scored((0..3).map(|d| (d, (3 - d) as f32)));
        // doc 2 scores worst: once the groups are full it is never read
        let mut key = |doc: i32| if doc == 2 { Err(EsException::illegal_argument("multi")) } else { Ok(GroupKey::Long(doc as i64)) };
        assert_eq!(top_groups(&sort, docs.clone(), &mut key, None, 2).unwrap().len(), 2);
        assert!(top_groups(&sort, docs, &mut key, None, 3).is_err());
    }

    #[test]
    fn the_window_keeps_the_first_doc_of_each_group() {
        let merged = vec![(0usize, 'a'), (1, 'b'), (0, 'c'), (1, 'd'), (1, 'e')];
        let key = |_s: usize, c: &char| GroupKey::Long(match c { 'a' | 'b' => 1, 'c' => 2, _ => 3 });
        assert_eq!(dedup_window(merged.clone(), key, 0, 10), vec![(0, 'a'), (0, 'c'), (1, 'd')]);
        assert_eq!(dedup_window(merged, key, 1, 1), vec![(0, 'c')]);
    }

    #[test]
    fn inner_hits_join_the_hits_own() {
        let incoming = JavaHashMap::from_puts([("x".to_string(), "1".to_string())]);
        assert_eq!(set_inner_hits(r#"{"_id":"1","sort":[1]}"#, &incoming), r#"{"_id":"1","sort":[1],"inner_hits":{"x":1}}"#);
        assert_eq!(
            set_inner_hits(r#"{"_id":"1","inner_hits":{"n":{"hits":{"a":"}"}}}}"#, &incoming),
            r#"{"_id":"1","inner_hits":{"x":1,"n":{"hits":{"a":"}"}}}}"#
        );
        let m = members(r#"{ "a" : [1,{"b":"]"}], "c":"d\"" , "e":-1.5E3}"#);
        let keys: Vec<&str> = m.iter().map(|(k, _, _)| k.as_str()).collect();
        assert_eq!(keys, ["a", "c", "e"]);
    }

    #[test]
    fn the_group_body_bools_the_query_and_the_value() {
        let o = InnerHitOptions { name: Some("n".into()), size: 2, ..InnerHitOptions::default() };
        assert_eq!(
            group_body("f", Some(&serde_json::json!(3)), Some(r#"{"match_all":{}}"#), None, &o),
            r#"{"from":0,"size":2,"query":{"bool":{"must":[{"match_all":{}}],"filter":[{"match":{"f":{"query":3}}}]}}}"#
        );
        assert_eq!(group_body("f", None, None, None, &o), r#"{"from":0,"size":2,"query":{"bool":{"must_not":[{"exists":{"field":"f"}}]}}}"#);
    }
}
