use std::{sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},thread};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use crate::{MainWindow,ModVersionCard,PackPreviewRow,core::{config::{AppConfig,save_instance},models::Instance,paths::AppPaths},content::{modrinth::{ModrinthProvider,ProjectVersion},registry::ContentRegistry,scanner::scan_mod_directory}};
use crate::content::{curseforge, queue::PendingContentQueue};

static REQUEST:AtomicU64=AtomicU64::new(0);
static PACK_REQUEST:AtomicU64=AtomicU64::new(0);

#[derive(Debug,Clone)] pub struct VersionContext {pub minecraft:String,pub loader:Option<String>,pub standalone:bool}
impl VersionContext {
    pub fn new(kind:&str,selected:Option<&Instance>,all:bool,catalog_mc:&str,catalog_loader:&str)->Result<Self,String>{
        if kind=="modpack" {
            let mc=catalog_mc.trim();
            if !mc.is_empty()&&!crate::import::metadata::is_game_version(mc){return Err(crate::locale::tr("Укажи корректную версию Minecraft в фильтре каталога").into());}
            let loader=matches!(catalog_loader,"fabric"|"forge"|"neoforge"|"quilt").then(||catalog_loader.to_string());
            return Ok(Self{minecraft:if all{String::new()}else{mc.into()},loader:if all{None}else{loader},standalone:true});
        }
        let Some(instance)=selected else{return Ok(Self{minecraft:String::new(),loader:None,standalone:false})};
        if !all&&!crate::import::metadata::is_game_version(&instance.minecraft_version){return Err(crate::locale::tr("Версия Minecraft сборки не определена. Открой параметры сборки и уточни её; неизвестная версия не отправляется в поиск.").into());}
        Ok(Self{minecraft:if all{String::new()}else{instance.minecraft_version.clone()},loader:if all||kind!="mod"{None}else{instance.loader.modrinth_slug().map(str::to_string)},standalone:false})
    }
    pub fn compatible(&self,kind:&str,version:&ProjectVersion,selected:Option<&Instance>)->bool{
        if self.standalone {return (self.minecraft.is_empty()||version.game_versions.is_empty()||version.game_versions.contains(&self.minecraft))
            &&self.loader.as_ref().is_none_or(|l|version.loaders.is_empty()||version.loaders.contains(l))
            &&version.files.iter().any(|f|f.filename.to_ascii_lowercase().ends_with(".mrpack"));}
        selected.is_some_and(|i|crate::import::metadata::is_game_version(&i.minecraft_version)
            &&(version.game_versions.is_empty()||version.game_versions.contains(&i.minecraft_version))
            &&(kind!="mod"||i.loader.modrinth_slug().is_some_and(|l|version.loaders.is_empty()||version.loaders.iter().any(|x|x==l))))
    }
}

pub fn register(ui:&MainWindow,paths:&AppPaths,config:Arc<Mutex<AppConfig>>,game_running:Arc<AtomicBool>){
    crate::markup::register(ui,paths);
    let rows=Arc::new(Mutex::new(Vec::<ModVersionCard>::new()));
    let pack_rows=Arc::new(Mutex::new(Vec::<PackPreviewRow>::new()));
    let weak=ui.as_weak();let filtered=rows.clone();
    ui.on_filter_project_versions(move||if let Some(ui)=weak.upgrade(){filter(&ui,&filtered.lock().unwrap());});
    let weak=ui.as_weak();let filtered=pack_rows.clone();
    ui.on_filter_pack_preview(move||if let Some(ui)=weak.upgrade(){filter_pack(&ui,&filtered.lock().unwrap());});
    let weak=ui.as_weak();
    ui.on_show_project_notes(move|title,raw|if let Some(ui)=weak.upgrade(){let text=if raw.is_empty(){crate::locale::tr("Автор не добавил описание изменений.").into()}else{raw};ui.set_project_notes_title(title);ui.set_project_version_notes(text.clone());ui.set_project_notes_blocks(ModelRc::default());ui.invoke_render_project_document(text,true);});
    let weak=ui.as_weak();let p=paths.clone();let cfg=config.clone();let available=rows.clone();
    ui.on_open_project_details(move|instance,project,kind,all|{
        let filters=weak.upgrade().map(|ui|(ui.get_modpack_minecraft().to_string(),ui.get_modpack_loader().to_string())).unwrap_or_default();
        show(weak.clone(),p.clone(),cfg.clone(),instance.to_string(),project.to_string(),kind.to_string(),all,filters,available.clone());
    });
    let weak=ui.as_weak();let p=paths.clone();let cfg=config.clone();let available=rows.clone();
    ui.on_open_installed_project(move|instance_id,name|{
        let weak=weak.clone();let p=p.clone();let cfg=cfg.clone();let id=instance_id.to_string();let name=name.to_string();let available=available.clone();
        thread::spawn(move||{
            let result=(||{
                let instance=crate::import::metadata::resolve_instance(&p,&id)?;
                if std::path::Path::new(&name).components().count()!=1{return Err(crate::locale::tr("Некорректное имя мода").to_string());}
                if let Some(item) = ContentRegistry::load(&instance.game_dir).curseforge_mod(&name) {
                    return Ok(item.project_id.clone());
                }
                let provider=ModrinthProvider::new(cfg.lock().unwrap().content.clone());
                let hash=ModrinthProvider::sha512_path(&instance.game_dir.join("mods").join(&name))?;
                provider.version_from_sha512(&hash)?.map(|v|v.project_id).ok_or(crate::locale::tr("Этот JAR не найден в Modrinth").to_string())
            })();
            match result {Ok(project)=>show(weak,p,cfg,id,project,"mod".into(),false,(String::new(),String::new()),available),Err(e)=>{let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_status_text(e.into());});}}
        });
    });
    let weak=ui.as_weak();let cfg=config.clone();let all_pack=pack_rows.clone();
    ui.on_preview_pack_version(move|project,version|{
        let project=project.to_string();let version=version.to_string();let Some(ui)=weak.upgrade()else{return};
        if ui.get_project_detail_id().as_str()!=project||ui.get_project_detail_kind()!="modpack"{return}
        let ticket=PACK_REQUEST.fetch_add(1,Ordering::SeqCst)+1;
        ui.set_project_pack_version(version.clone().into());ui.set_project_pack_ready(false);ui.set_project_pack_loading(true);
        ui.set_project_pack_title(crate::locale::tr("Читаем состав выпуска…").into());ui.set_project_pack_summary(crate::locale::tr("Читаем manifest и каталог архива. Моды и миры пока не устанавливаются.").into());
        ui.set_project_pack_query("".into());ui.set_project_pack_kind("all".into());ui.set_project_pack_rows(ModelRc::default());ui.set_project_detail_tab(2);
        let weak=weak.clone();let cfg=cfg.clone();let all_pack=all_pack.clone();
        thread::spawn(move||{
            let _download=crate::downloads::Scope::new(crate::locale::tr("Предпросмотр онлайн-сборки"));
            let result=(||{let provider=ModrinthProvider::new(cfg.lock().unwrap().content.clone());let selected=provider.version_by_id(&version)?;
                let preview=crate::content::mrpack::preview_modrinth_pack(&provider,&project,&selected)?;
                Ok::<_,String>((selected,preview))})();
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){
                if ticket!=PACK_REQUEST.load(Ordering::SeqCst)||!ui.get_project_detail_open()||ui.get_project_detail_id().as_str()!=project||ui.get_project_pack_version().as_str()!=version{return}
                ui.set_project_pack_loading(false);
                match result {Ok((selected,preview))=>{
                    ui.set_project_pack_title(crate::locale::formatted("{} · выпуск {}", &[format!("{}", preview.name), format!("{}", selected.version_number)], &[]).into());ui.set_project_pack_summary(preview.summary().into());
                    *all_pack.lock().unwrap()=preview.entries.into_iter().map(|e|PackPreviewRow{kind:e.kind.into(),title:e.title.into(),path:e.path.into(),detail:e.detail.into()}).collect();
                    filter_pack(&ui,&all_pack.lock().unwrap());ui.set_project_pack_ready(true);
                },Err(e)=>{ui.set_project_pack_title(crate::locale::tr("Состав пока недоступен").into());ui.set_project_pack_summary(e.into());}}
            });
        });
    });
    let weak=ui.as_weak();let p=paths.clone();
    ui.on_install_project_version(move|instance_id,project_id,version_id,kind|{
        let id=instance_id.to_string();let project=project_id.to_string();let version=version_id.to_string();let kind=kind.to_string();
        let hot=matches!(kind.as_str(),"resourcepack"|"shader");
        let Some(ui) = weak.upgrade() else { return };
        if crate::content_queue_busy(&ui) { return; }
        let reservation = if hot {
            None
        } else {
            let Some(guard) = crate::core::operation::MutationGuard::acquire(&game_running) else {
                ui.set_status_text(crate::locale::tr("Закрой Minecraft перед установкой содержимого.").into());
                return;
            };
            Some(guard)
        };
        ui.set_project_install_busy(true);
        ui.set_content_operation_project(project.clone().into());
        ui.set_content_operation_progress(0);
        ui.set_project_detail_status(crate::locale::tr("Устанавливаем выбранный выпуск…").into());
        let weak=weak.clone();let p=p.clone();let cfg=config.clone();
        thread::spawn(move||{
            let _download=crate::downloads::Scope::new(crate::locale::tr("Установка выбранного выпуска"));
            let progress_weak=weak.clone();let progress_project=project.clone();
            let mut last_update = None::<std::time::Instant>;
            let mut progress = move |name: String, done: u64, total: Option<u64>| {
                let now = std::time::Instant::now();
                if last_update.is_some_and(|last| now.duration_since(last).as_millis() < 100) {
                    return;
                }
                last_update = Some(now);
                let ratio = total.filter(|n| *n > 0).map(|n| (done as f32 / n as f32).min(1.0));
                let status = ratio.map_or_else(|| name.clone(), |value| format!("{name} · {:.0}%", value * 100.0));
                let w = progress_weak.clone();
                let project = progress_project.clone();
                let _ = slint::invoke_from_event_loop(move || if let Some(ui) = w.upgrade() {
                    if ui.get_project_detail_id().as_str() == project {
                        ui.set_project_detail_status(status.clone().into());
                    }
                    ui.set_content_operation_progress((ratio.unwrap_or_default() * 100.0) as i32);
                    ui.set_content_operation_stage(status.clone().into());
                    ui.set_status_text(status.into());
                });
            };
            let result = (|| -> Result<InstallResult, String> {
                crate::downloads::check()?;
                let content = cfg.lock().unwrap().content.clone();
                let curseforge_id = curseforge::project_id(&project);
                let mut instance;
                let title;
                let files = if let Some(id_on_site) = curseforge_id {
                    if kind != "mod" { return Err("CurseForge: unsupported content type.".into()); }
                    instance = crate::import::metadata::resolve_instance(&p, &id)?;
                    let loader = instance.loader.modrinth_slug().ok_or(crate::locale::tr("Для модов нужен загрузчик"))?;
                    let exact = version.parse::<u32>().map_err(|_| "CurseForge: invalid file ID.")?;
                    let mods = instance.game_dir.join("mods");
                    crate::content::repair::create_update_backup(&instance, &mods)?;
                    let client = curseforge::Provider::required()?;
                    title = client.project_title(id_on_site)?;
                    client.install(id_on_site, Some(exact), &instance.minecraft_version, loader, &mods, &mut progress)?
                } else {
                    let provider=ModrinthProvider::new(content);let selected=provider.version_by_id(&version)?;
                    crate::downloads::check()?;
                    if selected.project_id!=project{return Err(crate::locale::tr("Версия принадлежит другому проекту").into());}
                    if kind=="modpack" {
                        let report=crate::content::mrpack::install_modrinth_pack_version(&p,&provider,&project,&selected,&mut|message,percent|progress(message,percent.max(0) as u64,Some(100)))?;
                        return Ok(InstallResult::NewPack(report.instance.id.to_string()));
                    }
                    instance=crate::import::metadata::resolve_instance(&p,&id)?;
                    if !crate::import::metadata::is_game_version(&instance.minecraft_version){return Err(crate::locale::tr("Уточни версию Minecraft в параметрах сборки").into());}
                    title = selected.name.clone();
                    match kind.as_str(){
                        "mod"=>{crate::content::repair::create_update_backup(&instance,&instance.game_dir.join("mods"))?;provider.install_selected_version_progress(&selected,&instance.minecraft_version,instance.loader.modrinth_slug().ok_or(crate::locale::tr("Для модов нужен загрузчик"))?,&instance.game_dir.join("mods"),&mut progress)?},
                        "resourcepack"|"shader"=>{
                            if !selected.game_versions.is_empty()&&!selected.game_versions.contains(&instance.minecraft_version){return Err(crate::locale::tr("Версия не подходит выбранной сборке").into());}
                            let dir=instance.game_dir.join(if kind=="shader"{"shaderpacks"}else{"resourcepacks"});vec![provider.install_primary_file_progress(&selected,&dir,&mut|a,b|progress(crate::locale::tr("Загрузка").into(),a,b))?]
                        },_=>return Err(crate::locale::tr("Неподдерживаемый тип содержимого").into())
                    }
                };
                ContentRegistry::record_saved(&instance.game_dir, &project, &kind, &title,
                    files.first().cloned().into_iter().collect())?;
                PendingContentQueue::edit(&instance.game_dir, |queue| queue.remove(&project, &kind))?;
                if kind == "mod" {
                    instance.mods = scan_mod_directory(&instance.game_dir.join("mods")).map_err(|e| e.to_string())?;
                    save_instance(&p, &instance).map_err(|e| e.to_string())?;
                    Ok(InstallResult::Mods(crate::instance_view::mods(&instance, &p.cache)))
                } else {
                    let (folder, label) = if kind == "shader" {
                        ("shaderpacks", crate::locale::tr("Шейдер"))
                    } else {
                        ("resourcepacks", crate::locale::tr("Ресурспак"))
                    };
                    let rows = crate::instance_view::files(
                        &instance.game_dir, &instance.game_dir.join(folder), label, &p.cache, &kind,
                    );
                    Ok(InstallResult::Files(rows))
                }
            })();
            drop(reservation);
            let _ = slint::invoke_from_event_loop(move || if let Some(ui) = weak.upgrade() {
                ui.set_project_install_busy(false);
                ui.set_content_operation_project("".into());
                ui.set_content_operation_stage("".into());
                match result {
                    Ok(InstallResult::NewPack(installed)) => {
                        ui.set_project_detail_open(false);
                        crate::populate_instances(&ui, &p);
                        ui.set_page(1);
                        ui.set_active_instance_id(installed.clone().into());
                        ui.set_instance_loading(true);
                        ui.invoke_open_instance(installed.into());
                    }
                    Ok(result) => {
                        if ui.get_active_instance_id().as_str() == id {
                            patch_installed_content(&ui, result, &project, &kind);
                        }
                        if ui.get_project_detail_id().as_str() == project {
                            ui.set_project_detail_status(crate::locale::tr("Выбранная версия установлена.").into());
                        }
                        ui.set_status_text(match kind.as_str() {
                            "resourcepack" => crate::locale::tr("Ресурспак скачан. Выбери его в игре; для обновления активных ресурсов — F3+T."),
                            "shader" => crate::locale::tr("Шейдер скачан. Выбери его в меню шейдеров Iris/Oculus; игра продолжает работать."),
                            _ => crate::locale::tr("Выбранная версия установлена."),
                        }.into());
                    }
                    Err(error) => {
                        if ui.get_project_detail_id().as_str() == project {
                            ui.set_project_detail_status(error.clone().into());
                        }
                        ui.set_status_text(error.into());
                    }
                }
            });
        });
    });
}

enum InstallResult {
    NewPack(String),
    Mods(Vec<crate::instance_view::ModRow>),
    Files(Vec<crate::instance_view::FileRow>),
}

fn patch_installed_content(ui: &MainWindow, result: InstallResult, project: &str, kind: &str) {
    crate::mark_catalog_project_state(ui, project, true, false);
    match result {
        InstallResult::Mods(mods) => {
            let mut rows = crate::installed_mod_cards(mods);
            rows.extend(ui.get_installed_mods_all().iter().filter(|row| row.pending && row.project_id.as_str() != project));
            let model = ui.get_installed_mods_all();
            if let Some(existing) = model.as_any().downcast_ref::<VecModel<crate::InstalledModCard>>() {
                existing.set_vec(rows);
            } else {
                ui.set_installed_mods_all(ModelRc::new(VecModel::from(rows)));
            }
            crate::populate_installed_mods_filtered(ui, ui.get_installed_mod_query().as_str());
        }
        InstallResult::Files(files) => {
            let shaders = kind == "shader";
            let current = if shaders { ui.get_shaderpacks() } else { ui.get_resourcepacks() };
            let mut rows = crate::instance_view::file_cards(files);
            rows.extend(current.iter().filter(|row| row.pending && row.project_id.as_str() != project));
            if let Some(existing) = current.as_any().downcast_ref::<VecModel<crate::FileCard>>() {
                existing.set_vec(rows);
            } else if shaders {
                ui.set_shaderpacks(ModelRc::new(VecModel::from(rows)));
            } else {
                ui.set_resourcepacks(ModelRc::new(VecModel::from(rows)));
            }
        }
        InstallResult::NewPack(_) => {}
    }
}


fn show(weak:slint::Weak<MainWindow>,paths:AppPaths,config:Arc<Mutex<AppConfig>>,instance:String,project:String,kind:String,all:bool,catalog:(String,String),available:Arc<Mutex<Vec<ModVersionCard>>>){
    let generation=REQUEST.fetch_add(1,Ordering::SeqCst)+1;
    let w=weak.clone();let project_ui=project.clone();let kind_ui=kind.clone();let instance_ui=instance.clone();
    let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){
        if generation!=REQUEST.load(Ordering::SeqCst){return}
        let fresh=ui.get_project_detail_id().as_str()!=project_ui||ui.get_project_detail_instance().as_str()!=instance_ui;
        ui.set_project_detail_open(true);ui.set_project_detail_website("".into());ui.set_project_details_loading(true);ui.set_project_show_all(all);
        if fresh{PACK_REQUEST.fetch_add(1,Ordering::SeqCst);ui.set_project_detail_tab(0);ui.set_project_version_query("".into());ui.set_project_version_channel("all".into());ui.set_project_version_sort("newest".into());ui.set_project_detail_title(crate::locale::tr("Загружаем карточку…").into());ui.set_project_detail_description("".into());ui.set_project_body_blocks(ModelRc::default());ui.set_project_pack_ready(false);ui.set_project_pack_loading(false);ui.set_project_pack_version("".into());ui.set_project_pack_rows(ModelRc::default());}
        ui.set_project_detail_id(project_ui.into());ui.set_project_detail_kind(kind_ui.into());ui.set_project_detail_instance(instance_ui.into());ui.set_project_detail_status(crate::locale::tr("Получаем информацию и версии…").into());ui.set_project_versions(ModelRc::default());
    });
    thread::spawn(move||{
        let result=(||{
            let selected=if kind=="modpack"||instance.is_empty(){None}else{Some(crate::import::metadata::resolve_instance(&paths,&instance)?)};
            let context=VersionContext::new(&kind,selected.as_ref(),all,&catalog.0,&catalog.1)?;
            let cf = curseforge::project_id(&project);
            let (info, versions, website) = if let Some(id) = cf {
                curseforge::Provider::required()?.details(id, &context.minecraft, context.loader.as_deref().unwrap_or_default())?
            } else {
                let provider=ModrinthProvider::new(config.lock().unwrap().content.clone());
                (provider.project_info(&project)?, provider.project_versions(&project,&context.minecraft,context.loader.as_deref())?, String::new())
            };
            let versions=versions.into_iter().filter(|v|!context.standalone||context.compatible(&kind,v,None)).collect::<Vec<_>>();
            let latest=versions.iter().map(|v|v.date_published.as_str()).max().unwrap_or("").to_string();
            let rows=versions.into_iter().map(|v|{
                let compatible=context.compatible(&kind,&v,selected.as_ref()) && (cf.is_none() ||
                    (!v.files.is_empty() && !v.game_versions.is_empty() && !v.loaders.is_empty()));let file=v.files.iter().find(|f|f.primary).or(v.files.first());
                let filename=file.map(|f|f.filename.clone()).unwrap_or_default();let size=file.filter(|f|f.size>0).map(|f|crate::format_bytes(f.size)).unwrap_or_default();
                ModVersionCard{id:v.id.into(),name:if v.name.is_empty(){v.version_number.clone().into()}else{v.name.into()},number:v.version_number.into(),meta:v.game_versions.join(", ").into(),notes:v.changelog.into(),compatible,channel:v.version_type.into(),date:v.date_published.chars().take(10).collect::<String>().into(),published:v.date_published.clone().into(),loaders:v.loaders.join(" · ").into(),filename:filename.into(),size:size.into(),latest:v.date_published==latest}
            }).collect::<Vec<_>>();
            let build=if context.standalone{crate::locale::formatted("Новая сборка · Minecraft {} · {}", &[format!("{}", if context.minecraft.is_empty(){"любой"}else{&context.minecraft}), format!("{}", context.loader.as_deref().unwrap_or("любой загрузчик"))], &[])}
                else{selected.map(|i|format!("{} · Minecraft {} · {}",i.name,i.minecraft_version,i.loader.label())).unwrap_or_else(||crate::locale::tr("Выбери сборку для установки").into())};
            Ok::<_,String>((info,rows,build,website))
        })();
        let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){
            if generation!=REQUEST.load(Ordering::SeqCst){return}ui.set_project_details_loading(false);
            match result {Ok((info,rows,build,website))=>{
                ui.set_project_detail_website(website.into());
                ui.set_project_detail_title(if curseforge::project_id(&project).is_some() { format!("{} · CurseForge", info.title).into() } else { info.title.into() });let text=format!("{}\n\n{}",info.description,info.body);ui.set_project_detail_description(text.clone().into());ui.invoke_render_project_document(text.into(),false);
                ui.set_project_build_label(build.into());ui.set_project_version_total(rows.len() as i32);
                ui.set_project_detail_status(if kind=="modpack"{crate::locale::formatted("Выпусков: {} · выбери «Состав», чтобы посмотреть файлы и точные зависимости", &[format!("{}", rows.len())], &[])}else{crate::locale::formatted("Доступно версий: {} · обязательные зависимости устанавливаются автоматически", &[format!("{}", rows.len())], &[])}.into());
                *available.lock().unwrap()=rows;filter(&ui,&available.lock().unwrap());
            },Err(e)=>{ui.set_project_build_label(crate::locale::tr("Проверь Minecraft и загрузчик сборки").into());ui.set_project_detail_status(e.into());}}
        });
    });
}
fn filter(ui:&MainWindow,all:&[ModVersionCard]){
    let rows=filtered_versions(all,ui.get_project_version_query().as_str(),ui.get_project_version_channel().as_str(),ui.get_project_version_sort().as_str());
    ui.set_project_versions(ModelRc::from(std::rc::Rc::new(VecModel::from(rows))));
}
pub fn filtered_versions(all:&[ModVersionCard],query:&str,channel:&str,sort:&str)->Vec<ModVersionCard>{
    let query=query.to_lowercase();let mut rows=all.iter().filter(|v|{let text=format!("{} {} {} {} {}",v.name,v.number,v.meta,v.loaders,v.filename).to_lowercase();(channel=="all"||v.channel==channel)&&query.split_whitespace().all(|t|text.contains(t))}).cloned().collect::<Vec<_>>();
    rows.sort_by(|a,b|if sort=="oldest"{a.published.cmp(&b.published)}else{b.published.cmp(&a.published)});rows
}
fn filter_pack(ui:&MainWindow,all:&[PackPreviewRow]){
    let query=ui.get_project_pack_query().to_lowercase();let kind=ui.get_project_pack_kind();
    let rows=all.iter().filter(|r|(kind=="all"||r.kind==kind)&&query.split_whitespace().all(|token|format!("{} {} {}",r.title,r.path,r.detail).to_lowercase().contains(token))).cloned().collect::<Vec<_>>();
    ui.set_project_pack_rows(ModelRc::from(std::rc::Rc::new(VecModel::from(rows))));
}
