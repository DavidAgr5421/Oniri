//! Diálogo, opciones de canal y aviso discreto del comprobador de actualizaciones de Oniri.

use super::prelude::*;
use crate::updater::{
    apply_downloaded_update_async, check_latest_async, display_version, download_asset_async, is_dev_build,
    open_url_in_browser, ReleaseInfo, UpdateChannel, UpdateEvent, UpdaterPrefs, BUILD_CHANNEL, DEV_BRANCH,
    REPO_NAME, REPO_OWNER,
};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

pub(crate) struct UpdaterUi {
    pub open: bool,
    pub prefs: UpdaterPrefs,
    pub prefs_path: Option<PathBuf>,
    pub checking: bool,
    pub downloading: bool,
    pub applying: bool,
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
            applying: false,
            latest: None,
            downloaded_path: None,
            status: None,
            rx: None,
        }
    }
}

impl UpdaterUi {
    pub fn has_available_update(&self) -> bool {
        self.latest
            .as_ref()
            .is_some_and(|r| r.is_newer_than_current() && !r.is_skipped(&self.prefs))
    }

    pub fn save_prefs(&self) {
        if let Some(p) = &self.prefs_path {
            let _ = self.prefs.save_to(p);
        }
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
        let channel = self.ui.updater.prefs.channel;
        let (tx, rx) = mpsc::channel();
        self.ui.updater.rx = Some(rx);
        self.ui.updater.checking = true;
        self.ui.updater.status = Some(match channel {
            UpdateChannel::Stable => "Comprobando lanzamientos en GitHub Releases…".into(),
            UpdateChannel::Dev => format!("Comprobando últimos commits en {DEV_BRANCH} (canal Dev)…"),
        });
        check_latest_async(channel, tx);
    }

    pub(crate) fn poll_updater(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.ui.updater.rx else { return };
        if let Ok(ev) = rx.try_recv() {
            match ev {
                UpdateEvent::Checked(Ok(info)) => {
                    self.ui.updater.checking = false;
                    let newer = info.is_newer_than_current();
                    let cur = display_version();
                    self.ui.updater.status = Some(match info.channel {
                        UpdateChannel::Stable => {
                            if newer {
                                format!("¡Nueva versión estable disponible: {}!", info.badge_label())
                            } else {
                                format!("Oniri está actualizado ({cur}).")
                            }
                        }
                        UpdateChannel::Dev => {
                            if newer {
                                format!("¡Nuevo commit disponible en Dev: {}!", info.badge_label())
                            } else {
                                format!("Ya estás en el último commit de {DEV_BRANCH} ({cur}).")
                            }
                        }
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
                UpdateEvent::Applied(Ok(msg)) => {
                    self.ui.updater.applying = false;
                    self.ui.updater.status = Some(msg);
                }
                UpdateEvent::Applied(Err(e)) => {
                    self.ui.updater.applying = false;
                    self.ui.updater.status = Some(format!("Error al instalar: {e}"));
                }
            }
            ctx.request_repaint();
        }
    }

    /// Sección reutilizable de opciones del canal de actualización (usada en Preferencias y en el diálogo).
    pub(crate) fn updater_options_section(&mut self, ui: &mut egui::Ui) {
        let cur_ver = display_version();
        let build_badge = if is_dev_build() { "DEV" } else { "ESTABLE" };
        let build_col = if is_dev_build() { pal::HIGHLIGHT() } else { pal::ACCENT_BLUE() };
        let prev_channel = self.ui.updater.prefs.channel;
        let prev_auto = self.ui.updater.prefs.auto_check;

        super::widgets::card_frame(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Compilación instalada:").size(11.5).color(pal::TEXT_DIM()));
                super::widgets::pill_badge(ui, &cur_ver, pal::TEXT(), pal::BG_INPUT());
                super::widgets::pill_badge(ui, build_badge, build_col, pal::ACTIVE_FILL());
            });
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(format!("Canal de compilación del binario: {BUILD_CHANNEL}"))
                    .size(10.5)
                    .color(pal::TEXT_DIM()),
            );
        });

        ui.add_space(6.0);
        ui.label(egui::RichText::new("Canal de actualización").strong());
        ui.add_space(2.0);

        ui.radio_value(
            &mut self.ui.updater.prefs.channel,
            UpdateChannel::Stable,
            UpdateChannel::Stable.label(),
        );
        ui.label(
            egui::RichText::new("    El comprobador normal solo busca lanzamientos oficiales (GitHub Releases).")
                .size(10.5)
                .color(pal::TEXT_DIM()),
        );
        ui.add_space(4.0);

        ui.radio_value(
            &mut self.ui.updater.prefs.channel,
            UpdateChannel::Dev,
            UpdateChannel::Dev.label(),
        );
        ui.label(
            egui::RichText::new(format!(
                "    Actualiza usando los últimos commits de la rama {DEV_BRANCH} (pre-release dev)."
            ))
            .size(10.5)
            .color(pal::TEXT_DIM()),
        );
        ui.add_space(6.0);

        let warn_bg = if self.ui.updater.prefs.channel == UpdateChannel::Dev {
            pal::HIGHLIGHT().gamma_multiply(0.14)
        } else {
            pal::BG_INPUT()
        };
        let warn_stroke = if self.ui.updater.prefs.channel == UpdateChannel::Dev {
            pal::HIGHLIGHT()
        } else {
            pal::BORDER()
        };
        egui::Frame::new()
            .fill(warn_bg)
            .stroke(egui::Stroke::new(1.0, warn_stroke))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new("Aviso: versiones inestables y con errores")
                        .size(11.5)
                        .strong()
                        .color(pal::HIGHLIGHT()),
                );
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(
                        "El canal Dev instala versiones generadas a partir de commits recientes. Son versiones inestables y con posibles errores; úsalo solo para probar novedades o desarrollo.",
                    )
                    .size(10.5)
                    .color(pal::TEXT_DIM()),
                );
            });

        ui.add_space(6.0);
        ui.checkbox(
            &mut self.ui.updater.prefs.auto_check,
            "Buscar actualizaciones automáticamente al iniciar",
        );

        let channel_changed = self.ui.updater.prefs.channel != prev_channel;
        let auto_changed = self.ui.updater.prefs.auto_check != prev_auto;
        if channel_changed || auto_changed {
            self.ui.updater.save_prefs();
        }
        if channel_changed {
            self.ui.updater.latest = None;
            self.ui.updater.downloaded_path = None;
            self.trigger_update_check(false);
        }
    }

    pub(crate) fn updater_window(&mut self, ctx: &egui::Context) {
        if !self.ui.updater.open {
            return;
        }
        let mut open = self.ui.updater.open;
        let mut save_prefs = false;
        let cur_ver = display_version();
        let active_channel = self.ui.updater.prefs.channel;

        egui::Window::new("Actualizaciones de Oniri")
            .open(&mut open)
            .resizable(false)
            .default_width(430.0)
            .show(ctx, |ui| {
                super::widgets::card_frame(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        super::widgets::pill_badge(ui, &cur_ver, pal::TEXT(), pal::BG_INPUT());
                        let ch_col = if active_channel == UpdateChannel::Dev {
                            pal::HIGHLIGHT()
                        } else {
                            pal::ACCENT_BLUE()
                        };
                        super::widgets::pill_badge(ui, active_channel.badge(), ch_col, pal::ACTIVE_FILL());
                        if let Some(rel) = &self.ui.updater.latest {
                            if rel.is_newer_than_current() {
                                ui.label(egui::RichText::new("->").color(pal::TEXT_DIM()));
                                super::widgets::pill_badge(
                                    ui,
                                    &rel.badge_label(),
                                    pal::HIGHLIGHT(),
                                    pal::ACTIVE_FILL(),
                                );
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
                    let newer = rel.is_newer_than_current();
                    let heading = match rel.channel {
                        UpdateChannel::Stable => format!("Última versión: {} ({})", rel.title, rel.tag),
                        UpdateChannel::Dev => format!("Último commit ({}): {}", rel.badge_label(), rel.title),
                    };
                    ui.label(egui::RichText::new(heading).strong());
                    if let Some(date) = &rel.published_at {
                        ui.label(egui::RichText::new(format!("Fecha: {date}")).size(10.5).color(pal::TEXT_DIM()));
                    }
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
                                let install_label = if self.ui.updater.applying {
                                    "Instalando…"
                                } else if cfg!(windows) {
                                    "Ejecutar instalador"
                                } else {
                                    "Instalar actualización"
                                };
                                if ui
                                    .add_enabled_ui(!self.ui.updater.applying, |ui| {
                                        super::widgets::primary_button(ui, install_label)
                                    })
                                    .inner
                                    .clicked()
                                {
                                    let (tx, rx) = mpsc::channel();
                                    self.ui.updater.rx = Some(rx);
                                    self.ui.updater.applying = true;
                                    self.ui.updater.status = Some("Aplicando actualización…".into());
                                    apply_downloaded_update_async(dl_path, tx);
                                }
                            } else if let (Some(name), Some(url)) = (rel.asset_name.clone(), rel.asset_url.clone()) {
                                let dl_label = if self.ui.updater.downloading {
                                    "Descargando…"
                                } else if cfg!(windows) {
                                    "Descargar instalador"
                                } else {
                                    "Descargar actualización"
                                };
                                if ui
                                    .add_enabled_ui(!self.ui.updater.downloading, |ui| {
                                        super::widgets::primary_button(ui, dl_label)
                                    })
                                    .inner
                                    .clicked()
                                {
                                    let (tx, rx) = mpsc::channel();
                                    self.ui.updater.rx = Some(rx);
                                    self.ui.updater.downloading = true;
                                    self.ui.updater.status = Some(format!("Descargando {name}…"));
                                    download_asset_async(url, name, tx);
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new("Sin paquete compilado para este sistema aún.")
                                        .size(10.5)
                                        .color(pal::TEXT_DIM()),
                                );
                            }
                            let skip_label = match rel.channel {
                                UpdateChannel::Stable => "Omitir esta versión",
                                UpdateChannel::Dev => "Omitir este commit",
                            };
                            if ui.button(skip_label).clicked() {
                                match rel.channel {
                                    UpdateChannel::Stable => {
                                        self.ui.updater.prefs.skipped_version = Some(rel.version.clone());
                                    }
                                    UpdateChannel::Dev => {
                                        self.ui.updater.prefs.skipped_commit = rel.commit_sha.clone();
                                    }
                                }
                                save_prefs = true;
                            }
                        }
                        if ui.button("Abrir en GitHub").clicked() {
                            open_url_in_browser(&rel.html_url);
                        }
                    });
                } else {
                    ui.horizontal(|ui| {
                        let url = match active_channel {
                            UpdateChannel::Stable => {
                                format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases")
                            }
                            UpdateChannel::Dev => {
                                format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/commits/{DEV_BRANCH}")
                            }
                        };
                        let lbl = match active_channel {
                            UpdateChannel::Stable => "Abrir GitHub Releases",
                            UpdateChannel::Dev => "Abrir commits en GitHub",
                        };
                        if ui.button(lbl).clicked() {
                            open_url_in_browser(&url);
                        }
                    });
                }

                ui.add_space(4.0);
                egui::CollapsingHeader::new("Opciones de canal")
                    .id_salt("upd_channel_opts")
                    .default_open(active_channel == UpdateChannel::Dev)
                    .show(ui, |ui| {
                        self.updater_options_section(ui);
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.ui.updater.checking, egui::Button::new("Buscar ahora")).clicked() {
                        self.trigger_update_check(true);
                    }
                    if ui
                        .checkbox(&mut self.ui.updater.prefs.auto_check, "Buscar automáticamente al iniciar")
                        .changed()
                    {
                        save_prefs = true;
                    }
                });
            });
        if save_prefs {
            self.ui.updater.save_prefs();
        }
        self.ui.updater.open = open;
    }
}
