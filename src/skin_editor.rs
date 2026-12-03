//! Pixel document, stroke-level undo and face-aware mirroring for Minecraft UVs.
use image::{Rgba, RgbaImage};
use std::collections::VecDeque;
#[derive(Clone)]
pub struct Document {
    pub pixels: RgbaImage,
    pub slim: bool,
    undo: VecDeque<RgbaImage>,
    redo: Vec<RgbaImage>,
    stroke: Option<RgbaImage>,
    last: Option<(u32, u32)>,
    pub revision: u64,
    clipboard: Option<RgbaImage>,
    region: (u32, u32, u32, u32),
}
impl Default for Document {
    fn default() -> Self {
        Self {
            pixels: template(),
            slim: false,
            undo: VecDeque::new(),
            redo: vec![],
            stroke: None,
            last: None,
            revision: 0,
            clipboard: None,
            region: (0, 0, 64, 64),
        }
    }
}
fn template() -> RgbaImage {
    let mut img = RgbaImage::new(64, 64);
    for y in 0..64 {
        for x in 0..64 {
            if base_pixel(x, y) {
                let noise = ((x * 7 + y * 13) % 7) as u8;
                let c = if y < 16 {
                    [174 + noise, 121 + noise, 91 + noise, 255]
                } else if x < 16 || (y >= 48 && x < 32) {
                    [43 + noise, 56 + noise, 79 + noise, 255]
                } else if x >= 40 || (y >= 48 && x >= 32) {
                    [174 + noise, 121 + noise, 91 + noise, 255]
                } else {
                    [51 + noise, 109 + noise, 125 + noise, 255]
                };
                img.put_pixel(x, y, Rgba(c));
            }
        }
    }
    for y in 0..16 {
        for x in 0..32 {
            if y < 8 || y == 8 || x < 8 || x >= 24 {
                img.put_pixel(x, y, Rgba([43, 35, 35, 255]));
            }
        }
    }
    for (x, y, c) in [
        (9, 11, [235, 239, 240, 255]),
        (10, 11, [53, 91, 104, 255]),
        (13, 11, [53, 91, 104, 255]),
        (14, 11, [235, 239, 240, 255]),
        (11, 13, [127, 81, 63, 255]),
        (12, 13, [127, 81, 63, 255]),
        (11, 14, [71, 47, 43, 255]),
        (12, 14, [71, 47, 43, 255]),
    ] {
        img.put_pixel(x, y, Rgba(c));
    }
    for y in 20..32 {
        img.put_pixel(23, y, Rgba([66, 134, 144, 255]));
        img.put_pixel(24, y, Rgba([66, 134, 144, 255]));
    }
    img
}
pub fn base_pixel(x: u32, y: u32) -> bool {
    (y < 16 && x < 32)
        || (16..32).contains(&y) && x < 56
        || (48..64).contains(&y) && (16..48).contains(&x)
}
fn outer_pixel(x: u32, y: u32) -> bool {
    (y < 16 && x >= 32) || (32..48).contains(&y) || (y >= 48 && (x < 16 || x >= 48))
}
impl Document {
    pub fn replace(&mut self, pixels: RgbaImage) -> Result<(), String> {
        if pixels.dimensions() != (64, 64) {
            return Err(crate::locale::tr("Редактор принимает нормализованный скин 64×64").into());
        }
        self.begin();
        self.pixels = pixels;
        self.end();
        Ok(())
    }
    pub fn begin(&mut self) {
        if self.stroke.is_none() {
            self.stroke = Some(self.pixels.clone());
            self.last = None
        }
    }
    pub fn end(&mut self) {
        if let Some(old) = self.stroke.take() {
            if old != self.pixels {
                self.undo.push_back(old);
                while self.undo.len() > 64 {
                    self.undo.pop_front();
                }
                self.redo.clear();
                self.revision += 1;
            }
        }
        self.last = None;
    }
    pub fn undo(&mut self) {
        self.end();
        if let Some(old) = self.undo.pop_back() {
            self.redo.push(std::mem::replace(&mut self.pixels, old));
            self.revision += 1;
        }
    }
    pub fn redo(&mut self) {
        self.end();
        if let Some(next) = self.redo.pop() {
            self.undo
                .push_back(std::mem::replace(&mut self.pixels, next));
            self.revision += 1;
        }
    }
    pub fn paint(
        &mut self,
        x: u32,
        y: u32,
        color: Rgba<u8>,
        tool: u8,
        size: u32,
        layer: u8,
        mirror: bool,
    ) {
        if x >= 64 || y >= 64 {
            return;
        }
        self.begin();
        if tool == 2 {
            self.fill(x, y, color, layer);
            return;
        }
        let previous = self.last.unwrap_or((x, y));
        let dx = x as i32 - previous.0 as i32;
        let dy = y as i32 - previous.1 as i32;
        let steps = dx.abs().max(dy.abs()).max(1);
        for t in 0..=steps {
            let px = previous.0 as i32 + dx * t / steps;
            let py = previous.1 as i32 + dy * t / steps;
            let radius = size.clamp(1, 8) as i32;
            for oy in 0..radius {
                for ox in 0..radius {
                    let sx = px + ox - radius / 2;
                    let sy = py + oy - radius / 2;
                    if (0..64).contains(&sx) && (0..64).contains(&sy) {
                        self.put(
                            sx as u32,
                            sy as u32,
                            if tool == 1 { Rgba([0, 0, 0, 0]) } else { color },
                            layer,
                        );
                        if mirror {
                            if let Some(mx) = mirror_face(sx as u32, sy as u32, self.slim) {
                                self.put(
                                    mx,
                                    sy as u32,
                                    if tool == 1 { Rgba([0, 0, 0, 0]) } else { color },
                                    layer,
                                );
                            }
                        }
                    }
                }
            }
        }
        self.last = Some((x, y));
    }
    fn allowed(x: u32, y: u32, layer: u8) -> bool {
        match layer {
            1 => base_pixel(x, y),
            2 => outer_pixel(x, y),
            _ => true,
        }
    }
    pub fn surface_region(&mut self, rect:(u32,u32,u32,u32)){if self.region!=rect{self.last=None;}self.region=rect;}
    pub fn break_line(&mut self){self.last=None;}
    pub fn set_region(&mut self, part: i32) {
        self.region = part_rect(part, self.slim);
    }
    fn within(&self, x: u32, y: u32) -> bool {
        let (rx, ry, w, h) = self.region;
        x >= rx && x < rx + w && y >= ry && y < ry + h
    }
    fn put(&mut self, x: u32, y: u32, mut color: Rgba<u8>, layer: u8) {
        if self.within(x, y) && Self::allowed(x, y, layer) {
            if base_pixel(x, y) && color[3] < 255 {
                color[3] = 255;
            }
            self.pixels.put_pixel(x, y, color);
        }
    }
    fn fill(&mut self, x: u32, y: u32, color: Rgba<u8>, layer: u8) {
        if !Self::allowed(x, y, layer) {
            return;
        }
        let target = *self.pixels.get_pixel(x, y);
        let mut seen = [false; 4096];
        let mut q = vec![(x, y)];
        while let Some((x, y)) = q.pop() {
            let i = (y * 64 + x) as usize;
            if seen[i] {
                continue;
            }
            seen[i] = true;
            if *self.pixels.get_pixel(x, y) != target
                || !Self::allowed(x, y, layer)
                || !self.within(x, y)
            {
                continue;
            }
            self.put(x, y, color, layer);
            if x > 0 {
                q.push((x - 1, y))
            }
            if x < 63 {
                q.push((x + 1, y))
            }
            if y > 0 {
                q.push((x, y - 1))
            }
            if y < 63 {
                q.push((x, y + 1))
            }
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn transform(&mut self, part: i32, command: &str) -> Result<(), String> {
        self.set_region(part);
        let (x, y, w, h) = part_rect(part, self.slim);
        let source = image::imageops::crop_imm(&self.pixels, x, y, w, h).to_image();
        if command == "copy" {
            self.clipboard = Some(source);
            return Ok(());
        }
        let next = match command {
            "paste" => self.clipboard.clone().ok_or(crate::locale::tr("Сначала скопируй область"))?,
            "flip-h" => image::imageops::flip_horizontal(&source),
            "flip-v" => image::imageops::flip_vertical(&source),
            "rotate" => image::imageops::rotate90(&source),
            _ => return Err(crate::locale::tr("Неизвестная операция").into()),
        };
        if next.dimensions() != (w, h) {
            return Err(
                crate::locale::tr("Размер области не совпадает. Для поворота выбери квадратную грань.").into(),
            );
        }
        self.begin();
        for py in 0..h {
            for px in 0..w {
                self.put(x + px, y + py, *next.get_pixel(px, py), 0);
            }
        }
        self.end();
        Ok(())
    }
    pub fn png(&self) -> Result<Vec<u8>, String> {
        let mut bytes = vec![];
        image::DynamicImage::ImageRgba8(self.pixels.clone())
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }
}
// Mirror within each UV face, rather than flipping unrelated parts of the atlas.
fn mirror_face(x: u32, y: u32, slim: bool) -> Option<u32> {
    let arm = if slim { 3 } else { 4 };
    for (bx, by, w, h, d) in [
        (0, 0, 8, 8, 8),
        (32, 0, 8, 8, 8),
        (0, 16, 4, 12, 4),
        (16, 16, 8, 12, 4),
        (40, 16, arm, 12, 4),
        (0, 32, 4, 12, 4),
        (16, 32, 8, 12, 4),
        (40, 32, arm, 12, 4),
        (0, 48, 4, 12, 4),
        (16, 48, 4, 12, 4),
        (32, 48, arm, 12, 4),
        (48, 48, arm, 12, 4),
    ] {
        for (rx, ry, rw, rh) in [
            (bx + d, by, w, d),
            (bx + d + w, by, w, d),
            (bx, by + d, d, h),
            (bx + d, by + d, w, h),
            (bx + d + w, by + d, d, h),
            (bx + 2 * d + w, by + d, w, h),
        ] {
            if x >= rx && x < rx + rw && y >= ry && y < ry + rh {
                return Some(rx + rw - 1 - (x - rx));
            }
        }
    }
    None
}
pub fn part_rect(part: i32, slim: bool) -> (u32, u32, u32, u32) {
    let arm = if slim { 3 } else { 4 };
    match part {
        1 => (0, 0, 32, 16),
        2 => (32, 0, 32, 16),
        3 => (8, 8, 8, 8),
        4 => (20, 20, 8, 12),
        5 => (44, 20, arm, 12),
        6 => (20, 52, 4, 12),
        7 => (36, 52, arm, 12),
        8 => (4, 20, 4, 12),
        9 => (20, 36, 8, 12),
        10 => (40, 8, 8, 8),
        _ => (0, 0, 64, 64),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn a_surface_stroke_does_not_bridge_unrelated_uv_faces(){let mut d=Document::default();let before=d.pixels.clone();d.surface_region((8,8,8,8));d.paint(15,10,Rgba([240,10,20,255]),0,1,1,false);d.surface_region((24,8,8,8));d.paint(24,10,Rgba([240,10,20,255]),0,1,1,false);d.end();for x in 16..24{assert_eq!(d.pixels.get_pixel(x,10),before.get_pixel(x,10));}assert_ne!(d.pixels.get_pixel(15,10),before.get_pixel(15,10));d.undo();assert_eq!(d.pixels,before);}
    #[test]
    fn zoomed_face_limits_fill_and_brush() {
        let mut d = Document::default();
        let outside = *d.pixels.get_pixel(7, 8);
        d.set_region(3);
        d.paint(8, 8, Rgba([1, 2, 3, 255]), 0, 8, 0, false);
        d.end();
        assert_eq!(*d.pixels.get_pixel(7, 8), outside);
        d.paint(9, 9, Rgba([8, 9, 10, 255]), 2, 1, 0, false);
        d.end();
        assert_eq!(*d.pixels.get_pixel(7, 8), outside);
    }
    #[test]
    fn copying_a_face_and_transforming_it_is_reversible() {
        let mut d = Document::default();
        let old = d.pixels.clone();
        d.transform(3, "copy").unwrap();
        d.transform(3, "flip-h").unwrap();
        assert_eq!(*d.pixels.get_pixel(8, 8), *old.get_pixel(15, 8));
        d.undo();
        assert_eq!(d.pixels, old);
        assert!(d.transform(4, "paste").is_err());
        d.transform(10, "paste").unwrap();
        assert_eq!(*d.pixels.get_pixel(40, 8), *old.get_pixel(8, 8));
    }
    #[test]
    fn undo_groups_a_drag_and_redo_is_invalidated() {
        let mut d = Document::default();
        let original = d.pixels.clone();
        d.paint(8, 8, Rgba([1, 2, 3, 255]), 0, 1, 0, false);
        d.paint(15, 8, Rgba([1, 2, 3, 255]), 0, 1, 0, false);
        d.end();
        assert_ne!(d.pixels, original);
        d.undo();
        assert_eq!(d.pixels, original);
        d.redo();
        assert_eq!(*d.pixels.get_pixel(12, 8), Rgba([1, 2, 3, 255]));
        d.paint(9, 9, Rgba([3, 2, 1, 255]), 0, 1, 0, false);
        d.end();
        assert!(!d.can_redo());
    }
    #[test]
    fn layer_lock_and_base_opacity() {
        let mut d = Document::default();
        let old = *d.pixels.get_pixel(8, 8);
        d.paint(8, 8, Rgba([1, 2, 3, 255]), 0, 1, 2, false);
        d.end();
        assert_eq!(*d.pixels.get_pixel(8, 8), old);
        d.paint(40, 8, Rgba([1, 2, 3, 255]), 0, 1, 2, false);
        d.end();
        d.paint(40, 8, Rgba([0, 0, 0, 0]), 1, 1, 2, false);
        d.end();
        assert_eq!(d.pixels.get_pixel(40, 8)[3], 0);
        d.paint(8, 8, Rgba([0, 0, 0, 0]), 1, 1, 1, false);
        d.end();
        assert_eq!(d.pixels.get_pixel(8, 8)[3], 255);
    }
    #[test]
    fn mirror_stays_on_face_and_fill_is_bounded() {
        assert_eq!(mirror_face(8, 8, false), Some(15));
        let mut d = Document::default();
        d.paint(8, 8, Rgba([1, 2, 3, 255]), 0, 1, 1, true);
        d.end();
        assert_eq!(d.pixels.get_pixel(15, 8), d.pixels.get_pixel(8, 8));
        d.paint(40, 8, Rgba([2, 3, 4, 255]), 2, 1, 2, false);
        d.end();
        assert_eq!(d.pixels.get_pixel(8, 8)[0], 1);
        assert!(!d.png().unwrap().is_empty());
    }
}
