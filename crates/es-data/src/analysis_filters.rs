// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0
//   modules/analysis-common/src/main/java/org/elasticsearch/analysis/common/UniqueTokenFilter.java
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
//
// Elasticsearch's own token filters, plugged into Lucene's analysis
// chains (core-analysis-lucene's StreamFilter).

use core_analysis_lucene::chain::{CharArraySet, StreamFilter};
use core_analysis_lucene::filters::filtering;
use core_analysis_lucene::standard::Analyzed;

/// UniqueTokenFilter: a token whose term an earlier token had is dropped,
/// as FilteringTokenFilter drops it (its position increment goes to the
/// next token kept). With only_on_same_position, only a term seen at the
/// same position. This is the filter of indices created since
/// UNIQUE_TOKEN_FILTER_POS_FIX (8.15); older indices' filter, which
/// dropped increments, is not ported.
#[derive(Debug)]
pub struct UniqueTokenFilter {
    pub only_on_same_position: bool,
}

impl StreamFilter for UniqueTokenFilter {
    fn apply(&self, input: Analyzed) -> Analyzed {
        let mut previous = CharArraySet::new([], false);
        filtering(input, |t| {
            let duplicate = if self.only_on_same_position {
                if t.position_increment > 0 {
                    previous = CharArraySet::new([], false);
                }
                t.position_increment == 0 && previous.contains(&t.term)
            } else {
                previous.contains(&t.term)
            };
            previous.add(&t.term);
            !duplicate
        })
    }

    fn sharing_key(&self) -> String {
        format!("unique:{}", self.only_on_same_position)
    }
}
