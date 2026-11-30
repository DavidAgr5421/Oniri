//! Archivo: abrir/guardar proyecto .oniri y exportar (PNG, secuencia, GIF).
#![allow(unused_imports, unused_variables)]
use super::prelude::*;
use crate::io;
use std::path::PathBuf;

/// Estado de UI de este módulo.
#[derive(Default)]
pub(crate) struct IoUi {
    pub current_path: Option<PathBuf>,
    /// `Document::revision` en el último guardado/apertura.
    pub dirty_revision: u64,
    /// Importación de `.clip` en curso (hilo en segundo plano).
    pub clip_job: Option<ClipJob>,
    pub repaint_ctx: Option<egui::Context>,
}

type ClipResult = Result<(crate::document::Document, u32, i32, crate::io_clip::ImportReport), String>;

/// Importación de Clip Studio ejecutándose en un hilo: progreso (bits de `f32`) y canal de resultado.
pub(crate) struct ClipJob {
    name: String,
    progress: std::sync::Arc<std::sync::atomic::AtomicU32>,
    rx: std::sync::mpsc::Receiver<ClipResult>,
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
        if menu_item(ui, "Abrir…", "Ctrl+O", true).clicked() {
            ui.close_menu();
            self.io_open();
        }
        if menu_item(ui, "Importar archivo de Clip Studio (.clip)…", "", self.ui.io.clip_job.is_none()).clicked() {
            ui.close_menu();
            self.io_open_clip(None);
        }
        if menu_item(ui, "Guardar", "Ctrl+S", true).clicked() {
            ui.close_menu();
            self.io_save(false);
        }
        if menu_item(ui, "Guardar como…", "Ctrl+Shift+S", true).clicked() {
            ui.close_menu();
            self.io_save(true);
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

    pub(crate) fn io_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let save_as = KeyboardShortcut::new(Modifiers::COMMAND | Modifiers::SHIFT, Key::S);
        let save = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
        let open = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
        // Ctrl+Shift+S primero: `consume_shortcut` de Ctrl+S también coincidiría con Shift extra.
        let (a, s, o) = ctx.input_mut(|i| (i.consume_shortcut(&save_as), i.consume_shortcut(&save), i.consume_shortcut(&open)));
        if a {
            self.io_save(true);
        } else if s {
            self.io_save(false);
        } else if o {
            self.io_open();
        }
    }

    fn io_open(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Proyecto Oniri o Clip Studio", &["oniri", "clip"])
            .add_filter("Proyecto Oniri", &["oniri"])
            .add_filter("Clip Studio Paint", &["clip"])
            .pick_file()
        else {
            return;
        };
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("clip")) {
            self.io_open_clip(Some(path));
            return;
        }
        match io::load_project(&path) {
            Ok((doc, fps, total, ms)) => {
                self.doc = doc;
                self.fps = fps;
                self.total_frames = total;
                self.canvas_texture = None;
                self.ui.io.dirty_revision = self.doc.revision;
                self.status_msg = format!("Abierto {} ({:.0} ms)", file_name(&path), ms);
                self.ui.io.current_path = Some(path);
            }
            Err(e) => self.status_msg = format!("Error al abrir: {e}"),
        }
    }

    /// Lanza la importación de un `.clip` en un hilo (pide el archivo si `path` es `None`).
    fn io_open_clip(&mut self, path: Option<PathBuf>) {
        if self.ui.io.clip_job.is_some() {
            return;
        }
        let Some(path) = path.or_else(|| rfd::FileDialog::new().add_filter("Clip Studio Paint", &["clip"]).pick_file()) else { return };
        let progress = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        let (p2, ctx) = (progress.clone(), self.ui.io.repaint_ctx.clone());
        let fname = file_name(&path);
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
        self.ui.io.clip_job = Some(ClipJob { name: fname, progress, rx });
    }

    /// Recoge el resultado de la importación en curso y actualiza el progreso de la barra de estado.
    pub(crate) fn io_poll_clip(&mut self, ctx: &egui::Context) {
        self.ui.io.repaint_ctx = Some(ctx.clone());
        let Some(job) = &self.ui.io.clip_job else { return };
        match job.rx.try_recv() {
            Ok(Ok((doc, fps, total, rep))) => {
                let name = job.name.clone();
                self.ui.io.clip_job = None;
                self.doc = doc;
                self.fps = fps;
                self.total_frames = total;
                self.is_playing = false;
                self.canvas_texture = None;
                self.viewport_initialized = false;
                self.ui.io.dirty_revision = self.doc.revision;
                self.ui.io.current_path = None;
                self.status_msg = format!(
                    "Importado {name}: {} capas, {} carpetas, {} cels, {} máscaras, {} fps, {} frames ({:.0} ms{})",
                    rep.layers,
                    rep.folders,
                    rep.cels,
                    rep.masks,
                    fps,
                    total,
                    rep.timings.total_ms,
                    if rep.warnings.is_empty() { String::new() } else { format!(", {} avisos", rep.warnings.len()) }
                );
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

    fn io_save(&mut self, as_new: bool) {
        let path = match (&self.ui.io.current_path, as_new) {
            (Some(p), false) => p.clone(),
            _ => {
                let Some(mut p) = rfd::FileDialog::new()
                    .add_filter("Proyecto Oniri", &["oniri"])
                    .set_file_name("ilustracion.oniri")
                    .save_file()
                else {
                    return;
                };
                if p.extension().is_none() {
                    p.set_extension("oniri");
                }
                p
            }
        };
        match io::save_project(&path, &self.doc, self.fps, self.total_frames) {
            Ok(ms) => {
                self.ui.io.dirty_revision = self.doc.revision;
                self.status_msg = format!("Guardado {} ({:.0} ms)", file_name(&path), ms);
                self.ui.io.current_path = Some(path);
            }
            Err(e) => self.status_msg = format!("Error al guardar: {e}"),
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
            .unwrap_or_else(|| "frame".into());
        match io::export_png_sequence(&dir, &base, &mut self.doc, self.total_frames) {
            Ok(ms) => {
                self.canvas_texture = None;
                self.status_msg = format!("Exportados {} PNG en {} ({:.0} ms)", self.total_frames, dir.display(), ms);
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
        match io::export_gif(&path, &mut self.doc, self.total_frames, self.fps) {
            Ok(ms) => {
                self.canvas_texture = None;
                self.status_msg = format!("GIF exportado {} ({:.0} ms)", file_name(&path), ms);
            }
            Err(e) => self.status_msg = format!("Error al exportar GIF: {e}"),
        }
    }
}
