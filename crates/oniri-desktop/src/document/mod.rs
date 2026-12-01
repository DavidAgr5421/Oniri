//! Modelo de documento de Oniri: pila de capas raster, modos de fusión, composición por
//! regiones sucias e historial de deshacer por parches.
//!
//! Diseño inspirado en el sistema de capas de Clip Studio Paint (estudiado desde sus tablas de
//! cadenas: 26 modos de fusión, "Clip to Layer Below", "Lock transparent pixels", capas de
//! referencia y de borrador, color de capa), simplificado para Oniri.
//!
//! Reglas de rendimiento:
//! - Solo se recompone el rectángulo sucio (filas en paralelo con rayon).
//! - Píxeles en teselas dispersas de 64×64 (`tiles.rs`): un cel vacío ocupa ≈4 KB.
//! - El trazo usa copia-en-escritura por tesela; el deshacer guarda solo las teselas cambiadas.

use rayon::prelude::*;
pub use text::{font_families_ready, prefetch_fonts, text_bounds, TextAlign, TextData};
use crate::tiles::{Canvas, Tile, TiledSurface, TILE, TILE_BYTES};

mod canvas_ops;
mod cel;
mod edit_ops;
pub mod effect_lines;
mod fill_extra;
mod filter_ops;
mod liquify;
mod gradient;
mod mask;
mod meta;
pub mod ruler;
mod selection;
mod text;
mod transform;
mod tree;
pub use cel::{Cel, DEFAULT_CEL_BUDGET};
#[allow(unused_imports)] // API para el diálogo "Nuevo"
pub use meta::{
    check_canvas_size, check_load_size, ColorMode, DocKind, DocMeta, NewDocSettings, PageGuides, DEFAULT_DPI, MAX_CANVAS_PIXELS, MAX_CANVAS_SIDE,
    MAX_DPI, MAX_PAGE_DIVISIONS, MIN_CANVAS_SIDE, MIN_DPI,
};
pub use tree::LayerMeta;
pub use selection::{SelPenSession, SelectMode, Selection};
pub use gradient::{preview_rgba as gradient_preview_rgba, LUT_N, GradRepeat, GradShape, Gradient, GradientBlend, GradientPreset, Stop, StopColor};
pub use filter_ops::FilterKind;
pub use transform::{homography_grid, Floating, ResampleMode, XForm};
pub use liquify::LiquifyMode;
use std::collections::{BTreeMap, HashSet};

/// Rectángulo en píxeles de documento `[x0, y0, x1, y1)` (fin exclusivo).
pub type Rect = [u32; 4];

#[inline]
pub fn rect_union(a: Option<Rect>, b: Rect) -> Rect {
    match a {
        None => b,
        Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
    }
}

#[inline]
fn rect_clamp(r: Rect, w: u32, h: u32) -> Option<Rect> {
    let r = [r[0].min(w), r[1].min(h), r[2].min(w), r[3].min(h)];
    if r[2] > r[0] && r[3] > r[1] {
        Some(r)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Modos de fusión
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendMode {
    Normal,
    Darken,
    Multiply,
    ColorBurn,
    LinearBurn,
    Subtract,
    DarkerColor,
    Lighten,
    Screen,
    ColorDodge,
    GlowDodge,
    Add,
    AddGlow,
    LighterColor,
    Overlay,
    SoftLight,
    HardLight,
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
    Divide,
    /// Solo carpetas: "Pasar a través". Los hijos se componen directamente sobre lo que hay
    /// debajo de la carpeta. En una capa raster equivale a `Normal`.
    PassThrough,
}

impl BlendMode {
    /// Modos de una capa raster (los 28 de siempre; el índice es estable para el formato de archivo).
    pub const RASTER: [BlendMode; 28] = Self::ALL;

    /// Modos de una carpeta: los de `ALL` (mismos índices) + `PassThrough` al final (índice 28).
    pub const ALL_FOLDER: [BlendMode; 29] = [
        BlendMode::Normal,
        BlendMode::Darken,
        BlendMode::Multiply,
        BlendMode::ColorBurn,
        BlendMode::LinearBurn,
        BlendMode::Subtract,
        BlendMode::DarkerColor,
        BlendMode::Lighten,
        BlendMode::Screen,
        BlendMode::ColorDodge,
        BlendMode::GlowDodge,
        BlendMode::Add,
        BlendMode::AddGlow,
        BlendMode::LighterColor,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::Divide,
        BlendMode::PassThrough,
    ];

    /// `PassThrough` en una capa que no es carpeta se comporta como `Normal`.
    #[inline]
    pub fn raster_mode(self) -> BlendMode {
        if self == BlendMode::PassThrough {
            BlendMode::Normal
        } else {
            self
        }
    }

    /// Orden igual al de la lista de Clip Studio (+ Luminosidad y Dividir al final).
    pub const ALL: [BlendMode; 28] = [
        BlendMode::Normal,
        BlendMode::Darken,
        BlendMode::Multiply,
        BlendMode::ColorBurn,
        BlendMode::LinearBurn,
        BlendMode::Subtract,
        BlendMode::DarkerColor,
        BlendMode::Lighten,
        BlendMode::Screen,
        BlendMode::ColorDodge,
        BlendMode::GlowDodge,
        BlendMode::Add,
        BlendMode::AddGlow,
        BlendMode::LighterColor,
        BlendMode::Overlay,
        BlendMode::SoftLight,
        BlendMode::HardLight,
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::Divide,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Darken => "Oscurecer",
            BlendMode::Multiply => "Multiplicar",
            BlendMode::ColorBurn => "Subexponer color",
            BlendMode::LinearBurn => "Subexposición lineal",
            BlendMode::Subtract => "Sustraer",
            BlendMode::DarkerColor => "Color más oscuro",
            BlendMode::Lighten => "Aclarar",
            BlendMode::Screen => "Trama",
            BlendMode::ColorDodge => "Sobreexponer color",
            BlendMode::GlowDodge => "Sobreexponer (brillo)",
            BlendMode::Add => "Añadir",
            BlendMode::AddGlow => "Añadir (brillo)",
            BlendMode::LighterColor => "Color más claro",
            BlendMode::Overlay => "Superponer",
            BlendMode::SoftLight => "Luz suave",
            BlendMode::HardLight => "Luz fuerte",
            BlendMode::VividLight => "Luz intensa",
            BlendMode::LinearLight => "Luz lineal",
            BlendMode::PinLight => "Luz focal",
            BlendMode::HardMix => "Mezcla definida",
            BlendMode::Difference => "Diferencia",
            BlendMode::Exclusion => "Exclusión",
            BlendMode::Hue => "Tono",
            BlendMode::Saturation => "Saturación",
            BlendMode::Color => "Color",
            BlendMode::Luminosity => "Luminosidad",
            BlendMode::Divide => "Dividir",
            BlendMode::PassThrough => "Pasar a través",
        }
    }

    #[inline]
    fn is_separable(&self) -> bool {
        !matches!(
            self,
            BlendMode::DarkerColor
                | BlendMode::LighterColor
                | BlendMode::Hue
                | BlendMode::Saturation
                | BlendMode::Color
                | BlendMode::Luminosity
        )
    }
}

#[inline(always)]
fn burn(cb: f32, cs: f32) -> f32 {
    if cb >= 1.0 {
        1.0
    } else if cs <= 0.0 {
        0.0
    } else {
        1.0 - ((1.0 - cb) / cs).min(1.0)
    }
}

#[inline(always)]
fn dodge(cb: f32, cs: f32) -> f32 {
    if cb <= 0.0 {
        0.0
    } else if cs >= 1.0 {
        1.0
    } else {
        (cb / (1.0 - cs)).min(1.0)
    }
}

#[inline(always)]
fn hard_light(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 {
        cb * 2.0 * cs
    } else {
        let s = 2.0 * cs - 1.0;
        cb + s - cb * s
    }
}

#[inline(always)]
fn blend_channel(mode: BlendMode, cb: f32, cs: f32) -> f32 {
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Darken => cb.min(cs),
        BlendMode::Multiply => cb * cs,
        BlendMode::ColorBurn => burn(cb, cs),
        BlendMode::LinearBurn => (cb + cs - 1.0).max(0.0),
        BlendMode::Subtract => (cb - cs).max(0.0),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::Screen => cb + cs - cb * cs,
        BlendMode::ColorDodge | BlendMode::GlowDodge => dodge(cb, cs),
        BlendMode::Add | BlendMode::AddGlow => (cb + cs).min(1.0),
        BlendMode::Overlay => hard_light(cs, cb),
        BlendMode::SoftLight => {
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                let d = if cb <= 0.25 {
                    ((16.0 * cb - 12.0) * cb + 4.0) * cb
                } else {
                    cb.sqrt()
                };
                cb + (2.0 * cs - 1.0) * (d - cb)
            }
        }
        BlendMode::HardLight => hard_light(cb, cs),
        BlendMode::VividLight => {
            if cs <= 0.5 {
                burn(cb, 2.0 * cs)
            } else {
                dodge(cb, 2.0 * (cs - 0.5))
            }
        }
        BlendMode::LinearLight => (cb + 2.0 * cs - 1.0).clamp(0.0, 1.0),
        BlendMode::PinLight => {
            if cs <= 0.5 {
                cb.min(2.0 * cs)
            } else {
                cb.max(2.0 * cs - 1.0)
            }
        }
        BlendMode::HardMix => {
            if cb + cs >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        BlendMode::Difference => (cb - cs).abs(),
        BlendMode::Exclusion => cb + cs - 2.0 * cb * cs,
        BlendMode::Divide => {
            if cs <= 0.0 {
                1.0
            } else {
                (cb / cs).min(1.0)
            }
        }
        _ => cs,
    }
}

#[inline(always)]
fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

#[inline(always)]
fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut o = c;
    if n < 0.0 {
        let d = l - n;
        for v in o.iter_mut() {
            *v = if d > 0.0 { l + (*v - l) * l / d } else { l };
        }
    }
    if x > 1.0 {
        let d = x - l;
        for v in o.iter_mut() {
            *v = if d > 0.0 { l + (*v - l) * (1.0 - l) / d } else { l };
        }
    }
    o
}

#[inline(always)]
fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

#[inline(always)]
fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

#[inline(always)]
fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let range = mx - mn;
    if range <= 0.0 {
        return [0.0; 3];
    }
    [(c[0] - mn) * s / range, (c[1] - mn) * s / range, (c[2] - mn) * s / range]
}

/// Aplica la función de fusión B(cb, cs) sobre colores en espacio lineal 0..1 (no premultiplicados).
#[inline(always)]
pub fn blend_rgb(mode: BlendMode, cb: [f32; 3], cs: [f32; 3]) -> [f32; 3] {
    if mode.is_separable() {
        return [
            blend_channel(mode, cb[0], cs[0]),
            blend_channel(mode, cb[1], cs[1]),
            blend_channel(mode, cb[2], cs[2]),
        ];
    }
    match mode {
        BlendMode::DarkerColor => {
            if lum(cs) < lum(cb) {
                cs
            } else {
                cb
            }
        }
        BlendMode::LighterColor => {
            if lum(cs) > lum(cb) {
                cs
            } else {
                cb
            }
        }
        BlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        BlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        BlendMode::Color => set_lum(cs, lum(cb)),
        BlendMode::Luminosity => set_lum(cb, lum(cs)),
        _ => cs,
    }
}

/// Compone un píxel fuente (rgb 0..1 no premultiplicado, alfa efectivo `sa`) sobre el
/// acumulador premultiplicado `acc`.
#[inline(always)]
fn composite_px(acc: &mut [f32; 4], mode: BlendMode, cs: [f32; 3], sa: f32) {
    let ab = acc[3];
    if mode == BlendMode::Normal || mode == BlendMode::PassThrough || ab <= 0.0 {
        let inv = 1.0 - sa;
        acc[0] = cs[0] * sa + acc[0] * inv;
        acc[1] = cs[1] * sa + acc[1] * inv;
        acc[2] = cs[2] * sa + acc[2] * inv;
        acc[3] = sa + ab * inv;
        return;
    }
    if mode == BlendMode::AddGlow {
        // "Añadir (brillo)": la luz se suma también sobre zonas semitransparentes.
        acc[0] = (acc[0] + cs[0] * sa).min(1.0);
        acc[1] = (acc[1] + cs[1] * sa).min(1.0);
        acc[2] = (acc[2] + cs[2] * sa).min(1.0);
        acc[3] = (sa + ab * (1.0 - sa)).max(acc[0].max(acc[1]).max(acc[2]));
        return;
    }
    let inv_ab = 1.0 / ab;
    let cb = [acc[0] * inv_ab, acc[1] * inv_ab, acc[2] * inv_ab];
    let b = blend_rgb(mode, cb, cs);
    let one_ab = 1.0 - ab;
    let inv = 1.0 - sa;
    for i in 0..3 {
        let mixed = cs[i] * one_ab + b[i] * ab;
        acc[i] = mixed * sa + acc[i] * inv;
    }
    acc[3] = sa + ab * inv;
}

// ---------------------------------------------------------------------------
// Capas
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    /// "Recortar a capa inferior": usa el alfa de la capa base (la primera no recortada debajo).
    pub clip_below: bool,
    /// "Bloquear píxeles transparentes": el trazo solo cambia color donde ya hay tinta.
    pub lock_alpha: bool,
    /// Capa bloqueada: no admite edición.
    pub locked: bool,
    /// Capa de referencia (la usará el relleno / varita).
    pub reference: bool,
    /// Capa borrador: visible al trabajar, excluida al exportar.
    pub draft: bool,
    /// Color de capa (etiqueta visual en el panel).
    pub color_tag: Option<[u8; 3]>,
    /// Capa de papel: color sólido sin superficie de píxeles.
    pub paper: Option<[u8; 3]>,
    /// Capa animada (carpeta de animación): cels con nombre + hoja de exposición
    /// (frame → cel o vacío), como en Clip Studio / Flash. Si es `false`, una única superficie.
    pub animated: bool,
    /// Carpeta (grupo): sin superficie de píxeles; sus hijos son las capas contiguas justo
    /// DEBAJO de ella en `Document::layers` (ver `tree.rs`).
    pub folder: bool,
    /// Id de la carpeta que contiene esta capa (`None` = raíz).
    pub parent: Option<u32>,
    /// Estado de la UI: carpeta desplegada (los hijos se muestran en el panel).
    pub expanded: bool,
    /// Máscara de capa: la cantidad de OCULTACIÓN va en el canal alfa (0 = visible, 255 = oculto);
    /// el RGB se ignora. Una superficie sin teselas = todo visible. También en carpetas.
    pub(crate) mask: Option<TiledSurface>,
    /// Máscara activada (si es `false` se conserva pero no se aplica).
    pub mask_enabled: bool,
    pub(crate) static_surf: Option<TiledSurface>,
    pub(crate) cels: BTreeMap<u32, Cel>,
    /// Claves de exposición: desde ese frame se muestra el cel (o nada, `None`) hasta la siguiente clave.
    pub(crate) exposure: BTreeMap<i32, Option<u32>>,
    pub(crate) next_cel: u32,
    /// Capa de texto editable: los píxeles de `static_surf` se regeneran desde estos datos.
    pub text: Option<TextData>,
}

/// Tramo de la hoja de exposición: el cel `cel` se ve en los frames `start..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CelSpan {
    pub start: i32,
    pub end: i32,
    pub cel: u32,
}

impl CelSpan {
    /// Duración en frames (saturada: el último tramo de `span_at` termina en `i32::MAX`).
    pub fn len(&self) -> i32 {
        self.end.saturating_sub(self.start)
    }
}

/// Límite inferior del inicio de la línea de tiempo (frames de pre-roll: 0, -1, ...).
pub const MIN_START_FRAME: i32 = -240;

/// Rango `start..=end` de la línea de tiempo (reproducción, guardado y exportación).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRange {
    pub start: i32,
    pub end: i32,
}

impl FrameRange {
    /// Normaliza: `start` en `MIN_START_FRAME..=1` y `end >= 1`.
    pub fn new(start: i32, end: i32) -> Self {
        Self { start: start.clamp(MIN_START_FRAME, 1), end: end.max(1) }
    }

    /// Duración en frames.
    pub fn count(&self) -> i32 {
        self.end.saturating_sub(self.start).saturating_add(1)
    }

    pub fn frames(&self) -> std::ops::RangeInclusive<i32> {
        self.start..=self.end
    }
}

impl Layer {
    pub(crate) fn new(id: u32, name: impl Into<String>, animated: bool) -> Self {
        Self {
            id,
            name: name.into(),
            visible: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
            clip_below: false,
            lock_alpha: false,
            locked: false,
            reference: false,
            draft: false,
            color_tag: None,
            paper: None,
            animated,
            folder: false,
            parent: None,
            expanded: true,
            mask: None,
            mask_enabled: true,
            static_surf: None,
            cels: BTreeMap::new(),
            exposure: BTreeMap::new(),
            next_cel: 1,
            text: None,
        }
    }

    /// Carpeta vacía ("Pasar a través" por defecto).
    pub(crate) fn new_folder(id: u32, name: impl Into<String>) -> Self {
        let mut l = Self::new(id, name, false);
        l.folder = true;
        l.blend = BlendMode::PassThrough;
        l
    }

    /// La capa tiene máscara (aunque esté desactivada).
    pub fn has_mask(&self) -> bool {
        self.mask.is_some()
    }

    /// Superficie de la máscara (cantidad de ocultación en el alfa), si existe.
    pub fn mask_surface(&self) -> Option<&TiledSurface> {
        self.mask.as_ref()
    }

    /// Cel expuesto en `frame` (o `None` si está vacío).
    #[inline]
    pub fn cel_at(&self, frame: i32) -> Option<u32> {
        self.exposure.range(..=frame).next_back().and_then(|(_, c)| *c)
    }

    #[inline]
    pub fn surface(&self, frame: i32) -> Option<&TiledSurface> {
        if self.animated {
            self.cel_at(frame).and_then(|c| self.cels.get(&c)).map(|c| c.surf())
        } else {
            self.static_surf.as_ref()
        }
    }

    /// Superficie de un cel (`Some(id)`) o la superficie estática (`None`).
    fn cel_surface_mut(&mut self, cel: Option<u32>, w: u32, h: u32) -> Option<&mut TiledSurface> {
        match cel {
            None => Some(self.static_surf.get_or_insert_with(|| TiledSurface::new(w, h))),
            Some(id) => self.cels.get_mut(&id).map(|c| c.surf_mut()),
        }
    }

    pub fn cel(&self, id: u32) -> Option<&Cel> {
        self.cels.get(&id)
    }

    pub fn cel_mut(&mut self, id: u32) -> Option<&mut Cel> {
        self.cels.get_mut(&id)
    }

    /// Cels de la carpeta en orden de creación: (id, nombre, primer frame donde se expone).
    pub fn cel_list(&self) -> Vec<(u32, String, Option<i32>)> {
        self.cels
            .iter()
            .map(|(id, c)| (*id, c.name.clone(), self.exposure.iter().find(|(_, v)| **v == Some(*id)).map(|(f, _)| *f)))
            .collect()
    }

    /// Tramos de exposición visibles en `min_frame..=max_frame` (recortados a ese rango).
    pub fn spans(&self, min_frame: i32, max_frame: i32) -> Vec<CelSpan> {
        let limit = max_frame.saturating_add(1);
        let keys: Vec<(i32, Option<u32>)> = self.exposure.iter().map(|(k, v)| (*k, *v)).collect();
        let mut out = Vec::new();
        for (i, (start, v)) in keys.iter().enumerate() {
            let Some(cel) = v else { continue };
            let end = keys.get(i + 1).map_or(limit, |n| n.0);
            let (s, e) = ((*start).max(min_frame), end.min(limit));
            if e > s {
                out.push(CelSpan { start: s, end: e, cel: *cel });
            }
        }
        out
    }

    /// Tramo que contiene `frame`, si hay un cel expuesto ahí.
    pub fn span_at(&self, frame: i32) -> Option<CelSpan> {
        let (start, cel) = self.exposure.range(..=frame).next_back().map(|(k, v)| (*k, *v))?;
        let cel = cel?;
        let end = self.exposure.range(frame + 1..).next().map_or(i32::MAX, |(k, _)| *k);
        Some(CelSpan { start, end, cel })
    }

    /// Cels vecinos para el papel cebolla: el del tramo anterior y el del siguiente.
    pub fn neighbor_cels(&self, frame: i32) -> (Option<u32>, Option<u32>) {
        let cur = self.cel_at(frame);
        let cur_start = self.exposure.range(..=frame).next_back().map_or(i32::MIN, |(k, _)| *k);
        let prev = self.exposure.range(..cur_start).rev().find_map(|(_, v)| v.filter(|c| Some(*c) != cur));
        let next = self.exposure.range(frame + 1..).find_map(|(_, v)| v.filter(|c| Some(*c) != cur));
        (prev, next)
    }

    /// Hay dibujo visible en ese frame.
    pub fn has_cel(&self, frame: i32) -> bool {
        self.surface(frame).is_some_and(|s| !s.is_empty())
    }

    /// Número de tramos de cel visibles en `min_frame..=max_frame`.
    pub fn cel_count(&self, min_frame: i32, max_frame: i32) -> usize {
        self.spans(min_frame, max_frame).len()
    }

    /// Crea un cel vacío (nombre = número consecutivo) y devuelve su id.
    fn create_cel(&mut self, w: u32, h: u32) -> u32 {
        let id = self.next_cel;
        self.next_cel += 1;
        let n = self.cels.len() + 1;
        let mut name = n.to_string();
        let mut k = n;
        while self.cels.values().any(|c| c.name == name) {
            k += 1;
            name = k.to_string();
        }
        self.cels.insert(id, Cel::new(name, TiledSurface::new(w, h)));
        id
    }

    /// Expone `cel` solo en `frame` (1 frame); lo que se veía después continúa desde `frame + 1`.
    fn expose_one(&mut self, frame: i32, cel: Option<u32>) {
        let before_next = self.raw_at(frame + 1);
        self.exposure.insert(frame, cel);
        self.exposure.entry(frame + 1).or_insert(before_next);
        self.normalize_exposure();
    }

    /// Valor de exposición vigente en `frame` (incluye vacío explícito).
    fn raw_at(&self, frame: i32) -> Option<u32> {
        self.exposure.range(..=frame).next_back().and_then(|(_, v)| *v)
    }

    /// Elimina claves redundantes (igual a la anterior) y vacíos iniciales.
    fn normalize_exposure(&mut self) {
        let mut prev: Option<Option<u32>> = None;
        let mut remove = Vec::new();
        for (k, v) in self.exposure.iter() {
            match prev {
                None if v.is_none() => remove.push(*k),
                Some(p) if p == *v => remove.push(*k),
                _ => prev = Some(*v),
            }
        }
        for k in remove {
            self.exposure.remove(&k);
        }
    }

    /// Bytes de píxeles reservados por esta capa.
    pub fn bytes(&self) -> usize {
        self.static_surf.as_ref().map_or(0, |s| s.bytes())
            + self.cels.values().map(|c| c.bytes()).sum::<usize>()
            + self.mask.as_ref().map_or(0, |s| s.bytes())
    }

    /// (bytes descomprimidos, bytes comprimidos) de esta capa.
    pub fn memory_split(&self) -> (usize, usize) {
        let hot = self.static_surf.as_ref().map_or(0, |s| s.bytes())
            + self.mask.as_ref().map_or(0, |s| s.bytes())
            + self.cels.values().map(|c| c.hot_bytes()).sum::<usize>();
        (hot, self.cels.values().map(|c| c.packed_bytes()).sum())
    }

    /// Teselas reservadas en total (todas las superficies).
    pub fn allocated_tiles(&self) -> usize {
        self.static_surf.as_ref().map_or(0, |s| s.allocated_tiles())
            + self.cels.values().map(|c| c.allocated_tiles()).sum::<usize>()
    }
}

// ---------------------------------------------------------------------------
// Historial
// ---------------------------------------------------------------------------

/// Estado de una tesela antes y después de una operación (`None` = transparente).
struct TilePatch {
    t: usize,
    before: Option<Tile>,
    after: Option<Tile>,
}

enum HistoryEntry {
    /// Teselas que una operación de píxeles cambió realmente.
    Pixels {
        layer_id: u32,
        /// Cel modificado (`None` = superficie estática).
        cel: Option<u32>,
        /// `true`: los parches son de la máscara de la capa (no de sus píxeles).
        mask: bool,
        patches: Vec<TilePatch>,
    },
    /// Cambio estructural del árbol de capas (orden, carpetas, altas/bajas, combinaciones).
    /// `before`/`after`: orden de ids + carpeta padre; las capas se mueven por id (los píxeles
    /// no se copian). `spare` guarda las capas que NO están en el documento en este momento.
    Tree {
        before: Vec<LayerMeta>,
        after: Vec<LayerMeta>,
        active_before: usize,
        active_after: usize,
        spare: Vec<Layer>,
    },
    /// Intercambia la máscara de una capa con la guardada (crear / borrar máscara). Simétrico.
    MaskSwap {
        layer_id: u32,
        other: Option<TiledSurface>,
        other_enabled: bool,
    },
    /// Activa / desactiva la máscara de la capa (se invierte a sí mismo).
    MaskEnabled { layer_id: u32 },
    /// Cambio de una capa de texto (edición o rasterizado): intercambia los datos de texto y,
    /// si `surf` es `Some`, la superficie estática. Simétrico.
    TextSwap {
        layer_id: u32,
        text: Option<TextData>,
        surf: Option<Option<TiledSurface>>,
    },
    /// Varias entradas que se deshacen / rehacen como un solo paso.
    Batch(Vec<HistoryEntry>),
    /// Cambio en la hoja de exposición y/o cels creados o eliminados.
    /// `added`/`removed`: el `Option<Cel>` guarda el cel mientras no está en la capa.
    Anim {
        layer_id: u32,
        before: BTreeMap<i32, Option<u32>>,
        after: BTreeMap<i32, Option<u32>>,
        added: Vec<(u32, Option<Cel>)>,
        removed: Vec<(u32, Option<Cel>)>,
    },
    LayerAdded {
        index: usize,
        layer: Option<Layer>,
    },
    LayerRemoved {
        index: usize,
        layer: Option<Layer>,
    },
    /// Cambio de selección.
    Selection {
        before: Option<Selection>,
        after: Option<Selection>,
    },
    /// Combinar hacia abajo: `upper` (ausente tras rehacer) y la versión alterna de la inferior.
    Merged {
        index: usize,
        upper: Option<Layer>,
        other: Layer,
    },
    /// Operación de lienzo (tamaño, recorte, resolución, rotar / voltear): intercambia el conjunto
    /// completo de capas, el tamaño y la selección. Simétrico.
    Canvas {
        w: u32,
        h: u32,
        layers: Vec<Layer>,
        selection: Option<Selection>,
        geom: Box<canvas_ops::CanvasGeom>,
    },
}

impl HistoryEntry {
    fn bytes(&self) -> usize {
        match self {
            HistoryEntry::Pixels { patches, .. } => patches
                .iter()
                .map(|p| (p.before.is_some() as usize + p.after.is_some() as usize) * TILE_BYTES)
                .sum(),
            HistoryEntry::Tree { before, after, spare, .. } => {
                (before.len() + after.len()) * std::mem::size_of::<LayerMeta>() + spare.iter().map(|l| l.bytes()).sum::<usize>()
            }
            HistoryEntry::MaskSwap { other, .. } => other.as_ref().map_or(0, |s| s.bytes()),
            HistoryEntry::MaskEnabled { .. } => 0,
            HistoryEntry::TextSwap { surf, .. } => surf.as_ref().and_then(|s| s.as_ref()).map_or(0, |s| s.bytes()),
            HistoryEntry::Batch(v) => v.iter().map(|e| e.bytes()).sum(),
            HistoryEntry::LayerAdded { layer, .. } | HistoryEntry::LayerRemoved { layer, .. } => {
                layer.as_ref().map_or(0, |l| l.bytes())
            }
            HistoryEntry::Merged { upper, other, .. } => upper.as_ref().map_or(0, |l| l.bytes()) + other.bytes(),
            HistoryEntry::Canvas { layers, selection, .. } => {
                layers.iter().map(|l| l.bytes()).sum::<usize>() + selection.as_ref().map_or(0, |s| s.mask.len())
            }
            HistoryEntry::Selection { before, after } => {
                before.as_ref().map_or(0, |s| s.mask.len()) + after.as_ref().map_or(0, |s| s.mask.len())
            }
            HistoryEntry::Anim { added, removed, .. } => added
                .iter()
                .chain(removed.iter())
                .map(|(_, c)| c.as_ref().map_or(0, |c| c.bytes()))
                .sum(),
        }
    }
}

/// Reducción por "máxima cobertura": cada píxel de la miniatura guarda el píxel más opaco de su
/// bloque, así las líneas finas no desaparecen. `rect` es el rectángulo de la tesela en el documento.
pub(crate) fn thumb_blit(out: &mut [u8], doc_w: u32, doc_h: u32, tw: u32, th: u32, rect: Rect, tile: &[u8]) {
    let (w, h) = (doc_w as u64, doc_h as u64);
    for y in rect[1]..rect[3] {
        let ty = ((y as u64 * th as u64) / h) as u32;
        let row = ((y - rect[1]) * TILE) as usize * 4;
        for x in rect[0]..rect[2] {
            let si = row + ((x - rect[0]) as usize) * 4;
            let a = tile[si + 3];
            if a == 0 {
                continue;
            }
            let tx = ((x as u64 * tw as u64) / w) as u32;
            let di = ((ty * tw + tx) * 4) as usize;
            if a > out[di + 3] {
                out[di..di + 4].copy_from_slice(&tile[si..si + 4]);
            }
        }
    }
}

pub struct OnionSkin {
    pub enabled: bool,
    pub opacity: f32,
    pub prev_tint: [u8; 3],
    pub next_tint: [u8; 3],
}

/// Trazo en curso: copia-en-escritura por tesela (la primera vez que se toca se guarda su estado).
struct StrokeSession {
    layer_idx: usize,
    /// Superficie que se pinta: píxeles de la capa o su máscara.
    target: StrokeTarget,
    /// Cel que se pinta (`None` = capa estática).
    cel: Option<u32>,
    dirty: Option<Rect>,
    saved: Vec<bool>,
    backups: Vec<(usize, Option<Tile>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StrokeTarget {
    Pixels,
    Mask,
}

/// Superficie destino de un trazo (píxeles del cel o máscara de la capa).
fn stroke_surface<'a>(layers: &'a mut [Layer], s: &StrokeSession, w: u32, h: u32) -> Option<&'a mut TiledSurface> {
    let layer = layers.get_mut(s.layer_idx)?;
    match s.target {
        StrokeTarget::Pixels => layer.cel_surface_mut(s.cel, w, h),
        StrokeTarget::Mask => layer.mask.as_mut(),
    }
}

/// Lienzo del trazo: guarda el estado previo de cada tesela antes de que el pincel la modifique.
pub struct StrokeCanvas<'a> {
    surf: &'a mut TiledSurface,
    saved: &'a mut Vec<bool>,
    backups: &'a mut Vec<(usize, Option<Tile>)>,
}

impl Canvas for StrokeCanvas<'_> {
    fn size(&self) -> (u32, u32) {
        (self.surf.w, self.surf.h)
    }

    fn for_each_chunk_mut(&mut self, rect: Rect, create: bool, f: &mut dyn FnMut(&mut [u8], usize, u32, u32, Rect)) {
        if let Some(r) = rect_clamp(rect, self.surf.w, self.surf.h) {
            for ty in r[1] / TILE..=(r[3] - 1) / TILE {
                for tx in r[0] / TILE..=(r[2] - 1) / TILE {
                    let t = (ty * self.surf.tx + tx) as usize;
                    if !self.saved[t] {
                        self.saved[t] = true;
                        self.backups.push((t, self.surf.clone_tile(t)));
                    }
                }
            }
        }
        self.surf.for_each_chunk_mut(rect, create, f);
    }
}

pub struct Document {
    pub width: u32,
    pub height: u32,
    /// De abajo hacia arriba.
    pub layers: Vec<Layer>,
    pub active: usize,
    /// Edición de máscara: si es `true` y la capa activa tiene máscara, trazos / relleno /
    /// filtros / borrar actúan sobre la máscara y no sobre los píxeles (ver `editing_mask`).
    pub edit_mask: bool,
    pub frame: i32,
    pub onion: OnionSkin,
    /// Composición final RGBA (no premultiplicada), tamaño completo del documento.
    pub composite: Vec<u8>,
    dirty: Option<Rect>,
    next_id: u32,
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    history_bytes: usize,
    pub history_cap_bytes: usize,
    stroke: Option<StrokeSession>,
    /// Selección activa (máscara 0..255 del tamaño del documento) y su revisión.
    selection: Option<Selection>,
    pub selection_rev: u64,
    /// Contenido levantado para transformar (Ctrl+T / Mover).
    floating: Option<Floating>,
    /// Sesión de Licuar en curso (ver `liquify.rs`).
    liquify: Option<liquify::LiquifySession>,
    /// Contador que aumenta con cada cambio visible (para cachés de miniaturas, etc.).
    pub revision: u64,
    /// Contador de ediciones de contenido (entradas de historial, deshacer y rehacer; la
    /// selección no cuenta). Sirve para detectar cambios sin guardar: nunca retrocede.
    edit_serial: u64,
    /// Portapapeles de cels (copiar / pegar en la línea de tiempo).
    cel_clipboard: Option<TiledSurface>,
    /// Presupuesto de píxeles descomprimidos de cels de animación (ver `cel.rs`).
    cel_budget_bytes: usize,
    /// Contador LRU de residencia de cels.
    cel_tick: u64,
    /// Última selección descartada (para "Reseleccionar").
    last_selection: Option<Selection>,
    /// Portapapeles de píxeles (copiar / cortar / pegar capa).
    clipboard: Option<Floating>,
    /// Visibilidad previa de las capas (por id) mientras "Mostrar solo esta capa" está activo.
    solo_restore: Option<Vec<(u32, bool)>>,
    /// Reglas del documento (lineal, simetría, perspectiva…): ver `ruler.rs`.
    pub rulers: ruler::RulerSet,
    /// Tipo, resolución, modo de color y guías (ver `meta.rs`; se cambia con `set_meta`).
    meta: DocMeta,
}

impl Document {
    pub fn new(width: u32, height: u32) -> Self {
        let mut doc = Self {
            width,
            height,
            layers: Vec::new(),
            active: 0,
            edit_mask: false,
            frame: 1,
            onion: OnionSkin {
                enabled: true,
                opacity: 0.35,
                prev_tint: [236, 132, 170],
                next_tint: [129, 170, 240],
            },
            composite: vec![0u8; width as usize * height as usize * 4],
            dirty: None,
            next_id: 1,
            undo: Vec::new(),
            redo: Vec::new(),
            history_bytes: 0,
            history_cap_bytes: 256 * 1024 * 1024,
            stroke: None,
            selection: None,
            selection_rev: 0,
            floating: None,
            liquify: None,
            revision: 0,
            edit_serial: 0,
            cel_clipboard: None,
            cel_budget_bytes: cel::DEFAULT_CEL_BUDGET,
            cel_tick: 0,
            last_selection: None,
            clipboard: None,
            solo_restore: None,
            rulers: ruler::RulerSet::default(),
            meta: DocMeta::default(),
        };
        let paper_id = doc.alloc_id();
        let mut paper = Layer::new(paper_id, "Papel", false);
        paper.paper = Some([255, 255, 255]);
        paper.locked = true;
        doc.layers.push(paper);
        let id = doc.alloc_id();
        doc.layers.push(Layer::new(id, "Capa 1", true));
        doc.active = 1;
        doc.mark_all_dirty();
        doc
    }

    /// Reconstruye un documento a partir de capas cargadas (E/S de proyectos).
    pub(crate) fn from_layers(width: u32, height: u32, layers: Vec<Layer>, active: usize, frame: i32) -> Self {
        let mut d = Self::new(width, height);
        d.next_id = layers.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        d.active = active.min(layers.len().saturating_sub(1));
        d.layers = layers;
        tree::normalize_tree(&mut d.layers);
        d.frame = frame; // puede ser <= 0 (pre-roll); quien carga lo valida contra su rango
        d.ensure_resident();
        d.mark_all_dirty();
        d
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    #[inline]
    fn tile_count(&self) -> usize {
        (self.width.div_ceil(TILE) * self.height.div_ceil(TILE)) as usize
    }

    #[inline]
    fn tile_rect(&self, t: usize) -> Rect {
        let tx = self.width.div_ceil(TILE);
        let t = t as u32;
        let (x0, y0) = ((t % tx) * TILE, (t / tx) * TILE);
        [x0, y0, (x0 + TILE).min(self.width), (y0 + TILE).min(self.height)]
    }

    pub fn mark_all_dirty(&mut self) {
        self.revision += 1;
        self.dirty = Some([0, 0, self.width, self.height]);
    }

    pub fn mark_dirty(&mut self, r: Rect) {
        if let Some(r) = rect_clamp(r, self.width, self.height) {
            self.revision += 1;
            self.dirty = Some(rect_union(self.dirty, r));
        }
    }

    /// Miniatura RGBA (`tw`x`th`, vecino más cercano) de la capa `idx` en `frame`.
    /// El papel devuelve su color sólido. No reserva el cel.
    pub fn layer_thumbnail(&self, idx: usize, frame: i32, tw: u32, th: u32) -> Vec<u8> {
        let mut out = vec![0u8; (tw * th * 4) as usize];
        let Some(l) = self.layers.get(idx) else { return out };
        if let Some(c) = l.paper {
            for p in out.chunks_exact_mut(4) {
                p.copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
            return out;
        }
        let Some(s) = l.surface_cow(frame) else { return out };
        self.surface_thumbnail(&s, tw, th)
    }

    /// Miniatura de una superficie por "máxima cobertura" (ver `layer_thumbnail`).
    pub fn surface_thumbnail(&self, s: &TiledSurface, tw: u32, th: u32) -> Vec<u8> {
        let mut out = vec![0u8; (tw * th * 4) as usize];
        for t in s.allocated_indices() {
            thumb_blit(&mut out, self.width, self.height, tw, th, s.tile_rect(t), s.tile(t).unwrap());
        }
        out
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty.is_some()
    }

    pub fn active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active)
    }

    pub fn active_layer_mut(&mut self) -> Option<&mut Layer> {
        self.layers.get_mut(self.active)
    }

    pub fn set_frame(&mut self, frame: i32) {
        if frame != self.frame {
            self.frame = frame;
            self.ensure_resident();
            self.mark_all_dirty();
        }
    }

    /// Bytes de píxeles de capas + historial.
    pub fn memory_bytes(&self) -> (usize, usize) {
        (self.layers.iter().map(|l| l.bytes()).sum(), self.history_bytes)
    }

    // ----- Composición -------------------------------------------------------

    /// Recompone el rectángulo sucio en `self.composite` y lo devuelve (para subirlo a GPU).
    ///
    /// Semántica de carpetas (como CSP / Photoshop): una carpeta oculta oculta todo su contenido;
    /// "Pasar a través" compone los hijos directamente sobre lo de abajo (la opacidad y la
    /// máscara de la carpeta multiplican a los hijos); cualquier otro modo compone los hijos en
    /// un grupo aislado que luego se fusiona con el modo, opacidad y máscara de la carpeta. El
    /// recorte (`clip_below`) actúa entre hermanos del mismo nivel.
    pub fn composite_dirty(&mut self) -> Option<Rect> {
        let rect = self.dirty.take()?;
        let rect = rect_clamp(rect, self.width, self.height)?;
        self.ensure_resident();
        let frame = self.frame;
        let layers = &self.layers;

        // Cels de papel cebolla de la capa activa (si es animada).
        let onion: Vec<(&TiledSurface, [f32; 3])> = match layers.get(self.active) {
            Some(l) if self.onion.enabled && l.animated && l.visible => {
                let mut v = Vec::with_capacity(2);
                let (prev, next) = l.neighbor_cels(frame);
                if let Some(c) = prev.and_then(|c| l.cel(c)) {
                    v.push((c.surf(), rgb_f(self.onion.prev_tint)));
                }
                if let Some(c) = next.and_then(|c| l.cel(c)) {
                    v.push((c.surf(), rgb_f(self.onion.next_tint)));
                }
                v
            }
            _ => Vec::new(),
        };
        let plan = build_plan(layers, None);
        let masks = mask_refs(layers);
        let env = RowEnv {
            layers,
            masks: &masks,
            frame,
            onion: &onion,
            onion_opacity: self.onion.opacity,
            width: self.width,
            color_mode: self.meta.color_mode,
        };
        render_rows(&env, &plan, rect, &mut self.composite);
        Some(rect)
    }

    /// Compone `plan` en un búfer RGBA nuevo del tamaño del documento (sin papel cebolla).
    /// Siempre en color: su resultado se convierte en píxeles de capa (combinar / acoplar).
    pub(crate) fn render_plan(&self, plan: &[Node]) -> Vec<u8> {
        let masks = mask_refs(&self.layers);
        let env = RowEnv {
            layers: &self.layers,
            masks: &masks,
            frame: self.frame,
            onion: &[],
            onion_opacity: 0.0,
            width: self.width,
            color_mode: ColorMode::Color,
        };
        let mut buf = vec![0u8; (self.width * self.height * 4) as usize];
        render_rows(&env, plan, [0, 0, self.width, self.height], &mut buf);
        buf
    }

    /// Copia el rectángulo de la composición a un búfer compacto RGBA (para subida parcial a GPU).
    pub fn copy_composite_rect(&self, r: Rect, out: &mut Vec<u8>) {
        let w = self.width as usize;
        let (x0, y0, x1, y1) = (r[0] as usize, r[1] as usize, r[2] as usize, r[3] as usize);
        out.clear();
        out.reserve((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            out.extend_from_slice(&self.composite[(y * w + x0) * 4..(y * w + x1) * 4]);
        }
    }

    /// Muestrea el color compuesto en coordenadas de documento.
    pub fn sample_composite(&self, x: f32, y: f32) -> Option<[f32; 3]> {
        let (px, py) = (x.floor() as i64, y.floor() as i64);
        if px < 0 || py < 0 || px >= self.width as i64 || py >= self.height as i64 {
            return None;
        }
        let i = ((py as usize) * self.width as usize + px as usize) * 4;
        let c = &self.composite[i..i + 4];
        Some([c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0])
    }

    // ----- Trazos ------------------------------------------------------------

    /// Prepara la capa activa para recibir un trazo. Devuelve error si no es editable.
    /// Coste O(1): no copia píxeles (copia-en-escritura por tesela).
    pub fn begin_stroke(&mut self) -> Result<(), &'static str> {
        let (w, h, frame, idx, tiles) = (self.width, self.height, self.frame, self.active, self.tile_count());
        if idx >= self.layers.len() {
            return Err("No hay capa activa");
        }
        let to_mask = self.editing_mask();
        self.ensure_resident();
        if self.layers[idx].paper.is_some() {
            return Err("La capa de papel no se puede pintar");
        }
        if self.is_locked(idx) {
            return Err("La capa está bloqueada");
        }
        if !self.is_shown(idx) {
            return Err("La capa está oculta");
        }
        let layer = &mut self.layers[idx];
        if !to_mask {
            // Pintar sobre una capa de texto la rasteriza (deja de ser editable como texto).
            layer.text = None;
        }
        if to_mask {
            // La máscara existe en cualquier capa (también carpetas) y no crea cels.
            self.stroke = Some(StrokeSession {
                layer_idx: idx,
                target: StrokeTarget::Mask,
                cel: None,
                dirty: None,
                saved: vec![false; tiles],
                backups: Vec::new(),
            });
            return Ok(());
        }
        if layer.folder {
            return Err("Selecciona una capa dentro de la carpeta");
        }
        let cel = if layer.animated {
            match layer.cel_at(frame) {
                Some(c) => Some(c),
                None => {
                    // Frame vacío: como en Flash, dibujar crea un cel nuevo de 1 frame.
                    let before = layer.exposure.clone();
                    let id = layer.create_cel(w, h);
                    layer.expose_one(frame, Some(id));
                    let after = layer.exposure.clone();
                    let layer_id = layer.id;
                    self.push_history(HistoryEntry::Anim { layer_id, before, after, added: vec![(id, None)], removed: vec![] });
                    Some(id)
                }
            }
        } else {
            layer.cel_surface_mut(None, w, h);
            None
        };
        self.stroke = Some(StrokeSession {
            layer_idx: idx,
            target: StrokeTarget::Pixels,
            cel,
            dirty: None,
            saved: vec![false; tiles],
            backups: Vec::new(),
        });
        Ok(())
    }

    /// (capa, cel) del trazo en curso sobre píxeles de un cel (para la residencia).
    pub(crate) fn stroke_cel(&self) -> Option<(usize, Option<u32>)> {
        self.stroke.as_ref().filter(|s| s.target == StrokeTarget::Pixels).map(|s| (s.layer_idx, s.cel))
    }

    pub fn is_stroking(&self) -> bool {
        self.stroke.is_some()
    }

    /// Lienzo del trazo en curso.
    pub fn stroke_canvas(&mut self) -> Option<StrokeCanvas<'_>> {
        let (w, h) = (self.width, self.height);
        let s = self.stroke.as_mut()?;
        let surf = stroke_surface(&mut self.layers, s, w, h)?;
        Some(StrokeCanvas { surf, saved: &mut s.saved, backups: &mut s.backups })
    }

    /// Notifica la región tocada por un sello; aplica el bloqueo de alfa y marca sucio.
    pub fn after_stamp(&mut self, r: Rect) {
        let Some(r) = rect_clamp(r, self.width, self.height) else { return };
        let (w, h) = (self.width, self.height);
        let tx = w.div_ceil(TILE);
        let Some(s) = self.stroke.as_mut() else { return };
        s.dirty = Some(rect_union(s.dirty, r));
        // El bloqueo de alfa no se aplica a la máscara.
        let lock_alpha = self.layers[s.layer_idx].lock_alpha && s.target == StrokeTarget::Pixels;
        let sel = self.selection.as_ref();
        if lock_alpha || sel.is_some() {
            let Some(surf) = stroke_surface(&mut self.layers, s, w, h) else { return };
            // Solo las teselas que intersectan el sello actual (no todas las del trazo).
            for (t, before) in s.backups.iter() {
                let t32 = *t as u32;
                let tr = [(t32 % tx) * TILE, (t32 / tx) * TILE, ((t32 % tx) + 1) * TILE, ((t32 / tx) + 1) * TILE];
                let ix = [tr[0].max(r[0]), tr[1].max(r[1]), tr[2].min(r[2]), tr[3].min(r[3])];
                if ix[2] <= ix[0] || ix[3] <= ix[1] {
                    continue;
                }
                if lock_alpha {
                    match before {
                        // La tesela estaba vacía: con el alfa bloqueado debe seguir vacía.
                        None => {
                            surf.replace_tile(*t, None);
                            continue;
                        }
                        Some(b) => {
                            if let Some(cur) = surf.tile_mut(*t) {
                                for (c, o) in cur.chunks_exact_mut(4).zip(b.chunks_exact(4)) {
                                    c[3] = o[3];
                                }
                            }
                        }
                    }
                }
                if let Some(sel) = sel {
                    // Fuera de la selección se conserva el estado previo; en el borde se mezcla.
                    let cur = match before {
                        Some(_) => surf.tile_mut_or_create(*t),
                        None => match surf.tile_mut(*t) {
                            Some(c) => c,
                            None => continue,
                        },
                    };
                    for y in ix[1]..ix[3] {
                        let mrow = (y * w) as usize;
                        let trow = ((y - tr[1]) * TILE) as usize;
                        for x in ix[0]..ix[2] {
                            let m = sel.mask[mrow + x as usize] as u32;
                            if m == 255 {
                                continue;
                            }
                            let i = (trow + (x - tr[0]) as usize) * 4;
                            for k in 0..4 {
                                let o = before.as_ref().map_or(0, |b| b[i + k]) as u32;
                                let c = cur[i + k] as u32;
                                cur[i + k] = ((o * (255 - m) + c * m + 127) / 255) as u8;
                            }
                        }
                    }
                }
            }
        }
        self.mark_dirty(r);
    }

    /// Cierra el trazo: libera teselas que quedaron vacías y guarda en el historial solo las
    /// teselas que cambiaron.
    pub fn end_stroke(&mut self) {
        let Some(s) = self.stroke.take() else { return };
        let (w, h) = (self.width, self.height);
        let layer_id = self.layers[s.layer_idx].id;
        let Some(surf) = stroke_surface(&mut self.layers, &s, w, h) else { return };
        let mut patches = Vec::new();
        for (t, before) in s.backups {
            surf.compact_tile(t);
            let after = surf.clone_tile(t);
            if before != after {
                patches.push(TilePatch { t, before, after });
            }
        }
        if !patches.is_empty() {
            self.push_history(HistoryEntry::Pixels { layer_id, cel: s.cel, mask: s.target == StrokeTarget::Mask, patches });
        }
    }

    /// Ver `edit_serial` (campo).
    pub fn edit_serial(&self) -> u64 {
        self.edit_serial
    }

    /// Cuenta `e` como cambio de contenido (la selección no se guarda en el proyecto).
    fn note_edit(&mut self, e: &HistoryEntry) {
        if !matches!(e, HistoryEntry::Selection { .. }) {
            self.edit_serial += 1;
        }
    }

    fn push_history(&mut self, e: HistoryEntry) {
        self.note_edit(&e);
        self.history_bytes += e.bytes();
        self.undo.push(e);
        for r in self.redo.drain(..) {
            self.history_bytes = self.history_bytes.saturating_sub(r.bytes());
        }
        while self.history_bytes > self.history_cap_bytes && self.undo.len() > 1 {
            let old = self.undo.remove(0);
            self.history_bytes = self.history_bytes.saturating_sub(old.bytes());
        }
        self.ensure_resident();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(e) = self.undo.pop() else { return false };
        self.note_edit(&e);
        let old = e.bytes();
        let e = self.apply_history(e, true);
        self.history_bytes = (self.history_bytes + e.bytes()).saturating_sub(old);
        self.redo.push(e);
        self.ensure_resident();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(e) = self.redo.pop() else { return false };
        self.note_edit(&e);
        let old = e.bytes();
        let e = self.apply_history(e, false);
        self.history_bytes = (self.history_bytes + e.bytes()).saturating_sub(old);
        self.undo.push(e);
        self.ensure_resident();
        true
    }

    fn apply_history(&mut self, e: HistoryEntry, undoing: bool) -> HistoryEntry {
        let (w, h) = (self.width, self.height);
        match e {
            HistoryEntry::Pixels { layer_id, cel, mask, patches } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    let mut rect: Option<Rect> = None;
                    for p in &patches {
                        let tile = if undoing { p.before.clone() } else { p.after.clone() };
                        let surf = if mask {
                            Some(self.layers[idx].mask.get_or_insert_with(|| TiledSurface::new(w, h)))
                        } else {
                            self.layers[idx].cel_surface_mut(cel, w, h)
                        };
                        if let Some(surf) = surf {
                            surf.replace_tile(p.t, tile);
                        }
                        rect = Some(rect_union(rect, self.tile_rect(p.t)));
                    }
                    self.active = idx;
                    // Si el cel no se ve en el frame actual, saltar a donde se expone.
                    if let (Some(c), false) = (cel, mask) {
                        let l = &self.layers[idx];
                        if l.cel_at(self.frame) != Some(c) {
                            if let Some(f) = l.exposure.iter().find(|(_, v)| **v == Some(c)).map(|(f, _)| *f) {
                                // Puede caer en pre-roll oculto; la app recorta al rango visible.
                                self.frame = f;
                                self.mark_all_dirty();
                            }
                        }
                    }
                    if let Some(r) = rect {
                        self.mark_dirty(r);
                    }
                }
                HistoryEntry::Pixels { layer_id, cel, mask, patches }
            }
            HistoryEntry::Tree { before, after, active_before, active_after, mut spare } => {
                let target = if undoing { &before } else { &after };
                self.apply_tree(target, &mut spare);
                self.active = if undoing { active_before } else { active_after }.min(self.layers.len().saturating_sub(1));
                self.mark_all_dirty();
                HistoryEntry::Tree { before, after, active_before, active_after, spare }
            }
            HistoryEntry::MaskSwap { layer_id, mut other, mut other_enabled } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    let l = &mut self.layers[idx];
                    std::mem::swap(&mut l.mask, &mut other);
                    std::mem::swap(&mut l.mask_enabled, &mut other_enabled);
                    self.active = idx;
                    self.mark_all_dirty();
                }
                HistoryEntry::MaskSwap { layer_id, other, other_enabled }
            }
            HistoryEntry::MaskEnabled { layer_id } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    self.layers[idx].mask_enabled = !self.layers[idx].mask_enabled;
                    self.active = idx;
                    self.mark_all_dirty();
                }
                HistoryEntry::MaskEnabled { layer_id }
            }
            HistoryEntry::TextSwap { layer_id, text, surf } => self.apply_text_swap(layer_id, text, surf),
            HistoryEntry::Batch(v) => {
                let mut out = Vec::with_capacity(v.len());
                if undoing {
                    for e in v.into_iter().rev() {
                        out.push(self.apply_history(e, true));
                    }
                    out.reverse();
                } else {
                    for e in v {
                        out.push(self.apply_history(e, false));
                    }
                }
                HistoryEntry::Batch(out)
            }
            HistoryEntry::Selection { before, after } => {
                self.selection = if undoing { before.clone() } else { after.clone() };
                self.selection_rev += 1;
                HistoryEntry::Selection { before, after }
            }
            HistoryEntry::Anim { layer_id, before, after, mut added, mut removed } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    let l = &mut self.layers[idx];
                    // Deshacer: quitar los añadidos y reponer los eliminados (rehacer al revés).
                    let (take, give) = if undoing { (&mut added, &mut removed) } else { (&mut removed, &mut added) };
                    for (id, slot) in take.iter_mut() {
                        *slot = l.cels.remove(id);
                    }
                    for (id, slot) in give.iter_mut() {
                        if let Some(c) = slot.take() {
                            l.cels.insert(*id, c);
                        }
                    }
                    l.exposure = if undoing { before.clone() } else { after.clone() };
                    self.active = idx;
                    self.mark_all_dirty();
                }
                HistoryEntry::Anim { layer_id, before, after, added, removed }
            }
            HistoryEntry::LayerAdded { index, mut layer } => {
                if undoing {
                    layer = Some(self.layers.remove(index));
                    self.active = self.active.min(self.layers.len().saturating_sub(1));
                } else if let Some(l) = layer.take() {
                    self.layers.insert(index, l);
                    self.active = index;
                }
                self.mark_all_dirty();
                HistoryEntry::LayerAdded { index, layer }
            }
            HistoryEntry::LayerRemoved { index, mut layer } => {
                if undoing {
                    if let Some(l) = layer.take() {
                        self.layers.insert(index, l);
                        self.active = index;
                    }
                } else {
                    layer = Some(self.layers.remove(index));
                    self.active = self.active.min(self.layers.len().saturating_sub(1));
                }
                self.mark_all_dirty();
                HistoryEntry::LayerRemoved { index, layer }
            }
            HistoryEntry::Merged { index, mut upper, mut other } => {
                std::mem::swap(&mut self.layers[index - 1], &mut other);
                if undoing {
                    if let Some(u) = upper.take() {
                        self.layers.insert(index, u);
                    }
                    self.active = index;
                } else {
                    upper = Some(self.layers.remove(index));
                    self.active = index - 1;
                }
                self.mark_all_dirty();
                HistoryEntry::Merged { index, upper, other }
            }
            HistoryEntry::Canvas { mut w, mut h, mut layers, mut selection, mut geom } => {
                std::mem::swap(&mut self.meta.guides, &mut geom.guides);
                if let Some(dpi) = &mut geom.dpi {
                    std::mem::swap(&mut self.meta.dpi, dpi);
                }
                std::mem::swap(&mut self.layers, &mut layers);
                std::mem::swap(&mut self.width, &mut w);
                std::mem::swap(&mut self.height, &mut h);
                std::mem::swap(&mut self.selection, &mut selection);
                self.active = self.active.min(self.layers.len().saturating_sub(1));
                self.after_canvas_change();
                HistoryEntry::Canvas { w, h, layers, selection, geom }
            }
        }
    }

    // ----- Operaciones de capa ----------------------------------------------

    /// Crea una capa raster encima de la activa.
    pub fn add_layer(&mut self, animated: bool) {
        let id = self.alloc_id();
        let n = self.layers.iter().filter(|l| l.paper.is_none()).count() + 1;
        let mut layer = Layer::new(id, format!("Capa {}", n), animated);
        let (index, parent) = self.new_layer_slot();
        layer.parent = parent;
        self.layers.insert(index, layer);
        self.active = index;
        self.push_history(HistoryEntry::LayerAdded { index, layer: None });
        self.mark_all_dirty();
    }

    /// Crea una capa estática con una imagen RGBA (se recorta al tamaño del documento).
    pub fn add_image_layer(&mut self, name: impl Into<String>, rgba: &[u8], img_w: u32, img_h: u32) {
        let id = self.alloc_id();
        let mut layer = Layer::new(id, name, false);
        layer.static_surf = Some(TiledSurface::from_rgba(self.width, self.height, rgba, img_w, img_h));
        let (index, parent) = self.new_layer_slot();
        layer.parent = parent;
        self.layers.insert(index, layer);
        self.active = index;
        self.push_history(HistoryEntry::LayerAdded { index, layer: None });
        self.mark_all_dirty();
    }

    /// Borra el contenido del cel/capa activo (deshacible). Libera todas sus teselas.
    pub fn clear_active(&mut self) -> Result<(), &'static str> {
        self.begin_stroke()?;
        let (w, h) = (self.width, self.height);
        let s = self.stroke.as_mut().unwrap();
        let Some(surf) = stroke_surface(&mut self.layers, s, w, h) else { return Ok(()) };
        let used: Vec<usize> = surf.allocated_indices().collect();
        for t in used {
            s.saved[t] = true;
            let before = surf.replace_tile(t, None);
            s.backups.push((t, before));
        }
        s.dirty = Some([0, 0, w, h]);
        // Con selección, after_stamp restaura lo que queda fuera de ella.
        self.after_stamp([0, 0, w, h]);
        self.mark_all_dirty();
        self.end_stroke();
        Ok(())
    }

    /// Combina la capa activa con la inferior (mismo tipo animado/estático, misma carpeta).
    /// Las máscaras se hornean antes: la de la capa superior recorta lo que se funde y la de la
    /// inferior se aplica a sus píxeles (la capa resultante no tiene máscara).
    pub fn merge_down(&mut self) -> Result<(), &'static str> {
        let i = self.active;
        if i == 0 || i >= self.layers.len() {
            return Err("No hay capa inferior");
        }
        let (lo, hi) = (&self.layers[i - 1], &self.layers[i]);
        if lo.paper.is_some() || hi.paper.is_some() {
            return Err("No se puede combinar con el papel");
        }
        if lo.folder || hi.folder {
            return Err("Usa «Combinar carpeta» para las carpetas");
        }
        if lo.parent != hi.parent {
            return Err("No hay capa inferior en la misma carpeta");
        }
        if lo.animated != hi.animated {
            return Err("Ambas capas deben ser animadas o estáticas");
        }
        if lo.locked {
            return Err("La capa inferior está bloqueada");
        }
        let (w, h) = (self.width, self.height);
        let upper = self.layers.remove(i);
        let lower_old = self.layers[i - 1].clone();
        // Hornea la máscara de la inferior en sus píxeles.
        {
            let lo = &mut self.layers[i - 1];
            if let Some(m) = lo.mask.take() {
                if lo.mask_enabled {
                    mask::bake_mask_layer(lo, &m);
                }
            }
            lo.mask_enabled = true;
        }
        let opacity = if upper.visible { upper.opacity } else { 0.0 };
        let upper_mask = upper.mask.as_ref().filter(|_| upper.mask_enabled);
        // Pares (cel superior → cel inferior) a combinar; en capas estáticas, (None → None).
        let mut pairs: Vec<(Option<u32>, Option<u32>)> = Vec::new();
        if upper.animated {
            let mut seen = HashSet::new();
            // Todo el rango, incluido el pre-roll (aunque esté oculto): fusionar no pierde cels.
            for span in upper.spans(i32::MIN, i32::MAX - 1) {
                let lo = &mut self.layers[i - 1];
                let target = match lo.cel_at(span.start) {
                    Some(c) => c,
                    None => {
                        let id = lo.create_cel(w, h);
                        let after_end = lo.raw_at(span.end);
                        lo.exposure.insert(span.start, Some(id));
                        lo.exposure.retain(|k, _| *k <= span.start || *k >= span.end);
                        lo.exposure.entry(span.end).or_insert(after_end);
                        lo.normalize_exposure();
                        id
                    }
                };
                if seen.insert((span.cel, target)) {
                    pairs.push((Some(span.cel), Some(target)));
                }
            }
        } else {
            pairs.push((None, None));
        }
        for (src_cel, dst_cel) in pairs {
            let src = match src_cel {
                Some(c) => upper.cel(c).map(|c| c.to_hot()),
                None => upper.static_surf.as_ref().map(std::borrow::Cow::Borrowed),
            };
            let Some(src) = src else { continue };
            let src: &TiledSurface = &src;
            let Some(dst) = self.layers[i - 1].cel_surface_mut(dst_cel, w, h) else { continue };
            let tiles: Vec<usize> = src.allocated_indices().collect();
            let mut masked = vec![0u8; TILE_BYTES];
            for t in tiles {
                let src_tile = src.tile(t).unwrap();
                let src_tile: &[u8] = match upper_mask.and_then(|m| m.tile(t)) {
                    Some(mt) => {
                        masked.copy_from_slice(src_tile);
                        for (p, m) in masked.chunks_exact_mut(4).zip(mt.chunks_exact(4)) {
                            p[3] = ((p[3] as u32 * (255 - m[3] as u32) + 127) / 255) as u8;
                        }
                        &masked
                    }
                    None => src_tile,
                };
                merge_pixels(dst.tile_mut_or_create(t), src_tile, upper.blend.raster_mode(), opacity);
                dst.compact_tile(t);
            }
        }
        self.active = i - 1;
        self.push_history(HistoryEntry::Merged { index: i, upper: Some(upper), other: lower_old });
        self.mark_all_dirty();
        Ok(())
    }

    /// Exporta la superficie de la capa activa en el frame actual a RGBA plano.
    #[allow(dead_code)]
    pub fn active_rgba(&self) -> Option<Vec<u8>> {
        self.active_layer()?.surface(self.frame).map(|s| s.to_rgba())
    }
}

// ---------------------------------------------------------------------------
// Hoja de exposición (cels de animación)
// ---------------------------------------------------------------------------

impl Document {
    /// Aplica `f` a la capa de animación activa registrando el cambio en el historial.
    fn anim_edit(&mut self, f: impl FnOnce(&mut Layer, u32, u32, &mut Vec<(u32, Option<Cel>)>, &mut Vec<(u32, Option<Cel>)>) -> Result<(), &'static str>) -> Result<(), &'static str> {
        let (w, h) = (self.width, self.height);
        let l = self.layers.get_mut(self.active).ok_or("No hay capa activa")?;
        if !l.animated {
            return Err("La capa activa no es una capa de animación");
        }
        if l.locked {
            return Err("La capa está bloqueada");
        }
        let before = l.exposure.clone();
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        f(l, w, h, &mut added, &mut removed)?;
        l.normalize_exposure();
        let after = l.exposure.clone();
        let layer_id = l.id;
        if before != after || !added.is_empty() || !removed.is_empty() {
            self.push_history(HistoryEntry::Anim { layer_id, before, after, added, removed });
            self.mark_all_dirty();
        }
        self.ensure_resident();
        Ok(())
    }

    /// Crea un cel vacío expuesto en `frame` (1 frame) en la capa de animación activa.
    pub fn anim_new_cel(&mut self, frame: i32) -> Result<(), &'static str> {
        self.anim_edit(|l, w, h, added, _| {
            let id = l.create_cel(w, h);
            l.expose_one(frame, Some(id));
            added.push((id, None));
            Ok(())
        })
    }

    /// Deja vacío el tramo que contiene `frame` (el cel sigue existiendo en la carpeta).
    pub fn anim_clear_span(&mut self, frame: i32) -> Result<(), &'static str> {
        self.anim_edit(|l, _, _, _, _| {
            let span = l.span_at(frame).ok_or("No hay cel en ese frame")?;
            l.exposure.insert(span.start, None);
            Ok(())
        })
    }

    /// Cambia la duración (en frames) del tramo que empieza en `start`. Se detiene en el siguiente cel.
    pub fn anim_set_duration(&mut self, start: i32, len: i32) -> Result<(), &'static str> {
        self.anim_edit(|l, _, _, _, _| {
            let span = l.span_at(start).filter(|s| s.start == start).ok_or("No hay cel que empiece en ese frame")?;
            let next_cel_key = l.exposure.range(start + 1..).find(|(_, v)| v.is_some()).map_or(i32::MAX, |(k, _)| *k);
            let new_end = (start + len.max(1)).min(next_cel_key);
            if new_end == span.end {
                return Ok(());
            }
            let after = if new_end < span.end { None } else { l.raw_at(new_end) };
            l.exposure.retain(|k, _| *k <= start || *k >= new_end);
            l.exposure.insert(new_end, after);
            Ok(())
        })
    }

    /// Copia el cel visible en `frame` al portapapeles de cels.
    pub fn anim_copy(&mut self, frame: i32) -> Result<(), &'static str> {
        let l = self.active_layer().ok_or("No hay capa activa")?;
        let surf = l.animated.then(|| l.surface_cow(frame)).flatten().ok_or("No hay cel en ese frame")?;
        self.cel_clipboard = Some(surf.into_owned());
        Ok(())
    }

    pub fn has_cel_clipboard(&self) -> bool {
        self.cel_clipboard.is_some()
    }

    /// Pega el portapapeles como un cel nuevo de 1 frame en `frame`.
    pub fn anim_paste(&mut self, frame: i32) -> Result<(), &'static str> {
        let clip = self.cel_clipboard.clone().ok_or("El portapapeles de cels está vacío")?;
        self.anim_edit(|l, w, h, added, _| {
            let id = l.create_cel(w, h);
            l.cels.get_mut(&id).unwrap().set_surf(clip);
            l.expose_one(frame, Some(id));
            added.push((id, None));
            Ok(())
        })
    }

    /// Expone un cel existente de la carpeta en `frame` (1 frame).
    pub fn anim_expose(&mut self, frame: i32, cel: u32) -> Result<(), &'static str> {
        self.anim_edit(|l, _, _, _, _| {
            if !l.cels.contains_key(&cel) {
                return Err("Ese cel no existe");
            }
            l.expose_one(frame, Some(cel));
            Ok(())
        })
    }

    /// Elimina un cel de la carpeta y todas sus exposiciones.
    pub fn anim_delete_cel(&mut self, cel: u32) -> Result<(), &'static str> {
        self.anim_edit(|l, _, _, _, removed| {
            let c = l.cels.remove(&cel).ok_or("Ese cel no existe")?;
            for v in l.exposure.values_mut() {
                if *v == Some(cel) {
                    *v = None;
                }
            }
            removed.push((cel, Some(c)));
            Ok(())
        })
    }

    /// Renombra un cel de la capa activa.
    pub fn anim_rename_cel(&mut self, cel: u32, name: String) {
        if let Some(c) = self.layers.get_mut(self.active).and_then(|l| l.cel_mut(cel)) {
            c.name = name;
        }
    }

    /// Miniatura de un cel concreto (para la lista de cels de la carpeta).
    pub fn cel_thumbnail(&self, idx: usize, cel: u32, tw: u32, th: u32) -> Vec<u8> {
        match self.layers.get(idx).and_then(|l| l.cel(cel)) {
            Some(c) => (*c.thumbnail(self.width, self.height, tw, th)).clone(),
            None => vec![0u8; (tw * th * 4) as usize],
        }
    }
}

// ---------------------------------------------------------------------------
// Relleno (cubo de pintura)
// ---------------------------------------------------------------------------

/// Qué capas delimitan el relleno ("Referencia múltiple" en Clip Studio).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillReference {
    /// Solo la capa que se edita.
    Editing,
    /// Capas marcadas como referencia (si no hay ninguna, la capa editada).
    ReferenceLayers,
    /// Todas las capas visibles (sin el papel).
    AllLayers,
}

impl FillReference {
    pub const ALL: [FillReference; 3] = [FillReference::Editing, FillReference::ReferenceLayers, FillReference::AllLayers];
    pub fn name(&self) -> &'static str {
        match self {
            FillReference::Editing => "Capa editada",
            FillReference::ReferenceLayers => "Capas de referencia",
            FillReference::AllLayers => "Todas las capas",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FillOptions {
    pub reference: FillReference,
    /// Margen de color 0..100 %.
    pub tolerance: f32,
    /// Cerrar huecos: radio en px de la dilatación de las líneas (0 = desactivado).
    pub close_gap: i32,
    /// Escalado de área en px (+ expande bajo la línea, − contrae).
    pub area_scaling: i32,
    /// Excluir capas borrador de la referencia (por defecto en Clip Studio).
    pub exclude_draft: bool,
}

impl Default for FillOptions {
    fn default() -> Self {
        Self { reference: FillReference::AllLayers, tolerance: 10.0, close_gap: 0, area_scaling: 1, exclude_draft: true }
    }
}

impl Document {
    /// Imagen RGBA plana que delimita el relleno según `reference` (sin el papel).
    /// Solo se recorren las teselas con contenido.
    pub fn reference_rgba(&self, reference: FillReference, exclude_draft: bool) -> Vec<u8> {
        let (w, h, frame) = (self.width, self.height, self.frame);
        let any_ref = self.layers.iter().enumerate().any(|(i, l)| l.reference && !l.folder && self.is_shown(i) && l.paper.is_none());
        let mut acc = TiledSurface::new(w, h);
        let mut masked = vec![0u8; TILE_BYTES];
        for (i, l) in self.layers.iter().enumerate() {
            if l.paper.is_some() || l.folder || !self.is_shown(i) || (exclude_draft && l.draft && i != self.active) {
                continue;
            }
            let include = match reference {
                FillReference::Editing => i == self.active,
                FillReference::ReferenceLayers => if any_ref { l.reference } else { i == self.active },
                FillReference::AllLayers => true,
            };
            if !include {
                continue;
            }
            let Some(s) = l.surface(frame) else { continue };
            let opacity = l.opacity * self.ancestors_opacity(i);
            let mask = l.mask.as_ref().filter(|_| l.mask_enabled);
            for t in s.allocated_indices() {
                let tile = s.tile(t).unwrap();
                // La referencia es lo que se ve: la máscara de capa recorta el alfa.
                let tile: &[u8] = match mask.and_then(|m| m.tile(t)) {
                    Some(mt) => {
                        masked.copy_from_slice(tile);
                        for (p, m) in masked.chunks_exact_mut(4).zip(mt.chunks_exact(4)) {
                            p[3] = ((p[3] as u32 * (255 - m[3] as u32) + 127) / 255) as u8;
                        }
                        &masked
                    }
                    None => tile,
                };
                merge_pixels(acc.tile_mut_or_create(t), tile, BlendMode::Normal, opacity);
            }
        }
        acc.to_rgba()
    }

    /// Rellena desde `(x, y)` con `color` en la capa activa. Deshacible (copia-en-escritura por
    /// tesela) y respeta el bloqueo de alfa. Devuelve los píxeles rellenados.
    pub fn fill_at(
        &mut self,
        x: f32,
        y: f32,
        color: [u8; 4],
        opts: &FillOptions,
        engine: &mut oniri_brush_core::SmartFillCore,
    ) -> Result<u32, &'static str> {
        let (w, h) = (self.width, self.height);
        if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
            return Ok(0);
        }
        let boundary = self.reference_rgba(opts.reference, opts.exclude_draft);
        let count = engine.compute_smart_fill_mask(
            &boundary,
            w,
            h,
            x as u32,
            y as u32,
            opts.tolerance,
            opts.close_gap.max(0),
            opts.area_scaling,
            opts.reference != FillReference::Editing,
        );
        drop(boundary);
        if count == 0 {
            return Ok(0);
        }
        let b = engine.get_bounds();
        let rect = [b[0].max(0) as u32, b[1].max(0) as u32, (b[2] + 1).max(0) as u32, (b[3] + 1).max(0) as u32];
        // SAFETY: la máscara del motor mide al menos w*h y no cambia mientras se usa.
        let mask = unsafe { std::slice::from_raw_parts(engine.get_mask_ptr(), (w * h) as usize) };

        self.begin_stroke()?;
        if let Some(mut canvas) = self.stroke_canvas() {
            canvas.for_each_chunk_mut(rect, true, &mut |d, stride, ox, oy, area| {
                for py in area[1]..area[3] {
                    let mrow = (py * w) as usize;
                    let drow = (py - oy) as usize * stride;
                    for px in area[0]..area[2] {
                        if mask[mrow + px as usize] == 1 {
                            let i = (drow + (px - ox) as usize) * 4;
                            d[i..i + 4].copy_from_slice(&color);
                        }
                    }
                }
            });
        }
        self.after_stamp(rect);
        self.end_stroke();
        Ok(count)
    }
}

/// Mezcla `src` sobre `dst` (teselas RGBA no premultiplicadas) con modo y opacidad.
fn merge_pixels(dst: &mut [u8], src: &[u8], mode: BlendMode, opacity: f32) {
    for (dp, sp) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let sa = sp[3] as f32 / 255.0 * opacity;
        if sa <= 0.0 {
            continue;
        }
        let da = dp[3] as f32 / 255.0;
        let mut acc = [dp[0] as f32 / 255.0 * da, dp[1] as f32 / 255.0 * da, dp[2] as f32 / 255.0 * da, da];
        composite_px(&mut acc, mode, [sp[0] as f32 / 255.0, sp[1] as f32 / 255.0, sp[2] as f32 / 255.0], sa);
        if acc[3] > 0.0 {
            let inv = 1.0 / acc[3];
            dp[0] = to_u8(acc[0] * inv);
            dp[1] = to_u8(acc[1] * inv);
            dp[2] = to_u8(acc[2] * inv);
            dp[3] = to_u8(acc[3]);
        }
    }
}

// ---------------------------------------------------------------------------
// Compositor por filas con carpetas anidadas
// ---------------------------------------------------------------------------

/// Plan de composición: árbol de capas / carpetas en orden de dibujo (abajo → arriba).
pub(crate) enum Node {
    /// Capa raster (o papel) por índice.
    Leaf(usize),
    /// Capa / carpeta que no se dibuja pero reinicia la base de recorte (oculta, vacía, excluida).
    Skip { clip: bool },
    /// Carpeta con sus hijos.
    Group { idx: usize, kids: Vec<Node> },
}

/// Plan de todo el documento. `included` (opcional) excluye capas por índice (fusiones).
pub(crate) fn build_plan(layers: &[Layer], included: Option<&[bool]>) -> Vec<Node> {
    build_scope(layers, None, 0, layers.len(), included)
}

/// Plan de los hijos directos de `parent` que ocupan los índices `lo..hi`.
pub(crate) fn build_scope(layers: &[Layer], parent: Option<u32>, lo: usize, hi: usize, included: Option<&[bool]>) -> Vec<Node> {
    let mut out = Vec::new();
    for k in lo..hi {
        let l = &layers[k];
        // Los descendientes de carpetas hermanas se procesan al llegar a su carpeta.
        if l.parent != parent {
            continue;
        }
        let inc = included.is_none_or(|v| v[k]);
        if !inc || (!l.visible && l.paper.is_none()) {
            out.push(Node::Skip { clip: l.clip_below });
            continue;
        }
        if l.folder {
            let start = tree::subtree_start(layers, k).max(lo);
            let kids = build_scope(layers, Some(l.id), start, k, included);
            if kids.iter().all(|n| matches!(n, Node::Skip { .. })) {
                out.push(Node::Skip { clip: l.clip_below });
            } else {
                out.push(Node::Group { idx: k, kids });
            }
        } else {
            out.push(Node::Leaf(k));
        }
    }
    out
}

/// Máscaras que realmente hay que aplicar (activadas y con alguna tesela), por índice de capa.
fn mask_refs(layers: &[Layer]) -> Vec<Option<&TiledSurface>> {
    layers.iter().map(|l| l.mask.as_ref().filter(|m| l.mask_enabled && !m.is_empty())).collect()
}

/// Rellena `out` con el factor de visibilidad (1 − ocultación/255) de la fila `y` de la máscara.
#[inline]
fn fill_mask_row(mask: &TiledSurface, y: u32, x0: u32, x1: u32, out: &mut [f32]) {
    mask.row_spans(y, x0, x1, |xs, px, n| {
        let o = (xs - x0) as usize;
        let n = n as usize;
        match px {
            None => out[o..o + n].fill(1.0),
            Some(p) => {
                for i in 0..n {
                    out[o + i] = 1.0 - p[i * 4 + 3] as f32 * (1.0 / 255.0);
                }
            }
        }
    });
}

struct RowEnv<'a> {
    layers: &'a [Layer],
    masks: &'a [Option<&'a TiledSurface>],
    frame: i32,
    onion: &'a [(&'a TiledSurface, [f32; 3])],
    onion_opacity: f32,
    width: u32,
    /// Conversión de la salida (solo la composición visible / exportada).
    color_mode: ColorMode,
}

/// Búferes por hilo: uno por nivel de anidación de carpetas, reservados al usarse por primera vez.
struct RowState {
    span: usize,
    /// Acumulador premultiplicado (`accs[0]` = raíz; el resto, carpetas aisladas).
    accs: Vec<Vec<[f32; 4]>>,
    /// Alfa de la base de recorte de cada nivel de hermanos.
    bases: Vec<Vec<f32>>,
    /// Cobertura acumulada del nivel (solo carpetas "pasar a través").
    unions: Vec<Vec<f32>>,
    /// Máscara combinada de las carpetas "pasar a través" que contienen el nivel.
    masks: Vec<Vec<f32>>,
    /// Fila temporal de máscara de capa.
    lm: Vec<f32>,
    onion_done: bool,
}

impl RowState {
    fn new(span: usize) -> Self {
        let mut s = Self { span, accs: Vec::new(), bases: Vec::new(), unions: Vec::new(), masks: Vec::new(), lm: vec![1.0; span], onion_done: false };
        s.ensure(0);
        s
    }

    fn ensure(&mut self, lvl: usize) {
        while self.accs.len() <= lvl {
            self.accs.push(vec![[0.0; 4]; self.span]);
            self.bases.push(vec![0.0; self.span]);
            self.unions.push(vec![0.0; self.span]);
            self.masks.push(vec![1.0; self.span]);
        }
    }
}

impl RowEnv<'_> {
    /// Compone los nodos de un nivel de hermanos.
    /// - `lvl`: nivel de hermanos (base de recorte, cobertura, máscara de contexto).
    /// - `acc_lvl`: nivel cuyo acumulador recibe el dibujo (distinto de `lvl` en carpetas "pasar a través").
    /// - `scale` / `cm`: opacidad y máscara heredadas de carpetas "pasar a través" (no afectan a las
    ///   capas recortadas: su base ya las incluye).
    #[allow(clippy::too_many_arguments)]
    fn run(&self, nodes: &[Node], st: &mut RowState, y: u32, x0: u32, x1: u32, lvl: usize, acc_lvl: usize, scale: f32, cm: bool, track_union: bool) {
        for node in nodes {
            match node {
                Node::Skip { clip } => {
                    if !*clip {
                        st.bases[lvl].fill(0.0);
                    }
                }
                Node::Leaf(i) => {
                    let layer = &self.layers[*i];
                    if let Some(pc) = layer.paper {
                        if layer.visible {
                            let c = rgb_f(pc);
                            let sa = layer.opacity;
                            let (acc, base) = (&mut st.accs[acc_lvl], &mut st.bases[lvl]);
                            for (k, a) in acc.iter_mut().enumerate() {
                                composite_px(a, BlendMode::Normal, c, sa);
                                base[k] = sa;
                            }
                        }
                        // El papel cebolla se dibuja justo encima del papel.
                        if !st.onion_done && lvl == 0 {
                            st.onion_done = true;
                            draw_onion(&mut st.accs[0], self.onion, self.onion_opacity, y, x0, x1);
                        }
                        continue;
                    }
                    let clip = layer.clip_below;
                    let Some(surf) = layer.surface(self.frame) else {
                        if !clip {
                            st.bases[lvl].fill(0.0);
                        }
                        continue;
                    };
                    let lm_on = match self.masks[*i] {
                        Some(m) => {
                            fill_mask_row(m, y, x0, x1, &mut st.lm);
                            true
                        }
                        None => false,
                    };
                    let op = layer.opacity * if clip { 1.0 } else { scale };
                    let mode = layer.blend.raster_mode();
                    let (acc, base, union, cmask, lm) = (&mut st.accs[acc_lvl], &mut st.bases[lvl], &mut st.unions[lvl], &st.masks[lvl], &st.lm);
                    surf.row_spans(y, x0, x1, |xs, px, n| {
                        let o = (xs - x0) as usize;
                        let n = n as usize;
                        let Some(src) = px else {
                            if !clip {
                                base[o..o + n].iter_mut().for_each(|a| *a = 0.0);
                            }
                            return;
                        };
                        for i in 0..n {
                            let s = &src[i * 4..i * 4 + 4];
                            let mut a = s[3] as f32 * (1.0 / 255.0) * op;
                            if lm_on {
                                a *= lm[o + i];
                            }
                            if clip {
                                a *= base[o + i];
                            } else {
                                if cm {
                                    a *= cmask[o + i];
                                }
                                base[o + i] = a;
                            }
                            if a <= 0.0 {
                                continue;
                            }
                            if track_union {
                                let u = &mut union[o + i];
                                *u += a - *u * a;
                            }
                            let cs = [s[0] as f32 * (1.0 / 255.0), s[1] as f32 * (1.0 / 255.0), s[2] as f32 * (1.0 / 255.0)];
                            composite_px(&mut acc[o + i], mode, cs, a);
                        }
                    });
                }
                Node::Group { idx, kids } => {
                    let f = &self.layers[*idx];
                    let pass = f.blend == BlendMode::PassThrough && !f.clip_below;
                    let fm = self.masks[*idx];
                    st.ensure(lvl + 1);
                    st.bases[lvl + 1].fill(0.0);
                    if pass {
                        // Los hijos se componen directamente en el acumulador del padre.
                        st.unions[lvl + 1].fill(0.0);
                        let new_cm = cm || fm.is_some();
                        if new_cm {
                            let (lo, hi) = st.masks.split_at_mut(lvl + 1);
                            let dst = &mut hi[0];
                            match fm {
                                Some(m) => fill_mask_row(m, y, x0, x1, dst),
                                None => dst.fill(1.0),
                            }
                            if cm {
                                for (d, p) in dst.iter_mut().zip(lo[lvl].iter()) {
                                    *d *= *p;
                                }
                            }
                        }
                        self.run(kids, st, y, x0, x1, lvl + 1, acc_lvl, scale * f.opacity, new_cm, true);
                        // La carpeta actúa de base de recorte con la cobertura de su contenido.
                        st.bases[lvl].copy_from_slice(&st.unions[lvl + 1]);
                        if track_union {
                            let (lo, hi) = st.unions.split_at_mut(lvl + 1);
                            for (u, a) in lo[lvl].iter_mut().zip(hi[0].iter()) {
                                *u += *a - *u * *a;
                            }
                        }
                    } else {
                        st.accs[lvl + 1].fill([0.0; 4]);
                        self.run(kids, st, y, x0, x1, lvl + 1, lvl + 1, 1.0, false, false);
                        if let Some(m) = fm {
                            fill_mask_row(m, y, x0, x1, &mut st.lm);
                        }
                        let (clip, op, mode) = (f.clip_below, f.opacity, f.blend.raster_mode());
                        let span = st.span;
                        let (lo, hi) = st.accs.split_at_mut(lvl + 1);
                        let (child, parent) = (&hi[0], &mut lo[acc_lvl]);
                        let (base, union, cmask, lm) = (&mut st.bases[lvl], &mut st.unions[lvl], &st.masks[lvl], &st.lm);
                        for k in 0..span {
                            let c = &child[k];
                            let g = c[3];
                            if g <= 0.0 {
                                if !clip {
                                    base[k] = 0.0;
                                }
                                continue;
                            }
                            let mut a = g * op;
                            if fm.is_some() {
                                a *= lm[k];
                            }
                            if clip {
                                a *= base[k];
                            } else {
                                a *= scale;
                                if cm {
                                    a *= cmask[k];
                                }
                                base[k] = a;
                            }
                            if a <= 0.0 {
                                continue;
                            }
                            if track_union {
                                union[k] += a - union[k] * a;
                            }
                            let inv = 1.0 / g;
                            composite_px(&mut parent[k], mode, [c[0] * inv, c[1] * inv, c[2] * inv], a);
                        }
                    }
                }
            }
        }
    }
}

/// Compone `rect` del plan en `buf` (RGBA no premultiplicado del tamaño del documento).
fn render_rows(env: &RowEnv, plan: &[Node], rect: Rect, buf: &mut [u8]) {
    let w = env.width as usize;
    let [x0, y0, x1, y1] = rect;
    let span = (x1 - x0) as usize;
    buf.par_chunks_mut(w * 4)
        .enumerate()
        .skip(y0 as usize)
        .take((y1 - y0) as usize)
        .for_each_init(
            || RowState::new(span),
            |st, (y, row)| {
                let y = y as u32;
                st.accs[0].fill([0.0; 4]);
                st.bases[0].fill(0.0);
                // En gris / monocromo la conversión es solo del dibujo: el papel cebolla va
                // después, o sus tintes se perderían (en monocromo quedarían blancos).
                let onion_after = env.color_mode != ColorMode::Color;
                st.onion_done = onion_after;
                env.run(plan, st, y, x0, x1, 0, 0, 1.0, false, false);
                if !st.onion_done {
                    draw_onion(&mut st.accs[0], env.onion, env.onion_opacity, y, x0, x1);
                }

                let out = &mut row[x0 as usize * 4..x1 as usize * 4];
                for (i, a) in st.accs[0].iter().enumerate() {
                    let o = &mut out[i * 4..i * 4 + 4];
                    if a[3] <= 0.0 {
                        o.copy_from_slice(&[0, 0, 0, 0]);
                    } else {
                        let inv = 1.0 / a[3];
                        o[0] = to_u8(a[0] * inv);
                        o[1] = to_u8(a[1] * inv);
                        o[2] = to_u8(a[2] * inv);
                        o[3] = to_u8(a[3]);
                    }
                }
                // En modo Color solo cuesta esta comparación por fila.
                if onion_after {
                    env.color_mode.apply(out);
                    overlay_onion(out, env.onion, env.onion_opacity, y, x0, x1);
                }
            },
        );
}

#[inline(always)]
fn draw_onion(acc: &mut [[f32; 4]], onion: &[(&TiledSurface, [f32; 3])], opacity: f32, y: u32, x0: u32, x1: u32) {
    for (surf, tint) in onion {
        surf.row_spans(y, x0, x1, |xs, px, n| {
            let Some(src) = px else { return };
            let o = (xs - x0) as usize;
            for i in 0..n as usize {
                let a = src[i * 4 + 3] as f32 * (1.0 / 255.0) * opacity;
                if a > 0.0 {
                    composite_px(&mut acc[o + i], BlendMode::Normal, *tint, a);
                }
            }
        });
    }
}

/// Papel cebolla sobre una fila RGBA8 no premultiplicada ya convertida.
fn overlay_onion(row: &mut [u8], onion: &[(&TiledSurface, [f32; 3])], opacity: f32, y: u32, x0: u32, x1: u32) {
    for (surf, tint) in onion {
        surf.row_spans(y, x0, x1, |xs, px, n| {
            let Some(src) = px else { return };
            let o = (xs - x0) as usize;
            for i in 0..n as usize {
                let sa = src[i * 4 + 3] as f32 * (1.0 / 255.0) * opacity;
                if sa <= 0.0 {
                    continue;
                }
                let d = &mut row[(o + i) * 4..(o + i) * 4 + 4];
                let under = d[3] as f32 / 255.0 * (1.0 - sa);
                let oa = sa + under;
                for k in 0..3 {
                    d[k] = to_u8((tint[k] * sa + d[k] as f32 / 255.0 * under) / oa);
                }
                d[3] = to_u8(oa);
            }
        });
    }
}

#[inline(always)]
fn rgb_f(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
}

#[inline(always)]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(doc: &mut Document, x: u32, y: u32, rgba: [u8; 4]) {
        doc.begin_stroke().unwrap();
        {
            let mut c = doc.stroke_canvas().unwrap();
            c.for_each_chunk_mut([x, y, x + 1, y + 1], true, &mut |d, stride, ox, oy, _| {
                let i = (((y - oy) as usize * stride) + (x - ox) as usize) * 4;
                d[i..i + 4].copy_from_slice(&rgba);
            });
        }
        doc.after_stamp([x, y, x + 1, y + 1]);
        doc.end_stroke();
        doc.composite_dirty();
    }

    fn px(doc: &Document, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * doc.width + x) * 4) as usize;
        doc.composite[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn paper_and_ink() {
        let mut d = Document::new(8, 8);
        d.composite_dirty();
        assert_eq!(px(&d, 0, 0), [255, 255, 255, 255]);
        paint(&mut d, 1, 1, [0, 0, 0, 255]);
        assert_eq!(px(&d, 1, 1), [0, 0, 0, 255]);
    }

    #[test]
    fn multiply_and_undo() {
        let mut d = Document::new(4, 4);
        paint(&mut d, 0, 0, [255, 0, 0, 255]);
        d.add_layer(true);
        d.layers[d.active].blend = BlendMode::Multiply;
        paint(&mut d, 0, 0, [0, 255, 0, 255]);
        assert_eq!(px(&d, 0, 0), [0, 0, 0, 255]);
        assert!(d.undo());
        d.composite_dirty();
        assert_eq!(px(&d, 0, 0), [255, 0, 0, 255]);
        assert!(d.redo());
        d.composite_dirty();
        assert_eq!(px(&d, 0, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn clipping_hides_outside_base() {
        let mut d = Document::new(200, 4);
        paint(&mut d, 0, 0, [255, 0, 0, 255]);
        d.add_layer(true);
        d.layers[d.active].clip_below = true;
        paint(&mut d, 1, 0, [0, 0, 255, 255]); // fuera de la base, misma tesela
        paint(&mut d, 150, 0, [0, 0, 255, 255]); // fuera de la base, tesela vacía en la base
        paint(&mut d, 0, 0, [0, 0, 255, 255]); // dentro
        assert_eq!(px(&d, 1, 0), [255, 255, 255, 255]);
        assert_eq!(px(&d, 150, 0), [255, 255, 255, 255]);
        assert_eq!(px(&d, 0, 0), [0, 0, 255, 255]);
    }

    #[test]
    fn lock_alpha_keeps_transparency() {
        let mut d = Document::new(200, 4);
        paint(&mut d, 0, 0, [255, 0, 0, 255]);
        d.layers[d.active].lock_alpha = true;
        paint(&mut d, 1, 0, [0, 0, 255, 255]);
        paint(&mut d, 150, 0, [0, 0, 255, 255]); // tesela vacía: no debe crearse
        paint(&mut d, 0, 0, [0, 0, 255, 255]); // recolorea la tinta existente
        assert_eq!(px(&d, 1, 0), [255, 255, 255, 255]);
        assert_eq!(px(&d, 150, 0), [255, 255, 255, 255]);
        assert_eq!(px(&d, 0, 0), [0, 0, 255, 255]);
        assert_eq!(d.layers[d.active].allocated_tiles(), 1);
    }

    #[test]
    fn undo_patch_is_one_tile() {
        let mut d = Document::new(512, 512);
        paint(&mut d, 10, 10, [0, 0, 0, 255]);
        // Tesela antes = vacía (0 bytes) + después = 16 KB.
        assert_eq!(d.history_bytes, TILE_BYTES);
    }

    #[test]
    fn empty_cels_are_cheap_and_erased_tiles_are_freed() {
        let mut d = Document::new(1920, 1080);
        for f in 1..=24 {
            d.set_frame(f);
            paint(&mut d, 5, 5, [0, 0, 0, 255]);
        }
        let (layer_bytes, _) = d.memory_bytes();
        assert!(layer_bytes < 24 * (TILE_BYTES + 8 * 1024), "{layer_bytes}");
        // Borrar el contenido libera la tesela.
        d.clear_active().unwrap();
        assert_eq!(d.layers[d.active].surface(24).unwrap().allocated_tiles(), 0);
        d.undo();
        assert_eq!(d.layers[d.active].surface(24).unwrap().allocated_tiles(), 1);
    }

    #[test]
    fn add_delete_layer_undo() {
        let mut d = Document::new(4, 4);
        d.add_layer(false);
        assert_eq!(d.layers.len(), 3);
        d.delete_layer();
        assert_eq!(d.layers.len(), 2);
        d.undo();
        assert_eq!(d.layers.len(), 3);
        d.undo();
        assert_eq!(d.layers.len(), 2);
    }

    #[test]
    fn merge_down_and_undo() {
        let mut d = Document::new(4, 4);
        paint(&mut d, 0, 0, [255, 0, 0, 255]);
        d.add_layer(true);
        paint(&mut d, 1, 0, [0, 0, 255, 255]);
        d.merge_down().unwrap();
        assert_eq!(d.layers.len(), 2);
        d.composite_dirty();
        assert_eq!(px(&d, 1, 0), [0, 0, 255, 255]);
        d.undo();
        assert_eq!(d.layers.len(), 3);
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(1, 0)[3], 0);
        d.redo();
        assert_eq!(d.layers.len(), 2);
    }

    /// Dibuja un anillo de tinta (con un hueco opcional en grados) en la capa activa.
    fn ring(d: &mut Document, cx: f32, cy: f32, r: f32, gap_deg: f32) {
        use crate::brush::{stamp_preset_dab, BrushPreset};
        d.begin_stroke().unwrap();
        let mut dirty: Option<Rect> = None;
        {
            let mut c = d.stroke_canvas().unwrap();
            let steps = (r * 8.0) as i32;
            for i in 0..steps {
                let a = i as f32 / steps as f32 * 360.0;
                if a < gap_deg {
                    continue;
                }
                let (s, co) = a.to_radians().sin_cos();
                if let Some(rr) = stamp_preset_dab(&mut c, cx + co * r, cy + s * r, 4.0, 1.0, [0, 0, 0, 255], BrushPreset::GPen, 1.0) {
                    dirty = Some(rect_union(dirty, rr));
                }
            }
        }
        d.after_stamp(dirty.unwrap());
        d.end_stroke();
    }

    #[test]
    fn fill_inside_lineart_from_color_layer() {
        let mut d = Document::new(400, 300);
        ring(&mut d, 200.0, 150.0, 80.0, 0.0); // línea en "Capa 1"
        d.add_layer(false); // capa de color encima
        let mut eng = oniri_brush_core::SmartFillCore::new();
        let opts = FillOptions { reference: FillReference::AllLayers, ..Default::default() };
        let n = d.fill_at(200.0, 150.0, [255, 0, 0, 255], &opts, &mut eng).unwrap();
        assert!(n > 15_000, "{n}"); // ~π·78² ≈ 19k px
        let color = d.layers[d.active].surface(1).unwrap();
        assert_eq!(color.pixel(200, 150), [255, 0, 0, 255]);
        assert_eq!(color.pixel(10, 10)[3], 0); // fuera del anillo no se pinta
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(200, 150)[3], 0); // la línea no se toca
        d.undo();
        assert_eq!(d.layers[d.active].surface(1).unwrap().pixel(200, 150)[3], 0);
    }

    #[test]
    fn close_gap_stops_leak() {
        let mut d = Document::new(400, 300);
        ring(&mut d, 200.0, 150.0, 80.0, 4.0); // hueco de ~5 px
        d.add_layer(false);
        let mut eng = oniri_brush_core::SmartFillCore::new();
        let leaky = FillOptions { reference: FillReference::AllLayers, close_gap: 0, ..Default::default() };
        let n_leak = d.fill_at(200.0, 150.0, [255, 0, 0, 255], &leaky, &mut eng).unwrap();
        d.undo();
        let closed = FillOptions { close_gap: 4, ..leaky };
        let n_closed = d.fill_at(200.0, 150.0, [255, 0, 0, 255], &closed, &mut eng).unwrap();
        assert!(n_leak > 100_000, "sin cerrar huecos se escapa: {n_leak}");
        assert!(n_closed < 25_000, "cerrando huecos queda dentro: {n_closed}");
    }

    #[test]
    fn fill_full_hd_timing() {
        let mut d = Document::new(1920, 1080);
        ring(&mut d, 960.0, 540.0, 400.0, 0.0);
        d.add_layer(false);
        let mut eng = oniri_brush_core::SmartFillCore::new();
        let opts = FillOptions { close_gap: 3, ..Default::default() };
        let t = std::time::Instant::now();
        let n = d.fill_at(960.0, 540.0, [120, 100, 220, 255], &opts, &mut eng).unwrap();
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        println!("relleno 1920x1080: {n} px en {ms:.1} ms");
        assert!(n > 400_000);
    }

    #[test]
    fn cel_duration_hold_and_clamp() {
        let mut d = Document::new(64, 64);
        paint(&mut d, 1, 1, [0, 0, 0, 255]); // frame 1 → cel "1" (1 frame)
        let l = d.active;
        assert_eq!(d.layers[l].spans(1, 24), vec![CelSpan { start: 1, end: 2, cel: 1 }]);
        // Extender a 4 frames: el mismo cel se ve en 1..=4.
        d.anim_set_duration(1, 4).unwrap();
        assert_eq!(d.layers[l].cel_at(4), Some(1));
        assert_eq!(d.layers[l].cel_at(5), None);
        // Dibujar en el frame 3 (retenido) edita el MISMO cel, no crea otro.
        d.set_frame(3);
        paint(&mut d, 2, 2, [0, 0, 0, 255]);
        assert_eq!(d.layers[l].cel_list().len(), 1);
        // Nuevo cel en el frame 6, luego extender el primero: se detiene en el 6.
        d.anim_new_cel(6).unwrap();
        d.anim_set_duration(1, 20).unwrap();
        let spans = d.layers[l].spans(1, 24);
        assert_eq!(spans[0], CelSpan { start: 1, end: 6, cel: 1 });
        assert_eq!(spans[1].start, 6);
        // Acortar a 2 frames deja vacío 3..6.
        d.anim_set_duration(1, 2).unwrap();
        assert_eq!(d.layers[l].cel_at(3), None);
        assert_eq!(d.layers[l].cel_at(6), Some(spans[1].cel));
        // Deshacer restaura la duración anterior.
        d.undo();
        assert_eq!(d.layers[l].cel_at(5), Some(1));
    }

    #[test]
    fn preroll_spans_and_len() {
        let mut d = Document::new(64, 64);
        d.set_frame(-3);
        paint(&mut d, 1, 1, [0, 0, 0, 255]); // cel 1 en -3
        d.anim_set_duration(-3, 6).unwrap(); // -3..=2
        let l = &d.layers[d.active];
        assert_eq!(l.spans(MIN_START_FRAME, 24), vec![CelSpan { start: -3, end: 3, cel: 1 }]);
        assert_eq!(l.spans(1, 24), vec![CelSpan { start: 1, end: 3, cel: 1 }]); // inicio subido: se recorta
        assert!(l.spans(3, 24).is_empty());
        assert_eq!(l.cel_count(-3, 24), 1);
        assert_eq!(l.cel_at(-3), Some(1)); // ocultar no borra
        assert_eq!(l.span_at(-2).map(|s| s.len()), Some(6));
        // Tramo abierto que empieza en negativo: `len` satura en vez de desbordar.
        let open = CelSpan { start: -3, end: i32::MAX, cel: 1 };
        assert_eq!(open.len(), i32::MAX);
        assert_eq!(FrameRange::new(-3, 10).count(), 14);
        assert_eq!(FrameRange::new(-999, 0), FrameRange { start: MIN_START_FRAME, end: 1 });
    }

    #[test]
    fn merge_down_keeps_preroll_exposures() {
        let mut d = Document::new(64, 64);
        d.set_frame(-3);
        paint(&mut d, 1, 1, [10, 0, 0, 255]); // capa inferior en -3
        d.add_layer(true);
        d.set_frame(-5);
        paint(&mut d, 2, 2, [0, 20, 0, 255]);
        d.set_frame(0);
        paint(&mut d, 3, 3, [0, 0, 30, 255]);
        d.set_frame(2);
        paint(&mut d, 4, 4, [40, 40, 0, 255]);
        d.merge_down().unwrap();
        let l = &d.layers[d.active];
        let at = |f: i32, x: u32| l.surface(f).map(|s| s.pixel(x, x));
        assert_eq!(at(-5, 2), Some([0, 20, 0, 255]));
        assert_eq!(at(-3, 1), Some([10, 0, 0, 255]));
        assert_eq!(at(0, 3), Some([0, 0, 30, 255]));
        assert_eq!(at(2, 4), Some([40, 40, 0, 255]));
    }

    #[test]
    fn undo_jumps_to_negative_frame() {
        let mut d = Document::new(64, 64);
        d.anim_new_cel(-3).unwrap();
        d.set_frame(-3);
        paint(&mut d, 1, 1, [1, 2, 3, 255]);
        d.set_frame(5);
        assert!(d.undo());
        assert_eq!(d.frame, -3);
        d.set_frame(5);
        assert!(d.redo());
        assert_eq!(d.frame, -3);
    }

    #[test]
    fn cel_copy_paste_remove_delete() {
        let mut d = Document::new(64, 64);
        paint(&mut d, 1, 1, [9, 9, 9, 255]);
        let l = d.active;
        d.anim_copy(1).unwrap();
        d.anim_paste(5).unwrap();
        let c5 = d.layers[l].cel_at(5).unwrap();
        assert_ne!(c5, 1);
        assert_eq!(d.layers[l].surface(5).unwrap().pixel(1, 1), [9, 9, 9, 255]);
        // Quitar la exposición deja el frame vacío pero el cel sigue en la carpeta.
        d.anim_clear_span(5).unwrap();
        assert_eq!(d.layers[l].cel_at(5), None);
        assert_eq!(d.layers[l].cel_list().len(), 2);
        // Volver a exponerlo y luego eliminar el cel por completo (deshacible).
        d.anim_expose(8, c5).unwrap();
        d.anim_delete_cel(c5).unwrap();
        assert_eq!(d.layers[l].cel_list().len(), 1);
        assert_eq!(d.layers[l].cel_at(8), None);
        d.undo();
        assert_eq!(d.layers[l].cel_at(8), Some(c5));
        assert_eq!(d.layers[l].cel(c5).unwrap().surf().pixel(1, 1), [9, 9, 9, 255]);
    }

    #[test]
    fn onion_uses_neighbor_cels_not_frames() {
        let mut d = Document::new(16, 16);
        paint(&mut d, 1, 1, [0, 0, 0, 255]); // cel A en 1
        d.anim_set_duration(1, 3).unwrap(); // A en 1..=3
        d.set_frame(4);
        paint(&mut d, 2, 2, [0, 0, 0, 255]); // cel B en 4
        d.set_frame(7);
        paint(&mut d, 3, 3, [0, 0, 0, 255]); // cel C en 7
        let l = &d.layers[d.active];
        let (a, b, c) = (l.cel_at(1).unwrap(), l.cel_at(4).unwrap(), l.cel_at(7).unwrap());
        // En el frame 4 (cel B): anterior = A, siguiente = C (aunque el frame 5 esté vacío).
        assert_eq!(l.neighbor_cels(4), (Some(a), Some(c)));
        // En el frame 2 (A retenido): no hay anterior, siguiente = B.
        assert_eq!(l.neighbor_cels(2), (None, Some(b)));
    }

    #[test]
    fn onion_tints_survive_gray_and_mono() {
        for mode in [ColorMode::Gray, ColorMode::Mono] {
            let mut d = Document::new(8, 4);
            // Cels en los frames 1, 2 y 3, cada uno con un píxel propio.
            for f in 1..=3 {
                d.set_frame(f);
                paint(&mut d, f as u32, 1, [0, 0, 0, 255]);
            }
            d.set_frame(2);
            d.set_meta(DocMeta { color_mode: mode, ..*d.meta() });
            d.composite_dirty();
            let (prev, next) = (px(&d, 1, 1), px(&d, 3, 1));
            assert!(prev != [255; 4] && next != [255; 4] && prev != next, "{mode:?} {prev:?} {next:?}");
            assert!(prev[0] > prev[2] && next[2] > next[0], "{mode:?}: tintes {prev:?} {next:?}");
            assert_eq!(px(&d, 2, 1), [0, 0, 0, 255], "{mode:?}");
            // Sin papel cebolla (como al exportar) no queda ningún tinte.
            d.onion.enabled = false;
            d.mark_all_dirty();
            d.composite_dirty();
            assert_eq!((px(&d, 1, 1), px(&d, 3, 1)), ([255; 4], [255; 4]), "{mode:?}");
        }
    }

    #[test]
    fn thumbnail_keeps_thin_lines() {
        let mut d = Document::new(1920, 1080);
        paint(&mut d, 1000, 500, [10, 20, 30, 255]); // un solo píxel
        let th = d.layer_thumbnail(d.active, d.frame, 72, 44);
        assert!(th.chunks_exact(4).any(|p| p == [10, 20, 30, 255]));
    }

    #[test]
    fn image_layer_skips_transparent_tiles() {
        let mut d = Document::new(256, 256);
        let mut img = vec![0u8; 256 * 256 * 4];
        img[(10 * 256 + 10) * 4 + 3] = 255;
        d.add_image_layer("img", &img, 256, 256);
        assert_eq!(d.layers[d.active].allocated_tiles(), 1);
    }

    fn fill_rect(d: &mut Document, r: Rect, c: [u8; 4]) {
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut(r, true, &mut |b, st, ox, oy, a| {
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&c);
                }
            }
        });
        d.after_stamp(r);
        d.end_stroke();
    }

    #[test]
    fn composite_full_hd_timing() {
        let mut d = Document::new(1920, 1080);
        for k in 0..6u32 {
            fill_rect(&mut d, [100 * k, 80 * k, 1500 + 50 * k, 900], [40 * k as u8, 100, 200 - 20 * k as u8, 200]);
            d.layers[d.active].opacity = 0.8;
            d.add_layer(false);
        }
        d.composite_dirty();
        let t = std::time::Instant::now();
        for _ in 0..40 {
            d.mark_all_dirty();
            d.composite_dirty();
        }
        println!("composite 1920x1080 plano: {:.3} ms", t.elapsed().as_secs_f32() * 1000.0 / 40.0);
    }
}
