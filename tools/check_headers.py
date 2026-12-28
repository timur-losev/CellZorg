#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Provenance-header gate (AGENTS.md §3): every source file we wrote must
# start with an SPDX line; every Rust file must also state its Method, and a
# ported file (Method: direct-port / port) must name what it is Derived from
# and the Origin license. Exits 1 and lists offenders.
#
# Usage: python -I tools/check_headers.py [repo-root]

import sys
from pathlib import Path

ROOT = Path(sys.argv[1] if len(sys.argv) > 1 else '.')
HEAD_LINES = 12
SPDX = 'SPDX-License-Identifier: AGPL-3.0-only'


def files():
    for pattern in ('crates/**/*.rs', 'tools/*.py', 'tools/*.java', 'test-oracles/*.java', 'test-oracles/*.py'):
        yield from sorted(ROOT.glob(pattern))


def problems(path):
    head = path.read_text(encoding='utf-8').splitlines()[:HEAD_LINES]
    text = '\n'.join(head)
    out = []
    if SPDX not in text:
        out.append('missing SPDX line')
    if path.suffix == '.rs':
        method = next((l for l in head if 'Method:' in l), None)
        if method is None:
            out.append('missing Method')
        elif method.split('Method:', 1)[1].split()[0].strip(';,.') in ('direct-port', 'port'):
            if 'Derived from:' not in text:
                out.append('ported file without "Derived from"')
            if 'Origin license:' not in text:
                out.append('ported file without "Origin license"')
        elif 'clean-room' in method and 'No Elastic source code consulted' not in text:
            out.append('clean-room file without the no-source statement')
    return out


def main():
    bad = 0
    count = 0
    for f in files():
        count += 1
        for p in problems(f):
            print(f'{f.relative_to(ROOT).as_posix()}: {p}')
            bad += 1
    print(f'{count} files checked, {bad} problems')
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
