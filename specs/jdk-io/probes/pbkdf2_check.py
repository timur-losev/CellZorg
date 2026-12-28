# pbkdf2_check.py: independent check of pbkdf2.out.txt with Python's hashlib.pbkdf2_hmac (RFC 8018 PBKDF2,
# PRF HMAC-SHA512). For every PB line it rebuilds the password from its UTF-16 units, encodes it with each
# candidate byte encoding below, derives the key, and prints which candidates reproduce the Java result.
# Run: python -I pbkdf2_check.py pbkdf2.out.txt > pbkdf2_check.out.txt   (output is written LF-only)
import hashlib, sys

def units_to_str(u):
    if u in ("-", "(empty)"):
        return ""
    return "".join(chr(int(u[i:i + 4], 16)) for i in range(0, len(u), 4))  # lone surrogates kept as code points

def enc_utf8_q(s):      # UTF-8; an unpaired surrogate becomes '?' (0x3F)
    return _utf8_with(s, b"?")
def enc_utf8_fffd(s):   # UTF-8; an unpaired surrogate becomes U+FFFD (EF BF BD)
    return _utf8_with(s, "\ufffd".encode("utf-8"))
def enc_utf8_cesu(s):   # every UTF-16 unit encoded separately as 1..3 bytes (surrogates as ED xx xx)
    return b"".join(c.encode("utf-8", "surrogatepass") for c in s)
def enc_low8(s):        # low 8 bits of each UTF-16 unit (PKCS #5 v1 style)
    return bytes(ord(c) & 0xFF for c in _utf16_units(s))
def enc_utf16be(s):
    return b"".join(u.to_bytes(2, "big") for u in map(ord, _utf16_units(s)))

def _utf16_units(s):
    out = []
    for c in s:
        o = ord(c)
        if o > 0xFFFF:
            o -= 0x10000
            out += [chr(0xD800 + (o >> 10)), chr(0xDC00 + (o & 0x3FF))]
        else:
            out.append(c)
    return out

def _utf8_with(s, repl):
    # s holds UTF-16 units as code points; join valid pairs, replace unpaired surrogates
    units = [ord(c) for c in s]
    out = bytearray(); i = 0
    while i < len(units):
        u = units[i]
        if 0xD800 <= u <= 0xDBFF and i + 1 < len(units) and 0xDC00 <= units[i + 1] <= 0xDFFF:
            out += chr(0x10000 + ((u - 0xD800) << 10) + (units[i + 1] - 0xDC00)).encode("utf-8"); i += 2
        elif 0xD800 <= u <= 0xDFFF:
            out += repl; i += 1
        else:
            out += chr(u).encode("utf-8"); i += 1
    return bytes(out)

CANDIDATES = [("utf8(unpaired->'?')", enc_utf8_q), ("utf8(unpaired->U+FFFD)", enc_utf8_fffd),
              ("cesu8/surrogatepass", enc_utf8_cesu), ("low8", enc_low8), ("utf16be", enc_utf16be)]

n = ok = 0
for line in open(sys.argv[1], encoding="ascii"):
    f = line.rstrip("\n").split("\t")
    if f[0] != "PB" or " EX " in line or "\tEX " in line:
        continue
    _, qpw, units, salt, it, bits, result = f
    java = result.split("  ")[0]  # derived key hex, possibly empty
    pw = units_to_str(units)
    dk = len(java) // 2  # derive as many bytes as Java returned (see bits= vs bytes= in pbkdf2.out.txt)
    matches = ["(zero-length key: nothing to compare)"] if dk == 0 else [name for name, enc in CANDIDATES
               if hashlib.pbkdf2_hmac("sha512", enc(pw), bytes.fromhex(salt), int(it), dk).hex() == java]
    n += 1; ok += bool(matches)
    sys.stdout.buffer.write(("%s\tunits=%s\tsalt=%s\tit=%s\tbits=%s\tbytes=%d\tmatching: %s\tutf8-bytes=%s\n" % (
        qpw, units, salt[:8] + "..", it, bits, dk, ", ".join(matches) or "NONE", enc_utf8_q(pw).hex())).encode("ascii"))
sys.stdout.buffer.write(("-- %d vectors; reproduced by at least one candidate: %d\n" % (n, ok)).encode("ascii"))
