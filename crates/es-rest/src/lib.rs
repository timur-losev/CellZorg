// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (per-module provenance in each file)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port (http.rs and json.rs are original)
//
// Elasticsearch-compatible REST layer over the Rust search runtime.

pub mod action;
pub mod aggs;
pub mod date;
pub mod dsl;
pub mod http;
pub mod json;
