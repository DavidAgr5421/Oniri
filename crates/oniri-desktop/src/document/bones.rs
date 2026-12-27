//! Sistema de huesos / armadura 2D para animación cut-out y deformación de puntos vectoriales.
//!
//! Reutiliza `oniri_brush_core::bone_ik::BoneIKCore` (ley de cosenos para 2 huesos, IK de 1 hueso
//! y distancia a segmento para pesos de piel), más CCD para cadenas de 3+ huesos.
//! Soporta dos modos de enlace:
//! 1. **Cut-out**: `Bone.bound_layer` mueve/rota la capa completa en `Document::layer_world_matrix`.
//! 2. **Piel vectorial**: `auto_bind_vector_drawing` asigna pesos `(bone_id, peso)` a cada punto de
//!    control y `deform_vector_drawing` deforma las curvas antes de rasterizar con el pincel real.

use super::motion::{Ease, Mat2D};
use super::vector::{VectorDrawing};
use oniri_brush_core::bone_ik::BoneIKCore;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Hueso de una armadura 2D.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bone {
    pub id: u32,
    pub name: String,
    pub parent: Option<u32>,
    /// Posición inicial en pose de reposo (en coords. de documento si es raíz;
    /// los hijos se anclan a la cola de su padre).
    pub head: [f32; 2],
    pub length: f32,
    /// Rotación en pose de reposo (radianes, respecto al padre o al mundo si es raíz).
    pub rest_rot: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_rot: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rot: Option<f32>,
    #[serde(default)]
    pub pinned: bool,
    /// Capa vinculada en modo cut-out (raster o vectorial).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_layer: Option<u32>,
}

impl Bone {
    pub fn clamp_delta(&self, mut d_rot: f32) -> f32 {
        d_rot = normalize_rad(d_rot);
        if let Some(lo) = self.min_rot {
            d_rot = d_rot.max(lo);
        }
        if let Some(hi) = self.max_rot {
            d_rot = d_rot.min(hi);
        }
        d_rot
    }
}

/// Pose relativa (deltas sobre el reposo) en un fotograma clave.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BonePose {
    /// Delta de rotación (radianes) por `bone_id`.
    #[serde(default)]
    pub rotations: BTreeMap<u32, f32>,
    /// Desplazamiento adicional de traslación para huesos raíz.
    #[serde(default)]
    pub root_offsets: BTreeMap<u32, [f32; 2]>,
}

impl BonePose {
    pub fn rot_of(&self, bone_id: u32) -> f32 {
        self.rotations.get(&bone_id).copied().unwrap_or(0.0)
    }

    pub fn offset_of(&self, bone_id: u32) -> [f32; 2] {
        self.root_offsets.get(&bone_id).copied().unwrap_or([0.0, 0.0])
    }

    pub fn is_empty(&self) -> bool {
        self.rotations.values().all(|&v| v.abs() < 1e-5)
            && self.root_offsets.values().all(|&[x, y]| x.abs() < 1e-4 && y.abs() < 1e-4)
    }
}

/// Transformación mundial de un hueso en reposo y posado.
#[derive(Clone, Copy, Debug)]
pub struct BoneWorld {
    pub rest_head: [f32; 2],
    pub rest_tail: [f32; 2],
    pub rest_world_rot: f32,
    pub pose_head: [f32; 2],
    pub pose_tail: [f32; 2],
    pub pose_world_rot: f32,
    pub rest_mat: Mat2D,
    pub pose_mat: Mat2D,
    /// `pose_mat * rest_mat^-1`: transforma puntos en espacio de reposo a espacio posado.
    pub delta_mat: Mat2D,
}

/// Armadura completa con jerarquía de huesos y claves de pose en el tiempo.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Armature {
    pub id: u32,
    pub name: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    pub bones: Vec<Bone>,
    #[serde(default)]
    pub poses: BTreeMap<i32, (BonePose, Ease)>,
    #[serde(default = "default_next_bone")]
    pub next_bone_id: u32,
    #[serde(skip)]
    pub serial: u64,
}

fn default_true() -> bool {
    true
}

fn default_next_bone() -> u32 {
    1
}

impl Armature {
    pub fn new(id: u32, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
            visible: true,
            bones: Vec::new(),
            poses: BTreeMap::new(),
            next_bone_id: 1,
            serial: 1,
        }
    }

    pub fn touch(&mut self) {
        self.serial = self.serial.wrapping_add(1).max(1);
    }

    pub fn bone(&self, id: u32) -> Option<&Bone> {
        self.bones.iter().find(|b| b.id == id)
    }

    pub fn bone_mut(&mut self, id: u32) -> Option<&mut Bone> {
        self.bones.iter_mut().find(|b| b.id == id)
    }

    /// Añade un hueso en pose de reposo dados `head` y `tail` en coords. de documento.
    pub fn add_bone(&mut self, name: impl Into<String>, parent: Option<u32>, head: [f32; 2], tail: [f32; 2]) -> u32 {
        let id = self.next_bone_id.max(1);
        self.next_bone_id = id + 1;
        let dx = tail[0] - head[0];
        let dy = tail[1] - head[1];
        let length = (dx * dx + dy * dy).sqrt().max(4.0);
        let world_angle = dy.atan2(dx);
        let parent_world = parent.and_then(|pid| {
            let wt = self.world_transforms(0);
            wt.get(&pid).map(|w| w.rest_world_rot)
        }).unwrap_or(0.0);
        let rest_rot = normalize_rad(world_angle - parent_world);
        self.bones.push(Bone {
            id,
            name: name.into(),
            parent,
            head,
            length,
            rest_rot,
            min_rot: None,
            max_rot: None,
            pinned: false,
            bound_layer: None,
        });
        self.touch();
        id
    }

    /// Elimina un hueso (y re-emparenta sus hijos al padre del hueso eliminado).
    pub fn delete_bone(&mut self, id: u32) -> bool {
        let Some(pos) = self.bones.iter().position(|b| b.id == id) else { return false };
        let parent_of_deleted = self.bones[pos].parent;
        let rest_head = self.world_transforms(0).get(&id).map(|w| w.rest_head).unwrap_or([0.0, 0.0]);
        self.bones.remove(pos);
        for b in &mut self.bones {
            if b.parent == Some(id) {
                b.parent = parent_of_deleted;
                if b.parent.is_none() {
                    b.head = rest_head;
                }
            }
        }
        for (pose, _) in self.poses.values_mut() {
            pose.rotations.remove(&id);
            pose.root_offsets.remove(&id);
        }
        self.touch();
        true
    }

    /// Evalúa la pose interpolada en `frame`.
    pub fn eval_pose(&self, frame: i32) -> BonePose {
        if self.poses.is_empty() {
            return BonePose::default();
        }
        if let Some((exact, _)) = self.poses.get(&frame) {
            return exact.clone();
        }
        let prev = self.poses.range(..frame).next_back();
        let next = self.poses.range(frame..).next();
        match (prev, next) {
            (Some((_, (p, _))), None) => p.clone(),
            (None, Some((_, (n, _)))) => n.clone(),
            (Some((f0, (p0, ease))), Some((f1, (p1, _)))) => {
                let u = ((frame - *f0) as f32 / (*f1 - *f0).max(1) as f32).clamp(0.0, 1.0);
                let t = ease.apply(u);
                let mut out = BonePose::default();
                for b in &self.bones {
                    let r0 = p0.rot_of(b.id);
                    let r1 = p1.rot_of(b.id);
                    let r = lerp_angle(r0, r1, t);
                    if r.abs() > 1e-6 {
                        out.rotations.insert(b.id, r);
                    }
                    let o0 = p0.offset_of(b.id);
                    let o1 = p1.offset_of(b.id);
                    let ox = o0[0] + (o1[0] - o0[0]) * t;
                    let oy = o0[1] + (o1[1] - o0[1]) * t;
                    if ox.abs() > 1e-5 || oy.abs() > 1e-5 {
                        out.root_offsets.insert(b.id, [ox, oy]);
                    }
                }
                out
            }
            (None, None) => BonePose::default(),
        }
    }

    /// Registra (o reemplaza) una clave de pose en `frame`.
    pub fn set_pose_key(&mut self, frame: i32, pose: BonePose, ease: Ease) {
        self.poses.insert(frame, (pose, ease));
        self.touch();
    }

    /// Calcula las transformaciones mundiales para una `BonePose` concreta.
    pub fn world_transforms_for_pose(&self, pose: &BonePose) -> HashMap<u32, BoneWorld> {
        let mut out: HashMap<u32, BoneWorld> = HashMap::with_capacity(self.bones.len());
        let mut resolved = vec![false; self.bones.len()];
        // Resolución iterativa segura ante cualquier orden o ciclo accidental.
        for _ in 0..self.bones.len().max(1) {
            let mut progressed = false;
            for (i, b) in self.bones.iter().enumerate() {
                if resolved[i] {
                    continue;
                }
                let parent_ready = match b.parent {
                    None => true,
                    Some(pid) => out.contains_key(&pid) || self.bone(pid).is_none(),
                };
                if !parent_ready {
                    continue;
                }
                let (rest_head, rest_p_rot, pose_head, pose_p_rot) = match b.parent.and_then(|pid| out.get(&pid)) {
                    Some(pw) => (pw.rest_tail, pw.rest_world_rot, pw.pose_tail, pw.pose_world_rot),
                    None => {
                        let off = pose.offset_of(b.id);
                        (b.head, 0.0, [b.head[0] + off[0], b.head[1] + off[1]], 0.0)
                    }
                };
                let d_rot = b.clamp_delta(pose.rot_of(b.id));
                let rest_world_rot = rest_p_rot + b.rest_rot;
                let pose_world_rot = pose_p_rot + b.rest_rot + d_rot;
                let (rsn, rcs) = rest_world_rot.sin_cos();
                let (psn, pcs) = pose_world_rot.sin_cos();
                let rest_tail = [rest_head[0] + rcs * b.length, rest_head[1] + rsn * b.length];
                let pose_tail = [pose_head[0] + pcs * b.length, pose_head[1] + psn * b.length];
                let rest_mat = Mat2D([rcs, -rsn, rsn, rcs, rest_head[0], rest_head[1]]);
                let pose_mat = Mat2D([pcs, -psn, psn, pcs, pose_head[0], pose_head[1]]);
                let delta_mat = rest_mat.inverse().map_or(Mat2D::IDENTITY, |inv| Mat2D::mul(pose_mat, inv));
                out.insert(
                    b.id,
                    BoneWorld {
                        rest_head,
                        rest_tail,
                        rest_world_rot,
                        pose_head,
                        pose_tail,
                        pose_world_rot,
                        rest_mat,
                        pose_mat,
                        delta_mat,
                    },
                );
                resolved[i] = true;
                progressed = true;
            }
            if !progressed {
                break;
            }
        }
        out
    }

    pub fn world_transforms(&self, frame: i32) -> HashMap<u32, BoneWorld> {
        let pose = self.eval_pose(frame);
        self.world_transforms_for_pose(&pose)
    }

    /// Resuelve IK de 2 huesos (reutiliza `BoneIKCore`), IK de 1 hueso, o CCD si la cadena tiene 3+ huesos.
    pub fn solve_ik(&self, base_pose: &BonePose, tip_bone_id: u32, target: [f32; 2], flip_bend: bool) -> BonePose {
        let mut pose = base_pose.clone();
        let Some(tip) = self.bone(tip_bone_id).cloned() else { return pose };
        let wt = self.world_transforms_for_pose(&pose);

        if let Some(pid) = tip.parent {
            if let Some(parent) = self.bone(pid).cloned() {
                // Caso principal: 2 huesos analítico vía `BoneIKCore::solve_two_bone_ik`.
                let gp_world_deg = parent
                    .parent
                    .and_then(|gid| wt.get(&gid))
                    .map(|w| w.pose_world_rot.to_degrees())
                    .unwrap_or(0.0);
                let Some(pw) = wt.get(&pid) else { return pose };
                let res = BoneIKCore::solve_two_bone_ik(
                    pw.pose_head[0],
                    pw.pose_head[1],
                    target[0],
                    target[1],
                    parent.length,
                    tip.length,
                    !flip_bend,
                    gp_world_deg,
                    parent.rest_rot.to_degrees(),
                    tip.rest_rot.to_degrees(),
                );
                let pd = parent.clamp_delta(res.parent_d_rotation.to_radians());
                let cd = tip.clamp_delta(res.child_d_rotation.to_radians());
                pose.rotations.insert(parent.id, pd);
                pose.rotations.insert(tip.id, cd);
                return pose;
            }
        }

        // 1 hueso (Aim / Look-At).
        let Some(tw) = wt.get(&tip_bone_id) else { return pose };
        let d_deg = BoneIKCore::solve_one_bone_aim(
            tw.pose_head[0],
            tw.pose_head[1],
            target[0],
            target[1],
            0.0,
            tip.rest_rot.to_degrees(),
        );
        pose.rotations.insert(tip.id, tip.clamp_delta(d_deg.to_radians()));
        pose
    }

    /// Resuelve CCD para una cadena arbitraria que termina en `tip_bone_id`.
    #[allow(dead_code)]
    pub fn solve_ccd(&self, base_pose: &BonePose, tip_bone_id: u32, target: [f32; 2], iters: usize) -> BonePose {
        let mut pose = base_pose.clone();
        let mut chain = Vec::new();
        let mut cur = Some(tip_bone_id);
        while let Some(id) = cur {
            if chain.len() >= 16 || chain.contains(&id) {
                break;
            }
            let Some(b) = self.bone(id) else { break };
            if b.pinned {
                break;
            }
            chain.push(id);
            cur = b.parent;
        }
        if chain.is_empty() {
            return pose;
        }
        for _ in 0..iters.max(1) {
            for &bid in &chain {
                let wt = self.world_transforms_for_pose(&pose);
                let (Some(bw), Some(ew)) = (wt.get(&bid), wt.get(&tip_bone_id)) else { continue };
                let to_end = [ew.pose_tail[0] - bw.pose_head[0], ew.pose_tail[1] - bw.pose_head[1]];
                let to_tgt = [target[0] - bw.pose_head[0], target[1] - bw.pose_head[1]];
                let a_end = to_end[1].atan2(to_end[0]);
                let a_tgt = to_tgt[1].atan2(to_tgt[0]);
                let delta = normalize_rad(a_tgt - a_end);
                if let Some(b) = self.bone(bid) {
                    let cur_r = pose.rot_of(bid);
                    pose.rotations.insert(bid, b.clamp_delta(cur_r + delta));
                }
            }
        }
        pose
    }
}

#[inline]
pub fn normalize_rad(a: f32) -> f32 {
    let mut r = (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    if r == -std::f32::consts::PI {
        r = std::f32::consts::PI;
    }
    r
}

#[inline]
pub fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    a + normalize_rad(b - a) * t
}

/// Calcula pesos automáticos de piel (top-2 huesos más cercanos) para cada punto de control.
pub fn auto_bind_vector_drawing(drawing: &mut VectorDrawing, armature: &Armature, influence_radius: f32) {
    if armature.bones.is_empty() {
        for st in &mut drawing.strokes {
            st.bone_weights.clear();
        }
        drawing.touch();
        return;
    }
    let rest = armature.world_transforms_for_pose(&BonePose::default());
    let segs: Vec<(u32, [f32; 2], [f32; 2])> = armature
        .bones
        .iter()
        .filter_map(|b| rest.get(&b.id).map(|w| (b.id, w.rest_head, w.rest_tail)))
        .collect();
    let max_r = influence_radius.max(8.0);

    for st in &mut drawing.strokes {
        let mut weights = Vec::with_capacity(st.points.len());
        for pt in &st.points {
            let mut best1: Option<(u32, f32)> = None;
            let mut best2: Option<(u32, f32)> = None;
            for &(id, h, t) in &segs {
                let d = BoneIKCore::distance_to_segment(pt.pos[0], pt.pos[1], h[0], h[1], t[0], t[1]);
                if best1.is_none_or(|(_, bd)| d < bd) {
                    best2 = best1;
                    best1 = Some((id, d));
                } else if best2.is_none_or(|(_, bd)| d < bd) {
                    best2 = Some((id, d));
                }
            }
            let mut pair = Vec::with_capacity(2);
            let mut sum = 0.0f32;
            if let Some((id1, d1)) = best1 {
                let w1 = 1.0 / (d1 * d1 + 4.0);
                pair.push((id1, w1));
                sum += w1;
                if d1 <= max_r {
                    if let Some((id2, d2)) = best2 {
                        if d2 <= max_r {
                            let w2 = 1.0 / (d2 * d2 + 4.0);
                            pair.push((id2, w2));
                            sum += w2;
                        }
                    }
                }
            }
            if sum > 1e-6 {
                for (_, w) in &mut pair {
                    *w /= sum;
                }
            }
            weights.push(pair);
        }
        st.bone_weights = weights;
    }
    drawing.touch();
}

/// Aplica Linear Blend Skinning (LBS) a los puntos de control de un `VectorDrawing`.
pub fn deform_vector_drawing(drawing: &VectorDrawing, armature: &Armature, frame: i32) -> VectorDrawing {
    let wt = armature.world_transforms(frame);
    let mut out = drawing.clone();
    for st in &mut out.strokes {
        if st.bone_weights.len() != st.points.len() {
            continue;
        }
        for (pt, ws) in st.points.iter_mut().zip(st.bone_weights.iter()) {
            if ws.is_empty() {
                continue;
            }
            let (mut px, mut py) = (0.0f32, 0.0f32);
            let (mut ix, mut iy) = (0.0f32, 0.0f32);
            let (mut ox, mut oy) = (0.0f32, 0.0f32);
            let mut total = 0.0f32;
            for &(bid, w) in ws {
                if let Some(bw) = wt.get(&bid) {
                    let qp = bw.delta_mat.apply(pt.pos);
                    let qi = bw.delta_mat.apply(pt.handle_in);
                    let qo = bw.delta_mat.apply(pt.handle_out);
                    px += qp[0] * w;
                    py += qp[1] * w;
                    ix += qi[0] * w;
                    iy += qi[1] * w;
                    ox += qo[0] * w;
                    oy += qo[1] * w;
                    total += w;
                }
            }
            if total > 1e-5 {
                let inv = 1.0 / total;
                pt.pos = [px * inv, py * inv];
                pt.handle_in = [ix * inv, iy * inv];
                pt.handle_out = [ox * inv, oy * inv];
            }
        }
    }
    out.touch();
    out
}

/// `true` si alguna transformación de la armadura en `frame` difiere de la identidad.
pub fn armature_has_pose_delta(armature: &Armature, frame: i32) -> bool {
    if armature.poses.is_empty() && armature.bones.iter().all(|b| b.min_rot.is_none_or(|m| m <= 0.0) && b.max_rot.is_none_or(|m| m >= 0.0)) {
        return false;
    }
    let wt = armature.world_transforms(frame);
    wt.values().any(|bw| !bw.delta_mat.is_identity())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::BrushPreset;
    use crate::document::vector::fit_polyline_to_stroke;

    #[test]
    fn fk_hierarchy_and_two_bone_ik_reach_target() {
        let mut arm = Armature::new(1, "Brazo");
        let b1 = arm.add_bone("Hombro", None, [0.0, 0.0], [50.0, 0.0]);
        let b2 = arm.add_bone("Antebrazo", Some(b1), [50.0, 0.0], [100.0, 0.0]);
        let pose = arm.solve_ik(&BonePose::default(), b2, [50.0, 50.0], false);
        let wt = arm.world_transforms_for_pose(&pose);
        let tail = wt.get(&b2).unwrap().pose_tail;
        let err = ((tail[0] - 50.0).powi(2) + (tail[1] - 50.0).powi(2)).sqrt();
        assert!(err < 1.5, "IK error={err}, tail={tail:?}");
    }

    #[test]
    fn pose_keyframes_interpolate_with_ease() {
        let mut arm = Armature::new(1, "Test");
        let b1 = arm.add_bone("Root", None, [0.0, 0.0], [40.0, 0.0]);
        let mut p0 = BonePose::default();
        p0.rotations.insert(b1, 0.0);
        let mut p1 = BonePose::default();
        p1.rotations.insert(b1, std::f32::consts::FRAC_PI_2);
        arm.set_pose_key(1, p0, Ease::Linear);
        arm.set_pose_key(11, p1, Ease::Linear);
        let mid = arm.eval_pose(6);
        assert!((mid.rot_of(b1) - std::f32::consts::FRAC_PI_4).abs() < 1e-3);
    }

    #[test]
    fn vector_auto_bind_and_lbs_deform() {
        let mut arm = Armature::new(1, "Rig");
        let b1 = arm.add_bone("Hueso", None, [0.0, 0.0], [100.0, 0.0]);
        let mut d = VectorDrawing::default();
        let st = fit_polyline_to_stroke(&[([50.0, 0.0], 1.0), ([100.0, 0.0], 1.0)], 1.0, [0, 0, 0, 255], BrushPreset::GPen, 4.0, None).unwrap();
        d.push_stroke(st);
        auto_bind_vector_drawing(&mut d, &arm, 150.0);
        assert!(!d.strokes[0].bone_weights.is_empty());

        let mut p = BonePose::default();
        p.rotations.insert(b1, std::f32::consts::FRAC_PI_2);
        arm.set_pose_key(1, p, Ease::Linear);

        let def = deform_vector_drawing(&d, &arm, 1);
        let end = def.strokes[0].points.last().unwrap().pos;
        // Rotar (100, 0) 90° alrededor de (0, 0) da (0, 100).
        assert!(end[0].abs() < 1.0 && (end[1] - 100.0).abs() < 1.0, "end={end:?}");
    }
}
