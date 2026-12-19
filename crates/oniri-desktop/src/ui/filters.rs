//! Menú Filtro con diálogos de parámetros.
#![allow(unused_imports, unused_variables)]
use super::prelude::*;
use crate::document::FilterKind;

/// Estado de UI de este módulo.
#[derive(Default)]
pub(crate) struct FiltersUi {
    /// Diálogo abierto con sus parámetros actuales.
    dialog: Option<FilterKind>,
}

fn menu_item(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(egui::Button::new(label))
}

impl OniriApp {
    fn run_filter(&mut self, kind: FilterKind) {
        let t0 = std::time::Instant::now();
        match self.doc.apply_filter(kind) {
            Ok(()) => self.status_msg = format!("Filtro aplicado en {:.0} ms", t0.elapsed().as_secs_f32() * 1000.0),
            Err(e) => self.status_msg = e.into(),
        }
    }

    pub(crate) fn menu_filter(&mut self, ui: &mut egui::Ui) {
        if menu_item(ui, "Invertir color").clicked() {
            self.run_filter(FilterKind::Invert);
            ui.close_menu();
        }
        ui.separator();
        let dialogs = [
            ("Brillo y contraste…", FilterKind::BrightnessContrast { brightness: 0.0, contrast: 0.0 }),
            ("Tono, saturación y luminosidad…", FilterKind::HueSatVal { hue: 0.0, sat: 1.0, val: 1.0 }),
            ("Desenfoque gaussiano…", FilterKind::GaussianBlur { radius: 3.0 }),
            ("Binarizar…", FilterKind::Binarize { threshold: 128 }),
            ("Máscara de enfoque…", FilterKind::UnsharpMask { radius: 2.0, amount: 1.0, threshold: 0 }),
            ("Extraer línea…", FilterKind::ExtractLineart { darkness: 1.0, threshold: 128 }),
        ];
        for (label, kind) in dialogs {
            if menu_item(ui, label).clicked() {
                self.ui.filters.dialog = Some(kind);
                ui.close_menu();
            }
        }
        ui.separator();
        self.menu_remove_dust(ui);
    }

    /// Dibuja el diálogo del filtro abierto (se llama cada frame).
    pub(crate) fn filters_window(&mut self, ctx: &egui::Context) {
        let Some(mut kind) = self.ui.filters.dialog else { return };
        let mut apply = false;
        let mut cancel = false;
        let has_sel = self.doc.has_selection();
        egui::Window::new(kind.name()).collapsible(false).resizable(false).show(ctx, |ui| {
            match &mut kind {
                FilterKind::BrightnessContrast { brightness, contrast } => {
                    ui.add(egui::Slider::new(brightness, -100.0..=100.0).text("Brillo"));
                    ui.add(egui::Slider::new(contrast, -100.0..=100.0).text("Contraste"));
                }
                FilterKind::HueSatVal { hue, sat, val } => {
                    ui.add(egui::Slider::new(hue, -180.0..=180.0).text("Tono"));
                    ui.add(egui::Slider::new(sat, 0.0..=3.0).text("Saturación"));
                    ui.add(egui::Slider::new(val, 0.0..=3.0).text("Luminosidad"));
                }
                FilterKind::GaussianBlur { radius } => {
                    ui.add(egui::Slider::new(radius, 0.5..=50.0).text("Radio (px)"));
                }
                FilterKind::Binarize { threshold } => {
                    ui.add(egui::Slider::new(threshold, 0..=255).text("Umbral"));
                }
                FilterKind::UnsharpMask { radius, amount, threshold } => {
                    ui.add(egui::Slider::new(radius, 0.5..=20.0).text("Radio (px)"));
                    ui.add(egui::Slider::new(amount, 0.0..=5.0).text("Cantidad"));
                    ui.add(egui::Slider::new(threshold, 0..=255).text("Umbral"));
                }
                FilterKind::ExtractLineart { darkness, threshold } => {
                    ui.add(egui::Slider::new(darkness, 0.5..=3.0).text("Oscuridad"));
                    ui.add(egui::Slider::new(threshold, 20..=255).text("Umbral"));
                }
                FilterKind::Invert => {}
            }
            ui.add_space(6.0);
            if has_sel {
                ui.label(egui::RichText::new("Se aplica dentro de la selección").color(pal::TEXT_DIM()).size(11.0));
            }
            ui.horizontal(|ui| {
                apply = super::widgets::primary_button(ui, "Aplicar").clicked();
                cancel = ui.button("Cancelar").clicked();
            });
        });
        if apply {
            self.ui.filters.dialog = None;
            self.run_filter(kind);
        } else if cancel {
            self.ui.filters.dialog = None;
        } else {
            self.ui.filters.dialog = Some(kind);
        }
    }
}
