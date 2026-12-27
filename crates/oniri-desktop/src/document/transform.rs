//! Mover / Transformar (Ctrl+T): el contenido (selección o todo el cel) se "levanta" a una capa
//! flotante, la UI dibuja una vista previa transformada en GPU y al confirmar se remuestrea con
//! `TransformResampleCore`. Todo es UN paso de deshacer; cancelar restaura exactamente.

use super::*;
pub use oniri_brush_core::ResampleMode;
use oniri_brush_core::TransformResampleCore;

/// Píxeles levantados (RGBA no premultiplicado) y su posición original en el documento.
#[derive(Clone, Debug)]
pub struct Floating {
    pub rgba: Vec<u8>,
    pub w: u32,
    pub h: u32,
    /// Esquina superior izquierda original (px de documento).
    pub origin: [f32; 2],
    /// Cambia con cada levantamiento (para cachés de textura de la UI).
    pub rev: u64,
}

/// Transformación alrededor del centro del contenido flotante.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XForm {
    pub dx: f32,
    pub dy: f32,
    pub sx: f32,
    pub sy: f32,
    /// Radianes, sentido horario en pantalla (y hacia abajo).
    pub rot: f32,
}

impl Default for XForm {
    fn default() -> Self {
        Self { dx: 0.0, dy: 0.0, sx: 1.0, sy: 1.0, rot: 0.0 }
    }
}

impl XForm {
    /// Mapea un punto local del flotante (0..w, 0..h) a coordenadas de documento.
    pub fn map(&self, f: &Floating, p: [f32; 2]) -> [f32; 2] {
        let (hw, hh) = (f.w as f32 * 0.5, f.h as f32 * 0.5);
        let (qx, qy) = ((p[0] - hw) * self.sx, (p[1] - hh) * self.sy);
        let (s, c) = self.rot.sin_cos();
        [qx * c - qy * s + f.origin[0] + hw + self.dx, qx * s + qy * c + f.origin[1] + hh + self.dy]
    }

    /// Esquinas transformadas (sup-izq, sup-der, inf-der, inf-izq).
    pub fn corners(&self, f: &Floating) -> [[f32; 2]; 4] {
        let (w, h) = (f.w as f32, f.h as f32);
        [self.map(f, [0.0, 0.0]), self.map(f, [w, 0.0]), self.map(f, [w, h]), self.map(f, [0.0, h])]
    }

    /// Centro transformado (px de documento).
    pub fn center(&self, f: &Floating) -> [f32; 2] {
        self.map(f, [f.w as f32 * 0.5, f.h as f32 * 0.5])
    }
}

/// Caja ajustada al contenido (alfa > 0) de una superficie.
fn content_bounds(s: &TiledSurface) -> Option<Rect> {
    let mut r: Option<Rect> = None;
    for t in s.allocated_indices() {
        let tr = s.tile_rect(t);
        let tile = s.tile(t).unwrap();
        for y in tr[1]..tr[3] {
            for x in tr[0]..tr[2] {
                let i = ((((y - tr[1]) * TILE) + (x - tr[0])) * 4 + 3) as usize;
                if tile[i] > 0 {
                    r = Some(rect_union(r, [x, y, x + 1, y + 1]));
                }
            }
        }
    }
    r
}

impl Document {
    pub fn floating(&self) -> Option<&Floating> {
        self.floating.as_ref()
    }

    pub fn is_transforming(&self) -> bool {
        self.floating.is_some()
    }

    /// Levanta la selección (o todo el contenido del cel/capa activo) para transformarla.
    pub fn lift_for_transform(&mut self) -> Result<(), &'static str> {
        if self.floating.is_some() {
            return Ok(());
        }
        if self.editing_mask() {
            return Err("No se puede transformar la máscara");
        }
        let (w, h) = (self.width, self.height);
        let region = {
            let l = self.layers.get(self.active).ok_or("No hay capa activa")?;
            let surf = l.surface(self.frame).ok_or("La capa está vacía en este frame")?;
            let content = content_bounds(surf).ok_or("La capa está vacía en este frame")?;
            match &self.selection {
                Some(sel) => {
                    let b = sel.bounds;
                    let i = [b[0].max(content[0]), b[1].max(content[1]), b[2].min(content[2]), b[3].min(content[3])];
                    if i[2] <= i[0] || i[3] <= i[1] {
                        return Err("No hay dibujo dentro de la selección");
                    }
                    i
                }
                None => content,
            }
        };
        self.begin_stroke_for(StrokeIntent::Modify)?;
        let (rw, rh) = (region[2] - region[0], region[3] - region[1]);
        let mut rgba = vec![0u8; (rw * rh * 4) as usize];
        let sel_taken = self.selection.take();
        let canvas_opt = self.stroke_canvas();
        if let Some(mut canvas) = canvas_opt {
            let sel_mask = sel_taken.as_ref().map(|s| &s.mask);
            canvas.for_each_chunk_mut(region, false, &mut |d, stride, ox, oy, a| {
                for y in a[1]..a[3] {
                    for x in a[0]..a[2] {
                        let i = (((y - oy) as usize * stride) + (x - ox) as usize) * 4;
                        let m = sel_mask.map_or(255u32, |m| m[(y * w + x) as usize] as u32);
                        if m == 0 || d[i + 3] == 0 {
                            continue;
                        }
                        let o = (((y - region[1]) * rw + (x - region[0])) * 4) as usize;
                        rgba[o..o + 3].copy_from_slice(&d[i..i + 3]);
                        rgba[o + 3] = ((d[i + 3] as u32 * m) / 255) as u8;
                        d[i + 3] = ((d[i + 3] as u32 * (255 - m)) / 255) as u8;
                    }
                }
            });
            self.selection = sel_taken;
        } else {
            self.selection = sel_taken;
            return Err("No hay capa activa");
        }
        if let Some(s) = self.stroke.as_mut() {
            s.dirty = Some(rect_union(s.dirty, region));
        }
        self.mark_dirty(region);
        let rev = self.next_floating_rev();
        self.floating = Some(Floating { rgba, w: rw, h: rh, origin: [region[0] as f32, region[1] as f32], rev });
        let _ = h;
        Ok(())
    }

    /// Aplica la transformación y cierra la operación (un solo paso de deshacer).
    pub fn commit_transform(&mut self, x: XForm, mode: ResampleMode) {
        let Some(f) = self.floating.take() else { return };
        let (w, h) = (self.width, self.height);
        let cs = x.corners(&f);
        let minx = cs.iter().map(|c| c[0]).fold(f32::MAX, f32::min).floor().max(0.0);
        let miny = cs.iter().map(|c| c[1]).fold(f32::MAX, f32::min).floor().max(0.0);
        let maxx = cs.iter().map(|c| c[0]).fold(f32::MIN, f32::max).ceil().min(w as f32);
        let maxy = cs.iter().map(|c| c[1]).fold(f32::MIN, f32::max).ceil().min(h as f32);
        if maxx > minx && maxy > miny {
            let bbox = [minx as u32, miny as u32, maxx as u32, maxy as u32];
            let (bw, bh) = (bbox[2] - bbox[0], bbox[3] - bbox[1]);
            let c = x.center(&f);
            let inv = TransformResampleCore::compute_inverse_transform_matrix(
                f.w as f32 * 0.5,
                f.h as f32 * 0.5,
                c[0] - bbox[0] as f32 - 0.5,
                c[1] - bbox[1] as f32 - 0.5,
                x.sx,
                x.sy,
                x.rot,
            );
            // El remuestreador trabaja en centros de píxel: compensar el medio píxel de origen.
            let mut inv = inv;
            inv[4] -= 0.5;
            inv[5] -= 0.5;
            let out = TransformResampleCore::resample_affine(&f.rgba, f.w as usize, f.h as usize, bw as usize, bh as usize, &inv, mode);
            if let Some(mut canvas) = self.stroke_canvas() {
                canvas.for_each_chunk_mut(bbox, true, &mut |d, stride, ox, oy, a| {
                    for y in a[1]..a[3] {
                        for xx in a[0]..a[2] {
                            let o = (((y - bbox[1]) * bw + (xx - bbox[0])) * 4) as usize;
                            let sa = out[o + 3] as f32 / 255.0;
                            if sa <= 0.0 {
                                continue;
                            }
                            let i = (((y - oy) as usize * stride) + (xx - ox) as usize) * 4;
                            let da = d[i + 3] as f32 / 255.0;
                            let oa = sa + da * (1.0 - sa);
                            for k in 0..3 {
                                let v = (out[o + k] as f32 * sa + d[i + k] as f32 * da * (1.0 - sa)) / oa.max(1e-6);
                                d[i + k] = v.round().clamp(0.0, 255.0) as u8;
                            }
                            d[i + 3] = (oa * 255.0).round() as u8;
                        }
                    }
                });
            }
            // La selección se transforma con el contenido en CSP; aquí se descarta (sin enmascarar
            // la escritura del resultado ni aplicar lock_alpha contra el estado previo del cel).
            let sel = self.selection.take();
            if let Some(s) = self.stroke.as_mut() {
                s.dirty = Some(rect_union(s.dirty, bbox));
                if let Some(l) = self.layers.get_mut(s.layer_idx) {
                    l.vector_cache = None;
                }
            }
            if sel.is_some() {
                self.selection_rev += 1;
            }
        }
        self.end_stroke();
        self.mark_all_dirty();
    }

    /// Cancela: restaura las teselas originales; no deja entrada en el historial.
    pub fn cancel_transform(&mut self) {
        if self.floating.take().is_none() {
            return;
        }
        self.cancel_stroke();
    }
}

/// Homografía cuadrado unidad → cuadrilátero (esquinas TL, TR, BR, BL, en orden). Devuelve una
/// rejilla `n`×`n` (n ≥ 2) de puntos destino (fila mayor), uniforme en el cuadrado de origen.
/// Con un paralelogramo es afín exacta; con esquinas libres es la perspectiva real.
pub fn homography_grid(c: [[f32; 2]; 4], n: usize) -> Vec<[f32; 2]> {
    let n = n.max(2);
    let (x0, y0, x1, y1, x2, y2, x3, y3) = (c[0][0], c[0][1], c[1][0], c[1][1], c[2][0], c[2][1], c[3][0], c[3][1]);
    let (dx1, dx2, dx3) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (dy1, dy2, dy3) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let den = dx1 * dy2 - dy1 * dx2;
    let (g, h) = if (dx3.abs() < 1e-6 && dy3.abs() < 1e-6) || den.abs() < 1e-9 {
        (0.0, 0.0)
    } else {
        ((dx3 * dy2 - dy3 * dx2) / den, (dx1 * dy3 - dy1 * dx3) / den)
    };
    let (a, b, cc) = (x1 - x0 + g * x1, x3 - x0 + h * x3, x0);
    let (d, e, f) = (y1 - y0 + g * y1, y3 - y0 + h * y3, y0);
    let mut out = Vec::with_capacity(n * n);
    for j in 0..n {
        for i in 0..n {
            let (u, v) = (i as f32 / (n - 1) as f32, j as f32 / (n - 1) as f32);
            let w = g * u + h * v + 1.0;
            let w = if w.abs() < 1e-6 { 1e-6 } else { w };
            out.push([(a * u + b * v + cc) / w, (d * u + e * v + f) / w]);
        }
    }
    out
}

/// Muestreo bilineal (alfa premultiplicado) con borde fijo; `nearest` toma el texel que contiene el punto.
fn mesh_sample(src: &[u8], w: usize, h: usize, u: f32, v: f32, nearest: bool) -> [u8; 4] {
    if nearest {
        let (x, y) = ((u.floor() as i64).clamp(0, w as i64 - 1) as usize, (v.floor() as i64).clamp(0, h as i64 - 1) as usize);
        let i = (y * w + x) * 4;
        return [src[i], src[i + 1], src[i + 2], src[i + 3]];
    }
    // Centros de texel en +0.5; pegar a enteros evita el error de coma flotante en la identidad.
    let snap = |t: f32| {
        let r = t.round();
        if (t - r).abs() < 2e-3 {
            r
        } else {
            t
        }
    };
    let (x, y) = (snap(u - 0.5).clamp(0.0, w as f32 - 1.0), snap(v - 0.5).clamp(0.0, h as f32 - 1.0));
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let ws = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
    let idx = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)];
    let mut acc = [0.0f32; 4];
    for k in 0..4 {
        if ws[k] <= 0.0 {
            continue;
        }
        let i = (idx[k].1 * w + idx[k].0) * 4;
        let a = src[i + 3] as f32 * ws[k];
        acc[0] += src[i] as f32 * a;
        acc[1] += src[i + 1] as f32 * a;
        acc[2] += src[i + 2] as f32 * a;
        acc[3] += a;
    }
    if acc[3] <= 0.0 {
        return [0; 4];
    }
    [
        (acc[0] / acc[3]).round().clamp(0.0, 255.0) as u8,
        (acc[1] / acc[3]).round().clamp(0.0, 255.0) as u8,
        (acc[2] / acc[3]).round().clamp(0.0, 255.0) as u8,
        acc[3].round().clamp(0.0, 255.0) as u8,
    ]
}

/// Rasteriza un triángulo destino con coordenadas de textura `uv` (en px del flotante).
#[allow(clippy::too_many_arguments)]
fn raster_tri(out: &mut [u8], bbox: Rect, p: [[f32; 2]; 3], uv: [[f32; 2]; 3], src: &[u8], sw: usize, sh: usize, nearest: bool) {
    let (bw, bh) = ((bbox[2] - bbox[0]) as usize, (bbox[3] - bbox[1]) as usize);
    let (ox, oy) = (bbox[0] as f32, bbox[1] as f32);
    let q = [[p[0][0] - ox, p[0][1] - oy], [p[1][0] - ox, p[1][1] - oy], [p[2][0] - ox, p[2][1] - oy]];
    let det = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1]) - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1]);
    if det.abs() < 1e-9 {
        return;
    }
    let minx = q.iter().map(|v| v[0]).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
    let maxx = (q.iter().map(|v| v[0]).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(bw);
    let miny = q.iter().map(|v| v[1]).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
    let maxy = (q.iter().map(|v| v[1]).fold(f32::MIN, f32::max).ceil().max(0.0) as usize).min(bh);
    let inv_det = 1.0 / det;
    let eps = -1e-4;
    let e2y = q[2][1] - q[0][1];
    let e2x = q[2][0] - q[0][0];
    let e1x = q[1][0] - q[0][0];
    let e1y = q[1][1] - q[0][1];
    for y in miny..maxy {
        let dy = (y as f32 + 0.5) - q[0][1];
        for x in minx..maxx {
            let dx = (x as f32 + 0.5) - q[0][0];
            let l1 = (dx * e2y - e2x * dy) * inv_det;
            let l2 = (e1x * dy - dx * e1y) * inv_det;
            let l0 = 1.0 - l1 - l2;
            if l0 < eps || l1 < eps || l2 < eps {
                continue;
            }
            let u = l0 * uv[0][0] + l1 * uv[1][0] + l2 * uv[2][0];
            let v = l0 * uv[0][1] + l1 * uv[1][1] + l2 * uv[2][1];
            let px4 = mesh_sample(src, sw, sh, u, v, nearest);
            let o = (y * bw + x) * 4;
            out[o..o + 4].copy_from_slice(&px4);
        }
    }
}

impl Document {
    /// Aplica una transformación de malla: `pts` son `gx`×`gy` puntos destino (px de documento,
    /// fila mayor) que corresponden a una rejilla uniforme sobre el contenido flotante. Un solo
    /// paso de deshacer, igual que `commit_transform`.
    pub fn commit_mesh_transform(&mut self, gx: usize, gy: usize, pts: &[[f32; 2]], mode: ResampleMode) {
        let Some(f) = self.floating.take() else { return };
        let (w, h) = (self.width, self.height);
        if gx >= 2 && gy >= 2 && pts.len() == gx * gy {
            let minx = pts.iter().map(|c| c[0]).fold(f32::MAX, f32::min).floor().max(0.0);
            let miny = pts.iter().map(|c| c[1]).fold(f32::MAX, f32::min).floor().max(0.0);
            let maxx = pts.iter().map(|c| c[0]).fold(f32::MIN, f32::max).ceil().min(w as f32);
            let maxy = pts.iter().map(|c| c[1]).fold(f32::MIN, f32::max).ceil().min(h as f32);
            if maxx > minx && maxy > miny {
                let bbox = [minx as u32, miny as u32, maxx as u32, maxy as u32];
                let (bw, bh) = ((bbox[2] - bbox[0]) as usize, (bbox[3] - bbox[1]) as usize);
                let mut out = vec![0u8; bw * bh * 4];
                let (fw, fh) = (f.w as f32, f.h as f32);
                let nearest = mode == ResampleMode::Nearest;
                let uv = |i: usize, j: usize| [fw * i as f32 / (gx - 1) as f32, fh * j as f32 / (gy - 1) as f32];
                for j in 0..gy - 1 {
                    for i in 0..gx - 1 {
                        let (p00, p10, p11, p01) = (pts[j * gx + i], pts[j * gx + i + 1], pts[(j + 1) * gx + i + 1], pts[(j + 1) * gx + i]);
                        let (t00, t10, t11, t01) = (uv(i, j), uv(i + 1, j), uv(i + 1, j + 1), uv(i, j + 1));
                        raster_tri(&mut out, bbox, [p00, p10, p11], [t00, t10, t11], &f.rgba, f.w as usize, f.h as usize, nearest);
                        raster_tri(&mut out, bbox, [p00, p11, p01], [t00, t11, t01], &f.rgba, f.w as usize, f.h as usize, nearest);
                    }
                }
                if let Some(mut canvas) = self.stroke_canvas() {
                    canvas.for_each_chunk_mut(bbox, true, &mut |d, stride, ox, oy, a| {
                        for y in a[1]..a[3] {
                            for xx in a[0]..a[2] {
                                let o = ((y - bbox[1]) as usize * bw + (xx - bbox[0]) as usize) * 4;
                                let sa = out[o + 3] as f32 / 255.0;
                                if sa <= 0.0 {
                                    continue;
                                }
                                let i = (((y - oy) as usize * stride) + (xx - ox) as usize) * 4;
                                let da = d[i + 3] as f32 / 255.0;
                                let oa = sa + da * (1.0 - sa);
                                for k in 0..3 {
                                    let v = (out[o + k] as f32 * sa + d[i + k] as f32 * da * (1.0 - sa)) / oa.max(1e-6);
                                    d[i + k] = v.round().clamp(0.0, 255.0) as u8;
                                }
                                d[i + 3] = (oa * 255.0).round() as u8;
                            }
                        }
                    });
                }
                let sel = self.selection.take();
                if let Some(s) = self.stroke.as_mut() {
                    s.dirty = Some(rect_union(s.dirty, bbox));
                    if let Some(l) = self.layers.get_mut(s.layer_idx) {
                        l.vector_cache = None;
                    }
                }
                if sel.is_some() {
                    self.selection_rev += 1;
                }
            }
        }
        self.end_stroke();
        self.mark_all_dirty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(d: &mut Document, x: u32, y: u32) {
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([x, y, x + 4, y + 4], true, &mut |b, st, ox, oy, a| {
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&[200, 0, 0, 255]);
                }
            }
        });
        d.after_stamp([x, y, x + 4, y + 4]);
        d.end_stroke();
    }

    #[test]
    fn move_is_one_undo_and_cancel_restores() {
        let mut d = Document::new(128, 128);
        dot(&mut d, 10, 10);
        d.lift_for_transform().unwrap();
        assert_eq!(d.layers[d.active].surface(1).unwrap().pixel(11, 11)[3], 0); // levantado
        d.commit_transform(XForm { dx: 50.0, dy: 20.0, ..Default::default() }, ResampleMode::Nearest);
        let s = d.layers[d.active].surface(1).unwrap();
        assert_eq!(s.pixel(61, 31), [200, 0, 0, 255]);
        assert_eq!(s.pixel(11, 11)[3], 0);
        d.undo();
        let s = d.layers[d.active].surface(1).unwrap();
        assert_eq!(s.pixel(11, 11), [200, 0, 0, 255]);
        assert_eq!(s.pixel(61, 31)[3], 0);
        // Cancelar no cambia nada.
        d.lift_for_transform().unwrap();
        d.cancel_transform();
        assert_eq!(d.layers[d.active].surface(1).unwrap().pixel(11, 11), [200, 0, 0, 255]);
    }

    #[test]
    fn scale_doubles_size() {
        let mut d = Document::new(128, 128);
        dot(&mut d, 40, 40); // 4×4 en 40..44
        d.lift_for_transform().unwrap();
        d.commit_transform(XForm { sx: 2.0, sy: 2.0, ..Default::default() }, ResampleMode::Nearest);
        let s = d.layers[d.active].surface(1).unwrap();
        // Centro 42,42; tamaño 8×8 → 38..46.
        assert_eq!(s.pixel(39, 39)[3], 255);
        assert_eq!(s.pixel(45, 45)[3], 255);
        assert_eq!(s.pixel(36, 36)[3], 0);
    }

    fn identity_mesh(f: &Floating, gx: usize, gy: usize) -> Vec<[f32; 2]> {
        let mut v = Vec::new();
        for j in 0..gy {
            for i in 0..gx {
                v.push([f.origin[0] + f.w as f32 * i as f32 / (gx - 1) as f32, f.origin[1] + f.h as f32 * j as f32 / (gy - 1) as f32]);
            }
        }
        v
    }

    fn snapshot(d: &Document) -> Vec<u8> {
        d.layers[d.active].surface(1).unwrap().to_rgba()
    }

    #[test]
    fn mesh_identity_is_pixel_exact() {
        for (gx, gy) in [(2, 2), (4, 3), (10, 10)] {
            let mut d = Document::new(128, 128);
            dot(&mut d, 30, 30);
            // Contenido con bordes suaves y colores variados.
            d.begin_stroke().unwrap();
            d.stroke_canvas().unwrap().for_each_chunk_mut([20, 20, 70, 60], true, &mut |b, st, ox, oy, a| {
                for yy in a[1]..a[3] {
                    for xx in a[0]..a[2] {
                        let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                        b[i..i + 4].copy_from_slice(&[(xx * 5) as u8, (yy * 3) as u8, 90, ((xx + yy) * 4 % 256) as u8 | 1]);
                    }
                }
            });
            d.after_stamp([20, 20, 70, 60]);
            d.end_stroke();
            let before = snapshot(&d);
            d.lift_for_transform().unwrap();
            let pts = identity_mesh(d.floating().unwrap(), gx, gy);
            d.commit_mesh_transform(gx, gy, &pts, ResampleMode::Bilinear);
            let after = snapshot(&d);
            let diffs: Vec<usize> = (0..after.len()).filter(|&i| after[i] != before[i]).collect();
            assert!(diffs.is_empty(), "malla {gx}x{gy}: {} difs, primero px ({},{}) antes {:?} despues {:?}", diffs.len(), diffs.first().map_or(0, |i| i / 4 % 128), diffs.first().map_or(0, |i| i / 4 / 128), diffs.first().map(|&i| &before[i / 4 * 4..i / 4 * 4 + 4]), diffs.first().map(|&i| &after[i / 4 * 4..i / 4 * 4 + 4]));
            // Una identidad exacta no cambia ninguna tesela: no deja entrada de historial.
        }
    }

    #[test]
    fn mesh_corner_moves_content() {
        let mut d = Document::new(128, 128);
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([20, 20, 60, 60], true, &mut |b, st, ox, oy, a| {
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&[0, 200, 0, 255]);
                }
            }
        });
        d.after_stamp([20, 20, 60, 60]);
        d.end_stroke();
        d.lift_for_transform().unwrap();
        let mut pts = identity_mesh(d.floating().unwrap(), 2, 2);
        pts[3] = [100.0, 100.0]; // esquina inferior derecha
        d.commit_mesh_transform(2, 2, &pts, ResampleMode::Bilinear);
        let s = d.layers[d.active].surface(1).unwrap();
        assert_eq!(s.pixel(21, 21)[3], 255); // esquina fija
        assert!(s.pixel(95, 95)[3] > 200, "la esquina llegó a 100,100");
        assert_eq!(s.pixel(110, 110)[3], 0);
        assert_eq!(s.pixel(25, 90)[3], 0); // fuera del cuadrilátero
        assert!(d.undo());
        assert_eq!(d.layers[d.active].surface(1).unwrap().pixel(55, 55)[3], 255);
        assert_eq!(d.layers[d.active].surface(1).unwrap().pixel(95, 95)[3], 0);
    }

    #[test]
    fn homography_affine_and_corners() {
        let g = homography_grid([[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]], 3);
        assert!((g[4][0] - 5.0).abs() < 1e-4 && (g[4][1] - 5.0).abs() < 1e-4);
        let q = homography_grid([[0.0, 0.0], [10.0, 0.0], [8.0, 10.0], [2.0, 10.0]], 5);
        assert_eq!(q[0], [0.0, 0.0]);
        assert!((q[24][0] - 8.0).abs() < 1e-3 && (q[24][1] - 10.0).abs() < 1e-3);
        assert!((q[4][0] - 10.0).abs() < 1e-3);
    }

    #[test]
    fn mesh_commit_time() {
        let mut d = Document::new(1920, 1080);
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([200, 100, 1200, 900], true, &mut |b, st, ox, oy, a| {
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&[(xx % 256) as u8, (yy % 256) as u8, 80, 255]);
                }
            }
        });
        d.after_stamp([200, 100, 1200, 900]);
        d.end_stroke();
        d.lift_for_transform().unwrap();
        let mut pts = identity_mesh(d.floating().unwrap(), 10, 10);
        pts[55] = [pts[55][0] + 60.0, pts[55][1] - 40.0];
        let t0 = std::time::Instant::now();
        d.commit_mesh_transform(10, 10, &pts, ResampleMode::Bilinear);
        println!("MESH_COMMIT_MS 1000x800 malla 10x10: {:.1}", t0.elapsed().as_secs_f32() * 1000.0);
    }
}
