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
//   action/admin/indices/rollover/MetadataRolloverService.java (rolloverDataStream,
//     resolveDataStreamRolloverNames, prepareDataStreamCreateIndexRequest,
//     withShardSizeForecastForWriteIndex)
//   cluster/metadata/DataStream.java (nextWriteIndexAndGeneration, ensureNotReplicated)
//   cluster/metadata/IndexMetadataStats.java (fromStatsResponse)
//   action/admin/indices/rollover/LazyRolloverAction.java (masterOperation, LazyRolloverExecutor)
//   cluster/metadata/MetadataDataStreamsService.java (setRolloverOnWrite)
//   action/admin/indices/rollover/TransportRolloverAction.java (initializeFailureStore),
//     MetadataRolloverService.java (NON_EXISTENT_SOURCE, the failure store rollover)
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
// A rollover over a data stream (MetadataRolloverService.rolloverDataStream)
// creates the next generation's backing index from the data stream's
// template and makes it the write index; aliases of data streams are not
// rolled over here.

use std::collections::BTreeSet;

use es_codec::index_metadata::{AliasMetadata, IndexMetadata, RolloverInfo};

use super::*;
use crate::aliases::{apply_alias_actions, AliasAction, AliasProject};
use crate::rollover::{generate_rollover_index_name, ConditionResults, RolloverConditions, Stats};
use crate::stats::{CommonStatsFlags, Flag};

/// MetadataRolloverService.NON_EXISTENT_SOURCE: the source a rollover that
/// initializes a failure store reports
const NON_EXISTENT_SOURCE: &str = "_none_";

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
    /// the target's ::failures selector (a data stream's failure store)
    pub failure_store: bool,
}

/// What RolloverResponse reports, and the index a rollover created.
pub struct RolloverOutcome {
    pub old_index: String,
    pub new_index: String,
    pub conditions: ConditionResults,
    pub dry_run: bool,
    pub rolled_over: bool,
    pub created: Option<Arc<IndexService>>,
    /// a lazy rollover: the data stream marked to roll over on its next
    /// write (or, with dry_run, what that would name)
    pub lazy: bool,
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
        if let Some(ds) = streams.streams.iter().find(|s| s.name == req.target).cloned() {
            return self.rollover_data_stream(gateway, req, &ds, &streams, validate_filter, resolve_date_math, false);
        }
        if let Some(alias) = streams.aliases.iter().find(|a| a.name == req.target) {
            return self.refuse_data_stream_alias_rollover(req, alias, &streams, resolve_date_math);
        }
        if req.failure_store {
            // TransportRolloverAction.masterOperation, past the validation
            self.rollover_write_index(&req.target, &streams)?;
            return Err(EsException::new(
                "illegal_state_exception",
                "Rolling over failure stores is only possible on data streams.",
                500,
            ));
        }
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
            lazy: false,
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

    /// TransportRolloverAction.masterOperation and MetadataRolloverService.
    /// rolloverDataStream for a data stream: the next generation's backing
    /// index, created from the data stream's template, becomes its write
    /// index; the old write index records the rollover and its stats, the
    /// new one the shard size forecast, all in one publication.
    fn rollover_data_stream(
        &self,
        gateway: std::sync::MutexGuard<'_, GatewayState>,
        req: &RolloverRequest,
        ds: &crate::gateway::DataStreamInfo,
        streams: &DataStreams,
        validate_filter: &FilterValidator,
        resolve_date_math: &dyn Fn(&str) -> Result<String, EsException>,
        on_write: bool,
    ) -> Result<RolloverOutcome, EsException> {
        // validate
        if req.new_index_name.as_deref().is_some_and(|n| !n.is_empty()) {
            return Err(EsException::illegal_argument("new index name may not be specified when rolling over a data stream"));
        }
        if !req.create.settings.is_empty() || !req.create.aliases.is_empty() || req.create.mapping.is_some() {
            return Err(EsException::illegal_argument(
                "aliases, mappings, and index settings may not be specified when rolling over a data stream",
            ));
        }
        if req.failure_store {
            return self.rollover_failure_store(gateway, req, ds, streams, validate_filter, resolve_date_math, false);
        }
        let Some(source_name) = ds.indices.last().cloned() else {
            return Err(EsException::illegal_argument(format!("rollover target [{}] does not point to a write index", ds.name)));
        };
        // resolveDataStreamRolloverNames: nextWriteIndexAndGeneration
        if ds.replicated {
            return Err(EsException::illegal_argument(format!(
                "data stream [{}] cannot be rolled over, because it is a replicated data stream",
                ds.name
            )));
        }
        let now = now_millis() as i64;
        let taken = |name: &str| {
            self.get(name).is_some()
                || self.foreign.contains_key(name)
                || self.has_alias(name, streams)
                || streams.streams.iter().any(|s| s.name == name)
        };
        let mut generation = ds.generation;
        let rollover_name = loop {
            generation += 1;
            let name = crate::data_streams::default_backing_index_name(&ds.name, generation, now);
            if !taken(&name) {
                break name;
            }
        };
        self.check_new_index_name(&rollover_name, streams)?;
        if req.lazy {
            if req.conditions.has_conditions() {
                return Err(EsException::illegal_argument(
                    "Lazy rollover can be used only without any conditions. Please remove the conditions from the request body or the query parameter 'lazy'.",
                ));
            }
            // markForLazyRollover: a dry run names what the rollover would
            // do; otherwise MetadataDataStreamsService.setRolloverOnWrite
            let outcome = RolloverOutcome {
                old_index: source_name,
                new_index: rollover_name,
                conditions: ConditionResults::default(),
                dry_run: req.dry_run,
                rolled_over: false,
                created: None,
                lazy: true,
            };
            if !req.dry_run {
                self.set_rollover_on_write(gateway, &ds.name)?;
            }
            return Ok(outcome);
        }
        let Some(source) = self.get(&source_name) else {
            return Err(EsException::not_supported(format!(
                "rolling over data stream [{}], whose write index [{source_name}] this node serves read-only, is not supported yet",
                ds.name
            )));
        };
        let source_meta = source.metadata();
        let (stats, index_stats) = rollover_stats_with_metadata_stats(&source, &source_meta)?;
        let results = req.conditions.evaluate(Some(&stats), now_millis());
        let trial = RolloverOutcome {
            old_index: source_name.clone(),
            new_index: rollover_name.clone(),
            conditions: results.clone(),
            dry_run: req.dry_run,
            rolled_over: false,
            created: None,
            lazy: false,
        };
        if req.dry_run || !req.conditions.are_conditions_met(&results) {
            return Ok(trial);
        }
        // rolloverDataStream
        if ds.system {
            return Err(EsException::illegal_argument(format!("no system data stream descriptor found for data stream [{}]", ds.name)));
        }
        // a time_series data stream's new backing index starts where its
        // write index ends (the provider reads it at creation);
        // downgradeBrokenTsdbBackingIndices touches only indices created
        // before FIRST_DETACHED_INDEX_VERSION, which this node never makes
        if ds.has_overrides {
            // getEffectiveIndexTemplate merges them into the template
            return Err(EsException::not_supported(format!(
                "rolling over data stream [{}], which has settings or mappings of its own, is not supported yet",
                ds.name
            )));
        }
        let met_conditions = req.conditions.met(&results);
        // prepareDataStreamCreateIndexRequest: HIDDEN_INDEX_SETTINGS, the
        // data stream's template as the matching one; no wait for shards
        let mut settings = BTreeMap::new();
        settings.insert(crate::settings::INDEX_HIDDEN.to_string(), crate::settings::SettingRaw::Str("true".into()));
        let create = CreateIndexRequest {
            name: rollover_name,
            settings,
            data_stream: Some(ds.name.clone()),
            data_stream_generation: Some(generation),
            ..Default::default()
        };
        let backing: Vec<String> = ds.indices.clone();
        let ds_name = ds.name.clone();
        let also = |new: &mut IndexMetadata, owned: &[IndexMetadata], _: &DataStreams| {
            // the source: putRolloverInfo and its stats, put into the
            // project (one version on)
            let mut source = owned.iter().find(|m| m.name == source_name).expect("the source is served here").clone();
            source.rollover_infos.insert(
                ds_name.clone(),
                RolloverInfo { alias: ds_name.clone(), met_conditions: met_conditions.clone(), time: now_millis() },
            );
            // LazyRolloverExecutor passes no stats: the source's are cleared
            source.stats = (!on_write).then(|| index_stats.clone());
            source.version += 1;
            // withShardSizeForecastForWriteIndex over the backing indices
            // with stats (the read-only ones' are not read)
            let (mut total, mut shards) = (0i64, 0i64);
            for name in &backing {
                let stats = if *name == source.name { source.stats.as_ref() } else { owned.iter().find(|m| m.name == *name).and_then(|m| m.stats.as_ref()) };
                if let Some(s) = stats {
                    total += s.total_size_in_bytes;
                    shards += s.shard_count as i64;
                }
            }
            if shards > 0 {
                new.shard_size_forecast = Some(total / shards);
            }
            Ok(vec![source])
        };
        let created = self.create_index_locked(gateway, &create, validate_filter, resolve_date_math, None, Some(&also))?;
        let conditions = trial.conditions.copied();
        Ok(RolloverOutcome { rolled_over: true, created: Some(created), dry_run: false, conditions, ..trial })
    }

    /// The rollover of a data stream's failure store (the ::failures
    /// selector): TransportRolloverAction.masterOperation (the lazy
    /// marking; initializeFailureStore for a failure store without indices,
    /// which takes no conditions and reads no stats) and
    /// MetadataRolloverService.rolloverDataStream with isFailureStoreRollover
    /// (createFailureStoreIndex, rolloverFailureStore, then the failure
    /// store's rollover_on_write cleared). The source of a failure store
    /// without indices is "_none_".
    fn rollover_failure_store(
        &self,
        gateway: std::sync::MutexGuard<'_, GatewayState>,
        req: &RolloverRequest,
        ds: &crate::gateway::DataStreamInfo,
        streams: &DataStreams,
        validate_filter: &FilterValidator,
        resolve_date_math: &dyn Fn(&str) -> Result<String, EsException>,
        on_write: bool,
    ) -> Result<RolloverOutcome, EsException> {
        // resolveDataStreamRolloverNames: nextWriteIndexAndGeneration
        if ds.replicated {
            return Err(EsException::illegal_argument(format!(
                "data stream [{}] cannot be rolled over, because it is a replicated data stream",
                ds.name
            )));
        }
        let now = now_millis() as i64;
        let taken = |name: &str| {
            self.get(name).is_some()
                || self.foreign.contains_key(name)
                || self.has_alias(name, streams)
                || streams.streams.iter().any(|s| s.name == name)
        };
        let mut generation = ds.generation;
        let rollover_name = loop {
            generation += 1;
            let name = crate::data_streams::default_failure_store_name(&ds.name, generation, now);
            if !taken(&name) {
                break name;
            }
        };
        self.check_new_index_name(&rollover_name, streams)?;
        let source_name = ds.failure_indices.last().cloned().unwrap_or_else(|| NON_EXISTENT_SOURCE.to_string());
        let trial = |conditions: ConditionResults| RolloverOutcome {
            old_index: source_name.clone(),
            new_index: rollover_name.clone(),
            conditions,
            dry_run: req.dry_run,
            rolled_over: false,
            created: None,
            lazy: false,
        };
        if req.lazy {
            if req.conditions.has_conditions() {
                return Err(EsException::illegal_argument(
                    "Lazy rollover can be used only without any conditions. Please remove the conditions from the request body or the query parameter 'lazy'.",
                ));
            }
            let outcome = RolloverOutcome { lazy: true, ..trial(ConditionResults::default()) };
            if !req.dry_run {
                self.set_failure_rollover_on_write(gateway, &ds.name)?;
            }
            return Ok(outcome);
        }
        let initializing = ds.failure_indices.is_empty();
        let (results, index_stats) = if on_write {
            // LazyRolloverExecutor: no conditions, no stats
            (ConditionResults::default(), None)
        } else if initializing {
            // initializeFailureStore
            if req.conditions.has_conditions() {
                return Err(EsException::new(
                    "illegal_state_exception",
                    "Rolling over/initializing an empty failure store is only supported without conditions.",
                    500,
                ));
            }
            (ConditionResults::default(), None)
        } else {
            let Some(source) = self.get(&source_name) else {
                return Err(EsException::not_supported(format!(
                    "rolling over data stream [{}], whose failure store write index [{source_name}] this node serves read-only, is not supported yet",
                    ds.name
                )));
            };
            let source_meta = source.metadata();
            let (stats, index_stats) = rollover_stats_with_metadata_stats(&source, &source_meta)?;
            (req.conditions.evaluate(Some(&stats), now_millis()), Some(index_stats))
        };
        if req.dry_run || !req.conditions.are_conditions_met(&results) {
            return Ok(trial(results));
        }
        if ds.system {
            return Err(EsException::illegal_argument(format!("no system data stream descriptor found for data stream [{}]", ds.name)));
        }
        if ds.has_overrides {
            // getEffectiveIndexTemplate merges them into the template
            return Err(EsException::not_supported(format!(
                "rolling over data stream [{}], which has settings or mappings of its own, is not supported yet",
                ds.name
            )));
        }
        let met_conditions = req.conditions.met(&results);
        // createFailureStoreIndex: DATA_STREAM_FAILURE_STORE_SETTINGS as
        // the request's settings, the data stream's template as the
        // matching one
        let create = CreateIndexRequest {
            name: rollover_name.clone(),
            settings: crate::data_streams::failure_store_index_settings(),
            data_stream: Some(ds.name.clone()),
            data_stream_generation: Some(generation),
            failure_index: true,
            ..Default::default()
        };
        let ds_name = ds.name.clone();
        let also = |_: &mut IndexMetadata, owned: &[IndexMetadata], _: &DataStreams| {
            if initializing {
                return Ok(Vec::new());
            }
            // the source: putRolloverInfo and its stats, put into the
            // project (one version on)
            let mut source = owned.iter().find(|m| m.name == source_name).expect("the source is served here").clone();
            source.rollover_infos.insert(
                ds_name.clone(),
                RolloverInfo { alias: ds_name.clone(), met_conditions: met_conditions.clone(), time: now_millis() },
            );
            source.stats = index_stats.clone();
            source.version += 1;
            Ok(vec![source])
        };
        let created = self.create_index_locked(gateway, &create, validate_filter, resolve_date_math, None, Some(&also))?;
        let outcome = trial(results);
        let conditions = outcome.conditions.copied();
        Ok(RolloverOutcome { rolled_over: true, created: Some(created), dry_run: false, conditions, ..outcome })
    }

    /// LazyRolloverAction for `<name>::failures`, as BulkOperation and
    /// TransportBulkAction send it before documents go to a failure store
    /// marked rollover_on_write (one without indices is): a failure store
    /// not marked is left as it is; a marked one rolls over (or is
    /// initialized) without conditions or stats. Some(the new failure
    /// write index) when it rolled over.
    pub fn lazy_rollover_failure_store(
        &self,
        name: &str,
        validate_filter: &FilterValidator,
        resolve_date_math: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<Option<String>, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let Some(ds) = streams.streams.iter().find(|s| s.name == name).cloned() else {
            return Ok(None);
        };
        if !ds.failure_rollover_on_write {
            return Ok(None);
        }
        let req = RolloverRequest { target: name.to_string(), failure_store: true, ..Default::default() };
        let outcome = self.rollover_failure_store(gateway, &req, &ds, &streams, validate_filter, resolve_date_math, true)?;
        Ok(outcome.rolled_over.then_some(outcome.new_index))
    }

    /// MetadataDataStreamsService.setRolloverOnWrite(true) for the data
    /// stream's failure store: nothing is published when it is marked
    /// already.
    fn set_failure_rollover_on_write(&self, mut gateway: std::sync::MutexGuard<'_, GatewayState>, name: &str) -> Result<(), EsException> {
        let custom = gateway.project().and_then(|p| p.get(crate::data_streams::DATA_STREAM_CUSTOM)).cloned();
        let Some(ds) = custom.as_ref().and_then(|c| c.get(crate::data_streams::DATA_STREAM_CUSTOM)).and_then(|d| d.get(name)) else {
            return Err(EsException::new("resource_not_found_exception", format!("data stream [{name}] not found"), 404));
        };
        if matches!(ds.get("failure_rollover_on_write"), Some(es_codec::smile::SmileValue::Bool(true))) {
            return Ok(());
        }
        let marked = crate::data_streams::with_failure_rollover_on_write(ds);
        let after = crate::data_streams::with_data_stream(custom.as_ref(), name, marked);
        gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, after).map_err(|e| EsException::internal(e.to_string()))?;
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &[]), &[]) {
            if let Some(before) = custom {
                let _ = gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        Ok(())
    }

    /// MetadataDataStreamsService.setRolloverOnWrite(true) for the data
    /// stream's backing indices: nothing is published when it is marked
    /// already.
    fn set_rollover_on_write(&self, mut gateway: std::sync::MutexGuard<'_, GatewayState>, name: &str) -> Result<(), EsException> {
        let custom = gateway.project().and_then(|p| p.get(crate::data_streams::DATA_STREAM_CUSTOM)).cloned();
        let Some(ds) = custom.as_ref().and_then(|c| c.get(crate::data_streams::DATA_STREAM_CUSTOM)).and_then(|d| d.get(name)) else {
            return Err(EsException::new("resource_not_found_exception", format!("data stream [{name}] not found"), 404));
        };
        if matches!(ds.get("rollover_on_write"), Some(es_codec::smile::SmileValue::Bool(true))) {
            return Ok(());
        }
        let marked = crate::data_streams::with_rollover_on_write(ds);
        let after = crate::data_streams::with_data_stream(custom.as_ref(), name, marked);
        gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, after).map_err(|e| EsException::internal(e.to_string()))?;
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &[]), &[]) {
            if let Some(before) = custom {
                let _ = gateway.set_project_custom(crate::data_streams::DATA_STREAM_CUSTOM, before);
            }
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        Ok(())
    }

    /// LazyRolloverAction for a data stream a write is about to reach
    /// (TransportBulkAction.rollOverDataStreams): a data stream no longer
    /// marked rollover_on_write is left as it is; one marked rolls over
    /// without conditions or stats. Some(the new write index) when it
    /// rolled over.
    pub fn lazy_rollover(
        &self,
        name: &str,
        validate_filter: &FilterValidator,
        resolve_date_math: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<Option<String>, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let Some(ds) = streams.streams.iter().find(|s| s.name == name).cloned() else {
            return Ok(None);
        };
        if !ds.rollover_on_write {
            return Ok(None);
        }
        let req = RolloverRequest { target: name.to_string(), ..Default::default() };
        let outcome = self.rollover_data_stream(gateway, &req, &ds, &streams, validate_filter, resolve_date_math, true)?;
        Ok(outcome.rolled_over.then_some(outcome.new_index))
    }

    /// TransportRolloverAction.masterOperation for a data stream alias:
    /// resolveRolloverNames (validate: the alias needs a write index; the
    /// name after that of its write data stream's write index, which must
    /// not exist), a lazy rollover refused as for any alias, then the
    /// refusal of every other one.
    fn refuse_data_stream_alias_rollover(
        &self,
        req: &RolloverRequest,
        alias: &crate::gateway::DataStreamAliasInfo,
        streams: &DataStreams,
        resolve_date_math: &dyn Fn(&str) -> Result<String, EsException>,
    ) -> Result<RolloverOutcome, EsException> {
        let write = alias
            .write_data_stream
            .as_ref()
            .and_then(|w| streams.streams.iter().find(|s| &s.name == w))
            .and_then(|ds| ds.indices.last())
            .ok_or_else(|| EsException::illegal_argument(format!("rollover target [{}] does not point to a write index", alias.name)))?;
        let source_provided = match self.get(write) {
            Some(svc) => {
                let meta = svc.metadata();
                meta.setting("index.provided_name").unwrap_or(&meta.name).to_string()
            }
            None => write.clone(),
        };
        let unresolved = match &req.new_index_name {
            Some(name) => name.clone(),
            None => generate_rollover_index_name(&source_provided, resolve_date_math)?,
        };
        let rollover_name = resolve_date_math(&unresolved)?;
        self.check_new_index_name(&rollover_name, streams)?;
        if req.lazy {
            let message = if req.conditions.has_conditions() {
                "Lazy rollover can be applied only on a data stream with no conditions. Please remove the query parameter 'lazy'."
            } else {
                "Lazy rollover can be applied only on a data stream. Please remove the query parameter 'lazy'."
            };
            return Err(EsException::illegal_argument(message));
        }
        Err(EsException::new(
            "illegal_state_exception",
            "Aliases to data streams cannot be rolled over. Please rollover the data stream itself.",
            500,
        ))
    }

    /// MetadataRolloverService.validate for the target, then the alias's
    /// write index (IndexAbstraction.Alias: the index the alias marks as
    /// its write index, else its only index unless that one says it is
    /// not) and the alias's metadata there.
    fn rollover_write_index(&self, target: &str, streams: &DataStreams) -> Result<(Arc<IndexService>, AliasMetadata), EsException> {
        if streams.streams.iter().any(|s| s.name == target) {
            return Err(EsException::not_supported(format!("rolling over data stream [{target}] is not supported yet")));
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

/// rollover_stats, with IndexMetadataStats.fromStatsResponse of the same
/// shard stats (each shard's primary: its write loads, active time and
/// document size).
fn rollover_stats_with_metadata_stats(
    source: &IndexService,
    meta: &IndexMetadata,
) -> Result<(Stats, es_codec::index_metadata::IndexMetadataStats), EsException> {
    let stats = rollover_stats(source, meta)?;
    let shards = source.shard_stats(&CommonStatsFlags::from_flags(&[Flag::Docs, Flag::Indexing]))?;
    let n = source.number_of_shards() as usize;
    let mut out = es_codec::index_metadata::IndexMetadataStats {
        loads: vec![-1.0; n],
        uptimes: vec![-1; n],
        recent_loads: vec![-1.0; n],
        peak_loads: vec![-1.0; n],
        total_size_in_bytes: 0,
        shard_count: 0,
    };
    for (id, shard) in &shards {
        let indexing = shard.common_stats.indexing.clone().unwrap_or_default().total;
        let at = *id as usize;
        if at < n {
            out.loads[at] = indexing.write_load();
            out.recent_loads[at] = indexing.recent_write_load();
            out.peak_loads[at] = indexing.peak_write_load();
            out.uptimes[at] = indexing.total_active_time_in_millis();
        }
        out.total_size_in_bytes += shard.common_stats.docs.as_ref().map_or(0, |d| d.total_size_in_bytes);
        out.shard_count += 1;
    }
    Ok((stats, out))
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
