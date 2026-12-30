//! Ventana de reporte de errores y diagnóstico local (privacidad primero: nunca sube datos sola).

use super::prelude::*;
use super::widgets;
use crate::pen;
use crate::telemetry::{
    build_github_issue_url, build_markdown_report, BugCategory, DiagnosticSnapshot, DocSummary, ReportIncludeFlags,
    TelemetrySession,
};
use crate::updater::open_url_in_browser;
use egui::{vec2, RichText};

pub(crate) struct BugReportUi {
    pub open: bool,
    pub category: BugCategory,
    pub title: String,
    pub description: String,
    pub steps: String,
    pub show_preview: bool,
    pub status: Option<String>,
    pub telemetry: TelemetrySession,
}

impl Default for BugReportUi {
    fn default() -> Self {
        Self {
            open: false,
            category: BugCategory::Other,
            title: String::new(),
            description: String::new(),
            steps: String::new(),
            show_preview: false,
            status: None,
            telemetry: TelemetrySession::default(),
        }
    }
}

impl OniriApp {
    pub(crate) fn open_bug_report(&mut self, category: BugCategory) {
        self.ui.bug_report.category = category;
        self.ui.bug_report.open = true;
        self.ui.bug_report.status = None;
        self.ui.bug_report.telemetry.mark_crash_seen();
    }

    fn current_diagnostic_snapshot(&self, flags: ReportIncludeFlags) -> DiagnosticSnapshot {
        let doc = DocSummary {
            width: self.doc.width,
            height: self.doc.height,
            fps: self.fps,
            layers: self.doc.layers.len(),
            animated_layers: self.doc.layers.iter().filter(|l| l.animated).count(),
            vector_layers: self.doc.layers.iter().filter(|l| l.vector).count(),
            tabs_open: self.ui.tabs.slots.len(),
        };
        self.ui.bug_report.telemetry.build_snapshot(doc, self.metrics.snapshot(), pen::diagnostics(), flags)
    }

    pub(crate) fn bug_report_window(&mut self, ctx: &egui::Context) {
        if !self.ui.bug_report.open {
            return;
        }
        let max_h = (ctx.screen_rect().height() - 60.0).max(260.0);
        let max_w = (ctx.screen_rect().width() - 40.0).clamp(340.0, 600.0);
        let mut open = self.ui.bug_report.open;
        let mut close_clicked = false;
        let mut copy_clicked = false;
        let mut github_clicked = false;
        let mut export_clicked = false;
        let mut prefs_changed = false;

        let flags = ReportIncludeFlags {
            metrics: self.ui.bug_report.telemetry.prefs.include_metrics,
            tablet: self.ui.bug_report.telemetry.prefs.include_tablet_info,
            crash_log: self.ui.bug_report.telemetry.prefs.include_crash_log,
            events: self.ui.bug_report.telemetry.prefs.collect_breadcrumbs,
        };
        let preview_snap = if self.ui.bug_report.show_preview {
            Some(self.current_diagnostic_snapshot(flags))
        } else {
            None
        };

        egui::Window::new("Reportar error y diagnóstico")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(540.0)
            .max_width(max_w)
            .max_height(max_h)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height((max_h - 80.0).max(160.0)).show(ui, |ui| {
                    widgets::card_frame(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Privacidad: Oniri no envía telemetría en segundo plano. Tú decides qué incluir y cómo compartirlo (rutas personales redactadas automáticamente).")
                                .size(11.0)
                                .color(pal::TEXT_DIM()),
                        );
                    });
                    ui.add_space(6.0);

                    ui.horizontal(|ui| {
                        ui.label("Categoría:");
                        egui::ComboBox::from_id_salt("bug_report_category")
                            .selected_text(self.ui.bug_report.category.label())
                            .show_ui(ui, |ui| {
                                for cat in BugCategory::ALL {
                                    ui.selectable_value(&mut self.ui.bug_report.category, cat, cat.label());
                                }
                            });
                    });
                    ui.add_space(4.0);
                    ui.label(RichText::new("Título breve").size(11.0).color(pal::TEXT_DIM()));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.ui.bug_report.title)
                            .hint_text("Ej.: Sin presión en Gaomon PD1560")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new("Descripción").size(11.0).color(pal::TEXT_DIM()));
                    ui.add(
                        egui::TextEdit::multiline(&mut self.ui.bug_report.description)
                            .hint_text("¿Qué ocurrió y qué esperabas que pasara?")
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(4.0);
                    ui.label(RichText::new("Pasos para reproducir (opcional)").size(11.0).color(pal::TEXT_DIM()));
                    ui.add(
                        egui::TextEdit::multiline(&mut self.ui.bug_report.steps)
                            .hint_text("1. …\n2. …")
                            .desired_rows(2)
                            .desired_width(f32::INFINITY),
                    );

                    ui.add_space(6.0);
                    ui.separator();
                    ui.label(RichText::new("Datos técnicos incluidos").size(11.5).strong().color(pal::ACCENT_LAVENDER()));
                    let prefs = &mut self.ui.bug_report.telemetry.prefs;
                    prefs_changed |= ui.checkbox(&mut prefs.include_tablet_info, "Diagnóstico de tableta y lápiz").changed();
                    prefs_changed |= ui.checkbox(&mut prefs.include_metrics, "Métricas de rendimiento (FPS / RAM)").changed();
                    prefs_changed |= ui.checkbox(&mut prefs.include_crash_log, "Extracto del último cierre inesperado").changed();
                    prefs_changed |= ui.checkbox(&mut prefs.collect_breadcrumbs, "Eventos recientes de la sesión (sin rutas personales)").changed();

                    ui.add_space(4.0);
                    ui.checkbox(&mut self.ui.bug_report.show_preview, "Mostrar vista previa del reporte (Markdown)");
                    if let Some(snap) = preview_snap {
                        let mut md = build_markdown_report(
                            self.ui.bug_report.category,
                            &self.ui.bug_report.title,
                            &self.ui.bug_report.description,
                            &self.ui.bug_report.steps,
                            &snap,
                        );
                        ui.add(
                            egui::TextEdit::multiline(&mut md)
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(8)
                                .desired_width(f32::INFINITY),
                        );
                    }

                    if let Some(msg) = &self.ui.bug_report.status {
                        ui.add_space(4.0);
                        ui.label(RichText::new(msg).size(11.0).color(pal::HIGHLIGHT()));
                    }
                });

                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    if widgets::primary_button(ui, "Abrir en GitHub").clicked() {
                        github_clicked = true;
                    }
                    if ui.button("Copiar reporte").clicked() {
                        copy_clicked = true;
                    }
                    if ui.button("Exportar JSON…").clicked() {
                        export_clicked = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cerrar").clicked() {
                            close_clicked = true;
                        }
                    });
                });
            });

        if prefs_changed {
            self.ui.bug_report.telemetry.save_prefs();
        }
        if github_clicked || copy_clicked || export_clicked {
            let flags = ReportIncludeFlags {
                metrics: self.ui.bug_report.telemetry.prefs.include_metrics,
                tablet: self.ui.bug_report.telemetry.prefs.include_tablet_info,
                crash_log: self.ui.bug_report.telemetry.prefs.include_crash_log,
                events: self.ui.bug_report.telemetry.prefs.collect_breadcrumbs,
            };
            let snap = self.current_diagnostic_snapshot(flags);
            if github_clicked {
                let md = build_markdown_report(
                    self.ui.bug_report.category,
                    &self.ui.bug_report.title,
                    &self.ui.bug_report.description,
                    &self.ui.bug_report.steps,
                    &snap,
                );
                let (url, truncated) = build_github_issue_url(self.ui.bug_report.category, &self.ui.bug_report.title, &md);
                if truncated {
                    ctx.copy_text(md);
                }
                open_url_in_browser(&url);
                self.ui.bug_report.status = Some(if truncated {
                    "Abriendo GitHub Issues (reporte completo copiado al portapapeles).".into()
                } else {
                    "Abriendo GitHub Issues en el navegador.".into()
                });
            } else if copy_clicked {
                let md = build_markdown_report(
                    self.ui.bug_report.category,
                    &self.ui.bug_report.title,
                    &self.ui.bug_report.description,
                    &self.ui.bug_report.steps,
                    &snap,
                );
                ctx.copy_text(md);
                self.ui.bug_report.status = Some("Reporte Markdown copiado al portapapeles.".into());
            } else if export_clicked {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Diagnóstico JSON", &["json"])
                    .set_file_name("oniri_diagnostico.json")
                    .save_file()
                {
                    match serde_json::to_vec_pretty(&snap)
                        .map_err(|e| e.to_string())
                        .and_then(|b| std::fs::write(&path, b).map_err(|e| e.to_string()))
                    {
                        Ok(()) => self.ui.bug_report.status = Some("Diagnóstico exportado en JSON.".into()),
                        Err(e) => self.ui.bug_report.status = Some(format!("Error al exportar: {e}")),
                    }
                }
            }
        }
        self.ui.bug_report.open = open && !close_clicked;
    }

    /// Pestaña "Diagnóstico" dentro de la ventana de Apariencia / Preferencias.
    pub(crate) fn tab_diagnostics(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Diagnóstico y reporte de errores").strong());
        ui.add_space(4.0);
        widgets::card_frame(ui, |ui| {
            ui.set_width(ui.available_width());
            let diag = pen::diagnostics();
            let gpu = std::env::var("WGPU_BACKEND").unwrap_or_else(|_| "auto".into());
            ui.label(RichText::new(format!("Sistema: {} ({}) · GPU: {gpu}", std::env::consts::OS, std::env::consts::ARCH)).size(11.5));
            ui.label(
                RichText::new(format!(
                    "Tableta: {} · fuente activa: {} · wintab32.dll: {}",
                    diag.api.label(),
                    diag.active_source.short_label(),
                    if diag.wintab_dll_found { "sí" } else { "no" }
                ))
                .size(11.0)
                .color(pal::TEXT_DIM()),
            );
            let c = self.ui.bug_report.telemetry.counters;
            ui.label(
                RichText::new(format!(
                    "Sesión: {} trazos · {} deshacer · {} rehacer · {} errores · {} eventos",
                    c.strokes,
                    c.undos,
                    c.redos,
                    c.errors,
                    self.ui.bug_report.telemetry.events.len()
                ))
                .size(11.0)
                .color(pal::TEXT_DIM()),
            );
            if self.ui.bug_report.telemetry.latest_crash.is_some() {
                ui.label(RichText::new("Se encontró un registro de cierre anterior (last_crash.log).").size(11.0).color(pal::HIGHLIGHT()));
            }
        });
        ui.add_space(6.0);
        let mut changed = false;
        let prefs = &mut self.ui.bug_report.telemetry.prefs;
        changed |= ui.checkbox(&mut prefs.collect_breadcrumbs, "Registrar eventos locales de sesión (sin subir nada)").changed();
        changed |= ui.checkbox(&mut prefs.include_tablet_info, "Incluir diagnóstico de tableta por defecto").changed();
        changed |= ui.checkbox(&mut prefs.include_metrics, "Incluir métricas de rendimiento por defecto").changed();
        changed |= ui.checkbox(&mut prefs.include_crash_log, "Incluir último registro de cierre inesperado").changed();
        if changed {
            self.ui.bug_report.telemetry.save_prefs();
        }
        ui.add_space(8.0);
        if widgets::primary_button(ui, "Abrir ventana de reporte de errores…").clicked() {
            self.open_bug_report(BugCategory::Other);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug_report_window_renders_all_categories_without_panic() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, crate::appearance::Appearance::default());
        app.open_bug_report(BugCategory::Tablet);
        app.ui.bug_report.show_preview = true;
        for cat in BugCategory::ALL {
            app.ui.bug_report.category = cat;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                app.bug_report_window(ctx);
            });
        }
    }

    #[test]
    fn timeline_header_and_tabs_render_cleanly_at_narrow_widths() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, crate::appearance::Appearance::default());
        app.open_document_in_tab(
            crate::document::Document::new(320, 240),
            24,
            crate::document::FrameRange::new(1, 12),
            None,
            Some("Documento con nombre bastante largo.oniri".into()),
        );
        app.open_document_in_tab(
            crate::document::Document::new(640, 480),
            24,
            crate::document::FrameRange::new(1, 12),
            None,
            Some("Segunda escena muy larga para probar recorte.oniri".into()),
        );
        app.status_msg = "Mensaje de estado extenso para comprobar truncamiento en barras estrechas".into();
        app.pen_active = true;
        for w in [640.0_f32, 900.0, 1280.0] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(w, 720.0))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                app.status_bar(ctx);
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                    app.doc_tab_bar(ui);
                    let mut tl = std::mem::take(&mut app.ui.timeline);
                    app.timeline_header(ui, &mut tl);
                    app.ui.timeline = tl;
                });
            });
        }
    }
}
