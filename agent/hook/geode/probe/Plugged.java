package geode.probe;

import java.io.RandomAccessFile;
import java.lang.reflect.Constructor;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.ArrayList;
import java.util.List;

/**
 * The controllers that Geode sees, for a game in its sandbox on a Windows that
 * shows it none.
 *
 * Some versions of Windows keep every controller from a program in a container,
 * and SDL has dropped the one way there is to find them in there, as of 3.5. So
 * whether a game finds any is only known by looking. As long as it does,
 * nothing here does anything, and otherwise Geode is asked, over the pipe that
 * <code>GEODE_PADS</code> names: see <code>launch/pads.rs</code>. {@link Pads}
 * has what it says for GLFW. A mod that brings SDL gets a controller in there
 * with nothing behind it, which SDL has for this, and that is moved as Geode
 * says.
 *
 * On the bootstrap class loader, like {@link Hook}.
 */
public final class Plugged {
    private Plugged() {}

    static final int SLOTS = 4;
    /** Which kind it is, and then the same as Windows' own answer: see {@link Pads}. */
    private static final int SLOT = 16;
    private static final int OFTEN_MS = 8;
    private static final int SELDOM_MS = 500;
    /** How long Windows has for showing SDL one by itself, which takes it 200 ms. */
    private static final long SHOWS_WITHIN_MS = 1500;

    /** Set for as long as GLFW has nothing that it could ask itself. */
    static volatile boolean wanted;
    private static volatile byte[] now = new byte[SLOTS * SLOT];
    /** How a mod wants each to shake, by the strong motor and the weak one. */
    private static final short[] SHAKES = new short[SLOTS * 2];
    private static RandomAccessFile pipe;

    private static boolean started;
    /** Who has a mod's SDL, and with it the game's JNA. */
    private static ClassLoader loader;
    private static final List<Sdl> FOUND = new ArrayList<Sdl>();
    private static long looksAgainAt;

    /** A mod that has SDL look for controllers is there. */
    public static synchronized void sdl(ClassLoader of) {
        loader = of;
        start();
    }

    static synchronized void start() {
        if (started || System.getenv("GEODE_PADS") == null) {
            return;
        }
        started = true;
        Thread asking = new Thread("geode-controllers-outside") {
            @Override
            public void run() {
                for (;;) {
                    long nap = SELDOM_MS;
                    try {
                        nap = turn() ? OFTEN_MS : SELDOM_MS;
                    } catch (Throwable t) {
                        System.err.println("PLUGGED threw"); t.printStackTrace();
                    }
                    try {
                        Thread.sleep(nap);
                    } catch (InterruptedException e) {
                        return;
                    }
                }
            }
        };
        asking.setDaemon(true);
        asking.start();
    }

    /** What the one with this number is doing, if there is one. */
    static boolean read(int index, ByteBuffer state) {
        byte[] all = now;
        for (int i = 0; i < SLOT; i++) {
            state.put(i, all[index * SLOT + i]);
        }
        return state.getInt(0) != 0;
    }

    /** Whether there is one to ask about again soon. */
    private static boolean turn() throws Throwable {
        long at = System.nanoTime() / 1000000;
        boolean looks = at >= looksAgainAt;
        if (looks) {
            looksAgainAt = at + SELDOM_MS;
            find();
        }
        boolean asks = wanted;
        for (Sdl one : FOUND) {
            if (looks) {
                one.look();
            }
            asks |= one.alone;
        }
        now = asks ? ask() : new byte[SLOTS * SLOT];
        String told = "asks " + asks + " kinds";
        for (int i = 0; i < SLOTS; i++) told += " " + Integer.toHexString(ByteBuffer.wrap(now).order(ByteOrder.LITTLE_ENDIAN).getInt(i * SLOT));
        if (!told.equals(said)) { said = told; System.err.println("PLUGGED " + told + " of " + FOUND.size() + " SDLs"); }
        boolean any = false;
        ByteBuffer all = ByteBuffer.wrap(now).order(ByteOrder.LITTLE_ENDIAN);
        for (int i = 0; i < SLOTS; i++) {
            any |= all.getInt(i * SLOT) != 0;
        }
        for (Sdl one : FOUND) {
            one.show(all, any, at);
        }
        return any;
    }

    private static String said;
    private static byte[] ask() throws Exception {
        try {
            if (pipe == null) {
                pipe = new RandomAccessFile("\\\\.\\pipe\\" + System.getenv("GEODE_PADS") + "0", "rw");
            }
            ByteBuffer shakes = ByteBuffer.allocate(SHAKES.length * 2).order(ByteOrder.LITTLE_ENDIAN);
            synchronized (SHAKES) {
                shakes.asShortBuffer().put(SHAKES);
            }
            pipe.write(shakes.array());
            byte[] all = new byte[SLOTS * SLOT];
            pipe.readFully(all);
            return all;
        } catch (Exception e) {
            System.err.println("PLUGGED pipe " + e);
            pipe = null;
            return new byte[SLOTS * SLOT];
        }
    }

    private static void shake(int slot, short strong, short weak) {
        synchronized (SHAKES) {
            SHAKES[slot * 2] = strong;
            SHAKES[slot * 2 + 1] = weak;
        }
    }

    /**
     * Look for a mod's SDL among all that is loaded, because each mod loads it
     * in its own way and under its own name. Minecraft has one as well, for its
     * window, so what matters is which looks for controllers.
     */
    private static void find() throws Throwable {
        if (loader == null) {
            return;
        }
        for (Sdl one : FOUND) {
            if (one.runs()) {
                return;
            }
        }
        ByteBuffer modules = ByteBuffer.allocateDirect(1024 * 8).order(ByteOrder.nativeOrder());
        ByteBuffer size = ByteBuffer.allocateDirect(4).order(ByteOrder.nativeOrder());
        Object kernel = library("kernel32");
        call(kernel, "K32EnumProcessModules", int.class, -1L, modules, modules.capacity(), size);
        next:
        for (int i = 0; i < Math.min(size.getInt(0), modules.capacity()) / 8; i++) {
            long module = modules.getLong(i * 8);
            for (Sdl one : FOUND) {
                if (one.module == module) {
                    continue next;
                }
            }
            long three = (Long) call(kernel, "GetProcAddress", long.class, module, "SDL_AttachVirtualJoystick");
            long two = (Long) call(kernel, "GetProcAddress", long.class, module, "SDL_JoystickAttachVirtualEx");
            if (three == 0 && two == 0) {
                continue;
            }
            // It stays from now on, also when the mod is done with it.
            call(kernel, "GetModuleHandleExA", int.class, 1 | 4, three != 0 ? three : two, size.duplicate().clear());
            FOUND.add(new Sdl(kernel, module, three != 0));
        }
    }

    private static Class<?> jna(String name) throws ClassNotFoundException {
        return Class.forName("com.sun.jna." + name, true, loader);
    }

    private static Object library(String name) throws Exception {
        return jna("NativeLibrary").getMethod("getInstance", String.class).invoke(null, name);
    }

    private static Object call(Object library, String name, Class<?> gives, Object... with) throws Exception {
        return invoke(library.getClass().getMethod("getFunction", String.class).invoke(library, name), gives, with);
    }

    private static Object invoke(Object function, Class<?> gives, Object... with) throws Exception {
        Class<?> as = gives == int.class ? Integer.class : gives == long.class ? Long.class : gives;
        return function.getClass().getMethod("invoke", Class.class, Object[].class).invoke(function, as, with);
    }

    /** One SDL, of the third version or the second. */
    private static final class Sdl {
        /** Windows' bits of the buttons, in SDL's order. The fifth is the one in the middle. */
        private static final int[] BITS = {0x1000, 0x2000, 0x4000, 0x8000, 0x20, 0, 0x10, 0x40, 0x80,
                0x100, 0x200, 0x1, 0x2, 0x4, 0x8};
        private static final int CONTROLLERS = 0x200;

        final long module;
        private final Object kernel;
        private final boolean three;
        private final ByteBuffer count = ByteBuffer.allocateDirect(4).order(ByteOrder.nativeOrder());
        /** What has been put in there: its number and where it is, or 0. */
        private final int[] ids = new int[SLOTS];
        private final long[] sticks = new long[SLOTS];
        private final int[] kinds = new int[SLOTS];
        private final int[][] shown = new int[SLOTS][];
        /** SDL has only where these are. */
        private final Object[] shakes = new Object[SLOTS];
        /** It looks for controllers and Windows shows it none. */
        boolean alone;
        private boolean knownToBe;
        private long since;

        Sdl(Object kernel, long module, boolean three) {
            this.kernel = kernel;
            this.module = module;
            this.three = three;
        }

        private Object sdl(String name, Class<?> gives, Object... with) throws Exception {
            long at = (Long) call(kernel, "GetProcAddress", long.class, module, name);
            Constructor<?> pointer = jna("Pointer").getConstructor(long.class);
            Method function = jna("Function").getMethod("getFunction", jna("Pointer"));
            return invoke(function.invoke(null, pointer.newInstance(at)), gives, with);
        }

        private String was;
        private String str(long at) throws Exception {
            return at == 0 ? "null" : (String) jna("Pointer").getMethod("getString", long.class).invoke(jna("Pointer").getConstructor(long.class).newInstance(at), 0L);
        }
        boolean runs() throws Exception {
            return ((Integer) sdl("SDL_WasInit", int.class, CONTROLLERS) & CONTROLLERS) != 0;
        }

        void look() throws Exception {
            if (!runs()) {
                // And with it went what was in there.
                for (int i = 0; i < SLOTS; i++) {
                    ids[i] = 0;
                }
                alone = false;
                return;
            }
            int all;
            if (three) {
                long list = (Long) sdl("SDL_GetJoysticks", long.class, count);
                all = count.getInt(0);
                String told = module + " has " + all + ", ours " + java.util.Arrays.toString(ids);
                Object there = jna("Pointer").getConstructor(long.class).newInstance(list);
                for (int i = 0; i < all; i++) {
                    int id = (Integer) there.getClass().getMethod("getInt", long.class).invoke(there, (long) i * 4);
                    told += " [" + id + " " + Integer.toHexString((Short) sdl("SDL_GetJoystickVendorForID", short.class, id)) + ":"
                            + Integer.toHexString((Short) sdl("SDL_GetJoystickProductForID", short.class, id)) + " " + str((Long) sdl("SDL_GetJoystickNameForID", long.class, id))
                            + " " + str((Long) sdl("SDL_GetJoystickPathForID", long.class, id)) + "]";
                }
                if (!told.equals(was)) { was = told; System.err.println("PLUGGED " + told); }
                sdl("SDL_free", Void.class, list);
            } else {
                all = (Integer) sdl("SDL_NumJoysticks", int.class);
            }
            for (int id : ids) {
                all -= id != 0 ? 1 : 0;
            }
            alone = all <= 0;
        }

        void show(ByteBuffer states, boolean any, long at) throws Exception {
            if (!alone || !any) {
                since = at;
            }
            knownToBe |= at - since >= SHOWS_WITHIN_MS;
            for (int i = 0; i < SLOTS; i++) {
                int kind = alone && knownToBe ? states.getInt(i * SLOT) : 0;
                if (ids[i] != 0 && kind != kinds[i]) {
                    System.err.println("PLUGGED out " + i + " alone " + alone + " kind " + Integer.toHexString(kind) + " was " + Integer.toHexString(kinds[i]));
                    out(i);
                }
                if (ids[i] == 0 && kind != 0) {
                    in(i, kind);
                    System.err.println("PLUGGED in " + i + " kind " + Integer.toHexString(kind) + " as " + ids[i]);
                }
                if (ids[i] != 0) {
                    move(i, states, i * SLOT);
                }
            }
        }

        private void in(int slot, int kind) throws Exception {
            int vendor = kind & 0xffff;
            ByteBuffer name = text(vendor == 0x54c ? "PlayStation Controller" : "Xbox Controller");
            shakes[slot] = shakes(slot);
            long shake = (Long) jna("Pointer").getMethod("nativeValue", jna("Pointer")).invoke(null,
                    jna("CallbackReference").getMethod("getFunctionPointer", jna("Callback")).invoke(null, shakes[slot]));
            long called = (Long) jna("Pointer").getMethod("nativeValue", jna("Pointer")).invoke(null,
                    jna("Native").getMethod("getDirectBufferPointer", java.nio.Buffer.class).invoke(null, name));
            // What SDL calls SDL_VirtualJoystickDesc: a gamepad with its six
            // axes and fifteen buttons, and nothing else that one can have.
            ByteBuffer desc = ByteBuffer.allocateDirect(three ? 136 : 88).order(ByteOrder.nativeOrder());
            if (three) {
                desc.putInt(0, desc.capacity()).putShort(4, (short) 1);
                desc.putInt(8, kind).putShort(12, (short) 6).putShort(14, (short) BITS.length);
                desc.putInt(28, (1 << BITS.length) - 1).putInt(32, (1 << 6) - 1);
                desc.putLong(40, called).putLong(88, shake);
            } else {
                desc.putShort(0, (short) 1).putShort(2, (short) 1);
                desc.putShort(4, (short) 6).putShort(6, (short) BITS.length).putInt(10, kind);
                desc.putInt(16, (1 << BITS.length) - 1).putInt(20, (1 << 6) - 1);
                desc.putLong(24, called).putLong(56, shake);
            }
            sdl("SDL_LockJoysticks", Void.class);
            try {
                int id = (Integer) sdl(three ? "SDL_AttachVirtualJoystick" : "SDL_JoystickAttachVirtualEx",
                        int.class, desc);
                if (three ? id == 0 : id < 0) {
                    return;
                }
                sticks[slot] = (Long) sdl(three ? "SDL_OpenJoystick" : "SDL_JoystickOpen", long.class, id);
                ids[slot] = three ? id : (Integer) sdl("SDL_JoystickGetDeviceInstanceID", int.class, id) + 1;
                kinds[slot] = kind;
                shown[slot] = new int[6 + BITS.length];
            } finally {
                sdl("SDL_UnlockJoysticks", Void.class);
            }
        }

        private void out(int slot) throws Exception {
            int id = ids[slot];
            ids[slot] = 0;
            shake(slot, (short) 0, (short) 0);
            sdl("SDL_LockJoysticks", Void.class);
            try {
                sdl(three ? "SDL_CloseJoystick" : "SDL_JoystickClose", Void.class, sticks[slot]);
                if (three) {
                    sdl("SDL_DetachVirtualJoystick", int.class, id);
                    return;
                }
                for (int i = (Integer) sdl("SDL_NumJoysticks", int.class) - 1; i >= 0; i--) {
                    if ((Integer) sdl("SDL_JoystickGetDeviceInstanceID", int.class, i) == id - 1) {
                        sdl("SDL_JoystickDetachVirtual", int.class, i);
                    }
                }
            } finally {
                sdl("SDL_UnlockJoysticks", Void.class);
            }
        }

        private void move(int slot, ByteBuffer states, int from) throws Exception {
            for (int i = 0; i < shown[slot].length; i++) {
                boolean axis = i < 6;
                int is = !axis ? (states.getShort(from + 4) & BITS[i - 6]) != 0 ? 1 : 0
                        // A trigger that is let go is all the way down, and up is up for Windows.
                        : i >= 4 ? (states.get(from + 6 + i - 4) & 0xff) * 257 - 32768
                        : i % 2 == 0 ? states.getShort(from + 8 + i * 2) : ~states.getShort(from + 8 + i * 2);
                if (shown[slot][i] == is) {
                    continue;
                }
                shown[slot][i] = is;
                String what = axis ? "Axis" : "Button";
                Object to = axis ? (Object) (short) is : (Object) (byte) is;
                sdl(three ? "SDL_SetJoystickVirtual" + what : "SDL_JoystickSetVirtual" + what,
                        int.class, sticks[slot], axis ? i : i - 6, to);
            }
        }

        /** What SDL calls when a mod wants it to shake, and when it is to stop. */
        private Object shakes(final int slot) throws Exception {
            final Class<?> pointer = jna("Pointer");
            return Proxy.newProxyInstance(jna("CallbackProxy").getClassLoader(),
                    new Class<?>[] {jna("CallbackProxy")}, new InvocationHandler() {
                public Object invoke(Object it, Method method, Object[] with) {
                    String name = method.getName();
                    if (name.equals("getParameterTypes")) {
                        return new Class<?>[] {pointer, short.class, short.class};
                    } else if (name.equals("getReturnType")) {
                        return int.class;
                    } else if (name.equals("callback")) {
                        Object[] how = (Object[]) with[0];
                        shake(slot, (Short) how[1], (Short) how[2]);
                        // Yes, which is nothing in the older one.
                        return three ? 1 : 0;
                    }
                    return name.equals("equals") ? (Object) (it == with[0])
                            : name.equals("hashCode") ? (Object) slot : name;
                }
            });
        }

        private static ByteBuffer text(String of) {
            ByteBuffer text = ByteBuffer.allocateDirect(of.length() + 1);
            for (int i = 0; i < of.length(); i++) {
                text.put(i, (byte) of.charAt(i));
            }
            return text;
        }
    }
}
