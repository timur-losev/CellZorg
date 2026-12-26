# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex (Unicode tables).
# Measures membership of regex property classes over 0..10FFFF by find-all of
# /\p{X}+/ over a string holding every non-surrogate code point of a chunk;
# lone surrogates are tested one by one, each as a one-char string.
# Writes probes/tables/<name>.tsv (range lists) and gc_regex.json (general
# category classes, used by p30_gc_names.py).  No JDK or Elasticsearch source
# consulted.
import json, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import chunks, run, merge, split_gap, write_tsv, jvm_info, TABLES, SUR_LO, SUR_HI

# (file stem or 'gc:<name>', regex literal, description)
SETS = [
    ("is_alphabetic", r"/\p{IsAlphabetic}+/", r"\p{IsAlphabetic}"),
    ("is_lowercase", r"/\p{IsLowercase}+/", r"\p{IsLowercase}"),
    ("is_uppercase", r"/\p{IsUppercase}+/", r"\p{IsUppercase}"),
    ("is_ideographic", r"/\p{IsIdeographic}+/", r"\p{IsIdeographic}"),
    ("is_white_space", r"/\p{IsWhite_Space}+/", r"\p{IsWhite_Space}"),
    ("is_hex_digit", r"/\p{IsHex_Digit}+/", r"\p{IsHex_Digit}"),
    ("is_join_control", r"/\p{IsJoin_Control}+/", r"\p{IsJoin_Control}"),
    ("is_noncharacter_code_point", r"/\p{IsNoncharacter_Code_Point}+/", r"\p{IsNoncharacter_Code_Point}"),
    ("is_emoji", r"/\p{IsEmoji}+/", r"\p{IsEmoji}"),
    ("is_emoji_presentation", r"/\p{IsEmoji_Presentation}+/", r"\p{IsEmoji_Presentation}"),
    ("is_emoji_modifier", r"/\p{IsEmoji_Modifier}+/", r"\p{IsEmoji_Modifier}"),
    ("is_emoji_modifier_base", r"/\p{IsEmoji_Modifier_Base}+/", r"\p{IsEmoji_Modifier_Base}"),
    ("is_emoji_component", r"/\p{IsEmoji_Component}+/", r"\p{IsEmoji_Component}"),
    ("is_extended_pictographic", r"/\p{IsExtended_Pictographic}+/", r"\p{IsExtended_Pictographic}"),
    ("is_letter", r"/\p{IsLetter}+/", r"\p{IsLetter}"),
    ("is_titlecase", r"/\p{IsTitlecase}+/", r"\p{IsTitlecase}"),
    ("is_punctuation", r"/\p{IsPunctuation}+/", r"\p{IsPunctuation}"),
    ("is_control", r"/\p{IsControl}+/", r"\p{IsControl}"),
    ("is_digit", r"/\p{IsDigit}+/", r"\p{IsDigit}"),
    ("is_assigned", r"/\p{IsAssigned}+/", r"\p{IsAssigned}"),
    ("java_mirrored", r"/\p{javaMirrored}+/", r"\p{javaMirrored}"),
    ("java_whitespace", r"/\p{javaWhitespace}+/", r"\p{javaWhitespace}"),
    ("java_identifier_ignorable", r"/\p{javaIdentifierIgnorable}+/", r"\p{javaIdentifierIgnorable}"),
    ("java_java_identifier_start", r"/\p{javaJavaIdentifierStart}+/", r"\p{javaJavaIdentifierStart}"),
    ("java_java_identifier_part", r"/\p{javaJavaIdentifierPart}+/", r"\p{javaJavaIdentifierPart}"),
    ("java_unicode_identifier_start", r"/\p{javaUnicodeIdentifierStart}+/", r"\p{javaUnicodeIdentifierStart}"),
    ("java_unicode_identifier_part", r"/\p{javaUnicodeIdentifierPart}+/", r"\p{javaUnicodeIdentifierPart}"),
    ("java_lower_case", r"/\p{javaLowerCase}+/", r"\p{javaLowerCase}"),
    ("java_upper_case", r"/\p{javaUpperCase}+/", r"\p{javaUpperCase}"),
    ("java_title_case", r"/\p{javaTitleCase}+/", r"\p{javaTitleCase}"),
    ("java_letter", r"/\p{javaLetter}+/", r"\p{javaLetter}"),
    ("java_digit", r"/\p{javaDigit}+/", r"\p{javaDigit}"),
    ("java_letter_or_digit", r"/\p{javaLetterOrDigit}+/", r"\p{javaLetterOrDigit}"),
    ("java_alphabetic", r"/\p{javaAlphabetic}+/", r"\p{javaAlphabetic}"),
    ("java_ideographic", r"/\p{javaIdeographic}+/", r"\p{javaIdeographic}"),
    ("java_defined", r"/\p{javaDefined}+/", r"\p{javaDefined}"),
    ("java_space_char", r"/\p{javaSpaceChar}+/", r"\p{javaSpaceChar}"),
    ("java_iso_control", r"/\p{javaISOControl}+/", r"\p{javaISOControl}"),
    ("u_w", r"/\w+/U", r"\w with flag U"),
    ("u_d", r"/\d+/U", r"\d with flag U"),
    ("u_s", r"/\s+/U", r"\s with flag U"),
]
for p in "Lower Upper ASCII Alpha Digit Alnum Punct Graph Print Blank Cntrl XDigit Space".split():
    SETS.append(("u_posix_" + p.lower(), r"/\p{%s}+/U" % p, r"\p{%s} with flag U" % p))
GC = "Lu Ll Lt Lm Lo Mn Mc Me Nd Nl No Pc Pd Ps Pe Pi Pf Po Sm Sc Sk So Zs Zl Zp Cc Cf Cs Co Cn LC LD L M N P S Z C".split()
for g in GC:
    SETS.append(("gc:" + g, r"/\p{%s}+/" % g, r"\p{%s}" % g))

SRC_TMPL = r"""
def P = [PATS];
int lo = params.lo; int hi = params.hi;
StringBuilder b = new StringBuilder();
for (int cp = lo; cp <= hi; cp++) { if (cp < 0xD800 || cp > 0xDFFF) { b.appendCodePoint(cp); } }
String s = b.toString();
StringBuilder out = new StringBuilder();
for (def i : params.idx) {
  Pattern p = P[i];
  out.append(i).append('=');
  def m = p.matcher(s);
  while (m.find()) {
    out.append(Integer.toHexString(s.codePointAt(m.start()))).append('-').append(Integer.toHexString(s.codePointBefore(m.end()))).append(',');
  }
  if (lo <= 0xD800 && hi >= 0xDFFF) {
    for (int cp = 0xD800; cp <= 0xDFFF; cp++) {
      if (p.matcher(new StringBuilder().append((char)cp).toString()).find()) { out.append('s').append(Integer.toHexString(cp)).append(','); }
    }
  }
  out.append(';');
}
return out.toString();
"""
SRC = SRC_TMPL.replace("PATS", ", ".join(lit for _, lit, _ in SETS))
GROUP = 16


def measure():
    got = {i: [] for i in range(len(SETS))}
    for lo, hi in chunks():
        for g0 in range(0, len(SETS), GROUP):
            idx = list(range(g0, min(g0 + GROUP, len(SETS))))
            res = run(SRC, {"lo": lo, "hi": hi, "idx": idx})
            for part in res.split(";"):
                if not part:
                    continue
                i, body = part.split("=")
                i = int(i)
                for r in body.split(","):
                    if not r:
                        continue
                    if r.startswith("s"):
                        c = int(r[1:], 16)
                        got[i].append((c, c))
                    else:
                        a, b = (int(x, 16) for x in r.split("-"))
                        got[i].extend(split_gap(a, b))
        sys.stderr.write("chunk %X-%X done\n" % (lo, hi))
    return {i: merge(v) for i, v in got.items()}


def main():
    jdk = jvm_info()
    res = measure()
    gcj = {}
    counts = []
    for i, (name, lit, desc) in enumerate(SETS):
        if name.startswith("gc:"):
            gcj[name[3:]] = res[i]
            continue
        n = write_tsv(name + ".tsv",
                      "Members of %s, ranges lo<TAB>hi; regex %s find-all over all non-surrogate code points "
                      "per 0x10000 chunk, lone surrogates tested one by one; measured black-box on ES 9.6.0 node "
                      "via Painless; %s" % (desc, lit, jdk), res[i])
        counts.append((name, n, sum(b - a + 1 for a, b in res[i])))
    with open(os.path.join(TABLES, "..", "p30_gc_regex.json"), "wb") as f:
        f.write(json.dumps(gcj, separators=(",", ":")).encode("utf-8") + b"\n")
    for c in counts:
        print("%-32s rows=%5d cps=%7d" % c)


if __name__ == "__main__":
    main()
