//! Diálogo, opciones de canal y aviso discreto del comprobador de actualizaciones de Oniri.

use super::prelude::*;
use crate::updater::{
    apply_downloaded_update_async, check_latest_async, display_version, download_asset_async, is_dev_build,
    open_url_in_browser, ReleaseInfo, UpdateChannel, UpdateEvent, UpdaterPrefs, WakeCallback, BUILD_CHANNEL,
    DEV_BRANCH, REPO_NAME, REPO_OWNER,
};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

fn wake_cb(ctx: Option<&egui::Context>) -> Option<WakeCallback> {
    ctx.cloned().map(|c| Box::new(move || c.request_repaint()) as WakeCallback)
}

pub(crate) struct UpdaterUi {
    pub open: bool,
    pub welcome_prompted: bool,
    was_welcome_open: bool,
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
            welcome_prompted: false,
            was_welcome_open: false,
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
    pub(crate) fn init_updater(&mut self, path: PathBuf, ctx: Option<&egui::Context>) {
        self.ui.updater.prefs = UpdaterPrefs::load_from(&path);
        self.ui.updater.prefs_path = Some(path);
        if self.ui.updater.prefs.auto_check {
            self.trigger_update_check(false, ctx);
        }
    }

    pub(crate) fn trigger_update_check(&mut self, open_dialog: bool, ctx: Option<&egui::Context>) {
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
        check_latest_async(channel, tx, wake_cb(ctx));
    }

    pub(crate) fn poll_updater(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.ui.updater.rx {
            match rx.try_recv() {
                Ok(ev) => {
                    match ev {
                        UpdateEvent::Checked(Ok(info)) => {
                            self.ui.updater.checking = false;
                            let changed = self.ui.updater.latest.as_ref().is_none_or(|prev| {
                                prev.channel != info.channel
                                    || prev.version != info.version
                                    || prev.commit_sha != info.commit_sha
                            });
                            if changed {
                                self.ui.updater.downloaded_path = None;
                                self.ui.updater.welcome_prompted = false;
                            }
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
                    self.ui.updater.rx = None;
                    ctx.request_repaint();
                }
                Err(TryRecvError::Disconnected) => {
                    self.ui.updater.rx = None;
                    self.ui.updater.checking = false;
                    self.ui.updater.downloading = false;
                    self.ui.updater.applying = false;
                    ctx.request_repaint();
                }
                Err(TryRecvError::Empty) => {
                    if self.ui.updater.checking || self.ui.updater.downloading || self.ui.updater.applying {
                        ctx.request_repaint_after(Duration::from_millis(250));
                    }
                }
            }
        }

        // Always pop up update advice when the welcome screen is shown (including on reopen)
        // once any blocking recovery/confirm dialog is cleared.
        let welcome_open = self.welcome_open();
        if welcome_open && !self.ui.updater.was_welcome_open {
            self.ui.updater.welcome_prompted = false;
        }
        self.ui.updater.was_welcome_open = welcome_open;
        if welcome_open
            && !self.ui.updater.welcome_prompted
            && self.ui.updater.has_available_update()
            && !self.recovery_open()
            && !self.confirm_open()
        {
            self.ui.updater.open = true;
            self.ui.updater.welcome_prompted = true;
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
            self.ui.updater.welcome_prompted = false;
            let ui_ctx = ui.ctx().clone();
            self.trigger_update_check(false, Some(&ui_ctx));
        }
    }

    pub(crate) fn updater_window(&mut self, ctx: &egui::Context) {
        if !self.ui.updater.open {
            return;
        }
        let mut open = self.ui.updater.open;
        let mut close_after = false;
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            open = false;
        }
        let mut save_prefs = false;
        let cur_ver = display_version();
        let active_channel = self.ui.updater.prefs.channel;
        let title = if self.ui.updater.has_available_update() {
            "¡Actualización disponible!"
        } else {
            "Actualizaciones de Oniri"
        };

        egui::Window::new(title)
            .id(egui::Id::new("oniri_updater_window"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_pos(ctx.screen_rect().center())
            .pivot(egui::Align2::CENTER_CENTER)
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
                                    apply_downloaded_update_async(dl_path, tx, wake_cb(Some(ctx)));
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
                                    download_asset_async(url, name, tx, wake_cb(Some(ctx)));
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new("Sin paquete compilado para este sistema aún.")
                                        .size(10.5)
                                        .color(pal::TEXT_DIM()),
                                );
                            }
                            if ui.button("Más tarde").clicked() {
                                close_after = true;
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
                                close_after = true;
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
                        let ui_ctx = ui.ctx().clone();
                        self.trigger_update_check(true, Some(&ui_ctx));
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
        self.ui.updater.open = open && !close_after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::Appearance;

    fn sample_newer_release() -> ReleaseInfo {
        ReleaseInfo {
            version: "99.0.0".into(),
            tag: "v99.0.0".into(),
            title: "Oniri 99.0.0".into(),
            notes: "Test update".into(),
            html_url: "https://example.com/release".into(),
            asset_name: Some("Oniri-99.0.0-linux-x64.tar.gz".into()),
            asset_url: Some("https://example.com/oniri.tar.gz".into()),
            asset_size: 123,
            channel: UpdateChannel::Stable,
            commit_sha: None,
            published_at: None,
        }
    }

    #[test]
    fn welcome_screen_auto_pops_updater_when_update_arrives() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, Appearance::default());
        app.ui.welcome.open = true;
        let (tx, rx) = mpsc::channel();
        app.ui.updater.rx = Some(rx);
        app.ui.updater.checking = true;
        tx.send(UpdateEvent::Checked(Ok(sample_newer_release()))).unwrap();

        app.poll_updater(&ctx);
        assert!(!app.ui.updater.checking);
        assert!(app.ui.updater.open);
        assert!(app.ui.updater.welcome_prompted);

        // Dismissing keeps it closed while staying on the welcome screen.
        app.ui.updater.open = false;
        app.poll_updater(&ctx);
        assert!(!app.ui.updater.open);

        // Leaving and reopening the welcome screen pops the advice up again.
        app.ui.welcome.open = false;
        app.poll_updater(&ctx);
        assert!(!app.ui.updater.open);
        app.ui.welcome.open = true;
        app.poll_updater(&ctx);
        assert!(app.ui.updater.open);
    }

    #[test]
    fn welcome_popup_waits_for_recovery_modal() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, Appearance::default());
        app.ui.welcome.open = true;
        app.ui.updater.latest = Some(sample_newer_release());
        let dir = std::env::temp_dir().join(format!("oniri_upd_rec_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rec = dir.join("recovery");
        std::fs::create_dir_all(&rec).unwrap();
        std::fs::write(rec.join("s_dead_1_1.oniri"), b"dummy").unwrap();
        std::fs::write(
            rec.join("s_dead_1_1.json"),
            r#"{"session_id":"s_dead_1_1","pid":0,"saved_at_unix":1,"original_path":null,"doc_name":"Doc","width":16,"height":16,"fps":12,"layer_count":1}"#,
        )
        .unwrap();
        app.init_autosave_at(dir.join("autosave.json"), rec);
        assert!(app.recovery_open());

        app.poll_updater(&ctx);
        assert!(!app.ui.updater.open);

        app.discard_recovery_entry(0);
        assert!(!app.recovery_open());
        app.poll_updater(&ctx);
        assert!(app.ui.updater.open);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skipped_version_does_not_auto_popup() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, Appearance::default());
        app.ui.welcome.open = true;
        let rel = sample_newer_release();
        app.ui.updater.prefs.skipped_version = Some(rel.version.clone());
        app.ui.updater.latest = Some(rel);
        app.poll_updater(&ctx);
        assert!(!app.ui.updater.open);
    }

    #[test]
    fn disconnected_channel_clears_busy_flags() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, Appearance::default());
        let (tx, rx) = mpsc::channel::<UpdateEvent>();
        drop(tx);
        app.ui.updater.rx = Some(rx);
        app.ui.updater.checking = true;
        app.ui.updater.downloading = true;
        app.ui.updater.applying = true;

        app.poll_updater(&ctx);
        assert!(!app.ui.updater.checking);
        assert!(!app.ui.updater.downloading);
        assert!(!app.ui.updater.applying);
        assert!(app.ui.updater.rx.is_none());
    }
}
