package ru.imcraft.imlauncher;

import android.content.Context;
import android.graphics.*;
import android.graphics.drawable.GradientDrawable;
import android.view.View;
import android.view.animation.AccelerateDecelerateInterpolator;
import android.widget.FrameLayout;
import android.widget.ImageView;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;

/** Two layers for smooth transitions, no network fetches or unbounded bitmap cache. */
final class Panorama extends FrameLayout {
    static final String[] NAMES={"Альпы","Сакура","Завод","Элизиум"};
    static final int[] THUMBS={R.drawable.thumb_01,R.drawable.thumb_02,R.drawable.thumb_03,R.drawable.thumb_04};
    private static final int[] ART={R.drawable.scene_01,R.drawable.scene_02,R.drawable.scene_03,R.drawable.scene_04};
    private final ScheduledExecutorService worker=Executors.newSingleThreadScheduledExecutor();
    private final BitmapFactory.Options decoding = new BitmapFactory.Options();
    private ScheduledFuture<?> pending;
    private final AtomicInteger generation=new AtomicInteger();
    private final Poster[] walls=new Poster[2];
    private final View veil;
    private int shown;

    Panorama(Context context,int first) {
        super(context);
        android.app.ActivityManager am = (android.app.ActivityManager)context.getSystemService(Context.ACTIVITY_SERVICE);
        if(am != null && am.isLowRamDevice()) decoding.inPreferredConfig = Bitmap.Config.RGB_565;
        for(int i=0;i<2;++i){
            walls[i]=new Poster(context);
            addView(walls[i],new LayoutParams(-1,-1));
        }
        walls[0].setImageResource(THUMBS[first]);walls[0].fit();
        walls[1].setAlpha(0f);
        veil = new View(context); addView(veil,new LayoutParams(-1,-1));
        choose(first);
    }
    void tone(boolean playing,boolean wide) {
        int[] colors=playing
            ? (wide?new int[]{0xc9071422,0x99091220,0x4d061223,0x8c071321}:new int[]{0xb7061221,0x06061221,0x8c061321,0xe8081423,0xff081321})
            : new int[]{0xe4091524,0xf407121f,0xfe07121f};
        GradientDrawable.Orientation axis=playing&&wide?GradientDrawable.Orientation.LEFT_RIGHT:GradientDrawable.Orientation.TOP_BOTTOM;
        veil.setBackground(new GradientDrawable(axis,colors));
    }
    void choose(int index) {
        final int request=generation.incrementAndGet();
        // Coalesce rapid taps on the carousel instead of decoding every intermediate JPEG.
        if (pending != null) pending.cancel(false);
        pending = worker.schedule(()->{
            if(request!=generation.get())return;
            Bitmap image=BitmapFactory.decodeResource(getResources(),ART[index],decoding);
            if(image==null||request!=generation.get())return;
            image.prepareToDraw();
            post(()->{
                if(request!=generation.get())return;
                Poster old=walls[shown];
                shown=1-shown;
                Poster next=walls[shown];
                old.animate().cancel();next.animate().cancel();old.setAlpha(1f);
                next.setImageBitmap(image);next.fit();next.setAlpha(0f);
                next.bringToFront();veil.bringToFront();
                next.animate().alpha(1f).setDuration(380).setInterpolator(new AccelerateDecelerateInterpolator())
                    .withEndAction(()->{old.setAlpha(0f);old.setImageDrawable(null);}).start();
            });
        }, request==1?0:65, TimeUnit.MILLISECONDS);
    }
    void stop(){generation.incrementAndGet();worker.shutdownNow();}
    private static final class Poster extends ImageView {
        Poster(Context c){super(c);setScaleType(ScaleType.MATRIX);}
        @Override protected void onSizeChanged(int w,int h,int oldW,int oldH){
            super.onSizeChanged(w,h,oldW,oldH);fit();
        }
        void fit(){
            if(getDrawable()==null||getWidth()==0||getHeight()==0)return;
            int w=getDrawable().getIntrinsicWidth(),h=getDrawable().getIntrinsicHeight();
            float scale=Math.max(getWidth()/(float)w,getHeight()/(float)h);
            // The visual focus in all four panoramas sits towards the right.
            Matrix matrix=new Matrix();matrix.setScale(scale,scale);
            matrix.postTranslate((getWidth()-w*scale)*.77f,(getHeight()-h*scale)*.4f);
            setImageMatrix(matrix);
        }
    }
}
