#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Generates the default stop word sets of Lucene's language analyzers (the
# ones Elasticsearch's analyzers and named stop word sets use) from the
# pinned mirror's resource files:
#   sources/lucene-10.5.2/lucene/analysis/common/src/resources/org/apache/lucene/analysis/
# (and the one list of another module, smartcn's, from its own resources)
# into crates/core-analysis-lucene/src/stopwords/<language>.rs, one file per
# list (each keeps its own origin license), and stopwords/mod.rs, the sets
# by language. Each list is read as its analyzer reads it (WordlistLoader):
#   snowball  getSnowballWordSet: text after '|' dropped, words split on \s+
#   comment   getWordSet(reader, "#"): lines starting with '#' skipped
#   slashes   getWordSet(reader, "//"): lines starting with '//' skipped
#   plain     getWordSet(reader): every non-blank line, '#' lines included
# Lines split as BufferedReader.readLine does (\n, \r, \r\n), trimmed as
# String.trim does (chars up to U+0020), UTF-8 decoded with a BOM kept.
#
# Usage: python -I tools/gen_stopwords.py [repo-root]

import re
import sys
from pathlib import Path

ROOT = Path(sys.argv[1] if len(sys.argv) > 1 else '.')
RES_REL = 'lucene/analysis/common/src/resources/org/apache/lucene/analysis'
RES = ROOT / 'sources/lucene-10.5.2' / RES_REL
OUT = ROOT / 'crates/core-analysis-lucene/src/stopwords'

SNOWBALL = 'BSD-3-Clause (Snowball stop word lists; notice preserved in THIRD_PARTY_LICENSES.md)'
SAVOY = 'BSD (stop word list created by Jacques Savoy; notice preserved in THIRD_PARTY_LICENSES.md)'
APACHE = 'Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)'
CUE = 'Apache-2.0 (from cue.language, via Lucene; notice preserved in THIRD_PARTY_LICENSES.md)'

# language, file, loader, origin license, the analyzer that loads it
LISTS = [
    ('arabic', 'ar/stopwords.txt', 'comment', SAVOY, 'ar/ArabicAnalyzer'),
    ('armenian', 'hy/stopwords.txt', 'comment', APACHE, 'hy/ArmenianAnalyzer'),
    ('basque', 'eu/stopwords.txt', 'comment', APACHE, 'eu/BasqueAnalyzer'),
    ('bengali', 'bn/stopwords.txt', 'comment', SAVOY, 'bn/BengaliAnalyzer'),
    ('brazilian', 'br/stopwords.txt', 'comment', APACHE, 'br/BrazilianAnalyzer'),
    ('bulgarian', 'bg/stopwords.txt', 'comment', SAVOY, 'bg/BulgarianAnalyzer'),
    ('catalan', 'ca/stopwords.txt', 'comment', CUE, 'ca/CatalanAnalyzer'),
    ('cjk', 'cjk/stopwords.txt', 'comment', APACHE, 'cjk/CJKAnalyzer'),
    ('czech', 'cz/stopwords.txt', 'comment', APACHE, 'cz/CzechAnalyzer'),
    ('danish', 'snowball/danish_stop.txt', 'snowball', SNOWBALL, 'da/DanishAnalyzer'),
    ('dutch', 'snowball/dutch_stop.txt', 'snowball', SNOWBALL, 'nl/DutchAnalyzer'),
    ('estonian', 'et/stopwords.txt', 'comment', APACHE, 'et/EstonianAnalyzer'),
    ('finnish', 'snowball/finnish_stop.txt', 'snowball', SNOWBALL, 'fi/FinnishAnalyzer'),
    ('french', 'snowball/french_stop.txt', 'snowball', SNOWBALL, 'fr/FrenchAnalyzer'),
    ('galician', 'gl/stopwords.txt', 'plain', APACHE, 'gl/GalicianAnalyzer'),
    ('german', 'snowball/german_stop.txt', 'snowball', SNOWBALL, 'de/GermanAnalyzer'),
    ('greek', 'el/stopwords.txt', 'comment', APACHE, 'el/GreekAnalyzer'),
    ('hindi', 'hi/stopwords.txt', 'comment', SAVOY, 'hi/HindiAnalyzer'),
    ('hungarian', 'snowball/hungarian_stop.txt', 'snowball', SNOWBALL, 'hu/HungarianAnalyzer'),
    ('indonesian', 'id/stopwords.txt', 'comment', APACHE, 'id/IndonesianAnalyzer'),
    ('irish', 'snowball/irish_stop.txt', 'snowball', SNOWBALL, 'ga/IrishAnalyzer'),
    ('italian', 'snowball/italian_stop.txt', 'snowball', SNOWBALL, 'it/ItalianAnalyzer'),
    ('latvian', 'lv/stopwords.txt', 'plain', APACHE, 'lv/LatvianAnalyzer'),
    ('lithuanian', 'lt/stopwords.txt', 'comment', APACHE, 'lt/LithuanianAnalyzer'),
    ('norwegian', 'snowball/norwegian_stop.txt', 'snowball', SNOWBALL, 'no/NorwegianAnalyzer'),
    ('persian', 'fa/stopwords.txt', 'comment', SAVOY, 'fa/PersianAnalyzer'),
    ('portuguese', 'snowball/portuguese_stop.txt', 'snowball', SNOWBALL, 'pt/PortugueseAnalyzer'),
    ('romanian', 'ro/stopwords.txt', 'comment', SAVOY, 'ro/RomanianAnalyzer'),
    ('russian', 'snowball/russian_stop.txt', 'snowball', SNOWBALL, 'ru/RussianAnalyzer'),
    ('serbian', 'sr/stopwords.txt', 'comment', APACHE, 'sr/SerbianAnalyzer'),
    ('sorani', 'ckb/stopwords.txt', 'plain', APACHE, 'ckb/SoraniAnalyzer'),
    ('spanish', 'snowball/spanish_stop.txt', 'snowball', SNOWBALL, 'es/SpanishAnalyzer'),
    ('swedish', 'snowball/swedish_stop.txt', 'snowball', SNOWBALL, 'sv/SwedishAnalyzer'),
    ('thai', 'th/stopwords.txt', 'comment', APACHE, 'th/ThaiAnalyzer'),
    ('turkish', 'tr/stopwords.txt', 'comment', APACHE, 'tr/TurkishAnalyzer'),
    ('smartcn', 'stopwords.txt', 'slashes', APACHE, 'cn/smart/SmartChineseAnalyzer'),
]

# the lists outside analysis-common: their resource directory
OTHER_RES = {
    'smartcn': 'lucene/analysis/smartcn/src/resources/org/apache/lucene/analysis/cn/smart',
}


def read_lines(path):
    text = path.read_bytes().decode('utf-8')
    lines = re.split(r'\r\n|\r|\n', text)
    if lines and lines[-1] == '':
        lines.pop()
    return lines


def java_trim(s):
    start, end = 0, len(s)
    while start < end and ord(s[start]) <= 0x20:
        start += 1
    while end > start and ord(s[end - 1]) <= 0x20:
        end -= 1
    return s[start:end]


def words(path, loader):
    out = []
    for line in read_lines(path):
        if loader == 'snowball':
            i = line.find('|')
            if i >= 0:
                line = line[:i]
            out.extend(w for w in re.split(r'[ \t\n\x0b\f\r]+', line) if w)
        else:
            if loader == 'comment' and line.startswith('#'):
                continue
            if loader == 'slashes' and line.startswith('//'):
                continue
            w = java_trim(line)
            if w:
                out.append(w)
    # a set: the first of equal words kept, in order
    return list(dict.fromkeys(out))


def rust_str(s):
    out = []
    for c in s:
        if c == '\\':
            out.append('\\\\')
        elif c == '"':
            out.append('\\"')
        elif ord(c) < 0x20 or ord(c) == 0x7F or c == '\ufeff':
            out.append(f'\\u{{{ord(c):X}}}')
        else:
            out.append(c)
    return '"' + ''.join(out) + '"'


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for language, rel, loader, license, analyzer in LISTS:
        res_rel = OTHER_RES.get(language, RES_REL)
        ws = words(ROOT / 'sources/lucene-10.5.2' / res_rel / rel, loader)
        body = ''.join(f'    {rust_str(w)},\n' for w in ws)
        text = f'''// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   {res_rel}/{rel}
//     (as {analyzer}.java loads it; generated by tools/gen_stopwords.py, do not edit)
// Origin license: {license}
// Method: direct-port

/// The default stop words of the {language} analyzer.
pub static WORDS: &[&str] = &[
{body}];
'''
        (OUT / f'{language}.rs').write_bytes(text.encode('utf-8'))
        print(f'{language}: {len(ws)} words')
    mods = ''.join(f'mod {l};\n' for l, *_ in LISTS)
    arms = ''.join(f'        "{l}" => {l}::WORDS,\n' for l, *_ in LISTS)
    index = f'''// SPDX-License-Identifier: AGPL-3.0-only
// Derived from: apache/lucene releases/lucene/10.5.2
//   {RES_REL}/ (the default stop word files of the language analyzers)
//     (generated by tools/gen_stopwords.py, do not edit)
// Origin license: Apache-2.0 (notice preserved in THIRD_PARTY_LICENSES.md)
// Method: direct-port

{mods}
/// The default stop words of a language analyzer (getDefaultStopSet), by
/// its language; None for a language without one here.
pub fn default_set(language: &str) -> Option<&'static [&'static str]> {{
    Some(match language {{
{arms}        _ => return None,
    }})
}}
'''
    (OUT / 'mod.rs').write_bytes(index.encode('utf-8'))


if __name__ == '__main__':
    main()
