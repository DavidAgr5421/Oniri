//! Proyecto nativo `.oniri` v3 (ZIP; se lee también v2) y exportación (secuencia PNG, GIF).
//!
//! Estructura del ZIP: `manifest.json`, `preview.png` y una entrada binaria por superficie:
//! `surf/<capa>/static.bin` o `surf/<capa>/cel_<cel>.bin` = lista de (u32 LE índice de tesela,
//! 16384 bytes RGBA) solo de teselas reservadas. Desde v3, la máscara de capa/carpeta (alfa =
//! cantidad de ocultación) se guarda igual en `layers/<capa>/mask.bin`; las carpetas no tienen
//! superficies. Los campos nuevos del manifest (`folder`, `parent`, `expanded`, `mask`,
//! `mask_enabled`) llevan `#[serde(default)]`, así que los v2 cargan sin cambios.
//! La v4 solo se escribe cuando el rango de reproducción empieza antes del frame 1, y la v5
//! cuando guarda algo que las apps anteriores perderían: inicio posterior a 1, fin anterior a 1
//! o un rango de exportación propio (`export_range`).
//! La v6 solo se escribe si alguna capa tiene claves de movimiento (`motion`): las apps anteriores
//! la rechazan en vez de abrir el proyecto sin ellas.
//! `light_table` (mesa de luz) es un campo opcional de cada capa de animación: solo ids de cel y
//! rutas de imagen, sin versión nueva.
//! `doc_meta` (tipo, ppp, modo de color y guías) es opcional y no cambia la versión: se omite
//! con los valores por defecto y las apps anteriores lo ignoran.

use crate::document::{check_load_size, sanitize_motion, Armature, BlendMode, Camera2D, Cel, DocMeta, Document, Ease, FrameRange, Layer, LightTable, MotionMap, Ranges, VectorDrawing, MAX_FRAME, MIN_START_FRAME};
use crate::tiles::{PackedSurface, TiledSurface, TILE_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const FORMAT: &str = "oniri-desktop";
const VERSION: u32 = 3;
/// Versión con pre-roll: las apps anteriores la rechazan en vez de perder los frames <= 0.
const VERSION_PREROLL: u32 = 4;
/// Versión con rangos que las apps anteriores recortarían o ignorarían.
const VERSION_RANGES: u32 = 5;
/// Versión con claves de movimiento, que las apps anteriores perderían en silencio.
const VERSION_MOTION: u32 = 6;
/// Versión con capas vectoriales, interpolación vectorial y armaduras 2D.
const VERSION_VECTOR: u32 = 7;

fn default_true() -> bool {
    true
}

fn default_start_frame() -> i32 {
    1
}

#[derive(Serialize, Deserialize)]
struct CelMeta {
    id: u32,
    name: String,
}

#[derive(Serialize, Deserialize)]
struct LayerMeta {
    id: u32,
    name: String,
    visible: bool,
    opacity: f32,
    blend: usize,
    clip_below: bool,
    lock_alpha: bool,
    locked: bool,
    reference: bool,
    draft: bool,
    color_tag: Option<[u8; 3]>,
    paper: Option<[u8; 3]>,
    animated: bool,
    next_cel: u32,
    exposure: Vec<(i32, Option<u32>)>,
    cels: Vec<CelMeta>,
    #[serde(rename = "static")]
    has_static: bool,
    #[serde(default)]
    folder: bool,
    #[serde(default)]
    parent: Option<u32>,
    #[serde(default = "default_true")]
    expanded: bool,
    #[serde(default)]
    mask: bool,
    #[serde(default = "default_true")]
    mask_enabled: bool,
    /// Datos de una capa de texto editable (los píxeles van en `static`).
    #[serde(default)]
    text: Option<crate::document::TextData>,
    /// Papel cebolla de la pista (solo UI). Opcional: se omite si es falso y no cambia la versión.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    onion: bool,
    /// Mesa de luz de la pista (solo rutas y ids, nunca píxeles). Opcional: se omite si está
    /// vacía y no cambia la versión; las apps anteriores la ignoran.
    #[serde(default, skip_serializing_if = "LightTable::is_empty")]
    light_table: LightTable,
    /// Claves de movimiento de la capa (frame → clave). Opcional: se omite sin claves; con ellas el
    /// proyecto se guarda como v6.
    #[serde(default, skip_serializing_if = "MotionMap::is_empty")]
    motion: MotionMap,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion_parent: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    vector: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    vector_tween: Vec<(i32, Ease)>,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    width: u32,
    height: u32,
    fps: u32,
    /// Inicio del rango de reproducción.
    #[serde(default = "default_start_frame")]
    start_frame: i32,
    /// Fin del rango de reproducción.
    total_frames: i32,
    /// Rango de exportación propio (inicio, fin); ausente = el de reproducción.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    export_range: Option<(i32, i32)>,
    frame: i32,
    active: usize,
    layers: Vec<LayerMeta>,
    /// Se lee como JSON libre: un `doc_meta` mal formado no impide abrir el proyecto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    doc_meta: Option<serde_json::Value>,
    /// Cámara 2D del documento (opcional; con ella el proyecto se guarda como v6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    camera: Option<Camera2D>,
    /// Armaduras 2D del documento (opcional; con ellas el proyecto se guarda como v7).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    armatures: Vec<Armature>,
}

fn err<E: std::fmt::Display>(ctx: &'static str) -> impl Fn(E) -> String {
    move |e| format!("{ctx}: {e}")
}

const MAX_JSON_BYTES: u64 = 32 * 1024 * 1024;

fn write_hot_surface<W: Write>(w: &mut W, s: &TiledSurface) -> Result<(), String> {
    for t in s.allocated_indices() {
        w.write_all(&(t as u32).to_le_bytes()).map_err(err("zip"))?;
        w.write_all(s.tile(t).unwrap()).map_err(err("zip"))?;
    }
    Ok(())
}

fn write_packed_surface<W: Write>(w: &mut W, p: &PackedSurface, scratch: &mut [u8; TILE_BYTES]) -> Result<(), String> {
    for t in 0..p.tile_count() {
        if p.unpack_tile_into(t, scratch) {
            w.write_all(&(t as u32).to_le_bytes()).map_err(err("zip"))?;
            w.write_all(scratch).map_err(err("zip"))?;
        }
    }
    Ok(())
}

fn write_cel_ref<W: Write>(w: &mut W, cel: &Cel, scratch: &mut [u8; TILE_BYTES]) -> Result<(), String> {
    if let Some(p) = cel.packed() {
        write_packed_surface(w, p, scratch)
    } else {
        write_hot_surface(w, cel.surf())
    }
}

fn decode_surface_reader<R: Read>(w: u32, h: u32, r: &mut R) -> Result<TiledSurface, String> {
    let mut s = TiledSurface::new(w, h);
    let rec = TILE_BYTES + 4;
    let mut buf = vec![0u8; rec];
    loop {
        let mut read = 0usize;
        while read < rec {
            match r.read(&mut buf[read..]) {
                Ok(0) => {
                    if read == 0 {
                        return Ok(s);
                    }
                    return Err("superficie corrupta".into());
                }
                Ok(n) => read += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("leer zip: {e}")),
            }
        }
        let t = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        if t >= s.tile_count() {
            return Err("índice de tesela fuera de rango".into());
        }
        s.replace_tile(t, Some(buf[4..].to_vec().into_boxed_slice()));
    }
}

#[cfg(test)]
fn decode_surface(w: u32, h: u32, data: &[u8]) -> Result<TiledSurface, String> {
    let mut cursor = std::io::Cursor::new(data);
    decode_surface_reader(w, h, &mut cursor)
}

fn blend_table(folder: bool) -> &'static [BlendMode] {
    if folder {
        &BlendMode::ALL_FOLDER
    } else {
        &BlendMode::ALL
    }
}

fn preview_png(doc: &Document) -> Option<Vec<u8>> {
    // Sin papel cebolla ni mesa de luz: la vista previa muestra el dibujo, no las ayudas.
    let img = image::RgbaImage::from_raw(doc.width, doc.height, doc.render_clean())?;
    let pw = doc.width.clamp(1, 512);
    let ph = ((doc.height as u64 * pw as u64) / doc.width.max(1) as u64).max(1) as u32;
    let small = image::imageops::thumbnail(&img, pw, ph);
    let mut buf = Vec::new();
    small.write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png).ok()?;
    Some(buf)
}

/// Datos de las capas tal como se guardan en el manifest.
fn layer_metas(doc: &Document) -> Vec<LayerMeta> {
    doc.layers
        .iter()
        .map(|l| LayerMeta {
            id: l.id,
            name: l.name.clone(),
            visible: l.visible,
            opacity: l.opacity,
            blend: blend_table(l.folder).iter().position(|b| *b == l.blend).unwrap_or(0),
            clip_below: l.clip_below,
            lock_alpha: l.lock_alpha,
            locked: l.locked,
            reference: l.reference,
            draft: l.draft,
            color_tag: l.color_tag,
            paper: l.paper,
            animated: l.animated,
            next_cel: l.next_cel,
            exposure: l.exposure.iter().map(|(k, v)| (*k, *v)).collect(),
            cels: l.cels.iter().map(|(id, c)| CelMeta { id: *id, name: c.name.clone() }).collect(),
            has_static: l.static_surf.is_some(),
            folder: l.folder,
            parent: l.parent,
            expanded: l.expanded,
            mask: l.mask.is_some(),
            mask_enabled: l.mask_enabled,
            text: l.text.clone(),
            onion: l.onion,
            light_table: l.lt.clone(),
            motion: l.motion.clone(),
            motion_parent: l.motion_parent,
            vector: l.vector,
            vector_tween: l.vector_tween.iter().map(|(k, v)| (*k, *v)).collect(),
        })
        .collect()
}

/// Huella de todo lo que se guardaría en `.oniri` salvo los píxeles (de esos se ocupa
/// `Document::edit_serial`) y el estado de vista (frame y capa activos, carpetas plegadas).
/// Al salir de `layer_metas`, cualquier campo de capa nuevo del formato entra solo en la huella.
pub fn content_fingerprint(doc: &Document, fps: u32, range: FrameRange) -> Vec<u8> {
    let mut layers = layer_metas(doc);
    for l in &mut layers {
        l.expanded = true;
        // Marca solo de interfaz: no cuenta como cambio sin guardar.
        l.onion = false;
        // La superficie estática se crea al empezar un trazo, aunque no llegue a pintar.
        l.has_static = false;
    }
    let export = export_pair(doc);
    let cam = (!doc.camera.is_empty()).then(|| {
        let mut c = doc.camera.clone();
        c.preview = false;
        c
    });
    serde_json::to_vec(&(doc.width, doc.height, fps, range.start, range.end, export, doc.meta(), layers, cam, &doc.armatures)).unwrap_or_default()
}

struct Hash128 {
    a: u64,
    b: u64,
}

impl Hash128 {
    fn new() -> Self {
        Self { a: 0xcbf29ce484222325, b: 0x9e3779b97f4a7c15 }
    }

    #[inline]
    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.a ^= byte as u64;
            self.a = self.a.wrapping_mul(0x100000001b3);
            self.b = self.b.rotate_left(7) ^ (byte as u64);
            self.b = self.b.wrapping_mul(0xbf58476d1ce4e5b9);
        }
    }

    #[inline]
    fn u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }
    #[inline]
    fn i32(&mut self, v: i32) {
        self.write_bytes(&v.to_le_bytes());
    }
    #[inline]
    fn u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }
    #[inline]
    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }
    #[inline]
    fn bool(&mut self, v: bool) {
        self.write_bytes(&[v as u8]);
    }
    #[inline]
    fn str(&mut self, s: &str) {
        self.u64(s.len() as u64);
        self.write_bytes(s.as_bytes());
    }
    #[inline]
    fn opt_rgb(&mut self, c: Option<[u8; 3]>) {
        match c {
            Some(rgb) => {
                self.write_bytes(&[1]);
                self.write_bytes(&rgb);
            }
            None => self.write_bytes(&[0]),
        }
    }
    fn finish(self) -> u128 {
        ((self.a as u128) << 64) | (self.b as u128)
    }
}

impl std::io::Write for Hash128 {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.write_bytes(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Zero-allocation streaming hash over the exact same fields as [`content_fingerprint`].
pub(crate) fn content_hash(doc: &Document, fps: u32, range: FrameRange) -> u128 {
    let mut h = Hash128::new();
    h.u32(doc.width);
    h.u32(doc.height);
    h.u32(fps);
    h.i32(range.start);
    h.i32(range.end);
    match export_pair(doc) {
        Some((s, e)) => {
            h.bool(true);
            h.i32(s);
            h.i32(e);
        }
        None => h.bool(false),
    }
    let meta = doc.meta();
    if *meta == DocMeta::default() {
        h.bool(false);
    } else {
        h.bool(true);
        let _ = serde_json::to_writer(&mut h, meta);
    }
    h.u64(doc.layers.len() as u64);
    for l in &doc.layers {
        h.u32(l.id);
        h.str(&l.name);
        h.bool(l.visible);
        h.f32(l.opacity);
        let blend = blend_table(l.folder).iter().position(|b| *b == l.blend).unwrap_or(0);
        h.u64(blend as u64);
        h.bool(l.clip_below);
        h.bool(l.lock_alpha);
        h.bool(l.locked);
        h.bool(l.reference);
        h.bool(l.draft);
        h.opt_rgb(l.color_tag);
        h.opt_rgb(l.paper);
        h.bool(l.animated);
        h.u32(l.next_cel);
        h.u64(l.exposure.len() as u64);
        for (&f, &cid) in &l.exposure {
            h.i32(f);
            match cid {
                Some(id) => {
                    h.bool(true);
                    h.u32(id);
                }
                None => h.bool(false),
            }
        }
        h.u64(l.cels.len() as u64);
        for (&id, c) in &l.cels {
            h.u32(id);
            h.str(&c.name);
        }
        // `expanded`, `onion`, and `has_static` are excluded to match `content_fingerprint`.
        h.bool(l.folder);
        match l.parent {
            Some(p) => {
                h.bool(true);
                h.u32(p);
            }
            None => h.bool(false),
        }
        h.bool(l.mask.is_some());
        h.bool(l.mask_enabled);
        match &l.text {
            Some(t) => {
                h.bool(true);
                let _ = serde_json::to_writer(&mut h, t);
            }
            None => h.bool(false),
        }
        if l.lt.is_empty() {
            h.bool(false);
        } else {
            h.bool(true);
            let _ = serde_json::to_writer(&mut h, &l.lt);
        }
        if l.motion.is_empty() {
            h.bool(false);
        } else {
            h.bool(true);
            let _ = serde_json::to_writer(&mut h, &l.motion);
        }
        match l.motion_parent {
            Some(p) => {
                h.bool(true);
                h.u32(p);
            }
            None => h.bool(false),
        }
        h.bool(l.vector);
        h.u64(l.vector_tween.len() as u64);
        for (f, ease) in &l.vector_tween {
            h.i32(*f);
            let _ = serde_json::to_writer(&mut h, ease);
        }
    }
    if doc.camera.is_empty() {
        h.bool(false);
    } else {
        h.bool(true);
        let mut c = doc.camera.clone();
        c.preview = false;
        let _ = serde_json::to_writer(&mut h, &c);
    }
    if doc.armatures.is_empty() {
        h.bool(false);
    } else {
        h.bool(true);
        let _ = serde_json::to_writer(&mut h, &doc.armatures);
    }
    h.finish()
}

fn export_pair(doc: &Document) -> Option<(i32, i32)> {
    doc.ranges().export.map(|r| (r.start, r.end))
}

/// Versión mínima del formato que conserva estos rangos.
fn format_version(range: FrameRange, export: Option<(i32, i32)>, motion: bool, vector: bool) -> u32 {
    if vector {
        VERSION_VECTOR
    } else if motion {
        VERSION_MOTION
    } else if range.start > 1 || range.end < 1 || export.is_some() {
        VERSION_RANGES
    } else if range.start < 1 {
        VERSION_PREROLL
    } else {
        VERSION
    }
}

enum CelSurfaceSnap {
    Packed(PackedSurface),
    Hot(TiledSurface),
}

struct CelSnapshot {
    surf: CelSurfaceSnap,
    vector: Option<VectorDrawing>,
}

pub(crate) struct LayerSnapshot {
    id: u32,
    static_surf: Option<TiledSurface>,
    mask: Option<TiledSurface>,
    cels: Vec<(u32, CelSnapshot)>,
    static_vector: Option<VectorDrawing>,
}

pub(crate) struct ProjectSnapshot {
    manifest_json: Vec<u8>,
    preview_png: Option<Vec<u8>>,
    layers: Vec<LayerSnapshot>,
}

fn build_manifest(
    relativize_base: Option<&Path>,
    doc: &Document,
    fps: u32,
    range: FrameRange,
) -> Result<Manifest, String> {
    let mut layers_meta = layer_metas(doc);
    // Light-table images inside the project directory are stored relative to it on manual save.
    for l in &mut layers_meta {
        relativize_image_paths(&mut l.light_table, relativize_base);
    }
    let has_motion = doc.layers.iter().any(|l| !l.motion.is_empty() || l.motion_parent.is_some()) || !doc.camera.is_empty();
    let has_vector = doc.layers.iter().any(|l| l.vector || !l.vector_tween.is_empty()) || !doc.armatures.is_empty();
    Ok(Manifest {
        format: FORMAT.into(),
        version: format_version(range, export_pair(doc), has_motion, has_vector),
        width: doc.width,
        height: doc.height,
        fps,
        start_frame: range.start,
        total_frames: range.end,
        export_range: export_pair(doc),
        frame: doc.frame,
        active: doc.active,
        layers: layers_meta,
        doc_meta: match *doc.meta() {
            m if m == DocMeta::default() => None,
            m => Some(serde_json::to_value(m).map_err(err("manifest"))?),
        },
        camera: (!doc.camera.is_empty()).then(|| {
            let mut c = doc.camera.clone();
            c.preview = false;
            c
        }),
        armatures: doc.armatures.clone(),
    })
}

/// Captures a consistent snapshot of `doc` so ZIP encoding can run on a background thread.
/// Pass `include_preview = false` for autosaves to skip full-canvas software re-compositing.
pub(crate) fn snapshot_project(
    relativize_base: Option<&Path>,
    doc: &Document,
    fps: u32,
    range: FrameRange,
    include_preview: bool,
) -> Result<ProjectSnapshot, String> {
    let manifest = build_manifest(relativize_base, doc, fps, range)?;
    let manifest_json = serde_json::to_vec(&manifest).map_err(err("manifest"))?;
    let preview_png = if include_preview { preview_png(doc) } else { None };
    let layers = doc
        .layers
        .iter()
        .map(|l| LayerSnapshot {
            id: l.id,
            static_surf: l.static_surf.clone(),
            mask: l.mask.clone(),
            cels: l
                .cels
                .iter()
                .map(|(cid, c)| {
                    let surf = if let Some(p) = c.packed() {
                        CelSurfaceSnap::Packed(p.clone())
                    } else {
                        CelSurfaceSnap::Hot(c.surf().clone())
                    };
                    (*cid, CelSnapshot { surf, vector: c.vector().cloned() })
                })
                .collect(),
            static_vector: l.static_vector.clone(),
        })
        .collect();
    Ok(ProjectSnapshot { manifest_json, preview_png, layers })
}

fn check_cancelled(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err("cancelado".into());
    }
    Ok(())
}

/// Atomically writes a captured [`ProjectSnapshot`] to `path` via `<path>.tmp` -> rename.
/// Does not create missing parent directories (callers managing their own directory should do so).
pub(crate) fn write_snapshot(path: &Path, snap: &ProjectSnapshot, cancel: Option<&AtomicBool>) -> Result<f32, String> {
    let t0 = Instant::now();
    // Se escribe a un temporal y se renombra para no corromper el archivo previo si falla.
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp_name);
    let res = (|| -> Result<(), String> {
        check_cancelled(cancel)?;
        let file = std::fs::File::create(&tmp).map_err(err("crear archivo"))?;
        let mut zw = ZipWriter::new(std::io::BufWriter::new(file));
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(1));
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zw.start_file("manifest.json", opts).map_err(err("zip"))?;
        zw.write_all(&snap.manifest_json).map_err(err("zip"))?;
        if let Some(p) = &snap.preview_png {
            zw.start_file("preview.png", stored).map_err(err("zip"))?;
            zw.write_all(p).map_err(err("zip"))?;
        }
        let mut scratch = Box::new([0u8; TILE_BYTES]);
        for l in &snap.layers {
            check_cancelled(cancel)?;
            if let Some(s) = &l.static_surf {
                zw.start_file(format!("surf/{}/static.bin", l.id), opts).map_err(err("zip"))?;
                write_hot_surface(&mut zw, s)?;
            }
            if let Some(m) = &l.mask {
                zw.start_file(format!("layers/{}/mask.bin", l.id), opts).map_err(err("zip"))?;
                write_hot_surface(&mut zw, m)?;
            }
            for (cid, c) in &l.cels {
                check_cancelled(cancel)?;
                zw.start_file(format!("surf/{}/cel_{}.bin", l.id, cid), opts).map_err(err("zip"))?;
                match &c.surf {
                    CelSurfaceSnap::Packed(p) => write_packed_surface(&mut zw, p, &mut scratch)?,
                    CelSurfaceSnap::Hot(s) => write_hot_surface(&mut zw, s)?,
                }
                if let Some(v) = &c.vector {
                    zw.start_file(format!("vec/{}/cel_{}.json", l.id, cid), opts).map_err(err("zip"))?;
                    serde_json::to_writer(&mut zw, v).map_err(err("vector"))?;
                }
            }
            if let Some(v) = &l.static_vector {
                zw.start_file(format!("vec/{}/static.json", l.id), opts).map_err(err("zip"))?;
                serde_json::to_writer(&mut zw, v).map_err(err("vector"))?;
            }
        }
        check_cancelled(cancel)?;
        zw.finish().map_err(err("zip"))?.flush().map_err(err("zip"))?;
        std::fs::rename(&tmp, path).map_err(err("renombrar"))
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res?;
    Ok(t0.elapsed().as_secs_f32() * 1000.0)
}

/// Guarda el proyecto con `range` como rango de reproducción (el de exportación se toma del
/// documento). Transmite directamente desde `&Document` sin clonar superficies. Devuelve los
/// milisegundos empleados.
pub fn save_project(path: &Path, doc: &Document, fps: u32, range: FrameRange) -> Result<f32, String> {
    let t0 = Instant::now();
    let manifest = build_manifest(path.parent(), doc, fps, range)?;
    let preview = preview_png(doc);
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp_name);
    let res = (|| -> Result<(), String> {
        let file = std::fs::File::create(&tmp).map_err(err("crear archivo"))?;
        let mut zw = ZipWriter::new(std::io::BufWriter::new(file));
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(1));
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zw.start_file("manifest.json", opts).map_err(err("zip"))?;
        serde_json::to_writer(&mut zw, &manifest).map_err(err("manifest"))?;
        if let Some(p) = &preview {
            zw.start_file("preview.png", stored).map_err(err("zip"))?;
            zw.write_all(p).map_err(err("zip"))?;
        }
        let mut scratch = Box::new([0u8; TILE_BYTES]);
        for l in &doc.layers {
            if let Some(s) = &l.static_surf {
                zw.start_file(format!("surf/{}/static.bin", l.id), opts).map_err(err("zip"))?;
                write_hot_surface(&mut zw, s)?;
            }
            if let Some(m) = &l.mask {
                zw.start_file(format!("layers/{}/mask.bin", l.id), opts).map_err(err("zip"))?;
                write_hot_surface(&mut zw, m)?;
            }
            for (cid, c) in &l.cels {
                zw.start_file(format!("surf/{}/cel_{}.bin", l.id, cid), opts).map_err(err("zip"))?;
                write_cel_ref(&mut zw, c, &mut scratch)?;
                if let Some(v) = c.vector() {
                    zw.start_file(format!("vec/{}/cel_{}.json", l.id, cid), opts).map_err(err("zip"))?;
                    serde_json::to_writer(&mut zw, v).map_err(err("vector"))?;
                }
            }
            if let Some(v) = &l.static_vector {
                zw.start_file(format!("vec/{}/static.json", l.id), opts).map_err(err("zip"))?;
                serde_json::to_writer(&mut zw, v).map_err(err("vector"))?;
            }
        }
        zw.finish().map_err(err("zip"))?.flush().map_err(err("zip"))?;
        std::fs::rename(&tmp, path).map_err(err("renombrar"))
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res?;
    Ok(t0.elapsed().as_secs_f32() * 1000.0)
}

/// Rutas de imagen de la mesa de luz: dentro de la carpeta del proyecto se guardan relativas (con
/// `/`), así el proyecto se puede mover con sus referencias; fuera, absolutas.
fn relativize_image_paths(lt: &mut crate::document::LightTable, base: Option<&Path>) {
    let Some(base) = base.filter(|b| !b.as_os_str().is_empty()) else { return };
    for e in lt.general.iter_mut().chain(lt.per_cel.values_mut().flatten()) {
        if let crate::document::LtSource::Image { path } = &mut e.source {
            if let Ok(rel) = Path::new(path.as_str()).strip_prefix(base) {
                *path = rel.to_string_lossy().replace('\\', "/");
            }
        }
    }
}

/// Al abrir, las rutas relativas se resuelven contra la carpeta del proyecto (en memoria son
/// siempre absolutas).
fn resolve_image_paths(lt: &mut crate::document::LightTable, base: Option<&Path>) {
    let Some(base) = base else { return };
    for e in lt.general.iter_mut().chain(lt.per_cel.values_mut().flatten()) {
        if let crate::document::LtSource::Image { path } = &mut e.source {
            if Path::new(path.as_str()).is_relative() {
                // Por componentes: separadores nativos, igual que las rutas que da el diálogo.
                let rel: std::path::PathBuf = Path::new(path.as_str()).components().collect();
                *path = base.join(rel).to_string_lossy().into_owned();
            }
        }
    }
}

/// True when the filename ends with `.oniri`, `.oniri.zip`, or a browser-duplicate
/// `.oniri (N).zip` suffix (case-insensitive).
pub fn is_oniri_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let lo = name.to_ascii_lowercase();
    if lo.ends_with(".oniri") || lo.ends_with(".oniri.zip") {
        return true;
    }
    if let Some(stem) = lo.strip_suffix(".zip").and_then(|s| s.strip_suffix(')')) {
        if let Some((base, num)) = stem.rsplit_once('(') {
            if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                return base.trim_end().ends_with(".oniri");
            }
        }
    }
    false
}

/// Returns `""` when `manifest.json` is at the ZIP root, or `"<dir>/"` when wrapped in a single
/// top-level folder (e.g. re-zipped after extraction).
fn detect_zip_prefix<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>) -> String {
    if zip.by_name("manifest.json").is_ok() {
        return String::new();
    }
    for i in 0..zip.len() {
        if let Ok(entry) = zip.by_index(i) {
            if let Some(prefix) = entry.name().strip_suffix("manifest.json") {
                if prefix.ends_with('/') && prefix.matches('/').count() == 1 {
                    return prefix.to_string();
                }
            }
        }
    }
    String::new()
}

/// Checks whether `path` is a ZIP archive containing an Oniri `manifest.json`.
pub fn is_oniri_archive(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else { return false };
    let Ok(mut zip) = ZipArchive::new(std::io::BufReader::new(file)) else { return false };
    let prefix = detect_zip_prefix(&mut zip);
    let Ok(entry) = zip.by_name(&format!("{prefix}manifest.json")) else { return false };
    let mut bytes = Vec::with_capacity(entry.size().min(1024 * 1024) as usize);
    if entry.take(1024 * 1024).read_to_end(&mut bytes).is_err() {
        return false;
    }
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| v.get("format").and_then(|f| f.as_str()).map(|s| s == FORMAT))
        .unwrap_or(false)
}

/// Reads `preview.png` from an `.oniri`, `.oniri.zip`, or Oniri-project `.zip` archive.
pub fn read_preview_png(path: &Path) -> Option<Vec<u8>> {
    const MAX_PREVIEW_BYTES: u64 = 4 * 1024 * 1024;
    let file = std::fs::File::open(path).ok()?;
    let mut zip = ZipArchive::new(std::io::BufReader::new(file)).ok()?;
    let prefix = detect_zip_prefix(&mut zip);
    let entry = zip.by_name(&format!("{prefix}preview.png")).ok()?;
    let mut bytes = Vec::with_capacity(entry.size().min(MAX_PREVIEW_BYTES) as usize);
    entry.take(MAX_PREVIEW_BYTES).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn read_json_entry<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Vec<u8>, String> {
    let f = zip.by_name(name).map_err(|e| format!("falta {name}: {e}"))?;
    let mut v = Vec::with_capacity(f.size().min(MAX_JSON_BYTES) as usize);
    f.take(MAX_JSON_BYTES + 1).read_to_end(&mut v).map_err(err("leer zip"))?;
    if v.len() as u64 > MAX_JSON_BYTES {
        return Err(format!("{name} supera el límite de {} MiB", MAX_JSON_BYTES / (1024 * 1024)));
    }
    Ok(v)
}

fn read_surface_entry<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>, name: &str, w: u32, h: u32) -> Result<TiledSurface, String> {
    let mut f = zip.by_name(name).map_err(|e| format!("falta {name}: {e}"))?;
    decode_surface_reader(w, h, &mut f)
}

/// Carga un proyecto. Devuelve (documento, fps, rango de reproducción, ms); el documento sale con
/// sus rangos ya puestos.
pub fn load_project(path: &Path) -> Result<(Document, u32, FrameRange, f32), String> {
    let t0 = Instant::now();
    let file = std::fs::File::open(path).map_err(err("abrir"))?;
    let mut zip = ZipArchive::new(std::io::BufReader::new(file)).map_err(err("zip inválido"))?;
    let prefix = detect_zip_prefix(&mut zip);
    let base = path.parent();
    let m: Manifest = serde_json::from_slice(&read_json_entry(&mut zip, &format!("{prefix}manifest.json"))?).map_err(err("manifest"))?;
    if m.format != FORMAT {
        return Err("no es un proyecto de Oniri".into());
    }
    if m.version > VERSION_VECTOR {
        return Err(format!("versión {} no soportada", m.version));
    }
    check_load_size(m.width, m.height).map_err(|e| format!("tamaño de documento inválido: {e}"))?;
    let mut layers = Vec::with_capacity(m.layers.len());
    let mut hot_total = 0usize;
    for lm in m.layers {
        let mut l = Layer::new(lm.id, lm.name, lm.animated);
        l.visible = lm.visible;
        l.opacity = lm.opacity;
        let fallback = if lm.folder { BlendMode::PassThrough } else { BlendMode::Normal };
        l.blend = blend_table(lm.folder).get(lm.blend).copied().unwrap_or(fallback);
        l.folder = lm.folder;
        l.parent = lm.parent;
        l.expanded = lm.expanded;
        l.mask_enabled = lm.mask_enabled;
        l.text = lm.text;
        l.onion = lm.onion;
        l.lt = lm.light_table.sanitized();
        l.motion = lm.motion;
        sanitize_motion(&mut l.motion);
        l.motion_parent = lm.motion_parent;
        l.vector = lm.vector;
        l.vector_tween = lm.vector_tween.into_iter().map(|(k, v)| (k, v.sanitized())).collect();
        resolve_image_paths(&mut l.lt, base);
        if lm.mask {
            l.mask = Some(read_surface_entry(&mut zip, &format!("{prefix}layers/{}/mask.bin", lm.id), m.width, m.height)?);
        }
        l.clip_below = lm.clip_below;
        l.lock_alpha = lm.lock_alpha;
        l.locked = lm.locked;
        l.reference = lm.reference;
        l.draft = lm.draft;
        l.color_tag = lm.color_tag;
        l.paper = lm.paper;
        l.next_cel = lm.next_cel;
        l.exposure = lm.exposure.into_iter().collect::<BTreeMap<_, _>>();
        if lm.has_static && !lm.folder {
            l.static_surf = Some(read_surface_entry(&mut zip, &format!("{prefix}surf/{}/static.bin", lm.id), m.width, m.height)?);
        }
        if lm.vector && !lm.animated {
            if let Ok(vd) = read_json_entry(&mut zip, &format!("{prefix}vec/{}/static.json", lm.id)) {
                if let Ok(mut draw) = serde_json::from_slice::<VectorDrawing>(&vd) {
                    draw.touch();
                    l.static_vector = Some(draw);
                }
            }
        }
        for c in lm.cels {
            let surf = read_surface_entry(&mut zip, &format!("{prefix}surf/{}/cel_{}.bin", lm.id, c.id), m.width, m.height)?;
            let mut cel = Cel::new(c.name, surf);
            if lm.vector {
                if let Ok(vd) = read_json_entry(&mut zip, &format!("{prefix}vec/{}/cel_{}.json", lm.id, c.id)) {
                    if let Ok(mut draw) = serde_json::from_slice::<VectorDrawing>(&vd) {
                        draw.touch();
                        cel.set_vector(Some(draw));
                    }
                }
            }
            // Superado el presupuesto de cels calientes, el resto se comprime al cargar.
            hot_total += cel.hot_bytes();
            if hot_total > crate::document::DEFAULT_CEL_BUDGET {
                cel.pack();
            }
            l.cels.insert(c.id, cel);
        }
        // Tablas de cel de dibujos que ya no existen: fuera.
        l.lt.per_cel.retain(|k, _| l.cels.contains_key(k));
        layers.push(l);
    }
    // Antes de la v5 el inicio no pasaba de 1 ni el fin bajaba de 1.
    let range = if m.version < VERSION_RANGES {
        FrameRange::new(m.start_frame.min(1), m.total_frames.max(1))
    } else {
        FrameRange::new(m.start_frame, m.total_frames)
    };
    let export = m.export_range.map(|(a, b)| FrameRange::new(a, b));
    let mut doc = Document::from_layers(m.width, m.height, layers, m.active, m.frame.clamp(MIN_START_FRAME, MAX_FRAME));
    doc.init_ranges(Ranges { playback: range, export });
    if let Some(v) = &m.doc_meta {
        doc.set_meta(DocMeta::from_json(v));
    }
    if let Some(mut cam) = m.camera {
        cam.sanitize();
        cam.preview = false;
        doc.camera = cam;
    }
    if !m.armatures.is_empty() {
        doc.set_loaded_armatures(m.armatures);
    }
    doc.composite_dirty();
    Ok((doc, m.fps.max(1), range, t0.elapsed().as_secs_f32() * 1000.0))
}

// ---------------------------------------------------------------------------
// Exportación
// ---------------------------------------------------------------------------

/// Oculta las capas borrador, el papel cebolla y la mesa de luz, ejecuta `f` y restaura todo.
fn with_export_state<T>(doc: &mut Document, f: impl FnOnce(&mut Document) -> Result<T, String>) -> Result<T, String> {
    let saved_frame = doc.frame;
    let drafts: Vec<(usize, bool)> =
        doc.layers.iter().enumerate().filter(|(_, l)| l.draft).map(|(i, l)| (i, l.visible)).collect();
    for (i, _) in &drafts {
        doc.layers[*i].visible = false;
    }
    let onion = doc.onion.enabled;
    doc.onion.enabled = false;
    let light = doc.light_table_enabled;
    doc.light_table_enabled = false;
    let r = f(doc);
    doc.onion.enabled = onion;
    doc.light_table_enabled = light;
    for (i, v) in drafts {
        doc.layers[i].visible = v;
    }
    doc.set_frame(saved_frame);
    doc.mark_all_dirty();
    doc.composite_dirty();
    r
}

fn render_frame(doc: &mut Document, f: i32) {
    doc.set_frame(f);
    doc.mark_all_dirty();
    doc.composite_dirty();
}

/// Píxeles a exportar de la composición actual: todo el lienzo (sin copiar) o el recorte del
/// marco de salida, reutilizando `scratch`. Devuelve (píxeles, ancho, alto).
fn export_pixels<'a>(doc: &'a Document, scratch: &'a mut Vec<u8>) -> (&'a [u8], u32, u32) {
    let r = doc.export_rect();
    if r == [0, 0, doc.width, doc.height] {
        return (&doc.composite, doc.width, doc.height);
    }
    doc.copy_composite_rect(r, scratch);
    (scratch, r[2] - r[0], r[3] - r[1])
}

/// El formato GIF guarda el tamaño en 16 bits: mejor un error que un archivo truncado.
fn check_gif_size(w: u32, h: u32) -> Result<(), String> {
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err(format!("GIF admite como máximo {} px por lado ({w}×{h})", u16::MAX));
    }
    Ok(())
}

/// Exporta `range` como `base_name_0001.png`, ... (numeración consecutiva desde 0001, aunque
/// `range` empiece en un frame <= 0). Con marco de salida de animación se recorta a él.
/// Devuelve los milisegundos empleados.
pub fn export_png_sequence(dir: &Path, base_name: &str, doc: &mut Document, range: FrameRange) -> Result<f32, String> {
    let t0 = Instant::now();
    std::fs::create_dir_all(dir).map_err(err("crear carpeta"))?;
    with_export_state(doc, |doc| {
        let mut scratch = Vec::new();
        for (n, f) in (1u32..).zip(range.frames()) {
            render_frame(doc, f);
            let path = dir.join(format!("{base_name}_{n:04}.png"));
            let (px, w, h) = export_pixels(doc, &mut scratch);
            image::save_buffer(&path, px, w, h, image::ExtendedColorType::Rgba8)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    })?;
    Ok(t0.elapsed().as_secs_f32() * 1000.0)
}

/// Exporta el frame actual como PNG (sin papel cebolla ni capas borrador), recortado al marco
/// de salida si lo hay.
pub fn export_frame_png(path: &Path, doc: &mut Document) -> Result<(), String> {
    with_export_state(doc, |doc| {
        let f = doc.frame;
        render_frame(doc, f);
        let mut scratch = Vec::new();
        let (px, w, h) = export_pixels(doc, &mut scratch);
        image::save_buffer_with_format(path, px, w, h, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
            .map_err(|e| format!("{}: {e}", path.display()))
    })
}

/// Exporta un GIF animado en bucle infinito. Devuelve los milisegundos empleados.
pub fn export_gif(path: &Path, doc: &mut Document, range: FrameRange, fps: u32) -> Result<f32, String> {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, RgbaImage};
    let t0 = Instant::now();
    // Antes de crear el archivo, para no dejar uno vacío.
    let r = doc.export_rect();
    check_gif_size(r[2] - r[0], r[3] - r[1])?;
    let file = std::fs::File::create(path).map_err(err("crear archivo"))?;
    let mut enc = GifEncoder::new_with_speed(std::io::BufWriter::new(file), 10);
    enc.set_repeat(Repeat::Infinite).map_err(err("gif"))?;
    let delay_ms = (1000.0 / fps.max(1) as f32).round() as u32;
    with_export_state(doc, |doc| {
        for f in range.frames() {
            render_frame(doc, f);
            // El codificador consume el búfer: se copia ya recortado.
            let mut px = Vec::new();
            doc.copy_composite_rect(r, &mut px);
            let img = RgbaImage::from_raw(r[2] - r[0], r[3] - r[1], px).ok_or("búfer inválido")?;
            let frame = Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(delay_ms, 1));
            enc.encode_frame(frame).map_err(err("gif"))?;
        }
        Ok(())
    })?;
    Ok(t0.elapsed().as_secs_f32() * 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::TILE;

    fn paint(s: &mut TiledSurface, x: u32, y: u32, c: [u8; 4]) {
        let t = s.tile_index(x, y);
        let tile = s.tile_mut_or_create(t);
        let i = (((y % TILE) * TILE + x % TILE) * 4) as usize;
        tile[i..i + 4].copy_from_slice(&c);
    }

    fn sample_doc(w: u32, h: u32) -> Document {
        let mut doc = Document::new(w, h);
        {
            let l = &mut doc.layers[1];
            l.name = "Anim".into();
            l.blend = BlendMode::Multiply;
            l.opacity = 0.5;
            l.draft = true;
            l.color_tag = Some([1, 2, 3]);
            let mut a = TiledSurface::new(w, h);
            paint(&mut a, 10, 10, [255, 0, 0, 255]);
            let mut b = TiledSurface::new(w, h);
            paint(&mut b, w - 1, h - 1, [0, 255, 0, 200]);
            l.cels.insert(1, Cel::new("uno".into(), a));
            l.cels.insert(2, Cel::new("dos".into(), b));
            l.next_cel = 3;
            l.exposure.insert(1, Some(1));
            l.exposure.insert(3, None); // hueco
            l.exposure.insert(5, Some(2));
        }
        doc.add_layer(false);
        let l = doc.layers.last_mut().unwrap();
        l.name = "Estática".into();
        l.blend = BlendMode::Screen;
        l.lock_alpha = true;
        let mut s = TiledSurface::new(w, h);
        paint(&mut s, 70, 5, [9, 8, 7, 255]);
        l.static_surf = Some(s);
        doc.mark_all_dirty();
        doc.composite_dirty();
        doc
    }

    #[test]
    fn roundtrip() {
        let doc = sample_doc(200, 150);
        let dir = std::env::temp_dir().join(format!("oniri_io_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.oniri");
        save_project(&p, &doc, 24, FrameRange::new(1, 10)).unwrap();
        let (d2, fps, range, _) = load_project(&p).unwrap();
        assert_eq!((fps, range), (24, FrameRange::new(1, 10)));
        assert_eq!(d2.layers.len(), doc.layers.len());
        for (a, b) in doc.layers.iter().zip(d2.layers.iter()) {
            assert_eq!(
                (a.id, &a.name, a.blend, a.opacity, a.draft, a.color_tag, a.paper, a.lock_alpha, a.animated, a.next_cel),
                (b.id, &b.name, b.blend, b.opacity, b.draft, b.color_tag, b.paper, b.lock_alpha, b.animated, b.next_cel)
            );
            assert_eq!(a.exposure, b.exposure);
            assert_eq!(a.cels.len(), b.cels.len());
            for (id, c) in &a.cels {
                let c2 = &b.cels[id];
                assert_eq!(c.name, c2.name);
                assert_eq!(c.surf().to_rgba(), c2.surf().to_rgba());
            }
            assert_eq!(a.static_surf.as_ref().map(|s| s.to_rgba()), b.static_surf.as_ref().map(|s| s.to_rgba()));
        }
        assert_eq!(d2.layers[1].cel_at(3), None);
        assert_eq!(d2.layers[1].cel_at(6), Some(2));
        assert_eq!(doc.composite, d2.composite);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Documento con carpeta (Multiply, plegada, con máscara), capas con máscara (una apagada).
    fn tree_doc(w: u32, h: u32) -> Document {
        let mut doc = sample_doc(w, h);
        let base = doc.layers.len() - 1;
        doc.active = base;
        doc.group_active_into_folder(); // carpeta sobre la capa estática
        let outer = doc.active;
        doc.layers[outer].blend = BlendMode::Multiply;
        doc.layers[outer].opacity = 0.8;
        doc.layers[outer].expanded = false;
        doc.add_layer(false);
        let new_idx = doc.active;
        let folder_idx = doc.layers.iter().position(|l| l.folder).unwrap();
        doc.move_layer_into(new_idx, folder_idx).unwrap(); // hija de la carpeta
        let inner = doc.active;
        doc.layers[inner].name = "Dentro".into();
        let mut s = TiledSurface::new(w, h);
        paint(&mut s, 3, 4, [200, 100, 50, 255]);
        paint(&mut s, 100, 100, [10, 200, 50, 255]);
        doc.layers[inner].static_surf = Some(s);
        let mut m = TiledSurface::new(w, h);
        paint(&mut m, 3, 4, [0, 0, 0, 255]);
        paint(&mut m, 100, 100, [0, 0, 0, 128]);
        doc.layers[inner].mask = Some(m);
        let mut m2 = TiledSurface::new(w, h);
        paint(&mut m2, 70, 5, [0, 0, 0, 255]);
        doc.layers[1].mask = Some(m2);
        doc.layers[1].mask_enabled = false;
        let mut m3 = TiledSurface::new(w, h);
        paint(&mut m3, 100, 100, [0, 0, 0, 255]);
        let outer = doc.layers.iter().position(|l| l.folder).unwrap();
        doc.layers[outer].mask = Some(m3);
        doc.mark_all_dirty();
        doc.composite_dirty();
        doc
    }

    #[test]
    fn roundtrip_folders_and_masks() {
        let mut doc = tree_doc(200, 150);
        // Segunda carpeta (pass-through) anidada: agrupa "Dentro" dentro de otra carpeta.
        doc.active = doc.layers.iter().position(|l| l.name == "Dentro").unwrap();
        doc.group_active_into_folder();
        let nested = doc.active;
        assert_eq!(doc.layers[nested].blend, BlendMode::PassThrough);
        doc.mark_all_dirty();
        doc.composite_dirty();
        assert_eq!(doc.layers.iter().filter(|l| l.folder).count(), 2);
        assert!((0..doc.layers.len()).any(|i| doc.depth(i) == 2));
        let dir = std::env::temp_dir().join(format!("oniri_io_tree_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.oniri");
        save_project(&p, &doc, 24, FrameRange::new(1, 10)).unwrap();
        let (d2, _, _, _) = load_project(&p).unwrap();
        assert_eq!(d2.layers.len(), doc.layers.len());
        for (i, (a, b)) in doc.layers.iter().zip(d2.layers.iter()).enumerate() {
            assert_eq!(
                (a.id, &a.name, a.blend, a.opacity, a.folder, a.parent, a.expanded, a.mask_enabled),
                (b.id, &b.name, b.blend, b.opacity, b.folder, b.parent, b.expanded, b.mask_enabled)
            );
            assert_eq!(doc.depth(i), d2.depth(i));
            assert_eq!(a.mask.as_ref().map(|s| s.to_rgba()), b.mask.as_ref().map(|s| s.to_rgba()));
            assert_eq!(a.static_surf.as_ref().map(|s| s.to_rgba()), b.static_surf.as_ref().map(|s| s.to_rgba()));
        }
        assert!(d2.layers.iter().any(|l| l.folder && l.blend == BlendMode::PassThrough));
        assert!(d2.layers.iter().any(|l| l.folder && l.blend == BlendMode::Multiply && !l.expanded));
        assert!(d2.layers.iter().any(|l| l.mask.is_some() && !l.mask_enabled));
        assert_eq!(doc.composite, d2.composite);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_composites_folders_and_masks() {
        let mut doc = tree_doc(128, 128);
        let mut plain = tree_doc(128, 128);
        for d in [&mut doc, &mut plain] {
            d.layers[1].draft = false; // los borradores se excluyen al exportar
        }
        for l in plain.layers.iter_mut() {
            l.mask = None;
        }
        let dir = std::env::temp_dir().join(format!("oniri_exp_tree_{}", std::process::id()));
        export_png_sequence(&dir, "t", &mut doc, FrameRange::new(1, 1)).unwrap();
        export_png_sequence(&dir, "u", &mut plain, FrameRange::new(1, 1)).unwrap();
        let a = image::open(dir.join("t_0001.png")).unwrap().to_rgba8();
        let b = image::open(dir.join("u_0001.png")).unwrap().to_rgba8();
        // El export usa el compositor del documento (con carpetas y máscaras).
        assert_eq!(a.as_raw(), &doc.composite);
        assert_ne!(a.as_raw(), b.as_raw());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_restores_state() {
        let mut doc = sample_doc(128, 64);
        doc.set_frame(2);
        let dir = std::env::temp_dir().join(format!("oniri_exp_test_{}", std::process::id()));
        export_png_sequence(&dir, "s", &mut doc, FrameRange::new(1, 3)).unwrap();
        assert!(dir.join("s_0003.png").exists());
        assert_eq!(doc.frame, 2);
        assert!(doc.layers[1].draft && doc.layers[1].visible);
        let gif = dir.join("a.gif");
        export_gif(&gif, &mut doc, FrameRange::new(1, 3), 12).unwrap();
        assert!(std::fs::metadata(&gif).unwrap().len() > 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_never_includes_onion_skin() {
        let mut doc = sample_doc(128, 64);
        let l = 1;
        doc.active = l;
        doc.layers[l].draft = false;
        doc.layers[l].blend = BlendMode::Normal;
        doc.layers[l].opacity = 1.0;
        doc.onion.prev_count = 3;
        doc.onion.next_count = 3;
        doc.set_frame(3); // hueco entre el cel 1 y el 2: ambos se ven como papel cebolla
        doc.mark_all_dirty();
        doc.composite_dirty();
        assert!(!doc.onion_plan().is_empty());
        let with_onion = doc.composite.clone();
        let seen = with_export_state(&mut doc, |d| {
            assert!(!d.onion.enabled && d.onion_plan().is_empty());
            render_frame(d, 3);
            Ok(d.composite.clone())
        })
        .unwrap();
        assert_ne!(seen, with_onion, "sin papel cebolla la composición cambia");
        assert!(doc.onion.enabled, "se restaura");
        // La secuencia exportada tampoco lo lleva: coincide con el fotograma sin papel cebolla.
        let dir = std::env::temp_dir().join(format!("oniri_onion_exp_{}", std::process::id()));
        export_png_sequence(&dir, "s", &mut doc, FrameRange::new(3, 3)).unwrap();
        let png = image::open(dir.join("s_0001.png")).unwrap().to_rgba8();
        assert_eq!(png.as_raw(), &seen);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn layer_onion_flag_is_optional_and_not_a_content_change() {
        let mut doc = sample_doc(128, 64);
        let range = FrameRange::new(1, 4);
        let before = content_fingerprint(&doc, 12, range);
        doc.set_layer_onion(1, true, false);
        assert_eq!(content_fingerprint(&doc, 12, range), before, "marcar pistas no ensucia el documento");
        let dir = std::env::temp_dir().join(format!("oniri_onion_flag_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("o.oniri");
        save_project(&p, &doc, 12, range).unwrap();
        let json = manifest_json(&p);
        assert_eq!(json["layers"][1]["onion"], serde_json::json!(true));
        assert!(json["layers"][0].get("onion").is_none(), "falso = no se escribe");
        assert_eq!(json["version"].as_u64(), Some(3), "no cambia la versión");
        let (d2, ..) = load_project(&p).unwrap();
        assert!(d2.layers[1].onion && !d2.layers[0].onion);
        // Un archivo sin la clave (otra versión de la app) carga con todo desmarcado.
        let old = dir.join("old.oniri");
        rewrite_manifest(&p, &old, |v| {
            for l in v["layers"].as_array_mut().unwrap() {
                l.as_object_mut().unwrap().remove("onion");
            }
        });
        let (d3, ..) = load_project(&old).unwrap();
        assert!(d3.layers.iter().all(|l| !l.onion));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(test)]
    fn read_entry<R: Read + std::io::Seek>(zip: &mut ZipArchive<R>, name: &str) -> Result<Vec<u8>, String> {
        let mut f = zip.by_name(name).map_err(|e| format!("falta {name}: {e}"))?;
        let mut v = Vec::with_capacity(f.size() as usize);
        f.read_to_end(&mut v).map_err(err("leer zip"))?;
        Ok(v)
    }

    /// Reescribe `manifest.json` de un `.oniri` aplicando `edit` (para simular otros archivos).
    fn rewrite_manifest(src: &Path, dst: &Path, edit: impl Fn(&mut serde_json::Value)) {
        let mut zip = ZipArchive::new(std::fs::File::open(src).unwrap()).unwrap();
        let mut zw = ZipWriter::new(std::fs::File::create(dst).unwrap());
        let names: Vec<String> = zip.file_names().map(String::from).collect();
        for name in names {
            let mut data = read_entry(&mut zip, &name).unwrap();
            if name == "manifest.json" {
                let mut v: serde_json::Value = serde_json::from_slice(&data).unwrap();
                edit(&mut v);
                data = serde_json::to_vec(&v).unwrap();
            }
            zw.start_file(name, SimpleFileOptions::default()).unwrap();
            zw.write_all(&data).unwrap();
        }
        zw.finish().unwrap();
    }

    fn manifest_json(p: &Path) -> serde_json::Value {
        let mut zip = ZipArchive::new(std::fs::File::open(p).unwrap()).unwrap();
        serde_json::from_slice(&read_entry(&mut zip, "manifest.json").unwrap()).unwrap()
    }

    #[test]
    fn preroll_roundtrip_and_old_files() {
        let mut doc = sample_doc(128, 64);
        doc.layers[1].exposure.insert(-3, Some(2));
        doc.set_frame(-3);
        let dir = std::env::temp_dir().join(format!("oniri_preroll_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("n.oniri");
        save_project(&p, &doc, 24, FrameRange::new(-3, 10)).unwrap();
        assert_eq!(manifest_json(&p)["version"], 4);
        let (d2, _, range, _) = load_project(&p).unwrap();
        assert_eq!(range, FrameRange::new(-3, 10));
        assert_eq!(d2.frame, -3);
        assert_eq!(d2.layers[1].exposure, doc.layers[1].exposure);
        // Sin pre-roll se sigue escribiendo v3; las claves ocultas se conservan.
        let q = dir.join("v3.oniri");
        save_project(&q, &doc, 24, FrameRange::new(1, 10)).unwrap();
        assert_eq!(manifest_json(&q)["version"], 3);
        // El cabezal puede quedar fuera del rango de reproducción.
        let (d3, ..) = load_project(&q).unwrap();
        assert_eq!(d3.frame, -3);
        assert_eq!(d3.layers[1].exposure, doc.layers[1].exposure);
        // Archivo antiguo: v2 sin `start_frame`.
        let old = dir.join("old.oniri");
        rewrite_manifest(&q, &old, |v| {
            v["version"] = serde_json::json!(2);
            v.as_object_mut().unwrap().remove("start_frame");
        });
        let (_, _, range, _) = load_project(&old).unwrap();
        assert_eq!(range, FrameRange::new(1, 10));
        // Valores fuera de rango se recortan; una versión futura se rechaza.
        let bad = dir.join("bad.oniri");
        rewrite_manifest(&p, &bad, |v| {
            v["start_frame"] = serde_json::json!(-9999);
            v["frame"] = serde_json::json!(500);
        });
        let (d4, _, range, _) = load_project(&bad).unwrap();
        assert_eq!((range.start, d4.frame), (crate::document::MIN_START_FRAME, 500));
        rewrite_manifest(&p, &bad, |v| v["version"] = serde_json::json!(VERSION_VECTOR + 1));
        assert!(load_project(&bad).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn ranges_roundtrip_bumps_version_only_when_needed() {
        let mut doc = sample_doc(128, 64);
        doc.layers[1].exposure.insert(-7, Some(2));
        let dir = std::env::temp_dir().join(format!("oniri_ranges_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("r.oniri");
        let cases = [
            (FrameRange::new(1, 24), None, 3),
            (FrameRange::new(-5, 24), None, 4),
            (FrameRange::new(8, 20), None, 5),
            (FrameRange::new(-20, -4), None, 5),
            (FrameRange::new(1, 24), Some(FrameRange::new(-7, 3)), 5),
        ];
        for (playback, export, version) in cases {
            doc.init_ranges(Ranges { playback, export });
            save_project(&p, &doc, 24, playback).unwrap();
            let m = manifest_json(&p);
            assert_eq!(m["version"], version, "{playback:?} {export:?}");
            assert_eq!(m.get("export_range").is_some(), export.is_some());
            let (d, _, range, _) = load_project(&p).unwrap();
            assert_eq!((range, d.ranges()), (playback, Ranges { playback, export }));
            // El contenido fuera del rango se conserva.
            assert_eq!(d.layers[1].exposure, doc.layers[1].exposure);
            assert!(!d.can_undo());
        }
        // Archivos v3 / v4: se leen con los límites de entonces (inicio <= 1, fin >= 1).
        let old = dir.join("old.oniri");
        for version in [3, 4] {
            rewrite_manifest(&p, &old, |v| {
                v["version"] = serde_json::json!(version);
                v["start_frame"] = serde_json::json!(7);
                v["total_frames"] = serde_json::json!(0);
                v.as_object_mut().unwrap().remove("export_range");
            });
            let (d, _, range, _) = load_project(&old).unwrap();
            assert_eq!((range, d.ranges().export), (FrameRange::new(1, 1), None));
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_uses_the_export_range() {
        let mut doc = sample_doc(128, 64);
        doc.init_ranges(Ranges { playback: FrameRange::new(1, 12), export: Some(FrameRange::new(-2, 1)) });
        let dir = std::env::temp_dir().join(format!("oniri_exp_range_{}", std::process::id()));
        let range = doc.export_range();
        export_png_sequence(&dir, "e", &mut doc, range).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 4);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn preroll_export_numbers_from_one() {
        let mut doc = sample_doc(128, 64);
        let dir = std::env::temp_dir().join(format!("oniri_preroll_exp_{}", std::process::id()));
        let range = FrameRange::new(-2, 3);
        export_png_sequence(&dir, "s", &mut doc, range).unwrap();
        assert_eq!(range.count(), 6);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 6);
        assert!((1..=6).all(|n| dir.join(format!("s_{n:04}.png")).exists()));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn meta_doc() -> Document {
        use crate::document::{ColorMode, DocKind, NewDocSettings, PageGuides};
        Document::with_settings(&NewDocSettings {
            width: 128,
            height: 96,
            paper: None,
            meta: DocMeta {
                kind: DocKind::Animation,
                dpi: 144.0,
                color_mode: ColorMode::Gray,
                guides: PageGuides { output_frame: Some([16, 8, 80, 56]), title_safe: Some([20, 12, 76, 52]), ..Default::default() },
            },
            animated: true,
        })
        .unwrap()
    }

    #[test]
    fn doc_meta_roundtrip_old_and_malformed() {
        let doc = meta_doc();
        let dir = std::env::temp_dir().join(format!("oniri_meta_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("m.oniri");
        save_project(&p, &doc, 12, FrameRange::new(1, 4)).unwrap();
        let json = manifest_json(&p);
        assert_eq!((json["version"].as_u64(), json["doc_meta"]["kind"].as_str()), (Some(3), Some("animation")));
        let (d2, ..) = load_project(&p).unwrap();
        assert_eq!(d2.meta(), doc.meta());
        assert!(!d2.layers[0].visible);
        // Por defecto no se escribe la clave.
        let q = dir.join("def.oniri");
        save_project(&q, &Document::new(64, 64), 12, FrameRange::new(1, 4)).unwrap();
        assert!(manifest_json(&q).get("doc_meta").is_none());
        // Archivo antiguo sin `doc_meta`.
        let bad = dir.join("bad.oniri");
        rewrite_manifest(&p, &bad, |v| {
            v.as_object_mut().unwrap().remove("doc_meta");
        });
        assert_eq!(*load_project(&bad).unwrap().0.meta(), DocMeta::default());
        // `doc_meta` mal formado: se abre con valores por defecto en lo inválido.
        for junk in [serde_json::json!(null), serde_json::json!(42), serde_json::json!("x"), serde_json::json!([1, 2])] {
            rewrite_manifest(&p, &bad, |v| v["doc_meta"] = junk.clone());
            assert_eq!(*load_project(&bad).unwrap().0.meta(), DocMeta::default(), "{junk}");
        }
        rewrite_manifest(&p, &bad, |v| {
            v["doc_meta"]["dpi"] = serde_json::json!(-3);
            v["doc_meta"]["guides"]["output_frame"] = serde_json::json!([0, 0, 4294967295u32, 4294967295u32]);
        });
        let m = *load_project(&bad).unwrap().0.meta();
        assert_eq!((m.dpi, m.guides.output_frame, m.guides.title_safe), (1.0, None, doc.meta().guides.title_safe));
        // Tamaños fuera de límites (incluidos los que desbordarían u32).
        for (w, h) in [(0u32, 10u32), (40001, 1), (40000, 40000), (u32::MAX, u32::MAX)] {
            rewrite_manifest(&p, &bad, |v| {
                v["width"] = serde_json::json!(w);
                v["height"] = serde_json::json!(h);
            });
            assert!(load_project(&bad).is_err(), "{w}x{h}");
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_crops_to_output_frame() {
        let mut doc = meta_doc();
        let mut s = TiledSurface::new(128, 96);
        paint(&mut s, 16, 8, [255, 0, 0, 255]);
        paint(&mut s, 79, 55, [255, 255, 255, 255]);
        paint(&mut s, 15, 8, [1, 2, 3, 255]); // fuera del marco
        doc.add_image_layer("img", &s.to_rgba(), 128, 96);
        let dir = std::env::temp_dir().join(format!("oniri_crop_test_{}", std::process::id()));
        export_png_sequence(&dir, "c", &mut doc, FrameRange::new(1, 2)).unwrap();
        let a = image::open(dir.join("c_0002.png")).unwrap().to_rgba8();
        assert_eq!(a.dimensions(), (64, 48));
        assert_eq!(a.get_pixel(0, 0).0, [77, 77, 77, 255]); // en gris
        assert_eq!(a.get_pixel(63, 47).0, [255, 255, 255, 255]);
        assert_eq!(a.get_pixel(1, 0).0[3], 0);
        let gif = dir.join("c.gif");
        export_gif(&gif, &mut doc, FrameRange::new(1, 2), 12).unwrap();
        assert_eq!(image::image_dimensions(&gif).unwrap(), (64, 48));
        // La composición del documento sigue completa.
        assert_eq!(doc.composite.len(), 128 * 96 * 4);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn gif_size_limit_is_an_error() {
        assert!(check_gif_size(65535, 65535).is_ok());
        assert!(check_gif_size(65536, 1).is_err());
        assert!(check_gif_size(1, 65536).is_err());
    }

    #[test]
    fn light_table_roundtrips_is_optional_and_counts_as_content() {
        use crate::document::{LightTable, LtSource};
        let mut doc = sample_doc(128, 64);
        let range = FrameRange::new(1, 4);
        let id = doc.layers[1].id;
        doc.active = 1;
        doc.set_frame(1);
        let clean = content_fingerprint(&doc, 12, range);
        doc.lt_add(1, true, LtSource::Cel { layer_id: id, cel_id: 2 }).unwrap();
        let dir = std::env::temp_dir().join(format!("oniri_lt_io_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("ref")).unwrap();
        let img_in = dir.join("ref").join("a.png").to_string_lossy().into_owned();
        let img_out = std::env::temp_dir().join("fuera.png").to_string_lossy().into_owned();
        doc.lt_add(1, false, LtSource::Image { path: img_in.clone() }).unwrap();
        doc.lt_add(1, true, LtSource::Image { path: img_out.clone() }).unwrap();
        let with_lt = content_fingerprint(&doc, 12, range);
        assert_ne!(with_lt, clean, "la mesa de luz es contenido del documento");
        // Cambiar un valor la cambia; el interruptor de la sesión no.
        doc.light_table_enabled = false;
        assert_eq!(content_fingerprint(&doc, 12, range), with_lt);
        doc.light_table_enabled = true;
        let mut lt = doc.layers[1].lt.clone();
        lt.general[0].offset = [4.0, 2.0];
        doc.lt_apply(id, lt, true);
        assert_ne!(content_fingerprint(&doc, 12, range), with_lt);

        let p = dir.join("l.oniri");
        save_project(&p, &doc, 12, range).unwrap();
        let json = manifest_json(&p);
        assert_eq!(json["layers"][1]["light_table"]["general"][0]["source"]["Cel"]["cel_id"], serde_json::json!(2));
        assert_eq!(json["layers"][1]["light_table"]["per_cel"]["1"][0]["source"]["Image"]["path"], serde_json::json!("ref/a.png"), "dentro del proyecto: relativa");
        assert_eq!(json["layers"][1]["light_table"]["general"][1]["source"]["Image"]["path"], serde_json::json!(img_out), "fuera: absoluta");
        assert!(json["layers"][0].get("light_table").is_none(), "vacía = no se escribe");
        assert_eq!(json["version"].as_u64(), Some(3), "no cambia la versión");
        let (d2, ..) = load_project(&p).unwrap();
        assert_eq!(d2.layers[1].lt, doc.layers[1].lt, "al abrir vuelven a ser absolutas");
        assert_eq!(content_fingerprint(&d2, 12, range), content_fingerprint(&doc, 12, range), "guardar y abrir no ensucia");
        // Un archivo sin la clave (versión anterior) carga con la mesa vacía.
        let old = dir.join("old.oniri");
        rewrite_manifest(&p, &old, |v| {
            for l in v["layers"].as_array_mut().unwrap() {
                l.as_object_mut().unwrap().remove("light_table");
            }
        });
        let (d3, ..) = load_project(&old).unwrap();
        assert!(d3.layers.iter().all(|l| l.lt == LightTable::default()));
        // Valores absurdos se acotan al abrir.
        let bad = dir.join("bad.oniri");
        rewrite_manifest(&p, &bad, |v| {
            v["layers"][1]["light_table"]["general"][0]["opacity"] = serde_json::json!(9.0);
            v["layers"][1]["light_table"]["general"][0]["scale"] = serde_json::json!([0.0, 1e9]);
        });
        let (d4, ..) = load_project(&bad).unwrap();
        let e = &d4.layers[1].lt.general[0];
        assert_eq!((e.opacity, e.scale), (1.0, [crate::document::MIN_LT_SCALE, 50.0]));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn load_prunes_tables_of_missing_cels_and_preview_is_clean() {
        use crate::document::{LtEntry, LtSource, OnionColor};
        let mut doc = sample_doc(128, 64);
        doc.onion.enabled = false;
        doc.active = 1;
        doc.layers[1].draft = false;
        doc.layers[1].blend = BlendMode::Normal;
        doc.layers[1].opacity = 1.0;
        doc.set_frame(1);
        let id = doc.layers[1].id;
        doc.lt_add(1, false, LtSource::Cel { layer_id: id, cel_id: 2 }).unwrap();
        let mut lt = doc.layers[1].lt.clone();
        lt.general.push(LtEntry { opacity: 1.0, color: OnionColor::Color, ..LtEntry::new(LtSource::Cel { layer_id: id, cel_id: 2 }) });
        lt.per_cel.insert(77, vec![LtEntry::default()]); // un cel que no existe
        doc.lt_apply(id, lt, true);
        render_frame(&mut doc, 1);
        // La vista previa del archivo no lleva la mesa de luz.
        doc.light_table_enabled = true;
        let png = image::load_from_memory(&preview_png(&doc).unwrap()).unwrap().to_rgba8();
        doc.light_table_enabled = false;
        render_frame(&mut doc, 1);
        assert_eq!(png.as_raw(), &doc.composite, "vista previa == composición limpia");
        doc.light_table_enabled = true;
        let dir = std::env::temp_dir().join(format!("oniri_lt_prune_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("p.oniri");
        save_project(&p, &doc, 12, FrameRange::new(1, 4)).unwrap();
        let (d2, ..) = load_project(&p).unwrap();
        assert!(!d2.layers[1].lt.per_cel.contains_key(&77) && d2.layers[1].lt.per_cel.contains_key(&1));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn export_never_includes_light_table() {
        use crate::document::{LightTable, LtSource, OnionColor};
        let mut doc = sample_doc(128, 64);
        doc.onion.enabled = false;
        doc.active = 1;
        doc.layers[1].draft = false;
        doc.layers[1].blend = BlendMode::Normal;
        doc.layers[1].opacity = 1.0;
        doc.set_frame(1);
        let id = doc.layers[1].id;
        let mut lt = LightTable::default();
        lt.general.push(crate::document::LtEntry { opacity: 1.0, color: OnionColor::Color, ..crate::document::LtEntry::new(LtSource::Cel { layer_id: id, cel_id: 2 }) });
        doc.lt_apply(id, lt, true);
        render_frame(&mut doc, 1);
        let with_lt = doc.composite.clone();
        doc.light_table_enabled = false;
        render_frame(&mut doc, 1);
        let without = doc.composite.clone();
        doc.light_table_enabled = true;
        assert_ne!(with_lt, without, "en pantalla la mesa de luz se ve");
        let seen = with_export_state(&mut doc, |d| {
            assert!(!d.light_table_enabled && d.lt_plan_len() == 0);
            render_frame(d, 1);
            Ok(d.composite.clone())
        })
        .unwrap();
        assert_eq!(seen, without);
        assert!(doc.light_table_enabled, "se restaura");
        let dir = std::env::temp_dir().join(format!("oniri_lt_exp_{}", std::process::id()));
        export_png_sequence(&dir, "s", &mut doc, FrameRange::new(1, 1)).unwrap();
        let png = image::open(dir.join("s_0001.png")).unwrap().to_rgba8();
        assert_eq!(png.as_raw(), &without);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn timing_1080p() {
        let mut doc = Document::new(1920, 1080);
        let (w, h) = (1920, 1080);
        let l = &mut doc.layers[1];
        for k in 0..6u32 {
            let mut s = TiledSurface::new(w, h);
            for t in 0..s.tile_count() / 3 {
                let tile = s.tile_mut_or_create(t);
                for (i, p) in tile.chunks_exact_mut(4).enumerate() {
                    p.copy_from_slice(&[(i as u32 * 7 + k) as u8, (i / 64) as u8, 40, 255]);
                }
            }
            l.cels.insert(k + 1, Cel::new(k.to_string(), s));
            l.exposure.insert(k as i32 + 1, Some(k + 1));
        }
        l.next_cel = 7;
        doc.mark_all_dirty();
        doc.composite_dirty();
        let p = std::env::temp_dir().join(format!("oniri_big_{}.oniri", std::process::id()));
        let ms_s = save_project(&p, &doc, 12, FrameRange::new(1, 6)).unwrap();
        let (d2, _, _, ms_l) = load_project(&p).unwrap();
        println!("1080p save {ms_s:.0} ms, load {ms_l:.0} ms, {} bytes", std::fs::metadata(&p).unwrap().len());
        assert_eq!(d2.layers[1].cels.len(), 6);
        std::fs::remove_file(&p).ok();
    }

    #[test]
    fn motion_keys_roundtrip_and_version_six_is_written_only_with_keys() {
        use crate::document::{Ease, MotionKey};
        let mut doc = sample_doc(128, 64);
        let dir = std::env::temp_dir().join(format!("oniri_motion_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("m.oniri");
        let range = FrameRange::new(1, 24);
        save_project(&p, &doc, 24, range).unwrap();
        let m = manifest_json(&p);
        assert_eq!(m["version"], 3, "sin claves se sigue escribiendo la versión de siempre");
        assert!(m["layers"].as_array().unwrap().iter().all(|l| l.get("motion").is_none()));
        let plain = content_fingerprint(&doc, 24, range);

        let k = MotionKey { pos: [3.5, -2.0], scale: [2.0, 0.5], rot: 7.0, anchor: [10.0, 20.0], opacity: 0.25, ease: Ease::Smooth, ..MotionKey::default() };
        doc.layers[1].motion.insert(-4, k);
        doc.layers[1].motion.insert(30, MotionKey { ease: Ease::Hold, ..MotionKey::default() });
        assert_ne!(content_fingerprint(&doc, 24, range), plain, "las claves cuentan como contenido");
        // Con pre-roll y claves a la vez manda la versión de las claves, y el rango se conserva.
        for (pb, version) in [(FrameRange::new(1, 24), 6), (FrameRange::new(-5, 24), 6), (FrameRange::new(8, 20), 6)] {
            doc.init_ranges(Ranges { playback: pb, export: None });
            save_project(&p, &doc, 24, pb).unwrap();
            let m = manifest_json(&p);
            assert_eq!(m["version"], version);
            assert_eq!(m["layers"][1]["motion"]["-4"]["ease"], "Smooth");
            assert!(m["layers"][0].get("motion").is_none());
            let (d, _, r, _) = load_project(&p).unwrap();
            assert_eq!(r, pb);
            assert_eq!(d.layers[1].motion, doc.layers[1].motion);
            assert_eq!(d.layers[1].motion[&-4], k);
            assert!(d.layers[0].motion.is_empty());
            assert!(!d.can_undo());
        }
        // Una app anterior (límite 5) rechaza el archivo en vez de abrirlo sin las claves.
        assert!(VERSION_MOTION > VERSION_RANGES);
        // Un v5 sin claves sigue cargando igual.
        let old = dir.join("v5.oniri");
        rewrite_manifest(&p, &old, |v| {
            v["version"] = serde_json::json!(5);
            for l in v["layers"].as_array_mut().unwrap() {
                l.as_object_mut().unwrap().remove("motion");
            }
        });
        let (d5, ..) = load_project(&old).unwrap();
        assert!(d5.layers.iter().all(|l| l.motion.is_empty()));
        // Valores fuera de rango o frames imposibles se acotan al cargar.
        rewrite_manifest(&p, &old, |v| {
            let mo = &mut v["layers"][1]["motion"];
            mo["-4"]["opacity"] = serde_json::json!(9.0);
            mo["-4"]["scale"] = serde_json::json!([1e30, -1e30]);
            mo["99999999"] = serde_json::json!({ "rot": 1.0 });
            mo["-99999999"] = serde_json::json!({});
        });
        let (d, ..) = load_project(&old).unwrap();
        let mo = &d.layers[1].motion;
        assert_eq!(mo.len(), 2);
        assert_eq!((mo[&-4].opacity, mo[&-4].scale), (1.0, [1.0e4, -1.0e4]));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn vector_and_bones_v7_roundtrip() {
        use crate::brush::BrushPreset;
        use crate::document::vector::fit_polyline_to_stroke;
        use crate::document::{BonePose, StrokeIntent};

        let mut doc = Document::new(128, 128);
        let dir = std::env::temp_dir().join(format!("oniri_v7_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("v7.oniri");
        let range = FrameRange::new(1, 24);

        // Capa vectorial animada con dos cels y tween
        let v_idx = doc.add_vector_layer("VecAnim", true);
        doc.active = v_idx;
        doc.set_frame(1);
        let (cel1, b1, p1) = doc.begin_vector_edit(StrokeIntent::Paint).unwrap();
        let mut d1 = b1.clone();
        let st1 = fit_polyline_to_stroke(&[([10.0, 20.0], 1.0), ([90.0, 20.0], 1.0)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 6.0, None).unwrap();
        d1.push_stroke(st1.clone());
        doc.commit_vector_edit(cel1, b1, d1, p1);

        doc.set_frame(11);
        doc.auto_cel.held = crate::document::HeldFrame::NewBlank;
        let (cel2, b2, p2) = doc.begin_vector_edit(StrokeIntent::Paint).unwrap();
        let mut d2 = b2.clone();
        let mut st2 = st1;
        for pt in &mut st2.points {
            pt.pos[1] += 40.0;
            pt.handle_in[1] += 40.0;
            pt.handle_out[1] += 40.0;
        }
        d2.push_stroke(st2);
        doc.commit_vector_edit(cel2, b2, d2, p2);

        doc.set_vector_tween(v_idx, 1, Some(Ease::Linear)).unwrap();
        assert!(doc.layers[v_idx].vector_tween_at(6).is_some());

        // Horneado intermedio a cel + deshacer/rehacer
        let baked_id = doc.bake_vector_inbetween(v_idx, 6).unwrap();
        assert!(doc.layers[v_idx].cel(baked_id).unwrap().vector().is_some());
        assert!(doc.undo());
        assert!(doc.layers[v_idx].cel(baked_id).is_none());
        assert!(doc.redo());
        assert!(doc.layers[v_idx].cel(baked_id).is_some());

        // Armadura 2D + cut-out rig + auto-bind vectorial
        let arm_idx = doc.add_armature("Rig");
        let layer_id = doc.layers[v_idx].id;
        let bid = doc.mutate_armature(arm_idx, |a| {
            let b = a.add_bone("Hueso", None, [0.0, 0.0], [80.0, 0.0]);
            a.bone_mut(b).unwrap().bound_layer = Some(layer_id);
            let mut pose = BonePose::default();
            pose.rotations.insert(b, std::f32::consts::FRAC_PI_2);
            a.set_pose_key(1, pose, Ease::Smooth);
            b
        }).unwrap();
        assert!(!doc.layer_world_matrix(v_idx, 1).is_identity(), "cut-out bound_layer debe transformar la capa");
        doc.set_frame(1);
        doc.auto_bind_active_vector_layer(arm_idx, 200.0).unwrap();

        // Guardar y recargar como v7
        save_project(&p, &doc, 24, range).unwrap();
        let m = manifest_json(&p);
        assert_eq!(m["version"], 7);

        let (loaded, fps, r, _) = load_project(&p).unwrap();
        assert_eq!(fps, 24);
        assert_eq!(r, range);
        assert!(loaded.layers[v_idx].vector);
        assert_eq!(loaded.layers[v_idx].vector_tween.get(&1), Some(&Ease::Linear));
        assert_eq!(loaded.armatures.len(), 1);
        assert_eq!(loaded.armatures[0].bones[0].id, bid);
        assert_eq!(loaded.armatures[0].bones[0].bound_layer, Some(layer_id));
        let loaded_vec = loaded.layers[v_idx].cel(baked_id).unwrap().vector().unwrap();
        assert_eq!(loaded_vec.strokes.len(), 1);

        // Rasterizar capa vectorial y deshacer
        let mut d_rast = loaded;
        d_rast.active = v_idx;
        d_rast.rasterize_vector_layer().unwrap();
        assert!(!d_rast.layers[v_idx].vector);
        assert!(d_rast.undo());
        assert!(d_rast.layers[v_idx].vector);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn oniri_path_and_zip_variants() {
        assert!(is_oniri_path(Path::new("foo.oniri")));
        assert!(is_oniri_path(Path::new("foo.ONIRI")));
        assert!(is_oniri_path(Path::new("foo.oniri.zip")));
        assert!(is_oniri_path(Path::new("foo.ONIRI.ZIP")));
        assert!(is_oniri_path(Path::new("DbZombiesCap2.oniri (1).zip")));
        assert!(is_oniri_path(Path::new("foo.ONIRI (12).ZIP")));
        assert!(!is_oniri_path(Path::new("foo (1).zip")));
        assert!(!is_oniri_path(Path::new("foo.oniri (abc).zip")));
        assert!(!is_oniri_path(Path::new("foo.zip")));
        assert!(!is_oniri_path(Path::new("foo.txt")));

        let dir = std::env::temp_dir().join(format!("oniri_zip_variants_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let src = dir.join("base.oniri");
        let doc = Document::new(32, 24);
        save_project(&src, &doc, 12, FrameRange::new(1, 2)).unwrap();

        // `.oniri.zip` copy loads identically.
        let double_ext = dir.join("base.oniri.zip");
        std::fs::copy(&src, &double_ext).unwrap();
        assert!(is_oniri_archive(&double_ext));
        let (loaded, fps, range, _) = load_project(&double_ext).unwrap();
        assert_eq!((loaded.width, loaded.height, fps, range), (32, 24, 12, FrameRange::new(1, 2)));
        assert!(read_preview_png(&double_ext).is_some());

        // Plain `.zip` wrapped in a single top-level folder loads cleanly.
        let wrapped = dir.join("wrapped.zip");
        {
            let mut reader = ZipArchive::new(std::fs::File::open(&src).unwrap()).unwrap();
            let mut writer = ZipWriter::new(std::fs::File::create(&wrapped).unwrap());
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for i in 0..reader.len() {
                let mut e = reader.by_index(i).unwrap();
                let name = format!("proj/{}", e.name());
                let mut buf = Vec::new();
                e.read_to_end(&mut buf).unwrap();
                writer.start_file(name, opts).unwrap();
                writer.write_all(&buf).unwrap();
            }
            writer.finish().unwrap();
        }
        assert!(is_oniri_archive(&wrapped));
        let (loaded2, fps2, range2, _) = load_project(&wrapped).unwrap();
        assert_eq!((loaded2.width, loaded2.height, fps2, range2), (32, 24, 12, FrameRange::new(1, 2)));
        assert!(read_preview_png(&wrapped).is_some());

        // Regular non-Oniri `.zip` is rejected by `is_oniri_archive` and `load_project`.
        let plain_zip = dir.join("assets.zip");
        {
            let mut writer = ZipWriter::new(std::fs::File::create(&plain_zip).unwrap());
            let opts = SimpleFileOptions::default();
            writer.start_file("readme.txt", opts).unwrap();
            writer.write_all(b"not a project").unwrap();
            writer.finish().unwrap();
        }
        assert!(!is_oniri_archive(&plain_zip));
        assert!(load_project(&plain_zip).is_err());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn snapshot_and_write_roundtrip_without_preview() {
        let dir = std::env::temp_dir().join(format!("oniri_snap_roundtrip_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mut doc = Document::new(32, 24);
        doc.layers[1].name = "Lineart".into();
        let surf = doc.layers[1].static_surf.get_or_insert_with(|| TiledSurface::new(32, 24));
        let ti = surf.tile_index(5, 6);
        let off = ((6 % crate::tiles::TILE) * crate::tiles::TILE + (5 % crate::tiles::TILE)) as usize * 4;
        surf.tile_mut_or_create(ti)[off..off + 4].copy_from_slice(&[12, 34, 56, 255]);
        let snap = snapshot_project(None, &doc, 24, FrameRange::new(1, 12), false).unwrap();
        assert!(snap.preview_png.is_none());

        let out = dir.join("auto.oniri");
        write_snapshot(&out, &snap, None).unwrap();
        assert!(read_preview_png(&out).is_none());
        let (loaded, fps, range, _) = load_project(&out).unwrap();
        assert_eq!((loaded.width, loaded.height, fps, range), (32, 24, 24, FrameRange::new(1, 12)));
        assert_eq!(loaded.layers[1].name, "Lineart");
        assert_eq!(loaded.layers[1].static_surf.as_ref().unwrap().pixel(5, 6), [12, 34, 56, 255]);

        std::fs::remove_dir_all(&dir).ok();
    }
}
