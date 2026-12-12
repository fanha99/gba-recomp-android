package com.gbarecomp.port;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.concurrent.ConcurrentLinkedQueue;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * The emulation thread, and the only thing that decides how fast the game
 * runs.
 *
 * M1 ran the emulation on the GL thread, which put two clocks in charge of
 * one loop: the display wants 60.00 Hz and a Game Boy Advance runs at
 * 59.7275 Hz. The two drift apart by a whole frame every 3.7 seconds, and
 * what you hear when they resynchronise is the music hiccuping. Audio cannot
 * absorb that - a gap in sound is audible where a repeated video frame is
 * not.
 *
 * So emulation lives here, paced by nothing but AudioTrack refusing samples
 * faster than it can play them, and the GL thread draws whatever the newest
 * finished frame is, repeating one when it gets ahead. The engine runs
 * 2.4-4.4x faster than real time, so there is always a finished frame to
 * show.
 */
final class Emulator implements Runnable {
    /** Generous: one frame is ~1097 stereo samples, and a slow frame more. */
    private static final int SAMPLE_ROOM = 8192;

    private final long handle;
    private final Audio audio;
    private final AtomicInteger touchHeld;
    private final AtomicInteger physicalHeld;
    private final short[] samples = new short[SAMPLE_ROOM];

    /** Two frames: one being filled, one being shown. */
    private final Object swap = new Object();
    private ByteBuffer front = direct();
    private ByteBuffer back = direct();
    private boolean hasFrame;

    /**
     * Work that has to happen on this thread because it touches the machine:
     * save states, so far. The menu runs on the UI thread, and a save state
     * read from there while a frame is being emulated here would be a torn
     * one - or worse, since the engine is Rust with a single owner.
     */
    private final ConcurrentLinkedQueue<Runnable> jobs = new ConcurrentLinkedQueue<>();

    private volatile boolean running = true;
    private volatile boolean paused;
    private volatile boolean fastForward;
    private Thread thread;

    Emulator(long handle, Audio audio, AtomicInteger touchHeld, AtomicInteger physicalHeld) {
        this.handle = handle;
        this.audio = audio;
        this.touchHeld = touchHeld;
        this.physicalHeld = physicalHeld;
    }

    private static ByteBuffer direct() {
        return ByteBuffer.allocateDirect(240 * 160 * 4).order(ByteOrder.nativeOrder());
    }

    void start() {
        if (thread != null) {
            return;
        }
        running = true;
        thread = new Thread(this, "emulate");
        // Above the GL thread's priority: a late frame is a dropped sample.
        thread.setPriority(Thread.MAX_PRIORITY);
        thread.start();
    }

    void setPaused(boolean value) {
        paused = value;
    }

    void setFastForward(boolean value) {
        fastForward = value;
        // Nothing is pacing us while fast-forwarding, so the sink would fill
        // with sound the player has already heard.
        audio.setMuted(value);
    }

    boolean isFastForward() {
        return fastForward;
    }

    /**
     * Run something on the emulation thread, between two frames. Returns at
     * once; the job happens within a frame's time (a few milliseconds), or
     * when the game is unpaused if it is paused.
     */
    void post(Runnable job) {
        jobs.add(job);
    }

    private void runJobs() {
        Runnable job;
        while ((job = jobs.poll()) != null) {
            job.run();
        }
    }

    /** Stops the thread and waits for it, so the engine is idle afterwards. */
    void stop() {
        running = false;
        audio.wake();
        Thread t = thread;
        if (t != null) {
            try {
                t.join(2000);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
            thread = null;
        }
    }

    /** What the GL thread does with a finished frame. */
    interface FrameSink {
        void upload(ByteBuffer pixels);
    }

    /**
     * Show the newest finished frame, if there is one that has not been
     * shown. The upload happens under the swap lock, which can hold the
     * emulation thread for the length of a texture upload - a fraction of a
     * millisecond against four frames of buffered sound.
     *
     * @return false if no new frame was ready, and the last one still stands
     */
    boolean withLatestFrame(FrameSink sink) {
        synchronized (swap) {
            if (!hasFrame) {
                return false;
            }
            hasFrame = false;
            front.position(0);
            sink.upload(front);
            return true;
        }
    }

    @Override
    public void run() {
        Native.pinBigCores();
        while (running) {
            runJobs();
            if (paused) {
                try {
                    Thread.sleep(16);
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    return;
                }
                continue;
            }

            int keys = Native.NONE & ~(touchHeld.get() | physicalHeld.get());
            int count = Native.frame(handle, keys, back, samples);
            if (count < 0) {
                return; // the engine is gone; nothing useful left to do
            }

            synchronized (swap) {
                ByteBuffer done = back;
                back = front;
                front = done;
                hasFrame = true;
            }

            // The pacing. Muted while fast-forwarding, so this returns at
            // once and the loop runs at whatever the phone can manage.
            audio.write(samples, count);
        }
    }
}
