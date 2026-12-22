//! Mover (V) y Transformar (Ctrl+T) con gizmo; vista previa en GPU.
#![allow(unused_imports, unused_variables)]
use super::rail::{Glyph, ToolIcon};
use super::subtool_cfg::{subtool_list, subtool_row_icon};
use super::tool_shape::line_icon_row;
use super::widgets;
use super::prelude::*;
use crate::shortcuts::Action;
use crate::document::{homography_grid, Floating, ResampleMode, XForm};
use egui::{epaint::Mesh, Color32, CursorIcon, Pos2, Rect, Sense, Shape, Stroke, Vec2};

/// Posiciones normalizadas de los 8 tiradores: esquinas (TL, TR, BR, BL) y bordes (T, R, B, L).
const HANDLES: [(f32, f32); 8] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)];

#[derive(Clone, Copy, Default)]
enum DragMode {
    #[default]
    None,
    Move { start: [f32; 2], x0: XForm },
    Scale { handle: usize, anchor: [f32; 2], x0: XForm },
    Rotate { a0: f32, x0: XForm },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MeshKind {
    /// Rejilla N×M de puntos libres.
    Mesh,
    /// Cuatro esquinas libres (perspectiva).
    Distort,
    /// Paralelogramo: los bordes se desplazan a lo largo de su dirección.
    Skew,
}

/// Transformación de malla en curso (puntos en px de documento, fila mayor; en Distorsionar y
/// Sesgar son las 4 esquinas TL, TR, BR, BL).
struct MeshState {
    kind: MeshKind,
    nx: usize,
    ny: usize,
    pts: Vec<[f32; 2]>,
    /// Arrastre: (índice de tirador, posición inicial en documento, puntos iniciales).
    drag: Option<(usize, [f32; 2], Vec<[f32; 2]>)>,
}

/// Rejilla de render de la malla `m` sobre el flotante: (columnas, filas, puntos).
fn mesh_grid(m: &MeshState) -> (usize, usize, Vec<[f32; 2]>) {
    match m.kind {
        MeshKind::Mesh => (m.nx, m.ny, m.pts.clone()),
        MeshKind::Distort => (9, 9, homography_grid([m.pts[0], m.pts[1], m.pts[2], m.pts[3]], 9)),
        MeshKind::Skew => (2, 2, homography_grid([m.pts[0], m.pts[1], m.pts[2], m.pts[3]], 2)),
    }
}

/// Puntos de partida (identidad) de una malla sobre el flotante.
fn mesh_identity(kind: MeshKind, f: &Floating, nx: usize, ny: usize) -> (usize, usize, Vec<[f32; 2]>) {
    let (o, w, h) = (f.origin, f.w as f32, f.h as f32);
    match kind {
        MeshKind::Mesh => {
            let mut v = Vec::with_capacity(nx * ny);
            for j in 0..ny {
                for i in 0..nx {
                    v.push([o[0] + w * i as f32 / (nx - 1) as f32, o[1] + h * j as f32 / (ny - 1) as f32]);
                }
            }
            (nx, ny, v)
        }
        _ => (2, 2, vec![o, [o[0] + w, o[1]], [o[0] + w, o[1] + h], [o[0], o[1] + h]]),
    }
}

impl TransformUi {
    /// Al cambiar de documento (se conservan las preferencias).
    pub(super) fn reset_document(&mut self) {
        (self.mesh, self.xform, self.drag, self.gizmo) = (None, XForm::default(), DragMode::None, false);
        (self.tex, self.tex_rev) = (None, u64::MAX);
    }
}

/// Estado de UI de este módulo.
pub(crate) struct TransformUi {
    mesh: Option<MeshState>,
    xform: XForm,
    interp: ResampleMode,
    keep_aspect: bool,
    drag: DragMode,
    /// Modo gizmo (Ctrl+T); si es falso, el movimiento con la herramienta Mover confirma al soltar.
    gizmo: bool,
    tex: Option<egui::TextureHandle>,
    tex_rev: u64,
    tex_mode: ResampleMode,
}

impl Default for TransformUi {
    fn default() -> Self {
        Self {
            mesh: None,
            xform: XForm::default(),
            interp: ResampleMode::Bilinear,
            keep_aspect: true,
            drag: DragMode::None,
            gizmo: false,
            tex: None,
            tex_rev: u64::MAX,
            tex_mode: ResampleMode::Bilinear,
        }
    }
}

/// Icono de lista de cada transformación de cuatro puntos (coordenadas -1..1).
fn mesh_icon(k: MeshKind) -> &'static [&'static [(f32, f32)]] {
    match k {
        MeshKind::Mesh => &[
            &[(-0.9, -0.9), (0.9, -0.9), (0.9, 0.9), (-0.9, 0.9), (-0.9, -0.9)],
            &[(0.0, -0.9), (0.2, 0.0), (0.0, 0.9)],
            &[(-0.9, 0.0), (0.0, 0.2), (0.9, 0.0)],
        ],
        MeshKind::Distort => &[&[(-0.5, -0.8), (0.55, -0.55), (0.95, 0.8), (-0.95, 0.65), (-0.5, -0.8)]],
        MeshKind::Skew => &[&[(-0.4, -0.7), (1.0, -0.7), (0.4, 0.7), (-1.0, 0.7), (-0.4, -0.7)]],
    }
}

/// Imagen de la vista previa flotante, reducida (conservando proporción) si algún lado supera
/// `max_side`.
fn preview_image(rgba: &[u8], size: [usize; 2], max_side: usize) -> egui::ColorImage {
    let long = size[0].max(size[1]);
    if long <= max_side {
        return egui::ColorImage::from_rgba_unmultiplied(size, rgba);
    }
    let fit = |s: usize| ((s as u64 * max_side as u64 / long as u64) as u32).max(1);
    let (w, h) = (fit(size[0]), fit(size[1]));
    let src = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(size[0] as u32, size[1] as u32, rgba)
        .expect("el flotante mide w*h*4 bytes");
    let small = image::imageops::thumbnail(&src, w, h);
    egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], small.as_raw())
}

#[cfg(test)]
mod preview_tests {
    use super::preview_image;

    #[test]
    fn preview_fits_gpu_limit() {
        let rgba = vec![255u8; 100 * 10 * 4];
        assert_eq!(preview_image(&rgba, [100, 10], 100).size, [100, 10]);
        assert_eq!(preview_image(&rgba, [100, 10], 50).size, [50, 5]);
        assert_eq!(preview_image(&rgba, [10, 100], 8).size, [1, 8]);
    }
}

fn interp_name(m: ResampleMode) -> &'static str {
    match m {
        ResampleMode::Bilinear => "Suavizar bordes (bilineal)",
        ResampleMode::Nearest => "Bordes duros (vecino más cercano)",
        ResampleMode::Bicubic => "Bordes nítidos (bicúbico)",
        ResampleMode::Lanczos => "Lanczos",
    }
}

/// Fila "rótulo | número" sin límites (desplazamientos, escalas y ángulos libres).
pub(super) fn drag_row(ui: &mut egui::Ui, label: &str, v: &mut f32, suffix: &str) -> egui::Response {
    widgets::field(ui, label, |ui| {
        let w = (ui.available_width() - 4.0).max(40.0);
        ui.scope(|ui| {
            ui.style_mut().override_font_id = Some(egui::FontId::monospace(11.0));
            let wv = &mut ui.visuals_mut().widgets;
            for s in [&mut wv.inactive, &mut wv.hovered, &mut wv.active] {
                s.weak_bg_fill = pal::BG_INPUT();
                s.bg_fill = pal::BG_INPUT();
            }
            ui.spacing_mut().button_padding = Vec2::new(3.0, 1.0);
            ui.spacing_mut().interact_size = Vec2::new(w, widgets::CTRL_H - 4.0);
            ui.add_sized(Vec2::new(w, widgets::CTRL_H - 2.0), egui::DragValue::new(v).speed(0.5).suffix(suffix))
        })
        .inner
    })
}

fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let mut b = egui::Button::new(label);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(pal::TEXT_DIM()));
    }
    ui.add_enabled(enabled, b)
}

fn scale_drag(f: &Floating, x0: XForm, handle: usize, anchor: [f32; 2], p: [f32; 2], uniform: bool) -> XForm {
    let (hx, hy) = HANDLES[handle];
    let (ax, ay) = (1.0 - hx, 1.0 - hy);
    let (w, h) = (f.w as f32, f.h as f32);
    let ext = [(hx - ax) * w, (hy - ay) * h];
    let v = [p[0] - anchor[0], p[1] - anchor[1]];
    let (s, c) = (-x0.rot).sin_cos();
    let vx = v[0] * c - v[1] * s;
    let vy = v[0] * s + v[1] * c;
    let mut sx = x0.sx;
    let mut sy = x0.sy;
    if ext[0].abs() > 0.0 {
        sx = vx / ext[0];
    }
    if ext[1].abs() > 0.0 {
        sy = vy / ext[1];
    }
    if uniform && ext[0].abs() > 0.0 && ext[1].abs() > 0.0 {
        let (fx, fy) = (sx / x0.sx, sy / x0.sy);
        let k = if fx.abs() > fy.abs() { fx } else { fy };
        sx = x0.sx * k;
        sy = x0.sy * k;
    }
    let clamp = |v: f32| if v.abs() < 0.01 { 0.01 * v.signum() } else { v };
    let mut nx = XForm { dx: 0.0, dy: 0.0, sx: clamp(sx), sy: clamp(sy), rot: x0.rot };
    let m = nx.map(f, [ax * w, ay * h]);
    nx.dx = anchor[0] - m[0];
    nx.dy = anchor[1] - m[1];
    nx
}

impl OniriApp {
    /// Entra en modo gizmo con una transformación dada (benchmark / demostración).
    pub(crate) fn begin_gizmo_with(&mut self, x: crate::document::XForm) -> bool {
        if self.doc.lift_for_transform().is_ok() {
            let t = &mut self.ui.transform;
            t.gizmo = true;
            t.xform = x;
            t.drag = DragMode::None;
            t.mesh = None;
            t.tex = None;
            t.tex_rev = u64::MAX;
            self.tool_mode = ToolMode::Move;
            true
        } else {
            false
        }
    }

    pub(crate) fn tf_begin(&mut self, gizmo: bool) -> bool {
        match self.doc.lift_for_transform() {
            Ok(()) => {
                let t = &mut self.ui.transform;
                t.xform = XForm::default();
                t.gizmo = gizmo;
                t.drag = DragMode::None;
                t.tex = None;
                t.tex_rev = u64::MAX;
                true
            }
            Err(e) => {
                self.status_msg = e.into();
                false
            }
        }
    }

    pub(crate) fn tf_commit(&mut self) {
        let (x, m) = (self.ui.transform.xform, self.ui.transform.interp);
        if let Some(mesh) = self.ui.transform.mesh.take() {
            let (gx, gy, pts) = mesh_grid(&mesh);
            self.doc.commit_mesh_transform(gx, gy, &pts, m);
        } else {
            self.doc.commit_transform(x, m);
        }
        self.tf_reset();
    }

    /// Entra en transformación de malla / distorsión / sesgo sobre el contenido (o la selección).
    fn tf_begin_mesh(&mut self, kind: MeshKind) {
        if self.doc.is_transforming() {
            self.tf_cancel();
        }
        if self.tf_begin(true) {
            let (nx, ny) = self.ui.transform.mesh.as_ref().map_or((4, 4), |m| (m.nx, m.ny));
            let f = self.doc.floating().unwrap();
            let (nx, ny, pts) = mesh_identity(kind, f, nx.clamp(2, 10), ny.clamp(2, 10));
            self.ui.transform.mesh = Some(MeshState { kind, nx, ny, pts, drag: None });
            self.tool_mode = ToolMode::Move;
        }
    }

    pub(super) fn tf_cancel(&mut self) {
        self.doc.cancel_transform();
        self.tf_reset();
    }

    fn tf_reset(&mut self) {
        let t = &mut self.ui.transform;
        t.xform = XForm::default();
        t.drag = DragMode::None;
        t.gizmo = false;
        t.mesh = None;
        t.tex = None;
        t.tex_rev = u64::MAX;
    }

    /// Operación instantánea (voltear/rotar 90°) con un solo paso de deshacer.
    fn tf_instant(&mut self, f: impl FnOnce(&mut XForm)) {
        if self.doc.is_transforming() {
            self.tf_commit();
        }
        if self.tf_begin(false) {
            let mut x = XForm::default();
            f(&mut x);
            self.doc.commit_transform(x, ResampleMode::Nearest);
            self.tf_reset();
        }
    }

    /// Posición en documento de un punto local normalizado (0..1) del flotante.
    fn tf_local_doc(&self, n: (f32, f32)) -> Option<[f32; 2]> {
        let f = self.doc.floating()?;
        Some(self.ui.transform.xform.map(f, [n.0 * f.w as f32, n.1 * f.h as f32]))
    }

    fn tf_screen(&self, cv: CanvasView, p: [f32; 2]) -> Pos2 {
        self.to_screen(cv, Pos2::new(p[0], p[1]))
    }

    /// Posiciones en pantalla de los 8 tiradores, centro y knob de rotación.
    fn tf_gizmo_points(&self, cv: CanvasView) -> Option<([Pos2; 8], Pos2, Pos2)> {
        let mut hs = [Pos2::ZERO; 8];
        for (i, n) in HANDLES.iter().enumerate() {
            hs[i] = self.tf_screen(cv, self.tf_local_doc(*n)?);
        }
        let c = self.tf_screen(cv, self.tf_local_doc((0.5, 0.5))?);
        let dir = (hs[4] - c).normalized();
        let dir = if dir.x.is_finite() && dir.y.is_finite() { dir } else { Vec2::new(0.0, -1.0) };
        Some((hs, c, hs[4] + dir * 24.0))
    }

    fn tf_inside(&self, p: [f32; 2]) -> bool {
        let Some(f) = self.doc.floating() else { return false };
        let x = self.ui.transform.xform;
        let c = x.center(f);
        let (s, co) = (-x.rot).sin_cos();
        let (vx, vy) = (p[0] - c[0], p[1] - c[1]);
        let (lx, ly) = ((vx * co - vy * s) / x.sx, (vx * s + vy * co) / x.sy);
        lx.abs() <= f.w as f32 * 0.5 && ly.abs() <= f.h as f32 * 0.5
    }

    fn center_doc(&self) -> [f32; 2] {
        self.doc.floating().map_or([0.0, 0.0], |f| self.ui.transform.xform.center(f))
    }

    fn handle_cursor(i: usize) -> CursorIcon {
        match i {
            0 | 2 => CursorIcon::ResizeNwSe,
            1 | 3 => CursorIcon::ResizeNeSw,
            4 | 6 => CursorIcon::ResizeVertical,
            _ => CursorIcon::ResizeHorizontal,
        }
    }

    pub(crate) fn transform_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        if !self.doc.is_transforming() {
            self.ui.transform.drag = DragMode::None;
            self.ui.transform.gizmo = false;
            self.ui.transform.mesh = None;
        }
        if self.ui.transform.mesh.is_some() {
            self.mesh_input(ctx, response, cv);
            return;
        }
        let shift = ctx.input(|i| i.modifiers.shift);
        let origin = ctx.input(|i| i.pointer.press_origin()).or(response.interact_pointer_pos());
        let ptr = response.interact_pointer_pos().or(response.hover_pos());

        // Inicio de arrastre.
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(o) = origin {
                let od = self.to_doc(cv, o);
                let od = [od.x, od.y];
                if !self.doc.is_transforming() {
                    if self.tf_begin(false) {
                        self.ui.transform.drag = DragMode::Move { start: od, x0: XForm::default() };
                    }
                } else if self.ui.transform.gizmo {
                    let x0 = self.ui.transform.xform;
                    let mut mode = DragMode::None;
                    if let Some((hs, c, knob)) = self.tf_gizmo_points(cv) {
                        let cd = self.center_doc();
                        let ang = (od[1] - cd[1]).atan2(od[0] - cd[0]);
                        if let Some(i) = (0..8).find(|&i| hs[i].distance(o) <= 8.0) {
                            let (hx, hy) = HANDLES[i];
                            if let Some(a) = self.tf_local_doc((1.0 - hx, 1.0 - hy)) {
                                mode = DragMode::Scale { handle: i, anchor: a, x0 };
                            }
                        } else if knob.distance(o) <= 8.0 {
                            mode = DragMode::Rotate { a0: ang, x0 };
                        } else if self.tf_inside(od) {
                            mode = DragMode::Move { start: od, x0 };
                        } else if (0..4).any(|i| (8.0..=24.0).contains(&hs[i].distance(o))) {
                            mode = DragMode::Rotate { a0: ang, x0 };
                        }
                    }
                    self.ui.transform.drag = mode;
                }
            }
        }

        // Arrastre en curso.
        if response.dragged_by(egui::PointerButton::Primary) {
            if let (Some(p), true) = (ptr, self.doc.is_transforming()) {
                let pd = self.to_doc(cv, p);
                let pd = [pd.x, pd.y];
                let keep = self.ui.transform.keep_aspect;
                match self.ui.transform.drag {
                    DragMode::Move { start, x0 } => {
                        self.ui.transform.xform = XForm { dx: x0.dx + pd[0] - start[0], dy: x0.dy + pd[1] - start[1], ..x0 };
                        ctx.set_cursor_icon(CursorIcon::Grabbing);
                    }
                    DragMode::Scale { handle, anchor, x0 } => {
                        if let Some(f) = self.doc.floating() {
                            let nx = scale_drag(f, x0, handle, anchor, pd, keep || shift);
                            self.ui.transform.xform = nx;
                        }
                        ctx.set_cursor_icon(Self::handle_cursor(handle));
                    }
                    DragMode::Rotate { a0, x0 } => {
                        let cd = self.center_doc();
                        let a = (pd[1] - cd[1]).atan2(pd[0] - cd[0]);
                        let mut rot = x0.rot + (a - a0);
                        if shift {
                            let st = 15.0_f32.to_radians();
                            rot = (rot / st).round() * st;
                        }
                        self.ui.transform.xform = XForm { rot, ..x0 };
                        ctx.set_cursor_icon(CursorIcon::Crosshair);
                    }
                    DragMode::None => {}
                }
            }
        } else if self.ui.transform.gizmo && self.doc.is_transforming() {
            // Cursor al pasar por encima.
            if let (Some(h), Some((hs, _, knob))) = (response.hover_pos(), self.tf_gizmo_points(cv)) {
                let hd = self.to_doc(cv, h);
                let inside = self.tf_inside([hd.x, hd.y]);
                if let Some(i) = (0..8).find(|&i| hs[i].distance(h) <= 8.0) {
                    ctx.set_cursor_icon(Self::handle_cursor(i));
                } else if knob.distance(h) <= 8.0 || (!inside && (0..4).any(|i| (8.0..=24.0).contains(&hs[i].distance(h)))) {
                    ctx.set_cursor_icon(CursorIcon::Crosshair);
                } else if inside {
                    ctx.set_cursor_icon(CursorIcon::Grab);
                }
            }
        }

        // Fin de arrastre: mover con la herramienta confirma al soltar.
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            self.ui.transform.drag = DragMode::None;
            if self.doc.is_transforming() && !self.ui.transform.gizmo {
                self.tf_commit();
            }
        }
    }

    pub(crate) fn transform_overlay(&mut self, ctx: &egui::Context, painter: &egui::Painter, cv: CanvasView) {
        if self.doc.is_transforming() {
            // Textura del flotante: solo se re-sube si cambia el rev o el modo de muestreo.
            let (rev, size) = {
                let f = self.doc.floating().unwrap();
                (f.rev, [f.w as usize, f.h as usize])
            };
            let mode = self.ui.transform.interp;
            let t = &self.ui.transform;
            if t.tex.is_none() || t.tex_rev != rev || t.tex_mode != mode {
                let f = self.doc.floating().unwrap();
                // Una imagen pegada puede superar el lado máximo de textura de la GPU: solo la vista
                // previa se reduce (los UV son normalizados); `f.rgba` sigue completo.
                let img = preview_image(&f.rgba, size, ctx.input(|i| i.max_texture_side));
                let opts = if mode == ResampleMode::Nearest { egui::TextureOptions::NEAREST } else { egui::TextureOptions::LINEAR };
                let tex = ctx.load_texture("transform_floating", img, opts);
                let t = &mut self.ui.transform;
                t.tex = Some(tex);
                t.tex_rev = rev;
                t.tex_mode = mode;
            }
            if self.ui.transform.mesh.is_some() {
                self.mesh_overlay(painter, cv);
            } else {
            let corners = {
                let f = self.doc.floating().unwrap();
                self.ui.transform.xform.corners(f)
            };
            let sc: Vec<Pos2> = corners.iter().map(|c| self.tf_screen(cv, *c)).collect();
            if let Some(tex) = &self.ui.transform.tex {
                let op = self.doc.active_layer().map_or(1.0, |l| l.opacity * l.motion_opacity(self.doc.frame));
                let tint = Color32::from_white_alpha((op.clamp(0.0, 1.0) * 255.0).round() as u8);
                let mut mesh = Mesh::with_texture(tex.id());
                let uvs = [Pos2::new(0.0, 0.0), Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)];
                for i in 0..4 {
                    mesh.vertices.push(egui::epaint::Vertex { pos: sc[i], uv: uvs[i], color: tint });
                }
                mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                painter.add(Shape::mesh(mesh));
            }
            if self.ui.transform.gizmo {
                let stroke = Stroke::new(1.5_f32, pal::ACTIVE_BORDER());
                painter.add(Shape::closed_line(sc.clone(), stroke));
                if let Some((hs, c, knob)) = self.tf_gizmo_points(cv) {
                    painter.line_segment([hs[4], knob], stroke);
                    painter.circle(knob, 5.0, pal::BG_PANEL(), stroke);
                    for h in hs {
                        let r = Rect::from_center_size(h, Vec2::splat(7.0));
                        painter.rect(r, 0.0, pal::BG_PANEL(), stroke, egui::StrokeKind::Inside);
                    }
                    let s = Stroke::new(1.0_f32, pal::ACTIVE_BORDER());
                    painter.line_segment([c - Vec2::new(5.0, 0.0), c + Vec2::new(5.0, 0.0)], s);
                    painter.line_segment([c - Vec2::new(0.0, 5.0), c + Vec2::new(0.0, 5.0)], s);
                }
            }
            }
        }
        // Los diálogos de filtro se dibujan cada frame desde aquí.
        self.filters_window(ctx);
        self.canvas_window(ctx);
    }

    pub(crate) fn transform_subtools(&mut self, ui: &mut egui::Ui) {
        subtool_list(ui, |ui| {
            let transforming = self.doc.is_transforming();
            let kind = self.ui.transform.mesh.as_ref().map(|m| m.kind);
            let gizmo = self.ui.transform.gizmo && kind.is_none();
            let mv = subtool_row_icon(ui, Some(ToolIcon::Local(Glyph::Move)), "Mover capa", !self.ui.transform.gizmo);
            if mv.clicked() && transforming && self.ui.transform.gizmo {
                self.tf_cancel();
            }
            if subtool_row_icon(ui, Some(ToolIcon::Local(Glyph::Fit)), "Escalar / Rotar (Ctrl+T)", gizmo).clicked() && !transforming {
                if self.tf_begin(true) {
                    self.tool_mode = ToolMode::Move;
                }
            }
            for (name, k) in [("Malla", MeshKind::Mesh), ("Distorsionar", MeshKind::Distort), ("Sesgar", MeshKind::Skew)] {
                if line_icon_row(ui, name, kind == Some(k), mesh_icon(k)).clicked() {
                    self.tf_begin_mesh(k);
                }
            }
        });
    }

    pub(crate) fn transform_properties(&mut self, ui: &mut egui::Ui) {
        if !self.doc.is_transforming() {
            widgets::hint(ui, "Arrastra sobre el lienzo para mover la capa (o la selección). Ctrl+T para escalar y rotar.");
            if widgets::wide_button(ui, "Transformar (Ctrl+T)").clicked() && self.tf_begin(true) {
                self.tool_mode = ToolMode::Move;
            }
            return;
        }
        if self.ui.transform.mesh.is_some() {
            self.mesh_properties(ui);
            return;
        }
        let mut apply = false;
        let mut cancel = false;
        {
            let t = &mut self.ui.transform;
            let keep = t.keep_aspect;
            let x = &mut t.xform;
            drag_row(ui, "X (px)", &mut x.dx, "");
            drag_row(ui, "Y (px)", &mut x.dy, "");
            let (mut pw, mut ph) = (x.sx * 100.0, x.sy * 100.0);
            if drag_row(ui, "Escala W %", &mut pw, "%").changed() {
                let old = x.sx;
                let nw = if pw.abs() < 1.0 { 1.0_f32.copysign(pw) } else { pw } / 100.0;
                x.sx = nw;
                if keep && old != 0.0 {
                    x.sy *= nw / old;
                }
            }
            if drag_row(ui, "Escala H %", &mut ph, "%").changed() {
                let old = x.sy;
                let nh = if ph.abs() < 1.0 { 1.0_f32.copysign(ph) } else { ph } / 100.0;
                x.sy = nh;
                if keep && old != 0.0 {
                    x.sx *= nh / old;
                }
            }
            let mut deg = x.rot.to_degrees();
            if drag_row(ui, "Rotación", &mut deg, "°").changed() {
                x.rot = deg.to_radians();
            }
            widgets::check(ui, &mut t.keep_aspect, "Mantener proporción");
            match widgets::button_row(ui, &[("Voltear H", true), ("Voltear V", true)]) {
                Some(0) => t.xform.sx = -t.xform.sx,
                Some(_) => t.xform.sy = -t.xform.sy,
                None => {}
            }
            widgets::section(ui, "Opciones");
            widgets::select(ui, "Interpolación", "tf_interp", interp_name(t.interp), |ui| {
                for m in [ResampleMode::Bilinear, ResampleMode::Nearest, ResampleMode::Bicubic, ResampleMode::Lanczos] {
                    ui.selectable_value(&mut t.interp, m, interp_name(m));
                }
            });
            widgets::separator(ui);
            match widgets::button_row(ui, &[("Aplicar (Enter)", true), ("Cancelar (Esc)", true)]) {
                Some(0) => apply = true,
                Some(_) => cancel = true,
                None => {}
            }
        }
        if apply {
            self.tf_commit();
        } else if cancel {
            self.tf_cancel();
        }
    }

    pub(crate) fn transform_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        // Ctrl+T (empezar a transformar) es una acción con atajo editable (`actions.rs`).
        if !self.doc.is_transforming() {
            return;
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter)) {
            self.tf_commit();
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.tf_cancel();
            return;
        }
        for (key, dx, dy) in [(Key::ArrowLeft, -1.0, 0.0), (Key::ArrowRight, 1.0, 0.0), (Key::ArrowUp, 0.0, -1.0), (Key::ArrowDown, 0.0, 1.0)] {
            for (m, k) in [(Modifiers::SHIFT, 10.0), (Modifiers::NONE, 1.0)] {
                if ctx.input_mut(|i| i.consume_key(m, key)) {
                    let x = &mut self.ui.transform.xform;
                    x.dx += dx * k;
                    x.dy += dy * k;
                }
            }
        }
    }

    pub(crate) fn menu_edit_transform(&mut self, ui: &mut egui::Ui) {
        if menu_item(ui, "Transformar (Escalar/Rotar)", &self.sc(Action::Transform), !self.doc.is_transforming()).clicked() {
            if self.tf_begin(true) {
                self.tool_mode = ToolMode::Move;
            }
            ui.close_menu();
        }
        for (label, kind) in [("Transformación de malla", MeshKind::Mesh), ("Distorsionar", MeshKind::Distort), ("Sesgar", MeshKind::Skew)] {
            if menu_item(ui, label, "", true).clicked() {
                self.tf_begin_mesh(kind);
                ui.close_menu();
            }
        }
        ui.separator();
        if menu_item(ui, "Voltear horizontal", "", true).clicked() {
            self.tf_instant(|x| x.sx = -1.0);
            ui.close_menu();
        }
        if menu_item(ui, "Voltear vertical", "", true).clicked() {
            self.tf_instant(|x| x.sy = -1.0);
            ui.close_menu();
        }
        if menu_item(ui, "Rotar 90° der", "", true).clicked() {
            self.tf_instant(|x| x.rot = std::f32::consts::FRAC_PI_2);
            ui.close_menu();
        }
        if menu_item(ui, "Rotar 90° izq", "", true).clicked() {
            self.tf_instant(|x| x.rot = -std::f32::consts::FRAC_PI_2);
            ui.close_menu();
        }
    }
}

impl OniriApp {
    /// Posiciones (documento) de los tiradores de la malla.
    fn mesh_handles(m: &MeshState) -> Vec<[f32; 2]> {
        match m.kind {
            MeshKind::Skew => (0..4)
                .map(|i| {
                    let (a, b) = (m.pts[i], m.pts[(i + 1) % 4]);
                    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
                })
                .collect(),
            _ => m.pts.clone(),
        }
    }

    fn mesh_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        let Some(m) = self.ui.transform.mesh.as_ref() else { return };
        let hs: Vec<Pos2> = Self::mesh_handles(m).iter().map(|p| self.tf_screen(cv, *p)).collect();
        let origin = ctx.input(|i| i.pointer.press_origin()).or(response.interact_pointer_pos());
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(o) = origin {
                let hit = (0..hs.len()).filter(|&i| hs[i].distance(o) <= 11.0).min_by(|&a, &b| hs[a].distance(o).total_cmp(&hs[b].distance(o)));
                let od = self.to_doc(cv, o);
                if let Some(m) = self.ui.transform.mesh.as_mut() {
                    m.drag = hit.map(|i| (i, [od.x, od.y], m.pts.clone()));
                }
            }
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(p) = response.interact_pointer_pos() {
                let pd = self.to_doc(cv, p);
                if let Some(m) = self.ui.transform.mesh.as_mut() {
                    if let Some((i, start, base)) = m.drag.clone() {
                        let d = [pd.x - start[0], pd.y - start[1]];
                        m.pts = base;
                        match m.kind {
                            MeshKind::Skew => {
                                // Bordes superior/inferior: solo horizontal; izquierdo/derecho: solo vertical.
                                let dd = if i % 2 == 0 { [d[0], 0.0] } else { [0.0, d[1]] };
                                for k in [i, (i + 1) % 4] {
                                    m.pts[k] = [m.pts[k][0] + dd[0], m.pts[k][1] + dd[1]];
                                }
                            }
                            _ => m.pts[i] = [m.pts[i][0] + d[0], m.pts[i][1] + d[1]],
                        }
                        ctx.set_cursor_icon(CursorIcon::Grabbing);
                    }
                }
            }
        } else if let Some(h) = response.hover_pos() {
            if hs.iter().any(|p| p.distance(h) <= 11.0) {
                ctx.set_cursor_icon(CursorIcon::Grab);
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            if let Some(m) = self.ui.transform.mesh.as_mut() {
                m.drag = None;
            }
        }
    }

    fn mesh_overlay(&self, painter: &egui::Painter, cv: CanvasView) {
        let Some(m) = self.ui.transform.mesh.as_ref() else { return };
        let (gx, gy, pts) = mesh_grid(m);
        let sc: Vec<Pos2> = pts.iter().map(|p| self.tf_screen(cv, *p)).collect();
        if let Some(tex) = &self.ui.transform.tex {
            let op = self.doc.active_layer().map_or(1.0, |l| l.opacity * l.motion_opacity(self.doc.frame));
            let tint = Color32::from_white_alpha((op.clamp(0.0, 1.0) * 255.0).round() as u8);
            let mut mesh = Mesh::with_texture(tex.id());
            for j in 0..gy {
                for i in 0..gx {
                    let uv = Pos2::new(i as f32 / (gx - 1) as f32, j as f32 / (gy - 1) as f32);
                    mesh.vertices.push(egui::epaint::Vertex { pos: sc[j * gx + i], uv, color: tint });
                }
            }
            for j in 0..gy - 1 {
                for i in 0..gx - 1 {
                    let a = (j * gx + i) as u32;
                    let (b, c, d) = (a + 1, a + gx as u32 + 1, a + gx as u32);
                    mesh.indices.extend_from_slice(&[a, b, c, a, c, d]);
                }
            }
            painter.add(Shape::mesh(mesh));
        }
        let stroke = Stroke::new(1.2_f32, pal::ACTIVE_BORDER());
        if m.kind == MeshKind::Mesh {
            for j in 0..gy {
                painter.add(Shape::line((0..gx).map(|i| sc[j * gx + i]).collect(), stroke));
            }
            for i in 0..gx {
                painter.add(Shape::line((0..gy).map(|j| sc[j * gx + i]).collect(), stroke));
            }
        } else {
            let q: Vec<Pos2> = m.pts.iter().map(|p| self.tf_screen(cv, *p)).collect();
            painter.add(Shape::closed_line(q, stroke));
        }
        for p in Self::mesh_handles(m) {
            let h = self.tf_screen(cv, p);
            painter.rect(Rect::from_center_size(h, Vec2::splat(8.0)), 0.0, pal::BG_PANEL(), stroke, egui::StrokeKind::Inside);
        }
    }

    fn mesh_properties(&mut self, ui: &mut egui::Ui) {
        let (mut apply, mut cancel) = (false, false);
        let reset;
        let mut regrid: Option<(usize, usize)> = None;
        {
            let t = &mut self.ui.transform;
            let Some(m) = t.mesh.as_mut() else { return };
            let title = match m.kind {
                MeshKind::Mesh => "Transformación de malla",
                MeshKind::Distort => "Distorsionar (perspectiva)",
                MeshKind::Skew => "Sesgar",
            };
            ui.label(egui::RichText::new(title).size(11.5).strong());
            let help = match m.kind {
                MeshKind::Mesh => "Arrastra los puntos de control para deformar el contenido.",
                MeshKind::Distort => "Arrastra las esquinas libremente.",
                MeshKind::Skew => "Arrastra el centro de un borde: se desplaza a lo largo de su dirección.",
            };
            widgets::hint(ui, help);
            if m.kind == MeshKind::Mesh {
                widgets::section(ui, "Puntos de control");
                let (mut nx, mut ny) = (m.nx as i32, m.ny as i32);
                widgets::int_slider(ui, "Horizontales", &mut nx, 2..=10, "");
                widgets::int_slider(ui, "Verticales", &mut ny, 2..=10, "");
                let (nx, ny) = (nx as usize, ny as usize);
                if (nx, ny) != (m.nx, m.ny) {
                    regrid = Some((nx, ny));
                }
            }
            widgets::section(ui, "Opciones");
            widgets::select(ui, "Interpolación", "tf_interp", interp_name(t.interp), |ui| {
                for md in [ResampleMode::Bilinear, ResampleMode::Nearest] {
                    ui.selectable_value(&mut t.interp, md, interp_name(md));
                }
            });
            widgets::separator(ui);
            reset = widgets::wide_button(ui, "Restablecer").clicked();
            match widgets::button_row(ui, &[("Aplicar (Enter)", true), ("Cancelar (Esc)", true)]) {
                Some(0) => apply = true,
                Some(_) => cancel = true,
                None => {}
            }
        }
        if apply {
            self.tf_commit();
        } else if cancel {
            self.tf_cancel();
        } else if reset || regrid.is_some() {
            if let (Some(f), Some(m)) = (self.doc.floating(), self.ui.transform.mesh.as_mut()) {
                let (nx, ny) = regrid.unwrap_or((m.nx, m.ny));
                let (nx, ny, pts) = mesh_identity(m.kind, f, nx, ny);
                m.nx = nx;
                m.ny = ny;
                m.pts = pts;
                m.drag = None;
            }
        }
    }
}
