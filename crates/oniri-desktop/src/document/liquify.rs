//! Licuar: deformación local con campo de desplazamientos por píxel.
//!
//! Al empezar se copia la capa activa (`src`) y se crea un campo `disp` (identidad = 0). Cada
//! paso compone el desplazamiento del pincel con el campo (`F_nuevo(p) = F_viejo(p - m(p))`) y
//! vuelve a muestrear SOLO la ventana del pincel desde `src` (bilineal), de modo que no hay
//! degradación acumulada. El resultado pasa por `after_stamp` (selección y bloqueo de alfa) y
//! todo el gesto es UN paso de deshacer (sesión de trazo por teselas).

use super::*;

/// Modo de deformación.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LiquifyMode {
    /// Empujar: el contenido sigue al puntero.
    #[default]
    Push,
    /// Expandir: el contenido se aleja del centro.
    Expand,
    /// Contraer: el contenido se acerca al centro.
    Pinch,
    /// Girar en sentido horario.
    TwirlCw,
    /// Girar en sentido antihorario.
    TwirlCcw,
    /// Empujar hacia la izquierda de la dirección del trazo.
    PushLeft,
    /// Empujar hacia la derecha de la dirección del trazo.
    PushRight,
    /// Restaurar el contenido original bajo el pincel.
    Restore,
}

impl LiquifyMode {
    pub const ALL: [LiquifyMode; 8] = [
        LiquifyMode::Push,
        LiquifyMode::Expand,
        LiquifyMode::Pinch,
        LiquifyMode::TwirlCw,
        LiquifyMode::TwirlCcw,
        LiquifyMode::PushLeft,
        LiquifyMode::PushRight,
        LiquifyMode::Restore,
    ];

    pub fn name(self) -> &'static str {
        match self {
            LiquifyMode::Push => "Empujar",
            LiquifyMode::Expand => "Expandir",
            LiquifyMode::Pinch => "Contraer",
            LiquifyMode::TwirlCw => "Girar (horario)",
            LiquifyMode::TwirlCcw => "Girar (antihorario)",
            LiquifyMode::PushLeft => "Empujar a la izquierda",
            LiquifyMode::PushRight => "Empujar a la derecha",
            LiquifyMode::Restore => "Restaurar",
        }
    }

    /// Los modos radiales actúan en cada tick mientras se mantiene pulsado; los de empuje, por movimiento.
    pub fn is_continuous(self) -> bool {
        matches!(self, LiquifyMode::Expand | LiquifyMode::Pinch | LiquifyMode::TwirlCw | LiquifyMode::TwirlCcw | LiquifyMode::Restore)
    }
}

pub(super) struct LiquifySession {
    /// RGBA no premultiplicado del cel al empezar (tamaño del documento).
    src: Vec<u8>,
    /// Desplazamiento de muestreo por píxel: la posición de origen es `p + disp[p]`.
    disp: Vec<[f32; 2]>,
    /// Límite de trabajo (límites de la selección o documento completo).
    region: Rect,
}

#[inline]
fn sample_src(src: &[u8], w: u32, h: u32, x: f32, y: f32) -> [u8; 4] {
    let (x0f, y0f) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0f, y - y0f);
    let (x0, y0) = (x0f as i64, y0f as i64);
    let mut acc = [0.0f32; 4];
    let ws = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
    let offs = [(0i64, 0i64), (1, 0), (0, 1), (1, 1)];
    for k in 0..4 {
        if ws[k] <= 0.0 {
            continue;
        }
        let (xx, yy) = (x0 + offs[k].0, y0 + offs[k].1);
        if xx < 0 || yy < 0 || xx >= w as i64 || yy >= h as i64 {
            continue;
        }
        let i = ((yy as usize * w as usize) + xx as usize) * 4;
        let a = src[i + 3] as f32 * ws[k];
        acc[0] += src[i] as f32 * a;
        acc[1] += src[i + 1] as f32 * a;
        acc[2] += src[i + 2] as f32 * a;
        acc[3] += a;
    }
    if acc[3] <= 0.0 {
        return [0; 4];
    }
    // acc[3] = suma de alfa·peso; acc[0..3] = color·alfa·peso (el peso total ya está en acc[3]).
    [
        (acc[0] / acc[3]).round().clamp(0.0, 255.0) as u8,
        (acc[1] / acc[3]).round().clamp(0.0, 255.0) as u8,
        (acc[2] / acc[3]).round().clamp(0.0, 255.0) as u8,
        acc[3].round().clamp(0.0, 255.0) as u8,
    ]
}

#[inline]
fn sample_disp(d: &[[f32; 2]], w: u32, h: u32, x: f32, y: f32) -> [f32; 2] {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w as usize - 1), (y0 + 1).min(h as usize - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let g = |xx: usize, yy: usize| d[yy * w as usize + xx];
    let (a, b, c, e) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
    let mut o = [0.0; 2];
    for k in 0..2 {
        o[k] = (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + e[k] * fx) * fy;
    }
    o
}

impl Document {
    pub fn is_liquifying(&self) -> bool {
        self.liquify.is_some()
    }

    /// Empieza una sesión de licuado sobre la capa activa (un solo paso de deshacer).
    pub fn liquify_begin(&mut self) -> Result<(), &'static str> {
        if self.liquify.is_some() {
            return Ok(());
        }
        if self.floating.is_some() {
            return Err("Termina la transformación antes de licuar");
        }
        if self.editing_mask() {
            return Err("No se puede licuar la máscara");
        }
        self.begin_stroke_for(StrokeIntent::Modify)?;
        let (w, h) = (self.width, self.height);
        let mut src = vec![0u8; (w * h * 4) as usize];
        {
            let s = self.stroke.as_ref().unwrap();
            if let Some(surf) = stroke_surface(&mut self.layers, s, w, h) {
                let surf: &TiledSurface = surf;
                for t in surf.allocated_indices() {
                    let tr = surf.tile_rect(t);
                    let Some(tile) = surf.tile(t) else { continue };
                    let rw = ((tr[2] - tr[0]) * 4) as usize;
                    for y in tr[1]..tr[3] {
                        let si = ((y - tr[1]) * TILE * 4) as usize;
                        let di = ((y * w + tr[0]) * 4) as usize;
                        src[di..di + rw].copy_from_slice(&tile[si..si + rw]);
                    }
                }
            }
        }
        let region = self.selection.as_ref().map_or([0, 0, w, h], |s| s.bounds);
        self.liquify = Some(LiquifySession { src, disp: vec![[0.0; 2]; (w * h) as usize], region });
        Ok(())
    }

    /// Aplica un paso del pincel en `c` (px de documento). `delta` = movimiento del puntero desde
    /// el paso anterior; `k` = intensidad efectiva 0..1 (fuerza × presión). Devuelve la región
    /// actualizada.
    pub fn liquify_step(&mut self, c: [f32; 2], delta: [f32; 2], mode: LiquifyMode, radius: f32, k: f32) -> Option<Rect> {
        let mut ses = self.liquify.take()?;
        let (w, h) = (self.width, self.height);
        let r = radius.max(1.0);
        let lo = |v: f32| v.floor().max(0.0) as u32;
        let win = [lo(c[0] - r), lo(c[1] - r), (c[0] + r).ceil().max(0.0) as u32 + 1, (c[1] + r).ceil().max(0.0) as u32 + 1];
        let rg = ses.region;
        let win = [win[0].max(rg[0]), win[1].max(rg[1]), win[2].min(rg[2]).min(w), win[3].min(rg[3]).min(h)];
        if win[2] <= win[0] || win[3] <= win[1] {
            self.liquify = Some(ses);
            return None;
        }
        let ww = (win[2] - win[0]) as usize;
        let wh = (win[3] - win[1]) as usize;
        let dlen = (delta[0] * delta[0] + delta[1] * delta[1]).sqrt();
        let dir = if dlen > 1e-6 { [delta[0] / dlen, delta[1] / dlen] } else { [0.0, 0.0] };
        let k = k.clamp(0.0, 1.0);
        let disp_ro = &ses.disp;
        // 1) Nuevo campo para la ventana (lee del campo anterior, sin escribirlo todavía).
        let mut newd: Vec<[f32; 2]> = vec![[0.0; 2]; ww * wh];
        newd.par_chunks_mut(ww).enumerate().for_each(|(row, out)| {
            let y = win[1] + row as u32;
            for (col, o) in out.iter_mut().enumerate() {
                let x = win[0] + col as u32;
                let old = disp_ro[(y * w + x) as usize];
                let (vx, vy) = (x as f32 + 0.5 - c[0], y as f32 + 0.5 - c[1]);
                let t2 = (vx * vx + vy * vy) / (r * r);
                if t2 >= 1.0 {
                    *o = old;
                    continue;
                }
                let wt = (1.0 - t2) * (1.0 - t2);
                if mode == LiquifyMode::Restore {
                    let f = 1.0 - (k * 0.25 * wt).min(1.0);
                    *o = [old[0] * f, old[1] * f];
                    continue;
                }
                let m = match mode {
                    LiquifyMode::Push => [delta[0] * k * wt, delta[1] * k * wt],
                    LiquifyMode::PushLeft => [dir[1] * dlen * k * wt, -dir[0] * dlen * k * wt],
                    LiquifyMode::PushRight => [-dir[1] * dlen * k * wt, dir[0] * dlen * k * wt],
                    LiquifyMode::Expand => [vx * k * 0.08 * wt, vy * k * 0.08 * wt],
                    LiquifyMode::Pinch => [-vx * k * 0.08 * wt, -vy * k * 0.08 * wt],
                    LiquifyMode::TwirlCw | LiquifyMode::TwirlCcw => {
                        let sg = if mode == LiquifyMode::TwirlCw { 1.0 } else { -1.0 };
                        let th = sg * k * 0.12 * wt;
                        let (s, co) = (-th).sin_cos();
                        [vx - (vx * co - vy * s), vy - (vx * s + vy * co)]
                    }
                    LiquifyMode::Restore => [0.0, 0.0],
                };
                let (qx, qy) = (x as f32 - m[0], y as f32 - m[1]);
                let dq = sample_disp(disp_ro, w, h, qx, qy);
                *o = [dq[0] - m[0], dq[1] - m[1]];
            }
        });
        // 2) Escribir el campo y re-muestrear la ventana desde `src`.
        for row in 0..wh {
            let y = win[1] as usize + row;
            let di = y * w as usize + win[0] as usize;
            ses.disp[di..di + ww].copy_from_slice(&newd[row * ww..(row + 1) * ww]);
        }
        let mut out = vec![0u8; ww * wh * 4];
        {
            let (src, disp) = (&ses.src, &ses.disp);
            out.par_chunks_mut(ww * 4).enumerate().for_each(|(row, o)| {
                let y = win[1] + row as u32;
                for col in 0..ww {
                    let x = win[0] + col as u32;
                    let d = disp[(y * w + x) as usize];
                    let px = if d[0] == 0.0 && d[1] == 0.0 {
                        let i = ((y * w + x) * 4) as usize;
                        [src[i], src[i + 1], src[i + 2], src[i + 3]]
                    } else {
                        sample_src(src, w, h, x as f32 + d[0], y as f32 + d[1])
                    };
                    o[col * 4..col * 4 + 4].copy_from_slice(&px);
                }
            });
        }
        if let Some(mut canvas) = self.stroke_canvas() {
            canvas.for_each_chunk_mut(win, true, &mut |d, stride, ox, oy, a| {
                let len = ((a[2] - a[0]) * 4) as usize;
                for y in a[1]..a[3] {
                    let i = ((y - oy) as usize * stride + (a[0] - ox) as usize) * 4;
                    let o = ((y - win[1]) as usize * ww + (a[0] - win[0]) as usize) * 4;
                    d[i..i + len].copy_from_slice(&out[o..o + len]);
                }
            });
        }
        self.after_stamp(win);
        self.liquify = Some(ses);
        Some(win)
    }

    /// Cierra la sesión: un solo paso de deshacer con las teselas modificadas.
    pub fn liquify_end(&mut self) {
        if self.liquify.take().is_some() {
            self.end_stroke();
            self.mark_all_dirty();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(d: &mut Document, x: u32, y: u32, n: u32) {
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([x, y, x + n, y + n], true, &mut |b, st, ox, oy, a| {
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&[200, 0, 0, 255]);
                }
            }
        });
        d.after_stamp([x, y, x + n, y + n]);
        d.end_stroke();
    }

    fn centroid(d: &Document) -> (f32, f32, f32) {
        let s = d.layers[d.active].surface(1).unwrap();
        let (mut sx, mut sy, mut sa) = (0.0, 0.0, 0.0);
        for y in 0..d.height {
            for x in 0..d.width {
                let a = s.pixel(x, y)[3] as f32;
                sx += a * (x as f32 + 0.5);
                sy += a * (y as f32 + 0.5);
                sa += a;
            }
        }
        (sx / sa, sy / sa, sa)
    }

    #[test]
    fn push_moves_dot_and_undo_restores() {
        let mut d = Document::new(200, 200);
        dot(&mut d, 90, 90, 20);
        let (cx0, cy0, _) = centroid(&d);
        d.liquify_begin().unwrap();
        for i in 0..10 {
            let x = 100.0 + i as f32 * 2.0;
            d.liquify_step([x, 100.0], [2.0, 0.0], LiquifyMode::Push, 40.0, 0.8);
        }
        d.liquify_end();
        let (cx1, cy1, _) = centroid(&d);
        assert!(cx1 > cx0 + 2.0, "cx {cx0} -> {cx1}");
        assert!((cy1 - cy0).abs() < 1.0);
        assert!(d.undo());
        let (cx2, cy2, _) = centroid(&d);
        assert!((cx2 - cx0).abs() < 1e-3 && (cy2 - cy0).abs() < 1e-3);
        assert_eq!(d.layers[d.active].surface(1).unwrap().pixel(95, 95), [200, 0, 0, 255]);
        assert!(d.redo());
        assert!(centroid(&d).0 > cx0 + 2.0);
    }

    #[test]
    fn twirl_keeps_alpha_roughly() {
        let mut d = Document::new(200, 200);
        dot(&mut d, 80, 90, 40);
        let (_, _, a0) = centroid(&d);
        d.liquify_begin().unwrap();
        for _ in 0..30 {
            d.liquify_step([100.0, 110.0], [0.0, 0.0], LiquifyMode::TwirlCw, 50.0, 0.7);
        }
        d.liquify_end();
        let (_, _, a1) = centroid(&d);
        assert!((a1 / a0 - 1.0).abs() < 0.08, "alfa {a0} -> {a1}");
    }

    #[test]
    fn selection_limits_liquify() {
        let mut d = Document::new(200, 200);
        dot(&mut d, 90, 90, 20);
        d.select_rect([0.0, 0.0, 100.0, 200.0], false, SelectMode::New);
        d.liquify_begin().unwrap();
        for i in 0..10 {
            d.liquify_step([100.0 + i as f32 * 2.0, 100.0], [2.0, 0.0], LiquifyMode::Push, 40.0, 0.8);
        }
        d.liquify_end();
        let s = d.layers[d.active].surface(1).unwrap();
        // La mitad derecha (x>=100) queda intacta.
        for y in 90..110 {
            for x in 100..110 {
                assert_eq!(s.pixel(x, y), [200, 0, 0, 255], "{x},{y}");
            }
        }
        assert_eq!(s.pixel(115, 100)[3], 0);
    }

    #[test]
    fn step_time_size_200_1080p() {
        let mut d = Document::new(1920, 1080);
        dot(&mut d, 900, 500, 200);
        d.liquify_begin().unwrap();
        let t0 = std::time::Instant::now();
        let n = 30;
        for i in 0..n {
            d.liquify_step([1000.0 + i as f32, 540.0], [1.0, 0.0], LiquifyMode::Push, 100.0, 0.7);
        }
        let ms = t0.elapsed().as_secs_f32() * 1000.0 / n as f32;
        println!("LIQUIFY_STEP_MS radio100 (tamano 200): {ms:.2}");
        d.liquify_end();
    }
}
