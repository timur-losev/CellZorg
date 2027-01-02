// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataUpdateSettingsService.java
//     (UpdateSettingsTask.execute, updateIndexSettings, maybeUpdateClusterBlock, the batch executor's reroute)
//   server/src/main/java/org/elasticsearch/common/settings/AbstractScopedSettings.java
//     (validate, updateSettings, isValidDelete, applyDeletes)
//   server/src/main/java/org/elasticsearch/common/settings/Settings.java (Builder.normalizePrefix)
//   server/src/main/java/org/elasticsearch/common/settings/IndexScopedSettings.java (isPrivateSetting)
//   server/src/main/java/org/elasticsearch/cluster/metadata/IndexMetadata.java,
//     index/IndexSettings.java, cluster/routing/allocation/DataTier.java,
//     cluster/metadata/MetadataIndexStateService.java,
//     cluster/metadata/DataStreamFailureStoreDefinition.java (the properties of the settings named here)
//   server/src/main/java/org/elasticsearch/cluster/metadata/ProjectMetadata.java
//     (Builder.updateNumberOfReplicas, Builder.put: each put bumps the version)
//   server/src/main/java/org/elasticsearch/indices/ShardLimitValidator.java
//     (validateShardLimitOnReplicaUpdate)
//   server/src/main/java/org/elasticsearch/common/util/set/Sets.java (union)
//   server/src/main/java/org/elasticsearch/index/TimestampBounds.java (updateEndTime, the
//     settings update consumer IndexSettings registers for a time_series index)
//   server/src/main/java/org/elasticsearch/index/Index.java (hashCode, toString)
//   server/src/main/java/org/elasticsearch/cluster/metadata/MetadataUpdateSettingsService.java
//     (the translog retention settings validated over the updated settings)
//   server/src/main/java/org/elasticsearch/index/IndexSettings.java (INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS_SETTING: final)
//   server/src/main/java/org/elasticsearch/indices/IndicesService.java (verifyIndexMetadata)
//   server/src/main/java/org/elasticsearch/cluster/routing/ShardRouting.java (moveToUnassigned, INDEX_REOPENED)
//
// The update index settings task over concrete indices. The registry here
// knows the settings this node honours (number_of_replicas,
// refresh_interval, the translog settings), the ones it stores and protects (number_of_shards,
// the private ones) and the index blocks (which the index's cluster blocks
// follow, as maybeUpdateClusterBlock keeps them in step); any other key is
// feature_not_supported (DIVERGENCES D-0004), as at index creation. A
// closed index takes static settings too (its analysis, codec, mapping
// parameter defaults), verified by building its mapping anew with them,
// and `?reopen=true` unassigns the shards of an open index to assign them
// again under its new static settings.

use super::index_blocks::VERIFIED_READ_ONLY;
use super::*;
use crate::blocks::{BlockLevel, API_BLOCKS};

/// UpdateSettingsRequest after RestUpdateSettingsAction: the settings as
/// Settings.Builder.loadFromMap flattened them (keys as given), and the
/// request flags.
#[derive(Debug, Clone, Default)]
pub struct SettingsUpdate {
    pub settings: BTreeMap<String, SettingRaw>,
    /// preserve_existing: existing values win
    pub preserve_existing: bool,
    /// reopen: static settings close and reopen the open indices
    pub reopen: bool,
}

const TIER_PREFERENCE: &str = "index.routing.allocation.include._tier_preference";
const NUMBER_OF_ROUTING_SHARDS: &str = "index.number_of_routing_shards";

/// A registered index setting's properties (Setting.Property).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dynamic,
    /// Property.Final
    Final,
    /// neither dynamic nor final
    Static,
    /// Property.PrivateIndex (managed by Elasticsearch)
    Private { is_final: bool },
}

/// IndexScopedSettings.get for the settings this node knows (None: not
/// registered as far as this node can tell).
fn kind(key: &str) -> Option<Kind> {
    match key {
        INDEX_NUMBER_OF_REPLICAS | INDEX_REFRESH_INTERVAL | TIER_PREFERENCE => Some(Kind::Dynamic),
        crate::time_series::INDEX_TIME_SERIES_END_TIME => Some(Kind::Dynamic),
        // IndexSettings, IndexMetadata.INDEX_ROUTING_PARTITION_SIZE_SETTING: Property.Final
        crate::time_series::INDEX_TIME_SERIES_START_TIME
        | crate::time_series::INDEX_TIME_SERIES_TEMPORALITY_FIELD
        | crate::time_series::INDEX_MAPPING_SYNTHETIC_ID
        | crate::time_series::INDEX_ROUTING_PARTITION_SIZE => Some(Kind::Final),
        crate::settings::INDEX_AUTO_EXPAND_REPLICAS
        | crate::settings::INDEX_ROUTING_REBALANCE_ENABLE
        | crate::settings::INDEX_ROUTING_ALLOCATION_ENABLE => Some(Kind::Dynamic),
        k if crate::allocation_filters::is_filter_setting(k) => Some(Kind::Dynamic),
        k if crate::settings::is_search_limit(k) => Some(Kind::Dynamic),
        k if crate::settings::MAPPING_LIMIT_SETTINGS.contains(&k) => Some(Kind::Dynamic),
        k if crate::translog_settings::TRANSLOG_SETTINGS.contains(&k) => Some(Kind::Dynamic),
        k if crate::merge_scheduler::is_merge_scheduler_setting(k) => Some(Kind::Dynamic),
        // IndexSettings.INDEX_SOFT_DELETES_SETTING: Property.Final
        crate::translog_settings::INDEX_SOFT_DELETES_ENABLED => Some(Kind::Final),
        k if BLOCK_SETTINGS.contains(&k) => Some(Kind::Dynamic),
        // IndexMetadata.INDEX_HIDDEN_SETTING: Dynamic; INDEX_FORMAT_SETTING: Final
        crate::settings::INDEX_HIDDEN => Some(Kind::Dynamic),
        crate::settings::INDEX_FORMAT => Some(Kind::Final),
        // DataStreamFailureStoreDefinition.FAILURE_STORE_DEFINITION_VERSION_SETTING: IndexScope only
        crate::settings::INDEX_FAILURE_STORE_VERSION => Some(Kind::Static),
        INDEX_NUMBER_OF_SHARDS => Some(Kind::Final),
        // IndexSortConfig, IndexSettings.MODE: Property.Final
        k if crate::index_sort::SORT_SETTINGS.contains(&k) => Some(Kind::Final),
        crate::settings::INDEX_MODE | crate::settings::INDEX_ROUTING_PATH => Some(Kind::Final),
        crate::settings::INDEX_LOGSDB_ROUTE_ON_SORT_FIELDS => Some(Kind::Final),
        // IndexSettings.SLICE_ENABLED: Property.Final
        crate::settings::INDEX_SLICE_ENABLED => Some(Kind::Final),
        // IndexSettings.INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS_SETTING
        crate::settings::INDEX_MAPPING_EXCLUDE_SOURCE_VECTORS => Some(Kind::Final),
        // IndexSettings.DISABLE_SEQUENCE_NUMBERS
        crate::settings::INDEX_DISABLE_SEQUENCE_NUMBERS => Some(Kind::Final),
        // IndexSettings.SEQ_NO_INDEX_OPTIONS_SETTING
        crate::settings::INDEX_SEQ_NO_INDEX_OPTIONS => Some(Kind::Final),
        k if crate::settings::CODEC_FORMAT_SETTINGS.contains(&k) => Some(Kind::Final),
        NUMBER_OF_ROUTING_SHARDS => Some(Kind::Static),
        // EngineConfig.INDEX_CODEC_SETTING, the mapping parameter defaults:
        // IndexScope, neither dynamic nor final
        crate::settings::INDEX_CODEC => Some(Kind::Static),
        // Store.INDEX_STORE_STATS_REFRESH_INTERVAL_SETTING: IndexScope only
        crate::settings::INDEX_STORE_STATS_REFRESH_INTERVAL => Some(Kind::Static),
        // IndexModule.INDEX_STORE_TYPE_SETTING: IndexScope and NodeScope
        crate::store_type::INDEX_STORE_TYPE => Some(Kind::Static),
        // IndexSettings.QUERY_STRING_LENIENT_SETTING: IndexScope only
        crate::settings::INDEX_QUERY_STRING_LENIENT => Some(Kind::Static),
        crate::settings::INDEX_QUERY_PARSE_ALLOW_UNMAPPED_FIELDS => Some(Kind::Static),
        // PercolatorFieldMapper.INDEX_MAP_UNMAPPED_FIELDS_AS_TEXT_SETTING: IndexScope only
        crate::settings::INDEX_PERCOLATOR_MAP_UNMAPPED_FIELDS_AS_TEXT => Some(Kind::Static),
        // IndexSettings.WEIGHT_MATCHES_MODE_ENABLED_SETTING: Dynamic
        crate::settings::INDEX_HIGHLIGHT_WEIGHT_MATCHES => Some(Kind::Dynamic),
        crate::settings::INDEX_REQUESTS_CACHE_ENABLE => Some(Kind::Dynamic),
        // IndexSettings.INDEX_SEARCH_IDLE_AFTER: Dynamic
        crate::settings::INDEX_SEARCH_IDLE_AFTER => Some(Kind::Dynamic),
        // IndexMetadata.INDEX_PRIORITY_SETTING: Dynamic
        crate::settings::INDEX_PRIORITY => Some(Kind::Dynamic),
        // IndexSettings.LIFECYCLE_ORIGINATION_DATE_SETTING: Dynamic
        crate::settings::INDEX_LIFECYCLE_ORIGINATION_DATE => Some(Kind::Dynamic),
        // DataStreamsPlugin.LOOK_AHEAD_TIME, LOOK_BACK_TIME and
        // MapperService.INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES_SETTING: Dynamic
        crate::time_series_provider::INDEX_LOOK_AHEAD_TIME
        | crate::time_series_provider::INDEX_LOOK_BACK_TIME
        | crate::time_series_provider::INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES => Some(Kind::Dynamic),
        // IndexSettings.DEFAULT_PIPELINE, FINAL_PIPELINE: Dynamic
        crate::ingest::DEFAULT_PIPELINE_SETTING | crate::ingest::FINAL_PIPELINE_SETTING => Some(Kind::Dynamic),
        k if crate::settings::MAPPING_PARAM_SETTINGS.contains(&k) => Some(Kind::Static),
        // IndexScopedSettings: Setting.groupSetting("index.analysis.",
        // Property.IndexScope) and Setting.groupSetting("index.similarity.",
        // validator, Property.IndexScope)
        k if crate::settings::is_analysis_group_setting(k) => Some(Kind::Static),
        "index.version.created" | "index.version.compatibility" | VERIFIED_BEFORE_CLOSE | VERIFIED_READ_ONLY => {
            Some(Kind::Private { is_final: false })
        }
        RETAINS_UNMAPPED_FIELDS => Some(Kind::Private { is_final: true }),
        // IndexMetadata.INDEX_DIMENSIONS: Dynamic, PrivateIndex;
        // INDEX_DIMENSIONS_TSID_STRATEGY_ENABLED: Final
        crate::settings::INDEX_DIMENSIONS => Some(Kind::Private { is_final: false }),
        crate::settings::INDEX_DIMENSIONS_TSID_STRATEGY_ENABLED => Some(Kind::Final),
        _ => None,
    }
}

fn is_final(key: &str) -> bool {
    matches!(kind(key), Some(Kind::Final | Kind::Private { is_final: true }))
}

fn is_dynamic(key: &str) -> bool {
    kind(key) == Some(Kind::Dynamic)
}

/// Regex.isSimpleMatchPattern
fn is_wildcard(key: &str) -> bool {
    key.contains('*')
}

/// Settings.Builder.normalizePrefix("index."): keys without the prefix
/// that do not end with `*` gain it, replacing a key already given so.
fn normalize_prefix(settings: &BTreeMap<String, SettingRaw>) -> BTreeMap<String, SettingRaw> {
    let mut out = BTreeMap::new();
    let mut replacements = Vec::new();
    for (k, v) in settings {
        if k.starts_with("index.") || k.ends_with('*') {
            out.insert(k.clone(), v.clone());
        } else {
            replacements.push((format!("index.{k}"), v.clone()));
        }
    }
    out.extend(replacements);
    out
}

/// AbstractScopedSettings.isValidDelete
fn is_valid_delete(key: &str, only_dynamic: bool) -> bool {
    !is_final(key) && ((only_dynamic && is_dynamic(key)) || (!only_dynamic && kind(key).is_some()))
}

/// Regex.simpleMatch for one pattern
fn simple_match(pattern: &str, key: &str) -> bool {
    crate::glob::glob_match(pattern, key)
}

/// Setting.validateWithoutDependencies for a value this registry checks.
fn validate_value(key: &str, raw: &SettingRaw) -> Result<(), EsException> {
    if crate::allocation_filters::is_filter_setting(key) {
        let values = match raw {
            SettingRaw::List(l) => l.clone(),
            SettingRaw::Str(s) => crate::allocation_filters::list_value(&es_codec::index_metadata::SettingValue::Str(s.clone())),
            SettingRaw::Null => return Ok(()),
        };
        return crate::allocation_filters::validate_ip_value(key, &values);
    }
    let Some(text) = raw.as_text() else {
        return Ok(());
    };
    match key {
        INDEX_NUMBER_OF_REPLICAS => parse_int_setting(&text, 0, i32::MAX as i64, key).map(|_| ()),
        INDEX_REFRESH_INTERVAL => parse_time_value(&text, key).map(|_| ()),
        crate::settings::INDEX_STORE_STATS_REFRESH_INTERVAL => parse_time_value(&text, key).map(|_| ()),
        crate::settings::INDEX_CODEC => crate::settings::parse_codec(&text).map(|_| ()),
        NUMBER_OF_ROUTING_SHARDS => parse_int_setting(&text, 1, i32::MAX as i64, key).map(|_| ()),
        crate::settings::INDEX_QUERY_STRING_LENIENT
        | crate::settings::INDEX_QUERY_PARSE_ALLOW_UNMAPPED_FIELDS
        | crate::settings::INDEX_PERCOLATOR_MAP_UNMAPPED_FIELDS_AS_TEXT => parse_bool_setting(&text).map(|_| ()),
        crate::settings::INDEX_HIGHLIGHT_WEIGHT_MATCHES => parse_bool_setting(&text).map(|_| ()),
        crate::settings::INDEX_REQUESTS_CACHE_ENABLE => parse_bool_setting(&text).map(|_| ()),
        crate::settings::INDEX_SEARCH_IDLE_AFTER => crate::settings::parse_search_idle_after(&text).map(|_| ()),
        crate::settings::INDEX_PRIORITY => crate::settings::parse_index_priority(&text).map(|_| ()),
        crate::settings::INDEX_LIFECYCLE_ORIGINATION_DATE => crate::settings::parse_lifecycle_origination_date(&text).map(|_| ()),
        crate::time_series_provider::INDEX_LOOK_AHEAD_TIME => crate::time_series_provider::parse_look_time(key, &text)
            .and_then(|_| crate::time_series_provider::validate_look_ahead_update(&text)),
        crate::time_series_provider::INDEX_LOOK_BACK_TIME => crate::time_series_provider::parse_look_time(key, &text).map(|_| ()),
        crate::time_series_provider::INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES => parse_bool_setting(&text).map(|_| ()),
        crate::ingest::DEFAULT_PIPELINE_SETTING | crate::ingest::FINAL_PIPELINE_SETTING => Ok(()),
        k if BLOCK_SETTINGS.contains(&k) => parse_bool_setting(&text).map(|_| ()),
        k if crate::settings::METADATA_SETTINGS.contains(&k) => crate::settings::parse_metadata_setting(k, &text),
        crate::settings::INDEX_AUTO_EXPAND_REPLICAS => crate::settings::parse_auto_expand_replicas(&text).map(|_| ()),
        crate::settings::INDEX_ROUTING_REBALANCE_ENABLE => crate::settings::parse_rebalance_enable(&text),
        crate::settings::INDEX_ROUTING_ALLOCATION_ENABLE => crate::cluster_settings::parse_allocation(&text).map(|_| ()),
        k if crate::settings::is_search_limit(k) => crate::settings::parse_search_limit(k, &text).map(|_| ()),
        k if crate::settings::MAPPING_LIMIT_SETTINGS.contains(&k) => crate::settings::parse_mapping_limit(k, &text),
        k if crate::settings::MAPPING_PARAM_SETTINGS.contains(&k) => crate::settings::parse_mapping_param(k, &text),
        k if crate::settings::is_translog_setting(k) => crate::translog_settings::validate_setting(k, &text),
        k if crate::merge_scheduler::is_merge_scheduler_setting(k) => crate::merge_scheduler::validate_setting(k, &text),
        crate::time_series::INDEX_TIME_SERIES_END_TIME => crate::time_series::parse_date_setting(key, &text).map(|_| ()),
        _ => Ok(()),
    }
}

/// A setting's text as Settings.get gives it (null for a null value).
fn text_of(v: Option<&SettingValue>) -> Option<String> {
    match v {
        Some(SettingValue::Str(s)) => Some(s.clone()),
        Some(SettingValue::List(l)) => Some(format!("[{}]", l.join(", "))),
        None => None,
    }
}

fn to_setting_value(raw: &SettingRaw) -> Option<SettingValue> {
    match raw {
        SettingRaw::Str(s) => Some(SettingValue::Str(s.clone())),
        SettingRaw::List(l) => Some(SettingValue::List(l.clone())),
        SettingRaw::Null => None,
    }
}

/// AbstractScopedSettings.updateSettings(toApply, target, updates, type,
/// onlyDynamic) with `index` as the type: whether the target changed.
fn update_settings(
    to_apply: &BTreeMap<String, SettingRaw>,
    target: &mut BTreeMap<String, SettingValue>,
    index: &str,
    only_dynamic: bool,
) -> Result<bool, EsException> {
    let mut changed = false;
    let mut to_remove: Vec<&str> = Vec::new();
    let mut updates: Vec<(String, SettingValue)> = Vec::new();
    let can_update = |key: &str| !is_final(key) && ((!only_dynamic && kind(key).is_some()) || is_dynamic(key));
    for (key, raw) in to_apply {
        let is_delete = *raw == SettingRaw::Null;
        if is_delete && (is_valid_delete(key, only_dynamic) || key.ends_with('*')) {
            to_remove.push(key);
        } else if kind(key).is_none() {
            return Err(EsException::illegal_argument(format!("{index} setting [{key}], not recognized")));
        } else if !is_delete && can_update(key) {
            validate_value(key, raw)?;
            let value = to_setting_value(raw).expect("not a delete");
            changed |= target.get(key) != Some(&value);
            updates.push((key.clone(), value));
        } else if is_final(key) {
            return Err(EsException::illegal_argument(format!("final {index} setting [{key}], not updateable")));
        } else {
            return Err(EsException::illegal_argument(format!("{index} setting [{key}], not dynamically updateable")));
        }
    }
    // applyDeletes
    for pattern in to_remove {
        let matched: Vec<String> =
            target.keys().filter(|k| simple_match(pattern, k) && is_valid_delete(k, only_dynamic)).cloned().collect();
        for k in matched {
            target.remove(&k);
            changed = true;
        }
    }
    target.extend(updates);
    Ok(changed)
}

/// Index.toString
fn index_string(m: &IndexMetadata) -> String {
    format!("[{}/{}]", m.name, m.uuid())
}

/// Index.hashCode: 31 * name.hashCode() + uuid.hashCode()
fn index_hash(m: &IndexMetadata) -> i32 {
    string_hash_code(&m.name).wrapping_mul(31).wrapping_add(string_hash_code(m.uuid()))
}

/// A HashSet<Index> filled with `positions` (into `metas`) in order:
/// the positions in its iteration order.
fn index_set_order(metas: &[IndexMetadata], positions: &[usize]) -> Vec<usize> {
    let hashes: Vec<i32> = positions.iter().map(|&p| index_hash(&metas[p])).collect();
    hash_code_order(&hashes).into_iter().map(|i| positions[i]).collect()
}

/// AbstractCollection.toString over strings
fn set_string(items: &[String]) -> String {
    format!("[{}]", items.join(", "))
}

impl IndicesService {
    /// TransportUpdateSettingsAction.masterOperation +
    /// MetadataUpdateSettingsService over concrete indices (request order):
    /// one cluster state when any index's settings change, none otherwise
    /// (whether one was published).
    pub fn update_settings(&self, names: &[String], req: &SettingsUpdate) -> Result<bool, EsException> {
        let mut gateway = self.gateway.task();
        let normalized = normalize_prefix(&req.settings);

        // indexScopedSettings.validate(non-wildcard keys, no values, internal
        // and private settings refused): a key this node does not know fails
        // first (D-0004), then the private ones, the first with the others
        // suppressed
        let mut failures = Vec::new();
        for key in normalized.keys().filter(|k| !is_wildcard(k)) {
            match kind(key) {
                None => return Err(EsException::not_supported(format!("index setting [{key}] is not supported yet"))),
                Some(Kind::Private { .. }) => failures.push(EsException::illegal_argument(format!(
                    "can not update private setting [{key}]; this setting is managed by Elasticsearch"
                ))),
                Some(_) => {}
            }
        }
        if let Some(e) = EsException::first_suppressing_others(failures) {
            return Err(e);
        }
        for (key, raw) in &normalized {
            let text = raw.as_text();
            if key == TIER_PREFERENCE && text.is_some() {
                return Err(EsException::not_supported(format!("updating setting [{TIER_PREFERENCE}] is not supported yet")));
            }
        }

        // the settings for closed indices (all) and for open ones (dynamic
        // and wildcards); the others are skipped on open indices
        let closed_settings = normalized.clone();
        let mut open_settings: BTreeMap<String, SettingRaw> = BTreeMap::new();
        let (mut final_skipped, mut non_final_skipped): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        for (key, raw) in &normalized {
            if is_wildcard(key) || is_dynamic(key) {
                open_settings.insert(key.clone(), raw.clone());
            } else if is_final(key) {
                final_skipped.push(key.clone());
            } else {
                non_final_skipped.push(key.clone());
            }
        }

        let services: Vec<Arc<IndexService>> =
            names.iter().map(|n| self.get(n).ok_or_else(|| EsException::index_not_found(n))).collect::<Result<_, _>>()?;
        let original: Vec<IndexMetadata> = services.iter().map(|s| s.metadata()).collect();
        let mut metas = original.clone();
        let (mut open, mut closed): (Vec<usize>, Vec<usize>) = (0..metas.len()).partition(|&i| !services[i].is_closed());

        // HashSet<String> union of the skipped settings (final ones first)
        let skipped: Vec<String> = {
            let all: Vec<String> = final_skipped.iter().chain(&non_final_skipped).cloned().collect();
            let hashes: Vec<i32> = all.iter().map(|k| string_hash_code(k)).collect();
            hash_code_order(&hashes).into_iter().map(|i| all[i].clone()).collect()
        };
        let mut reopened: Vec<usize> = Vec::new();
        if !skipped.is_empty() && !open.is_empty() {
            if req.reopen {
                for p in index_set_order(&metas, &open) {
                    // the request's settings as given, read by the normalized key
                    let existing = &metas[p].settings;
                    let reopen = skipped.iter().any(|s| req.settings.get(s).and_then(SettingRaw::as_text) != text_of(existing.get(s)));
                    if reopen {
                        // the shards are unassigned (INDEX_REOPENED) and the
                        // index is updated as a closed one (a final setting
                        // fails it below); they are assigned again with the
                        // new settings
                        open.retain(|&o| o != p);
                        closed.push(p);
                        reopened.push(p);
                    }
                }
            } else {
                let open_list: Vec<String> = index_set_order(&metas, &open).into_iter().map(|p| index_string(&metas[p])).collect();
                let path_forward = if final_skipped.is_empty() {
                    "You can either resubmit the update with `?reopen=true`, or create a new index with the desired setting(s) and \
                     reindex your data. See https://www.elastic.co/docs/api/doc/elasticsearch/operation/operation-reindex"
                        .to_string()
                } else {
                    format!(
                        "The setting(s) [{}] cannot be modified on an index once it is created. You will need to create a new index \
                         with the desired setting(s) and reindex your data. \
                         See https://www.elastic.co/docs/api/doc/elasticsearch/operation/operation-reindex",
                        set_string(&final_skipped)
                    )
                };
                return Err(EsException::illegal_argument(format!(
                    "Can't update non dynamic setting(s) [{}] for open indices {}. {path_forward}",
                    set_string(&skipped),
                    set_string(&open_list)
                )));
            }
        }

        if let Some(raw) = open_settings.get(INDEX_NUMBER_OF_REPLICAS) {
            // INDEX_NUMBER_OF_REPLICAS_SETTING.get: a null reads as the default
            let replicas = match raw.as_text() {
                Some(text) => parse_int_setting(&text, 0, i32::MAX as i64, INDEX_NUMBER_OF_REPLICAS)?,
                None => 1,
            };
            if !req.preserve_existing {
                // the new replica copies count against the shard limit
                let new_shards: i64 = metas
                    .iter()
                    .map(|m| m.number_of_shards() as i64 * (replicas - m.number_of_replicas() as i64))
                    .sum();
                self.validate_new_shards(new_shards)?;
                for m in metas.iter_mut() {
                    m.settings.insert(INDEX_NUMBER_OF_REPLICAS.to_string(), SettingValue::Str(replicas.to_string()));
                    m.version += 1;
                }
            }
        }

        // updateIndexSettings: open indices take the dynamic settings, closed
        // ones all of them
        for (positions, to_apply, only_dynamic) in [(&open, &open_settings, true), (&closed, &closed_settings, false)] {
            for p in index_set_order(&metas, positions) {
                // a closed index takes its static settings when it opens
                // again (its mapping is built anew below); reading the
                // routing shards warns before they are validated
                if !only_dynamic && to_apply.contains_key(NUMBER_OF_ROUTING_SHARDS) {
                    crate::settings::warn_routing_shards_deprecated();
                }
                let before = metas[p].settings.clone();
                let mut target = before.clone();
                let name = metas[p].name.clone();
                if update_settings(to_apply, &mut target, &name, only_dynamic)? {
                    if req.preserve_existing {
                        target.extend(before.clone());
                    }
                    // index.number_of_replicas must keep a value
                    target.entry(INDEX_NUMBER_OF_REPLICAS.to_string()).or_insert_with(|| SettingValue::Str("1".into()));
                    // a wildcard reset reaching a setting whose removal this
                    // node does not model
                    for (k, v) in &before {
                        let kept = target.get(k) == Some(v);
                        let modelled = k == INDEX_REFRESH_INTERVAL
                            || k == TIER_PREFERENCE
                            || k == crate::settings::INDEX_AUTO_EXPAND_REPLICAS
                            || k == crate::settings::INDEX_ROUTING_REBALANCE_ENABLE
                            || k == crate::settings::INDEX_QUERY_STRING_LENIENT
                            || k == crate::settings::INDEX_QUERY_PARSE_ALLOW_UNMAPPED_FIELDS
                            || k == crate::settings::INDEX_PERCOLATOR_MAP_UNMAPPED_FIELDS_AS_TEXT
                            || k == crate::settings::INDEX_HIGHLIGHT_WEIGHT_MATCHES
                            || k == crate::settings::INDEX_REQUESTS_CACHE_ENABLE
                            || k == crate::settings::INDEX_SEARCH_IDLE_AFTER
                            || k == crate::settings::INDEX_PRIORITY
                            || k == crate::settings::INDEX_LIFECYCLE_ORIGINATION_DATE
                            || k == crate::time_series_provider::INDEX_LOOK_AHEAD_TIME
                            || k == crate::time_series_provider::INDEX_LOOK_BACK_TIME
                            || k == crate::time_series_provider::INDEX_MAPPING_COMBINE_DYNAMIC_UPDATES
                            || k == crate::ingest::DEFAULT_PIPELINE_SETTING
                            || k == crate::ingest::FINAL_PIPELINE_SETTING
                            || crate::settings::is_search_limit(k)
                            || crate::settings::MAPPING_LIMIT_SETTINGS.contains(&k.as_str())
                            || crate::translog_settings::TRANSLOG_SETTINGS.contains(&k.as_str())
                            || crate::merge_scheduler::is_merge_scheduler_setting(k)
                            || crate::allocation_filters::is_filter_setting(k)
                            || k == crate::time_series::INDEX_TIME_SERIES_END_TIME
                            || BLOCK_SETTINGS.contains(&k.as_str())
                            || (k == INDEX_NUMBER_OF_REPLICAS && to_apply.contains_key(k));
                        if !kept && !modelled && !to_apply.contains_key(k) {
                            return Err(EsException::not_supported(format!(
                                "a wildcard reset of index setting [{k}] is not supported yet"
                            )));
                        }
                    }
                    // indexScopedSettings.validate(finalSettings, true): the
                    // end time's validator reads the start time
                    let get = |k: &str| text_of(target.get(k));
                    // the routing shards' validator reads number_of_shards
                    // (the index's routing keeps the number it was created
                    // with: IndexMetadata.routingNumShards)
                    if let Some(text) = get(NUMBER_OF_ROUTING_SHARDS) {
                        let routing = parse_int_setting(&text, 1, i32::MAX as i64, NUMBER_OF_ROUTING_SHARDS)? as i32;
                        crate::settings::validate_routing_shards(routing, metas[p].number_of_shards() as i32)?;
                    }
                    if let Some(text) = get(crate::time_series::INDEX_TIME_SERIES_END_TIME) {
                        let end = crate::time_series::parse_date_setting(crate::time_series::INDEX_TIME_SERIES_END_TIME, &text)?;
                        crate::time_series::validate_end_time(end, &get)?;
                    }
                    metas[p].settings = target;
                    metas[p].version += 1;
                }
            }
        }

        // validateTranslogRetentionSettings and validateStoreTypeSetting
        // over the updated settings of every index, when the request names
        // a retention setting
        let retention = [crate::translog_settings::INDEX_TRANSLOG_RETENTION_AGE, crate::translog_settings::INDEX_TRANSLOG_RETENTION_SIZE];
        if retention.iter().any(|k| normalized.contains_key(*k)) {
            for m in &metas {
                crate::translog_settings::validate_translog_retention(&|k| m.settings.contains_key(k))?;
                crate::store_type::validate_store_type_setting(text_of(m.settings.get(crate::store_type::INDEX_STORE_TYPE)).as_deref());
            }
        }

        // the settings versions of the indices whose settings changed
        let mut changed = vec![false; metas.len()];
        for (i, (m, o)) in metas.iter_mut().zip(&original).enumerate() {
            if m.settings != o.settings {
                changed[i] = true;
                m.settings_version += 1;
                m.version += 1;
            }
        }
        // the cluster blocks follow the settings; a block changes only with
        // its setting, so with the settings of its index
        for (p, meta) in metas.iter_mut().enumerate() {
            maybe_update_cluster_blocks(&open_settings, &original[p], meta, services[p].is_closed());
        }
        if !changed.contains(&true) {
            return Ok(false);
        }
        // IndicesService.verifyIndexMetadata(updated, updated) for each
        // closed index: an index service is built with the updated settings
        // (its analyzers) and the mapping merged into it (MAPPING_RECOVERY);
        // its failure fails the update. The closed indices and those to
        // reopen keep what was built: their shards start with it.
        let mut rebuilt: Vec<Option<Arc<Mapping>>> = vec![None; metas.len()];
        for &p in &closed {
            let mapping = super::build_mapping(&metas[p]).map_err(|(e, _)| e)?;
            super::index_engine_settings(&metas[p], &mapping)?;
            if changed[p] || reopened.contains(&p) {
                rebuilt[p] = Some(Arc::new(mapping));
            }
        }
        // verifyIndexMetadata(current, updated): a time_series index's
        // settings update consumer takes the new end time
        for (i, meta) in metas.iter().enumerate() {
            let before = |k: &str| text_of(original[i].settings.get(k));
            let after = |k: &str| text_of(meta.settings.get(k));
            let key = crate::time_series::INDEX_TIME_SERIES_END_TIME;
            if changed[i] && crate::settings::settings_index_mode(&before) == crate::settings::IndexMode::TimeSeries && before(key) != after(key) {
                let current = crate::time_series::date_setting(key, &before)?;
                crate::time_series::update_end_time(current, crate::time_series::date_setting(key, &after)?)?;
            }
        }
        // the batch's reroute (the state changed): adaptAutoExpandReplicas
        // over the open and verified-closed indices, of which only those
        // whose settings changed can differ from their desired replicas
        let node = self.local_node();
        for (i, meta) in metas.iter_mut().enumerate() {
            if changed[i] {
                super::adapt_auto_expand_replicas(meta, &node);
            }
        }
        let changed_metas: Vec<IndexMetadata> =
            metas.iter().zip(&changed).filter(|(_, &c)| c).map(|(m, _)| m.clone()).collect();
        gateway.publish(&self.owned_with(&changed_metas), &[]).map_err(publish_failed)?;
        // the data nodes apply the new metadata (and record it with the index)
        for meta in changed_metas {
            self.record_and_apply(&services, meta)?;
        }
        for (p, mapping) in rebuilt.into_iter().enumerate() {
            if let Some(mapping) = mapping {
                if reopened.contains(&p) {
                    self.unassign_shards(&services[p])?;
                }
                services[p].replace_mapping(mapping);
            }
        }
        if reopened.is_empty() {
            drop(gateway);
            // the batch's reroute: primaries the enable decider kept
            // unassigned may be allocated now
            for (i, svc) in services.iter().enumerate() {
                if changed[i] && svc.has_unassigned_primary() {
                    self.allocate_unassigned(svc, false)?;
                }
            }
            return Ok(true);
        }
        // the reroute assigns the unassigned shards again
        let targets: Vec<Arc<IndexService>> = reopened.iter().map(|&p| services[p].clone()).collect();
        let current: Vec<IndexMetadata> = targets.iter().map(|s| s.metadata()).collect();
        self.reassign(&mut gateway, &targets, current)?;
        drop(gateway);
        for target in &targets {
            if let Some(svc) = self.get(target.name()) {
                // a recovery that fails leaves the primaries unassigned
                // (their stores kept) once the retries are spent
                if let Err(e) = self.run_shard_start_hook(&svc) {
                    self.fail_started_primaries(&svc, &e, true)?;
                }
            }
        }
        Ok(true)
    }
}


/// maybeUpdateClusterBlock for each APIBlock whose setting the request
/// names (a wildcard reset names none, and leaves the blocks as they were):
/// adding a write-level block puts index.verified_read_only again on an
/// index verified before the request; removing one when no write-level
/// block is left (a closed index keeps its closed block, which is one)
/// removes it. Each is a metadata put (version + 1), made after the
/// settings versions were counted.
fn maybe_update_cluster_blocks(
    open_settings: &BTreeMap<String, SettingRaw>,
    before: &IndexMetadata,
    meta: &mut IndexMetadata,
    closed: bool,
) {
    let verified_before = before.setting(VERIFIED_READ_ONLY) == Some("true");
    let mut present: Vec<bool> = API_BLOCKS.iter().map(|(_, key, _)| before.setting(key) == Some("true")).collect();
    for (i, (_, key, block)) in API_BLOCKS.iter().enumerate() {
        let Some(raw) = open_settings.get(*key) else {
            continue;
        };
        let update = raw.as_text().as_deref() == Some("true");
        if update == present[i] {
            continue;
        }
        present[i] = update;
        if !block.contains(BlockLevel::Write) {
            continue;
        }
        if update {
            if verified_before {
                meta.settings.insert(VERIFIED_READ_ONLY.to_string(), SettingValue::Str("true".into()));
                meta.version += 1;
            }
        } else {
            let write_left =
                closed || API_BLOCKS.iter().zip(&present).any(|((_, _, b), &on)| on && b.contains(BlockLevel::Write));
            if !write_left {
                meta.settings.remove(VERIFIED_READ_ONLY);
                meta.version += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(pairs: &[(&str, Option<&str>)]) -> BTreeMap<String, SettingRaw> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.map(|v| SettingRaw::Str(v.into())).unwrap_or(SettingRaw::Null)))
            .collect()
    }

    fn stored(pairs: &[(&str, &str)]) -> BTreeMap<String, SettingValue> {
        pairs.iter().map(|(k, v)| (k.to_string(), SettingValue::Str(v.to_string()))).collect()
    }

    #[test]
    fn normalizes_the_index_prefix_like_settings_builder() {
        let n = normalize_prefix(&raw(&[("number_of_replicas", Some("1")), ("index.number_of_replicas", Some("2")), ("blocks.*", None)]));
        assert_eq!(n, raw(&[("blocks.*", None), ("index.number_of_replicas", Some("1"))]));
    }

    #[test]
    fn updates_settings_like_abstract_scoped_settings() {
        let mut target = stored(&[("index.number_of_replicas", "0"), ("index.refresh_interval", "10s"), ("index.number_of_shards", "1")]);
        let apply = raw(&[("index.refresh_interval", None), ("index.number_of_replicas", Some("1"))]);
        assert_eq!(update_settings(&apply, &mut target, "i", true), Ok(true));
        assert_eq!(target, stored(&[("index.number_of_replicas", "1"), ("index.number_of_shards", "1")]));
        let err = |apply: &[(&str, Option<&str>)], only_dynamic: bool| {
            update_settings(&raw(apply), &mut stored(&[]), "i", only_dynamic).unwrap_err().reason
        };
        assert_eq!(err(&[("index.number_of_shards", Some("2"))], false), "final i setting [index.number_of_shards], not updateable");
        assert_eq!(err(&[("index.number_of_shards", None)], false), "final i setting [index.number_of_shards], not updateable");
        assert_eq!(err(&[("index.slice.enabled", Some("false"))], false), "final i setting [index.slice.enabled], not updateable");
        assert_eq!(err(&[("index.number_of_routing_shards", Some("2"))], true), "i setting [index.number_of_routing_shards], not dynamically updateable");
        assert_eq!(err(&[("index.foo*", Some("x"))], true), "i setting [index.foo*], not recognized");
        assert_eq!(
            err(&[("index.refresh_interval", Some("abc"))], true),
            "failed to parse setting [index.refresh_interval] with value [abc] as a time value: unit is missing or unrecognized"
        );
        // a wildcard reset removes the dynamic settings it matches
        let mut target = stored(&[("index.refresh_interval", "1s"), ("index.number_of_shards", "1")]);
        assert_eq!(update_settings(&raw(&[("index.*", None)]), &mut target, "i", true), Ok(true));
        assert_eq!(target, stored(&[("index.number_of_shards", "1")]));
        assert_eq!(update_settings(&raw(&[("index.refresh_*", None)]), &mut target, "i", true), Ok(false));
    }
}
