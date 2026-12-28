package ru.imcraft.imlauncher;

import android.app.Activity;
import android.app.Dialog;
import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.*;
import android.graphics.drawable.*;
import android.text.TextUtils;
import android.view.*;
import android.view.animation.DecelerateInterpolator;
import android.widget.*;

/** Small native control kit, with dimensions in dp and system font scaling. */
abstract class Ui extends Activity {
    static final int FILL = ViewGroup.LayoutParams.MATCH_PARENT, AUTO = ViewGroup.LayoutParams.WRAP_CONTENT;
    static final int MINT=0xff58f5ba, BRIGHT=0xfff8fbff, MUTED=0xffbbc8d6, INK=0xff071b1c;
    static final int CARD=0xe8192637, SUBTLE=0x26ffffff, ERROR=0xffff9f9e;
    static final int PLAY=1, BOX=2, USER=3, DOWNLOAD=4, NEXT=5, COPY=6, CHECK=7,
        LAYERS=8, CLOSE=9, WORLD=10, STORE=11, PLUS=12, FILE=13, FACE=14, ARROW=15;

    int dp(int value) { return Math.round(value * getResources().getDisplayMetrics().density); }
    LinearLayout line(boolean vertical) {
        LinearLayout l = new LinearLayout(this);
        l.setOrientation(vertical ? LinearLayout.VERTICAL : LinearLayout.HORIZONTAL);
        l.setGravity(vertical ? Gravity.START : Gravity.CENTER_VERTICAL);
        return l;
    }
    LinearLayout row(){return line(false);}
    LinearLayout column(){return line(true);}
    <T extends View> T put(LinearLayout host,T view,int w,int h,float weight){
        host.addView(view,new LinearLayout.LayoutParams(w,h,weight)); return view;
    }
    <T extends View> T put(LinearLayout host,T view){return put(host,view,FILL,AUTO,0);}
    void gap(LinearLayout parent,int n){
        boolean vertical = parent.getOrientation()==LinearLayout.VERTICAL;
        put(parent,new Space(this),vertical ? 1:dp(n),vertical ? dp(n):1,0);
    }
    void spring(LinearLayout parent){put(parent,new Space(this),0,0,1);}
    TextView text(String value, int sp, int color, boolean bold){
        TextView t = new TextView(this);
        t.setText(value); t.setTextSize(sp); t.setTextColor(color); t.setIncludeFontPadding(false);
        t.setTypeface(Typeface.create("sans-serif",bold ? Typeface.BOLD:Typeface.NORMAL));
        t.setGravity(Gravity.CENTER_VERTICAL); t.setLineSpacing(dp(2),1);
        return t;
    }
    TextView nowrap(String value,int sp,int color,boolean bold){
        TextView t=text(value,sp,color,bold);
        t.setMaxLines(1);t.setEllipsize(TextUtils.TruncateAt.END);
        return t;
    }
    TextView label(String t){
        TextView v=nowrap(t,11,MINT,true); v.setLetterSpacing(.15f); return v;
    }
    GradientDrawable shape(int color,int radius,int border){
        GradientDrawable g=new GradientDrawable();g.setColor(color);g.setCornerRadius(dp(radius));
        if(border!=0)g.setStroke(Math.max(1,dp(1)),border);
        return g;
    }
    void tap(View v,int bg,int radius,int border,Runnable fn){
        v.setBackground(new RippleDrawable(ColorStateList.valueOf(0x36ffffff),
            shape(bg,radius,border),shape(Color.WHITE,radius,0)));
        v.setFocusable(true); v.setOnClickListener(clicked -> fn.run());
    }
    LinearLayout action(String title,int glyph,boolean primary,Runnable fn){
        LinearLayout btn=row(); btn.setGravity(Gravity.CENTER);btn.setMinimumHeight(dp(50));
        btn.setPadding(dp(13),dp(10),dp(13),dp(10));
        int tint=primary?INK:BRIGHT;
        if(glyph>0) {
            put(btn,icon(glyph,tint),dp(21),dp(21),0);
            if(!title.isEmpty()) gap(btn,8);
        }
        if(!title.isEmpty()) {
            TextView t = text(title,15,tint,true); t.setGravity(Gravity.CENTER);
            put(btn,t,AUTO,AUTO,0); btn.setContentDescription(title);
        }
        tap(btn,primary?MINT:0xbf223244,15,primary?0:SUBTLE,fn);
        return btn;
    }
    LinearLayout iconButton(String name,int glyph,Runnable fn){
        LinearLayout b=action("",glyph,false,fn); b.setContentDescription(name); return b;
    }
    LinearLayout panel() {
        LinearLayout l=column();l.setBackground(shape(CARD,20,SUBTLE));
        l.setPadding(dp(18),dp(18),dp(18),dp(18));return l;
    }
    ScrollView scroll(View child){
        ScrollView s=new ScrollView(this);
        s.setFillViewport(true); s.setVerticalScrollBarEnabled(false);
        s.setOverScrollMode(View.OVER_SCROLL_IF_CONTENT_SCROLLS); s.addView(child,new ScrollView.LayoutParams(FILL,AUTO));
        return s;
    }
    void toast(String message){Toast.makeText(this,message,Toast.LENGTH_LONG).show();}
    void fadeIn(View v){
        v.setAlpha(0f); v.setTranslationY(dp(8));
        v.animate().alpha(1f).translationY(0).setDuration(210).setInterpolator(new DecelerateInterpolator()).start();
    }
    View icon(int id,int color) { return new Symbol(this,id,color); }

    /** Stroke paths share a 24-unit grid so they remain crisp at all densities. */
    private static final class Symbol extends View {
        final int id,color;
        final Paint p=new Paint(Paint.ANTI_ALIAS_FLAG);
        final Path path=new Path();
        Symbol(Context c,int id,int color){
            super(c);this.id=id;this.color=color;
            setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
            p.setStrokeCap(Paint.Cap.ROUND);p.setStrokeJoin(Paint.Join.ROUND);
        }
        void line(Canvas c, float... xy) {
            path.reset(); path.moveTo(xy[0],xy[1]);
            for(int i=2;i<xy.length;i+=2)path.lineTo(xy[i],xy[i+1]);
            c.drawPath(path,p);
        }
        @Override protected void onDraw(Canvas c){
            c.translate(getPaddingLeft(),getPaddingTop());
            c.scale((getWidth()-getPaddingLeft()-getPaddingRight())/24f,
                (getHeight()-getPaddingTop()-getPaddingBottom())/24f);
            p.setStrokeWidth(1.9f); p.setStyle(Paint.Style.STROKE); p.setColor(color);
            switch(id){
                case PLAY: p.setStyle(Paint.Style.FILL_AND_STROKE);line(c,6,4,19,12,6,20,6,4);break;
                case BOX: line(c,3,7,12,2,21,7,21,17,12,22,3,17,3,7,12,12,21,7);line(c,12,12,12,22);break;
                case USER: c.drawCircle(12,7,4,p);c.drawArc(4,14,20,28,180,180,false,p);break;
                case DOWNLOAD: line(c,12,3,12,15);line(c,6,9,12,15,18,9);line(c,3,15,3,21,21,21,21,15);break;
                case NEXT: line(c,9,5,16,12,9,19);break;
                case COPY: c.drawRoundRect(8,8,21,21,3,3,p);line(c,4,15,3,15,3,3,15,3,15,4);break;
                case CHECK: line(c,4,12,10,18,20,6);break;
                case LAYERS: line(c,3,7,12,2,21,7,12,12,3,7);line(c,3,12,12,17,21,12);line(c,3,17,12,22,21,17);break;
                case CLOSE: line(c,5,5,19,19);line(c,19,5,5,19);break;
                case WORLD: c.drawCircle(12,12,9,p); c.drawOval(8,3,16,21,p);line(c,3,12,21,12);break;
                case STORE: c.drawRoundRect(4,7,20,21,3,3,p);c.drawArc(9,2,15,12,180,180,false,p);break;
                case PLUS: line(c,12,4,12,20);line(c,4,12,20,12);break;
                case FILE: line(c,5,2,14,2,20,8,20,22,5,22,5,2);line(c,14,2,14,8,20,8);line(c,9,14,15,14);break;
                case ARROW: line(c,4,20,19,5);line(c,6,5,19,5,19,18);break;
                case FACE:
                    p.setStyle(Paint.Style.FILL);p.setColor(0xffb77e56);c.drawRect(0,0,24,24,p);
                    p.setColor(0xff573525);c.drawRect(0,0,24,6,p);c.drawRect(0,6,3,12,p);c.drawRect(21,6,24,12,p);
                    p.setColor(0xfff3ece7);c.drawRect(3,12,9,15,p);c.drawRect(15,12,21,15,p);
                    p.setColor(0xff294956);c.drawRect(6,12,9,15,p);c.drawRect(15,12,18,15,p);
                    p.setColor(0xff724733);c.drawRect(9,15,15,18,p);c.drawRect(6,18,9,21,p);c.drawRect(15,18,18,21,p);c.drawRect(6,21,18,24,p);
            }
        }
    }

    /** Bottom sheet on a phone, constrained modal on a tablet. */
    final class Sheet {
        final Dialog dialog=new Dialog(Ui.this);
        final LinearLayout body=column();
        Sheet(String title) {
            dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
            body.setPadding(dp(21),dp(15),dp(21),dp(24));
            LinearLayout header=put(body,row());
            TextView t=put(header,text(title,22,BRIGHT,true),0,AUTO,1);
            t.setMaxLines(3);t.setEllipsize(TextUtils.TruncateAt.END);
            gap(header,12);put(header,iconButton("Закрыть",CLOSE,this::close),dp(48),dp(48),0);
            gap(body,16);
        }
        void show(){
            ScrollView s=scroll(body); s.setFillViewport(false);
            s.setBackground(shape(0xff132131,24,SUBTLE));
            dialog.setContentView(s);
            Window w=dialog.getWindow();
            w.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));w.setDimAmount(.65f);
            w.setGravity(Gravity.BOTTOM);w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
            w.setLayout(Math.min(dp(560),getResources().getDisplayMetrics().widthPixels-dp(20)),AUTO);
            dialog.show(); fadeIn(s);
        }
        void close(){dialog.dismiss();}
    }
}
