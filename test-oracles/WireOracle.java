// SPDX-License-Identifier: AGPL-3.0-only
// Test oracle: runs Elasticsearch 9.6.0's own stream readers (black box,
// from the distribution's lib/) over transport message bodies the Rust
// transport layer (crates/es-transport) writes, and prints what
// Elasticsearch reads from them.
//
//   state <in.bin>
//       read a ClusterStateResponse body (ClusterStateResponse(StreamInput)
//       at the current transport version, with the named writeables of
//       ClusterModule and IndicesModule) and print the state as the
//       cluster state API renders it (JSON, every metric), then the
//       cluster settings and the hashes of consistent settings
//
// Usage: java -cp "<es>/lib/*;test-oracles" WireOracle state in.bin

import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import org.elasticsearch.TransportVersion;
import org.elasticsearch.action.admin.cluster.state.ClusterStateResponse;
import org.elasticsearch.cluster.ClusterModule;
import org.elasticsearch.common.Strings;
import org.elasticsearch.common.io.stream.NamedWriteableAwareStreamInput;
import org.elasticsearch.common.io.stream.NamedWriteableRegistry;
import org.elasticsearch.common.io.stream.StreamInput;
import org.elasticsearch.common.logging.LogConfigurator;
import org.elasticsearch.common.xcontent.ChunkedToXContent;
import org.elasticsearch.indices.IndicesModule;
import org.elasticsearch.xcontent.ToXContent;

public class WireOracle {
    public static void main(String[] args) throws Exception {
        // the logging provider the server's classes look up when loaded
        LogConfigurator.configureESLogging();
        switch (args[0]) {
            case "state" -> {
                byte[] body = Files.readAllBytes(Paths.get(args[1]));
                List<NamedWriteableRegistry.Entry> entries = new ArrayList<>(ClusterModule.getNamedWriteables());
                entries.addAll(IndicesModule.getNamedWriteables());
                NamedWriteableRegistry registry = new NamedWriteableRegistry(entries);
                StreamInput in = new NamedWriteableAwareStreamInput(StreamInput.wrap(body), registry);
                in.setTransportVersion(TransportVersion.current());
                ClusterStateResponse response = new ClusterStateResponse(in);
                if (in.available() > 0) {
                    throw new IllegalStateException(in.available() + " bytes left after the response");
                }
                ToXContent.Params params = new ToXContent.MapParams(Map.of("metric", "_all"));
                System.out.println(Strings.toString(ChunkedToXContent.wrapAsToXContent(response.getState()), params, true, false));
                // what the API context leaves out of the metadata
                var metadata = response.getState().metadata();
                System.out.println("persistent settings: " + metadata.persistentSettings());
                System.out.println("transient settings: " + metadata.transientSettings());
                System.out.println("hashes of consistent settings: " + metadata.hashesOfConsistentSettings());
            }
            default -> throw new IllegalArgumentException("unknown command [" + args[0] + "]");
        }
    }
}
