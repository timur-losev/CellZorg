/open prelude.jsh
h("# == NetworkInterface.getNetworkInterfaces() in enumeration order ==");
List<NetworkInterface> all = Collections.list(NetworkInterface.getNetworkInterfaces());
h("count=" + all.size());
for (NetworkInterface n : all) {
  StringBuilder sb = new StringBuilder();
  for (InetAddress a : Collections.list(n.getInetAddresses())) sb.append(a).append(' ');
  StringBuilder ib = new StringBuilder();
  for (InterfaceAddress ia : n.getInterfaceAddresses()) ib.append(ia).append(' ');
  String up; try { up = n.isUp() + " lb=" + n.isLoopback() + " virt=" + n.isVirtual() + " p2p=" + n.isPointToPoint() + " mc=" + n.supportsMulticast() + " mtu=" + n.getMTU(); } catch (Exception e) { up = "EX " + e; }
  h("idx=" + n.getIndex() + "\tname=" + n.getName() + "\tdisplay=" + n.getDisplayName() + "\tup=" + up + "\tparent=" + (n.getParent() == null ? "null" : n.getParent().getName()) + "\ttoString=" + n + "\taddrs=[" + sb + "]\tifaddrs=[" + ib + "]");
}
h("# == loopback specifics ==");
NetworkInterface lo = all.stream().filter(n -> { try { return n.isLoopback(); } catch (Exception e) { return false; } }).findFirst().orElse(null);
h("first loopback: " + lo);
if (lo != null) {
  h("lo addresses (enumeration): " + Collections.list(lo.getInetAddresses()));
  h("lo inetAddresses() stream: " + lo.inetAddresses().toList());
  h("lo interfaceAddresses: " + lo.getInterfaceAddresses());
  h("lo hardware: " + Arrays.toString(lo.getHardwareAddress()));
}
p("getByName(\"lo\")", () -> String.valueOf(NetworkInterface.getByName("lo")));
p("getByName(\"loopback_0\")", () -> String.valueOf(NetworkInterface.getByName("loopback_0")));
p("getByName(\"nonexistent\")", () -> String.valueOf(NetworkInterface.getByName("nonexistent")));
p("getByName(null)", () -> String.valueOf(NetworkInterface.getByName(null)));
p("getByIndex(1)", () -> String.valueOf(NetworkInterface.getByIndex(1)));
p("getByIndex(0)", () -> String.valueOf(NetworkInterface.getByIndex(0)));
p("getByIndex(-1)", () -> String.valueOf(NetworkInterface.getByIndex(-1)));
p("getByInetAddress(127.0.0.1)", () -> String.valueOf(NetworkInterface.getByInetAddress(A("127.0.0.1"))));
p("getByInetAddress(::1)", () -> String.valueOf(NetworkInterface.getByInetAddress(A("::1"))));
p("List<NetworkInterface>.toString (first 3)", () -> all.subList(0, Math.min(3, all.size())).toString());
p("second enumeration same order?", () -> Collections.list(NetworkInterface.getNetworkInterfaces()).equals(all));
p("networkInterfaces() stream same order?", () -> NetworkInterface.networkInterfaces().toList().equals(all));
p("fe80::1%loopback_0", () -> A("fe80::1%loopback_0"));
p("fe80::1%<lo name>", () -> A("fe80::1%" + lo.getName()));
p("::1%<lo name>", () -> A("::1%" + lo.getName()));
/exit
