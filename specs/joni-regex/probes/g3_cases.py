# The order of the captured fields (the name table's order) and escapes
# the first probe left open.
import string
L = string.ascii_lowercase
U = string.ascii_uppercase
def names(ns):
    return "".join("(?<%s>.)" % n for n in ns), ["x" * len(ns)]
CASES = [
 names(L), names(L[::-1]), names(U), names(L[:8]), names(L[:8][::-1]), names(["a", "b"]), names(["b", "a"]),
 names([a + b for a in "abc" for b in "abc"]), names(["aa", "ab", "ba", "bb", "aaa", "aab", "abc", "abcd", "abcde"]),
 names(["k" + str(i) for i in range(20)]), names(["_" + c for c in L[:10]]), names(["x", "y", "z", "w"]), names(["z", "y", "x", "w"]),
 names(["client", "ip", "verb", "request", "httpversion", "bytes", "duration", "timestamp", "message", "status"]),
 names(["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "A", "B", "C", "D"]),
 ("(?<m>\\x{263a})", ["\u263a"]), ("(?<m>\\u0042)", ["B", "u0042"]), ("(?<m>\\u{42})", ["B", "u{42}"]), ("(?<m>\\x{41}\\x{1F600})", ["A\U0001F600"]),
 ("(?<m>\\x{110000})", ["x", ""]), ("(?<m>\\x{7fffffff})", ["x"]), ("(?<m>\\x{80000000})", ["x"]), ("(?<m>\\x{})", ["x{}", "\u0000{}"]),
 ("(?<m>\\x4)", ["\u0004"]), ("(?<m>\\x414)", ["A4"]), ("(?<m>\\o{101})", ["A", "o{101}"]), ("(?<m>\\777)", ["\u01ff", "\u00ff7"]), ("(?<m>\\400)", ["\u0100", " 0"]),
 ("(?<m>(?u)\\w+)", ["\u00e9a"]), ("(?<m>(?u)\\d+)", ["\u0663"]), ("(?<m>(?a)[[:alpha:]]+)", ["\u00e9a"]), ("(?<m>(?u)\\b.)", ["\u00e9"]),
 ("(a)\\1", ["aa", "ab"]), ("(a)(?<m>\\1)", ["aa"]), ("(?<m>(a)|b)", ["b"]), ("(?<m>\\k<1>)", ["x"]), ("(?<x>a)(?<m>\\k<-1>)", ["aa"]), ("(?<x>a)(?<m>\\k<x+0>)", ["aa"]),
 ("(?<m>\\pL)", ["pL", "a"]), ("(?<m>\\p)", ["p"]), ("(?<m>\\N)", ["N", "a"]), ("(?<m>\\O)", ["O", "a"]), ("(?<m>\\y)", ["y"]), ("(?<m>\\Y)", ["Y"]),
 ("(?<m>\\Qa)", ["Qa"]), ("(?<m>\\E)", ["E"]), ("(?<m>\\i\\I\\l\\L)", ["iIlL"]), ("(?<m>\\0101)", ["\u00081", "A"]),
 ("(?<m>(?i)\u00df)", ["ss", "SS", "\u00df", "\u1e9e", "sS"]), ("(?<m>(?i)[\u00df]+)", ["ss", "\u00df"]), ("(?<m>(?i)\u0130)", ["i", "I", "i\u0307"]),
 ("(?<m>(?i)\uff21)", ["\uff41"]), ("(?<m>(?i)[k-l]+)", ["\u212aL"]), ("(?<m>(?i)st)", ["\ufb06"]), ("(?<m>(?i)\ufb06)", ["st", "ST"]),
 ("(?<m>[\\x{263a}-\\x{263c}]+)", ["\u263a\u263b\u263c"]), ("(?<m>[\\u0041])", ["A", "u"]),
 ("(?<m>\\b)", ["", " "]), ("(?<m>a\\b)", ["a\u00e9"]), ("(?<m>a\\B)", ["a\u00e9"]),
 ("(?<m>^$)", ["", "\n", "a\n"]), ("(?<m>^)", ["\n"]), ("(?<m>\\n^)", ["\n", "a\nb"]), ("(?<m>$\\n$)", ["\n", "a\n\n"]),
 ("(?<m>a)(?<n>(?<=\\Ga))", ["a"]), ("(?<m>\\Ax\\z)", ["x"]),
 ("(?<m>x*)(?<n>y)", ["xxy"]), ("(?<m>(?:a|ab)(?:c|bcd))", ["abcd"]), ("(?<m>(a|ab)(c|bcd)(d*))", ["abcd"]), ("(?<m>(?:a*)*b)", ["aab"]), ("(?<m>(?:a?)*?b)", ["aab"]),
 ("(?:(?<m>a)|b)+", ["ab"]), ("(?:(?<m>a)|(?<n>b))+", ["ab", "ba"]), ("(?:(?<m>a)b?)+", ["aba"]), ("(?<m>(?:(?<n>x)|y)*)", ["xy"]),
]
