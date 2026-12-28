package ru.imcraft.imlauncher;

import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;

/** Tests use only temporary fixtures and an in-memory target. No Android device is needed. */
public final class NicknameEditTest {
    private static int checked;
    private interface Checked { void run() throws IOException; }
    private static void reject(Checked action) throws IOException {
        try {
            action.run();
            throw new AssertionError("Unexpected success");
        } catch (IOException expected) { checked++; }
    }
    private static void check(boolean ok) {
        if (!ok) throw new AssertionError("Failed check " + (checked + 1));
        checked++;
    }
    private static byte[] bytes(String text) { return text.getBytes(StandardCharsets.UTF_8); }
    private static final String SETTINGS = "\ufeffmp_username:Alex\r\ngame_thirdperson:0\n" +
            "game_language:ru_RU\rgfx_viewdistance:256\r\ngame_haschosennottosignintoxbl:0\n" +
            "unknown_item:Привет:тест\n\nother:without trailing newline";

    private static class Doc implements NicknameEdit.Document {
        byte[] current = bytes(SETTINGS);
        int reads, writes;
        public byte[] read() {
            reads++;
            return current.clone();
        }
        public void write(byte[] next) throws IOException {
            writes++;
            current = next.clone();
        }
    }

    private static void test(File backup) throws IOException {
        for (String invalid : new String[]{"", "name\nother:field", "test:hey", "name\r", "bad\u0000x",
                "fake\u202eguy", "§cName", " leading", "a/b", "012345678901234567890123456789012"}) {
            check(!NicknameEdit.valid(invalid));
        }
        for (String target : new String[]{"A", "Игрок 123", "King_Grif-09"}) {
            Doc doc = new Doc();
            NicknameEdit edit = NicknameEdit.preview("options.txt", doc.current, target, backup);
            check(edit.oldName.equals("Alex") && edit.newName.equals(target) && !backup.exists());
            edit.commit(doc, backup);
            check(Arrays.equals(doc.current, bytes(SETTINGS.replace("Alex", target))) && !backup.exists());
        }
        byte[] untouched = bytes(SETTINGS);
        reject(() -> NicknameEdit.preview("other.txt", untouched, "Name", backup));
        reject(() -> NicknameEdit.preview("options.txt", new byte[]{(byte)0xff}, "Name", backup));
        reject(() -> NicknameEdit.preview("options.txt", bytes("mp_username:A\nunrelated:X"), "Name", backup));
        reject(() -> NicknameEdit.preview("options.txt", bytes(SETTINGS + "\nmp_username:B"), "Name", backup));
        reject(() -> NicknameEdit.preview("options.txt", bytes(SETTINGS.replace("mp_username:", "")), "Name", backup));
        reject(() -> NicknameEdit.preview("options.txt", new byte[NicknameEdit.LIMIT + 1], "Name", backup));
        NicknameEdit edit = NicknameEdit.preview("options.txt", untouched, "Neo", backup);
        Doc stale = new Doc();
        stale.current = bytes(SETTINGS + "!");
        reject(() -> edit.commit(stale, backup));
        check(stale.writes == 0 && !backup.exists());
        Doc concurrent = new Doc() {
            @Override public byte[] read() {
                if (reads == 1) current = bytes(SETTINGS + "!");
                return super.read();
            }
        };
        reject(() -> edit.commit(concurrent, backup));
        check(concurrent.writes == 0);
        Doc failing = new Doc() {
            @Override public void write(byte[] next) throws IOException {
                check(backup.isFile());
                if (writes == 0) {
                    writes++;
                    System.arraycopy(next, 0, current, 0, 29);
                    throw new IOException("Synthetic interruption");
                }
                super.write(next);
            }
        };
        reject(() -> edit.commit(failing, backup));
        check(Arrays.equals(untouched, failing.current) && !backup.exists());
        Doc denied = new Doc() {
            @Override public void write(byte[] next) throws IOException {
                if (writes++ == 0) System.arraycopy(next, 0, current, 0, 32);
                throw new IOException("Synthetic denied write");
            }
        };
        reject(() -> edit.commit(denied, backup));
        check(backup.isFile());
        NicknameEdit restore = NicknameEdit.preview("options.txt", denied.current, "Other", backup);
        check(restore.recovery && restore.newName.equals("Alex"));
        Doc repaired = new Doc();
        repaired.current = denied.current.clone();
        restore.commit(repaired, backup);
        check(Arrays.equals(untouched, repaired.current) && !backup.exists());
        Doc thirdParty = new Doc() {
            @Override public void write(byte[] next) throws IOException {
                writes++;
                current = bytes(SETTINGS.replace("256", "512"));
                throw new IOException("Synthetic external change");
            }
        };
        reject(() -> edit.commit(thirdParty, backup));
        check(thirdParty.writes == 1 && Arrays.equals(thirdParty.current, bytes(SETTINGS.replace("256", "512"))));
        check(!NicknameEdit.preview("options.txt", thirdParty.current, "Other", backup).recovery);
    }

    public static void main(String[] args) throws IOException {
        File dir = Files.createTempDirectory("imlauncher-nick-test").toFile();
        File backup = new File(dir, "test.bak");
        try {
            test(backup);
            System.out.println("NicknameEdit: " + checked + " checks passed");
        } finally {
            Files.deleteIfExists(backup.toPath());
            Files.deleteIfExists(dir.toPath());
        }
    }
}
