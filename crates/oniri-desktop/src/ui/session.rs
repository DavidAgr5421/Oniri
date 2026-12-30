//! Ciclo de vida del documento: sustitución única (Nuevo / Abrir / importar .clip), detección de
//! cambios sin guardar y aviso Guardar / No guardar / Cancelar (también al cerrar la ventana).

use super::io_ui::ClipDone;
use super::prelude::*;
use crate::document::{FrameRange, Ranges};
use std::path::PathBuf;
use std::time::Instant;

/// Acción que descartaría el documento actual y espera la respuesta del aviso.
pub(crate) enum PendingAction {
    New,
    QuickNew(Box<(super::new_doc::DocSpec, String)>),
    Open,
    OpenPath(PathBuf),
    ImportClip,
    /// Una importación terminada cuando había cambios sin guardar.
    ApplyClip(Box<ClipDone>),
    /// Cierre de una pestaña con cambios sin guardar (`doc_id`).
    CloseTab(u64),
    Quit,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Save,
    Discard,
    Cancel,
}

/// Estado del contenido en un instante (hash streaming sin reservas de heap).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct DocStamp {
    pub(super) serial: u64,
    pub(super) hash: u128,
}

#[derive(Default)]
pub(crate) struct SessionUi {
    /// Contenido en el último guardado / apertura / creación.
    saved: Option<DocStamp>,
    /// Contenido que el usuario aceptó descartar. Solo vale mientras se ejecuta la acción
    /// aprobada: una importación lanzada por ella se lo lleva consigo (`ClipJob`).
    pub(super) discard_ok: Option<DocStamp>,
    confirm: Option<PendingAction>,
    /// Importación terminada cuyo aviso quedó tapado por el de salir.
    held_import: Option<Box<ClipDone>>,
    /// Cierre ya autorizado (sin cambios que perder o descartados).
    quit: bool,
    quit_sent: bool,
    /// Nombre del documento sin archivo (título y nombre sugerido al guardar).
    pub doc_name: Option<String>,
    /// Cola de pestañas sucias pendientes de confirmar cierre (`Close Others` / `Close All` / `Quit`).
    close_queue: Vec<u64>,
    /// Si `true`, al vaciar `close_queue` se cierra la aplicación.
    close_then_quit: bool,
}

impl SessionUi {
    pub(super) fn is_saved_stamp(&self, stamp: &DocStamp) -> bool {
        self.saved.as_ref() == Some(stamp)
    }

    pub(super) fn saved_stamp(&self) -> Option<DocStamp> {
        self.saved
    }

    pub(super) fn set_saved_stamp(&mut self, stamp: Option<DocStamp>) {
        self.saved = stamp;
    }
}

impl OniriApp {
    pub(super) fn doc_stamp(&self) -> DocStamp {
        DocStamp { serial: self.doc.edit_serial(), hash: crate::io::content_hash(&self.doc, self.fps, self.frame_range()) }
    }

    pub(crate) fn mark_saved(&mut self) {
        self.ui.session.saved = Some(self.doc_stamp());
    }

    pub(super) fn mark_unsaved(&mut self) {
        self.ui.session.saved = None;
    }

    /// Operación a medias cuyo resultado aún no está en el historial.
    pub(super) fn edit_in_progress(&self) -> bool {
        self.doc.is_stroking() || self.doc.is_transforming() || self.doc.is_liquifying()
    }

    /// ¿Se perdería algo al descartar el documento? Ante la duda, sí.
    pub(crate) fn has_unsaved_changes(&self) -> bool {
        if self.edit_in_progress() {
            return true;
        }
        let Some(saved) = &self.ui.session.saved else {
            return true;
        };
        if saved.serial != self.doc.edit_serial() {
            return true;
        }
        saved.hash != crate::io::content_hash(&self.doc, self.fps, self.frame_range())
    }

    /// Como `has_unsaved_changes`, salvo el contenido exacto que `approved` autorizó descartar.
    pub(super) fn needs_discard_prompt(&self, approved: Option<&DocStamp>) -> bool {
        if !self.has_unsaved_changes() {
            return false;
        }
        if self.edit_in_progress() {
            return true;
        }
        let Some(ok) = approved else {
            return true;
        };
        if ok.serial != self.doc.edit_serial() {
            return true;
        }
        ok.hash != crate::io::content_hash(&self.doc, self.fps, self.frame_range())
    }

    /// ¿Hay un aviso de cambios sin guardar abierto?
    pub(crate) fn confirm_open(&self) -> bool {
        self.ui.session.confirm.is_some()
    }

    /// ¿Hay un diálogo que bloquea lienzo, navegación, atajos y trazos?
    pub(crate) fn modal_open(&self) -> bool {
        self.welcome_open() || self.recovery_open() || self.pen_dialog_open() || self.keys_dialog_open() || self.new_doc_open() || self.subtool_dialog_open() || self.workspace_dialog_open() || self.panel_dragging() || self.ui.session.confirm.is_some()
    }

    /// Cierra lo que depende de que siga llegando entrada (al abrir un diálogo). El contenido
    /// flotante de una transformación se conserva.
    pub(super) fn end_interactions(&mut self) {
        self.stroke_end();
        self.brush_resize = None;
        self.liquify_finish();
        self.text_commit();
        self.doc.end_range_edit();
        self.doc.motion_close();
        self.doc.camera_close();
        self.is_playing = false;
    }

    /// Confirma todo lo pendiente antes de guardar: si no, el archivo saldría sin ello.
    pub(super) fn finish_pending_edits(&mut self) {
        let playing = self.is_playing;
        self.end_interactions();
        self.is_playing = playing;
        if self.doc.is_transforming() {
            self.tf_commit();
        }
        // Un arrastre de la mesa de luz a medias se confirma antes de guardar o cambiar de documento.
        self.doc.lt_commit();
    }

    /// Ejecuta `action`, avisando antes si hay cambios sin guardar.
    pub(super) fn request(&mut self, action: PendingAction) {
        if self.ui.session.confirm.is_some() {
            return;
        }
        if self.has_unsaved_changes() {
            self.end_interactions();
            self.ui.session.confirm = Some(action);
        } else {
            self.run_action(action);
        }
    }

    pub(crate) fn request_new_document(&mut self) {
        self.open_new_doc_dialog();
    }

    pub(crate) fn request_close_active_tab(&mut self) {
        self.request_close_tab(self.active_tab_index());
    }

    pub(crate) fn request_close_tab(&mut self, idx: usize) {
        if self.ui.session.confirm.is_some() || idx >= self.tab_count() {
            return;
        }
        let doc_id = self.ui.tabs.slots[idx].id();
        self.ui.session.close_queue.clear();
        self.ui.session.close_then_quit = false;
        if self.tab_is_dirty(idx) {
            self.switch_tab(idx);
            self.end_interactions();
            self.ui.session.confirm = Some(PendingAction::CloseTab(doc_id));
        } else {
            self.close_tab_immediate(idx);
        }
    }

    pub(crate) fn request_close_other_tabs(&mut self, keep_idx: usize) {
        if self.ui.session.confirm.is_some() || keep_idx >= self.tab_count() {
            return;
        }
        let keep_id = self.ui.tabs.slots[keep_idx].id();
        let ids: Vec<u64> = self
            .ui
            .tabs
            .slots
            .iter()
            .map(|s| s.id())
            .filter(|&id| id != keep_id)
            .collect();
        self.ui.session.close_queue = ids;
        self.ui.session.close_then_quit = false;
        self.advance_close_queue();
    }

    pub(crate) fn request_close_all_tabs(&mut self) {
        if self.ui.session.confirm.is_some() {
            return;
        }
        let ids: Vec<u64> = self.ui.tabs.slots.iter().map(|s| s.id()).collect();
        self.ui.session.close_queue = ids;
        self.ui.session.close_then_quit = false;
        self.advance_close_queue();
    }

    fn advance_close_queue(&mut self) {
        while !self.ui.session.close_queue.is_empty() {
            let id = self.ui.session.close_queue[0];
            let Some(idx) = self.tab_index_by_id(id) else {
                self.ui.session.close_queue.remove(0);
                continue;
            };
            if !self.tab_is_dirty(idx) {
                self.ui.session.close_queue.remove(0);
                if !self.ui.session.close_then_quit {
                    self.close_tab_immediate(idx);
                }
                continue;
            }
            self.switch_tab(idx);
            self.end_interactions();
            self.ui.session.confirm = Some(if self.ui.session.close_then_quit {
                PendingAction::Quit
            } else {
                PendingAction::CloseTab(id)
            });
            return;
        }
        if self.ui.session.close_then_quit {
            self.ui.session.close_then_quit = false;
            self.ui.session.quit = true;
        }
    }

    fn run_action(&mut self, action: PendingAction) {
        match action {
            PendingAction::New => self.open_new_doc_dialog(),
            PendingAction::QuickNew(spec_name) => {
                let (spec, name) = *spec_name;
                if let Err(e) = self.create_quick_doc(spec, &name) {
                    self.ui.welcome.error = Some(e);
                }
            }
            PendingAction::Open => self.io_open_pick(),
            PendingAction::OpenPath(path) => self.io_open_path(path),
            PendingAction::ImportClip => self.io_open_clip(None),
            PendingAction::ApplyClip(done) => self.apply_clip(*done),
            PendingAction::CloseTab(doc_id) => {
                if let Some(idx) = self.tab_index_by_id(doc_id) {
                    self.close_tab_immediate(idx);
                }
                self.ui.session.close_queue.retain(|&id| id != doc_id);
                if !self.ui.session.close_queue.is_empty() {
                    self.advance_close_queue();
                }
            }
            PendingAction::Quit => {
                let active_id = self.active_doc_id();
                self.ui.session.close_queue.retain(|&id| id != active_id);
                if !self.ui.session.close_queue.is_empty() {
                    self.ui.session.close_then_quit = true;
                    self.advance_close_queue();
                } else {
                    self.ui.session.close_then_quit = false;
                    self.ui.session.quit = true;
                }
            }
        }
    }

    fn resolve_prompt(&mut self, choice: Choice) {
        match choice {
            Choice::Save => {
                // Un guardado fallido o cancelado no descarta nada: el aviso sigue abierto.
                if !self.io_save(false) {
                    return;
                }
                if let Some(a) = self.ui.session.confirm.take() {
                    self.run_action(a);
                }
            }
            Choice::Discard => {
                if let Some(a) = self.ui.session.confirm.take() {
                    self.ui.session.discard_ok = Some(self.doc_stamp());
                    self.run_action(a);
                    // Selector cancelado, carga fallida, diálogo "Nuevo"…: la aprobación no sobrevive.
                    self.ui.session.discard_ok = None;
                }
            }
            Choice::Cancel => {
                self.ui.session.close_queue.clear();
                self.ui.session.close_then_quit = false;
                match self.ui.session.confirm.take() {
                    Some(PendingAction::ApplyClip(_)) => {
                        self.status_msg = "Importación descartada: se conserva el documento actual".into();
                    }
                    Some(PendingAction::Quit) => {
                        self.ui.session.confirm = self.ui.session.held_import.take().map(PendingAction::ApplyClip);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Cierre de la ventana (botón, Alt+F4, "Salir"): se detiene si hay cambios sin guardar en alguna pestaña.
    pub(crate) fn handle_close_request(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.bench.is_some() {
            return;
        }
        if self.ui.session.quit || !self.any_tab_dirty() {
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.end_interactions();
        let dirty_ids = self.dirty_tab_ids();
        if let Some(&first_id) = dirty_ids.first() {
            if let Some(idx) = self.tab_index_by_id(first_id) {
                self.switch_tab(idx);
            }
        }
        self.ui.session.close_queue = dirty_ids;
        self.ui.session.close_then_quit = true;
        if let Some(PendingAction::ApplyClip(done)) = self.ui.session.confirm.replace(PendingAction::Quit) {
            self.ui.session.held_import = Some(done);
        }
    }

    /// Diálogos modales de la sesión; se llama al final del frame.
    pub(crate) fn session_windows(&mut self, ctx: &egui::Context) {
        if self.ui.session.confirm.is_some() {
            self.close_subtool_dialog();
            self.close_workspace_dialog();
            self.unsaved_prompt(ctx);
        } else {
            self.new_doc_window(ctx);
            self.subtool_window(ctx);
            self.workspace_window(ctx);
        }
        if self.ui.session.quit && !self.ui.session.quit_sent {
            self.ui.session.quit_sent = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
        }
    }

    fn unsaved_prompt(&mut self, ctx: &egui::Context) {
        let Some(action) = &self.ui.session.confirm else { return };
        let what = match action {
            PendingAction::New | PendingAction::QuickNew(_) => "crear un documento nuevo",
            PendingAction::Open | PendingAction::OpenPath(_) => "abrir otro documento",
            PendingAction::ImportClip => "importar un archivo",
            PendingAction::ApplyClip(_) => "mostrar el archivo importado",
            PendingAction::CloseTab(_) => "cerrar esta pestaña",
            PendingAction::Quit => "salir",
        };
        let doc_label = self.tab_title(self.active_tab_index());
        let mut choice = None;
        egui::Modal::new(egui::Id::new("oniri_unsaved")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.label(egui::RichText::new("Hay cambios sin guardar").strong().size(15.0).color(pal::ACCENT_LAVENDER()));
            ui.add_space(4.0);
            ui.label(format!("¿Guardar los cambios de «{doc_label}» antes de {what}?"));
            if self.status_msg.starts_with("Error al guardar") {
                ui.label(egui::RichText::new(&self.status_msg).color(pal::DANGER()));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Guardar").clicked() {
                    choice = Some(Choice::Save);
                }
                if ui.button(egui::RichText::new("No guardar").color(pal::DANGER())).clicked() {
                    choice = Some(Choice::Discard);
                }
                if ui.button("Cancelar").clicked() {
                    choice = Some(Choice::Cancel);
                }
            });
        });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            choice = Some(Choice::Cancel);
        }
        if let Some(c) = choice {
            self.resolve_prompt(c);
            ctx.request_repaint();
        }
    }

    /// Instala `doc` como documento activo sin tocar el slot de autosave (compartido por
    /// `replace_document` y `open_document_in_tab`).
    pub(super) fn install_fresh_document(&mut self, doc: Document, fps: u32, range: FrameRange, path: Option<PathBuf>, name: Option<String>) {
        self.stroke_tracker.reset();
        self.pen_stroke = Default::default();
        self.brush_resize = None;

        let auto_cel = self.doc.auto_cel;
        let onion = self.doc.onion;
        let light = self.doc.light_table_enabled;
        self.doc = doc;
        self.doc.auto_cel = auto_cel;
        self.doc.onion = onion;
        self.doc.light_table_enabled = light;
        self.fps = fps;
        let export = self.doc.ranges().export;
        self.doc.init_ranges(Ranges { playback: range, export });
        self.is_playing = false;
        self.last_playback_tick = Instant::now();
        self.canvas_texture.reset();
        self.playback_cache.clear();
        self.viewport_initialized = false;

        self.ui.io.current_path = path;
        self.ui.tabs.pristine_startup = false;
        // Una importación pendiente era para la sesión anterior: no debe pisar este documento.
        self.ui.io.clip_job = None;
        self.ui.session.doc_name = name;
        self.ui.session.confirm = None;
        self.ui.session.held_import = None;
        self.ui.welcome.open = false;
        self.ui.welcome.error = None;

        self.ui.layers = Default::default();
        self.ui.filters = Default::default();
        self.ui.canvas = Default::default();
        self.ui.edit = Default::default();
        self.ui.timeline.reset_document();
        self.ui.select.reset_document();
        self.ui.transform.reset_document();
        self.ui.shape.reset_document();
        self.ui.gradient.reset_document();
        self.ui.ruler.reset_document();
        self.ui.liquify.reset_document();
        self.ui.blend.reset_document();
        self.ui.decoration.reset_document();
        self.ui.text.reset_document();
        self.ui.motion.reset_document();
        self.ui.graph.reset_document();

        self.mark_saved();
    }

    /// Única vía para cambiar de documento en la pestaña actual: restablece todo el estado ligado
    /// al anterior (las preferencias de herramientas se conservan) y lo da por guardado.
    pub(super) fn replace_document(&mut self, doc: Document, fps: u32, range: FrameRange, path: Option<PathBuf>, name: Option<String>) {
        self.install_fresh_document(doc, fps, range, path, name);
        self.clear_session_autosave();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> OniriApp {
        OniriApp::new(None, crate::appearance::Appearance::default())
    }

    fn paint(app: &mut OniriApp) {
        app.stroke_begin(egui::pos2(100.0, 100.0), 1.0);
        app.stroke_move(egui::pos2(200.0, 160.0), 1.0, false);
        app.stroke_end();
    }

    #[test]
    fn dirty_tracks_pixels_undo_and_redo() {
        let mut a = app();
        assert!(!a.has_unsaved_changes());
        paint(&mut a);
        assert!(a.has_unsaved_changes());
        a.mark_saved();
        assert!(!a.has_unsaved_changes());
        a.doc.undo();
        assert!(a.has_unsaved_changes());
        a.mark_saved();
        a.doc.redo();
        assert!(a.has_unsaved_changes());
    }

    fn set_range(a: &mut OniriApp, start: i32, end: i32) {
        let export = a.doc.ranges().export;
        a.doc.set_ranges(Ranges { playback: FrameRange::new(start, end), export });
    }

    #[test]
    fn dirty_tracks_settings_and_ignores_view_state() {
        let mut a = app();
        // Solo vista o selección.
        a.set_frame(3);
        a.doc.onion.enabled = false;
        a.doc.mark_all_dirty();
        a.doc.active = 0;
        a.doc.select_all();
        a.doc.deselect();
        a.doc.undo();
        a.doc.redo();
        a.viewport.zoom = 3.0;
        a.viewport.flip_x = true;
        assert!(!a.has_unsaved_changes());

        let edits: [fn(&mut OniriApp); 10] = [
            |a| a.fps = 30,
            |a| set_range(a, 1, 48),
            |a| set_range(a, -2, 48),
            |a| a.doc.layers[1].name = "Otro".into(),
            |a| a.doc.layers[1].opacity = 0.5,
            |a| a.doc.layers[1].visible = false,
            |a| a.doc.layers[1].blend = BlendMode::Multiply,
            |a| a.doc.add_layer(false),
            |a| {
                let m = *a.doc.meta();
                a.doc.set_meta(crate::document::DocMeta { dpi: 300.0, ..m })
            },
            |a| a.doc.flip_canvas(true).unwrap(),
        ];
        for (i, f) in edits.iter().enumerate() {
            a.mark_saved();
            f(&mut a);
            assert!(a.has_unsaved_changes(), "edición {i}");
        }
        // Volver al valor guardado deja el documento limpio.
        a.mark_saved();
        a.fps += 1;
        a.fps -= 1;
        assert!(!a.has_unsaved_changes());
        set_range(&mut a, 5, 9);
        assert!(a.has_unsaved_changes() && a.doc.undo());
        assert!(!a.has_unsaved_changes());
        let playback = a.frame_range();
        a.doc.set_ranges(Ranges { playback, export: Some(FrameRange::new(2, 3)) });
        assert!(a.has_unsaved_changes());
    }

    #[test]
    fn light_table_edits_are_unsaved_changes_but_the_toggle_is_not() {
        let mut a = app();
        a.mark_saved();
        a.doc.lt_toggle();
        a.doc.lt_toggle();
        assert!(!a.has_unsaved_changes());
        let active = a.doc.active;
        a.doc.lt_add(active, true, crate::document::LtSource::Image { path: "ref.png".into() }).unwrap();
        assert!(a.has_unsaved_changes());
        // Como las ediciones de píxeles, deshacer cuenta como cambio (el número de edición no retrocede).
        assert!(a.doc.undo() && a.has_unsaved_changes());
    }

    #[test]
    fn stroke_in_progress_counts_as_unsaved() {
        let mut a = app();
        a.stroke_begin(egui::pos2(10.0, 10.0), 1.0);
        assert!(a.has_unsaved_changes());
    }

    #[test]
    fn prompt_save_failure_cancel_and_discard() {
        let mut a = app();
        paint(&mut a);
        a.request(PendingAction::New);
        assert!(a.modal_open() && !a.new_doc_open());
        // Guardar en una ruta imposible: no se descarta nada.
        let bad = std::env::temp_dir().join(format!("oniri_no_existe_{}", std::process::id())).join("x").join("a.oniri");
        a.ui.io.current_path = Some(bad);
        a.resolve_prompt(Choice::Save);
        assert!(a.ui.session.confirm.is_some() && !a.new_doc_open() && a.has_unsaved_changes());
        assert!(a.status_msg.starts_with("Error al guardar"));
        a.resolve_prompt(Choice::Cancel);
        assert!(!a.modal_open() && a.has_unsaved_changes() && a.doc.can_undo());
        a.request(PendingAction::New);
        a.resolve_prompt(Choice::Discard);
        // Se abre el diálogo, pero el documento sigue intacto hasta pulsar "Crear".
        assert!(a.new_doc_open() && a.doc.can_undo() && a.has_unsaved_changes());
    }

    /// Con pestañas múltiples, una importación terminada se abre en su propia pestaña sin
    /// descartar el documento activo ni consumir la aprobación de cierre/nuevo.
    #[test]
    fn discard_approval_does_not_outlive_its_action() {
        let (mut a, ctx) = (app(), egui::Context::default());
        paint(&mut a);
        a.ui.io.clip_job = Some(super::super::io_ui::ClipJob::finished(Document::new(40, 20)));
        a.request(PendingAction::New);
        a.resolve_prompt(Choice::Discard);
        assert!(a.ui.session.discard_ok.is_none() && a.new_doc_open());
        a.ui.new_doc = Default::default(); // "Cancelar" en el diálogo
        a.io_poll_clip(&ctx);
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.doc.width, 40);
        a.switch_tab(0);
        assert!(a.doc.width == 1920 && a.doc.can_undo());
    }

    #[test]
    fn close_request_keeps_a_finished_import() {
        let (mut a, ctx) = (app(), egui::Context::default());
        paint(&mut a);
        a.ui.io.clip_job = Some(super::super::io_ui::ClipJob::finished(Document::new(40, 20)));
        a.io_poll_clip(&ctx);
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.doc.width, 40);
        let mut input = egui::RawInput::default();
        input.viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
        for _ in 0..2 {
            let _ = ctx.run(input.clone(), |ctx| a.handle_close_request(ctx));
            assert!(matches!(a.ui.session.confirm, Some(PendingAction::Quit)));
        }
        // La pestaña sucia (tab 0) fue activada para confirmar el cierre.
        assert_eq!(a.active_tab_index(), 0);
        a.resolve_prompt(Choice::Cancel);
        assert!(!a.ui.session.quit && a.tab_count() == 2);
    }

    #[test]
    fn prompt_save_success_then_quits() {
        let mut a = app();
        paint(&mut a);
        let dir = std::env::temp_dir().join(format!("oniri_session_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        a.ui.io.current_path = Some(dir.join("a.oniri"));
        a.request(PendingAction::Quit);
        assert!(!a.ui.session.quit);
        a.resolve_prompt(Choice::Save);
        assert!(a.ui.session.quit && !a.has_unsaved_changes() && dir.join("a.oniri").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn replace_document_resets_session_state() {
        let mut a = app();
        paint(&mut a);
        a.is_playing = true;
        a.viewport_initialized = true;
        a.ui.io.current_path = Some("viejo.oniri".into());
        a.ui.io.clip_job = Some(super::super::io_ui::ClipJob::dummy());
        a.brush_resize = Some(crate::BrushResize { start: egui::Pos2::ZERO, start_size: 3.0 });
        a.brush_settings.size = 33.0;
        a.stroke_begin(egui::pos2(5.0, 5.0), 1.0);

        a.replace_document(Document::new(64, 48), 24, FrameRange::new(1, 1), None, Some("Nuevo".into()));
        assert_eq!((a.doc.width, a.doc.height, a.fps, a.frame_range()), (64, 48, 24, FrameRange::new(1, 1)));
        assert!(!a.is_playing && !a.viewport_initialized && a.canvas_texture.size().is_none());
        assert!(a.ui.io.current_path.is_none() && a.ui.io.clip_job.is_none() && a.brush_resize.is_none());
        assert!(!a.doc.is_stroking() && !a.has_unsaved_changes());
        assert_eq!(a.ui.session.doc_name.as_deref(), Some("Nuevo"));
        assert_eq!(a.brush_settings.size, 33.0); // las preferencias se conservan
        // Con un rango de un solo frame se puede seguir navegando fuera de él.
        a.set_frame(99);
        assert_eq!(a.doc.frame, 99);
        assert_eq!(a.frame_range(), FrameRange::new(1, 1));
    }
}
