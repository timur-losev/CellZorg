// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*; import java.util.*; import java.nio.file.*;
public class Mid2 {
    public static void main(String[] a) throws Exception {
        Map<Character,Integer> rep = new HashMap<>(), sup = new HashMap<>();
        for (String kv : a[1].split(",")) { String[] p = kv.split("="); rep.put(p[0].charAt(0), Integer.parseInt(p[1], 16)); }
        for (String kv : a[2].split(",")) { String[] p = kv.split("="); sup.put(p[0].charAt(0), Integer.parseInt(p[1], 16)); }
        for (String line : Files.readAllLines(Path.of(a[3]))) {
            String[] f = line.split("\t"); String w = f[0]; Set<Integer> supAt = new HashSet<>();
            for (String x : f[1].split(",")) supAt.add(Integer.parseInt(x));
            StringBuilder sb = new StringBuilder(); StringBuilder offs = new StringBuilder();
            for (int i = 0; i < w.length(); i++) { offs.append(sb.length()).append(','); char c = w.charAt(i); sb.appendCodePoint(supAt.contains(i) && sup.containsKey(c) ? sup.get(c) : rep.get(c)); }
            String s = sb.toString(); offs.append(s.length());
            StringBuilder fo = new StringBuilder(), pr = new StringBuilder();
            for (int u = 0; u <= s.length(); u++) {
                BreakIterator bi = a[0].equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
                bi.setText(s); if(u>0) bi.preceding(u); fo.append(bi.following(u)).append(',');
                bi = a[0].equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
                bi.setText(s); pr.append(bi.preceding(u)).append(',');
            }
            System.out.println(w + "\t" + f[1] + "\t" + offs + "\t" + fo + "\t" + pr);
        }
    }
}
