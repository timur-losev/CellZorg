// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/{Number,Keyword,Date,Boolean,Ip,GeoPoint}FieldMapper.java
//     (getParameters: where script and on_script_error are written)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (Builder parameters: serialization)
//   server/src/main/java/org/elasticsearch/index/mapper/PassThroughObjectMapper.java (toXContent); ObjectMapper.java (subobjects)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (getParameters order)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
//   server/src/main/java/org/elasticsearch/index/mapper/Mapping.java (toXContent)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldAliasMapper.java (toXContent)
//   server/src/main/java/org/elasticsearch/index/mapper/DataStreamTimestampFieldMapper.java,
//   RoutingFieldMapper.java, SourceFieldMapper.java (the metadata mappers' parameters)
//   server/src/main/java/org/elasticsearch/index/mapper/flattened/FlattenedFieldMapper.java (getParameters order,
//     doXContentBody: the mapped sub-fields)
//   server/src/main/java/org/elasticsearch/index/mapper/RootObjectMapper.java (doXContent)
//   server/src/main/java/org/elasticsearch/index/mapper/ObjectMapper.java (toXContent, serializeMappers)
//   server/src/main/java/org/elasticsearch/index/mapper/NestedObjectMapper.java (toXContent)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java
//     (doXContentBody, Parameter.toXContent / isConfigured, MultiFields, doc_values)
//   server/src/main/java/org/elasticsearch/index/mapper/KeywordFieldMapper.java (getParameters order)
//   server/src/main/java/org/elasticsearch/index/mapper/TextFieldMapper.java (getParameters order)
//   server/src/main/java/org/elasticsearch/index/mapper/TextParams.java (analyzer serializer checks)
//   server/src/main/java/org/elasticsearch/index/mapper/NumberFieldMapper.java (getParameters order)
//   server/src/main/java/org/elasticsearch/index/mapper/DateFieldMapper.java (getParameters order)
//   server/src/main/java/org/elasticsearch/index/mapper/BooleanFieldMapper.java (getParameters order)
//   server/src/main/java/org/elasticsearch/index/mapper/IpFieldMapper.java, BinaryFieldMapper.java,
//   GeoPointFieldMapper.java (getParameters order)
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesParams.java
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/DenseVectorFieldMapper.java
//     (getParameters order, serializer checks: mapping/dense_vector.rs)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (getParameters order: store
//     against its default, meta, index_options)
//   server/src/main/java/org/elasticsearch/index/mapper/MetadataFieldMapper.java (toXContent: hasNonDefaultParameters),
//   ProvidedIdFieldMapper.java, CompletionFieldMapper.java (getParameters, alwaysSerialize),
//   RangeFieldMapper.java (format and locale: neverSerialize but for date_range)
//   modules/percolator/src/main/java/org/elasticsearch/percolator/PercolatorFieldMapper.java (getParameters: meta)
//   plugins/mapper-annotated-text/src/main/java/org/elasticsearch/index/mapper/annotatedtext/AnnotatedTextFieldMapper.java,
//   plugins/mapper-murmur3/src/main/java/org/elasticsearch/index/mapper/murmur3/Murmur3FieldMapper.java (getParameters)
//
// With include_defaults (GET field mapping) every parameter is written:
// Parameter's default serializer check is includeDefaults || isConfigured.
//
// The mapping source Elasticsearch keeps in IndexMetadata (compressed) and
// returns from the mapping APIs: `{"_doc": {...}}` with every object's
// properties sorted by full path and, per field, `type` followed by the
// parameters in the mapper builder's declaration order. A parameter appears
// only when it was given and differs from its default (Parameter
// .isConfigured), except where a mapper installs its own serializer check
// (the text analyzers).

use serde_json::{Map, Value};

use crate::mapping::{Dynamic, FieldMapping, IndexOptionsParam, LeafKind, Mapper, Mapping, ObjectMapping};

/// `{"_doc": {...}}` as Mapping.toCompressedXContent serializes it.
pub fn mapping_source(m: &Mapping) -> Value {
    let mut body = Map::new();
    object_header(&m.root, &mut body, true);
    if let Some(meta) = &m.meta {
        body.insert("_meta".into(), Value::Object(meta.clone()));
    }
    // the metadata mappers in name order, each with its configured
    // parameters
    for name in ["_data_stream_timestamp", "_id", "_routing", crate::mapping::size::NAME, "_source"] {
        if let Some(v) = metadata_body(m, name, false) {
            body.insert(name.into(), v);
        }
    }
    // RootObjectMapper.doXContent: the explicit dynamic templates, each a
    // single-key object, then the explicit detection settings
    if let Some(templates) = &m.dynamic_templates {
        let list = templates
            .iter()
            .map(|t| {
                let mut one = Map::new();
                one.insert(t.name().to_string(), t.to_xcontent());
                Value::Object(one)
            })
            .collect();
        body.insert("dynamic_templates".into(), Value::Array(list));
    }
    if let Some(d) = m.date_detection {
        body.insert("date_detection".into(), d.into());
    }
    if let Some(n) = m.numeric_detection {
        body.insert("numeric_detection".into(), n.into());
    }
    // the runtime fields, sorted by name
    if !m.runtime.is_empty() {
        let fields = m.runtime.iter().map(|(name, f)| (name.clone(), f.to_xcontent())).collect();
        body.insert("runtime".into(), Value::Object(fields));
    }
    // then the prefix_properties in key order, each with the facets it
    // declares
    if !m.prefix_properties.is_empty() {
        let mut prefixes = Map::new();
        for (path, pp) in &m.prefix_properties {
            let mut facets = Map::new();
            if let Some(d) = pp.dynamic {
                facets.insert("dynamic".into(), dynamic_name(d).into());
            }
            if let Some(p) = pp.passthrough {
                facets.insert("passthrough".into(), p.into());
            }
            if let Some(e) = pp.enabled {
                facets.insert("enabled".into(), e.into());
            }
            prefixes.insert(path.clone(), Value::Object(facets));
        }
        body.insert("prefix_properties".into(), Value::Object(prefixes));
    }
    serialize_mappers(m, &m.root, &mut body);
    let mut root = Map::new();
    root.insert("_doc".into(), Value::Object(body));
    Value::Object(root)
}

/// MetadataFieldMapper.toXContent of one metadata mapper: nothing while
/// every parameter has its default value (hasNonDefaultParameters), else
/// its builder's parameters (Builder.toXContent), all of them with
/// `include_defaults`. Only these mappers take parameters here.
fn metadata_body(m: &Mapping, name: &str, d: bool) -> Option<Value> {
    let mut out = Map::new();
    match name {
        // DataStreamTimestampFieldMapper: enabled
        "_data_stream_timestamp" if m.metadata.data_stream_timestamp_enabled() => {
            out.insert("enabled".into(), Value::Bool(true));
        }
        // ProvidedIdFieldMapper: mode
        "_id" if m.id_mode() != m.default_id_mode() => {
            out.insert("mode".into(), m.id_mode().name().into());
        }
        // RoutingFieldMapper: required, doc_values
        "_routing" => {
            let required = m.routing_required();
            let required_configured = required != m.default_routing_required();
            let doc_values = m.routing_doc_values();
            let doc_values_configured = doc_values != m.default_routing_doc_values();
            if !required_configured && !doc_values_configured {
                return None;
            }
            if d || required_configured {
                out.insert("required".into(), Value::Bool(required));
            }
            if d || doc_values_configured {
                out.insert("doc_values".into(), Value::Bool(doc_values));
            }
        }
        // SizeFieldMapper (mapper-size): an explicit `enabled`
        n if n == crate::mapping::size::NAME => {
            let Some(Some(enabled)) = m.metadata.size else { return None };
            out.insert("enabled".into(), Value::Bool(enabled));
        }
        // SourceFieldMapper: an explicit `enabled` (its serializer check:
        // explicit), then the includes and excludes when there are any or
        // the defaults are asked for (`mode` is a no-op, never written);
        // the default mapper writes nothing
        "_source" => {
            let p = m.source_params()?;
            let strings = |v: &[String]| Value::Array(v.iter().map(|s| Value::String(s.clone())).collect());
            if p.enabled.is_none() && p.includes.is_empty() && p.excludes.is_empty() {
                return None;
            }
            if let Some(enabled) = p.enabled {
                out.insert("enabled".into(), Value::Bool(enabled));
            }
            if d || !p.includes.is_empty() {
                out.insert("includes".into(), strings(&p.includes));
            }
            if d || !p.excludes.is_empty() {
                out.insert("excludes".into(), strings(&p.excludes));
            }
        }
        _ => return None,
    }
    Some(Value::Object(out))
}

/// Mapper.toXContent of a metadata mapper (GET field mapping): `{}`, or
/// `{name: parameters}` (with their defaults when `include_defaults`).
pub fn metadata_xcontent(m: &Mapping, name: &str, include_defaults: bool) -> Value {
    let mut out = Map::new();
    if let Some(v) = metadata_body(m, name, include_defaults) {
        out.insert(name.to_string(), v);
    }
    Value::Object(out)
}

/// FieldMapper.toXContent of one field mapper (GET field mapping):
/// `{leaf: body}`, its parameters in the builder's order, every one of
/// them with `include_defaults` (Parameter's default serializer check:
/// includeDefaults || isConfigured), else the configured ones.
pub fn field_xcontent(m: &Mapping, f: &FieldMapping, leaf: &str, include_defaults: bool) -> Value {
    let mut body = Map::new();
    field_body(m, f, include_defaults, &mut body);
    let mut out = Map::new();
    out.insert(leaf.to_string(), Value::Object(body));
    Value::Object(out)
}

/// Compact JSON bytes of [`mapping_source`] (the uncompressed source),
/// as XContent writes them: Jackson's string escapes, and a double by
/// Double.toString (`1.0E20`, `2.147483647E9`), the bytes the index
/// metadata keeps and its mappings hash covers.
pub fn mapping_source_bytes(m: &Mapping) -> Vec<u8> {
    let mut out = String::new();
    write_json(&mapping_source(m), &mut out);
    out.into_bytes()
}

fn write_json(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(i), _, _) => out.push_str(&i.to_string()),
            (_, Some(u), _) => out.push_str(&u.to_string()),
            (_, _, Some(f)) => out.push_str(&crate::java_fmt::java_double(f)),
            _ => out.push_str(&n.to_string()),
        },
        Value::String(s) => out.push_str(&crate::json::string(s)),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Object(members) => {
            out.push('{');
            for (i, (k, item)) in members.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&crate::json::string(k));
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

/// A double as a JSON float (rendered with Double.toString); NaN and the
/// infinities, which JSON numbers cannot hold, as Jackson's strings.
fn float_value(d: f64) -> Value {
    match serde_json::Number::from_f64(d) {
        Some(n) => Value::Number(n),
        None if d.is_nan() => "NaN".into(),
        None if d > 0.0 => "Infinity".into(),
        None => "-Infinity".into(),
    }
}

fn dynamic_name(d: Dynamic) -> &'static str {
    match d {
        Dynamic::True => "true",
        Dynamic::False => "false",
        Dynamic::Strict => "strict",
        Dynamic::Runtime => "runtime",
    }
}

/// ObjectMapper.toXContent up to (excluding) the properties. The root
/// passes a custom serializer, so it never writes `"type": "object"`. A
/// nested object (NestedObjectMapper.toXContent) always writes its type,
/// then include_in_parent when given as true and include_in_root when true.
fn object_header(o: &ObjectMapping, out: &mut Map<String, Value>, is_root: bool) {
    // PassThroughObjectMapper.toXContent: its type, its own parameters,
    // dynamic and enabled
    if let Some(pt) = &o.passthrough {
        out.insert("type".into(), "passthrough".into());
        if let Some(d) = pt.dimensions {
            out.insert("time_series_dimension".into(), d.into());
        }
        if pt.priority >= 0 {
            out.insert("priority".into(), pt.priority.into());
        }
        if let Some(d) = o.dynamic {
            out.insert("dynamic".into(), dynamic_name(d).into());
        }
        if !o.enabled {
            out.insert("enabled".into(), false.into());
        }
        return;
    }
    if let Some(n) = &o.nested {
        out.insert("type".into(), "nested".into());
        if n.explicit_include_in_parent && n.include_in_parent {
            out.insert("include_in_parent".into(), true.into());
        }
        if n.include_in_root {
            out.insert("include_in_root".into(), true.into());
        }
    } else if o.properties.is_empty() && !is_root {
        out.insert("type".into(), "object".into());
    }
    if let Some(d) = o.dynamic {
        out.insert("dynamic".into(), dynamic_name(d).into());
    }
    if !o.enabled {
        out.insert("enabled".into(), false.into());
    }
    if let Some(sub) = o.subobjects {
        out.insert("subobjects".into(), sub.into());
    }
    if let Some(keep) = o.source_keep {
        out.insert("synthetic_source_keep".into(), keep.as_str().into());
    }
}

/// ObjectMapper.serializeMappers: sorted by full path (String.compareTo).
fn serialize_mappers(m: &Mapping, o: &ObjectMapping, out: &mut Map<String, Value>) {
    if o.properties.is_empty() {
        return;
    }
    let mut entries: Vec<(&String, &Mapper)> = o.properties.iter().collect();
    entries.sort_by(|a, b| full_path(a.1).encode_utf16().cmp(full_path(b.1).encode_utf16()));
    let mut props = Map::new();
    for (name, mapper) in entries {
        let mut body = Map::new();
        match mapper {
            Mapper::Object(child) => {
                object_header(child, &mut body, false);
                serialize_mappers(m, child, &mut body);
            }
            Mapper::Leaf(f) => field_body(m, f, false, &mut body),
            // FieldAliasMapper.toXContent
            Mapper::Alias(a) => {
                body.insert("type".into(), Value::String("alias".into()));
                body.insert("path".into(), Value::String(a.path.clone()));
            }
        }
        props.insert(name.clone(), Value::Object(body));
    }
    out.insert("properties".into(), Value::Object(props));
}

fn full_path(m: &Mapper) -> &str {
    match m {
        Mapper::Leaf(f) => &f.full_path,
        Mapper::Object(o) => &o.full_path,
        Mapper::Alias(a) => &a.full_path,
    }
}

fn index_options_name(io: IndexOptionsParam) -> &'static str {
    match io {
        IndexOptionsParam::Docs => "docs",
        IndexOptionsParam::Freqs => "freqs",
        IndexOptionsParam::Positions => "positions",
        IndexOptionsParam::Offsets => "offsets",
    }
}

/// FieldMapper.doXContentBody: type, the builder's parameters, multi-fields.
fn field_body(m: &Mapping, f: &FieldMapping, d: bool, out: &mut Map<String, Value>) {
    let e = &f.echo;
    let mut put = |k: &str, v: Value| {
        out.insert(k.to_string(), v);
    };
    put("type", f.kind.type_name().into());
    match &f.kind {
        // ParentJoinFieldMapper.doXContentBody: its own body, nothing else
        LeafKind::Join(j) => {
            out.clear();
            out.extend(crate::mapping::join::render(j));
            return;
        }
        // PercolatorFieldMapper: the type alone
        LeafKind::Percolator(_) => {
            out.clear();
            out.extend(crate::mapping::percolator::render());
            // Builder.getParameters: meta, which its type parser never reads
            if d {
                out.insert("meta".into(), Value::Object(Map::new()));
            }
            return;
        }
        // ParentIdFieldMapper: never rendered (an internal field of the
        // join field)
        LeafKind::ParentId { .. } => {}
        LeafKind::Keyword {
            ignore_above,
            null_value,
            norms,
            index_options,
            normalizer,
            skip_original_value,
            skip_original_value_default,
        } => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            if let Some(n) = null_value {
                put("null_value", n.clone().into());
            } else if d {
                put("null_value", Value::Null);
            }
            if d || e.eager_global_ordinals {
                put("eager_global_ordinals", e.eager_global_ordinals.into());
            }
            // Parameter.intParam: serialized when other than its default,
            // the index's ignore_above
            let default_above = m.param_defaults.ignore_above as i64;
            let above = ignore_above.map_or(default_above, |n| n as i64);
            if d || above != default_above {
                put("ignore_above", above.into());
            }
            if d || *index_options != IndexOptionsParam::Docs {
                put("index_options", index_options_name(*index_options).into());
            }
            if d || *norms {
                put("norms", (*norms).into());
            }
            if let Some(s) = &e.similarity {
                put("similarity", s.clone().into());
            } else if d {
                put("similarity", Value::Null);
            }
            if let Some(n) = normalizer {
                put("normalizer", n.clone().into());
            } else if d {
                put("normalizer", Value::Null);
            }
            if d || skip_original_value != skip_original_value_default {
                put("normalizer_skip_store_original_value", (*skip_original_value).into());
            }
            if d || e.split_queries_on_whitespace {
                put("split_queries_on_whitespace", e.split_queries_on_whitespace.into());
            }
            put_script(f, d, &mut put);
            meta(e, d, &mut put);
            time_series(f, d, true, false, &mut put);
        }
        // FieldMapper.doXContentBody: the parameters in the builder's
        // order (doc_values and max_shingle_size always), then the
        // multi-fields, copy_to and synthetic_source_keep
        LeafKind::SearchAsYouType { max_shingle_size, norms, index_options, term_vector } => {
            put_index(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            put("doc_values", false.into());
            put("max_shingle_size", (*max_shingle_size as i64).into());
            put_text_analyzers(m, e, d, &mut put);
            if let Some(s) = &e.similarity {
                put("similarity", s.clone().into());
            } else if d {
                put("similarity", Value::Null);
            }
            if d || *index_options != IndexOptionsParam::Positions {
                put("index_options", index_options_name(*index_options).into());
            }
            if d || !*norms {
                put("norms", (*norms).into());
            }
            if d || *term_vector != "no" {
                put("term_vector", (*term_vector).into());
            }
            meta(e, d, &mut put);
            if let Some(fields) = multi_fields(m, f, d) {
                put("fields", fields);
            }
            if !f.copy_to.is_empty() {
                put("copy_to", f.copy_to.clone().into());
            }
            if let Some(keep) = f.source_keep {
                put("synthetic_source_keep", keep.as_str().into());
            }
        }
        // AnnotatedTextFieldMapper: FieldMapper.doXContentBody, the
        // parameters in Builder.getParameters order (defaults: positions,
        // norms, no term vectors), then multi-fields and copy_to
        LeafKind::Text { norms, index_options, term_vector, annotated: true, .. } => {
            if d || f.store {
                put("store", f.store.into());
            }
            if d || *index_options != IndexOptionsParam::Positions {
                put("index_options", index_options_name(*index_options).into());
            }
            if d || !*norms {
                put("norms", (*norms).into());
            }
            if d || *term_vector != "no" {
                put("term_vector", (*term_vector).into());
            }
            if let Some(s) = &e.similarity {
                put("similarity", s.clone().into());
            } else if d {
                put("similarity", Value::Null);
            }
            put_text_analyzers(m, e, d, &mut put);
            // TextFieldMapper.Defaults.POSITION_INCREMENT_GAP
            if d || e.position_increment_gap.is_some() {
                put("position_increment_gap", e.position_increment_gap.map_or(100, |g| g as i64).into());
            }
            meta(e, d, &mut put);
            if let Some(fields) = multi_fields(m, f, d) {
                put("fields", fields);
            }
            if !f.copy_to.is_empty() {
                put("copy_to", f.copy_to.clone().into());
            }
            if let Some(keep) = f.source_keep {
                put("synthetic_source_keep", keep.as_str().into());
            }
        }
        // TextFieldMapper.doXContentBody writes its own order: multi-fields
        // and meta come before the text parameters
        LeafKind::Text { norms, index_options, term_vector, .. } => {
            put_index(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            // DocValuesParameter: enabled by default in a strictly columnar
            // index only; doXContentBody writes the parameter alone, never
            // its multi_value, nullability and on_failure
            if d || f.doc_values != m.mode.columnar.is_some() {
                put("doc_values", f.doc_values.into());
            }
            if let Some(fields) = multi_fields(m, f, d) {
                put("fields", fields);
            }
            if !f.copy_to.is_empty() {
                put("copy_to", f.copy_to.clone().into());
            }
            if let Some(keep) = f.source_keep {
                put("synthetic_source_keep", keep.as_str().into());
            }
            meta(e, d, &mut put);
            if d || *index_options != m.default_text_index_options(e.position_increment_gap.is_some() || e.index_phrases) {
                put("index_options", index_options_name(*index_options).into());
            }
            if d || *term_vector != "no" {
                put("term_vector", (*term_vector).into());
            }
            // Parameter.isConfigured: given, and not the mode's default
            if d || *norms != m.default_text_norms() {
                put("norms", (*norms).into());
            }
            put_text_analyzers(m, e, d, &mut put);
            if let Some(s) = &e.similarity {
                put("similarity", s.clone().into());
            } else if d {
                put("similarity", Value::Null);
            }
            if d || e.eager_global_ordinals {
                put("eager_global_ordinals", e.eager_global_ordinals.into());
            }
            // TextFieldMapper.Defaults.POSITION_INCREMENT_GAP
            if d || e.position_increment_gap.is_some() {
                put("position_increment_gap", e.position_increment_gap.map_or(100, |g| g as i64).into());
            }
            if d || e.fielddata {
                put("fielddata", e.fielddata.into());
            }
            // FielddataFrequencyFilter.toXContent, when not the default
            // (compared with Double.compare)
            let default = (0.0f64, i32::MAX as f64, 0);
            let (min, max, segs) = e.fielddata_frequency_filter.unwrap_or(default);
            if d || min.to_bits() != default.0.to_bits() || max.to_bits() != default.1.to_bits() || segs != default.2 {
                let mut filter = Map::new();
                filter.insert("min".into(), float_value(min));
                filter.insert("max".into(), float_value(max));
                filter.insert("min_segment_size".into(), segs.into());
                put("fielddata_frequency_filter", Value::Object(filter));
            }
            // PrefixConfig.toXContent; index_phrases when set
            if let Some((min, max)) = e.index_prefixes {
                let mut prefixes = Map::new();
                prefixes.insert("min_chars".into(), min.into());
                prefixes.insert("max_chars".into(), max.into());
                put("index_prefixes", Value::Object(prefixes));
            } else if d {
                put("index_prefixes", Value::Null);
            }
            if d || e.index_phrases {
                put("index_phrases", e.index_phrases.into());
            }
        }
        LeafKind::Number { coerce, ignore_malformed, null_value, index_terms, .. } => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            if d || e.explicit_ignore_malformed {
                put("ignore_malformed", (*ignore_malformed).into());
            }
            if d || e.explicit_coerce {
                put("coerce", (*coerce).into());
            }
            if let Some(n) = null_value {
                put("null_value", (*n).into());
            } else if d {
                put("null_value", Value::Null);
            }
            put_script(f, d, &mut put);
            meta(e, d, &mut put);
            time_series(f, d, true, true, &mut put);
            if d || *index_terms {
                put("index_terms", (*index_terms).into());
            }
        }
        LeafKind::FloatingPoint { ty, coerce, ignore_malformed, null_value } => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            if d || e.explicit_ignore_malformed {
                put("ignore_malformed", (*ignore_malformed).into());
            }
            if d || e.explicit_coerce {
                put("coerce", (*coerce).into());
            }
            // XContentBuilder.field of its Double or Float
            match (null_value, ty) {
                (Some(n), crate::mapping::FloatType::Double) => put("null_value", float_value(*n)),
                (Some(n), _) => put("null_value", crate::mapping::float_param_value(*n as f32)),
                (None, _) if d => put("null_value", Value::Null),
                (None, _) => {}
            }
            put_script(f, d, &mut put);
            meta(e, d, &mut put);
            time_series(f, d, true, true, &mut put);
            if d {
                put("index_terms", false.into());
            }
        }
        // ScaledFloatFieldMapper.Builder.getParameters order
        LeafKind::ScaledFloat(sf) => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            if d || e.explicit_ignore_malformed {
                put("ignore_malformed", sf.ignore_malformed.into());
            }
            meta(e, d, &mut put);
            put("scaling_factor", float_value(sf.scaling_factor));
            if d || e.explicit_coerce {
                put("coerce", sf.coerce.into());
            }
            if let Some(n) = sf.null_value {
                put("null_value", float_value(n));
            } else if d {
                put("null_value", Value::Null);
            }
            time_series(f, d, false, true, &mut put);
        }
        // TokenCountFieldMapper.Builder.getParameters order; the analyzer
        // by name (required, so always set)
        LeafKind::TokenCount(tc) => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            if let Some(a) = &e.analyzer {
                put("analyzer", a.clone().into());
            }
            if let Some(n) = tc.null_value {
                put("null_value", n.into());
            } else if d {
                put("null_value", Value::Null);
            }
            if d || !tc.enable_position_increments {
                put("enable_position_increments", tc.enable_position_increments.into());
            }
            meta(e, d, &mut put);
        }
        LeafKind::Date { resolution, ignore_malformed, format, locale, .. } => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            if d || format != resolution.default_format() {
                put("format", format.clone().into());
            }
            // Locale.toString(), when not DEFAULT_LOCALE
            if d || *locale != crate::java_time::Locale::English {
                put("locale", crate::date::locale_string(*locale).into());
            }
            if let Some(t) = &e.null_value_text {
                put("null_value", t.clone().into());
            } else if d {
                put("null_value", Value::Null);
            }
            // Parameter.boolParam: serialized when other than its default,
            // index.mapping.ignore_malformed
            if d || *ignore_malformed != m.param_defaults.ignore_malformed {
                put("ignore_malformed", (*ignore_malformed).into());
            }
            put_script(f, d, &mut put);
            meta(e, d, &mut put);
        }
        LeafKind::Ip { ignore_malformed, .. } => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            if d || *ignore_malformed != m.param_defaults.ignore_malformed {
                put("ignore_malformed", (*ignore_malformed).into());
            }
            if let Some(t) = &e.null_value_text {
                put("null_value", t.clone().into());
            } else if d {
                put("null_value", Value::Null);
            }
            put_script(f, d, &mut put);
            meta(e, d, &mut put);
            time_series(f, d, true, false, &mut put);
        }
        LeafKind::GeoPoint { ignore_malformed, ignore_z_value, null_value } => {
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            put_index(m, f, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            if d || e.explicit_ignore_malformed {
                put("ignore_malformed", (*ignore_malformed).into());
            }
            if d || e.explicit_ignore_z_value {
                put("ignore_z_value", (*ignore_z_value).into());
            }
            // GeoPoint.toXContent: an object of lat and lon
            if let Some(p) = null_value {
                put("null_value", serde_json::json!({"lat": p.lat, "lon": p.lon}));
            } else if d {
                put("null_value", Value::Null);
            }
            put_script(f, d, &mut put);
            meta(e, d, &mut put);
            time_series(f, d, true, true, &mut put);
        }
        // RangeFieldMapper.Builder: format and locale never serialized but
        // for a date_range
        LeafKind::Range { ty, coerce, format, locale, .. } => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            if d || f.store {
                put("store", f.store.into());
            }
            if d || e.explicit_coerce {
                put("coerce", (*coerce).into());
            }
            if *ty == crate::range::RangeType::Date {
                if d || format != crate::date::DEFAULT_FORMAT {
                    put("format", format.clone().into());
                }
                if d || *locale != crate::java_time::Locale::English {
                    put("locale", crate::date::locale_string(*locale).into());
                }
            }
            meta(e, d, &mut put);
        }
        // FieldMapper.Builder.toXContent: the configured parameters in
        // getParameters order
        LeafKind::MatchOnlyText => {
            meta(e, d, &mut put);
            // DocValuesParameter: enabled by default in a strictly columnar
            // index only
            if d || f.doc_values != m.mode.columnar.is_some() {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            put_index(m, f, d, &mut put);
        }
        // Murmur3FieldMapper.Builder: store, meta
        LeafKind::Murmur3 => {
            if d || f.store {
                put("store", f.store.into());
            }
            meta(e, d, &mut put);
        }
        LeafKind::Binary => {
            meta(e, d, &mut put);
            if d || f.store {
                put("store", f.store.into());
            }
            // BinaryFieldMapper.Builder: doc values by default under a
            // synthetic source mode setting and in a strictly columnar
            // index, then the DocValuesParameter sub-parameters
            let default = m.source.mode == crate::mapping::SourceMode::Synthetic || m.mode.columnar.is_some();
            if d || f.doc_values != default {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
        }
        LeafKind::DenseVector(dv) => {
            dv.write_params(f.index, m.mode.vectordb, d, &mut put);
            meta(e, d, &mut put);
        }
        // SparseVectorFieldMapper.Builder: store (when other than its
        // default, index.mapping.exclude_source_vectors), meta,
        // index_options
        LeafKind::SparseVector(sv) => {
            if d || f.store != m.param_defaults.exclude_source_vectors {
                put("store", f.store.into());
            }
            meta(e, d, &mut put);
            sv.write_params(d, &mut put);
        }
        LeafKind::Completion(c) => {
            c.write_params(d, &mut put);
            meta(e, d, &mut put);
        }
        // RankFeatureFieldMapper.Builder: positive_score_impact (when other
        // than true), null_value (when given), meta
        LeafKind::RankFeature(rf) => {
            if d || !rf.positive_score_impact {
                put("positive_score_impact", rf.positive_score_impact.into());
            }
            if let Some(n) = rf.null_value {
                put("null_value", crate::mapping::float_param_value(n));
            } else if d {
                put("null_value", Value::Null);
            }
            meta(e, d, &mut put);
        }
        LeafKind::RankFeatures { positive_score_impact, .. } => {
            if d || !positive_score_impact {
                put("positive_score_impact", (*positive_score_impact).into());
            }
            meta(e, d, &mut put);
        }
        // FieldMapper.Builder.toXContent: the configured parameters in
        // getParameters order
        // (doc_values: a plain boolean parameter)
        LeafKind::Flattened(fl) => {
            put_index(m, f, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            if d || fl.depth_limit != crate::mapping::FLATTENED_DEPTH_LIMIT {
                put("depth_limit", fl.depth_limit.into());
            }
            if let Some(n) = &fl.null_value {
                put("null_value", n.clone().into());
            } else if d {
                put("null_value", Value::Null);
            }
            if d || e.eager_global_ordinals {
                put("eager_global_ordinals", e.eager_global_ordinals.into());
            }
            let default_above = m.param_defaults.ignore_above as i64;
            let above = fl.ignore_above.map_or(default_above, |n| n as i64);
            if d || above != default_above {
                put("ignore_above", above.into());
            }
            if d || fl.index_options != IndexOptionsParam::Docs {
                put("index_options", index_options_name(fl.index_options).into());
            }
            if let Some(s) = &e.similarity {
                put("similarity", s.clone().into());
            } else if d {
                put("similarity", Value::Null);
            }
            if d || e.split_queries_on_whitespace {
                put("split_queries_on_whitespace", e.split_queries_on_whitespace.into());
            }
            meta(e, d, &mut put);
            if d || !fl.time_series_dimensions.is_empty() {
                put("time_series_dimensions", fl.time_series_dimensions.iter().map(|d| Value::from(d.as_str())).collect());
            }
            // the map as given
            if let Some((given, _)) = &fl.passthrough {
                put("passthrough", Value::Object(given.clone()));
            }
            // its default: lossy unless the index keeps arrays or all of
            // the source (index.mapping.synthetic_source_keep) or is
            // strictly columnar
            let default_exact = m.source.keep != crate::mapping::SourceKeepMode::None || m.mode.columnar.is_some();
            let exact = fl.preserve_leaf_arrays_exact.unwrap_or(default_exact);
            if d || exact != default_exact {
                put("preserve_leaf_arrays", if exact { "exact" } else { "lossy" }.into());
            }
        }
        LeafKind::Boolean { null_value, ignore_malformed } => {
            meta(e, d, &mut put);
            if d || !f.doc_values {
                put("doc_values", f.doc_values.into());
            }
            put_dv_attrs(m, f, d, &mut put);
            put_index(m, f, d, &mut put);
            if let Some(b) = null_value {
                put("null_value", (*b).into());
            } else if d {
                put("null_value", Value::Null);
            }
            if d || f.store {
                put("store", f.store.into());
            }
            put_script(f, d, &mut put);
            if d || e.explicit_ignore_malformed {
                put("ignore_malformed", (*ignore_malformed).into());
            }
            time_series(f, d, true, false, &mut put);
        }
    }
    if !matches!(f.kind, LeafKind::Text { .. }) {
        if let Some(fields) = multi_fields(m, f, d) {
            out.insert("fields".into(), fields);
        }
        // FieldMapper.doXContentBody: copy_to (CopyTo.toXContent: an
        // array), then synthetic_source_keep
        if !f.copy_to.is_empty() {
            out.insert("copy_to".into(), f.copy_to.clone().into());
        }
        if let Some(keep) = f.source_keep {
            out.insert("synthetic_source_keep".into(), keep.as_str().into());
        }
    }
    // FlattenedFieldMapper.doXContentBody: then the mapped sub-fields, by
    // key
    if let LeafKind::Flattened(fl) = &f.kind {
        if !fl.properties.is_empty() {
            let mut props = Map::new();
            for sub in &fl.properties {
                let key = sub.full_path.strip_prefix(&format!("{}.", f.full_path)).unwrap_or(&sub.full_path);
                let mut body = Map::new();
                field_body(m, sub, d, &mut body);
                props.insert(key.to_string(), Value::Object(body));
            }
            out.insert("properties".into(), Value::Object(props));
        }
    }
}

/// FieldMapper's script parameter (Script.toXContent) and on_script_error
/// (written when continue, its default being fail); with the defaults, a
/// null script and fail.
fn put_script(f: &FieldMapping, d: bool, put: &mut impl FnMut(&str, Value)) {
    match &f.script {
        Some(script) => {
            put("script", script.to_json());
            if d || script.on_error_continue {
                put("on_script_error", if script.on_error_continue { "continue" } else { "fail" }.into());
            }
        }
        None if d => {
            put("script", Value::Null);
            put("on_script_error", "fail".into());
        }
        None => {}
    }
}

/// DocValuesParameter's multi_value, nullability and on_failure: written
/// (DOC_VALUES_TOP_LEVEL_ATTRIBUTES on) when the doc values are on and
/// the value differs from the index's default, or the defaults are asked
/// for.
fn put_dv_attrs(m: &Mapping, f: &FieldMapping, d: bool, put: &mut impl FnMut(&str, Value)) {
    let (Some(c), true) = (m.mode.columnar, f.doc_values) else { return };
    let a = &f.echo.dv_attrs;
    let multi_value = a.multi_value.unwrap_or(c.multi_value);
    if d || multi_value != c.multi_value {
        put("multi_value", multi_value.into());
    }
    let nullability = a.nullability.unwrap_or(c.nullability);
    if d || nullability != c.nullability {
        put("nullability", nullability.into());
    }
    let on_failure = a.on_failure.unwrap_or(c.on_failure);
    if d || on_failure != c.on_failure {
        put("on_failure", on_failure.name().into());
    }
}

/// TextParams.Analyzers: each analyzer defaults to the one before it; the
/// serializer checks also write a default value whenever a later analyzer
/// differs from it, and every one with the defaults.
fn put_text_analyzers(m: &Mapping, e: &crate::mapping::Echo, d: bool, put: &mut impl FnMut(&str, Value)) {
    let analysis = &m.analysis;
    let index = e.index_analyzer_name();
    let search = e.search_analyzer_name(analysis);
    let quote = e.search_quote_analyzer_name(analysis);
    if d || e.index_analyzer_configured() || index != search || index != quote {
        put("analyzer", index.into());
    }
    if d || e.search_analyzer_configured(analysis) || search != quote {
        put("search_analyzer", search.into());
    }
    if d || e.search_quote_analyzer_configured(analysis) {
        put("search_quote_analyzer", quote.into());
    }
}

/// Parameter.toXContent of `index`: written when it differs from the
/// default the index mode gives it (Mapping::default_index).
fn put_index(m: &Mapping, f: &FieldMapping, d: bool, put: &mut impl FnMut(&str, Value)) {
    if d || f.index != m.default_index(f) {
        put("index", f.index.into());
    }
}

/// MultiFields.toXContent: the sub-fields by leaf name, in the order they
/// are kept (sorted), each with the same params.
fn multi_fields(m: &Mapping, f: &FieldMapping, d: bool) -> Option<Value> {
    if f.multi_fields.is_empty() {
        return None;
    }
    let mut fields = Map::new();
    for sub in &f.multi_fields {
        let leaf = sub.full_path.strip_prefix(&format!("{}.", f.full_path)).unwrap_or(&sub.full_path);
        let mut body = Map::new();
        field_body(m, sub, d, &mut body);
        fields.insert(leaf.to_string(), Value::Object(body));
    }
    Some(Value::Object(fields))
}

/// Parameter.metaParam: the map given, an empty one by default.
fn meta(e: &crate::mapping::Echo, d: bool, put: &mut impl FnMut(&str, Value)) {
    match &e.meta {
        Some(m) => put("meta", Value::Object(m.clone())),
        None if d => put("meta", Value::Object(Map::new())),
        None => {}
    }
}

/// time_series_dimension and time_series_metric, when configured (true,
/// or a metric), or with the defaults those of them the type has
/// (`dimension`, `metric`): the last parameters of each type that has
/// them.
fn time_series(f: &FieldMapping, d: bool, dimension: bool, metric: bool, put: &mut impl FnMut(&str, Value)) {
    if f.time_series_dimension || (d && dimension) {
        put("time_series_dimension", f.time_series_dimension.into());
    }
    if f.time_series_metric.is_some() || (d && metric) {
        put("time_series_metric", f.time_series_metric.map_or(Value::Null, Value::from));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn source(v: Value) -> String {
        String::from_utf8(mapping_source_bytes(&Mapping::parse(&v).unwrap())).unwrap()
    }

    #[test]
    fn matches_elasticsearch_normal_form() {
        // the probe2 mapping as Elasticsearch stored it
        assert_eq!(source(json!({"properties": {"t": {"type": "keyword"}}})), r#"{"_doc":{"properties":{"t":{"type":"keyword"}}}}"#);
        // defaults vanish, dotted names become objects, properties sort
        assert_eq!(
            source(json!({"properties": {
                "z": {"type": "long", "coerce": true, "doc_values": false},
                "a.b": {"type": "text", "norms": true, "fields": {"raw": {"type": "keyword", "ignore_above": 256}}},
                "e": {"type": "object"}
            }})),
            r#"{"_doc":{"properties":{"a":{"properties":{"b":{"type":"text","fields":{"raw":{"type":"keyword","ignore_above":256}}}}},"e":{"type":"object"},"z":{"type":"long","doc_values":false,"coerce":true}}}}"#
        );
        // boolean writes meta first; text analyzers follow TextParams' checks
        assert_eq!(
            source(json!({"dynamic": "strict", "properties": {
                "f": {"type": "boolean", "null_value": true, "meta": {"b": "2", "a": "1"}},
                "t": {"type": "text", "search_analyzer": "standard"}
            }})),
            r#"{"_doc":{"dynamic":"strict","properties":{"f":{"type":"boolean","meta":{"a":"1","b":"2"},"null_value":true},"t":{"type":"text","analyzer":"default","search_analyzer":"standard"}}}}"#
        );
        assert_eq!(source(json!({})), r#"{"_doc":{}}"#);
    }

    #[test]
    fn text_norms_follow_the_index_mode_default() {
        let v = json!({"properties": {"a": {"type": "text"}, "b": {"type": "text", "norms": false}, "c": {"type": "text", "norms": true}}});
        let mut m = Mapping::parse(&v).unwrap();
        m.time_series = Some(crate::mapping::TimeSeriesSettings {
            index: "i".into(),
            start_ms: 0,
            end_ms: 1,
            synthetic_id: false,
            routing_paths: Vec::new(),
            tsid_dimensions: None,
        });
        m.mode.text_norms_off = true;
        m.apply_index_defaults();
        let norms = |name: &str| match m.lookup(name).unwrap().kind {
            crate::mapping::LeafKind::Text { norms, .. } => norms,
            _ => unreachable!(),
        };
        assert_eq!((norms("a"), norms("b"), norms("c")), (false, false, true));
        assert_eq!(
            String::from_utf8(mapping_source_bytes(&m)).unwrap(),
            r#"{"_doc":{"properties":{"a":{"type":"text"},"b":{"type":"text"},"c":{"type":"text","norms":true}}}}"#
        );
    }

    #[test]
    fn parameters_take_the_index_defaults() {
        use crate::mapping::{LeafKind, ParamDefaults};
        let v = json!({
            "_data_stream_timestamp": {"enabled": true},
            "properties": {
                "@timestamp": {"type": "date"},
                "d": {"type": "date"},
                "d2": {"type": "date", "ignore_malformed": true},
                "d3": {"type": "date", "ignore_malformed": false},
                "n": {"type": "long"},
                "n2": {"type": "long", "ignore_malformed": true, "coerce": false},
                "ip": {"type": "ip"},
                "b": {"type": "boolean"},
                "k": {"type": "keyword"},
                "k2": {"type": "keyword", "ignore_above": 8191},
                "k3": {"type": "keyword", "ignore_above": 2147483647},
                "t": {"type": "text", "fields": {"raw": {"type": "keyword"}}}
            }
        });
        let mut m = Mapping::parse(&v).unwrap();
        m.param_defaults =
            ParamDefaults { ignore_malformed: true, coerce: false, ignore_above: 8191, exclude_source_vectors: true, ..ParamDefaults::default() };
        m.apply_index_defaults();
        let malformed = |name: &str| match m.lookup(name).unwrap().kind {
            LeafKind::Date { ignore_malformed, .. }
            | LeafKind::Number { ignore_malformed, .. }
            | LeafKind::Ip { ignore_malformed, .. }
            | LeafKind::Boolean { ignore_malformed, .. } => ignore_malformed,
            _ => unreachable!(),
        };
        // the data stream's @timestamp keeps no malformed value unless
        // configured
        assert_eq!(
            ["@timestamp", "d", "d2", "d3", "n", "n2", "ip", "b"].map(malformed),
            [false, true, true, false, true, true, true, true]
        );
        assert!(matches!(m.lookup("n").unwrap().kind, LeafKind::Number { coerce: false, .. }));
        assert!(matches!(m.lookup("t.raw").unwrap().kind, LeafKind::Keyword { ignore_above: Some(8191), .. }));
        // explicit booleans echo whenever given; the date and ip ones, and
        // ignore_above, when other than the index default
        assert_eq!(
            String::from_utf8(mapping_source_bytes(&m)).unwrap(),
            concat!(
                r#"{"_doc":{"_data_stream_timestamp":{"enabled":true},"properties":{"@timestamp":{"type":"date","ignore_malformed":false},"#,
                r#""b":{"type":"boolean"},"d":{"type":"date"},"d2":{"type":"date"},"d3":{"type":"date","ignore_malformed":false},"#,
                r#""ip":{"type":"ip"},"k":{"type":"keyword"},"k2":{"type":"keyword"},"k3":{"type":"keyword","ignore_above":2147483647},"#,
                r#""n":{"type":"long"},"n2":{"type":"long","ignore_malformed":true,"coerce":false},"#,
                r#""t":{"type":"text","fields":{"raw":{"type":"keyword"}}}}}}"#
            )
        );
        // the echo parsed again gives the same mapping
        let mut again = Mapping::parse(&serde_json::from_slice(&mapping_source_bytes(&m)).unwrap()).unwrap();
        again.param_defaults = m.param_defaults;
        again.apply_index_defaults();
        assert_eq!(mapping_source_bytes(&again), mapping_source_bytes(&m));
        assert_eq!(["@timestamp", "d3"].map(|n| match again.lookup(n).unwrap().kind {
            LeafKind::Date { ignore_malformed, .. } => ignore_malformed,
            _ => unreachable!(),
        }), [false, false]);
    }

    /// GET field mapping with include_defaults, as Elasticsearch 9.6.0
    /// answers it for these mappings (standard index mode).
    #[test]
    fn field_xcontent_with_defaults() {
        let m = Mapping::parse(&json!({"_routing": {"required": true}, "_source": {"excludes": ["x"]}, "properties": {
            "t": {"type": "text", "fields": {"raw": {"type": "keyword"}}},
            "l": {"type": "long"},
            "d": {"type": "double"},
            "dv": {"type": "dense_vector", "dims": 3},
            "fl": {"type": "flattened"}
        }}))
        .unwrap();
        let x = |path: &str, leaf: &str| serde_json::to_string(&field_xcontent(&m, m.lookup(path).unwrap(), leaf, true)).unwrap();
        let keyword = r#"{"type":"keyword","index":true,"doc_values":true,"store":false,"null_value":null,"eager_global_ordinals":false,"ignore_above":2147483647,"index_options":"docs","norms":false,"similarity":null,"normalizer":null,"normalizer_skip_store_original_value":false,"split_queries_on_whitespace":false,"script":null,"on_script_error":"fail","meta":{},"time_series_dimension":false}"#;
        assert_eq!(x("t.raw", "raw"), format!(r#"{{"raw":{keyword}}}"#));
        assert_eq!(
            x("t", "t"),
            format!(
                r#"{{"t":{{"type":"text","index":true,"store":false,"doc_values":false,"fields":{{"raw":{keyword}}},"meta":{{}},"index_options":"positions","term_vector":"no","norms":true,"analyzer":"default","search_analyzer":"default","search_quote_analyzer":"default","similarity":null,"eager_global_ordinals":false,"position_increment_gap":100,"fielddata":false,"fielddata_frequency_filter":{{"min":0.0,"max":2147483647.0,"min_segment_size":0}},"index_prefixes":null,"index_phrases":false}}}}"#
            )
        );
        assert_eq!(
            x("l", "l"),
            r#"{"l":{"type":"long","index":true,"doc_values":true,"store":false,"ignore_malformed":false,"coerce":true,"null_value":null,"script":null,"on_script_error":"fail","meta":{},"time_series_dimension":false,"time_series_metric":null,"index_terms":false}}"#
        );
        // a float's null_value and index_terms, which this port's model
        // leaves out of the configured parameters
        assert_eq!(
            x("d", "d"),
            r#"{"d":{"type":"double","index":true,"doc_values":true,"store":false,"ignore_malformed":false,"coerce":true,"null_value":null,"script":null,"on_script_error":"fail","meta":{},"time_series_dimension":false,"time_series_metric":null,"index_terms":false}}"#
        );
        assert_eq!(
            x("dv", "dv"),
            r#"{"dv":{"type":"dense_vector","element_type":"float","dims":3,"index":true,"similarity":"cosine","index_options":{"type":"int8_hnsw","m":16,"ef_construction":100},"meta":{}}}"#
        );
        assert_eq!(
            x("fl", "fl"),
            r#"{"fl":{"type":"flattened","index":true,"doc_values":true,"depth_limit":20,"null_value":null,"eager_global_ordinals":false,"ignore_above":2147483647,"index_options":"docs","similarity":null,"split_queries_on_whitespace":false,"meta":{},"time_series_dimensions":[],"preserve_leaf_arrays":"lossy"}}"#
        );
        // the configured parameters alone without the defaults
        assert_eq!(serde_json::to_string(&field_xcontent(&m, m.lookup("l").unwrap(), "l", false)).unwrap(), r#"{"l":{"type":"long"}}"#);
        // configured metadata mappers write every parameter; default ones nothing
        let meta = |name: &str, d: bool| serde_json::to_string(&metadata_xcontent(&m, name, d)).unwrap();
        assert_eq!(meta("_routing", true), r#"{"_routing":{"required":true,"doc_values":false}}"#);
        assert_eq!(meta("_routing", false), r#"{"_routing":{"required":true}}"#);
        assert_eq!(meta("_source", true), r#"{"_source":{"includes":[],"excludes":["x"]}}"#);
        assert_eq!(meta("_data_stream_timestamp", true), "{}");
        assert_eq!(meta("_ignored", true), "{}");
    }
}
