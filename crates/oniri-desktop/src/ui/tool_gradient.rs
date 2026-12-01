//! Herramienta Degradado (ToolMode::Gradient, Shift+G).
//!
//! Arrastrar sobre el lienzo define inicio→fin (Shift = ángulos de 45°); mientras se arrastra se
//! muestra una vista previa a baja resolución (≤ 256 px) y al soltar se aplica a la capa activa
//! mediante `Document::apply_gradient` (selección, bloqueo de alfa, máscara e historial incluidos).
#![allow(dead_code)]
use super::prelude::*;
use crate::document::{GradRepeat, GradShape, Gradient, GradientBlend, GradientPreset, Stop, StopColor};
use egui::{Color32, Pos2, Sense, Stroke, Vec2};
use std::time::Instant;

pub(crate) struct GradientUi {
    pub grad: Gradient,
    /// Subherramienta activa (None = degradado editado a mano).
    pub preset: Option<GradientPreset>,
    pub erase: bool,
    /// Opacidad 0..=1.
    pub opacity: f32,
    pub blend: BlendMode,
    pub selected_stop: usize,
    /// Arrastre en curso (documento).
    pub start: Option<Pos2>,
    pub current: Pos2,
    tex: Option<egui::TextureHandle>,
}

impl GradientUi {
    /// Al cambiar de documento (se conservan las preferencias).
    pub(super) fn reset_document(&mut self) {
        (self.start, self.tex) = (None, None);
    }
}

impl Default for GradientUi {
    fn default() -> Self {
        Self {
            grad: Gradient::fg_to_bg(),
            preset: Some(GradientPreset::FgToBg),
            erase: false,
            opacity: 1.0,
            blend: BlendMode::Normal,
            selected_stop: 0,
            start: None,
            current: Pos2::ZERO,
            tex: None,
        }
    }
}

const PREVIEW_MAX: u32 = 256;

fn snap45(start: Pos2, end: Pos2) -> Pos2 {
    let d = end - start;
    let l = d.length();
    if l <= 0.0 {
        return end;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let ang = (d.y.atan2(d.x) / step).round() * step;
    start + Vec2::angled(ang) * l
}

fn row(ui: &mut egui::Ui, name: &str, active: bool) -> bool {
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
    resp.clicked()
}

fn c32(c: [f32; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied((c[0] * 255.0 + 0.5) as u8, (c[1] * 255.0 + 0.5) as u8, (c[2] * 255.0 + 0.5) as u8, (c[3] * 255.0 + 0.5) as u8)
}

/// Barra del degradado con asas de paradas. Devuelve `true` si se modificó el degradado.
fn stop_bar(ui: &mut egui::Ui, g: &mut Gradient, sel: &mut usize, p: [f32; 3], s: [f32; 3]) -> bool {
    let mut changed = false;
    let w = ui.available_width().max(80.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::click());
    let bar = egui::Rect::from_min_size(rect.min + Vec2::new(7.0, 0.0), Vec2::new(w - 14.0, 22.0));
    let painter = ui.painter_at(rect);
    // Damero de fondo para ver la transparencia.
    painter.rect_filled(bar, 2.0, Color32::from_gray(70));
    let mut x = bar.left();
    let mut k = 0;
    while x < bar.right() {
        let x2 = (x + 8.0).min(bar.right());
        for (r, off) in [(0, 0), (1, 1)] {
            if (k + off) % 2 == 0 {
                let y = bar.top() + r as f32 * 11.0;
                painter.rect_filled(egui::Rect::from_min_max(Pos2::new(x, y), Pos2::new(x2, y + 11.0)), 0.0, Color32::from_gray(105));
            }
        }
        x = x2;
        k += 1;
    }
    let lut = g.build_lut(p, s);
    let mut mesh = egui::Mesh::default();
    let n = 64;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let col = c32(lut[(t * (crate::document::LUT_N - 1) as f32 + 0.5) as usize]);
        let xx = bar.left() + t * bar.width();
        mesh.colored_vertex(Pos2::new(xx, bar.top()), col);
        mesh.colored_vertex(Pos2::new(xx, bar.bottom()), col);
        if i > 0 {
            let b = (i * 2) as u32;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.rect_stroke(bar, 2.0, Stroke::new(1.0_f32, pal::BORDER()), egui::StrokeKind::Inside);

    // Clic en la barra: añade una parada con el color actual en ese punto.
    if resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            if pos.y <= bar.bottom() + 1.0 {
                let t = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
                let c = lut[(t * (crate::document::LUT_N - 1) as f32 + 0.5) as usize];
                g.stops.push(Stop::new(t, StopColor::Fixed([c[0], c[1], c[2]]), c[3]));
                *sel = g.stops.len() - 1;
                changed = true;
            }
        }
    }

    let mut remove = None;
    for i in 0..g.stops.len() {
        let st = g.stops[i];
        let hx = bar.left() + st.pos.clamp(0.0, 1.0) * bar.width();
        let hrect = egui::Rect::from_center_size(Pos2::new(hx, bar.bottom() + 9.0), Vec2::new(14.0, 16.0));
        let r = ui.interact(hrect, ui.id().with(("gstop", i)), Sense::click_and_drag());
        if r.clicked() || r.drag_started() {
            *sel = i;
        }
        if r.dragged() {
            if let Some(pp) = r.interact_pointer_pos() {
                g.stops[i].pos = ((pp.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
                changed = true;
            }
        }
        if r.drag_stopped() && g.stops.len() > 2 {
            if let Some(pp) = ui.ctx().pointer_latest_pos() {
                if pp.y > bar.bottom() + 34.0 || pp.y < bar.top() - 30.0 {
                    remove = Some(i);
                }
            }
        }
        let rgb = lut_color_of(&st, p, s);
        let selected = *sel == i;
        let tri = vec![Pos2::new(hx, bar.bottom() + 1.0), Pos2::new(hx - 6.0, bar.bottom() + 8.0), Pos2::new(hx + 6.0, bar.bottom() + 8.0)];
        painter.add(egui::Shape::convex_polygon(tri, if selected { pal::TEXT() } else { pal::TEXT_DIM() }, Stroke::NONE));
        let sq = egui::Rect::from_min_size(Pos2::new(hx - 6.0, bar.bottom() + 8.0), Vec2::new(12.0, 10.0));
        painter.rect_filled(sq, 2.0, rgb);
        painter.rect_stroke(
            sq,
            2.0,
            Stroke::new(if selected { 2.0_f32 } else { 1.0 }, if selected { pal::TEXT() } else { pal::BORDER() }),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(i) = remove {
        g.stops.remove(i);
        *sel = (*sel).min(g.stops.len() - 1);
        changed = true;
    }
    changed
}

fn lut_color_of(st: &Stop, p: [f32; 3], s: [f32; 3]) -> Color32 {
    let c = match st.color {
        StopColor::Fixed(c) => c,
        StopColor::Primary => p,
        StopColor::Secondary => s,
    };
    c32([c[0], c[1], c[2], 1.0])
}

impl OniriApp {
    /// Entrada sobre el lienzo cuando la herramienta está activa.
    pub(crate) fn gradient_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        let shift = ctx.input(|i| i.modifiers.shift);
        let pos = response.interact_pointer_pos();
        if response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(p) = pos {
                let d = self.to_doc(cv, p);
                self.ui.gradient.start = Some(d);
                self.ui.gradient.current = d;
            }
        }
        if let (Some(start), Some(p)) = (self.ui.gradient.start, pos) {
            let mut d = self.to_doc(cv, p);
            if shift {
                d = snap45(start, d);
            }
            self.ui.gradient.current = d;
        }
        if response.drag_stopped() {
            if let Some(start) = self.ui.gradient.start.take() {
                let end = self.ui.gradient.current;
                if (end - start).length() > 1.0 {
                    self.gradient_commit(start, end);
                }
            }
        }
    }

    fn gradient_commit(&mut self, start: Pos2, end: Pos2) {
        let u = &self.ui.gradient;
        let gb = GradientBlend { opacity: u.opacity, mode: u.blend, erase: u.erase };
        let t0 = Instant::now();
        let r = self.doc.apply_gradient([start.x, start.y], [end.x, end.y], &u.grad, self.brush_color, self.secondary_color, gb);
        self.status_msg = match r {
            Ok(()) => format!("Degradado aplicado en {:.1} ms", t0.elapsed().as_secs_f32() * 1000.0),
            Err(e) => e.to_string(),
        };
    }

    /// Superposición sobre el lienzo (siempre se llama; dibuja solo si hace falta).
    pub(crate) fn gradient_overlay(&mut self, ctx: &egui::Context, painter: &egui::Painter, cv: CanvasView) {
        if self.tool_mode != ToolMode::Gradient {
            return;
        }
        let Some(start) = self.ui.gradient.start else { return };
        let end = self.ui.gradient.current;
        if (end - start).length() < 0.5 {
            return;
        }
        // Vista previa a baja resolución.
        let bounds = self.doc.gradient_bounds();
        let u = &self.ui.gradient;
        let sel = self.doc.selection().map(|s| (&s.mask[..], self.doc.width));
        let prev = crate::document::gradient_preview_rgba(
            &u.grad,
            self.brush_color,
            self.secondary_color,
            [start.x, start.y],
            [end.x, end.y],
            bounds,
            sel,
            PREVIEW_MAX,
            u.erase,
        );
        let opacity = u.opacity;
        if let Some((w, h, px)) = prev {
            let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &px);
            match self.ui.gradient.tex.as_mut() {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.ui.gradient.tex = Some(ctx.load_texture("gradient_preview", img, egui::TextureOptions::LINEAR)),
            }
            if let Some(tex) = self.ui.gradient.tex.as_ref() {
                let (bw, bh) = ((bounds[2] - bounds[0]) as f32, (bounds[3] - bounds[1]) as f32);
                let scale = (bw.max(bh) / PREVIEW_MAX as f32).max(1.0);
                let (umax, vmax) = ((bw / scale / w as f32).min(1.0), (bh / scale / h as f32).min(1.0));
                let (x0, y0, x1, y1) = (bounds[0] as f32, bounds[1] as f32, bounds[2] as f32, bounds[3] as f32);
                let tint = Color32::from_white_alpha((opacity.clamp(0.0, 1.0) * 255.0) as u8);
                let mut mesh = egui::Mesh::with_texture(tex.id());
                for (x, y, uu, vv) in [(x0, y0, 0.0, 0.0), (x1, y0, umax, 0.0), (x1, y1, umax, vmax), (x0, y1, 0.0, vmax)] {
                    mesh.vertices.push(egui::epaint::Vertex { pos: self.to_screen(cv, Pos2::new(x, y)), uv: Pos2::new(uu, vv), color: tint });
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                painter.add(egui::Shape::mesh(mesh));
            }
        }
        // Guía: línea con extremos y contorno de la forma.
        let (sa, ea) = (self.to_screen(cv, start), self.to_screen(cv, end));
        let g = &self.ui.gradient.grad;
        if g.shape != GradShape::Linear {
            let d = end - start;
            let r = d.length();
            let ax = d / r;
            let (rx, ry) = (r, if g.shape == GradShape::Elliptic { r * g.ratio.clamp(0.05, 1.0) } else { r });
            let pts: Vec<Pos2> = (0..=64)
                .map(|i| {
                    let a = i as f32 / 64.0 * std::f32::consts::TAU;
                    let (lx, ly) = (a.cos() * rx, a.sin() * ry);
                    self.to_screen(cv, start + ax * lx + Vec2::new(-ax.y, ax.x) * ly)
                })
                .collect();
            painter.add(egui::Shape::line(pts.clone(), Stroke::new(3.0_f32, Color32::from_black_alpha(120))));
            painter.add(egui::Shape::line(pts, Stroke::new(1.2_f32, Color32::WHITE)));
        }
        painter.line_segment([sa, ea], Stroke::new(3.0_f32, Color32::from_black_alpha(140)));
        painter.line_segment([sa, ea], Stroke::new(1.5_f32, Color32::WHITE));
        painter.circle(sa, 5.0, Color32::WHITE, Stroke::new(1.5_f32, Color32::BLACK));
        painter.circle(ea, 5.0, pal::ACCENT_LAVENDER(), Stroke::new(1.5_f32, Color32::WHITE));
    }

    /// Panel "Subherramientas".
    pub(crate) fn gradient_subtools(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 6)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 3.0);
            for p in GradientPreset::ALL {
                if row(ui, p.name(), self.ui.gradient.preset == Some(p)) {
                    let (mut g, erase) = p.build();
                    let old = &self.ui.gradient.grad;
                    g.shape = old.shape;
                    g.dither = old.dither;
                    g.reverse = old.reverse;
                    g.ratio = old.ratio;
                    self.ui.gradient.grad = g;
                    self.ui.gradient.erase = erase;
                    self.ui.gradient.preset = Some(p);
                    self.ui.gradient.selected_stop = 0;
                }
            }
        });
    }

    /// Panel "Propiedad de herramienta".
    pub(crate) fn gradient_properties(&mut self, ui: &mut egui::Ui) {
        let (primary, secondary) = (self.brush_color, self.secondary_color);
        let dim = |ui: &mut egui::Ui, t: &str| {
            ui.label(egui::RichText::new(t).size(11.0).color(pal::TEXT_DIM()));
        };
        let u = &mut self.ui.gradient;
        let mut custom = false;
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
            dim(ui, "Degradado");
            if stop_bar(ui, &mut u.grad, &mut u.selected_stop, primary, secondary) {
                custom = true;
            }
            dim(ui, "Clic en la barra: añadir parada · arrastrar fuera: quitar");
            u.selected_stop = u.selected_stop.min(u.grad.stops.len().saturating_sub(1));
            let sel = u.selected_stop;
            let can_delete = u.grad.stops.len() > 2;
            let mut delete = false;
            if let Some(st) = u.grad.stops.get_mut(sel) {
                ui.horizontal(|ui| {
                    dim(ui, "Parada");
                    let mode = |c: &StopColor| match c {
                        StopColor::Fixed(_) => 0,
                        StopColor::Primary => 1,
                        StopColor::Secondary => 2,
                    };
                    let mut m = mode(&st.color);
                    let before = m;
                    egui::ComboBox::from_id_salt("grad_stop_mode")
                        .selected_text(["Color fijo", "Color de dibujo", "Color secundario"][m])
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut m, 0, "Color fijo");
                            ui.selectable_value(&mut m, 1, "Color de dibujo");
                            ui.selectable_value(&mut m, 2, "Color secundario");
                        });
                    if m != before {
                        let cur = match st.color {
                            StopColor::Fixed(c) => c,
                            StopColor::Primary => primary,
                            StopColor::Secondary => secondary,
                        };
                        st.color = match m {
                            0 => StopColor::Fixed(cur),
                            1 => StopColor::Primary,
                            _ => StopColor::Secondary,
                        };
                        custom = true;
                    }
                    if let StopColor::Fixed(c) = &mut st.color {
                        if ui.color_edit_button_rgb(c).changed() {
                            custom = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    dim(ui, "Posición");
                    let mut pct = st.pos * 100.0;
                    if ui.add(egui::DragValue::new(&mut pct).range(0.0..=100.0).suffix(" %")).changed() {
                        st.pos = pct / 100.0;
                        custom = true;
                    }
                    dim(ui, "Opacidad");
                    let mut a = st.alpha * 100.0;
                    if ui.add(egui::DragValue::new(&mut a).range(0.0..=100.0).suffix(" %")).changed() {
                        st.alpha = a / 100.0;
                        custom = true;
                    }
                });
                if ui.add_enabled(can_delete, egui::Button::new("Eliminar parada")).clicked() {
                    delete = true;
                }
            }
            if delete {
                u.grad.stops.remove(sel);
                u.selected_stop = sel.saturating_sub(1).min(u.grad.stops.len() - 1);
                custom = true;
            }
            ui.separator();
            ui.horizontal(|ui| {
                dim(ui, "Forma");
                egui::ComboBox::from_id_salt("grad_shape").selected_text(u.grad.shape.name()).show_ui(ui, |ui| {
                    for s in GradShape::ALL {
                        ui.selectable_value(&mut u.grad.shape, s, s.name());
                    }
                });
            });
            if u.grad.shape == GradShape::Elliptic {
                ui.horizontal(|ui| {
                    dim(ui, "Relación de ejes");
                    ui.add(egui::Slider::new(&mut u.grad.ratio, 0.1..=1.0));
                });
            }
            ui.horizontal(|ui| {
                dim(ui, "Repetición");
                egui::ComboBox::from_id_salt("grad_repeat").selected_text(u.grad.repeat.name()).show_ui(ui, |ui| {
                    for r in GradRepeat::ALL {
                        ui.selectable_value(&mut u.grad.repeat, r, r.name());
                    }
                });
            });
            ui.checkbox(&mut u.grad.reverse, "Invertir");
            ui.checkbox(&mut u.grad.dither, "Tramado (evita bandas)");
            ui.checkbox(&mut u.erase, "Borrar (quita opacidad de la capa)");
            ui.horizontal(|ui| {
                dim(ui, "Opacidad");
                let mut pct = u.opacity * 100.0;
                if ui.add(egui::Slider::new(&mut pct, 0.0..=100.0).suffix(" %")).changed() {
                    u.opacity = pct / 100.0;
                }
            });
            ui.horizontal(|ui| {
                dim(ui, "Modo de fusión");
                egui::ComboBox::from_id_salt("grad_blend").selected_text(u.blend.name()).width(130.0).show_ui(ui, |ui| {
                    for b in BlendMode::ALL {
                        ui.selectable_value(&mut u.blend, b, b.name());
                    }
                });
            });
        });
        if custom {
            u.preset = None;
        }
    }

    /// Atajos propios (se llama cada frame si no se está escribiendo).
    pub(crate) fn gradient_shortcuts(&mut self, ctx: &egui::Context) {
        if self.tool_mode == ToolMode::Gradient && self.ui.gradient.start.is_some() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.ui.gradient.start = None;
        }
    }
}
