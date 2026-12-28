package ru.imcraft.imlauncher;

import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Only mp_username is replaced. A proposed write is bound to the exact previewed bytes. */
final class NicknameEdit {
    static final int LIMIT = 512 * 1024;
    private static final String INVALID = "Выбери исходный файл options.txt от Minecraft Bedrock.";
    private static final String STALE = "Настройки изменились. Закрой игру и выбери файл заново.";
    private static final String RECOVER = "Не удалось проверить запись. Закрой Minecraft и снова выбери тот же options.txt для восстановления из копии.";
    private static final Pattern NAME = Pattern.compile("[\\p{L}\\p{Nd}_ -]{1,32}");
    private static final Pattern OPTION = Pattern.compile("(?m)^mp_username:([^\\r\\n]*)");
    private static final Pattern MARKERS = Pattern.compile(
            "(?m)^(game_thirdperson|game_difficulty|game_language|game_haschosennottosignintoxbl|"
            + "gfx_viewdistance|gfx_fancygraphics|gfx_gamma|gfx_gui_scale|dvce_filestoragelocation|"
            + "ctrl_interactionModel|gfx_particleviewdistance):");

    interface Document {
        byte[] read() throws IOException;
        void write(byte[] value) throws IOException;
    }

    final String oldName, newName;
    final boolean recovery;
    private final byte[] original, modified;

    private NicknameEdit(String oldName, String newName, byte[] original, byte[] modified, boolean recovery) {
        this.oldName = oldName;
        this.newName = newName;
        this.original = original;
        this.modified = modified;
        this.recovery = recovery;
    }

    static boolean valid(String name) {
        return name != null && name.equals(name.trim()) && NAME.matcher(name).matches();
    }

    static NicknameEdit preview(String filename, byte[] current, String target, File backup) throws IOException {
        if (!"options.txt".equals(filename)) throw new IOException(INVALID);
        if (!valid(target)) throw new IOException("Допустимы 1–32 буквы, цифры, пробелы, дефис и подчёркивание.");
        if (backup.exists()) {
            NicknameEdit saved = readBackup(backup);
            if (!Arrays.equals(current, saved.original) && saved.matchesInterruptedWrite(current)) {
                return new NicknameEdit(saved.newName, saved.oldName, current, saved.original, true);
            }
        }
        return plan(current, target);
    }

    private static NicknameEdit plan(byte[] source, String target) throws IOException {
        if (source.length == 0 || source.length > LIMIT || !valid(target)) throw new IOException(INVALID);
        String text = StandardCharsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(source)).toString();
        String bom = text.startsWith("\uFEFF") ? "\uFEFF" : "";
        text = text.substring(bom.length());
        if (text.indexOf('\0') >= 0 || text.indexOf('\u2028') >= 0 || text.indexOf('\u2029') >= 0 ||
                text.indexOf('\u0085') >= 0) throw new IOException(INVALID);
        Matcher markers = MARKERS.matcher(text);
        Set<String> seen = new HashSet<>();
        while (markers.find()) seen.add(markers.group(1));
        Matcher nick = OPTION.matcher(text);
        if (seen.size() < 2 || !nick.find()) throw new IOException(INVALID);
        String old = nick.group(1);
        int start = nick.start(1), end = nick.end(1);
        if (nick.find() || old.length() > 128 || old.matches(".*[\\p{Cc}\\p{Cf}:].*")) throw new IOException(INVALID);
        String updated = bom + text.substring(0, start) + target + text.substring(end);
        byte[] result = updated.getBytes(StandardCharsets.UTF_8);
        if (result.length > LIMIT) throw new IOException(INVALID);
        return new NicknameEdit(old, target, source.clone(), result, false);
    }

    // Only the attempted replacement, or a partial prefix of that write over the original,
    // is eligible for rollback. Never overwrite a separate edit made by Minecraft.
    private boolean matchesInterruptedWrite(byte[] current) {
        if (Arrays.equals(current, modified)) return true;
        if (current.length < original.length || current.length > Math.max(original.length, modified.length)) return false;
        int split = 0;
        while (split < Math.min(current.length, modified.length) && modified[split] == current[split]) split++;
        if (current.length > original.length) return split == current.length;
        while (split < current.length && current[split] == original[split]) split++;
        return split == current.length;
    }

    private static NicknameEdit readBackup(File backup) throws IOException {
        try (DataInputStream in = new DataInputStream(new FileInputStream(backup))) {
            String name = in.readUTF();
            int size = in.readInt();
            if (size <= 0 || size > LIMIT) throw new IOException(INVALID);
            byte[] data = new byte[size];
            in.readFully(data);
            return plan(data, name);
        }
    }

    private void saveBackup(File backup) throws IOException {
        File temp = File.createTempFile("nickname-", ".tmp", backup.getParentFile());
        try {
            try (FileOutputStream stream = new FileOutputStream(temp);
                 DataOutputStream out = new DataOutputStream(stream)) {
                out.writeUTF(newName);
                out.writeInt(original.length);
                out.write(original);
                out.flush();
                stream.getFD().sync();
            }
            Files.move(temp.toPath(), backup.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE);
            if (!Arrays.equals(readBackup(backup).original, original)) {
                throw new IOException("Не удалось создать резервную копию. Файл игры не изменён.");
            }
        } finally {
            temp.delete();
        }
    }

    synchronized void commit(Document doc, File backup) throws IOException {
        if (!Arrays.equals(original, doc.read())) throw new IOException(STALE);
        if (!recovery) saveBackup(backup);
        if (!Arrays.equals(original, doc.read())) {
            if (!recovery) backup.delete();
            throw new IOException(STALE);
        }
        try {
            doc.write(modified);
            if (!Arrays.equals(modified, doc.read())) throw new IOException(RECOVER);
            backup.delete();
        } catch (IOException | RuntimeException error) {
            if (recovery) throw new IOException(RECOVER, error);
            boolean restored = false;
            try {
                byte[] now = doc.read();
                if (matchesInterruptedWrite(now) && !Arrays.equals(now, original) &&
                        Arrays.equals(now, doc.read())) doc.write(readBackup(backup).original);
                restored = Arrays.equals(doc.read(), original);
            } catch (IOException | RuntimeException ignored) {
                // Keep the private backup until the user can re-select the same document.
            }
            if (restored) backup.delete();
            throw new IOException(restored ? "Не удалось изменить ник. Исходные настройки сохранены." : RECOVER, error);
        }
    }
}
