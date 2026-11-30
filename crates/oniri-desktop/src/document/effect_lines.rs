//! Generador de líneas de efecto de cómic: concentración (focus), velocidad (paralelas) y destello
//! (flash). Cada línea es un polígono convexo con perfil de ancho decreciente en los extremos; se
//! rasteriza por barrido con cobertura exacta en horizontal y 8 submuestras verticales (AA), en
//! bandas de filas en paralelo (rayon). Determinista para una misma semilla.

use super::Document;
use crate::brush_engine::noise::Rng;
use rayon::prelude::*;
use std::f32::consts::TAU;

/// Nombre de la capa creada.
pub const LAYER_NAME: &str = "Líneas de efecto";
/// Submuestras verticales por píxel.
const SUB: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EffectKind {
    /// Líneas que convergen en un centro (elipse interior libre).
    Focus,
    /// Líneas paralelas con un ángulo.
    Speed,
    /// Púas radiales con contorno dentado.
    Flash,
}

impl EffectKind {
    pub const ALL: [EffectKind; 3] = [Self::Focus, Self::Speed, Self::Flash];
    pub fn name(self) -> &'static str {
        match self {
            Self::Focus => "Concentración",
            Self::Speed => "Velocidad",
            Self::Flash => "Destello",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectParams {
    pub kind: EffectKind,
    pub seed: u32,
    pub count: u32,
    pub color: [u8; 3],
    /// 0..1.
    pub opacity: f32,
    /// Centro en px de documento (concentración, destello y zona libre de velocidad).
    pub center: [f32; 2],
    /// Semiejes de la elipse interior (px): sin líneas en concentración/velocidad; base de las púas en destello.
    pub inner_rx: f32,
    pub inner_ry: f32,
    /// Alcance: radio exterior máximo desde el centro (concentración y destello).
    pub reach: f32,
    /// 0..1: reducción aleatoria de la longitud.
    pub length_jitter: f32,
    /// Grosor máximo en px (en destello: multiplicador de la anchura de la base de la púa).
    pub width: f32,
    /// 0..1: reducción aleatoria del grosor.
    pub width_jitter: f32,
    /// 0..1: fracción de la línea con afilado al inicio / al final.
    pub taper_start: f32,
    pub taper_end: f32,
    /// 0..1: irregularidad del reparto angular (concentración / destello).
    pub angle_jitter: f32,
    /// Líneas por grupo y hueco angular entre grupos (0..1) en concentración.
    pub group: u32,
    pub gap: f32,
    /// Velocidad: ángulo en grados y rango de longitudes.
    pub angle: f32,
    pub len_min: f32,
    pub len_max: f32,
    /// Destello: dentado 0..1 y relleno del círculo central.
    pub jag: f32,
    pub fill_center: bool,
}

impl EffectParams {
    /// Valores por defecto razonables para un documento `w × h`.
    pub fn default_for(kind: EffectKind, w: u32, h: u32) -> Self {
        let (wf, hf) = (w as f32, h as f32);
        let m = wf.min(hf);
        let base = Self {
            kind,
            seed: 1,
            count: 200,
            color: [0, 0, 0],
            opacity: 1.0,
            center: [wf * 0.5, hf * 0.5],
            inner_rx: m * 0.22,
            inner_ry: m * 0.22,
            reach: (wf * wf + hf * hf).sqrt() * 0.6,
            length_jitter: 0.45,
            width: 5.0,
            width_jitter: 0.6,
            taper_start: 0.85,
            taper_end: 0.0,
            angle_jitter: 0.8,
            group: 1,
            gap: 0.0,
            angle: 0.0,
            len_min: m * 0.3,
            len_max: m * 0.9,
            jag: 0.6,
            fill_center: true,
        };
        match kind {
            EffectKind::Focus => base,
            EffectKind::Speed => Self {
                count: 140,
                width: 3.5,
                taper_start: 0.5,
                taper_end: 0.5,
                inner_rx: 0.0,
                inner_ry: 0.0,
                ..base
            },
            EffectKind::Flash => Self {
                count: 48,
                width: 1.0,
                taper_start: 0.0,
                taper_end: 1.0,
                inner_rx: m * 0.2,
                inner_ry: m * 0.2,
                reach: m * 0.75,
                length_jitter: 0.5,
                ..base
            },
        }
    }
}

/// Polígono convexo de hasta 8 vértices.
#[derive(Clone, Copy, Debug)]
pub struct Poly {
    v: [[f32; 2]; 8],
    n: usize,
    ymin: f32,
    ymax: f32,
    xmin: f32,
    xmax: f32,
}

impl Poly {
    fn new(pts: &[[f32; 2]]) -> Self {
        let mut v = [[0.0; 2]; 8];
        let n = pts.len().min(8);
        v[..n].copy_from_slice(&pts[..n]);
        let (mut ymin, mut ymax, mut xmin, mut xmax) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for p in &v[..n] {
            ymin = ymin.min(p[1]);
            ymax = ymax.max(p[1]);
            xmin = xmin.min(p[0]);
            xmax = xmax.max(p[0]);
        }
        Self { v, n, ymin, ymax, xmin, xmax }
    }

    /// Intervalo `[xl, xr]` del polígono (convexo) en la ordenada `y`.
    #[inline]
    fn span(&self, y: f32) -> Option<(f32, f32)> {
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        let mut prev = self.v[self.n - 1];
        for i in 0..self.n {
            let cur = self.v[i];
            if (prev[1] <= y && y < cur[1]) || (cur[1] <= y && y < prev[1]) {
                let t = (y - prev[1]) / (cur[1] - prev[1]);
                let x = prev[0] + (cur[0] - prev[0]) * t;
                lo = lo.min(x);
                hi = hi.max(x);
            }
            prev = cur;
        }
        (hi > lo).then_some((lo, hi))
    }
}

/// Línea de `a` a `b` con ancho máximo `w` y afilado inicial/final (fracciones de la longitud).
fn line_poly(a: [f32; 2], b: [f32; 2], w: f32, ts: f32, te: f32) -> Option<Poly> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let len = (dx * dx + dy * dy).sqrt();
    if len < 0.5 || w <= 0.0 {
        return None;
    }
    let (ux, uy) = (dx / len, dy / len);
    let (nx, ny) = (-uy, ux);
    let (mut ts, mut te) = (ts.clamp(0.0, 1.0), te.clamp(0.0, 1.0));
    if ts + te > 1.0 {
        let k = 1.0 / (ts + te);
        ts *= k;
        te *= k;
    }
    // (t, semiancho)
    let hw = w * 0.5;
    let mut prof: [(f32, f32); 4] = [(0.0, 0.0); 4];
    let mut k = 0;
    prof[k] = (0.0, if ts > 0.0 { 0.0 } else { hw });
    k += 1;
    if ts > 0.0 {
        prof[k] = (ts, hw);
        k += 1;
    }
    if te > 0.0 && (1.0 - te) > ts + 1e-4 {
        prof[k] = (1.0 - te, hw);
        k += 1;
    }
    prof[k] = (1.0, if te > 0.0 { 0.0 } else { hw });
    k += 1;
    let mut pts = [[0.0f32; 2]; 8];
    let mut m = 0;
    for &(t, h) in &prof[..k] {
        pts[m] = [a[0] + dx * t + nx * h, a[1] + dy * t + ny * h];
        m += 1;
    }
    for &(t, h) in prof[..k].iter().rev() {
        if m < 8 {
            pts[m] = [a[0] + dx * t - nx * h, a[1] + dy * t - ny * h];
            m += 1;
        }
    }
    Some(Poly::new(&pts[..m]))
}

/// Radio de la elipse `(rx, ry)` en la dirección `(cx, sy)` (coseno/seno).
#[inline]
fn ellipse_radius(rx: f32, ry: f32, c: f32, s: f32) -> f32 {
    let (rx, ry) = (rx.max(0.001), ry.max(0.001));
    1.0 / ((c / rx).powi(2) + (s / ry).powi(2)).sqrt()
}

/// Genera los polígonos (en px de documento) de los parámetros dados.
pub fn polygons(p: &EffectParams, w: u32, h: u32) -> Vec<Poly> {
    let mut rng = Rng::new(p.seed.wrapping_mul(0x9E37_79B1).wrapping_add(0x1234));
    let n = p.count.clamp(1, 2000) as usize;
    let mut out = Vec::with_capacity(n + 1);
    let (cx, cy) = (p.center[0], p.center[1]);
    let wj = |rng: &mut Rng| 1.0 - p.width_jitter.clamp(0.0, 1.0) * rng.next_f32();
    match p.kind {
        EffectKind::Focus => {
            let group = p.group.max(1) as usize;
            let ngroups = n.div_ceil(group);
            let span = 1.0 - p.gap.clamp(0.0, 0.95);
            for i in 0..n {
                let (gi, ii) = (i / group, i % group);
                let slot = (gi as f32 + (ii as f32 + 0.5 + (rng.next_f32() - 0.5) * p.angle_jitter) / group as f32 * span) / ngroups as f32;
                let a = slot * TAU;
                let (c, s) = (a.cos(), a.sin());
                let r_in = ellipse_radius(p.inner_rx, p.inner_ry, c, s);
                let r_out = (p.reach * (1.0 - p.length_jitter.clamp(0.0, 1.0) * rng.next_f32())).max(r_in + 4.0);
                let wd = p.width * wj(&mut rng);
                if let Some(poly) = line_poly([cx + c * r_in, cy + s * r_in], [cx + c * r_out, cy + s * r_out], wd, p.taper_start, p.taper_end) {
                    out.push(poly);
                }
            }
        }
        EffectKind::Speed => {
            let ang = p.angle.to_radians();
            let (ax, ay) = (ang.cos(), ang.sin());
            let (nx, ny) = (-ay, ax);
            let corners = [[0.0, 0.0], [w as f32, 0.0], [w as f32, h as f32], [0.0, h as f32]];
            let (mut amin, mut amax, mut nmin, mut nmax) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
            for c in corners {
                let (pa, pn) = (c[0] * ax + c[1] * ay, c[0] * nx + c[1] * ny);
                amin = amin.min(pa);
                amax = amax.max(pa);
                nmin = nmin.min(pn);
                nmax = nmax.max(pn);
            }
            let (lo, hi) = (p.len_min.min(p.len_max).max(4.0), p.len_min.max(p.len_max).max(5.0));
            for i in 0..n {
                let off = nmin + (i as f32 + rng.next_f32()) / n as f32 * (nmax - nmin);
                let len = lo + (hi - lo) * rng.next_f32();
                let s0 = amin - len * 0.5 + (amax - amin + len) * rng.next_f32();
                let (a, b) = ([ax * s0 + nx * off, ay * s0 + ny * off], [ax * (s0 + len) + nx * off, ay * (s0 + len) + ny * off]);
                if p.inner_rx > 0.0 && p.inner_ry > 0.0 {
                    // Zona libre: se descartan las líneas cuyo punto medio cae en la elipse.
                    let (mx, my) = ((a[0] + b[0]) * 0.5 - cx, (a[1] + b[1]) * 0.5 - cy);
                    if (mx / p.inner_rx).powi(2) + (my / p.inner_ry).powi(2) < 1.0 {
                        rng.next_f32();
                        continue;
                    }
                }
                let wd = p.width * wj(&mut rng);
                if let Some(poly) = line_poly(a, b, wd, p.taper_start, p.taper_end) {
                    out.push(poly);
                }
            }
        }
        EffectKind::Flash => {
            let step = TAU / n as f32;
            for i in 0..n {
                let a = (i as f32 + (rng.next_f32() - 0.5) * p.angle_jitter.clamp(0.0, 1.0)) * step;
                let (c, s) = (a.cos(), a.sin());
                let r_in = ellipse_radius(p.inner_rx, p.inner_ry, c, s).max(6.0);
                let len = p.reach * (1.0 - p.length_jitter.clamp(0.0, 1.0) * rng.next_f32());
                let r_tip = len.max(r_in + 8.0);
                // Base de la púa: cubre ~ el paso angular × `width` (se solapa con las vecinas).
                let hw = (r_in * (step * 0.5 * (0.7 + 0.5 * rng.next_f32()) * p.width)).max(1.0);
                // Punta desplazada lateralmente → contorno dentado.
                let shift = (rng.next_f32() - 0.5) * 2.0 * p.jag.clamp(0.0, 1.0) * step * r_tip * 0.5;
                let (nx, ny) = (-s, c);
                let base_l = [cx + c * r_in * 0.9 + nx * hw, cy + s * r_in * 0.9 + ny * hw];
                let base_r = [cx + c * r_in * 0.9 - nx * hw, cy + s * r_in * 0.9 - ny * hw];
                let tip = [cx + c * r_tip + nx * shift, cy + s * r_tip + ny * shift];
                out.push(Poly::new(&[base_l, tip, base_r]));
            }
        }
    }
    out
}

/// Elipse central rellena del destello `[cx, cy, rx, ry]` (si procede).
pub fn center_disc(p: &EffectParams) -> Option<[f32; 4]> {
    (p.kind == EffectKind::Flash && p.fill_center && p.inner_rx > 1.0 && p.inner_ry > 1.0).then(|| [p.center[0], p.center[1], p.inner_rx * 0.97, p.inner_ry * 0.97])
}

/// Rasteriza una banda de filas `[y0, y1)` acumulando cobertura (unión alfa) en `alpha`.
fn raster_band(polys: &[Poly], disc: Option<[f32; 4]>, w: usize, y0: usize, y1: usize, alpha: &mut [f32]) {
    if let Some([cx, cy, rx, ry]) = disc {
        let ya = ((cy - ry - 1.0).floor().max(y0 as f32)) as usize;
        let yb = (((cy + ry + 1.0).ceil().max(0.0)) as usize).min(y1);
        let (xa, xb) = (((cx - rx - 1.0).floor().max(0.0)) as usize, (((cx + rx + 1.0).ceil().max(0.0)) as usize).min(w));
        let m = rx.min(ry);
        for y in ya..yb {
            for x in xa..xb {
                let d = (((x as f32 + 0.5 - cx) / rx).powi(2) + ((y as f32 + 0.5 - cy) / ry).powi(2)).sqrt();
                let cov = (0.5 - (d - 1.0) * m).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let a = &mut alpha[(y - y0) * w + x];
                    *a += cov * (1.0 - *a);
                }
            }
        }
    }
    let mut acc = vec![0.0f32; w + 2];
    let mut diff = vec![0.0f32; w + 2];
    let wt = 1.0 / SUB as f32;
    let wf = w as f32;
    for poly in polys {
        if poly.xmax <= 0.0 || poly.xmin >= wf {
            continue;
        }
        let py0 = (poly.ymin.floor().max(y0 as f32)) as usize;
        let py1 = ((poly.ymax.ceil().max(0.0)) as usize).min(y1);
        if py0 >= py1 {
            continue;
        }
        for y in py0..py1 {
            let (mut lo, mut hi) = (usize::MAX, 0usize);
            for k in 0..SUB {
                let ys = y as f32 + (k as f32 + 0.5) / SUB as f32;
                let Some((xl, xr)) = poly.span(ys) else { continue };
                let (xl, xr) = (xl.max(0.0), xr.min(wf));
                if xr <= xl {
                    continue;
                }
                let (il, ir) = (xl as usize, xr as usize);
                lo = lo.min(il);
                hi = hi.max(ir);
                if il == ir {
                    acc[il] += wt * (xr - xl);
                } else {
                    acc[il] += wt * ((il + 1) as f32 - xl);
                    acc[ir] += wt * (xr - ir as f32);
                    if ir > il + 1 {
                        diff[il + 1] += wt;
                        diff[ir] -= wt;
                    }
                }
            }
            if lo == usize::MAX {
                continue;
            }
            let row = &mut alpha[(y - y0) * w..(y - y0 + 1) * w];
            let mut run = 0.0f32;
            for x in lo..=hi {
                run += diff[x];
                let cov = (acc[x] + run).clamp(0.0, 1.0);
                acc[x] = 0.0;
                diff[x] = 0.0;
                if x < w && cov > 0.0 {
                    row[x] += cov * (1.0 - row[x]);
                }
            }
            diff[hi + 1] = 0.0;
        }
    }
}

/// Renderiza las líneas a RGBA (sin premultiplicar) de `ceil(w * scale) × ceil(h * scale)` píxeles.
/// Con `scale < 1` (vista previa) la geometría se reduce en proporción. Devuelve `(ancho, alto, píxeles)`.
pub fn render_rgba(p: &EffectParams, w: u32, h: u32, scale: f32) -> (u32, u32, Vec<u8>) {
    let scale = scale.clamp(0.02, 1.0);
    let (rw, rh) = (((w as f32 * scale).ceil() as u32).max(1), ((h as f32 * scale).ceil() as u32).max(1));
    let mut polys = polygons(p, w, h);
    let disc = center_disc(p).map(|d| [d[0] * scale, d[1] * scale, d[2] * scale, d[3] * scale]);
    if scale != 1.0 {
        for poly in &mut polys {
            let pts: Vec<[f32; 2]> = poly.v[..poly.n].iter().map(|q| [q[0] * scale, q[1] * scale]).collect();
            *poly = Poly::new(&pts);
        }
    }
    let (rwu, rhu) = (rw as usize, rh as usize);
    let mut out = vec![0u8; rwu * rhu * 4];
    let band = 32usize;
    let op = p.opacity.clamp(0.0, 1.0);
    out.par_chunks_mut(rwu * 4 * band).enumerate().for_each(|(bi, chunk)| {
        let y0 = bi * band;
        let rows = chunk.len() / (rwu * 4);
        let mut alpha = vec![0.0f32; rwu * rows];
        raster_band(&polys, disc, rwu, y0, y0 + rows, &mut alpha);
        for (i, a) in alpha.iter().enumerate() {
            if *a > 0.0 {
                let o = i * 4;
                chunk[o] = p.color[0];
                chunk[o + 1] = p.color[1];
                chunk[o + 2] = p.color[2];
                chunk[o + 3] = (a * op * 255.0 + 0.5) as u8;
            }
        }
    });
    (rw, rh, out)
}

impl Document {
    /// Crea una capa "Líneas de efecto" con el resultado (un único paso de deshacer).
    pub fn add_effect_lines_layer(&mut self, p: &EffectParams) {
        let (w, h) = (self.width, self.height);
        let (rw, rh, px) = render_rgba(p, w, h, 1.0);
        self.add_image_layer(LAYER_NAME, &px, rw, rh);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coverage(px: &[u8]) -> usize {
        px.chunks_exact(4).filter(|p| p[3] > 0).count()
    }

    #[test]
    fn deterministic_and_seeded() {
        for kind in EffectKind::ALL {
            let p = EffectParams::default_for(kind, 400, 300);
            let (_, _, a) = render_rgba(&p, 400, 300, 1.0);
            let (_, _, b) = render_rgba(&p, 400, 300, 1.0);
            assert_eq!(a, b, "{kind:?} no determinista");
            let q = EffectParams { seed: 99, ..p.clone() };
            let (_, _, c) = render_rgba(&q, 400, 300, 1.0);
            assert_ne!(a, c, "{kind:?}: la semilla no cambia el resultado");
        }
    }

    #[test]
    fn counts_and_coverage_sane() {
        for kind in EffectKind::ALL {
            let p = EffectParams::default_for(kind, 640, 480);
            let polys = polygons(&p, 640, 480);
            assert!(polys.len() >= p.count as usize - 5 && polys.len() <= p.count as usize + 70, "{kind:?}: {} polígonos", polys.len());
            let (_, _, px) = render_rgba(&p, 640, 480, 1.0);
            let cov = coverage(&px) as f32 / (640.0 * 480.0);
            assert!(cov > 0.01 && cov < 0.85, "{kind:?}: cobertura {cov}");
            // Color y opacidad respetados.
            assert!(px.chunks_exact(4).filter(|q| q[3] > 0).all(|q| q[..3] == p.color));
        }
    }

    #[test]
    fn focus_keeps_inner_ellipse_clear() {
        let mut p = EffectParams::default_for(EffectKind::Focus, 400, 400);
        p.center = [200.0, 200.0];
        p.inner_rx = 60.0;
        p.inner_ry = 60.0;
        let (_, _, px) = render_rgba(&p, 400, 400, 1.0);
        for y in 0..400u32 {
            for x in 0..400u32 {
                let d = (((x as f32 - 200.0).powi(2) + (y as f32 - 200.0).powi(2))).sqrt();
                if d < 55.0 {
                    assert_eq!(px[((y * 400 + x) * 4 + 3) as usize], 0, "tinta dentro de la elipse en ({x},{y})");
                }
            }
        }
        assert!(coverage(&px) > 1000);
    }

    #[test]
    fn speed_lines_follow_angle_and_antialias() {
        let mut p = EffectParams::default_for(EffectKind::Speed, 300, 300);
        p.angle = 0.0;
        p.count = 60;
        let (_, _, px) = render_rgba(&p, 300, 300, 1.0);
        // Horizontales: la tinta de una columna es mucho menor que la de una fila "ocupada".
        let max_row: usize = (0..300usize).map(|y| (0..300usize).filter(|&x| px[(y * 300 + x) * 4 + 3] > 0).count()).max().unwrap();
        let max_col: usize = (0..300usize).map(|x| (0..300usize).filter(|&y| px[(y * 300 + x) * 4 + 3] > 0).count()).max().unwrap();
        assert!(max_row > 120 && max_col < max_row, "fila {max_row} columna {max_col}");
        // Borde con alfa intermedio (antialias).
        assert!(px.chunks_exact(4).any(|q| q[3] > 20 && q[3] < 235));
    }

    #[test]
    fn flash_fills_center() {
        let p = EffectParams::default_for(EffectKind::Flash, 400, 400);
        let (_, _, px) = render_rgba(&p, 400, 400, 1.0);
        assert_eq!(px[((200 * 400 + 200) * 4 + 3) as usize], 255);
    }

    #[test]
    fn fast_1080p_300_lines() {
        let mut p = EffectParams::default_for(EffectKind::Focus, 1920, 1080);
        p.count = 300;
        let t0 = std::time::Instant::now();
        let (_, _, px) = render_rgba(&p, 1920, 1080, 1.0);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        eprintln!("líneas de efecto 1080p ×300: {ms:.1} ms (debug)");
        assert!(coverage(&px) > 10_000);
        // En depuración es mucho más lento; solo se vigila un límite holgado.
        assert!(ms < 3000.0, "{ms} ms");
    }

    /// Hoja de muestras (solo si `ONIRI_DECO_SHEET` apunta a un directorio).
    #[test]
    fn dump_effect_sheet() {
        let Ok(dir) = std::env::var("ONIRI_DECO_SHEET") else { return };
        for kind in EffectKind::ALL {
            let mut p = EffectParams::default_for(kind, 960, 540);
            p.count = if kind == EffectKind::Speed { 90 } else { p.count };
            p.angle = -20.0;
            let (w, h, px) = render_rgba(&p, 960, 540, 1.0);
            let mut img = image::RgbaImage::new(w, h);
            for (i, q) in px.chunks_exact(4).enumerate() {
                let a = q[3] as f32 / 255.0;
                let v = (255.0 * (1.0 - a) + q[0] as f32 * a) as u8;
                img.put_pixel(i as u32 % w, i as u32 / w, image::Rgba([v, v, v, 255]));
            }
            img.save(format!("{dir}/fx_{kind:?}.png")).unwrap();
        }
    }

    #[test]
    fn layer_added_and_undone() {
        let mut doc = Document::new(200, 120);
        let before = doc.layers.len();
        let p = EffectParams::default_for(EffectKind::Focus, 200, 120);
        doc.add_effect_lines_layer(&p);
        assert_eq!(doc.layers.len(), before + 1);
        assert_eq!(doc.layers[doc.active].name, LAYER_NAME);
        assert!(doc.undo());
        assert_eq!(doc.layers.len(), before);
        assert!(doc.redo());
        assert_eq!(doc.layers.len(), before + 1);
    }
}
