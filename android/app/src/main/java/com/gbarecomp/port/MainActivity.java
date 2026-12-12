package com.gbarecomp.port;

import android.app.Activity;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.Window;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * The library: import images, then pick one to play.
 *
 * Any image works, which is the whole point of this port - there is no list of
 * supported games, no per-title patch and no bundled content. An image is
 * copied into the app's own storage because its label file lives beside it,
 * and because a document picker URI does not survive a reboot.
 */
public class MainActivity extends Activity {
    private static final int REQUEST_PICK = 1;

    private LinearLayout list;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        // One title is enough: the activity draws its own.
        requestWindowFeature(Window.FEATURE_NO_TITLE);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(0xFF101014);
        int pad = dp(16);
        root.setPadding(pad, pad * 2, pad, pad);

        TextView title = new TextView(this);
        title.setText("GBA Recomp");
        title.setTextColor(Color.WHITE);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 24);
        root.addView(title);

        TextView blurb = new TextView(this);
        blurb.setText("Translates a game to native ARM64 code on this phone, "
                + "then runs the translation. The first launch of a game takes "
                + "a while; later ones are immediate.");
        blurb.setTextColor(0xFF9AA0A6);
        blurb.setPadding(0, dp(6), 0, dp(14));
        root.addView(blurb);

        Button pick = new Button(this);
        pick.setText("Import a game image");
        pick.setOnClickListener(v -> pickRom());
        root.addView(pick);

        TextView heading = new TextView(this);
        heading.setText("Library");
        heading.setTextColor(0xFF9AA0A6);
        heading.setPadding(0, dp(18), 0, dp(6));
        root.addView(heading);

        list = new LinearLayout(this);
        list.setOrientation(LinearLayout.VERTICAL);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(list);
        root.addView(scroll, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f));

        setContentView(root);
    }

    @Override
    protected void onResume() {
        super.onResume();
        refresh();
    }

    private void refresh() {
        list.removeAllViews();
        List<File> roms = roms();
        if (roms.isEmpty()) {
            TextView empty = new TextView(this);
            empty.setText("Nothing imported yet.");
            empty.setTextColor(0xFF6B7075);
            list.addView(empty);
            return;
        }
        for (File rom : roms) {
            Button b = new Button(this);
            b.setAllCaps(false);
            b.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
            b.setText(rom.getName() + "\n" + describe(rom));
            b.setOnClickListener(v -> play(rom));
            b.setOnLongClickListener(v -> confirmForget(rom));
            list.addView(b);
        }
    }

    /** What we already know about a game, without opening it. */
    private String describe(File rom) {
        long mib = rom.length() / (1024 * 1024);
        File[] cached = new File(getFilesDir(), "cache").listFiles();
        long translation = 0;
        if (cached != null) {
            for (File f : cached) {
                // Cache files are named <sha16>-<labelDigest>.so; matching on
                // size alone would be wrong, so this only reports the total.
                translation += f.length();
            }
        }
        String line = mib + " MiB image";
        if (new File(rom.getPath() + ".labels").isFile()) {
            line += ", has learned entry points";
        }
        if (translation > 0) {
            line += ", " + (translation / (1024 * 1024)) + " MiB of translations cached";
        }
        return line;
    }

    private boolean confirmForget(File rom) {
        new android.app.AlertDialog.Builder(this)
                .setTitle(rom.getName())
                .setMessage("Remove this image from the library? Its save file and "
                        + "what it has learned are kept.")
                .setNegativeButton("Cancel", null)
                .setPositiveButton("Remove", (d, w) -> {
                    if (rom.delete()) {
                        refresh();
                    }
                })
                .show();
        return true;
    }

    private void play(File rom) {
        Intent i = new Intent(this, GameActivity.class);
        i.putExtra(GameActivity.EXTRA_ROM, rom.getAbsolutePath());
        startActivity(i);
    }

    private List<File> roms() {
        File dir = new File(getFilesDir(), "roms");
        File[] files = dir.listFiles((d, name) -> {
            String n = name.toLowerCase();
            return n.endsWith(".gba") || n.endsWith(".agb") || n.endsWith(".bin");
        });
        List<File> out = new ArrayList<>();
        if (files != null) {
            Arrays.sort(files, (a, b) -> a.getName().compareToIgnoreCase(b.getName()));
            out.addAll(Arrays.asList(files));
        }
        return out;
    }

    private void pickRom() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("*/*");
        i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        startActivityForResult(i, REQUEST_PICK);
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != REQUEST_PICK || result != RESULT_OK || data == null) {
            return;
        }
        List<Uri> uris = new ArrayList<>();
        if (data.getClipData() != null) {
            for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                uris.add(data.getClipData().getItemAt(i).getUri());
            }
        } else if (data.getData() != null) {
            uris.add(data.getData());
        }
        int copied = 0;
        for (Uri uri : uris) {
            try {
                copy(uri);
                copied++;
            } catch (IOException e) {
                Toast.makeText(this, "Could not import: " + e.getMessage(),
                        Toast.LENGTH_LONG).show();
            }
        }
        if (copied > 0) {
            Toast.makeText(this, "Imported " + copied, Toast.LENGTH_SHORT).show();
        }
        refresh();
    }

    private void copy(Uri uri) throws IOException {
        String name = displayName(uri);
        File dir = new File(getFilesDir(), "roms");
        if (!dir.isDirectory() && !dir.mkdirs()) {
            throw new IOException("cannot create " + dir);
        }
        File out = new File(dir, name);
        // Copy to a temporary name first: a half-copied image that looks like
        // a real one would fail later in a much more confusing place.
        File part = new File(dir, name + ".part");
        try (InputStream in = getContentResolver().openInputStream(uri);
             OutputStream os = new FileOutputStream(part)) {
            if (in == null) {
                throw new IOException("cannot read the document");
            }
            byte[] buf = new byte[1 << 16];
            int n;
            while ((n = in.read(buf)) > 0) {
                os.write(buf, 0, n);
            }
        }
        if (!part.renameTo(out)) {
            throw new IOException("cannot finish writing " + out.getName());
        }
    }

    private String displayName(Uri uri) {
        try (Cursor c = getContentResolver().query(uri, null, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int col = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (col >= 0) {
                    String name = c.getString(col);
                    if (name != null && !name.isEmpty()) {
                        return name.replace('/', '_');
                    }
                }
            }
        } catch (Exception ignored) {
            // Fall through to a generated name.
        }
        return "game-" + System.currentTimeMillis() + ".gba";
    }

    private int dp(int value) {
        return (int) (value * getResources().getDisplayMetrics().density);
    }
}
