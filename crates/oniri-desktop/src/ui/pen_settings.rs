//! Ventana "Lápiz y tableta": datos en vivo, zona de prueba, curva global de presión, ajuste
//! automático y opciones. Edita `OniriApp::pen_settings` en vivo (así la vista previa usa la curva
//! en edición): "Aceptar" guarda `pen.json` y "Cancelar" restaura el estado previo.
//!
//! Mientras está abierta, el lienzo no recibe entrada ni se procesan atajos (ver
//! `pen_dialog_open` en `main.rs`). Todo su estado se libera al cerrarla.
use super::brush_props::curve_editor_sized;
use super::prelude::*;
use crate::brush_engine::Curve;
use crate::pen::{self, PenSample, PenSettings, TabletApi, TILT_MIN};
use crate::telemetry::BugCategory;
use egui::{vec2, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::collections::VecDeque;

/// Tope de puntos de la zona de prueba (≈ 32 KB); al llenarse se descartan los más viejos.
const PAD_CAP: usize = 2000;
/// Grosor máximo (px) de un trazo de prueba.
const PAD_WIDTH: f32 = 14.0;
/// Segundos sin muestras a partir de los cuales el dato en vivo se considera antiguo.
const STALE_SECS: f64 = 0.5;
const COLUMN_HEIGHT: f32 = 340.0;
/// La curva guardada admite como mucho estos puntos (ver `pen::PenSettings`).
const MAX_POINTS: usize = 32;

/// Clases del histograma de presiones crudas.
const BINS: usize = 64;
const MIN_SAMPLES: u64 = 120;
const MIN_STROKES: u32 = 3;
/// Muestras mínimas para que un trazo cuente en el ajuste automático.
const MIN_STROKE_SAMPLES: u32 = 5;
/// Diferencia mínima entre los percentiles 5 y 95.
const MIN_SPREAD: f32 = 0.15;
const MIN_SLOPE: f32 = 0.25;
const MAX_SLOPE: f32 = 3.0;
/// Intervalos de la rejilla de las curvas generadas.
const GRID: usize = 8;
/// Exponente de cada pulsación de "Más duro" (su inverso para "Más suave").
const STEP: f32 = 1.15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CalibError {
    /// Faltan muestras o trazos con lápiz (el ratón no aporta ninguna).
    FewData,
    /// La presión casi no cambia (sin sensor o siempre con la misma fuerza).
    NoVariation,
}

/// Propone una curva monótona que reparte las presiones usadas por la persona en toda la salida:
/// los percentiles 5/25/50/75/95 de la presión cruda se llevan a esa misma fracción de salida.
/// El resultado pasa por (0,0) y (1,1) y su pendiente queda en `MIN_SLOPE..=MAX_SLOPE`.
pub(crate) fn propose_curve(hist: &[u32; BINS], strokes: u32) -> Result<Curve, CalibError> {
    let total: u64 = hist.iter().map(|&n| n as u64).sum();
    if total < MIN_SAMPLES || strokes < MIN_STROKES {
        return Err(CalibError::FewData);
    }
    let percentile = |q: f32| {
        let target = q as f64 * total as f64;
        let mut seen = 0.0;
        for (i, &n) in hist.iter().enumerate() {
            if n > 0 && seen + n as f64 >= target {
                return (i as f32 + ((target - seen) / n as f64) as f32) / BINS as f32;
            }
            seen += n as f64;
        }
        1.0
    };
    const Q: [f32; 5] = [0.05, 0.25, 0.5, 0.75, 0.95];
    let x = Q.map(percentile);
    if x[4] - x[0] < MIN_SPREAD {
        return Err(CalibError::NoVariation);
    }
    let mut knots = vec![(0.0f32, 0.0f32)];
    for (px, q) in x.into_iter().zip(Q) {
        if px > knots[knots.len() - 1].0 + 1e-3 && px < 1.0 - 1e-3 {
            knots.push((px, q));
        }
    }
    knots.push((1.0, 1.0));
    let target = Curve::from_points(&knots);
    let dx = 1.0 / GRID as f32;
    let mut prev = 0.0;
    let pts = (0..=GRID)
        .map(|i| {
            let px = i as f32 * dx;
            if i > 0 && i < GRID {
                // Pendiente acotada desde el punto anterior y de forma que aún se llegue a (1,1).
                let lo = (prev + MIN_SLOPE * dx).max(1.0 - MAX_SLOPE * (1.0 - px));
                let hi = (prev + MAX_SLOPE * dx).min(1.0 - MIN_SLOPE * (1.0 - px));
                prev = target.eval(px).max(lo).min(hi);
            }
            [px, if i == GRID { 1.0 } else { prev }]
        })
        .collect();
    Ok(Curve { pts })
}

/// "Más duro" (`k` > 1) o "Más suave" (`k` < 1): `y = curva(x)^k` sobre la rejilla. No avanza si
/// la salida a media presión quedaría fuera de 0.1..0.9.
fn reshape(c: &Curve, k: f32) -> Curve {
    let mid = c.eval(0.5).powf(k);
    if (k > 1.0 && mid < 0.1) || (k < 1.0 && mid > 0.9) {
        return c.clone();
    }
    Curve {
        pts: (0..=GRID)
            .map(|i| {
                let x = i as f32 / GRID as f32;
                [x, c.eval(x).powf(k)]
            })
            .collect(),
    }
}

/// Punto de la zona de prueba, relativo a su esquina superior izquierda.
#[derive(Clone, Copy)]
struct PadPoint {
    pos: Vec2,
    /// Presión cruda (1 con ratón).
    raw: f32,
    start: bool,
    /// Con lápiz se le aplica la curva; el ratón va siempre al máximo, como en el lienzo.
    pen: bool,
    eraser: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PadSource {
    Touch(egui::TouchId),
    PenMouse,
    Mouse,
}

struct Dialog {
    /// Ajustes al abrir (para "Cancelar").
    backup: PenSettings,
    pad: VecDeque<PadPoint>,
    /// Trazo de prueba en curso.
    drawing: Option<PadSource>,
    next_is_start: bool,
    hist: [u32; BINS],
    strokes: u32,
    stroke_samples: u32,
    proposal: Option<Curve>,
    /// Instante (reloj de egui) de la última muestra de lápiz vista con la ventana abierta.
    last_sample: Option<f64>,
    pad_rect: Rect,
}

impl Dialog {
    fn new(backup: PenSettings) -> Self {
        Self {
            backup,
            pad: VecDeque::with_capacity(PAD_CAP),
            drawing: None,
            next_is_start: false,
            hist: [0; BINS],
            strokes: 0,
            stroke_samples: 0,
            proposal: None,
            last_sample: None,
            pad_rect: Rect::NOTHING,
        }
    }

    fn push(&mut self, pos: Pos2, raw: f32, pen: bool, eraser: bool) {
        let rect = self.pad_rect;
        let pos = pos.clamp(rect.min, rect.max) - rect.min;
        let start = std::mem::take(&mut self.next_is_start);
        if !start && self.pad.back().is_some_and(|p| p.pos == pos && (p.raw - raw).abs() < 0.004) {
            return;
        }
        if self.pad.len() >= PAD_CAP {
            self.pad.pop_front();
        }
        self.pad.push_back(PadPoint { pos, raw, start, pen, eraser });
    }

    /// Muestra cruda del lápiz apoyado, para el ajuste automático.
    fn record(&mut self, raw: f32) {
        if raw > 0.0 {
            let bin = ((raw.min(1.0) * BINS as f32) as usize).min(BINS - 1);
            self.hist[bin] = self.hist[bin].saturating_add(1);
            self.stroke_samples += 1;
        }
    }

    fn finish_stroke(&mut self) {
        if self.stroke_samples >= MIN_STROKE_SAMPLES {
            self.strokes = self.strokes.saturating_add(1);
        }
        self.stroke_samples = 0;
        self.drawing = None;
    }

    fn clear(&mut self) {
        self.pad.clear();
        self.hist = [0; BINS];
        self.strokes = 0;
        self.stroke_samples = 0;
        self.proposal = None;
        self.drawing = None;
    }

    fn samples(&self) -> u64 {
        self.hist.iter().map(|&n| n as u64).sum()
    }
}

#[derive(Default)]
pub(crate) struct PenUi {
    /// `Some` mientras la ventana está abierta.
    dialog: Option<Box<Dialog>>,
}

fn note(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(11.0).color(pal::TEXT_DIM()));
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(12.0).strong().color(pal::ACCENT_LAVENDER()));
}

fn pressure_bar(ui: &mut Ui, label: &str, value: f32, color: egui::Color32) {
    ui.horizontal(|ui| {
        ui.add_sized([58.0, 14.0], egui::Label::new(egui::RichText::new(label).size(11.0).color(pal::TEXT_DIM())));
        let (r, _) = ui.allocate_exact_size(vec2(130.0, 10.0), Sense::hover());
        let p = ui.painter();
        p.rect_filled(r, 3.0, pal::BG_INPUT());
        p.rect_filled(Rect::from_min_size(r.min, vec2(r.width() * value.clamp(0.0, 1.0), r.height())), 3.0, color);
        p.rect_stroke(r, 3.0, Stroke::new(1.0_f32, pal::BORDER()), egui::StrokeKind::Inside);
        ui.label(egui::RichText::new(format!("{:.0} %", value * 100.0)).size(11.0).color(pal::HIGHLIGHT()));
    });
}

/// Vista cenital: el trazo desde el centro apunta hacia donde se inclina el lápiz; su longitud es
/// proporcional al ángulo (en el borde = tumbado).
fn tilt_dial(ui: &mut Ui, sample: Option<&PenSample>, color: egui::Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
    let p = ui.painter();
    let (c, radius) = (r.center(), r.width() * 0.5 - 2.0);
    let thin = Stroke::new(1.0_f32, pal::BORDER());
    p.circle(c, radius, pal::BG_INPUT(), thin);
    p.line_segment([c - vec2(radius, 0.0), c + vec2(radius, 0.0)], thin);
    p.line_segment([c - vec2(0.0, radius), c + vec2(0.0, radius)], thin);
    if let Some(s) = sample {
        let tip = c + Vec2::angled(s.azimuth_rad()) * (s.tilt_amount() * radius);
        p.line_segment([c, tip], Stroke::new(2.5_f32, color));
        p.circle_filled(tip, 3.5, color);
    }
}

impl OniriApp {
    pub(crate) fn pen_dialog_open(&self) -> bool {
        self.ui.pen.dialog.is_some()
    }

    pub(crate) fn open_pen_dialog(&mut self) {
        if self.ui.pen.dialog.is_some() {
            return;
        }
        self.stroke_end();
        self.brush_resize = None;
        self.ui.pen.dialog = Some(Box::new(Dialog::new(self.pen_settings.clone())));
    }

    /// Cierra la ventana guardando los cambios o restaurando los ajustes anteriores.
    fn close_pen_dialog(&mut self, accept: bool) {
        let Some(d) = self.ui.pen.dialog.take() else { return };
        if !accept {
            self.pen_settings = d.backup;
            pen::apply_settings(&self.pen_settings);
        } else if self.pen_settings != d.backup {
            pen::apply_settings(&self.pen_settings);
            self.status_msg = match self.pen_settings.save() {
                Ok(()) => "Ajustes del lápiz guardados".into(),
                Err(e) => format!("No se pudieron guardar los ajustes del lápiz: {e}"),
            };
        }
    }

    pub(crate) fn pen_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.ui.pen.dialog.take() else { return };
        let now = ctx.input(|i| i.time);
        if !self.pen_frame.is_empty() {
            d.last_sample = Some(now);
        }
        let fresh = d.last_sample.is_some_and(|t| now - t < STALE_SECS);
        if fresh {
            // Para que el aviso de "dato antiguo" aparezca aunque no lleguen más eventos.
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(STALE_SECS + 0.05));
        }
        let mut open = true;
        let mut result: Option<bool> = None;
        let max_h = (ctx.screen_rect().height() - 70.0).max(200.0);
        let content_w = (ctx.screen_rect().width() - 48.0).clamp(360.0, 580.0);
        let mut open_bug = false;
        egui::Window::new("Lápiz y tableta")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(max_h - 40.0).drag_to_scroll(false).show(ui, |ui| {
                    ui.set_width(content_w);
                    ui.horizontal_top(|ui| {
                        let left_w = (content_w * 0.51).floor();
                        let right_w = (content_w - left_w - 14.0).max(200.0);
                        ui.vertical(|ui| {
                            ui.set_width(left_w);
                            open_bug = self.pen_live_ui(ui, fresh);
                        });
                        // Sin separador vertical: ocuparía todo el alto disponible.
                        ui.add_space(10.0);
                        ui.vertical(|ui| {
                            ui.set_width(right_w);
                            // Alto fijo: la zona de prueba no se mueve al aparecer avisos.
                            ui.set_min_height(COLUMN_HEIGHT);
                            self.pen_curve_ui(ui, &mut d, fresh);
                        });
                    });
                    ui.separator();
                    self.pen_pad_ui(ui, &mut d);
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Restablecer").on_hover_text("Curva lineal y opciones de fábrica").clicked() {
                        self.pen_settings = PenSettings::default();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Cancelar").clicked() {
                            result = Some(false);
                        }
                        if super::widgets::primary_button(ui, "Aceptar").clicked() {
                            result = Some(true);
                        }
                    });
                });
            });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) || !open {
            result = result.or(Some(false));
        }
        self.ui.pen.dialog = Some(d);
        if let Some(accept) = result {
            self.close_pen_dialog(accept);
            ctx.request_repaint();
        }
        if open_bug {
            self.open_bug_report(BugCategory::Tablet);
        }
    }

    fn pen_live_ui(&mut self, ui: &mut Ui, fresh: bool) -> bool {
        let mut open_bug = false;
        let diag = pen::diagnostics();
        heading(ui, "Estado en vivo");
        let sample = self.pen_live;
        let (status, color) = match sample {
            None => ("Ningún lápiz detectado", pal::TEXT_DIM()),
            Some(_) if !fresh => ("Lápiz fuera de alcance (datos antiguos)", pal::TEXT_DIM()),
            Some(s) if s.in_contact => ("Lápiz detectado · tocando", pal::ACCENT_BLUE()),
            Some(_) => ("Lápiz detectado · flotando", pal::ACCENT_BLUE()),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(egui::RichText::new(status).size(11.5).strong().color(color));
            super::widgets::pill_badge(ui, diag.active_source.short_label(), pal::HIGHLIGHT(), pal::BG_INPUT());
        });
        if let Some(name) = &diag.device_name {
            let levels = if diag.pressure_levels > 0 {
                format!(" · {} niveles", diag.pressure_levels)
            } else {
                String::new()
            };
            note(ui, &format!("Dispositivo: {name}{levels}"));
        }
        if cfg!(windows) {
            note(
                ui,
                &format!(
                    "wintab32.dll: {} · paquetes Ink {} / Wintab {}",
                    if diag.wintab_dll_found { "detectada" } else { "no instalada" },
                    diag.winink_packets,
                    diag.wintab_packets
                ),
            );
        }
        if sample.is_none() {
            if cfg!(windows) {
                note(ui, "Acerca el lápiz a la tableta. En modo Automático se usa Windows Ink o Wintab (Gaomon, Huion, Wacom, XP-Pen).");
            } else if cfg!(target_os = "linux") {
                note(ui, "Acerca el lápiz a la tableta (Wayland tablet-v2). Con ratón la presión es siempre del 100 % y la curva no le afecta.");
            } else {
                note(ui, "La lectura completa del lápiz no está disponible en esta plataforma. Con ratón la presión es siempre del 100 %.");
            }
        }
        let value_color = |c: egui::Color32| if fresh { c } else { pal::TEXT_DIM().gamma_multiply(0.6) };
        let raw = sample.map_or(0.0, |s| s.pressure);
        let mapped = sample.map_or(0.0, |s| self.pen_settings.map_pressure(s.pressure));
        pressure_bar(ui, "Cruda", raw, value_color(pal::ACCENT_BLUE()));
        pressure_bar(ui, "Ajustada", mapped, value_color(pal::HIGHLIGHT()));
        ui.horizontal(|ui| {
            tilt_dial(ui, sample.as_ref(), value_color(pal::HIGHLIGHT()));
            ui.vertical(|ui| match sample {
                Some(s) => {
                    let amount = s.tilt_amount();
                    let direction = if amount > TILT_MIN {
                        format!("hacia {:.0}°", s.azimuth_rad().to_degrees().rem_euclid(360.0))
                    } else {
                        "vertical".into()
                    };
                    note(ui, &format!("Inclinación {:.0}° · {direction}", amount * 90.0));
                    note(ui, &format!("Ejes X {:.0}° · Y {:.0}°", s.tilt_x_deg, s.tilt_y_deg));
                    note(ui, &format!("Giro {:.0}°", s.rotation_deg));
                }
                None => {
                    note(ui, "Inclinación: sin datos");
                    note(ui, "Giro: sin datos");
                }
            });
        });
        let yes_no = |v: Option<bool>| match v {
            Some(true) => "sí",
            Some(false) => "no",
            None => "sin datos",
        };
        note(ui, &format!("Borrador: {} · Botón lateral: {}", yes_no(sample.map(|s| s.eraser)), yes_no(sample.map(|s| s.barrel))));
        ui.add_space(4.0);
        heading(ui, "Opciones");
        if cfg!(windows) {
            let prev = self.pen_settings.tablet_api;
            egui::ComboBox::from_id_salt("tablet_api_combo")
                .selected_text(self.pen_settings.tablet_api.label())
                .width(ui.available_width().max(180.0))
                .show_ui(ui, |ui| {
                    for api in [TabletApi::Auto, TabletApi::Wintab, TabletApi::WindowsInk] {
                        ui.selectable_value(&mut self.pen_settings.tablet_api, api, api.label());
                    }
                });
            if self.pen_settings.tablet_api != prev {
                pen::apply_settings(&self.pen_settings);
                self.ui.bug_report.telemetry.record("tablet", format!("modo cambiado a {:?}", self.pen_settings.tablet_api));
            }
        }
        ui.checkbox(&mut self.pen_settings.use_tilt, "Usar la inclinación del lápiz");
        ui.checkbox(&mut self.pen_settings.eraser_end, "El extremo borrador borra");
        ui.checkbox(&mut self.pen_settings.stroke_prediction, "Predicción visual de trazo (baja latencia)");
        if cfg!(windows) {
            ui.checkbox(&mut self.pen_settings.low_latency_timer, "Temporizador de alta precisión (1 ms)");
        }
        ui.add_space(2.0);
        if ui.small_button("Reportar problema de tableta…").clicked() {
            open_bug = true;
        }
        open_bug
    }

    fn pen_curve_ui(&mut self, ui: &mut Ui, d: &mut Dialog, fresh: bool) {
        heading(ui, "Curva de presión");
        note(ui, "Horizontal: presión cruda · vertical: ajustada");
        let before = self.pen_settings.curve.clone();
        let (changed, area) = curve_editor_sized(ui, egui::Id::new("pen_global_curve"), &mut self.pen_settings.curve, vec2(236.0, 160.0));
        if changed && self.pen_settings.curve.pts.len() > MAX_POINTS {
            self.pen_settings.curve = before;
        }
        let to_screen = |x: f32, y: f32| Pos2::new(area.left() + x * area.width(), area.bottom() - y * area.height());
        let p = ui.painter();
        if let Some(c) = &d.proposal {
            let line = c.pts.iter().map(|q| to_screen(q[0], q[1])).collect();
            p.add(egui::Shape::line(line, Stroke::new(1.5_f32, pal::ACCENT_BLUE())));
        }
        if let Some(s) = self.pen_live.filter(|_| fresh) {
            let q = to_screen(s.pressure, self.pen_settings.map_pressure(s.pressure));
            p.line_segment([to_screen(s.pressure, 0.0), q], Stroke::new(1.0_f32, pal::DANGER()));
            p.circle_filled(q, 4.5, pal::DANGER());
        }
        ui.horizontal(|ui| {
            for (label, curve) in [("Suave", Curve::gamma(0.6)), ("Lineal", Curve::linear()), ("Duro", Curve::gamma(1.7))] {
                if ui.selectable_label(self.pen_settings.curve == curve, label).clicked() {
                    self.pen_settings.curve = curve;
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Más suave").on_hover_text("Menos fuerza para la misma respuesta").clicked() {
                self.pen_settings.curve = reshape(&self.pen_settings.curve, 1.0 / STEP);
            }
            if ui.button("Más duro").on_hover_text("Más fuerza para la misma respuesta").clicked() {
                self.pen_settings.curve = reshape(&self.pen_settings.curve, STEP);
            }
        });

        ui.add_space(4.0);
        heading(ui, "Ajuste automático");
        if d.proposal.is_some() {
            note(ui, "Propuesta en azul sobre la curva.");
            ui.horizontal(|ui| {
                if super::widgets::primary_button(ui, "Aplicar").clicked() {
                    if let Some(c) = d.proposal.take() {
                        self.pen_settings.curve = c;
                    }
                }
                if ui.button("Descartar").clicked() {
                    d.proposal = None;
                }
            });
            return;
        }
        note(ui, "Dibuja abajo varios trazos, de flojo a fuerte.");
        note(ui, &format!("Muestras: {} (mín. {MIN_SAMPLES}) · trazos: {} (mín. {MIN_STROKES})", d.samples(), d.strokes));
        let proposal = propose_curve(&d.hist, d.strokes);
        if ui.add_enabled(proposal.is_ok(), egui::Button::new("Proponer curva")).clicked() {
            d.proposal = proposal.clone().ok();
        }
        if proposal == Err(CalibError::NoVariation) {
            note(ui, "La presión casi no varía: prueba trazos más flojos y más fuertes.");
        }
    }

    fn pen_pad_ui(&mut self, ui: &mut Ui, d: &mut Dialog) {
        ui.horizontal(|ui| {
            heading(ui, "Zona de prueba");
            if ui.small_button("Borrar trazos").on_hover_text("Borra los trazos y las muestras del ajuste automático").clicked() {
                d.clear();
            }
            note(ui, "No modifica el documento.");
        });
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 130.0), Sense::click_and_drag());
        d.pad_rect = rect;
        self.pen_pad_input(ui.ctx(), &response, d);

        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, 4.0, pal::BG_INPUT());
        let mut previous: Option<(Pos2, f32)> = None;
        for point in &d.pad {
            let pos = rect.min + point.pos;
            let pressure = if point.pen { self.pen_settings.map_pressure(point.raw) } else { 1.0 };
            let color = if point.eraser { pal::DANGER() } else { pal::TEXT() };
            let width = PAD_WIDTH * pressure;
            if width > 0.1 {
                if let Some((from, w)) = previous.filter(|_| !point.start) {
                    p.line_segment([from, pos], Stroke::new((w + width) * 0.5, color));
                }
                p.circle_filled(pos, width * 0.5, color);
            }
            previous = Some((pos, width));
        }
        if d.pad.is_empty() {
            p.text(rect.center(), egui::Align2::CENTER_CENTER, "Dibuja aquí", egui::FontId::proportional(12.0), pal::TEXT_DIM());
        }
        p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, pal::BORDER()), egui::StrokeKind::Inside);
    }

    /// Misma lógica que `brush_input`: todas las muestras del frame, cada una con su presión.
    fn pen_pad_input(&mut self, ctx: &egui::Context, response: &egui::Response, d: &mut Dialog) {
        let start = self.touch_points.iter().rposition(|t| t.phase == egui::TouchPhase::Start);
        let mut first_touch = 0;
        let mut released = false;
        let mut moves: Vec<Pos2> = Vec::new();
        let down = ctx.input(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => {
                        if d.drawing.is_none() && response.hovered() {
                            if let Some(k) = start {
                                d.drawing = Some(PadSource::Touch(self.touch_points[k].id));
                                first_touch = k;
                            } else if !self.pen_frame.is_empty() || self.mouse_pen_sample(0, 1).is_some() {
                                d.drawing = Some(PadSource::PenMouse);
                                moves.push(*pos);
                            } else {
                                d.drawing = Some(PadSource::Mouse);
                                moves.push(*pos);
                            }
                            d.next_is_start = true;
                            d.stroke_samples = 0;
                        }
                    }
                    egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. } => released = true,
                    egui::Event::PointerMoved(pos) if matches!(d.drawing, Some(PadSource::Mouse | PadSource::PenMouse)) => moves.push(*pos),
                    _ => {}
                }
            }
            i.pointer.primary_down()
        });
        let Some(mut source) = d.drawing else { return };
        if source == PadSource::Mouse && !self.pen_frame.is_empty() {
            source = PadSource::PenMouse;
            d.drawing = Some(source);
        }
        match source {
            PadSource::Touch(id) => {
                for t in self.touch_points.iter().skip(first_touch).filter(|t| t.id == id) {
                    if matches!(t.phase, egui::TouchPhase::End | egui::TouchPhase::Cancel) {
                        released = true;
                        break;
                    }
                    let eraser = t.eraser && self.pen_settings.eraser_end;
                    // Sin muestra del lápiz (dedo) se usa la presión ya resuelta, sin la curva.
                    d.push(t.pos, t.raw.unwrap_or(t.pressure), t.raw.is_some(), eraser);
                    if let Some(raw) = t.raw.filter(|_| !t.eraser) {
                        d.record(raw);
                    }
                }
            }
            PadSource::PenMouse => {
                let n = moves.len();
                for (k, pos) in moves.into_iter().enumerate() {
                    if let Some(s) = self.mouse_pen_sample(k, n) {
                        let eraser = s.eraser && self.pen_settings.eraser_end;
                        d.push(pos, s.pressure, true, eraser);
                        if !s.eraser {
                            d.record(s.pressure);
                        }
                    } else {
                        d.push(pos, self.pen_pressure, true, false);
                    }
                }
            }
            PadSource::Mouse => {
                for pos in moves {
                    d.push(pos, 1.0, false, false);
                }
            }
        }
        if released || !down {
            d.finish_stroke();
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hist_of(values: impl Iterator<Item = f32>) -> [u32; BINS] {
        let mut d = Dialog::new(PenSettings::default());
        values.for_each(|v| d.record(v));
        d.hist
    }

    fn assert_safe(c: &Curve) {
        assert_eq!((c.pts[0], c.pts[c.pts.len() - 1]), ([0.0, 0.0], [1.0, 1.0]));
        for w in c.pts.windows(2) {
            let slope = (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]);
            assert!((MIN_SLOPE - 1e-3..=MAX_SLOPE + 1e-3).contains(&slope), "{slope} en {:?}", c.pts);
        }
    }

    fn ramp(lo: f32, hi: f32) -> [u32; BINS] {
        hist_of((0..600).map(move |i| lo + (hi - lo) * i as f32 / 599.0))
    }

    #[test]
    fn calibration_rejects_poor_data() {
        // Ratón: no registra nada.
        assert_eq!(propose_curve(&[0; BINS], 10), Err(CalibError::FewData));
        assert_eq!(propose_curve(&ramp(0.1, 0.9), MIN_STROKES - 1), Err(CalibError::FewData));
        assert_eq!(propose_curve(&hist_of((0..50).map(|i| i as f32 / 50.0)), 5), Err(CalibError::FewData));
        // Sin sensor (siempre 1) o siempre la misma fuerza.
        assert_eq!(propose_curve(&ramp(1.0, 1.0), 5), Err(CalibError::NoVariation));
        assert_eq!(propose_curve(&ramp(0.45, 0.52), 5), Err(CalibError::NoVariation));
    }

    #[test]
    fn calibration_follows_distribution() {
        // Mano ligera: nunca pasa de 0.6 -> curva suave.
        let soft = propose_curve(&ramp(0.02, 0.6), 4).unwrap();
        assert_safe(&soft);
        assert!(soft.eval(0.3) > 0.4, "{:?}", soft.pts);
        // Mano pesada -> curva dura.
        let hard = propose_curve(&ramp(0.4, 1.0), 4).unwrap();
        assert_safe(&hard);
        assert!(hard.eval(0.5) < 0.35, "{:?}", hard.pts);
        // Uso uniforme de todo el rango -> casi lineal.
        let even = propose_curve(&ramp(0.0, 1.0), 4).unwrap();
        assert_safe(&even);
        assert!((0..=10).all(|i| (even.eval(i as f32 / 10.0) - i as f32 / 10.0).abs() < 0.05));
        assert!(serde_json::to_string(&soft).unwrap().len() < 512);
    }

    #[test]
    fn calibration_bounds_extreme_data() {
        // Dos grupos muy estrechos: sin escalones ni zonas planas.
        let h = hist_of((0..600).map(|i| if i % 2 == 0 { 0.2 } else { 0.8 }));
        assert_safe(&propose_curve(&h, 4).unwrap());
        let h = hist_of((0..600).map(|i| if i < 560 { 0.99 } else { 0.05 }));
        assert_safe(&propose_curve(&h, 4).unwrap());
    }

    #[test]
    fn softer_and_harder_are_monotonic_and_limited() {
        let soft = reshape(&Curve::linear(), 1.0 / STEP);
        let hard = reshape(&Curve::linear(), STEP);
        assert!(soft.eval(0.5) > 0.5 && hard.eval(0.5) < 0.5);
        let mut c = Curve::linear();
        for _ in 0..100 {
            c = reshape(&c, STEP);
        }
        assert!(c.eval(0.5) >= 0.1 && c.pts.len() == GRID + 1);
        assert!(c.pts.windows(2).all(|w| w[0][1] <= w[1][1]));
        assert_eq!((c.eval(0.0), c.eval(1.0)), (0.0, 1.0));
    }

    /// Un frame sin ventana del sistema: entrada del lápiz, ventana y lienzo, como en `update`.
    fn frame(app: &mut OniriApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            app.poll_pen(ctx);
            app.handle_shortcuts(ctx);
            app.pen_window(ctx);
            app.canvas(ctx);
        });
    }

    /// Eventos que emite egui-winit para el lápiz: `Touch` más el puntero emulado.
    fn pen_event(pos: Pos2, phase: egui::TouchPhase) -> Vec<egui::Event> {
        let mut out = vec![egui::Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(7),
            phase,
            pos,
            force: Some(0.5),
        }];
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        match phase {
            egui::TouchPhase::Start => out.extend([egui::Event::PointerMoved(pos), button(true)]),
            egui::TouchPhase::Move => out.push(egui::Event::PointerMoved(pos)),
            _ => out.extend([button(false), egui::Event::PointerGone]),
        }
        out
    }

    fn drag(app: &mut OniriApp, ctx: &egui::Context, from: Pos2) {
        for k in 0..5 {
            let phase = match k {
                0 => egui::TouchPhase::Start,
                4 => egui::TouchPhase::End,
                _ => egui::TouchPhase::Move,
            };
            frame(app, ctx, pen_event(from + vec2(k as f32 * 8.0, 0.0), phase));
        }
    }

    #[test]
    fn open_window_isolates_canvas_input() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, crate::appearance::Appearance::default());
        app.open_pen_dialog();
        for _ in 0..4 {
            frame(&mut app, &ctx, Vec::new());
        }
        let pad = app.ui.pen.dialog.as_ref().unwrap().pad_rect;
        assert!(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0)).contains_rect(pad), "{pad:?}");
        // Dentro de la zona de prueba: solo dibuja en la ventana.
        drag(&mut app, &ctx, pad.center());
        assert!(!app.doc.is_stroking() && !app.doc.can_undo());
        assert!(app.ui.pen.dialog.as_ref().unwrap().pad.len() >= 3);

        // Sobre el lienzo fuera de la ventana, y atajos de herramienta: ignorados.
        let outside = Pos2::new(app.last_canvas_rect.left() + 40.0, app.last_canvas_rect.center().y);
        assert!(!ctx.layer_id_at(outside).is_some_and(|l| l.order == egui::Order::Middle));
        drag(&mut app, &ctx, outside);
        assert!(!app.doc.is_stroking() && !app.doc.can_undo());
        let key = egui::Event::Key { key: egui::Key::E, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
        let tool = app.tool_mode;
        frame(&mut app, &ctx, vec![key]);
        assert!(app.tool_mode == tool);

        // Cancelar restaura; ya cerrada, el mismo gesto sí pinta (control de la prueba).
        app.pen_settings.use_tilt = false;
        app.close_pen_dialog(false);
        assert!(app.pen_settings.use_tilt);
        frame(&mut app, &ctx, Vec::new());
        let center = app.last_canvas_rect.center();
        drag(&mut app, &ctx, center);
        assert!(app.doc.can_undo());
    }

    #[test]
    fn mouse_coupled_wintab_stroke_uses_pen_pressure_not_constant_one() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, crate::appearance::Appearance::default());
        app.open_pen_dialog();
        for _ in 0..4 {
            frame(&mut app, &ctx, Vec::new());
        }
        let pad = app.ui.pen.dialog.as_ref().unwrap().pad_rect;
        let mouse_ev = |pos: Pos2, phase: u8| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            match phase {
                0 => vec![egui::Event::PointerMoved(pos), button(true)],
                1 => vec![egui::Event::PointerMoved(pos)],
                _ => vec![button(false), egui::Event::PointerGone],
            }
        };
        let pressures = [0.22_f32, 0.35, 0.58, 0.81, 0.40];
        for (k, &p) in pressures.iter().enumerate() {
            pen::push_test_entry(pen::PenEntry {
                pointer_id: pen::WINTAB_POINTER_ID,
                sample: pen::PenSample { pressure: p, in_contact: true, ..Default::default() },
            });
            let phase = if k == 0 { 0 } else if k + 1 == pressures.len() { 2 } else { 1 };
            frame(&mut app, &ctx, mouse_ev(pad.center() + vec2(k as f32 * 6.0, 0.0), phase));
        }
        let d = app.ui.pen.dialog.as_ref().unwrap();
        assert!(
            d.pad.iter().any(|pt| pt.pen && pt.raw < 0.9),
            "expected variable pen pressure in test pad: {:?}",
            d.pad.iter().map(|pt| (pt.pen, pt.raw)).collect::<Vec<_>>()
        );
        assert!(d.samples() >= 3, "expected calibration histogram samples from Wintab mouse-coupled stroke, got {}", d.samples());

        // Control: cerrar y hacer un trazo solo de ratón (sin muestras nuevas y fuera de la ventana reciente).
        app.close_pen_dialog(true);
        app.pen_last_at = None;
        app.pen_live = None;
        frame(&mut app, &ctx, Vec::new());
        let center = app.last_canvas_rect.center();
        for k in 0..4 {
            let phase = if k == 0 { 0 } else if k == 3 { 2 } else { 1 };
            frame(&mut app, &ctx, mouse_ev(center + vec2(k as f32 * 6.0, 0.0), phase));
        }
        assert!(!app.pen_stroke.pen_mouse);
        assert!(app.doc.can_undo());

        // En el lienzo, un trazo Wintab acoplado al ratón usa la presión real y marca pen_mouse.
        pen::push_test_entry(pen::PenEntry {
            pointer_id: pen::WINTAB_POINTER_ID,
            sample: pen::PenSample { pressure: 0.25, in_contact: true, ..Default::default() },
        });
        frame(&mut app, &ctx, mouse_ev(center + vec2(0.0, 20.0), 0));
        assert!(app.pen_stroke.pen_mouse);
        assert!((app.pen_pressure - app.pen_settings.map_pressure(0.25)).abs() < 1e-4);
        frame(&mut app, &ctx, mouse_ev(center + vec2(12.0, 20.0), 2));
    }
}
