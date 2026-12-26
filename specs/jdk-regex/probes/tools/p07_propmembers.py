# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import members
C = [0x0,0x9,0xA,0x1F,0x20,0x21,0x24,0x2B,0x2D,0x30,0x41,0x5F,0x61,0x7E,0x7F,0x85,0xA0,0xA2,0xAA,0xAD,0xB2,0xB5,0xBD,0xC0,0xD7,0xDF,0xE9,0x1C5,0x2B0,0x300,0x345,
     0x391,0x3B1,0x3F4,0x400,0x5D0,0x660,0x903,0x2028,0x2029,0x2071,0x2160,0x2170,0x212A,0x2135,0x24B6,0x24D0,0x3007,0x4E00,0xFF21,0xFEFF,0xE000,0xFFFF,0x10400,0x1F600,0x1F3FB,0xD800,0x378]
props = """Lower Upper ASCII Alpha Digit Alnum Punct Graph Print Blank Cntrl XDigit Space all
javaLowerCase javaUpperCase javaWhitespace javaMirrored javaLetter javaDigit javaLetterOrDigit javaAlphabetic javaIdeographic javaTitleCase javaDefined javaSpaceChar javaISOControl javaIdentifierIgnorable
L Lu Ll Lt Lm Lo LC LD M Mn Mc Me N Nd Nl No P Pc Pd Ps Po S Sm Sc Sk So Z Zs Zl Zp C Cc Cf Cs Co Cn
IsLatin IsGreek IsCommon IsInherited IsHan IsUnknown InGreek InBasicLatin InLatin-1Supplement
IsAlphabetic IsIdeographic IsLetter IsLowercase IsUppercase IsTitlecase IsPunctuation IsControl IsWhite_Space IsDigit IsHex_Digit IsJoin_Control IsNoncharacter_Code_Point IsAssigned IsEmoji IsEmoji_Presentation IsEmoji_Modifier IsEmoji_Component IsExtended_Pictographic""".split()
rows = [("/\\p{%s}/" % p, C) for p in props]
rows += [("/\\p{%s}/U" % p, C) for p in "Lower Upper Alpha Digit Alnum Punct Graph Print Blank Cntrl XDigit Space".split()]
rows += [("/\\p{%s}/%s" % (p, f), [0x41,0x61,0xC0,0xE9,0x212A,0x3A3,0x3C2,0x3C3,0x1C5,0x2160,0x2170]) for f in ["i", "iu"] for p in "Lower Upper Lu Ll Lt javaLowerCase javaUpperCase IsLowercase IsUppercase IsTitlecase".split()]
rows += [("/\\P{%s}/%s" % (p, f), [0x41,0x61,0xC0,0xE9,0x212A]) for f in ["", "i", "iu"] for p in "Lower Lu".split()]
rows += [("/[^\\p{Lower}]/%s" % f, [0x41,0x61,0xC0,0xE9,0x212A]) for f in ["", "i", "iu"]]
members("p07_propmembers", rows)
