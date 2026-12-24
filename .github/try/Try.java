import java.nio.*;
import java.util.*;
import javax.sound.sampled.*;
import org.lwjgl.openal.*;
import org.lwjgl.glfw.*;
import org.lwjgl.sdl.*;

/** Temporary: what a mod does with a microphone and a controller. */
public class Try {
    public static void main(String[] args) throws Exception {
        if (Boolean.getBoolean("window")) window();
        for (String what : args) {
            try {
                switch (what) {
                    case "tone": tone(); break;
                    case "openal": openal(); break;
                    case "javax": javax(); break;
                    case "glfw": glfw(); break;
                    case "sdl": sdl(); break;
                    case "av": av(); break;
                    case "hid": hid(); break;
                    case "xinput": xinput(); break;
                    default: System.out.println("what is " + what);
                }
            } catch (Throwable t) {
                System.out.println(what + ": FAILED " + t);
                t.printStackTrace(System.out);
            }
        }
        System.out.flush();
        System.exit(0);
    }

    static long window;

    /** Some of Windows tells only the program in front what a controller does. */
    static void window() throws Exception {
        GLFW.glfwInit();
        GLFW.glfwWindowHint(GLFW.GLFW_CLIENT_API, GLFW.GLFW_NO_API);
        window = GLFW.glfwCreateWindow(640, 480, "try", 0, 0);
        GLFW.glfwSetWindowPos(window, 100, 100);
        GLFW.glfwShowWindow(window);
        GLFW.glfwFocusWindow(window);
        System.out.println("window: up");
        for (int i = 0; i < 50 && !(i > 20 && focused()); i++) rest();
        System.out.println("window: in front " + focused());
    }

    static boolean focused() {
        return window != 0 && GLFW.glfwGetWindowAttrib(window, GLFW.GLFW_FOCUSED) != 0;
    }

    static void rest() throws Exception {
        if (window != 0) GLFW.glfwPollEvents();
        Thread.sleep(100);
    }

    static Mixer.Info mixer(String name, boolean plays) {
        for (Mixer.Info m : AudioSystem.getMixerInfo()) {
            Mixer one = AudioSystem.getMixer(m);
            if (m.getName().equals(name) && (plays ? one.getSourceLineInfo() : one.getTargetLineInfo()).length > 0) return m;
        }
        return null;
    }

    static void tone() throws Exception {
        AudioFormat f = new AudioFormat(48000, 16, 2, true, false);
        SourceDataLine line = AudioSystem.getSourceDataLine(f, mixer(System.getProperty("play"), true));
        line.open(f);
        line.start();
        System.out.println("tone: playing");
        byte[] b = new byte[48000 * 4 / 10];
        for (long n = 0; ; ) {
            for (int i = 0; i < b.length; i += 4, n++) {
                short s = (short) (12000 * Math.sin(2 * Math.PI * 440 * n / 48000));
                b[i] = b[i + 2] = (byte) s;
                b[i + 1] = b[i + 3] = (byte) (s >> 8);
            }
            line.write(b, 0, b.length);
        }
    }

    static void openal() throws Exception {
        System.out.println("openal: devices " + ALUtil.getStringList(0, ALC11.ALC_CAPTURE_DEVICE_SPECIFIER)
                + ", default " + ALC10.alcGetString(0, ALC11.ALC_CAPTURE_DEFAULT_DEVICE_SPECIFIER));
        long d = ALC11.alcCaptureOpenDevice(System.getProperty("hear"), 48000, EXTFloat32.AL_FORMAT_MONO_FLOAT32, 960);
        if (d == 0) {
            System.out.println("openal: RESULT could not open, error " + ALC10.alcGetError(0));
            return;
        }
        System.out.println("openal: opened " + ALC10.alcGetString(d, ALC11.ALC_CAPTURE_DEVICE_SPECIFIER));
        ALC11.alcCaptureStart(d);
        System.out.println("openal: start error " + ALC10.alcGetError(d));
        float peak = 0;
        long got = 0;
        long end = System.currentTimeMillis() + 3000;
        float[] b = new float[960];
        while (System.currentTimeMillis() < end) {
            while (ALC10.alcGetInteger(d, ALC11.ALC_CAPTURE_SAMPLES) >= b.length) {
                ALC11.alcCaptureSamples(d, b, b.length);
                got += b.length;
                for (float v : b) peak = Math.max(peak, Math.abs(v));
            }
            Thread.sleep(5);
        }
        System.out.println("openal: RESULT samples " + got + " peak " + peak);
        ALC11.alcCaptureCloseDevice(d);
    }

    /** What macOS says of the microphone, the way Simple Voice Chat asks: 0 nobody was asked, 1 may not, 2 no, 3 yes. */
    static void av() throws Exception {
        org.lwjgl.system.macosx.MacOSXLibrary.create("/System/Library/Frameworks/AVFoundation.framework/AVFoundation");
        long send = org.lwjgl.system.macosx.ObjCRuntime.getLibrary().getFunctionAddress("objc_msgSend");
        long text = org.lwjgl.system.JNI.invokePPPP(org.lwjgl.system.macosx.ObjCRuntime.objc_getClass("NSString"),
                org.lwjgl.system.macosx.ObjCRuntime.sel_getUid("stringWithUTF8String:"), org.lwjgl.system.MemoryUtil.memAddress(org.lwjgl.system.MemoryUtil.memUTF8("soun")), send);
        for (int i = 0; i < 3; i++) {
            System.out.println("av: RESULT " + org.lwjgl.system.JNI.invokePPPP(org.lwjgl.system.macosx.ObjCRuntime.objc_getClass("AVCaptureDevice"),
                    org.lwjgl.system.macosx.ObjCRuntime.sel_getUid("authorizationStatusForMediaType:"), text, send));
            Thread.sleep(300);
        }
    }

    static void javax() throws Exception {
        for (Mixer.Info m : AudioSystem.getMixerInfo()) {
            System.out.println("javax: mixer " + m.getName() + ", inputs " + AudioSystem.getMixer(m).getTargetLineInfo().length);
        }
        AudioFormat f = new AudioFormat(48000, 16, 1, true, false);
        TargetDataLine line = AudioSystem.getTargetDataLine(f, mixer(System.getProperty("hear"), false));
        line.open(f);
        line.start();
        byte[] b = new byte[1920];
        int peak = 0;
        long got = 0;
        long end = System.currentTimeMillis() + 3000;
        while (System.currentTimeMillis() < end) {
            if (line.available() < b.length) {
                Thread.sleep(5);
                continue;
            }
            int n = line.read(b, 0, b.length);
            got += n / 2;
            for (int i = 0; i < n; i += 2) peak = Math.max(peak, Math.abs((short) (b[i] & 255 | b[i + 1] << 8)));
        }
        System.out.println("javax: RESULT samples " + got + " peak " + peak);
    }

    static void glfw() throws Exception {
        GLFW.glfwSetErrorCallback(GLFWErrorCallback.createPrint(System.out));
        System.out.println("glfw: init " + GLFW.glfwInit() + " " + GLFW.glfwGetVersionString());
        // It looks for them once it has been asked, and hears of new ones by its events.
        for (int i = 0; i < 30; i++) {
            GLFW.glfwPollEvents();
            GLFW.glfwJoystickPresent(0);
            Thread.sleep(100);
        }
        System.out.println("glfw: in front " + focused());
        int found = 0;
        for (int id = 0; id < 16; id++) {
            if (!GLFW.glfwJoystickPresent(id)) continue;
            int changes = 0;
            float low = 1, high = -1;
            byte last = -1;
            for (int i = 0; i < 60; i++) {
                GLFW.glfwPollEvents();
                byte now = 0;
                ByteBuffer all = GLFW.glfwGetJoystickButtons(id);
                for (int n = 0; all != null && n < all.limit(); n++) now |= all.get(n);
                if (now != last) changes++;
                last = now;
                FloatBuffer moves = GLFW.glfwGetJoystickAxes(id);
                if (moves != null && moves.limit() > 0) { low = Math.min(low, moves.get(0)); high = Math.max(high, moves.get(0)); }
                Thread.sleep(50);
            }
            System.out.println("glfw: pad " + id + " pressed or let go " + changes + " times, moved " + low + " to " + high);
            found++;
            StringBuilder s = new StringBuilder("glfw: pad " + id + " " + GLFW.glfwGetJoystickName(id)
                    + " guid " + GLFW.glfwGetJoystickGUID(id) + " gamepad " + GLFW.glfwJoystickIsGamepad(id) + " pressed");
            ByteBuffer b = GLFW.glfwGetJoystickButtons(id);
            for (int i = 0; b != null && i < b.limit(); i++) if (b.get(i) != 0) s.append(' ').append(i);
            s.append(" axes");
            FloatBuffer a = GLFW.glfwGetJoystickAxes(id);
            for (int i = 0; a != null && i < a.limit(); i++) s.append(String.format(Locale.ROOT, " %.2f", a.get(i)));
            System.out.println(s);
        }
        System.out.println("glfw: RESULT " + found);
    }

    static void sdl() throws Exception {
        String hints = System.getProperty("hints", "");
        for (String h : hints.split(",")) if (!h.isEmpty()) SDLHints.SDL_SetHint(h.split(":")[0], h.split(":")[1]);
        SDLHints.SDL_SetHint("SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
        System.out.println("sdl: init " + SDLInit.SDL_Init(SDLInit.SDL_INIT_JOYSTICK | SDLInit.SDL_INIT_GAMEPAD) + " "
                + SDLError.SDL_GetError() + " version " + SDLVersion.SDL_GetVersion());
        List<Long> open = new ArrayList<>();
        Map<Integer, Long> pads = new LinkedHashMap<>();
        for (int i = 0; i < 30; i++) {
            SDLGamepad.SDL_UpdateGamepads();
            IntBuffer ids = SDLJoystick.SDL_GetJoysticks();
            for (int n = 0; ids != null && n < ids.limit(); n++) {
                int id = ids.get(n);
                if (!pads.containsKey(id)) pads.put(id, SDLJoystick.SDL_OpenJoystick(id));
            }
            rest();
        }
        System.out.println("sdl: in front " + focused());
        for (Map.Entry<Integer, Long> e : pads.entrySet()) {
            int id = e.getKey();
            long j = e.getValue();
            StringBuilder s = new StringBuilder("sdl: pad " + id + " " + SDLJoystick.SDL_GetJoystickNameForID(id)
                    + " path " + SDLJoystick.SDL_GetJoystickPathForID(id)
                    + " gamepad " + SDLGamepad.SDL_IsGamepad(id) + " opened " + (j != 0));
            if (j == 0) {
                s.append(' ').append(SDLError.SDL_GetError());
            } else {
                int changes = 0, low = 32767, high = -32768;
                boolean last = false;
                for (int i = 0; i < 60; i++) {
                    if (window != 0) GLFW.glfwPollEvents();
                    SDLGamepad.SDL_UpdateGamepads();
                    boolean now = false;
                    for (int n = 0; n < SDLJoystick.SDL_GetNumJoystickButtons(j); n++) now |= SDLJoystick.SDL_GetJoystickButton(j, n);
                    if (now != last) changes++;
                    last = now;
                    low = Math.min(low, SDLJoystick.SDL_GetJoystickAxis(j, 0));
                    high = Math.max(high, SDLJoystick.SDL_GetJoystickAxis(j, 0));
                    Thread.sleep(50);
                }
                s.append(" PRESSED OR LET GO " + changes + " times, MOVED " + low + " to " + high + " pressed");
                for (int i = 0; i < SDLJoystick.SDL_GetNumJoystickButtons(j); i++) if (SDLJoystick.SDL_GetJoystickButton(j, i)) s.append(' ').append(i);
                s.append(" axes");
                for (int i = 0; i < SDLJoystick.SDL_GetNumJoystickAxes(j); i++) s.append(' ').append(SDLJoystick.SDL_GetJoystickAxis(j, i));
                s.append(" type " + SDLGamepad.SDL_GetGamepadTypeForID(id)).append(" rumble ").append(SDLJoystick.SDL_RumbleJoystick(j, (short) 1000, (short) 1000, 100));
            }
            System.out.println(s);
        }
        System.out.println("sdl: RESULT " + pads.size());
    }

    static void hid() throws Exception {
        System.out.println("hid: init " + SDLHIDAPI.SDL_hid_init());
        SDL_hid_device_info one = SDLHIDAPI.SDL_hid_enumerate((short) 0, (short) 0);
        int found = 0;
        for (; one != null; one = one.next()) {
            found++;
            String path = one.pathString();
            long d = SDLHIDAPI.SDL_hid_open_path(path);
            System.out.println(String.format("hid: %04x:%04x usage %x/%x %s %s", one.vendor_id(), one.product_id(),
                    one.usage_page(), one.usage(), path, d != 0 ? "OPENED" : "refused: " + SDLError.SDL_GetError()));
        }
        System.out.println("hid: RESULT " + found + " " + SDLError.SDL_GetError());
        for (String path : System.getProperty("paths", "").split(";")) {
            if (path.isEmpty()) continue;
            long d = SDLHIDAPI.SDL_hid_open_path(path);
            System.out.println("hid: by its path " + path + " " + (d != 0 ? "OPENED" : "refused: " + SDLError.SDL_GetError()));
        }
    }

    /** What GLFW asks, over time. */
    static void xinput() throws Exception {
        org.lwjgl.system.SharedLibrary x = org.lwjgl.system.Library.loadNative(Try.class, "", "xinput1_4");
        long capabilities = x.getFunctionAddress("XInputGetCapabilities"), state = x.getFunctionAddress("XInputGetState");
        ByteBuffer b = org.lwjgl.system.MemoryUtil.memCalloc(64);
        long at = org.lwjgl.system.MemoryUtil.memAddress(b), start = System.nanoTime();
        String last = "";
        while (System.nanoTime() - start < Long.getLong("long", 6) * 1_000_000_000L) {
            StringBuilder s = new StringBuilder();
            for (int i = 0; i < 4; i++) {
                int c = org.lwjgl.system.JNI.callPI(i, 0, at, capabilities);
                int g = org.lwjgl.system.JNI.callPI(i, at, state);
                s.append(" [").append(c).append(' ').append(g).append(g == 0 ? " buttons " + Integer.toHexString(b.getShort(4)) + " x " + b.getShort(8) : "").append(']');
            }
            if (!last.equals(last = s.toString())) System.out.println("xinput: " + (System.nanoTime() - start) / 1_000_000 + " ms" + s);
            rest();
        }
        System.out.println("xinput: RESULT in front " + focused());
    }
}
