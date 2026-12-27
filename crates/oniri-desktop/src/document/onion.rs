//! Papel cebolla: ajustes, elección de los dibujos vecinos de cada pista y entradas de pintado.
//!
//! Los vecinos se cuentan en **dibujos distintos** (ids de cel), no en frames: se salta el cel
//! actual, las repeticiones del mismo cel (cels enlazados) y los tramos vacíos.

use super::{Document, Layer};
use crate::tiles::TiledSurface;
use serde::{Deserialize, Serialize};
use std::ops::Bound;

/// Máximo de dibujos anteriores / posteriores por pista.
pub const MAX_ONION: u8 = 5;
/// Tope de cels de papel cebolla por composición (se descartan los más lejanos): acota la
/// memoria caliente cuando hay varias pistas marcadas.
pub const MAX_ONION_CELS: usize = 24;

/// Cómo se colorea el papel cebolla.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OnionColor {
    /// Silueta plana del tinte (anterior rosa, siguiente azul).
    #[default]
    Color,
    /// Tinte al 50 % mezclado con el color original del dibujo.
    HalfColor,
    /// Solo el tinte, modulado por la luminancia del dibujo (la tinta oscura queda más oscura).
    Mono,
}

/// Ajustes del papel cebolla. Todo menos `enabled` se guarda en `animation.json`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OnionSkin {
    #[serde(skip, default = "yes")]
    pub enabled: bool,
    /// Dibujos anteriores y posteriores que se muestran (0 a `MAX_ONION`).
    pub prev_count: u8,
    pub next_count: u8,
    pub color_mode: OnionColor,
    /// Opacidad del dibujo más cercano.
    pub start_opacity: f32,
    /// Factor de caída por dibujo: el n-ésimo se ve con `start_opacity * step^(n-1)`.
    pub step: f32,
    /// Las pistas bloqueadas (o dentro de una carpeta bloqueada) no muestran papel cebolla.
    pub hide_locked: bool,
    pub prev_tint: [u8; 3],
    pub next_tint: [u8; 3],
}

fn yes() -> bool {
    true
}

impl Default for OnionSkin {
    fn default() -> Self {
        Self {
            enabled: true,
            prev_count: 1,
            next_count: 1,
            color_mode: OnionColor::Color,
            start_opacity: 0.35,
            step: 0.5,
            hide_locked: true,
            prev_tint: [236, 132, 170],
            next_tint: [129, 170, 240],
        }
    }
}

impl OnionSkin {
    /// Acota los valores (un `animation.json` editado a mano o corrupto no debe romper nada).
    pub fn sanitized(mut self) -> Self {
        self.prev_count = self.prev_count.min(MAX_ONION);
        self.next_count = self.next_count.min(MAX_ONION);
        let fix = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.start_opacity = fix(self.start_opacity, 0.0, 1.0, 0.35);
        self.step = fix(self.step, 0.0, 1.0, 0.5);
        self
    }

    /// Opacidad del dibujo a distancia `dist` (1 = el más cercano). Nunca crece con la distancia.
    pub fn opacity_at(&self, dist: u8) -> f32 {
        let n = dist.saturating_sub(1) as i32;
        (self.start_opacity * self.step.powi(n)).clamp(0.0, 1.0)
    }
}

/// Un dibujo vecino de una pista.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnionCel {
    pub cel: u32,
    /// Frame donde empieza el tramo de ese dibujo (la clave de exposición más cercana).
    pub start: i32,
    /// Distancia en dibujos distintos (1 = el más cercano).
    pub dist: u8,
    /// `true` = posterior al frame actual.
    pub next: bool,
}

/// Entrada de pintado: lleva su propia opacidad, modo de color y transformación inversa opcional.
pub(super) struct OnionEntry<'a> {
    pub surf: &'a TiledSurface,
    pub tint: [f32; 3],
    pub opacity: f32,
    pub mode: OnionColor,
    pub inv: Option<super::Mat2D>,
}

impl OnionEntry<'_> {
    /// Recorre la fila `y` (`x0..x1`) y llama a `f(índice en la fila, color, alfa)` por cada
    /// píxel visible del dibujo. El modo de color se decide una vez por tramo, no por píxel; en
    /// modo Color no se leen los canales RGB del original.
    #[inline(always)]
    pub(super) fn for_each_px(&self, y: u32, x0: u32, x1: u32, mut f: impl FnMut(usize, [f32; 3], f32)) {
        let (t, op) = (self.tint, self.opacity);
        if let Some(inv) = self.inv {
            let fy = y as f32 + 0.5;
            let [mut ux, mut uy] = inv.apply([x0 as f32 + 0.5, fy]);
            let (dux, duy) = (inv.0[0], inv.0[2]);
            for x in x0..x1 {
                let [pr, pg, pb, pa] = super::sample_bilinear_premul(self.surf, ux - 0.5, uy - 0.5);
                ux += dux;
                uy += duy;
                let a = pa * op;
                if a <= 0.001 {
                    continue;
                }
                let inv_pa = 1.0 / pa.max(1e-6);
                let (r, g, b) = (pr * inv_pa, pg * inv_pa, pb * inv_pa);
                let col = match self.mode {
                    OnionColor::Color => t,
                    OnionColor::HalfColor => [t[0] * 0.5 + r * 0.5, t[1] * 0.5 + g * 0.5, t[2] * 0.5 + b * 0.5],
                    OnionColor::Mono => {
                        let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                        let m = 0.5 + 0.5 * lum;
                        [t[0] * m, t[1] * m, t[2] * m]
                    }
                };
                f((x - x0) as usize, col, a);
            }
            return;
        }
        #[inline(always)]
        fn run(src: &[u8], n: usize, o: usize, op: f32, f: &mut impl FnMut(usize, [f32; 3], f32), color: impl Fn(&[u8]) -> [f32; 3]) {
            for i in 0..n {
                let a = src[i * 4 + 3] as f32 * (1.0 / 255.0) * op;
                if a > 0.0 {
                    f(o + i, color(&src[i * 4..i * 4 + 4]), a);
                }
            }
        }
        self.surf.row_spans(y, x0, x1, |xs, px, n| {
            let Some(src) = px else { return };
            let (o, n) = ((xs - x0) as usize, n as usize);
            match self.mode {
                OnionColor::Color => run(src, n, o, op, &mut f, |_| t),
                OnionColor::HalfColor => run(src, n, o, op, &mut f, |s| {
                    let k = 0.5 / 255.0;
                    [t[0] * 0.5 + s[0] as f32 * k, t[1] * 0.5 + s[1] as f32 * k, t[2] * 0.5 + s[2] as f32 * k]
                }),
                OnionColor::Mono => run(src, n, o, op, &mut f, |s| {
                    let lum = (0.299 * s[0] as f32 + 0.587 * s[1] as f32 + 0.114 * s[2] as f32) / 255.0;
                    let m = 0.5 + 0.5 * lum;
                    [t[0] * m, t[1] * m, t[2] * m]
                }),
            }
        });
    }
}

impl Layer {
    /// Hasta `prev` dibujos anteriores y `next` posteriores a `frame`, del más cercano al más
    /// lejano de cada lado. Sin desbordes en los extremos de `i32` ni con frames negativos.
    pub fn onion_cels(&self, frame: i32, prev: u8, next: u8) -> Vec<OnionCel> {
        const CAP: usize = MAX_ONION as usize + 1;
        let (prev, next) = (prev.min(MAX_ONION), next.min(MAX_ONION));
        let cur = self.cel_at(frame);
        let cur_start = self.exposure.range(..=frame).next_back().map_or(i32::MIN, |(k, _)| *k);
        let mut out = Vec::with_capacity((prev + next) as usize);
        let insert_seen = |seen: &mut [u32; CAP], len: &mut usize, id: u32| -> bool {
            if seen[..*len].contains(&id) {
                return false;
            }
            if *len < CAP {
                seen[*len] = id;
                *len += 1;
            }
            true
        };
        if prev > 0 {
            let mut seen = [0u32; CAP];
            let mut slen = 0usize;
            if let Some(c) = cur {
                seen[slen] = c;
                slen += 1;
            }
            for (k, v) in self.exposure.range(..cur_start).rev() {
                let Some(c) = *v else { continue };
                if !insert_seen(&mut seen, &mut slen, c) {
                    continue;
                }
                out.push(OnionCel { cel: c, start: *k, dist: out.len() as u8 + 1, next: false });
                if out.len() >= prev as usize {
                    break;
                }
            }
        }
        let n_prev = out.len();
        if next > 0 {
            let mut seen = [0u32; CAP];
            let mut slen = 0usize;
            if let Some(c) = cur {
                seen[slen] = c;
                slen += 1;
            }
            for (k, v) in self.exposure.range((Bound::Excluded(frame), Bound::Unbounded)) {
                let Some(c) = *v else { continue };
                if !insert_seen(&mut seen, &mut slen, c) {
                    continue;
                }
                out.push(OnionCel { cel: c, start: *k, dist: (out.len() - n_prev) as u8 + 1, next: true });
                if out.len() - n_prev >= next as usize {
                    break;
                }
            }
        }
        out
    }
}

/// Cuántos dibujos de `starts` (inicios de los vecinos de ese lado, del más cercano al más
/// lejano) quedan dentro de un corchete arrastrado hasta `frame`. El corchete se ajusta a los
/// inicios de dibujo: soltarlo entre dos dibujos elige el más cercano al cabezal.
pub fn bracket_count(starts: &[i32], frame: i32, next: bool) -> u8 {
    starts.iter().take(MAX_ONION as usize).take_while(|s| if next { **s <= frame } else { **s >= frame }).count() as u8
}

impl Document {
    /// Pistas que muestran papel cebolla ahora: las marcadas (`Layer::onion`) o, si no hay
    /// ninguna, la activa. Solo capas de animación visibles (y desbloqueadas con `hide_locked`).
    pub fn onion_layers(&self) -> Vec<usize> {
        let ok = |i: usize| {
            let l = &self.layers[i];
            l.animated && !l.folder && self.is_shown(i) && !(self.onion.hide_locked && self.is_locked(i))
        };
        let marked: Vec<usize> = (0..self.layers.len()).filter(|&i| self.layers[i].onion && self.layers[i].animated).collect();
        if marked.is_empty() {
            Some(self.active).filter(|&i| i < self.layers.len() && ok(i)).into_iter().collect()
        } else {
            marked.into_iter().filter(|&i| ok(i)).collect()
        }
    }

    /// Pista cuyos dibujos fijan la posición de los corchetes de la regla: la activa si es de
    /// animación; si no, la primera marcada.
    pub fn onion_reference_layer(&self) -> Option<usize> {
        let anim = |i: usize| self.layers.get(i).is_some_and(|l| l.animated && !l.folder);
        if anim(self.active) {
            Some(self.active)
        } else {
            (0..self.layers.len()).find(|&i| anim(i) && self.layers[i].onion)
        }
    }

    /// Inicios de los dibujos vecinos (anteriores, siguientes) de la pista de referencia, del
    /// más cercano al más lejano y hasta `MAX_ONION` por lado: a ellos se ajustan los corchetes.
    pub fn onion_bracket_starts(&self) -> (Vec<i32>, Vec<i32>) {
        let Some(l) = self.onion_reference_layer().map(|i| &self.layers[i]) else { return Default::default() };
        let v = l.onion_cels(self.frame, MAX_ONION, MAX_ONION);
        let side = |next: bool| v.iter().filter(|c| c.next == next).map(|c| c.start).collect();
        (side(false), side(true))
    }

    /// Todos los cels de papel cebolla visibles `(pista, cel)`, del más lejano al más cercano.
    /// Vacío con el papel cebolla desactivado. Sin más de `MAX_ONION_CELS` entradas.
    pub fn onion_plan(&self) -> Vec<(usize, OnionCel)> {
        if !self.onion.enabled {
            return Vec::new();
        }
        let mut v: Vec<(usize, OnionCel)> = self
            .onion_layers()
            .into_iter()
            .flat_map(|i| self.layers[i].onion_cels(self.frame, self.onion.prev_count, self.onion.next_count).into_iter().map(move |c| (i, c)))
            .collect();
        v.sort_by_key(|(_, c)| c.dist); // estable: cercanos primero
        v.truncate(MAX_ONION_CELS);
        v.reverse();
        v
    }

    /// Activa o desactiva el papel cebolla de una pista; con `solo`, la deja como única marcada
    /// (solo de UI: no entra en el historial).
    pub fn set_layer_onion(&mut self, idx: usize, on: bool, solo: bool) {
        if idx >= self.layers.len() {
            return;
        }
        if solo {
            // Alt+clic sobre la única marcada la libera (vuelve a valer la pista activa).
            let only = self.layers[idx].onion && self.layers.iter().filter(|l| l.onion).count() == 1;
            for (i, l) in self.layers.iter_mut().enumerate() {
                l.onion = i == idx && !only;
            }
        } else {
            self.layers[idx].onion = on;
        }
        self.mark_all_dirty();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::paint;
    use crate::document::{CelLength, ColorMode, DocMeta};

    /// Documento de 8x4 con un cel de 1 frame con un píxel propio en cada frame de `frames`.
    fn doc_with(frames: &[i32]) -> Document {
        let mut d = Document::new(8, 4);
        d.auto_cel.length = CelLength::OneFrame;
        for (k, f) in frames.iter().enumerate() {
            d.set_frame(*f);
            paint(&mut d, k as u32, 1, [0, 0, 0, 255]);
        }
        d
    }

    fn px(d: &Document, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * d.width + x) * 4) as usize;
        d.composite[i..i + 4].try_into().unwrap()
    }

    fn cels_at(d: &Document, f: i32, p: u8, n: u8) -> Vec<(u32, u8, bool)> {
        d.layers[d.active].onion_cels(f, p, n).iter().map(|o| (o.cel, o.dist, o.next)).collect()
    }

    #[test]
    fn counts_and_gaps_are_measured_in_drawings() {
        // Cels 1..=5 en los frames 1, 2, 3, 6 y 7 (4 y 5 vacíos).
        let d = doc_with(&[1, 2, 3, 6, 7]);
        assert_eq!(cels_at(&d, 3, 2, 2), vec![(2, 1, false), (1, 2, false), (4, 1, true), (5, 2, true)]);
        // Un hueco no cuenta como dibujo: desde el frame 5 (vacío) también se ve el 3 y el 6.
        assert_eq!(cels_at(&d, 5, 1, 1), vec![(3, 1, false), (4, 1, true)]);
        // Pedir más de lo que hay devuelve lo que hay; 0 no devuelve nada de ese lado.
        assert_eq!(cels_at(&d, 3, 5, 0), vec![(2, 1, false), (1, 2, false)]);
        assert_eq!(cels_at(&d, 3, 0, 0), vec![]);
        assert_eq!(cels_at(&d, 3, 9, 9).len(), 4); // tope MAX_ONION
        // Inicios para los corchetes.
        let l = &d.layers[d.active];
        let starts: Vec<i32> = l.onion_cels(3, 5, 5).iter().filter(|c| !c.next).map(|c| c.start).collect();
        assert_eq!(starts, vec![2, 1]);
    }

    #[test]
    fn repeated_and_linked_cels_count_once_and_skip_the_current() {
        let mut d = doc_with(&[1, 2, 3, 6, 7]);
        d.anim_expose(10, 1).unwrap(); // el cel 1 vuelve a verse en el 10 (enlazado)
        // En el 10 (cel 1): ni el actual ni sus repeticiones aparecen como vecinos.
        assert_eq!(cels_at(&d, 10, 5, 5), vec![(5, 1, false), (4, 2, false), (3, 3, false), (2, 4, false)]);
        // En el 8 (hueco): el 1 aparece una vez como siguiente y una como anterior (lados distintos).
        let v = cels_at(&d, 8, 5, 5);
        assert_eq!(v.iter().filter(|c| c.0 == 1 && c.2).count(), 1);
        assert_eq!(v.iter().filter(|c| c.0 == 1 && !c.2).count(), 1);
        // Un cel repetido dentro del mismo lado solo cuenta una vez.
        d.anim_expose(5, 4).unwrap();
        d.anim_expose(8, 4).unwrap();
        let prev: Vec<u32> = cels_at(&d, 12, 5, 0).iter().map(|c| c.0).collect();
        assert_eq!(prev.iter().filter(|c| **c == 4).count(), 1);
    }

    #[test]
    fn negative_frames_and_i32_extremes_do_not_overflow() {
        let d = doc_with(&[-3, -2, 1]);
        assert_eq!(cels_at(&d, -3, 2, 2), vec![(2, 1, true), (3, 2, true)]);
        assert_eq!(cels_at(&d, -1, 1, 1), vec![(2, 1, false), (3, 1, true)]);
        let l = &d.layers[d.active];
        for f in [i32::MIN, i32::MIN + 1, -1, i32::MAX - 1, i32::MAX] {
            let v = l.onion_cels(f, 5, 5);
            assert!(v.len() <= 6, "{f}");
        }
        assert_eq!(l.onion_cels(i32::MAX, 5, 5).iter().filter(|c| c.next).count(), 0);
        assert_eq!(l.onion_cels(i32::MAX, 5, 5).iter().filter(|c| !c.next).count(), 3);
        assert_eq!(l.onion_cels(i32::MIN, 5, 5).iter().filter(|c| !c.next).count(), 0);
        assert_eq!(l.onion_cels(i32::MIN, 5, 5).iter().filter(|c| c.next).count(), 3);
        // Una clave en el extremo máximo tampoco desborda al calcular la posición del corchete.
        assert_eq!(bracket_count(&[i32::MAX], i32::MAX, true), 1);
        assert_eq!(bracket_count(&[i32::MIN], i32::MIN, false), 1);
    }

    #[test]
    fn bracket_count_snaps_to_drawing_starts() {
        let prev = [6, 4, 1];
        assert_eq!(bracket_count(&prev, 7, false), 0); // más cerca del cabezal que el primero
        assert_eq!(bracket_count(&prev, 6, false), 1);
        assert_eq!(bracket_count(&prev, 5, false), 1);
        assert_eq!(bracket_count(&prev, 4, false), 2);
        assert_eq!(bracket_count(&prev, -100, false), 3);
        let next = [8, 10, 12, 13, 14, 15, 16];
        assert_eq!(bracket_count(&next, 7, true), 0);
        assert_eq!(bracket_count(&next, 10, true), 2);
        assert_eq!(bracket_count(&next, 1000, true), MAX_ONION); // nunca más del máximo
    }

    #[test]
    fn opacity_falls_off_and_plan_paints_farthest_first() {
        let mut o = OnionSkin::default();
        assert_eq!((o.prev_count, o.next_count, o.start_opacity, o.step, o.hide_locked), (1, 1, 0.35, 0.5, true));
        let ops: Vec<f32> = (1..=5).map(|n| o.opacity_at(n)).collect();
        assert!((ops[0] - 0.35).abs() < 1e-6 && (ops[1] - 0.175).abs() < 1e-6);
        assert!(ops.windows(2).all(|w| w[0] > w[1]));
        o.step = 1.0;
        assert!((o.opacity_at(5) - 0.35).abs() < 1e-6);

        let mut d = doc_with(&[1, 2, 3, 4, 5, 6, 7]);
        d.set_frame(4);
        d.onion.prev_count = 3;
        d.onion.next_count = 3;
        let plan = d.onion_plan();
        assert_eq!(plan.len(), 6);
        assert!(plan.windows(2).all(|w| w[0].1.dist >= w[1].1.dist), "del más lejano al más cercano");
        assert_eq!(plan.last().unwrap().1.dist, 1);
        d.onion.enabled = false;
        assert!(d.onion_plan().is_empty());
    }

    /// Cuatro cels con un píxel verde en (1,1), rojo en (2,1)... según el caso.
    #[test]
    fn nearest_drawing_wins_where_drawings_overlap() {
        let mut d = Document::new(8, 4);
        d.auto_cel.length = CelLength::OneFrame;
        d.set_frame(1);
        paint(&mut d, 1, 1, [255, 0, 0, 255]); // lejano: rojo
        d.set_frame(2);
        paint(&mut d, 1, 1, [0, 255, 0, 255]); // cercano: verde
        d.set_frame(3);
        paint(&mut d, 5, 1, [0, 0, 0, 255]);
        d.onion.prev_count = 2;
        d.onion.color_mode = OnionColor::HalfColor;
        d.onion.start_opacity = 1.0;
        d.onion.step = 0.9;
        d.mark_all_dirty();
        d.composite_dirty();
        // Con opacidad casi plena manda el cercano (verde + tinte rosa a medias).
        let p = px(&d, 1, 1);
        assert!(p[1] > p[0] && p[1] > 150, "{p:?}");
        // Con el modo Color se ve el tinte plano del anterior más cercano.
        d.onion.color_mode = OnionColor::Color;
        d.onion.step = 0.0; // el segundo dibujo desaparece
        d.mark_all_dirty();
        d.composite_dirty();
        assert_eq!(px(&d, 1, 1), [236, 132, 170, 255]);
    }

    #[test]
    fn color_modes_blend_tint_and_original() {
        let mut d = Document::new(8, 4);
        d.auto_cel.length = CelLength::OneFrame;
        d.set_frame(1);
        paint(&mut d, 1, 1, [0, 255, 0, 255]);
        paint(&mut d, 2, 1, [0, 0, 0, 255]);
        d.set_frame(2);
        paint(&mut d, 6, 1, [0, 0, 0, 255]);
        d.onion.start_opacity = 1.0;
        let near = |a: [u8; 4], b: [u8; 3]| (0..3).all(|k| (a[k] as i32 - b[k] as i32).abs() <= 1) && a[3] == 255;
        let show = |d: &mut Document, m| {
            d.onion.color_mode = m;
            d.mark_all_dirty();
            d.composite_dirty();
        };
        show(&mut d, OnionColor::Color);
        assert!(near(px(&d, 1, 1), [236, 132, 170]) && near(px(&d, 2, 1), [236, 132, 170]));
        show(&mut d, OnionColor::HalfColor);
        assert!(near(px(&d, 1, 1), [118, 194, 85]), "{:?}", px(&d, 1, 1));
        assert!(near(px(&d, 2, 1), [118, 66, 85]), "{:?}", px(&d, 2, 1));
        show(&mut d, OnionColor::Mono);
        // Negro: tinte a la mitad; verde puro: luminancia 0.587.
        assert!(near(px(&d, 2, 1), [118, 66, 85]), "{:?}", px(&d, 2, 1));
        let m = 0.5 + 0.5 * 0.587;
        assert!(near(px(&d, 1, 1), [(236.0 * m + 0.5) as u8, (132.0 * m + 0.5) as u8, (170.0 * m + 0.5) as u8]), "{:?}", px(&d, 1, 1));
    }

    #[test]
    fn gray_and_mono_documents_keep_every_onion_tint() {
        for mode in [ColorMode::Gray, ColorMode::Mono] {
            let mut d = doc_with(&[1, 2, 3, 4]);
            d.set_frame(3);
            d.onion.prev_count = 2;
            d.set_meta(DocMeta { color_mode: mode, ..*d.meta() });
            d.composite_dirty();
            for x in [0, 1] {
                let p = px(&d, x, 1);
                assert!(p != [255; 4] && p[0] > p[2], "{mode:?} {x} {p:?}");
            }
            assert!(px(&d, 3, 1)[2] > px(&d, 3, 1)[0], "{mode:?}: siguiente azul");
        }
    }

    #[test]
    fn locked_and_hidden_tracks_show_no_onion() {
        let mut d = doc_with(&[1, 2, 3]);
        d.set_frame(2);
        let a = d.active;
        assert_eq!(d.onion_layers(), vec![a]);
        d.layers[a].locked = true;
        assert!(d.onion_layers().is_empty() && d.onion_plan().is_empty());
        d.onion.hide_locked = false;
        assert_eq!(d.onion_layers(), vec![a]);
        d.layers[a].locked = false;
        d.layers[a].visible = false;
        assert!(d.onion_plan().is_empty());
        d.layers[a].visible = true;
        // Una capa que no es de animación nunca muestra papel cebolla.
        d.add_layer(false);
        assert!(d.onion_layers().is_empty());
    }

    #[test]
    fn several_marked_tracks_replace_the_active_one() {
        let mut d = doc_with(&[1, 2, 3]);
        let first = d.active;
        d.add_layer(true);
        let second = d.active;
        for (k, f) in [1, 2, 3].iter().enumerate() {
            d.set_frame(*f);
            paint(&mut d, 4 + k as u32, 2, [0, 0, 0, 255]);
        }
        d.set_frame(2);
        d.onion.hide_locked = true;
        // Sin marcas: solo la activa.
        assert_eq!(d.onion_layers(), vec![second]);
        d.set_layer_onion(first, true, false);
        d.set_layer_onion(second, true, false);
        assert_eq!(d.onion_layers(), vec![first, second]);
        let plan = d.onion_plan();
        assert_eq!((plan.len(), plan.iter().filter(|(i, _)| *i == first).count()), (4, 2));
        // La marca de otra pista sustituye a la activa; una marcada y bloqueada no cuenta.
        d.set_layer_onion(second, false, false);
        assert_eq!(d.onion_layers(), vec![first]);
        d.layers[first].locked = true;
        assert!(d.onion_layers().is_empty());
        d.layers[first].locked = false;
        // Alt+clic: deja una sola; otra vez sobre la misma la libera.
        d.set_layer_onion(second, true, true);
        assert_eq!(d.onion_layers(), vec![second]);
        assert!(!d.layers[first].onion);
        d.set_layer_onion(second, true, true);
        assert!(d.layers.iter().all(|l| !l.onion));
        assert_eq!(d.onion_layers(), vec![second]); // vuelve la activa
        // Pista de referencia de los corchetes: la activa si es de animación.
        assert_eq!(d.onion_reference_layer(), Some(second));
        d.add_layer(false);
        assert_eq!(d.onion_reference_layer(), None);
        d.set_layer_onion(first, true, false);
        assert_eq!(d.onion_reference_layer(), Some(first));
    }

    #[test]
    fn cold_onion_cels_are_decompressed_and_the_budget_still_applies() {
        let mut d = doc_with(&[1, 2, 3, 4, 5, 6, 7]);
        d.set_frame(4);
        d.onion.prev_count = 2;
        d.onion.next_count = 2;
        let l = d.active;
        let ids: Vec<u32> = d.layers[l].cels.keys().copied().collect();
        for id in &ids {
            d.layers[l].cels.get_mut(id).unwrap().pack();
        }
        assert!(ids.iter().all(|id| !d.layers[l].cels[id].is_hot()));
        d.set_cel_budget(0);
        d.mark_all_dirty();
        d.composite_dirty();
        let hot: Vec<u32> = ids.iter().copied().filter(|id| d.layers[l].cels[id].is_hot()).collect();
        // Actual (4), dos anteriores (3, 2) y dos posteriores (5, 6); el resto sigue comprimido.
        assert_eq!(hot, vec![2, 3, 4, 5, 6]);
        assert_eq!(px(&d, 1, 1)[3], 255);
        assert_ne!(px(&d, 1, 1), [255; 4], "el cel frío se ha pintado");
        // Apagado, solo queda el actual.
        d.onion.enabled = false;
        d.composite_dirty();
        d.ensure_resident();
        let hot: Vec<u32> = ids.iter().copied().filter(|id| d.layers[l].cels[id].is_hot()).collect();
        assert_eq!(hot, vec![4]);
    }

    #[test]
    fn many_marked_tracks_are_capped() {
        let mut d = doc_with(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
        let first = d.active;
        for _ in 0..4 {
            d.add_layer(true);
            for f in 1..=11 {
                d.set_frame(f);
                paint(&mut d, 0, 2, [0, 0, 0, 255]);
            }
        }
        d.set_frame(6);
        d.onion.prev_count = 5;
        d.onion.next_count = 5;
        for i in 0..d.layers.len() {
            d.layers[i].onion = d.layers[i].animated;
        }
        assert!(d.layers[first].onion);
        let plan = d.onion_plan();
        assert_eq!(plan.len(), MAX_ONION_CELS);
        // Lo que se descarta es lo más lejano.
        assert!(plan.iter().all(|(_, c)| c.dist >= 1) && plan.iter().filter(|(_, c)| c.dist == 1).count() == 10);
    }

    #[test]
    fn duplicates_drop_the_onion_mark_and_merge_down_keeps_it() {
        let mut d = doc_with(&[1, 2]);
        let first = d.active;
        d.set_layer_onion(first, true, false);
        d.duplicate_layer();
        assert_eq!(d.layers.len(), 3);
        assert!(d.layers[first].onion && !d.layers[first + 1].onion, "la copia no hereda la marca");
        // Combinar hacia abajo: la inferior conserva la marca de cualquiera de las dos.
        d.active = first + 1;
        d.layers[first].onion = false;
        d.layers[first + 1].onion = true;
        d.merge_down().unwrap();
        assert!(d.layers[first].onion);
    }
}
