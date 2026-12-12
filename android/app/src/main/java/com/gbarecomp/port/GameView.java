package com.gbarecomp.port;

import android.content.Context;
import android.opengl.GLES20;
import android.opengl.GLSurfaceView;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;

import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

/**
 * Draws the game. Nothing else: emulation happens on {@link Emulator}'s own
 * thread, and this just shows the newest frame it has finished, repeating
 * the last one when the display gets ahead - which it does, since a Game Boy
 * Advance runs at 59.7275 Hz and a phone refreshes at 60.
 */
final class GameView extends GLSurfaceView implements GLSurfaceView.Renderer {
    private static final int WIDTH = 240;
    private static final int HEIGHT = 160;

    /** How the 240x160 picture is fitted to the screen. */
    enum Zoom {
        FIT("Fit the screen"),
        INTEGER("Whole pixels"),
        CROP("Fill, cropped"),
        STRETCH("Stretch to fill");

        final String label;

        Zoom(String label) {
            this.label = label;
        }
    }

    private final Emulator emulator;
    private volatile Zoom zoom = Zoom.FIT;
    private volatile boolean smooth;

    private int program;
    private int texture;
    private int posAttr;
    private int texAttr;
    private FloatBuffer quad;
    private FloatBuffer uv;
    private int surfaceWidth;
    private int surfaceHeight;
    private boolean viewportDirty = true;
    private boolean filterDirty = true;

    GameView(Context context, Emulator emulator) {
        super(context);
        this.emulator = emulator;
        setEGLContextClientVersion(2);
        setRenderer(this);
        setRenderMode(RENDERMODE_CONTINUOUSLY);
    }

    /** A multiplier on top of the chosen mode, from the + and - controls. */
    private volatile float magnify = 1f;

    void setZoom(Zoom value) {
        zoom = value;
        magnify = 1f;
        viewportDirty = true;
    }

    /** Step the magnification; returns where it ended up. */
    float magnifyBy(float factor) {
        magnify = Math.max(0.5f, Math.min(3f, magnify * factor));
        viewportDirty = true;
        return magnify;
    }

    Zoom zoom() {
        return zoom;
    }

    void setSmooth(boolean value) {
        smooth = value;
        filterDirty = true;
    }

    boolean smooth() {
        return smooth;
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
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_WRAP_S,
                GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_WRAP_T,
                GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, WIDTH, HEIGHT, 0,
                GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, null);
        filterDirty = true;

        quad = floats(new float[]{-1, -1, 1, -1, -1, 1, 1, 1});
        // Flipped vertically: the framebuffer's first row is the top one.
        uv = floats(new float[]{0, 1, 1, 1, 0, 0, 1, 0});
        GLES20.glClearColor(0f, 0f, 0f, 1f);
    }

    @Override
    public void onSurfaceChanged(GL10 unused, int width, int height) {
        surfaceWidth = width;
        surfaceHeight = height;
        viewportDirty = true;
    }

    /**
     * The zoom modes. Aspect ratio is part of how these games were drawn, so
     * stretching is offered but never the default; whole-pixel scaling is
     * there because a 240x160 image scaled by 4.7 shimmers at the edges.
     */
    private void applyViewport() {
        float scaleX = surfaceWidth / (float) WIDTH;
        float scaleY = surfaceHeight / (float) HEIGHT;
        int w;
        int h;
        switch (zoom) {
            case INTEGER: {
                int factor = Math.max(1, (int) Math.min(scaleX, scaleY));
                w = WIDTH * factor;
                h = HEIGHT * factor;
                break;
            }
            case CROP: {
                float scale = Math.max(scaleX, scaleY);
                w = Math.round(WIDTH * scale);
                h = Math.round(HEIGHT * scale);
                break;
            }
            case STRETCH:
                w = surfaceWidth;
                h = surfaceHeight;
                break;
            case FIT:
            default: {
                float scale = Math.min(scaleX, scaleY);
                w = Math.round(WIDTH * scale);
                h = Math.round(HEIGHT * scale);
                break;
            }
        }
        w = Math.round(w * magnify);
        h = Math.round(h * magnify);
        GLES20.glViewport((surfaceWidth - w) / 2, (surfaceHeight - h) / 2,
                Math.max(1, w), Math.max(1, h));
        viewportDirty = false;
    }

    @Override
    public void onDrawFrame(GL10 unused) {
        if (viewportDirty) {
            applyViewport();
        }
        GLES20.glClear(GLES20.GL_COLOR_BUFFER_BIT);
        GLES20.glUseProgram(program);
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, texture);
        if (filterDirty) {
            int filter = smooth ? GLES20.GL_LINEAR : GLES20.GL_NEAREST;
            GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MIN_FILTER, filter);
            GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MAG_FILTER, filter);
            filterDirty = false;
        }

        emulator.withLatestFrame(pixels ->
                GLES20.glTexSubImage2D(GLES20.GL_TEXTURE_2D, 0, 0, 0, WIDTH, HEIGHT,
                        GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, pixels));

        GLES20.glEnableVertexAttribArray(posAttr);
        GLES20.glVertexAttribPointer(posAttr, 2, GLES20.GL_FLOAT, false, 0, quad);
        GLES20.glEnableVertexAttribArray(texAttr);
        GLES20.glVertexAttribPointer(texAttr, 2, GLES20.GL_FLOAT, false, 0, uv);
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4);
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
