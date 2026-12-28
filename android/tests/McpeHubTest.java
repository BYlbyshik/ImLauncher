package ru.imcraft.imlauncher;

import java.io.IOException;
import java.io.InterruptedIOException;
import java.util.ArrayList;
import java.util.List;

/** Local, deterministic MCPEHUB fixtures. No network calls, downloads or Android libraries. */
public final class McpeHubTest {
    private static int checked;
    private static void check(boolean ok) {
        checked++;
        if (!ok) throw new AssertionError("MCPEHUB check " + checked);
    }

    interface IoTest { void run() throws IOException; }
    private static void rejected(IoTest test) throws IOException {
        try {
            test.run();
            check(false);
        } catch (IOException expected) {
            check(true);
        }
    }

    private static String card(String path, String title) {
        return "<article><a class='news-item border-radius' href='"+path+"'>"
            +"<img src='/uploads/posts/img.jpg'><h2>"+title+"</h2><p>Тест &amp; проверка....</p></a></article>";
    }

    private static String attachment(int id, String label) {
        return "<div class='download-item border-radius'><div class='item-content'>"
            +"<span class='black medium'>"+label+"</span>"
            +"<div><a href='/engine/dlfile.php?id="+id+"'>Загрузить</a>"
            +"<p>[2.61 Mb] скачиваний: 8</p></div></div></div>";
    }

    public static void main(String[] args) throws Exception {
        String entry = card("/mods/321-test.html", "Мод: Тест &quot;Имя&quot; для 1.21.30");
        List<String> requests = new ArrayList<>();
        String[] result = {entry + entry + card("/maps/18-a.html","Мир")
                + card("https://mcpehub.org.other/mods/311-x.html","Подмена")
                + "<a href='/mods/page/2/'>Показать ещё</a>"};
        McpeHub hub = new McpeHub(url -> { requests.add(url); return result[0]; });
        McpeHub.Page page = hub.list("mods","",1);
        check(page.items.size() == 1 && page.more);
        check(requests.get(0).equals("https://mcpehub.org/mods/"));
        McpeHub.Item item = page.items.get(0);
        check(item.title.equals("Тест \"Имя\" для 1.21.30"));
        check(item.version.equals("1.21.30"));
        check(item.image.equals("https://mcpehub.org/uploads/posts/img.jpg"));
        check(item.description.equals("Тест & проверка…"));
        result[0] = card("/textures/1508-y.html","Текстуры: Тест")
            .replace("src='/uploads/posts/img.jpg'", "src='//other.org/uploads/posts/img.jpg'")
            + "<a onclick='javascript:list_submit(3); return(false)'>3</a>";
        page = hub.list("textures", "ice & снежок", 2);
        check(page.more && page.items.get(0).image.isEmpty());
        check(requests.get(1).contains("story=ice+%26+%D1"));
        check(requests.get(1).endsWith("catlist%5B%5D=5&search_start=2"));
        result[0] = card("/maps/123-a.html","Карта: Дом");
        check(!hub.list("maps", "", 4).more);
        check(requests.get(2).equals("https://mcpehub.org/maps/page/4/"));
        result[0] = card("/download-mcpe/198-minecraft-1-21-99.html","Майнкрафт ПЕ 1.21.99 [Полная версия]");
        McpeHub.Item pe = hub.list("download-mcpe","1.21",1).items.get(0);
        check(pe.title.contains("1.21.99") && requests.get(3).endsWith("catlist%5B%5D=11"));
        rejected(() -> hub.detail(pe));
        result[0] = "Поиск не дал никаких результатов.";
        check(hub.list("maps","unusual",1).items.isEmpty());
        result[0] = "Unavailable";
        rejected(() -> hub.list("maps","",1));
        rejected(() -> hub.list("maps","ab",1));
        rejected(() -> hub.list("mods","",0));
        rejected(() -> hub.list("../news","",1));
        result[0] = "<div class='fullstory-content' itemprop='articleBody'>"
            +"Обзор <b>тестового</b> дополнения в игре Minecraft.<br><br>Инструкция</div>"
            + attachment(1,"Скачать мод Пакет (.mcaddon)") + attachment(1,"Скачать мод Пакет (.mcaddon)")
            + attachment(2,"Карта (.mcworld)") + attachment(3,"Ресурсы (.mcpack)")
            + attachment(4,"Шаблон (.mctemplate)") + attachment(5,"Программа (.apk)")
            + attachment(6,"Подмена (.mcpack)").replace("/engine/","//other.test/engine/")
            +"<div class='block-list medium green'><p>1.21.100</p><p> 1.21.80</p><p>1.21.80</p></div>";
        McpeHub.Detail detail = hub.detail(item);
        check(detail.description.equals("Обзор тестового дополнения в игре Minecraft."));
        check(detail.version.equals("1.21.100, 1.21.80"));
        check(detail.files.size() == 4);
        McpeHub.DownloadFile file = detail.files.get(0);
        check(file.title.equals("Пакет") && file.size.equals("2.61 Mb"));
        check(file.name.equals("MCPEHUB-1.mcaddon"));
        String download = "<p class='name'>addon.mcaddon</p>"
                + "<a id='count_up' class='btn' href='//mcpehub.org/engine/getfile.php?id=1&amp;v=12345678'>Загрузить</a>";
        result[0] = download;
        McpeHub.DownloadFile resolved = hub.resolve(file,null);
        check(resolved.name.equals("addon.mcaddon") && resolved.url.endsWith("?id=1&v=12345678"));
        String cdn = download.replace("//mcpehub.org/", "https://dl1.mcpehub.org/");
        result[0] = cdn;
        check(hub.resolve(file,null).url.equals("https://dl1.mcpehub.org/engine/getfile.php?id=1&v=12345678"));
        for (String invalid : new String[] {
                cdn.replace("dl1.mcpehub.org","dl1.mcpehub.org.other"),
                cdn.replace("dl1.mcpehub.org","user@dl1.mcpehub.org"),
                cdn.replace("dl1.mcpehub.org","dl1.mcpehub.org:444"),
                cdn.replace("https:", "http:"), cdn.replace("getfile.php", "dlfile.php"),
                cdn.replace("id=1&", "id=2&"), cdn.replace("v=12345678", "redirect=abc")}) {
            result[0] = invalid;
            rejected(() -> hub.resolve(file,null));
        }
        result[0] = download.replace("&amp;v=12345678", "");
        check(hub.resolve(file,null).url.endsWith("?id=1"));
        result[0] = download.replace("v=12345678", "next=http://example.com");
        rejected(() -> hub.resolve(file,null));
        result[0] = download.replace("id=1&", "id=2&");
        rejected(() -> hub.resolve(file,null));
        result[0] = download.replace("addon.mcaddon","file.apk");
        rejected(() -> hub.resolve(file,null));
        result[0] = download.replace("addon.mcaddon","../bad.mcaddon");
        rejected(() -> hub.resolve(file,null));
        result[0] = download.replace("btn","btn disabled");
        rejected(() -> hub.resolve(file,null));
        result[0] += " var targettime = 5;";
        try {
            hub.resolve(file, sec -> { check(sec == 5); Thread.currentThread().interrupt(); });
            check(false);
        } catch (InterruptedIOException expected) {
            check(Thread.interrupted());
        }
        result[0] = attachment(1,"Скачать карту Мир и моды (.ZIP)");
        McpeHub.DownloadFile bundle = hub.detail(item).files.get(0);
        check(bundle.name.equals("MCPEHUB-1.zip"));
        result[0] = cdn.replace("addon.mcaddon", "Map with dependencies.ZIP");
        check(hub.resolve(bundle,null).name.equals("Map with dependencies.ZIP"));
        rejected(() -> hub.resolve(file,null));
        result[0] = cdn.replace("addon.mcaddon", "NotAnArchive.apk");
        rejected(() -> hub.resolve(bundle,null));
        String releaseTitle = "Майнкрафт ПЕ 1.21.99 [Полная версия]";
        String releaseCard = "<div class='download-item border-radius'><div class='item-content'>"
                + "<span>Скачать Minecraft 1.21 (xbox + servers)</span>"
                + "<p>Версия 1.21.99 (полная)</p>"
                + "<ul><li>Рабочие серверы без Xbox Live</li><li>Поддержка архитектуры armeabi-v7a и arm64-v8a</li></ul>"
                + "<a href='/engine/dlfile.php?id=44'>Скачать</a>"
                + "<p>[1.04 Gb] скачиваний: 50</p></div></div>";
        String start = "<h1>" + releaseTitle + "</h1><a href='/engine/dlfile.php?id=66'>Баннер</a>"
                + "<div class='b-downloads-wrap'>";
        String end = "</div><div class='fullstory-author-info'></div>";
        result[0] = start + releaseCard.replace("id=44","id=45").replace("Поддержка","Вырезана музыка")
                + releaseCard.replace("id=44","id=46").replace("xbox + servers","clone") + releaseCard + end;
        McpeHub.DownloadFile apk = hub.release(pe,"1.21.99");
        check(apk.url.equals("https://mcpehub.org/engine/dlfile.php?id=44"));
        check(apk.version.equals("1.21.99") && apk.title.contains("xbox + servers"));
        check(apk.size.equals("1.04 Gb"));
        rejected(() -> hub.release(pe,"1.21.9"));
        rejected(() -> hub.release(item,"1.21.99"));
        rejected(() -> hub.resolveApk(file,null));
        result[0] = start + releaseCard.replace("1.21.99","1.21.990") + end;
        rejected(() -> hub.release(pe,"1.21.99"));
        result[0] = start.replace("Полная","Тестовая") + releaseCard + end;
        rejected(() -> hub.release(pe,"1.21.99"));
        result[0] = start + releaseCard.replace("1.21 (","1.2 (") + end;
        rejected(() -> hub.release(pe,"1.21.99"));
        result[0] = start + releaseCard.replace("/engine/","//external.example/engine/") + end;
        rejected(() -> hub.release(pe,"1.21.99"));
        result[0] = start + releaseCard.replace("id=44","id=abc") + releaseCard.replace("xbox + servers","clone") + end;
        rejected(() -> hub.release(pe,"1.21.99"));
        result[0] = start + end + releaseCard;
        rejected(() -> hub.release(pe,"1.21.99"));
        for (String warning : new String[] {"Без музыки","Lite","Клонированная сборка","Читы","Взлом редактора",
                "Оплата отключена, платные предметы бесплатно","Без проверки лицензии","Обход входа"}) {
            result[0] = start + releaseCard.replace("Поддержка",warning) + end;
            rejected(() -> hub.release(pe,"1.21.99"));
        }
        String apkPage = "<title>Скачивание файла " + releaseTitle + "</title>"
                + "<p class='name'>minecraft-1-21-99-xbox-servers.apk</p>"
                + "<a id='count_up' class='btn disabled' href='//mcpehub.org/engine/getfile.php?id=44'>Скачать</a>"
                + "<script>var targettime = 1;</script>";
        result[0] = apkPage;
        McpeHub.DownloadFile resolvedApk = hub.resolveApk(apk, sec -> check(sec == 1));
        check(resolvedApk.name.equals("minecraft-1-21-99-xbox-servers.apk"));
        check(resolvedApk.url.equals("https://mcpehub.org/engine/getfile.php?id=44"));
        result[0] = apkPage.replace("//mcpehub.org/", "//dl1.mcpehub.org/");
        check(hub.resolveApk(apk,sec -> check(sec==1)).url.equals("https://dl1.mcpehub.org/engine/getfile.php?id=44"));
        rejected(() -> hub.resolve(apk,null));
        for (String invalid : new String[] {"minecraft-1-21-990.apk","minecraft-1-21-99-clone.apk",
                "minecraft-1-21-99-xbox-compressed.apk","minecraft-1-21-99.xapk","../minecraft-1-21-99.apk"}) {
            result[0] = apkPage.replace("minecraft-1-21-99-xbox-servers.apk",invalid);
            rejected(() -> hub.resolveApk(apk,null));
        }
        result[0] = apkPage.replace("id=44","id=45");
        rejected(() -> hub.resolveApk(apk,null));
        result[0] = apkPage.replace("Полная","Тестовая");
        rejected(() -> hub.resolveApk(apk,null));
        result[0] = apkPage.replace("var targettime = 1;", "");
        rejected(() -> hub.resolveApk(apk,null));
        String generic = releaseCard.replace("armeabi-v7a и arm64-v8a","мобильных устройств")
                .replace("id=44","id=50");
        String armv7 = generic.replace("id=50","id=51").replace("мобильных устройств","arm7");
        String arm64 = generic.replace("id=50","id=52").replace("xbox + servers","Arm64-v8a+ Xbox+ Servers");
        String x86 = generic.replace("id=50","id=53").replace("xbox + servers","x86 + xbox");
        String x64 = generic.replace("id=50","id=54").replace("xbox + servers","x86_64 + xbox");
        String[] bridge = {"x86_64","arm64-v8a"};
        result[0] = start + generic + releaseCard + x86 + armv7 + arm64 + x64 + end;
        check(hub.release(pe,"1.21.99",bridge).url.endsWith("id=54"));
        check(hub.release(pe,"1.21.99",new String[]{"arm64-v8a","x86_64"}).url.endsWith("id=52"));
        check(hub.release(pe,"1.21.99",new String[]{"x86","arm64-v8a"}).url.endsWith("id=53"));
        check(hub.release(pe,"1.21.99",new String[]{"armeabi-v7a","arm64-v8a"}).url.endsWith("id=51"));
        check(hub.release(pe,"1.21.99").url.endsWith("id=50"));
        result[0] = start + generic + x86 + armv7 + arm64 + end;
        check(hub.release(pe,"1.21.99",bridge).url.endsWith("id=52"));
        result[0] = start + generic + x86 + releaseCard + end;
        check(hub.release(pe,"1.21.99",bridge).url.endsWith("id=44"));
        rejected(() -> hub.release(pe,"1.21.99",new String[]{"x86_64"}));
        result[0] = start + generic + armv7 + x86 + end;
        check(hub.release(pe,"1.21.99",bridge).url.endsWith("id=50"));
        result[0] = start + x86 + end;
        rejected(() -> hub.release(pe,"1.21.99",bridge));
        result[0] = start + x64 + end;
        rejected(() -> hub.release(pe,"1.21.99",new String[]{"x86"}));
        result[0] = start + armv7 + end;
        rejected(() -> hub.release(pe,"1.21.99",bridge));
        result[0] = start + arm64 + end;
        rejected(() -> hub.release(pe,"1.21.99",new String[]{"armeabi-v7a"}));
        result[0] = start + x64.replace("Поддержка","без музыки") + armv7 + end;
        rejected(() -> hub.release(pe,"1.21.99",bridge));
        result[0] = start + x86 + x64 + end;
        McpeHub.DownloadFile selected32 = hub.release(pe,"1.21.99",new String[]{"x86"});
        McpeHub.DownloadFile selected64 = hub.release(pe,"1.21.99",bridge);
        result[0] = apkPage.replace("id=44","id=53").replace("xbox-servers.apk","x86-xbox.apk");
        check(hub.resolveApk(selected32,null).name.endsWith("-x86-xbox.apk"));
        result[0] = apkPage.replace("id=44","id=53").replace("xbox-servers.apk","x86_64-xbox.apk");
        rejected(() -> hub.resolveApk(selected32,null));
        result[0] = apkPage.replace("id=44","id=54").replace("xbox-servers.apk","x86_64-xbox.apk");
        check(hub.resolveApk(selected64,null).name.endsWith("-x86_64-xbox.apk"));
        result[0] = start + generic + end;
        McpeHub.DownloadFile unknown = hub.release(pe,"1.21.99",bridge);
        result[0] = apkPage.replace("id=44","id=50").replace("xbox-servers.apk","x86_64-xbox.apk");
        rejected(() -> hub.resolveApk(unknown,null));
        System.out.println("McpeHub: " + checked + " checks passed");
    }
}
