//! Lectura y escritura de imágenes en el portapapeles de Linux.
//!
//! `arboard` se compila sin `wayland-data-control`, por lo que en sesiones Wayland nativas solo
//! ve el portapapeles de X11. Aquí se usan `wl-paste` y `wl-copy` cuando `WAYLAND_DISPLAY` está
//! definido, con respaldo automático a `arboard` (X11 o si `wl-clipboard` no está instalado).

use super::{decode_image, image_from_files, opaque_if_alpha_unused, read_arboard_image, write_arboard_image, Pixels, MAX_FILE_BYTES};
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipboardSource {
    Image(&'static str),
    UriList,
}

fn select_clipboard_mime(types: &str) -> Option<ClipboardSource> {
    let offered: Vec<&str> = types.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
    for mime in ["image/png", "image/jpeg", "image/jpg", "image/gif"] {
        if offered.iter().any(|t| t.eq_ignore_ascii_case(mime)) {
            return Some(ClipboardSource::Image(mime));
        }
    }
    if offered.iter().any(|t| t.eq_ignore_ascii_case("text/uri-list")) {
        return Some(ClipboardSource::UriList);
    }
    None
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_uri_list(bytes: &[u8]) -> Vec<PathBuf> {
    bytes
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|line| !line.is_empty() && !line.starts_with(b"#"))
        .filter_map(|line| line.strip_prefix(b"file://"))
        .map(|rest| PathBuf::from(percent_decode(rest)))
        .collect()
}

fn read_wl_paste(mime: &str) -> Result<Vec<u8>, String> {
    let mut child = Command::new("wl-paste")
        .args(["--no-newline", "--type", mime])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar wl-paste: {e}"))?;
    let mut bytes = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("error leyendo wl-paste: {e}"))?;
    }
    let status = child.wait().map_err(|e| format!("error esperando wl-paste: {e}"))?;
    if !status.success() {
        return Err("wl-paste no devolvió datos".into());
    }
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err("La imagen del portapapeles es demasiado grande".into());
    }
    Ok(bytes)
}

/// `None` si `wl-paste` no está instalado (se recurre a `arboard`).
fn read_wayland_image() -> Option<Result<Option<Pixels>, String>> {
    let output = match Command::new("wl-paste")
        .arg("--list-types")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    {
        Ok(o) => o,
        Err(e) if e.kind() == ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(format!("error consultando el portapapeles: {e}"))),
    };
    if !output.status.success() {
        return Some(Ok(None));
    }
    let types = String::from_utf8_lossy(&output.stdout);
    let Some(source) = select_clipboard_mime(&types) else {
        return Some(Ok(None));
    };
    match source {
        ClipboardSource::Image(mime) => {
            let res = read_wl_paste(mime).and_then(|bytes| {
                let mut px = decode_image(&bytes)?;
                opaque_if_alpha_unused(&mut px.rgba);
                Ok(Some(px))
            });
            Some(res)
        }
        ClipboardSource::UriList => {
            let res = read_wl_paste("text/uri-list").and_then(|bytes| image_from_files(&parse_uri_list(&bytes)));
            Some(res)
        }
    }
}

pub(super) fn read_system_image() -> Result<Option<Pixels>, String> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        if let Some(res) = read_wayland_image() {
            return res;
        }
    }
    read_arboard_image()
}

fn write_wayland_image(w: u32, h: u32, rgba: &[u8]) -> bool {
    let mut png = Vec::new();
    let enc = image::codecs::png::PngEncoder::new(&mut png);
    if image::ImageEncoder::write_image(enc, rgba, w, h, image::ExtendedColorType::Rgba8).is_err() {
        return false;
    }
    // `stdout`/`stderr` deben ir a null para que `wait()` no se quede colgado con el proceso hijo de `wl-copy`.
    let Ok(mut child) = Command::new("wl-copy")
        .args(["--type", "image/png"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(&png).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    child.wait().is_ok_and(|s| s.success())
}

pub(super) fn write_system_image(w: u32, h: u32, rgba: &[u8]) -> bool {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && write_wayland_image(w, h, rgba) {
        return true;
    }
    write_arboard_image(w, h, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_clipboard_mime_prioritizes_image_formats() {
        let chromium = "text/x-moz-url\ntext/html\nimage/png\nchromium/x-internal-source-rfh-token\nchromium/x-source-url\n";
        assert_eq!(select_clipboard_mime(chromium), Some(ClipboardSource::Image("image/png")));
        assert_eq!(select_clipboard_mime("text/uri-list\nIMAGE/JPEG\n"), Some(ClipboardSource::Image("image/jpeg")));
        assert_eq!(select_clipboard_mime("image/gif\ntext/plain\n"), Some(ClipboardSource::Image("image/gif")));
        assert_eq!(select_clipboard_mime("text/uri-list\ntext/plain\n"), Some(ClipboardSource::UriList));
        assert_eq!(select_clipboard_mime("text/plain;charset=utf-8\n"), None);
    }

    #[test]
    fn parse_uri_list_decodes_utf8_and_skips_comments() {
        let raw = b"# comment\r\nfile:///tmp/my%20image.png\r\nhttps://example.com/a.png\nfile:///tmp/ilustraci%C3%B3n.jpg\n";
        assert_eq!(
            parse_uri_list(raw),
            vec![PathBuf::from("/tmp/my image.png"), PathBuf::from("/tmp/ilustración.jpg")]
        );
    }
}
