package ru.imcraft.imlauncher;

import android.content.Context;
import android.content.pm.*;
import android.os.Build;
import java.io.*;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import org.json.*;
import ru.imcraft.imlauncher.GitHubReleases.Release;

/** The updater never shares its directory or trust policy with downloaded games. */
final class LauncherApk {
    private LauncherApk() {}

    // Cache one candidate, not the whole feed. On restore it passes through select() again.
    static String snapshot(Release r) {
        try {
            JSONObject asset=new JSONObject().put("name", r.url.substring(r.url.lastIndexOf('/')+1))
                .put("state","uploaded").put("browser_download_url",r.url)
                .put("digest","sha256:"+r.sha256).put("size",r.size);
            JSONObject item=new JSONObject().put("tag_name","android-v"+r.version).put("draft",false)
                .put("body",r.notes.substring(0,Math.min(4096,r.notes.length())))
                .put("assets",new JSONArray().put(asset));
            return new JSONArray().put(item).toString();
        } catch (JSONException e) { throw new IllegalStateException(e); }
    }

    static File file(Context context, Release release) {
        return new File(VersionProvider.updates(context),release.sha256+".apk");
    }

    static void sweep(Context context, Release keep) {
        File[] entries=VersionProvider.updates(context).listFiles();
        if (entries==null) return;
        for (File f:entries) {
            if (f.getName().matches("[a-f0-9]{64}\\.apk") && (keep==null || !f.equals(file(context,keep)))) f.delete();
            if (f.getName().startsWith("loading-") && System.currentTimeMillis()-f.lastModified()>86400000L) f.delete();
        }
    }

    static void fetch(Context context,Release r,Download.Progress progress) throws IOException {
        File folder=VersionProvider.updates(context);
        if (!folder.isDirectory() && !folder.mkdirs()) throw new IOException("Не удалось открыть папку обновлений.");
        if (folder.getUsableSpace()<r.size+8*1024*1024) throw new IOException("Недостаточно места для обновления.");
        File partial=File.createTempFile("loading-",".apk",folder);
        try {
            Download.githubApk(r.url,partial,r.size,progress);
            verify(context,r,partial);
            if(Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
            Files.move(partial.toPath(),file(context,r).toPath(),StandardCopyOption.ATOMIC_MOVE,StandardCopyOption.REPLACE_EXISTING);
        } finally { partial.delete(); }
    }

    static void verify(Context context,Release release,File apk) throws IOException {
        if (apk.length()!=release.size || !VersionIndex.checksum(apk,null).equals(release.sha256))
            throw new IOException("Файл не совпадает с опубликованным на GitHub. Скачай обновление заново.");
        PackageManager pm=context.getPackageManager();
        PackageInfo next=pm.getPackageArchiveInfo(apk.getAbsolutePath(),VersionApk.flags());
        if (next==null || !context.getPackageName().equals(next.packageName) ||
                !release.version.equals(next.versionName) || next.applicationInfo==null)
            throw new IOException("Этот файл не соответствует выпуску ImLauncher.");
        if (next.applicationInfo.minSdkVersion>Build.VERSION.SDK_INT)
            throw new IOException("Для этого выпуска нужна более новая версия Android.");
        try {
            PackageInfo current=pm.getPackageInfo(context.getPackageName(),VersionApk.flags());
            if (VersionApk.versionCode(next)<=VersionApk.versionCode(current))
                throw new IOException("Уже установлена эта или более новая сборка.");
            if (!VersionApk.signer(current).equals(VersionApk.signer(next)))
                throw new IOException("Подпись не совпадает с установленным ImLauncher. Обновление остановлено.");
        } catch(PackageManager.NameNotFoundException e) {
            throw new IOException("Не удалось проверить установленную версию.");
        }
    }
}
