package com.gbarecomp.port;

import android.app.Activity;
import android.graphics.Color;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.os.Build;
import android.util.Log;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.TextView;

import java.io.File;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Playing one game.
 *
 * The first launch of a title has to translate it, which M0 measured at 8 s
 * for Final Fantasy Tactics Advance and 22 s for Fire Emblem 6 on a 2018
 * mid-range phone. That is far too long to leave a user guessing, so the work
 * happens on its own thread and this screen reports what it is doing in words
 * - including the honest part, that it is watching the game's intro to find
 * out where its code is.
 */
public class GameActivity extends Activity {
    public static final String EXTRA_ROM = "rom";

    private final AtomicInteger touchHeld = new AtomicInteger(0);
    private final AtomicInteger physicalHeld = new AtomicInteger(0);
    private final Handler ui = new Handler(Looper.getMainLooper());

    private FrameLayout root;
    private TextView banner;
    private TextView overlay;
    private GameView view;
    private Pad pad;
    private Audio audio;
    private long handle;
    private volatile boolean ready;
    private boolean statsVisible = true;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        goFullscreen();
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);

        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);

        banner = new TextView(this);
        banner.setTextColor(Color.WHITE);
        banner.setGravity(Gravity.CENTER);
        banner.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        int pad16 = (int) (16 * getResources().getDisplayMetrics().density);
        banner.setPadding(pad16, pad16, pad16, pad16);
        banner.setText("Opening...");
        root.addView(banner, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.CENTER));

        overlay = new TextView(this);
        overlay.setTextColor(0x99FFFFFF);
        overlay.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        overlay.setPadding(pad16 / 2, pad16 / 2, pad16 / 2, pad16 / 2);
        overlay.setOnClickListener(v -> {
            statsVisible = !statsVisible;
            overlay.setText("");
        });
        root.addView(overlay, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.WRAP_CONTENT,
                Gravity.TOP | Gravity.START));

        setContentView(root);
        hideBars();

        String rom = getIntent().getStringExtra(EXTRA_ROM);
        if (rom == null || !new File(rom).isFile()) {
            banner.setText("That image is no longer there.");
            return;
        }
        startPreparing(rom);
    }

    /**
     * Every pixel belongs to the game: no title bar, no status bar, and the
     * picture reaches into the display cutout. A 240x160 image needs all the
     * room it can get on a tall phone.
     */
    private void goFullscreen() {
        requestWindowFeature(Window.FEATURE_NO_TITLE);
        Window window = getWindow();
        if (Build.VERSION.SDK_INT >= 28) {
            window.getAttributes().layoutInDisplayCutoutMode = WindowManager.LayoutParams
                    .LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
        }
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false);
            // The controller only exists once there is a decor view, which is
            // not true this early in onCreate; hideBars() does it afterwards.
        } else {
            window.getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                            | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        }
    }

    /** Hide the system bars. Needs a decor view, so never from onCreate. */
    private void hideBars() {
        if (Build.VERSION.SDK_INT < 30) {
            return; // the flags set in goFullscreen() already do it
        }
        WindowInsetsController bars = getWindow().getDecorView().getWindowInsetsController();
        if (bars != null) {
            bars.hide(WindowInsets.Type.systemBars());
            bars.setSystemBarsBehavior(
                    WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        }
    }

    @Override
    public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) {
            hideBars();
        }
    }

    /**
     * Open and translate off the UI thread, reporting progress from the
     * engine's own status line.
     */
    private void startPreparing(String rom) {
        final String dataDir = getFilesDir().getAbsolutePath();
        Thread worker = new Thread(() -> {
            long h = Native.open(rom, dataDir);
            if (h == 0) {
                ui.post(() -> banner.setText("Could not open that image.\n"
                        + pretty(Native.status())));
                return;
            }
            handle = h;
            Native.prepare(h);
            ui.post(this::begin);
        }, "prepare");
        worker.start();
        poll();
    }

    /** While preparing, mirror the engine's status into the banner. */
    private void poll() {
        if (ready) {
            return;
        }
        banner.setText(pretty(Native.status()));
        ui.postDelayed(this::poll, 120);
    }

    private void begin() {
        ready = true;
        if (!Audio.rateSupported()) {
            // Nothing to be done about it here, but silence with no
            // explanation is worse than a line of text.
            overlay.setText("no audio: this device refuses " + Audio.RATE + " Hz");
        }
        audio = new Audio();
        view = new GameView(this, handle, touchHeld, physicalHeld, audio);
        pad = new Pad(this, touchHeld);
        root.addView(view, 0, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));
        root.addView(pad, 1, new FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT));
        banner.setVisibility(View.GONE);
        showStats();
    }

    /** A line of truth about how the game is actually running. */
    private void showStats() {
        if (handle == 0) {
            return;
        }
        String raw = Native.stats(handle);
        String[] s = raw.split("\\|");
        if (s.length == 4) {
            String line = String.format("%s fps  %s%% native  %s fallback sites  %s MiB",
                    s[0], s[1], s[2], s[3]);
            if (statsVisible) {
                overlay.setText(line);
            }
            // Also to logcat, so a run can be measured without reading the
            // screen - which is how every number in docs/M0.md was obtained.
            if (++statsTicks % 5 == 0) {
                Log.i("gba-recomp", "stats " + line);
            }
        }
        ui.postDelayed(this::showStats, 1000);
    }

    private int statsTicks;

    private static String pretty(String status) {
        String[] parts = status.split("\\|", 4);
        if (parts.length < 4) {
            return status;
        }
        String phase = parts[0];
        long done = parseLong(parts[1]);
        long total = Math.max(1, parseLong(parts[2]));
        String detail = parts[3];
        String headline;
        switch (phase) {
            case "loading":
                headline = "Loading";
                break;
            case "profiling":
                headline = "Studying the game (" + (done * 100 / total) + "%)";
                break;
            case "analyzing":
                headline = "Working out what to translate";
                break;
            case "compiling":
                headline = "Translating to native code (" + (done * 100 / total) + "%)";
                break;
            case "ready":
                headline = "Ready";
                break;
            case "interpreting":
                headline = "Running without translation";
                break;
            case "failed":
                headline = "Failed";
                break;
            default:
                headline = phase;
        }
        return detail.isEmpty() ? headline : headline + "\n" + detail;
    }

    private static long parseLong(String s) {
        try {
            return Long.parseLong(s.trim());
        } catch (NumberFormatException e) {
            return 0;
        }
    }

    @Override
    public boolean onKeyDown(int code, KeyEvent event) {
        int bit = map(code);
        if (bit == 0) {
            return super.onKeyDown(code, event);
        }
        physicalHeld.set(physicalHeld.get() | bit);
        return true;
    }

    @Override
    public boolean onKeyUp(int code, KeyEvent event) {
        int bit = map(code);
        if (bit == 0) {
            return super.onKeyUp(code, event);
        }
        physicalHeld.set(physicalHeld.get() & ~bit);
        return true;
    }

    /** A physical gamepad, if one is attached. */
    private static int map(int code) {
        switch (code) {
            case KeyEvent.KEYCODE_BUTTON_A:
            case KeyEvent.KEYCODE_DPAD_CENTER:
                return Native.A;
            case KeyEvent.KEYCODE_BUTTON_B:
                return Native.B;
            case KeyEvent.KEYCODE_BUTTON_START:
                return Native.START;
            case KeyEvent.KEYCODE_BUTTON_SELECT:
                return Native.SELECT;
            case KeyEvent.KEYCODE_BUTTON_L1:
                return Native.L;
            case KeyEvent.KEYCODE_BUTTON_R1:
                return Native.R;
            case KeyEvent.KEYCODE_DPAD_UP:
                return Native.UP;
            case KeyEvent.KEYCODE_DPAD_DOWN:
                return Native.DOWN;
            case KeyEvent.KEYCODE_DPAD_LEFT:
                return Native.LEFT;
            case KeyEvent.KEYCODE_DPAD_RIGHT:
                return Native.RIGHT;
            default:
                return 0;
        }
    }

    @Override
    protected void onPause() {
        super.onPause();
        // Stop the emulation thread first, then touch the engine: the save
        // flush and the frame loop must never run at the same time.
        if (view != null) {
            view.onPause();
        }
        if (audio != null) {
            audio.pause();
        }
        if (handle != 0 && ready) {
            Native.finish(handle);
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        hideBars();
        if (audio != null) {
            audio.resume();
        }
        if (view != null) {
            view.onResume();
        }
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        if (audio != null) {
            audio.release();
            audio = null;
        }
        long h = handle;
        handle = 0;
        if (h != 0) {
            Native.close(h);
        }
    }
}
