// SPDX-License-Identifier: AGPL-3.0-only
// Corpus builder: mutate a (Rust-written) index with Java's IndexWriter the
// way Elasticsearch does — soft deletes on "__soft_deletes", no merging —
// producing a multi-segment commit with hard deletes (.liv), generation-
// updated field infos / doc values on the original segment, and a new
// Java-flushed segment.
//
// Usage: MutateTest <index-dir>

import java.nio.file.Paths;
import org.apache.lucene.analysis.standard.StandardAnalyzer;
import org.apache.lucene.document.*;
import org.apache.lucene.index.*;
import org.apache.lucene.store.FSDirectory;
import org.apache.lucene.util.BytesRef;

public class MutateTest {
  static Document doc(int i) {
    Document d = new Document();
    String uniq = String.format("u%04d", i);
    d.add(new StringField("uniq", uniq, Field.Store.NO));
    d.add(new StringField("tag", "t07", Field.Store.NO));
    d.add(new SortedSetDocValuesField("tag", new BytesRef("t07")));
    d.add(new TextField("txt", "common java replaced " + uniq + " common", Field.Store.NO));
    d.add(new StoredField("body", "replaced by java " + uniq));
    return d;
  }

  public static void main(String[] args) throws Exception {
    try (FSDirectory dir = FSDirectory.open(Paths.get(args[0]))) {
      IndexWriterConfig cfg = new IndexWriterConfig(new StandardAnalyzer());
      cfg.setOpenMode(IndexWriterConfig.OpenMode.APPEND);
      cfg.setMergePolicy(NoMergePolicy.INSTANCE);
      cfg.setSoftDeletesField("__soft_deletes");
      try (IndexWriter w = new IndexWriter(dir, cfg)) {
        w.deleteDocuments(new Term("tag", "t08")); // hard deletes -> .liv
        for (int i = 10; i < 20; i++) {             // soft updates -> dv gen + new docs
          w.softUpdateDocument(new Term("uniq", String.format("u%04d", i)), doc(i),
              new NumericDocValuesField("__soft_deletes", 1));
        }
        w.commit();
      }
      try (DirectoryReader r = DirectoryReader.open(dir)) {
        System.out.println("leaves=" + r.leaves().size() + " maxDoc=" + r.maxDoc()
            + " numDocs(hard only)=" + r.numDocs());
      }
    }
  }
}
