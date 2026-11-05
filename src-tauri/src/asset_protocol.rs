//! Character media is served by the app itself as `http://buddy-asset.localhost/<id>/<file>` (the Windows form of
//! the custom `buddy-asset` scheme) instead of file: URLs; port of assetProtocol.ts. Range support is what lets
//! WebView2 seek and loop videos.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub const ASSET_SCHEME: &str = "buddy-asset";
/// Origin the renderer sees for the scheme on Windows.
pub const ASSET_ORIGIN: &str = "http://buddy-asset.localhost";
/// Path prefix that serves a picked media file by absolute path (preview in the add-character dialog).
pub const LOCAL_PREFIX: &str = "_file";

fn mime(ext: &str) -> &'static str {
    match ext {
        ".png" => "image/png",
        ".apng" => "image/apng",
        ".gif" => "image/gif",
        ".webp" => "image/webp",
        ".svg" => "image/svg+xml",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".webm" => "video/webm",
        ".mp4" => "video/mp4",
        ".wav" => "audio/wav",
        ".mp3" => "audio/mpeg",
        ".ogg" => "audio/ogg",
        _ => "application/octet-stream",
    }
}

/// Like JS `encodeURIComponent`.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// URLs carry the file's mtime so a replaced file is not served from cache.
pub fn asset_url(id: &str, file: &str, version_ms: Option<f64>) -> String {
    let rel = file.split(['\\', '/']).map(percent_encode).collect::<Vec<_>>().join("/");
    let v = version_ms.filter(|v| *v > 0.0).map(|v| format!("?v={}", v.round() as i64)).unwrap_or_default();
    format!("{ASSET_ORIGIN}/{}/{rel}{v}", percent_encode(id))
}

/// A plain relative path made only of safe components, or None (blocks `..`, separators, drive letters).
fn safe_components(rel: &str) -> Option<Vec<String>> {
    let mut out = vec![];
    for part in rel.split('/') {
        let p = percent_decode(part)?;
        if p.is_empty() || p == "." || p == ".." || p.contains(['\\', '/', ':']) {
            return None;
        }
        out.push(p);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// Maps the path of an asset URL (`/<id>/<file>`) to a file inside the character folder, or None. The result
/// must stay inside the folder and be a regular file.
pub fn resolve_asset(url_path: &str, dir_of: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    let trimmed = url_path.trim_start_matches('/');
    let (id, rest) = trimmed.split_once('/')?;
    let dir = dir_of(&percent_decode(id)?)?;
    let mut p = dir.clone();
    for c in safe_components(rest)? {
        p.push(c);
    }
    if p.starts_with(&dir) && p.is_file() {
        Some(p)
    } else {
        None
    }
}

/// `/_file/<percent-encoded absolute path>`: only media files, so the renderer cannot read arbitrary data.
pub fn resolve_local(url_path: &str) -> Option<PathBuf> {
    let rest = url_path.trim_start_matches('/').strip_prefix(LOCAL_PREFIX)?.strip_prefix('/')?;
    let path = PathBuf::from(percent_decode(rest)?);
    let ext = crate::characters::ext_of(&path.to_string_lossy());
    if path.is_absolute() && crate::characters::MEDIA_EXTS.contains(&ext.as_str()) && path.is_file() {
        Some(path)
    } else {
        None
    }
}

pub fn local_url(path: &Path) -> String {
    format!("{ASSET_ORIGIN}/{LOCAL_PREFIX}/{}", percent_encode(&path.to_string_lossy()))
}

pub struct FileReply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// Parses `bytes=a-b`, `bytes=a-` and `bytes=-n` against a file of `len` bytes.
/// Ok(None) = no usable range (serve the whole file); Err(()) = unsatisfiable (416).
fn parse_range(range: &str, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = range.trim().strip_prefix("bytes=") else { return Ok(None) };
    let Some((a, b)) = spec.split_once('-') else { return Ok(None) };
    if a.is_empty() && b.is_empty() || spec.contains(',') {
        return Ok(None);
    }
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().map_err(|_| ())?;
        (len.saturating_sub(n), len.saturating_sub(1))
    } else {
        let s: u64 = a.parse().map_err(|_| ())?;
        let e = if b.is_empty() { len.saturating_sub(1) } else { b.parse::<u64>().map_err(|_| ())?.min(len.saturating_sub(1)) };
        (s, e)
    };
    if start >= len || start > end {
        return Err(());
    }
    Ok(Some((start, end)))
}

/// Serves a file with Range support (video seeking needs 206 responses). Only the requested bytes are read.
pub fn file_reply(file: &Path, range: Option<&str>) -> std::io::Result<FileReply> {
    let mut f = File::open(file)?;
    let len = f.metadata()?.len();
    let mut headers = vec![
        ("Content-Type", mime(&crate::characters::ext_of(&file.to_string_lossy())).to_owned()),
        ("Accept-Ranges", "bytes".to_owned()),
        // The renderer reads pixels (margin trim, thumbnails); CORS keeps the canvas untainted.
        ("Access-Control-Allow-Origin", "*".to_owned()),
        ("Cache-Control", "no-cache".to_owned()),
    ];
    match range.map(|r| parse_range(r, len)) {
        Some(Err(())) => {
            headers.push(("Content-Range", format!("bytes */{len}")));
            Ok(FileReply { status: 416, headers, body: vec![] })
        }
        Some(Ok(Some((start, end)))) => {
            f.seek(SeekFrom::Start(start))?;
            let mut body = Vec::with_capacity((end - start + 1) as usize);
            f.take(end - start + 1).read_to_end(&mut body)?;
            headers.push(("Content-Range", format!("bytes {start}-{end}/{len}")));
            Ok(FileReply { status: 206, headers, body })
        }
        _ => {
            let mut body = Vec::with_capacity(len as usize);
            f.read_to_end(&mut body)?;
            Ok(FileReply { status: 200, headers, body })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("bear");
        fs::create_dir_all(dir.join("sounds")).unwrap();
        fs::write(dir.join("idle.webm"), b"0123456789").unwrap();
        fs::write(dir.join("sounds").join("done.mp3"), b"mp3").unwrap();
        fs::write(d.path().join("secret.txt"), b"secret").unwrap();
        (d, dir)
    }

    #[test]
    fn urls_are_encoded_and_versioned() {
        assert_eq!(asset_url("bear", "sounds/done 1.mp3", Some(1234.4)), "http://buddy-asset.localhost/bear/sounds/done%201.mp3?v=1234");
        assert_eq!(asset_url("bear", "idle.webm", None), "http://buddy-asset.localhost/bear/idle.webm");
        assert_eq!(percent_decode("a%20b%C4%91").as_deref(), Some("a bđ"));
        assert_eq!(percent_decode("%zz"), None);
    }

    #[test]
    fn resolves_only_files_inside_the_character_folder() {
        let (_d, dir) = setup();
        let dir_of = |id: &str| (id == "bear").then(|| dir.clone());
        assert_eq!(resolve_asset("/bear/idle.webm", &dir_of), Some(dir.join("idle.webm")));
        assert_eq!(resolve_asset("/bear/sounds/done.mp3", &dir_of), Some(dir.join("sounds").join("done.mp3")));
        for bad in [
            "/bear/../secret.txt",
            "/bear/%2e%2e/secret.txt",
            "/bear/..%2fsecret.txt",
            "/bear/..%5Csecret.txt",
            "/bear/C:/Windows/win.ini",
            "/bear/sounds",
            "/bear/",
            "/nobody/idle.webm",
            "/bear",
        ] {
            assert_eq!(resolve_asset(bad, &dir_of), None, "{bad}");
        }
    }

    #[test]
    fn local_preview_serves_media_only() {
        let (d, dir) = setup();
        let media = dir.join("idle.webm");
        assert_eq!(resolve_local(&format!("/_file/{}", percent_encode(&media.to_string_lossy()))), Some(media));
        let secret = d.path().join("secret.txt");
        assert_eq!(resolve_local(&format!("/_file/{}", percent_encode(&secret.to_string_lossy()))), None);
        assert_eq!(resolve_local("/_file/relative.png"), None);
    }

    #[test]
    fn ranges() {
        let (_d, dir) = setup();
        let f = dir.join("idle.webm");
        let r = file_reply(&f, None).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"0123456789"[..]));
        let r = file_reply(&f, Some("bytes=2-4")).unwrap();
        assert_eq!((r.status, r.body.as_slice()), (206, &b"234"[..]));
        assert!(r.headers.contains(&("Content-Range", "bytes 2-4/10".to_owned())));
        let r = file_reply(&f, Some("bytes=7-")).unwrap();
        assert_eq!(r.body, b"789");
        let r = file_reply(&f, Some("bytes=-2")).unwrap();
        assert_eq!(r.body, b"89");
        let r = file_reply(&f, Some("bytes=5-999")).unwrap();
        assert_eq!(r.body, b"56789");
        assert_eq!(file_reply(&f, Some("bytes=20-30")).unwrap().status, 416);
        assert_eq!(file_reply(&f, Some("bytes=5-2")).unwrap().status, 416);
        assert_eq!(file_reply(&f, Some("garbage")).unwrap().status, 200);
    }
}
