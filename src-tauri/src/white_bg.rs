//! Turns the white background of an image (e.g. a JPG exported after background removal) into real
//! transparency, on an RGBA buffer in place. Only near-white pixels connected to the image border are
//! removed, so white details inside the character survive; edges get a soft alpha ramp with the white
//! fringe removed. Port of whiteBg.ts (the channel order does not matter to the algorithm).

use std::io::Cursor;
use std::path::Path;

pub struct WhiteBgOptions {
    /// Distance from white below which a pixel becomes fully transparent.
    pub hard: i32,
    /// Distance from white below which a pixel counts as background (soft edge between hard and soft).
    pub soft: i32,
    /// Pure-white pixels an enclosed island needs to count as background (keeps small highlights).
    pub min_island: usize,
}

impl Default for WhiteBgOptions {
    fn default() -> Self {
        WhiteBgOptions { hard: 8, soft: 26, min_island: 300 }
    }
}

fn dist(px: &[u8], i: usize) -> i32 {
    (255 - px[i] as i32).max(255 - px[i + 1] as i32).max(255 - px[i + 2] as i32)
}

/// Returns the number of pixels made fully transparent.
pub fn remove_white_background(px: &mut [u8], w: usize, h: usize, opts: &WhiteBgOptions) -> usize {
    let (lo, hi) = (opts.hard, opts.soft);
    let mut in_bg = vec![false; w * h];
    let mut stack: Vec<usize> = vec![];

    // Flood fill from the border through near-white pixels.
    fn push(p: usize, in_bg: &mut [bool], stack: &mut Vec<usize>, px: &[u8], hi: i32) {
        if !in_bg[p] && dist(px, p * 4) < hi {
            in_bg[p] = true;
            stack.push(p);
        }
    }
    for x in 0..w {
        push(x, &mut in_bg, &mut stack, px, hi);
        push((h - 1) * w + x, &mut in_bg, &mut stack, px, hi);
    }
    for y in 0..h {
        push(y * w, &mut in_bg, &mut stack, px, hi);
        push(y * w + w - 1, &mut in_bg, &mut stack, px, hi);
    }
    while let Some(p) = stack.pop() {
        let (x, y) = (p % w, p / w);
        if x > 0 {
            push(p - 1, &mut in_bg, &mut stack, px, hi);
        }
        if x < w - 1 {
            push(p + 1, &mut in_bg, &mut stack, px, hi);
        }
        if y > 0 {
            push(p - w, &mut in_bg, &mut stack, px, hi);
        }
        if y < h - 1 {
            push(p + w, &mut in_bg, &mut stack, px, hi);
        }
    }

    // Background trapped inside the subject (e.g. between an arm and the body) isn't connected to the
    // border. Treat a near-white island as background only if it holds a big pure-white core.
    let mut seen = vec![false; w * h];
    for start in 0..w * h {
        if in_bg[start] || seen[start] || dist(px, start * 4) >= hi {
            continue;
        }
        let mut island = vec![start];
        seen[start] = true;
        let mut core = 0usize;
        let mut k = 0;
        while k < island.len() {
            let p = island[k];
            k += 1;
            if dist(px, p * 4) <= lo {
                core += 1;
            }
            let (x, y) = (p % w, p / w);
            let around = [
                if x > 0 { Some(p - 1) } else { None },
                if x < w - 1 { Some(p + 1) } else { None },
                if y > 0 { Some(p - w) } else { None },
                if y < h - 1 { Some(p + w) } else { None },
            ];
            for q in around.into_iter().flatten() {
                if !seen[q] && !in_bg[q] && dist(px, q * 4) < hi {
                    seen[q] = true;
                    island.push(q);
                }
            }
        }
        if core >= opts.min_island {
            for p in island {
                in_bg[p] = true;
            }
        }
    }

    let mut cleared = 0;
    for p in 0..w * h {
        if !in_bg[p] {
            continue;
        }
        let i = p * 4;
        let d = dist(px, i);
        let a = if d <= lo { 0.0 } else { (d - lo) as f64 / (hi - lo) as f64 };
        if a == 0.0 {
            cleared += 1;
        }
        // Un-blend from white so semi-transparent edge pixels don't keep a light halo.
        for c in 0..3 {
            px[i + c] = if a > 0.0 { ((px[i + c] as f64 - 255.0 * (1.0 - a)) / a).round().clamp(0.0, 255.0) as u8 } else { 0 };
        }
        px[i + 3] = (a * 255.0).round() as u8;
    }
    cleared
}

/// True when most of the image border is opaque near-white, i.e. the image has no real transparency.
pub fn has_white_border(px: &[u8], w: usize, h: usize) -> bool {
    if w < 2 || h < 2 {
        return false;
    }
    let (mut white, mut total) = (0usize, 0usize);
    let mut check = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        total += 1;
        if px[i + 3] > 250 && dist(px, i) < 26 {
            white += 1;
        }
    };
    for x in 0..w {
        check(x, 0);
        check(x, h - 1);
    }
    for y in 1..h - 1 {
        check(0, y);
        check(w - 1, y);
    }
    white as f64 / total as f64 > 0.9
}

/// Decodes a PNG/JPEG file to RGBA; None when the image cannot be read.
fn load_rgba(path: &Path) -> Option<image::RgbaImage> {
    image::open(path).ok().map(|i| i.to_rgba8())
}

pub fn file_has_white_bg(path: &Path) -> bool {
    load_rgba(path).map_or(false, |img| has_white_border(img.as_raw(), img.width() as usize, img.height() as usize))
}

/// PNG bytes of the image with its white background removed.
pub fn file_without_white_bg(path: &Path) -> Option<Vec<u8>> {
    let mut img = load_rgba(path)?;
    let (w, h) = (img.width() as usize, img.height() as usize);
    remove_white_background(&mut img, w, h, &WhiteBgOptions::default());
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40x40 white canvas with a 10x10 red square in the middle.
    fn canvas() -> Vec<u8> {
        let mut px = vec![255u8; 40 * 40 * 4];
        for y in 15..25 {
            for x in 15..25 {
                let i = (y * 40 + x) * 4;
                px[i..i + 4].copy_from_slice(&[200, 20, 20, 255]);
            }
        }
        px
    }

    #[test]
    fn border_white_becomes_transparent_subject_stays() {
        let mut px = canvas();
        assert!(has_white_border(&px, 40, 40));
        let cleared = remove_white_background(&mut px, 40, 40, &WhiteBgOptions::default());
        assert_eq!(cleared, 40 * 40 - 100);
        assert_eq!(px[3], 0);
        let mid = (20 * 40 + 20) * 4;
        assert_eq!(&px[mid..mid + 4], &[200, 20, 20, 255]);
        assert!(!has_white_border(&px, 40, 40));
    }

    #[test]
    fn small_enclosed_white_details_survive() {
        let mut px = canvas();
        let i = (20 * 40 + 20) * 4;
        px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]); // a highlight inside the subject
        remove_white_background(&mut px, 40, 40, &WhiteBgOptions::default());
        assert_eq!(px[i + 3], 255);
    }

    #[test]
    fn transparent_or_tiny_images_are_not_white_bordered() {
        assert!(!has_white_border(&vec![0u8; 16], 2, 2));
        assert!(!has_white_border(&[255; 4], 1, 1));
    }
}
