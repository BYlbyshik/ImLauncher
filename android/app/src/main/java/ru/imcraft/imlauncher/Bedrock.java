package ru.imcraft.imlauncher;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.drawable.Drawable;
import android.net.Uri;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;

/** Discovers launchable Minecraft clients, by exact ID or file handlers on startup. */
final class Bedrock {
    static final String OFFICIAL = "com.mojang.minecraftpe";
    static final String[] TYPES = {"application/octet-stream", "application/zip", "application/x-zip-compressed"};

    static final class Game {
        final String name, packageName, versionName;
        final Drawable icon;
        private Game(PackageManager pm, PackageInfo info) {
            packageName = info.packageName;
            name = info.applicationInfo.loadLabel(pm).toString();
            versionName = info.versionName == null ? "" : info.versionName;
            icon = info.applicationInfo.loadIcon(pm);
        }
    }

    static List<Game> installed(Context context) {
        PackageManager pm = context.getPackageManager();
        Map<String, Game> games = new LinkedHashMap<>();
        add(context, games, OFFICIAL);
        add(context, games, "com.mojang.minecraftpreview");
        // Some launchers/cloned clients advertise only a particular file extension.
        for (String extension : new String[]{"mcpack", "mcworld", "mcaddon"}) {
            Uri sample = Uri.parse("content://" + PackProvider.AUTHORITY + "/sample." + extension);
            for (String type : TYPES) {
                Intent view = new Intent(Intent.ACTION_VIEW).setDataAndType(sample, type);
                for (ResolveInfo handler : pm.queryIntentActivities(view, PackageManager.MATCH_DEFAULT_ONLY)) {
                    if (handler.activityInfo == null || !handler.activityInfo.exported) continue;
                    ApplicationInfo app = handler.activityInfo.applicationInfo;
                    if (app == null || games.containsKey(app.packageName)) continue;
                    String packageName = app.packageName.toLowerCase(Locale.ROOT);
                    if (packageName.contains("minecraftpe") || packageName.startsWith("com.mojang.minecraft")) {
                        add(context, games, app.packageName);
                    }
                }
            }
        }
        return new ArrayList<>(games.values());
    }

    private static void add(Context context, Map<String, Game> games, String pkg) {
        try {
            games.put(pkg, custom(context, pkg));
        } catch (IllegalArgumentException | SecurityException ignored) {
            // Not installed, disabled, or not visible to this user.
        }
    }

    static Game custom(Context context, String pkg) {
        if (pkg == null || pkg.isEmpty() || context.getPackageName().equals(pkg)) {
            throw new IllegalArgumentException("Выбери установленный клиент Minecraft.");
        }
        PackageManager pm = context.getPackageManager();
        try {
            PackageInfo info = pm.getPackageInfo(pkg, 0);
            if (info.applicationInfo != null && info.applicationInfo.enabled &&
                    pm.getLaunchIntentForPackage(pkg) != null) {
                return new Game(pm, info);
            }
        } catch (PackageManager.NameNotFoundException ignored) { }
        throw new IllegalArgumentException("Клиент не установлен или отключён.");
    }

    static final class Candidate {
        final String pkg, label, search;
        Candidate(String pkg, String label) {
            this.pkg = pkg;
            this.label = label;
            search = (label + " " + pkg).toLowerCase(Locale.ROOT);
        }
        boolean matches(String term) {
            if (!term.isEmpty()) return search.contains(term);
            return search.contains("minecraft") || search.contains("bedrock") || search.contains("майнкрафт");
        }
    }

    // Only on explicit manual selection. No network or persistent index of other apps.
    static List<Candidate> choices(Context context) {
        PackageManager pm = context.getPackageManager();
        Map<String, Candidate> matches = new LinkedHashMap<>();
        Intent intent = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
        for (ResolveInfo app : pm.queryIntentActivities(intent, 0)) {
            if (app.activityInfo == null || !app.activityInfo.exported) continue;
            String id = app.activityInfo.packageName;
            if (matches.containsKey(id) || id.equals(context.getPackageName())) continue;
            try {
                matches.put(id, new Candidate(id, app.loadLabel(pm).toString().trim()));
            } catch (RuntimeException ignored) {
                // App disabled or removed while the search dialog was open.
            }
        }
        List<Candidate> list = new ArrayList<>(matches.values());
        list.sort((a,b) -> a.search.compareTo(b.search));
        return list;
    }

    static void launch(Activity activity, Game game) {
        if (game == null) { store(activity); return; }
        Intent intent = activity.getPackageManager().getLaunchIntentForPackage(game.packageName);
        if (intent == null) throw new ActivityNotFoundException("Клиент больше не установлен.");
        activity.startActivity(intent);
    }

    static void store(Activity activity) {
        try {
            activity.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=" + OFFICIAL))
                    .setPackage("com.android.vending"));
        } catch (ActivityNotFoundException | SecurityException error) {
            activity.startActivity(new Intent(Intent.ACTION_VIEW,
                    Uri.parse("https://play.google.com/store/apps/details?id=" + OFFICIAL)));
        }
    }

    private Bedrock() {}
}
