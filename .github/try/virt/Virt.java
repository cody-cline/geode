import com.sun.jna.*;
import java.lang.reflect.*;

/** Temporary: whether an SDL has the joystick that is not there, and lets it be moved and rumbled. */
public class Virt {
    static NativeLibrary sdl;
    static Object call(Class<?> gives, String name, Object... with) { return sdl.getFunction(name).invoke(gives, with); }
    static String error() { return "" + call(String.class, "SDL_GetError"); }
    public static void main(String[] args) throws Exception {
        for (String path : args) {
            System.out.println("== " + path);
            sdl = NativeLibrary.getInstance(new java.io.File(path).getAbsolutePath());
            int version = (Integer) call(Integer.class, "SDL_GetVersion");
            System.out.println("version " + version / 1000000 + "." + version / 1000 % 1000 + "." + version % 1000);
            call(Byte.class, "SDL_SetHint", "SDL_JOYSTICK_ALLOW_BACKGROUND_EVENTS", "1");
            System.out.println("init " + call(Byte.class, "SDL_Init", 0x2200) + " " + error() + ", was " + Integer.toHexString((Integer) call(Integer.class, "SDL_WasInit", 0)));
            IntByReferenceLike count = new IntByReferenceLike();
            call(Pointer.class, "SDL_GetJoysticks", count.at); System.out.println("joysticks before " + count.at.getInt(0));
            Memory desc = new Memory(136); desc.clear();
            desc.setInt(0, 136); desc.setShort(4, (short) 1); desc.setShort(8, (short) 0x54c); desc.setShort(10, (short) 0x5c4);
            desc.setShort(12, (short) 6); desc.setShort(14, (short) 15);
            desc.setInt(28, 0x7fff); desc.setInt(32, 0x3f);
            Memory name = new Memory(40); name.setString(0, "Wireless Controller"); desc.setPointer(40, name);
            CallbackProxy rumble = (CallbackProxy) Proxy.newProxyInstance(Virt.class.getClassLoader(), new Class<?>[] {CallbackProxy.class}, (proxy, method, with) -> {
                switch (method.getName()) {
                    case "getParameterTypes": return new Class<?>[] {Pointer.class, short.class, short.class};
                    case "getReturnType": return byte.class;
                    case "callback": Object[] of = (Object[]) with[0]; System.out.println("rumble " + (((Short) of[1]) & 0xffff) + " " + (((Short) of[2]) & 0xffff) + " on " + Thread.currentThread().getName()); return (byte) 1;
                    case "hashCode": return 1; case "equals": return proxy == with[0]; default: return "rumble";
                }
            });
            desc.setPointer(88, CallbackReference.getFunctionPointer(rumble));
            int id = (Integer) call(Integer.class, "SDL_AttachVirtualJoystick", desc);
            System.out.println("attached " + id + " " + error());
            if (id == 0) continue;
            Pointer stick = (Pointer) call(Pointer.class, "SDL_OpenJoystick", id);
            call(Void.class, "SDL_UpdateJoysticks");
            Pointer pads = (Pointer) call(Pointer.class, "SDL_GetGamepads", count.at);
            System.out.println("gamepads " + count.at.getInt(0) + " first " + (count.at.getInt(0) > 0 ? pads.getInt(0) : 0));
            Pointer pad = (Pointer) call(Pointer.class, "SDL_OpenGamepad", id);
            System.out.println("called " + call(String.class, "SDL_GetGamepadName", pad) + ", type " + call(Integer.class, "SDL_GetGamepadType", pad) + ", map " + call(String.class, "SDL_GetGamepadMapping", pad));
            System.out.println("set " + call(Byte.class, "SDL_SetJoystickVirtualAxis", stick, 0, (short) 20000) + call(Byte.class, "SDL_SetJoystickVirtualAxis", stick, 5, (short) 32767) + call(Byte.class, "SDL_SetJoystickVirtualButton", stick, 0, (byte) 1) + call(Byte.class, "SDL_SetJoystickVirtualButton", stick, 11, (byte) 1));
            call(Void.class, "SDL_UpdateJoysticks");
            System.out.println("left x " + call(Short.class, "SDL_GetGamepadAxis", pad, 0) + ", right trigger " + call(Short.class, "SDL_GetGamepadAxis", pad, 5) + ", south " + call(Byte.class, "SDL_GetGamepadButton", pad, 0) + ", east " + call(Byte.class, "SDL_GetGamepadButton", pad, 1) + ", up " + call(Byte.class, "SDL_GetGamepadButton", pad, 11));
            System.out.println("asked to rumble " + call(Byte.class, "SDL_RumbleGamepad", pad, (short) 40000, (short) 100, 500) + " " + error());
            System.out.println("detached " + call(Byte.class, "SDL_DetachVirtualJoystick", id));
            call(Pointer.class, "SDL_GetJoysticks", count.at); System.out.println("joysticks after " + count.at.getInt(0));
            call(Void.class, "SDL_Quit");
        }
    }
    static class IntByReferenceLike { Memory at = new Memory(4); }
}
