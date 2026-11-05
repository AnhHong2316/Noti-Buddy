//! Media kind sniffed from magic bytes (file extensions are not trusted); port of mediaKind.ts.
//! - video: WebM / MP4
//! - animated: GIF with more than one frame, APNG, animated WebP, SVG with SMIL/CSS animation
//! - static: single-frame GIF, PNG, still WebP, plain SVG, JPEG

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Animated,
    Static,
    Unknown,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaKind::Video => "video",
            MediaKind::Animated => "animated",
            MediaKind::Static => "static",
            MediaKind::Unknown => "unknown",
        }
    }
}

fn ascii(b: &[u8], at: usize, len: usize) -> &[u8] {
    b.get(at..(at + len).min(b.len())).unwrap_or(&[])
}

fn be32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn gif_kind(b: &[u8]) -> MediaKind {
    if b.len() < 13 {
        return MediaKind::Unknown;
    }
    let mut p = 13usize;
    let packed = b[10];
    if packed & 0x80 != 0 {
        p += 3 * (1usize << ((packed & 7) + 1)); // global color table
    }
    let skip_sub_blocks = |p: &mut usize| {
        while *p < b.len() && b[*p] != 0 {
            *p += b[*p] as usize + 1;
        }
        *p += 1; // block terminator
    };
    let mut frames = 0;
    while p < b.len() {
        match b[p] {
            0x3b => break, // trailer
            0x21 => {
                p += 2; // introducer + label
                skip_sub_blocks(&mut p);
            }
            0x2c => {
                frames += 1;
                if frames > 1 {
                    return MediaKind::Animated;
                }
                if p + 10 > b.len() {
                    break;
                }
                let local = b[p + 9];
                p += 10;
                if local & 0x80 != 0 {
                    p += 3 * (1usize << ((local & 7) + 1)); // local color table
                }
                p += 1; // LZW minimum code size
                skip_sub_blocks(&mut p);
            }
            _ => break, // corrupt block
        }
    }
    if frames == 1 {
        MediaKind::Static
    } else {
        MediaKind::Unknown
    }
}

fn png_kind(b: &[u8]) -> MediaKind {
    let mut p = 8usize;
    while p + 8 <= b.len() {
        let len = be32(b, p) as usize;
        match ascii(b, p + 4, 4) {
            b"acTL" => return MediaKind::Animated, // APNG: animation control precedes the image data
            b"IDAT" => return MediaKind::Static,
            _ => {}
        }
        p += 12 + len;
    }
    MediaKind::Unknown
}

fn webp_kind(b: &[u8]) -> MediaKind {
    if b.len() < 16 {
        return MediaKind::Unknown;
    }
    match ascii(b, 12, 4) {
        b"VP8 " | b"VP8L" => MediaKind::Static,
        b"VP8X" => {
            if b.len() < 21 {
                MediaKind::Unknown
            } else if b[20] & 0x02 != 0 {
                MediaKind::Animated
            } else {
                MediaKind::Static
            }
        }
        _ => MediaKind::Unknown,
    }
}

/// SVG is text: allow a BOM, an XML prolog, comments and a doctype before the root element.
fn is_svg(b: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&b[..b.len().min(2048)]).into_owned();
    let mut rest = head.trim_start_matches('\u{feff}').trim_start();
    loop {
        let lower = rest.to_ascii_lowercase();
        let skip = if lower.starts_with("<?xml") {
            rest.find("?>").map(|i| i + 2)
        } else if lower.starts_with("<!--") {
            rest.find("-->").map(|i| i + 3)
        } else if lower.starts_with("<!doctype") {
            rest.find('>').map(|i| i + 1)
        } else {
            None
        };
        match skip {
            Some(n) => rest = rest[n..].trim_start(),
            None => break,
        }
    }
    let lower = rest.to_ascii_lowercase();
    lower.starts_with("<svg") && lower[4..].chars().next().map_or(false, |c| c.is_whitespace() || c == '>')
}

/// Kind plus the extension matching the real format (empty when unknown).
pub fn sniff(b: &[u8]) -> (MediaKind, &'static str) {
    let unknown = (MediaKind::Unknown, "");
    if b.len() < 4 {
        return unknown;
    }
    if be32(b, 0) == 0x1a45_dfa3 {
        return (MediaKind::Video, ".webm"); // EBML (WebM/Matroska)
    }
    if b.len() >= 12 && ascii(b, 4, 4) == b"ftyp" {
        return (MediaKind::Video, ".mp4"); // MP4 / ISO BMFF
    }
    if ascii(b, 0, 6) == b"GIF87a" || ascii(b, 0, 6) == b"GIF89a" {
        return (gif_kind(b), ".gif");
    }
    if b.len() >= 8 && be32(b, 0) == 0x8950_4e47 && be32(b, 4) == 0x0d0a_1a0a {
        return (png_kind(b), ".png");
    }
    if b.len() >= 12 && ascii(b, 0, 4) == b"RIFF" && ascii(b, 8, 4) == b"WEBP" {
        return (webp_kind(b), ".webp");
    }
    if b[0] == 0xff && b[1] == 0xd8 && b[2] == 0xff {
        return (MediaKind::Static, ".jpg"); // JPEG
    }
    if is_svg(b) {
        // SMIL / CSS animation makes an SVG animated.
        let text = String::from_utf8_lossy(b).to_ascii_lowercase();
        let animated = text.contains("<animate") || text.contains("@keyframes") || text.contains("<set ") || text.contains("<set/") || text.contains("<set>");
        return (if animated { MediaKind::Animated } else { MediaKind::Static }, ".svg");
    }
    unknown
}

pub fn detect_kind(b: &[u8]) -> MediaKind {
    sniff(b).0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(animated: bool) -> Vec<u8> {
        let mut v = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let chunk = |v: &mut Vec<u8>, t: &[u8; 4]| {
            v.extend_from_slice(&0u32.to_be_bytes());
            v.extend_from_slice(t);
            v.extend_from_slice(&[0; 4]);
        };
        chunk(&mut v, b"IHDR");
        if animated {
            chunk(&mut v, b"acTL");
        }
        chunk(&mut v, b"IDAT");
        v
    }

    #[test]
    fn video_containers() {
        assert_eq!(sniff(&[0x1a, 0x45, 0xdf, 0xa3, 0, 0]), (MediaKind::Video, ".webm"));
        assert_eq!(sniff(b"\0\0\0\x18ftypisom\0\0\0\0"), (MediaKind::Video, ".mp4"));
    }

    #[test]
    fn png_and_apng() {
        assert_eq!(sniff(&png(false)), (MediaKind::Static, ".png"));
        assert_eq!(sniff(&png(true)), (MediaKind::Animated, ".png"));
    }

    #[test]
    fn gif_frame_count() {
        // header, 1x1 screen, no global table, one image block then trailer
        let mut one = b"GIF89a".to_vec();
        one.extend_from_slice(&[1, 0, 1, 0, 0, 0, 0]);
        let image = [0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 1, 0x44, 0];
        one.extend_from_slice(&image);
        let mut two = one.clone();
        two.extend_from_slice(&image);
        one.push(0x3b);
        two.push(0x3b);
        assert_eq!(sniff(&one).0, MediaKind::Static);
        assert_eq!(sniff(&two).0, MediaKind::Animated);
    }

    #[test]
    fn webp_variants() {
        let mut still = b"RIFF\0\0\0\0WEBPVP8 ".to_vec();
        still.extend_from_slice(&[0; 8]);
        assert_eq!(sniff(&still), (MediaKind::Static, ".webp"));
        let mut anim = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".to_vec();
        anim.extend_from_slice(&[0x02, 0, 0, 0]);
        assert_eq!(sniff(&anim).0, MediaKind::Animated);
    }

    #[test]
    fn jpeg_svg_and_garbage() {
        assert_eq!(sniff(&[0xff, 0xd8, 0xff, 0xe0]), (MediaKind::Static, ".jpg"));
        assert_eq!(sniff(b"\xef\xbb\xbf<?xml version=\"1.0\"?><!-- c --><svg xmlns=\"x\"></svg>"), (MediaKind::Static, ".svg"));
        assert_eq!(sniff(b"<svg><animate attributeName=\"x\"/></svg>").0, MediaKind::Animated);
        assert_eq!(sniff(b"<svg><style>@keyframes a{}</style></svg>").0, MediaKind::Animated);
        assert_eq!(sniff(b"hello world, not media").0, MediaKind::Unknown);
        assert_eq!(sniff(b"abc").0, MediaKind::Unknown);
    }
}
