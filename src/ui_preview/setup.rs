use super::{PreviewPlatform, snapshot};
use crate::{
    MainWindow,
    core::{config::AppConfig, paths::AppPaths},
    imlink::Presence,
};
use slint::{
    ComponentHandle, LogicalPosition,
    platform::{
        PointerEventButton, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};
use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn checked(condition: bool, message: &'static str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

fn open(paths: &AppPaths) -> Result<MainWindow> {
    let saved = AppConfig::load_or_create(paths)?;
    let profile = crate::cosmetics::ensure_primary_profile(paths, &saved.imlink.network_name)?;
    let ui = MainWindow::new()?;
    crate::apply_config_to_ui(&ui, &saved);
    crate::onboarding::register(
        &ui,
        &profile,
        paths,
        &Arc::new(Mutex::new(saved)),
        &Arc::new(Mutex::new(Presence::default())),
    )?;
    ui.show()?;
    Ok(ui)
}

pub(super) fn click(window: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    window.dispatch_event(WindowEvent::PointerReleased { position, button });
    slint::platform::update_timers_and_animations();
}

/// Render the real screens and exercise the real finish/reopen callbacks on disposable data.
pub fn run(output: &Path) -> Result<()> {
    fs::create_dir_all(output)?;
    let data = tempfile::tempdir()?;
    let paths = AppPaths::at(data.path().into());
    paths.ensure()?;
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(PreviewPlatform {
        window: window.clone(),
    }))?;
    let ui = open(&paths)?;
    let capture = |ui: &MainWindow, name: &str| snapshot(ui, &window, output, name, 1100, 680);

    checked(
        ui.get_setup_open() && ui.get_setup_step() == 0,
        "Fresh installation missed language selection",
    )?;
    capture(&ui, "01-language-ru")?;
    click(&window, 700.0, 290.0);
    checked(
        ui.get_setup_language() == "en",
        "English language choice failed",
    )?;
    click(&window, 765.0, 566.0);
    checked(
        ui.get_setup_step() == 1,
        "Continue did not open account setup",
    )?;
    ui.set_setup_name("!".into());
    click(&window, 765.0, 566.0);
    checked(
        ui.get_setup_step() == 1,
        "Invalid nickname advanced to performance",
    )?;
    ui.invoke_finish_setup();
    checked(
        ui.get_setup_open() && !ui.get_setup_error().is_empty(),
        "Invalid nickname was saved",
    )?;
    checked(
        !AppConfig::load_or_create(&paths)?.setup_completed,
        "Invalid submission marked setup complete",
    )?;
    ui.set_setup_name("Setup_Player".into());
    ui.set_setup_error("".into());
    capture(&ui, "02-account-en")?;
    click(&window, 765.0, 566.0);
    click(&window, 278.0, 565.0);
    checked(
        ui.get_setup_step() == 1 && ui.get_setup_name() == "Setup_Player",
        "Back discarded the account draft",
    )?;
    click(&window, 765.0, 566.0);
    click(&window, 420.0, 283.0);
    checked(
        ui.get_setup_step() == 2 && ui.get_setup_preset() == 1,
        "Light preset choice failed",
    )?;
    capture(&ui, "03-performance-en")?;
    click(&window, 765.0, 566.0);
    checked(!ui.get_setup_open(), "Wizard did not close after saving")?;
    let saved = AppConfig::load_or_create(&paths)?;
    checked(
        saved.setup_completed && saved.language == "en" && saved.game.graphics.max_fps == 60,
        "English and performance choices did not reach settings.json",
    )?;
    checked(
        crate::cosmetics::ensure_primary_profile(&paths, "Player")?.name == "Setup_Player",
        "Nickname did not reach profiles.json",
    )?;
    capture(&ui, "04-library-en")?;
    let effects = ui.global::<crate::VisualFX>();
    let original_theme = effects.get_theme();
    for (theme, name) in [(1, "pill"), (2, "cut"), (8, "square")] {
        effects.set_theme(theme);
        capture(&ui, &format!("library-{name}"))?;
    }
    effects.set_theme(original_theme);

    ui.hide()?;
    drop(ui);

    let mut previous_language = "en";
    let expected_game = serde_json::to_value(saved.game)?;
    for (index, ((code, _), ready)) in crate::onboarding::LANGUAGES
        .iter()
        .zip([
            "Готов к игре.",
            "Ready to play.",
            "Можна пачынаць гульню.",
            "Можна починати гру.",
            "Bereit zum Spielen.",
            "Prêt à jouer.",
            "Pronto per giocare.",
        ])
        .enumerate()
    {
        let reopened = open(&paths)?;
        checked(
            !reopened.get_setup_open()
                && reopened.get_setup_language().as_str() == previous_language,
            "Completed setup opened again or lost the saved language",
        )?;
        reopened.invoke_open_setup();
        checked(
            reopened.get_setup_open()
                && reopened.get_setup_step() == 0
                && reopened.get_setup_preset() == 0
                && reopened.get_setup_name() == "Setup_Player",
            "Reopened wizard lost the saved account or selected a reset",
        )?;
        // Lay out the new window before delivering native pointer events.
        capture(
            &reopened,
            &format!("language-from-{previous_language}-to-{code}"),
        )?;
        let x = if index % 2 == 0 { 395.0 } else { 700.0 };
        let y = 289.0 + (index / 2) as f32 * 55.0;
        click(&window, x, y);
        checked(
            reopened.get_setup_language().as_str() == *code
                && reopened.get_setup_ready_message().as_str() == ready,
            "Language choice did not activate its bundled translations",
        )?;
        click(&window, 765.0, 566.0);
        capture(&reopened, &format!("account-{code}"))?;
        click(&window, 765.0, 566.0);
        capture(&reopened, &format!("performance-{code}"))?;
        click(&window, 765.0, 566.0);
        let updated = AppConfig::load_or_create(&paths)?;
        checked(
            !reopened.get_setup_open()
                && updated.language == *code
                && serde_json::to_value(updated.game)? == expected_game,
            "Changing language did not persist or altered other settings",
        )?;
        checked(
            reopened.get_status_text().as_str() == ready,
            "Completion message used the wrong language",
        )?;
        capture(&reopened, &format!("library-{code}"))?;
        reopened.set_page(6);
        capture(&reopened, &format!("settings-{code}"))?;
        reopened.set_page(10);
        capture(&reopened, &format!("profile-{code}"))?;
        reopened.set_page(0);

        reopened.hide()?;
        previous_language = code;
    }
    let final_launch = open(&paths)?;
    checked(
        !final_launch.get_setup_open()
            && final_launch.get_setup_language().as_str() == previous_language,
        "Last language selection did not survive restart",
    )?;
    final_launch.invoke_open_setup();final_launch.set_setup_step(2);final_launch.set_setup_preset(4);
    final_launch.set_setup_memory(5632);final_launch.set_setup_render(17);final_launch.set_setup_simulation(7);final_launch.set_setup_fps(130);
    capture(&final_launch,"custom-performance")?;
    final_launch.invoke_finish_setup();
    let custom=AppConfig::load_or_create(&paths)?;
    checked(custom.game.max_memory_mb==5632u32.min(final_launch.get_setup_max_memory()as u32) &&
        custom.game.graphics.render_distance==17 && custom.game.graphics.simulation_distance==7 &&
        custom.game.graphics.max_fps==130,"Custom sliders did not reach persisted settings")?;
    fs::write(
        output.join("verified.txt"),
        "Seven languages, first run, nickname validation, back, presets, persistence and reopen passed.\n",
    )?;
    Ok(())
}
