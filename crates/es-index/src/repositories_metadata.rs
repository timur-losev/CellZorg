// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   cluster/metadata/RepositoryMetadata.java (the fields, the defaults,
//     withSettings, withUuid, equalsIgnoreGenerations)
//   cluster/metadata/RepositoriesMetadata.java (the "repositories" project
//     custom: toXContent, fromXContent, withUpdatedGeneration, withUuid)
//   repositories/RepositoryData.java (MISSING_UUID, EMPTY_REPO_GEN,
//     UNKNOWN_REPO_GEN, CORRUPTED_REPO_GEN)
//   repositories/RepositoriesService.java (RegisterRepositoryTask.execute,
//     UnregisterRepositoryTask.execute, updateRepositoryUuidInMetadata,
//     validateRepositoryName, validateDefaultRepositoryName,
//     validateDefaultRepository, ensureRepositoryNotDefault,
//     newRepositoryConflictException, isReadOnly)
//   repositories/RepositoryConflictException.java
//   common/Strings.java (validFileName, INVALID_FILENAME_CHARS)
//   repositories/blobstore/BlobStoreRepository.java
//     (getClusterStateWithUpdatedRepositoryGeneration, writeIndexGen's
//     "set pending repository generation" and "set safe repository
//     generation" tasks)
//
// The snapshot repositories a project registers: a list in registration
// order, kept in the gateway state as the project custom "repositories"
// (each repository an object named after it). The cluster state tasks that
// change it run here under the gateway lock, each publishing a new state
// when it changed the list.

use std::collections::BTreeMap;

use es_codec::index_metadata::SettingValue;
use es_codec::settings_tree::{flatten, structured, SettingsNode};
use es_codec::smile::SmileValue;

use crate::errors::EsException;
use crate::gateway::GatewayState;
use crate::indices::IndicesService;

/// Strings.INVALID_FILENAME_CHARS as their toString prints them
pub const INVALID_FILENAME_CHARS: &str = r#"[' ','"','*',',','/','<','>','?','\','|']"#;

/// RepositoriesService.validateRepositoryName
pub fn validate_repository_name(name: &str) -> Result<(), EsException> {
    if name.is_empty() {
        return Err(crate::errors::repository(Some(name), "cannot be empty", None));
    }
    if name.contains('#') {
        return Err(crate::errors::repository(Some(name), "must not contain '#'", None));
    }
    // Strings.validFileName
    if name.chars().any(|c| matches!(c, '\\' | '/' | '*' | '?' | '"' | '<' | '>' | '|' | ' ' | ',')) {
        return Err(crate::errors::repository(
            Some(name),
            &format!("must not contain the following characters {INVALID_FILENAME_CHARS}"),
            None,
        ));
    }
    Ok(())
}

/// RepositoriesService.validateDefaultRepositoryName: empty clears it.
pub fn validate_default_repository_name(name: &str) -> Result<(), EsException> {
    if name.is_empty() {
        return Ok(());
    }
    validate_repository_name(name)
}

/// RepositoriesService.isReadOnly: Settings.getAsBoolean("readonly", null)
/// is true (a registered repository's flag parsed when it was created).
pub fn is_read_only(settings: &RepositorySettings) -> bool {
    matches!(settings.get("readonly"), Some(Some(SettingValue::Str(v))) if crate::settings::parse_bool_setting(v).unwrap_or(false))
}

/// RepositoryConflictException through newRepositoryConflictException
pub fn repository_conflict(name: &str, reason: &str) -> EsException {
    EsException::new(
        "repository_conflict_exception",
        format!("[{name}] trying to modify or unregister repository that is currently used ({reason})"),
        409,
    )
}

/// RepositoriesMetadata.TYPE
pub const TYPE: &str = "repositories";
/// RepositoryData.MISSING_UUID
pub const MISSING_UUID: &str = "_na_";
/// RepositoryData.EMPTY_REPO_GEN: a repository without any index-N blob
pub const EMPTY_REPO_GEN: i64 = -1;
/// RepositoryData.UNKNOWN_REPO_GEN: not yet read from the repository
pub const UNKNOWN_REPO_GEN: i64 = -2;
/// RepositoryData.CORRUPTED_REPO_GEN
pub const CORRUPTED_REPO_GEN: i64 = -3;

/// A repository's settings: flat keys in Settings order; a null value is
/// kept as given.
pub type RepositorySettings = BTreeMap<String, Option<SettingValue>>;

/// RepositoryMetadata
#[derive(Debug, Clone, PartialEq)]
pub struct RepositoryMetadata {
    pub name: String,
    pub uuid: String,
    pub repo_type: String,
    pub settings: RepositorySettings,
    pub generation: i64,
    pub pending_generation: i64,
}

impl RepositoryMetadata {
    /// RepositoryMetadata(name, type, settings): uuid missing, generation
    /// unknown, pending generation empty
    pub fn new(name: &str, repo_type: &str, settings: RepositorySettings) -> RepositoryMetadata {
        RepositoryMetadata {
            name: name.to_string(),
            uuid: MISSING_UUID.to_string(),
            repo_type: repo_type.to_string(),
            settings,
            generation: UNKNOWN_REPO_GEN,
            pending_generation: EMPTY_REPO_GEN,
        }
    }

    /// Settings.getAsBoolean(key, null) as a string: the value text, None
    /// when absent (or null).
    pub fn setting(&self, key: &str) -> Option<&str> {
        match self.settings.get(key) {
            Some(Some(SettingValue::Str(s))) => Some(s),
            _ => None,
        }
    }

    /// RepositoriesMetadata.toXContent of one repository: the members of
    /// its object; `hide_generations` leaves the generations out.
    /// `settings` renders the nested settings object's members.
    pub fn to_xcontent_members(&self, hide_generations: bool, settings: &dyn Fn(&RepositorySettings) -> String) -> Vec<(String, String)> {
        let mut m = vec![("type".to_string(), json_string(&self.repo_type))];
        if self.uuid != MISSING_UUID {
            m.push(("uuid".into(), json_string(&self.uuid)));
        }
        m.push(("settings".into(), format!("{{{}}}", settings(&self.settings))));
        if !hide_generations {
            m.push(("generation".into(), self.generation.to_string()));
            m.push(("pending_generation".into(), self.pending_generation.to_string()));
        }
        m
    }

    fn to_gateway(&self) -> SmileValue {
        let mut fields = vec![("type".to_string(), SmileValue::String(self.repo_type.clone()))];
        if self.uuid != MISSING_UUID {
            fields.push(("uuid".into(), SmileValue::String(self.uuid.clone())));
        }
        // Settings.toXContent without flat_settings: nested
        let settings = structured(self.settings.iter().map(|(k, v)| (k, v.as_ref())));
        fields.push(("settings".into(), SmileValue::Object(settings.iter().map(|(k, v)| (k.clone(), node_value(v))).collect())));
        fields.push(("generation".into(), long(self.generation)));
        fields.push(("pending_generation".into(), long(self.pending_generation)));
        SmileValue::Object(fields)
    }
}

fn json_string(s: &str) -> String {
    serde_json::Value::String(s.to_string()).to_string()
}

/// A long the way XContentBuilder writes one: an int token when it fits.
fn long(v: i64) -> SmileValue {
    match i32::try_from(v) {
        Ok(i) => SmileValue::Int(i),
        Err(_) => SmileValue::Long(v),
    }
}

fn node_value(n: &SettingsNode) -> SmileValue {
    match n {
        SettingsNode::Value(None) => SmileValue::Null,
        SettingsNode::Value(Some(SettingValue::Str(s))) => SmileValue::String(s.clone()),
        SettingsNode::Value(Some(SettingValue::List(l))) => SmileValue::Array(l.iter().map(|s| SmileValue::String(s.clone())).collect()),
        SettingsNode::Map(m) => SmileValue::Object(m.iter().map(|(k, v)| (k.clone(), node_value(v))).collect()),
        SettingsNode::Array(items) => SmileValue::Array(items.iter().map(node_value).collect()),
    }
}

/// RepositoriesMetadata.fromXContent over the stored custom.
pub fn from_gateway(v: &SmileValue) -> Result<Vec<RepositoryMetadata>, EsException> {
    let parse = |msg: String| EsException::internal(msg);
    let SmileValue::Object(entries) = v else {
        return Err(parse("failed to parse repositories".into()));
    };
    let mut out = Vec::with_capacity(entries.len());
    for (name, repo) in entries {
        let SmileValue::Object(fields) = repo else {
            return Err(parse(format!("failed to parse repository [{name}], expected object")));
        };
        let mut r = RepositoryMetadata::new(name, "", RepositorySettings::new());
        let mut repo_type = None;
        for (k, x) in fields {
            match (k.as_str(), x) {
                ("uuid", SmileValue::String(s)) => r.uuid = s.clone(),
                ("uuid", _) => return Err(parse(format!("failed to parse repository [{name}], uuid not a string"))),
                ("type", SmileValue::String(s)) => repo_type = Some(s.clone()),
                ("type", _) => return Err(parse(format!("failed to parse repository [{name}], unknown type"))),
                ("settings", s @ SmileValue::Object(_)) => {
                    r.settings = flatten(&s.to_json()).ok_or_else(|| parse(format!("failed to parse repository [{name}], incompatible params")))?
                }
                ("settings", _) => return Err(parse(format!("failed to parse repository [{name}], incompatible params"))),
                ("generation" | "pending_generation", x) => {
                    let n = x.as_i64().ok_or_else(|| parse(format!("failed to parse repository [{name}], unknown type")))?;
                    if k == "generation" {
                        r.generation = n;
                    } else {
                        r.pending_generation = n;
                    }
                }
                (other, _) => return Err(parse(format!("failed to parse repository [{name}], unknown field [{other}]"))),
            }
        }
        r.repo_type = repo_type.ok_or_else(|| parse(format!("failed to parse repository [{name}], missing repository type")))?;
        out.push(r);
    }
    Ok(out)
}

fn to_gateway(repos: &[RepositoryMetadata]) -> SmileValue {
    SmileValue::Object(repos.iter().map(|r| (r.name.clone(), r.to_gateway())).collect())
}

/// RepositoriesMetadata.get: the project's repositories, none when the
/// custom is absent.
fn current(gateway: &GatewayState) -> Result<Vec<RepositoryMetadata>, EsException> {
    match gateway.project().and_then(|p| p.get(TYPE)) {
        None => Ok(Vec::new()),
        Some(v) => from_gateway(v),
    }
}

fn store_and_publish(svc: &IndicesService, gateway: &mut GatewayState, repos: &[RepositoryMetadata]) -> Result<(), EsException> {
    gateway.set_project_custom(TYPE, to_gateway(repos)).map_err(|e| EsException::internal(e.to_string()))?;
    gateway.publish(&svc.owned_metadata(None, &[]), &[]).map_err(|e| EsException::internal(e.to_string()))
}

/// What RegisterRepositoryTask did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Registered {
    /// a repository of that name existed
    pub found: bool,
    /// a new state was published
    pub changed: bool,
}

/// How an update of an existing repository goes (decided by the caller,
/// which knows the repository implementations): in place (the same type,
/// RepositoriesService.canUpdateInPlace) keeps the uuid and generations.
pub type CanUpdateInPlace<'a> = &'a dyn Fn(&RepositoryMetadata, &RepositoryMetadata) -> bool;

impl IndicesService {
    /// RepositoriesMetadata.get(project).repositories()
    pub fn repositories(&self) -> Result<Vec<RepositoryMetadata>, EsException> {
        current(&self.gateway.lock().unwrap())
    }

    /// RegisterRepositoryTask.execute. `check_existing` runs on the stored
    /// repository of that name (rejectInvalidReadonlyFlagChange), and
    /// `check_new` before a new one is added (the default repository may not
    /// be read-only).
    pub fn register_repository(
        &self,
        name: &str,
        repo_type: &str,
        settings: RepositorySettings,
        can_update_in_place: CanUpdateInPlace,
        check_existing: &dyn Fn(&RepositoryMetadata) -> Result<(), EsException>,
        check_new: &dyn Fn() -> Result<(), EsException>,
    ) -> Result<Registered, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let repos = current(&gateway)?;
        let mut updated = Vec::with_capacity(repos.len() + 1);
        let mut found = false;
        for existing in repos {
            if existing.name != name {
                updated.push(existing);
                continue;
            }
            check_existing(&existing)?;
            let mut proposed = RepositoryMetadata::new(name, repo_type, settings.clone());
            proposed.uuid = existing.uuid.clone();
            let next = if can_update_in_place(&proposed, &existing) {
                let mut kept = existing.clone();
                if existing.settings == proposed.settings {
                    if existing.generation != CORRUPTED_REPO_GEN {
                        return Ok(Registered { found: true, changed: false });
                    }
                    // the corruption marker is reset (no snapshot runs on
                    // this node, so the repository is never in use)
                    kept.generation = UNKNOWN_REPO_GEN;
                }
                kept.settings = proposed.settings;
                kept
            } else {
                proposed
            };
            found = true;
            updated.push(next);
        }
        if !found {
            check_new()?;
            updated.push(RepositoryMetadata::new(name, repo_type, settings));
        }
        store_and_publish(self, &mut gateway, &updated)?;
        Ok(Registered { found, changed: true })
    }

    /// UnregisterRepositoryTask.execute: every repository the pattern
    /// matches is removed (`matches` is Regex.simpleMatch); the names
    /// removed. Nothing matching a `*` pattern is no error.
    pub fn unregister_repositories(&self, pattern: &str, matches: &dyn Fn(&str) -> bool) -> Result<Vec<String>, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let repos = current(&gateway)?;
        let (deleted, kept): (Vec<_>, Vec<_>) = repos.into_iter().partition(|r| matches(&r.name));
        // ensureRepositoryNotDefault, over Metadata.settings() (no
        // repository is ever in use between requests here)
        let default_repository = self.cluster_settings().default_repository();
        if let Some(r) = deleted.iter().find(|r| !default_repository.is_empty() && r.name == default_repository) {
            return Err(repository_conflict(
                &r.name,
                "cannot delete the default repository. Please change the default repository cluster setting \
                 repositories.default_repository before deleting this repository.",
            ));
        }
        if !deleted.is_empty() {
            store_and_publish(self, &mut gateway, &kept)?;
            return Ok(deleted.into_iter().map(|r| r.name).collect());
        }
        if pattern == "*" {
            return Ok(Vec::new());
        }
        Err(crate::errors::repository_missing(pattern))
    }

    /// RepositoriesService.validateDefaultRepository, the update consumer's
    /// validator: a new non-empty default must name a registered
    /// repository that is not read-only.
    pub(crate) fn validate_default_repository(gateway: &GatewayState, name: &str) -> Result<(), EsException> {
        let Some(repository) = current(gateway)?.into_iter().find(|r| r.name == name) else {
            return Err(EsException::illegal_argument(format!(
                "Repository [{name}] is not registered. Cannot set as default repository. Please register the repository \
                 prior to setting as default using PUT /_snapshot/{name}"
            )));
        };
        if is_read_only(&repository.settings) {
            return Err(EsException::illegal_argument(format!(
                "Repository [{name}] is marked as read-only. Cannot set a read-only repository as the default repository."
            )));
        }
        Ok(())
    }

    /// BlobStoreRepository.getClusterStateWithUpdatedRepositoryGeneration:
    /// the generation read from a repository whose generation was unknown
    /// becomes both its generation and its pending generation.
    pub fn initialize_repository_generation(&self, name: &str, generation: i64) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let mut repos = current(&gateway)?;
        let Some(r) = repos.iter_mut().find(|r| r.name == name) else {
            return Err(crate::errors::repository_missing(name));
        };
        if r.generation != UNKNOWN_REPO_GEN {
            return Ok(());
        }
        r.generation = generation;
        r.pending_generation = generation;
        store_and_publish(self, &mut gateway, &repos)
    }

    /// writeIndexGen, step 1 ("set pending repository generation"): the
    /// pending generation moves past every generation tried before; the
    /// safe one is the generation the write starts from. Returns the
    /// generation to write.
    pub fn set_pending_repository_generation(&self, name: &str, expected_gen: i64) -> Result<i64, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let mut repos = current(&gateway)?;
        let Some(meta) = repos.iter_mut().find(|r| r.name == name) else {
            return Err(crate::errors::repository_missing(name));
        };
        if is_read_only(&meta.settings) {
            return Err(EsException::illegal_argument(format!("[{name}] repository is readonly, cannot update root blob")));
        }
        let gen_in_state = meta.generation;
        let uninitialized = meta.generation == UNKNOWN_REPO_GEN;
        let safe_generation = if expected_gen == EMPTY_REPO_GEN {
            EMPTY_REPO_GEN
        } else if uninitialized {
            expected_gen
        } else {
            gen_in_state
        };
        let next_pending = meta.pending_generation + 1;
        let new_gen = if uninitialized { (expected_gen + 1).max(next_pending) } else { next_pending };
        meta.generation = safe_generation;
        meta.pending_generation = new_gen;
        store_and_publish(self, &mut gateway, &repos)?;
        Ok(new_gen)
    }

    /// writeIndexGen, step 3 ("set safe repository generation"): the
    /// written generation becomes the safe and pending one, with the
    /// repository data's uuid.
    pub fn set_safe_repository_generation(&self, name: &str, expected_gen: i64, new_gen: i64, uuid: &str) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let mut repos = current(&gateway)?;
        let Some(meta) = repos.iter_mut().find(|r| r.name == name) else {
            return Err(crate::errors::repository_missing(name));
        };
        if meta.generation != expected_gen {
            return Err(EsException::new(
                "illegal_state_exception",
                format!("Tried to update repo generation to [{new_gen}] but saw unexpected generation in state [{}]", meta.name),
                500,
            ));
        }
        if meta.pending_generation != new_gen {
            return Err(EsException::new(
                "illegal_state_exception",
                format!(
                    "Tried to update from unexpected pending repo generation [{}] after write to generation [{new_gen}]",
                    meta.pending_generation
                ),
                500,
            ));
        }
        meta.generation = new_gen;
        meta.pending_generation = new_gen;
        meta.uuid = uuid.to_string();
        store_and_publish(self, &mut gateway, &repos)
    }

    /// RepositoriesService.updateRepositoryUuidInMetadata: a uuid read from
    /// the repository is recorded once.
    pub fn update_repository_uuid(&self, name: &str, uuid: &str) -> Result<(), EsException> {
        if uuid == MISSING_UUID {
            return Ok(());
        }
        let mut gateway = self.gateway.lock().unwrap();
        let mut repos = current(&gateway)?;
        let Some(r) = repos.iter_mut().find(|r| r.name == name) else { return Ok(()) };
        if r.uuid == uuid {
            return Ok(());
        }
        r.uuid = uuid.to_string();
        store_and_publish(self, &mut gateway, &repos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_round_trip_keeps_order_and_defaults() {
        let mut settings = RepositorySettings::new();
        settings.insert("location".into(), Some(SettingValue::Str("a/b".into())));
        settings.insert("compress".into(), Some(SettingValue::Str("true".into())));
        let mut b = RepositoryMetadata::new("b", "fs", settings);
        b.generation = -1;
        b.pending_generation = -1;
        b.uuid = "u1".into();
        let a = RepositoryMetadata::new("a", "fs", RepositorySettings::new());
        let stored = to_gateway(&[b.clone(), a.clone()]);
        let back = from_gateway(&stored).unwrap();
        assert_eq!(back, vec![b, a]);
        // a missing uuid is not written
        assert!(stored.get("a").unwrap().get("uuid").is_none());
    }

    #[test]
    fn members_hide_generations() {
        let r = RepositoryMetadata::new("r", "fs", RepositorySettings::new());
        let m = r.to_xcontent_members(true, &|_| String::new());
        assert_eq!(m.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["type", "settings"]);
        let m = r.to_xcontent_members(false, &|_| String::new());
        assert_eq!(m[2..].iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>(), ["generation=-2", "pending_generation=-1"]);
    }
}
