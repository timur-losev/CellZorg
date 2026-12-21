// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.BreakIterator;
import java.util.*;
import java.nio.file.*;

// Black-box state discovery for the forward first-boundary function F(text).
// Row of access string u = outputs of F(u+z) for all suffixes z up to length K,
// encoded relative to u (+d beyond u, @rank for positions inside u, ranked by descending value).
public class Learn {
    static Map<Character, Integer> rep = new LinkedHashMap<>();
    static BreakIterator bi;
    static Map<String, Integer> cache = new HashMap<>();
    static int F(String letters) {
        Integer c = cache.get(letters);
        if (c != null) return c;
        StringBuilder sb = new StringBuilder();
        for (char ch : letters.toCharArray()) sb.appendCodePoint(rep.get(ch));
        bi.setText(sb.toString());
        bi.first();
        int r = bi.next();
        if (r == BreakIterator.DONE) r = 0;
        // letters are all BMP reps -> offsets == letter indexes
        cache.put(letters, r);
        return r;
    }
    static List<String> suffixes(String alpha, int k) {
        List<String> out = new ArrayList<>(); out.add("");
        List<String> cur = List.of("");
        for (int len = 1; len <= k; len++) {
            List<String> nx = new ArrayList<>();
            for (String p : cur) for (char c : alpha.toCharArray()) nx.add(p + c);
            out.addAll(nx); cur = nx;
        }
        return out;
    }
    static String row(String u, List<String> sufs) {
        int[] v = new int[sufs.size()];
        TreeSet<Integer> inside = new TreeSet<>(Comparator.reverseOrder());
        for (int i = 0; i < v.length; i++) {
            String w = u + sufs.get(i);
            v[i] = w.isEmpty() ? 0 : F(w);
            if (v[i] <= u.length()) inside.add(v[i]);
        }
        List<Integer> ins = new ArrayList<>(inside);
        StringBuilder sb = new StringBuilder();
        for (int x : v) {
            if (x > u.length()) sb.append('+').append(x - u.length());
            else sb.append('@').append(ins.indexOf(x));
            sb.append(',');
        }
        return sb.toString();
    }
    public static void main(String[] a) throws Exception {
        String kind = a[0];
        bi = kind.equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
        for (String kv : a[1].split(",")) { String[] p = kv.split("="); rep.put(p[0].charAt(0), Integer.parseInt(p[1], 16)); }
        String alpha = rep.keySet().stream().map(String::valueOf).reduce("", String::concat);
        int K = Integer.parseInt(a[2]);
        List<String> sufs = suffixes(alpha, K);
        Map<String, Integer> rowToState = new LinkedHashMap<>();
        List<String> access = new ArrayList<>();
        Deque<Integer> queue = new ArrayDeque<>();
        String r0 = row("", sufs);
        rowToState.put(r0, 0); access.add(""); queue.add(0);
        Map<Integer, Map<Character, Integer>> delta = new TreeMap<>();
        int maxStates = Integer.parseInt(a[3]);
        while (!queue.isEmpty()) {
            int q = queue.poll();
            String u = access.get(q);
            Map<Character, Integer> tr = new LinkedHashMap<>();
            for (char c : alpha.toCharArray()) {
                String uc = u + c;
                String r = row(uc, sufs);
                Integer t = rowToState.get(r);
                if (t == null) {
                    if (access.size() >= maxStates) { t = -1; }
                    else { t = access.size(); rowToState.put(r, t); access.add(uc); queue.add(t); }
                }
                tr.put(c, t);
            }
            delta.put(q, tr);
        }
        for (int q = 0; q < access.size(); q++) {
            String u = access.get(q);
            StringBuilder sb = new StringBuilder();
            sb.append(String.format("q%-3d %-10s EOF:F=%d ", q, "'" + u + "'", u.isEmpty() ? 0 : F(u)));
            for (var e : delta.get(q).entrySet()) sb.append(e.getKey()).append("->").append(e.getValue()).append(' ');
            System.out.println(sb);
        }
        System.out.println("states=" + access.size() + " queries=" + cache.size());
    }
}
