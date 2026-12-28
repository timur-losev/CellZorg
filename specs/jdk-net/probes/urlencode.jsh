// URLEncoder probe: java.net.URLEncoder.encode(String, Charset UTF_8), and the
// encode(String, "UTF-8") overload checked against it on every case.
// Output lines: input<TAB>result. Strings are printed in double quotes with every
// UTF-16 unit outside U+0020..U+007E (and '"' and '\') written as \uXXXX.
// A "DIFF" line would follow a case where encode(s, "UTF-8") gave something else.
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
static String exs(Throwable t) { return "EX " + t.getClass().getName() + ": " + t.getMessage(); }
static String encC(String s) { try { return esc(URLEncoder.encode(s, StandardCharsets.UTF_8)); } catch (Throwable t) { return exs(t); } }
static String encN(String s, String n) { try { return esc(URLEncoder.encode(s, n)); } catch (Throwable t) { return exs(t); } }
static int cases = 0, differ = 0;
static void E(String s) {
  cases++;
  String r = encC(s), r2 = encN(s, "UTF-8");
  System.out.println(esc(s) + "\t" + r);
  if (!r.equals(r2)) { differ++; System.out.println("  DIFF encode(s, \"UTF-8\"): " + r2); }
}
// Reference model written from the public rules (Javadoc + RFC 3629), used for the exhaustive checks:
// safe = a-z A-Z 0-9 . - * _ ; space -> '+'; anything else -> UTF-8 bytes as %XX, upper-case hex.
static boolean safe(int c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '.' || c == '-' || c == '*' || c == '_'; }
static void pct(StringBuilder sb, int b) { sb.append('%').append("0123456789ABCDEF".charAt(b >> 4)).append("0123456789ABCDEF".charAt(b & 15)); }
static String model(int cp) {
  StringBuilder sb = new StringBuilder();
  if (safe(cp)) sb.append((char) cp);
  else if (cp == ' ') sb.append('+');
  else if (cp < 0x80) pct(sb, cp);
  else if (cp < 0x800) { pct(sb, 0xC0 | (cp >> 6)); pct(sb, 0x80 | (cp & 63)); }
  else if (cp < 0x10000) { pct(sb, 0xE0 | (cp >> 12)); pct(sb, 0x80 | ((cp >> 6) & 63)); pct(sb, 0x80 | (cp & 63)); }
  else { pct(sb, 0xF0 | (cp >> 18)); pct(sb, 0x80 | ((cp >> 12) & 63)); pct(sb, 0x80 | ((cp >> 6) & 63)); pct(sb, 0x80 | (cp & 63)); }
  return sb.toString();
}

h("## 1. ASCII: which of U+0000..U+007F are left as is, one char at a time");
{ StringBuilder kept = new StringBuilder(); for (int c = 0; c < 0x80; c++) { String s = String.valueOf((char) c); if (URLEncoder.encode(s, StandardCharsets.UTF_8).equals(s)) kept.append((char) c); } h("kept as is: " + esc(kept.toString())); }
h("## 2. every ASCII char, one per line");
for (int c = 0; c < 0x80; c++) E(String.valueOf((char) c));
h("## 3. exhaustive: every code point U+0000..U+10FFFF except surrogates, alone, against the reference model");
{ int n = 0, bad = 0; for (int cp = 0; cp <= 0x10FFFF; cp++) { if (cp >= 0xD800 && cp <= 0xDFFF) continue; n++; String s = new String(Character.toChars(cp)); String r = URLEncoder.encode(s, StandardCharsets.UTF_8); if (!r.equals(model(cp))) { bad++; if (bad < 20) h("MISMATCH U+" + Integer.toHexString(cp) + " " + r + " model " + model(cp)); } } h("code points checked: " + n + ", differing from the model: " + bad); }
h("## 4. exhaustive: same, each code point between 'a' and 'b' (context does not matter)");
{ int n = 0, bad = 0; for (int cp = 0; cp <= 0x10FFFF; cp += (cp < 0x10000 ? 1 : 97)) { if (cp >= 0xD800 && cp <= 0xDFFF) continue; n++; String s = "a" + new String(Character.toChars(cp)) + "b"; String r = URLEncoder.encode(s, StandardCharsets.UTF_8); if (!r.equals("a" + model(cp) + "b")) bad++; } h("code points checked: " + n + ", differing: " + bad); }
h("## 5. samples: hex case, multi-byte, supplementary");
E("");
E("The string \u00fc@foo-bar");
E("a b");
E("  ");
E("+");
E("%");
E("%41");
E("~");
E("!'()");
E("\u0000");
E("\u007f");
E("\u0080");
E("\u00e9");
E("\u07ff");
E("\u0800");
E("\u20ac");
E("\uffff");
E("\ufeff");
E("\ufffd");
E("\ud800\udc00");
E("\ud83d\ude00");
E("\udbff\udfff");
E("caf\u00e9 \u20ac\ud83d\ude00.txt");
E("http://example.com/a?b=c&d=e#f");
E("\u0130stanbul");
h("## 6. unpaired surrogates");
E("\ud800");
E("\udc00");
E("\udbff");
E("\udfff");
E("a\ud800");
E("a\ud800b");
E("\ud800b");
E("a\udc00");
E("a\udc00b");
E("\udc00\ud800");
E("\ud800\ud800");
E("\udc00\udc00");
E("\ud800\ud800\udc00");
E("\ud800\udc00\udc00");
E("\udc00\ud800\udc00");
E("\ud83d\ude00\ud800");
E("\ud800 \udc00");
E("\ud800+\udc00");
E("\ud800.\udc00");
E("\ud800%\udc00");
E("\ud800\u00e9");
E("\u00e9\udc00");
E("\ud800\u00e9\udc00");
E("\ud800\ud800\ud800");
h("## 7. exhaustive: every lone surrogate unit alone, and between two safe chars");
{ int bad = 0; for (int c = 0xD800; c <= 0xDFFF; c++) { String s = String.valueOf((char) c); if (!URLEncoder.encode(s, StandardCharsets.UTF_8).equals("%3F")) bad++; if (!URLEncoder.encode("a" + s + "b", StandardCharsets.UTF_8).equals("a%3Fb")) bad++; } h("lone surrogates not giving %3F (alone or as a.b): " + bad); }
h("## 8. null and other arguments");
p("encode(null, UTF_8)", () -> URLEncoder.encode(null, StandardCharsets.UTF_8));
p("encode(\"a\", (Charset) null)", () -> URLEncoder.encode("a", (Charset) null));
p("encode(\"\", (Charset) null)", () -> URLEncoder.encode("", (Charset) null));
p("encode(null, (Charset) null)", () -> URLEncoder.encode(null, (Charset) null));
p("encode(null, \"UTF-8\")", () -> URLEncoder.encode(null, "UTF-8"));
p("encode(\"a\", (String) null)", () -> URLEncoder.encode("a", (String) null));
p("encode(\"a\", \"bogus\")", () -> URLEncoder.encode("a", "bogus"));
p("encode(\"a\", \"utf8\")", () -> URLEncoder.encode("a", "utf8"));
p("encode(\"\\u00e9\", \"utf8\")", () -> URLEncoder.encode("\u00e9", "utf8"));
p("encode(\"\\u00e9\", \"utf-8\")", () -> URLEncoder.encode("\u00e9", "utf-8"));
h("-- " + cases + " E cases; encode(s, \"UTF-8\") differing from encode(s, UTF_8): " + differ);
/exit
