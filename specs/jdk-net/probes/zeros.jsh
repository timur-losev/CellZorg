/open prelude.jsh
for (int n = 1; n <= 16; n++) { String z = "0".repeat(n - 1) + "1"; String t1 = z + ".2.3.4", t2 = "1.2.3." + z, t3 = "1." + z, t4 = z; p(t1, () -> InetAddress.getByName(t1)); p(t2, () -> InetAddress.getByName(t2)); p(t3, () -> InetAddress.getByName(t3)); p(t4, () -> InetAddress.getByName(t4)); }
p("1.2.3.0000000255", () -> InetAddress.getByName("1.2.3.0000000255"));
p("1.2.3.00000000255", () -> InetAddress.getByName("1.2.3.00000000255"));
p("1.2.3.0000000256", () -> InetAddress.getByName("1.2.3.0000000256"));
/exit
