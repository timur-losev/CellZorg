// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.BreakIterator;
import java.util.*;

// Exhaustive classification: for each code point, run a set of context templates
// ('X' marks where the code point goes) and group code points by the resulting
// boundary signature.
public class Scan {
    static String bounds(BreakIterator bi, String s, String c) {
        String f0 = bounds0(bi, s);
        // render as segments with the probe char shown as X, so BMP and supplementary compare equal
        StringBuilder out = new StringBuilder();
        for (String part : f0.split("R", -1)) {
            if (out.length() > 0) out.append(" R ");
            String[] ps = part.split(",");
            for (int i = 0; i + 1 < ps.length; i++) {
                String seg = s.substring(Integer.parseInt(ps[i]), Integer.parseInt(ps[i + 1]));
                seg = seg.replace(c, "X");
                StringBuilder q = new StringBuilder();
                for (char ch : seg.toCharArray()) q.append(Character.isHighSurrogate(ch) ? "<hi>" : Character.isLowSurrogate(ch) ? "<lo>" : String.valueOf(ch));
                out.append('[').append(q).append(']');
            }
        }
        return out.toString();
    }
    static String bounds0(BreakIterator bi, String s) {
        bi.setText(s);
        StringBuilder b = new StringBuilder();
        for (int p = bi.first(); p != BreakIterator.DONE; p = bi.next()) b.append(p).append(',');
        StringBuilder r = new StringBuilder();
        List<Integer> rl = new ArrayList<>();
        for (int p = bi.last(); p != BreakIterator.DONE; p = bi.previous()) rl.add(0, p);
        for (int p : rl) r.append(p).append(',');
        String f = b.toString();
        return f.equals(r.toString()) ? f : f + "R" + r;
    }
    static String gc(int cp) {
        String[] n = {"Cn","Lu","Ll","Lt","Lm","Lo","Mn","Me","Mc","Nd","Nl","No","Zs","Zl","Zp","Cc","Cf","?17","Co","Cs","Pd","Ps","Pe","Pc","Po","Sm","Sc","Sk","So","Pi","Pf"};
        return n[Character.getType(cp)];
    }
    public static void main(String[] a) {
        String kind = a[0];
        String[] templates = Arrays.copyOfRange(a, 1, a.length);
        for (int i = 0; i < templates.length; i++) templates[i] = Probe.unescape(templates[i]);
        BreakIterator bi = kind.equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
        Map<String, Integer> sigIds = new LinkedHashMap<>();
        Map<Integer, Integer> sigCount = new TreeMap<>();
        Map<Integer, TreeMap<String,Integer>> sigGc = new TreeMap<>();
        StringBuilder ranges = new StringBuilder();
        int start = 0; String prev = null; String prevGcs = null;
        for (int cp = 0; cp <= 0x110000; cp++) {
            String sig;
            if (cp == 0x110000) sig = "END";
            else if (cp >= 0xD800 && cp <= 0xDFFF) sig = "SURROGATE";
            else {
                String c = new String(Character.toChars(cp));
                StringBuilder sb = new StringBuilder();
                for (String t : templates) sb.append(bounds(bi, t.replace("X", c), c)).append('|');
                sig = sb.toString();
            }
            if (!sig.equals(prev)) {
                if (prev != null) emit(ranges, start, cp - 1, prev, sigIds);
                start = cp; prev = sig;
            }
            if (cp < 0x110000 && !sig.equals("SURROGATE")) {
                int id = sigIds.computeIfAbsent(sig, k -> sigIds.size());
                sigCount.merge(id, 1, Integer::sum);
                sigGc.computeIfAbsent(id, k -> new TreeMap<>()).merge(gc(cp), 1, Integer::sum);
            }
        }
        System.out.println("# templates: " + Arrays.toString(templates));
        System.out.println("# signatures:");
        for (var e : sigIds.entrySet()) System.out.println("S" + e.getValue() + " n=" + sigCount.get(e.getValue()) + " gc=" + sigGc.get(e.getValue()) + "  " + e.getKey());
        System.out.println("# ranges:");
        System.out.print(ranges);
    }
    static void emit(StringBuilder out, int s, int e, String sig, Map<String,Integer> ids) {
        Integer id = ids.get(sig);
        String gcs = gc(s) + (s == e ? "" : ".." + gc(e));
        out.append(String.format("%04X..%04X S%s %s%n", s, e, id == null ? sig : id, gcs));
    }
}
