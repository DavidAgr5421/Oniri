//! Oniri visual theme: minimalist dark UI with pastel purple/blue accents,
//! plus the onigiri logo (vector painter + CPU-rasterized window icon).
//! Palette and logo follow `assets/oniri_icon.png`.

use egui::{
    Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, TextStyle, Vec2, epaint::Shadow,
};

/// Tokens de color de la paleta activa (configurable en Ventana › Apariencia).
/// Cada token es una función: `palette::TEXT()`.
pub mod palette {
    pub use crate::appearance::palette_fns::*;
}

use palette::*;

/// Rutas de fuentes cargadas por última vez (evita reconstruir el atlas en cada cambio).
static LOADED_FONTS: std::sync::Mutex<Option<(Option<std::path::PathBuf>, Option<std::path::PathBuf>)>> =
    std::sync::Mutex::new(None);

/// Instala las fuentes del usuario si cambiaron. Devuelve un error legible si un
/// archivo no se pudo leer (se usa la fuente integrada en su lugar).
fn apply_fonts(ctx: &egui::Context, f: &crate::appearance::Fonts) -> Result<(), String> {
    let key = (f.ui_font.clone(), f.mono_font.clone());
    let mut loaded = LOADED_FONTS.lock().unwrap_or_else(|e| e.into_inner());
    if loaded.as_ref() == Some(&key) {
        return Ok(());
    }
    let mut defs = egui::FontDefinitions::default();
    let mut err = Ok(());
    let mut add = |name: &str, path: &Option<std::path::PathBuf>, family: egui::FontFamily| {
        let Some(path) = path else { return };
        match std::fs::read(path) {
            Ok(bytes) => {
                defs.font_data.insert(name.into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
                defs.families.entry(family).or_default().insert(0, name.into());
            }
            Err(e) => err = Err(format!("No se pudo cargar {}: {e}", path.display())),
        }
    };
    add("user_ui", &f.ui_font, egui::FontFamily::Proportional);
    add("user_mono", &f.mono_font, egui::FontFamily::Monospace);
    ctx.set_fonts(defs);
    *loaded = Some(key);
    err
}

/// Aplica la apariencia completa (paleta, visuales, espaciado, tipografía, escala).
/// Barato salvo cuando cambian las fuentes.
pub fn apply(ctx: &egui::Context, a: &crate::appearance::Appearance) -> Result<(), String> {
    crate::appearance::set_colors(a.colors);
    let c = &a.colors;
    let l = &a.layout;
    let light = c.is_light();
    let mut v = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
    let r = CornerRadius::same(l.corner_radius);
    let bw = l.border_width;
    let thin = |col: Color32| Stroke::new(bw, col);
    let shadow_col = if light { Color32::from_black_alpha(40) } else { Color32::from_rgba_premultiplied(4, 2, 10, 90) };

    v.dark_mode = !light;
    v.override_text_color = None;
    v.panel_fill = c.bg_panel;
    v.window_fill = c.bg_panel;
    v.extreme_bg_color = c.bg_deep;
    v.faint_bg_color = c.bg_widget;
    v.code_bg_color = c.bg_deep;
    v.window_stroke = thin(c.border);
    v.window_corner_radius = CornerRadius::same(l.window_radius);
    v.menu_corner_radius = r;
    v.window_shadow = if l.shadows {
        Shadow { offset: [0, 4], blur: 16, spread: 0, color: shadow_col }
    } else {
        Shadow::NONE
    };
    v.popup_shadow = if l.shadows {
        Shadow { offset: [0, 3], blur: 8, spread: 0, color: shadow_col.gamma_multiply(0.6) }
    } else {
        Shadow::NONE
    };
    v.hyperlink_color = c.accent_blue;
    v.warn_fg_color = c.accent_periwinkle;
    v.error_fg_color = c.danger;
    v.selection.bg_fill = c.selection;
    v.selection.stroke = Stroke::new(1.0, c.accent_purple);
    v.slider_trailing_fill = true;
    v.striped = false;

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = c.bg_panel;
    w.noninteractive.weak_bg_fill = c.bg_panel;
    w.noninteractive.bg_stroke = thin(c.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, c.text_dim);
    w.noninteractive.corner_radius = r;

    w.inactive.bg_fill = c.bg_widget;
    w.inactive.weak_bg_fill = c.bg_widget;
    w.inactive.bg_stroke = thin(c.border);
    w.inactive.fg_stroke = Stroke::new(1.0, c.text);
    w.inactive.corner_radius = r;

    w.hovered.bg_fill = c.bg_hover;
    w.hovered.weak_bg_fill = c.bg_hover;
    w.hovered.bg_stroke = thin(c.accent_lavender);
    w.hovered.fg_stroke = Stroke::new(1.0, c.text);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;

    // `active.fg_stroke` es también el color de `RichText::strong()`: debe ser legible
    // sobre el fondo del panel, así que el relleno activo es el oscuro de la paleta.
    w.active.bg_fill = c.active_fill;
    w.active.weak_bg_fill = c.active_fill;
    w.active.bg_stroke = thin(c.accent_lavender);
    w.active.fg_stroke = Stroke::new(1.0, c.text);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;

    w.open.bg_fill = c.bg_hover;
    w.open.weak_bg_fill = c.bg_hover;
    w.open.bg_stroke = thin(c.accent_purple);
    w.open.fg_stroke = Stroke::new(1.0, c.text);
    w.open.corner_radius = r;

    // Una sola variante: la elegida por el usuario, ignorando el tema del sistema.
    let theme = if light { egui::Theme::Light } else { egui::Theme::Dark };
    ctx.options_mut(|o| {
        o.theme_preference = if light { egui::ThemePreference::Light } else { egui::ThemePreference::Dark }
    });
    ctx.set_visuals_of(theme, v);

    let d = l.density;
    let f = &a.fonts;
    ctx.style_mut_of(theme, |s| {
        s.spacing.item_spacing = Vec2::new(6.0, 4.0) * d;
        s.spacing.button_padding = Vec2::new(8.0, 4.0) * d;
        s.spacing.window_margin = egui::Margin::same((8.0 * d).round() as i8);
        s.spacing.menu_margin = egui::Margin::same((6.0 * d).round() as i8);
        s.spacing.interact_size = Vec2::new(36.0, (18.0 + 4.0 * d).max(f.body_size + 6.0));
        s.spacing.slider_rail_height = 4.0;
        s.spacing.indent = 14.0 * d;
        s.spacing.icon_width = 14.0;
        s.spacing.icon_width_inner = 8.0;
        s.visuals.handle_shape = egui::style::HandleShape::Rect { aspect_ratio: 0.4 };
        s.text_styles = [
            (TextStyle::Heading, FontId::proportional(f.heading_size)),
            (TextStyle::Body, FontId::proportional(f.body_size)),
            (TextStyle::Button, FontId::proportional(f.body_size)),
            (TextStyle::Small, FontId::proportional(f.small_size)),
            (TextStyle::Monospace, FontId::monospace(f.mono_size)),
        ]
        .into();
    });
    if (ctx.zoom_factor() - f.ui_scale).abs() > 1e-3 {
        ctx.set_zoom_factor(f.ui_scale);
    }
    apply_fonts(ctx, f)
}

/// Section header: small, uppercase, dim, letter-spaced.
pub fn section_header(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(text.to_uppercase())
            .size(10.5)
            .strong()
            .color(TEXT_DIM())
            .extra_letter_spacing(1.2),
    );
    ui.add_space(2.0);
}

// ---------------------------------------------------------------------------
// Logo: line-art onigiri (assets/oniri_icon.png). Lavender outline of a soft
// rounded triangle with a nori arch, on deep indigo.
// ---------------------------------------------------------------------------

/// Stroke width of the logo relative to the glyph width (≈28px / 461px in the reference).
const LOGO_STROKE: f32 = 0.064;
/// Glyph bounds in glyph space are u ∈ [0, 1], v ∈ [0, 0.83]; this is its centre.
const LOGO_CENTER: (f32, f32) = (0.5, 0.415);

fn cubic(out: &mut Vec<Vec2>, p0: V, p1: V, p2: V, p3: V, n: usize) {
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let m = 1.0 - t;
        let (a, b, c, d) = (m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t);
        out.push(Vec2::new(
            a * p0.0 + b * p1.0 + c * p2.0 + d * p3.0,
            a * p0.1 + b * p1.1 + c * p2.1 + d * p3.1,
        ));
    }
}

fn quad(out: &mut Vec<Vec2>, p0: V, p1: V, p2: V, n: usize) {
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let m = 1.0 - t;
        out.push(Vec2::new(
            m * m * p0.0 + 2.0 * m * t * p1.0 + t * t * p2.0,
            m * m * p0.1 + 2.0 * m * t * p1.1 + t * t * p2.1,
        ));
    }
}

/// Stroke centre-lines of the logo in glyph space: (closed body, open nori arch).
fn logo_paths() -> (Vec<Vec2>, Vec<Vec2>) {
    let mut body = vec![Vec2::new(0.30, 0.12)];
    cubic(&mut body, (0.30, 0.12), (0.42, -0.02), (0.58, -0.02), (0.70, 0.12), 12);
    body.push(Vec2::new(0.93, 0.43));
    cubic(&mut body, (0.93, 0.43), (1.02, 0.56), (1.02, 0.72), (0.80, 0.79), 12);
    cubic(&mut body, (0.80, 0.79), (0.62, 0.85), (0.38, 0.85), (0.20, 0.79), 16);
    cubic(&mut body, (0.20, 0.79), (-0.02, 0.72), (-0.02, 0.56), (0.07, 0.43), 12);
    // closes back to (0.30, 0.12)

    let mut nori = vec![Vec2::new(0.28, 0.80), Vec2::new(0.295, 0.54)];
    quad(&mut nori, (0.295, 0.54), (0.30, 0.45), (0.385, 0.45), 8);
    nori.push(Vec2::new(0.615, 0.45));
    quad(&mut nori, (0.615, 0.45), (0.70, 0.45), (0.705, 0.54), 8);
    nori.push(Vec2::new(0.72, 0.80));

    // The coordinates trace the outer edge; pull them in so the stroke fits.
    let c = Vec2::new(LOGO_CENTER.0, LOGO_CENTER.1);
    let k = 1.0 - LOGO_STROKE;
    for p in body.iter_mut().chain(nori.iter_mut()) {
        *p = c + (*p - c) * k;
    }
    (body, nori)
}

/// Paint the line-art onigiri centred in `rect`. `scale` is the glyph width as a
/// fraction of the shorter side of `rect` (≈0.9 for inline logos).
pub fn paint_onigiri_with(painter: &Painter, rect: Rect, color: Color32, scale: f32) {
    let side = rect.width().min(rect.height()) * scale;
    let c = rect.center();
    let map = |p: &Vec2| Pos2::new(c.x + (p.x - LOGO_CENTER.0) * side, c.y + (p.y - LOGO_CENTER.1) * side);
    let st = Stroke::new((LOGO_STROKE * side).max(1.2), color);
    let (body, nori) = logo_paths();
    painter.add(Shape::closed_line(body.iter().map(map).collect(), st));
    painter.add(Shape::line(nori.iter().map(map).collect(), st));
}

/// Paint the Oniri logo (lavender line-art) fitted inside `rect`.
pub fn paint_onigiri(painter: &Painter, rect: Rect) {
    paint_onigiri_with(painter, rect, ACCENT_LAVENDER(), 0.95);
}

/// The app-icon look: layered twilight indigo tile with subtle onion-skin echo and crisp rim.
pub fn paint_logo_badge(painter: &Painter, rect: Rect) {
    let side = rect.width().min(rect.height());
    let tile = Rect::from_center_size(rect.center(), Vec2::splat(side));
    let rad = CornerRadius::same((side * 0.22).min(255.0) as u8);
    let p = painter.with_clip_rect(tile);
    p.rect_filled(tile, rad, Color32::from_rgb(20, 14, 38));
    // Resplandores sutiles violeta (izquierda-arriba) y azul-cian (derecha-abajo).
    p.circle_filled(tile.center() + Vec2::new(-side * 0.16, -side * 0.18), side * 0.56, Color32::from_rgba_unmultiplied(155, 120, 250, 42));
    p.circle_filled(tile.center() + Vec2::new(side * 0.22, side * 0.24), side * 0.44, Color32::from_rgba_unmultiplied(105, 200, 248, 28));
    p.rect_stroke(tile, rad, Stroke::new((side * 0.025).max(1.0), Color32::from_rgba_unmultiplied(196, 181, 253, 85)), egui::StrokeKind::Inside);
    // Eco fantasma estilo papel cebolla desplazado a la izquierda.
    let ghost = tile.translate(Vec2::new(-side * 0.08, -side * 0.02));
    paint_onigiri_with(&p, ghost, Color32::from_rgba_unmultiplied(196, 181, 253, 62), 0.64);
    // Marca principal nítida en lavanda luminosa.
    paint_onigiri_with(&p, tile.translate(Vec2::new(side * 0.02, 0.0)), Color32::from_rgb(236, 230, 255), 0.66);
}

// ---------------------------------------------------------------------------
// CPU rasterizer for the window icon
// ---------------------------------------------------------------------------

fn dist_to_polyline(p: Vec2, pts: &[Vec2], closed: bool) -> f32 {
    let n = pts.len();
    let segs = if closed { n } else { n - 1 };
    let mut best = f32::MAX;
    for i in 0..segs {
        let (a, b) = (pts[i], pts[(i + 1) % n]);
        let e = b - a;
        let t = ((p - a).dot(e) / e.dot(e).max(1e-12)).clamp(0.0, 1.0);
        best = best.min((p - a - e * t).length());
    }
    best
}

fn sd_round_box(p: Vec2, c: Vec2, h: Vec2, r: f32) -> f32 {
    let q = (p - c).abs() - (h - Vec2::splat(r));
    q.max(Vec2::ZERO).length() + q.x.max(q.y).min(0.0) - r
}

/// Straight-alpha "source over" blend of `src` (rgb 0..1, alpha `a`) onto `dst`.
fn blend(dst: &mut [f32; 4], src: [f32; 3], a: f32) {
    if a <= 0.0 {
        return;
    }
    let out_a = a + dst[3] * (1.0 - a);
    for i in 0..3 {
        dst[i] = (src[i] * a + dst[i] * dst[3] * (1.0 - a)) / out_a;
    }
    dst[3] = out_a;
}

fn rgb(c: Color32) -> [f32; 3] {
    [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0]
}

const WINDOW_ICON_PNG: &[u8] = include_bytes!("../assets/oniri_window_icon.png");

/// Rasterize the app icon (embeds the high-resolution artwork with procedural SDF fallback).
pub fn onigiri_icon(size: u32) -> egui::IconData {
    let size = size.max(1);
    if let Ok(img) = image::load_from_memory(WINDOW_ICON_PNG) {
        let resized = if img.width() == size && img.height() == size {
            img.to_rgba8()
        } else {
            image::imageops::resize(&img.to_rgba8(), size, size, image::imageops::FilterType::Lanczos3)
        };
        return egui::IconData { rgba: resized.into_raw(), width: size, height: size };
    }
    const GLYPH: f32 = 0.70; // glyph width as a fraction of the icon
    let size = size.max(1);
    let (body, nori) = logo_paths();
    let to_icon = |p: &Vec2| Vec2::new(0.5 + (p.x - LOGO_CENTER.0) * GLYPH, 0.5 + (p.y - LOGO_CENTER.1) * GLYPH);
    let body: Vec<Vec2> = body.iter().map(to_icon).collect();
    let nori: Vec<Vec2> = nori.iter().map(to_icon).collect();
    let px = 1.0 / size as f32; // one pixel in unit space
    // Keep the line at least ~1.3px wide so it survives 16/24px icons.
    let half_w = (LOGO_STROKE * GLYPH).max(1.3 * px) * 0.5;
    let cov = |d: f32| (0.5 - d / px).clamp(0.0, 1.0);
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);

    for y in 0..size {
        for x in 0..size {
            let p = Vec2::new((x as f32 + 0.5) * px, (y as f32 + 0.5) * px);
            let mut out = [0.0f32; 4];
            let d_tile = sd_round_box(p, Vec2::splat(0.5), Vec2::splat(0.5), 0.22);
            blend(&mut out, rgb(LOGO_BG()), cov(d_tile));
            let d = dist_to_polyline(p, &body, true).min(dist_to_polyline(p, &nori, false)) - half_w;
            blend(&mut out, rgb(ACCENT_LAVENDER()), cov(d) * cov(d_tile));
            for v in out {
                rgba.push((v.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
    }

    egui::IconData { rgba, width: size, height: size }
}

// ---------------------------------------------------------------------------
// Vector icon set (line-art, painted with egui::Painter)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    GPen, MaruPen, TexturedPen, Calligraphy, Pencil, Airbrush, HardEraser, SoftEraser,
    Eyedropper, Hand, Eye, EyeOff, Film, Lock, LockAlpha, Reference, Draft, ClipBelow,
    Plus, Duplicate, MergeDown, ArrowUp, ArrowDown, Trash, Play, Pause, Onion,
}

type V = (f32, f32);

/// Drawing context in a [-1, 1] unit grid (y down), with optional rotation.
#[derive(Clone, Copy)]
struct Ip<'a> {
    p: &'a Painter,
    c: Pos2,
    k: f32,
    sin: f32,
    cos: f32,
    st: Stroke,
    col: Color32,
}

impl<'a> Ip<'a> {
    fn pt(&self, (x, y): V) -> Pos2 {
        let (rx, ry) = (x * self.cos - y * self.sin, x * self.sin + y * self.cos);
        Pos2::new(self.c.x + rx * self.k, self.c.y + ry * self.k)
    }
    fn rot(mut self, deg: f32) -> Self {
        let a = deg.to_radians();
        self.sin = a.sin();
        self.cos = a.cos();
        self
    }
    fn sub(self, ox: f32, oy: f32, scale: f32) -> Self {
        Ip {
            c: self.pt((ox, oy)),
            k: self.k * scale,
            sin: 0.0,
            cos: 1.0,
            st: Stroke::new((self.st.width * 0.85).max(1.0), self.col),
            ..self
        }
    }
    fn pts(&self, v: &[V]) -> Vec<Pos2> {
        v.iter().map(|&q| self.pt(q)).collect()
    }
    fn line(&self, v: &[V]) {
        self.p.add(Shape::line(self.pts(v), self.st));
    }
    fn poly(&self, v: &[V]) {
        self.p.add(Shape::closed_line(self.pts(v), self.st));
    }
    fn seg(&self, a: V, b: V) {
        self.line(&[a, b]);
    }
    fn circ(&self, c: V, r: f32) {
        self.p.circle_stroke(self.pt(c), r * self.k, self.st);
    }
    fn dot(&self, c: V, r: f32) {
        self.p.circle_filled(self.pt(c), (r * self.k).max(0.8), self.col);
    }
    fn dashed(&self, v: &[V], closed: bool) {
        let mut pts = self.pts(v);
        if closed {
            pts.push(pts[0]);
        }
        let d = (self.k * 0.2).max(1.5);
        self.p.extend(Shape::dashed_line(&pts, self.st, d, d));
    }
    fn fill_rect(&self, a: V, b: V) {
        self.p.rect_filled(Rect::from_two_pos(self.pt(a), self.pt(b)), 0.5, self.col);
    }
}

fn arc(cx: f32, cy: f32, r: f32, a0: f32, a1: f32, n: usize) -> Vec<V> {
    (0..=n)
        .map(|i| {
            let t = a0 + (a1 - a0) * i as f32 / n as f32;
            (cx + r * t.cos(), cy + r * t.sin())
        })
        .collect()
}

fn round_rect(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Vec<V> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let mut v = Vec::new();
    v.extend(arc(x1 - r, y0 + r, r, -FRAC_PI_2, 0.0, 4));
    v.extend(arc(x1 - r, y1 - r, r, 0.0, FRAC_PI_2, 4));
    v.extend(arc(x0 + r, y1 - r, r, FRAC_PI_2, PI, 4));
    v.extend(arc(x0 + r, y0 + r, r, PI, PI + FRAC_PI_2, 4));
    v
}

fn nib(g: &Ip, round: bool) {
    if round {
        g.poly(&[(0.0, 0.9), (-0.38, 0.2), (-0.38, -0.5), (-0.2, -0.8), (0.2, -0.8), (0.38, -0.5), (0.38, 0.2)]);
        g.seg((0.0, 0.9), (0.0, 0.1));
        g.dot((0.0, -0.15), 0.09);
    } else {
        g.poly(&[(0.0, 0.95), (-0.5, 0.0), (-0.4, -0.75), (0.4, -0.75), (0.5, 0.0)]);
        g.seg((0.0, 0.95), (0.0, 0.2));
        g.circ((0.0, 0.05), 0.12);
        g.seg((-0.4, -0.45), (0.4, -0.45));
    }
}

fn pencil(g: &Ip) {
    g.poly(&[(-0.25, -0.9), (0.25, -0.9), (0.25, 0.3), (0.0, 0.95), (-0.25, 0.3)]);
    g.seg((-0.25, 0.3), (0.25, 0.3));
    g.seg((-0.25, -0.6), (0.25, -0.6));
}

fn lock(g: &Ip) {
    g.poly(&[(-0.6, -0.1), (0.6, -0.1), (0.6, 0.85), (-0.6, 0.85)]);
    let mut v = vec![(-0.36, -0.1)];
    v.extend(arc(0.0, -0.4, 0.36, std::f32::consts::PI, std::f32::consts::TAU, 8));
    v.push((0.36, -0.1));
    g.line(&v);
    g.dot((0.0, 0.38), 0.1);
}

/// Paint `icon` centred in `rect` with stroke color `color`.
pub fn paint_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let side = rect.width().min(rect.height());
    let g = Ip {
        p: painter,
        c: rect.center(),
        k: side * 0.5 * 0.9,
        sin: 0.0,
        cos: 1.0,
        st: Stroke::new((1.4 * side / 18.0).max(1.0), color),
        col: color,
    };
    match icon {
        Icon::GPen => nib(&g, false),
        Icon::MaruPen => nib(&g, true),
        Icon::TexturedPen => {
            nib(&g.sub(-0.3, -0.1, 0.75), false);
            for &(x, y) in &[(0.6, 0.7), (0.85, 0.25), (0.45, 0.3), (0.75, -0.2), (0.3, 0.85)] {
                g.dot((x, y), 0.07);
            }
        }
        Icon::Calligraphy => {
            g.poly(&[(-0.4, -0.9), (0.4, -0.9), (0.4, 0.2), (-0.4, 0.85)]);
            g.seg((-0.4, -0.5), (0.4, -0.5));
            g.seg((0.0, 0.0), (0.0, -0.5));
        }
        Icon::Pencil => pencil(&g.rot(45.0)),
        Icon::Airbrush => {
            g.poly(&[(-0.3, -0.9), (0.3, -0.9), (0.3, -0.35), (0.15, -0.1), (-0.15, -0.1), (-0.3, -0.35)]);
            g.seg((-0.3, -0.6), (0.3, -0.6));
            for &(x, y) in &[(0.0, 0.25), (-0.4, 0.6), (0.4, 0.6), (0.0, 0.75), (-0.2, 0.42), (0.2, 0.45)] {
                g.dot((x, y), 0.08);
            }
        }
        Icon::HardEraser => {
            let r = g.rot(-35.0);
            r.poly(&[(-0.85, -0.4), (0.85, -0.4), (0.85, 0.4), (-0.85, 0.4)]);
            r.seg((-0.2, -0.4), (-0.2, 0.4));
        }
        Icon::SoftEraser => {
            let r = g.rot(-35.0);
            r.dashed(&round_rect(-0.85, -0.45, 0.85, 0.45, 0.28), true);
            r.seg((-0.2, -0.45), (-0.2, 0.45));
        }
        Icon::Eyedropper => {
            let r = g.rot(45.0);
            r.poly(&[(-0.18, -0.4), (0.18, -0.4), (0.18, 0.45), (0.0, 0.95), (-0.18, 0.45)]);
            r.seg((-0.42, -0.4), (0.42, -0.4));
            r.circ((0.0, -0.7), 0.28);
        }
        Icon::Hand => g.poly(&[
            (-0.4, 0.1), (-0.4, -0.7), (-0.2, -0.7), (-0.2, -0.1), (-0.15, -0.1), (-0.15, -0.9),
            (0.05, -0.9), (0.05, -0.1), (0.1, -0.1), (0.1, -0.8), (0.3, -0.8), (0.3, -0.1),
            (0.35, -0.1), (0.35, -0.55), (0.55, -0.55), (0.55, 0.4), (0.3, 0.9), (-0.3, 0.9),
            (-0.5, 0.5), (-0.85, 0.0), (-0.7, -0.15),
        ]),
        Icon::Eye | Icon::EyeOff => {
            let top: Vec<V> = (0..=12)
                .map(|i| {
                    let x = -1.0 + i as f32 / 6.0;
                    (x * 0.95, -0.6 * (1.0 - x * x))
                })
                .collect();
            let bot: Vec<V> = top.iter().rev().skip(1).take(11).map(|&(x, y)| (x, -y)).collect();
            let mut all = top;
            all.extend(bot);
            g.poly(&all);
            g.circ((0.0, 0.0), 0.28);
            if icon == Icon::EyeOff {
                g.seg((-0.8, 0.85), (0.8, -0.85));
            }
        }
        Icon::Film => {
            g.poly(&round_rect(-0.85, -0.7, 0.85, 0.7, 0.12));
            g.seg((-0.45, -0.7), (-0.45, 0.7));
            g.seg((0.45, -0.7), (0.45, 0.7));
            for &y in &[-0.4_f32, 0.0, 0.4] {
                g.seg((-0.85, y), (-0.45, y));
                g.seg((0.45, y), (0.85, y));
            }
        }
        Icon::Lock => lock(&g),
        Icon::LockAlpha => {
            g.poly(&[(-0.9, -0.9), (0.3, -0.9), (0.3, 0.3), (-0.9, 0.3)]);
            let fill = color.gamma_multiply(0.45);
            let cell = |a: V, b: V| {
                g.p.rect_filled(Rect::from_two_pos(g.pt(a), g.pt(b)), 0.0, fill);
            };
            cell((-0.9, -0.9), (-0.3, -0.3));
            cell((-0.3, -0.3), (0.3, 0.3));
            lock(&g.sub(0.5, 0.5, 0.5));
        }
        Icon::Reference => {
            g.circ((0.0, 0.0), 0.85);
            g.circ((0.0, 0.0), 0.45);
            g.dot((0.0, 0.0), 0.11);
        }
        Icon::Draft => {
            g.dashed(&[(-0.9, -0.9), (0.4, -0.9), (0.4, 0.4), (-0.9, 0.4)], true);
            pencil(&g.sub(0.35, 0.35, 0.65).rot(45.0));
        }
        Icon::ClipBelow => {
            g.line(&[(0.7, -0.7), (0.7, 0.5), (-0.6, 0.5)]);
            g.line(&[(-0.2, 0.1), (-0.65, 0.5), (-0.2, 0.9)]);
        }
        Icon::Plus => {
            g.seg((-0.7, 0.0), (0.7, 0.0));
            g.seg((0.0, -0.7), (0.0, 0.7));
        }
        Icon::Duplicate => {
            g.line(&[(-0.3, -0.3), (-0.3, -0.8), (0.8, -0.8), (0.8, 0.3), (0.3, 0.3)]);
            g.poly(&[(-0.8, -0.3), (0.3, -0.3), (0.3, 0.8), (-0.8, 0.8)]);
        }
        Icon::MergeDown => {
            g.line(&[(-0.8, 0.2), (-0.8, 0.85), (0.8, 0.85), (0.8, 0.2)]);
            g.seg((0.0, -0.85), (0.0, 0.4));
            g.line(&[(-0.4, 0.0), (0.0, 0.45), (0.4, 0.0)]);
        }
        Icon::ArrowUp => g.line(&[(-0.6, 0.3), (0.0, -0.3), (0.6, 0.3)]),
        Icon::ArrowDown => g.line(&[(-0.6, -0.3), (0.0, 0.3), (0.6, -0.3)]),
        Icon::Trash => {
            g.seg((-0.8, -0.5), (0.8, -0.5));
            g.line(&[(-0.25, -0.5), (-0.25, -0.8), (0.25, -0.8), (0.25, -0.5)]);
            g.line(&[(-0.6, -0.3), (-0.5, 0.85), (0.5, 0.85), (0.6, -0.3)]);
            g.seg((-0.2, -0.1), (-0.2, 0.6));
            g.seg((0.2, -0.1), (0.2, 0.6));
        }
        Icon::Play => {
            painter.add(Shape::convex_polygon(
                g.pts(&[(-0.5, -0.75), (0.75, 0.0), (-0.5, 0.75)]),
                color,
                Stroke::new(g.st.width * 0.6, color),
            ));
        }
        Icon::Pause => {
            g.fill_rect((-0.6, -0.7), (-0.15, 0.7));
            g.fill_rect((0.15, -0.7), (0.6, 0.7));
        }
        Icon::Onion => {
            g.circ((-0.35, 0.3), 0.55);
            g.circ((0.35, 0.3), 0.55);
            g.circ((0.0, -0.3), 0.55);
        }
    }
}

/// Square icon toggle/button (~28x28) with hover/selected states and tooltip.
pub fn icon_button(ui: &mut egui::Ui, icon: Icon, selected: bool, tooltip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let (bg, fg) = if selected {
            (SELECTION(), ACCENT_LAVENDER())
        } else if resp.hovered() {
            (BG_HOVER(), TEXT())
        } else {
            (Color32::TRANSPARENT, TEXT_DIM())
        };
        let p = ui.painter();
        if bg != Color32::TRANSPARENT {
            p.rect_filled(rect, CornerRadius::same(6), bg);
        }
        paint_icon(p, Rect::from_center_size(rect.center(), Vec2::splat(18.0)), icon, fg);
    }
    resp.on_hover_text(tooltip)
}
