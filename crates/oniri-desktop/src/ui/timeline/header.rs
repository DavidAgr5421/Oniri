//! Cabecera de la línea de tiempo: transporte, contador, cebolla, zoom y rangos.
use super::TimelineUi;
use crate::document::{FrameRange, Ranges, MAX_FRAME, MIN_START_FRAME};
use crate::ui::prelude::*;
use egui::{pos2, vec2, Align, FontId, Layout, Painter, Rect, Sense, Stroke, UiBuilder, Vec2};

const HEADER_H: f32 = 38.0;

/// Glifos de la cabecera (los que no están en `theme::Icon` se dibujan aquí).
#[derive(Clone, Copy)]
enum G {
    Icon(Icon),
    First,
    Prev,
    Next,
    Last,
    Loop,
    ZoomIn,
    ZoomOut,
    /// Rombo con un signo más: añadir clave de movimiento.
    AddKey,
}

fn tri(p: &Painter, c: egui::Pos2, k: f32, dir: f32, col: egui::Color32) {
    // `dir` = -1 apunta a la izquierda, +1 a la derecha.
    p.add(egui::Shape::convex_polygon(
        vec![pos2(c.x + dir * k * 0.7, c.y), pos2(c.x - dir * k * 0.5, c.y - k * 0.9), pos2(c.x - dir * k * 0.5, c.y + k * 0.9)],
        col,
        Stroke::new(1.0_f32, col),
    ));
}

fn paint_glyph(p: &Painter, rect: Rect, g: G, col: egui::Color32) {
    let c = rect.center();
    let k = rect.width().min(rect.height()) * 0.36;
    let st = Stroke::new(1.5_f32, col);
    match g {
        G::Icon(i) => theme::paint_icon(p, rect, i, col),
        G::First => {
            p.line_segment([pos2(c.x - k * 0.9, c.y - k), pos2(c.x - k * 0.9, c.y + k)], st);
            tri(p, pos2(c.x + k * 0.2, c.y), k, -1.0, col);
        }
        G::Last => {
            p.line_segment([pos2(c.x + k * 0.9, c.y - k), pos2(c.x + k * 0.9, c.y + k)], st);
            tri(p, pos2(c.x - k * 0.2, c.y), k, 1.0, col);
        }
        G::Prev => tri(p, c, k, -1.0, col),
        G::Next => tri(p, c, k, 1.0, col),
        G::Loop => {
            let h = k * 0.6;
            for s in [1.0_f32, -1.0] {
                p.add(egui::Shape::line(
                    vec![pos2(c.x - s * k * 0.9, c.y + s * h * 0.2), pos2(c.x - s * k * 0.9, c.y - s * h), pos2(c.x + s * k * 0.45, c.y - s * h)],
                    st,
                ));
                p.add(egui::Shape::convex_polygon(
                    vec![
                        pos2(c.x + s * k * 0.45, c.y - s * h - k * 0.35),
                        pos2(c.x + s * k * 0.45, c.y - s * h + k * 0.35),
                        pos2(c.x + s * k * 0.95, c.y - s * h),
                    ],
                    col,
                    Stroke::NONE,
                ));
            }
        }
        G::AddKey => {
            let r = k * 1.1;
            let d = pos2(c.x - k * 0.25, c.y);
            p.add(egui::Shape::convex_polygon(vec![pos2(d.x, d.y - r), pos2(d.x + r, d.y), pos2(d.x, d.y + r), pos2(d.x - r, d.y)], col, Stroke::NONE));
            let pc = pos2(c.x + k * 0.95, c.y - k * 0.75);
            p.line_segment([pos2(pc.x - k * 0.45, pc.y), pos2(pc.x + k * 0.45, pc.y)], st);
            p.line_segment([pos2(pc.x, pc.y - k * 0.45), pos2(pc.x, pc.y + k * 0.45)], st);
        }
        G::ZoomIn | G::ZoomOut => {
            p.line_segment([pos2(c.x - k * 0.7, c.y), pos2(c.x + k * 0.7, c.y)], st);
            if matches!(g, G::ZoomIn) {
                p.line_segment([pos2(c.x, c.y - k * 0.7), pos2(c.x, c.y + k * 0.7)], st);
            }
        }
    }
}

fn glyph_btn(ui: &mut egui::Ui, size: Vec2, tip: &str, selected: bool, g: G) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let (bg, fg) = if selected {
            (pal::SELECTION(), pal::ACCENT_LAVENDER())
        } else if resp.hovered() {
            (pal::BG_HOVER(), pal::TEXT())
        } else {
            (egui::Color32::TRANSPARENT, pal::TEXT_DIM())
        };
        let p = ui.painter();
        if bg != egui::Color32::TRANSPARENT {
            p.rect_filled(rect, 5.0, bg);
        }
        paint_glyph(p, Rect::from_center_size(rect.center(), Vec2::splat(18.0)), g, fg);
    }
    resp.on_hover_text(tip)
}

fn vsep(ui: &mut egui::Ui) {
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(vec2(1.0, 18.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, pal::BORDER());
    ui.add_space(4.0);
}

/// Campos numéricos de un rango; devuelve el nuevo si cambió. `right_to_left`: el fin se añade
/// primero para que quede a la derecha del inicio.
fn range_fields(ui: &mut egui::Ui, range: FrameRange, right_to_left: bool) -> Option<FrameRange> {
    let (mut start, mut end) = (range.start, range.end);
    let mut changed = false;
    for is_end in if right_to_left { [true, false] } else { [false, true] } {
        let field = if is_end {
            egui::DragValue::new(&mut end).range(range.start..=MAX_FRAME).prefix("fin ")
        } else {
            egui::DragValue::new(&mut start).range(MIN_START_FRAME..=range.end).prefix("inicio ")
        };
        changed |= ui.add(field.update_while_editing(false)).changed();
    }
    changed.then(|| FrameRange::new(start, end))
}

impl OniriApp {
    /// Menú "Salida": el rango de exportación sigue al de reproducción salvo que se fije otro.
    fn export_range_options(&mut self, ui: &mut egui::Ui) {
        let ranges = self.doc.ranges();
        ui.label(egui::RichText::new("Rango de exportación").color(pal::TEXT_DIM()));
        let mut follows = ranges.export.is_none();
        if ui.checkbox(&mut follows, "Igual que la reproducción").changed() {
            self.doc.set_ranges(Ranges { export: (!follows).then_some(ranges.playback), ..ranges });
        }
        let ranges = self.doc.ranges();
        if let Some(export) = ranges.export {
            ui.horizontal(|ui| {
                if let Some(r) = range_fields(ui, export, false) {
                    self.doc.edit_ranges(Ranges { export: Some(r), ..ranges });
                }
            });
        }
    }

    pub(crate) fn timeline_header(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi) {
        let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), HEADER_H));
        ui.allocate_rect(rect, Sense::hover());
        ui.painter().rect_filled(rect, 0.0, pal::BG_SECTION_HEADER());
        ui.painter().hline(rect.x_range(), rect.max.y - 0.5, Stroke::new(1.0_f32, pal::BORDER()));
        let inner = rect.shrink2(vec2(8.0, 0.0));

        // Reservar primero el ancho de los controles derechos para evitar solapamientos.
        let right_w = 276.0_f32.min((inner.width() * 0.45).max(160.0));
        let right_rect = Rect::from_min_max(pos2((inner.max.x - right_w).max(inner.min.x), inner.min.y), inner.max);
        let left_rect = Rect::from_min_max(inner.min, pos2((right_rect.min.x - 6.0).max(inner.min.x), inner.max.y));

        ui.scope_builder(UiBuilder::new().max_rect(right_rect).layout(Layout::right_to_left(Align::Center)), |ui| {
            let ranges = self.doc.ranges();
            if let Some(playback) = range_fields(ui, ranges.playback, true) {
                self.doc.edit_ranges(Ranges { playback, ..ranges });
            }
            ui.add(egui::DragValue::new(&mut self.fps).range(1..=60).suffix(" fps"));
            let label = match ranges.export {
                Some(r) => format!("Salida {} a {}", r.start, r.end),
                None => "Salida".to_string(),
            };
            ui.menu_button(label, |ui| self.export_range_options(ui))
                .response
                .on_hover_text("Rango que exportan la secuencia PNG y el GIF");
        });

        // Izquierda: transporte, contador, cebolla, zoom dentro de ScrollArea horizontal.
        ui.scope_builder(UiBuilder::new().max_rect(left_rect).layout(Layout::left_to_right(Align::Center)), |ui| {
            egui::ScrollArea::horizontal()
                .id_salt("timeline_header_left_scroll")
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
            let cur = self.doc.frame;
            let range = self.frame_range();
            // Cápsula de transporte agrupada.
            let t_start = ui.cursor().min;
            egui::Frame::new()
                .fill(pal::BG_INPUT())
                .stroke(Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.85)))
                .corner_radius(egui::CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(2, 1))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 1.0;
                        let sq_t = vec2(24.0, 24.0);
                        if glyph_btn(ui, sq_t, "Inicio de reproducción", false, G::First).clicked() {
                            self.set_frame(range.start);
                        }
                        if glyph_btn(ui, sq_t, "Frame anterior", false, G::Prev).clicked() {
                            self.set_frame(cur - 1);
                        }
                        let (pi, pt) = if self.is_playing { (Icon::Pause, "Pausa") } else { (Icon::Play, "Reproducir") };
                        if glyph_btn(ui, vec2(30.0, 24.0), pt, self.is_playing, G::Icon(pi)).clicked() {
                            self.toggle_play();
                        }
                        if glyph_btn(ui, sq_t, "Frame siguiente", false, G::Next).clicked() {
                            self.set_frame(cur + 1);
                        }
                        if glyph_btn(ui, sq_t, "Fin de reproducción", false, G::Last).clicked() {
                            self.set_frame(range.end);
                        }
                        let tip = if self.loop_playback { "Bucle activado" } else { "Bucle desactivado: se detiene al final" };
                        if glyph_btn(ui, sq_t, tip, self.loop_playback, G::Loop).clicked() {
                            self.loop_playback = !self.loop_playback;
                        }
                    });
                });
            let _ = t_start;
            ui.add_space(6.0);

            let galley = ui.painter().layout_no_wrap(format!("{} / {}", cur, range.end), FontId::monospace(11.5), pal::HIGHLIGHT());
            let w = (galley.size().x + 16.0).max(66.0);
            let (r, cresp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
            ui.painter().rect_filled(r, 4.0, pal::BG_INPUT());
            ui.painter().rect_stroke(r, 4.0, Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.85)), egui::StrokeKind::Inside);
            ui.painter().galley(r.center() - galley.size() * 0.5, galley, pal::HIGHLIGHT());
            let secs = (cur - range.start).max(0) as f32 / self.fps.max(1) as f32;
            cresp.on_hover_text(format!("Tiempo aprox.: {:02}:{:05.2} ({} fps)", (secs / 60.0) as u32, secs % 60.0, self.fps));

            let sq = vec2(26.0, 26.0);
            vsep(ui);
            let onion_btn = glyph_btn(ui, sq, "Papel cebolla (clic derecho: ajustes)", self.doc.onion.enabled, G::Icon(Icon::Onion));
            if onion_btn.clicked() {
                self.doc.onion.enabled = !self.doc.onion.enabled;
                self.doc.mark_all_dirty();
            }
            onion_btn.context_menu(|ui| self.onion_options(ui));
            ui.menu_button("Cebolla", |ui| self.onion_options(ui)).response.on_hover_text("Ajustes del papel cebolla");
            ui.menu_button("Cel auto", |ui| self.auto_cel_options(ui))
                .response
                .on_hover_text("Cel que se crea al dibujar en la línea de tiempo");
            vsep(ui);
            let tip = format!("Clave de movimiento en el cabezal ({})", self.sc(crate::shortcuts::Action::AddMotionKey));
            if glyph_btn(ui, sq, &tip, false, G::AddKey).clicked() {
                self.add_motion_key_active_in(tl);
            }
            if ui
                .selectable_label(self.ui.motion.active, "Objeto")
                .on_hover_text("Mover, escalar, rotar y editar el ancla de las claves en el lienzo")
                .clicked()
            {
                self.ui.motion.active = !self.ui.motion.active;
            }
            if self.ui.motion.auto_key {
                let (dr, _) = ui.allocate_exact_size(vec2(8.0, 14.0), Sense::hover());
                ui.painter().circle_filled(dr.center(), 3.2, pal::DANGER());
            }
            let auto_label = egui::RichText::new("Auto").color(if self.ui.motion.auto_key { pal::DANGER() } else { pal::TEXT_DIM() });
            if ui
                .selectable_label(self.ui.motion.auto_key, auto_label)
                .on_hover_text("Auto-clave: crea una clave al mover el objeto en otro frame")
                .clicked()
            {
                self.ui.motion.auto_key = !self.ui.motion.auto_key;
            }
            if ui
                .selectable_label(self.ui.graph.open, "Curvas")
                .on_hover_text("Editor de gráficas y aceleraciones")
                .clicked()
            {
                self.ui.graph.open = !self.ui.graph.open;
            }
            ui.menu_button("Cámara", |ui| {
                let mut en = self.doc.camera.enabled;
                if ui.checkbox(&mut en, "Activar cámara 2D").changed() {
                    self.doc.camera_set_enabled(en);
                }
                let mut prev = self.doc.camera.preview;
                if ui.checkbox(&mut prev, "Ver a través de la cámara").changed() {
                    self.doc.camera_set_preview(prev);
                }
                let mut exp = self.doc.camera.apply_on_export;
                if ui.checkbox(&mut exp, "Aplicar al exportar").changed() {
                    self.doc.camera_set_export(exp);
                }
                ui.separator();
                if ui.checkbox(&mut self.ui.motion.edit_camera, "Editar cámara en el lienzo").changed() && self.ui.motion.edit_camera {
                    self.ui.motion.active = true;
                    if !self.doc.camera.enabled {
                        self.doc.camera_set_enabled(true);
                    }
                }
                if ui.button("Añadir clave de cámara aquí").clicked() {
                    let f = self.doc.frame;
                    if let Err(e) = self.doc.camera_add_key(f) {
                        self.status_msg = e.into();
                    }
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("Pista de cámara 2D");
            ui.menu_button("Caché", |ui| {
                if ui.checkbox(&mut self.playback_cache.enabled, "Caché de reproducción (LZ4)").changed() && !self.playback_cache.enabled {
                    self.playback_cache.clear();
                }
                if ui.checkbox(&mut self.playback_cache.half_res, "Preferir velocidad (1/2 resolución)").changed() {
                    self.playback_cache.clear();
                }
                ui.separator();
                ui.label(egui::RichText::new("Presupuesto máximo").color(pal::TEXT_DIM()));
                for mb in [128usize, 256, 512, 1024] {
                    let bytes = mb * 1024 * 1024;
                    if ui.selectable_label(self.playback_cache.budget_bytes == bytes, format!("{mb} MB")).clicked() {
                        self.playback_cache.set_budget(bytes);
                    }
                }
                let (n, used, budget) = self.playback_cache.stats();
                ui.separator();
                ui.label(format!("{n} frames · {:.1} / {} MB", used as f64 / 1048576.0, budget / 1048576));
                if ui.button("Limpiar caché").clicked() {
                    self.playback_cache.clear();
                    ui.close_menu();
                }
            })
            .response
            .on_hover_text("Caché comprimida de fotogramas reproducidos");
            vsep(ui);

            let zs = vec2(22.0, 22.0);
            if glyph_btn(ui, zs, "Alejar", false, G::ZoomOut).clicked() {
                tl.cell_w = (tl.cell_w - 4.0).max(10.0);
            }
            ui.spacing_mut().slider_width = 80.0;
            ui.add(egui::Slider::new(&mut tl.cell_w, 10.0..=64.0).show_value(false).step_by(1.0));
            if glyph_btn(ui, zs, "Acercar", false, G::ZoomIn).clicked() {
                tl.cell_w = (tl.cell_w + 4.0).min(64.0);
            }
            ui.label(egui::RichText::new(format!("{}px", tl.cell_w.round() as i32)).monospace().size(10.0).color(pal::TEXT_DIM()));
                    });
                });
        });
    }
}
