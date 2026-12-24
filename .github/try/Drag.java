import java.awt.*;
import java.awt.datatransfer.*;
import java.awt.event.*;
import java.io.File;
import java.util.*;
import javax.swing.*;

/** Temporary: Drag <x> <y> <file>...: drags files onto that spot of the screen with the mouse. */
public class Drag {
    public static void main(String[] args) throws Exception {
        java.util.List<File> files = new ArrayList<>();
        for (int i = 2; i < args.length; i++) files.add(new File(args[i]));
        final JFrame frame = new JFrame("drag");
        final JLabel label = new JLabel("FILES", SwingConstants.CENTER);
        label.setTransferHandler(new TransferHandler() {
            public int getSourceActions(JComponent c) { return COPY; }
            protected Transferable createTransferable(JComponent c) {
                return new Transferable() {
                    public DataFlavor[] getTransferDataFlavors() { return new DataFlavor[] {DataFlavor.javaFileListFlavor}; }
                    public boolean isDataFlavorSupported(DataFlavor f) { return f.equals(DataFlavor.javaFileListFlavor); }
                    public Object getTransferData(DataFlavor f) { return files; }
                };
            }
            protected void exportDone(JComponent c, Transferable t, int action) {
                System.out.println("dropped, action " + action);
            }
        });
        label.addMouseMotionListener(new MouseMotionAdapter() {
            boolean going;
            public void mouseDragged(MouseEvent e) {
                if (!going) { going = true; label.getTransferHandler().exportAsDrag(label, e, TransferHandler.COPY); }
            }
        });
        SwingUtilities.invokeAndWait(() -> {
            frame.setUndecorated(true); frame.setAlwaysOnTop(true); frame.add(label);
            frame.setBounds(20, 60, 120, 60); frame.setVisible(true);
        });
        Thread.sleep(1500);
        Robot robot = new Robot(); robot.setAutoDelay(30);
        Point at = label.getLocationOnScreen(); int x = at.x + 50, y = at.y + 30, toX = Integer.parseInt(args[0]), toY = Integer.parseInt(args[1]);
        robot.mouseMove(x, y); robot.mousePress(InputEvent.BUTTON1_DOWN_MASK); Thread.sleep(300);
        for (int i = 1; i <= 40; i++) robot.mouseMove(x + (toX - x) * i / 40, y + (toY - y) * i / 40);
        for (int i = 0; i < 6; i++) { robot.mouseMove(toX + i % 2 * 3, toY); Thread.sleep(80); }
        robot.mouseRelease(InputEvent.BUTTON1_DOWN_MASK); Thread.sleep(1500);
        System.exit(0);
    }
}
