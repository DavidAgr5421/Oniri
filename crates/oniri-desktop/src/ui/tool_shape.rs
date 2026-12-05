//! Figura (U): línea, rectángulo, elipse, polilínea, polígono; y Rotar vista (R).
#![allow(unused_imports, unused_variables)]
use super::rail::{Glyph, ToolIcon};
use super::subtool_cfg::{gear_button, row_background, subtool_list, subtool_row_icon, ROW_H};
use super::tool_transform::drag_row;
use super::widgets;
use super::prelude::*;
use crate::document::SelectMode;
use egui::{Color32, Pos2, Sense, Stroke, Vec2};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ShapeSub {
    Line,
    Polyline,
    Rect,
    Ellipse,
    Polygon,
    /// Curva cuadrática: arrastra la línea y mueve el ratón para curvarla.
    Curve,
    /// Curva continua: spline que pasa por los puntos pulsados.
    SplineCurve,
    /// Bézier cúbica: clic y arrastre fijan ancla y tirador.
    Bezier,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ShapeStyle {
    Line,
    Fill,
    LineAndFill,
}

/// Estado de UI de este módulo.
pub(crate) struct ShapeUi {
    pub sub: ShapeSub,
    pub style: ShapeStyle,
    pub corners: u32,
    /// Arrastre en curso (coordenadas de documento).
    pub start: Option<Pos2>,
    pub current: Pos2,
    /// Puntos de la polilínea en construcción (documento).
    pub poly: Vec<Pos2>,
    /// Rotación de vista: (ángulo del puntero al empezar, rotación de la vista al empezar).
    pub rot_drag: Option<(f32, f32)>,
    /// Radio de esquinas del rectángulo (px de documento; 0 = esquinas vivas).
    pub round: f32,
    /// "Rotar después de crear" para rectángulo, elipse y polígono.
    pub rotate_after: bool,
    /// Figura creada pendiente de rotar con el ratón.
    pub pending_rot: Option<PendingRot>,
    /// Curva: línea ya trazada a la espera de curvarla.
    pub curve: Option<(Pos2, Pos2)>,
    /// Curva continua: puntos de control.
    pub spline: Vec<Pos2>,
    /// Bézier: anclas con su tirador de salida (el de entrada es simétrico).
    pub bez: Vec<(Pos2, Vec2)>,
}

/// Figura cerrada esperando el clic que fija su rotación.
#[derive(Clone, Debug)]
pub(crate) struct PendingRot {
    pub sub: ShapeSub,
    pub pts: Vec<Pos2>,
    pub center: Pos2,
    pub ref_angle: f32,
    pub angle: f32,
}

impl ShapeUi {
    /// Al cambiar de documento (se conservan las preferencias).
    pub(super) fn reset_document(&mut self) {
        (self.start, self.rot_drag, self.pending_rot, self.curve) = (None, None, None, None);
        self.poly.clear();
        self.spline.clear();
        self.bez.clear();
    }
}

impl Default for ShapeUi {
    fn default() -> Self {
        Self {
            sub: ShapeSub::Line,
            style: ShapeStyle::Line,
            corners: 6,
            start: None,
            current: Pos2::ZERO,
            poly: Vec::new(),
            rot_drag: None,
            round: 0.0,
            rotate_after: false,
            pending_rot: None,
            curve: None,
            spline: Vec::new(),
            bez: Vec::new(),
        }
    }
}

/// Contorno (doc) de una figura de arrastre. Cerrado = el último punto repite el primero.
fn shape_outline(sub: ShapeSub, start: Pos2, end: Pos2, shift: bool, alt: bool, corners: u32, round: f32) -> Vec<Pos2> {
    let mut d = end - start;
    match sub {
        ShapeSub::Line => {
            if shift && d.length() > 0.0 {
                let step = PI / 4.0;
                let ang = (d.y.atan2(d.x) / step).round() * step;
                d = Vec2::angled(ang) * d.length();
            }
            if alt {
                vec![start - d, start + d]
            } else {
                vec![start, start + d]
            }
        }
        ShapeSub::Rect | ShapeSub::Ellipse | ShapeSub::Polygon => {
            if shift {
                let m = d.x.abs().max(d.y.abs());
                d = Vec2::new(m * if d.x < 0.0 { -1.0 } else { 1.0 }, m * if d.y < 0.0 { -1.0 } else { 1.0 });
            }
            let (c, r) = if alt {
                (start, Vec2::new(d.x.abs(), d.y.abs()))
            } else {
                (start + d * 0.5, Vec2::new(d.x.abs() * 0.5, d.y.abs() * 0.5))
            };
            match sub {
                ShapeSub::Rect => {
                    let (a, b) = (c - r, c + r);
                    if round > 0.5 {
                        rounded_rect(a, b, round)
                    } else {
                        vec![a, Pos2::new(b.x, a.y), b, Pos2::new(a.x, b.y), a]
                    }
                }
                ShapeSub::Ellipse => {
                    let per = TAU * (r.x + r.y) * 0.5;
                    let n = ((per / 2.0) as usize).clamp(24, 4000);
                    (0..=n)
                        .map(|i| {
                            let t = i as f32 / n as f32 * TAU;
                            Pos2::new(c.x + r.x * t.cos(), c.y + r.y * t.sin())
                        })
                        .collect()
                }
                _ => {
                    let n = corners.clamp(3, 12) as usize;
                    (0..=n)
                        .map(|i| {
                            let t = (i % n) as f32 / n as f32 * TAU - FRAC_PI_2;
                            Pos2::new(c.x + r.x * t.cos(), c.y + r.y * t.sin())
                        })
                        .collect()
                }
            }
        }
        ShapeSub::Polyline | ShapeSub::Curve | ShapeSub::SplineCurve | ShapeSub::Bezier => vec![start, end],
    }
}

/// Inserta puntos intermedios para que no haya tramos mayores que `step` px.
fn densify(pts: &[Pos2], step: f32) -> Vec<Pos2> {
    let mut out = Vec::with_capacity(pts.len());
    for (i, &p) in pts.iter().enumerate() {
        if i > 0 {
            let q = pts[i - 1];
            let len = (p - q).length();
            let n = (len / step).floor() as usize;
            for k in 1..=n {
                out.push(q + (p - q) * (k as f32 * step / len));
            }
        }
        out.push(p);
    }
    out
}

// ---------------------------------------------------------------------------
// Curvas
// ---------------------------------------------------------------------------

/// Punto de la curva cuadrática `a`–`c`–`b` en `t`.
pub(crate) fn quad_point(a: Pos2, c: Pos2, b: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    Pos2::new(u * u * a.x + 2.0 * u * t * c.x + t * t * b.x, u * u * a.y + 2.0 * u * t * c.y + t * t * b.y)
}

/// Punto de la Bézier cúbica `p0..p3` en `t`.
pub(crate) fn cubic_point(p0: Pos2, p1: Pos2, p2: Pos2, p3: Pos2, t: f32) -> Pos2 {
    let u = 1.0 - t;
    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    Pos2::new(w0 * p0.x + w1 * p1.x + w2 * p2.x + w3 * p3.x, w0 * p0.y + w1 * p1.y + w2 * p2.y + w3 * p3.y)
}

/// Número de muestras para un tramo de longitud aproximada `len` (≈ 1 punto cada 2 px).
fn samples_for(len: f32) -> usize {
    ((len / 2.0) as usize).clamp(4, 600)
}

/// Punto de control de la cuadrática que hace pasar la curva por `through` en su mitad.
pub(crate) fn quad_control_through(a: Pos2, b: Pos2, through: Pos2) -> Pos2 {
    let mid = a.lerp(b, 0.5);
    mid + (through - mid) * 2.0
}

/// Cuadrática muestreada (incluye ambos extremos).
pub(crate) fn quad_curve(a: Pos2, c: Pos2, b: Pos2) -> Vec<Pos2> {
    let n = samples_for((c - a).length() + (b - c).length());
    (0..=n).map(|i| quad_point(a, c, b, i as f32 / n as f32)).collect()
}

/// Camino de Bézier cúbicas por las anclas `(posición, tirador)`; el tirador de entrada de cada
/// ancla es el opuesto al de salida. Pasa exactamente por todas las anclas.
pub(crate) fn bezier_path(anchors: &[(Pos2, Vec2)]) -> Vec<Pos2> {
    let mut out: Vec<Pos2> = Vec::new();
    if anchors.len() == 1 {
        return vec![anchors[0].0];
    }
    for w in anchors.windows(2) {
        let ((a, ha), (b, hb)) = (w[0], w[1]);
        let (p1, p2) = (a + ha, b - hb);
        let n = samples_for((p1 - a).length() + (p2 - p1).length() + (b - p2).length());
        let from = if out.is_empty() { 0 } else { 1 };
        out.extend((from..=n).map(|i| cubic_point(a, p1, p2, b, i as f32 / n as f32)));
    }
    out
}

/// Spline Catmull-Rom uniforme que pasa por todos los puntos de control.
pub(crate) fn spline_through(pts: &[Pos2]) -> Vec<Pos2> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mut out = Vec::new();
    for i in 0..pts.len() - 1 {
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p0 = if i == 0 { p1 } else { pts[i - 1] };
        let p3 = if i + 2 < pts.len() { pts[i + 2] } else { p2 };
        let n = samples_for((p2 - p1).length());
        let from = if i == 0 { 0 } else { 1 };
        for k in from..=n {
            let t = k as f32 / n as f32;
            let (t2, t3) = (t * t, t * t * t);
            let f = |a: f32, b: f32, c: f32, d: f32| 0.5 * (2.0 * b + (-a + c) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (-a + 3.0 * b - 3.0 * c + d) * t3);
            out.push(Pos2::new(f(p0.x, p1.x, p2.x, p3.x), f(p0.y, p1.y, p2.y, p3.y)));
        }
    }
    out
}

/// Contorno cerrado (el último punto repite el primero) de un rectángulo con esquinas redondeadas.
pub(crate) fn rounded_rect(a: Pos2, b: Pos2, radius: f32) -> Vec<Pos2> {
    let (x0, x1, y0, y1) = (a.x.min(b.x), a.x.max(b.x), a.y.min(b.y), a.y.max(b.y));
    let r = radius.min((x1 - x0) * 0.5).min((y1 - y0) * 0.5).max(0.0);
    let n = ((r / 2.0) as usize).clamp(4, 64);
    let corners = [
        (Pos2::new(x0 + r, y0 + r), PI),
        (Pos2::new(x1 - r, y0 + r), 1.5 * PI),
        (Pos2::new(x1 - r, y1 - r), 0.0),
        (Pos2::new(x0 + r, y1 - r), FRAC_PI_2),
    ];
    let mut out = Vec::with_capacity(4 * (n + 1) + 1);
    for (c, a0) in corners {
        for i in 0..=n {
            let t = a0 + i as f32 / n as f32 * FRAC_PI_2;
            out.push(Pos2::new(c.x + r * t.cos(), c.y + r * t.sin()));
        }
    }
    out.push(out[0]);
    out
}

/// Gira `pts` un ángulo `ang` (rad) alrededor de `c`.
pub(crate) fn rotate_about(pts: &[Pos2], c: Pos2, ang: f32) -> Vec<Pos2> {
    let (s, co) = ang.sin_cos();
    pts.iter().map(|&p| {
        let d = p - c;
        Pos2::new(c.x + d.x * co - d.y * s, c.y + d.x * s + d.y * co)
    }).collect()
}

/// Centro de la caja de `pts`.
fn bbox_center(pts: &[Pos2]) -> Pos2 {
    let (mut lo, mut hi) = (Pos2::new(f32::MAX, f32::MAX), Pos2::new(f32::MIN, f32::MIN));
    for p in pts {
        lo = Pos2::new(lo.x.min(p.x), lo.y.min(p.y));
        hi = Pos2::new(hi.x.max(p.x), hi.y.max(p.y));
    }
    lo.lerp(hi, 0.5)
}

fn is_closed(sub: ShapeSub) -> bool {
    matches!(sub, ShapeSub::Rect | ShapeSub::Ellipse | ShapeSub::Polygon)
}

/// Como `subtool_row_icon`, con un icono de líneas propio (coordenadas -1..1) para las formas sin
/// glifo en el riel.
pub(super) fn line_icon_row(ui: &mut egui::Ui, name: &str, active: bool, paths: &[&[(f32, f32)]]) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, active, name));
    let p = ui.painter();
    row_background(p, rect, active, resp.hovered());
    let fg = if active { pal::TEXT() } else { pal::TEXT_DIM() };
    let c = Pos2::new(rect.left() + 16.0, rect.center().y);
    for path in paths {
        p.add(egui::Shape::line(path.iter().map(|&(x, y)| c + Vec2::new(x, y) * 6.3).collect(), Stroke::new(1.4_f32, fg)));
    }
    p.text(Pos2::new(rect.left() + 30.0, c.y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(11.5), pal::TEXT());
    if active {
        gear_button(ui, rect, resp.id);
    }
    resp
}

/// Icono de lista de las figuras sin glifo en el riel.
fn shape_icon(sub: ShapeSub) -> &'static [&'static [(f32, f32)]] {
    match sub {
        ShapeSub::Line => &[&[(-0.85, 0.85), (0.85, -0.85)]],
        ShapeSub::Rect => &[&[(-0.9, -0.7), (0.9, -0.7), (0.9, 0.7), (-0.9, 0.7), (-0.9, -0.7)]],
        ShapeSub::Polygon => &[&[(0.0, -0.95), (0.85, -0.48), (0.85, 0.48), (0.0, 0.95), (-0.85, 0.48), (-0.85, -0.48), (0.0, -0.95)]],
        ShapeSub::Curve => &[&[(-0.9, 0.65), (-0.65, -0.05), (-0.35, -0.45), (0.0, -0.6), (0.35, -0.45), (0.65, -0.05), (0.9, 0.65)]],
        ShapeSub::SplineCurve => &[&[(-0.95, 0.3), (-0.7, -0.4), (-0.4, -0.6), (-0.15, -0.35), (0.15, 0.35), (0.4, 0.6), (0.7, 0.4), (0.95, -0.3)]],
        ShapeSub::Bezier => &[
            &[(-0.9, 0.8), (-0.55, 0.0), (0.0, -0.3), (0.55, 0.0), (0.9, 0.8)],
            &[(-0.8, -0.65), (0.8, -0.65)],
            &[(0.0, -0.65), (0.0, -0.3)],
        ],
        ShapeSub::Polyline | ShapeSub::Ellipse => &[],
    }
}

impl OniriApp {
    /// Dibuja `pts` (doc) con el motor de pincel real, sin estabilización.
    fn shape_stroke_points(&mut self, pts: &[Pos2]) {
        let pts = densify(pts, 2.0);
        if pts.len() < 2 {
            return;
        }
        let stab = self.brush_settings.stabilization;
        self.brush_settings.stabilization = 0.0;
        self.stroke_begin(pts[0], 1.0);
        for &p in &pts[1..] {
            self.stroke_move(p, 1.0, true);
        }
        self.stroke_end();
        self.brush_settings.stabilization = stab;
    }

    /// Rellena el polígono (doc) con el color primario mediante la selección.
    fn shape_fill_polygon(&mut self, pts: &[Pos2]) {
        if pts.len() < 3 {
            return;
        }
        if self.doc.has_selection() {
            self.status_msg = "Relleno de figura con selección activa: próximamente".into();
            return;
        }
        let poly: Vec<[f32; 2]> = pts.iter().map(|p| [p.x, p.y]).collect();
        let color = self.color_u8();
        self.doc.select_polygon(&poly, SelectMode::New);
        let r = self.doc.paint_region_with(|rgba, _, _| {
            for p in rgba.chunks_exact_mut(4) {
                p.copy_from_slice(&color);
            }
        });
        if let Err(e) = r {
            self.status_msg = e.into();
        }
        self.doc.deselect();
    }

    /// Confirma una figura: relleno primero y contorno después.
    fn shape_commit(&mut self, sub: ShapeSub, pts: Vec<Pos2>) {
        let style = self.ui.shape.style;
        let closed = is_closed(sub);
        let fillable = closed || (sub == ShapeSub::Polyline && pts.len() >= 3);
        let want_fill = fillable && style != ShapeStyle::Line;
        let want_line = style != ShapeStyle::Fill || !fillable;
        if want_fill {
            self.shape_fill_polygon(&pts);
        }
        if want_line {
            self.shape_stroke_points(&pts);
        }
    }

    fn shape_cancel(&mut self) {
        let s = &mut self.ui.shape;
        s.start = None;
        s.poly.clear();
        s.curve = None;
        s.spline.clear();
        s.bez.clear();
        s.pending_rot = None;
    }

    fn shape_finish_polyline(&mut self) {
        let mut pts = std::mem::take(&mut self.ui.shape.poly);
        pts.dedup_by(|a, b| (*a - *b).length() < 0.5);
        if pts.len() >= 2 {
            self.shape_commit(ShapeSub::Polyline, pts);
        }
    }

    /// Termina la curva continua / Bézier en construcción.
    fn shape_finish_path(&mut self) {
        let mut pts = std::mem::take(&mut self.ui.shape.spline);
        pts.dedup_by(|a, b| (*a - *b).length() < 0.5);
        if pts.len() >= 2 {
            self.shape_commit(ShapeSub::SplineCurve, spline_through(&pts));
        }
        let mut anchors = std::mem::take(&mut self.ui.shape.bez);
        anchors.dedup_by(|a, b| (a.0 - b.0).length() < 0.5);
        if anchors.len() >= 2 {
            self.shape_commit(ShapeSub::Bezier, bezier_path(&anchors));
        }
    }

    /// Fin del arrastre de una figura cerrada: la confirma o la deja pendiente de rotar.
    fn shape_finish_closed(&mut self, sub: ShapeSub, pts: Vec<Pos2>) {
        if self.ui.shape.rotate_after && is_closed(sub) {
            let center = bbox_center(&pts);
            let cur = self.ui.shape.current;
            let ref_angle = (cur.y - center.y).atan2(cur.x - center.x);
            self.ui.shape.pending_rot = Some(PendingRot { sub, pts, center, ref_angle, angle: 0.0 });
        } else {
            self.shape_commit(sub, pts);
        }
    }

    pub(crate) fn shape_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        let mods = ctx.input(|i| i.modifiers);
        let sub = self.ui.shape.sub;
        let pos = response.interact_pointer_pos().or_else(|| response.hover_pos());
        if let Some(p) = pos {
            self.ui.shape.current = self.to_doc(cv, p);
        }
        let cur = self.ui.shape.current;
        // Rotación pendiente: el ratón gira la figura, un clic la confirma.
        if let Some(pr) = self.ui.shape.pending_rot.as_mut() {
            let mut ang = (cur.y - pr.center.y).atan2(cur.x - pr.center.x) - pr.ref_angle;
            if mods.shift {
                let step = PI / 12.0;
                ang = (ang / step).round() * step;
            }
            pr.angle = ang;
            if response.clicked() || response.drag_started_by(egui::PointerButton::Primary) {
                let pr = self.ui.shape.pending_rot.take().unwrap();
                let pts = rotate_about(&pr.pts, pr.center, pr.angle);
                self.shape_commit(pr.sub, pts);
            }
            return;
        }
        match sub {
            ShapeSub::Polyline => {
                if response.double_clicked() {
                    self.shape_finish_polyline();
                } else if response.clicked() {
                    self.ui.shape.poly.push(cur);
                }
                return;
            }
            ShapeSub::SplineCurve => {
                if response.double_clicked() {
                    self.shape_finish_path();
                } else if response.clicked() {
                    self.ui.shape.spline.push(cur);
                }
                return;
            }
            ShapeSub::Bezier => {
                if response.double_clicked() {
                    self.shape_finish_path();
                } else if response.drag_started_by(egui::PointerButton::Primary) {
                    self.ui.shape.bez.push((cur, Vec2::ZERO));
                } else if response.dragged_by(egui::PointerButton::Primary) {
                    if let Some(last) = self.ui.shape.bez.last_mut() {
                        last.1 = cur - last.0;
                    }
                } else if response.clicked() {
                    self.ui.shape.bez.push((cur, Vec2::ZERO));
                }
                return;
            }
            ShapeSub::Curve => {
                if let Some((a, b)) = self.ui.shape.curve {
                    if response.clicked() || response.drag_started_by(egui::PointerButton::Primary) {
                        self.ui.shape.curve = None;
                        let c = quad_control_through(a, b, cur);
                        self.shape_commit(ShapeSub::Curve, quad_curve(a, c, b));
                    }
                    return;
                }
            }
            _ => {}
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(p) = pos {
                let d = self.to_doc(cv, p);
                self.ui.shape.start = Some(d);
                self.ui.shape.current = d;
            }
        }
        if response.drag_stopped() {
            if let Some(start) = self.ui.shape.start.take() {
                let end = self.ui.shape.current;
                if (end - start).length() > 1.0 {
                    let pts = shape_outline(sub, start, end, mods.shift, mods.alt, self.ui.shape.corners, self.ui.shape.round);
                    if sub == ShapeSub::Curve {
                        self.ui.shape.curve = Some((pts[0], pts[1]));
                    } else {
                        self.shape_finish_closed(sub, pts);
                    }
                }
            }
        }
    }

    pub(crate) fn rotate_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        if response.double_clicked() {
            self.viewport.rotation_rad = 0.0;
            self.ui.shape.rot_drag = None;
            return;
        }
        let center = cv.panel.center();
        let angle_at = |p: Pos2| (p.y - center.y).atan2(p.x - center.x);
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(p) = response.interact_pointer_pos() {
                self.ui.shape.rot_drag = Some((angle_at(p), self.viewport.rotation_rad));
            }
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some((a0, r0)), Some(p)) = (self.ui.shape.rot_drag, response.interact_pointer_pos()) {
                let mut r = r0 + (angle_at(p) - a0);
                if ctx.input(|i| i.modifiers.shift) {
                    let step = PI / 4.0;
                    r = (r / step).round() * step;
                }
                self.viewport.rotation_rad = r.rem_euclid(TAU);
                if self.viewport.rotation_rad > PI {
                    self.viewport.rotation_rad -= TAU;
                }
            }
        }
        if response.drag_stopped() {
            self.ui.shape.rot_drag = None;
        }
    }

    pub(crate) fn shape_overlay(&mut self, painter: &egui::Painter, cv: CanvasView) {
        if self.tool_mode != ToolMode::Shape {
            return;
        }
        let s = &self.ui.shape;
        let mods = painter.ctx().input(|i| i.modifiers);
        let stroke = Stroke::new(1.2_f32, pal::HIGHLIGHT());
        let fill = Color32::from_rgba_unmultiplied(pal::HIGHLIGHT().r(), pal::HIGHLIGHT().g(), pal::HIGHLIGHT().b(), 38);
        let want_fill = s.style != ShapeStyle::Line;
        let to_screen = |pts: &[Pos2]| -> Vec<Pos2> { pts.iter().map(|&p| self.to_screen(cv, p)).collect() };
        let hover_doc = painter.ctx().input(|i| i.pointer.hover_pos()).map(|h| self.to_doc(cv, h));
        // Figura pendiente de rotar.
        if let Some(pr) = &s.pending_rot {
            let pts = to_screen(&rotate_about(&pr.pts, pr.center, pr.angle));
            if want_fill {
                painter.add(egui::Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
            }
            painter.add(egui::Shape::line(pts, stroke));
            painter.circle_stroke(self.to_screen(cv, pr.center), 3.0, stroke);
            return;
        }
        match s.sub {
            ShapeSub::Polyline => {
                if s.poly.is_empty() {
                    return;
                }
                let mut pts = to_screen(&s.poly);
                if let Some(h) = painter.ctx().input(|i| i.pointer.hover_pos()) {
                    pts.push(h);
                }
                if want_fill && pts.len() >= 3 {
                    painter.add(egui::Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
                }
                painter.add(egui::Shape::line(pts, stroke));
                return;
            }
            ShapeSub::SplineCurve => {
                if s.spline.is_empty() {
                    return;
                }
                let mut ctl = s.spline.clone();
                if let Some(h) = hover_doc {
                    ctl.push(h);
                }
                for p in to_screen(&s.spline) {
                    painter.circle_stroke(p, 2.5, stroke);
                }
                painter.add(egui::Shape::line(to_screen(&spline_through(&ctl)), stroke));
                return;
            }
            ShapeSub::Bezier => {
                if s.bez.is_empty() {
                    return;
                }
                let mut anchors = s.bez.clone();
                if let Some(h) = hover_doc {
                    if !painter.ctx().input(|i| i.pointer.primary_down()) {
                        anchors.push((h, Vec2::ZERO));
                    }
                }
                painter.add(egui::Shape::line(to_screen(&bezier_path(&anchors)), stroke));
                let hs = Stroke::new(1.0_f32, pal::TEXT_DIM());
                for (a, hnd) in &s.bez {
                    let (pa, po, pi) = (self.to_screen(cv, *a), self.to_screen(cv, *a + *hnd), self.to_screen(cv, *a - *hnd));
                    painter.line_segment([pi, po], hs);
                    painter.circle_filled(po, 2.5, pal::HIGHLIGHT());
                    painter.circle_filled(pi, 2.5, pal::HIGHLIGHT());
                    painter.rect_stroke(egui::Rect::from_center_size(pa, Vec2::splat(6.0)), 0.0, stroke, egui::StrokeKind::Middle);
                }
                return;
            }
            ShapeSub::Curve => {
                if let (Some((a, b)), Some(h)) = (s.curve, hover_doc) {
                    let c = quad_control_through(a, b, h);
                    painter.add(egui::Shape::line(to_screen(&quad_curve(a, c, b)), stroke));
                    return;
                }
            }
            _ => {}
        }
        let Some(start) = s.start else { return };
        let doc_pts = shape_outline(s.sub, start, s.current, mods.shift, mods.alt, s.corners, s.round);
        let pts = to_screen(&doc_pts);
        if is_closed(s.sub) && want_fill {
            painter.add(egui::Shape::convex_polygon(pts.clone(), fill, Stroke::NONE));
        }
        painter.add(egui::Shape::line(pts, stroke));
    }

    pub(crate) fn shape_subtools(&mut self, ui: &mut egui::Ui) {
        subtool_list(ui, |ui| {
            if self.tool_mode == ToolMode::Rotate {
                subtool_row_icon(ui, Some(ToolIcon::Local(Glyph::Rotate)), "Rotar vista", true);
                return;
            }
            let items = [
                ("Línea recta", ShapeSub::Line),
                ("Polilínea", ShapeSub::Polyline),
                ("Rectángulo", ShapeSub::Rect),
                ("Elipse", ShapeSub::Ellipse),
                ("Polígono", ShapeSub::Polygon),
                ("Curva", ShapeSub::Curve),
                ("Curva continua", ShapeSub::SplineCurve),
                ("Bézier", ShapeSub::Bezier),
            ];
            for (name, s) in items {
                let active = self.ui.shape.sub == s;
                let resp = match s {
                    ShapeSub::Polyline => subtool_row_icon(ui, Some(ToolIcon::Local(Glyph::Polyline)), name, active),
                    ShapeSub::Ellipse => subtool_row_icon(ui, Some(ToolIcon::Local(Glyph::Ellipse)), name, active),
                    _ => line_icon_row(ui, name, active, shape_icon(s)),
                };
                if resp.clicked() {
                    self.ui.shape.sub = s;
                    self.shape_cancel();
                }
            }
        });
    }

    pub(crate) fn shape_properties(&mut self, ui: &mut egui::Ui) {
        if self.tool_mode == ToolMode::Rotate {
            let mut deg = self.viewport.rotation_rad.to_degrees();
            if drag_row(ui, "Ángulo", &mut deg, "°").changed() {
                self.viewport.rotation_rad = deg.to_radians();
            }
            match widgets::button_row(ui, &[("⟲ 15°", true), ("⟳ 15°", true), ("Restablecer", true)]) {
                Some(0) => self.viewport.rotation_rad -= 15f32.to_radians(),
                Some(1) => self.viewport.rotation_rad += 15f32.to_radians(),
                Some(_) => self.viewport.rotation_rad = 0.0,
                None => {}
            }
            widgets::separator(ui);
            widgets::hint(ui, "Arrastra para rotar · Shift: pasos de 45° · doble clic: restablecer");
            return;
        }
        const STYLES: [ShapeStyle; 3] = [ShapeStyle::Line, ShapeStyle::Fill, ShapeStyle::LineAndFill];
        ui.label(egui::RichText::new("Línea y relleno").size(11.5).strong().color(pal::TEXT()));
        let cur = STYLES.iter().position(|s| *s == self.ui.shape.style).unwrap_or(0);
        if let Some(i) = widgets::segmented(ui, &["Línea", "Relleno", "Ambos"], cur) {
            self.ui.shape.style = STYLES[i];
        }
        widgets::num_slider(ui, "Grosor de línea", &mut self.brush_settings.size, 1.0..=200.0, " px", 0);
        let sub = self.ui.shape.sub;
        let closed = is_closed(sub);
        if closed {
            widgets::section(ui, "Opciones");
            if sub == ShapeSub::Polygon {
                let mut n = self.ui.shape.corners as i32;
                if widgets::int_slider(ui, "Esquinas", &mut n, 3..=12, "").changed() {
                    self.ui.shape.corners = n as u32;
                }
            }
            if sub == ShapeSub::Rect {
                widgets::num_slider(ui, "Radio esquinas", &mut self.ui.shape.round, 0.0..=200.0, " px", 0);
            }
            widgets::check(ui, &mut self.ui.shape.rotate_after, "Rotar después de crear");
        }
        widgets::separator(ui);
        widgets::hint(ui, "Shift: ángulo de 45° / proporción fija");
        widgets::hint(ui, "Alt: desde el centro");
        match sub {
            ShapeSub::Polyline => widgets::hint(ui, "Clic: añade punto · doble clic/Enter: termina · Esc: cancela"),
            ShapeSub::Curve => widgets::hint(ui, "Arrastra la línea, mueve el ratón para curvarla y haz clic para confirmar"),
            ShapeSub::SplineCurve => widgets::hint(ui, "Clic: añade punto de paso · doble clic/Enter: termina · Esc: cancela"),
            ShapeSub::Bezier => widgets::hint(ui, "Clic y arrastre: ancla con tirador · doble clic/Enter: termina · Esc: cancela"),
            _ => {}
        }
        if self.ui.shape.rotate_after && closed {
            widgets::hint(ui, "Tras dibujar, mueve el ratón para rotar (Shift: pasos de 15°) y haz clic");
        }
    }

    pub(crate) fn shape_shortcuts(&mut self, ctx: &egui::Context) {
        if self.tool_mode != ToolMode::Shape {
            return;
        }
        let sh = &self.ui.shape;
        let in_progress = sh.start.is_some()
            || !sh.poly.is_empty()
            || !sh.spline.is_empty()
            || !sh.bez.is_empty()
            || sh.curve.is_some()
            || sh.pending_rot.is_some();
        if !in_progress {
            return;
        }
        let none = egui::Modifiers::NONE;
        if ctx.input_mut(|i| i.consume_key(none, egui::Key::Enter)) {
            match self.ui.shape.sub {
                ShapeSub::Polyline => self.shape_finish_polyline(),
                ShapeSub::SplineCurve | ShapeSub::Bezier => self.shape_finish_path(),
                _ => {}
            }
        }
        if ctx.input_mut(|i| i.consume_key(none, egui::Key::Escape)) {
            self.shape_cancel();
        }
    }

    pub(crate) fn menu_view_rotate(&mut self, ui: &mut egui::Ui) {
        if ui.add(egui::Button::new("Rotar 15° a la izquierda")).clicked() {
            self.viewport.rotation_rad -= 15f32.to_radians();
            ui.close_menu();
        }
        if ui.add(egui::Button::new("Rotar 15° a la derecha")).clicked() {
            self.viewport.rotation_rad += 15f32.to_radians();
            ui.close_menu();
        }
        if ui.add(egui::Button::new("Restablecer rotación")).clicked() {
            self.viewport.rotation_rad = 0.0;
            ui.close_menu();
        }
        // TODO: "Voltear horizontal" requiere un campo `flip` en ViewportState.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Pos2, b: Pos2) -> bool {
        (a - b).length() < 1e-3
    }

    #[test]
    fn spline_passes_through_control_points() {
        let ctl = [Pos2::new(0.0, 0.0), Pos2::new(40.0, 30.0), Pos2::new(90.0, -10.0), Pos2::new(120.0, 50.0)];
        let out = spline_through(&ctl);
        for c in ctl {
            assert!(out.iter().any(|&p| near(p, c)), "falta el punto de control {c:?}");
        }
        assert!(near(out[0], ctl[0]) && near(*out.last().unwrap(), ctl[3]));
    }

    #[test]
    fn bezier_eval_and_path() {
        let (p0, p1, p2, p3) = (Pos2::new(0.0, 0.0), Pos2::new(0.0, 10.0), Pos2::new(10.0, 10.0), Pos2::new(10.0, 0.0));
        assert!(near(cubic_point(p0, p1, p2, p3, 0.0), p0));
        assert!(near(cubic_point(p0, p1, p2, p3, 1.0), p3));
        assert!(near(cubic_point(p0, p1, p2, p3, 0.5), Pos2::new(5.0, 7.5)));
        // Anclas con tiradores simétricos: el camino pasa por ambas.
        let anchors = [(Pos2::new(0.0, 0.0), Vec2::new(0.0, 10.0)), (Pos2::new(10.0, 0.0), Vec2::new(0.0, -10.0))];
        let path = bezier_path(&anchors);
        assert!(near(path[0], anchors[0].0) && near(*path.last().unwrap(), anchors[1].0));
        assert!(path.iter().any(|p| p.y > 5.0));
    }

    #[test]
    fn quad_curve_passes_through_cursor() {
        let (a, b) = (Pos2::new(0.0, 0.0), Pos2::new(100.0, 0.0));
        let through = Pos2::new(50.0, 30.0);
        let c = quad_control_through(a, b, through);
        assert!(near(quad_point(a, c, b, 0.5), through));
        let pts = quad_curve(a, c, b);
        assert!(near(pts[0], a) && near(*pts.last().unwrap(), b));
    }

    #[test]
    fn rounded_rect_and_rotation() {
        let r = rounded_rect(Pos2::new(0.0, 0.0), Pos2::new(100.0, 60.0), 10.0);
        assert!(near(r[0], *r.last().unwrap()));
        // Las esquinas vivas no forman parte del contorno redondeado.
        assert!(r.iter().all(|p| p.x.hypot(p.y) > 1.0));
        assert!(r.iter().all(|p| p.x >= -1e-3 && p.x <= 100.001 && p.y >= -1e-3 && p.y <= 60.001));
        let rot = rotate_about(&[Pos2::new(10.0, 0.0)], Pos2::ZERO, FRAC_PI_2);
        assert!(near(rot[0], Pos2::new(0.0, 10.0)));
    }
}
