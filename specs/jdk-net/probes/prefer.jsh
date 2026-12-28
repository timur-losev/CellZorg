/open prelude.jsh
h("# java.net.preferIPv6Addresses=" + System.getProperty("java.net.preferIPv6Addresses") + " jdk.net.allowAmbiguousIPAddressLiterals=" + System.getProperty("jdk.net.allowAmbiguousIPAddressLiterals"));
p("Arrays.toString(getAllByName(\"localhost\"))", () -> Arrays.toString(InetAddress.getAllByName("localhost")));
p("getByName(\"localhost\")", () -> InetAddress.getByName("localhost"));
p("getAllByName(\"\")", () -> InetAddress.getAllByName(""));
p("getLoopbackAddress()", () -> InetAddress.getLoopbackAddress());
p("new ISA(\"localhost\", 1)", () -> new InetSocketAddress("localhost", 1).toString());
for (String t : new String[]{"017.0.0.1", "0177.0.0.1", "1.2.3", "127.1", "2130706433", "01.02.03.04", "08.0.0.1", "0x7f.1", "4294967295", "4294967296", "1.16777215", "1.16777216", "1.2.65535", "1.2.65536", "00000000000001.2.3.4", "1.2.3.04", "1.2.3.00", "0.0.0.0", "00.0.0.0", "::ffff:017.0.0.1", "::017.0.0.1", "::ffff:1.2.3"})
  p("getByName(\"" + t + "\")", () -> InetAddress.getByName(t));
/exit
