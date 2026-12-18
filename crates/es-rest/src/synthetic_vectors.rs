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
//     (insertValue, extractSuffixMaps)
//   server/src/main/java/org/elasticsearch/search/lookup/Source.java (withMutations, fromMap, filter)
//   server/src/main/java/org/elasticsearch/action/update/UpdateHelper.java,
//   server/src/main/java/org/elasticsearch/search/fetch/subphase/FetchSourceContext.java
//     (FETCH_ALL_SOURCE: an update reads the source with its vectors)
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
use es_data::mapping::dense_vector::DenseVector;
use es_data::mapping::{LeafKind, Mapping};
use es_data::vector_value::doc_value_json;

/// A document's vectors, by field (GetResult.vectors): the bytes, or why the
/// segment's vectors of that field cannot be read yet.
pub(crate) type DocVectors = [(String, Result<Vec<u8>, String>)];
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
            Loaded::Bytes(b) => filter.filter_bytes(b),
            Loaded::Map(m) => filter.filter_map_bytes(m),
        }
    }
}

/// The source loader of one fetch (maybeExcludeVectorFields, then
/// MappingLookup.newSourceLoader with the filter it gives).
pub(crate) struct VectorSource {
    /// the vector fields put back, in the mapping's order, with their
    /// mappings (syntheticVectorsLoader)
    patch: Vec<(String, DenseVector)>,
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
        Self::for_fetch(mapping, fetch, None).0
    }

    /// The loader of a search's fetch, given the patterns of its `fields`
    /// option, with the vector fields to exclude from the rendered _source
    /// once the fields are fetched (maybeExcludeVectorFields' late
    /// excludes).
    pub(crate) fn for_fetch(
        mapping: &Mapping,
        fetch: Option<&FetchSourceContext>,
        fields_patterns: Option<&[String]>,
    ) -> (VectorSource, Vec<String>) {
        let fields = mapping.synthetic_vector_field_list();
        let mut late: Vec<String> = Vec::new();
        if fields.is_empty() {
            return (VectorSource::none(), late);
        }
        // shouldExcludeVectorsFromSource: the request's choice, else the
        // index setting (true)
        let exclude = fetch.and_then(|f| f.exclude_vectors).unwrap_or(true);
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
            (!excludes.is_empty()).then(|| SourceFilter::new(&[], &excludes))
        } else {
            None
        };
        let patch: Vec<(String, DenseVector)> = fields
            .into_iter()
            .filter(|f| !filter.as_ref().is_some_and(|sf| sf.is_path_filtered(f, false)))
            .filter_map(|f| match mapping.lookup(&f).map(|m| &m.kind) {
                Some(LeafKind::DenseVector(dv)) => Some((f, (**dv).clone())),
                _ => None,
            })
            .collect();
        // with fields to put back, the filter (vector excludes only) is
        // dropped (removeExcludedSyntheticVectorFields): the stored source
        // as it is
        let stored = if patch.is_empty() { filter } else { None };
        (VectorSource { patch, stored }, late)
    }

    /// The vector fields whose vectors the loader reads, with their mappers.
    pub(crate) fn patch_fields(&self) -> impl Iterator<Item = (&str, &DenseVector)> {
        self.patch.iter().map(|(path, dv)| (path.as_str(), dv))
    }

    /// The loader leaves the stored source as it is.
    pub(crate) fn is_plain(&self) -> bool {
        self.patch.is_empty() && self.stored.is_none()
    }

    /// SourceLoader.Leaf.source for a document: its stored source and the
    /// vectors of its vector fields (a field whose vectors cannot be read
    /// yet fails the load when the loader puts it back).
    pub(crate) fn load(&self, stored: &[u8], vectors: &DocVectors) -> Result<Loaded, EsException> {
        if let Some(filter) = &self.stored {
            return Ok(Loaded::Bytes(filter.filter_bytes(stored)?));
        }
        let mut patches: Vec<(&str, String)> = Vec::new();
        for (path, dv) in &self.patch {
            match vectors.iter().find(|(name, _)| name == path) {
                None => {}
                Some((_, Err(reason))) => return Err(EsException::not_supported(reason.clone())),
                Some((_, Ok(bytes))) => {
                    if let Some(json) = doc_value_json(dv, bytes) {
                        patches.push((path.as_str(), json));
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
        for (path, json) in patches {
            insert_value(path, &mut root, Value::Raw(json))?;
        }
        let Value::Map(map) = root else { unreachable!("the root stays a map") };
        let mut out = String::new();
        write_map(&map, &mut out);
        Ok(Loaded::Map(out.into_bytes()))
    }
}

/// The _source a get returns (ShardGetService.innerGetFetch): None when it
/// is not fetched; else the document's source as its loader gives it,
/// through the fetch's filter.
pub(crate) fn get_source(
    mapping: &Mapping,
    stored: &[u8],
    vectors: &DocVectors,
    fetch: Option<&FetchSourceContext>,
) -> Result<Option<Vec<u8>>, EsException> {
    let loader = VectorSource::new(mapping, fetch);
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
    let mut target = root;
    for step in steps {
        target = match (step, target) {
            (Step::Key(k), Value::Map(m)) => &mut m.entries.iter_mut().find(|(key, _)| *key == k).expect("found by extract").1,
            (Step::Index(i), Value::List(items)) => &mut items[i],
            _ => unreachable!("steps follow the structure they were found in"),
        };
    }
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
