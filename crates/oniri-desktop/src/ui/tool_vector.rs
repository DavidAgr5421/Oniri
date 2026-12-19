//! Herramienta de corrección vectorial estilo Clip Studio Paint y opciones de pincel/borrador vectorial.
//!
//! Incluye:
//! - Objeto vectorial (seleccionar, mover, escalar, editar pincel/tamaño/color/opacidad/cierre/relleno)
//! - Punto de control (7 modos CSP: mover, añadir, eliminar, esquina/curva, ancho, opacidad, dividir)
//! - Pellizcar línea, Simplificar línea, Conectar líneas y Corregir ancho de línea
//! - Opciones de pincel vectorial (tolerancia de ajuste, imán vectorial) y borrador vectorial (3 modos)

use super::prelude::*;
use super::widgets;
use crate::document::vector::{
    adjust_point_opacity, adjust_point_width, apply_width_brush, connect_nearby_strokes, delete_point, dist2,
    fit_polyline_to_stroke, hit_control_point, hit_handle, hit_stroke, insert_point, move_handle, move_point,
    pinch_stroke, recompute_smooth_handles, simplify_stroke, split_stroke_at, toggle_corner, try_vector_magnet,
    eval_cubic, VectorDrawing, VectorEraserMode, WidthEditMode,
};
use crate::document::StrokeIntent;
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Stroke, Ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum VectorSubtool {
    #[default]
    SelectMove,
    ControlPoint,
    Pinch,
    Simplify,
    Connect,
    RedrawWidth,
}

impl VectorSubtool {
    pub const ALL: [(VectorSubtool, &'static str); 6] = [
        (Self::SelectMove, "Objeto vectorial"),
        (Self::ControlPoint, "Punto de control"),
        (Self::Pinch, "Pellizcar línea"),
        (Self::Simplify, "Simplificar línea"),
        (Self::Connect, "Conectar líneas"),
        (Self::RedrawWidth, "Corregir ancho"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(s, _)| *s == self).map_or("Vector", |(_, n)| *n)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ControlPointMode {
    #[default]
    Move,
    Add,
    Delete,
    Corner,
    Width,
    Opacity,
    Split,
}

impl ControlPointMode {
    pub const ALL: [(ControlPointMode, &'static str); 7] = [
        (Self::Move, "Mover punto"),
        (Self::Add, "Añadir punto"),
        (Self::Delete, "Eliminar punto"),
        (Self::Corner, "Alternar esquina"),
        (Self::Width, "Ajustar ancho"),
        (Self::Opacity, "Ajustar opacidad"),
        (Self::Split, "Dividir línea"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|(m, _)| *m == self).map_or("Mover", |(_, n)| *n)
    }
}

struct ActiveEdit {
    cel: Option<u32>,
    before: VectorDrawing,
    draft: VectorDrawing,
    last_doc: [f32; 2],
    start_doc: [f32; 2],
    kind: EditKind,
}

enum EditKind {
    MoveStroke(usize),
    MovePoint(usize, usize),
    MoveHandle(usize, usize, bool),
    AdjustWidth(usize, usize, f32),
    AdjustOpacity(usize, usize, f32),
    Pinch(usize),
    WidthBrush,
    Eraser,
    Simplify,
}

/// Estado de la herramienta vectorial y de las opciones vectoriales del pincel/borrador.
pub(crate) struct VectorUi {
    pub subtool: VectorSubtool,
    pub cp_mode: ControlPointMode,
    pub selected_stroke: Option<usize>,
    pub selected_point: Option<usize>,
    pub show_control_points: bool,
    // Parámetros de pincel vectorial
    pub fit_tolerance: f32,
    pub vector_magnet: bool,
    pub magnet_radius: f32,
    // Parámetros de borrador vectorial
    pub eraser_mode: VectorEraserMode,
    pub eraser_refer_all_layers: bool,
    // Parámetros de edición vectorial
    pub pinch_radius: f32,
    pub pinch_fix_ends: bool,
    pub simplify_tolerance: f32,
    pub connect_radius: f32,
    pub width_mode: WidthEditMode,
    pub width_radius: f32,
    pub width_amount: f32,
    // Sesión de edición activa
    active_edit: Option<ActiveEdit>,
    // Trazo vectorial libre en curso (pincel sobre capa vectorial)
    pub freehand_active: bool,
    pub freehand_cel: Option<u32>,
    pub freehand_before: Option<VectorDrawing>,
    pub freehand_samples: Vec<([f32; 2], f32)>,
    pub freehand_erase: bool,
    pub freehand_pending: Option<crate::document::PendingCel>,
}

impl Default for VectorUi {
    fn default() -> Self {
        Self {
            subtool: VectorSubtool::SelectMove,
            cp_mode: ControlPointMode::Move,
            selected_stroke: None,
            selected_point: None,
            show_control_points: false,
            fit_tolerance: 1.6,
            vector_magnet: true,
            magnet_radius: 12.0,
            eraser_mode: VectorEraserMode::UpToIntersection,
            eraser_refer_all_layers: false,
            pinch_radius: 48.0,
            pinch_fix_ends: true,
            simplify_tolerance: 3.0,
            connect_radius: 18.0,
            width_mode: WidthEditMode::Thicken,
            width_radius: 36.0,
            width_amount: 2.0,
            active_edit: None,
            freehand_active: false,
            freehand_cel: None,
            freehand_before: None,
            freehand_samples: Vec::new(),
            freehand_erase: false,
            freehand_pending: None,
        }
    }
}

impl OniriApp {
    /// ¿Hay un trazo o borrado vectorial a mano alzada en curso?
    pub(crate) fn is_vector_freehand_active(&self) -> bool {
        self.ui.vector.freehand_active
    }

    /// ¿El trazo vectorial libre en curso es un borrado?
    pub(crate) fn is_vector_freehand_erasing(&self) -> bool {
        self.ui.vector.freehand_active && self.ui.vector.freehand_erase
    }

    /// Añade una muestra ya en coordenadas locales de capa (desde el estabilizador / retraso de línea).
    pub(crate) fn vector_freehand_push_local(&mut self, local: [f32; 2], pressure: f32) {
        if !self.ui.vector.freehand_active || self.ui.vector.freehand_erase {
            return;
        }
        let last = self.ui.vector.freehand_samples.last().map(|&(p, _)| p);
        if last.is_none_or(|p| dist2(p, local) >= 1.2) {
            self.ui.vector.freehand_samples.push((local, pressure.clamp(0.05, 1.0)));
        }
    }

    /// Inicia un trazo de pincel o borrador vectorial cuando la capa activa es vectorial.
    pub(crate) fn vector_freehand_begin(&mut self, doc_pos: Pos2, pressure: f32, erase: bool) -> bool {
        if !self.doc.active_is_vector() || self.doc.editing_mask() {
            return false;
        }
        let local = self.doc.screen_doc_to_active_layer([doc_pos.x, doc_pos.y]);
        let intent = if erase { StrokeIntent::Erase } else { StrokeIntent::Paint };
        match self.doc.begin_vector_edit(intent) {
            Ok((cel, before, pending)) => {
                let eraser_mode = self.ui.vector.eraser_mode;
                self.ui.vector.freehand_active = true;
                self.ui.vector.freehand_cel = cel;
                self.ui.vector.freehand_before = Some(before.clone());
                self.ui.vector.freehand_samples.clear();
                self.ui.vector.freehand_erase = erase;
                self.ui.vector.freehand_pending = pending;
                if erase {
                    let radius = (self.brush_settings.size * 0.5).max(2.0);
                    let extra = self.collect_vector_obstacles();
                    let extra_refs: Vec<&VectorDrawing> = extra.iter().collect();
                    let mut draft = before;
                    if crate::document::vector::erase_vector(&mut draft, local, radius, eraser_mode, &extra_refs) {
                        self.doc.preview_vector_edit(cel, &draft);
                        self.ui.vector.freehand_samples.push((local, radius));
                        self.ui.vector.active_edit = Some(ActiveEdit {
                            cel,
                            before: self.ui.vector.freehand_before.clone().unwrap(),
                            draft,
                            last_doc: local,
                            start_doc: local,
                            kind: EditKind::Eraser,
                        });
                    }
                } else {
                    self.ui.vector.freehand_samples.push((local, pressure.clamp(0.05, 1.0)));
                }
                true
            }
            Err(_) => true,
        }
    }

    /// Añade muestras al trazo vectorial a mano alzada o al borrador vectorial.
    pub(crate) fn vector_freehand_move(&mut self, doc_pos: Pos2, pressure: f32) {
        if !self.ui.vector.freehand_active {
            return;
        }
        let local = self.doc.screen_doc_to_active_layer([doc_pos.x, doc_pos.y]);
        if self.ui.vector.freehand_erase {
            let radius = (self.brush_settings.size * 0.5).max(2.0);
            let extra = self.collect_vector_obstacles();
            let extra_refs: Vec<&VectorDrawing> = extra.iter().collect();
            let cel = self.ui.vector.freehand_cel;
            let mut draft = self
                .ui
                .vector
                .active_edit
                .as_ref()
                .map(|e| e.draft.clone())
                .or_else(|| self.ui.vector.freehand_before.clone())
                .unwrap_or_default();
            if crate::document::vector::erase_vector(&mut draft, local, radius, self.ui.vector.eraser_mode, &extra_refs) {
                self.doc.preview_vector_edit(cel, &draft);
                let before = self.ui.vector.freehand_before.clone().unwrap_or_default();
                self.ui.vector.active_edit = Some(ActiveEdit {
                    cel,
                    before,
                    draft,
                    last_doc: local,
                    start_doc: local,
                    kind: EditKind::Eraser,
                });
            }
        } else {
            let last = self.ui.vector.freehand_samples.last().map(|&(p, _)| p);
            if last.is_none_or(|p| dist2(p, local) >= 1.2) {
                self.ui.vector.freehand_samples.push((local, pressure.clamp(0.05, 1.0)));
            }
        }
    }

    /// Confirma el trazo o borrado vectorial a mano alzada con un solo paso de deshacer.
    pub(crate) fn vector_freehand_end(&mut self) {
        if !self.ui.vector.freehand_active {
            return;
        }
        let was_erase = self.ui.vector.freehand_erase;
        let cel = self.ui.vector.freehand_cel.take();
        let before = self.ui.vector.freehand_before.take();
        let pending = self.ui.vector.freehand_pending.take();
        let samples = std::mem::take(&mut self.ui.vector.freehand_samples);
        self.ui.vector.freehand_active = false;
        self.ui.vector.freehand_erase = false;

        if was_erase {
            if let Some(edit) = self.ui.vector.active_edit.take() {
                self.doc.commit_vector_edit(edit.cel, edit.before, edit.draft, pending);
            } else {
                self.doc.cancel_vector_edit(pending);
                self.doc.clear_vector_preview();
            }
            return;
        }

        let Some(before) = before else {
            self.doc.cancel_vector_edit(pending);
            return;
        };
        let color = [
            (self.brush_color[0] * 255.0).round() as u8,
            (self.brush_color[1] * 255.0).round() as u8,
            (self.brush_color[2] * 255.0).round() as u8,
            (self.brush_settings.opacity * 255.0).round().clamp(0.0, 255.0) as u8,
        ];
        let preset = self.brush_settings.preset;
        let base_size = self.brush_settings.size;
        let params = Some(self.brush_settings.params.clone());
        let tol = self.ui.vector.fit_tolerance;
        let magnet = self.ui.vector.vector_magnet;
        let magnet_r = self.ui.vector.magnet_radius;

        if let Some(mut stroke) = fit_polyline_to_stroke(&samples, tol, color, preset, base_size, params) {
            let mut after = before.clone();
            let merged = magnet && try_vector_magnet(&mut after, &mut stroke, magnet_r);
            if !merged {
                after.push_stroke(stroke);
            }
            self.ui.vector.selected_stroke = after.strokes.len().checked_sub(1);
            self.ui.vector.selected_point = None;
            self.doc.commit_vector_edit(cel, before, after, pending);
        } else {
            self.doc.cancel_vector_edit(pending);
        }
    }

    fn collect_vector_obstacles(&self) -> Vec<VectorDrawing> {
        if !self.ui.vector.eraser_refer_all_layers {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, l) in self.doc.layers.iter().enumerate() {
            if i == self.doc.active || !l.visible || !l.vector {
                continue;
            }
            let d = if l.animated {
                l.cel_at(self.doc.frame).and_then(|cid| l.cels.get(&cid)).and_then(|c| c.vector())
            } else {
                l.static_vector.as_ref()
            };
            if let Some(draw) = d {
                out.push(draw.clone());
            }
        }
        out
    }

    pub(super) fn vector_subtools(&mut self, ui: &mut Ui) {
        ui.vertical(|ui| {
            for (st, label) in VectorSubtool::ALL {
                let active = self.ui.vector.subtool == st;
                if ui.selectable_label(active, label).clicked() {
                    self.ui.vector.subtool = st;
                }
            }
        });
    }

    pub(super) fn vector_properties(&mut self, ui: &mut Ui) {
        let is_vec = self.doc.active_is_vector();
        if !is_vec {
            widgets::card_frame(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    widgets::pill_badge(ui, "RASTER", pal::TEXT_DIM(), pal::BG_INPUT());
                    ui.label(egui::RichText::new("Capa actual no vectorial").size(11.0).strong());
                });
                ui.add_space(4.0);
                widgets::hint(ui, "Crea una capa vectorial o usa «Pincel vectorial» (Mayús+B) para crearla automáticamente.");
                ui.add_space(6.0);
                if widgets::primary_button(ui, "Nueva capa vectorial").clicked() {
                    self.doc.add_vector_layer("Capa vectorial", false);
                }
                ui.add_space(4.0);
                if widgets::wide_button(ui, "Nueva animación vectorial").clicked() {
                    self.doc.add_vector_layer("Animación vectorial", true);
                }
            });
            return;
        }

        // Tarjeta de resumen estilo Rive/Moho.
        let stroke_count = self.doc.active_vector_drawing().map_or(0, |d| d.strokes.len());
        widgets::card_frame(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::pill_badge(ui, "VECTOR", Color32::from_rgb(100, 215, 225), pal::BG_INPUT());
                ui.label(egui::RichText::new(format!("{stroke_count} trazo(s)")).size(11.0).color(pal::TEXT()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mode_txt = if self.doc.active_layer().is_some_and(|l| l.animated) { "Animada" } else { "Estática" };
                    ui.label(egui::RichText::new(mode_txt).size(10.0).color(pal::TEXT_DIM()));
                });
            });
        });
        ui.add_space(2.0);

        let subtool = self.ui.vector.subtool;
        match subtool {
            VectorSubtool::SelectMove => {
                widgets::check(ui, &mut self.ui.vector.show_control_points, "Mostrar puntos de control");
                self.vector_selected_stroke_inspector(ui);
            }
            VectorSubtool::ControlPoint => {
                ui.label(egui::RichText::new("Modo de punto de control:").size(11.0).color(pal::TEXT_DIM()));
                for (m, label) in ControlPointMode::ALL {
                    if ui.selectable_label(self.ui.vector.cp_mode == m, label).clicked() {
                        self.ui.vector.cp_mode = m;
                    }
                }
                widgets::separator(ui);
                widgets::hint(ui, "Clic/arrastra sobre un trazo o punto de control. En «Esquina» los manejadores se mueven libres.");
            }
            VectorSubtool::Pinch => {
                widgets::num_slider(ui, "Radio", &mut self.ui.vector.pinch_radius, 8.0..=250.0, " px", 0);
                widgets::check(ui, &mut self.ui.vector.pinch_fix_ends, "Fijar extremos");
                widgets::hint(ui, "Arrastra cerca de una línea vectorial para deformarla suavemente.");
            }
            VectorSubtool::Simplify => {
                widgets::num_slider(ui, "Tolerancia", &mut self.ui.vector.simplify_tolerance, 0.5..=16.0, " px", 1);
                widgets::hint(ui, "Clic sobre un trazo para reducir sus puntos de control manteniendo la forma.");
            }
            VectorSubtool::Connect => {
                widgets::num_slider(ui, "Radio de unión", &mut self.ui.vector.connect_radius, 4.0..=80.0, " px", 0);
                widgets::hint(ui, "Clic cerca de dos extremos abiertos para unirlos en un único trazo.");
            }
            VectorSubtool::RedrawWidth => {
                widgets::select(ui, "Modo", "vec_w_mode", self.ui.vector.width_mode.name(), |ui| {
                    for m in WidthEditMode::ALL {
                        ui.selectable_value(&mut self.ui.vector.width_mode, m, m.name());
                    }
                });
                widgets::num_slider(ui, "Radio", &mut self.ui.vector.width_radius, 8.0..=200.0, " px", 0);
                let (range, unit) = match self.ui.vector.width_mode {
                    WidthEditMode::Scale => (0.5..=2.0, "×"),
                    WidthEditMode::Fixed => (0.5..=120.0, " px"),
                    _ => (0.2..=20.0, " px"),
                };
                widgets::num_slider(ui, "Cantidad", &mut self.ui.vector.width_amount, range, unit, 1);
                widgets::hint(ui, "Pasa sobre una línea vectorial para ajustar el grosor de sus puntos.");
            }
        }
    }

    fn vector_selected_stroke_inspector(&mut self, ui: &mut Ui) {
        let Some(si) = self.ui.vector.selected_stroke else {
            widgets::hint(ui, "Clic en una línea vectorial para seleccionarla, moverla o cambiar su pincel, color o relleno.");
            return;
        };
        let Some(draw) = self.doc.active_vector_drawing().cloned() else { return };
        let Some(st) = draw.strokes.get(si).cloned() else {
            self.ui.vector.selected_stroke = None;
            return;
        };
        widgets::separator(ui);
        ui.label(egui::RichText::new(format!("Trazo #{} · {} pts", st.id, st.points.len())).size(11.0).color(pal::TEXT()));

        let mut base_size = st.base_size;
        let size_changed = widgets::num_slider(ui, "Grosor base", &mut base_size, 0.5..=200.0, " px", 1).changed();
        let mut closed = st.closed;
        let closed_changed = widgets::check(ui, &mut closed, "Trazo cerrado").changed();

        let mut has_fill = st.fill.is_some();
        let mut fill_col = st.fill.unwrap_or([220, 220, 240, 255]);
        let fill_toggle = widgets::check(ui, &mut has_fill, "Relleno cerrado").changed();
        let mut fill_edit = false;
        if has_fill {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Color relleno").size(11.0).color(pal::TEXT_DIM()));
                let mut c = Color32::from_rgba_unmultiplied(fill_col[0], fill_col[1], fill_col[2], fill_col[3]);
                if ui.color_edit_button_srgba(&mut c).changed() {
                    fill_col = c.to_srgba_unmultiplied();
                    fill_edit = true;
                }
            });
        }

        let mut stroke_col = Color32::from_rgba_unmultiplied(st.color[0], st.color[1], st.color[2], st.color[3]);
        let mut col_edit = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Color trazo").size(11.0).color(pal::TEXT_DIM()));
            if ui.color_edit_button_srgba(&mut stroke_col).changed() {
                col_edit = true;
            }
        });

        let mut new_preset = st.preset;
        let mut preset_changed = false;
        widgets::select(ui, "Pincel", "vec_st_preset", new_preset.name(), |ui| {
            for p in BrushPreset::ALL {
                if !p.is_eraser() && ui.selectable_value(&mut new_preset, p, p.name()).clicked() {
                    preset_changed = true;
                }
            }
        });

        let delete_clicked = ui.button("Eliminar trazo").clicked();

        if size_changed || closed_changed || fill_toggle || fill_edit || col_edit || preset_changed || delete_clicked {
            if let Ok((cel, before, _)) = self.doc.begin_vector_edit(StrokeIntent::Modify) {
                let mut after = before.clone();
                if delete_clicked {
                    if si < after.strokes.len() {
                        after.strokes.remove(si);
                        self.ui.vector.selected_stroke = None;
                        self.ui.vector.selected_point = None;
                        self.doc.commit_vector_edit(cel, before, after, None);
                    }
                } else if let Some(target) = after.strokes.get_mut(si) {
                    if size_changed {
                        let ratio = base_size / target.base_size.max(0.5);
                        target.base_size = base_size;
                        for p in &mut target.points {
                            p.width = (p.width * ratio).clamp(0.5, 400.0);
                        }
                    }
                    if closed_changed {
                        target.closed = closed;
                        recompute_smooth_handles(&mut target.points, closed);
                    }
                    if fill_toggle || fill_edit {
                        target.fill = if has_fill { Some(fill_col) } else { None };
                    }
                    if col_edit {
                        target.color = stroke_col.to_srgba_unmultiplied();
                    }
                    if preset_changed {
                        target.preset = new_preset;
                        target.params = None;
                    }
                    self.doc.commit_vector_edit(cel, before, after, None);
                }
            }
        }
    }

    /// Sección compacta mostrada dentro de las propiedades de Pincel vectorial / Goma vectorial.
    pub(super) fn vector_brush_section(&mut self, ui: &mut Ui, is_eraser: bool) {
        let show_vec = self.tool_mode == ToolMode::VectorBrush || (is_eraser && self.doc.active_is_vector());
        if !show_vec {
            return;
        }
        widgets::card_frame(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                widgets::pill_badge(ui, "VECTOR", Color32::from_rgb(100, 215, 225), pal::BG_INPUT());
                ui.label(egui::RichText::new(if is_eraser { "Borrador vectorial" } else { "Pincel vectorial" }).size(11.0).strong().color(pal::TEXT()));
            });
            ui.add_space(4.0);
            if is_eraser {
                widgets::select(ui, "Modo", "vec_erase_mode", self.ui.vector.eraser_mode.name(), |ui| {
                    for m in VectorEraserMode::ALL {
                        ui.selectable_value(&mut self.ui.vector.eraser_mode, m, m.name());
                    }
                });
                widgets::check(ui, &mut self.ui.vector.eraser_refer_all_layers, "Referir otras capas vectoriales");
            } else {
                widgets::num_slider(ui, "Ajuste de curva", &mut self.ui.vector.fit_tolerance, 0.4..=8.0, " px", 1);
                widgets::check(ui, &mut self.ui.vector.vector_magnet, "Imán vectorial (unir extremos)");
                if self.ui.vector.vector_magnet {
                    widgets::num_slider(ui, "Radio de imán", &mut self.ui.vector.magnet_radius, 4.0..=40.0, " px", 0);
                }
            }
        });
    }

    pub(crate) fn vector_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        if !self.doc.active_is_vector() {
            return;
        }
        let zoom = self.viewport.zoom.max(0.05);
        let hit_r = 9.0 / zoom;
        let ptr_doc = response.interact_pointer_pos().map(|p| {
            let d = self.to_doc(cv, p);
            self.doc.screen_doc_to_active_layer([d.x, d.y])
        });
        let pressed = response.drag_started_by(egui::PointerButton::Primary) || response.clicked();
        let down = ctx.input(|i| i.pointer.primary_down());

        if let Some(pos) = ptr_doc {
            if pressed && self.ui.vector.active_edit.is_none() {
                self.vector_begin_tool(pos, hit_r);
            }
            if down {
                self.vector_drag_tool(pos);
            }
        }
        if !down && self.ui.vector.active_edit.is_some() {
            self.vector_end_tool();
        }
    }

    fn vector_begin_tool(&mut self, pos: [f32; 2], hit_r: f32) {
        let Ok((cel, before, _)) = self.doc.begin_vector_edit(StrokeIntent::Modify) else { return };
        let sub = self.ui.vector.subtool;
        let cp_mode = self.ui.vector.cp_mode;
        match sub {
            VectorSubtool::SelectMove => {
                if let Some((si, pi)) = hit_control_point(&before, pos, hit_r) {
                    self.ui.vector.selected_stroke = Some(si);
                    self.ui.vector.selected_point = Some(pi);
                    self.ui.vector.active_edit = Some(ActiveEdit {
                        cel,
                        draft: before.clone(),
                        before,
                        last_doc: pos,
                        start_doc: pos,
                        kind: EditKind::MovePoint(si, pi),
                    });
                } else if let Some(si) = self.ui.vector.selected_stroke {
                    if let Some((pi, is_out)) = before.strokes.get(si).and_then(|s| hit_handle(s, pos, hit_r)) {
                        self.ui.vector.selected_point = Some(pi);
                        self.ui.vector.active_edit = Some(ActiveEdit {
                            cel,
                            draft: before.clone(),
                            before,
                            last_doc: pos,
                            start_doc: pos,
                            kind: EditKind::MoveHandle(si, pi, is_out),
                        });
                        return;
                    }
                    if let Some((hit_si, _, _)) = hit_stroke(&before, pos, hit_r) {
                        self.ui.vector.selected_stroke = Some(hit_si);
                        self.ui.vector.selected_point = None;
                        self.ui.vector.active_edit = Some(ActiveEdit {
                            cel,
                            draft: before.clone(),
                            before,
                            last_doc: pos,
                            start_doc: pos,
                            kind: EditKind::MoveStroke(hit_si),
                        });
                    } else {
                        self.ui.vector.selected_stroke = None;
                        self.ui.vector.selected_point = None;
                    }
                } else if let Some((si, _, _)) = hit_stroke(&before, pos, hit_r) {
                    self.ui.vector.selected_stroke = Some(si);
                    self.ui.vector.selected_point = None;
                    self.ui.vector.active_edit = Some(ActiveEdit {
                        cel,
                        draft: before.clone(),
                        before,
                        last_doc: pos,
                        start_doc: pos,
                        kind: EditKind::MoveStroke(si),
                    });
                }
            }
            VectorSubtool::ControlPoint => match cp_mode {
                ControlPointMode::Move => {
                    if let Some(si) = self.ui.vector.selected_stroke {
                        if let Some((pi, is_out)) = before.strokes.get(si).and_then(|s| hit_handle(s, pos, hit_r)) {
                            self.ui.vector.selected_point = Some(pi);
                            self.ui.vector.active_edit = Some(ActiveEdit {
                                cel,
                                draft: before.clone(),
                                before,
                                last_doc: pos,
                                start_doc: pos,
                                kind: EditKind::MoveHandle(si, pi, is_out),
                            });
                            return;
                        }
                    }
                    if let Some((si, pi)) = hit_control_point(&before, pos, hit_r) {
                        self.ui.vector.selected_stroke = Some(si);
                        self.ui.vector.selected_point = Some(pi);
                        self.ui.vector.active_edit = Some(ActiveEdit {
                            cel,
                            draft: before.clone(),
                            before,
                            last_doc: pos,
                            start_doc: pos,
                            kind: EditKind::MovePoint(si, pi),
                        });
                    }
                }
                ControlPointMode::Add => {
                    if let Some((si, seg, t)) = hit_stroke(&before, pos, hit_r) {
                        let mut after = before.clone();
                        if let Some(st) = after.strokes.get_mut(si) {
                            let idx = insert_point(st, seg, t);
                            self.ui.vector.selected_stroke = Some(si);
                            self.ui.vector.selected_point = idx;
                            self.doc.commit_vector_edit(cel, before, after, None);
                        }
                    }
                }
                ControlPointMode::Delete => {
                    if let Some((si, pi)) = hit_control_point(&before, pos, hit_r) {
                        let mut after = before.clone();
                        delete_point(&mut after, si, pi);
                        self.ui.vector.selected_point = None;
                        self.doc.commit_vector_edit(cel, before, after, None);
                    }
                }
                ControlPointMode::Corner => {
                    if let Some((si, pi)) = hit_control_point(&before, pos, hit_r) {
                        let mut after = before.clone();
                        if let Some(st) = after.strokes.get_mut(si) {
                            toggle_corner(st, pi);
                            self.ui.vector.selected_stroke = Some(si);
                            self.ui.vector.selected_point = Some(pi);
                            self.doc.commit_vector_edit(cel, before, after, None);
                        }
                    }
                }
                ControlPointMode::Width => {
                    if let Some((si, pi)) = hit_control_point(&before, pos, hit_r * 1.4) {
                        let w0 = before.strokes[si].points[pi].width;
                        self.ui.vector.selected_stroke = Some(si);
                        self.ui.vector.selected_point = Some(pi);
                        self.ui.vector.active_edit = Some(ActiveEdit {
                            cel,
                            draft: before.clone(),
                            before,
                            last_doc: pos,
                            start_doc: pos,
                            kind: EditKind::AdjustWidth(si, pi, w0),
                        });
                    }
                }
                ControlPointMode::Opacity => {
                    if let Some((si, pi)) = hit_control_point(&before, pos, hit_r * 1.4) {
                        let o0 = before.strokes[si].points[pi].opacity;
                        self.ui.vector.selected_stroke = Some(si);
                        self.ui.vector.selected_point = Some(pi);
                        self.ui.vector.active_edit = Some(ActiveEdit {
                            cel,
                            draft: before.clone(),
                            before,
                            last_doc: pos,
                            start_doc: pos,
                            kind: EditKind::AdjustOpacity(si, pi, o0),
                        });
                    }
                }
                ControlPointMode::Split => {
                    if let Some((si, seg, t)) = hit_stroke(&before, pos, hit_r) {
                        let mut after = before.clone();
                        if split_stroke_at(&mut after, si, seg, t) {
                            self.doc.commit_vector_edit(cel, before, after, None);
                        }
                    }
                }
            },
            VectorSubtool::Pinch => {
                if let Some((si, _, _)) = hit_stroke(&before, pos, self.ui.vector.pinch_radius) {
                    self.ui.vector.selected_stroke = Some(si);
                    self.ui.vector.active_edit = Some(ActiveEdit {
                        cel,
                        draft: before.clone(),
                        before,
                        last_doc: pos,
                        start_doc: pos,
                        kind: EditKind::Pinch(si),
                    });
                }
            }
            VectorSubtool::Simplify => {
                if let Some((si, _, _)) = hit_stroke(&before, pos, hit_r * 2.0) {
                    let mut after = before.clone();
                    if let Some(st) = after.strokes.get_mut(si) {
                        if simplify_stroke(st, self.ui.vector.simplify_tolerance) {
                            self.ui.vector.selected_stroke = Some(si);
                            self.doc.commit_vector_edit(cel, before, after, None);
                        }
                    }
                }
            }
            VectorSubtool::Connect => {
                let mut after = before.clone();
                if connect_nearby_strokes(&mut after, pos, self.ui.vector.connect_radius) {
                    self.doc.commit_vector_edit(cel, before, after, None);
                }
            }
            VectorSubtool::RedrawWidth => {
                let mut draft = before.clone();
                let changed = apply_width_brush(
                    &mut draft,
                    pos,
                    self.ui.vector.width_radius,
                    self.ui.vector.width_mode,
                    self.ui.vector.width_amount,
                );
                if changed {
                    self.doc.preview_vector_edit(cel, &draft);
                }
                self.ui.vector.active_edit = Some(ActiveEdit {
                    cel,
                    before,
                    draft,
                    last_doc: pos,
                    start_doc: pos,
                    kind: EditKind::WidthBrush,
                });
            }
        }
    }

    fn vector_drag_tool(&mut self, pos: [f32; 2]) {
        let Some(mut edit) = self.ui.vector.active_edit.take() else { return };
        let dx = pos[0] - edit.last_doc[0];
        let dy = pos[1] - edit.last_doc[1];
        if dx.abs() < 0.05 && dy.abs() < 0.05 {
            self.ui.vector.active_edit = Some(edit);
            return;
        }
        let mut dirty = false;
        match edit.kind {
            EditKind::MoveStroke(si) => {
                if let Some(st) = edit.draft.strokes.get_mut(si) {
                    for p in &mut st.points {
                        p.pos = [p.pos[0] + dx, p.pos[1] + dy];
                        p.handle_in = [p.handle_in[0] + dx, p.handle_in[1] + dy];
                        p.handle_out = [p.handle_out[0] + dx, p.handle_out[1] + dy];
                    }
                    dirty = true;
                }
            }
            EditKind::MovePoint(si, pi) => {
                if let Some(st) = edit.draft.strokes.get_mut(si) {
                    move_point(st, pi, [dx, dy]);
                    dirty = true;
                }
            }
            EditKind::MoveHandle(si, pi, is_out) => {
                if let Some(st) = edit.draft.strokes.get_mut(si) {
                    move_handle(st, pi, is_out, pos);
                    dirty = true;
                }
            }
            EditKind::AdjustWidth(si, pi, w0) => {
                if let Some(st) = edit.draft.strokes.get_mut(si) {
                    if let Some(p) = st.points.get_mut(pi) {
                        p.width = w0;
                    }
                    adjust_point_width(st, pi, (pos[0] - edit.start_doc[0]) * 0.4);
                    dirty = true;
                }
            }
            EditKind::AdjustOpacity(si, pi, o0) => {
                if let Some(st) = edit.draft.strokes.get_mut(si) {
                    if let Some(p) = st.points.get_mut(pi) {
                        p.opacity = o0;
                    }
                    adjust_point_opacity(st, pi, (pos[0] - edit.start_doc[0]) * 0.01);
                    dirty = true;
                }
            }
            EditKind::Pinch(si) => {
                edit.draft = edit.before.clone();
                if let Some(st) = edit.draft.strokes.get_mut(si) {
                    pinch_stroke(
                        st,
                        edit.start_doc,
                        [pos[0] - edit.start_doc[0], pos[1] - edit.start_doc[1]],
                        self.ui.vector.pinch_radius,
                        self.ui.vector.pinch_fix_ends,
                    );
                    dirty = true;
                }
            }
            EditKind::WidthBrush => {
                dirty = apply_width_brush(
                    &mut edit.draft,
                    pos,
                    self.ui.vector.width_radius,
                    self.ui.vector.width_mode,
                    self.ui.vector.width_amount,
                );
            }
            EditKind::Eraser | EditKind::Simplify => {}
        }
        edit.last_doc = pos;
        if dirty {
            self.doc.preview_vector_edit(edit.cel, &edit.draft);
        }
        self.ui.vector.active_edit = Some(edit);
    }

    fn vector_end_tool(&mut self) {
        let Some(edit) = self.ui.vector.active_edit.take() else { return };
        if edit.draft != edit.before {
            self.doc.commit_vector_edit(edit.cel, edit.before, edit.draft, None);
        } else {
            self.doc.clear_vector_preview();
        }
    }

    pub(crate) fn vector_shortcuts(&mut self, ctx: &egui::Context) {
        if self.tool_mode != ToolMode::VectorEdit || !self.doc.active_is_vector() {
            return;
        }
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if esc {
            self.ui.vector.selected_stroke = None;
            self.ui.vector.selected_point = None;
            return;
        }
        let has_sel = self
            .ui
            .vector
            .selected_stroke
            .is_some_and(|si| self.doc.active_vector_drawing().is_some_and(|d| si < d.strokes.len()));
        if !has_sel {
            return;
        }
        let del = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
        });
        if del {
            if let Ok((cel, before, _)) = self.doc.begin_vector_edit(StrokeIntent::Modify) {
                let mut after = before.clone();
                if let (Some(si), Some(pi)) = (self.ui.vector.selected_stroke, self.ui.vector.selected_point) {
                    if self.ui.vector.subtool == VectorSubtool::ControlPoint {
                        delete_point(&mut after, si, pi);
                        self.ui.vector.selected_point = None;
                        self.doc.commit_vector_edit(cel, before, after, None);
                        return;
                    }
                }
                if let Some(si) = self.ui.vector.selected_stroke {
                    if si < after.strokes.len() {
                        after.strokes.remove(si);
                        self.ui.vector.selected_stroke = None;
                        self.ui.vector.selected_point = None;
                        self.doc.commit_vector_edit(cel, before, after, None);
                    }
                }
            }
        }
    }

    /// Superposición de curvas, puntos de control, manejadores Bézier y trazo en vivo.
    pub(crate) fn vector_overlay(&self, painter: &Painter, response: &egui::Response, cv: CanvasView) {
        // Vista previa de trazo libre sobre capa vectorial.
        if self.ui.vector.freehand_active && !self.ui.vector.freehand_erase && self.ui.vector.freehand_samples.len() >= 2 {
            let mat = self.doc.layer_display_matrix(self.doc.active, self.doc.frame, self.doc.camera.enabled && self.doc.camera.preview);
            let pts: Vec<Pos2> = self
                .ui
                .vector
                .freehand_samples
                .iter()
                .map(|&(p, _)| {
                    let wp = mat.apply(p);
                    self.to_screen(cv, pos2(wp[0], wp[1]))
                })
                .collect();
            let c = Color32::from_rgb(
                (self.brush_color[0] * 255.0) as u8,
                (self.brush_color[1] * 255.0) as u8,
                (self.brush_color[2] * 255.0) as u8,
            );
            painter.add(egui::Shape::line(pts, Stroke::new(self.brush_settings.size.max(1.5) * self.viewport.zoom * 0.5, c.gamma_multiply(0.75))));
        }

        // Solo muestra puntos de control, manejadores Bézier y contornos cuando la herramienta
        // de selección/edición vectorial (`ToolMode::VectorEdit`) está activa.
        if !self.doc.active_is_vector() || self.tool_mode != ToolMode::VectorEdit {
            return;
        }

        let draw_ref = self
            .ui
            .vector
            .active_edit
            .as_ref()
            .map(|e| &e.draft)
            .or_else(|| self.doc.active_vector_drawing());
        let Some(draw) = draw_ref else { return };

        let mat = self.doc.layer_display_matrix(self.doc.active, self.doc.frame, self.doc.camera.enabled && self.doc.camera.preview);
        let to_scr = |p: [f32; 2]| {
            let wp = mat.apply(p);
            self.to_screen(cv, pos2(wp[0], wp[1]))
        };

        let line_col = Color32::from_rgb(90, 175, 255);
        let sel_col = Color32::from_rgb(255, 196, 84);
        for (si, st) in draw.strokes.iter().enumerate() {
            let is_sel = self.ui.vector.selected_stroke == Some(si);
            if !is_sel && self.tool_mode != ToolMode::VectorEdit {
                continue;
            }
            let c = if is_sel { sel_col } else { line_col.gamma_multiply(0.6) };
            let n = st.points.len();
            for seg in 0..st.segment_count() {
                let a = &st.points[seg];
                let b = &st.points[(seg + 1) % n];
                let mut poly = Vec::with_capacity(11);
                for k in 0..=10 {
                    let t = k as f32 / 10.0;
                    poly.push(to_scr(eval_cubic(a.pos, a.handle_out, b.handle_in, b.pos, t)));
                }
                painter.add(egui::Shape::line(poly, Stroke::new(if is_sel { 1.6 } else { 1.0 }, c)));
            }
            if self.tool_mode == ToolMode::VectorEdit || is_sel {
                for (pi, pt) in st.points.iter().enumerate() {
                    let sp = to_scr(pt.pos);
                    let pt_sel = is_sel && self.ui.vector.selected_point == Some(pi);
                    if is_sel {
                        let hi = to_scr(pt.handle_in);
                        let ho = to_scr(pt.handle_out);
                        if dist2(pt.pos, pt.handle_in) > 1.5 {
                            painter.line_segment([sp, hi], Stroke::new(1.0, sel_col.gamma_multiply(0.7)));
                            painter.circle_filled(hi, 3.0, sel_col);
                        }
                        if dist2(pt.pos, pt.handle_out) > 1.5 {
                            painter.line_segment([sp, ho], Stroke::new(1.0, sel_col.gamma_multiply(0.7)));
                            painter.circle_filled(ho, 3.0, sel_col);
                        }
                    }
                    let fill = if pt_sel {
                        sel_col
                    } else if pt.corner {
                        Color32::from_rgb(255, 110, 110)
                    } else {
                        Color32::WHITE
                    };
                    if pt.corner {
                        let r = if pt_sel { 4.5 } else { 3.5 };
                        painter.add(egui::Shape::convex_polygon(
                            vec![sp + vec2(0.0, -r), sp + vec2(r, 0.0), sp + vec2(0.0, r), sp + vec2(-r, 0.0)],
                            fill,
                            Stroke::new(1.0, Color32::BLACK),
                        ));
                    } else {
                        let r = if pt_sel { 4.0 } else { 3.0 };
                        painter.rect(Rect::from_center_size(sp, vec2(r * 2.0, r * 2.0)), 0.0, fill, Stroke::new(1.0, Color32::BLACK), egui::StrokeKind::Outside);
                    }
                }
            }
        }

        // Círculo de radio para Pellizcar / Corregir ancho / Conectar.
        if self.tool_mode == ToolMode::VectorEdit {
            if let Some(hover) = response.hover_pos() {
                let rad_doc = match self.ui.vector.subtool {
                    VectorSubtool::Pinch => Some(self.ui.vector.pinch_radius),
                    VectorSubtool::RedrawWidth => Some(self.ui.vector.width_radius),
                    VectorSubtool::Connect => Some(self.ui.vector.connect_radius),
                    _ => None,
                };
                if let Some(r) = rad_doc {
                    painter.circle_stroke(hover, r * self.viewport.zoom, Stroke::new(1.0, sel_col.gamma_multiply(0.8)));
                }
            }
        }
    }
}
