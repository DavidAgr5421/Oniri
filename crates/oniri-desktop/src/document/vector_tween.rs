//! Interpolación vectorial (Point Tween + Shape Tween) y horneado "Intermedio a cel".
//!
//! * Si dos trazos comparten el mismo `id` y número de puntos (p. ej. tras duplicar un cel y
//!   editar sus puntos de control), se interpolan punto a punto directamente (*Point Tween*).
//! * Si difieren en número de puntos o cierre, ambos se remuestrean a longitud de arco uniforme
//!   (*Shape Tween*) y se interpolan posición, manejadores, ancho, opacidad, color y relleno.
//! * Los trazos exclusivos de un extremo aparecen/desaparecen suavemente con opacidad.

use super::motion::Ease;
use super::vector::{
    dist2, flatten_stroke, lerp2, recompute_smooth_handles, VectorDrawing, VectorPoint, VectorStroke,
};
use std::collections::{HashMap, HashSet};

#[inline]
fn lerp_f(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp_rgba(a: [u8; 4], b: [u8; 4], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    [
        lerp_f(a[0] as f32, b[0] as f32, t).round().clamp(0.0, 255.0) as u8,
        lerp_f(a[1] as f32, b[1] as f32, t).round().clamp(0.0, 255.0) as u8,
        lerp_f(a[2] as f32, b[2] as f32, t).round().clamp(0.0, 255.0) as u8,
        lerp_f(a[3] as f32, b[3] as f32, t).round().clamp(0.0, 255.0) as u8,
    ]
}

/// Remuestrea un trazo a `target_pts` puntos equidistantes por longitud de arco.
pub fn resample_stroke(stroke: &VectorStroke, target_pts: usize) -> VectorStroke {
    let target_pts = target_pts.max(2);
    if stroke.points.len() < 2 {
        let p = stroke
            .points
            .first()
            .cloned()
            .unwrap_or_else(|| VectorPoint::corner([0.0, 0.0], stroke.base_size));
        return VectorStroke {
            points: vec![p; target_pts],
            ..stroke.clone()
        };
    }
    let flat = flatten_stroke(stroke, 0.4);
    if flat.len() < 2 {
        return stroke.clone();
    }
    let mut cum = Vec::with_capacity(flat.len());
    let mut total = 0.0f32;
    cum.push(0.0);
    for w in flat.windows(2) {
        total += dist2(w[0].0, w[1].0);
        cum.push(total);
    }
    let mut pts = Vec::with_capacity(target_pts);
    let denom = if stroke.closed { target_pts as f32 } else { (target_pts - 1) as f32 };
    for i in 0..target_pts {
        let s = if total <= 1e-5 { 0.0 } else { total * (i as f32 / denom) };
        let mut idx = 0usize;
        while idx + 1 < cum.len() && cum[idx + 1] < s {
            idx += 1;
        }
        let (pos, w, op) = if idx + 1 >= flat.len() {
            flat[flat.len() - 1]
        } else {
            let seg_len = (cum[idx + 1] - cum[idx]).max(1e-6);
            let u = ((s - cum[idx]) / seg_len).clamp(0.0, 1.0);
            let a = flat[idx];
            let b = flat[idx + 1];
            (lerp2(a.0, b.0, u), lerp_f(a.1, b.1, u), lerp_f(a.2, b.2, u))
        };
        pts.push(VectorPoint::smooth(pos, pos, pos, w).with_opacity(op));
    }
    recompute_smooth_handles(&mut pts, stroke.closed);
    VectorStroke {
        id: stroke.id,
        points: pts,
        closed: stroke.closed,
        color: stroke.color,
        preset: stroke.preset,
        base_size: stroke.base_size,
        params: stroke.params.clone(),
        fill: stroke.fill,
        bone_weights: Vec::new(),
    }
}

trait PointOpacityExt {
    fn with_opacity(self, op: f32) -> Self;
}

impl PointOpacityExt for VectorPoint {
    fn with_opacity(mut self, op: f32) -> Self {
        self.opacity = op.clamp(0.0, 1.0);
        self
    }
}

/// Interpola dos trazos en `t` (puede superar `0..=1` en curvas `BackOut`/`ElasticOut`).
pub fn interpolate_stroke(a: &VectorStroke, b: &VectorStroke, t: f32) -> VectorStroke {
    let same_topology = a.points.len() == b.points.len() && a.closed == b.closed;
    let (sa, sb) = if same_topology {
        (a.clone(), b.clone())
    } else {
        let n = a.points.len().max(b.points.len()).max(2);
        (resample_stroke(a, n), resample_stroke(b, n))
    };

    let points: Vec<VectorPoint> = sa
        .points
        .iter()
        .zip(sb.points.iter())
        .map(|(pa, pb)| VectorPoint {
            pos: lerp2(pa.pos, pb.pos, t),
            handle_in: lerp2(pa.handle_in, pb.handle_in, t),
            handle_out: lerp2(pa.handle_out, pb.handle_out, t),
            width: lerp_f(pa.width, pb.width, t).clamp(0.5, 400.0),
            opacity: lerp_f(pa.opacity, pb.opacity, t).clamp(0.0, 1.0),
            corner: if t < 0.5 { pa.corner } else { pb.corner },
        })
        .collect();

    let fill = match (a.fill, b.fill) {
        (Some(fa), Some(fb)) => Some(lerp_rgba(fa, fb, t)),
        (Some(fa), None) => Some(lerp_rgba(fa, [fa[0], fa[1], fa[2], 0], t)),
        (None, Some(fb)) => Some(lerp_rgba([fb[0], fb[1], fb[2], 0], fb, t)),
        (None, None) => None,
    };

    VectorStroke {
        id: a.id,
        points,
        closed: if t < 0.5 { a.closed } else { b.closed },
        color: lerp_rgba(a.color, b.color, t),
        preset: if t < 0.5 { a.preset } else { b.preset },
        base_size: lerp_f(a.base_size, b.base_size, t).clamp(0.5, 400.0),
        params: if t < 0.5 { a.params.clone() } else { b.params.clone() },
        fill,
        bone_weights: Vec::new(),
    }
}

/// Interpola dos dibujos vectoriales: primero empareja por `stroke.id`, luego por índice/proximidad.
pub fn interpolate_drawings(a: &VectorDrawing, b: &VectorDrawing, t: f32) -> VectorDrawing {
    let mut out = VectorDrawing::default();
    let b_by_id: HashMap<u64, usize> = b.strokes.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
    let mut matched_a = HashSet::new();
    let mut matched_b = HashSet::new();

    // 1. Emparejamiento exacto por ID (Point Tween tras duplicar cel).
    for (ai, sa) in a.strokes.iter().enumerate() {
        if let Some(&bi) = b_by_id.get(&sa.id) {
            matched_a.insert(ai);
            matched_b.insert(bi);
            out.push_stroke(interpolate_stroke(sa, &b.strokes[bi], t));
        }
    }

    // 2. Emparejamiento por proximidad de centroide entre los trazos restantes (Shape Tween).
    let rem_a: Vec<usize> = (0..a.strokes.len()).filter(|i| !matched_a.contains(i)).collect();
    let mut rem_b: Vec<usize> = (0..b.strokes.len()).filter(|i| !matched_b.contains(i)).collect();
    for ai in rem_a {
        if rem_b.is_empty() {
            let mut fade = a.strokes[ai].clone();
            let k = (1.0 - t).clamp(0.0, 1.0);
            fade.color[3] = (fade.color[3] as f32 * k).round() as u8;
            if let Some(f) = fade.fill.as_mut() {
                f[3] = (f[3] as f32 * k).round() as u8;
            }
            if fade.color[3] > 0 || fade.fill.is_some_and(|f| f[3] > 0) {
                out.push_stroke(fade);
            }
            continue;
        }
        let ca = a.strokes[ai].centroid();
        let (pos_in_rem, &bi) = rem_b
            .iter()
            .enumerate()
            .min_by(|(_, i1), (_, i2)| {
                let d1 = dist2(ca, b.strokes[**i1].centroid());
                let d2 = dist2(ca, b.strokes[**i2].centroid());
                d1.total_cmp(&d2)
            })
            .unwrap();
        rem_b.remove(pos_in_rem);
        out.push_stroke(interpolate_stroke(&a.strokes[ai], &b.strokes[bi], t));
    }

    // 3. Trazos solo presentes en `b`: entran suavemente.
    for bi in rem_b {
        let mut fade = b.strokes[bi].clone();
        let k = t.clamp(0.0, 1.0);
        fade.color[3] = (fade.color[3] as f32 * k).round() as u8;
        if let Some(f) = fade.fill.as_mut() {
            f[3] = (f[3] as f32 * k).round() as u8;
        }
        if fade.color[3] > 0 || fade.fill.is_some_and(|f| f[3] > 0) {
            out.push_stroke(fade);
        }
    }

    out.next_id = a.next_id.max(b.next_id).max(out.next_id);
    out.touch();
    out
}

/// Evalúa si el tramo `(start_frame..next_frame)` en `tweens` está activo en `frame`.
pub fn eval_tween_progress(tweens: &std::collections::BTreeMap<i32, Ease>, start_frame: i32, next_frame: i32, frame: i32) -> Option<f32> {
    if frame <= start_frame || frame >= next_frame {
        return None;
    }
    let ease = tweens.get(&start_frame)?;
    let linear = (frame - start_frame) as f32 / (next_frame - start_frame) as f32;
    Some(ease.apply(linear))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::BrushPreset;
    use crate::document::vector::fit_polyline_to_stroke;

    #[test]
    fn point_tween_matches_by_id_and_interpolates() {
        let mut a = VectorDrawing::default();
        let mut b = VectorDrawing::default();
        let s1 = fit_polyline_to_stroke(&[([0.0, 0.0], 0.5), ([100.0, 0.0], 0.5)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 4.0, None).unwrap();
        let mut s2 = s1.clone();
        for p in &mut s2.points {
            p.pos[1] += 40.0;
            p.handle_in[1] += 40.0;
            p.handle_out[1] += 40.0;
        }
        s2.color = [255, 0, 0, 255];
        a.push_stroke(s1);
        b.push_stroke(s2);
        let mid = interpolate_drawings(&a, &b, 0.5);
        assert_eq!(mid.strokes.len(), 1);
        assert!((mid.strokes[0].points[0].pos[1] - 20.0).abs() < 0.01);
        assert!((mid.strokes[0].color[0] as f32 - 128.0).abs() <= 1.0);
    }

    #[test]
    fn shape_tween_resamples_different_point_counts() {
        let a = fit_polyline_to_stroke(&[([0.0, 0.0], 1.0), ([100.0, 0.0], 1.0)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 6.0, None).unwrap();
        let b = fit_polyline_to_stroke(
            &[([0.0, 20.0], 0.5), ([30.0, 60.0], 1.0), ([70.0, -20.0], 1.0), ([100.0, 20.0], 0.5)],
            0.5,
            [0, 0, 255, 255],
            BrushPreset::GPen,
            6.0,
            None,
        )
        .unwrap();
        assert_ne!(a.points.len(), b.points.len());
        let mid = interpolate_stroke(&a, &b, 0.5);
        assert_eq!(mid.points.len(), a.points.len().max(b.points.len()));
    }
}
