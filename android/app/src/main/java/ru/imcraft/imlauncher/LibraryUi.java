package ru.imcraft.imlauncher;

import android.content.ClipData;
import android.content.Intent;
import android.net.Uri;
import android.text.format.Formatter;
import android.view.*;
import android.widget.*;
import java.io.IOException;
import java.text.DateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** SAF file selection and the private library. No general file-access permissions. */
abstract class LibraryUi extends Ui {
    static final int PICK_CONTENT=21;
    static final String[] FILTERS={"Все","Миры","Аддоны","Наборы","Шаблоны"};
    int tab,filter;
    Bedrock.Game game;
    ContentStore store;
    private List<ContentStore.Item> items=new ArrayList<>();
    private final ExecutorService files=Executors.newSingleThreadExecutor();
    private boolean busy;
    private String progress="";
    abstract void runGame();
    abstract void chooseClient();
    abstract void refresh();

    void startLibrary(){
        store=new ContentStore(this);
        files.execute(()->reload(null,null));
    }
    void syncLibrary() { files.execute(() -> reload(null,null)); }
    void addedFromCatalog(ContentStore.Item item) {
        filter = 0;
        files.execute(() -> reload(null,null));
        showItem(item);
    }
    void stopLibrary(){files.shutdownNow();}
    private void reload(String note,ContentStore.Item focus){
        try{
            List<ContentStore.Item> found=store.list();
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing())return;
                items=found;
                if(note!=null){
                    busy=false;progress="";
                    if(focus!=null)filter=0;
                    if(!note.isEmpty())toast(note);
                }
                if(tab==1){refresh();if(focus!=null)showItem(focus);}
            });
        }catch(IOException|RuntimeException e){
            runOnUiThread(()->{
                if(isDestroyed()||isFinishing())return;
                busy=false;progress="";toast("Не удалось прочитать библиотеку.");
                if(tab==1)refresh();
            });
        }
    }
    private void selectFiles(){
        if(busy)return;
        Intent picker=new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*")
            .addCategory(Intent.CATEGORY_OPENABLE).putExtra(Intent.EXTRA_ALLOW_MULTIPLE,true)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        try{startActivityForResult(picker,PICK_CONTENT);}
        catch(RuntimeException e){toast("Системный выбор файлов недоступен.");}
    }
    void acceptFiles(Intent result){
        if(busy)return;
        LinkedHashSet<Uri> uris=new LinkedHashSet<>();
        if(result.getData()!=null)uris.add(result.getData());
        ClipData selection=result.getClipData();
        if(selection!=null)for(int i=0;i<selection.getItemCount();i++){
            Uri uri=selection.getItemAt(i).getUri();if(uri!=null)uris.add(uri);
        }
        if(uris.isEmpty()){toast("Файлы не выбраны");return;}
        busy=true;tab=1;filter=0;progress="Проверяем файлы…";refresh();
        files.execute(()->{
            int ok=0,index=0;String error="";
            ContentStore.Item last=null;
            for(Uri uri:uris){
                if(Thread.currentThread().isInterrupted())return;
                String subtitle="Добавляем "+(++index)+" из "+uris.size();
                if(uris.size()>1)runOnUiThread(()->{
                    if(!isDestroyed()){progress=subtitle;if(tab==1)refresh();}
                });
                try{last=store.add(uri);ok++;}
                catch(IOException|RuntimeException e){
                    if(error.isEmpty()){
                        String msg=e.getMessage();
                        error=msg!=null&&msg.matches("^[А-ЯЁ].{1,160}$")?msg:"Не удалось добавить файл. Проверь формат и свободное место.";
                    }
                }
            }
            String text=uris.size()==1?error:"Добавлено файлов: "+ok+" из "+uris.size()+(error.isEmpty()?"":"\n"+error);
            reload(text,uris.size()==1?last:null);
        });
    }
    private int group(ContentStore.Item item) {
        switch(item.type){
            case "world":return 1;
            case "addon":case "behavior":return 2;
            case "template":return 4;
            default:return 3;
        }
    }
    private String type(ContentStore.Item item){
        switch(item.type){
            case "world":return "Мир";
            case "addon":return "Аддон";
            case "template":return "Шаблон мира";
            case "skin":return "Набор скинов";
            case "resource":return "Набор ресурсов";
            case "behavior":return "Набор параметров";
            default:return "Набор";
        }
    }
    void showItem(ContentStore.Item item){
        Sheet s=new Sheet(item.name);
        LinearLayout b=s.body;
        put(b,label(type(item).toUpperCase(java.util.Locale.ROOT)));
        gap(b,7);
        put(b,text(item.originalName,16,BRIGHT,true));gap(b,7);
        String version=item.version.isEmpty()?"":"Версия "+item.version+"   ·   ";
        put(b,text(version+Formatter.formatFileSize(this,item.size)+"   ·   "+
            DateFormat.getDateInstance(DateFormat.MEDIUM).format(new Date(item.addedAt)),14,MUTED,false));
        gap(b,17);
        put(b,text(game==null?"Копия сохранена. Выбери установленную версию или скачай Minecraft, чтобы открыть файл.":
            "Копия хранится в ImLauncher. После открытия дождись сообщения об импорте в игре.",14,MUTED,false));
        if(game!=null){
            gap(b,10);
            put(b,text(game.name+" · "+game.packageName,13,MINT,true));
        }
        gap(b,15);
        put(b,action(game==null?"Открыть Google Play":"Открыть в Minecraft",game==null?STORE:ARROW,true,()->{
            if(game==null){s.close();runGame();return;}
            try{store.open(this,item,game);s.close();}
            catch(RuntimeException e){toast("Клиент не смог открыть файл. Выбери другую версию Minecraft.");}
        }));
        gap(b,10);
        put(b,action(game==null?"Выбрать версию":"Сменить версию "+game.versionName,LAYERS,false,()->{
            s.close();chooseClient();
        }));
        gap(b,8);
        TextView del=put(b,nowrap("Удалить копию",15,ERROR,true),FILL,dp(48),0);
        del.setGravity(Gravity.CENTER);tap(del,0,14,0,()->{s.close();confirmRemoval(item);});
        s.show();
    }
    private void confirmRemoval(ContentStore.Item item){
        Sheet s=new Sheet("Удалить копию?");
        put(s.body,text("«"+item.name+"» исчезнет из библиотеки ImLauncher. Исходный файл и уже установленный в Minecraft контент сохранятся.",15,MUTED,false));
        gap(s.body,18);
        LinearLayout actions=put(s.body,row());
        put(actions,action("Отмена",0,false,s::close),0,AUTO,1);
        gap(actions,10);
        LinearLayout del=put(actions,action("Удалить",0,false,()->{}),0,AUTO,1);
        tap(del,0xffa43e48,15,0,()->{
            if(busy)return;
            s.close();busy=true;progress="Удаляем копию…";refresh();
            files.execute(()->{
                try{store.remove(item);reload("Копия удалена",null);}
                catch(IOException|RuntimeException e){reload("Не удалось удалить копию.",null);}
            });
        });
        s.show();
    }
    private final class LibraryRow extends LinearLayout {
        final TextView name,summary;
        final FrameLayout symbol;
        int previousGlyph=-1;
        LibraryRow(){
            super(LibraryUi.this);
            setOrientation(VERTICAL);
            LinearLayout entry=put(this,row());
            entry.setPadding(dp(14),dp(17),dp(12),dp(17));entry.setBackground(shape(CARD,17,SUBTLE));
            symbol=put(entry,new FrameLayout(LibraryUi.this),dp(28),dp(28),0);gap(entry,13);
            LinearLayout info=put(entry,column(),0,AUTO,1);
            name=put(info,nowrap("",16,BRIGHT,true));gap(info,5);
            summary=put(info,nowrap("",13,MUTED,false));
            put(entry,icon(NEXT,MUTED),dp(19),dp(19),0);gap(this,9);
        }
        void bind(ContentStore.Item item){
            int glyph=group(item)==1?WORLD:group(item)==2?BOX:group(item)==3?LAYERS:FILE;
            if(glyph!=previousGlyph){
                previousGlyph=glyph;symbol.removeAllViews();
                symbol.addView(icon(glyph,MINT),new FrameLayout.LayoutParams(FILL,FILL));
            }
            name.setText(item.name);
            summary.setText(type(item)+"  ·  "+Formatter.formatFileSize(LibraryUi.this,item.size));
        }
    }

    /** A small deck of original environment covers, not entries in the user's library. */
    private View welcomeDeck(){
        FrameLayout deck=new FrameLayout(this);
        deck.setClipChildren(false);
        for(int i=0;i<2;++i){
            ImageView scene=new ImageView(this);
            scene.setImageResource(Panorama.THUMBS[i==0?1:3]);
            scene.setScaleType(ImageView.ScaleType.CENTER_CROP);
            scene.setBackground(shape(0xff243443,13,0));scene.setClipToOutline(true);
            scene.setForeground(shape(0x40142131,13,0x65ffffff));
            scene.setRotation(i==0?-12f:12f);
            scene.setTranslationX(dp(i==0?-55:55));scene.setTranslationY(dp(6));
            deck.addView(scene,new FrameLayout.LayoutParams(dp(82),dp(90),Gravity.CENTER));
        }
        View box=icon(BOX,MINT);box.setPadding(dp(18),dp(25),dp(18),dp(25));
        box.setElevation(dp(6));box.setBackground(shape(0xff193b3c,16,0xa058f5ba));
        deck.addView(box,new FrameLayout.LayoutParams(dp(88),dp(102),Gravity.CENTER));
        deck.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
        return deck;
    }

    View libraryPage(){
        LinearLayout page=column();page.setPadding(dp(20),dp(10),dp(20),0);
        LinearLayout header=put(page,row());
        put(header,nowrap("Контент",30,BRIGHT,true),0,AUTO,1);
        if(busy)put(header,new ProgressBar(this),dp(40),dp(40),0);
        else put(header,action("Импорт",PLUS,true,this::selectFiles),AUTO,AUTO,0);
        gap(page,12);
        if(busy){put(page,text(progress,14,MINT,true));gap(page,12);}
        // Only offer filters that can return a result. When the last file of a
        // type is removed, fall back to the full library.
        boolean[] available = new boolean[FILTERS.length];
        int groups = 0;
        for (ContentStore.Item item : items) {
            int kind = group(item);
            if (!available[kind]) groups++;
            available[kind] = true;
        }
        if (groups < 2 || filter < 0 || filter >= available.length || !available[filter]) filter = 0;
        if(groups > 1){
            HorizontalScrollView bar=put(page,new HorizontalScrollView(this));
            bar.setHorizontalScrollBarEnabled(false);
            LinearLayout strip=row();bar.addView(strip);
            for(int i=0;i<FILTERS.length;i++){
                if(i > 0 && !available[i]) continue;
                final int k=i;
                if(i>0)gap(strip,7);
                TextView chip=put(strip,nowrap(FILTERS[i],14,k==filter?MINT:MUTED,true),AUTO,dp(44),0);
                chip.setPadding(dp(13),0,dp(13),0);chip.setSelected(k==filter);
                tap(chip,k==filter?0x2258f5ba:0x14ffffff,14,k==filter?0x9058f5ba:0,()->{filter=k;refresh();});
                if(k==filter)bar.post(()->bar.scrollTo(Math.max(0,chip.getLeft()-dp(48)),0));
            }
            gap(page,12);
        }
        List<ContentStore.Item> visible=new ArrayList<>();
        for(ContentStore.Item item:items)if(filter==0||group(item)==filter)visible.add(item);
        if(visible.isEmpty()){
            LinearLayout empty=column();empty.setGravity(Gravity.CENTER);empty.setPadding(0,dp(12),0,dp(20));
            boolean compact=getResources().getConfiguration().screenHeightDp<530;
            if(items.isEmpty()&&!compact)put(empty,welcomeDeck(),dp(220),dp(125),0);
            else if(!compact)put(empty,icon(BOX,MINT),dp(58),dp(58),0);
            if(!compact)gap(empty,16);
            TextView headline=put(empty,text(items.isEmpty()?"Твоя библиотека":"Здесь пока пусто",23,BRIGHT,true));
            headline.setGravity(Gravity.CENTER);gap(empty,10);
            TextView hint=put(empty,text(items.isEmpty()?"Скачай мир или аддон из каталога либо нажми «Импорт» и выбери файл на устройстве.":"В этом разделе ещё нет файлов. Добавь их с устройства или выбери другой фильтр.",15,MUTED,false));
            hint.setGravity(Gravity.CENTER);gap(empty,19);
            TextView formats=put(empty,text(".mcworld   ·   .mcaddon\n.mcpack   ·   .mctemplate",14,MINT,true));
            formats.setLineSpacing(dp(4),1);formats.setGravity(Gravity.CENTER);
            if (items.isEmpty()) {
                gap(empty,16);
                put(empty,action("В каталог",STORE,true,()->{tab=3;refresh();}));
            }
            put(page,scroll(empty),FILL,0,1);
        } else {
            ListView list=put(page,new ListView(this),FILL,0,1);
            list.setDivider(null);list.setVerticalScrollBarEnabled(false);list.setEnabled(!busy);
            list.setAdapter(new BaseAdapter(){
                public int getCount(){return visible.size();}
                public long getItemId(int i){return i;}
                public Object getItem(int i){return visible.get(i);}
                public View getView(int i,View old,ViewGroup parent){
                    LibraryRow row=old instanceof LibraryRow?(LibraryRow)old:new LibraryRow();
                    row.bind(visible.get(i));return row;
                }
            });
            list.setOnItemClickListener((parent,entry,index,id)->{if(!busy)showItem(visible.get(index));});
        }
        return page;
    }
}
