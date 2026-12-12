package com.gbarecomp.port;

import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.database.Cursor;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Bundle;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.util.TypedValue;
import android.view.Gravity;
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
import java.util.Collections;
import java.util.List;

/**
 * The library: point the app at a folder of game images, then pick one.
 *
 * Any image works - there is no list of supported games, no per-title patch
 * and no bundled content. The folder stays where it is, on the phone's own
 * storage or an SD card; the app holds a persistable permission for it and
 * copies only the game being played into its own storage, because the engine
 * reads a file and a document URI is not one.
 *
 * One game at a time, deliberately. The working copy and the translation of
 * the previous game are deleted when a different one is opened: nine
 * measured games come to 630 MiB of translation, and a phone should not keep
 * that for titles the player has moved on from. The expensive thing - the
 * save, the save states, what the translator learned - is keyed by image
 * hash and kept forever.
 */
public class MainActivity extends Activity {
    private static final int REQUEST_TREE = 2;
    private static final int REQUEST_IMPORT = 1;

    /** Where the working copy of the game being played lives. */
    private static final String CURRENT = "current";

    private SharedPreferences prefs;
    private LinearLayout list;
    private TextView folderLine;
    private TextView status;
    private boolean busy;

    /** One game, either in the chosen folder or imported by an older build. */
    private static final class Entry {
        String name;
        long size;
        String documentId; // folder entries
        File file;         // legacy imported copies
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        requestWindowFeature(android.view.Window.FEATURE_NO_TITLE);
        prefs = getSharedPreferences("library", MODE_PRIVATE);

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
        blurb.setText("Translates a game to native ARM64 code on this phone, then "
                + "runs the translation. The first launch of a game takes a minute; "
                + "going back to the game you played last is immediate.");
        blurb.setTextColor(0xFF9AA0A6);
        blurb.setPadding(0, dp(6), 0, dp(14));
        root.addView(blurb);

        Button choose = new Button(this);
        choose.setText("Choose the folder with your games");
        choose.setOnClickListener(v -> chooseFolder());
        root.addView(choose);

        folderLine = new TextView(this);
        folderLine.setTextColor(0xFF6B7075);
        folderLine.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        folderLine.setPadding(0, dp(6), 0, 0);
        root.addView(folderLine);

        TextView heading = new TextView(this);
        heading.setText("Games");
        heading.setTextColor(0xFF9AA0A6);
        heading.setPadding(0, dp(18), 0, dp(6));
        root.addView(heading);

        list = new LinearLayout(this);
        list.setOrientation(LinearLayout.VERTICAL);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(list);
        root.addView(scroll, new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f));

        status = new TextView(this);
        status.setTextColor(0xFF9AA0A6);
        status.setPadding(0, dp(8), 0, 0);
        root.addView(status);

        setContentView(root);
    }

    @Override
    protected void onResume() {
        super.onResume();
        busy = false;
        status.setText("");
        refresh();
    }

    // ---- the folder ----------------------------------------------------

    private Uri tree() {
        String saved = prefs.getString("tree", null);
        return saved == null ? null : Uri.parse(saved);
    }

    private void chooseFolder() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        startActivityForResult(i, REQUEST_TREE);
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (result != RESULT_OK || data == null) {
            return;
        }
        if (request == REQUEST_TREE && data.getData() != null) {
            Uri tree = data.getData();
            try {
                // Without this the permission dies with the activity, and the
                // library would be empty again after a reboot.
                getContentResolver().takePersistableUriPermission(
                        tree, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            } catch (SecurityException e) {
                Toast.makeText(this, "Could not keep access to that folder: "
                        + e.getMessage(), Toast.LENGTH_LONG).show();
                return;
            }
            prefs.edit().putString("tree", tree.toString()).apply();
            refresh();
        } else if (request == REQUEST_IMPORT && data.getData() != null) {
            importOne(data.getData());
        }
    }

    // ---- listing -------------------------------------------------------

    private void refresh() {
        list.removeAllViews();
        Uri tree = tree();
        List<Entry> games = new ArrayList<>();
        String trouble = null;
        if (tree == null) {
            folderLine.setText("No folder chosen yet.");
        } else {
            folderLine.setText(readableFolder(tree));
            try {
                games.addAll(fromFolder(tree));
            } catch (Exception e) {
                trouble = "Cannot read that folder (" + e.getMessage()
                        + "). Choose it again.";
            }
        }
        // A game that is both in the folder and left over in app storage is
        // one game: show the folder's, which is the one the player manages.
        List<String> inFolder = new ArrayList<>();
        for (Entry e : games) {
            inFolder.add(e.name.toLowerCase());
        }
        for (Entry e : legacyCopies()) {
            if (!inFolder.contains(e.name.toLowerCase())) {
                games.add(e);
            }
        }
        Collections.sort(games, (a, b) -> a.name.compareToIgnoreCase(b.name));

        if (trouble != null) {
            TextView t = new TextView(this);
            t.setText(trouble);
            t.setTextColor(0xFFE8A33D);
            list.addView(t);
        }
        if (games.isEmpty()) {
            TextView empty = new TextView(this);
            empty.setText(tree == null
                    ? "Choose a folder above. Anything ending .gba, .agb or .bin in it "
                      + "shows up here."
                    : "No .gba files in that folder.");
            empty.setTextColor(0xFF6B7075);
            list.addView(empty);
            return;
        }
        String last = prefs.getString("last", "");
        boolean built = translationOnDisk();
        for (Entry game : games) {
            Button b = new Button(this);
            b.setAllCaps(false);
            b.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
            boolean ready = built && game.name.equals(last);
            b.setText(game.name + "\n" + (game.size / (1024 * 1024)) + " MiB"
                    + (game.file != null ? ", imported copy" : "")
                    + (ready ? ", translated - starts straight away"
                             : ", first launch translates it"));
            b.setOnClickListener(v -> play(game));
            list.addView(b);
        }
    }

    /** True if some game's translation is in the cache; only one ever is. */
    private boolean translationOnDisk() {
        File[] cached = new File(getFilesDir(), "cache").listFiles();
        if (cached == null) {
            return false;
        }
        for (File f : cached) {
            if (f.getName().endsWith(".ok")) {
                return true;
            }
        }
        return false;
    }

    private List<Entry> fromFolder(Uri tree) {
        List<Entry> out = new ArrayList<>();
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(
                tree, DocumentsContract.getTreeDocumentId(tree));
        String[] columns = {
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_SIZE,
        };
        try (Cursor c = getContentResolver().query(children, columns, null, null, null)) {
            if (c == null) {
                throw new IllegalStateException("no answer from the file provider");
            }
            while (c.moveToNext()) {
                String name = c.getString(1);
                if (name == null || !isImage(name)) {
                    continue;
                }
                Entry e = new Entry();
                e.documentId = c.getString(0);
                e.name = name;
                e.size = c.isNull(2) ? 0 : c.getLong(2);
                out.add(e);
            }
        }
        return out;
    }

    /** Images an older build of this app copied into its own storage. */
    private List<Entry> legacyCopies() {
        List<Entry> out = new ArrayList<>();
        File[] files = new File(getFilesDir(), "roms").listFiles();
        if (files == null) {
            return out;
        }
        Arrays.sort(files, (a, b) -> a.getName().compareToIgnoreCase(b.getName()));
        for (File f : files) {
            if (!isImage(f.getName())) {
                continue;
            }
            Entry e = new Entry();
            e.file = f;
            e.name = f.getName();
            e.size = f.length();
            out.add(e);
        }
        return out;
    }

    private static boolean isImage(String name) {
        String n = name.toLowerCase();
        return n.endsWith(".gba") || n.endsWith(".agb") || n.endsWith(".bin");
    }

    private String readableFolder(Uri tree) {
        String id = DocumentsContract.getTreeDocumentId(tree);
        // "primary:GBA/roms" is what a tree id looks like; the half after the
        // colon is the part a person recognises.
        int colon = id.indexOf(':');
        String shown = colon >= 0 ? id.substring(colon + 1) : id;
        return shown.isEmpty() ? "the root of that storage" : shown;
    }

    // ---- playing -------------------------------------------------------

    private void play(Entry game) {
        if (busy) {
            return;
        }
        prefs.edit().putString("last", game.name).apply();
        if (game.file != null) {
            start(game.file);
            return;
        }
        File ready = new File(new File(getFilesDir(), CURRENT), game.name);
        if (ready.isFile() && (game.size == 0 || ready.length() == game.size)) {
            start(ready); // the game we played last; nothing to copy
            return;
        }
        busy = true;
        status.setText("Copying " + game.name + "...");
        Uri document = DocumentsContract.buildDocumentUriUsingTree(tree(), game.documentId);
        new Thread(() -> {
            String failure = null;
            File copied = null;
            try {
                copied = copyIn(document, game.name);
            } catch (Exception e) {
                failure = e.getMessage();
            }
            final String message = failure;
            final File result = copied;
            runOnUiThread(() -> {
                busy = false;
                status.setText("");
                if (result != null) {
                    start(result);
                } else {
                    Toast.makeText(this, "Could not open that game: " + message,
                            Toast.LENGTH_LONG).show();
                }
            });
        }, "copy-rom").start();
    }

    /**
     * Copy the chosen game into app storage, and leave nothing else there.
     *
     * The copy is written under a temporary name and renamed, so a half
     * written image can never be mistaken for a real one.
     */
    private File copyIn(Uri document, String name) throws IOException {
        File dir = new File(getFilesDir(), CURRENT);
        if (!dir.isDirectory() && !dir.mkdirs()) {
            throw new IOException("cannot create " + dir);
        }
        File[] old = dir.listFiles();
        if (old != null) {
            for (File f : old) {
                if (!f.getName().equals(name)) {
                    //noinspection ResultOfMethodCallIgnored
                    f.delete();
                }
            }
        }
        File out = new File(dir, name);
        File part = new File(dir, name + ".part");
        try (InputStream in = getContentResolver().openInputStream(document);
             OutputStream os = new FileOutputStream(part)) {
            if (in == null) {
                throw new IOException("cannot read the document");
            }
            byte[] buf = new byte[1 << 16];
            int n;
            long total = 0;
            while ((n = in.read(buf)) > 0) {
                os.write(buf, 0, n);
                total += n;
                if (total > 64L * 1024 * 1024) {
                    throw new IOException("larger than any GBA cartridge");
                }
            }
        }
        if (!part.renameTo(out)) {
            throw new IOException("cannot finish writing " + out.getName());
        }
        return out;
    }

    private void start(File rom) {
        Intent i = new Intent(this, GameActivity.class);
        i.putExtra(GameActivity.EXTRA_ROM, rom.getAbsolutePath());
        startActivity(i);
    }

    // ---- the old import path, kept for images already in app storage ----

    private void importOne(Uri uri) {
        try {
            String name = displayName(uri);
            File dir = new File(getFilesDir(), "roms");
            if (!dir.isDirectory() && !dir.mkdirs()) {
                throw new IOException("cannot create " + dir);
            }
            File out = new File(dir, name);
            try (InputStream in = getContentResolver().openInputStream(uri);
                 OutputStream os = new FileOutputStream(out)) {
                if (in == null) {
                    throw new IOException("cannot read the document");
                }
                byte[] buf = new byte[1 << 16];
                int n;
                while ((n = in.read(buf)) > 0) {
                    os.write(buf, 0, n);
                }
            }
            refresh();
        } catch (IOException e) {
            Toast.makeText(this, "Could not import: " + e.getMessage(),
                    Toast.LENGTH_LONG).show();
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
