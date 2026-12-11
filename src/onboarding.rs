use std::{
    io,
    sync::{Arc, Mutex},
};

use slint::{ComponentHandle, ModelRc, VecModel};

use crate::{
    MainWindow,
    core::{config::AppConfig, models::OfflineProfile, paths::AppPaths},
    imlink::Presence,
};

pub(crate) const LANGUAGES: [(&str, &str); 7] = [
    ("ru", "Русский"),
    ("en", "English"),
    ("be", "Беларуская"),
    ("uk", "Українська"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("it", "Italiano"),
];

fn supported_language(value: &str) -> &'static str {
    LANGUAGES
        .iter()
        .find(|(code, _)| *code == value)
        .map(|(code, _)| *code)
        .unwrap_or("ru")
}

fn activate_language(code: &str) -> Result<(), slint::SelectBundledTranslationError> {
    slint::select_bundled_translation(code)?;
    crate::locale::set_language(code);
    Ok(())
}

fn reset_draft(ui: &MainWindow, config: &AppConfig, name: &str) {
    ui.set_setup_step(0);
    ui.set_setup_language(supported_language(&config.language).into());
    ui.set_setup_name(name.into());
    ui.set_setup_preset(0);
    let physical = crate::system_memory_mb().min(i32::MAX as u64) as u32;
    let ceiling = (physical.saturating_sub(2048)).min(physical * 80 / 100).max(1024);
    ui.set_setup_max_memory(ceiling as i32);
    ui.set_setup_memory(config.game.max_memory_mb.clamp(1024, ceiling) as i32);
    ui.set_setup_render(config.game.graphics.render_distance.clamp(2, 32) as i32);
    ui.set_setup_simulation(config.game.graphics.simulation_distance.clamp(2, 32) as i32);
    ui.set_setup_fps(config.game.graphics.max_fps.clamp(30, 260) as i32);
    ui.set_setup_error("".into());
}

fn save_setup(
    paths: &AppPaths,
    config: &mut AppConfig,
    nickname: &str,
    language: &str,
    preset: i32,
    custom: Option<&MainWindow>,
) -> io::Result<()> {
    let original = crate::cosmetics::ensure_primary_profile(paths, nickname)?;
    let renamed = original.name != nickname;
    let mut next = config.clone();
    next.language = language.into();
    next.setup_completed = true;
    next.imlink.network_name = nickname.into();
    crate::core::setup::apply_preset(&mut next.game, preset, crate::system_memory_mb());
    if let Some(ui) = custom.filter(|_| preset == 4) {
        next.game.max_memory_mb = ui.get_setup_memory().clamp(1024, ui.get_setup_max_memory()) as u32;
        next.game.min_memory_mb = next.game.min_memory_mb.min(next.game.max_memory_mb).max(512);
        next.game.graphics.render_distance = ui.get_setup_render().clamp(2, 32) as u32;
        next.game.graphics.simulation_distance = ui.get_setup_simulation().clamp(2, 32) as u32;
        next.game.graphics.max_fps = ui.get_setup_fps().clamp(30, 260) as u32;
    }

    if renamed {
        let mut profile = original.clone();
        profile.name = nickname.into();
        crate::cosmetics::touch_revision(&mut profile.cosmetics);
        crate::cosmetics::save_primary_profile(paths, &profile)?;
    }
    if let Err(error) = next.save(paths) {
        if renamed {
            crate::cosmetics::save_primary_profile(paths, &original)?;
        }
        return Err(error);
    }
    *config = next;
    Ok(())
}

pub fn register(
    ui: &MainWindow,
    profile: &OfflineProfile,
    paths: &AppPaths,
    config: &Arc<Mutex<AppConfig>>,
    presence: &Arc<Mutex<Presence>>,
) -> Result<(), slint::SelectBundledTranslationError> {
    {
        let saved = config.lock().expect("config lock");
        activate_language(supported_language(&saved.language))?;
        reset_draft(ui, &saved, &profile.name);
        ui.set_setup_open(!saved.setup_completed);
    }

    ui.set_setup_languages(ModelRc::new(VecModel::from(Vec::from(LANGUAGES.map(
        |(code, name)| crate::SetupLanguage {
            code: code.into(),
            name: name.into(),
        },
    )))));
    let weak = ui.as_weak();
    ui.on_select_setup_language(move |requested| {
        let Some(ui) = weak.upgrade() else { return };
        let code = supported_language(requested.as_str());
        if let Err(error) = activate_language(code) {
            ui.set_setup_error(error.to_string().into());
            return;
        }
        ui.set_setup_language(code.into());
        ui.set_setup_error("".into());
    });

    ui.on_setup_valid_name(|name| crate::is_valid_minecraft_username(name.trim()));
    let weak = ui.as_weak();
    let saved = Arc::clone(config);
    ui.on_open_setup(move || {
        let Some(ui) = weak.upgrade() else { return };
        let saved = saved.lock().expect("config lock");
        reset_draft(&ui, &saved, &saved.imlink.network_name);
        ui.set_setup_open(true);
    });

    let weak = ui.as_weak();
    let config = Arc::clone(config);
    let paths = paths.clone();
    let presence = Arc::clone(presence);
    ui.on_finish_setup(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.get_setup_open() {
            return;
        }
        let language = supported_language(ui.get_setup_language().as_str());
        let name = ui.get_setup_name();
        let nickname = name.trim();
        if !crate::is_valid_minecraft_username(nickname) {
            ui.set_setup_step(1);
            ui.set_setup_error(ui.get_setup_invalid_message());
            return;
        }
        let mut saved = config.lock().expect("config lock");
        if let Err(error) = save_setup(
            &paths,
            &mut saved,
            nickname,
            language,
            ui.get_setup_preset(),
            Some(&ui),
        ) {
            ui.set_setup_error(format!("{}: {error}", ui.get_setup_save_failure()).into());
            return;
        }
        if ui.get_performance_edit_global() {
            crate::enhancements::set_performance_ui(&ui, &saved.game, true);
        }
        crate::apply_config_to_ui(&ui, &saved);
        drop(saved);
        if let Ok(mut state) = presence.lock() {
            state.nickname = nickname.into();
        }
        ui.set_launch_profile_name(nickname.into());
        crate::populate_instances(&ui, &paths);
        crate::refresh_profile_ui(&ui, &paths);
        ui.global::<crate::Studio>()
            .invoke_command("filter".into(), "".into());
        ui.set_status_text(ui.get_setup_ready_message());
        ui.set_setup_open(false);
    });
    Ok(())
}
