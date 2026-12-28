import java.net.*; import java.util.*;
public class Order { public static void main(String[] a) throws Exception {
  System.out.println("prop=[" + System.getProperty("java.net.preferIPv6Addresses") + "] " + Arrays.toString(InetAddress.getAllByName("zz.test")) + " getByName=" + InetAddress.getByName("zz.test"));
} }
