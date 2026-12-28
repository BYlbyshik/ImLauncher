package ru.imcraft.imlauncher;

import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import javax.net.ssl.HttpsURLConnection;

/** Foreground HTTPS transfers. Follow only HTTPS redirects and never forward credentials. */
final class Download {
    interface Progress { void update(long received, long total) throws IOException; }
    private enum Source { GENERAL, HUB_PAGE, HUB_APK }
    private Download() {}

    static String hubText(String url) throws IOException {
        ByteArrayOutputStream out=new ByteArrayOutputStream(8192);
        read(url,null,out,4L<<20,null,Source.HUB_PAGE);
        return new String(out.toByteArray(),StandardCharsets.UTF_8);
    }

    static long hubApk(String url,String page,File target,long limit,Progress progress) throws IOException {
        checkHub(new URL(page));
        return file(url,page,target,limit,progress,Source.HUB_APK);
    }


    static String text(String url) throws IOException {
        return new String(bytes(url, 4L << 20), StandardCharsets.UTF_8);
    }

    static byte[] bytes(String url, long limit) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream(8192);
        read(url, null, out, limit, null, Source.GENERAL);
        return out.toByteArray();
    }

    static long file(String url, File target, long limit, Progress progress) throws IOException {
        return file(url, null, target, limit, progress);
    }

    static long file(String url, String referer, File target, long limit, Progress progress) throws IOException {
        return file(url,referer,target,limit,progress,Source.GENERAL);
    }

    private static long file(String url,String referer,File target,long limit,Progress progress,Source source) throws IOException {
        boolean complete = false;
        try {
            long count;
            try (FileOutputStream stream = new FileOutputStream(target)) {
                count = read(url, referer, stream, limit, progress,source);
                stream.getFD().sync();
            }
            complete = true;
            return count;
        } finally {
            if (!complete) target.delete();
        }
    }

    static void check(URL url) throws IOException {
        if (!"https".equalsIgnoreCase(url.getProtocol()) || url.getHost().isEmpty()
            || url.getUserInfo() != null || url.toString().indexOf('\\') >= 0
            || url.toString().indexOf('\r') >= 0 || url.toString().indexOf('\n') >= 0)
            throw new IOException("Нужен корректный адрес HTTPS.");
    }
    static void checkHub(URL target) throws IOException {
        check(target);
        if (!"mcpehub.org".equalsIgnoreCase(target.getHost()) ||
                (target.getPort()!=-1 && target.getPort()!=443) || target.getRef()!=null)
            throw new IOException("MCPEHub перенаправил запрос за пределы сайта. Загрузка остановлена.");
    }

    private static void interrupted() throws IOException {
        if (Thread.currentThread().isInterrupted()) throw new InterruptedIOException("Загрузка отменена.");
    }
    private static long read(String url, String referer, OutputStream output, long limit, Progress progress, Source source)
            throws IOException {
        URL target = new URL(url);
        for (int hops = 0; hops <= 5; hops++) {
            interrupted();
            if (source==Source.GENERAL) check(target); else checkHub(target);
            HttpsURLConnection http = (HttpsURLConnection) target.openConnection();
            try {
                http.setInstanceFollowRedirects(false);
                http.setUseCaches(false);
                http.setConnectTimeout(12000);
                http.setReadTimeout(18000);
                http.setRequestProperty("User-Agent", "ImLauncher/0.3 (Android; Mobile)");
                http.setRequestProperty("Accept-Encoding", "identity");
                if (referer != null && target.getHost().equalsIgnoreCase("mcpehub.org")
                        && referer.startsWith("https://mcpehub.org/")) http.setRequestProperty("Referer",referer);
                int status = http.getResponseCode();
                if (status == 301 || status == 302 || status == 303 || status == 307 || status == 308) {
                    String next = http.getHeaderField("Location");
                    if (next == null || next.trim().isEmpty()) throw new IOException("Ссылка больше не действует.");
                    target = new URL(target,next);
                    continue;
                }
                if (status != 200) throw new IOException("Сервер ответил HTTP " + status + ".");
                long size = http.getContentLengthLong();
                if (size>limit) throw new IOException("Слишком большой файл или не хватает места.");
                try (BufferedInputStream stream = new BufferedInputStream(http.getInputStream())) {
                    if(source==Source.HUB_APK) {
                        stream.mark(4);
                        if(stream.read()!='P'||stream.read()!='K'||stream.read()!=3||stream.read()!=4)
                            throw new IOException("Вместо APK сайт вернул другой файл. Попробуй скачать ещё раз.");
                        stream.reset();
                    }
                    return copy(stream,output,size,limit,progress);
                }
            } finally { http.disconnect(); }
        }
        throw new IOException("Слишком много перенаправлений.");
    }

    static long copy(InputStream stream,OutputStream output,long size,long limit,Progress progress) throws IOException {
        if (size > limit || limit <= 0) throw new IOException("Слишком большой файл или не хватает места.");
        long total = 0, last = System.nanoTime();
        byte[] chunk = new byte[65536];
        if (progress != null) progress.update(0,size);
        while (true) {
            interrupted();
            int len = stream.read(chunk);
            if (len < 0) break;
            if (len == 0 || total > limit - len) throw new IOException("Превышен размер файла.");
            output.write(chunk,0,len);
            total += len;
            long time = System.nanoTime();
            if (progress != null && time - last >= 120_000_000L) {
                progress.update(total,size);
                last = time;
            }
        }
        interrupted();
        if (total == 0 || (size >= 0 && total != size)) throw new IOException("Загрузка оборвалась. Попробуй ещё раз.");
        if (progress != null) progress.update(total,size);
        return total;
    }
}
