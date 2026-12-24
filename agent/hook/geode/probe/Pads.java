package geode.probe;

import java.lang.invoke.MethodHandle;
import java.lang.invoke.MethodHandles;
import java.lang.reflect.Method;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.List;

/**
 * Finds a controller for GLFW, which many mods ask, in a game in Geode's
 * sandbox on Windows.
 *
 * GLFW asks Windows what a controller can do before it asks what one is doing.
 * In a container only the second has an answer, except for some that Microsoft
 * made, and for those the first has none either in the time GLFW gives it. So
 * the second is asked here, and what GLFW would have made of it is the answer to
 * a mod, for every number GLFW itself has nothing at. No wheels and no flight
 * sticks, four controllers at most, and every one is an Xbox one: that is what
 * Windows can say of them this way. When Windows has none, there may still be
 * some that only Geode sees: see {@link Plugged}.
 *
 * Each public method here is called at the end of the one with its name in
 * LWJGL's <code>GLFW</code>, with what that was about to answer and what it was
 * asked. All but the watching is on the game's main thread, as they are.
 *
 * On the bootstrap class loader, like {@link Hook}. When LWJGL is not as it has
 * been so far, nothing here does anything.
 */
public final class Pads {
    private Pads() {}

    /** What GLFW calls such a controller, by which it knows how one is laid out. */
    private static final String GUID = "78696e70757401000000000000000000";
    private static final String XBOX_GUIDS = "78696e707574";
    private static final ByteBuffer GUID_TEXT = text(GUID);
    private static final ByteBuffer NAME = text("Xbox Controller");
    private static final int CONNECTED = 0x00040001;
    private static final int DISCONNECTED = 0x00040002;
    /** How long GLFW's first question waits for Windows, which needs 130 ms. */
    private static final int WAKES_WITHIN_MS = 400;
    private static final int LOOKS_EVERY_MS = 250;

    /** What a mapping can be about, in GLFW's order: its buttons, and its axes. */
    private static final List<String> BUTTONS = Arrays.asList("a", "b", "x", "y", "leftshoulder",
            "rightshoulder", "back", "start", "guide", "leftstick", "rightstick", "dpup", "dpright",
            "dpdown", "dpleft");
    private static final List<String> AXES =
            Arrays.asList("leftx", "lefty", "rightx", "righty", "lefttrigger", "righttrigger");
    /** GLFW's own, for as long as no mod brings another. */
    private static Mapping mapping = new Mapping("XInput Gamepad (GLFW),a:b0,b:b1,x:b2,y:b3,"
            + "leftshoulder:b4,rightshoulder:b5,back:b6,start:b7,leftstick:b8,rightstick:b9,leftx:a0,"
            + "lefty:a1,rightx:a2,righty:a3,lefttrigger:a4,righttrigger:a5,dpup:h0.1,dpright:h0.2,"
            + "dpdown:h0.4,dpleft:h0.8");

    /** The bits in Windows' answer of the buttons GLFW numbers from 0, and of its hat. */
    private static final int[] BUTTON_BITS =
            {0x1000, 0x2000, 0x4000, 0x8000, 0x100, 0x200, 0x20, 0x10, 0x40, 0x80};
    private static final int[] HAT_BITS = {0x1, 0x8, 0x2, 0x4};

    /** Who has the game's LWJGL. */
    public static volatile ClassLoader loader;

    private static MethodHandle getState;
    private static MethodHandle getCapabilities;
    private static MethodHandle bytesAt;
    private static MethodHandle textAt;
    private static MethodHandle addressOf;
    private static MethodHandle nativeGuid;
    private static MethodHandle callbackAt;
    private static MethodHandle tell;

    private static boolean tried;
    private static boolean works;
    /** A bit for each in {@link #ALL}. Only the watching thread changes it. */
    private static volatile int there;
    private static int seen;
    private static long settledAt;
    /** Set while GLFW is asked for its own answer. */
    private static boolean asking;
    private static long callback;
    /** How many Windows can have, and which bits those are. */
    private static final int OWN = 4;
    private static final int OWN_BITS = (1 << OWN) - 1;
    /**
     * By the number Windows has for them, and then those that only Geode sees.
     * Kept, because a mod may still look at one that is gone.
     */
    private static final Pad[] ALL = new Pad[OWN + Plugged.SLOTS];
    static {
        for (int i = 0; i < ALL.length; i++) {
            ALL[i] = new Pad(i);
        }
    }
    /** Those that GLFW has nothing of, by the number a mod knows them by. */
    private static final Pad[] PADS = new Pad[16];

    /** One of them, and what it was doing when a mod last asked. */
    private static final class Pad {
        final int index;
        final ByteBuffer state = room(16);
        final ByteBuffer axes = room(6 * 4);
        /** The ten, and the hat's four once more, as GLFW does it. */
        final ByteBuffer buttons = room(14);
        final ByteBuffer hat = room(1);
        long user;

        Pad(int index) {
            this.index = index;
        }

        /** What GLFW makes of the same answer. */
        boolean read() throws Throwable {
            if (!ask(index, state)) {
                return false;
            }
            int bits = state.getShort(4);
            axes.putFloat(0, (state.getShort(8) + 0.5f) / 32767.5f);
            axes.putFloat(4, -(state.getShort(10) + 0.5f) / 32767.5f);
            axes.putFloat(8, (state.getShort(12) + 0.5f) / 32767.5f);
            axes.putFloat(12, -(state.getShort(14) + 0.5f) / 32767.5f);
            axes.putFloat(16, (state.get(6) & 0xff) / 127.5f - 1);
            axes.putFloat(20, (state.get(7) & 0xff) / 127.5f - 1);
            for (int i = 0; i < BUTTON_BITS.length; i++) {
                buttons.put(i, (byte) ((bits & BUTTON_BITS[i]) != 0 ? 1 : 0));
            }
            int way = 0;
            for (int i = 0; i < HAT_BITS.length; i++) {
                way |= (bits & HAT_BITS[i]) != 0 ? 1 << i : 0;
            }
            // Both ways at once is neither.
            way &= (way & 5) == 5 ? ~5 : ~0;
            way &= (way & 10) == 10 ? ~10 : ~0;
            hat.put(0, (byte) way);
            for (int i = 0; i < HAT_BITS.length; i++) {
                buttons.put(BUTTON_BITS.length + i, (byte) (way >> i & 1));
            }
            return true;
        }
    }

    /** Which control is which, as a line of SDL's list of controllers has it after its GUID. */
    private static final class Mapping {
        final ByteBuffer name;
        final Part[] buttons = new Part[BUTTONS.size()];
        final Part[] axes = new Part[AXES.size()];

        Mapping(String line) {
            String[] fields = line.split(",");
            name = text(fields[0]);
            for (String field : fields) {
                String[] of = field.split(":");
                int button = BUTTONS.indexOf(of[0]);
                int axis = AXES.indexOf(of[0]);
                if (of.length == 2 && button >= 0) {
                    buttons[button] = new Part(of[1]);
                } else if (of.length == 2 && axis >= 0) {
                    axes[axis] = new Part(of[1]);
                } else if (of[0].equals("platform") && !of[1].startsWith("Windows")) {
                    throw new IllegalArgumentException(line);
                }
            }
        }
    }

    /** One control: an axis or half of one, a button, or a way of the hat. */
    private static final class Part {
        final char kind;
        final int number;
        final int bit;
        final float scale;
        final float offset;

        Part(String is) {
            char half = is.charAt(0);
            String rest = half == '+' || half == '-' ? is.substring(1) : is;
            boolean turned = rest.endsWith("~");
            kind = rest.charAt(0);
            String[] which = rest.substring(1, rest.length() - (turned ? 1 : 0)).split("\\.");
            number = Integer.parseInt(which[0]);
            bit = kind == 'h' ? Integer.parseInt(which[1]) : 0;
            float whole = rest == is ? 1 : 2;
            float moved = rest == is ? 0 : half == '+' ? -1 : 1;
            scale = turned ? -whole : whole;
            offset = turned ? -moved : moved;
            if (number < 0 || number >= (kind == 'a' ? 6 : kind == 'b' ? 14 : kind == 'h' ? 1 : 0)) {
                throw new IllegalArgumentException(is);
            }
        }

        float at(Pad pad) {
            if (kind == 'a') {
                return pad.axes.getFloat(number * 4) * scale + offset;
            }
            return (kind == 'b' ? pad.buttons.get(number) : pad.hat.get(0) & bit) != 0 ? 1 : -1;
        }

        boolean pressed(Pad pad) {
            boolean down = kind == 'a' && (offset > 0 || offset == 0 && scale < 0);
            return down ? at(pad) <= 0 : at(pad) >= 0;
        }
    }

    /** Text as C has it. */
    private static ByteBuffer text(String of) {
        byte[] bytes = of.getBytes(StandardCharsets.UTF_8);
        ByteBuffer text = room(bytes.length + 1);
        text.duplicate().put(bytes);
        return text;
    }

    private static ByteBuffer room(int bytes) {
        return ByteBuffer.allocateDirect(bytes).order(ByteOrder.nativeOrder());
    }

    private static long address(ByteBuffer of) throws Throwable {
        return (long) addressOf.invoke(of);
    }

    private static boolean ask(int index, ByteBuffer state) throws Throwable {
        return index < OWN ? (int) getState.invoke(index, address(state)) == 0
                : Plugged.read(index - OWN, state);
    }

    /** Whether there is anything to ask, which the first who wants to know waits for. */
    private static boolean ready() {
        if (!tried) {
            tried = true;
            try {
                find();
                Plugged.start();
                final ByteBuffer state = room(16);
                for (long from = System.nanoTime(); there == 0
                        && System.nanoTime() - from < WAKES_WITHIN_MS * 1000000L; Thread.sleep(10)) {
                    there = look(state) & OWN_BITS;
                }
                there = look(state);
                Thread watching = new Thread("geode-controllers") {
                    @Override
                    public void run() {
                        try {
                            for (;; Thread.sleep(LOOKS_EVERY_MS)) {
                                there = look(state);
                            }
                        } catch (Throwable t) {
                            there = 0;
                        }
                    }
                };
                watching.setDaemon(true);
                watching.start();
                works = true;
            } catch (Throwable t) {
                works = false;
            }
        }
        return works;
    }

    private static int look(ByteBuffer state) throws Throwable {
        int all = 0;
        for (int i = 0; i < OWN; i++) {
            all |= ask(i, state) ? 1 << i : 0;
        }
        Plugged.wanted = all == 0;
        for (int i = OWN; i < ALL.length && Plugged.wanted; i++) {
            all |= ask(i, state) ? 1 << i : 0;
        }
        return all;
    }

    private static void find() throws Throwable {
        Class<?> memory = lwjgl("system.MemoryUtil");
        Class<?> glfw = lwjgl("glfw.GLFW");
        Object windows = lwjgl("system.APIUtil").getMethod("apiCreateLibrary", String.class)
                .invoke(null, "xinput1_4.dll");
        Method in = lwjgl("system.FunctionProvider").getMethod("getFunctionAddress", CharSequence.class);
        getState = function((Long) in.invoke(windows, "XInputGetState"), int.class, long.class);
        getCapabilities =
                function((Long) in.invoke(windows, "XInputGetCapabilities"), int.class, int.class, long.class);
        bytesAt = handle(memory.getMethod("memByteBuffer", long.class, int.class));
        textAt = handle(memory.getMethod("memUTF8", long.class));
        addressOf = handle(memory.getMethod("memAddress", ByteBuffer.class));
        nativeGuid = handle(glfw.getMethod("nglfwGetJoystickGUID", int.class));
        callbackAt = handle(lwjgl("glfw.GLFWJoystickCallback").getMethod("createSafe", long.class));
        tell = handle(lwjgl("glfw.GLFWJoystickCallbackI").getMethod("invoke", int.class, int.class));
    }

    private static Class<?> lwjgl(String name) throws ClassNotFoundException {
        return Class.forName("org.lwjgl." + name, true, loader);
    }

    private static MethodHandle handle(Method of) throws IllegalAccessException {
        return MethodHandles.publicLookup().unreflect(of);
    }

    /** What calls the function there. LWJGL up to 3.2.1 is told where first, and since then last. */
    private static MethodHandle function(long where, Class<?>... takes) throws Exception {
        boolean first = !has("invokePI", int.class, long.class, long.class);
        Class<?>[] all = new Class<?>[takes.length + 1];
        System.arraycopy(takes, 0, all, first ? 1 : 0, takes.length);
        all[first ? 0 : takes.length] = long.class;
        Method call = lwjgl("system.JNI").getMethod(has("invokePI", all) ? "invokePI" : "callPI", all);
        if (where == 0) {
            throw new NoSuchMethodException("XInput");
        }
        return MethodHandles.insertArguments(handle(call), first ? 0 : takes.length, where);
    }

    private static boolean has(String name, Class<?>... takes) throws ClassNotFoundException {
        try {
            return lwjgl("system.JNI").getMethod(name, takes) != null;
        } catch (NoSuchMethodException e) {
            return false;
        }
    }

    /**
     * Give every controller that GLFW has nothing of a number, and tell the mod
     * that wants to hear of it.
     */
    private static void settle() throws Throwable {
        long now = System.nanoTime();
        int all = there;
        if (all == seen && now - settledAt < LOOKS_EVERY_MS * 1000000L) {
            return;
        }
        seen = all;
        settledAt = now;
        boolean[] taken = new boolean[PADS.length];
        int own = 0;
        asking = true;
        try {
            for (int jid = 0; jid < PADS.length; jid++) {
                long guid = (long) nativeGuid.invoke(jid);
                taken[jid] = guid != 0;
                own += guid != 0 && ((String) textAt.invoke(guid)).startsWith(XBOX_GUIDS) ? 1 : 0;
            }
        } finally {
            asking = false;
        }
        // Those that GLFW has are the first of the ones it could have asked.
        ByteBuffer can = own == 0 ? null : room(20);
        for (int i = 0; i < OWN && own > 0; i++) {
            if ((all & 1 << i) != 0 && (int) getCapabilities.invoke(i, 0, address(can)) == 0) {
                all &= ~(1 << i);
                own--;
            }
        }
        for (int jid = 0; jid < PADS.length; jid++) {
            Pad pad = PADS[jid];
            if (pad == null) {
                continue;
            }
            boolean gone = (all & 1 << pad.index) == 0;
            all &= taken[jid] ? ~0 : ~(1 << pad.index);
            if (gone || taken[jid]) {
                PADS[jid] = null;
                // Otherwise GLFW has said who is there now.
                if (!taken[jid]) {
                    tell(jid, DISCONNECTED);
                }
            }
        }
        for (int jid = 0, i = 0; i < ALL.length; i++) {
            if ((all & 1 << i) == 0) {
                continue;
            }
            while (taken[jid] || PADS[jid] != null) {
                jid++;
            }
            PADS[jid] = ALL[i];
            PADS[jid].user = 0;
            tell(jid, CONNECTED);
        }
    }

    private static void tell(int jid, int event) throws Throwable {
        Object mod = callback == 0 ? null : (Object) callbackAt.invoke(callback);
        if (mod != null) {
            try {
                tell.invoke(mod, jid, event);
            } catch (Throwable t) {
                t.printStackTrace();
            }
        }
    }

    /** The one with this number, with what it is doing now, or null when it is not one of these. */
    private static Pad pad(int jid) {
        try {
            if (asking || jid < 0 || jid >= PADS.length || !ready()) {
                return null;
            }
            settle();
            return PADS[jid] != null && PADS[jid].read() ? PADS[jid] : null;
        } catch (Throwable t) {
            return null;
        }
    }

    /** Say how many there are of what a mod is given, the way GLFW does, and where it is. */
    private static long given(ByteBuffer what, int many, long count) throws Throwable {
        ByteBuffer to = (ByteBuffer) bytesAt.invoke(count, 4);
        to.order(ByteOrder.nativeOrder()).putInt(0, many);
        return address(what);
    }

    public static boolean glfwJoystickPresent(boolean own, int jid) {
        return own || pad(jid) != null;
    }

    public static boolean glfwJoystickIsGamepad(boolean own, int jid) {
        return own || pad(jid) != null;
    }

    public static long nglfwGetJoystickAxes(long own, int jid, long count) {
        try {
            Pad pad = own != 0 ? null : pad(jid);
            return pad == null ? own : given(pad.axes, 6, count);
        } catch (Throwable t) {
            return own;
        }
    }

    public static long nglfwGetJoystickButtons(long own, int jid, long count) {
        try {
            Pad pad = own != 0 ? null : pad(jid);
            return pad == null ? own : given(pad.buttons, 14, count);
        } catch (Throwable t) {
            return own;
        }
    }

    public static long nglfwGetJoystickHats(long own, int jid, long count) {
        try {
            Pad pad = own != 0 ? null : pad(jid);
            return pad == null ? own : given(pad.hat, 1, count);
        } catch (Throwable t) {
            return own;
        }
    }

    public static long nglfwGetJoystickName(long own, int jid) {
        return called(own, jid, NAME);
    }

    public static long nglfwGetJoystickGUID(long own, int jid) {
        return called(own, jid, GUID_TEXT);
    }

    public static long nglfwGetGamepadName(long own, int jid) {
        return called(own, jid, mapping.name);
    }

    private static long called(long own, int jid, ByteBuffer what) {
        try {
            return own != 0 || pad(jid) == null ? own : address(what);
        } catch (Throwable t) {
            return own;
        }
    }

    public static int nglfwGetGamepadState(int own, int jid, long state) {
        try {
            Pad pad = own != 0 ? null : pad(jid);
            if (pad == null) {
                return own;
            }
            ByteBuffer to = ((ByteBuffer) bytesAt.invoke(state, 40)).order(ByteOrder.nativeOrder());
            for (int i = 0; i < mapping.buttons.length; i++) {
                Part part = mapping.buttons[i];
                to.put(i, (byte) (part != null && part.pressed(pad) ? 1 : 0));
            }
            for (int i = 0; i < mapping.axes.length; i++) {
                Part part = mapping.axes[i];
                to.putFloat(16 + i * 4, part == null ? 0 : Math.max(-1, Math.min(1, part.at(pad))));
            }
            return 1;
        } catch (Throwable t) {
            return own;
        }
    }

    /** A mod brings mappings of its own, a line for each kind of controller. */
    public static int nglfwUpdateGamepadMappings(int own, long lines) {
        try {
            if (textAt == null) {
                textAt = handle(lwjgl("system.MemoryUtil").getMethod("memUTF8", long.class));
            }
            for (String line : ((String) textAt.invoke(lines)).split("[\\r\\n]+")) {
                if (line.regionMatches(true, 0, GUID + ",", 0, GUID.length() + 1)) {
                    mapping = new Mapping(line.substring(GUID.length() + 1));
                }
            }
        } catch (Throwable t) {
            // One that GLFW would not read either.
        }
        return own;
    }

    public static void glfwSetJoystickUserPointer(int jid, long pointer) {
        if (jid >= 0 && jid < PADS.length && PADS[jid] != null) {
            PADS[jid].user = pointer;
        }
    }

    public static long glfwGetJoystickUserPointer(long own, int jid) {
        return own == 0 && jid >= 0 && jid < PADS.length && PADS[jid] != null ? PADS[jid].user : own;
    }

    /** Who wants to hear of one that is plugged in or out. Those there are already are not news. */
    public static long nglfwSetJoystickCallback(long own, long wants) {
        try {
            if (wants != 0 && ready()) {
                settle();
            }
        } catch (Throwable t) {
            // Then there are none.
        }
        callback = wants;
        return own;
    }

    public static void glfwPollEvents() {
        try {
            if (works) {
                settle();
            }
        } catch (Throwable t) {
            works = false;
        }
    }

    public static void glfwWaitEvents() {
        glfwPollEvents();
    }

    public static void glfwWaitEventsTimeout(double seconds) {
        glfwPollEvents();
    }
}
