package com.gbarecomp.port;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.view.MotionEvent;
import android.view.View;

import java.util.concurrent.atomic.AtomicInteger;

/**
 * On-screen controls, drawn over the game.
 *
 * Deliberately plain: translucent zones sized from the screen, hit-tested
 * against every live pointer each event. The directions are one cross-shaped
 * group rather than four separate buttons so diagonals work, which matters for
 * most games on this machine.
 */
final class Pad extends View {
    /** Taps that are commands rather than game input. */
    interface Actions {
        void onFastForwardToggled();

        void onMenu();
    }

    private final AtomicInteger held;
    private final Actions actions;
    private boolean fastForward;
    private final Paint fill = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint label = new Paint(Paint.ANTI_ALIAS_FLAG);

    private final RectF dpad = new RectF();
    private final RectF a = new RectF();
    private final RectF b = new RectF();
    private final RectF start = new RectF();
    private final RectF select = new RectF();
    private final RectF l = new RectF();
    private final RectF r = new RectF();
    private final RectF ff = new RectF();
    private final RectF menu = new RectF();

    private boolean visible = true;

    Pad(Context context, AtomicInteger held, Actions actions) {
        super(context);
        this.held = held;
        this.actions = actions;
        fill.setColor(0x33FFFFFF);
        label.setColor(0x99FFFFFF);
        label.setTextAlign(Paint.Align.CENTER);
    }

    void setFastForward(boolean value) {
        fastForward = value;
        invalidate();
    }

    void setControlsVisible(boolean show) {
        visible = show;
        invalidate();
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        float unit = Math.min(w, h) * 0.30f;      // d-pad cross span
        float button = Math.min(w, h) * 0.13f;    // A and B
        float margin = Math.min(w, h) * 0.06f;

        dpad.set(margin, h - margin - unit, margin + unit, h - margin);

        float bx = w - margin - button * 1.3f;
        float by = h - margin - button;
        a.set(bx, by - button * 1.3f, bx + button, by - button * 0.3f);
        b.set(bx - button * 1.25f, by - button * 0.6f, bx - button * 0.25f, by + button * 0.4f);

        float smallW = Math.min(w, h) * 0.16f;
        float smallH = Math.min(w, h) * 0.07f;
        float cx = w / 2f;
        select.set(cx - smallW - margin / 2, h - margin - smallH, cx - margin / 2, h - margin);
        start.set(cx + margin / 2, h - margin - smallH, cx + smallW + margin / 2, h - margin);

        l.set(margin, margin, margin + smallW * 1.2f, margin + smallH);
        r.set(w - margin - smallW * 1.2f, margin, w - margin, margin + smallH);

        // Commands, kept near the top edge and away from the thumbs.
        float commandW = smallW * 0.8f;
        ff.set(cx - commandW - margin / 2, margin, cx - margin / 2, margin + smallH);
        menu.set(cx + margin / 2, margin, cx + commandW + margin / 2, margin + smallH);

        label.setTextSize(smallH * 0.75f);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        if (!visible) {
            return;
        }
        // The d-pad: a cross, so the dead corners are visibly dead.
        float third = dpad.width() / 3f;
        canvas.drawRoundRect(new RectF(dpad.left + third, dpad.top,
                dpad.right - third, dpad.bottom), third * 0.3f, third * 0.3f, fill);
        canvas.drawRoundRect(new RectF(dpad.left, dpad.top + third,
                dpad.right, dpad.bottom - third), third * 0.3f, third * 0.3f, fill);

        canvas.drawOval(a, fill);
        canvas.drawOval(b, fill);
        text(canvas, a, "A");
        text(canvas, b, "B");

        for (RectF rect : new RectF[]{start, select, l, r, menu}) {
            canvas.drawRoundRect(rect, rect.height() / 2, rect.height() / 2, fill);
        }
        // Fast-forward stays lit while it is on, so nobody wonders why the
        // game is silent and racing.
        fill.setColor(fastForward ? 0x66FFFFFF : 0x33FFFFFF);
        canvas.drawRoundRect(ff, ff.height() / 2, ff.height() / 2, fill);
        fill.setColor(0x33FFFFFF);

        text(canvas, start, "START");
        text(canvas, select, "SELECT");
        text(canvas, l, "L");
        text(canvas, r, "R");
        text(canvas, ff, ">>");
        text(canvas, menu, "MENU");
    }

    private void text(Canvas canvas, RectF rect, String s) {
        canvas.drawText(s, rect.centerX(),
                rect.centerY() + label.getTextSize() * 0.35f, label);
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        int pressed = 0;
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
            // Commands fire once, on the way down, rather than being held.
            float x = event.getX(event.getActionIndex());
            float y = event.getY(event.getActionIndex());
            if (ff.contains(x, y)) {
                fastForward = !fastForward;
                actions.onFastForwardToggled();
                invalidate();
            } else if (menu.contains(x, y)) {
                actions.onMenu();
            }
        }
        boolean releasing = action == MotionEvent.ACTION_UP
                || action == MotionEvent.ACTION_CANCEL;
        if (!releasing) {
            for (int i = 0; i < event.getPointerCount(); i++) {
                if (action == MotionEvent.ACTION_POINTER_UP
                        && i == event.getActionIndex()) {
                    continue; // this finger is leaving
                }
                pressed |= hit(event.getX(i), event.getY(i));
            }
        }
        this.held.set(pressed);
        return true;
    }

    private int hit(float x, float y) {
        int held = 0;
        if (dpad.contains(x, y)) {
            float third = dpad.width() / 3f;
            if (x < dpad.left + third) {
                held |= Native.LEFT;
            } else if (x > dpad.right - third) {
                held |= Native.RIGHT;
            }
            if (y < dpad.top + third) {
                held |= Native.UP;
            } else if (y > dpad.bottom - third) {
                held |= Native.DOWN;
            }
        }
        if (a.contains(x, y)) {
            held |= Native.A;
        }
        if (b.contains(x, y)) {
            held |= Native.B;
        }
        if (start.contains(x, y)) {
            held |= Native.START;
        }
        if (select.contains(x, y)) {
            held |= Native.SELECT;
        }
        if (l.contains(x, y)) {
            held |= Native.L;
        }
        if (r.contains(x, y)) {
            held |= Native.R;
        }
        return held;
    }
}
