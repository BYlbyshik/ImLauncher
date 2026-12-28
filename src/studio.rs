//! Local optional progression. The UI never owns money or rolls random outcomes.
pub mod bridge;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, io, path::PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    pub library: u8,
    pub cards: u8,
    pub menu: u8,
    pub profile: u8,
    pub decor: u8,
    pub palette: u8,
    pub motion: bool,
    pub intensity: u8,
    pub sounds: bool,
    pub effects:u8,
    pub theme_overrides:u8,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            library: 0,
            cards: 0,
            menu: 0,
            profile: 0,
            decor: 0,
            palette: 0,
            motion: true,
            intensity: 55,
            sounds: false,
            effects:2,
            theme_overrides:0,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub label: String,
    pub delta: i64,
    pub balance: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub version: u32,
    pub balance: u64,
    pub earned: u64,
    pub unlocked: BTreeSet<String>,
    pub all_open: bool,
    pub hidden: bool,
    pub style: Style,
    pub history: Vec<Entry>,
    pub daily_day: u64,
    pub pick_level: u8,
    pub mined: u64,
    pub mine_day:u64,
    pub mine_daily:u32,
    pub mine_last_ms:u64,
    pub mine_progress:u8,
    pub reaction_best: u32,
    pub memory_best: u32,
    pub profile_title: String,
}
impl Default for State {
    fn default() -> Self {
        Self {
            version: 1,
            balance: 150,
            earned: 150,
            unlocked: BTreeSet::new(),
            all_open: false,
            hidden: false,
            style: Style::default(),
            history: vec![],
            daily_day: 0,
            pick_level: 1,
            mined: 0,
            mine_day:0,mine_daily:0,mine_last_ms:0,mine_progress:0,
            reaction_best: 0,
            memory_best: 0,
            profile_title: "Путешественник".into(),
        }
    }
}
pub struct Item {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub price: u64,
    pub slot: u8,
    pub value: u8,
}
pub const ITEMS: &[Item] = &[
    Item {id:"lib-cinema",name:"Кинотеатр",category:"Библиотека",description:"Широкие панорамные обложки с большими названиями.",price:0,slot:0,value:4},
    Item {id:"lib-mosaic",name:"Мозаика",category:"Библиотека",description:"Компактная коллекция квадратных постеров.",price:0,slot:0,value:5},
    Item {id:"palette-arctic",name:"Арктика",category:"Темы",description:"Ледяные листы, тонкие синие линии и светлые прямые кнопки. Бесплатная тема.",price:0,slot:5,value:6},
    Item {id:"palette-sakura",name:"Сакура",category:"Темы",description:"Молочный фон, лепестки и мягкие капсулы. Порталы сборок и круглая рама профиля.",price:0,slot:5,value:7},
    Item {id:"palette-terminal",name:"Терминал",category:"Темы",description:"Фосфорный текст, квадратные панели и компактный диспетчер сборок. Без фоновых частиц.",price:0,slot:5,value:8},
    Item {id:"palette-sunset",name:"Закат",category:"Темы",description:"Тёплые горизонты, двойные рамки и округлые панели. Широкие обложки и профиль путешественника.",price:0,slot:5,value:9},
    Item {
        id: "lib-portals",
        name: "Порталы",
        category: "Библиотека",
        description: "Крупная мозаика миров. Первая сборка становится главным порталом.",
        price: 90,
        slot: 0,
        value: 1,
    },
    Item {
        id: "lib-shelf",
        name: "Полка путешественника",
        category: "Библиотека",
        description: "Высокие обложки, номера томов и нижняя полка.",
        price: 110,
        slot: 0,
        value: 2,
    },
    Item {
        id: "lib-terminal",
        name: "Диспетчер",
        category: "Библиотека",
        description: "Плотные горизонтальные строки: больше сборок на экране.",
        price: 60,
        slot: 0,
        value: 3,
    },
    Item {
        id: "card-orbit",
        name: "Орбитальная рамка",
        category: "Карточки",
        description: "Технические углы, номер сектора и световые направляющие.",
        price: 70,
        slot: 1,
        value: 1,
    },
    Item {
        id: "card-atlas",
        name: "Страницы атласа",
        category: "Карточки",
        description: "Светлая подпись обложки и контур страницы.",
        price: 70,
        slot: 1,
        value: 2,
    },
    Item {
        id: "card-crystal",
        name: "Кристалл",
        category: "Карточки",
        description: "Фасетная рамка с двойным контуром и верхним свечением.",
        price: 100,
        slot: 1,
        value: 3,
    },
    Item {
        id: "menu-console",
        name: "Центр управления",
        category: "Меню сборки",
        description: "Панель сборки с координатной сеткой и аппаратными индикаторами.",
        price: 100,
        slot: 2,
        value: 1,
    },
    Item {
        id: "menu-journal",
        name: "Дневник сборки",
        category: "Меню сборки",
        description: "Шапка как страница экспедиции, акцентная закладка и линии.",
        price: 100,
        slot: 2,
        value: 2,
    },
    Item {
        id: "profile-orbit",
        name: "Орбитальный профиль",
        category: "Профиль",
        description: "Персонаж в кольцах станции и техническая рамка аватара.",
        price: 80,
        slot: 3,
        value: 1,
    },
    Item {
        id: "profile-royal",
        name: "Королевский герб",
        category: "Профиль",
        description: "Золотая рамка, декоративные углы и герб вокруг персонажа.",
        price: 120,
        slot: 3,
        value: 2,
    },
    Item {
        id: "profile-forest",
        name: "Лесной хранитель",
        category: "Профиль",
        description: "Ботанические ветви вокруг персонажа и мягкий зелёный контур.",
        price: 80,
        slot: 3,
        value: 3,
    },
    Item {
        id: "decor-orbits",
        name: "Орбиты",
        category: "Декорации",
        description: "Крупные дуги за интерфейсом и световые метки.",
        price: 90,
        slot: 4,
        value: 1,
    },
    Item {
        id: "decor-stars",
        name: "Звёздная карта",
        category: "Декорации",
        description: "Созвездия и координатная сетка. Работает поверх своего фона.",
        price: 90,
        slot: 4,
        value: 2,
    },
    Item {
        id: "decor-botanical",
        name: "Ботаника",
        category: "Декорации",
        description: "Листья по краям окна, мягкая геометрия и спокойный ритм.",
        price: 90,
        slot: 4,
        value: 3,
    },
    Item {
        id: "palette-obsidian",
        name: "Обсидиан",
        category: "Темы",
        description: "Глубокий графит, холодные поверхности и бирюзовый акцент.",
        price: 0,
        slot: 5,
        value: 0,
    },
    Item {
        id: "palette-aurora",
        name: "Астральная обсерватория",
        category: "Темы",
        description: "Кнопки-капсулы, стеклянные окна, порталы миров и профиль в орбитальной раме.",
        price: 60,
        slot: 5,
        value: 1,
    },
    Item {
        id: "palette-ender",
        name: "Эндер",
        category: "Темы",
        description: "Гранёные кнопки, угловатые окна, высокие карточки и кристальный профиль.",
        price: 60,
        slot: 5,
        value: 2,
    },
    Item {
        id: "palette-redstone",
        name: "Латунная мастерская",
        category: "Темы",
        description: "Латунные приборы, тёплый свет, заклёпки и материалы мастерской.",
        price: 60,
        slot: 5,
        value: 3,
    },
    Item {
        id: "palette-atlas",
        name: "Атлас парящих островов",
        category: "Темы",
        description: "Нарисованные острова, фактура бумаги, печати и книжные заголовки.",
        price: 60,
        slot: 5,
        value: 4,
    },
    Item {
        id: "palette-station",
        name: "Станция",
        category: "Темы",
        description: "Ночной синий, ледяные панели и янтарные сигналы.",
        price: 60,
        slot: 5,
        value: 5,
    },
    Item {
        id: "lib-classic",
        name: "Коллекция миров",
        category: "Библиотека",
        description: "Привычная сетка и быстрое продолжение последней сборки.",
        price: 0,
        slot: 0,
        value: 0,
    },
    Item {
        id: "card-classic",
        name: "Мягкий контур",
        category: "Карточки",
        description: "Нейтральная рамка без дополнительных украшений.",
        price: 0,
        slot: 1,
        value: 0,
    },
    Item {
        id: "menu-classic",
        name: "Рабочее пространство",
        category: "Меню сборки",
        description: "Установленные файлы слева, поиск и каталог справа.",
        price: 0,
        slot: 2,
        value: 0,
    },
    Item {
        id: "profile-classic",
        name: "Чистый профиль",
        category: "Профиль",
        description: "Персонаж и личный скин без декоративной рамки.",
        price: 0,
        slot: 3,
        value: 0,
    },
    Item {
        id: "decor-classic",
        name: "Тихий фон",
        category: "Декорации",
        description: "Только выбранная картинка и цвета, без дополнительных фигур.",
        price: 0,
        slot: 4,
        value: 0,
    },
];
impl State {
    pub fn owns(&self, item: &Item) -> bool {
        self.hidden || self.all_open || item.price == 0 || self.unlocked.contains(item.id)
            || (item.slot<5 && ITEMS.iter().any(|theme|theme.slot==5 && (theme.price==0 || self.unlocked.contains(theme.id)) && theme_forms(theme.value)[item.slot as usize]==item.value))
    }
    fn record(&mut self, id: String, label: String, delta: i64) {
        self.history.push(Entry {
            id,
            label,
            delta,
            balance: self.balance,
        });
        if self.history.len() > 80 {
            self.history.remove(0);
        }
    }
    pub fn buy(&mut self, id: &str) -> Result<(), String> {
        let item = ITEMS
            .iter()
            .find(|i| i.id == id)
            .ok_or(crate::locale::tr("Предмет не найден"))?;
        if self.owns(item) {
            return Ok(());
        }
        if self.balance < item.price {
            return Err(
                crate::locale::tr("Недостаточно изумрудов. Можно заработать в аркаде или открыть всё в настройках.")
                    .into(),
            );
        }
        self.balance -= item.price;
        self.unlocked.insert(id.into());
        self.record(
            uuid::Uuid::new_v4().to_string(),
            crate::locale::formatted("Покупка: {}", &[crate::locale::display(item.name)], &[]),
            -(item.price as i64),
        );
        Ok(())
    }
    pub fn equip(&mut self, id: &str) -> Result<(), String> {
        let item = ITEMS
            .iter()
            .find(|i| i.id == id)
            .ok_or(crate::locale::tr("Предмет не найден"))?;
        if !self.owns(item) {
            return Err(crate::locale::tr("Сначала открой предмет или включи свободное оформление").into());
        }
        self.style.set(item.slot, item.value);
        if item.slot==5 {self.style.theme_overrides=0;let forms=theme_forms(item.value);for slot in 0..5{self.style.set(slot,forms[slot as usize]);}} else {self.style.theme_overrides |= 1 << item.slot;}
        Ok(())
    }
    pub fn settle(
        &mut self,
        id: &str,
        label: &str,
        stake: u64,
        payout: u64,
    ) -> Result<bool, String> {
        if self.history.iter().any(|e| e.id == id) {
            return Ok(false);
        }
        if stake > 500 || payout > 10000 {
            return Err(crate::locale::tr("Недопустимый раунд").into());
        }
        if self.balance < stake {
            return Err(crate::locale::tr("Не хватает изумрудов для ставки").into());
        }
        self.balance = self
            .balance
            .checked_sub(stake)
            .and_then(|v| v.checked_add(payout))
            .ok_or(crate::locale::tr("Переполнение баланса"))?;
        self.earned = self.earned.saturating_add(payout);
        self.record(id.into(), label.into(), payout as i64 - stake as i64);
        Ok(true)
    }
    pub fn daily(&mut self, day: u64) -> Result<(), String> {
        if day <= self.daily_day {
            return Err(crate::locale::tr("Подарок на сегодня уже получен").into());
        }
        self.settle(&format!("daily-{day}"), crate::locale::tr("Ежедневный подарок"), 0, 75)?;
        self.daily_day = day;
        Ok(())
    }
    pub fn effective_style(&self) -> Style {
        let mut s = self.style.clone();
        for slot in 0..6 {
            if !ITEMS
                .iter()
                .any(|i| i.slot == slot && i.value == s.value(slot) && self.owns(i))
            {
                s.set(slot, 0);
            }
        }
        if s.palette > 0 {
            let forms = theme_forms(s.palette);
            for slot in 0..5 {if self.style.theme_overrides & (1<<slot)==0 {s.set(slot,forms[slot as usize]);}}
        }
        s
    }
    pub fn mine(&mut self, id:&str, day:u64, now_ms:u64, roll:u8)->Result<MineOutcome,String>{
        if day < self.mine_day {return Err(crate::locale::tr("Дневной запас восстановится после смены даты").into())}
        if day > self.mine_day {self.mine_day=day;self.mine_daily=0;self.mine_progress=0;}
        if self.mine_daily>=MINE_DAILY_LIMIT {return Err(crate::locale::tr("Дневной запас шахты исчерпан. Возвращайся завтра.").into())}
        if self.mine_last_ms>0 && now_ms.saturating_sub(self.mine_last_ms)<MINE_COOLDOWN_MS {return Err(crate::locale::tr("Дай кирке завершить удар").into())}
        self.mine_last_ms=now_ms;
        self.mine_progress=self.mine_progress.saturating_add(1);
        let required=mine_hits(self.pick_level);
        let reward=if self.mine_progress>=required {
            let amount=(2+u32::from(roll.min(2))+u32::from(self.pick_level.saturating_sub(1).min(4)/2)).min(MINE_DAILY_LIMIT-self.mine_daily);
            self.settle(id,crate::locale::tr("Шахта · расколотая руда"),0,u64::from(amount))?;
            self.mine_daily+=amount;self.mine_progress=0;self.mined+=1;amount
        } else {0};
        Ok(MineOutcome{reward,progress:self.mine_progress,required})
    }
}
pub const MINE_DAILY_LIMIT:u32=150;
pub const MINE_COOLDOWN_MS:u64=700;
pub fn mine_hits(level:u8)->u8 {if level>=3{3}else{4}}
pub fn mine_upgrade_cost(level:u8)->u64 {250*u64::from(level.clamp(1,5)).pow(2)}
#[derive(Debug)]pub struct MineOutcome {pub reward:u32,pub progress:u8,pub required:u8}
pub fn theme_forms(theme:u8)->[u8;5]{match theme{1=>[1,3,1,1,1],2=>[2,3,1,1,2],3=>[2,1,0,2,3],4=>[3,2,2,3,0],5=>[3,0,1,3,3],6=>[0,2,0,3,0],7=>[1,3,0,1,3],8=>[3,1,1,2,0],9=>[0,3,2,3,3],_=>[0;5]}}
impl Style {
    pub fn value(&self, slot: u8) -> u8 {
        match slot {
            0 => self.library,
            1 => self.cards,
            2 => self.menu,
            3 => self.profile,
            4 => self.decor,
            _ => self.palette,
        }
    }
    pub fn set(&mut self, slot: u8, v: u8) {
        match slot {
            0 => self.library = v.min(5),
            1 => self.cards = v.min(3),
            2 => self.menu = v.min(2),
            3 => self.profile = v.min(3),
            4 => self.decor = v.min(3),
            _ => self.palette = v.min(9),
        }
    }
}
pub struct Store {
    pub state: State,
    path: PathBuf,
}
impl Store {
    pub fn load(path: PathBuf) -> io::Result<Self> {
        let state = if path.exists() {
            let bytes = fs::read(&path)?;
            match serde_json::from_slice::<State>(&bytes) {
                Ok(s) if s.version == 1 => s,
                Ok(_) => {
                    return Err(io::Error::other(
                        crate::locale::tr("Версия оформления новее этой версии лаунчера"),
                    ));
                }
                Err(e) => {
                    return Err(io::Error::other(crate::locale::formatted("Не удалось прочитать прогресс; файл сохранён без изменений: {e}", &[], &[("e", format!("{}", e))])));
                }
            }
        } else {
            State::default()
        };
        Ok(Self { state, path })
    }
    pub fn change<T>(
        &mut self,
        f: impl FnOnce(&mut State) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut next = self.state.clone();
        let value = f(&mut next)?;
        crate::core::files::atomic_write(
            &self.path,
            &serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?,
        )
        .map_err(|e| crate::locale::formatted("Не удалось сохранить: {e}", &[], &[("e", format!("{}", e))]))?;
        self.state = next;
        Ok(value)
    }
}
pub fn random(limit: usize) -> usize {
    assert!(limit > 0);
    let limit = limit as u64;
    let cutoff = u64::MAX - u64::MAX % limit;
    loop {
        let bytes = *uuid::Uuid::new_v4().as_bytes();
        let value = u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[9], bytes[10],
        ]);
        if value < cutoff {
            return (value % limit) as usize;
        }
    }
}
pub fn shuffle<T>(items: &mut [T]) {
    for i in (1..items.len()).rev() {
        items.swap(i, random(i + 1));
    }
}
pub fn slot_payout(symbols: [usize; 3], stake: u64) -> u64 {
    if symbols[0] == symbols[1] && symbols[1] == symbols[2] {
        stake
            * match symbols[0] {
                0 => 12,
                1 => 8,
                _ => 5,
            }
    } else if symbols[0] == symbols[1] || symbols[0] == symbols[2] || symbols[1] == symbols[2] {
        stake * 2
    } else {
        0
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn a_purchased_theme_includes_its_forms_without_extra_charges(){let mut s=State::default();s.balance=1000;s.buy("palette-redstone").unwrap();let balance=s.balance;let shelf=ITEMS.iter().find(|i|i.id=="lib-shelf").unwrap();assert!(s.owns(shelf));s.buy("lib-shelf").unwrap();assert_eq!(s.balance,balance);s.equip("lib-shelf").unwrap();assert_eq!(s.effective_style().library,2);}
    #[test]fn a_theme_contains_forms_and_individual_overrides_survive(){let mut s=State::default();s.all_open=true;s.equip("palette-redstone").unwrap();assert_eq!(s.effective_style().library,2);assert_eq!(s.effective_style().profile,2);s.equip("lib-terminal").unwrap();assert_eq!(s.effective_style().library,3);assert_eq!(s.effective_style().profile,2);s.equip("palette-atlas").unwrap();assert_eq!(s.effective_style().library,3);assert_eq!(s.effective_style().profile,3);assert_eq!(s.style.theme_overrides,0);}
    #[test]fn mining_needs_multiple_hits_and_persists_limits(){let mut s=State::default();let balance=s.balance;assert_eq!(s.mine("a",20261112,1000,2).unwrap().reward,0);let encoded=serde_json::to_vec(&s).unwrap();let mut s:State=serde_json::from_slice(&encoded).unwrap();assert!(s.mine("b",20261112,1100,2).is_err());assert_eq!(s.balance,balance);for i in 1..4{s.mine(&format!("hit{i}"),20261112,1000+i*700,2).unwrap();}assert_eq!(s.balance,balance+4);assert_eq!(s.mined,1);assert_eq!(s.mine_progress,0);}
    #[test]fn daily_mining_budget_cannot_be_bypassed_with_upgrades_or_reload(){let mut s=State::default();s.pick_level=5;let start=s.balance;for i in 0..200{s.mine(&format!("ore{i}"),20261112,1000+i*700,2).ok();}assert_eq!(s.balance,start+u64::from(MINE_DAILY_LIMIT));assert_eq!(s.mine_daily,MINE_DAILY_LIMIT);assert!(s.mine("late",20261112,999999,0).is_err());assert!(s.mine("back",20261111,999999,0).is_err());assert!(s.mine("new",20261113,999999,0).is_ok());assert_eq!(s.mine_daily,0);}
    #[test]fn old_style_files_keep_preferences_and_receive_new_effect_default(){let s:Style=serde_json::from_str(r#"{"library":2,"sounds":true,"motion":false}"#).unwrap();assert_eq!(s.library,2);assert!(s.sounds);assert!(!s.motion);assert_eq!(s.effects,2);let mut state=State::default();state.style=s;let encoded=serde_json::to_vec(&state).unwrap();let restored:State=serde_json::from_slice(&encoded).unwrap();assert_eq!(restored.style.effects,2);assert_eq!(restored.balance,150);}
    // The free Sakura and Terminal palettes already grant lib-portals and profile-royal.
    // Use a decoration and a layout that still require separate purchases.
    const PAID_DECOR: &str = "decor-stars";
    const PAID_LAYOUT: &str = "lib-shelf";

    #[test]
    fn free_theme_forms_never_charge_or_create_purchases() {
        let mut s = State::default();
        for id in ["lib-portals", "profile-royal"] {
            s.buy(id).unwrap();
            s.equip(id).unwrap();
        }
        assert_eq!(s.effective_style().library, 1);
        assert_eq!(s.effective_style().profile, 2);
        assert_eq!(s.balance, 150);
        assert!(s.unlocked.is_empty());
        assert!(s.history.is_empty());
    }

    #[test]
    fn rejected_purchase_does_not_charge() {
        let mut s = State::default();
        s.balance = 0;
        assert!(s.buy(PAID_DECOR).is_err());
        assert!(s.unlocked.is_empty());
        assert_eq!(s.balance, 0);
        assert!(s.history.is_empty());
    }
    #[test]
    fn repeated_round_is_idempotent() {
        let mut s = State::default();
        assert!(s.settle("round", "slots", 25, 50).unwrap());
        assert!(!s.settle("round", "slots", 25, 50).unwrap());
        assert_eq!(s.balance, 175);
    }
    #[test]
    fn free_mode_preserves_earned_items() {
        let mut s = State::default();
        s.buy(PAID_DECOR).unwrap();
        s.equip(PAID_DECOR).unwrap();
        assert_eq!(s.balance, 60);
        assert!(s.equip(PAID_LAYOUT).is_err());

        s.all_open = true;
        s.equip(PAID_LAYOUT).unwrap();
        assert_eq!(s.effective_style().library, 2);
        s.all_open = false;
        assert_eq!(s.effective_style().library, 0);
        assert!(s.unlocked.contains(PAID_DECOR));
        assert_eq!(s.effective_style().decor, 2);

        s.hidden = true;
        s.buy(PAID_LAYOUT).unwrap();
        s.equip(PAID_LAYOUT).unwrap();
        assert_eq!(s.balance, 60);
        assert_eq!(s.effective_style().library, 2);
        s.hidden = false;
        assert_eq!(s.effective_style().library, 0);
        assert_eq!(s.effective_style().decor, 2);
        assert!(!s.unlocked.contains(PAID_LAYOUT));
        assert_eq!(s.history.len(), 1);
    }
    #[test]
    fn write_failure_keeps_memory_and_money() {
        let p = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::write(&p, b"blocks parent").unwrap();
        let mut store = Store::load(p.join("studio.json")).unwrap();
        assert!(store.change(|s| s.buy(PAID_DECOR)).is_err());
        assert_eq!(store.state.balance, 150);
        assert!(store.state.unlocked.is_empty());
        fs::remove_file(p).unwrap();
    }
    #[test]
    fn purchase_and_history_survive_restart() {
        let p = std::env::temp_dir()
            .join(uuid::Uuid::new_v4().to_string())
            .join("studio.json");
        let mut store = Store::load(p.clone()).unwrap();
        store.change(|s| s.buy(PAID_DECOR)).unwrap();
        let s = Store::load(p.clone()).unwrap().state;
        assert_eq!(s.balance, 60);
        assert!(s.unlocked.contains(PAID_DECOR));
        assert_eq!(s.history.len(), 1);
        assert_eq!(s.history[0].delta, -90);
        assert_eq!(s.history[0].balance, 60);
        fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }
    #[test]
    fn payouts_and_shuffle() {
        assert_eq!(slot_payout([0, 0, 0], 25), 300);
        assert_eq!(slot_payout([1, 1, 2], 25), 50);
        let mut a = [0, 1, 2, 3, 4, 5];
        shuffle(&mut a);
        a.sort();
        assert_eq!(a, [0, 1, 2, 3, 4, 5]);
        for _ in 0..100 {
            assert!(random(15) < 15);
        }
    }
}
