//! Ventana del Asistente de Sombreado estilo CSP y Separación de líneas de sombra.

use super::prelude::*;
use super::widgets;
use crate::document::{ShadingConfig, ShadingStyle, ShadowSeparateConfig};
use egui::{pos2, vec2, Color32, Sense, Stroke};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ShadingTab {
    #[default]
    Assist,
    Separate,
}

pub(crate) struct ShadingUi {
    pub open: bool,
    pub tab: ShadingTab,
    pub config: ShadingConfig,
    pub sep_config: ShadowSeparateConfig,
    pub status: Option<String>,
}

impl Default for ShadingUi {
    fn default() -> Self {
        Self {
            open: false,
            tab: ShadingTab::Assist,
            config: ShadingConfig::default(),
            sep_config: ShadowSeparateConfig::default(),
            status: None,
        }
    }
}

fn light_compass(ui: &mut egui::Ui, angle_deg: &mut f32) {
    let size = 96.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click_and_drag());
    let c = rect.center();
    let r = size * 0.42;
    if resp.clicked() || resp.dragged() {
        if let Some(p) = resp.interact_pointer_pos() {
            let d = p - c;
            if d.length() > 2.0 {
                *angle_deg = d.y.atan2(d.x).to_degrees();
            }
        }
    }
    let p = ui.painter();
    p.circle_filled(c, r, pal::BG_INPUT());
    p.circle_stroke(c, r, Stroke::new(1.2_f32, pal::BORDER()));
    let rad = angle_deg.to_radians();
    let tip = pos2(c.x + rad.cos() * (r - 6.0), c.y + rad.sin() * (r - 6.0));
    p.line_segment([c, tip], Stroke::new(2.0_f32, pal::HIGHLIGHT()));
    p.circle_filled(tip, 6.0, pal::HIGHLIGHT());
    p.circle_filled(c, 3.0, pal::TEXT_DIM());
}

impl OniriApp {
    pub(crate) fn shading_window(&mut self, ctx: &egui::Context) {
        if !self.ui.shading.open {
            return;
        }
        let mut open = self.ui.shading.open;
        egui::Window::new("Asistente de sombreado")
            .open(&mut open)
            .resizable(false)
            .default_width(310.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.ui.shading.tab, ShadingTab::Assist, "Sombreado automático");
                    ui.selectable_value(&mut self.ui.shading.tab, ShadingTab::Separate, "Separar línea de sombra");
                });
                ui.separator();

                match self.ui.shading.tab {
                    ShadingTab::Assist => {
                        ui.horizontal(|ui| {
                            light_compass(ui, &mut self.ui.shading.config.light_angle_deg);
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new("Dirección de la luz").size(11.0).color(pal::TEXT_DIM()));
                                ui.label(format!("{:.0}°", self.ui.shading.config.light_angle_deg));
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.selectable_value(&mut self.ui.shading.config.style, ShadingStyle::Cel, "Cel");
                                    ui.selectable_value(&mut self.ui.shading.config.style, ShadingStyle::Smooth, "Suave");
                                });
                            });
                        });
                        widgets::num_slider(ui, "Profundidad", &mut self.ui.shading.config.depth, 4.0..=160.0, " px", 0);
                        let mut op = self.ui.shading.config.shadow_opacity * 100.0;
                        widgets::num_slider(ui, "Opacidad sombra", &mut op, 5.0..=100.0, " %", 0);
                        self.ui.shading.config.shadow_opacity = (op / 100.0).clamp(0.05, 1.0);
                        ui.horizontal(|ui| {
                            ui.label("Color de sombra");
                            let mut c = Color32::from_rgb(
                                self.ui.shading.config.shadow_color[0],
                                self.ui.shading.config.shadow_color[1],
                                self.ui.shading.config.shadow_color[2],
                            );
                            if ui.color_edit_button_srgba(&mut c).changed() {
                                let s = c.to_srgba_unmultiplied();
                                self.ui.shading.config.shadow_color = [s[0], s[1], s[2]];
                            }
                        });
                        widgets::check(ui, &mut self.ui.shading.config.use_reference_lines, "Usar capas de referencia");
                        widgets::check(ui, &mut self.ui.shading.config.separate_shadow_line, "Separar línea de sombra");
                        if self.ui.shading.config.separate_shadow_line {
                            ui.horizontal(|ui| {
                                ui.label("Color línea");
                                let mut lc = Color32::from_rgb(
                                    self.ui.shading.config.shadow_line_color[0],
                                    self.ui.shading.config.shadow_line_color[1],
                                    self.ui.shading.config.shadow_line_color[2],
                                );
                                if ui.color_edit_button_srgba(&mut lc).changed() {
                                    let s = lc.to_srgba_unmultiplied();
                                    self.ui.shading.config.shadow_line_color = [s[0], s[1], s[2]];
                                }
                            });
                            let mut lw = self.ui.shading.config.shadow_line_width as i32;
                            widgets::int_slider(ui, "Grosor línea", &mut lw, 1..=5, " px");
                            self.ui.shading.config.shadow_line_width = lw.max(1) as u32;
                        }
                        ui.add_space(6.0);
                        if ui.button("Aplicar sombreado").clicked() {
                            match self.doc.apply_shading_assist(&self.ui.shading.config) {
                                Ok((_, Some(_))) => self.ui.shading.status = Some("Capas «Sombra» y «Línea de sombra» creadas.".into()),
                                Ok((_, None)) => self.ui.shading.status = Some("Capa «Sombra» creada.".into()),
                                Err(e) => self.ui.shading.status = Some(e.into()),
                            }
                        }
                    }
                    ShadingTab::Separate => {
                        ui.label(egui::RichText::new("Extrae contornos de sombra de la capa activa y los separa del color base.").size(11.0).color(pal::TEXT_DIM()));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Color objetivo");
                            let mut tc = Color32::from_rgb(
                                self.ui.shading.sep_config.target_color[0],
                                self.ui.shading.sep_config.target_color[1],
                                self.ui.shading.sep_config.target_color[2],
                            );
                            if ui.color_edit_button_srgba(&mut tc).changed() {
                                let s = tc.to_srgba_unmultiplied();
                                self.ui.shading.sep_config.target_color = [s[0], s[1], s[2]];
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.small_button("Rojo guía").clicked() {
                                self.ui.shading.sep_config.target_color = [220, 40, 40];
                            }
                            if ui.small_button("Azul guía").clicked() {
                                self.ui.shading.sep_config.target_color = [40, 90, 220];
                            }
                            if ui.small_button("Usar pincel").clicked() {
                                self.ui.shading.sep_config.target_color = [
                                    (self.brush_color[0] * 255.0).round() as u8,
                                    (self.brush_color[1] * 255.0).round() as u8,
                                    (self.brush_color[2] * 255.0).round() as u8,
                                ];
                            }
                        });
                        widgets::num_slider(ui, "Tolerancia", &mut self.ui.shading.sep_config.tolerance, 5.0..=120.0, "", 0);
                        widgets::check(ui, &mut self.ui.shading.sep_config.heal_base_color, "Reparar color base");
                        ui.add_space(6.0);
                        if ui.button("Separar línea de sombra").clicked() {
                            match self.doc.separate_shadow_lines(&self.ui.shading.sep_config) {
                                Ok((_, n)) => self.ui.shading.status = Some(format!("Separados {n} píxeles en «Línea de sombra».")),
                                Err(e) => self.ui.shading.status = Some(e.into()),
                            }
                        }
                    }
                }

                if let Some(msg) = &self.ui.shading.status {
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(msg).size(11.0).color(pal::ACCENT_LAVENDER()));
                }
            });
        self.ui.shading.open = open;
    }
}
