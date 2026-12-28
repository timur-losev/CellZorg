// SPDX-License-Identifier: AGPL-3.0-only
// Method: original. Converts the dictionaries of Lucene 10.5.2's smartcn
// module, which Lucene ships as Java-serialized arrays
//   lucene/analysis/smartcn/src/resources/org/apache/lucene/analysis/cn/smart/hhmm/coredict.mem
//   lucene/analysis/smartcn/src/resources/org/apache/lucene/analysis/cn/smart/hhmm/bigramdict.mem
// (read in the order WordDictionary.loadFromObjectInputStream and
// BigramDictionary.loadFromInputStream read them), into the little-endian
// files crates/core-analysis-lucene/src/smartcn.rs embeds. The JDK's own
// ObjectInputStream does the reading; no serialization code is ported.
//
// Usage: java tools/GenSmartcnData.java <lucene-root> <out-dir>
//        (the JDK bundled with the reference distribution runs it)

import java.io.BufferedOutputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.ObjectInputFilter;
import java.io.ObjectInputStream;
import java.io.OutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;

public class GenSmartcnData {
    static final String HHMM = "lucene/analysis/smartcn/src/resources/org/apache/lucene/analysis/cn/smart/hhmm/";

    /** Little-endian writes over a DataOutputStream (which writes big-endian). */
    static final class Le implements AutoCloseable {
        final DataOutputStream out;

        Le(OutputStream o) {
            out = new DataOutputStream(new BufferedOutputStream(o, 1 << 16));
        }

        void u16(int v) throws IOException {
            out.write(v & 0xFF);
            out.write((v >>> 8) & 0xFF);
        }

        void i32(int v) throws IOException {
            out.writeInt(Integer.reverseBytes(v));
        }

        void i64(long v) throws IOException {
            out.writeLong(Long.reverseBytes(v));
        }

        void magic(String m) throws IOException {
            out.writeBytes(m);
        }

        @Override
        public void close() throws IOException {
            out.close();
        }
    }

    /** Only arrays of primitives, as the dictionaries' own filter allows. */
    static ObjectInputStream open(Path p) throws IOException {
        InputStream in = Files.newInputStream(p);
        ObjectInputStream ois = new ObjectInputStream(in);
        ois.setObjectInputFilter(info -> {
            Class<?> cl = info.serialClass();
            if (cl == null) return ObjectInputFilter.Status.UNDECIDED;
            while (cl.isArray()) cl = cl.getComponentType();
            return cl.isPrimitive() ? ObjectInputFilter.Status.ALLOWED : ObjectInputFilter.Status.REJECTED;
        });
        return ois;
    }

    /**
     * "SCWD", then wordIndexTable (count, i16 each) and charIndexTable
     * (count, u16 each), then the word tables: their count, and for each
     * one its item count (-1: none), then per item its frequency and its
     * length in chars (-1: none) with the chars.
     */
    static void core(Path in, Path out) throws Exception {
        short[] wordIndexTable;
        char[] charIndexTable;
        char[][][] items;
        int[][] freqs;
        try (ObjectInputStream ois = open(in)) {
            wordIndexTable = (short[]) ois.readObject();
            charIndexTable = (char[]) ois.readObject();
            items = (char[][][]) ois.readObject();
            freqs = (int[][]) ois.readObject();
        }
        int words = 0;
        try (Le le = new Le(Files.newOutputStream(out))) {
            le.magic("SCWD");
            le.i32(wordIndexTable.length);
            for (short s : wordIndexTable) le.u16(s);
            le.i32(charIndexTable.length);
            for (char c : charIndexTable) le.u16(c);
            le.i32(items.length);
            for (int i = 0; i < items.length; i++) {
                if (items[i] == null) {
                    if (freqs[i] != null) throw new IllegalStateException("frequencies without words at " + i);
                    le.i32(-1);
                    continue;
                }
                if (freqs[i] == null || freqs[i].length != items[i].length) {
                    throw new IllegalStateException("word and frequency tables differ at " + i);
                }
                le.i32(items[i].length);
                for (int j = 0; j < items[i].length; j++) {
                    le.i32(freqs[i][j]);
                    char[] w = items[i][j];
                    if (w == null) {
                        le.i32(-1);
                    } else {
                        le.i32(w.length);
                        for (char c : w) le.u16(c);
                    }
                    words++;
                }
            }
        }
        System.out.println("coredict: " + wordIndexTable.length + " slots, " + items.length + " tables, " + words + " words");
    }

    /**
     * "SCBG", then the table length, the hashes (i64 each) and the
     * frequencies (i32 each), slot by slot.
     */
    static void bigram(Path in, Path out) throws Exception {
        long[] hashes;
        int[] freqs;
        try (ObjectInputStream ois = open(in)) {
            hashes = (long[]) ois.readObject();
            freqs = (int[]) ois.readObject();
        }
        if (hashes.length != freqs.length) throw new IllegalStateException("bigram tables differ in length");
        int used = 0;
        try (Le le = new Le(Files.newOutputStream(out))) {
            le.magic("SCBG");
            le.i32(hashes.length);
            for (long h : hashes) le.i64(h);
            for (int f : freqs) le.i32(f);
        }
        for (int i = 0; i < hashes.length; i++) if (hashes[i] != 0) used++;
        System.out.println("bigramdict: " + hashes.length + " slots, " + used + " in use");
    }

    public static void main(String[] args) throws Exception {
        Path root = Paths.get(args[0]);
        Path out = Paths.get(args[1]);
        core(root.resolve(HHMM + "coredict.mem"), out.resolve("smartcn_coredict.bin"));
        bigram(root.resolve(HHMM + "bigramdict.mem"), out.resolve("smartcn_bigramdict.bin"));
    }
}
