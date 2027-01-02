// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (the subfields' types; SearchAsYouTypeFieldType)
//   (from the repository root) modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (familyTypeName, isSearchable, isAggregatable)
//   action/fieldcaps/FieldCapabilitiesFetcher.java (isUnderSubobjectsFalseMapper, isPassthrough,
//     the pass-through aliases)
//   rest/action/RestFieldCapabilitiesAction.java (prepareRequest, PARSER)
//   action/fieldcaps/FieldCapabilitiesRequest.java (DEFAULT_INDICES_OPTIONS, validate)
//   action/fieldcaps/TransportFieldCapabilitiesAction.java (doExecuteForked, checkIndexBlocks,
//     mergeIndexResponses, merge, innerMerge, collectFields, collectFieldsIncludingUnmapped,
//     capabilities, getUnmappedFields, NodeTransportHandler)
//   action/fieldcaps/RequestDispatcher.java (IndexSelector, nextTarget)
//   action/fieldcaps/FieldCapabilitiesFetcher.java (fetch, doFetch, retrieveFieldCaps,
//     checkIncludeParents, checkIncludeDimensions, buildFilter, canMatchShard, alwaysMatches)
//   action/fieldcaps/FieldCapabilities.java (toXContent, Builder.add, Builder.build)
//   action/fieldcaps/FieldCapabilitiesResponse.java (toXContentChunked)
//   index/mapper/{MappedFieldType,KeywordFieldMapper,NumberFieldMapper,DateFieldMapper,
//     BooleanFieldMapper,IpFieldMapper,GeoPointFieldMapper,TextFieldMapper,BinaryFieldMapper,
//     IndexType,MappingLookup,ConstantFieldType,RoutingFieldMapper}.java and vectors/DenseVectorFieldMapper.java
//     (isSearchable, isAggregatable, fieldHasValue, isPassthrough, isMultiField)
//   index/mapper/{AbstractScriptFieldType,LookupRuntimeFieldType,FieldTypeLookup}.java (the runtime
//     field types: isSearchable, isAggregatable, fieldHasValue; shadowing the mapped fields)
//   index/mapper/*FieldMapper.java of the metadata fields (their field types' flags)
//   index/shard/IndexShard.java, index/engine/Engine.java (getFieldInfos, shardFieldInfos)
//   common/util/Maps.java (newHashMapWithExpectedSize, capacity), common/regex/Regex.java
//     (simpleMatcher)
//
// GET|POST [/{index}]/_field_caps: for each field the requested names or
// patterns reach in the target indices, its type and whether it is a
// metadata field, searchable and aggregatable there, merged across the
// indices: one entry per type, and with the indices that disagree listed.
//
// Each index answers from its mapping (one shard is enough, unless
// include_empty_fields=false asks which fields hold values: then every
// shard's field infos count). An index filter is parsed up front and only
// rewritten against each shard (can_match.rs): an index none of whose
// shards can match leaves the response. The objects above a reported field
// are reported as `object` or `nested`.
//
// Elasticsearch fills its per-index map from the mapping's field types in
// the iteration order of an immutable map (Map.copyOf), which a salt drawn
// at each JVM start decides; the merged response is a java.util.HashMap
// filled from those maps. Here the per-index maps are filled in name
// order, so fields that share a bucket in every table come in an order
// Elasticsearch may also give, but not always (DIVERGENCES D-0035).
//
// The metadata fields are the server's built-in ones (DIVERGENCES D-0030).
// The request's runtime fields (runtime_mappings) shadow the mapping's as
// SearchExecutionContext takes them. The static read-only indices this node
// opens from a data path are not supported yet: explicit error.
//
// JVM artifacts: the per-node mapping-hash dedup and FieldCapsCache only
// share computed maps between indices of equal mappings; they change no
// byte of the response, and every index is computed here.

use std::collections::{BTreeMap, BTreeSet};

use core_codec_lucene::java_hash::JavaHashSet;
use es_data::glob::{is_match_all_pattern, simple_match_any};
use es_data::json::{parse_prefix, Node as JNode};
use es_data::mapping::{FieldMapping, LeafKind, Mapper, Mapping, ObjectMapping};
use es_index::blocks::{index_blocked_exception, BlockLevel};
use es_index::errors::EsException;
use serde_json::Value;

use crate::action::{dsl_exception, Node, Resolved};
use crate::admin::body_parse_error;
use crate::aliases::{expect_start_object, string_array, unknown_field, xcp, Cursor, Kind};
use crate::can_match::{self, Constants, Context, IndexContext, SourceQuery};
use crate::dsl;
use crate::http::Response;
use crate::indices_options::{split_string_by_comma, IndicesOptions};
use crate::json::string;
use crate::resolver::{concrete_index_names, Project};
use crate::rest::RestRequest;
use crate::search_params::content_or_source_param;

const PARSER: &str = "field_caps_request";
const PARSER_FIELDS: [&str; 4] = ["index_filter", "runtime_mappings", "fields", "project_routing"];

/// FieldCapabilitiesRequest as the REST layer fills it.
struct Request {
    indices: Vec<String>,
    options: IndicesOptions,
    fields: Vec<String>,
    filters: Vec<String>,
    types: Vec<String>,
    include_unmapped: bool,
    include_empty_fields: bool,
    index_filter: Option<Value>,
    /// the request's runtime fields (a non-empty object)
    runtime_mappings: Option<serde_json::Map<String, Value>>,
    project_routing: Option<String>,
}

/// RestFieldCapabilitiesAction.prepareRequest, then the transport action.
pub fn field_caps(node: &Node, req: &RestRequest) -> Result<Response, EsException> {
    let mut r = Request {
        indices: split_string_by_comma(&req.param("index").unwrap_or_default()),
        options: IndicesOptions::from_request(req, IndicesOptions::STRICT_EXPAND_OPEN_FORBID_CLOSED)?,
        include_unmapped: req.param_as_bool("include_unmapped", false)?,
        include_empty_fields: req.param_as_bool("include_empty_fields", true)?,
        filters: req.param("filters").map(|f| split_string_by_comma(&f)).unwrap_or_default(),
        types: req.param("types").map(|t| split_string_by_comma(&t)).unwrap_or_default(),
        fields: Vec::new(),
        index_filter: None,
        runtime_mappings: None,
        project_routing: None,
    };
    // withContentOrSourceParamParserOrNull
    let body = content_or_source_param(req)?;
    if req.has_content() || req.has_param("source") {
        let (root, _) = parse_prefix(&body).map_err(body_parse_error)?;
        parse_body(&root, &mut r)?;
    }
    if req.has_param("fields") {
        if !r.fields.is_empty() {
            return Err(EsException::illegal_argument(
                "can't specify a request body and [fields] request parameter, either specify a request body or the [fields] request parameter",
            ));
        }
        r.fields = non_empty_fields(split_string_by_comma(&req.param("fields").unwrap_or_default()))?;
    }
    req.finish_prepare()?;

    // FieldCapabilitiesRequest.validate
    let mut errors = Vec::new();
    if r.fields.is_empty() {
        errors.push("no fields specified".to_string());
    }
    if r.project_routing.is_some() {
        errors.push("Unknown key for a VALUE_STRING in [project_routing]".to_string());
    }
    if !errors.is_empty() {
        return Err(EsException::validation(&errors));
    }
    execute(node, &r)
}

/// The body's ObjectParser.
fn parse_body(root: &JNode, r: &mut Request) -> Result<(), EsException> {
    let mut c = Cursor::new(root);
    expect_start_object(&mut c, PARSER)?;
    while let Some((name, name_loc)) = c.next_field_name() {
        let kind = c.next().map(|t| t.kind);
        match name.as_str() {
            // declareObject: parseTopLevelQuery / p.map()
            "index_filter" | "runtime_mappings" => {
                if kind != Some(Kind::StartObject) {
                    return Err(doesnt_support(&c, &name, kind));
                }
                let value = c.map_ordered();
                if name == "index_filter" {
                    validate_index_filter(&value).map_err(|e| failed_to_parse_field(&c, &name, e))?;
                    r.index_filter = Some(value);
                } else {
                    r.runtime_mappings = value.as_object().filter(|m| !m.is_empty()).cloned();
                }
            }
            // declareStringArray
            "fields" => {
                if !matches!(kind, Some(Kind::StartArray | Kind::String)) {
                    return Err(doesnt_support(&c, &name, kind));
                }
                r.fields = string_array(&mut c).and_then(non_empty_fields).map_err(|e| failed_to_parse_field(&c, &name, e))?;
            }
            // declareString
            "project_routing" => {
                if kind != Some(Kind::String) {
                    return Err(doesnt_support(&c, &name, kind));
                }
                r.project_routing = Some(c.text()?);
            }
            _ => return Err(xcp(name_loc, unknown_field(PARSER, &name, &PARSER_FIELDS))),
        }
    }
    Ok(())
}

/// FieldCapabilitiesRequest.fields(String...): at least one name.
fn non_empty_fields(fields: Vec<String>) -> Result<Vec<String>, EsException> {
    if fields.is_empty() {
        return Err(EsException::illegal_argument("specified fields can't be null or empty"));
    }
    Ok(fields)
}

/// FieldParser.assertSupports
fn doesnt_support(c: &Cursor, name: &str, kind: Option<Kind>) -> EsException {
    xcp(c.loc(), format!("[{PARSER}] {name} doesn't support values of type: {}", kind.map_or("null", Kind::name)))
}

/// ObjectParser.parseValue: a field parser's failure, wrapped (an
/// unsupported feature is passed on as it is).
fn failed_to_parse_field(c: &Cursor, name: &str, e: EsException) -> EsException {
    if e.error_type == "feature_not_supported" {
        return e;
    }
    xcp(c.loc(), format!("[{PARSER}] failed to parse field [{name}]")).with_cause(e)
}

/// AbstractQueryBuilder.parseTopLevelQuery: what parsing the query rejects.
/// Field caps never builds the query, so whatever only building it would
/// reject (against a field's type, a nested path) is no error here; a query
/// this node cannot read at all is refused explicitly.
fn validate_index_filter(query: &Value) -> Result<(), EsException> {
    let mut kinds = dsl::FieldMap::new();
    kinds.parse_only = true;
    match dsl::parse_search_query(query, &dsl::FieldTypes::Mapping(&kinds)) {
        Ok(_) => Ok(()),
        Err(e) if e.kind == "unsupported_query_exception" => {
            Err(EsException::not_supported(format!("index_filter of the field capabilities API: {}", e.reason)))
        }
        Err(e) if e.to_query_cause.is_none()
            && matches!(e.kind, "parsing_exception" | "x_content_parse_exception" | "illegal_argument_exception") =>
        {
            Err(dsl_exception(e))
        }
        Err(_) => Ok(()),
    }
}

/// IndexFieldCapabilities, as far as the response reads it.
#[derive(Clone, Debug, PartialEq)]
struct FieldCap {
    ty: String,
    metadata: bool,
    searchable: bool,
    aggregatable: bool,
    dimension: bool,
    metric: Option<String>,
    passthrough: Option<bool>,
    meta: Vec<(String, String)>,
}

/// The metadata field types of the server (IndicesModule's built-in
/// metadata mappers): family type name, searchable, aggregatable. The
/// time-series ones exist only in a time_series index.
const METADATA: &[(&str, &str, bool, bool)] = &[
    ("_ignored", "_ignored", true, true),
    ("_id", "_id", true, false),
    ("_routing", "_routing", true, false),
    ("_index", "_index", true, true),
    ("_index_mode", "_index_mode", true, true),
    ("_source", "_source", false, false),
    ("_ignored_source", "_ignored_source", false, false),
    ("_nested_path", "_nested_path", true, false),
    ("_version", "_version", false, true),
    ("_seq_no", "_seq_no", true, true),
    ("_doc_count", "integer", false, false),
    ("_data_stream_timestamp", "_data_stream_timestamp", false, false),
    ("_field_names", "_field_names", true, false),
    // mapper-extras' RankFeatureMetaFieldMapper (a module: always there)
    ("_feature", "_feature", false, false),
];
const TIME_SERIES_METADATA: &[(&str, &str, bool, bool)] =
    &[("_tsid", "_tsid", false, true), ("_ts_routing_hash", "_ts_routing_hash", true, true)];

/// A field type of the index: SearchExecutionContext.getAllFields.
struct FieldType<'m> {
    name: String,
    cap: FieldCap,
    /// the mapper, for a mapped (non-metadata) field
    mapper: Option<&'m FieldMapping>,
    /// a multi-field (MappingLookup.isMultiField)
    multi: bool,
    /// it always has a value (ConstantFieldType, and a script's runtime
    /// field, whose fieldHasValue is true)
    constant: bool,
    /// an alias's field (MappedFieldType.name)
    target: Option<String>,
}

/// MappedFieldType.isSearchable / isAggregatable of a mapped field.
fn leaf_flags(f: &FieldMapping) -> (bool, bool) {
    match &f.kind {
        // TextFieldType: terms (no doc values); fielddata makes it
        // aggregatable
        LeafKind::Text { .. } => (f.index, f.echo.fielddata),
        // SearchAsYouTypeFieldType: a StringFieldType without fielddata
        LeafKind::SearchAsYouType { .. } => (f.index, false),
        // the default isSearchable: an IndexType other than NONE, which
        // doc values alone give it
        LeafKind::Binary => (f.doc_values, f.doc_values),
        LeafKind::DenseVector(_) => (f.index, false),
        // Murmur3FieldType.isSearchable: false, over its doc values
        LeafKind::Murmur3 => (false, true),
        // terms or points, or doc values
        _ => (f.index || f.doc_values, f.doc_values),
    }
}

fn field_types(mapping: &Mapping) -> Vec<FieldType<'_>> {
    fn leaf<'m>(f: &'m FieldMapping, multi: bool, time_series: bool, out: &mut Vec<FieldType<'m>>) {
        let (searchable, aggregatable) = leaf_flags(f);
        let meta = f
            .echo
            .meta
            .as_ref()
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect())
            .unwrap_or_default();
        out.push(FieldType {
            name: f.full_path.clone(),
            cap: FieldCap {
                ty: f.kind.family_type_name().to_string(),
                metadata: false,
                searchable,
                aggregatable,
                dimension: time_series && f.is_dimension(),
                metric: if time_series { f.time_series_metric.map(str::to_string) } else { None },
                // MappingLookup.isPassthrough: a PassThroughFieldSource
                // (FlattenedFieldMapper) says whether it passes through
                passthrough: match &f.kind {
                    LeafKind::Flattened(fl) => Some(fl.passthrough_priority().is_some()),
                    _ => None,
                },
                meta,
            },
            mapper: Some(f),
            multi,
            constant: false,
            target: None,
        });
        for sub in &f.multi_fields {
            leaf(sub, true, time_series, out);
        }
        // a search_as_you_type field's subfields (its mapper's iterator):
        // the shingle fields, of its type, and the prefix field, of type
        // prefix; StringFieldTypes over terms, multi-fields by their names
        if let LeafKind::SearchAsYouType { max_shingle_size, .. } = &f.kind {
            let sub = |name: String, ty: &str| FieldType {
                name,
                cap: FieldCap {
                    ty: ty.to_string(),
                    metadata: false,
                    searchable: true,
                    aggregatable: false,
                    dimension: false,
                    metric: None,
                    passthrough: None,
                    meta: Default::default(),
                },
                mapper: None,
                multi: true,
                constant: false,
                target: None,
            };
            out.push(sub(es_data::mapping::prefix_field_name(&f.full_path), "prefix"));
            for size in 2..=*max_shingle_size as usize {
                out.push(sub(es_data::mapping::shingle_field_name(&f.full_path, size), es_data::mapping::SEARCH_AS_YOU_TYPE));
            }
        }
        // a flattened field's mapped sub-fields are fields of their own
        if let LeafKind::Flattened(fl) = &f.kind {
            for sub in &fl.properties {
                leaf(sub, false, time_series, out);
            }
        }
        // so are a join field's parent id fields (its mapper's iterator)
        if let LeafKind::Join(j) = &f.kind {
            for sub in &j.parent_ids {
                leaf(sub, false, time_series, out);
            }
        }
        // and a percolator field's internal fields
        if let LeafKind::Percolator(p) = &f.kind {
            for sub in &p.fields {
                leaf(sub, false, time_series, out);
            }
        }
    }
    fn walk<'m>(o: &'m ObjectMapping, time_series: bool, out: &mut Vec<FieldType<'m>>) {
        for m in o.properties.values() {
            match m {
                Mapper::Leaf(f) => leaf(f, false, time_series, out),
                Mapper::Object(c) => walk(c, time_series, out),
                Mapper::Alias(_) => {}
            }
        }
    }
    let time_series = mapping.time_series.is_some();
    let mut out = Vec::new();
    // the installed plugins' metadata field types: mapper-size's
    // SizeFieldType, an integer with points and doc values
    let plugins: &[(&str, &str, bool, bool)] =
        if es_data::mapping::size::installed() { &[(es_data::mapping::size::NAME, "integer", true, true)] } else { &[] };
    let metadata = METADATA.iter().chain(if time_series { TIME_SERIES_METADATA } else { &[] }).chain(plugins);
    for &(name, ty, searchable, aggregatable) in metadata {
        // RoutingFieldType with doc values builds field data
        // (isAggregatable)
        let aggregatable = aggregatable || (name == "_routing" && mapping.routing_doc_values())
            // ProvidedIdFieldMapper.ColumnarIdFieldType: its binary doc
            // values build field data (the default isAggregatable)
            || (name == "_id" && mapping.columnar_id());
        out.push(FieldType {
            name: name.to_string(),
            cap: FieldCap {
                ty: ty.to_string(),
                metadata: true,
                searchable,
                aggregatable,
                dimension: false,
                metric: None,
                passthrough: None,
                meta: Vec::new(),
            },
            mapper: None,
            multi: false,
            constant: name == "_index" || name == "_index_mode",
            target: None,
        });
    }
    walk(&mapping.root, time_series, &mut out);
    // FieldTypeLookup's aliases (field aliases, pass-through aliases):
    // their fields' types under the alias, which is no metadata field (not
    // flagged either: isPassthrough looks the alias up by name)
    for (alias, target) in mapping.field_type_alias_paths() {
        if let Some(ft) = out.iter().find(|ft| ft.name == target) {
            let cap = FieldCap { passthrough: None, metadata: false, ..ft.cap.clone() };
            let (mapper, constant) = (ft.mapper, ft.constant);
            out.push(FieldType { name: alias, cap, mapper, multi: false, constant, target: Some(target) });
        }
    }
    // FieldTypeLookup: the runtime field types, which shadow the mapped
    // fields of their names (AbstractScriptFieldType: searchable,
    // aggregatable, and taken to have a value without running the script;
    // LookupRuntimeFieldType: neither, nor indexed)
    for field in mapping.runtime.values() {
        let meta_of = |f: &es_data::mapping::runtime::RuntimeField| {
            f.meta
                .as_ref()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect())
                .unwrap_or_default()
        };
        let leaves: Vec<&es_data::mapping::runtime::RuntimeField> =
            if field.children.is_empty() { vec![field] } else { field.children.iter().collect() };
        for ((name, ty), leaf) in field.field_types().into_iter().zip(leaves) {
            let scripted = ty != es_data::mapping::runtime::RuntimeType::Lookup;
            out.retain(|ft| ft.name != name);
            out.push(FieldType {
                name,
                cap: FieldCap {
                    ty: ty.name().to_string(),
                    metadata: false,
                    searchable: scripted,
                    aggregatable: scripted,
                    dimension: false,
                    metric: None,
                    passthrough: None,
                    meta: meta_of(leaf),
                },
                mapper: None,
                multi: false,
                constant: scripted,
                target: None,
            });
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// FieldCapabilitiesFetcher.buildFilter: the type and filter options as
/// one predicate. Fails as Elasticsearch does for each index it runs on.
struct TypeFilter {
    types: Option<BTreeSet<String>>,
    only_metadata: bool,
    no_metadata: bool,
    no_nested: bool,
    no_multifield: bool,
}

fn build_filter(filters: &[String], types: &[String]) -> Result<TypeFilter, EsException> {
    let mut f = TypeFilter { types: None, only_metadata: false, no_metadata: false, no_nested: false, no_multifield: false };
    if !types.is_empty() {
        // Set.of
        let mut set = BTreeSet::new();
        for t in types {
            if !set.insert(t.clone()) {
                return Err(EsException::illegal_argument(format!("duplicate element: {t}")));
            }
        }
        f.types = Some(set);
    }
    for filter in filters {
        match filter.as_str() {
            "parent" | "-parent" | "+dimension" => {}
            // the predicates are ANDed: both together pass nothing
            "+metadata" => f.only_metadata = true,
            "-metadata" => f.no_metadata = true,
            "-nested" => f.no_nested = true,
            "-multifield" => f.no_multifield = true,
            other => return Err(EsException::illegal_argument(format!("Unknown field caps filter [{other}]"))),
        }
    }
    Ok(f)
}

impl TypeFilter {
    fn test(&self, ft: &FieldType, mapping: &Mapping) -> bool {
        if let Some(types) = &self.types {
            if !types.contains(&ft.cap.ty) {
                return false;
            }
        }
        if (self.only_metadata && !ft.cap.metadata) || (self.no_metadata && ft.cap.metadata) {
            return false;
        }
        if self.no_nested && mapping.nested_parent(&ft.name).is_some() {
            return false;
        }
        if self.no_multifield && ft.multi {
            return false;
        }
        true
    }
}

/// The options of a request that decide each index's map.
struct Options<'r> {
    fields: &'r [String],
    filters: &'r [String],
    filter: &'r TypeFilter,
    include_empty_fields: bool,
}

/// FieldCapabilitiesFetcher.isUnderSubobjectsFalseMapper: the nearest
/// object mapper above `path` (the root is none) has subobjects false, so
/// the dots in the name below it are part of a field's name.
fn under_subobjects_false(mapping: &Mapping, path: &str) -> bool {
    let mut ancestor = path;
    while let Some(dot) = ancestor.rfind('.') {
        ancestor = &ancestor[..dot];
        if let Some(o) = mapping.object(ancestor) {
            return o.subobjects_disabled();
        }
    }
    false
}

/// FieldCapabilitiesFetcher.retrieveFieldCaps over one index: the fields
/// in the order of its java.util.HashMap. `has_value` says whether the
/// shards' field infos hold a field (include_empty_fields=false).
fn retrieve_field_caps(mapping: &Mapping, o: &Options, has_value: &dyn Fn(&str) -> bool) -> Vec<(String, FieldCap)> {
    let include_parents = !o.filters.iter().any(|f| f == "-parent");
    let include_dimensions = o.filters.iter().any(|f| f == "+dimension");
    let all = field_types(mapping);
    let names: BTreeSet<&str> = all.iter().map(|f| f.name.as_str()).collect();
    let match_all = o.fields.iter().any(|f| is_match_all_pattern(f));
    let mut order = JavaHashSet::new();
    let mut map: BTreeMap<String, FieldCap> = BTreeMap::new();
    // SearchExecutionContext.getAllFields: the entries of FieldTypeLookup's
    // HashMap of every field type (filled here in name order)
    let mut lookup = JavaHashSet::new();
    all.iter().for_each(|f| lookup.insert(&f.name));
    let by_name: BTreeMap<&str, &FieldType> = all.iter().map(|f| (f.name.as_str(), f)).collect();
    for ft in lookup.iter().map(|n| by_name[n]) {
        if !(match_all || simple_match_any(o.fields, &ft.name)) && !(include_dimensions && ft.mapper.is_some_and(|m| m.is_dimension())) {
            continue;
        }
        // MappedFieldType.name: an alias's field
        let ft_name = ft.target.as_deref().unwrap_or_else(|| ft.mapper.map_or(ft.name.as_str(), |m| m.full_path.as_str()));
        let has = o.include_empty_fields || ft.constant || has_value(ft_name);
        if !(has && o.filter.test(ft, mapping)) {
            continue;
        }
        order.insert(&ft.name);
        map.insert(ft.name.clone(), ft.cap.clone());
        if !include_parents {
            continue;
        }
        let mut parent = ft_name;
        while let Some(dot) = parent.rfind('.') {
            parent = &parent[..dot];
            if map.contains_key(parent) {
                break;
            }
            // getFieldType: a key below a flattened field has the keyed
            // field type, so it is no object
            if !names.contains(parent) && mapping.flattened_child(parent).is_none() && !under_subobjects_false(mapping, parent) {
                let nested = mapping.nested_object(parent).is_some();
                order.insert(parent);
                map.insert(
                    parent.to_string(),
                    FieldCap {
                        ty: if nested { "nested" } else { "object" }.to_string(),
                        metadata: false,
                        searchable: false,
                        aggregatable: false,
                        dimension: false,
                        metric: None,
                        // MappingLookup.isPassthrough: a pass-through
                        // object's (in a strictly columnar index, a prefix
                        // with a pass-through priority), false for any
                        // other object (mapped or not), not applicable to a
                        // nested one
                        passthrough: if nested {
                            None
                        } else {
                            Some(
                                mapping.object(parent).is_some_and(|p| p.passthrough.is_some())
                                    || mapping.prefix_properties.get(parent).is_some_and(|pp| pp.passthrough.is_some()),
                            )
                        },
                        meta: Vec::new(),
                    },
                );
            }
        }
    }
    order.iter().map(|name| (name.to_string(), map.remove(name).expect("inserted"))).collect()
}

/// One index's answer (FieldCapabilitiesIndexResponse that can match).
struct IndexResponse {
    name: String,
    fields: Vec<(String, FieldCap)>,
}

fn execute(node: &Node, r: &Request) -> Result<Response, EsException> {
    let project = Project::from_node(node)?;
    let names = concrete_index_names(&project, r.options, true, &r.indices)?;
    if names.is_empty() {
        return Ok(Response::json(200, r#"{"indices":[],"fields":{}}"#.to_string()));
    }
    // checkIndexBlocks
    for name in &names {
        if let Some(meta) = project.indices.get(name) {
            if let Some(e) = index_blocked_exception(BlockLevel::Read, name, &meta.blocks()) {
                return Err(e);
            }
        }
    }
    // the filter options fail on every index that can match
    let filter = build_filter(&r.filters, &r.types);
    let mut responses: Vec<IndexResponse> = Vec::new();
    let mut failure: Option<EsException> = None;
    for name in &names {
        let svc = match node.resolve(name) {
            Some(Resolved::Managed(svc)) => svc,
            _ => {
                return Err(EsException::not_supported(format!(
                    "field capabilities of read-only index [{name}] are not supported yet"
                )))
            }
        };
        let mut mapping = svc.mapping();
        // newSearchExecutionContext with the request's runtime fields,
        // which shadow the mapping's of the same names
        if let Some(runtime) = &r.runtime_mappings {
            let fields = crate::runtime_fields::parse_request(&mapping, runtime)?;
            let mut with_runtime = (*mapping).clone();
            with_runtime.runtime.extend(fields);
            mapping = std::sync::Arc::new(with_runtime);
        }
        let has_mappings = svc.mapping_source().is_some();
        // the shards to ask: all of them (an index filter tries each, the
        // node answers from the first that can match unless it reads field
        // infos)
        let mut matched = false;
        let mut field_infos: BTreeSet<String> = BTreeSet::new();
        let filtering = r.index_filter.as_ref().is_some_and(|q| !is_match_all(q));
        let mut kinds =
            svc.mapping_source().as_ref().map(|m| dsl::kinds_from_mapping_with(m, &mapping.analysis)).unwrap_or_default();
        dsl::index_flags_from(&mut kinds, &mapping);
        let types = dsl::FieldTypes::Mapping(&kinds);
        for shard in 0..svc.number_of_shards() {
            let needs_reader = filtering || !r.include_empty_fields;
            let reader = if needs_reader {
                let mut guard = svc.shard(shard)?;
                if filtering {
                    guard.mark_searcher_accessed();
                }
                let reader = guard.engine.open_reader(es_index::engine::Scope::External).map_err(|e| EsException::internal(e.to_string()))?;
                Some(reader)
            } else {
                None
            };
            if let (Some(q), Some(reader)) = (r.index_filter.as_ref().filter(|_| filtering), reader.as_ref()) {
                let constants = Constants { index: name, mode: can_match::index_mode_name(svc.setting_text("index.mode")), project: &project };
                let index = IndexContext { types: &types, mapping: &mapping, has_mappings, constants: Some(constants) };
                // canMatchShard: a failed rewrite can match
                if !can_match::query_still_matches(&SourceQuery::Dsl(q), None, &Context::Search(&index, reader)).unwrap_or(true) {
                    continue;
                }
            }
            matched = true;
            if r.include_empty_fields {
                break;
            }
            if let Some(reader) = reader {
                for leaf in &reader.leaves {
                    field_infos.extend(leaf.seg.fields.iter().map(|f| f.name.clone()));
                }
            }
        }
        if !matched {
            continue;
        }
        let filter = match &filter {
            Ok(f) => f,
            Err(e) => {
                failure.get_or_insert_with(|| e.clone());
                continue;
            }
        };
        let options = Options { fields: &r.fields, filters: &r.filters, filter, include_empty_fields: r.include_empty_fields };
        // an index without a mapping has no field types at all
        let fields = if has_mappings { retrieve_field_caps(&mapping, &options, &|f| field_infos.contains(f)) } else { Vec::new() };
        responses.push(IndexResponse { name: name.clone(), fields });
    }
    // mergeIndexResponses: with no index answering, the first failure
    if responses.is_empty() {
        if let Some(e) = failure {
            return Err(e);
        }
        return Ok(Response::json(200, r#"{"indices":[],"fields":{}}"#.to_string()));
    }
    debug_assert!(failure.is_none(), "an option fails on every index that can match");
    Ok(Response::json(200, merge(responses, r.include_unmapped)))
}

/// MatchAllQueryBuilder: alwaysMatches without a searcher.
fn is_match_all(q: &Value) -> bool {
    q.as_object().is_some_and(|o| o.len() == 1 && o.contains_key("match_all"))
}

/// FieldCapabilities.Builder: one field's type across the indices that
/// map it so.
struct Builder {
    metadata: bool,
    /// per index added: (index, searchable, aggregatable, dimension,
    /// metric, passthrough)
    indices: Vec<(String, bool, bool, bool, Option<String>, Option<bool>)>,
    metric: Option<String>,
    metric_conflict: bool,
    meta: BTreeMap<String, BTreeSet<String>>,
}

impl Builder {
    fn add(&mut self, index: &str, cap: &FieldCap) {
        self.metadata |= cap.metadata;
        if self.indices.is_empty() {
            self.metric = cap.metric.clone();
        } else if self.metric != cap.metric {
            self.metric_conflict = true;
            self.metric = None;
        }
        self.indices.push((index.to_string(), cap.searchable, cap.aggregatable, cap.dimension, cap.metric.clone(), cap.passthrough));
        for (k, v) in &cap.meta {
            self.meta.entry(k.clone()).or_default().insert(v.clone());
        }
    }

    /// Builder.build, rendered (FieldCapabilities.toXContent).
    fn render(&self, ty: &str, with_indices: bool) -> String {
        let total = self.indices.len();
        let list = |pred: &dyn Fn(&(String, bool, bool, bool, Option<String>, Option<bool>)) -> bool| -> String {
            let names: Vec<String> = self.indices.iter().filter(|i| pred(i)).map(|i| string(&i.0)).collect();
            format!("[{}]", names.join(","))
        };
        let searchable = self.indices.iter().filter(|i| i.1).count();
        let aggregatable = self.indices.iter().filter(|i| i.2).count();
        let dimension = self.indices.iter().filter(|i| i.3).count();
        let has_passthrough = self.indices.iter().any(|i| i.5.is_some());
        let passthrough = self.indices.iter().filter(|i| i.5 == Some(true)).count();
        let mut out = format!(
            r#"{{"type":{},"metadata_field":{},"searchable":{},"aggregatable":{},"inference":false"#,
            string(ty),
            self.metadata,
            searchable == total,
            aggregatable == total
        );
        if dimension == total {
            out.push_str(r#","time_series_dimension":true"#);
        }
        if let Some(m) = &self.metric {
            out.push_str(&format!(r#","time_series_metric":{}"#, string(m)));
        }
        if has_passthrough {
            out.push_str(&format!(r#","passthrough":{}"#, passthrough == total));
        }
        if with_indices {
            out.push_str(&format!(r#","indices":{}"#, list(&|_| true)));
        }
        if searchable != total && searchable > 0 {
            out.push_str(&format!(r#","non_searchable_indices":{}"#, list(&|i| !i.1)));
        }
        if aggregatable != total && aggregatable > 0 {
            out.push_str(&format!(r#","non_aggregatable_indices":{}"#, list(&|i| !i.2)));
        }
        if dimension != total && dimension > 0 {
            out.push_str(&format!(r#","non_dimension_indices":{}"#, list(&|i| !i.3)));
        }
        if self.metric_conflict {
            out.push_str(&format!(r#","metric_conflicts_indices":{}"#, list(&|_| true)));
        }
        if has_passthrough && passthrough != total && passthrough > 0 {
            out.push_str(&format!(r#","non_passthrough_indices":{}"#, list(&|i| i.5 != Some(true))));
        }
        if !self.meta.is_empty() {
            let mut keys: Vec<&String> = self.meta.keys().collect();
            keys.sort_by(|a, b| java_cmp(a, b));
            let entries: Vec<String> = keys
                .iter()
                .map(|k| {
                    let mut values: Vec<&String> = self.meta[*k].iter().collect();
                    values.sort_by(|a, b| java_cmp(a, b));
                    let values: Vec<String> = values.iter().map(|v| string(v)).collect();
                    format!("{}:[{}]", string(k), values.join(","))
                })
                .collect();
            out.push_str(&format!(r#","meta":{{{}}}"#, entries.join(",")));
        }
        out.push('}');
        out
    }
}

/// String.compareTo: UTF-16 code unit order.
fn java_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// Maps.capacity: the initial capacity newHashMapWithExpectedSize asks for.
fn expected_size_capacity(n: usize) -> usize {
    if n < 2 {
        n + 1
    } else {
        (n as f64 / 0.75 + 1.0) as usize
    }
}

/// TransportFieldCapabilitiesAction.merge and FieldCapabilitiesResponse
/// .toXContentChunked.
fn merge(mut responses: Vec<IndexResponse>, include_unmapped: bool) -> String {
    responses.sort_by(|a, b| java_cmp(&a.name, &b.name));
    let indices: Vec<&str> = responses.iter().map(|r| r.name.as_str()).collect();
    // innerMerge: computeIfAbsent on the field, then on its type
    let mut field_order = JavaHashSet::new();
    let mut by_field: BTreeMap<String, (JavaHashSet, BTreeMap<String, Builder>)> = BTreeMap::new();
    for response in &responses {
        for (field, cap) in &response.fields {
            field_order.compute_if_absent(field);
            let (type_order, builders) = by_field.entry(field.clone()).or_insert_with(|| (JavaHashSet::new(), BTreeMap::new()));
            type_order.compute_if_absent(&cap.ty);
            builders
                .entry(cap.ty.clone())
                .or_insert_with(|| Builder { metadata: false, indices: Vec::new(), metric: None, metric_conflict: false, meta: BTreeMap::new() })
                .add(&response.name, cap);
        }
    }
    // the fields map: newMapWithExpectedSize, filled in the builders' order
    let mut fields = JavaHashSet::with_capacity(expected_size_capacity(by_field.len()));
    for f in field_order.iter() {
        fields.insert(f);
    }
    let entries: Vec<String> = fields
        .iter()
        .map(|field| {
            let (type_order, builders) = &by_field[field];
            // collectFieldsIncludingUnmapped: the indices that do not map it
            let unmapped: Vec<&str> = if include_unmapped {
                let mapped: BTreeSet<&str> = builders.values().flat_map(|b| b.indices.iter().map(|i| i.0.as_str())).collect();
                indices.iter().copied().filter(|i| !mapped.contains(i)).collect()
            } else {
                Vec::new()
            };
            let res_size = builders.len() + usize::from(!unmapped.is_empty());
            let multi_types = res_size > 1;
            let mut res = JavaHashSet::with_capacity(expected_size_capacity(res_size));
            for t in type_order.iter() {
                res.insert(t);
            }
            let mut rendered: BTreeMap<String, String> =
                builders.iter().map(|(t, b)| (t.clone(), b.render(t, multi_types))).collect();
            if !unmapped.is_empty() {
                res.insert("unmapped");
                let mut u = r#"{"type":"unmapped","metadata_field":false,"searchable":false,"aggregatable":false,"inference":false"#.to_string();
                if multi_types {
                    let list: Vec<String> = unmapped.iter().map(|i| string(i)).collect();
                    u.push_str(&format!(r#","indices":[{}]"#, list.join(",")));
                }
                u.push('}');
                rendered.insert("unmapped".to_string(), u);
            }
            let types: Vec<String> = res.iter().map(|t| format!("{}:{}", string(t), rendered[t])).collect();
            format!("{}:{{{}}}", string(field), types.join(","))
        })
        .collect();
    let list: Vec<String> = indices.iter().map(|i| string(i)).collect();
    format!(r#"{{"indices":[{}],"fields":{{{}}}}}"#, list.join(","), entries.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(ty: &str, searchable: bool, aggregatable: bool) -> FieldCap {
        FieldCap {
            ty: ty.into(),
            metadata: false,
            searchable,
            aggregatable,
            dimension: false,
            metric: None,
            passthrough: None,
            meta: Vec::new(),
        }
    }

    #[test]
    fn merges_types_and_lists_disagreeing_indices() {
        let responses = vec![
            IndexResponse { name: "b".into(), fields: vec![("f".into(), cap("keyword", true, false))] },
            IndexResponse { name: "a".into(), fields: vec![("f".into(), cap("keyword", true, true))] },
            IndexResponse { name: "c".into(), fields: vec![("f".into(), cap("long", true, true))] },
        ];
        assert_eq!(
            merge(responses, false),
            r#"{"indices":["a","b","c"],"fields":{"f":{"keyword":{"type":"keyword","metadata_field":false,"searchable":true,"aggregatable":false,"inference":false,"indices":["a","b"],"non_aggregatable_indices":["b"]},"long":{"type":"long","metadata_field":false,"searchable":true,"aggregatable":true,"inference":false,"indices":["c"]}}}}"#
        );
    }

    #[test]
    fn unmapped_indices_are_listed_beside_the_types() {
        let responses = vec![
            IndexResponse { name: "a".into(), fields: vec![("f".into(), cap("text", true, false))] },
            IndexResponse { name: "b".into(), fields: Vec::new() },
        ];
        assert_eq!(
            merge(responses, true),
            // a HashMap of the types: "unmapped" iterates before "text"
            r#"{"indices":["a","b"],"fields":{"f":{"unmapped":{"type":"unmapped","metadata_field":false,"searchable":false,"aggregatable":false,"inference":false,"indices":["b"]},"text":{"type":"text","metadata_field":false,"searchable":true,"aggregatable":false,"inference":false,"indices":["a"]}}}}"#
        );
    }

    #[test]
    fn filters_fail_as_elasticsearch_does() {
        assert_eq!(build_filter(&[], &["a".into(), "a".into()]).err().unwrap().reason, "duplicate element: a");
        assert_eq!(build_filter(&["x".into()], &[]).err().unwrap().reason, "Unknown field caps filter [x]");
        assert!(build_filter(&["parent".into(), "-parent".into(), "+dimension".into()], &[]).is_ok());
    }
}
