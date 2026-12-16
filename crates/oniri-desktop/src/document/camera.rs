//! Pista de cámara 2D (fase 6a): posición, zoom, giro y ancla por frame.
//!
//! * `frame_matrix` coloca el rectángulo de la cámara en coordenadas del documento (zoom `2.0`
//!   hace el marco de la cámara la mitad de grande).
//! * `view_matrix` es la inversa exacta de `frame_matrix` y transforma el mundo al visor de
//!   cámara cuando `preview` está activo (en lienzo) o `apply_on_export` (al exportar).

use super::motion::{self, eval, sanitize, Ease, Mat2D, MotionKey, MotionMap, MotionState, MAX_MOTION_KEYS};
use super::{Document, HistoryEntry, Rect, MAX_FRAME, MIN_START_FRAME};
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera2D {
    pub enabled: bool,
    /// Vista previa "Ver a través de la cámara": solo estado de trabajo (no se guarda ni ensucia).
    #[serde(skip)]
    pub preview: bool,
    /// Aplicar cámara 2D al exportar PNG / secuencia / GIF.
    #[serde(default = "default_true")]
    pub apply_on_export: bool,
    pub motion: MotionMap,
}

impl Default for Camera2D {
    fn default() -> Self {
        Self { enabled: false, preview: false, apply_on_export: true, motion: MotionMap::new() }
    }
}

impl Camera2D {
    pub fn is_empty(&self) -> bool {
        !self.enabled && self.motion.is_empty()
    }

    pub fn sanitize(&mut self) {
        sanitize(&mut self.motion);
    }

    /// Estado de la cámara en `frame`. Sin claves, centrado en `[w/2, h/2]` con zoom `1.0`.
    pub fn state_at(&self, w: u32, h: u32, frame: i32) -> MotionState {
        if self.motion.is_empty() {
            MotionState { anchor: [w as f32 * 0.5, h as f32 * 0.5], ..MotionState::IDENTITY }
        } else {
            eval(&self.motion, frame)
        }
    }

    /// Matriz del rectángulo de cámara en coordenadas de documento (zoom = 2.0 → cuadro 0.5×).
    pub fn frame_matrix(&self, w: u32, h: u32, frame: i32) -> Mat2D {
        let s = self.state_at(w, h, frame);
        let inv_sx = 1.0 / s.scale[0].abs().max(0.05);
        let inv_sy = 1.0 / s.scale[1].abs().max(0.05);
        Mat2D::from_motion(MotionState { pos: s.pos, scale: [inv_sx, inv_sy], rot: s.rot, anchor: s.anchor, opacity: 1.0 })
    }

    /// Transformación del documento hacia el marco de la cámara (inversa de `frame_matrix`).
    pub fn view_matrix(&self, w: u32, h: u32, frame: i32) -> Mat2D {
        self.frame_matrix(w, h, frame).inverse().unwrap_or(Mat2D::IDENTITY)
    }

    /// 4 esquinas del marco de cámara en coordenadas de documento (TL, TR, BR, BL).
    pub fn frame_corners(&self, w: u32, h: u32, output_frame: Option<Rect>, frame: i32) -> [[f32; 2]; 4] {
        let r = output_frame.unwrap_or([0, 0, w, h]);
        let m = self.frame_matrix(w, h, frame);
        [
            m.apply([r[0] as f32, r[1] as f32]),
            m.apply([r[2] as f32, r[1] as f32]),
            m.apply([r[2] as f32, r[3] as f32]),
            m.apply([r[0] as f32, r[3] as f32]),
        ]
    }
}

impl Document {
    fn camera_commit(&mut self, after: Camera2D) -> bool {
        let mut after = after;
        after.sanitize();
        after.preview = self.camera.preview;
        if self.camera == after {
            return false;
        }
        let before = std::mem::replace(&mut self.camera, after.clone());
        self.push_history(HistoryEntry::Camera { before: Box::new(before), after: Box::new(after) });
        self.mark_all_dirty();
        true
    }

    pub(super) fn camera_restore(&mut self, cam: &Camera2D) {
        let preview = self.camera.preview;
        self.camera = cam.clone();
        self.camera.preview = preview;
        self.mark_all_dirty();
    }

    pub fn camera_set_enabled(&mut self, enabled: bool) {
        self.camera_close();
        let mut next = self.camera.clone();
        next.enabled = enabled;
        self.camera_commit(next);
    }

    pub fn camera_set_preview(&mut self, preview: bool) {
        if self.camera.preview != preview {
            self.camera.preview = preview;
            self.mark_all_dirty();
        }
    }

    pub fn camera_set_export(&mut self, apply: bool) {
        self.camera_close();
        let mut next = self.camera.clone();
        next.apply_on_export = apply;
        self.camera_commit(next);
    }

    pub fn camera_add_key(&mut self, frame: i32) -> Result<bool, &'static str> {
        self.camera_close();
        if !(MIN_START_FRAME..=MAX_FRAME).contains(&frame) {
            return Err("Frame fuera de la línea de tiempo");
        }
        if self.camera.motion.contains_key(&frame) {
            return Ok(false);
        }
        if self.camera.motion.len() >= MAX_MOTION_KEYS {
            return Err("La cámara tiene demasiadas claves");
        }
        let mut next = self.camera.clone();
        next.enabled = true;
        let ease = next.motion.range(..frame).next_back().map_or(Ease::Linear, |(_, k)| k.ease);
        let state = next.state_at(self.width, self.height, frame);
        next.motion.insert(frame, state.key(ease));
        Ok(self.camera_commit(next))
    }

    /// Edita en vivo una clave de cámara; si no existe clave en `frame`, crea una primero dentro
    /// del mismo gesto para que todo el arrastre sea un único paso de deshacer.
    pub fn camera_edit_key(&mut self, frame: i32, edit: impl FnOnce(&mut MotionKey)) {
        if !(MIN_START_FRAME..=MAX_FRAME).contains(&frame) {
            return;
        }
        if self.camera_gesture.is_none() {
            self.camera_gesture = Some(self.camera.clone());
        }
        if !self.camera.motion.contains_key(&frame) {
            let ease = self.camera.motion.range(..frame).next_back().map_or(Ease::Linear, |(_, k)| k.ease);
            let state = self.camera.state_at(self.width, self.height, frame);
            self.camera.motion.insert(frame, state.key(ease));
        }
        self.camera.enabled = true;
        if let Some(old) = self.camera.motion.get(&frame).copied() {
            let mut new = old;
            edit(&mut new);
            let new = new.sanitized();
            if new != old {
                self.camera.motion.insert(frame, new);
                self.mark_all_dirty();
            }
        }
    }

    pub fn camera_close(&mut self) {
        let Some(before) = self.camera_gesture.take() else { return };
        let preview = self.camera.preview;
        let mut after = self.camera.clone();
        after.sanitize();
        self.camera = after.clone();
        self.camera.preview = preview;
        let mut b = before;
        b.preview = preview;
        if after != b {
            b.preview = false;
            after.preview = false;
            self.push_history(HistoryEntry::Camera { before: Box::new(b), after: Box::new(after) });
        }
    }

    pub fn camera_delete_key(&mut self, frame: i32) -> bool {
        self.camera_close();
        if !self.camera.motion.contains_key(&frame) {
            return false;
        }
        let mut next = self.camera.clone();
        next.motion.remove(&frame);
        self.camera_commit(next)
    }

    pub fn camera_set_ease(&mut self, frame: i32, ease: Ease) -> bool {
        self.camera_close();
        let Some(k) = self.camera.motion.get(&frame).copied() else { return false };
        let mut next = self.camera.clone();
        if let Some(nk) = next.motion.get_mut(&frame) {
            nk.ease = ease.sanitized();
            nk.over = super::EaseOver::default();
        }
        let _ = k;
        self.camera_commit(next)
    }

    pub fn camera_bytes(c: &Camera2D) -> usize {
        motion::bytes(&c.motion) + std::mem::size_of::<Camera2D>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Cel;
    use crate::tiles::TiledSurface;

    #[test]
    fn camera_zoom_doubles_center_and_roundtrips() {
        let mut d = Document::new(64, 64);
        d.onion.enabled = false;
        // Píxel negro en (32 + 4, 32) = (36, 32). Con zoom 2x centrado en (32, 32), pasa a (40, 32).
        let mut s = TiledSurface::new(64, 64);
        let t = s.tile_mut_or_create(0);
        let idx = (32 * 64 + 36) * 4;
        t[idx..idx + 4].copy_from_slice(&[0, 0, 0, 255]);
        d.layers[1].cels.insert(1, Cel::new("1".into(), s));
        d.layers[1].exposure.insert(1, Some(1));

        d.camera_add_key(1).unwrap();
        d.camera_edit_key(1, |k| k.scale = [2.0, 2.0]);
        d.camera_close();

        // Con preview = false, el lienzo muestra el mundo sin cámara.
        d.mark_all_dirty();
        d.composite_dirty();
        assert_eq!(d.composite[(32 * 64 + 36) * 4], 0);
        assert_eq!(d.composite[(32 * 64 + 40) * 4], 255);

        // Con preview = true, el píxel en (36, 32) se amplía 2x sobre (40..42, 32..34).
        d.camera_set_preview(true);
        d.composite_dirty();
        assert!(d.composite[(32 * 64 + 40) * 4] < 130, "esperado oscuro en (40,32), fue {:?}", &d.composite[(32 * 64 + 40) * 4..(32 * 64 + 40) * 4 + 4]);

        // Exportar con apply_on_export = true aplica cámara aunque preview = false.
        d.camera_set_preview(false);
        let clean = d.render_clean();
        assert!(clean[(32 * 64 + 40) * 4] < 130);
    }

    #[test]
    fn camera_undo_redo_and_preview_does_not_dirty() {
        let mut d = Document::new(64, 64);
        let s0 = d.edit_serial();
        d.camera_set_preview(true);
        assert_eq!(d.edit_serial(), s0);
        assert!(d.camera_add_key(1).unwrap());
        assert_ne!(d.edit_serial(), s0);
        assert!(d.undo());
        assert!(!d.camera.enabled && d.camera.motion.is_empty());
        assert!(d.redo());
        assert!(d.camera.enabled && d.camera.motion.contains_key(&1));
    }
}
