use crate::core::{
    config::AppConfig,
    models::{Instance, LaunchSettings},
    paths::AppPaths,
};
use std::path::Path;
#[cfg(test)]
use std::fs;

pub fn effective(paths: &AppPaths, instance: &Instance) -> LaunchSettings {
    let defaults=AppConfig::load_or_create(paths).map(|c|c.game).unwrap_or_default();
    effective_with_defaults(instance,&defaults,crate::system_memory_mb())
}
pub fn effective_with_defaults(instance:&Instance,defaults:&LaunchSettings,physical:u64)->LaunchSettings {
    let mut value = if instance.launch.use_launcher_settings {
        defaults.clone()
    } else {
        instance.effective_launch_settings()
    };
    value.profile_name = instance.launch.profile_name.clone();
    let physical = physical.max(2048).min(u32::MAX as u64) as u32;
    let ceiling = if value.allow_unsafe_memory {
        physical
    } else {
        physical.saturating_mul(80) / 100
    };
    value.max_memory_mb = value.max_memory_mb.max(1024).min(ceiling.max(1024));
    value.min_memory_mb = value.min_memory_mb.clamp(512, value.max_memory_mb);
    value.resolution_width = value.resolution_width.clamp(640, 7680);
    value.resolution_height = value.resolution_height.clamp(360, 4320);
    value
}

/// Parses JVM arguments directly for Command::args; no shell interpolation.
/// Backslashes are literal, including Windows paths inside quoted arguments.
pub fn parse_jvm_args(text: &str) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    for ch in text.chars() {
        if ch == '\0' || ch == '\n' || ch == '\r' {
            return Err(crate::locale::tr("Параметры JVM должны быть одной строкой").into());
        }
        if ch == '"' || ch == '\'' {
            if quote == Some(ch) {
                quote = None;
            } else if quote.is_none() {
                quote = Some(ch);
            } else {
                token.push(ch);
            }
        } else if ch.is_whitespace() && quote.is_none() {
            if !token.is_empty() {
                result.push(std::mem::take(&mut token));
            }
        } else {
            token.push(ch);
        }
    }
    if quote.is_some() {
        return Err(crate::locale::tr("Закрой кавычки в параметрах JVM").into());
    }
    if !token.is_empty() {
        result.push(token);
    }
    for arg in &result {
        if !arg.starts_with('-')
            || [
                "-cp",
                "-classpath",
                "--class-path",
                "-p",
                "--module-path",
                "-jar",
                "-m",
                "--module",
            ]
            .contains(&arg.as_str())
            || arg.starts_with("--class-path=")
            || arg.starts_with("--module-path=")
        {
            return Err(crate::locale::tr("В этой строке указываются только параметры JVM (-X, -XX, -D). Classpath и запуск Minecraft формирует лаунчер.").into());
        }
    }
    Ok(result)
}

pub fn merge_jvm_args(jvm: &mut Vec<String>, settings: &LaunchSettings) -> Result<(), String> {
    if !settings.advanced {
        return Ok(());
    }
    let extra = parse_jvm_args(&settings.extra_jvm_args)?;
    for arg in &extra {
        if arg.starts_with("-Xmx") {
            jvm.retain(|a| !a.starts_with("-Xmx"));
        }
        if arg.starts_with("-Xms") {
            jvm.retain(|a| !a.starts_with("-Xms"));
        }
        if arg.starts_with("-XX:+Use") && arg.ends_with("GC") {
            jvm.retain(|a| !(a.starts_with("-XX:+Use") && a.ends_with("GC")));
        }
    }
    for arg in extra { if arg.starts_with("-XX:"){crate::gc::merge(jvm,arg);}else{jvm.push(arg);} }
    Ok(())
}

pub fn apply_options(game_dir: &Path, settings: &LaunchSettings) -> Result<(), String> {
    let g = &settings.graphics;
    let fields = [
        ("renderDistance", g.render_distance.clamp(2, 32).to_string()),
        (
            "simulationDistance",
            g.simulation_distance.clamp(2, 32).to_string(),
        ),
        ("maxFps", g.max_fps.clamp(10, 260).to_string()),
        ("enableVsync", g.vsync.to_string()),
        ("graphicsMode", if g.fancy { "1" } else { "0" }.into()),
        ("fancyGraphics", g.fancy.to_string()),
        (
            "renderClouds",
            if g.clouds { "true" } else { "false" }.into(),
        ),
        ("entityShadows", g.entity_shadows.to_string()),
        ("particles", g.particles.min(2).to_string()),
        ("mipmapLevels", g.mipmap_levels.min(4).to_string()),
        (
            "entityDistanceScaling",
            format!(
                "{:.2}",
                g.entity_distance_percent.clamp(50, 500) as f64 / 100.0
            ),
        ),
    ];
    crate::client_options::seed(game_dir, &fields).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_quoted_windows_parameters_without_shell() {
        assert_eq!(
            parse_jvm_args(r#"-Dpath="C:\Games\My Pack" -XX:+UseG1GC -Dliteral=$(whoami)"#)
                .unwrap(),
            vec![
                r"-Dpath=C:\Games\My Pack",
                "-XX:+UseG1GC",
                "-Dliteral=$(whoami)"
            ]
        );
        assert!(parse_jvm_args("-Dname=\"bad").is_err());
        assert!(parse_jvm_args("-jar other.jar").is_err());
    }
    #[test]
    fn manual_heap_and_gc_replace_generated_options() {
        let mut args = vec!["-Xmx4096M".into(), "-XX:+UseG1GC".into()];
        let mut s = LaunchSettings::default();
        s.advanced = true;
        s.extra_jvm_args = "-Xmx6G -XX:+UseZGC".into();
        merge_jvm_args(&mut args, &s).unwrap();
        assert_eq!(args, vec!["-Xmx6G", "-XX:+UseZGC"]);
    }
    #[test]
    fn graphics_preserve_controls_and_resource_packs() {
        let dir = std::env::temp_dir().join(format!("imlauncher-options-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("options.txt"),
            "key_key.forward:key.keyboard.w\nresourcePacks:[\"vanilla\"]\nrenderDistance:32\n",
        )
        .unwrap();
        apply_options(&dir, &LaunchSettings::default()).unwrap();
        let text = fs::read_to_string(dir.join("options.txt")).unwrap();
        assert!(text.contains("key_key.forward:key.keyboard.w"));
        assert!(text.contains("resourcePacks:[\"vanilla\"]"));
        assert_eq!(text, "key_key.forward:key.keyboard.w\nresourcePacks:[\"vanilla\"]\nrenderDistance:32\n");
        assert!(!dir.join("options.before-imlauncher.txt").exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
