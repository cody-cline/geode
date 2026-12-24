import com.sun.net.httpserver.HttpServer;
import java.io.*;
import java.net.*;
import java.nio.ByteBuffer;
import java.nio.channels.*;
import java.nio.file.*;
import org.bukkit.plugin.java.JavaPlugin;

/** Temporary: a plugin that talks to its own server, to a small service of its own, and starts programs that do. */
public class Talks extends JavaPlugin {
    @Override public void onEnable() {
        new Thread(() -> {
            try {
                for (Object[] one : new Object[][] {{"127.0.0.1", 41010}, {"0.0.0.0", 41011}}) {
                    HttpServer http = HttpServer.create(new InetSocketAddress((String) one[0], (Integer) one[1]), 0);
                    http.createContext("/", it -> { it.sendResponseHeaders(200, 2); it.getResponseBody().write("ok".getBytes()); it.close(); });
                    http.start();
                }
                Thread.sleep(25000);
                String port = Files.readAllLines(Paths.get("server.properties")).stream().filter(it -> it.startsWith("server-port=")).findFirst().get().substring(12);
                for (String at : new String[] {"127.0.0.1", "localhost", "127.0.0.2"}) {
                    System.out.println("TALKS plugin, the server at " + at + ": " + server(at, Integer.parseInt(port), false) + " " + server(at, Integer.parseInt(port), true));
                    for (int p : new int[] {41010, 41011}) System.out.println("TALKS plugin, its service " + p + " at " + at + ": " + web(at, p));
                }
                Path cls = Files.createDirectories(Paths.get("talks"));
                try (InputStream in = Talks.class.getResourceAsStream("/Child.class")) { Files.copy(in, cls.resolve("Child.class"), StandardCopyOption.REPLACE_EXISTING); }
                String home = System.getProperty("java.home");
                run(home + "/bin/java", "-cp", cls.toString(), "Child", port);
                for (String at : new String[] {"127.0.0.1", "127.0.0.2"}) for (String p : new String[] {"41010", "41011"})
                    run(System.getenv("SystemRoot") + "\\System32\\curl.exe", "-s", "-S", "-m", "6", "http://" + at + ":" + p + "/");
            } catch (Throwable t) { System.out.println("TALKS " + t); }
            System.out.println("TALKS over");
        }).start();
    }

    static void run(String... line) throws Exception {
        Process p = new ProcessBuilder(line).redirectErrorStream(true).start();
        BufferedReader r = new BufferedReader(new InputStreamReader(p.getInputStream()));
        for (String s; (s = r.readLine()) != null; ) System.out.println("TALKS " + new File(line[0]).getName() + " " + line[line.length - 1] + ": " + s);
    }

    /** What the server list of a very old game asks. */
    static String server(String at, int port, boolean channel) {
        try {
            byte[] ask = {(byte) 0xFE, 1};
            if (channel) try (SocketChannel s = SocketChannel.open(new InetSocketAddress(at, port))) {
                s.write(ByteBuffer.wrap(ask)); ByteBuffer b = ByteBuffer.allocate(1); s.read(b); return (b.get(0) & 255) == 255 ? "answers" : "says " + b.get(0);
            }
            try (Socket s = new Socket()) { s.connect(new InetSocketAddress(at, port), 5000); s.setSoTimeout(5000); s.getOutputStream().write(ask); int n = s.getInputStream().read(); return n == 255 ? "answers" : "says " + n; }
        } catch (Exception e) { return "NO (" + e.getMessage() + ")"; }
    }

    static String web(String at, int port) {
        try { return "" + ((HttpURLConnection) new URL("http://" + at + ":" + port + "/").openConnection()).getResponseCode(); } catch (Exception e) { return "NO (" + e.getMessage() + ")"; }
    }
}
