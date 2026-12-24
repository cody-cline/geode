import java.io.*;
import java.net.*;
import java.nio.ByteBuffer;
import java.nio.channels.*;

/** Temporary: a server that talks to itself, in a sandbox and out of it. */
public class Own {
    static final String[] AT = {"127.0.0.1", "localhost", "::1", "127.0.0.2"};

    public static void main(String[] args) throws Exception {
        if (args.length > 0) { ask("a second Java", args[0]); return; }
        InetAddress here = InetAddress.getByName("127.0.0.1");
        int any = 41001, own = 41002;
        serve(new ServerSocket(any)); serve(new ServerSocket(own, 50, here));
        ServerSocketChannel c = ServerSocketChannel.open().bind(new InetSocketAddress(any + 2)), d = ServerSocketChannel.open().bind(new InetSocketAddress(here, own + 2));
        serve(c.socket()); serve(d.socket());
        ServerSocket picked = new ServerSocket(0, 50, here); serve(picked);
        ServerSocket pickedAny = new ServerSocket(0); serve(pickedAny);
        Thread.sleep(Long.getLong("wait", 8000));
        System.out.println("Java " + System.getProperty("java.version"));
        String all = "any:41001,here:41002,any-channel:41003,here-channel:41004,picked:" + picked.getLocalPort() + ",picked-any:" + pickedAny.getLocalPort();
        ask("itself", all);
        Selector.open().close();
        System.out.println("a selector opens");
        run(System.getProperty("java.home") + "/bin/java", "-cp", System.getProperty("java.class.path"), "Own", all);
        for (String one : all.split(",")) for (String at : new String[] {"127.0.0.1", "127.0.0.2"})
            run(System.getProperty("curl", "curl"), "-s", "-S", "-m", "6", "-w", " " + one.split(":")[0] + " at " + at + " by curl", "http://" + at + ":" + one.split(":")[1] + "/");
        System.exit(0);
    }

    static void run(String... line) throws Exception {
        try {
            Process p = new ProcessBuilder(line).redirectErrorStream(true).start();
            BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream()));
            for (String s; (s = r.readLine()) != null; ) System.out.println(s);
        } catch (IOException e) { System.out.println("no " + line[0] + ": " + e); }
    }

    static void ask(String who, String all) {
        for (String one : all.split(",")) {
            int port = Integer.parseInt(one.split(":")[1]);
            StringBuilder s = new StringBuilder(who + " to " + one.split(":")[0]);
            for (String at : AT) s.append(" | ").append(at).append(' ').append(socket(at, port)).append(' ').append(channel(at, port));
            System.out.println(s);
        }
    }

    static String socket(String at, int port) {
        long begin = System.nanoTime();
        try (Socket s = new Socket()) {
            s.setSoTimeout(4000); s.connect(new InetSocketAddress(at, port), 4000);
            s.getOutputStream().write("GET / HTTP/1.0\r\n\r\n".getBytes());
            return said(s.getInputStream().read() == 'H' ? "yes" : "nothing", begin);
        } catch (Exception e) { return said("NO", begin); }
    }

    static String channel(String at, int port) {
        long begin = System.nanoTime();
        try (SocketChannel s = SocketChannel.open()) {
            // As Netty does.
            s.configureBlocking(false); s.connect(new InetSocketAddress(at, port));
            while (!s.finishConnect()) { if (System.nanoTime() - begin > 4_000_000_000L) return said("NO", begin); Thread.sleep(5); }
            s.configureBlocking(true); s.write(ByteBuffer.wrap("GET / HTTP/1.0\r\n\r\n".getBytes()));
            ByteBuffer b = ByteBuffer.allocate(1);
            return said(s.read(b) == 1 ? "yes" : "nothing", begin);
        } catch (Exception e) { return said("NO", begin); }
    }

    static String said(String what, long begin) { long ms = (System.nanoTime() - begin) / 1000000; return ms > 300 ? what + "(" + ms + "ms)" : what; }

    static void serve(final ServerSocket on) {
        Thread t = new Thread() { public void run() {
            while (true) try (Socket s = on.accept()) {
                s.setSoTimeout(2000); s.getInputStream().read(new byte[1024]);
                s.getOutputStream().write("HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nok".getBytes());
            } catch (IOException e) { }
        } };
        t.setDaemon(true); t.start();
    }
}
