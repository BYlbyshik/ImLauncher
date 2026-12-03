use std::{
    collections::{HashMap, HashSet},
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::{AtomicUsize, Ordering}, mpsc},
    thread,
    time::Duration,
};

use regex::Regex;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use sha1::{Digest as Sha1Digest, Sha1};
use zip::ZipArchive;

use super::java::resolve_or_install_java;

use crate::core::{
    models::{Instance, LaunchSettings, LoaderKind, OfflineProfile},
    paths::AppPaths,
    process::hide_console_window,
};

#[derive(Debug, Clone)]
pub struct LaunchPlan {
    pub java: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    pub version_id: String,
    pub log_file: PathBuf,
}

#[derive(Debug, Clone)]
struct LaunchPathPolicy {
    target: String,
    exclude_vanilla_version_jar: bool,
}

impl LaunchPathPolicy {
    fn detect(instance: &Instance, profile: &Value) -> Self {
        let explicit_target = detect_launch_target(profile);
        let main_class = profile.get("mainClass").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
        let uses_modlauncher_bootstrap = main_class.contains("bootstraplauncher") || main_class.contains("modlauncher");
        let target = explicit_target.clone().unwrap_or_else(|| match &instance.loader {
            LoaderKind::Vanilla => "vanilla".into(),
            LoaderKind::Fabric => "fabric".into(),
            LoaderKind::Quilt => "quilt".into(),
            LoaderKind::Forge if uses_modlauncher_bootstrap => "forgeclient (inferred)".into(),
            LoaderKind::Forge => "forge".into(),
            LoaderKind::NeoForge if uses_modlauncher_bootstrap => "neoforgeclient (inferred)".into(),
            LoaderKind::NeoForge => "neoforge".into(),
            LoaderKind::Unknown => "unknown".into(),
        });
        let lower = target.to_ascii_lowercase();
        let explicit_modlauncher_client_target = lower.contains("client")
            && (lower.contains("forge") || lower.starts_with("fml") || lower.contains("neo"));
        let loader_uses_modlauncher = instance.loader == LoaderKind::Forge || instance.loader == LoaderKind::NeoForge;
        let exclude_vanilla_version_jar = loader_uses_modlauncher
            && (explicit_modlauncher_client_target || (explicit_target.is_none() && uses_modlauncher_bootstrap));
        Self {
            target,
            exclude_vanilla_version_jar,
        }
    }
}

pub fn prepare_launch(
    paths: &AppPaths,
    instance: &Instance,
    profile: &OfflineProfile,
    progress: &mut dyn FnMut(String),
) -> Result<LaunchPlan, String> {
    let _download=crate::downloads::Scope::new(crate::locale::tr("Подготовка Minecraft"));crate::downloads::check()?;
    if instance.minecraft_version.trim().is_empty() || instance.minecraft_version == "unknown" {
        return Err(crate::locale::tr("У сборки не определена версия Minecraft. Открой параметры сборки после корректного импорта.").into());
    }

    let settings = crate::performance::effective(paths, instance);
    let runtime_root = paths.runtime.join("minecraft");
    fs::create_dir_all(&runtime_root).map_err(|e| e.to_string())?;
    for dir in ["versions", "libraries", "assets", "natives"] {
        fs::create_dir_all(runtime_root.join(dir)).map_err(|e| e.to_string())?;
    }

    progress(crate::locale::formatted("Проверяем Minecraft {}…", &[format!("{}", instance.minecraft_version)], &[]));
    let client = crate::network::build_client(
        "ImLauncher/0.2.0-beta.2 ",
        Duration::from_secs(20),
        Duration::from_secs(180),
    )?;

    let base = ensure_vanilla_profile(&client, &runtime_root, &instance.minecraft_version, progress)?;
    let base_required_java = base.get("javaVersion")
        .and_then(|v| v.get("majorVersion"))
        .and_then(Value::as_u64)
        .map(|v| v as u32);
    // Forge/NeoForge installers themselves need Java before their launch profile
    // exists. The final game Java is resolved again after profile inheritance.
    let installer_java = resolve_or_install_java(paths, instance, &settings, base_required_java, progress)?;

    let loader_profile = match &instance.loader {
        LoaderKind::Vanilla => None,
        LoaderKind::Fabric => {
            progress(crate::locale::tr("Готовим Fabric Loader…").into());
            Some(ensure_fabric_profile(&client, &runtime_root, instance, progress)?)
        }
        LoaderKind::Quilt => {
            progress(crate::locale::tr("Готовим Quilt Loader…").into());
            Some(ensure_quilt_profile(&client, &runtime_root, instance, progress)?)
        }
        LoaderKind::Forge | LoaderKind::NeoForge => {
            progress(crate::locale::formatted("Готовим {}…", &[format!("{}", instance.loader.label())], &[]));
            Some(ensure_installer_profile(&client, paths, &runtime_root, instance, &installer_java, progress)?)
        }
        LoaderKind::Unknown => {
            return Err(crate::locale::tr("Тип загрузчика этой сборки не определён. Выбери Vanilla/Fabric/Quilt/Forge/NeoForge после корректного импорта.").into());
        }
    };

    let merged = merge_profiles(&base, loader_profile.as_ref());
    let required_java = merged.get("javaVersion")
        .and_then(|v| v.get("majorVersion"))
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .or(base_required_java);
    let java = resolve_or_install_java(paths, instance, &settings, required_java, progress)?;
    let java_major=crate::runtime::java::java_major(&java).ok_or(crate::locale::tr("Не удалось определить версию Java для параметров GC"))?;
    progress(crate::locale::tr("Проверяем параметры сборщика мусора…").into());
    crate::gc::preflight(&java,&settings,java_major)?;
    let version_id = merged.get("id").and_then(Value::as_str)
        .unwrap_or(&instance.minecraft_version).to_string();

    progress(crate::locale::tr("Проверяем библиотеки и native-компоненты…").into());
    let natives = runtime_root.join("natives").join(sanitize_file_component(&version_id));
    fs::create_dir_all(&natives).map_err(|e| e.to_string())?;
    let classpath = ensure_libraries(&client, &runtime_root, &merged, &natives, progress)?;

    progress(crate::locale::tr("Проверяем игровые assets…").into());
    ensure_assets(&client, &runtime_root, &merged, &instance.game_dir, progress)?;
    let logging_args = ensure_logging_config(&client, &runtime_root, &merged)?;

    let client_jar = runtime_root.join("versions")
        .join(&instance.minecraft_version)
        .join(format!("{}.jar", instance.minecraft_version));
    if !client_jar.is_file() {
        return Err(crate::locale::tr("Клиентский JAR Minecraft не найден после подготовки runtime").into());
    }

    let policy = LaunchPathPolicy::detect(instance, &merged);
    let mut diagnostics = vec![format!("[Launch] target={}", policy.target)];

    let mut classpath_entries = classpath;
    if policy.exclude_vanilla_version_jar {
        // Do not merely avoid appending the vanilla client here: strip it if a
        // loader/profile stage already injected the exact same path. This keeps
        // Forge/NeoForge ModLauncher launches safe even when profile merging or
        // a cached installer profile repeats the Minecraft version JAR.
        let vanilla_key = normalized_path_key(&client_jar);
        classpath_entries.retain(|path| normalized_path_key(path) != vanilla_key);
        diagnostics.push(format!(
            "[Launch] Minecraft version jar excluded from {} runtime classpath: {}",
            instance.loader.label(),
            client_jar.display()
        ));
    } else {
        classpath_entries.push(client_jar.clone());
    }
    dedup_paths(&mut classpath_entries);
    let classpath = join_path_list(&classpath_entries, "classpath")?;

    // Seed graphics before skin preparation can create options.txt for a managed pack.
    crate::performance::apply_options(&instance.game_dir, &settings)?;

    progress(crate::locale::tr("Формируем параметры запуска…").into());
    let texture_session = match crate::cosmetics::start_local_texture_session(paths, profile) {
        Ok(session) => session,
        Err(err) => { diagnostics.push(format!("[Cosmetics][WARN] local texture session failed: {err}")); None }
    };
    if let Some(session) = texture_session.as_ref() {
        diagnostics.push(format!("[Skin] local texture session active={} endpoint={}", session.has_skin, session.base_url));
    }
    let mut args = build_launch_args(
        &runtime_root,
        &merged,
        instance,
        &settings,
        profile,
        &natives,
        &classpath,
        &version_id,
        &logging_args,
        java_major,
        texture_session.as_ref().map(|session| session.profile_properties_json.as_str()),
    )?;

    // Cosmetics is launcher-native. This loader-agnostic descriptor is the
    // contract consumed by the matching runtime adapter (Vanilla injection or
    // loader adapter). Versions older than 1.16.5 deliberately do not enable it.
    match crate::cosmetics::write_runtime_descriptor(paths, instance, profile) {
        Ok(descriptor) if crate::cosmetics::supports_minecraft_version(&instance.minecraft_version) => {
            args.insert(0, format!("-Dimlauncher.cosmetics.manifest={}", descriptor.to_string_lossy()));
            args.insert(0, "-Dimlauncher.cosmetics.enabled=true".into());
            diagnostics.push(format!("[Cosmetics] profile={} adapter={} manifest={}", profile.id, crate::cosmetics::runtime_support(&instance.minecraft_version, &instance.loader).adapter, descriptor.display()));
        }
        Ok(_) => diagnostics.push(format!("[Cosmetics] disabled: Minecraft {} is older than {}", instance.minecraft_version, crate::cosmetics::MIN_MINECRAFT_VERSION)),
        Err(err) => diagnostics.push(format!("[Cosmetics][WARN] runtime descriptor failed: {err}")),
    }

    progress(crate::locale::tr("Подготавливаем локальные и LAN-скины…").into());
    diagnostics.push(format!("[Skin] {}",crate::cosmetics::lan_runtime::support_label(instance)));
    match crate::cosmetics::prepare_loader_skin_adapter(paths, instance, profile) {
        Ok(Some(adapter)) => {
            if let Some(skin_path) = crate::cosmetics::selected_skin_path(paths, profile) {
                let model = if profile.cosmetics.model.eq_ignore_ascii_case("slim") { "slim" } else { "wide" };
                args.insert(0, format!("-Dimlauncher.skin.model={model}"));
                args.insert(0, format!("-Dimlauncher.skin.path={}", skin_path.to_string_lossy()));
                diagnostics.push(format!("[Skin] managed {} runtime active: {}", instance.loader.label(), adapter.display()));
            } else {
                diagnostics.push("[Skin] LAN skin provider ready; friend profiles are read from the local cache".into());
            }
        }
        Ok(None) => {}
        Err(err) => diagnostics.push(format!("[Skin][WARN] loader runtime adapter failed: {err}")),
    }

    crate::cosmetics::lan_runtime::validate_modules(instance)?;
    match crate::cosmetics::prepare_vanilla_skin_bridge(paths, instance, profile) {
        Ok(Some(texture)) => diagnostics.push(format!("[Cosmetics] local skin fallback active for {}: {}", instance.loader.label(), texture.display())),
        Ok(None) => diagnostics.push("[Cosmetics] local skin fallback inactive (no selected skin)".into()),
        Err(err) => diagnostics.push(format!("[Cosmetics][WARN] local skin fallback failed: {err}")),
    }

    let module_path_entries = sanitize_module_path_args(
        &mut args,
        if policy.exclude_vanilla_version_jar { Some(&client_jar) } else { None },
    )?;
    diagnostics.push(format!("[Launch] Final classpath entries: {}", classpath_entries.len()));
    diagnostics.push(format!("[Launch] Final module-path entries: {}", module_path_entries.len()));

    let classpath_keys = classpath_entries.iter().map(|path| normalized_path_key(path)).collect::<HashSet<_>>();
    let overlap = module_path_entries.iter()
        .filter(|path| classpath_keys.contains(&normalized_path_key(path)))
        .cloned()
        .collect::<Vec<_>>();
    if !overlap.is_empty() {
        let minecraft_overlap = overlap.iter().filter(|path| jar_contains_minecraft_client(path)).collect::<Vec<_>>();
        if minecraft_overlap.is_empty() {
            diagnostics.push(format!(
                "[Launch] classpath/module-path shared entries: {} (loader profile overlap, no Minecraft.class provider)",
                overlap.len()
            ));
        } else {
            diagnostics.push(format!(
                "[Launch][WARN] Minecraft JAR appears in both classpath and module-path: {}",
                minecraft_overlap.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(" | ")
            ));
        }
    }

    let mut minecraft_providers = Vec::new();
    let mut inspected = HashSet::new();
    for path in classpath_entries.iter().chain(module_path_entries.iter()) {
        let key = normalized_path_key(path);
        if !inspected.insert(key) { continue; }
        if jar_contains_minecraft_client(path) {
            minecraft_providers.push(path.clone());
            if minecraft_providers.len() >= 8 { break; }
        }
    }
    if minecraft_providers.len() > 1 {
        diagnostics.push(format!(
            "[Launch][WARN] Multiple JARs provide net/minecraft/client/Minecraft.class: {}",
            minecraft_providers.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join(" | ")
        ));
    } else if let Some(path) = minecraft_providers.first() {
        diagnostics.push(format!("[Launch] Minecraft class provider: {}", path.display()));
    }

    for line in &diagnostics {
        progress(line.clone());
    }
    fs::create_dir_all(&instance.game_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&paths.logs).map_err(|e| e.to_string())?;
    if let Err(err) = append_launcher_diagnostics(paths, &diagnostics) {
        diagnostics.push(format!("[Launch][WARN] launcher.log write failed: {err}"));
    }
    let log_file = paths.logs.join(format!("game-{}.log", instance.id));
    write_launch_report(paths, instance, profile, &java, &args, &version_id, &diagnostics)?;
    crate::downloads::check()?;
    Ok(LaunchPlan {
        java,
        args,
        working_dir: instance.game_dir.clone(),
        version_id,
        log_file,
    })
}

fn ensure_vanilla_profile(
    client: &Client,
    runtime_root: &Path,
    minecraft: &str,
    progress: &mut dyn FnMut(String),
) -> Result<Value, String> {
    let version_dir = runtime_root.join("versions").join(minecraft);
    let version_json = version_dir.join(format!("{minecraft}.json"));
    fs::create_dir_all(&version_dir).map_err(|e| e.to_string())?;

    let profile = if version_json.is_file() {
        read_json(&version_json)?
    } else {
        let manifest = fetch_json_with_retries(
            client,
            &["https://piston-meta.mojang.com/mc/game/version_manifest_v2.json".to_string()],
            "manifest Mojang",
        )?;
        let version = manifest.get("versions").and_then(Value::as_array)
            .and_then(|items| items.iter().find(|item| item.get("id").and_then(Value::as_str) == Some(minecraft)))
            .ok_or_else(|| crate::locale::formatted("Minecraft {minecraft} не найден в официальном manifest", &[], &[("minecraft", format!("{}", minecraft))]))?;
        let url = version.get("url").and_then(Value::as_str)
            .ok_or_else(|| crate::locale::tr("В manifest отсутствует URL версии").to_string())?;
        let profile = fetch_json_with_retries(client, &[url.to_string()], crate::locale::tr("профиль версии Minecraft"))?;
        fs::write(&version_json, serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        profile
    };

    let client_info = profile.get("downloads").and_then(|v| v.get("client"))
        .ok_or_else(|| crate::locale::tr("Version JSON не содержит client download").to_string())?;
    let client_url = client_info.get("url").and_then(Value::as_str)
        .ok_or_else(|| crate::locale::tr("Version JSON не содержит URL client.jar").to_string())?;
    let sha1 = client_info.get("sha1").and_then(Value::as_str);
    let jar = version_dir.join(format!("{minecraft}.jar"));
    if needs_download(&jar, sha1)? {
        progress(crate::locale::tr("Скачиваем client.jar…").into());
        download_file(client, client_url, &jar, sha1)?;
    }

    ensure_launcher_profiles(runtime_root)?;
    Ok(profile)
}

fn ensure_fabric_profile(
    client: &Client,
    runtime_root: &Path,
    instance: &Instance,
    _progress: &mut dyn FnMut(String),
) -> Result<Value, String> {
    let loader = match instance.loader_version.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(v) => normalize_loader_version(&LoaderKind::Fabric, &instance.minecraft_version, v),
        None => match latest_loader_version(client, "https://meta.fabricmc.net/v2/versions/loader", &instance.minecraft_version) {
            Ok(version) => version,
            Err(network_error) => {
                if let Some(profile) = find_cached_any_loader_profile(runtime_root, "fabric", &instance.minecraft_version)? {
                    return Ok(profile);
                }
                return Err(network_error);
            }
        },
    };
    if let Some(profile) = find_cached_direct_loader_profile(runtime_root, "fabric", &instance.minecraft_version, &loader)? {
        return Ok(profile);
    }
    let url = format!(
        "https://meta.fabricmc.net/v2/versions/loader/{}/{}/profile/json",
        instance.minecraft_version, loader
    );
    let profile = fetch_json_with_retries(client, &[url], &format!("Fabric Loader {loader}"))?;
    cache_loader_profile(runtime_root, &profile)?;
    Ok(profile)
}

fn ensure_quilt_profile(
    client: &Client,
    runtime_root: &Path,
    instance: &Instance,
    _progress: &mut dyn FnMut(String),
) -> Result<Value, String> {
    let loader = match instance.loader_version.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(v) => normalize_loader_version(&LoaderKind::Quilt, &instance.minecraft_version, v),
        None => match latest_loader_version(client, "https://meta.quiltmc.org/v3/versions/loader", &instance.minecraft_version) {
            Ok(version) => version,
            Err(network_error) => {
                if let Some(profile) = find_cached_any_loader_profile(runtime_root, "quilt", &instance.minecraft_version)? {
                    return Ok(profile);
                }
                return Err(network_error);
            }
        },
    };
    if let Some(profile) = find_cached_direct_loader_profile(runtime_root, "quilt", &instance.minecraft_version, &loader)? {
        return Ok(profile);
    }
    let url = format!(
        "https://meta.quiltmc.org/v3/versions/loader/{}/{}/profile/json",
        instance.minecraft_version, loader
    );
    let profile = fetch_json_with_retries(client, &[url], &format!("Quilt Loader {loader}"))?;
    cache_loader_profile(runtime_root, &profile)?;
    Ok(profile)
}

fn latest_loader_version(client: &Client, base: &str, minecraft: &str) -> Result<String, String> {
    let url = format!("{base}/{minecraft}");
    let values = fetch_json_with_retries(client, &[url], crate::locale::tr("список версий loader"))?;
    let items = values.as_array().ok_or_else(|| crate::locale::tr("Loader API вернул неожиданный ответ").to_string())?;
    for item in items {
        if let Some(version) = item.get("loader").and_then(|v| v.get("version")).and_then(Value::as_str)
            .or_else(|| item.get("version").and_then(Value::as_str))
        {
            return Ok(version.to_string());
        }
    }
    Err(crate::locale::formatted("Для Minecraft {minecraft} не найден подходящий loader", &[], &[("minecraft", format!("{}", minecraft))]))
}

fn fetch_json_with_retries(_client:&Client,urls:&[String],label:&str)->Result<Value,String>{
    let mut errors=vec![];
    for url in urls{for attempt in 1..=4u64{
        crate::downloads::check()?;
        match crate::network::stream::json::<Value>(url,"ImLauncher",&[],None){Ok(value)=>return Ok(value),Err(e)=>{if crate::downloads::is_cancelled_error(&e){return Err(e)}errors.push(format!("{url}, {attempt}/4: {e}"));}}
        if attempt<4{thread::sleep(Duration::from_millis(450*attempt));}
    }}Err(crate::locale::formatted("Не удалось получить {label}: {}", &[format!("{}", errors.join(" | "))], &[("label", format!("{}", label))]))
}

fn find_cached_any_loader_profile(runtime_root: &Path, token: &str, minecraft: &str) -> Result<Option<Value>, String> {
    let versions = runtime_root.join("versions");
    if !versions.is_dir() { return Ok(None); }
    let token = token.to_ascii_lowercase();
    let minecraft = minecraft.to_ascii_lowercase();
    let mut candidates = Vec::new();
    for entry in fs::read_dir(&versions).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.path().is_dir() { continue; }
        for file in fs::read_dir(entry.path()).map_err(|e| e.to_string())? {
            let path = file.map_err(|e| e.to_string())?.path();
            if !path.extension().and_then(|v| v.to_str()).is_some_and(|v| v.eq_ignore_ascii_case("json")) { continue; }
            let Ok(profile) = read_json(&path) else { continue; };
            let id = profile.get("id").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
            if id.contains(&token) && id.contains(&minecraft) { candidates.push((path, profile)); }
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(candidates.pop().map(|(_, profile)| profile))
}

fn find_cached_direct_loader_profile(
    runtime_root: &Path,
    token: &str,
    minecraft: &str,
    loader_version: &str,
) -> Result<Option<Value>, String> {
    let versions = runtime_root.join("versions");
    if !versions.is_dir() { return Ok(None); }
    let token = token.to_ascii_lowercase();
    let minecraft = minecraft.to_ascii_lowercase();
    let loader_version = loader_version.to_ascii_lowercase();
    for entry in fs::read_dir(&versions).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.path().is_dir() { continue; }
        for file in fs::read_dir(entry.path()).map_err(|e| e.to_string())? {
            let path = file.map_err(|e| e.to_string())?.path();
            if !path.extension().and_then(|v| v.to_str()).is_some_and(|v| v.eq_ignore_ascii_case("json")) { continue; }
            let Ok(profile) = read_json(&path) else { continue; };
            let id = profile.get("id").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
            if id.contains(&token) && id.contains(&minecraft) && id.contains(&loader_version) {
                return Ok(Some(profile));
            }
        }
    }
    Ok(None)
}

fn cache_loader_profile(runtime_root: &Path, profile: &Value) -> Result<(), String> {
    let id = profile.get("id").and_then(Value::as_str).unwrap_or("loader-profile");
    let dir = runtime_root.join("versions").join(id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(
        dir.join(format!("{id}.json")),
        serde_json::to_vec_pretty(profile).map_err(|e| e.to_string())?,
    ).map_err(|e| e.to_string())?;
    Ok(())
}

fn ensure_installer_profile(
    client: &Client,
    paths: &AppPaths,
    runtime_root: &Path,
    instance: &Instance,
    java: &Path,
    progress: &mut dyn FnMut(String),
) -> Result<Value, String> {
    let raw_version = instance.loader_version.as_deref()
        .ok_or_else(|| crate::locale::formatted("У сборки не определена версия {}", &[format!("{}", instance.loader.label())], &[]))?;
    let loader_version = normalize_loader_version(&instance.loader, &instance.minecraft_version, raw_version);

    if let Some(profile) = find_installed_loader_profile(runtime_root, &instance.loader, &loader_version)? {
        return Ok(profile);
    }

    let (urls, filename) = match &instance.loader {
        LoaderKind::Forge => {
            let coordinate_version = format!("{}-{}", instance.minecraft_version, loader_version);
            (
                vec![
                    format!("https://maven.minecraftforge.net/net/minecraftforge/forge/{0}/forge-{0}-installer.jar", coordinate_version),
                    format!("https://files.minecraftforge.net/maven/net/minecraftforge/forge/{0}/forge-{0}-installer.jar", coordinate_version),
                ],
                format!("forge-{coordinate_version}-installer.jar"),
            )
        }
        LoaderKind::NeoForge => (
            vec![format!("https://maven.neoforged.net/releases/net/neoforged/neoforge/{0}/neoforge-{0}-installer.jar", loader_version)],
            format!("neoforge-{loader_version}-installer.jar"),
        ),
        _ => return Err(crate::locale::tr("Для этого loader не используется installer").into()),
    };

    let installers = paths.cache.join("loaders");
    fs::create_dir_all(&installers).map_err(|e| e.to_string())?;
    let installer = installers.join(filename);
    if installer.is_file() && (!zip_file_is_readable(&installer) || (instance.loader == LoaderKind::NeoForge && crate::network::installer::verify(&installer, &loader_version).is_err())) {
        let _ = fs::remove_file(&installer);
        progress(crate::locale::formatted("Кэш installer {} повреждён — скачиваем заново…", &[format!("{}", instance.loader.label())], &[]));
    }
    if !installer.is_file() {
        progress(crate::locale::formatted("Скачиваем installer {}…", &[format!("{}", instance.loader.label())], &[]));
        download_file_with_fallbacks(client, &urls, &installer, None)?;
    }

    if instance.loader==LoaderKind::NeoForge {
        prefetch_installer_libraries(client,&installer,runtime_root,progress)?;
    }
    ensure_launcher_profiles(runtime_root)?;
    let console_java = console_java_path(java);
    fs::create_dir_all(&paths.logs).map_err(|e| e.to_string())?;
    let installer_log = paths.logs.join(format!("loader-installer-{}.log", instance.id));
    let mut installer_succeeded = false;
    let mut last_failure = String::new();

    for installer_attempt in 1..=3u64 {
        progress(crate::locale::formatted("Запускаем официальный {} installer • попытка {installer_attempt}/3…", &[format!("{}", instance.loader.label())], &[("installer_attempt", format!("{}", installer_attempt))]));
        let stdout_file = File::create(&installer_log).map_err(|e| crate::locale::formatted("Не удалось создать лог installer: {e}", &[], &[("e", format!("{}", e))]))?;
        let stderr_file = stdout_file.try_clone().map_err(|e| crate::locale::formatted("Не удалось открыть лог installer повторно: {e}", &[], &[("e", format!("{}", e))]))?;
        let mut command = Command::new(&console_java);
        command
            .arg("-jar")
            .arg(&installer)
            .arg("--installClient")
            .arg(runtime_root)
            .current_dir(runtime_root)
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));
        hide_console_window(&mut command);
        let mut child = command
            .spawn()
            .map_err(|e| crate::locale::formatted("Не удалось запустить installer через {}: {e}", &[format!("{}", console_java.display())], &[("e", format!("{}", e))]))?;

        let mut last_line = String::new();
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| crate::locale::formatted("Ошибка ожидания installer: {e}", &[], &[("e", format!("{}", e))]))? {
                break status;
            }
            if let Ok(bytes) = fs::read(&installer_log) {
                let text = String::from_utf8_lossy(&bytes);
                if let Some(line) = text.lines().rev().find(|line| !line.trim().is_empty()) {
                    let line = line.trim();
                    if line != last_line {
                        last_line = line.to_string();
                        progress(format!("{} installer: {}", instance.loader.label(), tail_text(line, 420)));
                    }
                }
            }
            thread::sleep(Duration::from_millis(350));
        };

        let installer_text = fs::read(&installer_log)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        if status.success() {
            installer_succeeded = true;
            break;
        }
        last_failure = installer_text.clone();
        if !looks_like_transient_network_failure(&installer_text) || installer_attempt == 3 {
            break;
        }
        progress(crate::locale::formatted("{} installer столкнулся с сетью. Повторяем автоматически…", &[format!("{}", instance.loader.label())], &[]));
        thread::sleep(Duration::from_millis(900 * installer_attempt));
    }

    if !installer_succeeded {
        return Err(crate::locale::formatted("{} installer завершился с ошибкой: {} (полный вывод: {})", &[format!("{}", instance.loader.label()), format!("{}", tail_text(&last_failure, 1400)), format!("{}", installer_log.display())], &[]));
    }
    progress(crate::locale::formatted("{} installer завершён. Проверяем созданный профиль…", &[format!("{}", instance.loader.label())], &[]));

    find_installed_loader_profile(runtime_root, &instance.loader, &loader_version)?
        .ok_or_else(|| crate::locale::formatted("Installer завершился успешно, но профиль {} {} не найден", &[format!("{}", instance.loader.label()), format!("{}", loader_version)], &[]))
}

/// Download processor/runtime dependencies before Java starts, using the same
/// retry, checksum and mirror policy as the rest of the launcher.
pub(crate) fn prefetch_installer_libraries(client:&Client,installer:&Path,root:&Path,progress:&mut dyn FnMut(String))->Result<(),String> {
    let file=File::open(installer).map_err(|e|e.to_string())?;
    let mut archive=ZipArchive::new(file).map_err(|e|e.to_string())?;
    let mut seen=std::collections::HashSet::new();
    for name in ["install_profile.json","version.json"] {
        let Ok(entry)=archive.by_name(name) else {continue;};
        let mut bytes=vec![];entry.take(8*1024*1024+1).read_to_end(&mut bytes).map_err(|e|e.to_string())?;
        if bytes.len()>8*1024*1024{return Err(crate::locale::tr("Слишком большой профиль установщика").into());}
        let profile:Value=serde_json::from_slice(&bytes).map_err(|e|e.to_string())?;
        for library in profile.get("libraries").and_then(Value::as_array).into_iter().flatten() {
            crate::downloads::check()?;
            let Some(artifact)=library.get("downloads").and_then(|v|v.get("artifact")) else {continue;};
            let Some(relative)=artifact.get("path").and_then(Value::as_str) else {continue;};
            let Some(url)=artifact.get("url").and_then(Value::as_str).filter(|v|!v.is_empty()) else {continue;};
            if !seen.insert(relative.to_string()){continue;}
            let safe=relative.replace('\\',"/");
            if safe.contains(':')||std::path::Path::new(&safe).components().any(|part|!matches!(part,std::path::Component::Normal(_))){return Err(crate::locale::tr("Некорректный путь библиотеки NeoForge").into());}
            if !url::Url::parse(url).is_ok_and(|u|u.scheme()=="https"){return Err(crate::locale::tr("Некорректный адрес библиотеки NeoForge").into());}
            progress(crate::locale::formatted("Готовим зависимости NeoForge: {relative}", &[], &[("relative", format!("{}", relative))]));
            ensure_download_entry(client,&root.join("libraries"),artifact)?;
        }
    }
    Ok(())
}

pub(crate) fn prepare_loader_only(paths:&AppPaths,instance:&Instance,progress:&mut dyn FnMut(String))->Result<Value,String> {
    let _download=crate::downloads::Scope::new(crate::locale::tr("Обновление загрузчика сборки"));
    let runtime_root=paths.runtime.join("minecraft");
    fs::create_dir_all(&runtime_root).map_err(|e|e.to_string())?;
    let client=crate::metadata_client()?;
    let base=ensure_vanilla_profile(&client,&runtime_root,&instance.minecraft_version,progress)?;
    let required=base.get("javaVersion").and_then(|v|v.get("majorVersion")).and_then(Value::as_u64).map(|v|v as u32);
    let settings=crate::performance::effective(paths,instance);
    let java=resolve_or_install_java(paths,instance,&settings,required,progress)?;
    let profile=match instance.loader {
        LoaderKind::Forge|LoaderKind::NeoForge=>ensure_installer_profile(&client,paths,&runtime_root,instance,&java,progress)?,
        LoaderKind::Fabric=>ensure_fabric_profile(&client,&runtime_root,instance,progress)?,
        LoaderKind::Quilt=>ensure_quilt_profile(&client,&runtime_root,instance,progress)?,
        _=>return Err(crate::locale::tr("У сборки нет обновляемого загрузчика").into()),
    };
    let merged=merge_profiles(&base,Some(&profile));
    let id=merged.get("id").and_then(Value::as_str).unwrap_or("loader");
    let natives=runtime_root.join("natives").join(sanitize_file_component(id));
    fs::create_dir_all(&natives).map_err(|e|e.to_string())?;
    ensure_libraries(&client,&runtime_root,&merged,&natives,progress)?;
    Ok(profile)
}

pub(crate) fn probe_download(url:&str,destination:&Path,expected:Option<&str>)->Result<(),String> {
    let client=crate::metadata_client()?;
    download_file_with_fallbacks(&client,&[url.to_string()],destination,expected)
}

fn zip_file_is_readable(path: &Path) -> bool {
    File::open(path).ok().and_then(|file| ZipArchive::new(file).ok()).is_some()
}

fn looks_like_transient_network_failure(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "connection reset",
        "connection timed out",
        "timed out",
        "unknownhost",
        "temporary failure",
        "remote host",
        "failed to connect",
        "connection refused",
        "ssl",
        "handshake",
        "http 429",
        "http 500",
        "http 502",
        "http 503",
        "http 504",
    ].iter().any(|needle| lower.contains(needle))
}

fn find_installed_loader_profile(runtime_root: &Path, loader: &LoaderKind, version: &str) -> Result<Option<Value>, String> {
    let versions = runtime_root.join("versions");
    if !versions.is_dir() { return Ok(None); }
    let token = match loader {
        LoaderKind::NeoForge => "neoforge",
        LoaderKind::Forge => "forge",
        _ => return Ok(None),
    };
    let mut candidates = Vec::new();
    for entry in fs::read_dir(&versions).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.path().is_dir() { continue; }
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if !lower.contains(token) || !lower.contains(&version.to_ascii_lowercase()) { continue; }
        let json_path = entry.path().join(format!("{name}.json"));
        if json_path.is_file() {
            candidates.push(json_path);
        } else {
            for file in fs::read_dir(entry.path()).map_err(|e| e.to_string())? {
                let path = file.map_err(|e| e.to_string())?.path();
                if path.extension().and_then(|v| v.to_str()).is_some_and(|v| v.eq_ignore_ascii_case("json")) {
                    candidates.push(path);
                }
            }
        }
    }
    candidates.sort();
    if let Some(path) = candidates.into_iter().next_back() {
        return read_json(&path).map(Some);
    }
    Ok(None)
}

fn normalize_loader_version(loader: &LoaderKind, minecraft: &str, raw: &str) -> String {
    let mut value = raw.trim().to_string();
    for prefix in ["net.minecraftforge:forge:", "net.neoforged:neoforge:"] {
        if let Some(rest) = value.strip_prefix(prefix) { value = rest.to_string(); }
    }
    match loader {
        LoaderKind::Forge => {
            for prefix in [format!("{minecraft}-forge-"), format!("{minecraft}-"), "forge-".into()] {
                if let Some(rest) = value.strip_prefix(&prefix) { value = rest.to_string(); break; }
            }
        }
        LoaderKind::NeoForge => {
            for prefix in [format!("{minecraft}-neoforge-"), "neoforge-".into()] {
                if let Some(rest) = value.strip_prefix(&prefix) { value = rest.to_string(); break; }
            }
        }
        LoaderKind::Fabric => {
            for prefix in ["fabric-loader-", "fabric-"] {
                if let Some(rest) = value.strip_prefix(prefix) { value = rest.to_string(); break; }
            }
        }
        LoaderKind::Quilt => {
            for prefix in ["quilt-loader-", "quilt-"] {
                if let Some(rest) = value.strip_prefix(prefix) { value = rest.to_string(); break; }
            }
        }
        _ => {}
    }
    value
}

fn library_identity(coordinate: &str) -> String {
    let coordinate = coordinate.split('@').next().unwrap_or(coordinate);
    let parts: Vec<_> = coordinate.split(':').collect();
    match parts.as_slice() {
        [group, artifact, _version, classifier, ..] => format!("{group}:{artifact}:{classifier}"),
        [group, artifact, ..] => format!("{group}:{artifact}"),
        _ => coordinate.to_string(),
    }
}

fn merge_profiles(base: &Value, loader: Option<&Value>) -> Value {
    let Some(loader) = loader else { return base.clone(); };
    let mut merged = base.clone();
    let Some(map) = merged.as_object_mut() else { return merged; };

    for key in ["id", "mainClass", "type", "jar", "javaVersion"] {
        if let Some(value) = loader.get(key) {
            map.insert(key.to_string(), value.clone());
        }
    }

    let base_libraries = base.get("libraries").and_then(Value::as_array).cloned().unwrap_or_default();
    let extra_libraries = loader.get("libraries").and_then(Value::as_array).cloned().unwrap_or_default();
    let extra_keys: HashSet<String> = extra_libraries.iter()
        .filter_map(|library| library.get("name").and_then(Value::as_str))
        .map(library_identity)
        .collect();
    let mut libraries: Vec<Value> = base_libraries.into_iter()
        .filter(|library| {
            let Some(name) = library.get("name").and_then(Value::as_str) else { return true; };
            !extra_keys.contains(&library_identity(name))
        })
        .collect();
    libraries.extend(extra_libraries);
    map.insert("libraries".into(), Value::Array(libraries));

    let mut arguments = base.get("arguments").and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(loader_args) = loader.get("arguments").and_then(Value::as_object) {
        for kind in ["jvm", "game"] {
            let mut values = arguments.get(kind).and_then(Value::as_array).cloned().unwrap_or_default();
            if let Some(extra) = loader_args.get(kind).and_then(Value::as_array) {
                values.extend(extra.iter().cloned());
            }
            arguments.insert(kind.into(), Value::Array(values));
        }
    }
    if !arguments.is_empty() {
        map.insert("arguments".into(), Value::Object(arguments));
    }

    if let Some(extra) = loader.get("minecraftArguments").and_then(Value::as_str) {
        let base_args = base.get("minecraftArguments").and_then(Value::as_str).unwrap_or("");
        map.insert("minecraftArguments".into(), Value::String(format!("{base_args} {extra}").trim().to_string()));
    }
    merged
}

fn ensure_libraries(
    client: &Client,
    runtime_root: &Path,
    profile: &Value,
    natives_dir: &Path,
    progress: &mut dyn FnMut(String),
) -> Result<Vec<PathBuf>, String> {
    let libraries_root = runtime_root.join("libraries");
    let libraries = profile.get("libraries").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut classpath = Vec::new();
    let mut downloaded = 0usize;

    for library in libraries {
        if !rules_allow(library.get("rules"), &FeatureContext::default()) {
            continue;
        }
        let name = library.get("name").and_then(Value::as_str).unwrap_or("unknown");
        if let Some(artifact) = library.get("downloads").and_then(|v| v.get("artifact")) {
            if let Some(path) = ensure_download_entry(client, &libraries_root, artifact)? {
                classpath.push(path);
                downloaded += 1;
            }
        } else if name != "unknown" {
            let relative = maven_relative_path(name)?;
            let destination = libraries_root.join(&relative);
            if !destination.is_file() {
                let base = library.get("url").and_then(Value::as_str).unwrap_or("https://libraries.minecraft.net/");
                let url = format!("{}{}", base.trim_end_matches('/').to_string() + "/", relative.replace('\\', "/"));
                let sha1 = library.get("sha1").and_then(Value::as_str);
                download_file(client, &url, &destination, sha1)?;
            }
            classpath.push(destination);
            downloaded += 1;
        }

        if let Some(natives) = library.get("natives").and_then(Value::as_object) {
            let os = os_name();
            if let Some(template) = natives.get(os).and_then(Value::as_str) {
                let classifier = template.replace("${arch}", if cfg!(target_pointer_width = "64") { "64" } else { "32" });
                if let Some(entry) = library.get("downloads")
                    .and_then(|v| v.get("classifiers"))
                    .and_then(|v| v.get(&classifier))
                {
                    if let Some(native_jar) = ensure_download_entry(client, &libraries_root, entry)? {
                        extract_native_jar(&native_jar, natives_dir, library.get("extract"))?;
                    }
                }
            }
        }
    }
    progress(crate::locale::formatted("Библиотеки готовы: {downloaded} записей classpath.", &[], &[("downloaded", format!("{}", downloaded))]));
    Ok(classpath)
}

fn ensure_download_entry(client: &Client, root: &Path, entry: &Value) -> Result<Option<PathBuf>, String> {
    let Some(relative) = entry.get("path").and_then(Value::as_str) else { return Ok(None); };
    let Some(url) = entry.get("url").and_then(Value::as_str) else { return Ok(None); };
    let sha1 = entry.get("sha1").and_then(Value::as_str);
    let destination = root.join(relative.replace('/', &std::path::MAIN_SEPARATOR.to_string()));
    if needs_download(&destination, sha1)? {
        download_file(client, url, &destination, sha1)?;
    }
    Ok(Some(destination))
}

fn extract_native_jar(jar: &Path, destination: &Path, extract: Option<&Value>) -> Result<(), String> {
    let file = File::open(jar).map_err(|e| e.to_string())?;
    let mut zip = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut excluded = vec!["META-INF/".to_string()];
    if let Some(items) = extract.and_then(|v| v.get("exclude")).and_then(Value::as_array) {
        excluded.extend(items.iter().filter_map(Value::as_str).map(ToOwned::to_owned));
    }
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).map_err(|e| e.to_string())?;
        let name = entry.name().replace('\\', "/");
        if entry.is_dir() || excluded.iter().any(|prefix| name.starts_with(prefix)) {
            continue;
        }
        let Some(safe) = entry.enclosed_name() else { continue; };
        let target = destination.join(safe.file_name().unwrap_or_default());
        let mut out = File::create(&target).map_err(|e| e.to_string())?;
        io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn ensure_assets(
    client: &Client,
    runtime_root: &Path,
    profile: &Value,
    game_dir: &Path,
    progress: &mut dyn FnMut(String),
) -> Result<(), String> {
    let Some(index) = profile.get("assetIndex") else { return Ok(()); };
    let id = index.get("id").and_then(Value::as_str)
        .or_else(|| profile.get("assets").and_then(Value::as_str))
        .unwrap_or("legacy");
    let Some(url) = index.get("url").and_then(Value::as_str) else { return Ok(()); };
    let sha1 = index.get("sha1").and_then(Value::as_str);
    let indexes = runtime_root.join("assets").join("indexes");
    fs::create_dir_all(&indexes).map_err(|e| e.to_string())?;
    let index_file = indexes.join(format!("{id}.json"));
    if needs_download(&index_file, sha1)? {
        progress(crate::locale::tr("Assets: загружаем индекс…").into());
        download_file(client, url, &index_file, sha1)?;
    }
    let asset_index = read_json(&index_file)?;
    let objects = asset_index.get("objects").and_then(Value::as_object)
        .ok_or_else(|| crate::locale::tr("Asset index не содержит objects").to_string())?;
    let objects_root = runtime_root.join("assets").join("objects");
    fs::create_dir_all(&objects_root).map_err(|e| e.to_string())?;

    #[derive(Clone)]
    struct AssetTask {
        logical_name: String,
        hash: String,
        destination: PathBuf,
    }

    let virtual_mode = asset_index.get("virtual").and_then(Value::as_bool) == Some(true);
    let resources_mode = asset_index.get("map_to_resources").and_then(Value::as_bool) == Some(true);
    let mut all_tasks = Vec::with_capacity(objects.len());
    let mut missing = Vec::new();
    let mut missing_hashes = HashSet::new();
    let legacy_asset_roots = known_minecraft_asset_roots(&objects_root);
    let mut reused_from_existing_launchers = 0usize;
    for (logical_name, object) in objects {
        let Some(hash) = object.get("hash").and_then(Value::as_str) else { continue; };
        if hash.len() < 2 { continue; }
        let destination = objects_root.join(&hash[..2]).join(hash);
        let task = AssetTask {
            logical_name: logical_name.clone(),
            hash: hash.to_string(),
            destination: destination.clone(),
        };
        let expected_size = object.get("size").and_then(Value::as_u64);
        let mut cache_valid = destination.is_file() && expected_size.map(|size| {
            destination.metadata().map(|meta| meta.len() == size).unwrap_or(false)
        }).unwrap_or(true);
        if !cache_valid {
            for root in &legacy_asset_roots {
                let source = root.join(&hash[..2]).join(hash);
                let source_valid = source.is_file() && expected_size.map(|size| {
                    source.metadata().map(|meta| meta.len() == size).unwrap_or(false)
                }).unwrap_or(true);
                if !source_valid { continue; }
                if let Some(parent) = destination.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
                if fs::hard_link(&source, &destination).is_err() {
                    fs::copy(&source, &destination).map_err(|e| e.to_string())?;
                }
                reused_from_existing_launchers += 1;
                cache_valid = true;
                break;
            }
        }
        if !cache_valid && missing_hashes.insert(hash.to_string()) {
            missing.push(task.clone());
        }
        all_tasks.push(task);
    }

    if reused_from_existing_launchers > 0 {
        progress(crate::locale::formatted("Assets: переиспользовано {reused_from_existing_launchers} файлов из кэша другого Minecraft-лаунчера.", &[], &[("reused_from_existing_launchers", format!("{}", reused_from_existing_launchers))]));
    }

    if missing.is_empty() {
        progress(crate::locale::formatted("Assets: общий кэш готов — {} файлов, загрузка не нужна.", &[format!("{}", all_tasks.len())], &[]));
    } else {
        let missing = Arc::new(missing);
        let next = Arc::new(AtomicUsize::new(0));
        let worker_count = crate::network::parallel_downloads().min(missing.len().max(1));
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        let total_missing = missing.len();
        progress(crate::locale::formatted("Assets: нужно скачать {total_missing} из {} файлов • {worker_count} потоков.", &[format!("{}", all_tasks.len())], &[("total_missing", format!("{}", total_missing)), ("worker_count", format!("{}", worker_count))]));

        let cancellation=crate::downloads::current();
        thread::scope(|scope| {
            for _ in 0..worker_count {
                let cancellation=cancellation.clone();
                let tx = tx.clone();
                let tasks = Arc::clone(&missing);
                let next = Arc::clone(&next);
                let client = client.clone();
                scope.spawn(move || {let _scope=crate::downloads::Scope::inherit(cancellation);loop {
                    if crate::downloads::cancelled(){break;}
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= tasks.len() { break; }
                    let task = &tasks[index];
                    let object_url = format!("https://resources.download.minecraft.net/{}/{}", &task.hash[..2], task.hash);
                    let result = download_file(&client, &object_url, &task.destination, Some(&task.hash));
                    if tx.send(result).is_err() { break; }
                }});
            }
            drop(tx);

            let mut first_error = None;
            for completed in 1..=total_missing {
                match rx.recv() {
                    Ok(Ok(())) => {
                        if completed == total_missing || completed % 25 == 0 {
                            let percent = completed * 100 / total_missing.max(1);
                            progress(crate::locale::formatted("Assets: {completed}/{total_missing} новых файлов • {percent}%", &[], &[("completed", format!("{}", completed)), ("total_missing", format!("{}", total_missing)), ("percent", format!("{}", percent))]));
                        }
                    }
                    Ok(Err(err)) => {
                        if first_error.is_none() { first_error = Some(err); }
                    }
                    Err(err) => {
                        if first_error.is_none() { first_error = Some(crate::locale::formatted("Поток загрузки assets завершился: {err}", &[], &[("err", format!("{}", err))])); }
                        break;
                    }
                }
            }
            crate::downloads::check()?;
            if let Some(err) = first_error { Err(err) } else { Ok(()) }
        })?;
    }

    if virtual_mode || resources_mode {
        progress(crate::locale::tr("Assets: создаём совместимые ссылки для старых версий…").into());
        for task in &all_tasks {
            if virtual_mode {
                materialize_asset(&task.destination, &runtime_root.join("assets").join("virtual").join(id).join(&task.logical_name))?;
            }
            if resources_mode {
                materialize_asset(&task.destination, &game_dir.join("resources").join(&task.logical_name))?;
            }
        }
    }
    Ok(())
}

fn known_minecraft_asset_roots(own_objects_root: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(appdata) = env::var("APPDATA") {
        roots.push(PathBuf::from(appdata).join(".minecraft").join("assets").join("objects"));
    }
    if let Some(home) = dirs::home_dir() {
        roots.push(home.join(".minecraft").join("assets").join("objects"));
    }
    roots.retain(|root| root.is_dir() && root != own_objects_root);
    roots.sort();
    roots.dedup();
    roots
}

fn ensure_logging_config(client: &Client, runtime_root: &Path, profile: &Value) -> Result<Vec<String>, String> {
    let Some(client_logging) = profile.get("logging").and_then(|v| v.get("client")) else {
        return Ok(Vec::new());
    };
    let Some(file) = client_logging.get("file") else { return Ok(Vec::new()); };
    let Some(id) = file.get("id").and_then(Value::as_str) else { return Ok(Vec::new()); };
    let Some(url) = file.get("url").and_then(Value::as_str) else { return Ok(Vec::new()); };
    let sha1 = file.get("sha1").and_then(Value::as_str);
    let destination = runtime_root.join("assets").join("log_configs").join(id);
    if needs_download(&destination, sha1)? {
        download_file(client, url, &destination, sha1)?;
    }
    let Some(argument) = client_logging.get("argument").and_then(Value::as_str) else {
        return Ok(Vec::new());
    };
    Ok(vec![argument.replace("${path}", &destination.to_string_lossy())])
}

fn materialize_asset(source: &Path, destination: &Path) -> Result<(), String> {
    if destination.is_file() { return Ok(()); }
    if let Some(parent) = destination.parent() { fs::create_dir_all(parent).map_err(|e| e.to_string())?; }
    if fs::hard_link(source, destination).is_err() {
        fs::copy(source, destination).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn build_launch_args(
    runtime_root: &Path,
    profile: &Value,
    instance: &Instance,
    settings: &LaunchSettings,
    account: &OfflineProfile,
    natives_dir: &Path,
    classpath: &str,
    version_id: &str,
    logging_args: &[String],
    java_major:u32,
    profile_properties_json: Option<&str>,
) -> Result<Vec<String>, String> {
    let assets_root = runtime_root.join("assets");
    let assets_index = profile.get("assetIndex").and_then(|v| v.get("id")).and_then(Value::as_str)
        .or_else(|| profile.get("assets").and_then(Value::as_str)).unwrap_or("legacy");
    let libraries = runtime_root.join("libraries");
    let mut vars = HashMap::new();
    vars.insert("auth_player_name", account.name.clone());
    vars.insert("version_name", version_id.to_string());
    vars.insert("game_directory", instance.game_dir.to_string_lossy().to_string());
    vars.insert("assets_root", assets_root.to_string_lossy().to_string());
    vars.insert("assets_index_name", assets_index.to_string());
    vars.insert("auth_uuid", account.minecraft_uuid.replace('-', ""));
    vars.insert("auth_access_token", "0".into());
    // Offline launches still receive the placeholders used by newer Mojang
    // version profiles. Keeping them explicit avoids leaking an unresolved
    // ${user_properties}/${profile_properties} token into the game command.
    vars.insert("user_properties", "{}".into());
    vars.insert("profile_properties", profile_properties_json.unwrap_or("{}").to_string());
    vars.insert("clientid", "".into());
    vars.insert("auth_xuid", "".into());
    vars.insert("user_type", "legacy".into());
    vars.insert("version_type", "ImLauncher".into());
    vars.insert("natives_directory", natives_dir.to_string_lossy().to_string());
    vars.insert("launcher_name", "ImLauncher".into());
    vars.insert("launcher_version", env!("CARGO_PKG_VERSION").into());
    vars.insert("classpath", classpath.to_string());
    vars.insert("classpath_separator", if cfg!(windows) { ";".into() } else { ":".into() });
    vars.insert("library_directory", libraries.to_string_lossy().to_string());
    vars.insert("resolution_width", settings.resolution_width.to_string());
    vars.insert("resolution_height", settings.resolution_height.to_string());

    let features = FeatureContext {
        custom_resolution: true,
        demo_user: false,
        quick_play: false,
    };
    let mut jvm = profile.get("arguments").and_then(|v| v.get("jvm"))
        .and_then(Value::as_array)
        .map(|items| flatten_arguments(items, &features, &vars))
        .unwrap_or_default();
    if jvm.is_empty() {
        jvm.push(format!("-Djava.library.path={}", natives_dir.to_string_lossy()));
    }
    normalize_classpath_args(&mut jvm, classpath);
    jvm.insert(0, format!("-Xmx{}M", settings.max_memory_mb));
    jvm.insert(0, format!("-Xms{}M", settings.min_memory_mb.min(settings.max_memory_mb)));
    crate::gc::apply(&mut jvm,settings,java_major)?;
    crate::performance::merge_jvm_args(&mut jvm, settings)?;
    jvm.extend(logging_args.iter().cloned());

    let main_class = profile.get("mainClass").and_then(Value::as_str)
        .ok_or_else(|| crate::locale::tr("Version JSON не содержит mainClass").to_string())?;
    let mut game = if let Some(items) = profile.get("arguments").and_then(|v| v.get("game")).and_then(Value::as_array) {
        flatten_arguments(items, &features, &vars)
    } else if let Some(legacy) = profile.get("minecraftArguments").and_then(Value::as_str) {
        split_legacy_arguments(legacy).into_iter().map(|v| substitute(&v, &vars)).collect()
    } else {
        Vec::new()
    };

    if settings.fullscreen && !game.iter().any(|arg| arg == "--fullscreen") {
        game.push("--fullscreen".into());
    }
    if !game.iter().any(|arg| arg == "--width") {
        game.extend(["--width".into(), settings.resolution_width.to_string()]);
    }
    if !game.iter().any(|arg| arg == "--height") {
        game.extend(["--height".into(), settings.resolution_height.to_string()]);
    }

    let mut args = jvm.into_iter().map(|v| substitute(&v, &vars)).collect::<Vec<_>>();
    args.push(main_class.to_string());
    args.extend(game.into_iter().map(|v| substitute(&v, &vars)));
    Ok(args)
}

fn flatten_arguments(items: &[Value], features: &FeatureContext, vars: &HashMap<&str, String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        if let Some(text) = item.as_str() {
            out.push(substitute(text, vars));
            continue;
        }
        let Some(object) = item.as_object() else { continue; };
        if !rules_allow(object.get("rules"), features) { continue; }
        match object.get("value").or_else(||object.get("values")) {
            Some(Value::String(text)) => out.push(substitute(text, vars)),
            Some(Value::Array(values)) => out.extend(values.iter().filter_map(Value::as_str).map(|v| substitute(v, vars))),
            _ => {}
        }
    }
    out
}

#[derive(Debug, Clone, Copy)]
struct FeatureContext {
    custom_resolution: bool,
    demo_user: bool,
    quick_play: bool,
}

impl Default for FeatureContext {
    fn default() -> Self {
        Self { custom_resolution: false, demo_user: false, quick_play: false }
    }
}

fn rules_allow(rules: Option<&Value>, features: &FeatureContext) -> bool {
    let Some(rules) = rules.and_then(Value::as_array) else { return true; };
    if rules.is_empty() { return true; }
    let mut allowed = false;
    for rule in rules {
        if rule_matches(rule, features) {
            allowed = rule.get("action").and_then(Value::as_str) == Some("allow");
        }
    }
    allowed
}

fn rule_matches(rule: &Value, features: &FeatureContext) -> bool {
    if let Some(os) = rule.get("os").and_then(Value::as_object) {
        if let Some(name) = os.get("name").and_then(Value::as_str) {
            if name != os_name() { return false; }
        }
        if let Some(arch) = os.get("arch").and_then(Value::as_str) {
            let current = env::consts::ARCH;
            let compatible = arch == current
                || (arch == "x86" && current == "x86")
                || (arch.contains("64") && current.contains("64"));
            if !compatible { return false; }
        }
        if let Some(pattern) = os.get("version").and_then(Value::as_str) {
            // std does not expose a reliable cross-platform OS version. If a
            // caller supplies one, evaluate the Mojang regex; otherwise do not
            // reject a library merely because Windows reports `Windows_NT`.
            if let Ok(version) = env::var("IMLAUNCHER_OS_VERSION") {
                if let Ok(regex) = Regex::new(pattern) {
                    if !regex.is_match(&version) { return false; }
                }
            }
        }
    }
    if let Some(required) = rule.get("features").and_then(Value::as_object) {
        for (name, expected) in required {
            let expected = expected.as_bool().unwrap_or(false);
            let actual = match name.as_str() {
                "has_custom_resolution" => features.custom_resolution,
                "is_demo_user" => features.demo_user,
                "has_quick_plays_support" | "has_quick_play_support" => features.quick_play,
                _ => false,
            };
            if actual != expected { return false; }
        }
    }
    true
}

fn substitute(input: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = input.to_string();
    for (key, value) in vars {
        out = out.replace(&format!("${{{key}}}"), value);
    }
    out
}

fn split_legacy_arguments(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escape = false;
    for ch in input.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q { quote = None; } else { current.push(ch); }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            if !current.is_empty() { out.push(std::mem::take(&mut current)); }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() { out.push(current); }
    out
}

fn console_java_path(java: &Path) -> PathBuf {
    if cfg!(windows) && java.file_name().and_then(|v| v.to_str()).is_some_and(|v| v.eq_ignore_ascii_case("javaw.exe")) {
        let sibling = java.with_file_name("java.exe");
        if sibling.is_file() { return sibling; }
    }
    java.to_path_buf()
}

fn ensure_launcher_profiles(runtime_root: &Path) -> Result<(), String> {
    let file = runtime_root.join("launcher_profiles.json");
    if !file.is_file() {
        fs::write(file, serde_json::to_vec_pretty(&json!({
            "profiles": {},
            "settings": {},
            "version": 3
        })).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_launch_report(
    paths: &AppPaths,
    instance: &Instance,
    profile: &OfflineProfile,
    java: &Path,
    args: &[String],
    version_id: &str,
    diagnostics: &[String],
) -> Result<(), String> {
    fs::create_dir_all(&paths.logs).map_err(|e| e.to_string())?;
    let mut text = String::new();
    text.push_str("ImLauncher launch report\n");
    text.push_str(&format!("version: {}\n",env!("CARGO_PKG_VERSION")));
    text.push_str(&format!("instance: {}\n", instance.name));
    text.push_str(&format!("minecraft: {}\n", instance.minecraft_version));
    text.push_str(&format!("loader: {}\n", instance.loader.label()));
    text.push_str(&format!("loader_version: {}\n", instance.loader_version.as_deref().unwrap_or("auto/none")));
    text.push_str(&format!("resolved_version: {version_id}\n"));
    text.push_str(&format!("java: {}\n", java.display()));
    text.push_str(&format!("game_dir: {}\n", instance.game_dir.display()));
    text.push_str(&format!("profile: {}\n", profile.name));
    text.push_str("diagnostics:\n");
    for line in diagnostics {
        text.push_str("  ");
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("java_command:\n  ");
    text.push_str(&render_command_for_report(java, args));
    text.push('\n');
    text.push_str("arguments:\n");
    let mut redact_next = false;
    for arg in args {
        // Offline mode currently uses a dummy token, but keep the report safe
        // if authenticated profiles are introduced later.
        if redact_next {
            text.push_str("  <redacted>\n");
            redact_next = false;
            continue;
        }
        let lower = arg.to_ascii_lowercase();
        if lower == "--accesstoken" || lower == "--clientid" || lower == "--xuid" {
            text.push_str("  ");
            text.push_str(arg);
            text.push('\n');
            redact_next = true;
            continue;
        }
        text.push_str("  ");
        text.push_str(arg);
        text.push('\n');
    }
    fs::write(paths.logs.join("launch-last.txt"), text).map_err(|e| e.to_string())
}

fn read_json(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

fn download_file(client: &Client, url: &str, destination: &Path, sha1: Option<&str>) -> Result<(), String> {
    download_file_with_fallbacks(client, &[url.to_string()], destination, sha1)
}

fn download_file_with_fallbacks(_client:&Client,urls:&[String],destination:&Path,sha1:Option<&str>)->Result<(),String>{
    crate::downloads::check()?;if let Some(parent)=destination.parent(){fs::create_dir_all(parent).map_err(|e|e.to_string())?;}
    let temp=destination.with_extension(format!("{}.part",uuid::Uuid::new_v4()));let mut errors=vec![];
    let recovered=if sha1.is_none(){urls.first().and_then(|url|crate::network::official_installer_sha1(url))}else{None};
    let sha1=sha1.or(recovered.as_deref());
    let sources = urls.iter().flat_map(|url| crate::network::installer::sources(url,sha1.is_some())).collect::<Vec<_>>();
    for attempt in 1..=2u64{for url in &sources{
        crate::downloads::check()?;
        let result=(|| -> Result<(),String>{
            crate::network::stream::download_to_path(url,"ImLauncher",&temp,2*1024*1024*1024,&mut|_,_|{})?;
            crate::downloads::check()?;if let Some(expected)=sha1{if !sha1_file(&temp)?.eq_ignore_ascii_case(expected){return Err(crate::locale::tr("SHA-1 скачанного файла не совпала").into());}}
            if let Some(version)=urls.first().and_then(|url|crate::network::installer::version(url)){crate::network::installer::verify(&temp,&version)?;}
            crate::downloads::check()?;fs::rename(&temp,destination).map_err(|e|e.to_string())?;crate::network::installer::record_success(url);Ok(())
        })();
        match result{Ok(())=>return Ok(()),Err(e)=>{let _=fs::remove_file(&temp);if crate::downloads::is_cancelled_error(&e){return Err(e)}errors.push(format!("{url}, {attempt}/2: {e}"));}}
        if attempt<2{thread::sleep(Duration::from_millis(300*attempt));}
    }}Err(crate::locale::formatted("Не удалось скачать {}: {}", &[format!("{}", destination.display()), format!("{}", errors.join(" | "))], &[]))
}

fn describe_network_error(err: &reqwest::Error) -> String {
    crate::network::describe_reqwest_error(err)
}

fn needs_download(path: &Path, sha1: Option<&str>) -> Result<bool, String> {
    if !path.is_file() { return Ok(true); }
    if let Some(expected) = sha1 {
        return Ok(!sha1_file(path)?.eq_ignore_ascii_case(expected));
    }
    Ok(false)
}

fn sha1_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha1::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 { break; }
        hash.update(&buffer[..count]);
    }
    Ok(hex::encode(hash.finalize()))
}

fn maven_relative_path(coordinate: &str) -> Result<String, String> {
    let (coordinate, extension) = coordinate.split_once('@').map(|(a, b)| (a, b)).unwrap_or((coordinate, "jar"));
    let parts: Vec<_> = coordinate.split(':').collect();
    if parts.len() < 3 {
        return Err(crate::locale::formatted("Некорректная Maven coordinate: {coordinate}", &[], &[("coordinate", format!("{}", coordinate))]));
    }
    let group = parts[0].replace('.', "/");
    let artifact = parts[1];
    let version = parts[2];
    let classifier = parts.get(3).map(|v| format!("-{v}")).unwrap_or_default();
    Ok(format!("{group}/{artifact}/{version}/{artifact}-{version}{classifier}.{extension}"))
}

fn os_name() -> &'static str {
    if cfg!(windows) { "windows" }
    else if cfg!(target_os = "macos") { "osx" }
    else { "linux" }
}

fn normalized_path_key(path: &Path) -> String {
    let normalized = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut text = normalized.to_string_lossy().replace('\\', "/");
    if cfg!(windows) {
        text.make_ascii_lowercase();
    }
    text
}

fn dedup_paths(paths: &mut Vec<PathBuf>) {
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(normalized_path_key(path)));
}

fn join_path_list(paths: &[PathBuf], label: &str) -> Result<String, String> {
    env::join_paths(paths.iter())
        .map(|value| value.to_string_lossy().to_string())
        .map_err(|e| crate::locale::formatted("Не удалось сформировать {label}: {e}", &[], &[("label", format!("{}", label)), ("e", format!("{}", e))]))
}

fn sanitize_module_path_args(args: &mut Vec<String>, excluded: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let excluded_key = excluded.map(normalized_path_key);
    let mut collected = Vec::new();
    let mut cleaned = Vec::with_capacity(args.len());
    let mut insertion = None;
    let mut index = 0usize;

    while index < args.len() {
        let arg = &args[index];
        if arg == "--module-path" || arg == "-p" {
            insertion.get_or_insert(cleaned.len());
            if let Some(value) = args.get(index + 1) {
                collected.extend(env::split_paths(value));
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        if let Some(value) = arg.strip_prefix("--module-path=").or_else(|| arg.strip_prefix("-p=")) {
            insertion.get_or_insert(cleaned.len());
            collected.extend(env::split_paths(value));
            index += 1;
            continue;
        }
        cleaned.push(arg.clone());
        index += 1;
    }

    let Some(insertion) = insertion else {
        return Ok(Vec::new());
    };

    if let Some(key) = excluded_key.as_deref() {
        collected.retain(|path| normalized_path_key(path) != key);
    }
    dedup_paths(&mut collected);

    if !collected.is_empty() {
        let joined = join_path_list(&collected, "module-path")?;
        let insertion = insertion.min(cleaned.len());
        cleaned.insert(insertion, "--module-path".into());
        cleaned.insert(insertion + 1, joined);
    }
    *args = cleaned;
    Ok(collected)
}

fn normalize_classpath_args(jvm: &mut Vec<String>, classpath: &str) {
    let mut cleaned = Vec::with_capacity(jvm.len() + 2);
    let mut index = 0usize;
    let mut first_index = None;
    while index < jvm.len() {
        let arg = &jvm[index];
        if arg == "-cp" || arg == "-classpath" || arg == "--class-path" {
            first_index.get_or_insert(cleaned.len());
            index += 2.min(jvm.len().saturating_sub(index));
            continue;
        }
        if arg.starts_with("--class-path=") {
            first_index.get_or_insert(cleaned.len());
            index += 1;
            continue;
        }
        cleaned.push(arg.clone());
        index += 1;
    }
    let insertion = first_index.unwrap_or(cleaned.len()).min(cleaned.len());
    cleaned.insert(insertion, "-cp".into());
    cleaned.insert(insertion + 1, classpath.to_string());
    *jvm = cleaned;
}

fn detect_launch_target(profile: &Value) -> Option<String> {
    let mut tokens = Vec::new();
    if let Some(items) = profile.get("arguments").and_then(|value| value.get("game")).and_then(Value::as_array) {
        for item in items {
            if let Some(text) = item.as_str() {
                tokens.push(text.to_string());
                continue;
            }
            let Some(object) = item.as_object() else { continue; };
            match object.get("value").or_else(||object.get("values")) {
                Some(Value::String(text)) => tokens.push(text.clone()),
                Some(Value::Array(values)) => tokens.extend(values.iter().filter_map(Value::as_str).map(ToOwned::to_owned)),
                _ => {}
            }
        }
    }
    if let Some(legacy) = profile.get("minecraftArguments").and_then(Value::as_str) {
        tokens.extend(split_legacy_arguments(legacy));
    }
    for (index, token) in tokens.iter().enumerate() {
        if token == "--launchTarget" {
            if let Some(value) = tokens.get(index + 1) {
                return Some(value.clone());
            }
        }
        if let Some(value) = token.strip_prefix("--launchTarget=") {
            if !value.trim().is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn jar_contains_minecraft_client(path: &Path) -> bool {
    let is_jar = path.extension().and_then(|value| value.to_str())
        .map(|value| value.eq_ignore_ascii_case("jar"))
        .unwrap_or(false);
    if !is_jar {
        return false;
    }
    let Ok(file) = File::open(path) else { return false; };
    let Ok(mut zip) = ZipArchive::new(file) else { return false; };
    let found = zip.by_name("net/minecraft/client/Minecraft.class").is_ok();
    found
}

fn append_launcher_diagnostics(paths: &AppPaths, lines: &[String]) -> Result<(), String> {
    let path = paths.logs.join("launcher.log");
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    for line in lines {
        writeln!(file, "{line}").map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn render_command_for_report(java: &Path, args: &[String]) -> String {
    let mut pieces = vec![quote_command_arg(&java.to_string_lossy())];
    let mut redact_next = false;
    for arg in args {
        if redact_next {
            pieces.push("<redacted>".into());
            redact_next = false;
            continue;
        }
        let lower = arg.to_ascii_lowercase();
        pieces.push(quote_command_arg(arg));
        if lower == "--accesstoken" || lower == "--clientid" || lower == "--xuid" {
            redact_next = true;
        }
    }
    pieces.join(" ")
}

fn quote_command_arg(value: &str) -> String {
    if value.chars().any(char::is_whitespace) || value.contains('"') {
        format!("\"{}\"", value.replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

fn sanitize_file_component(value: &str) -> String {
    value.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect()
}

fn tail_text(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars { return text.to_string(); }
    chars[chars.len() - max_chars..].iter().collect()
}

#[cfg(test)]
mod launch_path_tests {
    use super::*;
    use crate::core::models::InstanceSource;
    use uuid::Uuid;

    fn instance(loader: LoaderKind) -> Instance {
        Instance {
            id: Uuid::nil(),
            name: "test".into(),
            minecraft_version: "future-version".into(),
            loader,
            loader_version: Some("test-loader".into()),
            game_dir: PathBuf::from("instance"),
            icon_path: None,
            java_path: None,
            memory_mb: 4096,
            launch: LaunchSettings::default(),
            source: InstanceSource::Native,
            mods: Vec::new(),
        }
    }

    #[test]
    fn forgeclient_excludes_vanilla_version_jar_without_version_hardcode() {
        let profile = json!({
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": { "game": ["--launchTarget", "forgeclient"] }
        });
        let policy = LaunchPathPolicy::detect(&instance(LoaderKind::Forge), &profile);
        assert_eq!(policy.target, "forgeclient");
        assert!(policy.exclude_vanilla_version_jar);
    }

    #[test]
    fn fabric_keeps_vanilla_version_jar_even_with_client_like_target() {
        let profile = json!({
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "arguments": { "game": ["--launchTarget", "fabricclient"] }
        });
        let policy = LaunchPathPolicy::detect(&instance(LoaderKind::Fabric), &profile);
        assert!(!policy.exclude_vanilla_version_jar);
    }

    #[test]
    fn vanilla_keeps_version_jar() {
        let profile = json!({ "mainClass": "net.minecraft.client.main.Main" });
        let policy = LaunchPathPolicy::detect(&instance(LoaderKind::Vanilla), &profile);
        assert!(!policy.exclude_vanilla_version_jar);
    }

    #[test]
    fn launch_target_can_be_read_from_legacy_arguments() {
        let profile = json!({ "minecraftArguments": "--username ${auth_player_name} --launchTarget forgeclient" });
        assert_eq!(detect_launch_target(&profile).as_deref(), Some("forgeclient"));
    }

    #[test]
    fn path_dedup_removes_identical_entries() {
        let mut paths = vec![PathBuf::from("a.jar"), PathBuf::from("a.jar"), PathBuf::from("b.jar")];
        dedup_paths(&mut paths);
        assert_eq!(paths.len(), 2);
    }

    #[test]
    fn forge_policy_strips_version_jar_even_if_an_earlier_stage_added_it() {
        let profile = json!({
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "arguments": { "game": ["--launchTarget", "forgeclient"] }
        });
        let policy = LaunchPathPolicy::detect(&instance(LoaderKind::Forge), &profile);
        let client_jar = PathBuf::from("runtime/minecraft/versions/future-version/future-version.jar");
        let mut entries = vec![
            PathBuf::from("libraries/example.jar"),
            client_jar.clone(),
            client_jar.clone(),
        ];
        if policy.exclude_vanilla_version_jar {
            let vanilla_key = normalized_path_key(&client_jar);
            entries.retain(|path| normalized_path_key(path) != vanilla_key);
        }
        dedup_paths(&mut entries);
        assert_eq!(entries, vec![PathBuf::from("libraries/example.jar")]);
    }

    #[test]
    fn classpath_flags_are_collapsed_to_one() {
        let mut jvm = vec![
            "-Dexample=true".into(),
            "-cp".into(),
            "old-a".into(),
            "--class-path=old-b".into(),
        ];
        normalize_classpath_args(&mut jvm, "final-classpath");
        assert_eq!(jvm.iter().filter(|value| value.as_str() == "-cp").count(), 1);
        assert!(jvm.iter().any(|value| value == "final-classpath"));
        assert!(!jvm.iter().any(|value| value.contains("old-a") || value.contains("old-b")));
    }

    #[test]
    fn module_path_is_deduped_and_can_exclude_vanilla_jar() {
        let vanilla = PathBuf::from("versions").join("x").join("x.jar");
        let bootstrap = PathBuf::from("libraries").join("bootstrap.jar");
        let joined = env::join_paths([vanilla.clone(), bootstrap.clone(), bootstrap.clone()]).unwrap();
        let mut args = vec![
            "--module-path".into(),
            joined.to_string_lossy().to_string(),
            "example.Main".into(),
        ];
        let entries = sanitize_module_path_args(&mut args, Some(&vanilla)).unwrap();
        assert_eq!(entries, vec![bootstrap]);
        assert_eq!(args.iter().filter(|value| value.as_str() == "--module-path").count(), 1);
    }
}

#[cfg(test)]mod tlauncher_arguments_tests{
 use super::*;
 #[test]fn values_arrays_keep_arguments_and_feature_rules(){let items=vec![json!({"values":["--username","${auth_player_name}"],"rules":[]}),json!({"values":["--demo"],"rules":[{"action":"allow","features":{"is_demo_user":true}}]})];let vars=HashMap::from([("auth_player_name","Player".into())]);assert_eq!(flatten_arguments(&items,&FeatureContext::default(),&vars),vec!["--username","Player"]);let profile=json!({"arguments":{"game":[{"values":["--launchTarget"],"rules":[]},{"values":["forgeclient"],"rules":[]}]}});assert_eq!(detect_launch_target(&profile).as_deref(),Some("forgeclient"));}
}
