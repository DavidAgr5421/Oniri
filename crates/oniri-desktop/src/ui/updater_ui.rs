//! Diálogo y aviso discreto del comprobador de actualizaciones de Oniri.

use super::prelude::*;
use crate::updater::{
    check_latest_async, download_asset_async, is_newer, launch_installer, open_url_in_browser, ReleaseInfo,
    UpdateEvent, UpdaterPrefs, CURRENT_VERSION, REPO_NAME, REPO_OWNER,
};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

pub(crate) struct UpdaterUi {
    pub open: bool,
    pub prefs: UpdaterPrefs,
    pub prefs_path: Option<PathBuf>,
    pub checking: bool,
    pub downloading: bool,
    pub latest: Option<ReleaseInfo>,
    pub downloaded_path: Option<PathBuf>,
    pub status: Option<String>,
    rx: Option<Receiver<UpdateEvent>>,
}

impl Default for UpdaterUi {
    fn default() -> Self {
        Self {
            open: false,
            prefs: UpdaterPrefs::default(),
            prefs_path: None,
            checking: false,
            downloading: false,
            latest: None,
            downloaded_path: None,
            status: None,
            rx: None,
        }
    }
}

impl UpdaterUi {
    pub fn has_available_update(&self) -> bool {
        self.latest.as_ref().is_some_and(|r| {
            is_newer(CURRENT_VERSION, &r.version)
                && self.prefs.skipped_version.as_deref() != Some(r.version.as_str())
        })
    }
}

impl OniriApp {
    pub(crate) fn init_updater(&mut self, path: PathBuf) {
        self.ui.updater.prefs = UpdaterPrefs::load_from(&path);
        self.ui.updater.prefs_path = Some(path);
        if self.ui.updater.prefs.auto_check {
            self.trigger_update_check(false);
        }
    }

    pub(crate) fn trigger_update_check(&mut self, open_dialog: bool) {
        if open_dialog {
            self.ui.updater.open = true;
        }
        if self.ui.updater.checking {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.ui.updater.rx = Some(rx);
        self.ui.updater.checking = true;
        self.ui.updater.status = Some("Comprobando en GitHub Releases…".into());
        check_latest_async(tx);
    }

    pub(crate) fn poll_updater(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.ui.updater.rx else { return };
        if let Ok(ev) = rx.try_recv() {
            match ev {
                UpdateEvent::Checked(Ok(info)) => {
                    self.ui.updater.checking = false;
                    let newer = is_newer(CURRENT_VERSION, &info.version);
                    self.ui.updater.status = Some(if newer {
                        format!("¡Nueva versión disponible: v{}!", info.version)
                    } else {
                        format!("Oniri está actualizado (v{CURRENT_VERSION}).")
                    });
                    self.ui.updater.latest = Some(info);
                }
                UpdateEvent::Checked(Err(e)) => {
                    self.ui.updater.checking = false;
                    self.ui.updater.status = Some(format!("No se pudo comprobar: {e}"));
                }
                UpdateEvent::Downloaded(Ok(path)) => {
                    self.ui.updater.downloading = false;
                    self.ui.updater.status = Some(format!("Descargado en {}", path.display()));
                    self.ui.updater.downloaded_path = Some(path);
                }
                UpdateEvent::Downloaded(Err(e)) => {
                    self.ui.updater.downloading = false;
                    self.ui.updater.status = Some(format!("Error al descargar: {e}"));
                }
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn updater_window(&mut self, ctx: &egui::Context) {
        if !self.ui.updater.open {
            return;
        }
        let mut open = self.ui.updater.open;
        let mut save_prefs = false;
        egui::Window::new("Actualizaciones de Oniri")
            .open(&mut open)
            .resizable(false)
            .default_width(390.0)
            .show(ctx, |ui| {
                super::widgets::card_frame(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        super::widgets::pill_badge(ui, &format!("v{CURRENT_VERSION}"), pal::TEXT(), pal::BG_INPUT());
                        if let Some(rel) = &self.ui.updater.latest {
                            if is_newer(CURRENT_VERSION, &rel.version) {
                                ui.label(egui::RichText::new("->").color(pal::TEXT_DIM()));
                                super::widgets::pill_badge(ui, &format!("v{}", rel.version), pal::HIGHLIGHT(), pal::ACTIVE_FILL());
                            }
                        }
                    });
                    if let Some(msg) = &self.ui.updater.status {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(msg).size(11.5).color(pal::ACCENT_LAVENDER()));
                    }
                });
                ui.add_space(6.0);

                if let Some(rel) = self.ui.updater.latest.clone() {
                    let newer = is_newer(CURRENT_VERSION, &rel.version);
                    ui.label(egui::RichText::new(format!("Última versión: {} ({})", rel.title, rel.tag)).strong());
                    if !rel.notes.is_empty() {
                        super::widgets::card_frame(ui, |ui| {
                            egui::ScrollArea::vertical().id_salt("upd_notes").max_height(140.0).show(ui, |ui| {
                                ui.label(egui::RichText::new(&rel.notes).size(11.0).color(pal::TEXT_DIM()));
                            });
                        });
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if newer {
                            if let Some(dl_path) = self.ui.updater.downloaded_path.clone() {
                                if super::widgets::primary_button(ui, "Ejecutar instalador").clicked() {
                                    if let Err(e) = launch_installer(&dl_path) {
                                        self.ui.updater.status = Some(e);
                                    }
                                }
                            } else if let (Some(name), Some(url)) = (rel.asset_name.clone(), rel.asset_url.clone()) {
                                let label = if self.ui.updater.downloading { "Descargando…" } else { "Descargar instalador" };
                                if ui.add_enabled_ui(!self.ui.updater.downloading, |ui| super::widgets::primary_button(ui, label)).inner.clicked() {
                                    let (tx, rx) = mpsc::channel();
                                    self.ui.updater.rx = Some(rx);
                                    self.ui.updater.downloading = true;
                                    self.ui.updater.status = Some(format!("Descargando {name}…"));
                                    download_asset_async(url, name, tx);
                                }
                            }
                            if ui.button("Omitir esta versión").clicked() {
                                self.ui.updater.prefs.skipped_version = Some(rel.version.clone());
                                save_prefs = true;
                            }
                        }
                        if ui.button("Abrir en GitHub").clicked() {
                            open_url_in_browser(&rel.html_url);
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        if ui.button("Abrir GitHub Releases").clicked() {
                            open_url_in_browser(&format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases"));
                        }
                    });
                }

                ui.separator();
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.ui.updater.checking, egui::Button::new("Buscar ahora")).clicked() {
                        self.trigger_update_check(true);
                    }
                    if ui.checkbox(&mut self.ui.updater.prefs.auto_check, "Buscar automáticamente al iniciar").changed() {
                        save_prefs = true;
                    }
                });
            });
        if save_prefs {
            if let Some(p) = &self.ui.updater.prefs_path {
                let _ = self.ui.updater.prefs.save_to(p);
            }
        }
        self.ui.updater.open = open;
    }
}
