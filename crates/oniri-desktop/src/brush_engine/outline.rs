//! Silueta de una punta de imagen para el cursor: "marching squares" sobre una copia suavizada
//! (el grano interior no debe generar cientos de islas). Se calcula una vez por punta y solo
//! guarda unos pocos polígonos.

use super::tip::{TipImage, TIP_N};
use std::collections::{HashMap, HashSet};

/// Lado de la rejilla de trabajo: la imagen más un margen vacío que cierra todos los contornos.
const M: usize = TIP_N + 4;
/// Bucles con menos vértices que esto son motas y no se dibujan.
const MIN_LOOP: usize = 8;

/// Vértice en una arista de la rejilla: (celda, 0 = horizontal, 1 = vertical).
type Edge = (usize, u8);

fn blur(src: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0; M * M];
    for y in 1..M - 1 {
        for x in 1..M - 1 {
            let mut s = 0.0;
            for dy in 0..3 {
                for dx in 0..3 {
                    s += src[(y + dy - 1) * M + x + dx - 1];
                }
            }
            out[y * M + x] = s / 9.0;
        }
    }
    out
}

/// Polígonos cerrados en coordenadas de punta `u, v ∈ [-1, 1]`.
pub fn trace(img: &TipImage) -> Vec<Vec<[f32; 2]>> {
    let mut g = vec![0.0f32; M * M];
    for y in 0..TIP_N {
        for x in 0..TIP_N {
            g[(y + 2) * M + x + 2] = img.a[y * TIP_N + x] as f32 / 255.0;
        }
    }
    let g = blur(&blur(&g));
    let level = g.iter().fold(0.0f32, |m, &v| m.max(v)) * 0.25;
    if level <= 0.0 {
        return Vec::new();
    }

    let point = |(i, dir): Edge| -> [f32; 2] {
        let (x, y) = (i % M, i / M);
        let j = if dir == 0 { i + 1 } else { i + M };
        let t = ((level - g[i]) / (g[j] - g[i])).clamp(0.0, 1.0);
        let (px, py) = if dir == 0 { (x as f32 + t, y as f32) } else { (x as f32, y as f32 + t) };
        // Centro del texel `k` de la imagen → (k + 0.5) / TIP_N * 2 - 1.
        [(px - 1.5) / TIP_N as f32 * 2.0 - 1.0, (py - 1.5) / TIP_N as f32 * 2.0 - 1.0]
    };

    let mut links: HashMap<Edge, Vec<Edge>> = HashMap::new();
    let mut order: Vec<Edge> = Vec::new();
    for y in 0..M - 1 {
        for x in 0..M - 1 {
            let i = y * M + x;
            let c = [g[i] > level, g[i + 1] > level, g[i + M + 1] > level, g[i + M] > level];
            // Arriba, derecha, abajo, izquierda.
            let edges: [Edge; 4] = [(i, 0), (i + 1, 1), (i + M, 0), (i, 1)];
            let cut: Vec<Edge> = (0..4).filter(|&k| c[k] != c[(k + 1) % 4]).map(|k| edges[k]).collect();
            // 2 cortes: un segmento. 4 (silla): se emparejan en orden.
            for pair in cut.chunks_exact(2) {
                for (a, b) in [(pair[0], pair[1]), (pair[1], pair[0])] {
                    let v = links.entry(a).or_default();
                    if v.is_empty() {
                        order.push(a);
                    }
                    v.push(b);
                }
            }
        }
    }

    let mut loops = Vec::new();
    let mut seen: HashSet<Edge> = HashSet::new();
    for &start in &order {
        if seen.contains(&start) {
            continue;
        }
        let mut pts = Vec::new();
        let mut cur = start;
        loop {
            seen.insert(cur);
            pts.push(point(cur));
            match links[&cur].iter().find(|n| !seen.contains(*n)) {
                Some(&n) => cur = n,
                None => break,
            }
        }
        if pts.len() >= MIN_LOOP {
            // La mitad de los vértices basta para un cursor.
            loops.push(pts.into_iter().step_by(2).collect());
        }
    }
    loops
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush_engine::tip::{tip_outline, ProcTip};

    fn extent(loops: &[Vec<[f32; 2]>]) -> (f32, f32) {
        loops.iter().flatten().fold((0.0, 0.0), |(x, y), p| (f32::max(x, p[0].abs()), f32::max(y, p[1].abs())))
    }

    #[test]
    fn every_tip_has_a_bounded_outline() {
        for t in ProcTip::ALL {
            let l = tip_outline(t);
            assert!(!l.is_empty(), "{t:?} sin silueta");
            assert!(l.len() <= 24, "{t:?}: {} islas", l.len());
            let (x, y) = extent(l);
            assert!(x > 0.3 && y > 0.2 && x <= 1.1 && y <= 1.1, "{t:?} {x} {y}");
        }
    }

    #[test]
    fn block_tip_is_not_a_circle() {
        // Alguna esquina de la silueta queda más lejos que los ejes.
        let l = tip_outline(ProcTip::FlatBrush);
        let far = l.iter().flatten().fold(0.0f32, |m, p| m.max((p[0] * p[0] + p[1] * p[1]).sqrt()));
        assert!(far > 1.05, "{far}");
    }

    #[test]
    fn empty_image_has_no_outline() {
        assert!(trace(&TipImage { a: vec![0; TIP_N * TIP_N] }).is_empty());
    }
}
