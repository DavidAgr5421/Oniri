//! Búfer de trazo: acumula la cobertura del trazo (con densidad por sello) en teselas dispersas y
//! recompone la capa como `base_previa ⊕ trazo · opacidad`. Así la opacidad es POR TRAZO (los sellos
//! superpuestos nunca superan la opacidad del trazo) y la densidad es POR SELLO (acumulación).

use super::params::StrokeBlend;
use super::texture::PaperTex;
use crate::tiles::Canvas;

pub const TS: usize = 64;
const TSU: u32 = TS as u32;
const PX: usize = TS * TS;

pub type Rect = [u32; 4];

pub struct SbTile {
    /// Cobertura acumulada del trazo, 0..65535.
    pub alpha: [u16; PX],
    pub rgb: [u8; PX * 3],
    /// Estado previo de la capa en esta tesela (RGBA no premultiplicado).
    pub base: [u8; PX * 4],
    /// Refuerzo de borde (agua), 0..255 (lazy).
    pub edge: Option<Box<[u8; PX]>>,
    /// Alfa del color destino en modo `replace` (difuminar/dedo/clonar), 0..255 (lazy).
    pub ta: Option<Box<[u8; PX]>>,
}

impl SbTile {
    fn new() -> Box<Self> {
        Box::new(Self { alpha: [0; PX], rgb: [0; PX * 3], base: [0; PX * 4], edge: None, ta: None })
    }
    fn clear(&mut self) {
        self.alpha.fill(0);
        if let Some(ta) = self.ta.as_deref_mut() {
            ta.fill(0);
        }
        if let Some(edge) = self.edge.as_deref_mut() {
            edge.fill(0);
        }
    }
}

/// Textura aplicada a todo el trazo al componer.
pub struct TexComp<'a> {
    pub mode: super::params::TextureMode,
    pub tex: &'a PaperTex,
    pub scale: f32,
    pub lut: &'a [f32; 256],
    pub density: f32,
}

/// Refuerzo del borde acuoso al componer.
#[derive(Clone, Copy)]
pub struct EdgeComp {
    pub alpha_gain: f32,
    pub value_gain: f32,
}

pub struct CompositeCfg<'a> {
    /// Modo "reemplazo": el trazo interpola hacia un color destino (con su alfa) en vez de superponerse.
    pub replace: bool,
    pub blend: StrokeBlend,
    pub opacity: f32,
    pub tex: Option<TexComp<'a>>,
    pub edge: Option<EdgeComp>,
}

#[derive(Default)]
pub struct StrokeBuf {
    pub w: u32,
    pub h: u32,
    pub tx: u32,
    pub ty: u32,
    /// Ver `CompositeCfg::replace`.
    pub replace: bool,
    tiles: Vec<Option<Box<SbTile>>>,
    used: Vec<u32>,
    pool: Vec<Box<SbTile>>,
}

impl StrokeBuf {
    /// Prepara el búfer para un documento de `w × h` y libera lo del trazo anterior.
    pub fn reset(&mut self, w: u32, h: u32) {
        self.release_all();
        if self.w != w || self.h != h || self.tiles.is_empty() {
            self.w = w;
            self.h = h;
            self.tx = w.div_ceil(TSU).max(1);
            self.ty = h.div_ceil(TSU).max(1);
            self.tiles.clear();
            self.tiles.resize_with((self.tx * self.ty) as usize, || None);
        }
    }

    pub fn release_all(&mut self) {
        for i in self.used.drain(..) {
            if let Some(mut t) = self.tiles[i as usize].take() {
                t.clear();
                if self.pool.len() < 192 {
                    self.pool.push(t);
                }
            }
        }
    }

    pub fn used_tiles(&self) -> &[u32] {
        &self.used
    }

    #[inline]
    pub fn tile(&self, idx: u32) -> Option<&SbTile> {
        self.tiles.get(idx as usize).and_then(|t| t.as_deref())
    }

    #[inline]
    pub fn tile_mut(&mut self, idx: u32) -> Option<&mut SbTile> {
        self.tiles.get_mut(idx as usize).and_then(|t| t.as_deref_mut())
    }

    /// Devuelve la tesela `(tx, ty)`, creándola y capturando el estado previo de la capa si es nueva.
    pub fn ensure(&mut self, canvas: &mut dyn Canvas, tx: u32, ty: u32) -> &mut SbTile {
        let idx = (ty * self.tx + tx) as usize;
        if self.tiles[idx].is_none() {
            let mut t = self.pool.pop().unwrap_or_else(SbTile::new);
            let (x0, y0) = (tx * TSU, ty * TSU);
            let rect = [x0, y0, (x0 + TSU).min(self.w), (y0 + TSU).min(self.h)];
            let base = &mut t.base;
            let mut copied_full = false;
            canvas.for_each_chunk_mut(rect, false, &mut |buf, stride, ox, oy, area| {
                if area == [x0, y0, x0 + TSU, y0 + TSU] && stride == TS {
                    base.copy_from_slice(&buf[..PX * 4]);
                    copied_full = true;
                    return;
                }
                if !copied_full {
                    base.fill(0);
                    copied_full = true;
                }
                for y in area[1]..area[3] {
                    let src = (((y - oy) as usize) * stride + (area[0] - ox) as usize) * 4;
                    let dst = (((y - y0) as usize) * TS + (area[0] - x0) as usize) * 4;
                    let n = (area[2] - area[0]) as usize * 4;
                    base[dst..dst + n].copy_from_slice(&buf[src..src + n]);
                }
            });
            if !copied_full {
                base.fill(0);
            }
            self.tiles[idx] = Some(t);
            self.used.push(idx as u32);
        }
        self.tiles[idx].as_mut().unwrap()
    }

    /// Rectángulo (en px de documento) que cubren las teselas usadas.
    pub fn bounds(&self) -> Option<Rect> {
        let mut r: Option<Rect> = None;
        for &i in &self.used {
            let (tx, ty) = (i % self.tx, i / self.tx);
            let t = [tx * TSU, ty * TSU, ((tx + 1) * TSU).min(self.w), ((ty + 1) * TSU).min(self.h)];
            r = Some(match r {
                None => t,
                Some(a) => [a[0].min(t[0]), a[1].min(t[1]), a[2].max(t[2]), a[3].max(t[3])],
            });
        }
        r
    }

    /// Píxel actual de la capa (base + trazo hasta ahora, sin textura de trazo) para el gancho de mezcla.
    pub fn sample(&self, x: i32, y: i32, opacity: f32) -> [u8; 4] {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return [0; 4];
        }
        let (x, y) = (x as u32, y as u32);
        let Some(t) = self.tile((y / TSU) * self.tx + x / TSU) else { return [0; 4] };
        self.px_of(t, ((y % TSU) as usize) * TS + (x % TSU) as usize, opacity)
    }

    #[inline]
    fn px_of(&self, t: &SbTile, li: usize, opacity: f32) -> [u8; 4] {
        let b = &t.base[li * 4..li * 4 + 4];
        let a = t.alpha[li] as f32 / 65535.0 * opacity;
        if a <= 0.0 {
            return [b[0], b[1], b[2], b[3]];
        }
        let c = &t.rgb[li * 3..li * 3 + 3];
        let ba = b[3] as f32 / 255.0;
        if self.replace {
            // Interpolación premultiplicada hacia (color destino, alfa destino).
            let ta = t.ta.as_deref().map_or(0u8, |a| a[li]) as f32 / 255.0;
            let out_a = ba * (1.0 - a) + ta * a;
            let mut o = [0u8; 4];
            if out_a > 1e-6 {
                for k in 0..3 {
                    let v = (b[k] as f32 * ba * (1.0 - a) + c[k] as f32 * ta * a) / out_a;
                    o[k] = (v + 0.5).clamp(0.0, 255.0) as u8;
                }
                o[3] = (out_a * 255.0 + 0.5).min(255.0) as u8;
            }
            return o;
        }
        let out_a = a + ba * (1.0 - a);
        let mut o = [0u8; 4];
        for k in 0..3 {
            let v = (c[k] as f32 * a + b[k] as f32 * ba * (1.0 - a)) / out_a.max(1e-6);
            o[k] = v.clamp(0.0, 255.0) as u8;
        }
        o[3] = (out_a * 255.0).min(255.0) as u8;
        o
    }

    /// Copia el rectángulo `[x0, y0, x0+w, y0+h)` (puede salirse del documento: fuera = transparente)
    /// a `out` (RGBA, `w*h*4`). Rápido: una búsqueda de tesela por tramo.
    pub fn read_rect(&self, x0: i32, y0: i32, w: usize, h: usize, opacity: f32, out: &mut [u8]) {
        for j in 0..h {
            let y = y0 + j as i32;
            let row = &mut out[j * w * 4..(j + 1) * w * 4];
            if y < 0 || y >= self.h as i32 {
                row.fill(0);
                continue;
            }
            let mut i = 0usize;
            while i < w {
                let x = x0 + i as i32;
                if x < 0 || x >= self.w as i32 {
                    row[i * 4..i * 4 + 4].fill(0);
                    i += 1;
                    continue;
                }
                let (ux, uy) = (x as u32, y as u32);
                let run = ((TSU - ux % TSU) as usize).min(w - i).min((self.w - ux) as usize);
                match self.tile((uy / TSU) * self.tx + ux / TSU) {
                    None => row[i * 4..(i + run) * 4].fill(0),
                    Some(t) => {
                        let li0 = ((uy % TSU) as usize) * TS + (ux % TSU) as usize;
                        for k in 0..run {
                            let px = self.px_of(t, li0 + k, opacity);
                            row[(i + k) * 4..(i + k) * 4 + 4].copy_from_slice(&px);
                        }
                    }
                }
                i += run;
            }
        }
    }

    /// Recompone `rect` en la capa a partir de la base previa y el trazo acumulado.
    pub fn composite_rect(&self, canvas: &mut dyn Canvas, rect: Rect, cfg: &CompositeCfg) {
        let rect = [rect[0], rect[1], rect[2].min(self.w), rect[3].min(self.h)];
        if rect[2] <= rect[0] || rect[3] <= rect[1] {
            return;
        }
        let erase = cfg.blend == StrokeBlend::Erase;
        canvas.for_each_chunk_mut(rect, !erase, &mut |buf, stride, ox, oy, area| {
            for y in area[1]..area[3] {
                let ty = y / TSU;
                let row = ((y - oy) as usize) * stride;
                let mut x = area[0];
                while x < area[2] {
                    let tx = x / TSU;
                    let run_end = ((tx + 1) * TSU).min(area[2]);
                    let Some(t) = self.tile(ty * self.tx + tx) else {
                        x = run_end;
                        continue;
                    };
                    let ly = (y % TSU) as usize;
                    for xx in x..run_end {
                        let li = ly * TS + (xx % TSU) as usize;
                        let a16 = t.alpha[li];
                        if a16 == 0 {
                            continue;
                        }
                        let mut sa = a16 as f32 * (1.0 / 65535.0);
                        if let Some(tc) = &cfg.tex {
                            let m = tc.lut[tc.tex.sample(xx as i32, y as i32, tc.scale) as usize];
                            sa = tc.mode.apply(sa, tc.density, m);
                        }
                        let mut dark = 0.0;
                        sa *= cfg.opacity;
                        if let Some(e) = &cfg.edge {
                            if let Some(edge) = t.edge.as_deref() {
                                let ev = edge[li] as f32 * (1.0 / 255.0);
                                if ev > 0.0 {
                                    sa = (sa * (1.0 + e.alpha_gain * ev)).min(1.0);
                                    dark = e.value_gain * ev;
                                }
                            }
                        }
                        let o = (row + (xx - ox) as usize) * 4;
                        let base = &t.base[li * 4..li * 4 + 4];
                        if erase {
                            let na = (base[3] as f32 * (1.0 - sa) + 0.5) as u8;
                            buf[o..o + 3].copy_from_slice(&base[..3]);
                            buf[o + 3] = na;
                            if na == 0 {
                                buf[o] = 0;
                                buf[o + 1] = 0;
                                buf[o + 2] = 0;
                            }
                            continue;
                        }
                        if cfg.replace {
                            let w = sa.min(1.0);
                            let ba = base[3] as f32 * (1.0 / 255.0);
                            let ta = t.ta.as_deref().map_or(0u8, |a| a[li]) as f32 * (1.0 / 255.0);
                            let out_a = ba * (1.0 - w) + ta * w;
                            if out_a <= 1e-6 {
                                buf[o..o + 4].fill(0);
                            } else {
                                for k in 0..3 {
                                    let v = (base[k] as f32 * ba * (1.0 - w) + t.rgb[li * 3 + k] as f32 * ta * w) / out_a;
                                    buf[o + k] = (v + 0.5).clamp(0.0, 255.0) as u8;
                                }
                                buf[o + 3] = (out_a * 255.0 + 0.5).min(255.0) as u8;
                            }
                            continue;
                        }
                        let rgb = &t.rgb[li * 3..li * 3 + 3];
                        let mut sc = [rgb[0] as f32, rgb[1] as f32, rgb[2] as f32];
                        if dark > 0.0 {
                            for c in &mut sc {
                                *c *= 1.0 - dark;
                            }
                        }
                        blend_pixel(&mut buf[o..o + 4], base, sc, sa, cfg.blend);
                    }
                    x = run_end;
                }
            }
        });
    }
}

#[inline]
fn blend_fn(mode: StrokeBlend, cb: f32, cs: f32) -> f32 {
    match mode {
        StrokeBlend::Multiply => cb * cs,
        StrokeBlend::Screen => 1.0 - (1.0 - cb) * (1.0 - cs),
        StrokeBlend::Overlay => {
            if cb <= 0.5 {
                2.0 * cb * cs
            } else {
                1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
            }
        }
        StrokeBlend::Add => (cb + cs).min(1.0),
        StrokeBlend::Darken => cb.min(cs),
        StrokeBlend::Lighten => cb.max(cs),
        _ => cs,
    }
}

/// Compone un color de origen (0..255, no premultiplicado) con alfa `sa` sobre `base` y escribe en `out`.
#[inline]
pub fn blend_pixel(out: &mut [u8], base: &[u8], sc: [f32; 3], sa: f32, mode: StrokeBlend) {
    let ab = base[3] as f32 * (1.0 / 255.0);
    if ab <= 0.0 || sa >= 1.0 && mode == StrokeBlend::Normal {
        if sa <= 0.0 {
            return;
        }
        out[0] = (sc[0] + 0.5).clamp(0.0, 255.0) as u8;
        out[1] = (sc[1] + 0.5).clamp(0.0, 255.0) as u8;
        out[2] = (sc[2] + 0.5).clamp(0.0, 255.0) as u8;
        out[3] = (sa * 255.0 + 0.5).min(255.0) as u8;
        return;
    }
    let ar = sa + ab * (1.0 - sa);
    if ar <= 0.0 {
        return;
    }
    if mode == StrokeBlend::Normal || mode == StrokeBlend::Erase {
        let inv_ar = 1.0 / ar;
        let k_dst = ab * (1.0 - sa);
        for k in 0..3 {
            let v = (sc[k] * sa + base[k] as f32 * k_dst) * inv_ar;
            out[k] = (v + 0.5).clamp(0.0, 255.0) as u8;
        }
    } else {
        let inv_ar = 1.0 / ar;
        for k in 0..3 {
            let cb = base[k] as f32 * (1.0 / 255.0);
            let cs = sc[k] * (1.0 / 255.0);
            let b = blend_fn(mode, cb, cs);
            let v = ((1.0 - sa) * ab * cb + sa * ((1.0 - ab) * cs + ab * b)) * inv_ar;
            out[k] = (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    out[3] = (ar * 255.0 + 0.5).min(255.0) as u8;
}
