package com.gbarecomp.port;

import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;

/**
 * The audio sink, and also the clock.
 *
 * The engine emits samples on the GBA's own 65536 Hz PWM grid, and AudioTrack
 * accepts that rate directly, so nothing resamples here - the system mixer
 * does it on the way out, better than a hand-rolled interpolator would.
 *
 * The blocking write is deliberate: it is what paces emulation. M0 measured
 * the engine at 2.8-4.7x real hardware, so left alone the loop would race;
 * instead each frame's samples cannot be handed over until the speaker has
 * room, which holds the game at its real speed without a sleep or a timer.
 */
final class Audio {
    static final int RATE = 65536;
    /** One video frame of stereo samples, with room to spare. */
    static final int FRAME_SHORTS = (RATE / 60 + 64) * 2;

    private final AudioTrack track;

    Audio() {
        int minBytes = AudioTrack.getMinBufferSize(RATE,
                AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT);
        // Three frames of latency: enough that a slow frame does not click,
        // little enough that input still feels attached to the picture.
        int wantBytes = FRAME_SHORTS * 2 * 3;
        int bytes = Math.max(minBytes > 0 ? minBytes : 0, wantBytes);

        track = new AudioTrack.Builder()
                .setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_GAME)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                        .build())
                .setAudioFormat(new AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(RATE)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                        .build())
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(bytes)
                .build();
        track.play();
    }

    /** Hands over one frame of samples, blocking until the sink has room. */
    void write(short[] samples, int count) {
        if (count > 0) {
            track.write(samples, 0, count);
        }
    }

    void pause() {
        try {
            track.pause();
            track.flush();
        } catch (IllegalStateException ignored) {
            // Already gone; nothing to do.
        }
    }

    void resume() {
        try {
            track.play();
        } catch (IllegalStateException ignored) {
        }
    }

    void release() {
        try {
            track.stop();
        } catch (IllegalStateException ignored) {
        }
        track.release();
    }

    /** Whether the device will actually accept the GBA's native rate. */
    static boolean rateSupported() {
        return AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_STEREO,
                AudioFormat.ENCODING_PCM_16BIT) > 0;
    }

    static int preferredSystemRate(AudioManager am) {
        try {
            String s = am.getProperty(AudioManager.PROPERTY_OUTPUT_SAMPLE_RATE);
            return s == null ? 0 : Integer.parseInt(s);
        } catch (Exception e) {
            return 0;
        }
    }
}
