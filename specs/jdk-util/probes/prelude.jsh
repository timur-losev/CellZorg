// Probe prelude: helpers only. Exercises the public java.util.Properties API, prints results.
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
// Input bytes are written in double quotes: 0x20..0x7E literally except '\' as \\ and '"' as \";
// every other byte as \xHH. Output strings: same, but every UTF-16 unit outside 0x20..0x7E as \uXXXX.
static String qin(byte[] b) { StringBuilder sb = new StringBuilder("\""); for (byte x : b) { int c = x & 0xff; if (c == '\\') sb.append("\\\\"); else if (c == '"') sb.append("\\\""); else if (c >= 0x20 && c <= 0x7e) sb.append((char) c); else sb.append(String.format("\\x%02X", c)); } return sb.append('"').toString(); }
static String q(String s) { if (s == null) return "null"; StringBuilder sb = new StringBuilder("\""); for (int i = 0; i < s.length(); i++) { char c = s.charAt(i); if (c == '\\') sb.append("\\\\"); else if (c == '"') sb.append("\\\""); else if (c >= 0x20 && c <= 0x7e) sb.append(c); else sb.append(String.format("\\u%04X", (int) c)); } return sb.append('"').toString(); }
static String dump(Properties p) { TreeMap<String, String> m = new TreeMap<>(); for (String k : p.stringPropertyNames()) m.put(k, p.getProperty(k)); StringBuilder sb = new StringBuilder("{" + m.size() + "}"); for (var e : m.entrySet()) sb.append(' ').append(q(e.getKey())).append('=').append(q(e.getValue())); return sb.toString(); }
static String exs(Throwable t) { return "EX " + t.getClass().getName() + ": " + t.getMessage(); }
static byte[] lat(String s) { return s.getBytes(StandardCharsets.ISO_8859_1); }
static byte[] utf(String s) { return s.getBytes(StandardCharsets.UTF_8); }
// load(InputStream) from a ByteArrayInputStream
static String viaStream(byte[] b) { Properties p = new Properties(); try { p.load(new ByteArrayInputStream(b)); return dump(p); } catch (Throwable t) { return exs(t) + "  partial=" + dump(p); } }
// load(InputStream) from a stream that returns at most one byte per read call
static class OneByte extends FilterInputStream { OneByte(InputStream in) { super(in); } public int read(byte[] b, int o, int l) throws IOException { return super.read(b, o, Math.min(l, 1)); } }
static String viaOneByte(byte[] b) { Properties p = new Properties(); try { p.load(new OneByte(new ByteArrayInputStream(b))); return dump(p); } catch (Throwable t) { return exs(t) + "  partial=" + dump(p); } }
// load(Reader) on the ISO 8859-1 decoding of the same bytes
static String viaReader(byte[] b) { Properties p = new Properties(); try { p.load(new StringReader(new String(b, StandardCharsets.ISO_8859_1))); return dump(p); } catch (Throwable t) { return exs(t) + "  partial=" + dump(p); } }
static int cases = 0, differ = 0;
// c(input): prints  input<TAB>result  for load(InputStream); also checks the one-byte-read and Reader paths agree
static void c(byte[] b) { String r = viaStream(b); cases++; String r1 = viaOneByte(b), r2 = viaReader(b); System.out.println(qin(b) + "\t" + r); if (!r.equals(r1)) { differ++; System.out.println("  DIFF one-byte reads: " + r1); } if (!r.equals(r2)) { differ++; System.out.println("  DIFF load(Reader): " + r2); } }
static void c(String latin1) { c(lat(latin1)); }
static void h(String s) { System.out.println(s); }
static void summary() { System.out.println("-- " + cases + " cases; one-byte-read and load(Reader) results differing from load(InputStream): " + differ); }
