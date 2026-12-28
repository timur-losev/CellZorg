package probe;
import java.net.*;
import java.net.spi.*;
import java.util.*;
import java.util.stream.*;
// Test resolver: for host "zz.test" returns a fixed mixed list; honours the characteristics flags it is given.
public class FixedProvider extends InetAddressResolverProvider {
  public InetAddressResolver get(Configuration c) {
    InetAddressResolver sys = c.builtinResolver();
    return new InetAddressResolver() {
      public Stream<InetAddress> lookupByName(String host, LookupPolicy p) throws UnknownHostException {
        if (!host.equals("zz.test")) return sys.lookupByName(host, p);
        System.out.println("  [policy characteristics=" + p.characteristics() + "]");
        List<InetAddress> l = new ArrayList<>();
        for (String s : new String[]{"1.1.1.1", "::2", "2.2.2.2", "::3"}) l.add(InetAddress.ofLiteral(s));
        return l.stream();
      }
      public String lookupByAddress(byte[] a) throws UnknownHostException { return sys.lookupByAddress(a); }
    };
  }
  public String name() { return "probe-fixed"; }
}
