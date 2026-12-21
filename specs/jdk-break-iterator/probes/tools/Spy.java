// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*;
import java.util.*;

// Observe how the iterator walks a CharacterIterator (public API only), to locate restart points.
public class Spy implements CharacterIterator {
    final StringCharacterIterator d; final StringBuilder log = new StringBuilder(); boolean on = false;
    Spy(String s) { d = new StringCharacterIterator(s); }
    void L(String m) { if (on) log.append(m).append(' '); }
    public char first() { char c = d.first(); L("first" ); return c; }
    public char last() { char c = d.last(); L("last"); return c; }
    public char current() { char c = d.current(); return c; }
    public char next() { char c = d.next(); L("n" + d.getIndex()); return c; }
    public char previous() { char c = d.previous(); L("p" + d.getIndex() + (c == DONE ? "!" : "")); return c; }
    public char setIndex(int p) { L("SET" + p); return d.setIndex(p); }
    public int getBeginIndex() { return d.getBeginIndex(); }
    public int getEndIndex() { return d.getEndIndex(); }
    public int getIndex() { return d.getIndex(); }
    public Object clone() { Spy s = new Spy(""); return this; }

    public static void main(String[] a) throws Exception {
        Map<Character, Integer> rep = new HashMap<>();
        for (String kv : a[1].split(",")) { String[] p = kv.split("="); rep.put(p[0].charAt(0), Integer.parseInt(p[1], 16)); }
        String w = a[2];
        StringBuilder sb = new StringBuilder();
        for (char ch : w.toCharArray()) sb.appendCodePoint(rep.get(ch));
        BreakIterator bi = a[0].equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
        Spy sp = new Spy(sb.toString());
        bi.setText(sp);
        for (int i = 3; i < a.length; i++) {
            String op = a[i];
            sp.log.setLength(0); sp.on = true;
            int r;
            if (op.equals("prev")) r = bi.previous();
            else if (op.equals("cur")) r = bi.current();
            else if (op.startsWith("pre")) r = bi.preceding(Integer.parseInt(op.substring(3)));
            else if (op.startsWith("fol")) r = bi.following(Integer.parseInt(op.substring(3)));
            else if (op.startsWith("isb")) r = bi.isBoundary(Integer.parseInt(op.substring(3))) ? 1 : 0;
            else if (op.equals("last")) r = bi.last();
            else if (op.equals("next")) r = bi.next();
            else r = bi.first();
            sp.on = false;
            System.out.println(w + " " + op + " -> " + r + "   " + sp.log);
        }
    }
}
