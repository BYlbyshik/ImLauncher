package ru.imcraft.imlauncher;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.widget.Toast;
import java.io.Closeable;
import java.io.File;
import java.io.FileDescriptor;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** A single user-selected Bedrock options.txt. No access to directories or persistable grants. */
final class LocalNickname {
    private static final int REQUEST = 31;
    private static final String PENDING = "pending_local_nickname";
    private static final int GRANTS = Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
    private static final String UNAVAILABLE = "Android не даёт доступ к файлу настроек. Скопируй ник и измени его в профиле самой игры.";
    private static final ExecutorService WORKER = Executors.newSingleThreadExecutor();

    private static SharedPreferences prefs(Activity activity) {
        return activity.getSharedPreferences("launcher", Context.MODE_PRIVATE);
    }

    private static boolean local(Activity activity) {
        return !activity.isFinishing() && !activity.isDestroyed() && !prefs(activity).getBoolean("xbox", false);
    }

    static void apply(Activity activity, String nickname) {
        if (!local(activity)) return;
        if (!NicknameEdit.valid(nickname)) {
            Toast.makeText(activity, "Используй 1–32 буквы, цифры, пробелы, дефис или подчёркивание.", Toast.LENGTH_LONG).show();
            return;
        }
        new AlertDialog.Builder(activity)
                .setTitle("Локальный ник Minecraft")
                .setMessage("Полностью закрой игру. Выбери её файл options.txt в папке com.mojang/minecraftpe. "
                        + "Проверь, что это действующие настройки, а не их копия.\n\n"
                        + "Войдя в Microsoft, ты увидишь имя Xbox. Оно здесь не меняется.")
                .setPositiveButton("Выбрать файл", (dialog, button) -> {
                    if (!local(activity)) return;
                    prefs(activity).edit().putString(PENDING, nickname).apply();
                    try {
                        activity.startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT)
                                .addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").addFlags(GRANTS), REQUEST);
                    } catch (RuntimeException error) {
                        prefs(activity).edit().remove(PENDING).apply();
                        fallback(activity, nickname, UNAVAILABLE);
                    }
                })
                .setNeutralButton("Скопировать ник", (dialog, button) -> copy(activity, nickname))
                .setNegativeButton("Отмена", null).show();
    }

    static boolean handle(Activity activity, int request, int result, Intent data) {
        if (request != REQUEST) return false;
        String target = prefs(activity).getString(PENDING, "");
        prefs(activity).edit().remove(PENDING).apply();
        if (!local(activity) || target.isEmpty() || result != Activity.RESULT_OK || data == null) return true;
        Uri uri = data.getData();
        if (uri == null || !"content".equals(uri.getScheme()) || (data.getFlags() & GRANTS) != GRANTS ||
                !DocumentsContract.isDocumentUri(activity, uri)) {
            fallback(activity, target, UNAVAILABLE);
        } else {
            run(activity, uri, target, null);
        }
        return true;
    }

    private static void run(Activity activity, Uri uri, String target, NicknameEdit change) {
        WORKER.execute(() -> {
            try {
                ContentResolver resolver = activity.getContentResolver();
                String fileName = null;
                try (Cursor cursor = resolver.query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
                    if (cursor != null && cursor.moveToFirst()) {
                        fileName = cursor.getString(cursor.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME));
                    }
                }
                if (!"options.txt".equals(fileName)) throw new IOException("Выбери именно файл options.txt.");
                UUID document = UUID.nameUUIDFromBytes(uri.toString().getBytes(StandardCharsets.UTF_8));
                File backup = new File(activity.getNoBackupFilesDir(), "local-nick-" + document + ".bak");
                try (DocumentFile doc = new DocumentFile(resolver, uri, change == null ? "r" : "rw")) {
                    if (change == null) {
                        NicknameEdit preview = NicknameEdit.preview(fileName, doc.read(), target, backup);
                        activity.runOnUiThread(() -> confirm(activity, uri, target, preview));
                    } else {
                        if (prefs(activity).getBoolean("xbox", false)) return;
                        change.commit(doc, backup);
                    }
                }
                if (change != null) {
                    activity.runOnUiThread(() -> {
                        if (local(activity)) Toast.makeText(activity, change.recovery ?
                                "Исходные настройки восстановлены." : "Ник записан. Открой Minecraft и проверь локальный профиль.",
                                Toast.LENGTH_LONG).show();
                    });
                }
            } catch (IOException | RuntimeException error) {
                String text = error.getMessage();
                String reason = error instanceof IOException && text != null &&
                        text.matches("^[А-ЯЁ].{1,220}$") ? text : UNAVAILABLE;
                activity.runOnUiThread(() -> fallback(activity, target, reason));
            }
        });
    }

    private static void confirm(Activity activity, Uri uri, String target, NicknameEdit preview) {
        if (!local(activity)) return;
        if (!preview.recovery && preview.newName.equals(preview.oldName)) {
            Toast.makeText(activity, "Этот ник уже указан в options.txt.", Toast.LENGTH_LONG).show();
            return;
        }
        String info = preview.recovery ?
                "Предыдущая запись прервалась. Вернуть исходный options.txt из сохранённой копии?\n\nНик в копии — «" + preview.newName + "»." :
                "Было    «" + preview.oldName + "»\nБудет   «" + preview.newName + "»\n\n"
                + "Изменится только локальный ник в выбранном options.txt. Перед записью сохраним временную резервную копию.";
        new AlertDialog.Builder(activity)
                .setTitle(preview.recovery ? "Восстановить настройки?" : "Изменить ник в Minecraft?")
                .setMessage(info + "\n\nУбедись, что Minecraft полностью закрыт.")
                .setPositiveButton(preview.recovery ? "Восстановить" : "Применить", (dialog, button) -> {
                    if (local(activity)) run(activity, uri, target, preview);
                })
                .setNegativeButton("Отмена", null).show();
    }

    private static void fallback(Activity activity, String target, String message) {
        if (!local(activity)) return;
        new AlertDialog.Builder(activity).setTitle("Локальный ник").setMessage(message)
                .setPositiveButton("Скопировать ник", (dialog, button) -> copy(activity, target))
                .setNegativeButton("Закрыть", null).show();
    }

    private static void copy(Activity activity, String target) {
        activity.getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("Minecraft", target));
        if (android.os.Build.VERSION.SDK_INT < 33) Toast.makeText(activity, "Ник скопирован.", Toast.LENGTH_SHORT).show();
    }

    /** Refuse streaming providers. Work on one seekable file descriptor, never open with truncation. */
    private static final class DocumentFile implements NicknameEdit.Document, Closeable {
        private final ParcelFileDescriptor owner;
        private final FileDescriptor fd;

        DocumentFile(ContentResolver resolver, Uri uri, String mode) throws IOException {
            owner = resolver.openFileDescriptor(uri, mode);
            if (owner == null) throw new IOException(UNAVAILABLE);
            fd = owner.getFileDescriptor();
        }

        @Override public byte[] read() throws IOException {
            try {
                long size = owner.getStatSize();
                if (size < 0 || size > NicknameEdit.LIMIT || !OsConstants.S_ISREG(Os.fstat(fd).st_mode)) {
                    throw new IOException(UNAVAILABLE);
                }
                byte[] bytes = new byte[(int)size];
                for (int n = 0; n < bytes.length;) {
                    int read = Os.pread(fd, bytes, n, bytes.length - n, n);
                    if (read <= 0) throw new IOException(UNAVAILABLE);
                    n += read;
                }
                if (owner.getStatSize() != size) throw new IOException("Файл изменился. Выбери его заново.");
                return bytes;
            } catch (ErrnoException error) {
                throw new IOException(UNAVAILABLE, error);
            }
        }

        @Override public void write(byte[] bytes) throws IOException {
            try {
                for (int n = 0; n < bytes.length;) {
                    int wrote = Os.pwrite(fd, bytes, n, bytes.length - n, n);
                    if (wrote <= 0) throw new IOException(UNAVAILABLE);
                    n += wrote;
                }
                if (owner.getStatSize() > bytes.length) Os.ftruncate(fd, bytes.length);
                Os.fsync(fd);
            } catch (ErrnoException error) {
                throw new IOException(UNAVAILABLE, error);
            }
        }

        @Override public void close() throws IOException { owner.close(); }
    }

    private LocalNickname() {}
}
