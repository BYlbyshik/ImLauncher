package ru.imcraft.imlauncher;

import java.io.IOException;
import org.json.JSONArray;
import org.json.JSONObject;

public final class GitHubReleasesTest {
    private static final String HASH = "eeecdb490330c7859cc99d922969703c4db9570187dedcf1ed1ab95c11fb534c";
    private static final String ROOT = "https://github.com/BYlbyshik/ImLauncher/releases/download/";
    private static int checked;

    private static void require(boolean valid) {
        if (!valid) throw new AssertionError("GitHub release check #" + (checked + 1));
        checked++;
    }

    private static JSONObject release(String version, boolean beta) throws Exception {
        String tag = "android-v" + version;
        String name = "ImLauncher-Android-" + version + (beta ? "-beta.apk" : ".apk");
        JSONObject apk = new JSONObject().put("name", name).put("size", 2442346)
                .put("browser_download_url", ROOT + tag + "/" + name)
                .put("state", "uploaded").put("digest", "sha256:" + HASH);
        return new JSONObject().put("tag_name", tag).put("draft", false)
                .put("prerelease", beta).put("body", "Изменения").put("assets", new JSONArray().put(apk));
    }

    private static GitHubReleases.Release select(JSONObject... items) throws IOException {
        JSONArray array = new JSONArray();
        for (JSONObject item : items) array.put(item);
        return GitHubReleases.select(array.toString(), "0.2.0");
    }

    private static void rejectAsset(String field, Object value) throws Exception {
        JSONObject row = release("0.3.0", true);
        row.getJSONArray("assets").getJSONObject(0).put(field, value);
        require(select(row) == null);
    }

    private static void invalid(String json, String installed) {
        try {
            GitHubReleases.select(json, installed);
            throw new AssertionError("Malformed input #" + (checked + 1));
        } catch (IOException expected) {
            checked++;
        }
    }

    public static void main(String[] args) throws Exception {
        JSONObject beta = release("0.3.0", true);
        String url = ROOT + "android-v0.3.0/ImLauncher-Android-0.3.0-beta.apk";
        GitHubReleases.Release candidate = select(beta);
        require(candidate.version.equals("0.3.0") && candidate.url.equals(url));
        require(candidate.size == 2442346 && candidate.sha256.equals(HASH));
        require(candidate.notes.equals("Изменения"));
        require(select(release("1.0.0", false)).url.endsWith("/ImLauncher-Android-1.0.0.apk"));
        require(select(release("0.10.0", true), release("0.9.9", true), beta).version.equals("0.10.0"));
        require(select(release("0.2.9", true), release("0.2.10", true)).version.equals("0.2.10"));
        require(select() == null && select(release("0.2.0", true), release("0.1.9", true)) == null);
        require(select(release("0.4.0", true).put("draft", true), beta).version.equals("0.3.0"));
        require(select(release("1.0.0", false).put("draft", "false")) == null);
        require(select(release("1.0.0", false).put("draft", JSONObject.NULL)) == null);
        require(select(release("9.0.0", false).put("tag_name", "v9.0.0-beta.26")) == null);
        require(select(release("1.0.0", true).put("tag_name", "android-v1.0.1")) == null);
        require(select(release("1.0.0", false).put("assets", new JSONArray())) == null);
        require(select(release("1.0.0", false).put("body", JSONObject.NULL)).notes.isEmpty());
        for (String value : new String[]{"01.0.0", "999999999999999.0.0", "1.2", "1.0.0/..", "1.0.0-beta.1", "2.0.0\n"}) {
            require(select(release(value, true)) == null);
        }
        for (String value : new String[]{url.replace("https:", "http:"), url.replace("github.com", "github.com.example"),
                url.replace("BYlbyshik", "someone"), url.replace("android-v0.3.0", "android-v0.3.1"),
                url + "?download=1", url + "#x", url.replace("-beta", ""), url.replace("github.com", "github.com@evil.example")}) {
            rejectAsset("browser_download_url", value);
        }
        rejectAsset("name", "ImLauncher-Android-0.3.0.apk");
        rejectAsset("state", "starting");
        for (Object size : new Object[]{0, -1, 67108865, 123.5, "12", 1L << 34, JSONObject.NULL}) rejectAsset("size", size);
        for (String digest : new String[]{"", HASH, "sha1:" + HASH, "sha256:" + HASH.substring(1),
                "sha256:" + HASH + "0", "sha256:z" + HASH.substring(1)}) rejectAsset("digest", digest);
        JSONObject mixed = release("0.3.0", true);
        JSONArray assets = mixed.getJSONArray("assets");
        mixed.put("assets", new JSONArray().put(new JSONObject().put("name", "SHA256SUMS.txt")).put(assets.getJSONObject(0)));
        require(select(mixed).url.equals(url));
        invalid("{}", "0.2.0");
        invalid("[] {}", "0.2.0");
        invalid("[", "0.2.0");
        invalid(null, "0.2.0");
        invalid("[]", "unavailable");
        System.out.println("GitHubReleases: " + checked + " checks passed");
    }
}
