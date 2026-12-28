/open prelude.jsh
// DataInputStream over a ByteArrayInputStream. A readUTF case line is  hex(input)<TAB>result  remaining=N
// where result is q(string) or EX ..., and remaining is available() afterwards (bytes not consumed).
// Every case is also run over a stream returning one byte per read call; a DIFF line would follow if it differed.
static int cases = 0, differ = 0;
static String ru(InputStream src) { DataInputStream in = new DataInputStream(src); String r; try { r = q(in.readUTF()); } catch (Throwable t) { r = exs(t); } try { int rem = 0; while (in.read() >= 0) rem++; return r + "  remaining=" + rem; } catch (IOException e) { return r + "  remaining=" + exs(e); } }
static void r(String hx) { byte[] b = unhex(hx); String a = ru(new ByteArrayInputStream(b)); String o = ru(new OneByte(new ByteArrayInputStream(b))); cases++; h(hx + "\t" + a); if (!a.equals(o)) { differ++; h("  DIFF one-byte reads: " + o); } }
static void summary() { h("-- " + cases + " readUTF cases; results differing with one-byte reads: " + differ); }

h("## valid: every char class (input is the 2-byte big-endian length, a space, then the bytes)");
r("0000");
r("0003 616263");
r("0001 00");
r("0002 c080");
r("0001 01");
r("0001 7f");
r("0002 c280");
r("0002 c3a9");
r("0002 dfbf");
r("0003 e0a080");
r("0003 e282ac");
r("0003 efbfbf");
r("0006 eda0bdedb880");
r("0003 eda080");
r("0003 edb080");
r("0006 edb880eda0bd");
r("000c d0bfd0b0d180d0bed0bbd18c");
r("000f 78c3a9e282aceda0bdedb880c08079");
h("## length prefix is big-endian and unsigned; bytes after the declared length are left in the stream");
r("0001 616263");
r("0000 61");
h("## overlong and non-shortest forms (accepted or not)");
r("0002 c081");
r("0002 c1bf");
r("0002 c0af");
r("0003 e08080");
r("0003 e081bf");
r("0003 e09fbf");
h("## standard UTF-8 4-byte form");
r("0004 f09f9880");
h("## invalid lead bytes 10xxxxxx and 1111xxxx");
r("0001 80");
r("0001 bf");
r("0001 f0");
r("0001 f7");
r("0001 f8");
r("0001 ff");
r("0002 f080");
r("0003 618062");
r("0004 616263f0");
r("0005 6162636480");
r("000a 61626364656667686980");
r("0004 c28080 61");
r("0005 e282ac 80 61");
r("0007 e282ac e282ac ff");
h("## bad continuation bytes");
r("0002 c241");
r("0002 c2c2");
r("0002 c2ff");
r("0002 c200");
r("0003 e04180");
r("0003 e08041");
r("0003 e0c080");
r("0004 61c24162");
r("0005 6162e04180");
r("0005 6162e08041");
r("0006 c3a9 c3a9 c241");
r("0007 e282ac e282ac c2");
r("0003 61c241");
r("0006 616263e08041");
r("0006 616263e04180");
r("0008 e282ac 61 e282 41 62");
h("## multi-byte char cut off by the declared length (partial character at end)");
r("0001 c2");
r("0001 c280");
r("0002 61c2");
r("0001 e0");
r("0002 e0a0");
r("0002 e0a080");
r("0003 6162e0");
r("0004 6162e0a0");
r("0004 6162e0a080");
r("0005 c3a9 c3a9 c2");
r("0003 c3a9 e2");
r("0004 c3a9 e282");
r("0003 61 e2 41");
r("0002 e241");
h("## invalid lead byte vs partial character: which is reported first");
r("0003 61 80 c2");
r("0003 61 c2 80 80");
r("0002 61f0");
r("0003 c241c2");
r("0003 c2c2c2");
r("0004 80 e0 41 41");
h("## end of stream inside the length or the bytes");
r("");
r("00");
r("0001");
r("0005 616263");
r("ffff");
r("ffff 61");
r("0003 c3a9");
r("0005 80");
r("0005 c241");
r("0005 f09f9880");
summary();

h("## readInt with 0..4 bytes available");
for (String hx : new String[]{"", "01", "0102", "010203", "01020304", "0102030405"}) { DataInputStream in = new DataInputStream(new ByteArrayInputStream(unhex(hx))); String res; try { res = String.valueOf(in.readInt()); } catch (Throwable t) { res = exs(t); } int rem = 0; try { while (in.read() >= 0) rem++; } catch (IOException e) {} h("readInt on \"" + hx + "\"\t" + res + "  remaining=" + rem); }
h("## readFully(byte[n]) with fewer bytes available");
for (String hx : new String[]{"", "01", "010203", "01020304"}) for (int n : new int[]{0, 4}) { byte[] buf = new byte[n]; Arrays.fill(buf, (byte) 0xee); DataInputStream in = new DataInputStream(new ByteArrayInputStream(unhex(hx))); String res; try { in.readFully(buf); res = "ok"; } catch (Throwable t) { res = exs(t); } int rem = 0; try { while (in.read() >= 0) rem++; } catch (IOException e) {} h("readFully(byte[" + n + "]) on \"" + hx + "\"\t" + res + "  buf=" + hex(buf) + "  remaining=" + rem); }
h("## read() at end of stream, repeated, and read(byte[]) at end of stream");
{ DataInputStream in = new DataInputStream(new ByteArrayInputStream(unhex("7f80"))); h("read() x4 on \"7f80\"\t" + in.read() + " " + in.read() + " " + in.read() + " " + in.read()); h("then read(byte[4])\t" + in.read(new byte[4]) + "  read(byte[0])\t" + in.read(new byte[0])); }
h("## readFully(null)");
{ DataInputStream in = new DataInputStream(new ByteArrayInputStream(unhex("01"))); try { in.readFully(null); h("ok"); } catch (Throwable t) { h(exs(t)); } }

h("## round trip of the sequence writeInt(3); writeUTF(\"k\\u00E9y\"); write({0..9}); writeInt(-2)");
{ DataInputStream in = new DataInputStream(new ByteArrayInputStream(unhex("0000000300046bc3a97900010203040506070809fffffffe"))); int a = in.readInt(); String s = in.readUTF(); byte[] b = new byte[10]; in.readFully(b); int z = in.readInt(); h("readInt=" + a + " readUTF=" + q(s) + " readFully=" + hex(b) + " readInt=" + z + " read()=" + in.read()); }
h("## round trip writeUTF -> readUTF for every char U+0000..U+FFFF, one char per string");
{ int bad = 0; for (int c = 0; c <= 0xFFFF; c++) { String s = String.valueOf((char) c); ByteArrayOutputStream bo = new ByteArrayOutputStream(); new DataOutputStream(bo).writeUTF(s); String t = new DataInputStream(new ByteArrayInputStream(bo.toByteArray())).readUTF(); if (!s.equals(t)) bad++; } h("single chars U+0000..U+FFFF not round-tripping: " + bad); }
/exit
