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
    FlatBrush,
    GouacheBlock,
    OilBrush,
    InkBrush,
    Putty,
    OilTufts,
}

impl ProcTip {
    pub const ALL: [ProcTip; 18] = [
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
        Self::FlatBrush,
        Self::GouacheBlock,
        Self::OilBrush,
        Self::InkBrush,
        Self::Putty,
        Self::OilTufts,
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
            Self::FlatBrush => "Pincel plano",
            Self::GouacheBlock => "Bloque de gouache",
            Self::OilBrush => "Brocha de óleo",
            Self::InkBrush => "Pincel de tinta",
            Self::Putty => "Masilla",
            Self::OilTufts => "Mechones de óleo",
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

/// Cerdas aisladas `(u, v, radio, carga)`. Al arrastrar con intervalo corto cada cobertura > 0
/// acaba saturando a lo largo del trazo: solo sobreviven los huecos de cobertura exactamente cero,
/// así que las cerdas son puntos separados (valen para cualquier dirección y giro). La carga
/// baja deja mechones translúcidos.
fn tufts(seed: u32) -> Vec<[f32; 4]> {
    let mut dots: Vec<[f32; 4]> = Vec::with_capacity(TUFTS);
    for k in 0..400 {
        if dots.len() == TUFTS {
            break;
        }
        let (u, v) = (hash_f(k, 31, seed) * 1.9 - 0.95, hash_f(k, 32, seed) * 1.9 - 0.95);
        let rad = 0.06 + 0.05 * hash_f(k, 33, seed);
        if (u.abs().powi(3) + v.abs().powi(3)).powf(1.0 / 3.0) + rad > 1.04 || dots.iter().any(|d| (u - d[0]).hypot(v - d[1]) < rad + d[2] + 0.07) {
            continue;
        }
        let load = if hash_f(k, 34, seed) < 0.25 { 0.3 } else { 1.0 };
        dots.push([u, v, rad, load]);
    }
    dots
}

const TUFTS: usize = 22;

fn generate(t: ProcTip) -> TipImage {
    let n = TIP_N;
    let mut a = vec![0u8; n * n];
    let seed = 0x51ED_u32 + t.index() as u32 * 977;
    let dots = if t == ProcTip::OilTufts { tufts(seed) } else { Vec::new() };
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
                ProcTip::FlatBrush => {
                    // Superelipse con puntas deshilachadas y mechones a lo largo del eje ancho.
                    let fray = (value_noise(j as f32 * 0.4, 3.5, seed, 0) - 0.5) * 0.22;
                    let d = ((u.abs() * (1.0 + fray)).powi(6) + v.abs().powi(6)).powf(1.0 / 6.0);
                    let strand = 0.72 + 0.28 * value_noise(0.5, j as f32 * 0.55, seed, 0);
                    ((1.0 - d) / 0.12).clamp(0.0, 1.0) * strand
                }
                ProcTip::GouacheBlock => {
                    let wob = (fbm(i as f32 * 0.1, j as f32 * 0.1, seed, 3, 0) - 0.5) * 0.28;
                    let d = (u.abs().powi(3) + (v * 1.12).abs().powi(3)).powf(1.0 / 3.0) + wob;
                    ((0.95 - d) / 0.1).clamp(0.0, 1.0) * (0.82 + 0.18 * h)
                }
                ProcTip::OilBrush => {
                    // Mechones alargados sobre una base tenue.
                    let body = ((1.0 - (u.abs().powi(3) + v.abs().powi(3)).powf(1.0 / 3.0)) / 0.16).clamp(0.0, 1.0);
                    let tuft = value_noise(i as f32 * 0.09, j as f32 * 0.38, seed, 0) * 0.8 + h * 0.2;
                    body * (0.35 + 0.65 * smooth(0.32, 0.62, tuft))
                }
                ProcTip::OilTufts => dots.iter().fold(0.0f32, |m, d| {
                    m.max(d[3] * smooth(d[2], d[2] * 0.6, (u - d[0]).hypot(v - d[1])))
                }),
                ProcTip::InkBrush => {
                    // Gota: vientre redondo atrás y punta afilada hacia delante (+u).
                    let t = ((u + 1.0) * 0.5).clamp(0.0, 1.0);
                    let half = (1.0 - u * u).max(0.0).sqrt() * (1.0 - 0.65 * t);
                    ((half - v.abs()) * (n as f32 * 0.5) * 0.8 + 0.5).clamp(0.0, 1.0)
                }
                ProcTip::Putty => {
                    let rr = r + (fbm(i as f32 * 0.09, j as f32 * 0.09, seed, 3, 0) - 0.5) * 0.65;
                    smooth(0.95, 0.55, rr) * (0.55 + 0.45 * value_noise(i as f32 * 0.3, j as f32 * 0.3, seed, 0))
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

/// Una caché por punta: solo se genera (y ocupa memoria) la que se llega a usar.
static TIPS: [OnceLock<TipImage>; ProcTip::ALL.len()] = [const { OnceLock::new() }; ProcTip::ALL.len()];

/// Imagen de punta (generada y cacheada la primera vez).
pub fn tip_image(t: ProcTip) -> &'static TipImage {
    TIPS[t.index()].get_or_init(|| generate(t))
}

static OUTLINES: [OnceLock<Vec<Vec<[f32; 2]>>>; ProcTip::ALL.len()] = [const { OnceLock::new() }; ProcTip::ALL.len()];

/// Silueta de la punta (polígonos cerrados en `u, v ∈ [-1, 1]`), para el cursor.
pub fn tip_outline(t: ProcTip) -> &'static [Vec<[f32; 2]>] {
    // Las cerdas sueltas darían un cursor de puntitos: se usa la envolvente de la brocha.
    let shape = if t == ProcTip::OilTufts { ProcTip::OilBrush } else { t };
    OUTLINES[t.index()].get_or_init(|| super::outline::trace(tip_image(shape)))
}
