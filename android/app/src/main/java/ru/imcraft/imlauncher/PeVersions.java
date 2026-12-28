package ru.imcraft.imlauncher;

import android.app.Activity;
import android.content.*;
import android.content.res.ColorStateList;
import android.content.pm.*;
import android.net.Uri;
import android.os.SystemClock;
import android.provider.Settings;
import android.text.*;
import android.widget.*;
import java.io.*;
import java.net.URI;
import java.util.*;
import java.util.concurrent.*;
import static ru.imcraft.imlauncher.Ui.*;

/** Activity-scoped APK library. Android always confirms the installation. */
final class PeVersions {
    private static final int PICK=7201, SETTINGS=7202, INSTALL=7203;
    private static final String SOURCE="catalog-url";
    // All accesses are on the UI thread, and stop() releases the entry on activity destruction.
    private static final Map<MainActivity,PeVersions> active=new IdentityHashMap<>();
    private static PeVersions instance(MainActivity a) {
        return active.computeIfAbsent(a,PeVersions::new);
    }
    static void open(MainActivity a) { instance(a).library(""); }

    private static String releaseKey(McpeHub.Item page) { return "mcpehub:"+page.url; }
    static VersionIndex savedRelease(MainActivity a,McpeHub.Item page,String version) {
        String key=instance(a).prefs.getString(releaseKey(page),"");
        if(!VersionIndex.validFile(key))return null;
        try {
            VersionIndex item=VersionIndex.local(new File(VersionProvider.folder(a),key));
            VersionIndex.matchHub(version,item.version,item.pkg);
            return item;
        }catch(IOException ignored){return null;}
    }
    static void installSaved(MainActivity a,VersionIndex file){
        instance(a).obtain(file,null,file.version,null,true);
    }
    private static final class Release {
        final McpeHub hub;
        final McpeHub.Item page;
        final McpeHub.DownloadFile selected;
        Release(McpeHub hub,McpeHub.Item page,McpeHub.DownloadFile selected) {
            this.hub=hub; this.page=page; this.selected=selected;
        }
    }
    static void fromHub(MainActivity a,McpeHub hub,McpeHub.Item page,String desired,McpeHub.DownloadFile selected){
        instance(a).obtain(null,null,desired,new Release(hub,page,selected),true);
    }

    static boolean handle(MainActivity a,int code,int result,Intent data) {
        if(code!=PICK && code!=SETTINGS && code!=INSTALL) return false;
        PeVersions screen=instance(a);
        if(code==PICK) {
            String expected=screen.prefs.getString("picking-version","");
            screen.prefs.edit().remove("picking-version").apply();
            if(result==Activity.RESULT_OK && data!=null && data.getData()!=null)
                screen.obtain(null,data.getData(),expected);
        } else if(code==SETTINGS) {
            VersionApk apk=screen.pending;
            screen.pending=null;
            if(apk==null) screen.restorePending(code==SETTINGS && a.getPackageManager().canRequestPackageInstalls());
            else {
                screen.prefs.edit().remove("pending-key").apply();
                if(a.getPackageManager().canRequestPackageInstalls()) screen.install(apk);
                else { a.toast("Установка не разрешена. Файл сохранён в разделе версий."); screen.ready(apk); }
            }
        } else {
            VersionApk apk=screen.pending;
            screen.pending=null;
            if(apk==null) screen.restorePending(false);
            else {
                screen.prefs.edit().remove("pending-key").apply();
                // Some Android installers omit RESULT_OK even on success.
                screen.checkInstalled(apk);
            }
        }
        return true;
    }

    static void resume(MainActivity a) {
        PeVersions screen=active.get(a);
        if (screen!=null && screen.pending!=null && !new File(VersionProvider.folder(a),screen.pending.item.key()).isFile())
            screen.pending=null;
    }
    static void stop(MainActivity a) {
        PeVersions screen=active.remove(a);
        if(screen==null) return;
        screen.close();
        screen.worker.shutdownNow();
    }

    private final MainActivity a;
    private final SharedPreferences prefs;
    private final ExecutorService worker=Executors.newSingleThreadExecutor();
    private Future<?> job;
    private Ui.Sheet current;
    private VersionApk pending;

    private PeVersions(MainActivity a) {
        this.a=a;
        prefs=a.getSharedPreferences("pe_versions",Context.MODE_PRIVATE);
    }
    // Android may recreate the process while the permission screen or installer is open.
    // A return from Settings can continue an explicit install request after full validation.
    // Never relaunch the installer after it has already returned a result.
    private void restorePending(boolean continueRequest) {
        String key=prefs.getString("pending-key","");
        prefs.edit().remove("pending-key").apply();
        if(!VersionIndex.validFile(key)) return;
        try {
            VersionIndex item=VersionIndex.local(new File(VersionProvider.folder(a),key));
            obtain(item,null,item.version,null,continueRequest);
        } catch(IOException e) { a.toast("Копия APK недоступна."); }
    }
    private void close() {
        if(job!=null) { job.cancel(true); job=null; }
        if(current!=null) { Ui.Sheet old=current; current=null; old.close(); }
    }
    private Ui.Sheet sheet(String title) {
        close();
        Ui.Sheet s=a.new Sheet(title);
        current=s;
        s.dialog.setOnDismissListener(dialog -> {
            if(current==s) { current=null; close(); }
        });
        return s;
    }
    private void post(Ui.Sheet target,Runnable run) {
        a.runOnUiThread(()->{
            if(active.get(a)!=this || current!=target || a.isDestroyed() || a.isFinishing() ||
                    !target.dialog.isShowing()) return;
            run.run();
        });
    }
    private void action(LinearLayout b,String title,int icon,boolean primary,Runnable onClick) {
        a.gap(b,10);
        a.put(b,a.action(title,icon,primary,onClick));
    }
    private void note(LinearLayout b,String text) {
        a.put(b,a.text(text,14,MUTED,false));
    }
    private EditText field(LinearLayout b,String hint,String value) {
        EditText t=a.put(b,new EditText(a));
        t.setSingleLine(true); t.setTextSize(15);
        t.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        t.setHint(hint); t.setText(value);
        t.setHintTextColor(MUTED); t.setTextColor(BRIGHT);
        t.setPadding(a.dp(14),a.dp(13),a.dp(14),a.dp(13));
        t.setBackground(a.shape(0xff0f1a28,14,SUBTLE));
        return t;
    }
    private static String size(long bytes) {
        return bytes<1048576?Math.max(1,(bytes+1023)/1024)+" КБ":String.format(Locale.ROOT,"%.1f МБ",bytes/1048576d).replace('.',',');
    }
    private void library(String filter) {
        Ui.Sheet s=sheet(filter.isEmpty()?"Мои версии PE":"Minecraft "+filter);
        LinearLayout b=s.body;
        String address=prefs.getString(SOURCE,"");
        note(b,"Здесь можно хранить несколько APK. Android устанавливает одну версию каждого пакета.");
        action(b,"Выбрать APK",FILE,false,()->pickFile(filter));
        action(b,"Скачать по своей ссылке",DOWNLOAD,false,()->directFile(filter));
        action(b,address.isEmpty()?"Подключить каталог":"Мой источник",LAYERS,false,()->source(filter,address));
        a.gap(b,16);
        EditText search;
        if(filter.isEmpty()) {
            search=field(b,"Поиск по версии","");
        } else {
            search=null;
            a.put(b,a.label("ТОЛЬКО ВЕРСИЯ "+filter));
        }
        a.gap(b,12);
        LinearLayout rows=a.put(b,a.column());
        LinearLayout status=a.put(b,a.column());
        List<VersionIndex> items=new ArrayList<>();
        Runnable update=()->{
            rows.removeAllViews();
            renderPage(rows,items,filter,search==null?"":search.getText().toString().trim(),0);
        };
        if(search!=null) search.addTextChangedListener(new TextWatcher(){
            public void beforeTextChanged(CharSequence t,int st,int c,int af) {}
            public void onTextChanged(CharSequence t,int st,int be,int c) {}
            public void afterTextChanged(Editable t) { update.run(); }
        });
        note(status,"Проверяем файлы…");
        s.show();
        job=worker.submit(()->{
            List<VersionIndex> local=new ArrayList<>();
            Set<String> seen=new HashSet<>();
            File[] files=VersionProvider.folder(a).listFiles();
            if(files!=null) {
                Arrays.sort(files,(l,r)->Long.compare(r.lastModified(),l.lastModified()));
                for(File file:files) {
                    if (!VersionIndex.validFile(file.getName())) {
                        if (file.getName().matches("loading-[0-9]+\\.apk") &&
                            file.lastModified()<System.currentTimeMillis()-86400000L) file.delete();
                        continue;
                    }
                    try {
                        VersionIndex v=VersionIndex.local(file);
                        local.add(v); seen.add(v.key());
                    } catch(IOException ignored) { }
                }
            }
            post(s,()->{
                items.addAll(local); update.run(); status.removeAllViews();
                if(!address.isEmpty()) note(status,"Загружаем каталог…");
                else if(local.isEmpty()) note(status,"Пока нет сохранённых APK. Выбери игру в «Каталог → Версии PE» и нажми «Скачать».");
            });
            if(address.isEmpty() || Thread.currentThread().isInterrupted()) return;
            try {
                List<VersionIndex> remote=VersionIndex.read(Download.text(VersionIndex.https(address)));
                remote.removeIf(v->seen.contains(v.key()));
                post(s,()->{
                    items.addAll(remote); status.removeAllViews(); update.run();
                });
            } catch(IOException|RuntimeException e) {
                post(s,()->{
                    status.removeAllViews();
                    note(status,"Не удалось открыть список. Проверь подключение и адрес JSON.");
                    action(status,"Повторить",DOWNLOAD,false,()->library(filter));
                });
            }
        });
    }
    private void renderPage(LinearLayout rows,List<VersionIndex> items,String wanted,String query,int start) {
        int count=0;
        for(int i=start;i<items.size();i++) {
            VersionIndex item=items.get(i);
            if(!item.visible(wanted,query))continue;
            if(++count>12) {
                int next=i;
                LinearLayout more=a.action("Показать ещё",NEXT,false,()->{
                    rows.removeViewAt(rows.getChildCount()-1);
                    renderPage(rows,items,wanted,query,next);
                });
                a.put(rows,more);
                return;
            }
            boolean saved=item.url.isEmpty();
            LinearLayout row=a.put(rows,a.row());
            row.setPadding(a.dp(13),a.dp(13),a.dp(12),a.dp(13));
            LinearLayout info=a.put(row,a.column(),0,AUTO,1);
            a.put(info,a.text(item.title(),16,BRIGHT,true));
            a.gap(info,4);
            String location=saved?"На устройстве":URI.create(item.url).getHost();
            a.put(info,a.text(size(item.bytes)+"  ·  "+location,12,saved?MINT:MUTED,false));
            a.put(row,a.icon(saved?NEXT:DOWNLOAD,MINT),a.dp(24),a.dp(24),0);
            a.tap(row,0x13ffffff,15,SUBTLE,()->details(item));
            a.gap(rows,10);
        }
        if(count==0 && start==0 && !items.isEmpty()) note(rows,wanted.isEmpty()?"Совпадений нет. Измени запрос или выбери свой APK.":"Этой версии нет в личном каталоге. Укажи ссылку или выбери APK именно этой версии.");
    }
    private void source(String filter,String address) {
        Ui.Sheet s=sheet("Личный каталог");
        LinearLayout b=s.body;
        note(b,"Вставь HTTPS-ссылку на JSON со своими версиями игры. Подключай только источник, которому доверяешь.");
        a.gap(b,14);
        EditText input=field(b,"https://…/versions.json",address);
        input.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_URI);
        input.setFilters(new InputFilter[]{new InputFilter.LengthFilter(4096)});
        action(b,"Подключить",CHECK,true,()->{
            try {
                String url=VersionIndex.https(input.getText().toString().trim());
                prefs.edit().putString(SOURCE,url).apply();
                library(filter);
            } catch(IOException e) { input.setError(e.getMessage()); }
        });
        if(!address.isEmpty())action(b,"Отключить каталог",CLOSE,false,()->{
            prefs.edit().remove(SOURCE).apply();
            library(filter);
        });
        s.show();
    }

    private void directFile(String desired) {
        Ui.Sheet s=sheet(desired.isEmpty()?"Скачать APK":"Minecraft "+desired);
        LinearLayout b=s.body;
        note(b,"Прямая HTTPS-ссылка на твой полный APK Minecraft PE. Узнай SHA-256 файла из доверенного источника.");
        a.gap(b,13);
        EditText version=desired.isEmpty()?field(b,"Версия игры, например 1.21.123",""):null;
        if(version!=null) a.gap(b,10);
        EditText url=field(b,"https://…/minecraft.apk","");
        url.setInputType(InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_VARIATION_URI);
        url.setFilters(new InputFilter[]{new InputFilter.LengthFilter(4096)});
        a.gap(b,10);
        EditText sha=field(b,"SHA-256 файла, 64 символа","");
        a.gap(b,10);
        EditText bytes=field(b,"Размер в байтах, если известен","");
        bytes.setInputType(InputType.TYPE_CLASS_NUMBER);
        a.gap(b,12);
        note(b,"До 2 ГиБ. Лаунчер проверит номер версии и контрольную сумму перед установкой.");
        TextView error=a.put(b,a.text("",13,ERROR,false));
        action(b,"Скачать и проверить",DOWNLOAD,true,()->{
            try {
                String actual=version==null?desired:version.getText().toString().trim();
                VersionIndex item=VersionIndex.direct(desired,actual,url.getText().toString().trim(),
                    sha.getText().toString().trim(),bytes.getText().toString().trim());
                obtain(item,null,actual);
            } catch(IOException e) { error.setText(e.getMessage()); }
        });
        s.show();
    }

    private void pickFile(String desired) {
        close();
        prefs.edit().putString("picking-version",desired).apply();
        Intent intent=new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
            .setType("*/*").putExtra(Intent.EXTRA_MIME_TYPES,new String[]{
                VersionProvider.MIME,"application/octet-stream","application/zip"});
        try {a.startActivityForResult(intent,PICK);}
        catch(RuntimeException e) { a.toast("Не удалось открыть окно выбора APK."); }
    }

    private void details(VersionIndex item) {
        Ui.Sheet s=sheet(item.title());
        LinearLayout b=s.body;
        boolean saved=item.url.isEmpty();
        note(b,item.pkg+"  ·  "+(item.bytes>0?size(item.bytes):"до 2 ГиБ"));
        a.gap(b,12);
        a.put(b,a.text(saved?"На устройстве":URI.create(item.url).getHost(),15,MINT,true));
        a.gap(b,10);
        note(b,"SHA-256 файла");
        a.put(b,a.text(item.hash,12,BRIGHT,false)).setTextIsSelectable(true);
        action(b,saved?"Проверить и открыть":"Скачать APK",saved?CHECK:DOWNLOAD,true,()->obtain(item,null,item.version));
        if(saved) action(b,"Удалить копию APK",CLOSE,false,()->remove(item));
        s.show();
    }
    private void remove(VersionIndex item) {
        Ui.Sheet s=sheet("Удалить копию?");
        note(s.body,item.title()+"  ·  "+size(item.bytes)+"\nИгра и миры останутся на устройстве.");
        action(s.body,"Удалить файл",CLOSE,false,()->{
            File f=new File(VersionProvider.folder(a),item.key());
            a.revokeUriPermission(VersionProvider.uri(item),Intent.FLAG_GRANT_READ_URI_PERMISSION);
            if(f.exists() && !f.delete()) a.toast("Не удалось удалить копию.");
            library("");
        });
        action(s.body,"Назад",NEXT,true,()->details(item));
        s.show();
    }
    private void obtain(VersionIndex item,Uri uri,String wanted) {
        obtain(item,uri,wanted,null,false);
    }

    private void obtain(VersionIndex item,Uri uri,String wanted,Release release,boolean openInstaller) {
        Ui.Sheet s=sheet(release!=null?"Minecraft "+wanted:item==null?"Добавить APK":item.title());
        LinearLayout b=s.body;
        TextView origin=release==null?null:a.put(b,a.text("MCPEHub",14,MINT,true));
        if(origin!=null)a.gap(b,10);
        TextView status=a.put(b,a.text(release==null?"Подготовка…":"Проверяем выпуск на MCPEHub…",15,BRIGHT,true));
        a.gap(b,13);
        ProgressBar bar=a.put(b,new ProgressBar(a,null,android.R.attr.progressBarStyleHorizontal),FILL,a.dp(8),0);
        bar.setProgressTintList(ColorStateList.valueOf(MINT));
        bar.setIndeterminateTintList(ColorStateList.valueOf(MINT));
        bar.setIndeterminate(true);
        bar.setMax(1000);
        action(b,"Отменить",CLOSE,false,this::close);
        s.dialog.setCanceledOnTouchOutside(false);
        s.show();
        job=worker.submit(()->{
            long[] last={0};
            try {
                McpeHub.DownloadFile resolved=null;
                String referer=null;
                if(release!=null) {
                    McpeHub.DownloadFile file=release.selected!=null?release.selected:release.hub.release(release.page,wanted,android.os.Build.SUPPORTED_ABIS);
                    referer=file.url;
                    post(s,()->origin.setText("MCPEHub  ·  APK  ·  "+file.displaySize()));
                    resolved=release.hub.resolveApk(file,seconds->post(s,()->
                        status.setText("До начала загрузки · "+seconds+" с")));
                    if (Thread.currentThread().isInterrupted())throw new InterruptedIOException();
                    post(s,()->status.setText("Подключаемся к MCPEHub…"));
                }
                VersionApk result=VersionApk.prepare(a,item,uri,wanted,resolved,referer,(received,total)->{
                    if(Thread.currentThread().isInterrupted()) throw new InterruptedIOException();
                    long now=SystemClock.elapsedRealtime();
                    if(received>=0 && now-last[0]<130 && received!=total)return;
                    last[0]=now;
                    post(s,()->{
                        bar.setIndeterminate(total<=0);
                        if(total>0)bar.setProgress((int)(received*1000L/total));
                        status.setText(received<0?"Проверяем файл и подпись…":
                            received==0?"Загрузка…":size(received)+(total>0?" из "+size(total)+"  ·  "+(received*100L/total)+"%":""));
                    });
                });
                post(s,()->{
                    if(release!=null)prefs.edit().putString(releaseKey(release.page),result.item.key()).apply();
                    if(openInstaller && !result.same && !result.older && (release==null || !result.current.isEmpty()))install(result);
                    else ready(result);
                });
            } catch (IOException|RuntimeException e) {
                post(s,()->{
                    Ui.Sheet error=sheet(release==null?"Не удалось добавить APK":"Minecraft "+wanted);
                    String message=e.getMessage();
                    if(e instanceof java.net.UnknownHostException)message="Нет связи с сайтом. Проверь интернет.";
                    else if(e instanceof java.net.SocketTimeoutException)message="Сайт долго не отвечает. Повтори загрузку.";
                    else if(e instanceof javax.net.ssl.SSLException)message="Не удалось проверить защищённое соединение с сайтом.";
                    note(error.body,e instanceof IOException && message!=null && message.length()<230 &&
                        !message.contains("://") ? message : "Проверь доступ к файлу, свободное место и подключение.");
                    if(release!=null && !(e instanceof VersionApk.Incompatible)) action(error.body,"Повторить",DOWNLOAD,true,()->
                        fromHub(a,release.hub,release.page,wanted,null));
                    else if(item!=null && !item.url.isEmpty()) action(error.body,"Повторить",DOWNLOAD,true,()->details(item));
                    action(error.body,"Мои версии",LAYERS,false,()->library(""));
                    error.show();
                });
            }
        });
    }

    private void ready(VersionApk apk) {
        Ui.Sheet s=sheet(apk.item.title());
        LinearLayout b=s.body;
        a.put(b,a.text("Сохранено  ·  "+size(apk.item.bytes),15,MINT,true));
        a.gap(b,7);
        note(b,apk.item.pkg);
        if(!apk.current.isEmpty()) {
            a.gap(b,10);
            note(b,"Установленная версия "+apk.current);
        }
        if(apk.same) {
            action(b,"Играть",PLAY,true,()->play(apk));
        } else {
            a.gap(b,12);
            if(apk.older) {
                note(b,"Android блокирует установку старой версии поверх новой. Лаунчер не удаляет игру. Сохрани резервную копию миров перед сменой версии.");
            } else {
                note(b,apk.current.isEmpty()
                    ?"Первая установка. Подпись файла найдена, но издатель не подтверждён. Устанавливай APK только из источника, которому доверяешь."
                    :"Подпись совпадает с установленной игрой. Установка обновит её. Заранее сохрани копии миров.");
                action(b,"Установить через Android",DOWNLOAD,true,()->install(apk));
                LinearLayout cert=a.column();
                action(b,"Сведения о подписи",FILE,false,()->{
                    if(cert.getChildCount()>0){cert.removeAllViews();return;}
                    a.gap(cert,10);
                    note(cert,"SHA-256 сертификата APK");
                    a.put(cert,a.text(apk.signer,12,BRIGHT,false)).setTextIsSelectable(true);
                });
                a.put(b,cert);
            }
        }
        action(b,"Мои версии",LAYERS,false,()->library(""));
        s.show();
    }

    @SuppressWarnings("deprecation")
    private void install(VersionApk apk) {
        if(!new File(VersionProvider.folder(a),apk.item.key()).isFile()) {
            close(); a.toast("Копия APK недоступна."); return;
        }
        if(!a.getPackageManager().canRequestPackageInstalls()) {
            Ui.Sheet s=sheet("Доступ к установке");
            note(s.body,"Разреши установку из ImLauncher в настройках Android. Затем вернись сюда и проверь системное подтверждение. После установки разрешение можно отключить.");
            action(s.body,"Открыть настройки",ARROW,true,()->{
                try {
                    pending=apk;
                    prefs.edit().putString("pending-key",apk.item.key()).apply();
                    Intent settings=new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                        Uri.parse("package:"+a.getPackageName()));
                    a.startActivityForResult(settings,SETTINGS);
                    close();
                } catch(RuntimeException e) {pending=null; prefs.edit().remove("pending-key").apply(); a.toast("Настройки установки недоступны на устройстве.");}
            });
            s.show();
            return;
        }
        try {
            Intent install=installer(a,VersionProvider.uri(apk.item));
            pending=apk;
            prefs.edit().putString("pending-key",apk.item.key()).apply();
            a.startActivityForResult(install,INSTALL);
            close();
        } catch(RuntimeException e) {pending=null; prefs.edit().remove("pending-key").apply(); a.toast("Системный установщик недоступен. Копия файла сохранена.");ready(apk);}
    }

    static Intent installer(MainActivity a, Uri uri) {
        // Delegate to the system APK installer. An ACTION_VIEW handler could be a third-party app.
        Intent install=new Intent(Intent.ACTION_INSTALL_PACKAGE)
            .setDataAndType(uri, VersionProvider.MIME)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            .putExtra(Intent.EXTRA_RETURN_RESULT,true);
        int flags=PackageManager.MATCH_DEFAULT_ONLY|PackageManager.MATCH_SYSTEM_ONLY;
        for(ResolveInfo candidate:a.getPackageManager().queryIntentActivities(install,flags)) {
            if(candidate.activityInfo!=null && candidate.activityInfo.exported) {
                install.setClassName(candidate.activityInfo.packageName,candidate.activityInfo.name);
                break;
            }
        }
        if(install.getComponent()==null) throw new ActivityNotFoundException();
        return install;
    }

    private void checkInstalled(VersionApk apk) {
        Ui.Sheet s=sheet("Проверяем установку");
        note(s.body,apk.item.title());
        s.show();
        job=worker.submit(()->{
            try {
                if(apk.isInstalled(a)) {
                    post(s,()->{
                        Ui.Sheet done=sheet("Игра установлена");
                        note(done.body,apk.item.title());
                        action(done.body,"Играть",PLAY,true,()->play(apk));
                        done.show();
                    });
                    return;
                }
            } catch(IOException|RuntimeException ignored) { }
            post(s,()->{ a.toast("Установка не завершена. APK сохранён в разделе «Мои APK»."); ready(apk); });
        });
    }
    private void play(VersionApk apk) {
        try {
            Bedrock.Game game=Bedrock.custom(a,apk.item.pkg);
            if(!game.versionName.equals(apk.item.version)) throw new IllegalStateException();
            close();
            a.selectClient(game);
            a.runGame();
        } catch(RuntimeException e) {a.toast("Игра недоступна. Обнови список версий.");}
    }
}
