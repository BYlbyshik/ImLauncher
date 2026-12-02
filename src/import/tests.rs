use super::{
    adapters,
    discovery::{self, LauncherKind},
    parsers::enumerate_instances,
    transfer::{ImportMode, import_instance},
};
use crate::core::{models::LoaderKind, paths::AppPaths};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
};
fn fixture() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(format!("import13-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    root
}
fn write(root: &Path, name: &str, value: serde_json::Value) {
    let file = root.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
}
fn paths(root: &Path) -> AppPaths {
    let p = AppPaths {
        root: root.into(),
        instances: root.join("instances"),
        cache: root.join("cache"),
        objects: root.join("objects"),
        logs: root.join("logs"),
        servers: root.join("servers"),
        runtime: root.join("runtime"),
        cosmetics: root.join("cosmetics"),
    };
    p.ensure().unwrap();
    p
}
#[test]
fn known_manifest_formats_keep_exact_minecraft_and_loader_versions() {
    let cases = [
        (
            "ATLauncher",
            "instance.json",
            json!({"id":"1.20.1","launcher":{"name":"ATL","loaderVersion":{"type":"forge","version":"1.20.1-47.4.0"},"maximumMemory":6144}}),
            LauncherKind::AtLauncher,
            LoaderKind::Forge,
            "1.20.1",
            "47.4.0",
        ),
        (
            "GDLauncher",
            "instance.json",
            json!({"name":"Carbon","game_configuration":{"version":{"release":"1.21.1","modloaders":[{"type":"Neoforge","version":"21.1.248"}]},"memory":{"max_mb":6144}}}),
            LauncherKind::GdLauncher,
            LoaderKind::NeoForge,
            "1.21.1",
            "21.1.248",
        ),
        (
            "GDLegacy",
            "config.json",
            json!({"name":"Legacy","loader":{"mcVersion":"1.20.1","loaderType":"forge","loaderVersion":"47.2.0"}}),
            LauncherKind::GdLauncher,
            LoaderKind::Forge,
            "1.20.1",
            "47.2.0",
        ),
        (
            "XMCL",
            "instance.json",
            json!({"name":"X","runtime":{"minecraft":"1.21.8","fabricLoader":"0.17.2"}}),
            LauncherKind::Xmcl,
            LoaderKind::Fabric,
            "1.21.8",
            "0.17.2",
        ),
        (
            "FTB-old",
            "instance.json",
            json!({"name":"FTB","mcVersion":"1.20.1","modLoader":"forge-47.3.0"}),
            LauncherKind::Ftb,
            LoaderKind::Forge,
            "1.20.1",
            "47.3.0",
        ),
        (
            "FTB-new",
            ".ftbapp/instance.json",
            json!({"name":"FTB-new","mcVersion":"1.21.1","modLoader":"neoforge-21.1.248"}),
            LauncherKind::Ftb,
            LoaderKind::NeoForge,
            "1.21.1",
            "21.1.248",
        ),
        (
            "Technic",
            "bin/version.json",
            json!({"id":"technic","inheritsFrom":"1.12.2","mainClass":"net.minecraft.launchwrapper.Launch","libraries":[{"name":"net.minecraftforge:forge:1.12.2-14.23.5.2860"}]}),
            LauncherKind::Technic,
            LoaderKind::Forge,
            "1.12.2",
            "14.23.5.2860",
        ),
    ];
    let base = fixture();
    for (name, file, doc, kind, loader, mc, version) in cases {
        let root = base.join(name);
        write(&root, file, doc);
        if name == "GDLauncher" {
            fs::create_dir_all(root.join("instance/mods")).unwrap();
        }
        let found = discovery::detect_source(&root).unwrap();
        assert_eq!(found.kind, kind, "{name}");
        let items = enumerate_instances(&found.kind, &root).unwrap();
        assert_eq!(items.len(), 1, "{name}");
        assert_eq!(items[0].minecraft_version, mc, "{name}");
        assert_eq!(items[0].loader, loader, "{name}");
        assert_eq!(items[0].loader_version.as_deref(), Some(version), "{name}");
        if name == "GDLauncher" {
            assert_eq!(items[0].game_dir, root.join("instance"));
            assert_eq!(items[0].memory_mb, 6144);
        }
    }
}
#[test]
fn ftb_new_version_targets_override_pack_release_and_recover_loader() {
    let root = fixture();
    write(
        &root,
        ".ftbapp/instance.json",
        json!({"name":"Pack","version":"9.99.1","mcVersion":"1.20.1","modLoader":"forge"}),
    );
    write(&root, "version.json", json!({"__comment":"only marker"}));
    write(
        &root,
        ".ftbapp/version.json",
        json!({"name":"9.99.1","targets":[{"name":"minecraft","type":"game","version":"1.20.1"},{"name":"forge","type":"modloader","version":"47.4.0"}]}),
    );
    let items = enumerate_instances(&LauncherKind::Ftb, &root).unwrap();
    assert_eq!(items[0].minecraft_version, "1.20.1");
    assert_eq!(items[0].loader_version.as_deref(), Some("47.4.0"));
}
#[test]
fn portable_multimc_forks_are_discovered_by_structure_and_deduplicated() {
    let base = fixture();
    for name in [
        "MultiMC",
        "PolyMC",
        "UltimMC",
        "FreesmLauncher",
        "UnknownPortable",
    ] {
        write(
            &base.join(name),
            "instances/Adventure/mmc-pack.json",
            json!({"components":[{"uid":"net.minecraft","version":"1.21.8"},{"uid":"net.fabricmc.fabric-loader","version":"0.17.2"}]}),
        );
        fs::create_dir_all(base.join(name).join("instances/Adventure/.minecraft/mods")).unwrap();
    }
    let found = discovery::scan_locations(
        &[base.join("MultiMC"), base.join("MultiMC/.")],
        std::slice::from_ref(&base),
    );
    assert_eq!(found.len(), 5);
    for source in found {
        let items = enumerate_instances(&source.kind, &source.root).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].minecraft_version, "1.21.8");
        assert_eq!(items[0].loader_version.as_deref(), Some("0.17.2"));
    }
}
#[test]
fn container_itself_and_single_version_folder_can_be_selected() {
    let base = fixture();
    let root = base.join("Mystery/instances/pack");
    write(
        &root,
        "instance.json",
        json!({"name":"X","runtime":{"minecraft":"1.21.1","neoForged":"21.1.248"}}),
    );
    let found = discovery::detect_source(root.parent().unwrap()).unwrap();
    assert_eq!(
        enumerate_instances(&found.kind, &found.root).unwrap().len(),
        1
    );
    let version = base.join("HMCL/.minecraft/versions/Test");
    write(
        &version,
        "Test.json",
        json!({"id":"Test","inheritsFrom":"1.20.1","mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher","libraries":[{"name":"net.minecraftforge:forge:1.20.1-47.4.0"}]}),
    );
    let found = discovery::detect_source(&version).unwrap();
    let items = enumerate_instances(&found.kind, &found.root).unwrap();
    assert_eq!(items[0].game_dir, version);
    assert_eq!(items[0].minecraft_version, "1.20.1");
}
#[test]
fn standard_profiles_import_shared_data_and_all_isolated_versions() {
    let root = fixture();
    write(
        &root,
        "launcher_profiles.json",
        json!({"profiles":{"a":{"name":"Shared","lastVersionId":"1.20.1"}}}),
    );
    write(
        &root,
        "versions/1.20.1/1.20.1.json",
        json!({"id":"1.20.1","mainClass":"net.minecraft.client.main.Main"}),
    );
    write(
        &root,
        "versions/Private/Private.json",
        json!({"id":"Private","inheritsFrom":"1.21.1","mainClass":"net.minecraft.client.main.Main"}),
    );
    fs::create_dir_all(root.join("versions/Private/mods")).unwrap();
    let items = enumerate_instances(&LauncherKind::Minecraft, &root).unwrap();
    assert_eq!(items.len(), 2);
    assert!(
        items
            .iter()
            .any(|i| i.name == "Shared" && i.game_dir == root)
    );
    assert!(
        items
            .iter()
            .any(|i| i.minecraft_version == "1.21.1" && i.game_dir.ends_with("Private"))
    );
}
#[test]
fn names_and_pack_versions_do_not_prove_minecraft_compatibility() {
    let root = fixture();
    fs::create_dir_all(root.join("FTBApp")).unwrap();
    assert!(discovery::detect_source(&root.join("FTBApp")).is_none());
    let d = adapters::identity(
        &json!({"name":"1.20.1","version":"1.21.1","game_configuration":{"version":"custom-patched"}}),
    );
    assert!(d.minecraft.is_none());
    assert_eq!(d.loader, LoaderKind::Unknown);
    let d = adapters::identity(
        &json!({"game_configuration":{"version":{"release":"1.21.1","modloaders":[{"type":"Forge","version":"1"},{"type":"Fabric","version":"2"}]}}}),
    );
    assert_eq!(d.loader, LoaderKind::Unknown);
}
#[test]
fn copy_import_excludes_runtime_and_accounts_but_keeps_disabled_mods_and_worlds() {
    let root = fixture();
    let source = root.join("source");
    write(
        &source,
        "instance.json",
        json!({"name":"Private","runtime":{"minecraft":"1.21.1","neoForged":"21.1.248"}}),
    );
    for name in [
        "mods/a.jar.disabled",
        "saves/World/level.dat",
        "config/settings.txt",
        "kubejs/main.js",
        "resourcepacks/pack.zip",
        "assets/huge",
        "libraries/huge",
        "runtime/java",
        "accounts.json",
        "auth.json",
        "launcher_accounts.json",
    ] {
        let path = source.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"fixture").unwrap();
    }
    let p = paths(&root.join("destination"));
    let item = enumerate_instances(&LauncherKind::Xmcl, &source)
        .unwrap()
        .remove(0);
    let imported = import_instance(&p, &item, ImportMode::Copy).unwrap();
    for name in [
        "mods/a.jar.disabled",
        "saves/World/level.dat",
        "config/settings.txt",
        "kubejs/main.js",
        "resourcepacks/pack.zip",
    ] {
        assert!(imported.game_dir.join(name).is_file(), "{name}");
        assert!(source.join(name).is_file());
    }
    for name in [
        "assets",
        "libraries",
        "runtime",
        "accounts.json",
        "auth.json",
        "launcher_accounts.json",
    ] {
        assert!(!imported.game_dir.join(name).exists(), "{name}");
        assert!(source.join(name).exists());
    }
    assert_eq!(imported.loader_version.as_deref(), Some("21.1.248"));
    assert_eq!(crate::core::config::load_instances(&p).unwrap().len(), 1);
}
#[test]
fn copying_into_source_is_rejected_before_any_destination_build_is_created() {
    let root = fixture();
    write(
        &root,
        "instance.json",
        json!({"name":"X","runtime":{"minecraft":"1.21.1"}}),
    );
    let item = enumerate_instances(&LauncherKind::Xmcl, &root)
        .unwrap()
        .remove(0);
    let p = paths(&root.join("nested"));
    assert!(import_instance(&p, &item, ImportMode::Copy).is_err());
    assert_eq!(fs::read_dir(p.instances).unwrap().count(), 0);
}
#[test]
fn oversized_manifest_is_rejected_without_loading_it() {
    let root = fixture();
    let path = root.join("instance.json");
    fs::File::create(&path)
        .unwrap()
        .set_len(17 * 1024 * 1024)
        .unwrap();
    assert!(super::parsers::read_json(&path).is_err());
    assert!(discovery::detect_source(&root).is_none());
}

#[cfg(windows)]
#[test]
fn failed_copy_removes_only_its_new_destination() {
    use std::os::windows::fs::OpenOptionsExt;
    let root = fixture();
    let source = root.join("source");
    write(
        &source,
        "instance.json",
        json!({"name":"Locked","runtime":{"minecraft":"1.21.1","fabricLoader":"0.16.10"}}),
    );
    fs::create_dir_all(source.join("config")).unwrap();
    let file = source.join("config/locked.txt");
    fs::write(&file, b"keep original").unwrap();
    let item = enumerate_instances(&LauncherKind::Xmcl, &source)
        .unwrap()
        .remove(0);
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&file)
        .unwrap();
    let p = paths(&root.join("destination"));
    assert!(import_instance(&p, &item, ImportMode::Copy).is_err());
    assert_eq!(fs::read_dir(&p.instances).unwrap().count(), 0);
    drop(lock);
    assert_eq!(fs::read(file).unwrap(), b"keep original");
}

#[test]
fn loader_prerelease_and_build_suffixes_survive_import() {
    use super::metadata::normalize_loader_version as normalize;
    assert_eq!(
        normalize(&LoaderKind::Fabric, "0.7.8+build.189", "1.15.2").as_deref(),
        Some("0.7.8+build.189")
    );
    assert_eq!(
        normalize(
            &LoaderKind::Fabric,
            "fabric-loader-0.17.0-beta.1-1.21.8",
            "1.21.8"
        )
        .as_deref(),
        Some("0.17.0-beta.1")
    );
    assert_eq!(
        normalize(&LoaderKind::NeoForge, "21.0.0-beta", "1.21").as_deref(),
        Some("21.0.0-beta")
    );
    assert!(normalize(&LoaderKind::Forge, "../../bad", "1.20.1").is_none());
    assert!(normalize(&LoaderKind::Fabric, "latest", "1.21.8").is_none());
}

#[test]
fn millida_profiles_take_priority_over_shared_cached_versions() {
    let root = fixture().join("net.millida.launcher/minecraft");
    write(
        &root,
        "profiles/Adventure/millida-settings.json",
        json!({"name":"Adventure","version":"1.21.1","loader":"neoforge","loaderVersion":"21.1.248"}),
    );
    write(
        &root,
        "versions/1.20.1/1.20.1.json",
        json!({"id":"1.20.1","mainClass":"net.minecraft.client.main.Main"}),
    );
    let found = discovery::detect_source(&root).unwrap();
    assert_eq!(found.kind, LauncherKind::Millida);
    let items = enumerate_instances(&found.kind, &root).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].minecraft_version, "1.21.1");
    assert_eq!(items[0].loader, LoaderKind::NeoForge);
    assert_eq!(items[0].loader_version.as_deref(), Some("21.1.248"));
    assert!(items[0].game_dir.ends_with("Adventure"));
}
