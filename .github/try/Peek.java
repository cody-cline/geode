import java.lang.instrument.Instrumentation;
import java.lang.reflect.*;
import java.util.*;

/** Temporary: says every two seconds what some static fields of some classes are, when it changes. */
public class Peek {
    public static void premain(String what, Instrumentation inst) {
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
