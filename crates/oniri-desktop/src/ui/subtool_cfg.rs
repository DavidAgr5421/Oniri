//! Fila de subherramienta con botón de tuerca y modal "Configuración de la subherramienta".

use super::prelude::*;
use super::rail::{paint_glyph, Glyph, ToolIcon};
use egui::{Pos2, Rect, Sense, Stroke, Vec2};

pub(super) const ROW_H: f32 = 26.0;
/// Hueco que ocupa la tuerca a la derecha de la fila seleccionada.
pub(super) const GEAR_W: f32 = 24.0;
const MODAL_W: f32 = 360.0;

#[derive(Default)]
pub(crate) struct SubtoolUi {
    open: bool,
}

fn request_id() -> egui::Id {
    egui::Id::new("oniri_subtool_gear")
}

/// Tuerca dentro del extremo derecho de `row`. Debe añadirse después de la fila para que se lleve
/// el clic.
pub(super) fn gear_button(ui: &mut egui::Ui, row: Rect, id: egui::Id) {
    let r = Rect::from_center_size(Pos2::new(row.right() - GEAR_W * 0.5 - 1.0, row.center().y), Vec2::splat(20.0));
    let resp = ui.interact(r, id.with("gear"), Sense::click()).on_hover_text("Configurar subherramienta");
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(r, 3.0, pal::BG_HOVER());
        p.rect_stroke(r, 3.0, Stroke::new(1.0_f32, pal::ACTIVE_BORDER()), egui::StrokeKind::Inside);
    }
    paint_glyph(p, r.shrink(3.0), Glyph::Gear, if resp.hovered() { pal::TEXT() } else { pal::HIGHLIGHT() });
    if resp.clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(request_id(), true));
    }
}

/// Lista de subherramientas: filas pegadas, a todo el ancho.
pub(super) fn subtool_list(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        add(ui);
    });
}

/// Fondo de una fila de lista: selección sólida con marca lateral y línea inferior.
pub(super) fn row_background(p: &egui::Painter, rect: Rect, active: bool, hovered: bool) {
    if active {
        p.rect_filled(rect, 0.0, pal::ACTIVE_FILL());
        p.rect_filled(Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())), 1.0, pal::ACCENT_LAVENDER());
    } else if hovered {
        p.rect_filled(rect, 0.0, pal::BG_HOVER());
    }
    p.rect_filled(Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 1.0), rect.max), 0.0, pal::BORDER().gamma_multiply(0.7));
}

/// Fila de subherramienta con icono opcional; la seleccionada lleva la tuerca.
pub(super) fn subtool_row_icon(ui: &mut egui::Ui, icon: Option<ToolIcon>, name: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, active, name));
    let p = ui.painter();
    row_background(p, rect, active, resp.hovered());
    let fg = if active { pal::TEXT() } else { pal::TEXT_DIM() };
    let mut x = rect.left() + 10.0;
    if let Some(i) = icon {
        i.paint(p, Rect::from_center_size(Pos2::new(x + 6.0, rect.center().y), Vec2::splat(15.0)), fg);
        x += 20.0;
    }
    p.text(Pos2::new(x, rect.center().y), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(11.5), pal::TEXT());
    if active {
        gear_button(ui, rect, resp.id);
    }
    resp
}

impl OniriApp {
    pub(crate) fn subtool_dialog_open(&self) -> bool {
        self.ui.subtool.open
    }

    pub(super) fn close_subtool_dialog(&mut self) {
        self.ui.subtool.open = false;
    }

    pub(super) fn open_subtool_dialog(&mut self) {
        self.end_interactions();
        self.ui.subtool.open = true;
    }

    /// Abre el modal si en este fotograma se pulsó alguna tuerca.
    pub(super) fn poll_subtool_gear(&mut self, ctx: &egui::Context) {
        if ctx.data_mut(|d| d.remove_temp::<bool>(request_id())).is_some() {
            self.open_subtool_dialog();
        }
    }

    pub(super) fn subtool_window(&mut self, ctx: &egui::Context) {
        if !self.ui.subtool.open {
            return;
        }
        let title = self.subtool_title();
        let brush = self.uses_brush_properties();
        let max_h = (ctx.screen_rect().height() - 190.0).max(160.0);
        let (mut close, mut reset) = (false, false);
        egui::Modal::new(egui::Id::new("oniri_subtool_cfg")).show(ctx, |ui| {
            ui.set_width(MODAL_W);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                paint_glyph(ui.painter(), r, Glyph::Gear, pal::ACCENT_LAVENDER());
                ui.label(egui::RichText::new(title).strong().size(15.0).color(pal::ACCENT_LAVENDER()));
            });
            ui.separator();
            egui::ScrollArea::vertical().id_salt("subtool_cfg_scroll").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                self.tool_properties(ui);
                if brush {
                    self.brush_advanced_controls(ui);
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                if brush {
                    reset = ui.button("Restablecer valores").on_hover_text("Vuelve a los ajustes de fábrica de esta subherramienta").clicked();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("Cerrar").clicked();
                });
            });
        });
        if reset {
            self.reset_preset();
        }
        if close || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.close_subtool_dialog();
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_blocks_the_canvas_and_draws_for_every_tool() {
        let mut a = OniriApp::new(None, crate::appearance::Appearance::default());
        let ctx = egui::Context::default();
        let modes = [
            ToolMode::Brush,
            ToolMode::Eraser,
            ToolMode::Fill,
            ToolMode::Select,
            ToolMode::AutoSelect,
            ToolMode::Move,
            ToolMode::Shape,
            ToolMode::Rotate,
            ToolMode::Gradient,
            ToolMode::Ruler,
            ToolMode::Liquify,
            ToolMode::Blend,
            ToolMode::Text,
        ];
        for m in modes {
            a.tool_mode = m;
            a.open_subtool_dialog();
            assert!(a.modal_open() && !a.subtool_title().is_empty(), "{m:?}");
            for _ in 0..2 {
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    a.dock_panels(ctx);
                    a.subtool_window(ctx);
                });
            }
            a.close_subtool_dialog();
            assert!(!a.modal_open());
        }
    }
}
