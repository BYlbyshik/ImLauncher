//! Prepare the selected runtime before atomically committing an instance change.
use std::{fs,io::Write};
use crate::core::{paths::AppPaths,config::{load_instances,save_instance}};

pub fn update(paths:&AppPaths,id:&str,target:&str)->Result<(),String> {
    let mut instance=load_instances(paths).map_err(|e|e.to_string())?.into_iter().find(|i|i.id.to_string()==id).ok_or(crate::locale::tr("Сборка не найдена"))?;
    let available=crate::fetch_loader_versions(&instance.loader,&instance.minecraft_version)?;
    if !available.iter().any(|v|v==target){return Err(crate::locale::tr("Версия загрузчика не найдена для Minecraft этой сборки").into());}
    let observed=instance.clone();
    let file=paths.instances.join(id).join("instance.json");
    let original=fs::read(&file).map_err(|e|e.to_string())?;
    let backup=paths.instances.join(id).join(format!("instance-before-loader-{}.json",chrono::Local::now().format("%Y%m%d-%H%M%S")));
    crate::core::files::atomic_write(&backup,&original).map_err(|e|e.to_string())?;
    instance.loader_version=Some(target.into());
    fs::create_dir_all(&paths.logs).map_err(|e|e.to_string())?;
    let mut log=fs::File::create(paths.logs.join(format!("loader-update-{id}.log"))).map_err(|e|e.to_string())?;
    let mut progress=|stage:String|{let _=writeln!(log,"{stage}");let _=log.flush();};
    progress(format!("{}: {} → {target}",instance.name,observed.loader_version.as_deref().unwrap_or("авто")));
    let profile=crate::runtime::launcher::prepare_loader_only(paths,&instance,&mut progress)?;
    let mut current=load_instances(paths).map_err(|e|e.to_string())?.into_iter().find(|i|i.id.to_string()==id).ok_or(crate::locale::tr("Сборка удалена"))?;
    if current.minecraft_version!=observed.minecraft_version||current.loader!=observed.loader||current.loader_version!=observed.loader_version{return Err(crate::locale::tr("Параметры сборки изменились во время установки. Новый runtime подготовлен, запись не перезаписана.").into());}
    current.loader_version=Some(target.into());
    save_instance(paths,&current).map_err(|e|e.to_string())?;
    let report=serde_json::json!({"instance":current.name,"minecraft":current.minecraft_version,"previous":observed.loader_version,"new":target,"runtime_profile":profile.get("id"),"backup":backup,"runtime_installed":true,"libraries_verified":true,"game_started":false});
    crate::core::files::atomic_write(&paths.logs.join(format!("loader-update-{id}.json")),&serde_json::to_vec_pretty(&report).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    progress(crate::locale::tr("Загрузчик установлен, библиотеки проверены, параметры сборки сохранены.").into());
    Ok(())
}
