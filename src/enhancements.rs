use crate::{
    DiagnosticModCard, MainWindow,
    core::{
        config::{AppConfig, load_instances, save_instance},
        models::{GameGraphics, LaunchSettings},
        paths::AppPaths,
    },
};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex, atomic::AtomicBool},
    thread,
};

pub fn set_performance_ui(ui: &MainWindow, s: &LaunchSettings, global: bool) {
    ui.set_performance_edit_global(global);
    ui.set_launch_min_memory(s.min_memory_mb.max(512) as i32);
    ui.set_launch_max_memory(s.max_memory_mb.max(1024) as i32);
    ui.set_launch_ignore_memory_limit(s.allow_unsafe_memory);
    ui.set_launch_width(s.resolution_width as i32);
    ui.set_launch_height(s.resolution_height as i32);
    ui.set_launch_fullscreen(s.fullscreen);
    ui.set_launch_java_mode(s.java_mode.clone().into());
    ui.set_launch_java_path(
        s.java_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default()
            .into(),
    );
    ui.set_launch_gc_preset(s.gc_preset.clone().into());
    let g=&s.garbage_collector;
    ui.set_gc_collector(g.collector.clone().into());ui.set_gc_pause(g.pause_ms as i32);
    ui.set_gc_parallel_threads(g.parallel_threads as i32);ui.set_gc_concurrent_threads(g.concurrent_threads as i32);
    ui.set_gc_dedup(g.string_deduplication);ui.set_gc_pre_touch(g.pre_touch);ui.set_gc_disable_explicit(g.disable_explicit_gc);
    ui.set_gc_generational(g.generational);ui.set_gc_custom_enabled(g.custom_enabled);ui.set_gc_custom_args(g.custom_args.clone().into());
    ui.set_performance_advanced(s.advanced);
    ui.set_performance_jvm_args(s.extra_jvm_args.clone().into());
    let g = &s.graphics;
    ui.set_performance_render(g.render_distance as i32);
    ui.set_performance_simulation(g.simulation_distance as i32);
    ui.set_performance_fps(g.max_fps as i32);
    ui.set_performance_vsync(g.vsync);
    ui.set_performance_fancy(g.fancy);
    ui.set_performance_clouds(g.clouds);
    ui.set_performance_shadows(g.entity_shadows);
    ui.set_performance_particles(g.particles as i32);
    ui.set_performance_mipmaps(g.mipmap_levels as i32);
    ui.set_performance_entities(g.entity_distance_percent as i32);
}
pub fn read_performance_ui(ui: &MainWindow) -> Result<LaunchSettings, String> {
    let mut s = LaunchSettings::default();
    let memory = crate::system_memory_mb().max(2048).min(u32::MAX as u64) as u32;
    let ceiling = if ui.get_launch_ignore_memory_limit() {
        memory
    } else {
        memory * 80 / 100
    };
    s.max_memory_mb = (ui.get_launch_max_memory().max(1024) as u32).min(ceiling.max(1024));
    s.min_memory_mb = (ui.get_launch_min_memory().max(512) as u32).min(s.max_memory_mb);
    s.resolution_width = ui.get_launch_width().clamp(640, 7680) as u32;
    s.resolution_height = ui.get_launch_height().clamp(360, 4320) as u32;
    s.fullscreen = ui.get_launch_fullscreen();
    s.java_mode = ui.get_launch_java_mode().to_string();
    s.java_path = if ui.get_launch_java_path().trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(ui.get_launch_java_path().as_str()))
    };
    if s.java_mode == "custom" && !s.java_path.as_ref().is_some_and(|p| p.is_file()) {
        return Err(crate::locale::tr("Выбери существующий java.exe или javaw.exe").into());
    }
    s.gc_preset = ui.get_launch_gc_preset().to_string();
    s.garbage_collector=crate::core::models::GarbageCollectorSettings{
        collector:ui.get_gc_collector().to_string(),pause_ms:ui.get_gc_pause().max(0) as u32,
        parallel_threads:ui.get_gc_parallel_threads().max(0) as u32,concurrent_threads:ui.get_gc_concurrent_threads().max(0) as u32,
        string_deduplication:ui.get_gc_dedup(),pre_touch:ui.get_gc_pre_touch(),disable_explicit_gc:ui.get_gc_disable_explicit(),
        generational:ui.get_gc_generational(),custom_enabled:ui.get_gc_custom_enabled(),custom_args:ui.get_gc_custom_args().to_string()
    };
    crate::gc::validate(&s)?;
    s.use_launcher_settings = false;
    s.advanced = ui.get_performance_advanced();
    s.extra_jvm_args = ui.get_performance_jvm_args().to_string();
    if s.advanced {
        crate::performance::parse_jvm_args(&s.extra_jvm_args)?;
    }
    s.graphics = GameGraphics {
        render_distance: ui.get_performance_render().clamp(2, 32) as u32,
        simulation_distance: ui.get_performance_simulation().clamp(2, 32) as u32,
        max_fps: ui.get_performance_fps().clamp(10, 260) as u32,
        vsync: ui.get_performance_vsync(),
        fancy: ui.get_performance_fancy(),
        clouds: ui.get_performance_clouds(),
        entity_shadows: ui.get_performance_shadows(),
        particles: ui.get_performance_particles().clamp(0, 2) as u32,
        mipmap_levels: ui.get_performance_mipmaps().clamp(0, 4) as u32,
        entity_distance_percent: ui.get_performance_entities().clamp(50, 500) as u32,
    };
    Ok(s)
}
fn load(ui: &MainWindow, paths: &AppPaths, global: bool) {
    if global {
        if let Ok(config) = AppConfig::load_or_create(paths) {
            set_performance_ui(ui, &config.game, true);
        }
    } else {
        if let Some(instance) = load_instances(paths)
            .unwrap_or_default()
            .into_iter()
            .find(|i| i.id.to_string() == ui.get_active_instance_id().as_str())
        {
            ui.set_launch_use_defaults(instance.launch.use_launcher_settings);
            let s = crate::performance::effective(paths, &instance);
            set_performance_ui(ui, &s, false);
        }
    }
}
pub fn set_diagnostic_suspects(ui: &MainWindow, report: &crate::diagnostics::DiagnosticReport) {
    let cards = report
        .suspects
        .iter()
        .map(|s| DiagnosticModCard {
            file_name: s.file_name.clone().into(),
            name: s.name.clone().into(),
            evidence: s.evidence.clone().into(),
            selected: false,
        })
        .collect::<Vec<_>>();
    ui.set_diagnostic_mods(ModelRc::from(Rc::new(VecModel::from(cards))));
    ui.set_diagnostic_selected_count(0);
}

pub fn register(
    ui: &MainWindow,
    paths: AppPaths,
    config: Arc<Mutex<AppConfig>>,
    running: Arc<AtomicBool>,
) {
    let weak = ui.as_weak();
    let p = paths.clone();
    let r = running.clone();
    ui.on_repair_imported_instance(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(guard) = crate::core::operation::MutationGuard::acquire(&r) else {
            ui.set_status_text(crate::locale::tr("Сначала закрой игру и дождись завершения операций.").into());
            return;
        };
        let Some(mut instance) = load_instances(&p)
            .unwrap_or_default()
            .into_iter()
            .find(|i| i.id.to_string() == id.as_str())
        else {
            return;
        };
        let id = id.to_string();
        let weak = weak.clone();
        let p = p.clone();
        thread::spawn(move || {
            let changed = crate::import::metadata::refine(&mut instance, true);
            if changed
                && matches!(
                    instance.source,
                    crate::core::models::InstanceSource::Imported { .. }
                )
            {
                instance.launch.java_mode = "auto".into();
                instance.launch.java_path = None;
                instance.java_path = None;
            }
            let result = crate::import::metadata::ensure_launchable(&mut instance)
                .and_then(|()| save_instance(&p, &instance).map(|_| ()));
            drop(guard);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    match result {
                        Ok(()) => {
                            crate::populate_instances(&ui, &p);
                            crate::populate_instance_detail(&ui, &p, &id);
                            ui.set_status_text(
                                format!(
                                    "{}: Minecraft {} · {} {}. {}",
                                    instance.name,
                                    instance.minecraft_version,
                                    instance.loader.label(),
                                    instance
                                        .loader_version
                                        .as_deref()
                                        .unwrap_or("версия подберётся при запуске"),
                                    if changed {
                                        "Параметры импорта исправлены."
                                    } else {
                                        "Версия подтверждена по файлам сборки."
                                    }
                                )
                                .into(),
                            );
                        }
                        Err(error) => ui.set_status_text(error.to_string().into()),
                    }
                }
            });
        });
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_load_performance(move |global| {
        if let Some(ui) = weak.upgrade() {
            load(&ui, &p, global)
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_set_launch_inheritance(move |enabled| {
        let Some(ui) = weak.upgrade() else { return };
        if let Some(mut i) = load_instances(&p)
            .unwrap_or_default()
            .into_iter()
            .find(|i| i.id.to_string() == ui.get_active_instance_id().as_str())
        {
            if !enabled && i.launch.max_memory_mb == 0 {
                let profile = i.launch.profile_name.clone();
                i.launch = i.effective_launch_settings();
                i.launch.profile_name = profile;
            }
            i.launch.use_launcher_settings = enabled;
            if let Err(e) = save_instance(&p, &i) {
                ui.set_status_text(e.to_string().into());
            }
            load(&ui, &p, false);
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_save_performance(move || {
        let Some(ui)=weak.upgrade() else {return};
        let mut settings=match read_performance_ui(&ui){Ok(value)=>value,Err(error)=>{ui.set_status_text(error.into());return;}};
        let global=ui.get_performance_edit_global();
        let display=settings.clone();
        let result:Result<(),String>=if global {
            let mut guard=config.lock().unwrap();
            let mut next=guard.clone(); next.game=settings;
            match next.save(&p) {Ok(())=>{*guard=next;Ok(())},Err(error)=>Err(error.to_string())}
        } else {
            if ui.get_launch_use_defaults(){ui.set_status_text(crate::locale::tr("Для собственных параметров сначала выбери «Настроить для сборки».").into());return;}
            if let Some(mut instance)=load_instances(&p).unwrap_or_default().into_iter().find(|i|i.id.to_string()==ui.get_active_instance_id().as_str()){
                settings.profile_name=instance.launch.profile_name.clone();
                instance.memory_mb=settings.max_memory_mb;instance.java_path=settings.java_path.clone();instance.launch=settings;
                save_instance(&p,&instance).map(|_|()).map_err(|error|error.to_string())
            } else {Err(crate::locale::tr("Сборка не найдена").into())}
        };
        if result.is_ok(){set_performance_ui(&ui,&display,global);}
        ui.set_status_text(match result {
            Ok(())=>if global {crate::locale::tr("Общие настройки игры сохранены. Сборки с наследованием используют их при следующем запуске.")}else{crate::locale::tr("Собственные настройки сборки сохранены.")}.into(),
            Err(error)=>error.into()
        });
    });
    let weak = ui.as_weak();
    ui.on_performance_preset(move |preset| {
        if let Some(ui) = weak.upgrade() {
            let mut s = LaunchSettings {
                max_memory_mb: 4096,
                ..Default::default()
            };
            match preset.as_str() {
                "low" => {
                    s.max_memory_mb = 2048;
                    s.graphics = GameGraphics {
                        render_distance: 8,
                        simulation_distance: 5,
                        max_fps: 60,
                        fancy: false,
                        clouds: false,
                        entity_shadows: false,
                        particles: 2,
                        mipmap_levels: 2,
                        entity_distance_percent: 75,
                        ..Default::default()
                    };
                }
                "quality" => {
                    s.max_memory_mb = 6144;
                    s.graphics.render_distance = 20;
                    s.graphics.simulation_distance = 12;
                    s.graphics.max_fps = 144;
                }
                _ => {}
            }
            set_performance_ui(&ui, &s, ui.get_performance_edit_global());
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_repair_launch_runtime(move||{let Some(ui)=weak.upgrade()else{return};if let Some(mut i)=load_instances(&p).unwrap_or_default().into_iter().find(|i|i.id.to_string()==ui.get_diagnostic_instance_id().as_str()){let mut s=crate::performance::effective(&p,&i);s.java_mode="auto".into();s.java_path=None;s.gc_preset="balanced".into();s.garbage_collector=Default::default();s.advanced=false;s.extra_jvm_args.clear();s.use_launcher_settings=false;i.java_path=None;i.launch=s;if save_instance(&p,&i).is_ok(){ui.set_status_text(crate::locale::tr("Для этой сборки включены автоматическая Java и стандартные параметры JVM. Можно повторить запуск.").into());load(&ui,&p,false);}}});
    let weak = ui.as_weak();
    ui.on_toggle_diagnostic_mod(move |index| {
        if let Some(ui) = weak.upgrade() {
            let model = ui.get_diagnostic_mods();
            let mut rows = (0..model.row_count())
                .filter_map(|n| model.row_data(n))
                .collect::<Vec<_>>();
            if let Some(row) = rows.get_mut(index.max(0) as usize) {
                row.selected = !row.selected;
            }
            ui.set_diagnostic_selected_count(rows.iter().filter(|r| r.selected).count() as i32);
            ui.set_diagnostic_mods(ModelRc::from(Rc::new(VecModel::from(rows))));
        }
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    let r = running.clone();
    ui.on_toggle_installed_mod(move |file| {
        let Some(ui) = weak.upgrade() else { return };
        let id = ui.get_active_instance_id().to_string();
        let file = file.to_string();
        let Some(i) = load_instances(&p)
            .unwrap_or_default()
            .into_iter()
            .find(|i| i.id.to_string() == id)
        else {
            return;
        };
        let guard = match crate::core::operation::MutationGuard::acquire(&r) {
            Some(g) => g,
            None => {
                ui.set_status_text(crate::locale::tr("Сначала закрой игру и дождись завершения загрузок.").into());
                return;
            }
        };
        let weak = weak.clone();
        let p = p.clone();
        thread::spawn(move || {
            let enabled = crate::content::toggle::is_disabled(&file);
            let result =
                crate::content::toggle::set_enabled(&i.game_dir.join("mods"), &[file], enabled);
            drop(guard);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    crate::populate_instance_detail(&ui, &p, &id);
                    ui.set_status_text(match result {
                        Ok(()) => if enabled {
                            crate::locale::tr("Мод включён.")
                        } else {
                            crate::locale::tr("Мод отключён. Файл сохранён; его можно включить обратно.")
                        }
                        .into(),
                        Err(e) => crate::locale::formatted("Мод: {e}", &[], &[("e", format!("{}", e))]).into(),
                    });
                }
            });
        });
    });
    let weak = ui.as_weak();
    let p = paths;
    ui.on_disable_diagnostic_mods(move||{
        let Some(ui)=weak.upgrade()else{return};let id=ui.get_diagnostic_instance_id().to_string();let model=ui.get_diagnostic_mods();
        let names=(0..model.row_count()).filter_map(|n|model.row_data(n)).filter(|r|r.selected).map(|r|r.file_name.to_string()).collect::<Vec<_>>();if names.is_empty(){return}
        let Some(i)=load_instances(&p).ok().and_then(|a|a.into_iter().find(|i|i.id.to_string()==id))else{return};
        let Some(guard)=crate::core::operation::MutationGuard::acquire(&running)else{ui.set_status_text(crate::locale::tr("Сначала закрой игру и дождись завершения загрузок.").into());return};
        ui.set_status_text(crate::locale::tr("Сохраняем журнал отката и проверяем выбранные файлы…").into());let weak=ui.as_weak();let p=p.clone();
        thread::spawn(move||{let result=crate::diagnostics::repairs::disable(&p,&i,&names);drop(guard);let _=slint::invoke_from_event_loop(move||{let Some(ui)=weak.upgrade()else{return};match result{
            Ok(())=>{crate::populate_instance_detail(&ui,&p,&id);ui.set_crash_open(false);ui.set_diagnostic_selected_count(0);ui.set_diagnostic_mods(ModelRc::from(Rc::new(VecModel::from(Vec::<DiagnosticModCard>::new()))));ui.set_status_text(crate::locale::formatted("Отключено модов: {}. Файлы сохранены; доступен откат из диагностики.", &[format!("{}", names.len())], &[]).into());},
            Err(e)=>ui.set_status_text(e.to_string().into())
        }});});
    });
}
