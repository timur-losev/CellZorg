/open prelude.jsh
h("# jdk.net.allowAmbiguousIPAddressLiterals=" + System.getProperty("jdk.net.allowAmbiguousIPAddressLiterals"));
for (String t : new String[]{"0x7f.0.0.1", "0X7F.0.0.1", "0x100.0.0.1", "1.2.3.0x4", "1.2.3.0256", "1.2.3.0400", "1.2.3.0377", "0377.0.0.1", "0400.0.0.1", "0001.2.3.4", "00001.2.3.4", "000001.2.3.4", "0000001.2.3.4", "1.2.3.4.", "127.0.0.1.", "0x7f000001", "017700000001", "0x", "0xg.1", "1.2.3.09", "1.2.3.019", "1.2.3.0256x", "1..2", ".1.2.3", "1.2.3.4a", "zz-no-such-host-xyz", "a.b"})
  p("getByName(\"" + t + "\")", () -> InetAddress.getByName(t));
/exit
