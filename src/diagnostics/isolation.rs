//! Guided exclusion of dependency groups. Every trial is reversible and hashed.
use crate::{
    Doctor, MainWindow,
    core::{config::load_instances, models::Instance, paths::AppPaths},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use slint::ComponentHandle;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};
#[derive(Clone, Serialize, Deserialize)]
struct Node {
    file: String,
    hash: String,
    ids: Vec<String>,
    deps: Vec<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Trial {
    instance: uuid::Uuid,
    nodes: Vec<Node>,
    groups: Vec<Vec<String>>,
    testing: Vec<String>,
    round: u32,
    finished: bool,
}
fn location(paths: &AppPaths, i: &Instance) -> PathBuf {
    paths
        .root
        .join("diagnostic-trials")
        .join(format!("{}.json", i.id))
}
fn hash(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut sha = Sha256::new();
    io::copy(&mut file, &mut sha)?;
    Ok(hex::encode(sha.finalize()))
}
fn metadata(path: &Path) -> io::Result<Node> {
    let mut node = Node {
        file: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
        hash: hash(path)?,
        ids: vec![],
        deps: vec![],
    };
    let mut zip = zip::ZipArchive::new(fs::File::open(path)?).map_err(io::Error::other)?;
    let fabric = zip.by_name("fabric.mod.json").ok().and_then(|file| {
        if file.size() > 1024 * 1024 {
            return None;
        }
        let mut text = String::new();
        file.take(1024 * 1024 + 1).read_to_string(&mut text).ok()?;
        serde_json::from_str::<serde_json::Value>(&text).ok()
    });
    if let Some(value) = fabric {
        if let Some(id) = value["id"].as_str() {
            node.ids.push(id.into())
        }
        if let Some(ids) = value["provides"].as_array() {
            node.ids
                .extend(ids.iter().filter_map(|v| v.as_str()).map(str::to_string));
        }
        if let Some(deps) = value["depends"].as_object() {
            node.deps.extend(deps.keys().cloned());
        }
        return Ok(node);
    }
    for name in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
        if let Ok(file) = zip.by_name(name) {
            if file.size() > 1024 * 1024 {
                continue;
            }
            let mut text = String::new();
            file.take(1024 * 1024 + 1).read_to_string(&mut text)?;
            let value: toml::Value = toml::from_str(&text).map_err(io::Error::other)?;
            if let Some(mods) = value.get("mods").and_then(|v| v.as_array()) {
                node.ids.extend(
                    mods.iter()
                        .filter_map(|v| v.get("modId").and_then(|v| v.as_str()))
                        .map(str::to_string),
                );
            }
            if let Some(deps) = value.get("dependencies").and_then(|v| v.as_table()) {
                for list in deps.values().filter_map(|v| v.as_array()) {
                    for dep in list {
                        let required = dep
                            .get("mandatory")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                            || dep.get("type").and_then(|v| v.as_str()) == Some("required");
                        if required {
                            if let Some(id) = dep.get("modId").and_then(|v| v.as_str()) {
                                node.deps.push(id.into())
                            }
                        }
                    }
                }
            }
            break;
        }
    }
    Ok(node)
}
fn groups(nodes: &[Node]) -> Vec<Vec<String>> {
    let mut owners = BTreeMap::<String, usize>::new();
    for (i, n) in nodes.iter().enumerate() {
        for id in &n.ids {
            owners.insert(id.clone(), i);
        }
    }
    let mut counts = vec![BTreeSet::new(); nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        for dep in &n.deps {
            if let Some(j) = owners.get(dep) {
                if *j != i {
                    counts[*j].insert(i);
                }
            }
        }
    }
    let mut pinned = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            (counts[i].len() > 1
                || n.ids.is_empty()
                || n.file
                    .starts_with(crate::cosmetics::INTERNAL_RUNTIME_MOD_PREFIX))
            .then_some(i)
        })
        .collect::<BTreeSet<_>>();
    loop {
        let before = pinned.len();
        for i in pinned.clone() {
            for dep in &nodes[i].deps {
                if let Some(j) = owners.get(dep) {
                    pinned.insert(*j);
                }
            }
        }
        if pinned.len() == before {
            break;
        }
    }
    let mut parent = (0..nodes.len()).collect::<Vec<_>>();
    fn root(p: &[usize], mut i: usize) -> usize {
        while p[i] != i {
            i = p[i]
        }
        i
    }
    for (i, n) in nodes.iter().enumerate() {
        if pinned.contains(&i) {
            continue;
        }
        for dep in &n.deps {
            if let Some(j) = owners.get(dep) {
                if !pinned.contains(j) {
                    let a = root(&parent, i);
                    let b = root(&parent, *j);
                    parent[b] = a;
                }
            }
        }
    }
    let mut groups = BTreeMap::<usize, Vec<String>>::new();
    for (i, n) in nodes.iter().enumerate() {
        if !pinned.contains(&i) {
            groups
                .entry(root(&parent, i))
                .or_default()
                .push(n.file.clone());
        }
    }
    groups.into_values().collect()
}
impl Trial {
    fn save(&self, paths: &AppPaths, i: &Instance) -> io::Result<()> {
        crate::core::files::atomic_write(
            &location(paths, i),
            &serde_json::to_vec_pretty(self).map_err(io::Error::other)?,
        )
    }
    fn load(paths: &AppPaths, i: &Instance) -> io::Result<Self> {
        let trial: Self =
            serde_json::from_slice(&fs::read(location(paths, i))?).map_err(io::Error::other)?;
        if trial.instance != i.id {
            return Err(io::Error::other(crate::locale::tr("Журнал другой сборки")));
        }
        for n in &trial.nodes {
            if n.file.contains(['/', '\\', ':']) || !n.file.ends_with(".jar") {
                return Err(io::Error::other(crate::locale::tr("Повреждён журнал проверки")));
            }
        }
        let known=trial.nodes.iter().map(|n|n.file.as_str()).collect::<BTreeSet<_>>();
        if trial.groups.iter().flatten().chain(trial.testing.iter()).any(|n|!known.contains(n.as_str())){return Err(io::Error::other(crate::locale::tr("Журнал содержит файл вне исходного набора")));}
        Ok(trial)
    }
    fn validate(&self, i: &Instance) -> io::Result<()> {
        for n in &self.nodes {
            let a = i.game_dir.join("mods").join(&n.file);
            let b = i.game_dir.join("mods").join(format!("{}.disabled", n.file));
            let path = if a.is_file() { a } else { b };
            if hash(&path)? != n.hash {
                return Err(io::Error::other(crate::locale::formatted("{} изменён. Восстанови исходный файл перед продолжением.", &[format!("{}", n.file)], &[])));
            }
        }
        Ok(())
    }
    fn restore(&mut self, paths: &AppPaths, i: &Instance) -> io::Result<()> {
        self.validate(i)?;
        let names = self
            .testing
            .iter()
            .filter(|n| {
                i.game_dir
                    .join("mods")
                    .join(format!("{n}.disabled"))
                    .is_file()
            })
            .map(|n| format!("{n}.disabled"))
            .collect::<Vec<_>>();
        crate::content::toggle::set_enabled(&i.game_dir.join("mods"), &names, true)?;
        self.testing.clear();
        self.save(paths, i)
    }
    fn text(&self) -> String {
        if self.groups.is_empty() {
            return crate::locale::tr("Подходящих независимых групп не осталось. Причина может быть в Java, общих библиотеках или взаимодействии нескольких модов. Это не доказательство виновности последнего файла.").into();
        }
        let names = self
            .groups
            .iter()
            .flatten()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        crate::locale::formatted("Шаг {} · групп-кандидатов: {}\n\n{}\n\n{}", &[format!("{}", self.round), format!("{}", self.groups.len()), format!("{}", if self.testing.is_empty() {
                "Подготовь проверку, затем запусти сборку и проверь, повторился ли ИСХОДНЫЙ сбой."
            } else {
                "Часть модов временно отключена. Запусти сборку и вернись сюда с результатом. До ответа новые изменения не применяются."
            }), format!("{}", names)], &[])
    }
}
pub fn action(paths: &AppPaths, i: &Instance, command: &str) -> io::Result<String> {
    if command == "start" {
        if location(paths,i).exists() {
            let old=Trial::load(paths,i)?;
            if !old.testing.is_empty() {
                return Ok(old.text());
            }
        }
        let mut nodes = vec![];
        for entry in fs::read_dir(i.game_dir.join("mods"))?.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "jar") {
                nodes.push(metadata(&path)?);
            }
        }
        let trial = Trial {
            instance: i.id,
            groups: groups(&nodes),
            nodes,
            testing: vec![],
            round: 1,
            finished: false,
        };
        trial.save(paths, i)?;
        return Ok(trial.text());
    }
    let mut trial = Trial::load(paths, i)?;
    match command {
        "prepare" => {
            if trial.finished {
                return Ok(trial.text());
            }
            if !trial.testing.is_empty() {
                return Err(io::Error::other(
                    crate::locale::tr("Сначала сообщи результат предыдущей проверки"),
                ));
            }
            trial.validate(i)?;
            let count = trial.groups.len().div_ceil(2);
            let selected = trial
                .groups
                .iter()
                .take(count)
                .flatten()
                .cloned()
                .collect::<Vec<_>>();
            trial.testing = selected.clone();
            trial.save(paths, i)?;
            crate::content::toggle::set_enabled(&i.game_dir.join("mods"), &selected, false)?;
        }
        "same" | "fixed" => {
            if trial.testing.is_empty() {
                return Err(io::Error::other(crate::locale::tr("Сначала подготовь проверку")));
            }
            let tested = trial.testing.iter().cloned().collect::<BTreeSet<_>>();
            trial.restore(paths, i)?;
            trial
                .groups
                .retain(|g| g.iter().any(|n| tested.contains(n)) == (command == "fixed"));
            trial.round += 1;
            if trial.groups.len() <= 1 {
                trial.finished = true;
            }
            trial.save(paths, i)?;
        }
        "restore" | "different" => {
            trial.restore(paths, i)?;
            if command == "restore" {
                trial.finished = true;
                trial.save(paths, i)?;
            }
        }
        _ => return Err(io::Error::other(crate::locale::tr("Неизвестное действие"))),
    }
    Ok(if trial.finished && !trial.groups.is_empty() {
        crate::locale::formatted("Исходные файлы восстановлены. Группа для дальнейшей проверки:\n\n{}\n\nЭто кандидат, а не доказанный виновник. Проверь версии и зависимости; возможен конфликт с другой группой.", &[format!("{}", trial
                .groups
                .iter()
                .flatten()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"))], &[])
    } else {
        trial.text()
    })
}
pub fn register(ui: &MainWindow, paths: AppPaths, running: Arc<AtomicBool>) {
    let weak = ui.as_weak();
    ui.global::<Doctor>().on_action(move |cmd| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.global::<Doctor>().get_busy() {
            return;
        }
        let Some(guard) = crate::core::operation::MutationGuard::acquire(&running) else {
            ui.global::<Doctor>()
                .set_body(crate::locale::tr("Закрой Minecraft и дождись завершения операций.").into());
            return;
        };
        let id = ui.get_diagnostic_instance_id().to_string();
        let Some(i) = load_instances(&paths)
            .ok()
            .and_then(|a| a.into_iter().find(|i| i.id.to_string() == id))
        else {
            return;
        };
        let weak = ui.as_weak();
        let p = paths.clone();
        ui.global::<Doctor>().set_busy(true);
        std::thread::spawn(move || {
            let result = action(&p, &i, cmd.as_str());
            drop(guard);
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.global::<Doctor>().set_busy(false);
                    ui.global::<Doctor>()
                        .set_body(result.unwrap_or_else(|e| e.to_string()).into());
                    crate::populate_instance_detail(&ui, &p, &id);
                }
            });
        });
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn a_dependency_of_a_pinned_library_also_stays_enabled(){let n=|id:&str,deps:Vec<&str>|Node{file:format!("{id}.jar"),hash:String::new(),ids:vec![id.into()],deps:deps.into_iter().map(str::to_string).collect()};let g=groups(&[n("base",vec![]),n("api",vec!["base"]),n("a",vec!["api"]),n("b",vec!["api"])]);assert!(g.iter().flatten().all(|f|f!="base.jar"&&f!="api.jar"));}
    #[test]fn exclusion_rounds_restore_original_bytes_and_ignore_previously_disabled_mods(){
        use std::io::Write;
        let root=std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());let p=AppPaths{root:root.clone(),instances:root.clone(),cache:root.clone(),objects:root.clone(),logs:root.clone(),servers:root.clone(),runtime:root.clone(),cosmetics:root.clone()};let i=Instance{id:uuid::Uuid::new_v4(),name:"Trial".into(),minecraft_version:"1.20.1".into(),loader:crate::core::models::LoaderKind::Fabric,loader_version:None,game_dir:root.join("game"),icon_path:None,java_path:None,memory_mb:4096,launch:Default::default(),source:crate::core::models::InstanceSource::Native,mods:vec![]};let dir=i.game_dir.join("mods");fs::create_dir_all(&dir).unwrap();
        for id in ["a","b","c"]{let mut zip=zip::ZipWriter::new(fs::File::create(dir.join(format!("{id}.jar"))).unwrap());zip.start_file("fabric.mod.json",zip::write::SimpleFileOptions::default()).unwrap();zip.write_all(format!("{{\"id\":\"{id}\",\"version\":\"1\"}}").as_bytes()).unwrap();zip.finish().unwrap();}
        fs::write(dir.join("before.jar.disabled"),b"leave alone").unwrap();let original=hash(&dir.join("a.jar")).unwrap();action(&p,&i,"start").unwrap();action(&p,&i,"prepare").unwrap();assert_eq!(Trial::load(&p,&i).unwrap().testing.len(),2);action(&p,&i,"fixed").unwrap();assert!(dir.join("a.jar").is_file()&&dir.join("b.jar").is_file()&&dir.join("c.jar").is_file());action(&p,&i,"prepare").unwrap();action(&p,&i,"fixed").unwrap();let trial=Trial::load(&p,&i).unwrap();assert!(trial.finished);assert!(trial.testing.is_empty());assert_eq!(trial.groups.len(),1);assert_eq!(hash(&dir.join("a.jar")).unwrap(),original);assert_eq!(fs::read(dir.join("before.jar.disabled")).unwrap(),b"leave alone");fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn shared_dependency_stays_enabled_and_unique_addon_is_grouped() {
        let n = |name: &str, deps: Vec<&str>| Node {
            file: format!("{name}.jar"),
            hash: String::new(),
            ids: vec![name.into()],
            deps: deps.into_iter().map(str::to_string).collect(),
        };
        let g = groups(&[
            n("api", vec![]),
            n("a", vec!["api"]),
            n("b", vec!["api"]),
            n("addon", vec!["a"]),
        ]);
        assert_eq!(g.len(), 2);
        assert!(g.iter().all(|g| !g.contains(&"api.jar".into())));
        assert!(
            g.iter()
                .any(|g| g.contains(&"a.jar".into()) && g.contains(&"addon.jar".into()))
        );
    }
}
