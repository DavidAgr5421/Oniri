//! Portapapeles de imagen: marca del contenido copiado por Oniri, decodificación de imágenes
//! (bitmap o archivos copiados en el Explorador) y petición de pegado por teclado.
//!
//! En Windows egui-winit descarta la pulsación de Ctrl+V (y Mayús+Insert) cuando el portapapeles
//! no tiene texto, así que el gancho de mensajes de `pen/win.rs` llama a [`on_key_message`].

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub mod cels;
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::on_key_message;
#[cfg(target_os = "linux")]
mod linux;

/// Tamaño máximo del archivo que se lee del disco.
pub(super) const MAX_FILE_BYTES: u64 = 256 << 20;
const IMAGE_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "gif"];

/// Orden de portapapeles de grupo de cels capturada por el gancho de teclas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameClipKey {
    Copy,
    Cut,
    Paste,
    PasteInsert,
}

static PASTE_KEY: AtomicBool = AtomicBool::new(false);
static FRAME_CLIP_KEY: AtomicU8 = AtomicU8::new(0);

/// Recuerda que se pulsó Ctrl+V / Mayús+Insert; la consume `edit_shortcuts`.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
pub fn request_paste() {
    PASTE_KEY.store(true, Ordering::Relaxed);
}

/// Devuelve si había una petición de pegado pendiente y la limpia.
pub fn take_paste_request() -> bool {
    PASTE_KEY.swap(false, Ordering::Relaxed)
}

/// Recuerda que se pulsó Ctrl+Alt+C/X/V o Ctrl+Shift+Alt+V; la consume `edit_shortcuts`.
pub fn request_frame_clip(k: FrameClipKey) {
    let v = match k {
        FrameClipKey::Copy => 1,
        FrameClipKey::Cut => 2,
        FrameClipKey::Paste => 3,
        FrameClipKey::PasteInsert => 4,
    };
    FRAME_CLIP_KEY.store(v, Ordering::Relaxed);
}

/// Devuelve la orden de grupo de cels pendiente y la limpia.
pub fn take_frame_clip_request() -> Option<FrameClipKey> {
    match FRAME_CLIP_KEY.swap(0, Ordering::Relaxed) {
        1 => Some(FrameClipKey::Copy),
        2 => Some(FrameClipKey::Cut),
        3 => Some(FrameClipKey::Paste),
        4 => Some(FrameClipKey::PasteInsert),
        _ => None,
    }
}

/// ¿Es esta pulsación (no repetida) un atajo de portapapeles de grupo de cels?
pub fn frame_clip_chord(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<FrameClipKey> {
    const VK_C: u32 = 0x43;
    const VK_X: u32 = 0x58;
    const VK_V: u32 = 0x56;
    if !ctrl || !alt {
        return None;
    }
    match (vk, shift) {
        (VK_C, false) => Some(FrameClipKey::Copy),
        (VK_X, false) => Some(FrameClipKey::Cut),
        (VK_V, false) => Some(FrameClipKey::Paste),
        (VK_V, true) => Some(FrameClipKey::PasteInsert),
        _ => None,
    }
}

/// ¿Es esta pulsación (no repetida) un atajo de pegado? `vk` es el código de tecla virtual de
/// Windows. Ctrl+V y Mayús+Insert; Alt (y AltGr, que llega como Ctrl+Alt) lo anula.
pub fn is_paste_chord(vk: u32, ctrl: bool, shift: bool, alt: bool) -> bool {
    const VK_INSERT: u32 = 0x2D;
    const VK_V: u32 = 0x56;
    !alt && ((vk == VK_V && ctrl && !shift) || (vk == VK_INSERT && shift && !ctrl))
}

/// Identifica el contenido del portapapeles del sistema para saber si cambió.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipMark {
    /// Número de secuencia de Windows (cambia con cualquier escritura en el portapapeles).
    #[cfg_attr(not(windows), allow(dead_code))]
    Seq(u32),
    /// Huella de todo el contenido (sistemas sin número de secuencia).
    #[cfg_attr(windows, allow(dead_code))]
    Hash(u64),
}

/// Marca del contenido `rgba` tras escribirlo (o leerlo) en el portapapeles del sistema.
#[cfg(windows)]
pub fn mark(_rgba: &[u8]) -> ClipMark {
    ClipMark::Seq(win::sequence())
}

/// Marca del contenido `rgba` tras escribirlo (o leerlo) en el portapapeles del sistema.
#[cfg(not(windows))]
pub fn mark(rgba: &[u8]) -> ClipMark {
    ClipMark::Hash(content_hash(rgba))
}

/// Marca actual del portapapeles sin leer su contenido, si el sistema la ofrece (solo Windows).
#[cfg(windows)]
pub fn quick_mark() -> Option<ClipMark> {
    Some(ClipMark::Seq(win::sequence()))
}

/// Marca actual del portapapeles sin leer su contenido, si el sistema la ofrece (solo Windows).
#[cfg(not(windows))]
pub fn quick_mark() -> Option<ClipMark> {
    None
}

/// ¿El portapapeles sigue como cuando se guardó `copy_mark`? Solo se puede afirmar con `quick_mark`.
pub fn unchanged_since(copy_mark: Option<ClipMark>) -> bool {
    matches!((quick_mark(), copy_mark), (Some(now), Some(m)) if now == m)
}

/// FNV-1a de 64 bits sobre todo el contenido.
#[cfg(any(not(windows), test))]
pub fn content_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// Imagen RGBA8 no premultiplicada.
#[derive(Debug, PartialEq)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Rechaza dimensiones vacías o absurdas antes de reservar memoria (mismos límites que un lienzo).
pub fn check_size(w: u32, h: u32) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Err("la imagen está vacía".into());
    }
    if crate::document::check_canvas_size(w, h).is_err() {
        return Err(format!("la imagen es demasiado grande ({w}×{h})"));
    }
    Ok(())
}

/// Decodifica PNG, JPEG o GIF (primer fotograma) a RGBA8 no premultiplicado.
pub fn decode_image(bytes: &[u8]) -> Result<Pixels, String> {
    let (w, h) = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|e| e.to_string())?;
    check_size(w, h)?;
    let rgba = image::load_from_memory(bytes).map_err(|e| e.to_string())?.into_rgba8();
    Ok(Pixels { w: rgba.width(), h: rgba.height(), rgba: rgba.into_raw() })
}

fn is_image_path(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Primera imagen soportada de una lista de archivos (p. ej. copiada en el Explorador).
/// `Ok(None)` si ninguno tiene una extensión de imagen soportada.
pub fn image_from_files(paths: &[PathBuf]) -> Result<Option<Pixels>, String> {
    let Some(path) = paths.iter().find(|p| is_image_path(p)) else { return Ok(None) };
    let name = path.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    if std::fs::metadata(path).map_or(0, |m| m.len()) > MAX_FILE_BYTES {
        return Err(format!("El archivo «{name}» es demasiado grande"));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("No se pudo leer «{name}»: {e}"))?;
    decode_image(&bytes).map(Some).map_err(|e| format!("No se pudo decodificar «{name}»: {e}"))
}

/// Lee una imagen del portapapeles del sistema (bitmap o archivo de imagen copiado).
pub fn read_system_image() -> Result<Option<Pixels>, String> {
    #[cfg(target_os = "linux")]
    {
        linux::read_system_image()
    }
    #[cfg(not(target_os = "linux"))]
    {
        read_arboard_image()
    }
}

/// Escribe una imagen RGBA8 en el portapapeles del sistema.
pub fn write_system_image(w: u32, h: u32, rgba: &[u8]) -> bool {
    #[cfg(target_os = "linux")]
    {
        linux::write_system_image(w, h, rgba)
    }
    #[cfg(not(target_os = "linux"))]
    {
        write_arboard_image(w, h, rgba)
    }
}

fn read_arboard_image() -> Result<Option<Pixels>, String> {
    let Ok(mut cb) = arboard::Clipboard::new() else { return Ok(None) };
    match cb.get_image() {
        Ok(img) => {
            let (w, h) = (img.width as u32, img.height as u32);
            let mut rgba = img.bytes.into_owned();
            opaque_if_alpha_unused(&mut rgba);
            Ok(Some(Pixels { w, h, rgba }))
        }
        Err(e) => {
            let files = cb.get().file_list().unwrap_or_default();
            let from_file = image_from_files(&files)?;
            // Sin imagen en el portapapeles se pega la copia interna; si la había pero no se
            // pudo leer, se avisa en vez de pegar en silencio algo más antiguo.
            if from_file.is_none() && !matches!(e, arboard::Error::ContentNotAvailable) {
                return Err(format!("No se pudo leer la imagen del portapapeles: {e}"));
            }
            Ok(from_file)
        }
    }
}

fn write_arboard_image(w: u32, h: u32, rgba: &[u8]) -> bool {
    let img = arboard::ImageData { width: w as usize, height: h as usize, bytes: std::borrow::Cow::Borrowed(rgba) };
    arboard::Clipboard::new().and_then(|mut c| c.set_image(img)).is_ok()
}

/// Algunas aplicaciones dejan alfa 0 en todo el bitmap del portapapeles (sin alfa real): en ese
/// caso la imagen se trata como opaca.
pub fn opaque_if_alpha_unused(rgba: &mut [u8]) {
    if rgba.chunks_exact(4).all(|p| p[3] == 0) {
        for p in rgba.chunks_exact_mut(4) {
            p[3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_chords() {
        assert!(is_paste_chord(0x56, true, false, false)); // Ctrl+V
        assert!(is_paste_chord(0x2D, false, true, false)); // Mayús+Insert
        assert!(!is_paste_chord(0x56, false, false, false)); // V sola
        assert!(!is_paste_chord(0x56, true, false, true)); // AltGr (Ctrl+Alt)
        assert!(!is_paste_chord(0x56, true, true, false)); // Ctrl+Mayús+V
        assert!(!is_paste_chord(0x43, true, false, false)); // Ctrl+C
        assert!(!is_paste_chord(0x2D, true, true, false)); // Ctrl+Mayús+Insert
    }

    #[test]
    fn paste_request_is_consumed_once() {
        request_paste();
        assert!(take_paste_request());
        assert!(!take_paste_request());
    }

    #[test]
    fn frame_clip_chords_stay_distinct_from_image_paste() {
        assert_eq!(frame_clip_chord(0x43, true, false, true), Some(FrameClipKey::Copy));
        assert_eq!(frame_clip_chord(0x58, true, false, true), Some(FrameClipKey::Cut));
        assert_eq!(frame_clip_chord(0x56, true, false, true), Some(FrameClipKey::Paste));
        assert_eq!(frame_clip_chord(0x56, true, true, true), Some(FrameClipKey::PasteInsert));
        assert_eq!(frame_clip_chord(0x56, true, false, false), None);
        assert!(is_paste_chord(0x56, true, false, false));
        assert!(!is_paste_chord(0x56, true, false, true));
        assert_eq!(frame_clip_chord(0x43, true, false, false), None);
        assert_eq!(frame_clip_chord(0x43, true, true, true), None);
        request_frame_clip(FrameClipKey::Paste);
        assert_eq!(take_frame_clip_request(), Some(FrameClipKey::Paste));
        assert_eq!(take_frame_clip_request(), None);
    }

    #[test]
    fn content_hash_sees_every_byte() {
        let a = vec![0u8; 4096];
        let mut b = a.clone();
        b[4095] = 1; // el último byte también cuenta
        assert_ne!(content_hash(&a), content_hash(&b));
        assert_eq!(content_hash(&a), content_hash(&a.clone()));
    }

    #[test]
    fn size_limits() {
        assert!(check_size(0, 4).is_err());
        use crate::document::{MAX_CANVAS_PIXELS, MAX_CANVAS_SIDE};
        assert!(check_size(MAX_CANVAS_SIDE + 1, 1).is_err());
        let h = (MAX_CANVAS_PIXELS / MAX_CANVAS_SIDE as u64) as u32;
        assert!(check_size(MAX_CANVAS_SIDE, h).is_ok());
        assert!(check_size(MAX_CANVAS_SIDE, h + 1).is_err());
    }

    #[test]
    fn png_round_trip_keeps_straight_alpha() {
        let src = [10u8, 20, 30, 128, 0, 0, 0, 0];
        let mut png = Vec::new();
        image::ImageEncoder::write_image(
            image::codecs::png::PngEncoder::new(&mut png),
            &src,
            2,
            1,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
        let px = decode_image(&png).unwrap();
        assert_eq!((px.w, px.h), (2, 1));
        assert_eq!(px.rgba, src);
        assert!(decode_image(b"no es una imagen").is_err());
    }

    #[test]
    fn files_without_image_extension_are_skipped() {
        let files = vec![PathBuf::from("notas.txt"), PathBuf::from("sin_extension")];
        assert_eq!(image_from_files(&files), Ok(None));
    }

    #[test]
    fn unused_alpha_becomes_opaque() {
        let mut all_zero = vec![1, 2, 3, 0, 4, 5, 6, 0];
        opaque_if_alpha_unused(&mut all_zero);
        assert_eq!(all_zero, [1, 2, 3, 255, 4, 5, 6, 255]);
        let mut mixed = vec![1, 2, 3, 0, 4, 5, 6, 7];
        opaque_if_alpha_unused(&mut mixed);
        assert_eq!(mixed, [1, 2, 3, 0, 4, 5, 6, 7]);
    }
}
