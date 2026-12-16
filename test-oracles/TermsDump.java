// SPDX-License-Identifier: AGPL-3.0-only
// Oracle for differential testing (TESTING.md L2/L3): prints terms+postings of
// every indexed field of every segment, in the exact line format of our Rust
// lucene-dump, using the real Lucene/Elasticsearch jars from the ES distro.
//
// Compile/run with the ES-bundled JDK and ES lib jars on the classpath:
//   jdk/bin/javac -cp "lib/*" TermsDump.java
//   jdk/bin/java  -cp "lib/*;." TermsDump <index-dir>

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Proxy;
import java.nio.file.Paths;
import org.apache.lucene.index.*;
import org.apache.lucene.search.DocIdSetIterator;
import org.apache.lucene.store.FSDirectory;
import org.apache.lucene.util.BytesRef;
import org.elasticsearch.logging.Level;
import org.elasticsearch.logging.Logger;
import org.elasticsearch.logging.internal.spi.LoggerFactory;

public class TermsDump {

  /** ES codec classes expect ES's logging SPI, which only the ES server
   *  bootstrap wires up. Outside the server, install a no-op factory. */
  static void stubEsLogging() {
    InvocationHandler noop = (proxy, method, a) -> {
      Class<?> r = method.getReturnType();
      if (r == boolean.class) return false;
      if (r == String.class) return "noop";
      return null;
    };
    Logger logger = (Logger) Proxy.newProxyInstance(
        TermsDump.class.getClassLoader(), new Class<?>[] {Logger.class}, noop);
    LoggerFactory.setInstance(new LoggerFactory() {
      @Override public Logger getLogger(String name) { return logger; }
      @Override public Logger getLogger(Class<?> clazz) { return logger; }
      @Override public void setRootLevel(Level level) {}
      @Override public Level getRootLevel() { return Level.INFO; }
    });
  }

  /** Mirror of the Rust dump's term printing: printable ASCII, else 0x-hex. */
  static String printable(BytesRef t) {
    boolean ascii = true;
    for (int i = 0; i < t.length; i++) {
      int b = t.bytes[t.offset + i] & 0xFF;
      if (b < 0x20 || b >= 0x7f) { ascii = false; break; }
    }
    if (ascii) return t.utf8ToString();
    StringBuilder sb = new StringBuilder("0x");
    for (int i = 0; i < t.length; i++) {
      sb.append(String.format("%02x", t.bytes[t.offset + i] & 0xFF));
    }
    return sb.toString();
  }

  public static void main(String[] args) throws Exception {
    stubEsLogging();
    try (FSDirectory dir = FSDirectory.open(Paths.get(args[0]));
         DirectoryReader reader = DirectoryReader.open(dir)) {
      for (LeafReaderContext ctx : reader.leaves()) {
        LeafReader leaf = ctx.reader();
        SegmentReader sr = (SegmentReader) leaf;
        System.out.println("segment " + sr.getSegmentName());

        // Points, mirroring "point <name> doc <id>: 0xhex" lines.
        for (FieldInfo fi : leaf.getFieldInfos()) {
          if (fi.getPointDimensionCount() > 0) {
            PointValues pv = leaf.getPointValues(fi.name);
            if (pv == null) continue;
            final String fname = fi.name;
            pv.intersect(new PointValues.IntersectVisitor() {
              @Override public void visit(int docID) {}
              @Override public void visit(int docID, byte[] packedValue) {
                StringBuilder sb = new StringBuilder();
                for (byte b : packedValue) sb.append(String.format("%02x", b & 0xFF));
                System.out.println("point " + fname + " doc " + docID + ": 0x" + sb);
              }
              @Override public PointValues.Relation compare(byte[] min, byte[] max) {
                return PointValues.Relation.CELL_CROSSES_QUERY;
              }
            });
          }
        }

        // Norms, mirroring "norm <name> doc <id>: v" lines.
        for (FieldInfo fi : leaf.getFieldInfos()) {
          if (fi.hasNorms()) {
            NumericDocValues n = leaf.getNormValues(fi.name);
            for (int d = n.nextDoc(); d != DocIdSetIterator.NO_MORE_DOCS; d = n.nextDoc()) {
              System.out.println("norm " + fi.name + " doc " + d + ": " + n.longValue());
            }
          }
        }

        // Doc values, mirroring the Rust dump's "dv <name> doc <id>: v1,v2" lines.
        for (FieldInfo fi : leaf.getFieldInfos()) {
          switch (fi.getDocValuesType()) {
            case NUMERIC -> {
              NumericDocValues v = leaf.getNumericDocValues(fi.name);
              for (int d = v.nextDoc(); d != DocIdSetIterator.NO_MORE_DOCS; d = v.nextDoc()) {
                System.out.println("dv " + fi.name + " doc " + d + ": " + v.longValue());
              }
            }
            case SORTED_NUMERIC -> {
              SortedNumericDocValues v = leaf.getSortedNumericDocValues(fi.name);
              for (int d = v.nextDoc(); d != DocIdSetIterator.NO_MORE_DOCS; d = v.nextDoc()) {
                StringBuilder sb = new StringBuilder();
                for (int k = 0; k < v.docValueCount(); k++) {
                  if (k > 0) sb.append(',');
                  sb.append(v.nextValue());
                }
                System.out.println("dv " + fi.name + " doc " + d + ": " + sb);
              }
            }
            case SORTED -> {
              SortedDocValues v = leaf.getSortedDocValues(fi.name);
              for (int d = v.nextDoc(); d != DocIdSetIterator.NO_MORE_DOCS; d = v.nextDoc()) {
                System.out.println(
                    "dv " + fi.name + " doc " + d + ": " + printable(v.lookupOrd(v.ordValue())));
              }
            }
            case SORTED_SET -> {
              SortedSetDocValues v = leaf.getSortedSetDocValues(fi.name);
              for (int d = v.nextDoc(); d != DocIdSetIterator.NO_MORE_DOCS; d = v.nextDoc()) {
                StringBuilder sb = new StringBuilder();
                for (int k = 0; k < v.docValueCount(); k++) {
                  if (k > 0) sb.append(',');
                  sb.append(printable(v.lookupOrd(v.nextOrd())));
                }
                System.out.println("dv " + fi.name + " doc " + d + ": " + sb);
              }
            }
            case BINARY -> {
              BinaryDocValues v = leaf.getBinaryDocValues(fi.name);
              for (int d = v.nextDoc(); d != DocIdSetIterator.NO_MORE_DOCS; d = v.nextDoc()) {
                System.out.println(
                    "dv " + fi.name + " doc " + d + ": " + printable(v.binaryValue()));
              }
            }
            case NONE -> {}
          }
        }

        // Stored fields, mirroring the Rust dump's "doc N: name=value" lines.
        StoredFields stored = leaf.storedFields();
        for (int i = 0; i < leaf.maxDoc(); i++) {
          StringBuilder sb = new StringBuilder();
          for (IndexableField f : stored.document(i).getFields()) {
            if (sb.length() > 0) sb.append(' ');
            sb.append(f.name()).append('=');
            if (f.binaryValue() != null) sb.append(printable(f.binaryValue()));
            else if (f.stringValue() != null) sb.append(f.stringValue());
            else if (f.numericValue() != null) sb.append(f.numericValue());
          }
          System.out.println("doc " + i + ": " + sb);
        }
        for (FieldInfo fi : leaf.getFieldInfos()) {
          if (fi.getIndexOptions() == IndexOptions.NONE) continue;
          Terms terms = leaf.terms(fi.name);
          if (terms == null) continue;
          System.out.println("terms of " + fi.name
              + ": " + terms.size()
              + " terms, sumDocFreq=" + terms.getSumDocFreq()
              + ", sumTTF=" + terms.getSumTotalTermFreq()
              + ", docCount=" + terms.getDocCount());
          TermsEnum te = terms.iterator();
          BytesRef t;
          boolean withFreq = fi.getIndexOptions() != IndexOptions.DOCS;
          boolean withPos =
              fi.getIndexOptions().compareTo(IndexOptions.DOCS_AND_FREQS_AND_POSITIONS) >= 0;
          while ((t = te.next()) != null) {
            StringBuilder sb = new StringBuilder();
            PostingsEnum pe = te.postings(null,
                withPos ? PostingsEnum.POSITIONS : withFreq ? PostingsEnum.FREQS : PostingsEnum.NONE);
            int d;
            while ((d = pe.nextDoc()) != DocIdSetIterator.NO_MORE_DOCS) {
              if (sb.length() > 0) sb.append(' ');
              sb.append(d);
              if (withFreq) sb.append(':').append(pe.freq());
              if (withPos) {
                sb.append('@');
                for (int j = 0; j < pe.freq(); j++) {
                  if (j > 0) sb.append(',');
                  sb.append(pe.nextPosition());
                }
              }
            }
            System.out.println("  " + printable(t)
                + " df=" + te.docFreq()
                + " ttf=" + te.totalTermFreq()
                + " -> [" + sb + "]");
          }
        }
      }
    }
  }
}
