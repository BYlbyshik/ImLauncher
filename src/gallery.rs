use crate::{
    MainWindow, ScreenshotCard,
    core::{config::load_instances, paths::AppPaths},
};
use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};
mod panorama;
pub use panorama::prepare_covers;

static GENERATION: AtomicU64 = AtomicU64::new(0);
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    favorites: Vec<String>,
}
fn preferences(paths: &AppPaths) -> Preferences {
    fs::read(paths.root.join("gallery.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn cover_path(paths: &AppPaths, id: &str) -> PathBuf {
    paths.instances.join(id).join("cover.png")
}
pub fn load_cover(paths: &AppPaths, id: &str) -> slint::Image {
    // Refreshing a library must not decode the same PNG for every filter/click.
    thread_local! {static COVERS: std::cell::RefCell<std::collections::VecDeque<(PathBuf,u64,std::time::SystemTime,slint::Image)>>=const {std::cell::RefCell::new(std::collections::VecDeque::new())};}
    let path=cover_path(paths,id);
    let Ok(meta)=fs::metadata(&path) else{return slint::Image::default()};
    let stamp=meta.modified().unwrap_or(std::time::UNIX_EPOCH);
    if let Some(image)=COVERS.with(|c|c.borrow().iter().find(|(p,len,t,_)|p==&path&&*len==meta.len()&&*t==stamp).map(|(_,_,_,i)|i.clone())){return image}
    let Ok(image) = bounded_image(&path) else { return slint::Image::default(); };
    let image=image.thumbnail(image.width().min(720), image.height().min(480));
    let rgba = image.to_rgba8();
    let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(rgba.as_raw(), rgba.width(), rgba.height());
    let image=slint::Image::from_rgba8(buffer);
    COVERS.with(|c|{let mut c=c.borrow_mut();c.retain(|(p,_,_,_)|p!=&path);c.push_front((path,meta.len(),stamp,image.clone()));c.truncate(24);});
    image
}
pub fn set_cover(paths: &AppPaths, id: &str, source: &Path) -> Result<(), String> {
    let instance = load_instances(paths)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|i| i.id.to_string() == id)
        .ok_or(crate::locale::tr("Сборка не найдена"))?;
    let image = bounded_image(source)?;
    // Preserve the entire picture and its proportions, including portrait art.
    let cover = image.thumbnail(image.width().min(1600), image.height().min(1200));
    let mut buffer = std::io::Cursor::new(Vec::new());
    cover
        .write_to(&mut buffer, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    crate::core::files::atomic_write(
        &cover_path(paths, &instance.id.to_string()),
        buffer.get_ref(),
    )
    .map_err(|e| e.to_string())
}
pub fn bounded_image(path: &Path) -> Result<image::DynamicImage, String> {
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|e| e.to_string())
}
#[derive(Clone)]
struct Shot {
    title: String,
    instance_id: String,
    instance_name: String,
    path: PathBuf,
    modified: u64,
    size: u64,
    favorite: bool,
    thumb: Option<PathBuf>,
}
fn collect(paths: &AppPaths) -> Vec<Shot> {
    let prefs = preferences(paths);
    let mut rows = Vec::new();
    for instance in load_instances(paths).unwrap_or_default() {
        for entry in fs::read_dir(instance.game_dir.join("screenshots"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if !path.is_file() || !crate::is_supported_screenshot(&path) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|t| t.as_secs())
                .unwrap_or_default();
            rows.push(Shot {
                title: entry.file_name().to_string_lossy().into(),
                instance_id: instance.id.to_string(),
                instance_name: instance.name.clone(),
                favorite: prefs
                    .favorites
                    .contains(&path.to_string_lossy().to_string()),
                path,
                modified,
                size: meta.len(),
                thumb: None,
            });
        }
    }
    rows
}
fn select(
    rows: &mut Vec<Shot>,
    query: &str,
    instance: &str,
    days: u64,
    kind: &str,
    favorites: bool,
    sort: &str,
) {
    let query = query.to_lowercase();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    rows.retain(|r| {
        (query.is_empty()
            || format!("{} {}", r.title, r.instance_name)
                .to_lowercase()
                .contains(&query))
            && (instance == "Все сборки" || instance.is_empty() || r.instance_name == instance)
            && (!favorites || r.favorite)
            && (days == 0 || now.saturating_sub(r.modified) <= days * 86400)
            && (kind == "Все форматы"
                || r.path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| {
                        if kind == "JPG" {
                            e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg")
                        } else {
                            e.eq_ignore_ascii_case(kind)
                        }
                    }))
    });
    rows.sort_by(|a, b| {
        match sort {
            "Сначала старые" => a.modified.cmp(&b.modified),
            "По сборкам" => a
                .instance_name
                .to_lowercase()
                .cmp(&b.instance_name.to_lowercase())
                .then(b.modified.cmp(&a.modified)),
            _ => b.modified.cmp(&a.modified),
        }
        .then(a.path.cmp(&b.path))
    });
}
pub fn refresh(weak: slint::Weak<MainWindow>, paths: AppPaths) {
    let Some(ui) = weak.upgrade() else { return };
    let query = ui.get_gallery_query().to_string();
    let instance = ui.get_gallery_instance().to_string();
    let kind = ui.get_gallery_format().to_string();
    let sort = ui.get_gallery_sort().to_string();
    let days = match ui.get_gallery_period().as_str() {
        "За неделю" => 7,
        "За месяц" => 30,
        "За год" => 365,
        _ => 0,
    };
    let favorites = ui.get_gallery_favorites_only();
    let limit = ui.get_gallery_limit().max(60) as usize;
    let mut choices = vec![slint::SharedString::from("Все сборки")];
    choices.extend(
        load_instances(&paths)
            .unwrap_or_default()
            .into_iter()
            .map(|i| i.name.into()),
    );
    ui.set_gallery_instances(ModelRc::from(Rc::new(VecModel::from(choices))));
    ui.set_screenshots_loading(true);
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    thread::spawn(move || {
        let mut rows = collect(&paths);
        select(&mut rows, &query, &instance, days, &kind, favorites, &sort);
        let total = rows.len();
        rows.truncate(limit);
        // Show the first pictures as soon as they are ready. Large galleries
        // must not look empty while all thumbnails are being generated.
        let mut completed = 0;
        while completed < rows.len() || (rows.is_empty() && completed == 0) {
            if GENERATION.load(Ordering::SeqCst) != generation { return; }
            let end = (completed + 8).min(rows.len());
            for row in &mut rows[completed..end] {
                if GENERATION.load(Ordering::SeqCst) != generation { return; }
                row.thumb = crate::cache_screenshot_thumbnail(&paths.cache, &row.path);
            }
            let visible = rows[..end].to_vec();
            let done = end == rows.len();
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if GENERATION.load(Ordering::SeqCst) != generation { return; }
                let Some(ui) = weak.upgrade() else { return };
                let cards = visible.into_iter().map(|r| {
                    let date = chrono::DateTime::from_timestamp(r.modified as i64, 0)
                        .map(|d| {
                            d.with_timezone(&chrono::Local)
                                .format("%d.%m.%Y %H:%M")
                                .to_string()
                        })
                        .unwrap_or_default();
                    ScreenshotCard {
                        title: r.title.into(),
                        instance_name: r.instance_name.into(),
                        instance_id: r.instance_id.into(),
                        detail: format!("{date} · {}", crate::format_bytes(r.size)).into(),
                        path: r.path.to_string_lossy().to_string().into(),
                        preview: crate::load_image_or_default(r.thumb.as_deref()),
                        favorite: r.favorite,
                    }
                })
                .collect::<Vec<_>>();
                ui.set_gallery_summary(crate::locale::formatted("{} из {total} кадров", &[format!("{}", cards.len())], &[("total", format!("{}", total))]).into());
                ui.set_gallery_has_more(done && cards.len() < total);
                ui.set_screenshots(ModelRc::from(Rc::new(VecModel::from(cards))));
                ui.set_screenshots_loading(!done);
            });
            if rows.is_empty() { break; }
            completed = end;
        }
    });
}
fn refresh_cover(ui: &MainWindow, paths: &AppPaths, id: &str) {
    crate::populate_instances(ui, paths);
    if ui.get_active_instance_id().as_str() == id {
        if let Some(card) = ui.get_library_all_items().iter().find(|row| row.id.as_str() == id) {
            ui.set_active_instance_cover(card.cover);
        }
    }
}

pub fn register(ui: &MainWindow, paths: AppPaths) {
    panorama::register(ui, paths.clone());
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_filter_gallery(move || refresh(weak.clone(), p.clone()));
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_favorite_screenshot(move |path| {
        let mut prefs = preferences(&p);
        let path = path.to_string();
        if prefs.favorites.contains(&path) {
            prefs.favorites.retain(|v| v != &path);
        } else {
            prefs.favorites.push(path);
        }
        let _ = crate::core::files::atomic_write(
            &p.root.join("gallery.json"),
            &serde_json::to_vec_pretty(&prefs).unwrap_or_default(),
        );
        refresh(weak.clone(), p.clone());
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_set_instance_cover(move |id, path| {
        let result = set_cover(&p, id.as_str(), Path::new(path.as_str()));
        if let Some(ui) = weak.upgrade() {
            match result {
                Ok(()) => {
                    refresh_cover(&ui, &p, &id);
                    ui.set_gallery_cover_mode(false);
                    ui.set_status_text(crate::locale::tr("Обложка сборки обновлена.").into());
                }
                Err(e) => ui.set_status_text(crate::locale::formatted("Обложка: {e}", &[], &[("e", format!("{}", e))]).into()),
            }
        }
    });
    let weak = ui.as_weak();
    ui.on_choose_instance_cover(move |id| {
        let w=weak.clone();
        thread::spawn(move||{
            let result=crate::dialogs::pick("image",crate::locale::tr("Обложка сборки"),&dirs::picture_dir().unwrap_or_default(),&std::sync::atomic::AtomicBool::new(false));
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){match result {
                Ok(Some(path))=>ui.invoke_set_instance_cover(id,path.to_string_lossy().to_string().into()),
                Err(error)=>ui.set_status_text(error.into()),_=>{}
            }});
        });
    });
    let weak = ui.as_weak();
    let p = paths.clone();
    ui.on_preview_screenshot(move |raw| {
        let path = PathBuf::from(raw.as_str());
        let weak = weak.clone();
        let p = p.clone();
        thread::spawn(move || {
            let result = (|| -> Result<PathBuf, String> {
                let image = bounded_image(&path)?.thumbnail(1600, 1000);
                let destination = p
                    .cache
                    .join(format!("gallery-preview-{}.png", uuid::Uuid::new_v4()));
                image.save(&destination).map_err(|e| e.to_string())?;
                Ok(destination)
            })();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    if ui.get_gallery_selected().path.as_str() == path.to_string_lossy() {
                        match result {
                            Ok(preview) => {
                                ui.set_gallery_selected_image(crate::load_image_or_default(Some(
                                    &preview,
                                )));
                                let _ = fs::remove_file(preview);
                            }
                            Err(e) => ui.set_status_text(crate::locale::formatted("Скриншот: {e}", &[], &[("e", format!("{}", e))]).into()),
                        }
                    }
                }
            });
        });
    });

    let weak = ui.as_weak();
    let p = paths;
    ui.on_clear_instance_cover(move |id| {
        let path = cover_path(&p, id.as_str());
        if uuid::Uuid::parse_str(id.as_str()).is_ok() {
            if let Some(ui) = weak.upgrade() {
                match fs::remove_file(path) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound =>
                        ui.set_status_text(crate::locale::formatted("Обложка: {e}", &[], &[("e", e.to_string())]).into()),
                    _ => refresh_cover(&ui, &p, &id),
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_combine_without_losing_other_builds() {
        let shot = |name: &str, ext: &str, favorite| Shot {
            title: format!("night.{ext}"),
            instance_id: name.into(),
            instance_name: name.into(),
            path: PathBuf::from(format!("{name}.{ext}")),
            modified: 0,
            size: 1,
            favorite,
            thumb: None,
        };
        let mut rows = vec![
            shot("A", "png", true),
            shot("B", "jpg", true),
            shot("A", "png", false),
        ];
        select(&mut rows, "night", "A", 0, "PNG", true, "Сначала новые");
        assert_eq!(rows.len(), 1);
        assert!(rows[0].favorite);
    }
}

/// Decode backgrounds away from the event loop and never reload an unchanged file.
pub fn load_background_async(ui:&MainWindow,path:PathBuf) {
    let meta=fs::metadata(&path).ok();
    let key=format!("{}:{}:{:?}",path.display(),meta.as_ref().map(|m|m.len()).unwrap_or(0),meta.and_then(|m|m.modified().ok()));
    if ui.get_background_load_key().as_str()==key{return;}
    ui.set_background_load_key(key.clone().into());
    let weak=ui.as_weak();
    thread::spawn(move || {
        let pixels=crate::instance_view::Pixels::read(Some(&path),2560);
        let _=slint::invoke_from_event_loop(move || {
            if let Some(ui)=weak.upgrade(){if ui.get_background_load_key().as_str()==key{
                let valid=pixels.is_some();ui.set_custom_background(crate::instance_view::image(pixels));
                if !valid{ui.set_custom_background_enabled(false);}
            }}
        });
    });
}
