package geode.probe;

import java.net.ServerSocket;

/**
 * Listens for a moment, answers nobody, and ends.
 *
 * Not a part of the agent. Windows never asks whether a Java in a sandbox may
 * be reached from other computers, so Geode has the same Java do this outside
 * one, and Windows asks about that: see {@code firewall.rs}. Whatever stands
 * here runs with nothing around it, so it takes no argument, reads nothing and
 * loads nothing of anybody else's.
 */
public final class Listen {
    private Listen() {}

    public static void main(String[] args) throws Exception {
        try (ServerSocket listening = new ServerSocket(0)) {
            Thread.sleep(1000);
        }
    }
}
