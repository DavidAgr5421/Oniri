//! Pantalla de inicio de Oniri Studio (rediseño de 4 iteraciones):
//! 1. Arquitectura de escritorio completa: barra lateral fija (230 px) + área principal fluida con
//!    rejillas de columnas calculadas (`chunks`), eliminando cualquier desbordamiento o vacío muerto.
//! 2. Banner principal ilustrado (`egui::Painter`: perforaciones de película y anillos de papel
//!    cebolla) + tarjetas de plantillas con miniaturas proporcionales reales (16:9, 9:16, 1:1,
//!    viñetas de cómic/manga y tira vertical de webtoon).
//! 3. Tarjetas de proyectos recientes con miniaturas reales extraídas de `preview.png` dentro del
//!    archivo `.oniri`, estado vacío ilustrado y búsqueda en vivo.
//! 4. Pestaña «Novedades» con accesos directos a Pincel normal/vectorial, Huesos 2D, Sombreado CSP
//!    y Puente IA (MCP), más preferencia persistida «Mostrar al iniciar».

use super::new_doc::{builtin_presets, quick_animation_spec, quick_illustration_spec, DocSpec};
use super::prelude::*;
use super::session::PendingAction;
use crate::document::DocKind;
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Painter, Rect, Sense, Stroke, StrokeKind, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 10;
const MAX_RECENT_FILE: u64 = 64 * 1024;
const SIDEBAR_W: f32 = 230.0;
const CARD_GAP: f32 = 12.0;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct RecentFile {
    entries: Vec<PathBuf>,
    show_on_startup: bool,
}

impl Default for RecentFile {
    fn default() -> Self {
        Self { entries: Vec::new(), show_on_startup: true }
    }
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

fn load_recent_state(path: &Path) -> (Vec<PathBuf>, bool) {
    let Ok(f) = std::fs::File::open(path) else { return (Vec::new(), true) };
    let mut bytes = Vec::new();
    if f.take(MAX_RECENT_FILE + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > MAX_RECENT_FILE {
        return (Vec::new(), true);
    }
    let Ok(parsed) = serde_json::from_slice::<RecentFile>(&bytes) else { return (Vec::new(), true) };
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
    (out, parsed.show_on_startup)
}

#[cfg(test)]
fn load_recent(path: &Path) -> Vec<PathBuf> {
    load_recent_state(path).0
}

fn save_recent_state(path: &Path, entries: &[PathBuf], show_on_startup: bool) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let payload = RecentFile {
        entries: entries.iter().take(MAX_RECENT).cloned().collect(),
        show_on_startup,
    };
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

/// Extrae `preview.png` dentro de un proyecto `.oniri`, `.oniri.zip` o `.zip` de Oniri para
/// mostrarlo en las tarjetas recientes.
pub(crate) fn load_oniri_preview_image(path: &Path) -> Option<egui::ColorImage> {
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    if !crate::io::is_oniri_path(path) && ext.as_deref() != Some("zip") {
        return None;
    }
    let bytes = crate::io::read_preview_png(path)?;
    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw()))
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum WelcomeTab {
    #[default]
    Home,
    Templates,
    Recent,
    WhatsNew,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TemplateFilter {
    #[default]
    All,
    Animation,
    Illustration,
    ComicManga,
    Webtoon,
}

impl TemplateFilter {
    const ALL: [(Self, &'static str); 5] = [
        (Self::All, "Todas"),
        (Self::Animation, "Animación"),
        (Self::Illustration, "Ilustración"),
        (Self::ComicManga, "Cómic y Manga"),
        (Self::Webtoon, "Webtoon"),
    ];
}

#[derive(Clone, Copy)]
enum PreviewKind {
    FilmWide,
    Storyboard,
    VerticalPhone,
    SquareCanvas,
    ComicGrid,
    MangaPage,
    Fanzine,
    WebtoonStrip,
}

struct TemplateItem {
    title: &'static str,
    subtitle: &'static str,
    badge: &'static str,
    category: TemplateFilter,
    kind: DocKind,
    preview: PreviewKind,
    spec: Option<DocSpec>,
    stem: &'static str,
}

fn build_templates() -> &'static [TemplateItem] {
    static TEMPLATES: std::sync::OnceLock<Vec<TemplateItem>> = std::sync::OnceLock::new();
    TEMPLATES.get_or_init(|| vec![
        TemplateItem {
            title: "Animación Full HD",
            subtitle: "1920 × 1080 px · 24 fps · 48 frames",
            badge: "24 fps",
            category: TemplateFilter::Animation,
            kind: DocKind::Animation,
            preview: PreviewKind::FilmWide,
            spec: Some(quick_animation_spec(1920.0, 1080.0, 24, 48)),
            stem: "Animacion_FHD",
        },
        TemplateItem {
            title: "Animación HD",
            subtitle: "1280 × 720 px · 12 fps · 24 frames",
            badge: "12 fps",
            category: TemplateFilter::Animation,
            kind: DocKind::Animation,
            preview: PreviewKind::Storyboard,
            spec: Some(quick_animation_spec(1280.0, 720.0, 12, 24)),
            stem: "Animacion_HD",
        },
        TemplateItem {
            title: "Animación Vertical",
            subtitle: "1080 × 1920 px · 24 fps · 48 frames",
            badge: "9:16",
            category: TemplateFilter::Animation,
            kind: DocKind::Animation,
            preview: PreviewKind::VerticalPhone,
            spec: Some(quick_animation_spec(1080.0, 1920.0, 24, 48)),
            stem: "Animacion_Vertical",
        },
        TemplateItem {
            title: "Ilustración",
            subtitle: "2048 × 2048 px · Color RGB",
            badge: "1:1",
            category: TemplateFilter::Illustration,
            kind: DocKind::Illustration,
            preview: PreviewKind::SquareCanvas,
            spec: Some(quick_illustration_spec(2048.0, 2048.0)),
            stem: "Ilustracion",
        },
        TemplateItem {
            title: "Cómic A4 en color",
            subtitle: "A4 · 350 ppp · Guías de corte",
            badge: "350 ppp",
            category: TemplateFilter::ComicManga,
            kind: DocKind::Comic,
            preview: PreviewKind::ComicGrid,
            spec: preset_by_name("Cómic A4 en color (Oniri)"),
            stem: "Comic_A4",
        },
        TemplateItem {
            title: "Manga B4 comercial",
            subtitle: "B4 · 600 ppp · Monocromo",
            badge: "600 ppp",
            category: TemplateFilter::ComicManga,
            kind: DocKind::Manga,
            preview: PreviewKind::MangaPage,
            spec: preset_by_name("Manga B4 comercial"),
            stem: "Manga_B4",
        },
        TemplateItem {
            title: "Doujinshi B5",
            subtitle: "B5 · 600 ppp · Monocromo",
            badge: "B5",
            category: TemplateFilter::ComicManga,
            kind: DocKind::Fanzine,
            preview: PreviewKind::Fanzine,
            spec: preset_by_name("Doujinshi B5"),
            stem: "Doujinshi_B5",
        },
        TemplateItem {
            title: "Webtoon vertical",
            subtitle: "800 × 20000 px · 16 divisiones",
            badge: "Tira",
            category: TemplateFilter::Webtoon,
            kind: DocKind::Webtoon,
            preview: PreviewKind::WebtoonStrip,
            spec: preset_by_name("800 × 20000"),
            stem: "Webtoon",
        },
    ])
}

pub(crate) struct WelcomeUi {
    pub open: bool,
    pub tab: WelcomeTab,
    pub filter: TemplateFilter,
    pub search: String,
    pub show_on_startup: bool,
    pub recent: Vec<PathBuf>,
    pub recent_path: Option<PathBuf>,
    pub error: Option<String>,
    thumbs: HashMap<PathBuf, Option<egui::TextureHandle>>,
}

impl Default for WelcomeUi {
    fn default() -> Self {
        Self {
            open: false,
            tab: WelcomeTab::Home,
            filter: TemplateFilter::All,
            search: String::new(),
            show_on_startup: true,
            recent: Vec::new(),
            recent_path: None,
            error: None,
            thumbs: HashMap::new(),
        }
    }
}

enum WelcomeAction {
    Quick(DocSpec, &'static str),
    Dialog(DocKind),
    OpenPick,
    OpenPath(PathBuf),
    RemoveRecent(usize),
    ClearRecent,
    GoToCanvas,
    OpenShading,
    OpenMcp,
    OpenUpdater,
    SetTab(WelcomeTab),
    ToggleStartup(bool),
}

// ---------------------------------------------------------------------------
// Pintura vectorial de iconos, miniaturas de plantillas y banner (sin emojis)
// ---------------------------------------------------------------------------

fn paint_nav_icon(p: &Painter, rect: Rect, tab: WelcomeTab, col: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.42;
    let st = Stroke::new(1.4_f32, col);
    let pt = |x: f32, y: f32| pos2(c.x + x * r, c.y + y * r);
    match tab {
        WelcomeTab::Home => {
            p.add(egui::Shape::line(vec![pt(-0.9, -0.05), pt(0.0, -0.85), pt(0.9, -0.05)], st));
            p.add(egui::Shape::line(vec![pt(-0.6, -0.2), pt(-0.6, 0.8), pt(0.6, 0.8), pt(0.6, -0.2)], st));
        }
        WelcomeTab::Templates => {
            let s = r * 0.72;
            for (dx, dy) in [(-0.48, -0.48), (0.48, -0.48), (-0.48, 0.48), (0.48, 0.48)] {
                p.rect_stroke(Rect::from_center_size(pt(dx, dy), Vec2::splat(s)), 1.5, st, StrokeKind::Inside);
            }
        }
        WelcomeTab::Recent => {
            p.circle_stroke(c, r * 0.85, st);
            p.line_segment([c, pt(0.0, -0.5)], st);
            p.line_segment([c, pt(0.45, 0.25)], st);
        }
        WelcomeTab::WhatsNew => {
            p.line_segment([pt(0.0, -0.9), pt(0.0, 0.9)], st);
            p.line_segment([pt(-0.9, 0.0), pt(0.9, 0.0)], st);
            p.line_segment([pt(-0.5, -0.5), pt(0.5, 0.5)], Stroke::new(1.1_f32, col.gamma_multiply(0.75)));
            p.line_segment([pt(0.5, -0.5), pt(-0.5, 0.5)], Stroke::new(1.1_f32, col.gamma_multiply(0.75)));
        }
    }
}

fn paint_template_preview(p: &Painter, rect: Rect, kind: PreviewKind, hovered: bool) {
    let accent = pal::ACCENT_LAVENDER();
    p.rect_filled(rect, CornerRadius::same(6), pal::BG_DEEP());
    p.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, if hovered { accent.gamma_multiply(0.55) } else { pal::BORDER().gamma_multiply(0.6) }), StrokeKind::Inside);

    let c = rect.center();
    let paper_col = Color32::from_rgb(236, 234, 246);
    let guide_col = Color32::from_rgba_unmultiplied(120, 108, 178, 120);
    let st = Stroke::new(1.0_f32, guide_col);

    match kind {
        PreviewKind::FilmWide | PreviewKind::Storyboard => {
            let h = rect.height() * 0.62;
            let w = (h * 16.0 / 9.0).min(rect.width() * 0.80);
            let fr = Rect::from_center_size(c, vec2(w, h));
            p.rect_filled(fr, 2.0, paper_col);
            p.rect_stroke(fr.shrink(5.0), 1.0, st, StrokeKind::Inside);
            if matches!(kind, PreviewKind::FilmWide) {
                // Perforaciones laterales sutiles de película.
                let perf = Color32::from_rgba_unmultiplied(166, 150, 230, 95);
                for k in 0..4 {
                    let y = fr.top() + 5.0 + k as f32 * ((fr.height() - 10.0) / 3.0);
                    p.rect_filled(Rect::from_center_size(pos2(fr.left() - 6.0, y), vec2(5.0, 4.0)), 1.0, perf);
                    p.rect_filled(Rect::from_center_size(pos2(fr.right() + 6.0, y), vec2(5.0, 4.0)), 1.0, perf);
                }
                p.circle_stroke(c + vec2(-6.0, 0.0), h * 0.19, Stroke::new(1.3_f32, accent.gamma_multiply(0.45)));
                p.circle_stroke(c + vec2(6.0, 0.0), h * 0.19, Stroke::new(1.3_f32, accent.gamma_multiply(0.85)));
            } else {
                p.line_segment([pos2(fr.left() + 8.0, c.y + 4.0), pos2(fr.right() - 8.0, c.y + 4.0)], st);
                p.circle_stroke(pos2(c.x - 10.0, c.y - 4.0), 6.0, st);
            }
        }
        PreviewKind::VerticalPhone => {
            let h = rect.height() * 0.78;
            let w = h * 9.0 / 16.0;
            let fr = Rect::from_center_size(c, vec2(w, h));
            p.rect_filled(fr, 4.0, paper_col);
            p.rect_stroke(fr.shrink(4.0), 2.0, st, StrokeKind::Inside);
            p.circle_filled(pos2(c.x, fr.top() + 5.0), 1.6, guide_col);
            p.circle_stroke(c, w * 0.28, Stroke::new(1.3_f32, accent.gamma_multiply(0.8)));
        }
        PreviewKind::SquareCanvas => {
            let s = rect.height() * 0.72;
            let fr = Rect::from_center_size(c, Vec2::splat(s));
            p.rect_filled(fr, 2.0, paper_col);
            // Regla de tercios.
            for t in [1.0 / 3.0, 2.0 / 3.0] {
                p.vline(fr.left() + fr.width() * t, fr.y_range(), st);
                p.hline(fr.x_range(), fr.top() + fr.height() * t, st);
            }
            p.circle_filled(pos2(fr.left() + fr.width() * 0.34, fr.top() + fr.height() * 0.36), 4.0, accent.gamma_multiply(0.75));
        }
        PreviewKind::ComicGrid | PreviewKind::MangaPage | PreviewKind::Fanzine => {
            let h = rect.height() * 0.78;
            let w = h * 0.72;
            let fr = Rect::from_center_size(c, vec2(w, h));
            p.rect_filled(fr, 1.5, paper_col);
            let ink = Stroke::new(1.2_f32, Color32::from_rgb(55, 50, 78));
            let top_panel = Rect::from_min_max(pos2(fr.left() + 4.0, fr.top() + 4.0), pos2(fr.right() - 4.0, fr.top() + h * 0.44));
            let bot_l = Rect::from_min_max(pos2(fr.left() + 4.0, fr.top() + h * 0.50), pos2(c.x - 1.5, fr.bottom() - 4.0));
            let bot_r = Rect::from_min_max(pos2(c.x + 1.5, fr.top() + h * 0.50), pos2(fr.right() - 4.0, fr.bottom() - 4.0));
            for pr in [top_panel, bot_l, bot_r] {
                p.rect_stroke(pr, 0.0, ink, StrokeKind::Inside);
            }
            if matches!(kind, PreviewKind::ComicGrid) {
                p.rect_filled(top_panel.shrink(2.0), 0.0, accent.gamma_multiply(0.25));
            }
        }
        PreviewKind::WebtoonStrip => {
            let h = rect.height() * 0.82;
            let w = h * 0.38;
            let fr = Rect::from_center_size(c, vec2(w, h));
            p.rect_filled(fr, 2.0, paper_col);
            for f in [0.28, 0.55, 0.80] {
                let y = fr.top() + h * f;
                p.hline(fr.x_range(), y, st);
            }
            p.rect_filled(Rect::from_min_max(pos2(fr.left() + 3.0, fr.top() + 4.0), pos2(fr.right() - 3.0, fr.top() + h * 0.23)), 1.0, accent.gamma_multiply(0.28));
        }
    }
}

fn paint_hero_banner(ui: &mut egui::Ui, width: f32) -> (bool, bool) {
    let h = 158.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    let p = ui.painter().with_clip_rect(rect);
    let accent = pal::ACCENT_LAVENDER();

    p.rect_filled(rect, CornerRadius::same(10), pal::BG_PANEL());
    // Brillo atmosférico suave a la derecha.
    p.circle_filled(pos2(rect.right() - 120.0, rect.center().y - 10.0), 160.0, accent.gamma_multiply(0.08));
    p.circle_filled(pos2(rect.right() - 40.0, rect.bottom() - 10.0), 120.0, pal::HIGHLIGHT().gamma_multiply(0.06));
    p.rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0_f32, accent.gamma_multiply(0.45)), StrokeKind::Inside);

    // Arte decorativo estilo estudio (solo si hay espacio horizontal suficiente).
    if rect.width() > 620.0 {
        let art_cx = rect.right() - 148.0;
        let art_cy = rect.center().y;
        let film = Rect::from_center_size(pos2(art_cx, art_cy), vec2(210.0, 112.0));
        p.rect_filled(film, 6.0, pal::BG_DEEP().gamma_multiply(0.85));
        p.rect_stroke(film, 6.0, Stroke::new(1.0_f32, accent.gamma_multiply(0.4)), StrokeKind::Inside);
        for k in 0..7 {
            let x = film.left() + 15.0 + k as f32 * 30.0;
            p.rect_filled(Rect::from_center_size(pos2(x, film.top() + 8.0), vec2(12.0, 6.0)), 1.5, accent.gamma_multiply(0.28));
            p.rect_filled(Rect::from_center_size(pos2(x, film.bottom() - 8.0), vec2(12.0, 6.0)), 1.5, accent.gamma_multiply(0.28));
        }
        // Fotogramas fantasma estilo papel cebolla + arco guía de trayectoria.
        let centers = [(-42.0, 0.20, 18.0), (-16.0, 0.40, 20.0), (10.0, 0.65, 22.0), (36.0, 0.96, 23.0)];
        for (dx, alpha, rad) in centers {
            let col = if dx > 20.0 { pal::HIGHLIGHT() } else { accent };
            p.circle_stroke(pos2(art_cx + dx, art_cy - 2.0), rad, Stroke::new(2.0_f32, col.gamma_multiply(alpha)));
        }
        let arc_pts: Vec<egui::Pos2> = (0..=16)
            .map(|i| {
                let t = i as f32 / 16.0;
                let x = art_cx - 60.0 + t * 120.0;
                let y = art_cy + 26.0 - (t * std::f32::consts::PI).sin() * 12.0;
                pos2(x, y)
            })
            .collect();
        p.extend(egui::Shape::dashed_line(&arc_pts, Stroke::new(1.0_f32, accent.gamma_multiply(0.45)), 3.0, 2.5));
        p.line_segment([pos2(art_cx - 72.0, art_cy + 28.0), pos2(art_cx + 72.0, art_cy + 28.0)], Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.8)));
        // Pequeños nodos de clave en la línea de tiempo inferior.
        for dx in [-42.0_f32, -16.0, 10.0, 36.0] {
            let dc = pos2(art_cx + dx, art_cy + 28.0);
            p.add(egui::Shape::convex_polygon(
                vec![dc + vec2(0.0, -3.5), dc + vec2(3.5, 0.0), dc + vec2(0.0, 3.5), dc + vec2(-3.5, 0.0)],
                if dx > 20.0 { pal::HIGHLIGHT() } else { accent },
                Stroke::NONE,
            ));
        }
    }

    // Texto y botones del banner superpuestos de forma exacta y sin solapar el arte.
    let text_w = (rect.width() - if rect.width() > 620.0 { 300.0 } else { 44.0 }).max(240.0);
    let inner = Rect::from_min_size(pos2(rect.left() + 24.0, rect.top() + 20.0), vec2(text_w, h - 36.0));
    let mut click_anim = false;
    let mut click_illus = false;
    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)), |ui| {
        egui::Frame::new()
            .fill(accent.gamma_multiply(0.18))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.label(egui::RichText::new("ESTUDIO 2D NATIVO").size(9.5).strong().color(accent));
            });
        ui.add_space(8.0);
        ui.label(egui::RichText::new("Animación tradicional e ilustración").size(22.0).strong().color(pal::TEXT()));
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("Pinceles normales y vectoriales, papel cebolla, mesa de luz, huesos 2D y asistente IA.")
                .size(12.0)
                .color(pal::TEXT_DIM()),
        );
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let anim_btn = egui::Button::new(egui::RichText::new("Nueva Animación · 24 fps").size(12.5).strong().color(Color32::from_rgb(20, 16, 30)))
                .fill(accent)
                .corner_radius(6.0)
                .min_size(vec2(190.0, 32.0));
            if ui.add(anim_btn).clicked() {
                click_anim = true;
            }
            let illus_btn = egui::Button::new(egui::RichText::new("Nueva Ilustración").size(12.5).color(pal::TEXT()))
                .fill(pal::BG_INPUT())
                .stroke(Stroke::new(1.0_f32, pal::BORDER()))
                .corner_radius(6.0)
                .min_size(vec2(146.0, 32.0));
            if ui.add(illus_btn).clicked() {
                click_illus = true;
            }
        });
    });

    (click_anim, click_illus)
}

fn template_card(ui: &mut egui::Ui, item: &TemplateItem, width: f32) -> (bool, bool) {
    let preview_h = 106.0;
    let total_h = preview_h + 62.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, total_h), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    let accent = pal::ACCENT_LAVENDER();

    p.rect_filled(rect, CornerRadius::same(8), if hovered { pal::BG_HOVER() } else { pal::BG_PANEL() });
    p.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, if hovered { accent } else { pal::BORDER() }),
        StrokeKind::Inside,
    );

    let prev_rect = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 8.0), pos2(rect.right() - 8.0, rect.top() + 8.0 + preview_h));
    paint_template_preview(p, prev_rect, item.preview, hovered);
    p.rect_stroke(prev_rect, 6.0, Stroke::new(1.0_f32, if hovered { accent.gamma_multiply(0.55) } else { pal::BORDER().gamma_multiply(0.5) }), StrokeKind::Inside);
    // Marco seguro punteado sutil en plantillas de animación.
    if item.category == TemplateFilter::Animation {
        let safe = prev_rect.shrink2(vec2(18.0, 14.0));
        let pts = [safe.left_top(), safe.right_top(), safe.right_bottom(), safe.left_bottom(), safe.left_top()];
        p.extend(egui::Shape::dashed_line(&pts, Stroke::new(0.8_f32, accent.gamma_multiply(if hovered { 0.45 } else { 0.22 })), 3.0, 3.0));
    }

    // Etiqueta de categoría arriba a la izquierda de la vista previa.
    let (cat_lbl, cat_col) = match item.category {
        TemplateFilter::Animation => ("Animación", pal::ACCENT_LAVENDER()),
        TemplateFilter::Illustration => ("Ilustración", pal::ACCENT_BLUE()),
        TemplateFilter::ComicManga => ("Cómic/Manga", Color32::from_rgb(248, 173, 118)),
        TemplateFilter::Webtoon => ("Webtoon", Color32::from_rgb(134, 239, 172)),
        TemplateFilter::All => ("Proyecto", pal::TEXT_DIM()),
    };
    let cg = p.layout_no_wrap(cat_lbl.to_string(), FontId::proportional(9.0), cat_col);
    let crect = Rect::from_min_size(pos2(prev_rect.left() + 6.0, prev_rect.top() + 6.0), vec2(cg.size().x + 10.0, 15.0));
    p.rect_filled(crect, 4.0, Color32::from_rgba_unmultiplied(18, 15, 28, 215));
    p.rect_stroke(crect, 4.0, Stroke::new(0.8_f32, cat_col.gamma_multiply(0.45)), StrokeKind::Inside);
    p.galley(crect.center() - cg.size() * 0.5, cg, cat_col);

    // Insignia compacta en la esquina inferior derecha de la vista previa.
    let badge_g = p.layout_no_wrap(item.badge.to_string(), FontId::monospace(9.0), pal::TEXT());
    let badge_rect = Rect::from_min_size(
        pos2(prev_rect.right() - badge_g.size().x - 14.0, prev_rect.bottom() - 21.0),
        vec2(badge_g.size().x + 10.0, 16.0),
    );
    p.rect_filled(badge_rect, 4.0, Color32::from_rgba_unmultiplied(18, 15, 28, 220));
    p.rect_stroke(badge_rect, 4.0, Stroke::new(0.8_f32, pal::BORDER().gamma_multiply(0.7)), StrokeKind::Inside);
    p.galley(badge_rect.center() - badge_g.size() * 0.5, badge_g, pal::TEXT());

    p.with_clip_rect(rect.shrink(10.0)).text(
        pos2(rect.left() + 10.0, prev_rect.bottom() + 17.0),
        Align2::LEFT_CENTER,
        item.title,
        FontId::proportional(13.0),
        if hovered { accent } else { pal::TEXT() },
    );
    p.with_clip_rect(rect.shrink(10.0)).text(
        pos2(rect.left() + 10.0, prev_rect.bottom() + 36.0),
        Align2::LEFT_CENTER,
        item.subtitle,
        FontId::proportional(10.2),
        pal::TEXT_DIM(),
    );

    // Pequeño botón «Ajustes» en la esquina inferior derecha.
    let gear_rect = Rect::from_min_size(pos2(rect.right() - 28.0, rect.bottom() - 26.0), vec2(20.0, 18.0));
    let gear_resp = ui.interact(gear_rect, ui.id().with(("tpl_cfg", item.title)), Sense::click());
    if gear_resp.hovered() {
        p.rect_filled(gear_rect, 4.0, pal::ACTIVE_FILL());
    }
    super::rail::paint_glyph(p, gear_rect.shrink(2.0), super::rail::Glyph::Gear, if gear_resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() });
    let gear_clicked = gear_resp.on_hover_text("Personalizar tamaño y ajustes…").clicked();
    let card_clicked = resp.clicked() && !gear_clicked;
    (card_clicked, gear_clicked)
}

fn empty_recent_state(ui: &mut egui::Ui, width: f32) -> (bool, bool) {
    let mut open_clicked = false;
    let mut anim_clicked = false;
    egui::Frame::new()
        .fill(pal::BG_PANEL())
        .stroke(Stroke::new(1.0_f32, pal::BORDER()))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(24, 30))
        .show(ui, |ui| {
            ui.set_width((width - 50.0).max(200.0));
            ui.vertical_centered(|ui| {
                let (icon_rect, _) = ui.allocate_exact_size(vec2(72.0, 52.0), Sense::hover());
                let p = ui.painter();
                p.rect_filled(icon_rect.shrink2(vec2(8.0, 6.0)), 4.0, pal::BG_DEEP());
                p.rect_stroke(icon_rect.shrink2(vec2(8.0, 6.0)), 4.0, Stroke::new(1.2_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.5)), StrokeKind::Inside);
                p.circle_stroke(icon_rect.center() + vec2(-6.0, 0.0), 10.0, Stroke::new(1.3_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.45)));
                p.circle_stroke(icon_rect.center() + vec2(6.0, 0.0), 10.0, Stroke::new(1.3_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.85)));
                ui.add_space(10.0);
                ui.label(egui::RichText::new("Todavía no hay proyectos recientes").size(14.0).strong().color(pal::TEXT()));
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new("Crea una animación o abre un archivo .oniri / .clip para retomarlo aquí con su vista previa.")
                        .size(11.5)
                        .color(pal::TEXT_DIM()),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Crear animación Full HD").clicked() {
                        anim_clicked = true;
                    }
                    if ui.button("Abrir archivo…").clicked() {
                        open_clicked = true;
                    }
                });
            });
        });
    (open_clicked, anim_clicked)
}

fn spotlight_card(ui: &mut egui::Ui, title: &str, shortcut: &str, desc: &str, btn: Option<&str>, width: f32, id: u8) -> bool {
    let mut clicked = false;
    let accent = match id {
        0 => Color32::from_rgb(100, 215, 225),
        1 => pal::ACCENT_LAVENDER(),
        2 => Color32::from_rgb(251, 191, 36),
        _ => Color32::from_rgb(110, 210, 140),
    };
    egui::Frame::new()
        .fill(pal::BG_PANEL())
        .stroke(Stroke::new(1.0_f32, pal::BORDER()))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_width((width - 34.0).max(160.0));
            ui.set_min_height(118.0);
            ui.horizontal(|ui| {
                // Insignia geométrica pintada por función (sin emojis Unicode).
                let (badge, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                let bp = ui.painter();
                bp.rect_filled(badge, 6.0, accent.gamma_multiply(0.16));
                bp.rect_stroke(badge, 6.0, Stroke::new(1.0_f32, accent.gamma_multiply(0.55)), StrokeKind::Inside);
                let g = match id {
                    0 => super::rail::Glyph::VectorBrush,
                    1 => super::rail::Glyph::Bone,
                    2 => super::rail::Glyph::Gradient,
                    _ => super::rail::Glyph::Decoration,
                };
                super::rail::paint_glyph(bp, badge.shrink(5.0), g, accent);
                ui.add_space(6.0);
                ui.label(egui::RichText::new(title).size(13.5).strong().color(pal::TEXT()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !shortcut.is_empty() {
                        super::widgets::keycap(ui, shortcut);
                    }
                });
            });
            ui.add_space(8.0);
            ui.label(egui::RichText::new(desc).size(11.5).color(pal::TEXT_DIM()));
            if let Some(label) = btn {
                ui.add_space(10.0);
                if super::widgets::primary_button(ui, label).clicked() {
                    clicked = true;
                }
            }
        });
    clicked
}

// ---------------------------------------------------------------------------
// API pública de `OniriApp`
// ---------------------------------------------------------------------------

impl OniriApp {
    pub(crate) fn init_welcome(&mut self) {
        let path = recent_config_path();
        let (recent, show) = load_recent_state(&path);
        self.ui.welcome.recent = recent;
        self.ui.welcome.show_on_startup = show;
        self.ui.welcome.recent_path = Some(path);
        self.ui.welcome.error = None;
        self.ui.welcome.open = show;
    }

    pub(crate) fn open_welcome(&mut self) {
        self.end_interactions();
        let p = self.ui.welcome.recent_path.clone().unwrap_or_else(recent_config_path);
        let (recent, show) = load_recent_state(&p);
        self.ui.welcome.recent = recent;
        self.ui.welcome.show_on_startup = show;
        self.ui.welcome.recent_path = Some(p);
        self.ui.welcome.error = None;
        self.ui.welcome.open = true;
    }

    pub(crate) fn welcome_open(&self) -> bool {
        self.ui.welcome.open
    }

    pub(crate) fn record_recent(&mut self, path: &Path) {
        push_recent(&mut self.ui.welcome.recent, path);
        self.ui.welcome.thumbs.remove(path);
        self.ui.welcome.thumbs.retain(|p, _| self.ui.welcome.recent.iter().any(|r| same_path(r, p)));
        if let Some(cfg) = &self.ui.welcome.recent_path {
            save_recent_state(cfg, &self.ui.welcome.recent, self.ui.welcome.show_on_startup);
        }
    }

    fn ensure_recent_thumb(&mut self, ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
        if let Some(cached) = self.ui.welcome.thumbs.get(path) {
            return cached.clone();
        }
        let handle = load_oniri_preview_image(path).map(|img| {
            ctx.load_texture(format!("welcome_thumb_{}", path.display()), img, egui::TextureOptions::LINEAR)
        });
        self.ui.welcome.thumbs.retain(|p, _| self.ui.welcome.recent.iter().any(|r| same_path(r, p)));
        self.ui.welcome.thumbs.insert(path.to_path_buf(), handle.clone());
        handle
    }

    fn recent_card(ui: &mut egui::Ui, path: &Path, thumb: Option<&egui::TextureHandle>, width: f32) -> (bool, bool) {
        let preview_h = 112.0;
        let total_h = preview_h + 56.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(width, total_h), Sense::click());
        let hovered = resp.hovered();
        let p = ui.painter();
        let accent = pal::ACCENT_LAVENDER();

        p.rect_filled(rect, CornerRadius::same(8), if hovered { pal::BG_HOVER() } else { pal::BG_PANEL() });
        p.rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.0_f32, if hovered { accent } else { pal::BORDER() }),
            StrokeKind::Inside,
        );

        let prev_rect = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 8.0), pos2(rect.right() - 8.0, rect.top() + 8.0 + preview_h));
        if let Some(tex) = thumb {
            p.rect_filled(prev_rect, 6.0, Color32::WHITE);
            p.image(tex.id(), prev_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            p.rect_stroke(prev_rect, 6.0, Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.5)), StrokeKind::Inside);
        } else {
            paint_template_preview(p, prev_rect, PreviewKind::FilmWide, hovered);
        }

        let is_oniri = crate::io::is_oniri_path(path);
        let ext = if is_oniri {
            "oniri".to_string()
        } else {
            path.extension().and_then(|e| e.to_str()).unwrap_or("file").to_lowercase()
        };
        let ext_label = format!(".{ext}");
        let ext_col = if is_oniri { pal::ACCENT_LAVENDER() } else if ext == "clip" { Color32::from_rgb(100, 215, 225) } else { pal::TEXT_DIM() };
        let eg = p.layout_no_wrap(ext_label, FontId::monospace(9.5), ext_col);
        let eb = Rect::from_min_size(pos2(prev_rect.right() - eg.size().x - 14.0, prev_rect.bottom() - 21.0), vec2(eg.size().x + 10.0, 16.0));
        p.rect_filled(eb, 4.0, Color32::from_rgba_unmultiplied(18, 15, 28, 225));
        p.rect_stroke(eb, 4.0, Stroke::new(0.8_f32, ext_col.gamma_multiply(0.55)), StrokeKind::Inside);
        p.galley(eb.center() - eg.size() * 0.5, eg, ext_col);

        // Botón quitar («×» pintado con líneas).
        let x_rect = Rect::from_min_size(pos2(prev_rect.right() - 22.0, prev_rect.top() + 6.0), vec2(16.0, 16.0));
        let x_resp = ui.interact(x_rect, ui.id().with(("rec_rm", path)), Sense::click());
        if hovered || x_resp.hovered() {
            p.rect_filled(x_rect, 4.0, if x_resp.hovered() { pal::DANGER() } else { Color32::from_rgba_unmultiplied(18, 15, 28, 190) });
            let xs = Stroke::new(1.3_f32, Color32::WHITE);
            let xc = x_rect.center();
            p.line_segment([xc + vec2(-3.5, -3.5), xc + vec2(3.5, 3.5)], xs);
            p.line_segment([xc + vec2(3.5, -3.5), xc + vec2(-3.5, 3.5)], xs);
        }
        let rm_clicked = x_resp.on_hover_text("Quitar de recientes").clicked();

        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("Proyecto");
        let dir = path.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str()).unwrap_or("");
        p.with_clip_rect(rect.shrink(10.0)).text(
            pos2(rect.left() + 10.0, prev_rect.bottom() + 16.0),
            Align2::LEFT_CENTER,
            fname,
            FontId::proportional(12.5),
            if hovered { accent } else { pal::TEXT() },
        );
        p.with_clip_rect(rect.shrink(10.0)).text(
            pos2(rect.left() + 10.0, prev_rect.bottom() + 34.0),
            Align2::LEFT_CENTER,
            if dir.is_empty() { path.to_string_lossy().into_owned() } else { dir.to_string() },
            FontId::proportional(10.0),
            pal::TEXT_DIM(),
        );

        let open_clicked = resp.on_hover_text(path.to_string_lossy()).clicked() && !rm_clicked;
        (open_clicked, rm_clicked)
    }

    pub(crate) fn welcome_view(&mut self, ctx: &egui::Context) {
        if !self.ui.welcome.open {
            return;
        }
        let other_modal = self.pen_dialog_open()
            || self.keys_dialog_open()
            || self.new_doc_open()
            || self.subtool_dialog_open()
            || self.workspace_dialog_open()
            || self.recovery_open()
            || self.confirm_open()
            || self.ui.updater.open;
        if !other_modal && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.ui.welcome.open = false;
            return;
        }

        let mut action: Option<WelcomeAction> = None;
        let tab = self.ui.welcome.tab;
        let filter = self.ui.welcome.filter;
        let err_msg = self.ui.welcome.error.clone();
        let has_update = self.ui.updater.has_available_update();
        let update_ver = self.ui.updater.latest.as_ref().map(|r| r.badge_label());
        let mut startup_flag = self.ui.welcome.show_on_startup;
        let recent_snapshot = self.ui.welcome.recent.clone();

        // Pre-carga perezosa de miniaturas `.oniri`.
        let mut thumb_map: HashMap<PathBuf, Option<egui::TextureHandle>> = HashMap::new();
        for p in &recent_snapshot {
            thumb_map.insert(p.clone(), self.ensure_recent_thumb(ctx, p));
        }

        // Barra lateral izquierda de estudio.
        egui::SidePanel::left("welcome_sidebar")
            .resizable(false)
            .exact_width(SIDEBAR_W)
            .frame(
                egui::Frame::new()
                    .fill(pal::BG_PANEL())
                    .inner_margin(egui::Margin::same(16))
                    .stroke(Stroke::new(1.0_f32, pal::BORDER())),
            )
            .show(ctx, |ui| {
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if ui.checkbox(&mut startup_flag, "Mostrar al iniciar").changed() {
                        action = Some(WelcomeAction::ToggleStartup(startup_flag));
                    }
                    ui.add_space(6.0);
                    if has_update {
                        if let Some(v) = &update_ver {
                            let ub = egui::Button::new(egui::RichText::new(format!("Actualización {v}")).size(11.5).color(pal::HIGHLIGHT()))
                                .fill(pal::HIGHLIGHT().gamma_multiply(0.14))
                                .stroke(Stroke::new(1.0_f32, pal::HIGHLIGHT().gamma_multiply(0.5)))
                                .corner_radius(6.0)
                                .min_size(vec2(ui.available_width(), 28.0));
                            if ui.add(ub).clicked() {
                                action = Some(WelcomeAction::OpenUpdater);
                            }
                            ui.add_space(6.0);
                        }
                    }
                    let back_btn = egui::Button::new(egui::RichText::new("Ir al lienzo actual").size(12.0).color(pal::TEXT()))
                        .fill(pal::BG_INPUT())
                        .corner_radius(6.0)
                        .min_size(vec2(ui.available_width(), 30.0));
                    if ui.add(back_btn).clicked() {
                        action = Some(WelcomeAction::GoToCanvas);
                    }
                    ui.add_space(6.0);
                    // Resumen compacto de versión y espacio activo.
                    super::widgets::card_frame(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            super::widgets::status_dot_pill(ui, &crate::updater::display_version(), pal::ACCENT_LAVENDER(), false);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(egui::RichText::new(&self.ui.panels.ws.active).size(10.0).color(pal::TEXT_DIM()));
                            });
                        });
                    });
                    ui.add_space(4.0);
                    ui.separator();

                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        // Marca
                        ui.horizontal(|ui| {
                            let (lr, _) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
                            theme::paint_logo_badge(ui.painter(), lr);
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.label(egui::RichText::new("Oniri Studio").size(17.0).strong().color(pal::TEXT()));
                                ui.label(egui::RichText::new(format!("{} · Nativo", crate::updater::display_version())).size(10.5).color(pal::TEXT_DIM()));
                            });
                        });
                        ui.add_space(16.0);

                        // Acciones principales
                        let accent = pal::ACCENT_LAVENDER();
                        let new_btn = egui::Button::new(egui::RichText::new("+  Nuevo proyecto…").size(12.5).strong().color(Color32::from_rgb(20, 16, 30)))
                            .fill(accent)
                            .corner_radius(6.0)
                            .min_size(vec2(ui.available_width(), 34.0));
                        if ui.add(new_btn).clicked() {
                            action = Some(WelcomeAction::Dialog(DocKind::Animation));
                        }
                        ui.add_space(6.0);
                        let open_btn = egui::Button::new(egui::RichText::new("Abrir archivo…").size(12.5).color(pal::TEXT()))
                            .fill(pal::BG_INPUT())
                            .stroke(Stroke::new(1.0_f32, pal::BORDER()))
                            .corner_radius(6.0)
                            .min_size(vec2(ui.available_width(), 32.0));
                        if ui.add(open_btn).clicked() {
                            action = Some(WelcomeAction::OpenPick);
                        }
                        ui.add_space(18.0);

                        // Navegación
                        let nav_items = [
                            (WelcomeTab::Home, "Inicio"),
                            (WelcomeTab::Templates, "Plantillas"),
                            (WelcomeTab::Recent, "Recientes"),
                            (WelcomeTab::WhatsNew, "Novedades"),
                        ];
                        for (t, label) in nav_items {
                            let is_active = tab == t;
                            let (nr, nresp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                            let p = ui.painter();
                            if is_active {
                                p.rect_filled(nr, 6.0, pal::ACTIVE_FILL());
                                p.rect_filled(Rect::from_min_size(pos2(nr.left(), nr.top() + 7.0), vec2(3.0, nr.height() - 14.0)), 1.5, accent);
                            } else if nresp.hovered() {
                                p.rect_filled(nr, 6.0, pal::BG_HOVER());
                            }
                            let fg = if is_active || nresp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
                            paint_nav_icon(p, Rect::from_center_size(pos2(nr.left() + 18.0, nr.center().y), Vec2::splat(16.0)), t, if is_active { accent } else { fg });
                            p.text(pos2(nr.left() + 34.0, nr.center().y), Align2::LEFT_CENTER, label, FontId::proportional(12.5), fg);
                            if nresp.clicked() {
                                action = Some(WelcomeAction::SetTab(t));
                            }
                            ui.add_space(3.0);
                        }
                    });
                });
            });

        // Área principal fluida con rejillas calculadas por filas (nunca recorta tarjetas).
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(pal::BG_DEEP()).inner_margin(egui::Margin::symmetric(28, 22)))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().id_salt("welcome_main_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    let avail = ui.available_width().max(320.0);

                    if let Some(err) = &err_msg {
                        egui::Frame::new()
                            .fill(pal::DANGER().gamma_multiply(0.16))
                            .stroke(Stroke::new(1.0_f32, pal::DANGER()))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.label(egui::RichText::new(err).color(pal::DANGER()).size(11.5));
                            });
                        ui.add_space(12.0);
                    }

                    let templates = build_templates();

                    match tab {
                        WelcomeTab::Home => {
                            let (c_anim, c_illus) = paint_hero_banner(ui, avail);
                            if c_anim {
                                action = Some(WelcomeAction::Quick(quick_animation_spec(1920.0, 1080.0, 24, 48), "Animacion_FHD"));
                            } else if c_illus {
                                action = Some(WelcomeAction::Quick(quick_illustration_spec(2048.0, 2048.0), "Ilustracion"));
                            }

                            ui.add_space(20.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Inicio rápido").size(15.0).strong().color(pal::TEXT()));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.small_button("Ver todas las plantillas →").clicked() {
                                        action = Some(WelcomeAction::SetTab(WelcomeTab::Templates));
                                    }
                                });
                            });
                            ui.add_space(8.0);

                            // 4 tarjetas equilibradas (4×1 o 2×2; sin tarjetas huérfanas).
                            let cols = if avail >= 860.0 { 4 } else if avail >= 480.0 { 2 } else { 1 };
                            let card_w = ((avail - CARD_GAP * (cols - 1) as f32) / cols as f32).floor().max(150.0);
                            for row in templates[..4].chunks(cols) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = CARD_GAP;
                                    for item in row {
                                        let (clk, cfg) = template_card(ui, item, card_w);
                                        if clk {
                                            if let Some(sp) = item.spec.clone() {
                                                action = Some(WelcomeAction::Quick(sp, item.stem));
                                            } else {
                                                action = Some(WelcomeAction::Dialog(item.kind));
                                            }
                                        } else if cfg {
                                            action = Some(WelcomeAction::Dialog(item.kind));
                                        }
                                    }
                                });
                                ui.add_space(CARD_GAP);
                            }

                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Proyectos recientes").size(15.0).strong().color(pal::TEXT()));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if !recent_snapshot.is_empty() && ui.small_button("Ver todos →").clicked() {
                                        action = Some(WelcomeAction::SetTab(WelcomeTab::Recent));
                                    }
                                });
                            });
                            ui.add_space(8.0);
                            if recent_snapshot.is_empty() {
                                let (op, an) = empty_recent_state(ui, avail);
                                if op {
                                    action = Some(WelcomeAction::OpenPick);
                                } else if an {
                                    action = Some(WelcomeAction::Quick(quick_animation_spec(1920.0, 1080.0, 24, 48), "Animacion_FHD"));
                                }
                            } else {
                                let rcols = if avail >= 900.0 { 4 } else if avail >= 560.0 { 2 } else { 1 };
                                let rcard_w = ((avail - CARD_GAP * (rcols - 1) as f32) / rcols as f32).floor().max(160.0);
                                let show_n = recent_snapshot.len().min(rcols);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = CARD_GAP;
                                    for (idx, p) in recent_snapshot[..show_n].iter().enumerate() {
                                        let th = thumb_map.get(p).and_then(|o| o.as_ref());
                                        let (op, rm) = Self::recent_card(ui, p, th, rcard_w);
                                        if op {
                                            action = Some(WelcomeAction::OpenPath(p.clone()));
                                        } else if rm {
                                            action = Some(WelcomeAction::RemoveRecent(idx));
                                        }
                                    }
                                });
                            }
                        }
                        WelcomeTab::Templates => {
                            ui.label(egui::RichText::new("Plantillas de proyecto").size(20.0).strong().color(pal::TEXT()));
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new("Elige un formato optimizado. Puedes combinar pinceles normales y vectoriales dentro de cualquier proyecto.").size(12.0).color(pal::TEXT_DIM()));
                            ui.add_space(12.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                                for (f, label) in TemplateFilter::ALL {
                                    if ui.selectable_label(filter == f, label).clicked() {
                                        self.ui.welcome.filter = f;
                                    }
                                }
                            });
                            ui.add_space(12.0);
                            let filtered: Vec<&TemplateItem> = templates
                                .iter()
                                .filter(|t| filter == TemplateFilter::All || t.category == filter)
                                .collect();
                            let cols = if avail >= 860.0 { 4 } else if avail >= 520.0 { 2 } else { 1 };
                            let card_w = ((avail - CARD_GAP * (cols - 1) as f32) / cols as f32).floor().max(150.0);
                            for row in filtered.chunks(cols) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = CARD_GAP;
                                    for item in row {
                                        let (clk, cfg) = template_card(ui, item, card_w);
                                        if clk {
                                            if let Some(sp) = item.spec.clone() {
                                                action = Some(WelcomeAction::Quick(sp, item.stem));
                                            } else {
                                                action = Some(WelcomeAction::Dialog(item.kind));
                                            }
                                        } else if cfg {
                                            action = Some(WelcomeAction::Dialog(item.kind));
                                        }
                                    }
                                });
                                ui.add_space(CARD_GAP);
                            }
                        }
                        WelcomeTab::Recent => {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Proyectos recientes").size(20.0).strong().color(pal::TEXT()));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if !recent_snapshot.is_empty() && ui.button("Limpiar lista").clicked() {
                                        action = Some(WelcomeAction::ClearRecent);
                                    }
                                    ui.add(egui::TextEdit::singleline(&mut self.ui.welcome.search).hint_text("Filtrar por nombre…").desired_width(200.0));
                                });
                            });
                            ui.add_space(12.0);
                            let q = self.ui.welcome.search.to_lowercase();
                            let visible: Vec<(usize, &PathBuf)> = recent_snapshot
                                .iter()
                                .enumerate()
                                .filter(|(_, p)| q.is_empty() || p.to_string_lossy().to_lowercase().contains(&q))
                                .collect();
                            if visible.is_empty() {
                                let (op, an) = empty_recent_state(ui, avail);
                                if op {
                                    action = Some(WelcomeAction::OpenPick);
                                } else if an {
                                    action = Some(WelcomeAction::Quick(quick_animation_spec(1920.0, 1080.0, 24, 48), "Animacion_FHD"));
                                }
                            } else {
                                let cols = if avail >= 900.0 { 4 } else if avail >= 560.0 { 2 } else { 1 };
                                let card_w = ((avail - CARD_GAP * (cols - 1) as f32) / cols as f32).floor().max(160.0);
                                for row in visible.chunks(cols) {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = CARD_GAP;
                                        for &(idx, p) in row {
                                            let th = thumb_map.get(p).and_then(|o| o.as_ref());
                                            let (op, rm) = Self::recent_card(ui, p, th, card_w);
                                            if op {
                                                action = Some(WelcomeAction::OpenPath(p.clone()));
                                            } else if rm {
                                                action = Some(WelcomeAction::RemoveRecent(idx));
                                            }
                                        }
                                    });
                                    ui.add_space(CARD_GAP);
                                }
                            }
                        }
                        WelcomeTab::WhatsNew => {
                            ui.label(egui::RichText::new("Capacidades del estudio").size(20.0).strong().color(pal::TEXT()));
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new("Todo está listo sin configurar archivos especiales: elige tu herramienta y empieza a dibujar.").size(12.0).color(pal::TEXT_DIM()));
                            ui.add_space(14.0);
                            let cols = if avail >= 640.0 { 2 } else { 1 };
                            let card_w = ((avail - CARD_GAP * (cols - 1) as f32) / cols as f32).floor().max(220.0);
                            let cards: [(&str, &str, &str, Option<&str>, u8); 4] = [
                                (
                                    "Pincel normal vs Pincel vectorial",
                                    "B / P / Shift+P · Shift+B",
                                    "El lápiz está agrupado aparte de la pluma y el pincel. Usa «Pincel vectorial» para trazos editables con el borrador hasta la intersección; los puntos solo aparecen al tomar «Corrección vectorial» (Y).",
                                    Some("Ir al lienzo"),
                                    0,
                                ),
                                (
                                    "Huesos 2D e Interpolación",
                                    "K · F8",
                                    "Rigging cut-out y deformación de curvas vectoriales con cinemática inversa (IK) de 2 huesos, cámara 2D y editor de curvas clásico/Bézier.",
                                    None,
                                    1,
                                ),
                                (
                                    "Asistente de sombreado CSP",
                                    "Capa › Sombreado",
                                    "Genera sombras cel o suaves en modo Multiplicar recortadas a la base y separa automáticamente la línea de sombra del color plano.",
                                    Some("Abrir asistente"),
                                    2,
                                ),
                                (
                                    "Puente IA (MCP)",
                                    "Ventana › MCP",
                                    "Conecta Claude u otro cliente MCP por tubería local segura para ver el lienzo, colorear regiones, calcar guías y ayudar con intermedios.",
                                    Some("Configurar Puente IA"),
                                    3,
                                ),
                            ];
                            for row in cards.chunks(cols) {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = CARD_GAP;
                                    for &(t, sc, desc, btn, id) in row {
                                        if spotlight_card(ui, t, sc, desc, btn, card_w, id) {
                                            action = match id {
                                                0 => Some(WelcomeAction::GoToCanvas),
                                                2 => Some(WelcomeAction::OpenShading),
                                                3 => Some(WelcomeAction::OpenMcp),
                                                _ => None,
                                            };
                                        }
                                    }
                                });
                                ui.add_space(CARD_GAP);
                            }
                        }
                    }
                    ui.add_space(20.0);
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
                        let p = self.ui.welcome.recent.remove(idx);
                        self.ui.welcome.thumbs.remove(&p);
                        if let Some(cfg) = &self.ui.welcome.recent_path {
                            save_recent_state(cfg, &self.ui.welcome.recent, self.ui.welcome.show_on_startup);
                        }
                    }
                }
                WelcomeAction::ClearRecent => {
                    self.ui.welcome.recent.clear();
                    self.ui.welcome.thumbs.clear();
                    if let Some(cfg) = &self.ui.welcome.recent_path {
                        save_recent_state(cfg, &self.ui.welcome.recent, self.ui.welcome.show_on_startup);
                    }
                }
                WelcomeAction::GoToCanvas => {
                    self.ui.welcome.open = false;
                    self.ui.welcome.thumbs.clear();
                }
                WelcomeAction::OpenShading => {
                    self.ui.welcome.open = false;
                    self.ui.welcome.thumbs.clear();
                    self.ui.shading.open = true;
                }
                WelcomeAction::OpenMcp => {
                    self.ui.mcp.open = true;
                }
                WelcomeAction::OpenUpdater => {
                    self.ui.updater.open = true;
                }
                WelcomeAction::SetTab(t) => {
                    self.ui.welcome.tab = t;
                }
                WelcomeAction::ToggleStartup(flag) => {
                    self.ui.welcome.show_on_startup = flag;
                    if let Some(cfg) = &self.ui.welcome.recent_path {
                        save_recent_state(cfg, &self.ui.welcome.recent, self.ui.welcome.show_on_startup);
                    }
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
        assert!(list[0].to_string_lossy().ends_with("anim_14.oniri"));
        push_recent(&mut list, &PathBuf::from("C:\\proj\\anim_10.oniri"));
        assert_eq!(list.len(), MAX_RECENT);
        assert!(list[0].to_string_lossy().ends_with("anim_10.oniri"));
    }

    #[test]
    fn recent_roundtrip_and_corrupt_file() {
        let dir = std::env::temp_dir().join(format!("oniri_welcome_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("recent.json");
        let entries = vec![PathBuf::from("C:\\a.oniri"), PathBuf::from("C:\\b.clip")];
        save_recent_state(&p, &entries, false);
        let (loaded, show) = load_recent_state(&p);
        assert_eq!(loaded, entries);
        assert!(!show);
        std::fs::write(&p, "{corrupt json").unwrap();
        assert!(load_recent(&p).is_empty());
        assert!(load_recent_state(&p).1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quick_animation_creates_animated_doc_and_closes_welcome() {
        let mut app = OniriApp::new(None, Appearance::default());
        app.ui.welcome.open = true;
        let spec = quick_animation_spec(1280.0, 720.0, 12, 24);
        app.create_quick_doc(spec, "TestAnim").unwrap();
        assert!(!app.welcome_open());
        assert_eq!((app.doc.width, app.doc.height, app.fps), (1536, 864, 12));
        assert!(app.doc.layers.iter().any(|l| l.animated));
    }

    #[test]
    fn welcome_open_blocks_canvas_via_modal_open() {
        let mut app = OniriApp::new(None, Appearance::default());
        app.ui.welcome.open = true;
        assert!(app.modal_open());
        app.ui.welcome.open = false;
        assert!(!app.modal_open());
    }

    #[test]
    fn extract_oniri_preview_loads_real_thumbnail() {
        let dir = std::env::temp_dir().join(format!("oniri_wthumb_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("sample.oniri");
        let doc = crate::document::Document::new(64, 64);
        crate::io::save_project(&p, &doc, 24, crate::document::FrameRange::new(1, 12)).unwrap();
        let img = load_oniri_preview_image(&p).unwrap();
        assert!(img.width() > 0 && img.height() > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn welcome_renders_all_tabs_at_multiple_widths_without_panic() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, Appearance::default());
        app.ui.welcome.open = true;
        for (w, h) in [(1280.0, 720.0), (1920.0, 1080.0)] {
            for tab in [WelcomeTab::Home, WelcomeTab::Templates, WelcomeTab::Recent, WelcomeTab::WhatsNew] {
                app.ui.welcome.tab = tab;
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))),
                    ..Default::default()
                };
                let _ = ctx.run(input, |c| app.welcome_view(c));
            }
        }
    }
}
