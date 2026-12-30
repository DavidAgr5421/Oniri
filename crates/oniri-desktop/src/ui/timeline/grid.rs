//! Cuerpo de la línea de tiempo: columna de pistas, regla, rejilla de cels y cabezal.
use super::select::{hit_test, Geom, Gesture, CEL_H, ROW_H};
use super::{
    block_end, boundary_at, clamp_scroll, drag_range, extent_end, frame_to_x, scroll_to_frame, visible_frames, x_to_frame, zoom_scroll,
    Handle, OnionDrag, RangeDrag, TimelineUi,
};
use crate::document::{bracket_count, Ranges, MAX_FRAME, MAX_ONION, MIN_START_FRAME};
use crate::ui::prelude::*;
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Rect, Sense, Stroke, StrokeKind, Vec2};

pub(super) const RULER_H: f32 = 28.0;
/// Tiradores del rango: franja inferior de la regla, por fuera del rango (nunca se solapan).
pub(super) const HANDLE_W: f32 = 8.0;
const HANDLE_H: f32 = 13.0;

/// Corchetes del papel cebolla: franja superior de la regla (los del rango usan la inferior).
const BRACKET_H: f32 = 13.0;

fn bracket_rect(ruler: Rect, next: bool, edge: f32) -> Rect {
    let x = if next { edge } else { edge - HANDLE_W };
    Rect::from_min_size(pos2(x, ruler.min.y), vec2(HANDLE_W, BRACKET_H))
}

/// Corchete `[` (anterior) o `]` (siguiente) pegado al borde de los frames con papel cebolla.
fn paint_bracket(p: &Painter, r: Rect, next: bool, col: Color32) {
    let (bar, dir) = if next { (r.min.x + 1.0, 1.0) } else { (r.max.x - 1.0, -1.0) };
    let st = Stroke::new(2.0_f32, col);
    p.vline(bar, r.y_range(), st);
    // Remates hacia fuera, como un corchete que abraza los frames.
    for y in [r.min.y + 1.0, r.max.y - 1.0] {
        p.hline(bar.min(bar + dir * 5.0)..=bar.max(bar + dir * 5.0), y, st);
    }
}

fn handle_rect(ruler: Rect, handle: Handle, edge: f32) -> Rect {
    let x = match handle {
        Handle::Start => edge - HANDLE_W,
        Handle::End => edge,
    };
    Rect::from_min_size(pos2(x, ruler.max.y - HANDLE_H), vec2(HANDLE_W, HANDLE_H))
}

/// Atenúa lo que queda fuera del rango de reproducción (`x0..x1`) sin ocultarlo.
fn dim_outside(p: &Painter, area: Rect, x0: f32, x1: f32) {
    let shade = Color32::from_black_alpha(70);
    for (a, b) in [(area.min.x, x0.min(area.max.x)), (x1.max(area.min.x), area.max.x)] {
        if b > a {
            p.rect_filled(Rect::from_min_max(pos2(a, area.min.y), pos2(b, area.max.y)), 0.0, shade);
        }
    }
}

/// Tirador en forma de bandera: barra junto al límite y punta hacia fuera del rango.
fn paint_handle(p: &Painter, r: Rect, handle: Handle, col: Color32) {
    let (edge, tip, dir) = match handle {
        Handle::Start => (r.max.x, r.min.x, -1.0),
        Handle::End => (r.min.x, r.max.x, 1.0),
    };
    p.add(egui::Shape::convex_polygon(
        vec![pos2(edge, r.min.y), pos2(tip, r.center().y), pos2(edge, r.max.y)],
        col,
        Stroke::NONE,
    ));
    p.vline(edge + dir, r.y_range(), Stroke::new(2.0_f32, col));
}

/// Capas animadas (no papel) de arriba abajo: (índice en `doc.layers`, capa).
fn anim_rows(doc: &Document) -> impl Iterator<Item = (usize, &crate::document::Layer)> + '_ {
    doc.anim_tracks().into_iter().map(move |i| (i, &doc.layers[i]))
}

impl OniriApp {
    pub(super) fn timeline_body(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi) {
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
        let range = self.frame_range();
        let export = self.doc.ranges().export;
        let cur = self.doc.frame;
        let mut ext_end = extent_end(range, self.doc.export_range(), self.doc.last_key_frame(), cur);

        // La selección no sobrevive a sus capas; un gesto interrumpido (panel oculto) se descarta.
        let pass = ui.ctx().cumulative_pass_nr();
        if tl.seen_pass.is_some_and(|p| pass.saturating_sub(p) > 1) {
            tl.gesture = Gesture::Idle;
        }
        tl.seen_pass = Some(pass);
        if ui.rect_contains_pointer(body) {
            tl.hover_pass = Some(pass);
        }
        tl.revalidate(&self.doc);
        let tracks = self.doc.anim_tracks();

        let track = Rect::from_min_max(body.min, pos2(body.min.x + tl.track_w, body.max.y));
        let grid = Rect::from_min_max(pos2(track.max.x, body.min.y), body.max);
        let corner = Rect::from_min_size(track.min, vec2(track.width(), RULER_H));
        let ruler = Rect::from_min_size(grid.min, vec2(grid.width(), RULER_H));
        let track_rows = Rect::from_min_max(pos2(track.min.x, track.min.y + RULER_H), track.max);
        let rows_rect = Rect::from_min_max(pos2(grid.min.x, grid.min.y + RULER_H), grid.max);

        let n_rows = tracks.len();
        // Arrastrando se puede seguir avanzando más allá de la extensión actual.
        if tl.gesture.dragging() || tl.kgesture.dragging() {
            ext_end = ext_end.max(x_to_frame(tl.scroll_x + grid.width(), cw).saturating_add(super::EXTENT_PAD)).min(MAX_FRAME);
        }
        let content_w = frame_to_x(ext_end.saturating_add(1), cw) + 40.0;
        let content_h = n_rows as f32 * ROW_H;
        let max_x = (content_w - grid.width()).max(0.0);
        let max_y = (content_h - rows_rect.height()).max(0.0);

        if tl.last_cw != cw {
            tl.scroll_x = zoom_scroll(tl.scroll_x, tl.last_cw, cw);
            tl.last_cw = cw;
        }
        if tl.home {
            tl.scroll_x = scroll_to_frame(range.start, cw);
            tl.home = false;
        }
        let previous_x = tl.scroll_x;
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
        // Auto-scroll: mantener el cabezal visible durante la reproducción, y traerlo a la vista si
        // saltó fuera de ella (botones o atajos).
        let x0 = frame_to_x(cur, cw);
        let (left, right) = (tl.scroll_x, tl.scroll_x + grid.width());
        let jumped = tl.last_frame.is_some_and(|f| f != cur) && !ui.input(|i| i.pointer.any_down());
        if (self.is_playing && (x0 < left || x0 + cw > right)) || (jumped && (x0 + cw <= left || x0 >= right)) {
            tl.scroll_x = scroll_to_frame(cur, cw);
        }
        tl.last_frame = Some(cur);
        // Al arrastrar contra un borde (rango, frames o duración), la vista avanza sola.
        let dragging = tl.gesture.dragging() || tl.kgesture.dragging();
        if (tl.range_drag.is_some() || tl.onion_drag.is_some() || dragging) && ui.input(|i| i.pointer.primary_down()) {
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                let margin = if dragging { 14.0 } else { 6.0 };
                let step = |v: f32, lo: f32, hi: f32| if v < lo + margin { -1.0 } else if v > hi - margin { 1.0 } else { 0.0 };
                let dx = step(p.x, track.max.x, grid.max.x);
                let dy = if matches!(tl.gesture, Gesture::Move(_) | Gesture::Box { .. }) && max_y > 0.0 {
                    step(p.y, rows_rect.min.y, rows_rect.max.y)
                } else {
                    0.0
                };
                if dx != 0.0 || dy != 0.0 {
                    tl.scroll_x += dx * cw * 0.5;
                    tl.scroll_y += dy * ROW_H * 0.25;
                    ui.ctx().request_repaint();
                }
            }
        }
        tl.scroll_x = clamp_scroll(tl.scroll_x, previous_x, max_x);
        tl.scroll_y = tl.scroll_y.clamp(0.0, max_y);
        let (sx, sy) = (tl.scroll_x, tl.scroll_y);

        // Caché del contador de cels por capa.
        let now = ui.input(|i| i.time);
        if tl.counts.len() != n_rows || now - tl.counts_t > 0.3 {
            tl.counts.clear();
            for (_, l) in anim_rows(&self.doc) {
                tl.counts.push((l.id, l.cel_count(i32::MIN, i32::MAX - 1) as i32));
            }
            tl.counts_t = now;
        }

        let x_of = |f: i32| grid.min.x - sx + frame_to_x(f, cw);
        let (first, last) = visible_frames(sx, grid.width(), cw);
        let frame_at = |x: f32| x_to_frame(x - grid.min.x + sx, cw).clamp(MIN_START_FRAME, MAX_FRAME);
        let (range_x0, range_x1) = (x_of(range.start), x_of(range.end.saturating_add(1)));

        let mut select: Option<usize> = None;
        let mut toggle_vis: Option<usize> = None;
        let mut toggle_onion: Option<(usize, bool, bool)> = None;
        let mut goto: Option<i32> = None;
        let mut add_key: Option<u32> = None;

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

        // Tiradores del rango (registrados después de la regla: tienen prioridad sobre ella).
        let mut hot_handle: Option<Handle> = tl.range_drag.map(|d| d.handle);
        for (handle, edge) in [(Handle::Start, range_x0), (Handle::End, range_x1)] {
            let r = handle_rect(ruler, handle, edge).intersect(ruler);
            if r.width() <= 0.0 {
                continue;
            }
            let (id, tip) = match handle {
                Handle::Start => ("range_start", format!("Inicio de reproducción: {} (arrastra)", range.start)),
                Handle::End => ("range_end", format!("Fin de reproducción: {} (arrastra)", range.end)),
            };
            let h = ui.interact(r, base.with(id), Sense::drag());
            if h.hovered() {
                hot_handle = Some(handle);
            }
            if h.drag_started() {
                if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                    tl.range_drag = Some(RangeDrag { handle, offset: p.x - edge });
                }
            }
            if tl.range_drag.is_none() {
                h.on_hover_text(tip);
            }
        }
        if hot_handle.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }

        // Corchetes del papel cebolla: siguen al cabezal y se ajustan a los inicios de dibujo de
        // la pista de referencia. Van arriba del todo (no tocan los tiradores del rango).
        let (cnt_prev, cnt_next) = (self.doc.onion.prev_count, self.doc.onion.next_count);
        let mut prev_edge = x_of(cur);
        let mut next_edge = x_of(cur.saturating_add(1));
        let mut hot_bracket: Option<bool> = tl.onion_drag.map(|d| d.next);
        let (prev_starts, next_starts) = if self.doc.onion.enabled { self.doc.onion_bracket_starts() } else { (Vec::new(), Vec::new()) };
        if self.doc.onion.enabled {
            prev_edge = match cnt_prev.min(prev_starts.len() as u8) {
                0 => x_of(cur),
                n => x_of(prev_starts[n as usize - 1]),
            };
            next_edge = match cnt_next.min(next_starts.len() as u8) {
                0 => x_of(cur.saturating_add(1)),
                n => x_of(next_starts[n as usize - 1].saturating_add(1)),
            };
            for (next, edge) in [(false, prev_edge), (true, next_edge)] {
                let r = bracket_rect(ruler, next, edge).intersect(ruler);
                if r.width() <= 0.0 {
                    continue;
                }
                let id = if next { "onion_next" } else { "onion_prev" };
                let h = ui.interact(r, base.with(id), Sense::drag());
                if h.hovered() {
                    hot_bracket = Some(next);
                }
                if h.drag_started() {
                    if let Some(p) = ui.input(|i| i.pointer.press_origin()) {
                        let boundary = boundary_at(edge - grid.min.x + sx, cw);
                        let (starts, frame) = if next { (&next_starts, boundary.saturating_sub(1)) } else { (&prev_starts, boundary) };
                        let n0 = bracket_count(starts, frame, next).min(MAX_ONION);
                        tl.onion_drag = Some(OnionDrag { next, offset: p.x - edge, n0, moved: false });
                    }
                }
                if tl.onion_drag.is_none() {
                    let (n, what) = if next { (cnt_next, "siguientes") } else { (cnt_prev, "anteriores") };
                    h.on_hover_text(format!("Papel cebolla: {n} {what} (arrastra; Ctrl = ambos lados)"));
                }
            }
        }
        if hot_bracket.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }

        let gr = ui.interact(rows_rect, base.with("grid"), Sense::click_and_drag());
        let geom = Geom { rows: rows_rect, sx, sy, cw, playback_end: range.end };
        let input = self.grid_input(ui, tl, &geom, &gr);
        select = input.select.or(select);
        goto = input.goto.or(goto);
        // Lo que la rejilla cambie de cabezal o capa no invalida su propia selección.
        let from_grid = input.select.is_some() || input.goto.is_some();
        if let Some(context) = input.context {
            tl.ctx = context;
        }
        if let Some(ec) = input.empty_context {
            tl.empty_ctx = ec;
        }
        let hover = match tl.gesture {
            Gesture::Idle if !self.doc.is_stroking() => gr.hover_pos().and_then(|p| hit_test(&self.doc, &geom, p)),
            _ => None,
        };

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
                } else if let Some(tag) = layer.color_tag {
                    tp.rect_filled(Rect::from_min_size(row.min, vec2(3.0, ROW_H)), 0.0, Color32::from_rgb(tag[0], tag[1], tag[2]));
                }
                if ui.interact(row.intersect(track_rows), base.with(("row", layer.id)), Sense::click()).clicked() {
                    select = Some(idx);
                }
                if self.key_head(ui, &tp, track_rows, row, layer, base.with(("addkey", layer.id))) {
                    add_key = Some(layer.id);
                }
                // Los controles de la pista van centrados en la franja de cels (debajo, la de claves).
                let cy = row.min.y + CEL_H * 0.5;
                let eye = Rect::from_center_size(pos2(row.min.x + 22.0, cy), Vec2::splat(22.0));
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
                let badge = Rect::from_center_size(pos2(row.max.x - 8.0 - bw * 0.5, cy), vec2(bw, 16.0));
                tp.rect_filled(badge, 8.0, pal::BG_INPUT());
                tp.galley(badge.center() - bg.size() * 0.5, bg, pal::TEXT_DIM());

                // Papel cebolla de la pista (Alt+clic = solo esta).
                let onion_btn = Rect::from_center_size(pos2(badge.min.x - 16.0, cy), Vec2::splat(20.0));
                if onion_btn.min.x > row.min.x + 60.0 {
                    let orr = ui.interact(onion_btn.intersect(track_rows), base.with(("onion", layer.id)), Sense::click());
                    if orr.hovered() {
                        tp.rect_filled(onion_btn, 5.0, pal::BG_HOVER());
                    }
                    if orr.clicked() {
                        toggle_onion = Some((idx, !layer.onion, ui.input(|i| i.modifiers.alt)));
                    }
                    orr.on_hover_text("Papel cebolla de esta pista (Alt+clic: solo esta)");
                    let col = if layer.onion { pal::HIGHLIGHT() } else { pal::TEXT_DIM().gamma_multiply(0.6) };
                    theme::paint_icon(&tp, Rect::from_center_size(onion_btn.center(), Vec2::splat(14.0)), Icon::Onion, col);
                }

                let name_rect = Rect::from_min_max(pos2(row.min.x + 38.0, row.min.y), pos2(if onion_btn.min.x > row.min.x + 60.0 { onion_btn.min.x } else { badge.min.x } - 6.0, row.min.y + CEL_H));
                if name_rect.width() > 4.0 {
                    let prefix_x = if layer.vector && name_rect.width() > 36.0 {
                        let vb = Rect::from_center_size(pos2(name_rect.min.x + 6.0, cy), vec2(12.0, 12.0));
                        tp.rect_filled(vb, 2.0, Color32::from_rgb(38, 130, 148));
                        tp.text(vb.center(), Align2::CENTER_CENTER, "V", FontId::monospace(8.0), Color32::WHITE);
                        16.0
                    } else {
                        0.0
                    };
                    tp.with_clip_rect(name_rect.intersect(track_rows)).text(
                        pos2(name_rect.min.x + prefix_x, cy),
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
            if first < 1 {
                // Pre-roll (frames <= 0) teñido.
                let pre = Rect::from_min_max(pos2(x_of(first), rows_rect.min.y), pos2(x_of(1), rows_rect.max.y));
                gp.rect_filled(pre, 0.0, pal::ACCENT_PURPLE().gamma_multiply(0.10));
            }
            for f in first..=last {
                // Sombreado sutil de compás cada 4 fotogramas para lectura rítmica rápida.
                if f > 0 && ((f - 1) / 4) % 2 == 1 {
                    let stripe = Rect::from_min_size(pos2(x_of(f), rows_rect.min.y), vec2(cw, rows_rect.height()));
                    gp.rect_filled(stripe, 0.0, Color32::from_white_alpha(4));
                }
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
                for span in layer.spans_in(first, last) {
                    let end = block_end(span, range.end);
                    let b = Rect::from_min_max(pos2(x_of(span.start), y), pos2(x_of(end), y + CEL_H)).shrink2(vec2(1.0, 4.0));
                    let act = active_row && cur >= span.start && cur < span.end;
                    if span.end == i32::MAX {
                        // Tramo abierto: el cel se sigue viendo más allá del bloque.
                        let tail = Rect::from_min_max(pos2(x_of(end), b.min.y), pos2(rows_rect.max.x, b.max.y));
                        if tail.width() > 0.0 {
                            gp.rect_filled(tail, 0.0, pal::CEL().gamma_multiply(0.75));
                            let line = Stroke::new(1.0_f32, pal::CEL_BORDER().gamma_multiply(0.7));
                            for y in [tail.min.y + 0.5, tail.max.y - 0.5] {
                                gp.hline(tail.x_range(), y, line);
                            }
                        }
                    }
                    let (fill, border) = if act { (pal::CEL_ACTIVE(), pal::CEL_ACTIVE_BORDER()) } else { (pal::CEL(), pal::CEL_BORDER()) };
                    gp.rect(b, 3.0, fill, Stroke::new(1.0_f32, border), StrokeKind::Inside);
                    if act {
                        // Reflejo superior fino en el cel activo.
                        gp.hline((b.left() + 2.0)..=(b.right() - 2.0), b.top() + 1.0, Stroke::new(1.0_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.55)));
                    }
                    let bp = gp.with_clip_rect(b.shrink(1.0).intersect(rows_rect));
                    let cy = b.center().y;
                    // Marcas de los frames sostenidos.
                    let tick = Stroke::new(1.0_f32, pal::CEL_BORDER().gamma_multiply(0.7));
                    for f in (span.start + 1).max(first)..end.min(last + 1) {
                        let x = x_of(f);
                        bp.line_segment([pos2(x, cy - 3.0), pos2(x, cy + 3.0)], tick);
                    }
                    let mut label_end = b.min.x + 4.0;
                    if b.width() >= 14.0 {
                        // Indicador de cel: punto relleno si tiene contenido, aro hueco si está vacío.
                        let has_content = layer.cel(span.cel).is_some_and(|c| {
                            c.vector().is_some_and(|v| !v.strokes.is_empty()) || !c.is_empty()
                        });
                        if has_content {
                            bp.circle_filled(pos2(b.min.x + 7.0, cy), 3.0, pal::CEL_DOT());
                        } else {
                            bp.circle_stroke(pos2(b.min.x + 7.0, cy), 2.8, Stroke::new(1.2_f32, pal::CEL_DOT()));
                        }
                        label_end = b.min.x + 14.0;
                        if b.width() >= 34.0 {
                            let name = layer.cel(span.cel).map_or("?", |c| c.name.as_str());
                            let g = bp.layout_no_wrap(name.to_string(), FontId::proportional(11.0), if act { pal::TEXT() } else { pal::TEXT_DIM() });
                            label_end += g.size().x;
                            bp.galley(pos2(b.min.x + 14.0, cy - g.size().y * 0.5), g, if act { pal::TEXT() } else { pal::TEXT_DIM() });
                        }
                    }
                    if end - span.start > 1 {
                        let (x0, x1) = (label_end + 6.0, b.max.x - 8.0);
                        if x1 > x0 {
                            let tween_col = layer.vector_tween.get(&span.start).map(|e| {
                                let c = e.color();
                                Color32::from_rgb(c[0], c[1], c[2])
                            });
                            if let Some(tc) = tween_col {
                                bp.hline(x0..=x1, cy, Stroke::new(2.2_f32, tc));
                            } else {
                                bp.hline(x0..=x1, cy, Stroke::new(1.0_f32, pal::CEL_DOT().gamma_multiply(0.45)));
                            }
                        }
                    }
                }
                self.paint_key_lane(&gp, tl, &geom, r, layer, first, last);
            }
            dim_outside(&gp, rows_rect, range_x0, range_x1);
            let bound = Stroke::new(1.0_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.6));
            gp.vline(range_x0, rows_rect.y_range(), bound);
            gp.vline(range_x1, rows_rect.y_range(), bound);
            self.paint_gestures(ui, &gp, tl, &geom, hover);
            self.paint_key_readout(ui, tl);
            // Indicadores de desplazamiento.
            let ind = pal::TEXT_DIM().gamma_multiply(0.4);
            if max_x > 0.0 {
                let tw = (grid.width() * grid.width() / content_w).max(20.0);
                let tx = grid.min.x + (sx / max_x).min(1.0) * (grid.width() - tw);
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
                    // `f % 5` también vale 0 en los negativos múltiplos de 5.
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
            dim_outside(&rp, ruler, range_x0, range_x1);
            rp.hline(ruler.x_range(), ruler.max.y - 0.5, Stroke::new(1.0_f32, pal::BORDER()));
            if let Some(e) = export {
                // Rango de exportación propio: línea al pie de la regla.
                let (a, b) = (x_of(e.start), x_of(e.end.saturating_add(1)));
                rp.hline(a..=b, ruler.max.y - 1.5, Stroke::new(2.0_f32, pal::HIGHLIGHT()));
            }
            for (handle, edge) in [(Handle::Start, range_x0), (Handle::End, range_x1)] {
                let col = if hot_handle == Some(handle) { pal::HIGHLIGHT() } else { pal::ACCENT_LAVENDER() };
                paint_handle(&rp, handle_rect(ruler, handle, edge), handle, col);
            }
            if self.doc.onion.enabled {
                for (next, edge) in [(false, prev_edge), (true, next_edge)] {
                    let col = if hot_bracket == Some(next) { pal::HIGHLIGHT() } else if next { Color32::from_rgb(129, 170, 240) } else { Color32::from_rgb(236, 132, 170) };
                    paint_bracket(&rp, bracket_rect(ruler, next, edge), next, col);
                }
            }
        }

        // --- Cabezal ---------------------------------------------------------------------------
        let px = x_of(cur) + cw * 0.5;
        if px >= grid.min.x - 6.0 && px <= grid.max.x + 6.0 {
            let pp = painter.with_clip_rect(grid);
            pp.line_segment([pos2(px, ruler.min.y + 8.0), pos2(px, grid.max.y)], Stroke::new(2.0_f32, pal::PLAYHEAD()));
            let t = ruler.min.y;
            pp.add(egui::Shape::convex_polygon(
                vec![pos2(px - 6.0, t + 1.0), pos2(px + 6.0, t + 1.0), pos2(px + 6.0, t + 8.0), pos2(px, t + 14.0), pos2(px - 6.0, t + 8.0)],
                pal::PLAYHEAD(),
                Stroke::new(1.0_f32, pal::BG_DEEP().gamma_multiply(0.75)),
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
        if let Some((i, on, solo)) = toggle_onion {
            self.doc.set_layer_onion(i, on, solo);
        }
        if let Some(f) = goto {
            self.set_frame(f);
        }
        if let Some(id) = add_key {
            self.add_motion_key_in(tl, id);
        }
        if !self.doc.onion.enabled {
            tl.onion_drag = None; // se apagó a mitad del arrastre
        }
        if let Some(mut d) = tl.onion_drag {
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                let boundary = boundary_at(p.x - d.offset - grid.min.x + sx, cw);
                let (starts, frame) = if d.next { (&next_starts, boundary.saturating_sub(1)) } else { (&prev_starts, boundary) };
                let n = bracket_count(starts, frame, d.next).min(MAX_ONION);
                // Pulsar no cambia nada: la cuenta configurada puede superar los dibujos que hay.
                d.moved |= n != d.n0;
                tl.onion_drag = Some(d);
                if d.moved {
                    let both = ui.input(|i| i.modifiers.command);
                    let mut o = self.doc.onion;
                    if both {
                        (o.prev_count, o.next_count) = (n, n);
                    } else if d.next {
                        o.next_count = n;
                    } else {
                        o.prev_count = n;
                    }
                    if o != self.doc.onion {
                        self.doc.onion = o;
                        self.doc.mark_all_dirty();
                    }
                }
                ui.ctx().request_repaint();
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                tl.onion_drag = None;
                if d.moved {
                    self.save_anim_prefs();
                }
            }
        }
        if let Some(d) = tl.range_drag {
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                let boundary = boundary_at(p.x - d.offset - grid.min.x + sx, cw);
                let ranges = self.doc.ranges();
                self.doc.edit_ranges(Ranges { playback: drag_range(ranges.playback, d.handle, boundary), ..ranges });
                ui.ctx().request_repaint();
            }
            if !ui.input(|i| i.pointer.primary_down()) {
                tl.range_drag = None;
                self.doc.end_range_edit();
            }
        }
        if from_grid {
            tl.remember(&self.doc);
        } else {
            tl.revalidate(&self.doc);
        }
        if let Some((layer, frame)) = tl.key_ctx {
            gr.context_menu(|ui| self.key_menu(ui, tl, layer, frame));
        } else if let Some((idx, frame)) = tl.ctx {
            gr.context_menu(|ui| self.timeline_menu(ui, tl, idx, frame));
        } else if let Some(frame) = tl.empty_ctx {
            gr.context_menu(|ui| self.empty_timeline_menu(ui, tl, frame));
        }
    }
}
