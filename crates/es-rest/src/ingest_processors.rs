// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/ingest-common/src/main/java/org/elasticsearch/ingest/common/
//     SetProcessor.java (execute, Factory.create), FailProcessor.java,
//     FailProcessorException.java, RerouteProcessor.java (execute,
//     setFieldValue, Factory.create, DataStreamValueSource)
//   server/src/main/java/org/elasticsearch/cluster/metadata/DataStream.java
//     (sanitizeType, sanitizeDataset, sanitizeNamespace, sanitizeDataStreamField)
//   server/src/main/java/org/elasticsearch/ingest/PipelineProcessor.java (Factory.create)
//
// The set, fail, reroute and pipeline processors: how each reads its
// configuration and what it does to a document.

use es_data::json::{JVal, Node as JNode};
use es_index::errors::EsException;

use crate::ingest::{configuration_exception, read_boolean, read_media_type, read_object, read_optional_list_or_string, read_optional_string, read_string, ConfigMap};
use crate::ingest_doc::{compile_template, node, string_node, value_not_empty, IngestDoc, MediaType, Template, ValueSource};
use crate::ingest_pipeline::Kind;

/// SetProcessor
#[derive(Debug)]
pub(crate) struct SetProcessor {
    override_enabled: bool,
    field: Template,
    value: Option<ValueSource>,
    copy_from: Option<String>,
    ignore_empty_value: bool,
}

impl SetProcessor {
    /// SetProcessor.Factory.create
    pub(crate) fn create(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
        const TYPE: &str = "set";
        let field = read_string(Some(TYPE), tag, config, "field")?;
        let copy_from = read_optional_string(Some(TYPE), tag, config, "copy_from")?;
        let media_type = read_media_type(Some(TYPE), tag, config, "media_type", "application/json")?;
        let value = match &copy_from {
            None => Some(ValueSource::wrap(read_object(Some(TYPE), tag, config, "value")?, media_type)?),
            Some(_) => {
                if config.remove("value").is_some() {
                    return Err(configuration_exception(
                        Some(TYPE),
                        tag,
                        Some("copy_from"),
                        "cannot set both `copy_from` and `value` in the same processor",
                    ));
                }
                None
            }
        };
        let override_enabled = read_boolean(Some(TYPE), tag, config, "override", true)?;
        let field = compile_template(TYPE, tag, "field", &field, MediaType::Json)?;
        let ignore_empty_value = read_boolean(Some(TYPE), tag, config, "ignore_empty_value", false)?;
        Ok(Kind::Set(SetProcessor { override_enabled, field, value, copy_from, ignore_empty_value }))
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        let path = doc.render(&self.field)?;
        if self.override_enabled || !doc.has_field(&path)? || doc.get_field_value(&path, false)?.is_none() {
            match (&self.copy_from, &self.value) {
                (Some(copy_from), _) => {
                    // getFieldValue(copyFrom, Object.class, ignoreEmptyValue),
                    // then setFieldValue(path, copy, ignoreEmptyValue)
                    let value = doc.get_field_value(copy_from, self.ignore_empty_value)?.unwrap_or_else(|| node(JVal::Null));
                    if !self.ignore_empty_value || value_not_empty(&value) {
                        doc.set_field_value(&path, value)?;
                    }
                }
                (None, Some(source)) => {
                    let value = source.resolve(doc)?;
                    // only a templated value is checked for emptiness
                    if !source.is_templated() || !self.ignore_empty_value || value_not_empty(&value) {
                        doc.set_field_value(&path, value)?;
                    }
                }
                (None, None) => unreachable!("a set processor has a value or copy_from"),
            }
        }
        Ok(())
    }
}

/// FailProcessor
#[derive(Debug)]
pub(crate) struct FailProcessor {
    message: Template,
}

impl FailProcessor {
    pub(crate) fn create(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
        const TYPE: &str = "fail";
        let message = read_string(Some(TYPE), tag, config, "message")?;
        let message = compile_template(TYPE, tag, "message", &message, MediaType::Json)?;
        Ok(Kind::Fail(FailProcessor { message }))
    }

    /// The FailProcessorException (a RuntimeException: a 500) to raise.
    pub(crate) fn execute(&self, doc: &IngestDoc) -> EsException {
        match doc.render(&self.message) {
            Ok(message) => EsException { status: 500, ..EsException::java("fail_processor_exception", message) },
            Err(e) => e,
        }
    }
}

/// PipelineProcessor.Factory.create
pub(crate) fn create_pipeline_processor(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
    const TYPE: &str = "pipeline";
    let name = read_string(Some(TYPE), tag, config, "name")?;
    let name = compile_template(TYPE, tag, "name", &name, MediaType::Json)?;
    let ignore_missing = read_boolean(Some(TYPE), tag, config, "ignore_missing_pipeline", false)?;
    Ok(Kind::Pipeline(name, ignore_missing))
}

// ------------------------------------------------------------ reroute

const DATA_STREAM_TYPE: &str = "data_stream.type";
const DATA_STREAM_DATASET: &str = "data_stream.dataset";
const DATA_STREAM_NAMESPACE: &str = "data_stream.namespace";
const EVENT_DATASET: &str = "event.dataset";

/// DataStream.MAX_LENGTH
const MAX_LENGTH: usize = 100;

#[derive(Clone, Copy, Debug)]
enum Sanitizer {
    Type,
    Dataset,
    Namespace,
}

impl Sanitizer {
    /// DataStream.sanitizeDataStreamField: lower-cased, cut to 100
    /// characters, the disallowed characters replaced by `_`
    /// (DISALLOWED_IN_TYPE and DISALLOWED_IN_DATASET also disallow `-`).
    fn apply(self, s: &str) -> String {
        let lower = s.to_lowercase();
        // String.substring counts UTF-16 units
        let units: Vec<u16> = lower.encode_utf16().take(MAX_LENGTH).collect();
        let cut = String::from_utf16_lossy(&units);
        cut.chars()
            .map(|c| match c {
                '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' | ',' | '#' | ':' => '_',
                '-' if !matches!(self, Sanitizer::Namespace) => '_',
                c => c,
            })
            .collect()
    }
}

/// RerouteProcessor.DataStreamValueSource: a field reference or a value.
#[derive(Debug)]
struct DataStreamValueSource {
    value: String,
    field_reference: Option<String>,
    sanitizer: Sanitizer,
}

impl DataStreamValueSource {
    fn new(value: &str, sanitizer: Sanitizer) -> Result<DataStreamValueSource, String> {
        if value.contains("{{") || value.contains("}}") {
            if !value.starts_with("{{") || !value.ends_with("}}") || value.len() < 4 {
                return Err(format!("'{value}' is not a valid field reference"));
            }
            let mut reference = &value[2..value.len() - 2];
            // field references may have two or three curly braces
            if reference.len() >= 2 && reference.starts_with('{') && reference.ends_with('}') {
                reference = &reference[1..reference.len() - 1];
            }
            let reference = reference.trim();
            if reference.contains('{') || reference.contains('}') {
                return Err(format!("'{value}' is not a valid field reference"));
            }
            Ok(DataStreamValueSource { value: value.to_string(), field_reference: Some(reference.to_string()), sanitizer })
        } else {
            if sanitizer.apply(value) != value {
                return Err(format!("'{value}' contains disallowed characters"));
            }
            Ok(DataStreamValueSource { value: value.to_string(), field_reference: None, sanitizer })
        }
    }

    /// resolve: the referenced field's value sanitized (None when missing),
    /// or the static value
    fn resolve(&self, doc: &IngestDoc) -> Result<Option<String>, EsException> {
        let Some(reference) = &self.field_reference else {
            return Ok(Some(self.value.clone()));
        };
        let mut value = doc.get_field_string(reference, true)?;
        if value.is_none() {
            // getStringFieldValueInDottedNotation
            value = match doc.source_get(reference) {
                None | Some(JNode { val: JVal::Null, .. }) => None,
                Some(JNode { val: JVal::Str(s), .. }) => Some(s.clone()),
                Some(other) => return Err(crate::ingest_doc::cannot_cast_to_string(reference, other)),
            };
        }
        Ok(value.map(|v| self.sanitizer.apply(&v)))
    }
}

/// RerouteProcessor
#[derive(Debug)]
pub(crate) struct RerouteProcessor {
    type_: Vec<DataStreamValueSource>,
    dataset: Vec<DataStreamValueSource>,
    namespace: Vec<DataStreamValueSource>,
    destination: Option<String>,
}

impl RerouteProcessor {
    /// RerouteProcessor.Factory.create
    pub(crate) fn create(tag: Option<&str>, config: &mut ConfigMap) -> Result<Kind, EsException> {
        const TYPE: &str = "reroute";
        let mut read = |property: &str, sanitizer: Sanitizer| -> Result<Vec<DataStreamValueSource>, EsException> {
            read_optional_list_or_string(Some(TYPE), tag, config, property)?
                .iter()
                .map(|v| DataStreamValueSource::new(v, sanitizer))
                .collect::<Result<Vec<_>, String>>()
                .map_err(|reason| configuration_exception(Some(TYPE), tag, Some(property), &reason))
        };
        let type_ = read("type", Sanitizer::Type)?;
        let dataset = read("dataset", Sanitizer::Dataset)?;
        let namespace = read("namespace", Sanitizer::Namespace)?;
        let destination = read_optional_string(Some(TYPE), tag, config, "destination")?;
        if destination.is_some() && !(type_.is_empty() && dataset.is_empty() && namespace.is_empty()) {
            return Err(configuration_exception(
                Some(TYPE),
                tag,
                Some("destination"),
                "can only be set if type, dataset, and namespace are not set",
            ));
        }
        // the defaults: the data_stream.* fields
        let or_default = |v: Vec<DataStreamValueSource>, field: &str, sanitizer| {
            if v.is_empty() {
                vec![DataStreamValueSource { value: format!("{{{{{field}}}}}"), field_reference: Some(field.to_string()), sanitizer }]
            } else {
                v
            }
        };
        Ok(Kind::Reroute(RerouteProcessor {
            type_: or_default(type_, DATA_STREAM_TYPE, Sanitizer::Type),
            dataset: or_default(dataset, DATA_STREAM_DATASET, Sanitizer::Dataset),
            namespace: or_default(namespace, DATA_STREAM_NAMESPACE, Sanitizer::Namespace),
            destination,
        }))
    }

    pub(crate) fn execute(&self, doc: &mut IngestDoc) -> Result<(), EsException> {
        if let Some(destination) = &self.destination {
            return doc.reroute(destination);
        }
        let index = doc.get_field_string("_index", false)?.unwrap_or_default();
        let naming = || EsException::illegal_argument(format!("invalid data stream name: [{index}]; must follow naming scheme <type>-<dataset>-<namespace>"));
        let first = index.find('-').ok_or_else(naming)?;
        let second = index[first + 1..].find('-').map(|i| first + 1 + i).ok_or_else(naming)?;
        let current = (&index[..first], &index[first + 1..second], &index[second + 1..]);
        let determine = |sources: &[DataStreamValueSource], fallback: &str| -> Result<String, EsException> {
            for source in sources {
                if let Some(v) = source.resolve(doc)? {
                    return Ok(v);
                }
            }
            Ok(fallback.to_string())
        };
        let type_ = determine(&self.type_, current.0)?;
        let dataset = determine(&self.dataset, current.1)?;
        let namespace = determine(&self.namespace, current.2)?;
        doc.reroute(&format!("{type_}-{dataset}-{namespace}"))?;
        set_preserving_notation(doc, DATA_STREAM_TYPE, &type_)?;
        set_preserving_notation(doc, DATA_STREAM_DATASET, &dataset)?;
        set_preserving_notation(doc, DATA_STREAM_NAMESPACE, &namespace)?;
        if doc.source_get(EVENT_DATASET).is_some() || doc.has_field(EVENT_DATASET)? {
            set_preserving_notation(doc, EVENT_DATASET, &dataset)?;
        }
        Ok(())
    }
}

/// RerouteProcessor.setFieldValue: a dotted key the source has is set as
/// it is, else the path is set.
fn set_preserving_notation(doc: &mut IngestDoc, path: &str, value: &str) -> Result<(), EsException> {
    if doc.source_get(path).is_some() {
        doc.source_put(path, string_node(value));
        Ok(())
    } else {
        doc.set_field_value(path, string_node(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_stream_fields_are_sanitized_as_elasticsearch_sanitizes_them() {
        assert_eq!(Sanitizer::Dataset.apply("My-Data Set"), "my_data_set");
        assert_eq!(Sanitizer::Namespace.apply("a-b:c"), "a-b_c");
        assert_eq!(Sanitizer::Type.apply(&"x".repeat(120)).len(), 100);
        assert!(DataStreamValueSource::new("{{foo}}-{{bar}}", Sanitizer::Dataset).is_err());
        assert_eq!(DataStreamValueSource::new("{{{ x.y }}}", Sanitizer::Dataset).unwrap().field_reference.as_deref(), Some("x.y"));
        assert_eq!(DataStreamValueSource::new("Bad", Sanitizer::Dataset).unwrap_err(), "'Bad' contains disallowed characters");
    }
}
