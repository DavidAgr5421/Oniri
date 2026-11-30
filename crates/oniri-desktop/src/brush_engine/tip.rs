//! Puntas de imagen generadas proceduralmente (propias, sin mapas de bits de terceros).
//! Se generan una sola vez (determinista) y se comparten en una caché estática.

use super::noise::{fbm, hash_f, value_noise};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// Lado de las imágenes de punta.
pub const TIP_N: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum ProcTip {
    PencilGrain1,
    PencilGrain2,
    PencilGrain3,
    Charcoal,
    Chalk,
    Pastel,
    Bristle,
    Bleed,
    Noise,
    Droplets,
    Splatter,
    RoughEdge,
}

impl ProcTip {
    pub const ALL: [ProcTip; 12] = [
        Self::PencilGrain1,
        Self::PencilGrain2,
        Self::PencilGrain3,
        Self::Charcoal,
        Self::Chalk,
        Self::Pastel,
        Self::Bristle,
        Self::Bleed,
        Self::Noise,
        Self::Droplets,
        Self::Splatter,
        Self::RoughEdge,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::PencilGrain1 => "Grano de lápiz 1",
            Self::PencilGrain2 => "Grano de lápiz 2",
            Self::PencilGrain3 => "Grano de lápiz 3",
            Self::Charcoal => "Carboncillo",
            Self::Chalk => "Tiza",
            Self::Pastel => "Pastel",
            Self::Bristle => "Cerdas",
            Self::Bleed => "Difuminado",
            Self::Noise => "Ruido",
            Self::Droplets => "Gotas",
            Self::Splatter => "Salpicadura",
            Self::RoughEdge => "Borde áspero",
        }
    }
}

/// Mapa de alfa cuadrado `TIP_N × TIP_N`; el disco unidad ocupa toda la imagen.
pub struct TipImage {
    pub a: Vec<u8>,
}

impl TipImage {
    /// Muestreo bilineal en coordenadas de punta `u, v ∈ [-1, 1]` (0 fuera).
    #[inline]
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        let n = TIP_N as f32;
        let fx = (u * 0.5 + 0.5) * n - 0.5;
        let fy = (v * 0.5 + 0.5) * n - 0.5;
        if fx <= -1.0 || fy <= -1.0 || fx >= n || fy >= n {
            return 0.0;
        }
        let x0 = fx.floor();
        let y0 = fy.floor();
        let (tx, ty) = (fx - x0, fy - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let get = |x: i32, y: i32| -> f32 {
            if x < 0 || y < 0 || x >= TIP_N as i32 || y >= TIP_N as i32 {
                0.0
            } else {
                self.a[y as usize * TIP_N + x as usize] as f32
            }
        };
        let top = get(x0, y0) * (1.0 - tx) + get(x0 + 1, y0) * tx;
        let bot = get(x0, y0 + 1) * (1.0 - tx) + get(x0 + 1, y0 + 1) * tx;
        (top * (1.0 - ty) + bot * ty) * (1.0 / 255.0)
    }
}

#[inline]
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn generate(t: ProcTip) -> TipImage {
    let n = TIP_N;
    let mut a = vec![0u8; n * n];
    let seed = 0x51ED_u32 + t.index() as u32 * 977;
    for j in 0..n {
        for i in 0..n {
            let u = (i as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let v = (j as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let r = (u * u + v * v).sqrt();
            let edge = ((1.0 - r) / 0.15).clamp(0.0, 1.0);
            let (fi, fj) = (i as i32, j as i32);
            let h = hash_f(fi, fj, seed);
            let val = match t {
                ProcTip::PencilGrain1 => {
                    let g = value_noise(i as f32 * 0.35, j as f32 * 0.35, seed, 0) * 0.55 + h * 0.45;
                    edge * ((g - (0.22 + 0.3 * r * r)) * 3.5).clamp(0.0, 1.0)
                }
                ProcTip::PencilGrain2 => {
                    let g = value_noise(i as f32 * 0.2, j as f32 * 0.2, seed, 0) * 0.6 + h * 0.4;
                    edge * ((g - (0.3 + 0.25 * r * r)) * 3.0).clamp(0.0, 1.0)
                }
                ProcTip::PencilGrain3 => {
                    // Vetas alargadas en la dirección del trazo.
                    let g = value_noise(i as f32 * 0.07, j as f32 * 0.45, seed, 0) * 0.65 + h * 0.35;
                    edge * ((g - (0.28 + 0.25 * r * r)) * 3.2).clamp(0.0, 1.0)
                }
                ProcTip::Charcoal => {
                    let rr = r + (fbm(i as f32 * 0.18, j as f32 * 0.18, seed, 3, 0) - 0.5) * 0.55;
                    let body = ((0.95 - rr) / 0.22).clamp(0.0, 1.0);
                    body * (0.45 + 0.55 * h) * if h > 0.16 { 1.0 } else { 0.35 }
                }
                ProcTip::Chalk => {
                    let g = fbm(i as f32 * 0.5, j as f32 * 0.5, seed, 2, 0);
                    edge * if g > 0.44 { 0.6 + 0.4 * h } else { 0.0 }
                }
                ProcTip::Pastel => {
                    let soft = ((1.0 - r) / 0.45).clamp(0.0, 1.0);
                    soft * (0.5 + 0.5 * value_noise(i as f32 * 0.25, j as f32 * 0.25, seed, 0))
                }
                ProcTip::Bristle => {
                    // Cerdas paralelas a la dirección del trazo (varían en v).
                    let k = (j * 14 / n) as i32;
                    let level = 0.35 + 0.65 * hash_f(k, 7, seed);
                    let inner = ((j * 14) % n) as f32 / n as f32 * 14.0;
                    let strand = smooth(0.0, 0.25, inner) * smooth(1.0, 0.75, inner);
                    edge * level * (0.25 + 0.75 * strand)
                }
                ProcTip::Bleed => {
                    let rr = r + (fbm(i as f32 * 0.12, j as f32 * 0.12, seed, 3, 0) - 0.5) * 0.7;
                    smooth(1.0, 0.35, rr)
                }
                ProcTip::Noise => edge * h,
                ProcTip::Droplets => {
                    let mut m: f32 = 0.0;
                    for k in 0..9 {
                        let cx = (hash_f(k, 1, seed) * 2.0 - 1.0) * 0.72;
                        let cy = (hash_f(k, 2, seed) * 2.0 - 1.0) * 0.72;
                        let rad = 0.06 + 0.16 * hash_f(k, 3, seed);
                        let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
                        m = m.max(smooth(rad, rad * 0.55, d));
                    }
                    m
                }
                ProcTip::Splatter => {
                    let mut m: f32 = 0.0;
                    for k in 0..3 {
                        let cx = (hash_f(k, 11, seed) * 2.0 - 1.0) * 0.4;
                        let cy = (hash_f(k, 12, seed) * 2.0 - 1.0) * 0.4;
                        let rad = 0.22 + 0.15 * hash_f(k, 13, seed);
                        let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
                        m = m.max(smooth(rad, rad * 0.7, d));
                    }
                    for k in 0..14 {
                        let cx = (hash_f(k, 21, seed) * 2.0 - 1.0) * 0.85;
                        let cy = (hash_f(k, 22, seed) * 2.0 - 1.0) * 0.85;
                        let rad = 0.03 + 0.05 * hash_f(k, 23, seed);
                        let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
                        m = m.max(smooth(rad, rad * 0.6, d));
                    }
                    m
                }
                ProcTip::RoughEdge => {
                    let ang = v.atan2(u);
                    let jit = (ang * 7.0).sin() * 0.06 + (value_noise(ang * 3.0 + 10.0, 0.5, seed, 0) - 0.5) * 0.08;
                    ((1.0 + jit - r) * (n as f32 * 0.5) * 0.9 + 0.5).clamp(0.0, 1.0)
                }
            };
            a[j * n + i] = (val.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    TipImage { a }
}

static TIPS: OnceLock<Vec<TipImage>> = OnceLock::new();

/// Imagen de punta (generada y cacheada la primera vez).
pub fn tip_image(t: ProcTip) -> &'static TipImage {
    let all = TIPS.get_or_init(|| ProcTip::ALL.iter().map(|t| generate(*t)).collect());
    &all[t.index()]
}
