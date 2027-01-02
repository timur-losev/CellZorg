// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (scriptParam: not updateable;
//     onScriptErrorParam: updateable), {Number,Keyword,Date,Boolean,Ip,GeoPoint}FieldMapper.java (getParameters)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/SearchAsYouTypeFieldMapper.java
//     (Builder parameters: merge rules)
//   server/src/main/java/org/elasticsearch/index/mapper/PassThroughObjectMapper.java (Builder.merge: object to pass-through, priority)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingLookup.java (checkForDuplicatePriorities)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldAliasMapper.java (Builder.mergeWith)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (its parameters: meta updateable, index not)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/ScaledFloatFieldMapper.java
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/TokenCountFieldMapper.java
//   server/src/main/java/org/elasticsearch/index/mapper/MapperService.java (merge, mergeBuilders, getBudget)
//   server/src/main/java/org/elasticsearch/index/mapper/MappingBuilder.java (mergeWith: root, metadata, _meta)
//   server/src/main/java/org/elasticsearch/index/mapper/RoutingFieldMapper.java,
//   DataStreamTimestampFieldMapper.java, ProvidedIdFieldMapper.java, SourceFieldMapper.java (their parameters'
//     merge validators)
//   server/src/main/java/org/elasticsearch/index/mapper/RootObjectMapper.java (Builder.merge)
//   server/src/main/java/org/elasticsearch/index/mapper/ObjectMapper.java
//     (Builder.mergeWith, merge, flattenBuildersIfNeeded, mergeChildMappers)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (Builder.mergeWith,
//     mergeFromBuilder, Parameter.mergeValue, Conflicts, MultiFields.Builder.mergeFrom,
//     DocValuesParameter, normsParam, the parameter factories' merge rules and conflict serializers)
//   server/src/main/java/org/elasticsearch/index/mapper/MapperErrors.java
//   server/src/main/java/org/elasticsearch/index/mapper/NestedObjectMapper.java (Builder.merge)
//   server/src/main/java/org/elasticsearch/index/mapper/ParseFieldLimits.java (checkNestedFieldCount,
//     parseFieldLimits: the parse-time total fields budget)
//   server/src/main/java/org/elasticsearch/index/mapper/NewFieldsBudget.java (Throwing)
//   server/src/main/java/org/elasticsearch/index/mapper/KeywordFieldMapper.java, TextFieldMapper.java,
//     TextParams.java, NumberFieldMapper.java, DateFieldMapper.java, BooleanFieldMapper.java,
//     IpFieldMapper.java, BinaryFieldMapper.java, GeoPointFieldMapper.java,
//     AbstractGeometryFieldMapper.java (getParameters order, updateable flags)
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesParams.java (neither updateable)
//   (dense_vector's merge rules: mapping/dense_vector.rs)
//   server/src/main/java/org/elasticsearch/index/mapper/flattened/FlattenedFieldMapper.java (Builder.getParameters,
//     mergeFromBuilder: the mapped sub-fields)
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (Builder.getParameters: the
//     updateable meta and index_options)
//
// A put-mapping update (MergeReason.MAPPING_UPDATE) merged into the current
// mapping. Elasticsearch re-parses the stored mapping into builders and
// merges the incoming builders into them parameter by parameter
// (Parameter.mergeValue): an updateable parameter takes the incoming value,
// any other must be equal (an omitted parameter is its default), else it is
// a conflict "Cannot update parameter [p] from [a] to [b]" printed with the
// parameter's conflict serializer. Every parameter that merges takes the
// incoming value, so a merged field is the incoming field with the multi-
// fields of both (MultiFields.Builder.mergeFrom never drops one).
//
// JVM artifact not carried over: the Parameter<T> builder objects. Each field
// type lists here only the parameters this port models (the others can only
// hold their default on both sides, see mapping.rs), with the merge rule and
// the text their conflict serializer prints. Which of several failures is
// reported depends on the order incoming siblings are visited: the order a
// java.util.HashMap filled in parse order iterates (FieldMapping::seq).

use core_codec_lucene::java_hash::hash_map_order;

use crate::mapping::dense_vector::{self, Invalid};
use crate::mapping::Dynamic;
use crate::mapping::{
    ColumnarDocValues, FieldMapping, IndexOptionsParam, LeafKind, Mapper, Mapping, MappingError, ObjectMapping,
    NESTED_FIELDS_LIMIT,
};

/// A mapping update Elasticsearch refuses.
#[derive(Clone, Debug)]
pub enum MergeError {
    /// an IllegalArgumentException thrown by the merge itself (400): type
    /// changes, parameter conflicts, the total fields budget
    IllegalArgument(String),
    /// a MapperException (500): an object's `enabled` changed
    Mapper(String),
    /// a MapperParsingException thrown by a merged field's validate() (400)
    MapperParsing(String),
    /// a parse or build failure, which MapperService wraps as
    /// "Failed to parse mapping: ..."
    Parse(MappingError),
    /// a NullPointerException the merge throws (500)
    NullPointer(String),
}

/// Parameter.mergeValidator
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    /// updateable: always takes the incoming value
    Updateable,
    /// Objects.equals(previous, incoming)
    Equal,
    /// FieldMapper.normsParam: equal, or true to false
    NormsOff,
}

#[derive(Clone)]
struct Param {
    name: &'static str,
    rule: Rule,
    /// what equality compares
    key: String,
    /// the conflict serializer's text
    shown: String,
}

impl Param {
    fn new(name: &'static str, rule: Rule, shown: impl Into<String>) -> Self {
        let shown = shown.into();
        Param { name, rule, key: shown.clone(), shown }
    }

    fn flag(name: &'static str, rule: Rule, v: bool) -> Self {
        Param::new(name, rule, v.to_string())
    }

    /// a nullable value: printed "null" when absent, which a given "null"
    /// string is not equal to
    fn nullable(name: &'static str, v: Option<String>) -> Self {
        Param { name, rule: Rule::Equal, key: format!("{v:?}"), shown: v.unwrap_or_else(|| "null".to_string()) }
    }

    fn updateable(name: &'static str) -> Self {
        Param::new(name, Rule::Updateable, "")
    }

    fn accepts(&self, incoming: &Param) -> bool {
        match self.rule {
            Rule::Updateable => true,
            Rule::Equal => self.key == incoming.key,
            Rule::NormsOff => self.key == incoming.key || (self.key == "true" && incoming.key == "false"),
        }
    }
}

/// DocValuesParameter's value as its conflict serializer (the
/// DocValuesParameter.Values record's toString) prints it; the columnar
/// sub-parameters can only hold their defaults outside columnar modes.
fn doc_values_record(enabled: bool, high_cardinality: bool, dv: ColumnarDocValues) -> String {
    let cardinality = if high_cardinality { "high" } else { "low" };
    format!(
        "Values[enabled={enabled}, cardinality={cardinality}, multiValue={}, nullability={}, onFailure={}]",
        dv.multi_value,
        dv.nullability,
        dv.on_failure.name()
    )
}

/// DocValuesParameter and its sub-parameters (multi_value, nullability,
/// on_failure, not updateable) in a field's parameters: its merge
/// validator compares only `enabled` and the cardinality; a disabled
/// value holds the sub-parameters' defaults (Values.DISABLED_LOW_CARDINALITY).
fn doc_values_params(f: &FieldMapping, high_cardinality: bool) -> [Param; 4] {
    let dv = match (f.doc_values, f.echo.dv_attrs.effective) {
        (true, Some(dv)) => dv,
        _ => ColumnarDocValues::DEFAULT,
    };
    // a disabled value is the low one (unless the default is disabled)
    let high = high_cardinality && (f.doc_values || f.echo.dv_attrs.effective.is_none());
    let shown = doc_values_record(f.doc_values, high, dv);
    let key = format!("{}/{high}", f.doc_values);
    // the sub-parameters keep their own values when the doc values are off
    let own = f.echo.dv_attrs.effective.unwrap_or(ColumnarDocValues::DEFAULT);
    [
        Param { name: "doc_values", rule: Rule::Equal, key, shown },
        Param::flag("multi_value", Rule::Equal, own.multi_value),
        Param::flag("nullability", Rule::Equal, own.nullability),
        Param::new("on_failure", Rule::Equal, own.on_failure.name()),
    ]
}

/// Objects.toString of a parsed floating-point value: a double's
/// Double.toString, a float's or half_float's Float.toString.
fn floating_text(ty: crate::mapping::FloatType, n: f64) -> String {
    match ty {
        crate::mapping::FloatType::Double => crate::java_fmt::java_double(n),
        _ => crate::java_fmt::java_float(n as f32),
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

/// The modelled parameters of a field in its builder's getParameters()
/// order.
fn params(f: &FieldMapping) -> Vec<Param> {
    use Rule::*;
    let e = &f.echo;
    let index = Param::flag("index", Equal, f.index);
    let store = Param::flag("store", Equal, f.store);
    // the cardinality outside the strictly columnar modes (completed below)
    let doc_values = |high: bool| Param::new("doc_values", Equal, format!("cardinality:{high}"));
    // TimeSeriesParams: neither is updateable
    let dimension = Param::flag("time_series_dimension", Equal, f.time_series_dimension);
    let metric = Param::nullable("time_series_metric", f.time_series_metric.map(str::to_string));
    // FieldMapper.Parameter.scriptParam (not updateable, Objects::toString)
    // and onScriptErrorParam (updateable)
    let script = Param::nullable("script", f.script.as_ref().map(|s| s.to_java_string()));
    let on_script_error = Param::updateable("on_script_error");
    let mut list = match &f.kind {
        // ParentJoinFieldMapper.Builder: eager_global_ordinals (updateable),
        // relations (its own merge validator, checkRelationsConflicts),
        // meta
        LeafKind::Join(_) => vec![Param::updateable("eager_global_ordinals"), Param::updateable("relations"), Param::updateable("meta")],
        LeafKind::ParentId { .. } => vec![],
        // PercolatorFieldMapper.Builder: meta alone, which its type parser
        // never reads
        LeafKind::Percolator(_) => vec![Param::updateable("meta")],
        LeafKind::Keyword { null_value, norms, index_options, normalizer, skip_original_value, .. } => vec![
            index,
            doc_values(false),
            store,
            Param::nullable("null_value", null_value.clone()),
            Param::updateable("eager_global_ordinals"),
            Param::updateable("ignore_above"),
            Param::new("index_options", Equal, index_options_name(*index_options)),
            Param::flag("norms", NormsOff, *norms),
            Param::nullable("similarity", e.similarity.clone()),
            Param::nullable("normalizer", normalizer.clone()),
            Param::flag("normalizer_skip_store_original_value", Equal, *skip_original_value),
            Param::updateable("split_queries_on_whitespace"),
            script.clone(),
            on_script_error.clone(),
            Param::updateable("meta"),
            dimension,
        ],
        // SearchAsYouTypeFieldMapper.Builder.getParameters
        LeafKind::SearchAsYouType { max_shingle_size, norms, index_options, term_vector } => vec![
            index,
            store,
            Param::new("max_shingle_size", Equal, max_shingle_size.to_string()),
            Param::new("analyzer", Equal, e.analyzer.as_deref().unwrap_or("default")),
            Param::updateable("search_analyzer"),
            Param::updateable("search_quote_analyzer"),
            Param::nullable("similarity", e.similarity.clone()),
            Param::new("index_options", Equal, index_options_name(*index_options)),
            Param::flag("norms", NormsOff, *norms),
            Param::new("term_vector", Equal, *term_vector),
            Param::updateable("meta"),
        ],
        // AnnotatedTextFieldMapper.Builder.getParameters
        LeafKind::Text { norms, index_options, term_vector, annotated: true, .. } => vec![
            store,
            Param::new("index_options", Equal, index_options_name(*index_options)),
            Param::flag("norms", NormsOff, *norms),
            Param::new("term_vector", Equal, *term_vector),
            Param::nullable("similarity", e.similarity.clone()),
            Param::new("analyzer", Equal, e.analyzer.as_deref().unwrap_or("default")),
            Param::updateable("search_analyzer"),
            Param::updateable("search_quote_analyzer"),
            Param::new("position_increment_gap", Equal, e.position_increment_gap.unwrap_or(100).to_string()),
            Param::updateable("meta"),
        ],
        LeafKind::Text { norms, index_options, term_vector, .. } => vec![
            index,
            store,
            Param::new("index_options", Equal, index_options_name(*index_options)),
            Param::flag("norms", NormsOff, *norms),
            Param::new("term_vector", Equal, *term_vector),
            // NamedAnalyzer: compared and printed by name; the index default
            // analyzer is named "default"
            Param::new("analyzer", Equal, e.analyzer.as_deref().unwrap_or("default")),
            Param::updateable("search_analyzer"),
            Param::updateable("search_quote_analyzer"),
            Param::nullable("similarity", e.similarity.clone()),
            Param::new("position_increment_gap", Equal, e.position_increment_gap.unwrap_or(100).to_string()),
            Param::updateable("fielddata"),
            Param::updateable("fielddata_frequency_filter"),
            Param::updateable("eager_global_ordinals"),
            Param::flag("index_phrases", Equal, e.index_phrases),
            // PrefixConfig.toString, or null
            Param::new(
                "index_prefixes",
                Equal,
                e.index_prefixes.map_or_else(|| "null".to_string(), |(min, max)| format!("{{ min_chars={min}, max_chars={max} }}")),
            ),
            Param::updateable("meta"),
        ],
        LeafKind::Number { null_value, index_terms, .. } => vec![
            index,
            doc_values(false),
            store,
            Param::updateable("ignore_malformed"),
            Param::updateable("coerce"),
            Param::nullable("null_value", null_value.map(|n| n.to_string())),
            script.clone(),
            on_script_error.clone(),
            Param::updateable("meta"),
            dimension,
            metric,
            // not updateable
            Param::flag("index_terms", Equal, *index_terms),
        ],
        // null_value printed with Objects.toString of its Double or Float
        LeafKind::FloatingPoint { ty, null_value, .. } => vec![
            index,
            doc_values(false),
            store,
            Param::updateable("ignore_malformed"),
            Param::updateable("coerce"),
            Param::nullable("null_value", null_value.map(|n| floating_text(*ty, n))),
            script.clone(),
            on_script_error.clone(),
            Param::updateable("meta"),
            dimension,
            metric,
        ],
        // ScaledFloatFieldMapper.Builder: the doubles compared with
        // Double.equals and printed with Objects.toString
        LeafKind::ScaledFloat(sf) => vec![
            index,
            doc_values(false),
            store,
            Param::updateable("ignore_malformed"),
            Param::updateable("meta"),
            Param::new("scaling_factor", Equal, crate::java_fmt::java_double(sf.scaling_factor)),
            Param::updateable("coerce"),
            Param::nullable("null_value", sf.null_value.map(crate::java_fmt::java_double)),
            metric,
        ],
        // TokenCountFieldMapper.Builder: the analyzer updateable,
        // null_value printed with Objects.toString
        LeafKind::TokenCount(tc) => vec![
            index,
            doc_values(false),
            store,
            Param::updateable("analyzer"),
            Param::nullable("null_value", tc.null_value.map(|n| n.to_string())),
            Param::flag("enable_position_increments", Equal, tc.enable_position_increments),
            Param::updateable("meta"),
        ],
        LeafKind::Date { format, locale, .. } => vec![
            index,
            doc_values(false),
            store,
            Param::new("format", Equal, format.as_str()),
            // Locale.toString(): ROOT is "", the default ENGLISH "en"
            Param::new("locale", Equal, crate::date::locale_string(*locale)),
            Param::nullable("null_value", e.null_value_text.clone()),
            Param::updateable("ignore_malformed"),
            script.clone(),
            on_script_error.clone(),
            Param::updateable("meta"),
        ],
        LeafKind::Boolean { null_value, .. } => vec![
            Param::updateable("meta"),
            doc_values(false),
            index,
            Param::nullable("null_value", null_value.map(|b| b.to_string())),
            store,
            script.clone(),
            on_script_error.clone(),
            Param::updateable("ignore_malformed"),
            dimension,
        ],
        LeafKind::Ip { .. } => vec![
            index,
            doc_values(false),
            store,
            Param::updateable("ignore_malformed"),
            Param::nullable("null_value", e.null_value_text.clone()),
            script.clone(),
            on_script_error.clone(),
            Param::updateable("meta"),
            dimension,
        ],
        LeafKind::Binary => vec![Param::updateable("meta"), store, doc_values(true)],
        // Murmur3FieldMapper.Builder: store, meta
        LeafKind::Murmur3 => vec![store, Param::updateable("meta")],
        LeafKind::MatchOnlyText => vec![Param::updateable("meta"), doc_values(true), index],
        // Parameter.docValuesParam: a plain boolean
        LeafKind::GeoPoint { null_value, .. } => vec![
            Param::flag("doc_values", Equal, f.doc_values),
            index,
            store,
            Param::updateable("ignore_malformed"),
            Param::updateable("ignore_z_value"),
            // Objects.toString of the GeoPoint
            Param::nullable("null_value", null_value.map(|p| p.to_java_string())),
            script.clone(),
            on_script_error.clone(),
            Param::updateable("meta"),
            dimension,
            metric,
        ],
        // RangeFieldMapper.Builder: coerce is updateable, the date
        // formatter's format and locale are not
        LeafKind::Range { format, locale, .. } => vec![
            index,
            Param::flag("doc_values", Equal, f.doc_values),
            store,
            Param::updateable("coerce"),
            Param::new("format", Equal, format.as_str()),
            Param::new("locale", Equal, crate::date::locale_string(*locale)),
            Param::updateable("meta"),
        ],
        // merged by dense_vector::merge
        LeafKind::DenseVector(_) => Vec::new(),
        // SparseVectorFieldMapper.Builder: meta and index_options are
        // updateable
        LeafKind::SparseVector(_) => vec![store, Param::updateable("meta"), Param::updateable("index_options")],
        // RankFeatureFieldMapper.Builder and RankFeaturesFieldMapper.Builder:
        // positive_score_impact and null_value are not updateable
        LeafKind::RankFeature(rf) => vec![
            Param::flag("positive_score_impact", Equal, rf.positive_score_impact),
            Param::nullable("null_value", rf.null_value.map(crate::java_fmt::java_float)),
            Param::updateable("meta"),
        ],
        LeafKind::RankFeatures { positive_score_impact, .. } => {
            vec![Param::flag("positive_score_impact", Equal, *positive_score_impact), Param::updateable("meta")]
        }
        // CompletionFieldMapper.Builder: the search analyzer and the input
        // length are updateable
        LeafKind::Completion(c) => vec![
            Param::new("analyzer", Equal, c.analyzer_name()),
            Param::updateable("search_analyzer"),
            Param::new("preserve_separators", Equal, c.preserve_separators.to_string()),
            Param::new("preserve_position_increments", Equal, c.preserve_position_increments.to_string()),
            Param::updateable("max_input_length"),
            // ContextMappings.equals (each mapping's type, name and
            // path), printed by Objects::toString
            Param { name: "contexts", rule: Equal, key: format!("{:?}", c.contexts), shown: c.contexts_conflict_text() },
            Param::updateable("meta"),
        ],
        // FlattenedFieldMapper.Builder: Parameter.docValuesParam is a plain
        // boolean; preserve_leaf_arrays compares the enum (its default
        // when not given)
        LeafKind::Flattened(fl) => vec![
            index,
            Param::flag("doc_values", Equal, f.doc_values),
            Param::updateable("depth_limit"),
            Param::nullable("null_value", fl.null_value.clone()),
            Param::updateable("eager_global_ordinals"),
            Param::updateable("ignore_above"),
            Param::new("index_options", Equal, index_options_name(fl.index_options)),
            Param::nullable("similarity", e.similarity.clone()),
            Param::updateable("split_queries_on_whitespace"),
            Param::updateable("meta"),
            // Parameter.stringArrayParam, printed by Objects::toString
            Param::new(
                "time_series_dimensions",
                Equal,
                format!("[{}]", fl.time_series_dimensions.join(", ")),
            ),
            Param::new(
                "preserve_leaf_arrays",
                Equal,
                match fl.preserve_leaf_arrays_exact {
                    Some(true) => "exact",
                    Some(false) => "lossy",
                    None => "default",
                },
            ),
        ],
    };
    // the doc_values sub-parameters follow it in every builder that has them
    if let Some(i) = list.iter().position(|p| p.key.starts_with("cardinality:")) {
        let columnar_high = f.echo.dv_attrs.effective.is_some()
            && matches!(f.kind, LeafKind::Keyword { .. } | LeafKind::Ip { .. } | LeafKind::Binary | LeafKind::Text { .. });
        let [dv, mv, nl, of] = doc_values_params(f, list[i].key == "cardinality:true" || columnar_high);
        list[i] = dv;
        list.splice(i + 1..i + 1, [mv, nl, of]);
    }
    list
}

/// NewFieldsBudget.Throwing: what the merge may still add, the limit its
/// failure names; and ParseFieldLimits.forMerge's count of the nested
/// objects.
struct Budget {
    remaining: i64,
    limit: i64,
    nested: u32,
}

impl Budget {
    fn new(remaining: i64, limit: i64) -> Budget {
        Budget { remaining, limit, nested: 0 }
    }

    /// ParseFieldLimits.checkNestedFieldCount for a nested object the merge
    /// adds
    fn add_nested(&mut self) -> Result<(), MergeError> {
        self.nested += 1;
        if self.nested > NESTED_FIELDS_LIMIT {
            return Err(MergeError::MapperParsing(format!("Limit of nested fields [{NESTED_FIELDS_LIMIT}] has been exceeded")));
        }
        Ok(())
    }

    fn decrement(&mut self, fields: usize) -> Result<(), MergeError> {
        let fields = fields as i64;
        if self.remaining >= fields {
            self.remaining -= fields;
            return Ok(());
        }
        Err(MergeError::IllegalArgument(format!("Limit of total fields [{}] has been exceeded", self.limit)))
    }
}

/// Mapper.Builder.getTotalFieldsCount, what a new mapper takes from the
/// budget: a field and its multi-fields (FieldMapper.Builder: a flattened
/// field's mapped sub-fields are not counted, though the built mapper's
/// count, which sizes the budget, has them), an object and its children.
fn total_fields(m: &Mapper) -> usize {
    match m {
        Mapper::Leaf(f) => 1 + f.multi_fields.len(),
        Mapper::Object(o) => 1 + o.properties.values().map(total_fields).sum::<usize>(),
        // FieldAliasMapper.Builder: Mapper.Builder.getTotalFieldsCount
        Mapper::Alias(_) => 1,
    }
}

/// Siblings in the order a java.util.HashMap keyed by leaf name, filled
/// in parse order, iterates.
fn hash_ordered<'a, T>(mut items: Vec<(&'a str, u32, &'a T)>) -> Vec<(&'a str, &'a T)> {
    items.sort_by_key(|(_, seq, _)| *seq);
    let names: Vec<&str> = items.iter().map(|(n, _, _)| *n).collect();
    hash_map_order(&names).into_iter().map(|i| (items[i].0, items[i].2)).collect()
}

fn leaf_name<'a>(sub: &'a FieldMapping, parent: &str) -> &'a str {
    sub.full_path.strip_prefix(parent).and_then(|s| s.strip_prefix('.')).unwrap_or(&sub.full_path)
}

/// MapperErrors.throwObjectMappingConflictError
fn object_conflict(path: &str) -> MergeError {
    MergeError::IllegalArgument(format!("can't merge a non object mapping [{path}] with an object mapping"))
}

/// MapperErrors.throwNestedMappingConflictError
fn nested_conflict(path: &str) -> MergeError {
    MergeError::IllegalArgument(format!("can't merge a non-nested mapping [{path}] with a nested mapping"))
}

/// FieldMapper.Builder.mergeWith then mergeFromBuilder: the parameters in
/// order (conflicts collected), the multi-fields (each merge throwing at
/// once), validate(), then the collected conflicts.
/// A dynamic update's field meeting a field the mapping holds
/// (MAPPING_AUTO_UPDATE): the dense_vector dims a first document sets,
/// merged as Builder.mergeWith merges them. The update brings no new
/// multi-fields, so the fields budget is not touched.
pub(crate) fn merge_dynamic_field(existing: &FieldMapping, incoming: &FieldMapping) -> Result<FieldMapping, MergeError> {
    merge_field(existing, incoming, &mut Budget::new(i64::MAX, i64::MAX))
}

fn merge_field(existing: &FieldMapping, incoming: &FieldMapping, budget: &mut Budget) -> Result<FieldMapping, MergeError> {
    let full = &existing.full_path;
    let (from, to) = (existing.kind.type_name(), incoming.kind.type_name());
    if from != to {
        return Err(MergeError::IllegalArgument(format!("mapper [{full}] cannot be changed from type [{from}] to [{to}]")));
    }
    let dense = match (&existing.kind, &incoming.kind) {
        (LeafKind::DenseVector(mine), LeafKind::DenseVector(theirs)) => {
            Some(dense_vector::merge(existing, mine, incoming, theirs))
        }
        _ => None,
    };
    let conflicts: Vec<String> = match (&dense, &existing.kind, &incoming.kind) {
        (Some(merge), _, _) => merge.conflicts.clone(),
        (None, LeafKind::Join(mine), LeafKind::Join(theirs)) => crate::mapping::join::relation_conflicts(mine, theirs),
        (None, _, _) => params(existing)
            .iter()
            .zip(params(incoming).iter())
            .filter(|(mine, theirs)| !mine.accepts(theirs))
            .map(|(mine, theirs)| format!("Cannot update parameter [{}] from [{}] to [{}]", mine.name, mine.shown, theirs.shown))
            .collect(),
    };
    let mut subs = existing.multi_fields.clone();
    let incoming_subs = hash_ordered(
        incoming.multi_fields.iter().map(|s| (leaf_name(s, &incoming.full_path), s.seq, s)).collect(),
    );
    for (leaf, sub) in incoming_subs {
        match subs.iter().position(|s| leaf_name(s, full) == leaf) {
            Some(i) => subs[i] = merge_field(&subs[i], sub, budget)?,
            None => {
                budget.decrement(1 + sub.multi_fields.len())?;
                subs.push(sub.clone());
            }
        }
    }
    // MultiFields: built sorted by full path (String.compareTo)
    subs.sort_by(|a, b| a.full_path.encode_utf16().cmp(b.full_path.encode_utf16()));
    // FlattenedFieldMapper.Builder.mergeFromBuilder: after the parameters,
    // each incoming mapped sub-field merges into the one of its key or is
    // added, outside the fields budget (withUnlimitedParseFieldLimitsBudget);
    // a TreeMap, so in key order. They merge in the flattened field's own
    // context, not a child one: their failures name the key below the
    // flattened field's parent (`status_code` for `labels.status_code` at
    // the root).
    let properties = match (&existing.kind, &incoming.kind) {
        (LeafKind::Flattened(mine), LeafKind::Flattened(theirs)) => {
            let parent = full.rfind('.').map_or("", |dot| &full[..=dot]);
            let mut props = mine.properties.clone();
            for sub in &theirs.properties {
                match props.iter().position(|p| p.full_path == sub.full_path) {
                    Some(i) => {
                        let key = leaf_name(sub, full);
                        let named = |f: &FieldMapping| FieldMapping { full_path: format!("{parent}{key}"), ..f.clone() };
                        let mut merged = merge_field(&named(&props[i]), &named(sub), &mut Budget::new(i64::MAX, i64::MAX))?;
                        merged.full_path = props[i].full_path.clone();
                        props[i] = merged;
                    }
                    None => props.push(sub.clone()),
                }
            }
            props.sort_by(|a, b| a.full_path.encode_utf16().cmp(b.full_path.encode_utf16()));
            Some(props)
        }
        _ => None,
    };
    // validate(): the incoming builder passed it when parsed, and where
    // the merged parameters hold the incoming values it passes again; a
    // dense_vector field's parameters that conflict keep their own values,
    // which its validators look at together
    if let Some(merge) = &dense {
        merge.validate().map_err(|e| match e {
            Invalid::Mpe(m) => MergeError::MapperParsing(m),
            Invalid::Iae(m) => MergeError::IllegalArgument(m),
        })?;
    }
    if !conflicts.is_empty() {
        return Err(MergeError::IllegalArgument(format!(
            "Mapper for [{full}] conflicts with existing mapper:\n\t{}",
            conflicts.join("\n\t")
        )));
    }
    let mut merged = FieldMapping { full_path: existing.full_path.clone(), multi_fields: subs, seq: existing.seq, ..incoming.clone() };
    if let (Some(props), LeafKind::Flattened(fl)) = (properties, &mut merged.kind) {
        fl.properties = props;
    }
    // the parent id fields the merged relations build
    if let LeafKind::Join(j) = &mut merged.kind {
        j.parent_ids.iter_mut().for_each(|p| p.seq = existing.seq);
    }
    Ok(merged)
}

/// ObjectMapper.Builder.merge: `enabled` and `subobjects` when given,
/// `dynamic` when given, then the children (mergeChildMappers): a new one
/// is added within the budget, an existing one merges, an omitted one
/// stays. `inherited`: the dynamic of the context the object merges in.
fn merge_object(
    existing: &mut ObjectMapping,
    incoming: &ObjectMapping,
    path: &str,
    inherited: Dynamic,
    budget: &mut Budget,
    prefixes: &mut crate::mapping::PrefixMap,
) -> Result<(), MergeError> {
    // RootObjectMapper.Builder.merge in a strictly columnar index
    if path == "_doc" && existing.columnar && incoming.explicit_enabled && !incoming.enabled {
        return Err(MergeError::MapperParsing(crate::mapping::ROOT_DISABLED_IN_COLUMNAR.into()));
    }
    // ObjectMapper.Builder.mergeWith and NestedObjectMapper.Builder.merge:
    // nested meets nested only, and its includes may not change (the
    // incoming builder's values, before Builder.build adjusts them)
    match (&existing.nested, &incoming.nested) {
        (None, None) => {}
        (Some(mine), Some(theirs)) => {
            if mine.include_in_parent != theirs.include_in_parent {
                return Err(MergeError::Mapper(
                    "the [include_in_parent] parameter can't be updated on a nested object mapping".into(),
                ));
            }
            if mine.include_in_root != theirs.include_in_root {
                return Err(MergeError::Mapper("the [include_in_root] parameter can't be updated on a nested object mapping".into()));
            }
        }
        _ => return Err(nested_conflict(path)),
    }
    // PassThroughObjectMapper: an object may become a pass-through one
    // (ObjectMapper.Builder.mergeWith converts it) and a pass-through one
    // may take a plain object's fields, unless the object is the root or
    // has subobjects true; a pass-through object keeps the higher
    // priority and a given time_series_dimension
    let passthrough_conflict = || {
        MergeError::IllegalArgument(format!(
            "can't merge a passthrough mapping [{path}] with an object mapping that is either root or has subobjects enabled"
        ))
    };
    match (&mut existing.passthrough, &incoming.passthrough) {
        (None, Some(theirs)) => {
            if path == "_doc" || existing.subobjects == Some(true) {
                return Err(passthrough_conflict());
            }
            existing.passthrough = Some(crate::mapping::PassThrough { priority: theirs.priority.max(-1), dimensions: theirs.dimensions });
            existing.subobjects = None;
            let dynamic = existing.dynamic.unwrap_or(inherited);
            crate::mapping::flatten_children(existing, dynamic, prefixes).map_err(MergeError::Parse)?;
        }
        (Some(mine), Some(theirs)) => {
            mine.priority = mine.priority.max(theirs.priority);
            if theirs.dimensions.is_some() {
                mine.dimensions = theirs.dimensions;
            }
        }
        (Some(_), None) if incoming.subobjects == Some(true) => return Err(passthrough_conflict()),
        _ => {}
    }
    if incoming.explicit_enabled && existing.enabled != incoming.enabled {
        return Err(MergeError::Mapper(format!("the [enabled] parameter can't be updated for the object mapping [{path}]")));
    }
    // a given value must equal the existing one (which stays implicit)
    if incoming.subobjects.is_some_and(|sub| sub == existing.subobjects_disabled()) {
        return Err(MergeError::Mapper(format!("the [subobjects] parameter can't be updated for the object mapping [{path}]")));
    }
    // ObjectMapper.Builder.merge (MAPPING_UPDATE): a given value must
    // equal the existing one
    if let Some(keep) = incoming.source_keep {
        if existing.source_keep != Some(keep) {
            return Err(MergeError::Mapper(format!(
                "the [ synthetic_source_keep ] parameter can't be updated for the object mapping [{path}]"
            )));
        }
    }
    if incoming.dynamic.is_some() {
        existing.dynamic = incoming.dynamic;
    }
    // the merged dynamic is the context's (withDynamic); with subobjects
    // false the update's object children are flattened first, so that
    // their fields meet the object's by dotted name
    let dynamic = existing.dynamic.unwrap_or(inherited);
    let flattened;
    let incoming = if existing.subobjects_disabled() {
        let mut flat = incoming.clone();
        crate::mapping::flatten_children(&mut flat, dynamic, prefixes).map_err(MergeError::Parse)?;
        flattened = flat;
        &flattened
    } else {
        incoming
    };
    let children = hash_ordered(
        incoming
            .properties
            .iter()
            .map(|(name, m)| {
                let seq = match m {
                    Mapper::Leaf(f) => f.seq,
                    Mapper::Object(o) => o.seq,
                    Mapper::Alias(a) => a.seq,
                };
                (name.as_str(), seq, m)
            })
            .collect(),
    );
    for (name, child) in children {
        match (existing.properties.get_mut(name), child) {
            (None, m) => {
                if matches!(m, Mapper::Object(o) if o.is_nested()) {
                    budget.add_nested()?;
                }
                budget.decrement(total_fields(m))?;
                existing.properties.insert(name.to_string(), m.clone());
            }
            (Some(Mapper::Leaf(mine)), Mapper::Leaf(theirs)) => *mine = merge_field(mine, theirs, budget)?,
            (Some(Mapper::Object(mine)), Mapper::Object(theirs)) => {
                let child_path = theirs.full_path.clone();
                merge_object(mine, theirs, &child_path, dynamic, budget, prefixes)?
            }
            // FieldAliasMapper.Builder.mergeWith: an alias takes the
            // incoming alias, and refuses anything else
            (Some(Mapper::Alias(mine)), Mapper::Alias(theirs)) => *mine = theirs.clone(),
            (Some(Mapper::Alias(mine)), _) => {
                return Err(MergeError::IllegalArgument(format!(
                    "Cannot merge a field alias mapping [{}] with a mapping that is not for a field alias.",
                    mine.full_path
                )))
            }
            // FieldMapper.Builder.mergeWith: the alias's builder is no
            // field mapper's (named by its simple class name)
            (Some(Mapper::Leaf(mine)), Mapper::Alias(_)) => {
                return Err(MergeError::IllegalArgument(format!(
                    "mapper [{}] cannot be changed from type [{}] to [Builder]",
                    mine.full_path,
                    mine.kind.type_name()
                )))
            }
            (Some(_), Mapper::Leaf(f)) => return Err(object_conflict(&f.full_path)),
            (Some(_), Mapper::Object(o)) => return Err(object_conflict(&o.full_path)),
            (Some(_), Mapper::Alias(a)) => return Err(object_conflict(&a.full_path)),
        }
    }
    Ok(())
}

impl Mapping {
    /// RootObjectMapper.Builder.merge for MergeReason.INDEX_TEMPLATE: a
    /// mapping that creates an index is merged into a shallow copy of
    /// itself (MapperService.applyFieldsBudget), which keys its dynamic
    /// templates by name: a repeated name keeps its first position and
    /// takes its last definition. A put-mapping update keeps the list it
    /// is given.
    pub fn merge_dynamic_templates_by_name(&mut self) {
        let Some(templates) = self.dynamic_templates.take() else { return };
        let mut by_name: Vec<crate::mapping::dynamic_template::DynamicTemplate> = Vec::with_capacity(templates.len());
        for t in templates {
            match by_name.iter_mut().find(|e| e.name() == t.name()) {
                Some(slot) => *slot = t,
                None => by_name.push(t),
            }
        }
        self.dynamic_templates = Some(by_name);
    }

    /// MapperService.mergeBuilders for a MAPPING_UPDATE: `incoming` (a
    /// put-mapping body, Mapping::parse_put) merged into this mapping. The
    /// merge's own failures are thrown as they are, not wrapped.
    pub fn merge_update(&self, incoming: &Mapping) -> Result<Mapping, MergeError> {
        let limit = self.field_limits.total;
        // MapperService.doMerge: the update's own fields claim the
        // parse-time budget (ParseFieldLimits), a parse failure
        if incoming.declared_fields as i64 > limit {
            return Err(MergeError::Parse(MappingError::parse_iae(format!(
                "Failed to parse mapping: Limit of total fields [{limit}] has been exceeded"
            ))));
        }
        let mut merged = self.clone();
        let mut budget = Budget::new(limit - self.total_fields_count() as i64, limit);
        budget.nested = self.nested_paths().len() as u32;
        // MappingBuilder.mergeWith: the root object (its fullPath is the
        // type), then the root parameters given (RootObjectMapper), then
        // _meta, which an update replaces as a whole
        // RootObjectMapper.Builder.merge: the update's prefix_properties
        // join the mapping's, each facet it gives winning; the objects its
        // merge flattens add theirs
        for (path, pp) in &incoming.prefix_properties {
            crate::mapping::merge_prefix(&mut merged.prefix_properties, path, *pp);
        }
        merge_object(&mut merged.root, &incoming.root, "_doc", Dynamic::True, &mut budget, &mut merged.prefix_properties)?;
        if incoming.numeric_detection.is_some() {
            merged.numeric_detection = incoming.numeric_detection;
        }
        if incoming.date_detection.is_some() {
            merged.date_detection = incoming.date_detection;
        }
        // an update's dynamic templates replace the mapping's (merged by
        // name only for an INDEX_TEMPLATE merge)
        if incoming.dynamic_templates.is_some() {
            merged.dynamic_templates = incoming.dynamic_templates.clone();
        }
        // the runtime fields: null removes one, another replaces the one
        // of its name, a new one takes from the budget
        for name in &incoming.runtime_removed {
            merged.runtime.remove(name);
        }
        for (name, field) in &incoming.runtime {
            if !merged.runtime.contains_key(name) {
                budget.decrement(1)?;
            }
            merged.runtime.insert(name.clone(), field.clone());
        }
        merged.runtime_removed.clear();
        // the metadata mappers the update configures, in the order their
        // builders are registered
        let default_id_mode = merged.default_id_mode();
        let default_routing = (merged.default_routing_required(), merged.default_routing_doc_values());
        merge_metadata(&mut merged.metadata, &incoming.metadata, default_id_mode, default_routing)?;
        if incoming.meta.is_some() {
            merged.meta = incoming.meta.clone();
        }
        // the merged builders build (buildMappers), then MappingLookup
        crate::mapping::flatten_subobjects(&mut merged.root, Dynamic::True, &mut merged.prefix_properties).map_err(MergeError::Parse)?;
        merged.build();
        merged.check_passthrough_priorities().map_err(MergeError::Mapper)?;
        // MappingLookup: RuntimeField.collectFieldTypes
        crate::mapping::runtime::check_field_types(&merged.runtime).map_err(|(_, m)| MergeError::IllegalArgument(m))?;
        Ok(merged)
    }

    /// MapperService.mergeBuilders for an index without a mapping yet: the
    /// incoming mapping within the total fields budget (the limit of the
    /// index, which `incoming` carries), every failure wrapped.
    pub fn first_update(incoming: &Mapping) -> Result<Mapping, MergeError> {
        let limit = incoming.field_limits.total;
        // applyFieldsBudget: the builders merged into an empty one (the
        // root's children flattened first when it has subobjects false),
        // then built
        let mut built = incoming.clone();
        if built.root.subobjects_disabled() {
            let dynamic = built.root.dynamic.unwrap_or(Dynamic::True);
            crate::mapping::flatten_children(&mut built.root, dynamic, &mut built.prefix_properties).map_err(MergeError::Parse)?;
        }
        built.runtime_removed.clear();
        if (built.root.properties.values().map(total_fields).sum::<usize>() + built.runtime.len()) as i64 > limit {
            return Err(MergeError::Parse(MappingError::parse_iae(format!(
                "Failed to parse mapping: Limit of total fields [{limit}] has been exceeded"
            ))));
        }
        crate::mapping::flatten_subobjects(&mut built.root, Dynamic::True, &mut built.prefix_properties).map_err(MergeError::Parse)?;
        built.build();
        built.check_passthrough_priorities().map_err(MergeError::Mapper)?;
        Ok(built)
    }
}

/// MappingBuilder.mergeWith over the metadata mappers an update configures:
/// RoutingFieldMapper `required` and `doc_values` (not updateable), then
/// DataStreamTimestampFieldMapper `enabled` (false may become true), then
/// ProvidedIdFieldMapper `mode` (not updateable).
fn merge_metadata(
    existing: &mut crate::mapping::MetadataMappers,
    incoming: &crate::mapping::MetadataMappers,
    default_id_mode: crate::mapping::IdMode,
    (default_routing_required, default_routing_doc_values): (bool, bool),
) -> Result<(), MergeError> {
    let conflict = |mapper: &str, param: &str, from: bool, to: bool| {
        MergeError::IllegalArgument(format!(
            "Mapper for [{mapper}] conflicts with existing mapper:\n\tCannot update parameter [{param}] from [{from}] to [{to}]"
        ))
    };
    // an incoming builder with any parameter set merges whole: the
    // parameters it leaves out take their defaults (isConfigured, then
    // FieldMapper.Builder.merge)
    if incoming.routing_required.is_some() || incoming.routing_doc_values.is_some() {
        let from = existing.routing_required.unwrap_or(default_routing_required);
        let to = incoming.routing_required.unwrap_or(default_routing_required);
        if from != to {
            return Err(conflict("_routing", "required", from, to));
        }
        existing.routing_required = Some(to);
        let from = existing.routing_doc_values.unwrap_or(default_routing_doc_values);
        let to = incoming.routing_doc_values.unwrap_or(default_routing_doc_values);
        if from != to {
            return Err(conflict("_routing", "doc_values", from, to));
        }
        existing.routing_doc_values = Some(to);
    }
    // SourceFieldMapper's parameters: `enabled` may go from true to false
    // only (its merge validator), the includes and excludes not at all;
    // every conflict is reported (Conflicts.check); an incoming builder
    // without a configured parameter is not merged
    // `mode`, a no-op for this version's indices, still meets its merge
    // validator (previous == current || current != STORED) against the
    // existing mapper's value, which is null: `stored` is a conflict, whose
    // conflict serializer (v.toString()) throws on that null
    if incoming.source.as_ref().is_some_and(|p| p.stored_mode) {
        return Err(MergeError::NullPointer(
            "Cannot invoke \"org.elasticsearch.index.mapper.SourceFieldMapper$Mode.toString()\" because \"v\" is null".into(),
        ));
    }
    let configured = |p: &crate::mapping::SourceParams| p.enabled.is_some() || !p.includes.is_empty() || !p.excludes.is_empty();
    if let Some(to) = incoming.source.as_ref().filter(|p| configured(p)) {
        let from = existing.source.clone().unwrap_or_default();
        let mut conflicts = Vec::new();
        let (was, is) = (from.enabled.unwrap_or(true), to.enabled.unwrap_or(true));
        if was != is && !(was && !is) {
            conflicts.push(format!("Cannot update parameter [enabled] from [{was}] to [{is}]"));
        }
        // List.toString
        let list = |v: &[String]| format!("[{}]", v.join(", "));
        if from.includes != to.includes {
            conflicts.push(format!("Cannot update parameter [includes] from [{}] to [{}]", list(&from.includes), list(&to.includes)));
        }
        if from.excludes != to.excludes {
            conflicts.push(format!("Cannot update parameter [excludes] from [{}] to [{}]", list(&from.excludes), list(&to.excludes)));
        }
        if !conflicts.is_empty() {
            return Err(MergeError::IllegalArgument(format!(
                "Mapper for [_source] conflicts with existing mapper:\n\t{}",
                conflicts.join("\n\t")
            )));
        }
        existing.source = Some(to.clone());
    }
    if let Some(enabled) = incoming.data_stream_timestamp {
        let from = existing.data_stream_timestamp_enabled();
        if from && !enabled {
            return Err(conflict("_data_stream_timestamp", "enabled", from, enabled));
        }
        existing.data_stream_timestamp = Some(enabled);
    }
    // SizeFieldMapper: an updateable parameter, the given mapper's value
    // (its default when the mapper does not set it)
    if incoming.size.is_some() {
        existing.size = incoming.size;
    }
    if let Some(to) = incoming.id_mode {
        let from = existing.id_mode.unwrap_or(default_id_mode);
        if from != to {
            return Err(MergeError::IllegalArgument(format!(
                "Mapper for [_id] conflicts with existing mapper:\n\tCannot update parameter [mode] from [{}] to [{}]",
                from.name(),
                to.name()
            )));
        }
        existing.id_mode = Some(to);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping_source::mapping_source_bytes;
    use serde_json::json;

    fn mapping(v: serde_json::Value) -> Mapping {
        Mapping::parse_put(&v).unwrap()
    }

    fn merged(existing: serde_json::Value, update: serde_json::Value) -> Result<String, MergeError> {
        let m = mapping(existing).merge_update(&mapping(update))?;
        Ok(String::from_utf8(mapping_source_bytes(&m)).unwrap())
    }

    fn iae(existing: serde_json::Value, update: serde_json::Value) -> String {
        match merged(existing, update) {
            Err(MergeError::IllegalArgument(m)) => m,
            other => panic!("expected an IllegalArgumentException, got {other:?}"),
        }
    }

    #[test]
    fn the_id_mode_parses_serializes_and_is_not_updateable() {
        let columnar = json!({"_id": {"mode": "columnar"}, "properties": {"v": {"type": "long"}}});
        assert!(mapping(columnar.clone()).columnar_id());
        assert_eq!(
            merged(columnar.clone(), json!({"properties": {"w": {"type": "long"}}})).unwrap(),
            r#"{"_doc":{"_id":{"mode":"columnar"},"properties":{"v":{"type":"long"},"w":{"type":"long"}}}}"#
        );
        // the default mode is not serialized
        assert_eq!(merged(json!({"_id": {"mode": "document"}}), json!({})).unwrap(), r#"{"_doc":{}}"#);
        assert_eq!(
            iae(columnar, json!({"_id": {"mode": "document"}})),
            "Mapper for [_id] conflicts with existing mapper:\n\tCannot update parameter [mode] from [columnar] to [document]"
        );
        let e = Mapping::parse_put(&json!({"_id": {"mode": "Columnar"}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Unknown value [Columnar] for field [mode] - accepted values are [document, columnar]");
        let e = Mapping::parse_put(&json!({"_id": {"x": 1}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: unknown parameter [x] on metadata field [_id]");
        assert!(!mapping(json!({"_id": {"mode": null}})).columnar_id());
        // null sets the parameter, to its default
        assert!(iae(json!({"_id": {"mode": "columnar"}}), json!({"_id": {"mode": null}})).contains("from [columnar] to [document]"));
    }

    #[test]
    fn source_parameters_merge_and_serialize_like_es() {
        let filtered = json!({"_source": {"includes": ["a", "o.*"], "excludes": ["o.x"]}});
        assert_eq!(merged(filtered.clone(), json!({})).unwrap(), r#"{"_doc":{"_source":{"includes":["a","o.*"],"excludes":["o.x"]}}}"#);
        // the same parameters, or none configured, merge to no change
        assert!(merged(filtered.clone(), filtered.clone()).is_ok());
        assert_eq!(merged(filtered.clone(), json!({"_source": {}})).unwrap(), merged(filtered.clone(), json!({})).unwrap());
        // every conflict is listed
        assert_eq!(
            iae(filtered.clone(), json!({"_source": {"includes": ["b"]}})),
            "Mapper for [_source] conflicts with existing mapper:\n\tCannot update parameter [includes] from [[a, o.*]] to [[b]]\n\tCannot update parameter [excludes] from [[o.x]] to [[]]"
        );
        // enabled goes from true to false, never back
        assert_eq!(
            merged(json!({}), json!({"_source": {"enabled": false}})).unwrap(),
            r#"{"_doc":{"_source":{"enabled":false}}}"#
        );
        assert_eq!(
            iae(json!({"_source": {"enabled": false}}), json!({"_source": {"includes": ["a"]}})),
            "Mapper for [_source] conflicts with existing mapper:\n\tCannot update parameter [enabled] from [false] to [true]\n\tCannot update parameter [includes] from [[]] to [[a]]"
        );
        // an explicit enabled: true alone builds the default mapper
        let explicit = mapping(json!({"_source": {"enabled": true}}));
        assert!(explicit.source_params().is_none());
        assert_eq!(String::from_utf8(mapping_source_bytes(&explicit)).unwrap(), r#"{"_doc":{}}"#);
        let off = mapping(json!({"_source": {"enabled": false}}));
        assert!(!off.source_enabled() && !off.source_stored() && off.source_filter().is_none());
    }

    #[test]
    fn fields_merge_like_es() {
        // new fields and multi-fields are added, nothing is dropped
        assert_eq!(
            merged(
                json!({"properties": {"a": {"type": "text", "fields": {"r": {"type": "keyword"}}}}}),
                json!({"properties": {"a": {"type": "text", "fields": {"s": {"type": "keyword"}}}, "b": {"type": "long"}}})
            )
            .unwrap(),
            r#"{"_doc":{"properties":{"a":{"type":"text","fields":{"r":{"type":"keyword"},"s":{"type":"keyword"}}},"b":{"type":"long"}}}}"#
        );
        // updateable parameters take the incoming value, omitted ones reset
        assert_eq!(
            merged(
                json!({"properties": {"k": {"type": "keyword", "ignore_above": 5, "meta": {"a": "1"}}}}),
                json!({"properties": {"k": {"type": "keyword", "eager_global_ordinals": true}}})
            )
            .unwrap(),
            r#"{"_doc":{"properties":{"k":{"type":"keyword","eager_global_ordinals":true}}}}"#
        );
        // norms may only be switched off
        assert_eq!(
            merged(json!({"properties": {"k": {"type": "keyword", "norms": true}}}), json!({"properties": {"k": {"type": "keyword"}}}))
                .unwrap(),
            r#"{"_doc":{"properties":{"k":{"type":"keyword"}}}}"#
        );
        assert_eq!(
            iae(json!({"properties": {"t": {"type": "text", "norms": false}}}), json!({"properties": {"t": {"type": "text"}}})),
            "Mapper for [t] conflicts with existing mapper:\n\tCannot update parameter [norms] from [false] to [true]"
        );
    }

    /// A floating-point null_value: parsed in the field's type, written
    /// with Double.toString or Float.toString, not updateable (as
    /// Elasticsearch 9.6.0 answers).
    #[test]
    fn floating_null_values() {
        assert_eq!(
            merged(
                json!({"properties": {"d": {"type": "double", "null_value": 1e20}, "f": {"type": "float", "null_value": 0.1},
                    "h": {"type": "half_float", "null_value": 0.1}, "h2": {"type": "half_float", "null_value": "2.5"}}}),
                json!({"properties": {"f": {"type": "float", "null_value": 0.1}}})
            )
            .unwrap(),
            r#"{"_doc":{"properties":{"d":{"type":"double","null_value":1.0E20},"f":{"type":"float","null_value":0.1},"h":{"type":"half_float","null_value":0.099975586},"h2":{"type":"half_float","null_value":2.5}}}}"#
        );
        assert_eq!(
            iae(json!({"properties": {"f": {"type": "float", "null_value": 0.1}}}), json!({"properties": {"f": {"type": "float", "null_value": 0.2}}})),
            "Mapper for [f] conflicts with existing mapper:\n\tCannot update parameter [null_value] from [0.1] to [0.2]"
        );
        assert_eq!(
            iae(json!({"properties": {"d": {"type": "double", "null_value": 1e20}}}), json!({"properties": {"d": {"type": "double"}}})),
            "Mapper for [d] conflicts with existing mapper:\n\tCannot update parameter [null_value] from [1.0E20] to [null]"
        );
    }

    #[test]
    fn conflicts_print_like_es() {
        assert_eq!(
            iae(
                json!({"properties": {"a": {"type": "long", "index": false, "store": true, "null_value": 3, "doc_values": false}}}),
                json!({"properties": {"a": {"type": "long"}}})
            ),
            "Mapper for [a] conflicts with existing mapper:\n\tCannot update parameter [index] from [false] to [true]\n\t\
             Cannot update parameter [doc_values] from [Values[enabled=false, cardinality=low, multiValue=true, nullability=true, onFailure=fail]] \
             to [Values[enabled=true, cardinality=low, multiValue=true, nullability=true, onFailure=fail]]\n\t\
             Cannot update parameter [store] from [true] to [false]\n\tCannot update parameter [null_value] from [3] to [null]"
        );
        assert_eq!(
            iae(json!({"properties": {"a": {"type": "keyword", "null_value": "null"}}}), json!({"properties": {"a": {"type": "keyword"}}})),
            "Mapper for [a] conflicts with existing mapper:\n\tCannot update parameter [null_value] from [null] to [null]"
        );
        assert_eq!(
            iae(
                json!({"properties": {"a": {"type": "date", "format": "yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis"}}}),
                json!({"properties": {"a": {"type": "date", "locale": ""}}})
            ),
            "Mapper for [a] conflicts with existing mapper:\n\tCannot update parameter [format] from [yyyy/MM/dd HH:mm:ss||yyyy/MM/dd||epoch_millis] \
             to [strict_date_optional_time||epoch_millis]\n\tCannot update parameter [locale] from [en] to []"
        );
        assert_eq!(
            iae(json!({"properties": {"a": {"type": "keyword"}}}), json!({"properties": {"a": {"type": "long"}}})),
            "mapper [a] cannot be changed from type [keyword] to [long]"
        );
        // a multi-field's failure comes before its parent's conflicts
        assert_eq!(
            iae(
                json!({"properties": {"a": {"type": "keyword", "index": false, "fields": {"r": {"type": "long"}}}}}),
                json!({"properties": {"a": {"type": "keyword", "fields": {"r": {"type": "keyword"}}}}})
            ),
            "mapper [a.r] cannot be changed from type [long] to [keyword]"
        );
    }

    #[test]
    fn objects_merge_like_es() {
        assert_eq!(
            iae(json!({"properties": {"a": {"type": "keyword"}}}), json!({"properties": {"a": {"properties": {"b": {"type": "long"}}}}})),
            "can't merge a non object mapping [a] with an object mapping"
        );
        assert_eq!(
            iae(json!({"properties": {"a": {"properties": {"b": {"type": "long"}}}}}), json!({"properties": {"a": {"type": "keyword"}}})),
            "can't merge a non object mapping [a] with an object mapping"
        );
        match merged(json!({"properties": {"o": {"type": "object", "enabled": false}}}), json!({"properties": {"o": {"type": "object", "enabled": true}}})) {
            Err(MergeError::Mapper(m)) => assert_eq!(m, "the [enabled] parameter can't be updated for the object mapping [o]"),
            other => panic!("{other:?}"),
        }
        match merged(json!({"enabled": false}), json!({"enabled": true})) {
            Err(MergeError::Mapper(m)) => assert_eq!(m, "the [enabled] parameter can't be updated for the object mapping [_doc]"),
            other => panic!("{other:?}"),
        }
        // enabled is checked only when given; dynamic and the root
        // parameters are taken when given; _meta is replaced
        assert_eq!(
            merged(
                json!({"dynamic": "strict", "date_detection": false, "_meta": {"x": 1}, "properties": {"o": {"enabled": false}}}),
                json!({"numeric_detection": true, "_meta": {"y": 2}, "properties": {"o": {"type": "object"}, "p.q": {"type": "long"}}})
            )
            .unwrap(),
            r#"{"_doc":{"dynamic":"strict","_meta":{"y":2},"date_detection":false,"numeric_detection":true,"properties":{"o":{"type":"object","enabled":false},"p":{"properties":{"q":{"type":"long"}}}}}}"#
        );
    }

    #[test]
    fn siblings_merge_in_hash_map_order() {
        // "aa", "bb" and "cc" share a bucket: insertion order decides
        assert_eq!(
            iae(
                json!({"properties": {"aa": {"type": "keyword"}, "bb": {"type": "long"}, "cc": {"type": "long"}}}),
                json!({"properties": {"cc": {"type": "keyword"}, "bb": {"type": "keyword"}, "aa": {"type": "long"}}})
            ),
            "mapper [cc] cannot be changed from type [long] to [keyword]"
        );
        assert_eq!(
            iae(
                json!({"properties": {"a": {"type": "keyword"}, "b": {"type": "long"}}}),
                json!({"properties": {"b": {"type": "keyword"}, "a": {"type": "long"}}})
            ),
            "mapper [a] cannot be changed from type [keyword] to [long]"
        );
    }

    #[test]
    fn total_fields_budget() {
        let props: serde_json::Map<String, serde_json::Value> =
            (0..999).map(|i| (format!("f{i}"), json!({"type": "keyword"}))).collect();
        let existing = mapping(json!({ "properties": props }));
        assert!(existing.merge_update(&mapping(json!({"properties": {"x": {"type": "long"}}}))).is_ok());
        match existing.merge_update(&mapping(json!({"properties": {"x": {"type": "long", "fields": {"y": {"type": "keyword"}}}}}))) {
            Err(MergeError::IllegalArgument(m)) => assert_eq!(m, "Limit of total fields [1000] has been exceeded"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn put_bodies() {
        // the first key `_doc` is the mapping; others after it are dropped
        let m = Mapping::parse_put(&json!({"_doc": {"properties": {"a": {"type": "keyword"}}}, "x": 1})).unwrap();
        assert!(m.lookup("a").is_some());
        // not an object: an empty map
        assert_eq!(Mapping::parse_put(&json!([1])).unwrap().total_fields_count(), 0);
        let e = Mapping::parse_put(&json!({"_doc": 5})).unwrap_err();
        assert_eq!(e.cause_type, "class_cast_exception");
        let e = Mapping::parse_put(&json!({"_doc": null})).unwrap_err();
        assert_eq!(e.cause_type, "null_pointer_exception");
        let e = Mapping::parse_put(&json!({"x": 1, "_doc": {}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Root mapping definition has unsupported parameters:  [x : 1] [_doc : {}]");
    }

    #[test]
    fn field_aliases_merge_only_with_aliases() {
        let fields = json!({"properties": {"k": {"type": "keyword"}, "n": {"type": "long"}, "a": {"type": "alias", "path": "k"}}});
        assert_eq!(
            merged(fields.clone(), json!({"properties": {"a": {"type": "alias", "path": "n"}}})).unwrap(),
            r#"{"_doc":{"properties":{"a":{"type":"alias","path":"n"},"k":{"type":"keyword"},"n":{"type":"long"}}}}"#
        );
        let not_alias = "Cannot merge a field alias mapping [a] with a mapping that is not for a field alias.";
        assert_eq!(iae(fields.clone(), json!({"properties": {"a": {"type": "keyword"}}})), not_alias);
        assert_eq!(iae(fields.clone(), json!({"properties": {"a": {"properties": {"x": {"type": "long"}}}}})), not_alias);
        assert_eq!(
            iae(fields, json!({"properties": {"k": {"type": "alias", "path": "n"}}})),
            "mapper [k] cannot be changed from type [keyword] to [Builder]"
        );
    }
}
