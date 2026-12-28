// For each radix, find the length of the "For input string" fragment when an
// invalid character is appended to n valid digits. Reveals digit grouping.
import java.math.*;
static String msg(String s, int r) { try { new BigInteger(s, r); return "OK"; } catch (Exception e) { return e.getMessage(); } }
static String frag(String m) { int a = m.indexOf('"'), b = m.lastIndexOf('"'); return a < 0 ? "?" : m.substring(a + 1, b); }
for (int r = 2; r <= 36; r++) {
  StringBuilder sb = new StringBuilder("radix " + r + ":");
  for (int n = 1; n <= 40; n++) {
    String s = "1".repeat(n) + "!";
    sb.append(' ').append(frag(msg(s, r)).length());
  }
  System.out.println(sb);
}
// suffix format per radix
System.out.println(msg("1!", 10) + " | " + msg("1!", 16) + " | " + msg("1!", 2));
// invalid char at the front of long input, middle, and with leading zeros
System.out.println(msg("!" + "1".repeat(30), 10));
System.out.println(msg("0000!" + "1".repeat(30), 10));
System.out.println(msg("1".repeat(13) + "!" + "1".repeat(13), 10));
System.out.println(msg("\u0660\u0660\u0661!", 10));
System.out.println(msg("00", 10) + " " + msg("-00000000000000000000000000000000000000", 10));
// very long strings: same grouping?
String big = "7".repeat(20000);
System.out.println(new BigInteger(big).bitLength());
System.out.println(msg(big + "!", 10));
System.out.println(msg("!" + big, 10));
System.out.println(msg(big.substring(0, 10000) + "!" + big.substring(0,9999), 10));
System.out.println(msg(big + "!", 16));
System.out.println(msg("-" + big + "-", 10));
System.out.println(msg(big + "+", 10));
/exit
