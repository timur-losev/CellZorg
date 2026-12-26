# SPDX-License-Identifier: AGPL-3.0-only
# Method: original; black-box probes (specs/jdk-regex). No JDK source consulted.
import os, sys; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from pl import compile_errors
names = """Lower Upper ASCII Alpha Digit Alnum Punct Graph Print Blank Cntrl XDigit Space LOWER IsLower IsUpper IsASCII IsPunct IsSpace IsXDigit
javaLowerCase javaUpperCase javaWhitespace javaMirrored javaLetter javaDigit javaLetterOrDigit javaAlphabetic javaIdeographic javaTitleCase javaDefined
javaSpaceChar javaISOControl javaIdentifierIgnorable javaJavaIdentifierStart javaJavaIdentifierPart javaUnicodeIdentifierStart javaUnicodeIdentifierPart javalowercase JavaLowerCase
L Lu Ll Lt Lm Lo LC LD M Mn Mc Me N Nd Nl No P Pc Pd Ps Pe Pi Pf Po S Sm Sc Sk So Z Zs Zl Zp C Cc Cf Cs Co Cn lu LU IsL IsLu Islu isLu
gc=Lu general_category=Lu gc=L GC=Lu gc=lu General_Category=Lu gc=Uppercase_Letter gc=LC
IsLatin IsLATIN Islatin IsGreek IsLatn IsCommon IsInherited IsHan IsUnknown script=Latin sc=Latin sc=Latn script=LATIN Script=Latin sc=latin
InGreek InGREEK Ingreek InGreekandCoptic InGreek_and_Coptic InGreek_And_Coptic InGreekAndCoptic InBasicLatin InBasic_Latin InBASIC_LATIN InLatin-1Supplement InLatin_1_Supplement block=Greek blk=Greek Block=Greek blk=BasicLatin InEmoticons
IsAlphabetic IsIdeographic IsLetter IsLowercase IsUppercase IsTitlecase IsPunctuation IsControl IsWhite_Space IsWhiteSpace IsWHITE_SPACE IsWhite-Space IsDigit IsHex_Digit IsHexDigit IsJoin_Control IsJoinControl IsNoncharacter_Code_Point IsAssigned IsEmoji IsEmoji_Presentation IsEmoji_Modifier IsEmoji_Modifier_Base IsEmoji_Component IsExtended_Pictographic IsEmojiPresentation IsExtendedPictographic
IsMath IsDash IsRadical Alphabetic White_Space Emoji Latin Greek IsSc IsCurrency_Symbol Currency_Symbol Uppercase_Letter all IsAll Any IsAny Assigned
""".split()
compile_errors("p06_propnames", ["/\\p{%s}/" % n for n in names] + ["/\\P{%s}/" % n for n in ["Lu", "IsLatin", "InGreek", "javaLowerCase", "Lower"]] + ["/\\pL/", "/\\PL/", "/\\pN/", "/\\p{L}/U"])
