// SPDX-License-Identifier: AGPL-3.0-only
// Oracle: run the same query through Lucene's IndexSearcher (default BM25)
// over a reader opened the way Elasticsearch opens shards (soft deletes on
// "__soft_deletes" via SoftDeletesDirectoryReaderWrapper), printing
// "rank docID scoreBitsHex score" for bit-exact comparison with lucene-search.
//
// Usage: SearchTest <index-dir> <k|count> <clause>...
//   clause := [must:|should:|not:|filter:]<spec>
//   spec   := <field>:<term> | <field>@<lo>..<hi>

import java.nio.file.Paths;
import org.apache.lucene.document.LongPoint;
import org.apache.lucene.index.*;
import org.apache.lucene.search.*;
import org.apache.lucene.store.FSDirectory;

public class SearchTest {
  static Query parseSpec(String spec) {
    int tilde = spec.indexOf('~');
    if (tilde >= 0) {
      String field = spec.substring(0, tilde);
      String[] words = spec.substring(tilde + 1).split("[+]");
      PhraseQuery.Builder pb = new PhraseQuery.Builder();
      for (String w : words) pb.add(new Term(field, w));
      return pb.build();
    }
    int hash = spec.indexOf('#');
    if (hash >= 0) {
      String range = spec.substring(hash + 1);
      int dots = range.indexOf("..");
      return org.apache.lucene.document.IntPoint.newRangeQuery(spec.substring(0, hash),
          Integer.parseInt(range.substring(0, dots)), Integer.parseInt(range.substring(dots + 2)));
    }
    int at = spec.indexOf('@');
    if (at >= 0) {
      String range = spec.substring(at + 1);
      int dots = range.indexOf("..");
      return LongPoint.newRangeQuery(spec.substring(0, at),
          Long.parseLong(range.substring(0, dots)), Long.parseLong(range.substring(dots + 2)));
    }
    int colon = spec.indexOf(':');
    return new TermQuery(new Term(spec.substring(0, colon), spec.substring(colon + 1)));
  }

  public static void main(String[] args) throws Exception {
    TermsDump.stubEsLogging(); // ES codec classes need ES's logging SPI
    try (FSDirectory dir = FSDirectory.open(Paths.get(args[0]));
         DirectoryReader reader = new SoftDeletesDirectoryReaderWrapper(
             DirectoryReader.open(dir), "__soft_deletes")) {
      BooleanQuery.Builder bb = new BooleanQuery.Builder();
      Query single = null;
      BooleanClause.Occur singleOccur = null;
      int clauses = 0;
      for (int i = 2; i < args.length; i++) {
        String c = args[i];
        BooleanClause.Occur occur = BooleanClause.Occur.SHOULD;
        if (c.startsWith("must:")) { occur = BooleanClause.Occur.MUST; c = c.substring(5); }
        else if (c.startsWith("should:")) { c = c.substring(7); }
        else if (c.startsWith("not:")) { occur = BooleanClause.Occur.MUST_NOT; c = c.substring(4); }
        else if (c.startsWith("filter:")) { occur = BooleanClause.Occur.FILTER; c = c.substring(7); }
        Query q = parseSpec(c);
        bb.add(q, occur);
        single = q;
        singleOccur = occur;
        clauses++;
      }
      Query q = (clauses == 1 && (singleOccur == BooleanClause.Occur.MUST
          || singleOccur == BooleanClause.Occur.SHOULD)) ? single : bb.build();
      IndexSearcher searcher = new IndexSearcher(reader);
      if (args[1].equals("count")) {
        System.out.println(searcher.count(q));
        return;
      }
      TopDocs top = searcher.search(q, Integer.parseInt(args[1]));
      int rank = 0;
      for (ScoreDoc sd : top.scoreDocs) {
        System.out.println(rank + " " + sd.doc + " "
            + String.format("%08x", Float.floatToIntBits(sd.score)) + " " + sd.score);
        rank++;
      }
    }
  }
}
