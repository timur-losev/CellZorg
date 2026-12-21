// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.BreakIterator;
import java.text.StringCharacterIterator;
import java.nio.file.*;
import java.util.*;

public class Probe {
    static String unescape(String s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '\\' && i + 1 < s.length()) {
                char n = s.charAt(i + 1);
                if (n == 'u' && i + 5 < s.length()) { b.append((char) Integer.parseInt(s.substring(i + 2, i + 6), 16)); i += 5; continue; }
                if (n == 'U') { // \U{XXXXX}
                    int end = s.indexOf('}', i);
                    b.appendCodePoint(Integer.parseInt(s.substring(i + 3, end), 16)); i = end; continue; }
                if (n == 'n') { b.append('\n'); i++; continue; }
                if (n == 'r') { b.append('\r'); i++; continue; }
                if (n == 't') { b.append('\t'); i++; continue; }
                if (n == '\\') { b.append('\\'); i++; continue; }
            }
            b.append(c);
        }
        return b.toString();
    }
    static String esc(String s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c >= 0x20 && c < 0x7f && c != '\\') b.append(c);
            else if (c == '\n') b.append("\\n");
            else if (c == '\r') b.append("\\r");
            else if (c == '\t') b.append("\\t");
            else if (c == '\\') b.append("\\\\");
            else b.append(String.format("\\u%04X", (int) c));
        }
        return b.toString();
    }
    static BreakIterator mk(String kind) {
        return kind.startsWith("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
    }
    public static void main(String[] a) throws Exception {
        String kind = a[0];
        boolean full = kind.endsWith("F");
        List<String> lines = Files.readAllLines(Path.of(a[1]));
        for (String raw : lines) {
            if (raw.isEmpty() || raw.startsWith("#")) { if (raw.startsWith("##")) System.out.println(raw); continue; }
            String s = unescape(raw.equals("<EMPTY>") ? "" : raw);
            BreakIterator bi = mk(kind);
            bi.setText(s);
            List<Integer> bs = new ArrayList<>();
            for (int p = bi.first(); p != BreakIterator.DONE; p = bi.next()) bs.add(p);
            // reverse
            List<Integer> rbs = new ArrayList<>();
            for (int p = bi.last(); p != BreakIterator.DONE; p = bi.previous()) rbs.add(0, p);
            StringBuilder seg = new StringBuilder();
            for (int i = 0; i + 1 < bs.size(); i++) seg.append('[').append(esc(s.substring(bs.get(i), bs.get(i + 1)))).append(']');
            System.out.println(esc(s) + "  len=" + s.length() + "  B=" + bs + (rbs.equals(bs) ? "" : "  REV=" + rbs) + "  " + seg);
            if (full) {
                StringBuilder f = new StringBuilder("    following:");
                StringBuilder p = new StringBuilder("    preceding:");
                StringBuilder ib = new StringBuilder("    isBoundary:");
                for (int i0 = -1; i0 <= s.length() + 1; i0++) {
                    final int i = i0;
                    f.append(' ').append(i).append("->").append(call(() -> bi.following(iFinal(i)), i));
                    p.append(' ').append(i).append("->").append(call(() -> bi.preceding(iFinal(i)), i));
                    ib.append(' ').append(i).append("->").append(callB(bi, i));
                }
                System.out.println(f); System.out.println(p); System.out.println(ib);
            }
        }
    }
    static int cur;
    static int iFinal(int i) { return i; }
    interface IS { int get(); }
    static String call(IS f, int i) {
        try { return String.valueOf(f.get()); } catch (Exception e) { return e.getClass().getSimpleName(); }
    }
    static String callB(BreakIterator bi, int i) {
        try { boolean r = bi.isBoundary(i); return (r ? "T" : "F") + "@" + bi.current(); } catch (Exception e) { return e.getClass().getSimpleName(); }
    }
}
