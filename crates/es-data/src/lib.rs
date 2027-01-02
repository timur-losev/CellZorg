// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 server/src/main/java/org/elasticsearch/index/mapper/
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port (json.rs, java_fmt.rs, java_text.rs and java_time.rs are original)
//
// Data layer: date parsing, mappings, and the document parser that turns
// JSON documents into the Lucene fields of an Elasticsearch shard.

pub mod analysis;
pub mod analysis_filters;
pub mod analysis_scripts;
pub mod date;
pub mod date_formatters;
pub mod digest;
pub mod dissect;
pub mod document;
pub mod environment;
pub mod feature_flags;
pub mod field_array;
pub mod geo;
pub mod geo_polygon_decomposer;
pub mod geometry;
pub mod glob;
pub mod header_warning;
pub mod ignored_source;
pub mod inet;
pub mod java_codec;
pub mod java_fmt;
pub mod java_text;
pub mod java_uri;
pub mod java_time;
pub mod json;
pub mod keystore;
pub mod range;
pub mod mapping;
pub mod mapping_merge;
pub mod mapping_source;
pub mod rounding;
pub mod similarity;
pub mod slice;
pub mod source_filter;
pub mod synthetic;
pub mod time_series;
pub mod token_filter;
pub mod tsid;
pub mod tz;
pub mod vector_value;
pub mod xcontent_data;
