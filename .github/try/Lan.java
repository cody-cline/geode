import java.net.*;

/** Temporary: a world open to LAN on another computer, as Minecraft says so and as it listens for it. */
public class Lan {
    @SuppressWarnings("deprecation")
    public static void main(String[] a) throws Exception {
        InetAddress group = InetAddress.getByName("224.0.2.60");
        if (a[0].equals("say")) {
            MulticastSocket s = new MulticastSocket();
            for (NetworkInterface one : java.util.Collections.list(NetworkInterface.getNetworkInterfaces()))
                if (one.isUp() && !one.isLoopback() && one.getInterfaceAddresses().stream().anyMatch(at -> at.getAddress() instanceof Inet4Address)) {
                    System.out.println("over " + one + " " + one.getInterfaceAddresses());
                    s.setNetworkInterface(one);
                }
            java.util.Set<String> said = new java.util.TreeSet<>();
            byte[] b = "[MOTD]A world elsewhere[/MOTD][AD]25599[/AD]".getBytes("UTF-8");
            byte[] d = "straight".getBytes("UTF-8");
            long till = System.nanoTime() + Long.parseLong(a[1]) * 1_000_000_000L;
            while (System.nanoTime() < till) {
                try { s.send(new DatagramPacket(b, b.length, group, 4445)); } catch (Exception e) { said.add("group " + e); }
                try { s.send(new DatagramPacket(d, d.length, InetAddress.getByName(a[2]), 4445)); } catch (Exception e) { said.add("straight " + e); }
                Thread.sleep(1500);
            }
            System.out.println("said, with " + said);
        } else if (a[0].equals("hear")) {
            MulticastSocket s = new MulticastSocket(4445);
            s.setSoTimeout(1000);
            // As the game does, and on the way to the other computer as well.
            s.joinGroup(group);
            for (NetworkInterface one : java.util.Collections.list(NetworkInterface.getNetworkInterfaces()))
                try { s.joinGroup(new InetSocketAddress(group, 4445), one); System.out.println("joined on " + one.getName()); } catch (Exception e) { }
            java.util.Set<String> heard = new java.util.TreeSet<>();
            long till = System.nanoTime() + Long.parseLong(a[1]) * 1_000_000_000L;
            while (System.nanoTime() < till) {
                DatagramPacket p = new DatagramPacket(new byte[1024], 1024);
                try { s.receive(p); } catch (SocketTimeoutException e) { continue; }
                heard.add(new String(p.getData(), 0, p.getLength(), "UTF-8") + " from " + p.getAddress().getHostAddress());
            }
            System.out.println("HEARD " + heard);
        } else if (a[0].equals("knock")) {
            try (Socket s = new Socket()) {
                s.connect(new InetSocketAddress(a[1], Integer.parseInt(a[2])), 6000);
                System.out.println("LET IN");
            } catch (Exception e) {
                System.out.println("KEPT OUT " + e);
            }
        }
    }
}
