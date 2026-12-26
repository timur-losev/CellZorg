// SPDX-License-Identifier: AGPL-3.0-only
// Method: clean-room; spec: specs/jdk-regex/matching.md
// No Elastic source code consulted. No JDK source code consulted.

//! The parsed pattern lowered to a program for the backtracking machine
//! of vm.rs. The machine's observable order of trying paths is the one
//! matching.md §1-§2 describes: alternatives left to right, greedy loops
//! longest first, reluctant ones shortest first, and a greedy loop whose
//! body matched empty leaving after that final empty iteration.

use crate::ast::{Assert, ClassExpr, Fold, Greed, Node};

#[derive(Clone, Debug)]
pub(crate) enum Inst {
    Char { cp: u32, fold: Fold },
    Class { class: usize, fold: Fold },
    Any { dotall: bool, unix: bool },
    Assert(Assert),
    /// try `first`, then `second`
    Split { first: usize, second: usize },
    Jmp(usize),
    /// a capturing group's tentative start
    GroupStart(usize),
    /// the group's span committed
    GroupEnd(usize),
    BackRef { group: usize, fold: Fold },
    /// a loop's iteration count (register `reg`) and the start of its
    /// current iteration (`reg + 1`) set up
    RepInit { reg: usize },
    /// the loop head
    RepLoop { reg: usize, min: u32, max: Option<u32>, greedy: bool, enter: usize, exit: usize },
    RepEnter { reg: usize },
    RepNext { reg: usize, min: u32, head: usize, exit: usize },
    /// a quantified single character (`singles[one]`)
    RepOne { one: usize, min: u32, max: Option<u32>, greed: Greed },
    AtomicStart { reg: usize },
    AtomicEnd { reg: usize },
    /// registers: `reg` the backtrack stack height, `reg + 1` the position,
    /// `reg + 2` the read limit before the lookaround
    LookStart { reg: usize, behind: bool, negative: bool, min: usize, max: Option<usize>, next: usize },
    LookEnd { reg: usize, behind: bool, negative: bool },
    Match,
}

pub(crate) struct Program {
    pub insts: Vec<Inst>,
    pub classes: Vec<ClassExpr>,
    /// the single-character instructions that RepOne repeats
    pub singles: Vec<Inst>,
    pub regs: usize,
    pub groups: usize,
}

pub(crate) fn compile(node: &Node, groups: usize) -> Program {
    let mut c = Compiler {
        p: Program { insts: Vec::new(), classes: Vec::new(), singles: Vec::new(), regs: 0, groups },
    };
    c.node(node);
    c.p.insts.push(Inst::Match);
    c.p
}

struct Compiler {
    p: Program,
}

/// The node a quantifier repeats one character of, if it is one
/// (looking through non-capturing groups).
fn single(node: &Node) -> Option<&Node> {
    match node {
        Node::Char { .. } | Node::Class { .. } | Node::Any { .. } => Some(node),
        Node::Group { index: None, body, .. } => single(body),
        _ => None,
    }
}

impl Compiler {
    fn pc(&self) -> usize {
        self.p.insts.len()
    }

    fn emit(&mut self, inst: Inst) -> usize {
        self.p.insts.push(inst);
        self.p.insts.len() - 1
    }

    fn regs(&mut self, n: usize) -> usize {
        let reg = self.p.regs;
        self.p.regs += n;
        reg
    }

    fn one(&mut self, node: &Node) -> Inst {
        match node {
            Node::Char { cp, fold, .. } => Inst::Char { cp: *cp, fold: *fold },
            Node::Class { expr, fold } => {
                self.p.classes.push((**expr).clone());
                Inst::Class { class: self.p.classes.len() - 1, fold: *fold }
            }
            Node::Any { dotall, unix } => Inst::Any { dotall: *dotall, unix: *unix },
            _ => unreachable!("not a single-character node"),
        }
    }

    fn node(&mut self, node: &Node) {
        match node {
            Node::Empty => {}
            Node::Char { .. } | Node::Class { .. } | Node::Any { .. } => {
                let inst = self.one(node);
                self.emit(inst);
            }
            Node::Seq(items) => {
                for item in items {
                    self.node(item);
                }
            }
            Node::Alt(branches) => {
                let mut jumps = Vec::new();
                for (i, branch) in branches.iter().enumerate() {
                    if i + 1 < branches.len() {
                        let split = self.emit(Inst::Split { first: 0, second: 0 });
                        self.node(branch);
                        jumps.push(self.emit(Inst::Jmp(0)));
                        let next = self.pc();
                        self.p.insts[split] = Inst::Split { first: split + 1, second: next };
                    } else {
                        self.node(branch);
                    }
                }
                let end = self.pc();
                for j in jumps {
                    self.p.insts[j] = Inst::Jmp(end);
                }
            }
            Node::Group { index: Some(g), body, .. } => {
                self.emit(Inst::GroupStart(*g));
                self.node(body);
                self.emit(Inst::GroupEnd(*g));
            }
            Node::Group { index: None, body, .. } => self.node(body),
            Node::Atomic { body, .. } => {
                let reg = self.regs(1);
                self.emit(Inst::AtomicStart { reg });
                self.node(body);
                self.emit(Inst::AtomicEnd { reg });
            }
            Node::Look { behind, negative, body, min, max } => {
                let reg = self.regs(3);
                let start = self.emit(Inst::LookStart {
                    reg,
                    behind: *behind,
                    negative: *negative,
                    min: *min,
                    max: *max,
                    next: 0,
                });
                self.node(body);
                self.emit(Inst::LookEnd { reg, behind: *behind, negative: *negative });
                let next = self.pc();
                if let Inst::LookStart { next: n, .. } = &mut self.p.insts[start] {
                    *n = next;
                }
            }
            Node::Assert(a) => {
                self.emit(Inst::Assert(*a));
            }
            Node::BackRef { group, fold, .. } => {
                self.emit(Inst::BackRef { group: *group, fold: *fold });
            }
            Node::Repeat { body, min, max, greed, .. } => {
                if let Some(one) = single(body) {
                    let inst = self.one(one);
                    self.p.singles.push(inst);
                    let one = self.p.singles.len() - 1;
                    self.emit(Inst::RepOne { one, min: *min, max: *max, greed: *greed });
                    return;
                }
                let atomic = (*greed == Greed::Possessive).then(|| {
                    let reg = self.regs(1);
                    self.emit(Inst::AtomicStart { reg });
                    reg
                });
                let reg = self.regs(2);
                self.emit(Inst::RepInit { reg });
                let head = self.emit(Inst::RepLoop {
                    reg,
                    min: *min,
                    max: *max,
                    greedy: *greed != Greed::Lazy,
                    enter: 0,
                    exit: 0,
                });
                let enter = self.emit(Inst::RepEnter { reg });
                self.node(body);
                let next = self.emit(Inst::RepNext { reg, min: *min, head, exit: 0 });
                let exit = self.pc();
                if let Inst::RepLoop { enter: e, exit: x, .. } = &mut self.p.insts[head] {
                    *e = enter;
                    *x = exit;
                }
                if let Inst::RepNext { exit: x, .. } = &mut self.p.insts[next] {
                    *x = exit;
                }
                if let Some(reg) = atomic {
                    self.emit(Inst::AtomicEnd { reg });
                }
            }
        }
    }
}
