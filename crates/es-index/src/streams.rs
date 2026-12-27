// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   server/src/main/java/org/elasticsearch/common/streams/StreamType.java
//   server/src/main/java/org/elasticsearch/cluster/metadata/StreamsMetadata.java
//   modules/streams/src/main/java/org/elasticsearch/rest/streams/logs/TransportLogsStreamsToggleActivation.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Streams: the logs, logs.ecs and logs.otel streams a project enables or
// disables, kept as the project custom `streams` (StreamsMetadata, its
// XContent fields logs_enabled, logs_ecs_enabled and logs_otel_enabled).

use es_codec::smile::SmileValue;

use crate::errors::EsException;
use crate::gateway::GatewayState;
use crate::indices::IndicesService;

/// StreamsMetadata.TYPE
pub const STREAMS_CUSTOM: &str = "streams";

/// StreamType, in declaration order
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StreamType {
    Logs,
    LogsEcs,
    LogsOtel,
}

/// StreamType.VALUES
pub const STREAM_TYPES: [StreamType; 3] = [StreamType::Logs, StreamType::LogsEcs, StreamType::LogsOtel];

impl StreamType {
    pub fn stream_name(self) -> &'static str {
        match self {
            StreamType::Logs => "logs",
            StreamType::LogsEcs => "logs.ecs",
            StreamType::LogsOtel => "logs.otel",
        }
    }

    /// StreamType.fromString
    pub fn from_string(text: &str) -> Result<StreamType, EsException> {
        match text {
            "logs.otel" => Ok(StreamType::LogsOtel),
            "logs.ecs" => Ok(StreamType::LogsEcs),
            "logs" => Ok(StreamType::Logs),
            _ => Err(EsException::illegal_argument(format!("Unknown stream type [{text}]"))),
        }
    }

    fn enabled_in(self, metadata: &StreamsMetadata) -> bool {
        match self {
            StreamType::Logs => metadata.logs_enabled,
            StreamType::LogsEcs => metadata.logs_ecs_enabled,
            StreamType::LogsOtel => metadata.logs_otel_enabled,
        }
    }

    fn matches_stream_prefix(self, index: &str) -> bool {
        index.strip_prefix(self.stream_name()).is_some_and(|rest| rest.starts_with('.'))
    }
}

/// StreamsMetadata (EMPTY: all disabled)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamsMetadata {
    pub logs_enabled: bool,
    pub logs_ecs_enabled: bool,
    pub logs_otel_enabled: bool,
}

impl StreamsMetadata {
    /// StreamsMetadata.fromXContent over the custom (an absent or
    /// non-boolean field: false)
    fn of(custom: Option<&SmileValue>) -> StreamsMetadata {
        let flag = |k: &str| matches!(custom.and_then(|c| c.get(k)), Some(SmileValue::Bool(true)));
        StreamsMetadata {
            logs_enabled: flag("logs_enabled"),
            logs_ecs_enabled: flag("logs_ecs_enabled"),
            logs_otel_enabled: flag("logs_otel_enabled"),
        }
    }

    /// toXContentChunked: the three fields in this order
    fn to_custom(self) -> SmileValue {
        SmileValue::Object(vec![
            ("logs_enabled".to_string(), SmileValue::Bool(self.logs_enabled)),
            ("logs_ecs_enabled".to_string(), SmileValue::Bool(self.logs_ecs_enabled)),
            ("logs_otel_enabled".to_string(), SmileValue::Bool(self.logs_otel_enabled)),
        ])
    }

    pub fn is_enabled(&self, stream: StreamType) -> bool {
        stream.enabled_in(self)
    }

    /// toggleLogs / toggleECS / toggleOTel
    fn toggle(mut self, stream: StreamType, enabled: bool) -> StreamsMetadata {
        match stream {
            StreamType::Logs => self.logs_enabled = enabled,
            StreamType::LogsEcs => self.logs_ecs_enabled = enabled,
            StreamType::LogsOtel => self.logs_otel_enabled = enabled,
        }
        self
    }

    /// StreamType.exactEnabledStreamMatch: the enabled stream `index` names
    pub fn exact_enabled_stream_match(&self, index: &str) -> Option<StreamType> {
        STREAM_TYPES.into_iter().find(|t| self.is_enabled(*t) && t.stream_name() == index)
    }

    /// StreamType.enabledParentStreamOf: the enabled stream `index` would
    /// be a child of (the most fine-grained one, else logs); none for the
    /// name of an enabled stream itself.
    pub fn enabled_parent_stream_of(&self, index: &str) -> Option<StreamType> {
        if self.exact_enabled_stream_match(index).is_some() {
            return None;
        }
        let matching: Vec<StreamType> =
            STREAM_TYPES.into_iter().filter(|t| self.is_enabled(*t) && t.matches_stream_prefix(index)).collect();
        match matching.as_slice() {
            [] => None,
            [one] => Some(*one),
            many => Some(many.iter().copied().find(|t| *t != StreamType::Logs).unwrap_or(StreamType::Logs)),
        }
    }
}

impl GatewayState {
    fn streams_metadata(&self) -> StreamsMetadata {
        StreamsMetadata::of(self.project().and_then(|p| p.get(STREAMS_CUSTOM)))
    }
}

impl IndicesService {
    /// The project's StreamsMetadata (EMPTY when the custom is absent).
    pub fn streams_metadata(&self) -> StreamsMetadata {
        self.gateway.lock().unwrap().streams_metadata()
    }

    /// TransportLogsStreamsToggleActivation.masterOperation: nothing to do
    /// when the stream is in that state already; a stream is not enabled
    /// while an index of its name, or a child name, exists.
    pub fn toggle_stream(&self, stream: StreamType, enable: bool) -> Result<(), EsException> {
        let mut gateway = self.gateway.lock().unwrap();
        let current = gateway.streams_metadata();
        if current.is_enabled(stream) == enable {
            return Ok(());
        }
        let name = stream.stream_name();
        if enable {
            // logsIndexExists over ProjectMetadata.getConcreteAllIndices
            let exists = self
                .owned_metadata(None, &[])
                .iter()
                .any(|m| m.name == name || m.name.strip_prefix(name).is_some_and(|rest| rest.starts_with('.')));
            if exists {
                return Err(EsException::new(
                    "status_exception",
                    format!("Cannot enable streams: indices named '{name}' or starting with '{name}.' already exist."),
                    409,
                ));
            }
        }
        let updated = current.toggle(stream, enable);
        gateway.set_project_custom(STREAMS_CUSTOM, updated.to_custom()).map_err(|e| EsException::internal(e.to_string()))?;
        if let Err(e) = gateway.publish(&self.owned_metadata(None, &[]), &[]) {
            let _ = gateway.set_project_custom(STREAMS_CUSTOM, current.to_custom());
            return Err(EsException::internal(format!("failed to publish the cluster state: {e}")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_streams_prefer_the_finest_enabled_stream() {
        let all = StreamsMetadata { logs_enabled: true, logs_ecs_enabled: false, logs_otel_enabled: true };
        assert_eq!(all.enabled_parent_stream_of("logs.otel"), None);
        assert_eq!(all.enabled_parent_stream_of("logs.otel.foo"), Some(StreamType::LogsOtel));
        assert_eq!(all.enabled_parent_stream_of("logs.ecs.foo"), Some(StreamType::Logs));
        assert_eq!(all.enabled_parent_stream_of("logs"), None);
        assert_eq!(all.enabled_parent_stream_of("logsx"), None);
        assert_eq!(all.exact_enabled_stream_match("logs.otel"), Some(StreamType::LogsOtel));
        assert_eq!(all.exact_enabled_stream_match("logs.ecs"), None);
        let none = StreamsMetadata::default();
        assert_eq!(none.enabled_parent_stream_of("logs.otel.foo"), None);
    }
}
