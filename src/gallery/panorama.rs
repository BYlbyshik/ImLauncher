//! Library thumbnails and full-size hero images share the same assignment.
//! Full images never enter the per-instance models or block the UI thread.
use super::{bounded_image, cover_path, load_cover};
use crate::{InstanceCard, MainWindow, core::paths::AppPaths, instance_view::Requests};
use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer};
use std::{
    cell::OnceCell, collections::VecDeque, fs, path::PathBuf, sync::mpsc, thread, time::SystemTime,
};

const FULL_IMAGE_LIMIT: usize = 3;
const ART: [(&[u8], &[u8]); 8] = [
    (
        include_bytes!("../../assets/panorama/01.jpg"),
        include_bytes!("../../assets/panorama/01-thumb.jpg"),
    ),
    (
        include_bytes!("../../assets/panorama/02.jpg"),
        include_bytes!("../../assets/panorama/02-thumb.jpg"),
    ),
    (
        include_bytes!("../../assets/panorama/03.jpg"),
        include_bytes!("../../assets/panorama/03-thumb.jpg"),
    ),
    (
        include_bytes!("../../assets/panorama/04.jpg"),
        include_bytes!("../../assets/panorama/04-thumb.jpg"),
    ),
    (
        include_bytes!("../../assets/panorama/05.jpg"),
        include_bytes!("../../assets/panorama/05-thumb.jpg"),
    ),
    (
        include_bytes!("../../assets/panorama/06.jpg"),
        include_bytes!("../../assets/panorama/06-thumb.jpg"),
    ),
    (
        include_bytes!("../../assets/panorama/07.jpg"),
        include_bytes!("../../assets/panorama/07-thumb.jpg"),
    ),
    (
        include_bytes!("../../assets/panorama/08.jpg"),
        include_bytes!("../../assets/panorama/08-thumb.jpg"),
    ),
];

thread_local! {
    static THUMBS: [OnceCell<Image>; ART.len()] = const { [const { OnceCell::new() }; ART.len()] };
}

fn thumbnail(index: usize) -> Image {
    THUMBS.with(|images| {
        images[index]
            .get_or_init(|| Image::load_from_data(ART[index].1, Some("jpg")).unwrap_or_default())
            .clone()
    })
}

fn builtin_slot(cover: &Image) -> Option<usize> {
    // Slint Image clones share their underlying pixel buffer. This also keeps
    // the selection correct when the filtered view contains only one card.
    THUMBS.with(|images| images.iter().position(|cell| cell.get() == Some(cover)))
}

fn preferred_slot(card: &InstanceCard) -> Option<usize> {
    match card.title.trim().to_ascii_lowercase().as_str() {
        "imcraft" => Some(0),
        "perfectworld" | "perfect world" => Some(1),
        "imfront2" | "imfront 2" => Some(2),
        "axiom world" | "axiom_world" => Some(3),
        "warfrog" => Some(4),
        _ => None,
    }
}

/// Assign covers once, before applying search or loader filters. Reserve
/// named scenes first and resolve collisions in consecutive groups of eight.
pub fn prepare_covers(paths: &AppPaths, cards: &mut [InstanceCard]) {
    let mut missing = Vec::new();
    for card in cards {
        if card.cover.size().width == 0 {
            card.cover = load_cover(paths, &card.id);
        }
        if card.cover.size().width == 0 {
            missing.push(card);
        }
    }
    for group in missing.chunks_mut(ART.len()) {
        // Sort temporary references only. Never change the user's library order.
        group.sort_by_key(|card| preferred_slot(card).is_none());
        let mut used = [false; ART.len()];
        for card in group {
            let start = preferred_slot(card).unwrap_or_else(|| {
                // A fixed hash keeps a build's preferred scene stable across
                // restarts, renames and unrelated changes to the library.
                let hash = card
                    .id
                    .bytes()
                    .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b.into()));
                hash as usize % ART.len()
            });
            let mut slot = start;
            while used[slot] {
                slot = (slot + 1) % ART.len();
            }
            used[slot] = true;
            card.cover = thumbnail(slot);
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Source {
    Builtin(usize),
    Custom(PathBuf, u64, SystemTime),
}

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

impl Source {
    fn for_cover(path: PathBuf) -> Option<Self> {
        let metadata = fs::metadata(&path).ok()?;
        Some(Self::Custom(
            path,
            metadata.len(),
            metadata.modified().ok()?,
        ))
    }

    fn decode(&self) -> Option<Pixels> {
        let mut image = match self {
            Self::Builtin(index) => {
                image::load_from_memory_with_format(ART[*index].0, image::ImageFormat::Jpeg).ok()?
            }
            Self::Custom(path, ..) => bounded_image(path).ok()?,
        };
        if image.width() > 1920 || image.height() > 1200 {
            image = image.thumbnail(1920, 1200);
        }
        let rgba = image.into_rgba8();
        Some(Pixels::clone_from_slice(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
        ))
    }
}

#[derive(Default)]
struct Cache(VecDeque<(Source, Pixels)>);
impl Cache {
    fn load(&mut self, source: Source) -> Option<Pixels> {
        let pixels = match self.0.iter().position(|(key, _)| *key == source) {
            Some(i) => self.0.remove(i)?.1,
            None => source.decode()?,
        };
        self.0.push_front((source, pixels.clone()));
        self.0.truncate(FULL_IMAGE_LIMIT);
        Some(pixels)
    }
}

struct Job {
    ticket: u64,
    id: String,
    builtin: Option<usize>,
}

pub(super) fn register(ui: &MainWindow, paths: AppPaths) {
    // A single decoder bounds peak memory even if the user rapidly switches
    // cards. The sender is dropped with the window, stopping the worker.
    let (tx, rx) = mpsc::channel::<Job>();
    let requests = Requests::default();
    let worker_requests = requests.clone();
    let weak = ui.as_weak();
    thread::spawn(move || {
        let mut cache = Cache::default();
        while let Ok(job) = rx.recv() {
            let Job {
                ticket,
                id,
                builtin,
            } = rx.try_iter().last().unwrap_or(job);
            if !worker_requests.current(ticket) {
                continue;
            }
            let source = match builtin {
                Some(index) => Some(Source::Builtin(index)),
                None => Source::for_cover(cover_path(&paths, &id)),
            };
            let pixels = source.and_then(|source| cache.load(source));
            if !worker_requests.current(ticket) {
                continue;
            }
            let weak = weak.clone();
            let current = worker_requests.clone();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = weak.upgrade() else { return };
                if !current.current(ticket) || ui.get_panorama_id().as_str() != id {
                    return;
                }
                let image = pixels.map(Image::from_rgba8).unwrap_or_else(|| {
                    ui.get_library_all_items()
                        .iter()
                        .find(|row| row.id.as_str() == id)
                        .map(|row| row.cover)
                        .unwrap_or_else(|| thumbnail(0))
                });
                ui.set_panorama_image(image);
                ui.set_panorama_image_id(id.into());
            });
        }
    });
    let weak = ui.as_weak();
    ui.on_request_panorama(move |id| {
        let Some(ui) = weak.upgrade() else { return };
        let builtin = if id.is_empty() {
            Some(0)
        } else {
            let Some(card) = ui.get_library_all_items().iter().find(|row| row.id == id) else {
                return;
            };
            builtin_slot(&card.cover).or_else(|| {
                (uuid::Uuid::parse_str(&id).is_err() || card.cover.size().width == 0).then_some(0)
            })
        };
        let _ = tx.send(Job {
            ticket: requests.next(),
            id: id.to_string(),
            builtin,
        });
    });
    ui.invoke_request_panorama(ui.get_panorama_id());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(index: u128, title: &str) -> InstanceCard {
        InstanceCard {
            id: uuid::Uuid::from_u128(index).to_string().into(),
            title: title.into(),
            ..Default::default()
        }
    }

    #[test]
    fn library_defaults_are_unique_in_rounds_and_survive_filtering() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(temp.path().into());
        let mut cards = vec![
            card(1, "Axiom World"),
            card(2, "ImCraft"),
            card(3, "ImFront2"),
            card(4, "PerfectWorld"),
        ];
        cards.extend((5..=24).map(|id| card(id, "Other")));
        let mut second_pass = cards.clone();
        prepare_covers(&paths, &mut cards);
        prepare_covers(&paths, &mut second_pass);
        let slots = |rows: &[InstanceCard]| {
            rows.iter()
                .map(|row| builtin_slot(&row.cover).unwrap())
                .collect::<Vec<_>>()
        };
        let first = slots(&cards);
        assert_eq!(&first[..4], &[3, 0, 2, 1]);
        assert_eq!(first, slots(&second_pass));
        for group in first.chunks(ART.len()) {
            let mut sorted = group.to_vec();
            sorted.sort();
            assert_eq!(sorted, (0..ART.len()).collect::<Vec<_>>());
        }
        let filtered = [cards[5].clone(), cards[1].clone()];
        assert_eq!(slots(&filtered), [first[5], first[1]]);
        for row in cards {
            assert!(row.cover.size().width > 0);
            assert!(!cover_path(&paths, &row.id).exists());
        }
    }

    #[test]
    fn own_cover_takes_priority_and_does_not_consume_a_scene() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::at(temp.path().into());
        let mut cards = vec![
            card(1, "ImCraft"),
            card(2, "ImCraft"),
            card(3, "Other"),
            card(4, "Other"),
            card(5, "Other"),
        ];
        cards.extend((6..=9).map(|id| card(id, "Other")));
        let path = cover_path(&paths, &cards[0].id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbaImage::new(72, 120).save(&path).unwrap();
        prepare_covers(&paths, &mut cards);
        assert_eq!(builtin_slot(&cards[0].cover), None);
        assert_eq!(builtin_slot(&cards[1].cover), Some(0));
        let slots = cards[1..]
            .iter()
            .map(|c| builtin_slot(&c.cover).unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(slots.len(), ART.len());
        let source = Source::for_cover(path.clone()).unwrap();
        let mut cache = Cache::default();
        let custom = cache.load(source.clone()).unwrap();
        assert_eq!((custom.width(), custom.height()), (72, 120));
        image::RgbaImage::new(160, 90).save(&path).unwrap();
        let updated = Source::for_cover(path).unwrap();
        assert_ne!(source, updated);
        assert_eq!(cache.load(updated).unwrap().width(), 160);
    }

    #[test]
    fn full_size_assets_decode_and_cache_is_bounded() {
        let mut cache = Cache::default();
        for index in 0..ART.len() {
            let pixels = cache.load(Source::Builtin(index)).unwrap();
            assert!(pixels.width() > thumbnail(index).size().width);
            assert!(pixels.width() > pixels.height());
        }
        let near = cache.load(Source::Builtin(ART.len() - 2)).unwrap();
        let pixels = cache.load(Source::Builtin(ART.len() - 2)).unwrap();
        assert_eq!(near.as_slice().as_ptr(), pixels.as_slice().as_ptr());
        assert_eq!(cache.0.len(), FULL_IMAGE_LIMIT);
        assert_eq!(
            cache.0.front().unwrap().1.as_slice().as_ptr(),
            pixels.as_slice().as_ptr()
        );
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("custom.png");
        image::RgbaImage::new(64, 32).save(&path).unwrap();
        cache.load(Source::for_cover(path).unwrap()).unwrap();
        assert_eq!(cache.0.len(), FULL_IMAGE_LIMIT);
        assert!(
            !cache
                .0
                .iter()
                .any(|(s, _)| *s == Source::Builtin(ART.len() - 3))
        );
    }
}
