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

fn click(window: &MinimalSoftwareWindow, x: f32, y: f32) {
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
    click(&window, 545.0, 357.0);
    checked(ui.get_setup_english(), "English language choice failed")?;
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
    click(&window, 500.0, 348.0);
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

    let reopened = open(&paths)?;
    checked(
        !reopened.get_setup_open() && reopened.get_setup_english(),
        "Completed setup opened again or lost the language",
    )?;
    reopened.invoke_open_setup();
    checked(
        reopened.get_setup_open()
            && reopened.get_setup_step() == 0
            && reopened.get_setup_preset() == 0
            && reopened.get_setup_name() == "Setup_Player",
        "Reopened wizard lost the saved account or selected a reset",
    )?;
    capture(&reopened, "05-language-en")?;
    click(&window, 545.0, 297.0);
    click(&window, 765.0, 566.0);
    capture(&reopened, "06-account-ru")?;
    click(&window, 765.0, 566.0);
    capture(&reopened, "07-performance-ru")?;
    click(&window, 765.0, 566.0);
    let updated = AppConfig::load_or_create(&paths)?;
    checked(
        !reopened.get_setup_open()
            && updated.language == "ru"
            && serde_json::to_value(updated.game)? == serde_json::to_value(saved.game)?,
        "Changing language altered the saved performance settings",
    )?;
    capture(&reopened, "08-library-ru")?;
    fs::write(
        output.join("verified.txt"),
        "First run, both languages, nickname validation, back, performance, persistence and reopen passed.\n",
    )?;
    Ok(())
}
