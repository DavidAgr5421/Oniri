//! Gizmo de movimiento en el lienzo (fase 5b/6): posición, escala, giro, ancla,
//! trayectoria de movimiento y marco de cámara 2D.

use super::prelude::*;
use crate::document::{motion_eval, Mat2D, MotionState, MAX_FRAME, MIN_START_FRAME};
use egui::{pos2, vec2, Color32, CursorIcon, Painter, Pos2, Rect, Stroke};

#[derive(Clone, Copy)]
enum MotionDrag {
    Move { start: [f32; 2], orig_pos: [f32; 2] },
    Anchor { start: [f32; 2], orig_anchor: [f32; 2], orig_pos: [f32; 2], orig_rot: f32, orig_scale: [f32; 2] },
    Scale { center: [f32; 2], start_dist: f32, orig_scale: [f32; 2] },
    Rotate { center: [f32; 2], start_angle: f32, orig_rot: f32 },
}

pub(crate) struct MotionUi {
    /// Modo "Objeto" en el lienzo para animar posición/escala/giro/ancla con claves.
    pub active: bool,
    /// Auto-clave al mover entre claves existentes.
    pub auto_key: bool,
    /// Editar la pista de cámara 2D en lugar de la capa activa.
    pub edit_camera: bool,
    /// Mostrar trayectoria punteada entre claves.
    pub show_path: bool,
    drag: Option<MotionDrag>,
}

impl Default for MotionUi {
    fn default() -> Self {
        Self {
            active: false,
            auto_key: false,
            edit_camera: false,
            show_path: true,
            drag: None,
        }
    }
}

impl MotionUi {
    pub(super) fn reset_document(&mut self) {
        self.drag = None;
    }
}

fn dist2(a: Pos2, b: Pos2) -> f32 {
    (a - b).length()
}

fn point_in_quad(p: Pos2, q: &[Pos2; 4]) -> bool {
    let mut pos = 0;
    let mut neg = 0;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        if cross > 0.0 {
            pos += 1;
        } else if cross < 0.0 {
            neg += 1;
        }
    }
    pos == 0 || neg == 0
}

fn target_bounds(doc: &Document, edit_camera: bool) -> [f32; 4] {
    if edit_camera {
        let r = doc.meta().guides.output_frame.unwrap_or([0, 0, doc.width, doc.height]);
        return [r[0] as f32, r[1] as f32, r[2] as f32, r[3] as f32];
    }
    let b = doc
        .active_layer()
        .and_then(|l| l.surface(doc.frame))
        .and_then(|s| s.tile_bounds())
        .unwrap_or([0, 0, doc.width, doc.height]);
    [b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32]
}

impl OniriApp {
    fn motion_target_state(&self) -> (MotionState, Mat2D) {
        let f = self.doc.frame;
        if self.ui.motion.edit_camera {
            let s = self.doc.camera.state_at(self.doc.width, self.doc.height, f);
            let m = self.doc.camera.frame_matrix(self.doc.width, self.doc.height, f);
            (s, m)
        } else {
            let i = self.doc.active;
            let s = self.doc.layers.get(i).map_or(MotionState::IDENTITY, |l| motion_eval(&l.motion, f));
            let apply_cam = self.doc.camera.enabled && self.doc.camera.preview;
            let m = self.doc.layer_display_matrix(i, f, apply_cam);
            (s, m)
        }
    }

    fn motion_target_corners_screen(&self, cv: CanvasView) -> ([Pos2; 4], Pos2, Pos2) {
        let b = target_bounds(&self.doc, self.ui.motion.edit_camera);
        let (s, m) = self.motion_target_state();
        let corners_doc = [
            m.apply([b[0], b[1]]),
            m.apply([b[2], b[1]]),
            m.apply([b[2], b[3]]),
            m.apply([b[0], b[3]]),
        ];
        let corners = corners_doc.map(|p| self.to_screen(cv, pos2(p[0], p[1])));
        let anchor_world = [s.anchor[0] + s.pos[0], s.anchor[1] + s.pos[1]];
        let anchor_doc = if self.ui.motion.edit_camera {
            anchor_world
        } else {
            // Si tiene padre, mostrar el ancla transformada por los ancestros.
            let apply_cam = self.doc.camera.enabled && self.doc.camera.preview;
            let full = self.doc.layer_display_matrix(self.doc.active, self.doc.frame, apply_cam);
            let local = Mat2D::from_motion(s);
            let parent = local.inverse().map_or(Mat2D::IDENTITY, |linv| Mat2D::mul(full, linv));
            parent.apply(anchor_world)
        };
        let anchor_s = self.to_screen(cv, pos2(anchor_doc[0], anchor_doc[1]));
        let top_mid = pos2((corners[0].x + corners[1].x) * 0.5, (corners[0].y + corners[1].y) * 0.5);
        let up = (top_mid - pos2((corners[2].x + corners[3].x) * 0.5, (corners[2].y + corners[3].y) * 0.5)).normalized();
        let rot_handle = if up.length_sq() > 0.1 { top_mid + up * 24.0 } else { top_mid - vec2(0.0, 24.0) };
        (corners, anchor_s, rot_handle)
    }

    /// Superposición de cámara 2D (cuando está activa) y gizmo + trayectoria de movimiento.
    pub(crate) fn motion_overlay(&self, painter: &Painter, cv: CanvasView) {
        // Marco de cámara 2D visible cuando la cámara está activa y no estamos en vista previa.
        if self.doc.camera.enabled && !self.doc.camera.preview {
            let out = self.doc.meta().guides.output_frame;
            let cs = self.doc.camera.frame_corners(self.doc.width, self.doc.height, out, self.doc.frame);
            let pts: Vec<Pos2> = cs.iter().map(|p| self.to_screen(cv, pos2(p[0], p[1]))).collect();
            let cam_col = Color32::from_rgb(70, 215, 235);
            painter.add(egui::Shape::closed_line(pts.clone(), Stroke::new(2.2_f32, Color32::from_black_alpha(150))));
            painter.add(egui::Shape::closed_line(pts.clone(), Stroke::new(1.3_f32, cam_col)));
            painter.text(
                pts[0] + vec2(6.0, -8.0),
                egui::Align2::LEFT_BOTTOM,
                "Cámara 2D",
                egui::FontId::proportional(10.5),
                cam_col,
            );
        }

        if !self.ui.motion.active {
            return;
        }

        let accent = if self.ui.motion.edit_camera {
            Color32::from_rgb(70, 215, 235)
        } else {
            pal::ACCENT_LAVENDER()
        };

        // Trayectoria de movimiento (puntos por frame + rombos en claves).
        if self.ui.motion.show_path {
            let map = if self.ui.motion.edit_camera {
                &self.doc.camera.motion
            } else if let Some(l) = self.doc.active_layer() {
                &l.motion
            } else {
                return;
            };
            if map.len() >= 2 {
                let f0 = *map.keys().next().unwrap();
                let f1 = *map.keys().next_back().unwrap();
                let lo = f0.max(MIN_START_FRAME);
                let hi = f1.min(lo + 300).min(MAX_FRAME);
                let mut pts = Vec::new();
                for f in lo..=hi {
                    let s = motion_eval(map, f);
                    let sp = self.to_screen(cv, pos2(s.anchor[0] + s.pos[0], s.anchor[1] + s.pos[1]));
                    pts.push((f, sp, map.contains_key(&f)));
                }
                let line: Vec<Pos2> = pts.iter().map(|p| p.1).collect();
                painter.add(egui::Shape::line(line, Stroke::new(1.2_f32, accent.gamma_multiply(0.55))));
                for (f, sp, is_key) in pts {
                    if is_key {
                        let r = 5.0;
                        let fill = if f == self.doc.frame { pal::HIGHLIGHT() } else { accent };
                        painter.add(egui::Shape::convex_polygon(
                            vec![pos2(sp.x, sp.y - r), pos2(sp.x + r, sp.y), pos2(sp.x, sp.y + r), pos2(sp.x - r, sp.y)],
                            fill,
                            Stroke::new(1.0_f32, Color32::BLACK),
                        ));
                    } else {
                        painter.circle_filled(sp, 1.8, accent.gamma_multiply(0.8));
                    }
                }
            }
        }

        let (corners, anchor_s, rot_handle) = self.motion_target_corners_screen(cv);
        let top_mid = pos2((corners[0].x + corners[1].x) * 0.5, (corners[0].y + corners[1].y) * 0.5);
        painter.add(egui::Shape::closed_line(corners.to_vec(), Stroke::new(2.0_f32, Color32::from_black_alpha(150))));
        painter.add(egui::Shape::closed_line(corners.to_vec(), Stroke::new(1.2_f32, accent)));
        painter.line_segment([top_mid, rot_handle], Stroke::new(1.2_f32, accent));
        painter.circle_filled(rot_handle, 5.0, accent);
        painter.circle_stroke(rot_handle, 5.0, Stroke::new(1.0_f32, Color32::BLACK));
        for c in corners {
            painter.rect_filled(Rect::from_center_size(c, vec2(8.0, 8.0)), 1.5, accent);
            painter.rect_stroke(Rect::from_center_size(c, vec2(8.0, 8.0)), 1.5, Stroke::new(1.0_f32, Color32::BLACK), egui::StrokeKind::Inside);
        }
        // Ancla (pivote).
        painter.circle_stroke(anchor_s, 6.5, Stroke::new(2.0_f32, Color32::BLACK));
        painter.circle_stroke(anchor_s, 6.5, Stroke::new(1.4_f32, pal::HIGHLIGHT()));
        painter.line_segment([anchor_s - vec2(9.0, 0.0), anchor_s + vec2(9.0, 0.0)], Stroke::new(1.0_f32, pal::HIGHLIGHT()));
        painter.line_segment([anchor_s - vec2(0.0, 9.0), anchor_s + vec2(0.0, 9.0)], Stroke::new(1.0_f32, pal::HIGHLIGHT()));
    }

    /// Entrada del gizmo de movimiento en el lienzo. Devuelve `true` si captura la entrada.
    pub(crate) fn motion_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) -> bool {
        if !self.ui.motion.active {
            return false;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if self.ui.motion.drag.take().is_some() {
                self.doc.motion_close();
                self.doc.camera_close();
            } else {
                self.ui.motion.active = false;
            }
            return true;
        }

        let (pressed, down, latest) = ctx.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.pointer.latest_pos(),
            )
        });
        let (corners, anchor_s, rot_handle) = self.motion_target_corners_screen(cv);

        if let Some(pos) = latest {
            if response.hovered() && self.ui.motion.drag.is_none() {
                if dist2(pos, anchor_s) < 11.0 || dist2(pos, rot_handle) < 11.0 || corners.iter().any(|c| dist2(pos, *c) < 11.0) {
                    ctx.set_cursor_icon(CursorIcon::Grab);
                } else if point_in_quad(pos, &corners) {
                    ctx.set_cursor_icon(CursorIcon::Move);
                }
            }
        }

        if pressed && response.hovered() {
            if let Some(sp) = latest {
                // Clic en un rombo de la trayectoria: salta a ese frame.
                if self.ui.motion.show_path && dist2(sp, anchor_s) >= 10.0 {
                    let hit_frame = {
                        let map = if self.ui.motion.edit_camera {
                            Some(&self.doc.camera.motion)
                        } else {
                            self.doc.active_layer().map(|l| &l.motion)
                        };
                        map.and_then(|m| {
                            m.iter().find_map(|(&f, k)| {
                                let p = self.to_screen(cv, pos2(k.anchor[0] + k.pos[0], k.anchor[1] + k.pos[1]));
                                (dist2(sp, p) < 9.0).then_some(f)
                            })
                        })
                    };
                    if let Some(f) = hit_frame {
                        self.set_frame(f);
                        return true;
                    }
                }

                let dp = self.to_doc(cv, sp);
                let (s, _) = self.motion_target_state();
                let center = [s.anchor[0] + s.pos[0], s.anchor[1] + s.pos[1]];
                if dist2(sp, anchor_s) < 11.0 {
                    self.ui.motion.drag = Some(MotionDrag::Anchor {
                        start: [dp.x, dp.y],
                        orig_anchor: s.anchor,
                        orig_pos: s.pos,
                        orig_rot: s.rot,
                        orig_scale: s.scale,
                    });
                } else if dist2(sp, rot_handle) < 11.0 {
                    let a0 = (dp.y - center[1]).atan2(dp.x - center[0]);
                    self.ui.motion.drag = Some(MotionDrag::Rotate { center, start_angle: a0, orig_rot: s.rot });
                } else if corners.iter().any(|c| dist2(sp, *c) < 11.0) {
                    let d0 = ((dp.x - center[0]).powi(2) + (dp.y - center[1]).powi(2)).sqrt().max(4.0);
                    self.ui.motion.drag = Some(MotionDrag::Scale { center, start_dist: d0, orig_scale: s.scale });
                } else if point_in_quad(sp, &corners) {
                    self.ui.motion.drag = Some(MotionDrag::Move { start: [dp.x, dp.y], orig_pos: s.pos });
                }
            }
        }

        if let Some(drag) = self.ui.motion.drag {
            if !down {
                self.ui.motion.drag = None;
                self.doc.motion_close();
                self.doc.camera_close();
                return true;
            }
            if let Some(sp) = latest {
                let dp = self.to_doc(cv, sp);
                let frame = self.doc.frame;
                let edit_cam = self.ui.motion.edit_camera;
                if !edit_cam {
                    let Some(l) = self.doc.active_layer() else {
                        self.ui.motion.drag = None;
                        return true;
                    };
                    if l.paper.is_some() {
                        self.status_msg = "El papel no admite claves de movimiento".into();
                        self.ui.motion.drag = None;
                        return true;
                    }
                    let id = l.id;
                    let has_key = l.motion.contains_key(&frame);
                    let empty = l.motion.is_empty();
                    if !has_key && (empty || self.ui.motion.auto_key) {
                        if let Err(e) = self.doc.motion_add_key(id, frame) {
                            self.status_msg = e.into();
                            self.ui.motion.drag = None;
                            return true;
                        }
                    } else if !has_key {
                        self.status_msg = "Sin clave en este frame: activa Auto-clave o añade una clave".into();
                        return true;
                    }
                }

                let shift = ctx.input(|i| i.modifiers.shift);
                let apply = |k: &mut crate::document::MotionKey| match drag {
                    MotionDrag::Move { start, orig_pos } => {
                        k.pos = [orig_pos[0] + (dp.x - start[0]), orig_pos[1] + (dp.y - start[1])];
                    }
                    MotionDrag::Anchor { start, orig_anchor, orig_pos, orig_rot, orig_scale } => {
                        let dx = dp.x - start[0];
                        let dy = dp.y - start[1];
                        k.anchor = [orig_anchor[0] + dx, orig_anchor[1] + dy];
                        let (sn, cs) = orig_rot.sin_cos();
                        let lx = cs * orig_scale[0] * dx - sn * orig_scale[1] * dy;
                        let ly = sn * orig_scale[0] * dx + cs * orig_scale[1] * dy;
                        k.pos = [orig_pos[0] + lx - dx, orig_pos[1] + ly - dy];
                    }
                    MotionDrag::Scale { center, start_dist, orig_scale } => {
                        let d = ((dp.x - center[0]).powi(2) + (dp.y - center[1]).powi(2)).sqrt().max(1.0);
                        let factor = (d / start_dist).clamp(0.05, 50.0);
                        // En cámara 2D, agrandar el cuadro equivale a alejar el zoom (1/factor).
                        let f = if edit_cam { 1.0 / factor } else { factor };
                        k.scale = [orig_scale[0] * f, orig_scale[1] * f];
                    }
                    MotionDrag::Rotate { center, start_angle, orig_rot } => {
                        let a = (dp.y - center[1]).atan2(dp.x - center[0]);
                        let mut da = a - start_angle;
                        while da > std::f32::consts::PI {
                            da -= std::f32::consts::TAU;
                        }
                        while da < -std::f32::consts::PI {
                            da += std::f32::consts::TAU;
                        }
                        let mut rot = orig_rot + da;
                        if shift {
                            let step = 15.0_f32.to_radians();
                            rot = (rot / step).round() * step;
                        }
                        k.rot = rot;
                    }
                };

                if edit_cam {
                    self.doc.camera_edit_key(frame, apply);
                } else if let Some(id) = self.doc.active_layer().map(|l| l.id) {
                    self.doc.motion_edit_key(id, frame, apply);
                }
            }
            ctx.request_repaint();
            return true;
        }
        true
    }
}
