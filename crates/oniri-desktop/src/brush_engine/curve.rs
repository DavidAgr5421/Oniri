//! Curvas lineales a trozos y efectores (presión / inclinación / velocidad / aleatorio) del motor de pincel.

use serde::{Deserialize, Serialize};

/// Curva `y = f(x)` con puntos `[x, y]` ordenados por `x`, ambos en 0..1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Curve {
    pub pts: Vec<[f32; 2]>,
}

impl Default for Curve {
    fn default() -> Self {
        Self::linear()
    }
}

impl Curve {
    pub fn linear() -> Self {
        Self { pts: vec![[0.0, 0.0], [1.0, 1.0]] }
    }
    /// Invertida: 1 → 0.
    pub fn inverse() -> Self {
        Self { pts: vec![[0.0, 1.0], [1.0, 0.0]] }
    }
    pub fn constant(v: f32) -> Self {
        Self { pts: vec![[0.0, v], [1.0, v]] }
    }
    /// `y = x^g` aproximada con 5 puntos (g > 1 = respuesta dura, g < 1 = suave).
    pub fn gamma(g: f32) -> Self {
        Self { pts: (0..=4).map(|i| { let x = i as f32 / 4.0; [x, x.powf(g.max(0.05))] }).collect() }
    }
    pub fn from_points(pts: &[(f32, f32)]) -> Self {
        let mut c = Self { pts: pts.iter().map(|&(x, y)| [x, y]).collect() };
        c.sanitize();
        c
    }

    /// Ordena, recorta a 0..1 y garantiza al menos dos puntos.
    pub fn sanitize(&mut self) {
        for p in &mut self.pts {
            p[0] = p[0].clamp(0.0, 1.0);
            p[1] = p[1].clamp(0.0, 1.0);
        }
        self.pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
        if self.pts.len() < 2 {
            *self = Self::linear();
        }
    }

    #[inline]
    pub fn eval(&self, x: f32) -> f32 {
        let x = x.clamp(0.0, 1.0);
        let p = &self.pts;
        if p.is_empty() {
            return x;
        }
        if x <= p[0][0] {
            return p[0][1];
        }
        for w in p.windows(2) {
            if x <= w[1][0] {
                let dx = w[1][0] - w[0][0];
                if dx <= 1e-6 {
                    return w[1][1];
                }
                let t = (x - w[0][0]) / dx;
                return w[0][1] + (w[1][1] - w[0][1]) * t;
            }
        }
        p[p.len() - 1][1]
    }
}

/// Entradas dinámicas de un sello.
#[derive(Clone, Copy, Debug, Default)]
pub struct DabInputs {
    pub pressure: f32,
    /// 0 = lápiz vertical, 1 = tumbado (0 si el dispositivo no lo informa).
    pub tilt: f32,
    /// Velocidad normalizada 0..1.
    pub velocity: f32,
}

/// Qué entradas gobiernan un parámetro. El factor resultante multiplica al valor base:
/// `min + (1 - min) · Π curvas · (1 - aleatorio · r)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Effector {
    pub pressure: Option<Curve>,
    pub tilt: Option<Curve>,
    pub velocity: Option<Curve>,
    /// 0..1: cuánto varía al azar (1 = de 0 a 100 %).
    pub random: f32,
    /// 0..1: valor mínimo del factor (cuando las curvas dan 0).
    pub min: f32,
}

impl Effector {
    pub fn none() -> Self {
        Self::default()
    }
    /// Presión lineal con mínimo.
    pub fn pressure(min: f32) -> Self {
        Self { pressure: Some(Curve::linear()), min, ..Self::default() }
    }
    pub fn pressure_curve(c: Curve, min: f32) -> Self {
        Self { pressure: Some(c), min, ..Self::default() }
    }
    /// Velocidad con curva decreciente (más rápido = menos).
    pub fn velocity_inv(min: f32) -> Self {
        Self { velocity: Some(Curve::inverse()), min, ..Self::default() }
    }
    pub fn with_random(mut self, r: f32) -> Self {
        self.random = r;
        self
    }
    pub fn with_velocity(mut self, c: Curve) -> Self {
        self.velocity = Some(c);
        self
    }
    pub fn is_active(&self) -> bool {
        self.pressure.is_some() || self.tilt.is_some() || self.velocity.is_some() || self.random > 0.0
    }
    /// `rand` en [0, 1).
    #[inline]
    pub fn factor(&self, i: &DabInputs, rand: f32) -> f32 {
        if !self.is_active() {
            return 1.0;
        }
        let mut f = 1.0;
        if let Some(c) = &self.pressure {
            f *= c.eval(i.pressure);
        }
        if let Some(c) = &self.tilt {
            f *= c.eval(i.tilt);
        }
        if let Some(c) = &self.velocity {
            f *= c.eval(i.velocity);
        }
        if self.random > 0.0 {
            f *= 1.0 - self.random * rand;
        }
        let m = self.min.clamp(0.0, 1.0);
        m + (1.0 - m) * f
    }
}
