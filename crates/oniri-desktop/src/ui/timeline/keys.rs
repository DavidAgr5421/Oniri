//! Fila de claves de movimiento: una franja fina bajo los cels de cada pista de animación.
//!
//! * Las claves se pintan como rombos del color de su curva (Mantener amarillo, Lineal verde,
//!   Suave azul) y una línea las une con el color del tramo que empieza en cada una.
//! * Clic: selecciona la clave y lleva ahí el cabezal. Mayús extiende por la pista, Ctrl añade o
//!   quita. Arrastrar una seleccionada la mueve; Alt al soltar la copia; Esc cancela. Arrastrar
//!   desde un hueco mueve el cabezal. Doble clic o menú contextual abren el inspector.
//! * Supr borra las seleccionadas (con el puntero sobre la línea de tiempo).
//! * Cada gesto es un solo paso de deshacer (ver `Document::motion_*`).
use super::select::{paint_readout, Geom, GridOut, CEL_H, COPY_COL, DRAG_PX, KEY_H};
use super::TimelineUi;
use crate::document::{Ease, EaseOver, Layer, MotionKey, MotionSel};
use crate::ui::prelude::*;
use egui::{pos2, vec2, Align2, Color32, FontId, Modifiers, Painter, Pos2, Rect, Sense, Stroke};

/// Radio del rombo de una clave.
const R: f32 = 5.0;

#[derive(Clone, Default)]
pub(super) enum KeyGesture {
    #[default]
    Idle,
    /// Pulsado sin mover: puede acabar en clic o en arrastre.
    Press { origin: Pos2, layer: u32, frame: i32, key: bool, dbl: bool },
    /// Arrastre de las claves seleccionadas `df` frames (`copy`: Alt).
    Move { grab: i32, df: i32, copy: bool },
    /// Arrastre desde un hueco de la fila: mueve el cabezal.
    Scrub,
    /// Cancelado con Esc: se ignora el puntero hasta soltarlo.
    Ignore,
}

impl KeyGesture {
    pub fn dragging(&self) -> bool {
        matches!(self, KeyGesture::Move { .. } | KeyGesture::Scrub)
    }

    pub fn is_idle(&self) -> bool {
        matches!(self, KeyGesture::Idle)
    }
}

/// Lo que hay bajo el puntero en la fila de claves.
#[derive(Clone, Copy)]
pub(super) struct LaneHit {
    pub idx: usize,
    pub layer: u32,
    pub frame: i32,
    /// Hay una clave en ese frame.
    pub key: bool,
}

pub(super) fn lane_hit(doc: &Document, g: &Geom, p: Pos2) -> Option<LaneHit> {
    if !g.rows.contains(p) {
        return None;
    }
    let row = usize::try_from(g.row_at(p.y)).ok()?;
    if p.y - g.row_y(row) < CEL_H {
        return None;
    }
    let idx = *doc.anim_tracks().get(row)?;
    let frame = g.frame_at(p.x);
    Some(LaneHit { idx, layer: doc.layers[idx].id, frame, key: doc.layers[idx].motion.contains_key(&frame) })
}

impl TimelineUi {
    pub(super) fn select_key_only(&mut self, layer: u32, frame: i32) {
        self.ksel = MotionSel::single(layer, frame);
        self.kprimary = Some((layer, frame));
    }

    pub(super) fn clear_keys(&mut self) {
        self.ksel.clear();
        self.kprimary = None;
        self.kgesture = KeyGesture::Idle;
    }

    /// Descarta de la selección las claves que ya no existen.
    pub(super) fn revalidate_keys(&mut self, doc: &Document) {
        if self.ksel.is_empty() {
            self.kprimary = None;
            return;
        }
        self.ksel.retain(|l, f| doc.layers.iter().any(|x| x.id == l && x.motion.contains_key(&f)));
        if self.kprimary.is_none_or(|(l, f)| !self.ksel.contains(l, f)) {
            self.kprimary = self.ksel.iter().next();
        }
    }
}

/// Rombo centrado en `c` de radio `r`.
fn diamond(p: &Painter, c: Pos2, r: f32, fill: Color32, stroke: Stroke) {
    p.add(egui::Shape::convex_polygon(vec![pos2(c.x, c.y - r), pos2(c.x + r, c.y), pos2(c.x, c.y + r), pos2(c.x - r, c.y)], fill, stroke));
}

fn ease_col(e: Ease) -> Color32 {
    let [r, g, b] = e.color();
    Color32::from_rgb(r, g, b)
}

impl OniriApp {
    /// Pone una clave en el cabezal de la pista `layer` (con lo que ya muestra: no cambia el aspecto).
    pub(super) fn add_motion_key_in(&mut self, tl: &mut TimelineUi, layer: u32) {
        let frame = self.doc.frame;
        self.status_msg = match self.doc.motion_add_key(layer, frame) {
            Ok(true) => {
                tl.select_key_only(layer, frame);
                format!("Clave de movimiento en el frame {frame}")
            }
            Ok(false) => {
                tl.select_key_only(layer, frame);
                "Ya hay una clave en este frame".into()
            }
            Err(e) => e.into(),
        };
    }

    /// Atajo y menú: clave en el cabezal de la capa activa (debe ser una pista de animación).
    pub(crate) fn add_motion_key_active(&mut self) {
        let mut tl = std::mem::take(&mut self.ui.timeline);
        self.add_motion_key_active_in(&mut tl);
        self.ui.timeline = tl;
    }

    pub(super) fn add_motion_key_active_in(&mut self, tl: &mut TimelineUi) {
        let Some(id) = self.doc.active_layer().filter(|l| l.animated && !l.folder).map(|l| l.id) else {
            self.status_msg = "Elige una pista de animación para ponerle claves de movimiento".into();
            return;
        };
        self.add_motion_key_in(tl, id);
    }

    fn delete_keys_in(&mut self, tl: &mut TimelineUi) {
        match self.doc.motion_delete(&tl.ksel) {
            Ok(true) => {
                self.status_msg = format!("{} clave(s) borrada(s)", tl.ksel.len());
                tl.clear_keys();
            }
            Ok(false) => {}
            Err(e) => self.status_msg = e.into(),
        }
    }

    /// Supr / Retroceso con el puntero sobre la línea de tiempo y claves seleccionadas las borran.
    pub(crate) fn timeline_delete_keys(&mut self, ctx: &egui::Context) {
        let tl = &self.ui.timeline;
        let over = tl.hover_pass.is_some_and(|p| ctx.cumulative_pass_nr().saturating_sub(p) <= 1);
        if !over || tl.ksel.is_empty() || tl.kgesture.dragging() || tl.gesture.dragging() {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, egui::Key::Delete) || i.consume_key(Modifiers::NONE, egui::Key::Backspace)) {
            let mut tl = std::mem::take(&mut self.ui.timeline);
            self.delete_keys_in(&mut tl);
            self.ui.timeline = tl;
        }
    }

    /// Procesa el puntero sobre las filas de claves. `true`: la rejilla de cels no debe atenderlo.
    pub(super) fn key_lane_input(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi, g: &Geom, gr: &egui::Response, out: &mut GridOut) -> bool {
        let (latest, down, mods, origin) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.modifiers, i.pointer.press_origin()));
        if gr.secondary_clicked() {
            tl.key_ctx = None;
            let Some(h) = gr.interact_pointer_pos().and_then(|p| lane_hit(&self.doc, g, p)) else { return false };
            out.goto = Some(h.frame);
            out.select = Some(h.idx);
            out.context = Some(None);
            if h.key && !tl.ksel.contains(h.layer, h.frame) {
                tl.select_key_only(h.layer, h.frame);
            }
            tl.key_ctx = Some((h.layer, h.frame));
            return true;
        }
        if tl.kgesture.is_idle() {
            if !matches!(tl.gesture, super::select::Gesture::Idle) {
                return false;
            }
            let pressed = gr.is_pointer_button_down_on() && down;
            // Pulsar y soltar en el mismo fotograma (toque de lápiz).
            let tapped = !down && gr.clicked();
            if !pressed && !tapped {
                return false;
            }
            let Some(pos) = origin.filter(|_| pressed).or_else(|| gr.interact_pointer_pos()) else { return false };
            let Some(h) = lane_hit(&self.doc, g, pos) else {
                tl.last_key_click = None;
                // Una pulsación en la rejilla de cels suelta las claves (salvo con Mayús / Ctrl).
                if !mods.command && !mods.shift {
                    tl.ksel.clear();
                    tl.kprimary = None;
                }
                return false;
            };
            out.select = Some(h.idx);
            out.goto = Some(h.frame);
            if !mods.command && !mods.shift {
                tl.clear_selection();
            }
            if h.key {
                if mods.shift && tl.kprimary.is_some_and(|(l, _)| l == h.layer) {
                    let from = tl.kprimary.map_or(h.frame, |(_, f)| f);
                    let keys: Vec<i32> = self.doc.layers[h.idx].motion.range(from.min(h.frame)..=from.max(h.frame)).map(|(f, _)| *f).collect();
                    tl.ksel = MotionSel::default();
                    tl.ksel.add_range(h.layer, keys.into_iter());
                } else if mods.command {
                    tl.ksel.toggle(h.layer, h.frame);
                    tl.kprimary = Some((h.layer, h.frame));
                } else if !tl.ksel.contains(h.layer, h.frame) {
                    tl.select_key_only(h.layer, h.frame);
                } else {
                    tl.kprimary = Some((h.layer, h.frame));
                }
            } else if !mods.command && !mods.shift {
                tl.ksel.clear();
                tl.kprimary = None;
            }
            // Doble clic sobre la misma clave (en menos de 0,4 s): abre el inspector al soltar.
            let now = ui.input(|i| i.time);
            let dbl = h.key && tl.last_key_click.is_some_and(|(l, f, t)| l == h.layer && f == h.frame && now - t < 0.4);
            tl.last_key_click = (h.key && !dbl).then_some((h.layer, h.frame, now));
            tl.kgesture = KeyGesture::Press { origin: pos, layer: h.layer, frame: h.frame, key: h.key, dbl };
        }

        if let (KeyGesture::Press { origin, layer, frame, key, .. }, Some(p)) = (&tl.kgesture, latest) {
            if (p - *origin).length() > DRAG_PX {
                let (layer, frame, key) = (*layer, *frame, *key);
                tl.kgesture = if key && tl.ksel.contains(layer, frame) {
                    KeyGesture::Move { grab: frame, df: 0, copy: false }
                } else if key {
                    KeyGesture::Ignore
                } else {
                    KeyGesture::Scrub
                };
            }
        }
        if let Some(p) = latest {
            match &mut tl.kgesture {
                KeyGesture::Move { grab, df, copy } => {
                    *df = self.doc.motion_clamp_delta(&tl.ksel, g.frame_at(p.x) - *grab);
                    *copy = mods.alt;
                    ui.ctx().request_repaint();
                }
                KeyGesture::Scrub => {
                    out.goto = Some(g.frame_at(p.x));
                    ui.ctx().request_repaint();
                }
                _ => {}
            }
        }
        if !down {
            match std::mem::take(&mut tl.kgesture) {
                KeyGesture::Press { layer, frame, key, dbl, .. } => {
                    if dbl && !mods.shift && !mods.command {
                        tl.kinspect = true;
                    }
                    // Un clic sobre una clave de una selección múltiple la deja sola.
                    if key && !mods.shift && !mods.command {
                        tl.select_key_only(layer, frame);
                    }
                }
                KeyGesture::Move { df, copy, .. } => match self.doc.motion_move(&tl.ksel, df, copy) {
                    Ok(Some(sel)) => {
                        tl.kprimary = tl.kprimary.map(|(l, f)| (l, f.saturating_add(df))).filter(|&(l, f)| sel.contains(l, f)).or_else(|| sel.iter().next());
                        tl.ksel = sel;
                        self.status_msg = if copy { "Claves copiadas".into() } else { "Claves movidas".into() };
                    }
                    Ok(None) => {}
                    Err(e) => self.status_msg = e.into(),
                },
                _ => {}
            }
        }
        true
    }

    /// Pinta la fila de claves de la pista `row` (`y` = arriba de la fila) y, en un arrastre, las
    /// claves en su sitio nuevo.
    pub(super) fn paint_key_lane(&self, p: &Painter, tl: &TimelineUi, g: &Geom, row: usize, layer: &Layer, first: i32, last: i32) {
        let y = g.row_y(row) + CEL_H;
        let lane = Rect::from_min_max(pos2(g.rows.min.x, y), pos2(g.rows.max.x, y + KEY_H));
        p.rect_filled(lane, 0.0, Color32::from_black_alpha(36));
        let cy = lane.center().y;
        let cx = |f: i32| g.x_of(f) + g.cw * 0.5;
        if !layer.motion.is_empty() {
            // Desde la clave anterior a la vista, para que el tramo de la izquierda se vea.
            let start = layer.motion.range(..first).next_back().map_or(first, |(f, _)| *f);
            let mut prev: Option<(i32, &MotionKey)> = None;
            for (f, k) in layer.motion.range(start..) {
                if let Some((pf, pk)) = prev {
                    let c = ease_col(pk.ease);
                    let (x0, x1) = (cx(pf), cx(*f));
                    if pk.ease == Ease::Hold {
                        // Escalón: línea fina a media altura.
                        p.hline(x0..=x1, cy, Stroke::new(1.0_f32, c.gamma_multiply(0.55)));
                    } else {
                        p.rect_filled(Rect::from_min_max(pos2(x0, cy - 1.5), pos2(x1, cy + 1.5)), 1.0, c.gamma_multiply(0.45));
                    }
                }
                if *f > last.saturating_add(1) {
                    break;
                }
                prev = Some((*f, k));
            }
            for (f, k) in layer.motion.range(first.saturating_sub(1)..=last.saturating_add(1)) {
                let selected = tl.ksel.contains(layer.id, *f);
                let c = pos2(cx(*f), cy);
                if selected {
                    // Halo exterior suave para destacar la clave seleccionada.
                    diamond(p, c, R + 3.2, Color32::TRANSPARENT, Stroke::new(1.2_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.7)));
                }
                let outline = if selected { Stroke::new(1.5_f32, Color32::WHITE) } else { Stroke::new(1.0_f32, Color32::from_black_alpha(180)) };
                diamond(p, c, if selected { R + 1.0 } else { R }, ease_col(k.ease), outline);
            }
        }
        if let super::keys::KeyGesture::Move { df, copy, .. } = tl.kgesture {
            let col = if copy { COPY_COL } else { pal::HIGHLIGHT() };
            for f in tl.ksel.frames(layer.id) {
                diamond(p, pos2(cx(f.saturating_add(df)), cy), R + 1.0, col.gamma_multiply(0.25), Stroke::new(2.0_f32, col));
            }
        }
    }

    /// Lectura flotante del arrastre de claves en curso.
    pub(super) fn paint_key_readout(&self, ui: &egui::Ui, tl: &TimelineUi) {
        let KeyGesture::Move { df, copy, .. } = tl.kgesture else { return };
        let (word, col, icon) = if copy {
            ("Copiar claves", COPY_COL, egui::CursorIcon::Copy)
        } else {
            ("Mover claves", pal::HIGHLIGHT(), egui::CursorIcon::Grabbing)
        };
        ui.ctx().set_cursor_icon(icon);
        if let Some(at) = ui.input(|i| i.pointer.latest_pos()) {
            paint_readout(ui, at, format!("{word} {df:+} fr"), col);
        }
    }

    /// Cabecera de la fila de claves en la columna de pistas: recuento y botón de añadir.
    /// `true`: se pulsó el botón.
    pub(super) fn key_head(&self, ui: &egui::Ui, tp: &Painter, clip: Rect, row: Rect, layer: &Layer, id: egui::Id) -> bool {
        let lane = Rect::from_min_max(pos2(row.min.x, row.min.y + CEL_H), pos2(row.max.x, row.min.y + CEL_H + KEY_H));
        let n = layer.motion.len();
        let text = if n == 0 { "Claves".to_string() } else { format!("Claves: {n}") };
        tp.text(pos2(lane.min.x + 38.0, lane.center().y), Align2::LEFT_CENTER, text, FontId::proportional(9.5), pal::TEXT_DIM());
        let btn = Rect::from_center_size(pos2(lane.min.x + 22.0, lane.center().y), vec2(20.0, KEY_H));
        let r = ui.interact(btn.intersect(clip), id, Sense::click());
        if r.hovered() {
            tp.rect_filled(btn, 4.0, pal::BG_HOVER());
        }
        let col = if r.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
        let c = btn.center();
        diamond(tp, pos2(c.x - 2.0, c.y), 4.0, Color32::TRANSPARENT, Stroke::new(1.2_f32, col));
        tp.line_segment([pos2(c.x + 4.5, c.y - 3.0), pos2(c.x + 4.5, c.y + 3.0)], Stroke::new(1.2_f32, col));
        tp.line_segment([pos2(c.x + 1.5, c.y), pos2(c.x + 7.5, c.y)], Stroke::new(1.2_f32, col));
        let tip = format!("Añadir clave de movimiento en el cabezal ({})", self.sc(crate::shortcuts::Action::AddMotionKey));
        r.on_hover_text(tip).clicked()
    }

    /// Menú contextual de la fila de claves.
    pub(super) fn key_menu(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi, layer: u32, frame: i32) {
        ui.set_min_width(230.0);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let has = self.doc.layers.iter().any(|l| l.id == layer && l.motion.contains_key(&frame));
        if !has {
            if ui.button("Añadir clave aquí").clicked() {
                match self.doc.motion_add_key(layer, frame) {
                    Ok(_) => tl.select_key_only(layer, frame),
                    Err(e) => self.status_msg = e.into(),
                }
                ui.close_menu();
            }
            return;
        }
        ui.label(egui::RichText::new(format!("{} clave(s) seleccionada(s)", tl.ksel.len())).color(pal::TEXT_DIM()));
        let current = tl.kprimary.and_then(|(l, f)| self.doc.layers.iter().find(|x| x.id == l)?.motion.get(&f).map(|k| k.ease));
        ui.menu_button("Curva del tramo", |ui| {
            for e in Ease::PRESETS {
                let mark = if current == Some(e) { "● " } else { "   " };
                if ui.button(format!("{mark}{}", e.name())).clicked() {
                    if let Err(m) = self.doc.motion_set_ease(&tl.ksel, e) {
                        self.status_msg = m.into();
                    }
                    ui.close_menu();
                }
            }
            if ui.button("   Clásica (Fuerza)…").clicked() {
                let _ = self.doc.motion_set_ease(&tl.ksel, Ease::Classic(50));
                self.ui.graph.open = true;
                self.ui.graph.selected_frame = Some(frame);
                ui.close_menu();
            }
            if ui.button("   Bézier cúbica…").clicked() {
                let _ = self.doc.motion_set_ease(&tl.ksel, Ease::CubicBezier([0.42, 0.0, 0.58, 1.0]));
                self.ui.graph.open = true;
                self.ui.graph.selected_frame = Some(frame);
                ui.close_menu();
            }
        });
        if ui.button("Abrir editor de gráficas…").clicked() {
            self.ui.graph.open = true;
            self.ui.graph.target_camera = false;
            self.ui.graph.selected_frame = Some(frame);
            ui.close_menu();
        }
        if ui.button("Propiedades de la clave…").clicked() {
            tl.kinspect = true;
            ui.close_menu();
        }
        ui.separator();
        if ui.button("Borrar claves").clicked() {
            self.delete_keys_in(tl);
            ui.close_menu();
        }
    }

    /// Inspector de la clave principal: curva, opacidad (que ya se aplica) y transformación
    /// (que se guarda pero no se dibuja hasta la fase 5b).
    pub(super) fn key_inspector(&mut self, ctx: &egui::Context, tl: &mut TimelineUi) {
        if !tl.kinspect {
            return;
        }
        let target = tl.kprimary.and_then(|(l, f)| {
            let layer = self.doc.layers.iter().find(|x| x.id == l)?;
            Some((l, f, layer.name.clone(), *layer.motion.get(&f)?))
        });
        let mut open = true;
        egui::Window::new("Clave de movimiento")
            .id(egui::Id::new("motion_key_inspector"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(270.0)
            .show(ctx, |ui| {
                let Some((layer, frame, name, key)) = target else {
                    ui.label("Selecciona una clave en la fila de claves de una pista.");
                    return;
                };
                ui.label(egui::RichText::new(format!("{name} · frame {frame}")).strong());
                if tl.ksel.len() > 1 {
                    ui.label(egui::RichText::new("Hay varias seleccionadas: se edita la última pulsada").size(10.0).color(pal::TEXT_DIM()));
                }
                let mut k = key;
                ui.horizontal(|ui| {
                    ui.label("Curva del tramo");
                    egui::ComboBox::from_id_salt("key_inspector_ease")
                        .selected_text(k.ease.name())
                        .show_ui(ui, |ui| {
                            for e in Ease::PRESETS {
                                if ui.selectable_label(k.ease == e, e.name()).clicked() {
                                    k.ease = e;
                                    k.over = EaseOver::default();
                                }
                            }
                            if ui.selectable_label(matches!(k.ease, Ease::Classic(_)), "Clásica (Fuerza)").clicked() {
                                k.ease = Ease::Classic(50);
                                k.over = EaseOver::default();
                            }
                            if ui.selectable_label(matches!(k.ease, Ease::CubicBezier(_)), "Bézier cúbica").clicked() {
                                k.ease = Ease::CubicBezier([0.42, 0.0, 0.58, 1.0]);
                                k.over = EaseOver::default();
                            }
                        });
                    if ui.button("Gráficas…").clicked() {
                        self.ui.graph.open = true;
                        self.ui.graph.target_camera = false;
                        self.ui.graph.selected_frame = Some(frame);
                    }
                });
                let mut pct = k.opacity * 100.0;
                ui.horizontal(|ui| {
                    ui.label("Opacidad");
                    if ui.add(egui::DragValue::new(&mut pct).range(0.0..=100.0).speed(0.5).suffix(" %").update_while_editing(false)).changed() {
                        k.opacity = pct / 100.0;
                    }
                });
                ui.separator();
                let px = |v: &mut f32, label: &str, ui: &mut egui::Ui| {
                    ui.label(label);
                    ui.add(egui::DragValue::new(v).speed(0.5).update_while_editing(false));
                };
                ui.horizontal(|ui| {
                    ui.label("Posición");
                    px(&mut k.pos[0], "x", ui);
                    px(&mut k.pos[1], "y", ui);
                });
                ui.horizontal(|ui| {
                    ui.label("Escala %");
                    for (i, c) in ["x", "y"].into_iter().enumerate() {
                        let mut s = k.scale[i] * 100.0;
                        ui.label(c);
                        if ui.add(egui::DragValue::new(&mut s).speed(0.5).update_while_editing(false)).changed() {
                            k.scale[i] = s / 100.0;
                        }
                    }
                });
                let mut deg = k.rot.to_degrees();
                ui.horizontal(|ui| {
                    ui.label("Giro");
                    if ui.add(egui::DragValue::new(&mut deg).speed(0.5).suffix("°").update_while_editing(false)).changed() {
                        k.rot = deg.to_radians();
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Ancla");
                    px(&mut k.anchor[0], "x", ui);
                    px(&mut k.anchor[1], "y", ui);
                });
                if k != key {
                    self.doc.motion_edit_key(layer, frame, |old| *old = k);
                }
            });
        tl.kinspect = open;
    }
}
