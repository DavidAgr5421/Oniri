//! Editor de apariencia (Ctrl+,): temas, colores, tipografía y disposición.
//! Los cambios se aplican en vivo y se guardan solos tras una breve pausa.
use super::prelude::*;
use crate::appearance::{self, from_hex, to_hex, Appearance, Colors, TokenGroup};
use egui::color_picker::{color_edit_button_srgba, Alpha};
use egui::{vec2, Color32, Rect, Sense, Stroke, StrokeKind};
use std::time::{Duration, Instant};

const PERSONALIZADO: &str = "Personalizado";
const AUTOSAVE: Duration = Duration::from_millis(800);

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum AppearanceTab {
    #[default]
    Theme,
    Colors,
    Typography,
    Layout,
}

#[derive(Default)]
pub(crate) struct AppearanceUi {
    pub open: bool,
    pub tab: AppearanceTab,
    /// Instante del último cambio aún sin guardar (autoguardado).
    pub last_change: Option<Instant>,
    /// Filtro de la lista avanzada de tokens.
    pub search: String,
}

/// Dimensión de panel redimensionable que se persiste en `Layout`.
#[derive(Clone, Copy)]
pub(crate) enum PanelDim {
    LeftDock,
    Layers,
    Timeline,
}

impl OniriApp {
    /// Guarda el tamaño real de un panel (por si el usuario lo arrastró), sin tocar `generation`.
    pub(crate) fn sync_panel_size(&mut self, dim: PanelDim, actual: f32) {
        let l = &mut self.appearance.layout;
        let slot = match dim {
            PanelDim::LeftDock => &mut l.left_dock_width,
            PanelDim::Layers => &mut l.right_panel_width,
            PanelDim::Timeline => &mut l.timeline_height,
        };
        if (*slot - actual).abs() > 0.5 {
            *slot = actual;
            self.appearance_touch();
        }
    }

    /// Marca la apariencia como modificada (se guardará en breve).
    pub(crate) fn appearance_touch(&mut self) {
        self.ui.appearance.last_change = Some(Instant::now());
    }

    /// Escala de las barras fijas según densidad y tamaño de fuente.
    pub(crate) fn bar_scale(&self) -> f32 {
        let l = &self.appearance.layout;
        l.density.clamp(0.8, 1.4) * (self.appearance.fonts.body_size / 13.0).max(1.0)
    }

    pub(crate) fn appearance_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Comma)) {
            self.ui.appearance.open = !self.ui.appearance.open;
        }
    }

    /// Autoguardado diferido; se llama cada fotograma.
    pub(crate) fn appearance_autosave(&mut self, ctx: &egui::Context) {
        if let Some(t) = self.ui.appearance.last_change {
            let el = t.elapsed();
            if el >= AUTOSAVE {
                self.ui.appearance.last_change = None;
                if let Err(e) = self.appearance.save() {
                    self.status_msg = format!("No se pudo guardar la apariencia: {e}");
                }
            } else {
                ctx.request_repaint_after(AUTOSAVE - el + Duration::from_millis(20));
            }
        }
    }

    pub(crate) fn appearance_window(&mut self, ctx: &egui::Context) {
        self.appearance_autosave(ctx);
        if !self.ui.appearance.open {
            return;
        }
        let before = self.appearance.clone();
        let mut open = true;
        let mut close = false;
        egui::Window::new("Apariencia")
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_size(vec2(560.0, 520.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (tab, label) in [
                        (AppearanceTab::Theme, "Tema"),
                        (AppearanceTab::Colors, "Colores"),
                        (AppearanceTab::Typography, "Tipografía"),
                        (AppearanceTab::Layout, "Disposición"),
                    ] {
                        if ui.selectable_label(self.ui.appearance.tab == tab, label).clicked() {
                            self.ui.appearance.tab = tab;
                        }
                    }
                });
                ui.separator();
                egui::TopBottomPanel::bottom("appearance_footer").show_inside(ui, |ui| {
                    ui.add_space(4.0);
                    close = self.appearance_footer(ui);
                });
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match self.ui.appearance.tab {
                    AppearanceTab::Theme => self.tab_theme(ui),
                    AppearanceTab::Colors => self.tab_colors(ui),
                    AppearanceTab::Typography => self.tab_typography(ui),
                    AppearanceTab::Layout => self.tab_layout(ui),
                });
            });
        if self.appearance != before {
            self.appearance.sanitize();
            if let Err(e) = theme::apply(ctx, &self.appearance) {
                self.status_msg = e;
            }
            self.appearance_touch();
        }
        if !open || close {
            self.ui.appearance.open = false;
            if self.ui.appearance.last_change.take().is_some() {
                if let Err(e) = self.appearance.save() {
                    self.status_msg = format!("No se pudo guardar la apariencia: {e}");
                }
            }
        }
    }

    /// Pie de la ventana; devuelve `true` si se pidió cerrar.
    fn appearance_footer(&mut self, ui: &mut egui::Ui) -> bool {
        let mut close = false;
        ui.horizontal(|ui| {
            if ui.button("Restablecer todo").clicked() {
                let gen = self.appearance.layout.generation.wrapping_add(1);
                self.appearance = Appearance::default();
                self.appearance.layout.generation = gen;
            }
            if ui.button("Importar tema…").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Tema de Oniri", &["oniritheme", "json"]).pick_file() {
                    match Appearance::load_from(&path) {
                        Ok(mut a) => {
                            a.layout.generation = self.appearance.layout.generation.wrapping_add(1);
                            self.appearance = a;
                            self.status_msg = "Tema importado".into();
                        }
                        Err(e) => self.status_msg = format!("No se pudo importar el tema: {e}"),
                    }
                }
            }
            if ui.button("Exportar tema…").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Tema de Oniri", &["oniritheme", "json"])
                    .set_file_name(format!("{}.oniritheme", self.appearance.name))
                    .save_file()
                {
                    self.status_msg = match self.appearance.save_to(&path) {
                        Ok(()) => "Tema exportado".into(),
                        Err(e) => format!("No se pudo exportar el tema: {e}"),
                    };
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Cerrar").clicked() {
                    close = true;
                }
            });
        });
        close
    }

    // ---------------------------------------------------------------- Tema

    fn tab_theme(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Temas predefinidos").color(pal::TEXT_DIM()));
        ui.add_space(4.0);
        let mut chosen = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for p in appearance::presets() {
                let colors = if p.name == "Índigo" { appearance::INDIGO } else { Colors::derive(p.seeds) };
                let active = self.appearance.name == p.name;
                let (rect, resp) = ui.allocate_exact_size(vec2(120.0, 84.0), Sense::click());
                let painter = ui.painter();
                let r = egui::CornerRadius::same(8);
                painter.rect_filled(rect, r, colors.bg_deep);
                let bar = Rect::from_min_size(rect.min, vec2(rect.width(), 22.0));
                painter.rect_filled(bar, egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, colors.bg_panel);
                let logo = Rect::from_min_size(rect.min + vec2(6.0, 3.0), vec2(16.0, 16.0));
                theme::paint_onigiri_with(painter, logo, p.seeds.accent, 0.8);
                for (i, c) in [p.seeds.accent, p.seeds.secondary, p.seeds.text].into_iter().enumerate() {
                    painter.circle_filled(rect.left_top() + vec2(14.0 + i as f32 * 18.0, 40.0), 6.0, c);
                }
                painter.text(
                    rect.left_bottom() + vec2(8.0, -8.0),
                    egui::Align2::LEFT_BOTTOM,
                    p.name,
                    egui::FontId::proportional(12.0),
                    colors.text,
                );
                let stroke = if active {
                    Stroke::new(2.0_f32, pal::ACTIVE_BORDER())
                } else if resp.hovered() {
                    Stroke::new(1.0_f32, pal::TEXT_DIM())
                } else {
                    Stroke::new(1.0_f32, pal::BORDER())
                };
                painter.rect_stroke(rect, r, stroke, StrokeKind::Inside);
                if resp.clicked() {
                    chosen = Some(p);
                }
            }
        });
        if let Some(p) = chosen {
            self.appearance.apply_preset(&p);
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new(format!("Tema actual: {}", self.appearance.name)).color(pal::TEXT_DIM()));
    }

    // ------------------------------------------------------------- Colores

    fn tab_colors(&mut self, ui: &mut egui::Ui) {
        ui.heading("Colores básicos");
        ui.label(egui::RichText::new("El resto de colores se calcula a partir de estos.").small().color(pal::TEXT_DIM()));
        let seeds_before = self.appearance.seeds;
        egui::Grid::new("seeds_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            let s = &mut self.appearance.seeds;
            for (label, c) in [
                ("Fondo", &mut s.background),
                ("Acento", &mut s.accent),
                ("Texto", &mut s.text),
                ("Secundario", &mut s.secondary),
            ] {
                ui.label(label);
                color_edit_button_srgba(ui, c, Alpha::Opaque);
                ui.end_row();
            }
        });
        if self.appearance.seeds != seeds_before {
            self.appearance.colors = Colors::derive(self.appearance.seeds);
            self.appearance.name = PERSONALIZADO.into();
        }

        ui.add_space(10.0);
        ui.heading("Todos los colores (avanzado)");
        ui.horizontal(|ui| {
            ui.label("Buscar:");
            ui.add(egui::TextEdit::singleline(&mut self.ui.appearance.search).desired_width(180.0));
        });
        let filter = self.ui.appearance.search.trim().to_lowercase();
        let colors_before = self.appearance.colors;
        let mut tokens = self.appearance.colors.tokens_mut();
        for group in TokenGroup::ALL {
            let rows: Vec<usize> = tokens
                .iter()
                .enumerate()
                .filter(|(_, (label, g, _))| *g == group && (filter.is_empty() || label.to_lowercase().contains(&filter)))
                .map(|(i, _)| i)
                .collect();
            if rows.is_empty() {
                continue;
            }
            let mut header = egui::CollapsingHeader::new(group.label()).id_salt(("tok_group", group.label()));
            if !filter.is_empty() {
                header = header.open(Some(true));
            }
            header.show(ui, |ui| {
                egui::Grid::new(("tok_grid", group.label())).num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
                    for i in rows {
                        let (label, _, c) = &mut tokens[i];
                        ui.label(*label);
                        color_edit_button_srgba(ui, c, Alpha::OnlyBlend);
                        hex_field(ui, label, c);
                        ui.end_row();
                    }
                });
            });
        }
        drop(tokens);
        if self.appearance.colors != colors_before {
            self.appearance.name = PERSONALIZADO.into();
        }
    }

    // ----------------------------------------------------------- Tipografía

    fn tab_typography(&mut self, ui: &mut egui::Ui) {
        let f = &mut self.appearance.fonts;
        font_picker(ui, "Fuente de interfaz", &mut f.ui_font);
        ui.add_space(6.0);
        font_picker(ui, "Fuente monoespaciada", &mut f.mono_font);
        ui.add_space(10.0);
        ui.heading("Tamaños");
        egui::Grid::new("font_sizes").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Escala de la interfaz");
            ui.add(egui::Slider::new(&mut f.ui_scale, 0.6..=2.5).step_by(0.05).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
            ui.end_row();
            ui.label("Texto");
            ui.add(egui::Slider::new(&mut f.body_size, 8.0..=28.0).step_by(0.5));
            ui.end_row();
            ui.label("Pequeño");
            ui.add(egui::Slider::new(&mut f.small_size, 7.0..=24.0).step_by(0.5));
            ui.end_row();
            ui.label("Títulos");
            ui.add(egui::Slider::new(&mut f.heading_size, 9.0..=36.0).step_by(0.5));
            ui.end_row();
            ui.label("Monoespaciado");
            ui.add(egui::Slider::new(&mut f.mono_size, 8.0..=28.0).step_by(0.5));
            ui.end_row();
        });
        ui.add_space(10.0);
        ui.heading("Vista previa");
        ui.label(egui::RichText::new("Título de ejemplo").text_style(egui::TextStyle::Heading));
        ui.label(egui::RichText::new("Texto normal de la interfaz").text_style(egui::TextStyle::Body));
        ui.label(egui::RichText::new("Texto pequeño y secundario").text_style(egui::TextStyle::Small).color(pal::TEXT_DIM()));
        ui.label(egui::RichText::new("monoespaciado 0123456789").text_style(egui::TextStyle::Monospace));
    }

    // ----------------------------------------------------------- Disposición

    fn tab_layout(&mut self, ui: &mut egui::Ui) {
        let l = &mut self.appearance.layout;
        ui.heading("Estilo");
        ui.horizontal(|ui| {
            ui.label("Densidad");
            ui.add(egui::Slider::new(&mut l.density, 0.5..=2.0).step_by(0.05));
            for (label, v) in [("Compacta", 0.75), ("Normal", 1.0), ("Amplia", 1.35)] {
                if ui.button(label).clicked() {
                    l.density = v;
                }
            }
        });
        egui::Grid::new("layout_style").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Radio de esquinas");
            ui.add(egui::Slider::new(&mut l.corner_radius, 0..=20));
            ui.end_row();
            ui.label("Radio de ventanas");
            ui.add(egui::Slider::new(&mut l.window_radius, 0..=28));
            ui.end_row();
            ui.label("Grosor de bordes");
            ui.add(egui::Slider::new(&mut l.border_width, 0.0..=3.0).step_by(0.1));
            ui.end_row();
        });
        ui.checkbox(&mut l.shadows, "Sombras");

        ui.add_space(10.0);
        ui.heading("Paneles");
        ui.checkbox(&mut l.show_command_bar, "Barra de comandos");
        ui.checkbox(&mut l.show_status_bar, "Barra de estado");
        ui.checkbox(&mut l.show_left_dock, "Panel izquierdo (herramientas / color)");
        ui.checkbox(&mut l.show_layers, "Panel de capas");
        ui.checkbox(&mut l.show_timeline, "Línea de tiempo");
        ui.checkbox(&mut l.show_watermark, "Marca de agua en el lienzo");
        ui.checkbox(&mut l.custom_title_bar, "Barra de título integrada (sin barra de Windows)");
        ui.add_space(4.0);
        ui.checkbox(&mut l.swap_side_panels, "Intercambiar paneles laterales");
        ui.checkbox(&mut l.rail_on_right, "Riel de herramientas a la derecha");

        ui.add_space(10.0);
        ui.heading("Tamaños");
        let mut resized = false;
        egui::Grid::new("layout_sizes").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Ancho panel izquierdo");
            resized |= ui.add(egui::Slider::new(&mut l.left_dock_width, 160.0..=600.0).suffix(" px")).changed();
            ui.end_row();
            ui.label("Ancho panel de capas");
            resized |= ui.add(egui::Slider::new(&mut l.right_panel_width, 160.0..=600.0).suffix(" px")).changed();
            ui.end_row();
            ui.label("Alto línea de tiempo");
            resized |= ui.add(egui::Slider::new(&mut l.timeline_height, 90.0..=600.0).suffix(" px")).changed();
            ui.end_row();
        });
        if resized {
            l.generation = l.generation.wrapping_add(1);
        }
    }
}

/// Campo de texto con el color en hexadecimal; se confirma al perder el foco / Enter.
fn hex_field(ui: &mut egui::Ui, label: &str, c: &mut Color32) {
    let id = egui::Id::new(("hex_token", label));
    let mut txt = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| to_hex(*c));
    let r = ui.add(egui::TextEdit::singleline(&mut txt).desired_width(84.0).font(egui::TextStyle::Monospace));
    if r.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, txt.clone()));
    }
    if r.lost_focus() {
        if let Some(n) = from_hex(&txt) {
            *c = n;
        }
        ui.data_mut(|d| d.remove::<String>(id));
    }
}

/// Selector de archivo de fuente: nombre actual + "Elegir…" / "Integrada".
fn font_picker(ui: &mut egui::Ui, title: &str, font: &mut Option<std::path::PathBuf>) {
    ui.label(egui::RichText::new(title).strong());
    ui.horizontal(|ui| {
        let name = font
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Integrada".into());
        ui.label(egui::RichText::new(name).color(pal::TEXT_DIM()));
        if ui.button("Elegir…").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("Fuentes", &["ttf", "otf"]).pick_file() {
                *font = Some(p);
            }
        }
        if ui.add_enabled(font.is_some(), egui::Button::new("Integrada")).clicked() {
            *font = None;
        }
    });
}
