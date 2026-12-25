package geode.probe;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.lang.instrument.ClassFileTransformer;
import java.lang.instrument.Instrumentation;
import java.lang.reflect.Method;
import java.net.DatagramSocket;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.security.ProtectionDomain;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collection;
import java.util.HashMap;
import java.util.HashSet;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.jar.JarFile;
import java.util.regex.Pattern;

import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassVisitor;
import org.objectweb.asm.ClassWriter;
import org.objectweb.asm.Label;
import org.objectweb.asm.MethodVisitor;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.Type;

/**
 * Reads a Minecraft server's real command tree, from inside the server.
 *
 * A server sends every joining client the whole Brigadier tree, which is the
 * only complete account of what commands exist — mods and plugins register into
 * the same dispatcher as vanilla, and nothing in a mod jar declares them. But
 * that packet only exists in the PLAY state, so receiving it means joining the
 * world as a visible player. This reads the same tree from the dispatcher
 * directly, with nobody joining.
 *
 * <p>Brigadier is the hook point because it is not Mojang's obfuscated code: the
 * server ships it as a plain library ({@code com.mojang:brigadier}), so
 * {@code com.mojang.brigadier.CommandDispatcher} has that name on vanilla,
 * Paper, Forge, Fabric and Velocity alike. No per-version mappings are needed
 * to find the tree, and Brigadier's own public API walks it.
 *
 * <p><b>This runs inside somebody's server, so it never fails loudly.</b> A
 * broken probe must cost a dumb console at worst, never a server. Every entry
 * point catches {@link Throwable}; the transformer returns {@code null} (leave
 * the class alone) on any problem; the walk is bounded in both depth and node
 * count; and the only code on a server thread is {@link Hook#seen}, which is
 * built so that it cannot throw rather than catching what it might.
 */
public final class Probe {
    /** Bumped when the JSON layout changes, so the reader can tell. */
    private static final int FORMAT = 1;

    private static final String DISPATCHER = "com/mojang/brigadier/CommandDispatcher";

    /**
     * Where commands live on a server too old for Brigadier, which arrived in
     * Minecraft 1.13.
     *
     * Both are reachable by name for the same reason Brigadier is: Bukkit's
     * command map is Bukkit API and was never obfuscated, and Forge
     * deobfuscates Minecraft's class names at runtime, so a Forge server's
     * command handler answers to its real name even on 1.7.10. A pre-1.13
     * *vanilla* server has neither and would need a per-version obfuscation
     * table, which is exactly the sort of thing this design exists to avoid —
     * so it is left unsupported rather than guessed at.
     */
    private static final String BUKKIT_MAP = "org/bukkit/command/SimpleCommandMap";
    private static final String FORGE_HANDLER = "net/minecraft/command/CommandHandler";

    /**
     * BungeeCord, and so Waterfall, which is a proxy and has no Brigadier
     * anywhere — it keeps its own registry behind its own unobfuscated API.
     */
    private static final String BUNGEE_MANAGER = "net/md_5/bungee/api/plugin/PluginManager";

    /**
     * Forge renames members but not classes, so the pre-1.13 registration
     * method cannot be found by name — it is {@code func_71560_a} at runtime.
     * Its signature is unique on the class in every version from 1.7.10 to
     * 1.12.2, so the descriptor identifies it with no mapping table at all.
     */
    private static final String FORGE_REGISTER =
            "(Lnet/minecraft/command/ICommand;)Lnet/minecraft/command/ICommand;";

    /** Deep enough for any real command; shallow enough to never blow the stack. */
    private static final int MAX_DEPTH = 64;
    /** A stop on pathological trees. EssentialsX plus vanilla is a few thousand. */
    private static final int MAX_NODES = 250_000;

    /**
     * The class Log4Shell goes through, by the end of its name so that a copy
     * a mod carries under a package of its own is found as well.
     */
    private static final String JNDI_LOOKUP = "/core/lookup/JndiLookup";

    /** The word in the agent's argument that asks for {@link Shield}. */
    private static final String SHIELD = "shield";

    /** The word in the agent's argument that asks for {@link Contained}. */
    private static final String CONTAINED = "contained";

    /** And the one beside it that asks for {@link Nearby}. */
    private static final String SERVING = "serving";

    /** The word in the agent's argument that asks for {@link Playing}. */
    private static final String PLAYING = "playing";

    /** And the one beside it that asks for {@link Unheard}. */
    private static final String UNHEARD = "unheard";

    private static boolean debug;
    private static Path out;

    private Probe() {}

    public static void premain(String args, Instrumentation inst) {
        // Outside the catch below, and first: a probe that cannot start costs a
        // command list, and a shield that cannot start has to cost the start.
        List<String> asked = Arrays.asList(args == null ? new String[0] : args.split(","));
        if (asked.contains(SHIELD)) {
            inst.addTransformer(new Shield(), false);
        }
        if (asked.contains(CONTAINED)) {
            inst.addTransformer(new Contained(), true);
            for (String name : Contained.CLASSES) {
                try {
                    inst.retransformClasses(Class.forName(name.replace('/', '.')));
                } catch (Throwable t) {
                    moan("could not teach Java about its sandbox", t);
                }
            }
        }
        if (asked.contains(SERVING) && hookOnBootstrap(inst)) {
            inst.addTransformer(new Nearby(), true);
            for (String name : Nearby.CLASSES) {
                try {
                    inst.retransformClasses(Class.forName(name.replace('/', '.')));
                } catch (ClassNotFoundException e) {
                    // The second one, in a newer Java.
                } catch (Throwable t) {
                    moan("could not let this computer in", t);
                }
            }
        }
        if (asked.contains(PLAYING) && hookOnBootstrap(inst)) {
            if (asked.contains(UNHEARD)) {
                inst.addTransformer(new Unheard(), false);
            }
            if (File.separatorChar == '\\') {
                inst.addTransformer(new Padded(), false);
                if (System.getenv("GEODE_DISCORD") != null) {
                    inst.addTransformer(new Named(), false);
                }
            }
            inst.addTransformer(new Playing(), true);
            try {
                inst.retransformClasses(ProcessBuilder.class, DatagramSocket.class);
            } catch (Throwable t) {
                moan("could not have what the game opens go to Geode", t);
            }
        }
        try {
            start(args, inst);
        } catch (Throwable t) {
            // A probe that cannot start is a probe that does nothing. The
            // server carries on as though the flag had not been passed.
            moan("could not start", t);
        }
    }

    private static void start(String args, Instrumentation inst) throws Exception {
        String path = null;
        if (args != null) {
            for (String part : args.split(",")) {
                if ("debug".equals(part.trim())) {
                    debug = true;
                } else if (!part.trim().isEmpty() && !SHIELD.equals(part.trim())
                        && !CONTAINED.equals(part.trim()) && !SERVING.equals(part.trim())
                        && !PLAYING.equals(part.trim()) && !UNHEARD.equals(part.trim())) {
                    path = part.trim();
                }
            }
        }
        if (path == null) {
            // Nothing to write a tree to: a client, or a server whose owner
            // turned the command probe off. Only the shield was wanted.
            return;
        }
        out = new File(path).toPath();

        // The woven call has to reach Hook from whatever loader holds Brigadier.
        // Forge and Fabric both install transforming loaders, and neither owes
        // us parent delegation, so Hook goes on the bootstrap loader where
        // every loader can see it.
        //
        // Only Hook goes there. Appending this whole jar would put our copy of
        // ASM ahead of the server's own — Forge and Fabric both use ASM
        // heavily, and shadowing it would be a spectacular way to break a
        // server we were only trying to read.
        if (!hookOnBootstrap(inst)) {
            return;
        }

        inst.addTransformer(new Weaver(), false);
        Thread dumper = new Thread(new Dumper(), "geode-command-probe");
        dumper.setDaemon(true); // must never be the reason a JVM stays up
        dumper.setPriority(Thread.MIN_PRIORITY);
        dumper.start();
    }

    /**
     * Closes Log4Shell (CVE-2021-44228) for whatever is about to run.
     *
     * Log4j before 2.16 expands <code>${jndi:ldap://...}</code> inside the text
     * it is logging, and Minecraft logs chat. So anybody who could join a
     * server between 1.7 and 1.18 could have it, and every player's game that
     * showed the line, fetch and run code of theirs.
     *
     * <p>Every way in is one class, whose <code>lookup</code> is made to answer
     * nothing. Mojang's own fix is a log configuration for each era of the
     * game, which is not used here because it replaces the one Forge and some
     * mods bring, and does nothing for a copy of log4j that is not the game's.
     *
     * <p>Unlike everything else in this file it fails shut. A class that could
     * not be rewritten is refused, because leaving it as it was is the hole.
     */
    private static final class Shield implements ClassFileTransformer {
        public byte[] transform(ClassLoader loader, String name, Class<?> beingRedefined,
                                ProtectionDomain domain, byte[] bytes) {
            if (name == null || !name.endsWith(JNDI_LOOKUP)) {
                return null;
            }
            try {
                return withoutLookups(bytes);
            } catch (Throwable t) {
                moan("could not close the JNDI lookup, so it is refused", t);
                return new byte[0];
            }
        }
    }

    /** The same class, with every <code>lookup</code> it has returning null. */
    private static byte[] withoutLookups(byte[] bytes) {
        ClassReader reader = new ClassReader(bytes);
        ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        reader.accept(new ClassVisitor(Opcodes.ASM9, writer) {
            @Override
            public MethodVisitor visitMethod(int access, String name, String descriptor,
                                             String signature, String[] exceptions) {
                MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                if (!"lookup".equals(name) || !descriptor.endsWith(")Ljava/lang/String;")) {
                    return mv;
                }
                mv.visitCode();
                mv.visitInsn(Opcodes.ACONST_NULL);
                mv.visitInsn(Opcodes.ARETURN);
                mv.visitMaxs(0, 0);
                mv.visitEnd();
                // Nothing is handed on, so nothing of the old body is kept.
                return null;
            }
        }, 0);
        return writer.toByteArray();
    }

    /**
     * Teaches a Java in Geode's sandbox on Windows to do without the drive.
     *
     * In there a program may open its own folders and not the ones around them,
     * and Java wants to look at the drive itself for three things: what a path
     * is really called, how long a name on it may be, and whether it can be
     * written to. Refused, it cannot make a temporary file or open a jar as a
     * folder, and no server gets as far as reading its settings. So it is told
     * the answers, which are the same for every drive a sandbox can be on, and
     * a path is called what it was asked for by. The room left is asked of the
     * folder it was started in. And Paper wants to know whether it is run as an
     * administrator, from a list Windows does not give it in there: it is in no
     * group. A copy of a file may be opened by whoever may open the folder it is
     * in, because Java cannot ask in there who might open the first one.
     *
     * <p>These are Java's own classes, and have been the same in the parts that
     * matter from Java 8 to 26. One that is not is left as it was.
     */
    private static final class Contained implements ClassFileTransformer {
        static final String[] CLASSES = {
            "sun/nio/fs/WindowsLinkSupport",
            "sun/nio/fs/WindowsNativeDispatcher",
            "sun/nio/fs/WindowsNativeDispatcher$VolumeInformation",
            "sun/nio/fs/WindowsFileCopy",
            "java/io/WinNTFileSystem",
            "com/sun/security/auth/module/NTSystem",
        };

        public byte[] transform(ClassLoader loader, String name, Class<?> beingRedefined,
                                ProtectionDomain domain, byte[] bytes) {
            try {
                return Arrays.asList(CLASSES).contains(name) ? withoutTheDrive(bytes) : null;
            } catch (Throwable t) {
                moan("could not teach Java about its sandbox", t);
                return null;
            }
        }
    }

    private static byte[] withoutTheDrive(byte[] bytes) {
        ClassReader reader = new ClassReader(bytes);
        ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        reader.accept(new ClassVisitor(Opcodes.ASM9, writer) {
            @Override
            public MethodVisitor visitMethod(int access, String name, String descriptor,
                                             String signature, String[] exceptions) {
                MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                if ("getRealPath".equals(name)) {
                    // Whether it is there, and then its own name.
                    String path = "sun/nio/fs/WindowsPath";
                    mv.visitCode();
                    mv.visitVarInsn(Opcodes.ALOAD, 0);
                    mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, path, "getFileSystem",
                            "()Lsun/nio/fs/WindowsFileSystem;", false);
                    mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, "sun/nio/fs/WindowsFileSystem",
                            "provider", "()Ljava/nio/file/spi/FileSystemProvider;", false);
                    mv.visitVarInsn(Opcodes.ALOAD, 0);
                    mv.visitInsn(Opcodes.ICONST_0);
                    mv.visitTypeInsn(Opcodes.ANEWARRAY, "java/nio/file/AccessMode");
                    mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, "java/nio/file/spi/FileSystemProvider",
                            "checkAccess", "(Ljava/nio/file/Path;[Ljava/nio/file/AccessMode;)V", false);
                    mv.visitVarInsn(Opcodes.ALOAD, 0);
                    mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, path, "toAbsolutePath",
                            "()L" + path + ";", false);
                    mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, path, "normalize",
                            "()Ljava/nio/file/Path;", false);
                    mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, "java/lang/Object", "toString",
                            "()Ljava/lang/String;", false);
                } else if ("getSpace".equals(name)) {
                    room(mv);
                    return null;
                } else if ("getGroupIDs".equals(name)) {
                    mv.visitCode();
                    mv.visitInsn(Opcodes.ICONST_0);
                    mv.visitTypeInsn(Opcodes.ANEWARRAY, "java/lang/String");
                } else if ("copySecurityAttributes".equals(name)) {
                    mv.visitCode();
                    mv.visitInsn(Opcodes.RETURN);
                    mv.visitMaxs(0, 0);
                    mv.visitEnd();
                    return null;
                } else if ("volumeName".equals(name)) {
                    mv.visitCode();
                    mv.visitLdcInsn("");
                } else if ("fileSystemName".equals(name)) {
                    mv.visitCode();
                    mv.visitLdcInsn("NTFS");
                } else {
                    return withoutAsking(name, mv);
                }
                mv.visitInsn(Opcodes.ARETURN);
                mv.visitMaxs(0, 0);
                mv.visitEnd();
                return null;
            }
        }, 0);
        return writer.toByteArray();
    }

    /**
     * How much room there is, for <code>File.getUsableSpace</code> and the two
     * like it: none where there is nothing, and else what <code>FileStore</code>
     * says about the folder this was started in.
     */
    private static void room(MethodVisitor mv) {
        String file = "java/io/File";
        String store = "java/nio/file/FileStore";
        mv.visitCode();
        mv.visitVarInsn(Opcodes.ALOAD, 1);
        mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, file, "exists", "()Z", false);
        Label there = new Label();
        mv.visitJumpInsn(Opcodes.IFNE, there);
        mv.visitInsn(Opcodes.LCONST_0);
        mv.visitInsn(Opcodes.LRETURN);
        // In the order Java numbers them.
        String[] asked = {"getTotalSpace", "getUnallocatedSpace", "getUsableSpace"};
        Label next = there;
        for (int what = 0; what < asked.length; what++) {
            mv.visitLabel(next);
            mv.visitFrame(Opcodes.F_SAME, 0, null, 0, null);
            next = new Label();
            if (what < asked.length - 1) {
                mv.visitVarInsn(Opcodes.ILOAD, 2);
                mv.visitIntInsn(Opcodes.BIPUSH, what);
                mv.visitJumpInsn(Opcodes.IF_ICMPNE, next);
            }
            mv.visitTypeInsn(Opcodes.NEW, file);
            mv.visitInsn(Opcodes.DUP);
            mv.visitLdcInsn(".");
            mv.visitMethodInsn(Opcodes.INVOKESPECIAL, file, "<init>", "(Ljava/lang/String;)V", false);
            mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, file, "toPath", "()Ljava/nio/file/Path;", false);
            mv.visitMethodInsn(Opcodes.INVOKESTATIC, "java/nio/file/Files", "getFileStore",
                    "(Ljava/nio/file/Path;)L" + store + ";", false);
            mv.visitMethodInsn(Opcodes.INVOKEVIRTUAL, store, asked[what], "()J", false);
            mv.visitInsn(Opcodes.LRETURN);
        }
        mv.visitMaxs(0, 0);
        mv.visitEnd();
    }

    /** The same method, with no call to the two that open the drive. */
    private static MethodVisitor withoutAsking(final String method, MethodVisitor mv) {
        return new MethodVisitor(Opcodes.ASM9, mv) {
            @Override
            public void visitCode() {
                super.visitCode();
                if (method.startsWith("GetDiskFreeSpace") && !method.endsWith("0")) {
                    super.visitLdcInsn(".");
                    super.visitVarInsn(Opcodes.ASTORE, 0);
                }
            }

            @Override
            public void visitMethodInsn(int opcode, String owner, String name, String descriptor,
                                        boolean isInterface) {
                if ("GetVolumeInformation0".equals(name)) {
                    super.visitInsn(Opcodes.POP);
                    super.visitInsn(Opcodes.POP2);
                } else if ("getNameMax0".equals(name)) {
                    super.visitInsn(Opcodes.POP2);
                    super.visitIntInsn(Opcodes.SIPUSH, 255);
                } else {
                    super.visitMethodInsn(opcode, owner, name, descriptor, isInterface);
                }
            }
        };
    }

    /**
     * Has a server that is only for this computer listen at the address next to
     * the usual one, and what is in it find it there: see {@link Outside#bound}.
     *
     * <p>Every way Java has of opening a port, and of connecting, comes through
     * the first of these, and up to Java 12 a plain socket through the second.
     */
    private static final class Nearby implements ClassFileTransformer {
        static final String[] CLASSES = {"sun/nio/ch/Net", "java/net/AbstractPlainSocketImpl"};
        private static final String ADDRESS = "Ljava/net/InetAddress;";

        public byte[] transform(ClassLoader loader, String name, Class<?> beingRedefined,
                                ProtectionDomain domain, byte[] bytes) {
            if (!Arrays.asList(CLASSES).contains(name)) {
                return null;
            }
            try {
                ClassReader reader = new ClassReader(bytes);
                ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
                reader.accept(new ClassVisitor(Opcodes.ASM9, writer) {
                    @Override
                    public MethodVisitor visitMethod(int access, String name, String descriptor,
                                                     String signature, String[] exceptions) {
                        MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                        final String asks = "bind".equals(name) ? "bound"
                                : "connect".equals(name) || "doConnect".equals(name) ? "nearby" : null;
                        // The address, and the port right after it.
                        final int at = descriptor.startsWith("(" + ADDRESS + "I") ? 1
                                : descriptor.startsWith("(Ljava/net/ProtocolFamily;Ljava/io/FileDescriptor;"
                                        + ADDRESS + "I)") ? 2 : 0;
                        return asks == null || at == 0 ? mv : new MethodVisitor(Opcodes.ASM9, mv) {
                            @Override
                            public void visitCode() {
                                super.visitCode();
                                super.visitVarInsn(Opcodes.ALOAD, at);
                                super.visitVarInsn(Opcodes.ILOAD, at + 1);
                                super.visitMethodInsn(Opcodes.INVOKESTATIC, "geode/probe/Outside", asks,
                                        "(" + ADDRESS + "I)" + ADDRESS, false);
                                super.visitVarInsn(Opcodes.ASTORE, at);
                            }
                        };
                    }
                }, 0);
                return writer.toByteArray();
            } catch (Throwable t) {
                moan("could not let this computer in", t);
                return null;
            }
        }
    }

    /**
     * Sends what a game in the sandbox wants of the rest of the computer to
     * {@link Outside}: every way Minecraft has had to open a page or a folder,
     * the windows that mods have to pick a file in, the files that are dropped on
     * it, and on Windows connecting to a server.
     *
     * <p>None of these classes is Mojang's, so they have the same names in
     * every version. What each does is replaced or put first with no branch in
     * it, for the reason in {@link #weave}.
     */
    private static final class Playing implements ClassFileTransformer {
        public byte[] transform(ClassLoader loader, String name, Class<?> beingRedefined,
                                ProtectionDomain domain, byte[] bytes) {
            try {
                if ("com/mojang/text2speech/NarratorWindows".equals(name)) {
                    return withASpeaker(bytes);
                }
                return name != null && (name.equals("java/lang/ProcessBuilder")
                        || name.equals("java/net/DatagramSocket")
                        || name.equals("sun/nio/ch/DatagramChannelImpl")
                        || name.equals("java/awt/Desktop")
                        || name.equals("sun/awt/windows/WClipboard")
                        || name.equals("org/lwjgl/sdl/SDLMisc")
                        || name.equals("org/lwjgl/sdl/SDLDialog")
                        || name.equals("org/lwjgl/sdl/SDLEvents")
                        || name.equals("org/lwjgl/glfw/GLFWDropCallbackI")
                        || name.equals("org/lwjgl/util/tinyfd/TinyFileDialogs")
                        || name.equals("org/lwjgl/opengl/WindowsDisplay")
                        || name.equals("io/netty/channel/socket/nio/NioSocketChannel"))
                        ? sentOutside(bytes) : null;
            } catch (Throwable t) {
                moan("could not send " + name + " outside", t);
                return null;
            }
        }
    }

    /**
     * Has mods look for Discord by the name that Geode answers to for this game,
     * which is in <code>GEODE_DISCORD</code> and as long as Discord's own, so
     * that a class stays what it is in everything else.
     *
     * <p>Every mod brings what it does this with under a name of its own, so it
     * is looked for in all of them.
     */
    private static final class Named implements ClassFileTransformer {
        private static final byte[] DISCORDS = "discord-ipc-".getBytes(StandardCharsets.UTF_8);
        /** How far on it can be at least, by the byte where it would end. */
        private static final int[] STEP = new int[256];
        private final byte[] ours = System.getenv("GEODE_DISCORD").getBytes(StandardCharsets.UTF_8);

        static {
            Arrays.fill(STEP, DISCORDS.length);
            for (int i = 0; i < DISCORDS.length - 1; i++) {
                STEP[DISCORDS[i]] = DISCORDS.length - 1 - i;
            }
        }

        public byte[] transform(ClassLoader loader, String name, Class<?> beingRedefined,
                                ProtectionDomain domain, byte[] bytes) {
            byte[] renamed = null;
            int last = DISCORDS.length - 1;
            for (int at = 0; loader != null && at + last < bytes.length; at += STEP[bytes[at + last] & 0xff]) {
                int same = 0;
                while (same <= last && bytes[at + same] == DISCORDS[same]) {
                    same++;
                }
                if (same > last) {
                    renamed = renamed == null ? bytes.clone() : renamed;
                    System.arraycopy(ours, 0, renamed, at, ours.length);
                }
            }
            return renamed;
        }
    }

    /**
     * Has every method of GLFW that {@link Pads} knows end by asking it. All of
     * them or none: a mod that is told of a controller asks about it at once.
     * And notices a mod that has SDL look for controllers, for {@link Plugged}.
     */
    private static final class Padded implements ClassFileTransformer {
        /** What all who call SDL from Java have called this part of it, each in a package of its own. */
        private static final Pattern SDL = Pattern.compile("(?i).*/sdl(joystick|gamepad|gamecontroller)");

        public byte[] transform(ClassLoader loader, String name, Class<?> beingRedefined,
                                ProtectionDomain domain, byte[] bytes) {
            if (name != null && SDL.matcher(name).matches()) {
                Plugged.sdl(loader);
            }
            if (!"org/lwjgl/glfw/GLFW".equals(name)) {
                return null;
            }
            try {
                final Set<String> left = new HashSet<String>();
                for (Method hook : Pads.class.getMethods()) {
                    if (hook.getDeclaringClass() == Pads.class) {
                        left.add(hook.getName() + Type.getMethodDescriptor(hook));
                    }
                }
                ClassReader reader = new ClassReader(bytes);
                ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
                reader.accept(new ClassVisitor(Opcodes.ASM9, writer) {
                    @Override
                    public MethodVisitor visitMethod(int access, final String name, String descriptor,
                                                     String signature, String[] exceptions) {
                        MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                        final Type answers = Type.getReturnType(descriptor);
                        final Type[] takes = Type.getArgumentTypes(descriptor);
                        final String hook = answers == Type.VOID_TYPE ? descriptor
                                : "(" + answers + descriptor.substring(1);
                        if (!left.remove(name + hook)) {
                            return mv;
                        }
                        return new MethodVisitor(Opcodes.ASM9, mv) {
                            @Override
                            public void visitInsn(int opcode) {
                                if (opcode >= Opcodes.IRETURN && opcode <= Opcodes.RETURN) {
                                    int at = 0;
                                    for (Type one : takes) {
                                        super.visitVarInsn(one.getOpcode(Opcodes.ILOAD), at);
                                        at += one.getSize();
                                    }
                                    super.visitMethodInsn(Opcodes.INVOKESTATIC, "geode/probe/Pads",
                                            name, hook, false);
                                }
                                super.visitInsn(opcode);
                            }
                        };
                    }
                }, 0);
                if (!left.isEmpty()) {
                    return null;
                }
                Pads.loader = loader;
                return writer.toByteArray();
            } catch (Throwable t) {
                moan("could not look for controllers", t);
                return null;
            }
        }
    }

    /**
     * Has the two ways a mod records find no microphone: OpenAL, which the game
     * plays its sound with, and what Java has for it.
     *
     * <p>Only for a mod that asks the way mods do. One with a library of its own
     * goes past it, so this is not what keeps a game from listening where the
     * system can do that.
     */
    private static final class Unheard implements ClassFileTransformer {
        public byte[] transform(ClassLoader loader, String name, Class<?> beingRedefined,
                                ProtectionDomain domain, byte[] bytes) {
            try {
                return name != null && (name.equals("org/lwjgl/openal/ALC11")
                        || name.equals("com/sun/media/sound/DirectAudioDevice$DirectDL"))
                        ? withoutAMicrophone(bytes) : null;
            } catch (Throwable t) {
                moan("could not take the microphone from " + name, t);
                return new byte[0];
            }
        }
    }

    private static byte[] withoutAMicrophone(byte[] bytes) {
        ClassReader reader = new ClassReader(bytes);
        ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        reader.accept(new ClassVisitor(Opcodes.ASM9, writer) {
            @Override
            public MethodVisitor visitMethod(int access, String name, String descriptor,
                                             String signature, String[] exceptions) {
                MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                final String outside = "geode/probe/Outside";
                if (name.endsWith("alcCaptureOpenDevice") && (access & Opcodes.ACC_NATIVE) == 0) {
                    // No device: a null, which since LWJGL 3 is a number.
                    boolean number = descriptor.endsWith("J");
                    mv.visitCode();
                    mv.visitMethodInsn(Opcodes.INVOKESTATIC, outside, "unheard", "()V", false);
                    mv.visitInsn(number ? Opcodes.LCONST_0 : Opcodes.ACONST_NULL);
                    mv.visitInsn(number ? Opcodes.LRETURN : Opcodes.ARETURN);
                    mv.visitMaxs(0, 0);
                    mv.visitEnd();
                    return null;
                }
                if (!name.equals("implOpen")) {
                    return mv;
                }
                return new MethodVisitor(Opcodes.ASM9, mv) {
                    @Override
                    public void visitCode() {
                        super.visitCode();
                        super.visitVarInsn(Opcodes.ALOAD, 0);
                        super.visitFieldInsn(Opcodes.GETFIELD,
                                "com/sun/media/sound/DirectAudioDevice$DirectDL", "isSource", "Z");
                        super.visitMethodInsn(Opcodes.INVOKESTATIC, outside, "opened", "(Z)V", false);
                    }
                };
            }
        }, 0);
        return writer.toByteArray();
    }

    /** The methods that open what they are given, and as what it is handed on. */
    private static final Map<String, String> OPENS = new HashMap<String, String>();

    static {
        OPENS.put("browse(Ljava/net/URI;)V", "java/lang/Object");
        OPENS.put("open(Ljava/io/File;)V", "java/lang/Object");
        OPENS.put("SDL_OpenURL(Ljava/lang/CharSequence;)Z", "java/lang/CharSequence");
    }

    /** The one that every Minecraft since 1.7 connects to a server with. */
    private static final String CONNECTS =
            "doConnect(Ljava/net/SocketAddress;Ljava/net/SocketAddress;)Z";

    /** What sends a datagram or says where to, and which argument that is. */
    private static final Map<String, Integer> SENDS = new HashMap<String, Integer>();

    /** What asks SDL for the next thing that happened. */
    private static final String POLLS = "SDL_PollEvent(Lorg/lwjgl/sdl/SDL_Event;)Z";

    /** What Java's clipboard is given. */
    private static final String COPIED = "(Ljava/awt/datatransfer/Transferable;)V";

    private static final String PACKET = "Ljava/net/DatagramPacket;";
    private static final String ADDRESS = "Ljava/net/SocketAddress;";

    static {
        SENDS.put("send(" + PACKET + ")V", 1);
        SENDS.put("connect(" + ADDRESS + ")V", 1);
        SENDS.put("send(Ljava/nio/ByteBuffer;" + ADDRESS + ")I", 2);
        SENDS.put("connect(" + ADDRESS + ")Ljava/nio/channels/DatagramChannel;", 1);
    }

    /** What shows a window to pick files in, of the two libraries that have one. */
    private static final String PICKS = "(tinyfd_|SDL_Show)\\w*(File|Folder)Dialog\\w*";

    private static byte[] sentOutside(byte[] bytes) {
        final ClassReader reader = new ClassReader(bytes);
        ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        reader.accept(new ClassVisitor(Opcodes.ASM9, writer) {
            @Override
            public MethodVisitor visitMethod(int access, String name, String descriptor,
                                             String signature, String[] exceptions) {
                MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                final String method = name + descriptor;
                String argument = OPENS.get(method);
                if (argument != null) {
                    // The first argument is `this`, but for the one that is static.
                    boolean answers = method.endsWith("Z");
                    mv.visitCode();
                    mv.visitVarInsn(Opcodes.ALOAD, answers ? 0 : 1);
                    outside(mv, "open", "(L" + argument + ";)" + (answers ? "Z" : "V"));
                    mv.visitInsn(answers ? Opcodes.IRETURN : Opcodes.RETURN);
                    mv.visitMaxs(0, 0);
                    mv.visitEnd();
                    return null;
                }
                if (name.matches(PICKS)) {
                    Type[] takes = Type.getArgumentTypes(descriptor);
                    String object = "java/lang/Object";
                    mv.visitCode();
                    mv.visitLdcInsn(Type.getObjectType(reader.getClassName()));
                    mv.visitLdcInsn(name);
                    mv.visitIntInsn(Opcodes.BIPUSH, takes.length);
                    mv.visitTypeInsn(Opcodes.ANEWARRAY, object);
                    int at = 0;
                    for (int i = 0; i < takes.length; i++) {
                        mv.visitInsn(Opcodes.DUP);
                        mv.visitIntInsn(Opcodes.BIPUSH, i);
                        mv.visitVarInsn(takes[i].getOpcode(Opcodes.ILOAD), at);
                        at += takes[i].getSize();
                        String box = takes[i] == Type.LONG_TYPE ? "java/lang/Long"
                                : takes[i] == Type.INT_TYPE ? "java/lang/Integer"
                                : takes[i] == Type.BOOLEAN_TYPE ? "java/lang/Boolean" : null;
                        if (box != null) {
                            mv.visitMethodInsn(Opcodes.INVOKESTATIC, box, "valueOf",
                                    "(" + takes[i] + ")L" + box + ";", false);
                        }
                        mv.visitInsn(Opcodes.AASTORE);
                    }
                    outside(mv, "picked", "(Ljava/lang/Class;Ljava/lang/String;[L" + object
                            + ";)Ljava/lang/String;");
                    if (descriptor.endsWith("V")) {
                        mv.visitInsn(Opcodes.POP);
                    }
                    mv.visitInsn(descriptor.endsWith("V") ? Opcodes.RETURN : Opcodes.ARETURN);
                    mv.visitMaxs(0, 0);
                    mv.visitEnd();
                    return null;
                }
                return new MethodVisitor(Opcodes.ASM9, mv) {
                    @Override
                    public void visitCode() {
                        super.visitCode();
                        if (method.equals("start()Ljava/lang/Process;")) {
                            String builder = "java/lang/ProcessBuilder";
                            String list = "Ljava/util/List;";
                            super.visitVarInsn(Opcodes.ALOAD, 0);
                            super.visitInsn(Opcodes.DUP);
                            super.visitFieldInsn(Opcodes.GETFIELD, builder, "command", list);
                            outside(mv, "started", "(" + list + ")" + list);
                            super.visitFieldInsn(Opcodes.PUTFIELD, builder, "command", list);
                        } else if (method.equals(CONNECTS)) {
                            super.visitVarInsn(Opcodes.ALOAD, 1);
                            outside(mv, "reached", "(" + ADDRESS + ")" + ADDRESS);
                            super.visitVarInsn(Opcodes.ASTORE, 1);
                        } else if (SENDS.containsKey(method)) {
                            String what = method.contains(PACKET) ? PACKET : ADDRESS;
                            super.visitVarInsn(Opcodes.ALOAD, SENDS.get(method));
                            outside(mv, "sent", "(" + what + ")" + what);
                            super.visitVarInsn(Opcodes.ASTORE, SENDS.get(method));
                        }
                    }

                    /**
                     * Minecraft up to 1.12.2 sets the screen to the size it already has
                     * before it fills it. Windows lets nothing in here do that, and the
                     * game would end over it.
                     */
                    @Override
                    public void visitMethodInsn(int opcode, String owner, String called,
                                                String takes, boolean itf) {
                        if (owner.endsWith("/GLFWDropCallbackI") && called.equals("invoke")) {
                            outside(mv, "dropped", "(Ljava/lang/Object;" + takes.substring(1));
                            return;
                        }
                        if (!called.equals("nSwitchDisplayMode") || !method.startsWith("switch")) {
                            super.visitMethodInsn(opcode, owner, called, takes, itf);
                            return;
                        }
                        Label from = new Label();
                        Label to = new Label();
                        Label refused = new Label();
                        Label after = new Label();
                        super.visitTryCatchBlock(from, to, refused, "org/lwjgl/LWJGLException");
                        super.visitLabel(from);
                        super.visitMethodInsn(opcode, owner, called, takes, itf);
                        super.visitLabel(to);
                        super.visitJumpInsn(Opcodes.GOTO, after);
                        super.visitLabel(refused);
                        super.visitInsn(Opcodes.POP);
                        super.visitLabel(after);
                    }

                    @Override
                    public void visitInsn(int opcode) {
                        if (opcode == Opcodes.RETURN && method.equals("receive(" + PACKET + ")V")) {
                            super.visitVarInsn(Opcodes.ALOAD, 1);
                            outside(mv, "received", "(" + PACKET + ")V");
                        } else if (opcode == Opcodes.ARETURN
                                && method.equals("receive(Ljava/nio/ByteBuffer;)" + ADDRESS)) {
                            outside(mv, "received", "(" + ADDRESS + ")" + ADDRESS);
                        } else if (opcode == Opcodes.RETURN && method.equals("setContentsNative" + COPIED)) {
                            super.visitVarInsn(Opcodes.ALOAD, 1);
                            outside(mv, "copied", COPIED);
                        } else if (opcode == Opcodes.IRETURN && method.equals(POLLS)) {
                            super.visitVarInsn(Opcodes.ALOAD, 0);
                            outside(mv, "polled", "(ZLjava/lang/Object;)Z");
                        }
                        super.visitInsn(opcode);
                    }
                };
            }

            private void outside(MethodVisitor mv, String name, String descriptor) {
                mv.visitMethodInsn(Opcodes.INVOKESTATIC, "geode/probe/Outside", name, descriptor, false);
            }
        }, 0);
        return writer.toByteArray();
    }

    /**
     * Gives the voice of Minecraft's narrator the loudspeaker as it is made.
     *
     * <p>Windows' speech looks up in the player's own part of the registry
     * where its sound goes, which nothing in the sandbox can read, and then
     * says nothing at all. Told where, it speaks.
     *
     * <p>Only as Minecraft has it since 1.19.3. Before that a library of
     * Mojang's own does the talking, and there is nothing here to hold on to.
     */
    private static byte[] withASpeaker(byte[] bytes) {
        ClassReader reader = new ClassReader(bytes);
        final String win32 = "com/sun/jna/platform/win32/";
        if (!reader.getSuperName().equals(win32 + "COM/Unknown")) {
            return null;
        }
        final String object = "java/lang/Object";
        final String found = "com/sun/jna/ptr/PointerByReference";
        final String self = reader.getClassName();
        ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        reader.accept(new ClassVisitor(Opcodes.ASM9, writer) {
            @Override
            public MethodVisitor visitMethod(int access, String name, String descriptor,
                                             String signature, String[] exceptions) {
                MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                if (!name.equals("<init>")) {
                    return mv;
                }
                return new MethodVisitor(Opcodes.ASM9, mv) {
                    @Override
                    public void visitInsn(int opcode) {
                        if (opcode == Opcodes.RETURN) {
                            speaker();
                        }
                        super.visitInsn(opcode);
                    }

                    /** The one that Windows sends sounds to: SpMMAudioOut. */
                    private void speaker() {
                        make(found, null);
                        visitVarInsn(Opcodes.ASTORE, 1);
                        visitFieldInsn(Opcodes.GETSTATIC, win32 + "Ole32", "INSTANCE",
                                "L" + win32 + "Ole32;");
                        make(win32 + "Guid$CLSID", "A8C680EB-3D32-11D2-9EE7-00C04F797396");
                        visitInsn(Opcodes.ACONST_NULL);
                        visitIntInsn(Opcodes.BIPUSH, 7);
                        make(win32 + "Guid$IID", "00000000-0000-0000-C000-000000000046");
                        visitVarInsn(Opcodes.ALOAD, 1);
                        visitMethodInsn(Opcodes.INVOKEINTERFACE, win32 + "Ole32", "CoCreateInstance",
                                "(L" + win32 + "Guid$GUID;Lcom/sun/jna/Pointer;IL" + win32
                                        + "Guid$GUID;L" + found + ";)L" + win32 + "WinNT$HRESULT;", true);
                        visitInsn(Opcodes.POP);
                        // SetOutput(speaker, true). With none it is as it was.
                        visitVarInsn(Opcodes.ALOAD, 0);
                        visitIntInsn(Opcodes.BIPUSH, 13);
                        visitInsn(Opcodes.ICONST_3);
                        visitTypeInsn(Opcodes.ANEWARRAY, object);
                        visitInsn(Opcodes.DUP);
                        visitInsn(Opcodes.ICONST_0);
                        visitVarInsn(Opcodes.ALOAD, 0);
                        visitMethodInsn(Opcodes.INVOKEVIRTUAL, self, "getPointer",
                                "()Lcom/sun/jna/Pointer;", false);
                        visitInsn(Opcodes.AASTORE);
                        visitInsn(Opcodes.DUP);
                        visitInsn(Opcodes.ICONST_1);
                        visitVarInsn(Opcodes.ALOAD, 1);
                        visitMethodInsn(Opcodes.INVOKEVIRTUAL, found, "getValue",
                                "()Lcom/sun/jna/Pointer;", false);
                        visitInsn(Opcodes.AASTORE);
                        visitInsn(Opcodes.DUP);
                        visitInsn(Opcodes.ICONST_2);
                        visitInsn(Opcodes.ICONST_1);
                        visitMethodInsn(Opcodes.INVOKESTATIC, "java/lang/Integer", "valueOf",
                                "(I)Ljava/lang/Integer;", false);
                        visitInsn(Opcodes.AASTORE);
                        visitMethodInsn(Opcodes.INVOKEVIRTUAL, self, "_invokeNativeInt",
                                "(I[L" + object + ";)I", false);
                        visitInsn(Opcodes.POP);
                    }

                    private void make(String what, String from) {
                        visitTypeInsn(Opcodes.NEW, what);
                        visitInsn(Opcodes.DUP);
                        if (from != null) {
                            visitLdcInsn(from);
                        }
                        visitMethodInsn(Opcodes.INVOKESPECIAL, what, "<init>",
                                from == null ? "()V" : "(Ljava/lang/String;)V", false);
                    }
                };
            }
        }, 0);
        return writer.toByteArray();
    }

    /** Put {@link Hook} where every class loader can see it, and prove it. */
    private static boolean hookOnBootstrap(Instrumentation inst) {
        File tmp = null;
        try {
            InputStream src = Probe.class.getResourceAsStream("/geode-probe-hook.jar");
            if (src == null) {
                moan("the agent jar has no hook jar inside it", null);
                return false;
            }
            tmp = File.createTempFile("geode-probe-hook", ".jar");
            tmp.deleteOnExit();
            OutputStream dst = Files.newOutputStream(tmp.toPath());
            try {
                byte[] buf = new byte[8192];
                int n;
                while ((n = src.read(buf)) > 0) {
                    dst.write(buf, 0, n);
                }
            } finally {
                dst.close();
                src.close();
            }
            inst.appendToBootstrapClassLoaderSearch(new JarFile(tmp));

            // Do not take the append on trust: if Hook is not actually
            // reachable from the bootstrap loader, weaving a call to it would
            // turn every command registration into a NoClassDefFoundError.
            Class.forName("geode.probe.Hook", false, null);
            return true;
        } catch (Throwable t) {
            moan("could not publish the hook class", t);
            return false;
        }
    }

    /** Prepends {@code Hook.seen(this)} to {@code CommandDispatcher.register}. */
    private static final class Weaver implements ClassFileTransformer {
        public byte[] transform(ClassLoader loader, String name, Class<?> beingRedefined,
                                ProtectionDomain domain, byte[] bytes) {
            try {
                if (bytes == null || name == null) {
                    return null;
                }
                String target;
                if (DISPATCHER.equals(name)) {
                    target = "seen";
                } else if (BUKKIT_MAP.equals(name)) {
                    target = "seenBukkit";
                } else if (FORGE_HANDLER.equals(name)) {
                    target = "seenForge";
                } else if (BUNGEE_MANAGER.equals(name)) {
                    target = "seenBungee";
                } else {
                    return null;
                }
                byte[] woven = weave(bytes, target);
                // Returning null means "leave it exactly as it was", which is
                // the right answer whenever we are not certain we improved it.
                return woven;
            } catch (Throwable t) {
                moan("could not weave the dispatcher", t);
                return null;
            }
        }
    }

    private static byte[] weave(byte[] bytes, final String target) {
        ClassReader reader = new ClassReader(bytes);
        // COMPUTE_MAXS only, deliberately. The injected sequence has no
        // branches, so ASM shifts the existing stack map frames itself and no
        // frame has to be recomputed — COMPUTE_FRAMES would re-derive every
        // frame in the class and needs to load types to merge them, which is
        // exactly the kind of work that goes wrong inside a modded loader.
        ClassWriter writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        final boolean[] hit = {false};

        reader.accept(new ClassVisitor(Opcodes.ASM9, writer) {
            @Override
            public MethodVisitor visitMethod(int access, String name, String descriptor,
                                             String signature, String[] exceptions) {
                MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                boolean usable = (access & Opcodes.ACC_STATIC) == 0
                        && (access & Opcodes.ACC_ABSTRACT) == 0;
                if (mv == null || !usable) {
                    return mv;
                }
                boolean interesting;
                if ("seenForge".equals(target)) {
                    // By descriptor, because Forge renames the method itself.
                    interesting = FORGE_REGISTER.equals(descriptor);
                } else if ("seenBungee".equals(target)) {
                    interesting = "registerCommand".equals(name);
                } else if ("seenBukkit".equals(target)) {
                    // Both overloads; the two-argument one delegates to the
                    // three-argument one, so catching either is enough and
                    // catching both costs only a redundant field write.
                    interesting = "register".equals(name);
                } else {
                    // `register` catches a server building its command set.
                    // `getRoot` catches one that never calls register at all:
                    // Velocity takes the dispatcher's root and adds to it.
                    interesting = "register".equals(name) || "getRoot".equals(name);
                }
                if (!interesting) {
                    return mv;
                }
                hit[0] = true;
                return new MethodVisitor(Opcodes.ASM9, mv) {
                    @Override
                    public void visitCode() {
                        super.visitCode();
                        super.visitVarInsn(Opcodes.ALOAD, 0);
                        super.visitMethodInsn(Opcodes.INVOKESTATIC, "geode/probe/Hook",
                                target, "(Ljava/lang/Object;)V", false);
                    }
                };
            }
        }, 0);

        // Never hand back a rewritten class we did not actually change.
        return hit[0] ? writer.toByteArray() : null;
    }

    /**
     * Writes the tree out whenever it changes, then stops.
     *
     * Registration is not finished when the server says "Done": Bukkit syncs
     * plugin commands into the dispatcher after plugins enable, and a plugin
     * may register later still. So this keeps looking for a while, and rewrites
     * whenever what it reads differs from what it last wrote.
     */
    private static final class Dumper implements Runnable {
        public void run() {
            String written = null;
            int writtenNodes = -1;
            int lastShape = -1;
            long started = System.currentTimeMillis();

            for (int tick = 0; tick < 400; tick++) {
                long age = System.currentTimeMillis() - started;
                if (age > 900_000L) { // fifteen minutes, then give up
                    return;
                }
                try {
                    // Briskly while the server is starting, because the console
                    // becomes usable the moment it is up and the tree should be
                    // there by then; slowly afterwards, when the only thing
                    // left to catch is a plugin registering late.
                    Thread.sleep(age < 30_000L ? 500L : 5000L);
                } catch (InterruptedException e) {
                    return;
                }

                try {
                    List<Object> roots = roots();
                    if (roots.isEmpty()) {
                        // No Brigadier at all, so this is a server older than
                        // 1.13. Its commands are a flat list of names rather
                        // than a tree — there is no argument structure to be
                        // had, because nothing recorded any.
                        String legacy = legacyTree();
                        if (legacy != null && !legacy.equals(written)) {
                            if (write(legacy)) {
                                written = legacy;
                            }
                        }
                        continue;
                    }
                    // A cheap change detector, so the full walk is rare. The
                    // early forced walks catch a plugin adding a subcommand to
                    // a command that already existed, which leaves the counts
                    // alone but changes the tree.
                    int shape = 0;
                    for (Object root : roots) {
                        shape = shape * 31 + childrenOf(root).size();
                    }
                    boolean worthWalking = shape != lastShape
                            || tick == 2 || tick == 20 || tick == 60 || tick == 90;
                    if (!worthWalking) {
                        continue;
                    }
                    lastShape = shape;

                    // Whichever dispatcher holds more. On a Bukkit server the
                    // fuller one is the second, built after plugins enabled;
                    // taking the larger also means a library that keeps a small
                    // private dispatcher of its own can never win.
                    String best = null;
                    int bestNodes = -1;
                    for (Object root : roots) {
                        Map<Object, List<String>> paths = pathsFrom(root);
                        if (paths.size() <= bestNodes) {
                            continue;
                        }
                        String json = render(root, paths);
                        if (json != null) {
                            best = json;
                            bestNodes = paths.size();
                        }
                    }

                    // Never replace a fuller tree with a thinner one: a reload
                    // rebuilding the dispatcher would otherwise be caught
                    // half-populated and lose commands that do still exist.
                    if (best != null && bestNodes >= writtenNodes && !best.equals(written)) {
                        if (write(best)) {
                            written = best;
                            writtenNodes = bestNodes;
                        }
                    }
                } catch (Throwable t) {
                    // Including ConcurrentModificationException: the server is
                    // still registering and we read mid-change. Next tick.
                    moan("could not read the tree this time", t);
                }
            }
        }
    }

    /** The root of every dispatcher the hook has seen, newest first. */
    private static List<Object> roots() throws Exception {
        // Reflection rather than a direct reference: the Hook the woven code
        // writes to is the bootstrap one, and a direct reference here would
        // bind to whichever copy this class loader sees.
        Class<?> hook = Class.forName("geode.probe.Hook", false, null);
        Object latest = hook.getField("latest").get(null);
        Object first = hook.getField("first").get(null);

        List<Object> out = new ArrayList<Object>(2);
        for (Object dispatcher : new Object[] {latest, first}) {
            if (dispatcher == null) {
                continue;
            }
            Object root = call(dispatcher, "getRoot");
            if (root == null) {
                continue;
            }
            boolean already = false;
            for (Object seen : out) {
                if (seen == root) {
                    already = true;
                    break;
                }
            }
            if (!already) {
                out.add(root);
            }
        }
        return out;
    }

    // ---------------------------------------------------------------------
    // Walking the tree, through Brigadier's own public API
    // ---------------------------------------------------------------------

    /**
     * Look ups are cached because a walk makes three of them per node, and a
     * Paper server with a big plugin has five thousand nodes — reflective
     * method lookup is the expensive half of that, and the answer never
     * changes for a given class.
     */
    private static final Map<String, java.lang.reflect.Method> METHODS =
            new java.util.concurrent.ConcurrentHashMap<String, java.lang.reflect.Method>();

    private static Object call(Object target, String method) {
        try {
            Class<?> owner = target.getClass();
            String key = owner.getName() + "#" + method;
            java.lang.reflect.Method m = METHODS.get(key);
            if (m == null) {
                m = owner.getMethod(method);
                m.setAccessible(true);
                METHODS.put(key, m);
            }
            return m.invoke(target);
        } catch (Throwable t) {
            return null;
        }
    }

    @SuppressWarnings("unchecked")
    private static Collection<Object> childrenOf(Object node) {
        Object kids = call(node, "getChildren");
        if (!(kids instanceof Collection)) {
            return new ArrayList<Object>();
        }
        // Copied straight away: getChildren hands back a live view, and the
        // server may be adding to it while we look.
        return new ArrayList<Object>((Collection<Object>) kids);
    }

    /**
     * Paths to every node reachable through children, so a redirect can be
     * written as the path it points at.
     *
     * Redirects are why this is needed: /execute redirects to the root and /tp
     * to /teleport, so following them while walking would never terminate. The
     * generated vanilla report writes a path array instead, and so does this.
     */
    private static Map<Object, List<String>> pathsFrom(Object root) {
        Map<Object, List<String>> paths = new IdentityHashMap<Object, List<String>>();
        List<Object> queue = new ArrayList<Object>();
        List<List<String>> queuePaths = new ArrayList<List<String>>();
        queue.add(root);
        queuePaths.add(new ArrayList<String>());
        int seen = 0;
        while (!queue.isEmpty() && seen < MAX_NODES) {
            Object node = queue.remove(queue.size() - 1);
            List<String> here = queuePaths.remove(queuePaths.size() - 1);
            if (paths.containsKey(node)) {
                continue; // a shared node, reached twice
            }
            paths.put(node, here);
            seen++;
            if (here.size() >= MAX_DEPTH) {
                continue;
            }
            for (Object child : childrenOf(node)) {
                Object name = call(child, "getName");
                List<String> next = new ArrayList<String>(here);
                next.add(name == null ? "?" : String.valueOf(name));
                queue.add(child);
                queuePaths.add(next);
            }
        }
        return paths;
    }

    /**
     * The command names a pre-1.13 server knows, as the same JSON a modern one
     * produces — just without any structure beneath each name.
     *
     * Only consulted when there is no Brigadier dispatcher to read, so this
     * cannot affect a modern server, where the tree is strictly better.
     */
    private static String legacyTree() {
        java.util.TreeSet<String> names = new java.util.TreeSet<String>();
        try {
            bukkitNames(names);
        } catch (Throwable t) {
            moan("could not read the Bukkit command map", t);
        }
        try {
            forgeNames(names);
        } catch (Throwable t) {
            moan("could not read the Forge command handler", t);
        }
        try {
            bungeeNames(names);
        } catch (Throwable t) {
            moan("could not read the BungeeCord plugin manager", t);
        }
        if (names.isEmpty()) {
            return null;
        }

        StringBuilder sb = new StringBuilder(1 << 12);
        sb.append("{\"_probe\":{\"format\":").append(FORMAT)
          .append(",\"nodes\":").append(names.size())
          .append(",\"legacy\":true}");
        sb.append(",\"type\":\"root\",\"children\":{");
        boolean first = true;
        for (String name : names) {
            if (!first) {
                sb.append(',');
            }
            first = false;
            quote(sb, name);
            sb.append(":{\"type\":\"literal\"}");
        }
        sb.append("}}");
        return sb.toString();
    }

    /**
     * Names from Bukkit's command map, which holds plugin and vanilla commands
     * alike on an old CraftBukkit server.
     *
     * `getCommands` and `getName` are Bukkit API and unobfuscated, so both are
     * called by name.
     */
    private static void bukkitNames(java.util.Set<String> into) {
        Object map = readHook("bukkit");
        if (map == null) {
            return;
        }
        Object commands = call(map, "getCommands");
        if (!(commands instanceof Collection)) {
            return;
        }
        for (Object command : new ArrayList<Object>((Collection<?>) commands)) {
            Object name = call(command, "getName");
            if (name != null) {
                into.add(String.valueOf(name).toLowerCase());
            }
            Object aliases = call(command, "getAliases");
            if (aliases instanceof Collection) {
                for (Object alias : new ArrayList<Object>((Collection<?>) aliases)) {
                    if (alias != null) {
                        into.add(String.valueOf(alias).toLowerCase());
                    }
                }
            }
        }
    }

    /**
     * Names from a pre-1.13 Forge command handler.
     *
     * Its accessor is renamed by Forge — `func_71555_a` rather than
     * `getCommands` — so it is found by shape instead: exactly one method that
     * takes nothing and returns a Map. The map is keyed by command name and
     * already contains every alias, which is what a console accepts, so
     * nothing has to be read off the command objects themselves.
     */
    private static void forgeNames(java.util.Set<String> into) throws Exception {
        Object handler = readHook("forge");
        if (handler == null) {
            return;
        }
        java.lang.reflect.Method found = null;
        for (java.lang.reflect.Method m : handler.getClass().getMethods()) {
            if (m.getParameterTypes().length == 0 && m.getReturnType() == Map.class) {
                if (found != null) {
                    // More than one candidate means the shape is not what this
                    // was written against. Guessing which is which on somebody
                    // else's server is not worth a command list.
                    moan("more than one no-argument Map accessor; not guessing", null);
                    return;
                }
                found = m;
            }
        }
        if (found == null) {
            return;
        }
        found.setAccessible(true);
        Object map = found.invoke(handler);
        if (!(map instanceof Map)) {
            return;
        }
        for (Object key : new ArrayList<Object>(((Map<?, ?>) map).keySet())) {
            if (key != null) {
                into.add(String.valueOf(key).toLowerCase());
            }
        }
    }

    /**
     * Names from a BungeeCord or Waterfall proxy.
     *
     * `getCommands` hands back the registry's entries, and each entry's key is
     * the name the proxy answers to — so the command objects never have to be
     * inspected at all.
     */
    private static void bungeeNames(java.util.Set<String> into) {
        Object manager = readHook("bungee");
        if (manager == null) {
            return;
        }
        Object entries = call(manager, "getCommands");
        if (!(entries instanceof Collection)) {
            return;
        }
        for (Object entry : new ArrayList<Object>((Collection<?>) entries)) {
            if (entry instanceof Map.Entry) {
                Object key = ((Map.Entry<?, ?>) entry).getKey();
                if (key != null) {
                    into.add(String.valueOf(key).toLowerCase());
                }
            }
        }
    }

    private static Object readHook(String field) {
        try {
            Class<?> hook = Class.forName("geode.probe.Hook", false, null);
            return hook.getField(field).get(null);
        } catch (Throwable t) {
            return null;
        }
    }

    private static String render(Object root, Map<Object, List<String>> paths) {
        StringBuilder sb = new StringBuilder(1 << 16);
        int[] budget = {MAX_NODES};
        sb.append('{');
        sb.append("\"_probe\":{\"format\":").append(FORMAT)
          .append(",\"nodes\":").append(paths.size()).append('}');
        sb.append(",\"type\":\"root\"");
        appendChildren(sb, root, paths, 0, budget);
        sb.append('}');
        return sb.toString();
    }

    private static void appendChildren(StringBuilder sb, Object node,
                                       Map<Object, List<String>> paths, int depth, int[] budget) {
        if (depth >= MAX_DEPTH || budget[0] <= 0) {
            return;
        }
        Collection<Object> kids = childrenOf(node);
        if (kids.isEmpty()) {
            return;
        }
        sb.append(",\"children\":{");
        boolean first = true;
        for (Object child : kids) {
            if (budget[0]-- <= 0) {
                break;
            }
            Object nameObj = call(child, "getName");
            String name = nameObj == null ? null : String.valueOf(nameObj);
            if (name == null) {
                continue;
            }
            if (!first) {
                sb.append(',');
            }
            first = false;
            quote(sb, name);
            sb.append(":{");
            appendNode(sb, child, paths, depth, budget);
            sb.append('}');
        }
        sb.append('}');
    }

    private static void appendNode(StringBuilder sb, Object node,
                                   Map<Object, List<String>> paths, int depth, int[] budget) {
        boolean argument = isArgument(node);
        sb.append("\"type\":\"").append(argument ? "argument" : "literal").append('"');
        if (call(node, "getCommand") != null) {
            sb.append(",\"executable\":true");
        }
        if (argument) {
            appendParser(sb, node);
        }
        Object redirect = call(node, "getRedirect");
        if (redirect != null) {
            List<String> target = paths.get(redirect);
            if (target != null) {
                sb.append(",\"redirect\":[");
                for (int i = 0; i < target.size(); i++) {
                    if (i > 0) {
                        sb.append(',');
                    }
                    quote(sb, target.get(i));
                }
                sb.append(']');
            }
        }
        appendChildren(sb, node, paths, depth + 1, budget);
    }

    private static boolean isArgument(Object node) {
        for (Class<?> c = node.getClass(); c != null; c = c.getSuperclass()) {
            if ("com.mojang.brigadier.tree.ArgumentCommandNode".equals(c.getName())) {
                return true;
            }
        }
        return false;
    }

    /**
     * What kind of argument this is, as far as can honestly be said.
     *
     * Brigadier's own six primitives are named outright: they live in the
     * unobfuscated library, so their class names mean the same thing
     * everywhere. Minecraft's argument types are a different matter — their
     * class names are obfuscated on vanilla and intermediary on Fabric — so
     * the class name is reported as-is under a different key and the reader
     * decides whether it recognises it. Guessing "minecraft:entity" from a
     * class called {@code cy$a} is not something to do on a server console.
     */
    private static void appendParser(StringBuilder sb, Object node) {
        Object type = call(node, "getType");
        if (type == null) {
            return;
        }
        String cls = type.getClass().getName();
        String brigadier = BRIGADIER_PARSERS.get(cls);
        if (brigadier != null) {
            sb.append(",\"parser\":\"").append(brigadier).append('"');
        } else {
            sb.append(",\"parserClass\":");
            quote(sb, cls);
        }
    }

    private static final Map<String, String> BRIGADIER_PARSERS = new HashMap<String, String>();
    static {
        String p = "com.mojang.brigadier.arguments.";
        BRIGADIER_PARSERS.put(p + "BoolArgumentType", "brigadier:bool");
        BRIGADIER_PARSERS.put(p + "DoubleArgumentType", "brigadier:double");
        BRIGADIER_PARSERS.put(p + "FloatArgumentType", "brigadier:float");
        BRIGADIER_PARSERS.put(p + "IntegerArgumentType", "brigadier:integer");
        BRIGADIER_PARSERS.put(p + "LongArgumentType", "brigadier:long");
        BRIGADIER_PARSERS.put(p + "StringArgumentType", "brigadier:string");
    }

    private static void quote(StringBuilder sb, String s) {
        sb.append('"');
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '"':  sb.append("\\\""); break;
                case '\\': sb.append("\\\\"); break;
                case '\n': sb.append("\\n"); break;
                case '\r': sb.append("\\r"); break;
                case '\t': sb.append("\\t"); break;
                default:
                    if (c < 0x20 || c == 0x7f) {
                        sb.append(String.format("\\u%04x", (int) c));
                    } else {
                        sb.append(c);
                    }
            }
        }
        sb.append('"');
    }

    /** Replace the file in one step, so a reader never sees half a tree. */
    private static boolean write(String json) {
        try {
            Path parent = out.getParent();
            if (parent != null) {
                Files.createDirectories(parent);
            }
            Path tmp = out.resolveSibling(out.getFileName() + ".tmp");
            Files.write(tmp, json.getBytes("UTF-8"));
            try {
                Files.move(tmp, out, StandardCopyOption.ATOMIC_MOVE,
                        StandardCopyOption.REPLACE_EXISTING);
            } catch (IOException atomicUnsupported) {
                Files.move(tmp, out, StandardCopyOption.REPLACE_EXISTING);
            }
            return true;
        } catch (Throwable t) {
            moan("could not write the tree", t);
            return false;
        }
    }

    /**
     * Complain only to whoever asked for complaints.
     *
     * Silent by default and on stderr when not: the server's stdout is a
     * console somebody is reading, and the whole point of this is to stop
     * cluttering it.
     */
    private static void moan(String what, Throwable t) {
        if (!debug) {
            return;
        }
        try {
            System.err.println("[geode-probe] " + what);
            if (t != null) {
                t.printStackTrace();
            }
        } catch (Throwable ignored) {
            // Reporting a problem must not become one.
        }
    }
}
