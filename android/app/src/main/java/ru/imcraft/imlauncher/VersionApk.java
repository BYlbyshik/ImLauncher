package ru.imcraft.imlauncher;

import android.content.Context;
import android.content.pm.*;
import android.net.Uri;
import android.os.Build;
import java.io.*;
import java.util.*;
import java.util.zip.ZipFile;

final class VersionApk {
    static final class Incompatible extends IOException {
        Incompatible(String explanation){super(explanation);}
    }
    private static final long RESERVE=64L<<20;
    final VersionIndex item;
    final String signer;
    final long code;
    final String current;
    final boolean same, older;

    private VersionApk(VersionIndex item, String signer, long code, PackageInfo old) {
        this.item=item;
        this.signer=signer;
        this.code=code;
        current=old==null?"":String.valueOf(old.versionName);
        same=old!=null && versionCode(old)==code && item.version.equals(current);
        older=old!=null && versionCode(old)>code;
    }

    @SuppressWarnings("deprecation")
    private static int flags() {
        return Build.VERSION.SDK_INT>=28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
    }
    @SuppressWarnings("deprecation")
    private static long versionCode(PackageInfo info) {
        return Build.VERSION.SDK_INT>=28 ? info.getLongVersionCode() : info.versionCode;
    }
    @SuppressWarnings("deprecation")
    private static String signer(PackageInfo info) throws IOException {
        Signature[] sig=Build.VERSION.SDK_INT>=28 ?
            (info.signingInfo==null?null:info.signingInfo.getApkContentsSigners()) : info.signatures;
        if(sig==null || sig.length!=1 || sig[0]==null) throw new IOException("Не удалось однозначно определить подпись APK.");
        return VersionIndex.hex(VersionIndex.digest().digest(sig[0].toByteArray()));
    }
    private static PackageInfo installed(Context c,String pkg) {
        try { return c.getPackageManager().getPackageInfo(pkg,flags()); }
        catch(PackageManager.NameNotFoundException ignored) {return null;}
    }
    boolean isInstalled(Context c) throws IOException {
        PackageInfo old=installed(c,item.pkg);
        return old!=null && code==versionCode(old) && item.version.equals(old.versionName) && signer.equals(signer(old));
    }

    // The catalog provides a short-lived URL, not a user-supplied digest.
    static VersionApk prepare(Context c, VersionIndex expected, Uri local, String wanted,
                              McpeHub.DownloadFile hubFile, String referer, Download.Progress progress)
            throws IOException {
        if(hubFile!=null && (local!=null || expected!=null || referer==null))
            throw new IOException("Некорректный источник APK.");
        File dir=VersionProvider.folder(c);
        if (!dir.isDirectory() && !dir.mkdirs()) throw new IOException("Нет доступа к папке версий.");
        File source=expected==null?null:new File(dir,expected.key());
        boolean cached=source!=null && source.isFile();
        if (!cached && local==null && hubFile==null && (expected==null || expected.url.isEmpty()))
            throw new IOException("Файл APK не найден. Добавь его снова.");
        long space=dir.getUsableSpace()-RESERVE;
        if (!cached && (space<=0 || (expected!=null && expected.bytes>space)))
            throw new IOException("Недостаточно места для этого APK.");
        File file=cached?source:File.createTempFile("loading-",".apk",dir);
        try {
            if (!cached) {
                if (hubFile!=null) Download.hubApk(hubFile.url,referer,file,Math.min(space,VersionIndex.LIMIT),progress);
                else if (local!=null) copy(c,local,file,space,progress);
                else Download.file(expected.url,file,expected.downloadLimit(space),progress);
            }
            progress.update(-1,0);
            String hash=VersionIndex.checksum(file,expected);
            // Android only parses single APKs here. Reject incomplete bundles and foreign ABIs.
            try(ZipFile apk=new ZipFile(file)) {
                if(apk.getEntry("AndroidManifest.xml")==null)
                    throw new Incompatible("Нужен одиночный APK. Файлы XAPK, APKS и архивы не поддерживаются.");
                boolean compatible=false;
                for(String abi:Build.SUPPORTED_ABIS) {
                    if(apk.getEntry("lib/"+abi+"/libminecraftpe.so")!=null) compatible=true;
                }
                if(!compatible) throw new Incompatible("Нет библиотеки Minecraft для этого устройства. Выбери полный APK подходящей архитектуры.");
            } catch(java.util.zip.ZipException e) {throw new IOException("Файл повреждён или не является APK.");}
            PackageInfo info=c.getPackageManager().getPackageArchiveInfo(file.getAbsolutePath(),flags());
            if(info==null || info.versionName==null || !VersionIndex.supported(info.packageName))
                throw new Incompatible("Не удалось подтвердить пакет Minecraft PE или Preview.");
            if(expected!=null && !expected.pkg.equals(info.packageName))
                throw new Incompatible("Имя пакета не совпадает с каталогом.");
            try {
                if(hubFile!=null) VersionIndex.matchHub(wanted,info.versionName,info.packageName);
                else VersionIndex.match(expected==null?wanted:expected.version,info.versionName);
            } catch(IOException wrongVersion) { throw new Incompatible(wrongVersion.getMessage()); }
            if(info.applicationInfo==null || info.applicationInfo.minSdkVersion>Build.VERSION.SDK_INT)
                throw new Incompatible("Этой версии требуется более новый Android.");
            String fingerprint=signer(info);
            PackageInfo old=installed(c,info.packageName);
            if (old!=null && !signer(old).equals(fingerprint))
                throw new Incompatible("Подпись APK отличается от установленной игры. Для обновления нужен файл с той же подписью.");
            VersionIndex item=new VersionIndex(info.versionName,info.packageName,"",hash,file.length());
            VersionApk result=new VersionApk(item,fingerprint,versionCode(info),old);
            if(!result.same && !VersionIndex.targetAllowed(Build.VERSION.SDK_INT,info.applicationInfo.targetSdkVersion))
                throw new Incompatible("Android на этом устройстве блокирует установку настолько старых приложений. Выбери более новую версию игры.");
            File target=new File(dir,item.key());
            if (Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
            if (!cached && !file.renameTo(target)) throw new IOException("Не удалось сохранить APK.");
            return result;
        } finally {
            if(!cached && file.exists()) file.delete();
        }
    }

    private static void copy(Context c, Uri uri, File file, long space, Download.Progress progress) throws IOException {
        if(!"content".equals(uri.getScheme())) throw new IOException("Выбери документ в системном окне.");
        try (InputStream input=c.getContentResolver().openInputStream(uri);
             OutputStream out=new FileOutputStream(file)) {
            if(input==null) throw new IOException("Не удалось открыть документ.");
            long bytes=0;
            byte[] buf=new byte[128*1024];
            for(int n;(n=input.read(buf))!=-1;) {
                if(Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
                if((bytes+=n)>VersionIndex.LIMIT) throw new IOException("Размер APK превышает 2 ГиБ.");
                if(bytes>space) throw new IOException("Недостаточно места в памяти устройства.");
                out.write(buf,0,n);
                progress.update(bytes,0);
            }
        }
    }
}
