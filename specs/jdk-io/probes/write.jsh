/open prelude.jsh
// DataOutputStream: writeInt, write(byte[]), writeUTF. A writeUTF case line is  q(input)<TAB>hex(bytes) size()=N
// or, on exception,  q(input) or a label<TAB>EX ...  bytes in stream=N size()=N.
static String wu(String s) { ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeUTF(s); d.flush(); byte[] b = bo.toByteArray(); return (b.length > 40 ? "len=" + b.length + " head=" + hex(Arrays.copyOf(b, 8)) + " tail=" + hex(Arrays.copyOfRange(b, b.length - 6, b.length)) : hex(b)) + "  size()=" + d.size(); } catch (Throwable t) { try { d.flush(); } catch (IOException e) {} return exs(t) + "  bytes in stream=" + bo.size() + " size()=" + d.size(); } }
static void w(String s) { h(q(s) + "\t" + wu(s)); }
static void wl(String label, String s) { String r = wu(s); if (r.startsWith("EX ") && r.length() > 400) r = r.substring(0, 400) + "...[" + r.length() + " chars]"; h(label + " (" + s.length() + " chars)\t" + r); }
static String wi(int v) { ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeInt(v); d.flush(); } catch (IOException e) { return exs(e); } return hex(bo.toByteArray()); }

h("## writeInt: four bytes, high byte first");
for (int v : new int[]{0, 1, -1, 0x80, 0x12345678, Integer.MIN_VALUE, Integer.MAX_VALUE, 65536}) h(v + "\t" + wi(v));

h("## write(byte[]): raw bytes, no prefix");
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); d.write(new byte[]{0, 1, (byte) 0x80, (byte) 0xff}); d.write(new byte[0]); d.flush(); h("write({00,01,80,ff}) then write({})\t" + hex(bo.toByteArray()) + "  size()=" + d.size()); }

h("## writeUTF: one char of each class");
w("");
w("a");
w("abc");
w("\u0000");
w("\u0001");
w("\u007F");
w("\u0080");
w("\u00E9");
w("\u07FF");
w("\u0800");
w("\u20AC");
w("\uD7FF");
w("\uE000");
w("\uFEFF");
w("\uFFFD");
w("\uFFFF");
h("## writeUTF: supplementary characters (surrogate pairs) and lone surrogates");
w("\uD83D\uDE00");
w("\uD800\uDC00");
w("\uDBFF\uDFFF");
w("\uD800");
w("\uDBFF");
w("\uDC00");
w("\uDFFF");
w("a\uD800b");
w("\uDC00\uD800");
w("\uDE00\uD83D");
h("## writeUTF: mixed");
w("h\u00E9llo");
w("\u043F\u0430\u0440\u043E\u043B\u044C");
w("a\u0000b");
w("x\u00E9\u20AC\uD83D\uDE00\u0000y");

h("## writeUTF: the 65535-byte limit");
wl("a*65535", rep("a", 65535));
wl("a*65536", rep("a", 65536));
wl("a*70000", rep("a", 70000));
wl("u0080*32767", rep("\u0080", 32767));
wl("u0080*32768", rep("\u0080", 32768));
wl("u0000*32767", rep("\u0000", 32767));
wl("u0000*32768", rep("\u0000", 32768));
wl("u0800*21845", rep("\u0800", 21845));
wl("u0800*21846", rep("\u0800", 21846));
wl("U+1F600*10922", rep("\uD83D\uDE00", 10922));
wl("U+1F600*10923", rep("\uD83D\uDE00", 10923));
wl("a*65533+u00E9", rep("a", 65533) + "\u00E9");
wl("a*65534+u00E9", rep("a", 65534) + "\u00E9");
wl("a*65532+u20AC", rep("a", 65532) + "\u20AC");
wl("a*65533+u20AC", rep("a", 65533) + "\u20AC");
wl("u00E9+a*65534", "\u00E9" + rep("a", 65534));
h("## the exception message for a long string, in full");
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeUTF(rep("a", 65536)); } catch (Throwable t) { String m = t.getMessage(); h("class=" + t.getClass().getName() + " message length=" + (m == null ? -1 : m.length())); h("message=" + q(m)); } }
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeUTF("0123456789" + rep("\u20AC", 30000)); } catch (Throwable t) { h("message=" + q(t.getMessage())); } }
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeUTF("\uD83D\uDE00\u00E9" + rep("b", 70000)); } catch (Throwable t) { h("message=" + q(t.getMessage())); } }
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeUTF(rep("\u0000", 40000)); } catch (Throwable t) { h("message=" + q(t.getMessage())); } }
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeUTF(rep("ab", 5) + "\uD83D" + rep("c", 70000)); } catch (Throwable t) { h("message=" + q(t.getMessage())); } }
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeUTF("abcdefg\uD83D\uDE00" + rep("c", 70000)); } catch (Throwable t) { h("message=" + q(t.getMessage())); } }
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); try { d.writeUTF(rep("c", 70000) + "\uD83D\uDE00abcdefg"); } catch (Throwable t) { h("message=" + q(t.getMessage())); } }
h("## stream state after the exception: write more and look at the bytes");
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); d.writeInt(7); try { d.writeUTF(rep("a", 65536)); } catch (Throwable t) { h(t.getClass().getSimpleName()); } d.writeUTF("z"); d.flush(); h("writeInt(7); writeUTF(a*65536) fails; writeUTF(\"z\")\t" + hex(bo.toByteArray()) + "  size()=" + d.size()); }
h("## writeUTF(null)");
{ DataOutputStream d = new DataOutputStream(new ByteArrayOutputStream()); try { d.writeUTF(null); h("no exception"); } catch (Throwable t) { h(exs(t)); } }

h("## a sequence: writeInt(3); writeUTF(\"k\\u00E9y\"); write({0..9}); writeInt(-2)");
{ ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); d.writeInt(3); d.writeUTF("k\u00E9y"); d.write(new byte[]{0,1,2,3,4,5,6,7,8,9}); d.writeInt(-2); d.flush(); h(hex(bo.toByteArray()) + "  size()=" + d.size()); }
/exit
