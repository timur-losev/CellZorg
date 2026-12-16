// SPDX-License-Identifier: AGPL-3.0-only
// Test oracle: runs Elasticsearch 9.6.0's own XContent classes (black box,
// from the distribution's lib/) to produce reference bytes for the Rust
// on-disk format writers in crates/es-codec.
//
//   smile <in.json> <out.smile>
//       parse JSON with ES's JSON XContent and copy the structure into a
//       Smile XContentBuilder (the builder MetadataStateFormat uses)
//
// Usage: java -cp "<es>/lib/*;test-oracles" FormatOracle smile in.json out.smile

import java.io.ByteArrayOutputStream;
import java.nio.file.Files;
import java.nio.file.Paths;
import org.elasticsearch.xcontent.XContentBuilder;
import org.elasticsearch.xcontent.XContentFactory;
import org.elasticsearch.xcontent.XContentParser;
import org.elasticsearch.xcontent.XContentParserConfiguration;
import org.elasticsearch.xcontent.XContentType;

public class FormatOracle {
    public static void main(String[] args) throws Exception {
        switch (args[0]) {
            case "smile" -> {
                byte[] json = Files.readAllBytes(Paths.get(args[1]));
                ByteArrayOutputStream bos = new ByteArrayOutputStream();
                try (
                    XContentParser parser = XContentType.JSON.xContent().createParser(XContentParserConfiguration.EMPTY, json);
                    XContentBuilder builder = XContentFactory.contentBuilder(XContentType.SMILE, bos)
                ) {
                    parser.nextToken();
                    builder.copyCurrentStructure(parser);
                }
                Files.write(Paths.get(args[2]), bos.toByteArray());
            }
            default -> throw new IllegalArgumentException("unknown command " + args[0]);
        }
    }
}
