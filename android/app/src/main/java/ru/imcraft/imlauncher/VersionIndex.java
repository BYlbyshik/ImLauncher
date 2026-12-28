package ru.imcraft.imlauncher;

import java.io.*;
import java.net.URI;
import java.security.*;
import java.util.*;
import java.util.regex.*;
import org.json.*;

/** Version metadata only. Never derives a path from an arbitrary remote file name. */
final class VersionIndex {
    static final long LIMIT = 2L << 30;
    static final String GAME = "com.mojang.minecraftpe";
    static final String PREVIEW = "com.mojang.minecraftpreview";
    static final String VERSION = "[0-9]{1,5}(?:\\.[0-9]{1,5}){1,4}";
    private static final Pattern FILE = Pattern.compile("(pe|preview)-("+VERSION+")-([a-f0-9]{64})\\.apk");
    final String version, pkg, url, hash;
    final long bytes;

    VersionIndex(String version, String pkg, String url, String hash, long bytes) throws IOException {
        this(version,pkg,url,hash,bytes,false);
    }

    private VersionIndex(String version, String pkg, String url, String hash, long bytes, boolean unknown) throws IOException {
        if (!supported(pkg)) throw new IOException("Этот файл не относится к Minecraft PE или Preview.");
        if (!version.matches(VERSION)) throw new IOException("Некорректный номер версии Minecraft.");
        if (!hash.matches("[a-fA-F0-9]{64}")) throw new IOException("Нужна полная контрольная сумма SHA-256.");
        if ((!unknown && bytes <= 0) || bytes > LIMIT) throw new IOException("Допустимый размер файла APK — до 2 ГиБ.");
        this.version=version;
        this.pkg=pkg;
        this.url=url;
        this.hash=hash.toLowerCase(Locale.ROOT);
        this.bytes=bytes;
    }

    static VersionIndex direct(String wanted,String version,String url,String sha,String size) throws IOException {
        match(wanted,version);
        long bytes=-1;
        if(!size.isEmpty()) {
            if(!size.matches("[0-9]{1,10}")) throw new IOException("Введи размер в байтах или оставь поле пустым.");
            bytes=Long.parseLong(size);
        }
        return new VersionIndex(version,GAME,https(url),sha,bytes,size.isEmpty());
    }
    boolean visible(String wanted,String query) {
        return (wanted==null || wanted.isEmpty() || wanted.equals(version)) && version.contains(query);
    }
    long downloadLimit(long free) throws IOException {
        if(free<=0 || bytes>free) throw new IOException("Недостаточно места для этого APK.");
        return bytes>0?bytes:Math.min(free,LIMIT);
    }
    static boolean targetAllowed(int sdk,int target) {
        return sdk<34 || target>=(sdk==34?23:24);
    }
    static boolean supported(String pkg) { return GAME.equals(pkg) || PREVIEW.equals(pkg); }
    static String https(String value) throws IOException {
        try {
            URI uri=URI.create(value);
            if ("https".equalsIgnoreCase(uri.getScheme()) && uri.getHost()!=null &&
                    uri.getRawUserInfo()==null && uri.getFragment()==null && !value.contains("\\") &&
                    uri.getPort()!=0 && uri.getPort()<=65535 && value.length()<=4096) return value;
        } catch (IllegalArgumentException ignored) { }
        throw new IOException("Нужна прямая HTTPS-ссылка без логина и пароля.");
    }

    String key() {
        return (GAME.equals(pkg)?"pe":"preview")+"-"+version+"-"+hash+".apk";
    }
    static boolean validFile(String name) { return name!=null && FILE.matcher(name).matches(); }
    String title() { return (GAME.equals(pkg)?"Minecraft ":"Preview ")+version; }

    static VersionIndex local(File file) throws IOException {
        Matcher m=FILE.matcher(file.getName());
        if (!m.matches() || !file.isFile()) throw new IOException("Файл APK не найден.");
        return new VersionIndex(m.group(2),m.group(1).equals("pe")?GAME:PREVIEW,"",m.group(3),file.length());
    }

    static List<VersionIndex> read(String json) throws IOException {
        try {
            if(json==null || json.length()>1024*1024) throw new IOException("Каталог версий слишком большой.");
            JSONObject root=new JSONObject(json);
            if (root.getInt("format")!=1) throw new IOException("Поддерживается формат каталога 1.");
            JSONArray list=root.getJSONArray("versions");
            if (list.length()>1024 || list.length()==0) throw new IOException("В каталоге должно быть от 1 до 1024 версий.");
            LinkedHashMap<String,VersionIndex> entries=new LinkedHashMap<>();
            for(int i=0;i<list.length();i++) {
                JSONObject v=list.getJSONObject(i);
                VersionIndex entry=new VersionIndex(v.getString("version"),v.optString("package",GAME),
                    https(v.getString("url")),v.getString("sha256"),v.getLong("size"));
                if(entries.put(entry.key(),entry)!=null) throw new IOException("В каталоге повторяется один и тот же APK.");
            }
            return new ArrayList<>(entries.values());
        } catch (JSONException e) {
            throw new IOException("Проверь JSON каталога и поля version, size, url и sha256.",e);
        } catch (StackOverflowError e) {
            throw new IOException("Слишком много уровней вложенности в каталоге.",e);
        }
    }

    // MCPEHub pads the build number (.03), and the year-based editions may omit
    // the initial 1. Keep all components: 1.21.80 does not identify build 1.21.80.03.
    private static String hubBuild(String value) {
        if(value==null || !value.matches(VERSION))return "";
        if(value.matches("(?:2[6-9]|[3-9]\\d)\\.\\d+\\.\\d+"))value="1."+value;
        if(value.matches("1\\.\\d+\\.\\d+\\.\\d+")) {
            int build=value.lastIndexOf('.')+1;
            return value.substring(0,build)+Integer.parseInt(value.substring(build));
        }
        return value;
    }
    static boolean sameHubBuild(String wanted,String actual) {
        String key=hubBuild(wanted);
        return !key.isEmpty() && key.equals(hubBuild(actual));
    }
    static void matchHub(String wanted,String version,String pkg) throws IOException {
        if(!GAME.equals(pkg))throw new IOException("MCPEHub вернул другой пакет. Нужен Minecraft PE для Android.");
        if(!sameHubBuild(wanted,version))
            throw new IOException("В APK другая версия игры. Ожидалась "+wanted+", получена "+
                (version!=null&&version.matches(VERSION)?version:"неизвестная версия")+". Установка отменена.");
    }
    static void match(String wanted, String actual) throws IOException {
        if (wanted!=null && !wanted.isEmpty() && !wanted.equals(actual))
            throw new IOException("Ожидалась версия "+wanted+", в файле указана "+actual+".");
    }

    static MessageDigest digest() {
        try { return MessageDigest.getInstance("SHA-256"); }
        catch (NoSuchAlgorithmException e) { throw new AssertionError(e); }
    }
    static String hex(byte[] data) {
        StringBuilder s=new StringBuilder(data.length*2);
        for(byte b:data) s.append(Character.forDigit((b&255)>>>4,16)).append(Character.forDigit(b&15,16));
        return s.toString();
    }

    static String checksum(File f, VersionIndex expected) throws IOException {
        if (f.length()<=0 || f.length()>LIMIT || (expected!=null && expected.bytes>0 && f.length()!=expected.bytes))
            throw new IOException("Размер APK не соответствует ожидаемому.");
        MessageDigest sha=digest();
        try (InputStream in=new FileInputStream(f)) {
            byte[] buf=new byte[128 * 1024];
            for(int n;(n=in.read(buf))!=-1;) {
                if(Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
                sha.update(buf,0,n);
            }
        }
        String got=hex(sha.digest());
        if(expected!=null && !expected.hash.equals(got)) throw new IOException("Не совпадает SHA-256. Установка отменена.");
        return got;
    }
}
