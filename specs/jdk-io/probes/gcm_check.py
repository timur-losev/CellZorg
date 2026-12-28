# gcm_check.py: independent check of gcm.out.txt. Re-computes every GCM line with the AES-GCM implementation of
# the Python `cryptography` package (AESGCM.encrypt returns ciphertext || 16-byte tag), and decrypts it again.
# Also re-derives the end-to-end PBKDF2 keys with hashlib.pbkdf2_hmac (password encoded as UTF-8).
# Run: python -I gcm_check.py gcm.out.txt > gcm_check.out.txt   (output is written LF-only)
import hashlib, re, sys
import cryptography
from cryptography.hazmat.primitives.ciphers.aead import AESGCM

out = sys.stdout.buffer
def say(s):
    out.write((s + "\n").encode("ascii"))

say("cryptography " + cryptography.__version__)
n = ok = 0
for line in open(sys.argv[1], encoding="ascii"):
    f = line.rstrip("\n").split("\t")
    if f[0] == "GCM":
        _, key, iv, aad, pt, java = f[:6]
        pt_b = b"" if pt == "(empty)" else bytes.fromhex(pt)
        aad_b = None if aad == "-" else bytes.fromhex(aad)
        g = AESGCM(bytes.fromhex(key))
        mine = g.encrypt(bytes.fromhex(iv), pt_b, aad_b)
        back = g.decrypt(bytes.fromhex(iv), bytes.fromhex(java), aad_b)
        good = mine.hex() == java and back == pt_b and len(mine) == len(pt_b) + 16
        n += 1; ok += good
        say("%s key=%d bits pt=%d bytes aad=%s -> %s" % ("MATCH" if good else "DIFFER", len(key) * 4, len(pt_b),
                                                       "none" if aad_b is None else "%d bytes" % len(aad_b), mine.hex()))
    m = re.match(r'PBKDF2\("(.*)", salt=([0-9a-f]+), (\d+), (\d+)\)\tkey=([0-9a-f]+)', line)
    if m:
        pw, salt, it, bits, java = m.groups()
        mine = hashlib.pbkdf2_hmac("sha512", pw.encode("utf-8"), bytes.fromhex(salt), int(it), int(bits) // 8).hex()
        n += 1; ok += mine == java
        say("%s PBKDF2 %s iterations -> %s" % ("MATCH" if mine == java else "DIFFER", it, mine))
say("-- %d values checked; matching: %d" % (n, ok))
