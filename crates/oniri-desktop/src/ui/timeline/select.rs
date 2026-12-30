//! Gestos de la rejilla: selección de frames, arrastre (mover / copiar / insertar) y
//! redimensionado de tramos por cualquiera de sus dos bordes.
//!
//! * Clic: selecciona el tramo (o el frame vacío) y lleva ahí el cabezal. Mayús extiende desde el
//!   último punto, Ctrl añade o quita. Arrastrar desde un hueco selecciona un recuadro.
//! * Arrastrar un tramo seleccionado lo mueve; al soltar, Alt copia y Ctrl inserta.
//! * Arrastrar un borde cambia la duración; con Ctrl se desplaza lo posterior. Esc cancela.
use super::{block_end, boundary_at, frame_to_x, x_to_frame, TimelineUi};
use crate::document::{resize_target, DropMode, Edge, FrameSel, MAX_FRAME, MIN_START_FRAME, OPEN};
use crate::ui::prelude::*;
use egui::{pos2, vec2, Color32, FontId, Modifiers, Painter, Pos2, Rect, Stroke, StrokeKind};

/// Alto de la franja de cels de una pista.
pub(super) const CEL_H: f32 = 38.0;
/// Alto de la fila de claves de movimiento, bajo la franja de cels.
pub(super) const KEY_H: f32 = 14.0;
pub(super) const ROW_H: f32 = CEL_H + KEY_H;
/// Distancia (px) a partir de la cual una pulsación pasa a ser un arrastre.
pub(super) const DRAG_PX: f32 = 3.0;
pub(super) const COPY_COL: Color32 = Color32::from_rgb(110, 205, 140);

/// Colocación de la rejilla en este fotograma.
#[derive(Clone, Copy)]
pub(super) struct Geom {
    pub rows: Rect,
    pub sx: f32,
    pub sy: f32,
    pub cw: f32,
    pub playback_end: i32,
}

impl Geom {
    pub fn x_of(&self, f: i32) -> f32 {
        self.rows.min.x - self.sx + frame_to_x(f, self.cw)
    }

    pub fn frame_at(&self, x: f32) -> i32 {
        x_to_frame(x - self.rows.min.x + self.sx, self.cw).clamp(MIN_START_FRAME, MAX_FRAME)
    }

    fn boundary_at(&self, x: f32) -> i32 {
        boundary_at(x - self.rows.min.x + self.sx, self.cw).clamp(MIN_START_FRAME, MAX_FRAME + 1)
    }

    /// Fila bajo `y` (puede quedar fuera de las pistas).
    pub fn row_at(&self, y: f32) -> i32 {
        ((y - self.rows.min.y + self.sy) / ROW_H).floor() as i32
    }

    pub fn row_y(&self, row: usize) -> f32 {
        self.rows.min.y - self.sy + row as f32 * ROW_H
    }

    fn block(&self, row: usize, a: i32, b: i32) -> Rect {
        let y = self.row_y(row);
        Rect::from_min_max(pos2(self.x_of(a), y), pos2(self.x_of(b), y + CEL_H)).shrink2(vec2(1.0, 4.0))
    }
}

/// Lo que hay bajo el puntero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hit {
    pub row: usize,
    /// Índice y id de la capa de la fila.
    pub idx: usize,
    pub layer: u32,
    pub frame: i32,
    /// Tramo bajo el puntero (inicio, fin).
    pub span: Option<(i32, i32)>,
    pub edge: Option<Edge>,
}

impl Hit {
    fn interval(&self) -> (i32, i32) {
        self.span.unwrap_or((self.frame, self.frame + 1))
    }
}

pub(super) fn hit_test(doc: &Document, g: &Geom, p: Pos2) -> Option<Hit> {
    let row = usize::try_from(g.row_at(p.y)).ok()?;
    // La fila de claves (bajo los cels) no es de los cels.
    if p.y - g.row_y(row) >= CEL_H {
        return None;
    }
    let idx = *doc.anim_tracks().get(row)?;
    let layer = &doc.layers[idx];
    let frame = g.frame_at(p.x);
    let span = layer.span_at(frame);
    let edge = span.and_then(|s| {
        let end = block_end(s, g.playback_end);
        let width = g.x_of(end) - g.x_of(s.start);
        let zone = (width * 0.28).clamp(2.0, 6.0);
        let ex = g.x_of(end);
        if p.x >= ex - zone && p.x <= ex + 1.0 {
            Some(Edge::Right)
        } else if frame == s.start && p.x <= g.x_of(s.start) + zone + 1.0 {
            Some(Edge::Left)
        } else {
            None
        }
    });
    Some(Hit { row, idx, layer: layer.id, frame, span: span.map(|s| (s.start, s.end)), edge })
}

#[derive(Clone, Copy)]
pub(super) struct Press {
    origin: Pos2,
    hit: Option<Hit>,
    mods: Modifiers,
    was_selected: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Resize {
    pub layer: u32,
    pub start: i32,
    pub edge: Edge,
    /// Distancia del puntero al borde al empezar.
    offset: f32,
    /// Límite al empezar: soltar sin cambiarlo no edita nada.
    initial: i32,
    pub boundary: i32,
    pub ripple: bool,
}

#[derive(Clone, Copy)]
pub(super) struct Move {
    grab_row: i32,
    grab_frame: i32,
    pub df: i32,
    pub dr: i32,
    pub mode: DropMode,
}

#[derive(Clone, Default)]
pub(super) enum Gesture {
    #[default]
    Idle,
    Press(Press),
    Move(Move),
    Box { anchor: (usize, i32, i32), base: FrameSel },
    Resize(Resize),
    /// Cancelado con Esc: se ignora el puntero hasta soltarlo.
    Ignore,
}

impl Gesture {
    pub fn dragging(&self) -> bool {
        matches!(self, Gesture::Move(_) | Gesture::Box { .. } | Gesture::Resize(_))
    }
}

/// Punto desde el que extiende Mayús: pista y tramo.
pub(super) type Anchor = (u32, i32, i32);

/// Intervalo que abarca los tramos `x` e `y`. Un tramo abierto cuenta hasta su fin dibujado: el
/// recuadro no puede quedar sin límite en todas las pistas.
fn span_union(doc: &Document, x: (i32, i32), y: (i32, i32)) -> (i32, i32) {
    let shown = |(a, b): (i32, i32)| if b == OPEN { doc.open_shown_end(a) } else { b };
    (x.0.min(y.0), shown(x).max(shown(y)))
}

/// Añade a `sel` el recuadro de filas `rows` y frames `a..b`.
fn add_box(sel: &mut FrameSel, doc: &Document, r0: usize, r1: usize, a: i32, b: i32) {
    let tracks = doc.anim_tracks();
    for r in r0.min(r1)..=r0.max(r1) {
        if let Some(&i) = tracks.get(r) {
            sel.add(doc.layers[i].id, a, b);
        }
    }
}

impl TimelineUi {
    /// Selecciona un único tramo (o frame).
    pub(super) fn select_only(&mut self, layer: u32, a: i32, b: i32) {
        self.sel = FrameSel::single(layer, a, b);
        self.sel_range = false;
        self.anchor = Some((layer, a, b));
    }

    pub(super) fn clear_selection(&mut self) {
        self.sel = FrameSel::default();
        self.sel_range = false;
        self.anchor = None;
    }

    /// Recuadro desde el punto de anclaje hasta `hit` (Mayús).
    fn extend_to(&mut self, doc: &Document, hit: &Hit) {
        let (a, b) = hit.interval();
        let tracks = doc.anim_tracks();
        let from = self.anchor.and_then(|(l, x, y)| tracks.iter().position(|&i| doc.layers[i].id == l).map(|r| (r, x, y)));
        let Some((row, x, y)) = from else {
            self.select_only(hit.layer, a, b);
            return;
        };
        self.sel = FrameSel::default();
        let (a, b) = span_union(doc, (x, y), (a, b));
        add_box(&mut self.sel, doc, row, hit.row, a, b);
        self.sel_range = true;
    }

    fn toggle(&mut self, hit: &Hit) {
        let (a, b) = hit.interval();
        self.sel.toggle(hit.layer, a, b);
        self.sel_range = true;
        self.anchor = Some((hit.layer, a, b));
    }
}

/// Peticiones que la rejilla aplica después de pintar.
#[derive(Default)]
pub(super) struct GridOut {
    pub select: Option<usize>,
    pub goto: Option<i32>,
    /// Hubo clic derecho: capa y frame bajo él (`None` si no había pista).
    pub context: Option<Option<(usize, i32)>>,
    /// Clic derecho en zona vacía (sin pista): frame bajo el puntero.
    pub empty_context: Option<Option<i32>>,
}

impl OniriApp {
    /// Procesa el puntero sobre la rejilla.
    pub(super) fn grid_input(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi, g: &Geom, gr: &egui::Response) -> GridOut {
        let mut out = GridOut::default();
        let (latest, down, mods, origin) =
            ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.modifiers, i.pointer.press_origin()));
        if self.doc.is_stroking() {
            tl.gesture = Gesture::Idle;
            return out;
        }
        // La fila de claves (bajo los cels) tiene sus propios gestos.
        if self.key_lane_input(ui, tl, g, gr, &mut out) {
            return out;
        }
        if gr.secondary_clicked() {
            out.context = Some(None);
            out.empty_context = Some(None);
            if let Some(pos) = gr.interact_pointer_pos() {
                let f = g.frame_at(pos.x);
                out.goto = Some(f);
                if let Some(h) = hit_test(&self.doc, g, pos) {
                    out.select = Some(h.idx);
                    out.context = Some(Some((h.idx, h.frame)));
                    if !tl.sel.contains(h.layer, h.frame) {
                        let (a, b) = h.interval();
                        tl.select_only(h.layer, a, b);
                    }
                } else {
                    out.empty_context = Some(Some(f));
                }
            }
            return out;
        }
        if matches!(tl.gesture, Gesture::Idle) {
            let pressed = gr.is_pointer_button_down_on() && down;
            // Pulsar y soltar en el mismo fotograma (toque de lápiz).
            let tapped = !down && gr.clicked();
            if !pressed && !tapped {
                return out;
            }
            let Some(pos) = origin.filter(|_| pressed).or_else(|| gr.interact_pointer_pos()) else { return out };
            let hit = hit_test(&self.doc, g, pos);
            let was_selected = hit.is_some_and(|h| tl.sel.contains(h.layer, h.frame));
            match hit {
                Some(h) => {
                    out.select = Some(h.idx);
                    if h.edge.is_none() {
                        out.goto = Some(h.frame);
                        if mods.shift {
                            tl.extend_to(&self.doc, &h);
                        } else if !mods.command && !was_selected {
                            let (a, b) = h.interval();
                            tl.select_only(h.layer, a, b);
                        }
                    }
                }
                None => {
                    out.goto = Some(g.frame_at(pos.x));
                    if !mods.command && !mods.shift {
                        tl.clear_selection();
                    }
                }
            }
            tl.gesture = Gesture::Press(Press { origin: pos, hit, mods, was_selected });
        }

        if let (Gesture::Press(press), Some(p)) = (&tl.gesture, latest) {
            let press = *press;
            if (p - press.origin).length() > DRAG_PX {
                tl.gesture = self.start_frame_drag(tl, g, &press);
            }
        }

        // Estado en vivo del arrastre.
        if let Some(p) = latest {
            match &mut tl.gesture {
                Gesture::Move(m) => {
                    let mode = DropMode { copy: mods.alt, insert: mods.command };
                    let pv = self.doc.anim_drop_preview(&tl.sel, g.frame_at(p.x) - m.grab_frame, g.row_at(p.y) - m.grab_row, mode);
                    (m.df, m.dr, m.mode) = (pv.df, pv.dr, mode);
                    ui.ctx().request_repaint();
                }
                Gesture::Box { anchor, base } => {
                    let (row, a, b) = *anchor;
                    let f = g.frame_at(p.x);
                    let last = self.doc.anim_tracks().len().saturating_sub(1);
                    let to = usize::try_from(g.row_at(p.y).max(0)).unwrap_or(0).min(last);
                    let mut sel = base.clone();
                    let (a, b) = span_union(&self.doc, (a, b), (f, f + 1));
                    add_box(&mut sel, &self.doc, row, to, a, b);
                    tl.sel = sel;
                    tl.sel_range = true;
                    ui.ctx().request_repaint();
                }
                Gesture::Resize(r) => {
                    r.boundary = g.boundary_at(p.x - r.offset);
                    r.ripple = mods.command;
                    ui.ctx().request_repaint();
                }
                _ => {}
            }
        }

        if !down {
            self.finish_gesture(tl, &mut out);
        }
        out
    }

    fn start_frame_drag(&mut self, tl: &mut TimelineUi, g: &Geom, press: &Press) -> Gesture {
        let Some(h) = press.hit else { return Gesture::Ignore };
        if let (Some(edge), Some((start, end))) = (h.edge, h.span) {
            let shown = if end == OPEN { self.doc.open_shown_end(start) } else { end };
            let at = if edge == Edge::Left { start } else { shown };
            return Gesture::Resize(Resize { layer: h.layer, start, edge, offset: press.origin.x - g.x_of(at), initial: at, boundary: at, ripple: false });
        }
        let movable = press.was_selected || (h.span.is_some() && !press.mods.shift);
        if movable {
            if press.mods.command && !tl.sel.contains(h.layer, h.frame) {
                let (a, b) = h.interval();
                tl.sel.add(h.layer, a, b);
                tl.sel_range = true;
            }
            if !self.doc.selected_pieces(&tl.sel).is_empty() {
                return Gesture::Move(Move { grab_row: h.row as i32, grab_frame: h.frame, df: 0, dr: 0, mode: DropMode::default() });
            }
        }
        // Recuadro de selección: desde el ancla (Mayús) o desde el frame pulsado.
        let tracks = self.doc.anim_tracks();
        let anchor = tl
            .anchor
            .filter(|_| press.mods.shift)
            .and_then(|(l, a, b)| tracks.iter().position(|&i| self.doc.layers[i].id == l).map(|r| (r, a, b)))
            .unwrap_or((h.row, h.frame, h.frame + 1));
        let base = if press.mods.command { tl.sel.clone() } else { FrameSel::default() };
        if !press.mods.shift {
            tl.anchor = Some((h.layer, h.frame, h.frame + 1));
        }
        Gesture::Box { anchor, base }
    }

    fn finish_gesture(&mut self, tl: &mut TimelineUi, out: &mut GridOut) {
        match std::mem::take(&mut tl.gesture) {
            Gesture::Press(Press { hit: Some(h), mods, was_selected, .. }) => {
                if h.edge.is_some() {
                    out.goto = Some(h.frame);
                }
                if mods.shift {
                    if h.edge.is_some() {
                        tl.extend_to(&self.doc, &h);
                    }
                } else if mods.command {
                    tl.toggle(&h);
                } else if was_selected || h.edge.is_some() {
                    let (a, b) = h.interval();
                    tl.select_only(h.layer, a, b);
                }
            }
            Gesture::Move(m) => match self.doc.anim_drop(&tl.sel, m.df, m.dr, m.mode) {
                Ok(Some(sel)) => {
                    tl.sel = sel;
                    tl.anchor = tl.sel.iter().next();
                    let tracks = self.doc.anim_tracks();
                    out.select = usize::try_from(m.grab_row + m.dr).ok().and_then(|r| tracks.get(r).copied());
                    out.goto = Some(m.grab_frame.saturating_add(m.df));
                }
                Ok(None) => {}
                Err(e) => self.status_msg = e.into(),
            },
            Gesture::Resize(r) => {
                if let Some(idx) = self.doc.layers.iter().position(|l| l.id == r.layer) {
                    out.select = Some(idx);
                    if r.boundary != r.initial {
                        match self.doc.anim_resize(r.layer, r.start, r.edge, r.boundary, r.ripple) {
                            Ok(true) => {
                                // La selección sigue al tramo redimensionado.
                                let at = if r.edge == Edge::Left && !r.ripple { r.boundary } else { r.start };
                                let l = &self.doc.layers[idx];
                                let span = l.span_at(at.clamp(MIN_START_FRAME, MAX_FRAME)).or_else(|| l.span_at(r.start));
                                match span {
                                    Some(s) => tl.select_only(r.layer, s.start, s.end),
                                    None => tl.clear_selection(),
                                }
                            }
                            Ok(false) => {}
                            Err(e) => self.status_msg = e.into(),
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// Selección, siluetas del arrastre en curso y lectura de duración.
    pub(super) fn paint_gestures(&self, ui: &egui::Ui, p: &Painter, tl: &TimelineUi, g: &Geom, hover: Option<Hit>) {
        let tracks = self.doc.anim_tracks();
        let right = g.rows.max.x + g.cw;
        let clip_x = |f: i32| if f == OPEN { right } else { g.x_of(f).min(right) };
        for (row, &idx) in tracks.iter().enumerate() {
            for &(a, b) in tl.sel.ranges(self.doc.layers[idx].id) {
                let y = g.row_y(row);
                let r = Rect::from_min_max(pos2(g.x_of(a).max(g.rows.min.x - 2.0), y + 2.0), pos2(clip_x(b), y + CEL_H - 2.0));
                if r.width() > 0.0 {
                    p.rect_filled(r, 2.0, pal::HIGHLIGHT().gamma_multiply(0.16));
                    p.rect_stroke(r, 2.0, Stroke::new(1.5_f32, pal::ACCENT_LAVENDER()), StrokeKind::Inside);
                }
            }
        }
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let mut readout: Option<(String, Color32)> = None;
        match &tl.gesture {
            Gesture::Move(m) => {
                let pv = self.doc.anim_drop_preview(&tl.sel, m.df, m.dr, m.mode);
                let (word, col, icon) = match (pv.error, m.mode.copy, m.mode.insert) {
                    (Some(_), _, _) => ("", pal::DANGER(), egui::CursorIcon::NotAllowed),
                    (_, true, true) => ("Copiar e insertar", COPY_COL, egui::CursorIcon::Copy),
                    (_, true, false) => ("Copiar", COPY_COL, egui::CursorIcon::Copy),
                    (_, false, true) => ("Insertar", pal::ACCENT_LAVENDER(), egui::CursorIcon::Grabbing),
                    _ => ("Mover", pal::HIGHLIGHT(), egui::CursorIcon::Grabbing),
                };
                for piece in &pv.pieces {
                    let end = if piece.end == OPEN { self.doc.open_shown_end(piece.start) } else { piece.end };
                    let r = g.block(piece.row, piece.start, end);
                    p.rect_filled(r, 3.0, col.gamma_multiply(0.22));
                    p.rect_stroke(r, 3.0, Stroke::new(2.0_f32, col), StrokeKind::Inside);
                    if piece.end == OPEN {
                        p.hline(r.max.x..=r.max.x + g.cw * 1.5, r.center().y, Stroke::new(2.0_f32, col.gamma_multiply(0.7)));
                    }
                }
                if let Some(at) = pv.insert_at {
                    p.vline(g.x_of(at), g.rows.y_range(), Stroke::new(3.0_f32, col));
                }
                let text = match pv.error {
                    Some(e) => e.to_string(),
                    None => {
                        let mut t = format!("{word} {:+} fr", m.df);
                        if m.dr != 0 {
                            t.push_str(&format!(", {:+} pistas", m.dr));
                        }
                        t
                    }
                };
                readout = Some((text, col));
                ui.ctx().set_cursor_icon(icon);
            }
            Gesture::Resize(r) => {
                if let Some(row) = tracks.iter().position(|&i| self.doc.layers[i].id == r.layer) {
                    let layer = &self.doc.layers[tracks[row]];
                    let shown = self.doc.open_shown_end(r.start);
                    if let Some((a, b)) = resize_target(layer, r.start, r.edge, r.boundary, r.ripple, shown) {
                        let end = if b == OPEN { shown.max(a + 1) } else { b };
                        let col = if r.ripple { pal::ACCENT_LAVENDER() } else { pal::HIGHLIGHT() };
                        let rect = g.block(row, a, end);
                        p.rect_filled(rect, 3.0, col.gamma_multiply(0.18));
                        p.rect_stroke(rect, 3.0, Stroke::new(2.0_f32, col), StrokeKind::Inside);
                        let len = end - a;
                        let mut t = format!("{len} fr, {:.2} s", len as f32 / self.fps.max(1) as f32);
                        if b == OPEN {
                            t.push_str(" (abierto)");
                        }
                        if r.ripple {
                            t.push_str(", desplaza lo posterior");
                        }
                        readout = Some((t, col));
                    }
                }
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            Gesture::Idle => {
                if let Some((h, edge, (a, b))) = hover.and_then(|h| Some((h, h.edge?, h.span?))) {
                    let end = if b == OPEN { self.doc.open_shown_end(a) } else { b };
                    let r = g.block(h.row, a, end);
                    let x = if edge == Edge::Left { r.min.x + 0.5 } else { r.max.x - 0.5 };
                    p.vline(x, r.y_range(), Stroke::new(2.0_f32, pal::HIGHLIGHT()));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
            }
            _ => {}
        }
        if let (Some((text, col)), Some(at)) = (readout, pointer) {
            paint_readout(ui, at, text, col);
        }
    }
}

/// Lectura flotante junto al puntero durante un arrastre.
pub(super) fn paint_readout(ui: &egui::Ui, at: Pos2, text: String, col: Color32) {
    let top = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, ui.id().with("timeline_readout")));
    let galley = top.layout_no_wrap(text, FontId::proportional(12.0), pal::TEXT());
    let size = galley.size() + vec2(12.0, 6.0);
    let screen = ui.ctx().screen_rect();
    let min = pos2((at.x + 14.0).min(screen.max.x - size.x).max(screen.min.x), (at.y - size.y - 10.0).max(screen.min.y));
    let r = Rect::from_min_size(min, size);
    top.rect(r, 4.0, pal::BG_INPUT(), Stroke::new(1.0_f32, col), StrokeKind::Inside);
    top.galley(r.min + vec2(6.0, 3.0), galley, pal::TEXT());
}
