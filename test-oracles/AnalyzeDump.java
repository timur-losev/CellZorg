// SPDX-License-Identifier: AGPL-3.0-only
// Test oracle: prints Lucene 10.5.2 StandardAnalyzer token streams (term,
// UTF-16 offsets, position increment, type, end() state) for NUL-separated
// values, or (--lower) every code point whose Character.toLowerCase differs.
// Output format is shared with `analyze-dump` (crates/core-analysis-lucene).
//
// Usage: java -cp "<es>/lib/*;test-oracles" AnalyzeDump <file> [maxTokenLength]
//        java -cp "<es>/lib/*;test-oracles" AnalyzeDump --lower

import java.io.BufferedWriter;
import java.io.OutputStreamWriter;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import org.apache.lucene.analysis.CharArraySet;
import org.apache.lucene.analysis.TokenStream;
import org.apache.lucene.analysis.standard.StandardAnalyzer;
import org.apache.lucene.analysis.tokenattributes.CharTermAttribute;
import org.apache.lucene.analysis.tokenattributes.OffsetAttribute;
import org.apache.lucene.analysis.tokenattributes.PositionIncrementAttribute;
import org.apache.lucene.analysis.tokenattributes.TypeAttribute;

public class AnalyzeDump {
    static String esc(String s) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '\\') b.append("\\\\");
            else if (c == '\t') b.append("\\t");
            else if (c == '\n') b.append("\\n");
            else if (c == '\r') b.append("\\r");
            else if (c < 0x20) b.append(String.format("\\u%04x", (int) c));
            else b.append(c);
        }
        return b.toString();
    }

    static void ln(PrintWriter out, String s) {
        out.print(s);
        out.print('\n'); // LF on every platform, like the Rust side
    }

    public static void main(String[] args) throws Exception {
        PrintWriter out = new PrintWriter(new BufferedWriter(new OutputStreamWriter(System.out, StandardCharsets.UTF_8), 1 << 16));
        if (args[0].equals("--lower")) {
            for (int cp = 0; cp <= 0x10FFFF; cp++) {
                if (cp >= 0xD800 && cp <= 0xDFFF) continue;
                int l = Character.toLowerCase(cp);
                if (l != cp) ln(out, Integer.toHexString(cp) + " " + Integer.toHexString(l));
            }
            out.flush();
            return;
        }
        String all = new String(Files.readAllBytes(Paths.get(args[0])), StandardCharsets.UTF_8);
        String[] docs = all.split("\u0000", -1);
        StandardAnalyzer an = new StandardAnalyzer(CharArraySet.EMPTY_SET);
        if (args.length > 1) an.setMaxTokenLength(Integer.parseInt(args[1]));
        for (int i = 0; i < docs.length; i++) {
            ln(out, "#" + i);
            try (TokenStream ts = an.tokenStream("f", docs[i])) {
                CharTermAttribute t = ts.addAttribute(CharTermAttribute.class);
                OffsetAttribute o = ts.addAttribute(OffsetAttribute.class);
                PositionIncrementAttribute p = ts.addAttribute(PositionIncrementAttribute.class);
                TypeAttribute ty = ts.addAttribute(TypeAttribute.class);
                ts.reset();
                while (ts.incrementToken()) {
                    ln(out, esc(t.toString()) + "\t" + o.startOffset() + "\t" + o.endOffset() + "\t"
                        + p.getPositionIncrement() + "\t" + ty.type());
                }
                ts.end();
                ln(out, "end\t" + o.endOffset() + "\t" + p.getPositionIncrement());
            }
        }
        out.flush();
    }
}
