//! Ruido determinista sin dependencias (hash entero + ruido de valor) para generar puntas y texturas.

#[inline]
pub fn hash2(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    h
}

/// Hash → [0, 1).
#[inline]
pub fn hash_f(x: i32, y: i32, seed: u32) -> f32 {
    (hash2(x, y, seed) >> 8) as f32 / 16_777_216.0
}

/// Ruido de valor suave en [0, 1]. `period > 0` lo hace periódico (teselable) con ese período en celdas.
pub fn value_noise(x: f32, y: f32, seed: u32, period: i32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (ix, iy) = (x0 as i32, y0 as i32);
    let wrap = |v: i32| if period > 0 { v.rem_euclid(period) } else { v };
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (sx, sy) = (s(fx), s(fy));
    let a = hash_f(wrap(ix), wrap(iy), seed);
    let b = hash_f(wrap(ix + 1), wrap(iy), seed);
    let c = hash_f(wrap(ix), wrap(iy + 1), seed);
    let d = hash_f(wrap(ix + 1), wrap(iy + 1), seed);
    let top = a + (b - a) * sx;
    let bot = c + (d - c) * sx;
    top + (bot - top) * sy
}

/// Suma de octavas de ruido de valor, normalizada a [0, 1]. `period` es el de la octava base.
pub fn fbm(x: f32, y: f32, seed: u32, octaves: u32, period: i32) -> f32 {
    let (mut sum, mut amp, mut norm) = (0.0, 1.0, 0.0);
    let (mut fx, mut fy, mut p) = (x, y, period);
    for o in 0..octaves {
        sum += amp * value_noise(fx, fy, seed.wrapping_add(o * 101), p);
        norm += amp;
        amp *= 0.5;
        fx *= 2.0;
        fy *= 2.0;
        p *= 2;
    }
    sum / norm
}

/// xorshift32: generador por trazo (reproducible con la misma semilla).
#[derive(Clone, Debug)]
pub struct Rng(u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x1234_5678 } else { seed })
    }
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    /// [0, 1).
    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / 16_777_216.0
    }
    /// [-1, 1).
    #[inline]
    pub fn signed(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}
