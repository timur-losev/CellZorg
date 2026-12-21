// SPDX-License-Identifier: AGPL-3.0-only
// Method: original. Glue between the break iterators of the
// cr-break-iterator crate and the ported highlighter's BreakIterator trait.

//! The JDK's sentence and word BreakIterator instances for Locale.ROOT
//! (`BreakIterator.getSentenceInstance` / `getWordInstance`) behind the
//! highlighter's BreakIterator trait.

use core_codec_lucene::break_iterator::{BreakIterator, DONE};
use cr_break_iterator::{BreakIter, Rules, SentenceRules, WordRules};

/// One JDK instance.
pub(crate) struct JdkBreakIterator<R: Rules>(BreakIter<R>);

pub(crate) fn sentence() -> JdkBreakIterator<SentenceRules> {
    JdkBreakIterator(BreakIter::new())
}

pub(crate) fn word() -> JdkBreakIterator<WordRules> {
    JdkBreakIterator(BreakIter::new())
}

impl<R: Rules> BreakIterator for JdkBreakIterator<R> {
    fn set_text(&mut self, text: &[u16]) {
        self.0.set_text(text);
    }

    fn text_len(&self) -> i32 {
        self.0.text_len()
    }

    fn current(&self) -> i32 {
        self.0.current()
    }

    fn first(&mut self) -> i32 {
        self.0.first()
    }

    fn last(&mut self) -> i32 {
        self.0.last()
    }

    fn next(&mut self) -> i32 {
        self.0.next()
    }

    fn previous(&mut self) -> i32 {
        self.0.previous()
    }

    // The highlighter asks for offsets within the text only (the JDK's
    // IllegalArgumentException never arises there); one outside it would
    // be a bug in the caller, reported as DONE.
    fn following(&mut self, offset: i32) -> i32 {
        let r = self.0.following(offset);
        debug_assert!(r.is_ok(), "following({offset}) outside the text");
        r.unwrap_or(DONE)
    }

    fn preceding(&mut self, offset: i32) -> i32 {
        let r = self.0.preceding(offset);
        debug_assert!(r.is_ok(), "preceding({offset}) outside the text");
        r.unwrap_or(DONE)
    }
}
