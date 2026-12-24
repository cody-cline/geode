import java.lang.instrument.Instrumentation;
import java.lang.reflect.*;
import java.util.*;

/** Temporary: says every two seconds what some static fields of some classes are, when it changes. */
public class Peek {
    /** fps:<seconds>: every so often, how many frames a second there were, and how much memory. */
    static void frames(int every, Instrumentation inst) {
        Thread t = new Thread("frames") {
            public void run() {
                Field fps = null;
                List<Integer> seen = new ArrayList<>();
                while (true) {
                    try { Thread.sleep(1000); } catch (InterruptedException e) { return; }
                    if (fps == null) for (Class<?> c : inst.getAllLoadedClasses()) {
                        String n = c.getName();
                        if (!n.equals("net.minecraft.client.Minecraft") && !n.equals("net.minecraft.class_310")) continue;
                        for (Field f : c.getDeclaredFields())
                            if (f.getType() == int.class && (f.getModifiers() & (Modifier.STATIC | Modifier.FINAL)) == Modifier.STATIC) {
                                f.setAccessible(true); fps = f; System.out.println("frames: from " + f);
                                for (Method m : c.getDeclaredMethods())
                                    if (m.getReturnType() == c && m.getParameterCount() == 0 && Modifier.isStatic(m.getModifiers())) try {
                                        m.setAccessible(true); Object game = m.invoke(null);
                                        ((java.util.concurrent.Executor) game).execute(() -> { try {
                                            Method get = c.getClassLoader().loadClass("org.lwjgl.opengl.GL11").getMethod("glGetString", int.class);
                                            System.out.println("frames: drawn by " + get.invoke(null, 0x1F01) + ", " + get.invoke(null, 0x1F02));
                                        } catch (Throwable e) { System.out.println("frames: drawn by nobody knows: " + e); } });
                                    } catch (Throwable e) { System.out.println("frames: " + e); }
                            }
                    }
                    try { if (fps != null) seen.add(fps.getInt(null)); } catch (Throwable e) { }
                    if (seen.size() < every) continue;
                    Collections.sort(seen);
                    java.lang.management.MemoryUsage heap = java.lang.management.ManagementFactory.getMemoryMXBean().getHeapMemoryUsage();
                    long spent = 0, runs = 0;
                    for (java.lang.management.GarbageCollectorMXBean g : java.lang.management.ManagementFactory.getGarbageCollectorMXBeans()) { spent += g.getCollectionTime(); runs += g.getCollectionCount(); }
                    double load = ((com.sun.management.OperatingSystemMXBean) java.lang.management.ManagementFactory.getOperatingSystemMXBean()).getProcessCpuLoad();
                    System.out.printf("frames: half above %d, worst tenth %d, best %d | heap %d MB | gc %d in %d ms | cpu %.2f | threads %d%n", seen.get(seen.size() / 2), seen.get(seen.size() / 10), seen.get(seen.size() - 1), heap.getUsed() >> 20, runs, spent, load, Thread.activeCount());
                    seen.clear();
                }
            }
        };
        t.setDaemon(true);
        t.start();
    }

    public static void premain(String what, Instrumentation inst) {
        if (what.startsWith("fps:")) { frames(Integer.parseInt(what.substring(4)), inst); return; }
        Thread t = new Thread("peek") {
            public void run() {
                Map<String, String> last = new HashMap<>();
                while (true) {
                    try { Thread.sleep(500); } catch (InterruptedException e) { return; }
                    for (Class<?> c : inst.getAllLoadedClasses()) {
                        for (String one : what.split(";")) {
                            String[] of = one.split("#");
                            if (!c.getName().equals(of[0])) continue;
                            StringBuilder s = new StringBuilder("peek: " + c.getSimpleName());
                            for (String f : of[1].split(",")) {
                                try {
                                    Field x = c.getDeclaredField(f); x.setAccessible(true); Object v = x.get(null);
                                    s.append(' ').append(f).append('=').append(v instanceof float[] ? Arrays.toString((float[]) v) : v instanceof boolean[] ? Arrays.toString((boolean[]) v) : String.valueOf(v));
                                } catch (Throwable e) { s.append(' ').append(f).append('?').append(e); }
                            }
                            if (!s.toString().equals(last.put(one, s.toString()))) System.out.println(s);
                        }
                    }
                }
            }
        };
        t.setDaemon(true);
        t.start();
    }
}
