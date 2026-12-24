import org.lwjgl.input.*;

/** Temporary: what LWJGL 2 has of controllers, which is what 1.12.2 and older run on. */
public class Old {
    public static void main(String[] a) throws Exception {
        try { Controllers.create(); } catch (Throwable t) { System.out.println("old: could not " + t); }
        System.out.println("old: RESULT " + Controllers.getControllerCount());
        for (int i = 0; i < Controllers.getControllerCount(); i++) {
            Controller c = Controllers.getController(i);
            float low = 9, high = -9; int pressed = 0;
            for (int n = 0; n < 60; n++) {
                c.poll();
                for (int x = 0; x < c.getAxisCount(); x++) { low = Math.min(low, c.getAxisValue(x)); high = Math.max(high, c.getAxisValue(x)); }
                for (int x = 0; x < c.getButtonCount(); x++) if (c.isButtonPressed(x)) pressed++;
                Thread.sleep(30);
            }
            System.out.println("old: " + c.getName() + " buttons " + c.getButtonCount() + " pressed " + pressed + " axes " + c.getAxisCount() + " from " + low + " to " + high);
        }
        System.exit(0);
    }
}
