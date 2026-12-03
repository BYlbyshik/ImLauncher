//! Identify disk formats, not executable names. Never start another launcher.
use std::{
    collections::HashSet,
    env, fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherKind {
    TLauncher,
    Prism,
    MultiMc,
    Modrinth,
    CurseForge,
    AtLauncher,
    Minecraft,
    Ftb,
    GdLauncher,
    Technic,
    Xmcl,
    Millida,
}
impl LauncherKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TLauncher => "tlauncher",
            Self::Prism => "prism",
            Self::MultiMc => "multimc",
            Self::Modrinth => "modrinth",
            Self::CurseForge => "curseforge",
            Self::AtLauncher => "atlauncher",
            Self::Minecraft => "minecraft",
            Self::Ftb => "ftb",
            Self::GdLauncher => "gdlauncher",
            Self::Technic => "technic",
            Self::Xmcl => "xmcl",
            Self::Millida => "millida",
        }
    }
}
#[derive(Debug, Clone)]
pub struct DiscoveredLauncher {
    pub kind: LauncherKind,
    pub display_name: String,
    pub root: PathBuf,
    pub instance_count: usize,
}
// Names are search hints only. A directory must also contain a recognized layout.
const BRANDS: &[(&str, &[&str])] = &[
    ("Prism Launcher", &["PrismLauncher"]),
    ("MultiMC", &["MultiMC"]),
    ("PolyMC", &["PolyMC"]),
    ("UltimMC", &["UltimMC"]),
    ("Freesm Launcher", &["FreesmLauncher", "Freesm"]),
    ("FTB App", &[".ftba", "FTBA", "FTBApp", "FTB App"]),
    ("ATLauncher", &["ATLauncher"]),
    (
        "GDLauncher",
        &["gdlauncher_next", "gdlauncher_carbon", "gdlauncher"],
    ),
    ("Technic Launcher", &[".technic", "TechnicLauncher"]),
    ("XMCL", &["xmcl", ".xmcl", "x-minecraft-launcher"]),
    ("Modrinth App", &["ModrinthApp", "com.modrinth.theseus"]),
    (
        "CurseForge",
        &["curseforge/minecraft", "CurseForge/minecraft"],
    ),
    ("HMCL", &[".hmcl", "HMCL"]),
    ("PCL2", &["PCL", "PCL2"]),
    ("BakaXL", &["BakaXL"]),
    ("SKLauncher", &[".sklauncher", "SKLauncher"]),
    (
        "Legacy Launcher",
        &[".tlauncher/legacy", "LegacyLauncher", ".legacy"],
    ),
    ("KLauncher", &["KLauncher", ".klauncher"]),
    ("FLauncher", &["FLauncher"]),
    (
        "Millida Launcher",
        &["Millida", "MillidaLauncher", "net.millida.launcher"],
    ),
    ("VoidLauncher", &[".voidlauncher", "VoidLauncher"]),
    ("Nodium Launcher", &["Nodium", "NodiumLauncher"]),
    ("Fjord Launcher", &["FjordLauncher", "Fjord"]),
    ("RuLauncher", &["RuLauncher", ".rulauncher"]),
    ("M Launcher", &["MLauncher", "M Launcher"]),
    ("Ely.by Launcher", &["Ely.by", "ElyLauncher", ".elyby"]),
    (
        "Titans Launcher",
        &["TitansLauncher", "TitanLauncher", ".titan"],
    ),
    ("Lunar Client", &[".lunarclient", "Lunar Client"]),
    ("Badlion Client", &[".badlionclient", "Badlion Client"]),
    ("LabyMod", &["LabyMod", ".labymod"]),
];
pub fn path_key(path: &Path) -> String {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let key = path
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");
    #[cfg(windows)]
    {
        key.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        key
    }
}
fn brand(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    BRANDS
        .iter()
        .find(|(_, aliases)| {
            aliases.iter().any(|a| {
                Path::new(a)
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().to_lowercase() == name)
            })
        })
        .map(|(label, _)| *label)
}
pub fn direct_kind(dir: &Path) -> Option<LauncherKind> {
    if dir.join("millida-settings.json").is_file() {
        return Some(LauncherKind::Millida);
    }
    if dir.join(".ftbapp/instance.json").is_file() {
        return Some(LauncherKind::Ftb);
    }
    if dir.join("mmc-pack.json").is_file() || dir.join("instance.cfg").is_file() {
        return Some(LauncherKind::MultiMc);
    }
    if dir.join("minecraftinstance.json").is_file() {
        return Some(LauncherKind::CurseForge);
    }
    if let Ok(v) = super::parsers::read_json(&dir.join("profile.json")) {
        if v.get("game_version").is_some() || v.pointer("/metadata/game_version").is_some() {
            return Some(LauncherKind::Modrinth);
        }
    }
    if let Ok(v) = super::parsers::read_json(&dir.join("instance.json")) {
        if v.get("game_configuration").is_some() {
            return Some(LauncherKind::GdLauncher);
        }
        if v.get("runtime").is_some() {
            return Some(LauncherKind::Xmcl);
        }
        if v.get("mcVersion").is_some() && v.get("modLoader").is_some() {
            return Some(LauncherKind::Ftb);
        }
        if v.get("launcher").is_some() || v.get("minecraftVersion").is_some() {
            return Some(LauncherKind::AtLauncher);
        }
    }
    if let Ok(v) = super::parsers::read_json(&dir.join("config.json")) {
        if v.pointer("/loader/mcVersion").is_some() {
            return Some(LauncherKind::GdLauncher);
        }
    }
    if dir.join("bin/version.json").is_file() {
        return Some(LauncherKind::Technic);
    }
    if let Some(name) = dir.file_name() {
        if let Ok(v) =
            super::parsers::read_json(&dir.join(format!("{}.json", name.to_string_lossy())))
        {
            if v.get("mainClass").is_some() || v.get("inheritsFrom").is_some() {
                return Some(LauncherKind::Minecraft);
            }
        }
    }
    None
}
pub fn child_dirs(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root)
        .ok()
        .into_iter()
        .flatten()
        .take(2048)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()))
        .map(|e| e.path())
        .collect()
}
pub fn detect_source(root: &Path) -> Option<DiscoveredLauncher> {
    if !root.is_dir() {
        return None;
    }
    let label = brand(root).or_else(|| root.parent().and_then(brand));
    let mut contained = None;
    for container in ["instances", "Instances", "profiles", "modpacks"] {
        let dirs = child_dirs(&root.join(container));
        if let Some(kind) = dirs.iter().find_map(|p| direct_kind(p)) {
            contained = Some((kind, dirs.len()));
            break;
        }
    }
    let (kind, count) = if root.join("TlauncherProfiles.json").is_file() {
        (
            LauncherKind::TLauncher,
            child_dirs(&root.join("versions")).len().max(1),
        )
    } else if let Some(kind) = direct_kind(root) {
        (kind, 1)
    } else if let Some(found) = contained {
        found
    } else if root.join("versions").is_dir() {
        (
            LauncherKind::Minecraft,
            child_dirs(&root.join("versions")).len().max(1),
        )
    } else {
        let dirs = child_dirs(root);
        let kind = dirs.iter().find_map(|p| direct_kind(p))?;
        (kind, dirs.len())
    };
    let default = match kind {
        LauncherKind::TLauncher => "TLauncher",
        LauncherKind::Prism => "Prism Launcher",
        LauncherKind::MultiMc => crate::locale::tr("MultiMC / совместимый"),
        LauncherKind::Minecraft => crate::locale::tr("Minecraft / совместимый"),
        LauncherKind::Ftb => "FTB App",
        LauncherKind::GdLauncher => "GDLauncher",
        LauncherKind::Technic => "Technic Launcher",
        LauncherKind::Xmcl => "XMCL",
        LauncherKind::Millida => "Millida Launcher",
        LauncherKind::AtLauncher => "ATLauncher",
        LauncherKind::Modrinth => "Modrinth App",
        LauncherKind::CurseForge => "CurseForge",
    };
    Some(DiscoveredLauncher {
        kind,
        display_name: label.unwrap_or(default).into(),
        root: root.into(),
        instance_count: count,
    })
}
pub fn discover_launchers() -> io::Result<Vec<DiscoveredLauncher>> {
    discover_with_roots(&[])
}
pub fn discover_with_roots(extra: &[PathBuf]) -> io::Result<Vec<DiscoveredLauncher>> {
    let mut candidates = extra.to_vec();
    let bases = [
        env::var_os("APPDATA").map(PathBuf::from),
        env::var_os("LOCALAPPDATA").map(PathBuf::from),
        dirs::home_dir(),
    ];
    for base in bases.iter().flatten() {
        candidates.push(base.join(".minecraft"));
        for (_, aliases) in BRANDS {
            for alias in *aliases {
                candidates.push(base.join(alias));
            }
        }
    }
    let mut portable = Vec::new();
    for dir in [
        dirs::desktop_dir(),
        dirs::download_dir(),
        dirs::document_dir(),
    ]
    .into_iter()
    .flatten()
    {
        portable.push(dir)
    }
    if let Ok(one) = env::var("OneDrive") {
        portable.push(PathBuf::from(one).join("Desktop"));
    }
    for key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = env::var_os(key).map(PathBuf::from) {
            for (_, aliases) in BRANDS {
                for alias in *aliases {
                    candidates.push(base.join(alias));
                }
            }
        }
    }
    if let Some(base) = bases[0].as_ref() {
        let state = base.join(".tlauncher/logs");
        let mut logs = child_dirs(&state);
        logs.push(state);
        for dir in logs.into_iter().take(12) {
            let mut files = fs::read_dir(dir)
                .ok()
                .into_iter()
                .flatten()
                .take(256)
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .collect::<Vec<_>>();
            files.sort_by_key(|e| e.metadata().and_then(|m| m.modified()).ok());
            for entry in files.into_iter().rev().take(3) {
                if let Ok(text) = read_log_tail(&entry.path()) {
                    for line in text.lines().rev().take(5000) {
                        if let Some((_, raw)) = line.split_once("Base directory:") {
                            let p = PathBuf::from(raw.trim().trim_matches('"'));
                            if p.is_dir() {
                                candidates.push(p);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut links = portable.clone();
    if let Some(base) = bases[0].as_ref() {
        links.push(base.join("Microsoft/Windows/Start Menu/Programs"));
    }
    if let Some(base) = env::var_os("ProgramData").map(PathBuf::from) {
        links.push(base.join("Microsoft/Windows/Start Menu/Programs"));
    }
    candidates.extend(super::shortcuts::search(&links));
    candidates.extend(configured_locations(&candidates));
    let mut out = scan_locations(&candidates, &portable);
    out.sort_by(|a, b| {
        a.display_name
            .cmp(&b.display_name)
            .then(a.root.cmp(&b.root))
    });
    Ok(out)
}
pub fn scan_locations(exact: &[PathBuf], shallow: &[PathBuf]) -> Vec<DiscoveredLauncher> {
    let mut visited = HashSet::new();
    let mut sources = HashSet::new();
    let mut out = Vec::new();
    let mut queue = shallow
        .iter()
        .cloned()
        .map(|p| (p, 3u8))
        .collect::<Vec<_>>();
    queue.extend(exact.iter().cloned().map(|p| (p, 0)));
    let mut position = 0;
    while position < queue.len() && position < 4096 {
        let (path, depth) = queue[position].clone();
        position += 1;
        if !path.is_dir()
            || fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
            || !visited.insert(path_key(&path))
        {
            continue;
        }
        if let Some(item) = detect_source(&path) {
            if sources.insert(path_key(&item.root)) {
                out.push(item)
            }
            continue;
        }
        for child in [
            ".minecraft",
            "minecraft",
            "data",
            "game",
            "install",
            "gameDir",
            "instances",
        ] {
            let nested = path.join(child);
            if nested.is_dir() && queue.len() < 8192 {
                queue.push((nested, 0));
            }
        }
        if depth > 0 {
            for child in child_dirs(&path) {
                let name = child
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase();
                if ![
                    "assets",
                    "libraries",
                    "runtime",
                    "node_modules",
                    "target",
                    ".git",
                    "mods",
                    "saves",
                    "screenshots",
                    "cache",
                    "imlauncher-next",
                    "imlauncher-audit",
                ]
                .contains(&name.as_str())
                    && queue.len() < 8192
                {
                    queue.push((child, depth - 1));
                }
            }
        }
    }
    out
}
fn read_log_tail(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(512 * 1024)))?;
    let mut bytes = Vec::new();
    file.take(512 * 1024).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn configured_locations(candidates: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in candidates {
        for file in [
            "prismlauncher.cfg",
            "multimc.cfg",
            "polymc.cfg",
            "freesmlauncher.cfg",
            "fjordlauncher.cfg",
            "game-root.txt",
        ] {
            let path = root.join(file);
            let Ok(f) = fs::File::open(path) else {
                continue;
            };
            if f.metadata().is_ok_and(|m| m.len() > 1024 * 1024) {
                continue;
            }
            let mut txt = String::new();
            if f.take(1024 * 1024).read_to_string(&mut txt).is_err() {
                continue;
            }
            let raw = if file == "game-root.txt" {
                Some(txt.trim())
            } else {
                txt.lines()
                    .filter_map(|l| l.split_once('='))
                    .find(|(k, _)| k.trim().eq_ignore_ascii_case("InstanceDir"))
                    .map(|(_, v)| v.trim())
            };
            if let Some(raw) =
                raw.filter(|s| !s.is_empty() && !s.starts_with(r"\\") && !s.starts_with("//"))
            {
                let p = PathBuf::from(raw.trim_matches('"'));
                let p = if p.is_absolute() { p } else { root.join(p) };
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn configured_paths_are_found_without_walking_a_drive() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("prismlauncher.cfg"),
            "[General]\nInstanceDir=portable/instances\n",
        )
        .unwrap();
        fs::write(root.join("game-root.txt"), "custom-minecraft").unwrap();
        let found = configured_locations(std::slice::from_ref(&root));
        assert!(found.contains(&root.join("portable/instances")));
        assert!(found.contains(&root.join("custom-minecraft")));
        fs::write(root.join("game-root.txt"), r"\\server\share").unwrap();
        assert!(
            !configured_locations(&[root])
                .iter()
                .any(|p| p.to_string_lossy().contains("server"))
        );
    }
}
