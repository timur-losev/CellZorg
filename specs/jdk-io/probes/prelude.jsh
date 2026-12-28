// Probe prelude: helpers only. Exercises the public java.io / javax.crypto API and prints results.
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import javax.crypto.*;
import javax.crypto.spec.*;
// Bytes are printed as lowercase hex without separators. Strings are printed in double quotes:
// 0x20..0x7E literally except '\' as \\ and '"' as \"; every other UTF-16 unit as \uXXXX.
static String hex(byte[] b) { return HexFormat.of().formatHex(b); }
static byte[] unhex(String s) { return HexFormat.of().parseHex(s.replace(" ", "")); }
static String q(String s) { if (s == null) return "null"; StringBuilder sb = new StringBuilder("\""); for (int i = 0; i < s.length(); i++) { char c = s.charAt(i); if (c == '\\') sb.append("\\\\"); else if (c == '"') sb.append("\\\""); else if (c >= 0x20 && c <= 0x7e) sb.append(c); else sb.append(String.format("\\u%04X", (int) c)); } return sb.append('"').toString(); }
// An exception is printed  EX <class>: <message>  where <message> is q(getMessage()) (so null prints as null),
// followed by one  / cause <class>: <message>  per element of the getCause() chain.
static String exs(Throwable t) { StringBuilder sb = new StringBuilder("EX " + t.getClass().getName() + ": " + q(t.getMessage())); for (Throwable c = t.getCause(); c != null; c = c.getCause()) sb.append(" / cause " + c.getClass().getName() + ": " + q(c.getMessage())); return sb.toString(); }
static String rep(String s, int n) { return s.repeat(n); }
static void h(String s) { System.out.println(s); }
// A stream that returns at most one byte per read(byte[],int,int) call, to check results do not depend on read sizes.
static class OneByte extends FilterInputStream { OneByte(InputStream in) { super(in); } public int read(byte[] b, int o, int l) throws IOException { return super.read(b, o, Math.min(l, 1)); } }
