package ru.imcraft.imlauncher;

import android.content.*;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.net.Uri;
import android.text.TextUtils;
import android.text.format.Formatter;
import android.view.*;
import android.view.inputmethod.*;
import android.widget.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.regex.*;
import java.io.*;
import static ru.imcraft.imlauncher.Ui.*;

/** Activity-scoped online catalog. Scrolling and tab state survive returning from Minecraft. */
final class HubUi {
    private static final String[] KINDS={"mods","textures","maps","download-mcpe"};
    private static final String[] LABELS={"Моды","Текстуры","Карты","Версии PE"};
    private static final Pattern VERSION=Pattern.compile("(?<![.0-9])\\d{1,2}(?:\\.\\d{1,4}){2,3}(?![.0-9])");
    private static final int RELEASES=3;
    int category;
    private static final class State {
        String query="", draft="";
        final List<McpeHub.Item> entries=new ArrayList<>();
        int first,y,next=1;
        boolean more=true;
        boolean loaded=false;
        void reset(String term){
            query=draft=term;entries.clear();first=y=0;next=1;more=true;loaded=false;
        }
    }
    private final State[] states={new State(),new State(),new State(),new State()};
    private final McpeHub hub=new McpeHub(Download::hubText);
    private final ExecutorService worker=Executors.newFixedThreadPool(3);
    private final HubArt art=new HubArt();
    private Future<?> request;
    private MainActivity a;
    private ListView list;
    private EditText search;
    private LinearLayout footer;
    private BaseAdapter adapter;
    private State state;
    private int generation;
    private boolean closed;
    void select(int type){category=type;}
    // Granting install permission can destroy the process. Save the current search,
    // never parcel a page of results or an expiring binary URL.
    void save(android.os.Bundle out){
        out.putInt("hub.category",category);
        State data=states[category];
        out.putString("hub.query",data.query);
        String draft=search!=null && state==data?search.getText().toString():data.draft;
        out.putString("hub.draft",draft.length()<=100?draft:data.query);
    }
    void restore(android.os.Bundle saved){
        int previous=saved.getInt("hub.category",0);
        if(previous<0 || previous>=states.length)return;
        category=previous;
        State data=states[category];
        data.reset(saved.getString("hub.query",""));
        data.draft=saved.getString("hub.draft",data.query);
    }
    void detach(){
        generation++;
        if(request!=null){request.cancel(true);request=null;}
        if(list!=null&&state!=null){
            state.draft=search.getText().toString();
            if(list.getChildCount()>0) {
                state.first=list.getFirstVisiblePosition();
                state.y=list.getChildAt(0).getTop();
            }
        }
        list=null;search=null;footer=null;adapter=null;state=null;
    }
    void close(){closed=true;detach();art.close();worker.shutdownNow();}
    private int px(int dp){return a.dp(dp);}
    private void gap(LinearLayout view,int n){a.gap(view,n);}
    private void action(LinearLayout host,String title,int glyph,boolean primary,Runnable click){
        gap(host,10);a.put(host,a.action(title,glyph,primary,click));
    }
    private boolean active(){return !closed&&!a.isFinishing()&&!a.isDestroyed();}
    private boolean open(Ui.Sheet s){return active()&&s.dialog.isShowing();}
    private void link(String url){
        if(!url.startsWith("https://mcpehub.org/"))return;
        try{a.startActivity(new Intent(Intent.ACTION_VIEW,Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE));}
        catch(RuntimeException e){a.toast("Не удалось открыть браузер.");}
    }
    private static int rank(McpeHub.Item item, String query){
        String tag=version(item.title);
        if(tag.equals(query))return 0;
        if(!tag.startsWith(query+"."))return 3;
        return item.title.toLowerCase(Locale.ROOT).contains("тест")?2:1;
    }
    private static String version(String title){
        Matcher match=VERSION.matcher(title);return match.find()?match.group():"";
    }
    View page(MainActivity activity) {
        a=activity;
        state=states[category];
        boolean wide=a.getResources().getConfiguration().screenWidthDp>=600;
        LinearLayout root=a.column();
        root.setPadding(px(18),px(6),px(18),0);
        LinearLayout header=a.put(root,a.row());
        if (!wide) {
            a.put(header,a.nowrap("Каталог",28,BRIGHT,true),0,px(45),1);
            if(category==RELEASES) {
                a.put(header,a.action("Мои APK",FILE,false,()->PeVersions.open(a)),AUTO,AUTO,0);
            } else {
                TextView source=a.put(header,a.nowrap("MCPEHUB  ↗",12,MINT,true),AUTO,px(43),0);
                source.setLetterSpacing(.08f);
                a.tap(source,0,10,0,()->link("https://mcpehub.org/"+KINDS[category]+"/"));
            }
            gap(root,9);
        }
        LinearLayout controls=wide?header:root;
        LinearLayout input=a.put(controls,a.row(),wide?0:FILL,px(46),wide?1:0);
        input.setBackground(a.shape(0xde112131,15,SUBTLE));
        input.setPadding(px(13),0,px(2),0);
        search=a.put(input,new EditText(a),0,FILL,1);
        search.setSingleLine(true);search.setTextSize(15);search.setBackground(null);
        search.setTextColor(BRIGHT);search.setHintTextColor(MUTED);
        search.setHint(category==RELEASES?"Номер версии, например 1.21.80":"Поиск на MCPEHub");
        search.setText(state.draft);
        search.setImeOptions(EditorInfo.IME_ACTION_SEARCH|EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        search.setOnEditorActionListener((t,id,e)->{
            if(id==EditorInfo.IME_ACTION_SEARCH || id==EditorInfo.IME_ACTION_DONE ||
                (e!=null&&e.getKeyCode()==KeyEvent.KEYCODE_ENTER&&e.getAction()==KeyEvent.ACTION_DOWN)){submit();return true;}
            return false;
        });
        TextView submit=a.put(input,a.nowrap("Найти",14,MINT,true),px(64),FILL,0);
        submit.setGravity(Gravity.CENTER);a.tap(submit,0,14,0,this::submit);
        gap(controls,wide?12:9);
        HorizontalScrollView bar=a.put(controls,new HorizontalScrollView(a),wide?AUTO:FILL,px(42),0);
        bar.setHorizontalScrollBarEnabled(false);
        LinearLayout filters=a.row();bar.addView(filters);
        for(int i=0;i<KINDS.length;i++){
            int index=i;
            boolean selected=i==category;
            if(i!=0)gap(filters,5);
            TextView chip=a.put(filters,a.nowrap(LABELS[i],13,selected?INK:BRIGHT,true),AUTO,px(41),0);
            chip.setGravity(Gravity.CENTER);chip.setPadding(px(11),0,px(11),0);chip.setSelected(selected);
            a.tap(chip,selected?MINT:0xbb1c3041,14,selected?0:SUBTLE,()->{
                if(category!=index){category=index;a.refresh();}else submit();
            });
            if(selected)bar.post(()->bar.scrollTo(Math.max(0,chip.getLeft()-px(50)),0));
        }
        if(wide&&category==RELEASES){
            gap(controls,8);a.put(controls,a.iconButton("Мои APK",FILE,()->PeVersions.open(a)),px(45),px(46),0);
        }
        gap(root,10);
        list=a.put(root,new ListView(a),FILL,0,1);
        list.setDivider(null);list.setVerticalScrollBarEnabled(false);
        footer=a.column();list.addFooterView(footer,null,false);
        State data=state;
        adapter=new BaseAdapter(){
            public int getCount(){return data.entries.size();}
            public Object getItem(int i){return data.entries.get(i);}
            public long getItemId(int i){return i;}
            public View getView(int i,View old,ViewGroup parent){
                Row row=old instanceof Row?(Row)old:new Row();
                row.bind(data.entries.get(i),i);return row;
            }
        };
        list.setAdapter(adapter);
        list.setOnItemClickListener((parent,row,pos,id)->{
            if(pos>=data.entries.size())return;
            McpeHub.Item entry=data.entries.get(pos);
            if(entry.kind.equals(KINDS[RELEASES]))release(entry);else detail(entry);
        });
        if(!data.loaded)load();else {
            finish("");
            list.setSelectionFromTop(data.first,data.y);
        }
        return root;
    }

    private void submit(){
        String term=search.getText().toString().trim();
        if(term.length()>0&&term.length()<3){search.setError("Нужно хотя бы три символа.");return;}
        if(term.length()>100){search.setError("Сократи запрос до 100 символов.");return;}
        a.getSystemService(InputMethodManager.class).hideSoftInputFromWindow(search.getWindowToken(),0);
        search.clearFocus();
        if(request!=null)request.cancel(true);
        state.reset(term);adapter.notifyDataSetChanged();list.setSelection(0);load();
    }
    private void load(){
        final int id=++generation;
        final State data=state;
        final String kind=KINDS[category],query=data.query;
        final int page=data.next;
        footer.removeAllViews();
        LinearLayout busy=a.put(footer,a.row(),FILL,px(75),0);busy.setGravity(Gravity.CENTER);
        a.put(busy,new ProgressBar(a),px(28),px(28),0);gap(busy,12);
        a.put(busy,a.nowrap("Загружаем MCPEHub…",14,MUTED,false),AUTO,AUTO,0);
        request=worker.submit(()->{
            try {
                McpeHub.Page result=hub.list(kind,query,page);
                a.runOnUiThread(()->{
                    if(id!=generation||!active())return;
                    Set<String> seen=new HashSet<>();
                    for(McpeHub.Item old:data.entries)seen.add(old.url);
                    for(McpeHub.Item item:result.items){
                        if(item.kind.equals(KINDS[RELEASES])&&(version(item.title).isEmpty()
                            ||item.description.toLowerCase(Locale.ROOT).matches(".*на android (?:эта )?версия не (?:вышла|выходила).*")))continue;
                        if(seen.add(item.url))data.entries.add(item);
                    }
                    if(kind.equals(KINDS[RELEASES])&&!query.isEmpty()){
                        data.entries.sort(Comparator.comparingInt(entry -> rank(entry,query)));
                    }
                    data.more=result.more;
                    data.next=page+1;data.loaded=true;
                    adapter.notifyDataSetChanged();finish("");
                });
            }catch(IOException|RuntimeException e){
                a.runOnUiThread(()->{if(id==generation&&active())finish(reason(e));});
            }
        });
    }
    private static String reason(Exception e){
        if(e instanceof java.net.UnknownHostException)return "Нет связи с MCPEHub. Проверь интернет.";
        if(e instanceof java.net.SocketTimeoutException)return "Сайт долго не отвечает. Повтори загрузку.";
        if(e instanceof javax.net.ssl.SSLException)return "Не удалось проверить защищённое соединение с сайтом.";
        String msg=e.getMessage();
        return msg!=null&&msg.matches("^[А-ЯЁ].{1,165}$")?msg:"Не удалось получить данные MCPEHub.";
    }
    private void finish(String error){
        footer.removeAllViews();request=null;
        if(!error.isEmpty()){
            a.put(footer,a.text(error,15,ERROR,false));
            action(footer,"Повторить",DOWNLOAD,true,this::load);
            action(footer,"Открыть MCPEHub",ARROW,false,()->link("https://mcpehub.org/"+KINDS[category]+"/"));
        }else{
            if(state.entries.isEmpty()){
                a.put(footer,a.text(state.query.isEmpty()?"В разделе пока нет доступных материалов.":"По этому запросу ничего не нашлось.",15,MUTED,false));
                if(!state.query.isEmpty())action(footer,"Сбросить поиск",CLOSE,false,()->{search.setText("");submit();});
            }
            if(state.more)action(footer,"Показать ещё",PLUS,false,this::load);
            if(!state.more&&!state.entries.isEmpty())a.put(footer,a.text("Все результаты загружены",13,MUTED,false));
        }
        if(category==RELEASES)action(footer,"Мои версии и источники",FILE,false,()->PeVersions.open(a));
        gap(footer,18);
    }

    private final class Row extends LinearLayout {
        final ImageView cover;
        final TextView name,note,tag;
        Row(){
            super(a);
            setOrientation(VERTICAL);
            LinearLayout body=a.put(this,a.row());
            body.setPadding(px(9),px(10),px(10),px(10));
            body.setBackground(a.shape(CARD,17,SUBTLE));
            int w=a.getResources().getConfiguration().screenWidthDp;
            cover=a.put(body,new ImageView(a),px(w>=600?146:w>=380?110:91),px(94),0);
            cover.setScaleType(ImageView.ScaleType.CENTER_CROP);
            cover.setBackground(a.shape(0xff162534,12,0));cover.setClipToOutline(true);
            gap(body,12);
            LinearLayout info=a.put(body,a.column(),0,AUTO,1);
            tag=a.put(info,a.nowrap("",11,MINT,true));
            gap(info,4);
            name=a.put(info,a.text("",16,BRIGHT,true));name.setMaxLines(2);name.setEllipsize(TextUtils.TruncateAt.END);
            gap(info,4);
            note=a.put(info,a.text("",12,MUTED,false));note.setMaxLines(2);note.setEllipsize(TextUtils.TruncateAt.END);
            gap(this,9);
        }
        void bind(McpeHub.Item item,int index){
            if (category==RELEASES) {
                cover.setTag("");
                cover.setImageResource(Panorama.THUMBS[index % Panorama.THUMBS.length]);
            } else art.bind(cover,item.image,Panorama.THUMBS[category]);
            String ver=version(item.title);
            boolean release=category==RELEASES;
            tag.setText(release?(item.title.toLowerCase(Locale.ROOT).contains("тест")?"БЕТА":"РЕЛИЗ"):
                item.version.isEmpty()?new String[]{"АДДОН","ТЕКСТУРЫ","МИР"}[category]:"PE "+item.version);
            name.setText(release?"Minecraft "+ver:item.title);
            note.setText(item.description);
            note.setVisibility(item.description.isEmpty()?GONE:VISIBLE);
        }
    }

    private Ui.Sheet header(McpeHub.Item item, String title) {
        Ui.Sheet s=a.new Sheet(title);
        if(!item.image.isEmpty() && category!=RELEASES){
            ImageView image=a.put(s.body,new ImageView(a),FILL,px(a.getResources().getConfiguration().screenHeightDp<480?105:145),0);
            image.setBackground(a.shape(CARD,16,0));image.setClipToOutline(true);
            image.setScaleType(ImageView.ScaleType.CENTER_CROP);
            art.bind(image,item.image,Panorama.THUMBS[category]);gap(s.body,12);
        }
        a.put(s.body,a.label("MCPEHUB"));gap(s.body,6);
        return s;
    }
    private void release(McpeHub.Item item){
        String desired=version(item.title);
        Ui.Sheet s=header(item,"Minecraft "+desired);
        if(!item.description.isEmpty()){a.put(s.body,a.text(item.description,14,MUTED,false));gap(s.body,12);}
        boolean installed=a.game!=null && VersionIndex.GAME.equals(a.game.packageName)
            && VersionIndex.sameHubBuild(desired,a.game.versionName);
        if(installed)action(s.body,"Играть",PLAY,true,()->{s.close();a.runGame();});
        VersionIndex saved=PeVersions.savedRelease(a,item,desired);
        if(!installed && saved!=null){
            action(s.body,"Установить сохранённый APK",CHECK,true,()->{
                s.close();PeVersions.installSaved(a,saved);
            });
        }
        if(installed || saved!=null)gap(s.body,12);
        LinearLayout info=a.put(s.body,a.row());
        info.setPadding(px(12),px(11),px(12),px(11));
        info.setBackground(a.shape(0xff0f1c29,15,SUBTLE));
        a.put(info,a.icon(FILE,MINT),px(22),px(22),0);
        gap(info,10);
        TextView variant=a.put(info,a.text("Полный APK\nДля Android",14,BRIGHT,true),0,AUTO,1);
        TextView size=a.put(info,a.text("",13,MINT,true),AUTO,AUTO,0);
        gap(s.body,9);
        a.put(s.body,a.text("Сторонняя сборка. Издатель не подтверждён. Установка только с твоего согласия в Android.",13,MUTED,false));
        McpeHub.DownloadFile[] selected={null};
        LinearLayout downloadSlot=a.put(s.body,a.column());
        action(downloadSlot,saved==null?"Скачать":"Скачать заново",DOWNLOAD,!installed && saved==null,()->{
            s.close();PeVersions.fromHub(a,hub,item,desired,selected[0]);
        });
        LinearLayout links=a.put(s.body,a.row());
        links.setPadding(0,px(10),0,0);
        a.put(links,a.action("На сайте",ARROW,false,()->link(item.url)),0,AUTO,1);
        gap(links,8);
        a.put(links,a.action("Google Play",STORE,false,()->{
            try{Bedrock.store(a);}catch(RuntimeException e){a.toast("Не удалось открыть магазин.");}
        }),0,AUTO,1);
        s.show();
        // Warm only the public release page. No timer or binary transfer until the user taps Download.
        Future<?> preview=worker.submit(()->{
            try{
                McpeHub.DownloadFile choice=hub.release(item,desired,android.os.Build.SUPPORTED_ABIS);
                a.runOnUiThread(()->{
                    if(!open(s))return;
                    selected[0]=choice;
                    variant.setText(choice.apkLabel());
                    size.setText("  "+choice.displaySize());
                });
            }catch(IOException|RuntimeException e){
                a.runOnUiThread(()->{
                    if(!open(s))return;
                    variant.setText(reason(e));
                    downloadSlot.removeAllViews();
                    action(downloadSlot,"Проверить ещё раз",DOWNLOAD,false,()->{s.close();release(item);});
                });
            }
        });
        s.dialog.setOnDismissListener(d->preview.cancel(true));
    }

    private void detail(McpeHub.Item item){
        Ui.Sheet sheet=header(item,item.title);
        LinearLayout body=sheet.body;
        TextView summary=a.put(body,a.text(item.description,14,MUTED,false));
        gap(body,10);
        LinearLayout choices=a.put(body,a.column());
        TextView status=a.put(choices,a.text("Ищем файлы для установки…",14,MINT,true));
        action(body,"Подробнее на MCPEHub",ARROW,false,()->link(item.url));
        sheet.show();
        Future<?> load=worker.submit(()->{
            try{
                McpeHub.Detail info=hub.detail(item);
                a.runOnUiThread(()->{
                    if(!open(sheet))return;
                    choices.removeAllViews();
                    if(!info.description.isEmpty())summary.setText(info.description);
                    if(!info.version.isEmpty()){
                        a.put(choices,a.text("Minecraft "+info.version,14,MINT,true));gap(choices,9);
                    }
                    if(info.files.isEmpty()){
                        a.put(choices,a.text("У автора нет прямой ссылки на поддерживаемый пакет. Открой страницу и добавь файл через «Моё» → «Импорт».",14,MUTED,false));
                        return;
                    }
                    a.put(choices,a.text("Сохранить в «Моё»",17,BRIGHT,true));
                    for(McpeHub.DownloadFile file:info.files){
                        String title=file.title.isEmpty()?file.name:file.title;
                        if(title.isEmpty())title="Скачать";
                        String meta=(file.version.isEmpty()||file.version.equals(info.version)?"":file.version+"  ")+file.size;
                        if(file.name.endsWith(".zip"))meta="ZIP · Вложенные пакеты  "+meta;
                        gap(choices,10);
                        LinearLayout btn=a.put(choices,a.row());
                        btn.setPadding(px(13),px(13),px(14),px(13));
                        LinearLayout words=a.put(btn,a.column(),0,AUTO,1);
                        a.put(words,a.text(title,15,BRIGHT,true));
                        if(!meta.trim().isEmpty()){gap(words,4);a.put(words,a.text(meta,13,MUTED,false));}
                        gap(btn,8);a.put(btn,a.icon(DOWNLOAD,MINT),px(23),px(23),0);
                        a.tap(btn,0xff1a3341,15,0x8858f5ba,()->{sheet.close();obtain(item,file);});
                    }
                });
            }catch(IOException|RuntimeException e){
                a.runOnUiThread(()->{if(open(sheet)){
                    status.setText(reason(e));status.setTextColor(ERROR);
                    action(choices,"Повторить",DOWNLOAD,true,()->{sheet.close();detail(item);});
                }});
            }
        });
        sheet.dialog.setOnDismissListener(d->load.cancel(true));
    }

    private void obtain(McpeHub.Item item,McpeHub.DownloadFile file){
        Ui.Sheet sheet=a.new Sheet("Загрузка");
        LinearLayout b=sheet.body;
        a.put(b,a.text(item.title,17,BRIGHT,true));gap(b,10);
        TextView status=a.put(b,a.text("Подготовка файла…",14,MINT,true));
        ProgressBar bar=a.put(b,new ProgressBar(a,null,android.R.attr.progressBarStyleHorizontal),FILL,px(22),0);
        bar.setIndeterminateTintList(ColorStateList.valueOf(MINT));
        bar.setProgressTintList(ColorStateList.valueOf(MINT));bar.setMax(1000);bar.setIndeterminate(true);
        LinearLayout controls=a.put(b,a.column());
        action(controls,"Отменить",CLOSE,false,sheet::close);
        sheet.show();
        Future<?> task=worker.submit(()->{
            try {
                McpeHub.DownloadFile source=hub.resolve(file,sec->a.runOnUiThread(()->{
                    if(open(sheet))status.setText("MCPEHub готовит ссылку · "+sec+" с");
                }));
                if(Thread.currentThread().isInterrupted())return;
                List<String> skipped=new ArrayList<>();
                List<ContentStore.Item> saved=a.store.fetch(source.name,source.url,file.url,skipped,(done,total)->a.runOnUiThread(()->{
                    if(!open(sheet))return;
                    bar.setIndeterminate(total<=0);
                    if(total>0)bar.setProgress((int)(1000L*done/total));
                    status.setText((total>0&&done==total)?"Проверяем архив…":Formatter.formatFileSize(a,done)+
                        (total>0?" из "+Formatter.formatFileSize(a,total):""));
                }));
                a.runOnUiThread(()->{
                    if(!active())return;
                    if(open(sheet)){
                        sheet.close();
                        if(saved.size()==1&&skipped.isEmpty())a.addedFromCatalog(saved.get(0));
                        else {
                            a.syncLibrary();
                            Ui.Sheet group=a.new Sheet("Сохранено в «Моё»");
                            a.put(group.body,a.text("Открой дополнения в Minecraft по очереди, затем импортируй мир.",14,MUTED,false));
                            if(!skipped.isEmpty()){
                                gap(group.body,10);
                                a.put(group.body,a.text("Не прошли проверку и пропущены\\n"+String.join("\\n",skipped)+
                                    "\\nБез этих файлов мир может работать иначе.",14,ERROR,false));
                            }
                            saved.sort(Comparator.comparingInt(entry->entry.extension.equals("mcworld")?1:0));
                            for(ContentStore.Item entry:saved){
                                action(group.body,entry.originalName,FILE,false,()->a.showItem(entry));
                            }
                            group.show();
                        }
                    } else a.syncLibrary();
                });
            }catch(IOException|RuntimeException e){
                a.runOnUiThread(()->{
                    if(!open(sheet))return;
                    bar.setVisibility(View.GONE);
                    status.setText(reason(e));status.setTextColor(ERROR);controls.removeAllViews();
                    action(controls,"Повторить",DOWNLOAD,true,()->{sheet.close();obtain(item,file);});
                    action(controls,"Открыть на сайте",ARROW,false,()->link(item.url));
                });
            }
        });
        sheet.dialog.setOnDismissListener(d->task.cancel(true));
    }
}
