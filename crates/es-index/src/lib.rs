// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (per-module provenance in each file)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Elasticsearch-compatible shard write path: the engine (sequence numbers,
// versions, refresh scopes, Lucene commits), the translog, shard-level
// state files and the UUID generators they use.

pub mod engine;
pub mod translog;
pub mod uuids;
