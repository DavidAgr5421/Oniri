//! Operaciones de lienzo (estilo Clip Studio): cambiar tamaño del lienzo, recortar a la
//! selección, cambiar resolución de imagen y rotar / voltear el lienzo entero.
//!
//! Todas se deshacen como UN paso (`HistoryEntry::Canvas`): la entrada conserva el conjunto de
//! capas anterior (y el tamaño y la selección) y deshacer / rehacer lo intercambia entero.
//! Funcionan con todos los tipos de capa: superficies estáticas, cels de animación (todos),
//! máscaras (el alfa oculta: el área nueva queda visible), carpetas y papel (sin superficie).

use super::*;
use oniri_brush_core::TransformResampleCore;

fn check_size(w: u32, h: u32, min: u32) -> Result<(), &'static str> {
    if min > 1 && (w < min || h < min) {
        return Err("El lado mínimo es 16 px");
    }
    check_canvas_size(w, h)
}

/// Traslada la superficie: el píxel `(x, y)` pasa a `(x+ox, y+oy)` en un lienzo `nw`×`nh`
/// (recorta lo que cae fuera). Solo recorre teselas reservadas; con desplazamientos múltiplos
/// de 64 copia teselas completas sin recomponer filas.
fn translate_surface(s: &TiledSurface, nw: u32, nh: u32, ox: i32, oy: i32) -> TiledSurface {
    let mut out = TiledSurface::new(nw, nh);
    let ntx = out.tx;
    let aligned = ox.rem_euclid(TILE as i32) == 0 && oy.rem_euclid(TILE as i32) == 0;
    let (ox, oy) = (ox as i64, oy as i64);
    let t64 = TILE as i64;
    for t in s.allocated_indices() {
        let r = s.tile_rect(t);
        let src = s.tile(t).unwrap();
        let full_src = r[2] - r[0] == TILE && r[3] - r[1] == TILE;
        let (dx0, dy0) = ((r[0] as i64 + ox).max(0), (r[1] as i64 + oy).max(0));
        let (dx1, dy1) = ((r[2] as i64 + ox).min(nw as i64), (r[3] as i64 + oy).min(nh as i64));
        if dx1 <= dx0 || dy1 <= dy0 {
            continue;
        }
        if aligned && full_src {
            let (dtx, dty) = ((r[0] as i64 + ox) / t64, (r[1] as i64 + oy) / t64);
            let inside = r[0] as i64 + ox >= 0
                && r[1] as i64 + oy >= 0
                && (dtx + 1) * t64 <= nw as i64
                && (dty + 1) * t64 <= nh as i64;
            if inside {
                out.replace_tile((dty * ntx as i64 + dtx) as usize, s.clone_tile(t));
                continue;
            }
        }
        for dty in dy0 / t64..=(dy1 - 1) / t64 {
            for dtx in dx0 / t64..=(dx1 - 1) / t64 {
                let (cx0, cx1) = (dx0.max(dtx * t64), dx1.min((dtx + 1) * t64));
                let (cy0, cy1) = (dy0.max(dty * t64), dy1.min((dty + 1) * t64));
                let dst = out.tile_mut_or_create((dty * ntx as i64 + dtx) as usize);
                let n = ((cx1 - cx0) * 4) as usize;
                for y in cy0..cy1 {
                    let si = ((((y - oy) - r[1] as i64) * t64 + ((cx0 - ox) - r[0] as i64)) * 4) as usize;
                    let di = (((y - dty * t64) * t64 + (cx0 - dtx * t64)) * 4) as usize;
                    dst[di..di + n].copy_from_slice(&src[si..si + n]);
                }
            }
        }
    }
    out
}

/// Remapeo exacto de píxeles (rotación en múltiplos de 90° / volteo): el píxel `(x, y)` va a
/// `f(x, y)` dentro de un lienzo `nw`×`nh`. No reserva teselas para píxeles transparentes.
fn remap_surface(s: &TiledSurface, nw: u32, nh: u32, f: impl Fn(u32, u32) -> (u32, u32)) -> TiledSurface {
    let mut out = TiledSurface::new(nw, nh);
    let ntx = out.tx;
    for t in s.allocated_indices() {
        let r = s.tile_rect(t);
        let src = s.tile(t).unwrap();
        for y in r[1]..r[3] {
            for x in r[0]..r[2] {
                let si = ((((y - r[1]) * TILE) + (x - r[0])) * 4) as usize;
                if src[si + 3] == 0 {
                    continue;
                }
                let (nx, ny) = f(x, y);
                let dst = out.tile_mut_or_create(((ny / TILE) * ntx + nx / TILE) as usize);
                let di = ((((ny % TILE) * TILE) + nx % TILE) * 4) as usize;
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
    out
}

/// Escala la superficie a `nw`×`nh` (premultiplicando para no oscurecer los bordes).
fn resample_surface(s: &TiledSurface, nw: u32, nh: u32, mode: ResampleMode) -> TiledSurface {
    if s.is_empty() {
        return TiledSurface::new(nw, nh);
    }
    let mut rgba = s.to_rgba();
    for p in rgba.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    let mut out = TransformResampleCore::resample_scale(&rgba, s.w as usize, s.h as usize, nw as usize, nh as usize, mode);
    for p in out.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    TiledSurface::from_rgba(nw, nh, &out, nw, nh)
}

/// Parte de `DocMeta` y cámara que una operación de lienzo transforma (se intercambia al deshacer).
pub(super) struct CanvasGeom {
    pub(super) guides: PageGuides,
    /// Solo si la operación cambió la resolución.
    pub(super) dpi: Option<f32>,
    pub(super) camera: super::Camera2D,
}

/// Lleva las claves de movimiento de las capas nuevas al lienzo transformado.
fn map_motion(layers: &mut [Layer], op: motion::CanvasMap) {
    for l in layers.iter_mut().filter(|l| !l.motion.is_empty()) {
        motion::map_canvas(&mut l.motion, op);
    }
}

impl Document {
    fn canvas_guard(&self) -> Result<(), &'static str> {
        if self.stroke.is_some() {
            return Err("Hay un trazo en curso");
        }
        if self.floating.is_some() {
            return Err("Termina la transformación antes de cambiar el lienzo");
        }
        Ok(())
    }

    /// Construye el nuevo conjunto de capas aplicando `f` a cada superficie (estática, cels y
    /// máscara). Carpetas y papel no tienen superficie y se copian tal cual.
    fn map_layers(&mut self, f: &(dyn Fn(&TiledSurface) -> TiledSurface + Sync)) -> Vec<Layer> {
        // Plantillas sin píxeles (clonar la capa entera copiaría todas las teselas).
        let mut shells: Vec<Layer> = Vec::with_capacity(self.layers.len());
        for l in self.layers.iter_mut() {
            let (s, m, c) = (l.static_surf.take(), l.mask.take(), std::mem::take(&mut l.cels));
            let shell = l.clone();
            l.static_surf = s;
            l.mask = m;
            l.cels = c;
            shells.push(shell);
        }
        shells.par_iter_mut().zip(self.layers.par_iter()).for_each(|(n, o)| {
            n.static_surf = o.static_surf.as_ref().map(f);
            n.mask = o.mask.as_ref().map(f);
            n.cels = o
                .cels
                .iter()
                .map(|(k, c)| {
                    // Un cel frío se transforma y vuelve a comprimirse (no se acumulan calientes).
                    let mut nc = Cel::new(c.name.clone(), f(&c.to_hot()));
                    nc.keep_serial(c);
                    if !c.is_hot() {
                        nc.pack();
                    }
                    (*k, nc)
                })
                .collect();
        });
        shells
    }

    /// Estado dependiente del tamaño tras cambiar el lienzo (también al deshacer / rehacer).
    pub(super) fn after_canvas_change(&mut self) {
        self.composite = vec![0u8; (self.width as usize) * (self.height as usize) * 4];
        self.dirty = None;
        // Los resultados de la mesa de luz son del tamaño del lienzo anterior.
        self.lt_cache.clear();
        self.lt_sig = 0;
        self.last_selection = None;
        if self.cel_clipboard.as_ref().is_some_and(|c| c.w != self.width || c.h != self.height) {
            self.cel_clipboard = None;
        }
        if self.frame_clipboard.as_ref().is_some_and(|c| c.w != self.width || c.h != self.height) {
            self.frame_clipboard = None;
        }
        self.selection_rev += 1;
        self.mark_all_dirty();
    }

    /// Sustituye capas y tamaño, y registra UN paso de deshacer.
    /// `guides`: guías ya transformadas; `dpi`: resolución nueva si la operación la cambia.
    fn commit_canvas(&mut self, nw: u32, nh: u32, new_layers: Vec<Layer>, guides: PageGuides, dpi: Option<f32>, cam_op: Option<motion::CanvasMap>) {
        let old = std::mem::replace(&mut self.layers, new_layers);
        let old_cam = self.camera.clone();
        if let Some(op) = cam_op {
            if !self.camera.motion.is_empty() {
                motion::map_canvas(&mut self.camera.motion, op);
            }
        }
        let geom = Box::new(CanvasGeom {
            guides: std::mem::replace(&mut self.meta.guides, guides),
            dpi: dpi.map(|d| std::mem::replace(&mut self.meta.dpi, d)),
            camera: old_cam,
        });
        let entry = HistoryEntry::Canvas { w: self.width, h: self.height, layers: old, selection: self.selection.take(), geom };
        self.width = nw;
        self.height = nh;
        self.after_canvas_change();
        self.push_history(entry);
    }

    /// "Tamaño del lienzo" con desplazamiento explícito: el píxel `(x, y)` pasa a
    /// `(x+off_x, y+off_y)`; lo que cae fuera se recorta y el área nueva queda transparente
    /// (en máscaras, visible).
    pub fn resize_canvas_offset(&mut self, new_w: u32, new_h: u32, off_x: i32, off_y: i32) -> Result<(), &'static str> {
        self.canvas_guard()?;
        check_size(new_w, new_h, 1)?;
        if new_w == self.width && new_h == self.height && off_x == 0 && off_y == 0 {
            return Ok(());
        }
        let mut layers = self.map_layers(&move |s| translate_surface(s, new_w, new_h, off_x, off_y));
        let op = motion::CanvasMap::Offset(off_x, off_y);
        map_motion(&mut layers, op);
        let guides = self.meta.guides.translated(off_x, off_y, new_w, new_h);
        self.commit_canvas(new_w, new_h, layers, guides, None, Some(op));
        Ok(())
    }

    /// "Tamaño del lienzo" con ancla: `anchor` en {-1, 0, 1}² (izquierda/centro/derecha,
    /// arriba/medio/abajo).
    pub fn resize_canvas(&mut self, new_w: u32, new_h: u32, anchor: (i32, i32)) -> Result<(), &'static str> {
        let pos = |a: i32, old: u32, new: u32| -> i32 {
            let d = new as i64 - old as i64;
            (match a.signum() {
                -1 => 0,
                0 => d.div_euclid(2),
                _ => d,
            }) as i32
        };
        let (ox, oy) = (pos(anchor.0, self.width, new_w), pos(anchor.1, self.height, new_h));
        self.resize_canvas_offset(new_w, new_h, ox, oy)
    }

    /// "Recortar": el lienzo pasa a ser el rectángulo que envuelve la selección; deselecciona.
    pub fn crop_to_selection(&mut self) -> Result<(), &'static str> {
        self.canvas_guard()?;
        let b = self.selection.as_ref().ok_or("No hay selección")?.bounds;
        let (nw, nh) = (b[2] - b[0], b[3] - b[1]);
        if nw == 0 || nh == 0 {
            return Err("La selección está vacía");
        }
        self.resize_canvas_offset(nw, nh, -(b[0] as i32), -(b[1] as i32))
    }

    /// "Cambiar resolución de imagen": escala todos los píxeles (cels y máscaras) a `new_w`×`new_h`.
    pub fn change_resolution(&mut self, new_w: u32, new_h: u32, mode: ResampleMode) -> Result<(), &'static str> {
        self.canvas_guard()?;
        check_size(new_w, new_h, 16)?;
        if new_w == self.width && new_h == self.height {
            return Ok(());
        }
        let (w, h) = (self.width, self.height);
        // Se conserva el tamaño físico: la resolución escala con los píxeles (media geométrica
        // de ambos ejes si la escala no es proporcional).
        let scale = ((new_w as f64 / w as f64) * (new_h as f64 / h as f64)).sqrt();
        let dpi = ((self.meta.dpi as f64 * scale) as f32).clamp(MIN_DPI, MAX_DPI);
        let mut layers = self.map_layers(&move |s| resample_surface(s, new_w, new_h, mode));
        let op = motion::CanvasMap::Scale(new_w as f32 / w as f32, new_h as f32 / h as f32);
        map_motion(&mut layers, op);
        let guides = self.meta.guides.scaled(w, h, new_w, new_h);
        self.commit_canvas(new_w, new_h, layers, guides, Some(dpi), Some(op));
        Ok(())
    }

    /// Gira el lienzo `quarter_turns` × 90° en sentido horario (negativo = antihorario).
    /// Remapeo exacto de píxeles; para 90° / 270° intercambia ancho y alto.
    pub fn rotate_canvas(&mut self, quarter_turns: i32) -> Result<(), &'static str> {
        self.canvas_guard()?;
        let q = quarter_turns.rem_euclid(4);
        if q == 0 {
            return Ok(());
        }
        let (w, h) = (self.width, self.height);
        let (nw, nh) = if q == 2 { (w, h) } else { (h, w) };
        let mut layers = match q {
            1 => self.map_layers(&move |s| remap_surface(s, nw, nh, |x, y| (h - 1 - y, x))),
            2 => self.map_layers(&move |s| remap_surface(s, nw, nh, |x, y| (w - 1 - x, h - 1 - y))),
            _ => self.map_layers(&move |s| remap_surface(s, nw, nh, |x, y| (y, w - 1 - x))),
        };
        let op = motion::CanvasMap::Rotate(q, w, h);
        map_motion(&mut layers, op);
        let guides = self.meta.guides.rotated(q, w, h);
        self.commit_canvas(nw, nh, layers, guides, None, Some(op));
        Ok(())
    }

    /// Voltea el lienzo entero (todas las capas, cels y máscaras).
    pub fn flip_canvas(&mut self, horizontal: bool) -> Result<(), &'static str> {
        self.canvas_guard()?;
        let (w, h) = (self.width, self.height);
        let mut layers = if horizontal {
            self.map_layers(&move |s| remap_surface(s, w, h, |x, y| (w - 1 - x, y)))
        } else {
            self.map_layers(&move |s| remap_surface(s, w, h, |x, y| (x, h - 1 - y)))
        };
        let op = motion::CanvasMap::Flip(horizontal, w, h);
        map_motion(&mut layers, op);
        let guides = self.meta.guides.flipped(horizontal, w, h);
        self.commit_canvas(w, h, layers, guides, None, Some(op));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(d: &mut Document, x: u32, y: u32) {
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([x, y, x + 4, y + 4], true, &mut |b, st, ox, oy, a| {
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&[200, 0, 0, 255]);
                }
            }
        });
        d.after_stamp([x, y, x + 4, y + 4]);
        d.end_stroke();
    }

    fn px(d: &Document, x: u32, y: u32) -> [u8; 4] {
        d.layers[d.active].surface(d.frame).unwrap().pixel(x, y)
    }

    fn set_mask_px(s: &mut TiledSurface, x: u32, y: u32, a: u8) {
        let t = s.tile_index(x, y);
        let tile = s.tile_mut_or_create(t);
        let i = (((y % TILE) * TILE + x % TILE) * 4) as usize;
        tile[i..i + 4].copy_from_slice(&[0, 0, 0, a]);
    }

    /// Instantánea exacta: tamaño + todas las superficies de todas las capas.
    fn snap(d: &Document) -> Vec<(u32, u32, Vec<u8>)> {
        let mut v = vec![(d.width, d.height, d.composite.len().to_le_bytes().to_vec())];
        for l in &d.layers {
            if let Some(s) = &l.static_surf {
                v.push((s.w, s.h, s.to_rgba()));
            }
            for c in l.cels.values() {
                let s = c.to_hot();
                v.push((s.w, s.h, s.to_rgba()));
            }
            if let Some(s) = &l.mask {
                v.push((s.w, s.h, s.to_rgba()));
            }
        }
        v
    }

    /// Documento con estática + 2 cels + máscara.
    fn rich() -> Document {
        let mut d = Document::new(128, 96);
        d.auto_cel.length = crate::document::CelLength::OneFrame;
        d.active = 1;
        dot(&mut d, 10, 10); // cel 1 (frame 1)
        d.set_frame(2);
        dot(&mut d, 70, 40); // cel 2 (frame 2)
        d.set_frame(1);
        d.add_layer(false);
        dot(&mut d, 30, 20); // estática
        let i = d.active;
        let mut m = TiledSurface::new(128, 96);
        set_mask_px(&mut m, 5, 5, 255);
        d.layers[i].mask = Some(m);
        d
    }

    #[test]
    fn grow_center_shifts_pixels_and_undo_redo() {
        let mut d = Document::new(128, 128);
        d.active = 1;
        dot(&mut d, 10, 10);
        d.resize_canvas(256, 128, (0, 0)).unwrap();
        assert_eq!((d.width, d.height), (256, 128));
        assert_eq!(d.composite.len(), 256 * 128 * 4);
        assert_eq!(px(&d, 74, 10), [200, 0, 0, 255]);
        assert_eq!(px(&d, 10, 10)[3], 0);
        assert!(d.undo());
        assert_eq!((d.width, d.height), (128, 128));
        assert_eq!(d.composite.len(), 128 * 128 * 4);
        assert_eq!(px(&d, 10, 10), [200, 0, 0, 255]);
        assert!(d.redo());
        assert_eq!(px(&d, 74, 10), [200, 0, 0, 255]);
    }

    #[test]
    fn shrink_crops() {
        let mut d = Document::new(128, 128);
        d.active = 1;
        dot(&mut d, 10, 10);
        dot(&mut d, 100, 100);
        d.resize_canvas(64, 64, (-1, -1)).unwrap();
        assert_eq!((d.width, d.height), (64, 64));
        assert_eq!(px(&d, 11, 11), [200, 0, 0, 255]);
        assert_eq!(d.layers[1].surface(1).unwrap().w, 64);
        // Ancla abajo-derecha: se conserva el dibujo de la esquina inferior derecha.
        d.undo();
        d.resize_canvas(64, 64, (1, 1)).unwrap();
        assert_eq!(px(&d, 100 - 64 + 1, 100 - 64 + 1), [200, 0, 0, 255]);
    }

    #[test]
    fn undo_redo_restores_everything() {
        let mut d = rich();
        let before = snap(&d);
        let bytes0 = d.memory_bytes().1;
        d.resize_canvas(200, 180, (0, 0)).unwrap();
        let after = snap(&d);
        assert_ne!(before, after);
        // Cel 2 desplazado (36, 42); estática y máscara también.
        let ani = &d.layers[1];
        let c2 = ani.cels.values().nth(1).unwrap();
        assert_eq!(c2.surf().pixel(70 + 36, 40 + 42), [200, 0, 0, 255]);
        assert_eq!(d.layers[2].mask.as_ref().unwrap().pixel(5 + 36, 5 + 42)[3], 255);
        assert_eq!(d.layers[2].mask.as_ref().unwrap().pixel(0, 0)[3], 0); // área nueva = visible
        assert!(d.memory_bytes().1 > bytes0);
        assert!(d.undo());
        assert_eq!(snap(&d), before);
        assert!(d.redo());
        assert_eq!(snap(&d), after);
        assert!(d.undo());
        assert_eq!(snap(&d), before);
    }

    #[test]
    fn crop_to_selection_works() {
        let mut d = Document::new(128, 128);
        d.active = 1;
        dot(&mut d, 30, 40);
        d.select_rect([20.0, 30.0, 60.0, 70.0], false, SelectMode::New);
        d.crop_to_selection().unwrap();
        assert_eq!((d.width, d.height), (40, 40));
        assert_eq!(px(&d, 11, 11), [200, 0, 0, 255]);
        assert!(!d.has_selection());
        d.undo();
        assert_eq!((d.width, d.height), (128, 128));
        assert!(d.has_selection());
        assert_eq!(px(&d, 31, 41), [200, 0, 0, 255]);
        d.deselect();
        assert!(d.crop_to_selection().is_err());
    }

    #[test]
    fn rotate_and_flip_exact() {
        let mut d = Document::new(128, 64);
        d.active = 1;
        dot(&mut d, 10, 3);
        let orig = snap(&d);
        d.rotate_canvas(1).unwrap();
        assert_eq!((d.width, d.height), (64, 128));
        // (x, y) → (h-1-y, x) con h = 64.
        assert_eq!(px(&d, 64 - 1 - 3, 10), [200, 0, 0, 255]);
        assert_eq!(px(&d, 64 - 1 - 6, 13), [200, 0, 0, 255]);
        assert_eq!(px(&d, 3, 10)[3], 0);
        for _ in 0..3 {
            d.rotate_canvas(1).unwrap();
        }
        assert_eq!(snap(&d), orig);
        d.rotate_canvas(-1).unwrap();
        d.rotate_canvas(1).unwrap();
        assert_eq!(snap(&d), orig);
        d.flip_canvas(true).unwrap();
        assert_eq!(px(&d, 127 - 10, 3), [200, 0, 0, 255]);
        d.flip_canvas(true).unwrap();
        d.flip_canvas(false).unwrap();
        assert_eq!(px(&d, 10, 63 - 3), [200, 0, 0, 255]);
        d.undo();
        d.undo();
        d.undo();
        assert_eq!(snap(&d), orig);
    }

    #[test]
    fn rotate_all_layer_kinds() {
        let mut d = rich();
        let orig = snap(&d);
        d.rotate_canvas(3).unwrap();
        assert_eq!((d.width, d.height), (96, 128));
        // 90° antihorario: (x, y) → (y, w-1-x).
        assert_eq!(d.layers[2].mask.as_ref().unwrap().pixel(5, 128 - 1 - 5)[3], 255);
        d.rotate_canvas(1).unwrap();
        assert_eq!(snap(&d), orig);
    }

    #[test]
    fn change_resolution_scales() {
        let mut d = Document::new(128, 128);
        d.active = 1;
        for y in 0..5 {
            for x in 0..5 {
                dot(&mut d, 20 + x * 4, 20 + y * 4);
            }
        }
        d.change_resolution(256, 256, ResampleMode::Bilinear).unwrap();
        assert_eq!((d.width, d.height), (256, 256));
        assert_eq!(px(&d, 60, 60), [200, 0, 0, 255]);
        assert_eq!(px(&d, 10, 10)[3], 0);
        d.undo();
        assert_eq!((d.width, d.height), (128, 128));
        assert_eq!(px(&d, 30, 30), [200, 0, 0, 255]);
        d.change_resolution(64, 64, ResampleMode::Bicubic).unwrap();
        assert!(px(&d, 15, 15)[3] > 200);
        assert!(d.change_resolution(8, 8, ResampleMode::Bilinear).is_err());
        assert!(d.change_resolution(40001, 20, ResampleMode::Bilinear).is_err());
    }

    #[test]
    fn folders_and_paper_survive_and_guards() {
        let mut d = Document::new(128, 128);
        d.active = 1;
        dot(&mut d, 10, 10);
        d.group_active_into_folder();
        let n = d.layers.len();
        assert!(d.layers.iter().any(|l| l.folder));
        d.resize_canvas(300, 200, (0, 1)).unwrap();
        assert_eq!(d.layers.len(), n);
        assert!(d.layers.iter().any(|l| l.folder && l.static_surf.is_none() && l.cels.is_empty()));
        assert!(d.layers.iter().any(|l| l.paper.is_some()));
        d.rotate_canvas(1).unwrap();
        d.flip_canvas(true).unwrap();
        d.change_resolution(64, 64, ResampleMode::Bilinear).unwrap();
        assert_eq!(d.layers.len(), n);
        d.undo();
        d.undo();
        d.undo();
        d.undo();
        assert_eq!((d.width, d.height), (128, 128));
        // Trazo abierto → rechazado.
        d.active = d.layers.iter().position(|l| !l.folder && l.paper.is_none()).unwrap();
        d.begin_stroke().unwrap();
        assert!(d.resize_canvas(200, 200, (0, 0)).is_err());
        d.end_stroke();
    }

    #[test]
    fn aligned_translate_moves_tiles() {
        let mut d = Document::new(192, 128);
        d.active = 1;
        dot(&mut d, 70, 70);
        d.resize_canvas_offset(320, 256, 64, 64).unwrap();
        assert_eq!(px(&d, 134, 134), [200, 0, 0, 255]);
        assert_eq!(d.layers[1].surface(1).unwrap().allocated_tiles(), 1);
    }
}
