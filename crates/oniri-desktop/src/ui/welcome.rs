//! Pantalla de inicio al abrir Oniri: destaca Animación 2D (nuestro punto fuerte),
//! permite elegir otro tipo de proyecto, abrir archivos o continuar proyectos recientes.

use super::new_doc::{builtin_presets, quick_animation_spec, quick_illustration_spec, DocSpec};
use super::prelude::*;
use super::session::PendingAction;
use crate::document::DocKind;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 10;
const MAX_RECENT_FILE: u64 = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct RecentFile {
    entries: Vec<PathBuf>,
}

fn recent_config_path() -> PathBuf {
    crate::appearance::Appearance::config_path().with_file_name("recent.json")
}

fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn load_recent(path: &Path) -> Vec<PathBuf> {
    use std::io::Read;
    let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
    let mut bytes = Vec::new();
    if f.take(MAX_RECENT_FILE + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_RECENT_FILE {
        return Vec::new();
    }
    let Ok(parsed) = serde_json::from_slice::<RecentFile>(&bytes) else { return Vec::new() };
    let mut out: Vec<PathBuf> = Vec::new();
    for p in parsed.entries {
        if p.as_os_str().is_empty() || out.iter().any(|q| same_path(q, &p)) {
            continue;
        }
        out.push(p);
        if out.len() >= MAX_RECENT {
            break;
        }
    }
    out
}

fn save_recent(path: &Path, entries: &[PathBuf]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let payload = RecentFile { entries: entries.iter().take(MAX_RECENT).cloned().collect() };
    let Ok(json) = serde_json::to_string_pretty(&payload) else { return };
    if json.len() as u64 > MAX_RECENT_FILE {
        return;
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn push_recent(list: &mut Vec<PathBuf>, path: &Path) {
    if path.as_os_str().is_empty() {
        return;
    }
    list.retain(|p| !same_path(p, path));
    list.insert(0, path.to_path_buf());
    list.truncate(MAX_RECENT);
}

fn preset_by_name(name: &str) -> Option<DocSpec> {
    builtin_presets().into_iter().find(|(n, _)| *n == name).map(|(_, s)| s)
}

#[derive(Default)]
pub(crate) struct WelcomeUi {
    pub open: bool,
    pub recent: Vec<PathBuf>,
    pub recent_path: Option<PathBuf>,
    pub error: Option<String>,
}

enum WelcomeAction {
    Quick(DocSpec, &'static str),
    Dialog(DocKind),
    OpenPick,
    OpenPath(PathBuf),
    RemoveRecent(usize),
    ClearRecent,
    GoToCanvas,
}

fn quick_card(ui: &mut egui::Ui, title: &str, subtitle: &str, primary: bool, width: f32) -> egui::Response {
    let h = 62.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let hovered = resp.hovered();
        let bg = if primary {
            if hovered { pal::ACTIVE_FILL() } else { pal::ACCENT_LAVENDER().gamma_multiply(0.18) }
        } else if hovered {
            pal::BG_HOVER()
        } else {
            pal::BG_INPUT()
        };
        let border = if primary || hovered {
            pal::ACCENT_LAVENDER()
        } else {
            pal::BORDER()
        };
        p.rect_filled(rect, 6.0, bg);
        p.rect_stroke(rect, 6.0, egui::Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
        let title_col = if primary { pal::ACCENT_LAVENDER() } else { pal::TEXT() };
        p.text(
            egui::pos2(rect.left() + 12.0, rect.top() + 20.0),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(13.0),
            title_col,
        );
        p.text(
            egui::pos2(rect.left() + 12.0, rect.top() + 42.0),
            egui::Align2::LEFT_CENTER,
            subtitle,
            egui::FontId::proportional(10.5),
            pal::TEXT_DIM(),
        );
    }
    resp
}

impl OniriApp {
    pub(crate) fn init_welcome(&mut self) {
        let path = recent_config_path();
        self.ui.welcome.recent = load_recent(&path);
        self.ui.welcome.recent_path = Some(path);
        self.ui.welcome.error = None;
        self.ui.welcome.open = true;
    }

    pub(crate) fn open_welcome(&mut self) {
        self.end_interactions();
        if let Some(p) = &self.ui.welcome.recent_path {
            self.ui.welcome.recent = load_recent(p);
        } else {
            let p = recent_config_path();
            self.ui.welcome.recent = load_recent(&p);
            self.ui.welcome.recent_path = Some(p);
        }
        self.ui.welcome.error = None;
        self.ui.welcome.open = true;
    }

    pub(crate) fn welcome_open(&self) -> bool {
        self.ui.welcome.open
    }

    pub(crate) fn record_recent(&mut self, path: &Path) {
        push_recent(&mut self.ui.welcome.recent, path);
        if let Some(cfg) = &self.ui.welcome.recent_path {
            save_recent(cfg, &self.ui.welcome.recent);
        }
    }

    pub(crate) fn welcome_view(&mut self, ctx: &egui::Context) {
        if !self.ui.welcome.open {
            return;
        }
        // Esc cierra la pantalla de inicio si no hay otro modal encima.
        let other_modal = self.pen_dialog_open()
            || self.keys_dialog_open()
            || self.new_doc_open()
            || self.subtool_dialog_open()
            || self.workspace_dialog_open()
            || self.confirm_open();
        if !other_modal && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.ui.welcome.open = false;
            return;
        }

        let mut action: Option<WelcomeAction> = None;
        let recent_snapshot = self.ui.welcome.recent.clone();
        let err_msg = self.ui.welcome.error.clone();

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal::BG_DEEP()))
            .show(ctx, |ui| {
                let avail_w = ui.available_width();
                let content_w = (avail_w - 48.0).clamp(320.0, 920.0);
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    ui.add_space(20.0);
                    ui.horizontal(|ui| {
                        let pad = ((avail_w - content_w) * 0.5).max(16.0);
                        ui.add_space(pad);
                        ui.vertical(|ui| {
                            ui.set_width(content_w);

                            // Cabecera con logo
                            ui.horizontal(|ui| {
                                let (logo_rect, _) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::hover());
                                theme::paint_logo_badge(ui.painter(), logo_rect);
                                ui.add_space(10.0);
                                ui.vertical(|ui| {
                                    ui.label(egui::RichText::new("Oniri Studio").size(22.0).strong().color(pal::ACCENT_LAVENDER()));
                                    ui.label(
                                        egui::RichText::new("Estudio nativo de animación 2D tradicional e ilustración")
                                            .size(12.0)
                                            .color(pal::TEXT_DIM()),
                                    );
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.button("Ir al lienzo").on_hover_text("Cerrar inicio y abrir el área de dibujo (Esc)").clicked() {
                                        action = Some(WelcomeAction::GoToCanvas);
                                    }
                                    if ui.button("Abrir archivo…").clicked() {
                                        action = Some(WelcomeAction::OpenPick);
                                    }
                                });
                            });

                            if let Some(err) = &err_msg {
                                ui.add_space(8.0);
                                egui::Frame::new()
                                    .fill(pal::DANGER().gamma_multiply(0.15))
                                    .stroke(egui::Stroke::new(1.0_f32, pal::DANGER()))
                                    .corner_radius(5.0)
                                    .inner_margin(egui::Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        ui.label(egui::RichText::new(err).color(pal::DANGER()).size(11.5));
                                    });
                            }

                            ui.add_space(18.0);

                            // Bloque principal: Animación 2D (punto fuerte de Oniri)
                            egui::Frame::new()
                                .fill(pal::BG_PANEL())
                                .stroke(egui::Stroke::new(1.5_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.75)))
                                .corner_radius(8.0)
                                .inner_margin(egui::Margin::same(16))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        egui::Frame::new()
                                            .fill(pal::ACCENT_LAVENDER().gamma_multiply(0.22))
                                            .corner_radius(4.0)
                                            .inner_margin(egui::Margin::symmetric(7, 2))
                                            .show(ui, |ui| {
                                                ui.label(egui::RichText::new("DESTACADO").size(10.0).strong().color(pal::ACCENT_LAVENDER()));
                                            });
                                        ui.add_space(6.0);
                                        ui.label(egui::RichText::new("Animación 2D").size(16.0).strong().color(pal::TEXT()));
                                    });
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new("Hoja de exposición, papel cebolla configurable, mesa de luz e interpolación tradicional.")
                                            .size(11.5)
                                            .color(pal::TEXT_DIM()),
                                    );
                                    ui.add_space(12.0);
                                    let cols = if content_w >= 760.0 { 4 } else if content_w >= 480.0 { 2 } else { 1 };
                                    let card_w = ((content_w - 32.0 - 8.0 * (cols - 1) as f32) / cols as f32).max(140.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                                        if quick_card(ui, "Full HD · 24 fps", "1920 × 1080 px · 48 frames", true, card_w).clicked() {
                                            action = Some(WelcomeAction::Quick(quick_animation_spec(1920.0, 1080.0, 24, 48), "Animacion_FHD"));
                                        }
                                        if quick_card(ui, "HD · 12 fps", "1280 × 720 px · 24 frames", false, card_w).clicked() {
                                            action = Some(WelcomeAction::Quick(quick_animation_spec(1280.0, 720.0, 12, 24), "Animacion_HD"));
                                        }
                                        if quick_card(ui, "Vertical · 24 fps", "1080 × 1920 px · 48 frames", false, card_w).clicked() {
                                            action = Some(WelcomeAction::Quick(quick_animation_spec(1080.0, 1920.0, 24, 48), "Animacion_Vertical"));
                                        }
                                        if quick_card(ui, "Personalizar animación…", "Elegir fps, marcos y tamaño", false, card_w).clicked() {
                                            action = Some(WelcomeAction::Dialog(DocKind::Animation));
                                        }
                                    });
                                });

                            ui.add_space(16.0);

                            // Otros tipos de documento
                            ui.label(egui::RichText::new("Otros tipos de proyecto").size(13.5).strong().color(pal::TEXT()));
                            ui.add_space(6.0);
                            let cols = if content_w >= 760.0 { 3 } else if content_w >= 480.0 { 2 } else { 1 };
                            let card_w = ((content_w - 8.0 * (cols - 1) as f32) / cols as f32).max(160.0);

                            let others: [(&str, &str, DocKind, Option<DocSpec>, &str); 5] = [
                                (
                                    "Ilustración",
                                    "2048 × 2048 px · Color",
                                    DocKind::Illustration,
                                    Some(quick_illustration_spec(2048.0, 2048.0)),
                                    "Ilustracion",
                                ),
                                (
                                    "Cómic",
                                    "A4 en color · 350 ppp · Guías de corte",
                                    DocKind::Comic,
                                    preset_by_name("Cómic A4 en color (Oniri)"),
                                    "Comic_A4",
                                ),
                                (
                                    "Manga",
                                    "B4 comercial · 600 ppp · Monocromo",
                                    DocKind::Manga,
                                    preset_by_name("Manga B4 comercial"),
                                    "Manga_B4",
                                ),
                                (
                                    "Fanzine / Doujinshi",
                                    "B5 · 600 ppp · Monocromo",
                                    DocKind::Fanzine,
                                    preset_by_name("Doujinshi B5"),
                                    "Doujinshi_B5",
                                ),
                                (
                                    "Webtoon",
                                    "800 × 20000 px · 16 divisiones",
                                    DocKind::Webtoon,
                                    preset_by_name("800 × 20000"),
                                    "Webtoon",
                                ),
                            ];

                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                                for (title, sub, kind, spec, stem) in others {
                                    egui::Frame::new()
                                        .fill(pal::BG_PANEL())
                                        .stroke(egui::Stroke::new(1.0_f32, pal::BORDER()))
                                        .corner_radius(6.0)
                                        .inner_margin(egui::Margin::same(10))
                                        .show(ui, |ui| {
                                            ui.set_width((card_w - 22.0).max(120.0));
                                            ui.label(egui::RichText::new(title).size(13.0).strong().color(pal::TEXT()));
                                            ui.label(egui::RichText::new(sub).size(10.5).color(pal::TEXT_DIM()));
                                            ui.add_space(6.0);
                                            ui.horizontal(|ui| {
                                                if let Some(sp) = spec {
                                                    if ui.button("Crear rápido").clicked() {
                                                        action = Some(WelcomeAction::Quick(sp, stem));
                                                    }
                                                }
                                                if ui.button("Ajustes…").clicked() {
                                                    action = Some(WelcomeAction::Dialog(kind));
                                                }
                                            });
                                        });
                                }
                            });

                            ui.add_space(16.0);

                            // Proyectos recientes
                            egui::Frame::new()
                                .fill(pal::BG_PANEL())
                                .stroke(egui::Stroke::new(1.0_f32, pal::BORDER()))
                                .corner_radius(6.0)
                                .inner_margin(egui::Margin::same(12))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new("Proyectos recientes").size(13.0).strong().color(pal::TEXT()));
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            if !recent_snapshot.is_empty() && ui.button("Limpiar recientes").clicked() {
                                                action = Some(WelcomeAction::ClearRecent);
                                            }
                                            if ui.button("Nuevo documento avanzado…").clicked() {
                                                action = Some(WelcomeAction::Dialog(DocKind::Illustration));
                                            }
                                        });
                                    });
                                    ui.add_space(6.0);
                                    if recent_snapshot.is_empty() {
                                        ui.label(
                                            egui::RichText::new("No hay proyectos recientes todavía. Crea una animación o abre un archivo .oniri / .clip.")
                                                .size(11.0)
                                                .color(pal::TEXT_DIM()),
                                        );
                                    } else {
                                        for (idx, p) in recent_snapshot.iter().enumerate() {
                                            let fname = p
                                                .file_name()
                                                .map(|n| n.to_string_lossy().into_owned())
                                                .unwrap_or_else(|| p.to_string_lossy().into_owned());
                                            let dir = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                                            ui.horizontal(|ui| {
                                                let label = format!("{fname}  —  {dir}");
                                                if ui
                                                    .add(egui::Button::new(egui::RichText::new(label).size(11.5)).frame(false))
                                                    .on_hover_text(p.to_string_lossy().as_ref())
                                                    .clicked()
                                                {
                                                    action = Some(WelcomeAction::OpenPath(p.clone()));
                                                }
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if ui.small_button("Quitar").clicked() {
                                                        action = Some(WelcomeAction::RemoveRecent(idx));
                                                    }
                                                });
                                            });
                                        }
                                    }
                                });

                            ui.add_space(24.0);
                        });
                    });
                });
            });

        if let Some(act) = action {
            match act {
                WelcomeAction::Quick(spec, name) => {
                    self.ui.welcome.error = None;
                    if self.has_unsaved_changes() {
                        self.request(PendingAction::QuickNew(Box::new((spec, name.to_string()))));
                    } else if let Err(e) = self.create_quick_doc(spec, name) {
                        self.ui.welcome.error = Some(e);
                    }
                }
                WelcomeAction::Dialog(kind) => {
                    self.ui.welcome.error = None;
                    self.open_new_doc_dialog_for(kind);
                }
                WelcomeAction::OpenPick => {
                    self.ui.welcome.error = None;
                    self.request(PendingAction::Open);
                }
                WelcomeAction::OpenPath(path) => {
                    self.ui.welcome.error = None;
                    if self.has_unsaved_changes() {
                        self.request(PendingAction::OpenPath(path));
                    } else {
                        self.io_open_path(path);
                    }
                }
                WelcomeAction::RemoveRecent(idx) => {
                    if idx < self.ui.welcome.recent.len() {
                        self.ui.welcome.recent.remove(idx);
                        if let Some(cfg) = &self.ui.welcome.recent_path {
                            save_recent(cfg, &self.ui.welcome.recent);
                        }
                    }
                }
                WelcomeAction::ClearRecent => {
                    self.ui.welcome.recent.clear();
                    if let Some(cfg) = &self.ui.welcome.recent_path {
                        save_recent(cfg, &self.ui.welcome.recent);
                    }
                }
                WelcomeAction::GoToCanvas => {
                    self.ui.welcome.open = false;
                }
            }
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::Appearance;

    #[test]
    fn recent_dedup_order_and_cap() {
        let mut list = Vec::new();
        for i in 0..15 {
            push_recent(&mut list, &PathBuf::from(format!("C:\\proj\\anim_{i}.oniri")));
        }
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0], PathBuf::from("C:\\proj\\anim_14.oniri"));

        // Re-añadir uno existente (incluso con distinta capitalización en Windows) lo mueve al inicio sin duplicar.
        push_recent(&mut list, &PathBuf::from("C:\\proj\\anim_10.oniri"));
        assert_eq!(list.len(), MAX_RECENT);
        assert_eq!(list[0], PathBuf::from("C:\\proj\\anim_10.oniri"));
    }

    #[test]
    fn recent_roundtrip_and_corrupt_file() {
        let dir = std::env::temp_dir().join(format!("oniri_welcome_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("recent.json");

        let items = vec![PathBuf::from("a.oniri"), PathBuf::from("b.clip")];
        save_recent(&file, &items);
        assert_eq!(load_recent(&file), items);

        // Archivo corrupto: no falla, devuelve lista vacía.
        std::fs::write(&file, b"{not valid json").unwrap();
        assert!(load_recent(&file).is_empty());

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn quick_animation_creates_animated_doc_and_closes_welcome() {
        let mut app = OniriApp::new(None, Appearance::default());
        app.ui.welcome.open = true;
        assert!(app.modal_open());

        let spec = quick_animation_spec(1920.0, 1080.0, 24, 48);
        app.create_quick_doc(spec, "Escena_01").unwrap();

        assert!(!app.welcome_open());
        assert!(!app.modal_open());
        assert_eq!(app.fps, 24);
        assert_eq!(app.frame_range().count(), 48);
        assert_eq!(app.doc.meta().kind, DocKind::Animation);
        assert!(app.doc.layers.iter().any(|l| l.animated));
        assert_eq!(app.ui.session.doc_name.as_deref(), Some("Escena_01"));
    }

    #[test]
    fn welcome_open_blocks_canvas_via_modal_open() {
        let mut app = OniriApp::new(None, Appearance::default());
        assert!(!app.modal_open());
        app.ui.welcome.open = true;
        assert!(app.modal_open());
    }
}
