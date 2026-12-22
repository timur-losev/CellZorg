// SPDX-License-Identifier: AGPL-3.0-only
// Method: original (test oracle)
//
// Test oracle: the shallow sizes Lucene's RamUsageEstimator gives the write
// request classes of Elasticsearch 9.6.0 on the reference JVM (black box,
// from the distribution's lib/ and its bundled JDK). The indexing pressure
// figures are built from them (crates/es-rest/src/write_pressure.rs).
//
//   java -cp "<es-dist>/lib/*" ShallowSizes.java
//
// 9.6.0 with its bundled JDK: BulkRequest 96, BulkShardRequest 80,
// BulkItemRequest 24, IndexRequest 152, DeleteRequest 104, UpdateRequest 112,
// String 24, array header 16.

import org.apache.lucene.util.RamUsageEstimator;

public class ShallowSizes {
    public static void main(String[] args) throws Exception {
        String[] classes = {
            "org.elasticsearch.action.bulk.BulkRequest",
            "org.elasticsearch.action.bulk.BulkShardRequest",
            "org.elasticsearch.action.bulk.BulkItemRequest",
            "org.elasticsearch.action.index.IndexRequest",
            "org.elasticsearch.action.delete.DeleteRequest",
            "org.elasticsearch.action.update.UpdateRequest" };
        for (String name : classes) {
            Class<?> c = Class.forName(name, false, ShallowSizes.class.getClassLoader());
            System.out.println(name + " " + RamUsageEstimator.shallowSizeOfInstance(c));
        }
        System.out.println("String " + RamUsageEstimator.shallowSizeOfInstance(String.class));
        System.out.println("array header " + RamUsageEstimator.NUM_BYTES_ARRAY_HEADER);
    }
}
