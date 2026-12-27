//! Claves de movimiento de una pista (fase 5a): posición, escala, giro, ancla y opacidad por
//! frame, con la curva de cada tramo.
//!
//! * `eval` es pura: sin claves devuelve la identidad; antes de la primera y después de la última
//!   se mantiene el valor extremo; entre dos claves manda la curva de la clave que EMPIEZA el tramo.
//! * Las claves van en la pista y son independientes de los cels: mover cels no las mueve; insertar
//!   o quitar frames sí las desplaza (ver `anim_move.rs`).
//! * Solo la opacidad se aplica al componer (se multiplica en `render_rows`). La transformación
//!   (pos / escala / giro / ancla) se guarda y se evalúa, pero NO se dibuja hasta la fase 5b.
//!
//! Convenciones para la fase 5b: `pos` es un desplazamiento en píxeles de documento (identidad =
//! `[0, 0]`); `anchor` es el centro de giro y escala, en píxeles de documento; la transformación
//! de un punto `p` es `anchor + pos + R(rot) · S(scale) · (p - anchor)`.
use super::{Document, HistoryEntry, MAX_FRAME, MIN_START_FRAME};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound;

/// Claves que admite una pista (el resto se descarta al cargar un archivo ajeno).
pub const MAX_MOTION_KEYS: usize = 20_000;
/// Límites de los valores al cargar o editar (evitan NaN, infinitos y desbordes).
const MAX_POS: f32 = 1.0e7;
const MAX_SCALE: f32 = 1.0e4;
const MAX_ROT: f32 = 1.0e5;

/// Las combinaciones que quitan capas con claves se rechazan: las claves se perderían.
pub const MERGE_REFUSED: &str = "Hay capas con claves de movimiento: bórralas antes de combinar (o usa «Combinar visibles en una capa nueva», que conserva las originales)";

pub type MotionMap = BTreeMap<i32, MotionKey>;

/// Curva del tramo que empieza en una clave. El formato guarda el nombre de la variante; las
/// variantes originales (`Hold`, `Linear`, `Smooth`) conservan exactamente su representación JSON.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Ease {
    /// Mantiene el valor de la clave hasta la siguiente (escalón).
    Hold,
    #[default]
    Linear,
    /// Salida y llegada suaves (`smoothstep`).
    Smooth,
    QuadIn,
    QuadOut,
    QuadInOut,
    CubicIn,
    CubicOut,
    CubicInOut,
    SineInOut,
    BackOut,
    ElasticOut,
    BounceOut,
    /// Clásica estilo Animate (-100..=100; negativo acelera, positivo frena).
    Classic(i8),
    /// Curva Bézier cúbica CSS/Krita: `[x1, y1, x2, y2]` con `x1, x2` en `0..=1`.
    CubicBezier([f32; 4]),
}

impl Ease {
    /// Curvas rápidas básicas (como los tres botones rápidos de CSP).
    pub const ALL: [Ease; 3] = [Ease::Hold, Ease::Linear, Ease::Smooth];

    /// Catálogo completo de preajustes con nombre.
    pub const PRESETS: [Ease; 13] = [
        Ease::Hold,
        Ease::Linear,
        Ease::Smooth,
        Ease::QuadIn,
        Ease::QuadOut,
        Ease::QuadInOut,
        Ease::CubicIn,
        Ease::CubicOut,
        Ease::CubicInOut,
        Ease::SineInOut,
        Ease::BackOut,
        Ease::ElasticOut,
        Ease::BounceOut,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Ease::Hold => "Mantener",
            Ease::Linear => "Lineal",
            Ease::Smooth => "Suave",
            Ease::QuadIn => "Cuadrática (Entrada)",
            Ease::QuadOut => "Cuadrática (Salida)",
            Ease::QuadInOut => "Cuadrática (E/S)",
            Ease::CubicIn => "Cúbica (Entrada)",
            Ease::CubicOut => "Cúbica (Salida)",
            Ease::CubicInOut => "Cúbica (E/S)",
            Ease::SineInOut => "Senoidal (E/S)",
            Ease::BackOut => "Rebote atrás (Salida)",
            Ease::ElasticOut => "Elástica (Salida)",
            Ease::BounceOut => "Rebote (Salida)",
            Ease::Classic(_) => "Clásica (Fuerza)",
            Ease::CubicBezier(_) => "Bézier cúbica",
        }
    }

    /// Color de la clave en la línea de tiempo (como Clip Studio: amarillo, verde y azul,
    /// más violeta para Penner/Clásica y cian para Bézier cúbica).
    pub fn color(self) -> [u8; 3] {
        match self {
            Ease::Hold => [236, 200, 70],
            Ease::Linear => [110, 205, 140],
            Ease::Smooth => [100, 160, 240],
            Ease::CubicBezier(_) => [80, 210, 230],
            _ => [176, 132, 245],
        }
    }

    /// Acota parámetros de `Classic` y `CubicBezier`.
    pub fn sanitized(self) -> Self {
        match self {
            Ease::Classic(s) => Ease::Classic(s.clamp(-100, 100)),
            Ease::CubicBezier([x1, y1, x2, y2]) => {
                let fx = |v: f32, d: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { d };
                let fy = |v: f32, d: f32| if v.is_finite() { v.clamp(-3.0, 4.0) } else { d };
                Ease::CubicBezier([fx(x1, 0.25), fy(y1, 0.1), fx(x2, 0.25), fy(y2, 1.0)])
            }
            other => other,
        }
    }

    /// Avance eficaz para el avance lineal `t` (`0..=1`) del tramo (puede sobrepasar `0..=1` en
    /// `BackOut`, `ElasticOut` o `CubicBezier`).
    #[inline]
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Hold => 0.0,
            Ease::Linear => t,
            Ease::Smooth => t * t * (3.0 - 2.0 * t),
            Ease::QuadIn => t * t,
            Ease::QuadOut => 1.0 - (1.0 - t) * (1.0 - t),
            Ease::QuadInOut => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(2) * 0.5
                }
            }
            Ease::CubicIn => t * t * t,
            Ease::CubicOut => 1.0 - (1.0 - t).powi(3),
            Ease::CubicInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) * 0.5
                }
            }
            Ease::SineInOut => -(std::f32::consts::PI * t).cos() * 0.5 + 0.5,
            Ease::BackOut => {
                const C1: f32 = 1.70158;
                const C3: f32 = C1 + 1.0;
                1.0 + C3 * (t - 1.0).powi(3) + C1 * (t - 1.0).powi(2)
            }
            Ease::ElasticOut => {
                if t <= 0.0 {
                    0.0
                } else if t >= 1.0 {
                    1.0
                } else {
                    2.0_f32.powf(-10.0 * t) * ((t * 10.0 - 0.75) * (std::f32::consts::TAU / 3.0)).sin() + 1.0
                }
            }
            Ease::BounceOut => {
                const N1: f32 = 7.5625;
                const D1: f32 = 2.75;
                if t < 1.0 / D1 {
                    N1 * t * t
                } else if t < 2.0 / D1 {
                    let u = t - 1.5 / D1;
                    N1 * u * u + 0.75
                } else if t < 2.5 / D1 {
                    let u = t - 2.25 / D1;
                    N1 * u * u + 0.9375
                } else {
                    let u = t - 2.625 / D1;
                    N1 * u * u + 0.984375
                }
            }
            Ease::Classic(s) => {
                let k = (s.clamp(-100, 100) as f32) / 100.0;
                if k >= 0.0 {
                    1.0 - (1.0 - t).powf(1.0 + 2.0 * k)
                } else {
                    t.powf(1.0 + 2.0 * (-k))
                }
            }
            Ease::CubicBezier([x1, y1, x2, y2]) => {
                oniri_brush_core::f_curve::solve_cubic_bezier_y(0.0, 0.0, x1.clamp(0.0, 1.0), y1, x2.clamp(0.0, 1.0), y2, 1.0, 1.0, t)
            }
        }
    }
}

/// Matriz afín 2D `[a, b, c, d, tx, ty]`:
/// `x' = a*x + b*y + tx`, `y' = c*x + d*y + ty`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat2D(pub [f32; 6]);

impl Mat2D {
    pub const IDENTITY: Mat2D = Mat2D([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    #[inline]
    pub fn is_identity(&self) -> bool {
        let [a, b, c, d, tx, ty] = self.0;
        (a - 1.0).abs() < 1e-5 && b.abs() < 1e-5 && c.abs() < 1e-5 && (d - 1.0).abs() < 1e-5 && tx.abs() < 1e-4 && ty.abs() < 1e-4
    }

    /// Matriz afín de `s`: `anchor + pos + R(rot) · S(scale) · (p - anchor)`.
    #[inline]
    pub fn from_motion(s: MotionState) -> Self {
        if s.transform_is_identity() {
            return Self::IDENTITY;
        }
        let (sn, cs) = s.rot.sin_cos();
        let a = cs * s.scale[0];
        let b = -sn * s.scale[1];
        let c = sn * s.scale[0];
        let d = cs * s.scale[1];
        let tx = s.anchor[0] + s.pos[0] - (a * s.anchor[0] + b * s.anchor[1]);
        let ty = s.anchor[1] + s.pos[1] - (c * s.anchor[0] + d * s.anchor[1]);
        Self([a, b, c, d, tx, ty])
    }

    /// Composición `parent(child(p))`.
    #[inline]
    pub fn mul(p: Self, ch: Self) -> Self {
        let [a0, b0, c0, d0, tx0, ty0] = p.0;
        let [a1, b1, c1, d1, tx1, ty1] = ch.0;
        Self([
            a0 * a1 + b0 * c1,
            a0 * b1 + b0 * d1,
            c0 * a1 + d0 * c1,
            c0 * b1 + d0 * d1,
            a0 * tx1 + b0 * ty1 + tx0,
            c0 * tx1 + d0 * ty1 + ty0,
        ])
    }

    #[inline]
    pub fn inverse(&self) -> Option<Self> {
        let [a, b, c, d, tx, ty] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det.abs() < 1e-8 {
            return None;
        }
        let inv = 1.0 / det;
        let na = d * inv;
        let nb = -b * inv;
        let nc = -c * inv;
        let nd = a * inv;
        let ntx = -(na * tx + nb * ty);
        let nty = -(nc * tx + nd * ty);
        Some(Self([na, nb, nc, nd, ntx, nty]))
    }

    #[inline]
    pub fn apply(&self, p: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d, tx, ty] = self.0;
        [a * p[0] + b * p[1] + tx, c * p[0] + d * p[1] + ty]
    }

    /// Transforma el rectángulo origen `r` con margen de 1 px para bilineal y lo recorta al lienzo.
    pub fn transform_rect_clamped(&self, r: super::Rect, w: u32, h: u32) -> Option<super::Rect> {
        if r[2] <= r[0] || r[3] <= r[1] {
            return None;
        }
        let (x0, y0, x1, y1) = (r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32);
        let corners = [self.apply([x0, y0]), self.apply([x1, y0]), self.apply([x1, y1]), self.apply([x0, y1])];
        let minx = (corners.iter().map(|c| c[0]).fold(f32::MAX, f32::min).floor() - 1.0).max(0.0);
        let miny = (corners.iter().map(|c| c[1]).fold(f32::MAX, f32::min).floor() - 1.0).max(0.0);
        let maxx = (corners.iter().map(|c| c[0]).fold(f32::MIN, f32::max).ceil() + 1.0).min(w as f32);
        let maxy = (corners.iter().map(|c| c[1]).fold(f32::MIN, f32::max).ceil() + 1.0).min(h as f32);
        if maxx <= minx || maxy <= miny {
            None
        } else {
            Some([minx as u32, miny as u32, maxx as u32, maxy as u32])
        }
    }
}

/// Curvas propias de cada propiedad. Reservado para la fase 5c: hoy ninguna pantalla lo escribe,
/// pero `eval` ya lo respeta y se guarda solo si algo lo usa (el formato no cambia al añadirlo).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EaseOver {
    pub pos: Option<Ease>,
    pub scale: Option<Ease>,
    pub rot: Option<Ease>,
    pub anchor: Option<Ease>,
    pub opacity: Option<Ease>,
}

impl EaseOver {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionKey {
    pub pos: [f32; 2],
    pub scale: [f32; 2],
    /// Radianes, sin normalizar (permite varias vueltas).
    pub rot: f32,
    pub anchor: [f32; 2],
    /// Multiplica la opacidad de la capa (`0..=1`).
    pub opacity: f32,
    /// Curva del tramo que EMPIEZA en esta clave.
    pub ease: Ease,
    #[serde(skip_serializing_if = "EaseOver::is_empty")]
    pub over: EaseOver,
}

impl Default for MotionKey {
    fn default() -> Self {
        MotionState::IDENTITY.key(Ease::Linear)
    }
}

/// Valor evaluado en un frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionState {
    pub pos: [f32; 2],
    pub scale: [f32; 2],
    pub rot: f32,
    pub anchor: [f32; 2],
    pub opacity: f32,
}

impl MotionState {
    pub const IDENTITY: MotionState = MotionState { pos: [0.0; 2], scale: [1.0; 2], rot: 0.0, anchor: [0.0; 2], opacity: 1.0 };

    /// La transformación no mueve nada (la opacidad no cuenta).
    #[allow(dead_code)] // lo usará el compositor de la fase 5b
    pub fn transform_is_identity(&self) -> bool {
        self.pos == [0.0; 2] && self.scale == [1.0; 2] && self.rot == 0.0
    }

    /// Clave con este valor.
    pub fn key(&self, ease: Ease) -> MotionKey {
        MotionKey { pos: self.pos, scale: self.scale, rot: self.rot, anchor: self.anchor, opacity: self.opacity, ease, over: EaseOver::default() }
    }
}

impl MotionKey {
    fn state(&self) -> MotionState {
        MotionState { pos: self.pos, scale: self.scale, rot: self.rot, anchor: self.anchor, opacity: self.opacity }
    }

    /// Acota los valores a rangos finitos y razonables.
    pub fn sanitized(mut self) -> Self {
        fn fix(v: f32, lo: f32, hi: f32, default: f32) -> f32 {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                default
            }
        }
        for v in self.pos.iter_mut().chain(self.anchor.iter_mut()) {
            *v = fix(*v, -MAX_POS, MAX_POS, 0.0);
        }
        for v in self.scale.iter_mut() {
            *v = fix(*v, -MAX_SCALE, MAX_SCALE, 1.0);
        }
        self.rot = fix(self.rot, -MAX_ROT, MAX_ROT, 0.0);
        self.opacity = fix(self.opacity, 0.0, 1.0, 1.0);
        self.ease = self.ease.sanitized();
        self.over.pos = self.over.pos.map(Ease::sanitized);
        self.over.scale = self.over.scale.map(Ease::sanitized);
        self.over.rot = self.over.rot.map(Ease::sanitized);
        self.over.anchor = self.over.anchor.map(Ease::sanitized);
        self.over.opacity = self.over.opacity.map(Ease::sanitized);
        self
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t)]
}

/// Clave anterior (o igual) a `frame` y, si hay, la siguiente con el avance lineal del tramo.
/// Antes de la primera clave devuelve la primera sola (se mantiene su valor).
#[inline]
fn locate(m: &MotionMap, frame: i32) -> Option<(&MotionKey, Option<(&MotionKey, f32)>)> {
    let prev = m.range(..=frame).next_back();
    let next = m.range((Bound::Excluded(frame), Bound::Unbounded)).next();
    match (prev, next) {
        (None, None) => None,
        (None, Some((_, k))) => Some((k, None)),
        (Some((_, a)), None) => Some((a, None)),
        (Some((fa, a)), Some((fb, b))) => {
            // En i64: los extremos de i32 no desbordan.
            let t = (frame as i64 - *fa as i64) as f64 / (*fb as i64 - *fa as i64) as f64;
            Some((a, Some((b, t as f32))))
        }
    }
}

/// Valor de las claves en `frame`. Sin claves, la identidad.
pub fn eval(m: &MotionMap, frame: i32) -> MotionState {
    let Some((a, next)) = locate(m, frame) else { return MotionState::IDENTITY };
    let Some((b, t)) = next else { return a.state() };
    let base = a.ease.apply(t);
    let e = |over: Option<Ease>| over.map_or(base, |ov| ov.apply(t));
    MotionState {
        pos: lerp2(a.pos, b.pos, e(a.over.pos)),
        scale: lerp2(a.scale, b.scale, e(a.over.scale)),
        rot: lerp(a.rot, b.rot, e(a.over.rot)),
        anchor: lerp2(a.anchor, b.anchor, e(a.over.anchor)),
        opacity: lerp(a.opacity, b.opacity, e(a.over.opacity)).clamp(0.0, 1.0),
    }
}

/// Solo la opacidad (lo que necesita el compositor): `1.0` sin claves, sin evaluar nada más.
#[inline]
pub fn opacity_at(m: &MotionMap, frame: i32) -> f32 {
    if m.is_empty() {
        return 1.0;
    }
    let Some((a, next)) = locate(m, frame) else { return 1.0 };
    match next {
        None => a.opacity,
        Some((b, t)) => lerp(a.opacity, b.opacity, a.over.opacity.unwrap_or(a.ease).apply(t)).clamp(0.0, 1.0),
    }
}

/// Descarta lo inválido: frames fuera de la línea de tiempo, valores no finitos y exceso de claves.
pub fn sanitize(m: &mut MotionMap) {
    m.retain(|f, _| (MIN_START_FRAME..=MAX_FRAME).contains(f));
    for k in m.values_mut() {
        *k = k.sanitized();
    }
    while m.len() > MAX_MOTION_KEYS {
        m.pop_last();
    }
}

/// Memoria aproximada de un mapa de claves (para el historial).
pub fn bytes(m: &MotionMap) -> usize {
    m.len() * (std::mem::size_of::<MotionKey>() + std::mem::size_of::<i32>() + 16)
}

/// Desplaza `d` frames las claves desde `from` (insertar frames). `false`: alguna saldría de la
/// línea de tiempo y no se toca nada.
pub fn shift_from(m: &mut MotionMap, from: i32, d: i32) -> bool {
    if !can_shift(m, from, d) {
        return false;
    }
    let tail = m.split_off(&from);
    for (k, v) in tail {
        m.insert(k + d, v);
    }
    true
}

/// ¿Caben las claves desde `from` desplazadas `d` frames?
pub fn can_shift(m: &MotionMap, from: i32, d: i32) -> bool {
    m.range(from..).next_back().is_none_or(|(k, _)| (*k as i64 + d as i64) <= MAX_FRAME as i64)
}

/// Quita los frames `a..b` (`b` excluido): las claves de dentro desaparecen y las posteriores
/// retroceden.
pub fn remove_range(m: &mut MotionMap, a: i32, b: i32) {
    if b <= a {
        return;
    }
    let tail = m.split_off(&b);
    let _ = m.split_off(&a);
    for (k, v) in tail {
        m.insert(k - (b - a), v);
    }
}

/// Cambio del lienzo que afecta a las claves. Las medidas son las del lienzo ANTERIOR.
#[derive(Clone, Copy, Debug)]
pub enum CanvasMap {
    /// Tamaño del lienzo o recorte: el contenido se desplaza.
    Offset(i32, i32),
    /// Cambio de resolución.
    Scale(f32, f32),
    /// Giro horario de `q` cuartos de vuelta (`1..=3`).
    Rotate(i32, u32, u32),
    /// Volteo (horizontal si `true`).
    Flip(bool, u32, u32),
}

/// Lleva las claves al lienzo transformado: `anchor` es un punto; `pos`, un vector. La
/// conjugación de la transformación por un giro de 90° intercambia los ejes de la escala y deja
/// el ángulo; por un volteo cambia el signo del ángulo.
pub fn map_canvas(m: &mut MotionMap, op: CanvasMap) {
    for k in m.values_mut() {
        match op {
            CanvasMap::Offset(dx, dy) => {
                k.anchor = [k.anchor[0] + dx as f32, k.anchor[1] + dy as f32];
            }
            CanvasMap::Scale(sx, sy) => {
                k.anchor = [k.anchor[0] * sx, k.anchor[1] * sy];
                k.pos = [k.pos[0] * sx, k.pos[1] * sy];
            }
            CanvasMap::Rotate(q, w, h) => {
                let (w, h) = (w as f32, h as f32);
                let (p, a) = (k.pos, k.anchor);
                match q.rem_euclid(4) {
                    1 => {
                        k.pos = [-p[1], p[0]];
                        k.anchor = [h - a[1], a[0]];
                    }
                    2 => {
                        k.pos = [-p[0], -p[1]];
                        k.anchor = [w - a[0], h - a[1]];
                    }
                    3 => {
                        k.pos = [p[1], -p[0]];
                        k.anchor = [a[1], w - a[0]];
                    }
                    _ => {}
                }
                if q.rem_euclid(2) == 1 {
                    k.scale = [k.scale[1], k.scale[0]];
                }
            }
            CanvasMap::Flip(horizontal, w, h) => {
                if horizontal {
                    k.pos[0] = -k.pos[0];
                    k.anchor[0] = w as f32 - k.anchor[0];
                } else {
                    k.pos[1] = -k.pos[1];
                    k.anchor[1] = h as f32 - k.anchor[1];
                }
                k.rot = -k.rot;
            }
        }
        *k = k.sanitized();
    }
}

/// Claves seleccionadas (id de capa → frames).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MotionSel {
    tracks: BTreeMap<u32, BTreeSet<i32>>,
}

impl MotionSel {
    pub fn single(layer: u32, frame: i32) -> Self {
        let mut s = Self::default();
        s.add(layer, frame);
        s
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.tracks.values().map(BTreeSet::len).sum()
    }

    pub fn add(&mut self, layer: u32, frame: i32) {
        self.tracks.entry(layer).or_default().insert(frame);
    }

    pub fn remove(&mut self, layer: u32, frame: i32) {
        if let Some(s) = self.tracks.get_mut(&layer) {
            s.remove(&frame);
            if s.is_empty() {
                self.tracks.remove(&layer);
            }
        }
    }

    pub fn toggle(&mut self, layer: u32, frame: i32) {
        if self.contains(layer, frame) {
            self.remove(layer, frame);
        } else {
            self.add(layer, frame);
        }
    }

    pub fn contains(&self, layer: u32, frame: i32) -> bool {
        self.tracks.get(&layer).is_some_and(|s| s.contains(&frame))
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, i32)> + '_ {
        self.tracks.iter().flat_map(|(l, s)| s.iter().map(move |f| (*l, *f)))
    }

    pub fn frames(&self, layer: u32) -> impl Iterator<Item = i32> + '_ {
        self.tracks.get(&layer).into_iter().flat_map(|s| s.iter().copied())
    }

    /// Conserva solo las claves que `keep` acepta (capas o frames que ya no existen).
    pub fn retain(&mut self, mut keep: impl FnMut(u32, i32) -> bool) {
        self.tracks.retain(|l, s| {
            s.retain(|f| keep(*l, *f));
            !s.is_empty()
        });
    }

    pub fn clear(&mut self) {
        self.tracks.clear();
    }

    /// Selecciona las claves de `layer` con frame en `a..=b` (recuadro).
    pub fn add_range(&mut self, layer: u32, keys: impl Iterator<Item = i32>) {
        for f in keys {
            self.add(layer, f);
        }
    }
}

/// Estado de edición en vivo de una clave (campos numéricos): `(capa, claves antes del gesto)`.
pub(super) type MotionGesture = Option<(u32, MotionMap)>;

impl Document {
    fn motion_layer(&self, layer: u32) -> Result<usize, &'static str> {
        let i = self.layers.iter().position(|l| l.id == layer).ok_or("La capa no existe")?;
        if self.layers[i].paper.is_some() {
            return Err("El papel no admite claves de movimiento");
        }
        if self.is_locked(i) {
            return Err("La capa está bloqueada");
        }
        Ok(i)
    }

    fn motion_guard(&self) -> Result<(), &'static str> {
        if self.is_stroking() {
            Err("Hay un trazo en curso")
        } else if self.is_transforming() || self.is_liquifying() {
            Err("Termina la transformación o el licuado en curso")
        } else {
            Ok(())
        }
    }

    /// Aplica varias ediciones (índice de capa, mapa nuevo) como UN paso de historial. `false`:
    /// nada cambió.
    fn motion_commit(&mut self, edits: Vec<(usize, MotionMap)>) -> bool {
        let mut entries = Vec::new();
        for (i, mut after) in edits {
            sanitize(&mut after);
            let l = &mut self.layers[i];
            if l.motion == after {
                continue;
            }
            let before = std::mem::replace(&mut l.motion, after.clone());
            entries.push(HistoryEntry::Motion { layer_id: l.id, before, after });
        }
        let entry = match entries.len() {
            0 => return false,
            1 => entries.pop().unwrap(),
            _ => HistoryEntry::Batch(entries),
        };
        self.push_history(entry);
        self.mark_all_dirty();
        true
    }

    /// Cierra la edición en vivo de una clave y la deja como un paso de historial.
    pub fn motion_close(&mut self) {
        let Some((id, before)) = self.motion_gesture.take() else { return };
        let Some(l) = self.layers.iter().find(|l| l.id == id) else { return };
        if l.motion != before {
            let after = l.motion.clone();
            self.push_history(HistoryEntry::Motion { layer_id: id, before, after });
        }
    }

    #[allow(dead_code)] // lo usan las pruebas
    pub fn motion_gesture_active(&self) -> bool {
        self.motion_gesture.is_some()
    }

    /// Restaura las claves de una capa al deshacer / rehacer.
    pub(super) fn motion_restore(&mut self, layer_id: u32, keys: &MotionMap) {
        if let Some(i) = self.layers.iter().position(|l| l.id == layer_id) {
            self.layers[i].motion = keys.clone();
            self.active = i;
            self.mark_all_dirty();
        }
    }

    /// Valor de las claves de la capa `idx` en el frame actual (identidad sin claves).
    #[allow(dead_code)] // lo usará la fase 5b
    pub fn motion_state(&self, idx: usize) -> MotionState {
        self.layers.get(idx).map_or(MotionState::IDENTITY, |l| eval(&l.motion, self.frame))
    }

    /// Pone una clave en `frame` con lo que la capa ya muestra ahí (no cambia el aspecto). Si ya
    /// hay una, no hace nada (`Ok(false)`).
    pub fn motion_add_key(&mut self, layer: u32, frame: i32) -> Result<bool, &'static str> {
        self.motion_guard()?;
        self.motion_close();
        let i = self.motion_layer(layer)?;
        if !(MIN_START_FRAME..=MAX_FRAME).contains(&frame) {
            return Err("Frame fuera de la línea de tiempo");
        }
        let l = &self.layers[i];
        if l.motion.contains_key(&frame) {
            return Ok(false);
        }
        if l.motion.len() >= MAX_MOTION_KEYS {
            return Err("La pista tiene demasiadas claves");
        }
        // El tramo nuevo conserva la curva del que parte. Si es la primera clave, ancla al centro del lienzo.
        let ease = l.motion.range(..frame).next_back().map_or(Ease::Linear, |(_, k)| k.ease);
        let mut m = l.motion.clone();
        let mut state = eval(&l.motion, frame);
        if l.motion.is_empty() {
            state.anchor = [self.width as f32 * 0.5, self.height as f32 * 0.5];
        }
        m.insert(frame, state.key(ease));
        Ok(self.motion_commit(vec![(i, m)]))
    }

    /// Cuánto se puede desplazar la selección: `df` acotado para que ninguna clave salga de la
    /// línea de tiempo.
    pub fn motion_clamp_delta(&self, sel: &MotionSel, df: i32) -> i32 {
        let (lo, hi) = sel.iter().fold((i32::MAX, i32::MIN), |(lo, hi), (_, f)| (lo.min(f), hi.max(f)));
        if lo > hi {
            return 0;
        }
        let min = (MIN_START_FRAME as i64 - lo as i64) as i32;
        let max = (MAX_FRAME as i64 - hi as i64) as i32;
        df.clamp(min, max)
    }

    /// Mueve (o copia, con `copy`) las claves seleccionadas `df` frames. Las que caen sobre una clave
    /// no seleccionada la sustituyen. Devuelve la selección en su sitio nuevo, o `None` si no cambió
    /// nada. Un solo paso de historial.
    pub fn motion_move(&mut self, sel: &MotionSel, df: i32, copy: bool) -> Result<Option<MotionSel>, &'static str> {
        self.motion_guard()?;
        self.motion_close();
        let df = self.motion_clamp_delta(sel, df);
        if df == 0 {
            return Ok(None);
        }
        let mut edits = Vec::new();
        let mut out = MotionSel::default();
        for layer in sel.tracks.keys() {
            let i = self.motion_layer(*layer)?;
            let l = &self.layers[i];
            let picked: Vec<(i32, MotionKey)> = sel.frames(*layer).filter_map(|f| l.motion.get(&f).map(|k| (f, *k))).collect();
            let mut m = l.motion.clone();
            if !copy {
                for (f, _) in &picked {
                    m.remove(f);
                }
            }
            for (f, k) in &picked {
                m.insert(f + df, *k);
                out.add(*layer, f + df);
            }
            edits.push((i, m));
        }
        Ok(self.motion_commit(edits).then_some(out))
    }

    /// Borra las claves seleccionadas. `Ok(false)`: no había ninguna.
    pub fn motion_delete(&mut self, sel: &MotionSel) -> Result<bool, &'static str> {
        self.motion_guard()?;
        self.motion_close();
        let mut edits = Vec::new();
        for layer in sel.tracks.keys() {
            let i = self.motion_layer(*layer)?;
            let mut m = self.layers[i].motion.clone();
            for f in sel.frames(*layer) {
                m.remove(&f);
            }
            edits.push((i, m));
        }
        Ok(self.motion_commit(edits))
    }

    /// Cambia la curva de las claves seleccionadas.
    pub fn motion_set_ease(&mut self, sel: &MotionSel, ease: Ease) -> Result<bool, &'static str> {
        self.motion_guard()?;
        self.motion_close();
        let mut edits = Vec::new();
        for layer in sel.tracks.keys() {
            let i = self.motion_layer(*layer)?;
            let mut m = self.layers[i].motion.clone();
            for f in sel.frames(*layer) {
                if let Some(k) = m.get_mut(&f) {
                    k.ease = ease;
                    // Elegir una curva a mano sustituye las de cada propiedad.
                    k.over = EaseOver::default();
                }
            }
            edits.push((i, m));
        }
        Ok(self.motion_commit(edits))
    }

    /// Edita en vivo una clave (campos numéricos del inspector). Varias llamadas seguidas
    /// forman un gesto: se ve al momento y entra en el historial al llamar a `motion_close`.
    pub fn motion_edit_key(&mut self, layer: u32, frame: i32, edit: impl FnOnce(&mut MotionKey)) {
        if self.motion_guard().is_err() {
            return;
        }
        let Ok(i) = self.motion_layer(layer) else { return };
        let Some(old) = self.layers[i].motion.get(&frame).copied() else { return };
        let mut new = old;
        edit(&mut new);
        let new = new.sanitized();
        if new == old {
            return;
        }
        if self.motion_gesture.as_ref().is_some_and(|(id, _)| *id != layer) {
            self.motion_close();
        }
        if self.motion_gesture.is_none() {
            self.motion_gesture = Some((layer, self.layers[i].motion.clone()));
        }
        self.layers[i].motion.insert(frame, new);
        self.mark_all_dirty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(op: f32, ease: Ease) -> MotionKey {
        MotionKey { opacity: op, ease, ..MotionKey::default() }
    }

    fn map(keys: &[(i32, f32, Ease)]) -> MotionMap {
        keys.iter().map(|&(f, o, e)| (f, key(o, e))).collect()
    }

    #[test]
    fn no_keys_is_identity() {
        let m = MotionMap::new();
        for f in [i32::MIN, -5, 0, 1, i32::MAX] {
            assert_eq!(eval(&m, f), MotionState::IDENTITY);
            assert_eq!(opacity_at(&m, f), 1.0);
        }
    }

    #[test]
    fn extremes_hold_and_negative_frames() {
        let m = map(&[(-10, 0.2, Ease::Linear), (10, 0.8, Ease::Linear)]);
        assert_eq!(opacity_at(&m, i32::MIN), 0.2);
        assert_eq!(opacity_at(&m, -11), 0.2);
        assert_eq!(opacity_at(&m, 11), 0.8);
        assert_eq!(opacity_at(&m, i32::MAX), 0.8);
        assert!((opacity_at(&m, 0) - 0.5).abs() < 1e-6);
        assert!((opacity_at(&m, -5) - 0.35).abs() < 1e-6);
        // Una sola clave: constante en todas partes.
        let one = map(&[(3, 0.4, Ease::Smooth)]);
        assert_eq!((opacity_at(&one, i32::MIN), opacity_at(&one, 3), opacity_at(&one, i32::MAX)), (0.4, 0.4, 0.4));
    }

    #[test]
    fn hold_linear_and_smooth_segments() {
        let m = map(&[(0, 0.0, Ease::Hold), (10, 1.0, Ease::Linear), (20, 0.0, Ease::Smooth), (30, 1.0, Ease::Linear)]);
        assert_eq!(opacity_at(&m, 9), 0.0);
        assert_eq!(opacity_at(&m, 10), 1.0);
        assert!((opacity_at(&m, 15) - 0.5).abs() < 1e-6);
        // smoothstep: simétrica y más lenta en los extremos que la lineal.
        assert!((opacity_at(&m, 25) - 0.5).abs() < 1e-6);
        let smooth = Ease::Smooth.apply(0.2);
        assert!(smooth < 0.2, "la salida suave arranca más despacio que la lineal");
        assert!((opacity_at(&m, 22) - smooth).abs() < 1e-6);
        // El final de un tramo coincide con el valor de la clave siguiente.
        assert_eq!(opacity_at(&m, 30), 1.0);
    }

    #[test]
    fn extreme_keys_do_not_overflow() {
        let m: MotionMap = [(i32::MIN, key(0.0, Ease::Linear)), (i32::MAX, key(1.0, Ease::Linear))].into_iter().collect();
        assert!((opacity_at(&m, 0) - 0.5).abs() < 1e-3);
        assert_eq!(opacity_at(&m, i32::MIN), 0.0);
        assert_eq!(opacity_at(&m, i32::MAX), 1.0);
        let s = eval(&m, i32::MAX - 1);
        assert!(s.opacity.is_finite() && s.opacity > 0.99);
    }

    #[test]
    fn transform_and_per_property_overrides_evaluate() {
        let mut a = MotionKey { pos: [0.0, 0.0], rot: 0.0, scale: [1.0, 1.0], ..MotionKey::default() };
        let b = MotionKey { pos: [10.0, -20.0], rot: 6.0, scale: [3.0, 2.0], anchor: [4.0, 4.0], ..MotionKey::default() };
        let m: MotionMap = [(0, a), (10, b)].into_iter().collect();
        let s = eval(&m, 5);
        assert_eq!((s.pos, s.scale, s.anchor), ([5.0, -10.0], [2.0, 1.5], [2.0, 2.0]));
        assert!((s.rot - 3.0).abs() < 1e-6, "el giro no se normaliza");
        a.over.pos = Some(Ease::Hold);
        let m: MotionMap = [(0, a), (10, b)].into_iter().collect();
        let s = eval(&m, 5);
        assert_eq!(s.pos, [0.0, 0.0]);
        assert_eq!(s.scale, [2.0, 1.5]);
    }

    #[test]
    fn shifting_and_removing_frames() {
        let mut m = map(&[(2, 0.1, Ease::Linear), (6, 0.2, Ease::Linear), (9, 0.3, Ease::Linear)]);
        assert!(shift_from(&mut m, 6, 3));
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), vec![2, 9, 12]);
        remove_range(&mut m, 8, 10);
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), vec![2, 10]);
        let mut edge = map(&[(MAX_FRAME, 0.5, Ease::Linear)]);
        assert!(!shift_from(&mut edge, 0, 1));
        assert!(edge.contains_key(&MAX_FRAME));
    }

    #[test]
    fn canvas_maps_are_invertible() {
        let mut k = MotionKey { pos: [3.0, -7.0], anchor: [10.0, 20.0], scale: [2.0, 3.0], rot: 0.5, ..MotionKey::default() };
        k.opacity = 0.5;
        let orig: MotionMap = [(1, k)].into_iter().collect();
        let (w, h) = (100u32, 60u32);
        let mut m = orig.clone();
        map_canvas(&mut m, CanvasMap::Rotate(1, w, h));
        let r = m[&1];
        assert_eq!((r.pos, r.anchor, r.scale, r.rot), ([7.0, 3.0], [40.0, 10.0], [3.0, 2.0], 0.5));
        map_canvas(&mut m, CanvasMap::Rotate(3, h, w));
        assert_eq!(m, orig);
        map_canvas(&mut m, CanvasMap::Flip(true, w, h));
        assert_eq!((m[&1].pos, m[&1].anchor, m[&1].rot), ([-3.0, -7.0], [90.0, 20.0], -0.5));
        map_canvas(&mut m, CanvasMap::Flip(true, w, h));
        assert_eq!(m, orig);
        map_canvas(&mut m, CanvasMap::Rotate(2, w, h));
        map_canvas(&mut m, CanvasMap::Rotate(2, w, h));
        assert_eq!(m, orig);
        map_canvas(&mut m, CanvasMap::Offset(5, -4));
        assert_eq!((m[&1].anchor, m[&1].pos), ([15.0, 16.0], [3.0, -7.0]));
        map_canvas(&mut m, CanvasMap::Scale(2.0, 0.5));
        assert_eq!((m[&1].anchor, m[&1].pos), ([30.0, 8.0], [6.0, -3.5]));
    }

    #[test]
    fn sanitize_drops_bad_values() {
        let mut m = MotionMap::new();
        m.insert(0, MotionKey { opacity: f32::NAN, pos: [f32::INFINITY, 1.0], scale: [f32::NAN, 2.0], ..MotionKey::default() });
        m.insert(MAX_FRAME + 1, MotionKey::default());
        m.insert(MIN_START_FRAME - 1, MotionKey::default());
        m.insert(5, MotionKey { opacity: 7.0, ..MotionKey::default() });
        sanitize(&mut m);
        assert_eq!(m.len(), 2);
        let k = m[&0];
        assert_eq!((k.opacity, k.pos, k.scale), (1.0, [0.0, 1.0], [1.0, 2.0]));
        assert_eq!(m[&5].opacity, 1.0);
    }

    #[test]
    fn serde_defaults_and_compact_form() {
        let k: MotionKey = serde_json::from_str(r#"{"opacity":0.25}"#).unwrap();
        assert_eq!((k.opacity, k.scale, k.ease), (0.25, [1.0, 1.0], Ease::Linear));
        let json = serde_json::to_value(MotionKey::default()).unwrap();
        assert!(json.get("over").is_none(), "sin curvas por propiedad no se escribe");
        let back: MotionKey = serde_json::from_value(json).unwrap();
        assert_eq!(back, MotionKey::default());
    }

    #[test]
    fn expanded_ease_presets_and_bezier() {
        for e in Ease::PRESETS {
            if e == Ease::Hold {
                assert_eq!(e.apply(0.0), 0.0);
                assert_eq!(e.apply(0.99), 0.0);
            } else {
                assert!(e.apply(0.0).abs() < 1e-4, "{e:?} at 0");
                assert!((e.apply(1.0) - 1.0).abs() < 1e-4, "{e:?} at 1");
            }
        }
        assert!(Ease::BackOut.apply(0.5) > 1.0);
        assert!(Ease::ElasticOut.apply(0.15) > 1.0);
        assert!(Ease::Classic(100).apply(0.5) > 0.5);
        assert!(Ease::Classic(-100).apply(0.5) < 0.5);
        let cb = Ease::CubicBezier([0.42, 0.0, 0.58, 1.0]);
        assert!((cb.apply(0.5) - 0.5).abs() < 1e-3);
        let json = serde_json::to_string(&cb).unwrap();
        assert_eq!(serde_json::from_str::<Ease>(&json).unwrap(), cb);
    }

    #[test]
    fn mat2d_roundtrip_and_inverse() {
        let s = MotionState { pos: [20.0, -10.0], scale: [2.0, 0.5], rot: 0.7, anchor: [100.0, 80.0], opacity: 1.0 };
        let m = Mat2D::from_motion(s);
        let inv = m.inverse().unwrap();
        let p = [137.0, 42.0];
        let back = inv.apply(m.apply(p));
        assert!((back[0] - p[0]).abs() < 1e-3 && (back[1] - p[1]).abs() < 1e-3, "{back:?}");
    }
}

#[cfg(test)]
#[path = "motion_tests.rs"]
mod doc_tests;
