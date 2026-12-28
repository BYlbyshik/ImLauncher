package ru.imcraft.imlauncher;

import java.io.IOException;
import java.util.Locale;
import java.util.regex.Pattern;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import org.json.JSONTokener;

/** Only the project's own Android builds are candidates, even when PC releases are newer. */
final class GitHubReleases {
    private static final String DOWNLOADS = "https://github.com/BYlbyshik/ImLauncher/releases/download/";
    private static final Pattern VERSION = Pattern.compile("(?:0|[1-9][0-9]{0,8})(?:\\.(?:0|[1-9][0-9]{0,8})){2}");
    private static final Pattern DIGEST = Pattern.compile("sha256:[0-9A-Fa-f]{64}");
    private static final long MAX_SIZE = 64L * 1024 * 1024;

    static final class Release {
        final String version, url, sha256, notes;
        final long size;

        private Release(String version, String url, String sha256, String notes, long size) {
            this.version = version;
            this.url = url;
            this.sha256 = sha256;
            this.notes = notes;
            this.size = size;
        }
    }

    static Release select(String json, String installedVersion) throws IOException {
        if (installedVersion == null || !VERSION.matcher(installedVersion).matches()) {
            throw new IOException("Не удалось определить установленную версию ImLauncher.");
        }
        if (json == null) throw new IOException("Нет ответа от GitHub.");
        JSONArray releases;
        try {
            JSONTokener input = new JSONTokener(json);
            Object result = input.nextValue();
            if (!(result instanceof JSONArray) || input.nextClean() != 0) {
                throw new IOException("Неожиданный ответ GitHub.");
            }
            releases = (JSONArray) result;
        } catch (JSONException e) {
            throw new IOException("Ошибка формата списка выпусков GitHub.", e);
        }

        Release best = null;
        for (int i = 0; i < releases.length(); i++) {
            JSONObject item = releases.optJSONObject(i);
            if (item == null || !Boolean.FALSE.equals(item.opt("draft"))) continue;
            String tag = item.optString("tag_name", "");
            if (!tag.startsWith("android-v")) continue;
            String version = tag.substring("android-v".length());
            if (!VERSION.matcher(version).matches() || compare(version, installedVersion) <= 0
                    || (best != null && compare(version, best.version) <= 0)) continue;
            JSONArray assets = item.optJSONArray("assets");
            if (assets == null) continue;
            String base = "ImLauncher-Android-" + version;
            for (int j = 0; j < assets.length(); j++) {
                JSONObject asset = assets.optJSONObject(j);
                if (asset == null || !"uploaded".equals(asset.opt("state"))) continue;
                String name = asset.optString("name", "");
                if (!(base + "-beta.apk").equals(name) && !(base + ".apk").equals(name)) continue;
                String url = DOWNLOADS + tag + "/" + name;
                if (!url.equals(asset.opt("browser_download_url"))) continue;
                Object sizeField = asset.opt("size");
                if (!(sizeField instanceof Integer) && !(sizeField instanceof Long)) continue;
                long size = ((Number) sizeField).longValue();
                String digest = asset.optString("digest", "");
                if (size <= 0 || size > MAX_SIZE || !DIGEST.matcher(digest).matches()) continue;
                Object body = item.opt("body");
                best = new Release(version, url, digest.substring(7).toLowerCase(Locale.ROOT), body instanceof String ? (String) body : "", size);
                break;
            }
        }
        return best;
    }

    private static int compare(String a, String b) {
        String[] left = a.split("\\."), right = b.split("\\.");
        for (int i = 0; i < 3; i++) {
            int order = Integer.compare(Integer.parseInt(left[i]), Integer.parseInt(right[i]));
            if (order != 0) return order;
        }
        return 0;
    }

    private GitHubReleases() {}
}
