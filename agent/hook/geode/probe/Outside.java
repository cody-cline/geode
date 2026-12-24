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
import java.net.DatagramPacket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.NetworkInterface;
import java.net.Socket;
import java.net.SocketAddress;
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
