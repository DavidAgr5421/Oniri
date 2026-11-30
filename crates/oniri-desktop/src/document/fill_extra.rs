//! Rellenos adicionales: lazo, "Cerrar y rellenar", "Rellenar restante" y "Quitar polvo".
//! Todos pintan en la capa activa con un único paso de historial y respetan selección y bloqueo
//! de alfa (a través de `after_stamp`).

use super::selection::{polygon_mask, stamp_capsule};
use super::*;

/// Copia la región `r` de una imagen RGBA `w` de ancho.
fn crop_rgba(full: &[u8], w: u32, r: Rect) -> Vec<u8> {
    let (rw, rh) = ((r[2] - r[0]) as usize, (r[3] - r[1]) as usize);
    let mut out = vec![0u8; rw * rh * 4];
    for y in 0..rh {
        let s = ((r[1] as usize + y) * w as usize + r[0] as usize) * 4;
        out[y * rw * 4..(y + 1) * rw * 4].copy_from_slice(&full[s..s + rw * 4]);
    }
    out
}

/// Caja de los puntos expandida `pad` px y recortada al documento.
fn points_region(pts: &[[f32; 2]], pad: f32, w: u32, h: u32) -> Option<Rect> {
    if pts.is_empty() {
        return None;
    }
    let minx = pts.iter().map(|p| p[0]).fold(f32::MAX, f32::min) - pad;
    let miny = pts.iter().map(|p| p[1]).fold(f32::MAX, f32::min) - pad;
    let maxx = pts.iter().map(|p| p[0]).fold(f32::MIN, f32::max) + pad;
    let maxy = pts.iter().map(|p| p[1]).fold(f32::MIN, f32::max) + pad;
    let r = [minx.floor().max(0.0) as u32, miny.floor().max(0.0) as u32, (maxx.ceil().max(0.0) as u32).min(w), (maxy.ceil().max(0.0) as u32).min(h)];
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

/// Elimina las componentes conexas (8 vecinos) de píxeles con alfa > 0 cuya área es menor que
/// `min_area`. Devuelve cuántas componentes se eliminaron.
pub fn remove_dust_rgba(rgba: &mut [u8], w: u32, h: u32, min_area: u32) -> u32 {
    let (w, h) = (w as usize, h as usize);
    let mut seen = vec![false; w * h];
    let mut removed = 0;
    let mut comp: Vec<u32> = Vec::new();
    for start in 0..w * h {
        if seen[start] || rgba[start * 4 + 3] == 0 {
            continue;
        }
        comp.clear();
        seen[start] = true;
        comp.push(start as u32);
        let mut head = 0;
        while head < comp.len() {
            let i = comp[head] as usize;
            head += 1;
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            for dy in -1..=1i32 {
                for dx in -1..=1i32 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let n = ny as usize * w + nx as usize;
                    if !seen[n] && rgba[n * 4 + 3] != 0 {
                        seen[n] = true;
                        comp.push(n as u32);
                    }
                }
            }
        }
        if (comp.len() as u32) < min_area {
            for &i in &comp {
                rgba[i as usize * 4..i as usize * 4 + 4].fill(0);
            }
            removed += 1;
        }
    }
    removed
}

/// Igual que [`remove_dust_rgba`] pero sobre una máscara de 1 byte por píxel (≠ 0 = ocupado).
pub fn remove_small_mask(mask: &mut [u8], w: u32, h: u32, min_area: u32) -> u32 {
    let mut rgba = vec![0u8; mask.len() * 4];
    for (i, &m) in mask.iter().enumerate() {
        rgba[i * 4 + 3] = m;
    }
    let n = remove_dust_rgba(&mut rgba, w, h, min_area);
    for (i, m) in mask.iter_mut().enumerate() {
        if rgba[i * 4 + 3] == 0 {
            *m = 0;
        }
    }
    n
}

impl Document {
    /// Pinta `color` en la capa activa con cobertura `cov` (0..255) dentro de `rect`.
    /// `cov` se indexa como `(y - origin[1]) * stride + (x - origin[0])`. Mezcla "sobre" con
    /// antialias. Devuelve los píxeles con cobertura > 0.
    pub fn paint_coverage(&mut self, cov: &[u8], origin: [u32; 2], stride: u32, rect: Rect, color: [u8; 4]) -> Result<u32, &'static str> {
        let Some(rect) = rect_clamp(rect, self.width, self.height) else { return Ok(0) };
        self.begin_stroke()?;
        let mut count = 0u32;
        if let Some(mut canvas) = self.stroke_canvas() {
            canvas.for_each_chunk_mut(rect, true, &mut |d, st, ox, oy, a| {
                for py in a[1]..a[3] {
                    let crow = ((py - origin[1]) * stride) as usize;
                    let drow = (py - oy) as usize * st;
                    for px in a[0]..a[2] {
                        let c = cov[crow + (px - origin[0]) as usize] as u32;
                        if c == 0 {
                            continue;
                        }
                        count += 1;
                        let i = (drow + (px - ox) as usize) * 4;
                        let sa = (c * color[3] as u32) as f32 / (255.0 * 255.0);
                        if sa >= 0.999 {
                            d[i..i + 4].copy_from_slice(&color);
                            continue;
                        }
                        let da = d[i + 3] as f32 / 255.0;
                        let oa = sa + da * (1.0 - sa);
                        for k in 0..3 {
                            let v = (color[k] as f32 * sa + d[i + k] as f32 * da * (1.0 - sa)) / oa;
                            d[i + k] = v.round().clamp(0.0, 255.0) as u8;
                        }
                        d[i + 3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            });
        }
        self.after_stamp(rect);
        self.end_stroke();
        Ok(count)
    }

    /// "Relleno con lazo": rellena el polígono directamente con `color` (antialias en el borde).
    pub fn lasso_fill(&mut self, pts: &[[f32; 2]], color: [u8; 4]) -> Result<u32, &'static str> {
        let (w, h) = (self.width, self.height);
        let Some(cov) = polygon_mask(w, h, pts) else { return Ok(0) };
        let Some(r) = points_region(pts, 1.0, w, h) else { return Ok(0) };
        self.paint_coverage(&cov, [0, 0], w, r, color)
    }

    /// "Cerrar y rellenar": rellena las zonas cerradas por líneas que quedan dentro del lazo.
    pub fn enclose_fill(
        &mut self,
        pts: &[[f32; 2]],
        color: [u8; 4],
        opts: &FillOptions,
        close_gap: i32,
        engine: &mut oniri_brush_core::SmartFillCore,
    ) -> Result<u32, &'static str> {
        let (w, h) = (self.width, self.height);
        let Some(cov) = polygon_mask(w, h, pts) else { return Ok(0) };
        let pad = (close_gap.max(0) + opts.area_scaling.max(0) + 2) as f32;
        let Some(r) = points_region(pts, pad, w, h) else { return Ok(0) };
        let (rw, rh) = (r[2] - r[0], r[3] - r[1]);
        let boundary = crop_rgba(&self.reference_rgba(opts.reference, opts.exclude_draft), w, r);
        let target = crop_rgba(&self.reference_rgba(FillReference::Editing, false), w, r);
        let mut lasso = vec![0u8; (rw * rh * 4) as usize];
        for y in 0..rh {
            for x in 0..rw {
                lasso[((y * rw + x) * 4 + 3) as usize] = cov[((r[1] + y) * w + r[0] + x) as usize];
            }
        }
        let n = engine.compute_enclose_fill_mask(&boundary, &target, &lasso, rw, rh, close_gap.max(0), opts.area_scaling);
        drop((boundary, target, lasso, cov));
        if n == 0 {
            return Ok(0);
        }
        // SAFETY: la máscara del motor mide al menos rw*rh tras el cálculo.
        let m = unsafe { std::slice::from_raw_parts(engine.get_mask_ptr(), (rw * rh) as usize) };
        let cov: Vec<u8> = m.iter().map(|&v| if v == 1 { 255 } else { 0 }).collect();
        self.paint_coverage(&cov, [r[0], r[1]], rw, r, color)
    }

    /// "Rellenar restante" (Fill leftover): el trazo `path` de radio `radius` rellena los huecos
    /// sin rellenar que toca; los islotes menores que `dust` px se descartan.
    #[allow(clippy::too_many_arguments)]
    pub fn leftover_fill(
        &mut self,
        path: &[[f32; 2]],
        radius: f32,
        color: [u8; 4],
        opts: &FillOptions,
        close_gap: i32,
        dust: u32,
        engine: &mut oniri_brush_core::SmartFillCore,
    ) -> Result<u32, &'static str> {
        let (w, h) = (self.width, self.height);
        let pad = radius + (close_gap.max(0) + opts.area_scaling.max(0) + 3) as f32;
        let Some(r) = points_region(path, pad, w, h) else { return Ok(0) };
        let (rw, rh) = (r[2] - r[0], r[3] - r[1]);
        let mut stroke = vec![0u8; (rw * rh) as usize];
        let local: Vec<[f32; 2]> = path.iter().map(|p| [p[0] - r[0] as f32, p[1] - r[1] as f32]).collect();
        for (i, p) in local.iter().enumerate() {
            let a = if i == 0 { *p } else { local[i - 1] };
            stamp_capsule(&mut stroke, rw, rh, a, *p, radius);
        }
        let mut stroke_rgba = vec![0u8; stroke.len() * 4];
        for (i, &c) in stroke.iter().enumerate() {
            stroke_rgba[i * 4 + 3] = c;
        }
        let boundary = crop_rgba(&self.reference_rgba(opts.reference, opts.exclude_draft), w, r);
        let target = crop_rgba(&self.reference_rgba(FillReference::Editing, false), w, r);
        let n = engine.compute_unfilled_area_mask(&boundary, &target, &stroke_rgba, rw, rh, close_gap.max(0), opts.area_scaling);
        drop((boundary, target, stroke_rgba, stroke));
        if n == 0 {
            return Ok(0);
        }
        // SAFETY: la máscara del motor mide al menos rw*rh tras el cálculo.
        let m = unsafe { std::slice::from_raw_parts(engine.get_mask_ptr(), (rw * rh) as usize) };
        let mut cov: Vec<u8> = m.iter().map(|&v| if v == 1 { 255 } else { 0 }).collect();
        if dust > 0 {
            remove_small_mask(&mut cov, rw, rh, dust);
        }
        self.paint_coverage(&cov, [r[0], r[1]], rw, r, color)
    }

    /// "Quitar polvo": borra de la capa activa (dentro de la selección, si hay) las manchas
    /// aisladas de menos de `min_area` px. Devuelve cuántas se eliminaron.
    pub fn remove_dust(&mut self, min_area: u32) -> Result<u32, &'static str> {
        let mut removed = 0;
        self.apply_filter_with(|rgba, w, h| removed = remove_dust_rgba(rgba, w, h, min_area))?;
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pinta píxeles en la capa activa según `f(x, y)`.
    fn paint(d: &mut Document, f: impl Fn(u32, u32) -> Option<[u8; 4]>) {
        let (w, h) = (d.width, d.height);
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([0, 0, w, h], true, &mut |buf, stride, ox, oy, a| {
            for y in a[1]..a[3] {
                for x in a[0]..a[2] {
                    if let Some(c) = f(x, y) {
                        let i = ((y - oy) as usize * stride + (x - ox) as usize) * 4;
                        buf[i..i + 4].copy_from_slice(&c);
                    }
                }
            }
        });
        d.after_stamp([0, 0, w, h]);
        d.end_stroke();
    }

    fn px(d: &Document, x: u32, y: u32) -> [u8; 4] {
        d.layers[d.active].surface(1).map(|s| s.pixel(x, y)).unwrap_or([0; 4])
    }

    const INK: [u8; 4] = [0, 0, 0, 255];
    const RED: [u8; 4] = [255, 0, 0, 255];

    fn ring(x0: u32, y0: u32, x1: u32, y1: u32) -> impl Fn(u32, u32) -> bool {
        move |x, y| {
            let inside = x >= x0 && x < x1 && y >= y0 && y < y1;
            let inner = x >= x0 + 2 && x < x1 - 2 && y >= y0 + 2 && y < y1 - 2;
            inside && !inner
        }
    }

    #[test]
    fn lasso_fill_polygon_and_selection() {
        let mut d = Document::new(80, 80);
        let tri = [[10.0, 10.0], [70.0, 10.0], [40.0, 70.0]];
        let n = d.lasso_fill(&tri, RED).unwrap();
        assert!(n > 1000);
        assert_eq!(px(&d, 40, 30), RED);
        assert_eq!(px(&d, 5, 5)[3], 0);
        // Borde con antialias.
        let edge: Vec<u8> = (0..80u32).flat_map(|y| (0..80u32).map(move |x| (x, y))).map(|(x, y)| px(&d, x, y)[3]).collect();
        assert!(edge.iter().any(|&a| a > 0 && a < 255), "alfas: {:?}", { let mut v = edge.clone(); v.sort(); v.dedup(); v });
        d.undo();
        assert_eq!(px(&d, 40, 30)[3], 0);
        // Respeta la selección.
        d.select_rect([0.0, 0.0, 40.0, 80.0], false, SelectMode::New);
        d.lasso_fill(&tri, RED).unwrap();
        assert_eq!(px(&d, 30, 30), RED);
        assert_eq!(px(&d, 50, 30)[3], 0);
    }

    #[test]
    fn enclose_fill_only_enclosed_inside_lasso() {
        let mut d = Document::new(120, 80);
        let (a, b) = (ring(20, 20, 60, 60), ring(70, 20, 110, 60));
        paint(&mut d, |x, y| (a(x, y) || b(x, y)).then_some(INK));
        let mut eng = oniri_brush_core::SmartFillCore::new();
        let opts = FillOptions { reference: FillReference::Editing, area_scaling: 0, ..Default::default() };
        // Lazo alrededor del primer anillo solamente.
        let lasso = [[10.0, 10.0], [65.0, 10.0], [65.0, 70.0], [10.0, 70.0]];
        let n = d.enclose_fill(&lasso, RED, &opts, 0, &mut eng).unwrap();
        assert!(n > 1000 && n < 40 * 40);
        assert_eq!(px(&d, 40, 40), RED);
        // Exterior del anillo (dentro del lazo) y segundo anillo sin rellenar.
        assert_eq!(px(&d, 15, 40)[3], 0);
        assert_eq!(px(&d, 90, 40)[3], 0);
        // La línea se conserva.
        assert_eq!(px(&d, 20, 40), INK);
    }

    #[test]
    fn leftover_fill_fills_gaps() {
        let mut d = Document::new(100, 100);
        // Dos zonas ya rellenas con un hueco de 6 px entre ellas.
        paint(&mut d, |x, y| ((10..90).contains(&y) && ((10..50).contains(&x) || (56..96).contains(&x))).then_some(INK));
        let mut eng = oniri_brush_core::SmartFillCore::new();
        let opts = FillOptions { reference: FillReference::Editing, area_scaling: 0, ..Default::default() };
        let n = d.leftover_fill(&[[53.0, 30.0], [53.0, 70.0]], 8.0, RED, &opts, 0, 10, &mut eng).unwrap();
        assert!(n > 100);
        assert_eq!(px(&d, 53, 50), RED);
        assert_eq!(px(&d, 53, 85)[3], 0, "fuera del trazo no se rellena");
        assert_eq!(px(&d, 30, 50), INK, "lo ya relleno no cambia");
    }

    #[test]
    fn remove_dust_keeps_big_islands() {
        let mut d = Document::new(60, 60);
        paint(&mut d, |x, y| {
            let speck = (5..7).contains(&x) && (5..7).contains(&y); // 4 px
            let big = (20..40).contains(&x) && (20..40).contains(&y); // 400 px
            (speck || big).then_some(INK)
        });
        let n = d.remove_dust(10).unwrap();
        assert_eq!(n, 1);
        assert_eq!(px(&d, 5, 5)[3], 0);
        assert_eq!(px(&d, 30, 30), INK);
        d.undo();
        assert_eq!(px(&d, 5, 5), INK);
    }

    #[test]
    fn remove_small_mask_threshold() {
        let mut m = vec![0u8; 100];
        m[11] = 1;
        for x in 40..50 {
            m[x] = 1;
        }
        assert_eq!(remove_small_mask(&mut m, 10, 10, 5), 1);
        assert_eq!(m[11], 0);
        assert_eq!(m[45], 1);
    }
}
