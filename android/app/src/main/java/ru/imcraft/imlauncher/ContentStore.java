package ru.imcraft.imlauncher;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.provider.OpenableColumns;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;
import java.util.UUID;

/** Private, offline copies. Run add/list/remove on a worker; only open starts an Activity. */
final class ContentStore {
    private final Context context;

    static final class Item {
        final String id, name, extension, type, version, originalName;
        final long size, addedAt;

        private Item(String key, String name, String type, String version, String originalName,
                     long size, long addedAt) {
            int dot = key.lastIndexOf('.');
            this.id = key.substring(0, dot);
            this.extension = key.substring(dot + 1);
            this.name = name;
            this.type = type;
            this.version = version;
            this.originalName = originalName;
            this.size = size;
            this.addedAt = addedAt;
        }

        String key() { return id + "." + extension; }
    }

    ContentStore(Context context) {
        this.context = context.getApplicationContext();
    }

    private static File library(Context context) {
        return new File(context.getNoBackupFilesDir(), "bedrock-library");
    }

    static File file(Context context, String key) {
        if (!PackArchive.validKey(key)) throw new IllegalArgumentException("Неверное имя пакета.");
        return new File(library(context), key);
    }

    private static File index(File pack) {
        return new File(pack.getParentFile(), pack.getName() + ".info");
    }

    private static void writeInfo(File info, Item item) throws IOException {
        try (FileOutputStream stream = new FileOutputStream(info);
             DataOutputStream output = new DataOutputStream(stream)) {
            output.writeUTF(item.name);
            output.writeUTF(item.type);
            output.writeUTF(item.version);
            output.writeUTF(item.originalName);
            output.writeLong(item.size);
            output.writeLong(item.addedAt);
            output.flush();
            stream.getFD().sync();
        }
    }

    static Item readInfo(File pack) throws IOException {
        if (!pack.isFile() || !PackArchive.validKey(pack.getName())) {
            throw new IOException("Файл больше не доступен.");
        }
        try (DataInputStream input = new DataInputStream(new FileInputStream(index(pack)))) {
            Item item = new Item(pack.getName(), input.readUTF(), input.readUTF(), input.readUTF(),
                    input.readUTF(), input.readLong(), input.readLong());
            if (item.size != pack.length()) throw new IOException("Локальная копия повреждена.");
            return item;
        }
    }

    List<Item> list() throws IOException {
        List<Item> items = new ArrayList<>();
        File folder = library(context);
        if (!folder.exists()) return items;
        File[] files = folder.listFiles();
        if (files == null) throw new IOException("Не удалось открыть библиотеку.");
        for (File pack : files) {
            if (!PackArchive.validKey(pack.getName())) continue;
            try {
                items.add(readInfo(pack));
            } catch (IOException ignored) {
                // Incomplete or invalid entries must not hide the rest of the library.
            }
        }
        items.sort(new Comparator<Item>() {
            @Override public int compare(Item a, Item b) { return Long.compare(b.addedAt, a.addedAt); }
        });
        return items;
    }

    Item add(Uri uri) throws IOException {
        if (uri == null || !ContentResolver.SCHEME_CONTENT.equals(uri.getScheme()) ||
                PackProvider.AUTHORITY.equals(uri.getAuthority())) {
            throw new IOException("Выбери файл через системное окно Android.");
        }
        ContentResolver resolver = context.getContentResolver();
        String name = uri.getLastPathSegment();
        long advertised = -1;
        String[] columns = {OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE};
        try (Cursor cursor = resolver.query(uri, columns, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                int n = cursor.getColumnIndex(columns[0]), s = cursor.getColumnIndex(columns[1]);
                if (n >= 0 && !cursor.isNull(n)) name = cursor.getString(n);
                if (s >= 0 && !cursor.isNull(s)) advertised = cursor.getLong(s);
            }
        }
        if (name != null) name = name.substring(Math.max(name.lastIndexOf('/'), name.lastIndexOf('\\')) + 1);
        return save(name,advertised,uri,null,null,null);
    }

    List<Item> fetch(String filename, String url, String referer, List<String> skipped, Download.Progress progress) throws IOException {
        if (!filename.toLowerCase(java.util.Locale.ROOT).endsWith(".zip"))
            return java.util.Collections.singletonList(save(filename,-1,null,url,referer,progress));
        File folder = library(context);
        if (!folder.mkdirs() && !folder.isDirectory()) throw new IOException("Не удалось открыть библиотеку.");
        File archive = File.createTempFile("hub-", ".partial", folder);
        List<PackArchive.Part> parts = java.util.Collections.emptyList();
        List<Item> saved = new ArrayList<>();
        boolean committed = false;
        try {
            long available = folder.getUsableSpace() - (32L << 20);
            if (available <= 0) throw new IOException("На устройстве недостаточно места.");
            Download.file(url,referer,archive,Math.min(available,PackArchive.MAX_BYTES),progress);
            parts = PackArchive.bundle(archive, folder, folder.getUsableSpace() - (32L << 20), skipped);
            // Publish only validated members after parsing the entire container.
            for (PackArchive.Part part : parts) {
                if (Thread.currentThread().isInterrupted()) throw new java.io.InterruptedIOException();
                PackArchive m = part.metadata;
                String key = UUID.randomUUID().toString().replace("-", "") + "." + m.extension;
                File pack = file(context, key);
                Item item = new Item(key, m.name, m.type, m.version, m.originalName,
                        part.file.length(), System.currentTimeMillis());
                if (pack.exists() || index(pack).exists()) throw new IOException("Повтори импорт.");
                saved.add(item);
                writeInfo(index(pack), item);
                if (!part.file.renameTo(pack)) throw new IOException("Не удалось сохранить пакет.");
            }
            committed = true;
            return saved;
        } finally {
            archive.delete();
            for (PackArchive.Part part : parts) part.file.delete();
            if (!committed) for (Item item : saved) {
                File pack = file(context, item.key());
                pack.delete();
                index(pack).delete();
            }
        }
    }

    private Item save(String name,long advertised,Uri uri,String url,String referer,Download.Progress progress) throws IOException {
        String extension = PackArchive.extension(name);
        if (advertised > PackArchive.MAX_BYTES) throw new IOException(PackArchive.TOO_BIG);
        File folder = library(context);
        if (!folder.mkdirs() && !folder.isDirectory()) throw new IOException("Не удалось открыть библиотеку.");
        long available = folder.getUsableSpace() - (32L << 20);
        if (available <= 0 || advertised > available) throw new IOException("На устройстве недостаточно места.");
        String key = UUID.randomUUID().toString().replace("-", "") + "." + extension;
        File pack = file(context, key);
        File partial = new File(folder, key + ".partial");
        File info = index(pack);
        boolean committed = false;
        try {
            long size;
            if (url != null) {
                size = Download.file(url,referer,partial,Math.min(available,PackArchive.MAX_BYTES),progress);
            } else try (InputStream input = context.getContentResolver().openInputStream(uri);
                 FileOutputStream output = new FileOutputStream(partial)) {
                if (input == null) throw new IOException("Не удалось открыть выбранный файл.");
                size = PackArchive.copy(input, output, Math.min(available, PackArchive.MAX_BYTES));
                output.getFD().sync();
            }
            if (advertised > 0 && size != advertised) throw new IOException("Файл скопирован не полностью.");
            PackArchive metadata = PackArchive.inspect(partial, name);
            Item item = new Item(key, metadata.name, metadata.type, metadata.version,
                    metadata.originalName, size, System.currentTimeMillis());
            // Only a completed rename makes the pack visible to readers.
            if (Thread.currentThread().isInterrupted()) throw new java.io.InterruptedIOException("Загрузка отменена.");
            writeInfo(info, item);
            if (!partial.renameTo(pack)) throw new IOException("Не удалось сохранить копию.");
            committed = true;
            return item;
        } finally {
            if (!committed) {
                partial.delete();
                info.delete();
            }
        }
    }

    private static Uri uri(Item item) {
        return new Uri.Builder().scheme("content").authority(PackProvider.AUTHORITY)
                .appendPath(item.key()).build();
    }

    void remove(Item item) throws IOException {
        File pack = file(context, item.key());
        context.revokeUriPermission(uri(item), Intent.FLAG_GRANT_READ_URI_PERMISSION);
        if (pack.exists() && !pack.delete()) throw new IOException("Не удалось удалить локальную копию.");
        index(pack).delete();
    }

    void open(Activity activity, Item item, Bedrock.Game game) {
        if (game == null) throw new ActivityNotFoundException("Сначала выбери установленный Minecraft.");
        Uri uri = uri(item);
        // Grant only this one URI, only to the chosen client and only for the receiving task.
        for (String type : Bedrock.TYPES) {
            Intent view = new Intent(Intent.ACTION_VIEW).setPackage(game.packageName)
                    .setDataAndType(uri, type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            view.setClipData(ClipData.newRawUri(item.originalName, uri));
            try {
                activity.startActivity(view);
                return;
            } catch (ActivityNotFoundException ignored) {
                // Different Bedrock releases advertise different MIME types.
            }
        }
        throw new ActivityNotFoundException("Этот клиент не поддерживает импорт выбранного файла.");
    }
}
