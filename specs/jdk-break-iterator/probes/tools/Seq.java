// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.BreakIterator;
import java.util.*;
import java.nio.file.*;

// Mode "enum": enumerate all class-letter strings up to length N, print "letters forwardBoundaries [R reverse]".
// Mode "verify": read class file (letter TAB hexcp list), generate random strings, compare representative vs random members.
public class Seq {
    static Map<Character, int[]> members = new LinkedHashMap<>();
    static Map<Character, Integer> rep = new LinkedHashMap<>();
    static String bounds(BreakIterator bi, String s) {
        bi.setText(s);
        List<Integer> f = new ArrayList<>();
        for (int p = bi.first(); p != BreakIterator.DONE; p = bi.next()) f.add(p);
        List<Integer> r = new ArrayList<>();
        for (int p = bi.last(); p != BreakIterator.DONE; p = bi.previous()) r.add(0, p);
        return f.equals(r) ? f.toString() : f + " R" + r;
    }
    // convert UTF-16 boundary offsets to code point indexes so letters map 1:1
    static String cpBounds(BreakIterator bi, String s) {
        String b = bounds(bi, s);
        StringBuilder o = new StringBuilder();
        for (String part : b.split(" R")) {
            if (o.length() > 0) o.append(" R");
            String[] ps = part.replaceAll("[\\[\\] ]", "").split(",");
            List<String> cps = new ArrayList<>();
            for (String p : ps) { if (p.isEmpty()) continue; int off = Integer.parseInt(p);
                cps.add((off > 0 && off < s.length() && Character.isLowSurrogate(s.charAt(off)) && Character.isHighSurrogate(s.charAt(off-1))) ? (s.codePointCount(0, off) + "~") : String.valueOf(s.codePointCount(0, off))); }
            o.append(String.join(",", cps));
        }
        return o.toString();
    }
    static String build(String letters, Random rnd) {
        StringBuilder sb = new StringBuilder();
        for (char c : letters.toCharArray()) {
            int cp = rnd == null ? rep.get(c) : members.get(c)[rnd.nextInt(members.get(c).length)];
            sb.appendCodePoint(cp);
        }
        return sb.toString();
    }
    public static void main(String[] a) throws Exception {
        String kind = a[0], mode = a[1];
        BreakIterator bi = kind.equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
        for (String l : Files.readAllLines(Path.of(a[2]))) {
            if (l.isBlank() || l.startsWith("#")) continue;
            String[] f = l.split("\t");
            char letter = f[0].charAt(0);
            List<Integer> ms = new ArrayList<>();
            for (String r : f[2].split(" ")) {
                if (r.isEmpty()) continue;
                String[] se = r.split("\\.\\.");
                int s = Integer.parseInt(se[0], 16), e = se.length > 1 ? Integer.parseInt(se[1], 16) : s;
                for (int cp = s; cp <= e; cp++) ms.add(cp);
            }
            members.put(letter, ms.stream().mapToInt(Integer::intValue).toArray());
            rep.put(letter, Integer.parseInt(f[1], 16));
        }
        String alpha = a.length > 4 ? a[4] : rep.keySet().stream().map(String::valueOf).reduce("", String::concat);
        if (mode.equals("enum")) {
            int n = Integer.parseInt(a[3]);
            List<String> cur = List.of("");
            for (int len = 1; len <= n; len++) {
                List<String> next = new ArrayList<>();
                for (String p : cur) for (char c : alpha.toCharArray()) next.add(p + c);
                for (String s : next) System.out.println(s + " " + cpBounds(bi, build(s, null)));
                cur = next;
            }
        } else if (mode.equals("list")) {
            for (String w : Files.readAllLines(Path.of(a[3]))) { if (w.isEmpty()) continue; System.out.println(w + " " + cpBounds(bi, build(w, null))); }
        } else if (mode.equals("verify")) {
            int iters = Integer.parseInt(a[3]);
            Random rnd = new Random(42);
            int bad = 0;
            for (int it = 0; it < iters; it++) {
                int len = 1 + rnd.nextInt(10);
                StringBuilder sb = new StringBuilder();
                for (int i = 0; i < len; i++) sb.append(alpha.charAt(rnd.nextInt(alpha.length())));
                String letters = sb.toString();
                String ref = cpBounds(bi, build(letters, null));
                String s = build(letters, rnd);
                String got = cpBounds(bi, s);
                if (!ref.equals(got) && bad++ < 40) System.out.println("MISMATCH " + letters + " ref=" + ref + " got=" + got + " str=" + Probe.esc(s));
            }
            System.out.println("verify done, mismatches=" + bad);
        } else if (mode.equals("rand")) {
            // random strings of class letters, print like enum
            int iters = Integer.parseInt(a[3]);
            Random rnd = new Random(7);
            for (int it = 0; it < iters; it++) {
                int len = 1 + rnd.nextInt(14);
                StringBuilder sb = new StringBuilder();
                for (int i = 0; i < len; i++) sb.append(alpha.charAt(rnd.nextInt(alpha.length())));
                System.out.println(sb + " " + cpBounds(bi, build(sb.toString(), null)));
            }
        }
    }
}
