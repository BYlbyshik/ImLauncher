use super::models::LaunchSettings;

pub fn apply_preset(game: &mut LaunchSettings, preset: i32, physical_mb: u64) {
    let (heap, render, simulation, fps): (u64, u32, u32, u32) = match preset {
        1 => (3072, 8, 5, 60),
        2 => (4096, 12, 8, 120),
        3 => (6144, 20, 10, 144),
        _ => return,
    };
    game.max_memory_mb = heap.min((physical_mb / 2).max(1024)) as u32;
    game.min_memory_mb = game.min_memory_mb.clamp(512, game.max_memory_mb);
    game.graphics.render_distance = render;
    game.graphics.simulation_distance = simulation;
    game.graphics.max_fps = fps;
    game.graphics.fancy = preset != 1;
    game.graphics.entity_shadows = preset != 1;
    game.graphics.clouds = preset != 1;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::AppConfig;

    #[test]
    fn upgrading_preserves_custom_settings_until_a_preset_is_chosen() {
        let saved: AppConfig =
            serde_json::from_str(r#"{"game":{"max_memory_mb":7011,"graphics":{"max_fps":81}}}"#)
                .unwrap();
        assert!(!saved.setup_completed);
        assert_eq!(saved.language, "ru");
        let mut game = saved.game;
        let before = serde_json::to_value(&game).unwrap();
        apply_preset(&mut game, 0, 4096);
        assert_eq!(serde_json::to_value(game).unwrap(), before);
    }

    #[test]
    fn quality_preset_leaves_ram_for_the_system_and_preserves_java_selection() {
        let mut game = LaunchSettings {
            min_memory_mb: 6144,
            java_mode: "custom".into(),
            ..Default::default()
        };
        apply_preset(&mut game, 3, 4096);
        assert_eq!((game.min_memory_mb, game.max_memory_mb), (2048, 2048));
        assert_eq!(
            (
                game.graphics.render_distance,
                game.graphics.simulation_distance
            ),
            (20, 10)
        );
        assert_eq!(game.java_mode, "custom");
    }
}
