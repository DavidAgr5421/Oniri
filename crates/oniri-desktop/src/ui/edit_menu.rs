//! Fase 1 de comandos de CSP: portapapeles (interno + del sistema), rellenar/borrar selección,
//! conversiones de color, voltear/rotar capa, orden de capas, menús Ver y Ventana.
use super::prelude::*;
use crate::clipboard::{self, ClipMark};
use crate::document::{SelectMode, XForm};

fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let mut b = egui::Button::new(label);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(pal::TEXT_DIM()));
    }
    ui.add_enabled(enabled, b)
}

#[derive(Default)]
pub(crate) struct EditMenuUi {
    /// Estado del portapapeles del sistema tras la última copia de Oniri (o la última imagen
    /// importada de él). Si coincide con el actual, la copia interna es la más reciente.
    copy_mark: Option<ClipMark>,
}

impl OniriApp {
    fn draw_rgb(&self) -> [u8; 3] {
        self.brush_color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// Igual que `report` (para usarlo dentro de closures que ya prestan `self.doc`).
    fn report_mut(&mut self, r: Result<(), &'static str>, ok: &str) {
        self.report(r, ok)
    }

    fn report(&mut self, r: Result<(), &'static str>, ok: &str) {
        match r {
            Ok(()) => self.status_msg = ok.into(),
            Err(e) => self.status_msg = e.into(),
        }
    }

    // ----- Portapapeles -----------------------------------------------------

    pub(crate) fn edit_copy(&mut self, cut: bool) {
        let r = if cut { self.doc.cut_selection() } else { self.doc.copy_selection() };
        let mut msg = if cut { "Cortado" } else { "Copiado" }.to_string();
        if r.is_ok() {
            if let Some(f) = self.doc.clipboard_image() {
                let img = arboard::ImageData { width: f.w as usize, height: f.h as usize, bytes: std::borrow::Cow::Borrowed(&f.rgba) };
                let written = arboard::Clipboard::new().and_then(|mut c| c.set_image(img)).is_ok();
                // Si no se pudo escribir, el portapapeles del sistema sigue siendo el de antes: su
                // marca actual basta para que Ctrl+V use la copia interna.
                self.ui.edit.copy_mark = if written { Some(clipboard::mark(&f.rgba)) } else { clipboard::quick_mark() };
                if !written {
                    msg.push_str(" (no se pudo copiar al portapapeles del sistema; Ctrl+V pega la copia interna)");
                }
            }
        }
        self.report(r, &msg);
    }

    /// Si el portapapeles del sistema cambió desde la última copia de Oniri, importa su imagen
    /// (bitmap o primer archivo de imagen copiado en el Explorador) al portapapeles interno.
    /// Sin imagen utilizable no hace nada y se pega la copia interna.
    fn import_system_clipboard(&mut self) -> Result<(), String> {
        if clipboard::unchanged_since(self.ui.edit.copy_mark) {
            return Ok(());
        }
        let Ok(mut cb) = arboard::Clipboard::new() else { return Ok(()) };
        let image = match cb.get_image() {
            Ok(img) => {
                let (w, h) = (img.width as u32, img.height as u32);
                let mut rgba = img.bytes.into_owned();
                clipboard::opaque_if_alpha_unused(&mut rgba);
                Some(clipboard::Pixels { w, h, rgba })
            }
            Err(e) => {
                let files = cb.get().file_list().unwrap_or_default();
                let from_file = clipboard::image_from_files(&files)?;
                // Sin imagen en el portapapeles se pega la copia interna; si la había pero no se
                // pudo leer, se avisa en vez de pegar en silencio algo más antiguo.
                if from_file.is_none() && !matches!(e, arboard::Error::ContentNotAvailable) {
                    return Err(format!("No se pudo leer la imagen del portapapeles: {e}"));
                }
                from_file
            }
        };
        if let Some(px) = image {
            let mark = clipboard::mark(&px.rgba);
            if Some(mark) != self.ui.edit.copy_mark {
                self.doc.set_clipboard_image(px.rgba, px.w, px.h);
                self.ui.edit.copy_mark = Some(mark);
            }
        }
        Ok(())
    }

    /// Pega como capa nueva y entra en transformación para colocarla (como CSP).
    /// Si el portapapeles del sistema tiene una imagen distinta de la que copió Oniri, usa esa.
    pub(crate) fn edit_paste(&mut self) {
        if let Err(e) = self.import_system_clipboard() {
            self.status_msg = e;
            return;
        }
        if self.doc.clipboard_image().is_none() {
            self.status_msg = "No hay ninguna imagen copiada en Oniri ni en el portapapeles del sistema".into();
            return;
        }
        match self.doc.paste() {
            Ok(()) => {
                self.begin_gizmo_with(XForm::default());
                self.status_msg = "Pegado: colócalo y pulsa Enter".into();
            }
            Err(e) => self.status_msg = e.into(),
        }
    }

    /// Ctrl+C / Ctrl+X / Ctrl+V llegan como eventos Copy/Cut/Paste en egui (no como teclas).
    /// Ctrl+V sin texto en el portapapeles no llega como evento: lo registra el gancho de
    /// mensajes (`clipboard`). La petición se consume siempre; si no se aplica aquí, se descarta.
    pub(crate) fn edit_shortcuts(&mut self, ctx: &egui::Context) {
        let key_paste = clipboard::take_paste_request();
        if self.doc.is_transforming() || ctx.wants_keyboard_input() {
            return;
        }
        let (mut copy, mut cut, mut paste) = (false, false, key_paste);
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Copy => copy = true,
                    egui::Event::Cut => cut = true,
                    egui::Event::Paste(_) => paste = true,
                    egui::Event::Key { key: egui::Key::V, pressed: true, modifiers, .. } if modifiers.command => paste = true,
                    _ => {}
                }
            }
        });
        if copy {
            self.edit_copy(false);
        } else if cut {
            self.edit_copy(true);
        } else if paste {
            self.edit_paste();
        }
        let shift_cmd = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        if ctx.input_mut(|i| i.consume_key(shift_cmd, egui::Key::D)) {
            self.doc.reselect();
        }
    }

    // ----- Menús -------------------------------------------------------------

    /// Ítems de Edición: portapapeles, rellenar, conversiones, voltear/rotar.
    pub(crate) fn menu_edit_extra(&mut self, ui: &mut egui::Ui) {
        let sel = self.doc.has_selection();
        if menu_item(ui, "Cortar", "Ctrl+X", true).clicked() {
            self.edit_copy(true);
            ui.close_menu();
        }
        if menu_item(ui, "Copiar", "Ctrl+C", true).clicked() {
            self.edit_copy(false);
            ui.close_menu();
        }
        if menu_item(ui, "Pegar", "Ctrl+V", true).clicked() {
            self.edit_paste();
            ui.close_menu();
        }
        ui.separator();
        if menu_item(ui, "Borrar fuera de la selección", "", sel).clicked() {
            let r = self.doc.delete_outside_selection();
            self.report(r, "Borrado fuera de la selección");
            ui.close_menu();
        }
        if menu_item(ui, "Rellenar con color de dibujo", "Alt+Supr", true).clicked() {
            let r = if self.doc.editing_mask() {
                self.doc.fill_mask(false)
            } else {
                let c = self.draw_rgb();
                self.doc.fill_selection(c)
            };
            self.report(r, "Relleno");
            ui.close_menu();
        }
        ui.separator();
        if menu_item(ui, "Convertir brillo en opacidad", "", true).clicked() {
            let r = self.doc.brightness_to_opacity();
            self.report(r, "Brillo convertido en opacidad");
            ui.close_menu();
        }
        if menu_item(ui, "Convertir a color de dibujo", "", true).clicked() {
            let c = self.draw_rgb();
            let r = self.doc.convert_to_drawing_color(c);
            self.report(r, "Convertido a color de dibujo");
            ui.close_menu();
        }
        ui.separator();
        ui.menu_button("Voltear / rotar", |ui| {
            if menu_item(ui, "Voltear horizontal", "", true).clicked() {
                let r = self.doc.flip_active(true);
                self.report(r, "Volteado horizontal");
                ui.close_menu();
            }
            if menu_item(ui, "Voltear vertical", "", true).clicked() {
                let r = self.doc.flip_active(false);
                self.report(r, "Volteado vertical");
                ui.close_menu();
            }
            ui.separator();
            for (label, k) in [("Rotar 90° a la derecha", 1), ("Rotar 90° a la izquierda", 3), ("Rotar 180°", 2)] {
                if menu_item(ui, label, "", true).clicked() {
                    let r = self.doc.rotate_active(k);
                    self.report(r, "Rotado");
                    ui.close_menu();
                }
            }
        });
    }

    /// Ítems de Capa: orden, mostrar solo esta, selección desde capa.
    pub(crate) fn menu_layer_extra(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Orden", |ui| {
            if menu_item(ui, "Traer al frente", "Ctrl+Shift+]", true).clicked() {
                self.doc.move_active_to(true);
                ui.close_menu();
            }
            if menu_item(ui, "Subir", "Ctrl+]", true).clicked() {
                self.doc.move_active(1);
                ui.close_menu();
            }
            if menu_item(ui, "Bajar", "Ctrl+[", true).clicked() {
                self.doc.move_active(-1);
                ui.close_menu();
            }
            if menu_item(ui, "Enviar al fondo", "Ctrl+Shift+[", true).clicked() {
                self.doc.move_active_to(false);
                ui.close_menu();
            }
        });
        if menu_item(ui, "Mostrar solo esta capa", "", true).clicked() {
            self.doc.show_only_active();
            ui.close_menu();
        }
        if menu_item(ui, "Selección desde capa", "", true).clicked() {
            let r = self.doc.select_from_layer(SelectMode::New);
            self.report(r, "Selección creada desde la capa");
            ui.close_menu();
        }
    }

    /// Ítems de Capa: carpetas, máscaras y combinaciones.
    pub(crate) fn menu_layer_tree(&mut self, ui: &mut egui::Ui) {
        let a = self.doc.active;
        let (is_folder, has_parent, is_paper) =
            self.doc.layers.get(a).map_or((false, false, true), |l| (l.folder, l.parent.is_some(), l.paper.is_some()));
        let has_mask = self.doc.active_has_mask();
        let sel = self.doc.has_selection();
        if menu_item(ui, "Nueva carpeta", "", true).clicked() {
            self.doc.add_folder();
            ui.close_menu();
        }
        if menu_item(ui, "Crear carpeta e insertar capa", "Ctrl+G", !is_paper).clicked() {
            self.doc.group_active_into_folder();
            ui.close_menu();
        }
        if menu_item(ui, "Desagrupar carpeta", "", is_folder).clicked() {
            self.doc.ungroup_folder(a);
            ui.close_menu();
        }
        if menu_item(ui, "Sacar de la carpeta", "", has_parent).clicked() {
            let r = self.doc.move_out_of_folder(a);
            self.report(r, "Capa sacada de la carpeta");
            ui.close_menu();
        }
        ui.separator();
        ui.add_enabled_ui(!is_paper, |ui| {
            ui.menu_button("Máscara de capa", |ui| {
                ui.set_min_width(230.0);
                let add_label = if sel { "Ocultar fuera de la selección" } else { "Añadir máscara" };
                if menu_item(ui, add_label, "", !has_mask).clicked() {
                    let r = self.doc.add_mask();
                    self.report(r, "Máscara añadida");
                    ui.close_menu();
                }
                if menu_item(ui, "Ocultar selección", "", sel).clicked() {
                    let r = self.doc.mask_selection();
                    self.report(r, "Selección ocultada");
                    ui.close_menu();
                }
                ui.separator();
                if menu_item(ui, "Aplicar máscara", "", has_mask && !is_folder).clicked() {
                    let r = self.doc.apply_mask();
                    self.doc.edit_mask = false;
                    self.report(r, "Máscara aplicada");
                    ui.close_menu();
                }
                if menu_item(ui, "Eliminar máscara", "", has_mask).clicked() {
                    let r = self.doc.delete_mask();
                    self.doc.edit_mask = false;
                    self.report(r, "Máscara eliminada");
                    ui.close_menu();
                }
                if menu_item(ui, "Invertir máscara", "", has_mask).clicked() {
                    let r = self.doc.invert_mask();
                    self.report(r, "Máscara invertida");
                    ui.close_menu();
                }
                ui.separator();
                let mut on = self.doc.layers.get(a).is_some_and(|l| l.mask_enabled);
                if ui.add_enabled(has_mask, egui::Checkbox::new(&mut on, "Activar máscara")).changed() {
                    self.doc.set_mask_enabled(on);
                }
                let mut ed = self.doc.editing_mask();
                if ui.add_enabled(has_mask, egui::Checkbox::new(&mut ed, "Editar máscara")).changed() {
                    self.doc.edit_mask = ed;
                }
            });
        });
        ui.separator();
        if menu_item(ui, "Combinar carpeta", "", is_folder).clicked() {
            let r = self.doc.merge_folder(a);
            self.report(r, "Carpeta combinada");
            ui.close_menu();
        }
        if menu_item(ui, "Combinar capas visibles", "Ctrl+Shift+E", true).clicked() {
            let r = self.doc.merge_visible(false);
            self.report(r, "Capas visibles combinadas");
            ui.close_menu();
        }
        if menu_item(ui, "Combinar visibles en capa nueva", "Ctrl+Shift+Alt+E", true).clicked() {
            let r = self.doc.merge_visible(true);
            self.report(r, "Visibles combinadas en una capa nueva");
            ui.close_menu();
        }
        if menu_item(ui, "Acoplar imagen", "", true).clicked() {
            let r = self.doc.flatten();
            self.report(r, "Imagen acoplada");
            ui.close_menu();
        }
    }

    /// Atajos de orden de capas (Ctrl+[ / Ctrl+], con Shift: al fondo / al frente).
    pub(crate) fn layer_order_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() {
            return;
        }
        let c = egui::Modifiers::COMMAND;
        let cs = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let csa = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT | egui::Modifiers::ALT;
        ctx.input_mut(|i| {
            if i.consume_key(csa, egui::Key::E) {
                let r = self.doc.merge_visible(true);
                self.report_mut(r, "Visibles combinadas en una capa nueva");
            } else if i.consume_key(cs, egui::Key::CloseBracket) {
                self.doc.move_active_to(true);
            } else if i.consume_key(cs, egui::Key::OpenBracket) {
                self.doc.move_active_to(false);
            } else if i.consume_key(c, egui::Key::CloseBracket) {
                self.doc.move_active(1);
            } else if i.consume_key(c, egui::Key::OpenBracket) {
                self.doc.move_active(-1);
            } else if i.consume_key(egui::Modifiers::ALT, egui::Key::Delete) || i.consume_key(egui::Modifiers::ALT, egui::Key::Backspace) {
                if self.doc.editing_mask() {
                    let _ = self.doc.fill_mask(false);
                } else {
                    let col = self.brush_color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
                    let _ = self.doc.fill_selection(col);
                }
            } else if i.consume_key(c, egui::Key::G) {
                self.doc.group_active_into_folder();
            } else if i.consume_key(cs, egui::Key::E) {
                let r = self.doc.merge_visible(false);
                self.report_mut(r, "Capas visibles combinadas");
            }
        });
    }

    /// Ítems de Selección añadidos en la fase 1.
    pub(crate) fn menu_selection_extra(&mut self, ui: &mut egui::Ui) {
        let has = self.doc.has_selection();
        if menu_item(ui, "Volver a seleccionar", "Ctrl+Shift+D", !has).clicked() {
            self.doc.reselect();
            ui.close_menu();
        }
        ui.add_enabled_ui(has, |ui| {
            ui.menu_button("Difuminar borde", |ui| {
                for px in [1.0f32, 2.0, 4.0, 8.0, 16.0] {
                    if ui.button(format!("{px} px")).clicked() {
                        self.doc.feather_selection(px);
                        ui.close_menu();
                    }
                }
            });
            ui.menu_button("Borde de selección", |ui| {
                for px in [2, 4, 8, 16] {
                    if ui.button(format!("{px} px")).clicked() {
                        self.doc.border_selection(px);
                        ui.close_menu();
                    }
                }
            });
        });
    }

    /// Menú Ver: zoom, volteo, rotación (en tool_shape), cuadrícula.
    pub(crate) fn menu_view_extra(&mut self, ui: &mut egui::Ui) {
        if menu_item(ui, "Acercar", "Ctrl++", true).clicked() {
            self.zoom_by(1.25);
            ui.close_menu();
        }
        if menu_item(ui, "Alejar", "Ctrl+-", true).clicked() {
            self.zoom_by(0.8);
            ui.close_menu();
        }
        if menu_item(ui, "Zoom 200%", "", true).clicked() {
            self.viewport.zoom = 2.0;
            self.viewport.pan = egui::Vec2::ZERO;
            ui.close_menu();
        }
        ui.separator();
        let mut fx = self.viewport.flip_x;
        if ui.checkbox(&mut fx, "Voltear horizontal  (F)").changed() {
            self.viewport.flip_x = fx;
        }
        let mut fy = self.viewport.flip_y;
        if ui.checkbox(&mut fy, "Voltear vertical  (Shift+F)").changed() {
            self.viewport.flip_y = fy;
        }
        if menu_item(ui, "Restablecer rotación y volteo", "", true).clicked() {
            self.viewport.rotation_rad = 0.0;
            self.viewport.flip_x = false;
            self.viewport.flip_y = false;
            ui.close_menu();
        }
        ui.separator();
        ui.checkbox(&mut self.viewport.show_grid, "Cuadrícula  (Ctrl+')");
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Paso").color(pal::TEXT_DIM()));
            ui.add(egui::DragValue::new(&mut self.viewport.grid_px).range(4.0..=1024.0).suffix(" px"));
        });
    }

    /// Menú Ventana: mostrar/ocultar paneles y restablecer la disposición.
    pub(crate) fn menu_window(&mut self, ui: &mut egui::Ui) {
        let l = &mut self.appearance.layout;
        ui.checkbox(&mut l.show_left_dock, "Herramientas y color");
        ui.checkbox(&mut l.show_layers, "Capas");
        ui.checkbox(&mut l.show_timeline, "Línea de tiempo");
        ui.checkbox(&mut l.show_command_bar, "Barra de comandos");
        ui.checkbox(&mut l.show_status_bar, "Barra de estado");
        ui.separator();
        if menu_item(ui, "Ocultar / mostrar todos los paneles", "Tab", true).clicked() {
            self.toggle_all_panels();
            ui.close_menu();
        }
        if menu_item(ui, "Restablecer disposición", "", true).clicked() {
            let l = &mut self.appearance.layout;
            l.show_left_dock = true;
            l.show_layers = true;
            l.show_timeline = true;
            l.show_command_bar = true;
            l.show_status_bar = true;
            ui.close_menu();
        }
    }

    /// Tab (como CSP): oculta todos los paneles; otra vez los devuelve.
    pub(crate) fn toggle_all_panels(&mut self) {
        let l = &mut self.appearance.layout;
        let any = l.show_left_dock || l.show_layers || l.show_timeline;
        l.show_left_dock = !any;
        l.show_layers = !any;
        l.show_timeline = !any;
    }
}
