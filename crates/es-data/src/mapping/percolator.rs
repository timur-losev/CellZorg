// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/percolator/src/main/java/org/elasticsearch/percolator/PercolatorFieldMapper.java
//     (TypeParser, Builder.build and its field builders, iterator, CONTENT_TYPE,
//     the sub-field names, the extraction results)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// The `percolator` field: a query stored per document. Its type parser
// reads no parameter (any one given is left for checkNoRemainingFields),
// and its mapper holds five internal fields: `extracted_terms` and
// `extraction_result` (keywords without doc values), `query_builder_field`
// (binary, with doc values), `minimum_should_match_field` (an integer
// with doc values only) and `range_field` (an ip_range without doc values).

use serde_json::{json, Map, Value};

use super::{mpe, remaining_fields, FieldMapping, LeafKind, MappingError, Pending};

pub const PERCOLATOR: &str = "percolator";
pub const EXTRACTED_TERMS: &str = "extracted_terms";
pub const EXTRACTION_RESULT: &str = "extraction_result";
pub const QUERY_BUILDER_FIELD: &str = "query_builder_field";
pub const RANGE_FIELD: &str = "range_field";
pub const MINIMUM_SHOULD_MATCH_FIELD: &str = "minimum_should_match_field";
pub const EXTRACTION_COMPLETE: &str = "complete";
pub const EXTRACTION_PARTIAL: &str = "partial";
pub const EXTRACTION_FAILED: &str = "failed";

/// The internal fields, in the mapper's iterator order
#[derive(Clone, Debug)]
pub struct Percolator {
    pub fields: Vec<FieldMapping>,
}

impl Percolator {
    fn field(&self, leaf: &str) -> &FieldMapping {
        self.fields.iter().find(|f| f.full_path.rsplit('.').next() == Some(leaf)).expect("an internal field of the percolator")
    }

    pub fn query_builder_field(&self) -> &str {
        &self.field(QUERY_BUILDER_FIELD).full_path
    }

    pub fn extraction_result_field(&self) -> &str {
        &self.field(EXTRACTION_RESULT).full_path
    }

    pub fn extracted_terms_field(&self) -> &str {
        &self.field(EXTRACTED_TERMS).full_path
    }

    pub fn minimum_should_match_field(&self) -> &str {
        &self.field(MINIMUM_SHOULD_MATCH_FIELD).full_path
    }

    pub fn range_field(&self) -> &str {
        &self.field(RANGE_FIELD).full_path
    }
}

/// TypeParser.parse: nothing read from the node, so every parameter but
/// the type is a remaining one; then Builder.build's internal fields
pub(super) fn parse(full: &str, name: &str, obj: &Map<String, Value>, pending: &mut Pending) -> Result<FieldMapping, MappingError> {
    let remaining: Vec<(&String, &Value)> = obj.iter().filter(|(k, _)| k.as_str() != "type").collect();
    if !remaining.is_empty() {
        return Err(mpe(format!("Mapping definition for [{name}] has unsupported parameters: {}", remaining_fields(&remaining))));
    }
    let seq = pending.next_seq();
    // createExtractQueryFieldBuilder (twice), createQueryBuilderFieldBuilder,
    // createExtractedRangeFieldBuilder, createMinimumShouldMatchField
    let specs: [(&str, &str, Value); 5] = [
        (EXTRACTED_TERMS, "keyword", json!({"doc_values": false})),
        (EXTRACTION_RESULT, "keyword", json!({"doc_values": false})),
        (QUERY_BUILDER_FIELD, "binary", json!({"doc_values": true})),
        (MINIMUM_SHOULD_MATCH_FIELD, "integer", json!({"index": false})),
        (RANGE_FIELD, "ip_range", json!({"doc_values": false})),
    ];
    let mut fields = Vec::with_capacity(specs.len());
    for (leaf, ty, def) in specs {
        let def = def.as_object().cloned().unwrap_or_default();
        let mut f = super::parse_leaf(&format!("{full}.{leaf}"), leaf, ty, &def, false, pending)?;
        f.seq = seq;
        fields.push(f);
    }
    Ok(FieldMapping {
        full_path: full.to_string(),
        kind: LeafKind::Percolator(Box::new(Percolator { fields })),
        // PercolatorFieldType: IndexType.NONE, no doc values
        index: false,
        doc_values: false,
        store: false,
        time_series_dimension: false,
        time_series_metric: None,
        multi_fields: Vec::new(),
        echo: super::Echo::default(),
        source_keep: None,
        copy_to: Vec::new(),
        seq,
        script: None,
    })
}

/// doXContentBody: the type alone
pub fn render() -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("type".into(), PERCOLATOR.into());
    out
}

#[cfg(test)]
mod tests {
    use super::super::Mapping;

    #[test]
    fn internal_fields_and_refused_parameters() {
        let m = Mapping::parse(&serde_json::json!({"properties": {"q": {"type": "percolator"}}})).expect("a mapping");
        let f = m.lookup("q").expect("the field");
        let super::LeafKind::Percolator(p) = &f.kind else { panic!("a percolator") };
        let names: Vec<&str> = p.fields.iter().map(|f| f.full_path.as_str()).collect();
        assert_eq!(
            names,
            ["q.extracted_terms", "q.extraction_result", "q.query_builder_field", "q.minimum_should_match_field", "q.range_field"]
        );
        assert!(!p.fields[3].index && p.fields[3].doc_values && p.fields[2].doc_values && !p.fields[0].doc_values);
        let e = Mapping::parse(&serde_json::json!({"properties": {"q": {"type": "percolator", "index": false}}})).unwrap_err();
        assert_eq!(e.reason, "Failed to parse mapping: Mapping definition for [q] has unsupported parameters:  [index : false]");
    }
}
