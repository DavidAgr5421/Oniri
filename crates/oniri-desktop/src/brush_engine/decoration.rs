//! Pinceles de decoración (estilo CSP "Decoración"): puntas de patrón procedurales (estrellas, hojas,
//! flores, nubes, encaje, puntadas, tramas…), pinceles de cinta ("línea decorativa": el patrón se
//! extiende de forma continua a lo largo del trazo) y el catálogo de presets de la categoría.
//!
//! Todo se genera por código (sin mapas de bits de terceros) y es determinista.

use super::curve::Effector;
use super::noise::{hash_f, value_noise};
use super::params::*;
use super::tip::{TipImage, TIP_N};
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------------------------
// Puntas de patrón
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum PatternTip {
    Sparkle,
    Glitter,
    Star5,
    Bubble,
    SoftLight,
    Snowflake,
    Heart,
    Note,
    Leaf,
    Petal,
    Flower,
    Grass,
    Cloud,
    Brick,
    Stone,
    Pine,
    Lace,
    Scallop,
    Stitch,
    ChainLink,
    ChainSide,
    ZipperL,
    ZipperR,
    Button,
    Hatch,
    CrossHatch,
    SandDots,
    Halftone,
}

impl PatternTip {
    pub const ALL: [PatternTip; 28] = [
        Self::Sparkle, Self::Glitter, Self::Star5, Self::Bubble, Self::SoftLight, Self::Snowflake, Self::Heart, Self::Note,
        Self::Leaf, Self::Petal, Self::Flower, Self::Grass, Self::Cloud, Self::Brick, Self::Stone, Self::Pine,
        Self::Lace, Self::Scallop, Self::Stitch, Self::ChainLink, Self::ChainSide, Self::ZipperL, Self::ZipperR, Self::Button,
        Self::Hatch, Self::CrossHatch, Self::SandDots, Self::Halftone,
    ];

    fn index(self) -> usize {
        Self::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Sparkle => "Destello",
            Self::Glitter => "Purpurina",
            Self::Star5 => "Estrella",
            Self::Bubble => "Burbuja",
            Self::SoftLight => "Luz suave",
            Self::Snowflake => "Copo de nieve",
            Self::Heart => "Corazón",
            Self::Note => "Nota musical",
            Self::Leaf => "Hoja",
            Self::Petal => "Pétalo",
            Self::Flower => "Flor",
            Self::Grass => "Mata de hierba",
            Self::Cloud => "Nube",
            Self::Brick => "Ladrillo",
            Self::Stone => "Piedra",
            Self::Pine => "Pino",
            Self::Lace => "Encaje",
            Self::Scallop => "Festón",
            Self::Stitch => "Puntada",
            Self::ChainLink => "Eslabón",
            Self::ChainSide => "Eslabón de canto",
            Self::ZipperL => "Diente izq.",
            Self::ZipperR => "Diente der.",
            Self::Button => "Botón",
            Self::Hatch => "Rayado",
            Self::CrossHatch => "Rayado cruzado",
            Self::SandDots => "Arena",
            Self::Halftone => "Puntos de trama",
        }
    }
}

const PX: f32 = 2.0 / TIP_N as f32;

/// Distancia con signo (en unidades de punta) → cobertura con antialias de un píxel de la imagen.
#[inline]
fn c(sd: f32) -> f32 {
    (0.5 - sd / PX).clamp(0.0, 1.0)
}
#[inline]
fn hyp(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}
fn circle(u: f32, v: f32, cx: f32, cy: f32, r: f32) -> f32 {
    hyp(u - cx, v - cy) - r
}
/// Caja redondeada: semiejes `hx, hy`, radio de esquina `rr`.
fn rbox(u: f32, v: f32, cx: f32, cy: f32, hx: f32, hy: f32, rr: f32) -> f32 {
    let (dx, dy) = ((u - cx).abs() - (hx - rr), (v - cy).abs() - (hy - rr));
    hyp(dx.max(0.0), dy.max(0.0)) + dx.max(dy).min(0.0) - rr
}
/// Cápsula entre dos puntos con radios `ra`/`rb` (cónica si difieren).
#[allow(clippy::too_many_arguments)]
fn tcap(u: f32, v: f32, ax: f32, ay: f32, ra: f32, bx: f32, by: f32, rb: f32) -> f32 {
    let (pax, pay) = (u - ax, v - ay);
    let (bax, bay) = (bx - ax, by - ay);
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay).max(1e-6)).clamp(0.0, 1.0);
    hyp(pax - bax * h, pay - bay * h) - (ra + (rb - ra) * h)
}
fn seg(u: f32, v: f32, ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> f32 {
    tcap(u, v, ax, ay, r, bx, by, r)
}
fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Estrella de `n` puntas (punta hacia arriba): radio exterior `big`, interior `small`.
fn star_sd(u: f32, v: f32, n: f32, big: f32, small: f32) -> f32 {
    let l = hyp(u, v);
    let sg = TAU / n;
    let a = (v.atan2(u) + FRAC_PI_2).rem_euclid(sg);
    let phi = a.min(sg - a);
    let (qx, qy) = (l * phi.cos(), l * phi.sin());
    let (tx, ty) = (big, 0.0);
    let (vx, vy) = (small * (sg * 0.5).cos(), small * (sg * 0.5).sin());
    let (dx, dy) = (vx - tx, vy - ty);
    let nl = hyp(dx, dy);
    let (mut nx, mut ny) = (dy / nl, -dx / nl);
    if nx * (tx + vx) * 0.5 + ny * (ty + vy) * 0.5 < 0.0 {
        nx = -nx;
        ny = -ny;
    }
    (qx - tx) * nx + (qy - ty) * ny
}

/// Corazón (iq): `p` en coordenadas de corazón.
fn heart_sd(px: f32, py: f32) -> f32 {
    let x = px.abs();
    let y = py;
    let d2 = |a: f32, b: f32| a * a + b * b;
    if y + x > 1.0 {
        return d2(x - 0.25, y - 0.75).sqrt() - 2f32.sqrt() / 4.0;
    }
    let m = 0.5 * (x + y).max(0.0);
    d2(x, y - 1.0).min(d2(x - m, y - m)).sqrt() * (x - y).signum()
}

fn triangle(u: f32, v: f32, cx: f32, top: f32, bottom: f32, hw: f32) -> f32 {
    let t = ((v - top) / (bottom - top)).clamp(0.0, 1.0);
    let w = hw * t;
    ((u - cx).abs() - w).max((top - v).max(v - bottom)) * 0.85
}

fn blade(u: f32, v: f32, x0: f32, lean: f32, hw: f32, height: f32) -> f32 {
    let t = (0.95 - v) / height;
    let xo = x0 + lean * t * t;
    let w = hw * (1.0 - t).max(0.0);
    ((u - xo).abs() - w).max((-t).max(t - 1.0) * 0.9) * 0.9
}

/// Cobertura 0..1 de la punta en `(u, v) ∈ [-1, 1]²` (v hacia abajo).
fn pattern_cov(t: PatternTip, u: f32, v: f32, seed: u32) -> f32 {
    match t {
        PatternTip::Sparkle => c(star_sd(u, v, 4.0, 0.96, 0.10)),
        PatternTip::Glitter => c(star_sd(u, v, 4.0, 0.96, 0.17).min(circle(u, v, 0.0, 0.0, 0.26))),
        PatternTip::Star5 => c(star_sd(u, v, 5.0, 0.96, 0.42)),
        PatternTip::Bubble => {
            let l = hyp(u, v);
            let ring = ((l - 0.82).abs() - 0.07) * 1.0;
            let glint = seg(u, v, -0.52, -0.28, -0.28, -0.52, 0.055);
            let fill = smooth(0.82, 0.0, l) * 0.16;
            c(ring.min(glint)).max(fill)
        }
        PatternTip::SoftLight => {
            let l = hyp(u, v);
            let g = smooth(1.0, 0.0, l);
            (g * g * g).max(c(circle(u, v, 0.0, 0.0, 0.12)))
        }
        PatternTip::Snowflake => {
            let mut sd = 9.0f32;
            for k in 0..6 {
                let a = k as f32 * PI / 3.0;
                let (ca, sa) = (a.cos(), a.sin());
                sd = sd.min(seg(u, v, 0.0, 0.0, ca * 0.92, sa * 0.92, 0.055));
                for s in [-1.0f32, 1.0] {
                    let b = a + s * 0.62;
                    let (bx, by) = (ca * 0.58, sa * 0.58);
                    sd = sd.min(seg(u, v, bx, by, bx + b.cos() * 0.3, by + b.sin() * 0.3, 0.045));
                }
            }
            c(sd)
        }
        PatternTip::Heart => {
            let (px, py) = (u * 0.68, (0.92 - v) * 0.56);
            c(heart_sd(px, py) / 0.62)
        }
        PatternTip::Note => {
            // Rotación de la cabeza de la nota.
            let (cs, sn) = ((-0.35f32).cos(), (-0.35f32).sin());
            let (hu, hv) = (u + 0.28, v - 0.55);
            let (ru, rv) = (hu * cs - hv * sn, hu * sn + hv * cs);
            let head = hyp(ru / 0.40, rv / 0.28) * 0.28 - 0.28;
            let stem = seg(u, v, 0.1, 0.5, 0.1, -0.85, 0.065);
            let flag = tcap(u, v, 0.1, -0.85, 0.07, 0.62, -0.18, 0.05).min(tcap(u, v, 0.1, -0.6, 0.06, 0.55, 0.05, 0.04));
            c(head.min(stem).min(flag))
        }
        PatternTip::Leaf => {
            let (r, d) = (1.18, 0.7);
            let lens = (hyp(u, v + d) - r).max(hyp(u, v - d) - r);
            let vein = c(seg(u, v, -0.85, 0.0, 0.7, 0.0, 0.022));
            c(lens) * (1.0 - 0.65 * vein)
        }
        PatternTip::Petal => c(tcap(u, v, -0.4, 0.0, 0.5, 0.86, 0.0, 0.06)),
        PatternTip::Flower => {
            let l = hyp(u, v);
            let mut sd = 9.0f32;
            for k in 0..6 {
                let a = k as f32 * PI / 3.0;
                let (ca, sa) = (a.cos(), a.sin());
                sd = sd.min(tcap(u, v, ca * 0.2, sa * 0.2, 0.1, ca * 0.68, sa * 0.68, 0.29));
            }
            let petals = c(sd) * smooth(0.25, 0.31, l);
            petals.max(c(l - 0.19))
        }
        PatternTip::Grass => {
            let sd = blade(u, v, 0.0, 0.05, 0.17, 1.9)
                .min(blade(u, v, -0.18, -0.45, 0.15, 1.55))
                .min(blade(u, v, 0.18, 0.5, 0.15, 1.6))
                .min(blade(u, v, -0.36, -0.3, 0.12, 1.1))
                .min(blade(u, v, 0.36, 0.35, 0.12, 1.15));
            c(sd)
        }
        PatternTip::Cloud => {
            let sd = circle(u, v, -0.5, 0.22, 0.30)
                .min(circle(u, v, -0.12, -0.04, 0.42))
                .min(circle(u, v, 0.36, 0.1, 0.36))
                .min(circle(u, v, 0.66, 0.3, 0.22))
                .min(rbox(u, v, 0.1, 0.34, 0.86, 0.2, 0.2));
            c(sd)
        }
        PatternTip::Brick => {
            let body = c(rbox(u, v, 0.0, 0.0, 0.94, 0.55, 0.09));
            let spk = 0.78 + 0.22 * value_noise(u * 5.0 + 9.0, v * 5.0 + 9.0, seed, 0);
            let pits = 1.0 - 0.7 * c(circle(u, v, -0.45, -0.18, 0.06)).max(c(circle(u, v, 0.3, 0.22, 0.05))).max(c(circle(u, v, 0.62, -0.2, 0.045)));
            body * spk * pits
        }
        PatternTip::Stone => {
            let l = hyp(u, v * 1.25);
            let a = v.atan2(u);
            let rb = 0.74 + 0.2 * value_noise(a.cos() * 1.6 + 4.0, a.sin() * 1.6 + 4.0, seed, 0);
            let body = c((l - rb) * 0.9);
            let spk = 0.8 + 0.2 * value_noise(u * 6.0 + 3.0, v * 6.0 + 3.0, seed + 1, 0);
            let crack = 1.0 - 0.6 * c(seg(u, v, -0.25, -0.1, 0.1, 0.18, 0.025));
            body * spk * crack
        }
        PatternTip::Pine => {
            let sd = triangle(u, v, 0.0, -0.96, -0.1, 0.48)
                .min(triangle(u, v, 0.0, -0.6, 0.3, 0.64))
                .min(triangle(u, v, 0.0, -0.2, 0.72, 0.82))
                .min(rbox(u, v, 0.0, 0.84, 0.1, 0.15, 0.0));
            c(sd)
        }
        PatternTip::Lace => {
            let l = hyp(u, v);
            let arc = ((l - 0.78).abs() - 0.085).max(-(v + 0.02));
            let mut sd = arc;
            for (dx, dy, r) in [(0.0, 0.45, 0.1), (-0.46, 0.3, 0.075), (0.46, 0.3, 0.075), (0.0, 0.0, 0.085)] {
                sd = sd.min(circle(u, v, dx, dy, r));
            }
            c(sd)
        }
        PatternTip::Scallop => {
            let l = hyp(u, v);
            let half = (l - 0.92).max(-(v + 0.03));
            let inner = (l - 0.52).max(-(v + 0.03));
            c(half) * (1.0 - c(inner))
        }
        PatternTip::Stitch => c(rbox(u, v, 0.0, 0.0, 0.9, 0.2, 0.2)),
        PatternTip::ChainLink => {
            let e = hyp(u / 0.92, v / 0.5) - 1.0;
            c(e.abs() * 0.46 - 0.1)
        }
        PatternTip::ChainSide => c(rbox(u, v, 0.0, 0.0, 0.5, 0.2, 0.2)),
        PatternTip::ZipperL => c(rbox(u, v, 0.0, -0.45, 0.5, 0.32, 0.12).min(seg(u, v, -1.0, 0.0, 1.0, 0.0, 0.04))),
        PatternTip::ZipperR => c(rbox(u, v, 0.0, 0.45, 0.5, 0.32, 0.12).min(seg(u, v, -1.0, 0.0, 1.0, 0.0, 0.04))),
        PatternTip::Button => {
            let l = hyp(u, v);
            let ring = (l - 0.92).max(-(l - 0.7));
            let body = c(circle(u, v, 0.0, 0.0, 0.52));
            let mut holes = 0.0f32;
            for (dx, dy) in [(-0.17, -0.17), (0.17, -0.17), (-0.17, 0.17), (0.17, 0.17)] {
                holes = holes.max(c(circle(u, v, dx, dy, 0.07)));
            }
            c(ring).max(body * (1.0 - holes))
        }
        PatternTip::Hatch => {
            let p = (u + v) * 0.70710678;
            let d = (p + 2.0).rem_euclid(0.4) - 0.2;
            let lines = d.abs() - 0.045;
            c(lines.max(rbox(u, v, 0.0, 0.0, 0.96, 0.96, 0.0)))
        }
        PatternTip::CrossHatch => {
            let p = (u + v) * 0.70710678;
            let q = (u - v) * 0.70710678;
            let d1 = ((p + 2.0).rem_euclid(0.45) - 0.225).abs() - 0.04;
            let d2 = ((q + 2.0).rem_euclid(0.45) - 0.225).abs() - 0.04;
            c(d1.min(d2).max(rbox(u, v, 0.0, 0.0, 0.96, 0.96, 0.0)))
        }
        PatternTip::SandDots => {
            let mut m = 0.0f32;
            for k in 0..16 {
                let a = hash_f(k, 1, seed) * TAU;
                let rr = 0.88 * hash_f(k, 2, seed).sqrt();
                let r = 0.05 + 0.08 * hash_f(k, 3, seed);
                m = m.max(c(circle(u, v, a.cos() * rr, a.sin() * rr, r)));
            }
            m
        }
        PatternTip::Halftone => {
            let mut m = 0.0f32;
            for iy in 0..4 {
                for ix in 0..4 {
                    let (cx, cy) = (-0.75 + ix as f32 * 0.5, -0.75 + iy as f32 * 0.5);
                    let r = 0.2 * (1.0 - 0.55 * (hyp(cx, cy) / 1.06));
                    m = m.max(c(circle(u, v, cx, cy, r)));
                }
            }
            m
        }
    }
}

fn generate(t: PatternTip) -> TipImage {
    let n = TIP_N;
    let seed = 0xDEC0_u32 + t.index() as u32 * 131;
    let mut a = vec![0u8; n * n];
    for j in 0..n {
        for i in 0..n {
            let u = (i as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            let v = (j as f32 + 0.5) / n as f32 * 2.0 - 1.0;
            a[j * n + i] = (pattern_cov(t, u, v, seed).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    TipImage { a }
}

static PATTERNS: OnceLock<Vec<TipImage>> = OnceLock::new();

static PATTERN_OUTLINES: [OnceLock<Vec<Vec<[f32; 2]>>>; PatternTip::ALL.len()] = [const { OnceLock::new() }; PatternTip::ALL.len()];

/// Silueta de la punta de patrón, para el cursor (calculada solo para las que se usan).
pub fn pattern_outline(t: PatternTip) -> &'static [Vec<[f32; 2]>] {
    let i = PatternTip::ALL.iter().position(|p| *p == t).unwrap_or(0);
    PATTERN_OUTLINES[i].get_or_init(|| super::outline::trace(pattern_image(t)))
}

/// Imagen de la punta de patrón (generada y cacheada la primera vez).
pub fn pattern_image(t: PatternTip) -> &'static TipImage {
    let all = PATTERNS.get_or_init(|| PatternTip::ALL.iter().map(|t| generate(*t)).collect());
    &all[t.index()]
}

// ---------------------------------------------------------------------------------------------
// Cinta ("línea decorativa")
// ---------------------------------------------------------------------------------------------

/// Parámetros de decoración del pincel (cinta y dispersión).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct DecoParams {
    /// Si hay cinta, el patrón se extiende de forma continua a lo largo del trazo (no se estampa).
    pub ribbon: Option<RibbonKind>,
    /// Período del patrón en px (0 = automático según el ancho).
    pub period: f32,
    /// Dispersión aleatoria de cada sello (fracción del diámetro; 0 = sin dispersión).
    pub scatter: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum RibbonKind {
    Wavy,
    Dashed,
    Dotted,
    Double,
    RoughEdge,
    Rope,
    Zigzag,
}

impl RibbonKind {
    pub const ALL: [RibbonKind; 7] =
        [Self::Wavy, Self::Dashed, Self::Dotted, Self::Double, Self::RoughEdge, Self::Rope, Self::Zigzag];

    pub fn name(self) -> &'static str {
        match self {
            Self::Wavy => "Línea ondulada",
            Self::Dashed => "Línea discontinua",
            Self::Dotted => "Línea punteada",
            Self::Double => "Línea doble",
            Self::RoughEdge => "Borde áspero",
            Self::Rope => "Cuerda",
            Self::Zigzag => "Zigzag",
        }
    }

    /// Período automático (px) para un ancho `w`.
    pub fn auto_period(self, w: f32) -> f32 {
        match self {
            Self::Wavy => w * 2.4,
            Self::Dashed => w * 3.0 + 6.0,
            Self::Dotted => w * 2.0 + 1.0,
            Self::Double => 64.0,
            Self::RoughEdge => 40.0,
            Self::Rope => w * 1.1,
            Self::Zigzag => w * 1.8,
        }
    }

    /// Cobertura 0..1 del patrón en la posición `s` (px de recorrido) y `b` (px a través del trazo,
    /// con signo), para una cinta de ancho total `2 * r` y período `p`.
    #[inline]
    pub fn coverage(self, s: f32, b: f32, r: f32, p: f32) -> f32 {
        let w = 2.0 * r;
        let sd = match self {
            Self::Wavy | Self::Zigzag => {
                let lw = (w * 0.26).max(1.6);
                let amp = (r - lw * 0.5).max(0.0);
                let ph = (s / p).rem_euclid(1.0);
                let (y, slope) = if self == Self::Wavy {
                    let a = ph * TAU;
                    (amp * a.sin(), amp * TAU / p * a.cos())
                } else {
                    let tri = if ph < 0.25 {
                        ph * 4.0
                    } else if ph < 0.75 {
                        2.0 - ph * 4.0
                    } else {
                        ph * 4.0 - 4.0
                    };
                    (amp * tri, 4.0 * amp / p)
                };
                ((b - y).abs() - lw * 0.5) / (1.0 + slope * slope).sqrt()
            }
            Self::Dashed => {
                let u = (s / p).rem_euclid(1.0) * p - p * 0.5;
                (u.abs() - p * 0.3).max(b.abs() - r)
            }
            Self::Dotted => {
                let u = (s / p).rem_euclid(1.0) * p - p * 0.5;
                (u * u + b * b).sqrt() - r
            }
            Self::Double => {
                let lw = (w * 0.26).max(1.2);
                ((b.abs() - (r - lw * 0.5)).abs()) - lw * 0.5
            }
            Self::RoughEdge => {
                let n1 = value_noise(s / (p * 0.25), 0.5, 77, 0);
                let n2 = value_noise(s / (p * 0.25), 8.5, 91, 0);
                let h1 = value_noise(s * 0.8, 3.5, 5, 0);
                let h2 = value_noise(s * 0.8, 6.5, 6, 0);
                let top = r * (0.62 + 0.38 * n1) + (h1 - 0.5) * r * 0.25;
                let bot = r * (0.62 + 0.38 * n2) + (h2 - 0.5) * r * 0.25;
                (b - top).max(-b - bot)
            }
            Self::Rope => {
                let q = ((s + b * 0.9) / p).rem_euclid(1.0);
                let stripe = ((q - 0.5).abs() - 0.36) * p * 0.7;
                (b.abs() - r).max(stripe)
            }
        };
        (0.5 - sd).clamp(0.0, 1.0)
    }
}

// ---------------------------------------------------------------------------------------------
// Catálogo de presets
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum DecoCategory {
    Efecto,
    Fondo,
    Ropa,
    Trama,
    Linea,
}

impl DecoCategory {
    pub const ALL: [DecoCategory; 5] = [Self::Efecto, Self::Fondo, Self::Ropa, Self::Trama, Self::Linea];
    pub fn name(self) -> &'static str {
        match self {
            Self::Efecto => "Efecto",
            Self::Fondo => "Fondo",
            Self::Ropa => "Ropa",
            Self::Trama => "Trama y arena",
            Self::Linea => "Línea decorativa",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum DecoPreset {
    // Efecto
    Sparkles,
    Glitter,
    LightParticles,
    Bubbles,
    Stars,
    Hearts,
    Snow,
    Notes,
    LightRain,
    // Fondo
    Grass,
    Leaves,
    Flowers,
    Petals,
    Clouds,
    Bricks,
    Stones,
    Pines,
    // Ropa
    Lace,
    Frill,
    Stitches,
    Chain,
    Zipper,
    Buttons,
    // Trama y arena
    HatchDiag,
    HatchCross,
    Sand,
    Halftone,
    Grain,
    // Línea decorativa
    LineWavy,
    LineDashed,
    LineDotted,
    LineDouble,
    LineRough,
    LineRope,
    LineZigzag,
}

impl DecoPreset {
    pub const ALL: [DecoPreset; 35] = [
        Self::Sparkles, Self::Glitter, Self::LightParticles, Self::Bubbles, Self::Stars, Self::Hearts, Self::Snow, Self::Notes, Self::LightRain,
        Self::Grass, Self::Leaves, Self::Flowers, Self::Petals, Self::Clouds, Self::Bricks, Self::Stones, Self::Pines,
        Self::Lace, Self::Frill, Self::Stitches, Self::Chain, Self::Zipper, Self::Buttons,
        Self::HatchDiag, Self::HatchCross, Self::Sand, Self::Halftone, Self::Grain,
        Self::LineWavy, Self::LineDashed, Self::LineDotted, Self::LineDouble, Self::LineRough, Self::LineRope, Self::LineZigzag,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Sparkles => "Destellos",
            Self::Glitter => "Purpurina",
            Self::LightParticles => "Partículas de luz",
            Self::Bubbles => "Burbujas",
            Self::Stars => "Estrellas",
            Self::Hearts => "Corazones",
            Self::Snow => "Nieve",
            Self::Notes => "Notas musicales",
            Self::LightRain => "Lluvia de luz",
            Self::Grass => "Hierba",
            Self::Leaves => "Hojas",
            Self::Flowers => "Flores",
            Self::Petals => "Pétalos",
            Self::Clouds => "Nubes",
            Self::Bricks => "Ladrillos",
            Self::Stones => "Piedras",
            Self::Pines => "Pinos",
            Self::Lace => "Encaje",
            Self::Frill => "Volante",
            Self::Stitches => "Puntadas",
            Self::Chain => "Cadena",
            Self::Zipper => "Cremallera",
            Self::Buttons => "Botones",
            Self::HatchDiag => "Rayado diagonal",
            Self::HatchCross => "Rayado cruzado",
            Self::Sand => "Arena",
            Self::Halftone => "Puntos de trama",
            Self::Grain => "Granulado",
            Self::LineWavy => "Línea ondulada",
            Self::LineDashed => "Línea discontinua",
            Self::LineDotted => "Línea punteada",
            Self::LineDouble => "Línea doble",
            Self::LineRough => "Borde áspero",
            Self::LineRope => "Cuerda",
            Self::LineZigzag => "Zigzag",
        }
    }

    pub fn category(self) -> DecoCategory {
        use DecoCategory as C;
        match self {
            Self::Sparkles | Self::Glitter | Self::LightParticles | Self::Bubbles | Self::Stars | Self::Hearts | Self::Snow | Self::Notes | Self::LightRain => C::Efecto,
            Self::Grass | Self::Leaves | Self::Flowers | Self::Petals | Self::Clouds | Self::Bricks | Self::Stones | Self::Pines => C::Fondo,
            Self::Lace | Self::Frill | Self::Stitches | Self::Chain | Self::Zipper | Self::Buttons => C::Ropa,
            Self::HatchDiag | Self::HatchCross | Self::Sand | Self::Halftone | Self::Grain => C::Trama,
            _ => C::Linea,
        }
    }

    pub fn params(self) -> BrushParams {
        let base = BrushParams::default();
        let pat = |tips: &[PatternTip], cycle: TipCycle| TipParams {
            tips: tips.iter().map(|t| TipShape::Pattern(*t)).collect(),
            cycle,
            ..TipParams::default()
        };
        let rnd_size = |r: f32| Effector::pressure(0.55).with_random(r);
        let ribbon = |kind: RibbonKind, size: f32| BrushParams {
            size,
            interval: 0.1,
            stabilization: 4.0,
            deco: DecoParams { ribbon: Some(kind), period: 0.0, scatter: 0.0 },
            size_fx: Effector::pressure(0.6),
            ..base.clone()
        };
        match self {
            // ----- Efecto -------------------------------------------------------------------
            Self::Sparkles => BrushParams {
                size: 36.0, interval: 1.4, stabilization: 1.0,
                tip: TipParams { random_rotation: 0.25, ..pat(&[PatternTip::Sparkle, PatternTip::Glitter], TipCycle::Random) },
                size_fx: rnd_size(0.7),
                deco: DecoParams { scatter: 0.6, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.06, saturation: 0.1, value: 0.1, per_stroke: false },
                ..base
            },
            Self::Glitter => BrushParams {
                size: 14.0, interval: 0.9, stabilization: 1.0,
                tip: TipParams { random_rotation: 0.5, ..pat(&[PatternTip::Glitter, PatternTip::Sparkle], TipCycle::Random) },
                size_fx: rnd_size(0.8),
                deco: DecoParams { scatter: 2.2, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.12, saturation: 0.2, value: 0.25, per_stroke: false },
                ..base
            },
            Self::LightParticles => BrushParams {
                size: 30.0, opacity: 0.9, flow: 0.7, interval: 0.9, stabilization: 1.0, blend: StrokeBlend::Add,
                tip: pat(&[PatternTip::SoftLight], TipCycle::Sequential),
                size_fx: rnd_size(0.8),
                deco: DecoParams { scatter: 2.0, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.05, saturation: 0.1, value: 0.2, per_stroke: false },
                ..base
            },
            Self::Bubbles => BrushParams {
                size: 40.0, interval: 1.3, stabilization: 1.0,
                tip: pat(&[PatternTip::Bubble], TipCycle::Sequential),
                size_fx: rnd_size(0.8),
                deco: DecoParams { scatter: 1.2, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.04, saturation: 0.1, value: 0.1, per_stroke: false },
                ..base
            },
            Self::Stars => BrushParams {
                size: 34.0, interval: 1.2, stabilization: 1.0,
                tip: TipParams { random_rotation: 0.2, ..pat(&[PatternTip::Star5], TipCycle::Sequential) },
                size_fx: rnd_size(0.6),
                deco: DecoParams { scatter: 0.8, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.08, saturation: 0.1, value: 0.1, per_stroke: false },
                ..base
            },
            Self::Hearts => BrushParams {
                size: 32.0, interval: 1.3, stabilization: 1.0,
                tip: TipParams { random_rotation: 0.15, ..pat(&[PatternTip::Heart], TipCycle::Sequential) },
                size_fx: rnd_size(0.6),
                deco: DecoParams { scatter: 0.8, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.03, saturation: 0.15, value: 0.15, per_stroke: false },
                ..base
            },
            Self::Snow => BrushParams {
                size: 26.0, interval: 1.0, stabilization: 1.0,
                tip: TipParams { random_rotation: 1.0, ..pat(&[PatternTip::Snowflake, PatternTip::SoftLight], TipCycle::Random) },
                size_fx: rnd_size(0.85),
                deco: DecoParams { scatter: 2.5, ..DecoParams::default() },
                jitter: JitterParams { value: 0.08, ..JitterParams::default() },
                ..base
            },
            Self::Notes => BrushParams {
                size: 34.0, interval: 1.5, stabilization: 1.0,
                tip: TipParams { random_rotation: 0.12, ..pat(&[PatternTip::Note], TipCycle::Sequential) },
                size_fx: rnd_size(0.4),
                deco: DecoParams { scatter: 0.6, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.1, saturation: 0.1, value: 0.1, per_stroke: false },
                ..base
            },
            Self::LightRain => BrushParams {
                size: 90.0, opacity: 0.9, flow: 0.8, interval: 0.25, stabilization: 0.0, blend: StrokeBlend::Add,
                tip: pat(&[PatternTip::SoftLight], TipCycle::Sequential),
                spray: SprayParams { enabled: true, particle_size: 4.0, density: 0.08, bias: 0.0, size_random: 0.9 },
                jitter: JitterParams { hue: 0.04, value: 0.2, ..JitterParams::default() },
                ..base
            },
            // ----- Fondo --------------------------------------------------------------------
            Self::Grass => BrushParams {
                size: 44.0, interval: 0.55, stabilization: 1.0,
                tip: TipParams { random_rotation: 0.08, ..pat(&[PatternTip::Grass], TipCycle::Sequential) },
                size_fx: rnd_size(0.5),
                deco: DecoParams { scatter: 0.35, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.04, saturation: 0.1, value: 0.15, per_stroke: false },
                ..base
            },
            Self::Leaves => BrushParams {
                size: 38.0, interval: 0.8, stabilization: 1.0,
                tip: TipParams { random_rotation: 1.0, ..pat(&[PatternTip::Leaf], TipCycle::Sequential) },
                size_fx: rnd_size(0.6),
                deco: DecoParams { scatter: 0.9, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.05, saturation: 0.1, value: 0.2, per_stroke: false },
                ..base
            },
            Self::Flowers => BrushParams {
                size: 40.0, interval: 1.4, stabilization: 1.0,
                tip: TipParams { random_rotation: 0.5, ..pat(&[PatternTip::Flower, PatternTip::Petal], TipCycle::Random) },
                size_fx: rnd_size(0.6),
                deco: DecoParams { scatter: 0.9, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.12, saturation: 0.1, value: 0.1, per_stroke: false },
                ..base
            },
            Self::Petals => BrushParams {
                size: 28.0, interval: 0.9, stabilization: 1.0,
                tip: TipParams { random_rotation: 1.0, ..pat(&[PatternTip::Petal], TipCycle::Sequential) },
                size_fx: rnd_size(0.5),
                deco: DecoParams { scatter: 1.6, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.03, saturation: 0.1, value: 0.12, per_stroke: false },
                ..base
            },
            Self::Clouds => BrushParams {
                size: 80.0, opacity: 0.9, interval: 0.6, stabilization: 2.0,
                tip: pat(&[PatternTip::Cloud], TipCycle::Sequential),
                size_fx: rnd_size(0.4),
                deco: DecoParams { scatter: 0.35, ..DecoParams::default() },
                jitter: JitterParams { value: 0.06, ..JitterParams::default() },
                ..base
            },
            Self::Bricks => BrushParams {
                size: 54.0, interval: 1.0, stabilization: 2.0,
                tip: TipParams { thickness: 0.62, follow_direction: true, ..pat(&[PatternTip::Brick], TipCycle::Sequential) },
                size_fx: Effector::none(),
                jitter: JitterParams { hue: 0.01, saturation: 0.08, value: 0.12, per_stroke: false },
                ..base
            },
            Self::Stones => BrushParams {
                size: 30.0, interval: 1.1, stabilization: 1.0,
                tip: TipParams { random_rotation: 1.0, ..pat(&[PatternTip::Stone], TipCycle::Sequential) },
                size_fx: rnd_size(0.6),
                deco: DecoParams { scatter: 0.9, ..DecoParams::default() },
                jitter: JitterParams { saturation: 0.05, value: 0.18, per_stroke: false, hue: 0.0 },
                ..base
            },
            Self::Pines => BrushParams {
                size: 70.0, interval: 0.8, stabilization: 1.0,
                tip: TipParams { random_rotation: 0.03, ..pat(&[PatternTip::Pine], TipCycle::Sequential) },
                size_fx: rnd_size(0.5),
                deco: DecoParams { scatter: 0.3, ..DecoParams::default() },
                jitter: JitterParams { hue: 0.02, saturation: 0.1, value: 0.12, per_stroke: false },
                ..base
            },
            // ----- Ropa ---------------------------------------------------------------------
            Self::Lace => BrushParams {
                size: 26.0, interval: 1.0, stabilization: 3.0,
                tip: TipParams { follow_direction: true, ..pat(&[PatternTip::Lace], TipCycle::Sequential) },
                ..base
            },
            Self::Frill => BrushParams {
                size: 22.0, interval: 0.95, stabilization: 3.0,
                tip: TipParams { follow_direction: true, ..pat(&[PatternTip::Scallop], TipCycle::Sequential) },
                ..base
            },
            Self::Stitches => BrushParams {
                size: 14.0, interval: 1.6, stabilization: 4.0,
                tip: TipParams { follow_direction: true, ..pat(&[PatternTip::Stitch], TipCycle::Sequential) },
                size_fx: Effector::pressure(0.7),
                ..base
            },
            Self::Chain => BrushParams {
                size: 22.0, interval: 1.0, stabilization: 4.0,
                tip: TipParams { follow_direction: true, ..pat(&[PatternTip::ChainLink, PatternTip::ChainSide], TipCycle::Sequential) },
                ..base
            },
            Self::Zipper => BrushParams {
                size: 16.0, interval: 0.7, stabilization: 4.0,
                tip: TipParams { follow_direction: true, ..pat(&[PatternTip::ZipperL, PatternTip::ZipperR], TipCycle::Sequential) },
                ..base
            },
            Self::Buttons => BrushParams {
                size: 22.0, interval: 2.2, stabilization: 3.0,
                tip: pat(&[PatternTip::Button], TipCycle::Sequential),
                ..base
            },
            // ----- Trama y arena ------------------------------------------------------------
            Self::HatchDiag => BrushParams {
                size: 36.0, interval: 0.9, stabilization: 2.0,
                tip: pat(&[PatternTip::Hatch], TipCycle::Sequential),
                ..base
            },
            Self::HatchCross => BrushParams {
                size: 36.0, interval: 0.9, stabilization: 2.0,
                tip: pat(&[PatternTip::CrossHatch], TipCycle::Sequential),
                ..base
            },
            Self::Sand => BrushParams {
                size: 60.0, interval: 0.35, stabilization: 1.0,
                tip: TipParams { random_rotation: 1.0, ..pat(&[PatternTip::SandDots], TipCycle::Sequential) },
                spray: SprayParams { enabled: true, particle_size: 1.8, density: 0.12, bias: 0.0, size_random: 0.7 },
                jitter: JitterParams { saturation: 0.05, value: 0.12, ..JitterParams::default() },
                ..base
            },
            Self::Halftone => BrushParams {
                size: 40.0, interval: 1.0, stabilization: 2.0,
                tip: pat(&[PatternTip::Halftone], TipCycle::Sequential),
                ..base
            },
            Self::Grain => BrushParams {
                size: 50.0, interval: 0.4, stabilization: 1.0,
                tip: TipParams { random_rotation: 1.0, ..pat(&[PatternTip::SandDots], TipCycle::Sequential) },
                size_fx: rnd_size(0.5),
                deco: DecoParams { scatter: 0.4, ..DecoParams::default() },
                ..base
            },
            // ----- Línea decorativa ---------------------------------------------------------
            Self::LineWavy => ribbon(RibbonKind::Wavy, 22.0),
            Self::LineDashed => ribbon(RibbonKind::Dashed, 8.0),
            Self::LineDotted => ribbon(RibbonKind::Dotted, 8.0),
            Self::LineDouble => ribbon(RibbonKind::Double, 18.0),
            Self::LineRough => ribbon(RibbonKind::RoughEdge, 16.0),
            Self::LineRope => ribbon(RibbonKind::Rope, 16.0),
            Self::LineZigzag => ribbon(RibbonKind::Zigzag, 20.0),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Pruebas
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::{BrushPreset, BrushSettings};
    use crate::brush_engine::StrokeEngine;
    use crate::tiles::FlatCanvas;
    use egui::pos2;

    fn stroke(params: &BrushParams, w: u32, h: u32, color: [u8; 4], pts: &[(f32, f32)]) -> Vec<u8> {
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let mut c = FlatCanvas { buf: &mut buf, w, h };
        let mut e = StrokeEngine::new();
        e.seed = 5;
        e.begin(&mut c, params, color, false, pos2(pts[0].0, pts[0].1), 1.0);
        for p in &pts[1..] {
            e.move_to(&mut c, pos2(p.0, p.1), 1.0);
        }
        e.finish(&mut c);
        buf
    }

    #[test]
    fn patterns_nonempty_and_deterministic() {
        for t in PatternTip::ALL {
            let a = pattern_image(t);
            assert!(std::ptr::eq(a, pattern_image(t)));
            let on = a.a.iter().filter(|&&v| v > 100).count();
            assert!(on > 40, "{t:?} casi vacía ({on})");
            assert!(on < TIP_N * TIP_N, "{t:?} llena del todo");
            assert_eq!(a.a, generate(t).a, "{t:?} no determinista");
        }
    }

    #[test]
    fn decoration_presets_stamp_ink() {
        for d in DecoPreset::ALL {
            let mut p = d.params();
            p.size = p.size.min(40.0);
            let buf = stroke(&p, 220, 110, [20, 30, 120, 255], &[(20.0, 55.0), (110.0, 40.0), (200.0, 60.0)]);
            let ink = buf.chunks_exact(4).filter(|px| px[3] > 0).count();
            assert!(ink > 60, "{d:?} no pinta ({ink})");
        }
    }

    #[test]
    fn presets_registered_in_group() {
        for d in DecoPreset::ALL {
            let s = BrushSettings::from_preset(BrushPreset::Deco(d));
            assert_eq!(s.preset.group(), crate::brush::BrushGroup::Decoracion);
            assert_eq!(s.params, d.params());
            // Serialización ida y vuelta.
            let j = serde_json::to_string(&s.params).unwrap();
            assert_eq!(serde_json::from_str::<BrushParams>(&j).unwrap(), s.params);
        }
        assert_eq!(DecoPreset::ALL.len(), 35);
    }

    #[test]
    fn ribbon_covers_path_continuously() {
        // Las cintas continuas (ondulada, doble, áspera, cuerda, zigzag) no dejan huecos en el eje.
        for kind in [RibbonKind::Wavy, RibbonKind::Double, RibbonKind::RoughEdge, RibbonKind::Rope, RibbonKind::Zigzag] {
            let p = BrushParams {
                size: 16.0,
                opacity: 1.0,
                interval: 0.1,
                deco: DecoParams { ribbon: Some(kind), period: 0.0, scatter: 0.0 },
                ..BrushParams::default()
            };
            let buf = stroke(&p, 260, 60, [0, 0, 0, 255], &[(20.0, 30.0), (240.0, 30.0)]);
            // En cada columna del tramo debe haber tinta (el patrón es continuo a lo largo).
            for x in 24..236u32 {
                let col: u32 = (0..60u32).map(|y| buf[((y * 260 + x) * 4 + 3) as usize] as u32).sum();
                assert!(col > 255, "{kind:?}: hueco en x={x} (suma {col})");
            }
        }
    }

    #[test]
    fn ribbon_dashed_and_dotted_have_gaps_with_period() {
        let make = |kind| BrushParams {
            size: 10.0,
            interval: 0.1,
            deco: DecoParams { ribbon: Some(kind), period: 30.0, scatter: 0.0 },
            ..BrushParams::default()
        };
        for kind in [RibbonKind::Dashed, RibbonKind::Dotted] {
            let buf = stroke(&make(kind), 260, 40, [0, 0, 0, 255], &[(10.0, 20.0), (250.0, 20.0)]);
            let on: Vec<bool> = (30..230u32).map(|x| buf[((20 * 260 + x) * 4 + 3) as usize] > 128).collect();
            let runs = on.windows(2).filter(|w| !w[0] && w[1]).count();
            assert!(runs >= 5, "{kind:?}: pocas marcas ({runs})");
            assert!(on.iter().any(|v| !v), "{kind:?}: sin huecos");
            // Periodicidad: el patrón se repite cada 30 px.
            let mism = (0..on.len() - 30).filter(|&i| on[i] != on[i + 30]).count();
            assert!(mism <= 4, "{kind:?}: no periódico ({mism})");
        }
    }

    #[test]
    fn ribbon_follows_curve_without_gaps() {
        let p = DecoPreset::LineWavy.params();
        let pts: Vec<(f32, f32)> = (0..=40).map(|i| {
            let a = i as f32 / 40.0 * std::f32::consts::PI;
            (100.0 - 70.0 * a.cos(), 90.0 - 70.0 * a.sin())
        }).collect();
        let buf = stroke(&p, 200, 100, [0, 0, 0, 255], &pts);
        let ink = buf.chunks_exact(4).filter(|px| px[3] > 128).count();
        assert!(ink > 600, "curva casi vacía ({ink})");
    }

    /// Hoja de muestras (solo si `ONIRI_DECO_SHEET` apunta a un directorio): puntas y presets.
    #[test]
    fn dump_sheets() {
        let Ok(dir) = std::env::var("ONIRI_DECO_SHEET") else { return };
        // Puntas.
        let n = TIP_N as u32;
        let cols = 7u32;
        let rows = (PatternTip::ALL.len() as u32).div_ceil(cols);
        let mut img = image::GrayImage::from_pixel(cols * (n + 4), rows * (n + 4), image::Luma([255]));
        for (k, t) in PatternTip::ALL.iter().enumerate() {
            let (cx, cy) = ((k as u32 % cols) * (n + 4) + 2, (k as u32 / cols) * (n + 4) + 2);
            for j in 0..n {
                for i in 0..n {
                    let a = pattern_image(*t).a[(j * n + i) as usize];
                    img.put_pixel(cx + i, cy + j, image::Luma([255 - a]));
                }
            }
        }
        img.save(format!("{dir}/tips.png")).unwrap();
        // Presets.
        let (cw, ch) = (260u32, 70u32);
        let ncols = 3u32;
        let nrows = (DecoPreset::ALL.len() as u32).div_ceil(ncols);
        let mut sheet = image::RgbaImage::from_pixel(cw * ncols, ch * nrows, image::Rgba([245, 245, 240, 255]));
        for (k, d) in DecoPreset::ALL.iter().enumerate() {
            let mut p = d.params();
            p.size = p.size.min(36.0);
            let buf = stroke(&p, cw, ch, [30, 60, 140, 255], &[(16.0, 40.0), (70.0, 28.0), (130.0, 46.0), (190.0, 30.0), (244.0, 40.0)]);
            let (ox, oy) = ((k as u32 % ncols) * cw, (k as u32 / ncols) * ch);
            for y in 0..ch {
                for x in 0..cw {
                    let i = ((y * cw + x) * 4) as usize;
                    let a = buf[i + 3] as f32 / 255.0;
                    let bg = [245.0, 245.0, 240.0];
                    let px = image::Rgba([
                        (bg[0] * (1.0 - a) + buf[i] as f32 * a) as u8,
                        (bg[1] * (1.0 - a) + buf[i + 1] as f32 * a) as u8,
                        (bg[2] * (1.0 - a) + buf[i + 2] as f32 * a) as u8,
                        255,
                    ]);
                    sheet.put_pixel(ox + x, oy + y, px);
                }
            }
        }
        sheet.save(format!("{dir}/presets.png")).unwrap();
    }
}
