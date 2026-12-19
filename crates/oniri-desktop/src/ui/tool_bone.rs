//! Herramienta de huesos / armadura 2D (`ToolMode::Bone`).
//!
//! Soporta:
//! - `Pose`: arrastrar la cola de un hueso para resolver IK (2 huesos analítico / 1 hueso aim),
//!   arrastrar el cuerpo para rotación FK, Shift+arrastrar un hueso raíz para trasladarlo,
//!   y auto-clave de pose con curvas `Ease`.
//! - `AddBone`: arrastrar sobre el lienzo para añadir huesos raíz o hijos del seleccionado.
//! - `EditRest`: editar la posición/longitud en reposo, límites de ángulo, nombre o eliminar huesos.
//! - `Bind`: vincular huesos a capas (cut-out) o auto-vincular puntos vectoriales (LBS).

use super::prelude::*;
use super::widgets;
use crate::document::bones::{normalize_rad, BonePose};
use crate::document::vector::{dist2, point_to_segment};
use crate::document::Ease;
use egui::{pos2, vec2, Color32, Painter, Stroke, Ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum BoneSubtool {
    #[default]
    Pose,
    AddBone,
    EditRest,
    Bind,
}

impl BoneSubtool {
    pub const ALL: [(BoneSubtool, &'static str); 4] = [
        (Self::Pose, "Posar (IK / FK)"),
        (Self::AddBone, "Añadir hueso"),
        (Self::EditRest, "Editar esqueleto"),
        (Self::Bind, "Vincular"),
    ];
}

enum BoneDrag {
    Create { parent: Option<u32>, head: [f32; 2], tail: [f32; 2] },
    Ik { bone_id: u32, base_pose: BonePose },
    Fk { bone_id: u32, head: [f32; 2], start_angle: f32, start_d_rot: f32 },
    MoveRoot { bone_id: u32, start_doc: [f32; 2], start_off: [f32; 2] },
    EditTail { bone_id: u32 },
}

pub(crate) struct BoneUi {
    pub subtool: BoneSubtool,
    pub selected_bone: Option<u32>,
    pub use_ik: bool,
    pub flip_bend: bool,
    pub auto_key: bool,
    pub key_ease: Ease,
    pub bind_radius: f32,
    drag: Option<BoneDrag>,
}

impl Default for BoneUi {
    fn default() -> Self {
        Self {
            subtool: BoneSubtool::Pose,
            selected_bone: None,
            use_ik: true,
            flip_bend: false,
            auto_key: true,
            key_ease: Ease::Smooth,
            bind_radius: 120.0,
            drag: None,
        }
    }
}

impl OniriApp {
    pub(super) fn bone_subtools(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            for (st, label) in BoneSubtool::ALL {
                if ui.selectable_label(self.ui.bone.subtool == st, label).clicked() {
                    self.ui.bone.subtool = st;
                }
            }
        });
    }

    pub(super) fn bone_properties(&mut self, ui: &mut Ui) {
        if self.doc.armatures.is_empty() {
            widgets::card_frame(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    widgets::pill_badge(ui, "RIG 2D", pal::ACCENT_LAVENDER(), pal::BG_INPUT());
                    ui.label(egui::RichText::new("Sin esqueletos").size(11.0).strong());
                });
                ui.add_space(4.0);
                widgets::hint(ui, "Crea un esqueleto y arrastra en el lienzo con «Añadir hueso» para armar tu rig 2D.");
                ui.add_space(6.0);
                if widgets::primary_button(ui, "Nuevo esqueleto").clicked() {
                    let n = self.doc.armatures.len() + 1;
                    self.doc.add_armature(format!("Esqueleto {n}"));
                    self.ui.bone.selected_bone = None;
                }
            });
            return;
        }
        let active_idx = self.doc.active_armature.unwrap_or(0).min(self.doc.armatures.len() - 1);
        self.doc.active_armature = Some(active_idx);
        let cur_name = self.doc.armatures[active_idx].name.clone();
        let bone_count = self.doc.armatures[active_idx].bones.len();
        widgets::card_frame(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::pill_badge(ui, "RIG 2D", pal::ACCENT_LAVENDER(), pal::BG_INPUT());
                ui.label(egui::RichText::new(format!("{bone_count} hueso(s)")).size(11.0).color(pal::TEXT()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("+ Nuevo").clicked() {
                        let n = self.doc.armatures.len() + 1;
                        self.doc.add_armature(format!("Esqueleto {n}"));
                        self.ui.bone.selected_bone = None;
                    }
                });
            });
            ui.add_space(4.0);
            widgets::select(ui, "Esqueleto", "arm_sel", &cur_name, |ui| {
                for (i, a) in self.doc.armatures.iter().enumerate() {
                    ui.selectable_value(&mut self.doc.active_armature, Some(i), &a.name);
                }
            });
            let mut vis = self.doc.armatures[active_idx].visible;
            if widgets::check(ui, &mut vis, "Visible").changed() {
                self.doc.mutate_armature(active_idx, |a| a.visible = vis);
            }
            if ui.small_button("Eliminar esqueleto").clicked() {
                self.doc.delete_armature(active_idx);
                self.ui.bone.selected_bone = None;
            }
        });
        if self.doc.armatures.is_empty() {
            return;
        }
        let active_idx = self.doc.active_armature.unwrap_or(0).min(self.doc.armatures.len() - 1);

        widgets::section(ui, "Cinemática y pose");
        match self.ui.bone.subtool {
            BoneSubtool::Pose => {
                widgets::check(ui, &mut self.ui.bone.use_ik, "Usar IK al arrastrar punta");
                if self.ui.bone.use_ik {
                    widgets::check(ui, &mut self.ui.bone.flip_bend, "Invertir flexión IK");
                }
                widgets::check(ui, &mut self.ui.bone.auto_key, "Auto-clave en el cabezal");
                widgets::select(ui, "Curva", "bone_ease", self.ui.bone.key_ease.name(), |ui| {
                    for e in Ease::PRESETS {
                        ui.selectable_value(&mut self.ui.bone.key_ease, e, e.name());
                    }
                });
                let frame = self.doc.frame;
                if ui.button("Restablecer pose").clicked() {
                    let ease = self.ui.bone.key_ease;
                    self.doc.mutate_armature(active_idx, |a| {
                        a.set_pose_key(frame, BonePose::default(), ease);
                    });
                }
                let has_key = self.doc.armatures[active_idx].poses.contains_key(&frame);
                if ui.add_enabled(has_key, egui::Button::new("Eliminar clave de pose")).clicked() {
                    self.doc.mutate_armature(active_idx, |a| {
                        a.poses.remove(&frame);
                    });
                }
                widgets::hint(ui, "Arrastra la punta para IK o el cuerpo para rotar FK. Shift+arrastra raíz para mover.");
            }
            BoneSubtool::AddBone => {
                widgets::hint(ui, "Arrastra sobre el lienzo para añadir un hueso. Si hay uno seleccionado, el nuevo será su hijo.");
                if ui.button("Deseleccionar (crear raíz)").clicked() {
                    self.ui.bone.selected_bone = None;
                }
            }
            BoneSubtool::EditRest => {
                if let Some(bid) = self.ui.bone.selected_bone {
                    if let Some(b) = self.doc.armatures[active_idx].bone(bid).cloned() {
                        ui.label(egui::RichText::new(format!("Hueso: {}", b.name)).size(11.0).strong());
                        let mut has_limits = b.min_rot.is_some() || b.max_rot.is_some();
                        let lim_toggle = widgets::check(ui, &mut has_limits, "Límites de ángulo").changed();
                        let mut min_deg = b.min_rot.unwrap_or(-std::f32::consts::FRAC_PI_2).to_degrees();
                        let mut max_deg = b.max_rot.unwrap_or(std::f32::consts::FRAC_PI_2).to_degrees();
                        let mut lim_changed = false;
                        if has_limits {
                            lim_changed |= widgets::num_slider(ui, "Mín.", &mut min_deg, -180.0..=0.0, "°", 0).changed();
                            lim_changed |= widgets::num_slider(ui, "Máx.", &mut max_deg, 0.0..=180.0, "°", 0).changed();
                        }
                        if lim_toggle || lim_changed {
                            self.doc.mutate_armature(active_idx, |a| {
                                if let Some(bm) = a.bone_mut(bid) {
                                    if has_limits {
                                        bm.min_rot = Some(min_deg.to_radians());
                                        bm.max_rot = Some(max_deg.to_radians());
                                    } else {
                                        bm.min_rot = None;
                                        bm.max_rot = None;
                                    }
                                }
                            });
                        }
                        if ui.button("Eliminar hueso").clicked() {
                            self.doc.mutate_armature(active_idx, |a| a.delete_bone(bid));
                            self.ui.bone.selected_bone = None;
                        }
                    }
                } else {
                    widgets::hint(ui, "Selecciona un hueso en el lienzo o en la lista inferior.");
                }
            }
            BoneSubtool::Bind => {
                let active_layer_name = self.doc.active_layer().map(|l| l.name.clone()).unwrap_or_default();
                let active_layer_id = self.doc.active_layer().filter(|l| l.paper.is_none()).map(|l| l.id);
                if let (Some(bid), Some(lid)) = (self.ui.bone.selected_bone, active_layer_id) {
                    if ui.button(format!("Vincular a capa «{active_layer_name}»")).clicked() {
                        self.doc.mutate_armature(active_idx, |a| {
                            if let Some(b) = a.bone_mut(bid) {
                                b.bound_layer = Some(lid);
                            }
                        });
                    }
                    if ui.button("Desvincular capa").clicked() {
                        self.doc.mutate_armature(active_idx, |a| {
                            if let Some(b) = a.bone_mut(bid) {
                                b.bound_layer = None;
                            }
                        });
                    }
                } else {
                    widgets::hint(ui, "Selecciona un hueso y una capa de dibujo para vincular en modo cut-out.");
                }
                if self.doc.active_is_vector() {
                    widgets::separator(ui);
                    widgets::num_slider(ui, "Radio influencia", &mut self.ui.bone.bind_radius, 16.0..=500.0, " px", 0);
                    if ui.button("Auto-vincular capa vectorial").clicked() {
                        let _ = self.doc.auto_bind_active_vector_layer(active_idx, self.ui.bone.bind_radius);
                    }
                }
            }
        }

        // Lista de huesos
        let bones: Vec<(u32, String, Option<u32>)> = self.doc.armatures[active_idx]
            .bones
            .iter()
            .map(|b| (b.id, b.name.clone(), b.bound_layer))
            .collect();
        if !bones.is_empty() {
            widgets::separator(ui);
            ui.label(egui::RichText::new("Huesos").size(11.0).color(pal::TEXT_DIM()));
            for (bid, name, bound) in bones {
                let sel = self.ui.bone.selected_bone == Some(bid);
                let suffix = bound.and_then(|id| self.doc.layers.iter().find(|l| l.id == id)).map(|l| format!(" → {}", l.name)).unwrap_or_default();
                if ui.selectable_label(sel, format!("{name}{suffix}")).clicked() {
                    self.ui.bone.selected_bone = Some(bid);
                }
            }
        }
    }

    pub(crate) fn bone_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        let zoom = self.viewport.zoom.max(0.05);
        let hit_r = 12.0 / zoom;
        let ptr_doc = response.interact_pointer_pos().map(|p| {
            let d = self.to_doc(cv, p);
            [d.x, d.y]
        });
        let shift = ctx.input(|i| i.modifiers.shift);
        let pressed = response.drag_started_by(egui::PointerButton::Primary) || response.clicked();
        let down = ctx.input(|i| i.pointer.primary_down());

        if let Some(pos) = ptr_doc {
            if pressed && self.ui.bone.drag.is_none() {
                if self.doc.armatures.is_empty() && self.ui.bone.subtool == BoneSubtool::AddBone {
                    self.doc.add_armature("Esqueleto 1");
                }
                let Some(arm_idx) = self.doc.active_armature else { return };
                match self.ui.bone.subtool {
                    BoneSubtool::AddBone => {
                        let parent = self.ui.bone.selected_bone;
                        let head = parent
                            .and_then(|pid| {
                                let wt = self.doc.armatures[arm_idx].world_transforms(self.doc.frame);
                                wt.get(&pid).map(|w| w.rest_tail)
                            })
                            .unwrap_or(pos);
                        self.ui.bone.drag = Some(BoneDrag::Create { parent, head, tail: pos });
                    }
                    BoneSubtool::Pose | BoneSubtool::EditRest | BoneSubtool::Bind => {
                        let wt = self.doc.armatures[arm_idx].world_transforms(self.doc.frame);
                        // Primero comprobar punta (IK o EditTail).
                        let mut tail_hit: Option<(u32, f32)> = None;
                        let mut body_hit: Option<(u32, f32)> = None;
                        for b in &self.doc.armatures[arm_idx].bones {
                            if let Some(bw) = wt.get(&b.id) {
                                let dt = dist2(pos, bw.pose_tail);
                                if dt <= hit_r && tail_hit.is_none_or(|h| dt < h.1) {
                                    tail_hit = Some((b.id, dt));
                                }
                                let db = point_to_segment(pos, bw.pose_head, bw.pose_tail).0;
                                if db <= hit_r && body_hit.is_none_or(|h| db < h.1) {
                                    body_hit = Some((b.id, db));
                                }
                            }
                        }
                        if self.ui.bone.subtool == BoneSubtool::EditRest {
                            if let Some((bid, _)) = tail_hit {
                                self.ui.bone.selected_bone = Some(bid);
                                self.doc.begin_armature_gesture();
                                self.ui.bone.drag = Some(BoneDrag::EditTail { bone_id: bid });
                            } else if let Some((bid, _)) = body_hit {
                                self.ui.bone.selected_bone = Some(bid);
                            }
                        } else if self.ui.bone.subtool == BoneSubtool::Bind {
                            if let Some((bid, _)) = body_hit.or(tail_hit) {
                                self.ui.bone.selected_bone = Some(bid);
                            }
                        } else if let Some((bid, _)) = tail_hit {
                            self.ui.bone.selected_bone = Some(bid);
                            let base_pose = self.doc.armatures[arm_idx].eval_pose(self.doc.frame);
                            self.doc.begin_armature_gesture();
                            if self.ui.bone.use_ik {
                                self.ui.bone.drag = Some(BoneDrag::Ik { bone_id: bid, base_pose });
                            } else if let Some(bw) = wt.get(&bid) {
                                let start_angle = (pos[1] - bw.pose_head[1]).atan2(pos[0] - bw.pose_head[0]);
                                self.ui.bone.drag = Some(BoneDrag::Fk {
                                    bone_id: bid,
                                    head: bw.pose_head,
                                    start_angle,
                                    start_d_rot: base_pose.rot_of(bid),
                                });
                            }
                        } else if let Some((bid, _)) = body_hit {
                            self.ui.bone.selected_bone = Some(bid);
                            let base_pose = self.doc.armatures[arm_idx].eval_pose(self.doc.frame);
                            let is_root = self.doc.armatures[arm_idx].bone(bid).is_some_and(|b| b.parent.is_none());
                            self.doc.begin_armature_gesture();
                            if shift && is_root {
                                self.ui.bone.drag = Some(BoneDrag::MoveRoot {
                                    bone_id: bid,
                                    start_doc: pos,
                                    start_off: base_pose.offset_of(bid),
                                });
                            } else if let Some(bw) = wt.get(&bid) {
                                let start_angle = (pos[1] - bw.pose_head[1]).atan2(pos[0] - bw.pose_head[0]);
                                self.ui.bone.drag = Some(BoneDrag::Fk {
                                    bone_id: bid,
                                    head: bw.pose_head,
                                    start_angle,
                                    start_d_rot: base_pose.rot_of(bid),
                                });
                            }
                        }
                    }
                }
            }

            if down {
                let frame = self.doc.frame;
                let ease = self.ui.bone.key_ease;
                let flip = self.ui.bone.flip_bend;
                if let (Some(arm_idx), Some(drag)) = (self.doc.active_armature, self.ui.bone.drag.as_mut()) {
                    match drag {
                        BoneDrag::Create { tail, .. } => {
                            *tail = pos;
                        }
                        BoneDrag::Ik { bone_id, base_pose } => {
                            let solved = self.doc.armatures[arm_idx].solve_ik(base_pose, *bone_id, pos, flip);
                            self.doc.armatures[arm_idx].set_pose_key(frame, solved, ease);
                            self.doc.invalidate_vector_caches();
                        }
                        BoneDrag::Fk { bone_id, head, start_angle, start_d_rot } => {
                            let cur = (pos[1] - head[1]).atan2(pos[0] - head[0]);
                            let delta = normalize_rad(cur - *start_angle);
                            let mut p = self.doc.armatures[arm_idx].eval_pose(frame);
                            let clamped = self.doc.armatures[arm_idx].bone(*bone_id).map_or(delta, |b| b.clamp_delta(*start_d_rot + delta));
                            p.rotations.insert(*bone_id, clamped);
                            self.doc.armatures[arm_idx].set_pose_key(frame, p, ease);
                            self.doc.invalidate_vector_caches();
                        }
                        BoneDrag::MoveRoot { bone_id, start_doc, start_off } => {
                            let mut p = self.doc.armatures[arm_idx].eval_pose(frame);
                            p.root_offsets.insert(*bone_id, [start_off[0] + pos[0] - start_doc[0], start_off[1] + pos[1] - start_doc[1]]);
                            self.doc.armatures[arm_idx].set_pose_key(frame, p, ease);
                            self.doc.invalidate_vector_caches();
                        }
                        BoneDrag::EditTail { bone_id } => {
                            let bid = *bone_id;
                            let wt = self.doc.armatures[arm_idx].world_transforms_for_pose(&BonePose::default());
                            if let Some(bw) = wt.get(&bid) {
                                let head = bw.rest_head;
                                let p_world = self.doc.armatures[arm_idx]
                                    .bone(bid)
                                    .and_then(|b| b.parent)
                                    .and_then(|pid| wt.get(&pid))
                                    .map(|pw| pw.rest_world_rot)
                                    .unwrap_or(0.0);
                                let dx = pos[0] - head[0];
                                let dy = pos[1] - head[1];
                                if let Some(b) = self.doc.armatures[arm_idx].bone_mut(bid) {
                                    b.length = (dx * dx + dy * dy).sqrt().max(6.0);
                                    b.rest_rot = normalize_rad(dy.atan2(dx) - p_world);
                                }
                                self.doc.armatures[arm_idx].touch();
                                self.doc.invalidate_vector_caches();
                            }
                        }
                    }
                }
            }
        }

        if !down {
            if let Some(drag) = self.ui.bone.drag.take() {
                if let (BoneDrag::Create { parent, head, tail }, Some(arm_idx)) = (drag, self.doc.active_armature) {
                    if dist2(head, tail) >= 6.0 {
                        let new_id = self.doc.mutate_armature(arm_idx, |a| {
                            let n = a.bones.len() + 1;
                            a.add_bone(format!("Hueso {n}"), parent, head, tail)
                        });
                        if let Some(id) = new_id {
                            self.ui.bone.selected_bone = Some(id);
                        }
                    }
                } else {
                    self.doc.commit_armature_gesture();
                }
            }
        }
    }

    pub(crate) fn bone_shortcuts(&mut self, ctx: &egui::Context) {
        if self.tool_mode != ToolMode::Bone {
            return;
        }
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if esc {
            self.ui.bone.selected_bone = None;
            return;
        }
        if self.doc.active_armature.is_none() || self.ui.bone.selected_bone.is_none() {
            return;
        }
        let del = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
        });
        if del {
            if let (Some(arm_idx), Some(bid)) = (self.doc.active_armature, self.ui.bone.selected_bone) {
                self.doc.mutate_armature(arm_idx, |a| a.delete_bone(bid));
                self.ui.bone.selected_bone = None;
            }
        }
    }

    pub(crate) fn bone_overlay(&self, painter: &Painter, cv: CanvasView) {
        let to_scr = |p: [f32; 2]| self.to_screen(cv, pos2(p[0], p[1]));
        let only_active = self.tool_mode != ToolMode::Bone;
        for (ai, arm) in self.doc.armatures.iter().enumerate() {
            if !arm.visible {
                continue;
            }
            if only_active {
                continue;
            }
            let is_active_arm = self.doc.active_armature == Some(ai);
            let wt = arm.world_transforms(self.doc.frame);
            for b in &arm.bones {
                let Some(bw) = wt.get(&b.id) else { continue };
                let h = to_scr(bw.pose_head);
                let t = to_scr(bw.pose_tail);
                let dir = t - h;
                let len = dir.length().max(1.0);
                let perp = vec2(-dir.y / len, dir.x / len);
                let w = (len * 0.14).clamp(4.0, 12.0);
                let mid = h + dir * 0.22;
                let selected = is_active_arm && self.ui.bone.selected_bone == Some(b.id);
                let fill = if selected {
                    pal::ACCENT_LAVENDER().gamma_multiply(0.55)
                } else if b.bound_layer.is_some() {
                    Color32::from_rgba_unmultiplied(90, 210, 150, 95)
                } else {
                    Color32::from_rgba_unmultiplied(210, 220, 240, 75)
                };
                let stroke = Stroke::new(if selected { 1.8 } else { 1.1 }, if selected { Color32::WHITE } else { Color32::from_black_alpha(200) });
                painter.add(egui::Shape::convex_polygon(vec![h, mid + perp * w, t, mid - perp * w], fill, stroke));
                painter.circle_filled(h, 4.0, if selected { Color32::WHITE } else { Color32::from_gray(230) });
                painter.circle_stroke(h, 4.0, Stroke::new(1.0, Color32::BLACK));
                painter.circle_filled(t, 3.5, if selected { pal::HIGHLIGHT() } else { Color32::from_gray(200) });
                painter.circle_stroke(t, 3.5, Stroke::new(1.0, Color32::BLACK));
            }
        }
        if let Some(BoneDrag::Create { head, tail, .. }) = &self.ui.bone.drag {
            let h = to_scr(*head);
            let t = to_scr(*tail);
            painter.line_segment([h, t], Stroke::new(2.0, pal::ACCENT_LAVENDER()));
            painter.circle_filled(h, 4.0, Color32::WHITE);
            painter.circle_filled(t, 4.0, pal::ACCENT_LAVENDER());
        }
    }
}
