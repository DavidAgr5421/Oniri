//! Asistente de sombreado estilo Clip Studio Paint y separación de líneas de sombra.
//!
//! * `apply_shading_assist`: calcula un mapa de sombras direccional dentro de la silueta de la
//!   capa activa (opcionalmente usando capas de referencia como obstáculos de línea), genera una
//!   capa `"Sombra"` en modo `Multiplicar` recortada a la base y, si se solicita, extrae una capa
//!   `"Línea de sombra"` independiente sobre el borde interior de la sombra.
//! * `separate_shadow_lines`: separa píxeles de guía/contorno de sombra por similitud de color
//!   (p. ej. líneas rojas o azules de anime) hacia su propia capa y opcionalmente repara el color
//!   base rellenando los huecos con píxeles vecinos.

use super::{BlendMode, Cel, Document, HistoryEntry, Layer};
use crate::tiles::TiledSurface;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShadingStyle {
    /// Sombra dura estilo anime / cel shading.
    #[default]
    Cel,
    /// Sombra suave con degradado gradual.
    Smooth,
}

impl ShadingStyle {
    pub fn name(self) -> &'static str {
        match self {
            ShadingStyle::Cel => "Cel (dura)",
            ShadingStyle::Smooth => "Suave",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShadingConfig {
    /// Ángulo hacia la fuente de luz en grados (-135° = arriba-izquierda).
    pub light_angle_deg: f32,
    /// Profundidad / espesor del borde iluminado en píxeles.
    pub depth: f32,
    pub style: ShadingStyle,
    pub shadow_color: [u8; 3],
    pub shadow_opacity: f32,
    /// Usa capas marcadas como referencia para proyectar sombras desde las líneas.
    pub use_reference_lines: bool,
    /// Genera además una capa independiente con el contorno de la sombra.
    pub separate_shadow_line: bool,
    pub shadow_line_color: [u8; 3],
    pub shadow_line_width: u32,
}

impl Default for ShadingConfig {
    fn default() -> Self {
        Self {
            light_angle_deg: -135.0,
            depth: 28.0,
            style: ShadingStyle::Cel,
            shadow_color: [96, 86, 148],
            shadow_opacity: 0.45,
            use_reference_lines: true,
            separate_shadow_line: true,
            shadow_line_color: [120, 72, 138],
            shadow_line_width: 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShadowSeparateConfig {
    /// Color de la línea de sombra a extraer (ej. rojo/azul guía de anime).
    pub target_color: [u8; 3],
    /// Distancia euclídea máxima en RGB (5..=120).
    pub tolerance: f32,
    /// Rellena el hueco dejado en la capa base con el color plano vecino.
    pub heal_base_color: bool,
}

impl Default for ShadowSeparateConfig {
    fn default() -> Self {
        Self {
            target_color: [220, 40, 40],
            tolerance: 42.0,
            heal_base_color: true,
        }
    }
}

fn surface_to_rgba(surf: &TiledSurface, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for t in surf.allocated_indices() {
        let r = surf.tile_rect(t);
        if let Some(tile) = surf.tile(t) {
            let tw = (r[2] - r[0]) as usize;
            for y in r[1]..r[3] {
                let src = ((y - r[1]) as usize * crate::tiles::TILE as usize) * 4;
                let dst = (y as usize * w as usize + r[0] as usize) * 4;
                out[dst..dst + tw * 4].copy_from_slice(&tile[src..src + tw * 4]);
            }
        }
    }
    out
}

fn rgba_to_surface(rgba: &[u8], w: u32, h: u32) -> TiledSurface {
    TiledSurface::from_rgba(w, h, rgba, w, h)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-4)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn color_dist_rgb(a: [u8; 3], b: [u8; 3]) -> f32 {
    let dr = a[0] as f32 - b[0] as f32;
    let dg = a[1] as f32 - b[1] as f32;
    let db = a[2] as f32 - b[2] as f32;
    (dr * dr + dg * dg + db * db).sqrt()
}

/// Calcula la máscara de sombra (0..=255) para cada píxel dentro de `sil` usando un ray-march
/// direccional hacia `(light_angle_deg)`.
pub fn compute_shadow_mask(
    sil: &[bool],
    blockers: Option<&[bool]>,
    w: u32,
    h: u32,
    cfg: &ShadingConfig,
) -> Vec<u8> {
    let (wi, hi) = (w as i32, h as i32);
    let len = (w as usize) * (h as usize);
    let mut mask = vec![0u8; len];
    let rad = cfg.light_angle_deg.to_radians();
    let (lx, ly) = (rad.cos(), rad.sin());
    let depth = cfg.depth.clamp(1.0, 300.0);
    let max_steps = (depth * 1.5).ceil().min(220.0) as i32;

    for y in 0..hi {
        for x in 0..wi {
            let idx = (y * wi + x) as usize;
            if !sil[idx] {
                continue;
            }
            let mut hit_dist = (max_steps + 1) as f32;
            for s in 1..=max_steps {
                let nx = (x as f32 + lx * s as f32).round() as i32;
                let ny = (y as f32 + ly * s as f32).round() as i32;
                if nx < 0 || ny < 0 || nx >= wi || ny >= hi {
                    hit_dist = s as f32;
                    break;
                }
                let nidx = (ny * wi + nx) as usize;
                if !sil[nidx] {
                    hit_dist = s as f32;
                    break;
                }
                if let Some(blk) = blockers {
                    if blk[nidx] {
                        hit_dist = s as f32;
                        break;
                    }
                }
            }
            let cov = match cfg.style {
                ShadingStyle::Cel => smoothstep(depth - 0.75, depth + 0.75, hit_dist),
                ShadingStyle::Smooth => smoothstep(depth * 0.45, depth * 1.35, hit_dist),
            };
            mask[idx] = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    mask
}

/// Extrae el contorno interior entre la zona iluminada y la zona de sombra dentro de la silueta.
pub fn extract_shadow_contour(sil: &[bool], shadow: &[u8], w: u32, h: u32, line_width: u32) -> Vec<u8> {
    let (wi, hi) = (w as i32, h as i32);
    let r = line_width.clamp(1, 6) as i32;
    let r_sq = r * r;
    let mut out = vec![0u8; (w as usize) * (h as usize)];
    for y in 0..hi {
        for x in 0..wi {
            let idx = (y * wi + x) as usize;
            if !sil[idx] || shadow[idx] < 128 {
                continue;
            }
            let mut touches_lit = false;
            'scan: for dy in -r..=r {
                for dx in -r..=r {
                    if dx * dx + dy * dy > r_sq {
                        continue;
                    }
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 0 || nx >= wi || ny >= hi {
                        continue;
                    }
                    let nidx = (ny * wi + nx) as usize;
                    if sil[nidx] && shadow[nidx] < 128 {
                        touches_lit = true;
                        break 'scan;
                    }
                }
            }
            if touches_lit {
                out[idx] = 255;
            }
        }
    }
    out
}

/// Separa los píxeles cercanos a `target_color` en `line_out` y opcionalmente repara `base_rgba`.
pub fn separate_lines_rgba(
    base_rgba: &mut [u8],
    w: u32,
    h: u32,
    cfg: &ShadowSeparateConfig,
) -> (Vec<u8>, u32) {
    let len = (w as usize) * (h as usize);
    let mut line_out = vec![0u8; len * 4];
    let mut matched = vec![false; len];
    let tol = cfg.tolerance.clamp(1.0, 220.0);
    let mut count = 0u32;

    for i in 0..len {
        let p = i * 4;
        let a = base_rgba[p + 3];
        if a <= 20 {
            continue;
        }
        let d = color_dist_rgb([base_rgba[p], base_rgba[p + 1], base_rgba[p + 2]], cfg.target_color);
        if d <= tol {
            matched[i] = true;
            line_out[p..p + 4].copy_from_slice(&base_rgba[p..p + 4]);
            base_rgba[p..p + 4].fill(0);
            count += 1;
        }
    }

    if cfg.heal_base_color && count > 0 {
        let (wi, hi) = (w as i32, h as i32);
        let mut pending: Vec<usize> = matched.iter().enumerate().filter_map(|(i, &m)| m.then_some(i)).collect();
        let mut updates: Vec<(usize, [u8; 4])> = Vec::new();
        for _ in 0..6 {
            if pending.is_empty() {
                break;
            }
            updates.clear();
            let mut still = Vec::new();
            for i in pending {
                let x = (i as i32) % wi;
                let y = (i as i32) / wi;
                let mut sr = 0u32;
                let mut sg = 0u32;
                let mut sb = 0u32;
                let mut sa = 0u32;
                let mut n = 0u32;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let (nx, ny) = (x + dx, y + dy);
                        if nx < 0 || ny < 0 || nx >= wi || ny >= hi {
                            continue;
                        }
                        let ni = (ny * wi + nx) as usize * 4;
                        if base_rgba[ni + 3] > 20 {
                            sr += base_rgba[ni] as u32;
                            sg += base_rgba[ni + 1] as u32;
                            sb += base_rgba[ni + 2] as u32;
                            sa += base_rgba[ni + 3] as u32;
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    updates.push((i * 4, [(sr / n) as u8, (sg / n) as u8, (sb / n) as u8, (sa / n) as u8]));
                } else {
                    still.push(i);
                }
            }
            for &(p, px) in &updates {
                base_rgba[p..p + 4].copy_from_slice(&px);
            }
            pending = still;
        }
    }

    (line_out, count)
}

impl Document {
    fn active_surface_rgba(&self) -> Result<(Vec<u8>, bool, Option<u32>), &'static str> {
        let l = self.layers.get(self.active).ok_or("No hay capa activa")?;
        if l.folder || l.paper.is_some() {
            return Err("Selecciona una capa de dibujo o color");
        }
        let Some(surf) = l.surface(self.frame) else {
            return Err("La capa activa está vacía en este frame");
        };
        if surf.is_empty() {
            return Err("La capa activa está vacía en este frame");
        }
        let cel_id = if l.animated { l.cel_at(self.frame) } else { None };
        Ok((surface_to_rgba(surf, self.width, self.height), l.animated, cel_id))
    }

    fn make_result_layer(
        &mut self,
        name: &str,
        rgba: &[u8],
        animated: bool,
        blend: BlendMode,
        opacity: f32,
        clip_below: bool,
        parent: Option<u32>,
    ) -> Layer {
        let id = self.alloc_id();
        let mut layer = Layer::new(id, name, animated);
        layer.blend = blend;
        layer.opacity = opacity.clamp(0.0, 1.0);
        layer.clip_below = clip_below;
        layer.parent = parent;
        let surf = rgba_to_surface(rgba, self.width, self.height);
        if animated {
            let cid = layer.next_cel;
            layer.next_cel += 1;
            layer.cels.insert(cid, Cel::new("1".into(), surf));
            layer.exposure.insert(self.frame, Some(cid));
        } else {
            layer.static_surf = Some(surf);
        }
        layer
    }

    /// Ejecuta el asistente de sombreado estilo CSP sobre la capa activa.
    /// Devuelve `(índice_capa_sombra, opción_índice_capa_línea)`.
    pub fn apply_shading_assist(&mut self, cfg: &ShadingConfig) -> Result<(usize, Option<usize>), &'static str> {
        let (w, h) = (self.width, self.height);
        let base_idx = self.active;
        let parent = self.layers.get(base_idx).and_then(|l| l.parent);
        let (base_rgba, is_anim, _) = self.active_surface_rgba()?;
        let len = (w as usize) * (h as usize);
        let sil: Vec<bool> = (0..len).map(|i| base_rgba[i * 4 + 3] > 16).collect();
        if !sil.iter().any(|&b| b) {
            return Err("La capa activa está vacía en este frame");
        }

        let blockers = if cfg.use_reference_lines {
            let mut blk = vec![false; len];
            let mut any = false;
            for (i, l) in self.layers.iter().enumerate() {
                if i == base_idx || !l.visible || !l.reference {
                    continue;
                }
                if let Some(s) = l.surface(self.frame) {
                    let rgba = surface_to_rgba(s, w, h);
                    for p in 0..len {
                        if rgba[p * 4 + 3] > 80 {
                            blk[p] = true;
                            any = true;
                        }
                    }
                }
            }
            any.then_some(blk)
        } else {
            None
        };

        let shadow_mask = compute_shadow_mask(&sil, blockers.as_deref(), w, h, cfg);
        let mut shadow_rgba = vec![0u8; len * 4];
        for i in 0..len {
            let a = shadow_mask[i];
            if a > 0 {
                let p = i * 4;
                shadow_rgba[p] = cfg.shadow_color[0];
                shadow_rgba[p + 1] = cfg.shadow_color[1];
                shadow_rgba[p + 2] = cfg.shadow_color[2];
                shadow_rgba[p + 3] = a;
            }
        }

        let mut batch = Vec::new();
        let shadow_idx = base_idx + 1;
        let shadow_layer = self.make_result_layer(
            "Sombra",
            &shadow_rgba,
            is_anim,
            BlendMode::Multiply,
            cfg.shadow_opacity,
            true,
            parent,
        );
        self.layers.insert(shadow_idx, shadow_layer);
        batch.push(HistoryEntry::LayerAdded { index: shadow_idx, layer: None });

        let line_idx = if cfg.separate_shadow_line {
            let contour = extract_shadow_contour(&sil, &shadow_mask, w, h, cfg.shadow_line_width);
            let mut line_rgba = vec![0u8; len * 4];
            for i in 0..len {
                if contour[i] > 0 {
                    let p = i * 4;
                    line_rgba[p] = cfg.shadow_line_color[0];
                    line_rgba[p + 1] = cfg.shadow_line_color[1];
                    line_rgba[p + 2] = cfg.shadow_line_color[2];
                    line_rgba[p + 3] = contour[i];
                }
            }
            let li = shadow_idx + 1;
            let line_layer = self.make_result_layer(
                "Línea de sombra",
                &line_rgba,
                is_anim,
                BlendMode::Normal,
                1.0,
                true,
                parent,
            );
            self.layers.insert(li, line_layer);
            batch.push(HistoryEntry::LayerAdded { index: li, layer: None });
            self.active = li;
            Some(li)
        } else {
            self.active = shadow_idx;
            None
        };

        self.push_history(HistoryEntry::Batch(batch));
        self.mark_all_dirty();
        Ok((shadow_idx, line_idx))
    }

    /// Separa las líneas de guía/sombra de color `cfg.target_color` en una capa propia.
    pub fn separate_shadow_lines(&mut self, cfg: &ShadowSeparateConfig) -> Result<(usize, u32), &'static str> {
        let (w, h) = (self.width, self.height);
        let base_idx = self.active;
        if self.is_locked(base_idx) {
            return Err("La capa activa está bloqueada");
        }
        let parent = self.layers.get(base_idx).and_then(|l| l.parent);
        let base_id = self.layers[base_idx].id;
        let (mut base_rgba, is_anim, cel_id) = self.active_surface_rgba()?;
        let before_surf = rgba_to_surface(&base_rgba, w, h);

        let (line_rgba, count) = separate_lines_rgba(&mut base_rgba, w, h, cfg);
        if count == 0 {
            return Err("No se encontraron píxeles coincidentes con el color seleccionado");
        }

        let after_surf = rgba_to_surface(&base_rgba, w, h);
        let mut patches = Vec::new();
        let max = lz4_flex::block::get_maximum_output_size(crate::tiles::TILE_BYTES);
        let mut scratch = vec![0u8; max];
        for t in 0..before_surf.tile_count() {
            let b = before_surf.tile(t);
            let a = after_surf.tile(t);
            if b != a {
                patches.push(super::TilePatch::from_before(t, before_surf.clone_tile(t), &mut scratch));
            }
        }
        if let Some(s) = self.layers[base_idx].cel_surface_mut(cel_id, w, h) {
            *s = after_surf;
        }

        let line_idx = base_idx + 1;
        let line_layer = self.make_result_layer(
            "Línea de sombra",
            &line_rgba,
            is_anim,
            BlendMode::Normal,
            1.0,
            true,
            parent,
        );
        self.layers.insert(line_idx, line_layer);
        self.active = line_idx;

        let mut batch = Vec::new();
        if !patches.is_empty() {
            batch.push(HistoryEntry::Pixels { layer_id: base_id, cel: cel_id, mask: false, patches });
        }
        batch.push(HistoryEntry::LayerAdded { index: line_idx, layer: None });
        self.push_history(HistoryEntry::Batch(batch));
        self.mark_all_dirty();
        Ok((line_idx, count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shading_assist_creates_multiply_shadow_and_contour_with_undo() {
        let mut doc = Document::new(96, 96);
        // Pintar un círculo sólido como base de color.
        let mut rgba = vec![0u8; 96 * 96 * 4];
        for y in 0..96i32 {
            for x in 0..96i32 {
                let d2 = (x - 48) * (x - 48) + (y - 48) * (y - 48);
                if d2 <= 28 * 28 {
                    let p = (y * 96 + x) as usize * 4;
                    rgba[p..p + 4].copy_from_slice(&[240, 210, 180, 255]);
                }
            }
        }
        let cid = doc.layers[1].create_cel(96, 96);
        doc.layers[1].cels.get_mut(&cid).unwrap().set_surf(TiledSurface::from_rgba(96, 96, &rgba, 96, 96));
        doc.layers[1].exposure.insert(1, Some(cid));
        doc.active = 1;

        let cfg = ShadingConfig {
            light_angle_deg: -135.0,
            depth: 18.0,
            style: ShadingStyle::Cel,
            separate_shadow_line: true,
            ..Default::default()
        };
        let (s_idx, l_idx) = doc.apply_shading_assist(&cfg).unwrap();
        assert_eq!(doc.layers[s_idx].blend, BlendMode::Multiply);
        assert!(doc.layers[s_idx].clip_below);
        let l_idx = l_idx.unwrap();
        assert_eq!(doc.layers[l_idx].name, "Línea de sombra");
        assert!(!doc.layers[s_idx].surface(1).unwrap().is_empty());
        assert!(!doc.layers[l_idx].surface(1).unwrap().is_empty());

        // La parte iluminada (arriba-izquierda) no debe tener sombra; abajo-derecha sí.
        assert_eq!(doc.layers[s_idx].surface(1).unwrap().pixel(34, 34)[3], 0);
        assert!(doc.layers[s_idx].surface(1).unwrap().pixel(62, 62)[3] > 200);

        let before_undo = doc.layers.len();
        assert!(doc.undo());
        assert_eq!(doc.layers.len(), before_undo - 2);
    }

    #[test]
    fn separate_shadow_lines_extracts_guide_and_heals_base() {
        let mut doc = Document::new(64, 64);
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for y in 16..48 {
            for x in 16..48 {
                let p = (y * 64 + x) * 4;
                if y == 32 {
                    rgba[p..p + 4].copy_from_slice(&[225, 35, 35, 255]); // línea roja guía
                } else {
                    rgba[p..p + 4].copy_from_slice(&[120, 180, 230, 255]); // color base
                }
            }
        }
        let cid = doc.layers[1].create_cel(64, 64);
        doc.layers[1].cels.get_mut(&cid).unwrap().set_surf(TiledSurface::from_rgba(64, 64, &rgba, 64, 64));
        doc.layers[1].exposure.insert(1, Some(cid));
        doc.active = 1;

        let (li, count) = doc.separate_shadow_lines(&ShadowSeparateConfig::default()).unwrap();
        assert_eq!(count, 32);
        assert_eq!(doc.layers[li].surface(1).unwrap().pixel(32, 32), [225, 35, 35, 255]);
        // El hueco en la capa base debe haberse curado con el color plano vecino.
        let healed = doc.layers[1].surface(1).unwrap().pixel(32, 32);
        assert!(healed[3] > 200 && healed[2] > healed[0], "healed={healed:?}");
    }
}
