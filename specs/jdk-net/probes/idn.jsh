// IDN probe: java.net.IDN.toUnicode(String) and toASCII(String), flag 0.
// Output lines: expression<TAB>result. Strings are printed in double quotes with every
// char outside U+0020..U+007E (and '"' and '\') written as \uXXXX (UTF-16 units).
// "(=input)" marks a result equal to the input; "len=N" gives the result length.
/open prelude.jsh
static String esc(String s) {
  if (s == null) return "null";
  StringBuilder sb = new StringBuilder("\"");
  for (char c : s.toCharArray()) {
    if (c < 0x20 || c > 0x7e || c == '"' || c == (char) 92) sb.append(String.format("\\u%04X", (int) c));
    else sb.append(c);
  }
  return sb.append('"').toString();
}
static void U(String in) {
  String r;
  try {
    String o = IDN.toUnicode(in);
    r = esc(o) + (o.equals(in) ? " (=input)" : "") + (o.length() > 40 ? " len=" + o.length() : "");
  } catch (Throwable t) { r = "EX " + t.getClass().getName() + ": " + esc(t.getMessage()); }
  System.out.println("toUnicode(" + esc(in) + ")\t" + r);
}
static void A(String in) {
  String r;
  try {
    String o = IDN.toASCII(in);
    r = esc(o) + (o.equals(in) ? " (=input)" : "") + (o.length() > 40 ? " len=" + o.length() : "");
  } catch (Throwable t) { r = "EX " + t.getClass().getName() + ": " + esc(t.getMessage()); }
  System.out.println("toASCII(" + esc(in) + ")\t" + r);
}
static void UA(String... in) { for (String s : in) U(s); }
static void AA(String... in) { for (String s : in) A(s); }

h("## 1. null, empty, dots only");
p("toUnicode(null)", () -> IDN.toUnicode(null));
p("toASCII(null)", () -> IDN.toASCII(null));
UA("", ".", "..", "...", "\u3002", "\u3002\u3002", "\uFF0E", "\uFF61", ".\u3002\uFF0E\uFF61");

h("## 2. ASCII labels without the ACE prefix");
UA("a", "A", "com", "COM", "ABC.Def", "a.b.c", ".com", "com.", ".com.", "a..b", "-a", "a-", "a_b", "a b", "a/b", "*", "*.ck", "!", "123", "a\u0000b", "a\u007Fb", "xn-", "xn-p1ai", "x--p1ai", "ab--p1ai");

h("## 3. label separators (ASCII labels)");
UA("a\u3002b", "a\uFF0Eb", "a\uFF61b", "A\u3002B", "a\uFE52b", "a\u2024b", "a\uFE12b", "a\u0701b", "a\u00B7b", "a\u2E3Cb", "a\u3002b.c\uFF0Ed\uFF61e");

h("## 4. label separators (ACE labels)");
UA("xn--p1ai.xn--p1ai", "xn--p1ai\u3002xn--p1ai", "xn--p1ai\uFF0Exn--p1ai", "xn--p1ai\uFF61xn--p1ai",
   "xn--p1ai\uFE52xn--p1ai", "xn--p1ai\u2024xn--p1ai",
   "abc\u3002xn--p1ai", "xn--p1ai\u3002abc", "ABC\u3002xn--p1ai", "xn--p1ai\u3002", "\u3002xn--p1ai", "xn--p1ai.", ".xn--p1ai", ".xn--p1ai.",
   "xn--p1ai..xn--p1ai", "xn--p1ai\u3002\u3002xn--p1ai", "abc\u3002def.xn--p1ai", "a.b\u3002xn--p1ai\uFF61c");

h("## 5. mixed good and failing labels");
UA("xn--zz!.xn--p1ai", "xn--p1ai.xn--zz!", "xn--p1ai.xn--zca", "xn--zca.xn--p1ai", "xn--p1ai\u3002xn--zz!", "xn--p1ai.\u00C4BC", "\u00C4BC.xn--p1ai", "xn--p1ai.\uD800");

h("## 6. valid ACE labels");
UA("xn--55qx5d", "xn--p1ai", "xn--fiqs8s", "xn--j1amh", "xn--90a3ac", "xn--mgbaam7a8h", "xn--zckzah", "xn--o3cw4h",
   "xn--3e0b707e", "xn--kpry57d", "xn--4dbrk0ce", "xn--mgba3a4f16a", "xn--mgba3a4fra", "xn--9ca", "xn--abc-dma",
   "xn--55qx5d.xn--j6w193g", "www.xn--55qx5d.cn", "xn--55qaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "xn--4gqcdefghijklmnop6arstu", "xn--mgb0j", "xn--9ca32wba");

h("## 7. ACE prefix and digit case");
UA("XN--P1AI", "Xn--p1ai", "xN--p1ai", "xn--P1AI", "xn--P1ai", "XN--55QX5D", "xn--55QX5D", "XN--ABC-DMA", "xn--ABC-dma", "XN--9CA");

h("## 8. malformed punycode");
UA("xn--", "xn--a", "xn---", "xn----", "xn--a-", "xn--ab-", "xn--abc-", "xn--ABC-", "xn--a!b", "xn--zz!", "xn--55qx5d!", "xn--55qx5d-",
   "xn--p1ai-", "xn--p1ai-a", "xn--99999999999999a", "xn--zzzzzzzzzzzzzzzzzz", "xn--zzzzzzz", "xn--a-b-c", "xn---p1ai", "xn--p1ai--",
   "xn--a b-dma", "xn--a.b-dma", "xn-- -bga", "xn--p1ai\u00E9", "xn--\u00E9", "xn--_", "xn--0", "xn--9", "xn--90", "xn--a0");

h("## 9. round-trip failures (punycode decodes, ToASCII would not map back)");
UA("xn--zca", "xn--bc-3fa", "xn--9ca7331kdae", "xn--s0ai", "xn--9ca1619j", "xn--ABC-dma", "xn--ab-cja0003a", "xn--ab-5da5v",
   "xn--9ca3620v", "xn--ab-cja0439b");

h("## 10. decoded label prohibited / unassigned / bidi-invalid");
UA("xn--ib9b", "xn--a-9z5g", "xn--e28h", "xn--tma", "xn--cj7a", "xn--9ca73d", "xn--9ca322v", "xn--zn7c", "xn--1n7c", "xn--0y0c",
   "xn--1426e", "xn--eua", "xn--a-zhc", "xn--1-ymc", "xn--1-zmc");

h("## 11. non-ASCII input labels");
UA("\u516C\u53F8", "\u0440\u0444", "\u0420\u0424", "\u00C4BC", "\u00E4bc", "\uFF21\uFF22\uFF23", "\uFF41\uFF42\uFF43", "\u00DF", "\uFB01",
   "\u3000", "a\u00ADb", "\u0221", "\u0237", "\uD800", "a\uDC00b", "\uDC00\uD800", "\uD83D\uDE00", "\uD835\uDC00", "\uE000", "\uFFFD",
   "\u0627" + "1", "1\u0627", "\u05D0a", "\u516C\u53F8.xn--p1ai", "xn--p1ai.\u516C\u53F8", "\u516C\u53F8\u3002\u9999\u6E2F", "a\u0000\u00E9");

h("## 12. fullwidth / compatibility forms of the ACE prefix");
UA("\uFF58\uFF4E--p1ai", "\uFF38\uFF2E--p1ai", "\uFF58\uFF4E\uFF0D\uFF0Dp1ai", "xn--\uFF50\uFF11\uFF41\uFF49", "\uFF58n--55qx5d", "xn\u00AD--p1ai", "\uFF58\uFF4E--zca");

h("## 13. lengths");
String a63 = "a".repeat(63), a64 = "a".repeat(64);
UA(a63, a64, "a".repeat(300), a64 + ".xn--p1ai", "xn--p1ai." + a64);
UA("xn--" + "a".repeat(55) + "-u3e", "xn--" + "a".repeat(56) + "-v6e", "xn--" + "a".repeat(57) + "-w9e",
   "xn--" + "a".repeat(55) + "-u3e.xn--p1ai", "xn--" + "a".repeat(56) + "-v6e.xn--p1ai");
String many = String.join(".", Collections.nCopies(40, "xn--p1ai"));
U(many);
String many2 = String.join(".", Collections.nCopies(5, a63)) + ".xn--p1ai";
U(many2);
p("toUnicode(5 x 63 a + .xn--p1ai).length()", () -> IDN.toUnicode(many2).length());

h("## 14. toASCII (supporting the round-trip analysis)");
AA("", ".", "..", "a..b", "com.", ".com", "a", "ABC", "\u516C\u53F8", "\u0440\u0444", "\u0420\u0424", "\u00DF", "\u00C4bc", "\u00E4bc",
   "\uFF41\uFF42\uFF43\u00E9", "\uFF41\uFF42\uFF43", "\uFB01\u00E9", "xn--p1ai", "XN--P1AI", "xn--zz!", "a\u3002b", "\u516C\u53F8\u3002\u9999\u6E2F",
   "\u516C\u53F8\uFF61\u9999\u6E2F", "a\u200Db\u00E9", "a\u00ADb\u00E9", "\uD835\uDC00\u00E9", "ABC\u00E9", "abc", "\u3000\u00E9",
   "\uD800", "\uD83D\uDE00", "\u0221", "\u0237", "\uFFFD", "\uE000", "\u0340", "\u0627" + "1", "1\u0627", "\u0627\u0661", "\u05D0a",
   "a b", "a_b", "-a", "xn--abc", "xn--\u00E9", "XN--\u00E9", "\uFF58\uFF4E--\u00E9", "\u0080", "a\u0000b", "a\u0000\u00E9",
   a63, a64, "a".repeat(55) + "\u00E9", "a".repeat(56) + "\u00E9", a64 + ".com", "\u516C".repeat(30));
String longDomain = String.join(".", Collections.nCopies(5, a63));
p("toASCII(5 x 63 a).length()", () -> IDN.toASCII(longDomain).length());
h("## 15. supplementary planes, sigma, ZWNJ, trailing fullwidth dots");
UA("xn--j50i", "xn--hj8c", "xn--ci8c", "xn--3xa", "xn--4xa", "xn--ab-cja6992a", "xn--mgba8e", "a\uFF0E", "\uFF0Ea", "\uD840\uDC00", "\uD801\uDC00");
AA("\uD840\uDC00", "\uD801\uDC00", "\uD801\uDC28", "\u03C2", "a\u200Cb\u00E9");
/exit
