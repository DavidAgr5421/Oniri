//! Mezcla de color y herramientas de difuminado como ganchos (`DabHook`) del motor de trazo.
//!
//! * `MixHook`: depósito de color del pincel (CSP "Mezcla de color / Cantidad de pintura / Estiramiento
//!   de color"). Cada sello muestrea el lienzo bajo su huella (15 puntos ponderados por alfa), lo
//!   promedia y lo integra en un depósito que persiste a lo largo del trazo. Se mezcla en **OkLab**
//!   (espacio perceptual: el azul sobre rojo da púrpura y no un gris sucio como en sRGB directo);
//!   `perceptual = false` mezcla en sRGB directo.
//! * `PatchHook`: herramientas que copian/arrastran/promedian PÍXELES (no un solo color): desenfocar
//!   (cuadro gaussiano aproximado con dos pasadas de caja), dedo (arrastre real del parche de la punta
//!   desde la posición anterior), mezcladores pictórico/húmedo y tampón de clonar. Entregan una imagen
//!   (`DabInfo::patch`) y el motor la estampa en modo `replace` (interpolación hacia el parche,
//!   incluido el alfa, así que difuminar también hace transparente / opaco).

use super::engine::{DabHook, DabInfo, DabPatch, PixelSource};
use super::params::{BrushParams, StrokeBlend};

// ---------------------------------------------------------------------------------------------
// Espacio de color (OkLab / sRGB)
// ---------------------------------------------------------------------------------------------

fn srgb_to_lin_u8(v: u8) -> f32 {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let lut = LUT.get_or_init(|| {
        let mut t = [0.0f32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            *slot = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        }
        t
    });
    lut[v as usize]
}

#[inline]
fn lin_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// sRGB 0..255 → OkLab.
pub fn to_oklab(c: [u8; 3]) -> [f32; 3] {
    let (r, g, b) = (srgb_to_lin_u8(c[0]), srgb_to_lin_u8(c[1]), srgb_to_lin_u8(c[2]));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// OkLab → sRGB 0..255.
pub fn from_oklab(c: [f32; 3]) -> [u8; 3] {
    let l = (c[0] + 0.396_337_78 * c[1] + 0.215_803_76 * c[2]).powi(3);
    let m = (c[0] - 0.105_561_346 * c[1] - 0.063_854_17 * c[2]).powi(3);
    let s = (c[0] - 0.089_484_18 * c[1] - 1.291_485_5 * c[2]).powi(3);
    let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
    let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s;
    let b = -0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s;
    [(lin_to_srgb(r) * 255.0 + 0.5) as u8, (lin_to_srgb(g) * 255.0 + 0.5) as u8, (lin_to_srgb(b) * 255.0 + 0.5) as u8]
}

#[derive(Clone, Copy)]
struct Space {
    perceptual: bool,
}

impl Space {
    #[inline]
    fn enc(self, c: [u8; 3]) -> [f32; 3] {
        if self.perceptual {
            to_oklab(c)
        } else {
            [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]
        }
    }
    #[inline]
    fn dec(self, c: [f32; 3]) -> [u8; 3] {
        if self.perceptual {
            from_oklab(c)
        } else {
            [(c[0] * 255.0 + 0.5).clamp(0.0, 255.0) as u8, (c[1] * 255.0 + 0.5).clamp(0.0, 255.0) as u8, (c[2] * 255.0 + 0.5).clamp(0.0, 255.0) as u8]
        }
    }
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Mezcla dos colores sRGB 0..255 con el espacio indicado (utilidad pública para la UI / tests).
pub fn mix_rgb(a: [u8; 3], b: [u8; 3], t: f32, perceptual: bool) -> [u8; 3] {
    let sp = Space { perceptual };
    sp.dec(lerp3(sp.enc(a), sp.enc(b), t.clamp(0.0, 1.0)))
}

// ---------------------------------------------------------------------------------------------
// Color del pincel: depósito
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct MixCfg {
    /// 0..1: fracción de color recogido que se añade al color de dibujo.
    pub mix_color: f32,
    /// 0..1: 1 = solo pintura; menos = el sello arrastra el color de debajo y pierde alfa donde no hay lienzo.
    pub paint_amount: f32,
    /// 0..1: cuánto persiste el color recogido a lo largo del trazo.
    pub color_stretch: f32,
    /// 0..1: ensancha la zona de muestreo.
    pub blur: f32,
    pub perceptual: bool,
    /// Sin color de dibujo (herramienta Difuminar): arrastra el color recogido del propio lienzo.
    pub carry_only: bool,
    /// Multiplicador del alfa del sello (fuerza de la herramienta).
    pub strength: f32,
}

impl MixCfg {
    pub fn from_params(p: &BrushParams) -> Self {
        let m = &p.mix;
        // Con un modo de fusión de trazo distinto de Normal, recoger menos (el modo ya oscurece/aclara).
        let k = if p.blend == StrokeBlend::Normal { 1.0 } else { 0.5 };
        Self {
            mix_color: (m.mix_color * k).clamp(0.0, 1.0),
            paint_amount: m.paint_amount.clamp(0.0, 1.0),
            color_stretch: m.color_stretch.clamp(0.0, 1.0),
            blur: m.blur.clamp(0.0, 1.0),
            perceptual: m.perceptual,
            carry_only: false,
            strength: 1.0,
        }
    }
    /// ¿Hace falta el gancho para este pincel?
    pub fn is_active(&self) -> bool {
        self.carry_only || self.mix_color > 0.0 || self.paint_amount < 0.999 || self.blur > 0.0
    }
}

/// Gancho de color: ver el módulo.
pub struct MixHook {
    cfg: MixCfg,
    space: Space,
    /// Color del depósito (espacio de mezcla) y cobertura recogida (0..1).
    res: Option<[f32; 3]>,
    res_cov: f32,
    last_dist: Option<f32>,
}

/// Gancho de color para un pincel (None si no mezcla).
pub fn color_hook(p: &BrushParams) -> Option<Box<dyn DabHook>> {
    let cfg = MixCfg::from_params(p);
    cfg.is_active().then(|| Box::new(MixHook::new(cfg)) as Box<dyn DabHook>)
}

/// Herramienta Difuminar: arrastra y mezcla el color del lienzo (sin pintura propia).
pub fn smudge_color_hook(strength: f32, stretch: f32, perceptual: bool) -> Box<dyn DabHook> {
    Box::new(MixHook::new(MixCfg {
        mix_color: 0.0,
        paint_amount: 1.0,
        color_stretch: stretch.clamp(0.0, 1.0),
        blur: 0.3,
        perceptual,
        carry_only: true,
        strength: strength.clamp(0.0, 1.0),
    }))
}

impl MixHook {
    pub fn new(cfg: MixCfg) -> Self {
        let space = Space { perceptual: cfg.perceptual };
        Self { cfg, space, res: None, res_cov: 0.0, last_dist: None }
    }

    /// Promedio (en el espacio de mezcla, ponderado por alfa) y cobertura del lienzo bajo la huella.
    fn footprint(&self, src: &dyn PixelSource, pos: [f32; 2], r: f32) -> ([f32; 3], f32) {
        let spread = 1.0 + self.cfg.blur * 1.5;
        let mut acc = [0.0f32; 3];
        let (mut wa, mut wsum) = (0.0f32, 0.0f32);
        let mut add = |dx: f32, dy: f32, w: f32| {
            let p = src.sample((pos[0] + dx).round() as i32, (pos[1] + dy).round() as i32);
            let a = p[3] as f32 / 255.0;
            wsum += w;
            if a > 0.0 {
                let lab = self.space.enc([p[0], p[1], p[2]]);
                for k in 0..3 {
                    acc[k] += lab[k] * a * w;
                }
                wa += a * w;
            }
        };
        add(0.0, 0.0, 2.0);
        let r1 = r * 0.55 * spread;
        let r2 = r * 0.9 * spread;
        const RING6: [(f32, f32); 6] = [
            (1.0, 0.0),
            (0.5, 0.866_025_4),
            (-0.5, 0.866_025_4),
            (-1.0, 0.0),
            (-0.5, -0.866_025_4),
            (0.5, -0.866_025_4),
        ];
        const RING8: [(f32, f32); 8] = [
            (0.923_879_5, 0.382_683_43),
            (0.382_683_43, 0.923_879_5),
            (-0.382_683_43, 0.923_879_5),
            (-0.923_879_5, 0.382_683_43),
            (-0.923_879_5, -0.382_683_43),
            (-0.382_683_43, -0.923_879_5),
            (0.382_683_43, -0.923_879_5),
            (0.923_879_5, -0.382_683_43),
        ];
        for (cx, sy) in RING6 {
            add(cx * r1, sy * r1, 1.0);
        }
        for (cx, sy) in RING8 {
            add(cx * r2, sy * r2, 1.0);
        }
        if wa <= 0.0 {
            return ([0.0; 3], 0.0);
        }
        ([acc[0] / wa, acc[1] / wa, acc[2] / wa], (wa / wsum).clamp(0.0, 1.0))
    }
}

impl DabHook for MixHook {
    fn before_dab(&mut self, dab: &mut DabInfo, src: &dyn PixelSource) {
        let c = self.cfg.clone();
        let (avg, ac) = self.footprint(src, dab.pos, dab.diameter * 0.5);
        // Normaliza la tasa de actualización por distancia: 1.0 = un sello cada 10 % del diámetro.
        let norm = match self.last_dist {
            Some(l) if dab.distance > l => ((dab.distance - l) / dab.diameter.max(1.0) / 0.1).clamp(0.05, 8.0),
            _ => 1.0,
        };
        self.last_dist = Some(dab.distance);
        let persist = (c.color_stretch * 0.97).powf(norm);
        let upd = (1.0 - persist) * (ac * 2.0).min(1.0);
        match self.res {
            None if ac > 0.02 => {
                self.res = Some(avg);
                self.res_cov = ac;
            }
            None => {}
            Some(r) => {
                self.res = Some(lerp3(r, avg, upd));
                self.res_cov += (ac - self.res_cov) * (1.0 - persist);
            }
        }

        if c.carry_only {
            // Difuminar: sin depósito (lienzo vacío bajo el trazo) no hay nada que arrastrar.
            let Some(r) = self.res else {
                dab.alpha = 0.0;
                return;
            };
            dab.color = self.space.dec(r);
            dab.alpha *= c.strength * ac.max(0.35);
            return;
        }

        let drawing = self.space.enc(dab.color);
        let out = match self.res {
            Some(r) => lerp3(drawing, r, (c.mix_color * self.res_cov).clamp(0.0, 1.0)),
            None => drawing,
        };
        // Cantidad de pintura: menos pintura = el sello adopta el color de debajo y pierde alfa sin lienzo.
        let p = c.paint_amount;
        let fin = if p < 0.999 && ac > 0.0 { lerp3(out, avg, (1.0 - p) * ac) } else { out };
        dab.color = self.space.dec(fin);
        dab.alpha *= p + (1.0 - p) * ac;
    }
}

// ---------------------------------------------------------------------------------------------
// Herramientas de píxeles (parches)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PatchKind {
    /// Desenfoque local; `strength` (0..1) regula el radio.
    Blur,
    /// Arrastre real de los píxeles de la punta.
    Finger,
    /// Mezclador pictórico: como el dedo pero promediando los colores arrastrados.
    Mixer,
    /// Mezclador húmedo: arrastre + desenfoque ligero (pintura húmeda que se funde).
    MixerWet,
    /// Tampón de clonar: copia desde `offset` (origen − posición actual).
    Clone { offset: [f32; 2] },
}

pub struct PatchHook {
    kind: PatchKind,
    strength: f32,
    pressure_strength: bool,
    carry: Option<DabPatch>,
}

pub fn patch_hook(kind: PatchKind, strength: f32, pressure_strength: bool) -> Box<dyn DabHook> {
    Box::new(PatchHook { kind, strength: strength.clamp(0.0, 1.0), pressure_strength, carry: None })
}

/// Radio de la caja de desenfoque para un sello de radio `r` y fuerza `s`.
fn blur_radius(r: f32, s: f32) -> usize {
    let max = (r * 0.4 + 1.0).clamp(1.0, 14.0);
    (1.0 + s * (max - 1.0)).round().clamp(1.0, 14.0) as usize
}

/// Región (x0, y0, lado) cuadrada que cubre el sello (± radio + 2 px).
fn patch_rect(pos: [f32; 2], r: f32) -> (i32, i32, usize) {
    let x0 = (pos[0] - r).floor() as i32 - 2;
    let y0 = (pos[1] - r).floor() as i32 - 2;
    (x0, y0, (2.0 * r).ceil() as usize + 5)
}

fn read_patch(src: &dyn PixelSource, x0: i32, y0: i32, n: usize) -> DabPatch {
    let mut data = vec![0u8; n * n * 4];
    src.read_rect(x0, y0, n, n, &mut data);
    DabPatch { x0, y0, w: n, h: n, data }
}

/// Desenfoque de caja separable (premultiplicado, borde replicado), `passes` pasadas.
fn box_blur_n(p: &mut DabPatch, rad: usize, passes: usize) {
    let (w, h) = (p.w, p.h);
    let mut f: Vec<f32> = Vec::with_capacity(w * h * 4);
    for px in p.data.chunks_exact(4) {
        let a = px[3] as f32;
        f.extend_from_slice(&[px[0] as f32 * a, px[1] as f32 * a, px[2] as f32 * a, a * 255.0]);
    }
    let mut tmp = vec![0f32; f.len()];
    let inv = 1.0 / (2 * rad + 1) as f32;
    let ri = rad as i32;
    let mut colsum = vec![0f32; w * 4];
    for _ in 0..passes {
        // Horizontal: f -> tmp.
        for y in 0..h {
            let row = &f[y * w * 4..(y + 1) * w * 4];
            let out = &mut tmp[y * w * 4..(y + 1) * w * 4];
            let mut s = [0f32; 4];
            for k in -ri..=ri {
                let i = k.clamp(0, w as i32 - 1) as usize * 4;
                for c in 0..4 {
                    s[c] += row[i + c];
                }
            }
            for x in 0..w {
                for c in 0..4 {
                    out[x * 4 + c] = s[c] * inv;
                }
                let add = (x as i32 + ri + 1).min(w as i32 - 1) as usize * 4;
                let sub = (x as i32 - ri).max(0) as usize * 4;
                for c in 0..4 {
                    s[c] += row[add + c] - row[sub + c];
                }
            }
        }
        // Vertical: tmp -> f (sumas por columna, fila a fila).
        colsum.fill(0.0);
        for k in -ri..=ri {
            let r = k.clamp(0, h as i32 - 1) as usize * w * 4;
            for (c, v) in colsum.iter_mut().zip(&tmp[r..r + w * 4]) {
                *c += *v;
            }
        }
        for y in 0..h {
            for (o, c) in f[y * w * 4..(y + 1) * w * 4].iter_mut().zip(&colsum) {
                *o = *c * inv;
            }
            let add = (y as i32 + ri + 1).min(h as i32 - 1) as usize * w * 4;
            let sub = (y as i32 - ri).max(0) as usize * w * 4;
            for i in 0..w * 4 {
                colsum[i] += tmp[add + i] - tmp[sub + i];
            }
        }
    }
    for (px, q) in p.data.chunks_exact_mut(4).zip(f.chunks_exact(4)) {
        // q[c] = media de (c·a), q[3] = media de (a·255): color = q[c]·255 / q[3]; alfa = q[3] / 255.
        let asum = q[3];
        if asum > 127.5 {
            for c in 0..3 {
                px[c] = (q[c] * 255.0 / asum + 0.5).clamp(0.0, 255.0) as u8;
            }
            px[3] = (asum / 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        } else {
            px.fill(0);
        }
    }
}

fn box_blur(p: &mut DabPatch, rad: usize) {
    box_blur_n(p, rad, 2);
}

/// Escala el parche `src` (cuadrado) a `n×n` por vecino más próximo.
fn resample(src: &DabPatch, n: usize) -> Vec<u8> {
    let mut out = vec![0u8; n * n * 4];
    for j in 0..n {
        let sj = j * src.h / n;
        for i in 0..n {
            let si = i * src.w / n;
            let (o, s) = ((j * n + i) * 4, (sj * src.w + si) * 4);
            out[o..o + 4].copy_from_slice(&src.data[s..s + 4]);
        }
    }
    out
}

/// `carry = lerp(S, carry, k)` ponderado por alfa (k = retención).
fn carry_update(carry: &mut [u8], s: &[u8], k: f32) {
    for (c, s) in carry.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
        let (ca, sa) = (c[3] as f32 * k, s[3] as f32 * (1.0 - k));
        let a = ca + sa;
        if a < 0.5 {
            c.fill(0);
            continue;
        }
        for i in 0..3 {
            c[i] = ((c[i] as f32 * ca + s[i] as f32 * sa) / a + 0.5) as u8;
        }
        c[3] = (a + 0.5).min(255.0) as u8;
    }
}

/// Acerca el color de cada píxel al color medio (ponderado por alfa) del parche.
fn pull_to_mean(p: &mut [u8], t: f32) {
    let (mut sr, mut sg, mut sb, mut sa) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for c in p.chunks_exact(4) {
        let a = c[3] as f32;
        sr += c[0] as f32 * a;
        sg += c[1] as f32 * a;
        sb += c[2] as f32 * a;
        sa += a;
    }
    if sa <= 0.0 {
        return;
    }
    let m = [sr / sa, sg / sa, sb / sa];
    for c in p.chunks_exact_mut(4) {
        if c[3] > 0 {
            for i in 0..3 {
                c[i] = (c[i] as f32 + (m[i] - c[i] as f32) * t + 0.5) as u8;
            }
        }
    }
}

impl DabHook for PatchHook {
    fn extra_region(&self, dab: &DabInfo) -> Option<[i32; 4]> {
        let r = dab.diameter * 0.5;
        let (x0, y0, n) = patch_rect(dab.pos, r);
        match self.kind {
            PatchKind::Blur => {
                let pad = blur_radius(r, self.strength) as i32 + 2;
                Some([x0 - pad, y0 - pad, x0 + n as i32 + pad, y0 + n as i32 + pad])
            }
            PatchKind::Clone { offset } => {
                let (sx, sy) = (x0 + offset[0].round() as i32, y0 + offset[1].round() as i32);
                Some([sx, sy, sx + n as i32, sy + n as i32])
            }
            _ => None,
        }
    }

    fn before_dab(&mut self, dab: &mut DabInfo, src: &dyn PixelSource) {
        let r = dab.diameter * 0.5;
        let pf = if self.pressure_strength { 0.2 + 0.8 * dab.pressure } else { 1.0 };
        let strength = (self.strength * pf).clamp(0.0, 1.0);
        let (x0, y0, n) = patch_rect(dab.pos, r);
        match self.kind {
            PatchKind::Blur => {
                let rad = blur_radius(r, self.strength);
                let pad = rad as i32 + 2;
                // Se lee con margen para que el desenfoque del borde use vecinos reales.
                let mut big = read_patch(src, x0 - pad, y0 - pad, n + 2 * pad as usize);
                box_blur_n(&mut big, rad, 2);
                // Recorta al área del sello.
                let mut data = vec![0u8; n * n * 4];
                for j in 0..n {
                    let s = ((j + pad as usize) * big.w + pad as usize) * 4;
                    data[j * n * 4..(j + 1) * n * 4].copy_from_slice(&big.data[s..s + n * 4]);
                }
                dab.patch = Some(DabPatch { x0, y0, w: n, h: n, data });
                dab.alpha *= (0.25 + 0.75 * strength).min(1.0);
            }
            PatchKind::Clone { offset } => {
                let (sx, sy) = (x0 + offset[0].round() as i32, y0 + offset[1].round() as i32);
                let mut p = read_patch(src, sx, sy, n);
                // El parche se estampa en la posición del sello (no del origen).
                p.x0 = x0;
                p.y0 = y0;
                dab.patch = Some(p);
                dab.alpha *= strength;
            }
            PatchKind::Finger | PatchKind::Mixer | PatchKind::MixerWet => {
                let s = read_patch(src, x0, y0, n);
                let retain = match self.kind {
                    PatchKind::Finger => 0.5 + 0.45 * self.strength,
                    PatchKind::Mixer => 0.45 + 0.4 * self.strength,
                    _ => 0.6 + 0.35 * self.strength,
                };
                let Some(mut c) = self.carry.take() else {
                    // Primer sello: solo recoge.
                    self.carry = Some(s);
                    dab.alpha = 0.0;
                    return;
                };
                if c.w != n {
                    c = DabPatch { x0, y0, w: n, h: n, data: resample(&c, n) };
                }
                c.x0 = x0;
                c.y0 = y0;
                // Salida: lo arrastrado hasta ahora, estampado en la nueva posición.
                let mut out = DabPatch { x0, y0, w: n, h: n, data: c.data.clone() };
                match self.kind {
                    PatchKind::Mixer => pull_to_mean(&mut out.data, 0.35),
                    PatchKind::MixerWet => {
                        box_blur(&mut out, 2);
                        pull_to_mean(&mut out.data, 0.2);
                    }
                    _ => {}
                }
                // El depósito recoge lo que hay bajo el sello (antes de estamparlo).
                carry_update(&mut c.data, &s.data, retain);
                self.carry = Some(c);
                dab.patch = Some(out);
                dab.alpha *= (0.15 + 0.85 * strength).min(1.0);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush_engine::params::{MixParams, TipShape};
    use crate::brush_engine::StrokeEngine;
    use crate::tiles::FlatCanvas;
    use egui::pos2;

    const W: u32 = 240;
    const H: u32 = 120;

    fn buf(fill: [u8; 4]) -> Vec<u8> {
        let mut b = vec![0u8; (W * H * 4) as usize];
        for p in b.chunks_exact_mut(4) {
            p.copy_from_slice(&fill);
        }
        b
    }
    fn px(b: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * W + x) * 4) as usize;
        [b[i], b[i + 1], b[i + 2], b[i + 3]]
    }
    fn set(b: &mut [u8], x: u32, y: u32, c: [u8; 4]) {
        let i = ((y * W + x) * 4) as usize;
        b[i..i + 4].copy_from_slice(&c);
    }

    fn stroke(buf: &mut Vec<u8>, params: &BrushParams, hook: Option<Box<dyn DabHook>>, replace: bool, color: [u8; 4], pts: &[(f32, f32)]) {
        let mut c = FlatCanvas { buf, w: W, h: H };
        let mut e = StrokeEngine::new();
        e.replace = replace;
        e.set_hook(hook);
        e.begin(&mut c, params, color, false, pos2(pts[0].0, pts[0].1), 1.0);
        for p in &pts[1..] {
            e.move_to(&mut c, pos2(p.0, p.1), 1.0);
        }
        e.finish(&mut c);
    }

    fn round(size: f32) -> BrushParams {
        BrushParams { size, hardness: 1.0, interval: 0.1, tip: crate::brush_engine::TipParams { tips: vec![TipShape::Round], ..Default::default() }, ..BrushParams::default() }
    }

    #[test]
    fn oklab_roundtrip_and_purple() {
        for c in [[255u8, 0, 0], [12, 200, 90], [128, 128, 128], [0, 0, 255]] {
            let r = from_oklab(to_oklab(c));
            for k in 0..3 {
                assert!((r[k] as i32 - c[k] as i32).abs() <= 1, "{c:?} -> {r:?}");
            }
        }
        let m = mix_rgb([255, 0, 0], [0, 0, 255], 0.5, true);
        assert!(m[0] > 80 && m[2] > 80 && m[1] < m[0], "{m:?}");
    }

    #[test]
    fn mixing_picks_up_underlying_color() {
        // Lienzo rojo; pincel azul con 50 % de cantidad de pintura -> púrpura.
        let mut b = buf([255, 0, 0, 255]);
        let mut p = round(30.0);
        p.mix = MixParams { mix_color: 0.5, paint_amount: 0.5, color_stretch: 0.0, blur: 0.0, perceptual: true };
        stroke(&mut b, &p, color_hook(&p), false, [0, 0, 255, 255], &[(40.0, 60.0), (160.0, 60.0)]);
        let m = px(&b, 100, 60);
        assert!(m[0] > 70 && m[2] > 70, "no púrpura: {m:?}");
        assert!(m[0] < 250 && m[2] < 250, "{m:?}");
        // Sin mezcla (hook desactivado) el azul puro tapa el rojo.
        let mut b2 = buf([255, 0, 0, 255]);
        let p2 = round(30.0);
        assert!(color_hook(&p2).is_none());
        stroke(&mut b2, &p2, None, false, [0, 0, 255, 255], &[(40.0, 60.0), (160.0, 60.0)]);
        assert!(px(&b2, 100, 60)[0] < 5);
    }

    #[test]
    fn paint_amount_lowers_alpha_on_empty_canvas() {
        let mut b = buf([0, 0, 0, 0]);
        let mut p = round(30.0);
        p.mix = MixParams { mix_color: 0.0, paint_amount: 0.4, color_stretch: 0.0, blur: 0.0, perceptual: true };
        stroke(&mut b, &p, color_hook(&p), false, [0, 0, 255, 255], &[(100.0, 60.0), (100.0, 60.0)]); // un solo sello
        let a = px(&b, 100, 60)[3];
        assert!(a > 60 && a < 140, "alfa {a}");
    }

    #[test]
    fn finger_drags_color_along_stroke() {
        let mut b = buf([255, 255, 255, 255]);
        for y in 40..80 {
            for x in 60..90 {
                set(&mut b, x, y, [220, 20, 20, 255]);
            }
        }
        let p = round(30.0);
        stroke(&mut b, &p, Some(patch_hook(PatchKind::Finger, 0.9, false)), true, [0, 0, 0, 255], &[(70.0, 60.0), (150.0, 60.0)]);
        let far = px(&b, 115, 60);
        assert!(far[0] > 180 && far[1] < 200 && far[1] > 40, "no arrastró el rojo: {far:?}");
        // Control: fuera del recorrido sigue blanco.
        assert_eq!(px(&b, 115, 100), [255, 255, 255, 255]);
        // El rojo llega más lejos a la derecha que a la izquierda del origen.
        assert!(px(&b, 110, 60)[1] < 220);
    }

    #[test]
    fn blur_reduces_local_variance() {
        let mut b = buf([0, 0, 0, 255]);
        for y in 0..H {
            for x in 0..W {
                let v = if (x / 2 + y / 2) % 2 == 0 { 230 } else { 20 };
                set(&mut b, x, y, [v, v, v, 255]);
            }
        }
        let var = |b: &[u8]| {
            let (mut s, mut s2, mut n) = (0.0f64, 0.0f64, 0.0f64);
            for y in 50..70 {
                for x in 90..110 {
                    let v = px(b, x, y)[0] as f64;
                    s += v;
                    s2 += v * v;
                    n += 1.0;
                }
            }
            s2 / n - (s / n) * (s / n)
        };
        let v0 = var(&b);
        let p = round(60.0);
        stroke(&mut b, &p, Some(patch_hook(PatchKind::Blur, 0.8, false)), true, [0, 0, 0, 255], &[(60.0, 60.0), (140.0, 60.0)]);
        assert!(var(&b) < v0 * 0.35, "{} vs {}", var(&b), v0);
    }

    #[test]
    fn clone_copies_source_at_offset() {
        let mut b = buf([255, 255, 255, 255]);
        for y in 40..80 {
            for x in 20..60 {
                set(&mut b, x, y, [200, 30, 30, 255]);
            }
        }
        // Origen (x=40), destino (x=140): offset = -100.
        let p = round(30.0);
        stroke(&mut b, &p, Some(patch_hook(PatchKind::Clone { offset: [-100.0, 0.0] }, 1.0, false)), true, [0, 0, 0, 255], &[(140.0, 60.0), (150.0, 60.0)]);
        let c = px(&b, 142, 60);
        assert!(c[0] > 190 && c[1] < 60, "{c:?}");
        // Donde la copia cae sobre blanco (fuera del cuadrado rojo) queda blanco.
        assert_eq!(px(&b, 200, 60), [255, 255, 255, 255]);
    }

    // ----- A través del documento: sesión de trazo, deshacer, selección, máscara -----------------

    use crate::document::Document;

    /// Un trazo completo por la sesión del documento (como `stroke_begin`/`stroke_move`/`stroke_end`).
    fn doc_stroke(doc: &mut Document, params: &BrushParams, hook: Option<Box<dyn DabHook>>, replace: bool, color: [u8; 4], pts: &[(f32, f32)]) {
        doc.begin_stroke().unwrap();
        let mut e = StrokeEngine::new();
        e.replace = replace;
        e.set_hook(hook);
        let erase = false;
        if let Some(r) = doc.stroke_canvas().and_then(|mut c| e.begin(&mut c, params, color, erase, pos2(pts[0].0, pts[0].1), 1.0)) {
            doc.after_stamp(r);
        }
        for p in &pts[1..] {
            if let Some(r) = doc.stroke_canvas().and_then(|mut c| e.move_to(&mut c, pos2(p.0, p.1), 1.0)) {
                doc.after_stamp(r);
            }
        }
        if let Some(r) = doc.stroke_canvas().and_then(|mut c| e.finish(&mut c)) {
            doc.after_stamp(r);
        }
        doc.end_stroke();
        doc.composite_dirty();
    }

    fn dpx(doc: &Document, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * doc.width + x) * 4) as usize;
        doc.composite[i..i + 4].try_into().unwrap()
    }

    fn doc_with_red_block() -> Document {
        let mut d = Document::new(W, H);
        let mut p = round(40.0);
        p.interval = 0.05;
        doc_stroke(&mut d, &p, None, false, [220, 20, 20, 255], &[(80.0, 60.0), (80.0, 60.0)]);
        d
    }

    #[test]
    fn smudge_is_one_undo_step() {
        let mut d = doc_with_red_block();
        let before: Vec<u8> = d.composite.clone();
        let p = round(30.0);
        doc_stroke(&mut d, &p, Some(patch_hook(PatchKind::Finger, 0.9, false)), true, [0, 0, 0, 255], &[(80.0, 60.0), (130.0, 60.0), (180.0, 60.0)]);
        assert_ne!(d.composite, before, "el dedo no cambió nada");
        assert!(d.undo());
        d.composite_dirty();
        assert_eq!(d.composite, before, "un solo deshacer debe restaurar todo el trazo");
    }

    #[test]
    fn smudge_respects_selection() {
        let mut d = doc_with_red_block();
        // Selección: solo x >= 120.
        d.select_rect([120.0, 0.0, W as f32, H as f32], false, crate::document::SelectMode::New);
        let before = d.composite.clone();
        let p = round(30.0);
        doc_stroke(&mut d, &p, Some(patch_hook(PatchKind::Finger, 0.9, false)), true, [0, 0, 0, 255], &[(80.0, 60.0), (130.0, 60.0), (180.0, 60.0)]);
        for y in 0..H {
            for x in 0..119 {
                assert_eq!(dpx(&d, x, y), [before[((y * W + x) * 4) as usize], before[((y * W + x) * 4 + 1) as usize], before[((y * W + x) * 4 + 2) as usize], before[((y * W + x) * 4 + 3) as usize]], "fuera de la selección ({x},{y})");
            }
        }
        // Dentro sí se arrastra color.
        assert!(dpx(&d, 140, 60)[1] < 240, "{:?}", dpx(&d, 140, 60));
    }

    #[test]
    fn blur_on_mask_softens_mask_edge() {
        let mut d = Document::new(W, H);
        d.select_rect([0.0, 0.0, 120.0, H as f32], false, crate::document::SelectMode::New);
        d.mask_selection().unwrap(); // oculta x < 120
        d.deselect();
        assert!(d.editing_mask());
        let alpha = |d: &Document, x: u32| d.layers[d.active].mask_surface().unwrap().pixel(x, 60)[3];
        assert_eq!((alpha(&d, 110), alpha(&d, 130)), (255, 0));
        let p = round(60.0);
        doc_stroke(&mut d, &p, Some(patch_hook(PatchKind::Blur, 1.0, false)), true, [0, 0, 0, 255], &[(90.0, 60.0), (150.0, 60.0)]);
        let (a, b) = (alpha(&d, 112), alpha(&d, 128));
        assert!(a < 255 && b > 0, "el borde de la máscara no se suavizó: {a} {b}");
    }

    /// Rendimiento (solo con `--release`): tamaño 80 en 1080p, eventos de 12 px a 240 Hz. Métrica
    /// equivalente a `stroke_ms` por evento (`move_to` + `after_stamp`).
    #[test]
    fn blend_perf_release() {
        let mut d = Document::new(1920, 1080);
        // Contenido: rejilla de colores para que los parches no sean triviales.
        let mut base = round(60.0);
        base.interval = 0.9;
        let pts: Vec<(f32, f32)> = (0..30).flat_map(|i| [(100.0 + i as f32 * 55.0, 300.0), (100.0 + i as f32 * 55.0, 700.0)]).collect();
        for (k, c) in [[220u8, 30, 30, 255], [30, 200, 60, 255], [40, 60, 220, 255]].iter().enumerate() {
            let mut p = base.clone();
            p.size = 70.0;
            let line: Vec<(f32, f32)> = pts.iter().map(|q| (q.0, q.1 + k as f32 * 90.0)).collect();
            doc_stroke(&mut d, &p, None, false, *c, &line);
        }
        let tools = [("blur", PatchKind::Blur), ("finger", PatchKind::Finger), ("mixer", PatchKind::Mixer), ("wet", PatchKind::MixerWet)];
        for (name, kind) in tools {
            let mut p = round(80.0);
            p.interval = if kind == PatchKind::Blur { 0.25 } else { 0.12 }; // como en tool_blend.rs
            d.begin_stroke().unwrap();
            let mut e = StrokeEngine::new();
            e.replace = true;
            e.set_hook(Some(patch_hook(kind, 0.7, true)));
            let (mut x, y) = (100.0f32, 330.0f32);
            let r = d.stroke_canvas().and_then(|mut c| e.begin(&mut c, &p, [0, 0, 0, 255], false, pos2(x, y), 0.8));
            if let Some(r) = r {
                d.after_stamp(r);
            }
            let (mut total, mut n) = (0.0f64, 0u32);
            for i in 0..140 {
                x += 12.0;
                let t0 = std::time::Instant::now();
                if let Some(r) = d.stroke_canvas().and_then(|mut c| e.move_to(&mut c, pos2(x, y + (i as f32 * 0.2).sin() * 10.0), 0.8)) {
                    d.after_stamp(r);
                }
                total += t0.elapsed().as_secs_f64() * 1000.0;
                n += 1;
            }
            e.finish(&mut d.stroke_canvas().unwrap());
            d.end_stroke();
            let avg = total / n as f64;
            eprintln!("blend_ms_avg[{name}] = {avg:.3} ms/evento (tamaño 80, 1080p)");
            if !cfg!(debug_assertions) {
                assert!(avg < 1.5, "{name}: {avg} ms");
            }
        }
    }
}
