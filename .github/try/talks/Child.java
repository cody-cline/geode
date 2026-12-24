import java.net.*;
public class Child {
    public static void main(String[] a) {
        for (int port : new int[] {Integer.parseInt(a[0]), 41010, 41011}) for (String at : new String[] {"127.0.0.1", "127.0.0.2"})
            try (Socket s = new Socket()) { s.connect(new InetSocketAddress(at, port), 5000); System.out.println("a second Java, " + port + " at " + at + ": connected"); }
            catch (Exception e) { System.out.println("a second Java, " + port + " at " + at + ": NO (" + e.getMessage() + ")"); }
    }
}
