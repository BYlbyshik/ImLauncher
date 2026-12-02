use std::{collections::BTreeSet, path::Path};

use serde_json::Value;

use super::discovery::LauncherKind;

pub fn extract_safe_profile_names(kind: &LauncherKind, root: &Path) -> Vec<String> {
    let candidates = match kind {
        LauncherKind::TLauncher => vec![root.join("TlauncherProfiles.json")],
        LauncherKind::Prism | LauncherKind::MultiMc => vec![root.join("accounts.json")],
        LauncherKind::Modrinth => vec![
            root.join("accounts.json"),
            root.join("users.json"),
            root.join("auth.json"),
        ],
        LauncherKind::Minecraft => vec![
            root.join("launcher_accounts.json"),
            root.join("launcher_profiles.json"),
        ],
        _ => Vec::new(),
    };

    let mut names = BTreeSet::new();
    for file in candidates {
        let Ok(value) = super::parsers::read_json(&file) else {
            continue;
        };
        collect_profile_names(&value, &mut names);
    }
    names.into_iter().collect()
}

fn collect_profile_names(value: &Value, names: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            // Only presentation/profile fields are read. Passwords, tokens and
            // session identifiers are deliberately ignored and never copied.
            for key in ["minecraftProfile", "profile"] {
                if let Some(profile) = map.get(key).and_then(Value::as_object) {
                    for name_key in ["name", "displayName", "username"] {
                        if let Some(name) = profile.get(name_key).and_then(Value::as_str) {
                            add_name(names, name);
                        }
                    }
                }
            }
            for key in [
                "displayName",
                "playerName",
                "username",
                "userName",
                "nickname",
            ] {
                if let Some(name) = map.get(key).and_then(Value::as_str) {
                    add_name(names, name);
                }
            }
            if let Some(db) = map.get("authenticationDatabase").and_then(Value::as_object) {
                for account in db.values() {
                    if let Some(name) = account.get("displayName").and_then(Value::as_str) {
                        add_name(names, name);
                    }
                }
            }
            for child in map.values() {
                collect_profile_names(child, names);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_profile_names(child, names);
            }
        }
        _ => {}
    }
}

fn add_name(names: &mut BTreeSet<String>, name: &str) {
    let trimmed = name.trim();
    if (3..=32).contains(&trimmed.chars().count())
        && !trimmed
            .chars()
            .any(|c| matches!(c, '/' | '\\' | '\n' | '\r' | '\t' | ':' | ';'))
    {
        names.insert(trimmed.to_string());
    }
}
