use std::{io, sync::atomic::{AtomicBool, Ordering}};
use serde::Serialize;
use uuid::Uuid;
use crate::{MainWindow, core::{config::load_instances, paths::AppPaths}, locale, server::library};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Launch(Uuid),
    Join(Uuid),
    Host(Uuid),
}

impl Action {
    pub fn parse(mode: &str, id: &str) -> Option<Self> {
        if id.len() != 36 { return None; }
        let id = Uuid::parse_str(id).ok()?;
        match mode {
            "launch" => Some(Self::Launch(id)),
            "join" => Some(Self::Join(id)),
            "host" => Some(Self::Host(id)),
            _ => None,
        }
    }

    pub fn parts(self) -> (&'static str, Uuid) {
        match self {
            Self::Launch(id) => ("launch", id),
            Self::Join(id) => ("join", id),
            Self::Host(id) => ("host", id),
        }
    }
}

#[derive(Serialize)]
struct Pack {
    id: Uuid,
    name: String,
    minecraft: String,
}

#[derive(Serialize)]
struct Server {
    id: Uuid,
    name: String,
    pack: Option<Uuid>,
    local: bool,
}

pub fn publish_catalog(paths: &AppPaths) -> io::Result<()> {
    let packs: Vec<_> = load_instances(paths)?.into_iter().map(|instance| Pack {
        id: instance.id,
        name: instance.name,
        minecraft: instance.minecraft_version,
    }).collect();
    let servers: Vec<_> = library::load(paths).map_err(io::Error::other)?.into_iter()
        .filter_map(|row| {
            let id = Uuid::parse_str(&row.id).ok()?;
            let pack = Uuid::parse_str(&row.instance_id).ok().filter(|id| packs.iter().any(|pack| pack.id == *id));
            (!row.external || pack.is_some()).then_some(Server { id, name: row.name, pack, local: !row.external })
        }).collect();
    let catalog = serde_json::json!({
        "version": 1,
        "executable": std::env::current_exe()?,
        "packs": packs,
        "servers": servers,
    });
    crate::core::files::atomic_write(&paths.root.join("orbit-catalog-v1.json"), &serde_json::to_vec(&catalog)?)
}

pub fn dispatch(ui: &MainWindow, paths: &AppPaths, running: &AtomicBool, action: Action) {
    if !matches!(action, Action::Host(_)) && running.load(Ordering::SeqCst) {
        ui.set_status_text(locale::text("Minecraft уже запущен или подготавливается.", "Minecraft is already running or preparing to launch.").into());
        return;
    }
    if !matches!(action, Action::Host(_)) &&
        (ui.get_project_install_busy() || !ui.get_content_operation_project().is_empty()) {
        ui.set_status_text(locale::text("Дождись завершения установки в сборку.", "Wait for the installation to finish.").into());
        return;
    }
    match action {
        Action::Launch(id) => {
            let id = id.to_string();
            crate::populate_instance_detail(ui, paths, &id);
            ui.set_active_instance_id(id.clone().into());
            ui.set_page(1);
            ui.invoke_launch_instance(id.into());
        }
        Action::Join(id) | Action::Host(id) => {
            if let Err(error) = library::orbit_start(ui, paths, &id.to_string(), matches!(action, Action::Join(_))) {
                ui.set_status_text(error.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn orbit_commands_accept_only_known_actions_and_canonical_ids() {
        let id = Uuid::new_v4();
        for action in [Action::Launch(id), Action::Join(id), Action::Host(id)] {
            let (mode, id) = action.parts();
            assert_eq!(Action::parse(mode, &id.to_string()), Some(action));
        }
        assert!(Action::parse("wake", &id.to_string()).is_none());
        assert!(Action::parse("join", "localhost:25565").is_none());
        assert!(Action::parse("launch", &id.simple().to_string()).is_none());
    }
}
