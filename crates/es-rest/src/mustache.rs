// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (the tag syntax of the Mustache manual, mustache(5); the
// behaviour of the template engine Elasticsearch embeds, as a reference
// node renders templates, is recorded in specs/mustache/behavior.md)
//
// A Mustache template engine. compile() turns a template into nodes: text,
// variables ({{name}} escaped, {{{name}}} and {{&name}} as they are),
// sections ({{#name}}...{{/name}}), inverted sections ({{^name}}...) and
// blocks ({{$name}}...); comments ({{! ...}}), pragmas ({{% ...}}) and
// delimiter changes ({{=<% %>=}}) shape the parse and leave nothing behind.
// A hook may take a section over as an extension node of the caller's
// (the functions of Elasticsearch's factory). render() walks the nodes
// over a context stack of the caller's values, through the Model trait:
// how a name is looked up, what a value means to a section, how it is
// written.
//
// The white space around section tags follows the reference engine
// (behavior.md, "Lines and white space"), not the manual's standalone
// lines: each section body is parsed as a level of its own, and a level
// drops a newline, and the white space before a tag, by what its current
// line has held so far.

use es_index::errors::EsException;

/// A piece of a compiled template.
#[derive(Debug, Clone)]
pub enum Node<E> {
    Text(String),
    /// a variable tag
    Var { name: String, escaped: bool, line: usize },
    /// a section, or an inverted section
    Section { name: String, inverted: bool, children: Vec<Node<E>>, line: usize },
    /// a block ({{$name}}): its content, rendered in place
    Block(Vec<Node<E>>),
    /// a section the compile hook took over
    Ext(E),
}

/// Why a template does not compile.
#[derive(Debug, Clone, PartialEq)]
pub enum CompileError {
    /// the engine's own exception: its message
    Mustache(String),
    /// the engine's exception for a template it cannot find (a parent
    /// template's): its message
    NotFound(String),
    /// a Java exception out of the engine's parser: its type and message
    Java { error_type: &'static str, reason: String },
    /// a construct the reference engine accepts that is not modelled here
    NotSupported(String),
}

/// What compile's hook answers for a section: the extension node that
/// replaces it, or its children given back; an error is the engine's
/// exception message.
pub type HookResult<E> = Result<Result<E, Vec<Node<E>>>, String>;

/// compile's hook: a section's name, its children and the line of its tag.
pub type Hook<'h, E> = dyn FnMut(&str, Vec<Node<E>>, usize) -> HookResult<E> + 'h;

/// The kind of a tag, by its sigil.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Escaped,
    Unescaped,
    Section,
    Inverted,
    Block,
    Close,
    Comment,
    Pragma,
    Partial,
    Parent,
    NotEmpty,
    Delimiters,
}

fn push_text<E>(nodes: &mut Vec<Node<E>>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Node::Text(t)) = nodes.last_mut() {
        t.push_str(text);
    } else {
        nodes.push(Node::Text(text.to_string()));
    }
}

/// The text a level held back, kept.
fn flush<E>(nodes: &mut Vec<Node<E>>, out: &mut String) {
    push_text(nodes, out);
    out.clear();
}

/// A section being parsed: its name and the line of its tag.
struct Open<'s> {
    name: &'s str,
    line: usize,
}

struct Parser<'s, 'h, E> {
    src: &'s str,
    pos: usize,
    /// the line the reader is on, from 1
    line: usize,
    /// where the current line starts
    line_start: usize,
    otag: String,
    ctag: String,
    file: &'s str,
    hook: &'h mut Hook<'h, E>,
}

impl<'s, 'h, E> Parser<'s, 'h, E> {
    fn mustache(&self, message: impl std::fmt::Display) -> CompileError {
        CompileError::Mustache(format!("{message} @[{}:{}]", self.file, self.line))
    }

    /// Moves `len` bytes on, counting the lines passed.
    fn advance(&mut self, len: usize) {
        let text = &self.src[self.pos..self.pos + len];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                self.line += 1;
                self.line_start = self.pos + i + 1;
            }
        }
        self.pos += len;
    }

    /// One level: the template, or the body of a section up to its close
    /// tag. `start_of_line`: the level begins where its line does, as
    /// far as white space goes.
    fn level(&mut self, open: Option<Open<'s>>, start_of_line: bool) -> Result<Vec<Node<E>>, CompileError> {
        let mut nodes = Vec::new();
        let mut out = String::new();
        // the text of the current line is white space only
        let mut only_ws = true;
        // the current line holds a section tag (a section's body starts on
        // the line of its tag)
        let mut iterable = open.is_some();
        let mut sol = start_of_line;
        loop {
            if self.pos >= self.src.len() {
                if let Some(open) = open {
                    return Err(CompileError::Mustache(format!("Failed to close '{}' tag @[{}:{}]", open.name, self.file, open.line)));
                }
                flush(&mut nodes, &mut out);
                return Ok(nodes);
            }
            if !self.src[self.pos..].starts_with(self.otag.as_str()) {
                let c = self.src[self.pos..].chars().next().expect("a character");
                self.advance(c.len_utf8());
                if c == '\n' {
                    let cr = out.ends_with('\r');
                    if cr {
                        out.pop();
                    }
                    if !iterable || !only_ws {
                        out.push_str(if cr { "\r\n" } else { "\n" });
                    }
                    flush(&mut nodes, &mut out);
                    iterable = false;
                    only_ws = true;
                    sol = true;
                } else {
                    only_ws &= matches!(c, ' ' | '\t' | '\r');
                    out.push(c);
                }
                continue;
            }
            let tag_start = self.pos;
            let line = self.line;
            let (kind, name) = self.read_tag()?;
            match kind {
                Kind::Escaped | Kind::Unescaped => {
                    flush(&mut nodes, &mut out);
                    nodes.push(Node::Var { name: name.to_string(), escaped: kind == Kind::Escaped, line });
                    sol = false;
                }
                Kind::Section | Kind::Inverted | Kind::Block => {
                    sol = sol && only_ws;
                    let before = self.line;
                    let children = self.level(Some(Open { name, line }), sol)?;
                    let lines = self.line - before;
                    if !only_ws || lines == 0 {
                        flush(&mut nodes, &mut out);
                    } else {
                        out.clear();
                    }
                    let node = match kind {
                        Kind::Inverted => Node::Section { name: name.to_string(), inverted: true, children, line },
                        Kind::Block => Node::Block(children),
                        _ => match (self.hook)(name, children, line).map_err(CompileError::Mustache)? {
                            Ok(ext) => Node::Ext(ext),
                            Err(children) => Node::Section { name: name.to_string(), inverted: false, children, line },
                        },
                    };
                    nodes.push(node);
                    iterable = lines != 0;
                }
                Kind::Close => {
                    if !sol || !only_ws {
                        flush(&mut nodes, &mut out);
                    }
                    let opened = open.as_ref().map_or("null", |o| o.name);
                    if opened != name {
                        return Err(self.mustache(format!("Mismatched start/end tags: {opened} != {name} in {}:{}", self.file, self.line)));
                    }
                    return Ok(nodes);
                }
                Kind::Comment | Kind::Pragma | Kind::Delimiters => {}
                Kind::Partial => {
                    if let Some(dynamic) = name.strip_prefix('*') {
                        return Err(CompileError::NotSupported(format!("the dynamic partial tag [{}] is not supported", dynamic.trim())));
                    }
                    return Err(CompileError::Mustache(format!("Cannot expand '{name}' because partial templates are not supported")));
                }
                Kind::Parent => return Err(CompileError::NotFound(format!("Template {name} not found"))),
                Kind::NotEmpty => {
                    let tag = &self.src[tag_start..self.pos];
                    return Err(CompileError::NotSupported(format!("the mustache tag [{tag}] (a not-empty section) is not supported")));
                }
            }
        }
    }

    /// Reads the tag at the reader (which is at the opening delimiter):
    /// its kind and name; a delimiter change takes effect.
    fn read_tag(&mut self) -> Result<(Kind, &'s str), CompileError> {
        let src = self.src;
        let after_open = self.pos + self.otag.len();
        if self.otag == "{{" && src[after_open..].starts_with('{') {
            return self.read_triple(after_open + 1);
        }
        // a delimiter tag runs to `=` and the closing delimiter
        let is_delimiters = src[after_open..].starts_with('=');
        let close = if is_delimiters { format!("={}", self.ctag) } else { self.ctag.clone() };
        let raw = match src[after_open + usize::from(is_delimiters)..].find(close.as_str()) {
            Some(len) => {
                let len = len + usize::from(is_delimiters);
                self.advance(self.otag.len() + len + close.len());
                &src[after_open..after_open + len]
            }
            // a tag left open runs to the end of the template, when a sigil
            // starts it; a variable's is improperly closed
            None if src[after_open..].starts_with(['&', '#', '^', '$', '/', '!', '%', '>', '<', '?', '=']) => {
                self.advance(src.len() - self.pos);
                &src[after_open..]
            }
            None => return Err(self.mustache("Improperly closed variable")),
        };
        if raw.is_empty() {
            return Err(self.mustache("Empty mustache"));
        }
        let content = raw.trim();
        if content.starts_with('{') {
            // a triple tag between other delimiters: the braces are its
            // first and last characters
            if self.ctag.len() < 2 {
                let n = self.ctag.len();
                return Err(CompileError::Java {
                    error_type: "string_index_out_of_bounds_exception",
                    reason: format!("Index {n} out of bounds for length {n}"),
                });
            }
            let inner = if content.len() >= 2 { &content[1..content.len() - 1] } else { "" };
            return Ok((Kind::Unescaped, inner.trim()));
        }
        let mut chars = content.chars();
        let kind = match chars.next() {
            Some('&') => Kind::Unescaped,
            Some('#') => Kind::Section,
            Some('^') => Kind::Inverted,
            Some('$') => Kind::Block,
            Some('/') => Kind::Close,
            Some('!') => Kind::Comment,
            Some('%') => Kind::Pragma,
            Some('>') => Kind::Partial,
            Some('<') => Kind::Parent,
            Some('?') => Kind::NotEmpty,
            Some('=') => Kind::Delimiters,
            _ => return Ok((Kind::Escaped, content)),
        };
        let name = chars.as_str().trim();
        if kind == Kind::Delimiters {
            let spec = name.strip_suffix('=').unwrap_or(name).trim();
            let parts: Vec<&str> = spec.split_whitespace().collect();
            let [o, c] = parts[..] else {
                return Err(self.mustache(format!("Invalid delimiter string: {spec}")));
            };
            self.otag = o.to_string();
            self.ctag = c.to_string();
        }
        Ok((kind, name))
    }

    /// {{{name}}}: the name runs to the first `}}`, which a `}` must
    /// follow.
    fn read_triple(&mut self, from: usize) -> Result<(Kind, &'s str), CompileError> {
        let src = self.src;
        let (name, end) = match src[from..].find("}}") {
            Some(len) => {
                let end = from + len + 2;
                if src[end..].starts_with('}') {
                    self.advance(end + 1 - self.pos);
                    return Ok((Kind::Unescaped, src[from..from + len].trim()));
                }
                (&src[from..from + len], end)
            }
            // a `}` that might have begun the closing braces is not
            // counted as read
            None => (&src[from..], if src.ends_with('}') { src.len() - 1 } else { src.len() }),
        };
        self.advance(end - self.pos);
        // the column the reader reached on its line
        let column = src[self.line_start..end].chars().count();
        Err(self.mustache(format!("Improperly closed variable: {} in {}:{}@{column}", name.trim(), self.file, self.line)))
    }
}

/// compile(): the nodes of `source`; `file` names the template in the
/// engine's messages.
pub fn compile<'h, E>(source: &str, file: &str, hook: &'h mut Hook<'h, E>) -> Result<Vec<Node<E>>, CompileError> {
    let mut parser = Parser { src: source, pos: 0, line: 1, line_start: 0, otag: "{{".into(), ctag: "}}".into(), file, hook };
    parser.level(None, true)
}

/// What a value means to a section over it.
pub enum Shape<V> {
    /// the section renders nothing (an inverted one renders once)
    Falsy,
    /// the section renders once, the value pushed on the context stack
    Once,
    /// the section renders once for each of these, each pushed in turn
    Each(Vec<V>),
}

/// The caller's side of rendering.
pub trait Model<E> {
    type V: Clone;
    /// The value of a name over the context stack (innermost last); None
    /// for a missing or null value. `variable` is true for a variable tag
    /// (false for a section's name); `line` is the tag's.
    fn get(&self, scopes: &[Self::V], name: &str, variable: bool, line: usize) -> Result<Option<Self::V>, EsException>;
    /// What a section does over a value.
    fn shape(&self, value: &Self::V) -> Shape<Self::V>;
    /// Write a variable's value, escaped or as it is.
    fn write(&self, value: &Self::V, escaped: bool, out: &mut String) -> Result<(), EsException>;
    /// Render an extension node.
    fn ext(&self, ext: &E, scopes: &mut Vec<Self::V>, out: &mut String) -> Result<(), EsException>;
    /// Checked after every write: the output's size limit.
    fn check(&self, out: &str) -> Result<(), EsException>;
}

/// render(): the nodes over the context stack, appended to `out`.
pub fn render<E, M: Model<E>>(nodes: &[Node<E>], model: &M, scopes: &mut Vec<M::V>, out: &mut String) -> Result<(), EsException> {
    for node in nodes {
        match node {
            Node::Text(t) => out.push_str(t),
            Node::Var { name, escaped, line, .. } => {
                if let Some(v) = model.get(scopes, name, true, *line)? {
                    model.write(&v, *escaped, out)?;
                }
            }
            Node::Section { name, inverted, children, line } => {
                let shape = match model.get(scopes, name, false, *line)? {
                    None => Shape::Falsy,
                    Some(v) => match model.shape(&v) {
                        Shape::Once => {
                            if !*inverted {
                                scopes.push(v);
                                let r = render(children, model, scopes, out);
                                scopes.pop();
                                r?;
                            }
                            continue;
                        }
                        other => other,
                    },
                };
                match (shape, *inverted) {
                    (Shape::Falsy, true) => render(children, model, scopes, out)?,
                    (Shape::Each(items), false) => {
                        for item in items {
                            scopes.push(item);
                            let r = render(children, model, scopes, out);
                            scopes.pop();
                            r?;
                        }
                    }
                    _ => {}
                }
            }
            Node::Block(children) => render(children, model, scopes, out)?,
            Node::Ext(e) => model.ext(e, scopes, out)?,
        }
        model.check(out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(source: &str) -> Result<Vec<Node<()>>, CompileError> {
        compile(source, "t", &mut |_, children, _| Ok(Err(children)))
    }

    /// The text a template keeps when each section renders its body once
    /// and each variable renders `<name>`.
    fn kept(source: &str) -> String {
        fn walk(nodes: &[Node<()>], out: &mut String) {
            for n in nodes {
                match n {
                    Node::Text(t) => out.push_str(t),
                    Node::Var { name, .. } => out.push_str(&format!("<{name}>")),
                    Node::Section { children, .. } | Node::Block(children) => walk(children, out),
                    Node::Ext(()) => {}
                }
            }
        }
        let mut out = String::new();
        walk(&plain(source).unwrap(), &mut out);
        out
    }

    #[test]
    fn tags() {
        let nodes = plain("a {{x}} b {{{ y.z }}}{{& w}}{{! c }}{{#s}}in{{/s}}").unwrap();
        assert_eq!(nodes.len(), 6);
        assert!(matches!(&nodes[1], Node::Var { name, escaped: true, .. } if name == "x"));
        assert!(matches!(&nodes[3], Node::Var { name, escaped: false, .. } if name == "y.z"));
        assert!(matches!(&nodes[4], Node::Var { name, escaped: false, .. } if name == "w"));
        assert!(matches!(&nodes[5], Node::Section { name, inverted: false, children, .. } if name == "s" && children.len() == 1));
        assert!(matches!(&plain("{{ #t }}x{{ / t }}").unwrap()[0], Node::Section { name, .. } if name == "t"));
    }

    #[test]
    fn delimiters() {
        assert!(matches!(&plain("{{={{ }}=}}{{s}}").unwrap()[0], Node::Var { name, .. } if name == "s"));
        assert!(matches!(&plain("{{&s").unwrap()[0], Node::Var { name, .. } if name == "s"));
        assert!(plain("{{=<% %>}}<%s%>").unwrap().is_empty());
        let nodes = plain("{{=<% %>=}}<%x%>{{y}}<%{z}%>").unwrap();
        assert!(matches!(&nodes[0], Node::Var { name, .. } if name == "x"));
        assert!(matches!(&nodes[1], Node::Text(t) if t == "{{y}}"));
        assert!(matches!(&nodes[2], Node::Var { name, escaped: false, .. } if name == "z"));
    }

    /// behavior.md's examples of lines and white space
    #[test]
    fn lines_and_white_space() {
        for (source, expected) in [
            ("x\n{{#t}}\ny\n{{/t}}\nz", "x\ny\nz"),
            (" {{#t}} \nA\n {{/t}} \n", " A\n "),
            ("a {{#t}}\nb{{/t}}", "a b"),
            ("{{#t}}x\n{{/t}}", "x\n"),
            ("{{=<% %>=}}\n<%s%>", "\n<s>"),
            ("{{#t}}  \t\n{{/t}}", "  \t"),
            ("{{#t}}\n\n{{/t}}", "\n"),
            ("{{#t}}\r{{/t}}", ""),
            ("{{#t}}\nA{{/t}}\n", "A"),
            ("{{#t}}A{{/t}} \nB", "A \nB"),
            ("{{^f}} \n{{/f}}", " "),
            ("x\n  {{! c }}  \nz", "x\n    \nz"),
            ("a\r\n{{#t}}\r\nb\r\n{{/t}}\r\n", "a\r\nb\r\n"),
            ("{{#t}}  {{/t}}", ""),
            ("x{{#t}}  {{/t}}", "x  "),
            ("{{#t}} {{s}} {{/t}}", " <s> "),
            ("a\n  {{#t}}\n  b\n  {{/t}}\n  c", "a\n  b\n  c"),
            ("  {{#t}}b{{/t}}\n", "  b\n"),
            ("  {{#t}}\nb{{/t}}  \nc", "b  c"),
            ("{{#t}}{{#t}}\nx\n{{/t}}\n{{/t}}\n", "x\n"),
            ("\t{{#t}}\t\nx\n\t{{/t}}\t\ny", "\tx\n\ty"),
            ("{{#t}}x{{/t}}\n{{#t}}y{{/t}}\n", "x\ny\n"),
            ("{{s}} {{#t}}\nx\n{{/t}}\n", "<s>x\n"),
            ("{{#t}} \n{{s}}\n{{/t}}", " <s>\n"),
            ("{{#t}}\n{{! c }}\n{{/t}}", "\n"),
        ] {
            assert_eq!(kept(source), expected, "{source:?}");
        }
    }

    #[test]
    fn errors() {
        let m = |s: &str| match plain(s) {
            Err(CompileError::Mustache(m)) => m,
            other => panic!("{s:?}: {other:?}"),
        };
        assert_eq!(m("a\n{{s\nb"), "Improperly closed variable @[t:2]");
        assert_eq!(m("{{{s}}x"), "Improperly closed variable: s in t:1@6 @[t:1]");
        assert_eq!(m("a\nb{{{s}}x"), "Improperly closed variable: s in t:2@7 @[t:2]");
        assert_eq!(m("{{{s}"), "Improperly closed variable: s} in t:1@4 @[t:1]");
        assert_eq!(m("{{{s"), "Improperly closed variable: s in t:1@4 @[t:1]");
        assert_eq!(m("a\n\n{{#s}}x"), "Failed to close 's' tag @[t:3]");
        assert_eq!(m("{{#s}}\n\nx"), "Failed to close 's' tag @[t:1]");
        assert_eq!(m("{{#t}}\n\n{{/u}}"), "Mismatched start/end tags: t != u in t:3 @[t:3]");
        assert_eq!(m("\n\n{{/s}}"), "Mismatched start/end tags: null != s in t:3 @[t:3]");
        assert_eq!(m("{{>p}}"), "Cannot expand 'p' because partial templates are not supported");
        assert_eq!(plain("{{<p}}x{{/p}}").unwrap_err(), CompileError::NotFound("Template p not found".into()));
        assert_eq!(m("{{#s"), "Failed to close 's' tag @[t:1]");
        assert_eq!(m("{{=a=}}"), "Invalid delimiter string: a @[t:1]");
        assert_eq!(m("{{}}"), "Empty mustache @[t:1]");
        assert!(matches!(plain("{{=| |=}}|{s}|"), Err(CompileError::Java { .. })));
    }
}
