//! Borde acuoso: tras acabar el trazo se calcula, a partir de la cobertura acumulada, un mapa de
//! "borde" (alta cerca del contorno del trazo, 0 en el interior) que al componer refuerza la
//! opacidad y oscurece el color en el contorno para lograr un borde acuoso.

use super::params::WaterEdge;
use super::stroke_buf::{StrokeBuf, TS};

/// Separable box blur with zero boundary padding, writing into `dst` using reusable `tmp` and `col_acc`.
fn box_blur_into(src: &[f32], tmp: &mut [f32], dst: &mut [f32], col_acc: &mut [f32], w: usize, h: usize, r: usize) {
    if r == 0 {
        dst.copy_from_slice(src);
        return;
    }
    let inv = 1.0 / (2 * r + 1) as f32;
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
    // Row-major sliding-window vertical pass (L1 cache friendly).
    col_acc[..w].fill(0.0);
    for y in 0..(r + 1).min(h) {
        let srow = &tmp[y * w..(y + 1) * w];
        for (a, &s) in col_acc[..w].iter_mut().zip(srow.iter()) {
            *a += s;
        }
    }
    for y in 0..h {
        let out = &mut dst[y * w..(y + 1) * w];
        for (o, &a) in out.iter_mut().zip(col_acc[..w].iter()) {
            *o = a * inv;
        }
        if y + r + 1 < h {
            let add_row = &tmp[(y + r + 1) * w..(y + r + 2) * w];
            for (a, &s) in col_acc[..w].iter_mut().zip(add_row.iter()) {
                *a += s;
            }
        }
        if y >= r {
            let sub_row = &tmp[(y - r) * w..(y - r + 1) * w];
            for (a, &s) in col_acc[..w].iter_mut().zip(sub_row.iter()) {
                *a -= s;
            }
        }
    }
}

/// Desenfoque de caja separable con ceros fuera del dominio.
pub fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 {
        return src.to_vec();
    }
    let mut tmp = vec![0f32; w * h];
    let mut dst = vec![0f32; w * h];
    let mut col_acc = vec![0f32; w];
    box_blur_into(src, &mut tmp, &mut dst, &mut col_acc, w, h, r);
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
    let mut tmp = vec![0f32; w * h];
    let mut blurred = vec![0f32; w * h];
    let mut col_acc = vec![0f32; w];
    box_blur_into(&a, &mut tmp, &mut blurred, &mut col_acc, w, h, r);
    for (av, &bv) in a.iter_mut().zip(blurred.iter()) {
        *av = if *av > 0.0 { ((*av - bv) * 2.0).clamp(0.0, 1.0) } else { 0.0 };
    }
    let br = we.blur.round().clamp(0.0, 20.0) as usize;
    let edge_buf: &[f32] = if br >= 1 {
        box_blur_into(&a, &mut tmp, &mut blurred, &mut col_acc, w, h, br);
        &blurred
    } else {
        &a
    };
    for &i in &used {
        let (tx, ty) = ((i % tx_count) as usize, (i / tx_count) as usize);
        let Some(t) = buf.tile_mut(i) else { continue };
        let edge = t.edge.get_or_insert_with(|| Box::new([0; TS * TS]));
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
                edge[ly * TS + lx] = (edge_buf[(gy - by) * w + (gx - bx)].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
        }
    }
    true
}
