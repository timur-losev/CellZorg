// SPDX-License-Identifier: AGPL-3.0-only
// Oracle: run the same TermQuery/BooleanQuery through Lucene's IndexSearcher
// (default BM25) and print "rank docID scoreBitsHex score" for bit-exact
// comparison with lucene-search.
//
// Usage: SearchTest <index-dir> <k> <clause>...
//   clause := [must:|should:|not:]<field>:<term>

import java.nio.file.Paths;
import org.apache.lucene.index.*;
import org.apache.lucene.search.*;
import org.apache.lucene.store.FSDirectory;

public class SearchTest {
  public static void main(String[] args) throws Exception {
    try (FSDirectory dir = FSDirectory.open(Paths.get(args[0]));
         DirectoryReader reader = DirectoryReader.open(dir)) {
      int k = Integer.parseInt(args[1]);
      BooleanQuery.Builder bb = new BooleanQuery.Builder();
      Query single = null;
      int clauses = 0;
      for (int i = 2; i < args.length; i++) {
        String c = args[i];
        BooleanClause.Occur occur = BooleanClause.Occur.SHOULD;
        if (c.startsWith("must:")) { occur = BooleanClause.Occur.MUST; c = c.substring(5); }
        else if (c.startsWith("should:")) { c = c.substring(7); }
        else if (c.startsWith("not:")) { occur = BooleanClause.Occur.MUST_NOT; c = c.substring(4); }
        int colon = c.indexOf(':');
        Query tq = new TermQuery(new Term(c.substring(0, colon), c.substring(colon + 1)));
        bb.add(tq, occur);
        single = tq;
        clauses++;
      }
      Query q = (clauses == 1 && !args[2].startsWith("not:")) ? single : bb.build();
      IndexSearcher searcher = new IndexSearcher(reader);
      TopDocs top = searcher.search(q, k);
      int rank = 0;
      for (ScoreDoc sd : top.scoreDocs) {
        System.out.println(rank + " " + sd.doc + " "
            + String.format("%08x", Float.floatToIntBits(sd.score)) + " " + sd.score);
        rank++;
      }
    }
  }
}
