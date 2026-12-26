# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex (Unicode tables).
# Cross-check: the Character.isXxx(int) predicates, evaluated for every code
# point, against the regex classes \p{javaXxx} / \p{IsXxx} measured by
# p30_sets.py (tables/*.tsv).  Also checks relations between the tables.
# Writes probes/p30_compare.txt.  No JDK or Elasticsearch source consulted.
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from p30_lib import chunks, run, ranges_of, PROBES, MAXCP

PREDS = [
    ("isMirrored", "java_mirrored"), ("isWhitespace", "java_whitespace"),
    ("isIdentifierIgnorable", "java_identifier_ignorable"),
    ("isJavaIdentifierStart", "java_java_identifier_start"), ("isJavaIdentifierPart", "java_java_identifier_part"),
    ("isUnicodeIdentifierStart", "java_unicode_identifier_start"),
    ("isUnicodeIdentifierPart", "java_unicode_identifier_part"),
    ("isLowerCase", "java_lower_case"), ("isUpperCase", "java_upper_case"), ("isTitleCase", "java_title_case"),
    ("isLetter", "java_letter"), ("isDigit", "java_digit"), ("isLetterOrDigit", "java_letter_or_digit"),
    ("isAlphabetic", "java_alphabetic"), ("isIdeographic", "java_ideographic"), ("isDefined", "java_defined"),
    ("isSpaceChar", "java_space_char"), ("isISOControl", "java_iso_control"),
]
SRC = """
int lo = params.lo; int hi = params.hi;
StringBuilder sb = new StringBuilder();
long prev = -1;
for (int cp = lo; cp <= hi; cp++) {
  long m = 0;
%s
  if (m != prev) { sb.append(Integer.toHexString(cp)).append(':').append(Long.toHexString(m)).append(';'); prev = m; }
}
return sb.toString();
""" % "\n".join("  if (Character.%s(cp)) { m |= %dL; }" % (p, 1 << i) for i, (p, _) in enumerate(PREDS))


def to_set(runs):
    s = set()
    for r in runs:
        s.update(range(r[0], r[1] + 1))
    return s


def T(name):
    return to_set(ranges_of(name + ".tsv"))


def main():
    log = []
    api = [set() for _ in PREDS]
    for lo, hi in chunks():
        res = run(SRC, {"lo": lo, "hi": hi})
        pts = [x.split(":") for x in res.split(";") if x]
        for i, (c, m) in enumerate(pts):
            a = int(c, 16)
            b = int(pts[i + 1][0], 16) - 1 if i + 1 < len(pts) else hi
            m = int(m, 16)
            for j in range(len(PREDS)):
                if m >> j & 1:
                    api[j].update(range(a, b + 1))
    for j, (p, t) in enumerate(PREDS):
        reg = T(t)
        log.append("Character.%s(int) == regex table %s: %s%s" % (
            p, t, api[j] == reg, "" if api[j] == reg else
            " (api-only %s, regex-only %s)" % (sorted("%X" % x for x in api[j] - reg)[:20],
                                               sorted("%X" % x for x in reg - api[j])[:20])))
    # relations between regex tables
    gc = {}
    for lo, hi, g in ranges_of("general_category.tsv"):
        gc.setdefault(g, set()).update(range(lo, hi + 1))
    G = lambda *names: set().union(*[gc.get(n, set()) for n in names])
    ALL = set(range(MAXCP + 1))
    al, lw, up = T("is_alphabetic"), T("is_lowercase"), T("is_uppercase")

    def eq(label, a, b):
        d1, d2 = sorted(a - b), sorted(b - a)
        log.append("%s: %s%s" % (label, a == b, "" if a == b else "  (left-only %d: %s; right-only %d: %s)" % (
            len(d1), " ".join("%X" % x for x in d1[:24]), len(d2), " ".join("%X" % x for x in d2[:24]))))

    eq("javaLowerCase == IsLowercase", T("java_lower_case"), lw)
    eq("javaUpperCase == IsUppercase", T("java_upper_case"), up)
    eq("Lower/U == IsLowercase", T("u_posix_lower"), lw)
    eq("Upper/U == IsUppercase", T("u_posix_upper"), up)
    eq("javaAlphabetic == IsAlphabetic", T("java_alphabetic"), al)
    eq("Alpha/U == IsAlphabetic", T("u_posix_alpha"), al)
    eq("javaIdeographic == IsIdeographic", T("java_ideographic"), T("is_ideographic"))
    eq("javaLetter == IsLetter", T("java_letter"), T("is_letter"))
    eq("IsLetter == gc L", T("is_letter"), G("Lu", "Ll", "Lt", "Lm", "Lo"))
    eq("javaDigit == IsDigit", T("java_digit"), T("is_digit"))
    eq("IsDigit == gc Nd", T("is_digit"), G("Nd"))
    eq("\\d/U == gc Nd", T("u_d"), G("Nd"))
    eq("Digit/U == gc Nd", T("u_posix_digit"), G("Nd"))
    eq("javaTitleCase == IsTitlecase", T("java_title_case"), T("is_titlecase"))
    eq("IsTitlecase == gc Lt", T("is_titlecase"), G("Lt"))
    eq("javaDefined == IsAssigned", T("java_defined"), T("is_assigned"))
    eq("IsAssigned == not Cn", T("is_assigned"), ALL - G("Cn"))
    eq("IsControl == gc Cc", T("is_control"), G("Cc"))
    eq("javaISOControl == gc Cc", T("java_iso_control"), G("Cc"))
    eq("Cntrl/U == gc Cc", T("u_posix_cntrl"), G("Cc"))
    eq("IsPunctuation == gc P", T("is_punctuation"), G("Pc", "Pd", "Ps", "Pe", "Pi", "Pf", "Po"))
    eq("Punct/U == gc P", T("u_posix_punct"), G("Pc", "Pd", "Ps", "Pe", "Pi", "Pf", "Po"))
    eq("javaSpaceChar == gc Z", T("java_space_char"), G("Zs", "Zl", "Zp"))
    eq("\\s/U == IsWhite_Space", T("u_s"), T("is_white_space"))
    eq("Space/U == IsWhite_Space", T("u_posix_space"), T("is_white_space"))
    eq("javaWhitespace == IsWhite_Space", T("java_whitespace"), T("is_white_space"))
    eq("javaWhitespace == (Z minus 00A0 2007 202F) + 9-D 1C-1F", T("java_whitespace"),
       (G("Zs", "Zl", "Zp") - {0xA0, 0x2007, 0x202F}) | set(range(9, 0xE)) | set(range(0x1C, 0x20)))
    eq("javaLetterOrDigit == L + Nd", T("java_letter_or_digit"), G("Lu", "Ll", "Lt", "Lm", "Lo", "Nd"))
    eq("Alnum/U == Alpha/U + Digit/U", T("u_posix_alnum"), al | G("Nd"))
    eq("\\w/U == Alphabetic + Mn + Me + Mc + Nd + Pc + Join_Control", T("u_w"),
       al | G("Mn", "Me", "Mc", "Nd", "Pc") | T("is_join_control"))
    eq("Blank/U == Zs + 0009", T("u_posix_blank"), G("Zs") | {9})
    eq("XDigit/U == Nd + Hex_Digit", T("u_posix_xdigit"), G("Nd") | T("is_hex_digit"))
    eq("Graph/U == not(White_Space + Cc + Cs + Cn)", T("u_posix_graph"),
       ALL - (T("is_white_space") | G("Cc", "Cs", "Cn")))
    eq("Print/U == (Graph/U + Blank/U) - Cntrl/U", T("u_posix_print"),
       (T("u_posix_graph") | T("u_posix_blank")) - G("Cc"))
    eq("ASCII/U == 0-7F", T("u_posix_ascii"), set(range(0x80)))
    eq("IsLowercase ⊇ gc Ll", lw | G("Ll"), lw)
    eq("IsUppercase ⊇ gc Lu", up | G("Lu"), up)
    eq("IsAlphabetic ⊇ L + Nl", al | G("Lu", "Ll", "Lt", "Lm", "Lo", "Nl"), al)
    eq("javaJavaIdentifierStart ⊆ javaJavaIdentifierPart",
       T("java_java_identifier_start") & T("java_java_identifier_part"), T("java_java_identifier_start"))
    eq("javaUnicodeIdentifierStart ⊆ javaUnicodeIdentifierPart",
       T("java_unicode_identifier_start") & T("java_unicode_identifier_part"), T("java_unicode_identifier_start"))
    eq("javaIdentifierIgnorable ⊆ javaJavaIdentifierPart",
       T("java_identifier_ignorable") & T("java_java_identifier_part"), T("java_identifier_ignorable"))
    eq("javaIdentifierIgnorable == 0-8 E-1B 7F-9F + Cf", T("java_identifier_ignorable"),
       set(range(0, 9)) | set(range(0xE, 0x1C)) | set(range(0x7F, 0xA0)) | G("Cf"))
    eq("javaJavaIdentifierStart == L + Nl + Sc + Pc (+ other?)", T("java_java_identifier_start"),
       G("Lu", "Ll", "Lt", "Lm", "Lo", "Nl", "Sc", "Pc"))
    eq("IsEmoji_Presentation ⊆ IsEmoji", T("is_emoji_presentation") & T("is_emoji"), T("is_emoji_presentation"))
    eq("IsEmoji_Modifier ⊆ IsEmoji_Component", T("is_emoji_modifier") & T("is_emoji_component"),
       T("is_emoji_modifier"))
    txt = "\n".join(log) + "\n"
    with open(os.path.join(PROBES, "p30_compare.txt"), "wb") as f:
        f.write(txt.encode("utf-8"))
    print(txt)


if __name__ == "__main__":
    main()
