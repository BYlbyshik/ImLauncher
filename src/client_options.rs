//! Seed client options once without replacing player-owned settings.
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub fn seed(game_dir: &Path, fields: &[(&str, String)]) -> io::Result<()> {
    let path = game_dir.join("options.txt");
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "options.txt is a directory",
            ));
        }
        // Existing files, including imported settings and symlinks, belong to the player.
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir_all(game_dir)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".imlauncher-options-")
        .tempfile_in(game_dir)?;
    for (key, value) in fields {
        writeln!(temporary, "{key}:{value}")?;
    }
    temporary.as_file().sync_all()?;
    // Publish the complete file without clobbering one created concurrently.
    match temporary.persist_noclobber(&path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults(render: u32, simulation: u32) -> Vec<(&'static str, String)> {
        vec![
            ("renderDistance", render.to_string()),
            ("simulationDistance", simulation.to_string()),
            ("maxFps", "120".into()),
        ]
    }

    #[test]
    fn first_launch_seeds_complete_defaults() {
        let root = tempfile::tempdir().unwrap();
        let game = root.path().join("new-instance");
        seed(&game, &defaults(16, 8)).unwrap();
        assert_eq!(
            fs::read_to_string(game.join("options.txt")).unwrap(),
            "renderDistance:16\nsimulationDistance:8\nmaxFps:120\n"
        );
        assert_eq!(fs::read_dir(&game).unwrap().count(), 1);
    }

    #[test]
    fn subsequent_launch_keeps_player_changes_byte_for_byte() {
        let game = tempfile::tempdir().unwrap();
        seed(game.path(), &defaults(12, 8)).unwrap();
        let player = b"renderDistance:32\r\nsimulationDistance:6\r\nmaxFps:75\r\nkey_key.forward:key.keyboard.up\r\nresourcePacks:[\"vanilla\",\"file/custom.zip\"]\r\n";
        fs::write(game.path().join("options.txt"), player).unwrap();
        seed(game.path(), &defaults(8, 4)).unwrap();
        assert_eq!(fs::read(game.path().join("options.txt")).unwrap(), player);
    }

    #[test]
    fn imported_options_are_preserved_on_first_launcher_start() {
        let game = tempfile::tempdir().unwrap();
        let path = game.path().join("options.txt");
        let imported = b"renderDistance:28\nenableVsync:false\ncustomModOption:enabled\n";
        fs::write(&path, imported).unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        seed(game.path(), &defaults(12, 8)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), imported);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        assert!(!game.path().join("options.before-imlauncher.txt").exists());
    }

    #[test]
    fn launcher_preset_changes_do_not_reset_an_existing_instance() {
        let game = tempfile::tempdir().unwrap();
        seed(game.path(), &defaults(16, 8)).unwrap();
        let original = fs::read(game.path().join("options.txt")).unwrap();
        seed(game.path(), &defaults(32, 24)).unwrap();
        assert_eq!(fs::read(game.path().join("options.txt")).unwrap(), original);
    }

    #[test]
    fn concurrent_initialization_publishes_one_complete_preset() {
        let game = tempfile::tempdir().unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let workers = [(8, 4), (32, 16)].map(|(render, simulation)| {
            let game = game.path().to_path_buf();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                seed(&game, &defaults(render, simulation)).unwrap();
            })
        });
        barrier.wait();
        for worker in workers {
            worker.join().unwrap();
        }
        let text = fs::read_to_string(game.path().join("options.txt")).unwrap();
        assert!(
            text == "renderDistance:8\nsimulationDistance:4\nmaxFps:120\n"
                || text == "renderDistance:32\nsimulationDistance:16\nmaxFps:120\n"
        );
        assert_eq!(fs::read_dir(game.path()).unwrap().count(), 1);
    }

    #[test]
    fn shader_and_mod_specific_options_are_not_modified() {
        let game = tempfile::tempdir().unwrap();
        for name in ["optionsshaders.txt", "optionsof.txt", "iris.properties"] {
            fs::write(game.path().join(name), b"custom-settings\r\n").unwrap();
        }
        seed(game.path(), &defaults(12, 8)).unwrap();
        for name in ["optionsshaders.txt", "optionsof.txt", "iris.properties"] {
            assert_eq!(
                fs::read(game.path().join(name)).unwrap(),
                b"custom-settings\r\n"
            );
        }
    }

    #[test]
    fn existing_empty_file_is_not_treated_as_permission_to_reset() {
        let game = tempfile::tempdir().unwrap();
        fs::write(game.path().join("options.txt"), b"").unwrap();
        seed(game.path(), &defaults(12, 8)).unwrap();
        assert!(
            fs::read(game.path().join("options.txt"))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn invalid_options_directory_is_reported_without_replacing_it() {
        let game = tempfile::tempdir().unwrap();
        fs::create_dir(game.path().join("options.txt")).unwrap();
        assert!(seed(game.path(), &defaults(12, 8)).is_err());
        assert!(game.path().join("options.txt").is_dir());
    }
}
