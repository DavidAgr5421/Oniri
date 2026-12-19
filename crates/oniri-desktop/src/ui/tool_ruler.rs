//! Herramienta Regla (ToolMode::Ruler): lineal, simetría, perspectiva, paralelas, radiales y círculo
//! concéntrico. La geometría y el ajuste viven en `document/ruler.rs`; aquí está la UI, la
//! superposición y los ganchos del trazo (ver "Ganchos del pincel" más abajo).
use super::rail::{Glyph, ToolIcon};
use super::subtool_cfg::{subtool_list, subtool_row_icon};
use super::widgets;
use super::prelude::*;
use crate::brush;
use crate::document::ruler::{Ruler, RulerKind, SymCfg};
use crate::document::{rect_union, Rect};
use egui::{pos2, vec2, Color32, Pos2, Stroke};

const VIOLET: Color32 = Color32::from_rgb(206, 78, 255);
const HANDLE_R: f32 = 10.0;

/// Seguimiento de una copia simétrica del trazo en curso.
struct Track {
    last: Pos2,
    press: f32,
    dist: f32,
}

pub(crate) struct RulerUi {
    /// Subherramienta activa (tipo de regla a crear).
    kind: RulerKind,
    /// Valores por defecto para reglas nuevas.
    new_lines: u32,
    new_mirror: bool,
    new_vps: usize,
    new_grid: bool,
    /// Creación en curso: inicio y posición actual (documento).
    creating: Option<(Pos2, Pos2)>,
    /// Asa arrastrada: (regla, asa).
    drag: Option<(usize, usize)>,
    // --- estado del trazo en curso ---
    start: Pos2,
    snap: crate::document::ruler::Snap,
    sym: Option<SymCfg>,
    mirrors: Vec<Track>,
}

impl RulerUi {
    /// Al cambiar de documento (se conservan las preferencias).
    pub(super) fn reset_document(&mut self) {
        (self.creating, self.drag, self.sym) = (None, None, None);
        self.snap = Default::default();
        self.mirrors.clear();
    }
}

impl Default for RulerUi {
    fn default() -> Self {
        Self {
            kind: RulerKind::Linear,
            new_lines: 2,
            new_mirror: true,
            new_vps: 1,
            new_grid: false,
            creating: None,
            drag: None,
            start: Pos2::ZERO,
            snap: Default::default(),
            sym: None,
            mirrors: Vec::new(),
        }
    }
}

/// Ajusta `b` a pasos de 45° respecto a `a`.
fn snap45(a: Pos2, b: Pos2) -> Pos2 {
    let v = b - a;
    let l = v.length();
    if l < 1e-3 {
        return b;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let ang = (v.y.atan2(v.x) / step).round() * step;
    a + vec2(ang.cos(), ang.sin()) * l
}

fn set_vp_count(r: &mut Ruler, n: usize) {
    let n = n.clamp(1, 3);
    while r.pts.len() < n {
        let a = r.pts[0];
        let b = if r.pts.len() >= 2 { r.pts[1] } else { a + vec2(800.0, 0.0) };
        if r.pts.len() == 1 {
            r.pts.push(b);
        } else {
            let m = a.lerp(b, 0.5);
            let d = b - a;
            r.pts.push(m + vec2(-d.y, d.x) * 0.8);
        }
    }
    r.pts.truncate(n);
}

/// Fila "Líneas" de la regla de simetría.
fn lines_slider(ui: &mut egui::Ui, lines: &mut u32) {
    let mut n = *lines as i32;
    if widgets::int_slider(ui, "Líneas", &mut n, 2..=16, "").changed() {
        *lines = n.clamp(2, 16) as u32;
    }
}

/// Fila "Puntos de fuga" (1 a 3).
fn vp_row(ui: &mut egui::Ui, n: &mut usize) {
    let picked = widgets::field(ui, "Puntos de fuga", |ui| widgets::segmented(ui, &["1", "2", "3"], n.wrapping_sub(1)));
    if let Some(i) = picked {
        *n = i + 1;
    }
}

/// Construye una regla de `kind` arrastrada de `a` a `b` (valores por defecto si es solo un clic).
fn make_ruler(ui: &RulerUi, a: Pos2, b: Pos2) -> Ruler {
    let short = a.distance(b) < 5.0;
    let mut r = match ui.kind {
        RulerKind::Linear => Ruler::new(RulerKind::Linear, vec![a, if short { a + vec2(200.0, 0.0) } else { b }]),
        RulerKind::Symmetry => Ruler::new(RulerKind::Symmetry, vec![a, if short { a + vec2(0.0, -100.0) } else { b }]),
        RulerKind::Parallel => Ruler::new(RulerKind::Parallel, vec![a, if short { a + vec2(200.0, 0.0) } else { b }]),
        RulerKind::Radial => Ruler::new(RulerKind::Radial, vec![a]),
        RulerKind::Circle => Ruler::new(RulerKind::Circle, vec![a]),
        RulerKind::Perspective => {
            let mut r = Ruler::new(RulerKind::Perspective, vec![a]);
            if ui.new_vps >= 2 {
                r.pts.push(if short { a + vec2(800.0, 0.0) } else { b });
            }
            if ui.new_vps >= 3 {
                let m = a.lerp(r.pts[1], 0.5);
                let d = r.pts[1] - a;
                r.pts.push(m + vec2(-d.y, d.x) * 0.8);
            }
            r
        }
    };
    r.lines = ui.new_lines;
    r.mirror = ui.new_mirror;
    r.grid = ui.new_grid;
    r
}

impl OniriApp {
    // =====================================================================================
    // Entrada
    // =====================================================================================

    /// Asa de regla bajo el puntero de pantalla `sp`: (regla, asa).
    fn ruler_hit(&self, cv: CanvasView, sp: Pos2) -> Option<(usize, usize)> {
        let set = &self.doc.rulers;
        let mut order: Vec<usize> = (0..set.rulers.len()).rev().collect();
        if let Some(s) = set.selected {
            if let Some(pos) = order.iter().position(|&i| i == s) {
                order.remove(pos);
                order.insert(0, s);
            }
        }
        for ri in order {
            for (hi, h) in set.rulers[ri].handles().into_iter().enumerate() {
                if self.to_screen(cv, h).distance(sp) <= HANDLE_R {
                    return Some((ri, hi));
                }
            }
        }
        None
    }

    /// Entrada sobre el lienzo cuando la herramienta está activa.
    pub(crate) fn ruler_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        let shift = ctx.input(|i| i.modifiers.shift);
        let primary = egui::PointerButton::Primary;

        if response.drag_started_by(primary) {
            let origin = ctx.input(|i| i.pointer.press_origin()).or(response.interact_pointer_pos());
            if let Some(sp) = origin {
                if let Some((ri, hi)) = self.ruler_hit(cv, sp) {
                    self.doc.rulers.selected = Some(ri);
                    self.ui.ruler.drag = Some((ri, hi));
                } else {
                    let d = self.to_doc(cv, sp);
                    self.doc.rulers.selected = None;
                    self.ui.ruler.creating = Some((d, d));
                }
            }
        }

        if response.dragged_by(primary) {
            if let Some(sp) = response.interact_pointer_pos() {
                let mut d = self.to_doc(cv, sp);
                if let Some((ri, hi)) = self.ui.ruler.drag {
                    if let Some(r) = self.doc.rulers.rulers.get_mut(ri) {
                        // Con Mayús, el asa de dirección salta a pasos de 45°.
                        if shift && hi == 1 && matches!(r.kind, RulerKind::Linear | RulerKind::Symmetry | RulerKind::Parallel) {
                            d = snap45(r.pts[0], d);
                        }
                        r.move_handle(hi, d);
                    }
                } else if let Some((a, _)) = self.ui.ruler.creating {
                    if shift && matches!(self.ui.ruler.kind, RulerKind::Linear | RulerKind::Symmetry | RulerKind::Parallel) {
                        d = snap45(a, d);
                    }
                    self.ui.ruler.creating = Some((a, d));
                }
            }
            ctx.request_repaint();
        }

        if response.drag_stopped_by(primary) {
            self.ui.ruler.drag = None;
            if let Some((a, b)) = self.ui.ruler.creating.take() {
                let r = make_ruler(&self.ui.ruler, a, b);
                self.doc.rulers.add(r);
            }
        }

        if response.clicked_by(primary) {
            if let Some(sp) = response.interact_pointer_pos() {
                if let Some((ri, _)) = self.ruler_hit(cv, sp) {
                    self.doc.rulers.selected = Some(ri);
                } else {
                    let d = self.to_doc(cv, sp);
                    let r = make_ruler(&self.ui.ruler, d, d);
                    self.doc.rulers.add(r);
                }
            }
        }
    }

    // =====================================================================================
    // Superposición
    // =====================================================================================

    /// Recta infinita (en documento) por `o` con dirección `d`, dibujada en pantalla.
    fn ruler_line(&self, painter: &egui::Painter, cv: CanvasView, o: Pos2, d: egui::Vec2, stroke: Stroke) {
        let s0 = self.to_screen(cv, o);
        let s1 = self.to_screen(cv, o + d);
        let v = s1 - s0;
        if v.length() < 1e-6 {
            return;
        }
        let v = v.normalized() * 6000.0;
        painter.line_segment([s0 - v, s0 + v], stroke);
    }

    /// Escala documento → pantalla (para radios de círculos).
    fn ruler_scale(&self, cv: CanvasView) -> f32 {
        self.to_screen(cv, pos2(0.0, 0.0)).distance(self.to_screen(cv, pos2(1.0, 0.0)))
    }

    fn draw_ruler(&self, painter: &egui::Painter, cv: CanvasView, r: &Ruler, selected: bool, handles: bool) {
        let a = if r.enabled { 1.0 } else { 0.35 };
        let main = Stroke::new(if selected { 2.0 } else { 1.5 }, VIOLET.gamma_multiply(a));
        let guide = Stroke::new(1.0, VIOLET.gamma_multiply(0.45 * a));
        let faint = Stroke::new(1.0, VIOLET.gamma_multiply(0.22 * a));
        let ang = |t: f32| vec2(t.cos(), t.sin());
        match r.kind {
            RulerKind::Linear if r.pts.len() == 2 => {
                self.ruler_line(painter, cv, r.pts[0], r.dir(), faint);
                painter.line_segment([self.to_screen(cv, r.pts[0]), self.to_screen(cv, r.pts[1])], main);
            }
            RulerKind::Symmetry => {
                if let Some(c) = r.sym_cfg().or_else(|| {
                    // Desactivada: se dibuja igualmente (atenuada).
                    let mut t = r.clone();
                    t.enabled = true;
                    t.sym_cfg()
                }) {
                    let (angles, full) = c.guide_angles();
                    for t in angles {
                        if full {
                            self.ruler_line(painter, cv, c.center, ang(t), main);
                        } else {
                            let s0 = self.to_screen(cv, c.center);
                            let s1 = self.to_screen(cv, c.center + ang(t));
                            let v = (s1 - s0).normalized() * 6000.0;
                            painter.line_segment([s0, s0 + v], main);
                        }
                    }
                }
            }
            RulerKind::Perspective => {
                let n = r.pts.len();
                let rays = if r.grid { 48 } else { 14 };
                for vp in &r.pts {
                    for k in 0..rays {
                        let t = k as f32 * std::f32::consts::PI / rays as f32 + 0.0001;
                        self.ruler_line(painter, cv, *vp, ang(t), if r.grid { faint } else { guide });
                    }
                }
                if n >= 2 {
                    self.ruler_line(painter, cv, r.pts[0], (r.pts[1] - r.pts[0]).normalized(), main);
                } else if n == 1 {
                    self.ruler_line(painter, cv, r.pts[0], vec2(1.0, 0.0), main);
                }
            }
            RulerKind::Parallel if r.pts.len() == 2 => {
                let d = r.dir();
                let nrm = vec2(-d.y, d.x);
                for k in 1..=10 {
                    let off = nrm * (k as f32 * 100.0);
                    self.ruler_line(painter, cv, r.pts[0] + off, d, faint);
                    self.ruler_line(painter, cv, r.pts[0] - off, d, faint);
                }
                self.ruler_line(painter, cv, r.pts[0], d, main);
            }
            RulerKind::Radial if !r.pts.is_empty() => {
                for k in 0..36 {
                    let t = k as f32 * std::f32::consts::TAU / 36.0;
                    let s0 = self.to_screen(cv, r.pts[0]);
                    let s1 = self.to_screen(cv, r.pts[0] + ang(t));
                    let v = (s1 - s0).normalized() * 6000.0;
                    painter.line_segment([s0, s0 + v], if k % 3 == 0 { guide } else { faint });
                }
            }
            RulerKind::Circle if !r.pts.is_empty() => {
                let c = self.to_screen(cv, r.pts[0]);
                let sc = self.ruler_scale(cv);
                for k in 1..=16 {
                    painter.circle_stroke(c, k as f32 * 100.0 * sc, if k % 4 == 0 { guide } else { faint });
                }
                painter.circle_stroke(c, 50.0 * sc, main);
            }
            _ => {}
        }
        if handles {
            for (i, h) in r.handles().into_iter().enumerate() {
                let s = self.to_screen(cv, h);
                let fill = if selected { VIOLET } else { Color32::from_rgb(30, 20, 40) };
                painter.circle_filled(s, if i == 0 && selected { 6.0 } else { 5.0 }, fill);
                painter.circle_stroke(s, 5.5, Stroke::new(1.5, Color32::WHITE));
            }
        }
    }

    /// Superposición sobre el lienzo (siempre se llama; dibuja solo si hace falta).
    pub(crate) fn ruler_overlay(&mut self, ctx: &egui::Context, painter: &egui::Painter, cv: CanvasView) {
        let active = self.tool_mode == ToolMode::Ruler;
        if self.doc.rulers.visible {
            for (i, r) in self.doc.rulers.rulers.iter().enumerate() {
                self.draw_ruler(painter, cv, r, self.doc.rulers.selected == Some(i), active);
            }
        }
        if active {
            if let Some((a, b)) = self.ui.ruler.creating {
                let r = make_ruler(&self.ui.ruler, a, b);
                self.draw_ruler(painter, cv, &r, true, true);
            }
        }
    }

    // =====================================================================================
    // Paneles
    // =====================================================================================

    /// Panel "Subherramientas".
    pub(crate) fn ruler_subtools(&mut self, ui: &mut egui::Ui) {
        subtool_list(ui, |ui| {
            for k in RulerKind::ALL {
                let glyph = if k == RulerKind::Circle { Glyph::Ellipse } else { Glyph::Ruler };
                if subtool_row_icon(ui, Some(ToolIcon::Local(glyph)), k.label(), self.ui.ruler.kind == k).clicked() {
                    self.ui.ruler.kind = k;
                }
            }
        });
    }

    /// Panel "Propiedad de herramienta".
    pub(crate) fn ruler_properties(&mut self, ui: &mut egui::Ui) {
        widgets::check(ui, &mut self.doc.rulers.visible, "Mostrar reglas");
        widgets::check(ui, &mut self.doc.rulers.snap, "Ajustar a regla");
        let sel = self.doc.rulers.selected.filter(|&i| i < self.doc.rulers.rulers.len());
        if let Some(i) = sel {
            let r = &mut self.doc.rulers.rulers[i];
            widgets::section(ui, r.kind.label());
            widgets::check(ui, &mut r.enabled, "Activa");
            match r.kind {
                RulerKind::Symmetry => {
                    lines_slider(ui, &mut r.lines);
                    widgets::check(ui, &mut r.mirror, "Simetría de línea");
                }
                RulerKind::Perspective => {
                    let mut n = r.pts.len();
                    vp_row(ui, &mut n);
                    if n != r.pts.len() {
                        set_vp_count(r, n);
                    }
                    widgets::check(ui, &mut r.grid, "Rejilla de guías");
                }
                _ => {}
            }
            if widgets::wide_button(ui, "Borrar regla  (Supr)").clicked() {
                self.doc.rulers.remove_selected();
            }
        } else {
            let u = &mut self.ui.ruler;
            widgets::section(ui, u.kind.label());
            match u.kind {
                RulerKind::Symmetry => {
                    lines_slider(ui, &mut u.new_lines);
                    widgets::check(ui, &mut u.new_mirror, "Simetría de línea");
                }
                RulerKind::Perspective => {
                    vp_row(ui, &mut u.new_vps);
                    widgets::check(ui, &mut u.new_grid, "Rejilla de guías");
                }
                _ => {}
            }
            widgets::hint(ui, "Arrastra sobre el lienzo para crear (Mayús: pasos de 45°).");
        }
        if !self.doc.rulers.rulers.is_empty() {
            widgets::separator(ui);
            if widgets::wide_button(ui, "Borrar todas las reglas").clicked() {
                self.doc.rulers.clear();
            }
        }
    }

    /// Menú "Regla".
    pub(crate) fn menu_ruler(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.doc.rulers.visible, "Mostrar reglas");
        ui.checkbox(&mut self.doc.rulers.snap, "Ajustar a regla  (Ctrl+Mayús+1)");
        ui.separator();
        for k in RulerKind::ALL {
            if ui.button(format!("Nueva: {}", k.label())).clicked() {
                self.ui.ruler.kind = k;
                self.tool_mode = ToolMode::Ruler;
                ui.close_menu();
            }
        }
        ui.separator();
        if ui.add_enabled(!self.doc.rulers.rulers.is_empty(), egui::Button::new("Borrar todas las reglas")).clicked() {
            self.doc.rulers.clear();
            ui.close_menu();
        }
    }

    /// Atajos propios (se llama cada frame si no se está escribiendo).
    pub(crate) fn ruler_shortcuts(&mut self, ctx: &egui::Context) {
        let ctrl_shift = egui::Modifiers { command: true, shift: true, ..Default::default() };
        if ctx.input_mut(|i| i.consume_key(ctrl_shift, egui::Key::Num1)) {
            self.doc.rulers.snap = !self.doc.rulers.snap;
            self.status_msg = if self.doc.rulers.snap { "Ajustar a regla: activado".into() } else { "Ajustar a regla: desactivado".into() };
        }
        if self.tool_mode == ToolMode::Ruler
            && self.doc.rulers.selected.is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete) || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace))
        {
            self.doc.rulers.remove_selected();
        }
    }

    // =====================================================================================
    // Ganchos del pincel (llamados desde main.rs: stroke_begin / stroke_move / stamp_emitted)
    // =====================================================================================

    /// Inicio de trazo en `p`: prepara el ajuste y la simetría. Devuelve el inicio (ajustado a la
    /// regla lineal si procede). Casi gratis cuando no hay reglas.
    pub(crate) fn ruler_begin_stroke(&mut self, p: Pos2) -> Pos2 {
        let u = &mut self.ui.ruler;
        u.mirrors.clear();
        u.sym = None;
        if self.doc.rulers.rulers.is_empty() {
            u.snap = Default::default();
            u.start = p;
            return p;
        }
        let (snap, start) = self.doc.rulers.begin_snap(p);
        u.snap = snap;
        u.start = start;
        u.sym = self.doc.rulers.active_symmetry();
        start
    }

    /// Ajusta una muestra del trazo (`start` = inicio del trazo).
    pub(crate) fn ruler_transform_point(&mut self, start: Pos2, cur: Pos2) -> Pos2 {
        self.ui.ruler.snap.apply(start, cur)
    }

    /// Igual que `ruler_transform_point` usando el inicio guardado por `ruler_begin_stroke`.
    pub(crate) fn ruler_snap(&mut self, cur: Pos2) -> Pos2 {
        let s = self.ui.ruler.start;
        self.ruler_transform_point(s, cur)
    }

    /// Copias simétricas de `p` (la primera es `p`); solo `p` si no hay simetría activa.
    pub(crate) fn ruler_symmetric_points(&self, p: Pos2) -> Vec<Pos2> {
        match self.doc.rulers.active_symmetry() {
            Some(c) => c.points(p),
            None => vec![p],
        }
    }

    /// Sello inicial de las copias simétricas (tras el sello del punto original).
    pub(crate) fn ruler_mirror_dab(&mut self, pos: Pos2, pressure: f32) {
        let Some(cfg) = self.ui.ruler.sym else { return };
        let pts = cfg.points(pos);
        self.ui.ruler.mirrors = pts[1..].iter().map(|&q| Track { last: q, press: pressure, dist: 0.0 }).collect();
        let mut dirty: Option<Rect> = None;
        {
            let engine = &mut self.stroke_tracker.engine;
            if let Some(mut c) = self.doc.stroke_canvas() {
                for q in &pts[1..] {
                    if let (_, Some(r)) = engine.add_lane(&mut c, *q, pressure) {
                        dirty = Some(rect_union(dirty, r));
                    }
                }
            }
        }
        if let Some(r) = dirty {
            self.doc.after_stamp(r);
        }
    }

    /// Segmentos de las copias simétricas para los puntos emitidos `(x, y, presión)*`.
    pub(crate) fn ruler_mirror_points(&mut self, points: &[f32]) {
        let Some(cfg) = self.ui.ruler.sym else { return };
        if self.ui.ruler.mirrors.is_empty() {
            return;
        }
        let mut dirty: Option<Rect> = None;
        {
            let engine = &mut self.stroke_tracker.engine;
            let tracks = &mut self.ui.ruler.mirrors;
            let Some(mut canvas) = self.doc.stroke_canvas() else { return };
            for p in points.chunks_exact(3) {
                let copies = cfg.points(pos2(p[0], p[1]));
                for (i, (t, q)) in tracks.iter_mut().zip(copies.iter().skip(1)).enumerate() {
                    // Cada copia es un carril del mismo motor: misma punta, rotación y efectores.
                    if let Some(r) = engine.move_lane(&mut canvas, i + 1, *q, p[2]) {
                        dirty = Some(rect_union(dirty, r));
                    }
                    t.last = *q;
                    t.press = p[2];
                }
            }
        }
        if let Some(r) = dirty {
            self.doc.after_stamp(r);
        }
    }
}
