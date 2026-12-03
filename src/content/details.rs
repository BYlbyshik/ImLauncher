use std::{sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},thread};
use slint::{ComponentHandle,ModelRc,VecModel};
use crate::{MainWindow,ModVersionCard,PackPreviewRow,core::{config::{AppConfig,save_instance},models::Instance,paths::AppPaths},content::{modrinth::{ModrinthProvider,ProjectVersion},registry::ContentRegistry,scanner::scan_mod_directory}};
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
        if !hot && game_running.load(Ordering::SeqCst){if let Some(ui)=weak.upgrade(){ui.set_status_text(crate::locale::tr("Закрой Minecraft перед установкой содержимого.").into());}return}
        let Some(ui)=weak.upgrade()else{return};if ui.get_project_install_busy()||!ui.get_content_operation_project().is_empty(){return}
        let reserved=if !hot {if game_running.swap(true,Ordering::SeqCst){return}true}else{false};
        ui.set_project_install_busy(true);ui.set_project_detail_status(crate::locale::tr("Устанавливаем выбранный выпуск…").into());
        let weak=weak.clone();let p=p.clone();let cfg=config.clone();let running=game_running.clone();
        thread::spawn(move||{
            let _download=crate::downloads::Scope::new(crate::locale::tr("Установка выбранного выпуска"));
            let progress_weak=weak.clone();let progress_project=project.clone();
            let mut progress=move|name:String,done:u64,total:Option<u64>|{
                let status=format!("{} · {}%",name,total.filter(|v|*v>0).map(|v|done.saturating_mul(100)/v).unwrap_or(0));
                let w=progress_weak.clone();let project=progress_project.clone();let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){if ui.get_project_detail_id().as_str()==project{ui.set_project_detail_status(status.clone().into());}ui.set_status_text(status.into());});
            };
            let result=(||->Result<(String,bool),String>{
                crate::downloads::check()?;
                let provider=ModrinthProvider::new(cfg.lock().unwrap().content.clone());let selected=provider.version_by_id(&version)?;
                crate::downloads::check()?;
                if selected.project_id!=project{return Err(crate::locale::tr("Версия принадлежит другому проекту").into());}
                if kind=="modpack" {
                    let report=crate::content::mrpack::install_modrinth_pack_version(&p,&provider,&project,&selected,&mut|message,percent|progress(message,percent.max(0) as u64,Some(100)))?;
                    return Ok((report.instance.id.to_string(),true));
                }
                let mut instance=crate::import::metadata::resolve_instance(&p,&id)?;
                if !crate::import::metadata::is_game_version(&instance.minecraft_version){return Err(crate::locale::tr("Уточни версию Minecraft в параметрах сборки").into());}
                let files=match kind.as_str(){
                    "mod"=>{crate::content::repair::create_update_backup(&instance,&instance.game_dir.join("mods"))?;provider.install_selected_version_progress(&selected,&instance.minecraft_version,instance.loader.modrinth_slug().ok_or(crate::locale::tr("Для модов нужен загрузчик"))?,&instance.game_dir.join("mods"),&mut progress)?},
                    "resourcepack"|"shader"=>{
                        if !selected.game_versions.is_empty()&&!selected.game_versions.contains(&instance.minecraft_version){return Err(crate::locale::tr("Версия не подходит выбранной сборке").into());}
                        let dir=instance.game_dir.join(if kind=="shader"{"shaderpacks"}else{"resourcepacks"});vec![provider.install_primary_file_progress(&selected,&dir,&mut|a,b|progress(crate::locale::tr(crate::locale::tr("Загрузка")).into(),a,b))?]
                    },_=>return Err(crate::locale::tr("Неподдерживаемый тип содержимого").into())
                };
                ContentRegistry::record_saved(&instance.game_dir,&project,&kind,&selected.name,files.first().cloned().into_iter().collect())?;
                if kind=="mod" {instance.mods=scan_mod_directory(&instance.game_dir.join("mods")).map_err(|e|e.to_string())?;save_instance(&p,&instance).map_err(|e|e.to_string())?;}
                Ok((id.clone(),false))
            })();
            if reserved {running.store(false,Ordering::SeqCst);}
            let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){ui.set_project_install_busy(false);match result{
                Ok((installed,new_pack))=>{
                    if new_pack{ui.set_project_detail_open(false);crate::populate_instances(&ui,&p);ui.set_page(1);ui.set_active_instance_id(installed.clone().into());}
                    ui.set_instance_loading(true);ui.invoke_open_instance(installed.into());ui.set_project_detail_status(crate::locale::tr("Выбранная версия установлена.").into());ui.set_status_text(if kind=="resourcepack"{crate::locale::tr("Ресурспак скачан. Выбери его в игре; для обновления активных ресурсов — F3+T.")}else if kind=="shader"{crate::locale::tr("Шейдер скачан. Выбери его в меню шейдеров Iris/Oculus; игра продолжает работать.")}else{crate::locale::tr("Выбранная версия установлена.")}.into());
                },Err(e)=>{ui.set_project_detail_status(e.clone().into());ui.set_status_text(e.into());}}});
        });
    });
}

fn show(weak:slint::Weak<MainWindow>,paths:AppPaths,config:Arc<Mutex<AppConfig>>,instance:String,project:String,kind:String,all:bool,catalog:(String,String),available:Arc<Mutex<Vec<ModVersionCard>>>){
    let generation=REQUEST.fetch_add(1,Ordering::SeqCst)+1;
    let w=weak.clone();let project_ui=project.clone();let kind_ui=kind.clone();let instance_ui=instance.clone();
    let _=slint::invoke_from_event_loop(move||if let Some(ui)=w.upgrade(){
        if generation!=REQUEST.load(Ordering::SeqCst){return}
        let fresh=ui.get_project_detail_id().as_str()!=project_ui||ui.get_project_detail_instance().as_str()!=instance_ui;
        ui.set_project_detail_open(true);ui.set_project_details_loading(true);ui.set_project_show_all(all);
        if fresh{PACK_REQUEST.fetch_add(1,Ordering::SeqCst);ui.set_project_detail_tab(0);ui.set_project_version_query("".into());ui.set_project_version_channel("all".into());ui.set_project_version_sort("newest".into());ui.set_project_detail_title(crate::locale::tr("Загружаем карточку…").into());ui.set_project_detail_description("".into());ui.set_project_body_blocks(ModelRc::default());ui.set_project_pack_ready(false);ui.set_project_pack_loading(false);ui.set_project_pack_version("".into());ui.set_project_pack_rows(ModelRc::default());}
        ui.set_project_detail_id(project_ui.into());ui.set_project_detail_kind(kind_ui.into());ui.set_project_detail_instance(instance_ui.into());ui.set_project_detail_status(crate::locale::tr("Получаем информацию и версии…").into());ui.set_project_versions(ModelRc::default());
    });
    thread::spawn(move||{
        let result=(||{
            let provider=ModrinthProvider::new(config.lock().unwrap().content.clone());let info=provider.project_info(&project)?;
            let selected=if kind=="modpack"||instance.is_empty(){None}else{Some(crate::import::metadata::resolve_instance(&paths,&instance)?)};
            let context=VersionContext::new(&kind,selected.as_ref(),all,&catalog.0,&catalog.1)?;
            let versions=provider.project_versions(&project,&context.minecraft,context.loader.as_deref())?;
            let versions=versions.into_iter().filter(|v|!context.standalone||context.compatible(&kind,v,None)).collect::<Vec<_>>();
            let latest=versions.iter().map(|v|v.date_published.as_str()).max().unwrap_or("").to_string();
            let rows=versions.into_iter().map(|v|{
                let compatible=context.compatible(&kind,&v,selected.as_ref());let file=v.files.iter().find(|f|f.primary).or(v.files.first());
                let filename=file.map(|f|f.filename.clone()).unwrap_or_default();let size=file.filter(|f|f.size>0).map(|f|crate::format_bytes(f.size)).unwrap_or_default();
                ModVersionCard{id:v.id.into(),name:if v.name.is_empty(){v.version_number.clone().into()}else{v.name.into()},number:v.version_number.into(),meta:v.game_versions.join(", ").into(),notes:v.changelog.into(),compatible,channel:v.version_type.into(),date:v.date_published.chars().take(10).collect::<String>().into(),published:v.date_published.clone().into(),loaders:v.loaders.join(" · ").into(),filename:filename.into(),size:size.into(),latest:v.date_published==latest}
            }).collect::<Vec<_>>();
            let build=if context.standalone{crate::locale::formatted("Новая сборка · Minecraft {} · {}", &[format!("{}", if context.minecraft.is_empty(){"любой"}else{&context.minecraft}), format!("{}", context.loader.as_deref().unwrap_or("любой загрузчик"))], &[])}
                else{selected.map(|i|format!("{} · Minecraft {} · {}",i.name,i.minecraft_version,i.loader.label())).unwrap_or_else(||crate::locale::tr("Выбери сборку для установки").into())};
            Ok::<_,String>((info,rows,build))
        })();
        let _=slint::invoke_from_event_loop(move||if let Some(ui)=weak.upgrade(){
            if generation!=REQUEST.load(Ordering::SeqCst){return}ui.set_project_details_loading(false);
            match result {Ok((info,rows,build))=>{
                ui.set_project_detail_title(info.title.into());let text=format!("{}\n\n{}",info.description,info.body);ui.set_project_detail_description(text.clone().into());ui.invoke_render_project_document(text.into(),false);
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
