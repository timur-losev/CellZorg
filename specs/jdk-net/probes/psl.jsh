// PSL probe: for every non-ASCII label of the public suffix list bundled in
// httpclient-4.5.14.jar (mozilla/public-suffix-list.txt, a data file), build the
// IDNA2008-style ACE form "xn--" + Punycode(label) with an encoder written from
// RFC 3492 section 6.3, then record IDN.toUnicode(ace). A label "round-trips" when
// toUnicode returns the original Unicode label. Mismatches are listed.
// Output strings use the same \uXXXX escaping as idn.jsh.
/open prelude.jsh
import java.util.zip.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
static String esc(String s) {
  if (s == null) return "null";
  StringBuilder sb = new StringBuilder("\"");
  for (char c : s.toCharArray()) {
    if (c < 0x20 || c > 0x7e || c == '"' || c == (char) 92) sb.append(String.format("\\u%04X", (int) c));
    else sb.append(c);
  }
  return sb.append('"').toString();
}
// RFC 3492 section 5 parameters and section 6.1 bias adaptation.
static int adapt(int delta, int numpoints, boolean first) {
  delta = first ? delta / 700 : delta / 2;
  delta += delta / numpoints;
  int k = 0;
  while (delta > ((36 - 1) * 26) / 2) { delta /= 36 - 1; k += 36; }
  return k + (36 - 1 + 1) * delta / (delta + 38);
}
static char digit(int d) { return (char) (d < 26 ? 'a' + d : '0' + d - 26); }
// RFC 3492 section 6.3 encoding procedure, over code points.
static String puny(String s) {
  int[] cp = s.codePoints().toArray();
  StringBuilder out = new StringBuilder();
  for (int c : cp) if (c < 0x80) out.append((char) c);
  int b = out.length(), h = b;
  if (b > 0) out.append('-');
  int n = 128, delta = 0, bias = 72;
  while (h < cp.length) {
    int m = Integer.MAX_VALUE;
    for (int c : cp) if (c >= n && c < m) m = c;
    delta += (m - n) * (h + 1);
    n = m;
    for (int c : cp) {
      if (c < n) delta++;
      if (c == n) {
        int q = delta;
        for (int k = 36; ; k += 36) {
          int t = k <= bias ? 1 : (k >= bias + 26 ? 26 : k - bias);
          if (q < t) break;
          out.append(digit(t + (q - t) % (36 - t)));
          q = (q - t) / (36 - t);
        }
        out.append(digit(q));
        bias = adapt(delta, h + 1, h == b);
        delta = 0;
        h++;
      }
    }
    delta++; n++;
  }
  return out.toString();
}
h("## encoder self-check (RFC 3492 encoder vs known values)");
for (String[] kv : new String[][]{{"\u516C\u53F8", "55qx5d"}, {"\u0440\u0444", "p1ai"}, {"abc\u00E9", "abc-dma"}, {"\u00DF", "zca"}, {"\uD83D\uDE00", "e28h"}, {"\uD840\uDC00", "j50i"}})
  System.out.println("puny(" + esc(kv[0]) + ")\t" + esc(puny(kv[0])) + (puny(kv[0]).equals(kv[1]) ? " ok" : " MISMATCH expected " + kv[1]));
String jar = "G:/Proj/CellZorg/sources/es-dist/elasticsearch-9.6.0/modules/ingest-common/httpclient-4.5.14.jar";
List<String> rules = new ArrayList<>();
try (ZipFile z = new ZipFile(jar)) {
  BufferedReader r = new BufferedReader(new InputStreamReader(z.getInputStream(z.getEntry("mozilla/public-suffix-list.txt")), StandardCharsets.UTF_8));
  for (String line; (line = r.readLine()) != null; ) {
    line = line.strip();
    if (line.isEmpty() || line.startsWith("//")) continue;
    String rule = line.split("\\s+")[0];
    if (rule.chars().anyMatch(c -> c >= 0x80)) rules.add(rule);
  }
}
h("## non-ASCII rules: " + rules.size());
Set<String> labels = new TreeSet<>();
for (String rule : rules) {
  String x = rule.startsWith("!") ? rule.substring(1) : rule;
  for (String l : x.split("\\.")) if (l.chars().anyMatch(c -> c >= 0x80)) labels.add(l);
}
h("## distinct non-ASCII labels: " + labels.size());
int ok = 0, bad = 0;
List<String> badLines = new ArrayList<>();
for (String l : labels) {
  String ace = "xn--" + puny(l);
  String u = IDN.toUnicode(ace);
  String a;
  try { a = esc(IDN.toASCII(l)); } catch (Throwable t) { a = "EX " + t.getClass().getSimpleName() + ": " + esc(t.getMessage()); }
  if (u.equals(l)) ok++;
  else { bad++; badLines.add("label " + esc(l) + "\tace " + ace + "\ttoUnicode " + esc(u) + (u.equals(ace) ? " (=input)" : "") + "\ttoASCII(label) " + a); }
}
h("## labels whose ACE form toUnicode maps back to the label: " + ok);
h("## labels whose ACE form does NOT come back: " + bad);
for (String s : badLines) System.out.println(s);
int rok = 0;
List<String> badRules = new ArrayList<>();
for (String rule : rules) {
  String x = rule.startsWith("!") ? rule.substring(1) : rule;
  StringBuilder ace = new StringBuilder();
  for (String l : x.split("\\.", -1)) {
    if (ace.length() > 0) ace.append('.');
    ace.append(l.chars().anyMatch(c -> c >= 0x80) ? "xn--" + puny(l) : l);
  }
  String u = IDN.toUnicode(ace.toString());
  if (u.equals(x)) rok++; else badRules.add("rule " + esc(rule) + "\tace " + ace + "\ttoUnicode " + esc(u));
}
h("## whole rules (ACE form, '.'-joined) that come back unchanged: " + rok + " of " + rules.size());
for (String s : badRules) System.out.println(s);
/exit
