// SPDX-License-Identifier: AGPL-3.0-only
// Test oracle: prints Lucene 10.5.2 analyzer token streams (term, UTF-16
// offsets, position increment, type, end() state) for NUL-separated values:
// StandardAnalyzer without stop words, or one of the other analyzers
// Elasticsearch pre-builds (PreBuiltAnalyzers). --lower prints every code
// point whose Character.toLowerCase differs; --chartables the code point
// ranges of Character.isLetter and Character.isWhitespace (the JDK's Unicode
// data, which CharTokenizer subclasses consult) and the code points
// Character.toLowerCase and Character.toUpperCase change, then the ranges of
// Character.getType and Character's general category constants, then the
// ranges of Character.UnicodeScript.of.
// Output format is shared with `analyze-dump` (crates/core-analysis-lucene).
//
// Usage: java -cp "<es>/lib/*;test-oracles" AnalyzeDump <file> [maxTokenLength]
//        java -cp "<es>/lib/*;test-oracles" AnalyzeDump --analyzer <keyword|whitespace|simple|stop> <file>
//        java -cp "<es>/lib/*;<smartcn>;test-oracles" AnalyzeDump --analyzer <smartcn|smartcn_tokenizer> <file>
//          (<smartcn>: Lucene's smartcn module, classes and resources, from
//          sources/lucene-10.5.2/lucene/analysis/smartcn; loaded by name)
//        java -cp "<es>/lib/*;<nori>;test-oracles" AnalyzeDump --analyzer <nori|nori_tokenizer|nori_mixed|
//          nori_none|nori_punct|nori_unigrams|nori_user|nori_number|nori_mixed_number|nori_graph> <file>
//          (<nori>: Lucene's nori module, classes and resources, loaded by
//          name; each token's line adds its position length and its
//          posType|leftPOS|rightPOS|morphemes|reading attributes)
//        java -cp "<es>/lib/*;test-oracles" AnalyzeDump --lower
//        java -cp "<es>/lib/*;test-oracles" AnalyzeDump --chartables

import java.io.BufferedWriter;
import java.io.OutputStreamWriter;
import java.io.PrintWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.function.IntPredicate;
import org.apache.lucene.analysis.Analyzer;
import org.apache.lucene.analysis.CharArraySet;
import org.apache.lucene.analysis.core.KeywordAnalyzer;
import org.apache.lucene.analysis.core.SimpleAnalyzer;
import org.apache.lucene.analysis.core.StopAnalyzer;
import org.apache.lucene.analysis.core.WhitespaceAnalyzer;
import org.apache.lucene.analysis.en.EnglishAnalyzer;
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

    /** Inclusive hex ranges of the code points (surrogates included) the predicate accepts. */
    static void ranges(PrintWriter out, String name, IntPredicate p) {
        int start = -1;
        for (int cp = 0; cp <= 0x110000; cp++) {
            boolean in = cp <= 0x10FFFF && p.test(cp);
            if (in && start < 0) start = cp;
            if (!in && start >= 0) {
                ln(out, name + " " + Integer.toHexString(start) + " " + Integer.toHexString(cp - 1));
                start = -1;
            }
        }
    }

    /**
     * Inclusive hex ranges of Character.getType (surrogates included), as
     * "type lo hi category", then each public static byte field of Character
     * whose name does not start with DIRECTIONALITY, as "field name value".
     */
    static void types(PrintWriter out) throws Exception {
        int start = 0;
        int type = Character.getType(0);
        for (int cp = 1; cp <= 0x110000; cp++) {
            int t = cp <= 0x10FFFF ? Character.getType(cp) : -1;
            if (t != type) {
                ln(out, "type " + Integer.toHexString(start) + " " + Integer.toHexString(cp - 1) + " " + type);
                start = cp;
                type = t;
            }
        }
        for (java.lang.reflect.Field f : Character.class.getFields()) {
            int m = f.getModifiers();
            if (f.getName().startsWith("DIRECTIONALITY") == false
                && java.lang.reflect.Modifier.isPublic(m)
                && java.lang.reflect.Modifier.isStatic(m)
                && f.getType() == byte.class) {
                ln(out, "field " + f.getName() + " " + f.getByte(null));
            }
        }
    }

    /**
     * Inclusive hex ranges of Character.UnicodeScript.of (surrogates
     * included), as "script lo hi ordinal name".
     */
    static void scripts(PrintWriter out) {
        int start = 0;
        Character.UnicodeScript script = Character.UnicodeScript.of(0);
        for (int cp = 1; cp <= 0x110000; cp++) {
            Character.UnicodeScript s = cp <= 0x10FFFF ? Character.UnicodeScript.of(cp) : null;
            if (s != script) {
                ln(out, "script " + Integer.toHexString(start) + " " + Integer.toHexString(cp - 1) + " "
                    + script.ordinal() + " " + script.name());
                start = cp;
                script = s;
            }
        }
    }

    /** The user dictionary of the nori_user analyzer. */
    static final String NORI_USER_DICT = "c++\nC샤프\n세종\n세종시 세종 시\n대한민국날씨\n대한민국날씨 대한 민국 날씨\n";

    /** A nori analyzer, its Lucene classes loaded by name. */
    static Analyzer nori(String mode) throws Exception {
        if (mode.equals("nori")) {
            return (Analyzer) Class.forName("org.apache.lucene.analysis.ko.KoreanAnalyzer").getConstructor().newInstance();
        }
        Class<?> tokCls = Class.forName("org.apache.lucene.analysis.ko.KoreanTokenizer");
        @SuppressWarnings({"unchecked", "rawtypes"})
        Class<Enum> modeCls = (Class<Enum>) Class.forName("org.apache.lucene.analysis.ko.KoreanTokenizer$DecompoundMode");
        Class<?> dictCls = Class.forName("org.apache.lucene.analysis.ko.dict.UserDictionary");
        Class<?> tagCls = Class.forName("org.apache.lucene.analysis.ko.POS$Tag");
        @SuppressWarnings("unchecked")
        Enum<?> decompound = Enum.valueOf(modeCls, switch (mode) {
            case "nori_mixed", "nori_graph", "nori_mixed_number" -> "MIXED";
            case "nori_none" -> "NONE";
            default -> "DISCARD";
        });
        Object userDict = mode.equals("nori_user")
            ? dictCls.getMethod("open", java.io.Reader.class).invoke(null, new java.io.StringReader(NORI_USER_DICT))
            : null;
        boolean unigrams = mode.equals("nori_unigrams");
        boolean discardPunctuation = !(mode.equals("nori_punct") || mode.endsWith("_number"));
        java.lang.reflect.Constructor<?> ctor = tokCls.getConstructor(org.apache.lucene.util.AttributeFactory.class, dictCls,
            modeCls, boolean.class, boolean.class);
        return new Analyzer() {
            @Override
            protected TokenStreamComponents createComponents(String field) {
                try {
                    org.apache.lucene.analysis.Tokenizer tok = (org.apache.lucene.analysis.Tokenizer) ctor.newInstance(
                        org.apache.lucene.analysis.TokenStream.DEFAULT_TOKEN_ATTRIBUTE_FACTORY, userDict, decompound, unigrams,
                        discardPunctuation);
                    TokenStream stream = tok;
                    if (mode.endsWith("_number")) {
                        java.util.Set<Object> tags = new java.util.HashSet<>();
                        tags.add(tagCls.getMethod("valueOf", String.class).invoke(null, "SP"));
                        stream = (TokenStream) Class.forName("org.apache.lucene.analysis.ko.KoreanPartOfSpeechStopFilter")
                            .getConstructor(TokenStream.class, java.util.Set.class).newInstance(stream, tags);
                        stream = (TokenStream) Class.forName("org.apache.lucene.analysis.ko.KoreanNumberFilter")
                            .getConstructor(TokenStream.class).newInstance(stream);
                    } else if (mode.equals("nori_graph")) {
                        stream = (TokenStream) Class.forName("org.apache.lucene.analysis.ko.KoreanPartOfSpeechStopFilter")
                            .getConstructor(TokenStream.class).newInstance(stream);
                        stream = (TokenStream) Class.forName("org.apache.lucene.analysis.ko.KoreanReadingFormFilter")
                            .getConstructor(TokenStream.class).newInstance(stream);
                    }
                    return new TokenStreamComponents(tok, stream);
                } catch (ReflectiveOperationException e) {
                    throw new RuntimeException(e);
                }
            }
        };
    }

    /** Every code point the case mapping changes, with its mapping (surrogates excluded). */
    static void mappings(PrintWriter out, String name, java.util.function.IntUnaryOperator f) {
        for (int cp = 0; cp <= 0x10FFFF; cp++) {
            if (cp >= 0xD800 && cp <= 0xDFFF) continue;
            int m = f.applyAsInt(cp);
            if (m != cp) ln(out, name + " " + Integer.toHexString(cp) + " " + Integer.toHexString(m));
        }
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
        if (args[0].equals("--chartables")) {
            ranges(out, "letter", Character::isLetter);
            ranges(out, "whitespace", Character::isWhitespace);
            mappings(out, "lower", Character::toLowerCase);
            mappings(out, "upper", Character::toUpperCase);
            types(out);
            scripts(out);
            out.flush();
            return;
        }
        Analyzer an;
        String file;
        if (args[0].equals("--analyzer")) {
            file = args[2];
            an = switch (args[1]) {
                case "keyword" -> new KeywordAnalyzer();
                case "whitespace" -> new WhitespaceAnalyzer();
                case "simple" -> new SimpleAnalyzer();
                case "stop" -> new StopAnalyzer(EnglishAnalyzer.ENGLISH_STOP_WORDS_SET);
                case "smartcn" -> (Analyzer) Class.forName("org.apache.lucene.analysis.cn.smart.SmartChineseAnalyzer")
                    .getConstructor().newInstance();
                case "smartcn_tokenizer" -> new Analyzer() {
                    @Override
                    protected TokenStreamComponents createComponents(String field) {
                        try {
                            return new TokenStreamComponents((org.apache.lucene.analysis.Tokenizer) Class
                                .forName("org.apache.lucene.analysis.cn.smart.HMMChineseTokenizer")
                                .getConstructor().newInstance());
                        } catch (ReflectiveOperationException e) {
                            throw new RuntimeException(e);
                        }
                    }
                };
                default -> {
                    if (args[1].startsWith("nori")) {
                        yield nori(args[1]);
                    }
                    throw new IllegalArgumentException("unknown analyzer " + args[1]);
                }
            };
        } else {
            file = args[0];
            StandardAnalyzer std = new StandardAnalyzer(CharArraySet.EMPTY_SET);
            if (args.length > 1) std.setMaxTokenLength(Integer.parseInt(args[1]));
            an = std;
        }
        String all = new String(Files.readAllBytes(Paths.get(file)), StandardCharsets.UTF_8);
        String[] docs = all.split("\u0000", -1);
        for (int i = 0; i < docs.length; i++) {
            ln(out, "#" + i);
            try (TokenStream ts = an.tokenStream("f", docs[i])) {
                CharTermAttribute t = ts.addAttribute(CharTermAttribute.class);
                OffsetAttribute o = ts.addAttribute(OffsetAttribute.class);
                PositionIncrementAttribute p = ts.addAttribute(PositionIncrementAttribute.class);
                TypeAttribute ty = ts.addAttribute(TypeAttribute.class);
                boolean nori = args[0].equals("--analyzer") && args[1].startsWith("nori");
                ts.reset();
                while (ts.incrementToken()) {
                    String extra = "";
                    if (nori) {
                        java.util.Map<String, Object> attrs = new java.util.HashMap<>();
                        ts.reflectWith((cls, key, value) -> attrs.put(key, value));
                        extra = "\t" + attrs.get("positionLength") + "\t" + attrs.get("posType") + "|" + attrs.get("leftPOS")
                            + "|" + attrs.get("rightPOS") + "|" + attrs.get("morphemes") + "|" + attrs.get("reading");
                    }
                    ln(out, esc(t.toString()) + "\t" + o.startOffset() + "\t" + o.endOffset() + "\t"
                        + p.getPositionIncrement() + "\t" + ty.type() + esc(extra));
                }
                ts.end();
                ln(out, "end\t" + o.endOffset() + "\t" + p.getPositionIncrement());
            }
        }
        out.flush();
    }
}
