//! Motor de trazo: espaciado, efectores, puntas, textura, espray, pincel doble, variación de color,
//! acumulación en búfer de trazo y composición con opacidad por trazo.

use super::curve::DabInputs;
use super::noise::Rng;
use super::params::{BrushParams, StrokeBlend, TipCycle, TipShape};
use super::stroke_buf::{CompositeCfg, EdgeComp, Rect, StrokeBuf, TexComp, TS};
use super::texture::{paper_texture, texture_lut};
use super::tip::{tip_image, TipImage, TIP_N};
use super::wateredge::compute_edges;
use crate::tiles::Canvas;
use egui::Pos2;

const TSU: u32 = TS as u32;
/// Paso (px) entre rodajas de una cinta de decoración.
const RIBBON_STEP: f32 = 1.0;

// ---------------------------------------------------------------------------------------------
// Gancho de mezcla (lote B)
// ---------------------------------------------------------------------------------------------

/// Lectura de píxeles "tal como está ahora" (capa previa + trazo acumulado) para el gancho de mezcla.
/// Solo conoce las teselas que el trazo ya ha tocado (las del sello actual están garantizadas).
pub trait PixelSource {
    fn sample(&self, x: i32, y: i32) -> [u8; 4];
    /// Copia un rectángulo RGBA (`w*h*4` bytes en `out`); fuera del documento = transparente.
    fn read_rect(&self, x0: i32, y0: i32, w: usize, h: usize, out: &mut [u8]) {
        for j in 0..h {
            for i in 0..w {
                let p = self.sample(x0 + i as i32, y0 + j as i32);
                out[(j * w + i) * 4..(j * w + i) * 4 + 4].copy_from_slice(&p);
            }
        }
    }
}

/// Imagen RGBA (no premultiplicada) que sustituye al color constante del sello: cada píxel toma su
/// color (y, en modo `replace`, su alfa destino) de aquí. Cubre `[x0, x0+w) × [y0, y0+h)`.
#[derive(Clone, Debug)]
pub struct DabPatch {
    pub x0: i32,
    pub y0: i32,
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

/// Datos de un sello que el gancho puede leer y modificar antes de que se estampe.
#[derive(Clone, Debug)]
pub struct DabInfo {
    pub pos: [f32; 2],
    pub diameter: f32,
    /// Rotación de la punta en radianes.
    pub angle: f32,
    /// Alfa del sello (densidad · efectores).
    pub alpha: f32,
    pub color: [u8; 3],
    pub pressure: f32,
    /// Dirección del trazo (vector unitario; (0,0) si aún no hay).
    pub dir: [f32; 2],
    /// Distancia recorrida por el trazo.
    pub distance: f32,
    /// Imagen por píxel opcional (difuminar / dedo / clonar).
    pub patch: Option<DabPatch>,
}

/// Punto de enganche para la mezcla de color / difuminado (lote B): se invoca antes de cada sello.
pub trait DabHook {
    fn before_dab(&mut self, dab: &mut DabInfo, src: &dyn PixelSource);
    /// Región extra (px de documento `[x0,y0,x1,y1)`) que el gancho leerá además del sello (p. ej. el
    /// origen del tampón de clonar): el motor captura sus teselas.
    fn extra_region(&self, _dab: &DabInfo) -> Option<[i32; 4]> {
        None
    }
    fn end_stroke(&mut self) {}
}

struct BufSource<'a> {
    buf: &'a StrokeBuf,
    opacity: f32,
}

impl PixelSource for BufSource<'_> {
    fn sample(&self, x: i32, y: i32) -> [u8; 4] {
        self.buf.sample(x, y, self.opacity)
    }
    fn read_rect(&self, x0: i32, y0: i32, w: usize, h: usize, out: &mut [u8]) {
        self.buf.read_rect(x0, y0, w, h, self.opacity, out)
    }
}

// ---------------------------------------------------------------------------------------------
// Color
// ---------------------------------------------------------------------------------------------

fn rgb_to_hsv(c: [u8; 3]) -> [f32; 3] {
    let (r, g, b) = (c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    let d = mx - mn;
    let h = if d < 1e-6 {
        0.0
    } else if mx == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if mx == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    [h, if mx <= 0.0 { 0.0 } else { d / mx }, mx]
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let (r, g, b) = match i as i32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [(r * 255.0 + 0.5) as u8, (g * 255.0 + 0.5) as u8, (b * 255.0 + 0.5) as u8]
}

fn jitter_color(c: [u8; 3], j: [f32; 3], amount: (f32, f32, f32)) -> [u8; 3] {
    let [h, s, v] = rgb_to_hsv(c);
    hsv_to_rgb(h + j[0] * amount.0, s + j[1] * amount.1, v + j[2] * amount.2)
}

// ---------------------------------------------------------------------------------------------
// Estampado de un sello
// ---------------------------------------------------------------------------------------------

/// Cobertura de borde: antialias de `aa` px y, si `soft > 0`, caída suave (smoothstep) en los
/// últimos `soft` px del radio.
#[inline(always)]
pub fn edge_coverage(radius: f32, dist: f32, aa: f32, soft: f32) -> f32 {
    let hard = ((radius - dist) + aa).clamp(0.0, 1.0);
    if soft <= 0.01 {
        return hard;
    }
    let t = ((radius - dist) / soft).clamp(0.0, 1.0);
    hard * (t * t * (3.0 - 2.0 * t))
}

struct TexDab<'a> {
    mode: super::params::TextureMode,
    tex: &'a super::texture::PaperTex,
    scale: f32,
    lut: &'a [f32; 256],
    density: f32,
}

struct DualDab {
    img: &'static TipImage,
    /// Píxeles de la imagen por píxel de documento.
    k: f32,
    flow: f32,
    subtract: bool,
}

/// Estampa una forma de cobertura `cov(dx, dy)` (relativa al centro) en el búfer de trazo.
#[allow(clippy::too_many_arguments)]
fn stamp_shape<F: Fn(f32, f32) -> f32>(
    buf: &mut StrokeBuf,
    canvas: &mut dyn Canvas,
    cx: f32,
    cy: f32,
    pad: f32,
    alpha: f32,
    color: [u8; 3],
    const_color: bool,
    tex: Option<&TexDab>,
    dual: Option<&DualDab>,
    patch: Option<&DabPatch>,
    cov: F,
) -> Option<Rect> {
    let (w, h) = (buf.w as i32, buf.h as i32);
    let replace = buf.replace;
    let min_x = (cx - pad).floor().max(0.0) as i32;
    let max_x = ((cx + pad).ceil() as i32).min(w - 1);
    let min_y = (cy - pad).floor().max(0.0) as i32;
    let max_y = ((cy + pad).ceil() as i32).min(h - 1);
    if min_x > max_x || min_y > max_y || alpha <= 0.0 {
        return None;
    }
    for ty in (min_y as u32 / TSU)..=(max_y as u32 / TSU) {
        for tx in (min_x as u32 / TSU)..=(max_x as u32 / TSU) {
            let t = buf.ensure(canvas, tx, ty);
            let (tx0, ty0) = ((tx * TSU) as i32, (ty * TSU) as i32);
            let x0 = min_x.max(tx0);
            let x1 = max_x.min(tx0 + TS as i32 - 1);
            let y0 = min_y.max(ty0);
            let y1 = max_y.min(ty0 + TS as i32 - 1);
            for y in y0..=y1 {
                let dy = y as f32 - cy;
                let row = ((y - ty0) as usize) * TS;
                for x in x0..=x1 {
                    let mut c = cov(x as f32 - cx, dy);
                    if c <= 0.002 {
                        continue;
                    }
                    if let Some(td) = tex {
                        let m = td.lut[td.tex.sample(x, y, td.scale) as usize];
                        c = td.mode.apply(c, td.density, m);
                        if c <= 0.002 {
                            continue;
                        }
                    }
                    if let Some(d) = dual {
                        let n = TIP_N as i32;
                        let fx = (x as f32 * d.k) as i32 % n;
                        let fy = (y as f32 * d.k) as i32 % n;
                        let m = d.img.a[(fy as usize) * TIP_N + fx as usize] as f32 * (1.0 / 255.0);
                        c *= if d.subtract { 1.0 - d.flow * m } else { 1.0 - d.flow * (1.0 - m) };
                    }
                    let mut a = (c * alpha).min(1.0);
                    let (mut color, mut pa) = (color, 255u8);
                    if let Some(p) = patch {
                        let (px, py) = (x - p.x0, y - p.y0);
                        if px < 0 || py < 0 || px as usize >= p.w || py as usize >= p.h {
                            continue;
                        }
                        let o = (py as usize * p.w + px as usize) * 4;
                        color = [p.data[o], p.data[o + 1], p.data[o + 2]];
                        pa = p.data[o + 3];
                        if !replace {
                            a *= pa as f32 * (1.0 / 255.0);
                        }
                    }
                    if a <= 0.0005 {
                        continue;
                    }
                    let li = row + (x - tx0) as usize;
                    let ao = t.alpha[li] as f32;
                    let add = a * (65535.0 - ao);
                    let an = ao + add;
                    t.alpha[li] = (an + 0.5).min(65535.0) as u16;
                    let o = li * 3;
                    if ao == 0.0 {
                        t.rgb[o..o + 3].copy_from_slice(&color);
                        if replace {
                            let ta = t.ta.get_or_insert_with(|| Box::new([0; TS * TS]));
                            ta[li] = pa;
                        }
                    } else if replace {
                        // Sobre-composición del destino: el sello nuevo domina (k = a / alfa acumulado).
                        let k = (a * 65535.0 / an).min(1.0);
                        for ch in 0..3 {
                            let old = t.rgb[o + ch] as f32;
                            t.rgb[o + ch] = (old + (color[ch] as f32 - old) * k + 0.5) as u8;
                        }
                        let ta = t.ta.get_or_insert_with(|| Box::new([0; TS * TS]));
                        let old = ta[li] as f32;
                        ta[li] = (old + (pa as f32 - old) * k + 0.5) as u8;
                    } else if !const_color && an > 0.0 {
                        let k = add / an;
                        for ch in 0..3 {
                            let old = t.rgb[o + ch] as f32;
                            t.rgb[o + ch] = (old + (color[ch] as f32 - old) * k + 0.5) as u8;
                        }
                    }
                }
            }
        }
    }
    Some([min_x as u32, min_y as u32, max_x as u32 + 1, max_y as u32 + 1])
}

fn union(a: Option<Rect>, b: Rect) -> Rect {
    match a {
        None => b,
        Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
    }
}

// ---------------------------------------------------------------------------------------------
// Motor
// ---------------------------------------------------------------------------------------------

/// Estado de avance de un trazo (un carril por cada copia simétrica).
#[derive(Clone, Default)]
struct Lane {
    last: [f32; 2],
    last_pressure: f32,
    path_len: f32,
    /// Fracción normalizada (0..1) pendiente hasta el siguiente sello.
    carry: f32,
    /// Paso efectivo (px) del último sello, para integrar espaciado normalizado.
    last_step: f32,
    dir_angle: f32,
    have_dir: bool,
    speed: f32,
    /// Primer sello diferido para puntas que siguen la dirección del trazo.
    pending_first_dab: Option<([f32; 2], f32)>,
}

pub struct StrokeEngine {
    p: BrushParams,
    color: [u8; 3],
    blend: StrokeBlend,
    active: bool,
    buf: StrokeBuf,
    rng: Rng,
    /// Semilla del próximo trazo (se incrementa sola; fíjala para resultados reproducibles).
    pub seed: u32,
    lane: Lane,
    /// Carriles extra (copias simétricas de las reglas): comparten búfer, color y semilla.
    lanes: Vec<Lane>,
    /// Inclinación 0..1 del lápiz (0 si el dispositivo no la informa).
    pub tilt: f32,
    /// Dirección de la inclinación en el documento (radianes); solo cuenta si `tilt` lo permite.
    pub azimuth: f32,
    tip_counter: usize,
    stroke_jitter: [f32; 3],
    dirty: Option<Rect>,
    total: Option<Rect>,
    lut: [f32; 256],
    edge: Option<EdgeComp>,
    hook: Option<Box<dyn DabHook>>,
    /// Modo reemplazo (ver `CompositeCfg::replace`); el llamante lo fija antes de `begin`.
    pub replace: bool,
    /// Velocidad normalizada externa (0..1) desde el estabilizador temporal en pantalla.
    pub external_speed: Option<f32>,
    /// Sellos estampados en el trazo actual (diagnóstico / tests).
    pub dab_count: u32,
}

impl Default for StrokeEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl StrokeEngine {
    pub fn new() -> Self {
        Self {
            p: BrushParams::default(),
            color: [0; 3],
            blend: StrokeBlend::Normal,
            active: false,
            buf: StrokeBuf::default(),
            rng: Rng::new(1),
            seed: 1,
            lane: Lane::default(),
            lanes: Vec::new(),
            tilt: 0.0,
            azimuth: 0.0,
            tip_counter: 0,
            stroke_jitter: [0.0; 3],
            dirty: None,
            total: None,
            lut: [1.0; 256],
            edge: None,
            hook: None,
            replace: false,
            external_speed: None,
            dab_count: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Instala (o quita) el gancho de mezcla; se conserva entre trazos.
    pub fn set_hook(&mut self, hook: Option<Box<dyn DabHook>>) {
        self.hook = hook;
    }

    /// Opacidad de trazo efectiva.
    fn opacity(&self) -> f32 {
        self.p.opacity.clamp(0.0, 1.0)
    }

    /// Empieza un trazo y estampa el primer sello.
    pub fn begin(&mut self, canvas: &mut dyn Canvas, params: &BrushParams, color: [u8; 4], erase: bool, pos: Pos2, pressure: f32) -> Option<Rect> {
        let (w, h) = canvas.size();
        self.buf.reset(w, h);
        self.buf.replace = self.replace;
        self.p = params.clone();
        if self.p.tip.tips.is_empty() {
            self.p.tip.tips.push(TipShape::Round);
        }
        self.blend = if erase {
            StrokeBlend::Erase
        } else if self.p.blend == StrokeBlend::Erase {
            StrokeBlend::Normal
        } else {
            self.p.blend
        };
        self.color = [color[0], color[1], color[2]];
        self.rng = Rng::new(self.seed.wrapping_mul(2_654_435_761).wrapping_add(0x9E37));
        self.seed = self.seed.wrapping_add(1);
        self.stroke_jitter = [self.rng.signed(), self.rng.signed(), self.rng.signed()];
        if self.p.texture.enabled {
            self.lut = texture_lut(&self.p.texture);
        }
        self.edge = None;
        self.external_speed = None;
        self.lane = Lane { last: [pos.x, pos.y], last_pressure: pressure, carry: 1.0, last_step: 1.0, ..Lane::default() };
        self.lanes.clear();
        self.tip_counter = 0;
        self.dirty = None;
        self.total = None;
        self.dab_count = 0;
        self.active = true;
        // Para puntas direccionales (sin cinta), difiere el primer sello hasta conocer la dirección real.
        let defer_first = self.p.tip.follow_direction && self.p.deco.ribbon.is_none() && self.hook.is_none();
        if defer_first {
            self.lane.pending_first_dab = Some(([pos.x, pos.y], pressure));
            return None;
        }
        let step = self.dab(canvas, pos.x, pos.y, pressure, 0.0);
        self.lane.last_step = step.max(0.25);
        self.lane.carry = 1.0;
        self.flush(canvas)
    }

    /// Avanza el trazo hasta `pos` (estampa los sellos intermedios) y recompone la zona tocada.
    pub fn move_to(&mut self, canvas: &mut dyn Canvas, pos: Pos2, pressure: f32) -> Option<Rect> {
        if !self.active {
            return None;
        }
        let (x0, y0) = (self.lane.last[0], self.lane.last[1]);
        let (dx, dy) = (pos.x - x0, pos.y - y0);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-4 {
            self.lane.last_pressure = pressure;
            return None;
        }
        let target = dy.atan2(dx);
        if self.lane.have_dir {
            let mut d = target - self.lane.dir_angle;
            d = (d + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            // Suavizado angular basado en distancia (invariante a la densidad de subdivisión).
            let dir_alpha = 1.0 - (-len / 4.0).exp();
            self.lane.dir_angle += d * dir_alpha;
        } else {
            self.lane.dir_angle = target;
            self.lane.have_dir = true;
        }
        // Si se difirió el primer sello de una punta direccional, estamparlo ahora con dirección real.
        if let Some((fp, fpr)) = self.lane.pending_first_dab.take() {
            let step = self.dab(canvas, fp[0], fp[1], fpr, 0.0);
            self.lane.last_step = step.max(0.25);
            self.lane.carry = 1.0;
        }
        // Velocidad: usar velocidad real temporal del estabilizador cuando esté disponible.
        if let Some(ext) = self.external_speed {
            self.lane.speed = ext.clamp(0.0, 1.0);
        } else {
            self.lane.speed += ((len / 24.0).min(1.5) - self.lane.speed) * 0.3;
        }
        let p0 = self.lane.last_pressure;
        // Integración normalizada del espaciado (estilo Krita KisDistanceInformation):
        // evita huecos o acumulaciones bruscas cuando la presión cambia rápido.
        let mut s = 0.0f32;
        let mut carry = self.lane.carry.max(0.0);
        let mut cur_step = self.lane.last_step.max(0.25);
        while s < len {
            let needed = carry * cur_step;
            if needed <= len - s + 1e-4 {
                s += needed.max(0.0);
                let f = (s / len).clamp(0.0, 1.0);
                let pr = p0 + (pressure - p0) * f;
                let next_step = self.dab(canvas, x0 + dx * f, y0 + dy * f, pr, self.lane.path_len + s).max(0.25);
                cur_step = next_step;
                carry = 1.0;
                if needed < 1e-4 {
                    s += cur_step;
                }
            } else {
                carry -= (len - s) / cur_step;
                s = len;
            }
        }
        self.lane.carry = carry.clamp(0.0, 1.0);
        self.lane.last_step = cur_step;
        self.lane.path_len += len;
        self.lane.last = [pos.x, pos.y];
        self.lane.last_pressure = pressure;
        self.flush(canvas)
    }

    /// Añade un carril (copia simétrica) que empieza en `pos`; devuelve su índice (1..) y la región tocada.
    pub fn add_lane(&mut self, canvas: &mut dyn Canvas, pos: Pos2, pressure: f32) -> (usize, Option<Rect>) {
        if !self.active {
            return (0, None);
        }
        self.lanes.push(Lane { last: [pos.x, pos.y], last_pressure: pressure, carry: 1.0, last_step: 1.0, ..Lane::default() });
        let i = self.lanes.len();
        std::mem::swap(&mut self.lane, &mut self.lanes[i - 1]);
        let step = self.dab(canvas, pos.x, pos.y, pressure, 0.0);
        self.lane.last_step = step.max(0.25);
        self.lane.carry = 1.0;
        std::mem::swap(&mut self.lane, &mut self.lanes[i - 1]);
        (i, self.flush(canvas))
    }

    /// Avanza el carril `lane` (1.. = copias simétricas; 0 = el principal).
    pub fn move_lane(&mut self, canvas: &mut dyn Canvas, lane: usize, pos: Pos2, pressure: f32) -> Option<Rect> {
        if lane == 0 || lane > self.lanes.len() {
            return self.move_to(canvas, pos, pressure);
        }
        std::mem::swap(&mut self.lane, &mut self.lanes[lane - 1]);
        let r = self.move_to(canvas, pos, pressure);
        std::mem::swap(&mut self.lane, &mut self.lanes[lane - 1]);
        r
    }

    /// Termina el trazo: aplica el borde acuoso (si hay) y libera el búfer. Devuelve la región
    /// recompuesta (para `after_stamp`) si hubo cambios.
    pub fn finish(&mut self, canvas: &mut dyn Canvas) -> Option<Rect> {
        if !self.active {
            return None;
        }
        // Si fue un clic estacionario con punta direccional, estampa el punto al soltar.
        if let Some((fp, fpr)) = self.lane.pending_first_dab.take() {
            self.dab(canvas, fp[0], fp[1], fpr, 0.0);
        }
        let mut out = self.flush(canvas);
        if self.p.water_edge.enabled && self.blend != StrokeBlend::Erase && compute_edges(&mut self.buf, &self.p.water_edge) {
            let we = &self.p.water_edge;
            self.edge = Some(EdgeComp { alpha_gain: we.alpha_power * 4.0, value_gain: we.value_power * 0.6 });
            if let Some(r) = self.total {
                let cfg = self.cfg();
                self.buf.composite_rect(canvas, r, &cfg);
                out = Some(r);
            }
        }
        if let Some(h) = self.hook.as_mut() {
            h.end_stroke();
        }
        self.buf.release_all();
        self.active = false;
        out
    }

    /// Cancela el trazo sin recomponer (el llamante restaura la capa).
    pub fn abort(&mut self) {
        self.buf.release_all();
        self.active = false;
    }

    fn cfg(&self) -> CompositeCfg<'_> {
        let t = &self.p.texture;
        let tex = (t.enabled && t.per_stroke).then(|| TexComp {
            mode: t.mode,
            tex: paper_texture(t.kind),
            scale: t.scale.max(0.05),
            lut: &self.lut,
            density: t.density.clamp(0.0, 1.0),
        });
        CompositeCfg { replace: self.replace, blend: self.blend, opacity: self.opacity(), tex, edge: self.edge }
    }

    fn flush(&mut self, canvas: &mut dyn Canvas) -> Option<Rect> {
        let r = self.dirty.take()?;
        let cfg = self.cfg();
        self.buf.composite_rect(canvas, r, &cfg);
        self.total = Some(union(self.total, r));
        Some(r)
    }

    /// Captura las teselas que cubren `[x0,y0,x1,y1)` (recortado al documento) para poder leerlas.
    fn ensure_region(&mut self, canvas: &mut dyn Canvas, r: [i32; 4]) {
        let (w, h) = (self.buf.w as i32, self.buf.h as i32);
        let (x0, y0, x1, y1) = (r[0].max(0), r[1].max(0), r[2].min(w), r[3].min(h));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        for ty in (y0 as u32 / TSU)..=((y1 - 1) as u32 / TSU) {
            for tx in (x0 as u32 / TSU)..=((x1 - 1) as u32 / TSU) {
                self.buf.ensure(canvas, tx, ty);
            }
        }
    }

    fn next_tip(&mut self) -> TipShape {
        let n = self.p.tip.tips.len();
        let i = match self.p.tip.cycle {
            TipCycle::Sequential => {
                self.tip_counter += 1;
                (self.tip_counter - 1) % n
            }
            TipCycle::Random => (self.rng.next_u32() as usize) % n,
        };
        self.p.tip.tips[i]
    }

    /// Estampa un sello (o las partículas del espray) y devuelve la distancia hasta el siguiente.
    fn dab(&mut self, canvas: &mut dyn Canvas, x: f32, y: f32, pressure: f32, dist: f32) -> f32 {
        let inp = DabInputs { pressure: pressure.clamp(0.0, 1.0), tilt: self.tilt, velocity: self.lane.speed.clamp(0.0, 1.0) };
        let p = &self.p;
        let size_f = p.size_fx.factor(&inp, self.rng.next_f32());
        let taper = if p.taper_start > 0.0 {
            let t = (dist / p.taper_start).clamp(0.0, 1.0);
            p.taper_min + (1.0 - p.taper_min) * (t * t * (3.0 - 2.0 * t))
        } else {
            1.0
        };
        let diameter = (p.size * size_f * taper).max(0.35);
        let thick = (p.tip.thickness * p.thickness_fx.factor(&inp, self.rng.next_f32())).clamp(0.05, 1.0);
        let mut flow = p.flow * p.flow_fx.factor(&inp, self.rng.next_f32()) * p.opacity_fx.factor(&inp, self.rng.next_f32());
        let tex_density = p.texture.density * p.texture_fx.factor(&inp, self.rng.next_f32());
        let rot_rand = if p.tip.random_rotation > 0.0 { self.rng.signed() * p.tip.random_rotation * std::f32::consts::PI } else { 0.0 };
        let follow = p.tip.follow_direction && self.lane.have_dir;
        let tilt_angle = if p.tip.follow_tilt && self.tilt > crate::pen::TILT_MIN { self.azimuth } else { 0.0 };
        let mut angle = p.tip.rotation.to_radians() + rot_rand + if follow { self.lane.dir_angle } else { 0.0 } + tilt_angle;
        let step = if p.deco.ribbon.is_some() { RIBBON_STEP } else { p.step_px(diameter) };
        if p.adjust_flow_by_interval && flow < 0.999 && p.deco.ribbon.is_none() {
            let ref_step = (diameter * 0.10).max(0.5);
            let ratio = (step / ref_step).clamp(0.1, 4.0);
            flow = 1.0 - (1.0 - flow.clamp(0.0, 1.0)).powf(ratio);
        }
        let spray = p.spray.clone();
        let hardness = p.hardness.clamp(0.0, 1.0);
        let texture_on = p.texture.enabled && !p.texture.per_stroke;
        let (tex_kind, tex_scale) = (p.texture.kind, p.texture.scale.max(0.05));
        let tex_mode = p.texture.mode;
        let dual = p.dual.clone();
        let opacity = self.opacity();
        let spray_density = p.spray.density * p.spray_density_fx.factor(&inp, self.rng.next_f32());
        let jit = p.jitter.clone();
        let deco = p.deco.clone();

        // Color con variación.
        let mut color = self.color;
        if jit.is_active() {
            let j = if jit.per_stroke { self.stroke_jitter } else { [self.rng.signed(), self.rng.signed(), self.rng.signed()] };
            color = jitter_color(color, j, (jit.hue, jit.saturation, jit.value));
        }
        let tip = self.next_tip();
        let mut flow = flow.clamp(0.0, 1.0);
        let mut diameter = diameter;
        let (mut x, mut y) = (x, y);
        if deco.scatter > 0.0 {
            // Dispersión aleatoria del sello (decoración).
            let a = self.rng.next_f32() * std::f32::consts::TAU;
            let rr = diameter * deco.scatter * 0.5 * self.rng.next_f32().sqrt();
            x += a.cos() * rr;
            y += a.sin() * rr;
        }
        let pad_guess = diameter * 0.71 + 2.0;

        // Gancho de mezcla.
        let mut patch: Option<DabPatch> = None;
        let has_hook = self.hook.is_some();
        if has_hook {
            // Garantiza que las teselas del sello estén capturadas para poder muestrearlas.
            self.ensure_region(canvas, [(x - pad_guess).floor() as i32, (y - pad_guess).floor() as i32, (x + pad_guess).ceil() as i32 + 1, (y + pad_guess).ceil() as i32 + 1]);
            let mut info = DabInfo {
                pos: [x, y],
                diameter,
                angle,
                alpha: flow,
                color,
                pressure,
                dir: if self.lane.have_dir { [self.lane.dir_angle.cos(), self.lane.dir_angle.sin()] } else { [0.0, 0.0] },
                distance: dist,
                patch: None,
            };
            if let Some(mut h) = self.hook.take() {
                if let Some(r) = h.extra_region(&info) {
                    self.ensure_region(canvas, r);
                }
                h.before_dab(&mut info, &BufSource { buf: &self.buf, opacity });
                self.hook = Some(h);
            }
            x = info.pos[0];
            y = info.pos[1];
            diameter = info.diameter;
            angle = info.angle;
            flow = info.alpha.clamp(0.0, 1.0);
            color = info.color;
            patch = info.patch.take();
        }
        let patch_ref = patch.as_ref();

        let const_color = !has_hook && (!jit.is_active() || jit.per_stroke);
        let tex = texture_on.then(|| TexDab { mode: tex_mode, tex: paper_texture(tex_kind), scale: tex_scale, lut: &self.lut, density: tex_density.clamp(0.0, 1.0) });
        let dual_dab = dual.enabled.then(|| DualDab {
            img: tip_image(dual.tip),
            k: TIP_N as f32 / dual.size.max(2.0),
            flow: dual.flow.clamp(0.0, 1.0),
            subtract: dual.subtract,
        });
        self.dab_count += 1;
        let tex_ref = tex.as_ref();
        let dual_ref = dual_dab.as_ref();

        let rect = if let Some(kind) = deco.ribbon {
            // Cinta: el patrón se evalúa a lo largo del recorrido en rodajas de 1 px (sin huecos).
            let rr = diameter * 0.5;
            let period = if deco.period > 0.5 { deco.period } else { kind.auto_period(diameter) };
            let ang = if self.lane.have_dir { self.lane.dir_angle } else { 0.0 };
            let (cs, sn) = (ang.cos(), ang.sin());
            if !self.lane.have_dir {
                // Sin dirección aún (primer sello): no se estampa para evitar una rodaja mal orientada.
                None
            } else {
                stamp_shape(&mut self.buf, canvas, x, y, rr + 2.0, flow, color, const_color, tex_ref, dual_ref, patch_ref, move |dx, dy| {
                    let a = dx * cs + dy * sn;
                    if !(-0.5..0.5).contains(&a) {
                        return 0.0;
                    }
                    kind.coverage(dist + a, -dx * sn + dy * cs, rr, period)
                })
            }
        } else if spray.enabled {
            // Espray: partículas distribuidas en el disco del sello.
            let r = diameter * 0.5;
            let pr0 = (spray.particle_size * 0.5).max(0.4);
            let n = ((spray_density.clamp(0.0, 1.0) * (r * r) / (pr0 * pr0)).round() as usize).clamp(1, 400);
            let e = if spray.bias >= 0.0 { 0.5 + spray.bias } else { 0.5 / (1.0 - 2.0 * spray.bias) };
            let mut dirty: Option<Rect> = None;
            for _ in 0..n {
                let rr = r * self.rng.next_f32().powf(e);
                let a = self.rng.next_f32() * std::f32::consts::TAU;
                let pr = (pr0 * (1.0 - spray.size_random * self.rng.next_f32())).max(0.35);
                let (px, py) = (x + a.cos() * rr, y + a.sin() * rr);
                let rect = stamp_shape(&mut self.buf, canvas, px, py, pr + 1.5, flow, color, const_color, tex_ref, dual_ref, patch_ref, move |dx, dy| {
                    edge_coverage(pr, (dx * dx + dy * dy).sqrt(), 0.5, 0.0)
                });
                if let Some(rc) = rect {
                    dirty = Some(union(dirty, rc));
                }
            }
            dirty
        } else {
            let r = diameter * 0.5;
            let (cs, sn) = (angle.cos(), angle.sin());
            match tip {
                TipShape::Round => {
                    let soft = (1.0 - hardness) * r;
                    let inv_thick = 1.0 / thick;
                    let outer_r = r + 0.75;
                    let outer_r2 = outer_r * outer_r;
                    let inner_r = (r - soft - 0.75).max(0.0);
                    let inner_r2 = inner_r * inner_r;
                    let dab_flow = if diameter < 1.2 {
                        flow * (diameter / 1.2).clamp(0.18, 1.0)
                    } else {
                        flow
                    };
                    stamp_shape(&mut self.buf, canvas, x, y, r + 1.5, dab_flow, color, const_color, tex_ref, dual_ref, patch_ref, move |dx, dy| {
                        let u = dx * cs + dy * sn;
                        let v = (-dx * sn + dy * cs) * inv_thick;
                        let d2 = u * u + v * v;
                        if d2 > outer_r2 {
                            return 0.0;
                        }
                        if inner_r > 0.0 && d2 <= inner_r2 {
                            return 1.0;
                        }
                        edge_coverage(r, d2.sqrt(), 0.5, soft)
                    })
                }
                TipShape::Gauss => stamp_shape(&mut self.buf, canvas, x, y, r * 1.6 + 2.0, flow, color, const_color, tex_ref, dual_ref, patch_ref, move |dx, dy| {
                    let u = dx * cs + dy * sn;
                    let v = (-dx * sn + dy * cs) / thick;
                    let ratio = (u * u + v * v) / (r * r).max(1.0);
                    if ratio <= 2.5 {
                        (-2.5 * ratio).exp()
                    } else {
                        0.0
                    }
                }),
                TipShape::Quad => stamp_shape(&mut self.buf, canvas, x, y, r + 2.0, flow, color, const_color, tex_ref, dual_ref, patch_ref, move |dx, dy| {
                    let u = dx * cs + dy * sn;
                    let v = (-dx * sn + dy * cs) / thick;
                    let n = (u * u + v * v).sqrt() / r.max(0.25);
                    if n >= 1.0 {
                        0.0
                    } else {
                        (1.0 - n) * (1.0 - n)
                    }
                }),
                TipShape::Square => stamp_shape(&mut self.buf, canvas, x, y, r * 1.42 + 2.0, flow, color, const_color, tex_ref, dual_ref, patch_ref, move |dx, dy| {
                    let u = dx * cs + dy * sn;
                    let v = -dx * sn + dy * cs;
                    let sd = (u.abs() - r).max(v.abs() - (r * thick).max(0.8));
                    (0.75 - sd).clamp(0.0, 1.0)
                }),
                TipShape::Pattern(t) => {
                    let img = super::decoration::pattern_image(t);
                    let rr = r.max(0.25);
                    stamp_shape(&mut self.buf, canvas, x, y, r * 1.42 + 2.0, flow, color, const_color, tex_ref, dual_ref, patch_ref, move |dx, dy| {
                        let u = (dx * cs + dy * sn) / rr;
                        let v = (-dx * sn + dy * cs) / (rr * thick);
                        if u.abs() > 1.05 || v.abs() > 1.05 {
                            return 0.0;
                        }
                        img.sample(u, v)
                    })
                }
                TipShape::Image(t) => {
                    let img = tip_image(t);
                    let rr = r.max(0.25);
                    stamp_shape(&mut self.buf, canvas, x, y, r * 1.42 + 2.0, flow, color, const_color, tex_ref, dual_ref, patch_ref, move |dx, dy| {
                        let u = (dx * cs + dy * sn) / rr;
                        let v = (-dx * sn + dy * cs) / (rr * thick);
                        if u.abs() > 1.05 || v.abs() > 1.05 {
                            return 0.0;
                        }
                        img.sample(u, v)
                    })
                }
            }
        };
        if let Some(rc) = rect {
            self.dirty = Some(union(self.dirty, rc));
        }
        step
    }
}
