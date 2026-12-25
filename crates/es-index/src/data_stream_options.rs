// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/cluster/metadata/:
//   DataStreamOptions.java (the record: isEmpty, toXContent; Template: toXContent; Builder),
//   DataStreamFailureStore.java (the record's and Template's constructor checks, toXContent,
//     Builder: composeTemplate, build, buildTemplate),
//   ResettableValue.java (toXContent),
//   MetadataIndexTemplateService.java (composeDataStreamOptions),
//   DataStream.java (isFailureStoreEffectivelyEnabled, getFailuresLifecycle)
//
// The data stream options: the failure store's configuration, whether it
// is enabled and its lifecycle. A template holds them as a template (each
// value left out, set, or reset with an explicit null when templates are
// composed); a data stream holds the options its templates composed to,
// or those the data stream options API set.

use serde_json::{Map, Value};

use crate::errors::EsException;
use crate::lifecycle_template::{compose, LifecycleTemplate, Resettable};

/// EMPTY_FAILURE_STORE_ERROR_MESSAGE
pub const EMPTY_FAILURE_STORE: &str = "Failure store configuration should have at least one non-null configuration value.";

/// DataStreamFailureStore.Template: `enabled` and the failures lifecycle,
/// at least one of them defined (set or reset).
#[derive(Debug, Clone, PartialEq)]
pub struct FailureStoreTemplate {
    pub enabled: Resettable<bool>,
    pub lifecycle: Resettable<LifecycleTemplate>,
}

impl FailureStoreTemplate {
    /// The record's constructor check.
    pub fn new(enabled: Resettable<bool>, lifecycle: Resettable<LifecycleTemplate>) -> Result<FailureStoreTemplate, EsException> {
        if !enabled.is_defined() && !lifecycle.is_defined() {
            return Err(EsException::illegal_argument(EMPTY_FAILURE_STORE));
        }
        Ok(FailureStoreTemplate { enabled, lifecycle })
    }

    /// Template.toXContent; `display_reset` false hides the explicit nulls.
    pub fn to_json(&self, display_reset: bool) -> Value {
        let mut m = Map::new();
        match &self.enabled {
            Resettable::Undefined => {}
            Resettable::Reset => {
                if display_reset {
                    m.insert("enabled".into(), Value::Null);
                }
            }
            Resettable::Value(b) => {
                m.insert("enabled".into(), Value::Bool(*b));
            }
        }
        match &self.lifecycle {
            Resettable::Undefined => {}
            Resettable::Reset => {
                if display_reset {
                    m.insert("lifecycle".into(), Value::Null);
                }
            }
            Resettable::Value(l) => {
                m.insert("lifecycle".into(), l.to_json(display_reset, false));
            }
        }
        Value::Object(m)
    }

    /// Template.PARSER over a stored template; None for what it would not
    /// read.
    fn from_json(v: &Value) -> Option<FailureStoreTemplate> {
        let Value::Object(m) = v else { return None };
        let mut enabled = Resettable::Undefined;
        let mut lifecycle = Resettable::Undefined;
        for (k, x) in m {
            match k.as_str() {
                "enabled" => {
                    enabled = match x {
                        Value::Null => Resettable::Reset,
                        Value::Bool(b) => Resettable::Value(*b),
                        _ => return None,
                    }
                }
                "lifecycle" => {
                    lifecycle = match x {
                        Value::Null => Resettable::Reset,
                        other => Resettable::Value(failures_lifecycle_from_json(other)?),
                    }
                }
                _ => return None,
            }
        }
        FailureStoreTemplate::new(enabled, lifecycle).ok()
    }
}

/// A stored failures lifecycle: the lifecycle template parser's values,
/// with the failures type's check.
fn failures_lifecycle_from_json(v: &Value) -> Option<LifecycleTemplate> {
    let l = LifecycleTemplate::from_json(v)?;
    LifecycleTemplate::new_failures(l.enabled, l.data_retention, l.downsampling, l.downsampling_method, l.frozen_after).ok()
}

/// DataStreamOptions.Template: the failure store's template, undefined,
/// reset or set.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct OptionsTemplate {
    pub failure_store: Resettable<FailureStoreTemplate>,
}

impl OptionsTemplate {
    /// Template.toXContent; `display_reset` false hides the explicit nulls.
    pub fn to_json(&self, display_reset: bool) -> Value {
        let mut m = Map::new();
        match &self.failure_store {
            Resettable::Undefined => {}
            Resettable::Reset => {
                if display_reset {
                    m.insert("failure_store".into(), Value::Null);
                }
            }
            Resettable::Value(f) => {
                m.insert("failure_store".into(), f.to_json(display_reset));
            }
        }
        Value::Object(m)
    }

    /// Template.PARSER over a stored template.
    pub fn from_json(v: &Value) -> Option<OptionsTemplate> {
        let Value::Object(m) = v else { return None };
        let mut failure_store = Resettable::Undefined;
        for (k, x) in m {
            match k.as_str() {
                "failure_store" => {
                    failure_store = match x {
                        Value::Null => Resettable::Reset,
                        other => Resettable::Value(FailureStoreTemplate::from_json(other)?),
                    }
                }
                _ => return None,
            }
        }
        Some(OptionsTemplate { failure_store })
    }

    /// Template.toXContent of a template's `data_stream_options` member (a
    /// ResettableValue): nothing when undefined, null when reset (shown
    /// unless `display_reset` is false).
    pub fn member_json(v: &Resettable<OptionsTemplate>, display_reset: bool) -> Option<Value> {
        match v {
            Resettable::Undefined => None,
            Resettable::Reset => display_reset.then_some(Value::Null),
            Resettable::Value(o) => Some(o.to_json(display_reset)),
        }
    }

    /// The `data_stream_options` member of a stored template.
    pub fn member_from_json(v: &Value) -> Option<Resettable<OptionsTemplate>> {
        match v {
            Value::Null => Some(Resettable::Reset),
            other => OptionsTemplate::from_json(other).map(Resettable::Value),
        }
    }

    /// The frozen_after of the failure store lifecycle the template sets
    /// (PutComponentTemplateAction.Request.validate and
    /// TransportPutComposableIndexTemplateAction.Request.validate refuse
    /// one).
    pub fn failures_frozen_after(v: &Resettable<OptionsTemplate>) -> bool {
        v.get().and_then(|o| o.failure_store.get()).and_then(|f| f.lifecycle.get()).is_some_and(|l| l.frozen_after.get().is_some())
    }
}

/// DataStreamFailureStore: `enabled` and the failures lifecycle, at least
/// one of them set.
#[derive(Debug, Clone, PartialEq)]
pub struct FailureStore {
    pub enabled: Option<bool>,
    /// a lifecycle without reset values (DataStreamLifecycle)
    pub lifecycle: Option<LifecycleTemplate>,
}

impl FailureStore {
    /// The record's constructor check.
    pub fn new(enabled: Option<bool>, lifecycle: Option<LifecycleTemplate>) -> Result<FailureStore, EsException> {
        if enabled.is_none() && lifecycle.is_none() {
            return Err(EsException::illegal_argument(EMPTY_FAILURE_STORE));
        }
        Ok(FailureStore { enabled, lifecycle })
    }

    /// DataStreamFailureStore.toXContent (the lifecycle as
    /// DataStreamLifecycle.toXContent prints it, without effective
    /// retention or rollover).
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        if let Some(e) = self.enabled {
            m.insert("enabled".into(), Value::Bool(e));
        }
        if let Some(l) = &self.lifecycle {
            m.insert("lifecycle".into(), l.to_json(false, false));
        }
        Value::Object(m)
    }
}

/// DataStreamOptions.toXContent of options that are not empty (a failure
/// store configured).
pub fn options_json(failure_store: &FailureStore) -> Value {
    let mut m = Map::new();
    m.insert("failure_store".into(), failure_store.to_json());
    Value::Object(m)
}

/// DataStreamOptions.PARSER over the stored `options` of a data stream:
/// the failure store configured there, None for empty options.
pub fn stored_failure_store(options: &Value) -> Option<FailureStore> {
    let f = options.get("failure_store")?;
    let enabled = f.get("enabled").and_then(Value::as_bool);
    let lifecycle = f.get("lifecycle").and_then(LifecycleTemplate::from_json);
    FailureStore::new(enabled, lifecycle).ok()
}

/// DataStreamFailureStore.Builder
#[derive(Debug, Clone, Default)]
struct FailureStoreBuilder {
    enabled: Option<bool>,
    lifecycle: Option<LifecycleTemplate>,
}

impl FailureStoreBuilder {
    /// Builder(Template): the template's values, a reset one as none
    fn from_template(t: &FailureStoreTemplate) -> FailureStoreBuilder {
        FailureStoreBuilder { enabled: t.enabled.get().copied(), lifecycle: t.lifecycle.get().cloned() }
    }

    /// composeTemplate: a defined `enabled` replaces the earlier one (a
    /// reset with none); a reset lifecycle drops it, a set one composes
    /// over it.
    fn compose_template(&mut self, t: &FailureStoreTemplate) {
        if t.enabled.is_defined() {
            self.enabled = t.enabled.get().copied();
        }
        match &t.lifecycle {
            Resettable::Undefined => {}
            Resettable::Reset => self.lifecycle = None,
            Resettable::Value(l) => {
                self.lifecycle = match &self.lifecycle {
                    None => Some(l.clone()),
                    Some(current) => compose([current, l]),
                };
            }
        }
    }
}

/// DataStreamOptions.Builder
#[derive(Debug, Clone, Default)]
pub struct OptionsBuilder {
    failure_store: Option<FailureStoreBuilder>,
}

impl OptionsBuilder {
    /// Builder(Template)
    fn from_template(t: &OptionsTemplate) -> OptionsBuilder {
        OptionsBuilder { failure_store: t.failure_store.get().map(FailureStoreBuilder::from_template) }
    }

    /// composeTemplate (failureStore with a ResettableValue)
    fn compose_template(&mut self, t: &OptionsTemplate) {
        match &t.failure_store {
            Resettable::Undefined => {}
            Resettable::Reset => self.failure_store = None,
            Resettable::Value(f) => match &mut self.failure_store {
                None => self.failure_store = Some(FailureStoreBuilder::from_template(f)),
                Some(b) => b.compose_template(f),
            },
        }
    }

    /// buildTemplate: a failure store with neither value set is left out.
    pub fn build_template(&self) -> OptionsTemplate {
        let failure_store = match &self.failure_store {
            Some(b) if b.enabled.is_some() || b.lifecycle.is_some() => Resettable::Value(FailureStoreTemplate {
                enabled: b.enabled.map_or(Resettable::Undefined, Resettable::Value),
                lifecycle: b.lifecycle.clone().map_or(Resettable::Undefined, Resettable::Value),
            }),
            _ => Resettable::Undefined,
        };
        OptionsTemplate { failure_store }
    }

    /// build: the failure store, None for empty options.
    pub fn build(&self) -> Option<FailureStore> {
        let b = self.failure_store.as_ref()?;
        if b.enabled.is_none() && b.lifecycle.is_none() {
            return None;
        }
        Some(FailureStore { enabled: b.enabled, lifecycle: b.lifecycle.clone() })
    }
}

/// MetadataIndexTemplateService.composeDataStreamOptions: the defined
/// options in order, a reset dropping what came before; None when none
/// remains.
pub fn compose_options<'a>(list: impl IntoIterator<Item = &'a Resettable<OptionsTemplate>>) -> Option<OptionsBuilder> {
    let mut builder: Option<OptionsBuilder> = None;
    for current in list {
        match current {
            Resettable::Undefined => {}
            Resettable::Reset => builder = None,
            Resettable::Value(t) => match &mut builder {
                None => builder = Some(OptionsBuilder::from_template(t)),
                Some(b) => b.compose_template(t),
            },
        }
    }
    builder
}

/// DataStream.isFailureStoreEffectivelyEnabled: as the options say, else,
/// for a data stream that is not internal (a system one or one whose name
/// starts with a dot), as the data_streams.failure_store.enabled name
/// patterns say (`enabled_by_name`).
pub fn failure_store_effectively_enabled(options: Option<&FailureStore>, name: &str, internal: bool, enabled_by_name: &[String]) -> bool {
    match options.and_then(|f| f.enabled) {
        Some(enabled) => enabled,
        None => !internal && es_data::glob::simple_match_any(enabled_by_name, name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rollover::TimeValue;

    fn days(n: i64) -> TimeValue {
        TimeValue { duration: n, nanos_per_unit: 86_400_000_000_000 }
    }

    fn template(json: &str) -> Resettable<OptionsTemplate> {
        OptionsTemplate::member_from_json(&serde_json::from_str(json).unwrap()).unwrap()
    }

    #[test]
    fn a_failure_store_template_needs_a_value() {
        assert_eq!(FailureStoreTemplate::new(Resettable::Undefined, Resettable::Undefined).unwrap_err().reason, EMPTY_FAILURE_STORE);
        assert!(FailureStoreTemplate::new(Resettable::Reset, Resettable::Undefined).is_ok());
        assert_eq!(FailureStore::new(None, None).unwrap_err().reason, EMPTY_FAILURE_STORE);
    }

    #[test]
    fn templates_round_trip_with_their_resets() {
        for json in [r#"{"failure_store":{"enabled":true}}"#, r#"{"failure_store":null}"#, r#"{"failure_store":{"enabled":null,"lifecycle":null}}"#, "{}", "null"] {
            let t = template(json);
            assert_eq!(OptionsTemplate::member_json(&t, true).unwrap().to_string(), json);
        }
        assert_eq!(OptionsTemplate::member_json(&template(r#"{"failure_store":null}"#), false).unwrap().to_string(), "{}");
        assert_eq!(OptionsTemplate::member_json(&template("null"), false), None);
        assert!(OptionsTemplate::member_from_json(&serde_json::json!({"failure_store": {}})).is_none());
        assert!(OptionsTemplate::member_from_json(&serde_json::json!({"failure_store": {"lifecycle": {"downsampling": [{"after": "1d", "fixed_interval": "1h"}]}}})).is_none());
    }

    #[test]
    fn composition_resets_and_overrides_like_elasticsearch() {
        let base = template(r#"{"failure_store":{"enabled":true,"lifecycle":{"data_retention":"10d"}}}"#);
        let no_lifecycle = template(r#"{"failure_store":{"lifecycle":null}}"#);
        let no_enabled = template(r#"{"failure_store":{"enabled":null}}"#);
        // both values reset: the failure store is left out of the template
        let b = compose_options([&base, &no_lifecycle, &no_enabled]).unwrap();
        assert_eq!(b.build_template().to_json(true).to_string(), "{}");
        assert_eq!(b.build(), None);
        // only the lifecycle reset
        let b = compose_options([&base, &no_lifecycle]).unwrap();
        assert_eq!(b.build_template().to_json(true).to_string(), r#"{"failure_store":{"enabled":true}}"#);
        // a reset of the whole options drops the earlier ones
        assert!(compose_options([&base, &template("null")]).is_none());
        assert!(compose_options([&template("null"), &template("{}")]).unwrap().build().is_none());
        // a later lifecycle composes over the earlier
        let later = template(r#"{"failure_store":{"lifecycle":{"enabled":false}}}"#);
        let built = compose_options([&base, &later]).unwrap().build().unwrap();
        assert_eq!(built.enabled, Some(true));
        let l = built.lifecycle.unwrap();
        assert!(!l.enabled);
        assert_eq!(l.data_retention, Resettable::Value(days(10)));
        assert_eq!(options_json(&FailureStore { enabled: Some(true), lifecycle: None }).to_string(), r#"{"failure_store":{"enabled":true}}"#);
    }

    #[test]
    fn stored_options_read_back() {
        let stored = serde_json::json!({"failure_store": {"enabled": false, "lifecycle": {"enabled": true, "data_retention": "30d"}}});
        let f = stored_failure_store(&stored).unwrap();
        assert_eq!(f.enabled, Some(false));
        assert_eq!(f.to_json(), stored["failure_store"]);
        assert!(!failure_store_effectively_enabled(Some(&f), "logs-a", false, &[]));
        let on = FailureStore { enabled: Some(true), lifecycle: None };
        assert!(failure_store_effectively_enabled(Some(&on), "logs-a", false, &[]));
        // the cluster setting, when the options leave it unset
        let patterns = vec!["logs-*".to_string()];
        assert!(failure_store_effectively_enabled(None, "logs-a", false, &patterns));
        assert!(!failure_store_effectively_enabled(None, "logs-a", true, &patterns));
        assert!(!failure_store_effectively_enabled(None, "metrics-a", false, &patterns));
        let off = FailureStore { enabled: Some(false), lifecycle: None };
        assert!(!failure_store_effectively_enabled(Some(&off), "logs-a", false, &patterns));
        assert_eq!(stored_failure_store(&serde_json::json!({})), None);
    }
}
