/open prelude.jsh
h("# anyLocal loopback linkLocal siteLocal multicast | MCGlobal MCNodeLocal MCLinkLocal MCSiteLocal MCOrgLocal");
for (String t : new String[]{"0.0.0.1", "0.255.255.255", "::1%1", "fe80::1%1", "224.0.0.255", "224.0.1.0", "238.255.255.255", "239.0.0.0", "239.191.255.255", "239.192.0.0", "239.195.255.255", "239.196.0.0", "239.254.255.255", "239.255.0.0", "ff10::", "ff31::1", "ff32::1", "fff2::1", "ff03::1", "ff04::1", "ff06::1", "ff07::1", "ff09::1", "ff0d::1", "fe80::ffff:1", "fec0::%1", "::ffff:0:1", "::ffff:7f00:1", "::0.0.0.1"})
  p(t, () -> { InetAddress a = A(t); return String.format("%-12s %s %s %s %s %s | %s %s %s %s %s  %s", a.getClass().getSimpleName(),
  b(a.isAnyLocalAddress()), b(a.isLoopbackAddress()), b(a.isLinkLocalAddress()), b(a.isSiteLocalAddress()), b(a.isMulticastAddress()),
  b(a.isMCGlobal()), b(a.isMCNodeLocal()), b(a.isMCLinkLocal()), b(a.isMCSiteLocal()), b(a.isMCOrgLocal()), a); });
/exit
