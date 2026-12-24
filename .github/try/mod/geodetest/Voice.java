package geodetest;

import de.maxhenkel.voicechat.api.VoicechatPlugin;
import de.maxhenkel.voicechat.api.events.*;
import java.util.*;

/** Temporary: says once a second how loud what a voice chat heard was. Keeps nothing. */
public class Voice implements VoicechatPlugin {
    private final Map<String, int[]> seen = new TreeMap<>();

    public String getPluginId() { return "geodetest"; }

    public void registerEvents(EventRegistration to) {
        to.registerEvent(ClientSoundEvent.class, e -> add("mic", e.getRawAudio()));
        to.registerEvent(ClientReceiveSoundEvent.EntitySound.class, e -> add("from " + e.getEntityId(), e.getRawAudio()));
        to.registerEvent(ClientVoicechatConnectionEvent.class, e -> System.out.println("geodetest: connected " + e.isConnected()));
        Thread t = new Thread(() -> {
            while (true) {
                try { Thread.sleep(1000); } catch (InterruptedException e) { return; }
                synchronized (seen) {
                    seen.forEach((what, n) -> System.out.println("geodetest: " + what + " packets " + n[0] + " loudest " + n[1]));
                    seen.clear();
                }
            }
        });
        t.setDaemon(true);
        t.start();
    }

    private void add(String what, short[] sound) {
        if (sound == null) return;
        int loudest = 0;
        for (short s : sound) loudest = Math.max(loudest, Math.abs(s));
        synchronized (seen) {
            int[] n = seen.computeIfAbsent(what, k -> new int[2]);
            n[0]++;
            n[1] = Math.max(n[1], loudest);
        }
    }
}
