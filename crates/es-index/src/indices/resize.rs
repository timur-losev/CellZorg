// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   action/admin/indices/shrink/TransportResizeAction.java (masterOperation,
//     createTargetNumberOfShardsDecider, prepareCreateIndexRequest)
//   cluster/metadata/MetadataCreateIndexService.java (applyCreateIndexRequestWithExistingMetadata,
//     aggregateIndexSettings for a source index, prepareResizeIndexSettings, validateResize,
//     validateShrinkIndex, validateSplitIndex, validateCloneIndex, UNMODIFIABLE_SETTINGS_DURING_RESIZE,
//     getIndexNumberOfRoutingShards, createIndexMetadataBuilder: the primary terms)
//   cluster/routing/allocation/ResizeSourceIndexSettingsUpdater.java
//   index/shard/StoreRecovery.java (recoverFromLocalShards)
//   index/shard/IndexShard.java (acquireLastIndexCommit(true): the sources' flushed commits)
//   cluster/routing/IndexRouting.java (ExtractFromSource.checkIndexSplitAllowed)
//
// Shrink, split and clone: a new index whose shards start from the
// segments of the source index's shards on this node. The target takes
// the source's mapping and settings (all copyable ones, under the
// request's), its creation version and its routing shards; its primary
// terms start above the source's highest. Elasticsearch creates the index
// with private settings naming the source and the node the shards must
// recover on, and removes them in the publication where the last primary
// starts (ResizeSourceIndexSettingsUpdater: settings version 2); the
// shards' recovery merges the source mapping (mapping version 2). This
// node creates the shards under the cluster state lock and publishes the
// final metadata only.
//
// Not here: a routing partition size given for the target and
// time_series splits are refused as Elasticsearch refuses them;
// searchable snapshot sources do not exist on this node.

use es_codec::index_metadata::{AliasMetadata, IndexMetadata, IndexState, SettingValue};

use super::*;
use crate::resize::{self, ResizeType};
use crate::settings::{
    normalize_index_prefix, parse_bool_setting, parse_int_setting, validate_create_settings, INDEX_MODE,
    INDEX_NUMBER_OF_ROUTING_SHARDS, MAX_NUMBER_OF_SHARDS,
};
use crate::shard_split::SplitFilter;
use crate::stats::{CommonStatsFlags, Flag};

/// ResizeRequest, its names resolved.
#[derive(Debug, Clone)]
pub struct ResizeRequest {
    pub ty: ResizeType,
    /// the source index (date math resolved)
    pub source: String,
    /// the target index (date math resolved)
    pub target: String,
    /// the target as the request gave it, when it differs
    pub provided_name: Option<String>,
    /// the flattened request settings (not yet "index."-normalized)
    pub settings: BTreeMap<String, SettingRaw>,
    /// the request's aliases, in request order
    pub aliases: Vec<(String, AliasMetadata)>,
    /// max_primary_shard_size in bytes
    pub max_primary_shard_size: Option<i64>,
    /// wait_for_active_shards: None for the default, -1 for all
    pub wait_for_active_shards: Option<i32>,
}

/// UNMODIFIABLE_SETTINGS_DURING_RESIZE
const UNMODIFIABLE_SETTINGS_DURING_RESIZE: [&str; 7] = [
    INDEX_MODE,
    "index.mapping.source.mode",
    "index.recovery.use_synthetic_source",
    "index.sort.field",
    "index.sort.order",
    "index.sort.mode",
    "index.sort.missing",
];

/// The source settings a resize does not copy (Property.NotCopyableOnResize).
const NOT_COPYABLE_ON_RESIZE: [&str; 4] =
    ["index.verified_read_only", "index.allocation.max_retries", "index.shard_limit.group", "index.store.snapshot.partial"];

const INDEX_SOFT_DELETES: &str = "index.soft_deletes.enabled";
const INDEX_ROUTING_PARTITION_SIZE: &str = "index.routing_partition_size";

impl IndicesService {
    /// TransportResizeAction.masterOperation through the creation of the
    /// target and the recovery of its shards from the source's.
    pub fn resize_index(&self, req: &ResizeRequest, validate_filter: &FilterValidator) -> Result<Arc<IndexService>, EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let source = match self.get(&req.source) {
            Some(s) => s,
            None if self.foreign.contains_key(&req.source) => {
                return Err(EsException::not_supported(format!(
                    "resizing index [{}], which this node serves read-only, is not supported yet",
                    req.source
                )))
            }
            // new IndexNotFoundException(sourceIndex): no resource fields
            None => {
                return Err(EsException::new("index_not_found_exception", format!("no such index [{}]", req.source), 404)
                    .with_index(&req.source, "_na_"))
            }
        };
        if source.is_closed() {
            // the stats the shard count decider asks for
            return Err(EsException::index_closed(source.name(), source.uuid()));
        }
        if source.has_unassigned_primary() {
            return Err(EsException::not_supported(format!(
                "resizing index [{}], some of whose primaries are unassigned, is not supported yet",
                source.name()
            )));
        }
        let source_meta = source.metadata();
        // ExtractFromSource.checkIndexSplitAllowed
        if req.ty == ResizeType::Split && source.routing().is_extract_from_source() {
            return Err(crate::time_series::routing_error(&req.source, source.routing().mode_name(), "index-split"));
        }
        let source_shards = source_meta.number_of_shards() as i32;
        let source_routing_shards = source_meta.routing_num_shards;
        // createTargetNumberOfShardsDecider: the source's primaries' store
        // and documents
        let stats = source.shard_stats(&CommonStatsFlags::from_flags(&[Flag::Docs, Flag::Store]))?;
        let store_bytes: i64 = stats.iter().map(|(_, s)| s.common_stats.store.as_ref().map_or(0, |st| st.size_in_bytes)).sum();
        let shard_docs = |shard: i32| {
            stats
                .iter()
                .find(|(id, _)| *id as i32 == shard)
                .and_then(|(_, s)| s.common_stats.docs.as_ref())
                .map_or(0, |d| d.count)
        };

        // prepareCreateIndexRequest
        let mut settings = normalize_index_prefix(req.settings.clone());
        settings.remove("index.history.uuid");
        let text = |settings: &BTreeMap<String, SettingRaw>, k: &str| settings.get(k).and_then(SettingRaw::as_text);
        let requested = match text(&settings, INDEX_NUMBER_OF_SHARDS) {
            Some(t) => Some(parse_int_setting(&t, 1, MAX_NUMBER_OF_SHARDS, INDEX_NUMBER_OF_SHARDS)? as i32),
            None => None,
        };
        let target_shards =
            resize::calculate_shards(req.ty, requested, req.max_primary_shard_size, source_shards, store_bytes)?;
        resize::validate_shards(req.ty, target_shards, source_shards, source_routing_shards, &shard_docs)?;
        if settings.contains_key(INDEX_ROUTING_PARTITION_SIZE) {
            return Err(EsException::illegal_argument("cannot provide a routing partition size value when resizing an index"));
        }
        if settings.contains_key(INDEX_NUMBER_OF_ROUTING_SHARDS) && !(req.ty == ResizeType::Split && source_shards == 1) {
            return Err(EsException::illegal_argument("cannot provide index.number_of_routing_shards on resize"));
        }
        let source_soft_deletes = source_meta.setting(INDEX_SOFT_DELETES).map(parse_bool_setting).transpose()?.unwrap_or(true);
        if source_soft_deletes {
            if let Some(t) = text(&settings, INDEX_SOFT_DELETES) {
                if !parse_bool_setting(&t)? {
                    return Err(EsException::illegal_argument("Can't disable [index.soft_deletes.enabled] setting on resize"));
                }
            }
        }
        settings.insert(INDEX_NUMBER_OF_SHARDS.to_string(), SettingRaw::Str(target_shards.to_string()));

        // MetadataCreateIndexService.validate: the name
        self.check_new_index_name(&req.target, &streams)?;
        // the request's settings, as a creation validates them
        let request_settings = validate_create_settings(&settings)?;

        // prepareResizeIndexSettings: validateResize
        for ds in &streams.streams {
            if ds.indices.last() == Some(&req.source) {
                return Err(EsException::illegal_argument(format!(
                    "cannot resize the write index [{}] for data stream [{}]",
                    req.source, ds.name
                )));
            }
        }
        if crate::blocks::at_level(&source.blocks(), crate::blocks::BlockLevel::Write).is_empty() {
            return Err(resize::illegal_state(format!(
                "index {} must be read-only to resize index. use \"index.blocks.write=true\"",
                req.source
            )));
        }
        resize::routing_factor(source_shards, target_shards)?;
        for key in UNMODIFIABLE_SETTINGS_DURING_RESIZE {
            if settings.get(key).is_some_and(|v| *v != SettingRaw::Null) {
                return Err(EsException::illegal_argument(format!("can't change setting [{key}] during resize")));
            }
        }
        match req.ty {
            ResizeType::Shrink => {
                resize::select_shrink_shards(0, source_shards, target_shards)?;
                if source_shards == 1 {
                    return Err(EsException::illegal_argument("can't shrink an index with only one shard"));
                }
                // every shard of the source is on this node
            }
            ResizeType::Split => {
                resize::select_split_shard(0, source_shards, source_routing_shards, target_shards)?;
            }
            ResizeType::Clone => {
                resize::select_clone_shard(0, source_shards, target_shards)?;
            }
        }

        // aggregateIndexSettings: the request's settings, the defaults,
        // then every copyable source setting the request does not set
        let mut index_settings: BTreeMap<String, SettingValue> = BTreeMap::new();
        for (k, raw) in &settings {
            match raw {
                SettingRaw::Str(s) => index_settings.insert(k.clone(), SettingValue::Str(s.clone())),
                SettingRaw::List(l) => index_settings.insert(k.clone(), SettingValue::List(l.clone())),
                SettingRaw::Null => None,
            };
        }
        let mut put_default = |k: &str, v: String| {
            index_settings.entry(k.to_string()).or_insert(SettingValue::Str(v));
        };
        put_default(INDEX_NUMBER_OF_REPLICAS, "1".into());
        put_default("index.creation_date", now_millis().to_string());
        let uuid = random_base64_uuid();
        index_settings.insert(
            "index.provided_name".into(),
            SettingValue::Str(req.provided_name.clone().unwrap_or_else(|| req.target.clone())),
        );
        index_settings.insert("index.uuid".into(), SettingValue::Str(uuid.clone()));
        index_settings.insert("index.version.created".into(), SettingValue::Str(INDEX_VERSION_CURRENT.to_string()));
        for (k, v) in &source_meta.settings {
            if NOT_COPYABLE_ON_RESIZE.contains(&k.as_str()) || index_settings.contains_key(k) {
                continue;
            }
            index_settings.insert(k.clone(), v.clone());
        }
        let source_setting = |k: &str| source_meta.setting(k).map(str::to_string);
        if let Some(created) = source_setting("index.version.created") {
            index_settings.insert("index.version.created".into(), SettingValue::Str(created));
        }
        index_settings.insert(
            INDEX_ROUTING_PARTITION_SIZE.into(),
            SettingValue::Str(source_setting(INDEX_ROUTING_PARTITION_SIZE).unwrap_or_else(|| "1".into())),
        );
        let replicas = match index_settings.get(INDEX_NUMBER_OF_REPLICAS) {
            Some(SettingValue::Str(r)) => r.parse::<u32>().unwrap_or(request_settings.replicas),
            _ => request_settings.replicas,
        };
        self.validate_shard_limit(target_shards as u32, replicas)?;
        // getIndexNumberOfRoutingShards over the aggregated settings
        let explicit_routing_shards = match index_settings.get(INDEX_NUMBER_OF_ROUTING_SHARDS) {
            Some(SettingValue::Str(v)) => Some(parse_int_setting(v, 1, i32::MAX as i64, INDEX_NUMBER_OF_ROUTING_SHARDS)? as i32),
            _ => None,
        };
        let routing_num_shards =
            resize::routing_shards(target_shards, explicit_routing_shards, source_shards, source_routing_shards);
        // buildAndValidateTemporaryIndexMetadata: IndexMetadata.Builder
        // .build (the partition size copied from the source), then
        // validateActiveShardCount
        let partition = match index_settings.get(INDEX_ROUTING_PARTITION_SIZE) {
            Some(SettingValue::Str(v)) => v.parse().unwrap_or(1),
            _ => 1,
        };
        check_partition_size(&req.target, partition, routing_num_shards)?;
        if let Some(wait_for) = req.wait_for_active_shards {
            if wait_for > replicas as i32 + 1 {
                return Err(EsException::illegal_argument(format!(
                    "invalid wait_for_active_shards[{wait_for}]: cannot be greater than number of shard copies [{}]",
                    replicas + 1
                )));
            }
        }
        // createIndexMetadataBuilder: the terms start at the source's
        // highest, and the assignment of the new primaries raises them
        let term = source_meta.primary_terms.iter().copied().max().unwrap_or(1) + 1;
        let mut meta = IndexMetadata {
            name: req.target.clone(),
            version: 3,
            transport_version: TRANSPORT_VERSION.to_string(),
            mapping_version: 1,
            settings_version: 1,
            aliases_version: 1,
            routing_num_shards,
            state: IndexState::Open,
            settings: index_settings,
            mapping: source_meta.mapping.clone(),
            aliases: BTreeMap::new(),
            primary_terms: vec![term; target_shards as usize],
            in_sync_allocations: (0..target_shards).map(|s| (s, Vec::new())).collect(),
            mappings_updated_version: INDEX_VERSION_CURRENT,
            system: false,
            rollover_infos: BTreeMap::new(),
            stats: None,
            write_load_forecast: None,
            shard_size_forecast: None,
        };
        adapt_auto_expand_replicas(&mut meta, &self.local_node());
        self.check_allocation_filters(&req.target, &meta.settings)?;
        let mapping = servable_metadata(&meta).map_err(|reason| {
            EsException::not_supported(format!("resizing index [{}] is not supported yet: {reason}", req.source))
        })?;
        let engine_settings = index_engine_settings(&meta, &mapping)?;
        let mapping = Arc::new(mapping);
        // resolveAndValidateAliases: the request's aliases only
        for (alias, alias_meta) in &req.aliases {
            check_not_system_name(alias)?;
            validate_alias(alias, &req.target, alias_meta.index_routing.as_deref(), |n| self.name_taken(n, &streams))?;
            if let Some(filter) = alias_meta.filter.as_deref().filter(|f| !f.is_empty()) {
                validate_filter(&meta, alias, filter)?;
            }
            meta.aliases.insert(alias.clone(), alias_meta.clone());
        }
        if meta.aliases.contains_key(&req.target) {
            return Err(EsException::illegal_argument(format!("alias name [{}] self-conflicts with index name", req.target)));
        }
        check_new_index_aliases(&meta, |n| self.get(n).is_some() || self.foreign.contains_key(n), &streams)?;
        let first_state = self.owned_metadata(Some(&meta), &[]);
        validate_project(&self.alias_holders(&first_state), &streams)?;
        if self.cluster_settings().allocation_enable() == Allocation::None {
            return Err(EsException::not_supported(format!(
                "creating index [{}] while [{ALLOCATION_ENABLE}] is [none] is not supported yet: its primaries would stay unassigned",
                req.target
            )));
        }
        let routing = IndexRouting::from_metadata(&meta).map_err(EsException::illegal_argument)?;
        let split = source_shards < target_shards;
        let routing_required = mapping.metadata.routing_required();
        let has_nested = mapping.has_nested();

        let path = self.env.index_path(&uuid);
        let publish_failed = |e: BoxErr| EsException::internal(format!("failed to publish the cluster state: {e}"));
        gateway.publish(&first_state, &[]).map_err(publish_failed)?;
        let created = (|| -> Result<IndexService, BoxErr> {
            state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
            let mut shards = Vec::with_capacity(target_shards as usize);
            let mut allocation_ids = Vec::with_capacity(target_shards as usize);
            for shard in 0..target_shards {
                let from = resize::select_recover_from_shards(shard, source_shards, source_routing_shards, target_shards)?;
                // LocalShardSnapshot: each source shard flushed, its last
                // commit held (the copy is locked) while its files are added
                let mut guards = Vec::with_capacity(from.len());
                for s in &from {
                    let mut guard = source.shard(*s as u32).map_err(|e| e.reason)?;
                    guard.flush(true).map_err(|e| e.to_string())?;
                    guards.push(guard);
                }
                let dirs: Vec<PathBuf> = guards.iter().map(|g| g.engine.index_dir().to_path_buf()).collect();
                let dir_refs: Vec<&Path> = dirs.iter().map(PathBuf::as_path).collect();
                let max_seq_no = guards.iter().map(|g| g.engine.max_seq_no()).max().unwrap_or(-1);
                let max_unsafe = guards.iter().map(|g| g.engine.max_unsafe_auto_id_timestamp()).max().unwrap_or(-1);
                let filter = SplitFilter { routing: &routing, shard: shard as u32, routing_required, has_nested };
                let deletes = |h: &mut core_codec_lucene::reader::SegmentHandle| filter.deletes(h);
                let split_deletes: Option<&dyn Fn(&mut core_codec_lucene::reader::SegmentHandle) -> Result<Vec<i32>, BoxErr>> =
                    if split { Some(&deletes) } else { None };
                let mut add = |dir: &Path| {
                    crate::engine::Engine::add_indices(
                        dir,
                        &dir_refs,
                        max_seq_no,
                        max_unsafe,
                        mapping.clone(),
                        &engine_settings,
                        split_deletes,
                    )
                };
                let allocation_id = random_base64_uuid();
                shards.push(IndexShard::recover_from_local_shards(
                    &path.join(shard.to_string()),
                    &uuid,
                    &self.env.node_id,
                    &allocation_id,
                    term,
                    mapping.clone(),
                    engine_settings.clone(),
                    &mut add,
                )?);
                drop(guards);
                allocation_ids.push(allocation_id);
            }
            // the recovery puts the source mapping (MAPPING_RECOVERY)
            meta.version += 1;
            meta.mapping_version += 1;
            gateway.publish(&self.owned_metadata(Some(&meta), &[]), &[])?;
            // the shard-started tasks, as for a new index; the publication
            // where the last primary starts drops the resize settings
            let batches: Vec<std::ops::Range<i32>> =
                if target_shards == 1 { vec![0..1] } else { vec![0..1, 1..target_shards] };
            let last = batches.len() - 1;
            for (i, batch) in batches.into_iter().enumerate() {
                meta.version += 1;
                for shard in batch {
                    meta.in_sync_allocations.insert(shard, vec![allocation_ids[shard as usize].clone()]);
                }
                if i == last {
                    meta.settings_version += 1;
                }
                gateway.publish(&self.owned_metadata(Some(&meta), &[]), &[])?;
                state_format::write_and_cleanup(INDEX_STATE_PREFIX, &path, &meta.to_state_bytes())?;
            }
            let svc = IndexService::new(meta.clone(), path.clone(), mapping.clone(), shards)?;
            svc.initialize_routing("INDEX_CREATED", "UNASSIGNED_EXPECTED");
            Ok(svc)
        })();
        match created {
            Ok(svc) => {
                let svc = Arc::new(svc);
                self.indices.write().unwrap().insert(req.target.clone(), svc.clone());
                drop(gateway);
                if let Err(e) = self.run_shard_start_hook(&svc) {
                    let _ = self.delete_index(&req.target);
                    return Err(Self::shards_failed_to_start(&req.target, e));
                }
                Ok(svc)
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&path);
                gateway.publish(&self.owned_metadata(None, &[]), &[]).map_err(publish_failed)?;
                Err(EsException::internal(format!("failed to create index [{}]: {e}", req.target)))
            }
        }
    }
}
