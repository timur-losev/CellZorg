// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/java/org/elasticsearch/painless/:
//   phase/DefaultSemanticAnalysisPhase.java (the checks and types of each
//     node: symbols, constants, operators, casts, calls, shortcuts,
//     declarations, control flow and the last statement's implicit
//     return)
//   phase/DefaultUserTreeToIRTreePhase.java (the casts and dynamic nodes
//     the IR gets)
//   symbol/SemanticScope.java (variables and their scopes)
//   phase/PainlessSemanticAnalysisPhase.java (visitFunction: the execute
//     arguments and getters declared as writable variables)
//   node/{ENumeric,EDecimal}.java semantics (constants and their limits)
//   phase/DefaultConstantFoldingOptimizationPhase.java (the unary, binary,
//     concatenation, boolean, comparison and cast nodes over constants
//     made constants; a constant division or remainder by zero fails the
//     compile)
//   phase/DefaultIRTreeToASMBytesPhase.java (the debug positions a store
//     and a cast write, which a runtime error reports)
//   phase/DefaultSemanticAnalysisPhase.java visitLambda and
//     symbol/SemanticScope.java LambdaScope (a lambda's target interface,
//     its parameters and return type, its captured variables read-only)
//
// The semantic analysis: the user tree checked and typed into the IR the
// interpreter runs. Each node keeps the source offset Painless writes as
// its debug line (DefaultIRTreeToASMBytesPhase.writeDebugInfo), which the
// interpreter tracks to locate a runtime error. JVM artifact: bytecode
// generation and invokedynamic call sites, replaced by the IR and the
// interpreter's dynamic dispatch on def values. A lambda is desugared,
// as Painless does, into a synthetic function whose leading values are
// the variables it captures (copied when the lambda is made); JVM
// artifact: LambdaMetafactory's class per lambda, replaced by a value
// that names the function and holds the captures. Function references,
// regexes, arrays, try/catch and throw are refused as not supported yet.

use std::sync::Arc;

use crate::ast::{self, Expr, Op, Stmt, TypeName};
use crate::error::{Cause, CompileError};
use crate::lookup::{self, Sig};
use crate::types::{self, legal_cast, promote_add, promote_conditional, promote_equality, promote_numeric, promote_unary, promote_xor, Prim, Ty};
use crate::value::{self, Value};

/// What a script context declares: its return type, the variables it
/// provides, and the functions it imports (static_import bindings)
#[derive(Clone, Debug, Default)]
pub struct Context {
    pub return_type: Option<Ty>,
    pub globals: Vec<(String, Ty)>,
    pub bindings: Vec<(String, Sig)>,
    /// the classes whose static methods the bindings are (`Class.method`),
    /// by their simple and canonical names
    pub classes: Vec<(String, String)>,
    /// the functions the script runs while it compiles (@compile_time_only)
    pub compile_time: Vec<crate::extractor::CompileTimeBinding>,
}

/// A constant of the IR
#[derive(Clone, Debug, PartialEq)]
pub enum Const {
    Null,
    Bool(bool),
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Char(u16),
    Str(Arc<str>),
    /// a constant object of its class (an enum's constant, a Locale)
    Obj(&'static str, &'static str),
    /// a regex literal's Pattern (compiled with the script)
    Pattern(crate::regex::Compiled),
    /// what a @compile_time_only grok or dissect call returned
    Extractor(crate::extractor::Extractor),
    /// a java.math constant (BigInteger.ZERO, ONE and TEN)
    BigInteger(Arc<cr_java_math::BigInteger>),
}

impl Const {
    pub fn value(&self) -> Value {
        match self {
            Const::Null => Value::Null,
            Const::Bool(b) => Value::Bool(*b),
            Const::Byte(v) => Value::Byte(*v),
            Const::Short(v) => Value::Short(*v),
            Const::Int(v) => Value::Int(*v),
            Const::Long(v) => Value::Long(*v),
            Const::Float(v) => Value::Float(*v),
            Const::Double(v) => Value::Double(*v),
            Const::Char(v) => Value::Char(*v),
            Const::Str(s) => Value::Str(s.clone()),
            Const::Obj(class, name) => Value::Obj(crate::time::Obj::Const(class, name)),
            Const::Pattern(p) => Value::Obj(crate::time::Obj::Pattern(p.0.clone())),
            Const::Extractor(e) => Value::Obj(crate::time::Obj::Extractor(e.clone())),
            Const::BigInteger(v) => crate::math::value((**v).clone()),
        }
    }
}

/// How a comparison compares
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CompKind {
    /// numbers of the promoted primitive
    Prim(Prim),
    Bool,
    /// Object.equals on references (== and !=), ordering on def
    Object,
    /// === and !==
    Reference,
    Def,
}

/// Where an assignment stores
#[derive(Clone, Debug)]
pub enum Target {
    Local(usize),
    /// a script variable (an execute argument or a getter's value, which
    /// Painless declares as writable locals of the execute method)
    Global(usize),
    /// a def receiver's field (setter, map put, list set)
    DotDef(Box<E>, String),
    /// a map or list receiver's brace store, or a def one's
    Brace(Box<E>, Box<E>),
}

#[derive(Clone, Debug)]
pub enum E {
    Const(Const),
    Local(usize),
    Global(usize),
    Cast { at: usize, expr: Box<E>, to: Ty, explicit: bool },
    /// arithmetic/bitwise on a promoted primitive (None: def)
    Binary { at: usize, op: Op, left: Box<E>, right: Box<E>, promoted: Option<Prim> },
    Concat { at: usize, left: Box<E>, right: Box<E> },
    Comp { at: usize, op: Op, left: Box<E>, right: Box<E>, kind: CompKind },
    And { at: usize, left: Box<E>, right: Box<E> },
    Or { at: usize, left: Box<E>, right: Box<E> },
    Not { at: usize, expr: Box<E> },
    Neg { at: usize, expr: Box<E>, promoted: Option<Prim> },
    BwNot { at: usize, expr: Box<E>, promoted: Option<Prim> },
    Plus { at: usize, expr: Box<E>, promoted: Option<Prim> },
    Conditional { at: usize, cond: Box<E>, then: Box<E>, otherwise: Box<E> },
    Elvis { at: usize, left: Box<E>, right: Box<E> },
    ListInit { at: usize, values: Vec<E> },
    /// a one-dimensional array of a primitive: its length (an int), or
    /// its values (each of the component type)
    NewArray { at: usize, component: Prim, len: Box<E> },
    ArrayInit { at: usize, component: Prim, values: Vec<E> },
    /// a one-dimensional array of a class: its length, or its values
    NewRefArray { at: usize, class: std::sync::Arc<str>, len: Box<E> },
    RefArrayInit { at: usize, class: std::sync::Arc<str>, values: Vec<E> },
    MapInit { at: usize, keys: Vec<E>, values: Vec<E> },
    NewObj { at: usize, class: String, args: Vec<E> },
    Static { at: usize, class: String, name: String, args: Vec<E> },
    /// a method on a receiver (dispatched on the value's class)
    /// a method call; `on_def`: the receiver's static type is def (a
    /// null receiver fails DefBootstrap's null guard)
    Virtual { at: usize, recv: Box<E>, name: String, args: Vec<E>, null_safe: bool, on_def: bool },
    Binding { at: usize, index: usize, args: Vec<E> },
    Function { at: usize, index: usize, args: Vec<E> },
    /// a def receiver's field: getter, map get or list index
    DotDef { at: usize, recv: Box<E>, name: String, null_safe: bool },
    /// a map or list (or def) receiver's [index]
    Brace { at: usize, recv: Box<E>, index: Box<E> },
    /// a lambda: the synthetic function, the loads of the variables it
    /// captures (in the frame that makes it), its interface (None: a def
    /// lambda, typed where the call it is given resolves)
    Lambda { at: usize, id: usize, function: usize, captures: Vec<E>, arity: usize, interface: Option<String> },
    /// a method of a typed receiver given a lambda: `class` is the
    /// receiver's static class, whose method a null receiver fails in
    Functional { at: usize, recv: Box<E>, name: String, args: Vec<E>, null_safe: bool, class: String },
    /// a variable a lambda captured, by its position among the captures
    Capture(usize),
    Instanceof { at: usize, expr: Box<E>, class: Ty },
    /// `text =~ pattern` (find) and `text ==~ pattern`: the text a
    /// String, the pattern a Pattern
    RegexOp { at: usize, find: bool, text: Box<E>, pattern: Box<E> },
    /// an assignment; `op` a compound operator (with its promotion and
    /// whether it concatenates), `read` whether its value is used, `post`
    /// whether that value is the one before (x++)
    /// `store_at`: where the store of a field or brace target reports a
    /// failure (its node's debug position, written after the value's),
    /// None where the value's position stands
    Assign { at: usize, target: Target, value: Box<E>, op: Option<(Op, Option<Prim>, bool)>, store: Ty, read: bool, post: bool, store_at: Option<usize> },
}

#[derive(Clone, Debug)]
pub enum S {
    Expr { at: usize, expr: E },
    Decl { at: usize, slot: usize, value: Option<E>, ty: Ty },
    If { at: usize, cond: E, then: Vec<S>, otherwise: Option<Vec<S>> },
    While { at: usize, cond: E, body: Vec<S> },
    Do { at: usize, body: Vec<S>, cond: E },
    For { at: usize, init: Option<Box<S>>, cond: Option<E>, after: Option<E>, body: Vec<S> },
    /// for each over an Iterable (def: a list or a map's keys)
    Each { at: usize, slot: usize, ty: Ty, iterable: E, body: Vec<S> },
    Return { at: usize, value: Option<E> },
    /// a try block and its catches: each its exception class, the slot
    /// of its variable and its block
    Try { at: usize, body: Vec<S>, catches: Vec<(String, usize, Vec<S>)> },
    /// throw: an Exception
    Throw { at: usize, value: E },
    Break,
    Continue,
}

pub struct FnIr {
    pub name: String,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub locals: usize,
    pub body: Vec<S>,
}

pub struct Program {
    pub functions: Vec<FnIr>,
    pub main: FnIr,
    /// statement offsets (the runtime snippet's boundaries), ascending
    pub statements: Vec<usize>,
    /// the context globals the script reads
    pub reads_global: Vec<bool>,
    /// ScriptFactory.isResultDeterministic: no @nondeterministic method
    /// is called
    pub deterministic: bool,
}

type R<T> = Result<T, CompileError>;

struct Var {
    name: String,
    ty: Ty,
    slot: usize,
    read_only: bool,
}

/// How a statement leaves (SemanticScope's conditions): MethodEscape (it
/// always returns), LoopEscape (it always leaves the loop it is in),
/// AllEscape (no statement after it runs), AnyContinue, AnyBreak.
#[derive(Clone, Copy, Debug, Default)]
struct Flow {
    method: bool,
    loop_escape: bool,
    all: bool,
    any_continue: bool,
    any_break: bool,
}

impl Flow {
    /// a return, or the last expression returned
    fn returns() -> Flow {
        Flow { method: true, loop_escape: true, all: true, ..Flow::default() }
    }

    /// a loop: one with a true literal condition and no break never
    /// completes, so it escapes the method
    fn continuous(continuous: bool, body: &Flow) -> Flow {
        let escapes = continuous && !body.any_break;
        Flow { method: escapes, all: escapes, ..Flow::default() }
    }
}

/// The scope state of a function body: an enclosing one is saved while a
/// lambda's body is analyzed
struct Frame {
    vars: Vec<Var>,
    marks: Vec<usize>,
    next_slot: usize,
    max_slot: usize,
    ret: Ty,
    loop_depth: usize,
    /// a lambda's captured variables: name, type, load in the enclosing
    /// frame
    captures: Vec<(String, Ty, E)>,
}

impl Default for Frame {
    fn default() -> Self {
        Frame {
            vars: Vec::new(),
            marks: Vec::new(),
            next_slot: 0,
            max_slot: 0,
            ret: Ty::Void,
            loop_depth: 0,
            captures: Vec::new(),
        }
    }
}

struct Cx<'c> {
    ctx: &'c Context,
    functions: Vec<(String, Vec<Ty>, Ty)>,
    /// the frames enclosing the lambda being analyzed, innermost last
    outer: Vec<Frame>,
    /// the current lambda's captures (empty outside a lambda)
    captures: Vec<(String, Ty, E)>,
    /// the lambdas' synthetic functions, after the script's functions
    lambdas: Vec<FnIr>,
    /// the number of the script's own functions
    user_functions: usize,
    vars: Vec<Var>,
    marks: Vec<usize>,
    next_slot: usize,
    max_slot: usize,
    ret: Ty,
    statements: Vec<usize>,
    reads_global: Vec<bool>,
    loop_depth: usize,
    /// no @nondeterministic method is called
    deterministic: bool,
}

fn no_host(_: &str) -> Vec<String> {
    Vec::new()
}

fn cce(at: usize, message: String) -> CompileError {
    CompileError::at(at, "class_cast_exception", message)
}

pub fn compile(source: &ast::Source, ctx: &Context) -> R<Program> {
    let mut cx = Cx {
        ctx,
        functions: Vec::new(),
        outer: Vec::new(),
        captures: Vec::new(),
        lambdas: Vec::new(),
        user_functions: source.functions.len(),
        vars: Vec::new(),
        marks: Vec::new(),
        next_slot: 0,
        max_slot: 0,
        ret: Ty::Void,
        statements: Vec::new(),
        reads_global: vec![false; ctx.globals.len()],
        loop_depth: 0,
        deterministic: true,
    };
    // SClass: the function headers first, so calls may come before
    for f in &source.functions {
        let ret = cx.resolve_type(&f.ret)?;
        let params = f.params.iter().map(|(t, _)| cx.resolve_type(t)).collect::<R<Vec<_>>>()?;
        cx.functions.push((f.name.clone(), params, ret));
    }
    let mut functions = Vec::new();
    for (i, f) in source.functions.iter().enumerate() {
        let (_, params, ret) = cx.functions[i].clone();
        cx.begin_function(ret.clone());
        for ((_, name), ty) in f.params.iter().zip(params.iter()) {
            cx.define(f.at, name, ty.clone(), false)?;
        }
        if f.body.statements.is_empty() {
            return Err(CompileError::iae(
                f.at,
                format!("invalid function definition: found no statements for function [{}] with [{}] parameters", f.name, params.len()),
            ));
        }
        let (body, flow) = cx.block(f.body.at, &f.body.statements, true, false)?;
        if !flow.method && ret != Ty::Void {
            return Err(CompileError::iae(
                f.at,
                format!(
                    "invalid function definition: not all paths provide a return value for function [{}] with [{}] parameters",
                    f.name,
                    params.len()
                ),
            ));
        }
        functions.push(FnIr { name: f.name.clone(), params, ret, locals: cx.max_slot, body });
    }
    // execute: the loose statements, the context's return type
    let ret = ctx.return_type.clone().unwrap_or(Ty::Def);
    cx.begin_function(ret.clone());
    if source.statements.is_empty() {
        return Err(CompileError::iae(source.at, "invalid function definition: found no statements for function [execute] with [0] parameters"));
    }
    let (body, _) = cx.block(source.at, &source.statements, true, false)?;
    let main = FnIr { name: "execute".into(), params: vec![], ret, locals: cx.max_slot, body };
    let mut functions = functions;
    functions.append(&mut cx.lambdas);
    let mut statements = cx.statements;
    statements.sort_unstable();
    statements.dedup();
    Ok(Program { functions, main, statements, reads_global: cx.reads_global, deterministic: cx.deterministic })
}

impl Cx<'_> {
    fn begin_function(&mut self, ret: Ty) {
        self.vars.clear();
        self.marks.clear();
        self.next_slot = 0;
        self.max_slot = 0;
        self.ret = ret;
    }

    fn push_scope(&mut self) {
        self.marks.push(self.vars.len());
    }

    fn pop_scope(&mut self) {
        let mark = self.marks.pop().unwrap_or(0);
        self.vars.truncate(mark);
        self.next_slot = self.vars.last().map_or(0, |v| v.slot + 1);
    }

    /// SemanticScope.defineVariable
    fn define(&mut self, at: usize, name: &str, ty: Ty, read_only: bool) -> R<usize> {
        if self.is_var(name) {
            return Err(CompileError::iae(at, format!("variable [{name}] is already defined")));
        }
        let slot = self.next_slot;
        self.next_slot += 1;
        self.max_slot = self.max_slot.max(self.next_slot);
        self.vars.push(Var { name: name.to_string(), ty, slot, read_only });
        Ok(slot)
    }

    /// A declared type: def, a primitive, or a class this implementation
    /// knows
    fn resolve_type(&self, t: &TypeName) -> R<Ty> {
        if t.dims > 0 {
            // a one-dimensional array of a primitive (Value::PrimArray);
            // the others are not served yet
            if let (1, Some(p)) = (t.dims, Prim::from_name(&t.name)) {
                return Ok(Ty::Class(format!("{}[]", p.name())));
            }
            // a one-dimensional array of a class (Value::RefArray)
            if let (1, Some(Ty::Class(class))) = (t.dims, self.type_by_name(&t.name)) {
                return Ok(Ty::Class(format!("{class}[]")));
            }
            if matches!(self.type_by_name(&t.name), Some(Ty::Def | Ty::Prim(_) | Ty::Class(_))) {
                return Err(CompileError::unsupported(t.at, "an array type"));
            }
            return Err(CompileError::iae(t.at, format!("cannot resolve type [{}]", t.canonical())));
        }
        self.type_by_name(&t.name).ok_or_else(|| CompileError::iae(t.at, format!("cannot resolve type [{}]", t.canonical())))
    }

    fn type_by_name(&self, name: &str) -> Option<Ty> {
        match name {
            "def" => Some(Ty::Def),
            "void" => Some(Ty::Void),
            _ => Prim::from_name(name).map(Ty::Prim).or_else(|| lookup::resolve_class(name).map(Ty::class)),
        }
    }

    /// decorateWithCast: the value cast to the target where it differs
    fn cast(&self, at: usize, e: E, from: &Ty, to: &Ty, explicit: bool, internal: bool) -> R<E> {
        if from == to || *to == Ty::Void {
            return Ok(e);
        }
        if let E::Const(Const::Null) = e {
            if let Ty::Prim(p) = to {
                return Err(CompileError::iae(at, format!("Cannot cast null to a primitive type [{}].", p.name())));
            }
            return Ok(e);
        }
        legal_cast(from, to, explicit, internal, &no_host).map_err(|m| cce(at, m))?;
        // a cast to def or to a supertype changes no value, but its node
        // still writes its debug line (a later error's offset)
        fold(E::Cast { at, expr: Box::new(e), to: to.clone(), explicit })
    }

    /// visitBlock: a block of statements in its own scope and how it
    /// escapes. The last statement of the script or a function returns its
    /// value when it is an expression (LastSource); the last statement of
    /// a loop body (LastLoop, kept through the blocks of an if) may not be
    /// a continue; a statement after one that always escapes is
    /// unreachable, an error at the block.
    fn block(&mut self, at: usize, statements: &[Stmt], last_source: bool, last_loop: bool) -> R<(Vec<S>, Flow)> {
        if statements.is_empty() {
            return Err(CompileError::iae(at, "invalid block: found no statements"));
        }
        self.push_scope();
        let mut out = Vec::with_capacity(statements.len());
        let mut flow = Flow::default();
        for (i, s) in statements.iter().enumerate() {
            let last = i + 1 == statements.len();
            let (ir, f) = self.statement(s, last_source && last, last_loop && last)?;
            out.push(ir);
            if last {
                flow.method = f.method;
                flow.loop_escape = f.loop_escape;
                flow.all = f.all;
            } else if f.all {
                return Err(CompileError::iae(at, "invalid block: unreachable statement"));
            }
            flow.any_continue |= f.any_continue;
            flow.any_break |= f.any_break;
        }
        self.pop_scope();
        Ok((out, flow))
    }

    /// visitCatch: the variable of an Exception class, and its block (an
    /// empty one escapes nowhere)
    fn catch(&mut self, trap: &ast::Trap, last: bool, last_loop: bool) -> R<(String, usize, Vec<S>, Flow)> {
        let at = trap.at;
        if lookup::resolve_class(&trap.name).is_some() || Prim::from_name(&trap.name).is_some() || trap.name == "def" {
            return Err(CompileError::iae(at, format!("invalid catch declaration: type [{}] cannot be a name", trap.name)));
        }
        let ty = match trap.ty.dims {
            0 => self.type_by_name(&trap.ty.name),
            _ => None,
        };
        let Some(ty) = ty else {
            return Err(CompileError::iae(at, format!("invalid catch declaration: cannot resolve type [{}]", trap.ty.canonical())));
        };
        let slot = self.define(at, &trap.name, ty.clone(), false)?;
        let class = match &ty {
            Ty::Class(c) if types::supertypes(c).contains(&crate::exceptions::EXCEPTION) => c.clone(),
            other => {
                return Err(cce(at, format!("cannot cast from [{}] to [{}]", other.canonical(), crate::exceptions::EXCEPTION)));
            }
        };
        if trap.block.statements.is_empty() {
            return Ok((class, slot, Vec::new(), Flow::default()));
        }
        let (body, flow) = self.sub_block(&trap.block, last, last_loop)?;
        Ok((class, slot, body, flow))
    }

    fn sub_block(&mut self, b: &ast::Block, last_source: bool, last_loop: bool) -> R<(Vec<S>, Flow)> {
        self.block(b.at, &b.statements, last_source, last_loop)
    }

    fn condition(&mut self, e: &Expr) -> R<E> {
        let (ir, ty) = self.expr(e, true)?;
        self.cast(e.at(), ir, &ty, &Ty::Prim(Prim::Boolean), false, false)
    }

    /// a loop's body (BeginLoop, InLoop) and how it escapes; a loop whose
    /// body always leaves the loop without a continue is extraneous
    fn loop_body(&mut self, at: usize, b: Option<&ast::Block>, what: &str) -> R<(Vec<S>, Flow)> {
        let Some(b) = b else { return Ok((Vec::new(), Flow::default())) };
        self.loop_depth += 1;
        let (body, flow) = self.sub_block(b, false, true)?;
        self.loop_depth -= 1;
        if flow.loop_escape && !flow.any_continue {
            return Err(CompileError::iae(at, format!("extraneous {what}")));
        }
        Ok((body, flow))
    }

    fn statement(&mut self, s: &Stmt, last: bool, last_loop: bool) -> R<(S, Flow)> {
        self.statements.push(s.at());
        Ok(match s {
            Stmt::Expr { at, expr } => {
                let returns = last && self.ret != Ty::Void;
                let (ir, ty) = self.expr(expr, returns)?;
                if returns && ty != Ty::Void {
                    let ret = self.ret.clone();
                    // the null constant here has no target type: its Object
                    // value is cast (decorateWithCast), not refused as a null
                    // for a primitive
                    let value = if matches!((&ir, &ret), (E::Const(Const::Null), Ty::Prim(_))) {
                        legal_cast(&ty, &ret, false, true, &no_host).map_err(|m| cce(expr.at(), m))?;
                        ir
                    } else {
                        self.cast(expr.at(), ir, &ty, &ret, false, true)?
                    };
                    (S::Return { at: *at, value: Some(value) }, Flow::returns())
                } else {
                    (S::Expr { at: *at, expr: ir }, Flow::default())
                }
            }
            Stmt::Decl { ty, vars, .. } => {
                // (a type this node does not serve yet is refused as such)
                let t = self.resolve_type(ty).map_err(|e| match e.cause.kind.as_str() {
                    "unsupported_operation_exception" => e,
                    _ => CompileError::iae(e.offset, format!("invalid declaration: cannot resolve type [{}]", ty.canonical())),
                })?;
                if t == Ty::Void {
                    return Err(CompileError::iae(ty.at, "invalid declaration: type [void] cannot be a variable"));
                }
                let mut decls = Vec::new();
                for v in vars {
                    self.statements.push(v.at);
                    let value = match &v.value {
                        Some(e) => {
                            let (ir, vt) = self.expr_for(e, &t)?;
                            Some(self.cast(e.at(), ir, &vt, &t, false, false)?)
                        }
                        None => None,
                    };
                    let slot = self.define(v.at, &v.name, t.clone(), false)?;
                    decls.push(S::Decl { at: v.at, slot, value, ty: t.clone() });
                }
                // SDeclBlock: one declaration per variable
                if decls.len() == 1 {
                    (decls.pop().expect("one"), Flow::default())
                } else {
                    let at = s.at();
                    (S::If { at, cond: E::Const(Const::Bool(true)), then: decls, otherwise: None }, Flow::default())
                }
            }
            Stmt::Return { at, value } => {
                let value = match value {
                    None => {
                        if self.ret != Ty::Void {
                            return Err(cce(*at, format!("cannot cast from [{}] to [void]", self.ret.canonical())));
                        }
                        None
                    }
                    Some(e) => {
                        let ret = self.ret.clone();
                        let (ir, ty) = self.expr_for(e, &ret)?;
                        // decorateWithCast to the return type: nothing but
                        // void casts to void (def neither)
                        if self.ret == Ty::Void && ty != Ty::Void {
                            return Err(cce(e.at(), format!("Cannot cast from [{}] to [void].", ty.canonical())));
                        }
                        let ret = self.ret.clone();
                        Some(self.cast(e.at(), ir, &ty, &ret, false, true)?)
                    }
                };
                (S::Return { at: *at, value }, Flow::returns())
            }
            Stmt::If { at, cond, then, otherwise } => {
                let c = self.condition(cond)?;
                // a literal condition (EBooleanConstant) makes the if
                // extraneous
                // (an empty block is none: Walker.visitBlock)
                if matches!(cond, Expr::Bool { .. }) || then.statements.is_empty() {
                    return Err(CompileError::iae(*at, "extraneous if block"));
                }
                let (t, tf) = self.sub_block(then, last, last_loop)?;
                match otherwise {
                    Some(b) => {
                        if b.statements.is_empty() {
                            return Err(CompileError::iae(*at, "extraneous else block."));
                        }
                        let (o, of) = self.sub_block(b, last, last_loop)?;
                        let flow = Flow {
                            method: tf.method && of.method,
                            loop_escape: tf.loop_escape && of.loop_escape,
                            all: tf.all && of.all,
                            any_continue: tf.any_continue || of.any_continue,
                            any_break: tf.any_break || of.any_break,
                        };
                        (S::If { at: *at, cond: c, then: t, otherwise: Some(o) }, flow)
                    }
                    None => {
                        let flow = Flow { any_continue: tf.any_continue, any_break: tf.any_break, ..Flow::default() };
                        (S::If { at: *at, cond: c, then: t, otherwise: None }, flow)
                    }
                }
            }
            Stmt::While { at, cond, body } => {
                let c = self.condition(cond)?;
                let body = body.as_ref().filter(|b| !b.statements.is_empty());
                let continuous = matches!(cond, Expr::Bool { value: true, .. });
                if let Expr::Bool { value, .. } = cond {
                    if !value {
                        return Err(CompileError::iae(*at, "extraneous while loop"));
                    }
                    if body.is_none() {
                        return Err(CompileError::iae(*at, "no paths escape from while loop"));
                    }
                }
                let continuous = continuous && body.is_some();
                let (body, flow) = self.loop_body(*at, body, "while loop")?;
                (S::While { at: *at, cond: c, body }, Flow::continuous(continuous, &flow))
            }
            Stmt::Do { at, body, cond } => {
                if body.statements.is_empty() {
                    return Err(CompileError::iae(*at, "extraneous do-while loop"));
                }
                let (body, flow) = self.loop_body(*at, Some(body), "do-while loop")?;
                let c = self.condition(cond)?;
                if matches!(cond, Expr::Bool { value: false, .. }) {
                    return Err(CompileError::iae(*at, "extraneous do-while loop"));
                }
                let continuous = matches!(cond, Expr::Bool { value: true, .. });
                (S::Do { at: *at, body, cond: c }, Flow::continuous(continuous, &flow))
            }
            Stmt::For { at, init, cond, after, body } => {
                self.push_scope();
                let init = match init {
                    Some(i) => Some(Box::new(self.statement(i, false, false)?.0)),
                    None => None,
                };
                let ir = cond.as_ref().map(|c| self.condition(c)).transpose()?;
                let body = body.as_ref().filter(|b| !b.statements.is_empty());
                let continuous = matches!(cond, None | Some(Expr::Bool { value: true, .. }));
                if let Some(Expr::Bool { value, .. }) = cond {
                    if !value {
                        return Err(CompileError::iae(*at, "extraneous for loop"));
                    }
                    if body.is_none() {
                        return Err(CompileError::iae(*at, "no paths escape from for loop"));
                    }
                }
                let cond = ir;
                let after = after.as_ref().map(|a| self.expr(a, false).map(|(e, _)| e)).transpose()?;
                // the escape conditions come from a body (SFor's block)
                let continuous = continuous && body.is_some();
                let (body, flow) = self.loop_body(*at, body, "for loop")?;
                self.pop_scope();
                (S::For { at: *at, init, cond, after, body }, Flow::continuous(continuous, &flow))
            }
            Stmt::Each { at, ty, name, iterable, body } => {
                let t = self.resolve_type(ty)?;
                self.each(*at, t, name, iterable, body)?
            }
            Stmt::InEach { at, name, iterable, body } => self.each(*at, Ty::Def, name, iterable, body)?,
            Stmt::Break { at } | Stmt::Continue { at } => {
                let brk = matches!(s, Stmt::Break { .. });
                if self.loop_depth == 0 {
                    let what = if brk { "break" } else { "continue" };
                    return Err(CompileError::iae(*at, format!("invalid {what} statement: not inside loop")));
                }
                if brk {
                    (S::Break, Flow { all: true, loop_escape: true, any_break: true, ..Flow::default() })
                } else {
                    if last_loop {
                        return Err(CompileError::iae(*at, "extraneous continue statement"));
                    }
                    (S::Continue, Flow { all: true, any_continue: true, ..Flow::default() })
                }
            }
            // visitTry and visitCatch: each block in a scope of its own;
            // the try escapes where its block and every catch do
            Stmt::Try { at, block, traps } => {
                if block.statements.is_empty() {
                    return Err(CompileError::iae(*at, "extraneous try statement"));
                }
                self.push_scope();
                let (body, mut flow) = self.sub_block(block, last, last_loop)?;
                self.pop_scope();
                let mut catches = Vec::with_capacity(traps.len());
                for trap in traps {
                    self.push_scope();
                    let caught = self.catch(trap, last, last_loop);
                    self.pop_scope();
                    let (class, slot, body, f) = caught?;
                    flow.method &= f.method;
                    flow.loop_escape &= f.loop_escape;
                    flow.all &= f.all;
                    flow.any_continue |= f.any_continue;
                    flow.any_break |= f.any_break;
                    catches.push((class, slot, body));
                }
                (S::Try { at: *at, body, catches }, flow)
            }
            // visitThrow: the value cast to Exception; the statement
            // escapes everything
            Stmt::Throw { at, value } => {
                let target = Ty::class(crate::exceptions::EXCEPTION);
                let (e, t) = self.expr_for(value, &target)?;
                let e = self.cast(value.at(), e, &t, &target, false, false)?;
                (S::Throw { at: *at, value: e }, Flow::returns())
            }
        })
    }

    fn each(&mut self, at: usize, t: Ty, name: &str, iterable: &Expr, body: &ast::Block) -> R<(S, Flow)> {
        let (it, it_ty) = self.expr(iterable, true)?;
        self.push_scope();
        let slot = self.define(at, name, t.clone(), true)?;
        if body.statements.is_empty() {
            return Err(CompileError::iae(at, "extraneous foreach loop"));
        }
        let (body, flow) = self.loop_body(at, Some(body), "foreach loop")?;
        self.pop_scope();
        match &it_ty {
            Ty::Def => {}
            Ty::Class(c) if types::assignable(types::ITERABLE, c, &no_host) => {}
            Ty::Class(c) if types::array_element(c).is_some() => {}
            other => {
                return Err(CompileError::iae(at, format!("invalid foreach loop: cannot iterate over type [{}].", other.canonical())));
            }
        }
        let flow = Flow { any_continue: flow.any_continue, any_break: flow.any_break, ..Flow::default() };
        Ok((S::Each { at, slot, ty: t, iterable: it, body }, flow))
    }

    /// "not a statement" when an expression's value is unused
    fn not_a_statement(at: usize, what: String) -> CompileError {
        CompileError::iae(at, format!("not a statement: {what}"))
    }

    /// The value of an expression given the type it is converted to (the
    /// TargetType decoration): an int literal, negated or not, takes a
    /// byte, char or short target's type when its value fits
    /// (visitNumeric); any other expression is `expr`'s.
    fn expr_for(&mut self, e: &Expr, target: &Ty) -> R<(E, Ty)> {
        // a lambda's target type is where its value goes
        if let Expr::Lambda { at, params, body } = e {
            return self.lambda(*at, params, body, Some(target));
        }
        if let Ty::Prim(p @ (Prim::Byte | Prim::Char | Prim::Short)) = target {
            let literal = match e {
                Expr::Numeric { text, radix, .. } => Some((text.clone(), *radix)),
                Expr::Unary { op: Op::Sub, expr, .. } => match &**expr {
                    Expr::Numeric { text, radix, .. } => Some((format!("-{text}"), *radix)),
                    _ => None,
                },
                _ => None,
            };
            // an int constant: no suffix (a hex literal's digits may end
            // in a letter)
            let int = literal.filter(|(text, radix)| match text.chars().last() {
                Some(c) if *radix == 16 => !matches!(c, 'l' | 'L'),
                Some(c) => !c.is_ascii_alphabetic(),
                None => false,
            });
            if let Some(v) = int.and_then(|(text, radix)| parse_radix(&text, radix)).filter(|v| i32::try_from(*v).is_ok()) {
                let narrowed = match p {
                    Prim::Byte => i8::try_from(v).ok().map(Const::Byte),
                    Prim::Char => u16::try_from(v).ok().map(Const::Char),
                    _ => i16::try_from(v).ok().map(Const::Short),
                };
                if let Some(c) = narrowed {
                    return Ok((E::Const(c), Ty::Prim(*p)));
                }
            }
        }
        self.expr(e, true)
    }

    /// The expression's IR and its type; `read`: whether its value is used
    fn expr(&mut self, e: &Expr, read: bool) -> R<(E, Ty)> {
        let at = e.at();
        match e {
            Expr::Numeric { text, radix, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, format!("numeric constant [{text}] not used")));
                }
                Ok(numeric(at, text, *radix)?)
            }
            Expr::Decimal { text, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, format!("decimal constant [{text}] not used")));
                }
                Ok(decimal(at, text)?)
            }
            Expr::Str { value, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, format!("string constant [{value}] not used")));
                }
                Ok((E::Const(Const::Str(Arc::from(value.as_str()))), Ty::class(types::STRING)))
            }
            Expr::Bool { value, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, format!("boolean constant [{value}] not used")));
                }
                Ok((E::Const(Const::Bool(*value)), Ty::Prim(Prim::Boolean)))
            }
            Expr::Null { .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, "null constant not used".into()));
                }
                Ok((E::Const(Const::Null), Ty::class(types::OBJECT)))
            }
            Expr::Symbol { name, .. } => {
                // visitSymbol: a type, then a variable (an unknown symbol
                // fails as it resolves)
                if !read {
                    if let Some(t @ Ty::Class(_)) = self.type_by_name(name) {
                        return Err(Self::not_a_statement(at, format!("static type [{}] not used", t.canonical())));
                    }
                    if self.is_var(name) {
                        return Err(Self::not_a_statement(at, format!("variable [{name}] not used")));
                    }
                }
                self.symbol(at, name)
            }
            Expr::Unary { op, expr, .. } => self.unary(at, *op, expr, read),
            Expr::Binary { op, left, right, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, format!("result not used from {} operation [{}]", op.name(), op.symbol())));
                }
                self.binary(at, *op, left, right)
            }
            Expr::Comp { op, left, right, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, format!("result not used from {} operation [{}]", op.name(), op.symbol())));
                }
                self.comp(at, *op, left, right)
            }
            Expr::BoolComp { op, left, right, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, format!("result not used from {} operation [{}]", op.name(), op.symbol())));
                }
                let l = self.condition(left)?;
                let r = self.condition(right)?;
                let (l, r) = (Box::new(l), Box::new(r));
                Ok((fold(if *op == Op::And { E::And { at, left: l, right: r } } else { E::Or { at, left: l, right: r } })?, Ty::Prim(Prim::Boolean)))
            }
            Expr::Conditional { cond, then, otherwise, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, "result not used from conditional operation [?:]".into()));
                }
                let c = self.condition(cond)?;
                let (t, tt) = self.expr(then, true)?;
                let (o, ot) = self.expr(otherwise, true)?;
                let Some(ty) = promote_conditional(&tt, &ot) else {
                    return Err(cce(
                        at,
                        format!("cannot apply the conditional operator [?:] to the types [{}] and [{}]", tt.canonical(), ot.canonical()),
                    ));
                };
                let t = self.cast(then.at(), t, &tt, &ty, false, false)?;
                let o = self.cast(otherwise.at(), o, &ot, &ty, false, false)?;
                Ok((E::Conditional { at, cond: Box::new(c), then: Box::new(t), otherwise: Box::new(o) }, ty))
            }
            Expr::Elvis { left, right, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, "result not used from elvis operation [?:]".into()));
                }
                let (l, lt) = self.expr(left, true)?;
                if lt.is_prim() {
                    return Err(CompileError::iae(at, "Elvis operator cannot be used on primitives"));
                }
                let (r, rt) = self.expr(right, true)?;
                let ty = promote_conditional(&lt, &rt).unwrap_or(Ty::class(types::OBJECT));
                let l = self.cast(left.at(), l, &lt, &ty, false, false)?;
                let r = self.cast(right.at(), r, &rt, &ty, false, false)?;
                Ok((E::Elvis { at, left: Box::new(l), right: Box::new(r) }, ty))
            }
            Expr::Cast { ty, expr, .. } => {
                let t = self.resolve_type(ty)?;
                if !read {
                    return Err(Self::not_a_statement(at, format!("result not used from explicit cast with target type [{}]", t.canonical())));
                }
                let (ir, from) = self.expr(expr, true)?;
                let ir = self.cast(at, ir, &from, &t, true, false)?;
                Ok((ir, t))
            }
            Expr::Instanceof { expr, ty, .. } => {
                let t = self.resolve_type(ty)?;
                if !read {
                    return Err(Self::not_a_statement(at, format!("result not used from instanceof with target type [{}]", t.canonical())));
                }
                let (ir, _) = self.expr(expr, true)?;
                Ok((E::Instanceof { at, expr: Box::new(ir), class: t }, Ty::Prim(Prim::Boolean)))
            }
            Expr::ListInit { values, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, "result not used from list initializer".into()));
                }
                let values = values.iter().map(|v| self.expr(v, true).map(|(e, _)| e)).collect::<R<Vec<_>>>()?;
                Ok((E::ListInit { at, values }, Ty::class(types::ARRAY_LIST)))
            }
            Expr::MapInit { keys, values, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, "result not used from map initializer".into()));
                }
                let keys = keys.iter().map(|v| self.expr(v, true).map(|(e, _)| e)).collect::<R<Vec<_>>>()?;
                let values = values.iter().map(|v| self.expr(v, true).map(|(e, _)| e)).collect::<R<Vec<_>>>()?;
                Ok((E::MapInit { at, keys, values }, Ty::class(types::HASH_MAP)))
            }
            Expr::NewObj { ty, args, .. } => {
                let Some(class) = lookup::resolve_class(ty) else {
                    return Err(CompileError::iae(at, format!("cannot resolve type [{ty}]")));
                };
                let Some(sig) = lookup::constructor(class, args.len()) else {
                    return Err(CompileError::unsupported(at, &format!("constructor [{}, <init>/{}]", class, args.len())));
                };
                let args = self.args(args, &sig.params)?;
                Ok((E::NewObj { at, class: class.to_string(), args }, Ty::class(class)))
            }
            Expr::CallLocal { name, args, .. } => self.call_local(at, name, args),
            Expr::Call { prefix, name, args, null_safe, .. } => self.call(at, prefix, name, args, *null_safe),
            Expr::Dot { prefix, name, null_safe, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, "result of dot operator [.] not used".into()));
                }
                self.dot(at, prefix, name, *null_safe)
            }
            Expr::Brace { prefix, index, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, "result of brace operator not used".into()));
                }
                self.brace(at, prefix, index)
            }
            Expr::Assign { lhs, rhs, post, op, .. } => self.assign(at, lhs, rhs, *post, *op, read),
            // visitRegex: a literal read, compiled with the script
            Expr::Regex { pattern, flags, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, format!("regex constant [{pattern}] with flags [{flags}] not used")));
                }
                let compiled = crate::regex::compile_literal(at, pattern, flags)?;
                Ok((E::Const(Const::Pattern(compiled)), Ty::class(crate::regex::PATTERN)))
            }
            // visitNewArray: an initializer's values cast to the component
            // type, a size to int
            Expr::NewArray { ty, values, initialize, .. } => {
                if !read {
                    return Err(Self::not_a_statement(at, "result not used from new array".into()));
                }
                // an array of a class: its elements cast to the class
                if let Some(Ty::Class(class)) = ty.strip_suffix("[]").and_then(|n| self.type_by_name(n)) {
                    let target = Ty::Class(class.clone());
                    let array = Ty::Class(format!("{class}[]"));
                    let class: std::sync::Arc<str> = class.into();
                    if *initialize {
                        let mut items = Vec::with_capacity(values.len());
                        for v in values {
                            let (e, t) = self.expr_for(v, &target)?;
                            items.push(self.cast(v.at(), e, &t, &target, false, true)?);
                        }
                        return Ok((E::RefArrayInit { at, class, values: items }, array));
                    }
                    let [size] = values.as_slice() else {
                        return Err(CompileError::unsupported(at, "an array"));
                    };
                    let (e, t) = self.expr(size, true)?;
                    let len = self.cast(size.at(), e, &t, &Ty::Prim(Prim::Int), false, true)?;
                    return Ok((E::NewRefArray { at, class, len: Box::new(len) }, array));
                }
                let Some(component) = types::array_component(ty) else {
                    return Err(CompileError::unsupported(at, "an array"));
                };
                if *initialize {
                    let target = Ty::Prim(component);
                    let mut items = Vec::with_capacity(values.len());
                    for v in values {
                        let (e, t) = self.expr_for(v, &target)?;
                        items.push(self.cast(v.at(), e, &t, &target, false, true)?);
                    }
                    return Ok((E::ArrayInit { at, component, values: items }, Ty::Class(ty.clone())));
                }
                let [size] = values.as_slice() else {
                    return Err(CompileError::unsupported(at, "an array"));
                };
                let (e, t) = self.expr(size, true)?;
                let len = self.cast(size.at(), e, &t, &Ty::Prim(Prim::Int), false, true)?;
                Ok((E::NewArray { at, component, len: Box::new(len) }, Ty::Class(ty.clone())))
            }
            Expr::Lambda { params, body, .. } => {
                // visitLambda: only as an argument (a def call's has no
                // target type), never as a statement or a store
                if !read {
                    return Err(CompileError::iae(at, "not a statement: lambda not used"));
                }
                self.lambda(at, params, body, None)
            }
            Expr::FunctionRef { .. } => Err(CompileError::unsupported(at, "a function reference")),
        }
    }

    /// Whether a name is a variable here: of this frame, an enclosing one
    /// (which a lambda captures) or the script's
    fn is_var(&self, name: &str) -> bool {
        self.vars.iter().any(|v| v.name == name)
            || self.outer.iter().any(|f| f.vars.iter().any(|v| v.name == name))
            || self.ctx.globals.iter().any(|(g, _)| g == name)
    }

    /// The current frame's state, swapped with `frame`
    fn swap_frame(&mut self, mut frame: Frame) -> Frame {
        std::mem::swap(&mut self.vars, &mut frame.vars);
        std::mem::swap(&mut self.marks, &mut frame.marks);
        std::mem::swap(&mut self.next_slot, &mut frame.next_slot);
        std::mem::swap(&mut self.max_slot, &mut frame.max_slot);
        std::mem::swap(&mut self.ret, &mut frame.ret);
        std::mem::swap(&mut self.loop_depth, &mut frame.loop_depth);
        std::mem::swap(&mut self.captures, &mut frame.captures);
        frame
    }

    /// LambdaScope.getVariable: a variable of this frame, else one of an
    /// enclosing frame, which the lambda captures read-only (each lambda
    /// between capturing it in turn): its load, type and whether it is
    /// read-only. None for a script variable or an unknown name.
    fn load_var(&mut self, name: &str) -> Option<(E, Ty, bool)> {
        if let Some(v) = self.vars.iter().rev().find(|v| v.name == name) {
            return Some((E::Local(v.slot), v.ty.clone(), v.read_only));
        }
        if self.outer.is_empty() {
            return None;
        }
        if let Some(i) = self.captures.iter().position(|(n, _, _)| n == name) {
            return Some((E::Capture(i), self.captures[i].1.clone(), true));
        }
        let parent = self.outer.pop().expect("an enclosing frame");
        let child = self.swap_frame(parent);
        let found = self.load_var(name);
        let parent = self.swap_frame(child);
        self.outer.push(parent);
        let (load, ty, _) = found?;
        self.captures.push((name.to_string(), ty.clone(), load));
        Some((E::Capture(self.captures.len() - 1), ty, true))
    }

    /// visitLambda: the lambda typed by its target (None: a def lambda,
    /// def parameters and a def result), its body analyzed in a scope of
    /// its own, desugared into a synthetic function
    fn lambda(&mut self, at: usize, params: &[(Option<TypeName>, String)], body: &ast::LambdaBody, target: Option<&Ty>) -> R<(E, Ty)> {
        let (interface, ret, param_types, value_ty) = match target {
            None => (None, Ty::Def, params.iter().map(|_| Ty::Def).collect::<Vec<_>>(), Ty::Def),
            Some(t) => {
                let Some(method) = (match t {
                    Ty::Class(c) => lookup::functional_method(c),
                    _ => None,
                }) else {
                    return Err(CompileError::iae(at, format!("Cannot pass lambda to [{}], not a functional interface", t.canonical())));
                };
                let Ty::Class(c) = t else { unreachable!("a class") };
                // thrown outside Location.createError: no position
                if method.params.len() != params.len() {
                    return Err(CompileError::unlocated(Cause::new(
                        "illegal_argument_exception",
                        format!("Incorrect number of parameters for [{}] in [{c}]", method.name),
                    )));
                }
                // a void method may ignore the value
                let ret = if method.ret == Ty::Void { Ty::Def } else { method.ret.clone() };
                (Some(c.to_string()), ret, method.params.clone(), t.clone())
            }
        };
        let mut types = Vec::with_capacity(params.len());
        for ((declared, _), inferred) in params.iter().zip(param_types) {
            types.push(match declared {
                Some(t) => self.resolve_type(t)?,
                None => inferred,
            });
        }
        let statements = match body {
            ast::LambdaBody::Block(b) => b.statements.clone(),
            // the implicit return is a statement at the lambda's start
            ast::LambdaBody::Expr(e) => vec![Stmt::Return { at, value: Some((**e).clone()) }],
        };
        // an empty body fails the analysis with a NullPointerException
        // before its "cannot generate empty lambda" check is reached
        if statements.is_empty() {
            return Err(CompileError::unlocated(Cause::null_reason("null_pointer_exception")));
        }
        // the lambda's own scope
        let enclosing = self.swap_frame(Frame { ret: ret.clone(), ..Frame::default() });
        self.outer.push(enclosing);
        let analyzed = (|| {
            for ((_, name), ty) in params.iter().zip(&types) {
                self.define(at, name, ty.clone(), true)?;
            }
            self.block(at, &statements, true, false)
        })();
        let enclosing = self.outer.pop().expect("the enclosing frame");
        let lambda = self.swap_frame(enclosing);
        let (body, flow) = analyzed?;
        if !flow.method {
            return Err(CompileError::iae(at, "not all paths return a value for lambda"));
        }
        // lambda$synthetic$N: numbered as their analysis completes
        let id = self.lambdas.len();
        let function = self.user_functions + id;
        self.lambdas.push(FnIr { name: format!("lambda${}", self.lambdas.len()), params: types, ret, locals: lambda.max_slot, body });
        let captures = lambda.captures.into_iter().map(|(_, _, load)| load).collect();
        Ok((E::Lambda { at, id, function, captures, arity: params.len(), interface }, value_ty))
    }

    fn symbol(&mut self, at: usize, name: &str) -> R<(E, Ty)> {
        if let Some((e, ty, _)) = self.load_var(name) {
            return Ok((e, ty));
        }
        if let Some(i) = self.ctx.globals.iter().position(|(g, _)| g == name) {
            self.reads_global[i] = true;
            return Ok((E::Global(i), self.ctx.globals[i].1.clone()));
        }
        if self.type_by_name(name).is_some() {
            return Err(CompileError::iae(at, format!("value required: instead found unexpected type [{}]", self.type_by_name(name).map(|t| t.canonical()).unwrap_or_default())));
        }
        Err(CompileError::iae(at, format!("cannot resolve symbol [{name}]")))
    }

    fn unary(&mut self, at: usize, op: Op, expr: &Expr, read: bool) -> R<(E, Ty)> {
        // a negated constant is a constant (EUnary on ENumeric / EDecimal)
        if op == Op::Sub {
            match expr {
                Expr::Numeric { text, radix, .. } => return numeric(at, &format!("-{text}"), *radix),
                Expr::Decimal { text, .. } => return decimal(at, &format!("-{text}")),
                _ => {}
            }
        }
        if !read {
            return Err(Self::not_a_statement(at, format!("result not used from {} operation [{}]", op.name(), op.symbol())));
        }
        if op == Op::Not {
            let c = self.condition(expr)?;
            return Ok((fold(E::Not { at, expr: Box::new(c) })?, Ty::Prim(Prim::Boolean)));
        }
        let (ir, ty) = self.expr(expr, true)?;
        let promoted = promote_unary(&ty, op != Op::BwNot).ok_or_else(|| {
            cce(at, format!("cannot apply the {} operator [{}] to the type [{}]", op.name(), op.symbol(), ty.canonical()))
        })?;
        let ir = self.cast(expr.at(), ir, &ty, &promoted, false, false)?;
        let p = promoted.prim();
        let b = Box::new(ir);
        Ok((
            fold(match op {
                Op::Sub => E::Neg { at, expr: b, promoted: p },
                Op::BwNot => E::BwNot { at, expr: b, promoted: p },
                _ => E::Plus { at, expr: b, promoted: p },
            })?,
            promoted,
        ))
    }

    /// the promoted type of a binary operator, else its error
    fn binary_type(at: usize, op: Op, lt: &Ty, rt: &Ty) -> R<(Ty, Option<Ty>)> {
        let mut shift = None;
        let ty = match op {
            Op::Mul | Op::Div | Op::Rem | Op::Sub => promote_numeric(lt, rt, true),
            Op::Add => promote_add(lt, rt),
            Op::Lsh | Op::Rsh | Op::Ush => {
                let t = promote_unary(lt, false);
                shift = promote_unary(rt, false);
                if shift.is_none() {
                    None
                } else {
                    t
                }
            }
            Op::BwOr | Op::BwAnd => promote_numeric(lt, rt, false),
            Op::Xor => promote_xor(lt, rt),
            _ => None,
        };
        let ty = ty.ok_or_else(|| {
            cce(at, format!("cannot apply the {} operator [{}] to the types [{}] and [{}]", op.name(), op.symbol(), lt.canonical(), rt.canonical()))
        })?;
        Ok((ty, shift))
    }

    fn binary(&mut self, at: usize, op: Op, left: &Expr, right: &Expr) -> R<(E, Ty)> {
        if matches!(op, Op::Find | Op::Match) {
            // the left cast to String, the right to Pattern; a boolean
            let (l, lt) = self.expr(left, true)?;
            let (r, rt) = self.expr(right, true)?;
            let text = self.cast(left.at(), l, &lt, &Ty::class(types::STRING), false, false)?;
            let pattern = self.cast(right.at(), r, &rt, &Ty::class(crate::regex::PATTERN), false, false)?;
            let find = op == Op::Find;
            return Ok((E::RegexOp { at, find, text: Box::new(text), pattern: Box::new(pattern) }, Ty::Prim(Prim::Boolean)));
        }
        let (l, lt) = self.expr(left, true)?;
        let (r, rt) = self.expr(right, true)?;
        let (ty, shift) = Self::binary_type(at, op, &lt, &rt)?;
        if op == Op::Add && ty.is_string() {
            return Ok((fold(E::Concat { at, left: Box::new(l), right: Box::new(r) })?, ty));
        }
        if ty == Ty::Def || shift == Some(Ty::Def) {
            return Ok((E::Binary { at, op, left: Box::new(l), right: Box::new(r), promoted: None }, Ty::Def));
        }
        let l = self.cast(left.at(), l, &lt, &ty, false, false)?;
        let r = match shift {
            Some(Ty::Prim(Prim::Long)) => self.cast(right.at(), r, &rt, &Ty::Prim(Prim::Int), true, false)?,
            Some(s) => self.cast(right.at(), r, &rt, &s, false, false)?,
            None => self.cast(right.at(), r, &rt, &ty, false, false)?,
        };
        Ok((fold(E::Binary { at, op, left: Box::new(l), right: Box::new(r), promoted: ty.prim() })?, ty))
    }

    fn comp(&mut self, at: usize, op: Op, left: &Expr, right: &Expr) -> R<(E, Ty)> {
        let (l, lt) = self.expr(left, true)?;
        let (r, rt) = self.expr(right, true)?;
        if matches!((&l, &r), (E::Const(Const::Null), E::Const(Const::Null))) {
            return Err(CompileError::iae(at, "extraneous comparison of [null] constants"));
        }
        let equality = matches!(op, Op::Eq | Op::Ne | Op::Eqr | Op::Ner);
        let ty = if equality {
            if matches!(op, Op::Eqr | Op::Ner) {
                // promoteReference
                if lt.is_prim() && rt.is_prim() { promote_equality(&lt, &rt) } else { Some(Ty::class(types::OBJECT)) }
            } else {
                promote_equality(&lt, &rt)
            }
        } else {
            promote_numeric(&lt, &rt, true)
        };
        let ty = ty.ok_or_else(|| {
            cce(at, format!("cannot apply the {} operator [{}] to the types [{}] and [{}]", op.name(), op.symbol(), lt.canonical(), rt.canonical()))
        })?;
        let kind = match &ty {
            Ty::Def => CompKind::Def,
            Ty::Prim(Prim::Boolean) => CompKind::Bool,
            Ty::Prim(p) => CompKind::Prim(*p),
            _ if matches!(op, Op::Eqr | Op::Ner) => CompKind::Reference,
            _ => CompKind::Object,
        };
        let (l, r) = if matches!(kind, CompKind::Def) {
            (l, r)
        } else {
            (self.cast(left.at(), l, &lt, &ty, false, false)?, self.cast(right.at(), r, &rt, &ty, false, false)?)
        };
        Ok((fold(E::Comp { at, op, left: Box::new(l), right: Box::new(r), kind })?, Ty::Prim(Prim::Boolean)))
    }

    /// arguments cast to the parameter types (internal casts)
    fn args(&mut self, args: &[Expr], params: &[Ty]) -> R<Vec<E>> {
        args.iter()
            .zip(params.iter())
            .map(|(a, p)| {
                // a lambda takes the parameter's type as its target
                if let Expr::Lambda { at, params: lp, body } = a {
                    return self.lambda(*at, lp, body, Some(p)).map(|(e, _)| e);
                }
                let (ir, ty) = self.expr_for(a, p)?;
                if ty == Ty::Void {
                    return Err(CompileError::iae(a.at(), "Argument(s) cannot be of [void] type when calling method"));
                }
                self.cast(a.at(), ir, &ty, p, false, true)
            })
            .collect()
    }

    fn def_args(&mut self, args: &[Expr]) -> R<Vec<E>> {
        args.iter().map(|a| self.expr(a, true).map(|(e, _)| e)).collect()
    }

    fn call_local(&mut self, at: usize, name: &str, args: &[Expr]) -> R<(E, Ty)> {
        // PainlessSemanticAnalysisPhase.visitCallLocal: the `$` shortcut,
        // this.field(name) then a def call of get(default)
        if name == "$" {
            let Some(index) = self.ctx.bindings.iter().position(|(n, s)| n == "field" && s.params.len() == 1) else {
                return Err(CompileError::iae(at, "invalid shortcut [$] for [field]; ensure [field] exists in this context"));
            };
            if args.len() != 2 {
                return Err(CompileError::iae(
                    at,
                    "invalid number of arguments for [$] shortcut for [field]; expected <field name> and <default value>",
                ));
            }
            let field = self.args(&args[..1], &[Ty::class(crate::types::STRING)])?;
            let default = self.args(&args[1..], &[Ty::Def])?;
            let recv = E::Binding { at, index, args: field };
            return Ok((E::Virtual { at, recv: Box::new(recv), name: "get".to_string(), args: default, null_safe: false, on_def: false }, Ty::Def));
        }
        if let Some(index) = self.functions.iter().position(|(n, p, _)| n == name && p.len() == args.len()) {
            let (_, params, ret) = self.functions[index].clone();
            let args = self.args(args, &params)?;
            return Ok((E::Function { at, index, args }, ret));
        }
        if let Some(index) = self.ctx.bindings.iter().position(|(n, s)| n == name && s.params.len() == args.len()) {
            let sig = self.ctx.bindings[index].1.clone();
            let args = self.args(args, &sig.params)?;
            return Ok((E::Binding { at, index, args }, sig.ret));
        }
        // DefaultConstantFoldingOptimizationPhase.replaceCallWithConstant:
        // a @compile_time_only function runs now, on constant arguments,
        // and the call is the constant it returns
        if let Some(binding) = self.ctx.compile_time.iter().find(|b| b.name == name && b.sig.params.len() == args.len()).cloned() {
            let args = self.args(args, &binding.sig.params)?;
            let mut constants = Vec::with_capacity(args.len());
            for (i, arg) in args.into_iter().enumerate() {
                let E::Const(c) = arg else {
                    return Err(CompileError::iae(
                        at,
                        format!("all arguments to [{name}] must be constant but the [{}] argument isn't", i + 1),
                    ));
                };
                constants.push(c);
            }
            // a construct this port does not hold surfaces as it is
            let value = (binding.run)(&constants).map_err(|cause| CompileError {
                offset: at,
                cause: if cause.kind == "unsupported_operation_exception"
                    && cause.reason.as_deref().is_some_and(|r| r.ends_with("is not supported yet"))
                {
                    cause
                } else { crate::extractor::invoke_failure(cause) },
            })?;
            return Ok((E::Const(value), binding.sig.ret));
        }
        Err(CompileError::iae(at, format!("Unknown call [{name}] with [{}] arguments.", args.len())))
    }

    /// A partial type name: a symbol that is no variable, global or class,
    /// and the field accesses over it (`foo.bar`), which Painless reads as
    /// the start of a dotted type name. The node that takes it as a value
    /// (a field access over it, a call on it, a brace access) reports it
    /// unresolved at its own position, naming the dotted name so far.
    fn partial_name(&self, e: &Expr) -> Option<String> {
        match e {
            Expr::Symbol { name, .. } => {
                let known = self.is_var(name)
                    || self.ctx.classes.iter().any(|(c, _)| c == name)
                    || lookup::resolve_class(name).is_some();
                (!known).then(|| name.clone())
            }
            Expr::Dot { prefix, name, .. } => self.partial_name(prefix).map(|p| format!("{p}.{name}")),
            _ => None,
        }
    }

    /// A prefix naming a static type (a class symbol that is no variable)
    fn static_prefix(&self, prefix: &Expr) -> Option<String> {
        match prefix {
            Expr::Symbol { name, .. } if !self.is_var(name) => {
                lookup::resolve_class(name).map(str::to_string)
            }
            _ => None,
        }
    }

    fn call(&mut self, at: usize, prefix: &Expr, name: &str, args: &[Expr], null_safe: bool) -> R<(E, Ty)> {
        // a static method of a class the context whitelists, bound as
        // `Class.method`
        if let Expr::Symbol { name: class, .. } = prefix {
            if !self.is_var(class) {
                let qualified = format!("{class}.{name}");
                if let Some(index) = self.ctx.bindings.iter().position(|(n, s)| *n == qualified && s.params.len() == args.len()) {
                    let sig = self.ctx.bindings[index].1.clone();
                    let args = self.args(args, &sig.params)?;
                    return Ok((E::Binding { at, index, args }, sig.ret));
                }
                if let Some((_, canonical)) = self.ctx.classes.iter().find(|(c, _)| c == class) {
                    return Err(CompileError::iae(at, format!("static method [{canonical}, {name}/{}] not found", args.len())));
                }
            }
        }
        if let Some(class) = self.static_prefix(prefix) {
            let Some(sig) = lookup::static_method(&class, name, args.len()) else {
                return Err(CompileError::unsupported(at, &format!("static method [{class}, {name}/{}]", args.len())));
            };
            let args = self.args(args, &sig.params)?;
            if lookup::nondeterministic(&class, name, args.len()) {
                self.deterministic = false;
            }
            return Ok((E::Static { at, class, name: name.to_string(), args }, sig.ret));
        }
        if let Some(partial) = self.partial_name(prefix) {
            return Err(CompileError::iae(at, format!("cannot resolve symbol [{partial}]")));
        }
        let (recv, rt) = self.expr(prefix, true)?;
        // PainlessLookup.lookupPainlessMethod: a primitive receiver's
        // methods are its boxed class's (`c.toString()` on a char), the
        // errors naming the primitive
        let (recv, rt, shown) = match rt {
            Ty::Prim(p) => {
                let boxed = Ty::class(p.boxed());
                (self.cast(at, recv, &Ty::Prim(p), &boxed, true, true)?, boxed, Some(p.name()))
            }
            other => (recv, other, None),
        };
        match &rt {
            Ty::Def => {
                let args = self.def_args(args)?;
                Ok((E::Virtual { at, recv: Box::new(recv), name: name.to_string(), args, null_safe, on_def: true }, Ty::Def))
            }
            Ty::Prim(_) => unreachable!("a primitive receiver is boxed"),
            Ty::Void => Err(CompileError::iae(at, "cannot call a method on [void]")),
            Ty::Class(c) => {
                // a functional interface's method: the lambda (or method
                // reference) the value is, called
                let functional = lookup::functional_method(c).filter(|m| m.name == name && m.params.len() == args.len());
                if let (None, Some(m)) = (lookup::instance_method(c, name, args.len()), functional) {
                    let args = self.args(args, &m.params)?;
                    return Ok((E::Virtual { at, recv: Box::new(recv), name: name.to_string(), args, null_safe, on_def: false }, m.ret));
                }
                let Some(sig) = lookup::instance_method(c, name, args.len()) else {
                    if lookup::dynamic_method(c, name, args.len()) {
                        let args = self.def_args(args)?;
                        return Ok((E::Virtual { at, recv: Box::new(recv), name: name.to_string(), args, null_safe, on_def: false }, Ty::Def));
                    }
                    let shown = shown.unwrap_or(c);
                    if lookup::complete_class(c) {
                        return Err(CompileError::iae(at, format!("member method [{shown}, {name}/{}] not found", args.len())));
                    }
                    return Err(CompileError::unsupported(at, &format!("method [{shown}, {name}/{}]", args.len())));
                };
                let args = self.args(args, &sig.params)?;
                let ret = if null_safe && sig.ret.is_prim() { Ty::class(sig.ret.prim().expect("prim").boxed()) } else { sig.ret };
                if args.iter().any(|a| matches!(a, E::Lambda { .. })) {
                    let class = c.to_string();
                    return Ok((E::Functional { at, recv: Box::new(recv), name: name.to_string(), args, null_safe, class }, ret));
                }
                Ok((E::Virtual { at, recv: Box::new(recv), name: name.to_string(), args, null_safe, on_def: false }, ret))
            }
        }
    }

    fn dot(&mut self, at: usize, prefix: &Expr, name: &str, null_safe: bool) -> R<(E, Ty)> {
        if let Some(class) = self.static_prefix(prefix) {
            let Some((ty, value)) = lookup::static_field(&class, name) else {
                return Err(CompileError::unsupported(at, &format!("static field [{class}, {name}]")));
            };
            return Ok((E::Const(const_of(&value).expect("a static field is a constant")), ty));
        }
        // the outermost field access of a partial type name: the name it
        // has grown to is unresolved here
        if let Some(partial) = self.partial_name(prefix) {
            return Err(CompileError::iae(at, format!("cannot resolve symbol [{partial}.{name}]")));
        }
        let (recv, rt) = self.expr(prefix, true)?;
        match &rt {
            Ty::Def => Ok((E::DotDef { at, recv: Box::new(recv), name: name.to_string(), null_safe }, Ty::Def)),
            // an array's length field
            Ty::Class(c) if types::array_element(c).is_some() => {
                if name != "length" {
                    return Err(CompileError::iae(at, format!("Field [{name}] does not exist for type [{c}].")));
                }
                Ok((E::DotDef { at, recv: Box::new(recv), name: name.to_string(), null_safe }, Ty::Prim(Prim::Int)))
            }
            // a public field (BytesRef's), read as Def.lookupGetter does
            Ty::Class(c) if types::supertypes(c).iter().any(|s| crate::nio::field_type(s, name).is_some()) => {
                let ty = types::supertypes(c).iter().find_map(|s| crate::nio::field_type(s, name)).expect("a field");
                Ok((E::DotDef { at, recv: Box::new(recv), name: name.to_string(), null_safe }, ty))
            }
            Ty::Class(c) => {
                // a getter (getX / isX), else the map or list shortcut
                let cap = capitalize(name);
                for getter in [format!("get{cap}"), format!("is{cap}")] {
                    if let Some(sig) = lookup::instance_method(c, &getter, 0) {
                        return Ok((E::Virtual { at, recv: Box::new(recv), name: getter, args: vec![], null_safe, on_def: false }, sig.ret));
                    }
                }
                if types::assignable(types::MAP, c, &no_host) || types::assignable(types::LIST, c, &no_host) {
                    if types::assignable(types::LIST, c, &no_host) && name.parse::<i32>().is_err() {
                        return Err(CompileError::iae(at, format!("Illegal list shortcut value [{name}].")));
                    }
                    return Ok((E::DotDef { at, recv: Box::new(recv), name: name.to_string(), null_safe }, Ty::Def));
                }
                Err(CompileError::iae(at, format!("field [{}, {name}] not found", rt.canonical())))
            }
            _ => Err(CompileError::iae(at, format!("field [{}, {name}] not found", rt.canonical()))),
        }
    }

    fn brace(&mut self, at: usize, prefix: &Expr, index: &Expr) -> R<(E, Ty)> {
        let (recv, rt) = self.expr(prefix, true)?;
        let (idx, it) = self.expr(index, true)?;
        match &rt {
            Ty::Def => Ok((E::Brace { at, recv: Box::new(recv), index: Box::new(idx) }, Ty::Def)),
            Ty::Class(c) if types::assignable(types::MAP, c, &no_host) => {
                // the map shortcut's key: Map.get's def parameter; a
                // failure of the get reports the key's position (a list's,
                // an array's and a def brace's report the brace's)
                let idx = self.cast(index.at(), idx, &it, &Ty::Def, false, false)?;
                Ok((E::Brace { at: index.at(), recv: Box::new(recv), index: Box::new(idx) }, Ty::Def))
            }
            Ty::Class(c) if types::assignable(types::LIST, c, &no_host) => {
                let idx = self.cast(index.at(), idx, &it, &Ty::Prim(Prim::Int), false, false)?;
                Ok((E::Brace { at, recv: Box::new(recv), index: Box::new(idx) }, Ty::Def))
            }
            Ty::Class(c) if types::array_element(c).is_some() => {
                let component = types::array_element(c).expect("an array");
                let idx = self.cast(index.at(), idx, &it, &Ty::Prim(Prim::Int), false, false)?;
                Ok((E::Brace { at, recv: Box::new(recv), index: Box::new(idx) }, component))
            }
            other => Err(CompileError::iae(at, format!("Illegal array access on type [{}].", other.canonical()))),
        }
    }

    fn assign(&mut self, at: usize, lhs: &Expr, rhs: &Expr, post: bool, op: Option<Op>, read: bool) -> R<(E, Ty)> {
        // the target and its type; a field or brace store's position
        let mut target_at = None;
        let (target, store) = match lhs {
            Expr::Symbol { name, at: sat } => {
                if let Some((load, ty, read_only)) = self.load_var(name) {
                    if read_only {
                        return Err(CompileError::iae(*sat, format!("Variable [{name}] is read-only.")));
                    }
                    let E::Local(slot) = load else { unreachable!("a variable of this frame") };
                    (Target::Local(slot), ty)
                } else if let Some(i) = self.ctx.globals.iter().position(|(g, _)| g == name) {
                    // a compound assignment reads it
                    if op.is_some() {
                        self.reads_global[i] = true;
                    }
                    (Target::Global(i), self.ctx.globals[i].1.clone())
                } else {
                    return Err(CompileError::iae(*sat, format!("cannot resolve symbol [{name}]")));
                }
            }
            Expr::Dot { prefix, name, null_safe, at: dat } => {
                if *null_safe {
                    return Err(CompileError::iae(*dat, "invalid assignment: cannot assign a value to a null safe operation [?.]"));
                }
                let (recv, rt) = self.expr(prefix, true)?;
                target_at = Some(*dat);
                match &rt {
                    Ty::Def => (Target::DotDef(Box::new(recv), name.clone()), Ty::Def),
                    Ty::Class(c) if types::assignable(types::MAP, c, &no_host) || types::assignable(types::LIST, c, &no_host) => {
                        (Target::DotDef(Box::new(recv), name.clone()), Ty::Def)
                    }
                    // a public field (BytesRef's), stored as its type
                    Ty::Class(c) if types::supertypes(c).iter().any(|s| crate::nio::field_type(s, name).is_some()) => {
                        let ty = types::supertypes(c).iter().find_map(|s| crate::nio::field_type(s, name)).expect("a field");
                        (Target::DotDef(Box::new(recv), name.clone()), ty)
                    }
                    // a setter shortcut (setX, with its getter for a
                    // compound assignment), stored as the setter's type
                    Ty::Class(c) if lookup::instance_method(c, &format!("set{}", capitalize(name)), 1).is_some() => {
                        let sig = lookup::instance_method(c, &format!("set{}", capitalize(name)), 1).expect("a setter");
                        (Target::DotDef(Box::new(recv), name.clone()), sig.params[0].clone())
                    }
                    _ => return Err(CompileError::unsupported(*dat, &format!("a field store on [{}]", rt.canonical()))),
                }
            }
            Expr::Brace { prefix, index, at: bat } => {
                let (recv, rt) = self.expr(prefix, true)?;
                let (idx, it) = self.expr(index, true)?;
                target_at = Some(*bat);
                match &rt {
                    Ty::Def => (Target::Brace(Box::new(recv), Box::new(idx)), Ty::Def),
                    Ty::Class(c) if types::assignable(types::MAP, c, &no_host) => {
                        let idx = self.cast(index.at(), idx, &it, &Ty::Def, false, false)?;
                        (Target::Brace(Box::new(recv), Box::new(idx)), Ty::Def)
                    }
                    Ty::Class(c) if types::assignable(types::LIST, c, &no_host) => {
                        let idx = self.cast(index.at(), idx, &it, &Ty::Prim(Prim::Int), false, false)?;
                        (Target::Brace(Box::new(recv), Box::new(idx)), Ty::Def)
                    }
                    Ty::Class(c) if types::array_element(c).is_some() => {
                        let component = types::array_element(c).expect("an array");
                        let idx = self.cast(index.at(), idx, &it, &Ty::Prim(Prim::Int), false, false)?;
                        (Target::Brace(Box::new(recv), Box::new(idx)), component)
                    }
                    other => return Err(CompileError::iae(*bat, format!("Illegal array access on type [{}].", other.canonical()))),
                }
            }
            Expr::Regex { at: rat, pattern, flags } => {
                return Err(CompileError::iae(
                    *rat,
                    format!("invalid assignment: cannot assign a value to regex constant [{pattern}] with flags [{flags}]"),
                ))
            }
            other => return Err(CompileError::iae(other.at(), "invalid assignment: cannot assign a value to this expression")),
        };
        let (value, vt) = match op {
            None => self.expr_for(rhs, &store)?,
            Some(_) => self.expr(rhs, true)?,
        };
        // the store writes its debug position after the value; a cast of a
        // reference up to the store's type emits no instruction, so its
        // position, at the same bytecode, comes first in the line table
        // and is the one a failure of the store reports
        // (the null constant takes no cast)
        let noop_cast = match (&vt, &store) {
            _ if matches!(value, E::Const(Const::Null)) => false,
            (Ty::Class(_), Ty::Def) => true,
            (Ty::Class(from), Ty::Class(to)) => from != to && types::assignable(to, from, &no_host),
            _ => false,
        };
        let store_at = if op.is_none() && !noop_cast { target_at } else { None };
        let (value, op) = match op {
            None => (self.cast(rhs.at(), value, &vt, &store, false, false)?, None),
            Some(op) => {
                let (ty, shift) = Self::binary_type(at, op, &store, &vt).map_err(|_| {
                    cce(at, format!("invalid compound assignment: cannot apply [{}=] to types [{}] and [{}]", op.symbol(), store.canonical(), vt.canonical()))
                })?;
                let concat = op == Op::Add && ty.is_string();
                let value = match (&shift, concat) {
                    (_, true) => value,
                    (Some(Ty::Prim(Prim::Long)), _) => self.cast(rhs.at(), value, &vt, &Ty::Prim(Prim::Int), true, false)?,
                    (Some(s), _) if *s != Ty::Def => self.cast(rhs.at(), value, &vt, s, false, false)?,
                    _ if ty == Ty::Def => value,
                    _ => self.cast(rhs.at(), value, &vt, &ty, false, false)?,
                };
                (value, Some((op, ty.prim(), concat)))
            }
        };
        Ok((E::Assign { at, target, value: Box::new(value), op, store: store.clone(), read, post, store_at }, if read { store } else { Ty::Void }))
    }
}

fn capitalize(name: &str) -> String {
    let mut c = name.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// DefaultConstantFoldingOptimizationPhase: a node whose operands are
/// constants is the constant it computes (by the interpreter's own
/// operations, so the value is the one the node would produce); a
/// constant division or remainder by zero is a compile error at the node.
/// Casts fold to the constant types only (primitives and String).
fn fold(e: E) -> R<E> {
    fn constant(e: &E) -> Option<Value> {
        match e {
            E::Const(c) => Some(c.value()),
            _ => None,
        }
    }
    let folded = match &e {
        E::Cast { expr, to, explicit, .. } => match (constant(expr), to) {
            (Some(v), Ty::Prim(_)) if !v.is_null() => value::cast(v, to, *explicit).ok(),
            (Some(v @ Value::Str(_)), t) if t.is_string() => Some(v),
            _ => None,
        },
        E::Binary { at, op, left, right, promoted: Some(p) } => match (constant(left), constant(right)) {
            (Some(l), Some(r)) => Some(value::binary(*op, &l, &r, Some(*p)).map_err(|cause| CompileError { offset: *at, cause })?),
            _ => None,
        },
        E::Concat { left, right, .. } => match (constant(left), constant(right)) {
            (Some(l), Some(r)) => Some(Value::str(&(l.to_java_string() + &r.to_java_string()))),
            _ => None,
        },
        E::Comp { op, left, right, kind, .. } => match (constant(left), constant(right)) {
            // ordering folds only between non-null constants
            (Some(l), Some(r)) if matches!(op, Op::Eq | Op::Ne | Op::Eqr | Op::Ner) || (!l.is_null() && !r.is_null()) => {
                crate::interp::comparison(*op, &l, &r, *kind).ok().map(Value::Bool)
            }
            _ => None,
        },
        E::And { left, right, .. } | E::Or { left, right, .. } => match (constant(left), constant(right)) {
            (Some(Value::Bool(l)), Some(Value::Bool(r))) => Some(Value::Bool(if matches!(e, E::And { .. }) { l && r } else { l || r })),
            _ => None,
        },
        E::Not { expr, .. } => match constant(expr) {
            Some(Value::Bool(b)) => Some(Value::Bool(!b)),
            _ => None,
        },
        E::Neg { expr, promoted, .. } | E::BwNot { expr, promoted, .. } | E::Plus { expr, promoted, .. } => {
            let op = match &e {
                E::Neg { .. } => Op::Sub,
                E::BwNot { .. } => Op::BwNot,
                _ => Op::Add,
            };
            match constant(expr) {
                Some(v) => crate::interp::unary(op, &v, *promoted).ok(),
                None => None,
            }
        }
        _ => None,
    };
    Ok(match folded {
        Some(v) if !v.is_null() => const_of(&v).map_or(e, E::Const),
        _ => e,
    })
}

fn const_of(v: &Value) -> Option<Const> {
    Some(match v {
        Value::Bool(b) => Const::Bool(*b),
        Value::Byte(i) => Const::Byte(*i),
        Value::Short(i) => Const::Short(*i),
        Value::Int(i) => Const::Int(*i),
        Value::Long(i) => Const::Long(*i),
        Value::Float(f) => Const::Float(*f),
        Value::Double(f) => Const::Double(*f),
        Value::Char(c) => Const::Char(*c),
        Value::Str(s) => Const::Str(s.clone()),
        Value::Obj(crate::time::Obj::Const(class, name)) => Const::Obj(class, name),
        Value::Obj(crate::time::Obj::BigInteger(v)) => Const::BigInteger(Arc::new((**v).clone())),
        _ => return None,
    })
}

/// ENumeric: an integer literal of the radix, its type from its suffix
fn numeric(at: usize, text: &str, radix: u32) -> R<(E, Ty)> {
    let last = text.chars().last().unwrap_or('0');
    let body = &text[..text.len() - if last.is_ascii_alphabetic() && radix != 16 || (radix == 16 && matches!(last, 'l' | 'L')) { 1 } else { 0 }];
    match last {
        'd' | 'D' if radix == 10 => {
            let v = es_data::java_fmt::java_parse_double(body).map_err(|_| CompileError::iae(at, format!("Invalid double constant [{text}].")))?;
            Ok((E::Const(Const::Double(v)), Ty::Prim(Prim::Double)))
        }
        'f' | 'F' if radix == 10 => {
            let v = es_data::java_fmt::java_parse_float(body).map_err(|_| CompileError::iae(at, format!("Invalid float constant [{text}].")))?;
            Ok((E::Const(Const::Float(v)), Ty::Prim(Prim::Float)))
        }
        'l' | 'L' => {
            let v = parse_radix(body, radix).filter(|v| i64::try_from(*v).is_ok()).ok_or_else(|| CompileError::iae(at, format!("Invalid long constant [{text}].")))?;
            Ok((E::Const(Const::Long(v as i64)), Ty::Prim(Prim::Long)))
        }
        _ => {
            let v = parse_radix(text, radix).filter(|v| i32::try_from(*v).is_ok()).ok_or_else(|| {
                CompileError::iae(at, format!("Invalid int constant [{text}]. If you want a long constant then change it to [{text}L]."))
            })?;
            Ok((E::Const(Const::Int(v as i32)), Ty::Prim(Prim::Int)))
        }
    }
}

/// Integer.parseInt / Long.parseLong of a radix (a leading minus allowed)
fn parse_radix(text: &str, radix: u32) -> Option<i128> {
    let (neg, digits) = match text.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, text),
    };
    let v = i128::from_str_radix(digits, radix).ok()?;
    Some(if neg { -v } else { v })
}

/// EDecimal: a double, or a float with an f suffix
fn decimal(at: usize, text: &str) -> R<(E, Ty)> {
    if let Some(body) = text.strip_suffix(['f', 'F']) {
        let v = es_data::java_fmt::java_parse_float(body).map_err(|_| CompileError::iae(at, format!("Invalid float constant [{text}].")))?;
        if v.is_infinite() {
            return Err(CompileError::iae(at, format!("Invalid float constant [{text}].")));
        }
        return Ok((E::Const(Const::Float(v)), Ty::Prim(Prim::Float)));
    }
    let body = text.strip_suffix(['d', 'D']).unwrap_or(text);
    let v = es_data::java_fmt::java_parse_double(body).map_err(|_| CompileError::iae(at, format!("Invalid double constant [{text}].")))?;
    if v.is_infinite() {
        return Err(CompileError::iae(at, format!("Invalid double constant [{text}].")));
    }
    Ok((E::Const(Const::Double(v)), Ty::Prim(Prim::Double)))
}
