//! Texturas de papel procedurales (teselables), generadas una vez y aplicadas en coordenadas de documento.

use super::noise::{fbm, hash_f, value_noise};
use super::params::{PaperKind, TextureParams};
use std::sync::OnceLock;

pub const TEX_N: usize = 128;
const MASK: i32 = TEX_N as i32 - 1;

pub struct PaperTex {
    pub v: Vec<u8>,
}

impl PaperTex {
    /// Muestreo por vecino más próximo; `scale` = píxeles de textura por píxel de documento.
    #[inline]
    pub fn sample(&self, x: i32, y: i32, scale: f32) -> u8 {
        let tx = (x as f32 * scale) as i32 & MASK;
        let ty = (y as f32 * scale) as i32 & MASK;
        self.v[(ty as usize) * TEX_N + tx as usize]
    }
}

fn kind_index(k: PaperKind) -> usize {
    PaperKind::ALL.iter().position(|p| *p == k).unwrap_or(0)
}

fn generate(k: PaperKind) -> PaperTex {
    let n = TEX_N;
    let seed = 0xA11CE_u32 + kind_index(k) as u32 * 313;
    let mut raw = vec![0f32; n * n];
    for y in 0..n {
        for x in 0..n {
            let (fx, fy) = (x as f32, y as f32);
            raw[y * n + x] = match k {
                PaperKind::Paper => {
                    0.55 * fbm(fx / 4.0, fy / 4.0, seed, 3, (n / 4) as i32)
                        + 0.45 * hash_f(x as i32, y as i32, seed)
                }
                PaperKind::RoughPaper => {
                    0.6 * fbm(fx / 8.0, fy / 8.0, seed, 3, (n / 8) as i32)
                        + 0.4 * value_noise(fx / 2.0, fy / 2.0, seed + 5, (n / 2) as i32)
                }
                PaperKind::Canvas => {
                    let t = std::f32::consts::TAU / 8.0;
                    let weave = ((fx * t).sin() * 0.5 + (fy * t).sin() * 0.5) * 0.5 + 0.5;
                    0.8 * weave + 0.2 * hash_f(x as i32, y as i32, seed)
                }
                PaperKind::Sand => hash_f(x as i32, y as i32, seed),
                PaperKind::Impasto => fbm(fx / 16.0, fy / 16.0, seed, 3, (n / 16) as i32),
            };
        }
    }
    if k == PaperKind::Sand {
        // Ligero suavizado periódico 2×2 para que el grano no sea pura sal y pimienta.
        let src = raw.clone();
        for y in 0..n {
            for x in 0..n {
                let g = |xx: usize, yy: usize| src[(yy % n) * n + (xx % n)];
                raw[y * n + x] = (g(x, y) * 2.0 + g(x + 1, y) + g(x, y + 1)) * 0.25;
            }
        }
    }
    let (mn, mx) = raw.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    let span = (mx - mn).max(1e-4);
    PaperTex { v: raw.iter().map(|&v| (((v - mn) / span) * 255.0 + 0.5) as u8).collect() }
}

static TEXTURES: OnceLock<Vec<PaperTex>> = OnceLock::new();

pub fn paper_texture(k: PaperKind) -> &'static PaperTex {
    let all = TEXTURES.get_or_init(|| PaperKind::ALL.iter().map(|k| generate(*k)).collect());
    &all[kind_index(k)]
}

/// Tabla `byte de textura → multiplicador base` (contraste / brillo / invertir ya aplicados). La
/// cobertura final es `1 - densidad · (1 - m)`.
pub fn texture_lut(p: &TextureParams) -> [f32; 256] {
    let gain = if p.contrast >= 0.0 { 1.0 + p.contrast * 3.0 } else { 1.0 + p.contrast * 0.9 };
    let mut lut = [1.0f32; 256];
    for (i, o) in lut.iter_mut().enumerate() {
        let mut m = i as f32 / 255.0;
        if p.reverse {
            m = 1.0 - m;
        }
        *o = ((m - 0.5) * gain + 0.5 + p.brightness * 0.5).clamp(0.0, 1.0);
    }
    lut
}
