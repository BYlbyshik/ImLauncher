package ru.imcraft.imlauncher;

import android.content.*;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.text.InputFilter;
import android.text.InputType;
import android.view.*;
import android.widget.*;
import java.util.ArrayList;
import java.util.List;

public final class MainActivity extends LibraryUi {
    private static final String[] TABS={"Играть","Моё","Профиль","Каталог"};
    private static final int[] TAB_ICONS={PLAY,BOX,USER,STORE};
    private final HubUi catalogue = new HubUi();
    private final List<Bedrock.Game> games=new ArrayList<>();
    private final java.util.Set<String> automatic = new java.util.HashSet<>();
    private static final String MANUAL_CLIENTS = "manual_clients";
    private SharedPreferences prefs;
    private LauncherUpdates updates;

    private List<String> manualClients() {
        List<String> result = new ArrayList<>();
        for (String id : prefs.getString(MANUAL_CLIENTS, "").split("\n")) {
            if (!id.isEmpty() && !result.contains(id)) result.add(id);
            if (result.size() == 8) break;
        }
        return result;
    }

    private void saveChoice(Bedrock.Game client) {
        if (automatic.contains(client.packageName)) { selectClient(client); return; }
        List<String> ids = manualClients();
        ids.remove(client.packageName);
        ids.add(0, client.packageName);
        if (ids.size() > 8) ids.remove(ids.size() - 1);
        prefs.edit().putString(MANUAL_CLIENTS, String.join("\n", ids)).apply();
        selectClient(client);
    }

    private void forgetClient(Bedrock.Game client) {
        List<String> ids = manualClients();
        ids.remove(client.packageName);
        SharedPreferences.Editor edit = prefs.edit().putString(MANUAL_CLIENTS, String.join("\n", ids));
        if (game != null && game.packageName.equals(client.packageName)) {
            edit.remove("client");
            game = null;
        }
        edit.apply();
        games.removeIf(g -> client.packageName.equals(g.packageName));
        firstScan = true;
        refreshClients();
        refresh();
        toast("Клиент убран из списка. Игра и миры остались на устройстве.");
    }

    private Panorama art;
    private LinearLayout shell;
    private FrameLayout stage;
    private LinearLayout nav;
    private TextView profileName;
    private int scene;
    private boolean xbox;
    private final java.util.concurrent.ExecutorService clients =
        java.util.concurrent.Executors.newSingleThreadExecutor();
    private int scanId;
    private boolean firstScan = true;
    private final FrameLayout[] swatches=new FrameLayout[4];
    private TextView sceneName;
    private boolean wide;
    private String nick;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        prefs=getSharedPreferences("launcher",MODE_PRIVATE);
        scene=Math.max(0,Math.min(3,prefs.getInt("scene",0)));
        nick=prefs.getString("nickname","");
        xbox=prefs.getBoolean("xbox",false);
        if(state!=null){tab=state.getInt("tab");filter=state.getInt("filter");catalogue.restore(state);}
        getWindow().getDecorView().setSystemUiVisibility(
            View.SYSTEM_UI_FLAG_LAYOUT_STABLE|View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN);
        FrameLayout root=new FrameLayout(this);
        art=new Panorama(this,scene);
        root.addView(art,new FrameLayout.LayoutParams(FILL,FILL));
        shell=column();root.addView(shell,new FrameLayout.LayoutParams(FILL,FILL));
        root.setOnApplyWindowInsetsListener((v,i)->{
            shell.setPadding(i.getSystemWindowInsetLeft(),i.getSystemWindowInsetTop(),
                i.getSystemWindowInsetRight(),i.getSystemWindowInsetBottom());
            return i.consumeSystemWindowInsets();
        });
        setContentView(root);
        updates=new LauncherUpdates(this);
        startLibrary();
        layoutScreen();
    }
    @Override protected void onSaveInstanceState(Bundle out){
        super.onSaveInstanceState(out);out.putInt("tab",tab);out.putInt("filter",filter);catalogue.save(out);
    }
    @Override public void onConfigurationChanged(Configuration config){
        super.onConfigurationChanged(config);layoutScreen();
    }
    @Override protected void onResume(){
        super.onResume();
        PeVersions.resume(this);
        updates.resume();
        refreshClients();
    }
    @Override protected void onDestroy(){
        updates.close();
        PeVersions.stop(this); catalogue.close();
        ++scanId; clients.shutdownNow(); art.stop(); stopLibrary();super.onDestroy();
    }
    @Override public void onBackPressed(){
        if(tab!=0)go(0);else super.onBackPressed();
    }
    @Override protected void onActivityResult(int requestCode,int resultCode,Intent data){
        super.onActivityResult(requestCode,resultCode,data);
        if(updates.handle(requestCode,resultCode))return;
        if(PeVersions.handle(this,requestCode,resultCode,data))return;
        if(LocalNickname.handle(this,requestCode,resultCode,data))return;
        if(data==null||resultCode!=RESULT_OK)return;
        if(requestCode==PICK_CONTENT)acceptFiles(data);
    }
    // Intent resolution can issue several Binder calls. Keep it off the render thread
    // and discard stale results when the user has since selected another client.
    private void refreshClients() {
        int request = ++scanId;
        String saved = prefs.getString("client", "");
        List<String> manual = manualClients();
        Context context = getApplicationContext();
        clients.execute(() -> {
            List<Bedrock.Game> found = new ArrayList<>();
            java.util.Set<String> detected = new java.util.HashSet<>();
            Bedrock.Game selection = null;
            boolean failed = false;
            try {
                found.addAll(Bedrock.installed(context));
                for (Bedrock.Game entry : found) detected.add(entry.packageName);
                for (String id : manual) {
                    if (!detected.contains(id)) {
                        try {
                            found.add(Bedrock.custom(context, id));
                        } catch (IllegalArgumentException | SecurityException ignored) {
                            // Removed, disabled or hidden apps are not offered.
                        }
                    }
                }
                for (Bedrock.Game candidate : found) {
                    if (candidate.packageName.equals(saved)) selection = candidate;
                }
                if (selection == null && !saved.isEmpty()) {
                    try {
                        selection = Bedrock.custom(context, saved);
                        found.add(selection);
                    } catch (IllegalArgumentException | SecurityException ignored) { }
                }
                if (selection == null) {
                    for (Bedrock.Game candidate : found) {
                        if (Bedrock.OFFICIAL.equals(candidate.packageName)) selection = candidate;
                    }
                }
            } catch (RuntimeException error) { failed = true; }
            Bedrock.Game chosen = selection;
            boolean error = failed;
            runOnUiThread(() -> {
                if (request != scanId || isFinishing() || isDestroyed()) return;
                boolean changed = firstScan || games.size() != found.size() ||
                    (game == null) != (chosen == null) ||
                    (game != null && (!game.packageName.equals(chosen.packageName) ||
                        !game.versionName.equals(chosen.versionName)));
                firstScan = false;
                automatic.clear();
                automatic.addAll(detected);
                games.clear();
                games.addAll(found);
                game = chosen;
                if (error) toast("Не получилось проверить установленные версии Minecraft.");
                if (changed && (tab == 0 || (tab == 2 && xbox))) refresh();
            });
        });
    }
    void selectClient(Bedrock.Game client){
        prefs.edit().putString("client",client.packageName).apply();
        ++scanId;
        game = client;
        firstScan = false;
        boolean listed = false;
        for (int i = 0; i < games.size(); i++) {
            if (games.get(i).packageName.equals(client.packageName)) {
                games.set(i,client);
                listed = true;
                break;
            }
        }
        if (!listed) games.add(client);
        refresh();
    }
    @Override void runGame(){
        if(firstScan){toast("Ищем Minecraft на устройстве…");return;}
        if(game==null){openStore();return;}
        try{Bedrock.launch(this,game);}
        catch(RuntimeException e){toast("Не удалось запустить Minecraft. Проверь выбранную версию.");refreshClients();refresh();}
    }
    private void openStore(){
        try{Bedrock.store(this);}
        catch(RuntimeException e){
            Sheet sheet=new Sheet("Minecraft в Google Play");
            String url="https://play.google.com/store/apps/details?id=com.mojang.minecraftpe";
            put(sheet.body,text("На этом устройстве нет доступного магазина или браузера. Скопируй ссылку на официальную страницу игры.",15,MUTED,false));
            gap(sheet.body,14);
            put(sheet.body,action("Скопировать ссылку",COPY,true,()->{copy("Minecraft",url);sheet.close();}));sheet.show();
        }
    }
    @Override void chooseClient() {
        if(firstScan){toast("Ищем Minecraft на устройстве…");return;}
        Sheet s=new Sheet("Версии Minecraft");LinearLayout b=s.body;
        put(b,action("Каталог версий PE",DOWNLOAD,true,()->{s.close();versions();}));
        gap(b,10);
        put(b,action("Мои APK и источники",FILE,false,()->{s.close();PeVersions.open(this);}));
        gap(b,20);
        put(b,label("НА УСТРОЙСТВЕ"));gap(b,9);
        put(b,text(games.isEmpty()?"Клиент не найден. Установи Minecraft из Google Play или выбери уже установленную игру вручную."
            :"Выбранная версия откроется при запуске игры и отправке файлов из библиотеки.",14,MUTED,false));
        List<String> manual = manualClients();
        for(Bedrock.Game entry:games){
            gap(b,14);LinearLayout item=put(b,row());item.setPadding(dp(13),dp(13),dp(13),dp(13));
            boolean selected=game!=null && game.packageName.equals(entry.packageName);
            ImageView image=put(item,new ImageView(this),dp(38),dp(38),0);image.setImageDrawable(entry.icon);
            gap(item,12);LinearLayout info=put(item,column(),0,AUTO,1);
            put(info,nowrap(entry.name,16,BRIGHT,true));gap(info,3);
            put(info,text(entry.versionName+"  ·  "+entry.packageName,12,MUTED,false));
            if(selected)put(item,icon(CHECK,MINT),dp(22),dp(22),0);
            if (manual.contains(entry.packageName) && !automatic.contains(entry.packageName)) {
                gap(item,6);
                put(item,iconButton("Убрать из списка "+entry.name,CLOSE,()->{
                    s.close();
                    forgetClient(entry);
                }),dp(46),dp(46),0);
            }
            tap(item,selected?0x1858f5ba:0x13ffffff,15,selected?MINT:SUBTLE,()->{s.close();selectClient(entry);});
        }
        gap(b,17);
        put(b,action("Выбрать вручную",LAYERS,false,()->{ s.close(); findClient(); }));
        gap(b,10);
        put(b,action("Открыть Google Play",STORE,games.isEmpty(),()->{s.close();openStore();}));
        s.show();
    }

    private void findClient() {
        Sheet sheet = new Sheet("Найти игру");
        EditText search = put(sheet.body, new EditText(this));
        search.setSingleLine(true);
        search.setTextSize(16);
        search.setHint("Название или имя пакета");
        search.setHintTextColor(MUTED);
        search.setTextColor(BRIGHT);
        search.setBackground(shape(0xff0f1a28,14,SUBTLE));
        search.setPadding(dp(14),dp(13),dp(14),dp(13));
        search.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        gap(sheet.body,14);
        LinearLayout results = put(sheet.body,column());
        put(results,text("Проверяем установленные приложения…",14,MUTED,false));
        sheet.show();
        Context context = getApplicationContext();
        clients.execute(() -> {
            List<Bedrock.Candidate> available = new ArrayList<>();
            try { available.addAll(Bedrock.choices(context)); }
            catch (RuntimeException ignored) { }
            runOnUiThread(() -> {
                if (isFinishing() || isDestroyed() || !sheet.dialog.isShowing()) return;
                Runnable update = () -> {
                    String term = search.getText().toString().toLowerCase(java.util.Locale.ROOT).trim();
                    results.removeAllViews();
                    int count = 0;
                    for (Bedrock.Candidate candidate : available) {
                        if (!candidate.matches(term)) continue;
                        if (++count > 10) {
                            put(results,text("Уточни запрос, чтобы увидеть остальные варианты.",14,MUTED,false));
                            break;
                        }
                        LinearLayout row = put(results,column());
                        row.setPadding(dp(14),dp(12),dp(14),dp(12));
                        put(row,nowrap(candidate.label,16,BRIGHT,true));
                        gap(row,3);
                        put(row,text(candidate.pkg,12,MUTED,false));
                        tap(row,0x13ffffff,15,SUBTLE,()->{
                            sheet.close();
                            confirmClient(candidate.pkg);
                        });
                        gap(results,9);
                    }
                    if (count == 0) put(results,text(term.isEmpty()
                        ? "Введи название своего клиента или его пакет."
                        : "Ничего не найдено. Проверь название и установку игры.",14,MUTED,false));
                };
                search.addTextChangedListener(new android.text.TextWatcher() {
                    public void beforeTextChanged(CharSequence s,int start,int count,int after) {}
                    public void onTextChanged(CharSequence s,int start,int before,int count) {}
                    public void afterTextChanged(android.text.Editable s) { update.run(); }
                });
                update.run();
            });
        });
    }

    private void confirmClient(String pkg) {
        try {
            Bedrock.Game choice = Bedrock.custom(this,pkg);
            Sheet sheet = new Sheet("Выбрать «"+choice.name+"»?");
            put(sheet.body,text(choice.versionName+"  ·  "+choice.packageName,14,MINT,true));
            gap(sheet.body,12);
            put(sheet.body,text("Проверь, что это твой Minecraft. Это приложение будет запускать игру и получать выбранные тобой файлы из библиотеки.",15,MUTED,false));
            gap(sheet.body,18);
            put(sheet.body,action("Выбрать приложение",CHECK,true,()->{sheet.close();saveChoice(choice);}));
            sheet.show();
        } catch (RuntimeException e) { toast("Этот клиент недоступен. Проверь, что игра установлена."); }
    }

    private void layoutScreen(){
        Configuration c=getResources().getConfiguration();
        wide=c.screenWidthDp>=600&&c.screenWidthDp>c.screenHeightDp;
        shell.removeAllViews();
        LinearLayout header=put(shell,row(),FILL,dp(wide?53:64),0);
        header.setPadding(dp(18),0,dp(19),0);
        ImageView brand=put(header,new ImageView(this),dp(36),dp(36),0);brand.setImageResource(R.mipmap.launcher);
        gap(header,6);
        TextView wordmark=put(header,nowrap("ImLauncher",20,BRIGHT,true),AUTO,AUTO,0);
        wordmark.setLetterSpacing(-.035f);
        spring(header);
        LinearLayout identity=put(header,row(),AUTO,dp(48),0);
        identity.setPadding(dp(8),0,dp(6),0);
        put(identity,icon(FACE,BRIGHT),dp(25),dp(25),0);gap(identity,9);
        profileName=put(identity,nowrap(userName(),14,BRIGHT,true),AUTO,AUTO,0);
        profileName.setMaxWidth(dp(Math.max(60,Math.min(180,c.screenWidthDp-245))));
        identity.setContentDescription("Открыть профиль");tap(identity,0,14,0,()->go(2));
        updates.attach(shell);
        stage=put(shell,new FrameLayout(this),FILL,0,1);
        nav=put(shell,row(),FILL,dp(wide?58:74),0);
        nav.setBackgroundColor(0xf2091421);nav.setPadding(dp(8),dp(4),dp(8),dp(5));
        refresh();
    }
    private void versions(){
        catalogue.select(3);
        tab=3;
        refresh();
        fadeIn(stage);
    }
    private void go(int next){
        if (next==tab) return;
        if(next==3 && catalogue.category==3) catalogue.select(0);
        tab=next;refresh();fadeIn(stage);
    }
    @Override void refresh(){
        if(stage==null||isFinishing()||isDestroyed())return;
        profileName.setText(userName());
        art.tone(tab==0,wide);
        catalogue.detach();
        stage.removeAllViews();
        stage.addView(tab==0?home():tab==1?libraryPage():tab==3?catalogue.page(this):profile(),new FrameLayout.LayoutParams(FILL,FILL));
        nav.removeAllViews();
        for(int i : new int[]{0,3,1,2}){
            int index=i;
            int color=tab==i?MINT:MUTED;
            LinearLayout button=put(nav,line(!wide),0,FILL,1);
            button.setGravity(Gravity.CENTER);
            put(button,icon(TAB_ICONS[i],color),dp(22),dp(22),0);gap(button,wide?10:4);
            put(button,nowrap(TABS[i],wide?14:12,color,true),AUTO,AUTO,0);
            tap(button,tab==i?0x1558f5ba:0,16,0,()->go(index));
            button.setSelected(tab==i);button.setContentDescription(TABS[i]);
        }
    }

    private View home(){
        LinearLayout page=line(!wide);
        int edge=wide?26:21;
        page.setPadding(dp(edge),dp(wide?8:16),dp(edge),dp(wide?10:20));
        if(!wide)spring(page);
        LinearLayout hero=put(page,column(),wide?0:FILL,AUTO,wide?1.12f:0);
        put(hero,label("BEDROCK EDITION"));gap(hero,5);
        TextView title=put(hero,nowrap("Minecraft",wide?39:45,BRIGHT,true));
        title.setLetterSpacing(-.025f);title.setShadowLayer(dp(9),0,dp(2),0x65000000);
        title.setAutoSizeTextTypeUniformWithConfiguration(22,wide?40:48,1,android.util.TypedValue.COMPLEX_UNIT_SP);
        gap(hero,7);
        String note=firstScan?"Ищем Minecraft на устройстве…":game==null?(games.isEmpty()?"Выбери и скачай Minecraft в каталоге PE.":
            "Найдены клиенты Minecraft. Выбери версию для запуска."):
            game.name+(game.versionName.isEmpty()?"":"  ·  "+game.versionName);
        TextView status=put(hero,text(note,14,0xffdce6ef,false));status.setMaxWidth(dp(380));
        status.setShadowLayer(dp(6),0,0,Color.BLACK);
        gap(hero,wide?15:20);
        LinearLayout controls=put(hero,row());
        if(firstScan){
            ProgressBar indicator = put(controls,new ProgressBar(this),dp(40),dp(50),0);
            indicator.setContentDescription("Поиск установленных версий");
        }else if(game==null&&!games.isEmpty()){
            put(controls,action("Выбрать версию",LAYERS,true,this::chooseClient),0,AUTO,1);
            gap(controls,10);
            put(controls,iconButton("Открыть Google Play",STORE,this::runGame),dp(54),AUTO,0);
        }else{
            put(controls,action(game==null?"Каталог PE":"Играть",game==null?DOWNLOAD:PLAY,true,game==null?this::versions:this::runGame),0,AUTO,1);
            gap(controls,10);
            put(controls,action("Версии",0,false,this::chooseClient),AUTO,AUTO,0);
        }
        gap(page,wide?28:32);
        LinearLayout gallery=put(page,column(),wide?0:FILL,AUTO,wide?1:0);
        LinearLayout caption=put(gallery,row());
        put(caption,nowrap("Панорама",17,BRIGHT,true),0,AUTO,1);
        sceneName=put(caption,nowrap(Panorama.NAMES[scene],13,MINT,true),AUTO,AUTO,0);
        gap(gallery,11);
        int rows=wide?2:1, cols=4/rows;
        int tileHeight=wide?Math.min(104,Math.max(52,(getResources().getConfiguration().screenHeightDp-219)/2)):72;
        for(int y=0;y<rows;y++){
            if(y>0)gap(gallery,8);
            LinearLayout strip=put(gallery,row());
            for(int x=0;x<cols;x++){
                int i=y*cols+x;
                if(x>0)gap(strip,8);
                FrameLayout tile=swatches[i]=put(strip,new FrameLayout(this),0,dp(tileHeight),1);
                tile.setBackground(shape(0xff243443,13,0));tile.setClipToOutline(true);
                ImageView img=new ImageView(this);img.setScaleType(ImageView.ScaleType.CENTER_CROP);
                img.setImageResource(Panorama.THUMBS[i]);tile.addView(img,new FrameLayout.LayoutParams(FILL,FILL));
                tile.setContentDescription("Панорама «"+Panorama.NAMES[i]+"»");tile.setFocusable(true);
                tile.setOnClickListener(v->{
                    if(scene==i)return;
                    scene=i;prefs.edit().putInt("scene",i).apply();art.choose(i);markScene();fadeIn(sceneName);
                });
            }
        }
        markScene();return scroll(page);
    }
    private void markScene(){
        sceneName.setText(Panorama.NAMES[scene]);
        for(int i=0;i<swatches.length;i++){
            FrameLayout tile=swatches[i];
            GradientDrawable edge=shape(scene==i?0:0x29051020,13,0);
            edge.setStroke(dp(scene==i?3:1),scene==i?MINT:0x40ffffff);
            tile.setForeground(edge);tile.setSelected(i==scene);
        }
    }
    private String userName(){return xbox?"Xbox":nick.isEmpty()?"Игрок":nick;}
    private void copy(String label,String value){
        getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText(label,value));
        if(android.os.Build.VERSION.SDK_INT<33)toast("Скопировано в буфер обмена");
    }
    private View profile(){
        LinearLayout page=column();page.setPadding(dp(21),dp(12),dp(21),dp(22));
        put(page,text("Профиль",32,BRIGHT,true));gap(page,9);
        put(page,text("Как ты играешь в Minecraft?",15,MUTED,false));gap(page,20);
        LinearLayout modes=put(page,row());
        for(int i=0;i<2;i++){
            if(i==1)gap(modes,9);
            boolean online=i==1,active=online==xbox;
            LinearLayout option=put(modes,action(online?"Xbox":"Локально",active?CHECK:0,active,()->{
                xbox=online;prefs.edit().putBoolean("xbox",online).apply();refresh();fadeIn(stage);
            }),0,AUTO,1);option.setSelected(active);
        }
        gap(page,15);
        LinearLayout card=put(page,panel());
        if(xbox){
            put(card,label("MICROSOFT  /  XBOX"));gap(card,12);
            put(card,text("Вход в самой игре",22,BRIGHT,true));gap(card,9);
            put(card,text("Открой Minecraft и нажми «Войти» в главном меню. Подтверди вход в учётную запись Microsoft на странице, которую откроет игра.",15,MUTED,false));gap(card,18);
            put(card,action(game==null?"Открыть Google Play":"Открыть Minecraft",game==null?STORE:PLAY,true,this::runGame));
            gap(card,16);put(card,text("ImLauncher не получает пароль и не проверяет статус входа.",13,MUTED,false));
        }else{
            put(card,label("НИК В ЛАУНЧЕРЕ"));gap(card,12);
            EditText name=put(card,new EditText(this));name.setSingleLine(true);name.setTextSize(17);
            name.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
            name.setHint("Твой ник");name.setHintTextColor(MUTED);name.setTextColor(BRIGHT);
            name.setFilters(new InputFilter[]{new InputFilter.LengthFilter(32)});name.setText(nick);
            name.setPadding(dp(14),dp(15),dp(14),dp(15));name.setBackground(shape(0xff0f1a28,14,SUBTLE));
            gap(card,12);
            LinearLayout actions=put(card,row());
            Runnable save=()->{
                String newName=name.getText().toString().trim();
                if(!NicknameEdit.valid(newName)){name.setError("Введи 1–32 буквы, цифры, пробелы, дефис или подчёркивание");return;}
                nick=newName;prefs.edit().putString("nickname",nick).apply();
                profileName.setText(userName());
                getSystemService(android.view.inputmethod.InputMethodManager.class).hideSoftInputFromWindow(name.getWindowToken(),0);
                name.clearFocus();toast("Ник сохранён");
            };
            name.setOnEditorActionListener((v,event,key)->{save.run();return true;});
            put(actions,action("Сохранить",CHECK,true,save),0,AUTO,1);gap(actions,10);
            put(actions,iconButton("Скопировать ник",COPY,()->{
                String value=name.getText().toString().trim();
                if(value.isEmpty())name.setError("Введи ник");else copy("Ник",value);
            }),dp(54),AUTO,0);
            gap(card,10);
            put(card,action("Применить в игре",ARROW,false,()->{
                String wanted=name.getText().toString().trim();
                if(!wanted.equals(nick)||wanted.isEmpty())save.run();
                if(!NicknameEdit.valid(wanted)){
                    name.setError("Используй 1–32 буквы, цифры, пробелы, дефис или подчёркивание.");
                    return;
                }
                LocalNickname.apply(this,wanted);
            }));
            gap(card,15);
            put(card,text("«Сохранить» меняет имя в лаунчере. Для игры закрой Minecraft и выбери его options.txt. Если Android не даёт доступ, скопируй ник и смени его в игре.",14,MUTED,false));
        }
        gap(page,16);
        updates.profile(page);
        return scroll(page);
    }
}
