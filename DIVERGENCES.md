# DIVERGENCES — registry of known behavior differences vs. Elasticsearch 9.6.0

Rules: COMPATIBILITY.md §4. Every intentional or unavoidable divergence gets a
row here via PR; CI conformance exemptions must reference a row id. No silent
divergence. This file ships with releases.

| id | layer | API / field | ES 9.6.0 behavior | Our behavior | Reason | Impact / workaround |
|---|---|---|---|---|---|---|
| D-0001 | REST | request-body parse errors (`x_content_parse_exception`, `parsing_exception`) | reason prefixed with `[line:col]` of the offending token, `line`/`col` fields, `caused_by` chain (e.g. `[1:62] [terms] failed to parse field [size]` caused by `illegal_argument_exception`) | same HTTP status; the innermost error type and reason, no position, no `caused_by`; an unknown aggregation type answers `unsupported_query_exception` like the not-yet-implemented ones, since we keep no registry of ES's names yet | the JSON reader (serde_json `Value`) keeps no token positions | clients that branch on status or the root error type are unaffected; message text differs. Temporary: closed by a position-tracking JSON reader. Cases: test-oracles/http-cases/known-divergent-D0001-parse-positions.json |
