package ru.imcraft.imlauncher;

import java.io.IOException;
import java.io.InterruptedIOException;
import java.net.URI;
import java.net.URLEncoder;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Public MCPEHUB catalog. All methods that touch the network belong on the caller's worker. */
final class McpeHub {
    interface Fetch { String get(String url) throws IOException; }
    interface Wait { void tick(int seconds); }

    static final class Item {
        final String title, description, image, url, kind, version;
        Item(String title, String description, String image, String url, String kind, String version) {
            this.title = title; this.description = description; this.image = image;
            this.url = url; this.kind = kind; this.version = version;
        }
    }

    static final class Page {
        final List<Item> items;
        final boolean more;
        Page(List<Item> items, boolean more) {
            this.items = Collections.unmodifiableList(items);
            this.more = more;
        }
    }

    static final class Detail {
        final List<DownloadFile> files;
        final String description, version;
        Detail(List<DownloadFile> files, String description, String version) {
            this.files = Collections.unmodifiableList(files);
            this.description = description; this.version = version;
        }
    }

    static final class DownloadFile {
        final String name, title, url, size, version;
        private final Set<String> abis;
        private final String[] target;
        DownloadFile(String name, String title, String url, String size, String version) {
            this(name,title,url,size,version,Collections.emptySet(),null);
        }
        private DownloadFile(String name, String title, String url, String size, String version,
                             Set<String> abis, String[] target) {
            this.abis = abis;
            this.target = target == null ? null : target.clone();
            this.name = name; this.title = title; this.url = url;
            this.size = size; this.version = version;
        }
        String apkLabel() {
            int split=title.indexOf(" · ");
            String flavor=split<0?"":title.substring(split+3);
            flavor=flavor.replace("arm64-v8a","ARM64").replace("arm64","ARM64")
                    .replace("armeabi-v7a","ARMv7").replace("arm7","ARMv7")
                    .replace("xbox","Xbox").replace("servers","серверы")
                    .replaceAll("\\s*\\+\\s*"," + ");
            return flavor.isEmpty()?"Полный APK":"Полный APK\n"+flavor;
        }
        String displaySize() {
            return size.toUpperCase(Locale.ROOT).replace("GB","ГБ").replace("MB","МБ").replace("KB","КБ")
                    .replace('.',',');
        }
    }

    private static final String BASE = "https://mcpehub.org";
    private static final URI ROOT = URI.create(BASE + "/");
    private static final Pattern ARTICLE = Pattern.compile(
        "https://mcpehub\\.org/(mods|textures|maps|download-mcpe)/[0-9]{1,10}-[a-zA-Z0-9_.-]{1,300}\\.html");
    private static final Pattern ATTACHMENT = Pattern.compile(
        "https://mcpehub\\.org/engine/dlfile\\.php\\?id=([0-9]{1,10})");
    private static final Pattern FILE_LINK = Pattern.compile(
        "https://(?:dl1\\.)?mcpehub\\.org/engine/getfile\\.php\\?id=([0-9]{1,10})(?:&v=[0-9]{1,20})?");
    private static final Pattern EXTENSION = Pattern.compile(
        "(?i)\\.(mcaddon|mcworld|mcpack|mctemplate|zip)(?=\\s*\\)?\\s*$)");
    private static final Pattern ANCHOR = Pattern.compile("(?i)<a\\s[^>]{0,2048}>");
    private static final Pattern DIV = Pattern.compile("(?i)<div\\s[^>]{0,1024}>");
    private static final Pattern ATTR = Pattern.compile(
        "(?:^|\\s)([\\w-]{1,40})\\s*=\\s*(?:\"([^\"]*)\"|'([^']*)')");
    private static final Pattern IMAGE = Pattern.compile("(?i)<img\\s[^>]{1,2048}>");
    private static final Pattern TAG = Pattern.compile("<[^>]{0,2048}>");
    private static final Pattern ENTITY = Pattern.compile("&(#x[\\da-fA-F]{1,6}|#\\d{1,7}|[a-zA-Z]{2,9});");
    private static final Pattern VERSIONS = Pattern.compile("(?is)<p>\\s*([^<>]{1,48})</p>");
    private static final Pattern MC_VERSION = Pattern.compile(
        "(?i)(?:^|(?:^|\\s)(?:MCPE|Minecraft|Майнкрафт(?: ПЕ)?|Bedrock|для)\\s+)((?:1\\.\\d{1,2}|2[6-9]\\.\\d{1,2})(?:\\.\\d{1,3}){0,2}\\+?)(?!\\d)");
    private static final Pattern SIZE = Pattern.compile("\\[([^<>\\[\\]]{1,30})\\]");
    private static final Pattern TIMER = Pattern.compile("\\bvar\\s+targettime\\s*=\\s*(\\d{1,3})\\s*;");
    private static final Pattern NAME = Pattern.compile(
        "(?is)<p\\b[^>]{0,200}>\\s*([^<>]{1,225}\\.(?:mcpack|mcaddon|mcworld|mctemplate|zip))\\s*</p>");
    private static final Pattern NEXT = Pattern.compile("\\blist_submit\\(\\s*(\\d{1,5})\\s*\\)");
    private static final Pattern PREFIX = Pattern.compile("(?i)^(?:Мод|Аддон|Карта|Текстуры)\\s*:\\s*");
    private static final Pattern DOWNLOAD_PREFIX = Pattern.compile(
        "(?i)^Скачать\\s+(?:(?:мод|текстуры|карту|аддон)\\s+)?");
    private static final Pattern BREAK = Pattern.compile("(?i)(?:<br\\s*/?>\\s*){2}|<(?:ul|img|ol|video|iframe|div)\\b");
    private final Fetch fetch;

    McpeHub(Fetch fetch) { this.fetch = fetch; }

    private static String attr(String tag, String name) {
        Matcher attributes = ATTR.matcher(tag);
        while (attributes.find()) {
            if (name.equalsIgnoreCase(attributes.group(1))) {
                return entities(attributes.group(2) != null ? attributes.group(2) : attributes.group(3)).trim();
            }
        }
        return "";
    }

    private static boolean hasClass(String tag, String cls) {
        for (String token : attr(tag, "class").split("\\s+")) if (cls.equals(token)) return true;
        return false;
    }

    private static String entities(String source) {
        Matcher entity = ENTITY.matcher(source);
        StringBuffer out = new StringBuffer();
        while (entity.find()) {
            String key = entity.group(1), value;
            switch (key) {
                case "amp": value = "&"; break;
                case "quot": value = "\""; break;
                case "apos": value = "'"; break;
                case "nbsp": value = " "; break;
                case "laquo": value = "«"; break;
                case "raquo": value = "»"; break;
                case "ndash": value = "–"; break;
                case "mdash": value = "—"; break;
                case "hellip": value = "…"; break;
                case "lt": value = "<"; break;
                case "gt": value = ">"; break;
                default:
                    if (key.charAt(0) != '#') continue;
                    int cp = key.charAt(1) == 'x' ? Integer.parseInt(key.substring(2),16)
                                                 : Integer.parseInt(key.substring(1));
                    if (!Character.isValidCodePoint(cp) || cp >= 0xd800 && cp <= 0xdfff) continue;
                    value = new String(Character.toChars(cp));
            }
            entity.appendReplacement(out, Matcher.quoteReplacement(value));
        }
        return entity.appendTail(out).toString();
    }

    private static String plain(String html, int max) {
        String text = entities(TAG.matcher(html).replaceAll(" "))
            .replaceAll("[\\p{Cntrl}\\p{Cf}\\p{Z}\\s]+", " ")
            .replaceAll(" +([.,!?\\):])", "$1").trim();
        if (text.length() <= max) return text;
        int stop = Character.isHighSurrogate(text.charAt(max - 1)) ? max - 1 : max;
        return text.substring(0, stop).trim() + "…";
    }

    private static String first(String html, String tag, int max) {
        int begin = html.indexOf("<" + tag);
        if (begin < 0 || (begin = html.indexOf('>', begin)) < 0) return "";
        int end = html.indexOf("</" + tag + ">", begin);
        return end < 0 ? "" : plain(html.substring(begin + 1,end),max);
    }

    private static String url(String link) {
        if (link.isEmpty()) return "";
        try {
            URI uri = ROOT.resolve(link);
            if ("https".equals(uri.getScheme()) && "mcpehub.org".equals(uri.getRawAuthority())
                    && uri.getRawFragment() == null) return uri.toASCIIString();
        } catch (IllegalArgumentException ignored) { }
        return "";
    }

    private static String image(String body) {
        Matcher img = IMAGE.matcher(body);
        if (!img.find()) return "";
        String candidate = attr(img.group(), "data-srcset");
        if (!candidate.isEmpty()) candidate = candidate.split("[\\s,]", 2)[0];
        else candidate = attr(img.group(), "src");
        String link = url(candidate);
        return link.startsWith(BASE + "/uploads/") && link.toLowerCase(Locale.ROOT)
            .matches(".+\\.(?:png|jpe?g|webp|gif)") ? link : "";
    }

    private static int category(String kind) throws IOException {
        if ("mods".equals(kind)) return 2;
        if ("textures".equals(kind)) return 5;
        if ("maps".equals(kind)) return 7;
        if ("download-mcpe".equals(kind)) return 11;
        throw new IOException("Этот раздел пока недоступен.");
    }

    private static void cancelled() throws InterruptedIOException {
        if (Thread.currentThread().isInterrupted()) throw new InterruptedIOException("Загрузка отменена.");
    }

    private String read(String address) throws IOException {
        cancelled();
        String html = fetch.get(address);
        cancelled();
        if (html == null || html.isEmpty() || html.length() > 3 * 1024 * 1024) {
            throw new IOException("Не удалось прочитать страницу MCPEHUB.");
        }
        return html;
    }

    Page list(String kind, String query, int page) throws IOException {
        int section = category(kind);
        if (page < 1 || page > 10000) throw new IOException("Нет такой страницы.");
        String text = query == null ? "" : query.trim();
        if (!text.isEmpty() && text.codePointCount(0, text.length()) < 3)
            throw new IOException("Введи для поиска хотя бы 3 символа.");
        if (text.length() > 160) throw new IOException("Сократи поисковый запрос.");
        String address = BASE + "/" + kind + "/" + (page > 1 ? "page/" + page + "/" : "");
        if (!text.isEmpty()) {
            address = BASE + "/index.php?story=" + URLEncoder.encode(text, "UTF-8")
                + "&do=search&subaction=search&full_search=1&catlist%5B%5D=" + section
                + (page > 1 ? "&search_start=" + page : "");
        }
        String html = read(address);
        List<Item> items = new ArrayList<>();
        Set<String> seen = new LinkedHashSet<>();
        Matcher anchors = ANCHOR.matcher(html);
        boolean more = false;
        String next = BASE + "/" + kind + "/page/" + (page + 1) + "/";
        while (anchors.find()) {
            String tag = anchors.group();
            String link = url(attr(tag, "href"));
            if (text.isEmpty()) {
                if (link.equals(next)) more = true;
            } else {
                Matcher number = NEXT.matcher(attr(tag,"onclick"));
                if (number.find() && Integer.parseInt(number.group(1)) == page + 1) more = true;
            }
            if (!hasClass(tag, "news-item")) continue;
            Matcher article = ARTICLE.matcher(link);
            if (!article.matches() || !article.group(1).equals(kind) || !seen.add(link)) continue;
            int end = html.indexOf("</a>", anchors.end());
            if (end < 0 || end - anchors.end() > 16384) continue;
            String body = html.substring(anchors.end(), end);
            String title = first(body, "h2", 140);
            if (title.isEmpty()) title = plain(attr(tag, "title"),140);
            title = PREFIX.matcher(title).replaceFirst("");
            if (title.isEmpty()) continue;
            String description = first(body, "p", 320).replaceFirst("\\.{3,}$", "…");
            Matcher version = MC_VERSION.matcher(title + " " + description);
            items.add(new Item(title, description, image(body), link, kind, version.find() ? version.group(1) : ""));
            if (items.size() > 100) throw new IOException("Страница каталога слишком большая.");
        }
        if (items.isEmpty() && (text.isEmpty() || !(html.contains("не дал никаких результатов")
                || html.contains("search_result_num") || html.contains("searchres")))) {
            throw new IOException("MCPEHUB не вернул каталог. Повтори попытку или открой сайт.");
        }
        return new Page(items, more && page < 10000);
    }

    private static String introduction(String html, String fallback) {
        Matcher div = DIV.matcher(html);
        while (div.find()) {
            if (!"articleBody".equals(attr(div.group(), "itemprop"))) continue;
            int start = div.end();
            String story = html.substring(start, Math.min(start + 6144, html.length()));
            Matcher split = BREAK.matcher(story);
            if (split.find()) story = story.substring(0, split.start());
            String result = plain(story, 900);
            if (result.length() >= 30) return result;
            break;
        }
        return fallback;
    }

    private static String versions(String html, String fallback) {
        Matcher div = DIV.matcher(html);
        while (div.find()) {
            if (!hasClass(div.group(), "block-list")) continue;
            int end = html.indexOf("</div>",div.end());
            if (end < 0 || end - div.end() > 8192) break;
            Set<String> values = new LinkedHashSet<>();
            Matcher p = VERSIONS.matcher(html.substring(div.end(),end));
            while (p.find() && values.size() < 32) {
                String label = plain(p.group(1),48);
                if (label.matches("\\d+(?:\\.\\d+){1,4}.*")) values.add(label);
            }
            if (!values.isEmpty()) return String.join(", ",values);
        }
        return fallback;
    }

    Detail detail(Item item) throws IOException {
        Matcher article = ARTICLE.matcher(item.url);
        if (!article.matches() || !"mods".equals(article.group(1)) &&
                !"maps".equals(article.group(1)) && !"textures".equals(article.group(1)))
            throw new IOException("Открой эту публикацию в браузере.");
        String html = read(item.url);
        String version = versions(html, item.version);
        String description = introduction(html, item.description);
        List<DownloadFile> files = new ArrayList<>();
        Set<String> seen = new LinkedHashSet<>();
        Matcher div = DIV.matcher(html);
        while (div.find() && files.size() < 60) {
            if (hasClass(div.group(), "fullstory-author-info")) break;
            if (!hasClass(div.group(), "download-item")) continue;
            int start = div.end();
            String part = html.substring(start,Math.min(start + 4096,html.length()));
            int next = part.indexOf("download-item");
            if (next >= 0) part = part.substring(0,next);
            String label = first(part,"span",200);
            Matcher ext = EXTENSION.matcher(label);
            if (!ext.find()) continue;
            Matcher anchor = ANCHOR.matcher(part);
            if (!anchor.find()) continue;
            String address = url(attr(anchor.group(),"href"));
            Matcher link = ATTACHMENT.matcher(address);
            if (!link.matches() || !seen.add(address)) continue;
            String title = label.substring(0,ext.start()).replaceFirst("\\s*\\($", "").trim();
            title = DOWNLOAD_PREFIX.matcher(title).replaceFirst("");
            if (title.isEmpty()) title = item.title;
            String name = "MCPEHUB-" + link.group(1) + "." + ext.group(1).toLowerCase(Locale.ROOT);
            Matcher bytes = SIZE.matcher(first(part,"p",96));
            files.add(new DownloadFile(name,title,address,bytes.find() ? bytes.group(1) : "",version));
        }
        // Unsupported formats and author-hosted downloads stay on the original page.
        return new Detail(files,description,version);
    }

    // Release metadata is separate from packs. The installer must still check the
    // package ID, exact manifest version, supported ABI and signer before use.
    private static final Pattern RELEASE_TITLE = Pattern.compile(
        "(?:майнкрафт пе|minecraft(?: pe)?|mcpe) ([0-9]{1,5}(?:\\.[0-9]{1,5}){2,4}) \\[(полная|тестовая) версия\\]");
    private static final Pattern APK_LABEL = Pattern.compile(
        "скачать minecraft(?: pe)? ([0-9]{1,5}(?:\\.[0-9]{1,5}){0,4})(?: \\(([^()]{1,90})\\))?");
    private static final String ABI_TOKEN =
        "x86[_-]64|x64|x86|arm64-v8a|arm64|aarch64|arm32|armv?7a?|armeabi-v7a|arm";
    private static final Pattern ABI = Pattern.compile("(?<![a-z0-9])(" + ABI_TOKEN + ")(?![a-z0-9])");

    private static Set<String> abiNames(String text) {
        Set<String> result = new LinkedHashSet<>();
        Matcher matcher = ABI.matcher(text.toLowerCase(Locale.ROOT));
        while (matcher.find()) {
            switch (matcher.group(1)) {
                case "x86": result.add("x86"); break;
                case "x86_64": case "x86-64": case "x64": result.add("x86_64"); break;
                case "arm64-v8a": case "arm64": case "aarch64": result.add("arm64-v8a"); break;
                default: result.add("armeabi-v7a");
            }
        }
        return result;
    }

    // Only the ABIs reported by this OS are usable, including any native bridge.
    // Prefer dedicated variants in OS order, then compatible fat and unlabelled files.
    private static int rank(DownloadFile file, String[] supported) {
        if (supported == null) return 0;
        if (file.abis.isEmpty()) {
            // An unlabelled legacy download does not establish native x86_64 support.
            for (String abi : supported) {
                if ("arm64-v8a".equals(abi) || "armeabi-v7a".equals(abi) || "x86".equals(abi))
                    return 2 * supported.length;
            }
            return Integer.MAX_VALUE;
        }
        for (int i=0; i<supported.length; i++) {
            if (file.abis.contains(supported[i])) return i + (file.abis.size() > 1 ? supported.length : 0);
        }
        return Integer.MAX_VALUE;
    }

    private static final Pattern FLAVOR = Pattern.compile(
        ABI_TOKEN + "|xbox|servers|skins|universal|android|apk|original|оригинал|полная");
    private static final Pattern EXCLUDED = Pattern.compile(
        "clone|клон|без музык|вырезан|сжатая|облегч[её]н|compressed|no.?music|lite\\b|взлом|разблокир"
        + "|платные предметы|бесплатный редактор|обход|мод.?меню|читы|чит.?меню|crack|patched|unlock"
        + "|без лицензии|без проверки|отключена проверка|без авторизац|без входа");
    private static final Pattern APK_NAME = Pattern.compile(
        "(?is)<p\\b[^>]{0,200}>\\s*([^<>]{1,180}\\.apk)\\s*</p>");
    private static final Pattern APK_FILE = Pattern.compile(
        "minecraft[-_.]([0-9]{1,5}(?:[-_.][0-9]{1,5}){2,4})"
        + "(?:[-_](?:" + ABI_TOKEN + "|xbox|servers|skins|universal|android|original|release|beta)){0,6}\\.apk");
    private static final Pattern PACKAGE_SIZE = Pattern.compile(
        "(?i)\\[([0-9]+(?:[.,][0-9]+)?\\s*(?:[kmg]b|[кмг]б))\\]");

    private static String releaseChannel(String title, String version) throws IOException {
        Matcher match = RELEASE_TITLE.matcher(title.trim().toLowerCase(Locale.ROOT));
        if (!match.matches() || !match.group(1).equals(version)) {
            throw new IOException("Версия на странице MCPEHUB не совпадает с выбранным выпуском.");
        }
        return match.group(2);
    }

    /** Select one complete, explicitly versioned variant from the actual downloads section.
     * Ignore the quick-download banner, which may point to a compact or different build. */
    DownloadFile release(Item item, String exactVersion) throws IOException {
        return release(item, exactVersion, null);
    }

    DownloadFile release(Item item, String exactVersion, String[] supportedAbis) throws IOException {
        Matcher article = ARTICLE.matcher(item.url);
        if (!"download-mcpe".equals(item.kind) || !article.matches() || !item.kind.equals(article.group(1))) {
            throw new IOException("Это не страница выпуска Minecraft PE.");
        }
        String channel = releaseChannel(item.title, exactVersion);
        String html = read(item.url);
        if (!channel.equals(releaseChannel(first(html,"h1",160), exactVersion))) {
            throw new IOException("Тип выпуска на MCPEHUB изменился. Обнови каталог.");
        }

        // Bound each group at the next sibling so that a missing link/size cannot
        // accidentally join metadata from one option with the next option's APK.
        Matcher div = DIV.matcher(html);
        boolean downloads = false;
        int start = -1;
        List<DownloadFile> choices = new ArrayList<>();
        while (div.find()) {
            String tag = div.group();
            if (!downloads) {
                downloads = hasClass(tag,"b-downloads-wrap");
                continue;
            }
            boolean end = hasClass(tag,"fullstory-author-info") || hasClass(tag,"comments");
            if (!end && !hasClass(tag,"download-item")) continue;
            if (start >= 0) {
                DownloadFile selected = candidate(html, start, div.start(), exactVersion, channel, item.title);
                if (selected != null) choices.add(selected);
            }
            start = end ? -1 : div.end();
            if (end) break;
        }
        if (start >= 0) {
            DownloadFile selected = candidate(html, start, html.length(), exactVersion, channel, item.title);
            if (selected != null) choices.add(selected);
        }
        DownloadFile best = null;
        int bestRank = Integer.MAX_VALUE;
        for (DownloadFile choice : choices) {
            int rank = rank(choice, supportedAbis);
            if (rank < bestRank) {
                best = choice;
                bestRank = rank;
            }
        }
        if (best != null) {
            return new DownloadFile(best.name,best.title,best.url,best.size,best.version,best.abis,supportedAbis);
        }
        if (!choices.isEmpty()) {
            throw new IOException("Для версии " + exactVersion
                + " нет APK для архитектуры этого устройства (" + String.join(", ",supportedAbis) + ").");
        }
        throw new IOException("Для версии " + exactVersion + " на MCPEHUB нет подходящего полного APK.");
    }

    private static DownloadFile candidate(String html, int start, int end, String version, String channel,
                                           String publication) {
        String group = html.substring(start,Math.min(end,start+16384));
        Matcher div = DIV.matcher(group);
        int body = -1;
        while (div.find()) if (hasClass(div.group(),"item-content")) { body = div.end(); break; }
        if (body < 0) return null;
        String content = group.substring(body);
        String label = first(content,"span",160);
        Matcher title = APK_LABEL.matcher(label.toLowerCase(Locale.ROOT));
        if (!title.matches() || !(version + ".").startsWith(title.group(1) + ".")) return null;
        if (title.group(2) != null) {
            for (String token : title.group(2).split("\\s*\\+\\s*", -1)) {
                if (!FLAVOR.matcher(token).matches()) return null;
            }
        }
        String variant = first(content,"p",96).toLowerCase(Locale.ROOT);
        String expected = "версия " + version;
        if (!variant.equals(expected + " (" + channel + ")")
                && !(channel.equals("полная") && variant.equals(expected))) return null;

        Matcher anchor = ANCHOR.matcher(content);
        if (!anchor.find()) return null;
        String address = url(attr(anchor.group(),"href"));
        if (!ATTACHMENT.matcher(address).matches()) return null;
        String info = plain(group.substring(0,body+anchor.start()),16384).toLowerCase(Locale.ROOT);
        if (EXCLUDED.matcher(info).find()) return null;
        Matcher bytes = PACKAGE_SIZE.matcher(content.substring(anchor.end()));
        if (!bytes.find()) return null;
        // A specific variant label takes precedence over prose about other phone types.
        Set<String> abis = abiNames(label);
        if (abis.isEmpty()) abis = abiNames(info);
        String suffix = title.group(2) == null ? "" : " · " + title.group(2);
        return new DownloadFile("minecraft-" + version + ".apk", publication + suffix, address,
            bytes.group(1), version, abis, null);
    }

    DownloadFile resolveApk(DownloadFile file, Wait wait) throws IOException {
        if (!file.name.equals("minecraft-" + file.version + ".apk")) throw browser();
        return resolveFile(file, wait, true);
    }

    private static void checkApkPage(String html, DownloadFile file, String name) throws IOException {
        String title = first(html,"title",200);
        String prefix = "Скачивание файла ";
        if (!title.startsWith(prefix)) throw browser();
        String release = title.substring(prefix.length());
        releaseChannel(release,file.version);
        if (!file.title.equals(release) && !file.title.startsWith(release + " · ")) throw browser();
        Matcher filename = APK_FILE.matcher(name.toLowerCase(Locale.ROOT));
        if (!filename.matches() || !filename.group(1).replace('-', '.').replace('_','.').equals(file.version)) {
            throw new IOException("Имя APK не соответствует выбранной полной сборке.");
        }
        Set<String> names = abiNames(name);
        if (!names.isEmpty() && (!file.abis.isEmpty() && Collections.disjoint(file.abis,names)
                || names.contains("x86_64") && !file.abis.contains("x86_64")
                || file.target != null && Collections.disjoint(java.util.Arrays.asList(file.target),names))) {
            throw new IOException("Архитектура APK не соответствует выбранному файлу.");
        }
    }

    /** Fetch the public file page only on selection. Observe the site's published wait. */
    DownloadFile resolve(DownloadFile file, Wait wait) throws IOException {
        return resolveFile(file, wait, false);
    }

    // Catalog and timer pages stay on the main origin. Only the matching file endpoint
    // may use the download host, including on HTTP redirects after the countdown.
    static boolean matchesFile(String page, String address) {
        if (page == null || address == null) return false;
        Matcher source = ATTACHMENT.matcher(page);
        Matcher file = FILE_LINK.matcher(address);
        return source.matches() && file.matches() && source.group(1).equals(file.group(1));
    }

    private DownloadFile resolveFile(DownloadFile file, Wait wait, boolean apk) throws IOException {
        Matcher attachment = ATTACHMENT.matcher(file.url);
        if (!attachment.matches()) throw browser();
        String html = read(file.url);
        Matcher tag = ANCHOR.matcher(html);
        String button = "";
        while (tag.find()) {
            if ("count_up".equals(attr(tag.group(),"id"))) {
                button = tag.group();
                break;
            }
        }
        String address;
        try { address = ROOT.resolve(attr(button,"href")).toASCIIString(); }
        catch (IllegalArgumentException e) { throw browser(); }
        Matcher filename = (apk ? APK_NAME : NAME).matcher(html);
        if (!matchesFile(file.url,address) || !filename.find())
            throw browser();
        String name = plain(filename.group(1),225);
        if (name.isEmpty() || name.contains("/") || name.contains("\\") || name.contains(":")
                || !name.toLowerCase(Locale.ROOT).endsWith(file.name.substring(file.name.lastIndexOf('.'))))
            throw browser();
        if (apk) checkApkPage(html, file, name);
        Matcher timer = TIMER.matcher(html);
        if (timer.find()) {
            int seconds = Integer.parseInt(timer.group(1));
            if (seconds < 1 || seconds > 60) throw browser();
            for (;seconds > 0;seconds--) {
                cancelled();
                if (wait != null) wait.tick(seconds);
                try { Thread.sleep(1000L); }
                catch (InterruptedException stopped) {
                    Thread.currentThread().interrupt();
                    throw new InterruptedIOException("Загрузка отменена.");
                }
            }
        } else if (apk || hasClass(button,"disabled")) throw browser();
        cancelled();
        return new DownloadFile(name, file.title, address, file.size, file.version);
    }

    private static IOException browser() {
        return new IOException("Не удалось подтвердить ссылку или имя файла MCPEHub. Попробуй ещё раз или открой публикацию на сайте.");
    }
}
