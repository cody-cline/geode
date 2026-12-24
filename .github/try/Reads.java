import java.nio.*;
import java.util.*;
import org.lwjgl.glfw.*;

/** Temporary: everything GLFW says of a controller while each of its controls is used in turn. */
public class Reads {
    public static void main(String[] a) throws Exception {
        long from = System.nanoTime();
        GLFWErrorCallback.createPrint(System.out).set();
        System.out.println("reads: " + org.lwjgl.Version.getVersion() + " init " + GLFW.glfwInit() + " " + GLFW.glfwGetVersionString());
        GLFW.glfwWindowHint(GLFW.GLFW_CLIENT_API, GLFW.GLFW_NO_API);
        long w = GLFW.glfwCreateWindow(640, 480, "try", 0, 0);
        GLFW.glfwSetWindowPos(w, 100, 100);
        GLFW.glfwShowWindow(w);
        GLFW.glfwFocusWindow(w);
        GLFWJoystickCallback heard = GLFWJoystickCallback.create((id, event) -> System.out.println(String.format("reads: at %.1f s heard of %d: %s, there %b",
                (System.nanoTime() - from) / 1e9, id, event == GLFW.GLFW_CONNECTED ? "in" : "out", GLFW.glfwJoystickPresent(id))));
        long asked = System.nanoTime();
        GLFW.glfwSetJoystickCallback(heard);
        StringBuilder there = new StringBuilder();
        for (int id = 0; id < 16; id++) if (GLFW.glfwJoystickPresent(id)) there.append(id).append(' ').append(GLFW.glfwGetJoystickName(id)).append(" / ")
                .append(GLFW.glfwGetJoystickGUID(id)).append(" / ").append(GLFW.glfwJoystickIsGamepad(id)).append(" / ").append(GLFW.glfwGetGamepadName(id)).append("; ");
        System.out.println(String.format("reads: at once, in %.0f ms: %s", (System.nanoTime() - asked) / 1e6, there));
        GLFWGamepadState s = GLFWGamepadState.create();
        Set<String> all = new LinkedHashSet<>();
        String last = "";
        long since = 0, spent = 0, reads = 0;
        long till = System.nanoTime() + Integer.parseInt(a[0]) * 1_000_000_000L;
        while (System.nanoTime() < till) {
            GLFW.glfwPollEvents();
            for (int id = 0; id < 16; id++) {
                long t = System.nanoTime();
                if (!GLFW.glfwJoystickPresent(id) || !GLFW.glfwJoystickIsGamepad(id) || !GLFW.glfwGetGamepadState(id, s)) continue;
                spent += System.nanoTime() - t; reads++;
                StringBuilder now = new StringBuilder();
                String[] names = "A B X Y LB RB BACK START GUIDE L3 R3 UP RIGHT DOWN LEFT".split(" ");
                for (int i = 0; i < 15; i++) if (s.buttons(i) != 0) now.append(names[i]).append(' ');
                String[] axes = "lx ly rx ry lt rt".split(" ");
                for (int i = 0; i < 6; i++) if (Math.abs(s.axes(i) - (i < 4 ? 0 : -1)) > 0.02) now.append(axes[i]).append(String.format(Locale.ROOT, "=%.2f ", s.axes(i)));
                String it = now.toString();
                if (!it.equals(last)) { last = it; since = System.nanoTime(); }
                else if (since != 0 && System.nanoTime() - since > 150_000_000L) { all.add(it.isEmpty() ? "nothing" : it.trim()); since = 0; }
                break;
            }
            Thread.sleep(8);
        }
        System.out.println("reads: in front " + (GLFW.glfwGetWindowAttrib(w, GLFW.GLFW_FOCUSED) != 0) + ", " + reads + " reads, " + (reads == 0 ? 0 : spent / reads / 1000) + " us each");
        List<String> sorted = new ArrayList<>(all);
        Collections.sort(sorted);
        System.out.println("reads: RESULT " + sorted.size() + " " + sorted);
        System.out.flush();
        System.exit(0);
    }
}
