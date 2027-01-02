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
    cached_mem: Option<(std::time::Instant, u64, String)>,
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
            .default_width(300.0)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(88.0), Sense::hover());
                    theme::paint_logo_badge(ui.painter(), r);
                    ui.add_space(8.0);
                    ui.label(egui::RichText::new("Oniri Studio").size(20.0).strong().color(pal::ACCENT_LAVENDER()));
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                            ui.horizontal(|ui| {
                                super::widgets::pill_badge(
                                    ui,
                                    &crate::updater::display_version(),
                                    pal::ACCENT_LAVENDER(),
                                    pal::ACTIVE_FILL(),
                                );
                                if crate::updater::is_dev_build() {
                                    super::widgets::pill_badge(ui, "DEV", pal::HIGHLIGHT(), pal::BG_INPUT());
                                }
                            });
                        });
                    });
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Estudio nativo de ilustración y animación 2D").size(12.0).color(pal::TEXT_DIM()));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        super::widgets::pill_badge(ui, "Rust", pal::TEXT(), pal::BG_INPUT());
                        super::widgets::pill_badge(ui, "egui", pal::ACCENT_BLUE(), pal::BG_INPUT());
                        super::widgets::pill_badge(ui, "wgpu", pal::HIGHLIGHT(), pal::BG_INPUT());
                    });
                    ui.add_space(10.0);
                    super::widgets::separator(ui);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Reportar un error…").clicked() {
                            cerrar = true;
                            self.open_bug_report(crate::telemetry::BugCategory::Other);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if super::widgets::primary_button(ui, "Cerrar").clicked() {
                                cerrar = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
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
            if menu_item(ui, "Nueva ventana", &self.sc(Action::NewWindow), true).clicked() {
                ui.close_menu();
                self.spawn_new_app_window(None);
            }
            self.menu_file_project(ui);
            self.menu_autosave(ui, ctx);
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
            let anim_raster = self.doc.active_layer().is_some_and(|l| l.animated && !l.vector && !l.folder);
            if menu_item(ui, "Importar imagen en cel actual…", "", anim_raster).clicked() {
                self.import_image_into_cel(false);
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
            if menu_item(ui, "Deshacer", "Ctrl+Z", self.doc.can_undo() || self.doc.is_transforming()).clicked() {
                self.edit_undo();
                ui.close_menu();
            }
            if menu_item(ui, "Rehacer", "Ctrl+Y", self.doc.can_redo() && !self.doc.is_transforming()).clicked() {
                self.edit_redo();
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
            if menu_item(ui, "Opciones de actualización…", "", true).clicked() {
                self.ui.appearance.open = true;
                self.ui.appearance.tab = super::appearance_ui::AppearanceTab::Updates;
                ui.close_menu();
            }
        });

        ui.menu_button("Animación", |ui| {
            ui.set_min_width(300.0);
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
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
                let ui_ctx = ui.ctx().clone();
                self.trigger_update_check(true, Some(&ui_ctx));
                ui.close_menu();
            }
            if menu_item(ui, "Reportar error / Diagnóstico…", "", true).clicked() {
                self.open_bug_report(crate::telemetry::BugCategory::Other);
                ui.close_menu();
            }
            if menu_item(ui, "Documentación (GitHub)", "", true).clicked() {
                crate::updater::open_url_in_browser(&format!(
                    "https://github.com/{}/{}",
                    crate::updater::REPO_OWNER,
                    crate::updater::REPO_NAME
                ));
                ui.close_menu();
            }
            ui.separator();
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
                if cmd_button(ui, ToolIcon::Local(Glyph::Undo), false, self.doc.can_undo() || self.doc.is_transforming(), &self.tip("Deshacer", Action::Undo)).clicked() {
                    self.edit_undo();
                }
                if cmd_button(ui, ToolIcon::Local(Glyph::Redo), false, self.doc.can_redo() && !self.doc.is_transforming(), &self.tip("Rehacer", Action::Redo)).clicked() {
                    self.edit_redo();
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
                if cmd_button(ui, ToolIcon::Local(Glyph::FlipH), self.viewport.flip_x, true, &self.tip("Voltear vista horizontal", Action::FlipH)).clicked() {
                    self.viewport.flip_x = !self.viewport.flip_x;
                }
                cmd_separator(ui);
                if cmd_button(ui, ToolIcon::Theme(Icon::Onion), self.doc.onion.enabled, true, &self.tip("Papel cebolla", Action::ToggleOnion)).clicked() {
                    self.doc.onion.enabled = !self.doc.onion.enabled;
                    self.doc.mark_all_dirty();
                }
                if cmd_button(ui, ToolIcon::Theme(Icon::Reference), self.doc.light_table_enabled, true, &self.tip("Mesa de luz", Action::ToggleLightTable)).clicked() {
                    self.doc.lt_toggle();
                }
                cmd_separator(ui);
                if cmd_button(ui, ToolIcon::Local(Glyph::Metrics), self.show_metrics, true, &self.tip("Métricas", Action::ToggleMetrics)).clicked() {
                    self.show_metrics = !self.show_metrics;
                }
                if self.ui.mcp.bridge.enabled {
                    ui.add_space(4.0);
                    let (lbl, col) = if self.ui.mcp.bridge.paused {
                        ("IA en pausa", pal::HIGHLIGHT())
                    } else {
                        ("IA (MCP)", Color32::from_rgb(110, 210, 140))
                    };
                    if super::widgets::status_dot_pill(ui, lbl, col, true).on_hover_text("Abrir panel del puente IA (MCP)").clicked() {
                        self.ui.mcp.open = true;
                    }
                }
                if self.ui.updater.has_available_update() {
                    if let Some(badge) = self.ui.updater.latest.as_ref().map(|r| r.badge_label()) {
                        ui.add_space(4.0);
                        if super::widgets::status_dot_pill(ui, &format!("Actualización {badge}"), pal::HIGHLIGHT(), true)
                            .on_hover_text("Abrir actualizador")
                            .clicked()
                        {
                            self.ui.updater.open = true;
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    // Zoom en píldora interactiva (derecha a izquierda: va primero).
                    let zoom_text = egui::RichText::new(format!("{:.0}%", self.viewport.zoom * 100.0)).monospace().size(10.5).color(pal::TEXT());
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
                    super::widgets::info_chip(ui, &format!("{} fps", self.fps), pal::TEXT_DIM());
                    super::widgets::info_chip(ui, &format!("{}×{}", self.doc.width, self.doc.height), pal::TEXT_DIM());
                });
            });
        });
    }

    pub(crate) fn status_bar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new()
            .fill(pal::BG_DEEP())
            .inner_margin(egui::Margin::symmetric(8, 0))
            .stroke(egui::Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.6)));
        let h = (22.0 * self.bar_scale()).round();
        egui::TopBottomPanel::bottom("status_bar").exact_height(h).frame(frame).show(ctx, |ui| {
            let full = ui.available_rect_before_wrap();
            let right_w = 460.0_f32.min((full.width() * 0.56).max(200.0));
            let right_rect = egui::Rect::from_min_max(egui::pos2((full.max.x - right_w).max(full.min.x), full.min.y), full.max);
            let left_rect = egui::Rect::from_min_max(full.min, egui::pos2((right_rect.min.x - 6.0).max(full.min.x), full.max.y));
            let mut open_crash_report = false;

            ui.scope_builder(egui::UiBuilder::new().max_rect(right_rect).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let rev = self.doc.revision;
                let stale = self.ui.menubar.cached_mem.as_ref().is_none_or(|(at, r, _)| {
                    *r != rev || at.elapsed() >= std::time::Duration::from_millis(250)
                });
                if stale {
                    let (lb, hb) = self.doc.memory_bytes();
                    let (cel_hot, cel_packed) = self.doc.cel_memory();
                    let text = if cel_packed > 0 {
                        format!(
                            "capas {:.1} MB ({:.0}+{:.0}) · hist {:.1} MB · RAM {:.0} MB",
                            lb as f32 / 1048576.0,
                            cel_hot as f32 / 1048576.0,
                            cel_packed as f32 / 1048576.0,
                            hb as f32 / 1048576.0,
                            self.metrics.ram_mb()
                        )
                    } else {
                        format!(
                            "capas {:.1} MB · hist {:.1} MB · RAM {:.0} MB",
                            lb as f32 / 1048576.0,
                            hb as f32 / 1048576.0,
                            self.metrics.ram_mb()
                        )
                    };
                    self.ui.menubar.cached_mem = Some((std::time::Instant::now(), rev, text));
                }
                let mem = self.ui.menubar.cached_mem.as_ref().unwrap().2.as_str();
                super::widgets::info_chip(ui, mem, pal::ACCENT_BLUE());
                self.autosave_status_chip(ui);
                if self.pen_active {
                    let src = crate::pen::diagnostics().active_source.short_label();
                    super::widgets::pill_badge(ui, src, pal::HIGHLIGHT(), pal::BG_INPUT());
                }
                super::widgets::info_chip(
                    ui,
                    &format!("{:.0} px", self.brush_settings.size),
                    pal::TEXT(),
                );
                ui.label(egui::RichText::new(self.brush_settings.preset.name()).size(10.5).color(pal::TEXT_DIM()));
            });

            ui.scope_builder(egui::UiBuilder::new().max_rect(left_rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                ui.set_clip_rect(left_rect);
                ui.spacing_mut().item_spacing.x = 5.0;
                let (g, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                theme::paint_onigiri_with(ui.painter(), g, pal::TEXT_DIM(), 1.0);
                if self.ui.bug_report.telemetry.unseen_crash.is_some()
                    && super::widgets::status_dot_pill(ui, "Error anterior · Reportar", pal::DANGER(), true)
                        .on_hover_text("Se detectó un cierre inesperado anterior; haz clic para revisarlo o reportarlo")
                        .clicked()
                {
                    open_crash_report = true;
                }
                if self.doc.editing_mask() {
                    super::widgets::pill_badge(ui, "MÁSCARA", pal::ACCENT_LAVENDER(), pal::ACTIVE_FILL());
                }
                if self.doc.active_is_vector() {
                    super::widgets::pill_badge(ui, "VECTOR", Color32::from_rgb(100, 215, 225), pal::BG_INPUT());
                }
                if self.doc.camera.enabled && self.doc.camera.preview {
                    super::widgets::pill_badge(ui, "CÁMARA", pal::HIGHLIGHT(), pal::BG_INPUT());
                }
                if self.transparent_ink {
                    super::widgets::pill_badge(ui, "TRANSPARENTE", pal::DANGER(), pal::BG_INPUT());
                }
                ui.add(egui::Label::new(egui::RichText::new(&self.status_msg).size(10.5).color(pal::TEXT_DIM())).truncate());
            });
            if open_crash_report {
                self.open_bug_report(crate::telemetry::BugCategory::Crash);
            }
        });
    }
}
