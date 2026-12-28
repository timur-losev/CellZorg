import java.net.*; import java.util.*;
public class Lh { public static void main(String[] a) throws Exception { System.out.println(Arrays.toString(InetAddress.getAllByName("localhost")) + " loopback=" + InetAddress.getLoopbackAddress() + " empty=" + Arrays.toString(InetAddress.getAllByName(""))); } }
