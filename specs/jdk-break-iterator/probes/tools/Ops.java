// SPDX-License-Identifier: AGPL-3.0-only
// Method: original; a black-box probe of the JDK's BreakIterator (specs/jdk-break-iterator).
// No JDK source code consulted.
import java.text.*;
import java.util.*;
import java.nio.file.*;

// Random operation sequences on one iterator instance; prints "w<TAB>op:arg=result,..."
public class Ops {
    public static void main(String[] a) throws Exception {
        Map<Character, Integer> rep = new HashMap<>();
        for (String kv : a[1].split(",")) { String[] p = kv.split("="); rep.put(p[0].charAt(0), Integer.parseInt(p[1], 16)); }
        Random rnd = new Random(Long.parseLong(a[3]));
        int nOps = Integer.parseInt(a[4]);
        String[] ops = {"first", "last", "next", "prev", "fol", "pre", "isb", "cur"};
        for (String w : Files.readAllLines(Path.of(a[2]))) {
            if (w.isEmpty()) continue;
            StringBuilder sb = new StringBuilder();
            for (char ch : w.toCharArray()) sb.appendCodePoint(rep.get(ch));
            String s = sb.toString();
            BreakIterator bi = a[0].equals("S") ? BreakIterator.getSentenceInstance(Locale.ROOT) : BreakIterator.getWordInstance(Locale.ROOT);
            bi.setText(s);
            StringBuilder out = new StringBuilder(w).append('\t');
            for (int k = 0; k < nOps; k++) {
                String op = ops[rnd.nextInt(ops.length)];
                int arg = rnd.nextInt(s.length() + 1);
                String res;
                try {
                    switch (op) {
                        case "first": res = "" + bi.first(); break;
                        case "last": res = "" + bi.last(); break;
                        case "next": res = "" + bi.next(); break;
                        case "prev": res = "" + bi.previous(); break;
                        case "fol": res = "" + bi.following(arg); break;
                        case "pre": res = "" + bi.preceding(arg); break;
                        case "isb": res = bi.isBoundary(arg) ? "T" : "F"; break;
                        default: res = "" + bi.current();
                    }
                } catch (Exception e) { res = "EX"; }
                out.append(op).append(':').append(arg).append('=').append(res).append('/').append(bi.current()).append(' ');
            }
            System.out.println(out);
        }
    }
}
