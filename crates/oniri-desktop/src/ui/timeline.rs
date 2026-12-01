//! Panel de línea de tiempo (cabecera de transporte, columna de pistas, regla y rejilla de cels).
//! Especificación: crates/oniri-desktop/UI_SPEC.md ("Línea de tiempo").
//!
//! El desplazamiento se gestiona a mano (`scroll_x` / `scroll_y`) para que la regla quede fija
//! arriba y la columna de pistas comparta el desplazamiento vertical con la rejilla. Solo se
//! pintan las columnas visibles, así que 10000 frames cuestan lo mismo que 24.
#![allow(unused_imports)]
use super::prelude::*;
use super::PanelDim;
use crate::document::MIN_START_FRAME;
use egui::{pos2, vec2, Align, Align2, FontId, Layout, Painter, Rect, Sense, Stroke, StrokeKind, UiBuilder, Vec2};

const HEADER_H: f32 = 38.0;
const RULER_H: f32 = 28.0;
const ROW_H: f32 = 38.0;

pub(crate) struct TimelineUi {
    /// Ancho de celda (px) del zoom: 10..=64.
    pub cell_w: f32,
    /// Ancho de la columna de pistas: 120..=380.
    pub track_w: f32,
    pub scroll_x: f32,
    pub scroll_y: f32,
    /// TODO: main.rs reproduce siempre en bucle; este flag se usará cuando exista reproducción sin bucle.
    pub loop_playback: bool,
    /// Caché (id de capa, nº de cels) refrescada cada ~0.3 s.
    counts: Vec<(u32, i32)>,
    counts_t: f64,
    /// (inicio, fin) con los que se calculó `counts`.
    counts_range: (i32, i32),
    /// Arrastre de redimensionado de un tramo.
    resize: Option<Resize>,
    /// Capa y frame bajo el último clic derecho (para el menú contextual).
    ctx: Option<(usize, i32)>,
}

#[derive(Clone, Copy)]
struct Resize {
    idx: usize,
    start: i32,
    len: i32,
}

enum Act {
    New,
    Clear,
    Copy,
    Paste,
    Dup,
    Assign(u32),
    Dur(i32),
    DurDelta(i32),
    Delete(u32),
}

impl TimelineUi {
    /// Al cambiar de documento (se conservan los anchos de celda y de pistas).
    pub(super) fn reset_document(&mut self) {
        (self.scroll_x, self.scroll_y) = (0.0, 0.0);
        self.counts.clear();
        self.counts_t = f64::NEG_INFINITY;
        (self.resize, self.ctx) = (None, None);
    }
}

impl Default for TimelineUi {
    fn default() -> Self {
        Self {
            cell_w: 24.0,
            track_w: 180.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            loop_playback: true,
            counts: Vec::new(),
            counts_t: f64::NEG_INFINITY,
            counts_range: (0, 0),
            resize: None,
            ctx: None,
        }
    }
}

/// Desplazamiento horizontal (px, sin scroll) del borde izquierdo de la columna del frame `f`.
fn frame_to_x(f: i32, start: i32, cw: f32) -> f32 {
    f.saturating_sub(start) as f32 * cw
}

/// Frame cuya columna contiene el desplazamiento `x` (inversa de `frame_to_x`, sin recortar).
fn x_to_frame(x: f32, start: i32, cw: f32) -> i32 {
    ((x / cw).floor() as i32).saturating_add(start)
}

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

/// Capas animadas (no papel) de arriba abajo: (índice en `doc.layers`, capa).
fn anim_rows(doc: &Document) -> impl Iterator<Item = (usize, &crate::document::Layer)> + '_ {
    doc.layers.iter().enumerate().rev().filter(|(_, l)| l.animated && l.paper.is_none())
}

impl OniriApp {
    pub(crate) fn timeline_panel(&mut self, ctx: &egui::Context) {
        let mut tl = std::mem::take(&mut self.ui.timeline);
        let lay = &self.appearance.layout;
        let (id, height) = (lay.panel_id("timeline_panel"), lay.timeline_height);
        let out = egui::TopBottomPanel::bottom(id)
            .resizable(true)
            .default_height(height)
            .min_height(90.0)
            .max_height(600.0)
            .frame(egui::Frame::new().fill(pal::BG_DOCK()))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                self.timeline_header(ui, &mut tl);
                self.timeline_body(ui, &mut tl);
            });
        self.ui.timeline = tl;
        self.sync_panel_size(PanelDim::Timeline, out.response.rect.height());
    }

    fn timeline_header(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi) {
        let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), HEADER_H));
        ui.allocate_rect(rect, Sense::hover());
        ui.painter().rect_filled(rect, 0.0, pal::BG_SECTION_HEADER());
        ui.painter().hline(rect.x_range(), rect.max.y - 0.5, Stroke::new(1.0_f32, pal::BORDER()));
        let inner = rect.shrink2(vec2(8.0, 0.0));

        // Derecha: último frame, inicio y fps (el primero añadido queda más a la derecha).
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::right_to_left(Align::Center)), |ui| {
            let r = ui.add(egui::DragValue::new(&mut self.total_frames).range(1..=10000).prefix("fin "));
            if r.changed() {
                self.clamp_frame_to_range();
            }
            let mut start = self.start_frame;
            let r = ui
                .add(egui::DragValue::new(&mut start).range(MIN_START_FRAME..=1).prefix("inicio "))
                .on_hover_text("Primer frame (0 o negativo = pre-roll). Subirlo oculta cels sin borrarlos");
            if r.changed() {
                self.set_start_frame(start);
            }
            ui.add(egui::DragValue::new(&mut self.fps).range(1..=60).suffix(" fps"));
        });

        // Izquierda: transporte, contador, cebolla, zoom.
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            let cur = self.doc.frame;
            let total = self.total_frames;
            let sq = vec2(26.0, 26.0);
            if glyph_btn(ui, sq, "Primer frame", false, G::First).clicked() {
                self.set_frame(self.start_frame);
            }
            if glyph_btn(ui, sq, "Frame anterior", false, G::Prev).clicked() {
                self.set_frame(cur - 1);
            }
            let (pi, pt) = if self.is_playing { (Icon::Pause, "Pausa") } else { (Icon::Play, "Reproducir") };
            if glyph_btn(ui, vec2(32.0, 26.0), pt, false, G::Icon(pi)).clicked() {
                self.is_playing = !self.is_playing;
            }
            if glyph_btn(ui, sq, "Frame siguiente", false, G::Next).clicked() {
                self.set_frame(cur + 1);
            }
            if glyph_btn(ui, sq, "Último frame", false, G::Last).clicked() {
                self.set_frame(total);
            }
            if glyph_btn(ui, sq, "Bucle", tl.loop_playback, G::Loop).clicked() {
                tl.loop_playback = !tl.loop_playback;
            }
            ui.add_space(6.0);

            let galley = ui.painter().layout_no_wrap(format!("{} / {}", cur, total), FontId::monospace(12.0), pal::HIGHLIGHT());
            let w = (galley.size().x + 16.0).max(65.0);
            let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
            ui.painter().rect_filled(r, 3.0, pal::BG_INPUT());
            ui.painter().galley(r.center() - galley.size() * 0.5, galley, pal::HIGHLIGHT());

            vsep(ui);
            if glyph_btn(ui, sq, "Papel cebolla", self.doc.onion.enabled, G::Icon(Icon::Onion)).clicked() {
                self.doc.onion.enabled = !self.doc.onion.enabled;
                self.doc.mark_all_dirty();
            }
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
    }

    fn timeline_body(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi) {
        let body = ui.available_rect_before_wrap();
        if body.width() < 8.0 || body.height() < 8.0 {
            return;
        }
        ui.allocate_rect(body, Sense::hover());
        let painter = ui.painter_at(body);
        let base = ui.id().with("timeline_body");

        tl.track_w = tl.track_w.clamp(120.0, 380.0).min((body.width() - 60.0).max(60.0));
        tl.cell_w = tl.cell_w.clamp(10.0, 64.0);
        let cw = tl.cell_w;
        let total = self.total_frames.max(1);
        let start = self.start_frame.min(1);
        let n_frames = self.frame_range().count();
        let cur = self.doc.frame;

        let track = Rect::from_min_max(body.min, pos2(body.min.x + tl.track_w, body.max.y));
        let grid = Rect::from_min_max(pos2(track.max.x, body.min.y), body.max);
        let corner = Rect::from_min_size(track.min, vec2(track.width(), RULER_H));
        let ruler = Rect::from_min_size(grid.min, vec2(grid.width(), RULER_H));
        let track_rows = Rect::from_min_max(pos2(track.min.x, track.min.y + RULER_H), track.max);
        let rows_rect = Rect::from_min_max(pos2(grid.min.x, grid.min.y + RULER_H), grid.max);

        let n_rows = anim_rows(&self.doc).count();
        let content_w = n_frames as f32 * cw + 40.0;
        let content_h = n_rows as f32 * ROW_H;
        let max_x = (content_w - grid.width()).max(0.0);
        let max_y = (content_h - rows_rect.height()).max(0.0);

        // Rueda: vertical sobre las filas (o horizontal si no hay desbordamiento vertical).
        if ui.rect_contains_pointer(body) {
            let d = ui.input(|i| i.smooth_scroll_delta);
            if d != Vec2::ZERO {
                tl.scroll_x -= d.x;
                if max_y > 0.0 {
                    tl.scroll_y -= d.y;
                } else {
                    tl.scroll_x -= d.y;
                }
            }
        }
        // Auto-scroll: mantener el cabezal visible durante la reproducción.
        if self.is_playing {
            let x0 = frame_to_x(cur, start, cw);
            if x0 < tl.scroll_x || x0 + cw > tl.scroll_x + grid.width() {
                tl.scroll_x = (x0 - cw * 2.0).max(0.0);
            }
        }
        tl.scroll_x = tl.scroll_x.clamp(0.0, max_x);
        tl.scroll_y = tl.scroll_y.clamp(0.0, max_y);
        let (sx, sy) = (tl.scroll_x, tl.scroll_y);

        // Caché del contador de cels por capa.
        let now = ui.input(|i| i.time);
        if tl.counts_range != (start, total) || tl.counts.len() != n_rows || now - tl.counts_t > 0.3 {
            tl.counts.clear();
            for (_, l) in anim_rows(&self.doc) {
                tl.counts.push((l.id, l.cel_count(start, total) as i32));
            }
            tl.counts_t = now;
            tl.counts_range = (start, total);
        }

        let x_of = |f: i32| grid.min.x - sx + frame_to_x(f, start, cw);
        let first = x_to_frame(sx, start, cw).max(start);
        let last = (((sx + grid.width()) / cw).ceil() as i32).saturating_add(start).min(total);
        let frame_at = |x: f32| x_to_frame(x - grid.min.x + sx, start, cw).clamp(start, total);

        let mut select: Option<usize> = None;
        let mut toggle_vis: Option<usize> = None;
        let mut goto: Option<i32> = None;
        let mut start_resize: Option<Resize> = None;

        // --- Interacción -------------------------------------------------------------------
        let rz = ui.interact(
            Rect::from_min_max(pos2(track.max.x - 3.0, body.min.y), pos2(track.max.x + 3.0, body.max.y)),
            base.with("resize"),
            Sense::drag(),
        );
        let rz_hot = rz.hovered() || rz.dragged();
        if rz_hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if rz.dragged() {
            tl.track_w = (tl.track_w + rz.drag_delta().x).clamp(120.0, 380.0);
        }

        let rr = ui.interact(ruler, base.with("ruler"), Sense::click_and_drag());
        if let Some(pos) = rr.interact_pointer_pos() {
            goto = Some(frame_at(pos.x));
        }

        let gr = ui.interact(rows_rect, base.with("grid"), Sense::click_and_drag());
        if let Some(pos) = gr.interact_pointer_pos() {
            goto = Some(frame_at(pos.x));
            if gr.clicked() || gr.drag_started() || gr.secondary_clicked() {
                let r = ((pos.y - rows_rect.min.y + sy) / ROW_H).floor();
                if r >= 0.0 {
                    select = anim_rows(&self.doc).nth(r as usize).map(|(i, _)| i);
                    if gr.secondary_clicked() {
                        tl.ctx = select.map(|i| (i, frame_at(pos.x)));
                    }
                }
            }
        }

        // Longitud en vivo del tramo que se está redimensionando.
        if let Some(rs) = tl.resize.as_mut() {
            if let (Some(p), Some(layer)) = (ui.input(|i| i.pointer.latest_pos()), self.doc.layers.get(rs.idx)) {
                // Si el tramo empieza en pre-roll oculto, no se acorta hasta desaparecer.
                let min_len = start.saturating_sub(rs.start).saturating_add(1).max(1);
                let mut len = (((p.x - x_of(rs.start)) / cw).round() as i32).max(min_len);
                if let Some(n) = layer.spans(rs.start, total).iter().find(|s| s.start > rs.start) {
                    len = len.min(n.start - rs.start);
                }
                rs.len = len.min(total + 1 - rs.start).max(1);
            }
        }

        // --- Columna de pistas ---------------------------------------------------------------
        painter.rect_filled(track, 0.0, pal::BG_DOCK());
        {
            let tp = painter.with_clip_rect(track_rows);
            if n_rows == 0 {
                tp.text(
                    pos2(track_rows.center().x, track_rows.min.y + 24.0),
                    Align2::CENTER_CENTER,
                    "Crea una capa de animación",
                    FontId::proportional(11.0),
                    pal::TEXT_DIM(),
                );
            }
            for (r, (idx, layer)) in anim_rows(&self.doc).enumerate() {
                let y = track_rows.min.y - sy + r as f32 * ROW_H;
                if y + ROW_H < track_rows.min.y {
                    continue;
                }
                if y > track_rows.max.y {
                    break;
                }
                let row = Rect::from_min_size(pos2(track.min.x, y), vec2(track.width(), ROW_H));
                let sel = idx == self.doc.active;
                tp.rect_filled(row, 0.0, if sel { pal::BG_ROW() } else { pal::BG_DOCK() });
                tp.hline(row.x_range(), row.max.y - 0.5, Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.6)));
                if sel {
                    tp.rect_filled(Rect::from_min_size(row.min, vec2(3.0, ROW_H)), 0.0, pal::ACTIVE_BORDER());
                }
                if ui.interact(row.intersect(track_rows), base.with(("row", layer.id)), Sense::click()).clicked() {
                    select = Some(idx);
                }
                let eye = Rect::from_center_size(pos2(row.min.x + 22.0, row.center().y), Vec2::splat(22.0));
                let er = ui.interact(eye.intersect(track_rows), base.with(("eye", layer.id)), Sense::click());
                if er.hovered() {
                    tp.rect_filled(eye, 5.0, pal::BG_HOVER());
                }
                if er.clicked() {
                    toggle_vis = Some(idx);
                }
                let (ic, col) = if layer.visible { (Icon::Eye, pal::TEXT()) } else { (Icon::EyeOff, pal::TEXT_DIM()) };
                theme::paint_icon(&tp, Rect::from_center_size(eye.center(), Vec2::splat(16.0)), ic, col);

                // Insignia "Nc".
                let n = tl.counts.get(r).map_or(0, |c| c.1);
                let bg = tp.layout_no_wrap(format!("{}c", n), FontId::monospace(10.0), pal::TEXT_DIM());
                let bw = bg.size().x + 10.0;
                let badge = Rect::from_center_size(pos2(row.max.x - 8.0 - bw * 0.5, row.center().y), vec2(bw, 16.0));
                tp.rect_filled(badge, 8.0, pal::BG_INPUT());
                tp.galley(badge.center() - bg.size() * 0.5, bg, pal::TEXT_DIM());

                let name_rect = Rect::from_min_max(pos2(row.min.x + 38.0, row.min.y), pos2(badge.min.x - 6.0, row.max.y));
                if name_rect.width() > 4.0 {
                    tp.with_clip_rect(name_rect.intersect(track_rows)).text(
                        pos2(name_rect.min.x, row.center().y),
                        Align2::LEFT_CENTER,
                        &layer.name,
                        FontId::proportional(11.0),
                        if layer.visible { pal::TEXT() } else { pal::TEXT_DIM() },
                    );
                }
            }
        }
        painter.rect_filled(corner, 0.0, pal::BG_SECTION_HEADER());
        painter.text(pos2(corner.min.x + 10.0, corner.center().y), Align2::LEFT_CENTER, "Pistas", FontId::proportional(11.0), pal::TEXT_DIM());
        painter.hline(corner.x_range(), corner.max.y - 0.5, Stroke::new(1.0_f32, pal::BORDER()));

        // --- Rejilla -------------------------------------------------------------------------
        {
            let gp = painter.with_clip_rect(rows_rect);
            gp.rect_filled(rows_rect, 0.0, pal::TIMELINE_GRID());
            let thin = Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.35));
            let strong = Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.7));
            if start < 1 {
                // Pre-roll (frames <= 0) teñido.
                let pre = Rect::from_min_max(pos2(x_of(start), rows_rect.min.y), pos2(x_of(1), rows_rect.max.y));
                gp.rect_filled(pre, 0.0, pal::ACCENT_PURPLE().gamma_multiply(0.10));
            }
            for f in first..=last {
                let x = x_of(f) + cw - 0.5;
                gp.vline(x, rows_rect.y_range(), if f % 5 == 0 { strong } else { thin });
            }
            if (first..=last).contains(&cur) {
                let col = Rect::from_min_size(pos2(x_of(cur), rows_rect.min.y), vec2(cw, rows_rect.height()));
                gp.rect_filled(col, 0.0, pal::SELECTION().gamma_multiply(0.35));
            }
            for (r, (idx, layer)) in anim_rows(&self.doc).enumerate() {
                let y = rows_rect.min.y - sy + r as f32 * ROW_H;
                if y + ROW_H < rows_rect.min.y {
                    continue;
                }
                if y > rows_rect.max.y {
                    break;
                }
                gp.hline(rows_rect.x_range(), y + ROW_H - 0.5, Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.6)));
                let active_row = idx == self.doc.active;
                for span in layer.spans(start, total) {
                    if span.end <= first || span.start > last {
                        continue;
                    }
                    let b = Rect::from_min_max(pos2(x_of(span.start), y), pos2(x_of(span.end), y + ROW_H)).shrink2(vec2(1.0, 4.0));
                    let act = active_row && cur >= span.start && cur < span.end;
                    let (fill, border) = if act { (pal::CEL_ACTIVE(), pal::CEL_ACTIVE_BORDER()) } else { (pal::CEL(), pal::CEL_BORDER()) };
                    gp.rect(b, 3.0, fill, Stroke::new(1.0_f32, border), StrokeKind::Inside);
                    let bp = gp.with_clip_rect(b.shrink(1.0).intersect(rows_rect));
                    let cy = b.center().y;
                    // Marcas de los frames sostenidos.
                    let tick = Stroke::new(1.0_f32, pal::CEL_BORDER().gamma_multiply(0.7));
                    for f in (span.start + 1).max(first)..span.end.min(last + 1) {
                        let x = x_of(f);
                        bp.line_segment([pos2(x, cy - 3.0), pos2(x, cy + 3.0)], tick);
                    }
                    let mut label_end = b.min.x + 4.0;
                    if b.width() >= 14.0 {
                        bp.circle_filled(pos2(b.min.x + 7.0, cy), 3.0, pal::CEL_DOT());
                        label_end = b.min.x + 14.0;
                        if b.width() >= 34.0 {
                            let name = layer.cel(span.cel).map_or("?", |c| c.name.as_str());
                            let g = bp.layout_no_wrap(name.to_string(), FontId::proportional(11.0), if act { pal::TEXT() } else { pal::TEXT_DIM() });
                            label_end += g.size().x;
                            bp.galley(pos2(b.min.x + 14.0, cy - g.size().y * 0.5), g, if act { pal::TEXT() } else { pal::TEXT_DIM() });
                        }
                    }
                    if span.len() > 1 {
                        let (x0, x1) = (label_end + 6.0, b.max.x - 8.0);
                        if x1 > x0 {
                            bp.hline(x0..=x1, cy, Stroke::new(1.0_f32, pal::CEL_DOT().gamma_multiply(0.45)));
                        }
                    }
                    // Borde derecho arrastrable.
                    let ex = x_of(span.end);
                    let hz = Rect::from_min_max(pos2(ex - 6.0, b.min.y), pos2(ex + 1.0, b.max.y)).intersect(rows_rect);
                    if hz.width() > 0.0 && hz.height() > 0.0 && !self.doc.is_stroking() {
                        let h = ui.interact(hz, base.with(("edge", layer.id, span.start)), Sense::drag());
                        let hot = h.hovered() || h.dragged();
                        if hot {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                            gp.vline(ex - 1.5, b.y_range(), Stroke::new(2.0_f32, pal::HIGHLIGHT()));
                        }
                        if h.drag_started() {
                            // Inicio real del tramo (puede estar en pre-roll oculto).
                            let real = layer.span_at(span.start).map_or(span.start, |s| s.start);
                            start_resize = Some(Resize { idx, start: real, len: span.end.saturating_sub(real) });
                        }
                    }
                }
            }
            if let Some(rs) = tl.resize {
                if let Some(r) = anim_rows(&self.doc).position(|(i, _)| i == rs.idx) {
                    let y = rows_rect.min.y - sy + r as f32 * ROW_H;
                    let pr = Rect::from_min_max(pos2(x_of(rs.start), y), pos2(x_of(rs.start + rs.len), y + ROW_H)).shrink2(vec2(1.0, 4.0));
                    gp.rect_stroke(pr, 3.0, Stroke::new(2.0_f32, pal::HIGHLIGHT()), StrokeKind::Inside);
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
            }
            // Indicadores de desplazamiento.
            let ind = pal::TEXT_DIM().gamma_multiply(0.4);
            if max_x > 0.0 {
                let tw = (grid.width() * grid.width() / content_w).max(20.0);
                let tx = grid.min.x + sx / max_x * (grid.width() - tw);
                gp.rect_filled(Rect::from_min_size(pos2(tx, rows_rect.max.y - 4.0), vec2(tw, 3.0)), 1.5, ind);
            }
            if max_y > 0.0 {
                let th = (rows_rect.height() * rows_rect.height() / content_h).max(20.0);
                let ty = rows_rect.min.y + sy / max_y * (rows_rect.height() - th);
                gp.rect_filled(Rect::from_min_size(pos2(rows_rect.max.x - 4.0, ty), vec2(3.0, th)), 1.5, ind);
            }
        }

        // --- Regla ---------------------------------------------------------------------------
        {
            let rp = painter.with_clip_rect(ruler);
            rp.rect_filled(ruler, 0.0, pal::RULER());
            let tick = Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.7));
            for f in first..=last {
                let x = x_of(f);
                rp.vline(x + cw - 0.5, ruler.y_range(), tick);
                let cell = Rect::from_min_size(pos2(x, ruler.min.y), vec2(cw, RULER_H));
                if f == 1 {
                    rp.rect_filled(cell, 0.0, pal::HIGHLIGHT().gamma_multiply(0.15));
                } else if f <= 0 {
                    rp.rect_filled(cell, 0.0, pal::ACCENT_PURPLE().gamma_multiply(if f == 0 { 0.28 } else { 0.14 }));
                }
                if f == 1 || f % 5 == 0 {
                    let col = if f == 1 {
                        pal::HIGHLIGHT()
                    } else if f == 0 {
                        pal::ACCENT_LAVENDER()
                    } else if f % 10 == 0 {
                        pal::TEXT()
                    } else {
                        pal::TEXT_DIM()
                    };
                    rp.text(pos2(x + 3.0, ruler.center().y), Align2::LEFT_CENTER, f.to_string(), FontId::proportional(10.0), col);
                }
            }
            rp.hline(ruler.x_range(), ruler.max.y - 0.5, Stroke::new(1.0_f32, pal::BORDER()));
        }

        // --- Cabezal ---------------------------------------------------------------------------
        let px = x_of(cur) + cw * 0.5;
        if px >= grid.min.x - 6.0 && px <= grid.max.x + 6.0 {
            let pp = painter.with_clip_rect(grid);
            pp.line_segment([pos2(px, ruler.min.y + 8.0), pos2(px, grid.max.y)], Stroke::new(2.0_f32, pal::PLAYHEAD()));
            let t = ruler.min.y;
            pp.add(egui::Shape::convex_polygon(
                vec![pos2(px - 5.0, t + 1.0), pos2(px + 5.0, t + 1.0), pos2(px + 5.0, t + 7.0), pos2(px, t + 12.0), pos2(px - 5.0, t + 7.0)],
                pal::PLAYHEAD(),
                Stroke::NONE,
            ));
        }

        // Separador de la columna de pistas (arrastrable).
        painter.vline(track.max.x - 0.5, body.y_range(), Stroke::new(if rz_hot { 2.0_f32 } else { 1.0 }, if rz_hot { pal::ACCENT_PURPLE() } else { pal::BORDER() }));

        // --- Acciones diferidas ----------------------------------------------------------------
        if let Some(idx) = select {
            if idx < self.doc.layers.len() && idx != self.doc.active {
                self.doc.active = idx;
                self.doc.mark_all_dirty();
            }
        }
        if let Some(i) = toggle_vis {
            if let Some(l) = self.doc.layers.get_mut(i) {
                l.visible = !l.visible;
                self.doc.mark_all_dirty();
            }
        }
        if let Some(f) = goto {
            self.set_frame(f);
        }
        if start_resize.is_some() {
            tl.resize = start_resize;
        }
        if let Some(rs) = tl.resize {
            if !ui.input(|i| i.pointer.primary_down()) {
                tl.resize = None;
                if rs.idx < self.doc.layers.len() && !self.doc.is_stroking() {
                    self.doc.active = rs.idx;
                    let cur_len = self.doc.layers[rs.idx].span_at(rs.start).map_or(rs.len, |s| s.len());
                    if rs.len != cur_len {
                        if let Err(m) = self.doc.anim_set_duration(rs.start, rs.len) {
                            self.status_msg = m.to_string();
                        }
                    }
                }
            }
        }
        if let Some((idx, frame)) = tl.ctx {
            gr.context_menu(|ui| self.timeline_menu(ui, idx, frame, total));
        }
    }

    fn timeline_menu(&mut self, ui: &mut egui::Ui, idx: usize, frame: i32, total: i32) {
        if self.doc.is_stroking() {
            ui.close_menu();
            return;
        }
        let Some(layer) = self.doc.layers.get(idx) else { return };
        let span = layer.spans(self.start_frame, total).into_iter().find(|s| frame >= s.start && frame < s.end);
        // Los cambios de duración usan el inicio real (el tramo puede empezar en pre-roll oculto).
        let real_start = span.map(|s| layer.span_at(s.start).map_or(s.start, |r| r.start));
        let cels = layer.cel_list();
        let has_clip = self.doc.has_cel_clipboard();
        let mut act: Option<Act> = None;
        if ui.button("Nuevo cel de animación").clicked() {
            act = Some(Act::New);
        }
        if ui.add_enabled(span.is_some(), egui::Button::new("Quitar cel")).clicked() {
            act = Some(Act::Clear);
        }
        if ui.add_enabled(span.is_some(), egui::Button::new("Copiar cel")).clicked() {
            act = Some(Act::Copy);
        }
        if ui.add_enabled(has_clip, egui::Button::new("Pegar cel")).clicked() {
            act = Some(Act::Paste);
        }
        if ui.add_enabled(span.is_some(), egui::Button::new("Duplicar cel")).clicked() {
            act = Some(Act::Dup);
        }
        ui.separator();
        ui.add_enabled_ui(!cels.is_empty(), |ui| {
            ui.menu_button("Asignar cel", |ui| {
                for (id, name, _) in &cels {
                    if ui.button(name).clicked() {
                        act = Some(Act::Assign(*id));
                    }
                }
            });
        });
        ui.separator();
        ui.add_enabled_ui(span.is_some(), |ui| {
            ui.menu_button("Duración", |ui| {
                if ui.button("+1 frame").clicked() {
                    act = Some(Act::DurDelta(1));
                }
                if ui.button("−1 frame").clicked() {
                    act = Some(Act::DurDelta(-1));
                }
                for n in [2, 3, 4, 6, 8] {
                    if ui.button(format!("{} frames", n)).clicked() {
                        act = Some(Act::Dur(n));
                    }
                }
            });
        });
        ui.separator();
        let del = span.map(|s| s.cel);
        if ui
            .add_enabled(del.is_some(), egui::Button::new(egui::RichText::new("Eliminar cel de la carpeta").color(pal::DANGER())))
            .clicked()
        {
            if let Some(c) = del {
                act = Some(Act::Delete(c));
            }
        }

        let Some(act) = act else { return };
        ui.close_menu();
        self.doc.active = idx;
        let res = match act {
            Act::New => self.doc.anim_new_cel(frame),
            Act::Clear => self.doc.anim_clear_span(frame),
            Act::Copy => self.doc.anim_copy(frame),
            Act::Paste => self.doc.anim_paste(frame),
            Act::Dup => match span {
                Some(s) => self.doc.anim_copy(frame).and_then(|_| self.doc.anim_paste(s.end)),
                None => Ok(()),
            },
            Act::Assign(id) => self.doc.anim_expose(frame, id),
            Act::Dur(n) => real_start.map_or(Ok(()), |a| self.doc.anim_set_duration(a, n)),
            Act::DurDelta(d) => span.zip(real_start).map_or(Ok(()), |(s, a)| {
                self.doc.anim_set_duration(a, s.end.saturating_sub(a).saturating_add(d).max(1))
            }),
            Act::Delete(c) => self.doc.anim_delete_cel(c),
        };
        if let Err(m) = res {
            self.status_msg = m.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_x_conversion_with_preroll() {
        let cw = 24.0;
        for start in [1, 0, -3, MIN_START_FRAME] {
            assert_eq!(frame_to_x(start, start, cw), 0.0);
            for f in [start, -2, 0, 1, 7, 100] {
                if f < start {
                    continue;
                }
                let x = frame_to_x(f, start, cw);
                assert_eq!(x_to_frame(x, start, cw), f);
                assert_eq!(x_to_frame(x + cw - 0.5, start, cw), f);
            }
        }
        assert_eq!(frame_to_x(1, -3, cw), 96.0);
        assert_eq!(x_to_frame(-1.0, -3, cw), -4);
    }
}
