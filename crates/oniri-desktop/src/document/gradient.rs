//! Degradados: definición (paradas), evaluación y aplicación a la capa activa.
//!
//! La aplicación pasa por la sesión de trazo (`begin_stroke` → `stroke_canvas` → `after_stamp` →
//! `end_stroke`), de modo que selección, bloqueo de alfa, edición de máscara e historial
//! funcionan igual que con el pincel. El degradado se evalúa en sRGB (como CSP) mediante una
//! tabla (LUT) de 1024 entradas, por filas en paralelo (rayon) y con tramado Bayer 4×4 opcional.

use super::*;

/// Color de una parada: fijo o referencia a los colores de dibujo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StopColor {
    Fixed([f32; 3]),
    /// Color de dibujo (principal).
    Primary,
    /// Color secundario.
    Secondary,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    /// Posición 0..=1.
    pub pos: f32,
    pub color: StopColor,
    /// Opacidad de la parada 0..=1.
    pub alpha: f32,
}

impl Stop {
    pub fn new(pos: f32, color: StopColor, alpha: f32) -> Self {
        Self { pos, color, alpha }
    }
    fn resolve(&self, primary: [f32; 3], secondary: [f32; 3]) -> [f32; 4] {
        let c = match self.color {
            StopColor::Fixed(c) => c,
            StopColor::Primary => primary,
            StopColor::Secondary => secondary,
        };
        [c[0], c[1], c[2], self.alpha]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradShape {
    Linear,
    Radial,
    /// Elipse: eje mayor = inicio→fin; eje menor = `ratio` × eje mayor.
    Elliptic,
}

impl GradShape {
    pub const ALL: [GradShape; 3] = [GradShape::Linear, GradShape::Radial, GradShape::Elliptic];
    pub fn name(&self) -> &'static str {
        match self {
            GradShape::Linear => "Lineal",
            GradShape::Radial => "Radial",
            GradShape::Elliptic => "Elíptico",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradRepeat {
    /// Se mantiene el color de los extremos ("pad").
    None,
    Repeat,
    Reflect,
}

impl GradRepeat {
    pub const ALL: [GradRepeat; 3] = [GradRepeat::None, GradRepeat::Repeat, GradRepeat::Reflect];
    pub fn name(&self) -> &'static str {
        match self {
            GradRepeat::None => "Sin repetir",
            GradRepeat::Repeat => "Repetir",
            GradRepeat::Reflect => "Reflejar",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub stops: Vec<Stop>,
    pub shape: GradShape,
    pub repeat: GradRepeat,
    pub dither: bool,
    pub reverse: bool,
    /// Relación eje menor / eje mayor (solo `Elliptic`).
    pub ratio: f32,
}

pub const LUT_N: usize = 1024;

impl Gradient {
    pub fn new(stops: Vec<Stop>) -> Self {
        Self { stops, shape: GradShape::Linear, repeat: GradRepeat::None, dither: true, reverse: false, ratio: 0.5 }
    }

    /// Color de dibujo → secundario, opaco.
    pub fn fg_to_bg() -> Self {
        Self::new(vec![Stop::new(0.0, StopColor::Primary, 1.0), Stop::new(1.0, StopColor::Secondary, 1.0)])
    }

    /// Tabla de `LUT_N` colores RGBA (rectos, 0..=1) con los colores de dibujo ya resueltos.
    pub fn build_lut(&self, primary: [f32; 3], secondary: [f32; 3]) -> Vec<[f32; 4]> {
        let mut s: Vec<(f32, [f32; 4])> = self.stops.iter().map(|s| (s.pos.clamp(0.0, 1.0), s.resolve(primary, secondary))).collect();
        if s.is_empty() {
            return vec![[0.0; 4]; LUT_N];
        }
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        let last = s.len() - 1;
        let mut out = Vec::with_capacity(LUT_N);
        let mut j = 0usize;
        for i in 0..LUT_N {
            let t = i as f32 / (LUT_N - 1) as f32;
            let c = if t <= s[0].0 {
                s[0].1
            } else if t >= s[last].0 {
                s[last].1
            } else {
                // Tramo [j, j+1] con s[j].pos <= t < s[j+1].pos (existe porque t < última parada).
                while j + 1 < last && t >= s[j + 1].0 {
                    j += 1;
                }
                let (p0, c0) = s[j];
                let (p1, c1) = s[j + 1];
                let u = ((t - p0) / (p1 - p0).max(1e-9)).clamp(0.0, 1.0);
                [c0[0] + (c1[0] - c0[0]) * u, c0[1] + (c1[1] - c0[1]) * u, c0[2] + (c1[2] - c0[2]) * u, c0[3] + (c1[3] - c0[3]) * u]
            };
            out.push(c);
        }
        out
    }
}

/// Transformación píxel → parámetro `t` del degradado.
#[derive(Clone, Copy, Debug)]
pub struct Mapper {
    sx: f32,
    sy: f32,
    ax: f32,
    ay: f32,
    len: f32,
    shape: GradShape,
    ratio: f32,
    repeat: GradRepeat,
    reverse: bool,
}

impl Mapper {
    /// `None` si inicio y fin coinciden.
    pub fn new(start: [f32; 2], end: [f32; 2], g: &Gradient) -> Option<Self> {
        let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-3 {
            return None;
        }
        Some(Self {
            sx: start[0],
            sy: start[1],
            ax: dx / len,
            ay: dy / len,
            len,
            shape: g.shape,
            ratio: g.ratio.clamp(0.05, 1.0),
            repeat: g.repeat,
            reverse: g.reverse,
        })
    }

    /// `t` en 0..=1 para el punto (px, py) en coordenadas de documento.
    #[inline(always)]
    pub fn t(&self, px: f32, py: f32) -> f32 {
        let (dx, dy) = (px - self.sx, py - self.sy);
        let u = dx * self.ax + dy * self.ay;
        let mut t = match self.shape {
            GradShape::Linear => u / self.len,
            GradShape::Radial => (dx * dx + dy * dy).sqrt() / self.len,
            GradShape::Elliptic => {
                let v = -dx * self.ay + dy * self.ax;
                let (a, b) = (u / self.len, v / (self.len * self.ratio));
                (a * a + b * b).sqrt()
            }
        };
        t = match self.repeat {
            GradRepeat::None => t.clamp(0.0, 1.0),
            GradRepeat::Repeat => t - t.floor(),
            GradRepeat::Reflect => {
                let m = t.rem_euclid(2.0);
                if m > 1.0 {
                    2.0 - m
                } else {
                    m
                }
            }
        };
        if self.reverse {
            1.0 - t
        } else {
            t
        }
    }
}

/// Umbral Bayer 4×4 en [-0.5, 0.5) (de un nivel de 8 bits).
#[inline(always)]
fn bayer(x: u32, y: u32) -> f32 {
    const B: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    (B[((y & 3) * 4 + (x & 3)) as usize] as f32 + 0.5) / 16.0 - 0.5
}

#[inline(always)]
fn q8(v: f32, off: f32) -> u8 {
    (v * 255.0 + 0.5 + off).clamp(0.0, 255.0) as u8
}

/// Parámetros de composición del degradado.
#[derive(Clone, Copy, Debug)]
pub struct GradientBlend {
    pub opacity: f32,
    pub mode: BlendMode,
    /// Borrar: el degradado quita alfa (en una máscara se invierte el sentido, como el pincel).
    pub erase: bool,
}

impl Default for GradientBlend {
    fn default() -> Self {
        Self { opacity: 1.0, mode: BlendMode::Normal, erase: false }
    }
}

/// Procesa una fila (`row` = píxeles RGBA desde x = `ox`) del documento en `y`.
#[allow(clippy::too_many_arguments)]
fn shade_row(row: &mut [u8], ox: u32, x0: u32, x1: u32, y: u32, m: &Mapper, lut: &[[f32; 4]], gb: GradientBlend, dither: bool, mask: bool) {
    let py = y as f32 + 0.5;
    for x in x0..x1 {
        let c = lut[(m.t(x as f32 + 0.5, py) * (LUT_N - 1) as f32 + 0.5) as usize];
        let sa = (c[3] * gb.opacity).clamp(0.0, 1.0);
        if sa <= 0.0 {
            continue;
        }
        let off = if dither { bayer(x, y) } else { 0.0 };
        let i = (x - ox) as usize * 4;
        let d = &mut row[i..i + 4];
        let da = d[3] as f32 / 255.0;
        if mask {
            // Alfa = ocultación. Normal revela (quita), borrar oculta (suma).
            let na = if gb.erase { da + sa * (1.0 - da) } else { da * (1.0 - sa) };
            d[3] = q8(na, off);
        } else if gb.erase {
            d[3] = q8(da * (1.0 - sa), off);
        } else {
            let mut acc = [d[0] as f32 / 255.0 * da, d[1] as f32 / 255.0 * da, d[2] as f32 / 255.0 * da, da];
            composite_px(&mut acc, gb.mode, [c[0], c[1], c[2]], sa);
            if acc[3] > 0.0 {
                let inv = 1.0 / acc[3];
                d[0] = q8(acc[0] * inv, off);
                d[1] = q8(acc[1] * inv, off);
                d[2] = q8(acc[2] * inv, off);
                d[3] = q8(acc[3], off);
            }
        }
    }
}

impl Document {
    /// Aplica el degradado `start`→`end` (coordenadas de documento) a la capa (o máscara) activa.
    /// Se limita a la selección (si existe) y es una sola entrada del historial.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_gradient(
        &mut self,
        start: [f32; 2],
        end: [f32; 2],
        grad: &Gradient,
        primary: [f32; 3],
        secondary: [f32; 3],
        gb: GradientBlend,
    ) -> Result<(), &'static str> {
        let m = Mapper::new(start, end, grad).ok_or("El degradado necesita un inicio y un fin distintos")?;
        let rect = match &self.selection {
            Some(s) => rect_clamp(s.bounds, self.width, self.height),
            None => rect_clamp([0, 0, self.width, self.height], self.width, self.height),
        }
        .ok_or("Nada que rellenar")?;
        self.begin_stroke()?;
        let mask = self.editing_mask();
        let lut = grad.build_lut(primary, secondary);
        let dither = grad.dither;
        if let Some(mut canvas) = self.stroke_canvas() {
            // Se recogen los bloques (teselas, disjuntas) y se procesan en paralelo por tesela:
            // un trabajo por tesela evita el coste de repartir filas sueltas.
            struct Job {
                ptr: usize,
                len: usize,
                stride: usize,
                ox: u32,
                oy: u32,
                area: Rect,
            }
            let mut jobs: Vec<Job> = Vec::new();
            canvas.for_each_chunk_mut(rect, true, &mut |buf, stride, ox, oy, a| {
                jobs.push(Job { ptr: buf.as_mut_ptr() as usize, len: buf.len(), stride, ox, oy, area: a });
            });
            // SAFETY: cada bloque es una tesela distinta (sin solapes) y `canvas` sigue prestado
            // (no se modifica la superficie) hasta que termina el procesamiento.
            jobs.par_iter().for_each(|j| {
                let buf = unsafe { std::slice::from_raw_parts_mut(j.ptr as *mut u8, j.len) };
                let row_len = j.stride * 4;
                for y in j.area[1]..j.area[3] {
                    let lo = (y - j.oy) as usize * row_len;
                    shade_row(&mut buf[lo..lo + row_len], j.ox, j.area[0], j.area[2], y, &m, &lut, gb, dither, mask);
                }
            });
            drop(canvas);
        }
        self.after_stamp(rect);
        self.end_stroke();
        Ok(())
    }

    /// Caja (documento) sobre la que actuaría un degradado: la selección o todo el lienzo.
    pub fn gradient_bounds(&self) -> Rect {
        match &self.selection {
            Some(s) => rect_clamp(s.bounds, self.width, self.height).unwrap_or([0; 4]),
            None => [0, 0, self.width, self.height],
        }
    }
}

/// Vista previa a baja resolución: RGBA recto de `bounds` reducido a `max_dim` px como máximo.
/// Devuelve (ancho, alto, píxeles). En modo borrar se tiñe de magenta. Respeta la selección.
#[allow(clippy::too_many_arguments)]
pub fn preview_rgba(
    grad: &Gradient,
    primary: [f32; 3],
    secondary: [f32; 3],
    start: [f32; 2],
    end: [f32; 2],
    bounds: Rect,
    sel: Option<(&[u8], u32)>,
    max_dim: u32,
    erase: bool,
) -> Option<(usize, usize, Vec<u8>)> {
    let m = Mapper::new(start, end, grad)?;
    let (bw, bh) = (bounds[2].saturating_sub(bounds[0]), bounds[3].saturating_sub(bounds[1]));
    if bw == 0 || bh == 0 {
        return None;
    }
    let scale = (bw.max(bh) as f32 / max_dim.max(1) as f32).max(1.0);
    let (w, h) = (((bw as f32 / scale).ceil() as usize).max(1), ((bh as f32 / scale).ceil() as usize).max(1));
    let lut = grad.build_lut(primary, secondary);
    let mut out = vec![0u8; w * h * 4];
    out.par_chunks_mut(w * 4).enumerate().for_each(|(j, row)| {
        let dy = bounds[1] as f32 + (j as f32 + 0.5) * scale;
        for i in 0..w {
            let dx = bounds[0] as f32 + (i as f32 + 0.5) * scale;
            let c = lut[(m.t(dx, dy) * (LUT_N - 1) as f32 + 0.5) as usize];
            let mut a = c[3];
            if let Some((mask, mw)) = sel {
                let (sx, sy) = ((dx as u32).min(mw.saturating_sub(1)), dy as u32);
                a *= mask.get((sy * mw + sx) as usize).copied().unwrap_or(0) as f32 / 255.0;
            }
            let rgb = if erase { [0.9, 0.2, 0.6] } else { [c[0], c[1], c[2]] };
            row[i * 4] = q8(rgb[0], 0.0);
            row[i * 4 + 1] = q8(rgb[1], 0.0);
            row[i * 4 + 2] = q8(rgb[2], 0.0);
            row[i * 4 + 3] = q8(a, 0.0);
        }
    });
    Some((w, h, out))
}

/// Subherramientas (presets propios).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientPreset {
    FgToTransparent,
    FgToBg,
    Stripe,
    Sky,
    Sunset,
    Night,
    Rainbow,
    Erase,
}

impl GradientPreset {
    pub const ALL: [GradientPreset; 8] = [
        GradientPreset::FgToTransparent,
        GradientPreset::FgToBg,
        GradientPreset::Stripe,
        GradientPreset::Sky,
        GradientPreset::Sunset,
        GradientPreset::Night,
        GradientPreset::Rainbow,
        GradientPreset::Erase,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            GradientPreset::FgToTransparent => "Color de dibujo → transparente",
            GradientPreset::FgToBg => "Color de dibujo → secundario",
            GradientPreset::Stripe => "Rayas",
            GradientPreset::Sky => "Cielo",
            GradientPreset::Sunset => "Atardecer",
            GradientPreset::Night => "Noche",
            GradientPreset::Rainbow => "Arcoíris",
            GradientPreset::Erase => "Borrar con degradado",
        }
    }

    /// (degradado, borrar).
    pub fn build(&self) -> (Gradient, bool) {
        use StopColor::*;
        let fx = |p: f32, r: u8, g: u8, b: u8| Stop::new(p, Fixed([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]), 1.0);
        match self {
            GradientPreset::FgToTransparent => (Gradient::new(vec![Stop::new(0.0, Primary, 1.0), Stop::new(1.0, Primary, 0.0)]), false),
            GradientPreset::FgToBg => (Gradient::fg_to_bg(), false),
            GradientPreset::Stripe => {
                let mut g = Gradient::new(vec![
                    Stop::new(0.0, Primary, 1.0),
                    Stop::new(0.5, Primary, 1.0),
                    Stop::new(0.5, Secondary, 1.0),
                    Stop::new(1.0, Secondary, 1.0),
                ]);
                g.repeat = GradRepeat::Repeat;
                (g, false)
            }
            GradientPreset::Sky => (Gradient::new(vec![fx(0.0, 38, 110, 200), fx(0.6, 120, 180, 235), fx(1.0, 214, 238, 250)]), false),
            GradientPreset::Sunset => {
                (Gradient::new(vec![fx(0.0, 52, 40, 110), fx(0.35, 176, 70, 120), fx(0.7, 245, 130, 70), fx(1.0, 255, 214, 130)]), false)
            }
            GradientPreset::Night => (Gradient::new(vec![fx(0.0, 8, 10, 32), fx(0.6, 24, 30, 78), fx(1.0, 60, 70, 130)]), false),
            GradientPreset::Rainbow => (
                Gradient::new(vec![
                    fx(0.0, 230, 50, 60),
                    fx(0.2, 250, 160, 40),
                    fx(0.4, 245, 230, 60),
                    fx(0.6, 70, 200, 90),
                    fx(0.8, 60, 130, 235),
                    fx(1.0, 150, 80, 200),
                ]),
                false,
            ),
            GradientPreset::Erase => (Gradient::new(vec![Stop::new(0.0, Primary, 1.0), Stop::new(1.0, Primary, 0.0)]), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px_of(d: &mut Document, x: u32, y: u32) -> [u8; 4] {
        let mut out = [0u8; 4];
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([x, y, x + 1, y + 1], false, &mut |b, st, ox, oy, _| {
            let i = ((y - oy) as usize * st + (x - ox) as usize) * 4;
            out.copy_from_slice(&b[i..i + 4]);
        });
        d.end_stroke();
        out
    }

    fn bw() -> Gradient {
        let mut g = Gradient::new(vec![Stop::new(0.0, StopColor::Fixed([0.0; 3]), 1.0), Stop::new(1.0, StopColor::Fixed([1.0; 3]), 1.0)]);
        g.dither = false;
        g
    }

    const P: [f32; 3] = [0.0; 3];
    const S: [f32; 3] = [1.0; 3];

    #[test]
    fn linear_endpoints_and_midpoint() {
        let g = bw();
        let lut = g.build_lut(P, S);
        assert_eq!(lut[0], [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(lut[LUT_N - 1], [1.0, 1.0, 1.0, 1.0]);
        let mid = lut[LUT_N / 2][0];
        assert!((mid - 0.5).abs() < 0.002);
        let m = Mapper::new([0.0, 0.0], [100.0, 0.0], &g).unwrap();
        assert_eq!(m.t(0.0, 5.0), 0.0);
        assert_eq!(m.t(100.0, 5.0), 1.0);
        assert!((m.t(50.0, 0.0) - 0.5).abs() < 1e-6);
        assert_eq!(m.t(-30.0, 0.0), 0.0);
        assert_eq!(m.t(300.0, 0.0), 1.0);
    }

    #[test]
    fn applies_to_layer() {
        let mut d = Document::new(101, 4);
        d.apply_gradient([0.0, 0.0], [101.0, 0.0], &bw(), P, S, GradientBlend::default()).unwrap();
        assert!(px_of(&mut d, 0, 0)[0] <= 2);
        assert!(px_of(&mut d, 100, 0)[0] >= 253);
        let mid = px_of(&mut d, 50, 2)[0] as i32;
        assert!((mid - 128).abs() <= 2, "mid {mid}");
        assert_eq!(px_of(&mut d, 50, 2)[3], 255);
    }

    #[test]
    fn radial_symmetric() {
        let mut g = bw();
        g.shape = GradShape::Radial;
        let m = Mapper::new([50.0, 50.0], [80.0, 50.0], &g).unwrap();
        let a = m.t(50.0 + 12.0, 50.0 + 5.0);
        assert!((a - m.t(50.0 - 12.0, 50.0 - 5.0)).abs() < 1e-6);
        assert!((a - m.t(50.0 - 5.0, 50.0 + 12.0)).abs() < 1e-6);
        assert_eq!(m.t(50.0, 50.0), 0.0);
        assert_eq!(m.t(200.0, 50.0), 1.0);
    }

    #[test]
    fn repeat_and_reflect_periodic() {
        let mut g = bw();
        g.repeat = GradRepeat::Repeat;
        let m = Mapper::new([0.0, 0.0], [10.0, 0.0], &g).unwrap();
        assert!((m.t(3.0, 0.0) - m.t(13.0, 0.0)).abs() < 1e-5);
        assert!((m.t(3.0, 0.0) - m.t(-7.0, 0.0)).abs() < 1e-5);
        g.repeat = GradRepeat::Reflect;
        let m = Mapper::new([0.0, 0.0], [10.0, 0.0], &g).unwrap();
        assert!((m.t(3.0, 0.0) - m.t(17.0, 0.0)).abs() < 1e-5);
        assert!((m.t(3.0, 0.0) - m.t(23.0, 0.0)).abs() < 1e-5);
        assert!((m.t(12.0, 0.0) - 0.8).abs() < 1e-5);
    }

    #[test]
    fn reverse_flips() {
        let mut g = bw();
        g.reverse = true;
        let m = Mapper::new([0.0, 0.0], [10.0, 0.0], &g).unwrap();
        assert_eq!(m.t(0.0, 0.0), 1.0);
    }

    #[test]
    fn respects_selection() {
        let mut d = Document::new(40, 10);
        d.select_rect([10.0, 0.0, 20.0, 10.0], false, SelectMode::New);
        d.apply_gradient([0.0, 0.0], [40.0, 0.0], &bw(), P, S, GradientBlend::default()).unwrap();
        assert_eq!(px_of(&mut d, 5, 5)[3], 0);
        assert_eq!(px_of(&mut d, 25, 5)[3], 0);
        assert_eq!(px_of(&mut d, 15, 5)[3], 255);
    }

    #[test]
    fn undo_restores() {
        let mut d = Document::new(32, 8);
        d.apply_gradient([0.0, 0.0], [32.0, 0.0], &bw(), P, S, GradientBlend::default()).unwrap();
        assert_eq!(px_of(&mut d, 3, 3)[3], 255);
        assert!(d.undo());
        assert_eq!(px_of(&mut d, 3, 3)[3], 0);
    }

    #[test]
    fn erase_reduces_alpha() {
        let mut d = Document::new(64, 4);
        let mut solid = bw();
        solid.stops = vec![Stop::new(0.0, StopColor::Fixed([1.0, 0.0, 0.0]), 1.0), Stop::new(1.0, StopColor::Fixed([1.0, 0.0, 0.0]), 1.0)];
        d.apply_gradient([0.0, 0.0], [64.0, 0.0], &solid, P, S, GradientBlend::default()).unwrap();
        let (mut fade, _) = GradientPreset::Erase.build();
        fade.dither = false;
        let gb = GradientBlend { erase: true, ..Default::default() };
        d.apply_gradient([0.0, 0.0], [64.0, 0.0], &fade, P, S, gb).unwrap();
        let (a0, a1) = (px_of(&mut d, 1, 1)[3], px_of(&mut d, 62, 1)[3]);
        assert!(a0 < 15 && a1 > 240, "{a0} {a1}");
        let mid = px_of(&mut d, 32, 1)[3] as i32;
        assert!((mid - 127).abs() <= 4, "{mid}");
    }

    #[test]
    fn dither_keeps_mean() {
        let mut g = bw();
        g.dither = true;
        let mut d = Document::new(256, 64);
        // Gradiente muy suave (0..0.2 de gris a lo largo de 256 px) para que el tramado importe.
        g.stops = vec![Stop::new(0.0, StopColor::Fixed([0.0; 3]), 1.0), Stop::new(1.0, StopColor::Fixed([0.2; 3]), 1.0)];
        d.apply_gradient([0.0, 0.0], [256.0, 0.0], &g, P, S, GradientBlend::default()).unwrap();
        let mut sum = 0.0f64;
        let mut want = 0.0f64;
        for x in 0..256u32 {
            for y in 0..64u32 {
                sum += px_of(&mut d, x, y)[0] as f64;
                want += (x as f64 + 0.5) / 256.0 * 0.2 * 255.0;
            }
        }
        let n = 256.0 * 64.0;
        assert!((sum / n - want / n).abs() < 0.3, "{} vs {}", sum / n, want / n);
    }

    #[test]
    fn stripe_hard_edges() {
        let (g, _) = GradientPreset::Stripe.build();
        let lut = g.build_lut([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert_eq!(lut[10], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(lut[1000], [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn perf_full_1080p() {
        let mut d = Document::new(1920, 1080);
        let (mut g, _) = GradientPreset::Sunset.build();
        g.dither = true;
        let t = std::time::Instant::now();
        for _ in 0..3 {
            d.apply_gradient([0.0, 0.0], [1920.0, 1080.0], &g, P, S, GradientBlend::default()).unwrap();
        }
        eprintln!("apply_gradient 1080p (media de 3): {:.1} ms", t.elapsed().as_secs_f32() * 1000.0 / 3.0);
    }
}
