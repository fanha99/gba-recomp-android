package com.gbarecomp.port;

import android.content.Context;
import android.opengl.GLES20;
import android.opengl.GLSurfaceView;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;
import java.util.concurrent.atomic.AtomicInteger;

import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

/**
 * The game, on a surface.
 *
 * The GL thread is the emulation thread: it runs a frame, uploads the 240x160
 * result as a texture and hands the frame's samples to the audio sink, which
 * blocks until the speaker has room and so sets the pace. Nothing else runs
 * here, and the UI thread is never asked to wait for a frame.
 */
final class GameView extends GLSurfaceView implements GLSurfaceView.Renderer {
    private static final int WIDTH = 240;
    private static final int HEIGHT = 160;

    private final long handle;
    private final AtomicInteger touch;
    private final AtomicInteger physical;
    private final Audio audio;

    private final ByteBuffer pixels = ByteBuffer
            .allocateDirect(WIDTH * HEIGHT * 4)
            .order(ByteOrder.nativeOrder());
    private final short[] samples = new short[Audio.FRAME_SHORTS];

    private int program;
    private int texture;
    private int posAttr;
    private int texAttr;
    private FloatBuffer quad;
    private FloatBuffer uv;
    private boolean pinned;

    GameView(Context context, long handle, AtomicInteger touch, AtomicInteger physical,
             Audio audio) {
        super(context);
        this.handle = handle;
        this.touch = touch;
        this.physical = physical;
        this.audio = audio;
        setEGLContextClientVersion(2);
        setRenderer(this);
        setRenderMode(RENDERMODE_CONTINUOUSLY);
    }

    @Override
    public void onSurfaceCreated(GL10 unused, EGLConfig config) {
        program = buildProgram();
        posAttr = GLES20.glGetAttribLocation(program, "pos");
        texAttr = GLES20.glGetAttribLocation(program, "tex");

        int[] ids = new int[1];
        GLES20.glGenTextures(1, ids, 0);
        texture = ids[0];
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, texture);
        // Nearest: this is a 240x160 image on a 1080p screen, and a blurred
        // pixel grid looks worse than a sharp one.
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MIN_FILTER,
                GLES20.GL_NEAREST);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MAG_FILTER,
                GLES20.GL_NEAREST);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_WRAP_S,
                GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_WRAP_T,
                GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, WIDTH, HEIGHT, 0,
                GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, null);

        quad = floats(new float[]{-1, -1, 1, -1, -1, 1, 1, 1});
        // Flipped vertically: the framebuffer's first row is the top one.
        uv = floats(new float[]{0, 1, 1, 1, 0, 0, 1, 0});
        GLES20.glClearColor(0f, 0f, 0f, 1f);
    }

    @Override
    public void onSurfaceChanged(GL10 unused, int width, int height) {
        // Letterbox to 3:2 rather than stretch: the aspect ratio is part of
        // how these games were drawn.
        float scale = Math.min(width / (float) WIDTH, height / (float) HEIGHT);
        int w = Math.max(1, (int) (WIDTH * scale));
        int h = Math.max(1, (int) (HEIGHT * scale));
        GLES20.glViewport((width - w) / 2, (height - h) / 2, w, h);
    }

    @Override
    public void onDrawFrame(GL10 unused) {
        if (!pinned) {
            // Worth 20-40% on a big.LITTLE phone, and this is the thread that
            // matters, so it has to happen here rather than in onCreate.
            Native.pinBigCores();
            pinned = true;
        }

        int keys = Native.NONE & ~(touch.get() | physical.get());
        int count = Native.frame(handle, keys, pixels, samples);

        pixels.position(0);
        GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT);
        GLES20.glUseProgram(program);
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, texture);
        GLES20.glTexSubImage2D(GLES20.GL_TEXTURE_2D, 0, 0, 0, WIDTH, HEIGHT,
                GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, pixels);

        GLES20.glEnableVertexAttribArray(posAttr);
        GLES20.glVertexAttribPointer(posAttr, 2, GLES20.GL_FLOAT, false, 0, quad);
        GLES20.glEnableVertexAttribArray(texAttr);
        GLES20.glVertexAttribPointer(texAttr, 2, GLES20.GL_FLOAT, false, 0, uv);
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4);

        if (count > 0) {
            audio.write(samples, count);
        }
    }

    private static FloatBuffer floats(float[] values) {
        FloatBuffer b = ByteBuffer.allocateDirect(values.length * 4)
                .order(ByteOrder.nativeOrder())
                .asFloatBuffer();
        b.put(values).position(0);
        return b;
    }

    private static int buildProgram() {
        int vertex = shader(GLES20.GL_VERTEX_SHADER,
                "attribute vec2 pos;\n"
                        + "attribute vec2 tex;\n"
                        + "varying vec2 uv;\n"
                        + "void main() {\n"
                        + "  uv = tex;\n"
                        + "  gl_Position = vec4(pos, 0.0, 1.0);\n"
                        + "}\n");
        int fragment = shader(GLES20.GL_FRAGMENT_SHADER,
                "precision mediump float;\n"
                        + "varying vec2 uv;\n"
                        + "uniform sampler2D img;\n"
                        + "void main() {\n"
                        + "  gl_FragColor = texture2D(img, uv);\n"
                        + "}\n");
        int program = GLES20.glCreateProgram();
        GLES20.glAttachShader(program, vertex);
        GLES20.glAttachShader(program, fragment);
        GLES20.glLinkProgram(program);
        int[] ok = new int[1];
        GLES20.glGetProgramiv(program, GLES20.GL_LINK_STATUS, ok, 0);
        if (ok[0] == 0) {
            throw new IllegalStateException("shader link: " + GLES20.glGetProgramInfoLog(program));
        }
        return program;
    }

    private static int shader(int type, String source) {
        int id = GLES20.glCreateShader(type);
        GLES20.glShaderSource(id, source);
        GLES20.glCompileShader(id);
        int[] ok = new int[1];
        GLES20.glGetShaderiv(id, GLES20.GL_COMPILE_STATUS, ok, 0);
        if (ok[0] == 0) {
            throw new IllegalStateException("shader compile: " + GLES20.glGetShaderInfoLog(id));
        }
        return id;
    }
}
