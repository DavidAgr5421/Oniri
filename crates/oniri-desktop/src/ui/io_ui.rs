//! Archivo: abrir/guardar proyecto .oniri y exportar (PNG, secuencia, GIF).
#![allow(unused_imports, unused_variables)]
use super::prelude::*;
use crate::shortcuts::Action;
use super::session::{DocStamp, PendingAction};
use crate::io;
use std::path::PathBuf;

/// Estado de UI de este módulo.
#[derive(Default)]
pub(crate) struct IoUi {
    pub current_path: Option<PathBuf>,
    /// Importación de `.clip` en curso (hilo en segundo plano).
    pub clip_job: Option<ClipJob>,
    pub repaint_ctx: Option<egui::Context>,
}

type ClipResult = Result<(crate::document::Document, u32, i32, crate::io_clip::ImportReport), String>;

/// Importación de Clip Studio ejecutándose en un hilo: progreso (bits de `f32`) y canal de resultado.
pub(crate) struct ClipJob {
    name: String,
    path: Option<PathBuf>,
    progress: std::sync::Arc<std::sync::atomic::AtomicU32>,
    rx: std::sync::mpsc::Receiver<ClipResult>,
    /// Contenido que el usuario aceptó descartar al lanzar esta importación.
    discard_ok: Option<DocStamp>,
}

#[cfg(test)]
impl ClipJob {
    pub(super) fn dummy() -> Self {
        let (_, rx) = std::sync::mpsc::channel();
        Self { name: "x.clip".into(), path: None, progress: Default::default(), rx, discard_ok: None }
    }

    /// Importación ya terminada con `doc` como resultado.
    pub(super) fn finished(doc: crate::document::Document) -> Self {
        Self::finished_with(doc, 1, 1)
    }

    /// `finished` con el primer frame con contenido y el último de la línea de tiempo importada.
    pub(super) fn finished_with(doc: crate::document::Document, first: i32, total: i32) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let report = crate::io_clip::ImportReport { start_frame: first, ..Default::default() };
        tx.send(Ok((doc, 24, total, report))).unwrap();
        Self { name: "x.clip".into(), path: None, progress: Default::default(), rx, discard_ok: None }
    }
}

/// Resultado de una importación pendiente de aplicarse.
pub(crate) struct ClipDone {
    name: String,
    path: Option<PathBuf>,
    doc: crate::document::Document,
    fps: u32,
    total: i32,
    report: crate::io_clip::ImportReport,
}

/// Nombre de archivo sugerido para un documento aún sin guardar.
fn safe_stem(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    s.trim_matches(['.', ' ']).to_string()
}

fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool) -> egui::Response {
    let mut b = egui::Button::new(label);
    if !shortcut.is_empty() {
        b = b.shortcut_text(egui::RichText::new(shortcut).color(pal::TEXT_DIM()));
    }
    ui.add_enabled(enabled, b)
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl OniriApp {
    pub(crate) fn menu_file_project(&mut self, ui: &mut egui::Ui) {
        if menu_item(ui, "Abrir…", &self.sc(Action::Open), true).clicked() {
            ui.close_menu();
            self.io_open_pick();
        }
        if menu_item(ui, "Abrir en ventana nueva…", "", true).clicked() {
            ui.close_menu();
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("Proyecto Oniri o Clip Studio", &["oniri", "clip", "zip"])
                .add_filter("Proyecto Oniri (.oniri, .oniri.zip)", &["oniri", "zip"])
                .add_filter("Clip Studio Paint", &["clip"])
                .pick_file()
            {
                self.spawn_new_app_window(Some(&p));
            }
        }
        if menu_item(ui, "Importar archivo de Clip Studio (.clip)…", "", self.ui.io.clip_job.is_none()).clicked() {
            ui.close_menu();
            self.io_open_clip(None);
        }
        if menu_item(ui, "Guardar", &self.sc(Action::Save), true).clicked() {
            ui.close_menu();
            self.io_save(false);
        }
        if menu_item(ui, "Guardar como…", &self.sc(Action::SaveAs), true).clicked() {
            ui.close_menu();
            self.io_save(true);
        }
        ui.separator();
        if menu_item(ui, "Cerrar pestaña", &self.sc(Action::CloseTab), true).clicked() {
            ui.close_menu();
            self.request_close_active_tab();
        }
        if menu_item(ui, "Cerrar todas las pestañas", "", true).clicked() {
            ui.close_menu();
            self.request_close_all_tabs();
        }
    }

    pub(crate) fn menu_file_export(&mut self, ui: &mut egui::Ui) {
        if menu_item(ui, "Exportar secuencia PNG…", "", true).clicked() {
            ui.close_menu();
            self.io_export_png();
        }
        if menu_item(ui, "Exportar GIF…", "", true).clicked() {
            ui.close_menu();
            self.io_export_gif();
        }
    }

    /// Selector de "Abrir" (permite elegir varios archivos a la vez para abrirlos en pestañas).
    pub(super) fn io_open_pick(&mut self) {
        let Some(paths) = rfd::FileDialog::new()
            .add_filter("Proyecto Oniri o Clip Studio", &["oniri", "clip", "zip"])
            .add_filter("Proyecto Oniri (.oniri, .oniri.zip)", &["oniri", "zip"])
            .add_filter("Clip Studio Paint", &["clip"])
            .pick_files()
        else {
            return;
        };
        for path in paths {
            self.io_open_path(path);
        }
    }

    /// Abre un `.oniri` o lanza la importación de un `.clip` desde una ruta dada.
    pub(crate) fn io_open_path(&mut self, path: PathBuf) {
        if let Some(existing) = self.find_tab_by_path(&path) {
            self.switch_tab(existing);
            self.status_msg = format!("Ya abierto: {}", file_name(&path));
            return;
        }
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("clip")) {
            self.io_open_clip(Some(path));
            return;
        }
        match io::load_project(&path) {
            Ok((doc, fps, range, ms)) => {
                self.status_msg = format!("Abierto {} ({:.0} ms)", file_name(&path), ms);
                self.record_recent(&path);
                self.open_document_in_tab(doc, fps, range, Some(path), None);
            }
            Err(e) => {
                let msg = format!("Error al abrir: {e}");
                self.status_msg = msg.clone();
                if self.welcome_open() {
                    self.ui.welcome.error = Some(msg);
                }
            }
        }
    }

    /// Lanza la importación de un `.clip` en un hilo (pide el archivo si `path` es `None`).
    pub(super) fn io_open_clip(&mut self, path: Option<PathBuf>) {
        // Con otra importación en curso (Abrir > .clip), la nueva la sustituye: su resultado se
        // descarta al soltar el canal. Cancelar el selector la conserva.
        let Some(path) = path.or_else(|| rfd::FileDialog::new().add_filter("Clip Studio Paint", &["clip"]).pick_file()) else { return };
        let progress = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        let (p2, ctx) = (progress.clone(), self.ui.io.repaint_ctx.clone());
        let fname = file_name(&path);
        let clip_path = path.clone();
        std::thread::spawn(move || {
            let report = |f: f32| {
                p2.store(f.to_bits(), std::sync::atomic::Ordering::Relaxed);
                if let Some(c) = &ctx {
                    c.request_repaint();
                }
            };
            let r = crate::io_clip::import_clip(&path, &report).map(|(mut doc, fps, total, rep)| {
                doc.composite_dirty();
                (doc, fps, total, rep)
            });
            let _ = tx.send(r);
            if let Some(c) = &ctx {
                c.request_repaint();
            }
        });
        self.status_msg = format!("Importando {fname}…");
        let discard_ok = self.ui.session.discard_ok.clone();
        self.ui.io.clip_job = Some(ClipJob { name: fname, path: Some(clip_path), progress, rx, discard_ok });
    }

    /// Recoge el resultado de la importación en curso y actualiza el progreso de la barra de estado.
    pub(crate) fn io_poll_clip(&mut self, ctx: &egui::Context) {
        self.ui.io.repaint_ctx = Some(ctx.clone());
        // Con un diálogo abierto el resultado espera en el canal.
        if self.modal_open() {
            return;
        }
        let Some(job) = &self.ui.io.clip_job else { return };
        match job.rx.try_recv() {
            Ok(Ok((doc, fps, total, report))) => {
                let done = ClipDone { name: job.name.clone(), path: job.path.clone(), doc, fps, total, report };
                self.ui.io.clip_job = None;
                self.apply_clip(done);
            }
            Ok(Err(e)) => {
                self.ui.io.clip_job = None;
                self.status_msg = format!("Error al importar .clip: {e}");
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                let p = f32::from_bits(job.progress.load(std::sync::atomic::Ordering::Relaxed));
                self.status_msg = format!("Importando {}… {:.0}%", job.name, p * 100.0);
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(_) => {
                self.ui.io.clip_job = None;
                self.status_msg = "La importación terminó de forma inesperada".into();
            }
        }
    }

    pub(super) fn apply_clip(&mut self, done: ClipDone) {
        let ClipDone { name, path, doc, fps, total, report: rep } = done;
        if let Some(p) = path {
            self.record_recent(&p);
        }
        // El inicio y el fin de la línea de tiempo del .clip son el rango de reproducción; los cels
        // anteriores (pre-roll) quedan en la línea de tiempo, a la izquierda del inicio.
        let range = crate::document::FrameRange::new(1, total);
        let stem = std::path::Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned());
        self.open_document_in_tab(doc, fps, range, None, stem);
        self.status_msg = format!(
            "Importado {name}: {} capas, {} carpetas, {} cels, {} máscaras, {} fps, {} frames ({:.0} ms{})",
            rep.layers,
            rep.folders,
            rep.cels,
            rep.masks,
            fps,
            self.frame_range().count(),
            rep.timings.total_ms,
            if rep.warnings.is_empty() { String::new() } else { format!(", {} avisos", rep.warnings.len()) }
        );
    }

    /// Guarda el proyecto. `false` si se canceló o falló.
    pub(super) fn io_save(&mut self, as_new: bool) -> bool {
        let path = match (&self.ui.io.current_path, as_new) {
            (Some(p), false) => p.clone(),
            _ => {
                let stem = self.ui.session.doc_name.as_deref().map(safe_stem).filter(|s| !s.is_empty());
                let Some(mut p) = rfd::FileDialog::new()
                    .add_filter("Proyecto Oniri", &["oniri"])
                    .set_file_name(format!("{}.oniri", stem.as_deref().unwrap_or("ilustracion")))
                    .save_file()
                else {
                    return false;
                };
                if p.extension().is_none() {
                    p.set_extension("oniri");
                }
                p
            }
        };
        self.finish_pending_edits();
        match io::save_project(&path, &self.doc, self.fps, self.frame_range()) {
            Ok(ms) => {
                self.mark_saved();
                self.clear_session_autosave();
                self.status_msg = format!("Guardado {} ({:.0} ms)", file_name(&path), ms);
                self.record_recent(&path);
                self.ui.io.current_path = Some(path);
                true
            }
            Err(e) => {
                self.status_msg = format!("Error al guardar: {e}");
                false
            }
        }
    }

    fn io_export_png(&mut self) {
        let Some(dir) = rfd::FileDialog::new().pick_folder() else { return };
        let base = self
            .ui
            .io
            .current_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| self.ui.session.doc_name.as_deref().map(safe_stem).filter(|s| !s.is_empty()))
            .unwrap_or_else(|| "frame".into());
        let range = self.doc.export_range();
        match io::export_png_sequence(&dir, &base, &mut self.doc, range) {
            Ok(ms) => {
                self.canvas_texture.reset();
                self.status_msg = format!("Exportados {} PNG en {} ({:.0} ms)", range.count(), dir.display(), ms);
            }
            Err(e) => self.status_msg = format!("Error al exportar: {e}"),
        }
    }

    fn io_export_gif(&mut self) {
        let Some(mut path) = rfd::FileDialog::new().add_filter("GIF", &["gif"]).set_file_name("animacion.gif").save_file() else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("gif");
        }
        let range = self.doc.export_range();
        match io::export_gif(&path, &mut self.doc, range, self.fps) {
            Ok(ms) => {
                self.canvas_texture.reset();
                self.status_msg = format!("GIF exportado {} ({:.0} ms)", file_name(&path), ms);
            }
            Err(e) => self.status_msg = format!("Error al exportar GIF: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> OniriApp {
        OniriApp::new(None, crate::appearance::Appearance::default())
    }

    #[test]
    fn finished_import_replaces_a_clean_document() {
        let (mut a, ctx) = (app(), egui::Context::default());
        a.ui.io.current_path = Some("viejo.oniri".into());
        a.ui.io.clip_job = Some(ClipJob::finished(Document::new(40, 20)));
        a.io_poll_clip(&ctx);
        assert_eq!((a.doc.width, a.frame_range().end, a.fps), (40, 1, 24));
        assert!(a.ui.io.current_path.is_none() && a.ui.io.clip_job.is_none() && !a.has_unsaved_changes());
    }

    #[test]
    fn clip_timeline_maps_to_the_playback_range() {
        let (mut a, ctx) = (app(), egui::Context::default());
        // Con cels en pre-roll (desde -4): el rango sigue siendo el de la línea de tiempo del .clip.
        a.ui.io.clip_job = Some(ClipJob::finished_with(Document::new(40, 20), -4, 43));
        a.io_poll_clip(&ctx);
        assert_eq!(a.frame_range(), crate::document::FrameRange::new(1, 43));
        assert_eq!(a.doc.export_range(), a.frame_range());
    }

    #[test]
    fn finished_import_never_overwrites_new_edits_silently() {
        let (mut a, ctx) = (app(), egui::Context::default());
        a.ui.io.clip_job = Some(ClipJob::finished(Document::new(40, 20)));
        a.doc.add_layer(false);
        a.io_poll_clip(&ctx);
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.doc.width, 40);
        a.switch_tab(0);
        assert!(a.doc.width == 1920 && a.doc.layers.len() == 3);
    }

    #[test]
    fn opening_another_clip_replaces_the_running_import() {
        let mut a = app();
        a.ui.io.clip_job = Some(ClipJob::dummy());
        a.io_open_clip(Some("otro.clip".into()));
        assert_eq!(a.ui.io.clip_job.as_ref().unwrap().name, "otro.clip");
        assert!(a.status_msg.contains("otro.clip"));
    }

    #[test]
    fn file_name_suggestion_is_safe() {
        assert_eq!(safe_stem(" a/b:c*?. "), "a_b_c__");
    }
}
