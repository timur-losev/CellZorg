#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Translates the Snowball stemmers Lucene carries (the Java output of
# Snowball 2.2.0) from the pinned mirror:
#   sources/lucene-10.5.2/lucene/analysis/common/src/java/org/tartarus/snowball/ext/*Stemmer.java
# into Rust, one file per stemmer under
#   crates/core-analysis-lucene/src/snowball/ext/
# plus ext/mod.rs, which stems a word by the stemmer's class name. The
# generated Java uses a small fixed vocabulary (labeled blocks and loops,
# switch over among results, int cursor arithmetic, the SnowballProgram
# operations); it is parsed into statements and written out one for one,
# every loop and switch labeled so each Java break and continue names its
# target. Strings become their UTF-16 units, as the Java program reads them.
#
# Usage: python -I tools/gen_snowball.py [repo-root]

import re
import sys
from pathlib import Path

ROOT = Path(sys.argv[1] if len(sys.argv) > 1 else '.')
SRC = ROOT / 'sources/lucene-10.5.2/lucene/analysis/common/src/java/org/tartarus/snowball/ext'
OUT = ROOT / 'crates/core-analysis-lucene/src/snowball/ext'
SRC_REL = 'lucene/analysis/common/src/java/org/tartarus/snowball/ext'

PROGRAM_FIELDS = {'cursor', 'limit', 'limit_backward', 'bra', 'ket'}
PROGRAM_CALLS = {'in_grouping', 'in_grouping_b', 'out_grouping', 'out_grouping_b', 'eq_s', 'eq_s_b',
                 'slice_from', 'slice_del', 'insert', 'slice_to'}

TOKEN = re.compile(r'''
    (?P<ws>\s+)
  | (?P<str>"(?:[^"\\]|\\.)*")
  | (?P<num>\d+)
  | (?P<id>[A-Za-z_][A-Za-z_0-9.]*)
  | (?P<op>==|!=|<=|>=|&&|\|\||\+\+|--|\+=|-=|<<|>>|[-+*/%<>=!&|^~?:;,(){}\[\]])
''', re.X)


def tokenize(src):
    out = []
    pos = 0
    while pos < len(src):
        m = TOKEN.match(src, pos)
        if not m:
            raise SystemExit(f'cannot tokenize at {src[pos:pos + 40]!r}')
        pos = m.end()
        if m.lastgroup != 'ws':
            out.append((m.lastgroup, m.group()))
    return out


def java_string_units(lit):
    """The UTF-16 units of a Java string literal's body."""
    out = []
    i = 0
    while i < len(lit):
        c = lit[i]
        if c != '\\':
            b = c.encode('utf-16-le')
            out.extend(int.from_bytes(b[k:k + 2], 'little') for k in range(0, len(b), 2))
            i += 1
            continue
        n = lit[i + 1]
        if n == 'u':
            j = i + 1
            while lit[j] == 'u':
                j += 1
            out.append(int(lit[j:j + 4], 16))
            i = j + 4
        else:
            out.append({'b': 8, 't': 9, 'n': 10, 'f': 12, 'r': 13, '"': 34, "'": 39, '\\': 92}[n])
            i += 2
    return out


def rust_units(units):
    return '&[' + ', '.join(f'0x{u:04X}' for u in units) + ']'


def strip_comments(src):
    src = re.sub(r'/\*.*?\*/', '', src, flags=re.S)
    return re.sub(r'//[^\n]*', '', src)


class Parser:
    """A statement parser for the generated stemmer methods."""

    def __init__(self, toks, fields, cls):
        self.toks = toks
        self.i = 0
        self.fields = fields
        self.cls = cls
        self.ctx = []  # ('loop'|'switch'|'block'|'for', label)
        self.auto = 0
        self.lines = []
        self.depth = 2

    def peek(self, k=0):
        return self.toks[self.i + k][1] if self.i + k < len(self.toks) else None

    def take(self, expect=None):
        t = self.toks[self.i][1]
        if expect is not None and t != expect:
            raise SystemExit(f'{self.cls}: expected {expect!r}, got {t!r} near {self.context()}')
        self.i += 1
        return t

    def context(self):
        return ' '.join(t for _, t in self.toks[max(0, self.i - 8):self.i + 8])

    def emit(self, line):
        self.lines.append('    ' * self.depth + line)

    def label(self, prefix):
        self.auto += 1
        return f'{prefix}{self.auto}'

    # expressions: translated token by token, up to a closing token at
    # depth 0
    def expr(self, stops):
        out = []
        depth = 0
        skip_paren = False
        while True:
            kind, t = self.toks[self.i]
            if depth == 0 and t in stops:
                break
            self.i += 1
            if t == '(':
                depth += 1
                if skip_paren:
                    skip_paren = False
                else:
                    out.append('(')
            elif kind == 'id' and t in ('find_among', 'find_among_b'):
                out.append(f'{t}(self,')
                skip_paren = True
            elif t == ')':
                depth -= 1
                out.append(')')
            elif kind == 'str':
                out.append(rust_units(java_string_units(t[1:-1])))
            elif kind == 'id':
                out.append(self.ident(t))
            else:
                out.append(t)
        s = ' '.join(out)
        s = re.sub(r'\( ', '(', s)
        s = re.sub(r' \)', ')', s)
        s = re.sub(r' ,', ',', s)
        s = re.sub(r'(\w|\)) \(', r'\1(', s)
        s = re.sub(r'! ', '!', s)
        return s

    def ident(self, t):
        nxt = self.peek()
        if nxt == '(':
            if t.startswith('r_'):
                return f'self.{t}'
            if t in PROGRAM_CALLS:
                return f'self.p.{t}'
            raise SystemExit(f'{self.cls}: unknown call {t}')
        if t in PROGRAM_FIELDS:
            return f'self.p.{t}'
        if t == 'length':
            return 'self.p.length()'
        if t in self.fields:
            if t.startswith('S_'):
                return f'&mut self.{t}' if self.in_slice_to else f'&self.{t}'
            return f'self.{t}'
        if t.startswith('g_'):
            return f'&{t.upper()}'
        if t.startswith('a_'):
            return f'&{t.upper()}'
        if t in ('true', 'false'):
            return t
        if re.fullmatch(r'v_\d+|c|among_var', t):
            return t
        raise SystemExit(f'{self.cls}: unknown identifier {t} near {self.context()}')

    in_slice_to = False

    def call_fixup(self, s):
        return s

    def target(self, kinds, label):
        """The label a break (kinds: loop, switch, for) or a continue
        (kinds: loop) goes to; a continue in a for loop would skip its
        decrement, and is refused."""
        for k, l in reversed(self.ctx):
            if (label is not None and l == label) or (label is None and k in kinds + ('for',)):
                if k not in kinds and not (label is not None and 'switch' in kinds):
                    raise SystemExit(f'{self.cls}: {kinds} to {k} {l}')
                return l
        raise SystemExit(f'{self.cls}: no target near {self.context()}')

    def statement(self):
        t = self.peek()
        if t == '{':
            self.take('{')
            self.emit('{')
            self.depth += 1
            self.ctx.append(('plain', None))
            while self.peek() != '}':
                self.statement()
            self.take('}')
            self.ctx.pop()
            self.depth -= 1
            self.emit('}')
            return
        if self.toks[self.i][0] == 'id' and self.peek(1) == ':' and t not in ('case', 'default'):
            label = self.take()
            self.take(':')
            self.labeled(label)
            return
        if t in ('while', 'for'):
            self.labeled(None)
            return
        if t == 'switch':
            self.switch()
            return
        if t == 'if':
            self.take('if')
            self.take('(')
            cond = self.call_fixup(self.expr({')'}))
            self.take(')')
            self.emit(f'if {cond} {{')
            self.depth += 1
            self.body()
            self.depth -= 1
            if self.peek() == 'else':
                raise SystemExit(f'{self.cls}: else is not expected')
            self.emit('}')
            return
        if t == 'return':
            self.take('return')
            e = self.call_fixup(self.expr({';'}))
            self.take(';')
            self.emit(f'return {e};')
            return
        if t in ('break', 'continue'):
            self.take()
            label = None
            if self.peek() != ';':
                label = self.take()
            self.take(';')
            if t == 'break':
                l = self.target(('loop', 'switch', 'for'), label)
            else:
                l = self.target(('loop',), label)
            self.emit(f"{t} '{l};")
            return
        if t in ('int', 'boolean'):
            ty = 'i32' if t == 'int' else 'bool'
            self.take()
            name = self.take()
            if self.peek() == ';':
                self.take(';')
                self.emit(f'let mut {name}: {ty} = {"0" if ty == "i32" else "false"};')
                return
            self.take('=')
            e = self.call_fixup(self.expr({';'}))
            self.take(';')
            self.emit(f'let mut {name}: {ty} = {e};')
            return
        # an expression statement: x++, x--, x op= e, x = e, a call
        if self.peek(1) in ('++', '--'):
            name = self.ident(self.take())
            op = self.take()
            self.take(';')
            self.emit(f'{name} {"+" if op == "++" else "-"}= 1;')
            return
        if t == 'slice_to':
            self.in_slice_to = True
        e = self.call_fixup(self.expr({';'}))
        self.in_slice_to = False
        self.take(';')
        self.emit(f'{e};')

    def body(self):
        """The statement under an if or a loop, its braces left out."""
        if self.peek() == '{':
            self.take('{')
            self.ctx.append(('plain', None))
            while self.peek() != '}':
                self.statement()
            self.take('}')
            self.ctx.pop()
        else:
            self.statement()

    def labeled(self, label):
        t = self.peek()
        if t == '{':
            self.take('{')
            l = label or self.label('blk')
            self.emit(f"'{l}: {{")
            self.depth += 1
            self.ctx.append(('block', l))
            while self.peek() != '}':
                self.statement()
            self.take('}')
            self.ctx.pop()
            self.depth -= 1
            self.emit('}')
        elif t == 'while':
            self.take('while')
            self.take('(')
            self.take('true')
            self.take(')')
            l = label or self.label('lp')
            self.emit(f"'{l}: loop {{")
            self.depth += 1
            self.ctx.append(('loop', l))
            self.body()
            self.ctx.pop()
            self.depth -= 1
            self.emit('}')
        elif t == 'for':
            # for (int v = N; v > 0; v--) body
            self.take('for')
            self.take('(')
            self.take('int')
            var = self.take()
            self.take('=')
            start = self.take()
            self.take(';')
            self.take(var)
            self.take('>')
            self.take('0')
            self.take(';')
            self.take(var)
            self.take('--')
            self.take(')')
            l = label or self.label('for')
            self.emit(f'let mut {var}: i32 = {start};')
            self.emit(f"'{l}: while {var} > 0 {{")
            self.depth += 1
            self.ctx.append(('for', l))
            self.body()
            self.ctx.pop()
            self.emit(f'{var} -= 1;')
            self.depth -= 1
            self.emit('}')
        else:
            raise SystemExit(f'{self.cls}: label before {t}')

    def switch(self):
        self.take('switch')
        self.take('(')
        e = self.expr({')'})
        self.take(')')
        self.take('{')
        l = self.label('sw')
        self.emit(f"'{l}: {{")
        self.depth += 1
        self.emit(f'match {e} {{')
        self.depth += 1
        self.ctx.append(('switch', l))
        while self.peek() != '}':
            self.take('case')
            value = self.take()
            self.take(':')
            self.emit(f'{value} => {{')
            self.depth += 1
            while self.peek() not in ('case', '}'):
                self.statement()
            last = self.lines[-1].strip()
            if not (last.startswith('break ') or last.startswith('return ') or last.startswith('continue ')):
                raise SystemExit(f'{self.cls}: a case falls through near {self.context()}')
            self.depth -= 1
            self.emit('}')
        self.take('}')
        self.ctx.pop()
        self.emit('_ => {}')
        self.depth -= 1
        self.emit('}')
        self.depth -= 1
        self.emit('}')


def translate(path):
    cls = path.stem
    src = strip_comments(path.read_text(encoding='utf-8'))
    body = src[src.index('public class'):]
    out = []
    statics = []
    fields = {}
    # among tables
    for m in re.finditer(r'private static final Among (a_\d+)\[\] = \{(.*?)\};', body, re.S):
        name, items = m.group(1), m.group(2)
        entries = []
        for e in re.finditer(r'new Among\(("(?:[^"\\]|\\.)*"), (-?\d+), (-?\d+)(?:, "(\w*)", methodObject)?\)', items):
            s, sub, res, meth = e.group(1), e.group(2), e.group(3), e.group(4)
            units = java_string_units(s[1:-1])
            method = f'Some({cls}::{meth} as fn(&mut {cls}) -> bool)' if meth else 'None'
            entries.append(f'    Among {{ s: {rust_units(units)}, substring_i: {sub}, result: {res}, method: {method} }},')
        assert len(entries) == items.count('new Among'), (cls, name)
        statics.append(f'static {name.upper()}: [Among<{cls}>; {len(entries)}] = [')
        statics.extend(entries)
        statics.append('];')
        statics.append('')
    for m in re.finditer(r'private static final char (g_\w+)\[\] = \{(.*?)\};', body, re.S):
        values = [v.strip() for v in m.group(2).split(',') if v.strip()]
        statics.append(f'static {m.group(1).upper()}: [u16; {len(values)}] = [{", ".join(values)}];')
    statics.append('')
    for m in re.finditer(r'private (int|boolean|java\.lang\.StringBuilder) ([IBS]_\w+)', body):
        fields[m.group(2)] = {'int': 'i32', 'boolean': 'bool', 'java.lang.StringBuilder': 'Vec<u16>'}[m.group(1)]
    methods = []
    for m in re.finditer(r'(?:private|public) boolean (\w+)\(\) \{', body):
        start = m.end()
        depth = 1
        i = start
        while depth:
            if body[i] == '{':
                depth += 1
            elif body[i] == '}':
                depth -= 1
            i += 1
        methods.append((m.group(1), body[start:i - 1]))
    impl = []
    for name, code in methods:
        p = Parser(tokenize(code), fields, cls)
        while p.i < len(p.toks):
            p.statement()
        vis = 'pub(crate) ' if name == 'stem' else ''
        impl.append(f'    {vis}fn {name}(&mut self) -> bool {{')
        impl.extend(p.lines)
        impl.append('    }')
        impl.append('')
    field_decls = ''.join(f'    {f}: {t},\n' for f, t in fields.items())
    field_inits = ''.join(f', {f}: {"0" if t == "i32" else "false" if t == "bool" else "Vec::new()"}'
                          for f, t in fields.items())
    head = f'''// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   {SRC_REL}/{cls}.java
//     (Snowball 2.2.0 output, translated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

#![allow(non_snake_case, unused_mut, unused_assignments, unused_variables, unused_labels, unreachable_code, dead_code, unused_imports)]

use crate::snowball::{{find_among, find_among_b, Among, Program, Stemmer}};

pub(crate) struct {cls} {{
    p: Program,
{field_decls}}}

impl Stemmer for {cls} {{
    fn program(&mut self) -> &mut Program {{
        &mut self.p
    }}
}}

/// The stem of a word.
pub(crate) fn stem(word: &[u16]) -> Vec<u16> {{
    let mut s = {cls} {{ p: Program::new(word){field_inits} }};
    s.stem();
    s.p.current
}}

'''
    text = head + '\n'.join(statics) + f'\nimpl {cls} {{\n' + '\n'.join(impl).rstrip() + '\n}\n'
    text = re.sub(r'\n{3,}', '\n\n', text)
    return cls, text


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    names = []
    for path in sorted(SRC.glob('*Stemmer.java')):
        cls, text = translate(path)
        module = re.sub(r'Stemmer$', '', cls).lower()
        (OUT / f'{module}.rs').write_bytes(text.encode('utf-8'))
        names.append((cls, module))
        print(f'{cls} -> ext/{module}.rs')
    mods = ''.join(f'mod {m};\n' for _, m in names)
    arms = ''.join(f'        "{re.sub("Stemmer$", "", c)}" => {m}::stem(word),\n' for c, m in names)
    index = f'''// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   {SRC_REL}/ (the stemmer classes, by name)
//     (generated by tools/gen_snowball.py; do not edit)
// Origin license: BSD-3-Clause (Snowball; notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

{mods}
/// The stem of a word by the stemmer org.tartarus.snowball.ext.<name>Stemmer;
/// None when there is no such class.
pub fn stem(name: &str, word: &[u16]) -> Option<Vec<u16>> {{
    Some(match name {{
{arms}        _ => return None,
    }})
}}
'''
    (OUT / 'mod.rs').write_bytes(index.encode('utf-8'))


if __name__ == '__main__':
    main()
