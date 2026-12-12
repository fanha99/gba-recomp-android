package com.gbarecomp.port;

import java.nio.ByteBuffer;

/**
 * The whole native surface. Everything below this class is Rust: the ARM
 * decoder, the machine model, on-device translation with libtcc, dispatch,
 * saves and the label file. Everything above it is a surface to draw on, an
 * audio sink and where a finger is.
 *
 * One game at a time; {@code handle} is an opaque pointer. {@link #frame} must
 * be called from a single thread (the GL thread), while {@link #status} is
 * safe from anywhere.
 */
public final class Native {
    static {
        System.loadLibrary("gba_android");
    }

    private Native() {
    }

    /** Opens an image. Returns a handle, or 0 on failure (see {@link #status}). */
    public static native long open(String romPath, String dataDir);

    /**
     * Translates the game, or loads a translation made earlier. Blocking and
     * slow on a first run - seconds to tens of seconds. Returns 1 if the game
     * will run translated, 0 if it will be interpreted (still correct, just
     * slower).
     */
    public static native int prepare(long handle);

    /** {@code phase|done|total|detail}. Safe to poll from the UI thread. */
    public static native String status();

    /**
     * Runs one video frame. Fills {@code pixels} (a direct buffer, RGBA8888,
     * 240x160) and returns how many 16-bit samples were written into
     * {@code audio} (interleaved stereo at 65536 Hz), or -1 on error.
     */
    public static native int frame(long handle, int keys, ByteBuffer pixels, short[] audio);

    /** {@code title|code|sha|saveBytes|blocks|nativeShare}. */
    public static native String info(long handle);

    /** {@code fps|speedVsRealTime|nativeShare|fallbackSites|rssMiB}. */
    public static native String stats(long handle);

    /**
     * Writes the whole machine into a slot (0-based). Returns a message for
     * the player, starting with {@code ok } or {@code error }.
     *
     * Touches the machine, so it must be called from the thread that calls
     * {@link #frame} - see {@link Emulator#post}.
     */
    public static native String saveState(long handle, int slot);

    /** Restores a slot. Same protocol as {@link #saveState}. */
    public static native String loadState(long handle, int slot);

    /** {@code slot|frames|unixSeconds|bytes} per slot, {@code ;} between. */
    public static native String stateSlots(long handle);

    /** Flushes the save and records what this session learned. */
    public static native int finish(long handle);

    /** Frees the engine. The handle must not be used afterwards. */
    public static native void close(long handle);

    /** Pins the calling thread to the fastest cores; returns what it did. */
    public static native String pinBigCores();

    /** GBA key bits, active low: 0x3FF means nothing held. */
    public static final int A = 1, B = 1 << 1, SELECT = 1 << 2, START = 1 << 3,
            RIGHT = 1 << 4, LEFT = 1 << 5, UP = 1 << 6, DOWN = 1 << 7,
            R = 1 << 8, L = 1 << 9, NONE = 0x3FF;
}
