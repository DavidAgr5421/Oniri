//! Herramienta Licuar (ToolMode::Liquify): deformación local estilo CSP (Empujar, Expandir,
//! Contraer, Girar, Empujar izq/der, Restaurar). La lógica de píxeles vive en `document/liquify.rs`;
//! aquí solo hay entrada, cursor y paneles.
use super::prelude::*;
use crate::document::LiquifyMode;
use egui::{Color32, Pos2, Sense, Stroke, Vec2};

pub(crate) struct LiquifyUi {
    mode: LiquifyMode,
    /// Diámetro del pincel en px de documento.
    size: f32,
    /// Intensidad 0..100.
    strength: f32,
    /// La presión del lápiz modula la intensidad.
    pressure: bool,
    /// Densidad 0..100: más densidad = pasos más seguidos.
    density: f32,
    /// Estabilización 0..10.
    stab: u32,
    /// Sesión en curso.
    active: bool,
    /// Posición suavizada y posición del último paso (documento).
    smooth: [f32; 2],
    last: [f32; 2],
    /// Movimiento acumulado desde el último paso.
    acc: [f32; 2],
    /// Último tiempo medio de paso (ms), informativo.
    last_ms: f32,
}

impl Default for LiquifyUi {
    fn default() -> Self {
        Self {
            mode: LiquifyMode::Push,
            size: 100.0,
            strength: 70.0,
            pressure: true,
            density: 50.0,
            stab: 2,
            active: false,
            smooth: [0.0; 2],
            last: [0.0; 2],
            acc: [0.0; 2],
            last_ms: 0.0,
        }
    }
}

impl LiquifyUi {
    /// Al cambiar de documento (se conservan las preferencias).
    pub(super) fn reset_document(&mut self) {
        (self.active, self.smooth, self.last, self.acc) = (false, [0.0; 2], [0.0; 2], [0.0; 2]);
    }
    fn radius(&self) -> f32 {
        (self.size * 0.5).max(1.0)
    }
    /// Distancia entre pasos de los modos de empuje.
    fn spacing(&self) -> f32 {
        (self.radius() * (0.5 - 0.45 * self.density / 100.0)).max(1.0)
    }
}

fn subtool_row(ui: &mut egui::Ui, name: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
    let p = ui.painter();
    let (bg, border) = if active {
        (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER())
    } else if resp.hovered() {
        (pal::BG_HOVER(), pal::BORDER())
    } else {
        (Color32::TRANSPARENT, Color32::TRANSPARENT)
    };
    p.rect_filled(rect, 4.0, bg);
    p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
    p.text(
        Pos2::new(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(11.5),
        if active { pal::TEXT() } else { pal::TEXT_DIM() },
    );
    resp
}

impl OniriApp {
    fn liquify_pressure(&self) -> f32 {
        if self.pen_active {
            self.pen_pressure.clamp(0.05, 1.0)
        } else {
            1.0
        }
    }

    fn liquify_k(&self) -> f32 {
        let l = &self.ui.liquify;
        let p = if l.pressure { self.liquify_pressure() } else { 1.0 };
        l.strength / 100.0 * p
    }

    pub(super) fn liquify_finish(&mut self) {
        if self.doc.is_liquifying() {
            self.doc.liquify_end();
        }
        self.ui.liquify.active = false;
    }

    /// Un paso del pincel (con medición del tiempo).
    fn liquify_do_step(&mut self, c: [f32; 2], delta: [f32; 2]) {
        let (mode, radius, k) = (self.ui.liquify.mode, self.ui.liquify.radius(), self.liquify_k());
        let t0 = std::time::Instant::now();
        self.doc.liquify_step(c, delta, mode, radius, k);
        self.ui.liquify.last_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }

    /// Entrada sobre el lienzo cuando la herramienta está activa.
    pub(crate) fn liquify_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        let pos = response.interact_pointer_pos().or(response.hover_pos());
        if response.drag_started_by(egui::PointerButton::Primary) {
            let origin = ctx.input(|i| i.pointer.press_origin()).or(pos);
            if let Some(o) = origin {
                match self.doc.liquify_begin() {
                    Ok(()) => {
                        let d = self.to_doc(cv, o);
                        let l = &mut self.ui.liquify;
                        l.active = true;
                        l.smooth = [d.x, d.y];
                        l.last = [d.x, d.y];
                        l.acc = [0.0; 2];
                        if l.mode.is_continuous() {
                            self.liquify_do_step([d.x, d.y], [0.0, 0.0]);
                        }
                    }
                    Err(e) => self.status_msg = e.into(),
                }
            }
        }
        if self.ui.liquify.active && response.dragged_by(egui::PointerButton::Primary) {
            if let Some(p) = pos {
                let d = self.to_doc(cv, p);
                let (mode, spacing) = (self.ui.liquify.mode, self.ui.liquify.spacing());
                // Estabilización: media móvil exponencial hacia el puntero.
                let a = 1.0 / (1.0 + self.ui.liquify.stab as f32 * 0.8);
                {
                    let l = &mut self.ui.liquify;
                    l.smooth[0] += (d.x - l.smooth[0]) * a;
                    l.smooth[1] += (d.y - l.smooth[1]) * a;
                }
                if mode.is_continuous() {
                    let s = self.ui.liquify.smooth;
                    self.liquify_do_step(s, [0.0, 0.0]);
                } else {
                    // Empuje: pasos separados por `spacing`, cada uno con el movimiento recorrido.
                    loop {
                        let l = &self.ui.liquify;
                        let v = [l.smooth[0] - l.last[0], l.smooth[1] - l.last[1]];
                        let dist = (v[0] * v[0] + v[1] * v[1]).sqrt();
                        if dist < spacing {
                            break;
                        }
                        let n = [v[0] / dist * spacing, v[1] / dist * spacing];
                        let c = [l.last[0] + n[0], l.last[1] + n[1]];
                        self.ui.liquify.last = c;
                        self.liquify_do_step(c, n);
                    }
                }
                ctx.request_repaint();
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) || (self.ui.liquify.active && !ctx.input(|i| i.pointer.primary_down())) {
            self.liquify_finish();
        }
    }

    /// Superposición sobre el lienzo (siempre se llama; dibuja solo si hace falta).
    pub(crate) fn liquify_overlay(&mut self, ctx: &egui::Context, painter: &egui::Painter, cv: CanvasView) {
        if self.tool_mode != ToolMode::Liquify {
            if self.ui.liquify.active || self.doc.is_liquifying() {
                self.liquify_finish();
            }
            return;
        }
        let Some(h) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        if !cv.panel.contains(h) {
            return;
        }
        // Radio en pantalla: se obtiene proyectando un punto a `radius` px de documento.
        let c = self.to_doc(cv, h);
        let r_doc = self.ui.liquify.radius();
        let e = self.to_screen(cv, Pos2::new(c.x + r_doc, c.y));
        let r = (e - h).length().max(2.0);
        painter.circle_stroke(h, r, Stroke::new(2.5_f32, Color32::from_black_alpha(110)));
        painter.circle_stroke(h, r, Stroke::new(1.0_f32, Color32::WHITE));
        painter.circle_filled(h, 1.5, Color32::WHITE);
    }

    /// Panel "Subherramientas".
    pub(crate) fn liquify_subtools(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 6)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 3.0);
            for m in LiquifyMode::ALL {
                if subtool_row(ui, m.name(), self.ui.liquify.mode == m).clicked() {
                    self.ui.liquify.mode = m;
                }
            }
        });
    }

    /// Panel "Propiedad de herramienta".
    pub(crate) fn liquify_properties(&mut self, ui: &mut egui::Ui) {
        let l = &mut self.ui.liquify;
        egui::Grid::new("liq_props").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Tamaño");
            ui.add(egui::Slider::new(&mut l.size, 5.0..=500.0).logarithmic(true));
            ui.end_row();
            ui.label("Intensidad");
            ui.add(egui::Slider::new(&mut l.strength, 1.0..=100.0));
            ui.end_row();
            ui.label("Densidad");
            ui.add(egui::Slider::new(&mut l.density, 0.0..=100.0));
            ui.end_row();
            ui.label("Estabilización");
            ui.add(egui::Slider::new(&mut l.stab, 0..=10));
            ui.end_row();
        });
        ui.checkbox(&mut l.pressure, "Presión del lápiz afecta la intensidad");
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(format!("{}  ·  último paso {:.1} ms", l.mode.name(), l.last_ms))
                .color(pal::TEXT_DIM())
                .size(11.0),
        );
    }

    /// Atajos propios (se llama cada frame si no se está escribiendo).
    pub(crate) fn liquify_shortcuts(&mut self, ctx: &egui::Context) {
        if self.tool_mode != ToolMode::Liquify {
            return;
        }
        use egui::{Key, Modifiers};
        // [ ] cambian el tamaño, como en los pinceles.
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::OpenBracket)) {
            self.ui.liquify.size = (self.ui.liquify.size * 0.85).max(5.0);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::CloseBracket)) {
            self.ui.liquify.size = (self.ui.liquify.size / 0.85).min(500.0);
        }
    }
}
