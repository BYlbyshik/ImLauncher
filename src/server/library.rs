use crate::{
    MainWindow, NormalServerCard,
    core::{
        config::load_instances,
        models::{Instance, InstanceSource, LaunchSettings, LoaderKind},
        paths::AppPaths,
    },
    server::{
        builder::{self, ServerSettings},
        installer::ServerLaunchSpec,
        manager::ManagedServer,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub external: bool,
    pub address: String,
    pub instance_id: String,
    pub minecraft: String,
    pub kernel: String,
    pub loader_version: String,
    pub custom_jar: String,
    pub settings: ServerSettings,
    pub level_name: String,
    pub seed: String,
    pub hardcore: bool,
    pub allow_flight: bool,
}
impl Default for Record {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: crate::locale::tr("Новый сервер").into(),
            external: false,
            address: String::new(),
            instance_id: String::new(),
            minecraft: "1.21.1".into(),
            kernel: "Vanilla".into(),
            loader_version: String::new(),
            custom_jar: String::new(),
            settings: ServerSettings::default(),
            level_name: "world".into(),
            seed: String::new(),
            hardcore: false,
            allow_flight: false,
        }
    }
}
fn catalog_path(paths: &AppPaths) -> PathBuf {
    paths.servers.join("catalog.json")
}
pub fn load(paths: &AppPaths) -> Result<Vec<Record>, String> {
    let file = catalog_path(paths);
    match fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| crate::locale::formatted("Каталог серверов повреждён; файл не изменён: {e}", &[], &[("e", format!("{}", e))])),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.to_string()),
    }
}
fn save(paths: &AppPaths, rows: &[Record]) -> Result<(), String> {
    crate::core::files::atomic_write(
        &catalog_path(paths),
        &serde_json::to_vec_pretty(rows).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}
fn upsert(paths: &AppPaths, record: Record) -> Result<(), String> {
    let mut rows = load(paths)?;
    if let Some(old) = rows.iter_mut().find(|r| r.id == record.id) {
        *old = record;
    } else {
        rows.push(record);
    }
    save(paths, &rows)
}
fn find(paths: &AppPaths, id: &str) -> Result<Record, String> {
    load(paths)?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or(crate::locale::tr("Сервер не найден").into())
}
fn root(paths: &AppPaths, record: &Record) -> Result<PathBuf, String> {
    uuid::Uuid::parse_str(&record.id).map_err(|_| crate::locale::tr("Некорректный ID сервера"))?;
    Ok(paths.servers.join(&record.id))
}
fn source_instance(paths: &AppPaths, record: &Record) -> Result<Instance, String> {
    let dir = root(paths, record)?;
    let loader = LoaderKind::from_text(&record.kernel);
    let loader = if loader == LoaderKind::Unknown {
        LoaderKind::Vanilla
    } else {
        loader
    };
    Ok(Instance {
        id: uuid::Uuid::parse_str(&record.id).map_err(|e| e.to_string())?,
        name: record.name.clone(),
        minecraft_version: record.minecraft.clone(),
        loader,
        loader_version: if record.loader_version.is_empty() {
            None
        } else {
            Some(record.loader_version.clone())
        },
        game_dir: dir.join(".empty-client"),
        icon_path: None,
        java_path: None,
        memory_mb: record.settings.memory_mb,
        launch: LaunchSettings {
            use_launcher_settings: false,
            max_memory_mb: record.settings.memory_mb,
            ..Default::default()
        },
        source: InstanceSource::Native,
        mods: vec![],
    })
}
fn validate_record(record: &Record) -> Result<(), String> {
    if ![
        "Vanilla",
        "Fabric",
        "Quilt",
        "Forge",
        "NeoForge",
        "Paper",
        "Purpur",
        "Folia",
        "Свой JAR",
    ]
    .contains(&record.kernel.as_str())
    {
        return Err(crate::locale::tr("Неизвестное ядро сервера").into());
    }
    if !record.external
        && (record.level_name.is_empty()
            || record.level_name.contains(['/', '\\', ':', '\n', '\r'])
            || record.level_name.starts_with('.')
            || record.seed.contains(['\n', '\r']))
    {
        return Err(crate::locale::tr("Некорректное имя мира или seed").into());
    }
    if !record.external && record.kernel == "Свой JAR" && record.custom_jar.is_empty() {
        return Err(crate::locale::tr("Для своего ядра выбери готовый серверный JAR").into());
    }
    Ok(())
}
fn write_properties(paths: &AppPaths, record: &Record) -> Result<(), String> {
    validate_record(record)?;
    let dir = root(paths, record)?;
    builder::save_server_settings(&dir, &record.settings).map_err(|e| e.to_string())?;
    if record.level_name.is_empty()
        || record.level_name.contains(['/', '\\', ':'])
        || record.level_name.starts_with('.')
        || record.seed.contains(['\n', '\r'])
    {
        return Err(crate::locale::tr("Некорректное имя мира или seed").into());
    }
    builder::merge_properties(
        &dir.join("server.properties"),
        &format!(
            "level-name={}\nlevel-seed={}\nhardcore={}\nallow-flight={}\n",
            record.level_name, record.seed, record.hardcore, record.allow_flight
        ),
    )
    .map_err(|e| e.to_string())
}
#[derive(Serialize, Deserialize)]
struct Ready {
    fingerprint: String,
    spec: ServerLaunchSpec,
}
fn fingerprint(r: &Record) -> String {
    format!(
        "{}|{}|{}|{}",
        r.kernel, r.minecraft, r.loader_version, r.custom_jar
    )
}
fn ensure_runtime(
    paths: &AppPaths,
    record: &Record,
    progress: &mut dyn FnMut(String),
) -> Result<ServerLaunchSpec, String> {
    let dir = root(paths, record)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let marker = dir.join("runtime-ready.json");
    if let Ok(bytes) = fs::read(&marker) {
        if let Ok(mut ready) = serde_json::from_slice::<Ready>(&bytes) {
            let artifact = if matches!(record.kernel.as_str(), "Forge" | "NeoForge") {
                dir.join(if cfg!(windows) { "run.bat" } else { "run.sh" })
            } else if record.kernel == "Fabric" {
                dir.join("fabric-server-launch.jar")
            } else if record.kernel == "Quilt" {
                dir.join("quilt-server-launch.jar")
            } else {
                dir.join("server.jar")
            };
            if ready.fingerprint == fingerprint(record)
                && ready.spec.program.is_file()
                && artifact.is_file()
            {
                for a in &mut ready.spec.args {
                    if a.starts_with("-Xmx") {
                        *a = format!("-Xmx{}M", record.settings.memory_mb);
                    }
                    if a.starts_with("-Xms") {
                        *a = format!("-Xms{}M", 1024.min(record.settings.memory_mb));
                    }
                }
                if matches!(record.kernel.as_str(), "Forge" | "NeoForge") {
                    super::installer::write_user_jvm_args(&dir, record.settings.memory_mb)?;
                }
                progress(crate::locale::tr("Установленное ядро уже готово").into());
                return Ok(ready.spec);
            }
        }
    }
    let mut instance = source_instance(paths, record)?;
    let spec = if matches!(
        record.kernel.as_str(),
        "Paper" | "Purpur" | "Folia" | "Свой JAR"
    ) {
        progress(crate::locale::formatted("Проверяем {} {}", &[format!("{}", record.kernel), format!("{}", record.minecraft)], &[]));
        let jar = dir.join("server.jar");
        if !record.custom_jar.is_empty() {
            let source = Path::new(&record.custom_jar);
            if !jar.is_file() {
                zip::ZipArchive::new(fs::File::open(source).map_err(|e| e.to_string())?)
                    .map_err(|_| crate::locale::tr("Выбранный файл не является JAR"))?;
                fs::copy(source, &jar).map_err(|e| e.to_string())?;
            }
        } else if !jar.is_file() {
            download_kernel(record, &jar, progress)?;
        }
        if !jar.is_file() {
            return Err(crate::locale::tr("Выбери серверный JAR").into());
        }
        let java = crate::runtime::java::resolve_or_install_java(
            paths,
            &instance,
            &instance.launch,
            None,
            progress,
        )?;
        ServerLaunchSpec {
            program: java,
            args: vec![
                "-Xms1024M".into(),
                format!("-Xmx{}M", record.settings.memory_mb),
                "-jar".into(),
                "server.jar".into(),
                "nogui".into(),
            ],
            working_dir: dir.clone(),
        }
    } else {
        instance.loader_version = crate::resolve_created_loader_version(
            &instance.loader,
            &instance.minecraft_version,
            &record.loader_version,
        )?;
        crate::server::installer::ensure_server_runtime(
            paths,
            &instance,
            &dir,
            record.settings.memory_mb,
            progress,
        )?
    };
    crate::core::files::atomic_write(
        &marker,
        &serde_json::to_vec_pretty(&Ready {
            fingerprint: fingerprint(record),
            spec: spec.clone(),
        })
        .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(spec)
}
fn download_kernel(
    record: &Record,
    dest: &Path,
    progress: &mut dyn FnMut(String),
) -> Result<(), String> {
    let http = crate::network::build_client(
        "ImLauncher/0.2.0-beta.9 (desktop Minecraft server manager)",
        Duration::from_secs(15),
        Duration::from_secs(180),
    )?;
    let (url, hash) = if record.kernel == "Purpur" {
        let metadata: Value = http
            .get(format!(
                "https://api.purpurmc.org/v2/purpur/{}/latest",
                record.minecraft
            ))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .map_err(|e| e.to_string())?;
        let build = metadata["build"]
            .as_str()
            .ok_or(crate::locale::tr("Ядро не найдено для этой версии"))?;
        (
            format!(
                "https://api.purpurmc.org/v2/purpur/{}/{build}/download",
                record.minecraft
            ),
            metadata["md5"].as_str().map(|h| ("md5", h.to_string())),
        )
    } else if matches!(record.kernel.as_str(), "Paper" | "Folia") {
        let project = record.kernel.to_lowercase();
        let builds: Value = http
            .get(format!(
                "https://fill.papermc.io/v3/projects/{project}/versions/{}/builds",
                record.minecraft
            ))
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .map_err(|e| e.to_string())?;
        let download = &builds
            .as_array()
            .ok_or(crate::locale::tr("Ответ PaperMC не содержит список выпусков"))?
            .iter()
            .find(|b| b["channel"].as_str() == Some("STABLE"))
            .ok_or(
                crate::locale::tr("Для этой версии нет стабильной сборки. Выбери другую версию или собственный JAR."),
            )?["downloads"]["server:default"];
        (
            download["url"]
                .as_str()
                .ok_or(crate::locale::tr("Нет URL загрузки"))?
                .to_string(),
            download["checksums"]["sha256"]
                .as_str()
                .map(|h| ("sha256", h.to_string())),
        )
    } else {
        return Err(crate::locale::tr("Выбери свой серверный JAR").into());
    };
    let mut last = String::new();
    for attempt in 1..=3 {
        let temp = dest.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
        progress(crate::locale::formatted("Скачиваем {} · попытка {attempt}/3", &[format!("{}", record.kernel)], &[("attempt", format!("{}", attempt))]));
        let result = (|| -> Result<(), String> {
            let mut response = http
                .get(&url)
                .send()
                .and_then(|r| r.error_for_status())
                .map_err(|e| e.to_string())?;
            let len = response.content_length();
            if len.is_some_and(|n| n > 512 * 1024 * 1024) {
                return Err(crate::locale::tr("Серверный JAR слишком большой").into());
            }
            let mut out = fs::File::create(&temp).map_err(|e| e.to_string())?;
            let got = crate::network::copy_download(
                &mut response.by_ref().take(512 * 1024 * 1024 + 1),
                &mut out,
            )
            .map_err(|e| e.to_string())?;
            if got > 512 * 1024 * 1024 || len.is_some_and(|n| n != got) {
                return Err(crate::locale::tr("Серверный JAR загружен не полностью").into());
            }
            out.sync_all().map_err(|e| e.to_string())?;
            drop(out);
            let bytes = fs::read(&temp).map_err(|e| e.to_string())?;
            if let Some((algo, expected)) = &hash {
                let actual = if *algo == "md5" {
                    format!("{:x}", md5::compute(&bytes))
                } else {
                    hex::encode(Sha256::digest(&bytes))
                };
                if !actual.eq_ignore_ascii_case(expected) {
                    return Err(crate::locale::tr("Контрольная сумма серверного JAR не совпала").into());
                }
            }
            zip::ZipArchive::new(fs::File::open(&temp).map_err(|e| e.to_string())?)
                .map_err(|_| crate::locale::tr("Скачанный файл не JAR"))?;
            fs::rename(&temp, dest).map_err(|e| e.to_string())?;
            Ok(())
        })();
        let _ = fs::remove_file(&temp);
        match result {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}
fn import_legacy(paths: &AppPaths) -> Result<(), String> {
    let mut rows = load(paths)?;
    for entry in fs::read_dir(&paths.servers)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        let dir = entry.path();
        let id = entry.file_name().to_string_lossy().to_string();
        if uuid::Uuid::parse_str(&id).is_err() || rows.iter().any(|r| r.id == id) {
            continue;
        }
        let Ok(bytes) = fs::read(dir.join("imlauncher-server.json")) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let settings = builder::load_server_settings(&dir);
        let properties = builder::properties(
            &fs::read_to_string(dir.join("server.properties")).unwrap_or_default(),
        );
        rows.push(Record {
            id: id.clone(),
            name: settings.name.clone(),
            instance_id: v["source_instance"].as_str().unwrap_or(&id).into(),
            minecraft: v["minecraft"].as_str().unwrap_or("1.21.1").into(),
            kernel: v["loader"].as_str().unwrap_or("Vanilla").into(),
            loader_version: v["loader_version"].as_str().unwrap_or("").into(),
            settings,
            level_name: properties
                .get("level-name")
                .cloned()
                .unwrap_or_else(|| "world".into()),
            seed: properties.get("level-seed").cloned().unwrap_or_default(),
            hardcore: properties.get("hardcore").is_some_and(|v| v == "true"),
            allow_flight: properties.get("allow-flight").is_some_and(|v| v == "true"),
            ..Record::default()
        });
    }
    save(paths, &rows)
}
fn populate(ui: &MainWindow, paths: &AppPaths) {
    let rows = match load(paths) {
        Ok(r) => r,
        Err(e) => {
            ui.set_status_text(e.into());
            return;
        }
    };
    let cards = rows
        .iter()
        .map(|r| NormalServerCard {
            id: r.id.clone().into(),
            name: r.name.clone().into(),
            meta: if r.external {
                r.address.clone()
            } else {
                format!(
                    "{} · Minecraft {} · :{}",
                    r.kernel, r.minecraft, r.settings.port
                )
            }
            .into(),
            external: r.external,
            instance_name: load_instances(paths)
                .unwrap_or_default()
                .iter()
                .find(|i| i.id.to_string() == r.instance_id)
                .map(|i| i.name.clone())
                .unwrap_or_else(|| crate::locale::tr("Без привязанной сборки").into())
                .into(),
        })
        .collect::<Vec<_>>();
    ui.set_normal_servers(ModelRc::from(Rc::new(VecModel::from(cards))));
    let mut choices = vec![slint::SharedString::from(crate::locale::tr(crate::locale::tr("Без привязки")))];
    choices.extend(
        load_instances(paths)
            .unwrap_or_default()
            .into_iter()
            .map(|i| i.name.into()),
    );
    ui.set_normal_instance_choices(ModelRc::from(Rc::new(VecModel::from(choices))));
}
fn select(ui: &MainWindow, paths: &AppPaths, id: &str) {
    let Ok(r) = find(paths, id) else { return };
    ui.set_normal_selected_id(r.id.clone().into());
    ui.set_normal_selected_name(r.name.clone().into());
    ui.set_normal_selected_external(r.external);
    ui.set_normal_selected_meta(
        if r.external {
            r.address.clone()
        } else {
            crate::locale::formatted("{} · Minecraft {} · порт {}", &[format!("{}", r.kernel), format!("{}", r.minecraft), format!("{}", r.settings.port)], &[])
        }
        .into(),
    );
    ui.set_normal_selected_path(
        root(paths, &r)
            .unwrap_or_default()
            .to_string_lossy()
            .to_string()
            .into(),
    );
    ui.set_normal_selected_instance(r.instance_id.clone().into());
    ui.set_normal_selected_instance_name(
        load_instances(paths)
            .unwrap_or_default()
            .into_iter()
            .find(|i| i.id.to_string() == r.instance_id)
            .map(|i| i.name)
            .unwrap_or_else(|| crate::locale::tr("Без привязки").into())
            .into(),
    );
    ui.set_normal_selected_eula(root(paths, &r).is_ok_and(|d| builder::eula_is_accepted(&d)));
}
fn wizard(ui: &MainWindow, paths: &AppPaths, r: &Record) {
    ui.set_normal_wizard_id(r.id.clone().into());
    ui.set_normal_wizard_name(r.name.clone().into());
    ui.set_normal_wizard_external(r.external);
    ui.set_normal_wizard_address(r.address.clone().into());
    ui.set_normal_wizard_minecraft(r.minecraft.clone().into());
    ui.set_normal_wizard_kernel(r.kernel.clone().into());
    ui.set_normal_wizard_loader(r.loader_version.clone().into());
    ui.set_normal_wizard_jar(r.custom_jar.clone().into());
    ui.set_normal_wizard_instance(
        load_instances(paths)
            .unwrap_or_default()
            .into_iter()
            .find(|i| i.id.to_string() == r.instance_id)
            .map(|i| i.name)
            .unwrap_or_else(|| crate::locale::tr("Без привязки").into())
            .into(),
    );
    ui.set_normal_wizard_memory(r.settings.memory_mb as i32);
    ui.set_normal_wizard_port(r.settings.port as i32);
    ui.set_normal_wizard_players(r.settings.max_players as i32);
    ui.set_normal_wizard_gamemode(r.settings.gamemode.clone().into());
    ui.set_normal_wizard_difficulty(r.settings.difficulty.clone().into());
    ui.set_normal_wizard_online(r.settings.online_mode);
    ui.set_normal_wizard_pvp(r.settings.pvp);
    ui.set_normal_wizard_whitelist(r.settings.white_list);
    ui.set_normal_wizard_view(r.settings.view_distance as i32);
    ui.set_normal_wizard_simulation(r.settings.simulation_distance as i32);
    ui.set_normal_wizard_level(r.level_name.clone().into());
    ui.set_normal_wizard_seed(r.seed.clone().into());
    ui.set_normal_wizard_hardcore(r.hardcore);
    ui.set_normal_wizard_flight(r.allow_flight);
    ui.set_normal_wizard_eula(root(paths, r).is_ok_and(|d| builder::eula_is_accepted(&d)));
    ui.set_normal_wizard_copy_mods(false);
    ui.set_normal_wizard_step(0);
    ui.set_normal_wizard_open(true);
}
fn record_from_ui(ui: &MainWindow, paths: &AppPaths) -> Result<Record, String> {
    let id = ui.get_normal_wizard_id().to_string();
    uuid::Uuid::parse_str(&id).map_err(|_| crate::locale::tr("Неверный ID"))?;
    let name = ui
        .get_normal_wizard_name()
        .trim()
        .chars()
        .take(80)
        .collect::<String>();
    if name.is_empty() {
        return Err(crate::locale::tr("Укажи название сервера").into());
    }
    let external = ui.get_normal_wizard_external();
    let minecraft = ui.get_normal_wizard_minecraft().to_string();
    if !external {
        if !crate::import::metadata::is_game_version(&minecraft) {
            return Err(crate::locale::tr("Укажи точную версию Minecraft, например 1.21.1").into());
        }
    }
    let instance_id = load_instances(paths)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|i| i.name == ui.get_normal_wizard_instance().as_str())
        .map(|i| i.id.to_string())
        .unwrap_or_default();
    Ok(Record {
        id,
        name: name.clone(),
        external,
        address: if external {
            super::bookmarks::normalize_address(ui.get_normal_wizard_address().as_str())?
        } else {
            String::new()
        },
        instance_id,
        minecraft,
        kernel: ui.get_normal_wizard_kernel().to_string(),
        loader_version: ui.get_normal_wizard_loader().to_string(),
        custom_jar: ui.get_normal_wizard_jar().to_string(),
        settings: ServerSettings {
            name,
            port: ui.get_normal_wizard_port().clamp(1024, 65535) as u16,
            memory_mb: ui
                .get_normal_wizard_memory()
                .clamp(1024, crate::system_memory_mb().max(2048) as i32)
                as u32,
            max_players: ui.get_normal_wizard_players().clamp(1, 1000) as u32,
            gamemode: ui.get_normal_wizard_gamemode().to_string(),
            difficulty: ui.get_normal_wizard_difficulty().to_string(),
            online_mode: ui.get_normal_wizard_online(),
            pvp: ui.get_normal_wizard_pvp(),
            white_list: ui.get_normal_wizard_whitelist(),
            view_distance: ui.get_normal_wizard_view().clamp(2, 32) as u32,
            simulation_distance: ui.get_normal_wizard_simulation().clamp(2, 32) as u32,
            ..Default::default()
        },
        level_name: ui.get_normal_wizard_level().to_string(),
        seed: ui.get_normal_wizard_seed().to_string(),
        hardcore: ui.get_normal_wizard_hardcore(),
        allow_flight: ui.get_normal_wizard_flight(),
    })
}
fn join(
    ui: &MainWindow,
    paths: &AppPaths,
    r: &Record,
    pending: &Arc<Mutex<Option<String>>>,
) -> Result<(), String> {
    let instance = load_instances(paths)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|i| i.id.to_string() == r.instance_id)
        .ok_or(crate::locale::tr("В настройках сервера выбери сборку для игры"))?;
    let address = if r.external {
        r.address.clone()
    } else {
        format!("127.0.0.1:{}", r.settings.port)
    };
    super::bookmarks::upsert(&instance.game_dir, &r.name, &address)?;
    *pending.lock().map_err(|_| crate::locale::tr("Блокировка подключения"))? = Some(address);
    crate::populate_instance_detail(ui, paths, &instance.id.to_string());
    ui.invoke_launch_instance(instance.id.to_string().into());
    Ok(())
}

pub fn orbit_start(ui: &MainWindow, paths: &AppPaths, id: &str, play: bool) -> Result<(), String> {
    let record = find(paths, id)?;
    if !play && record.external {
        return Err(crate::locale::text("Внешний сервер можно только открыть для игры.", "An external server can only be joined.").into());
    }
    populate(ui, paths);
    select(ui, paths, id);
    ui.set_page(13);
    ui.invoke_start_normal_server(id.into(), play);
    Ok(())
}

pub fn register(
    ui: &MainWindow,
    paths: AppPaths,
    state: Arc<Mutex<Option<ManagedServer>>>,
    active_multi: Arc<Mutex<Option<String>>>,
    transition: Arc<AtomicBool>,
    pending: Arc<Mutex<Option<String>>>,
) {
    if let Err(e) = import_legacy(&paths) {
        ui.set_status_text(e.into());
    }
    populate(ui, &paths);
    let active: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_refresh_normal_servers(move || {
        if let Some(ui) = weak.upgrade() {
            populate(&ui, &p)
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_select_normal_server(move |id| {
        if let Some(ui) = weak.upgrade() {
            select(&ui, &p, id.as_str());
            ui.set_page(13);
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_edit_normal_server(move |id| {
        if let Some(ui) = weak.upgrade() {
            populate(&ui, &p);
            let record = if id.is_empty() {
                Record::default()
            } else {
                find(&p, id.as_str()).unwrap_or_default()
            };
            wizard(&ui, &p, &record);
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_server_from_instance(move |id| {
        if let Some(ui) = weak.upgrade() {
            populate(&ui, &p);
            if let Some(i) = load_instances(&p)
                .unwrap_or_default()
                .into_iter()
                .find(|i| i.id.to_string() == id.as_str())
            {
                let r = Record {
                    name: crate::locale::formatted("{} · сервер", &[format!("{}", i.name)], &[]),
                    instance_id: i.id.to_string(),
                    minecraft: i.minecraft_version,
                    kernel: i.loader.label().into(),
                    loader_version: i.loader_version.unwrap_or_default(),
                    settings: ServerSettings {
                        memory_mb: i.memory_mb,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                wizard(&ui, &p, &r);
                ui.set_normal_wizard_copy_mods(true);
            }
        }
    });
    let weak = ui.as_weak();
    ui.on_choose_normal_jar(move || {
        if let Some(path) = rfd::FileDialog::new()
            .set_title(crate::locale::tr("Серверный JAR"))
            .add_filter("Java archive", &["jar"])
            .pick_file()
        {
            if let Some(ui) = weak.upgrade() {
                ui.set_normal_wizard_jar(path.to_string_lossy().to_string().into());
            }
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    let a = active.clone();
    let busy = transition.clone();
    ui.on_save_normal_server(move || {
        let Some(ui) = weak.upgrade() else { return };
        let record = match record_from_ui(&ui, &p) {
            Ok(r) => r,
            Err(e) => {
                ui.set_status_text(e.into());
                return;
            }
        };
        if a.lock().unwrap().as_ref() == Some(&record.id) || busy.load(Ordering::SeqCst) {
            ui.set_status_text(
                crate::locale::tr("Останови сервер и дождись завершения операции перед изменением настроек.").into(),
            );
            return;
        }
        if let Err(e)=validate_record(&record){ui.set_status_text(e.into());return;}
        if let Ok(old)=find(&p,&record.id){if root(&p,&old).is_ok_and(|dir|dir.join("runtime-ready.json").is_file()) && fingerprint(&old)!=fingerprint(&record){ui.set_status_text(crate::locale::tr("Ядро установленного сервера закреплено. Для другого ядра или версии создай отдельный сервер.").into());return;}}
        let copy = ui.get_normal_wizard_copy_mods();
        if copy && matches!(record.kernel.as_str(),"Paper"|"Purpur"|"Folia"){ui.set_status_text(crate::locale::tr("Это ядро использует плагины. Отключи копирование модов или выбери модовый загрузчик.").into());return;}
        let eula = ui.get_normal_wizard_eula();
        if let Err(e) = upsert(&p, record.clone()) {
            ui.set_status_text(e.into());
            return;
        }
        if busy.swap(true,Ordering::SeqCst){return;}
        ui.set_normal_wizard_open(false);
        ui.set_normal_busy(true);
        ui.set_normal_stage(crate::locale::tr("Сохраняем параметры и подготавливаем папку…").into());
        ui.set_page(13);
        select(&ui, &p, &record.id);
        let weak = weak.clone();
        let p = p.clone();
        let busy=busy.clone();
        thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let mut note=crate::locale::tr("Сервер сохранён. Ядро будет установлено при первом запуске.").to_string();
                if !record.external {
                    let dir = root(&p, &record)?;
                    if !dir.join("imlauncher-server.json").is_file() {
                        let mut source = source_instance(&p, &record)?;
                        if copy {
                            if let Some(i) = load_instances(&p)
                                .map_err(|e| e.to_string())?
                                .into_iter()
                                .find(|i| i.id.to_string() == record.instance_id)
                            {
                                source.game_dir = i.game_dir;
                            }
                        }
                        let report=builder::build_server_scaffold_at(&p, &source, &record.settings, &dir).map_err(|e|e.to_string())?;
                        note=crate::locale::formatted("Сервер сохранён. Модов: {}, пропущено клиентских: {}, требуют проверки: {}. Подробности в отчёте переноса.", &[format!("{}", report.copied_mods), format!("{}", report.skipped_client_mods), format!("{}", report.unknown_mods)], &[]);
                    }
                    write_properties(&p, &record)?;
                    if eula {
                        builder::accept_eula(&dir).map_err(|e| e.to_string())?;
                    }
                }
                Ok(note)
            })();
            busy.store(false,Ordering::SeqCst);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_normal_busy(false);
                    populate(&ui, &p);
                    select(&ui, &p, &record.id);
                    ui.set_normal_stage(match result {
                        Ok(note) => note.into(),
                        Err(e) => crate::locale::formatted("Подготовка: {e}", &[], &[("e", format!("{}", e))]).into(),
                    });
                }
            });
        });
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    let s = state.clone();
    let a = active.clone();
    let multi = active_multi.clone();
    let busy = transition.clone();
    let pending_start = pending.clone();
    ui.on_start_normal_server(move|id,play|{
  let Some(ui)=weak.upgrade()else{return};let record=match find(&p,id.as_str()){Ok(r)=>r,Err(e)=>{ui.set_status_text(e.into());return;}};
  if play && record.instance_id.is_empty(){ui.set_status_text(crate::locale::tr("Выбери сборку в поле «Клиент для подключения». Сам сервер можно запустить отдельно.").into());return;}
  if record.external{if let Err(e)=join(&ui,&p,&record,&pending_start){ui.set_status_text(e.into());}return;}
  if s.lock().unwrap().as_ref().is_some_and(|server|server.is_running()){
   if a.lock().unwrap().as_ref()==Some(&record.id)&&play{if !s.lock().unwrap().as_ref().is_some_and(|server|server.is_ready()){ui.set_status_text(crate::locale::tr("Мир ещё загружается. Дождись готовности сервера.").into());return;}if let Err(e)=join(&ui,&p,&record,&pending_start){ui.set_status_text(e.into());}}else{ui.set_status_text(crate::locale::tr("Другой сервер уже работает. Сначала останови его.").into());}return;
  }
  if multi.lock().unwrap().is_some()||busy.swap(true,Ordering::SeqCst){ui.set_status_text(crate::locale::tr("Дождись завершения другой серверной операции.").into());return;}
  if !root(&p,&record).is_ok_and(|d|builder::eula_is_accepted(&d)){busy.store(false,Ordering::SeqCst);ui.set_status_text(crate::locale::tr("В параметрах сервера прочитай и прими Minecraft EULA.").into());return;}
  ui.set_normal_busy(true);ui.set_normal_stage(crate::locale::tr("Проверяем ядро и Java…").into());let weak=weak.clone();let p=p.clone();let s=s.clone();let a=a.clone();let busy=busy.clone();let pending=pending_start.clone();
  thread::spawn(move||{let result=(||->Result<(),String>{let mut progress=|text:String|{let w=weak.clone();let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){ui.set_normal_stage(text.into());});};let spec=ensure_runtime(&p,&record,&mut progress)?;write_properties(&p,&record)?;let server=ManagedServer::start_spec(&spec).map_err(|e|e.to_string())?;*s.lock().unwrap()=Some(server.clone());*a.lock().unwrap()=Some(record.id.clone());progress(crate::locale::tr("Ждём готовность мира…").into());let start=Instant::now();while start.elapsed()<Duration::from_secs(180){if !server.is_running(){return Err(crate::locale::tr("Процесс сервера завершился. Причина находится в консоли.").into());}if server.is_ready(){return Ok(());}thread::sleep(Duration::from_millis(250));}Err(crate::locale::tr("Мир загружается дольше трёх минут. Процесс оставлен работающим; проверь консоль.").into())})();busy.store(false,Ordering::SeqCst);let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_normal_busy(false);match result{Ok(())=>{ui.set_normal_stage(crate::locale::tr("Сервер готов принимать игроков.").into());if play{if let Err(e)=join(&ui,&p,&record,&pending){ui.set_status_text(e.into());}}},Err(e)=>ui.set_normal_stage(e.into())}});});
 });
    let weak = ui.as_weak();
    let s = state.clone();
    let a = active.clone();
    let busy = transition.clone();
    ui.on_stop_normal_server(move || {
        let Some(ui) = weak.upgrade() else { return };
        if a.lock().unwrap().as_deref() != Some(ui.get_normal_selected_id().as_str()) {
            ui.set_status_text(crate::locale::tr("Этот сервер не запущен.").into());
            return;
        }
        if busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let server = s.lock().unwrap().clone();
        ui.set_normal_busy(true);
        let weak = weak.clone();
        let a = a.clone();
        let busy = busy.clone();
        thread::spawn(move || {
            let result = server
                .map(|server| server.graceful_stop(Duration::from_secs(30)))
                .transpose();
            if result.is_ok() {
                *a.lock().unwrap() = None;
            }
            busy.store(false, Ordering::SeqCst);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_normal_busy(false);
                    ui.set_normal_stage(match result {
                        Ok(_) => crate::locale::tr("Сервер остановлен, мир сохранён.").into(),
                        Err(e) => crate::locale::formatted("Остановка: {e}", &[], &[("e", format!("{}", e))]).into(),
                    });
                }
            });
        });
    });
    let weak = ui.as_weak();
    let s = state.clone();
    let a = active.clone();
    ui.on_normal_command(move |command| {
        if let Some(ui) = weak.upgrade() {
            if a.lock().unwrap().as_deref() == Some(ui.get_normal_selected_id().as_str()) {
                let result = s
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|server| server.command(command.as_str()));
                if let Some(Err(e)) = result {
                    ui.set_status_text(e.to_string().into());
                }
            }
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    let a = active.clone();
    ui.on_backup_normal_server(move |id| {
        if a.lock().unwrap().as_deref() == Some(id.as_str()) {
            if let Some(ui) = weak.upgrade() {
                ui.set_status_text(crate::locale::tr("Останови сервер перед резервным копированием мира.").into());
            }
            return;
        }
        let Ok(record) = find(&p, id.as_str()) else {
            return;
        };
        let Ok(dir) = root(&p, &record) else { return };
        let weak = weak.clone();
        thread::spawn(move || {
            let result = crate::server::backups::create_backup(&dir);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_normal_stage(match result {
                        Ok(path) => crate::locale::formatted("Копия сохранена: {}", &[format!("{}", path.path.display())], &[]).into(),
                        Err(e) => crate::locale::formatted("Резервная копия: {e}", &[], &[("e", format!("{}", e))]).into(),
                    });
                }
            });
        });
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_bind_normal_instance(move |name| {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(mut r) = find(&p, ui.get_normal_selected_id().as_str()) else {
            return;
        };
        r.instance_id = load_instances(&p)
            .unwrap_or_default()
            .into_iter()
            .find(|i| i.name == name.as_str())
            .map(|i| i.id.to_string())
            .unwrap_or_default();
        if upsert(&p, r.clone()).is_ok() {
            select(&ui, &p, &r.id);
            populate(&ui, &p);
        }
    });
    let weak = ui.as_weak();
    let p = paths;
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_secs(1),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            if ui.get_page() != 13 {
                return;
            }
            let current = a_id(&active);
            let selected = ui.get_normal_selected_id().to_string();
            let server = state.lock().unwrap().clone();
            let running = current.as_deref() == Some(selected.as_str())
                && server.as_ref().is_some_and(|s| s.is_running());
            ui.set_normal_running(running);
            ui.set_normal_ready(running && server.as_ref().is_some_and(|s| s.is_ready()));
            if !running
                && current.as_deref() == Some(selected.as_str())
                && !transition.load(Ordering::SeqCst)
            {
                *active.lock().unwrap() = None;
            }
            if let Ok(record) = find(&p, &selected) {
                if !record.external {
                    if let Ok(dir) = root(&p, &record) {
                        let log = dir.join("logs/server-live.log");
                        ui.set_normal_console(
                            crate::read_log_preview(&log)
                                .unwrap_or_else(|_| crate::locale::tr("Лог появится после запуска сервера.").into())
                                .into(),
                        );
                    }
                }
            }
        },
    );
    std::mem::forget(timer);
}
fn a_id(active: &Arc<Mutex<Option<String>>>) -> Option<String> {
    active.lock().ok().and_then(|a| a.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn paths() -> AppPaths {
        let root =
            std::env::temp_dir().join(format!("imlauncher-servers-{}", uuid::Uuid::new_v4()));
        let p = AppPaths {
            instances: root.join("instances"),
            cache: root.join("cache"),
            objects: root.join("objects"),
            logs: root.join("logs"),
            servers: root.join("servers"),
            runtime: root.join("runtime"),
            cosmetics: root.join("cosmetics"),
            root,
        };
        p.ensure().unwrap();
        p
    }
    #[test]
    fn standalone_server_needs_no_client_instance() {
        let p = paths();
        let mut r = Record::default();
        r.level_name = "My custom world".into();
        r.seed = "12345".into();
        r.settings.port = 25572;
        validate_record(&r).unwrap();
        let source = source_instance(&p, &r).unwrap();
        assert!(!source.game_dir.exists());
        let dir = root(&p, &r).unwrap();
        builder::build_server_scaffold_at(&p, &source, &r.settings, &dir).unwrap();
        write_properties(&p, &r).unwrap();
        upsert(&p, r.clone()).unwrap();
        assert!(load_instances(&p).unwrap().is_empty());
        let stored = load(&p).unwrap();
        assert_eq!(stored.len(), 1);
        assert!(stored[0].instance_id.is_empty());
        let props =
            builder::properties(&fs::read_to_string(dir.join("server.properties")).unwrap());
        assert_eq!(props.get("level-name").unwrap(), "My custom world");
        assert_eq!(props.get("server-port").unwrap(), "25572");
        fs::remove_dir_all(p.root).unwrap();
    }
    #[test]
    fn invalid_world_does_not_change_properties() {
        let p = paths();
        let mut r = Record::default();
        let dir = root(&p, &r).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("server.properties"), "custom=keep\n").unwrap();
        r.level_name = "../outside".into();
        assert!(write_properties(&p, &r).is_err());
        assert_eq!(
            fs::read_to_string(dir.join("server.properties")).unwrap(),
            "custom=keep\n"
        );
        fs::remove_dir_all(p.root).unwrap();
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    #[test]
    fn cached_forge_runtime_skips_installer_and_keeps_custom_java_flags() {
        let temp = std::env::temp_dir().join(format!("imlauncher-cache-{}", uuid::Uuid::new_v4()));
        let paths = AppPaths {
            instances: temp.join("instances"),
            cache: temp.join("cache"),
            objects: temp.join("objects"),
            logs: temp.join("logs"),
            servers: temp.join("servers"),
            runtime: temp.join("runtime"),
            cosmetics: temp.join("cosmetics"),
            root: temp,
        };
        paths.ensure().unwrap();
        let record = Record {
            kernel: "Forge".into(),
            minecraft: "1.20.1".into(),
            loader_version: "47.4.0".into(),
            settings: ServerSettings {
                memory_mb: 6144,
                ..Default::default()
            },
            ..Default::default()
        };
        let dir = root(&paths, &record).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(if cfg!(windows) { "run.bat" } else { "run.sh" }),
            "",
        )
        .unwrap();
        fs::write(
            dir.join("user_jvm_args.txt"),
            "# My flags\n-XX:+UseG1GC\n-Xmx2G\n-Dfeature=on\n",
        )
        .unwrap();
        let spec = ServerLaunchSpec {
            program: super::super::installer::command_shell(),
            args: vec!["run.bat".into()],
            working_dir: dir.clone(),
        };
        assert!(spec.program.is_absolute());
        assert!(spec.program.is_file());
        fs::write(
            dir.join("runtime-ready.json"),
            serde_json::to_vec(&Ready {
                fingerprint: fingerprint(&record),
                spec: spec.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        let mut stages = Vec::new();
        let ready = ensure_runtime(&paths, &record, &mut |s| stages.push(s)).unwrap();
        assert_eq!(ready.program, spec.program);
        assert_eq!(stages, vec!["Установленное ядро уже готово"]);
        let flags = fs::read_to_string(dir.join("user_jvm_args.txt")).unwrap();
        assert!(flags.contains("-Xmx6144M"));
        assert!(flags.contains("-XX:+UseG1GC"));
        assert!(flags.contains("-Dfeature=on"));
        assert!(!flags.contains("-Xmx2G"));
        fs::remove_dir_all(paths.root).unwrap();
    }
}
