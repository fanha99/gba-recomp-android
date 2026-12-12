package com.gbarecomp.port;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.os.Build;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.view.MotionEvent;
import android.view.View;

import java.util.concurrent.atomic.AtomicInteger;

/**
 * On-screen controls, drawn over the game.
 *
 * The look follows the FFTARecomp port (MIT, Jorge.R), which solved this
 * nicely: parchment and ink rather than the usual grey circles, and a d-pad
 * of four petals instead of a cross. Rebuilt here on a plain Canvas, because
 * this app has no Compose and no AndroidX to draw it with.
 *
 * The petals are the picture, not the hit test. Four shapes with gaps between
 * them cannot produce a diagonal, and plenty of games need one, so a press is
 * resolved by angle from the centre into eight directions and the petals are
 * then lit to match.
 */
final class Pad extends View {
    /** Taps that are commands rather than game input. */
    interface Actions {
        void onFastForwardToggled();

        void onMenu();

        /** +1 larger, -1 smaller. */
        void onZoom(int direction);
    }

    private static final int INK = 0xFF302519;
    private static final int PAPER = 0xFFF6EBD0;
    private static final int GOLD = 0xFFB68B35;
    private static final float OPACITY = 0.78f;

    private final AtomicInteger held;
    private final Actions actions;
    private final Vibrator vibrator;
    private boolean fastForward;
    private boolean visible = true;
    private boolean haptics = true;
    private int pressedKeys;
    private int pressedCommands;
    private int lastHeld;

    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint stroke = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint label = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint arrowInk = new Paint(Paint.ANTI_ALIAS_FLAG);

    private float density = 3f;
    private final RectF dpad = new RectF();
    private final RectF a = new RectF();
    private final RectF b = new RectF();
    private final RectF start = new RectF();
    private final RectF select = new RectF();
    private final RectF l = new RectF();
    private final RectF r = new RectF();
    private final RectF ff = new RectF();
    private final RectF menu = new RectF();
    private final RectF zoomIn = new RectF();
    private final RectF zoomOut = new RectF();

    /** One per direction, already rotated into place: drawn, never hit-tested. */
    private final Path[] petals = new Path[4];
    private final Path[] arrows = new Path[4];
    private static final int[] PETAL_KEY = {Native.UP, Native.RIGHT, Native.DOWN, Native.LEFT};

    private static final int CMD_FF = 1, CMD_MENU = 2, CMD_IN = 4, CMD_OUT = 8;

    Pad(Context context, AtomicInteger held, Actions actions) {
        super(context);
        this.held = held;
        this.actions = actions;
        this.vibrator = (Vibrator) context.getSystemService(Context.VIBRATOR_SERVICE);
        stroke.setStyle(Paint.Style.STROKE);
        label.setTextAlign(Paint.Align.CENTER);
        label.setFakeBoldText(true);
        arrowInk.setColor(alpha(0xFFFFFFFF, OPACITY));
    }

    void setFastForward(boolean value) {
        fastForward = value;
        invalidate();
    }

    void setControlsVisible(boolean show) {
        visible = show;
        invalidate();
    }

    void setHaptics(boolean on) {
        haptics = on;
    }

    boolean hasHaptics() {
        return haptics;
    }

    private static int alpha(int color, float factor) {
        int a = Math.round(((color >>> 24) & 0xFF) * factor);
        return (a << 24) | (color & 0xFFFFFF);
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        density = getResources().getDisplayMetrics().density;
        float pad = dp(8);
        float left = pad, top = pad, right = w - pad, bottom = h - pad;
        float availableW = right - left, availableH = bottom - top;

        // Anchors are fractions of the room a control has to move in, which
        // is how the original keeps the same arrangement on any screen.
        place(l, left, top, availableW, availableH, 84, 42, 0f, 0f);
        place(r, left, top, availableW, availableH, 84, 42, 1f, 0f);
        place(menu, left, top, availableW, availableH, 86, 40, 0.5f, 0f);
        place(dpad, left, top, availableW, availableH, 150, 150, 0f, 0.98f);
        place(b, left, top, availableW, availableH, 62, 62, 0.87f, 0.98f);
        place(a, left, top, availableW, availableH, 68, 68, 0.995f, 0.855f);
        place(zoomIn, left, top, availableW, availableH, 42, 42, 1f, 0.33f);
        place(zoomOut, left, top, availableW, availableH, 42, 42, 1f, 0.46f);

        // Select, start and fast-forward share one centred row with equal gaps.
        float pillW = dp(66), pillH = dp(36), gap = dp(10);
        float rowLeft = left + (availableW - (pillW * 3 + gap * 2)) / 2f;
        float rowTop = bottom - pillH;
        select.set(rowLeft, rowTop, rowLeft + pillW, bottom);
        start.set(select.right + gap, rowTop, select.right + gap + pillW, bottom);
        ff.set(start.right + gap, rowTop, start.right + gap + pillW, bottom);

        buildPetals();
        label.setTextSize(dp(12));
        stroke.setStrokeWidth(Math.max(1f, dp(1)));
    }

    private float dp(float value) {
        return value * density;
    }

    private void place(RectF out, float left, float top, float availableW, float availableH,
                       float wDp, float hDp, float anchorX, float anchorY) {
        float w = dp(wDp), h = dp(hDp);
        float x = left + anchorX * Math.max(0f, availableW - w);
        float y = top + anchorY * Math.max(0f, availableH - h);
        out.set(x, y, x + w, y + h);
    }

    /** The petal and its arrow, from the original's bezier outline. */
    private void buildPetals() {
        float side = Math.min(dpad.width(), dpad.height());
        Path petal = new Path();
        petal.moveTo(.50f * side, .45f * side);
        petal.cubicTo(.43f * side, .40f * side, .37f * side, .35f * side, .365f * side, .27f * side);
        petal.lineTo(.365f * side, .055f * side);
        petal.cubicTo(.365f * side, .025f * side, .385f * side, 0f, .415f * side, 0f);
        petal.lineTo(.585f * side, 0f);
        petal.cubicTo(.615f * side, 0f, .635f * side, .025f * side, .635f * side, .055f * side);
        petal.lineTo(.635f * side, .27f * side);
        petal.cubicTo(.63f * side, .35f * side, .57f * side, .40f * side, .50f * side, .45f * side);
        petal.close();

        Path arrow = new Path();
        arrow.moveTo(.50f * side, .12f * side);
        arrow.lineTo(.415f * side, .235f * side);
        arrow.lineTo(.585f * side, .235f * side);
        arrow.close();

        for (int i = 0; i < 4; i++) {
            Matrix m = new Matrix();
            m.postRotate(i * 90f, side / 2f, side / 2f);
            m.postTranslate(dpad.left, dpad.top);
            petals[i] = new Path();
            petal.transform(m, petals[i]);
            arrows[i] = new Path();
            arrow.transform(m, arrows[i]);
        }
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (!visible) {
            return;
        }
        for (int i = 0; i < 4; i++) {
            boolean active = (pressedKeys & PETAL_KEY[i]) != 0;
            fill.setColor(alpha(active ? GOLD : INK, OPACITY));
            canvas.drawPath(petals[i], fill);
            stroke.setColor(alpha(PAPER, active ? OPACITY : OPACITY * 0.7f));
            canvas.drawPath(petals[i], stroke);
            canvas.drawPath(arrows[i], arrowInk);
        }
        key(canvas, a, "A", (pressedKeys & Native.A) != 0, false, dp(22));
        key(canvas, b, "B", (pressedKeys & Native.B) != 0, false, dp(22));
        key(canvas, l, "L", (pressedKeys & Native.L) != 0, true, dp(12));
        key(canvas, r, "R", (pressedKeys & Native.R) != 0, true, dp(12));
        key(canvas, select, "SELECT", (pressedKeys & Native.SELECT) != 0, true, dp(12));
        key(canvas, start, "START", (pressedKeys & Native.START) != 0, true, dp(12));
        key(canvas, ff, ">>", fastForward, true, dp(14));
        key(canvas, menu, "MENU", (pressedCommands & CMD_MENU) != 0, true, dp(12));
        key(canvas, zoomIn, "+", (pressedCommands & CMD_IN) != 0, true, dp(18));
        key(canvas, zoomOut, "−", (pressedCommands & CMD_OUT) != 0, true, dp(18));
    }

    /**
     * Ink on parchment, gold while held - and the two swap, so a pressed
     * button reads as pressed at a glance and from the corner of an eye.
     */
    private void key(Canvas canvas, RectF rect, String text, boolean active,
                     boolean square, float textSize) {
        float radius = dp(square ? 10 : 18);
        fill.setColor(alpha(active ? GOLD : INK, OPACITY));
        canvas.drawRoundRect(rect, radius, radius, fill);
        stroke.setColor(alpha(PAPER, active ? OPACITY : OPACITY * 0.6f));
        canvas.drawRoundRect(rect, radius, radius, stroke);
        label.setColor(alpha(active ? INK : PAPER, OPACITY + (1f - OPACITY) * 0.5f));
        label.setTextSize(textSize);
        canvas.drawText(text, rect.centerX(), rect.centerY() + textSize * 0.36f, label);
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
            float x = event.getX(event.getActionIndex());
            float y = event.getY(event.getActionIndex());
            // Commands fire once, on the way down, rather than being held.
            if (ff.contains(x, y)) {
                fastForward = !fastForward;
                actions.onFastForwardToggled();
                buzz();
            } else if (menu.contains(x, y)) {
                actions.onMenu();
                buzz();
            } else if (zoomIn.contains(x, y)) {
                actions.onZoom(+1);
                buzz();
            } else if (zoomOut.contains(x, y)) {
                actions.onZoom(-1);
                buzz();
            }
        }
        int pressed = 0;
        boolean releasing = action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL;
        if (!releasing) {
            for (int i = 0; i < event.getPointerCount(); i++) {
                if (action == MotionEvent.ACTION_POINTER_UP && i == event.getActionIndex()) {
                    continue; // this finger is leaving
                }
                pressed |= hit(event.getX(i), event.getY(i));
            }
        }
        if (pressed != lastHeld) {
            if ((pressed & ~lastHeld) != 0) {
                buzz();
            }
            lastHeld = pressed;
            pressedKeys = pressed;
            invalidate();
        }
        held.set(pressed);
        return true;
    }

    private void buzz() {
        if (!haptics || vibrator == null || !vibrator.hasVibrator()) {
            return;
        }
        try {
            if (Build.VERSION.SDK_INT >= 26) {
                vibrator.vibrate(VibrationEffect.createOneShot(8, 60));
            } else {
                vibrator.vibrate(8);
            }
        } catch (RuntimeException e) {
            // A phone that refuses to buzz is no reason to stop a game.
            haptics = false;
        }
    }

    private int hit(float x, float y) {
        int keys = 0;
        if (dpad.contains(x, y)) {
            keys |= direction(x, y);
        }
        if (a.contains(x, y)) {
            keys |= Native.A;
        }
        if (b.contains(x, y)) {
            keys |= Native.B;
        }
        if (start.contains(x, y)) {
            keys |= Native.START;
        }
        if (select.contains(x, y)) {
            keys |= Native.SELECT;
        }
        if (l.contains(x, y)) {
            keys |= Native.L;
        }
        if (r.contains(x, y)) {
            keys |= Native.R;
        }
        return keys;
    }

    /**
     * Eight directions by angle, with a dead centre. Sectors are 45 degrees,
     * so a diagonal is simply the place where two of them meet and both keys
     * are reported - which four separate petal shapes could never do.
     */
    private int direction(float x, float y) {
        float dx = x - dpad.centerX();
        float dy = y - dpad.centerY();
        float radius = (float) Math.hypot(dx, dy);
        if (radius < dpad.width() * 0.16f) {
            return 0;
        }
        double degrees = Math.toDegrees(Math.atan2(dy, dx));
        if (degrees < 0) {
            degrees += 360;
        }
        int sector = (int) Math.round(degrees / 45.0) % 8;
        switch (sector) {
            case 0: return Native.RIGHT;
            case 1: return Native.RIGHT | Native.DOWN;
            case 2: return Native.DOWN;
            case 3: return Native.DOWN | Native.LEFT;
            case 4: return Native.LEFT;
            case 5: return Native.LEFT | Native.UP;
            case 6: return Native.UP;
            default: return Native.UP | Native.RIGHT;
        }
    }
}
