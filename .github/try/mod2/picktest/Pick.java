package picktest;

import java.nio.file.*;
import net.fabricmc.api.ClientModInitializer;
import org.lwjgl.PointerBuffer;
import org.lwjgl.sdl.*;
import org.lwjgl.system.*;
import org.lwjgl.util.tinyfd.TinyFileDialogs;

/** Temporary: asks for files the way Iris, FancyMenu and Axiom do, and says what it got. */
public class Pick implements ClientModInitializer {
    public void onInitializeClient() {
        Thread t = new Thread(() -> {
            try {
                Thread.sleep(8000);
                if (Pick.class.getResource("/org/lwjgl/util/tinyfd/TinyFileDialogs.class") != null) Tiny.all(); else Sdl.all();
            } catch (Throwable e) { e.printStackTrace(); }
            System.out.println("picktest: over");
            try { controllers(); } catch (Throwable e) { e.printStackTrace(); }
        });
        t.setDaemon(true);
        t.start();
    }

    /** What Geode's own reader of controllers says, which the agent asks while a mod that looks for some finds none. */
    static void controllers() throws Exception {
        Class<?> plugged = Class.forName("geode.probe.Plugged", true, null);
        java.lang.reflect.Field pipe = plugged.getDeclaredField("pipe"), now = plugged.getDeclaredField("now");
        pipe.setAccessible(true); now.setAccessible(true);
        for (int i = 0; i < 40; i++, Thread.sleep(1000)) {
            if (pipe.get(null) == null) continue;
            // Three times, so that it goes on answering.
            StringBuilder all = new StringBuilder();
            for (int n = 0; n < 3; n++, Thread.sleep(1000)) {
                java.nio.ByteBuffer said = java.nio.ByteBuffer.wrap((byte[]) now.get(null));
                int there = 0;
                for (int at = 0; at < 4; at++) if (said.getInt(at * 16) != 0) there++;
                all.append(pipe.get(null) == null ? " gone" : " " + there);
            }
            System.out.println("picktest: controllers that Geode's reader says there are:" + all);
            return;
        }
        System.out.println("picktest: nobody asked Geode's reader of controllers, so the game has found one itself");
    }

    static void got(String how, String what) {
        StringBuilder all = new StringBuilder();
        for (String one : what == null || what.isEmpty() ? new String[0] : what.split("\\|")) {
            try { all.append(" says '").append(new String(Files.readAllBytes(Paths.get(one)))).append("'"); } catch (Exception e) { all.append(" ").append(e); }
            try { Files.write(Paths.get(one), "changed".getBytes()); all.append(" AND CAN BE CHANGED"); } catch (Exception e) { all.append(" and stays"); }
        }
        System.out.println("picktest: " + how + " " + what + all);
    }

    static void saved(String how, String to) throws Exception {
        System.out.println("picktest: " + how + " " + to);
        if (to == null) return;
        Files.write(Paths.get(to), "the first of it, ".getBytes());
        Thread.sleep(300);
        Files.write(Paths.get(to), "and the rest".getBytes(), StandardOpenOption.APPEND);
        System.out.println("picktest: written");
    }

    static class Tiny {
        static void all() throws Exception {
            String here = Paths.get("shaderpacks").toAbsolutePath() + java.io.File.separator;
            try (MemoryStack stack = MemoryStack.stackPush()) {
                PointerBuffer kinds = stack.mallocPointer(2);
                kinds.put(stack.UTF8("*.txt")).put(stack.UTF8("*.json")).flip();
                got("one", TinyFileDialogs.tinyfd_openFileDialog("Import \u00e4 file", here, kinds, "Settings (.txt)", false));
                Thread.sleep(500);
                got("many", TinyFileDialogs.tinyfd_openFileDialog(stack.UTF8("Import"), null, null, null, true));
                Thread.sleep(500);
                got("none", TinyFileDialogs.tinyfd_openFileDialog("Import", "", null, null, false));
                Thread.sleep(500);
                saved("save", TinyFileDialogs.tinyfd_saveFileDialog("Export", here + "BSL.txt", kinds, "Settings (.txt)"));
                saved("folder", TinyFileDialogs.tinyfd_selectFolderDialog("Folder", here));
            }
        }
    }

    static class Sdl {
        static String names(long list) {
            if (list == 0) return "AN ERROR";
            StringBuilder all = new StringBuilder();
            for (long at = list; MemoryUtil.memGetAddress(at) != 0; at += 8) all.append(all.length() > 0 ? "|" : "").append(MemoryUtil.memUTF8(MemoryUtil.memGetAddress(at)));
            return all.length() == 0 ? null : all.toString();
        }

        interface Asks { void ask(SDL_DialogFileCallbackI back); }

        static String wait(Asks how) throws Exception {
            java.util.concurrent.CompletableFuture<String> done = new java.util.concurrent.CompletableFuture<>();
            how.ask((data, list, filter) -> done.complete(data + " " + filter + " " + names(list)));
            String all = done.get();
            System.out.println("picktest: called with " + all);
            String[] parts = all.split(" ", 3);
            Thread.sleep(500);
            return parts[2].equals("null") ? null : parts[2];
        }

        static void all() throws Exception {
            String here = Paths.get("shaderpacks").toAbsolutePath() + java.io.File.separator;
            try (MemoryStack stack = MemoryStack.stackPush()) {
                SDL_DialogFileFilter.Buffer kinds = SDL_DialogFileFilter.calloc(2, stack);
                kinds.get(0).name(stack.UTF8("Settings")).pattern(stack.UTF8("txt;json"));
                kinds.get(1).name(stack.UTF8("Pictures")).pattern(stack.UTF8("png"));
                got("one", wait(back -> SDLDialog.SDL_ShowOpenFileDialog(back, 7, 0, kinds, here, false)));
                got("many", wait(back -> SDLDialog.SDL_ShowOpenFileDialog(back, 8, 0, null, (CharSequence) null, true)));
                got("none", wait(back -> {
                    int all = SDLProperties.SDL_CreateProperties();
                    SDLProperties.SDL_SetStringProperty(all, SDLDialog.SDL_PROP_FILE_DIALOG_TITLE_STRING, "Import");
                    SDLDialog.SDL_ShowFileDialogWithProperties(SDLDialog.SDL_FILEDIALOG_OPENFILE, back, 9, all);
                    SDLProperties.SDL_DestroyProperties(all);
                }));
                saved("save", wait(back -> {
                    int all = SDLProperties.SDL_CreateProperties();
                    SDLProperties.SDL_SetStringProperty(all, SDLDialog.SDL_PROP_FILE_DIALOG_TITLE_STRING, "Export");
                    SDLProperties.SDL_SetStringProperty(all, SDLDialog.SDL_PROP_FILE_DIALOG_LOCATION_STRING, here + "BSL.txt");
                    SDLProperties.SDL_SetPointerProperty(all, SDLDialog.SDL_PROP_FILE_DIALOG_FILTERS_POINTER, kinds.address());
                    SDLProperties.SDL_SetNumberProperty(all, SDLDialog.SDL_PROP_FILE_DIALOG_NFILTERS_NUMBER, 2);
                    SDLDialog.SDL_ShowFileDialogWithProperties(SDLDialog.SDL_FILEDIALOG_SAVEFILE, back, 10, all);
                    SDLProperties.SDL_DestroyProperties(all);
                }));
                saved("folder", wait(back -> SDLDialog.SDL_ShowOpenFolderDialog(back, 11, 0, here, false)));
            }
        }
    }
}
