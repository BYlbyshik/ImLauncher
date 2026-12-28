package ru.imcraft.imlauncher;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.util.ArrayList;
import java.util.List;
import java.util.HashSet;
import java.util.zip.CRC32;
import java.util.zip.CheckedInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.io.OutputStream;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.util.Enumeration;
import java.util.Locale;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Inspect Bedrock metadata without extracting arbitrary files or trusting archive paths. */
final class PackArchive {
    static final long MAX_BYTES = 1L << 30;
    private static final long MAX_EXPANDED = 4L << 30;
    private static final int MAX_ENTRIES = 32768;
    private static final int MAX_TEXT = 256 * 1024;
    private static final String INVALID = "Не удалось прочитать содержимое архива Bedrock.";
    static final String TOO_BIG = "Максимальный размер файла — 1 ГиБ.";

    final String name, type, version, extension, originalName;

    private PackArchive(String title, String type, String version, String ext, String filename) {
        this.extension = ext;
        this.type = type;
        this.version = clean(version, 48);
        String fallback = clean(filename.substring(0, filename.lastIndexOf('.')), 128);
        if (fallback.isEmpty()) fallback = "Minecraft";
        this.originalName = fallback + "." + ext;
        String display = clean(title, 128);
        this.name = display.isEmpty() ? fallback : display;
    }

    static String extension(String filename) throws IOException {
        if (filename != null && filename.lastIndexOf('.') > 0) {
            String ext = filename.substring(filename.lastIndexOf('.') + 1).toLowerCase(Locale.ROOT);
            if (ext.matches("mc(pack|world|addon|template)")) return ext;
        }
        throw new IOException("Поддерживаются .mcpack, .mcaddon, .mcworld и .mctemplate.");
    }

    static boolean validKey(String key) {
        return key != null && key.matches("[0-9a-f]{32}\\.mc(pack|world|addon|template)");
    }

    private static String clean(String input, int limit) {
        String text = input.replaceAll("§.|[\\p{Cc}\\p{Cf}\\\\/]", "").trim();
        if (text.codePointCount(0, text.length()) <= limit) return text;
        return text.substring(0, text.offsetByCodePoints(0, limit));
    }

    static long copy(InputStream input, OutputStream output, long limit) throws IOException {
        long size = 0;
        byte[] buffer = new byte[32768];
        for (int n; (n = input.read(buffer)) != -1; ) {
            if (Thread.currentThread().isInterrupted()) throw new InterruptedIOException("Импорт отменён.");
            if (n == 0) throw new IOException(INVALID);
            size += n;
            if (size > limit) throw new IOException(limit == MAX_BYTES ? TOO_BIG : "Превышен допустимый размер данных.");
            output.write(buffer, 0, n);
        }
        return size;
    }

    // Reject oversized central directories before ZipFile constructs an in-memory index.
    private static void preflight(File source) throws IOException {
        try (RandomAccessFile file = new RandomAccessFile(source, "r")) {
            long length = file.length();
            if (length > MAX_BYTES) throw new IOException(TOO_BIG);
            if (length < 22 || file.readInt() != 0x504b0304) throw new IOException(INVALID);
            byte[] tail = new byte[(int)Math.min(65557L, length)];
            file.seek(length - tail.length);
            file.readFully(tail);
            for (int p = tail.length - 22; p >= 0; --p) {
                if (tail[p] != 'P' || tail[p+1] != 'K' || tail[p+2] != 5 || tail[p+3] != 6 ||
                        p + 22 + u16(tail, p+20) != tail.length) continue;
                long central = u16(tail, p+12) + 65536L * u16(tail, p+14);
                int count = u16(tail, p+10);
                if (central > 16 * 1024 * 1024 || count > MAX_ENTRIES || count == 0 ||
                        u16(tail, p+4) != 0 || u16(tail, p+6) != 0 || u16(tail, p+8) != count) {
                    throw new IOException("Архив слишком сложный или состоит из нескольких частей.");
                }
                return;
            }
            throw new IOException(INVALID);
        }
    }

    private static int u16(byte[] data, int index) {
        return (data[index] & 255) | ((data[index + 1] & 255) << 8);
    }

    static final class Part {
        final File file;
        final PackArchive metadata;
        Part(File file, PackArchive metadata) { this.file=file; this.metadata=metadata; }
    }

    // Only catalog ZIP containers use this path. No directory trees, arbitrary names or
    // recursive ZIPs. Every selected member is copied under a fresh opaque temporary name.
    static List<Part> bundle(File source, File folder, long available, List<String> skipped) throws IOException {
        preflight(source);
        List<Part> parts = new ArrayList<>();
        boolean complete = false;
        long remaining = Math.min(available, MAX_BYTES);
        long[] expanded = {MAX_EXPANDED};
        try {
            try (ZipFile zip = new ZipFile(source)) {
                HashSet<String> seen = new HashSet<>();
                Enumeration<? extends ZipEntry> entries = zip.entries();
                int count = 0;
                while (entries.hasMoreElements()) {
                    if (Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
                    ZipEntry entry = entries.nextElement();
                    String path = entry.getName();
                    if (++count > MAX_ENTRIES || unsafe(path)) throw new IOException(INVALID);
                    if (entry.isDirectory() || path.startsWith("__MACOSX/")) continue;
                    String name = path.substring(path.lastIndexOf('/') + 1);
                    String lower = name.toLowerCase(Locale.ROOT);
                    if (!lower.matches(".+\\.mc(pack|world|addon|template)")) continue;
                    if (!seen.add(path) || seen.size() > 24) throw new IOException("Слишком много пакетов или повторяющиеся файлы.");
                    if (entry.getSize() <= 0 || entry.getSize() > remaining)
                        throw new IOException("Не хватает места или суммарный размер пакетов превышает 1 ГиБ.");
                    File tmp = File.createTempFile("bedrock-", ".partial", folder);
                    boolean ready = false;
                    try {
                        CRC32 crc = new CRC32();
                        try (InputStream input = new CheckedInputStream(zip.getInputStream(entry), crc);
                             FileOutputStream out = new FileOutputStream(tmp)) {
                            if (copy(input, out, entry.getSize()) != entry.getSize() || crc.getValue() != entry.getCrc())
                                throw new IOException(INVALID);
                            out.getFD().sync();
                        }
                        remaining -= entry.getSize();
                        try {
                            parts.add(new Part(tmp, inspect(tmp, name, expanded)));
                            ready = true;
                        } catch (InterruptedIOException cancelled) {
                            throw cancelled;
                        } catch (IOException invalidPack) {
                            // A malformed add-on must not hide an otherwise valid world.
                            // The caller displays these names before any import into the game.
                            skipped.add(clean(name, 100));
                        }
                    } finally {
                        if (!ready) tmp.delete();
                    }
                }
            }
            if (parts.isEmpty()) throw new IOException(skipped.isEmpty()
                    ? "В ZIP нет готовых файлов .mcworld, .mcpack, .mcaddon или .mctemplate."
                    : "В ZIP нет корректных пакетов Bedrock.");
            complete = true;
            return parts;
        } finally {
            if (!complete) for (Part part : parts) part.file.delete();
        }
    }

    private static boolean unsafe(String path) {
        return path.length() > 1024 || path.startsWith("/") || path.indexOf('\\') >= 0 ||
            path.indexOf(':') >= 0 || path.indexOf('\0') >= 0 || ("/" + path + "/").contains("/../");
    }

    static PackArchive inspect(File source, String filename) throws IOException {
        return inspect(source, filename, new long[]{MAX_EXPANDED});
    }

    private static PackArchive inspect(File source, String filename, long[] expanded) throws IOException {
        String ext = extension(filename);
        boolean world = ext.equals("mcworld"), addon = ext.equals("mcaddon");
        preflight(source);
        try (ZipFile zip = new ZipFile(source)) {
            long total = 0;
            int count = 0;
            boolean hasWorld = false, hasPacks = false;
            int nestedArchives = 0, childManifests = 0;
            String childManifest = null;
            String levelName = null, manifest = null;
            Enumeration<? extends ZipEntry> entries = zip.entries();
            while (entries.hasMoreElements()) {
                ZipEntry entry = entries.nextElement();
                String path = entry.getName();
                String lower = path.toLowerCase(Locale.ROOT);
                if (++count > MAX_ENTRIES || unsafe(path) || entry.getSize() < 0 ||
                        entry.getSize() > expanded[0] - total) {
                    throw new IOException("В архиве недопустимые пути или слишком много данных.");
                }
                total += entry.getSize();
                if (entry.isDirectory() || lower.startsWith("__macosx/")) continue;
                if (lower.equals("level.dat") && entry.getSize() > 0) hasWorld = true;
                if (lower.equals("levelname.txt")) levelName = path;
                if (lower.equals("manifest.json")) manifest = path;
                if (addon && lower.endsWith("/manifest.json") && entry.getSize() > 0) {
                    childManifest = path;
                    childManifests++;
                    hasPacks = true;
                }
                if (addon && (lower.endsWith(".mcpack") || lower.endsWith(".mcworld"))) {
                    if (++nestedArchives > 128) throw new IOException("Слишком много вложенных пакетов.");
                    // Don't unpack or scan the nested ZIP tree. Only verify the entry signature.
                    try (InputStream input = zip.getInputStream(entry)) {
                        if (input.read() != 'P' || input.read() != 'K' || input.read() != 3 || input.read() != 4) {
                            throw new IOException("Вложенный пакет Bedrock повреждён.");
                        }
                    }
                    hasPacks = true;
                }
            }
            expanded[0] -= total;
            if (world) {
                if (!hasWorld) throw new IOException("В файле мира нет level.dat.");
                return new PackArchive(read(zip, levelName), "world", "", ext, filename);
            }
            if (manifest == null && nestedArchives == 0 && childManifests == 1) manifest = childManifest;
            if (manifest == null) {
                if (addon && hasPacks) return new PackArchive("", "addon", "", ext, filename);
                throw new IOException("В архиве нет manifest.json или вложенных пакетов Bedrock.");
            }
            String json = read(zip, manifest);
            checkDepth(json);
            JSONObject root = new JSONObject(json);
            JSONObject header = root.getJSONObject("header");
            String title = header.optString("name", "");
            if (title.equals("pack.name") || title.equals("skinpack.name") || title.equals("world.name")) {
                String folder = manifest.substring(0, manifest.lastIndexOf('/') + 1);
                title = translatedName(zip, folder, title);
            }
            String type = addon ? "addon" : ext.equals("mctemplate") ? "template" : kind(root.optJSONArray("modules"));
            return new PackArchive(title, type, version(header.opt("version")), ext, filename);
        } catch (IllegalArgumentException | JSONException | java.util.zip.ZipException e) {
            throw new IOException(INVALID, e);
        }
    }

    private static String read(ZipFile zip, String path) throws IOException {
        ZipEntry entry = path == null ? null : zip.getEntry(path);
        if (entry == null) return "";
        if (entry.getSize() > MAX_TEXT) throw new IOException("Описание пакета слишком большое.");
        try (InputStream input = zip.getInputStream(entry)) {
            ByteArrayOutputStream output = new ByteArrayOutputStream();
            copy(input, output, MAX_TEXT);
            String text = new String(output.toByteArray(), StandardCharsets.UTF_8);
            return text.startsWith("\ufeff") ? text.substring(1) : text;
        }
    }

    private static String translatedName(ZipFile zip, String folder, String key) throws IOException {
        for (String file : new String[]{folder + "texts/ru_RU.lang", folder + "texts/en_US.lang"}) {
            ZipEntry entry = zip.getEntry(file);
            if (entry == null || entry.getSize() > MAX_TEXT) continue;
            for (String line : read(zip, file).split("\n")) {
                if (line.startsWith(key + "=")) return line.substring(key.length() + 1).split("##", 2)[0].trim();
            }
        }
        return "";
    }

    // Android's org.json accepts comments and single quotes. Count both forms of strings
    // and reject oversized nesting before invoking the recursive parser.
    private static void checkDepth(String json) throws IOException {
        int depth = 0;
        char quote = 0;
        for (int i = 0; i < json.length(); i++) {
            char c = json.charAt(i);
            if (quote != 0) {
                if (c == '\\') i++;
                else if (c == quote) quote = 0;
            } else if (c == '\'' || c == '"') quote = c;
            else if (c == '#' || json.startsWith("//", i)) {
                while (i < json.length() && json.charAt(i) != '\n' && json.charAt(i) != '\r') i++;
            } else if (json.startsWith("/*", i)) {
                i = json.indexOf("*/", i + 2);
                if (i < 0) throw new IOException(INVALID);
                i++;
            } else if (c == '{' || c == '[') {
                if (++depth > 48) throw new IOException(INVALID);
            } else if ((c == '}' || c == ']') && --depth < 0) throw new IOException(INVALID);
        }
        if (depth != 0 || quote != 0) throw new IOException(INVALID);
    }

    private static String version(Object value) {
        if (value instanceof String) return (String)value;
        if (!(value instanceof JSONArray)) return "";
        JSONArray numbers = (JSONArray)value;
        if (numbers.length() != 3) return "";
        int a = numbers.optInt(0, -1), b = numbers.optInt(1, -1), c = numbers.optInt(2, -1);
        return a < 0 || b < 0 || c < 0 ? "" : a + "." + b + "." + c;
    }

    private static String kind(JSONArray modules) {
        boolean resource = false, behavior = false;
        for (int i = 0; modules != null && i < modules.length(); i++) {
            JSONObject module = modules.optJSONObject(i);
            if (module == null) continue;
            switch (module.optString("type")) {
                case "resources": resource = true; break;
                case "data": case "script": behavior = true; break;
                case "skin_pack": return "skin";
                case "world_template": return "template";
            }
        }
        return resource && behavior ? "addon" : resource ? "resource" : behavior ? "behavior" : "pack";
    }
}
