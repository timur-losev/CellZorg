// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/indices/rollover/TransportRolloverAction.java (masterOperation, markForLazyRollover,
//     buildStats, RolloverExecutor.executeTask)
//   action/admin/indices/rollover/MetadataRolloverService.java (validate, resolveRolloverNames,
//     resolveAliasRolloverNames, rolloverAlias, prepareCreateIndexRequest, rolloverAliasToNewIndex,
//     checkNoDuplicatedAliasInIndexTemplate)
//   cluster/metadata/IndexAbstraction.java (Alias: the write index, Type display names)
//   cluster/metadata/ProjectMetadata.java (Builder.put(IndexMetadata.Builder): the version)
//
// A rollover over an alias: the alias's write index is the source, a new
// index (the source's provided name with its counter incremented, or the
// name the request gives) takes the alias over, and the source records
// the conditions that were met. Elasticsearch checks the conditions on a
// stats response first, then again in the cluster state task with the
// names resolved anew; this node holds the cluster state lock from the
// resolution to the publication, so the second resolution finds what the
// first did. The new index, the alias swap and the source's rollover info
// go out in one publication, as the task's one cluster state.
//
// Data streams (and aliases of data streams) are not rolled over here:
// this node creates no data stream indices.

use std::collections::BTreeSet;

use es_codec::index_metadata::{AliasMetadata, IndexMetadata, RolloverInfo};

use super::*;
use crate::aliases::{apply_alias_actions, AliasAction, AliasProject};
use crate::rollover::{generate_rollover_index_name, ConditionResults, RolloverConditions, Stats};
use crate::stats::{CommonStatsFlags, Flag};

/// RolloverRequest, its create index request without a name
#[derive(Debug, Clone, Default)]
pub struct RolloverRequest {
    pub target: String,
    /// the new index's name as the request gives it, date math unresolved
    pub new_index_name: Option<String>,
    pub conditions: RolloverConditions,
    /// the new index's settings, mapping and aliases
    pub create: CreateIndexRequest,
    pub dry_run: bool,
    pub lazy: bool,
}

/// What RolloverResponse reports, and the index a rollover created.
pub struct RolloverOutcome {
    pub old_index: String,
    pub new_index: String,
    pub conditions: ConditionResults,
    pub dry_run: bool,
    pub rolled_over: bool,
    pub created: Option<Arc<IndexService>>,
}

impl IndicesService {
    /// TransportRolloverAction.masterOperation and the rollover task for an
    /// alias. `resolve_date_math` resolves the new index's name and the
    /// templates' alias names.
    pub fn rollover(
        &self,
        req: &RolloverRequest,
        validate_filter: &FilterValidator,
        resolve_date_math: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<RolloverOutcome, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        // resolveRolloverNames: validate, then resolveAliasRolloverNames
        let (source, alias_meta) = self.rollover_write_index(&req.target, &streams)?;
        let source_meta = source.metadata();
        let source_provided = source_meta.setting("index.provided_name").unwrap_or(&source_meta.name).to_string();
        let unresolved = match &req.new_index_name {
            Some(name) => name.clone(),
            None => generate_rollover_index_name(&source_provided, resolve_date_math)?,
        };
        let rollover_name = resolve_date_math(&unresolved)?;
        self.check_new_index_name(&rollover_name, &streams)?;
        if req.lazy {
            // markForLazyRollover: an alias is no data stream
            let message = if req.conditions.has_conditions() {
                "Lazy rollover can be applied only on a data stream with no conditions. Please remove the query parameter 'lazy'."
            } else {
                "Lazy rollover can be applied only on a data stream. Please remove the query parameter 'lazy'."
            };
            return Err(EsException::illegal_argument(message));
        }
        let stats = rollover_stats(&source, &source_meta)?;
        let results = req.conditions.evaluate(Some(&stats), now_millis());
        let trial = RolloverOutcome {
            old_index: source_meta.name.clone(),
            new_index: rollover_name.clone(),
            conditions: results.clone(),
            dry_run: req.dry_run,
            rolled_over: false,
            created: None,
        };
        if req.dry_run || !req.conditions.are_conditions_met(&results) {
            return Ok(trial);
        }
        // RolloverExecutor.executeTask, then rolloverAlias
        let met_conditions = req.conditions.met(&results);
        let explicit_write_index = alias_meta.write_index == Some(true);
        let is_hidden = match req.create.settings.get("index.hidden").map(|v| v.as_text()) {
            None => None,
            Some(Some(v)) if v == "true" => Some(true),
            Some(Some(v)) if v == "false" => Some(false),
            Some(v) => {
                return Err(EsException::illegal_argument(format!(
                    "Failed to parse value [{}] as only [true] or [false] are allowed.",
                    v.unwrap_or_else(|| "null".into())
                )))
            }
        };
        if is_hidden == Some(true) {
            return Err(EsException::not_supported(format!(
                "rolling over [{}] into a hidden index is not supported yet",
                req.target
            )));
        }
        check_no_duplicated_alias_in_index_template(&gateway, &rollover_name, &req.target)?;
        // prepareCreateIndexRequest: the request's settings, mapping and
        // aliases under the resolved name, the unresolved one provided; the
        // creation itself waits for no shards
        let mut create = req.create.clone();
        create.name = rollover_name.clone();
        create.provided_name = (unresolved != rollover_name).then_some(unresolved);
        create.wait_for_active_shards = None;
        let alias = req.target.clone();
        let source_name = source_meta.name.clone();
        let read_only: BTreeSet<String> = self.foreign.keys().cloned().collect();
        let swap = |new: &mut IndexMetadata, owned: &[IndexMetadata], streams: &DataStreams| {
            // rolloverAliasToNewIndex: an explicit write index moves to the
            // new index; otherwise the alias leaves the source. The source's
            // filter and routings do not come along.
            let to_new = AliasMetadata {
                write_index: explicit_write_index.then_some(true),
                is_hidden: alias_meta.is_hidden,
                ..AliasMetadata::default()
            };
            let mut actions = vec![AliasAction::Add { index: new.name.clone(), alias: alias.clone(), metadata: to_new }];
            actions.push(if explicit_write_index {
                let from_old = AliasMetadata { write_index: Some(false), is_hidden: alias_meta.is_hidden, ..AliasMetadata::default() };
                AliasAction::Add { index: source_name.clone(), alias: alias.clone(), metadata: from_old }
            } else {
                AliasAction::Remove { index: source_name.clone(), alias: alias.clone(), must_exist: None }
            });
            // applyCreateIndexRequest leaves the new index before the
            // reroute that assigns its primaries (one version less)
            let mut indices: BTreeMap<String, IndexMetadata> = owned.iter().map(|m| (m.name.clone(), m.clone())).collect();
            let mut before_reroute = new.clone();
            before_reroute.version -= 1;
            indices.insert(new.name.clone(), before_reroute);
            let project = AliasProject { indices, read_only: read_only.clone(), streams };
            let update = apply_alias_actions(&project, &actions, validate_filter)?;
            let mut changed = Vec::new();
            for mut m in update.changed {
                if m.name == new.name {
                    // the reroute
                    m.version += 1;
                    *new = m;
                } else {
                    changed.push(m);
                }
            }
            // putRolloverInfo, put into the project (one version on)
            let source = match changed.iter_mut().find(|m| m.name == source_name) {
                Some(m) => m,
                None => {
                    let m = owned.iter().find(|m| m.name == source_name).expect("the source is served here").clone();
                    changed.push(m);
                    changed.last_mut().expect("just pushed")
                }
            };
            source.rollover_infos.insert(
                alias.clone(),
                RolloverInfo { alias: alias.clone(), met_conditions: met_conditions.clone(), time: now_millis() },
            );
            source.version += 1;
            Ok(changed)
        };
        let created = self.create_index_locked(gateway, &create, validate_filter, resolve_date_math, None, Some(&swap))?;
        // the response carries resultsIncludingDecreaseShards, a copy
        let conditions = trial.conditions.copied();
        Ok(RolloverOutcome { rolled_over: true, created: Some(created), dry_run: false, conditions, ..trial })
    }

    /// MetadataRolloverService.validate for the target, then the alias's
    /// write index (IndexAbstraction.Alias: the index the alias marks as
    /// its write index, else its only index unless that one says it is
    /// not) and the alias's metadata there.
    fn rollover_write_index(&self, target: &str, streams: &DataStreams) -> Result<(Arc<IndexService>, AliasMetadata), EsException> {
        if streams.streams.iter().any(|s| s.name == target) {
            return Err(EsException::not_supported(format!("rolling over data stream [{target}] is not supported yet")));
        }
        if streams.aliases.iter().any(|a| a == target) {
            return Err(EsException::not_supported(format!(
                "rolling over data stream alias [{target}] is not supported yet"
            )));
        }
        let holders: Vec<(Arc<IndexService>, AliasMetadata)> = self
            .all()
            .into_iter()
            .filter_map(|svc| {
                let alias = svc.metadata.lock().unwrap().aliases.get(target).cloned();
                alias.map(|a| (svc, a))
            })
            .collect();
        let foreign_holder = self.foreign.iter().find(|(_, f)| f.aliases.contains_key(target));
        if holders.is_empty() && foreign_holder.is_none() {
            if self.get(target).is_some() || self.foreign.contains_key(target) {
                return Err(EsException::illegal_argument(
                    "rollover target is a [concrete index] but one of [alias,data_stream] was expected",
                ));
            }
            return Err(EsException::new(
                "resource_not_found_exception",
                format!("rollover target [{target}] does not exist"),
                404,
            ));
        }
        if let Some((name, _)) = foreign_holder {
            return Err(EsException::not_supported(format!(
                "rolling over alias [{target}], which points to the read-only index [{name}], is not supported yet"
            )));
        }
        let explicit: Vec<&(Arc<IndexService>, AliasMetadata)> =
            holders.iter().filter(|(_, a)| a.write_index == Some(true)).collect();
        let write = match explicit.as_slice() {
            [one] => Some((*one).clone()),
            [] if holders.len() == 1 && holders[0].1.write_index.is_none() => Some(holders[0].clone()),
            _ => None,
        };
        write.ok_or_else(|| {
            EsException::illegal_argument(format!("rollover target [{target}] does not point to a write index"))
        })
    }
}

/// TransportRolloverAction.buildStats over the source's shards (each a
/// primary here): the primaries' documents and sizes, the largest shard's.
fn rollover_stats(source: &IndexService, meta: &IndexMetadata) -> Result<Stats, EsException> {
    let shards = source.shard_stats(&CommonStatsFlags::from_flags(&[Flag::Docs, Flag::Indexing]))?;
    let mut stats = Stats {
        index_created: meta.setting("index.creation_date").and_then(|d| d.parse().ok()).unwrap_or(0),
        ..Stats::default()
    };
    let mut total = crate::stats::DocsStats::default();
    for (_, shard) in &shards {
        let docs = shard.common_stats.docs.clone().unwrap_or_default();
        stats.max_primary_shard_size = stats.max_primary_shard_size.max(docs.total_size_in_bytes);
        stats.max_primary_shard_docs = stats.max_primary_shard_docs.max(docs.count);
        total.add(&docs);
    }
    stats.num_docs = total.count;
    stats.index_size = total.total_size_in_bytes;
    Ok(stats)
}

/// MetadataRolloverService.checkNoDuplicatedAliasInIndexTemplate: the
/// templates the new index takes may not hold the alias.
fn check_no_duplicated_alias_in_index_template(gateway: &GatewayState, index: &str, alias: &str) -> Result<(), EsException> {
    let duplicated = |keys: Vec<&str>, template: &str| {
        EsException::illegal_argument(format!(
            "Rollover alias [{alias}] can point to multiple indices, found duplicated alias [[{}]] in index template [{template}]",
            keys.join(", ")
        ))
    };
    match crate::index_templates::creation_templates(gateway, index)? {
        crate::index_templates::CreationTemplates::None => {}
        crate::index_templates::CreationTemplates::Composable { name, template, templates } => {
            let composed = crate::index_templates::CreationTemplates::Composable { name: name.clone(), template, templates };
            for map in composed.alias_maps()? {
                if map.iter().any(|(a, _)| a == alias) {
                    return Err(duplicated(map.iter().map(|(a, _)| a.as_str()).collect(), &name));
                }
            }
        }
        crate::index_templates::CreationTemplates::Legacy(list) => {
            for (name, template) in &list {
                if template.aliases.iter().any(|(a, _)| a == alias) {
                    return Err(duplicated(template.aliases.iter().map(|(a, _)| a.as_str()).collect(), name));
                }
            }
        }
    }
    Ok(())
}
