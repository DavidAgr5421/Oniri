//! Modelo de documento de Oniri: pila de capas raster, modos de fusión, composición por
//! regiones sucias e historial de deshacer por parches.
//!
//! Sistema de capas de Oniri: 28 modos de fusión, "Clip to Layer Below", "Lock transparent pixels",
//! capas de referencia y de borrador, y color de etiqueta de capa.
//!
//! Reglas de rendimiento:
//! - Solo se recompone el rectángulo sucio (filas en paralelo con rayon).
//! - Píxeles en teselas dispersas de 64×64 (`tiles.rs`): un cel vacío ocupa ≈4 KB.
//! - El trazo usa copia-en-escritura por tesela; el deshacer guarda solo las teselas cambiadas.

use rayon::prelude::*;
pub use text::{font_families_ready, prefetch_fonts, text_bounds, TextAlign, TextData};
use crate::tiles::{Canvas, Tile, TiledSurface, TILE, TILE_BYTES};

mod anim;
mod anim_move;
pub mod bones;
mod camera;
mod canvas_ops;
mod cel;
mod edit_ops;
pub mod effect_lines;
mod fill_extra;
mod filter_ops;
mod liquify;
mod gradient;
mod light_table;
mod mask;
mod meta;
mod motion;
mod onion;
pub mod playback_cache;
pub mod ruler;
mod selection;
pub mod shading;
mod text;
mod transform;
mod tree;
pub mod vector;
pub mod vector_tween;
#[allow(unused_imports)]
pub use shading::{ShadingConfig, ShadingStyle, ShadowSeparateConfig};
#[allow(unused_imports)]
pub use bones::{auto_bind_vector_drawing, deform_vector_drawing, Armature, Bone, BonePose, BoneWorld};
#[allow(unused_imports)]
pub use vector::{VectorDrawing, VectorEraserMode, VectorPoint, VectorStroke, WidthEditMode};
#[allow(unused_imports)] // `CelSpan` es parte de la API pública de `Layer::spans`
pub use light_table::{LightTable, LtEntry, LtSource, LT_CACHE_BUDGET, LT_DEFAULT_TINT, MAX_LT_ENTRIES, MAX_LT_PLAN, MIN_LT_SCALE};
use light_table::LtCache;
#[allow(unused_imports)] // parte de la API de claves (la usan la línea de tiempo y las pruebas)
pub use camera::Camera2D;
#[allow(unused_imports)] // parte de la API de claves (la usan la línea de tiempo y las pruebas)
pub use motion::{eval as motion_eval, sanitize as sanitize_motion, CanvasMap, Ease, EaseOver, Mat2D, MotionKey, MotionMap, MotionSel, MotionState, MAX_MOTION_KEYS};
pub use playback_cache::{CacheKey, PlaybackCache, DEFAULT_PLAYBACK_CACHE_MB};
pub use onion::{bracket_count, OnionCel, OnionColor, OnionSkin, MAX_ONION};
use onion::OnionEntry;
pub(crate) use anim::PendingCel;
pub use anim::{AnimPrefs, AutoCel, CelLength, CelSpan, FrameRange, HeldFrame, Ranges, StrokeIntent, MAX_FRAME, MIN_START_FRAME};
pub use anim_move::{resize_target, ClipItem, ClipTrackMeta, DropMode, Edge, FrameClip, FrameSel, PasteFrameOptions, OPEN};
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
use std::collections::BTreeMap;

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

    /// Catálogo ordenado de los 28 modos de fusión raster.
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
    /// (frame → cel o vacío). Si es `false`, una única superficie.
    pub animated: bool,
    /// Carpeta (grupo): sin superficie de píxeles; sus hijos son las capas contiguas justo
    /// DEBAJO de ella en `Document::layers` (ver `tree.rs`).
    pub folder: bool,
    /// Papel cebolla de esta pista (solo UI, no entra en el historial): si hay alguna marcada,
    /// solo se muestran las marcadas; si no, la pista activa.
    pub onion: bool,
    /// Mesa de luz de esta pista de animación (ver `light_table.rs`).
    pub lt: LightTable,
    /// Claves de movimiento de la pista (ver `motion.rs`): vacío = sin claves, identidad.
    pub motion: MotionMap,
    /// Capa padre para herencia de movimiento (`None` = hereda de la carpeta `parent` si hay).
    pub motion_parent: Option<u32>,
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
    /// Capa vectorial híbrida: trazos Bézier con pincel real rasterizados en la superficie.
    pub vector: bool,
    /// Dibujo vectorial si la capa es estática y `vector == true`.
    pub(crate) static_vector: Option<VectorDrawing>,
    /// Interpolación vectorial por tramo: `start_frame -> Ease` hacia el siguiente cel expuesto.
    pub vector_tween: BTreeMap<i32, Ease>,
    /// Caché efímera de superficie rasterizada cuando hay tween vectorial o deformación de huesos en `frame`.
    pub(crate) vector_cache: Option<(i32, u64, TiledSurface)>,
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
            onion: false,
            lt: LightTable::default(),
            motion: MotionMap::new(),
            motion_parent: None,
            parent: None,
            expanded: true,
            mask: None,
            mask_enabled: true,
            static_surf: None,
            cels: BTreeMap::new(),
            exposure: BTreeMap::new(),
            next_cel: 1,
            text: None,
            vector: false,
            static_vector: None,
            vector_tween: BTreeMap::new(),
            vector_cache: None,
        }
    }

    /// Carpeta vacía ("Pasar a través" por defecto).
    pub(crate) fn new_folder(id: u32, name: impl Into<String>) -> Self {
        let mut l = Self::new(id, name, false);
        l.folder = true;
        l.blend = BlendMode::PassThrough;
        l
    }

    /// Opacidad evaluada de las claves de movimiento en `frame` (`1.0` sin claves; no cuesta nada).
    #[inline]
    pub fn motion_opacity(&self, frame: i32) -> f32 {
        motion::opacity_at(&self.motion, frame)
    }

    /// La capa tiene máscara (aunque esté desactivada).
    pub fn has_mask(&self) -> bool {
        self.mask.is_some()
    }

    /// Superficie de la máscara (cantidad de ocultación en el alfa), si existe.
    pub fn mask_surface(&self) -> Option<&TiledSurface> {
        self.mask.as_ref()
    }

    #[inline]
    pub fn surface(&self, frame: i32) -> Option<&TiledSurface> {
        if self.vector {
            if let Some((cf, _, surf)) = &self.vector_cache {
                if *cf == frame {
                    return Some(surf);
                }
            }
        }
        if self.animated {
            self.cel_at(frame).and_then(|c| self.cels.get(&c)).map(|c| c.surf())
        } else {
            self.static_surf.as_ref()
        }
    }

    /// Devuelve `(cel_a, cel_b, progreso_ease)` si `frame` cae dentro de un tramo con tween vectorial.
    pub fn vector_tween_at(&self, frame: i32) -> Option<(u32, u32, f32)> {
        if !self.vector || !self.animated || self.vector_tween.is_empty() {
            return None;
        }
        let span = self.span_at(frame)?;
        if frame <= span.start {
            return None;
        }
        let (&next_f, next_opt) = self.exposure.range((span.start + 1)..).next()?;
        let cel_b = (*next_opt)?;
        let t = vector_tween::eval_tween_progress(&self.vector_tween, span.start, next_f, frame)?;
        Some((span.cel, cel_b, t))
    }

    /// Devuelve el dibujo vectorial canónico de un cel o capa estática.
    pub fn vector_drawing(&self, cel: Option<u32>) -> Option<&VectorDrawing> {
        match cel {
            None => self.static_vector.as_ref(),
            Some(id) => self.cels.get(&id).and_then(|c| c.vector()),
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

    /// Hay dibujo visible en ese frame.
    pub fn has_cel(&self, frame: i32) -> bool {
        self.surface(frame).is_some_and(|s| !s.is_empty())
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

/// Compressed swap tile for undo/redo: live surface holds the current state, `other` holds
/// the alternate state (`None` = transparent).
struct TilePatch {
    t: usize,
    other: Option<crate::tiles::PackedTile>,
}

impl TilePatch {
    fn from_before(t: usize, before: Option<Tile>, scratch: &mut [u8]) -> Self {
        Self { t, other: before.map(|tile| crate::tiles::pack_tile(&tile, scratch)) }
    }

    fn bytes(&self) -> usize {
        self.other.as_ref().map_or(0, |p| p.bytes())
    }
}

/// LZ4-compressed selection mask for undo history.
struct PackedSelection {
    lz4_mask: Vec<u8>,
    bounds: Rect,
}

impl PackedSelection {
    fn pack(sel: &Selection) -> Self {
        Self { lz4_mask: lz4_flex::compress_prepend_size(&sel.mask), bounds: sel.bounds }
    }

    fn unpack(&self) -> Selection {
        let mask = lz4_flex::decompress_size_prepended(&self.lz4_mask).unwrap_or_default();
        Selection { mask, bounds: self.bounds }
    }

    fn bytes(&self) -> usize {
        self.lz4_mask.len()
    }
}

fn pack_layer_for_history(layer: &mut Layer) {
    for c in layer.cels.values_mut() {
        c.pack();
    }
}

fn pack_history_entry(e: &mut HistoryEntry) {
    match e {
        HistoryEntry::Tree { spare, .. } => {
            for l in spare.iter_mut() {
                pack_layer_for_history(l);
            }
        }
        HistoryEntry::LayerAdded { layer, .. } | HistoryEntry::LayerRemoved { layer, .. } => {
            if let Some(l) = layer.as_mut() {
                pack_layer_for_history(l);
            }
        }
        HistoryEntry::Merged { upper, other, .. } => {
            if let Some(u) = upper.as_mut() {
                pack_layer_for_history(u);
            }
            pack_layer_for_history(other);
        }
        HistoryEntry::Canvas { layers, .. } => {
            for l in layers.iter_mut() {
                pack_layer_for_history(l);
            }
        }
        HistoryEntry::Anim { added, removed, .. } => {
            for (_, c) in added.iter_mut().chain(removed.iter_mut()) {
                if let Some(cel) = c.as_mut() {
                    cel.pack();
                }
            }
        }
        HistoryEntry::Batch(v) => {
            for inner in v.iter_mut() {
                pack_history_entry(inner);
            }
        }
        _ => {}
    }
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
    /// Cambio de selección (comprimida con LZ4).
    Selection {
        before: Option<PackedSelection>,
        after: Option<PackedSelection>,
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
    /// Rangos de reproducción / exportación: intercambia con los actuales. Simétrico.
    Range(Ranges),
    /// Cambio de la mesa de luz de una pista (instantáneas: las entradas son diminutas).
    LightTable { layer_id: u32, before: Box<LightTable>, after: Box<LightTable>, frame: i32 },
    /// Cambio de las claves de movimiento de una pista (instantáneas del mapa de claves).
    Motion { layer_id: u32, before: MotionMap, after: MotionMap },
    /// Cambio del padre de movimiento de una capa.
    MotionParent { layer_id: u32, before: Option<u32>, after: Option<u32> },
    /// Cambio en la pista de cámara 2D.
    Camera { before: Box<Camera2D>, after: Box<Camera2D> },
    /// Edición de dibujo vectorial (intercambia el `VectorDrawing` y re-rasteriza la superficie).
    VectorSwap { layer_id: u32, cel: Option<u32>, other: VectorDrawing },
    /// Rasterización de una capa vectorial (simétrica para deshacer/rehacer).
    VectorRasterize {
        layer_id: u32,
        vector: bool,
        static_vector: Option<VectorDrawing>,
        cel_vectors: Vec<(u32, Option<VectorDrawing>)>,
        tweens: BTreeMap<i32, Ease>,
    },
    /// Cambio en las curvas de interpolación vectorial de una capa.
    VectorTween { layer_id: u32, before: BTreeMap<i32, Ease>, after: BTreeMap<i32, Ease> },
    /// Cambio en las armaduras 2D (huesos, vínculos y poses).
    Armatures {
        before: Vec<Armature>,
        after: Vec<Armature>,
        active_before: Option<usize>,
        active_after: Option<usize>,
    },
}

impl HistoryEntry {
    fn bytes(&self) -> usize {
        match self {
            HistoryEntry::Pixels { patches, .. } => patches.iter().map(|p| p.bytes()).sum(),
            HistoryEntry::Tree { before, after, spare, .. } => {
                (before.len() + after.len()) * std::mem::size_of::<LayerMeta>() + spare.iter().map(|l| l.bytes()).sum::<usize>()
            }
            HistoryEntry::MaskSwap { other, .. } => other.as_ref().map_or(0, |s| s.bytes()),
            HistoryEntry::MaskEnabled { .. } | HistoryEntry::Range(_) => 0,
            HistoryEntry::LightTable { before, after, .. } => Document::lt_history_bytes(before, after),
            HistoryEntry::Motion { before, after, .. } => motion::bytes(before) + motion::bytes(after),
            HistoryEntry::MotionParent { .. } => 0,
            HistoryEntry::Camera { before, after } => Document::camera_bytes(before) + Document::camera_bytes(after),
            HistoryEntry::VectorSwap { other, .. } => other.approx_bytes(),
            HistoryEntry::VectorRasterize { static_vector, cel_vectors, .. } => {
                static_vector.as_ref().map_or(0, |v| v.approx_bytes())
                    + cel_vectors.iter().map(|(_, v)| v.as_ref().map_or(0, |d| d.approx_bytes())).sum::<usize>()
            }
            HistoryEntry::VectorTween { before, after, .. } => (before.len() + after.len()) * 32,
            HistoryEntry::Armatures { before, after, .. } => {
                (before.len() + after.len()) * std::mem::size_of::<Armature>()
            }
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
                before.as_ref().map_or(0, |s| s.bytes()) + after.as_ref().map_or(0, |s| s.bytes())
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
    /// Cel creado para este trazo, aún fuera del historial (ver `anim.rs`).
    pending: Option<anim::PendingCel>,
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

/// Siguiente identificador de instancia de documento en este proceso.
fn next_doc_uid() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub struct Document {
    doc_uid: u64,
    pub width: u32,
    pub height: u32,
    /// De abajo hacia arriba.
    pub layers: Vec<Layer>,
    pub active: usize,
    /// Edición de máscara: si es `true` y la capa activa tiene máscara, trazos / relleno /
    /// filtros / borrar actúan sobre la máscara y no sobre los píxeles (ver `editing_mask`).
    pub edit_mask: bool,
    pub frame: i32,
    /// Rangos de reproducción y exportación (ver `anim.rs`).
    ranges: Ranges,
    /// Rangos previos al arrastre en curso (aún fuera del historial).
    range_gesture: Option<Ranges>,
    pub onion: OnionSkin,
    /// Mesa de luz encendida (ajuste de la sesión: no se guarda en el proyecto).
    pub light_table_enabled: bool,
    /// Caché de la mesa de luz (resultados remuestreados e imágenes; nunca se guarda).
    lt_cache: LtCache,
    /// Gesto de edición de la mesa de luz en curso: pista y estado anterior.
    lt_gesture: Option<(u32, LightTable, i32)>,
    /// Edición en vivo de una clave de movimiento: pista y claves anteriores (ver `motion.rs`).
    motion_gesture: motion::MotionGesture,
    /// Pista de cámara 2D del documento (ver `camera.rs`).
    pub camera: Camera2D,
    camera_gesture: Option<Camera2D>,
    /// Armaduras 2D del documento (huesos, IK/FK, cut-out y piel vectorial).
    pub armatures: Vec<Armature>,
    pub active_armature: Option<usize>,
    next_armature_id: u32,
    armature_gesture: Option<(Vec<Armature>, Option<usize>)>,
    /// Firma de las entradas transformadas del último dibujo (ver `lt_prepare`).
    lt_sig: u64,
    /// Preferencias del cel automático (de la aplicación, no se guardan en el proyecto).
    pub auto_cel: AutoCel,
    /// Aviso pendiente de "cel nuevo" para la interfaz.
    new_cel_notice: Option<String>,
    /// Composición final RGBA (no premultiplicada), tamaño completo del documento.
    pub composite: Vec<u8>,
    dirty: Option<Rect>,
    next_id: u32,
    undo: std::collections::VecDeque<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    history_bytes: usize,
    pub history_cap_bytes: usize,
    stroke: Option<StrokeSession>,
    /// Selección activa (máscara 0..255 del tamaño del documento) y su revisión.
    selection: Option<Selection>,
    pub selection_rev: u64,
    /// Contenido levantado para transformar (Ctrl+T / Mover).
    floating: Option<Floating>,
    /// Revisión monotónica del contenido flotante (evita colisiones en caché de textura UI).
    floating_rev: u64,
    /// Sesión de Licuar en curso (ver `liquify.rs`).
    liquify: Option<liquify::LiquifySession>,
    /// Contador que aumenta con cada cambio visible (para cachés de miniaturas, etc.).
    pub revision: u64,
    /// Contador de ediciones de contenido (entradas de historial, deshacer y rehacer; la
    /// selección no cuenta). Sirve para detectar cambios sin guardar: nunca retrocede.
    edit_serial: u64,
    /// Portapapeles de cels (copiar / pegar en la línea de tiempo).
    cel_clipboard: Option<TiledSurface>,
    /// Portapapeles de frames (varios tramos, ver `anim_move.rs`).
    frame_clipboard: Option<anim_move::FrameClip>,
    /// Presupuesto de píxeles descomprimidos de cels de animación (ver `cel.rs`).
    cel_budget_bytes: usize,
    /// Máximo de memoria de los cels que puede crear una sola orden de claves (ver `anim_move.rs`).
    key_cap_bytes: usize,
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
            doc_uid: next_doc_uid(),
            width,
            height,
            layers: Vec::new(),
            active: 0,
            edit_mask: false,
            frame: 1,
            ranges: Ranges::default(),
            range_gesture: None,
            auto_cel: AutoCel::default(),
            new_cel_notice: None,
            onion: OnionSkin::default(),
            light_table_enabled: true,
            lt_cache: LtCache::default(),
            lt_gesture: None,
            motion_gesture: None,
            camera: Camera2D::default(),
            camera_gesture: None,
            armatures: Vec::new(),
            active_armature: None,
            next_armature_id: 1,
            armature_gesture: None,
            lt_sig: 0,
            composite: vec![0u8; width as usize * height as usize * 4],
            dirty: None,
            next_id: 1,
            undo: std::collections::VecDeque::new(),
            redo: Vec::new(),
            history_bytes: 0,
            history_cap_bytes: 256 * 1024 * 1024,
            stroke: None,
            selection: None,
            selection_rev: 0,
            floating: None,
            floating_rev: 0,
            liquify: None,
            revision: 0,
            edit_serial: 0,
            cel_clipboard: None,
            frame_clipboard: None,
            cel_budget_bytes: cel::DEFAULT_CEL_BUDGET,
            key_cap_bytes: anim_move::DEFAULT_KEY_CAP_BYTES,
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

    /// Identificador único de esta instancia de documento en memoria (no se guarda en archivo).
    pub fn doc_uid(&self) -> u64 {
        self.doc_uid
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

    pub fn dirty_is_full(&self) -> bool {
        self.dirty == Some([0, 0, self.width, self.height])
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = None;
    }

    pub(super) fn next_floating_rev(&mut self) -> u64 {
        self.floating_rev = self.floating_rev.wrapping_add(1);
        self.floating_rev
    }

    /// Huella visual de propiedades de capa que no incrementan `edit_serial`.
    pub fn visual_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for l in &self.layers {
            l.id.hash(&mut h);
            l.visible.hash(&mut h);
            l.opacity.to_bits().hash(&mut h);
            (l.blend as u8).hash(&mut h);
            l.clip_below.hash(&mut h);
            l.mask_enabled.hash(&mut h);
            l.parent.hash(&mut h);
        }
        h.finish()
    }

    /// Huella del estado de cebolla/mesa de luz para la clave de caché de reproducción.
    pub fn onion_signature(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.onion.enabled.hash(&mut h);
        self.onion.prev_count.hash(&mut h);
        self.onion.next_count.hash(&mut h);
        (self.onion.color_mode as u8).hash(&mut h);
        self.onion.start_opacity.to_bits().hash(&mut h);
        self.onion.step.to_bits().hash(&mut h);
        self.onion.hide_locked.hash(&mut h);
        self.onion.prev_tint.hash(&mut h);
        self.onion.next_tint.hash(&mut h);
        for l in &self.layers {
            l.onion.hash(&mut h);
        }
        self.light_table_enabled.hash(&mut h);
        self.lt_sig.hash(&mut h);
        h.finish()
    }

    /// Emparenta el movimiento de `layer_id` a `parent_id` (`None` para quitar). Rechaza ciclos y papel.
    pub fn set_motion_parent(&mut self, layer_id: u32, parent_id: Option<u32>) -> Result<(), &'static str> {
        self.motion_close();
        let idx = self.layers.iter().position(|l| l.id == layer_id).ok_or("La capa no existe")?;
        if self.layers[idx].paper.is_some() {
            return Err("El papel no admite emparentado");
        }
        if self.is_locked(idx) {
            return Err("La capa está bloqueada");
        }
        if let Some(pid) = parent_id {
            if pid == layer_id {
                return Err("Una capa no puede emparentarse consigo misma");
            }
            let p_idx = self.layers.iter().position(|l| l.id == pid).ok_or("La capa padre no existe")?;
            if self.layers[p_idx].paper.is_some() {
                return Err("No se puede emparentar con el papel");
            }
            let mut cur = Some(pid);
            for _ in 0..64 {
                let Some(cid) = cur else { break };
                if cid == layer_id {
                    return Err("El emparentado formaría un ciclo");
                }
                cur = self.layers.iter().find(|l| l.id == cid).and_then(|l| l.motion_parent.or(l.parent));
            }
        }
        let before = self.layers[idx].motion_parent;
        if before == parent_id {
            return Ok(());
        }
        self.layers[idx].motion_parent = parent_id;
        self.push_history(HistoryEntry::MotionParent { layer_id, before, after: parent_id });
        self.mark_all_dirty();
        Ok(())
    }

    /// Matriz mundial de la capa `idx` en `frame`, combinando ancestros (`motion_parent` o carpeta `parent`).
    pub fn layer_world_matrix(&self, idx: usize, frame: i32) -> Mat2D {
        let Some(l) = self.layers.get(idx) else { return Mat2D::IDENTITY };
        if l.paper.is_some() {
            return Mat2D::IDENTITY;
        }
        let mut chain: [usize; 64] = [0; 64];
        let mut len = 0usize;
        let mut cur = Some(idx);
        while let Some(ci) = cur {
            if len >= 64 || chain[..len].contains(&ci) {
                break;
            }
            chain[len] = ci;
            len += 1;
            let cl = &self.layers[ci];
            let next_id = cl.motion_parent.or(cl.parent);
            cur = next_id.and_then(|pid| self.layers.iter().position(|x| x.id == pid));
        }
        let mut m = Mat2D::IDENTITY;
        for &ci in chain[..len].iter().rev() {
            let local = Mat2D::from_motion(motion::eval(&self.layers[ci].motion, frame));
            if !local.is_identity() {
                m = Mat2D::mul(m, local);
            }
        }
        // Cut-out rig: si algún hueso visible está vinculado a esta capa, aplica su delta_mat.
        for arm in &self.armatures {
            if !arm.visible {
                continue;
            }
            if let Some(bone) = arm.bones.iter().find(|b| b.bound_layer == Some(l.id)) {
                let wt = arm.world_transforms(frame);
                if let Some(bw) = wt.get(&bone.id) {
                    if !bw.delta_mat.is_identity() {
                        m = Mat2D::mul(bw.delta_mat, m);
                    }
                }
                break;
            }
        }
        m
    }

    /// Matriz de visualización de la capa `idx` en `frame` (incluye cámara 2D si `apply_camera`).
    pub fn layer_display_matrix(&self, idx: usize, frame: i32, apply_camera: bool) -> Mat2D {
        let world = self.layer_world_matrix(idx, frame);
        if apply_camera && self.camera.enabled && self.layers.get(idx).is_some_and(|l| l.paper.is_none()) {
            Mat2D::mul(self.camera.view_matrix(self.width, self.height, frame), world)
        } else {
            world
        }
    }

    /// Convierte una coordenada del documento visible al espacio local del cel/capa activa.
    pub fn screen_doc_to_active_layer(&self, p: [f32; 2]) -> [f32; 2] {
        let apply_cam = self.camera.enabled && self.camera.preview;
        let m = self.layer_display_matrix(self.active, self.frame, apply_cam);
        if m.is_identity() {
            return p;
        }
        m.inverse().map_or(p, |inv| inv.apply(p))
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
            self.prepare_vector_frames(frame);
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
    /// Semántica de carpetas: una carpeta oculta oculta todo su contenido;
    /// "Pasar a través" compone los hijos directamente sobre lo de abajo (la opacidad y la
    /// máscara de la carpeta multiplican a los hijos); cualquier otro modo compone los hijos en
    /// un grupo aislado que luego se fusiona con el modo, opacidad y máscara de la carpeta. El
    /// recorte (`clip_below`) actúa entre hermanos del mismo nivel.
    pub fn composite_dirty(&mut self) -> Option<Rect> {
        let rect = self.dirty.take()?;
        let mut rect = rect_clamp(rect, self.width, self.height)?;
        self.ensure_resident();
        let frame = self.frame;
        self.prepare_vector_frames(frame);
        let apply_cam = self.camera.enabled && self.camera.preview;
        let cam_view = apply_cam.then(|| self.camera.view_matrix(self.width, self.height, frame));
        let xforms = build_xforms(self, frame, apply_cam);
        let plan_onion = self.onion_plan();
        let plan_lt = self.lt_prepare(&mut rect);
        let layers = &self.layers;
        let ox = &self.onion;

        // Mesa de luz (debajo de todo) y cels de papel cebolla (pistas marcadas o la activa), del
        // más lejano al más cercano.
        let mut onion: Vec<OnionEntry> = light_table::entries(layers, &self.lt_cache, &plan_lt, self.width, self.height);
        onion.extend(plan_onion.iter().filter_map(|(i, oc)| {
            let c = layers[*i].cel(oc.cel)?;
            let tint = rgb_f(if oc.next { ox.next_tint } else { ox.prev_tint });
            let world = self.layer_world_matrix(*i, oc.start);
            let m = match cam_view {
                Some(cv) => Mat2D::mul(cv, world),
                None => world,
            };
            let inv = (!m.is_identity()).then(|| m.inverse()).flatten();
            Some(OnionEntry { surf: c.surf(), tint, opacity: ox.opacity_at(oc.dist), mode: ox.color_mode, inv })
        }));
        let plan = build_plan(layers, None);
        let masks = mask_refs(layers);
        let env = RowEnv {
            layers,
            masks: &masks,
            xforms: &xforms,
            frame,
            onion: &onion,
            width: self.width,
            color_mode: self.meta.color_mode,
        };
        render_rows(&env, &plan, rect, 0, &mut self.composite);
        Some(rect)
    }

    /// Compone `plan` en un búfer RGBA nuevo del tamaño del documento (sin papel cebolla).
    /// Siempre en color: su resultado se convierte en píxeles de capa (combinar / acoplar).
    pub(crate) fn render_plan(&self, plan: &[Node]) -> Vec<u8> {
        let masks = mask_refs(&self.layers);
        let xforms = build_xforms(self, self.frame, false);
        let env = RowEnv {
            layers: &self.layers,
            masks: &masks,
            xforms: &xforms,
            frame: self.frame,
            onion: &[],
            width: self.width,
            color_mode: ColorMode::Color,
        };
        let mut buf = vec![0u8; (self.width * self.height * 4) as usize];
        render_rows(&env, plan, [0, 0, self.width, self.height], 0, &mut buf);
        buf
    }

    /// Filas `rect[1]..rect[3]` (ancho completo) de la composición **sin** papel cebolla ni mesa de
    /// luz, con el modo de color del documento. Es lo que ven la exportación, la vista previa del
    /// archivo y el cuentagotas.
    pub(crate) fn render_clean_rect(&self, rect: Rect) -> Vec<u8> {
        let Some(rect) = rect_clamp(rect, self.width, self.height) else { return Vec::new() };
        let plan = build_plan(&self.layers, None);
        let masks = mask_refs(&self.layers);
        let apply_cam = self.camera.enabled && self.camera.apply_on_export;
        let xforms = build_xforms(self, self.frame, apply_cam);
        let env = RowEnv { layers: &self.layers, masks: &masks, xforms: &xforms, frame: self.frame, onion: &[], width: self.width, color_mode: self.meta.color_mode };
        let mut buf = vec![0u8; (rect[3] - rect[1]) as usize * self.width as usize * 4];
        render_rows(&env, &plan, rect, rect[1], &mut buf);
        buf
    }

    /// Composición completa sin superposiciones de trabajo (ver `render_clean_rect`).
    pub(crate) fn render_clean(&self) -> Vec<u8> {
        self.render_clean_rect([0, 0, self.width, self.height])
    }

    /// Como `sample_composite`, pero sin papel cebolla ni mesa de luz: el color del dibujo.
    pub fn sample_clean(&self, x: f32, y: f32) -> Option<[f32; 3]> {
        let (px, py) = (x.floor() as i64, y.floor() as i64);
        if px < 0 || py < 0 || px >= self.width as i64 || py >= self.height as i64 {
            return None;
        }
        let row = self.render_clean_rect([px as u32, py as u32, px as u32 + 1, py as u32 + 1]);
        let c = row.get(px as usize * 4..px as usize * 4 + 3)?;
        Some([c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0])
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

    /// Prepara la capa activa para recibir un trazo que crea contenido. Devuelve error si no es
    /// editable. Coste O(1): no copia píxeles (copia-en-escritura por tesela).
    pub fn begin_stroke(&mut self) -> Result<(), &'static str> {
        self.begin_stroke_for(StrokeIntent::Paint)
    }

    /// Como `begin_stroke`, indicando qué va a hacer la operación (ver `StrokeIntent`).
    pub fn begin_stroke_for(&mut self, intent: StrokeIntent) -> Result<(), &'static str> {
        let (w, h, idx, tiles) = (self.width, self.height, self.active, self.tile_count());
        if self.stroke.is_some() {
            return Err("Hay una operación en curso");
        }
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
        if to_mask {
            // La máscara existe en cualquier capa (también carpetas) y no crea cels.
            self.stroke = Some(StrokeSession {
                layer_idx: idx,
                target: StrokeTarget::Mask,
                cel: None,
                dirty: None,
                saved: vec![false; tiles],
                backups: Vec::new(),
                pending: None,
            });
            return Ok(());
        }
        if self.layers[idx].folder {
            return Err("Selecciona una capa dentro de la carpeta");
        }
        let (mut cel, mut pending, mut redraw) = (None, None, false);
        if self.layers[idx].animated {
            let (id, p, changes) = self.stroke_target_cel(idx, intent)?;
            (cel, pending, redraw) = (Some(id), p, changes);
        } else {
            self.layers[idx].cel_surface_mut(None, w, h);
        }
        self.stroke = Some(StrokeSession {
            layer_idx: idx,
            target: StrokeTarget::Pixels,
            cel,
            dirty: None,
            saved: vec![false; tiles],
            backups: Vec::new(),
            pending,
        });
        // El cel pendiente (y el retenido que pasa a papel cebolla) deben estar descomprimidos.
        self.ensure_resident();
        if redraw {
            self.mark_all_dirty();
        }
        Ok(())
    }

    /// Abre una sesión de trazo creando siempre un cel vacío nuevo en el frame actual
    /// de una carpeta de animación raster.
    pub(super) fn begin_new_cel_stroke(&mut self) -> Result<(), &'static str> {
        let (w, h, idx, tiles) = (self.width, self.height, self.active, self.tile_count());
        if self.stroke.is_some() {
            return Err("Hay una operación en curso");
        }
        let l = self.layers.get(idx).ok_or("No hay capa activa")?;
        if l.paper.is_some() {
            return Err("La capa de papel no se puede pintar");
        }
        if self.is_locked(idx) {
            return Err("La capa está bloqueada");
        }
        if !self.is_shown(idx) {
            return Err("La capa está oculta");
        }
        if l.folder || !l.animated || l.vector {
            return Err("La capa activa no es una carpeta de animación raster");
        }
        self.edit_mask = false;
        self.ensure_resident();
        let p = self.layers[idx].add_pending_cel(self.frame, w, h, None, self.auto_cel.length);
        self.stroke = Some(StrokeSession {
            layer_idx: idx,
            target: StrokeTarget::Pixels,
            cel: Some(p.id),
            dirty: None,
            saved: vec![false; tiles],
            backups: Vec::new(),
            pending: Some(p),
        });
        self.ensure_resident();
        self.mark_all_dirty();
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
        let layer_idx = s.layer_idx;
        let apply_cam = self.camera.enabled && self.camera.preview;
        let disp = self.layer_display_matrix(layer_idx, self.frame, apply_cam);
        if disp.is_identity() {
            self.mark_dirty(r);
        } else if let Some(tr) = disp.transform_rect_clamped(r, self.width, self.height) {
            self.mark_dirty(tr);
        } else {
            self.revision += 1;
        }
    }

    /// Cierra el trazo: libera teselas que quedaron vacías y guarda en el historial solo las
    /// teselas que cambiaron. Todo el trazo (incluido el cel que haya creado) es un solo paso;
    /// si no cambió nada, no deja rastro.
    pub fn end_stroke(&mut self) {
        let Some(mut s) = self.stroke.take() else { return };
        let (w, h) = (self.width, self.height);
        let (idx, cel, mask) = (s.layer_idx, s.cel, s.target == StrokeTarget::Mask);
        let mut patches = Vec::new();
        if let Some(surf) = stroke_surface(&mut self.layers, &s, w, h) {
            let max = lz4_flex::block::get_maximum_output_size(TILE_BYTES);
            let mut scratch = vec![0u8; max];
            for (t, before) in std::mem::take(&mut s.backups) {
                surf.compact_tile(t);
                let after = surf.tile(t);
                if before.as_deref() != after {
                    patches.push(TilePatch::from_before(t, before, &mut scratch));
                }
            }
        }
        if patches.is_empty() {
            if let Some(p) = s.pending {
                self.discard_pending_cel(idx, p);
            }
            return;
        }
        let mut batch = Vec::new();
        if let Some(p) = s.pending {
            batch.push(self.confirm_pending_cel(idx, p));
        }
        let layer = &mut self.layers[idx];
        let layer_id = layer.id;
        if !mask {
            // Pintar sobre una capa de texto la rasteriza (deja de ser editable como texto).
            if let Some(td) = layer.text.take() {
                batch.push(HistoryEntry::TextSwap { layer_id, text: Some(td), surf: None });
            }
        }
        let pixels = HistoryEntry::Pixels { layer_id, cel, mask, patches };
        if batch.is_empty() {
            self.push_history(pixels);
        } else {
            batch.push(pixels);
            self.push_history(HistoryEntry::Batch(batch));
        }
    }

    /// Cancela el trazo en curso: restaura las teselas y retira el cel pendiente. No toca el
    /// historial (rehacer se conserva).
    pub fn cancel_stroke(&mut self) {
        let Some(mut s) = self.stroke.take() else { return };
        let (w, h) = (self.width, self.height);
        let backups = std::mem::take(&mut s.backups);
        if let Some(surf) = stroke_surface(&mut self.layers, &s, w, h) {
            for (t, before) in backups {
                surf.replace_tile(t, before);
            }
        }
        match s.pending {
            Some(p) => self.discard_pending_cel(s.layer_idx, p),
            None => self.mark_all_dirty(),
        }
    }

    /// Ver `edit_serial` (campo).
    pub fn edit_serial(&self) -> u64 {
        self.edit_serial
    }

    /// Cuenta `e` como cambio de contenido (la selección no se guarda en el proyecto; los rangos
    /// ya van en la huella del proyecto, así que volver al valor guardado deja el documento limpio).
    fn note_edit(&mut self, e: &HistoryEntry) {
        if !matches!(e, HistoryEntry::Selection { .. } | HistoryEntry::Range(_)) {
            self.edit_serial += 1;
        }
    }

    fn push_history(&mut self, mut e: HistoryEntry) {
        pack_history_entry(&mut e);
        self.note_edit(&e);
        self.history_bytes += e.bytes();
        self.undo.push_back(e);
        for r in self.redo.drain(..) {
            self.history_bytes = self.history_bytes.saturating_sub(r.bytes());
        }
        while self.history_bytes > self.history_cap_bytes && self.undo.len() > 1 {
            if let Some(old) = self.undo.pop_front() {
                self.history_bytes = self.history_bytes.saturating_sub(old.bytes());
            }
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
        if self.floating.is_some() || self.stroke.is_some() || self.has_pending_cel() {
            return false;
        }
        self.end_range_edit();
        self.lt_commit();
        self.motion_close();
        self.camera_close();
        let Some(e) = self.undo.pop_back() else { return false };
        self.note_edit(&e);
        let old = e.bytes();
        let e = self.apply_history(e, true);
        self.history_bytes = (self.history_bytes + e.bytes()).saturating_sub(old);
        self.redo.push(e);
        self.ensure_resident();
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.floating.is_some() || self.stroke.is_some() || self.has_pending_cel() {
            return false;
        }
        self.end_range_edit();
        self.lt_commit();
        self.motion_close();
        self.camera_close();
        let Some(e) = self.redo.pop() else { return false };
        self.note_edit(&e);
        let old = e.bytes();
        let e = self.apply_history(e, false);
        self.history_bytes = (self.history_bytes + e.bytes()).saturating_sub(old);
        self.undo.push_back(e);
        self.ensure_resident();
        true
    }

    fn apply_history(&mut self, e: HistoryEntry, undoing: bool) -> HistoryEntry {
        let (w, h) = (self.width, self.height);
        match e {
            HistoryEntry::Pixels { layer_id, cel, mask, mut patches } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    let mut rect: Option<Rect> = None;
                    let max = lz4_flex::block::get_maximum_output_size(TILE_BYTES);
                    let mut scratch = vec![0u8; max];
                    for p in &mut patches {
                        let incoming = p.other.take().map(crate::tiles::unpack_tile);
                        let surf = if mask {
                            Some(self.layers[idx].mask.get_or_insert_with(|| TiledSurface::new(w, h)))
                        } else {
                            self.layers[idx].cel_surface_mut(cel, w, h)
                        };
                        let displaced = surf.and_then(|s| s.replace_tile(p.t, incoming));
                        p.other = displaced.map(|tile| crate::tiles::pack_tile(&tile, &mut scratch));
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
                for l in &mut spare {
                    pack_layer_for_history(l);
                }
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
                self.selection = if undoing {
                    before.as_ref().map(PackedSelection::unpack)
                } else {
                    after.as_ref().map(PackedSelection::unpack)
                };
                self.selection_rev += 1;
                HistoryEntry::Selection { before, after }
            }
            HistoryEntry::Anim { layer_id, before, after, mut added, mut removed } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    let l = &mut self.layers[idx];
                    // Deshacer: quitar los añadidos y reponer los eliminados (rehacer al revés).
                    let (take, give) = if undoing { (&mut added, &mut removed) } else { (&mut removed, &mut added) };
                    for (id, slot) in take.iter_mut() {
                        let mut removed_cel = l.cels.remove(id);
                        if let Some(c) = removed_cel.as_mut() {
                            c.pack();
                        }
                        *slot = removed_cel;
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
                    let mut l = self.layers.remove(index);
                    pack_layer_for_history(&mut l);
                    layer = Some(l);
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
                    let mut l = self.layers.remove(index);
                    pack_layer_for_history(&mut l);
                    layer = Some(l);
                    self.active = self.active.min(self.layers.len().saturating_sub(1));
                }
                self.mark_all_dirty();
                HistoryEntry::LayerRemoved { index, layer }
            }
            HistoryEntry::Merged { index, mut upper, mut other } => {
                std::mem::swap(&mut self.layers[index - 1], &mut other);
                pack_layer_for_history(&mut other);
                if undoing {
                    if let Some(u) = upper.take() {
                        self.layers.insert(index, u);
                    }
                    self.active = index;
                } else {
                    let mut u = self.layers.remove(index);
                    pack_layer_for_history(&mut u);
                    upper = Some(u);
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
                for l in &mut layers {
                    pack_layer_for_history(l);
                }
                std::mem::swap(&mut self.width, &mut w);
                std::mem::swap(&mut self.height, &mut h);
                std::mem::swap(&mut self.selection, &mut selection);
                let preview = self.camera.preview;
                std::mem::swap(&mut self.camera, &mut geom.camera);
                self.camera.preview = preview;
                self.active = self.active.min(self.layers.len().saturating_sub(1));
                self.after_canvas_change();
                HistoryEntry::Canvas { w, h, layers, selection, geom }
            }
            HistoryEntry::Range(mut other) => {
                std::mem::swap(&mut self.ranges, &mut other);
                HistoryEntry::Range(other)
            }
            HistoryEntry::LightTable { layer_id, before, after, frame } => {
                self.lt_restore(layer_id, if undoing { &before } else { &after }, frame);
                HistoryEntry::LightTable { layer_id, before, after, frame }
            }
            HistoryEntry::Motion { layer_id, before, after } => {
                self.motion_restore(layer_id, if undoing { &before } else { &after });
                HistoryEntry::Motion { layer_id, before, after }
            }
            HistoryEntry::MotionParent { layer_id, before, after } => {
                if let Some(i) = self.layers.iter().position(|l| l.id == layer_id) {
                    self.layers[i].motion_parent = if undoing { before } else { after };
                    self.mark_all_dirty();
                }
                HistoryEntry::MotionParent { layer_id, before, after }
            }
            HistoryEntry::Camera { before, after } => {
                self.camera_restore(if undoing { &before } else { &after });
                HistoryEntry::Camera { before, after }
            }
            HistoryEntry::VectorSwap { layer_id, cel, mut other } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    let l = &mut self.layers[idx];
                    match cel {
                        None => {
                            let cur = l.static_vector.get_or_insert_with(VectorDrawing::default);
                            std::mem::swap(cur, &mut other);
                            let surf = vector::rasterize_vector_drawing(cur, w, h);
                            l.static_surf = Some(surf);
                        }
                        Some(cid) => {
                            if let Some(c) = l.cels.get_mut(&cid) {
                                let mut cur = c.vector().cloned().unwrap_or_default();
                                std::mem::swap(&mut cur, &mut other);
                                let surf = vector::rasterize_vector_drawing(&cur, w, h);
                                c.set_surf(surf);
                                c.set_vector(Some(cur));
                            }
                        }
                    }
                    l.vector_cache = None;
                    self.active = idx;
                    self.mark_all_dirty();
                }
                HistoryEntry::VectorSwap { layer_id, cel, other }
            }
            HistoryEntry::VectorRasterize { layer_id, mut vector, mut static_vector, mut cel_vectors, mut tweens } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    let l = &mut self.layers[idx];
                    std::mem::swap(&mut l.vector, &mut vector);
                    std::mem::swap(&mut l.static_vector, &mut static_vector);
                    std::mem::swap(&mut l.vector_tween, &mut tweens);
                    for (cid, slot) in cel_vectors.iter_mut() {
                        if let Some(c) = l.cels.get_mut(cid) {
                            let prev = c.vector().cloned();
                            c.set_vector(slot.take());
                            *slot = prev;
                        }
                    }
                    l.vector_cache = None;
                    self.active = idx;
                    self.mark_all_dirty();
                }
                HistoryEntry::VectorRasterize { layer_id, vector, static_vector, cel_vectors, tweens }
            }
            HistoryEntry::VectorTween { layer_id, before, after } => {
                if let Some(idx) = self.layers.iter().position(|l| l.id == layer_id) {
                    self.layers[idx].vector_tween = if undoing { before.clone() } else { after.clone() };
                    self.layers[idx].vector_cache = None;
                    self.mark_all_dirty();
                }
                HistoryEntry::VectorTween { layer_id, before, after }
            }
            HistoryEntry::Armatures { before, after, active_before, active_after } => {
                self.armatures = if undoing { before.clone() } else { after.clone() };
                self.active_armature = if undoing { active_before } else { active_after };
                for l in &mut self.layers {
                    l.vector_cache = None;
                }
                self.mark_all_dirty();
                HistoryEntry::Armatures { before, after, active_before, active_after }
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

    /// Crea una capa vectorial (estática o animada) encima de la activa.
    pub fn add_vector_layer(&mut self, name: impl Into<String>, animated: bool) -> usize {
        let id = self.alloc_id();
        let mut layer = Layer::new(id, name, animated);
        layer.vector = true;
        if !animated {
            layer.static_vector = Some(VectorDrawing::default());
        }
        let (index, parent) = self.new_layer_slot();
        layer.parent = parent;
        self.layers.insert(index, layer);
        self.active = index;
        self.push_history(HistoryEntry::LayerAdded { index, layer: None });
        self.mark_all_dirty();
        index
    }

    /// ¿La capa activa es una capa vectorial?
    pub fn active_is_vector(&self) -> bool {
        self.layers.get(self.active).is_some_and(|l| l.vector)
    }

    /// Dibujo vectorial activo (si la capa activa es vectorial y tiene cel/superficie estática).
    pub fn active_vector_drawing(&self) -> Option<&VectorDrawing> {
        let l = self.layers.get(self.active)?;
        if !l.vector {
            return None;
        }
        if l.animated {
            let cid = l.cel_at(self.frame)?;
            l.cels.get(&cid)?.vector()
        } else {
            l.static_vector.as_ref()
        }
    }

    /// Prepara un destino vectorial para editar (crea cel pendiente en capas animadas si corresponde).
    pub fn begin_vector_edit(&mut self, intent: StrokeIntent) -> Result<(Option<u32>, VectorDrawing, Option<anim::PendingCel>), &'static str> {
        let idx = self.active;
        let l = self.layers.get(idx).ok_or("No hay capa activa")?;
        if !l.vector {
            return Err("La capa activa no es vectorial");
        }
        if self.is_locked(idx) {
            return Err("La capa está bloqueada");
        }
        if !l.animated {
            let cur = l.static_vector.clone().unwrap_or_default();
            return Ok((None, cur, None));
        }
        let (cid, pending, _) = self.stroke_target_cel(idx, intent)?;
        let cur = self.layers[idx]
            .cels
            .get(&cid)
            .and_then(|c| c.vector().cloned())
            .unwrap_or_default();
        Ok((Some(cid), cur, pending))
    }

    /// Descarta un cel vectorial pendiente creado por `begin_vector_edit`.
    pub fn cancel_vector_edit(&mut self, pending: Option<anim::PendingCel>) {
        if let Some(p) = pending {
            self.discard_pending_cel(self.active, p);
        }
    }

    /// Confirma una edición vectorial: re-rasteriza con el motor de pinceles real y registra undo.
    pub fn commit_vector_edit(
        &mut self,
        cel: Option<u32>,
        before: VectorDrawing,
        mut after: VectorDrawing,
        pending: Option<anim::PendingCel>,
    ) {
        let (w, h, idx) = (self.width, self.height, self.active);
        let Some(layer_id) = self.layers.get(idx).map(|l| l.id) else { return };
        after.touch();
        let surf = vector::rasterize_vector_drawing(&after, w, h);
        {
            let l = &mut self.layers[idx];
            match cel {
                None => {
                    l.static_vector = Some(after.clone());
                    l.static_surf = Some(surf);
                }
                Some(cid) => {
                    if let Some(c) = l.cels.get_mut(&cid) {
                        c.set_surf(surf);
                        c.set_vector(Some(after.clone()));
                    }
                }
            }
            l.vector_cache = None;
        }
        let swap = HistoryEntry::VectorSwap { layer_id, cel, other: before };
        if let Some(p) = pending {
            let anim_e = self.confirm_pending_cel(idx, p);
            self.push_history(HistoryEntry::Batch(vec![anim_e, swap]));
        } else {
            self.push_history(swap);
        }
        self.mark_all_dirty();
    }

    /// Actualiza en vivo la caché de dibujo vectorial (solo para vista previa durante un arrastre).
    pub fn preview_vector_edit(&mut self, cel: Option<u32>, draft: &VectorDrawing) {
        let (w, h, idx) = (self.width, self.height, self.active);
        let Some(l) = self.layers.get_mut(idx) else { return };
        if !l.vector {
            return;
        }
        let _ = cel;
        let surf = vector::rasterize_vector_drawing(draft, w, h);
        l.vector_cache = Some((self.frame, u64::MAX, surf));
        self.mark_all_dirty();
    }

    /// Limpia la vista previa vectorial temporal.
    pub fn clear_vector_preview(&mut self) {
        if let Some(l) = self.layers.get_mut(self.active) {
            l.vector_cache = None;
        }
        self.mark_all_dirty();
    }

    /// Rasteriza la capa vectorial activa (la convierte en capa raster normal, con deshacer).
    pub fn rasterize_vector_layer(&mut self) -> Result<(), &'static str> {
        let idx = self.active;
        let l = self.layers.get(idx).ok_or("No hay capa activa")?;
        if !l.vector {
            return Err("La capa activa no es vectorial");
        }
        if self.is_locked(idx) {
            return Err("La capa está bloqueada");
        }
        let layer_id = l.id;
        let l = &mut self.layers[idx];
        let static_vector = l.static_vector.take();
        let tweens = std::mem::take(&mut l.vector_tween);
        let mut cel_vectors = Vec::new();
        for (&cid, c) in &mut l.cels {
            let v = c.vector().cloned();
            c.set_vector(None);
            cel_vectors.push((cid, v));
        }
        l.vector = false;
        l.vector_cache = None;
        self.push_history(HistoryEntry::VectorRasterize {
            layer_id,
            vector: true,
            static_vector,
            cel_vectors,
            tweens,
        });
        self.mark_all_dirty();
        Ok(())
    }

    /// Activa, cambia o quita la interpolación vectorial del tramo que empieza en `start_frame`.
    pub fn set_vector_tween(&mut self, layer_idx: usize, start_frame: i32, ease: Option<Ease>) -> Result<(), &'static str> {
        let l = self.layers.get_mut(layer_idx).ok_or("Capa inexistente")?;
        if !l.vector || !l.animated {
            return Err("Solo las capas vectoriales animadas admiten interpolación vectorial");
        }
        let layer_id = l.id;
        let before = l.vector_tween.clone();
        match ease {
            Some(e) => {
                l.vector_tween.insert(start_frame, e.sanitized());
            }
            None => {
                l.vector_tween.remove(&start_frame);
            }
        }
        let after = l.vector_tween.clone();
        if before == after {
            return Ok(());
        }
        l.vector_cache = None;
        self.push_history(HistoryEntry::VectorTween { layer_id, before, after });
        self.mark_all_dirty();
        Ok(())
    }

    /// "Hornear intermedio a cel": convierte el dibujo interpolado en `frame` en un cel vectorial real.
    pub fn bake_vector_inbetween(&mut self, layer_idx: usize, frame: i32) -> Result<u32, &'static str> {
        let (w, h) = (self.width, self.height);
        let l = self.layers.get(layer_idx).ok_or("Capa inexistente")?;
        if !l.vector || !l.animated {
            return Err("No es una capa vectorial animada");
        }
        let (cel_a, cel_b, t) = l.vector_tween_at(frame).ok_or("No hay interpolación vectorial activa en este frame")?;
        let da = l.cels.get(&cel_a).and_then(|c| c.vector()).cloned().unwrap_or_default();
        let db = l.cels.get(&cel_b).and_then(|c| c.vector()).cloned().unwrap_or_default();
        let mid = vector_tween::interpolate_drawings(&da, &db, t);
        let surf = vector::rasterize_vector_drawing(&mid, w, h);

        let l = &mut self.layers[layer_idx];
        let layer_id = l.id;
        let exp_before = l.exposure.clone();
        let cid = l.create_cel(w, h);
        if let Some(c) = l.cels.get_mut(&cid) {
            c.set_surf(surf);
            c.set_vector(Some(mid));
        }
        l.exposure.insert(frame, Some(cid));
        l.normalize_exposure();
        let exp_after = l.exposure.clone();
        l.vector_cache = None;
        self.push_history(HistoryEntry::Anim {
            layer_id,
            before: exp_before,
            after: exp_after,
            added: vec![(cid, None)],
            removed: Vec::new(),
        });
        self.mark_all_dirty();
        Ok(cid)
    }

    /// Prepara las cachés vectoriales de las capas con tween o deformación de huesos en `frame`.
    pub(crate) fn prepare_vector_frames(&mut self, frame: i32) {
        if !self.layers.iter().any(|l| l.vector && l.visible) {
            return;
        }
        let (w, h) = (self.width, self.height);
        let armatures = &self.armatures;
        for l in &mut self.layers {
            if !l.vector || !l.visible {
                continue;
            }
            // No pisar una vista previa en vivo mientras se arrastra una herramienta.
            if l.vector_cache.as_ref().is_some_and(|(cf, sig, _)| *cf == frame && *sig == u64::MAX) {
                continue;
            }
            let tween = l.vector_tween_at(frame);
            let tween_sig: Option<(u32, u32, f32, u64)> = if let Some((ca, cb, t)) = tween {
                let da = l.cels.get(&ca).and_then(|c| c.vector());
                let db = l.cels.get(&cb).and_then(|c| c.vector());
                match (da, db) {
                    (Some(a), Some(b)) => {
                        let sig = a.serial.wrapping_mul(31) ^ b.serial.wrapping_mul(17) ^ t.to_bits() as u64;
                        Some((ca, cb, t, sig))
                    }
                    _ => None,
                }
            } else {
                None
            };

            let canonical: Option<&VectorDrawing> = if l.animated {
                l.cel_at(frame).and_then(|id| l.cels.get(&id)).and_then(|c| c.vector())
            } else {
                l.static_vector.as_ref()
            };

            let has_weighted_strokes = if let Some((ca, cb, _, _)) = tween_sig {
                l.cels.get(&ca).and_then(|c| c.vector()).is_some_and(|d| d.strokes.iter().any(|s| !s.bone_weights.is_empty()))
                    || l.cels.get(&cb).and_then(|c| c.vector()).is_some_and(|d| d.strokes.iter().any(|s| !s.bone_weights.is_empty()))
            } else {
                canonical.is_some_and(|d| d.strokes.iter().any(|s| !s.bone_weights.is_empty()))
            };

            let active_arm = if has_weighted_strokes {
                armatures.iter().find(|a| a.visible && bones::armature_has_pose_delta(a, frame))
            } else {
                None
            };

            if tween_sig.is_none() && active_arm.is_none() {
                l.vector_cache = None;
                continue;
            }

            let mut sig = match (tween_sig, canonical) {
                (Some((_, _, _, s)), _) => s,
                (None, Some(d)) => d.serial,
                (None, None) => {
                    l.vector_cache = None;
                    continue;
                }
            };
            if let Some(arm) = active_arm {
                sig ^= arm.serial.wrapping_mul(131) ^ (arm.id as u64).wrapping_mul(977);
            }

            let fresh = l.vector_cache.as_ref().is_some_and(|(cf, s, _)| *cf == frame && *s == sig);
            if fresh {
                continue;
            }

            let mut draw = match tween_sig {
                Some((ca, cb, t, _)) => {
                    let a = l.cels.get(&ca).and_then(|c| c.vector()).unwrap();
                    let b = l.cels.get(&cb).and_then(|c| c.vector()).unwrap();
                    vector_tween::interpolate_drawings(a, b, t)
                }
                None => match canonical {
                    Some(d) => d.clone(),
                    None => {
                        l.vector_cache = None;
                        continue;
                    }
                },
            };

            if let Some(arm) = active_arm {
                draw = bones::deform_vector_drawing(&draw, arm, frame);
            }

            let surf = vector::rasterize_vector_drawing(&draw, w, h);
            l.vector_cache = Some((frame, sig, surf));
        }
    }

    // ----- Armaduras 2D (Huesos) --------------------------------------------

    pub(crate) fn set_loaded_armatures(&mut self, mut armatures: Vec<Armature>) {
        self.next_armature_id = armatures.iter().map(|a| a.id).max().unwrap_or(0) + 1;
        for a in &mut armatures {
            a.touch();
        }
        self.active_armature = (!armatures.is_empty()).then_some(0);
        self.armatures = armatures;
    }

    pub fn add_armature(&mut self, name: impl Into<String>) -> usize {
        let before = self.armatures.clone();
        let active_before = self.active_armature;
        let id = self.next_armature_id.max(1);
        self.next_armature_id = id + 1;
        let idx = self.armatures.len();
        self.armatures.push(Armature::new(id, name));
        self.active_armature = Some(idx);
        let after = self.armatures.clone();
        self.push_history(HistoryEntry::Armatures { before, after, active_before, active_after: self.active_armature });
        self.mark_all_dirty();
        idx
    }

    pub fn delete_armature(&mut self, idx: usize) -> bool {
        if idx >= self.armatures.len() {
            return false;
        }
        let before = self.armatures.clone();
        let active_before = self.active_armature;
        self.armatures.remove(idx);
        self.active_armature = if self.armatures.is_empty() {
            None
        } else {
            Some(idx.min(self.armatures.len() - 1))
        };
        for l in &mut self.layers {
            l.vector_cache = None;
        }
        let after = self.armatures.clone();
        self.push_history(HistoryEntry::Armatures { before, after, active_before, active_after: self.active_armature });
        self.mark_all_dirty();
        true
    }

    pub fn begin_armature_gesture(&mut self) {
        if self.armature_gesture.is_none() {
            self.armature_gesture = Some((self.armatures.clone(), self.active_armature));
        }
    }

    pub fn commit_armature_gesture(&mut self) {
        if let Some((before, active_before)) = self.armature_gesture.take() {
            if before != self.armatures || active_before != self.active_armature {
                let after = self.armatures.clone();
                let active_after = self.active_armature;
                for l in &mut self.layers {
                    l.vector_cache = None;
                }
                self.push_history(HistoryEntry::Armatures { before, after, active_before, active_after });
                self.mark_all_dirty();
            }
        }
    }

    pub fn invalidate_vector_caches(&mut self) {
        for l in &mut self.layers {
            l.vector_cache = None;
        }
        self.mark_all_dirty();
    }

    /// Aplica una mutación discreta a la armadura `idx` y la registra en el historial.
    pub fn mutate_armature<R>(&mut self, idx: usize, f: impl FnOnce(&mut Armature) -> R) -> Option<R> {
        if idx >= self.armatures.len() {
            return None;
        }
        let before = self.armatures.clone();
        let active_before = self.active_armature;
        let res = f(&mut self.armatures[idx]);
        self.armatures[idx].touch();
        let after = self.armatures.clone();
        if before != after {
            for l in &mut self.layers {
                l.vector_cache = None;
            }
            self.push_history(HistoryEntry::Armatures { before, after, active_before, active_after: self.active_armature });
            self.mark_all_dirty();
        }
        Some(res)
    }

    /// Auto-vincula todos los puntos de control de la capa vectorial activa a la armadura `arm_idx`.
    pub fn auto_bind_active_vector_layer(&mut self, arm_idx: usize, influence_radius: f32) -> Result<(), &'static str> {
        let arm = self.armatures.get(arm_idx).cloned().ok_or("No hay esqueleto activo")?;
        let (cel, before, pending) = self.begin_vector_edit(StrokeIntent::Modify)?;
        let mut after = before.clone();
        bones::auto_bind_vector_drawing(&mut after, &arm, influence_radius);
        self.commit_vector_edit(cel, before, after, pending);
        Ok(())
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

    /// Borra el contenido del cel/capa activo (deshacible). En capas raster libera todas sus
    /// teselas; en capas vectoriales vacía los trazos y su superficie rasterizada.
    pub fn clear_active(&mut self) -> Result<(), &'static str> {
        if !self.editing_mask() && self.active_is_vector() {
            if self.stroke.is_some() {
                return Err("Hay una operación en curso");
            }
            if !self.is_shown(self.active) {
                return Err("La capa está oculta");
            }
            let (cel, before, pending) = self.begin_vector_edit(StrokeIntent::Modify)?;
            if !before.strokes.is_empty() {
                self.commit_vector_edit(cel, before, VectorDrawing::default(), pending);
            } else {
                self.cancel_vector_edit(pending);
                let (w, h, idx) = (self.width, self.height, self.active);
                if let Some(l) = self.layers.get_mut(idx) {
                    l.vector_cache = None;
                    let empty = TiledSurface::new(w, h);
                    match cel {
                        None => l.static_surf = Some(empty),
                        Some(cid) => {
                            if let Some(c) = l.cels.get_mut(&cid) {
                                c.set_surf(empty);
                            }
                        }
                    }
                }
                self.mark_all_dirty();
            }
            return Ok(());
        }
        self.begin_stroke_for(StrokeIntent::Modify)?;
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
        if !lo.motion.is_empty() || !hi.motion.is_empty() {
            return Err(motion::MERGE_REFUSED);
        }
        let (w, h) = (self.width, self.height);
        let upper = self.layers.remove(i);
        let lower_old = self.layers[i - 1].clone();
        // La pista resultante conserva la marca de papel cebolla de cualquiera de las dos.
        self.layers[i - 1].onion |= upper.onion;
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
            // Toda la hoja, incluido el pre-roll (aunque esté oculto): cada frame conserva lo que
            // mostraban las dos capas.
            let merged = self.layers[i - 1].merge_exposure(&upper, opacity <= 0.0, w, h);
            pairs.extend(merged.into_iter().map(|(src, dst)| (Some(src), Some(dst))));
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
// Relleno (cubo de pintura)
// ---------------------------------------------------------------------------

/// Qué capas delimitan el relleno (referencia múltiple).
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
    /// Excluir capas borrador de la referencia.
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
            let opacity = l.opacity * l.motion_opacity(frame) * self.ancestors_opacity(i);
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

#[derive(Clone, Copy)]
struct LayerXform {
    inv: Mat2D,
    bbox: Rect,
    zero_scale: bool,
}

#[inline]
pub(super) fn sample_bilinear_premul(surf: &TiledSurface, x: f32, y: f32) -> [f32; 4] {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let px = |ix: i32, iy: i32| -> [f32; 4] {
        if ix < 0 || iy < 0 || ix >= surf.w as i32 || iy >= surf.h as i32 {
            return [0.0; 4];
        }
        let p = surf.pixel(ix as u32, iy as u32);
        let a = p[3] as f32 * (1.0 / 255.0);
        let k = a * (1.0 / 255.0);
        [p[0] as f32 * k, p[1] as f32 * k, p[2] as f32 * k, a]
    };
    let c00 = px(x0, y0);
    let c10 = px(x0 + 1, y0);
    let c01 = px(x0, y0 + 1);
    let c11 = px(x0 + 1, y0 + 1);
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    [
        c00[0] * w00 + c10[0] * w10 + c01[0] * w01 + c11[0] * w11,
        c00[1] * w00 + c10[1] * w10 + c01[1] * w01 + c11[1] * w11,
        c00[2] * w00 + c10[2] * w10 + c01[2] * w01 + c11[2] * w11,
        c00[3] * w00 + c10[3] * w10 + c01[3] * w01 + c11[3] * w11,
    ]
}

#[inline]
fn sample_mask_bilinear(mask: &TiledSurface, x: f32, y: f32) -> f32 {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let px = |ix: i32, iy: i32| -> f32 {
        if ix < 0 || iy < 0 || ix >= mask.w as i32 || iy >= mask.h as i32 {
            return 1.0;
        }
        1.0 - mask.pixel(ix as u32, iy as u32)[3] as f32 * (1.0 / 255.0)
    };
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    px(x0, y0) * w00 + px(x0 + 1, y0) * w10 + px(x0, y0 + 1) * w01 + px(x0 + 1, y0 + 1) * w11
}

fn build_xforms(doc: &Document, frame: i32, apply_camera: bool) -> Vec<Option<LayerXform>> {
    doc.layers
        .iter()
        .enumerate()
        .map(|(i, l)| {
            if l.folder || l.paper.is_some() {
                return None;
            }
            let m = doc.layer_display_matrix(i, frame, apply_camera);
            if m.is_identity() {
                return None;
            }
            let Some(inv) = m.inverse() else {
                return Some(LayerXform { inv: Mat2D::IDENTITY, bbox: [0; 4], zero_scale: true });
            };
            let Some(src_bounds) = l.surface(frame).and_then(|s| s.tile_bounds()) else {
                return Some(LayerXform { inv, bbox: [0; 4], zero_scale: true });
            };
            match m.transform_rect_clamped(src_bounds, doc.width, doc.height) {
                Some(bbox) => Some(LayerXform { inv, bbox, zero_scale: false }),
                None => Some(LayerXform { inv, bbox: [0; 4], zero_scale: true }),
            }
        })
        .collect()
}

struct RowEnv<'a> {
    layers: &'a [Layer],
    masks: &'a [Option<&'a TiledSurface>],
    xforms: &'a [Option<LayerXform>],
    frame: i32,
    /// Papel cebolla, del más lejano al más cercano (cada entrada con su opacidad).
    onion: &'a [OnionEntry<'a>],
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

    fn reset(&mut self, span: usize) {
        self.span = span;
        if self.lm.len() < span {
            self.lm.resize(span, 1.0);
        }
        for i in 0..self.accs.len() {
            if self.accs[i].len() < span {
                self.accs[i].resize(span, [0.0; 4]);
                self.bases[i].resize(span, 0.0);
                self.unions[i].resize(span, 0.0);
                self.masks[i].resize(span, 1.0);
            }
        }
        self.ensure(0);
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

thread_local! {
    static ROW_STATE: std::cell::RefCell<RowState> = std::cell::RefCell::new(RowState::new(0));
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
                        st.bases[lvl][..st.span].fill(0.0);
                    }
                }
                Node::Leaf(i) => {
                    let layer = &self.layers[*i];
                    if let Some(pc) = layer.paper {
                        if layer.visible {
                            let c = rgb_f(pc);
                            let sa = layer.opacity;
                            let (acc, base) = (&mut st.accs[acc_lvl][..st.span], &mut st.bases[lvl][..st.span]);
                            if acc_lvl == 0 && sa >= 1.0 {
                                acc.fill([c[0], c[1], c[2], 1.0]);
                                base.fill(1.0);
                            } else {
                                for (k, a) in acc.iter_mut().enumerate() {
                                    composite_px(a, BlendMode::Normal, c, sa);
                                    base[k] = sa;
                                }
                            }
                        }
                        // El papel cebolla se dibuja justo encima del papel.
                        if !st.onion_done && lvl == 0 {
                            st.onion_done = true;
                            draw_onion(&mut st.accs[0][..st.span], self.onion, y, x0, x1);
                        }
                        continue;
                    }
                    let clip = layer.clip_below;
                    let Some(surf) = layer.surface(self.frame) else {
                        if !clip {
                            st.bases[lvl][..st.span].fill(0.0);
                        }
                        continue;
                    };
                    let lm_on = match self.masks[*i] {
                        Some(m) => {
                            fill_mask_row(m, y, x0, x1, &mut st.lm[..st.span]);
                            true
                        }
                        None => false,
                    };
                    let op = layer.opacity * layer.motion_opacity(self.frame) * if clip { 1.0 } else { scale };
                    let mode = layer.blend.raster_mode();
                    let span = st.span;
                    let (acc, base, union, cmask, lm) = (&mut st.accs[acc_lvl][..span], &mut st.bases[lvl][..span], &mut st.unions[lvl][..span], &st.masks[lvl][..span], &st.lm[..span]);
                    if let Some(xf) = self.xforms[*i] {
                        if xf.zero_scale || y < xf.bbox[1] || y >= xf.bbox[3] {
                            if !clip {
                                base.fill(0.0);
                            }
                            continue;
                        }
                        let sx0 = x0.max(xf.bbox[0]);
                        let sx1 = x1.min(xf.bbox[2]);
                        if !clip {
                            if sx0 > x0 {
                                base[..(sx0 - x0) as usize].fill(0.0);
                            }
                            if sx1 < x1 {
                                base[(sx1 - x0) as usize..(x1 - x0) as usize].fill(0.0);
                            }
                        }
                        let fy = y as f32 + 0.5;
                        for x in sx0..sx1 {
                            let o = (x - x0) as usize;
                            let [ux, uy] = xf.inv.apply([x as f32 + 0.5, fy]);
                            let [pr, pg, pb, pa] = sample_bilinear_premul(surf, ux - 0.5, uy - 0.5);
                            let mut a = pa * op;
                            if let Some(m) = self.masks[*i] {
                                a *= sample_mask_bilinear(m, ux - 0.5, uy - 0.5);
                            }
                            if clip {
                                a *= base[o];
                            } else {
                                if cm {
                                    a *= cmask[o];
                                }
                                base[o] = a;
                            }
                            if a <= 0.0005 || pa <= 1e-5 {
                                continue;
                            }
                            if track_union {
                                let u = &mut union[o];
                                *u += a - *u * a;
                            }
                            let inv_pa = 1.0 / pa;
                            composite_px(&mut acc[o], mode, [pr * inv_pa, pg * inv_pa, pb * inv_pa], a);
                        }
                        continue;
                    }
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
                    let span = st.span;
                    st.ensure(lvl + 1);
                    st.bases[lvl + 1][..span].fill(0.0);
                    if pass {
                        // Los hijos se componen directamente en el acumulador del padre.
                        st.unions[lvl + 1][..span].fill(0.0);
                        let new_cm = cm || fm.is_some();
                        if new_cm {
                            let (lo, hi) = st.masks.split_at_mut(lvl + 1);
                            let dst = &mut hi[0][..span];
                            match fm {
                                Some(m) => fill_mask_row(m, y, x0, x1, dst),
                                None => dst.fill(1.0),
                            }
                            if cm {
                                for (d, p) in dst.iter_mut().zip(lo[lvl][..span].iter()) {
                                    *d *= *p;
                                }
                            }
                        }
                        self.run(kids, st, y, x0, x1, lvl + 1, acc_lvl, scale * f.opacity * f.motion_opacity(self.frame), new_cm, true);
                        // La carpeta actúa de base de recorte con la cobertura de su contenido.
                        st.bases[lvl][..span].copy_from_slice(&st.unions[lvl + 1][..span]);
                        if track_union {
                            let (lo, hi) = st.unions.split_at_mut(lvl + 1);
                            for (u, a) in lo[lvl][..span].iter_mut().zip(hi[0][..span].iter()) {
                                *u += *a - *u * *a;
                            }
                        }
                    } else {
                        st.accs[lvl + 1][..span].fill([0.0; 4]);
                        self.run(kids, st, y, x0, x1, lvl + 1, lvl + 1, 1.0, false, false);
                        if let Some(m) = fm {
                            fill_mask_row(m, y, x0, x1, &mut st.lm[..span]);
                        }
                        let (clip, op, mode) = (f.clip_below, f.opacity * f.motion_opacity(self.frame), f.blend.raster_mode());
                        let (lo, hi) = st.accs.split_at_mut(lvl + 1);
                        let (child, parent) = (&hi[0][..span], &mut lo[acc_lvl][..span]);
                        let (base, union, cmask, lm) = (&mut st.bases[lvl][..span], &mut st.unions[lvl][..span], &st.masks[lvl][..span], &st.lm[..span]);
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
/// `base`: fila del documento con la que empieza `buf` (0 = el búfer entero del documento).
fn render_rows(env: &RowEnv, plan: &[Node], rect: Rect, base: u32, buf: &mut [u8]) {
    let w = env.width as usize;
    let [x0, y0, x1, y1] = rect;
    let span = (x1 - x0) as usize;
    let rows = (y1 - y0) as usize;
    let render_one = |st: &mut RowState, y: u32, row: &mut [u8]| {
        st.accs[0][..span].fill([0.0; 4]);
        st.bases[0][..span].fill(0.0);
        // En gris / monocromo la conversión es solo del dibujo: el papel cebolla va
        // después, o sus tintes se perderían (en monocromo quedarían blancos).
        let onion_after = env.color_mode != ColorMode::Color;
        st.onion_done = onion_after;
        env.run(plan, st, y, x0, x1, 0, 0, 1.0, false, false);
        if !st.onion_done {
            draw_onion(&mut st.accs[0][..span], env.onion, y, x0, x1);
        }

        let out = &mut row[x0 as usize * 4..x1 as usize * 4];
        for (i, a) in st.accs[0][..span].iter().enumerate() {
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
            overlay_onion(out, env.onion, y, x0, x1);
        }
    };

    if span * rows < 16_384 {
        ROW_STATE.with(|cell| {
            let mut st = cell.borrow_mut();
            st.reset(span);
            for (y, row) in buf.chunks_mut(w * 4).enumerate().skip((y0 - base) as usize).take(rows) {
                render_one(&mut st, y as u32 + base, row);
            }
        });
        return;
    }

    buf.par_chunks_mut(w * 4)
        .enumerate()
        .skip((y0 - base) as usize)
        .take(rows)
        .for_each(|(y, row)| {
            ROW_STATE.with(|cell| {
                let mut st = cell.borrow_mut();
                st.reset(span);
                render_one(&mut st, y as u32 + base, row);
            });
        });
}

#[inline(always)]
fn draw_onion(acc: &mut [[f32; 4]], onion: &[OnionEntry], y: u32, x0: u32, x1: u32) {
    for e in onion {
        e.for_each_px(y, x0, x1, |k, tint, a| composite_px(&mut acc[k], BlendMode::Normal, tint, a));
    }
}

/// Papel cebolla sobre una fila RGBA8 no premultiplicada ya convertida.
fn overlay_onion(row: &mut [u8], onion: &[OnionEntry], y: u32, x0: u32, x1: u32) {
    for e in onion {
        e.for_each_px(y, x0, x1, |k, tint, sa| {
            let d = &mut row[k * 4..k * 4 + 4];
            let under = d[3] as f32 / 255.0 * (1.0 - sa);
            let oa = sa + under;
            for c in 0..3 {
                d[c] = to_u8((tint[c] * sa + d[c] as f32 / 255.0 * under) / oa);
            }
            d[3] = to_u8(oa);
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

    pub(super) fn paint(doc: &mut Document, x: u32, y: u32, rgba: [u8; 4]) {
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
        // Before tile is empty (0 bytes); after undo/redo, swap holds at most one packed tile.
        assert_eq!(d.history_bytes, 0);
        assert!(d.undo());
        assert!(d.history_bytes > 0 && d.history_bytes <= TILE_BYTES);
        assert!(d.redo());
        assert_eq!(d.history_bytes, 0);
        assert_eq!(px(&d, 10, 10), [0, 0, 0, 255]);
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
    fn onion_tints_survive_gray_and_mono() {
        for mode in [ColorMode::Gray, ColorMode::Mono] {
            let mut d = Document::new(8, 4);
            d.auto_cel.length = CelLength::OneFrame;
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

    fn sample_vector_stroke(x0: f32, x1: f32, y: f32) -> vector::VectorStroke {
        vector::VectorStroke {
            id: 0,
            points: vec![
                vector::VectorPoint::corner([x0, y], 6.0),
                vector::VectorPoint::corner([x1, y], 6.0),
            ],
            closed: false,
            color: [0, 0, 0, 255],
            preset: crate::brush::BrushPreset::GPen,
            base_size: 6.0,
            params: None,
            fill: None,
            bone_weights: Vec::new(),
        }
    }

    #[test]
    fn clear_active_clears_vector_cel_and_undoes() {
        // Capa vectorial animada.
        let mut d = Document::new(128, 128);
        d.add_vector_layer("Vec anim", true);
        d.set_frame(1);
        let (cel, before, pending) = d.begin_vector_edit(StrokeIntent::Paint).unwrap();
        let mut after = before.clone();
        after.push_stroke(sample_vector_stroke(16.0, 96.0, 64.0));
        d.commit_vector_edit(cel, before, after, pending);
        assert_eq!(d.active_vector_drawing().unwrap().strokes.len(), 1);
        assert!(d.layers[d.active].surface(1).unwrap().allocated_tiles() > 0);

        d.clear_active().unwrap();
        assert!(d.active_vector_drawing().unwrap().strokes.is_empty());
        assert_eq!(d.layers[d.active].surface(1).unwrap().allocated_tiles(), 0);

        assert!(d.undo());
        assert_eq!(d.active_vector_drawing().unwrap().strokes.len(), 1);
        assert!(d.layers[d.active].surface(1).unwrap().allocated_tiles() > 0);

        assert!(d.redo());
        assert!(d.active_vector_drawing().unwrap().strokes.is_empty());
        assert_eq!(d.layers[d.active].surface(1).unwrap().allocated_tiles(), 0);

        // Capa vectorial estática.
        d.add_vector_layer("Vec estática", false);
        let (cel, before, pending) = d.begin_vector_edit(StrokeIntent::Paint).unwrap();
        let mut after = before.clone();
        after.push_stroke(sample_vector_stroke(10.0, 80.0, 40.0));
        d.commit_vector_edit(cel, before, after, pending);
        assert_eq!(d.active_vector_drawing().unwrap().strokes.len(), 1);
        assert!(d.layers[d.active].static_surf.as_ref().unwrap().allocated_tiles() > 0);

        d.clear_active().unwrap();
        assert!(d.active_vector_drawing().unwrap().strokes.is_empty());
        assert_eq!(d.layers[d.active].static_surf.as_ref().unwrap().allocated_tiles(), 0);

        assert!(d.undo());
        assert_eq!(d.active_vector_drawing().unwrap().strokes.len(), 1);
    }
}
