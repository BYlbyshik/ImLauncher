use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use slint::ComponentHandle;
use crate::{MainWindow, core::{config::{AppConfig, AppearanceSettings}, paths::AppPaths}};

pub(crate) fn appearance(ui: &MainWindow) -> AppearanceSettings {
    AppearanceSettings { preset:ui.get_setting_theme_preset().to_string(), primary:ui.get_setting_color_primary().to_string(), background:ui.get_setting_color_background().to_string(), panel:ui.get_setting_color_panel().to_string(), surface:ui.get_setting_color_surface().to_string(), border:ui.get_setting_color_border().to_string(), text:ui.get_setting_color_text().to_string(), muted:ui.get_setting_color_muted().to_string(), danger:ui.get_setting_color_danger().to_string(), warning:ui.get_setting_color_warning().to_string(), cyan:ui.get_setting_color_cyan().to_string(), violet:ui.get_setting_color_violet().to_string(), background_image_enabled:ui.get_custom_background_enabled(), background_image_path:ui.get_setting_background_path().to_string(), background_dim_percent:ui.get_setting_background_dim().clamp(0,90) as u8, ui_transparency_percent:ui.get_setting_ui_transparency().clamp(0,55) as u8, background_fit:ui.get_setting_background_fit().to_string() }
}

pub fn register(ui:&MainWindow, config:Arc<Mutex<AppConfig>>, paths:AppPaths, enabled:Arc<AtomicBool>) {
    use crate::content::curseforge::credential;
    ui.set_curseforge_connected(credential::get().is_some());
    let weak = ui.as_weak();
    ui.on_save_curseforge_key(move |key| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_curseforge_checking() { return; }
        if !key.is_empty() {
            check_curseforge_key(&ui, Some(key.to_string()));
            return;
        }
        match credential::save("") {
            Ok(()) => {
                ui.set_curseforge_connected(credential::get().is_some());
                ui.set_curseforge_status("".into());
                ui.set_curseforge_key_draft("".into());
            }
            Err(error) => ui.set_curseforge_status(format!("CurseForge: {error}").into()),
        }
    });
    let weak = ui.as_weak();
    ui.on_check_curseforge_key(move || {
        if let Some(ui) = weak.upgrade() {
            if !ui.get_curseforge_checking() {
                check_curseforge_key(&ui, None);
            }
        }
    });
    let weak=ui.as_weak();
    ui.on_save_all_settings(move || {
        let Some(ui)=weak.upgrade() else{return};
        if !ui.global::<crate::Studio>().get_live_id().is_empty(){ui.set_status_text(crate::locale::tr("Сначала заверши или отмени примерку оформления").into());return;}
        let appearance=appearance(&ui);
        if [&appearance.primary,&appearance.background,&appearance.panel,&appearance.surface,&appearance.border,&appearance.text,&appearance.muted,&appearance.danger,&appearance.warning,&appearance.cyan,&appearance.violet].iter().any(|c|crate::parse_hex_rgb(c).is_none()) {
            ui.set_status_text(crate::locale::tr("Проверь цвета: используй формат #RRGGBB. Настройки не изменены.").into());return;
        }
        let mut guard=config.lock().expect("config lock"); let mut next=guard.clone();
        if ui.get_performance_edit_global() { match crate::enhancements::read_performance_ui(&ui) { Ok(value)=>next.game=value,Err(error)=>{ui.set_status_text(error.into());return;} } }
        next.appearance=appearance;
        next.runtime.low_power_while_game_running=ui.get_setting_low_power();
        next.runtime.minimize_on_launch=ui.get_setting_hide_on_launch();
        next.runtime.lower_launcher_priority=ui.get_setting_lower_priority();
        next.runtime.pause_background_scans=ui.get_setting_pause_scans();
        next.runtime.restore_after_game=ui.get_setting_restore_after_game()||next.runtime.minimize_on_launch;
        next.content.active_provider=ui.get_setting_provider().to_string();
        next.content.curseforge_first=ui.get_setting_curseforge_first();
        next.network.zapret_path=ui.get_setting_zapret_path().trim().to_string();
        next.versions.show_releases=ui.get_setting_show_releases();next.versions.show_snapshots=ui.get_setting_show_snapshots();next.versions.show_old_beta=ui.get_setting_show_old_beta();next.versions.show_old_alpha=ui.get_setting_show_old_alpha();
        next.imlink.enabled=ui.get_imlink_enabled();next.imlink.show_playing=ui.get_imlink_show_playing();next.imlink.show_pack_name=ui.get_imlink_show_pack_name();next.imlink.show_joinable_session=ui.get_imlink_show_session();next.imlink.lan_skins=ui.get_setting_lan_skins();
        next.downloads.parallel_downloads=ui.get_setting_parallel_downloads().clamp(1,32) as u8;
        next.downloads.bandwidth_limit_kib=ui.get_setting_bandwidth_kib().max(0) as u32;
        match next.save(&paths) {
            Ok(())=>{enabled.store(next.imlink.enabled,Ordering::SeqCst);crate::network::set_download_policy(next.downloads.parallel_downloads,next.downloads.bandwidth_limit_kib);*guard=next.clone();drop(guard);crate::apply_config_to_ui(&ui,&next);ui.set_status_text(crate::locale::tr("Все настройки сохранены.").into());},
            Err(e)=>ui.set_status_text(crate::locale::formatted("Не удалось сохранить: {e}", &[], &[("e", format!("{}", e))]).into())
        }
    });
    let weak=ui.as_weak();ui.on_preview_custom_theme(move||if let Some(ui)=weak.upgrade(){crate::apply_appearance_to_ui(&ui,&appearance(&ui));});
    let weak=ui.as_weak();ui.on_preview_theme_preset(move|name|if let Some(ui)=weak.upgrade(){
        let item=match name.as_str(){"arctic"=>Some("palette-arctic"),"sakura"=>Some("palette-sakura"),"terminal"=>Some("palette-terminal"),"sunset"=>Some("palette-sunset"),_=>None};
        if let Some(item)=item{ui.global::<crate::Studio>().invoke_command("equip".into(),item.into());return;}
        let accent=match name.as_str(){"slate"=>"#9BDCD5","ocean"=>"#71B7FF","lavender"=>"#B1A0FF","amber"=>"#EBC17A","rose"=>"#EE9AAE","forest"=>"#82DFA8",_=>"#A4E3AD"};
        let Some(mut palette)=crate::derive_palette_from_accent(accent)else{return};
        if name.as_str()=="graphite" {palette.background="#111318".into();palette.panel="#1B1F27".into();palette.surface="#15191F".into();palette.border="#303640".into();palette.text="#EDF1F7".into();palette.muted="#939CA9".into();}
        if name == "slate" {
            palette.background = "#10151C".into();
            palette.panel = "#1A2330".into();
            palette.surface = "#141D28".into();
            palette.border = "#354557".into();
            palette.text = "#EFF6FA".into();
            palette.muted = "#9CABBE".into();
        }
        crate::set_palette_fields(&ui,&palette);crate::apply_theme_palette(&ui,&palette);ui.set_setting_theme_preset(name);
    });
}


fn check_curseforge_key(ui: &MainWindow, draft: Option<String>) {
    use crate::content::curseforge::{Provider, credential};

    ui.set_curseforge_checking(true);
    ui.set_curseforge_status("".into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = match draft {
            Some(key) => Provider::with_key(&key).and_then(|provider| {
                provider.check_access()?;
                credential::save(&key).map_err(|error| error.to_string())
            }).map(|()| true),
            None => Provider::required().and_then(|provider| provider.check_access()).map(|()| false),
        };
        let connected = credential::get().is_some();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_curseforge_checking(false);
            ui.set_curseforge_connected(connected);
            match result {
                Ok(saved) => {
                    if saved { ui.set_curseforge_key_draft("".into()); }
                    ui.set_curseforge_status(crate::locale::text(
                        "Ключ принят. Поиск модов CurseForge работает.",
                        "Key accepted. CurseForge mod search works.",
                    ).into());
                }
                Err(error) => ui.set_curseforge_status(error.into()),
            }
        });
    });
}
