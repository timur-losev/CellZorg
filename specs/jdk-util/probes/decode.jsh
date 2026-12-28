/open prelude.jsh
h("## bytes 0x80..0xFF, one by one, as the value of k (each line: byte -> code point of the value)");
{ StringBuilder sb = new StringBuilder(); boolean allSame = true; for (int i = 0x80; i <= 0xff; i++) { Properties p = new Properties(); p.load(new ByteArrayInputStream(new byte[]{'k', '=', (byte) i})); String v = p.getProperty("k"); if (v.length() != 1 || v.charAt(0) != i) { allSame = false; sb.append(String.format(" %02X->%s", i, q(v))); } } h("every byte 0x80..0xFF decodes to U+0080..U+00FF of the same value: " + allSame + sb); }
h("## bytes 0x00..0x1F and 0x7F inside a value (between a and b)");
{ boolean allSame = true; StringBuilder sb = new StringBuilder(); for (int i : new int[]{0,1,2,3,4,5,6,7,8,11,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,127}) { Properties p = new Properties(); p.load(new ByteArrayInputStream(new byte[]{'k', '=', 'a', (byte) i, 'b'})); String v = p.getProperty("k"); if (!v.equals("a" + (char) i + "b")) { allSame = false; sb.append(String.format(" %02X->%s", i, q(v))); } } h("bytes 00-08,0B,0E-1F,7F kept verbatim inside a value: " + allSame + sb); }
h("## raw byte inputs");
c(new byte[]{'k', '=', (byte) 0xE9});
c(new byte[]{(byte) 0xE9, '=', 'v'});
c(new byte[]{'k', '=', 0x00, 'x'});
c(new byte[]{0x00, '=', 'v'});
c(new byte[]{'k', 0x00, 'v'});
h("## UTF-8 multi-byte sequences are not decoded: each byte is one char");
c(utf("k=\u00e9"));
c(utf("k=\u20ac"));
c(utf("k=\ud83d\ude00"));
c(utf("\u00e9=v"));
h("## UTF-8 BOM (EF BB BF) is not skipped: it becomes part of the first key");
c(new byte[]{(byte) 0xEF, (byte) 0xBB, (byte) 0xBF, 'k', '=', 'v'});
c(new byte[]{(byte) 0xEF, (byte) 0xBB, (byte) 0xBF, '#', 'c', '\n', 'k', '=', 'v'});
c(new byte[]{(byte) 0xEF, (byte) 0xBB, (byte) 0xBF, '\n', 'k', '=', 'v'});
c(new byte[]{(byte) 0xEF, (byte) 0xBB, (byte) 0xBF, ' ', 'k', '=', 'v'});
{ byte[] bom = {(byte) 0xEF, (byte) 0xBB, (byte) 0xBF}; byte[] body = lat("# plugin descriptor file\nname=x\n"); byte[] b = new byte[3 + body.length]; System.arraycopy(bom, 0, b, 0, 3); System.arraycopy(body, 0, b, 3, body.length); c(b); }
{ byte[] bom = {(byte) 0xEF, (byte) 0xBB, (byte) 0xBF}; byte[] body = lat("name=x\nversion=1\n"); byte[] b = new byte[3 + body.length]; System.arraycopy(bom, 0, b, 0, 3); System.arraycopy(body, 0, b, 3, body.length); c(b); }
h("## UTF-16 BOMs");
c(new byte[]{(byte) 0xFE, (byte) 0xFF, 0, 'k', 0, '=', 0, 'v'});
c(new byte[]{(byte) 0xFF, (byte) 0xFE, 'k', 0, '=', 0, 'v', 0});
h("## which bytes count as white space: leading, as separator, after separator");
for (int ws : new int[]{0x20, 0x09, 0x0C, 0x0B, 0x00, 0x1C, 0x1D, 0x1E, 0x1F, 0x85, 0xA0}) {
  c(new byte[]{(byte) ws, 'k', '=', 'v'});
  c(new byte[]{'k', (byte) ws, 'v'});
  c(new byte[]{'k', '=', (byte) ws, 'v'});
  c(new byte[]{'k', '=', 'v', (byte) ws});
}
h("## a line holding only a non-white-space control byte");
c(new byte[]{0x0B, '\n', 'k', '=', 'v'});
h("## load(Reader) with U+FEFF (a decoded BOM) at the start");
{ Properties p = new Properties(); p.load(new StringReader("\ufeffk=v")); h("load(Reader) \"\\uFEFFk=v\"\t" + dump(p)); }
{ Properties p = new Properties(); p.load(new StringReader("\ufeff#c\nk=v")); h("load(Reader) \"\\uFEFF#c\\nk=v\"\t" + dump(p)); }
h("## load(Reader) passes chars above U+00FF through unchanged");
{ Properties p = new Properties(); p.load(new StringReader("k=\u20ac\u0100")); h("load(Reader) \"k=\\u20AC\\u0100\"\t" + dump(p)); }
summary();
/exit
