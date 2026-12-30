//! "Archivo › Nuevo…": tipos de documento, preajustes (de fábrica y del usuario en
//! `%APPDATA%\Oniri\newdoc.json`) y el diálogo modal. Los ajustes se validan con
//! `Document::with_settings`.

use super::prelude::*;
use crate::document::{
    check_canvas_size, ColorMode, DocKind, DocMeta, FrameRange, NewDocSettings, PageGuides, MAX_DPI, MAX_PAGE_DIVISIONS, MIN_DPI,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_FRAMES: i32 = 10_000;
const MAX_FPS: u32 = 60;
/// Fps de los documentos que no son de animación.
const STILL_FPS: u32 = 12;
const MAX_LENGTH: f64 = 1_000_000.0;
const MAX_PRESET_FILE: u64 = 256 * 1024;
const MAX_PRESETS: usize = 100;
const MAX_NAME: usize = 60;

// ----- Unidades ----------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Unit {
    #[default]
    Px,
    Mm,
    Cm,
    In,
    Pt,
}

impl Unit {
    const ALL: [Unit; 5] = [Unit::Px, Unit::Mm, Unit::Cm, Unit::In, Unit::Pt];

    /// Unidades por pulgada (`None`: píxeles, dependen de la resolución).
    fn per_inch(self) -> Option<f64> {
        match self {
            Unit::Px => None,
            Unit::Mm => Some(25.4),
            Unit::Cm => Some(2.54),
            Unit::In => Some(1.0),
            Unit::Pt => Some(72.0),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Unit::Px => "px",
            Unit::Mm => "mm",
            Unit::Cm => "cm",
            Unit::In => "in",
            Unit::Pt => "pt",
        }
    }

    fn decimals(self) -> usize {
        match self {
            Unit::Px => 0,
            Unit::Mm | Unit::Pt => 2,
            Unit::Cm | Unit::In => 3,
        }
    }
}

/// Longitud tal como se escribió: cambiar la unidad mostrada no la modifica (sin deriva). Al
/// cambiar la resolución, los px se mantienen y las medidas físicas conservan su tamaño real.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Length {
    pub v: f64,
    pub unit: Unit,
}

const fn px(v: f64) -> Length {
    Length { v, unit: Unit::Px }
}

const fn mm(v: f64) -> Length {
    Length { v, unit: Unit::Mm }
}

impl Length {
    fn exact_px(self, dpi: f32) -> f64 {
        match self.unit.per_inch() {
            None => self.v,
            Some(k) => self.v * dpi as f64 / k,
        }
    }

    pub fn to_px(self, dpi: f32) -> u32 {
        self.exact_px(dpi).round().clamp(0.0, MAX_LENGTH) as u32
    }

    pub fn in_unit(self, unit: Unit, dpi: f32) -> f64 {
        if unit == self.unit {
            return self.v;
        }
        match unit.per_inch() {
            None => self.exact_px(dpi),
            Some(k) => match self.unit.per_inch() {
                Some(from) => self.v / from * k,
                None => self.v / dpi.max(MIN_DPI) as f64 * k,
            },
        }
    }

    fn sanitize(&mut self) {
        self.v = if self.v.is_finite() { self.v.clamp(0.0, MAX_LENGTH) } else { 0.0 };
    }
}

// ----- Ajustes del diálogo -----------------------------------------------------

/// Todo lo que se elige en el diálogo (también es el contenido de un preajuste).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DocSpec {
    pub kind: DocKind,
    /// Unidad mostrada.
    pub unit: Unit,
    pub dpi: f32,
    pub color_mode: ColorMode,
    pub transparent: bool,
    pub paper: [u8; 3],
    /// Lienzo (en cómic, el papel); en animación, el marco de salida.
    pub width: Length,
    pub height: Length,
    // Cómic (0 = sin guía, salvo el corte).
    pub trim_w: Length,
    pub trim_h: Length,
    pub bleed: Length,
    pub inner_w: Length,
    pub inner_h: Length,
    pub safety: Length,
    /// Webtoon: número de páginas (0 o 1 = sin líneas).
    pub pages: u32,
    /// Animación: espacio en blanco izquierda, derecha, arriba y abajo.
    pub margins: [Length; 4],
    pub title_safe: Length,
    pub fps: u32,
    pub frames: i32,
}

impl Default for DocSpec {
    fn default() -> Self {
        Self {
            kind: DocKind::Illustration,
            unit: Unit::Mm,
            dpi: 350.0,
            color_mode: ColorMode::Color,
            transparent: false,
            paper: [255, 255, 255],
            width: mm(210.0),
            height: mm(297.0),
            trim_w: px(0.0),
            trim_h: px(0.0),
            bleed: px(0.0),
            inner_w: px(0.0),
            inner_h: px(0.0),
            safety: px(0.0),
            pages: 0,
            margins: [px(0.0); 4],
            title_safe: px(0.0),
            fps: STILL_FPS,
            frames: 24,
        }
    }
}

fn is_comic(k: DocKind) -> bool {
    matches!(k, DocKind::Comic | DocKind::Manga | DocKind::Fanzine)
}

fn kind_name(k: DocKind) -> &'static str {
    match k {
        DocKind::Illustration => "Ilustración",
        DocKind::Comic => "Cómic",
        DocKind::Manga => "Manga",
        DocKind::Fanzine => "Fanzine / Doujinshi",
        DocKind::Webtoon => "Webtoon",
        DocKind::Animation => "Animación",
    }
}

const KINDS: [DocKind; 6] =
    [DocKind::Illustration, DocKind::Comic, DocKind::Manga, DocKind::Fanzine, DocKind::Webtoon, DocKind::Animation];

/// Rectángulo `w`×`h` centrado en un lienzo que lo contiene.
fn centered(cw: u32, ch: u32, w: u32, h: u32) -> [u32; 4] {
    let (x, y) = ((cw - w) / 2, (ch - h) / 2);
    [x, y, x + w, y + h]
}

/// Rectángulo reducido `m` px por cada lado (`None` si no queda área).
fn inset(r: [u32; 4], m: u32) -> Option<[u32; 4]> {
    let m2 = m.checked_mul(2)?;
    (m2 < r[2] - r[0] && m2 < r[3] - r[1]).then(|| [r[0] + m, r[1] + m, r[2] - m, r[3] - m])
}

/// Documento a crear.
#[derive(Debug)]
pub(crate) struct Plan {
    pub settings: NewDocSettings,
    pub fps: u32,
    pub frames: i32,
}

impl DocSpec {
    /// Acota los valores (preajustes leídos de disco).
    fn sanitize(&mut self) {
        let [a, b, c, d] = &mut self.margins;
        for l in [
            &mut self.width,
            &mut self.height,
            &mut self.trim_w,
            &mut self.trim_h,
            &mut self.bleed,
            &mut self.inner_w,
            &mut self.inner_h,
            &mut self.safety,
            &mut self.title_safe,
            a,
            b,
            c,
            d,
        ] {
            l.sanitize();
        }
        self.dpi = if self.dpi.is_finite() { self.dpi.clamp(MIN_DPI, MAX_DPI) } else { 72.0 };
        self.pages = self.pages.min(MAX_PAGE_DIVISIONS);
        self.fps = self.fps.clamp(1, MAX_FPS);
        self.frames = self.frames.clamp(1, MAX_FRAMES);
        if self.kind == DocKind::Webtoon {
            self.unit = Unit::Px;
        }
    }

    /// Tamaño final del lienzo en px (sin validar).
    fn canvas_px(&self) -> (u32, u32) {
        let (mut w, mut h) = (self.width.to_px(self.dpi), self.height.to_px(self.dpi));
        if self.kind == DocKind::Animation {
            let m = self.margins.map(|l| l.to_px(self.dpi));
            w = w.saturating_add(m[0]).saturating_add(m[1]);
            h = h.saturating_add(m[2]).saturating_add(m[3]);
        }
        (w, h)
    }

    /// Traduce los ajustes a un documento. No descarta guías en silencio: si una no cabe, falla.
    pub fn plan(&self) -> Result<Plan, String> {
        if !(MIN_DPI..=MAX_DPI).contains(&self.dpi) {
            return Err("La resolución debe estar entre 1 y 10000 ppp".into());
        }
        let d = self.dpi;
        let (w, h) = self.canvas_px();
        check_canvas_size(w, h)?;
        let mut guides = PageGuides::default();
        if is_comic(self.kind) {
            let (tw, th) = (self.trim_w.to_px(d), self.trim_h.to_px(d));
            if tw == 0 || th == 0 {
                return Err("El tamaño de corte debe ser mayor que cero".into());
            }
            if tw > w || th > h {
                return Err("El tamaño de corte no cabe en el papel".into());
            }
            let trim = centered(w, h, tw, th);
            guides.trim = Some(trim);
            guides.bleed = Some(self.bleed.to_px(d)).filter(|&b| b > 0);
            let (iw, ih) = (self.inner_w.to_px(d), self.inner_h.to_px(d));
            if iw != 0 || ih != 0 {
                if iw == 0 || ih == 0 {
                    return Err("El marco interior necesita ancho y alto (o cero en ambos)".into());
                }
                if iw > w || ih > h {
                    return Err("El marco interior no cabe en el papel".into());
                }
                guides.inner_border = Some(centered(w, h, iw, ih));
            }
            let s = self.safety.to_px(d);
            if s > 0 {
                guides.safety = Some(inset(trim, s).ok_or("El margen de seguridad no deja área dentro del corte")?);
            }
        }
        if self.kind == DocKind::Webtoon && self.pages > 1 {
            guides.page_divisions = Some(self.pages);
        }
        let animated = self.kind == DocKind::Animation;
        if animated {
            let (ow, oh) = (self.width.to_px(d), self.height.to_px(d));
            if ow == 0 || oh == 0 {
                return Err("El marco de salida no puede quedar vacío".into());
            }
            let (x, y) = (self.margins[0].to_px(d), self.margins[2].to_px(d));
            let out = [x, y, x + ow, y + oh];
            guides.output_frame = Some(out);
            let t = self.title_safe.to_px(d);
            if t > 0 {
                guides.title_safe = Some(inset(out, t).ok_or("El margen de títulos no deja área dentro del marco de salida")?);
            }
            if !(1..=MAX_FPS).contains(&self.fps) {
                return Err("Los fps deben estar entre 1 y 60".into());
            }
            if !(1..=MAX_FRAMES).contains(&self.frames) {
                return Err("Los fotogramas deben estar entre 1 y 10000".into());
            }
        }
        let meta = DocMeta { kind: self.kind, dpi: d, color_mode: self.color_mode, guides };
        meta.validate(w, h)?;
        Ok(Plan {
            settings: NewDocSettings { width: w, height: h, paper: (!self.transparent).then_some(self.paper), meta, animated },
            fps: if animated { self.fps } else { STILL_FPS },
            frames: if animated { self.frames } else { 1 },
        })
    }

    fn swap_orientation(&mut self) {
        std::mem::swap(&mut self.width, &mut self.height);
        std::mem::swap(&mut self.trim_w, &mut self.trim_h);
        std::mem::swap(&mut self.inner_w, &mut self.inner_h);
        let [l, r, t, b] = self.margins;
        self.margins = [t, b, l, r];
    }
}

// ----- Preajustes de fábrica ---------------------------------------------------

fn illustration_mm(w: f64, h: f64, dpi: f32) -> DocSpec {
    DocSpec { dpi, width: mm(w), height: mm(h), ..DocSpec::default() }
}

fn illustration_px(w: f64, h: f64) -> DocSpec {
    DocSpec { dpi: 72.0, unit: Unit::Px, width: px(w), height: px(h), ..DocSpec::default() }
}

/// Medidas en mm: papel, corte, sangrado, marco interior y margen de seguridad.
#[allow(clippy::too_many_arguments)]
fn comic(kind: DocKind, paper: [f64; 2], trim: [f64; 2], bleed: f64, inner: [f64; 2], safety: f64, dpi: f32, color: ColorMode) -> DocSpec {
    DocSpec {
        kind,
        dpi,
        color_mode: color,
        width: mm(paper[0]),
        height: mm(paper[1]),
        trim_w: mm(trim[0]),
        trim_h: mm(trim[1]),
        bleed: mm(bleed),
        inner_w: mm(inner[0]),
        inner_h: mm(inner[1]),
        safety: mm(safety),
        ..DocSpec::default()
    }
}

fn webtoon(w: f64, h: f64, pages: u32) -> DocSpec {
    DocSpec { kind: DocKind::Webtoon, pages, ..illustration_px(w, h) }
}

/// Márgenes de Oniri: 10 % del marco de salida por lado y 5 % del lado corto para títulos.
pub(super) fn animation(w: f64, h: f64) -> DocSpec {
    let (mx, my) = ((w * 0.1).round(), (h * 0.1).round());
    DocSpec {
        kind: DocKind::Animation,
        margins: [px(mx), px(mx), px(my), px(my)],
        title_safe: px((w.min(h) * 0.05).round()),
        ..illustration_px(w, h)
    }
}

/// Manga B4 y Doujinshi B5 usan dimensiones estándar de impresión japonesa; los demás
/// tamaños de cómic y todos los márgenes de seguridad son valores propios de Oniri.
pub(crate) fn builtin_presets() -> Vec<(&'static str, DocSpec)> {
    use ColorMode::{Color, Mono};
    use DocKind::{Comic, Fanzine, Manga};
    vec![
        ("A4 · 350 ppp", illustration_mm(210.0, 297.0, 350.0)),
        ("A5 · 350 ppp", illustration_mm(148.0, 210.0, 350.0)),
        ("B5 · 350 ppp", illustration_mm(182.0, 257.0, 350.0)),
        ("A4 · 600 ppp", illustration_mm(210.0, 297.0, 600.0)),
        ("Postal 100 × 148 mm", illustration_mm(100.0, 148.0, 350.0)),
        ("1920 × 1080", illustration_px(1920.0, 1080.0)),
        ("3840 × 2160", illustration_px(3840.0, 2160.0)),
        ("2048 × 2048", illustration_px(2048.0, 2048.0)),
        ("1080 × 1920", illustration_px(1080.0, 1920.0)),
        ("Cómic A4 en color (Oniri)", comic(Comic, [230.0, 320.0], [210.0, 297.0], 3.0, [180.0, 267.0], 5.0, 350.0, Color)),
        ("Cómic B5 en color (Oniri)", comic(Comic, [210.0, 297.0], [182.0, 257.0], 3.0, [157.0, 229.0], 5.0, 350.0, Color)),
        ("Manga B4 comercial", comic(Manga, [257.0, 364.0], [210.0, 297.0], 3.0, [180.0, 268.0], 5.0, 600.0, Mono)),
        ("Doujinshi B5", comic(Fanzine, [210.0, 297.0], [182.0, 257.0], 5.0, [149.0, 219.0], 4.0, 600.0, Mono)),
        ("Fanzine A5 (Oniri)", comic(Fanzine, [182.0, 257.0], [148.0, 210.0], 3.0, [128.0, 188.0], 4.0, 600.0, Mono)),
        ("690 × 20000", webtoon(690.0, 20000.0, 16)),
        ("800 × 10000", webtoon(800.0, 10000.0, 8)),
        ("800 × 20000", webtoon(800.0, 20000.0, 16)),
        ("1380 × 20000", webtoon(1380.0, 20000.0, 10)),
        ("1600 × 20000", webtoon(1600.0, 20000.0, 8)),
        ("HD 1280 × 720", animation(1280.0, 720.0)),
        ("Full HD 1920 × 1080", animation(1920.0, 1080.0)),
        ("Vertical 1080 × 1920", animation(1080.0, 1920.0)),
        ("Cuadrado 1080 × 1080", animation(1080.0, 1080.0)),
    ]
}

pub(super) fn quick_animation_spec(w: f64, h: f64, fps: u32, frames: i32) -> DocSpec {
    DocSpec {
        fps: fps.clamp(1, MAX_FPS),
        frames: frames.clamp(1, MAX_FRAMES),
        ..animation(w, h)
    }
}

pub(super) fn quick_illustration_spec(w: f64, h: f64) -> DocSpec {
    illustration_px(w, h)
}

/// Primer preajuste del tipo. Animación conserva fps y duración elegidos.
pub(super) fn default_for_kind(kind: DocKind) -> DocSpec {
    builtin_presets().into_iter().find(|p| p.1.kind == kind).map(|p| p.1).unwrap_or_default()
}

/// Aplica un preajuste de fábrica sin pisar fps ni fotogramas (no forman parte de él).
fn apply_builtin(spec: &mut DocSpec, preset: DocSpec) {
    *spec = DocSpec { fps: spec.fps, frames: spec.frames, ..preset };
}

// ----- Preajustes del usuario --------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct CustomPreset {
    pub name: String,
    pub spec: DocSpec,
}

#[derive(Default)]
pub(crate) struct PresetStore {
    pub list: Vec<CustomPreset>,
    /// El archivo tenía algo ilegible: antes de sobrescribirlo se guarda una copia `.bak`.
    pub damaged: Option<String>,
}

fn presets_path() -> PathBuf {
    crate::appearance::Appearance::config_path().with_file_name("newdoc.json")
}

fn clean_name(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect()
}

/// Lectura tolerante y acotada: nunca falla; lo ilegible se omite y se avisa.
fn load_presets(path: &Path) -> PresetStore {
    use std::io::Read;
    let damaged = |m: &str| PresetStore { list: Vec::new(), damaged: Some(m.to_string()) };
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return PresetStore::default(),
        Err(_) => return damaged("No se pudieron leer los preajustes guardados"),
    };
    let mut bytes = Vec::new();
    if file.take(MAX_PRESET_FILE + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_PRESET_FILE {
        return damaged("El archivo de preajustes no se puede leer o es demasiado grande");
    }
    let value: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
    let Some(entries) = value.as_ref().and_then(|v| v.get("presets")).and_then(|v| v.as_array()) else {
        return damaged("El archivo de preajustes está dañado");
    };
    let mut store = PresetStore::default();
    let mut skipped = entries.len() > MAX_PRESETS;
    for e in entries.iter().take(MAX_PRESETS) {
        match CustomPreset::deserialize(e) {
            Ok(mut p) => {
                p.name = clean_name(&p.name);
                p.spec.sanitize();
                if p.name.is_empty() || store.list.iter().any(|q| q.name == p.name) {
                    skipped = true;
                } else {
                    store.list.push(p);
                }
            }
            Err(_) => skipped = true,
        }
    }
    if skipped {
        store.damaged = Some("Se omitieron preajustes ilegibles".into());
    }
    store
}

fn save_presets(path: &Path, store: &mut PresetStore) -> Result<(), String> {
    let e = |e: std::io::Error| e.to_string();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(e)?;
    }
    if store.damaged.is_some() && path.exists() {
        std::fs::copy(path, path.with_extension("json.bak")).map_err(e)?;
    }
    let json = serde_json::to_string_pretty(&serde_json::json!({ "presets": store.list })).map_err(|e| e.to_string())?;
    if json.len() as u64 > MAX_PRESET_FILE {
        return Err("Hay demasiados preajustes".into());
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(e)?;
    std::fs::rename(&tmp, path).map_err(e)?;
    store.damaged = None;
    Ok(())
}

impl PresetStore {
    /// Añade o reemplaza por nombre.
    fn put(&mut self, name: &str, spec: DocSpec) -> Result<(), String> {
        let name = clean_name(name);
        if name.is_empty() {
            return Err("Escribe un nombre para el preajuste".into());
        }
        match self.list.iter().position(|p| p.name == name) {
            Some(i) => self.list[i].spec = spec,
            None if self.list.len() >= MAX_PRESETS => return Err("Hay demasiados preajustes".into()),
            None => self.list.push(CustomPreset { name, spec }),
        }
        Ok(())
    }
}

// ----- Diálogo -----------------------------------------------------------------

struct Dialog {
    name: String,
    spec: DocSpec,
    store: PresetStore,
    path: PathBuf,
    preset_name: String,
    /// Resultado de la última operación con preajustes.
    note: Option<String>,
}

#[derive(Default)]
pub(crate) struct NewDocUi {
    dialog: Option<Box<Dialog>>,
}

/// Campo numérico en la unidad mostrada; solo reescribe la longitud si cambia lo que se ve.
fn length_field(ui: &mut egui::Ui, l: &mut Length, unit: Unit, dpi: f32) {
    let dec = unit.decimals();
    let scale = 10f64.powi(dec as i32);
    let shown = (l.in_unit(unit, dpi) * scale).round() / scale;
    let mut v = shown;
    let speed = if unit == Unit::Px { 1.0 } else { 0.1 };
    let r = ui.add(
        egui::DragValue::new(&mut v)
            .range(0.0..=MAX_LENGTH)
            .speed(speed)
            .max_decimals(dec)
            .update_while_editing(false)
            .suffix(format!(" {}", unit.name())),
    );
    if r.changed() && ((v - shown) * scale).abs() >= 0.5 {
        *l = Length { v, unit };
    }
}

fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.label(egui::RichText::new(label).color(pal::TEXT_DIM()));
    ui.horizontal(add);
    ui.end_row();
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(egui::RichText::new(title).strong().color(pal::ACCENT_LAVENDER()));
    ui.end_row();
}

impl Dialog {
    fn fields(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            for k in KINDS {
                if ui.selectable_label(self.spec.kind == k, kind_name(k)).clicked() && self.spec.kind != k {
                    apply_builtin(&mut self.spec, default_for_kind(k));
                }
            }
        });
        ui.add_space(6.0);
        egui::Grid::new("newdoc_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            row(ui, "Nombre", |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.name).hint_text("Sin título").char_limit(MAX_NAME).desired_width(220.0));
            });
            self.preset_rows(ui);
            let s = &mut self.spec;
            row(ui, "Unidad", |ui| {
                if s.kind == DocKind::Webtoon {
                    ui.label("px");
                } else {
                    for u in Unit::ALL {
                        ui.selectable_value(&mut s.unit, u, u.name());
                    }
                }
            });
            let (unit, dpi) = (s.unit, s.dpi);
            let (wl, hl) = match s.kind {
                DocKind::Animation => ("Ancho de salida", "Alto de salida"),
                k if is_comic(k) => ("Ancho del papel", "Alto del papel"),
                _ => ("Ancho", "Alto"),
            };
            row(ui, wl, |ui| length_field(ui, &mut s.width, unit, dpi));
            row(ui, hl, |ui| {
                length_field(ui, &mut s.height, unit, dpi);
                if ui.button("Intercambiar").on_hover_text("Intercambia ancho y alto").clicked() {
                    s.swap_orientation();
                }
            });
            row(ui, "Resolución", |ui| {
                ui.add(egui::DragValue::new(&mut s.dpi).range(MIN_DPI..=MAX_DPI).max_decimals(2).update_while_editing(false).suffix(" ppp"));
                for v in [72.0, 144.0, 300.0, 350.0, 600.0, 1200.0] {
                    if ui.selectable_label(s.dpi == v, format!("{v}")).clicked() {
                        s.dpi = v;
                    }
                }
            });
            row(ui, "Modo de color", |ui| {
                ui.selectable_value(&mut s.color_mode, ColorMode::Color, "Color");
                ui.selectable_value(&mut s.color_mode, ColorMode::Gray, "Gris");
                ui.selectable_value(&mut s.color_mode, ColorMode::Mono, "Monocromo");
            });
            row(ui, "Papel", |ui| {
                ui.checkbox(&mut s.transparent, "Transparente");
                if !s.transparent {
                    ui.color_edit_button_srgb(&mut s.paper);
                }
            });
            let (unit, dpi) = (s.unit, s.dpi);
            if is_comic(s.kind) {
                section(ui, "Página (0 = sin guía)");
                row(ui, "Corte: ancho", |ui| length_field(ui, &mut s.trim_w, unit, dpi));
                row(ui, "Corte: alto", |ui| length_field(ui, &mut s.trim_h, unit, dpi));
                row(ui, "Sangrado", |ui| length_field(ui, &mut s.bleed, unit, dpi));
                row(ui, "Marco interior: ancho", |ui| length_field(ui, &mut s.inner_w, unit, dpi));
                row(ui, "Marco interior: alto", |ui| length_field(ui, &mut s.inner_h, unit, dpi));
                row(ui, "Margen de seguridad", |ui| length_field(ui, &mut s.safety, unit, dpi));
            }
            if s.kind == DocKind::Webtoon {
                row(ui, "Páginas (divisiones)", |ui| {
                    ui.add(egui::DragValue::new(&mut s.pages).range(0..=MAX_PAGE_DIVISIONS))
                        .on_hover_text("Líneas guía que reparten el alto (0 o 1 = ninguna)");
                });
            }
            if s.kind == DocKind::Animation {
                section(ui, "Espacio en blanco alrededor de la salida");
                for (i, label) in ["Izquierda", "Derecha", "Arriba", "Abajo"].into_iter().enumerate() {
                    row(ui, label, |ui| length_field(ui, &mut s.margins[i], unit, dpi));
                }
                row(ui, "Margen de títulos", |ui| length_field(ui, &mut s.title_safe, unit, dpi));
                section(ui, "Animación");
                row(ui, "Fotogramas por segundo", |ui| {
                    ui.add(egui::DragValue::new(&mut s.fps).range(1..=MAX_FPS));
                    for v in [8, 10, 12, 15, 24, 30, 60] {
                        if ui.selectable_label(s.fps == v, format!("{v}")).clicked() {
                            s.fps = v;
                        }
                    }
                });
                row(ui, "Fotogramas", |ui| {
                    ui.add(egui::DragValue::new(&mut s.frames).range(1..=MAX_FRAMES));
                    ui.label(egui::RichText::new(format!("{:.2} s", s.frames as f32 / s.fps.max(1) as f32)).color(pal::TEXT_DIM()));
                });
            }
        });
    }

    fn preset_rows(&mut self, ui: &mut egui::Ui) {
        let builtins = builtin_presets();
        let spec = self.spec;
        // Un preajuste de fábrica sigue seleccionado aunque cambien fps, duración o unidad.
        let custom = self.store.list.iter().position(|p| p.spec == spec);
        let current = custom.map(|i| self.store.list[i].name.clone()).or_else(|| {
            builtins.iter().find(|p| DocSpec { fps: spec.fps, frames: spec.frames, unit: spec.unit, ..p.1 } == spec).map(|p| p.0.to_string())
        });
        let mut delete = None;
        row(ui, "Preajuste", |ui| {
            egui::ComboBox::from_id_salt("newdoc_preset")
                .width(220.0)
                .selected_text(current.as_deref().unwrap_or("Personalizado"))
                .show_ui(ui, |ui| {
                    for (name, p) in builtins.iter().filter(|p| p.1.kind == spec.kind) {
                        if ui.selectable_label(current.as_deref() == Some(*name), *name).clicked() {
                            apply_builtin(&mut self.spec, *p);
                        }
                    }
                    if !self.store.list.is_empty() {
                        ui.separator();
                        for p in &self.store.list {
                            let label = format!("{}  ({})", p.name, kind_name(p.spec.kind));
                            if ui.selectable_label(current.as_deref() == Some(p.name.as_str()), label).clicked() {
                                self.spec = p.spec;
                            }
                        }
                    }
                });
            if let Some(i) = custom {
                if ui.button("Borrar").on_hover_text("Borra este preajuste guardado").clicked() {
                    delete = Some(i);
                }
            }
        });
        let mut save = false;
        row(ui, "Guardar como preajuste", |ui| {
            ui.add(egui::TextEdit::singleline(&mut self.preset_name).hint_text("Nombre").char_limit(MAX_NAME).desired_width(160.0));
            save = ui.add_enabled(!self.preset_name.trim().is_empty(), egui::Button::new("Guardar preajuste")).clicked();
        });
        if let Some(i) = delete {
            let removed = self.store.list.remove(i);
            self.note = Some(match save_presets(&self.path, &mut self.store) {
                Ok(()) => format!("Preajuste «{}» borrado", removed.name),
                Err(e) => format!("No se pudo borrar el preajuste: {e}"),
            });
        }
        if save {
            let r = self.store.put(&self.preset_name, self.spec).and_then(|()| save_presets(&self.path, &mut self.store));
            self.note = Some(match r {
                Ok(()) => "Preajuste guardado".into(),
                Err(e) => format!("No se pudo guardar el preajuste: {e}"),
            });
        }
        if let Some(msg) = self.note.as_ref().or(self.store.damaged.as_ref()) {
            row(ui, "", |ui| {
                ui.label(egui::RichText::new(msg).small().color(pal::TEXT_DIM()));
            });
        }
    }

    fn summary(&self, ui: &mut egui::Ui, plan: &Result<Plan, String>) {
        let (w, h) = self.spec.canvas_px();
        let px = w as u64 * h as u64;
        let layer = px as f64 * 4.0 / 1048576.0;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(5.0, 4.0);
            super::widgets::info_chip(ui, &format!("{w} × {h} px"), pal::TEXT());
            super::widgets::info_chip(ui, &format!("{:.0} ppp", self.spec.dpi), pal::TEXT_DIM());
            super::widgets::info_chip(ui, &format!("{:.1} MP", px as f64 / 1e6), pal::TEXT_DIM());
            super::widgets::info_chip(ui, &format!("~{:.0} MB base", layer * 2.0), pal::ACCENT_BLUE());
        });
        ui.label(
            egui::RichText::new(format!(
                "Composición + textura en GPU. Cada capa o cel pintado por completo suma hasta {layer:.0} MB, más el historial."
            ))
            .small()
            .color(pal::TEXT_DIM()),
        );
        if let Err(e) = plan {
            ui.label(egui::RichText::new(e).color(pal::DANGER()));
        }
    }
}

impl OniriApp {
    pub(crate) fn new_doc_open(&self) -> bool {
        self.ui.new_doc.dialog.is_some()
    }

    pub(super) fn open_new_doc_dialog(&mut self) {
        self.open_new_doc_dialog_with(DocSpec::default());
    }

    pub(super) fn open_new_doc_dialog_for(&mut self, kind: DocKind) {
        self.open_new_doc_dialog_with(default_for_kind(kind));
    }

    fn open_new_doc_dialog_with(&mut self, spec: DocSpec) {
        if self.new_doc_open() {
            return;
        }
        self.end_interactions();
        let path = presets_path();
        let store = load_presets(&path);
        self.ui.new_doc.dialog = Some(Box::new(Dialog {
            name: String::new(),
            spec,
            store,
            path,
            preset_name: String::new(),
            note: None,
        }));
    }

    /// Crea un documento directamente desde un `DocSpec` (usado por la pantalla de inicio).
    pub(super) fn create_quick_doc(&mut self, spec: DocSpec, name: &str) -> Result<(), String> {
        let plan = spec.plan()?;
        self.create_document(plan, name)
    }

    /// Crea el documento y lo abre en una nueva pestaña (o reemplaza la única pestaña intacta).
    fn create_document(&mut self, plan: Plan, name: &str) -> Result<(), String> {
        let doc = Document::with_settings(&plan.settings)?;
        let (w, h) = (plan.settings.width, plan.settings.height);
        let name = Some(clean_name(name)).filter(|n| !n.is_empty());
        self.open_document_in_tab(doc, plan.fps, FrameRange::new(1, plan.frames), None, name);
        self.status_msg = format!("Nuevo documento: {w}×{h} px");
        Ok(())
    }

    pub(super) fn new_doc_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.ui.new_doc.dialog.take() else { return };
        // Con una lista desplegada, Esc solo la cierra.
        let popup = ctx.memory(|m| m.any_popup_open());
        let screen = ctx.screen_rect();
        let (mut create, mut cancel) = (false, false);
        let mut plan = d.spec.plan();
        egui::Modal::new(egui::Id::new("oniri_new_doc")).show(ctx, |ui| {
            ui.set_width((screen.width() - 80.0).clamp(240.0, 560.0));
            ui.label(egui::RichText::new("Nuevo documento").strong().size(15.0).color(pal::ACCENT_LAVENDER()));
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height((screen.height() - 220.0).max(80.0))
                .auto_shrink([false, true])
                .show(ui, |ui| d.fields(ui));
            ui.separator();
            plan = d.spec.plan();
            d.summary(ui, &plan);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                create = ui.add_enabled_ui(plan.is_ok(), |ui| super::widgets::primary_button(ui, "Crear")).inner.clicked();
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if !popup && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            cancel = true;
        }
        if cancel {
            ctx.request_repaint();
            return;
        }
        if create {
            ctx.request_repaint();
            match plan.and_then(|p| self.create_document(p, &d.name)) {
                Ok(()) => return,
                Err(e) => d.note = Some(e),
            }
        }
        self.ui.new_doc.dialog = Some(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(name: &str) -> DocSpec {
        builtin_presets().into_iter().find(|p| p.0 == name).unwrap().1
    }

    #[test]
    fn unit_conversion_is_exact_and_does_not_drift() {
        assert_eq!((mm(210.0).to_px(350.0), mm(297.0).to_px(350.0)), (2894, 4093));
        assert_eq!((mm(257.0).to_px(600.0), mm(364.0).to_px(600.0)), (6071, 8598));
        assert_eq!(Length { v: 1.0, unit: Unit::In }.to_px(300.0), 300);
        assert_eq!(Length { v: 2.54, unit: Unit::Cm }.to_px(300.0), 300);
        assert_eq!(Length { v: 72.0, unit: Unit::Pt }.to_px(300.0), 300);
        // Mostrar en otra unidad no altera el valor guardado.
        let l = mm(210.0);
        for u in Unit::ALL {
            let shown = Length { v: l.in_unit(u, 350.0), unit: u };
            assert_eq!(shown.to_px(350.0), 2894, "{u:?}");
        }
        assert_eq!(l.in_unit(Unit::Mm, 350.0), 210.0);
        assert!((l.in_unit(Unit::Cm, 1.0) - 21.0).abs() < 1e-12);
        // Los px no cambian con la resolución; las medidas físicas sí.
        assert_eq!((px(1000.0).to_px(72.0), px(1000.0).to_px(600.0)), (1000, 1000));
        assert_eq!(mm(25.4).to_px(72.0), 72);
    }

    #[test]
    fn every_builtin_preset_creates_a_document() {
        let all = builtin_presets();
        for k in KINDS {
            assert!(all.iter().any(|p| p.1.kind == k), "{k:?}");
        }
        for (name, spec) in all {
            let plan = spec.plan().unwrap_or_else(|e| panic!("{name}: {e}"));
            let s = &plan.settings;
            s.meta.validate(s.width, s.height).unwrap();
            let animated = spec.kind == DocKind::Animation;
            assert_eq!((s.animated, plan.frames == 1), (animated, !animated), "{name}");
            // Documento real solo en los tamaños modestos (los grandes reservan cientos de MB).
            if s.width as u64 * s.height as u64 <= 6_000_000 {
                let doc = Document::with_settings(s).unwrap();
                assert_eq!((doc.layers.len(), doc.layers[1].animated), (2, animated));
                assert_eq!(*doc.meta(), s.meta, "{name}: se perdió una guía");
            }
            let mut sane = spec;
            sane.sanitize();
            assert_eq!(sane, spec, "{name}");
        }
    }

    #[test]
    fn verified_comic_presets_match_csp_pixels() {
        let p = preset("Manga B4 comercial").plan().unwrap().settings;
        assert_eq!((p.width, p.height, p.meta.dpi, p.meta.color_mode), (6071, 8598, 600.0, ColorMode::Mono));
        let g = p.meta.guides;
        let t = g.trim.unwrap();
        assert_eq!((t[2] - t[0], t[3] - t[1], g.bleed), (4961, 7016, Some(71)));
        assert_eq!((t[0], t[1]), ((6071 - 4961) / 2, (8598 - 7016) / 2));
        let i = g.inner_border.unwrap();
        assert_eq!((i[2] - i[0], i[3] - i[1]), (4252, 6331));

        let p = preset("Doujinshi B5").plan().unwrap().settings;
        assert_eq!((p.width, p.height), (4961, 7016));
        let g = p.meta.guides;
        let (t, i) = (g.trim.unwrap(), g.inner_border.unwrap());
        assert_eq!((t[2] - t[0], t[3] - t[1], g.bleed), (4299, 6071, Some(118)));
        assert_eq!((i[2] - i[0], i[3] - i[1]), (3520, 5173));
    }

    #[test]
    fn animation_canvas_adds_margins_around_output() {
        let mut s = preset("HD 1280 × 720");
        s.fps = 24;
        s.frames = 48;
        let p = s.plan().unwrap();
        assert_eq!((p.settings.width, p.settings.height, p.fps, p.frames), (1536, 864, 24, 48));
        assert_eq!(p.settings.meta.guides.output_frame, Some([128, 72, 1408, 792]));
        s.margins = [px(0.0); 4];
        let p = s.plan().unwrap();
        assert_eq!((p.settings.width, p.settings.height), (1280, 720));
        assert_eq!(p.settings.meta.guides.output_frame, Some([0, 0, 1280, 720]));
    }

    #[test]
    fn invalid_settings_report_errors_instead_of_dropping_guides() {
        let base = preset("Manga B4 comercial");
        for bad in [
            DocSpec { trim_w: mm(400.0), ..base },
            DocSpec { trim_w: mm(0.0), ..base },
            DocSpec { bleed: mm(60.0), ..base },
            DocSpec { inner_w: mm(500.0), ..base },
            DocSpec { inner_w: mm(0.0), ..base },
            DocSpec { safety: mm(150.0), ..base },
            DocSpec { safety: px(1_000_000.0), ..base },
            DocSpec { width: mm(0.0), ..base },
            DocSpec { dpi: 0.0, ..base },
            DocSpec { dpi: f32::NAN, ..base },
            DocSpec { width: px(1_000_000.0), ..base },
            DocSpec { title_safe: px(5000.0), ..preset("HD 1280 × 720") },
            DocSpec { width: px(0.0), ..preset("HD 1280 × 720") },
            DocSpec { frames: 0, ..preset("HD 1280 × 720") },
            DocSpec { height: px(10.0), pages: 20, ..preset("800 × 10000") },
        ] {
            assert!(bad.plan().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn custom_presets_roundtrip_and_tolerate_bad_files() {
        let dir = std::env::temp_dir().join(format!("oniri_newdoc_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("newdoc.json");
        assert!(load_presets(&path).list.is_empty() && load_presets(&path).damaged.is_none());

        let mut store = PresetStore::default();
        assert!(store.put("   ", DocSpec::default()).is_err());
        store.put(" Mío ", preset("Doujinshi B5")).unwrap();
        store.put("Mío", preset("HD 1280 × 720")).unwrap();
        save_presets(&path, &mut store).unwrap();
        let back = load_presets(&path);
        assert!(back.damaged.is_none());
        assert_eq!(back.list, vec![CustomPreset { name: "Mío".into(), spec: preset("HD 1280 × 720") }]);

        for text in ["", "{", "null", "[]", r#"{"presets":5}"#, "\u{0}\u{1}"] {
            std::fs::write(&path, text).unwrap();
            let s = load_presets(&path);
            assert!(s.list.is_empty() && s.damaged.is_some(), "{text:?}");
        }
        std::fs::write(&path, vec![b' '; MAX_PRESET_FILE as usize + 10]).unwrap();
        assert!(load_presets(&path).damaged.is_some());

        // Entradas sueltas ilegibles se omiten; los valores fuera de rango se acotan.
        std::fs::write(
            &path,
            r#"{"presets":[7,{"name":"","spec":{}},{"name":"roto","spec":{"pages":-1}},
                {"name":"raro","spec":{"kind":"webtoon","unit":"mm","dpi":-3,"fps":999,"frames":0,"pages":4000000,
                "width":{"v":-5},"height":{"v":1e300}}}]}"#,
        )
        .unwrap();
        let mut s = load_presets(&path);
        assert_eq!((s.list.len(), s.damaged.is_some()), (1, true));
        let p = s.list[0].spec;
        assert_eq!((p.dpi, p.fps, p.frames, p.pages, p.unit), (MIN_DPI, 60, 1, MAX_PAGE_DIVISIONS, Unit::Px));
        assert_eq!((p.width.v, p.height.v), (0.0, MAX_LENGTH));
        // Antes de sobrescribir un archivo dañado se conserva una copia.
        save_presets(&path, &mut s).unwrap();
        assert!(dir.join("newdoc.json.bak").exists() && s.damaged.is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    fn frame(app: &mut OniriApp, ctx: &egui::Context, size: egui::Vec2, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            app.handle_shortcuts(ctx);
            app.session_windows(ctx);
        });
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn dialog_blocks_shortcuts_and_closes_with_escape() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, crate::appearance::Appearance::default());
        let size = egui::vec2(900.0, 600.0);
        frame(&mut app, &ctx, size, vec![key(egui::Key::N, egui::Modifiers::COMMAND)]);
        assert!(app.new_doc_open() && app.modal_open());
        // Cada tipo se dibuja sin fallar también en una ventana muy pequeña.
        for k in KINDS {
            app.ui.new_doc.dialog.as_mut().unwrap().spec = default_for_kind(k);
            for size in [size, egui::vec2(320.0, 240.0), size] {
                for _ in 0..4 {
                    frame(&mut app, &ctx, size, Vec::new());
                }
                if size.x < 900.0 {
                    continue;
                }
                // En la ventana mínima de la app (900×600) cabe entero.
                let r = ctx.memory(|m| m.area_rect(egui::Id::new("oniri_new_doc"))).unwrap();
                assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(r), "{k:?}: {r:?}");
            }
        }
        let tool = app.tool_mode;
        frame(&mut app, &ctx, size, vec![key(egui::Key::E, Default::default())]);
        assert!(app.tool_mode == tool && app.new_doc_open());
        frame(&mut app, &ctx, size, vec![key(egui::Key::Escape, Default::default())]);
        assert!(!app.modal_open());
    }

    #[test]
    fn create_replaces_document_with_one_static_frame() {
        let mut app = OniriApp::new(None, crate::appearance::Appearance::default());
        app.ui.io.current_path = Some("anterior.oniri".into());
        let mut s = preset("2048 × 2048");
        s.width = px(64.0);
        s.height = px(32.0);
        app.create_document(s.plan().unwrap(), "  Boceto ").unwrap();
        assert_eq!((app.doc.width, app.doc.height, app.frame_range()), (64, 32, FrameRange::new(1, 1)));
        assert!(!app.doc.layers[1].animated && app.ui.io.current_path.is_none() && !app.has_unsaved_changes());
        assert_eq!(app.ui.session.doc_name.as_deref(), Some("Boceto"));
        // Pintar, componer y avanzar frames en un documento de un solo frame.
        app.stroke_begin(egui::pos2(5.0, 5.0), 1.0);
        app.stroke_end();
        app.set_frame(2);
        assert_eq!(app.doc.frame, 2);
        assert!(app.has_unsaved_changes());
    }
}
