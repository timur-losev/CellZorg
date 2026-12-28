/open prelude.jsh
// Cipher "AES/GCM/NoPadding", SecretKeySpec(key, "AES"), GCMParameterSpec(128, iv), updateAAD(aad) before data.
// A vector line is  GCM<TAB>key<TAB>iv<TAB>aad<TAB>plaintext<TAB>output  (all hex; aad "-" means updateAAD not called).
// gcm_check.py re-computes every GCM line with an independent AES-GCM implementation.
static Cipher cipher(int mode, byte[] key, byte[] iv, byte[] aad) throws Exception { Cipher c = Cipher.getInstance("AES/GCM/NoPadding"); c.init(mode, new SecretKeySpec(key, "AES"), new GCMParameterSpec(128, iv)); if (aad != null) c.updateAAD(aad); return c; }
static byte[] seal(byte[] key, byte[] iv, byte[] aad, byte[] pt) throws Exception { return cipher(Cipher.ENCRYPT_MODE, key, iv, aad).doFinal(pt); }
static void v(String key, String iv, String aad, String pt) throws Exception { byte[] out = seal(unhex(key), unhex(iv), aad.equals("-") ? null : unhex(aad), unhex(pt)); h("GCM\t" + key + "\t" + iv + "\t" + aad + "\t" + (pt.isEmpty() ? "(empty)" : pt) + "\t" + hex(out) + "\t(pt " + unhex(pt).length + " bytes, out " + out.length + " bytes)"); }
static byte[] flip(byte[] b, int i) { byte[] c = b.clone(); c[i < 0 ? c.length + i : i] ^= 0x01; return c; }
static byte[] cat(byte[] a, byte[] b) { byte[] c = Arrays.copyOf(a, a.length + b.length); System.arraycopy(b, 0, c, a.length, b.length); return c; }
// The program's write side: writeInt(3); writeUTF("k\u00E9y"); write(ten bytes 00..09); writeInt(-2)
static void writeSeq(DataOutputStream d) throws IOException { d.writeInt(3); d.writeUTF("k\u00E9y"); d.write(new byte[]{0,1,2,3,4,5,6,7,8,9}); d.writeInt(-2); }
static byte[] plainSeq() throws IOException { ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); writeSeq(d); d.flush(); return bo.toByteArray(); }
// The program's read side over DataInputStream(CipherInputStream(ByteArrayInputStream(bytes), cipher)): readInt,
// readUTF, readFully(byte[10]), readInt, read(). Prints each value, or the step that threw and the exception, then
// what a further read() and close() do.
static String readSeq(byte[] bytes, Cipher c) { DataInputStream in = new DataInputStream(new CipherInputStream(new ByteArrayInputStream(bytes), c)); StringBuilder sb = new StringBuilder(); String step = "readInt#1";
  try { sb.append("readInt=" + in.readInt()); step = "readUTF"; sb.append(" readUTF=" + q(in.readUTF())); step = "readFully(10)"; byte[] b = new byte[10]; in.readFully(b); sb.append(" readFully=" + hex(b)); step = "readInt#2"; sb.append(" readInt=" + in.readInt()); step = "read()"; sb.append(" read()=" + in.read()); }
  catch (Throwable t) { sb.append((sb.length() == 0 ? "" : " ") + "THROWS at " + step + ": " + exs(t)); try { sb.append(" | then read()=" + in.read()); } catch (Throwable t2) { sb.append(" | then read(): " + exs(t2)); } }
  try { in.close(); sb.append(" | close() ok"); } catch (Throwable t) { sb.append(" | close(): " + exs(t)); }
  return sb.toString(); }
static String oneShot(byte[] bytes, Cipher c) { try { return "doFinal ok: " + hex(c.doFinal(bytes)); } catch (Throwable t) { return "doFinal " + exs(t); } }

String K128 = "000102030405060708090a0b0c0d0e0f";
String K256 = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
String IV = "cafebabefacedbaddecaf888";
String AAD = "a1b2c3d4e5f60718293a4b5c6d7e8f90112233445566778899aabbccddeeff00";
String SEQ = hex(plainSeq());

h("## provider");
h("provider\t" + Cipher.getInstance("AES/GCM/NoPadding").getProvider().getName());
h("## one-shot vectors: output is ciphertext (same length as plaintext) followed by the 16-byte tag");
for (String k : new String[]{K128, K256}) { v(k, IV, AAD, ""); v(k, IV, AAD, "00"); v(k, IV, AAD, "616263"); v(k, IV, AAD, "000102030405060708090a0b0c0d0e0f"); v(k, IV, AAD, "000102030405060708090a0b0c0d0e0f10"); v(k, IV, AAD, "54686520717569636b2062726f776e20666f78206a756d7073206f76657220746865206c617a7920646f672e2054686520717569636b2062726f776e20666f78"); v(k, IV, AAD, SEQ); v(k, IV, "-", SEQ); v(k, IV, "", SEQ); v(k, IV, AAD.substring(0, 32), SEQ); }
h("## the sequence plaintext used below (writeInt(3); writeUTF(\"k\\u00E9y\"); write(00..09); writeInt(-2))");
h("SEQ\t" + SEQ);

h("## CipherOutputStream(ByteArrayOutputStream) under a DataOutputStream equals one-shot doFinal");
for (String k : new String[]{K128, K256}) {
  ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(new CipherOutputStream(bo, cipher(Cipher.ENCRYPT_MODE, unhex(k), unhex(IV), unhex(AAD)))); writeSeq(d); d.flush(); int beforeClose = bo.size(); d.close();
  String streamed = hex(bo.toByteArray()), once = hex(seal(unhex(k), unhex(IV), unhex(AAD), plainSeq()));
  h("key " + k.length() * 4 + " bits\tstreamed=" + streamed + "\tequal to doFinal: " + streamed.equals(once) + "\t(bytes in sink after flush() but before close(): " + beforeClose + ")"); }
{ byte[] big = new byte[100000]; for (int i = 0; i < big.length; i++) big[i] = (byte) (i * 31 + 7);
  ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(new CipherOutputStream(bo, cipher(Cipher.ENCRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD)))); d.writeInt(big.length); for (int i = 0; i < big.length; i += 777) d.write(big, i, Math.min(777, big.length - i)); d.close();
  byte[] once = seal(unhex(K256), unhex(IV), unhex(AAD), cat(new byte[]{0, 1, (byte) 0x86, (byte) 0xa0}, big));
  h("100004-byte payload written in 777-byte pieces\tstreamed " + bo.size() + " bytes, equal to doFinal: " + Arrays.equals(bo.toByteArray(), once)); }

byte[] CT256 = seal(unhex(K256), unhex(IV), unhex(AAD), plainSeq());
byte[] CT128 = seal(unhex(K128), unhex(IV), unhex(AAD), plainSeq());
byte[] WRONGK = flip(unhex(K256), 0);
h("## decryption through DataInputStream(CipherInputStream(ByteArrayInputStream(bytes), cipher))");
h("correct key 256\t" + readSeq(CT256, cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("correct key 128\t" + readSeq(CT128, cipher(Cipher.DECRYPT_MODE, unhex(K128), unhex(IV), unhex(AAD))));
h("wrong key (one bit)\t" + readSeq(CT256, cipher(Cipher.DECRYPT_MODE, WRONGK, unhex(IV), unhex(AAD))));
h("wrong key (128-bit key on 256 data)\t" + readSeq(CT256, cipher(Cipher.DECRYPT_MODE, unhex(K128), unhex(IV), unhex(AAD))));
h("last tag byte flipped\t" + readSeq(flip(CT256, -1), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("first tag byte flipped\t" + readSeq(flip(CT256, CT256.length - 16), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("first ciphertext byte flipped\t" + readSeq(flip(CT256, 0), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("wrong aad\t" + readSeq(CT256, cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), flip(unhex(AAD), 3))));
h("aad not supplied\t" + readSeq(CT256, cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), null)));
h("wrong iv\t" + readSeq(CT256, cipher(Cipher.DECRYPT_MODE, unhex(K256), flip(unhex(IV), 11), unhex(AAD))));
h("last byte removed\t" + readSeq(Arrays.copyOf(CT256, CT256.length - 1), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("trailing 00 appended\t" + readSeq(cat(CT256, new byte[1]), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("trailing 16 bytes appended\t" + readSeq(cat(CT256, new byte[16]), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("tag appended twice\t" + readSeq(cat(CT256, Arrays.copyOfRange(CT256, CT256.length - 16, CT256.length)), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
for (int n : new int[]{0, 1, 15, 16, 17}) h("input of " + n + " bytes (prefix of the ciphertext)\t" + readSeq(Arrays.copyOf(CT256, n), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
{ byte[] e = seal(unhex(K256), unhex(IV), unhex(AAD), new byte[0]); h("valid encryption of empty plaintext (16 bytes), correct key\t" + readSeq(e, cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD)))); h("valid encryption of empty plaintext (16 bytes), wrong key\t" + readSeq(e, cipher(Cipher.DECRYPT_MODE, WRONGK, unhex(IV), unhex(AAD)))); }
{ byte[] pt = new byte[]{0, 0, 0, 7}; byte[] e = seal(unhex(K256), unhex(IV), unhex(AAD), pt); h("valid encryption of 00000007 only, correct key\t" + readSeq(e, cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD)))); }
h("## a large ciphertext with a wrong key: which read throws");
{ byte[] big = new byte[100000]; ByteArrayOutputStream bo = new ByteArrayOutputStream(); DataOutputStream d = new DataOutputStream(bo); writeSeq(d); d.write(big); d.flush(); byte[] e = seal(unhex(K256), unhex(IV), unhex(AAD), bo.toByteArray());
  h("100024-byte plaintext, wrong key\t" + readSeq(e, cipher(Cipher.DECRYPT_MODE, WRONGK, unhex(IV), unhex(AAD))));
  h("100024-byte plaintext, last byte flipped\t" + readSeq(flip(e, -1), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
  h("100024-byte plaintext, correct key\t" + readSeq(e, cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD)))); }
h("## the same failures through one-shot Cipher.doFinal, for comparison");
h("wrong key\t" + oneShot(CT256, cipher(Cipher.DECRYPT_MODE, WRONGK, unhex(IV), unhex(AAD))));
h("last tag byte flipped\t" + oneShot(flip(CT256, -1), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("trailing 00 appended\t" + oneShot(cat(CT256, new byte[1]), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
for (int n : new int[]{0, 15, 16}) h("input of " + n + " bytes\t" + oneShot(Arrays.copyOf(CT256, n), cipher(Cipher.DECRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD))));
h("## init and AAD errors");
for (int n : new int[]{1, 15, 20, 24, 33}) { try { cipher(Cipher.ENCRYPT_MODE, new byte[n], unhex(IV), null); h("key of " + n + " bytes\tok"); } catch (Throwable t) { h("key of " + n + " bytes\t" + exs(t)); } }
{ try { new SecretKeySpec(new byte[0], "AES"); h("SecretKeySpec(empty)\tok"); } catch (Throwable t) { h("SecretKeySpec(empty)\t" + exs(t)); } }
{ Cipher c = cipher(Cipher.ENCRYPT_MODE, unhex(K256), unhex(IV), null); c.update(new byte[20]); try { c.updateAAD(unhex(AAD)); h("updateAAD after update\tok"); } catch (Throwable t) { h("updateAAD after update(20 bytes)\t" + exs(t)); } }
{ Cipher c = cipher(Cipher.ENCRYPT_MODE, unhex(K256), unhex(IV), unhex(AAD)); c.doFinal(new byte[3]); try { c.updateAAD(unhex(AAD)); c.doFinal(new byte[3]); h("encrypt again after doFinal without init\tok"); } catch (Throwable t) { h("encrypt again after doFinal without init\t" + exs(t)); } }
{ Cipher c = cipher(Cipher.ENCRYPT_MODE, unhex(K256), unhex(IV), null); try { c.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(unhex(K256), "AES"), new GCMParameterSpec(128, unhex(IV))); h("re-init same key and iv for encryption\tok"); } catch (Throwable t) { h("re-init same key and iv for encryption\t" + exs(t)); } }

h("## end to end: PBKDF2WithHmacSHA512 key, then AES-GCM with the salt as AAD");
{ byte[] salt = unhex(AAD); char[] pw = "keystore-p@ss w0rd!".toCharArray();
  for (int it : new int[]{10000, 210000}) { byte[] key = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA512").generateSecret(new PBEKeySpec(pw, salt, it, 256)).getEncoded();
    h("PBKDF2(\"keystore-p@ss w0rd!\", salt=" + AAD + ", " + it + ", 256)\tkey=" + hex(key));
    v(hex(key), IV, AAD, SEQ); } }
/exit
