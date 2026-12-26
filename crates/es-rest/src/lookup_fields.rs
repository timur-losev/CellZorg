// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/index/mapper/LookupRuntimeFieldType.java
//   server/src/main/java/org/elasticsearch/action/search/FetchLookupFieldsPhase.java
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/LookupField.java
//   server/src/main/java/org/elasticsearch/search/SearchHit.java (resolveLookupFields)
//   server/src/main/java/org/elasticsearch/action/search/SearchPhaseExecutionException.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Lookup runtime fields: a field whose values are the fields of documents
// of another index, found by a term query on the values of an input field.
// The fetch gives each hit, for every value of its input field, a lookup
// (LookupField: the target index, the term query, the fields to fetch);
// once the hits are fetched (after ExpandSearchPhase), the coordinating
// node runs each distinct lookup as a search of one hit and puts the
// looked-up hits' fields in their place (FetchLookupFieldsPhase).
//
// The hits are rendered before that phase: a lookup renders as a
// placeholder object in its field's array, which only a lookup field's
// array holds, and the phase replaces the array (or removes the field
// when nothing was found). JVM artifacts not carried over: the
// MultiSearchRequest and the circuit breaker charge of the looked-up
// values (accounting of the JVM heap, never in a response).

use std::collections::BTreeSet;
use std::sync::Arc;

use core_codec_lucene::java_hash::hash_map_order;
use es_data::json::string;
use es_index::errors::EsException;
use serde_json::{json, Value};

use crate::collapse::members;
use crate::dsl::{err, DslError};

/// LookupRuntimeFieldType.CONTENT_TYPE
pub(crate) const TYPE: &str = "lookup";

/// LookupRuntimeFieldType.termQuery
pub(crate) fn not_searchable(field: &str) -> DslError {
    err("illegal_argument_exception", format!("Cannot search on field [{field}] since it is a lookup field."))
}

/// MappedFieldType.fielddataBuilder, which LookupRuntimeFieldType keeps
pub(crate) fn no_fielddata(field: &str) -> String {
    format!("Fielddata is not supported on field [{field}] of type [{TYPE}]")
}

/// FetchLookupFieldsPhase.NAME
const PHASE: &str = "fetch_lookup_fields";

/// LookupField: a search of one hit of `index` by a term query of `field`
/// on `value`, fetching the fields (FieldAndFormat: a field and its format).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct LookupField {
    pub(crate) index: String,
    pub(crate) field: String,
    pub(crate) value: String,
    pub(crate) fetch_fields: Vec<(String, Option<String>)>,
}

impl LookupField {
    /// The placeholder a hit renders in its field's array until the phase
    /// resolves it.
    pub(crate) fn placeholder(&self) -> String {
        let fetch: Vec<Value> = self.fetch_fields.iter().map(|(f, format)| json!([f, format])).collect();
        json!({"index": self.index, "field": self.field, "value": self.value, "fetch_fields": fetch}).to_string()
    }

    fn from_placeholder(v: &Value) -> LookupField {
        let text = |k: &str| v[k].as_str().expect("a placeholder member").to_string();
        let fetch_fields = v["fetch_fields"]
            .as_array()
            .expect("the placeholder's fields")
            .iter()
            .map(|f| (f[0].as_str().expect("a field").to_string(), f[1].as_str().map(str::to_string)))
            .collect();
        LookupField { index: text("index"), field: text("field"), value: text("value"), fetch_fields }
    }

    /// LookupField.toSearchRequest: the term query, no scores, `size` 1,
    /// no source, the fields; the target index with the request's
    /// default options
    pub(crate) fn search_body(&self) -> String {
        let fields: Vec<Value> = self
            .fetch_fields
            .iter()
            .map(|(f, format)| match format {
                Some(format) => json!({"field": f, "format": format}),
                None => json!({"field": f}),
            })
            .collect();
        json!({
            "query": {"term": {self.field.clone(): {"value": self.value}}},
            "track_scores": false,
            "size": 1,
            "_source": false,
            "fields": fields,
        })
        .to_string()
    }
}

/// The fields of each hit of a lookup's search response that has any: a
/// map of field name to values (Collectors.toMap, a HashMap, over the
/// hit's fields in their order).
fn looked_up(body: &str) -> Vec<String> {
    let Some((_, _, hits)) = members(body).into_iter().find(|(k, _, _)| k == "hits") else { return Vec::new() };
    let hits = &body[hits];
    let Some((_, _, list)) = members(hits).into_iter().find(|(k, _, _)| k == "hits") else { return Vec::new() };
    let list = &hits[list];
    let mut out = Vec::new();
    for hit in array_elements(list) {
        let hit = &list[hit];
        let Some((_, _, fields)) = members(hit).into_iter().find(|(k, _, _)| k == "fields") else { continue };
        let fields = &hit[fields];
        let entries: Vec<(String, &str)> = members(fields).into_iter().map(|(k, _, v)| (k, &fields[v])).collect();
        if entries.is_empty() {
            continue;
        }
        let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        let parts: Vec<String> = hash_map_order(&keys).into_iter().map(|i| format!("{}:{}", string(&entries[i].0), entries[i].1)).collect();
        out.push(format!("{{{}}}", parts.join(",")));
    }
    out
}

/// The byte ranges of a JSON array's elements.
fn array_elements(array: &str) -> Vec<std::ops::Range<usize>> {
    let b = array.as_bytes();
    let close = array.rfind(']').expect("an array");
    let mut out = Vec::new();
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    let mut start: Option<usize> = None;
    let mut last = 0;
    for i in array.find('[').expect("an array") + 1..close {
        let c = b[i];
        if in_string {
            match c {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            last = i + 1;
            continue;
        }
        match c {
            b',' if depth == 0 => {
                out.extend(start.take().map(|s| s..last));
                continue;
            }
            c if c.is_ascii_whitespace() => continue,
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth -= 1,
            _ => {}
        }
        start.get_or_insert(i);
        last = i + 1;
    }
    out.extend(start.map(|s| s..last));
    out
}

/// A hit's lookup fields: each lookup field's name and lookups, in the
/// order the hit holds its fields.
fn hit_lookups(hit: &str, names: &BTreeSet<String>) -> Vec<(String, Vec<LookupField>)> {
    let Some((_, _, fields)) = members(hit).into_iter().find(|(k, _, _)| k == "fields") else { return Vec::new() };
    let fields = &hit[fields];
    members(fields)
        .into_iter()
        .filter(|(k, _, _)| names.contains(k))
        .map(|(k, _, v)| {
            let placeholders: Vec<Value> = serde_json::from_str(&fields[v]).expect("a lookup field's placeholders");
            (k, placeholders.iter().map(LookupField::from_placeholder).collect())
        })
        .collect()
}

/// SearchHit.resolveLookupFields: each lookup field's values replaced by
/// its lookups' found fields, a field that found none removed (with the
/// `fields` section once no field is left).
fn resolve_hit(hit: &str, names: &BTreeSet<String>, results: &[(LookupField, Vec<String>)]) -> String {
    let Some((_, member, fields_range)) = members(hit).into_iter().find(|(k, _, _)| k == "fields") else { return hit.to_string() };
    let fields = &hit[fields_range.clone()];
    let mut kept: Vec<String> = Vec::new();
    for (k, _, v) in members(fields) {
        if !names.contains(&k) {
            kept.push(format!("{}:{}", string(&k), &fields[v]));
            continue;
        }
        let placeholders: Vec<Value> = serde_json::from_str(&fields[v]).expect("a lookup field's placeholders");
        let mut values: Vec<&str> = Vec::new();
        for p in &placeholders {
            let lookup = LookupField::from_placeholder(p);
            if let Some((_, found)) = results.iter().find(|(l, _)| *l == lookup) {
                values.extend(found.iter().map(String::as_str));
            }
        }
        if !values.is_empty() {
            kept.push(format!("{}:[{}]", string(&k), values.join(",")));
        }
    }
    if kept.is_empty() {
        // the member and the comma before it
        let start = hit[..member.start].rfind(',').expect("a member before the fields");
        return format!("{}{}", &hit[..start], &hit[member.end..]);
    }
    format!("{}{{{}}}{}", &hit[..fields_range.start], kept.join(","), &hit[fields_range.end..])
}

/// FetchLookupFieldsPhase: the distinct lookups of the hits run, in the
/// order the hits hold them, each by `search` (a search of the lookup's
/// body over its index); the hits then resolved. A failed lookup fails
/// the search: a SearchPhaseExecutionException of the phase over the
/// first failure, the others suppressed by it.
pub(crate) fn resolve(
    hits: &mut [String],
    names: &BTreeSet<String>,
    mut search: impl FnMut(&LookupField) -> Result<String, EsException>,
) -> Result<(), EsException> {
    if names.is_empty() {
        return Ok(());
    }
    let mut distinct: Vec<LookupField> = Vec::new();
    for hit in hits.iter() {
        for (_, lookups) in hit_lookups(hit, names) {
            for l in lookups {
                if !distinct.contains(&l) {
                    distinct.push(l);
                }
            }
        }
    }
    if distinct.is_empty() {
        return Ok(());
    }
    let mut results: Vec<(LookupField, Vec<String>)> = Vec::with_capacity(distinct.len());
    let mut failures: Vec<EsException> = Vec::new();
    for l in distinct {
        match search(&l) {
            Ok(body) => results.push((l, looked_up(&body))),
            Err(e) => failures.push(e),
        }
    }
    if let Some(cause) = EsException::first_suppressing_others(failures) {
        return Err(phase_failure(cause));
    }
    for hit in hits.iter_mut() {
        if !hit_lookups(hit, names).is_empty() {
            *hit = resolve_hit(hit, names, &results);
        }
    }
    Ok(())
}

/// AbstractSearchAsyncAction.onPhaseFailure(NAME, "failed to fetch lookup
/// fields", e): no shard failures, so no root cause and the cause's status
fn phase_failure(cause: EsException) -> EsException {
    let mut out = EsException::new("search_phase_execution_exception", "failed to fetch lookup fields", cause.status);
    out.own_xcontent = Some(format!(r#""phase":{},"grouped":true,"failed_shards":[]"#, string(PHASE)));
    out.no_root_cause = true;
    out.caused_by = Some(Box::new(cause));
    out
}

/// The lookups of an input field's values (LookupFieldValueFetcher
/// .fetchDocumentField: one per value, its toString as the term).
pub(crate) fn lookups(params: &es_data::mapping::runtime::LookupParams, inputs: &[String]) -> Vec<Arc<LookupField>> {
    inputs
        .iter()
        .map(|value| {
            Arc::new(LookupField {
                index: params.target_index.clone(),
                field: params.target_field.clone(),
                value: value.clone(),
                fetch_fields: params.fetch_fields.clone(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(value: &str) -> LookupField {
        LookupField {
            index: "ip_locations".into(),
            field: "_id".into(),
            value: value.into(),
            fetch_fields: vec![("city".into(), None), ("country".into(), Some("x".into()))],
        }
    }

    #[test]
    fn a_lookup_round_trips_through_its_placeholder() {
        let l = lookup("192.168.1.1");
        let v: Value = serde_json::from_str(&l.placeholder()).unwrap();
        assert_eq!(LookupField::from_placeholder(&v), l);
        assert_eq!(
            l.search_body(),
            r#"{"query":{"term":{"_id":{"value":"192.168.1.1"}}},"track_scores":false,"size":1,"_source":false,"fields":[{"field":"city"},{"field":"country","format":"x"}]}"#
        );
    }

    #[test]
    fn hits_take_the_looked_up_fields() {
        let names: BTreeSet<String> = ["location".to_string()].into();
        let a = lookup("a").placeholder();
        let b = lookup("b").placeholder();
        let mut hits = vec![
            format!(r#"{{"_index":"logs","_id":"1","fields":{{"msg":["one"],"location":[{a}]}}}}"#),
            format!(r#"{{"_index":"logs","_id":"2","fields":{{"location":[{b},{a}]}},"sort":[2]}}"#),
            format!(r#"{{"_index":"logs","_id":"3","fields":{{"location":[{b}]}}}}"#),
        ];
        let mut asked = Vec::new();
        resolve(&mut hits, &names, |l| {
            asked.push(l.value.clone());
            Ok(match l.value.as_str() {
                "a" => r#"{"took":1,"hits":{"total":{"value":1,"relation":"eq"},"hits":[{"_index":"ip_locations","_id":"a","fields":{"city":["Montreal"],"country":["Canada"]}}]}}"#.to_string(),
                _ => r#"{"took":1,"hits":{"total":{"value":0,"relation":"eq"},"hits":[]}}"#.to_string(),
            })
        })
        .unwrap();
        assert_eq!(asked, ["a", "b"]);
        // Collectors.toMap's HashMap: country before city
        let found = r#"{"country":["Canada"],"city":["Montreal"]}"#;
        assert_eq!(hits[0], format!(r#"{{"_index":"logs","_id":"1","fields":{{"msg":["one"],"location":[{found}]}}}}"#));
        assert_eq!(hits[1], format!(r#"{{"_index":"logs","_id":"2","fields":{{"location":[{found}]}},"sort":[2]}}"#));
        assert_eq!(hits[2], r#"{"_index":"logs","_id":"3"}"#);
    }

    #[test]
    fn a_failed_lookup_fails_the_phase() {
        let names: BTreeSet<String> = ["location".to_string()].into();
        let mut hits = vec![format!(r#"{{"_id":"1","fields":{{"location":[{},{}]}}}}"#, lookup("a").placeholder(), lookup("b").placeholder())];
        let e = resolve(&mut hits, &names, |l| Err(EsException::new("index_not_found_exception", format!("no such index [{}]", l.value), 404)))
            .unwrap_err();
        assert_eq!((e.error_type.as_str(), e.reason.as_str(), e.status), ("search_phase_execution_exception", "failed to fetch lookup fields", 404));
        assert!(e.no_root_cause);
        let cause = e.caused_by.unwrap();
        assert_eq!(cause.reason, "no such index [a]");
        assert_eq!(cause.suppressed.len(), 1);
    }

    #[test]
    fn array_elements_split_at_the_top_level() {
        let a = r#"[ {"x":[1,2]}, "a,b" ,3]"#;
        let parts: Vec<&str> = array_elements(a).into_iter().map(|r| &a[r]).collect();
        assert_eq!(parts, [r#"{"x":[1,2]}"#, r#""a,b""#, "3"]);
        assert!(array_elements("[]").is_empty());
    }
}
