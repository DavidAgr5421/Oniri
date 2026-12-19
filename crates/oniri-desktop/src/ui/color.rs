//! Sección de color del dock izquierdo: círculo HSV, sliders RGB/HSV y muestras.
#![allow(unused_imports)]
use super::prelude::*;
use egui::{
    epaint::Mesh, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Vec2,
};

const RING_THICK: f32 = 14.0;
const SQ_RES: usize = 64;
const MAX_RECENT: usize = 12;
/// Alto mínimo del cuerpo (para que cambiar de pestaña no haga saltar el layout).
const BODY_MIN_H: f32 = 172.0;

/// Paleta por defecto (pasteles + neutros).
const DEFAULT_PALETTE: [u32; 24] = [
    0xA78BFA, 0xC4B5FD, 0x8B5CF6, 0xDDD6FE, // violetas
    0x93C5FD, 0xA5B4FC, 0x60A5FA, 0x3B82F6, 0xBAE6FD, // azules
    0xF9A8D4, 0xF48FB1, 0xF472B6, 0xFBCFE8, // rosas
    0x86EFAC, 0x99F6E4, // menta
    0xFDBA74, 0xFCA5A5, 0xFDE68A, // durazno
    0x1E1B2E, 0x4B4863, 0x8E8AA8, 0xD4D2E3, 0xF4F1FA, 0xFFFFFF, // neutros
];

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Circle,
    Rgb,
    Swatches,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Ring,
    Square,
}

/// Estado del selector de color.
#[derive(Default)]
pub(crate) struct ColorUi {
    tab: Tab,
    /// Fuente de verdad mientras se arrastra (h,s,v en 0..1).
    h: f32,
    s: f32,
    v: f32,
    /// Último color que escribimos/sincronizamos en `brush_color`.
    synced: [f32; 3],
    ring_tex: Option<(usize, TextureHandle)>,
    sq_tex: Option<(f32, TextureHandle)>,
    hex: String,
    hex_focus: bool,
    /// Hay una interacción en curso con cambios pendientes de "commit".
    dirty: bool,
    zone: Option<Zone>,
    circle_active: bool,
}

// ---------------------------------------------------------------------------
// Conversión de color
// ---------------------------------------------------------------------------

/// HSV (todo 0..1) -> RGB (0..1).
pub(crate) fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let (s, v) = (s.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match (i as i32).rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// RGB (0..1) -> HSV (0..1). El matiz es 0 si el color es gris.
pub(crate) fn rgb_to_hsv(rgb: [f32; 3]) -> (f32, f32, f32) {
    let [r, g, b] = rgb;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= 1e-6 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    let s = if max <= 1e-6 { 0.0 } else { d / max };
    (h, s, max)
}

fn to_u8(rgb: [f32; 3]) -> [u8; 3] {
    [0, 1, 2].map(|i| (rgb[i].clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn c32(rgb: [f32; 3]) -> Color32 {
    let [r, g, b] = to_u8(rgb);
    Color32::from_rgb(r, g, b)
}

fn from_hex_u32(x: u32) -> [f32; 3] {
    [(x >> 16) & 0xFF, (x >> 8) & 0xFF, x & 0xFF].map(|c| c as f32 / 255.0).try_into().unwrap()
}

pub(crate) fn to_hex(rgb: [f32; 3]) -> String {
    let [r, g, b] = to_u8(rgb);
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Acepta `#RRGGBB`, `RRGGBB`, `#RGB` y `RGB`.
pub(crate) fn parse_hex(text: &str) -> Option<[f32; 3]> {
    let t = text.trim().trim_start_matches('#');
    if !t.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = match t.len() {
        6 => u32::from_str_radix(t, 16).ok()?,
        3 => {
            let n = u32::from_str_radix(t, 16).ok()?;
            let (r, g, b) = ((n >> 8) & 0xF, (n >> 4) & 0xF, n & 0xF);
            (r * 17) << 16 | (g * 17) << 8 | (b * 17)
        }
        _ => return None,
    };
    Some(from_hex_u32(v))
}

// ---------------------------------------------------------------------------
// Texturas cacheadas
// ---------------------------------------------------------------------------

fn make_ring_image(px: usize, thick_px: f32) -> ColorImage {
    let mut img = ColorImage::new([px, px], Color32::TRANSPARENT);
    let c = px as f32 / 2.0;
    let r_out = c;
    let r_in = c - thick_px;
    for y in 0..px {
        for x in 0..px {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let d = (dx * dx + dy * dy).sqrt();
            let a = (r_out - d + 0.5).clamp(0.0, 1.0) * (d - r_in + 0.5).clamp(0.0, 1.0);
            if a <= 0.0 {
                continue;
            }
            let h = dy.atan2(dx) / std::f32::consts::TAU;
            let [r, g, b] = to_u8(hsv_to_rgb(h, 1.0, 1.0));
            img.pixels[y * px + x] = Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0) as u8);
        }
    }
    img
}

fn make_square_image(h: f32) -> ColorImage {
    let mut img = ColorImage::new([SQ_RES, SQ_RES], Color32::BLACK);
    let n = (SQ_RES - 1) as f32;
    for y in 0..SQ_RES {
        for x in 0..SQ_RES {
            img.pixels[y * SQ_RES + x] = c32(hsv_to_rgb(h, x as f32 / n, 1.0 - y as f32 / n));
        }
    }
    img
}

// ---------------------------------------------------------------------------
// Widgets auxiliares
// ---------------------------------------------------------------------------

/// Marcador con doble contorno (visible sobre cualquier color).
fn marker(p: &egui::Painter, c: Pos2, r: f32, fill: Option<Color32>) {
    if let Some(f) = fill {
        p.circle_filled(c, r, f);
    }
    p.circle_stroke(c, r, Stroke::new(3.0, Color32::from_black_alpha(160)));
    p.circle_stroke(c, r, Stroke::new(1.5, Color32::WHITE));
}

/// Pista con degradado (malla) y asa. Devuelve (nuevo valor, soltado).
fn gradient_track(ui: &mut egui::Ui, width: f32, t: f32, color_at: &dyn Fn(f32) -> Color32) -> (Option<f32>, bool) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width.max(20.0), 14.0), Sense::click_and_drag());
    let mut new = None;
    if resp.is_pointer_button_down_on() {
        if let Some(p) = resp.interact_pointer_pos() {
            new = Some(((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
        }
    }
    let released = resp.drag_stopped() || resp.clicked();
    let t = new.unwrap_or(t).clamp(0.0, 1.0);
    if ui.is_rect_visible(rect) {
        let track = rect.shrink2(Vec2::new(0.0, 3.0));
        let n = 32;
        let mut mesh = Mesh::default();
        for i in 0..=n {
            let u = i as f32 / n as f32;
            let x = track.left() + u * track.width();
            let c = color_at(u);
            mesh.colored_vertex(Pos2::new(x, track.top()), c);
            mesh.colored_vertex(Pos2::new(x, track.bottom()), c);
        }
        for i in 0..n as u32 {
            let a = 2 * i;
            mesh.add_triangle(a, a + 1, a + 2);
            mesh.add_triangle(a + 1, a + 3, a + 2);
        }
        let p = ui.painter();
        p.add(Shape::mesh(mesh));
        p.rect_stroke(track, CornerRadius::same(2), Stroke::new(1.0, pal::BORDER()), StrokeKind::Inside);
        marker(p, Pos2::new(track.left() + t * track.width(), rect.center().y), 5.5, Some(color_at(t)));
    }
    (new, released)
}

/// Fila: etiqueta + pista + DragValue. `t` normalizado; `max` es el rango mostrado.
/// Devuelve (nuevo t, commit).
fn slider_row(
    ui: &mut egui::Ui,
    label: &str,
    t: f32,
    max: f32,
    color_at: &dyn Fn(f32) -> Color32,
) -> (Option<f32>, bool) {
    let mut out = None;
    let mut commit = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let avail = ui.available_width();
        ui.add_sized(
            [10.0, 18.0],
            egui::Label::new(egui::RichText::new(label).size(10.5).color(pal::TEXT_DIM())),
        );
        let track_w = avail - 10.0 - 46.0 - 12.0;
        let (n, rel) = gradient_track(ui, track_w, t, color_at);
        if n.is_some() {
            out = n;
        }
        commit |= rel;
        let mut disp = out.unwrap_or(t) * max;
        let r = ui.add_sized(
            [46.0, 18.0],
            egui::DragValue::new(&mut disp).range(0.0..=max).speed(max / 255.0).max_decimals(0),
        );
        if r.changed() {
            out = Some((disp / max).clamp(0.0, 1.0));
        }
        commit |= r.drag_stopped() || r.lost_focus();
    });
    (out, commit)
}

fn swatch(ui: &mut egui::Ui, rgb: [f32; 3], selected: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
    let stroke = if selected {
        Stroke::new(1.5, pal::ACCENT_PURPLE())
    } else if resp.hovered() {
        Stroke::new(1.0, pal::ACCENT_LAVENDER())
    } else {
        Stroke::new(1.0, pal::BORDER())
    };
    let r = CornerRadius::same(3);
    ui.painter().rect_filled(rect, r, c32(rgb));
    ui.painter().rect_stroke(rect, r, stroke, StrokeKind::Inside);
    resp.on_hover_text(to_hex(rgb))
}

fn swatch_grid(ui: &mut egui::Ui, colors: &[[f32; 3]], current: [f32; 3]) -> Option<[f32; 3]> {
    let mut picked = None;
    let cur = to_u8(current);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(4.0);
        for &c in colors {
            if swatch(ui, c, to_u8(c) == cur).clicked() {
                picked = Some(c);
            }
        }
    });
    picked
}

// ---------------------------------------------------------------------------
// Lógica
// ---------------------------------------------------------------------------

struct Cx<'a> {
    st: &'a mut ColorUi,
    col: &'a mut [f32; 3],
    recent: &'a mut Vec<[f32; 3]>,
    /// Ranura transparente: elegir un color la desactiva.
    transparent: &'a mut bool,
}

impl Cx<'_> {
    fn set_hsv(&mut self, h: f32, s: f32, v: f32) {
        self.st.h = h.rem_euclid(1.0);
        self.st.s = s.clamp(0.0, 1.0);
        self.st.v = v.clamp(0.0, 1.0);
        *self.col = hsv_to_rgb(self.st.h, self.st.s, self.st.v);
        *self.transparent = false;
        self.st.synced = *self.col;
        self.st.dirty = true;
    }

    fn set_rgb(&mut self, rgb: [f32; 3]) {
        self.adopt(rgb);
        *self.col = rgb;
        *self.transparent = false;
        self.st.synced = rgb;
        self.st.dirty = true;
    }

    /// Actualiza h,s,v desde un RGB conservando matiz/saturación si son indefinidos.
    fn adopt(&mut self, rgb: [f32; 3]) {
        let (h, s, v) = rgb_to_hsv(rgb);
        if s > 1e-4 && v > 1e-4 {
            self.st.h = h;
        }
        if v > 1e-4 {
            self.st.s = s;
        }
        self.st.v = v;
    }

    /// Guarda el color actual en recientes (al confirmar un cambio).
    fn commit(&mut self) {
        self.st.dirty = false;
        let cur = to_u8(*self.col);
        self.recent.retain(|c| to_u8(*c) != cur);
        self.recent.insert(0, *self.col);
        self.recent.truncate(MAX_RECENT);
    }

    fn pick(&mut self, rgb: [f32; 3]) {
        self.set_rgb(rgb);
        self.commit();
    }
}

fn circle_tab(cx: &mut Cx, ui: &mut egui::Ui) {
    let avail = ui.available_width();
    let side = avail.min(BODY_MIN_H).floor();
    let (full, resp) = ui.allocate_exact_size(Vec2::new(avail, side), Sense::click_and_drag());
    let rect = Rect::from_center_size(full.center(), Vec2::splat(side));
    let center = rect.center();
    let r_out = side / 2.0;
    let r_in = r_out - RING_THICK;
    let half = (r_in - 3.0) / std::f32::consts::SQRT_2;
    let sq = Rect::from_center_size(center, Vec2::splat(half * 2.0));

    // Interacción.
    if resp.is_pointer_button_down_on() {
        if let Some(p) = resp.interact_pointer_pos() {
            let zone = *cx.st.zone.get_or_insert_with(|| if sq.expand(2.0).contains(p) { Zone::Square } else { Zone::Ring });
            match zone {
                Zone::Ring => {
                    let h = (p.y - center.y).atan2(p.x - center.x) / std::f32::consts::TAU;
                    let (s, v) = (cx.st.s, cx.st.v);
                    cx.set_hsv(h, s, v);
                }
                Zone::Square => {
                    let s = (p.x - sq.left()) / sq.width();
                    let v = 1.0 - (p.y - sq.top()) / sq.height();
                    let h = cx.st.h;
                    cx.set_hsv(h, s, v);
                }
            }
            cx.st.circle_active = true;
        }
    } else if cx.st.circle_active {
        cx.st.circle_active = false;
        cx.st.zone = None;
        if cx.st.dirty {
            cx.commit();
        }
    }

    if !ui.is_rect_visible(full) {
        return;
    }

    // Texturas cacheadas.
    let ppp = ui.ctx().pixels_per_point();
    let px = ((side * ppp).round() as usize).max(8);
    if cx.st.ring_tex.as_ref().map(|(p, _)| *p) != Some(px) {
        let img = make_ring_image(px, RING_THICK * ppp);
        let tex = ui.ctx().load_texture("oniri_color_ring", img, TextureOptions::LINEAR);
        cx.st.ring_tex = Some((px, tex));
    }
    let h = cx.st.h;
    match &mut cx.st.sq_tex {
        Some((th, tex)) => {
            if (*th - h).abs() > 1e-4 {
                tex.set(make_square_image(h), TextureOptions::LINEAR);
                *th = h;
            }
        }
        none => {
            let tex = ui.ctx().load_texture("oniri_color_sq", make_square_image(h), TextureOptions::LINEAR);
            *none = Some((h, tex));
        }
    }

    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let p = ui.painter();
    if let Some((_, t)) = &cx.st.ring_tex {
        p.image(t.id(), rect, uv, Color32::WHITE);
        p.circle_stroke(center, r_out - 0.5, Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.8)));
        p.circle_stroke(center, r_in + 0.5, Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.6)));
    }
    if let Some((_, t)) = &cx.st.sq_tex {
        p.image(t.id(), sq, uv, Color32::WHITE);
    }
    p.rect_stroke(sq, CornerRadius::same(1), Stroke::new(1.0, pal::BORDER()), StrokeKind::Outside);

    // Marcadores.
    let ang = cx.st.h * std::f32::consts::TAU;
    let rm = r_out - RING_THICK / 2.0;
    let hue_c = c32(hsv_to_rgb(cx.st.h, 1.0, 1.0));
    marker(p, center + Vec2::angled(ang) * rm, RING_THICK / 2.0 - 1.5, Some(hue_c));
    let sp = Pos2::new(sq.left() + cx.st.s * sq.width(), sq.top() + (1.0 - cx.st.v) * sq.height());
    marker(p, sp, 5.0, Some(c32(*cx.col)));
}

fn rgb_tab(cx: &mut Cx, ui: &mut egui::Ui) {
    let rgb = *cx.col;
    let names = ["R", "G", "B"];
    for i in 0..3 {
        let at = move |t: f32| {
            let mut c = rgb;
            c[i] = t;
            c32(c)
        };
        let (n, commit) = slider_row(ui, names[i], rgb[i], 255.0, &at);
        if let Some(t) = n {
            let mut c = *cx.col;
            c[i] = t;
            cx.set_rgb(c);
        }
        if commit && cx.st.dirty {
            cx.commit();
        }
    }
    ui.add_space(4.0);
    let (h, s, v) = (cx.st.h, cx.st.s, cx.st.v);
    let rows: [(&str, f32, f32, Box<dyn Fn(f32) -> Color32>); 3] = [
        ("H", h, 360.0, Box::new(move |t| c32(hsv_to_rgb(t, 1.0, 1.0)))),
        ("S", s, 100.0, Box::new(move |t| c32(hsv_to_rgb(h, t, v.max(0.3))))),
        ("V", v, 100.0, Box::new(move |t| c32(hsv_to_rgb(h, s, t)))),
    ];
    for (i, (name, val, max, at)) in rows.iter().enumerate() {
        let (n, commit) = slider_row(ui, name, *val, *max, at.as_ref());
        if let Some(t) = n {
            match i {
                0 => cx.set_hsv(t, s, v),
                1 => cx.set_hsv(h, t, v),
                _ => cx.set_hsv(h, s, t),
            }
        }
        if commit && cx.st.dirty {
            cx.commit();
        }
    }
}

fn swatches_tab(cx: &mut Cx, ui: &mut egui::Ui) {
    let colors: Vec<[f32; 3]> = DEFAULT_PALETTE.iter().map(|&x| from_hex_u32(x)).collect();
    if let Some(c) = swatch_grid(ui, &colors, *cx.col) {
        cx.pick(c);
    }
}

fn tab_row(st: &mut ColorUi, ui: &mut egui::Ui) {
    let idx = match st.tab {
        Tab::Circle => 0,
        Tab::Rgb => 1,
        Tab::Swatches => 2,
    };
    if let Some(pick) = super::widgets::segmented_tabs(ui, &["Círculo", "RGB", "Muestras"], idx) {
        st.tab = match pick {
            0 => Tab::Circle,
            1 => Tab::Rgb,
            _ => Tab::Swatches,
        };
    }
}

/// Devuelve `true` si se pidió intercambiar colores (clic en el chip secundario).
fn chips_and_hex(cx: &mut Cx, secondary: [f32; 3], ui: &mut egui::Ui) -> bool {
    let mut swap = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let r = CornerRadius::same(4);
        // Chip actual.
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(30.0, 24.0), Sense::hover());
        let transparent = *cx.transparent;
        if transparent {
            super::rail::paint_checker(ui.painter(), rect, 6.0);
        } else {
            ui.painter().rect_filled(rect, r, c32(*cx.col));
        }
        ui.painter().rect_stroke(rect, r, Stroke::new(1.0, pal::ACTIVE_BORDER()), StrokeKind::Inside);
        resp.on_hover_text(if transparent { "Color actual: transparente (C)" } else { "Color actual" });
        // Chip secundario (clic = intercambiar).
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(30.0, 24.0), Sense::click());
        ui.painter().rect_filled(rect, r, c32(secondary));
        let sc = if resp.hovered() { pal::ACCENT_LAVENDER() } else { pal::BORDER() };
        ui.painter().rect_stroke(rect, r, Stroke::new(1.0, sc), StrokeKind::Inside);
        if resp.on_hover_text("Color secundario (clic: intercambiar, X)").clicked() {
            swap = true;
        }

        // Hex.
        if !cx.st.hex_focus {
            cx.st.hex = to_hex(*cx.col);
        }
        let edit = egui::TextEdit::singleline(&mut cx.st.hex)
            .font(FontId::monospace(12.0))
            .char_limit(7)
            .desired_width(62.0)
            .background_color(pal::BG_INPUT())
            .text_color(pal::TEXT());
        let resp = ui.add(edit);
        cx.st.hex_focus = resp.has_focus();
        if resp.lost_focus() {
            let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
            if enter {
                if let Some(c) = parse_hex(&cx.st.hex.clone()) {
                    cx.pick(c);
                }
            }
            cx.st.hex = to_hex(*cx.col);
        }
        // Botón compacto para copiar el código hexadecimal.
        if ui.small_button("Copiar").on_hover_text("Copiar código #HEX al portapapeles").clicked() {
            ui.ctx().copy_text(to_hex(*cx.col));
        }
    });
    swap
}

/// Tira de 7 tonos (3 sombras → color activo → 3 luces) estilo CSP/Procreate para sombreado rápido.
fn value_strip(cx: &mut Cx, ui: &mut egui::Ui) {
    let (h, s, v) = (cx.st.h, cx.st.s, cx.st.v);
    let steps = [-0.42_f32, -0.28, -0.14, 0.0, 0.14, 0.28, 0.42];
    let avail = ui.available_width().max(80.0);
    let sw = ((avail - 2.0 * (steps.len() - 1) as f32) / steps.len() as f32).floor().max(12.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
        for d in steps {
            let nv = (v + d).clamp(0.04, 1.0);
            let ns = if d < 0.0 { (s + (-d) * 0.25).clamp(0.0, 1.0) } else { (s - d * 0.35).clamp(0.0, 1.0) };
            let col = if d == 0.0 { *cx.col } else { hsv_to_rgb(h, ns, nv) };
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(sw, 14.0), Sense::click());
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(2), c32(col));
            let stroke = if d == 0.0 {
                Stroke::new(1.5_f32, pal::TEXT())
            } else if resp.hovered() {
                Stroke::new(1.2_f32, pal::ACCENT_LAVENDER())
            } else {
                Stroke::new(0.8_f32, pal::BORDER().gamma_multiply(0.8))
            };
            p.rect_stroke(rect, CornerRadius::same(2), stroke, StrokeKind::Inside);
            if resp.on_hover_text(to_hex(col)).clicked() && d != 0.0 {
                cx.pick(col);
            }
        }
    });
}

fn recents(cx: &mut Cx, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("RECIENTES").size(10.0).strong().color(pal::TEXT_DIM()).extra_letter_spacing(0.8));
        if !cx.recent.is_empty() {
            super::widgets::pill_badge(ui, &format!("{}", cx.recent.len()), pal::TEXT_DIM(), pal::BG_INPUT());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Limpiar").clicked() {
                    cx.recent.clear();
                }
            });
        }
    });
    if cx.recent.is_empty() {
        ui.label(egui::RichText::new("Sin colores recientes").size(10.5).color(pal::TEXT_DIM()));
        return;
    }
    let list: Vec<[f32; 3]> = cx.recent.iter().take(MAX_RECENT).copied().collect();
    if let Some(c) = swatch_grid(ui, &list, *cx.col) {
        cx.pick(c);
    }
}

impl OniriApp {
    /// Dibuja la sección de color dentro del dock.
    pub(crate) fn color_section(&mut self, ui: &mut egui::Ui) {
        let Self { brush_color, secondary_color, recent_colors, transparent_ink, ui: uis, .. } = &mut *self;
        let mut cx = Cx { st: &mut uis.color, col: brush_color, recent: recent_colors, transparent: transparent_ink };

        // Resincroniza si el color cambió desde fuera (cuentagotas, etc.).
        if *cx.col != cx.st.synced {
            let c = *cx.col;
            cx.adopt(c);
            cx.st.synced = c;
        }

        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        tab_row(cx.st, ui);
        let top = ui.cursor().top();
        match cx.st.tab {
            Tab::Circle => circle_tab(&mut cx, ui),
            Tab::Rgb => rgb_tab(&mut cx, ui),
            Tab::Swatches => swatches_tab(&mut cx, ui),
        }
        let used = ui.cursor().top() - top;
        if used < BODY_MIN_H {
            ui.add_space(BODY_MIN_H - used);
        }
        let swap = chips_and_hex(&mut cx, *secondary_color, ui);
        value_strip(&mut cx, ui);
        recents(&mut cx, ui);
        if swap {
            cx.st.dirty = false;
            self.swap_colors();
            self.push_recent_color();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-4)
    }

    #[test]
    fn hsv_known_values() {
        assert!(close(hsv_to_rgb(0.0, 1.0, 1.0), [1.0, 0.0, 0.0]));
        assert!(close(hsv_to_rgb(1.0 / 3.0, 1.0, 1.0), [0.0, 1.0, 0.0]));
        assert!(close(hsv_to_rgb(2.0 / 3.0, 1.0, 1.0), [0.0, 0.0, 1.0]));
        assert!(close(hsv_to_rgb(0.5, 0.0, 0.5), [0.5, 0.5, 0.5]));
        let (h, s, v) = rgb_to_hsv([0.0, 0.0, 0.0]);
        assert_eq!((h, s, v), (0.0, 0.0, 0.0));
    }

    #[test]
    fn hsv_roundtrip() {
        for i in 0..=10 {
            for j in 0..=10 {
                for k in 1..=10 {
                    let (h, s, v) = (i as f32 / 11.0, j as f32 / 10.0, k as f32 / 10.0);
                    let rgb = hsv_to_rgb(h, s, v);
                    let (h2, s2, v2) = rgb_to_hsv(rgb);
                    assert!(close(hsv_to_rgb(h2, s2, v2), rgb));
                    assert!((v - v2).abs() < 1e-4);
                    if s > 0.0 {
                        assert!((s - s2).abs() < 1e-4);
                    }
                }
            }
        }
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(to_hex(parse_hex("#1E1B2E").unwrap()), "#1E1B2E");
        assert_eq!(to_hex(parse_hex("a78bfa").unwrap()), "#A78BFA");
        assert_eq!(to_hex(parse_hex("#fff").unwrap()), "#FFFFFF");
        assert!(parse_hex("#12345").is_none());
        assert!(parse_hex("#GGGGGG").is_none());
        assert!(parse_hex("").is_none());
        assert!(parse_hex("#1234567").is_none());
    }
}
