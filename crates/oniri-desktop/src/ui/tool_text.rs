//! Herramienta Texto (T): capas de texto editables. El motor (composición, rasterizado,
//! historial) vive en `document/text.rs`; aquí solo la interacción.
//!
//! Flujo: clic en el lienzo → se abre una sesión de edición (capa nueva o la de texto bajo el
//! cursor). Cada cambio re-renderiza la capa en vivo (sin historial). Esc, clic fuera o cambiar de
//! herramienta confirman: se registra UN paso de historial (alta de capa o `TextSwap`).
use super::rail::{Glyph, ToolIcon};
use super::subtool_cfg::{subtool_list, subtool_row_icon};
use super::widgets;
use super::prelude::*;
use crate::document::{TextAlign, TextData};
use crate::tiles::TiledSurface;
use egui::{Color32, Pos2, Stroke};

/// Sesión de edición abierta.
struct Edit {
    /// Capa que se está editando (`None` = aún no existe: se crea al escribir el primer carácter).
    layer_id: Option<u32>,
    /// La capa se creó en esta sesión (todavía sin historial).
    created: bool,
    td: TextData,
    /// Estado previo de una capa existente, para deshacer.
    before: Option<(TextData, Option<TiledSurface>)>,
    focus: bool,
}

pub(crate) struct TextUi {
    /// Estilo con el que nacen los textos nuevos (y que muestra el panel sin sesión).
    cur: TextData,
    edit: Option<Edit>,
    /// El usuario eligió un color propio (si no, los textos nuevos usan el color de dibujo).
    own_color: bool,
    filter: String,
}

impl TextUi {
    /// Al cambiar de documento (se conservan las preferencias).
    pub(super) fn reset_document(&mut self) {
        self.edit = None;
    }
}

impl Default for TextUi {
    fn default() -> Self {
        Self { cur: TextData::default(), edit: None, own_color: false, filter: String::new() }
    }
}

fn c32(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

fn from_c32(c: Color32) -> [u8; 4] {
    c.to_srgba_unmultiplied()
}

/// Botón cuadrado de estilo (negrita / cursiva) con la letra como icono.
fn style_toggle(ui: &mut egui::Ui, on: &mut bool, letter: egui::RichText, tip: &str) {
    let (fill, border, fg) =
        if *on { (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER(), pal::TEXT()) } else { (pal::BG_WIDGET(), pal::BORDER(), pal::TEXT_DIM()) };
    let b = egui::Button::new(letter.size(12.0).color(fg)).fill(fill).stroke(Stroke::new(1.0_f32, border)).corner_radius(widgets::RADIUS);
    if ui.add_sized(egui::vec2(28.0, widgets::CTRL_H), b).on_hover_text(tip).clicked() {
        *on = !*on;
    }
}

impl OniriApp {
    /// Datos de texto vigentes: la sesión abierta o el estilo por defecto.
    fn text_current(&self) -> TextData {
        self.ui.text.edit.as_ref().map_or_else(|| self.ui.text.cur.clone(), |e| e.td.clone())
    }

    fn text_begin_new(&mut self, p: egui::Pos2) {
        let mut td = self.ui.text.cur.clone();
        td.text.clear();
        td.x = p.x;
        td.y = p.y;
        if !self.ui.text.own_color {
            let c = self.brush_color;
            td.color = [(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8, 255];
        }
        self.ui.text.edit = Some(Edit { layer_id: None, created: false, td, before: None, focus: true });
    }

    fn text_begin_existing(&mut self, idx: usize) {
        let Some(l) = self.doc.layers.get(idx) else { return };
        if l.locked {
            self.status_msg = "La capa está bloqueada".into();
            return;
        }
        let id = l.id;
        let Some((t, s)) = self.doc.text_snapshot(id) else { return };
        self.doc.active = idx;
        self.ui.text.cur = TextData { text: String::new(), x: 0.0, y: 0.0, ..t.clone() };
        self.ui.text.edit = Some(Edit { layer_id: Some(id), created: false, td: t.clone(), before: Some((t, s)), focus: true });
    }

    /// Vuelca la sesión a la capa (crea, actualiza o elimina la capa recién creada si se vació).
    fn text_sync(&mut self) {
        let Some(e) = self.ui.text.edit.as_mut() else { return };
        match (e.layer_id, e.td.text.is_empty()) {
            (Some(id), true) if e.created => {
                self.doc.text_remove_silent(id);
                e.layer_id = None;
                e.created = false;
            }
            (Some(id), _) => {
                self.doc.text_apply(id, &e.td);
            }
            (None, false) => {
                e.layer_id = Some(self.doc.text_new_layer(&e.td));
                e.created = true;
            }
            (None, true) => {}
        }
    }

    /// Confirma la edición: un único paso de historial.
    pub(super) fn text_commit(&mut self) {
        let Some(e) = self.ui.text.edit.take() else { return };
        if let Some(id) = e.layer_id {
            if e.created {
                self.doc.text_commit_new(id);
            } else if let Some((bt, bs)) = e.before {
                if bt != e.td {
                    self.doc.text_commit_edit(id, bt, bs);
                }
            }
        }
        self.ui.text.cur = TextData { text: String::new(), x: 0.0, y: 0.0, ..e.td };
    }

    /// Aplica un cambio de propiedades del panel: a la sesión abierta, a la capa de texto activa
    /// (abriendo sesión) o, si no hay, solo al estilo por defecto.
    fn text_set(&mut self, td: TextData) {
        self.ui.text.cur = TextData { text: String::new(), x: 0.0, y: 0.0, ..td.clone() };
        if self.ui.text.edit.is_none() {
            let a = self.doc.active;
            if self.doc.layer_text(a).is_some() {
                self.text_begin_existing(a);
            }
        }
        if let Some(e) = self.ui.text.edit.as_mut() {
            let (x, y, text) = (e.td.x, e.td.y, std::mem::take(&mut e.td.text));
            e.td = TextData { x, y, text, ..td };
            e.focus = false;
            self.text_sync();
        }
    }

    /// Entrada sobre el lienzo cuando la herramienta está activa.
    pub(crate) fn text_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        if !response.clicked_by(egui::PointerButton::Primary) {
            return;
        }
        let Some(sp) = response.interact_pointer_pos() else { return };
        let p = self.to_doc(cv, sp);
        self.text_commit();
        match self.doc.text_layer_at(p.x, p.y) {
            Some(idx) => self.text_begin_existing(idx),
            None => self.text_begin_new(p),
        }
    }

    /// Superposición sobre el lienzo (siempre se llama; dibuja solo si hace falta).
    pub(crate) fn text_overlay(&mut self, ctx: &egui::Context, painter: &egui::Painter, cv: CanvasView) {
        if self.ui.text.edit.is_none() {
            return;
        }
        if self.tool_mode != ToolMode::Text || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.text_commit();
            return;
        }
        let Some(mut e) = self.ui.text.edit.take() else { return };
        // Marco del texto (sigue zoom, rotación y volteo del lienzo).
        let b = crate::document::text_bounds(&e.td).unwrap_or([e.td.x, e.td.y, e.td.x, e.td.y + e.td.size]);
        let pad = 3.0;
        let corners = [
            self.to_screen(cv, Pos2::new(b[0] - pad, b[1] - pad)),
            self.to_screen(cv, Pos2::new(b[2] + pad, b[1] - pad)),
            self.to_screen(cv, Pos2::new(b[2] + pad, b[3] + pad)),
            self.to_screen(cv, Pos2::new(b[0] - pad, b[3] + pad)),
        ];
        painter.add(egui::Shape::closed_line(corners.to_vec(), Stroke::new(1.0_f32, pal::ACTIVE_BORDER())));
        // Caja de edición bajo el texto.
        let below = self.to_screen(cv, Pos2::new(b[0], b[3] + pad));
        let width = ((b[2] - b[0]) * self.viewport.zoom).clamp(220.0, 520.0);
        let mut text = e.td.text.clone();
        let mut focus = e.focus;
        egui::Area::new(egui::Id::new("oniri_text_editor"))
            .order(egui::Order::Foreground)
            .fixed_pos(below + egui::vec2(0.0, 6.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(pal::BG_LIST())
                    .stroke(Stroke::new(1.0_f32, pal::ACTIVE_BORDER()))
                    .corner_radius(widgets::RADIUS)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        let r = ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .desired_rows(2)
                                .desired_width(width)
                                .hint_text("Escribe el texto…")
                                .lock_focus(true),
                        );
                        if focus {
                            r.request_focus();
                            focus = false;
                        }
                    });
            });
        e.focus = focus;
        let changed = text != e.td.text;
        e.td.text = text;
        self.ui.text.edit = Some(e);
        if changed {
            self.text_sync();
        }
    }

    /// Panel "Subherramientas".
    pub(crate) fn text_subtools(&mut self, ui: &mut egui::Ui) {
        subtool_list(ui, |ui| {
            let mut td = self.text_current();
            let circular = td.circular_radius > 0.0;
            let icon = Some(ToolIcon::Local(Glyph::Text));
            if subtool_row_icon(ui, icon, "Texto", !circular).clicked() && circular {
                td.circular_radius = 0.0;
                self.text_set(td.clone());
            }
            if subtool_row_icon(ui, icon, "Texto circular", circular).clicked() && !circular {
                td.circular_radius = 150.0;
                td.vertical = false;
                self.text_set(td);
            }
        });
    }

    /// Panel "Propiedad de herramienta".
    pub(crate) fn text_properties(&mut self, ui: &mut egui::Ui) {
        crate::document::prefetch_fonts();
        let orig = self.text_current();
        let mut td = orig.clone();
        let mut filter = std::mem::take(&mut self.ui.text.filter);
        let mut own_color = self.ui.text.own_color;
        let brush = self.brush_color;
        let mut commit = false;
        let mut rasterize = false;

        widgets::section(ui, "Fuente");
        match crate::document::font_families_ready() {
            Some(fams) => {
                let family = td.family.clone();
                widgets::select(ui, "Familia", "oniri_text_font", &family, |ui| {
                    ui.add(egui::TextEdit::singleline(&mut filter).hint_text("Buscar…").desired_width(180.0));
                    let q = filter.to_lowercase();
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for f in fams.iter().filter(|f| q.is_empty() || f.name.to_lowercase().contains(&q)) {
                            if ui.selectable_label(f.name == td.family, &f.name).clicked() {
                                td.family = f.name.clone();
                            }
                        }
                    });
                });
            }
            None => {
                widgets::hint(ui, "Cargando fuentes…");
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(150));
            }
        }
        widgets::num_slider_log(ui, "Tamaño", &mut td.size, 6.0..=400.0, " px", 1);
        widgets::field(ui, "Color", |ui| {
            let mut col = c32(td.color);
            if egui::color_picker::color_edit_button_srgba(ui, &mut col, egui::color_picker::Alpha::Opaque).changed() {
                td.color = from_c32(col);
                own_color = true;
            }
        });
        // Marcado mientras el texto siga el color de dibujo; pulsarlo vuelve a copiarlo.
        if widgets::segmented(ui, &["Color de dibujo"], usize::from(own_color)).is_some() {
            own_color = false;
            td.color = [(brush[0] * 255.0).round() as u8, (brush[1] * 255.0).round() as u8, (brush[2] * 255.0).round() as u8, 255];
        }
        widgets::field(ui, "Estilo", |ui| {
            style_toggle(ui, &mut td.bold, egui::RichText::new("N").strong(), "Negrita");
            style_toggle(ui, &mut td.italic, egui::RichText::new("K").italics(), "Cursiva");
        });

        widgets::section(ui, "Párrafo");
        let mut ls = td.line_spacing * 100.0;
        if widgets::num_slider(ui, "Interlineado", &mut ls, 50.0..=300.0, " %", 0).changed() {
            td.line_spacing = ls / 100.0;
        }
        widgets::hint(ui, "Alineación");
        const ALIGNS: [TextAlign; 3] = [TextAlign::Left, TextAlign::Center, TextAlign::Right];
        let cur = ALIGNS.iter().position(|a| *a == td.align).unwrap_or(0);
        if let Some(i) = widgets::segmented(ui, &["Izquierda", "Centro", "Derecha"], cur) {
            td.align = ALIGNS[i];
        }
        widgets::check(ui, &mut td.vertical, "Vertical");
        if widgets::num_slider(ui, "Radio circular", &mut td.circular_radius, 0.0..=3000.0, " px", 0).changed() {
            td.circular_radius = td.circular_radius.round();
        }
        widgets::hint(ui, "Radio circular 0 = texto recto.");

        widgets::section(ui, "Borde y fondo");
        widgets::num_slider(ui, "Borde", &mut td.outline_width, 0.0..=30.0, " px", 1);
        widgets::field(ui, "Color de borde", |ui| {
            let mut oc = c32(td.outline_color);
            if egui::color_picker::color_edit_button_srgba(ui, &mut oc, egui::color_picker::Alpha::Opaque).changed() {
                td.outline_color = from_c32(oc);
            }
        });
        ui.horizontal(|ui| {
            let mut has_bg = td.background.is_some();
            if widgets::check(ui, &mut has_bg, "Caja de fondo").changed() {
                td.background = has_bg.then_some([255, 255, 255, 255]);
            }
            if let Some(bg) = td.background.as_mut() {
                let mut c = c32(*bg);
                if egui::color_picker::color_edit_button_srgba(ui, &mut c, egui::color_picker::Alpha::OnlyBlend).changed() {
                    *bg = from_c32(c);
                }
            }
        });

        widgets::section(ui, "Proporción");
        let (mut hp, mut vp) = (td.h_scale * 100.0, td.v_scale * 100.0);
        if widgets::num_slider(ui, "Horizontal", &mut hp, 25.0..=300.0, " %", 0).changed() {
            td.h_scale = hp / 100.0;
        }
        if widgets::num_slider(ui, "Vertical", &mut vp, 25.0..=300.0, " %", 0).changed() {
            td.v_scale = vp / 100.0;
        }

        widgets::separator(ui);
        let is_text = self.doc.layer_text(self.doc.active).is_some();
        match widgets::button_row(ui, &[("Confirmar", self.ui.text.edit.is_some()), ("Rasterizar capa", is_text)]) {
            Some(0) => commit = true,
            Some(_) => rasterize = true,
            None => {}
        }
        widgets::hint(ui, "Clic: texto nuevo o editar el existente · Esc: confirmar");

        self.ui.text.filter = filter;
        self.ui.text.own_color = own_color;
        if td != orig {
            self.text_set(td);
        }
        if commit {
            self.text_commit();
        }
        if rasterize {
            self.text_commit();
            let r = self.doc.rasterize_text_layer(self.doc.active);
            self.status_msg = match r {
                Ok(()) => "Capa rasterizada".into(),
                Err(e) => e.into(),
            };
        }
    }

    /// Rasteriza la capa activa (Capa > Rasterizar capa).
    pub(crate) fn text_rasterize_active(&mut self) {
        self.text_commit();
        self.status_msg = match self.doc.rasterize_text_layer(self.doc.active) {
            Ok(()) => "Capa rasterizada".into(),
            Err(e) => e.into(),
        };
    }

    /// Atajos propios (se llama cada frame si no se está escribiendo).
    pub(crate) fn text_shortcuts(&mut self, ctx: &egui::Context) {}
}
