//! Offscreen rendering of the real Slint UI against an isolated sample library.
pub mod goal;
mod panorama;
pub mod setup;
mod visual;
pub use visual::render as render_visual;
use crate::{
    ChatLine, FriendCard, MainWindow, ModVersionCard,
    core::{config::AppConfig, paths::AppPaths},
};
use slint::platform::{
    Platform, PlatformError, WindowAdapter,
    software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
};
use slint::{ComponentHandle, Model, ModelRc, Rgb8Pixel, SharedPixelBuffer, VecModel};
use std::{path::Path, rc::Rc};
type PreviewEvents=std::sync::Arc<std::sync::Mutex<Vec<Box<dyn FnOnce()+Send>>>>;
static PREVIEW_EVENTS:std::sync::LazyLock<PreviewEvents>=std::sync::LazyLock::new(Default::default);
#[derive(Clone)]struct PreviewProxy(PreviewEvents);
impl slint::platform::EventLoopProxy for PreviewProxy {
    fn quit_event_loop(&self)->Result<(),slint::EventLoopError>{Ok(())}
    fn invoke_from_event_loop(&self,event:Box<dyn FnOnce()+Send>)->Result<(),slint::EventLoopError>{self.0.lock().unwrap().push(event);Ok(())}
}
fn drain_preview(){let events=std::mem::take(&mut *PREVIEW_EVENTS.lock().unwrap());for event in events{event();}}
struct PreviewPlatform {
    window: Rc<MinimalSoftwareWindow>,
}
impl Platform for PreviewPlatform {
    fn new_event_loop_proxy(&self)->Option<Box<dyn slint::platform::EventLoopProxy>>{Some(Box::new(PreviewProxy(PREVIEW_EVENTS.clone())))}
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }
}

pub fn render(output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(output)?;
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(PreviewPlatform {
        window: window.clone(),
    }))?;
    let ui = MainWindow::new()?;
    if std::env::args_os().any(|arg| arg == "--panorama") {
        return panorama::render(&ui, &window, output);
    }
    let root = output.parent().unwrap_or(output).join("preview-data");
    let paths = AppPaths {
        instances: root.join("instances"),
        cache: root.join("cache"),
        objects: root.join("objects"),
        logs: root.join("logs"),
        servers: root.join("servers"),
        runtime: root.join("runtime"),
        cosmetics: root.join("cosmetics"),
        root,
    };
    paths.ensure()?;
    if crate::core::config::load_instances(&paths)?.is_empty(){
        use crate::core::models::{Instance,InstanceSource,LaunchSettings,LoaderKind};
        for (n,(name,mc,loader,art)) in [("ImCraft","1.21.8",LoaderKind::Fabric,"astral-v1.png"),("Механическая экспедиция","1.20.1",LoaderKind::Forge,"workshop-v1.png"),("Новые измерения","1.21.1",LoaderKind::NeoForge,"atlas-v1.png")].into_iter().enumerate(){
            let id=uuid::Uuid::from_u128(1500+n as u128);let game_dir=paths.instances.join(id.to_string()).join("game");std::fs::create_dir_all(game_dir.join("mods"))?;
            let instance=Instance{id,name:name.into(),minecraft_version:mc.into(),loader,loader_version:Some(if n==0{"0.17.3"}else if n==1{"47.4.0"}else{"21.1.248"}.into()),game_dir,icon_path:None,java_path:None,memory_mb:4096,launch:LaunchSettings::default(),source:InstanceSource::Native,mods:vec![]};
            crate::core::config::save_instance(&paths,&instance)?;crate::gallery::set_cover(&paths,&id.to_string(),&Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/scenes").join(art))?;
        }
    }

    let mut config = AppConfig::load_or_create(&paths)?;
    config.appearance.preset = "graphite".into();
    config.appearance.primary = "#A4E3AD".into();
    config.appearance.background = "#111318".into();
    config.appearance.panel = "#1B1F27".into();
    config.appearance.surface = "#15191F".into();
    config.appearance.border = "#303640".into();
    config.appearance.text = "#EDF1F7".into();
    config.appearance.muted = "#939CA9".into();
    crate::apply_config_to_ui(&ui, &config);
    crate::studio::bridge::register(&ui,paths.clone(),std::sync::Arc::new(std::sync::Mutex::new(config.clone())));
    crate::populate_instances(&ui, &paths);
    let id = ui.get_active_instance_id().to_string();
    if !id.is_empty() {
        crate::populate_instance_detail(&ui, &paths, &id);
    }
    ui.set_launch_profile_name("PlayerOne".into());
    ui.set_status_text("Готово. Выбери сборку или продолжи игру.".into());
    ui.set_imlink_enabled(true);
    ui.set_friends(ModelRc::from(Rc::new(VecModel::from(vec![
        FriendCard {
            address: "192.168.1.25".into(),
            nickname: "Alex".into(),
            status: "В мире · можно подключиться".into(),
            detail: "Minecraft 1.21.8".into(),
            joinable: true,
            is_friend: true,
            online: true,
            group_selected: false,
        },
        FriendCard {
            address: "192.168.1.30".into(),
            nickname: "Steve".into(),
            status: "В сети".into(),
            detail: "".into(),
            joinable: false,
            is_friend: true,
            online: true,
            group_selected: false,
        },
    ]))));
    ui.set_friend_selected_address("192.168.1.25".into());
    ui.set_friend_selected_name("Alex".into());
    ui.set_friend_selected_is_friend(true);
    ui.set_friend_selected_joinable(true);
    ui.set_friend_selected_pack("Новые горизонты".into());
    ui.set_friend_selected_minecraft("1.21.8".into());
    ui.set_friend_selected_loader("Fabric".into());
    ui.set_friend_selected_status("Играет · открытая LAN-сессия".into());
    ui.set_chat_lines(ModelRc::from(Rc::new(VecModel::from(vec![
        ChatLine {
            author: "Alex".into(),
            text: "Мир открыт, заходи! Сборкой тоже поделился.".into(),
            outgoing: false,
        },
        ChatLine {
            author: "Вы · Доставлено 1/1".into(),
            text: "Сейчас получу сборку и подключусь.".into(),
            outgoing: true,
        },
    ]))));
    let scene = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/library-landscape.svg");
    let scene = crate::load_image_or_default(Some(&scene));
    let old = ui.get_instances();
    let mut builds = (0..old.row_count())
        .filter_map(|n| old.row_data(n))
        .collect::<Vec<_>>();
    let card_scene = crate::load_image_or_default(Some(&Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/library-card.svg")));
    for item in &mut builds {
        item.cover = card_scene.clone();
    }
    ui.set_instances(ModelRc::from(Rc::new(VecModel::from(builds))));
    ui.set_active_instance_cover(scene.clone());
    ui.set_screenshots(ModelRc::from(Rc::new(VecModel::from(
        (0..7)
            .map(|i| crate::ScreenshotCard {
                title: format!("Демонстрационный кадр {}.png", i + 1).into(),
                instance_name: if i % 2 == 0 {
                    "Новые горизонты"
                } else {
                    "Приключения с друзьями"
                }
                .into(),
                instance_id: id.clone().into(),
                detail: format!("07.11.2026 · {} МБ", i + 2).into(),
                path: "preview.png".into(),
                preview: scene.clone(),
                favorite: i % 3 == 0,
            })
            .collect::<Vec<_>>(),
    ))));
    ui.set_gallery_instances(ModelRc::from(Rc::new(VecModel::from(vec![
        "Все сборки".into(),
        "Новые горизонты".into(),
        "Приключения с друзьями".into(),
    ]))));
    ui.set_gallery_summary("7 кадров".into());
    ui.set_normal_servers(ModelRc::from(Rc::new(VecModel::from(vec![
        crate::NormalServerCard {
            id: "preview-local".into(),
            name: "Наш уютный сервер".into(),
            meta: "Fabric · Minecraft 1.21.8 · :25565".into(),
            external: false,
            instance_name: "Новые горизонты".into(),
        },
        crate::NormalServerCard {
            id: "preview-external".into(),
            name: "Сервер друзей".into(),
            meta: "play.example.org:25565".into(),
            external: true,
            instance_name: "Приключения с друзьями".into(),
        },
    ]))));
    ui.set_normal_selected_name("Наш уютный сервер".into());
    ui.set_normal_selected_meta("Fabric · Minecraft 1.21.8 · порт 25565".into());
    ui.set_normal_selected_instance(id.clone().into());
    ui.set_normal_selected_instance_name("Новые горизонты".into());
    ui.set_normal_instance_choices(ModelRc::from(Rc::new(VecModel::from(vec![
        "Без привязки".into(),
        "Новые горизонты".into(),
    ]))));
    ui.set_normal_stage("Сервер остановлен. Готов к запуску.".into());
    ui.set_normal_console("[Server thread/INFO]: Done (2.41s)! For help, type help\n[Server thread/INFO]: Saving players\n[Server thread/INFO]: All dimensions are saved".into());
    ui.set_diagnostic_instance_id(id.clone().into());
    ui.set_diagnostic_title("Mixin-конфликт · приоритет высокий".into());
    ui.set_diagnostic_detail("Minecraft завершился с кодом 1.\n\nMixin apply failed example.mixins.json\n\nМод Example Addon обращается к несовместимой версии API. В журнале он указан как источник ошибки.\n\nЭто вероятная причина; проверь совместимость версий мода и загрузчика.".into());
    ui.set_diagnostic_action("Можно временно отключить Example Addon и повторить запуск. Сам JAR останется в сборке. Если другой мод требует этот аддон, включи его обратно и подбери совместимую версию.".into());
    ui.set_diagnostic_mods(ModelRc::from(Rc::new(VecModel::from(vec![
        crate::DiagnosticModCard {
            file_name: "example-addon.jar".into(),
            name: "Example Addon".into(),
            evidence: "Mixin apply failed example.mixins.json".into(),
            selected: true,
        },
    ]))));
    ui.set_diagnostic_selected_count(1);
    ui.set_import_selected_count(2);
    ui.set_import_scan_status("Найдено источников: 4. Для другого диска выбери папку — формат определится автоматически.".into());
    ui.set_import_read_status("Найдено сборок: 2. Minecraft и версия загрузчика показаны перед копированием.".into());
    ui.set_launchers(ModelRc::from(Rc::new(VecModel::from(vec![
        crate::LauncherCard{name:"TLauncher".into(),path:"Папка сборок TLauncher".into(),detail:"2 папки · формат tlauncher".into(),kind:"tlauncher".into()},
        crate::LauncherCard{name:"GDLauncher".into(),path:"GDLauncher/instances".into(),detail:"4 папки · формат gdlauncher".into(),kind:"gdlauncher".into()},
        crate::LauncherCard{name:"FTB App".into(),path:"FTBA/instances".into(),detail:"3 папки · формат ftb".into(),kind:"ftb".into()},
        crate::LauncherCard{name:"Freesm Launcher".into(),path:"Freesm/instances".into(),detail:"2 папки · формат multimc".into(),kind:"multimc".into()},
    ]))));
    ui.set_import_source_name("TLauncher".into());
    ui.set_import_source_path("Папка сборок TLauncher".into());
    ui.set_import_items(ModelRc::from(Rc::new(VecModel::from(vec![
        crate::ImportInstanceCard {
            key: "perfect-world".into(),
            title: "PerfectWorld".into(),
            meta: "Minecraft 1.21.1 · NeoForge 21.1.248".into(),
            path: "versions/PerfectWorld".into(),
            selected: true,
            minecraft: "1.21.1".into(),
            loader: "NeoForge".into(),
            loader_version: "21.1.248".into(),
        },
    ]))));
    ui.set_installed_mods(ModelRc::from(Rc::new(VecModel::from((0..6).map(|i|crate::InstalledModCard{
        file_name:format!("example-mod-neoforge-1.21.1-{i}.jar").into(),disabled:i==4,
        title:["Particles · NeoForge 1.21.1","Aeroworks · большой набор механизмов","Aether · новые измерения","Anvil Core · библиотека","Apotheosis · отключён","Attributes · дополнительный мод"][i].into(),
        version:"Версия 1.2.0".into(),meta:"Клиент и сервер · мод сборки".into(),project_id:"".into(),pending:false,icon:slint::Image::default()
    }).collect::<Vec<_>>()))));
    ui.set_imcraft_instance_choices(ModelRc::from(Rc::new(VecModel::from(vec!["ImCraft · 1.21.8 · Fabric".into()]))));
    ui.set_imcraft_selected_label("ImCraft · 1.21.8 · Fabric".into());ui.set_imcraft_selected_id(id.clone().into());
    ui.set_imcraft_build_info("Minecraft 1.21.8 · Fabric 0.17.3 · готова к подключению".into());
    ui.set_imcraft_trust_info("Доступен ImTrust 0.6.0. Версия для Fabric подбирается с imcraft.ru.".into());
    ui.set_imcraft_target("Fabric · Minecraft 1.21.8".into());ui.set_imcraft_checking(false);ui.set_imcraft_compatible(true);ui.set_imcraft_can_install(true);ui.set_imcraft_status("Адрес и описание сервера взяты с официального сайта ImCraft.".into());
    ui.show()?;
    for (name, page, section) in [
        ("library", 0, 0),
        ("imcraft",16,0),
        ("settings-appearance", 6, 0),
        ("settings-network", 6, 2),
        ("friends", 5, 0),
        ("instance", 1, 0),
        ("gallery", 11, 0),
        ("servers", 12, 0),
        ("server", 13, 0),
        ("performance", 6, 5),
        ("import", 3, 0),
    ] {
        ui.set_page(page);
        ui.set_settings_section(section);
        if page == 6 && section == 5 {
            crate::enhancements::set_performance_ui(&ui, &config.game, true);
        }
        settle_menus(&ui);
        window.set_size(slint::PhysicalSize::new(1440, 860));
        let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(1440, 860);
        window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(buffer.make_mut_slice(), 1440);
        });
        image::save_buffer(
            output.join(format!("{name}.png")),
            buffer.as_bytes(),
            1440,
            860,
            image::ColorType::Rgb8,
        )?;
    }
    ui.set_page(3);
    snapshot(&ui,&window,output,"import-small",1100,680)?;
    let import_items=ui.get_import_items();
    ui.set_import_reading(true);ui.set_import_items(ModelRc::default());
    snapshot(&ui,&window,output,"import-loading",1440,860)?;
    ui.set_import_reading(false);ui.set_import_items(import_items);
    ui.set_page(1);
    ui.set_instance_section(5);
    ui.set_crash_open(true);
    snapshot(&ui, &window, output, "crash", 1440, 860)?;
    ui.set_crash_open(false);
    ui.set_normal_wizard_name("Новый мир с друзьями".into());
    ui.set_normal_wizard_kernel("Fabric".into());
    ui.set_normal_wizard_instance("Новые горизонты".into());
    ui.set_normal_wizard_open(true);
    snapshot(&ui, &window, output, "server-wizard", 1440, 860)?;
    ui.set_normal_wizard_open(false);
    ui.set_page(1);
    ui.set_instance_section(4);
    ui.set_launch_use_defaults(false);
    snapshot(&ui, &window, output, "instance-launch", 1440, 860)?;
    ui.set_instance_section(0);
    let catalog_cache = output
        .parent()
        .unwrap_or(output)
        .join("catalog-probe-beta2/data/cosmetics/catalog-cache/laby");
    let skin_cards = std::fs::read_dir(catalog_cache)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with("-front.png"))
        })
        .take(12)
        .enumerate()
        .map(|(i, p)| crate::CosmeticCatalogCard {
            id: format!("preview-{i}").into(),
            name: if i % 2 == 0 {
                "Cat · Hoodie"
            } else {
                "Cute · Classic"
            }
            .into(),
            detail: "Alex / Steve · каталог Laby".into(),
            remote_url: "".into(),
            model: "wide".into(),
            preview: crate::load_image_or_default(Some(&p)),
        })
        .collect::<Vec<_>>();
    ui.set_profile_catalog_items(ModelRc::from(Rc::new(VecModel::from(skin_cards))));
    ui.set_profile_panel(1);
    ui.set_profile_catalog_summary("Скины загружены · продолжение при прокрутке".into());
    ui.set_page(10);
    snapshot(&ui, &window, output, "skin-catalog", 1440, 860)?;
    snapshot(&ui, &window, output, "skin-catalog-small", 1100, 680)?;
    ui.set_project_detail_open(true);
    ui.set_project_detail_title("Xaero’s Minimap".into());
    let document=r#"# Карта твоего мира

<p>Описание поддерживает <strong>выделение</strong>, <em>курсив</em> и [ссылки](https://modrinth.com/mod/xaeros-minimap).</p>

<img src="https://example.org/map.png" alt="Иллюстрация карты" />

### Возможности
- Мини-карта и точки маршрута
- Поддержка **Forge**, **NeoForge** и **Fabric**
- Настраиваемый интерфейс

> Зависимости проверяются перед установкой выбранной версии.

| Minecraft | Загрузчик |
|---|---|
|1.21.1|NeoForge|
|1.20.1|Forge|

```text
config/example.toml
show_waypoints = true
```
"#;
    let raw_blocks=crate::markup::parse(document);let mut blocks=crate::markup::model(&raw_blocks).iter().collect::<Vec<_>>();
    for block in &mut blocks{if block.kind==3{block.picture=card_scene.clone();}}
    ui.set_project_detail_description(document.into());ui.set_project_body_blocks(ModelRc::from(Rc::new(VecModel::from(blocks))));
    ui.set_project_detail_kind("mod".into());ui.set_project_build_label("PerfectWorld · Minecraft 1.21.1 · NeoForge".into());
    ui.set_project_detail_status("Выбери версию · обязательные зависимости установятся автоматически".into());
    ui.set_project_versions(ModelRc::from(Rc::new(VecModel::from((0..7).map(|i|ModVersionCard{
        id:format!("sample-{i}").into(),name:format!("Xaero’s Minimap 26.{}",6-i).into(),number:format!("26.{}",6-i).into(),
        meta:if i%3==2{"1.20.1"}else{"1.21.1"}.into(),notes:"## Исправления\n\n- Улучшена мини-карта\n- Исправлены **метки**\n\n<p>Подробности доступны по <a href=\"https://modrinth.com\">ссылке</a>.</p>".into(),
        compatible:i%3!=2,channel:if i==1{"beta"}else if i==4{"alpha"}else{"release"}.into(),date:format!("2026-10-{:02}",25-i).into(),published:format!("2026-10-{:02}T12:00:00Z",25-i).into(),loaders:if i%3==2{"Forge"}else{"NeoForge"}.into(),
        filename:format!("Xaeros_Minimap_26.{}_NeoForge_1.21.1.jar",6-i).into(),size:"2.8 МБ".into(),latest:i==0
    }).collect::<Vec<_>>()))));ui.set_project_version_total(7);ui.set_project_show_all(true);
    ui.set_project_detail_tab(0);snapshot(&ui,&window,output,"mod-details",1440,900)?;snapshot(&ui,&window,output,"mod-details-small",1100,680)?;
    ui.set_project_detail_tab(1);snapshot(&ui,&window,output,"mod-versions",1440,900)?;snapshot(&ui,&window,output,"mod-versions-small",1100,680)?;snapshot(&ui,&window,output,"mod-versions-tall",1440,1280)?;
    let notes=ui.get_project_versions().row_data(0).unwrap().notes;ui.set_project_version_notes(notes.clone());ui.set_project_notes_title("Xaero’s Minimap 26.6".into());ui.set_project_notes_blocks(crate::markup::model(&crate::markup::parse(notes.as_str())));
    snapshot(&ui,&window,output,"mod-changelog",1440,860)?;snapshot(&ui,&window,output,"mod-changelog-small",1100,680)?;
    ui.set_project_version_notes("".into());
    ui.set_project_detail_kind("modpack".into());ui.set_project_detail_title("Мир приключений".into());ui.set_project_detail_tab(2);
    ui.set_project_pack_version("exact-release".into());ui.set_project_pack_title("Мир приключений · выпуск 4.2.0".into());ui.set_project_pack_ready(true);
    ui.set_project_pack_summary("Minecraft 1.21.8 · Fabric 0.17.3\n178 модов · 2 ресурспака · 1 шейдер · 1 мир\nТочные версии определяются по контрольным суммам файлов. Встроенные миры сейчас не скачиваются.".into());
    ui.set_project_detail_status("Выбран конкретный выпуск · установка создаст отдельную сборку".into());ui.set_project_build_label("Новая сборка · Minecraft 1.21.8 · Fabric".into());
    ui.set_project_pack_rows(ModelRc::from(Rc::new(VecModel::from(vec![
        crate::PackPreviewRow{kind:"mod".into(),title:"Sodium".into(),path:"mods/sodium-fabric.jar".into(),detail:"Версия 0.6.13 · Fabric".into()},
        crate::PackPreviewRow{kind:"mod".into(),title:"Fabric API".into(),path:"mods/fabric-api.jar".into(),detail:"Версия 0.134.0+1.21.8 · Fabric".into()},
        crate::PackPreviewRow{kind:"resourcepack".into(),title:"Текстуры сборки".into(),path:"resourcepacks/adventure.zip".into(),detail:"Встроенный файл".into()},
        crate::PackPreviewRow{kind:"shader".into(),title:"Complementary".into(),path:"shaderpacks/complementary.zip".into(),detail:"Версия r5.5 · встроенный шейдер".into()},
        crate::PackPreviewRow{kind:"world".into(),title:"Стартовый мир".into(),path:"saves/Adventure".into(),detail:"Встроенный мир · установится вместе со сборкой".into()},
    ]))));
    snapshot(&ui,&window,output,"online-pack-preview",1440,900)?;snapshot(&ui,&window,output,"online-pack-preview-small",1100,680)?;
    ui.set_project_detail_open(false);ui.set_page(16);snapshot(&ui,&window,output,"imcraft-small",1100,680)?;
    ui.set_download_active(true);ui.set_download_label("Загрузка выбранной версии".into());snapshot(&ui,&window,output,"downloads-active",1440,860)?;ui.set_download_active(false);

    ui.set_page(6);ui.set_settings_section(5);ui.set_gc_collector("g1".into());ui.set_gc_pause(120);ui.set_gc_parallel_threads(4);ui.set_gc_concurrent_threads(2);ui.set_gc_dedup(true);ui.set_gc_custom_enabled(true);ui.set_gc_custom_args("-XX:InitiatingHeapOccupancyPercent=30".into());
    settle_menus(&ui);ui.set_settings_scroll_y(-880.0);snapshot(&ui,&window,output,"gc-settings",1440,1100)?;snapshot(&ui,&window,output,"gc-settings-small",1100,800)?;ui.set_settings_scroll_y(0.0);
    for (name, page, section) in [
        ("library-small", 0, 0),
        ("settings-small", 6, 0),
        ("settings-network-small", 6, 2),
        ("friends-small", 5, 0),
        ("instance-small", 1, 0),
        ("gallery-small", 11, 0),
        ("servers-small", 12, 0),
        ("server-small", 13, 0),
        ("performance-small", 6, 5),
    ] {
        ui.set_page(page);
        ui.set_settings_section(section);
        settle_menus(&ui);
        window.set_size(slint::PhysicalSize::new(1100, 680));
        let mut small = SharedPixelBuffer::<Rgb8Pixel>::new(1100, 680);
        window.request_redraw();
        window.draw_if_needed(|r| {
            r.render(small.make_mut_slice(), 1100);
        });
        image::save_buffer(
            output.join(format!("{name}.png")),
            small.as_bytes(),
            1100,
            680,
            image::ColorType::Rgb8,
        )?;
    }
    ui.set_page(1);
    ui.set_instance_section(5);
    ui.set_crash_open(true);
    snapshot(&ui, &window, output, "crash-small", 1100, 680)?;
    ui.set_crash_open(false);
    ui.set_normal_wizard_open(true);
    snapshot(&ui, &window, output, "server-wizard-small", 1100, 680)?;
    ui.set_normal_wizard_open(false);
    ui.set_page(1);
    ui.set_instance_section(4);
    ui.set_launch_use_defaults(true);
    snapshot(&ui, &window, output, "instance-launch-small", 1100, 680)?;
    ui.set_page(0);
    ui.set_instance_delete_name("PerfectWorld".into());
    ui.set_instance_delete_stage(1);
    snapshot(&ui, &window, output, "delete-confirmation-small", 1100, 680)?;
    snapshot(&ui, &window, output, "delete-confirmation", 1440, 860)?;
    ui.set_instance_delete_stage(0);
    ui.set_page(0);
    snapshot(&ui,&window,output,"library-wide",2560,1440)?;
    ui.set_page(1);ui.set_instance_section(0);
    snapshot(&ui,&window,output,"mod-actions",1100,800)?;
    ui.set_instance_loading_title("PerfectWorld".into());ui.set_instance_loading_stage("Проверяем моды и готовим иконки…".into());ui.set_instance_loading(true);
    snapshot(&ui,&window,output,"instance-loading",1100,680)?;
    ui.set_instance_loading(false);ui.set_instance_open_error("Папка сборки временно недоступна. Проверь подключение диска и повтори открытие.".into());
    snapshot(&ui,&window,output,"instance-open-error",1100,680)?;
    ui.set_instance_open_error("".into());
    ui.set_page(10);ui.set_profile_panel(1);
    snapshot(&ui,&window,output,"skin-catalog-tall",1440,1000)?;
    if let Some(skin)=ui.get_profile_catalog_items().row_data(0){
        ui.set_selected_skin(skin);ui.set_skin_preview_open(true);
        snapshot(&ui,&window,output,"skin-fullscreen",1440,860)?;
        snapshot(&ui,&window,output,"skin-fullscreen-small",1100,680)?;
        ui.set_skin_preview_open(false);
    }
    ui.set_page(0);
    snapshot(&ui,&window,output,"profile-button",1440,860)?;
    window.dispatch_event(slint::platform::WindowEvent::PointerPressed{position:slint::LogicalPosition::new(95.0,820.0),button:slint::platform::PointerEventButton::Left});
    snapshot(&ui,&window,output,"profile-button-pressed",1440,860)?;
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased{position:slint::LogicalPosition::new(95.0,820.0),button:slint::platform::PointerEventButton::Left});
    ui.set_page(0);
    window.set_size(slint::PhysicalSize::new(1100, 680));
    settle_menus(&ui);
    ui.set_page(6);
    let frames = output.join("navigation-frames");
    std::fs::create_dir_all(&frames)?;
    for frame in 0..26 {
        slint::platform::update_timers_and_animations();
        let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(1100, 680);
        window.request_redraw();
        window.draw_if_needed(|r| { r.render(buffer.make_mut_slice(), 1100); });
        image::save_buffer(frames.join(format!("{frame:02}.png")), buffer.as_bytes(),1100,680,image::ColorType::Rgb8)?;
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    ui.set_page(5);ui.set_friend_connect_status("Radmin / Tailscale · приглашение отправлено, ждём подтверждения".into());ui.set_friend_ip_input("100.90.80.70".into());
    snapshot(&ui,&window,output,"friends-vpn",1440,860)?;snapshot(&ui,&window,output,"friends-vpn-small",1100,680)?;
    ui.set_page(0);ui.set_instance_more_id(id.clone().into());ui.set_instance_more_name("ImCraft".into());
    ui.set_instance_more_cover(crate::load_image_or_default(Some(&Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/scenes/astral-v1.png"))));
    ui.set_instance_more_open(true);snapshot(&ui,&window,output,"instance-actions",1440,860)?;snapshot(&ui,&window,output,"instance-actions-small",1100,680)?;ui.set_instance_more_open(false);
    let demo_files=vec![
        ("mods/sodium-fabric-0.7.3+mc1.21.8.jar","online","0.7.3+mc1.21.8","1.4 MB"),
        ("mods/lithium-fabric-0.18.1+mc1.21.8.jar","online","0.18.1+mc1.21.8","825 KB"),
        ("mods/imtrust-client-fabric.jar","offline","", "224 KB"),
        ("resourcepacks/ImCraft-World.zip","offline","","8.6 MB"),
        ("shaderpacks/ComplementaryReimagined.zip","online","r5.6.1","1.3 MB"),
        ("config/gameplay.toml","offline","","4 KB"),
        ("config/sodium-options.json","offline","","2 KB")];
    let mut sorted=demo_files.clone();sorted.sort_by_key(|(_,origin,_,_)|*origin!="online");
    let rows=sorted.iter().enumerate().map(|(index,(path,origin,version,size))|crate::PackContentRow{
        title:if path.contains("sodium"){ "Sodium" }else if path.contains("lithium"){"Lithium"}else if path.contains("Complementary"){"Complementary Reimagined"}else{*path}.into(),
        section:if index==0{"Modrinth"}else if index==3{"custom"}else{""}.into(),
        icon:if *origin=="online"{let slug=if path.contains("sodium"){"sodium"}else if path.contains("lithium"){"lithium"}else{"complementary-reimagined"};crate::load_image_or_default(Some(&output.parent().unwrap_or(output).join("demo-icons").join(format!("{slug}.png"))))}else{Default::default()},
        path:(*path).into(),origin:(*origin).into(),version:(*version).into(),size:(*size).into()}).collect::<Vec<_>>();
    ui.set_pack_content_rows(ModelRc::new(VecModel::from(rows.clone())));ui.set_pack_dialog_name("ImCraft".into());ui.set_pack_dialog_version("Minecraft 1.21.8 · Fabric 0.18.1".into());
    ui.set_pack_online_count(3);ui.set_pack_offline_count(4);ui.set_pack_dialog_open(true);ui.set_pack_dialog_mode("export".into());ui.set_pack_dialog_ready(true);ui.set_pack_extra_count(0);
    ui.set_pack_dialog_summary("Точные версии и SHA-512. Аккаунты, миры и личные данные исключены.".into());
    ui.set_pack_dialog_status("Один файл .impack: точные загрузки из Modrinth и вложенные офлайн-файлы.".into());
    snapshot(&ui,&window,output,"pack-share",1440,860)?;snapshot(&ui,&window,output,"pack-share-small",1100,680)?;
    ui.set_pack_dialog_mode("import".into());ui.set_pack_extra_path("Downloads/ImCraft.impack".into());ui.set_pack_dialog_status("Проверь состав. Будет создана новая сборка; существующие сборки сохранятся.".into());snapshot(&ui,&window,output,"pack-import",1440,860)?;snapshot(&ui,&window,output,"pack-import-small",1100,680)?;
    ui.set_pending_social_count(1);ui.set_incoming_social_visible(true);ui.set_incoming_social_id("preview-request".into());ui.set_incoming_social_kind("friend_request".into());ui.set_incoming_social_sender("Alex".into());ui.set_incoming_social_address("100.90.80.70".into());ui.set_incoming_social_detail("Minecraft 1.21.1 · NeoForge".into());
    snapshot(&ui,&window,output,"incoming-over-dialog-small",1100,680)?;ui.set_incoming_social_visible(false);ui.set_pack_dialog_open(false);ui.set_page(5);ui.set_friend_connect_status("Приглашение сохранено у получателя. Ждём принятия в разделе «Запросы».".into());snapshot(&ui,&window,output,"friends-inbox-small",1100,680)?;
    ui.set_incoming_social_visible(false);ui.set_pack_dialog_open(false);ui.set_page(5);
    ui.set_exchange_rows(ModelRc::new(VecModel::from(rows)));ui.set_exchange_open(true);ui.set_exchange_mode("send".into());
    ui.set_exchange_title("ImCraft".into());ui.set_exchange_subtitle("Minecraft 1.21.8 · Fabric 0.18.1 · 7 файлов".into());ui.set_exchange_friend("192.168.1.25".into());
    ui.set_exchange_status("Файлы из Modrinth загрузятся отдельно. По LAN передадим только остальное.".into());snapshot(&ui,&window,output,"lan-send",1440,860)?;snapshot(&ui,&window,output,"lan-send-small",1100,680)?;
    ui.set_exchange_mode("receive".into());ui.set_exchange_subtitle("Alex · LAN · 8.9 MB".into());ui.set_exchange_status("Alex предлагает сборку. Проверь состав и разреши импорт.".into());snapshot(&ui,&window,output,"lan-receive",1440,860)?;
    ui.set_exchange_busy(true);ui.set_exchange_progress(0.64);ui.set_exchange_status("5.7 MB / 8.9 MB · получаем файлы от Alex".into());snapshot(&ui,&window,output,"lan-progress",1440,860)?;ui.set_exchange_busy(false);ui.set_exchange_open(false);
    ui.global::<crate::Studio>().invoke_command("free".into(),"on".into());
    ui.set_page(14);ui.global::<crate::Studio>().set_tab(0);
    snapshot(&ui,&window,output,"atelier",1440,860)?;snapshot(&ui,&window,output,"atelier-small",1100,680)?;
    for variant in 0..6{ui.global::<crate::Studio>().set_library(variant);ui.global::<crate::Studio>().set_cards(if variant>3{0}else{variant});ui.set_page(0);snapshot(&ui,&window,output,&format!("library-variant-{variant}"),1440,860)?;}
    ui.global::<crate::Studio>().set_library(0);ui.global::<crate::Studio>().set_cards(0);
    ui.set_page(14);ui.global::<crate::Studio>().set_tab(1);
    for game in 0..5{ui.global::<crate::Studio>().invoke_command("select-game".into(),game.to_string().into());if game==4{ui.global::<crate::Studio>().invoke_command("play".into(),"".into());}snapshot(&ui,&window,output,&format!("arcade-{game}"),1100,680)?;}
    ui.global::<crate::Studio>().set_tab(4);snapshot(&ui,&window,output,"studio-settings",1100,680)?;
    ui.set_page(15);crate::studio::bridge::preview_document(&ui,&paths)?;snapshot(&ui,&window,output,"skin-editor",1440,860)?;snapshot(&ui,&window,output,"skin-editor-small",1100,680)?;
    for menu in 1..3{ui.global::<crate::Studio>().set_menu(menu);ui.set_page(1);ui.set_instance_section(0);ui.set_journal_catalog(false);snapshot(&ui,&window,output,&format!("workspace-variant-{menu}"),1440,860)?;}
    ui.global::<crate::Studio>().set_menu(0);
    ui.set_profile_model_preview(ui.global::<crate::SkinStudio>().get_preview());ui.set_page(10);ui.set_profile_panel(0);
    for profile in 1..4{ui.global::<crate::Studio>().set_profile(profile);snapshot(&ui,&window,output,&format!("profile-variant-{profile}"),1100,680)?;}
    ui.global::<crate::Studio>().set_profile(0);ui.set_page(1);ui.global::<crate::Doctor>().set_open(true);snapshot(&ui,&window,output,"conflict-doctor",1100,680)?;ui.global::<crate::Doctor>().set_open(false);
    ui.set_page(12);
    ui.set_server_hub_filter(1);snapshot(&ui,&window,output,"servers-local",1100,680)?;
    ui.set_server_hub_filter(2);snapshot(&ui,&window,output,"servers-external",1100,680)?;
    ui.set_server_hub_filter(0);
    let profile=crate::cosmetics::ensure_primary_profile(&paths,"PlayerOne")?;
    crate::onboarding::register(&ui,&profile,&paths,&std::sync::Arc::new(std::sync::Mutex::new(config.clone())),&std::sync::Arc::new(std::sync::Mutex::new(crate::imlink::Presence::default())))?;
    ui.set_setup_open(true);ui.set_setup_step(2);ui.set_setup_preset(4);ui.set_setup_memory(8192);ui.set_setup_render(18);ui.set_setup_simulation(8);ui.set_setup_fps(120);
    snapshot(&ui,&window,output,"setup-custom",1440,860)?;snapshot(&ui,&window,output,"setup-custom-small",1100,680)?;ui.set_setup_open(false);
    ui.set_page(0);
    config.appearance.background = "#EDF1F7".into();
    config.appearance.panel = "#FFFFFF".into();
    config.appearance.surface = "#E4EAF2".into();
    config.appearance.text = "#172535".into();
    config.appearance.muted = "#536477".into();
    config.appearance.border = "#C5CFDA".into();
    crate::apply_config_to_ui(&ui,&config);
    ui.set_page(0);
    snapshot(&ui, &window, output, "library-light", 1440, 860)?;
    Ok(())
}

fn settle_menus(ui: &MainWindow) {
    for _ in 0..7 {
        drain_preview();
        slint::platform::update_timers_and_animations();
        let _ = (ui.get_navigation_reveal(),ui.get_workspace_reveal(),ui.get_settings_reveal(),ui.get_loading_reveal());
        std::thread::sleep(std::time::Duration::from_millis(70));
    }
    slint::platform::update_timers_and_animations();
}

pub(crate) fn snapshot(
    _ui: &MainWindow,
    window: &Rc<MinimalSoftwareWindow>,
    output: &Path,
    name: &str,
    width: u32,
    height: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    window.set_size(slint::PhysicalSize::new(width, height));
    // Instantiate conditional dialogs before waiting for their entrance animation.
    let mut warm=SharedPixelBuffer::<Rgb8Pixel>::new(width,height);
    window.request_redraw();window.draw_if_needed(|r|{r.render(warm.make_mut_slice(),width as usize);});
    settle_menus(_ui);
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
    window.request_redraw();
    window.draw_if_needed(|r| {
        r.render(buffer.make_mut_slice(), width as usize);
    });
    image::save_buffer(
        output.join(format!("{name}.png")),
        buffer.as_bytes(),
        width,
        height,
        image::ColorType::Rgb8,
    )?;
    Ok(())
}
pub fn probe_catalog(output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(output)?;
    let root = output.join("data");
    let paths = AppPaths {
        instances: root.join("instances"),
        cache: root.join("cache"),
        objects: root.join("objects"),
        logs: root.join("logs"),
        servers: root.join("servers"),
        runtime: root.join("runtime"),
        cosmetics: root.join("cosmetics"),
        root,
    };
    paths.ensure()?;
    let first =
        crate::cosmetics::catalog::fetch_skin_catalog_page(&paths, "", "best", 0, 4, "all")?;
    let next = crate::cosmetics::catalog::fetch_skin_catalog_page(
        &paths,
        "",
        "best",
        first.next_offset,
        4,
        "all",
    )?;
    let cats =
        crate::cosmetics::catalog::fetch_skin_catalog_page(&paths, "Cat", "best", 0, 6, "slim")?;
    if first.items.is_empty() || next.items.is_empty() || cats.items.is_empty() {
        return Err("Проверка Laby: пустая страница".into());
    }
    if first
        .items
        .iter()
        .any(|a| next.items.iter().any(|b| a.id == b.id))
    {
        return Err("Повторение первой страницы".into());
    }
    for item in first
        .items
        .iter()
        .chain(next.items.iter())
        .chain(cats.items.iter())
    {
        if !item.preview_path.is_file() {
            return Err("Превью не загружено".into());
        }
    }
    let skin = &cats.items[0];
    let (hash, _) =
        crate::cosmetics::catalog::apply_skin_catalog_item(&paths, &skin.remote_url, &skin.model)?;
    let report = serde_json::json!({"source":"https://laby.net","first_page":first.items.len(),"second_page":next.items.len(),"first_cursor":first.next_offset,"second_cursor":next.next_offset,"distinct_pages":true,"cat_slim_results":cats.items.len(),"all_cat_results_slim":cats.items.iter().all(|s|s.model=="slim"),"raw_skin_imported":hash,"previews_ready":true});
    std::fs::write(
        output.join("result.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    Ok(())
}

pub fn probe_import(source: &Path, output: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use crate::{
        core::config::load_instances,
        import::{
            discovery::LauncherKind,
            parsers::enumerate_instances,
            transfer::{ImportMode, import_instance},
        },
    };
    std::fs::create_dir_all(output)?;
    let original = std::fs::read(source)?;
    let input = output.join("input");
    let pack = input.join("versions/PerfectWorld");
    std::fs::create_dir_all(pack.join("config"))?;
    std::fs::write(pack.join("PerfectWorld.json"), &original)?;
    let root = output.join("data");
    let paths = AppPaths {
        instances: root.join("instances"),
        cache: root.join("cache"),
        objects: root.join("objects"),
        logs: root.join("logs"),
        servers: root.join("servers"),
        runtime: root.join("runtime"),
        cosmetics: root.join("cosmetics"),
        root,
    };
    paths.ensure()?;
    let found = enumerate_instances(&LauncherKind::TLauncher, &input)?;
    let candidate = found
        .iter()
        .find(|i| i.name == "PerfectWorld")
        .ok_or("PerfectWorld не найден")?;
    let imported = import_instance(&paths, candidate, ImportMode::Copy)?;
    if imported.minecraft_version != "1.21.1"
        || imported.loader != crate::core::models::LoaderKind::NeoForge
        || imported.loader_version.as_deref() != Some("21.1.248")
    {
        return Err("Параметры PerfectWorld определены неверно".into());
    }
    let client = crate::network::build_client(
        "ImLauncher/0.2.0-beta.2 (import verification)",
        std::time::Duration::from_secs(15),
        std::time::Duration::from_secs(45),
    )?;
    let manifest: serde_json::Value = client
        .get("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json")
        .send()?
        .error_for_status()?
        .json()?;
    let mc_verified = manifest["versions"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|v| v["id"].as_str() == Some(&imported.minecraft_version))
    });
    let installer=client.head("https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.248/neoforge-21.1.248-installer.jar").send()?.error_for_status()?;
    let report = serde_json::json!({"name":imported.name,"minecraft":imported.minecraft_version,"loader":imported.loader.label(),"loader_version":imported.loader_version,"java_major":crate::runtime::java::recommended_major_for_minecraft(&imported.minecraft_version),"minecraft_in_official_manifest":mc_verified,"official_loader_installer_http":installer.status().as_u16(),"persisted":load_instances(&paths)?.iter().any(|i|i.id==imported.id),"source_unchanged":std::fs::read(source)?==original,"actual_game_started":false});
    std::fs::write(
        output.join("result.json"),
        serde_json::to_vec_pretty(&report)?,
    )?;
    Ok(())
}
