// Plain-java probe (not jshell): null-argument messages of URLDecoder/URLEncoder, and
// that the default charset and -XX:-ShowCodeDetailsInExceptionMessages are the only influences seen.
// Run with the bundled JDK: java UrlNpe.java  (see urlnpe.out.txt for the three runs recorded)
import java.net.*; import java.nio.charset.*;
public class UrlNpe {
  interface X { Object run() throws Throwable; }
  static void p(String e, X x) { try { System.out.println(e + "\t" + x.run()); } catch (Throwable t) { System.out.println(e + "\tEX " + t.getClass().getName() + ": " + t.getMessage()); } }
  public static void main(String[] a) {
    p("decode(null, UTF_8)", () -> URLDecoder.decode(null, StandardCharsets.UTF_8));
    p("decode(\"a\", (String) null)", () -> URLDecoder.decode("a", (String) null));
    p("encode(null, UTF_8)", () -> URLEncoder.encode(null, StandardCharsets.UTF_8));
    p("encode(null, (Charset) null)", () -> URLEncoder.encode(null, (Charset) null));
    p("decode(\"%C3%A9%ED%A0%80%F0%9F%98%80\") as hex code units", () -> URLDecoder.decode("%C3%A9%ED%A0%80%F0%9F%98%80", StandardCharsets.UTF_8).chars().mapToObj(Integer::toHexString).toList());
    p("encode \"\\u00e9\\ud800 \"", () -> URLEncoder.encode("\u00e9\ud800 ", StandardCharsets.UTF_8));
    p("default charset", () -> Charset.defaultCharset());
  }
}
