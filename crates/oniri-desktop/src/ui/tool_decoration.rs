//! Herramienta Decoración (rail "D"): pinceles de patrón y líneas decorativas (catálogo en
//! `brush_engine/decoration.rs`) y el generador de líneas de efecto (Capa › Nueva capa de líneas de
//! efecto…, lógica en `document/effect_lines.rs`) con vista previa en vivo sobre el lienzo.
use super::prelude::*;
use super::widgets;
use crate::brush_engine::decoration::DecoCategory;
use crate::document::effect_lines::{EffectKind, EffectParams};
use egui::{Color32, Pos2, Stroke, Vec2};

/// Lado mayor (px) de la vista previa de las líneas de efecto.
const PREVIEW_MAX: f32 = 640.0;
/// Ancho del diálogo de líneas de efecto.
const DIALOG_W: f32 = 320.0;

#[derive(Default)]
pub(crate) struct EffectDialog {
    open: bool,
    params: Option<EffectParams>,
    tex: Option<egui::TextureHandle>,
    sig: u64,
}

#[derive(Default)]
pub(crate) struct DecorationUi {
    /// Subcategoría visible en la lista de pinceles (None = todas).
    pub category: Option<DecoCategory>,
    fx: EffectDialog,
}

impl DecorationUi {
    /// Al cambiar de documento: se cierra el diálogo de líneas de efecto.
    pub(super) fn reset_document(&mut self) {
        self.fx = Default::default();
    }
}

/// Botonera de subcategoría (Todas / Efecto / Fondo / Ropa / Trama y arena / Línea decorativa).
pub(super) fn category_bar(ui: &mut egui::Ui, cur: &mut Option<DecoCategory>) {
    let names: Vec<&str> = std::iter::once("Todas").chain(DecoCategory::ALL.iter().map(|c| c.name())).collect();
    // El índice 0 es "Todas" (sin filtro).
    let selected = cur.and_then(|c| DecoCategory::ALL.iter().position(|x| *x == c)).map_or(0, |i| i + 1);
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 3)).show(ui, |ui| {
        if let Some(i) = widgets::segmented(ui, &names, selected) {
            *cur = i.checked_sub(1).map(|i| DecoCategory::ALL[i]);
        }
    });
    widgets::separator(ui);
}

fn sig_of(p: &EffectParams, w: u32, h: u32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hs = std::collections::hash_map::DefaultHasher::new();
    format!("{p:?}").hash(&mut hs);
    (w, h).hash(&mut hs);
    hs.finish()
}

impl OniriApp {
    /// Entrada del menú Capa.
    pub(crate) fn menu_effect_lines(&mut self, ui: &mut egui::Ui) {
        if ui.add(egui::Button::new("Nueva capa de líneas de efecto…")).clicked() {
            self.open_effect_lines(EffectKind::Focus);
            ui.close_menu();
        }
    }

    fn open_effect_lines(&mut self, kind: EffectKind) {
        let (w, h) = (self.doc.width, self.doc.height);
        let c = self.brush_color;
        let mut p = EffectParams::default_for(kind, w, h);
        p.color = [(c[0] * 255.0 + 0.5) as u8, (c[1] * 255.0 + 0.5) as u8, (c[2] * 255.0 + 0.5) as u8];
        let fx = &mut self.ui.decoration.fx;
        fx.open = true;
        fx.params = Some(p);
        fx.sig = 0;
    }

    /// Con el diálogo abierto, un clic/arrastre en el lienzo mueve el centro (y no pinta).
    /// Devuelve `true` si la entrada queda capturada.
    pub(crate) fn decoration_input(&mut self, _ctx: &egui::Context, response: &egui::Response, cv: CanvasView) -> bool {
        if !self.ui.decoration.fx.open {
            return false;
        }
        if response.dragged_by(egui::PointerButton::Primary) || response.clicked() || response.drag_started_by(egui::PointerButton::Primary) {
            if let Some(sp) = response.interact_pointer_pos() {
                let d = self.to_doc(cv, sp);
                if let Some(p) = self.ui.decoration.fx.params.as_mut() {
                    p.center = [d.x, d.y];
                }
            }
        }
        true
    }

    /// Diálogo + vista previa + guías (se llama cada frame desde el pintado del lienzo).
    pub(crate) fn decoration_overlay(&mut self, ctx: &egui::Context, painter: &egui::Painter, cv: CanvasView) {
        if !self.ui.decoration.fx.open {
            return;
        }
        self.effect_lines_window(ctx);
        if !self.ui.decoration.fx.open {
            return;
        }
        let (w, h) = (self.doc.width, self.doc.height);
        let Some(p) = self.ui.decoration.fx.params.clone() else { return };
        // Vista previa a baja resolución, solo si cambiaron los parámetros.
        let sig = sig_of(&p, w, h);
        if self.ui.decoration.fx.sig != sig || self.ui.decoration.fx.tex.is_none() {
            let scale = (PREVIEW_MAX / w.max(h) as f32).min(1.0);
            let (rw, rh, px) = crate::document::effect_lines::render_rgba(&p, w, h, scale);
            let img = egui::ColorImage::from_rgba_unmultiplied([rw as usize, rh as usize], &px);
            match self.ui.decoration.fx.tex.as_mut() {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.ui.decoration.fx.tex = Some(ctx.load_texture("effect_lines_preview", img, egui::TextureOptions::LINEAR)),
            }
            self.ui.decoration.fx.sig = sig;
        }
        if let Some(tex) = self.ui.decoration.fx.tex.as_ref() {
            let mut mesh = egui::Mesh::with_texture(tex.id());
            for (x, y, u, v) in [(0.0, 0.0, 0.0, 0.0), (w as f32, 0.0, 1.0, 0.0), (w as f32, h as f32, 1.0, 1.0), (0.0, h as f32, 0.0, 1.0)] {
                mesh.vertices.push(egui::epaint::Vertex { pos: self.to_screen(cv, Pos2::new(x, y)), uv: Pos2::new(u, v), color: Color32::WHITE });
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(egui::Shape::mesh(mesh));
        }
        // Guías: elipse interior y asa del centro.
        let c = Pos2::new(p.center[0], p.center[1]);
        if p.inner_rx > 0.5 && p.inner_ry > 0.5 {
            let pts: Vec<Pos2> = (0..=64)
                .map(|i| {
                    let a = i as f32 / 64.0 * std::f32::consts::TAU;
                    self.to_screen(cv, Pos2::new(c.x + a.cos() * p.inner_rx, c.y + a.sin() * p.inner_ry))
                })
                .collect();
            painter.add(egui::Shape::line(pts.clone(), Stroke::new(3.0_f32, Color32::from_black_alpha(110))));
            painter.add(egui::Shape::line(pts, Stroke::new(1.2_f32, pal::ACCENT_LAVENDER())));
        }
        let sc = self.to_screen(cv, c);
        painter.circle(sc, 6.0, Color32::WHITE, Stroke::new(1.5_f32, Color32::BLACK));
        painter.line_segment([sc - Vec2::new(11.0, 0.0), sc + Vec2::new(11.0, 0.0)], Stroke::new(1.0_f32, Color32::BLACK));
        painter.line_segment([sc - Vec2::new(0.0, 11.0), sc + Vec2::new(0.0, 11.0)], Stroke::new(1.0_f32, Color32::BLACK));
    }

    fn effect_lines_window(&mut self, ctx: &egui::Context) {
        let (w, h) = (self.doc.width, self.doc.height);
        let Some(mut p) = self.ui.decoration.fx.params.clone() else { return };
        let (mut apply, mut cancel) = (false, false);
        let max_h = (ctx.screen_rect().height() - 200.0).max(120.0);
        egui::Window::new("Líneas de efecto").collapsible(false).resizable(false).default_pos([260.0, 90.0]).show(ctx, |ui| {
            ui.set_width(DIALOG_W);
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
            egui::ScrollArea::vertical().id_salt("fx_scroll").max_height(max_h).auto_shrink([false, true]).show(ui, |ui| effect_controls(ui, &mut p, w, h));
            widgets::separator(ui);
            match widgets::button_row(ui, &[("Crear capa", true), ("Cancelar", true)]) {
                Some(0) => apply = true,
                Some(_) => cancel = true,
                None => {}
            }
        });
        if apply {
            let t0 = std::time::Instant::now();
            self.doc.add_effect_lines_layer(&p);
            self.status_msg = format!("Líneas de efecto creadas en {:.0} ms", t0.elapsed().as_secs_f32() * 1000.0);
            self.ui.decoration.fx.open = false;
            self.ui.decoration.fx.tex = None;
        } else if cancel {
            self.ui.decoration.fx.open = false;
            self.ui.decoration.fx.tex = None;
        } else {
            self.ui.decoration.fx.params = Some(p);
        }
    }
}

fn int_u32(ui: &mut egui::Ui, label: &str, v: &mut u32, range: std::ops::RangeInclusive<i32>) {
    let mut n = *v as i32;
    if widgets::int_slider(ui, label, &mut n, range, "").changed() {
        *v = n.max(0) as u32;
    }
}

/// Controles del generador de líneas de efecto.
fn effect_controls(ui: &mut egui::Ui, p: &mut EffectParams, w: u32, h: u32) {
    use widgets::{num_slider, num_slider_log};
    let mut kind = p.kind;
    widgets::select(ui, "Tipo", "fx_kind", p.kind.name(), |ui| {
        for k in EffectKind::ALL {
            ui.selectable_value(&mut kind, k, k.name());
        }
    });
    if kind != p.kind {
        let keep = (p.center, p.color, p.seed, p.opacity);
        *p = EffectParams::default_for(kind, w, h);
        (p.center, p.color, p.seed, p.opacity) = keep;
    }
    widgets::section(ui, "Líneas");
    int_u32(ui, "Cantidad", &mut p.count, 4..=800);
    num_slider_log(ui, if p.kind == EffectKind::Flash { "Base ×" } else { "Grosor" }, &mut p.width, 0.5..=60.0, if p.kind == EffectKind::Flash { "" } else { " px" }, 1);
    if p.kind != EffectKind::Flash {
        num_slider(ui, "Var. de grosor", &mut p.width_jitter, 0.0..=1.0, "", 2);
        num_slider(ui, "Afilado inicio", &mut p.taper_start, 0.0..=1.0, "", 2);
        num_slider(ui, "Afilado final", &mut p.taper_end, 0.0..=1.0, "", 2);
    }
    widgets::section(ui, "Forma");
    match p.kind {
        EffectKind::Focus => {
            num_slider(ui, "Longitud", &mut p.reach, 100.0..=4000.0, " px", 0);
            num_slider(ui, "Var. de longitud", &mut p.length_jitter, 0.0..=1.0, "", 2);
            num_slider(ui, "Elipse interior X", &mut p.inner_rx, 0.0..=(w as f32), " px", 0);
            num_slider(ui, "Elipse interior Y", &mut p.inner_ry, 0.0..=(h as f32), " px", 0);
            num_slider(ui, "Irregularidad", &mut p.angle_jitter, 0.0..=1.0, "", 2);
            int_u32(ui, "Tam. de grupo", &mut p.group, 1..=12);
            num_slider(ui, "Hueco de grupos", &mut p.gap, 0.0..=0.9, "", 2);
        }
        EffectKind::Speed => {
            num_slider(ui, "Ángulo", &mut p.angle, -180.0..=180.0, "°", 0);
            num_slider_log(ui, "Longitud mín.", &mut p.len_min, 10.0..=4000.0, " px", 0);
            num_slider_log(ui, "Longitud máx.", &mut p.len_max, 10.0..=4000.0, " px", 0);
            num_slider(ui, "Zona libre X", &mut p.inner_rx, 0.0..=(w as f32), " px", 0);
            num_slider(ui, "Zona libre Y", &mut p.inner_ry, 0.0..=(h as f32), " px", 0);
        }
        EffectKind::Flash => {
            num_slider(ui, "Alcance", &mut p.reach, 50.0..=4000.0, " px", 0);
            num_slider(ui, "Var. de longitud", &mut p.length_jitter, 0.0..=1.0, "", 2);
            num_slider(ui, "Círculo int. X", &mut p.inner_rx, 5.0..=(w as f32), " px", 0);
            num_slider(ui, "Círculo int. Y", &mut p.inner_ry, 5.0..=(h as f32), " px", 0);
            num_slider(ui, "Dentado", &mut p.jag, 0.0..=1.0, "", 2);
            num_slider(ui, "Irregularidad", &mut p.angle_jitter, 0.0..=1.0, "", 2);
            widgets::check(ui, &mut p.fill_center, "Rellenar el centro");
        }
    }
    widgets::section(ui, "Color");
    widgets::field(ui, "Color", |ui| {
        ui.color_edit_button_srgb(&mut p.color);
        match widgets::button_row(ui, &[("Negro", true), ("Blanco", true)]) {
            Some(0) => p.color = [0, 0, 0],
            Some(_) => p.color = [255, 255, 255],
            None => {}
        }
    });
    num_slider(ui, "Opacidad", &mut p.opacity, 0.05..=1.0, "", 2);
    widgets::field(ui, "Semilla", |ui| {
        ui.add(egui::DragValue::new(&mut p.seed));
        if widgets::wide_button(ui, "Aleatoria").clicked() {
            p.seed = p.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        }
    });
    widgets::hint(ui, "Clic o arrastre en el lienzo: mover el centro");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_dialog_draws_every_kind_without_changing_params() {
        let ctx = egui::Context::default();
        for kind in EffectKind::ALL {
            let mut p = EffectParams::default_for(kind, 800, 600);
            let before = format!("{p:?}");
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| effect_controls(ui, &mut p, 800, 600));
            });
            assert_eq!(before, format!("{p:?}"), "{kind:?}");
        }
    }

    #[test]
    fn category_bar_keeps_selection_without_input() {
        let ctx = egui::Context::default();
        for start in std::iter::once(None).chain(DecoCategory::ALL.map(Some)) {
            let mut cur = start;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| category_bar(ui, &mut cur));
            });
            assert!(cur == start);
        }
    }
}
