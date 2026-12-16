// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (per-module provenance in each file)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port (http.rs and json.rs are original)
//
// Elasticsearch-compatible REST layer: index administration, document
// writes and reads, search and count.

pub mod action;
pub mod admin;
pub mod aggs;
pub mod documents;
pub mod health;
pub mod dsl;
pub mod http;
pub mod json;
pub mod rest;
pub mod root;
pub mod search_params;
