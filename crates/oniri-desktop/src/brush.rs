use crate::brush_engine::presets::params_for;
use crate::brush_engine::{BrushParams, StrokeEngine};
use crate::tiles::Canvas;
use eframe::egui;
use oniri_brush_core::StrokeStabilizerCore;
use serde::{Deserialize, Serialize};

/// Grupos de subherramientas.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BrushGroup {
    Pluma,
    Lapiz,
    Acuarela,
    Tinta,
    Aerografo,
    Goma,
    /// Pintura gruesa (óleo, gouache, mezcla).
    Gruesa,
    /// Decoración (patrones, fondos, ropa, líneas decorativas).
    Decoracion,
}

impl BrushGroup {
    pub const ALL: [BrushGroup; 8] = [Self::Pluma, Self::Lapiz, Self::Acuarela, Self::Tinta, Self::Aerografo, Self::Goma, Self::Gruesa, Self::Decoracion];
    pub fn name(self) -> &'static str {
        match self {
            Self::Pluma => "Pluma",
            Self::Lapiz => "Lápiz",
            Self::Acuarela => "Acuarela",
            Self::Tinta => "Tinta",
            Self::Aerografo => "Aerógrafo",
            Self::Goma => "Goma",
            Self::Gruesa => "Pintura gruesa",
            Self::Decoracion => "Decoración",
        }
    }
    /// Etiqueta corta para las pestañas.
    pub fn short(self) -> &'static str {
        match self {
            Self::Acuarela => "Acuar.",
            Self::Aerografo => "Aeróg.",
            Self::Gruesa => "Gruesa",
            Self::Decoracion => "Decor.",
            g => g.name(),
        }
    }
}

/// Presets de pincel integrados.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum BrushPreset {
    GPen,
    MaruPen,
    TexturedPen,
    Calligraphy,
    Pencil,
    Airbrush,
    HardEraser,
    SoftEraser,
    // Lápiz
    PencilCsp,
    MechPencil,
    Charcoal,
    Crayon,
    Pastel,
    Chalk,
    // Pluma
    RealGPen,
    NibPen,
    RoughPen,
    Marker,
    FlatMarker,
    // Acuarela
    RoundWatercolor,
    FlatWatercolor,
    SoftBleed,
    WetWash,
    WateryBrush,
    // Tinta
    BrushPen,
    DryInk,
    // Aerógrafo
    Spray,
    Droplets,
    NoiseSpray,
    // Goma
    KneadedEraser,
    // Pintura gruesa
    MixBrush,
    Gouache,
    DryGouache,
    OilPaint,
    ThickOil,
    Pointillism,
    PaintApply,
    // Decoración
    Deco(crate::brush_engine::decoration::DecoPreset),
}

impl BrushPreset {
    pub const ALL: [BrushPreset; 37] = [
        Self::GPen, Self::RealGPen, Self::NibPen, Self::MaruPen, Self::TexturedPen, Self::RoughPen, Self::Calligraphy, Self::Marker, Self::FlatMarker,
        Self::Pencil, Self::PencilCsp, Self::MechPencil, Self::Charcoal, Self::Crayon, Self::Pastel, Self::Chalk,
        Self::RoundWatercolor, Self::FlatWatercolor, Self::SoftBleed, Self::WetWash, Self::WateryBrush,
        Self::BrushPen, Self::DryInk,
        Self::Airbrush, Self::Spray, Self::Droplets, Self::NoiseSpray,
        Self::HardEraser, Self::SoftEraser, Self::KneadedEraser,
        Self::MixBrush, Self::Gouache, Self::DryGouache, Self::OilPaint, Self::ThickOil, Self::Pointillism, Self::PaintApply,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Self::GPen => "Plumilla G (Inking)",
            Self::MaruPen => "Plumilla Maru (Detalle)",
            Self::TexturedPen => "Plumilla Rugosa (Gasa)",
            Self::Calligraphy => "Caligráfico (Plumilla 30°)",
            Self::Pencil => "Lápiz Grafito (HB)",
            Self::Airbrush => "Aerógrafo suave",
            Self::HardEraser => "Borrador Duro",
            Self::SoftEraser => "Borrador Suave",
            Self::PencilCsp => "Lápiz",
            Self::MechPencil => "Portaminas",
            Self::Charcoal => "Carboncillo",
            Self::Crayon => "Crayón",
            Self::Pastel => "Pastel",
            Self::Chalk => "Tiza",
            Self::RealGPen => "Pluma G real",
            Self::NibPen => "Plumilla",
            Self::RoughPen => "Pluma áspera",
            Self::Marker => "Rotulador",
            Self::FlatMarker => "Marcador plano",
            Self::RoundWatercolor => "Acuarela redonda",
            Self::FlatWatercolor => "Acuarela plana",
            Self::SoftBleed => "Difuminado suave",
            Self::WetWash => "Lavado húmedo",
            Self::WateryBrush => "Pincel aguado",
            Self::BrushPen => "Pincel-pluma",
            Self::DryInk => "Tinta seca",
            Self::Spray => "Espray",
            Self::Droplets => "Gotas",
            Self::NoiseSpray => "Ruido",
            Self::KneadedEraser => "Goma maleable",
            Self::MixBrush => "Pincel de mezcla",
            Self::Gouache => "Gouache",
            Self::DryGouache => "Gouache seco",
            Self::OilPaint => "Óleo",
            Self::ThickOil => "Óleo grueso",
            Self::Pointillism => "Puntillismo",
            Self::PaintApply => "Pintar y aplicar",
            Self::Deco(d) => d.name(),
        }
    }

    pub fn group(&self) -> BrushGroup {
        use BrushGroup as G;
        match self {
            Self::GPen | Self::MaruPen | Self::TexturedPen | Self::Calligraphy | Self::RealGPen | Self::NibPen | Self::RoughPen | Self::Marker | Self::FlatMarker => G::Pluma,
            Self::Pencil | Self::PencilCsp | Self::MechPencil | Self::Charcoal | Self::Crayon | Self::Pastel | Self::Chalk => G::Lapiz,
            Self::RoundWatercolor | Self::FlatWatercolor | Self::SoftBleed | Self::WetWash | Self::WateryBrush => G::Acuarela,
            Self::BrushPen | Self::DryInk => G::Tinta,
            Self::Airbrush | Self::Spray | Self::Droplets | Self::NoiseSpray => G::Aerografo,
            Self::HardEraser | Self::SoftEraser | Self::KneadedEraser => G::Goma,
            Self::MixBrush | Self::Gouache | Self::DryGouache | Self::OilPaint | Self::ThickOil | Self::Pointillism | Self::PaintApply => G::Gruesa,
            Self::Deco(_) => G::Decoracion,
        }
    }

    pub fn icon(&self) -> &'static str {
        match self.group() {
            BrushGroup::Pluma => "✒",
            BrushGroup::Lapiz => "✏",
            BrushGroup::Acuarela => "🖌",
            BrushGroup::Tinta => "🖋",
            BrushGroup::Aerografo => "💨",
            BrushGroup::Goma => "🧼",
            BrushGroup::Gruesa => "🎨",
            BrushGroup::Decoracion => "❖",
        }
    }

    pub fn is_eraser(&self) -> bool {
        self.group() == BrushGroup::Goma
    }
}

/// Configuración de un pincel: preset activo + todos sus parámetros (`Deref` a `BrushParams`:
/// `settings.size`, `settings.stabilization`… siguen funcionando).
#[derive(Clone, Debug)]
pub struct BrushSettings {
    pub preset: BrushPreset,
    pub params: BrushParams,
}

impl std::ops::Deref for BrushSettings {
    type Target = BrushParams;
    fn deref(&self) -> &BrushParams {
        &self.params
    }
}
impl std::ops::DerefMut for BrushSettings {
    fn deref_mut(&mut self) -> &mut BrushParams {
        &mut self.params
    }
}

impl Default for BrushSettings {
    fn default() -> Self {
        Self::from_preset(BrushPreset::GPen)
    }
}

impl BrushSettings {
    pub fn from_preset(preset: BrushPreset) -> Self {
        Self { preset, params: params_for(preset) }
    }
}

/// Gestor de sesión de trazo: estabilizador + motor de pincel.
pub struct StrokeTracker {
    pub stabilizer: StrokeStabilizerCore,
    pub engine: StrokeEngine,
}

impl Default for StrokeTracker {
    fn default() -> Self {
        Self { stabilizer: StrokeStabilizerCore::new(), engine: StrokeEngine::new() }
    }
}

impl StrokeTracker {
    /// Inicia el estabilizador (el motor se inicia con `engine.begin`).
    pub fn begin(&mut self, pos: egui::Pos2, pressure: f32) {
        self.stabilizer.begin_stroke(pos.x, pos.y, pressure);
    }

    /// Inicia el estabilizador con marca de tiempo monótona en microsegundos.
    pub fn begin_timed(&mut self, pos: egui::Pos2, pressure: f32, time_us: u64) {
        self.stabilizer.begin_stroke_timed(pos.x, pos.y, pressure, time_us);
    }

    pub fn reset(&mut self) {
        if self.engine.is_active() {
            self.engine.abort();
        }
    }
}

/// Pinta un trazo completo (polilínea con presión) con el motor sobre `canvas`. Lo usa la vista previa.
pub fn render_polyline(canvas: &mut dyn Canvas, params: &BrushParams, color: [u8; 4], erase: bool, pts: &[(egui::Pos2, f32)]) {
    let Some(&(p0, pr0)) = pts.first() else { return };
    let mut e = StrokeEngine::new();
    e.seed = 7;
    e.begin(canvas, params, color, erase, p0, pr0);
    for &(p, pr) in &pts[1..] {
        e.move_to(canvas, p, pr);
    }
    e.finish(canvas);
}

/// Cobertura de borde: antialias de `aa` px y, si `soft > 0`, caída suave (smoothstep) en los
/// últimos `soft` px del radio.
#[inline(always)]
fn edge_coverage(radius: f32, dist: f32, aa: f32, soft: f32) -> f32 {
    let hard = ((radius - dist) + aa).clamp(0.0, 1.0);
    if soft <= 0.01 {
        return hard;
    }
    let t = ((radius - dist) / soft).clamp(0.0, 1.0);
    hard * (t * t * (3.0 - 2.0 * t))
}

/// Renderiza un dab nativo de alta velocidad directamente en el búfer de píxeles
#[allow(dead_code)]
pub fn stamp_preset_dab(
    canvas: &mut dyn Canvas,
    cx: f32,
    cy: f32,
    diameter: f32,
    alpha_mul: f32,
    color: [u8; 4],
    preset: BrushPreset,
    hardness: f32,
) -> Option<[u32; 4]> {
    stamp_dab(canvas, cx, cy, diameter, alpha_mul, color, preset, hardness, preset.is_eraser())
}

/// Como `stamp_preset_dab` pero con `erase` explícito (al editar una máscara el pincel revela =
/// borra la ocultación, y el borrador oculta = pinta ocultación opaca).
#[allow(clippy::too_many_arguments)]
pub fn stamp_dab(
    canvas: &mut dyn Canvas,
    cx: f32,
    cy: f32,
    diameter: f32,
    alpha_mul: f32,
    color: [u8; 4],
    preset: BrushPreset,
    hardness: f32,
    erase: bool,
) -> Option<[u32; 4]> {
    let (doc_w, doc_h) = canvas.size();
    let radius = (diameter * 0.5).max(0.25);
    // Dureza: 1.0 = borde nítido (solo antialias); menor = borde difuminado proporcional al radio.
    let soft = (1.0 - hardness.clamp(0.0, 1.0)) * radius;
    let pad = (radius + 2.0).ceil();
    let min_x = (cx - pad).floor().max(0.0) as u32;
    let max_x = (cx + pad).ceil().min(doc_w as f32 - 1.0) as u32;
    let min_y = (cy - pad).floor().max(0.0) as u32;
    let max_y = (cy + pad).ceil().min(doc_h as f32 - 1.0) as u32;

    if min_x > max_x || min_y > max_y {
        return None;
    }

    let r_sq = radius * radius;
    let [sr, sg, sb, sa] = color;
    let is_eraser = erase;
    let rect = [min_x, min_y, max_x + 1, max_y + 1];

    // El borrador no crea teselas: sobre zonas vacías no hay nada que borrar.
    canvas.for_each_chunk_mut(rect, !is_eraser, &mut |buffer, stride, ox, oy, area| {
    for y in area[1]..area[3] {
        let dy = y as f32 - cy;
        let dy_sq = dy * dy;
        let row_start = ((y - oy) as usize * stride) * 4;

        for x in area[0]..area[2] {
            let dx = x as f32 - cx;
            let dist_sq = dx * dx + dy_sq;

            let coverage = match preset {
                BrushPreset::GPen | BrushPreset::MaruPen => {
                    if dist_sq <= r_sq + radius {
                        let dist = dist_sq.sqrt();
                        edge_coverage(radius, dist, 0.75, soft)
                    } else {
                        0.0
                    }
                }
                BrushPreset::TexturedPen => {
                    if dist_sq <= (radius + 1.5) * (radius + 1.5) {
                        let dist = dist_sq.sqrt();
                        let angle = dy.atan2(dx);
                        let jitter = (angle * 7.0).sin() * (radius * 0.22).min(2.0);
                        ((radius + jitter - dist) + 0.65).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                }
                BrushPreset::Calligraphy => {
                    // Cincel rotado 45°
                    let rx = (dx + dy) * 0.70710678;
                    let ry = (-dx + dy) * 0.70710678;
                    let half_w = radius;
                    let half_h = (radius * 0.28).max(0.8);
                    let dist_x = rx.abs() - half_w;
                    let dist_y = ry.abs() - half_h;
                    let sd = dist_x.max(dist_y);
                    (0.75 - sd).clamp(0.0, 1.0)
                }
                BrushPreset::Pencil => {
                    if dist_sq <= r_sq {
                        let dist = dist_sq.sqrt();
                        let norm = dist / radius;
                        let falloff = 1.0 - norm * norm;
                        let grain = (((x * 73 + y * 179) & 0xFF) as f32) / 255.0;
                        (falloff * (0.65 + 0.35 * grain)).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                }
                BrushPreset::Airbrush => {
                    let ratio = dist_sq / r_sq.max(1.0);
                    if ratio <= 2.5 {
                        (-2.5 * ratio).exp().clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                }
                BrushPreset::HardEraser => {
                    if dist_sq <= r_sq + radius {
                        let dist = dist_sq.sqrt();
                        edge_coverage(radius, dist, 0.8, soft)
                    } else {
                        0.0
                    }
                }
                BrushPreset::SoftEraser => {
                    if dist_sq <= r_sq {
                        let dist = dist_sq.sqrt();
                        let norm = dist / radius;
                        (1.0 - norm).powi(2)
                    } else {
                        0.0
                    }
                }
                _ => {
                    if dist_sq <= r_sq + radius {
                        edge_coverage(radius, dist_sq.sqrt(), 0.75, soft)
                    } else {
                        0.0
                    }
                }
            };

            if coverage <= 0.001 {
                continue;
            }

            let idx = row_start + ((x - ox) as usize) * 4;

            if is_eraser {
                let erase_amount = (coverage * alpha_mul * 255.0) as u32;
                let cur_a = buffer[idx + 3] as u32;
                let new_a = cur_a.saturating_sub(erase_amount);
                buffer[idx + 3] = new_a as u8;
                if new_a == 0 {
                    buffer[idx] = 0;
                    buffer[idx + 1] = 0;
                    buffer[idx + 2] = 0;
                }
            } else {
                let alpha = ((sa as f32) * coverage * alpha_mul) as u32;
                if alpha > 0 {
                    let da = buffer[idx + 3] as u32;
                    let out_a = alpha + da * (255 - alpha) / 255;
                    if out_a > 0 {
                        let dr = buffer[idx] as u32;
                        let dg = buffer[idx + 1] as u32;
                        let db = buffer[idx + 2] as u32;

                        buffer[idx] =
                            ((sr as u32 * alpha + dr * da * (255 - alpha) / 255) / out_a) as u8;
                        buffer[idx + 1] =
                            ((sg as u32 * alpha + dg * da * (255 - alpha) / 255) / out_a) as u8;
                        buffer[idx + 2] =
                            ((sb as u32 * alpha + db * da * (255 - alpha) / 255) / out_a) as u8;
                        buffer[idx + 3] = out_a as u8;
                    }
                }
            }
        }
    }
    });

    Some(rect)
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::{FlatCanvas, TiledSurface};

    #[test]
    fn first_dab_is_visible() {
        // El primer sello (presión 1) debe verse: al menos el 30 % del tamaño, no 0.5 px.
        let g = BrushSettings::from_preset(BrushPreset::GPen);
        let (w, h) = (64u32, 64u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let mut e = StrokeEngine::new();
        e.begin(&mut FlatCanvas { buf: &mut buf, w, h }, &g.params, [0, 0, 0, 255], false, egui::pos2(32.0, 32.0), 1.0);
        assert!(buf[((32 * w + 32) * 4 + 3) as usize] > 200);
        assert!(buf[((32 * w + 33) * 4 + 3) as usize] > 100, "radio inicial");
    }

    #[test]
    fn hardness_softens_edge() {
        let w = 64;
        let h = 64;
        let mut hard = vec![0u8; (w * h * 4) as usize];
        let mut soft = vec![0u8; (w * h * 4) as usize];
        stamp_preset_dab(&mut FlatCanvas { buf: &mut hard, w, h }, 32.0, 32.0, 30.0, 1.0, [0, 0, 0, 255], BrushPreset::GPen, 1.0);
        stamp_preset_dab(&mut FlatCanvas { buf: &mut soft, w, h }, 32.0, 32.0, 30.0, 1.0, [0, 0, 0, 255], BrushPreset::GPen, 0.1);
        // A 12 px del centro (radio 15): duro = opaco, suave = parcialmente transparente.
        let i = ((32 * w + 44) * 4 + 3) as usize;
        assert_eq!(hard[i], 255);
        assert!(soft[i] < 200, "{}", soft[i]);
        // El centro sigue opaco en ambos.
        let c = ((32 * w + 32) * 4 + 3) as usize;
        assert_eq!(soft[c], 255);
    }

    #[test]
    fn test_presets_evaluation() {
        // Más presión = trazo más ancho.
        let g = BrushSettings::from_preset(BrushPreset::GPen);
        let width = |pr: f32| {
            let (w, h) = (96u32, 64u32);
            let mut buf = vec![0u8; (w * h * 4) as usize];
            let mut c = FlatCanvas { buf: &mut buf, w, h };
            render_polyline(&mut c, &g.params, [0, 0, 0, 255], false, &[(egui::pos2(10.0, 32.0), pr), (egui::pos2(80.0, 32.0), pr)]);
            (0..h).filter(|&y| buf[((y * w + 60) * 4 + 3) as usize] > 128).count()
        };
        assert!(width(1.0) > width(0.2));
    }

    #[test]
    fn all_presets_paint() {
        for p in BrushPreset::ALL {
            let s = BrushSettings::from_preset(p);
            let (w, h) = (160u32, 80u32);
            let mut buf = vec![0u8; (w * h * 4) as usize];
            for px in buf.chunks_exact_mut(4) {
                px.copy_from_slice(&[200, 200, 200, 255]);
            }
            let mut c = FlatCanvas { buf: &mut buf, w, h };
            let mut prm = s.params.clone();
            prm.size = prm.size.min(30.0);
            render_polyline(&mut c, &prm, [20, 30, 120, 255], p.is_eraser(), &[(egui::pos2(15.0, 40.0), 0.8), (egui::pos2(80.0, 30.0), 0.9), (egui::pos2(145.0, 40.0), 0.8)]);
            let changed = buf.chunks_exact(4).filter(|px| px != &[200, 200, 200, 255]).count();
            assert!(changed > 20, "{:?} no pinta ({changed})", p);
        }
    }

    #[test]
    fn test_stamp_preset_dab() {
        let w = 64;
        let h = 64;
        let mut buffer = vec![0u8; (w * h * 4) as usize];

        let dirty = stamp_preset_dab(
            &mut FlatCanvas { buf: &mut buffer, w, h },
            32.0,
            32.0,
            12.0,
            1.0,
            [255, 0, 0, 255],
            BrushPreset::GPen,
            1.0,
        );
        assert!(dirty.is_some());

        let i = ((32 * w + 32) * 4) as usize;
        assert!(buffer[i] > 230 && buffer[i + 3] > 230);

        // Mismo sello sobre teselas dispersas: solo se reservan las teselas tocadas.
        let mut tiled = TiledSurface::new(256, 256);
        stamp_preset_dab(&mut tiled, 32.0, 32.0, 12.0, 1.0, [255, 0, 0, 255], BrushPreset::GPen, 1.0);
        assert_eq!(tiled.allocated_tiles(), 1);
        assert_eq!(tiled.pixel(32, 32)[0], 255);
        // El borrador no reserva teselas nuevas.
        stamp_preset_dab(&mut tiled, 200.0, 200.0, 12.0, 1.0, [0, 0, 0, 255], BrushPreset::HardEraser, 1.0);
        assert_eq!(tiled.allocated_tiles(), 1);
    }
}
