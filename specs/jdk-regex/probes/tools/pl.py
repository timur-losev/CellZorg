# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probe driver for specs/jdk-regex.
# Sends Painless scripts to the reference node (POST /_scripts/painless/_execute
# on 127.0.0.1:9250 only) and records request and response verbatim.
# No JDK or Elasticsearch source code is reproduced here.
import json
import os
import sys
import time
import urllib.request
import urllib.error

URL = "http://127.0.0.1:9250/_scripts/painless/_execute"
HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(os.path.dirname(HERE))
COUNT = [0]


def execute(source, params=None):
    body = {"script": {"source": source}}
    if params is not None:
        body["script"]["params"] = params
    data = json.dumps(body).encode("utf-8")
    req = urllib.request.Request(URL, data=data, method="POST",
                                 headers={"Content-Type": "application/json"})
    COUNT[0] += 1
    try:
        with urllib.request.urlopen(req, timeout=30) as r:
            return json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        return json.loads(e.read().decode("utf-8"))


def redact(obj):
    """Replace JVM stack frames in script_stack with a placeholder so the
    stored probe output records only observable script-level data, not the
    names of JDK-internal classes."""
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            if k == "script_stack" and isinstance(v, list):
                frames = [x for x in v if "/" in x and ".java:" in x]
                rest = [x for x in v if x not in frames]
                if frames:
                    out[k] = ["<%d JVM frame(s) redacted>" % len(frames)] + rest
                else:
                    out[k] = v
            else:
                out[k] = redact(v)
        return out
    if isinstance(obj, list):
        return [redact(x) for x in obj]
    return obj


def short(resp):
    """Compact rendering: the result, or the innermost error type/reason."""
    if "result" in resp:
        return "OK " + json.dumps(resp["result"], ensure_ascii=False)
    err = resp.get("error", {})
    parts = []
    cur = err
    while isinstance(cur, dict) and cur:
        parts.append("%s: %s" % (cur.get("type"), cur.get("reason")))
        cur = cur.get("caused_by")
    return "ERR " + " || ".join(parts)


def run_cases(name, cases, raw=False):
    """cases: list of (label, source[, params]). Writes probes/<name>.txt
    (compact) and probes/<name>.jsonl (raw responses)."""
    lines = []
    raws = []
    for c in cases:
        label, src = c[0], c[1]
        params = c[2] if len(c) > 2 else None
        resp = execute(src, params)
        s = short(resp)
        lines.append("## %s\n%s\n=> %s\n" % (label, src, s.replace("\r", "\\r")))
        raws.append(json.dumps({"label": label, "source": src, "params": params,
                                "response": redact(resp)}, ensure_ascii=False))
        time.sleep(0.01)
    txt = "\n".join(lines)
    with open(os.path.join(OUT, name + ".txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write(txt)
    with open(os.path.join(OUT, name + ".jsonl"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(raws) + "\n")
    sys.stdout.write(txt)
    sys.stdout.write("\n[requests so far: %d]\n" % COUNT[0])


def jstr(s):
    """Painless single-quoted string literal for s (escapes \\ and ')."""
    return "'" + s.replace("\\", "\\\\").replace("'", "\\'") + "'"


# ---------------------------------------------------------------------------
# Table mode: one regex literal + one input per row; the script reports all
# find() matches (F), matches() (M) and lookingAt() (L), each on its own
# Matcher.  A match renders as start-end"text"(g1,g2,...) where a group is
# start-end or _ when it did not participate.  LIMIT = the regex read limit
# tripped for that part; EXC = another exception (message shown).

SNIPPET = r"""
String g(def m) {
  String r = m.start() + '-' + m.end() + '"' + m.group() + '"';
  if (m.groupCount() > 0) {
    r += '(';
    for (int i = 1; i <= m.groupCount(); ++i) {
      if (i > 1) { r += ','; }
      r += m.start(i) < 0 ? '_' : (m.start(i) + '-' + m.end(i));
    }
    r += ')';
  }
  return r;
}
String part(def p, String s, int mode, int rs, int re) {
  try {
    def m = p.matcher(s);
    if (rs >= 0) { m.region(rs, re); }
    if (mode == 0) {
      String F = ''; int n = 0;
      while (n < 30 && m.find()) { F += (n > 0 ? ' ' : '') + g(m); n++; }
      return F;
    }
    boolean ok = mode == 1 ? m.matches() : m.lookingAt();
    return ok ? g(m) : 'no';
  } catch (Exception e) {
    String t = e.toString();
    return t.contains('too many characters') ? 'LIMIT' : 'EXC ' + t;
  }
}
def p = PAT;
String s = params.s;
int rs = -1; int re = -1;
if (params.pad.length() > 0) { rs = 0; re = s.length(); s = s + params.pad; }
return 'F[' + part(p, s, 0, rs, re) + '] M[' + part(p, s, 1, rs, re) + '] L[' + part(p, s, 2, rs, re) + ']';
"""


def esc(s, quote=False):
    """Render a Java string readably: controls, lone surrogates, C1 controls
    and non-characters as \\uXXXX; supplementary characters kept as is."""
    out = []
    for ch in s:
        o = ord(ch)
        if o < 0x20 or 0x7f <= o <= 0x9f or 0xd800 <= o <= 0xdfff or o in (0x2028, 0x2029, 0xfeff):
            out.append("\\u%04X" % o)
        elif quote and ch in '"\\':
            out.append("\\" + ch)
        else:
            out.append(ch)
    r = "".join(out)
    return '"' + r + '"' if quote else r


def table(name, rows, modes="FML"):
    """rows: (regex_literal, input[, note]).  Writes probes/<name>.txt."""
    out = []
    raws = []
    for row in rows:
        lit, s = row[0], row[1]
        note = row[2] if len(row) > 2 else ""
        src = SNIPPET.replace("PAT", lit)
        resp = execute(src, {"s": s, "pad": ""})
        res = resp.get("result")
        if res is not None and "LIMIT" in res:
            resp2 = execute(src, {"s": s, "pad": "\u0000" * 400})
            if "result" in resp2:
                res = resp2["result"] + "  {padded+region}"
        if res is None:
            res = short(resp)
        line = "%s  %s  =>  %s%s" % (lit, esc(s, True), esc(res),
                                    ("   # " + note) if note else "")
        out.append(line)
        raws.append(json.dumps({"regex": lit, "input": s, "result": res}))
        time.sleep(0.01)
    txt = "\n".join(out) + "\n"
    with open(os.path.join(OUT, name + ".txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write(txt)
    sys.stdout.write(txt)
    sys.stdout.write("[requests so far: %d]\n" % COUNT[0])


def compile_errors(name, lits):
    """Each lit is a regex literal; report whether it compiles, and if not the
    IllegalArgumentException reason, the PatternSyntaxException reason (line
    separators shown as \\r\\n) and the error index derived from the script
    position (offset - (offset of the opening slash + 1))."""
    out = []
    raws = []
    for lit in lits:
        prefix = "def p = "
        src = prefix + lit + "; return p.pattern() + ' groups=' + p.matcher('').groupCount();"
        resp = execute(src)
        raws.append(json.dumps({"regex": lit, "response": redact(resp)}, ensure_ascii=False))
        if "result" in resp:
            line = "%s  =>  OK %s" % (lit, resp["result"])
        else:
            e = resp.get("error", {})
            off = e.get("position", {}).get("offset")
            idx = off - (len(prefix) + 1) if isinstance(off, int) else None
            c1 = e.get("caused_by", {})
            c2 = c1.get("caused_by", {})
            line = "%s  =>  %s: %s | %s: %s | idx=%s" % (
                lit, c1.get("type"), c1.get("reason"), c2.get("type"),
                json.dumps(c2.get("reason"), ensure_ascii=False), idx)
        out.append(line)
        time.sleep(0.01)
    txt = "\n".join(out) + "\n"
    with open(os.path.join(OUT, name + ".txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write(txt)
    with open(os.path.join(OUT, name + ".jsonl"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(raws) + "\n")
    sys.stdout.write(txt)
    sys.stdout.write("[requests so far: %d]\n" % COUNT[0])


MEMBER_SNIPPET = r"""
def m = PAT.matcher(params.s);
String r = ''; int n = 0;
while (n < 2000 && m.find()) {
  if (m.end() - m.start() != Character.charCount(params.s.codePointAt(m.start()))) { r += '!len' + (m.end() - m.start()); }
  r += Integer.toHexString(params.s.codePointAt(m.start())).toUpperCase() + ' '; n++;
}
return r;
"""


def members(name, rows, pad_each=False):
    """rows: (class_literal, candidate_codepoints list).  Reports which
    candidates the class matches (each candidate is a separate find())."""
    out = []
    for lit, cps in rows:
        s = "".join(chr(c) for c in cps)
        resp = execute(MEMBER_SNIPPET.replace("PAT", lit), {"s": s})
        if "result" in resp:
            got = resp["result"].split()
            yes = got
            no = ["%X" % c for c in cps if ("%X" % c) not in got]
            line = "%s  YES: %s  NO: %s" % (lit, " ".join(yes), " ".join(no))
        else:
            line = "%s  %s" % (lit, short(resp))
        out.append(line)
        time.sleep(0.01)
    txt = "\n".join(out) + "\n"
    with open(os.path.join(OUT, name + ".txt"), "w", encoding="utf-8", newline="\n") as f:
        f.write(txt)
    sys.stdout.write(txt)
    sys.stdout.write("[requests so far: %d]\n" % COUNT[0])
