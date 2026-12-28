/open prelude.jsh
import java.security.spec.*;
// SecretKeyFactory "PBKDF2WithHmacSHA512": generateSecret(new PBEKeySpec(pw, salt, iterations, keyBits)).getEncoded().
// A vector line is  PB<TAB>q(password)<TAB>utf16-units-hex<TAB>salt-hex<TAB>iterations<TAB>keyBits<TAB>result
// where utf16-units-hex is the password's chars as 4-hex-digit UTF-16 units ("-" for a null password) and result is
// the derived key hex (with algorithm/format/length), or EX ... . pbkdf2_check.py re-derives these independently.
static String units(char[] pw) { if (pw == null) return "-"; StringBuilder sb = new StringBuilder(); for (char c : pw) sb.append(String.format("%04x", (int) c)); return sb.length() == 0 ? "(empty)" : sb.toString(); }
static String derive(char[] pw, byte[] salt, int it, int bits) { try { SecretKeyFactory f = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA512"); PBEKeySpec spec = new PBEKeySpec(pw, salt, it, bits); SecretKey k = f.generateSecret(spec); byte[] e = k.getEncoded(); return hex(e) + "  alg=" + k.getAlgorithm() + " fmt=" + k.getFormat() + " bytes=" + e.length; } catch (Throwable t) { return exs(t); } }
static void pb(char[] pw, String saltHex, int it, int bits) { h("PB\t" + (pw == null ? "null" : q(new String(pw))) + "\t" + units(pw) + "\t" + saltHex + "\t" + it + "\t" + bits + "\t" + derive(pw, saltHex.isEmpty() ? new byte[0] : unhex(saltHex), it, bits)); }
static void pb(String pw, String saltHex, int it, int bits) { pb(pw == null ? null : pw.toCharArray(), saltHex, it, bits); }

String S16 = "000102030405060708090a0b0c0d0e0f";
String S32 = "a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff00";
String S64 = "5a".repeat(64);
String[] PWS = { "", "password", "\u00E9", "p\u00E9", "\u043F\u0430\u0440\u043E\u043B\u044C", "\uD83D\uDE00", "a\uD800b", "a\uDC00b", "\uD800", "\u0100", "\u0000", "a\u0000", "\u20AC", "keystore-p@ss w0rd!" };
h("## provider");
h("provider\t" + SecretKeyFactory.getInstance("PBKDF2WithHmacSHA512").getProvider().getName());
h("## main vectors: every password, salts S16 and S32, iterations 10000 and 210000, key bits 128 and 256");
for (String pw : PWS) for (String s : new String[]{S16, S32}) for (int it : new int[]{10000, 210000}) for (int bits : new int[]{128, 256}) pb(pw, s, it, bits);
h("## other key lengths and iteration counts");
for (int bits : new int[]{1, 7, 8, 9, 15, 64, 100, 512, 520, 1024}) pb("password", S16, 10000, bits);
for (int it : new int[]{1, 2}) pb("password", S16, it, 256);
pb("password", S64, 10000, 256);
pb("password", "00", 1, 256);
h("## HMAC zero-pads short keys, so a password and the same password plus trailing NUL chars derive the same key");
pb("a", S16, 10000, 256);
pb("a\u0000", S16, 10000, 256);
pb("a\u0000\u0000", S16, 10000, 256);
h("## null password (PBEKeySpec treats it as empty)");
pb((char[]) null, S16, 10000, 256);
h("## argument errors");
pb("password", "", 10000, 256);
pb("password", S16, 0, 256);
pb("password", S16, -1, 256);
pb("password", S16, 10000, 0);
pb("password", S16, 10000, -8);
{ try { new PBEKeySpec("pw".toCharArray(), null, 1, 256); h("salt null: ok"); } catch (Throwable t) { h("PBEKeySpec(pw, null, 1, 256)\t" + exs(t)); } }
{ try { SecretKeyFactory.getInstance("PBKDF2WithHmacSHA512").generateSecret(new PBEKeySpec("pw".toCharArray())); h("no salt: ok"); } catch (Throwable t) { h("generateSecret(new PBEKeySpec(pw))\t" + exs(t)); } }
{ try { SecretKeyFactory.getInstance("PBKDF2WithHmacSHA512").generateSecret(new PBEKeySpec("pw".toCharArray(), unhex(S16), 1000)); h("no key length: ok"); } catch (Throwable t) { h("generateSecret(new PBEKeySpec(pw, salt, 1000))\t" + exs(t)); } }
h("## the PBEKeySpec does not keep a reference to the caller's char[]");
{ char[] pw = "password".toCharArray(); PBEKeySpec spec = new PBEKeySpec(pw, unhex(S16), 10000, 256); Arrays.fill(pw, 'x'); h("mutated after construction\t" + hex(SecretKeyFactory.getInstance("PBKDF2WithHmacSHA512").generateSecret(spec).getEncoded())); }
/exit
