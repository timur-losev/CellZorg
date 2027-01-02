// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/{RankFeatureFieldMapper,
//     RankFeaturesFieldMapper}.java (fielddataBuilder)
//   modules/mapper-extras/src/main/java/org/elasticsearch/index/mapper/extras/MatchOnlyTextFieldMapper.java
//     (fielddataBuilder)
//   server/src/main/java/org/elasticsearch/index/IndexSortConfig.java (incl. IndexSortConfigDefaults.getSortDefault)
//   server/src/main/java/org/elasticsearch/index/mapper/SliceIdFieldMapper.java (fielddataBuilder)
//   server/src/main/java/org/elasticsearch/index/IndexVersions.java (LOGSB_OPTIONAL_SORTING_ON_HOST_NAME and its backport)
//   server/src/main/java/org/elasticsearch/index/fielddata/IndexNumericFieldData.java (indexSort)
//   server/src/main/java/org/elasticsearch/index/fielddata/IndexFieldData.java (missingObject)
//   server/src/main/java/org/elasticsearch/index/fielddata/fieldcomparator/LongValuesComparatorSource.java (missingObject)
//   server/src/main/java/org/elasticsearch/index/fielddata/plain/SortedSetOrdinalsIndexFieldData.java
//   server/src/main/java/org/elasticsearch/index/fielddata/plain/SortedOrdinalsIndexFieldData.java (sortField)
//   server/src/main/java/org/elasticsearch/index/fielddata/plain/BytesBinaryIndexFieldData.java (indexSort)
//   server/src/main/java/org/elasticsearch/index/mapper/IpFieldMapper.java (IpFieldType.binaryFormat)
//   server/src/main/java/org/elasticsearch/index/mapper/flattened/FlattenedFieldMapper.java
//     (RootFlattenedFieldType.fielddataBuilder: BytesBinaryIndexFieldData)
//   server/src/main/java/org/elasticsearch/index/mapper/TimeSeriesIdFieldMapper.java (fielddataBuilder)
//   server/src/main/java/org/elasticsearch/index/mapper/DocumentMapper.java (validate: nested, runtime fields shadowing a sort field)
//   server/src/main/java/org/elasticsearch/index/engine/InternalEngine.java (setParentField)
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java (getAsList)
//   server/src/main/java/org/elasticsearch/search/MultiValueMode.java, search/sort/SortOrder.java
//   server/src/main/java/org/elasticsearch/index/mapper/vectors/SparseVectorFieldMapper.java (fielddataBuilder: the refusal)
//
// The index.sort.* settings and the Lucene index sort they build from an
// index's mapping. The per-field failures of fields this node does not map
// (alias, runtime, scaled_float, ...) never arise: such mappings are
// refused before the sort is built.

use core_codec_lucene::index_sort::{
    BinarySubclass, NumericMissing, NumericSelector, NumericType, PlainKind, SetSelector, SortField, StringMissing,
};
use es_data::mapping::{FloatType, LeafKind, Mapping, NumberType};

use crate::errors::EsException;

pub const INDEX_SORT_FIELD: &str = "index.sort.field";
pub const INDEX_SORT_ORDER: &str = "index.sort.order";
pub const INDEX_SORT_MODE: &str = "index.sort.mode";
pub const INDEX_SORT_MISSING: &str = "index.sort.missing";
/// The index sort settings (final: fixed at index creation).
pub const SORT_SETTINGS: [&str; 4] = [INDEX_SORT_FIELD, INDEX_SORT_ORDER, INDEX_SORT_MODE, INDEX_SORT_MISSING];

/// Engine.ROOT_DOC_FIELD_NAME: the parent field of a sorted index's
/// writer, set for indices created on or after INDEX_SORTING_ON_NESTED.
pub const ROOT_DOC_FIELD_NAME: &str = "__root_doc_for_nested";

/// A setting's value as the settings hold it.
#[derive(Clone, Copy, Debug)]
pub enum RawSetting<'a> {
    Str(&'a str),
    List(&'a [String]),
}

/// One sort of the index, as IndexSortConfig.FieldSortSpec holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub field: String,
    /// order desc
    pub reverse: bool,
    /// mode max (else min)
    pub max: bool,
    /// missing _first (else _last)
    pub missing_first: bool,
}

/// String.split(","): trailing empty strings are dropped.
fn java_split_comma(s: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split(',').collect();
    while parts.last() == Some(&"") {
        parts.pop();
    }
    parts
}

/// Settings.getAsList(key, null): a list as given, a string split at its
/// commas and trimmed; None when absent, or a string with no part.
pub(crate) fn get_as_list(v: Option<RawSetting>) -> Option<Vec<String>> {
    match v? {
        RawSetting::List(l) => Some(l.to_vec()),
        RawSetting::Str(s) => {
            // Strings.splitStringByCommaToArray: an empty string has none
            let parts: Vec<String> =
                if s.is_empty() { Vec::new() } else { java_split_comma(s).iter().map(|p| p.trim().to_string()).collect() };
            (!parts.is_empty()).then_some(parts)
        }
    }
}

/// IndexSortConfig.parseOrderMode (SortOrder.fromString): true = desc.
fn parse_order(value: &str) -> Result<bool, EsException> {
    match value.to_uppercase().as_str() {
        "ASC" => Ok(false),
        "DESC" => Ok(true),
        _ => Err(EsException::illegal_argument(format!("Illegal sort order:{value}"))),
    }
}

/// IndexSortConfig.parseMultiValueMode: true = MAX.
fn parse_mode(value: &str) -> Result<bool, EsException> {
    // MultiValueMode.fromString
    let mode = value.to_uppercase();
    match mode.as_str() {
        "MAX" => Ok(true),
        "MIN" => Ok(false),
        "SUM" | "AVG" | "MEDIAN" => {
            Err(EsException::illegal_argument(format!("Illegal index sort mode:[{mode}], must be one of [MAX, MIN]")))
        }
        _ => Err(EsException::illegal_argument(format!("Illegal sort mode: {value}"))),
    }
}

/// IndexSortConfig.validateMissingValue: true = _first.
fn parse_missing(value: &str) -> Result<bool, EsException> {
    match value {
        "_last" => Ok(false),
        "_first" => Ok(true),
        _ => Err(EsException::illegal_argument(format!("Illegal missing value:[{value}], must be one of [_last, _first]"))),
    }
}

/// The index sort setting `key` read with its parser, as
/// IndexScopedSettings.validate reads each setting given.
pub fn validate_sort_setting(key: &str, raw: RawSetting) -> Result<(), EsException> {
    let values = get_as_list(Some(raw)).unwrap_or_default();
    for v in &values {
        match key {
            INDEX_SORT_ORDER => {
                parse_order(v)?;
            }
            INDEX_SORT_MODE => {
                parse_mode(v)?;
            }
            INDEX_SORT_MISSING => {
                parse_missing(v)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Java's List.toString.
fn list_text<T: AsRef<str>>(items: &[T]) -> String {
    format!("[{}]", items.iter().map(AsRef::as_ref).collect::<Vec<_>>().join(", "))
}

/// The index's sort (IndexSettings reading index.mode, whose validator
/// reads the sort defaults, then the IndexSortConfig constructor) from
/// settings whose sort settings each parsed. Empty: no index sort.
pub fn sort_specs<'a>(get: &dyn Fn(&str) -> Option<RawSetting<'a>>) -> Result<Vec<SortSpec>, EsException> {
    let slice_enabled = matches!(get(crate::settings::INDEX_SLICE_ENABLED), Some(RawSetting::Str("true")));
    // validateSortSettings: a slice-enabled index's sort names none of the
    // fields the slice occupies
    if slice_enabled {
        let reserved = |f: &str| {
            f == "_routing"
                || f == es_data::slice::FIELD_NAME
                || f == es_data::slice::SLICE_KEY_FIELD_NAME
                || f == es_data::slice::SLICE_HASH_FIELD_NAME
        };
        if get_as_list(get(INDEX_SORT_FIELD)).unwrap_or_default().iter().any(|f| reserved(f)) {
            return Err(EsException::illegal_argument(format!(
                "setting [{INDEX_SORT_FIELD}] must not contain [_routing], [{}], [{}] or [{}] when [{}] is true",
                es_data::slice::FIELD_NAME,
                es_data::slice::SLICE_KEY_FIELD_NAME,
                es_data::slice::SLICE_HASH_FIELD_NAME,
                crate::settings::INDEX_SLICE_ENABLED
            )));
        }
    }
    let mut specs = configured_sort_specs(get)?;
    // prependSliceKeySort: the slice key first, ascending, MIN, missing
    // (tombstones) last
    if slice_enabled {
        let key = SortSpec { field: es_data::slice::SLICE_KEY_FIELD_NAME.into(), reverse: false, max: false, missing_first: false };
        specs.insert(0, key);
    }
    Ok(specs)
}

/// sort_specs without the slice key: the sort the settings configure (or
/// the index mode's default).
fn configured_sort_specs<'a>(get: &dyn Fn(&str) -> Option<RawSetting<'a>>) -> Result<Vec<SortSpec>, EsException> {
    let field_given = get(INDEX_SORT_FIELD).is_some();
    let mode_text = match get(crate::settings::INDEX_MODE) {
        Some(RawSetting::Str(m)) => Some(m),
        _ => None,
    };
    let mode_is = |name: &str| mode_text.is_some_and(|m| m.eq_ignore_ascii_case(name));
    // IndexSortConfig.getSortDefault: a time_series index sorts by
    // TIME_SERIES_SORT, the defaults of all four settings (given ones must
    // equal them: IndexMode.TIME_SERIES.validateWithOtherSettings)
    if mode_is("time_series") && !field_given {
        return Ok(vec![
            SortSpec { field: es_data::document::TSID_FIELD.into(), reverse: false, max: false, missing_first: false },
            SortSpec { field: es_data::document::TIMESTAMP_FIELD.into(), reverse: true, max: true, missing_first: false },
        ]);
    }
    // a logsdb index without index.sort.field sorts by its mode's default
    // (validateSortSettings first: the other sort settings need the field)
    if (mode_is("logsdb") || mode_is("logsdb_columnar")) && !field_given {
        for key in [INDEX_SORT_ORDER, INDEX_SORT_MODE, INDEX_SORT_MISSING] {
            if get(key).is_some() {
                return Err(EsException::illegal_argument(format!(
                    "setting [{key}] requires [{INDEX_SORT_FIELD}] to be configured"
                )));
            }
        }
        return Ok(logsdb_default_sort(get));
    }
    let fields = get_as_list(get(INDEX_SORT_FIELD)).unwrap_or_default();
    let orders_given = get_as_list(get(INDEX_SORT_ORDER));
    // getDefaultSortMode walks the fields against the orders given
    // (IndexOutOfBounds when fewer), under the index.mode validator
    if get(INDEX_SORT_MODE).is_none() && field_given {
        if let Some(orders) = &orders_given {
            if orders.len() < fields.len() {
                // the first index past the orders, failing as the list
                // holding them fails: a list given is immutable
                // (ImmutableCollections.List12 for one or two elements,
                // ListN otherwise), a string's parts an ArrayList
                let n = orders.len();
                let (error_type, reason) = match get(INDEX_SORT_ORDER) {
                    Some(RawSetting::List(_)) if (1..=2).contains(&n) => {
                        ("index_out_of_bounds_exception", format!("Index: {n} Size: {n}"))
                    }
                    Some(RawSetting::List(_)) => ("array_index_out_of_bounds_exception", format!("Index {n} out of bounds for length {n}")),
                    _ => ("index_out_of_bounds_exception", format!("Index {n} out of bounds for length {n}")),
                };
                // the index.mode validator reads the sort settings: the
                // mode's value as given, else its default
                let mode = mode_text.unwrap_or("standard");
                return Err(EsException::illegal_argument(format!("Failed to parse value [{mode}] for setting [index.mode]"))
                    .with_cause(EsException::java(error_type, reason)));
            }
        }
    }
    // validateSortSettings
    if !field_given {
        for key in [INDEX_SORT_ORDER, INDEX_SORT_MODE, INDEX_SORT_MISSING] {
            if get(key).is_some() {
                return Err(EsException::illegal_argument(format!(
                    "setting [{key}] requires [{INDEX_SORT_FIELD}] to be configured"
                )));
            }
        }
    }
    let orders: Vec<bool> = match &orders_given {
        Some(o) => o.iter().map(|v| parse_order(v)).collect::<Result<_, _>>()?,
        None => vec![false; fields.len()],
    };
    let mismatch = |key: &str, text: String| {
        EsException::illegal_argument(format!("{INDEX_SORT_FIELD}:{} {key}:{text}, size mismatch", list_text(&fields)))
    };
    if orders.len() != fields.len() {
        let names: Vec<&str> = orders.iter().map(|d| if *d { "desc" } else { "asc" }).collect();
        return Err(mismatch(INDEX_SORT_ORDER, list_text(&names)));
    }
    let modes: Vec<bool> = match get_as_list(get(INDEX_SORT_MODE)) {
        Some(m) => m.iter().map(|v| parse_mode(v)).collect::<Result<_, _>>()?,
        // getDefaultSortMode: max where the order given reads exactly "desc"
        None => (0..fields.len()).map(|i| orders_given.as_ref().is_some_and(|o| o[i] == "desc")).collect(),
    };
    if modes.len() != fields.len() {
        let names: Vec<&str> = modes.iter().map(|m| if *m { "MAX" } else { "MIN" }).collect();
        return Err(mismatch(INDEX_SORT_MODE, list_text(&names)));
    }
    let missing_text = get_as_list(get(INDEX_SORT_MISSING)).unwrap_or_else(|| vec!["_last".to_string(); fields.len()]);
    if missing_text.len() != fields.len() {
        return Err(mismatch(INDEX_SORT_MISSING, list_text(&missing_text)));
    }
    let missing: Vec<bool> = missing_text.iter().map(|v| parse_missing(v)).collect::<Result<_, _>>()?;
    Ok(fields
        .into_iter()
        .enumerate()
        .map(|(i, field)| SortSpec { field, reverse: orders[i], max: modes[i], missing_first: missing[i] })
        .collect())
}

/// IndexVersions.LOGSB_OPTIONAL_SORTING_ON_HOST_NAME
const LOGSB_OPTIONAL_SORTING_ON_HOST_NAME: i32 = 9_006_000;
/// IndexVersions.LOGSB_OPTIONAL_SORTING_ON_HOST_NAME_BACKPORT
const LOGSB_OPTIONAL_SORTING_ON_HOST_NAME_BACKPORT: i32 = 8_525_000;
/// IndexVersions.UPGRADE_TO_LUCENE_10_0_0
const UPGRADE_TO_LUCENE_10_0_0: i32 = 9_000_000;
/// IndexSettings.LOGSDB_SORT_ON_HOST_NAME (private)
pub const INDEX_LOGSDB_SORT_ON_HOST_NAME: &str = "index.logsdb.sort_on_host_name";
/// IndexSettings.LOGSDB_SORT_ON_MESSAGE_TEMPLATE (private)
pub const INDEX_LOGSDB_SORT_ON_MESSAGE_TEMPLATE: &str = "index.logsdb.sort_on_message_template";

/// IndexSortConfigDefaults.getSortDefault for a logsdb or logsdb_columnar
/// index: TIMESTAMP_SORT (@timestamp descending), preceded by host.name
/// and message.template_id (ascending) as the private
/// index.logsdb.sort_on_host_name and sort_on_message_template say (they
/// come from a settings provider; this node never sets them); an index
/// created before optional host name sorting sorts by
/// HOSTNAME_TIMESTAMP_BWC_SORT (both ascending).
fn logsdb_default_sort<'a>(get: &dyn Fn(&str) -> Option<RawSetting<'a>>) -> Vec<SortSpec> {
    let created = match get("index.version.created") {
        Some(RawSetting::Str(v)) => v.parse::<i32>().unwrap_or(es_codec::index_metadata::INDEX_VERSION_CURRENT),
        _ => es_codec::index_metadata::INDEX_VERSION_CURRENT,
    };
    let spec = |field: &str, desc: bool| SortSpec { field: field.into(), reverse: desc, max: desc, missing_first: false };
    let optional = created >= LOGSB_OPTIONAL_SORTING_ON_HOST_NAME
        || (LOGSB_OPTIONAL_SORTING_ON_HOST_NAME_BACKPORT..UPGRADE_TO_LUCENE_10_0_0).contains(&created);
    if !optional {
        return vec![spec(es_data::mapping::HOST_NAME_FIELD, false), spec(es_data::document::TIMESTAMP_FIELD, false)];
    }
    // Settings.getAsBoolean(key, false)
    let flag = |key: &str| matches!(get(key), Some(RawSetting::Str(v)) if v == "true");
    let mut specs = Vec::new();
    if flag(INDEX_LOGSDB_SORT_ON_HOST_NAME) {
        specs.push(spec(es_data::mapping::HOST_NAME_FIELD, false));
    }
    if flag(INDEX_LOGSDB_SORT_ON_MESSAGE_TEMPLATE) {
        specs.push(spec("message.template_id", false));
    }
    specs.push(spec(es_data::document::TIMESTAMP_FIELD, true));
    specs
}

/// DocumentMapper.validate for a sorted index: no sort field may be (or
/// sit under) a nested object.
pub fn validate_sort_mapping(specs: &[SortSpec], mapping: &Mapping) -> Result<(), EsException> {
    if specs.is_empty() || mapping.nested_paths().is_empty() {
        return Ok(());
    }
    for s in specs {
        let parent = match mapping.nested_object(&s.field) {
            Some(n) => Some(n.full_path.as_str()),
            None => mapping.nested_parent(&s.field),
        };
        if let Some(parent) = parent {
            return Err(EsException::illegal_argument(format!(
                "cannot apply index sort to field [{}] under nested object [{parent}]",
                s.field
            )));
        }
    }
    Ok(())
}

/// DocumentMapper.validate: no runtime field type may shadow a sort field
/// (the runtime fields in the order their HashMap holds them).
pub fn validate_runtime_shadowing(specs: &[SortSpec], mapping: &Mapping) -> Result<(), EsException> {
    if specs.is_empty() || mapping.runtime.is_empty() {
        return Ok(());
    }
    let names: Vec<&str> = mapping.runtime.keys().map(String::as_str).collect();
    for i in core_codec_lucene::java_hash::hash_map_order(&names) {
        for name in mapping.runtime[names[i]].field_type_names() {
            if specs.iter().any(|s| s.field == name) {
                return Err(EsException::new(
                    "mapper_parsing_exception",
                    format!("runtime field [{name}] shadows an index sort field, which would prevent shards from being allocated"),
                    400,
                ));
            }
        }
    }
    Ok(())
}

fn docvalues_not_found(field: &str, cause: String) -> EsException {
    EsException::illegal_argument(format!("docvalues not found for index sort field:[{field}]"))
        .with_cause(EsException::illegal_argument(cause))
}

fn invalid_sort_field(field: &str) -> EsException {
    EsException::illegal_argument(format!("invalid index sort field:[{field}]"))
}

/// IndexSortConfig.buildIndexSort for the index `index` with this mapping.
/// `empty_lookup`: the index is created with no mapping, and its lookup
/// (MappingLookup.EMPTY) has no field, a metadata field's neither.
pub fn build_index_sort(specs: &[SortSpec], mapping: &Mapping, index: &str, empty_lookup: bool) -> Result<Vec<SortField>, EsException> {
    let mut sort = Vec::with_capacity(specs.len());
    for s in specs {
        let field = s.field.as_str();
        // the _tsid of a time_series index, the _slice_key of a
        // slice-enabled one: SortedOrdinalsIndexFieldData.sortField, a
        // plain STRING sort
        if (field == es_data::document::TSID_FIELD && mapping.time_series.is_some())
            || (field == es_data::slice::SLICE_KEY_FIELD_NAME && mapping.slice_enabled)
        {
            let last = !s.missing_first ^ s.reverse;
            sort.push(SortField::Plain {
                field: field.to_string(),
                kind: PlainKind::String(Some(if last { StringMissing::Last } else { StringMissing::First })),
                reverse: s.reverse,
            });
            continue;
        }
        let Some(ft) = mapping.lookup(field) else {
            if empty_lookup {
                return Err(EsException::illegal_argument(format!("unknown index sort field:[{field}]")));
            }
            return Err(metadata_field_failure(field, mapping.slice_enabled));
        };
        // MappedFieldType.failIfNoDocValues, under fielddataBuilder
        let no_doc_values = || {
            docvalues_not_found(
                field,
                format!(
                    "Can't load fielddata on [{field}] because fielddata is unsupported on fields of type [{}]. Use doc values instead.",
                    ft.kind.type_name()
                ),
            )
        };
        let numeric = |numeric_type: NumericType| {
            // XFieldComparatorSource.missingObject
            let min = s.missing_first ^ s.reverse;
            let missing = match numeric_type {
                NumericType::Int => NumericMissing::Int(if min { i32::MIN } else { i32::MAX }),
                NumericType::Long => NumericMissing::Long(if min { i64::MIN } else { i64::MAX }),
                NumericType::Float => NumericMissing::Float(if min { f32::NEG_INFINITY } else { f32::INFINITY }),
                NumericType::Double => NumericMissing::Double(if min { f64::NEG_INFINITY } else { f64::INFINITY }),
            };
            SortField::SortedNumeric {
                field: field.to_string(),
                numeric_type,
                reverse: s.reverse,
                selector: if s.max { NumericSelector::Max } else { NumericSelector::Min },
                missing: Some(missing),
            }
        };
        let sort_field = match &ft.kind {
            LeafKind::Text { .. } if ft.echo.fielddata => return Err(invalid_sort_field(field)),
            LeafKind::Text { .. } => {
                return Err(docvalues_not_found(
                    field,
                    format!(
                        "Fielddata is disabled on [{field}] in [{index}]. Text fields are not optimised for operations that \
                         require per-document field data like aggregations and sorting, so these operations are disabled by \
                         default. Please use a keyword field instead. Alternatively, set fielddata=true on [{field}] in order \
                         to load field data by uninverting the inverted index. Note that this can use significant memory."
                    ),
                ))
            }
            // MatchOnlyTextFieldType.fielddataBuilder (no doc values here)
            LeafKind::MatchOnlyText => {
                return Err(docvalues_not_found(field, "match_only_text fields do not support sorting and aggregations".into()))
            }
            // SearchAsYouTypeFieldType: MappedFieldType.fielddataBuilder
            LeafKind::SearchAsYouType { .. } => return Err(no_doc_values()),
            _ if !ft.doc_values && !matches!(ft.kind, LeafKind::DenseVector(_)) => return Err(no_doc_values()),
            // RootFlattenedFieldType.fielddataBuilder: the root's own doc
            // values, which only an indexed field writes (otherwise
            // RootFlattenedFromKeyedFieldData reads the keyed ones)
            LeafKind::Flattened(_) if !ft.index => {
                return Err(EsException::not_supported(format!(
                    "sorting an index on field [{field}] of type [flattened] without [index] is not supported yet"
                )))
            }
            // BytesBinaryIndexFieldData of the root's binary doc values
            LeafKind::Flattened(_) if mapping.flattened_layout(ft).is_some_and(|l| l.binary) => {
                return Err(EsException::not_supported(format!(
                    "sorting an index on field [{field}] of type [flattened] with binary doc values is not supported yet"
                )))
            }
            // BytesBinaryIndexFieldData.indexSort (sortFieldForFormat):
            // the binary doc values of a strictly columnar index's keyword
            // and ip fields, the raw bytes a plain BinarySortField when
            // the framing holds one value alone
            LeafKind::Keyword { .. } | LeafKind::Ip { .. } if ft.columnar_string().or(ft.binary_ip()).is_some() => {
                use es_codec::binary_sort_field::{params, BinaryDocValuesFormat, PROVIDER_NAME};
                let format = match (ft.columnar_string(), ft.binary_ip()) {
                    (Some(true), _) => BinaryDocValuesFormat::Plain,
                    (Some(false), _) => BinaryDocValuesFormat::ColumnarPayload,
                    // IpFieldType.binaryFormat: array order with the
                    // columnar offsets of a multi-valued field
                    (_, Some(false)) => BinaryDocValuesFormat::ArrayOrderInlineNull,
                    _ => BinaryDocValuesFormat::SeparateCount,
                };
                let subclass = (format != BinaryDocValuesFormat::Plain).then(|| BinarySubclass {
                    provider: PROVIDER_NAME.to_string(),
                    params: params(s.max, format),
                });
                SortField::Binary {
                    field: field.to_string(),
                    reverse: s.reverse,
                    missing: Some(if !s.missing_first ^ s.reverse { StringMissing::Last } else { StringMissing::First }),
                    subclass,
                }
            }
            LeafKind::Keyword { .. } | LeafKind::Ip { .. } | LeafKind::Flattened(_) => SortField::SortedSet {
                field: field.to_string(),
                reverse: s.reverse,
                selector: if s.max { SetSelector::Max } else { SetSelector::Min },
                // SortedSetOrdinalsIndexFieldData.sortField
                missing: Some(if !s.missing_first ^ s.reverse { StringMissing::Last } else { StringMissing::First }),
            },
            // integer sorts are INT for indices created on or after
            // INDEX_INT_SORT_INT_TYPE
            LeafKind::Number { ty: NumberType::Long, .. } => numeric(NumericType::Long),
            // Murmur3FieldType: SortedNumericIndexFieldData of NumericType.LONG
            LeafKind::Murmur3 => numeric(NumericType::Long),
            // TokenCountFieldType: NumberFieldType's INTEGER field data
            LeafKind::Number { .. } | LeafKind::TokenCount(_) => numeric(NumericType::Int),
            // LongValuesComparatorSource.missingObject: a date_nanos sort
            // puts missing values at 0 or DateUtils.MAX_NANOSECOND (which
            // is Long.MAX_VALUE), never before the epoch
            LeafKind::Date { resolution: es_data::date::Resolution::Nanoseconds, .. } => {
                let mut f = numeric(NumericType::Long);
                if let SortField::SortedNumeric { missing: Some(NumericMissing::Long(m)), .. } = &mut f {
                    if *m == i64::MIN {
                        *m = 0;
                    }
                }
                f
            }
            LeafKind::Date { .. } | LeafKind::Boolean { .. } => numeric(NumericType::Long),
            LeafKind::FloatingPoint { ty: FloatType::Float, .. } => numeric(NumericType::Float),
            LeafKind::FloatingPoint { ty: FloatType::Double, .. } => numeric(NumericType::Double),
            // a custom comparator source: Lucene has no IndexSorter for it
            // (ScaledFloatIndexFieldData.sortRequiresCustomComparator too)
            LeafKind::FloatingPoint { ty: FloatType::HalfFloat, .. } | LeafKind::ScaledFloat(_) => {
                return Err(invalid_sort_field(field))
            }
            LeafKind::GeoPoint { .. } => {
                return Err(EsException::illegal_argument(
                    "can't sort on geo_point or point field without using specific sorting feature, like geo_distance",
                ))
            }
            // RangeFieldType.fielddataBuilder's sortField
            LeafKind::Range { .. } => {
                return Err(EsException::illegal_argument(format!("Sorting by range field [{field}] is not supported")))
            }
            LeafKind::DenseVector(_) => {
                return Err(EsException::illegal_argument(format!(
                    "Field [{field}] of type [dense_vector] doesn't support sort"
                )))
            }
            // SparseVectorFieldType.fielddataBuilder (a field without doc
            // values fails above first)
            LeafKind::SparseVector(_) => {
                return Err(EsException::illegal_argument(
                    "[sparse_vector] fields do not support sorting, scripting or aggregating".to_string(),
                ))
            }
            // RankFeatureFieldType / RankFeaturesFieldType.fielddataBuilder
            LeafKind::RankFeature(_) | LeafKind::RankFeatures { .. } => {
                return Err(docvalues_not_found(
                    field,
                    format!("[{}] fields do not support sorting, scripting or aggregating", ft.kind.type_name()),
                ))
            }
            LeafKind::Binary => {
                return Err(EsException::not_supported(format!(
                    "an index sort on the binary field [{field}] is not supported yet"
                )))
            }
            // JoinFieldType / ParentIdFieldType: ordinals over SORTED doc
            // values, which a SortedSetSortField index sort would read
            LeafKind::Join(_) | LeafKind::ParentId { .. } => {
                return Err(EsException::not_supported(format!(
                    "an index sort on the [{}] field [{field}] is not supported yet",
                    ft.kind.type_name()
                )))
            }
            // without doc values: refused above
            LeafKind::Completion(_) => unreachable!("a completion field has no doc values"),
            LeafKind::Percolator(_) => unreachable!("a percolator field has no doc values"),
        };
        sort.push(sort_field);
    }
    Ok(sort)
}

/// buildIndexSort for a name the mapping has no field for: the metadata
/// fields MapperService resolves fail on their field data (or sort through
/// a custom comparator); anything else is unknown.
fn metadata_field_failure(field: &str, slice_enabled: bool) -> EsException {
    match field {
        // SliceIdFieldMapper's field type
        "_id" if slice_enabled => docvalues_not_found(field, "Fielddata is not supported on [_id] field in slice-enabled indices.".to_string()),
        "_id" => docvalues_not_found(
            field,
            "Fielddata access on the _id field is disallowed, you can re-enable it by updating the dynamic cluster \
             setting: indices.id_field_data.enabled"
                .to_string(),
        ),
        "_routing" | "_doc_count" | "_source" | "_field_names" | "_nested_path" | "_tier" | "_data_stream_timestamp"
        | "_ignored_source" => docvalues_not_found(field, format!("Fielddata is not supported on field [{field}] of type [{field}]")),
        "_index" => invalid_sort_field(field),
        "_seq_no" | "_version" | "_ignored" | "_index_mode" => {
            EsException::not_supported(format!("an index sort on the metadata field [{field}] is not supported yet"))
        }
        _ => EsException::illegal_argument(format!("unknown index sort field:[{field}]")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn specs(pairs: &[(&str, &str)]) -> Result<Vec<SortSpec>, EsException> {
        let lists: BTreeMap<String, Vec<String>> = pairs
            .iter()
            .filter(|(_, v)| v.starts_with('['))
            .map(|(k, v)| (k.to_string(), v[1..v.len() - 1].split('|').map(str::to_string).collect()))
            .collect();
        let get = |k: &str| -> Option<RawSetting<'_>> {
            if let Some(l) = lists.get(k) {
                return Some(RawSetting::List(l));
            }
            pairs.iter().find(|(key, _)| *key == k).map(|(_, v)| RawSetting::Str(v))
        };
        sort_specs(&get)
    }

    #[test]
    fn sort_settings_default_and_fail_as_elasticsearch_does() {
        let s = specs(&[(INDEX_SORT_FIELD, "a, b"), (INDEX_SORT_ORDER, "[desc|DESC]")]).unwrap();
        assert_eq!(s.len(), 2);
        // the default mode follows the exact text "desc" only
        assert!(s[0].reverse && s[0].max && !s[0].missing_first);
        assert!(s[1].reverse && !s[1].max);
        let e = specs(&[(INDEX_SORT_ORDER, "asc")]).unwrap_err();
        assert_eq!(e.reason, "setting [index.sort.order] requires [index.sort.field] to be configured");
        let e = specs(&[(INDEX_SORT_FIELD, "[k|l]"), (INDEX_SORT_ORDER, "asc")]).unwrap_err();
        assert_eq!(e.reason, "Failed to parse value [standard] for setting [index.mode]");
        assert_eq!(e.caused_by.unwrap().reason, "Index 1 out of bounds for length 1");
        let e = specs(&[(INDEX_SORT_FIELD, "[k|l]"), (INDEX_SORT_ORDER, "[asc]")]).unwrap_err();
        assert_eq!(e.caused_by.unwrap().reason, "Index: 1 Size: 1");
        let e = specs(&[(INDEX_SORT_FIELD, "[k|l]"), (INDEX_SORT_ORDER, "[asc|desc]"), (INDEX_SORT_MODE, "max")])
            .unwrap_err();
        assert_eq!(e.reason, "index.sort.field:[k, l] index.sort.mode:[MAX], size mismatch");
        let e = specs(&[(INDEX_SORT_FIELD, ""), (INDEX_SORT_ORDER, "asc")]).unwrap_err();
        assert_eq!(e.reason, "index.sort.field:[] index.sort.order:[asc], size mismatch");
        assert_eq!(validate_sort_setting(INDEX_SORT_MODE, RawSetting::Str("avg")).unwrap_err().reason,
            "Illegal index sort mode:[AVG], must be one of [MAX, MIN]");
        assert_eq!(validate_sort_setting(INDEX_SORT_MODE, RawSetting::Str("foo")).unwrap_err().reason, "Illegal sort mode: foo");
        assert_eq!(validate_sort_setting(INDEX_SORT_ORDER, RawSetting::Str("foo")).unwrap_err().reason, "Illegal sort order:foo");
        assert!(specs(&[]).unwrap().is_empty());
    }
}
