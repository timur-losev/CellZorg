// SPDX-License-Identifier: AGPL-3.0-only
// Oracle: the strictest writer-compat test — Java IndexWriter opens a
// Rust-written index, adds one more document, and force-merges everything
// into a new segment. Merging decodes every posting, stored field and term.

import java.nio.file.Paths;
import org.apache.lucene.analysis.standard.StandardAnalyzer;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.store.FSDirectory;

public class MergeTest {
  public static void main(String[] args) throws Exception {
    try (FSDirectory dir = FSDirectory.open(Paths.get(args[0]))) {
      IndexWriterConfig cfg = new IndexWriterConfig(new StandardAnalyzer());
      cfg.setOpenMode(IndexWriterConfig.OpenMode.APPEND);
      try (IndexWriter w = new IndexWriter(dir, cfg)) {
        Document d = new Document();
        d.add(new StringField("tag", "java", Field.Store.NO));
        d.add(new SortedSetDocValuesField("tag", new org.apache.lucene.util.BytesRef("java")));
        d.add(new StringField("uniq", "u-java", Field.Store.NO));
        d.add(new StoredField("body", "added by java"));
        w.addDocument(d);
        w.forceMerge(1);
        w.commit();
      }
      try (DirectoryReader r = DirectoryReader.open(dir)) {
        System.out.println("merged: segments=" + r.leaves().size() + " maxDoc=" + r.maxDoc());
        Terms t = r.leaves().get(0).reader().terms("tag");
        TermsEnum te = t.iterator();
        org.apache.lucene.util.BytesRef b;
        while ((b = te.next()) != null) {
          System.out.println("tag term " + b.utf8ToString() + " df=" + te.docFreq());
        }
        System.out.println("doc 60 body = "
            + r.storedFields().document(60).get("body"));
      }
    }
  }
}
