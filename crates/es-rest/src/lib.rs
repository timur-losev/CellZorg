// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (per-module provenance in each file)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port (http.rs and json.rs are original)
//
// Elasticsearch-compatible REST layer: index administration and metadata
// (get index, mappings, settings), cluster health, document writes and
// reads, search and count.

pub mod ack;
pub mod action;
pub mod admin;
pub mod aggs;
pub mod aliases;
pub mod analyze;
pub mod auto_create;
pub mod can_match;
pub mod cat;
pub mod cat_actions;
pub mod cat_allocation;
pub mod cat_indices;
pub mod cat_cluster;
pub mod cat_segments;
pub mod cat_shards;
pub mod close_open;
pub mod cluster_settings;
pub mod cluster_state;
pub mod desired_nodes;
pub mod documents;
pub mod dsl;
pub mod fetch_doc_fields;
pub mod fetch_fields;
pub(crate) mod flattened_query;
pub(crate) mod fuzziness;
pub(crate) mod intervals_query;
pub(crate) mod blended_term_query;
pub(crate) mod combined_fields;
pub(crate) mod query_string;
pub(crate) mod simple_query_string;
pub(crate) mod match_builders;
pub(crate) mod multi_match;
pub(crate) mod multi_phrase_prefix;
pub(crate) mod span_query;
pub(crate) mod span_rewrite;
pub mod features;
pub mod field_caps;
pub mod fs_probe;
pub mod os_probe;
pub mod get_field_mapping;
pub mod get_index;
pub use es_index::glob;
pub mod health;
pub mod http;
pub mod ip_query;
pub mod index_block;
pub mod index_versions;
pub mod indices_options;
pub mod indices_stats;
pub mod json;
pub mod knn;
pub mod legacy_templates;
pub mod local_node;
pub mod match_query;
pub mod media_type;
pub mod multi_get;
pub mod multi_term;
pub mod nested_helper;
pub mod nodes_info;
pub mod nodes_stats;
pub mod number_query;
pub mod path_trie;
pub mod put_mapping;
pub mod put_settings;
pub mod range_query;
pub mod recovery;
pub mod query_builder_json;
pub mod query_phase;
pub(crate) mod queries;
pub mod resolver;
pub mod rest;
mod rest_api_routes;
pub mod retriever;
pub mod root;
pub mod script;
pub mod router;
pub mod search;
pub mod search_params;
pub mod settings_xcontent;
pub mod simulate_templates;
pub mod sort;
pub mod source_filter;
mod synthetic_vectors;
pub mod synonyms;
pub mod templates;
pub mod term_vectors;
pub mod ts_routing;
pub mod update;
pub(crate) mod token_filter;
