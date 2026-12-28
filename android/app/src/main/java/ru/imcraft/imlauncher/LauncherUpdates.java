package ru.imcraft.imlauncher;

import android.content.*;
import android.content.pm.PackageManager;
import android.content.res.ColorStateList;
import android.net.ConnectivityManager;
import android.net.Uri;
import android.provider.Settings;
import android.view.View;
import android.widget.*;
import java.io.*;
import java.util.Locale;
import java.util.concurrent.*;
import ru.imcraft.imlauncher.GitHubReleases.Release;
import static ru.imcraft.imlauncher.Ui.*;

/** Foreground update checks never take focus away from the library or the game. */
final class LauncherUpdates {
    private static final long INTERVAL=6*60*60*1000L;
    private static final int SETTINGS=7311, INSTALL=7312;
    private final MainActivity a;
    private final SharedPreferences prefs;
    private final String current;
    private final ExecutorService worker=Executors.newSingleThreadExecutor();
    private Future<?> job;
    private int generation;
    private long lastAttempt;
    private boolean started,checking,downloading,ready,installing,autoJob;
    private String detail="";
    private Release release;
    private TextView banner,profileStatus;
    private LinearLayout sheetBody;
    private Ui.Sheet sheet;
    private ProgressBar progress;

    LauncherUpdates(MainActivity activity) {
        a=activity;
        prefs=a.getSharedPreferences("launcher-updates",Context.MODE_PRIVATE);
        try {
            current=a.getPackageManager().getPackageInfo(a.getPackageName(),0).versionName;
        } catch (PackageManager.NameNotFoundException impossible) { throw new IllegalStateException(impossible); }
        String cached=prefs.getString("release","");
        if (!cached.isEmpty()) {
            try { release=GitHubReleases.select(cached,current); }
            catch (IOException ignored) { }
            if (release==null) prefs.edit().remove("release").remove("last").remove("paused").apply();
        }
    }

    private boolean enabled(){ return prefs.getBoolean("auto",true); }
    private boolean busy(){ return checking || downloading || installing; }
    private boolean unmetered() {
        try {
            ConnectivityManager cm=a.getSystemService(ConnectivityManager.class);
            return cm!=null && cm.getActiveNetwork()!=null && !cm.isActiveNetworkMetered();
        } catch(RuntimeException ignored) { return false; }
    }

    void attach(LinearLayout shell) {
        banner=a.put(shell,a.text("",14,MINT,true));
        banner.setPadding(a.dp(20),a.dp(12),a.dp(20),a.dp(12));
        a.tap(banner,0xff103839,0,0,this::show);
        render();
    }

    void profile(LinearLayout page) {
        LinearLayout panel=a.put(page,a.panel());
        a.put(panel,a.label("IMLAUNCHER  ·  "+current));
        a.gap(panel,8);
        Switch toggle=a.put(panel,new Switch(a));
        toggle.setText("Автообновления");
        toggle.setTextColor(BRIGHT);
        toggle.setTextSize(17);
        toggle.setMinHeight(a.dp(48));
        toggle.setSwitchPadding(a.dp(12));
        toggle.setChecked(enabled());
        toggle.setOnCheckedChangeListener((v,on)->{
            prefs.edit().putBoolean("auto",on).apply();
            if(on) {
                prefs.edit().remove("paused").apply();
                if (!busy()) check(false);
            } else if (autoJob && busy()) cancel();
            render();
        });
        a.put(panel,a.text("Проверять GitHub при запуске и скачивать обновления в безлимитной сети. Установку подтверждаешь ты.",14,MUTED,false));
        a.gap(panel,12);
        profileStatus=a.put(panel,a.text("",14,MINT,true));
        a.gap(panel,12);
        a.put(panel,a.action("Проверить обновления",DOWNLOAD,false,()->{
            if (!busy()) check(true);
            show();
        }));
        render();
    }

    void resume() {
        if(busy())return;
        boolean first=!started;
        started=true;
        Release saved=release;
        if(first)worker.submit(()->LauncherApk.sweep(a,saved));
        // A cancelled installer must not restart on the next onResume.
        if(!first && android.os.SystemClock.elapsedRealtime()-lastAttempt<60000L){render();return;}
        long age=System.currentTimeMillis()-prefs.getLong("last",0);
        if(enabled() && (age<0 || age>=INTERVAL)) check(false);
        else if(saved!=null && !ready && (first || enabled())) prepare(false);
        else render();
    }

    private void check(boolean manual) {
        if (busy()) return;
        lastAttempt=android.os.SystemClock.elapsedRealtime();
        autoJob=!manual;
        checking=true;
        detail="";
        render();
        int id=++generation;
        job=worker.submit(()->{
            try {
                Release found=GitHubReleases.select(Download.githubReleases(),current);
                String snapshot=found==null ? "" : LauncherApk.snapshot(found);
                post(id,()->{
                    checking=false;
                    prefs.edit().putLong("last",System.currentTimeMillis()).putString("release",snapshot).apply();
                    release=found;
                    ready=false;
                    if (found==null) {
                        detail="Установлена последняя версия";
                        worker.submit(()->LauncherApk.sweep(a,null));
                        render();
                    } else prepare(false);
                });
            } catch (IOException|RuntimeException e) {
                post(id,()->{
                    checking=false;
                    detail="Не удалось проверить GitHub. Проверь подключение и повтори позже.";
                    if (release!=null && !ready) prepare(true);
                    else render();
                });
            }
        });
    }

    private void prepare(boolean offline) {
        Release r=release;
        boolean auto=!offline && enabled() && !r.version.equals(prefs.getString("paused","")) && unmetered();
        if (LauncherApk.file(a,r).isFile()) transfer(false,false);
        else if (auto) { autoJob=true; transfer(true,false); }
        else render();
    }

    private void post(int id,Runnable action) {
        a.runOnUiThread(()->{
            if(generation==id && !a.isFinishing() && !a.isDestroyed()) action.run();
        });
    }

    private void transfer(boolean fetch,boolean install) {
        if (busy() || release==null) return;
        Release r=release;
        int id=++generation;
        downloading=fetch;
        installing=!fetch;
        if(fetch || install) detail="";
        render();
        File apk=LauncherApk.file(a,r);
        boolean automatic=autoJob && fetch;
        if(fetch) lastAttempt=android.os.SystemClock.elapsedRealtime();
        job=worker.submit(()->{
            try {
                if(fetch) {
                    LauncherApk.fetch(a,r,(bytes,total)->{
                        if(automatic && !unmetered())throw new IOException("Автозагрузка остановлена. Сеть стала лимитной или отключилась.");
                        post(id,()->{if(progress!=null)progress.setProgress((int)(100L*bytes/r.size));});
                    });
                } else LauncherApk.verify(a,r,apk);
                post(id,()->{
                    downloading=installing=autoJob=false;
                    ready=true;
                    worker.submit(()->LauncherApk.sweep(a,r));
                    render();
                    if(install)requestInstall(r);
                });
            } catch (IOException|RuntimeException e) {
                if(!fetch && !Thread.currentThread().isInterrupted()) apk.delete();
                post(id,()->{
                    downloading=installing=autoJob=ready=false;
                    String message=e.getMessage();
                    detail=message!=null && !message.isEmpty() && message.matches("^[А-ЯЁ].*") ?
                        message : "Не удалось получить обновление. Проверь подключение и повтори позже.";
                    render();
                });
            }
        });
    }

    private void cancel() {
        ++generation;
        if(job!=null)job.cancel(true);
        if(downloading && release!=null)prefs.edit().putString("paused",release.version).apply();
        checking=downloading=installing=autoJob=false;
        detail="Отменено";
        render();
    }

    private void requestInstall(Release r) {
        try {
            if (!a.getPackageManager().canRequestPackageInstalls()) {
                prefs.edit().putString("permission",r.sha256).apply();
                a.startActivityForResult(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:"+a.getPackageName())),SETTINGS);
            } else {
                a.startActivityForResult(PeVersions.installer(a,VersionProvider.updateUri(r.sha256)),INSTALL);
            }
            if(sheet!=null)sheet.close();
        } catch(RuntimeException e) {
            prefs.edit().remove("permission").apply();
            detail="Не удалось открыть установщик. Проверь разрешение на установку приложений из ImLauncher.";
            render();
        }
    }

    boolean handle(int request,int resultCode) {
        if (request!=SETTINGS && request!=INSTALL)return false;
        String pending=prefs.getString("permission","");
        prefs.edit().remove("permission").apply();
        if (request==SETTINGS && release!=null && release.sha256.equals(pending)
                && a.getPackageManager().canRequestPackageInstalls()) {
            started=true;
            autoJob=false;
            transfer(false,true);
        } else if (request==INSTALL && resultCode==android.app.Activity.RESULT_FIRST_USER) {
            a.toast("Android не смог установить обновление. Проверь свободное место и повтори установку в профиле.");
        } else if (release!=null && resultCode!=android.app.Activity.RESULT_OK) {
            a.toast("Обновление сохранено. Установить его можно позже в профиле.");
        }
        return true;
    }

    private void show() {
        if(sheet!=null)sheet.close();
        sheet=a.new Sheet("Обновления");
        sheetBody=a.put(sheet.body,a.column());
        sheet.dialog.setOnDismissListener(dialog->{
            if(sheet!=null && dialog==sheet.dialog){sheet=null;sheetBody=null;progress=null;}
        });
        render();
        sheet.show();
    }

    private String status() {
        if(checking)return "Проверяем GitHub…";
        if(downloading)return "Скачиваем ImLauncher "+release.version+"…";
        if(installing)return "Проверяем файл и подпись…";
        if(release!=null)return "Версия "+release.version+(ready?" готова к установке":" доступна");
        if(!detail.isEmpty())return detail;
        return prefs.contains("last")?"Установлена последняя версия":"Проверка по запросу";
    }

    private void render() {
        if(banner!=null) {
            boolean hide=release!=null && release.version.equals(prefs.getString("hidden",""))
                && System.currentTimeMillis()<prefs.getLong("until",0);
            banner.setVisibility(release!=null && !checking && !hide ? View.VISIBLE : View.GONE);
            banner.setText(status()+"   →");
        }
        if(profileStatus!=null)profileStatus.setText(status());
        if(sheetBody==null)return;
        LinearLayout body=sheetBody;
        body.removeAllViews();
        progress=null;
        a.put(body,a.label("GITHUB  ·  IMLAUNCHER "+current));
        a.gap(body,10);
        a.put(body,a.text(status(),19,BRIGHT,true));
        if (busy()) {
            a.gap(body,14);
            progress=a.put(body,new ProgressBar(a,null,android.R.attr.progressBarStyleHorizontal));
            progress.setIndeterminate(!downloading);
            progress.setProgressTintList(ColorStateList.valueOf(MINT));
            if(!installing) {
                a.gap(body,18);
                a.put(body,a.action("Отменить",CLOSE,false,this::cancel));
            }
            return;
        }
        if (release!=null) {
            if(!detail.isEmpty()) {
                a.gap(body,10);
                a.put(body,a.text(detail,14,MUTED,false));
            }
            String notes=release.notes.replaceAll("(?m)^#+\\s*","").replace("**","").replaceAll("\\[([^\\]]+)\\]\\([^)]*\\)","$1").trim();
            if(!notes.isEmpty()) {
                a.gap(body,12);
                a.put(body,a.text(notes.length()>400?notes.substring(0,397)+"…":notes,14,MUTED,false));
            }
            a.gap(body,16);
            if(ready) {
                a.put(body,a.text("Размер и подпись проверены. Android попросит подтвердить установку. Настройки сохранятся.",14,MUTED,false));
                a.gap(body,12);
            }
            String size=String.format(Locale.getDefault(),"%.1f МБ",release.size/1000000.0);
            a.put(body,a.action(ready?"Установить обновление":"Скачать  ·  "+size,DOWNLOAD,true,()->{
                autoJob=false;
                prefs.edit().remove("paused").apply();
                transfer(!ready,ready);
            }));
            a.gap(body,10);
            a.put(body,a.action("Напомнить завтра",0,false,()->{
                prefs.edit().putString("hidden",release.version)
                    .putLong("until",System.currentTimeMillis()+86400000L).apply();
                sheet.close();
                render();
            }));
        } else {
            a.gap(body,16);
            a.put(body,a.action("Проверить ещё раз",0,false,()->check(true)));
        }
    }

    void close() {
        ++generation;
        worker.shutdownNow();
        if(sheet!=null)sheet.close();
    }
}
