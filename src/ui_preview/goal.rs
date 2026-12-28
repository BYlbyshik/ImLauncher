use std::{fs,path::Path,sync::{Arc,Mutex},thread,time::{Duration,Instant}};
use slint::{ComponentHandle,Model};
use slint::platform::{Platform,PlatformError,WindowAdapter,software_renderer::{MinimalSoftwareWindow,RepaintBufferType}};
type Events=Arc<Mutex<Vec<Box<dyn FnOnce()+Send>>>>;
#[derive(Clone)]struct Proxy(Events);
impl slint::platform::EventLoopProxy for Proxy {
    fn quit_event_loop(&self)->Result<(),slint::EventLoopError>{Ok(())}
    fn invoke_from_event_loop(&self,event:Box<dyn FnOnce()+Send>)->Result<(),slint::EventLoopError>{self.0.lock().unwrap().push(event);Ok(())}
}
struct TestPlatform(std::rc::Rc<MinimalSoftwareWindow>,Events);
impl Platform for TestPlatform {
    fn new_event_loop_proxy(&self)->Option<Box<dyn slint::platform::EventLoopProxy>>{Some(Box::new(Proxy(self.1.clone())))}
    fn create_window_adapter(&self)->Result<std::rc::Rc<dyn WindowAdapter>,PlatformError>{Ok(self.0.clone())}
}
fn drain(events:&Events){let queue=std::mem::take(&mut *events.lock().unwrap());for event in queue{event();}}

pub fn render(output:&Path)->Result<(),Box<dyn std::error::Error>> {
    fs::create_dir_all(output)?;
    let events:Events=Arc::new(Mutex::new(vec![]));
    let window=MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(window.clone(),events.clone())))?;
    let ui=crate::MainWindow::new()?;
    let paths=crate::core::paths::AppPaths::at(output.join("fixture-data"));paths.ensure()?;
    let config=Arc::new(Mutex::new(crate::core::config::AppConfig::default()));
    crate::apply_config_to_ui(&ui,&config.lock().unwrap());
    crate::studio::bridge::register(&ui,paths.clone(),config.clone());
    crate::settings::register(&ui,config.clone(),paths.clone(),Arc::new(std::sync::atomic::AtomicBool::new(true)));
    let (started_tx,started_rx)=std::sync::mpsc::channel();
    let release=Arc::new(std::sync::atomic::AtomicBool::new(false));let flag=release.clone();
    crate::dialogs::register_zapret_with_picker(&ui,config,paths,move |_|{
        let _=started_tx.send(());
        while !flag.load(std::sync::atomic::Ordering::SeqCst){thread::sleep(Duration::from_millis(5));}
        None
    });
    let start=Instant::now();ui.invoke_choose_zapret_folder();let callback_ms=start.elapsed().as_secs_f64()*1000.0;
    assert!(callback_ms<100.0,"folder callback blocked UI for {callback_ms} ms");
    started_rx.recv_timeout(Duration::from_secs(2))?;
    assert!(ui.get_zapret_picker_busy());
    ui.set_settings_section(2);assert_eq!(ui.get_settings_section(),2);
    release.store(true,std::sync::atomic::Ordering::SeqCst);
    let deadline=Instant::now()+Duration::from_secs(2);
    while ui.get_zapret_picker_busy()&&Instant::now()<deadline {drain(&events);thread::sleep(Duration::from_millis(5));}
    assert!(!ui.get_zapret_picker_busy());
    let covers=["astral-v1.png","workshop-v1.png","atlas-v1.png"];
    let cards=covers.iter().enumerate().map(|(i,name)|crate::InstanceCard {
        id:format!("preview-{i}").into(),title:["Северный остров","Мир механизмов","PerfectWorld"][i].into(),meta:"Minecraft 1.21.1 · NeoForge".into(),detail:"Проверка оформления".into(),accent:"NeoForge".into(),icon:Default::default(),
        cover:crate::load_image_or_default(Some(&Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/scenes").join(name))),
    }).collect::<Vec<_>>();
    ui.set_active_instance_name(cards[2].title.clone());ui.set_active_instance_cover(cards[2].cover.clone());
    ui.set_active_instance_meta(cards[2].meta.clone());ui.set_active_instance_id(cards[2].id.clone());
    ui.set_instances(slint::ModelRc::new(slint::VecModel::from(cards.clone())));ui.set_library_all_items(slint::ModelRc::new(slint::VecModel::from(cards)));
    window.set_size(slint::PhysicalSize::new(1440,860));ui.show()?;
    let mut themes=vec![];
    for (name,id,index) in [("arctic","palette-arctic",6),("sakura","palette-sakura",7),("terminal","palette-terminal",8),("sunset","palette-sunset",9)] {
        ui.invoke_preview_theme_preset(name.into());
        assert_eq!(ui.global::<crate::VisualFX>().get_theme(),index);
        assert_eq!(ui.get_setting_theme_preset().as_str(),name);
        let state=crate::studio::Store::load(output.join("fixture-data/studio.json"))?;
        assert_eq!(state.state.effective_style().palette,index as u8);
        assert!(state.state.owns(crate::studio::ITEMS.iter().find(|item|item.id==id).unwrap()));
        for (page,label) in [(0,"library"),(10,"profile")] {
            ui.set_page(page);
            for _ in 0..12 {drain(&events);slint::platform::update_timers_and_animations();thread::sleep(Duration::from_millis(20));}
            let mut pixels=slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(1440,860);
            window.request_redraw();window.draw_if_needed(|renderer|{renderer.render(pixels.make_mut_slice(),1440);});
            image::save_buffer(output.join(format!("{name}-{label}.png")),pixels.as_bytes(),1440,860,image::ColorType::Rgb8)?;
        }
        themes.push(serde_json::json!({"name":name,"index":index,"persisted":true}));
    }
    fs::write(output.join("result.json"),serde_json::to_vec_pretty(&serde_json::json!({"picker_callback_ms":callback_ms,"ui_mutable_while_picker_open":true,"picker_cancelled_cleanly":true,"themes":themes,"images":8}))?)?;
    Ok(())
}

#[cfg(test)]mod tests {
    #[test]fn goal_dialog_and_new_themes_remain_responsive_and_persist(){
        if !crate::regression_tests::isolated_slint_test(goal_dialog_and_new_themes_remain_responsive_and_persist) {
            return;
        }
        let output = tempfile::tempdir().unwrap();
        super::render(output.path()).unwrap();
    }
}
