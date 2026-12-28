// URLDecoder probe: java.net.URLDecoder.decode(String, Charset UTF_8), and the
// decode(String, "UTF-8") overload checked against it on every D case.
// Output lines: input<TAB>result. Strings are printed in double quotes with every
// UTF-16 unit outside U+0020..U+007E (and '"' and '\') written as \uXXXX.
// A thrown exception prints as EX <class>: <getMessage()>.
// A "DIFF" line would follow a case where decode(s, "UTF-8") gave something else.
/open prelude.jsh
import java.nio.charset.*;
static String esc(String s) {
  if (s == null) return "null";
  StringBuilder sb = new StringBuilder("\"");
  for (char c : s.toCharArray()) {
    if (c < 0x20 || c > 0x7e || c == '"' || c == (char) 92) sb.append(String.format("\\u%04X", (int) c));
    else sb.append(c);
  }
  return sb.append('"').toString();
}
// Exception messages: every UTF-16 unit outside U+0020..U+007E, and '\', is written as \uXXXX; '"' is kept.
static String escm(String s) { if (s == null) return "null"; StringBuilder sb = new StringBuilder(); for (char c : s.toCharArray()) { if (c < 0x20 || c > 0x7e || c == (char) 92) sb.append(String.format("\\u%04X", (int) c)); else sb.append(c); } return sb.toString(); }
static String exs(Throwable t) { return "EX " + t.getClass().getName() + ": " + escm(t.getMessage()); }
static String decC(String s, Charset cs) { try { return esc(URLDecoder.decode(s, cs)); } catch (Throwable t) { return exs(t); } }
static String decN(String s, String n) { try { return esc(URLDecoder.decode(s, n)); } catch (Throwable t) { return exs(t); } }
static void P(String e, X x) { String r; try { Object o = x.run(); r = o instanceof String str ? esc(str) : String.valueOf(o); } catch (Throwable t) { r = exs(t); } System.out.println(e + "\t" + r); }
static int cases = 0, differ = 0;
static void D(String s) {
  cases++;
  String r = decC(s, StandardCharsets.UTF_8), r2 = decN(s, "UTF-8");
  System.out.println(esc(s) + "\t" + r);
  if (!r.equals(r2)) { differ++; System.out.println("  DIFF decode(s, \"UTF-8\"): " + r2); }
}
static String hx(int[] b) { StringBuilder sb = new StringBuilder(); for (int x : b) sb.append('%').append(String.format("%02X", x)); return sb.toString(); }
// Reference model for one run of escaped bytes, written from the Unicode Standard, chapter 3
// (Table 3-7, well-formed UTF-8 byte sequences, and "U+FFFD substitution of maximal subparts"):
// each maximal subpart of an ill-formed sequence, and each byte that cannot start one, becomes one U+FFFD.
static String model(int[] b) {
  StringBuilder sb = new StringBuilder(); int i = 0, n = b.length;
  while (i < n) {
    int c = b[i];
    if (c < 0x80) { sb.append((char) c); i++; continue; }
    int need; int lo1 = 0x80, hi1 = 0xBF; int cp;
    if (c >= 0xC2 && c <= 0xDF) { need = 1; cp = c & 0x1F; }
    else if (c >= 0xE0 && c <= 0xEF) { need = 2; cp = c & 0x0F; if (c == 0xE0) lo1 = 0xA0; if (c == 0xED) hi1 = 0x9F; }
    else if (c >= 0xF0 && c <= 0xF4) { need = 3; cp = c & 0x07; if (c == 0xF0) lo1 = 0x90; if (c == 0xF4) hi1 = 0x8F; }
    else { sb.append('\uFFFD'); i++; continue; }
    int j = 1; boolean ok = true;
    for (; j <= need; j++) {
      if (i + j >= n) { ok = false; break; }
      int x = b[i + j]; int lo = (j == 1) ? lo1 : 0x80, hi = (j == 1) ? hi1 : 0xBF;
      if (x < lo || x > hi) { ok = false; break; }
      cp = (cp << 6) | (x & 0x3F);
    }
    if (ok) { sb.appendCodePoint(cp); i += need + 1; } else { sb.append('\uFFFD'); i += j; }
  }
  return sb.toString();
}
// Observed variant of the same model: after the lead byte ED the second byte may be 80..BF (as after E1..EC);
// a complete 3-byte sequence that then encodes a surrogate code point (ED A0..BF 80..BF) is one U+FFFD for all 3 bytes.
static String model2(int[] b) {
  StringBuilder sb = new StringBuilder(); int i = 0, n = b.length;
  while (i < n) {
    int c = b[i];
    if (c < 0x80) { sb.append((char) c); i++; continue; }
    int need; int lo1 = 0x80, hi1 = 0xBF; int cp;
    if (c >= 0xC2 && c <= 0xDF) { need = 1; cp = c & 0x1F; }
    else if (c >= 0xE0 && c <= 0xEF) { need = 2; cp = c & 0x0F; if (c == 0xE0) lo1 = 0xA0; }
    else if (c >= 0xF0 && c <= 0xF4) { need = 3; cp = c & 0x07; if (c == 0xF0) lo1 = 0x90; if (c == 0xF4) hi1 = 0x8F; }
    else { sb.append('\uFFFD'); i++; continue; }
    int j = 1; boolean ok = true;
    for (; j <= need; j++) {
      if (i + j >= n) { ok = false; break; }
      int x = b[i + j]; int lo = (j == 1) ? lo1 : 0x80, hi = (j == 1) ? hi1 : 0xBF;
      if (x < lo || x > hi) { ok = false; break; }
      cp = (cp << 6) | (x & 0x3F);
    }
    if (ok && cp >= 0xD800 && cp <= 0xDFFF) { sb.append('\uFFFD'); i += 3; }
    else if (ok) { sb.appendCodePoint(cp); i += need + 1; } else { sb.append('\uFFFD'); i += j; }
  }
  return sb.toString();
}
static int mism = 0, mism2 = 0;
static void check(int[] b) {
  String r = URLDecoder.decode(hx(b), StandardCharsets.UTF_8);
  if (!r.equals(model(b))) { mism++; if (mism <= 6) h("  differs from Unicode model: " + hx(b) + "\t" + esc(r) + "\tUnicode model " + esc(model(b))); }
  if (!r.equals(model2(b))) { mism2++; if (mism2 <= 40) h("  MISMATCH observed model: " + hx(b) + "\t" + esc(r) + "\tobserved model " + esc(model2(b))); }
}

h("## 1. plain characters and '+'");
D("");
D("abc");
D("+");
D("a+b");
D("++");
D(" ");
D("a b");
D("~!*'();:@&=$,/?#[]");
D("-_.*");
D("\u00e9");
D("\u20ac");
D("\ud83d\ude00");
D("\ud800");
D("\udc00");
D("a\udc00b");
D("\udc00\ud800");
D("\u0000");
D("\uFFFD");
D("Hello G\u00fcnter");
h("## 2. escapes of ASCII bytes, hex case");
D("%41");
D("%61");
D("%7a%7A");
D("%2B");
D("%2b");
D("%25");
D("%2541");
D("%20");
D("%00");
D("%7F");
D("%0a");
D("%0A");
D("a%41b");
D("%41%42%43");
D("%41+%42");
D("The+string+%C3%BC%40foo-bar");
D("http%3A%2F%2Fexample.com%2Fa%3Fb%3Dc%26d%3De%23f");
h("## 3. escapes of multi-byte UTF-8, hex case");
D("%C3%A9");
D("%c3%a9");
D("%C3%a9");
D("%c3%A9");
D("%E2%82%AC");
D("%e2%82%ac");
D("%F0%9F%98%80");
D("%f0%9f%98%80");
D("%F4%8F%BF%BF");
D("%EF%BB%BF");
D("%EF%BB%BFabc");
D("%EF%BF%BF");
D("%EF%BF%BE");
D("%EF%B7%90");
D("caf%C3%A9+%E2%82%AC%F0%9F%98%80.txt");
D("%C3%A9%C3%A9");
D("\u00e9%C3%A9");
h("## 4. a run of escapes is broken by '+' or by any plain character");
D("%C3+%A9");
D("%C3a%A9");
D("%C3.%A9");
D("%E2%82+%AC");
D("%E2+%82%AC");
D("%F0%9F%98a%80");
D("%F0%9F%98%80%F0%9F%98%80");
D("%C3\u00e9%A9");
D("%C3%2B%A9");
D("%C3%25%A9");
D("%C3%A");
h("## 5. malformed UTF-8: lone continuation bytes, bad leads");
D("%80");
D("%BF");
D("%80%80");
D("%80%80%80");
D("a%80b");
D("%C0");
D("%C1");
D("%F5");
D("%F8");
D("%FC");
D("%FE");
D("%FF");
D("%FF%FE");
D("%FE%FF");
D("%80%41");
D("%FF%41");
h("## 6. malformed UTF-8: truncated sequences (at end, before ASCII escape, before plain char)");
D("%C3");
D("%C3%41");
D("%C3a");
D("%C3%C3%A9");
D("%E2");
D("%E2%82");
D("%E2%82%41");
D("%E2%82a");
D("%E2%41%AC");
D("%E2%82%E2%82%AC");
D("%F0");
D("%F0%9F");
D("%F0%9F%98");
D("%F0%9F%98%41");
D("%F0%9F%98a");
D("%F0%9F%41%80");
D("%F0%41%98%80");
D("%F0%9F%98%F0%9F%98%80");
D("%F1%80%80");
D("%F4%8F%BF");
h("## 7. malformed UTF-8: overlong encodings");
D("%C0%80");
D("%C0%AF");
D("%C1%BF");
D("%C1%81");
D("%E0%80%80");
D("%E0%80%AF");
D("%E0%9F%BF");
D("%E0%A0%80");
D("%F0%80%80%80");
D("%F0%80%80%AF");
D("%F0%8F%BF%BF");
D("%F0%90%80%80");
D("%F8%88%80%80%80");
D("%FC%84%80%80%80%80");
h("## 8. malformed UTF-8: surrogate code points (CESU-8 style)");
D("%ED%A0%80");
D("%ED%AF%BF");
D("%ED%B0%80");
D("%ED%BF%BF");
D("%ED%A0%BD%ED%B8%80");
D("%ED%9F%BF");
D("%ED%A0");
D("%ED%80");
D("%EDa");
h("## 9. malformed UTF-8: above U+10FFFF");
D("%F4%90%80%80");
D("%F4%8F%BF%BF");
D("%F4%BF%BF%BF");
D("%F5%80%80%80");
D("%F7%BF%BF%BF");
D("%F4%90");
D("%F4%90%80");
h("## 10. incomplete trailing escapes");
D("%");
D("a%");
D("%4");
D("a%4");
D("%41%");
D("%41%4");
D("%%");
D("%C3%A9%");
D("%C3%");
D("%C3%A");
D("abc%");
D("+%");
D("%\u00e9");
D("%\ud83d\ude00");
h("## 11. escape followed by non-hex characters");
D("%4g");
D("%g4");
D("%gg");
D("%zz");
D("%G0");
D("%0G");
D("%%%");
D("%%41");
D("%4%41");
D("% 1");
D("%1 ");
D("%  ");
D("%+1");
D("%+F");
D("%+f");
D("%+0");
D("%++");
D("%+-");
D("%-1");
D("%-F");
D("%-f");
D("%-0");
D("%--");
D("%-+");
D("%+");
D("%-");
D("%x1");
D("%0x");
D("%.1");
D("%1.");
D("%\u00e91");
D("%1\u00e9");
D("%\ud83d\ude00");
D("%\ud83d\ude00a");
D("%\ud800a");
D("%a\udc00");
D("%41%4g");
D("%gz");
D("%zg");
D("%g");
D("%zz%4");
D("%\u0000\u0000");
D("%0\u0000");
D("%\\4");
D("%\"4");
D("%4\ud800");
D("%\ufffd0");
D("a%zzb");
D("%zz%");
D("%C3%A9%zz");
D("%+1%-1");
h("## 12. non-ASCII decimal digits and letters inside an escape (Character.digit-style digits)");
D("%\uff10\uff11");
D("%\uff11\uff10");
D("%\uff14\uff11");
D("%\uff21\uff21");
D("%\uff41\uff41");
D("%\uff26\uff26");
D("%\uff27\uff10");
D("%4\uff11");
D("%\u0664\u0661");
D("%\u06f4\u06f1");
D("%\u0966\u0967");
D("%\u096a\u0967");
D("%\u0e54\u0e51");
D("%\u0663\u0663");
D("%\u0660\u0660");
D("%-\u0661");
D("%+\u0661");
D("%\u00b2\u00b3");
D("%\u2460\u2461");
D("%\u2154\u2155");
D("%\u0391\u0392");
D("%\u0430\u0431");
D("%\u0663\u0663\u0663");
D("%\u0663\u0663%\u0663");
D("%\ud835\udfce\ud835\udfcf");
D("%\u0664\u0661%\uff14\uff12");
D("%\u0644\u0661");
D("%\uff23\uff13%\uff41\uff19");

h("## 13. exhaustive scan: every UTF-16 unit c in the first position (\"%\" + c + \"0\") and second position (\"%0\" + c)");
h("##     value read with decode(s, ISO_8859_1) (so the byte is visible as one char); UTF-8 success/failure checked to agree");
{
  for (int pos = 1; pos <= 2; pos++) {
    TreeMap<String, Integer> msgs = new TreeMap<>();
    List<String> ranges = new ArrayList<>();
    int start = -1, startVal = -1, prev = -1, prevVal = -1; int agreeBad = 0; int nOk = 0;
    for (int c = 0; c <= 0xFFFF; c++) {
      String s = pos == 1 ? "%" + (char) c + "0" : "%0" + (char) c;
      int v = -1; String m = null;
      try { String r = URLDecoder.decode(s, StandardCharsets.ISO_8859_1); v = pos == 1 ? (r.charAt(0) >> 4) : (r.charAt(0) & 15); if (r.length() != 1) m = "LEN " + r.length(); }
      catch (Throwable t) { m = t.getClass().getName() + ": " + t.getMessage(); }
      boolean u8ok; String u8m = null; try { URLDecoder.decode(s, StandardCharsets.UTF_8); u8ok = true; } catch (Throwable t) { u8ok = false; u8m = t.getClass().getName() + ": " + t.getMessage(); }
      if (u8ok != (m == null) || (m != null && !m.equals(u8m))) agreeBad++;
      if (m != null) { String expect = "java.lang.IllegalArgumentException: URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: \"" + (char) c + "\" = " + c; String key = m.equals(expect) ? "<the standard message naming c>" : escm(m); msgs.merge(key, 1, Integer::sum); }
      if (m == null) {
        nOk++;
        if (start >= 0 && c == prev + 1 && v == prevVal + 1) { prev = c; prevVal = v; }
        else { if (start >= 0) ranges.add(String.format("U+%04X..U+%04X -> %d..%d", start, prev, startVal, prevVal)); start = c; startVal = v; prev = c; prevVal = v; }
      }
    }
    if (start >= 0) ranges.add(String.format("U+%04X..U+%04X -> %d..%d", start, prev, startVal, prevVal));
    h("position " + pos + ": " + nOk + " units accepted, in " + ranges.size() + " runs of consecutive units with consecutive values:");
    for (String r : ranges) h("  " + r);
    h("position " + pos + ": failure messages, with counts; <the standard message naming c> = IllegalArgumentException: URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: \"<c>\" = <decimal value of c>");
    for (var e : msgs.entrySet()) h("  " + e.getValue() + "\t" + e.getKey());
    h("position " + pos + ": UTF_8 and ISO_8859_1 disagreeing on success or message: " + agreeBad);
  }
}
h("## 14. exhaustive: every pair of printable ASCII chars after '%' that is accepted, other than two hex digits");
{
  StringBuilder sb = new StringBuilder(); int n = 0;
  for (int a = 0x20; a <= 0x7e; a++) for (int b = 0x20; b <= 0x7e; b++) {
    String xy = "" + (char) a + (char) b;
    if (xy.matches("[0-9A-Fa-f]{2}")) continue;
    try { String r = URLDecoder.decode("%" + xy, StandardCharsets.ISO_8859_1); n++; sb.append(' ').append(xy).append("->").append(String.format("%02X", (int) r.charAt(0))); } catch (Throwable t) { }
  }
  h(n + " accepted:" + sb);
}
h("## 14b. exhaustive: for every pair of chars from U+0020..U+007E and a few others after '%' that fails, the message names the first non-hex char of the two");
{
  String extra = "\u0000\u00e9\ud800\udc00\uff10\u0660";
  StringBuilder al = new StringBuilder(); for (int c = 0x20; c <= 0x7e; c++) al.append((char) c); al.append(extra);
  int n = 0, bad = 0;
  for (char a : al.toString().toCharArray()) for (char b : al.toString().toCharArray()) {
    boolean ha = Character.toString(a).matches("[0-9A-Fa-f]"), hb = Character.toString(b).matches("[0-9A-Fa-f]");
    if (ha && hb) continue;
    char named = ha ? b : a; n++;
    String expect = "URLDecoder: Illegal hex characters in escape (%) pattern - not a hexadecimal digit: \"" + named + "\" = " + (int) named;
    try { URLDecoder.decode("%" + a + b, StandardCharsets.UTF_8); bad++; } catch (IllegalArgumentException e) { if (!expect.equals(e.getMessage())) bad++; }
  }
  h("failing pairs checked: " + n + ", with another message: " + bad);
}
h("## 15. exhaustive: every 1-, 2- and 3-byte run of escapes (all 256 values per byte, upper-case hex), against the Unicode U+FFFD maximal-subpart model and the observed model");
{
  mism = 0; mism2 = 0; long n = 0;
  for (int a = 0; a < 256; a++) { check(new int[]{a}); n++; }
  for (int a = 0; a < 256; a++) for (int b = 0; b < 256; b++) { check(new int[]{a, b}); n++; }
  for (int a = 0; a < 256; a++) for (int b = 0; b < 256; b++) for (int c = 0; c < 256; c++) { check(new int[]{a, b, c}); n++; }
  h("runs checked: " + n + ", differing from the Unicode maximal-subpart model: " + mism + ", differing from the observed model (ED rule): " + mism2);
}
h("## 16. 4-, 5- and 6-byte runs over the boundary byte values, against both models");
{
  int[] vals = {0x00, 0x41, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC1, 0xC2, 0xDF, 0xE0, 0xE1, 0xEC, 0xED, 0xEE, 0xEF, 0xF0, 0xF1, 0xF3, 0xF4, 0xF5, 0xF7, 0xF8, 0xFB, 0xFC, 0xFE, 0xFF};
  mism = 0; mism2 = 0; long n = 0;
  for (int a : vals) for (int b : vals) for (int c : vals) for (int d : vals) { check(new int[]{a, b, c, d}); n++; }
  int[] v2 = {0x41, 0x80, 0x90, 0xA0, 0xBF, 0xC2, 0xE0, 0xED, 0xF0, 0xF4, 0xF8, 0xFC, 0xFF};
  for (int a : v2) for (int b : v2) for (int c : v2) for (int d : v2) for (int e : v2) { check(new int[]{a, b, c, d, e}); n++; }
  for (int a : v2) for (int b : v2) for (int c : v2) for (int d : v2) for (int e : v2) for (int f : v2) { check(new int[]{a, b, c, d, e, f}); n++; }
  h("runs checked: " + n + ", differing from the Unicode maximal-subpart model: " + mism + ", differing from the observed model (ED rule): " + mism2);
}
h("## 16b. 2,000,000 random runs of 1..12 escaped bytes (fixed seed), bytes drawn half uniformly, half from the boundary values, against the observed model");
{
  int[] vals = {0x00, 0x41, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC1, 0xC2, 0xDF, 0xE0, 0xE1, 0xEC, 0xED, 0xEE, 0xEF, 0xF0, 0xF1, 0xF3, 0xF4, 0xF5, 0xF7, 0xF8, 0xFB, 0xFC, 0xFE, 0xFF};
  Random rnd = new Random(20261228L); mism = 0; mism2 = 0; int n = 0;
  for (int k = 0; k < 2000000; k++) { int len = 1 + rnd.nextInt(12); int[] b = new int[len]; for (int i = 0; i < len; i++) b[i] = rnd.nextBoolean() ? rnd.nextInt(256) : vals[rnd.nextInt(vals.length)]; check(b); n++; }
  h("runs checked: " + n + ", differing from the observed model: " + mism2);
}
h("## 16c. runs separated by one plain char or '+' are decoded independently: 500,000 random pairs (fixed seed)");
{
  int[] vals = {0x41, 0x80, 0x9F, 0xA0, 0xBF, 0xC2, 0xDF, 0xE0, 0xE2, 0xED, 0xEF, 0xF0, 0xF4, 0xF5, 0xFF};
  Random rnd = new Random(7L); int bad = 0; String seps = "a+.~\u00e9";
  for (int k = 0; k < 500000; k++) {
    int[] x = new int[1 + rnd.nextInt(4)], y = new int[1 + rnd.nextInt(4)];
    for (int i = 0; i < x.length; i++) x[i] = vals[rnd.nextInt(vals.length)];
    for (int i = 0; i < y.length; i++) y[i] = vals[rnd.nextInt(vals.length)];
    char sep = seps.charAt(rnd.nextInt(seps.length()));
    String r = URLDecoder.decode(hx(x) + sep + hx(y), StandardCharsets.UTF_8);
    String m = model2(x) + (sep == '+' ? ' ' : sep) + model2(y);
    if (!r.equals(m)) { bad++; if (bad < 10) h("  MISMATCH " + hx(x) + sep + hx(y)); }
  }
  h("pairs checked: 500000, differing: " + bad);
}
h("## 17. lower-case hex gives the same result as upper-case on every 1- and 2-byte run");
{ int bad = 0; for (int a = 0; a < 256; a++) for (int b = 0; b < 256; b++) { String up = hx(new int[]{a, b}); if (!URLDecoder.decode(up, StandardCharsets.UTF_8).equals(URLDecoder.decode(up.toLowerCase(), StandardCharsets.UTF_8))) bad++; } h("differing: " + bad); }
h("## 18. round trip: decode(encode(x)) == x for every code point except surrogates");
{ int bad = 0; for (int cp = 0; cp <= 0x10FFFF; cp++) { if (cp >= 0xD800 && cp <= 0xDFFF) continue; String s = new String(Character.toChars(cp)); if (!URLDecoder.decode(URLEncoder.encode(s, StandardCharsets.UTF_8), StandardCharsets.UTF_8).equals(s)) bad++; } h("differing: " + bad); }
h("## 19. plain (unescaped) UTF-16 units pass through unchanged: every unit 0..FFFF except '%' and '+', alone and between 'a' and 'b'");
{ int bad = 0; for (int c = 0; c <= 0xFFFF; c++) { if (c == '%' || c == '+') continue; String s = String.valueOf((char) c); if (!URLDecoder.decode(s, StandardCharsets.UTF_8).equals(s)) bad++; if (!URLDecoder.decode("a" + s + "b", StandardCharsets.UTF_8).equals("a" + s + "b")) bad++; } h("differing: " + bad); }
h("## 20. null and other arguments");
P("decode(null, UTF_8)", () -> URLDecoder.decode(null, StandardCharsets.UTF_8));
P("decode(\"a\", (Charset) null)", () -> URLDecoder.decode("a", (Charset) null));
P("decode(\"\", (Charset) null)", () -> URLDecoder.decode("", (Charset) null));
P("decode(null, (Charset) null)", () -> URLDecoder.decode(null, (Charset) null));
P("decode(null, \"UTF-8\")", () -> URLDecoder.decode(null, "UTF-8"));
P("decode(\"a\", (String) null)", () -> URLDecoder.decode("a", (String) null));
P("decode(\"a\", \"bogus\")", () -> URLDecoder.decode("a", "bogus"));
P("decode(\"a+b\", \"bogus\")", () -> URLDecoder.decode("a+b", "bogus"));
P("decode(\"%41\", \"bogus\")", () -> URLDecoder.decode("%41", "bogus"));
P("decode(\"%\", \"bogus\")", () -> URLDecoder.decode("%", "bogus"));
P("decode(\"%zz\", \"bogus\")", () -> URLDecoder.decode("%zz", "bogus"));
P("decode(\"\", \"\")", () -> URLDecoder.decode("", ""));
P("decode(\"a\", \"\")", () -> URLDecoder.decode("a", ""));
P("decode(\"%C3%A9\", \"utf8\")", () -> URLDecoder.decode("%C3%A9", "utf8"));
P("decode(\"%C3%A9\", \"utf-8\")", () -> URLDecoder.decode("%C3%A9", "utf-8"));
P("decode(\"%C3\", \"utf8\")", () -> URLDecoder.decode("%C3", "utf8"));
h("-- " + cases + " D cases; decode(s, \"UTF-8\") differing from decode(s, UTF_8): " + differ);
/exit
