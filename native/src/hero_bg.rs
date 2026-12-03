//! The picture behind the picker's hero card (the character in use), one per look:
//! - Mặc định: yellow and blue waves with stars, on white;
//! - Giáng sinh: a tree on the left, a snowy house on the right.
//! Christmas also has a picture for the whole window's page (`page`): snowflakes and "Merry Christmas" on red.
//! It ships at 1400 px: scaled down (sharp) for windows at 100% scaling, and quick to rebuild while resizing.
//! Shipped inside the exe (20–30 KB each), decoded once, scaled to cover the card and kept until the card
//! changes size or the look changes.
//!
//! A soft wash sits on top, as in the CSS version of Claude Buddy V2: a glow behind the character and a band
//! behind the text on the right, so names and buttons read over the picture.

use std::cell::RefCell;
use std::rc::Rc;
use tiny_skia::{IntSize, Pixmap};

static DEFAULT_JPG: &[u8] = include_bytes!("../assets/themes/default/background.jpg");
static CHRISTMAS_JPG: &[u8] = include_bytes!("../assets/themes/christmas/background.jpg");
/// Christmas (light): snowflakes and "Merry Christmas" on red, behind the whole character window.
static CHRISTMAS_PAGE_JPG: &[u8] = include_bytes!("../assets/themes/christmas/page.jpg");

/// How one look's picture is placed and washed.
struct Look {
    jpg: &'static [u8],
    /// 0 = top of the picture kept, 1 = bottom kept, when the card cuts some off.
    anchor_y: f32,
    /// Colour of the wash (RGB).
    wash: (f32, f32, f32),
    glow: f32,
    band: f32,
}

const DEFAULT: Look = Look { jpg: DEFAULT_JPG, anchor_y: 0.5, wash: (255.0, 253.0, 240.0), glow: 0.0, band: 0.45 };
const CHRISTMAS: Look = Look { jpg: CHRISTMAS_JPG, anchor_y: 0.75, wash: (255.0, 253.0, 247.0), glow: 0.5, band: 0.55 };

const CHRISTMAS_PAGE: Look = Look { jpg: CHRISTMAS_PAGE_JPG, anchor_y: 0.5, wash: (0.0, 0.0, 0.0), glow: 0.0, band: 0.0 };

thread_local! {
    static CACHE: RefCell<Option<(bool, u32, u32, Rc<Pixmap>)>> = const { RefCell::new(None) };
    static PAGE_CACHE: RefCell<Option<(u32, u32, Rc<Pixmap>)>> = const { RefCell::new(None) };
}

/// The picture behind the whole character window at `w` x `h` physical pixels, when the look has one:
/// Christmas in Windows' light mode. Other looks fill the page with a plain colour.
pub fn page(w: u32, h: u32) -> Option<Rc<Pixmap>> {
    if !crate::theme::christmas() || crate::theme::is_dark() {
        return None;
    }
    page_at(w, h)
}

fn page_at(w: u32, h: u32) -> Option<Rc<Pixmap>> {
    if w == 0 || h == 0 {
        return None;
    }
    let hit = PAGE_CACHE.with(|c| c.borrow().as_ref().filter(|(cw, ch, _)| (*cw, *ch) == (w, h)).map(|(_, _, p)| p.clone()));
    if hit.is_some() {
        return hit;
    }
    let pix = Rc::new(build(&CHRISTMAS_PAGE, w, h)?);
    PAGE_CACHE.with(|c| *c.borrow_mut() = Some((w, h, pix.clone())));
    Some(pix)
}

/// The current look's picture at `w` x `h` physical pixels, in this app's swapped BGRA order (see `render`).
pub fn hero(w: u32, h: u32) -> Option<Rc<Pixmap>> {
    hero_for(crate::theme::christmas(), w, h)
}

fn hero_for(christmas: bool, w: u32, h: u32) -> Option<Rc<Pixmap>> {
    if w == 0 || h == 0 {
        return None;
    }
    let hit = CACHE.with(|c| c.borrow().as_ref().filter(|(x, cw, ch, _)| (*x, *cw, *ch) == (christmas, w, h)).map(|(_, _, _, p)| p.clone()));
    if hit.is_some() {
        return hit;
    }
    let pix = Rc::new(build(if christmas { &CHRISTMAS } else { &DEFAULT }, w, h)?);
    CACHE.with(|c| *c.borrow_mut() = Some((christmas, w, h, pix.clone())));
    Some(pix)
}

fn build(look: &Look, w: u32, h: u32) -> Option<Pixmap> {
    let img = image::load_from_memory_with_format(look.jpg, image::ImageFormat::Jpeg).ok()?.to_rgba8();
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    let s = (w as f32 / iw).max(h as f32 / ih);
    let (rw, rh) = ((iw * s).ceil() as u32, (ih * s).ceil() as u32);
    let scaled = image::imageops::resize(&img, rw.max(w), rh.max(h), image::imageops::FilterType::Triangle);
    let ox = (scaled.width() - w) / 2;
    let oy = ((scaled.height() - h) as f32 * look.anchor_y) as u32;
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    let (gx, gy) = (w as f32 * 0.26, h as f32 * 0.52);
    let (grx, gry) = (w as f32 * 0.24, h as f32 * 0.55);
    let (cr, cg, cb) = look.wash;
    for y in 0..h {
        for x in 0..w {
            let p = scaled.get_pixel(x + ox, y + oy).0;
            let (mut r, mut g, mut b) = (p[0] as f32, p[1] as f32, p[2] as f32);
            // Glow behind the character.
            let d = (((x as f32 - gx) / grx).powi(2) + ((y as f32 - gy) / gry).powi(2)).sqrt();
            let glow = look.glow * (1.0 - d).clamp(0.0, 1.0);
            // Band behind the text: from 45% across, full by 62%, easing off after 88%.
            let t = x as f32 / w as f32;
            let band = look.band * if t < 0.45 { 0.0 } else if t < 0.62 { (t - 0.45) / 0.17 } else if t < 0.88 { 1.0 } else { (1.0 - t) / 0.12 };
            for a in [glow, band] {
                r += (cr - r) * a;
                g += (cg - g) * a;
                b += (cb - b) * a;
            }
            data.extend_from_slice(&[b.round() as u8, g.round() as u8, r.round() as u8, 255]);
        }
    }
    Pixmap::from_vec(data, IntSize::from_wh(w, h)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_pictures_cover_any_card_size_and_are_cached() {
        for christmas in [false, true] {
            for (w, h) in [(860, 300), (300, 860), (1, 1), (1720, 600)] {
                let p = hero_for(christmas, w, h).expect("the picture decodes");
                assert_eq!((p.width(), p.height()), (w, h));
                assert!(p.data().chunks_exact(4).all(|px| px[3] == 255), "opaque everywhere");
            }
            let a = hero_for(christmas, 860, 300).unwrap();
            let b = hero_for(christmas, 860, 300).unwrap();
            assert!(Rc::ptr_eq(&a, &b));
        }
        // Switching the look gives the other picture, not the cached one.
        let d = hero_for(false, 400, 200).unwrap();
        let x = hero_for(true, 400, 200).unwrap();
        assert_ne!(d.data(), x.data());
    }

    #[test]
    fn the_christmas_page_picture_covers_wide_windows() {
        for (w, h) in [(1086, 820), (2172, 1640), (400, 1200), (1, 1)] {
            let p = page_at(w, h).expect("the picture decodes");
            assert_eq!((p.width(), p.height()), (w, h));
            assert!(p.data().chunks_exact(4).all(|px| px[3] == 255), "opaque everywhere");
        }
        assert!(Rc::ptr_eq(&page_at(1086, 820).unwrap(), &page_at(1086, 820).unwrap()));
    }
}
