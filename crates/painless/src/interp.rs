// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: elastic/elasticsearch v9.6.0 (sources listed below)
// Origin license: AGPL-3.0-only (elected from triple license)
// Method: direct-port
// Sources, under modules/lang-painless/src/main/java/org/elasticsearch/painless/:
//   phase/DefaultIRTreeToASMBytesPhase.java (what each IR node does, and
//     which nodes write a debug line: writeDebugInfo; visitInvokeCallMember:
//     a class binding's instance made once per call site)
//   Def.java (dynamic getters, setters, brace loads and stores, method
//     dispatch and iteration of def receivers; their errors)
//   DefMath.java (the operators on def operands; through value.rs)
//   DefBootstrap.java (the null guard of a def call site: checkNull)
//   CompilerSettings.java (the loop counter limit, 1,000,000)
//   phase/DefaultIRTreeToASMBytesPhase.java (writeBranchedLoopGuard: the
//     cancellation poll in place of the loop counter; cancel.rs)
//   PainlessScript.java (the offset a runtime error is reported at)
//   LambdaBootstrap.java (a lambda's call: its captures, then its
//     arguments, given to the synthetic function)
//
// The interpreter of the IR compile.rs builds. JVM artifact: Painless
// compiles to bytecode and locates a runtime error by the line number
// table (each node's debug line is its source offset). Here the
// interpreter keeps the offset of the last node that would have written
// a debug line as it runs, which is the line the JVM reports for an
// instruction in the common case of straight-line code.

use crate::ast::Op;
use crate::compile::{CompKind, Program, Target, E, S};
use crate::error::Cause;
use crate::lookup;
use crate::types::{Prim, Ty};
use crate::value::{self, npe, Value};

/// What a script runs against beyond its globals: the functions its
/// context imports (static_import bindings, by their index in
/// Context.bindings), and the methods of the host objects it is given
pub trait Bindings {
    fn call(&self, index: usize, args: &[Value]) -> Result<Value, Cause>;

    /// A method of the host object with the handle, by name and arity;
    /// None when its class has none (the caller reports it missing).
    /// A brace read of a host list (`x[i]`) is asked first as `[get]`:
    /// it goes through java.util.List.get, the erased bridge method of
    /// the class, which a JVM stack shows as one more frame; a host that
    /// answers None there is asked for `get`.
    fn host_call(&self, handle: u64, name: &str, args: &[Value]) -> Option<Result<Value, Cause>>;

    /// A class binding (a static_import bound_to a class): how many of
    /// the binding's leading arguments are its constructor's (beyond the
    /// script instance a constructor may take first); 0 for a static
    /// function, which `call` runs.
    fn constructor_arity(&self, _index: usize) -> usize {
        0
    }

    /// Whether the script instance holds the instance of the class
    /// binding called at `site` (the call's offset): each call site has
    /// its own field, null until the call first runs.
    fn bound(&self, _site: usize) -> bool {
        false
    }

    /// A class binding's constructor at `site`, given its arguments: the
    /// instance the script instance keeps for the site.
    fn construct(&self, _site: usize, _index: usize, _args: &[Value]) -> Result<(), Cause> {
        Err(Cause::new("unsupported_operation_exception", "class bindings are not supported yet"))
    }

    /// A class binding's method on the instance kept for `site`
    fn call_class(&self, _site: usize, _index: usize, _args: &[Value]) -> Result<Value, Cause> {
        Err(Cause::new("unsupported_operation_exception", "class bindings are not supported yet"))
    }
}

/// CompilerSettings.maxLoopCounter's default
const MAX_LOOP_COUNTER: i64 = 1_000_000;

enum Flow {
    Normal,
    Break,
    Continue,
    Return(Value),
}

pub struct Interp<'p> {
    program: &'p Program,
    /// where the running lambda's captured values sit among its locals
    /// (after its own variables)
    capture_base: usize,
    /// the script's variables, which an assignment rebinds for this run
    globals: Vec<Value>,
    bindings: &'p dyn Bindings,
    /// the source offset of the last debug line
    pub at: Option<usize>,
    loop_counter: i64,
    /// the cancellation poll of a script run with a check installed
    /// (which then takes the loop counter's place)
    pub(crate) poll: Option<crate::cancel::Poll>,
}

type R<T> = Result<T, Cause>;

fn illegal(message: impl Into<String>) -> Cause {
    Cause::new("illegal_argument_exception", message)
}

/// The value a variable of the type starts with, and a function returns
/// when it falls off its end
pub fn default_value(ty: &Ty) -> Value {
    match ty {
        Ty::Prim(Prim::Boolean) => Value::Bool(false),
        Ty::Prim(Prim::Byte) => Value::Byte(0),
        Ty::Prim(Prim::Short) => Value::Short(0),
        Ty::Prim(Prim::Char) => Value::Char(0),
        Ty::Prim(Prim::Int) => Value::Int(0),
        Ty::Prim(Prim::Long) => Value::Long(0),
        Ty::Prim(Prim::Float) => Value::Float(0.0),
        Ty::Prim(Prim::Double) => Value::Double(0.0),
        _ => Value::Null,
    }
}

impl<'p> Interp<'p> {
    pub fn new(program: &'p Program, globals: &'p [Value], bindings: &'p dyn Bindings) -> Self {
        let poll = crate::cancel::installed().map(crate::cancel::Poll::new);
        Interp { program, capture_base: 0, globals: globals.to_vec(), bindings, at: None, loop_counter: MAX_LOOP_COUNTER, poll }
    }

    pub fn run_main(&mut self) -> R<Value> {
        let main = &self.program.main;
        let mut locals = vec![Value::Null; main.locals];
        match self.block(&main.body, &mut locals)? {
            Flow::Return(v) => Ok(v),
            _ => Ok(default_value(&main.ret)),
        }
    }

    fn call_function(&mut self, index: usize, args: Vec<Value>) -> R<Value> {
        // a function entry polls for cancellation
        if let Some(p) = &mut self.poll {
            p.poll()?;
        }
        let f = &self.program.functions[index];
        let mut locals = vec![Value::Null; f.locals.max(args.len())];
        for (i, a) in args.into_iter().enumerate() {
            locals[i] = a;
        }
        match self.block(&f.body, &mut locals)? {
            Flow::Return(v) => Ok(v),
            _ => Ok(default_value(&f.ret)),
        }
    }

    /// A lambda's interface method called: its synthetic function given
    /// the captured values, then the arguments (as many as it takes)
    pub(crate) fn call_lambda(&mut self, lambda: &Value, args: Vec<Value>) -> R<Value> {
        if let (Value::Obj(crate::time::Obj::PatternPredicate(p)), [a]) = (lambda, args.as_slice()) {
            return crate::regex::predicate_test(p, a);
        }
        let Value::Lambda(l) = lambda else {
            return Err(Cause::new(
                "unsupported_operation_exception",
                format!("calling a [{}] as a functional interface is not supported yet", lambda.class_name()),
            ));
        };
        if args.len() != l.arity {
            return Err(illegal(format!("Incorrect number of parameters for lambda: expected [{}] but found [{}]", l.arity, args.len())));
        }
        if let Some(p) = &mut self.poll {
            p.poll()?;
        }
        let f = &self.program.functions[l.function];
        let mut locals = vec![Value::Null; f.locals + l.captured.len()];
        for (i, a) in args.into_iter().enumerate() {
            locals[i] = a;
        }
        for (i, c) in l.captured.iter().enumerate() {
            locals[f.locals + i] = c.clone();
        }
        let saved = std::mem::replace(&mut self.capture_base, f.locals);
        let site = self.at;
        let flow = self.block(&f.body, &mut locals);
        self.capture_base = saved;
        // back in the caller, whose failures stay at the call site (a
        // failure in the body keeps its own location)
        if flow.is_ok() {
            self.at = site;
        }
        match flow? {
            Flow::Return(v) => Ok(v),
            _ => Ok(default_value(&f.ret)),
        }
    }

    fn block(&mut self, statements: &[S], locals: &mut Vec<Value>) -> R<Flow> {
        for s in statements {
            match self.statement(s, locals)? {
                Flow::Normal => {}
                other => return Ok(other),
            }
        }
        Ok(Flow::Normal)
    }

    /// one loop iteration's charge against the loop counter, or its poll
    /// for cancellation when a check is installed
    fn count_loop(&mut self) -> R<()> {
        if let Some(p) = &mut self.poll {
            return p.poll();
        }
        self.loop_counter -= 1;
        if self.loop_counter < 0 {
            return Err(Cause::new("painless_error", "The maximum number of statements that can be executed in a loop has been reached."));
        }
        Ok(())
    }

    fn truthy(&mut self, e: &E, locals: &mut Vec<Value>) -> R<bool> {
        Ok(matches!(self.eval(e, locals)?, Value::Bool(true)))
    }

    /// a loop body's flow: whether the loop goes on, or the flow it ends with
    fn loop_flow(flow: Flow) -> Option<Flow> {
        match flow {
            Flow::Normal | Flow::Continue => None,
            Flow::Break => Some(Flow::Normal),
            r @ Flow::Return(_) => Some(r),
        }
    }

    fn statement(&mut self, s: &S, locals: &mut Vec<Value>) -> R<Flow> {
        match s {
            S::Expr { expr, .. } => {
                self.eval(expr, locals)?;
                Ok(Flow::Normal)
            }
            S::Decl { slot, value, ty, .. } => {
                let v = match value {
                    Some(e) => self.eval(e, locals)?,
                    None => default_value(ty),
                };
                locals[*slot] = v;
                Ok(Flow::Normal)
            }
            // a catch takes the error its class covers (crate::exceptions):
            // the first that does, its variable the exception
            S::Try { body, catches, .. } => match self.block(body, locals) {
                Err(c) => {
                    for (class, slot, catch) in catches {
                        if let Some(e) = crate::exceptions::caught(&c, class) {
                            locals[*slot] = e;
                            return self.block(catch, locals);
                        }
                    }
                    Err(c)
                }
                flow => flow,
            },
            S::Throw { at, value } => {
                let thrown = self.eval(value, locals)?;
                self.at = match &thrown {
                    Value::Obj(crate::time::Obj::Exception(t)) => Some(t.at.unwrap_or(*at)),
                    _ => Some(*at),
                };
                Err(match &thrown {
                    Value::Obj(crate::time::Obj::Exception(t)) => crate::exceptions::thrown_cause(t),
                    // the JVM's athrow of a null (its helpful message names
                    // the null as Painless's bytecode has it)
                    _ => Cause::new("null_pointer_exception", "Cannot throw exception because \"null\" is null"),
                })
            }
            S::If { cond, then, otherwise, .. } => {
                if self.truthy(cond, locals)? {
                    self.block(then, locals)
                } else if let Some(o) = otherwise {
                    self.block(o, locals)
                } else {
                    Ok(Flow::Normal)
                }
            }
            S::While { cond, body, .. } => {
                while self.truthy(cond, locals)? {
                    self.count_loop()?;
                    if let Some(f) = Self::loop_flow(self.block(body, locals)?) {
                        return Ok(f);
                    }
                }
                Ok(Flow::Normal)
            }
            S::Do { body, cond, .. } => {
                loop {
                    self.count_loop()?;
                    if let Some(f) = Self::loop_flow(self.block(body, locals)?) {
                        return Ok(f);
                    }
                    if !self.truthy(cond, locals)? {
                        return Ok(Flow::Normal);
                    }
                }
            }
            S::For { init, cond, after, body, .. } => {
                if let Some(i) = init {
                    self.statement(i, locals)?;
                }
                loop {
                    if let Some(c) = cond {
                        if !self.truthy(c, locals)? {
                            return Ok(Flow::Normal);
                        }
                    }
                    self.count_loop()?;
                    if let Some(f) = Self::loop_flow(self.block(body, locals)?) {
                        return Ok(f);
                    }
                    if let Some(a) = after {
                        self.eval(a, locals)?;
                    }
                }
            }
            S::Each { slot, ty, iterable, body, .. } => {
                let it = self.eval(iterable, locals)?;
                let mut walk = self.walk(&it)?;
                // the iterator's calls are where the iterable left the
                // location (a local's read sets none)
                let at = self.at;
                loop {
                    let item = match walk.step() {
                        Ok(Some(item)) => item,
                        Ok(None) => return Ok(Flow::Normal),
                        Err(e) => {
                            self.at = at;
                            return Err(e);
                        }
                    };
                    self.count_loop()?;
                    locals[*slot] = value::cast(item, ty, false)?;
                    if let Some(f) = Self::loop_flow(self.block(body, locals)?) {
                        return Ok(f);
                    }
                }
            }
            S::Return { value, .. } => Ok(Flow::Return(match value {
                Some(e) => self.eval(e, locals)?,
                None => Value::Null,
            })),
            S::Break => Ok(Flow::Break),
            S::Continue => Ok(Flow::Continue),
        }
    }

    /// How a for-each loop walks a value: a list, an array and a map's
    /// view live (iterator.rs), a write field through its iterator, any
    /// other Iterable through the elements it has when the loop starts
    pub(crate) fn walk(&mut self, v: &Value) -> R<crate::iterator::Walk> {
        use crate::iterator::Walk;
        Ok(match v {
            Value::List(l) => Walk::list(l.clone()),
            Value::PrimArray(_, a) | Value::RefArray(_, a) => Walk::Array { array: a.clone(), cursor: 0 },
            Value::View(view, m) => Walk::view(*view, m.clone()),
            Value::Obj(crate::time::Obj::WriteField(f)) => match f.current() {
                Some(Value::List(l)) => Walk::list(l),
                Some(v) => Walk::Items(vec![v].into_iter()),
                None => Walk::Items(Vec::new().into_iter()),
            },
            Value::Obj(crate::time::Obj::NestedDocs(d)) => crate::write_field::docs_walker(d),
            _ => Walk::Items(self.iterate(v)?.into_iter()),
        })
    }

    /// Def.lookupIterator: an Iterable's elements
    pub(crate) fn iterate(&mut self, v: &Value) -> R<Vec<Value>> {
        match v {
            Value::Null => Err(npe("Iterable.iterator()", "value")),
            Value::List(l) | Value::PrimArray(_, l) | Value::RefArray(_, l) => Ok(l.borrow().clone()),
            Value::View(..) => Ok(v.view_items()),
            // a write script's field: its values; docs(): its documents
            Value::Obj(crate::time::Obj::WriteField(f)) => Ok(f.values()),
            Value::Obj(crate::time::Obj::NestedDocs(d)) => crate::write_field::docs_items(d),
            Value::Host(h) if h.is_list() => {
                let size = self.invoke(v, "size", &[])?.as_i32().unwrap_or(0);
                (0..size).map(|i| self.invoke(v, "get", &[Value::Int(i)])).collect()
            }
            // another Iterable of the host (a Field): its elements, as
            // its iterator gives them
            Value::Host(h) => match self.bindings.host_call(h.handle(), "[iterator]", &[]) {
                Some(Ok(Value::List(l))) => Ok(l.borrow().clone()),
                Some(Ok(other)) => Err(illegal(format!("Cannot iterate over [{}]", other.class_name()))),
                Some(Err(e)) => Err(e),
                None => Err(illegal(format!("Cannot iterate over [{}]", v.class_name()))),
            },
            other => Err(illegal(format!("Cannot iterate over [{}]", other.class_name()))),
        }
    }

    fn eval_all(&mut self, es: &[E], locals: &mut Vec<Value>) -> R<Vec<Value>> {
        es.iter().map(|e| self.eval(e, locals)).collect()
    }

    pub(crate) fn eval(&mut self, e: &E, locals: &mut Vec<Value>) -> R<Value> {
        match e {
            E::Const(c) => Ok(c.value()),
            E::Local(slot) => Ok(locals[*slot].clone()),
            E::Global(i) => Ok(self.globals.get(*i).cloned().unwrap_or(Value::Null)),
            E::Cast { at, expr, to, explicit } => {
                self.at = Some(*at);
                let v = self.eval(expr, locals)?;
                value::cast(v, to, *explicit)
            }
            E::Binary { at, op, left, right, promoted } => {
                self.at = Some(*at);
                let l = self.eval(left, locals)?;
                let r = self.eval(right, locals)?;
                value::binary(*op, &l, &r, *promoted)
            }
            E::Concat { at, left, right } => {
                self.at = Some(*at);
                let l = self.eval(left, locals)?;
                let r = self.eval(right, locals)?;
                Ok(Value::str(&(l.to_java_string() + &r.to_java_string())))
            }
            E::Comp { at, op, left, right, kind } => {
                self.at = Some(*at);
                let l = self.eval(left, locals)?;
                let r = self.eval(right, locals)?;
                Ok(Value::Bool(comparison(*op, &l, &r, *kind)?))
            }
            E::And { at, left, right } => {
                self.at = Some(*at);
                Ok(Value::Bool(self.truthy(left, locals)? && self.truthy(right, locals)?))
            }
            E::Or { at, left, right } => {
                self.at = Some(*at);
                Ok(Value::Bool(self.truthy(left, locals)? || self.truthy(right, locals)?))
            }
            E::Not { expr, .. } => Ok(Value::Bool(!self.truthy(expr, locals)?)),
            E::Neg { expr, promoted, .. } => {
                let v = self.eval(expr, locals)?;
                unary(Op::Sub, &v, *promoted)
            }
            E::BwNot { expr, promoted, .. } => {
                let v = self.eval(expr, locals)?;
                unary(Op::BwNot, &v, *promoted)
            }
            E::Plus { expr, promoted, .. } => {
                let v = self.eval(expr, locals)?;
                unary(Op::Add, &v, *promoted)
            }
            E::Conditional { at, cond, then, otherwise } => {
                self.at = Some(*at);
                if self.truthy(cond, locals)? {
                    self.eval(then, locals)
                } else {
                    self.eval(otherwise, locals)
                }
            }
            // the pattern pushed first, then the text (the call's position
            // the last its operands wrote)
            E::RegexOp { find, text, pattern, .. } => {
                let p = self.eval(pattern, locals)?;
                let t = self.eval(text, locals)?;
                crate::regex::operator(&p, &t, *find)
            }
            E::Elvis { at, left, right } => {
                self.at = Some(*at);
                let l = self.eval(left, locals)?;
                if l.is_null() {
                    self.eval(right, locals)
                } else {
                    Ok(l)
                }
            }
            E::ListInit { at, values } => {
                self.at = Some(*at);
                Ok(Value::list(self.eval_all(values, locals)?))
            }
            E::NewRefArray { at, class, len } => {
                let len = self.eval(len, locals)?.as_i32().unwrap_or(0);
                self.at = Some(*at);
                if len < 0 {
                    return Err(Cause::new("negative_array_size_exception", len.to_string()));
                }
                Ok(Value::RefArray(std::rc::Rc::from(&**class), std::rc::Rc::new(std::cell::RefCell::new(vec![Value::Null; len as usize]))))
            }
            E::RefArrayInit { at, class, values } => {
                let items = self.eval_all(values, locals)?;
                self.at = Some(*at);
                Ok(Value::RefArray(std::rc::Rc::from(&**class), std::rc::Rc::new(std::cell::RefCell::new(items))))
            }
            E::NewArray { at, component, len } => {
                let len = self.eval(len, locals)?.as_i32().unwrap_or(0);
                self.at = Some(*at);
                if len < 0 {
                    return Err(Cause::new("negative_array_size_exception", len.to_string()));
                }
                let items = vec![default_value(&Ty::Prim(*component)); len as usize];
                Ok(Value::PrimArray(*component, std::rc::Rc::new(std::cell::RefCell::new(items))))
            }
            E::ArrayInit { at, component, values } => {
                let items = self.eval_all(values, locals)?;
                self.at = Some(*at);
                Ok(Value::PrimArray(*component, std::rc::Rc::new(std::cell::RefCell::new(items))))
            }
            E::MapInit { at, keys, values } => {
                self.at = Some(*at);
                let map = Value::map(Vec::new());
                for (k, v) in keys.iter().zip(values.iter()) {
                    let k = self.eval(k, locals)?;
                    let v = self.eval(v, locals)?;
                    lookup::call_instance(&map, "put", &[k, v]).expect("Map.put")?;
                }
                Ok(map)
            }
            E::NewObj { at, class, args } => {
                self.at = Some(*at);
                let args = self.eval_all(args, locals)?;
                // a copy of a host map: the entries it iterates, which
                // the host gives as `[entries]`
                if let [Value::Host(h)] = args.as_slice() {
                    if h.is_map() {
                        if let Some(entries) = self.bindings.host_call(h.handle(), "[entries]", &[]) {
                            return lookup::construct(class, &[entries?]);
                        }
                    }
                }
                let mut made = lookup::construct(class, &args)?;
                if let Value::Obj(crate::time::Obj::Exception(t)) = &mut made {
                    if let Some(t) = std::rc::Rc::get_mut(t) {
                        t.at = Some(*at);
                    }
                }
                Ok(made)
            }
            E::Static { at, class, name, args } => {
                self.at = Some(*at);
                let mut args = self.eval_all(args, locals)?;
                if class == crate::collections::COLLECTIONS {
                    return self.collections_call(name, args);
                }
                // an Iterable argument is read through its iterator
                if (class.as_str(), name.as_str(), args.len()) == ("java.lang.String", "join", 2) && !args[1].is_null() {
                    args[1] = Value::list(self.iterate(&args[1])?);
                }
                lookup::call_static(class, name, &args)
            }
            E::Virtual { at, recv, name, args, null_safe, on_def } => {
                let r = self.eval(recv, locals)?;
                if r.is_null() && *null_safe {
                    return Ok(Value::Null);
                }
                self.at = Some(*at);
                // the arguments are pushed before the call throws on a
                // null receiver: the error is located at the last debug
                // line they wrote
                let args = self.eval_all(args, locals)?;
                if r.is_null() {
                    if *on_def {
                        return Err(null_def(name));
                    }
                    return Err(npe(&format!("Object.{name}()"), "value"));
                }
                // Pattern.asPredicate's Predicate
                if let (Value::Obj(crate::time::Obj::PatternPredicate(p)), "test", [a]) = (&r, name.as_str(), args.as_slice()) {
                    return crate::regex::predicate_test(p, a);
                }
                // a lambda's interface method: the lambda called, its
                // result as the method returns it
                if let Value::Lambda(l) = &r {
                    let method = l.interface.as_deref().and_then(lookup::functional_method);
                    if method.as_ref().is_some_and(|m| m.name == name) {
                        let ret = method.map(|m| m.ret).unwrap_or(Ty::Def);
                        let v = self.call_lambda(&r, args)?;
                        return match ret {
                            Ty::Void => Ok(Value::Null),
                            Ty::Prim(p) => crate::augmentation::functional_result(v, p),
                            _ => Ok(v),
                        };
                    }
                }
                // the stream API's objects, and the streams of the values
                // that make them
                // (one given a lambda links it first, below)
                if !args.iter().any(|a| matches!(a, Value::Lambda(_))) {
                    if let Some(v) = self.stream_virtual(&r, name, &args)? {
                        return Ok(v);
                    }
                }
                // a method given a lambda runs it here
                if args.iter().any(|a| matches!(a, Value::Lambda(_))) {
                    return self.call_functional(&r, name, args);
                }
                // List.sort(null): the elements' natural order
                if name == "sort" && args.len() == 1 && args[0].is_null() && matches!(r, Value::List(_)) {
                    return self.natural_sort(&r);
                }
                self.invoke(&r, name, &args)
            }
            E::Functional { at, recv, name, args, null_safe, class } => {
                let r = self.eval(recv, locals)?;
                if r.is_null() && *null_safe {
                    return Ok(Value::Null);
                }
                self.at = Some(*at);
                let args = self.eval_all(args, locals)?;
                if r.is_null() {
                    return Err(self.functional_null(class, name));
                }
                self.call_functional(&r, name, args)
            }
            E::Binding { at, index, args } => {
                self.at = Some(*at);
                let arity = self.bindings.constructor_arity(*index);
                if arity == 0 {
                    let args = self.eval_all(args, locals)?;
                    return self.bindings.call(*index, &args);
                }
                // a class binding: the instance is made (its arguments
                // evaluated) only while the call site's field is null,
                // before the method's arguments are; each argument
                // writes its own location over the call's
                if !self.bindings.bound(*at) {
                    let constructor = self.eval_all(&args[..arity], locals)?;
                    self.bindings.construct(*at, *index, &constructor)?;
                }
                let rest = self.eval_all(&args[arity..], locals)?;
                self.bindings.call_class(*at, *index, &rest)
            }
            E::Function { at, index, args } => {
                self.at = Some(*at);
                let args = self.eval_all(args, locals)?;
                self.call_function(*index, args)
            }
            E::DotDef { at, recv, name, null_safe } => {
                let r = self.eval(recv, locals)?;
                self.at = Some(*at);
                if r.is_null() && *null_safe {
                    return Ok(Value::Null);
                }
                self.getter(&r, name)
            }
            E::Brace { at, recv, index } => {
                let r = self.eval(recv, locals)?;
                self.at = Some(*at);
                let i = self.eval(index, locals)?;
                // the load writes its own location after the index's calls
                self.at = Some(*at);
                self.brace_load(&r, &i)
            }
            E::Lambda { at, id, function, captures, arity, interface } => {
                let captured = self.eval_all(captures, locals)?;
                // the lambda's capture writes the last debug line before
                // the call it is given: the call fails at the lambda
                self.at = Some(*at);
                Ok(Value::Lambda(std::rc::Rc::new(value::Lambda {
                    id: *id,
                    function: *function,
                    captured,
                    arity: *arity,
                    interface: interface.clone(),
                })))
            }
            E::Capture(i) => Ok(locals[self.capture_base + i].clone()),
            E::Instanceof { expr, class, .. } => {
                let v = self.eval(expr, locals)?;
                Ok(Value::Bool(match class {
                    Ty::Prim(p) => v.prim() == Some(*p),
                    Ty::Class(c) => v.instance_of(c),
                    _ => !v.is_null(),
                }))
            }
            E::Assign { at, target, value, op, store, read, post, store_at } => {
                self.assign(*at, target, value, op, store, *read, *post, *store_at, locals)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn assign(
        &mut self,
        at: usize,
        target: &Target,
        value: &E,
        op: &Option<(Op, Option<Prim>, bool)>,
        store: &Ty,
        read: bool,
        post: bool,
        store_at: Option<usize>,
        locals: &mut Vec<Value>,
    ) -> R<Value> {
        // the receiver and index first, then the value (Java's order)
        let (recv, index) = match target {
            Target::Local(_) | Target::Global(_) => (None, None),
            Target::DotDef(r, _) => (Some(self.eval(r, locals)?), None),
            Target::Brace(r, i) => {
                let r = self.eval(r, locals)?;
                (Some(r), Some(self.eval(i, locals)?))
            }
        };
        self.at = Some(at);
        let old = match (op, target) {
            (None, _) => None,
            (Some(_), Target::Local(slot)) => Some(locals[*slot].clone()),
            (Some(_), Target::Global(i)) => Some(self.globals.get(*i).cloned().unwrap_or(Value::Null)),
            (Some(_), Target::DotDef(_, name)) => Some(self.getter(recv.as_ref().expect("receiver"), name)?),
            (Some(_), Target::Brace(..)) => Some(self.brace_load(recv.as_ref().expect("receiver"), index.as_ref().expect("index"))?),
        };
        let rhs = self.eval(value, locals)?;
        let new = match (op, &old) {
            (Some((op, promoted, concat)), Some(old)) => {
                self.at = Some(at);
                let result = if *concat {
                    Value::str(&(old.to_java_string() + &rhs.to_java_string()))
                } else {
                    value::binary(*op, old, &rhs, *promoted)?
                };
                value::cast(result, store, true)?
            }
            _ => rhs,
        };
        if let Some(s) = store_at {
            self.at = Some(s);
        }
        match target {
            Target::Local(slot) => locals[*slot] = new.clone(),
            Target::Global(i) => {
                if let Some(g) = self.globals.get_mut(*i) {
                    *g = new.clone();
                }
            }
            Target::DotDef(_, name) => self.setter(recv.as_ref().expect("receiver"), name, new.clone())?,
            Target::Brace(..) => self.brace_store(recv.as_ref().expect("receiver"), index.as_ref().expect("index"), new.clone())?,
        }
        Ok(match (read, post) {
            (false, _) => Value::Null,
            (true, true) => old.unwrap_or(Value::Null),
            (true, false) => new,
        })
    }
}

impl Interp<'_> {
    /// A method of a value: a host object's through the bindings
    fn method(&self, r: &Value, name: &str, args: &[Value]) -> Option<R<Value>> {
        match r {
            Value::Host(h) => self.bindings.host_call(h.handle(), name, args),
            _ => lookup::call_instance(r, name, args),
        }
    }

    /// A method on a receiver (statically typed or def)
    fn invoke(&self, r: &Value, name: &str, args: &[Value]) -> R<Value> {
        match self.method(r, name, args) {
            Some(result) => result,
            None => match r {
                Value::Host(_) => Err(illegal(format!("dynamic method [{}, {name}/{}] not found", r.class_name(), args.len()))),
                _ if lookup::complete_class(&r.class_name()) => {
                    Err(illegal(format!("dynamic method [{}, {name}/{}] not found", r.class_name(), args.len())))
                }
                _ => Err(Cause::new(
                    "unsupported_operation_exception",
                    format!("dynamic method [{}, {name}/{}] is not supported yet", r.class_name(), args.len()),
                )),
            },
        }
    }

    /// Def.lookupGetter: getX / isX, then a Map's get, then a List's index
    /// (a null receiver fails DefBootstrap's null guard)
    fn getter(&self, r: &Value, name: &str) -> R<Value> {
        if r.is_null() {
            return Err(null_def(name));
        }
        // an array's length field
        if let Value::PrimArray(_, items) | Value::RefArray(_, items) = r {
            if name == "length" {
                return Ok(Value::Int(items.borrow().len() as i32));
            }
            return Err(illegal(format!("dynamic getter [{}, {name}] not found", r.class_name())));
        }
        let cap = capitalize(name);
        for g in [format!("get{cap}"), format!("is{cap}")] {
            if let Some(result) = self.method(r, &g, &[]) {
                return result;
            }
        }
        // a public field (BytesRef's)
        if let Value::Obj(crate::time::Obj::BytesRef(b)) = r {
            if let Some(v) = crate::nio::bytes_ref_field(b, name) {
                return Ok(v);
            }
        }
        if r.is_map() {
            return self.invoke(r, "get", &[Value::str(name)]);
        }
        if r.is_list() {
            let Ok(i) = name.parse::<i32>() else {
                return Err(illegal(format!("Illegal list shortcut value [{name}].")));
            };
            return self.invoke(r, "get", &[Value::Int(i)]);
        }
        Err(illegal(format!("dynamic getter [{}, {name}] not found", r.class_name())))
    }

    /// Def.lookupSetter: setX, then a Map's put, then a List's index
    fn setter(&self, r: &Value, name: &str, v: Value) -> R<()> {
        if r.is_null() {
            return Err(null_def(name));
        }
        if let Some(result) = self.method(r, &format!("set{}", capitalize(name)), std::slice::from_ref(&v)) {
            return result.map(|_| ());
        }
        if let Value::Obj(crate::time::Obj::BytesRef(b)) = r {
            if let Some(result) = crate::nio::set_bytes_ref_field(b, name, v.clone()) {
                return result;
            }
        }
        if r.is_map() {
            return self.invoke(r, "put", &[Value::str(name), v]).map(|_| ());
        }
        if r.is_list() {
            let Ok(i) = name.parse::<i32>() else {
                return Err(illegal(format!("Illegal list shortcut value [{name}].")));
            };
            return self.invoke(r, "set", &[Value::Int(i), v]).map(|_| ());
        }
        Err(illegal(format!("dynamic setter [{}, {name}] not found", r.class_name())))
    }

    /// a List index: negative counts from the end (Def's index normalization)
    fn list_index(&self, r: &Value, index: &Value) -> R<Value> {
        let i = match index {
            Value::Byte(_) | Value::Short(_) | Value::Char(_) | Value::Int(_) => index.as_i32().unwrap_or(0),
            other => {
                return Err(value::class_cast(format!(
                    "class {} cannot be cast to class java.lang.Number",
                    other.class_name()
                )))
            }
        };
        if i >= 0 {
            return Ok(Value::Int(i));
        }
        let size = self.invoke(r, "size", &[])?.as_i32().unwrap_or(0);
        Ok(Value::Int(i + size))
    }

    /// An array's element index: an int, a negative one counting from the
    /// end (Def.normalizeIndex), within bounds
    fn array_index(&self, len: usize, index: &Value) -> R<usize> {
        let i = match index {
            Value::Byte(_) | Value::Short(_) | Value::Char(_) | Value::Int(_) => index.as_i32().unwrap_or(0),
            other => {
                return Err(value::class_cast(format!("class {} cannot be cast to class java.lang.Number", other.class_name())))
            }
        };
        let normalized = if i < 0 { i as i64 + len as i64 } else { i as i64 };
        if normalized < 0 || normalized >= len as i64 {
            return Err(Cause::new("array_index_out_of_bounds_exception", format!("Index {normalized} out of bounds for length {len}")));
        }
        Ok(normalized as usize)
    }

    fn brace_load(&self, r: &Value, index: &Value) -> R<Value> {
        if r.is_null() {
            return Err(npe("Object.get(Object)", "value"));
        }
        if let Value::PrimArray(_, items) | Value::RefArray(_, items) = r {
            let items = items.borrow();
            let i = self.array_index(items.len(), index)?;
            return Ok(items[i].clone());
        }
        if r.is_map() {
            return self.invoke(r, "get", std::slice::from_ref(index));
        }
        if r.is_list() {
            let i = self.list_index(r, index)?;
            if let Value::Host(h) = r {
                if let Some(result) = self.bindings.host_call(h.handle(), "[get]", std::slice::from_ref(&i)) {
                    return result;
                }
            }
            return self.invoke(r, "get", &[i]);
        }
        Err(illegal(format!("Attempting to address a non-array-like type [{}] as an array.", r.class_name())))
    }

    fn brace_store(&self, r: &Value, index: &Value, v: Value) -> R<()> {
        if r.is_null() {
            return Err(npe("Object.put(Object, Object)", "value"));
        }
        if let Value::PrimArray(p, items) = r {
            let len = items.borrow().len();
            let i = self.array_index(len, index)?;
            // (the compiler cast a typed store; a def one converts here)
            let v = value::cast(v, &Ty::Prim(*p), false)?;
            items.borrow_mut()[i] = v;
            return Ok(());
        }
        if let Value::RefArray(class, items) = r {
            let len = items.borrow().len();
            let i = self.array_index(len, index)?;
            if !v.is_null() && !v.instance_of(class) {
                // the array's element setter adapted to the call site's
                // type: a primitive's cannot convert, a reference's cast fails
                return Err(match v.prim() {
                    // MethodType.toString names classes by their simple names
                    Some(p) => {
                        let simple = class.rsplit('.').next().unwrap_or(class);
                        Cause::new(
                            "wrong_method_type_exception",
                            format!("cannot convert MethodHandle({simple}[],int,{simple})void to (Object,int,{})void", p.name()),
                        )
                    }
                    None => value::class_cast(format!("Cannot cast {} to {class}", v.class_name())),
                });
            }
            items.borrow_mut()[i] = v;
            return Ok(());
        }
        if r.is_map() {
            return self.invoke(r, "put", &[index.clone(), v]).map(|_| ());
        }
        if r.is_list() {
            let i = self.list_index(r, index)?;
            return self.invoke(r, "set", &[i, v]).map(|_| ());
        }
        Err(illegal(format!("Attempting to address a non-array-like type [{}] as an array.", r.class_name())))
    }
}

fn capitalize(name: &str) -> String {
    let mut c = name.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// -, ~ and + of one operand (DefMath.neg/not/plus when def)
pub(crate) fn unary(op: Op, v: &Value, promoted: Option<Prim>) -> R<Value> {
    let p = match promoted {
        Some(p) => p,
        None => match v.prim() {
            Some(Prim::Double) if op != Op::BwNot => Prim::Double,
            Some(Prim::Float) if op != Op::BwNot => Prim::Float,
            Some(Prim::Long) => Prim::Long,
            Some(Prim::Byte | Prim::Short | Prim::Char | Prim::Int) => Prim::Int,
            _ => {
                return Err(value::class_cast(format!("Cannot apply [{}] operation to type [{}].", op.symbol(), v.class_name())));
            }
        },
    };
    Ok(match (op, p) {
        (Op::Sub, Prim::Double) => Value::Double(-v.as_f64().unwrap_or(0.0)),
        (Op::Sub, Prim::Float) => Value::Float(-v.as_f32().unwrap_or(0.0)),
        (Op::Sub, Prim::Long) => Value::Long(v.as_i64().unwrap_or(0).wrapping_neg()),
        (Op::Sub, _) => Value::Int(v.as_i32().unwrap_or(0).wrapping_neg()),
        (Op::BwNot, Prim::Long) => Value::Long(!v.as_i64().unwrap_or(0)),
        (Op::BwNot, _) => Value::Int(!v.as_i32().unwrap_or(0)),
        (_, p) => value::convert_prim(v, p),
    })
}

pub(crate) fn comparison(op: Op, l: &Value, r: &Value, kind: CompKind) -> R<bool> {
    let negate = matches!(op, Op::Ne | Op::Ner);
    let eq = match (op, kind) {
        (Op::Lt | Op::Lte | Op::Gt | Op::Gte, CompKind::Prim(p)) => return value::compare(op, l, r, Some(p)),
        (Op::Lt | Op::Lte | Op::Gt | Op::Gte, _) => return value::compare(op, l, r, None),
        (_, CompKind::Prim(Prim::Double)) => l.as_f64() == r.as_f64(),
        (_, CompKind::Prim(Prim::Float)) => l.as_f32() == r.as_f32(),
        (_, CompKind::Prim(Prim::Long)) => l.as_i64() == r.as_i64(),
        (_, CompKind::Prim(_)) => l.as_i32() == r.as_i32(),
        (_, CompKind::Bool) => matches!((l, r), (Value::Bool(a), Value::Bool(b)) if a == b),
        (Op::Eqr | Op::Ner, _) => l.same(r),
        (_, CompKind::Object) => {
            if l.is_null() {
                r.is_null()
            } else {
                l.java_equals(r)
            }
        }
        (_, CompKind::Def) => value::def_eq(l, r),
        (_, CompKind::Reference) => l.same(r),
    };
    Ok(eq != negate)
}

/// DefBootstrap.PIC.checkNull: a def call, load or store on a null receiver
fn null_def(name: &str) -> Cause {
    Cause::new("null_pointer_exception", format!("cannot access method/field [{name}] from a null def reference"))
}
