//! Borde acuoso: tras acabar el trazo se calcula, a partir de la cobertura acumulada, un mapa de
//! "borde" (alta cerca del contorno del trazo, 0 en el interior) que al componer refuerza la
//! opacidad y oscurece el color en el contorno, como las acuarelas CSP.

use super::params::WaterEdge;
use super::stroke_buf::{StrokeBuf, TS};

/// Desenfoque de caja separable con ceros fuera del dominio.
pub fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 {
        return src.to_vec();
    }
    let inv = 1.0 / (2 * r + 1) as f32;
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out = &mut tmp[y * w..(y + 1) * w];
        let mut acc: f32 = row[..(r + 1).min(w)].iter().sum();
        for x in 0..w {
            out[x] = acc * inv;
            if x + r + 1 < w {
                acc += row[x + r + 1];
            }
            if x >= r {
                acc -= row[x - r];
            }
        }
    }
    let mut dst = vec![0f32; w * h];
    for x in 0..w {
        let mut acc = 0.0;
        for y in 0..(r + 1).min(h) {
            acc += tmp[y * w + x];
        }
        for y in 0..h {
            dst[y * w + x] = acc * inv;
            if y + r + 1 < h {
                acc += tmp[(y + r + 1) * w + x];
            }
            if y >= r {
                acc -= tmp[(y - r) * w + x];
            }
        }
    }
    dst
}

/// Rellena el plano `edge` de las teselas del trazo. Devuelve `false` si no se pudo (dominio enorme).
pub fn compute_edges(buf: &mut StrokeBuf, we: &WaterEdge) -> bool {
    let Some(b) = buf.bounds() else { return false };
    let (bx, by) = (b[0] as usize, b[1] as usize);
    let (w, h) = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
    if w * h > 12_000_000 {
        return false;
    }
    let mut a = vec![0f32; w * h];
    let tx_count = buf.tx;
    let used: Vec<u32> = buf.used_tiles().to_vec();
    for &i in &used {
        let (tx, ty) = ((i % tx_count) as usize, (i / tx_count) as usize);
        let Some(t) = buf.tile(i) else { continue };
        for ly in 0..TS {
            let gy = ty * TS + ly;
            if gy < by || gy >= by + h {
                continue;
            }
            for lx in 0..TS {
                let gx = tx * TS + lx;
                if gx < bx || gx >= bx + w {
                    continue;
                }
                a[(gy - by) * w + (gx - bx)] = t.alpha[ly * TS + lx] as f32 * (1.0 / 65535.0);
            }
        }
    }
    let r = we.radius.round().clamp(1.0, 40.0) as usize;
    let blurred = box_blur(&a, w, h, r);
    let mut e: Vec<f32> = a.iter().zip(&blurred).map(|(a, b)| if *a > 0.0 { ((a - b) * 2.0).clamp(0.0, 1.0) } else { 0.0 }).collect();
    let br = we.blur.round().clamp(0.0, 20.0) as usize;
    if br >= 1 {
        e = box_blur(&e, w, h, br);
    }
    for &i in &used {
        let (tx, ty) = ((i % tx_count) as usize, (i / tx_count) as usize);
        let Some(t) = buf.tile_mut(i) else { continue };
        for ly in 0..TS {
            let gy = ty * TS + ly;
            if gy < by || gy >= by + h {
                continue;
            }
            for lx in 0..TS {
                let gx = tx * TS + lx;
                if gx < bx || gx >= bx + w {
                    continue;
                }
                t.edge[ly * TS + lx] = (e[(gy - by) * w + (gx - bx)].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
    }
    true
}
