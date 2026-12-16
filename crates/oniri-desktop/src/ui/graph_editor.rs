//! Editor de gráficas (curvas de animación, fase 5c): canales escalares por clave,
//! preajustes Penner, fuerza clásica (-100..100) y editor visual Bézier cúbica (`f_curve`).

use super::prelude::*;
use crate::document::{Ease, EaseOver, MotionKey, MotionMap, MotionState};
use egui::{pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Channel {
    #[default]
    PosX,
    PosY,
    ScaleX,
    ScaleY,
    Rot,
    Opacity,
}

impl Channel {
    pub const ALL: [Channel; 6] = [
        Channel::PosX,
        Channel::PosY,
        Channel::ScaleX,
        Channel::ScaleY,
        Channel::Rot,
        Channel::Opacity,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Channel::PosX => "Pos X",
            Channel::PosY => "Pos Y",
            Channel::ScaleX => "Escala X %",
            Channel::ScaleY => "Escala Y %",
            Channel::Rot => "Giro °",
            Channel::Opacity => "Opacidad %",
        }
    }

    pub fn color(self) -> Color32 {
        match self {
            Channel::PosX => Color32::from_rgb(248, 113, 113),
            Channel::PosY => Color32::from_rgb(74, 222, 128),
            Channel::ScaleX => Color32::from_rgb(56, 189, 248),
            Channel::ScaleY => Color32::from_rgb(96, 165, 250),
            Channel::Rot => Color32::from_rgb(251, 191, 36),
            Channel::Opacity => Color32::from_rgb(196, 181, 253),
        }
    }

    fn read_state(self, s: MotionState) -> f32 {
        match self {
            Channel::PosX => s.pos[0],
            Channel::PosY => s.pos[1],
            Channel::ScaleX => s.scale[0] * 100.0,
            Channel::ScaleY => s.scale[1] * 100.0,
            Channel::Rot => s.rot.to_degrees(),
            Channel::Opacity => s.opacity * 100.0,
        }
    }

    fn read_key(self, k: &MotionKey) -> f32 {
        match self {
            Channel::PosX => k.pos[0],
            Channel::PosY => k.pos[1],
            Channel::ScaleX => k.scale[0] * 100.0,
            Channel::ScaleY => k.scale[1] * 100.0,
            Channel::Rot => k.rot.to_degrees(),
            Channel::Opacity => k.opacity * 100.0,
        }
    }

    fn write_key(self, k: &mut MotionKey, val: f32) {
        match self {
            Channel::PosX => k.pos[0] = val,
            Channel::PosY => k.pos[1] = val,
            Channel::ScaleX => k.scale[0] = val / 100.0,
            Channel::ScaleY => k.scale[1] = val / 100.0,
            Channel::Rot => k.rot = val.to_radians(),
            Channel::Opacity => k.opacity = (val / 100.0).clamp(0.0, 1.0),
        }
    }

    fn ease_of(self, k: &MotionKey) -> Ease {
        match self {
            Channel::PosX | Channel::PosY => k.over.pos.unwrap_or(k.ease),
            Channel::ScaleX | Channel::ScaleY => k.over.scale.unwrap_or(k.ease),
            Channel::Rot => k.over.rot.unwrap_or(k.ease),
            Channel::Opacity => k.over.opacity.unwrap_or(k.ease),
        }
    }

    fn set_ease_override(self, k: &mut MotionKey, e: Ease) {
        match self {
            Channel::PosX | Channel::PosY => k.over.pos = Some(e),
            Channel::ScaleX | Channel::ScaleY => k.over.scale = Some(e),
            Channel::Rot => k.over.rot = Some(e),
            Channel::Opacity => k.over.opacity = Some(e),
        }
    }
}

#[derive(Default)]
pub(crate) struct GraphEditorUi {
    pub open: bool,
    pub channel: Channel,
    pub target_camera: bool,
    pub selected_frame: Option<i32>,
    pub per_channel_ease: bool,
    drag_key: Option<(i32, f32, f32)>,
    drag_bezier: Option<usize>,
}

impl GraphEditorUi {
    pub(super) fn reset_document(&mut self) {
        self.selected_frame = None;
        self.drag_key = None;
        self.drag_bezier = None;
    }
}

fn eval_channel_at(map: &MotionMap, ch: Channel, frame_f: f32) -> f32 {
    if map.is_empty() {
        return ch.read_state(MotionState::IDENTITY);
    }
    let f_floor = frame_f.floor() as i32;
    let prev = map.range(..=f_floor).next_back();
    let next = map.range((std::ops::Bound::Excluded(f_floor), std::ops::Bound::Unbounded)).next();
    match (prev, next) {
        (None, None) => ch.read_state(MotionState::IDENTITY),
        (None, Some((_, k))) => ch.read_key(k),
        (Some((_, a)), None) => ch.read_key(a),
        (Some((fa, a)), Some((fb, b))) => {
            let span = (*fb as f64 - *fa as f64).max(1.0);
            let t = ((frame_f as f64 - *fa as f64) / span).clamp(0.0, 1.0) as f32;
            let u = ch.ease_of(a).apply(t);
            let va = ch.read_key(a);
            let vb = ch.read_key(b);
            va + (vb - va) * u
        }
    }
}

fn bezier_handle_widget(ui: &mut egui::Ui, ctrl: &mut [f32; 4], drag_slot: &mut Option<usize>) -> bool {
    let size = Vec2::splat(136.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let p = ui.painter();
    p.rect_filled(rect, 4.0, pal::BG_INPUT());
    p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, pal::BORDER()), egui::StrokeKind::Inside);
    let inner = rect.shrink(14.0);
    let to_s = |x: f32, y: f32| pos2(inner.left() + x * inner.width(), inner.bottom() - y * inner.height());
    let from_s = |pos: Pos2| {
        (
            ((pos.x - inner.left()) / inner.width()).clamp(0.0, 1.0),
            ((inner.bottom() - pos.y) / inner.height()).clamp(-0.5, 1.5),
        )
    };

    // Rejilla 4x4 y diagonal lineal
    for k in 0..=4 {
        let t = k as f32 / 4.0;
        let col = if k == 0 || k == 4 { pal::BORDER() } else { pal::BORDER().gamma_multiply(0.4) };
        p.line_segment([to_s(t, 0.0), to_s(t, 1.0)], Stroke::new(0.7_f32, col));
        p.line_segment([to_s(0.0, t), to_s(1.0, t)], Stroke::new(0.7_f32, col));
    }
    p.line_segment([to_s(0.0, 0.0), to_s(1.0, 1.0)], Stroke::new(1.0_f32, pal::TEXT_DIM().gamma_multiply(0.35)));

    let p0 = to_s(0.0, 0.0);
    let p1 = to_s(ctrl[0], ctrl[1]);
    let p2 = to_s(ctrl[2], ctrl[3]);
    let p3 = to_s(1.0, 1.0);

    let mut curve = Vec::with_capacity(33);
    for i in 0..=32 {
        let t = i as f32 / 32.0;
        let y = oniri_brush_core::f_curve::solve_cubic_bezier_y(0.0, 0.0, ctrl[0], ctrl[1], ctrl[2], ctrl[3], 1.0, 1.0, t);
        curve.push(to_s(t, y));
    }
    p.add(egui::Shape::line(curve, Stroke::new(2.0_f32, Color32::from_rgb(80, 210, 230))));

    p.line_segment([p0, p1], Stroke::new(1.0_f32, pal::HIGHLIGHT().gamma_multiply(0.75)));
    p.line_segment([p3, p2], Stroke::new(1.0_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.75)));
    p.circle_filled(p1, 5.0, pal::HIGHLIGHT());
    p.circle_filled(p2, 5.0, pal::ACCENT_LAVENDER());

    let mut changed = false;
    if resp.drag_started() {
        *drag_slot = None;
        if let Some(pos) = resp.interact_pointer_pos() {
            let d1 = pos.distance(p1);
            let d2 = pos.distance(p2);
            if d1 < 14.0 || d2 < 14.0 {
                *drag_slot = Some(if d1 <= d2 { 0 } else { 1 });
            }
        }
    }
    if resp.dragged() {
        if let (Some(slot), Some(pos)) = (*drag_slot, resp.interact_pointer_pos()) {
            let (nx, ny) = from_s(pos);
            if slot == 0 {
                ctrl[0] = nx;
                ctrl[1] = ny;
            } else {
                ctrl[2] = nx;
                ctrl[3] = ny;
            }
            changed = true;
        }
    }
    if resp.drag_stopped() {
        *drag_slot = None;
    }
    resp.on_hover_text("Arrastra los tiradores de entrada y salida de la curva Bézier");
    changed
}

impl OniriApp {
    pub(crate) fn graph_editor_window(&mut self, ctx: &egui::Context) {
        if !self.ui.graph.open {
            return;
        }

        let mut open = self.ui.graph.open;
        let mut graph = std::mem::take(&mut self.ui.graph);
        let mut close_gestures = false;

        egui::Window::new("Editor de gráficas (Curvas)")
            .id(egui::Id::new("oniri_graph_editor"))
            .open(&mut open)
            .collapsible(true)
            .resizable(true)
            .default_size([560.0, 340.0])
            .min_size([400.0, 260.0])
            .show(ctx, |ui| {
                // Barra superior: destino + botones de clave.
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Destino:").color(pal::TEXT_DIM()));
                    if ui.selectable_label(!graph.target_camera, "Capa activa").clicked() {
                        graph.target_camera = false;
                        graph.selected_frame = None;
                    }
                    if ui.selectable_label(graph.target_camera, "Cámara 2D").clicked() {
                        graph.target_camera = true;
                        graph.selected_frame = None;
                    }
                    ui.separator();
                    if ui.button("+ Clave en cabezal").clicked() {
                        let f = self.doc.frame;
                        if graph.target_camera {
                            let _ = self.doc.camera_add_key(f);
                            graph.selected_frame = Some(f);
                        } else if let Some(id) = self.doc.active_layer().map(|l| l.id) {
                            if self.doc.motion_add_key(id, f).is_ok() {
                                graph.selected_frame = Some(f);
                            }
                        }
                    }
                    if let Some(sf) = graph.selected_frame {
                        if ui.button("Borrar clave").clicked() {
                            if graph.target_camera {
                                self.doc.camera_delete_key(sf);
                            } else if let Some(id) = self.doc.active_layer().map(|l| l.id) {
                                let _ = self.doc.motion_delete(&crate::document::MotionSel::single(id, sf));
                            }
                            graph.selected_frame = None;
                        }
                    }
                });

                // Selector de canal escalar (estilo CSP).
                ui.horizontal_wrapped(|ui| {
                    for ch in Channel::ALL {
                        let active = graph.channel == ch;
                        let text = egui::RichText::new(ch.name()).color(if active { ch.color() } else { pal::TEXT_DIM() });
                        if ui.selectable_label(active, text).clicked() {
                            graph.channel = ch;
                        }
                    }
                });

                let (target_id, map_snapshot): (Option<u32>, MotionMap) = if graph.target_camera {
                    (None, self.doc.camera.motion.clone())
                } else if let Some(l) = self.doc.active_layer() {
                    (Some(l.id), l.motion.clone())
                } else {
                    (None, MotionMap::new())
                };

                if !graph.target_camera && self.doc.active_layer().is_some_and(|l| l.paper.is_some()) {
                    ui.label(egui::RichText::new("El papel no admite claves de movimiento.").color(pal::TEXT_DIM()));
                    return;
                }

                // Calcular rango X (frames) y rango Y (valores del canal).
                let range = self.frame_range();
                let mut f_min = range.start;
                let mut f_max = range.end;
                for &kf in map_snapshot.keys() {
                    f_min = f_min.min(kf);
                    f_max = f_max.max(kf);
                }
                if f_max <= f_min {
                    f_max = f_min + 24;
                }

                let ch = graph.channel;
                let (mut v_min, mut v_max) = match ch {
                    Channel::Opacity => (0.0_f32, 100.0_f32),
                    Channel::ScaleX | Channel::ScaleY => (0.0_f32, 200.0_f32),
                    Channel::Rot => (-180.0_f32, 180.0_f32),
                    Channel::PosX | Channel::PosY => (-200.0_f32, 200.0_f32),
                };
                for k in map_snapshot.values() {
                    let v = ch.read_key(k);
                    v_min = v_min.min(v);
                    v_max = v_max.max(v);
                }
                let pad_y = ((v_max - v_min) * 0.15).max(10.0);
                v_min -= pad_y;
                v_max += pad_y;

                // Área principal de la gráfica.
                let plot_h = (ui.available_height() - 155.0).max(110.0);
                let plot_w = ui.available_width().max(180.0);
                let (rect, resp) = ui.allocate_exact_size(vec2(plot_w, plot_h), Sense::click_and_drag());
                let inner = Rect::from_min_max(rect.min + vec2(42.0, 16.0), rect.max - vec2(12.0, 18.0));
                let p = ui.painter();
                p.rect_filled(rect, 4.0, pal::BG_INPUT());
                p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, pal::BORDER()), egui::StrokeKind::Inside);

                let f_to_x = |f: f32| inner.left() + ((f - f_min as f32) / (f_max - f_min) as f32) * inner.width();
                let x_to_f = |x: f32| f_min as f32 + ((x - inner.left()) / inner.width().max(1.0)) * (f_max - f_min) as f32;
                let v_to_y = |v: f32| inner.bottom() - ((v - v_min) / (v_max - v_min).max(1e-3)) * inner.height();
                let y_to_v = |y: f32| v_min + ((inner.bottom() - y) / inner.height().max(1.0)) * (v_max - v_min);

                // Líneas guía horizontales y etiquetas de valor.
                for g in 0..=4 {
                    let frac = g as f32 / 4.0;
                    let val = v_min + (v_max - v_min) * frac;
                    let y = v_to_y(val);
                    p.line_segment([pos2(inner.left(), y), pos2(inner.right(), y)], Stroke::new(0.6_f32, pal::BORDER().gamma_multiply(0.45)));
                    p.text(pos2(rect.left() + 4.0, y), Align2::LEFT_CENTER, format!("{val:.0}"), FontId::monospace(9.5), pal::TEXT_DIM());
                }

                // Líneas guía verticales de frames.
                let span_f = (f_max - f_min).max(1);
                let step = if span_f <= 30 { 5 } else if span_f <= 100 { 10 } else { 24 };
                let mut ff = (f_min / step) * step;
                while ff <= f_max {
                    if ff >= f_min {
                        let x = f_to_x(ff as f32);
                        p.line_segment([pos2(x, inner.top()), pos2(x, inner.bottom())], Stroke::new(0.6_f32, pal::BORDER().gamma_multiply(0.45)));
                        p.text(pos2(x, rect.bottom() - 8.0), Align2::CENTER_CENTER, format!("{ff}"), FontId::monospace(9.0), pal::TEXT_DIM());
                    }
                    ff += step;
                }

                // Cabezal vertical.
                let head_x = f_to_x(self.doc.frame as f32);
                if inner.x_range().contains(head_x) {
                    p.line_segment([pos2(head_x, inner.top()), pos2(head_x, inner.bottom())], Stroke::new(1.3_f32, pal::HIGHLIGHT().gamma_multiply(0.8)));
                }

                // Curva del canal activo.
                let samples = (inner.width().round() as usize / 2).clamp(32, 260);
                let mut curve = Vec::with_capacity(samples + 1);
                for s in 0..=samples {
                    let t = s as f32 / samples as f32;
                    let fr = f_min as f32 + t * (f_max - f_min) as f32;
                    let val = eval_channel_at(&map_snapshot, ch, fr);
                    curve.push(pos2(f_to_x(fr), v_to_y(val).clamp(inner.top(), inner.bottom())));
                }
                p.add(egui::Shape::line(curve, Stroke::new(2.0_f32, ch.color())));

                // Puntos de clave.
                for (&kf, k) in &map_snapshot {
                    let pt = pos2(f_to_x(kf as f32), v_to_y(ch.read_key(k)).clamp(inner.top(), inner.bottom()));
                    let sel = graph.selected_frame == Some(kf);
                    p.circle_filled(pt, if sel { 5.5 } else { 4.2 }, ch.color());
                    p.circle_stroke(pt, if sel { 5.5 } else { 4.2 }, Stroke::new(if sel { 1.8_f32 } else { 1.0_f32 }, Color32::WHITE));
                }

                // Interacción en el área de gráfica.
                if resp.drag_started() {
                    graph.drag_key = None;
                    if let Some(pos) = resp.interact_pointer_pos() {
                        let hit = map_snapshot.iter().find_map(|(&kf, k)| {
                            let pt = pos2(f_to_x(kf as f32), v_to_y(ch.read_key(k)).clamp(inner.top(), inner.bottom()));
                            (pt.distance(pos) < 11.0).then_some((kf, ch.read_key(k)))
                        });
                        if let Some((kf, val0)) = hit {
                            graph.selected_frame = Some(kf);
                            graph.drag_key = Some((kf, pos.y, val0));
                            self.set_frame(kf);
                        } else if inner.contains(pos) {
                            let f = x_to_f(pos.x).round() as i32;
                            self.set_frame(f);
                        }
                    }
                } else if resp.clicked() {
                    if let Some(pos) = resp.interact_pointer_pos() {
                        let hit = map_snapshot.iter().find_map(|(&kf, k)| {
                            let pt = pos2(f_to_x(kf as f32), v_to_y(ch.read_key(k)).clamp(inner.top(), inner.bottom()));
                            (pt.distance(pos) < 11.0).then_some(kf)
                        });
                        if let Some(kf) = hit {
                            graph.selected_frame = Some(kf);
                            self.set_frame(kf);
                        } else if inner.contains(pos) {
                            let f = x_to_f(pos.x).round() as i32;
                            self.set_frame(f);
                        }
                    }
                }
                if resp.dragged() {
                    if let (Some((kf, y0, val0)), Some(pos)) = (graph.drag_key, resp.interact_pointer_pos()) {
                        let new_val = val0 + (y_to_v(pos.y) - y_to_v(y0));
                        let edit = |k: &mut MotionKey| ch.write_key(k, new_val);
                        if graph.target_camera {
                            self.doc.camera_edit_key(kf, edit);
                        } else if let Some(id) = target_id {
                            self.doc.motion_edit_key(id, kf, edit);
                        }
                    }
                }
                if resp.drag_stopped() {
                    graph.drag_key = None;
                    close_gestures = true;
                }

                ui.separator();

                // Inspector inferior de curva del tramo que sale de la clave seleccionada.
                let sel_key = graph.selected_frame.and_then(|f| map_snapshot.get(&f).map(|k| (f, *k)));
                let Some((sf, key)) = sel_key else {
                    ui.label(egui::RichText::new("Haz clic en un punto clave de la gráfica para editar su curva de aceleración.").size(11.0).color(pal::TEXT_DIM()));
                    return;
                };

                let mut ease = if graph.per_channel_ease { ch.ease_of(&key) } else { key.ease };
                let mut changed = false;

                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(format!("Clave frame {sf}")).strong());
                            ui.checkbox(&mut graph.per_channel_ease, "Solo este canal");
                        });
                        ui.horizontal(|ui| {
                            ui.label("Preajuste:");
                            egui::ComboBox::from_id_salt("graph_ease_combo")
                                .selected_text(ease.name())
                                .show_ui(ui, |ui| {
                                    for e in Ease::PRESETS {
                                        if ui.selectable_label(ease == e, e.name()).clicked() {
                                            ease = e;
                                            changed = true;
                                        }
                                    }
                                    if ui.selectable_label(matches!(ease, Ease::Classic(_)), "Clásica (Fuerza)").clicked() {
                                        ease = Ease::Classic(50);
                                        changed = true;
                                    }
                                    if ui.selectable_label(matches!(ease, Ease::CubicBezier(_)), "Bézier cúbica").clicked() {
                                        ease = Ease::CubicBezier([0.42, 0.0, 0.58, 1.0]);
                                        changed = true;
                                    }
                                });
                        });
                        if let Ease::Classic(ref mut strength) = ease {
                            let mut s_val = *strength as i32;
                            if ui.add(egui::Slider::new(&mut s_val, -100..=100).text("Fuerza")).changed() {
                                *strength = s_val.clamp(-100, 100) as i8;
                                changed = true;
                            }
                        }
                        if let Ease::CubicBezier(c) = ease {
                            ui.label(
                                egui::RichText::new(format!("P1({:.2}, {:.2}) · P2({:.2}, {:.2})", c[0], c[1], c[2], c[3]))
                                    .monospace()
                                    .size(10.0)
                                    .color(pal::TEXT_DIM()),
                            );
                        }
                    });
                    if let Ease::CubicBezier(ref mut c) = ease {
                        if bezier_handle_widget(ui, c, &mut graph.drag_bezier) {
                            changed = true;
                        }
                    }
                });

                if changed {
                    let apply = |k: &mut MotionKey| {
                        if graph.per_channel_ease {
                            ch.set_ease_override(k, ease);
                        } else {
                            k.ease = ease;
                            k.over = EaseOver::default();
                        }
                    };
                    if graph.target_camera {
                        self.doc.camera_edit_key(sf, apply);
                    } else if let Some(id) = target_id {
                        self.doc.motion_edit_key(id, sf, apply);
                    }
                }
                if !ui.input(|i| i.pointer.any_down()) {
                    close_gestures = true;
                }
            });

        if close_gestures {
            self.doc.motion_close();
            self.doc.camera_close();
        }
        graph.open = open;
        self.ui.graph = graph;
    }
}
