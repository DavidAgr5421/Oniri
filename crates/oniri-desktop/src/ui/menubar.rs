//! Barra de menú (26 px), barra de comandos (30 px) y barra de estado (20 px).
#![allow(unused_imports)]
use super::prelude::*;
use crate::shortcuts::Action;
use super::rail::{Glyph, ToolIcon};
use egui::{vec2, Color32, Rect, Sense, Vec2};

#[derive(Default)]
pub(crate) struct MenubarUi {
    /// Ventana "Acerca de Oniri" abierta.
    pub about_open: bool,
}

/// Nombre sugerido al exportar el frame actual (`frame_007.png`; en pre-roll, `frame_-003.png`).
fn frame_png_name(f: i32) -> String {
    let sign = if f < 0 { "-" } else { "" };
    format!("frame_{sign}{:03}.png", f.unsigned_abs())
}

/// Ítem de menú con atajo alineado a la derecha en `TEXT_DIM`.
fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let mut b = egui::Button::new(label);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(pal::TEXT_DIM()));
    }
    ui.add_enabled(enabled, b)
}

/// Ítems aún no implementados (deshabilitados). `""` como etiqueta = separador.
fn disabled_items(ui: &mut egui::Ui, items: &[(&str, &str)]) {
    for (label, sc) in items {
        if label.is_empty() {
            ui.separator();
        } else {
            menu_item(ui, label, sc, false);
        }
    }
}

/// Botón de icono 28x24 de la barra de comandos.
fn cmd_button(ui: &mut egui::Ui, icon: ToolIcon, active: bool, enabled: bool, tip: &str) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 24.0), sense);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let hovered = resp.hovered() && enabled;
        let r = egui::CornerRadius::same(4);
        if active {
            p.rect_filled(rect, r, pal::ACTIVE_FILL());
        } else if hovered {
            p.rect_filled(rect, r, pal::BG_HOVER());
        }
        let fg = if !enabled {
            pal::TEXT_DIM().gamma_multiply(0.45)
        } else if active || hovered {
            pal::TEXT()
        } else {
            pal::TEXT_DIM()
        };
        icon.paint(p, Rect::from_center_size(rect.center(), Vec2::splat(16.0)), fg);
    }
    resp.on_hover_text(tip)
}

fn cmd_separator(ui: &mut egui::Ui) {
    ui.add_space(3.0);
    let (r, _) = ui.allocate_exact_size(vec2(1.0, 16.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, pal::BORDER());
    ui.add_space(3.0);
}

impl OniriApp {
    pub(crate) fn top_bar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new().fill(pal::BG_DEEP()).inner_margin(egui::Margin::symmetric(8, 0));
        // Con barra de título integrada la barra es algo más alta (zona de agarre y botones).
        let base = if self.custom_title_bar() { 32.0 } else { 26.0 };
        let h = (base * self.bar_scale()).round();
        egui::TopBottomPanel::top("top_menu_bar").exact_height(h).frame(frame).show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                let (logo_rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                theme::paint_onigiri(ui.painter(), logo_rect);
                ui.label(egui::RichText::new("oniri").strong().color(pal::ACCENT_LAVENDER()));
                ui.add_space(8.0);
                self.menus(ui, ctx);
                self.workspace_switcher(ui);
                self.title_bar_tail(ui);
            });
        });
        if self.arrangement().command_bar && !self.welcome_open() {
            self.command_bar(ctx);
        }
        self.about_window(ctx);
        self.appearance_window(ctx);
        self.pen_window(ctx);
        self.keys_window(ctx);
    }

    /// Ventana modal-ligera "Acerca de Oniri", centrada y fija.
    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.ui.menubar.about_open {
            return;
        }
        let mut cerrar = false;
        egui::Window::new("Acerca de Oniri")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(96.0), Sense::hover());
                    theme::paint_logo_badge(ui.painter(), r);
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Oniri").size(22.0).strong().color(pal::ACCENT_LAVENDER()));
                    ui.label(egui::RichText::new(format!("Versión {}", env!("CARGO_PKG_VERSION"))).size(11.0).color(pal::TEXT_DIM()));
                    ui.add_space(6.0);
                    ui.label("Estudio nativo de ilustración y animación 2D");
                    ui.add_space(10.0);
                    if ui.button("Cerrar").clicked() {
                        cerrar = true;
                    }
                });
            });
        if cerrar {
            self.ui.menubar.about_open = false;
        }
    }

    fn menus(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.menu_button("Archivo", |ui| {
            ui.set_min_width(240.0);
            if menu_item(ui, "Pantalla de inicio…", "", true).clicked() {
                ui.close_menu();
                self.open_welcome();
            }
            if menu_item(ui, "Nuevo", &self.sc(Action::New), true).clicked() {
                ui.close_menu();
                self.request_new_document();
            }
            self.menu_file_project(ui);
            ui.separator();
            if menu_item(ui, "Importar imagen como capa…", "", true).clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Imágenes", &["png", "jpg", "jpeg"]).pick_file() {
                    if let Ok(img) = image::open(&path) {
                        let rgba = img.to_rgba8();
                        let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or("Imagen".into());
                        self.doc.add_image_layer(name, rgba.as_raw(), rgba.width(), rgba.height());
                        self.status_msg = format!("Imagen importada: {:?}", path.file_name().unwrap_or_default());
                    }
                }
                ui.close_menu();
            }
            if menu_item(ui, "Exportar frame como PNG…", "", true).clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("PNG", &["png"])
                    .set_file_name(frame_png_name(self.doc.frame))
                    .save_file()
                {
                    self.status_msg = match crate::io::export_frame_png(&path, &mut self.doc) {
                        Ok(()) => "Frame exportado a PNG".into(),
                        Err(e) => format!("Error al exportar el frame: {e}"),
                    };
                    // La exportación recompone sin papel cebolla: hay que volver a subir la textura.
                    self.canvas_texture.reset();
                }
                ui.close_menu();
            }
            self.menu_file_export(ui);
            ui.separator();
            if menu_item(ui, "Salir", "", true).clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        });

        ui.menu_button("Edición", |ui| {
            ui.set_min_width(240.0);
            if menu_item(ui, "Deshacer", "Ctrl+Z", self.doc.can_undo()).clicked() {
                self.doc.undo();
                ui.close_menu();
            }
            if menu_item(ui, "Rehacer", "Ctrl+Y", self.doc.can_redo()).clicked() {
                self.doc.redo();
                ui.close_menu();
            }
            ui.separator();
            self.menu_edit_extra(ui);
            ui.separator();
            self.menu_edit_transform(ui);
            ui.separator();
            ui.menu_button("Lienzo", |ui| self.menu_canvas(ui));
            ui.separator();
            let clear_sc = self.sc(Action::ClearCel);
            if menu_item(ui, "Borrar cel / capa", &clear_sc, true).clicked() {
                self.clear_active_cel();
                ui.close_menu();
            }
            ui.separator();
            if menu_item(ui, "Atajos de teclado y navegación…", "", true).clicked() {
                self.open_keys_dialog();
                ui.close_menu();
            }
            if menu_item(ui, "Lápiz y tableta…", "", true).clicked() {
                self.open_pen_dialog();
                ui.close_menu();
            }
            if menu_item(ui, "Preferencias de apariencia…", &self.sc(Action::Appearance), true).clicked() {
                self.ui.appearance.open = true;
                ui.close_menu();
            }
        });

        ui.menu_button("Animación", |ui| {
            ui.set_min_width(240.0);
            if menu_item(ui, if self.is_playing { "Pausar" } else { "Reproducir" }, "Espacio", true).clicked() {
                self.toggle_play();
                ui.close_menu();
            }
            ui.checkbox(&mut self.loop_playback, "Reproducir en bucle");
            if ui.checkbox(&mut self.doc.onion.enabled, "Papel cebolla").changed() {
                self.doc.mark_all_dirty();
            }
            let mut light = self.doc.light_table_enabled;
            if ui.checkbox(&mut light, "Mesa de luz").changed() {
                self.doc.lt_toggle();
            }
            ui.separator();
            if let Some(cmd) = self.frame_menu_items(ui) {
                self.frame_command(cmd);
                ui.close_menu();
            }
            ui.separator();
            if menu_item(ui, "Clave de movimiento en el cabezal", &self.sc(Action::AddMotionKey), true).clicked() {
                self.add_motion_key_active();
                ui.close_menu();
            }
            ui.checkbox(&mut self.ui.motion.active, "Gizmo de movimiento en lienzo (Objeto)");
            ui.checkbox(&mut self.ui.motion.auto_key, "Auto-clave de movimiento");
            ui.checkbox(&mut self.ui.graph.open, "Editor de gráficas (Curvas)…");
            ui.separator();
            let mut cam_en = self.doc.camera.enabled;
            if ui.checkbox(&mut cam_en, "Cámara 2D").changed() {
                self.doc.camera_set_enabled(cam_en);
            }
            let mut cam_prev = self.doc.camera.preview;
            if ui.checkbox(&mut cam_prev, "Ver a través de la cámara 2D").changed() {
                self.doc.camera_set_preview(cam_prev);
            }
            ui.separator();
            disabled_items(ui, &[("Propiedades de animación…", "")]);
        });

        ui.menu_button("Capa", |ui| {
            ui.set_min_width(240.0);
            if menu_item(ui, "Nueva capa raster", "", true).clicked() {
                self.doc.add_layer(false);
                ui.close_menu();
            }
            if menu_item(ui, "Nueva capa de animación", "", true).clicked() {
                self.doc.add_layer(true);
                ui.close_menu();
            }
            if menu_item(ui, "Nueva capa vectorial", "", true).clicked() {
                self.doc.add_vector_layer("Capa vectorial", false);
                ui.close_menu();
            }
            if menu_item(ui, "Nueva animación vectorial", "", true).clicked() {
                self.doc.add_vector_layer("Animación vectorial", true);
                ui.close_menu();
            }
            ui.separator();
            if menu_item(ui, "Asistente de sombreado y líneas de sombra…", "", true).clicked() {
                self.ui.shading.open = true;
                ui.close_menu();
            }
            if menu_item(ui, "Duplicar capa", "", true).clicked() {
                self.doc.duplicate_layer();
                ui.close_menu();
            }
            if menu_item(ui, "Combinar con capa inferior", "", true).clicked() {
                if let Err(e) = self.doc.merge_down() {
                    self.status_msg = e.into();
                }
                ui.close_menu();
            }
            if menu_item(ui, "Eliminar capa", "", true).clicked() {
                self.doc.delete_layer();
                ui.close_menu();
            }
            if menu_item(ui, "Rasterizar capa", "", self.doc.layer_text(self.doc.active).is_some()).clicked() {
                self.text_rasterize_active();
                ui.close_menu();
            }
            ui.separator();
            self.menu_layer_extra(ui);
            ui.separator();
            self.menu_layer_tree(ui);
            ui.separator();
            self.menu_effect_lines(ui);
            ui.separator();
            disabled_items(ui, &[("Propiedades de capa…", "")]);
        });

        ui.menu_button("Selección", |ui| {
            ui.set_min_width(240.0);
            self.menu_selection(ui);
        });

        ui.menu_button("Ver", |ui| {
            ui.set_min_width(240.0);
            if menu_item(ui, "Ajustar a pantalla", &self.sc(Action::FitView), true).clicked() {
                self.viewport_initialized = false;
                ui.close_menu();
            }
            if menu_item(ui, "Zoom 100%", &self.sc(Action::Zoom100), true).clicked() {
                self.viewport.zoom = 1.0;
                self.viewport.pan = egui::Vec2::ZERO;
                ui.close_menu();
            }
            ui.separator();
            if ui.checkbox(&mut self.show_metrics, "Métricas de rendimiento  (F3)").changed() {
                ui.close_menu();
            }
            ui.checkbox(&mut self.viewport.show_guides, "Guías de página").on_hover_text(super::guides::GUIDES_HELP);
            ui.separator();
            self.menu_view_extra(ui);
            ui.separator();
            self.menu_view_rotate(ui);
        });

        ui.menu_button("Regla", |ui| {
            ui.set_min_width(240.0);
            self.menu_ruler(ui);
        });

        ui.menu_button("Filtro", |ui| {
            ui.set_min_width(240.0);
            self.menu_filter(ui);
        });

        ui.menu_button("Ventana", |ui| {
            ui.set_min_width(240.0);
            if menu_item(ui, "Apariencia…", &self.sc(Action::Appearance), true).clicked() {
                self.ui.appearance.open = true;
                ui.close_menu();
            }
            if menu_item(ui, "Puente IA (MCP)…", "", true).clicked() {
                self.ui.mcp.open = true;
                ui.close_menu();
            }
            ui.separator();
            self.menu_window(ui);
        });

        ui.menu_button("Ayuda", |ui| {
            ui.set_min_width(240.0);
            if menu_item(ui, "Atajos de teclado…", "", true).clicked() {
                self.open_keys_dialog();
                ui.close_menu();
            }
            if menu_item(ui, "Buscar actualizaciones…", "", true).clicked() {
                self.trigger_update_check(true);
                ui.close_menu();
            }
            disabled_items(ui, &[("Documentación", "")]);
            if menu_item(ui, "Acerca de Oniri", "", true).clicked() {
                self.ui.menubar.about_open = true;
                ui.close_menu();
            }
        });
    }

    pub(crate) fn command_bar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new()
            .fill(pal::BG_PANEL())
            .inner_margin(egui::Margin::symmetric(8, 3))
            .stroke(egui::Stroke::new(1.0, pal::BORDER()));
        let h = (30.0 * self.bar_scale()).round();
        egui::TopBottomPanel::top("command_bar").exact_height(h).frame(frame).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if cmd_button(ui, ToolIcon::Local(Glyph::Undo), false, self.doc.can_undo(), &self.tip("Deshacer", Action::Undo)).clicked() {
                    self.doc.undo();
                }
                if cmd_button(ui, ToolIcon::Local(Glyph::Redo), false, self.doc.can_redo(), &self.tip("Rehacer", Action::Redo)).clicked() {
                    self.doc.redo();
                }
                cmd_separator(ui);
                let clear_tip = self.tip("Borrar cel / capa", Action::ClearCel);
                if cmd_button(ui, ToolIcon::Theme(Icon::Trash), false, true, &clear_tip).clicked() {
                    self.clear_active_cel();
                }
                cmd_separator(ui);
                if cmd_button(ui, ToolIcon::Local(Glyph::Fit), false, true, &self.tip("Ajustar vista", Action::FitView)).clicked() {
                    self.viewport_initialized = false;
                }
                if cmd_button(ui, ToolIcon::Local(Glyph::Zoom), false, true, "Zoom 100%").clicked() {
                    self.viewport.zoom = 1.0;
                    self.viewport.pan = egui::Vec2::ZERO;
                }
                cmd_separator(ui);
                if cmd_button(ui, ToolIcon::Local(Glyph::Metrics), self.show_metrics, true, &self.tip("Métricas", Action::ToggleMetrics)).clicked() {
                    self.show_metrics = !self.show_metrics;
                }
                if self.ui.mcp.bridge.enabled {
                    let lbl = if self.ui.mcp.bridge.paused { "IA (Pausa)" } else { "IA (MCP)" };
                    if ui.small_button(egui::RichText::new(lbl).color(pal::ACCENT_LAVENDER())).clicked() {
                        self.ui.mcp.open = true;
                    }
                }
                if self.ui.updater.has_available_update() {
                    if let Some(v) = self.ui.updater.latest.as_ref().map(|r| r.version.clone()) {
                        if ui.small_button(egui::RichText::new(format!("Actualización v{v}")).color(pal::HIGHLIGHT())).clicked() {
                            self.ui.updater.open = true;
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Zoom: el porcentaje abre la lista de pasos (derecha a izquierda: va primero).
                    let zoom_text = egui::RichText::new(format!("{:.0}%", self.viewport.zoom * 100.0)).size(11.0).color(pal::TEXT_DIM());
                    ui.menu_button(zoom_text, |ui| {
                        if ui.button("Ajustar a pantalla").clicked() {
                            self.viewport_initialized = false;
                            ui.close_menu();
                        }
                        ui.separator();
                        let c = self.last_canvas_center;
                        for z in crate::viewport::ZOOM_STEPS.iter().rev() {
                            let on = (self.viewport.zoom - z).abs() < 1e-3;
                            if ui.selectable_label(on, format!("{:.0}%", z * 100.0)).clicked() {
                                self.viewport.zoom_to(*z, c, c);
                                ui.close_menu();
                            }
                        }
                    });
                    ui.label(
                        egui::RichText::new(format!("{}×{}  ·  {} fps  ·", self.doc.width, self.doc.height, self.fps))
                            .size(11.0)
                            .color(pal::TEXT_DIM()),
                    );
                });
            });
        });
    }

    pub(crate) fn status_bar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new().fill(pal::BG_DEEP()).inner_margin(egui::Margin::symmetric(8, 0));
        let h = (20.0 * self.bar_scale()).round();
        egui::TopBottomPanel::bottom("status_bar").exact_height(h).frame(frame).show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                let (g, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                theme::paint_onigiri_with(ui.painter(), g, pal::TEXT_DIM(), 1.0);
                ui.label(egui::RichText::new(&self.status_msg).size(10.5).color(pal::TEXT_DIM()));
                if self.doc.editing_mask() {
                    ui.label(egui::RichText::new("  ·  Editando máscara").size(10.5).strong().color(pal::ACCENT_LAVENDER()));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (lb, hb) = self.doc.memory_bytes();
                    let (cel_hot, cel_packed) = self.doc.cel_memory();
                    let cels = if cel_packed > 0 {
                        format!(" (cels {:.0} MB calientes + {:.0} MB comprimidos)", cel_hot as f32 / 1048576.0, cel_packed as f32 / 1048576.0)
                    } else {
                        String::new()
                    };
                    ui.label(
                        egui::RichText::new(format!(
                            "{}  ·  {:.0} px  ·  capas {:.1} MB{cels}  ·  historial {:.1} MB  ·  RAM {:.0} MB",
                            self.brush_settings.preset.name(),
                            self.brush_settings.size,
                            lb as f32 / 1048576.0,
                            hb as f32 / 1048576.0,
                            self.metrics.ram_mb()
                        ))
                        .size(10.5)
                        .color(pal::ACCENT_BLUE()),
                    );
                });
            });
        });
    }
}
