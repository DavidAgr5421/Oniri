//! Comandos de edición: portapapeles (interno + del sistema), rellenar/borrar selección,
//! conversiones de color, voltear/rotar capa, orden de capas, menús Ver y Ventana.
use super::prelude::*;
use crate::shortcuts::Action;
use crate::clipboard::{self, ClipMark};
use crate::document::{SelectMode, XForm};

fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let mut b = egui::Button::new(label);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(pal::TEXT_DIM()));
    }
    ui.add_enabled(enabled, b)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasteTarget {
    Auto,
    NewLayer,
    CurrentCel,
    NewCel,
}

/// Portapapeles compartido entre todas las pestañas y ventanas de Oniri.
/// Vive en `UiState` (fuera de `DocTabSnapshot`) y mantiene **separados** el portapapeles de
/// dibujo/cel único del portapapeles de grupo de cels (`frames`).
#[derive(Default)]
pub(crate) struct SharedClipboard {
    pub frames: Option<std::sync::Arc<crate::document::FrameClip>>,
    /// Marca del portapapeles del sistema al copiar `frames` en este proceso.
    pub frames_mark: Option<ClipMark>,
    /// Último `clip_id` observado en `disk_path` (para detectar copias desde otra ventana).
    pub last_disk_id: Option<u64>,
    /// Copia compartida del dibujo/selección entre pestañas (nunca pisada por `frames`).
    pub drawing: Option<crate::document::Floating>,
    /// Marca del portapapeles del sistema tras la última copia o importación de dibujo.
    pub drawing_mark: Option<ClipMark>,
    /// Copia compartida de cel único (`Copiar cel` / `Pegar cel`) entre pestañas.
    pub single_cel: Option<crate::tiles::TiledSurface>,
    /// Ruta del archivo binario compartido entre procesos (`None` en pruebas unitarias).
    pub disk_path: Option<std::path::PathBuf>,
}

#[derive(Default)]
pub(crate) struct EditMenuUi {}

impl OniriApp {
    fn draw_rgb(&self) -> [u8; 3] {
        self.brush_color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// Igual que `report` (para usarlo dentro de closures que ya prestan `self.doc`).
    pub(crate) fn report_mut(&mut self, r: Result<(), &'static str>, ok: &str) {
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
                self.ui.shared_clip.drawing = Some(f.clone());
                let written = clipboard::write_system_image(f.w, f.h, &f.rgba);
                // Si no se pudo escribir, el portapapeles del sistema sigue siendo el de antes: su
                // marca actual basta para que Ctrl+V use la copia interna.
                self.ui.shared_clip.drawing_mark = if written { Some(clipboard::mark(&f.rgba)) } else { clipboard::quick_mark() };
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
        if clipboard::unchanged_since(self.ui.shared_clip.drawing_mark) {
            return Ok(());
        }
        let image = clipboard::read_system_image()?;
        if let Some(px) = image {
            let mark = clipboard::mark(&px.rgba);
            if Some(mark) != self.ui.shared_clip.drawing_mark {
                self.doc.set_clipboard_image(px.rgba, px.w, px.h);
                self.ui.shared_clip.drawing = self.doc.clipboard_image().cloned();
                self.ui.shared_clip.drawing_mark = Some(mark);
            }
        }
        Ok(())
    }

    /// Pega en el cel activo si es una carpeta de animación raster, o como capa nueva en caso contrario.
    /// Si el portapapeles del sistema tiene una imagen distinta de la que copió Oniri, usa esa.
    pub(crate) fn edit_paste(&mut self) {
        self.edit_paste_with(PasteTarget::Auto);
    }

    pub(crate) fn edit_paste_as_layer(&mut self) {
        self.edit_paste_with(PasteTarget::NewLayer);
    }

    pub(crate) fn edit_paste_into_cel(&mut self) {
        self.edit_paste_with(PasteTarget::CurrentCel);
    }

    pub(crate) fn edit_paste_new_cel(&mut self) {
        self.edit_paste_with(PasteTarget::NewCel);
    }

    pub(crate) fn import_image_into_cel(&mut self, new_cel: bool) {
        if !self.doc.active_layer().is_some_and(|l| l.animated && !l.vector && !l.folder) {
            self.status_msg = "Selecciona una capa de animación raster".into();
            return;
        }
        let Some(path) = rfd::FileDialog::new().add_filter("Imágenes", &["png", "jpg", "jpeg"]).pick_file() else {
            return;
        };
        let img = match image::open(&path) {
            Ok(i) => i,
            Err(e) => {
                self.status_msg = format!("Error al abrir la imagen: {e}");
                return;
            }
        };
        let rgba = img.to_rgba8();
        let (w, h) = (rgba.width(), rgba.height());
        if self.doc.is_transforming() {
            self.tf_commit();
        }
        match self.doc.place_image_into_cel(rgba.into_raw(), w, h, new_cel) {
            Ok(()) => {
                self.begin_gizmo_with(XForm::default());
                self.status_msg = "Imagen colocada en cel: ajústala y pulsa Enter".into();
            }
            Err(e) => self.status_msg = e.into(),
        }
    }

    pub(crate) fn edit_paste_with(&mut self, target: PasteTarget) {
        if self.doc.is_transforming() {
            self.tf_commit();
        }
        if let Err(e) = self.import_system_clipboard() {
            self.status_msg = e;
            return;
        }
        if self.doc.clipboard_image().is_none() {
            if let Some(shared) = self.ui.shared_clip.drawing.clone() {
                self.doc.set_clipboard_image(shared.rgba, shared.w, shared.h);
            }
        }
        if self.doc.clipboard_image().is_none() {
            if target == PasteTarget::Auto && self.has_any_frame_clipboard() {
                self.frame_command(crate::ui::timeline::FrameCmd::Paste);
                return;
            }
            self.status_msg = "No hay ninguna imagen copiada en Oniri ni en el portapapeles del sistema".into();
            return;
        }
        let to_anim = match target {
            PasteTarget::Auto => self.doc.active_layer().is_some_and(|l| l.animated && !l.vector && !l.folder),
            PasteTarget::NewLayer => false,
            PasteTarget::CurrentCel | PasteTarget::NewCel => true,
        };
        let res = match target {
            PasteTarget::Auto => self.doc.paste(),
            PasteTarget::NewLayer => self.doc.paste_as_new_layer(),
            PasteTarget::CurrentCel => self.doc.paste_into_current_cel(),
            PasteTarget::NewCel => self.doc.paste_into_new_cel(),
        };
        match res {
            Ok(()) => {
                self.begin_gizmo_with(XForm::default());
                self.status_msg = if to_anim {
                    "Pegado en cel: colócalo y pulsa Enter"
                } else {
                    "Pegado: colócalo y pulsa Enter"
                }
                .into();
            }
            Err(e) => self.status_msg = e.into(),
        }
    }

    /// Ctrl+C / Ctrl+X / Ctrl+V llegan como eventos Copy/Cut/Paste en egui (no como teclas).
    /// Ctrl+V sin texto en el portapapeles no llega como evento: lo registra el gancho de
    /// mensajes (`clipboard`). La petición se consume siempre; si no se aplica aquí, se descarta.
    pub(crate) fn edit_shortcuts(&mut self, ctx: &egui::Context) {
        let key_paste = clipboard::take_paste_request();
        let mut frame_req = clipboard::take_frame_clip_request();
        if self.doc.is_transforming() || ctx.wants_keyboard_input() {
            return;
        }
        let (mut copy, mut cut, mut paste) = (false, false, key_paste);
        ctx.input(|i| {
            let no_alt = !i.modifiers.alt;
            for e in &i.events {
                match e {
                    egui::Event::Copy if no_alt => copy = true,
                    egui::Event::Cut if no_alt => cut = true,
                    egui::Event::Paste(_) if no_alt => paste = true,
                    egui::Event::Copy if frame_req.is_none() => frame_req = Some(clipboard::FrameClipKey::Copy),
                    egui::Event::Cut if frame_req.is_none() => frame_req = Some(clipboard::FrameClipKey::Cut),
                    egui::Event::Paste(_) if frame_req.is_none() => {
                        frame_req = Some(if i.modifiers.shift {
                            clipboard::FrameClipKey::PasteInsert
                        } else {
                            clipboard::FrameClipKey::Paste
                        });
                    }
                    egui::Event::Key { key: egui::Key::V, pressed: true, modifiers, .. }
                        if modifiers.command && !modifiers.alt && !modifiers.shift =>
                    {
                        paste = true;
                    }
                    _ => {}
                }
            }
        });
        if let Some(req) = frame_req {
            use clipboard::FrameClipKey as K;
            use crate::ui::timeline::FrameCmd as C;
            let (mods, key, cmd) = match req {
                K::Copy => (egui::Modifiers::COMMAND | egui::Modifiers::ALT, egui::Key::C, C::Copy),
                K::Cut => (egui::Modifiers::COMMAND | egui::Modifiers::ALT, egui::Key::X, C::Cut),
                K::Paste => (egui::Modifiers::COMMAND | egui::Modifiers::ALT, egui::Key::V, C::Paste),
                K::PasteInsert => (egui::Modifiers::COMMAND | egui::Modifiers::ALT | egui::Modifiers::SHIFT, egui::Key::V, C::PasteInsert),
            };
            ctx.input_mut(|i| {
                let _ = i.consume_key(mods, key);
            });
            self.frame_command(cmd);
            return;
        }
        if (copy || cut || paste) && self.timeline_clipboard(ctx, copy, cut, paste) {
            return;
        }
        if copy {
            self.edit_copy(false);
        } else if cut {
            self.edit_copy(true);
        } else if paste {
            self.edit_paste();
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
        let anim_raster = self.doc.active_layer().is_some_and(|l| l.animated && !l.vector && !l.folder);
        if menu_item(ui, "Pegar imagen en este cel", "", anim_raster).clicked() {
            self.edit_paste_into_cel();
            ui.close_menu();
        }
        if menu_item(ui, "Pegar imagen en cel nuevo", "", anim_raster).clicked() {
            self.edit_paste_new_cel();
            ui.close_menu();
        }
        if menu_item(ui, "Pegar como capa nueva", "", true).clicked() {
            self.edit_paste_as_layer();
            ui.close_menu();
        }
        let paste_frames_sc = self.sc(Action::PasteFrames);
        if menu_item(ui, "Pegar grupo de cels", &paste_frames_sc, self.has_any_frame_clipboard()).clicked() {
            self.frame_command(crate::ui::timeline::FrameCmd::Paste);
            ui.close_menu();
        }
        ui.separator();
        if menu_item(ui, "Borrar fuera de la selección", "", sel).clicked() {
            let r = self.doc.delete_outside_selection();
            self.report(r, "Borrado fuera de la selección");
            ui.close_menu();
        }
        if menu_item(ui, "Rellenar con color de dibujo", &self.sc(Action::FillColor), true).clicked() {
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
        if menu_item(ui, "Crear carpeta e insertar capa", &self.sc(Action::GroupFolder), !is_paper).clicked() {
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
        if menu_item(ui, "Combinar capas visibles", &self.sc(Action::MergeVisible), true).clicked() {
            let r = self.doc.merge_visible(false);
            self.report(r, "Capas visibles combinadas");
            ui.close_menu();
        }
        if menu_item(ui, "Combinar visibles en capa nueva", &self.sc(Action::MergeVisibleNew), true).clicked() {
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

    /// Ítems de Selección añadidos en la fase 1.
    pub(crate) fn menu_selection_extra(&mut self, ui: &mut egui::Ui) {
        let has = self.doc.has_selection();
        if menu_item(ui, "Volver a seleccionar", &self.sc(Action::Reselect), !has).clicked() {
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
        if menu_item(ui, "Acercar", &self.sc(Action::ZoomIn), true).clicked() {
            self.zoom_stepped(true);
            ui.close_menu();
        }
        if menu_item(ui, "Alejar", &self.sc(Action::ZoomOut), true).clicked() {
            self.zoom_stepped(false);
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
}
