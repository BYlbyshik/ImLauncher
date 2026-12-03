use std::{fs, io, path::{Path, PathBuf}};

use serde::{Deserialize, Serialize};
use serde_json::json;
use walkdir::WalkDir;

use crate::{
    content::scanner::inspect_mod_jar,
    core::{models::{Instance, ModEnvironment}, paths::AppPaths},
};


#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerSettings {
    pub name: String,
    pub port: u16,
    pub memory_mb: u32,
    pub max_players: u32,
    pub gamemode: String,
    pub difficulty: String,
    pub pvp: bool,
    pub spawn_protection: u32,
    pub white_list: bool,
    pub online_mode: bool,
    pub view_distance: u32,
    pub simulation_distance: u32,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            name: "ImLauncher Server".into(), port: 25565, memory_mb: 4096, max_players: 20,
            gamemode: "survival".into(), difficulty: "normal".into(), pvp: true,
            spawn_protection: 16, white_list: false, online_mode: false, view_distance: 10, simulation_distance: 10,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServerPlan {
    pub copied_mods: Vec<PathBuf>,
    pub skipped_client_mods: Vec<PathBuf>,
    pub unknown_mods: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ServerBuildReport {
    pub server_dir: PathBuf,
    pub copied_mods: usize,
    pub skipped_client_mods: usize,
    pub unknown_mods: usize,
    pub copied_config_files: usize,
}

pub fn prepare_mods(client_mods: &Path, server_mods: &Path) -> io::Result<ServerPlan> {
    fs::create_dir_all(server_mods)?;
    let mut plan = ServerPlan { copied_mods: vec![], skipped_client_mods: vec![], unknown_mods: vec![] };
    if !client_mods.is_dir() { return Ok(plan); }

    for entry in fs::read_dir(client_mods)? {
        let entry = entry?;
        let path = entry.path();
        let file_name = path.file_name().and_then(|v| v.to_str()).unwrap_or_default();
        if file_name.to_ascii_lowercase().starts_with(crate::cosmetics::INTERNAL_RUNTIME_MOD_PREFIX) {
            plan.skipped_client_mods.push(path);
            continue;
        }
        if !path.extension().and_then(|v| v.to_str()).is_some_and(|v| v.eq_ignore_ascii_case("jar")) { continue; }
        match inspect_mod_jar(&path) {
            Ok(info) if info.environment == ModEnvironment::ClientOnly => plan.skipped_client_mods.push(path),
            Ok(info) if info.environment == ModEnvironment::Unknown => {
                let target = server_mods.join(path.file_name().unwrap_or_default());
                fs::copy(&path, &target)?;
                plan.unknown_mods.push(path);
                plan.copied_mods.push(target);
            }
            Ok(_) => {
                let target = server_mods.join(path.file_name().unwrap_or_default());
                fs::copy(&path, &target)?;
                plan.copied_mods.push(target);
            }
            Err(_) => {
                // Unknown files are copied conservatively but reported to the
                // user so the server can be tested before publishing it.
                let target = server_mods.join(path.file_name().unwrap_or_default());
                fs::copy(&path, &target)?;
                plan.unknown_mods.push(path);
                plan.copied_mods.push(target);
            }
        }
    }
    Ok(plan)
}

pub fn build_server_scaffold(paths: &AppPaths, instance: &Instance) -> io::Result<ServerBuildReport> {
    build_server_scaffold_with_settings(paths, instance, &ServerSettings::default())
}

pub fn build_server_scaffold_with_settings(paths: &AppPaths, instance: &Instance, settings: &ServerSettings) -> io::Result<ServerBuildReport> {
    let server_dir = paths.servers.join(instance.id.to_string());
    build_server_scaffold_at(paths, instance, settings, &server_dir)
}

pub fn build_server_scaffold_at(_paths: &AppPaths, instance: &Instance, settings: &ServerSettings, server_dir: &Path) -> io::Result<ServerBuildReport> {
    fs::create_dir_all(server_dir)?;

    let plan = prepare_mods(&instance.game_dir.join("mods"), &server_dir.join("mods"))?;
    let list_names=|files:&[PathBuf]|files.iter().map(|p|p.file_name().unwrap_or_default().to_string_lossy().to_string()).collect::<Vec<_>>().join("\n");
    let mod_report=crate::locale::formatted("Перенос модов на сервер\n\nСкопировано: {}\nПропущено клиентских: {}\nСреда не определена: {}\n\nПропущенные клиентские моды:\n{}\n\nТребуют проверки совместимости с сервером:\n{}\n\nНеопределённая среда не означает, что мод обязательно несовместим. Подробности ошибок запуска доступны в консоли сервера.\n", &[format!("{}", plan.copied_mods.len()), format!("{}", plan.skipped_client_mods.len()), format!("{}", plan.unknown_mods.len()), format!("{}", list_names(&plan.skipped_client_mods)), format!("{}", list_names(&plan.unknown_mods))], &[]);
    crate::core::files::atomic_write(&server_dir.join("server-mods-report.txt"),mod_report.as_bytes())?;
    let mut copied_config_files = 0usize;
    for folder in ["config", "defaultconfigs"] {
        copied_config_files += copy_optional_tree(&instance.game_dir.join(folder), &server_dir.join(folder))?;
    }

    write_if_missing(&server_dir.join("eula.txt"), "# ImLauncher never accepts Mojang's EULA automatically.\neula=false\n")?;
    let motd = settings.name.replace('\r', " ").replace('\n', " ");
    let props = format!(
        "motd={motd}\nserver-port={}\nmax-players={}\ngamemode={}\ndifficulty={}\npvp={}\nspawn-protection={}\nwhite-list={}\nonline-mode={}\nenforce-secure-profile=false\nview-distance={}\nsimulation-distance={}\n",
        settings.port, settings.max_players.clamp(1, 1000), safe_word(&settings.gamemode, "survival"), safe_word(&settings.difficulty, "normal"),
        settings.pvp, settings.spawn_protection.min(128), settings.white_list, settings.online_mode, settings.view_distance.clamp(2, 32), settings.simulation_distance.clamp(2, 32),
    );
    merge_properties(&server_dir.join("server.properties"), &props)?;

    let manifest = json!({
        "name": settings.name,
        "minecraft": instance.minecraft_version.as_str(),
        "loader": instance.loader.label(),
        "loader_version": instance.loader_version.as_deref(),
        "source_instance": instance.id.to_string(),
        "memory_mb": settings.memory_mb.max(1024),
        "port": settings.port,
        "max_players": settings.max_players,
        "gamemode": settings.gamemode,
        "difficulty": settings.difficulty,
        "pvp": settings.pvp,
        "spawn_protection": settings.spawn_protection,
        "white_list": settings.white_list,
        "online_mode": settings.online_mode,
        "view_distance": settings.view_distance,
        "simulation_distance": settings.simulation_distance,
        "loader_installed": false
    });
    fs::write(server_dir.join("imlauncher-server.json"), serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?)?;

    Ok(ServerBuildReport { server_dir: server_dir.to_path_buf(), copied_mods: plan.copied_mods.len(), skipped_client_mods: plan.skipped_client_mods.len(), unknown_mods: plan.unknown_mods.len(), copied_config_files })
}

pub fn accept_eula(server_dir: &Path) -> io::Result<()> {
    fs::write(server_dir.join("eula.txt"), "# Accepted explicitly in ImLauncher Server Manager.\neula=true\n")
}

pub fn eula_is_accepted(server_dir: &Path) -> bool {
    fs::read_to_string(server_dir.join("eula.txt")).map(|s| s.lines().any(|line| line.trim().eq_ignore_ascii_case("eula=true"))).unwrap_or(false)
}

pub fn load_server_settings(server_dir: &Path) -> ServerSettings {
    let manifest = fs::read(server_dir.join("imlauncher-server.json")).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let mut settings = ServerSettings::default();
    if let Some(v) = manifest {
        if let Some(name) = v.get("name").and_then(serde_json::Value::as_str) { settings.name = name.to_string(); }
        if let Some(port) = v.get("port").and_then(serde_json::Value::as_u64) { settings.port = port.clamp(1, 65535) as u16; }
        if let Some(memory) = v.get("memory_mb").and_then(serde_json::Value::as_u64) { settings.memory_mb = memory.clamp(1024, 131072) as u32; }
        if let Some(max_players) = v.get("max_players").and_then(serde_json::Value::as_u64) { settings.max_players = max_players.clamp(1, 1000) as u32; }
        if let Some(gamemode) = v.get("gamemode").and_then(serde_json::Value::as_str) { settings.gamemode = gamemode.to_string(); }
        if let Some(difficulty) = v.get("difficulty").and_then(serde_json::Value::as_str) { settings.difficulty = difficulty.to_string(); }
        if let Some(pvp) = v.get("pvp").and_then(serde_json::Value::as_bool) { settings.pvp = pvp; }
        if let Some(spawn) = v.get("spawn_protection").and_then(serde_json::Value::as_u64) { settings.spawn_protection = spawn.min(128) as u32; }
        if let Some(white_list) = v.get("white_list").and_then(serde_json::Value::as_bool) { settings.white_list = white_list; }
        if let Some(mode) = v.get("online_mode").and_then(serde_json::Value::as_bool) { settings.online_mode = mode; }
        if let Some(view) = v.get("view_distance").and_then(serde_json::Value::as_u64) { settings.view_distance = view.clamp(2, 32) as u32; }
        if let Some(sim) = v.get("simulation_distance").and_then(serde_json::Value::as_u64) { settings.simulation_distance = sim.clamp(2, 32) as u32; }
    }
    // Read actual server properties as well as launcher metadata, so editing RAM
    // cannot silently restore an old gamemode or overwrite an external edit.
    if let Ok(text) = fs::read_to_string(server_dir.join("server.properties")) {
        for (key, value) in properties(&text) {
            match key.as_str() {
                "motd" => settings.name = value,
                "server-port" => if let Ok(v) = value.parse() { settings.port = v; },
                "max-players" => if let Ok(v) = value.parse() { settings.max_players = v; },
                "gamemode" => settings.gamemode = value,
                "difficulty" => settings.difficulty = value,
                "pvp" => settings.pvp = value == "true",
                "spawn-protection" => if let Ok(v) = value.parse() { settings.spawn_protection = v; },
                "white-list" => settings.white_list = value == "true",
                "online-mode" => settings.online_mode = value == "true",
                "view-distance" => if let Ok(v) = value.parse() { settings.view_distance = v; },
                "simulation-distance" => if let Ok(v) = value.parse() { settings.simulation_distance = v; },
                _ => {}
            }
        }
    }
    settings
}

pub fn save_server_settings(server_dir: &Path, settings: &ServerSettings) -> io::Result<()> {
    fs::create_dir_all(server_dir)?;
    let motd = settings.name.replace('\r', " ").replace('\n', " ");
    let props = format!(
        "motd={motd}\nserver-port={}\nmax-players={}\ngamemode={}\ndifficulty={}\npvp={}\nspawn-protection={}\nwhite-list={}\nonline-mode={}\nenforce-secure-profile=false\nview-distance={}\nsimulation-distance={}\n",
        settings.port,
        settings.max_players.clamp(1, 1000),
        safe_word(&settings.gamemode, "survival"),
        safe_word(&settings.difficulty, "normal"),
        settings.pvp,
        settings.spawn_protection.min(128),
        settings.white_list,
        settings.online_mode,
        settings.view_distance.clamp(2, 32),
        settings.simulation_distance.clamp(2, 32),
    );
    merge_properties(&server_dir.join("server.properties"), &props)?;

    let manifest_path = server_dir.join("imlauncher-server.json");
    let mut manifest = fs::read(&manifest_path).ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .unwrap_or_else(|| json!({}));
    if let Some(object) = manifest.as_object_mut() {
        object.insert("name".into(), json!(settings.name));
        object.insert("memory_mb".into(), json!(settings.memory_mb.max(1024)));
        object.insert("port".into(), json!(settings.port));
        object.insert("max_players".into(), json!(settings.max_players.clamp(1, 1000)));
        object.insert("gamemode".into(), json!(settings.gamemode));
        object.insert("difficulty".into(), json!(settings.difficulty));
        object.insert("pvp".into(), json!(settings.pvp));
        object.insert("spawn_protection".into(), json!(settings.spawn_protection.min(128)));
        object.insert("white_list".into(), json!(settings.white_list));
        object.insert("online_mode".into(), json!(settings.online_mode));
        object.insert("view_distance".into(), json!(settings.view_distance.clamp(2, 32)));
        object.insert("simulation_distance".into(), json!(settings.simulation_distance.clamp(2, 32)));
    }
    crate::core::files::atomic_write(&manifest_path, &serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?)
}

fn safe_word(value: &str, fallback: &str) -> String {
    let value = value.trim().to_ascii_lowercase();
    if !value.is_empty() && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') { value } else { fallback.into() }
}

fn copy_optional_tree(source: &Path, destination: &Path) -> io::Result<usize> {
    if !source.is_dir() {
        return Ok(0);
    }
    let mut copied = 0usize;
    for entry in WalkDir::new(source).follow_links(false) {
        let entry = entry.map_err(io::Error::other)?;
        let relative = entry.path().strip_prefix(source).map_err(io::Error::other)?;
        let target = destination.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
            fs::copy(entry.path(), target)?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn write_if_missing(path: &Path, text: &str) -> io::Result<()> {
    if !path.exists() {
        fs::write(path, text)?;
    }
    Ok(())
}


pub fn properties(text: &str) -> std::collections::BTreeMap<String, String> {
    text.lines().filter_map(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('!') { return None; }
        let (key, value) = line.split_once('=').or_else(|| line.split_once(':'))?;
        Some((key.trim().to_string(), value.trim().to_string()))
    }).collect()
}

pub fn merge_properties(path: &Path, updates: &str) -> io::Result<()> {
    let original = if path.exists() { fs::read_to_string(path)? } else { String::new() };
    let mut changes = properties(updates);
    // Secure-profile is deliberately set only when absent. A RAM change must
    // never change a server's independently chosen authentication policy.
    if properties(&original).contains_key("enforce-secure-profile") { changes.remove("enforce-secure-profile"); }
    let mut result = String::new();
    for line in original.lines() {
        let parsed = properties(line);
        if let Some((key, _)) = parsed.first_key_value() {
            if let Some(value) = changes.remove(key) {
                result.push_str(&format!("{key}={value}\n"));
                continue;
            }
        }
        result.push_str(line); result.push('\n');
    }
    for (key, value) in changes { result.push_str(&format!("{key}={value}\n")); }
    crate::core::files::atomic_write(path, result.as_bytes())
}

#[cfg(test)]
mod settings_tests {
    use super::*;
    #[test]
    fn ram_change_keeps_custom_world_and_external_properties() {
        let root = std::env::temp_dir().join(format!("imlauncher-settings-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("server.properties"), "# My server\nlevel-name=MyWorld\nlevel-seed=123\nallow-flight=true\ngamemode=creative\nenforce-secure-profile=true\n").unwrap();
        let mut settings = load_server_settings(&root); settings.memory_mb = 8192;
        save_server_settings(&root, &settings).unwrap();
        let after = fs::read_to_string(root.join("server.properties")).unwrap();
        for expected in ["level-name=MyWorld", "level-seed=123", "allow-flight=true", "gamemode=creative", "# My server", "enforce-secure-profile=true"] { assert!(after.contains(expected), "{expected}"); }
        fs::remove_dir_all(root).unwrap();
    }
}
