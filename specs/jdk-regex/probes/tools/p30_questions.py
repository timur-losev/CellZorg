# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex.
# Small open questions (tables.md section "Open questions answered").
# Writes probes/p30_questions.txt.  No JDK or Elasticsearch source consulted.
import json, os, sys, time
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import execute, short, esc, SNIPPET, MEMBER_SNIPPET

OUT = []


def say(s):
    OUT.append(s)


def match(lit, s, note=""):
    src = SNIPPET.replace("PAT", lit)
    resp = execute(src, {"s": s, "pad": ""})
    res = resp.get("result") if "result" in resp else short(resp)
    say("%s  %s  =>  %s%s" % (lit, esc(s, True), esc(res).replace("\r", "\\r"), ("   # " + note) if note else ""))


def members(lit, cps, sep=""):
    # sep is put between candidates so that adjacent surrogates cannot pair up
    s = sep.join(chr(c) for c in cps)
    resp = execute(MEMBER_SNIPPET.replace("PAT", lit), {"s": s})
    if "result" in resp:
        got = resp["result"].split()
        no = ["%X" % c for c in cps if ("%X" % c) not in got]
        say("%s  on %s%s  YES: %s  NO: %s" % (lit, " ".join("%X" % c for c in cps),
                                              (" (separated by %r)" % sep) if sep else "", " ".join(got), " ".join(no)))
    else:
        say("%s  %s" % (lit, short(resp).replace("\r", "\\r").replace("\n", "\\n")))


def expr(label, src):
    resp = execute(src)
    say("%s  ::  %s  =>  %s" % (label, src, short(resp).replace("\r", "\\r").replace("\n", "\\n")))


def comp(lit):
    prefix = "def p = "
    src = prefix + lit + "; return p.pattern() + ' flags=' + p.flags();"
    resp = execute(src)
    if "result" in resp:
        say("%s  =>  compiles: %s" % (lit, resp["result"]))
        return
    e = resp.get("error", {})
    off = e.get("position", {}).get("offset")
    idx = off - (len(prefix) + 1) if isinstance(off, int) else None
    c1 = e.get("caused_by", {})
    c2 = c1.get("caused_by", {})
    say("%s  =>  %s: %s | %s: %s | idx(from script position)=%s" % (
        lit, c1.get("type"), json.dumps(c1.get("reason"), ensure_ascii=False).replace("\\r", "\\\\r"),
        c2.get("type"), json.dumps(c2.get("reason"), ensure_ascii=False), idx))


def main():
    say("== a. \\p{IsDigit} with and without U")
    for f in ["", "U"]:
        members("/\\p{IsDigit}/" + f, [0x35, 0x660, 0x6F0, 0xFF15, 0x1D7CE, 0xB2, 0xBD, 0x2160, 0x2460])
        members("/\\p{Digit}/" + f, [0x35, 0x660, 0x6F0, 0xFF15, 0x1D7CE, 0xB2, 0xBD, 0x2160, 0x2460])
        members("/\\p{IsNd}/" + f, [0x35, 0x660, 0x6F0, 0xFF15, 0x1D7CE, 0xB2, 0xBD, 0x2160, 0x2460])
    say("")
    say("== b. flags() with U switched off inline")
    for lit in ["/(?U-U)a/", "/(?U)(?-U)a/", "/(?-u)a/U", "/(?-U)a/U", "/(?U)a/", "/(?-U)a/", "/a/U", "/(?u)a/",
                "/(?U)(?-u)a/"]:
        expr(lit + ".flags()", "return %s.flags();" % lit)
    for lit in ["/(?u)(?U)(?-U)a/", "/(?U)(?-U)a/u", "/(?-U)a/uU", "/(?U)(?-U)(?u)a/", "/(?i)(?U)(?-U)a/"]:
        expr(lit + ".flags()", "return %s.flags();" % lit)
    for lit in ["/(?-u)\\u00E9/iU", "/(?U)(?-u)(?i)\\u00E9/", "/(?U)(?-U)(?i)\\u00E9/u", "/(?-U)\\u00E9/iuU",
                "/(?-U)\\u00E9/iU"]:
        members(lit, [0xE9, 0xC9])
    for lit in ["/(?U)(?-U)\\w/", "/(?U)\\w/", "/(?U-U)\\w/", "/(?-U)\\w/U", "/(?-u)\\w/U", "/(?U)(?-U)\\p{Alpha}/",
                "/(?U)(?-U)(?i)\\u00C9/", "/(?U)(?-U)\\b\\w/"]:
        members(lit, [0x61, 0xE9, 0xC9, 0x660])
    say("")
    say("== c. case-insensitive Unicode with \\w and POSIX classes")
    for lit in ["/\\w/iu", "/\\w/i", "/\\w/U", "/\\w/iU", "/\\p{Alpha}/iu", "/\\p{Alpha}/i", "/\\p{Alpha}/iU",
                "/\\p{Lower}/iU", "/\\p{Upper}/iU", "/\\p{Lower}/U", "/\\p{Upper}/U", "/\\p{Lower}/iu",
                "/\\p{Upper}/iu", "/[a-z]/iu", "/[A-Z]/iu", "/k/iu", "/K/iu"]:
        members(lit, [0x212A, 0x41, 0x61, 0x4B, 0x6B, 0x17F, 0x53, 0x73, 0xC9, 0xE9, 0x2160, 0x2170, 0x24B6, 0x1C5])
    say("")
    say("== d. \\p{javaTitleCase} under i")
    for lit in ["/\\p{javaTitleCase}/", "/\\p{javaTitleCase}/i", "/\\p{javaTitleCase}/iu", "/\\p{Lt}/i",
                "/\\p{IsTitlecase}/i", "/\\P{javaTitleCase}/i"]:
        members(lit, [0x61, 0x41, 0x1C5, 0x1C4, 0x1C6, 0x2160, 0x2170, 0x24B6, 0x2B0, 0xAA, 0x1F88])
    say("")
    say("== e. COMMENTS mode between quantifier and suffix")
    for lit, s in [("/a* ?/x", "aaa"), ("/a*?/", "aaa"), ("/a* +/x", "aaa"), ("/a{1} {2}/x", "aa"),
                   ("/a{1} {2}/x", "a"), ("/a{1}{2}/", "aa"), ("/a + ?b/x", "aaab"), ("/a {2}/x", "aa"),
                   ("/a#c\n?/x", "aaa"), ("/(a) ?/x", "aa"), ("/a { 2 }/x", "aa"), ("/a{ 2}/x", "aa"),
                   ("/a{2 }/x", "aa"), ("/a{2, 3}/x", "aaa")]:
        if "\n" in lit:
            continue
        match(lit, s)
    for lit in ["/a* ?/x", "/a{1} {2}/x", "/a { 2 }/x", "/a{ 2}/x", "/a{2 }/x", "/a{2, 3}/x", "/a{1}{2}/",
                "/a* * /x", "/a**/"]:
        comp(lit)
    say("")
    say("== f. error messages and indexes")
    for lit in ["/(?i/", "/(?i-/", "/(?i)(?/", "/\\B{x}/", "/\\b{x}/", "/\\b{g}/", "/\\B{g}/", "/\\p{IsAll}/",
                "/\\p{IsLC}/", "/\\p{IsLD}/", "/\\p{gc=LD}/", "/\\p{gc=LC}/", "/\\p{gc=L}/", "/[&&&&]/",
                "/[&&]/", "/[a-[b]]/", "/[a-&&b]/", "/[a-&]/", "/[a&&&b]/", "/[&&a]/", "/[a&&]/"]:
        comp(lit)
    for lit, s in [("/[a-[b]]/", "a"), ("/[a-[b]]/", "b"), ("/[a-[b]]/", "-"), ("/[a-[b]]/", "["),
                   ("/[a-[b]]/", "]"), ("/[a-[b]]/", "a]"), ("/[a-[b]]/", "-]"), ("/[a-[b]]/", "b]"),
                   ("/[a-&&b]/", "a"), ("/[a-&&b]/", "b"), ("/[a-&&b]/", "-"), ("/[a-&&b]/", "&"),
                   ("/[&&&&]/", "&"), ("/[&&&&]/", "a"), ("/[&&]/", "&"), ("/[a&&]/", "a"), ("/[&&a]/", "a"),
                   ("/[a&&&b]/", "a"), ("/[a&&&b]/", "&")]:
        match(lit, s)
    say("")
    say("== g. acceptance of IsDigit / Digit / IsNd and neighbours")
    for lit in ["/\\p{IsDigit}/", "/\\p{Digit}/", "/\\p{IsNd}/", "/\\p{Nd}/", "/\\p{isDigit}/", "/\\p{Isdigit}/",
                "/\\p{IsDIGIT}/", "/\\p{IsDecimal_Number}/", "/\\p{gc=Nd}/", "/\\p{IsPosixDigit}/"]:
        comp(lit)
    say("")
    say("== extra: \\p{InSurrogates_Area} members")
    members("/\\p{InSurrogates_Area}/", [0x61, 0xD7FF, 0xD800, 0xDB7F, 0xDB80, 0xDBFF, 0xDC00, 0xDFFF, 0xE000], "!")
    members("/\\p{InHigh_Surrogates}/", [0xD800, 0xDB7F, 0xDB80, 0xDC00], "!")
    members("/\\p{InHigh_Private_Use_Surrogates}/", [0xDB7F, 0xDB80, 0xDBFF, 0xDC00], "!")
    members("/\\p{InLow_Surrogates}/", [0xD800, 0xDC00, 0xDFFF], "!")
    members("/\\p{InSurrogates_Area}/", [0x10000, 0x1F600, 0x10FFFF, 0xF0000])
    members("/[\\x{0}-\\x{10FFFF}&&\\P{InSurrogates_Area}]/", [0x61, 0xD800, 0x10000], "")
    txt = "\n".join(OUT) + "\n"
    with open(os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "p30_questions.txt"), "wb") as f:
        f.write(txt.encode("utf-8"))
    sys.stdout.write(txt)


if __name__ == "__main__":
    main()
