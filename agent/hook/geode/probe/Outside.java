package geode.probe;

import java.awt.Graphics;
import java.awt.Image;
import java.awt.datatransfer.DataFlavor;
import java.awt.datatransfer.Transferable;
import java.awt.image.BufferedImage;
import java.awt.image.DataBufferByte;
import java.io.BufferedOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;
import java.lang.management.ManagementFactory;
import java.lang.reflect.Method;
import java.net.DatagramPacket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.NetworkInterface;
import java.net.Socket;
import java.net.SocketAddress;
import java.net.URLEncoder;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

import javax.sound.sampled.LineUnavailableException;

/**
 * What a game in Geode's sandbox on Windows or a Mac asks of what is outside.
 *
 * Nothing in there can start a browser or a file manager, so what a game wants
 * opened is written to the file that <code>GEODE_OPEN</code> names, and Geode
 * decides whether to. And on Windows nothing in there can talk to a server on
 * the same computer, except through the port in <code>GEODE_LOCALHOST</code>:
 * see <code>way_out</code> in <code>sandbox/windows.rs</code>.
 *
 * On the bootstrap class loader, like {@link Hook}, for the same reason. None
 * of this may throw: what calls it is Java itself.
 */
public final class Outside {
    private Outside() {}

    /** What to start in place of this command: see {@link #opened}, {@link #java}. */
    public static List<String> started(List<String> command) {
        try {
            if (command.get(0).matches("(?i)(.*[/\\\\])?javaw?(\\.exe)?")) {
                return java(command);
            }
            String what = opened(command);
            if (what == null || !open(what)) {
                return command;
            }
            // Something has to be, and this is over at once.
            return File.separatorChar == '\\'
                    ? Arrays.asList("cmd.exe", "/c", "exit")
                    : Arrays.asList("/usr/bin/true");
        } catch (Throwable t) {
            return command;
        }
    }

    /**
     * Another Java, which a mod starts to say why the game crashed or to load
     * itself. It is in the same sandbox and has to be told the same about it.
     */
    private static List<String> java(List<String> command) {
        List<String> told = new ArrayList<String>(command);
        for (String arg : ManagementFactory.getRuntimeMXBean().getInputArguments()) {
            if ((arg.startsWith("-javaagent:") && arg.contains("geode-probe.jar=")
                    || arg.startsWith("-Duser.home=")) && !command.contains(arg)) {
                told.add(1, arg);
            }
        }
        return told;
    }

    /** What this command would open, or null when that is not what it is for. */
    private static String opened(List<String> command) {
        int last = command.size() - 1;
        String program = command.get(0);
        if (last == 2 && "rundll32".equals(program)
                && "url.dll,FileProtocolHandler".equals(command.get(1))) {
            return command.get(last);
        }
        // With something before it, it shows a file in its folder.
        if (last > 0 && ("open".equals(program) || "/usr/bin/open".equals(program))) {
            return command.get(last);
        }
        // How 1.12.2 and older open one of the game's folders on Windows, and
        // how mods show a file there. It is written in more than one way, and
        // asking for nothing gets the folder they are all in.
        if (last > 2 && "cmd.exe".equals(program) && "start".equals(command.get(2))
                || last > 0 && program.matches("(?i)explorer(\\.exe)?")) {
            return command.get(last).startsWith("http") ? command.get(last) : "";
        }
        return null;
    }

    /** Ask Geode to open a page, or a file by its <code>file:</code> address. */
    public static boolean open(CharSequence what) {
        try {
            FileOutputStream asks = new FileOutputStream(System.getenv("GEODE_OPEN"));
            try {
                asks.write((what + "\n").getBytes("UTF-8"));
            } finally {
                asks.close();
            }
            return true;
        } catch (Throwable t) {
            return false;
        }
    }

    /** The same for what <code>java.awt.Desktop</code> is given. */
    public static void open(Object what) {
        open((CharSequence) String.valueOf(what instanceof File ? ((File) what).toURI() : what));
    }

    /**
     * A picture was copied, and Windows has let nothing in here leave one: see
     * <code>launch/picture.rs</code>, which says how it wants it.
     */
    public static void copied(Transferable what) {
        try {
            if (!what.isDataFlavorSupported(DataFlavor.imageFlavor)) {
                return;
            }
            Image image = (Image) what.getTransferData(DataFlavor.imageFlavor);
            int wide = image.getWidth(null);
            int high = image.getHeight(null);
            BufferedImage plain = new BufferedImage(wide, high, BufferedImage.TYPE_3BYTE_BGR);
            Graphics on = plain.getGraphics();
            on.drawImage(image, 0, 0, null);
            on.dispose();
            byte[] dots = ((DataBufferByte) plain.getRaster().getDataBuffer()).getData();
            OutputStream asks = new BufferedOutputStream(
                    new FileOutputStream(System.getenv("GEODE_OPEN")));
            try {
                asks.write(("image " + wide + "x" + high + "\n").getBytes("UTF-8"));
                for (int row = high - 1; row >= 0; row--) {
                    asks.write(dots, row * wide * 3, wide * 3);
                    asks.write(new byte[wide % 4]);
                }
            } finally {
                asks.close();
            }
        } catch (Throwable t) {
            // Then it was not copied, as it was before.
        }
    }

    /** What files were asked for under the last time. */
    private static long asks = System.currentTimeMillis();

    /**
     * What a mod gets instead of a window to pick files in, which it asked
     * <code>library</code> for: tinyfd, or SDL since Minecraft 26.3. Geode shows
     * one and says what was picked, by the names that this game has it by: see
     * <code>launch/files.rs</code>. A folder is never picked, because all that is
     * in it would have to be handed over.
     */
    public static String picked(Class<?> library, String how, Object[] told) {
        try {
            if (how.startsWith("SDL")) {
                shown(library.getClassLoader(), how, told);
                return null;
            }
            if (how.contains("Folder")) {
                return null;
            }
            StringBuilder line = ask(told[0], told[1], how.contains("save"), told[told.length - 1]);
            add(line, "label", told[3]);
            for (int i = 0; told[2] != null && i < (Integer) call(told[2], "remaining"); i++) {
                add(line, "kind", call(told[2], "getStringUTF8", i));
            }
            return answer(line.toString());
        } catch (Throwable t) {
            return null;
        }
    }

    /** What a callback was given last, which is to be there while it looks. */
    private static final ThreadLocal<Object> GIVEN = new ThreadLocal<Object>();

    /** Where each of these names is, and a zero after the last. */
    private static long list(ClassLoader lwjgl, String[] all) throws Exception {
        Method address = Class.forName("org.lwjgl.system.MemoryUtil", true, lwjgl)
                .getMethod("memAddress", ByteBuffer.class);
        ByteBuffer list = ByteBuffer.allocateDirect(8 * all.length + 8);
        ByteBuffer[] names = new ByteBuffer[all.length];
        list.order(ByteOrder.nativeOrder());
        for (int i = 0; i < all.length; i++) {
            byte[] name = (all[i] + "\0").getBytes("UTF-8");
            names[i] = ByteBuffer.allocateDirect(name.length);
            names[i].put(name).flip();
            list.putLong(8 * i, (Long) address.invoke(null, names[i]));
        }
        GIVEN.set(new Object[] {list, names});
        return (Long) address.invoke(null, list);
    }

    /** SDL goes on at once, and calls back with the answer from wherever it is. */
    private static void shown(final ClassLoader lwjgl, String how, final Object[] told)
            throws Exception {
        final int named = how.endsWith("Properties") ? 1 : 0;
        // To open, to save, or a folder.
        int what = named == 1 ? (Integer) told[0] : how.contains("Save") ? 1 : how.contains("Folder") ? 2 : 0;
        final StringBuilder line;
        Object filters = null;
        if (named == 1) {
            Class<?> all = Class.forName("org.lwjgl.sdl.SDLProperties", true, lwjgl);
            line = ask(property(all, "String", told[3], "title", CharSequence.class, null),
                    property(all, "String", told[3], "location", CharSequence.class, null),
                    what == 1, property(all, "Boolean", told[3], "many", boolean.class, false));
            Object at = property(all, "Pointer", told[3], "filters", long.class, 0L);
            Object many = property(all, "Number", told[3], "nfilters", long.class, 0L);
            if (!at.equals(0L)) {
                filters = Class.forName("org.lwjgl.sdl.SDL_DialogFileFilter", true, lwjgl)
                        .getMethod("create", long.class, int.class)
                        .invoke(null, at, ((Long) many).intValue());
            }
        } else {
            line = what == 2 ? null : ask(null, told[4], what == 1, told[told.length - 1]);
            filters = told[3];
        }
        for (int i = 0; what != 2 && filters != null && i < (Integer) call(filters, "remaining"); i++) {
            Object filter = call(filters, "get", i);
            add(line, "label", i == 0 ? call(filter, "nameString") : null);
            for (String kind : ((String) call(filter, "patternString")).split(";")) {
                add(line, "kind", "*." + kind);
            }
        }
        final String asked = what == 2 ? null : line.toString();
        Thread waits = new Thread("Geode's file window") {
            @Override
            public void run() {
                try {
                    String files = asked == null ? null : answer(asked);
                    String[] all = files == null ? new String[0] : files.split("\\|");
                    Class.forName("org.lwjgl.sdl.SDL_DialogFileCallbackI", true, lwjgl)
                            .getMethod("invoke", long.class, long.class, int.class)
                            .invoke(told[named], told[named + 1], list(lwjgl, all), -1);
                } catch (Throwable t) {
                    // Then it is as if somebody had closed the window.
                }
            }
        };
        waits.setDaemon(true);
        waits.start();
    }

    /** What hears of files that were dropped on the game. */
    private interface Drop {
        void of(String[] files) throws Exception;
    }

    /**
     * Whether any of these is not for the game to read. Geode then asks whether
     * it may have a copy: see <code>launch/files.rs</code>. The game goes on
     * meanwhile, and <code>drop</code> hears of them once somebody has answered.
     */
    private static boolean outside(List<String> files, final Drop drop) throws Exception {
        final List<String> own = new ArrayList<String>();
        final StringBuilder line = next("drop");
        for (String file : files) {
            if (new File(file).canRead()) {
                own.add(file);
            } else {
                add(line, "file", file);
            }
        }
        if (own.size() == files.size()) {
            return false;
        }
        Thread waits = new Thread("Geode's dropped files") {
            @Override
            public void run() {
                try {
                    String copies = answer(line.toString());
                    if (copies != null) {
                        own.addAll(Arrays.asList(copies.split("\\|")));
                    }
                    if (!own.isEmpty()) {
                        drop.of(own.toArray(new String[0]));
                    }
                } catch (Throwable t) {
                    // Then it is as if nothing had been dropped.
                }
            }
        };
        waits.setDaemon(true);
        waits.start();
        return true;
    }

    /** Files that were dropped on the game, which GLFW would tell <code>callback</code> of. */
    public static void dropped(final Object callback, final long window, int count, long names)
            throws Exception {
        final ClassLoader lwjgl = callback.getClass().getClassLoader();
        final Method tell = Class.forName("org.lwjgl.glfw.GLFWDropCallbackI", true, lwjgl)
                .getMethod("invoke", long.class, int.class, long.class);
        Method name = Class.forName("org.lwjgl.glfw.GLFWDropCallback", true, lwjgl)
                .getMethod("getName", long.class, int.class);
        List<String> files = new ArrayList<String>();
        for (int i = 0; i < count; i++) {
            files.add((String) name.invoke(null, names, i));
        }
        boolean waits = outside(files, new Drop() {
            public void of(String[] files) throws Exception {
                tell.invoke(callback, window, files.length, list(lwjgl, files));
            }
        });
        if (!waits) {
            tell.invoke(callback, window, count, names);
        }
    }

    /** SDL's events for a file that was dropped, for the last of them, and one that a game leaves alone. */
    private static final int FILE = 0x1000;
    private static final int LAST = 0x1003;
    private static final int OVER_IT = 0x1004;
    /** And for a window that has come up. */
    private static final int SHOWN = 0x202;

    /** The files dropped so far that are not for the game to read. */
    private static final List<String> DROPPED = new ArrayList<String>();
    private static Method type;

    /** The same from SDL, which has an event for each file: what the game polled, if <code>any</code>. */
    public static boolean polled(boolean any, final Object event) {
        try {
            if (!any || event == null) {
                return any;
            }
            if (type == null) {
                type = event.getClass().getMethod("type");
            }
            int what = (Integer) type.invoke(event);
            if (what == SHOWN) {
                takesFiles(event);
            }
            if (what != FILE && what != LAST) {
                return true;
            }
            Object drop = call(event, "drop");
            String file = what == FILE ? (String) call(drop, "dataString") : null;
            if (file != null && !new File(file).canRead()) {
                DROPPED.add(file);
                call(event, "type", OVER_IT);
            } else if (what == LAST && !DROPPED.isEmpty()) {
                List<String> files = new ArrayList<String>(DROPPED);
                DROPPED.clear();
                final int window = (Integer) call(drop, "windowID");
                outside(files, new Drop() {
                    public void of(String[] files) throws Exception {
                        for (String file : files) {
                            push(event.getClass(), FILE, window, file);
                        }
                        push(event.getClass(), LAST, window, null);
                    }
                });
            }
        } catch (Throwable t) {
            // Then the game hears of it as it did before.
        }
        return any;
    }

    private static void push(Class<?> events, int what, int window, String file) throws Exception {
        ClassLoader lwjgl = events.getClassLoader();
        Object event = events.getMethod("create").invoke(null);
        call(event, "type", what);
        Object drop = call(event, "drop");
        call(drop, "windowID", window);
        if (file != null) {
            // Never freed, because nobody can say when the game has read it.
            Object name = Class.forName("org.lwjgl.system.MemoryUtil", true, lwjgl)
                    .getMethod("memUTF8", CharSequence.class).invoke(null, file);
            drop.getClass().getMethod("data", ByteBuffer.class).invoke(drop, name);
        }
        Class.forName("org.lwjgl.sdl.SDLEvents", true, lwjgl).getMethod("SDL_PushEvent", events)
                .invoke(null, event);
    }

    /**
     * SDL has Windows hand it files in a way that does not lead into a container,
     * and as long as it does Windows tries no other. GLFW has only ever known the
     * older one, which does, and SDL hears of it as well.
     */
    private static void takesFiles(Object event) throws Exception {
        ClassLoader lwjgl = event.getClass().getClassLoader();
        Class<?> video = Class.forName("org.lwjgl.sdl.SDLVideo", true, lwjgl);
        Object window = video.getMethod("SDL_GetWindowFromID", int.class)
                .invoke(null, call(call(event, "window"), "windowID"));
        Object its = video.getMethod("SDL_GetWindowProperties", long.class).invoke(null, window);
        Object handle = Class.forName("org.lwjgl.sdl.SDLProperties", true, lwjgl)
                .getMethod("SDL_GetPointerProperty", int.class, CharSequence.class, long.class)
                .invoke(null, its, "SDL.window.win32.hwnd", 0L);
        // Which it has on Windows only.
        if (!handle.equals(0L)) {
            Plugged.call(Plugged.library(lwjgl, "ole32"), "RevokeDragDrop", int.class, handle);
            Plugged.call(Plugged.library(lwjgl, "shell32"), "DragAcceptFiles", Void.class, handle, 1);
        }
    }

    private static Object property(Class<?> all, String kind, Object of, String name,
                                   Class<?> type, Object otherwise) throws Exception {
        return all.getMethod("SDL_Get" + kind + "Property", int.class, CharSequence.class, type)
                .invoke(null, of, "SDL.filedialog." + name, otherwise);
    }

    /** One of the public methods of something that is LWJGL's. */
    private static Object call(Object of, String name, Object... with) throws Exception {
        return with.length == 0 ? of.getClass().getMethod(name).invoke(of)
                : of.getClass().getMethod(name, int.class).invoke(of, with);
    }

    /** The start of a line that asks for files, and is answered under a number of its own. */
    private static synchronized StringBuilder next(String what) {
        return new StringBuilder(what + "?id=" + ++asks);
    }

    /** The start of a line that asks for a window. */
    private static StringBuilder ask(Object title, Object path, boolean save, Object many)
            throws Exception {
        StringBuilder line = next("pick");
        add(line, "save", save ? 1 : null);
        add(line, "many", Boolean.TRUE.equals(many) ? 1 : null);
        add(line, "title", title);
        add(line, "path", path);
        return line;
    }

    /** As much of it as there is room for: a line has to be read in one piece. */
    private static void add(StringBuilder line, String name, Object value) throws Exception {
        if (value instanceof ByteBuffer) {
            ByteBuffer all = ((ByteBuffer) value).duplicate();
            byte[] text = new byte[all.remaining()];
            all.get(text);
            value = new String(text, "UTF-8").split("\0", 2)[0];
        }
        String part = "&" + name + "=" + URLEncoder.encode(String.valueOf(value), "UTF-8");
        if (value != null && line.length() + part.length() < 4000) {
            line.append(part);
        }
    }

    /** What was picked, with a line between the names, or null for nothing. */
    private static String answer(String line) throws Exception {
        File picked = new File(new File(System.getenv("GEODE_OPEN")).getParentFile(), "picked");
        String id = line.substring(line.indexOf('=') + 1).split("&")[0];
        // Geode takes one thing at a time, and drops what is asked meanwhile.
        for (int tries = 0; !new File(picked, id).isDirectory(); tries++) {
            if (tries % 60 == 0 && (tries == 240 || !open(line))) {
                return null;
            }
            Thread.sleep(50);
        }
        File answer = new File(picked, id + ".txt");
        while (!answer.isFile()) {
            Thread.sleep(50);
        }
        String files = new String(Files.readAllBytes(answer.toPath()), "UTF-8");
        if (line.contains("&save=") && !files.isEmpty()) {
            new File(files).getParentFile().mkdirs();
        }
        return files.isEmpty() ? null : files;
    }

    private static boolean told;

    /** Say, once, that something wanted to record and got nothing. */
    public static void unheard() {
        if (!told) {
            told = true;
            System.err.println("Something in this game asked for the microphone, which is off in "
                    + "this instance's Settings, and did not get it.");
        }
    }

    /** One of Java's own lines is being opened: to play, or it is refused. */
    public static void opened(boolean plays) throws LineUnavailableException {
        if (!plays) {
            unheard();
            throw new LineUnavailableException("the microphone is off in Geode");
        }
    }

    /**
     * Where to connect to instead, when this is an address of this computer.
     * What is open in this game itself is reached without going outside.
     */
    public static SocketAddress reached(SocketAddress asked) {
        try {
            if (System.getenv("GEODE_LOCALHOST") == null || !(asked instanceof InetSocketAddress)
                    || !isHere(((InetSocketAddress) asked).getAddress())) {
                return asked;
            }
            int port = ((InetSocketAddress) asked).getPort();
            int where = ask(through(3, (InetSocketAddress) asked));
            return where == 1 ? new InetSocketAddress("127.0.0.2", port)
                    : where == 2 ? asked : through(1, (InetSocketAddress) asked);
        } catch (Throwable t) {
            return asked;
        }
    }

    /** What is answered at once at this address, or -1. */
    private static int ask(SocketAddress at) throws Exception {
        Socket ask = new Socket();
        try {
            ask.connect(at, 2000);
            ask.setSoTimeout(2000);
            return ask.getInputStream().read();
        } finally {
            ask.close();
        }
    }

    private static boolean isHere(InetAddress to) throws Exception {
        // Another computer's address costs a look at this one's only when it
        // could be on the same network.
        return to.isLoopbackAddress()
                || to.isSiteLocalAddress() && NetworkInterface.getByInetAddress(to) != null;
    }

    private static InetSocketAddress through(int talk, InetSocketAddress asked) throws Exception {
        int port = asked.getPort();
        byte[] there = {127, (byte) talk, (byte) (port >> 8), (byte) port};
        // By the name it was asked for, or somebody who wants to know it waits
        // for Windows to find one for that address.
        return new InetSocketAddress(InetAddress.getByAddress(asked.getHostString(), there),
                Integer.parseInt(System.getenv("GEODE_LOCALHOST")));
    }

    /** The ports a server has open that Geode has as well, at the usual address. */
    private static final Map<Integer, Boolean> SHARED = new ConcurrentHashMap<Integer, Boolean>();

    /**
     * Where a server opens a port. One with <code>server-ip=127.0.0.1</code> is
     * for a proxy on the same computer, and on Windows nothing outside gets to
     * what is in here. So it leaves that address to Geode, which passes on what
     * comes there: see <code>doors</code> in <code>sandbox/windows.rs</code>.
     */
    public static InetAddress bound(InetAddress asked, int port) {
        try {
            boolean here = Arrays.equals(new byte[] {127, 0, 0, 1}, asked.getAddress());
            if (port != 0 && (here || asked.isAnyLocalAddress())) {
                SHARED.put(port, true);
            }
            return port != 0 && here ? nextToIt() : asked;
        } catch (Throwable t) {
            // Then it is where it was to be.
            return asked;
        }
    }

    /**
     * And where a plugin finds one of those, because what answers at the usual
     * address is Geode, outside, where nothing in here gets to.
     */
    public static InetAddress nearby(InetAddress asked, int port) {
        try {
            return asked.isLoopbackAddress() && SHARED.containsKey(port) ? nextToIt() : asked;
        } catch (Throwable t) {
            return asked;
        }
    }

    private static InetAddress nextToIt() throws Exception {
        return InetAddress.getByAddress(new byte[] {127, 0, 0, 2});
    }

    /** Where datagrams for an address go, and which address one of those was asked for by. */
    private static final Map<SocketAddress, SocketAddress> WAYS =
            new ConcurrentHashMap<SocketAddress, SocketAddress>();
    private static final Map<SocketAddress, SocketAddress> ASKED =
            new ConcurrentHashMap<SocketAddress, SocketAddress>();

    /**
     * Where to send a datagram instead. Not when it is for a port from 49152 up,
     * which Windows gives to whoever does not ask for one: that is somebody in
     * here who asked something and gets an answer, or the voice chat of a world
     * that is open in this game.
     */
    public static SocketAddress sent(SocketAddress asked) {
        try {
            if (!(asked instanceof InetSocketAddress)) {
                return asked;
            }
            SocketAddress way = WAYS.get(asked);
            if (way != null) {
                if (!way.equals(asked)) {
                    ASKED.put(way, asked);
                }
                return way;
            }
            InetAddress to = ((InetSocketAddress) asked).getAddress();
            if (System.getenv("GEODE_LOCALHOST") == null
                    || !to.isLoopbackAddress() && !to.isSiteLocalAddress()) {
                return asked;
            }
            way = asked;
            if (((InetSocketAddress) asked).getPort() < 49152 && isHere(to)) {
                way = through(2, (InetSocketAddress) asked);
                ask(way);
                ASKED.put(way, asked);
                WAYS.put(way, way);
            }
            WAYS.put(asked, way);
            return way;
        } catch (Throwable t) {
            return asked;
        }
    }

    public static DatagramPacket sent(DatagramPacket packet) {
        try {
            if (packet.getAddress() == null) {
                return packet;
            }
            SocketAddress asked = packet.getSocketAddress();
            SocketAddress way = sent(asked);
            return way.equals(asked) ? packet
                    : new DatagramPacket(packet.getData(), packet.getOffset(), packet.getLength(), way);
        } catch (Throwable t) {
            return packet;
        }
    }

    /** Who one that came in is from, as the game knows them. */
    public static SocketAddress received(SocketAddress from) {
        try {
            SocketAddress asked = from == null ? null : ASKED.get(from);
            if (asked != null) {
                return asked;
            }
            // Somebody who asked something of this game is answered where they are.
            if (from != null && ((InetSocketAddress) from).getAddress().isLoopbackAddress()) {
                WAYS.put(from, from);
            }
        } catch (Throwable t) {
            // Then it is from where it came from.
        }
        return from;
    }

    public static void received(DatagramPacket packet) {
        packet.setSocketAddress(received(packet.getSocketAddress()));
    }
}
