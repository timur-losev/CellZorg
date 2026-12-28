// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under server/src/main/java/org/elasticsearch/:
//   snapshots/RestoreService.java (getDataStreamsToRestore, updateDataStream,
//     RestoreSnapshotStateTask.applyDataStreamRestores,
//     validateAndDeleteExistingDataStreams)
//   cluster/metadata/DataStreamAlias.java (intersect, restore)
//   cluster/metadata/DataStream.java (toXContent in the GATEWAY context)
//   cluster/metadata/MetadataCreateDataStreamService.java
//     (lookupTemplateForDataStream)
//
// The data streams of a snapshot's global metadata (DataStreamMetadata as
// the SNAPSHOT context renders it) and their restore: once their backing
// and failure store indices are restored, each data stream is put into the
// project in its gateway form (mappings compressed), pointing to the
// restored indices (renamed as the request renames them, with their new
// uuids), replacing a data stream of the same name; the snapshot's data
// stream aliases are merged into the cluster's.
//
// Elasticsearch applies the data streams in the cluster state update that
// adds the restored indices; here they are published right after the
// indices, under the same request, so the indices are briefly in the
// cluster state without their data stream.

use es_codec::index_metadata::compress;
use es_codec::smile::SmileValue;

use crate::data_streams::{lookup_template_for_data_stream, with_data_stream, with_data_stream_aliases, DATA_STREAM_CUSTOM};
use crate::errors::EsException;
use crate::gateway::DataStreamAliasInfo;
use core_codec_lucene::java_hash::JavaHashSet;

/// A data stream of a snapshot's global metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotDataStream {
    pub name: String,
    /// DataStream.toXContent outside the binary context
    pub tree: SmileValue,
}

impl SnapshotDataStream {
    fn index_names(&self, key: &str) -> Vec<String> {
        match self.tree.get(key) {
            Some(SmileValue::Array(items)) => {
                items.iter().filter_map(|i| i.get("index_name").and_then(SmileValue::as_str)).map(str::to_string).collect()
            }
            _ => Vec::new(),
        }
    }

    /// DataStream.getIndices: the backing index names, oldest first
    pub fn backing_indices(&self) -> Vec<String> {
        self.index_names("indices")
    }

    /// DataStream.getFailureIndices
    pub fn failure_indices(&self) -> Vec<String> {
        self.index_names("failure_indices")
    }

    /// DataStream.isSystem
    pub fn is_system(&self) -> bool {
        matches!(self.tree.get("system"), Some(SmileValue::Bool(true)))
    }
}

/// The DataStreamMetadata of a snapshot's global metadata.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SnapshotDataStreams {
    pub streams: Vec<SnapshotDataStream>,
    pub aliases: Vec<DataStreamAliasInfo>,
}

/// The data streams and data stream aliases of a snapshot's global
/// metadata blob (its decoded tree: {"meta-data": {..., "data_stream":
/// {"data_stream": {...}, "data_stream_aliases": {...}}}}).
pub fn snapshot_data_streams(doc: &SmileValue) -> Result<SnapshotDataStreams, EsException> {
    let Some(custom) = doc.get("meta-data").and_then(|m| m.get(DATA_STREAM_CUSTOM)) else {
        return Ok(SnapshotDataStreams::default());
    };
    let streams = match custom.get(DATA_STREAM_CUSTOM) {
        Some(SmileValue::Object(entries)) => {
            entries.iter().map(|(name, tree)| SnapshotDataStream { name: name.clone(), tree: tree.clone() }).collect()
        }
        _ => Vec::new(),
    };
    let aliases = crate::gateway::data_stream_aliases(&custom.to_json())
        .map_err(|e| EsException::internal(format!("cannot read the data stream aliases of a snapshot: {e}")))?;
    Ok(SnapshotDataStreams { streams, aliases })
}

/// DataStreamAlias.intersect: the alias with only the data streams `keep`
/// accepts (their order kept), its write data stream when it is one of
/// them, every filter kept.
pub fn intersect_alias(alias: &DataStreamAliasInfo, keep: &dyn Fn(&str) -> bool) -> DataStreamAliasInfo {
    let data_streams: Vec<String> = alias.data_streams.iter().filter(|d| keep(d)).cloned().collect();
    let write_data_stream = alias.write_data_stream.clone().filter(|w| data_streams.contains(w));
    DataStreamAliasInfo { name: alias.name.clone(), data_streams, write_data_stream, filters: alias.filters.clone() }
}

/// DataStreamAlias.restore: the snapshot's alias merged into the cluster's
/// alias of the same name (`previous`), its data streams renamed by
/// `rename`; the merged data streams in the order of the HashSet holding
/// them.
pub fn restore_alias(
    alias: &DataStreamAliasInfo,
    previous: Option<&DataStreamAliasInfo>,
    rename: Option<&dyn Fn(&str) -> Result<String, EsException>>,
) -> Result<DataStreamAliasInfo, EsException> {
    let mut merged: Vec<String> = previous.map(|p| p.data_streams.clone()).unwrap_or_default();
    let mut write = alias.write_data_stream.clone();
    match rename {
        Some(rename) => {
            for d in &alias.data_streams {
                merged.push(rename(d)?);
            }
            if let Some(w) = &write {
                write = Some(rename(w)?);
            }
        }
        None => merged.extend(alias.data_streams.iter().cloned()),
    }
    if let Some(previous) = previous {
        match (&write, &previous.write_data_stream) {
            (Some(w), Some(previous_write)) => {
                let previous_renamed = match rename {
                    Some(rename) => rename(previous_write)?,
                    None => previous_write.clone(),
                };
                if *w != previous_renamed {
                    return Err(EsException::illegal_argument(format!(
                        "cannot merge alias [{}], write data stream of this [{w}] and write data stream of other [{previous_write}] are different",
                        alias.name
                    )));
                }
            }
            (None, Some(previous_write)) => write = Some(previous_write.clone()),
            _ => {}
        }
    }
    let set = JavaHashSet::from_collection(merged.iter().map(String::as_str));
    let data_streams = set.iter().map(str::to_string).collect();
    Ok(DataStreamAliasInfo { name: alias.name.clone(), data_streams, write_data_stream: write, filters: alias.filters.clone() })
}

/// A data stream to restore: its name after the request's rename, the
/// snapshot's data stream, and its backing and failure store indices as
/// restored (renamed).
#[derive(Debug, Clone)]
pub struct DataStreamToRestore {
    pub name: String,
    pub snapshot: SnapshotDataStream,
    pub indices: Vec<String>,
    pub failure_indices: Vec<String>,
}

/// The index patterns of a snapshot's composable templates that have a
/// data stream template (the global state's "index_template" custom).
pub fn snapshot_data_stream_template_patterns(customs: &[(String, Vec<(String, SmileValue)>)]) -> Vec<String> {
    let mut out = Vec::new();
    for (custom, entries) in customs {
        if custom != "index_template" {
            continue;
        }
        for (_, template) in entries {
            if template.get("data_stream").is_none() {
                continue;
            }
            if let Some(SmileValue::Array(patterns)) = template.get("index_patterns") {
                out.extend(patterns.iter().filter_map(SmileValue::as_str).map(str::to_string));
            }
        }
    }
    out
}

impl crate::indices::IndicesService {
    /// The index patterns of the cluster's composable templates that have a
    /// data stream template (validateDataStreamTemplatesExistAndWarnIfMissing).
    pub fn data_stream_template_patterns(&self) -> Vec<String> {
        let templates = self.gateway.lock().unwrap().templates();
        templates
            .index
            .iter()
            .filter(|(_, t)| t.data_stream.is_some())
            .flat_map(|(_, t)| t.index_patterns.iter().cloned())
            .collect()
    }

    /// The cluster's data stream of that name restored over
    /// (restore_over_existing), checked as validateAndDeleteExistingDataStreams
    /// checks it: there must still be a template for it
    /// (lookupTemplateForDataStream). None when no data stream has that
    /// name.
    pub fn data_stream_to_restore_over(&self, name: &str) -> Result<Option<String>, EsException> {
        let gateway = self.gateway.lock().unwrap();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        if !streams.streams.iter().any(|s| s.name == name) {
            return Ok(None);
        }
        lookup_template_for_data_stream(&gateway.templates(), name)?;
        Ok(Some(name.to_string()))
    }

    /// The alias merges of applyDataStreamRestores checked before anything
    /// changes (Elasticsearch fails the whole cluster state update): each
    /// of `aliases` merged into the cluster's alias of its name, as it is
    /// once the data streams restored over (`deleted`) are removed
    /// (DataStreamAlias.removeDataStream).
    pub fn check_data_stream_alias_restores(
        &self,
        aliases: &[DataStreamAliasInfo],
        rename: Option<&dyn Fn(&str) -> Result<String, EsException>>,
        deleted: &[String],
    ) -> Result<(), EsException> {
        let custom = self.gateway.lock().unwrap().project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned();
        let current = crate::data_streams::stored_aliases(custom.as_ref())?;
        for alias in aliases {
            let previous = current.iter().find(|a| a.name == alias.name).and_then(|a| {
                let left = intersect_alias(a, &|d| !deleted.iter().any(|x| x == d));
                (!left.data_streams.is_empty()).then_some(left)
            });
            restore_alias(alias, previous.as_ref(), rename)?;
        }
        Ok(())
    }

    /// RestoreSnapshotStateTask.applyDataStreamRestores, after the indices
    /// were restored: each data stream (updateDataStream: renamed, pointing
    /// to the restored indices) replaces the cluster's of the same name,
    /// and each of the snapshot's aliases (`aliases`, intersected with the
    /// restored data streams) is merged into the cluster's
    /// (DataStreamAlias.restore), in one published cluster state.
    pub fn restore_data_streams(
        &self,
        streams: &[DataStreamToRestore],
        aliases: &[DataStreamAliasInfo],
        rename: Option<&dyn Fn(&str) -> Result<String, EsException>>,
    ) -> Result<(), EsException> {
        if streams.is_empty() && aliases.is_empty() {
            return Ok(());
        }
        let mut gateway = self.gateway.lock().unwrap();
        let before = gateway.project().and_then(|p| p.get(DATA_STREAM_CUSTOM)).cloned();
        let mut custom = before.clone();
        for ds in streams {
            let tree = self.gateway_data_stream(ds)?;
            custom = Some(with_data_stream(custom.as_ref(), &ds.name, tree));
        }
        let mut current = crate::data_streams::stored_aliases(custom.as_ref())?;
        for alias in aliases {
            let at = current.iter().position(|a| a.name == alias.name);
            let restored = restore_alias(alias, at.map(|i| &current[i]), rename)?;
            match at {
                Some(i) => current[i] = restored,
                None => current.push(restored),
            }
        }
        let custom = with_data_stream_aliases(custom.as_ref(), &current);
        let restore = |gateway: &mut crate::gateway::GatewayState| {
            if let Some(before) = &before {
                let _ = gateway.set_project_custom(DATA_STREAM_CUSTOM, before.clone());
            }
        };
        gateway.set_project_custom(DATA_STREAM_CUSTOM, custom).map_err(|e| EsException::internal(e.to_string()))?;
        let checked = gateway.data_streams().map_err(|e| EsException::internal(e.to_string())).and_then(|parsed| {
            let owned = self.owned_metadata(None, &[]);
            crate::aliases::validate_project(&self.alias_holders(&owned), &parsed)
        });
        if let Err(e) = checked {
            restore(&mut gateway);
            return Err(e);
        }
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &[]), &[]) {
            restore(&mut gateway);
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        Ok(())
    }

    /// updateDataStream, in DataStream.toXContent's GATEWAY form: the
    /// snapshot's data stream renamed, its indices the restored ones (their
    /// new uuids), its mappings compressed (EMPTY_MAPPINGS when the
    /// snapshot left them out).
    fn gateway_data_stream(&self, ds: &DataStreamToRestore) -> Result<SmileValue, EsException> {
        let index_entries = |names: &[String]| -> Result<SmileValue, EsException> {
            let mut out = Vec::with_capacity(names.len());
            for name in names {
                let svc = self.get(name).ok_or_else(|| {
                    EsException::internal(format!("the restored index [{name}] of data stream [{}] is missing", ds.name))
                })?;
                out.push(SmileValue::Object(vec![
                    ("index_name".to_string(), SmileValue::String(name.clone())),
                    ("index_uuid".to_string(), SmileValue::String(svc.uuid().to_string())),
                ]));
            }
            Ok(SmileValue::Array(out))
        };
        let SmileValue::Object(fields) = &ds.snapshot.tree else {
            return Err(EsException::internal(format!("data stream [{}] of the snapshot is not an object", ds.snapshot.name)));
        };
        let mut out = Vec::with_capacity(fields.len() + 1);
        let mut mappings = None;
        for (k, v) in fields {
            match k.as_str() {
                "name" => out.push((k.clone(), SmileValue::String(ds.name.clone()))),
                "indices" => out.push((k.clone(), index_entries(&ds.indices)?)),
                "failure_indices" => out.push((k.clone(), index_entries(&ds.failure_indices)?)),
                "mappings" => {
                    let json = serde_json::to_vec(&v.to_json()).map_err(|e| EsException::internal(e.to_string()))?;
                    mappings = Some(json);
                }
                _ => out.push((k.clone(), v.clone())),
            }
        }
        // the mappings come last (ComposableIndexTemplate.EMPTY_MAPPINGS
        // when the snapshot holds none)
        out.push(("mappings".to_string(), SmileValue::Binary(compress(mappings.as_deref().unwrap_or(b"{}")))));
        Ok(SmileValue::Object(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alias(name: &str, streams: &[&str], write: Option<&str>) -> DataStreamAliasInfo {
        DataStreamAliasInfo {
            name: name.into(),
            data_streams: streams.iter().map(|s| s.to_string()).collect(),
            write_data_stream: write.map(str::to_string),
            filters: Vec::new(),
        }
    }

    #[test]
    fn aliases_intersect_and_merge_like_data_stream_alias() {
        let a = alias("a", &["ds1", "ds2"], Some("ds2"));
        let only1 = intersect_alias(&a, &|d| d == "ds1");
        assert_eq!((only1.data_streams.clone(), only1.write_data_stream.clone()), (vec!["ds1".to_string()], None));
        // merged with the cluster's alias: its write data stream is kept
        let merged = restore_alias(&only1, Some(&alias("a", &["ds3"], Some("ds3"))), None).unwrap();
        assert_eq!(merged.write_data_stream.as_deref(), Some("ds3"));
        let mut names = merged.data_streams.clone();
        names.sort();
        assert_eq!(names, ["ds1", "ds3"]);
        // two different write data streams cannot merge
        let e = restore_alias(&a, Some(&alias("a", &["ds3"], Some("ds3"))), None).unwrap_err();
        assert_eq!(e.reason, "cannot merge alias [a], write data stream of this [ds2] and write data stream of other [ds3] are different");
        // renamed
        let rename = |d: &str| -> Result<String, EsException> { Ok(format!("r-{d}")) };
        let renamed = restore_alias(&a, None, Some(&rename)).unwrap();
        assert_eq!(renamed.write_data_stream.as_deref(), Some("r-ds2"));
    }
}
