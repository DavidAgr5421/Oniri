//! Máscaras de capa (y de carpeta).
//!
//! La máscara es una `TiledSurface` cuyo canal ALFA guarda la cantidad de OCULTACIÓN
//! (0 = visible, 255 = oculto); el RGB se ignora. Sin teselas = todo visible, así que una
//! máscara recién creada cuesta ≈4 KB.
//!
//! # Edición
//! Con `Document::edit_mask = true` y una capa activa con máscara (`editing_mask()`), el trazo
//! (`begin_stroke` → `stroke_canvas` → `after_stamp` → `end_stroke`), los filtros, el relleno y
//! "borrar" actúan sobre la máscara. El pincel escribe RGBA normalmente, de modo que, para que
//! pintar con el pincel REVELE y la goma OCULTE (convención de CSP), la UI debe INTERCAMBIAR el
//! modo de borrado mientras `editing_mask()` sea `true`: pincel normal ⇒ se aplica como GOMA
//! (quita alfa = revela); goma ⇒ se aplica como pincel (suma alfa = oculta; el color da igual).
//! El bloqueo de alfa NO se aplica a la máscara; la selección sí limita la pintura.

use super::*;

/// Multiplica el alfa de `surf` por `1 − ocultación/255` y devuelve los parches de las teselas
/// cambiadas (para el historial).
pub(super) fn bake_mask_patches(surf: &mut TiledSurface, mask: &TiledSurface) -> Vec<TilePatch> {
    let mut out = Vec::new();
    let max = lz4_flex::block::get_maximum_output_size(TILE_BYTES);
    let mut scratch = vec![0u8; max];
    let tiles: Vec<usize> = mask.allocated_indices().collect();
    for t in tiles {
        if surf.tile(t).is_none() {
            continue;
        }
        let before = surf.clone_tile(t);
        let mt = mask.tile(t).unwrap();
        let tile = surf.tile_mut(t).unwrap();
        for (p, m) in tile.chunks_exact_mut(4).zip(mt.chunks_exact(4)) {
            p[3] = ((p[3] as u32 * (255 - m[3] as u32) + 127) / 255) as u8;
        }
        surf.compact_tile(t);
        let after = surf.tile(t);
        if before.as_deref() != after {
            out.push(TilePatch::from_before(t, before, &mut scratch));
        }
    }
    out
}

/// Hornea la máscara en una superficie (sin historial).
pub(super) fn bake_mask_surface(surf: &mut TiledSurface, mask: &TiledSurface) {
    bake_mask_patches(surf, mask);
}

/// Hornea la máscara en todos los cels / la superficie estática de la capa (sin historial).
pub(super) fn bake_mask_layer(layer: &mut Layer, mask: &TiledSurface) {
    if let Some(s) = layer.static_surf.as_mut() {
        bake_mask_surface(s, mask);
    }
    for c in layer.cels.values_mut() {
        c.edit_staying_cold(|s| bake_mask_surface(s, mask));
    }
}

impl Document {
    /// `true` si la edición actual va a la máscara: `edit_mask` y la capa activa tiene máscara.
    pub fn editing_mask(&self) -> bool {
        self.edit_mask && self.layers.get(self.active).is_some_and(|l| l.mask.is_some())
    }

    /// La capa activa tiene máscara.
    pub fn active_has_mask(&self) -> bool {
        self.layers.get(self.active).is_some_and(|l| l.mask.is_some())
    }

    fn mask_target(&self) -> Result<usize, &'static str> {
        let idx = self.active;
        let l = self.layers.get(idx).ok_or("No hay capa activa")?;
        if l.paper.is_some() {
            return Err("El papel no admite máscara");
        }
        if self.is_locked(idx) {
            return Err("La capa está bloqueada");
        }
        Ok(idx)
    }

    /// Edita la máscara de la capa activa en `region` como UN paso de deshacer (crea la máscara
    /// si no existe). `f(ocultación_actual, cobertura_de_selección) -> ocultación_nueva`; la
    /// cobertura es 255 sin selección. Solo las teselas cambiadas entran en el historial.
    fn edit_mask_region(&mut self, region: Rect, mut f: impl FnMut(u8, u8) -> u8) -> Result<(), &'static str> {
        let idx = self.mask_target()?;
        let (w, h) = (self.width, self.height);
        let layer_id = self.layers[idx].id;
        let mut entries: Vec<HistoryEntry> = Vec::new();
        if self.layers[idx].mask.is_none() {
            let l = &mut self.layers[idx];
            l.mask = Some(TiledSurface::new(w, h));
            l.mask_enabled = true;
            entries.push(HistoryEntry::MaskSwap { layer_id, other: None, other_enabled: true });
        }
        let sel = self.selection.as_ref();
        let mask = self.layers[idx].mask.as_mut().unwrap();
        let mut patches = Vec::new();
        let max = lz4_flex::block::get_maximum_output_size(TILE_BYTES);
        let mut scratch = vec![0u8; max];
        if let Some(r) = rect_clamp(region, w, h) {
            for ty in r[1] / TILE..=(r[3] - 1) / TILE {
                for tx in r[0] / TILE..=(r[2] - 1) / TILE {
                    let t = (ty * mask.tx + tx) as usize;
                    let (ox, oy) = (tx * TILE, ty * TILE);
                    let area = [r[0].max(ox), r[1].max(oy), r[2].min(ox + TILE), r[3].min(oy + TILE)];
                    let before = mask.clone_tile(t);
                    let tile = mask.tile_mut_or_create(t);
                    for y in area[1]..area[3] {
                        for x in area[0]..area[2] {
                            let i = (((y - oy) * TILE + (x - ox)) * 4) as usize;
                            let cov = sel.map_or(255u8, |s| s.mask[(y * w + x) as usize]);
                            let old = tile[i + 3];
                            let new = f(old, cov);
                            if new != old {
                                tile[i..i + 3].fill(0);
                                tile[i + 3] = new;
                            }
                        }
                    }
                    mask.compact_tile(t);
                    let after = mask.tile(t);
                    if before.as_deref() != after {
                        patches.push(TilePatch::from_before(t, before, &mut scratch));
                    }
                }
            }
        }
        if !patches.is_empty() {
            entries.push(HistoryEntry::Pixels { layer_id, cel: None, mask: true, patches });
        }
        match entries.len() {
            0 => {}
            1 => {
                let e = entries.pop().unwrap();
                self.push_history(e);
            }
            _ => self.push_history(HistoryEntry::Batch(entries)),
        }
        self.mark_all_dirty();
        Ok(())
    }

    /// Región que afectan las operaciones de máscara: caja de la selección o todo el lienzo.
    fn mask_region(&self) -> Rect {
        self.selection.as_ref().map_or([0, 0, self.width, self.height], |s| s.bounds)
    }

    /// Añade una máscara vacía (todo visible) a la capa / carpeta activa y pasa a editarla. Con
    /// selección se crea "enmascarando fuera de la selección" (ocultación = 255 − selección),
    /// como en CSP. Deshacible.
    pub fn add_mask(&mut self) -> Result<(), &'static str> {
        let idx = self.mask_target()?;
        if self.layers[idx].mask.is_some() {
            return Err("La capa ya tiene máscara");
        }
        let region = if self.selection.is_some() { [0, 0, self.width, self.height] } else { [0; 4] };
        self.edit_mask_region(region, |_, cov| 255 - cov)?;
        self.edit_mask = true;
        Ok(())
    }

    /// "Enmascarar selección": oculta lo que hay dentro de la selección (crea la máscara si no
    /// existe; si existe, suma la ocultación). Deshacible.
    pub fn mask_selection(&mut self) -> Result<(), &'static str> {
        if self.selection.is_none() {
            return Err("No hay selección");
        }
        let region = self.mask_region();
        self.edit_mask_region(region, |old, cov| old.max(cov))?;
        self.edit_mask = true;
        Ok(())
    }

    /// Rellena la máscara (dentro de la selección, ponderado por su cobertura): `hide = true`
    /// oculta, `false` revela. Deshacible. Error si la capa no tiene máscara.
    pub fn fill_mask(&mut self, hide: bool) -> Result<(), &'static str> {
        if !self.active_has_mask() {
            return Err("La capa no tiene máscara");
        }
        let region = self.mask_region();
        self.edit_mask_region(region, |old, cov| {
            if hide {
                old.max(cov)
            } else {
                ((old as u32 * (255 - cov as u32) + 127) / 255) as u8
            }
        })
    }

    /// Invierte la máscara (ocultación ↔ visibilidad), limitado por la selección.
    pub fn invert_mask(&mut self) -> Result<(), &'static str> {
        if !self.active_has_mask() {
            return Err("La capa no tiene máscara");
        }
        let region = self.mask_region();
        self.edit_mask_region(region, |old, cov| {
            let new = 255 - old as u32;
            ((old as u32 * (255 - cov as u32) + new * cov as u32 + 127) / 255) as u8
        })
    }

    /// Elimina la máscara (sin aplicarla). Deshacible.
    pub fn delete_mask(&mut self) -> Result<(), &'static str> {
        let idx = self.mask_target()?;
        let l = &mut self.layers[idx];
        let mask = l.mask.take().ok_or("La capa no tiene máscara")?;
        let enabled = std::mem::replace(&mut l.mask_enabled, true);
        let layer_id = l.id;
        self.push_history(HistoryEntry::MaskSwap { layer_id, other: Some(mask), other_enabled: enabled });
        self.mark_all_dirty();
        Ok(())
    }

    /// Aplica la máscara: el alfa de todos los cels de la capa se multiplica por
    /// `1 − ocultación/255` (si la máscara estaba activada) y la máscara se elimina. Un solo
    /// paso de deshacer (guarda solo las teselas cambiadas). No disponible en carpetas.
    pub fn apply_mask(&mut self) -> Result<(), &'static str> {
        let idx = self.mask_target()?;
        if self.layers[idx].folder {
            return Err("No se puede aplicar la máscara de una carpeta");
        }
        let l = &mut self.layers[idx];
        let mask = l.mask.take().ok_or("La capa no tiene máscara")?;
        let enabled = std::mem::replace(&mut l.mask_enabled, true);
        let layer_id = l.id;
        let mut entries = Vec::new();
        if enabled {
            if let Some(s) = l.static_surf.as_mut() {
                let patches = bake_mask_patches(s, &mask);
                if !patches.is_empty() {
                    entries.push(HistoryEntry::Pixels { layer_id, cel: None, mask: false, patches });
                }
            }
            for (cid, c) in l.cels.iter_mut() {
                let patches = c.edit_staying_cold(|s| bake_mask_patches(s, &mask));
                if !patches.is_empty() {
                    entries.push(HistoryEntry::Pixels { layer_id, cel: Some(*cid), mask: false, patches });
                }
            }
        }
        entries.push(HistoryEntry::MaskSwap { layer_id, other: Some(mask), other_enabled: enabled });
        self.push_history(HistoryEntry::Batch(entries));
        self.mark_all_dirty();
        Ok(())
    }

    /// Activa / desactiva la máscara de la capa activa (se conserva). Deshacible.
    pub fn set_mask_enabled(&mut self, on: bool) {
        let Some(l) = self.layers.get_mut(self.active) else { return };
        if l.mask.is_none() || l.mask_enabled == on {
            return;
        }
        l.mask_enabled = on;
        let layer_id = l.id;
        self.push_history(HistoryEntry::MaskEnabled { layer_id });
        self.mark_all_dirty();
    }

    /// Miniatura RGBA `tw`×`th` de la máscara de la capa `idx` en escala de grises (blanco =
    /// visible, negro = oculto, alfa 255). Cada píxel toma la zona más oculta de su bloque. Sin
    /// máscara devuelve todo blanco.
    pub fn mask_thumbnail(&self, idx: usize, tw: u32, th: u32) -> Vec<u8> {
        let mut out = vec![255u8; (tw * th * 4) as usize];
        let Some(m) = self.layers.get(idx).and_then(|l| l.mask.as_ref()) else { return out };
        let (w, h) = (self.width as u64, self.height as u64);
        for t in m.allocated_indices() {
            let r = m.tile_rect(t);
            let tile = m.tile(t).unwrap();
            for y in r[1]..r[3] {
                let ty = ((y as u64 * th as u64) / h) as u32;
                let row = ((y - r[1]) * TILE) as usize * 4;
                for x in r[0]..r[2] {
                    let hide = tile[row + ((x - r[0]) as usize) * 4 + 3];
                    if hide == 0 {
                        continue;
                    }
                    let tx = ((x as u64 * tw as u64) / w) as u32;
                    let di = ((ty * tw + tx) * 4) as usize;
                    let v = 255 - hide;
                    if v < out[di] {
                        out[di..di + 3].fill(v);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(d: &mut Document, r: Rect, c: [u8; 4]) {
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut(r, true, &mut |b, st, ox, oy, a| {
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&c);
                }
            }
        });
        d.after_stamp(r);
        d.end_stroke();
    }

    fn px(d: &mut Document, x: u32, y: u32) -> [u8; 4] {
        d.composite_dirty();
        let i = ((y * d.width + x) * 4) as usize;
        d.composite[i..i + 4].try_into().unwrap()
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// Documento 8x8 con la capa 1 roja entera.
    fn red_doc() -> Document {
        let mut d = Document::new(8, 8);
        fill(&mut d, [0, 0, 8, 8], RED);
        d
    }

    #[test]
    fn mask_paint_hides_and_undo_restores() {
        let mut d = red_doc();
        d.add_mask().unwrap();
        assert!(d.editing_mask());
        assert_eq!(px(&mut d, 1, 1), RED);
        // Ocultar un bloque pintando en la máscara (alfa = ocultación).
        fill(&mut d, [0, 0, 2, 2], [0, 0, 0, 255]);
        assert_eq!(px(&mut d, 1, 1), WHITE);
        assert_eq!(px(&mut d, 5, 5), RED);
        // Los píxeles de la capa no se tocaron.
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(1, 1), RED);
        // Ocultación parcial.
        fill(&mut d, [4, 4, 5, 5], [0, 0, 0, 128]);
        let p = px(&mut d, 4, 4);
        assert!(p[1] > 100 && p[1] < 140, "{p:?}");
        d.undo();
        assert_eq!(px(&mut d, 4, 4), RED);
        d.undo();
        assert_eq!(px(&mut d, 1, 1), RED);
        assert!(d.layers[1].mask.as_ref().unwrap().is_empty());
        d.redo();
        assert_eq!(px(&mut d, 1, 1), WHITE);
        // Deshacer la creación de la máscara también.
        d.undo();
        d.undo();
        assert!(d.layers[1].mask.is_none());
        assert!(!d.editing_mask());
        d.redo();
        d.redo();
        assert_eq!(px(&mut d, 1, 1), WHITE);
    }

    #[test]
    fn edit_mask_flag_switches_target() {
        let mut d = red_doc();
        d.add_mask().unwrap();
        d.edit_mask = false;
        assert!(!d.editing_mask());
        fill(&mut d, [0, 0, 1, 1], [0, 0, 255, 255]); // píxeles
        assert_eq!(px(&mut d, 0, 0), [0, 0, 255, 255]);
        assert!(d.layers[1].mask.as_ref().unwrap().is_empty());
    }

    #[test]
    fn lock_alpha_does_not_apply_to_mask_and_selection_limits() {
        let mut d = red_doc();
        d.add_mask().unwrap();
        d.layers[1].lock_alpha = true;
        d.select_rect([0.0, 0.0, 4.0, 8.0], false, SelectMode::New);
        fill(&mut d, [0, 0, 8, 8], [0, 0, 0, 255]);
        assert_eq!(px(&mut d, 1, 1), WHITE);
        assert_eq!(px(&mut d, 6, 1), RED); // fuera de la selección
        assert_eq!(d.layers[1].mask.as_ref().unwrap().pixel(1, 1)[3], 255);
    }

    #[test]
    fn add_mask_from_selection_hides_outside() {
        let mut d = red_doc();
        d.select_rect([2.0, 2.0, 6.0, 6.0], false, SelectMode::New);
        d.add_mask().unwrap();
        assert_eq!(px(&mut d, 0, 0), WHITE);
        assert_eq!(px(&mut d, 3, 3), RED);
        assert!(d.add_mask().is_err());
        d.undo();
        assert!(d.layers[1].mask.is_none());
        assert_eq!(px(&mut d, 0, 0), RED);
    }

    #[test]
    fn mask_selection_hides_inside() {
        let mut d = red_doc();
        assert!(d.mask_selection().is_err());
        d.select_rect([2.0, 2.0, 6.0, 6.0], false, SelectMode::New);
        d.mask_selection().unwrap();
        assert_eq!(px(&mut d, 3, 3), WHITE);
        assert_eq!(px(&mut d, 0, 0), RED);
        d.undo();
        assert_eq!(px(&mut d, 3, 3), RED);
        assert!(d.layers[1].mask.is_none());
    }

    #[test]
    fn apply_mask_bakes_and_undoes() {
        let mut d = red_doc();
        d.select_rect([2.0, 2.0, 6.0, 6.0], false, SelectMode::New);
        d.add_mask().unwrap();
        d.apply_mask().unwrap();
        assert!(d.layers[1].mask.is_none());
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(0, 0)[3], 0);
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(3, 3), RED);
        assert_eq!(px(&mut d, 0, 0), WHITE);
        d.undo();
        assert!(d.layers[1].mask.is_some());
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(0, 0), RED);
        assert_eq!(px(&mut d, 0, 0), WHITE); // sigue oculto por la máscara
        d.redo();
        assert!(d.layers[1].mask.is_none());
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(0, 0)[3], 0);
    }

    #[test]
    fn delete_and_toggle_mask() {
        let mut d = red_doc();
        d.select_rect([0.0, 0.0, 4.0, 8.0], false, SelectMode::New);
        d.mask_selection().unwrap();
        assert_eq!(px(&mut d, 1, 1), WHITE);
        d.set_mask_enabled(false);
        assert_eq!(px(&mut d, 1, 1), RED);
        d.undo();
        assert_eq!(px(&mut d, 1, 1), WHITE);
        d.redo();
        d.delete_mask().unwrap();
        assert!(d.layers[1].mask.is_none());
        assert_eq!(px(&mut d, 1, 1), RED);
        d.undo();
        assert!(d.layers[1].mask.is_some());
        assert!(!d.layers[1].mask_enabled);
        d.undo(); // deshace el desactivar
        assert_eq!(px(&mut d, 1, 1), WHITE);
        d.undo(); // deshace la creación de la máscara
        assert_eq!(px(&mut d, 1, 1), RED);
    }

    #[test]
    fn folder_mask_for_passthrough_and_isolated() {
        for blend in [BlendMode::PassThrough, BlendMode::Normal] {
            let mut d = red_doc();
            d.group_active_into_folder();
            let f = d.active;
            d.layers[f].blend = blend;
            d.select_rect([0.0, 0.0, 4.0, 8.0], false, SelectMode::New);
            d.mask_selection().unwrap(); // ocultar la mitad izquierda de la carpeta
            d.deselect();
            assert_eq!(px(&mut d, 1, 1), WHITE, "{blend:?}");
            assert_eq!(px(&mut d, 6, 1), RED, "{blend:?}");
            // Se puede pintar la máscara de una carpeta.
            fill(&mut d, [6, 0, 7, 1], [0, 0, 0, 255]);
            assert_eq!(px(&mut d, 6, 0), WHITE);
            assert!(d.apply_mask().is_err());
        }
    }

    #[test]
    fn clipping_uses_masked_base_alpha() {
        let mut d = red_doc();
        d.select_rect([0.0, 0.0, 4.0, 8.0], false, SelectMode::New);
        d.mask_selection().unwrap();
        d.deselect();
        d.add_layer(false);
        d.layers[d.active].clip_below = true;
        d.edit_mask = false;
        fill(&mut d, [0, 0, 8, 8], [0, 0, 255, 255]);
        assert_eq!(px(&mut d, 1, 1), WHITE); // la base está enmascarada
        assert_eq!(px(&mut d, 6, 1), [0, 0, 255, 255]);
    }

    #[test]
    fn merge_down_bakes_masks() {
        let mut d = red_doc();
        d.add_layer(true);
        fill(&mut d, [0, 0, 8, 8], [0, 0, 255, 255]);
        d.select_rect([0.0, 0.0, 4.0, 8.0], false, SelectMode::New);
        d.mask_selection().unwrap(); // la azul se oculta a la izquierda
        d.deselect();
        d.merge_down().unwrap();
        assert!(d.layers[1].mask.is_none());
        assert_eq!(px(&mut d, 1, 1), RED);
        assert_eq!(px(&mut d, 6, 1), [0, 0, 255, 255]);
        d.undo();
        assert_eq!(d.layers.len(), 3);
        assert!(d.layers[2].mask.is_some());
    }

    #[test]
    fn folder_needs_mask_to_be_painted_and_fill_invert() {
        let mut d = red_doc();
        d.add_folder();
        assert!(d.begin_stroke().is_err());
        d.add_mask().unwrap();
        assert!(d.begin_stroke().is_ok());
        d.end_stroke();
        // fill_mask / invert_mask
        d.active = 1;
        d.add_mask().unwrap();
        d.fill_mask(true).unwrap();
        assert_eq!(px(&mut d, 3, 3), WHITE);
        d.fill_mask(false).unwrap();
        assert_eq!(px(&mut d, 3, 3), RED);
        d.select_rect([0.0, 0.0, 4.0, 8.0], false, SelectMode::New);
        d.fill_mask(true).unwrap();
        d.deselect();
        d.invert_mask().unwrap();
        assert_eq!(px(&mut d, 1, 1), RED);
        assert_eq!(px(&mut d, 6, 1), WHITE);
    }

    #[test]
    fn mask_thumbnail_is_grayscale() {
        let mut d = Document::new(64, 64);
        let none = d.mask_thumbnail(1, 8, 8);
        assert!(none.chunks_exact(4).all(|p| p == [255, 255, 255, 255]));
        d.select_rect([0.0, 0.0, 32.0, 64.0], false, SelectMode::New);
        d.mask_selection().unwrap();
        let t = d.mask_thumbnail(1, 8, 8);
        assert_eq!(&t[0..4], &[0, 0, 0, 255]); // izquierda oculta
        assert_eq!(&t[7 * 4..7 * 4 + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn clear_active_on_mask_reveals() {
        let mut d = red_doc();
        d.add_mask().unwrap();
        fill(&mut d, [0, 0, 8, 8], [0, 0, 0, 255]);
        assert_eq!(px(&mut d, 3, 3), WHITE);
        d.clear_active().unwrap();
        assert_eq!(px(&mut d, 3, 3), RED);
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(3, 3), RED);
        d.undo();
        assert_eq!(px(&mut d, 3, 3), WHITE);
    }
}
