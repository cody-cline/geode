import java.net.*;

/** Temporary: a world open to LAN on another computer, as Minecraft says so and as it listens for it. */
public class Lan {
    @SuppressWarnings("deprecation")
    public static void main(String[] a) throws Exception {
        InetAddress group = InetAddress.getByName("224.0.2.60");
        if (a[0].equals("say")) {
            DatagramSocket s = new DatagramSocket();
            byte[] b = "[MOTD]A world elsewhere[/MOTD][AD]25599[/AD]".getBytes("UTF-8");
            byte[] d = "straight".getBytes("UTF-8");
            long till = System.nanoTime() + Long.parseLong(a[1]) * 1_000_000_000L;
            while (System.nanoTime() < till) {
                s.send(new DatagramPacket(b, b.length, group, 4445));
                s.send(new DatagramPacket(d, d.length, InetAddress.getByName(a[2]), 4445));
                Thread.sleep(1500);
            }
            System.out.println("said");
        } else if (a[0].equals("hear")) {
            MulticastSocket s = new MulticastSocket(4445);
            s.setSoTimeout(1000);
            s.joinGroup(group);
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
