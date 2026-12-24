import java.net.*; import java.nio.*; import java.nio.channels.*;
public class Udp {
    static int bad;
    static final String PREFIX = System.getProperty("prefix", "");
    static void check(String what, boolean ok, Object seen) { if (!ok) bad++; System.out.println((ok ? "ok   " : "BAD  ") + what + ": " + seen); }
    static DatagramSocket echo(int port, String name) throws Exception {
        DatagramSocket s = new DatagramSocket(new InetSocketAddress(port));
        Thread t = new Thread(() -> { try { while (true) {
            DatagramPacket p = new DatagramPacket(new byte[2000], 2000); s.receive(p);
            byte[] b = (name + " " + new String(p.getData(), 0, p.getLength())).getBytes();
            s.send(new DatagramPacket(b, b.length, p.getSocketAddress()));
        } } catch (Exception e) { } }); t.setDaemon(true); t.start(); return s;
    }
    static String ask(DatagramSocket s, SocketAddress to, String what) throws Exception {
        byte[] b = what.getBytes(); s.setSoTimeout(3000);
        DatagramPacket p = to == null ? new DatagramPacket(b, b.length) : new DatagramPacket(b, b.length, to);
        s.send(p);
        DatagramPacket in = new DatagramPacket(new byte[2000], 2000); s.receive(in);
        return new String(in.getData(), 0, in.getLength()) + " from " + in.getAddress().getHostAddress() + ":" + in.getPort();
    }
    public static void main(String[] a) throws Exception {
        int out = Integer.parseInt(a[0]);
        InetSocketAddress server = new InetSocketAddress("127.0.0.1", out);
        String want = PREFIX + "outside hi from 127.0.0.1:" + out;
        DatagramSocket s = new DatagramSocket();
        String got = ask(s, server, "hi"); check("socket", got.equals(want), got);
        got = ask(s, server, "hi"); check("socket again", got.equals(want), got);
        got = ask(s, new InetSocketAddress("127.1.9.9", out), "hi"); check("by the way a connection went", got.equals(PREFIX + "outside hi from 127.1.9.9:" + out), got);
        DatagramSocket c = new DatagramSocket(); c.connect(server);
        got = ask(c, null, "hi"); check("connected socket", got.startsWith(PREFIX + "outside hi"), got);
        got = ask(c, server, "hi"); check("connected socket with an address", got.startsWith(PREFIX + "outside hi"), got);
        DatagramSocket mine = echo(0, "inside");
        got = ask(s, new InetSocketAddress("127.0.0.1", mine.getLocalPort()), "hi"); check("a voice server of this game", mine.getLocalPort() < 49152 || got.startsWith("inside hi"), got + " port " + mine.getLocalPort());
        DatagramChannel d = DatagramChannel.open(); ByteBuffer b = ByteBuffer.allocateDirect(2000);
        d.send(ByteBuffer.wrap("hi".getBytes()), server); SocketAddress from = d.receive(b); b.flip(); byte[] r = new byte[b.remaining()]; b.get(r);
        check("channel", new String(r).equals(PREFIX + "outside hi") && from.equals(server), new String(r) + " from " + from);
        DatagramChannel e = DatagramChannel.open(); e.connect(server); e.write(ByteBuffer.wrap("hi".getBytes())); b.clear(); from = e.receive(b); b.flip(); r = new byte[b.remaining()]; b.get(r);
        check("connected channel", new String(r).equals(PREFIX + "outside hi") && from.equals(server), new String(r) + " from " + from);
        e.configureBlocking(false); b.clear(); check("nothing there", e.receive(b) == null, "null");
        for (NetworkInterface n : java.util.Collections.list(NetworkInterface.getNetworkInterfaces())) for (InetAddress i : java.util.Collections.list(n.getInetAddresses()))
            if (i.isSiteLocalAddress()) { got = ask(new DatagramSocket(), new InetSocketAddress(i, out), "hi"); check("this computer by its address", got.startsWith(PREFIX + "outside hi"), got.replaceAll("from [0-9.]+", "from it")); }
        MulticastSocket m = new MulticastSocket(); m.send(new DatagramPacket(new byte[1], 1, InetAddress.getByName("224.0.2.60"), 4445)); check("multicast", true, "sent");
        long t = System.nanoTime(); for (int i = 0; i < 20000; i++) s.send(new DatagramPacket(new byte[1], 1, new InetSocketAddress("127.0.0.1", mine.getLocalPort()))); System.out.println("a send takes " + (System.nanoTime() - t) / 20000 + " ns");
        System.exit(bad);
    }
}
