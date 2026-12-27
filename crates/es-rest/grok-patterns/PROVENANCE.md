# Grok's built-in patterns

These files are byte-for-byte copies of the pattern resources of
elastic/elasticsearch v9.6.0:

- `legacy/` ← `libs/grok/src/main/resources/patterns/legacy/`
- `ecs-v1/` ← `libs/grok/src/main/resources/patterns/ecs-v1/`

They have no license header of their own. They are taken under the
elasticsearch repository's triple license, with AGPL-3.0-only elected,
as the rest of `libs/grok` is (FEATURE_MATRIX component `libs-grok`,
strategy `direct-port-agpl`).

`src/grok.rs` loads them as `GrokBuiltinPatterns` does. Do not edit them:
the GET `_ingest/processor/grok` API returns them as they are.
