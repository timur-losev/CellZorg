#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Generates crates/es-transport/src/exception_ids.rs: the ids Elasticsearch
# 9.6.0 gives its exceptions on the wire (the ElasticsearchExceptionHandle
# list of server/src/main/java/org/elasticsearch/ElasticsearchException.java:
# each entry names the exception's class and its id), with each class's
# simple name, from which ElasticsearchException.getExceptionName derives
# the exception's type, and the class whose writeTo writes what follows
# the fields every ElasticsearchException writes: the class itself or the
# nearest superclass below ElasticsearchException that overrides writeTo,
# none for a plain class (a node can put such an exception on the wire
# knowing only its message, cause, headers and metadata, and read one
# knowing only those), "?" when undecided; the RestStatus constant its
# nearest status() override returns, none when it keeps
# ElasticsearchException's (the cause's status, else 500), "?" when the
# override computes it; and whether it is an ElasticsearchWrapperException
# (ExceptionsHelper.unwrapCause looks through it). Run with python -I from
# the repository root; it rewrites the generated file.

import os
import re
import sys

SRC = 'sources/elasticsearch-9.6.0/server/src/main/java/org/elasticsearch/ElasticsearchException.java'
OUT = 'crates/es-transport/src/exception_ids.rs'

with open(SRC, 'rb') as f:
    text = f.read().decode('utf-8')
start = text.index('private enum ElasticsearchExceptionHandle {')
body = text[start:text.index('\n    }\n', start)]
entry = re.compile(r'\n        ([A-Z0-9_]+)\(\s*([A-Za-z0-9_.]+)\.class,\s*[^,]+,\s*(\d+),\s*[^)]*\)', re.S)
BASE = 'sources/elasticsearch-9.6.0/server/src/main/java/'
LIBS = sorted(
    'sources/elasticsearch-9.6.0/libs/' + d + '/src/main/java/' for d in os.listdir('sources/elasticsearch-9.6.0/libs')
)


def read(path):
    with open(path, 'rb') as f:
        return f.read().decode('utf-8')


def locate(fqn):
    """The source file of a class and the names of the classes it is nested in there."""
    parts = fqn.split('.')
    for k in range(len(parts), 0, -1):
        rel = '/'.join(parts[:k]) + '.java'
        for base in [BASE] + LIBS:
            if os.path.exists(base + rel):
                return base + rel, parts[k:]
    return None, None


def class_body(src, name):
    """The declaration of class `name` in src, through its closing brace."""
    m = re.search(r'\bclass ' + name + r'\b', src)
    if not m:
        return None
    depth = 0
    for j in range(src.index('{', m.end()), len(src)):
        if src[j] == '{':
            depth += 1
        elif src[j] == '}':
            depth -= 1
            if depth == 0:
                return src[m.start():j + 1]
    return None


def resolve(name, src, package):
    """The class a simple name in src refers to: an import, a class of the same file, or one of the package."""
    m = re.search(r'^import ([\w.]+\.' + name + r');', src, re.M)
    if m:
        return m.group(1), None
    if re.search(r'\bclass ' + name + r'\b', src):
        return None, name
    return package + '.' + name, None


def chain(fqn, same_file=None, src=None, depth=0):
    """The class and its superclasses below ElasticsearchException, each as
    (name, declaration); None when one cannot be found."""
    if depth > 10:
        return None
    if same_file is None:
        if fqn == 'org.elasticsearch.ElasticsearchException':
            return []
        path, nested = locate(fqn)
        if not path:
            return None
        src = read(path)
        name = nested[-1] if nested else fqn.split('.')[-1]
    else:
        name = same_file
    body = class_body(src, name)
    if body is None:
        return None
    m = re.search(r'\bextends\s+([\w.]+)', body[:body.index('{')])
    if not m:
        return None
    if m.group(1) == 'ElasticsearchException':
        return [(name, body)]
    package = re.search(r'^package ([\w.]+);', src, re.M).group(1)
    sup, nested = resolve(m.group(1), src, package)
    rest = chain(sup, nested, src, depth + 1)
    return None if rest is None else [(name, body)] + rest


def own(body):
    """A class declaration without the classes nested in it."""
    head = body.index('{')
    out, depth = [body[:head + 1]], 0
    for j in range(head + 1, len(body)):
        c = body[j]
        if c == '{':
            depth += 1
            if depth == 1 and re.search(r'\b(class|interface|enum|record)\s+\w+[^;{}()]*$', body[max(head, j - 300):j]):
                depth = 1000
        elif c == '}':
            if depth >= 1000:
                depth = 0
                continue
            depth -= 1
        if depth < 1000:
            out.append(c)
    return ''.join(out)


def writer(classes):
    """The class writing fields after ElasticsearchException's: '' for none."""
    for name, body in classes:
        if re.search(r'void writeTo\(\s*StreamOutput', own(body)):
            return name
    return ''


def status(classes):
    """The RestStatus constant of the nearest status() override: '' for none, '?' when computed."""
    for _, body in classes:
        b = re.sub(r'//[^\n]*', '', own(body))
        m = re.search(r'public (?:final )?RestStatus status\(\)\s*\{', b)
        if m:
            k = re.match(r'\s*return RestStatus\.([A-Z_]+);\s*\}', b[m.end():])
            return k.group(1) if k else '?'
    return ''


def wrapper(classes):
    return any(re.search(r'\bElasticsearchWrapperException\b', body[:body.index('{')]) for _, body in classes)


rows = []
for m in entry.finditer(body):
    cls = m.group(2)
    fqn = cls if '.' in cls else resolve(cls, text, 'org.elasticsearch')[0]
    classes = chain(fqn)
    if classes is None:
        rows.append((int(m.group(3)), cls.split('.')[-1], '?', '?', 'false'))
    else:
        rows.append((int(m.group(3)), cls.split('.')[-1], writer(classes), status(classes), str(wrapper(classes)).lower()))
ids = [r[0] for r in rows]
if len(rows) < 150 or len(set(ids)) != len(ids):
    sys.exit(f'unexpected handle list: {len(rows)} entries')
if body.count('.class,') != len(rows):
    sys.exit(f'{body.count(".class,")} classes but {len(rows)} entries parsed')
rows.sort()
out = [
    '// SPDX-License-Identifier: AGPL-3.0-only',
    '// Derived from: elastic/elasticsearch v9.6.0',
    '//   server/src/main/java/org/elasticsearch/ElasticsearchException.java (ElasticsearchExceptionHandle)',
    '// Origin license: AGPL-3.0-only (elected from triple license)',
    '// Method: direct-port',
    '//',
    '// GENERATED by tools/gen_exception_ids.py - do not edit by hand.',
    '',
    '/// (id, simple class name, writer, status, wrapper) of each exception',
    '/// Elasticsearch writes with its id, by id. The writer is the class whose',
    '/// writeTo writes what follows the fields every ElasticsearchException',
    '/// writes: empty for a plain class, which writes nothing more. The status',
    '/// is the RestStatus constant of the nearest status() override: empty',
    '/// when ElasticsearchException\'s holds (the unwrapped cause\'s status,',
    '/// else INTERNAL_SERVER_ERROR). A wrapper is an',
    '/// ElasticsearchWrapperException. "?" when undecided.',
    'pub const ES_EXCEPTIONS: &[(i32, &str, &str, &str, bool)] = &[',
]
for i, name, w, st, wr in rows:
    out.append(f'    ({i}, "{name}", "{w}", "{st}", {wr}),')
out.append('];')
with open(OUT, 'wb') as f:
    f.write(('\n'.join(out) + '\n').encode())
print(len(rows), 'exceptions,', sum(1 for r in rows if r[2] == ''), 'plain,', sum(1 for r in rows if r[3] == '?'), 'computed statuses,', sum(1 for r in rows if r[4] == 'true'), 'wrappers')
