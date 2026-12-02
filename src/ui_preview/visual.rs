use super::*;
use crate::{Studio,VisualFX,InstanceCard,core::{models::{Instance,InstanceSource,LaunchSettings,LoaderKind},config::save_instance}};

fn draw(window:&Rc<MinimalSoftwareWindow>,out:&Path,name:&str,w:u32,h:u32)->Result<(),Box<dyn std::error::Error>>{
    window.set_size(slint::PhysicalSize::new(w,h));slint::platform::update_timers_and_animations();
    let mut buffer=SharedPixelBuffer::<Rgb8Pixel>::new(w,h);window.request_redraw();window.draw_if_needed(|r|{r.render(buffer.make_mut_slice(),w as usize);});
    image::save_buffer(out.join(format!("{name}.png")),buffer.as_bytes(),w,h,image::ColorType::Rgb8)?;Ok(())
}

pub fn render(output:&Path)->Result<(),Box<dyn std::error::Error>>{
    use std::{fs,sync::{Arc,Mutex},thread,time::Duration};
    fs::create_dir_all(output)?;let window=MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(PreviewPlatform{window:window.clone()}))?;
    let ui=MainWindow::new()?;let root=output.join("fixture-data");
    let paths=AppPaths{root:root.clone(),instances:root.join("instances"),cache:root.join("cache"),objects:root.join("objects"),logs:root.join("logs"),servers:root.join("servers"),runtime:root.join("runtime"),cosmetics:root.join("cosmetics")};paths.ensure()?;
    let mut st=crate::studio::Store::load(root.join("studio.json"))?;st.change(|s|{*s=crate::studio::State::default();s.all_open=true;Ok(())})?;
    let config=AppConfig::default();crate::apply_config_to_ui(&ui,&config);
    crate::studio::bridge::register(&ui,paths.clone(),Arc::new(Mutex::new(config)));
    let scenes=["astral-v1.png","workshop-v1.png","atlas-v1.png"];let mut cards=vec![];
    for (n,(title,version,loader))in[("Острова за горизонтом","1.21.8",LoaderKind::Fabric),("Механическая экспедиция","1.20.1",LoaderKind::Forge),("Новые измерения","1.21.1",LoaderKind::NeoForge)].into_iter().enumerate(){
        let id=uuid::Uuid::from_u128(1100+n as u128);let dir=paths.instances.join(id.to_string()).join("game");fs::create_dir_all(dir.join("mods"))?;
        let inst=Instance{id,name:title.into(),minecraft_version:version.into(),loader:loader.clone(),loader_version:None,game_dir:dir,icon_path:None,java_path:None,memory_mb:4096,launch:LaunchSettings::default(),source:InstanceSource::Native,mods:vec![]};save_instance(&paths,&inst)?;
        let cover=crate::load_image_or_default(Some(&Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/scenes").join(scenes[n])));
        cards.push(InstanceCard{id:id.to_string().into(),title:title.into(),meta:format!("Minecraft {version} · {}",loader.label()).into(),detail:"Демонстрационная сборка".into(),accent:loader.label().into(),cover,icon:Default::default()});
    }
    ui.set_library_all_items(ModelRc::new(VecModel::from(cards.clone())));ui.set_instances(ModelRc::new(VecModel::from(cards.clone())));ui.set_active_instance_id(cards[0].id.clone());ui.set_active_instance_name(cards[0].title.clone());ui.set_active_instance_meta(cards[0].meta.clone());ui.set_active_instance_cover(cards[0].cover.clone());ui.set_launch_profile_name("Traveller".into());ui.set_status_text("Демонстрация оформления · изолированная библиотека".into());ui.show()?;
    let g=ui.global::<Studio>();ui.set_profile_model_preview(ui.global::<crate::SkinStudio>().get_preview());
    for (id,label,layout,card)in[("palette-aurora","astral",1,3),("palette-redstone","workshop",2,1),("palette-atlas","atlas",3,2),("palette-ender","ender",2,3),("palette-station","station",3,0)]{
        let _=(layout,card);g.invoke_command("equip".into(),id.into());ui.set_page(0);
        snapshot(&ui,&window,output,&format!("theme-{label}"),1440,860)?;snapshot(&ui,&window,output,&format!("theme-{label}-small"),1100,680)?;ui.set_page(10);snapshot(&ui,&window,output,&format!("profile-{label}"),1440,860)?;snapshot(&ui,&window,output,&format!("profile-{label}-small"),1100,680)?;
    }
    g.invoke_command("equip".into(),"palette-obsidian".into());g.set_library(0);g.set_cards(0);ui.set_page(14);g.set_tab(1);
    for game in 0..5{
        g.invoke_command("select-game".into(),game.to_string().into());
        if game==3{g.invoke_command("play".into(),"".into());let target=g.get_reaction_cell();g.invoke_command("hit".into(),target.to_string().into());}
        if game==4{g.invoke_command("play".into(),"".into());let model=g.get_memory();let first=model.row_data(0).unwrap();if let Some(other)=(1..12).find(|i|model.row_data(*i).unwrap().symbol==first.symbol){g.invoke_command("memory".into(),"0".into());g.invoke_command("memory".into(),other.to_string().into());}}
        snapshot(&ui,&window,output,&format!("game-{game}"),1440,860)?;snapshot(&ui,&window,output,&format!("game-{game}-small"),1100,680)?;
        if game==3{g.invoke_command("finish-reaction".into(),"".into());}
    }
    g.set_tab(0);g.set_category("Темы".into());g.invoke_command("filter".into(),"".into());snapshot(&ui,&window,output,"atelier-scenes",1440,860)?;
    g.set_tab(1);g.invoke_command("select-game".into(),"0".into());snapshot(&ui,&window,output,"wheel-ready",1100,680)?;
    let frames=output.join("wheel-motion");fs::create_dir_all(&frames)?;g.invoke_command("play".into(),"".into());
    for i in 0..32{thread::sleep(Duration::from_millis(70));draw(&window,&frames,&format!("{i:03}"),1100,680)?;}
    let frames=output.join("ore-motion");fs::create_dir_all(&frames)?;g.set_spin(0);g.invoke_command("select-game".into(),"2".into());snapshot(&ui,&window,output,"ore-ready",1100,680)?;g.invoke_command("mine".into(),"".into());
    for i in 0..12{thread::sleep(Duration::from_millis(35));draw(&window,&frames,&format!("{i:03}"),1100,680)?;}
    let frames=output.join("reward-motion");fs::create_dir_all(&frames)?;let fx=ui.global::<VisualFX>();fx.set_kind(2);fx.set_value("+125 ◆".into());fx.set_event(fx.get_event()+1);
    for i in 0..16{thread::sleep(Duration::from_millis(75));draw(&window,&frames,&format!("{i:03}"),1100,680)?;}
    g.invoke_command("select-game".into(),"1".into());snapshot(&ui,&window,output,"reels-ready",1100,680)?;
    let frames=output.join("reels-motion");fs::create_dir_all(&frames)?;g.invoke_command("play".into(),"".into());
    for i in 0..36{thread::sleep(Duration::from_millis(80));draw(&window,&frames,&format!("{i:03}"),1100,680)?;}
    g.invoke_command("select-game".into(),"0".into());snapshot(&ui,&window,output,"wheel-after-reels",1100,680)?;
    g.set_tab(2);snapshot(&ui,&window,output,"world-draw-ready",1100,680)?;let frames=output.join("world-motion");fs::create_dir_all(&frames)?;g.invoke_command("pick-build".into(),"".into());
    for i in 0..45{thread::sleep(Duration::from_millis(80));draw(&window,&frames,&format!("{i:03}"),1100,680)?;}
    if g.get_roulette_id().is_empty(){return Err("The animated build draw did not finish".into())}
    snapshot(&ui,&window,output,"world-draw",1440,860)?;snapshot(&ui,&window,output,"world-draw-small",1100,680)?;
    ui.set_page(0);snapshot(&ui,&window,output,"world-draw-away",1100,680)?;ui.set_page(14);g.set_tab(2);snapshot(&ui,&window,output,"world-draw-reopened",1100,680)?;
    ui.set_page(15);let skin=ui.global::<crate::SkinStudio>();skin.set_yaw(-18);skin.set_pitch(7);skin.set_zoom(105);skin.invoke_command("show-all".into());skin.invoke_command("view".into());
    snapshot(&ui,&window,output,"skin-3d",1440,860)?;snapshot(&ui,&window,output,"skin-3d-small",1100,680)?;
    skin.set_layer(2);skin.set_yaw(0);skin.set_pitch(0);skin.set_zoom(100);skin.set_color("#77D9C2".into());for x in [0.46,0.49,0.52,0.55]{skin.invoke_surface(x,0.18,0);}skin.invoke_surface(0.,0.,2);skin.invoke_command("solo-0".into());
    snapshot(&ui,&window,output,"skin-head",1440,860)?;snapshot(&ui,&window,output,"skin-head-small",1100,680)?;
    skin.set_base_visible(false);skin.invoke_command("view".into());snapshot(&ui,&window,output,"skin-layer-only",1100,680)?;skin.set_base_visible(true);skin.set_editor_3d(false);snapshot(&ui,&window,output,"skin-uv",1440,860)?;skin.set_editor_3d(true);skin.invoke_command("show-all".into());skin.set_layer(1);skin.set_interacting(true);
    let frames=output.join("skin-motion");fs::create_dir_all(&frames)?;for i in 0..16{skin.set_yaw(i*12-18);skin.invoke_command("view".into());thread::sleep(Duration::from_millis(60));draw(&window,&frames,&format!("{i:03}"),1100,680)?;}skin.set_interacting(false);
    let doc=crate::skin_editor::Document::default();let started=std::time::Instant::now();for i in 0..8{let _=crate::cosmetics::render3d::editor::render(&doc.pixels,false,crate::cosmetics::render3d::editor::View{yaw:i*30,..Default::default()},true,None);}let render_ms=started.elapsed().as_secs_f64()*1000./8.;
    let frames=output.join("click-motion");fs::create_dir_all(&frames)?;ui.set_page(0);settle_menus(&ui);
    window.dispatch_event(slint::platform::WindowEvent::PointerPressed{position:slint::LogicalPosition::new(95.0,418.0),button:slint::platform::PointerEventButton::Left});draw(&window,&frames,"000",1100,680)?;
    window.dispatch_event(slint::platform::WindowEvent::PointerReleased{position:slint::LogicalPosition::new(95.0,418.0),button:slint::platform::PointerEventButton::Left});
    for i in 1..12{thread::sleep(Duration::from_millis(45));draw(&window,&frames,&format!("{i:03}"),1100,680)?;}
    fs::write(output.join("result.json"),serde_json::to_vec_pretty(&serde_json::json!({"ok":true,"data_isolated":true,"click_effect_count":fx.get_pulse_count(),"theme_scenes":5,"games":5,"motion_frames":169,"skin_interactive_render_ms":render_ms,"world_draw_finished":true,"demo_reward_overlay":true}))?)?;Ok(())
}
