//! Modelo vectorial híbrido estilo Clip Studio Paint / Adobe Animate.
//!
//! Los trazos vectoriales guardan curvas Bézier cúbicas con ancho y opacidad por punto de control,
//! y se rasterizan usando el **motor real de pinceles (`StrokeEngine`)** de Oniri: la línea se ve
//! idéntica a un trazo raster de plumilla G, lápiz o acuarela, pero sigue siendo editable punto por
//! punto, con borrador "hasta la intersección", pellizco, simplificación, conexión y tweens.

use crate::brush::BrushPreset;
use crate::brush_engine::curve::{Curve, Effector};
use crate::brush_engine::presets::params_for;
use crate::brush_engine::{BrushParams, StrokeEngine};
use crate::tiles::{Canvas, TiledSurface};
use eframe::egui;
use serde::{Deserialize, Serialize};

/// Punto de control de una curva Bézier cúbica con ancho y opacidad propios.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorPoint {
    pub pos: [f32; 2],
    /// Manejador de entrada en coordenadas absolutas de documento.
    pub handle_in: [f32; 2],
    /// Manejador de salida en coordenadas absolutas de documento.
    pub handle_out: [f32; 2],
    /// Diámetro del trazo en este punto (px de documento).
    pub width: f32,
    /// Opacidad relativa `0.0..=1.0` en este punto.
    #[serde(default = "default_one")]
    pub opacity: f32,
    /// `true`: esquina (los manejadores se mueven independientemente).
    #[serde(default)]
    pub corner: bool,
}

fn default_one() -> f32 {
    1.0
}

impl VectorPoint {
    pub fn smooth(pos: [f32; 2], handle_in: [f32; 2], handle_out: [f32; 2], width: f32) -> Self {
        Self {
            pos,
            handle_in,
            handle_out,
            width: width.clamp(0.5, 400.0),
            opacity: 1.0,
            corner: false,
        }
    }

    pub fn corner(pos: [f32; 2], width: f32) -> Self {
        Self {
            pos,
            handle_in: pos,
            handle_out: pos,
            width: width.clamp(0.5, 400.0),
            opacity: 1.0,
            corner: true,
        }
    }
}

/// Trazo vectorial con estética de pincel CSP y relleno cerrado opcional estilo Animate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorStroke {
    pub id: u64,
    pub points: Vec<VectorPoint>,
    #[serde(default)]
    pub closed: bool,
    pub color: [u8; 4],
    pub preset: BrushPreset,
    pub base_size: f32,
    /// instantánea opcional de los parámetros exactos del pincel al dibujar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<BrushParams>,
    /// Relleno opcional para trazos cerrados (RGBA no premultiplicado).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<[u8; 4]>,
    /// Pesos de piel por punto de control: lista de `(bone_id, peso)` normalizados a 1.0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bone_weights: Vec<Vec<(u32, f32)>>,
}

impl VectorStroke {
    pub fn segment_count(&self) -> usize {
        if self.points.len() < 2 {
            0
        } else if self.closed {
            self.points.len()
        } else {
            self.points.len() - 1
        }
    }

    pub fn seg_endpoints(&self, seg_idx: usize) -> Option<(usize, usize)> {
        let n = self.points.len();
        if n < 2 || seg_idx >= self.segment_count() {
            return None;
        }
        Some((seg_idx, (seg_idx + 1) % n))
    }

    pub fn centroid(&self) -> [f32; 2] {
        if self.points.is_empty() {
            return [0.0, 0.0];
        }
        let mut sx = 0.0;
        let mut sy = 0.0;
        for p in &self.points {
            sx += p.pos[0];
            sy += p.pos[1];
        }
        let inv = 1.0 / self.points.len() as f32;
        [sx * inv, sy * inv]
    }
}

/// Dibujo vectorial de una capa estática o de un cel animado.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VectorDrawing {
    pub strokes: Vec<VectorStroke>,
    #[serde(default = "default_next_id")]
    pub next_id: u64,
    /// Contador en memoria para invalidar cachés de composición (no se serializa).
    #[serde(skip)]
    pub serial: u64,
}

fn default_next_id() -> u64 {
    1
}

impl Default for VectorDrawing {
    fn default() -> Self {
        Self { strokes: Vec::new(), next_id: 1, serial: 1 }
    }
}

impl VectorDrawing {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty()
    }

    pub fn touch(&mut self) {
        self.serial = self.serial.wrapping_add(1).max(1);
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    pub fn push_stroke(&mut self, mut stroke: VectorStroke) -> u64 {
        if stroke.id == 0 {
            stroke.id = self.alloc_id();
        } else if stroke.id >= self.next_id {
            self.next_id = stroke.id + 1;
        }
        let id = stroke.id;
        self.strokes.push(stroke);
        self.touch();
        id
    }

    pub fn approx_bytes(&self) -> usize {
        self.strokes
            .iter()
            .map(|s| {
                std::mem::size_of::<VectorStroke>()
                    + s.points.len() * std::mem::size_of::<VectorPoint>()
                    + s.bone_weights.iter().map(|w| w.len() * 8).sum::<usize>()
                    + if s.params.is_some() { std::mem::size_of::<BrushParams>() } else { 0 }
            })
            .sum()
    }
}

/// Modos del borrador vectorial estilo CSP.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VectorEraserMode {
    /// Borra solo el tramo tocado por el borrador.
    Touched,
    /// Borra el tramo desde el toque hasta las intersecciones más cercanas (firma de CSP).
    #[default]
    UpToIntersection,
    /// Borra la línea entera al tocarla.
    WholeLine,
}

impl VectorEraserMode {
    pub const ALL: [VectorEraserMode; 3] = [
        VectorEraserMode::Touched,
        VectorEraserMode::UpToIntersection,
        VectorEraserMode::WholeLine,
    ];

    pub fn name(self) -> &'static str {
        match self {
            VectorEraserMode::Touched => "Área tocada",
            VectorEraserMode::UpToIntersection => "Hasta la intersección",
            VectorEraserMode::WholeLine => "Línea entera",
        }
    }
}

/// Modos de la herramienta "Corregir ancho de línea".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WidthEditMode {
    #[default]
    Thicken,
    Narrow,
    Scale,
    Fixed,
}

impl WidthEditMode {
    pub const ALL: [WidthEditMode; 4] = [
        WidthEditMode::Thicken,
        WidthEditMode::Narrow,
        WidthEditMode::Scale,
        WidthEditMode::Fixed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            WidthEditMode::Thicken => "Engrosar",
            WidthEditMode::Narrow => "Afinar",
            WidthEditMode::Scale => "Escalar",
            WidthEditMode::Fixed => "Valor fijo",
        }
    }
}

// ---------------------------------------------------------------------------
// Matemáticas Bézier cúbicas (Rust puro, sin dependencias externas)
// ---------------------------------------------------------------------------

#[inline]
pub fn lerp2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

#[inline]
pub fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    (dx * dx + dy * dy).sqrt()
}

#[inline]
pub fn dist_sq2(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    dx * dx + dy * dy
}

#[inline]
pub fn eval_cubic(p0: [f32; 2], c1: [f32; 2], c2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    let uu = u * u;
    let tt = t * t;
    let uuu = uu * u;
    let ttt = tt * t;
    [
        uuu * p0[0] + 3.0 * uu * t * c1[0] + 3.0 * u * tt * c2[0] + ttt * p3[0],
        uuu * p0[1] + 3.0 * uu * t * c1[1] + 3.0 * u * tt * c2[1] + ttt * p3[1],
    ]
}

#[inline]
pub fn cubic_tangent(p0: [f32; 2], c1: [f32; 2], c2: [f32; 2], p3: [f32; 2], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    let a = 3.0 * u * u;
    let b = 6.0 * u * t;
    let c = 3.0 * t * t;
    [
        a * (c1[0] - p0[0]) + b * (c2[0] - c1[0]) + c * (p3[0] - c2[0]),
        a * (c1[1] - p0[1]) + b * (c2[1] - c1[1]) + c * (p3[1] - c2[1]),
    ]
}

/// Subdivisión exacta de De Casteljau en `t`: devuelve `(c1_left, mid_left_out, mid, mid_right_in, c2_right)`.
#[inline]
pub fn subdivide_cubic(
    p0: [f32; 2],
    c1: [f32; 2],
    c2: [f32; 2],
    p3: [f32; 2],
    t: f32,
) -> ([f32; 2], [f32; 2], [f32; 2], [f32; 2], [f32; 2]) {
    let p01 = lerp2(p0, c1, t);
    let p12 = lerp2(c1, c2, t);
    let p23 = lerp2(c2, p3, t);
    let p012 = lerp2(p01, p12, t);
    let p123 = lerp2(p12, p23, t);
    let p0123 = lerp2(p012, p123, t);
    (p01, p012, p0123, p123, p23)
}

/// Distancia de un punto al segmento `(a, b)` y parámetro `t` en `0..=1`.
#[inline]
pub fn point_to_segment(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> (f32, f32) {
    let vx = b[0] - a[0];
    let vy = b[1] - a[1];
    let len_sq = vx * vx + vy * vy;
    if len_sq < 1e-8 {
        return (dist2(p, a), 0.0);
    }
    let t = (((p[0] - a[0]) * vx + (p[1] - a[1]) * vy) / len_sq).clamp(0.0, 1.0);
    let proj = [a[0] + vx * t, a[1] + vy * t];
    (dist2(p, proj), t)
}

/// Distancia perpendicular de un punto a la línea infinita `(a, b)`.
#[inline]
fn point_to_line_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let vx = b[0] - a[0];
    let vy = b[1] - a[1];
    let len = (vx * vx + vy * vy).sqrt();
    if len < 1e-6 {
        return dist2(p, a);
    }
    ((p[0] - a[0]) * vy - (p[1] - a[1]) * vx).abs() / len
}

fn flatten_cubic_rec(
    p0: [f32; 2],
    c1: [f32; 2],
    c2: [f32; 2],
    p3: [f32; 2],
    w0: f32,
    w3: f32,
    o0: f32,
    o3: f32,
    tol: f32,
    depth: u8,
    out: &mut Vec<([f32; 2], f32, f32)>,
) {
    let d1 = point_to_line_dist(c1, p0, p3);
    let d2 = point_to_line_dist(c2, p0, p3);
    let max_d = d1.max(d2);
    if max_d <= tol || depth >= 7 {
        out.push((p3, w3, o3));
        return;
    }
    let (l1, l2, mid, r1, r2) = subdivide_cubic(p0, c1, c2, p3, 0.5);
    let wm = (w0 + w3) * 0.5;
    let om = (o0 + o3) * 0.5;
    flatten_cubic_rec(p0, l1, l2, mid, w0, wm, o0, om, tol, depth + 1, out);
    flatten_cubic_rec(mid, r1, r2, p3, wm, w3, om, o3, tol, depth + 1, out);
}

/// Aplana un `VectorStroke` a muestras `(pos, ancho, opacidad)` con tolerancia de planitud `tol`.
pub fn flatten_stroke(stroke: &VectorStroke, tol: f32) -> Vec<([f32; 2], f32, f32)> {
    let n = stroke.points.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        let p = &stroke.points[0];
        return vec![(p.pos, p.width, p.opacity)];
    }
    let tol = tol.max(0.05);
    let mut out = Vec::with_capacity(n * 8);
    out.push((stroke.points[0].pos, stroke.points[0].width, stroke.points[0].opacity));
    let segs = stroke.segment_count();
    for s in 0..segs {
        let a = &stroke.points[s];
        let b = &stroke.points[(s + 1) % n];
        flatten_cubic_rec(a.pos, a.handle_out, b.handle_in, b.pos, a.width, b.width, a.opacity, b.opacity, tol, 0, &mut out);
    }
    out
}

/// Caja delimitadora `[min_x, min_y, max_x, max_y]` expandida por el radio máximo del trazo.
pub fn stroke_bounds(stroke: &VectorStroke) -> [f32; 4] {
    if stroke.points.is_empty() {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut max_w = 0.0f32;
    for p in &stroke.points {
        for q in [p.pos, p.handle_in, p.handle_out] {
            min_x = min_x.min(q[0]);
            min_y = min_y.min(q[1]);
            max_x = max_x.max(q[0]);
            max_y = max_y.max(q[1]);
        }
        max_w = max_w.max(p.width);
    }
    let pad = max_w * 0.5 + 2.0;
    [min_x - pad, min_y - pad, max_x + pad, max_y + pad]
}

// ---------------------------------------------------------------------------
// Ajuste de trazos a mano alzada (RDP + tangentes Catmull-Rom)
// ---------------------------------------------------------------------------

fn rdp_mark(pts: &[([f32; 2], f32)], start: usize, end: usize, tol: f32, keep: &mut [bool]) {
    if end <= start + 1 {
        return;
    }
    let a = pts[start].0;
    let b = pts[end].0;
    let mut best_i = start;
    let mut best_d = -1.0f32;
    for i in (start + 1)..end {
        let d = point_to_segment(pts[i].0, a, b).0;
        if d > best_d {
            best_d = d;
            best_i = i;
        }
    }
    if best_d > tol {
        keep[best_i] = true;
        rdp_mark(pts, start, best_i, tol, keep);
        rdp_mark(pts, best_i, end, tol, keep);
    }
}

/// Calcula manejadores Catmull-Rom suaves para los puntos de control; marca esquinas agudas.
pub fn recompute_smooth_handles(points: &mut [VectorPoint], closed: bool) {
    let n = points.len();
    if n < 2 {
        if let Some(p) = points.first_mut() {
            p.handle_in = p.pos;
            p.handle_out = p.pos;
        }
        return;
    }
    for i in 0..n {
        if points[i].corner && n > 2 && (closed || (i > 0 && i + 1 < n)) {
            points[i].handle_in = points[i].pos;
            points[i].handle_out = points[i].pos;
            continue;
        }
        let pos = points[i].pos;
        let prev = if i > 0 {
            points[i - 1].pos
        } else if closed {
            points[n - 1].pos
        } else {
            pos
        };
        let next = if i + 1 < n {
            points[i + 1].pos
        } else if closed {
            points[0].pos
        } else {
            pos
        };
        if !closed && i == 0 {
            let t = [(next[0] - pos[0]) / 3.0, (next[1] - pos[1]) / 3.0];
            points[i].handle_in = pos;
            points[i].handle_out = [pos[0] + t[0], pos[1] + t[1]];
        } else if !closed && i + 1 == n {
            let t = [(pos[0] - prev[0]) / 3.0, (pos[1] - prev[1]) / 3.0];
            points[i].handle_in = [pos[0] - t[0], pos[1] - t[1]];
            points[i].handle_out = pos;
        } else {
            // Tangente Catmull-Rom escalada a 1/6 para curvas cúbicas fieles al trazo original.
            let tx = (next[0] - prev[0]) / 6.0;
            let ty = (next[1] - prev[1]) / 6.0;
            points[i].handle_in = [pos[0] - tx, pos[1] - ty];
            points[i].handle_out = [pos[0] + tx, pos[1] + ty];
        }
    }
}

/// Convierte muestras de dibujo `(pos_doc, presion)` en un `VectorStroke` limpio y editable.
pub fn fit_polyline_to_stroke(
    samples: &[([f32; 2], f32)],
    tolerance: f32,
    color: [u8; 4],
    preset: BrushPreset,
    base_size: f32,
    params: Option<BrushParams>,
) -> Option<VectorStroke> {
    if samples.is_empty() {
        return None;
    }
    let base_size = base_size.clamp(0.5, 400.0);
    // Elimina muestras prácticamente duplicadas.
    let mut clean: Vec<([f32; 2], f32)> = Vec::with_capacity(samples.len());
    for &(p, pr) in samples {
        let pr = pr.clamp(0.05, 1.0);
        if clean.last().is_none_or(|&(lp, _)| dist_sq2(lp, p) > 0.25) {
            clean.push((p, pr));
        }
    }
    if clean.is_empty() {
        clean.push((samples[0].0, samples[0].1.clamp(0.05, 1.0)));
    }
    if clean.len() == 1 {
        let (p, pr) = clean[0];
        let w = (pr * base_size).clamp(0.5, 400.0);
        let pts = vec![
            VectorPoint::corner(p, w),
            VectorPoint::corner([p[0] + 0.05, p[1]], w),
        ];
        return Some(VectorStroke {
            id: 0,
            points: pts,
            closed: false,
            color,
            preset,
            base_size,
            params,
            fill: None,
            bone_weights: Vec::new(),
        });
    }

    let tol = tolerance.clamp(0.25, 20.0);
    let mut keep = vec![false; clean.len()];
    keep[0] = true;
    keep[clean.len() - 1] = true;
    rdp_mark(&clean, 0, clean.len() - 1, tol, &mut keep);

    let mut points: Vec<VectorPoint> = clean
        .iter()
        .enumerate()
        .filter_map(|(i, &(pos, pr))| {
            keep[i].then(|| VectorPoint::smooth(pos, pos, pos, (pr * base_size).clamp(0.5, 400.0)))
        })
        .collect();

    // Detecta esquinas agudas (cambio de dirección brusco) para preservar ángulos limpios.
    if points.len() >= 3 {
        for i in 1..(points.len() - 1) {
            let v1 = [points[i].pos[0] - points[i - 1].pos[0], points[i].pos[1] - points[i - 1].pos[1]];
            let v2 = [points[i + 1].pos[0] - points[i].pos[0], points[i + 1].pos[1] - points[i].pos[1]];
            let l1 = (v1[0] * v1[0] + v1[1] * v1[1]).sqrt();
            let l2 = (v2[0] * v2[0] + v2[1] * v2[1]).sqrt();
            if l1 > 1e-3 && l2 > 1e-3 {
                let dot = (v1[0] * v2[0] + v1[1] * v2[1]) / (l1 * l2);
                if dot < 0.35 {
                    points[i].corner = true;
                }
            }
        }
    }
    recompute_smooth_handles(&mut points, false);

    Some(VectorStroke {
        id: 0,
        points,
        closed: false,
        color,
        preset,
        base_size,
        params,
        fill: None,
        bone_weights: Vec::new(),
    })
}

/// Imán vectorial: si los extremos de `stroke` están cerca de otro trazo abierto compatible, los une.
/// Devuelve `true` si el trazo fue fusionado con uno existente (ya no hace falta hacer `push`).
pub fn try_vector_magnet(drawing: &mut VectorDrawing, stroke: &mut VectorStroke, snap_radius: f32) -> bool {
    if stroke.points.len() < 2 || stroke.closed || snap_radius <= 0.0 {
        return false;
    }
    let r = snap_radius;
    // Cierra el propio trazo si inicio y fin coinciden.
    if stroke.points.len() >= 3 {
        let first = stroke.points[0].pos;
        let last = stroke.points[stroke.points.len() - 1].pos;
        if dist2(first, last) <= r {
            stroke.points.pop();
            stroke.closed = true;
            recompute_smooth_handles(&mut stroke.points, true);
            return false;
        }
    }

    let s_start = stroke.points[0].pos;
    let s_end = stroke.points[stroke.points.len() - 1].pos;
    let mut best: Option<(usize, bool, bool, f32)> = None; // (idx, other_at_end, new_at_start, dist)
    for (i, other) in drawing.strokes.iter().enumerate() {
        if other.closed || other.points.len() < 2 || other.preset != stroke.preset || other.color != stroke.color {
            continue;
        }
        let o_start = other.points[0].pos;
        let o_end = other.points[other.points.len() - 1].pos;
        for (other_end, op) in [(false, o_start), (true, o_end)] {
            for (new_start, np) in [(true, s_start), (false, s_end)] {
                let d = dist2(op, np);
                if d <= r && best.is_none_or(|b| d < b.3) {
                    best = Some((i, other_end, new_start, d));
                }
            }
        }
    }

    let Some((idx, other_at_end, new_at_start, _)) = best else {
        return false;
    };
    let mut new_pts = stroke.points.clone();
    if other_at_end && !new_at_start {
        new_pts.reverse();
        for p in &mut new_pts {
            std::mem::swap(&mut p.handle_in, &mut p.handle_out);
        }
    } else if !other_at_end && new_at_start {
        new_pts.reverse();
        for p in &mut new_pts {
            std::mem::swap(&mut p.handle_in, &mut p.handle_out);
        }
    }
    let other = &mut drawing.strokes[idx];
    if other_at_end {
        other.points.extend(new_pts.into_iter().skip(1));
    } else {
        new_pts.pop();
        new_pts.append(&mut other.points);
        other.points = new_pts;
    }
    other.bone_weights.clear();
    recompute_smooth_handles(&mut other.points, other.closed);
    drawing.touch();
    true
}

// ---------------------------------------------------------------------------
// Rasterizador estilo CSP (sella pinceles reales sobre la curva aplanada)
// ---------------------------------------------------------------------------

fn fill_polygon_scanline(surf: &mut TiledSurface, poly: &[[f32; 2]], color: [u8; 4]) {
    if poly.len() < 3 || color[3] == 0 {
        return;
    }
    let (w, h) = (surf.w, surf.h);
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for p in poly {
        min_y = min_y.min(p[1]);
        max_y = max_y.max(p[1]);
    }
    let y0 = min_y.floor().max(0.0) as i32;
    let y1 = max_y.ceil().min(h as f32) as i32;
    if y0 >= y1 {
        return;
    }
    let sa = color[3] as f32 / 255.0;
    let (sr, sg, sb) = (color[0] as f32, color[1] as f32, color[2] as f32);
    let mut xs: Vec<f32> = Vec::with_capacity(16);
    for y in y0..y1 {
        let fy = y as f32 + 0.5;
        xs.clear();
        let n = poly.len();
        for i in 0..n {
            let a = poly[i];
            let b = poly[(i + 1) % n];
            if (a[1] <= fy && b[1] > fy) || (b[1] <= fy && a[1] > fy) {
                let t = (fy - a[1]) / (b[1] - a[1]);
                xs.push(a[0] + t * (b[0] - a[0]));
            }
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        for pair in xs.chunks_exact(2) {
            let x0 = pair[0].floor().max(0.0) as u32;
            let x1 = pair[1].ceil().min(w as f32) as u32;
            if x0 >= x1 {
                continue;
            }
            surf.for_each_chunk_mut([x0, y as u32, x1, y as u32 + 1], true, &mut |buf, stride, ox, oy, area| {
                let row = (y as u32 - oy) as usize * stride;
                for x in area[0]..area[2] {
                    let i = (row + (x - ox) as usize) * 4;
                    let da = buf[i + 3] as f32 / 255.0;
                    let out_a = sa + da * (1.0 - sa);
                    if out_a > 1e-6 {
                        buf[i] = ((sr * sa + buf[i] as f32 * da * (1.0 - sa)) / out_a).round().clamp(0.0, 255.0) as u8;
                        buf[i + 1] = ((sg * sa + buf[i + 1] as f32 * da * (1.0 - sa)) / out_a).round().clamp(0.0, 255.0) as u8;
                        buf[i + 2] = ((sb * sa + buf[i + 2] as f32 * da * (1.0 - sa)) / out_a).round().clamp(0.0, 255.0) as u8;
                        buf[i + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            });
        }
    }
}

/// Rasteriza un `VectorStroke` en `surf` usando un `StrokeEngine` reutilizable.
fn rasterize_stroke_into_with(surf: &mut TiledSurface, stroke: &VectorStroke, engine: &mut StrokeEngine) {
    let flat = flatten_stroke(stroke, 0.35);
    if flat.is_empty() {
        return;
    }
    if stroke.closed {
        if let Some(fill) = stroke.fill {
            let poly: Vec<[f32; 2]> = flat.iter().map(|&(p, _, _)| p).collect();
            fill_polygon_scanline(surf, &poly, fill);
        }
    }
    let max_w = flat.iter().map(|&(_, w, _)| w).fold(1.0f32, f32::max).max(1.0);
    let mean_op = (flat.iter().map(|&(_, _, o)| o.clamp(0.0, 1.0)).sum::<f32>() / flat.len() as f32).clamp(0.0, 1.0);
    if mean_op <= 0.001 || stroke.color[3] == 0 {
        return;
    }
    let mut prm = stroke.params.clone().unwrap_or_else(|| params_for(stroke.preset));
    prm.size = max_w;
    prm.size_fx = Effector {
        pressure: Some(Curve::linear()),
        tilt: None,
        velocity: None,
        random: 0.0,
        min: 0.0,
    };
    prm.opacity = (prm.opacity * mean_op).clamp(0.0, 1.0);
    // Desactiva el afilado automático de punta si es una curva vectorial editada:
    // los anchos ya vienen explícitamente en cada `VectorPoint`.
    prm.taper_start = 0.0;

    let (p0, w0, _) = flat[0];
    engine.begin(surf, &prm, stroke.color, false, egui::pos2(p0[0], p0[1]), (w0 / max_w).clamp(0.01, 1.0));
    for &(p, w, _) in &flat[1..] {
        engine.move_to(surf, egui::pos2(p[0], p[1]), (w / max_w).clamp(0.01, 1.0));
    }
    engine.finish(surf);
}

/// Rasteriza un `VectorStroke` en `surf` usando el motor de pinceles real (`StrokeEngine`).
pub fn rasterize_stroke_into(surf: &mut TiledSurface, stroke: &VectorStroke) {
    let mut engine = StrokeEngine::new();
    rasterize_stroke_into_with(surf, stroke, &mut engine);
}

/// Rasteriza un `VectorDrawing` completo en un `TiledSurface` nuevo de tamaño `(w, h)`.
pub fn rasterize_vector_drawing(drawing: &VectorDrawing, w: u32, h: u32) -> TiledSurface {
    let mut surf = TiledSurface::new(w, h);
    let mut engine = StrokeEngine::new();
    for stroke in &drawing.strokes {
        rasterize_stroke_into_with(&mut surf, stroke, &mut engine);
    }
    surf
}

// ---------------------------------------------------------------------------
// Hit-testing y operaciones vectoriales CSP
// ---------------------------------------------------------------------------

/// Busca el punto de control más cercano dentro de `radius`: `(stroke_idx, point_idx)`.
pub fn hit_control_point(drawing: &VectorDrawing, pos: [f32; 2], radius: f32) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize, f32)> = None;
    for (si, st) in drawing.strokes.iter().enumerate() {
        for (pi, pt) in st.points.iter().enumerate() {
            let d = dist2(pos, pt.pos);
            if d <= radius && best.is_none_or(|b| d < b.2) {
                best = Some((si, pi, d));
            }
        }
    }
    best.map(|(si, pi, _)| (si, pi))
}

/// Busca el manejador Bézier más cercano de un trazo: `(point_idx, is_handle_out)`.
pub fn hit_handle(stroke: &VectorStroke, pos: [f32; 2], radius: f32) -> Option<(usize, bool)> {
    let mut best: Option<(usize, bool, f32)> = None;
    for (pi, pt) in stroke.points.iter().enumerate() {
        let di = dist2(pos, pt.handle_in);
        if di <= radius && dist2(pt.handle_in, pt.pos) > 1.5 && best.is_none_or(|b| di < b.2) {
            best = Some((pi, false, di));
        }
        let d_out = dist2(pos, pt.handle_out);
        if d_out <= radius && dist2(pt.handle_out, pt.pos) > 1.5 && best.is_none_or(|b| d_out < b.2) {
            best = Some((pi, true, d_out));
        }
    }
    best.map(|(pi, is_out, _)| (pi, is_out))
}

/// Busca el trazo más cercano dentro de `radius` (más medio ancho de línea): `(stroke_idx, seg_idx, t)`.
pub fn hit_stroke(drawing: &VectorDrawing, pos: [f32; 2], radius: f32) -> Option<(usize, usize, f32)> {
    let mut best: Option<(usize, usize, f32, f32)> = None;
    for (si, st) in drawing.strokes.iter().enumerate() {
        let bb = stroke_bounds(st);
        if pos[0] < bb[0] - radius || pos[0] > bb[2] + radius || pos[1] < bb[1] - radius || pos[1] > bb[3] + radius {
            continue;
        }
        let n = st.points.len();
        for seg in 0..st.segment_count() {
            let a = &st.points[seg];
            let b = &st.points[(seg + 1) % n];
            const SAMPLES: usize = 12;
            let mut prev = a.pos;
            for k in 1..=SAMPLES {
                let t1 = k as f32 / SAMPLES as f32;
                let t0 = (k - 1) as f32 / SAMPLES as f32;
                let cur = eval_cubic(a.pos, a.handle_out, b.handle_in, b.pos, t1);
                let (d, local_t) = point_to_segment(pos, prev, cur);
                let t = t0 + (t1 - t0) * local_t;
                let w = a.width + (b.width - a.width) * t;
                let eff_r = radius + w * 0.5;
                if d <= eff_r && best.is_none_or(|best_hit| d < best_hit.3) {
                    best = Some((si, seg, t, d));
                }
                prev = cur;
            }
        }
    }
    best.map(|(si, seg, t, _)| (si, seg, t))
}

/// Mueve un punto de control junto con sus dos manejadores.
pub fn move_point(stroke: &mut VectorStroke, pt_idx: usize, delta: [f32; 2]) {
    if let Some(p) = stroke.points.get_mut(pt_idx) {
        p.pos = [p.pos[0] + delta[0], p.pos[1] + delta[1]];
        p.handle_in = [p.handle_in[0] + delta[0], p.handle_in[1] + delta[1]];
        p.handle_out = [p.handle_out[0] + delta[0], p.handle_out[1] + delta[1]];
    }
}

/// Mueve un manejador; si no es esquina, refleja el manejador opuesto conservando su longitud.
pub fn move_handle(stroke: &mut VectorStroke, pt_idx: usize, is_out: bool, new_pos: [f32; 2]) {
    let Some(p) = stroke.points.get_mut(pt_idx) else { return };
    if is_out {
        p.handle_out = new_pos;
        if !p.corner {
            let opp_len = dist2(p.pos, p.handle_in);
            let dx = new_pos[0] - p.pos[0];
            let dy = new_pos[1] - p.pos[1];
            let len = (dx * dx + dy * dy).sqrt();
            if len > 1e-4 {
                p.handle_in = [p.pos[0] - dx / len * opp_len, p.pos[1] - dy / len * opp_len];
            }
        }
    } else {
        p.handle_in = new_pos;
        if !p.corner {
            let opp_len = dist2(p.pos, p.handle_out);
            let dx = new_pos[0] - p.pos[0];
            let dy = new_pos[1] - p.pos[1];
            let len = (dx * dx + dy * dy).sqrt();
            if len > 1e-4 {
                p.handle_out = [p.pos[0] - dx / len * opp_len, p.pos[1] - dy / len * opp_len];
            }
        }
    }
}

/// Inserta un punto de control en `(seg_idx, t)` preservando la silueta exacta de la curva.
pub fn insert_point(stroke: &mut VectorStroke, seg_idx: usize, t: f32) -> Option<usize> {
    let Some((i0, i1)) = stroke.seg_endpoints(seg_idx) else { return None };
    let t = t.clamp(0.05, 0.95);
    let a = stroke.points[i0].clone();
    let b = stroke.points[i1].clone();
    let (l1, l2, mid, r1, r2) = subdivide_cubic(a.pos, a.handle_out, b.handle_in, b.pos, t);
    let mid_pt = VectorPoint {
        pos: mid,
        handle_in: l2,
        handle_out: r1,
        width: a.width + (b.width - a.width) * t,
        opacity: a.opacity + (b.opacity - a.opacity) * t,
        corner: false,
    };
    stroke.points[i0].handle_out = l1;
    stroke.points[i1].handle_in = r2;
    let ins = i0 + 1;
    stroke.points.insert(ins, mid_pt);
    stroke.bone_weights.clear();
    Some(ins)
}

/// Elimina un punto de control; si quedan menos de 2 puntos, elimina el trazo entero.
pub fn delete_point(drawing: &mut VectorDrawing, stroke_idx: usize, pt_idx: usize) {
    let Some(st) = drawing.strokes.get_mut(stroke_idx) else { return };
    if pt_idx >= st.points.len() {
        return;
    }
    st.points.remove(pt_idx);
    if pt_idx < st.bone_weights.len() {
        st.bone_weights.remove(pt_idx);
    }
    if st.points.len() < 2 {
        drawing.strokes.remove(stroke_idx);
    } else if st.closed && st.points.len() < 3 {
        st.closed = false;
    }
    drawing.touch();
}

/// Alterna un punto entre esquina y curva suave.
pub fn toggle_corner(stroke: &mut VectorStroke, pt_idx: usize) {
    let n = stroke.points.len();
    if pt_idx >= n {
        return;
    }
    let now_corner = !stroke.points[pt_idx].corner;
    stroke.points[pt_idx].corner = now_corner;
    if now_corner {
        let p = stroke.points[pt_idx].pos;
        stroke.points[pt_idx].handle_in = p;
        stroke.points[pt_idx].handle_out = p;
    } else {
        let pos = stroke.points[pt_idx].pos;
        let prev = if pt_idx > 0 {
            stroke.points[pt_idx - 1].pos
        } else if stroke.closed {
            stroke.points[n - 1].pos
        } else {
            pos
        };
        let next = if pt_idx + 1 < n {
            stroke.points[pt_idx + 1].pos
        } else if stroke.closed {
            stroke.points[0].pos
        } else {
            pos
        };
        let tx = (next[0] - prev[0]) / 6.0;
        let ty = (next[1] - prev[1]) / 6.0;
        stroke.points[pt_idx].handle_in = [pos[0] - tx, pos[1] - ty];
        stroke.points[pt_idx].handle_out = [pos[0] + tx, pos[1] + ty];
    }
}

pub fn adjust_point_width(stroke: &mut VectorStroke, pt_idx: usize, delta_px: f32) {
    if let Some(p) = stroke.points.get_mut(pt_idx) {
        p.width = (p.width + delta_px).clamp(0.5, 400.0);
    }
}

pub fn adjust_point_opacity(stroke: &mut VectorStroke, pt_idx: usize, delta: f32) {
    if let Some(p) = stroke.points.get_mut(pt_idx) {
        p.opacity = (p.opacity + delta).clamp(0.05, 1.0);
    }
}

/// Divide un trazo en `(seg_idx, t)`. Si es cerrado, lo abre en ese punto.
pub fn split_stroke_at(drawing: &mut VectorDrawing, stroke_idx: usize, seg_idx: usize, t: f32) -> bool {
    let Some(st) = drawing.strokes.get_mut(stroke_idx) else { return false };
    let Some(mid_idx) = insert_point(st, seg_idx, t) else { return false };
    if st.closed {
        let mut pts = st.points.split_off(mid_idx);
        let tail = st.points.clone();
        pts.extend(tail);
        if let Some(first) = pts.first().cloned() {
            pts.push(first);
        }
        st.points = pts;
        st.closed = false;
        st.fill = None;
        drawing.touch();
        return true;
    }
    let right_pts = st.points.split_off(mid_idx);
    let mid_clone = right_pts[0].clone();
    st.points.push(mid_clone);
    if st.points.len() >= 2 && right_pts.len() >= 2 {
        let new_stroke = VectorStroke {
            id: 0,
            points: right_pts,
            closed: false,
            color: st.color,
            preset: st.preset,
            base_size: st.base_size,
            params: st.params.clone(),
            fill: None,
            bone_weights: Vec::new(),
        };
        drawing.push_stroke(new_stroke);
    } else {
        drawing.touch();
    }
    true
}

/// Pellizca un trazo vectorial dentro de `radius` con caída coseno suave (como "Pinch" de CSP).
pub fn pinch_stroke(stroke: &mut VectorStroke, origin: [f32; 2], delta: [f32; 2], radius: f32, fix_ends: bool) {
    if radius <= 0.1 {
        return;
    }
    let n = stroke.points.len();
    for (i, p) in stroke.points.iter_mut().enumerate() {
        if fix_ends && !stroke.closed && (i == 0 || i + 1 == n) {
            continue;
        }
        let d = dist2(p.pos, origin);
        if d < radius {
            let w = 0.5 * (1.0 + (std::f32::consts::PI * d / radius).cos());
            let dx = delta[0] * w;
            let dy = delta[1] * w;
            p.pos = [p.pos[0] + dx, p.pos[1] + dy];
            p.handle_in = [p.handle_in[0] + dx, p.handle_in[1] + dy];
            p.handle_out = [p.handle_out[0] + dx, p.handle_out[1] + dy];
        }
    }
}

/// Simplifica un trazo reduciendo puntos redundantes mientras conserva la forma y los anchos.
pub fn simplify_stroke(stroke: &mut VectorStroke, tolerance: f32) -> bool {
    if stroke.points.len() <= 2 {
        return false;
    }
    let old_len = stroke.points.len();
    let flat = flatten_stroke(stroke, 0.4);
    if flat.len() < 3 {
        return false;
    }
    let samples: Vec<([f32; 2], f32)> = flat.iter().map(|&(p, w, _)| (p, (w / stroke.base_size.max(1.0)).clamp(0.05, 1.0))).collect();
    let mut keep = vec![false; samples.len()];
    keep[0] = true;
    keep[samples.len() - 1] = true;
    rdp_mark(&samples, 0, samples.len() - 1, tolerance.max(0.5), &mut keep);

    let mut pts: Vec<VectorPoint> = flat
        .iter()
        .enumerate()
        .filter_map(|(i, &(pos, w, op))| keep[i].then(|| VectorPoint { pos, handle_in: pos, handle_out: pos, width: w, opacity: op, corner: false }))
        .collect();
    if stroke.closed && pts.len() >= 3 {
        pts.pop();
    }
    if pts.len() < 2 {
        return false;
    }
    recompute_smooth_handles(&mut pts, stroke.closed);
    if pts.len() < old_len {
        stroke.points = pts;
        stroke.bone_weights.clear();
        true
    } else {
        false
    }
}

/// Conecta los dos extremos abiertos más cercanos dentro de `radius` alrededor de `pos`.
pub fn connect_nearby_strokes(drawing: &mut VectorDrawing, pos: [f32; 2], radius: f32) -> bool {
    let mut ends: Vec<(usize, bool, [f32; 2])> = Vec::new(); // (stroke_idx, is_end, pos)
    for (i, st) in drawing.strokes.iter().enumerate() {
        if st.closed || st.points.len() < 2 {
            continue;
        }
        let a = st.points[0].pos;
        let b = st.points[st.points.len() - 1].pos;
        if dist2(a, pos) <= radius {
            ends.push((i, false, a));
        }
        if dist2(b, pos) <= radius {
            ends.push((i, true, b));
        }
    }
    if ends.len() < 2 {
        return false;
    }
    // Si los dos extremos pertenecen al mismo trazo, lo cierra.
    let mut best_pair: Option<((usize, bool), (usize, bool), f32)> = None;
    for i in 0..ends.len() {
        for j in (i + 1)..ends.len() {
            let d = dist2(ends[i].2, ends[j].2);
            if best_pair.is_none_or(|b| d < b.2) {
                best_pair = Some(((ends[i].0, ends[i].1), (ends[j].0, ends[j].1), d));
            }
        }
    }
    let Some(((i1, end1), (i2, end2), _)) = best_pair else { return false };
    if i1 == i2 {
        let st = &mut drawing.strokes[i1];
        if st.points.len() >= 3 {
            st.closed = true;
            recompute_smooth_handles(&mut st.points, true);
            drawing.touch();
            return true;
        }
        return false;
    }
    let mut s2 = drawing.strokes.remove(i2);
    let idx1 = if i2 < i1 { i1 - 1 } else { i1 };
    let s1 = &mut drawing.strokes[idx1];
    if !end1 {
        s1.points.reverse();
        for p in &mut s1.points {
            std::mem::swap(&mut p.handle_in, &mut p.handle_out);
        }
    }
    if end2 {
        s2.points.reverse();
        for p in &mut s2.points {
            std::mem::swap(&mut p.handle_in, &mut p.handle_out);
        }
    }
    s1.points.extend(s2.points);
    s1.bone_weights.clear();
    recompute_smooth_handles(&mut s1.points, s1.closed);
    drawing.touch();
    true
}

/// Ajusta el ancho de los puntos de control dentro de `radius` según `WidthEditMode`.
pub fn apply_width_brush(drawing: &mut VectorDrawing, pos: [f32; 2], radius: f32, mode: WidthEditMode, amount: f32) -> bool {
    let mut changed = false;
    for st in &mut drawing.strokes {
        let bb = stroke_bounds(st);
        if pos[0] < bb[0] - radius || pos[0] > bb[2] + radius || pos[1] < bb[1] - radius || pos[1] > bb[3] + radius {
            continue;
        }
        for p in &mut st.points {
            let d = dist2(p.pos, pos);
            if d <= radius {
                let w = 0.5 * (1.0 + (std::f32::consts::PI * d / radius).cos());
                let new_w = match mode {
                    WidthEditMode::Thicken => p.width + amount.max(0.1) * w,
                    WidthEditMode::Narrow => p.width - amount.max(0.1) * w,
                    WidthEditMode::Scale => p.width * (1.0 + (amount - 1.0) * w),
                    WidthEditMode::Fixed => p.width + (amount.max(0.5) - p.width) * w,
                }
                .clamp(0.5, 400.0);
                if (new_w - p.width).abs() > 1e-3 {
                    p.width = new_w;
                    changed = true;
                }
            }
        }
    }
    if changed {
        drawing.touch();
    }
    changed
}

// ---------------------------------------------------------------------------
// Borrador vectorial estilo CSP (Área tocada, Hasta la intersección, Línea entera)
// ---------------------------------------------------------------------------

/// Intersección exacta entre dos segmentos `(a, b)` y `(c, d)`. Devuelve `(t_ab, t_cd)` en `0..=1`.
fn seg_intersect(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> Option<(f32, f32)> {
    let r = [b[0] - a[0], b[1] - a[1]];
    let s = [d[0] - c[0], d[1] - c[1]];
    let denom = r[0] * s[1] - r[1] * s[0];
    if denom.abs() < 1e-7 {
        return None;
    }
    let qp = [c[0] - a[0], c[1] - a[1]];
    let t = (qp[0] * s[1] - qp[1] * s[0]) / denom;
    let u = (qp[0] * r[1] - qp[1] * r[0]) / denom;
    if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
        Some((t, u))
    } else {
        None
    }
}

fn polyline_to_stroke(samples: &[([f32; 2], f32, f32)], template: &VectorStroke) -> Option<VectorStroke> {
    if samples.len() < 2 {
        return None;
    }
    let mut keep = vec![false; samples.len()];
    keep[0] = true;
    keep[samples.len() - 1] = true;
    let pairs: Vec<([f32; 2], f32)> = samples.iter().map(|&(p, w, _)| (p, w)).collect();
    rdp_mark(&pairs, 0, pairs.len() - 1, 0.9, &mut keep);
    let mut pts: Vec<VectorPoint> = samples
        .iter()
        .enumerate()
        .filter_map(|(i, &(pos, w, op))| keep[i].then(|| VectorPoint { pos, handle_in: pos, handle_out: pos, width: w, opacity: op, corner: false }))
        .collect();
    if pts.len() < 2 {
        return None;
    }
    recompute_smooth_handles(&mut pts, false);
    Some(VectorStroke {
        id: 0,
        points: pts,
        closed: false,
        color: template.color,
        preset: template.preset,
        base_size: template.base_size,
        params: template.params.clone(),
        fill: None,
        bone_weights: Vec::new(),
    })
}

fn sample_at_arc(flat: &[([f32; 2], f32, f32)], cum: &[f32], s: f32) -> ([f32; 2], f32, f32) {
    let total = *cum.last().unwrap_or(&0.0);
    let s = s.clamp(0.0, total);
    if cum.len() < 2 {
        return *flat.last().unwrap();
    }
    let idx = cum.partition_point(|&v| v < s);
    let i = idx.saturating_sub(1).min(cum.len() - 2);
    let len = (cum[i + 1] - cum[i]).max(1e-6);
    let t = ((s - cum[i]) / len).clamp(0.0, 1.0);
    let a = flat[i];
    let b = flat[i + 1];
    (lerp2(a.0, b.0, t), a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
}

fn cumulative_lengths(flat: &[([f32; 2], f32, f32)]) -> Vec<f32> {
    let mut cum = Vec::with_capacity(flat.len());
    let mut acc = 0.0f32;
    cum.push(0.0);
    for w in flat.windows(2) {
        acc += dist2(w[0].0, w[1].0);
        cum.push(acc);
    }
    cum
}

fn slice_flat_by_arc(flat: &[([f32; 2], f32, f32)], cum: &[f32], s0: f32, s1: f32) -> Vec<([f32; 2], f32, f32)> {
    if s1 - s0 < 0.5 || flat.len() < 2 {
        return Vec::new();
    }
    let mut out = vec![sample_at_arc(flat, cum, s0)];
    for i in 0..flat.len() {
        if cum[i] > s0 + 0.1 && cum[i] < s1 - 0.1 {
            out.push(flat[i]);
        }
    }
    out.push(sample_at_arc(flat, cum, s1));
    out
}

/// Borrador vectorial: devuelve `true` si modificó `drawing`.
pub fn erase_vector(
    drawing: &mut VectorDrawing,
    pos: [f32; 2],
    radius: f32,
    mode: VectorEraserMode,
    extra_obstacles: &[&VectorDrawing],
) -> bool {
    let radius = radius.max(1.0);
    match mode {
        VectorEraserMode::WholeLine => {
            let before = drawing.strokes.len();
            drawing.strokes.retain(|st| {
                let bb = stroke_bounds(st);
                if pos[0] < bb[0] - radius || pos[0] > bb[2] + radius || pos[1] < bb[1] - radius || pos[1] > bb[3] + radius {
                    return true;
                }
                let flat = flatten_stroke(st, 0.75);
                if flat.len() < 2 {
                    return flat.first().is_none_or(|&(p, w, _)| dist2(pos, p) > radius + w * 0.5);
                }
                for win in flat.windows(2) {
                    let (d, t) = point_to_segment(pos, win[0].0, win[1].0);
                    let w = win[0].1 + (win[1].1 - win[0].1) * t;
                    if d <= radius + w * 0.5 {
                        return false;
                    }
                }
                true
            });
            let changed = drawing.strokes.len() != before;
            if changed {
                drawing.touch();
            }
            changed
        }
        VectorEraserMode::Touched => {
            let mut next_strokes = Vec::with_capacity(drawing.strokes.len());
            let mut changed = false;
            for st in &drawing.strokes {
                let bb = stroke_bounds(st);
                if pos[0] < bb[0] - radius || pos[0] > bb[2] + radius || pos[1] < bb[1] - radius || pos[1] > bb[3] + radius {
                    next_strokes.push(st.clone());
                    continue;
                }
                let flat = flatten_stroke(st, 0.5);
                let inside: Vec<bool> = flat.iter().map(|&(p, w, _)| dist2(p, pos) <= radius + w * 0.5).collect();
                if !inside.iter().any(|&b| b) {
                    next_strokes.push(st.clone());
                    continue;
                }
                changed = true;
                let mut cur: Vec<([f32; 2], f32, f32)> = Vec::new();
                for (i, &is_in) in inside.iter().enumerate() {
                    if !is_in {
                        cur.push(flat[i]);
                    } else if cur.len() >= 2 {
                        if let Some(piece) = polyline_to_stroke(&cur, st) {
                            next_strokes.push(piece);
                        }
                        cur.clear();
                    } else {
                        cur.clear();
                    }
                }
                if cur.len() >= 2 {
                    if let Some(piece) = polyline_to_stroke(&cur, st) {
                        next_strokes.push(piece);
                    }
                }
            }
            if changed {
                let mut out = VectorDrawing { strokes: Vec::new(), next_id: drawing.next_id, serial: drawing.serial };
                for s in next_strokes {
                    out.push_stroke(s);
                }
                out.touch();
                *drawing = out;
            }
            changed
        }
        VectorEraserMode::UpToIntersection => {
            // Encuentra el trazo tocado más cercano.
            let mut hit: Option<(usize, f32, f32, Vec<([f32; 2], f32, f32)>, Vec<f32>)> = None;
            for (si, st) in drawing.strokes.iter().enumerate() {
                let bb = stroke_bounds(st);
                if pos[0] < bb[0] - radius || pos[0] > bb[2] + radius || pos[1] < bb[1] - radius || pos[1] > bb[3] + radius {
                    continue;
                }
                let flat = flatten_stroke(st, 0.5);
                if flat.len() < 2 {
                    continue;
                }
                let cum = cumulative_lengths(&flat);
                for seg in 0..(flat.len() - 1) {
                    let (d, t) = point_to_segment(pos, flat[seg].0, flat[seg + 1].0);
                    let w = flat[seg].1 + (flat[seg + 1].1 - flat[seg].1) * t;
                    if d <= radius + w * 0.5 && hit.as_ref().is_none_or(|h| d < h.1) {
                        let s_hit = cum[seg] + (cum[seg + 1] - cum[seg]) * t;
                        hit = Some((si, d, s_hit, flat.clone(), cum.clone()));
                    }
                }
            }
            let Some((hit_idx, _, s_hit, flat, cum)) = hit else { return false };
            let total = *cum.last().unwrap_or(&0.0);
            let mut s_cuts: Vec<f32> = Vec::new();
            let hit_id = drawing.strokes[hit_idx].id;

            let mut collect_intersections = |other: &VectorStroke, is_same: bool| {
                let oflat = flatten_stroke(other, 0.75);
                if oflat.len() < 2 {
                    return;
                }
                for i in 0..(flat.len() - 1) {
                    for j in 0..(oflat.len() - 1) {
                        if is_same && (i as i32 - j as i32).abs() <= 2 {
                            continue;
                        }
                        if let Some((t_ab, _)) = seg_intersect(flat[i].0, flat[i + 1].0, oflat[j].0, oflat[j + 1].0) {
                            let s = cum[i] + (cum[i + 1] - cum[i]) * t_ab;
                            if (s - s_hit).abs() > 0.75 {
                                s_cuts.push(s);
                            }
                        }
                    }
                }
            };

            for (si, st) in drawing.strokes.iter().enumerate() {
                let is_same = si == hit_idx && st.id == hit_id;
                collect_intersections(st, is_same);
            }
            for extra in extra_obstacles {
                for st in &extra.strokes {
                    collect_intersections(st, false);
                }
            }

            let s_prev = s_cuts.iter().copied().filter(|&s| s < s_hit).fold(0.0f32, f32::max);
            let s_next = s_cuts.iter().copied().filter(|&s| s > s_hit).fold(total, f32::min);

            let template = drawing.strokes.remove(hit_idx);
            if template.closed && s_prev > 0.0 && s_next < total {
                // Trazo cerrado: quita [s_prev, s_next] y une el resto en un único trazo abierto.
                let mut rest = slice_flat_by_arc(&flat, &cum, s_next, total);
                let head = slice_flat_by_arc(&flat, &cum, 0.0, s_prev);
                rest.extend(head);
                if let Some(piece) = polyline_to_stroke(&rest, &template) {
                    drawing.push_stroke(piece);
                }
            } else {
                let left = slice_flat_by_arc(&flat, &cum, 0.0, s_prev);
                let right = slice_flat_by_arc(&flat, &cum, s_next, total);
                if let Some(piece) = polyline_to_stroke(&left, &template) {
                    drawing.push_stroke(piece);
                }
                if let Some(piece) = polyline_to_stroke(&right, &template) {
                    drawing.push_stroke(piece);
                }
            }
            drawing.touch();
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_eval_and_subdivide_preserve_curve() {
        let p0 = [0.0, 0.0];
        let c1 = [20.0, 60.0];
        let c2 = [80.0, -20.0];
        let p3 = [100.0, 0.0];
        let mid_eval = eval_cubic(p0, c1, c2, p3, 0.5);
        let (l1, l2, mid, r1, r2) = subdivide_cubic(p0, c1, c2, p3, 0.5);
        assert!(dist2(mid_eval, mid) < 1e-4);
        assert!(dist2(eval_cubic(p0, c1, c2, p3, 0.25), eval_cubic(p0, l1, l2, mid, 0.5)) < 1e-3);
        assert!(dist2(eval_cubic(p0, c1, c2, p3, 0.75), eval_cubic(mid, r1, r2, p3, 0.5)) < 1e-3);
    }

    #[test]
    fn fit_polyline_and_rasterize_csp_brush() {
        let samples: Vec<([f32; 2], f32)> = (0..40)
            .map(|i| {
                let t = i as f32 / 39.0;
                ([16.0 + t * 96.0, 64.0 + (t * std::f32::consts::PI * 2.0).sin() * 20.0], 0.3 + 0.7 * t)
            })
            .collect();
        let st = fit_polyline_to_stroke(&samples, 1.5, [20, 30, 60, 255], BrushPreset::GPen, 10.0, None).unwrap();
        assert!(st.points.len() >= 4 && st.points.len() < samples.len());
        let mut d = VectorDrawing::default();
        d.push_stroke(st);
        let surf = rasterize_vector_drawing(&d, 128, 128);
        assert!(!surf.is_empty());
        assert!(surf.allocated_tiles() >= 2);
    }

    #[test]
    fn vector_magnet_joins_nearby_endpoints() {
        let mut d = VectorDrawing::default();
        let a = fit_polyline_to_stroke(&[([10.0, 10.0], 0.8), ([50.0, 10.0], 0.8)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 6.0, None).unwrap();
        d.push_stroke(a);
        let mut b = fit_polyline_to_stroke(&[([52.0, 11.0], 0.8), ([90.0, 10.0], 0.8)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 6.0, None).unwrap();
        let merged = try_vector_magnet(&mut d, &mut b, 8.0);
        assert!(merged);
        assert_eq!(d.strokes.len(), 1);
        assert!(d.strokes[0].points.len() >= 3);
    }

    #[test]
    fn vector_eraser_up_to_intersection_trims_cleanly() {
        let mut d = VectorDrawing::default();
        let horiz = fit_polyline_to_stroke(&[([10.0, 50.0], 1.0), ([110.0, 50.0], 1.0)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 4.0, None).unwrap();
        let vert = fit_polyline_to_stroke(&[([60.0, 10.0], 1.0), ([60.0, 90.0], 1.0)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 4.0, None).unwrap();
        d.push_stroke(horiz);
        d.push_stroke(vert);
        // Borra la mitad izquierda de la línea horizontal; debe recortar exactamente en x=60.
        let changed = erase_vector(&mut d, [30.0, 50.0], 4.0, VectorEraserMode::UpToIntersection, &[]);
        assert!(changed);
        assert_eq!(d.strokes.len(), 2);
        // El fragmento restante de la horizontal debe empezar cerca de x=60 y terminar cerca de x=110.
        let rem = d.strokes.iter().find(|s| s.points.iter().any(|p| p.pos[0] > 90.0)).unwrap();
        let min_x = rem.points.iter().map(|p| p.pos[0]).fold(f32::INFINITY, f32::min);
        let max_x = rem.points.iter().map(|p| p.pos[0]).fold(f32::NEG_INFINITY, f32::max);
        assert!((min_x - 60.0).abs() < 2.0, "min_x={min_x}");
        assert!((max_x - 110.0).abs() < 2.0, "max_x={max_x}");
    }

    #[test]
    fn vector_eraser_refer_other_layer_obstacle() {
        let mut target = VectorDrawing::default();
        target.push_stroke(fit_polyline_to_stroke(&[([10.0, 50.0], 1.0), ([110.0, 50.0], 1.0)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 4.0, None).unwrap());
        let mut other = VectorDrawing::default();
        other.push_stroke(fit_polyline_to_stroke(&[([70.0, 10.0], 1.0), ([70.0, 90.0], 1.0)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 4.0, None).unwrap());
        assert!(erase_vector(&mut target, [30.0, 50.0], 4.0, VectorEraserMode::UpToIntersection, &[&other]));
        assert_eq!(target.strokes.len(), 1);
        let min_x = target.strokes[0].points.iter().map(|p| p.pos[0]).fold(f32::INFINITY, f32::min);
        assert!((min_x - 70.0).abs() < 2.0, "min_x={min_x}");
    }

    #[test]
    fn control_point_insert_split_pinch_simplify_width() {
        let mut d = VectorDrawing::default();
        let mut st = fit_polyline_to_stroke(&[([0.0, 0.0], 0.5), ([50.0, 40.0], 0.8), ([100.0, 0.0], 0.5)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 8.0, None).unwrap();
        let before_n = st.points.len();
        assert!(insert_point(&mut st, 0, 0.5).is_some());
        assert_eq!(st.points.len(), before_n + 1);
        toggle_corner(&mut st, 1);
        assert!(st.points[1].corner);
        pinch_stroke(&mut st, [50.0, 40.0], [0.0, -10.0], 30.0, true);
        d.push_stroke(st);
        assert!(apply_width_brush(&mut d, [50.0, 30.0], 25.0, WidthEditMode::Thicken, 4.0));
        assert!(split_stroke_at(&mut d, 0, 1, 0.5));
        assert_eq!(d.strokes.len(), 2);
    }

    #[test]
    fn closed_stroke_fill_rasterizes_interior() {
        let mut d = VectorDrawing::default();
        let mut st = VectorStroke {
            id: 0,
            points: vec![
                VectorPoint::corner([20.0, 20.0], 2.0),
                VectorPoint::corner([80.0, 20.0], 2.0),
                VectorPoint::corner([80.0, 80.0], 2.0),
                VectorPoint::corner([20.0, 80.0], 2.0),
            ],
            closed: true,
            color: [0, 0, 0, 255],
            preset: BrushPreset::GPen,
            base_size: 2.0,
            params: None,
            fill: Some([220, 80, 60, 255]),
            bone_weights: Vec::new(),
        };
        recompute_smooth_handles(&mut st.points, true);
        d.push_stroke(st);
        let surf = rasterize_vector_drawing(&d, 100, 100);
        let px = surf.pixel(50, 50);
        assert_eq!(px, [220, 80, 60, 255]);
    }
}
