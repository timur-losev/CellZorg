// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/index/mapper/:
//   DocumentParser.java (executeIndexTimeScripts: a SearchLookup over the
//     document, each field's script run once, the source as sent)
//   DocumentLeafReader.java (checkField: a field whose script has not run
//     yet runs first, a loop fails; the document's doc values and stored
//     fields)
//   FieldMapper.java (executeScript: on_script_error continue marks the
//     field ignored, else "Error executing script on field")
//   {Number,Keyword,Date,Boolean,Ip,GeoPoint}FieldMapper.java
//     (indexScriptValues: each emitted value indexed as the field indexes it)
//   MappingLookup.java (indexTimeLookup: the mapped fields, no runtime ones)
//
// The scripts of the mapping's fields, run on a document as it is parsed.
// Each script reads the document through a segment of its own written in
// memory (engine::document_segment); a script that reads a field whose
// script has not run yet stops, that script runs, the segment is written
// again with its values, and the first runs anew (JVM artifact: Elasticsearch
// runs the other script from inside the first, over the document in place;
// a script has no side effects, so running it again yields the same values).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use es_data::document::{DocError, IndexTimeScripts, ScriptValues, ScriptedDocument};
use es_data::mapping::runtime::RuntimeType;
use es_data::mapping::{FieldMapping, IndexScript, LeafKind, Mapping};

use crate::dsl::FieldMap;
use crate::runtime_fields::{Compiled, Emitted, RuntimeFieldType, ScriptFailure};
use crate::script_score::UNRESOLVED_FIELD;

/// Install the index-time scripts of this node (once, at start).
pub fn install() {
    es_data::document::install_index_time_scripts(Box::new(Scripts));
}

struct Scripts;

/// A mapping's field scripts compiled against its index-time lookup
struct Prepared {
    fields: Vec<(String, Compiled)>,
}

thread_local! {
    /// the compiled scripts of the mappings this thread parsed documents
    /// of, by the mapping source's hash (ScriptCompiler's cache; the
    /// scripts are compiled once per mapping where Elasticsearch builds
    /// the mapper)
    static PREPARED: RefCell<HashMap<u64, Rc<Prepared>>> = RefCell::new(HashMap::new());
}

impl IndexTimeScripts for Scripts {
    fn execute(&self, doc: &mut ScriptedDocument<'_, '_>) -> Result<(), DocError> {
        let prepared = prepare(doc.mapping())?;
        let source = es_data::json::parse(doc.source()).ok().map(|n| crate::update::from_node(&n, false));
        let mut run = Run { prepared: &prepared, source, done: vec![false; prepared.fields.len()], path: Vec::new() };
        for i in 0..prepared.fields.len() {
            run.field(doc, i)?;
        }
        Ok(())
    }
}

fn prepare(mapping: &Mapping) -> Result<Rc<Prepared>, DocError> {
        let source = es_data::mapping_source::mapping_source_bytes(mapping);
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            source.hash(&mut h);
            h.finish()
        };
        if let Some(p) = PREPARED.with(|c| c.borrow().get(&key).cloned()) {
            return Ok(p);
        }
        // MappingLookup.indexTimeLookup: the mapped fields (the source as
        // sent is at hand, whatever the source mode)
        let value: serde_json::Value = serde_json::from_slice(&source).unwrap_or_default();
        let mut map: FieldMap = crate::dsl::kinds_from_mapping_with(&value, &mapping.analysis);
        crate::dsl::index_flags_from(&mut map, mapping);
        map.runtime.clear();
        map.source_stored = true;
        let mut fields = Vec::new();
        for f in mapping.index_time_script_fields() {
            let script = f.script.as_ref().expect("a script field");
            let rt = Arc::new(runtime_type(f, script)?);
            let compiled = Compiled::new(rt, &map).map_err(|e| failed_on(&f.full_path, doc_err(e.kind, e.reason.clone())))?;
            fields.push((f.full_path.clone(), compiled));
        }
        let prepared = Rc::new(Prepared { fields });
        PREPARED.with(|c| {
            let mut cache = c.borrow_mut();
            if cache.len() > 64 {
                cache.clear();
            }
            cache.insert(key, prepared.clone());
        });
        Ok(prepared)
}

/// The field's script as the script context of its type compiles it
/// (the field types' compile: LongFieldScript, DoubleFieldScript, ...)
pub(crate) fn runtime_type(f: &FieldMapping, script: &IndexScript) -> Result<RuntimeFieldType, DocError> {
    let (ty, formatter) = match &f.kind {
        LeafKind::Number { .. } => (RuntimeType::Long, es_data::date::default_formatter()),
        LeafKind::FloatingPoint { .. } => (RuntimeType::Double, es_data::date::default_formatter()),
        LeafKind::Keyword { .. } => (RuntimeType::Keyword, es_data::date::default_formatter()),
        LeafKind::Date { formatter, .. } => (RuntimeType::Date, *formatter),
        LeafKind::Boolean { .. } => (RuntimeType::Boolean, es_data::date::default_formatter()),
        LeafKind::Ip { .. } => (RuntimeType::Ip, es_data::date::default_formatter()),
        LeafKind::GeoPoint { .. } => (RuntimeType::GeoPoint, es_data::date::default_formatter()),
        other => {
            return Err(doc_err(
                "illegal_argument_exception",
                format!("Unknown parameter [script] for mapper [{}] of type [{}]", f.full_path, other.type_name()),
            ))
        }
    };
    Ok(RuntimeFieldType {
        name: f.full_path.clone(),
        ty,
        script: Some(crate::script::Script {
            script_type: crate::script::ScriptType::Inline,
            lang: Some(script.lang.clone()),
            id_or_code: script.source.clone(),
            params: script.params.clone(),
            options: Some(script.options.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect()),
            stored: None,
        }),
        // the script's own failure is the field's (executeScript)
        on_error_continue: false,
        formatter,
        parent: None,
    })
}

/// A failure of the document
fn doc_err(kind: &str, reason: impl Into<String>) -> DocError {
    DocError { error_type: kind.to_string(), reason: reason.into(), caused_by: None, java: false, parse_location: None, metadata: Vec::new() }
}

/// FieldMapper.executeScript's failure (a DocumentParsingException at no
/// location)
fn failed_on(field: &str, cause: DocError) -> DocError {
    DocError {
        caused_by: Some(Box::new(cause)),
        ..doc_err("document_parsing_exception", format!("Error executing script on field [{field}]"))
    }
}

/// One document's run of its field scripts: which have run, and the
/// fields being resolved (DocumentLeafReader.fieldPath)
struct Run<'p> {
    prepared: &'p Prepared,
    source: Option<crate::update::Value>,
    done: Vec<bool>,
    path: Vec<String>,
}

impl Run<'_> {
    fn field(&mut self, doc: &mut ScriptedDocument<'_, '_>, i: usize) -> Result<(), DocError> {
        loop {
            if self.done[i] {
                return Ok(());
            }
            let (name, compiled) = &self.prepared.fields[i];
            let mapping_field = doc
                .script_fields()
                .into_iter()
                .find(|f| &f.full_path == name)
                .expect("the mapping's script field");
            let seg = es_index::engine::document_segment(doc.mapping(), doc.fields())
                .map_err(|e| failed_on(name, doc_err("illegal_argument_exception", e)))?;
            let unresolved: Vec<String> =
                self.prepared.fields.iter().enumerate().filter(|(j, _)| !self.done[*j]).map(|(_, (n, _))| n.clone()).collect();
            let result = {
                let mut leaf = compiled.leaf(&seg);
                leaf.set_unresolved(unresolved);
                leaf.values_with_source(0, self.source.as_ref())
            };
            let failure = match result {
                Ok(emitted) => {
                    self.done[i] = true;
                    let is_date = matches!(mapping_field.kind, LeafKind::Date { .. });
                    return doc.index_values(mapping_field, values_of(emitted, is_date)).map_err(|e| failed_on(name, e));
                }
                Err(e) => e,
            };
            let script_failure = failure.downcast_ref::<ScriptFailure>();
            // DocumentLeafReader.checkField: the other field's script first
            if let Some(other) = script_failure.and_then(|f| unresolved_field(&f.0.cause)) {
                if self.path.contains(&other) {
                    let reason = format!("Loop in field resolution detected: {}->{other}", self.path.join("->"));
                    return self.fail(doc, i, doc_err("illegal_argument_exception", reason));
                }
                let j = self.prepared.fields.iter().position(|(n, _)| *n == other).expect("an unresolved script field");
                self.path.push(other);
                let resolved = self.field(doc, j);
                self.path.pop();
                resolved?;
                continue;
            }
            let cause = match script_failure {
                Some(f) => doc_error(&f.exception()),
                None => match failure.downcast::<es_index::errors::EsException>() {
                    Ok(e) => doc_error(&e),
                    Err(e) => doc_err("illegal_argument_exception", e.to_string()),
                },
            };
            return self.fail(doc, i, cause);
        }
    }

    /// FieldMapper.executeScript: on_script_error continue marks the field
    /// ignored, else the document fails
    fn fail(&mut self, doc: &mut ScriptedDocument<'_, '_>, i: usize, cause: DocError) -> Result<(), DocError> {
        let name = &self.prepared.fields[i].0;
        let continues = doc
            .script_fields()
            .into_iter()
            .find(|f| &f.full_path == name)
            .and_then(|f| f.script.as_ref())
            .is_some_and(|s| s.on_error_continue);
        if continues {
            self.done[i] = true;
            doc.add_ignored(name);
            return Ok(());
        }
        Err(failed_on(name, cause))
    }
}

/// The field a script's read stopped on (UNRESOLVED_FIELD in its causes)
fn unresolved_field(cause: &painless::Cause) -> Option<String> {
    let mut at = Some(cause);
    while let Some(c) = at {
        if c.kind == UNRESOLVED_FIELD {
            return c.reason.clone();
        }
        at = c.caused_by.as_deref();
    }
    None
}

/// An exception as a document's failure cause
fn doc_error(e: &es_index::errors::EsException) -> DocError {
    DocError { caused_by: e.caused_by.as_deref().map(|c| Box::new(doc_error(c))), ..doc_err(&e.error_type, e.reason.clone()) }
}

/// The emitted values as the field indexes them (each type's
/// valuesForDoc: a boolean's falses, then its trues)
fn values_of(emitted: Emitted, is_date: bool) -> ScriptValues {
    match emitted {
        Emitted::Strings(v) => ScriptValues::Strings(v),
        Emitted::Longs(v) if is_date => ScriptValues::Dates(v),
        Emitted::Longs(v) => ScriptValues::Longs(v),
        Emitted::Doubles(v) => ScriptValues::Doubles(v),
        Emitted::Booleans { falses, trues } => {
            ScriptValues::Booleans(std::iter::repeat_n(false, falses as usize).chain(std::iter::repeat_n(true, trues as usize)).collect())
        }
        Emitted::Ips(v) => ScriptValues::Ips(
            v.iter().map(|b| es_data::inet::to_addr_string(es_data::inet::Addr::decode(b))).collect(),
        ),
        Emitted::GeoPoints(v) => ScriptValues::Points(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_codec_lucene::indexing_chain::DocValue;
    use es_data::document::{parse_document, SeqNos};

    const SEQ: SeqNos = SeqNos { version: 1, seq_no: 0, primary_term: 1 };

    fn mapping(properties: serde_json::Value) -> Mapping {
        crate::runtime_scripts::install();
        install();
        Mapping::parse(&serde_json::json!({ "properties": properties })).expect("a mapping")
    }

    fn numbers(fields: &[core_codec_lucene::indexing_chain::DocField], name: &str) -> Vec<i64> {
        fields
            .iter()
            .filter(|f| f.name == name)
            .filter_map(|f| match f.doc_value {
                Some(DocValue::SortedNumeric(n)) => Some(n),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_field_script_indexes_what_it_emits_reading_other_scripted_fields_first() {
        let m = mapping(serde_json::json!({
            "voltage": {"type": "long"},
            // reads a field whose own script has not run yet
            "a_tens": {"type": "long", "script": "for (long v : doc['b_doubled']) { emit(v * 10) }"},
            "b_doubled": {"type": "long", "script": {"source": "emit(doc['voltage'].value * params.k)", "params": {"k": 2}}},
        }));
        let parsed = parse_document(&m, "1", br#"{"voltage": 3}"#, &SEQ).expect("parsed");
        assert_eq!(numbers(&parsed.fields, "b_doubled"), vec![6]);
        assert_eq!(numbers(&parsed.fields, "a_tens"), vec![60]);
    }

    #[test]
    fn a_loop_between_scripts_fails_the_document() {
        let m = mapping(serde_json::json!({
            "v": {"type": "long"},
            "a": {"type": "long", "script": "emit(doc['b'].value)"},
            "b": {"type": "long", "script": "emit(doc['a'].value)"},
        }));
        let e = parse_document(&m, "1", br#"{"v": 1}"#, &SEQ).expect_err("a loop");
        assert_eq!(e.error_type, "document_parsing_exception");
        assert_eq!(e.reason, "Error executing script on field [a]");
        assert_eq!(e.caused_by.expect("a cause").reason, "Loop in field resolution detected: b->a->b");
    }

    #[test]
    fn on_script_error_continue_marks_the_field_ignored() {
        let m = mapping(serde_json::json!({
            "k": {"type": "keyword"},
            "n": {"type": "long", "on_script_error": "continue", "script": "emit(Long.parseLong(doc['k'].value))"},
        }));
        let parsed = parse_document(&m, "1", br#"{"k": "x"}"#, &SEQ).expect("parsed");
        assert!(numbers(&parsed.fields, "n").is_empty());
        assert!(parsed.fields.iter().any(|f| f.name == "_ignored"));
    }

    #[test]
    fn the_mapping_shows_the_script_and_refuses_what_cannot_take_one() {
        let m = mapping(serde_json::json!({
            "v": {"type": "long"},
            "s": {"type": "long", "on_script_error": "continue", "script": {"source": "emit(1)", "params": {"k": 2}}},
        }));
        let source = es_data::mapping_source::mapping_source(&m);
        let s = &source["_doc"]["properties"]["s"];
        assert_eq!(s["script"], serde_json::json!({"source": "emit(1)", "lang": "painless", "params": {"k": 2}}));
        assert_eq!(s["on_script_error"], "continue");
        // a value in the source
        let e = parse_document(&m, "1", br#"{"s": 1}"#, &SEQ).expect_err("refused");
        assert!(e.reason.contains("failed to parse field [s] of type [long]"), "{}", e.reason);
        assert_eq!(e.caused_by.expect("a cause").reason, "Cannot index data directly into a field with a [script] parameter");
        // NumberType.compile: long and double only
        let e = Mapping::parse(&serde_json::json!({"properties": {"i": {"type": "integer", "script": "emit(1)"}}}))
            .expect_err("an integer refuses a script");
        assert_eq!(e.reason, "Failed to parse mapping: Unknown parameter [script] for mapper [i]");
        // compiled when the mapping is built
        let e = Mapping::parse(&serde_json::json!({"properties": {"l": {"type": "long", "script": "emit("}}}))
            .expect_err("a compile error");
        assert_eq!(e.reason, "Failed to parse mapping: compile error");
    }
}
