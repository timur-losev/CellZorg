// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   modules/data-streams/src/main/java/org/elasticsearch/datastreams/UpdateTimeSeriesRangeService.java
//     (perform, updateTimeSeriesTemporalRange, scheduleTask, onMaster)
//   server/src/main/java/org/elasticsearch/cluster/metadata/ProjectMetadata.java
//     (Builder.updateSettings: the settings version bumped; Builder.put: the version)
//
// The end time of a time_series data stream's write index moves forward as
// time passes, so documents of the present keep finding a backing index:
// every poll interval (time_series.poll_interval, 3m by default; this node
// takes no other value) the master sets it to now plus the index's look-ahead
// time plus the poll interval, to the second, when that is later than the
// current end. The elected master runs it at once and then every interval
// (a fixed delay); this node is always the master. Elasticsearch's guard
// against overlapping runs (an AtomicBoolean) is the single scheduler
// thread here (JVM artifact).

use super::*;

impl IndicesService {
    /// UpdateTimeSeriesRangeService.updateTimeSeriesTemporalRange at `now_ms`:
    /// the write index of each time_series data stream that is not
    /// replicated gets the later end time, all in one cluster state. A data
    /// stream that cannot be updated is reported and left as it is.
    pub fn update_time_series_ranges(&self, now_ms: i64) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let streams = gateway.data_streams().map_err(|e| EsException::internal(e.to_string()))?;
        let mut services = Vec::new();
        let mut changed = Vec::new();
        for ds in streams.streams.iter().filter(|s| s.index_mode.as_deref() == Some("time_series") && !s.replicated) {
            let Some(head) = ds.indices.last() else { continue };
            let updated = (|| -> Result<Option<(Arc<IndexService>, IndexMetadata)>, EsException> {
                let svc = self.get(head).ok_or_else(|| EsException::index_not_found(head))?;
                let mut meta = svc.metadata();
                let get = |k: &str| meta.settings.get(k).map(crate::templates::setting_value_text);
                let key = crate::time_series::INDEX_TIME_SERIES_END_TIME;
                let current_end = crate::time_series::date_setting(key, &get)?;
                let look_ahead = crate::time_series_provider::look_ahead_ms(&get)?;
                let new_end = crate::time_series_provider::canonical_bound(
                    now_ms + look_ahead + crate::time_series_provider::TIME_SERIES_POLL_INTERVAL_MS,
                );
                if new_end <= current_end {
                    return Ok(None);
                }
                // DataStream.validate after the update: the write index is
                // the newest, so its later end overlaps no other range
                let text = crate::time_series_provider::format_bound(new_end);
                meta.settings.insert(key.to_string(), SettingValue::Str(text));
                meta.settings_version += 1;
                meta.version += 1;
                Ok(Some((svc, meta)))
            })();
            match updated {
                Ok(Some((svc, meta))) => {
                    services.push(svc);
                    changed.push(meta);
                }
                Ok(None) => {}
                Err(e) => eprintln!(
                    "unable to update [{}] for data stream [{}] and backing index [{head}]: {}",
                    crate::time_series::INDEX_TIME_SERIES_END_TIME,
                    ds.name,
                    e.reason
                ),
            }
        }
        if changed.is_empty() {
            return Ok(());
        }
        gateway.publish(&self.owned_with(&changed), &[]).map_err(publish_failed)?;
        for meta in changed {
            self.record_and_apply(&services, meta)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index_templates::{ComposableIndexTemplate, DataStreamTemplate};
    use crate::templates::Template;

    fn no_filters(_: &IndexMetadata, _: &str, _: &[u8]) -> Result<(), EsException> {
        unreachable!("no alias filters here")
    }
    fn same_name(n: &str) -> Result<String, EsException> {
        Ok(n.to_string())
    }

    #[test]
    fn the_write_index_end_time_moves_forward() {
        let data = std::env::temp_dir().join(format!("cz-ts-range-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let svc = IndicesService::open(&data).unwrap();
        let settings = BTreeMap::from([("index.mode".to_string(), Some(SettingValue::Str("time_series".into())))]);
        let mappings = br#"{"_doc":{"properties":{"@timestamp":{"type":"date"},"host":{"type":"keyword","time_series_dimension":true}}}}"#;
        let template = ComposableIndexTemplate {
            index_patterns: vec!["m-*".into()],
            template: Some(Template { settings: Some(settings.clone()), mappings: Some(mappings.to_vec()), ..Default::default() }),
            data_stream: Some(DataStreamTemplate::default()),
            ..Default::default()
        };
        svc.put_index_template("m", true, template, Some(&settings), &no_filters, &same_name).unwrap();
        let before = crate::shard::now_millis();
        svc.create_data_stream("m-a", &no_filters, &same_name).unwrap();
        let streams = svc.gateway.lock().unwrap().data_streams().unwrap();
        let ds = streams.streams.iter().find(|s| s.name == "m-a").unwrap();
        assert_eq!(ds.index_mode.as_deref(), Some("time_series"));
        let head = svc.get(&ds.indices[0]).unwrap();
        let end = |svc: &IndexService| {
            let meta = svc.metadata();
            let text = meta.setting(crate::time_series::INDEX_TIME_SERIES_END_TIME).unwrap().to_string();
            (crate::time_series::parse_date_setting(crate::time_series::INDEX_TIME_SERIES_END_TIME, &text).unwrap(), meta.settings_version)
        };
        let meta = head.metadata();
        assert_eq!(meta.settings.get("index.dimensions"), Some(&SettingValue::List(vec!["host".into()])));
        assert_eq!(meta.setting("index.disable_sequence_numbers"), Some("true"));
        let (created_end, version) = end(&head);
        // nine minutes ahead of the creation, to the second
        assert!(created_end >= before - before % 1_000 + 9 * 60_000 && created_end <= crate::shard::now_millis() + 9 * 60_000);
        // an earlier poll leaves it; a later one moves it to now + look
        // ahead + poll interval
        svc.update_time_series_ranges(before - 3_600_000).unwrap();
        assert_eq!(end(&head), (created_end, version));
        let later = before + 3_600_000 + 123;
        svc.update_time_series_ranges(later).unwrap();
        let expected = later - later % 1_000 + 12 * 60_000;
        assert_eq!(end(&svc.get(&ds.indices[0]).unwrap()), (expected, version + 1));
        drop(head);
        drop(svc);
        std::fs::remove_dir_all(&data).unwrap();
    }
}
