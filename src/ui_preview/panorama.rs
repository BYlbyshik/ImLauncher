//! Offscreen smoke test for the actual cover loader and library controls.
//! Run with: imlauncher --render-preview <output> --panorama
use super::{drain_preview, setup::click, snapshot};
use crate::{
    InstanceCard, MainWindow, Studio,
    core::{config::AppConfig, paths::AppPaths},
};
use slint::{
    ComponentHandle, ModelRc, VecModel, platform::software_renderer::MinimalSoftwareWindow,
};
use std::{
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn wait_for_cover(ui: &MainWindow, card: &InstanceCard) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        drain_preview();
        slint::platform::update_timers_and_animations();
        if ui.get_panorama_id() == card.id
            && ui.get_panorama_image_id() == card.id
            && ui.get_panorama_image().size().width > 0
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    Err(format!(
        "Missing panorama for {} (selection {}, displayed {})",
        card.title,
        ui.get_panorama_id(),
        ui.get_panorama_image_id()
    )
    .into())
}

pub(super) fn render(
    ui: &MainWindow,
    window: &Rc<MinimalSoftwareWindow>,
    output: &Path,
) -> Result<()> {
    // No application data, network services or game-launch callbacks in this preview.
    let data = tempfile::tempdir()?;
    let paths = AppPaths::at(data.path().into());
    paths.ensure()?;
    slint::select_bundled_translation("ru")?;
    crate::locale::set_language("ru");
    crate::apply_config_to_ui(ui, &AppConfig::default());
    crate::gallery::register(ui, paths.clone());
    ui.global::<Studio>().set_library(0);
    ui.set_launch_profile_name("PlayerOne".into());
    ui.set_page(0);
    ui.show()?;

    // Each pair ends at the wide size so the clicks below use a fixed viewport.
    let capture = |name: &str| -> Result<()> {
        snapshot(ui, window, output, &format!("{name}-small"), 1100, 680)?;
        snapshot(ui, window, output, name, 1600, 900)
    };
    capture("panorama-empty")?;
    let mut cards = [
        ("ImCraft", "1.21.8", "Fabric", "0.21.1"),
        ("PerfectWorld", "1.21.1", "NeoForge", "21.1.248"),
        ("ImFront2", "1.21.1", "NeoForge", "21.1.268"),
        ("Axiom World", "1.20.1", "Fabric", "0.17.3"),
        ("WarFrog", "1.20.1", "Forge", "47.4.0"),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, (name, mc, loader, version))| InstanceCard {
        id: uuid::Uuid::from_u128(3000 + index as u128)
            .to_string()
            .into(),
        title: name.into(),
        meta: format!("Minecraft {mc} · {loader} {version}").into(),
        accent: loader.into(),
        ..Default::default()
    })
    .collect::<Vec<_>>();
    crate::gallery::prepare_covers(&paths, &mut cards);
    ui.set_library_all_items(ModelRc::new(VecModel::from(cards.clone())));
    ui.set_instances(ui.get_library_all_items());
    ui.set_active_instance_id(cards[0].id.clone());
    ui.set_active_instance_name(cards[0].title.clone());
    ui.set_active_instance_meta(cards[0].meta.clone());
    ui.set_active_instance_cover(cards[0].cover.clone());
    ui.set_panorama_index(0);
    wait_for_cover(ui, &cards[0])?;
    capture("panorama")?;

    click(window, 560.0, 790.0);
    wait_for_cover(ui, &cards[1])?;
    capture("panorama-second")?;
    click(window, 1460.0, 680.0);
    if !ui.get_panorama_all() {
        return Err("The All instances control did not open the library".into());
    }
    capture("panorama-all")?;
    // Return to the immersive home. Never wire a real game launch in this harness.
    click(window, 638.0, 30.0);
    if ui.get_panorama_all() {
        return Err("Library did not restore Panorama".into());
    }
    super::settle_menus(ui);
    let played = Rc::new(std::cell::RefCell::new(String::new()));
    let record = played.clone();
    ui.on_launch_instance(move |id| {
        *record.borrow_mut() = id.to_string();
    });
    click(window, 230.0, 494.0);
    if *played.borrow() != cards[1].id.as_str() {
        return Err("Play did not launch the selected card".into());
    }
    click(window, 420.0, 494.0);
    if !ui.get_instance_more_open() || ui.get_instance_more_id() != cards[1].id {
        return Err("Wrong instance actions".into());
    }
    capture("panorama-actions")?;
    ui.set_instance_more_open(false);
    click(window, 990.0, 28.0);
    snapshot(ui, window, output, "panorama-menu", 1600, 900)?;
    click(window, 90.0, 160.0);
    click(window, 560.0, 790.0);
    if ui.get_page() != 1 || ui.get_active_instance_id() != cards[1].id {
        return Err("Clicking the selected card did not open its editor".into());
    }
    ui.set_instance_loading(false);
    capture("panorama-editor")?;
    ui.set_page(6);
    capture("panorama-settings")?;
    ui.set_page(10);
    capture("panorama-profile")?;
    // Test both first-run and populated workspace layouts without touching the network.
    ui.set_page(12);
    super::settle_menus(ui);
    capture("panorama-servers-empty")?;
    ui.set_normal_servers(ModelRc::new(VecModel::from(vec![
        crate::NormalServerCard {
            id: "local".into(),
            name: "Наш мир".into(),
            meta: "Minecraft 1.21.1 · NeoForge · 127.0.0.1:25565".into(),
            external: false,
            instance_name: cards[1].title.clone(),
        },
        crate::NormalServerCard {
            id: "remote".into(),
            name: "Город в горах".into(),
            meta: "Minecraft 1.21.8 · Fabric · play.example.org".into(),
            external: true,
            instance_name: cards[0].title.clone(),
        },
    ])));
    ui.set_normal_selected_name("Наш мир".into());
    ui.set_normal_selected_meta("Minecraft 1.21.1 · NeoForge · 127.0.0.1:25565".into());
    ui.set_normal_instance_choices(ModelRc::new(VecModel::from(vec![cards[1].title.clone()])));
    ui.set_normal_selected_instance_name(cards[1].title.clone());
    ui.set_normal_stage("Сервер остановлен. Готов к запуску.".into());
    ui.set_imlink_enabled(true);
    ui.set_instance_selector_items(ModelRc::new(VecModel::from(
        cards.iter().map(|card| card.title.clone()).collect::<Vec<_>>(),
    )));
    ui.set_friends(ModelRc::new(VecModel::from(vec![
        crate::FriendCard {
            address: "192.0.2.1".into(),
            nickname: "Alex".into(),
            status: "В сети".into(),
            online: true,
            is_friend: true,
            ..Default::default()
        },
    ])));
    ui.set_friend_selected_name("Alex".into());
    ui.set_friend_selected_address("192.0.2.1".into());
    ui.set_friend_selected_status("В сети".into());
    ui.set_friend_selected_is_friend(true);
    ui.set_chat_lines(ModelRc::new(VecModel::from(vec![
        crate::ChatLine { author: "Alex".into(), text: "Нашёл место для базы у озера. Зайдёшь?".into(), outgoing: false },
        crate::ChatLine { author: "PlayerOne".into(), text: "Да, уже запускаю сборку!".into(), outgoing: true },
    ])));
    for (name, page) in [
        ("catalog", 2), ("create", 7), ("instance-server", 4), ("friends", 5), ("servers", 12),
        ("server", 13), ("gallery", 11), ("import", 3), ("imcraft", 16),
    ] {
        ui.set_page(page);
        super::settle_menus(ui);
        capture(&format!("panorama-{name}"))?;
    }
    Ok(())
}
