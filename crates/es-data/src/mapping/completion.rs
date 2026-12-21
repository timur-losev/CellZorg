// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources:
//   server/src/main/java/org/elasticsearch/index/mapper/CompletionFieldMapper.java (Builder,
//     Defaults, getParameters, buildAnalyzer, build)
//   server/src/main/java/org/elasticsearch/index/mapper/FieldMapper.java (Parameter.analyzerParam,
//     boolParam, intParam, Builder.parse, toXContent)
//
// The `completion` field mapper's parameters: the index analyzer (`simple`
// unless given; never checked against an analysis mode), the search
// analyzer (the index analyzer unless given), whether separators and
// position increments are kept, the input length limit, and the context
// mappings (refused here: not supported yet). The analyzers and the
// limit are what the document parser and the completion suggester read.

use serde_json::{Map, Value};

use super::{
    bool_param, builder_param, int_param, java_text, mpe, parse_meta, Echo, FieldMapping, LeafKind, MappingError, Pending,
};
use crate::analysis::Resolved;

/// CompletionFieldMapper.Defaults
pub const DEFAULT_PRESERVE_SEPARATORS: bool = true;
pub const DEFAULT_POSITION_INCREMENTS: bool = true;
pub const DEFAULT_MAX_INPUT_LENGTH: i32 = 50;
/// the builder's default analyzer: IndexAnalyzers.get("simple")
pub const DEFAULT_ANALYZER: &str = "simple";
/// Builder.getParameters() order
const PARAMS: [&str; 7] =
    ["analyzer", "search_analyzer", "preserve_separators", "preserve_position_increments", "max_input_length", "contexts", "meta"];

/// The completion mapper's own parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    /// the index analyzer as given (None: `simple`)
    pub analyzer: Option<String>,
    /// the search analyzer as given (None: the index analyzer)
    pub search_analyzer: Option<String>,
    pub preserve_separators: bool,
    pub preserve_position_increments: bool,
    pub max_input_length: i32,
}

impl Completion {
    pub fn analyzer_name(&self) -> &str {
        self.analyzer.as_deref().unwrap_or(DEFAULT_ANALYZER)
    }

    pub fn search_analyzer_name(&self) -> &str {
        self.search_analyzer.as_deref().unwrap_or_else(|| self.analyzer_name())
    }

    /// FieldMapper.Builder.toXContent: analyzer, preserve_separators,
    /// preserve_position_increments and max_input_length always
    /// (alwaysSerialize), the search analyzer when it differs from its
    /// default, in getParameters order (meta is written by the caller).
    pub fn write_params(&self, put: &mut impl FnMut(&str, Value)) {
        put("analyzer", self.analyzer_name().into());
        if self.search_analyzer_name() != self.analyzer_name() {
            put("search_analyzer", self.search_analyzer_name().into());
        }
        put("preserve_separators", self.preserve_separators.into());
        put("preserve_position_increments", self.preserve_position_increments.into());
        put("max_input_length", self.max_input_length.into());
    }
}

/// Builder.parse for a completion mapper named `name` (full path `full`).
pub(super) fn parse(
    full: &str,
    name: &str,
    obj: &Map<String, Value>,
    in_multi_field: bool,
    pending: &mut Pending,
) -> Result<FieldMapping, MappingError> {
    let seq = pending.next_seq();
    let mut multi_fields = Vec::new();
    let mut source_keep = None;
    let unsupported = |k: &str| format!("parameter [{k}] on field [{full}] of type [completion] is not supported yet");
    let mut c = Completion {
        analyzer: None,
        search_analyzer: None,
        preserve_separators: DEFAULT_PRESERVE_SEPARATORS,
        preserve_position_increments: DEFAULT_POSITION_INCREMENTS,
        max_input_length: DEFAULT_MAX_INPUT_LENGTH,
    };
    let mut meta = None;
    for (k, v) in obj {
        if builder_param(k, v, full, name, in_multi_field, &mut multi_fields, &mut source_keep, pending, &unsupported)? {
            continue;
        }
        let k = k.as_str();
        // the deprecated name of max_input_length (its use warns)
        if k == "max_input_len" {
            pending.unsupported(unsupported(k));
            continue;
        }
        if !PARAMS.contains(&k) {
            return Err(mpe(format!("unknown parameter [{k}] on mapper [{name}] of type [completion]")));
        }
        if v.is_null() {
            return Err(mpe(format!("[{k}] on mapper [{name}] of type [completion] must not have a [null] value")));
        }
        match k {
            // Parameter.analyzerParam: IndexAnalyzers.get(o.toString())
            "analyzer" | "search_analyzer" => {
                let analyzer = java_text(v);
                match pending.analysis.get(&analyzer) {
                    Resolved::Missing => {
                        return Err(super::iae(format!("analyzer [{analyzer}] has not been configured in mappings")))
                    }
                    Resolved::NotSupported(e) => pending.unsupported(e.reason()),
                    Resolved::Found(_) => {
                        if k == "analyzer" {
                            c.analyzer = Some(analyzer);
                        } else {
                            c.search_analyzer = Some(analyzer);
                        }
                    }
                }
            }
            "preserve_separators" => c.preserve_separators = bool_param(v, k)?,
            "preserve_position_increments" => c.preserve_position_increments = bool_param(v, k)?,
            "max_input_length" => {
                let n = int_param(v)?;
                if n <= 0 {
                    return Err(super::iae(format!("[max_input_length] must be > 0 but was [{n}]")));
                }
                c.max_input_length = n;
            }
            "contexts" => pending.unsupported(unsupported(k)),
            _ => meta = parse_meta(name, v)?,
        }
    }
    multi_fields.sort_by(|a: &FieldMapping, b: &FieldMapping| a.full_path.encode_utf16().cmp(b.full_path.encode_utf16()));
    Ok(FieldMapping {
        full_path: full.to_string(),
        kind: LeafKind::Completion(Box::new(c)),
        index: true,
        doc_values: false,
        store: false,
        time_series_dimension: false,
        time_series_metric: None,
        multi_fields,
        echo: Echo { meta, ..Echo::default() },
        source_keep,
        seq,
    })
}
