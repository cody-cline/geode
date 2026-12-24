package geode.probe;

import java.io.File;
import java.io.FileOutputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.NetworkInterface;
import java.net.SocketAddress;
import java.util.Arrays;
import java.util.List;

/**
 * What a game in Geode's sandbox on Windows or a Mac asks of what is outside.
 *
 * Nothing in there can start a browser or a file manager, so what a game wants
 * opened is written to the file that <code>GEODE_OPEN</code> names, and Geode
 * decides whether to. And on Windows nothing in there can connect to a server
 * on the same computer, except through the port in <code>GEODE_LOCALHOST</code>:
 * see <code>way_out</code> in <code>sandbox/windows.rs</code>.
 *
 * On the bootstrap class loader, like {@link Hook}, for the same reason. None
 * of this may throw: what calls it is Java itself.
 */
public final class Outside {
    private Outside() {}

    /** What to start in place of this command, when all it does is open something. */
    public static List<String> started(List<String> command) {
        try {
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

    /** What this command would open, or null when that is not what it is for. */
    private static String opened(List<String> command) {
        int last = command.size() - 1;
        String program = command.get(0);
        if (last == 2 && "rundll32".equals(program)
                && "url.dll,FileProtocolHandler".equals(command.get(1))) {
            return command.get(last);
        }
        if (last == 1 && ("open".equals(program) || "/usr/bin/open".equals(program))) {
            return command.get(last);
        }
        // How 1.12.2 and older open one of the game's folders on Windows, and
        // nothing else. Asking for nothing gets the folder they are all in.
        if (last > 2 && "cmd.exe".equals(program) && "start".equals(command.get(2))) {
            return "";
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

    /** Where to connect to instead, when this is an address of this computer. */
    public static SocketAddress reached(SocketAddress asked) {
        try {
            String through = System.getenv("GEODE_LOCALHOST");
            if (through == null || !(asked instanceof InetSocketAddress)) {
                return asked;
            }
            InetAddress to = ((InetSocketAddress) asked).getAddress();
            int port = ((InetSocketAddress) asked).getPort();
            // Another computer's address costs a look at this one's only when
            // it could be on the same network.
            if (!to.isLoopbackAddress()
                    && (!to.isSiteLocalAddress() || NetworkInterface.getByInetAddress(to) == null)) {
                return asked;
            }
            byte[] there = {127, 1, (byte) (port >> 8), (byte) port};
            return new InetSocketAddress(InetAddress.getByAddress(there), Integer.parseInt(through));
        } catch (Throwable t) {
            return asked;
        }
    }
}
