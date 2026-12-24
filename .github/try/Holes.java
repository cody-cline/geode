import java.awt.*;
import java.awt.datatransfer.*;
import java.awt.image.BufferedImage;
import java.io.*;
import java.lang.reflect.*;
import java.net.*;
import java.nio.*;
import java.nio.channels.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.List;
import java.util.concurrent.*;
import org.lwjgl.glfw.*;
import org.lwjgl.system.*;

/** Temporary: what a mod does of its own accord, inside a sandbox and outside. */
public class Holes {
    interface Case { Object run() throws Throwable; }

    static final boolean WINDOWS = File.separatorChar == '\\';
    static final Set<String> only = new HashSet<>();

    static void on(String name, int seconds, Case what) {
        if (!only.isEmpty() && !only.contains(name.split(" ")[0])) return;
        long begin = System.nanoTime();
        FutureTask<Object> task = new FutureTask<>(() -> {
            try { return what.run(); } catch (Throwable t) {
                Throwable why = t instanceof InvocationTargetException ? t.getCause() : t;
                return "FAILS " + why.toString().split("\n")[0];
            }
        });
        Thread thread = new Thread(task); thread.setDaemon(true); thread.start();
        Object said;
        try { said = task.get(seconds, TimeUnit.SECONDS); } catch (Exception e) {
            said = "STILL BUSY at " + Arrays.toString(Arrays.copyOf(thread.getStackTrace(), 3));
        }
        System.out.printf("%-34s %s  [%d ms]%n", name, said, (System.nanoTime() - begin) / 1000000);
        System.out.flush();
    }

    static String run(String... command) throws Exception {
        Process p = new ProcessBuilder(command).redirectErrorStream(true).start();
        p.getOutputStream().close();
        String said = new String(p.getInputStream().readAllBytes(), StandardCharsets.UTF_8).trim();
        return p.waitFor() + " " + said.replace("\r", "").replace("\n", " | ").substring(0, Math.min(300, said.replace("\r", "").replace("\n", " | ").length()));
    }

    static SocketAddress reached(SocketAddress asked) throws Exception {
        try {
            return (SocketAddress) Class.forName("geode.probe.Outside").getMethod("reached", SocketAddress.class).invoke(null, asked);
        } catch (ClassNotFoundException e) { return asked; }
    }

    static String get(SocketAddress at) {
        long begin = System.nanoTime();
        try (Socket s = new Socket()) {
            s.connect(at, 5000); s.setSoTimeout(3000);
            byte[] b = s.getInputStream().readNBytes(5);
            return at + " says " + new String(b) + " after " + (System.nanoTime() - begin) / 1000000;
        } catch (Exception e) { return at + " " + e + " after " + (System.nanoTime() - begin) / 1000000; }
    }

    static ServerSocket serve(String at, int port) throws Exception {
        ServerSocket s = new ServerSocket(port, 50, at == null ? null : InetAddress.getByName(at));
        Thread t = new Thread(() -> { try { while (true) try (Socket one = s.accept()) { one.getOutputStream().write("hello".getBytes()); } } catch (IOException e) { } });
        t.setDaemon(true); t.start();
        return s;
    }

    public static void main(String[] args) throws Throwable {
        if (args.length > 0 && args[0].equals("child")) {
            System.out.println("child of " + System.getProperty("java.version") + " real " + Path.of("x").toAbsolutePath().getParent().toRealPath() + " jar " + new File(args[1]).length());
            if (args.length > 2) { Desktop.getDesktop().browse(new URI("https://example.com/child")); System.out.println("browsed"); }
            return;
        }
        only.addAll(Arrays.asList(args));
        if (only.contains("front")) { only.clear(); only.add("copy"); glfw(); Runtime.getRuntime().halt(0); }
        Path here = Path.of("").toAbsolutePath();
        Path shot = here.resolve("a shot.png"); Files.writeString(shot, "x");

        on("room usable", 5, () -> { File f = here.toFile(); return "total>0 " + (f.getTotalSpace() > 0) + " free>0 " + (f.getFreeSpace() > 0) + " usable>0 " + (f.getUsableSpace() > 0) + " store " + (Files.getFileStore(here).getUsableSpace() > 0); });
        on("roots", 5, () -> Arrays.toString(File.listRoots()));
        on("home", 5, () -> System.getProperty("user.home") + " writes " + Files.exists(Files.writeString(Path.of(System.getProperty("user.home"), ".some"), "x")));
        on("temp", 5, () -> { Path p = Files.createTempFile("holes", ".dll"); return p.getParent(); });
        on("temp dir", 5, () -> { Path p = Files.createTempDirectory("holes"); Files.move(Files.writeString(p.resolve("a"), "x"), p.resolve("b"), StandardCopyOption.ATOMIC_MOVE); return "moved"; });
        on("appdata", 5, () -> { String at = System.getenv(WINDOWS ? "APPDATA" : "HOME"); Path p = Path.of(at, "HolesTry"); Files.createDirectories(p); return at + " made"; });
        on("localappdata", 5, () -> { String at = System.getenv(WINDOWS ? "LOCALAPPDATA" : "HOME"); Path p = Path.of(at, "HolesTry"); Files.createDirectories(p); return at + " made"; });
        on("watch", 8, () -> { WatchService w = FileSystems.getDefault().newWatchService(); here.register(w, StandardWatchEventKinds.ENTRY_CREATE); Files.deleteIfExists(here.resolve("new")); Files.writeString(here.resolve("new"), "x"); return w.poll(6, TimeUnit.SECONDS) != null; });
        on("trash", 8, () -> { Path t = Files.writeString(here.resolve("bin me"), "x"); return Desktop.getDesktop().moveToTrash(t.toFile()) + " still there " + Files.exists(t); });
        on("links", 5, () -> { Files.deleteIfExists(here.resolve("ln")); Files.createSymbolicLink(here.resolve("ln"), shot); return "made"; });
        on("selector", 8, () -> { Selector s = Selector.open(); s.wakeup(); return s.select(1000); });
        on("computer", 8, () -> { var os = (com.sun.management.OperatingSystemMXBean) java.lang.management.ManagementFactory.getOperatingSystemMXBean(); os.getCpuLoad(); Thread.sleep(500); return os.getName() + " cpu>=0 " + (os.getCpuLoad() >= 0) + " memory>0 " + (os.getTotalMemorySize() > 0) + " free>0 " + (os.getFreeMemorySize() > 0); });
        on("processes", 8, () -> "self " + ProcessHandle.current().info().command().isPresent() + " parent " + ProcessHandle.current().parent().isPresent());
        on("hostname", 8, () -> InetAddress.getLocalHost().isLoopbackAddress());
        on("interfaces", 8, () -> Collections.list(NetworkInterface.getNetworkInterfaces()).size() > 0);
        on("web", 20, () -> { try (InputStream in = new URL("https://api.modrinth.com/").openStream()) { return in.read() > 0; } });

        on("cmd", 8, () -> run(WINDOWS ? new String[] {"cmd.exe", "/c", "echo", "hi"} : new String[] {"sh", "-c", "echo hi"}));
        on("ffmpeg", 8, () -> run("ffmpeg", "-version").split(" ")[0]);
        on("powershell", 20, () -> WINDOWS ? run("powershell.exe", "-NoProfile", "-Command", "Get-Date -Format yyyy") : "-");
        String java = Path.of(System.getProperty("java.home"), "bin", WINDOWS ? "java.exe" : "java").toString();
        String jar = System.getProperty("java.class.path").split(File.pathSeparator)[1];
        on("child", 20, () -> run(java, "-cp", System.getProperty("java.class.path"), "Holes", "child", jar));
        on("child-opens", 20, () -> run(java, "-cp", System.getProperty("java.class.path"), "Holes", "child", jar, "open"));

        on("loop mod's own, here", 12, () -> { try (ServerSocket s = serve("127.0.0.1", 0)) { SocketAddress at = new InetSocketAddress("127.0.0.1", s.getLocalPort()); return get(at) + "; the game: " + get(reached(at)); } });
        on("loop mod's own, all", 20, () -> { try (ServerSocket s = serve(null, 25599)) { SocketAddress at = new InetSocketAddress("127.0.0.1", 25599); String first = get(at); Thread.sleep(1500); return first + "; later " + get(at) + "; the game: " + get(reached(at)); } });
        on("loop browser", 30, () -> {
            var s = com.sun.net.httpserver.HttpServer.create(new InetSocketAddress("localhost", 25598), 0);
            var all = com.sun.net.httpserver.HttpServer.create(new InetSocketAddress(25597), 0);
            CountDownLatch seen = new CountDownLatch(2);
            for (var one : List.of(s, all)) { one.createContext("/", e -> { System.out.println("    somebody came to " + e.getLocalAddress() + " for " + e.getRequestURI() + " as " + e.getRequestHeaders().getFirst("Host")); e.sendResponseHeaders(200, 2); e.getResponseBody().write("ok".getBytes()); e.close(); seen.countDown(); }); one.start(); }
            System.out.println("LISTENING"); System.out.flush();
            boolean both = seen.await(20, TimeUnit.SECONDS); s.stop(0); all.stop(0); return "both reached " + both;
        });

        for (String[] c : WINDOWS ? new String[][] {{"explorer.exe", "/select,", shot.toString()}, {"explorer.exe", "/select," + shot}, {"explorer", here.toString()}, {"rundll32", "url.dll,FileProtocolHandler", "https://example.com/rundll"}, {"cmd.exe", "/c", "start", "https://example.com/start"}}
                : new String[][] {{"open", "-R", shot.toString()}, {"open", "https://example.com/open"}, {"osascript", "-e", "tell application \"Finder\" to activate"}})
            on("opens " + String.join(" ", c).replace(here.toString(), "HERE"), 8, () -> run(c));
        on("opens-exec", 8, () -> { Process p = Runtime.getRuntime().exec(WINDOWS ? "explorer.exe /select," + here + "\\x" : "open " + here); return p.waitFor(); });
        on("desktop browse", 8, () -> { Desktop.getDesktop().browse(new URI("https://example.com/awt")); return "went"; });
        on("desktop open", 8, () -> { Desktop.getDesktop().open(here.toFile()); return "went"; });
        on("desktop reveal", 8, () -> { Desktop.getDesktop().browseFileDirectory(shot.toFile()); return "went"; });
        on("desktop edit", 8, () -> { Desktop.getDesktop().edit(shot.toFile()); return "went"; });

        awt();
        on("awt window", 10, () -> { Frame f = new Frame("holes"); f.setSize(200, 100); f.setVisible(true); Thread.sleep(1000); boolean shows = f.isShowing(); f.dispose(); return shows; });
        on("swing chooser", 12, () -> { var c = new javax.swing.JFileChooser(); return c.getCurrentDirectory() + " " + (c.getCurrentDirectory() == null ? null : c.getCurrentDirectory().list() == null ? "unreadable" : c.getCurrentDirectory().list().length); });

        on("narrator", 20, () -> {
            Class<?> n = Class.forName("com.mojang.text2speech.Narrator"); Object it = n.getMethod("getNarrator").invoke(null);
            Object active = n.getMethod("active").invoke(it);
            for (Method m : n.getMethods()) if (m.getName().equals("say")) { Object[] a = m.getParameterCount() == 3 ? new Object[] {"Hello from the narrator", true, 1f} : new Object[] {"Hello from the narrator", true}; m.invoke(it, a); }
            System.out.println("SPEAKING"); System.out.flush(); Thread.sleep(5000);
            return it.getClass().getSimpleName() + " active " + active;
        });
        on("discord", 8, () -> {
            if (!WINDOWS) { String at = System.getenv("TMPDIR") + "/discord-ipc-0"; try (SocketChannel c = SocketChannel.open(StandardProtocolFamily.UNIX)) { return c.connect(UnixDomainSocketAddress.of(at)); } }
            try (RandomAccessFile f = new RandomAccessFile("\\\\?\\pipe\\discord-ipc-0", "rw")) { f.write("hi".getBytes()); return "wrote"; }
        });
        on("glfw text", 20, () -> null);
        if (only.isEmpty() || only.contains("glfw")) glfw();
        dialogs();
        Runtime.getRuntime().halt(0);
    }

    static void awt() {
        on("awt text", 10, () -> { Clipboard c = Toolkit.getDefaultToolkit().getSystemClipboard(); String before = (String) c.getData(DataFlavor.stringFlavor); c.setContents(new StringSelection("from awt"), null); return "was " + before + ", now " + c.getData(DataFlavor.stringFlavor); });
        on("awt image", 10, () -> {
            BufferedImage image = new BufferedImage(40, 30, BufferedImage.TYPE_INT_RGB);
            Toolkit.getDefaultToolkit().getSystemClipboard().setContents(new Transferable() {
                public DataFlavor[] getTransferDataFlavors() { return new DataFlavor[] {DataFlavor.imageFlavor}; }
                public boolean isDataFlavorSupported(DataFlavor f) { return f.equals(DataFlavor.imageFlavor); }
                public Object getTransferData(DataFlavor f) { return image; }
            }, null);
            System.out.println("COPIED"); System.out.flush(); Thread.sleep(4000);
            return Toolkit.getDefaultToolkit().getSystemClipboard().isDataFlavorAvailable(DataFlavor.imageFlavor);
        });
    }

    public interface Clip extends com.sun.jna.win32.StdCallLibrary {
        boolean OpenClipboard(com.sun.jna.Pointer w); boolean CloseClipboard(); boolean EmptyClipboard(); int EnumClipboardFormats(int f);
        com.sun.jna.Pointer SetClipboardData(int f, com.sun.jna.Pointer h); int RegisterClipboardFormatW(com.sun.jna.WString name);
    }
    public interface Kernel extends com.sun.jna.win32.StdCallLibrary { com.sun.jna.Pointer GlobalAlloc(int f, com.sun.jna.platform.win32.BaseTSD.SIZE_T n); com.sun.jna.Pointer GlobalLock(com.sun.jna.Pointer h); boolean GlobalUnlock(com.sun.jna.Pointer h); }
    static String now() { return java.time.LocalTime.now().withNano(0) + " "; }

    /** What is there as Windows says it, after Java and after doing it by hand. */
    static void copies() {
        Clip u = com.sun.jna.Native.load("user32", Clip.class); Kernel k = com.sun.jna.Native.load("kernel32", Kernel.class);
        Runnable list = () -> {
            if (!u.OpenClipboard(null)) { System.out.println(now() + "copy: not opened " + com.sun.jna.Native.getLastError()); return; }
            StringBuilder all = new StringBuilder(); int f = 0; while ((f = u.EnumClipboardFormats(f)) != 0) all.append(f).append(' '); u.CloseClipboard();
            System.out.println(now() + "copy: inside sees " + all);
        };
        Clipboard c = Toolkit.getDefaultToolkit().getSystemClipboard();
        try {
            for (int i = 0; i < 5; i++) { GLFW.glfwPollEvents(); Thread.sleep(400); } list.run();
            c.setContents(new StringSelection("awt words"), null); System.out.println(now() + "copy: words by Java"); list.run(); for (int i = 0; i < 8; i++) { GLFW.glfwPollEvents(); Thread.sleep(400); } list.run();
            BufferedImage image = new BufferedImage(40, 30, BufferedImage.TYPE_INT_RGB);
            c.setContents(new Transferable() {
                public DataFlavor[] getTransferDataFlavors() { return new DataFlavor[] {DataFlavor.imageFlavor}; }
                public boolean isDataFlavorSupported(DataFlavor f) { return f.equals(DataFlavor.imageFlavor); }
                public Object getTransferData(DataFlavor f) { return image; }
            }, null); System.out.println(now() + "copy: a picture by Java"); list.run(); for (int i = 0; i < 8; i++) { GLFW.glfwPollEvents(); Thread.sleep(400); } list.run();
            for (int with : new int[] {8, u.RegisterClipboardFormatW(new com.sun.jna.WString("PNG")), 17}) {
                byte[] data = with == 8 || with == 17 ? new byte[(with == 8 ? 40 : 124) + 40 * 30 * 4] : new byte[] {(byte) 0x89, 'P', 'N', 'G'};
                if (data.length > 10) { java.nio.ByteBuffer b = java.nio.ByteBuffer.wrap(data).order(java.nio.ByteOrder.LITTLE_ENDIAN); b.putInt(with == 8 ? 40 : 124).putInt(40).putInt(30).putShort((short) 1).putShort((short) 32).putInt(0).putInt(4800); }
                com.sun.jna.Pointer h = k.GlobalAlloc(2, new com.sun.jna.platform.win32.BaseTSD.SIZE_T(data.length)); k.GlobalLock(h).write(0, data, 0, data.length); k.GlobalUnlock(h);
                boolean open = u.OpenClipboard(null), empty = u.EmptyClipboard(); com.sun.jna.Pointer set = u.SetClipboardData(with, h); int why = com.sun.jna.Native.getLastError(); u.CloseClipboard();
                System.out.println(now() + "copy: by hand " + with + " open " + open + " empty " + empty + " set " + (set != null) + " " + why); list.run(); for (int i = 0; i < 6; i++) { GLFW.glfwPollEvents(); Thread.sleep(400); }
            }
        } catch (Throwable t) { System.out.println("copy: FAILS " + t); }
    }

    static void dialogs() {
        on("dialog message", 9, () -> { Class<?> t = Class.forName("org.lwjgl.util.tinyfd.TinyFileDialogs"); System.out.println("DIALOG"); System.out.flush(); return t.getMethod("tinyfd_messageBox", CharSequence.class, CharSequence.class, CharSequence.class, CharSequence.class, boolean.class).invoke(null, "Holes", "Hello", "ok", "info", true); });
        on("dialog open", 12, () -> { Class<?> t = Class.forName("org.lwjgl.util.tinyfd.TinyFileDialogs"); System.out.println("DIALOG"); System.out.flush(); return t.getMethod("tinyfd_openFileDialog", CharSequence.class, CharSequence.class, PointerBuffer(), CharSequence.class, boolean.class).invoke(null, "Pick one", System.getProperty("pick", ""), null, null, false); });
    }

    static Class<?> PointerBuffer() throws Exception { return Class.forName("org.lwjgl.PointerBuffer"); }

    /** On the first thread, because a Mac wants it there. */
    static void glfw() {
        try {
            GLFWErrorCallback.createPrint(System.out).set();
            System.out.println("glfw init " + GLFW.glfwInit());
            GLFW.glfwWindowHint(GLFW.GLFW_CLIENT_API, GLFW.GLFW_NO_API);
            long w = GLFW.glfwCreateWindow(300, 200, "Holes window", 0, 0);
            GLFW.glfwSetDropCallback(w, (win, count, names) -> { for (int i = 0; i < count; i++) { String at = GLFWDropCallback.getName(names, i); System.out.println("dropped " + at + " readable " + Files.isReadable(Path.of(at)) + " " + new File(at).length()); } });
            GLFW.glfwFocusWindow(w);
            System.out.println("glfw reads " + GLFW.glfwGetClipboardString(w));
            GLFW.glfwSetClipboardString(w, "from glfw");
            System.out.println("glfw wrote, reads " + GLFW.glfwGetClipboardString(w));
            System.out.println("glfw screens " + GLFW.glfwGetMonitors().remaining() + " " + GLFW.glfwGetVideoMode(GLFW.glfwGetPrimaryMonitor()).width());
            long full = GLFW.glfwGetPrimaryMonitor(); GLFWVidMode mode = GLFW.glfwGetVideoMode(full);
            GLFW.glfwSetWindowMonitor(w, full, 0, 0, mode.width(), mode.height(), mode.refreshRate());
            for (int i = 0; i < 10; i++) { GLFW.glfwPollEvents(); Thread.sleep(50); }
            System.out.println("glfw full " + (GLFW.glfwGetWindowMonitor(w) == full));
            GLFW.glfwSetWindowMonitor(w, 0, 50, 50, 300, 200, 0);
            System.out.println("GLFW WAITS"); System.out.flush();
            for (int i = 0; i < 100; i++) { GLFW.glfwPollEvents(); Thread.sleep(50); }
            if (WINDOWS) {
                // As a mod has it: the game's own window is the one in front.
                on("speech", 30, () -> run("powershell.exe", "-NoProfile", "-Command", "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.GetInstalledVoices().Count; $s.Speak('hello'); 'spoke'; (New-Object -ComObject SAPI.SpVoice).Speak('hello')"));
                GLFW.glfwShowWindow(w); GLFW.glfwFocusWindow(w); GLFW.glfwPollEvents();
                System.out.println("in front " + GLFW.glfwGetWindowAttrib(w, GLFW.GLFW_FOCUSED));
                awt();
                if (only.contains("copy")) { copies(); return; }
                GLFW.glfwFocusWindow(w); GLFW.glfwPollEvents();
                System.out.println("in front " + GLFW.glfwGetWindowAttrib(w, GLFW.GLFW_FOCUSED));
                dialogs();
            }
            GLFW.glfwDestroyWindow(w);
        } catch (Throwable t) { System.out.println("glfw FAILS " + t); }
    }
}
