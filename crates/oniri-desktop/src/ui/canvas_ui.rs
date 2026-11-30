//! Operaciones de lienzo (Edición › Lienzo): tamaño del lienzo, resolución de imagen,
//! recortar a la selección, rotar y voltear. Lógica en `document/canvas_ops.rs`.
use super::prelude::*;
use crate::document::ResampleMode;
use egui::{vec2, Sense};

/// Diálogo "Tamaño del lienzo".
struct SizeDlg {
    w: u32,
    h: u32,
    lock: bool,
    aspect: f32,
    /// Ancla (-1/0/1, -1/0/1): izquierda-centro-derecha, arriba-medio-abajo.
    anchor: (i32, i32),
}

/// Diálogo "Cambiar resolución de imagen".
struct ResDlg {
    w: u32,
    h: u32,
    pct: f32,
    by_pct: bool,
    keep: bool,
    aspect: f32,
    mode: ResampleMode,
}

#[derive(Default)]
pub(crate) struct CanvasUi {
    size: Option<SizeDlg>,
    res: Option<ResDlg>,
}

fn menu_item(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(enabled, egui::Button::new(label))
}

fn mode_name(m: ResampleMode) -> &'static str {
    match m {
        ResampleMode::Nearest => "Vecino más cercano",
        ResampleMode::Bilinear => "Bilineal",
        ResampleMode::Bicubic => "Bicúbico",
        ResampleMode::Lanczos => "Lanczos",
    }
}

const MAX_SIDE: u32 = 16384;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

fn size_ok(w: u32, h: u32, min: u32) -> bool {
    (min..=MAX_SIDE).contains(&w) && (min..=MAX_SIDE).contains(&h) && w as u64 * h as u64 <= MAX_PIXELS
}

/// Cuadrícula 3×3 de ancla: punto = ancla actual; flechas = hacia dónde crece el lienzo.
fn anchor_grid(ui: &mut egui::Ui, anchor: &mut (i32, i32)) {
    let cell = 24.0;
    let gap = 2.0;
    let total = cell * 3.0 + gap * 2.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, total), Sense::hover());
    let painter = ui.painter_at(rect);
    for gy in -1..=1i32 {
        for gx in -1..=1i32 {
            let min = rect.min + vec2((gx + 1) as f32 * (cell + gap), (gy + 1) as f32 * (cell + gap));
            let r = egui::Rect::from_min_size(min, vec2(cell, cell));
            let id = ui.id().with(("anchor", gx, gy));
            let resp = ui.interact(r, id, Sense::click());
            let selected = (gx, gy) == *anchor;
            let fill = if selected {
                pal::ACTIVE_FILL()
            } else if resp.hovered() {
                pal::BG_HOVER()
            } else {
                pal::BG_PANEL()
            };
            let border = if selected { pal::ACTIVE_BORDER() } else { pal::BORDER() };
            painter.rect(r, egui::CornerRadius::same(3), fill, egui::Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
            let c = r.center();
            if selected {
                painter.circle_filled(c, 4.0, pal::ACCENT_LAVENDER());
            } else {
                // Flecha desde el ancla hacia esta celda.
                let (dx, dy) = ((gx - anchor.0).signum() as f32, (gy - anchor.1).signum() as f32);
                let dir = vec2(dx, dy).normalized();
                let col = pal::TEXT_DIM();
                let tip = c + dir * 5.5;
                let tail = c - dir * 5.5;
                let st = egui::Stroke::new(1.3_f32, col);
                painter.line_segment([tail, tip], st);
                let perp = vec2(-dir.y, dir.x);
                painter.line_segment([tip, tip - dir * 4.0 + perp * 3.0], st);
                painter.line_segment([tip, tip - dir * 4.0 - perp * 3.0], st);
            }
            if resp.clicked() {
                *anchor = (gx, gy);
            }
        }
    }
}

impl OniriApp {
    /// Tras una operación de lienzo: refit de la vista, textura y búferes por tamaño nuevos.
    fn finish_canvas_op(&mut self, name: &str, t0: std::time::Instant, r: Result<(), &'static str>) {
        match r {
            Ok(()) => {
                self.canvas_texture = None;
                self.upload_scratch = Vec::new();
                self.viewport_initialized = false;
                self.status_msg = format!(
                    "{name}: {}×{} px en {:.0} ms",
                    self.doc.width,
                    self.doc.height,
                    t0.elapsed().as_secs_f32() * 1000.0
                );
            }
            Err(e) => self.status_msg = e.into(),
        }
    }

    fn run_canvas_op(&mut self, name: &str, op: impl FnOnce(&mut Document) -> Result<(), &'static str>) {
        let t0 = std::time::Instant::now();
        let r = op(&mut self.doc);
        self.finish_canvas_op(name, t0, r);
    }

    pub(crate) fn menu_canvas(&mut self, ui: &mut egui::Ui) {
        let busy = self.doc.is_transforming() || self.doc.is_stroking();
        if menu_item(ui, "Tamaño del lienzo…", !busy).clicked() {
            let (w, h) = (self.doc.width, self.doc.height);
            self.ui.canvas.size = Some(SizeDlg { w, h, lock: false, aspect: w as f32 / h as f32, anchor: (0, 0) });
            ui.close_menu();
        }
        if menu_item(ui, "Cambiar resolución de imagen…", !busy).clicked() {
            let (w, h) = (self.doc.width, self.doc.height);
            self.ui.canvas.res =
                Some(ResDlg { w, h, pct: 100.0, by_pct: false, keep: true, aspect: w as f32 / h as f32, mode: ResampleMode::Bilinear });
            ui.close_menu();
        }
        if menu_item(ui, "Recortar a la selección", !busy && self.doc.has_selection()).clicked() {
            self.run_canvas_op("Recortar", |d| d.crop_to_selection());
            ui.close_menu();
        }
        ui.separator();
        if menu_item(ui, "Rotar lienzo 90° a la derecha", !busy).clicked() {
            self.run_canvas_op("Rotar lienzo", |d| d.rotate_canvas(1));
            ui.close_menu();
        }
        if menu_item(ui, "Rotar lienzo 90° a la izquierda", !busy).clicked() {
            self.run_canvas_op("Rotar lienzo", |d| d.rotate_canvas(-1));
            ui.close_menu();
        }
        if menu_item(ui, "Rotar lienzo 180°", !busy).clicked() {
            self.run_canvas_op("Rotar lienzo", |d| d.rotate_canvas(2));
            ui.close_menu();
        }
        ui.separator();
        if menu_item(ui, "Voltear lienzo horizontalmente", !busy).clicked() {
            self.run_canvas_op("Voltear lienzo", |d| d.flip_canvas(true));
            ui.close_menu();
        }
        if menu_item(ui, "Voltear lienzo verticalmente", !busy).clicked() {
            self.run_canvas_op("Voltear lienzo", |d| d.flip_canvas(false));
            ui.close_menu();
        }
    }

    /// Dibuja los diálogos abiertos (se llama cada frame).
    pub(crate) fn canvas_window(&mut self, ctx: &egui::Context) {
        self.canvas_size_window(ctx);
        self.canvas_res_window(ctx);
    }

    fn canvas_size_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.ui.canvas.size.take() else { return };
        let (cw, ch) = (self.doc.width, self.doc.height);
        let (mut accept, mut cancel) = (false, false);
        egui::Window::new("Tamaño del lienzo").collapsible(false).resizable(false).show(ctx, |ui| {
            egui::Grid::new("canvas_size_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                ui.label("Ancho");
                let rw = ui.add(egui::DragValue::new(&mut d.w).range(1..=MAX_SIDE).speed(1.0).suffix(" px"));
                ui.end_row();
                ui.label("Alto");
                let rh = ui.add(egui::DragValue::new(&mut d.h).range(1..=MAX_SIDE).speed(1.0).suffix(" px"));
                ui.end_row();
                if d.lock {
                    if rw.changed() {
                        d.h = ((d.w as f32 / d.aspect).round() as u32).clamp(1, MAX_SIDE);
                    } else if rh.changed() {
                        d.w = ((d.h as f32 * d.aspect).round() as u32).clamp(1, MAX_SIDE);
                    }
                }
            });
            if ui.checkbox(&mut d.lock, "Mantener proporción").changed() && d.lock {
                d.aspect = cw as f32 / ch as f32;
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Ancla del contenido").color(pal::TEXT_DIM()).size(11.0));
            anchor_grid(ui, &mut d.anchor);
            ui.add_space(4.0);
            let ok = size_ok(d.w, d.h, 1);
            let txt = format!("Actual: {cw} × {ch} px  →  Nuevo: {} × {} px", d.w, d.h);
            ui.label(egui::RichText::new(txt).color(pal::TEXT()).size(11.0));
            if !ok {
                ui.label(egui::RichText::new("Tamaño fuera de límites (máx. 16384 px por lado, 64 Mpx)").color(pal::TEXT_DIM()).size(11.0));
            } else if d.w < cw || d.h < ch {
                ui.label(egui::RichText::new("Se recortará lo que quede fuera del lienzo").color(pal::TEXT_DIM()).size(11.0));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                accept = ui.add_enabled(ok, egui::Button::new("Aceptar")).clicked();
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if accept {
            self.run_canvas_op("Tamaño del lienzo", |doc| doc.resize_canvas(d.w, d.h, d.anchor));
        } else if !cancel {
            self.ui.canvas.size = Some(d);
        }
    }

    fn canvas_res_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.ui.canvas.res.take() else { return };
        let (cw, ch) = (self.doc.width, self.doc.height);
        let (mut accept, mut cancel) = (false, false);
        egui::Window::new("Cambiar resolución de imagen").collapsible(false).resizable(false).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut d.by_pct, false, "Píxeles");
                ui.selectable_value(&mut d.by_pct, true, "Porcentaje");
            });
            egui::Grid::new("canvas_res_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                if d.by_pct {
                    ui.label("Escala");
                    if ui.add(egui::DragValue::new(&mut d.pct).range(1.0..=1600.0).speed(0.5).suffix(" %")).changed() {
                        d.w = ((cw as f32 * d.pct / 100.0).round() as u32).max(1);
                        d.h = ((ch as f32 * d.pct / 100.0).round() as u32).max(1);
                    }
                    ui.end_row();
                } else {
                    ui.label("Ancho");
                    let rw = ui.add(egui::DragValue::new(&mut d.w).range(16..=MAX_SIDE).speed(1.0).suffix(" px"));
                    ui.end_row();
                    ui.label("Alto");
                    let rh = ui.add(egui::DragValue::new(&mut d.h).range(16..=MAX_SIDE).speed(1.0).suffix(" px"));
                    ui.end_row();
                    if d.keep {
                        if rw.changed() {
                            d.h = ((d.w as f32 / d.aspect).round() as u32).clamp(16, MAX_SIDE);
                        } else if rh.changed() {
                            d.w = ((d.h as f32 * d.aspect).round() as u32).clamp(16, MAX_SIDE);
                        }
                    }
                    if rw.changed() || rh.changed() {
                        d.pct = d.w as f32 * 100.0 / cw as f32;
                    }
                }
            });
            if !d.by_pct {
                ui.checkbox(&mut d.keep, "Mantener proporción");
            }
            ui.horizontal(|ui| {
                ui.label("Interpolación");
                egui::ComboBox::from_id_salt("canvas_res_mode").selected_text(mode_name(d.mode)).show_ui(ui, |ui| {
                    for m in [ResampleMode::Nearest, ResampleMode::Bilinear, ResampleMode::Bicubic, ResampleMode::Lanczos] {
                        ui.selectable_value(&mut d.mode, m, mode_name(m));
                    }
                });
            });
            ui.add_space(4.0);
            let ok = size_ok(d.w, d.h, 16);
            ui.label(egui::RichText::new(format!("Actual: {cw} × {ch} px  →  Nuevo: {} × {} px", d.w, d.h)).color(pal::TEXT()).size(11.0));
            if !ok {
                ui.label(egui::RichText::new("Tamaño fuera de límites (16–16384 px por lado, 64 Mpx)").color(pal::TEXT_DIM()).size(11.0));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                accept = ui.add_enabled(ok, egui::Button::new("Aceptar")).clicked();
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if accept {
            self.run_canvas_op("Resolución de imagen", |doc| doc.change_resolution(d.w, d.h, d.mode));
        } else if !cancel {
            self.ui.canvas.res = Some(d);
        }
    }
}
