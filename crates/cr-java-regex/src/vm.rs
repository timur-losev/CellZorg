// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-regex/matching.md, specs/jdk-regex/api.md (§3, §6), specs/jdk-regex/errors.md (§5)
// No Elastic source code consulted. No JDK source code consulted.

//! A backtracking machine over UTF-16 text with an explicit stack: a
//! frame is either a path to try later or an undo record, so that failing
//! back past an instruction restores the captures and registers it set.
//! Input is read as code points from the whole text, so that a high
//! surrogate at the region's end, whose low half lies beyond it, does not
//! fit (matching.md §7); every UTF-16 unit read counts against the read
//! budget of errors.md §5.

use crate::ast::{Assert, Fold, Greed};
use crate::compile::{Inst, Program};
use crate::unicode::{self, gc};

pub(crate) const NONE: usize = usize::MAX;

/// The read budget was exhausted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LimitExceeded;

/// Where and how an operation matches.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bounds {
    pub from: usize,
    pub to: usize,
    pub anchoring: bool,
    pub transparent: bool,
    /// the end of the previous match, for `\G`
    pub last_end: usize,
}

enum Frame {
    Branch { pc: usize, pos: usize },
    Cap { i: usize, old: usize },
    Reg { i: usize, old: usize },
    Limit { old: usize },
    ReqEnd { old: bool },
    /// below a negative lookaround's body: reached by failing, the body
    /// did not match and the lookaround holds
    NegLook { pc: usize, pos: usize, limit: usize, hit: bool, ahead: bool },
    /// a lookbehind's next start to try
    Behind { pc: usize, next: usize, last: usize },
    /// a greedy single-character loop that can give back one more
    Greedy { pc: usize, floor: usize, base: usize, pos: usize },
    /// a reluctant single-character loop that can take one more
    Lazy { pc: usize, one: usize, count: u32, max: Option<u32>, pos: usize },
}

impl Frame {
    fn is_undo(&self) -> bool {
        matches!(self, Frame::Cap { .. } | Frame::Reg { .. } | Frame::Limit { .. } | Frame::ReqEnd { .. })
    }
}

fn is_high(u: u16) -> bool {
    (0xD800..=0xDBFF).contains(&u)
}

fn is_low(u: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&u)
}

fn pair(h: u16, l: u16) -> u32 {
    0x10000 + ((u32::from(h) - 0xD800) << 10) + (u32::from(l) - 0xDC00)
}

fn is_terminator(c: u32) -> bool {
    matches!(c, 0x0A | 0x0D | 0x85 | 0x2028 | 0x2029)
}

/// Whether input `c` matches pattern character `p`.
pub(crate) fn same(c: u32, p: u32, fold: Fold) -> bool {
    c == p
        || match fold {
            Fold::None => false,
            Fold::Ascii => unicode::ascii_swap(c) == Some(p),
            Fold::Unicode => unicode::fold(c) == unicode::fold(p),
        }
}

/// The start of the code point that ends at `pos`, no earlier than `base`.
pub(crate) fn step_back(t: &[u16], pos: usize, base: usize) -> usize {
    if pos >= base + 2 && is_low(t[pos - 1]) && is_high(t[pos - 2]) {
        pos - 2
    } else {
        pos - 1
    }
}

/// The position after the code point at `i` (for advancing a search).
pub(crate) fn step(t: &[u16], i: usize) -> usize {
    if i + 1 < t.len() && is_high(t[i]) && is_low(t[i + 1]) {
        i + 2
    } else {
        i + 1
    }
}

pub(crate) struct Vm<'a> {
    prog: &'a Program,
    t: &'a [u16],
    from: usize,
    to: usize,
    transparent: bool,
    last_end: usize,
    begin_anchor: usize,
    end_anchor: usize,
    look_lo: usize,
    look_hi: usize,
    /// per group g: `3g` start, `3g + 1` end, `3g + 2` tentative start
    pub caps: Vec<usize>,
    regs: Vec<usize>,
    stack: Vec<Frame>,
    limit: usize,
    pub reads: u64,
    budget: Option<u64>,
    pub hit_end: bool,
    pub req_end: bool,
    scratch: Vec<u32>,
    /// when the operation gives up (the Oniguruma matcher's time limit,
    /// checked every 1024 reads)
    pub deadline: Option<std::time::Instant>,
}

impl<'a> Vm<'a> {
    pub(crate) fn new(prog: &'a Program, t: &'a [u16], b: Bounds, reads: u64, budget: Option<u64>) -> Vm<'a> {
        let (begin_anchor, end_anchor) = if b.anchoring { (b.from, b.to) } else { (0, t.len()) };
        let (look_lo, look_hi) = if b.transparent { (0, t.len()) } else { (b.from, b.to) };
        Vm {
            prog,
            t,
            from: b.from,
            to: b.to,
            transparent: b.transparent,
            last_end: b.last_end,
            begin_anchor,
            end_anchor,
            look_lo,
            look_hi,
            caps: vec![NONE; 3 * (prog.groups + 1)],
            regs: vec![NONE; prog.regs],
            stack: Vec::new(),
            limit: b.to,
            reads,
            budget,
            hit_end: false,
            req_end: false,
            scratch: Vec::new(),
            deadline: None,
        }
    }

    fn unit(&mut self, i: usize) -> Result<u16, LimitExceeded> {
        self.reads += 1;
        if self.budget.is_some_and(|b| self.reads > b) {
            return Err(LimitExceeded);
        }
        if self.reads & 0x3FF == 0 && self.deadline.is_some_and(|d| std::time::Instant::now() >= d) {
            return Err(LimitExceeded);
        }
        Ok(self.t[i])
    }

    /// Counts the reads of copying `n` units of input (replacement).
    pub(crate) fn count(&mut self, n: usize) -> Result<(), LimitExceeded> {
        self.reads += n as u64;
        if self.budget.is_some_and(|b| self.reads > b) {
            return Err(LimitExceeded);
        }
        Ok(())
    }

    /// The code point at `i` and its width, if it lies before `hi`.
    fn read_in(&mut self, i: usize, hi: usize) -> Result<Option<(u32, usize)>, LimitExceeded> {
        if i >= hi {
            self.hit_end = true;
            return Ok(None);
        }
        let u = self.unit(i)?;
        if is_high(u) && i + 1 < self.t.len() {
            let l = self.unit(i + 1)?;
            if is_low(l) {
                if i + 2 > hi {
                    self.hit_end = true;
                    return Ok(None);
                }
                return Ok(Some((pair(u, l), 2)));
            }
        }
        Ok(Some((u32::from(u), 1)))
    }

    fn read(&mut self, i: usize) -> Result<Option<(u32, usize)>, LimitExceeded> {
        self.read_in(i, self.limit)
    }

    /// The code point that ends at `i` and its start, if it lies after `lo`.
    fn read_back(&mut self, i: usize, lo: usize) -> Result<Option<(u32, usize)>, LimitExceeded> {
        if i <= lo {
            return Ok(None);
        }
        let u = self.unit(i - 1)?;
        if is_low(u) && i >= lo + 2 {
            let h = self.unit(i - 2)?;
            if is_high(h) {
                return Ok(Some((pair(h, u), i - 2)));
            }
        }
        Ok(Some((u32::from(u), i - 1)))
    }

    fn set_cap(&mut self, i: usize, v: usize) {
        let old = self.caps[i];
        if old != v {
            self.stack.push(Frame::Cap { i, old });
            self.caps[i] = v;
        }
    }

    fn set_reg(&mut self, i: usize, v: usize) {
        let old = self.regs[i];
        if old != v {
            self.stack.push(Frame::Reg { i, old });
            self.regs[i] = v;
        }
    }

    fn require_end(&mut self) {
        if !self.req_end {
            self.stack.push(Frame::ReqEnd { old: false });
            self.req_end = true;
        }
    }

    /// Drops the paths above `h`, keeping the undo records.
    fn cut(&mut self, h: usize) {
        let mut w = h;
        for r in h..self.stack.len() {
            if self.stack[r].is_undo() {
                self.stack.swap(w, r);
                w += 1;
            }
        }
        self.stack.truncate(w);
    }

    fn undo(&mut self, f: Frame) {
        match f {
            Frame::Cap { i, old } => self.caps[i] = old,
            Frame::Reg { i, old } => self.regs[i] = old,
            Frame::Limit { old } => self.limit = old,
            Frame::ReqEnd { old } => self.req_end = old,
            _ => {}
        }
    }

    /// One code point matched by a single-character instruction.
    fn one(&mut self, inst: &Inst, pos: usize) -> Result<Option<usize>, LimitExceeded> {
        let Some((c, w)) = self.read(pos)? else { return Ok(None) };
        let ok = match *inst {
            Inst::Char { cp, fold } => same(c, cp, fold),
            Inst::Class { class, fold } => self.prog.classes[class].matches(c, fold, &mut self.scratch),
            Inst::Any { dotall, unix } => dotall || if unix { c != 0x0A } else { !is_terminator(c) },
            _ => false,
        };
        Ok(ok.then_some(w))
    }

    /// The next path to try, undoing what the abandoned path did.
    fn backtrack(&mut self) -> Result<Option<(usize, usize)>, LimitExceeded> {
        while let Some(f) = self.stack.pop() {
            match f {
                Frame::Branch { pc, pos } => return Ok(Some((pc, pos))),
                Frame::NegLook { pc, pos, limit, hit, ahead } => {
                    if ahead && self.hit_end {
                        self.require_end();
                    }
                    self.hit_end |= hit;
                    self.limit = limit;
                    return Ok(Some((pc, pos)));
                }
                Frame::Behind { pc, next, last } => {
                    if next > last {
                        self.stack.push(Frame::Behind { pc, next: next - 1, last });
                    }
                    return Ok(Some((pc, next)));
                }
                Frame::Greedy { pc, floor, base, pos } => {
                    let prev = step_back(self.t, pos, base);
                    if prev > floor {
                        self.stack.push(Frame::Greedy { pc, floor, base, pos: prev });
                    }
                    return Ok(Some((pc, prev)));
                }
                Frame::Lazy { pc, one, count, max, pos } => {
                    let prog = self.prog;
                    if let Some(w) = self.one(&prog.singles[one], pos)? {
                        let count = count + 1;
                        if max.is_none_or(|m| count < m) {
                            self.stack.push(Frame::Lazy { pc, one, count, max, pos: pos + w });
                        }
                        return Ok(Some((pc, pos + w)));
                    }
                }
                undo => self.undo(undo),
            }
        }
        Ok(None)
    }

    /// One match attempt at `start`; `full`: the match must end at the
    /// region's end. On success `caps[0..2]` hold the match.
    pub(crate) fn attempt(&mut self, start: usize, full: bool) -> Result<bool, LimitExceeded> {
        self.stack.clear();
        self.caps.fill(NONE);
        self.limit = self.to;
        self.req_end = false;
        let prog = self.prog;
        let mut pc = 0;
        let mut pos = start;
        macro_rules! fail {
            () => {{
                match self.backtrack()? {
                    Some((p, q)) => {
                        pc = p;
                        pos = q;
                    }
                    None => return Ok(false),
                }
                continue;
            }};
        }
        loop {
            match prog.insts[pc] {
                ref inst @ (Inst::Char { .. } | Inst::Class { .. } | Inst::Any { .. }) => match self.one(inst, pos)? {
                    Some(w) => {
                        pos += w;
                        pc += 1;
                    }
                    None => fail!(),
                },
                Inst::Assert(a) => {
                    if self.assert(a, pos)? {
                        pc += 1;
                    } else {
                        fail!()
                    }
                }
                Inst::Split { first, second } => {
                    self.stack.push(Frame::Branch { pc: second, pos });
                    pc = first;
                }
                Inst::Jmp(target) => pc = target,
                Inst::GroupStart(g) => {
                    self.set_cap(3 * g + 2, pos);
                    pc += 1;
                }
                Inst::GroupEnd(g) => {
                    let start = self.caps[3 * g + 2];
                    self.set_cap(3 * g, start);
                    self.set_cap(3 * g + 1, pos);
                    pc += 1;
                }
                Inst::BackRef { group, fold } => match self.backref(group, fold, pos)? {
                    Some(end) => {
                        pos = end;
                        pc += 1;
                    }
                    None => fail!(),
                },
                Inst::RepInit { reg } => {
                    self.set_reg(reg, 0);
                    self.set_reg(reg + 1, NONE);
                    pc += 1;
                }
                Inst::RepLoop { reg, min, max, greedy, enter, exit } => {
                    let count = self.regs[reg] as u64;
                    if count < u64::from(min) {
                        pc = enter;
                    } else if max.is_some_and(|m| count >= u64::from(m)) {
                        pc = exit;
                    } else if greedy {
                        self.stack.push(Frame::Branch { pc: exit, pos });
                        pc = enter;
                    } else {
                        self.stack.push(Frame::Branch { pc: enter, pos });
                        pc = exit;
                    }
                }
                Inst::RepEnter { reg } => {
                    self.set_reg(reg + 1, pos);
                    pc += 1;
                }
                Inst::RepNext { reg, min, head, exit } => {
                    let count = self.regs[reg] + 1;
                    self.set_reg(reg, count);
                    // an empty iteration, once the minimum is met, is the last
                    pc = if pos == self.regs[reg + 1] && count as u64 >= u64::from(min) { exit } else { head };
                }
                Inst::RepOne { one, min, max, greed } => {
                    let inst = &prog.singles[one];
                    let base = pos;
                    let mut n: u32 = 0;
                    let mut p = pos;
                    let mut floor = if min == 0 { pos } else { NONE };
                    let wanted = if greed == Greed::Lazy { Some(min) } else { max };
                    while wanted.is_none_or(|m| n < m) {
                        match self.one(inst, p)? {
                            Some(w) => {
                                p += w;
                                n += 1;
                                if n == min {
                                    floor = p;
                                }
                            }
                            None => break,
                        }
                    }
                    if n < min {
                        fail!()
                    }
                    match greed {
                        Greed::Greedy if p > floor => {
                            self.stack.push(Frame::Greedy { pc: pc + 1, floor, base, pos: p });
                        }
                        Greed::Lazy if max != Some(min) => {
                            self.stack.push(Frame::Lazy { pc: pc + 1, one, count: n, max, pos: p });
                        }
                        _ => {}
                    }
                    pos = p;
                    pc += 1;
                }
                Inst::AtomicStart { reg } => {
                    let old = self.regs[reg];
                    self.stack.push(Frame::Reg { i: reg, old });
                    self.regs[reg] = self.stack.len();
                    pc += 1;
                }
                Inst::AtomicEnd { reg } => {
                    self.cut(self.regs[reg]);
                    pc += 1;
                }
                Inst::LookStart { reg, behind, negative, min, max, next } => {
                    for i in reg..reg + 3 {
                        let old = self.regs[i];
                        self.stack.push(Frame::Reg { i, old });
                    }
                    let old_limit = self.limit;
                    self.regs[reg + 1] = pos;
                    self.regs[reg + 2] = old_limit;
                    let limit = if self.transparent { self.t.len() } else { self.to };
                    if limit != old_limit {
                        self.stack.push(Frame::Limit { old: old_limit });
                        self.limit = limit;
                    }
                    if negative {
                        self.stack.push(Frame::NegLook { pc: next, pos, limit: old_limit, hit: self.hit_end, ahead: !behind });
                        if !behind {
                            self.hit_end = false;
                        }
                    }
                    self.regs[reg] = self.stack.len();
                    if behind {
                        let floor = if self.transparent { 0 } else { self.from };
                        if pos < floor + min {
                            fail!()
                        }
                        let s0 = pos - min;
                        let last = match max {
                            Some(m) => pos.saturating_sub(m).max(floor),
                            None => floor,
                        };
                        if s0 > last {
                            self.stack.push(Frame::Behind { pc: pc + 1, next: s0 - 1, last });
                        }
                        pos = s0;
                    }
                    pc += 1;
                }
                Inst::LookEnd { reg, behind, negative } => {
                    if behind && pos != self.regs[reg + 1] {
                        fail!()
                    }
                    let h = self.regs[reg];
                    if negative {
                        // the body matched: the lookaround fails
                        while self.stack.len() > h {
                            if let Some(f) = self.stack.pop() {
                                self.undo(f);
                            }
                        }
                        if let Some(Frame::NegLook { hit, limit, .. }) = self.stack.pop() {
                            self.hit_end |= hit;
                            self.limit = limit;
                        }
                        fail!()
                    }
                    self.cut(h);
                    pos = self.regs[reg + 1];
                    self.limit = self.regs[reg + 2];
                    pc += 1;
                }
                Inst::Match => {
                    if full && pos != self.to {
                        fail!()
                    }
                    self.caps[0] = start;
                    self.caps[1] = pos;
                    return Ok(true);
                }
            }
        }
    }

    fn backref(&mut self, group: usize, fold: Fold, pos: usize) -> Result<Option<usize>, LimitExceeded> {
        if group > self.prog.groups {
            return Ok(None);
        }
        let (s, e) = (self.caps[3 * group], self.caps[3 * group + 1]);
        if s == NONE || e == NONE {
            return Ok(None);
        }
        let mut j = pos;
        if fold == Fold::None {
            for k in s..e {
                if j >= self.limit {
                    self.hit_end = true;
                    return Ok(None);
                }
                if self.unit(j)? != self.t[k] {
                    return Ok(None);
                }
                j += 1;
            }
            return Ok(Some(j));
        }
        let mut i = s;
        while i < e {
            let (c1, w1) = if i + 1 < e && is_high(self.t[i]) && is_low(self.t[i + 1]) {
                (pair(self.t[i], self.t[i + 1]), 2)
            } else {
                (u32::from(self.t[i]), 1)
            };
            self.count(w1)?;
            let Some((c2, w2)) = self.read(j)? else { return Ok(None) };
            if !same(c2, c1, fold) {
                return Ok(None);
            }
            i += w1;
            j += w2;
        }
        Ok(Some(j))
    }

    fn assert(&mut self, a: Assert, pos: usize) -> Result<bool, LimitExceeded> {
        Ok(match a {
            Assert::Begin => pos == self.begin_anchor,
            Assert::LastMatch => pos == self.last_end,
            Assert::EndOfInput => {
                if pos == self.end_anchor {
                    self.hit_end = true;
                    true
                } else {
                    false
                }
            }
            Assert::End { unix } => self.at_end(pos, unix)?,
            Assert::LineBegin { unix } => {
                if pos >= self.end_anchor {
                    false
                } else if pos == self.begin_anchor {
                    true
                } else if pos <= self.look_lo {
                    false
                } else {
                    let p = u32::from(self.unit(pos - 1)?);
                    if unix {
                        p == 0x0A
                    } else {
                        is_terminator(p) && !(p == 0x0D && self.unit(pos)? == 0x0A)
                    }
                }
            }
            Assert::LineEnd { unix } => {
                if pos >= self.end_anchor {
                    self.hit_end = true;
                    self.require_end();
                    true
                } else {
                    let c = u32::from(self.unit(pos)?);
                    if unix {
                        c == 0x0A
                    } else {
                        is_terminator(c) && !(c == 0x0A && pos > self.look_lo && self.unit(pos - 1)? == 0x0D)
                    }
                }
            }
            Assert::OnigLineBegin => {
                if pos == self.begin_anchor {
                    true
                } else if pos >= self.end_anchor || pos <= self.look_lo {
                    false
                } else {
                    self.unit(pos - 1)? == 0x0A
                }
            }
            Assert::AsciiWord { negated } => {
                let ascii_word = |c: u32| c == '_' as u32 || char::from_u32(c).is_some_and(|c| c.is_ascii_alphanumeric());
                let before = self.read_back(pos, self.look_lo)?.is_some_and(|(c, _)| ascii_word(c));
                let after = self.read_in(pos, self.look_hi)?.is_some_and(|(c, _)| ascii_word(c));
                let holds = (before != after) != negated;
                if holds && pos >= self.look_hi {
                    self.require_end();
                }
                holds
            }
            Assert::Word { negated, unicode } => {
                let before = match self.read_back(pos, self.look_lo)? {
                    Some((c, s)) => self.is_word(c, s, unicode)?,
                    None => false,
                };
                let after = match self.read_in(pos, self.look_hi)? {
                    Some((c, _)) => self.is_word(c, pos, unicode)?,
                    None => false,
                };
                let holds = (before != after) != negated;
                if holds && pos >= self.look_hi {
                    self.require_end();
                }
                holds
            }
        })
    }

    /// `$` and `\Z`: at the end, or before a line terminator that ends
    /// the input (matching.md §4.3).
    fn at_end(&mut self, pos: usize, unix: bool) -> Result<bool, LimitExceeded> {
        let end = self.end_anchor;
        let holds = if pos == end {
            true
        } else if pos > end {
            false
        } else {
            let c = u32::from(self.unit(pos)?);
            if unix {
                c == 0x0A && pos + 1 == end
            } else if pos + 1 == end && is_terminator(c) {
                !(c == 0x0A && pos > self.look_lo && self.unit(pos - 1)? == 0x0D)
            } else {
                pos + 2 == end && c == 0x0D && self.unit(pos + 1)? == 0x0A
            }
        };
        if holds {
            self.hit_end = true;
            self.require_end();
        }
        Ok(holds)
    }

    /// A word character for `\b` (matching.md §6): without
    /// UNICODE_CHARACTER_CLASS, a non-spacing mark joins the letter or
    /// digit before it.
    fn is_word(&mut self, c: u32, start: usize, unicode: bool) -> Result<bool, LimitExceeded> {
        if unicode {
            return Ok(unicode::is_unicode_word(c));
        }
        if c < 0x80 {
            return Ok(c == '_' as u32 || char::from_u32(c).is_some_and(|c| c.is_ascii_alphanumeric()));
        }
        if unicode::category(c) != gc::MN {
            return Ok(false);
        }
        let mut i = start;
        loop {
            match self.read_back(i, self.look_lo)? {
                None => return Ok(false),
                Some((b, s)) => {
                    if unicode::category(b) == gc::MN {
                        i = s;
                        continue;
                    }
                    return Ok((gc::L | gc::bit(gc::ND)) & gc::bit(unicode::category(b)) != 0);
                }
            }
        }
    }
}
