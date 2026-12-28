package ru.imcraft.imlauncher;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

/**
 * JVM-only regression checks. Compile together with PackArchive.java and org.json on the
 * classpath, then run ru.imcraft.imlauncher.PackArchiveTest. No Android device required.
 */
public final class PackArchiveTest {
    private static int checked;
    private interface Checked { void run() throws IOException; }

    private static void reject(Checked action) throws IOException {
        try {
            action.run();
            throw new AssertionError("Invalid input accepted");
        } catch (IOException expected) {
            checked++;
        }
    }

    private static void check(boolean ok) {
        if (!ok) throw new AssertionError("Failed check " + (checked + 1));
        checked++;
    }

    private static byte[] zip(Object... entries) throws IOException {
        ByteArrayOutputStream result = new ByteArrayOutputStream();
        try (ZipOutputStream archive = new ZipOutputStream(result)) {
            for (int i = 0; i < entries.length; i += 2) {
                archive.putNextEntry(new ZipEntry((String)entries[i]));
                Object data = entries[i+1];
                archive.write(data instanceof byte[] ? (byte[])data : ((String)data).getBytes(StandardCharsets.UTF_8));
                archive.closeEntry();
            }
        }
        return result.toByteArray();
    }

    private static PackArchive inspect(String name, byte[] input) throws IOException {
        File file = File.createTempFile("bedrock-test", ".partial");
        try {
            Files.write(file.toPath(), input);
            return PackArchive.inspect(file, name);
        } finally {
            Files.deleteIfExists(file.toPath());
        }
    }

    private static String manifest(String type) {
        return "{\"header\":{\"name\":\"pack.name\",\"version\":[1,2,3]},\"modules\":[{\"type\":\"" +
                type + "\"}]}";
    }

    public static void main(String[] args) throws IOException {
        byte[] resource = zip("manifest.json", "\ufeff" + manifest("resources"),
                "texts/ru_RU.lang", "pack.name=§bЗимний лес ## comment\n");
        PackArchive pack = inspect("Winter.MCPACK", resource);
        check(pack.type.equals("resource") && pack.name.equals("Зимний лес"));
        check(pack.version.equals("1.2.3") && pack.originalName.equals("Winter.mcpack"));
        for (String type : new String[]{"data", "script", "skin_pack"}) {
            PackArchive mod = inspect("Custom.mcpack", zip("manifest.json",
                    manifest(type).replace("[1,2,3]", "\"2.3.4-beta\"")));
            check(mod.type.equals(type.equals("skin_pack") ? "skin" : "behavior"));
            check(mod.name.equals("Custom") && mod.version.equals("2.3.4-beta"));
        }
        check(inspect("Two.mcaddon", zip("R.mcpack", resource,
                "B/manifest.json", manifest("data"))).type.equals("addon"));
        check(inspect("Bundle.mcaddon", zip("B/manifest.json", manifest("data"),
                "B/texts/en_US.lang", "pack.name=Special")).name.equals("Special"));
        reject(() -> inspect("Fake.mcaddon", zip("B.mcpack", "not a pack")));
        check(inspect("Example.mctemplate", zip("manifest.json", manifest("world_template"))).type.equals("template"));
        PackArchive world = inspect("Map.mcworld", zip("level.dat", "bedrock", "levelname.txt", "Castle\n"));
        check(world.name.equals("Castle") && world.type.equals("world"));
        reject(() -> inspect("not-a-world.mcworld", resource));
        reject(() -> inspect("fake.mod", resource));
        reject(() -> inspect("fake.mcpack", new byte[26]));
        reject(() -> inspect("bad.mcpack", zip("manifest.json", "{")));
        reject(() -> inspect("bad.mcpack", zip("manifest.json", new byte[262145])));
        reject(() -> inspect("bad.mcaddon", zip("unrelated.dat", "file")));
        reject(() -> inspect("bad.mcpack", zip("manifest.json", manifest("resources"), "../escape", "data")));
        reject(() -> inspect("bad.mcpack", zip("manifest.json", manifest("resources"), "C:/escape", "data")));
        reject(() -> inspect("bad.mcpack", zip("manifest.json",
                "{\"header\":" + new String(new char[60]).replace("\0", "[") + "}")));
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        check(PackArchive.copy(new ByteArrayInputStream(resource), output, resource.length) == resource.length);
        reject(() -> PackArchive.copy(new ByteArrayInputStream(resource), output, resource.length - 1));
        String key = "1234567890abcdef1234567890abcdef.mcaddon";
        check(PackArchive.validKey(key));
        check(!PackArchive.validKey("../" + key));
        check(!PackArchive.validKey(key + ".info"));
        check(!PackArchive.validKey(key + "/abc"));
        File folder=Files.createTempDirectory("hub-bundle").toFile();
        File bundle=File.createTempFile("hub-bundle", ".zip");
        java.util.List<String> skipped=new java.util.ArrayList<>();
        byte[] map=zip("level.dat","world","levelname.txt","Village");
        byte[] mod=zip("MyPack.mcpack",resource);
        try {
            Files.write(bundle.toPath(),zip("карта/world.mcworld",map,"моды/addon.mcaddon",mod,
                "ignored.exe","ignored","readme.txt","description"));
            java.util.List<PackArchive.Part> parts=PackArchive.bundle(bundle,folder,map.length+mod.length,skipped);
            check(parts.size()==2 && folder.list().length==2);
            check(parts.get(0).metadata.type.equals("world") && parts.get(0).metadata.name.equals("Village"));
            check(parts.get(1).metadata.type.equals("addon") && parts.get(1).metadata.originalName.equals("addon.mcaddon"));
            for(PackArchive.Part part:parts) {
                check(part.file.getName().endsWith(".partial") && part.file.getParentFile().equals(folder));
                Files.delete(part.file.toPath());
            }
            reject(()->PackArchive.bundle(bundle,folder,map.length+mod.length-1,skipped));
            check(folder.list().length==0);
            for (byte[] bad : new byte[][] {
                    zip("../escape.mcpack",resource),zip("C:/bad.mcpack",resource),
                    zip("nested.zip",zip("hello.mcpack",resource)),zip("file.exe","exe"),
                    zip("bad.mcworld",resource), zip("bad.mcaddon","not zip")}) {
                Files.write(bundle.toPath(),bad);
                reject(()->PackArchive.bundle(bundle,folder,PackArchive.MAX_BYTES,skipped));
                check(folder.list().length==0);
            }
            skipped.clear();
            Files.write(bundle.toPath(),zip("map.mcworld",map,"broken.mcaddon",zip("bad\\\\manifest.json",manifest("data"))));
            parts = PackArchive.bundle(bundle,folder,PackArchive.MAX_BYTES,skipped);
            check(parts.size()==1 && parts.get(0).metadata.type.equals("world"));
            check(skipped.size()==1 && skipped.get(0).equals("broken.mcaddon"));
            check(folder.list().length==1);
            Files.delete(parts.get(0).file.toPath());
            Object[] many = new Object[50];
            for(int i=0;i<25;i++){many[i*2]="pack"+i+".mcpack"; many[i*2+1]=resource;}
            Files.write(bundle.toPath(),zip(many));
            reject(()->PackArchive.bundle(bundle,folder,PackArchive.MAX_BYTES,skipped));
            check(folder.list().length==0);
            Thread.currentThread().interrupt();
            try { reject(()->PackArchive.bundle(bundle,folder,PackArchive.MAX_BYTES,skipped)); }
            finally {Thread.interrupted();}
            check(folder.list().length==0);
        } finally {
            Files.deleteIfExists(bundle.toPath());
            for(File leftover:folder.listFiles())Files.deleteIfExists(leftover.toPath());
            Files.deleteIfExists(folder.toPath());
        }
        System.out.println("PackArchive: " + checked + " checks passed");
    }
}
