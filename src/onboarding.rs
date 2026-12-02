use std::{
    io,
    sync::{Arc, Mutex},
};

use slint::ComponentHandle;

use crate::{
    MainWindow,
    core::{config::AppConfig, models::OfflineProfile, paths::AppPaths},
    imlink::Presence,
};

fn activate_language(english: bool) -> Result<(), slint::SelectBundledTranslationError> {
    slint::select_bundled_translation(if english { "en" } else { "ru" })?;
    crate::locale::set_english(english);
    Ok(())
}

fn reset_draft(ui: &MainWindow, config: &AppConfig, name: &str) {
    ui.set_setup_step(0);
    ui.set_setup_english(config.language == "en");
    ui.set_setup_name(name.into());
    ui.set_setup_preset(0);
    ui.set_setup_error("".into());
}

fn save_setup(
    paths: &AppPaths,
    config: &mut AppConfig,
    nickname: &str,
    english: bool,
    preset: i32,
) -> io::Result<()> {
    let original = crate::cosmetics::ensure_primary_profile(paths, nickname)?;
    let renamed = original.name != nickname;
    let mut next = config.clone();
    next.language = if english { "en" } else { "ru" }.into();
    next.setup_completed = true;
    next.imlink.network_name = nickname.into();
    crate::core::setup::apply_preset(&mut next.game, preset, crate::system_memory_mb());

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
        activate_language(saved.language == "en")?;
        reset_draft(ui, &saved, &profile.name);
        ui.set_setup_open(!saved.setup_completed);
    }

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
        let english = ui.get_setup_english();
        let name = ui.get_setup_name();
        let nickname = name.trim();
        if !crate::is_valid_minecraft_username(nickname) {
            ui.set_setup_step(1);
            ui.set_setup_error(
                if english {
                    "Use 3–16 letters (A–Z), digits, or underscores."
                } else {
                    "Используй 3–16 латинских букв, цифр или знаков подчёркивания."
                }
                .into(),
            );
            return;
        }
        let mut saved = config.lock().expect("config lock");
        let previous_english = saved.language == "en";
        if let Err(error) = activate_language(english) {
            ui.set_setup_error(error.to_string().into());
            return;
        }
        if let Err(error) = save_setup(&paths, &mut saved, nickname, english, ui.get_setup_preset())
        {
            let _ = activate_language(previous_english);
            let message = if english {
                "Could not save your settings"
            } else {
                "Не удалось сохранить настройки"
            };
            ui.set_setup_error(format!("{message}: {error}").into());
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
        ui.set_status_text(
            if english {
                "Ready to play."
            } else {
                "Готов к игре."
            }
            .into(),
        );
        ui.set_setup_open(false);
    });
    Ok(())
}
