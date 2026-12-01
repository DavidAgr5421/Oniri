//! Herramienta Selección (M): rectángulo, elipse, lazo, polilínea, selección automática.
#![allow(unused_imports, unused_variables)]
use super::prelude::*;
use crate::document::{FillReference, SelPenSession, SelectMode};
use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, Vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SelectSub {
    Rect,
    Ellipse,
    Lasso,
    Polyline,
    Magic,
    /// Pincel de selección: pinta dentro de la selección.
    Pen,
    /// Borrar selección: pinta fuera de la selección.
    Erase,
}

impl SelectSub {
    const ALL: [(SelectSub, &'static str); 7] = [
        (SelectSub::Rect, "Rectángulo"),
        (SelectSub::Ellipse, "Elipse"),
        (SelectSub::Lasso, "Lazo"),
        (SelectSub::Polyline, "Polilínea"),
        (SelectSub::Magic, "Selección automática"),
        (SelectSub::Pen, "Pincel de selección"),
        (SelectSub::Erase, "Borrar selección"),
    ];
}

/// Estado de UI de este módulo.
pub(crate) struct SelectUi {
    sub: SelectSub,
    mode: SelectMode,
    tolerance: f32,
    reference: FillReference,
    contiguous: bool,
    /// Arrastre de rect/elipse: (inicio, actual, modo efectivo) en px de documento.
    drag: Option<(Pos2, Pos2, SelectMode)>,
    lasso: Vec<[f32; 2]>,
    lasso_mode: SelectMode,
    lassoing: bool,
    poly: Vec<[f32; 2]>,
    poly_mode: SelectMode,
    hover: Option<Pos2>,
    segs: Vec<f32>,
    segs_rev: Option<u64>,
    grow_px: i32,
    /// Trazo en curso del pincel de selección.
    pen: Option<SelPenSession>,
    /// Diámetro del pincel de selección (px de documento).
    pen_size: f32,
    /// Estado de la herramienta Relleno (subherramientas de lazo / restante).
    pub fill: FillUi,
    /// Umbral de "Quitar polvo" (px de área).
    dust_menu: i32,
}

/// Variante de la herramienta Relleno.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FillKind {
    /// Cubo de pintura (clic).
    Bucket,
    /// Cerrar y rellenar: lazo que rellena las zonas cerradas por líneas dentro de él.
    Enclose,
    /// Relleno con lazo: rellena el polígono directamente.
    Lasso,
    /// Rellenar restante: pincel que rellena los huecos sin rellenar.
    Leftover,
}

pub(crate) struct FillUi {
    pub kind: FillKind,
    /// Cerrar huecos de "Cerrar y rellenar" y "Rellenar restante" (px).
    pub gap: i32,
    /// Diámetro del pincel de "Rellenar restante" (px).
    pub size: f32,
    /// Manchas menores que esto (px de área) se descartan en "Rellenar restante".
    pub dust: i32,
    path: Vec<[f32; 2]>,
    dragging: bool,
}

impl Default for FillUi {
    fn default() -> Self {
        Self { kind: FillKind::Bucket, gap: 2, size: 50.0, dust: 10, path: Vec::new(), dragging: false }
    }
}

impl Default for SelectUi {
    fn default() -> Self {
        Self {
            sub: SelectSub::Rect,
            mode: SelectMode::New,
            tolerance: 10.0,
            reference: FillReference::Editing,
            contiguous: true,
            drag: None,
            lasso: Vec::new(),
            lasso_mode: SelectMode::New,
            lassoing: false,
            poly: Vec::new(),
            poly_mode: SelectMode::New,
            hover: None,
            segs: Vec::new(),
            segs_rev: None,
            grow_px: 1,
            pen: None,
            pen_size: 30.0,
            fill: FillUi::default(),
            dust_menu: 4,
        }
    }
}

impl SelectUi {
    /// Al cambiar de documento (se conservan las preferencias): arrastres en curso y hormigas
    /// cacheadas, cuya revisión podría coincidir con la del documento nuevo.
    pub(super) fn reset_document(&mut self) {
        self.cancel();
        self.segs.clear();
        self.segs_rev = None;
        self.pen = None;
        self.fill.path.clear();
        self.fill.dragging = false;
    }

    fn cancel(&mut self) {
        self.drag = None;
        self.lasso.clear();
        self.lassoing = false;
        self.poly.clear();
        self.hover = None;
    }
}

/// Rectángulo del arrastre; con `square` fuerza proporción 1:1.
fn drag_rect(a: Pos2, b: Pos2, square: bool) -> [f32; 4] {
    let mut b = b;
    if square {
        let d = b - a;
        let m = d.x.abs().max(d.y.abs());
        b = Pos2::new(a.x + m * if d.x < 0.0 { -1.0 } else { 1.0 }, a.y + m * if d.y < 0.0 { -1.0 } else { 1.0 });
    }
    [a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y)]
}

fn effective_mode(base: SelectMode, m: egui::Modifiers) -> SelectMode {
    if m.alt {
        SelectMode::Subtract
    } else if m.shift {
        SelectMode::Add
    } else {
        base
    }
}

fn chip(ui: &mut egui::Ui, label: &str, active: bool, w: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::click());
    let p = ui.painter();
    let (bg, border) = if active {
        (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER())
    } else if resp.hovered() {
        (pal::BG_HOVER(), pal::BORDER())
    } else {
        (pal::BG_WIDGET(), pal::BORDER())
    };
    p.rect_filled(rect, 4.0, bg);
    p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(11.0),
        if active { pal::TEXT() } else { pal::TEXT_DIM() },
    );
    resp
}

/// Ítem de menú con atajo alineado a la derecha en `TEXT_DIM`.
fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let mut b = egui::Button::new(label);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(pal::TEXT_DIM()));
    }
    ui.add_enabled(enabled, b)
}

fn ellipse_points(r: [f32; 4], n: usize) -> Vec<[f32; 2]> {
    let (cx, cy, rx, ry) = ((r[0] + r[2]) * 0.5, (r[1] + r[3]) * 0.5, (r[2] - r[0]) * 0.5, (r[3] - r[1]) * 0.5);
    (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            [cx + rx * a.cos(), cy + ry * a.sin()]
        })
        .collect()
}

impl OniriApp {
    fn select_finish_polyline(&mut self) {
        let pts = std::mem::take(&mut self.ui.select.poly);
        let mode = self.ui.select.poly_mode;
        self.ui.select.hover = None;
        if pts.len() >= 3 {
            self.doc.select_polygon(&pts, mode);
        }
    }

    pub(crate) fn select_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        if self.doc.is_stroking() {
            return;
        }
        let mut pressed: Option<Pos2> = None;
        let mut released = false;
        let (latest, down, mods) = ctx.input(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => pressed = Some(*pos),
                    egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. } => released = true,
                    _ => {}
                }
            }
            (i.pointer.latest_pos(), i.pointer.primary_down(), i.modifiers)
        });
        let sub = self.ui.select.sub;
        let base_mode = self.ui.select.mode;
        let press_on_canvas = pressed.filter(|_| response.hovered());

        // Pincel de selección / Borrar selección: la máscara se actualiza en vivo.
        if !matches!(sub, SelectSub::Pen | SelectSub::Erase) {
            if let Some(s) = self.ui.select.pen.take() {
                self.doc.sel_pen_end(s);
            }
        } else {
            let erase = sub == SelectSub::Erase || mods.alt;
            if let Some(sp) = press_on_canvas {
                let d = self.to_doc(cv, sp);
                let r = self.ui.select.pen_size * 0.5;
                if let Some(mut s) = self.doc.sel_pen_begin(erase, r) {
                    self.doc.sel_pen_move(&mut s, [d.x, d.y]);
                    self.ui.select.pen = Some(s);
                }
            }
            if let Some(mut s) = self.ui.select.pen.take() {
                if let Some(p) = latest {
                    let d = self.to_doc(cv, p);
                    self.doc.sel_pen_move(&mut s, [d.x, d.y]);
                }
                if released || !down {
                    self.doc.sel_pen_end(s);
                } else {
                    self.ui.select.pen = Some(s);
                }
            }
            return;
        }

        // Polilínea: rubber band y clics.
        if sub == SelectSub::Polyline {
            if !self.ui.select.poly.is_empty() {
                if let Some(p) = latest {
                    self.ui.select.hover = Some(self.to_doc(cv, p));
                }
            }
            if let Some(sp) = press_on_canvas {
                let d = self.to_doc(cv, sp);
                if self.ui.select.poly.is_empty() {
                    self.ui.select.poly_mode = effective_mode(base_mode, mods);
                    self.ui.select.poly.push([d.x, d.y]);
                } else {
                    let first = self.ui.select.poly[0];
                    let first_s = self.to_screen(cv, Pos2::new(first[0], first[1]));
                    if self.ui.select.poly.len() >= 3 && first_s.distance(sp) <= 8.0 {
                        self.select_finish_polyline();
                        return;
                    }
                    let last = *self.ui.select.poly.last().unwrap();
                    if (last[0] - d.x).hypot(last[1] - d.y) >= 1.0 {
                        self.ui.select.poly.push([d.x, d.y]);
                    }
                }
            }
            if response.double_clicked() && !self.ui.select.poly.is_empty() {
                self.select_finish_polyline();
            }
            return;
        }

        // Selección automática.
        if sub == SelectSub::Magic {
            if let Some(sp) = press_on_canvas {
                let d = self.to_doc(cv, sp);
                let mode = effective_mode(base_mode, mods);
                let (tol, reference, cont) = (self.ui.select.tolerance, self.ui.select.reference, self.ui.select.contiguous);
                self.doc.select_magic(d.x, d.y, tol, reference, cont, mode);
            }
            return;
        }

        // Lazo.
        if sub == SelectSub::Lasso {
            if let Some(sp) = press_on_canvas {
                let d = self.to_doc(cv, sp);
                let s = &mut self.ui.select;
                s.lasso.clear();
                s.lasso.push([d.x, d.y]);
                s.lasso_mode = effective_mode(base_mode, mods);
                s.lassoing = true;
            }
            if self.ui.select.lassoing {
                if let Some(p) = latest {
                    let d = self.to_doc(cv, p);
                    let s = &mut self.ui.select;
                    let last = *s.lasso.last().unwrap();
                    if (last[0] - d.x).hypot(last[1] - d.y) >= 1.0 {
                        s.lasso.push([d.x, d.y]);
                    }
                }
                if released || !down {
                    let pts = std::mem::take(&mut self.ui.select.lasso);
                    let mode = self.ui.select.lasso_mode;
                    self.ui.select.lassoing = false;
                    if pts.len() >= 3 {
                        self.doc.select_polygon(&pts, mode);
                    } else if mode == SelectMode::New {
                        self.doc.deselect();
                    }
                }
            }
            return;
        }

        // Rectángulo / elipse.
        if let Some(sp) = press_on_canvas {
            let d = self.to_doc(cv, sp);
            self.ui.select.drag = Some((d, d, effective_mode(base_mode, mods)));
        }
        if let Some((start, _, mode)) = self.ui.select.drag {
            let cur = latest.map(|p| self.to_doc(cv, p));
            if let Some(c) = cur {
                self.ui.select.drag = Some((start, c, mode));
            }
            if released || !down {
                let (start, cur, mode) = self.ui.select.drag.take().unwrap();
                let moved_screen = self.to_screen(cv, start).distance(self.to_screen(cv, cur));
                if moved_screen < 2.0 {
                    if mode == SelectMode::New {
                        self.doc.deselect();
                    }
                } else {
                    let r = drag_rect(start, cur, mods.ctrl || mods.command);
                    self.doc.select_rect(r, sub == SelectSub::Ellipse, mode);
                }
            }
        }
    }

    pub(crate) fn select_overlay(&mut self, painter: &egui::Painter, cv: CanvasView) {
        let ctx = painter.ctx().clone();
        // Si se soltó el botón fuera del flujo de entrada (cambio de herramienta), cierra el trazo.
        if self.ui.select.pen.is_some() && !ctx.input(|i| i.pointer.primary_down()) {
            if let Some(s) = self.ui.select.pen.take() {
                self.doc.sel_pen_end(s);
            }
        }
        self.fill_overlay(painter, cv);
        // --- Hormigas marchantes ---
        if let Some(sel) = self.doc.selection() {
            let bounds = sel.bounds;
            let rev = self.doc.selection_rev as u64;
            if self.ui.select.segs_rev != Some(rev) {
                self.ui.select.segs = self.doc.selection_outline();
                self.ui.select.segs_rev = Some(rev);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            let segs = std::mem::take(&mut self.ui.select.segs);
            let n = segs.len() / 4;
            if n > 200_000 {
                let a = self.to_screen(cv, Pos2::new(bounds[0] as f32, bounds[1] as f32));
                let b = self.to_screen(cv, Pos2::new(bounds[2] as f32, bounds[3] as f32));
                painter.rect_stroke(Rect::from_two_pos(a, b), 0.0, Stroke::new(1.0_f32, Color32::WHITE), egui::StrokeKind::Middle);
            } else {
                const PERIOD: f32 = 8.0;
                const DASH: f32 = 4.0;
                let phase = ((ctx.input(|i| i.time) * 10.0) % PERIOD as f64) as f32;
                let panel = cv.panel.expand(2.0);
                let white = Stroke::new(1.0_f32, Color32::WHITE);
                let black = Stroke::new(1.0_f32, Color32::BLACK);
                let mut shapes: Vec<Shape> = Vec::with_capacity(n.min(8192) * 2);
                for s in segs.chunks_exact(4) {
                    let a = self.to_screen(cv, Pos2::new(s[0], s[1]));
                    let b = self.to_screen(cv, Pos2::new(s[2], s[3]));
                    if !panel.intersects(Rect::from_two_pos(a, b)) {
                        continue;
                    }
                    shapes.push(Shape::line_segment([a, b], white));
                    let (mut a, mut b) = (a, b);
                    let (mut u0, mut u1) = (a.x + a.y + phase, b.x + b.y + phase);
                    if u1 < u0 {
                        std::mem::swap(&mut a, &mut b);
                        std::mem::swap(&mut u0, &mut u1);
                    }
                    let du = u1 - u0;
                    if du < 1e-3 {
                        shapes.push(Shape::line_segment([a, b], black));
                        continue;
                    }
                    let mut k = (u0 / PERIOD).floor();
                    let mut guard = 0;
                    while k * PERIOD < u1 && guard < 64 {
                        let s0 = (k * PERIOD).max(u0);
                        let s1 = (k * PERIOD + DASH).min(u1);
                        if s1 > s0 {
                            let (t0, t1) = ((s0 - u0) / du, (s1 - u0) / du);
                            shapes.push(Shape::line_segment([a.lerp(b, t0), a.lerp(b, t1)], black));
                        }
                        k += 1.0;
                        guard += 1;
                    }
                }
                painter.extend(shapes);
            }
            self.ui.select.segs = segs;
        } else {
            self.ui.select.segs_rev = None;
            self.ui.select.segs.clear();
        }

        // --- Vista previa ---
        if self.tool_mode != ToolMode::Select {
            return;
        }
        let stroke = Stroke::new(1.0_f32, pal::HIGHLIGHT());
        let to_s = |app: &Self, p: [f32; 2]| app.to_screen(cv, Pos2::new(p[0], p[1]));
        let s = &self.ui.select;
        if matches!(s.sub, SelectSub::Pen | SelectSub::Erase) {
            if let Some(h) = ctx.input(|i| i.pointer.hover_pos()).filter(|h| cv.panel.contains(*h)) {
                let r = (s.pen_size * 0.5 * self.viewport.zoom).max(1.5);
                let col = if s.sub == SelectSub::Erase { pal::DANGER() } else { pal::HIGHLIGHT() };
                painter.circle_stroke(h, r, Stroke::new(1.2_f32, col));
            }
        }
        if let Some((a, b, _)) = s.drag {
            let square = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command);
            let r = drag_rect(a, b, square);
            if s.sub == SelectSub::Ellipse {
                let pts: Vec<Pos2> = ellipse_points(r, 72).into_iter().map(|p| to_s(self, p)).collect();
                painter.add(Shape::closed_line(pts, stroke));
            } else {
                let sa = self.to_screen(cv, Pos2::new(r[0], r[1]));
                let sb = self.to_screen(cv, Pos2::new(r[2], r[3]));
                painter.rect_stroke(Rect::from_two_pos(sa, sb), 0.0, stroke, egui::StrokeKind::Middle);
            }
        }
        if s.lassoing && s.lasso.len() >= 2 {
            let pts: Vec<Pos2> = s.lasso.iter().map(|&p| to_s(self, p)).collect();
            painter.add(Shape::line(pts, stroke));
        }
        if !s.poly.is_empty() {
            let mut pts: Vec<Pos2> = s.poly.iter().map(|&p| to_s(self, p)).collect();
            if let Some(h) = s.hover {
                pts.push(self.to_screen(cv, h));
            }
            painter.add(Shape::line(pts.clone(), stroke));
            for p in &pts[..s.poly.len()] {
                painter.circle_stroke(*p, 2.5, stroke);
            }
        }
    }

    pub(crate) fn select_subtools(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 6)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 3.0);
            for (sub, name) in SelectSub::ALL {
                let active = self.ui.select.sub == sub;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
                let p = ui.painter();
                let (bg, border) = if active {
                    (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER())
                } else if resp.hovered() {
                    (pal::BG_HOVER(), pal::BORDER())
                } else {
                    (Color32::TRANSPARENT, Color32::TRANSPARENT)
                };
                p.rect_filled(rect, 4.0, bg);
                p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
                p.text(
                    Pos2::new(rect.left() + 10.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    name,
                    egui::FontId::proportional(11.5),
                    if active { pal::TEXT() } else { pal::TEXT_DIM() },
                );
                if resp.clicked() && !active {
                    self.ui.select.cancel();
                    self.ui.select.sub = sub;
                }
            }
        });
    }

    pub(crate) fn select_properties(&mut self, ui: &mut egui::Ui) {
        let labels = [
            (SelectMode::New, "Nueva"),
            (SelectMode::Add, "Añadir"),
            (SelectMode::Subtract, "Restar"),
            (SelectMode::Intersect, "Intersecar"),
        ];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(3.0, 0.0);
            let w = ((ui.available_width() - 9.0) / 4.0).max(40.0);
            for (m, name) in labels {
                if chip(ui, name, self.ui.select.mode == m, w).clicked() {
                    self.ui.select.mode = m;
                }
            }
        });
        ui.add_space(6.0);

        if matches!(self.ui.select.sub, SelectSub::Pen | SelectSub::Erase) {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Tamaño del pincel").size(11.0).color(pal::TEXT_DIM()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(format!("{:.0} px", self.ui.select.pen_size)).size(11.0).color(pal::HIGHLIGHT()));
                });
            });
            ui.spacing_mut().slider_width = (ui.available_width() - 8.0).max(40.0);
            ui.add(egui::Slider::new(&mut self.ui.select.pen_size, 1.0..=300.0).show_value(false));
            ui.label(
                egui::RichText::new("Pincel de selección añade a la selección; Borrar selección la quita. Alt invierte la acción.")
                    .size(10.5)
                    .color(pal::TEXT_DIM()),
            );
            ui.add_space(6.0);
        }
        if self.ui.select.sub == SelectSub::Magic {
            let s = &mut self.ui.select;
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Margen de color").size(11.0).color(pal::TEXT_DIM()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(format!("{:.0} %", s.tolerance)).size(11.0).color(pal::HIGHLIGHT()));
                });
            });
            ui.spacing_mut().slider_width = (ui.available_width() - 8.0).max(40.0);
            ui.add(egui::Slider::new(&mut s.tolerance, 0.0..=100.0).show_value(false));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Referir a").size(11.0).color(pal::TEXT_DIM()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    egui::ComboBox::from_id_salt("select_ref")
                        .selected_text(s.reference.name())
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for r in FillReference::ALL {
                                ui.selectable_value(&mut s.reference, r, r.name());
                            }
                        });
                });
            });
            ui.checkbox(&mut s.contiguous, egui::RichText::new("Solo píxeles conectados").size(11.0));
            ui.add_space(6.0);
        }

        ui.horizontal(|ui| {
            if ui.button("Seleccionar todo").clicked() {
                self.doc.select_all();
            }
            if ui.button("Deseleccionar").clicked() {
                self.doc.deselect();
            }
        });
        ui.add_space(3.0);
        if ui.button("Invertir selección").clicked() {
            self.doc.invert_selection();
        }
        ui.add_space(3.0);
        let has = self.doc.has_selection();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Cantidad").size(11.0).color(pal::TEXT_DIM()));
            ui.add(egui::DragValue::new(&mut self.ui.select.grow_px).range(1..=50).suffix(" px"));
        });
        ui.horizontal(|ui| {
            let px = self.ui.select.grow_px.clamp(1, 50);
            if ui.add_enabled(has, egui::Button::new("Expandir")).clicked() {
                self.doc.grow_selection(px);
            }
            if ui.add_enabled(has, egui::Button::new("Contraer")).clicked() {
                self.doc.grow_selection(-px);
            }
        });
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("Mayús: añadir · Alt: restar · Ctrl: proporción 1:1. Polilínea: doble clic, Enter o clic en el primer punto para cerrar; Esc cancela.")
                .size(10.5)
                .color(pal::TEXT_DIM()),
        );
    }

    pub(crate) fn select_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        use egui::{Key, Modifiers};
        let (invert, all, none) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::I),
                i.consume_key(Modifiers::COMMAND, Key::A),
                i.consume_key(Modifiers::COMMAND, Key::D),
            )
        });
        if invert {
            self.doc.invert_selection();
        }
        if all {
            self.doc.select_all();
        }
        if none {
            self.doc.deselect();
        }
        if self.tool_mode == ToolMode::Select {
            let (esc, enter) = ctx.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::Escape), i.consume_key(Modifiers::NONE, Key::Enter)));
            if esc {
                self.ui.select.cancel();
            }
            if enter && !self.ui.select.poly.is_empty() {
                self.select_finish_polyline();
            }
        }
    }

    pub(crate) fn menu_selection(&mut self, ui: &mut egui::Ui) {
        if menu_item(ui, "Seleccionar todo", "Ctrl+A", true).clicked() {
            self.doc.select_all();
            ui.close_menu();
        }
        if menu_item(ui, "Deseleccionar", "Ctrl+D", self.doc.has_selection()).clicked() {
            self.doc.deselect();
            ui.close_menu();
        }
        if menu_item(ui, "Invertir selección", "Ctrl+Shift+I", true).clicked() {
            self.doc.invert_selection();
            ui.close_menu();
        }
        ui.separator();
        let has = self.doc.has_selection();
        ui.add_enabled_ui(has, |ui| {
            ui.menu_button("Expandir selección", |ui| {
                for px in [1, 2, 4, 8] {
                    if ui.button(format!("{px} px")).clicked() {
                        self.doc.grow_selection(px);
                        ui.close_menu();
                    }
                }
            });
            ui.menu_button("Contraer selección", |ui| {
                for px in [1, 2, 4, 8] {
                    if ui.button(format!("{px} px")).clicked() {
                        self.doc.grow_selection(-px);
                        ui.close_menu();
                    }
                }
            });
        });
        ui.separator();
        self.menu_selection_extra(ui);
    }
}

// ---------------------------------------------------------------------------
// Relleno: Cerrar y rellenar, Relleno con lazo, Rellenar restante, Quitar polvo
// ---------------------------------------------------------------------------

impl OniriApp {
    /// Entrada de la herramienta Relleno (cubo con clic y variantes de arrastre).
    pub(crate) fn fill_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        let kind = self.ui.select.fill.kind;
        if kind == FillKind::Bucket {
            if response.clicked() {
                let doc_pos = response
                    .interact_pointer_pos()
                    .and_then(|sp| self.viewport.screen_to_doc(sp, cv.center, cv.doc_w, cv.doc_h));
                if let Some(p) = doc_pos {
                    let color = self.color_u8();
                    let opts = self.fill_opts;
                    let engine = self.fill_engine.get_or_insert_with(oniri_brush_core::SmartFillCore::new);
                    let t0 = std::time::Instant::now();
                    match self.doc.fill_at(p.x, p.y, color, &opts, engine) {
                        Ok(0) => self.status_msg = "Nada que rellenar en ese punto".into(),
                        Ok(n) => {
                            self.status_msg = format!("Relleno: {} px en {:.1} ms", n, t0.elapsed().as_secs_f32() * 1000.0);
                            self.push_recent_color();
                        }
                        Err(e) => self.status_msg = e.into(),
                    }
                }
            }
            return;
        }
        if self.doc.is_stroking() {
            return;
        }
        let mut pressed: Option<Pos2> = None;
        let mut released = false;
        let (latest, down) = ctx.input(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => pressed = Some(*pos),
                    egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. } => released = true,
                    _ => {}
                }
            }
            (i.pointer.latest_pos(), i.pointer.primary_down())
        });
        if let Some(sp) = pressed.filter(|_| response.hovered()) {
            let d = self.to_doc(cv, sp);
            let f = &mut self.ui.select.fill;
            f.path.clear();
            f.path.push([d.x, d.y]);
            f.dragging = true;
        }
        if !self.ui.select.fill.dragging {
            return;
        }
        if let Some(p) = latest {
            let d = self.to_doc(cv, p);
            let f = &mut self.ui.select.fill;
            let last = *f.path.last().unwrap();
            if (last[0] - d.x).hypot(last[1] - d.y) >= 1.0 {
                f.path.push([d.x, d.y]);
            }
        }
        if released || !down {
            self.ui.select.fill.dragging = false;
            let path = std::mem::take(&mut self.ui.select.fill.path);
            self.fill_finish_drag(kind, path);
        }
    }

    fn fill_finish_drag(&mut self, kind: FillKind, path: Vec<[f32; 2]>) {
        let color = self.color_u8();
        let opts = self.fill_opts;
        let (gap, size, dust) = {
            let f = &self.ui.select.fill;
            (f.gap, f.size, f.dust.max(0) as u32)
        };
        let engine = self.fill_engine.get_or_insert_with(oniri_brush_core::SmartFillCore::new);
        let t0 = std::time::Instant::now();
        let res = match kind {
            FillKind::Lasso if path.len() >= 3 => self.doc.lasso_fill(&path, color),
            FillKind::Enclose if path.len() >= 3 => self.doc.enclose_fill(&path, color, &opts, gap, engine),
            FillKind::Leftover if !path.is_empty() => self.doc.leftover_fill(&path, size * 0.5, color, &opts, gap, dust, engine),
            _ => return,
        };
        match res {
            Ok(0) => self.status_msg = "Nada que rellenar en esa zona".into(),
            Ok(n) => {
                self.status_msg = format!("Relleno: {} px en {:.1} ms", n, t0.elapsed().as_secs_f32() * 1000.0);
                self.push_recent_color();
            }
            Err(e) => self.status_msg = e.into(),
        }
    }

    /// Vista previa del lazo / trazo de relleno y cursor de "Rellenar restante".
    pub(crate) fn fill_overlay(&self, painter: &egui::Painter, cv: CanvasView) {
        if self.tool_mode != ToolMode::Fill {
            return;
        }
        let f = &self.ui.select.fill;
        let stroke = Stroke::new(1.2_f32, pal::HIGHLIGHT());
        let pts: Vec<Pos2> = f.path.iter().map(|p| self.to_screen(cv, Pos2::new(p[0], p[1]))).collect();
        match f.kind {
            FillKind::Bucket => {}
            FillKind::Enclose | FillKind::Lasso => {
                if f.dragging && pts.len() >= 2 {
                    let hl = pal::HIGHLIGHT();
                    if pts.len() >= 3 {
                        painter.add(Shape::line(pts.iter().copied().chain(std::iter::once(pts[0])).collect(), stroke));
                    } else {
                        painter.add(Shape::line(pts, stroke));
                    }
                    let _ = hl;
                }
            }
            FillKind::Leftover => {
                let w = (f.size * self.viewport.zoom).max(2.0);
                let hl = pal::HIGHLIGHT();
                if f.dragging && pts.len() >= 2 {
                    painter.add(Shape::line(pts, Stroke::new(w, Color32::from_rgba_unmultiplied(hl.r(), hl.g(), hl.b(), 70))));
                }
                if let Some(h) = painter.ctx().input(|i| i.pointer.hover_pos()).filter(|h| cv.panel.contains(*h)) {
                    painter.circle_stroke(h, (w * 0.5).max(1.5), stroke);
                }
            }
        }
    }

    /// Submenú "Quitar polvo…" (se cuelga del menú Filtro): umbral en px de área y botón.
    pub(crate) fn menu_remove_dust(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Quitar polvo…", |ui| {
            ui.label(egui::RichText::new("Elimina manchas aisladas menores que:").size(11.0).color(pal::TEXT_DIM()));
            ui.add(egui::Slider::new(&mut self.ui.select.dust_menu, 1..=200).suffix(" px"));
            if ui.button("Aplicar").clicked() {
                match self.doc.remove_dust(self.ui.select.dust_menu.max(1) as u32) {
                    Ok(0) => self.status_msg = "No se encontró polvo".into(),
                    Ok(n) => self.status_msg = format!("Quitar polvo: {n} manchas eliminadas"),
                    Err(e) => self.status_msg = e.into(),
                }
                ui.close_menu();
            }
        });
    }
}
