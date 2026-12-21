// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.BreakIterator;
import java.util.*;
import java.nio.file.*;

// Random-access check: compare following/preceding/isBoundary/previous-chain against forward boundaries.
// Prints, per input (class letters), "w FB=.. FOL=.. PRE=.. ISB=.. REV=.." only where they deviate from the forward-derived expectation.
public class RA {
    static BreakIterator mk(String kind) { return kind.equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT); }
    public static void main(String[] a) throws Exception {
        String kind = a[0];
        Map<Character, Integer> rep = new HashMap<>();
        for (String kv : a[1].split(",")) { String[] p = kv.split("="); rep.put(p[0].charAt(0), Integer.parseInt(p[1], 16)); }
        BreakIterator bi = kind.equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
        boolean all = a.length > 3 && a[3].contains("all");
        boolean fresh = a.length > 3 && a[3].contains("fresh");
        Map<Character, int[]> members = null; Random rnd = new Random(5);
        if (a.length > 4) {
            members = new HashMap<>();
            for (String l : Files.readAllLines(Path.of(a[4]))) {
                if (l.isBlank()) continue; String[] f = l.split("\t"); List<Integer> ms = new ArrayList<>();
                for (String r : f[2].split(" ")) { if (r.isEmpty()) continue; String[] se = r.split("\\.\\."); int st = Integer.parseInt(se[0], 16), en = se.length > 1 ? Integer.parseInt(se[1], 16) : st;
                    for (int cp = st; cp <= en; cp++) ms.add(cp); }
                // prefer supplementary members when present
                List<Integer> sup = new ArrayList<>(); for (int cp : ms) if (cp > 0xFFFF) sup.add(cp);
                List<Integer> use = sup.isEmpty() ? ms : sup;
                members.put(f[0].charAt(0), use.stream().mapToInt(Integer::intValue).toArray());
            }
        }
        int nFol = 0, nPre = 0, nIsb = 0, nRev = 0, total = 0;
        for (String w : Files.readAllLines(Path.of(a[2]))) {
            if (w.isEmpty()) continue;
            StringBuilder sb = new StringBuilder();
            StringBuilder offs = new StringBuilder();
            for (char ch : w.toCharArray()) {
                int cp = rep.get(ch);
                if (members != null && rnd.nextInt(2) == 0) { int[] m = members.get(ch); cp = m[rnd.nextInt(m.length)]; }
                offs.append(sb.length()).append(',');
                sb.appendCodePoint(cp);
            }
            String s = sb.toString();
            int n = s.length();
            bi.setText(s);
            List<Integer> fb = new ArrayList<>();
            for (int p = bi.first(); p != BreakIterator.DONE; p = bi.next()) fb.add(p);
            List<Integer> rb = new ArrayList<>();
            for (int p = bi.last(); p != BreakIterator.DONE; p = bi.previous()) rb.add(0, p);
            StringBuilder fol = new StringBuilder(), pre = new StringBuilder(), isb = new StringBuilder();
            boolean dF = false, dP = false, dI = false;
            for (int i = 0; i <= n; i++) {
                if (fresh) { bi = mk(kind); bi.setText(s); }
                int f = bi.following(i);
                int ef = BreakIterator.DONE; for (int x : fb) if (x > i) { ef = x; break; }
                if (f != ef) dF = true;
                fol.append(f).append(',');
                if (fresh) { bi = mk(kind); bi.setText(s); }
                int pr = bi.preceding(i);
                int ep = BreakIterator.DONE; for (int x : fb) if (x < i) ep = x;
                if (pr != ep) dP = true;
                pre.append(pr).append(',');
                if (fresh) { bi = mk(kind); bi.setText(s); }
                boolean ib = bi.isBoundary(i);
                if (ib != fb.contains(i)) dI = true;
                isb.append(ib ? 'T' : 'F');
            }
            total++;
            boolean dR = !rb.equals(fb);
            if (dF) nFol++; if (dP) nPre++; if (dI) nIsb++; if (dR) nRev++;
            if (all || dF || dP || dI || dR)
                System.out.println(w + (members != null ? " OFFS=" + offs + s.length() : "") + " FB=" + fb + (dR ? " REV=" + rb : "") + ((dF||all) ? " FOL=" + fol : "") + ((dP||all) ? " PRE=" + pre : "") + ((dI||all) ? " ISB=" + isb : ""));
        }
        System.out.println("# total=" + total + " followingDiff=" + nFol + " precedingDiff=" + nPre + " isBoundaryDiff=" + nIsb + " reverseDiff=" + nRev);
    }
}
