// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*;
import java.util.*;
import java.nio.file.*;

// For each class-letter string v: fresh iterator, call preceding(|v|) on text v (+optional suffix),
// record the reverse-scan extent (lowest index read via previous(), and whether DONE was hit),
// the result, and the feasible safe points (s such that forward segmentation of text[s:] gives the same result).
public class Halt {
    static class Spy2 implements CharacterIterator {
        final StringCharacterIterator d; int minPrev = Integer.MAX_VALUE; boolean done = false; boolean on = true; boolean fwd = false;
        Spy2(String s) { d = new StringCharacterIterator(s); }
        public char first() { return d.first(); }
        public char last() { return d.last(); }
        public char current() { return d.current(); }
        public char next() { return d.next(); }
        public char previous() { char c = d.previous(); if (on && !fwd) { if (c == DONE) done = true; else minPrev = Math.min(minPrev, d.getIndex()); } return c; }
        public char setIndex(int p) { return d.setIndex(p); }
        public int getBeginIndex() { return d.getBeginIndex(); }
        public int getEndIndex() { return d.getEndIndex(); }
        public int getIndex() { return d.getIndex(); }
        public Object clone() { return this; }
    }
    public static void main(String[] a) throws Exception {
        Map<Character, Integer> rep = new HashMap<>();
        for (String kv : a[1].split(",")) { String[] p = kv.split("="); rep.put(p[0].charAt(0), Integer.parseInt(p[1], 16)); }
        String suffix = a.length > 3 ? a[3] : "";
        for (String v : Files.readAllLines(Path.of(a[2]))) {
            if (v.isEmpty()) continue;
            String w = v + suffix;
            StringBuilder sb = new StringBuilder();
            for (char ch : w.toCharArray()) sb.appendCodePoint(rep.get(ch));
            String s = sb.toString();
            BreakIterator bi = a[0].equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
            Spy2 sp = new Spy2(s);
            bi.setText(sp);
            int x = v.length();
            int pre = bi.preceding(x);
            StringBuilder feas = new StringBuilder();
            BreakIterator b2 = a[0].equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
            for (int st = 0; st < x; st++) {
                b2.setText(s.substring(st));
                int best = st;
                for (int p = b2.first(); p != BreakIterator.DONE; p = b2.next()) { if (st + p < x) best = st + p; else break; }
                if (best == pre) feas.append(st).append(',');
            }
            System.out.println(v + "\t" + pre + "\t" + (sp.minPrev == Integer.MAX_VALUE ? -1 : sp.minPrev) + "\t" + (sp.done ? 1 : 0) + "\t" + feas);
        }
    }
}
