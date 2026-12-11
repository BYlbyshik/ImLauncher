use super::*;
use crate::{
    AtelierItem, MainWindow, MemoryTile, SkinStudio, Studio,
    core::{
        config::{AppConfig, load_instances},
        paths::AppPaths,
    },
};
use image::GenericImageView;
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
    time::{Duration, Instant},
};

pub fn sync(ui: &MainWindow, s: &State) {
    let g = ui.global::<Studio>();
    let style = s.effective_style();
    mine_sync(ui,s);
    g.set_balance(s.balance.to_string().into());
    g.set_all_open(s.all_open);
    g.set_hidden(s.hidden);
    g.set_library(style.library as i32);
    g.set_cards(style.cards as i32);
    g.set_menu(style.menu as i32);
    g.set_profile(style.profile as i32);
    g.set_decor(style.decor as i32);
    g.set_palette(style.palette as i32);
    g.set_motion(style.motion);
    g.set_intensity(style.intensity as i32);
    g.set_profile_title(crate::locale::display(&s.profile_title).into());
    g.set_sounds(style.sounds);g.set_effects(style.effects.min(2) as i32);let fx=ui.global::<crate::VisualFX>();fx.set_theme(style.palette as i32);fx.set_motion(style.motion);fx.set_effects(style.effects.min(2)as i32);
    let rank = match s.earned {
        0..=499 => crate::locale::tr("Путешественник"),
        500..=1999 => crate::locale::tr("Исследователь"),
        2000..=4999 => crate::locale::tr("Мастер"),
        5000..=9999 => crate::locale::tr("Архитектор"),
        10000..=19999 => crate::locale::tr("Хранитель"),
        _ => crate::locale::tr("Легенда"),
    };
    g.set_rank(rank.into());
    let query = g.get_query().to_lowercase();
    let category = g.get_category().to_string();
    g.set_items(ModelRc::new(VecModel::from(
        ITEMS
            .iter()
            .filter(|i| {
                (category == "Все" || i.category == category)
                    && (query.is_empty()
                        || format!("{} {}", crate::locale::display(i.name), crate::locale::display(i.description))
                            .to_lowercase()
                            .contains(&query))
            })
            .map(|i| AtelierItem {
                id: i.id.into(),
                title: crate::locale::display(i.name).into(),
                category: crate::locale::display(i.category).into(),
                description: crate::locale::display(i.description).into(),
                price: i.price.to_string().into(),
                owned: s.owns(i)||(i.slot<5&&style.value(i.slot)==i.value),
                active: style.value(i.slot)==i.value,
                slot: i.slot as i32,
                value: i.value as i32,
            })
            .collect::<Vec<_>>(),
    )));
    let achievements = [
        (crate::locale::tr("Первая покупка"), !s.unlocked.is_empty()),
        (crate::locale::tr("Шахтёр · 25 блоков"), s.mined >= 25),
        (crate::locale::tr("Меткий глаз · 100 очков"), s.reaction_best >= 100),
        (crate::locale::tr("Все пары найдены"), s.memory_best > 0),
        (crate::locale::tr("Первый ежедневный подарок"), s.daily_day > 0),
        (crate::locale::tr("Коллекционер · 8 предметов"), s.unlocked.len() >= 8),
    ];
    let trophies = achievements
        .iter()
        .map(|(name, done)| format!("{} {name}", if *done { "✓" } else { "○" }))
        .collect::<Vec<_>>()
        .join("\n");
    let transactions = s
        .history
        .iter()
        .rev()
        .map(|h| crate::locale::formatted("{}  {:+} ◆  · баланс {}", &[format!("{}", h.label), format!("{:+}", h.delta), format!("{}", h.balance)], &[]))
        .collect::<Vec<_>>()
        .join("\n\n");
    g.set_history(crate::locale::formatted("РАНГ · {rank}\nПолучено за всё время: {} ◆\n\nДОСТИЖЕНИЯ\n{trophies}\n\nИСТОРИЯ ОПЕРАЦИЙ\n{transactions}", &[format!("{}", s.earned)], &[("rank", format!("{}", rank)), ("trophies", format!("{}", trophies)), ("transactions", format!("{}", transactions))]).into());
}

fn palette(ui: &MainWindow, index: u8) {
    let colors = match index {
        6 => ["#E8F2F7","#F6FBFF","#DFEAF2","#2476A4","#183748","#597386"],
        7 => ["#F6E9EE","#FFF8FA","#EDDFE6","#B74F7B","#472D3D","#926E82"],
        8 => ["#07100D","#0C1B15","#10241B","#78E6A2","#D8F7E4","#78A88A"],
        9 => ["#201520","#352131","#2B1B2B","#F4A67C","#FFF0E6","#C3A0AC"],
        1 => [
            "#0D1824", "#152938", "#122330", "#8FE7D0", "#EDF8F6", "#93B4C0",
        ],
        2 => [
            "#170F25", "#271B3B", "#211531", "#CC9AF5", "#F4EAFE", "#AD97C3",
        ],
        3 => [
            "#211411", "#34221C", "#2C1B17", "#F19D7B", "#FFF0E7", "#C5A699",
        ],
        4 => [
            "#EBE5D5", "#F9F5E9", "#E3DCCA", "#416D69", "#293F41", "#6F7C77",
        ],
        5 => [
            "#0B1426", "#14253D", "#102036", "#E9C878", "#EAF3FF", "#8FA9C6",
        ],
        _ => [
            "#101522", "#192133", "#141C2B", "#8BE1C8", "#EDF4FC", "#94A5BE",
        ],
    };
    let Some(mut p) = crate::derive_palette_from_accent(colors[3]) else {
        return;
    };
    p.background = colors[0].into();
    p.panel = colors[1].into();
    p.surface = colors[2].into();
    p.text = colors[4].into();
    p.muted = colors[5].into();
    ui.set_setting_theme_preset(match index {6=>"arctic",7=>"sakura",8=>"terminal",9=>"sunset",_=>"atelier"}.into());
    crate::set_palette_fields(ui, &p);
    crate::apply_theme_palette(ui, &p);
}
pub fn sync_colors(ui: &MainWindow) {
    let t = ui.global::<crate::Theme>();
    let g = ui.global::<Studio>();
    g.set_bg(t.get_background());
    g.set_panel(t.get_panel());
    g.set_accent(t.get_primary());
    g.set_ink(t.get_text());
    g.set_muted(t.get_muted());let fx=ui.global::<crate::VisualFX>();fx.set_accent(t.get_primary());fx.set_panel(t.get_panel());fx.set_ink(t.get_text());fx.set_muted(t.get_muted());
}
struct Session {
    choice: usize,
    memory: Vec<usize>,
    matched: [bool; 12],
    opened: Vec<usize>,
    hide_at: Option<Instant>,
    moves: u32,
    id: String,
    reaction: Option<Instant>,
    next_target: Instant,
    cell: usize,
    hits: u32,
    last_build: String,
    spin_kind: u8,
    spin_started:Option<Instant>,
    spin_duration:Duration,
    spin_titles: Vec<(String, String, slint::Image)>,
    winner: Option<(String, String, slint::Image, String)>,
    preview: Option<crate::core::config::AppearanceSettings>,
    won: bool,
    profit:i64,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            choice: 0,
            memory: vec![],
            matched: [false; 12],
            opened: vec![],
            hide_at: None,
            moves: 0,
            id: uuid::Uuid::new_v4().to_string(),
            reaction: None,
            next_target: Instant::now(),
            cell: 0,
            hits: 0,
            last_build: String::new(),
            spin_kind: 0,
            spin_started:None,spin_duration:Duration::from_millis(2400),
            spin_titles: vec![],
            winner: None,
            preview: None,
            won: false,
            profit:0,
        }
    }
}
const SYMBOLS: [&str; 6] = ["◆", "✦", "⬡", "✿", "◈", "♜"];
fn memory(ui: &MainWindow, s: &Session) {
    ui.global::<Studio>().set_pairs(s.matched.iter().filter(|m|**m).count() as i32/2);ui.global::<Studio>().set_memory_moves(s.moves as i32);
    ui.global::<Studio>()
        .set_memory(ModelRc::new(VecModel::from(
            s.memory
                .iter()
                .enumerate()
                .map(|(i, v)| MemoryTile {
                    symbol: SYMBOLS[*v].into(),
                    open: s.opened.contains(&i),
                    matched: s.matched[i],
                })
                .collect::<Vec<_>>(),
        )));
}
fn update(ui: &MainWindow, store: &Store) {
    sync(ui, &store.state);
    let g = ui.global::<Studio>();
    if let Some(i) = ITEMS.iter().find(|i| i.id == g.get_live_id().as_str()) {
        match i.slot {
            0 => g.set_library(i.value as i32),
            1 => g.set_cards(i.value as i32),
            2 => g.set_menu(i.value as i32),
            3 => g.set_profile(i.value as i32),
            4 => g.set_decor(i.value as i32),
            _ => {let forms=theme_forms(i.value);g.set_library(forms[0]as i32);g.set_cards(forms[1]as i32);g.set_menu(forms[2]as i32);g.set_profile(forms[3]as i32);g.set_decor(forms[4]as i32);g.set_palette(i.value as i32);ui.global::<crate::VisualFX>().set_theme(i.value as i32);palette(ui,i.value)},
        }
    }
    sync_colors(ui);
}
pub fn register(ui: &MainWindow, paths: AppPaths, config: Arc<Mutex<AppConfig>>) {
    register_skin(ui,paths.clone());
    let store = match Store::load(paths.root.join("studio.json")) {
        Ok(v) => v,
        Err(e) => {
            ui.global::<Studio>().set_message(e.to_string().into());ui.global::<Studio>().set_available(false);ui.global::<Studio>().set_balance("—".into());
            return;
        }
    };
    let store = Rc::new(RefCell::new(store));
    update(ui, &store.borrow());
    let weak_reset=ui.as_weak();ui.on_reset_appearance(move||if let Some(ui)=weak_reset.upgrade(){ui.global::<Studio>().invoke_command("reset-style".into(),"".into());});
    let session = Rc::new(RefCell::new(Session::default()));
    let weak = ui.as_weak();
    let st = store.clone();
    let se = session.clone();
    let p = paths.clone();
    let cfg = config.clone();
    ui.global::<Studio>().on_command(move|command,arg|{let Some(ui)=weak.upgrade()else{return};let g=ui.global::<Studio>();let cmd=command.as_str();let arg=arg.as_str();let mut store=st.borrow_mut();let mut s=se.borrow_mut();
        let outcome:Result<String,String>=(||{match cmd{
            "filter"=>Ok(String::new()),
            "buy"|"equip"|"buy-equip"=>{let item=ITEMS.iter().find(|i|i.id==arg).ok_or(crate::locale::tr("Предмет не найден"))?;store.change(|state|{if cmd!="equip"{state.buy(arg)?;}if cmd!="buy"{state.equip(arg)?;}Ok(())})?;if let Some(old)=s.preview.take(){crate::apply_appearance_to_ui(&ui,&old);}g.set_live_id("".into());if item.slot==5&&cmd!="buy"{palette(&ui,item.value);let mut guard=cfg.lock().map_err(|_|crate::locale::tr("Настройки заняты"))?;let mut next=guard.clone();next.appearance=crate::settings::appearance(&ui);next.save(&p).map_err(|e|e.to_string())?;*guard=next;}g.set_preview_id("".into());Ok(if cmd=="buy"{crate::locale::tr("Предмет открыт. Теперь его можно надеть.")}else{crate::locale::tr("Стиль применён и сохранён.")}.into())},
            "preview"=>{let item=ITEMS.iter().find(|i|i.id==arg).ok_or(crate::locale::tr("Предмет не найден"))?;g.set_preview_slot(item.slot as i32);g.set_preview_value(item.value as i32);g.set_preview_id(arg.into());Ok(crate::locale::tr("Примерка не меняет баланс и сохранённое оформление").into())},
            "preview-live"=>{let item=ITEMS.iter().find(|i|i.id==arg).ok_or(crate::locale::tr("Предмет не найден"))?;if s.preview.is_none(){s.preview=Some(crate::settings::appearance(&ui));}g.set_live_id(arg.into());g.set_preview_id("".into());ui.set_page(match item.slot{2=>if ui.get_active_instance_id().is_empty(){0}else{1},3=>10,_=>0});Ok(crate::locale::tr("Примерка: изменения временные").into())},"cancel-preview"=>{g.set_live_id("".into());g.set_preview_id("".into());if let Some(old)=s.preview.take(){crate::apply_appearance_to_ui(&ui,&old);}Ok(crate::locale::tr("Примерка отменена").into())},
            "free"=>{store.change(|state|{state.all_open=arg=="on";Ok(())})?;Ok(crate::locale::tr("Режим оформления сохранён. Заработанные предметы остались у тебя.").into())},
            "hidden"=>{store.change(|state|{state.hidden=arg=="on";Ok(())})?;Ok(crate::locale::tr("Видимость аркады сохранена. Вернуть её можно в настройках оформления.").into())},
            "effects"=>{store.change(|state|{state.style.effects=arg.parse::<u8>().unwrap_or(2).min(2);Ok(())})?;Ok(crate::locale::tr("Эффекты нажатия настроены").into())},
            "sounds"=>{store.change(|state|{state.style.sounds=arg=="on";Ok(())})?;Ok(crate::locale::tr("Звуки аркады настроены").into())},"intensity"=>{store.change(|state|{state.style.intensity=arg.parse::<u8>().unwrap_or(55).min(100);Ok(())})?;Ok(String::new())},
            "motion"=>{store.change(|state|{state.style.motion=arg=="on";Ok(())})?;Ok(crate::locale::tr("Настройка движения сохранена").into())},
            "reset-style"=>{
                let mut guard=cfg.lock().map_err(|_|"Settings are busy")?;
                let mut next=guard.clone();next.appearance=Default::default();
                store.change(|state|{state.style=Style::default();Ok(())})?;
                next.save(&p).map_err(|e|e.to_string())?;*guard=next.clone();
                s.preview=None;g.set_live_id("".into());g.set_preview_id("".into());
                crate::apply_appearance_to_ui(&ui,&next.appearance);
                Ok(crate::locale::text("Оформление сброшено. Покупки и прогресс сохранены.","Appearance reset. Purchases and progress preserved.").into())},
            "title"=>{let title=arg.chars().filter(|c|!c.is_control()).take(36).collect::<String>();store.change(|state|{state.profile_title=title;Ok(())})?;Ok(crate::locale::tr("Титул сохранён").into())},
            "daily"=>{let day=chrono::Local::now().format("%Y%m%d").to_string().parse().unwrap_or(0);store.change(|state|state.daily(day))?;Ok(crate::locale::tr("Подарок: +75 изумрудов").into())},
            "export"=>{if let Some(file)=rfd::FileDialog::new().add_filter(crate::locale::tr("Стиль ImLauncher"),&["json"]).set_file_name("ImLauncher-style.json").save_file(){let bytes=serde_json::to_vec_pretty(&store.state.style).map_err(|e|e.to_string())?;crate::core::files::atomic_write(&file,&bytes).map_err(|e|e.to_string())?;}Ok(crate::locale::tr("Экспорт содержит только оформление, без профиля и валюты").into())},
            "import"=>{if let Some(file)=rfd::FileDialog::new().add_filter(crate::locale::tr("Стиль ImLauncher"),&["json"]).pick_file(){if fs::metadata(&file).map_err(|e|e.to_string())?.len()>65536{return Err(crate::locale::tr("Файл стиля слишком большой").into())}let mut style:Style=serde_json::from_slice(&fs::read(&file).map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;for slot in 0..6{style.set(slot,style.value(slot));}style.intensity=style.intensity.min(100);store.change(|state|{state.style=style;Ok(())})?;}Ok(crate::locale::tr("Стиль импортирован. Закрытые предметы доступны после открытия.").into())},
            "select-game"=>{if g.get_spin()>0||s.reaction.is_some(){return Err(crate::locale::tr("Сначала закончи текущий раунд").into())}g.set_game(arg.parse::<i32>().unwrap_or(0).clamp(0,4));ui.global::<crate::VisualFX>().set_kind(0);g.set_result(crate::locale::tr("Нажми «Правила», чтобы посмотреть награды.").into());Ok(String::new())},
            "bet"=>{if g.get_spin()==0{g.set_bet(match arg.parse::<i32>().unwrap_or(25){50=>50,100=>100,250=>250,_=>25});}Ok(String::new())},
            "choice"=>{if g.get_spin()==0{s.choice=match arg{"Чёрное"=>1,"Ноль"=>2,_=>0};g.set_choice(s.choice as i32);}Ok(String::new())},
            "rules"=>{g.set_rules_text(match g.get_game(){0=>crate::locale::tr("15 секторов: 7 красных, 7 чёрных, 1 ноль. Выплата: цвет ×2, ноль ×14 (включая ставку)."),1=>crate::locale::tr("6 равновероятных символов. Тройка ◆ ×12, ✦ ×8, остальных ×5; ровно пара ×2. Шанс тройки 1/36, ровно пары 15/36."),2=>crate::locale::tr("Руда раскалывается за 4 удара, с киркой от уровня 3 — за 3. Между ударами 0,7 секунды. За руду 2–4 ◆ плюс до 2 за кирку. Дневной запас: 150 ◆, сохраняется после перезапуска. Улучшение: 250 × уровень². Вход бесплатный."),3=>crate::locale::tr("30 секунд: попади в светящуюся цель. Каждое попадание даёт 5 очков и 2 изумруда в конце раунда."),_=>crate::locale::tr("Найди 6 пар. За завершение 50 изумрудов. Два несовпавших символа закрываются через 0,8 секунды.")}.into());Ok(String::new())},
            "upgrade"=>{if store.state.pick_level>=5{return Err(crate::locale::tr("Кирка уже максимального уровня").into())}let cost=mine_upgrade_cost(store.state.pick_level);store.change(|state|{if state.balance<cost{return Err(crate::locale::tr("Не хватает изумрудов").into())}state.balance-=cost;state.pick_level+=1;state.record(uuid::Uuid::new_v4().to_string(),crate::locale::tr("Улучшение кирки").into(),-(cost as i64));Ok(())})?;Ok(crate::locale::formatted("Кирка: уровень {}", &[format!("{}", store.state.pick_level)], &[]))},
            "mine"=>{if g.get_running(){return Err(crate::locale::tr("Мини-игры приостановлены на время Minecraft").into())}let id=uuid::Uuid::new_v4().to_string();let result=store.change(|state|state.mine(&id,today(),now_ms(),random(3)as u8))?;g.set_mine_amount(if result.reward>0{format!("+{} ◆",result.reward)}else{format!("{} / {}",result.progress,result.required)}.into());g.set_mine_strike(g.get_mine_strike()+1);g.set_result(if result.reward>0{crate::locale::formatted("Руда расколота · +{} ◆ · запас {}/{}", &[format!("{}", result.reward), format!("{}", store.state.mine_daily), format!("{}", MINE_DAILY_LIMIT)], &[])}else{crate::locale::formatted("Скол {}/{} · награда после раскалывания руды", &[format!("{}", result.progress), format!("{}", result.required)], &[])}.into());Ok(String::new())},
            "play"=>{if g.get_running(){return Err(crate::locale::tr("Мини-игры приостановлены на время Minecraft").into())}if g.get_spin()>0||s.reaction.is_some(){return Err(crate::locale::tr("Текущий раунд ещё идёт").into())}ui.global::<crate::VisualFX>().set_kind(0);g.set_balance_before(g.get_balance());let bet=g.get_bet().clamp(25,250)as u64;let id=uuid::Uuid::new_v4().to_string();match g.get_game(){
                0=>{let pocket=random(15);let won=(s.choice==2&&pocket==0)||(s.choice==0&&pocket%2==1)||(s.choice==1&&pocket>0&&pocket%2==0);let payout=if won{bet*if s.choice==2{14}else{2}}else{0};store.change(|state|state.settle(&id,crate::locale::tr("Рулетка"),bet,payout))?;g.set_result_a(pocket as i32);g.set_ball_angle(g.get_ball_angle()-1800.0);let old=g.get_wheel_angle();g.set_wheel_angle(old+1080.0+(-(pocket as f32)*24.0-old).rem_euclid(360.0));g.set_result(crate::locale::formatted("Сектор {pocket} · выплата {payout} ◆ (со ставкой) · итог {:+}", &[format!("{:+}", payout as i64-bet as i64)], &[("pocket", format!("{}", pocket)), ("payout", format!("{}", payout))]).into());s.won=payout>bet;s.profit=payout as i64-bet as i64;s.spin_kind=0;s.spin_started=Some(Instant::now());s.spin_duration=Duration::from_millis(2350);g.set_spin(30);g.set_spin_tick(0);},
                1=>{let a=[random(6),random(6),random(6)];let payout=slot_payout(a,bet);store.change(|state|state.settle(&id,crate::locale::tr("Барабаны"),bet,payout))?;g.set_result_a(a[0]as i32);g.set_result_b(a[1]as i32);g.set_result_c(a[2]as i32);g.set_result(crate::locale::formatted("Выплата {payout} ◆ (со ставкой) · итог {:+}", &[format!("{:+}", payout as i64-bet as i64)], &[("payout", format!("{}", payout))]).into());s.won=payout>bet;s.profit=payout as i64-bet as i64;s.spin_kind=1;s.spin_started=Some(Instant::now());s.spin_duration=Duration::from_millis(2900);g.set_spin(37);g.set_spin_round(g.get_spin_round()+1);g.set_spin_tick(0);},
                3=>{s.reaction=Some(Instant::now());s.next_target=Instant::now()+Duration::from_millis(700);s.hits=0;s.cell=random(9);s.id=id;g.set_reaction_time(30);g.set_reaction_cell(s.cell as i32);g.set_score("0".into());},
                4=>{s.memory=(0..6).flat_map(|i|[i,i]).collect();shuffle(&mut s.memory);s.matched=[false;12];s.opened.clear();s.hide_at=None;s.moves=0;s.id=id;memory(&ui,&s);g.set_result(crate::locale::tr("Найди все пары. Награда: 50 ◆").into());},_=>{},}Ok(String::new())},
            "finish-reaction"=>{if s.reaction.is_some(){let id=s.id.clone();let hits=s.hits;store.change(|state|{state.settle(&id,crate::locale::tr("Реакция"),0,(hits*2)as u64)?;state.reaction_best=state.reaction_best.max(hits*5);Ok(())})?;s.reaction=None;g.set_reaction_time(0);g.set_reaction_cell(-1);g.set_result(crate::locale::formatted("Раунд завершён: {} очков · +{} ◆", &[format!("{}", hits*5), format!("{}", hits*2)], &[]).into());reward_fx(&ui,(hits*2)as i64);}Ok(String::new())},
            "hit"=>{if let Some(start)=s.reaction{if !g.get_running()&&start.elapsed()<Duration::from_secs(30)&&arg.parse::<usize>().ok()==Some(s.cell)&&g.get_reaction_cell()>=0{s.hits+=1;g.set_score((s.hits*5).to_string().into());g.set_reaction_cell(-1);}}Ok(String::new())},
            "memory"=>{if g.get_running(){return Err(crate::locale::tr("Игра приостановлена").into())}let i=arg.parse::<usize>().unwrap_or(99);if i>=s.memory.len()||s.matched[i]||s.opened.contains(&i)||s.hide_at.is_some(){return Ok(String::new())}s.opened.push(i);if s.opened.len()==2{s.moves+=1;let a=s.opened[0];let b=s.opened[1];if s.memory[a]==s.memory[b]{s.matched[a]=true;s.matched[b]=true;s.opened.clear();if s.matched.iter().all(|m|*m){let moves=s.moves;let id=s.id.clone();store.change(|state|{state.settle(&id,crate::locale::tr("Память · все пары"),0,50)?;if state.memory_best==0||moves<state.memory_best{state.memory_best=moves;}Ok(())})?;g.set_result(crate::locale::formatted("Все пары за {moves} ходов! +50 ◆", &[], &[("moves", format!("{}", moves))]).into());reward_fx(&ui,50);}}else{s.hide_at=Some(Instant::now()+Duration::from_millis(800));}}memory(&ui,&s);Ok(String::new())},
            "pick-build"=>{if g.get_spin()>0{return Ok(String::new())}let mut candidates=load_instances(&p).map_err(|e|e.to_string())?.into_iter().filter(|i|(g.get_roulette_loader()=="Все"||i.loader.label()==g.get_roulette_loader().as_str())&&(!g.get_roulette_ready()||(i.game_dir.is_dir()&&i.minecraft_version!="unknown"&&i.loader!=crate::core::models::LoaderKind::Unknown))).collect::<Vec<_>>();if !g.get_roulette_repeat()&&candidates.len()>1{candidates.retain(|i|i.id.to_string()!=s.last_build);}if candidates.is_empty(){return Err(crate::locale::tr("Нет подходящих сборок. Измени фильтр, создай или импортируй сборку.").into())}let winner=&candidates[random(candidates.len())];let cards=ui.get_instances();let cover=(0..cards.row_count()).filter_map(|i|cards.row_data(i)).find(|c|c.id==winner.id.to_string()).map(|c|c.cover).unwrap_or_default();s.last_build=winner.id.to_string();s.winner=Some((winner.id.to_string(),winner.name.clone(),cover.clone(),format!("Minecraft {} · {}",winner.minecraft_version,winner.loader.label())));s.spin_titles=candidates.iter().map(|i|(i.id.to_string(),i.name.clone(),(0..cards.row_count()).filter_map(|n|cards.row_data(n)).find(|c|c.id==i.id.to_string()).map(|c|c.cover).unwrap_or_default())).collect();let strip=(0..43).map(|n|{let c=if n==32{&s.winner.as_ref().unwrap().0}else{&s.spin_titles[random(s.spin_titles.len())].0};let item=s.spin_titles.iter().find(|a|&a.0==c).unwrap();let inst=candidates.iter().find(|a|a.id.to_string()==item.0).unwrap();crate::AtelierBuild{id:item.0.clone().into(),title:item.1.clone().into(),meta:format!("Minecraft {} · {}",inst.minecraft_version,inst.loader.label()).into(),cover:item.2.clone()}}).collect::<Vec<_>>();g.set_build_strip(ModelRc::new(VecModel::from(strip)));g.set_build_round(g.get_build_round()+1);s.spin_kind=2;s.spin_started=Some(Instant::now());s.spin_duration=Duration::from_millis(3450);g.set_spin(44);g.set_spin_tick(0);g.set_roulette_id("".into());Ok(String::new())},
            _=>Err(crate::locale::tr("Неизвестное действие").into()),
        }})();update(&ui,&store);match outcome{Ok(msg)if !msg.is_empty()=>g.set_message(msg.into()),Err(msg)=>g.set_message(msg.into()),_=>{}}
    });
    let timer = Rc::new(slint::Timer::default());
    let weak = ui.as_weak();
    let se = session.clone();
    let st = store.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(80),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            let g = ui.global::<Studio>();
            ui.global::<crate::VisualFX>().set_active(ui.window().is_visible()&&!ui.get_minecraft_running());
            if g.get_visible(){mine_sync(&ui,&st.borrow().state);}
            if !g.get_visible() && g.get_spin()==0 && !sensitive_session(&se.borrow()) {
                return;
            }
            let mut s = se.borrow_mut();
            if g.get_spin() > 0 {
                g.set_spin_tick(g.get_spin_tick() + 1);
                let remaining=s.spin_started.map(|t|s.spin_duration.saturating_sub(t.elapsed())).unwrap_or_default();
                g.set_spin(if g.get_motion(){remaining.as_millis().div_ceil(80)as i32}else{0});
                if g.get_spin()==0 && s.spin_kind<2 {reward_fx(&ui,s.profit);}
                if g.get_spin() == 0 && s.spin_kind < 2 && st.borrow().state.style.sounds {
                    play_sound(s.won);
                }
                if s.spin_kind == 2 {
                    if g.get_spin() == 0 {
                        if let Some((id, title, cover, meta)) = s.winner.take() {
                            g.set_roulette_id(id.into());
                            g.set_roulette_title(title.into());
                            g.set_roulette_cover(cover);
                            g.set_roulette_meta(meta.into());
                        }
                    }
                }
            }
            if s.hide_at.is_some_and(|t| Instant::now() >= t) {
                s.opened.clear();
                s.hide_at = None;
                memory(&ui, &s);
            }
            if let Some(start) = s.reaction {
                if g.get_running() || !g.get_visible() {
                    s.reaction = None;
                    g.set_reaction_cell(-1);
                    g.set_reaction_time(0);
                    g.set_result(
                        crate::locale::tr("Раунд остановлен: открой игру снова, когда будет удобно. Ставки не было.")
                            .into(),
                    );
                } else if start.elapsed() >= Duration::from_secs(30) {
                    let id = s.id.clone();
                    let hits = s.hits;
                    let result = st.borrow_mut().change(|state| {
                        state.settle(&id, crate::locale::tr("Реакция"), 0, (hits * 2) as u64)?;
                        state.reaction_best = state.reaction_best.max(hits * 5);
                        Ok(())
                    });
                    g.set_message(
                        match result {
                            Ok(_) => {
                                crate::locale::formatted("Раунд завершён: {} очков · +{} ◆", &[format!("{}", hits * 5), format!("{}", hits * 2)], &[])
                            }
                            Err(e) => e,
                        }
                        .into(),
                    );
                    s.reaction = None;
                    g.set_reaction_cell(-1);
                    g.set_reaction_time(0);
                    update(&ui, &st.borrow());
                } else {
                    g.set_reaction_time((30 - start.elapsed().as_secs()) as i32);
                    if Instant::now() >= s.next_target {
                        s.cell = random(9);
                        s.next_target = Instant::now() + Duration::from_millis(700);
                        g.set_reaction_cell(s.cell as i32);
                    }
                }
            }
        },
    );
    // Timer ownership is tied to the window callback; no leaked per-frame threads.
    let keep = timer.clone();
    ui.global::<Studio>().on_keep_alive(move || {
        let _ = &keep;
    });
}

fn sensitive_session(s: &Session) -> bool {
    s.reaction.is_some() || s.winner.is_some()
}

fn rgba_image(img: &image::RgbaImage) -> slint::Image {
    let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        img.as_raw(),
        img.width(),
        img.height(),
    );
    slint::Image::from_rgba8(buffer)
}
pub fn preview_document(ui:&MainWindow,_paths:&AppPaths)->Result<(),String>{let d=crate::skin_editor::Document::default();skin_sync(ui,&d);let image=crate::cosmetics::render3d::editor::render(&d.pixels,d.slim,skin_view(ui),false,None);ui.global::<SkinStudio>().set_preview(rgba_image(&image));Ok(())}
fn skin_view(ui:&MainWindow)->crate::cosmetics::render3d::editor::View{let g=ui.global::<SkinStudio>();let parts=g.get_body_parts();crate::cosmetics::render3d::editor::View{yaw:g.get_yaw(),pitch:g.get_pitch(),zoom:g.get_zoom(),parts:std::array::from_fn(|i|parts.row_data(i).unwrap_or(true)),base:g.get_base_visible(),outer:g.get_outer_visible(),target:if g.get_layer()==2{2}else{1},grid:g.get_grid()}}
fn skin_sync(ui: &MainWindow, d: &crate::skin_editor::Document) {
    let g = ui.global::<SkinStudio>();
    g.set_atlas(rgba_image(&d.pixels));
    g.set_undo(d.can_undo());
    g.set_redo(d.can_redo());
    g.set_slim(d.slim);
}
fn register_skin(ui: &MainWindow, paths: AppPaths) {
    let mut doc = crate::skin_editor::Document::default();
    let draft = paths.root.join("skin-studio/draft.png");
    if let Ok(img) = image::open(&draft) {
        if img.dimensions() == (64, 64) {
            doc.pixels = img.to_rgba8();doc.slim=fs::read(paths.root.join("skin-studio/draft-model.json")).ok().and_then(|bytes|serde_json::from_slice::<serde_json::Value>(&bytes).ok()).and_then(|v|v["slim"].as_bool()).unwrap_or(false);
        }
    }
    let doc = Rc::new(RefCell::new(doc));
    skin_sync(ui, &doc.borrow());
    ui.global::<SkinStudio>().set_body_parts(ModelRc::new(VecModel::from(vec![true;6])));
    schedule_preview(ui,&doc.borrow(),&paths,&Arc::new(AtomicU64::new(0)),&Arc::new(AtomicBool::new(false)));
    let weak=ui.as_weak();ui.global::<SkinStudio>().on_pick_color(move|c|{if let Some(ui)=weak.upgrade(){let g=ui.global::<SkinStudio>();g.set_color(format!("#{:02X}{:02X}{:02X}",c.red(),c.green(),c.blue()).into());g.set_ink(c);}});
    let generation = Arc::new(AtomicU64::new(0));
    let rendering = Arc::new(AtomicBool::new(false));
    let weak=ui.as_weak();let d3=doc.clone();let p3=paths.clone();
    ui.global::<SkinStudio>().on_surface(move|x,y,phase|{let Some(ui)=weak.upgrade()else{return};let g=ui.global::<SkinStudio>();let mut d=d3.borrow_mut();
        if phase==2{d.end();g.set_interacting(false);if let Err(e)=save_draft(&p3,&d){g.set_status(e.into());}skin_sync(&ui,&d);let img=crate::cosmetics::render3d::editor::render(&d.pixels,d.slim,skin_view(&ui),false,None);g.set_preview(rgba_image(&img));return}
        let hit=crate::cosmetics::render3d::editor::pick(&d.pixels,d.slim,skin_view(&ui),x as f64,y as f64);
        let Some(hit)=hit else{d.break_line();g.set_hover_text(crate::locale::tr("Вне видимой поверхности").into());return};
        g.set_hover_text(format!("{} · {} · UV {}, {}",["Голова","Торс","Правая рука","Левая рука","Правая нога","Левая нога"][hit.part as usize],if hit.layer==2{"верхний слой"}else{"база"},hit.x,hit.y).into());
        if phase==3{return}if phase==0{d.begin();g.set_interacting(true);}
        if g.get_tool()==3{let c=d.pixels.get_pixel(hit.x,hit.y);g.set_color(format!("#{:02X}{:02X}{:02X}",c[0],c[1],c[2]).into());g.set_alpha(c[3]as i32);g.set_ink(slint::Color::from_rgb_u8(c[0],c[1],c[2]));return}
        let Some([r,green,b])=crate::parse_hex_rgb(g.get_color().as_str())else{g.set_status(crate::locale::tr("Цвет должен иметь вид #RRGGBB").into());return};
        d.surface_region(hit.rect);d.paint(hit.x,hit.y,image::Rgba([r,green,b,g.get_alpha().clamp(0,255)as u8]),g.get_tool()as u8,g.get_brush()as u32,hit.layer,g.get_mirror());g.set_atlas(rgba_image(&d.pixels));g.set_dirty(true);
        let img=crate::cosmetics::render3d::editor::render(&d.pixels,d.slim,skin_view(&ui),true,Some(hit));g.set_preview(rgba_image(&img));
    });
    let weak = ui.as_weak();
    let d = doc.clone();
    let p = paths.clone();
    let generation_ref = generation.clone();
    let busy = rendering.clone();
    ui.global::<SkinStudio>().on_stroke(move |x, y, phase| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<SkinStudio>();
        let mut d = d.borrow_mut();
        if phase == 2 {
            d.end();
            if let Err(e)=save_draft(&p,&d){g.set_status(crate::locale::formatted("Черновик не сохранён: {e}", &[], &[("e", format!("{}", e))]).into());}
            skin_sync(&ui, &d);
            schedule_preview(&ui, &d, &p, &generation_ref, &busy);
            return;
        }
        if x < 0 || y < 0 || x >= 64 || y >= 64 {
            return;
        }
        if g.get_tool() == 3 {
            let c = d.pixels.get_pixel(x as u32, y as u32);
            g.set_color(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]).into());
            return;
        }
        let Some([r, green, b]) = crate::parse_hex_rgb(g.get_color().as_str()) else {
            g.set_status(crate::locale::tr("Цвет должен иметь вид #RRGGBB").into());
            return;
        };
        d.set_region(g.get_part());
        d.paint(
            x as u32,
            y as u32,
            image::Rgba([r, green, b, g.get_alpha().clamp(0, 255) as u8]),
            g.get_tool() as u8,
            g.get_brush() as u32,
            g.get_layer() as u8,
            g.get_mirror(),
        );
        g.set_atlas(rgba_image(&d.pixels));
        g.set_dirty(true);
    });
    let weak = ui.as_weak();
    let d = doc.clone();
    let p = paths.clone();
    let generation_ref = generation.clone();
    let busy = rendering.clone();
    ui.global::<SkinStudio>().on_command(move |command| {
        let Some(ui) = weak.upgrade() else { return };
        let g = ui.global::<SkinStudio>();
        let mut d = d.borrow_mut();
        let result: Result<String, String> = (|| match command.as_str() {
            "undo" => {
                d.undo();
                Ok(crate::locale::tr("Последний штрих отменён").into())
            }
            "redo" => {
                d.redo();
                Ok(crate::locale::tr("Штрих восстановлен").into())
            }
            "model" => {
                d.slim = g.get_slim();
                d.revision += 1;
                Ok(crate::locale::tr("Модель изменена. Развёртка сохранена без сдвига пикселей.").into())
            }
            "current" => {
                let profile = crate::cosmetics::ensure_primary_profile(
                    &p,
                    ui.get_launch_profile_name().as_str(),
                )
                .map_err(|e| e.to_string())?;
                let path = crate::cosmetics::selected_skin_path(&p, &profile)
                    .ok_or(crate::locale::tr("В профиле нет своего скина. Импортируй PNG или начни с шаблона."))?;
                let img = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
                d.replace(img)?;
                d.slim = profile.cosmetics.model == "slim";
                Ok(crate::locale::tr("Текущий скин открыт отдельной копией").into())
            }
            "import" => {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("Minecraft skin", &["png"])
                    .pick_file()
                {
                    if fs::metadata(&file).map_err(|e| e.to_string())?.len() > 4 * 1024 * 1024 {
                        return Err(crate::locale::tr("PNG слишком большой").into());
                    }
                    let hash = crate::cosmetics::import_skin(&p, &file)?;
                    let path = crate::cosmetics::find_object(&p, &hash)
                        .ok_or(crate::locale::tr("Не найден нормализованный PNG"))?;
                    d.replace(image::open(path).map_err(|e| e.to_string())?.to_rgba8())?;
                }
                Ok(crate::locale::tr("Импорт завершён. Изменения пока только в редакторе.").into())
            }
            "draft"=>{d.end();save_draft(&p,&d)?;g.set_dirty(false);Ok(crate::locale::tr("Черновик сохранён. Профиль не изменён.").into())},
            "export" => {
                d.end();
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("PNG", &["png"])
                    .set_file_name("my-skin.png")
                    .save_file()
                {
                    crate::core::files::atomic_write(&file, &d.png()?)
                        .map_err(|e| e.to_string())?;
                }
                Ok(crate::locale::tr("Экспорт: Minecraft PNG 64×64").into())
            }
            "apply" => {
                d.end();
                let hash = crate::cosmetics::import_skin_bytes(&p, &d.png()?)?;
                let mut profile = crate::cosmetics::ensure_primary_profile(
                    &p,
                    ui.get_launch_profile_name().as_str(),
                )
                .map_err(|e| e.to_string())?;
                profile.cosmetics.skin_hash = hash;
                profile.cosmetics.model = if d.slim { "slim" } else { "wide" }.into();
                crate::cosmetics::touch_revision(&mut profile.cosmetics);
                crate::cosmetics::save_primary_profile(&p, &profile).map_err(|e| e.to_string())?;
                crate::refresh_profile_ui(&ui, &p);
                Ok(
                    crate::locale::tr("Скин применён к профилю. LAN использует штатную систему скинов лаунчера.")
                        .into(),
                )
            }
            "copy" | "paste" | "flip-h" | "flip-v" | "rotate" => {
                d.transform(g.get_part(), command.as_str())?;
                Ok(crate::locale::tr("Операция над выбранной областью завершена").into())
            }
            "color"=>{if crate::parse_hex_rgb(g.get_color().as_str()).is_none(){return Err(crate::locale::tr("Цвет должен иметь вид #RRGGBB").into())}Ok(String::new())},
            "view"=>Ok(String::new()),
            "reset-view"=>{g.set_yaw(-18);g.set_pitch(7);g.set_zoom(105);Ok(crate::locale::tr("Камера возвращена").into())},
            "show-all"=>{g.set_body_parts(ModelRc::new(VecModel::from(vec![true;6])));Ok(crate::locale::tr("Все части тела видимы").into())},
            _ if command.starts_with("part-")||command.starts_with("solo-")=>{let solo=command.starts_with("solo-");let n=command.split('-').nth(1).and_then(|s|s.parse::<usize>().ok()).unwrap_or(9);if n<6{let old=g.get_body_parts();let parts=(0..6).map(|i|if solo{i==n}else if i==n{!old.row_data(i).unwrap_or(true)}else{old.row_data(i).unwrap_or(true)}).collect::<Vec<_>>();g.set_body_parts(ModelRc::new(VecModel::from(parts)));}Ok(crate::locale::tr("Видимость частей изменена").into())},
            "preview" => Ok(crate::locale::tr("Рисуй по 3D-модели. Правая кнопка — вращение; колесо — масштаб.").into()),
            "refresh-preview"=>Ok(String::new()),
            _ if command.starts_with("swatch-") => {
                let i = command
                    .trim_start_matches("swatch-")
                    .parse::<usize>()
                    .unwrap_or(0)
                    .min(7);
                g.set_color(
                    [
                        "#1D2538", "#EDF4FC", "#D29572", "#E2BE66", "#77BAA3", "#6E9ED1",
                        "#AD86C4", "#DA8294",
                    ][i]
                        .into(),
                );
                Ok(crate::locale::tr("Цвет выбран").into())
            }
            _ => Err(crate::locale::tr("Неизвестное действие редактора").into()),
        })();
        skin_sync(&ui, &d);
        if let Some([r,gc,b])=crate::parse_hex_rgb(g.get_color().as_str()){g.set_ink(slint::Color::from_rgb_u8(r,gc,b));}
        match result{Ok(msg)if !msg.is_empty()=>g.set_status(msg.into()),Err(e)=>g.set_status(e.into()),_=>{}}
        schedule_preview(&ui, &d, &p, &generation_ref, &busy);
    });
}

fn schedule_preview(ui:&MainWindow,doc:&crate::skin_editor::Document,_paths:&AppPaths,_generation:&Arc<AtomicU64>,_busy:&Arc<AtomicBool>){let img=crate::cosmetics::render3d::editor::render(&doc.pixels,doc.slim,skin_view(ui),ui.global::<SkinStudio>().get_interacting(),None);ui.global::<SkinStudio>().set_preview(rgba_image(&img));}

fn play_sound(win: bool) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Media::Audio::{
            PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_NOSTOP,
        };
        let bytes: &[u8] = if win {
            include_bytes!("../../assets/arcade/win.wav")
        } else {
            include_bytes!("../../assets/arcade/tap.wav")
        };
        PlaySoundW(
            bytes.as_ptr().cast(),
            std::ptr::null_mut(),
            SND_ASYNC | SND_MEMORY | SND_NODEFAULT | SND_NOSTOP,
        );
    }
    #[cfg(not(windows))]
    let _ = win;
}

fn save_draft(paths:&AppPaths,d:&crate::skin_editor::Document)->Result<(),String>{crate::core::files::atomic_write(&paths.root.join("skin-studio/draft.png"),&d.png()?).map_err(|e|e.to_string())?;crate::core::files::atomic_write(&paths.root.join("skin-studio/draft-model.json"),&serde_json::to_vec(&serde_json::json!({"slim":d.slim})).map_err(|e|e.to_string())?).map_err(|e|e.to_string())}

fn reward_fx(ui:&MainWindow,profit:i64){let fx=ui.global::<crate::VisualFX>();fx.set_kind(if profit>0{2}else{0});fx.set_value(format!("{profit:+} ◆").into());fx.set_event(fx.get_event()+1);}

fn today()->u64{chrono::Local::now().format("%Y%m%d").to_string().parse().unwrap_or(0)}
fn now_ms()->u64{chrono::Utc::now().timestamp_millis().max(0)as u64}
fn mine_sync(ui:&MainWindow,s:&State){let g=ui.global::<Studio>();let day=today();let daily=if day>s.mine_day{0}else{s.mine_daily};g.set_mine_daily(daily as i32);g.set_mine_progress(if day>s.mine_day{0}else{s.mine_progress as i32});g.set_mine_required(mine_hits(s.pick_level)as i32);g.set_pick_level(s.pick_level as i32);g.set_mine_cost(mine_upgrade_cost(s.pick_level).to_string().into());g.set_mine_ready(!g.get_running()&&day>=s.mine_day&&daily<MINE_DAILY_LIMIT&&(s.mine_last_ms==0||now_ms().saturating_sub(s.mine_last_ms)>=MINE_COOLDOWN_MS));}
