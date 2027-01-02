// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/get/ShardGetService.java
//     (maybeExcludeVectorFields, shouldExcludeVectorsFromSource, innerGetFetch's source)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java
//     (newSourceLoader, syntheticVectorsLoader, removeExcludedSyntheticVectorFields)
//   server/src/main/java/org/elasticsearch/index/mapper/SourceLoader.java
//     (Stored, SyntheticVectors, applySyntheticVectors, applyPatches)
//   server/src/main/java/org/elasticsearch/common/xcontent/support/XContentMapValues.java
//     (insertValue, extractSuffixMaps, extractNestedSources, extractValue, nodeMapValue)
//   server/src/main/java/org/elasticsearch/search/lookup/Source.java (withMutations, fromMap, filter)
//   server/src/main/java/org/elasticsearch/action/update/UpdateHelper.java,
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/FetchSourceContext.java
//     (FETCH_ALL_SOURCE: an update reads the source with its vectors)
//   server/src/main/java/org/elasticsearch/index/mapper/BinaryFieldMapper.java (syntheticVectorsLoader:
//     patchedIntoSource, the values of a columnar_stored source put back)
//
// The _source of a document whose mapping has dense_vector fields. The
// stored source leaves their values out (index.mapping.exclude_source_vectors,
// always true here); a fetch puts them back from the doc values when it
// does not exclude vectors (`exclude_vectors: false`), or puts back the ones
// its includes name explicitly. Which source loader a fetch gets:
//   - some vector field to put back, and the document has a value for one:
//     the stored source parsed into an ordered map, each value inserted at
//     its path (in the mapping's order of the fields), the map written out
//     again - a source held as a map, which a fetch filter filters as a map
//     (its result in HashMap order);
//   - vector fields excluded and none put back: the stored source through
//     a byte filter excluding them (written out again; a fetch filter then
//     filters those bytes);
//   - no vector field in the mapping: the stored source as it is.
// A search's `fields` option keeps the vector fields its patterns match in
// the loaded source (the fields fetch reads them there) and excludes them
// from the rendered _source instead (late excludes), unless the request's
// filter includes them explicitly.
//
// JVM artifacts not carried over: the leaf loaders and their per-segment
// readers; the document's vector doc values come with the get result.

use es_data::json::parse;
use es_data::mapping::{FieldMapping, LeafKind, Mapping, SourceMode};
use es_data::vector_value::{vector_json, VectorValue};

/// A document's vectors, by field and nested object (GetResult.vectors):
/// the bytes, or why the segment's vectors of that field cannot be read
/// yet.
pub(crate) type DocVectors = [VectorValue];
use es_index::engine::{GetResult, SourceRequest};
use es_index::errors::EsException;

use crate::source_filter::{detected_as_json, fetched_source, undetected_source, FetchSourceContext, SourceFilter};
use crate::update::{from_node, write_map, JMap, Value};

/// A loaded source: the bytes of a source read as bytes, or of one held as
/// a map (Source.fromMap, written in the map's order). Filtering tells them
/// apart.
pub(crate) enum Loaded {
    Bytes(Vec<u8>),
    Map(Vec<u8>),
}

impl Loaded {
    pub(crate) fn bytes(&self) -> &[u8] {
        match self {
            Loaded::Bytes(b) | Loaded::Map(b) => b,
        }
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        match self {
            Loaded::Bytes(b) | Loaded::Map(b) => b,
        }
    }

    /// Source.filter: filterBytes for bytes, filterMap for a map.
    pub(crate) fn filter(&self, filter: &SourceFilter) -> Result<Vec<u8>, EsException> {
        match self {
            Loaded::Bytes(b) => Ok(filter.filter_bytes(b)?),
            Loaded::Map(m) => Ok(filter.filter_map_bytes(m)?),
        }
    }
}

/// The source loader of one fetch (maybeExcludeVectorFields, then
/// MappingLookup.newSourceLoader with the filter it gives).
pub(crate) struct VectorSource {
    /// the vector fields put back, in the mapping's order, with their
    /// mappings and the nested objects above them (syntheticVectorsLoader)
    patch: Vec<(String, FieldMapping, Vec<String>)>,
    /// SourceLoader.Stored: the byte filter the stored source goes through
    /// when nothing is put back
    stored: Option<SourceFilter>,
}

impl VectorSource {
    /// The loader of a mapping without vector fields: the stored source.
    pub(crate) fn none() -> VectorSource {
        VectorSource { patch: Vec::new(), stored: None }
    }

    pub(crate) fn new(mapping: &Mapping, fetch: Option<&FetchSourceContext>) -> VectorSource {
        Self::for_fetch(mapping, fetch, None, false).0
    }

    /// The loader of a search's fetch, given the patterns of its `fields`
    /// option, with the vector fields to exclude from the rendered _source
    /// once the fields are fetched (maybeExcludeVectorFields' late
    /// excludes) and those the synthetic loader leaves out. A source the
    /// synthetic loader rebuilds (`synthesized`) holds its vectors already:
    /// the excluded ones are the synthetic loader's filter
    /// (MappingLookup.newSourceLoader), nothing is put back.
    pub(crate) fn for_fetch(
        mapping: &Mapping,
        fetch: Option<&FetchSourceContext>,
        fields_patterns: Option<&[String]>,
        synthesized: bool,
    ) -> (VectorSource, Vec<String>, Vec<String>) {
        // maybeExcludeVectorFields: the vector embedding fields are left
        // out; those the index left out of the stored source are put back
        let fields = mapping.vector_embedding_fields();
        let synthetic = mapping.synthetic_vector_field_list();
        let mut late: Vec<String> = Vec::new();
        if fields.is_empty() && synthetic.is_empty() {
            return (VectorSource::none(), late, Vec::new());
        }
        // shouldExcludeVectorsFromSource: the request's choice, else the
        // index setting
        let exclude = fetch.and_then(|f| f.exclude_vectors).unwrap_or(mapping.param_defaults.exclude_source_vectors);
        let filter = if exclude {
            // the vector fields the request's filter explicitly includes and
            // does not drop are kept, and so are those the fields option
            // asks for (excluded late); the others are excluded
            let user = fetch.map(FetchSourceContext::filter);
            let mut excludes: Vec<String> = Vec::new();
            for f in &fields {
                let excluded = match &user {
                    Some(u) if u.is_explicitly_included(f) => u.is_path_filtered(f, false),
                    _ if fields_patterns.is_some_and(|p| es_index::glob::simple_match_any(p, f)) => {
                        late.push(f.clone());
                        false
                    }
                    _ => true,
                };
                if excluded {
                    excludes.push(f.clone());
                }
            }
            (!excludes.is_empty()).then_some(excludes)
        } else {
            None
        };
        if synthesized {
            return (VectorSource::none(), late, filter.unwrap_or_default());
        }
        let patch: Vec<(String, FieldMapping, Vec<String>)> = synthetic
            .iter()
            .filter(|f| !filter.as_ref().is_some_and(|ex| ex.contains(f)))
            .cloned()
            .filter_map(|f| match mapping.lookup(&f) {
                Some(m @ FieldMapping { kind: LeafKind::DenseVector(_) | LeafKind::SparseVector(_) | LeafKind::Binary, .. }) => {
                    let chain = es_data::vector_value::nested_chain(mapping, &f);
                    Some((f, m.clone(), chain))
                }
                _ => None,
            })
            .collect();
        // with fields to put back, the filter (vector excludes only) loses
        // theirs, which the stored source does not hold
        // (removeExcludedSyntheticVectorFields)
        let excludes = match filter {
            Some(ex) if !patch.is_empty() => ex.into_iter().filter(|f| !synthetic.contains(f)).collect(),
            Some(ex) => ex,
            None => Vec::new(),
        };
        let stored = (!excludes.is_empty()).then(|| SourceFilter::new(&[], &excludes));
        (VectorSource { patch, stored }, late, Vec::new())
    }

    /// The vector fields whose vectors the loader reads, with their mappers.
    pub(crate) fn patch_fields(&self) -> impl Iterator<Item = (&str, &FieldMapping)> {
        self.patch.iter().map(|(path, f, _)| (path.as_str(), f))
    }

    /// Whether a field the loader puts back sits inside a nested object.
    pub(crate) fn has_nested(&self) -> bool {
        self.patch.iter().any(|(_, _, chain)| !chain.is_empty())
    }

    /// The nested objects above a field the loader puts back.
    pub(crate) fn nested_chain(&self, field: &str) -> Vec<String> {
        self.patch.iter().find(|(f, ..)| f == field).map(|(_, _, c)| c.clone()).unwrap_or_default()
    }

    /// The loader leaves the stored source as it is.
    pub(crate) fn is_plain(&self) -> bool {
        self.patch.is_empty() && self.stored.is_none()
    }

    /// SourceLoader.Leaf.source for a document: its stored source and the
    /// vectors of its vector fields (a field whose vectors cannot be read
    /// yet fails the load when the loader puts it back).
    pub(crate) fn load(&self, stored: &[u8], vectors: &DocVectors) -> Result<Loaded, EsException> {
        let filtered;
        let stored = match &self.stored {
            Some(filter) => {
                filtered = filter.filter_bytes(stored)?;
                if self.patch.is_empty() {
                    return Ok(Loaded::Bytes(filtered));
                }
                filtered.as_slice()
            }
            None => stored,
        };
        // the fields in the mapping's order, a field's values in the order
        // of its nested objects: each map gets its vectors in field order
        let mut patches: Vec<(&VectorValue, String)> = Vec::new();
        for (path, f, _) in &self.patch {
            for v in vectors.iter().filter(|v| v.field == *path) {
                match &v.value {
                    Err(reason) => return Err(EsException::not_supported(reason.clone())),
                    Ok(bytes) => {
                        if let Some(json) = vector_json(&f.kind, bytes) {
                            patches.push((v, json));
                        }
                    }
                }
            }
        }
        if patches.is_empty() {
            return Ok(Loaded::Bytes(stored.to_vec()));
        }
        // Source.withMutations: the source as an ordered map
        let root = parse(stored).map_err(|_| EsException::not_supported("putting vectors back into a _source that is not JSON is not supported yet"))?;
        let Value::Map(map) = from_node(&root, false) else {
            return Err(EsException::not_supported("putting vectors back into a _source that is not a JSON object is not supported yet"));
        };
        let mut root = Value::Map(map);
        for (v, json) in patches {
            // applyPatches: a nested object's patches against its map, at
            // the path relative to the object
            let target = nested_target(&mut root, &v.nested)?;
            let relative = match v.nested.last() {
                Some((nested, _)) => &v.field[nested.len() + 1..],
                None => v.field.as_str(),
            };
            insert_value(relative, target, Value::Raw(json))?;
        }
        let Value::Map(map) = root else { unreachable!("the root stays a map") };
        let mut out = String::new();
        write_map(&map, &mut out);
        Ok(Loaded::Map(out.into_bytes()))
    }
}

/// How a get loads the source of a document of `mapping` for `fetch`
/// (ShardGetService.innerGetFetch): the source forced synthetic when
/// `force_synthetic`; a source the synthetic loader rebuilds under the
/// filter excluding the vector fields the get leaves out
/// (maybeExcludeVectorFields).
pub(crate) fn source_request(mapping: &Mapping, fetch: Option<&FetchSourceContext>, force_synthetic: bool) -> SourceRequest {
    let synthesized =
        mapping.source.mode == SourceMode::Synthetic || (force_synthetic && !mapping.source.mode.rebuilt());
    let synthetic_excludes = match synthesized {
        true => VectorSource::for_fetch(mapping, fetch, None, true).2,
        false => Vec::new(),
    };
    SourceRequest { force_synthetic, synthetic_excludes }
}

/// The _source a get returns (ShardGetService.innerGetFetch): None when it
/// is not fetched; else the document's source as its loader gives it,
/// through the fetch's filter. A source the synthetic loader rebuilt was
/// loaded for `fetch` (source_request).
pub(crate) fn get_source(
    mapping: &Mapping,
    get: &GetResult,
    fetch: Option<&FetchSourceContext>,
) -> Result<Option<Vec<u8>>, EsException> {
    let (stored, vectors) = (&get.source, &get.vectors);
    // ShardGetService.innerGetFetch: no source when the mapping disables
    // it (or the document has none stored)
    if !mapping.source_enabled() || stored.is_empty() {
        return Ok(None);
    }
    let loader = match get.synthesized {
        true => VectorSource::none(),
        false => VectorSource::new(mapping, fetch),
    };
    if loader.is_plain() {
        return fetched_source(stored, fetch);
    }
    match fetch {
        Some(f) if !f.fetch => return Ok(None),
        _ if !detected_as_json(stored) => return Err(undetected_source()),
        _ => {}
    }
    let loaded = loader.load(stored, vectors)?;
    match fetch.filter(|f| f.has_filter()) {
        Some(f) => loaded.filter(&f.filter()).map(Some),
        None => Ok(Some(loaded.into_bytes())),
    }
}

/// The source an update reads (getForUpdate with FETCH_ALL_SOURCE: vectors
/// not excluded): the stored source with every vector of the document put
/// back.
pub(crate) fn source_for_update(mapping: &Mapping, stored: &[u8], vectors: &DocVectors) -> Result<Vec<u8>, EsException> {
    if vectors.is_empty() || !detected_as_json(stored) {
        return Ok(stored.to_vec());
    }
    let all = FetchSourceContext { exclude_vectors: Some(false), ..FetchSourceContext::of(true, Vec::new(), Vec::new()) };
    Ok(VectorSource::new(mapping, Some(&all)).load(stored, vectors)?.into_bytes())
}

/// The map of the nested object a patch applies to: from the root, each
/// nested object's maps (extractNestedSources at the path relative to the
/// enclosing nested object), the one at the patch's offset.
fn nested_target<'a>(root: &'a mut Value, nested: &[(String, usize)]) -> Result<&'a mut Value, EsException> {
    let mut current = root;
    let mut root_path = "";
    for (path, offset) in nested {
        let relative = if root_path.is_empty() { path.as_str() } else { &path[root_path.len() + 1..] };
        let elements: Vec<&str> = relative.split('.').collect();
        let maps = nested_source_steps(&elements, 0, current, &mut Vec::new()).unwrap_or_default();
        let Some(steps) = maps.into_iter().nth(*offset) else {
            return Err(EsException::internal(format!(
                "no nested object [{offset}] at [{path}] of the _source to put a vector back into"
            )));
        };
        current = follow(current, steps);
        root_path = path;
    }
    Ok(current)
}

/// extractNestedSources over XContentMapValues.extractValue: the maps the
/// path holds (as steps from `current`), arrays of them flattened; None
/// when the path holds nothing.
fn nested_source_steps(elements: &[&str], index: usize, current: &Value, steps: &mut Vec<Step>) -> Option<Vec<Vec<Step>>> {
    if index == elements.len() {
        let mut out = Vec::new();
        flatten_maps(current, steps, &mut out);
        return Some(out);
    }
    match current {
        Value::Map(map) => {
            let mut i = index;
            let mut key = elements[i].to_string();
            loop {
                if let Some((_, value)) = map.entries.iter().find(|(k, _)| *k == key) {
                    steps.push(Step::Key(key.clone()));
                    let found = nested_source_steps(elements, i + 1, value, steps);
                    steps.pop();
                    if found.is_some() {
                        return found;
                    }
                }
                i += 1;
                if i == elements.len() {
                    return None;
                }
                key.push('.');
                key.push_str(elements[i]);
            }
        }
        Value::List(items) => {
            let mut out = Vec::new();
            for (n, item) in items.iter().enumerate() {
                steps.push(Step::Index(n));
                if let Some(found) = nested_source_steps(elements, index, item, steps) {
                    out.extend(found);
                }
                steps.pop();
            }
            Some(out)
        }
        _ => None,
    }
}

/// extractObjects: the maps of a value, lists walked down.
fn flatten_maps(value: &Value, steps: &mut Vec<Step>, out: &mut Vec<Vec<Step>>) {
    match value {
        Value::Map(_) => out.push(steps.clone()),
        Value::List(items) => {
            for (n, item) in items.iter().enumerate() {
                steps.push(Step::Index(n));
                flatten_maps(item, steps, out);
                steps.pop();
            }
        }
        _ => {}
    }
}

/// The value the steps lead to.
fn follow(mut target: &mut Value, steps: Vec<Step>) -> &mut Value {
    for step in steps {
        target = match (step, target) {
            (Step::Key(k), Value::Map(m)) => &mut m.entries.iter_mut().find(|(key, _)| *key == k).expect("found by extract").1,
            (Step::Index(i), Value::List(items)) => &mut items[i],
            _ => unreachable!("steps follow the structure they were found in"),
        };
    }
    target
}

/// A step from a map or list to one of its values.
#[derive(Clone, Debug)]
enum Step {
    Key(String),
    Index(usize),
}

/// XContentMapValues.insertValue(path, map, value, failOnMultiMap: false):
/// the value put into the first map extractSuffixMaps finds for the path,
/// under the rest of the path (an existing key keeps its place in the
/// map, a new one comes last).
fn insert_value(path: &str, root: &mut Value, value: Value) -> Result<(), EsException> {
    // String.split("\\."): trailing empty strings dropped
    let mut elements: Vec<&str> = path.split('.').collect();
    while elements.last().is_some_and(|e| e.is_empty()) {
        elements.pop();
    }
    if elements.is_empty() {
        return Ok(());
    }
    let mut found = Vec::new();
    extract_suffix_maps(&elements, 0, root, &mut Vec::new(), &mut found)?;
    let Some((steps, suffix)) = found.into_iter().next() else {
        return Err(EsException::internal("extractSuffixMaps returned an empty suffix map list"));
    };
    let target = follow(root, steps);
    let Value::Map(map) = target else { unreachable!("suffix maps are maps") };
    put(map, suffix, value);
    Ok(())
}

/// Map.put
fn put(map: &mut JMap, key: String, value: Value) {
    match map.entries.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = value,
        None => map.entries.push((key, value)),
    }
}

/// XContentMapValues.extractSuffixMaps: the maps (as steps from the root)
/// and keys under which the path from `index` on can go, in the order the
/// lists and maps are walked. A value met on the way that is neither a map
/// nor a list cannot be traversed (Elasticsearch fails with an
/// IllegalArgumentException, or a NullPointerException for a null):
/// refused here.
fn extract_suffix_maps(
    elements: &[&str],
    index: usize,
    current: &Value,
    steps: &mut Vec<Step>,
    out: &mut Vec<(Vec<Step>, String)>,
) -> Result<(), EsException> {
    match current {
        Value::List(items) => {
            for (i, item) in items.iter().enumerate() {
                steps.push(Step::Index(i));
                extract_suffix_maps(elements, index, item, steps, out)?;
                steps.pop();
            }
            Ok(())
        }
        Value::Map(map) => {
            let before = out.len();
            let mut i = index;
            let mut key = elements[i].to_string();
            while i < elements.len() {
                if let Some((_, value)) = map.entries.iter().find(|(k, _)| *k == key) {
                    if i + 1 == elements.len() {
                        out.push((steps.clone(), key.clone()));
                    } else {
                        steps.push(Step::Key(key.clone()));
                        extract_suffix_maps(elements, i + 1, value, steps, out)?;
                        steps.pop();
                    }
                }
                i += 1;
                if i < elements.len() {
                    key.push('.');
                    key.push_str(elements[i]);
                }
            }
            if out.len() == before {
                out.push((steps.clone(), key));
            }
            Ok(())
        }
        _ => Err(EsException::not_supported(format!(
            "putting a vector back at path [{}] of a _source where [{}] holds a value that is not an object is not supported yet",
            elements.join("."),
            elements[..index].join(".")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inserted(source: &str, path: &str) -> String {
        let mut root = from_node(&parse(source.as_bytes()).unwrap(), false);
        insert_value(path, &mut root, Value::Raw("[1]".into())).unwrap();
        let Value::Map(m) = root else { panic!() };
        let mut out = String::new();
        write_map(&m, &mut out);
        out
    }

    #[test]
    fn inserts_like_xcontent_map_values() {
        assert_eq!(inserted(r#"{"k":"a"}"#, "v"), r#"{"k":"a","v":[1]}"#);
        assert_eq!(inserted(r#"{"o":{"q":1},"k":2}"#, "o.w"), r#"{"o":{"q":1,"w":[1]},"k":2}"#);
        assert_eq!(inserted(r#"{"k":1}"#, "o.w"), r#"{"k":1,"o.w":[1]}"#);
        assert_eq!(inserted(r#"{"o":{}}"#, "o.p.w"), r#"{"o":{"p.w":[1]}}"#);
        // the first of several places: the first array element
        assert_eq!(inserted(r#"{"o":[{"a":1},{"b":2}]}"#, "o.w"), r#"{"o":[{"a":1,"w":[1]},{"b":2}]}"#);
        // a dotted key that names the full path keeps its place
        assert_eq!(inserted(r#"{"o.w":null,"k":1}"#, "o.w"), r#"{"o.w":[1],"k":1}"#);
    }
}
