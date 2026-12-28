package ru.imcraft.imlauncher;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.util.LruCache;
import android.widget.ImageView;
import java.io.IOException;
import java.util.concurrent.*;
import java.util.*;

/** Small bounded thumbnail cache. Recycled rows cannot receive an old request's pixels. */
final class HubArt {
    private final LruCache<String,Bitmap> images = new LruCache<String,Bitmap>(8*1024*1024) {
        @Override protected int sizeOf(String key, Bitmap value) { return value.getAllocationByteCount(); }
    };
    private final ThreadPoolExecutor pool = new ThreadPoolExecutor(3,3,20,TimeUnit.SECONDS,
        new LinkedBlockingQueue<Runnable>(24),new ThreadPoolExecutor.DiscardOldestPolicy());
    HubArt() { pool.allowCoreThreadTimeOut(true); }
    private volatile boolean closed;
    void close() { closed=true;pool.shutdownNow();images.evictAll(); }

    void bind(ImageView image,String url,int placeholder) {
        image.setTag(url);
        Bitmap existing = images.get(url);
        if(existing!=null) {image.setImageBitmap(existing);return;}
        image.setImageResource(placeholder);
        if(closed || !url.startsWith("https://mcpehub.org/"))return;
        pool.execute(()->{
            if(closed)return;
            try {
                byte[] blob = Download.bytes(url,5L<<20);
                BitmapFactory.Options opts = new BitmapFactory.Options();
                opts.inJustDecodeBounds=true;
                BitmapFactory.decodeByteArray(blob,0,blob.length,opts);
                if (opts.outWidth<1||opts.outHeight<1||opts.outWidth>12000||opts.outHeight>12000)return;
                opts.inJustDecodeBounds=false;
                opts.inSampleSize=1;
                while (opts.outWidth / opts.inSampleSize > 880 || opts.outHeight / opts.inSampleSize > 600)
                    opts.inSampleSize*=2;
                opts.inPreferredConfig=Bitmap.Config.RGB_565;
                Bitmap bitmap=BitmapFactory.decodeByteArray(blob,0,blob.length,opts);
                if(bitmap==null||closed)return;
                images.put(url,bitmap);
                image.post(()->{if(!closed&&url.equals(image.getTag()))image.setImageBitmap(bitmap);});
            } catch(IOException|RuntimeException ignored) { /* offline placeholder */ }
        });
    }
}
