//! Selección: máscara 0..255 del tamaño del documento que limita pincel, relleno, filtros y
//! borrado (se aplica en `after_stamp`). Modos como en Clip Studio: nueva, añadir, restar,
//! intersecar. Todos los cambios se pueden deshacer.

use super::*;
use oniri_brush_core::SelectionCore;

#[derive(Clone, Debug)]
pub struct Selection {
    /// Cobertura por píxel (0 = fuera, 255 = dentro), `width * height`.
    pub mask: Vec<u8>,
    /// Caja que contiene todos los píxeles > 0.
    pub bounds: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectMode {
    New,
    Add,
    Subtract,
    Intersect,
}

impl SelectMode {
    pub const ALL: [SelectMode; 4] = [SelectMode::New, SelectMode::Add, SelectMode::Subtract, SelectMode::Intersect];
    pub fn name(&self) -> &'static str {
        match self {
            SelectMode::New => "Nueva selección",
            SelectMode::Add => "Añadir",
            SelectMode::Subtract => "Restar",
            SelectMode::Intersect => "Intersecar",
        }
    }
}

fn mask_bounds(mask: &[u8], w: u32, h: u32) -> Option<Rect> {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    for y in 0..h {
        let row = &mask[(y * w) as usize..((y + 1) * w) as usize];
        if let Some(first) = row.iter().position(|&m| m > 0) {
            let last = row.iter().rposition(|&m| m > 0).unwrap();
            x0 = x0.min(first as u32);
            x1 = x1.max(last as u32 + 1);
            y0 = y0.min(y);
            y1 = y + 1;
        }
    }
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
}

/// Desenfoque de caja horizontal con radio `r` (fuera de la ventana = 0).
fn box_blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as u32;
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let out = &mut dst[y * w..(y + 1) * w];
        let mut acc: u32 = row.iter().take(r + 1).map(|&v| v as u32).sum();
        for x in 0..w {
            out[x] = ((acc + n / 2) / n) as u8;
            if x + r + 1 < w {
                acc += row[x + r + 1] as u32;
            }
            if x >= r {
                acc -= row[x - r] as u32;
            }
        }
    }
}

/// Desenfoque de caja vertical con radio `r` (fuera de la ventana = 0).
fn box_blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let n = (2 * r + 1) as u32;
    for x in 0..w {
        let mut acc: u32 = (0..=r.min(h - 1)).map(|y| src[y * w + x] as u32).sum();
        for y in 0..h {
            dst[y * w + x] = ((acc + n / 2) / n) as u8;
            if y + r + 1 < h {
                acc += src[(y + r + 1) * w + x] as u32;
            }
            if y >= r {
                acc -= src[(y - r) * w + x] as u32;
            }
        }
    }
}

/// Cobertura (0..255, `w*h`) de un polígono cerrado (par-impar) con 4× supermuestreo vertical.
pub(crate) fn polygon_mask(w: u32, h: u32, pts: &[[f32; 2]]) -> Option<Vec<u8>> {
    if pts.len() < 3 {
        return None;
    }
    let mut mask = vec![0u8; (w * h) as usize];
    let miny = pts.iter().map(|p| p[1]).fold(f32::MAX, f32::min).floor().max(0.0) as u32;
    let maxy = pts.iter().map(|p| p[1]).fold(f32::MIN, f32::max).ceil().min(h as f32) as u32;
    let mut xs: Vec<f32> = Vec::new();
    let mut acc = vec![0f32; w as usize];
    const SS: u32 = 4;
    for y in miny..maxy {
        acc.iter_mut().for_each(|a| *a = 0.0);
        for sub in 0..SS {
            let sy = y as f32 + (sub as f32 + 0.5) / SS as f32;
            xs.clear();
            for i in 0..pts.len() {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                if (a[1] <= sy && b[1] > sy) || (b[1] <= sy && a[1] > sy) {
                    xs.push(a[0] + (sy - a[1]) / (b[1] - a[1]) * (b[0] - a[0]));
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            for pair in xs.chunks_exact(2) {
                // Cobertura horizontal exacta de los extremos del tramo.
                let (s, e) = (pair[0].max(0.0), pair[1].min(w as f32));
                if e <= s {
                    continue;
                }
                let (xs0, xe0) = (s.floor() as usize, (e.ceil() as usize).min(w as usize));
                for x in xs0..xe0 {
                    let cover = (e.min(x as f32 + 1.0) - s.max(x as f32)).clamp(0.0, 1.0);
                    acc[x] += cover;
                }
            }
        }
        for x in 0..w as usize {
            if acc[x] > 0.0 {
                mask[y as usize * w as usize + x] = (acc[x] * 255.0 / SS as f32).round().min(255.0) as u8;
            }
        }
    }
    Some(mask)
}

impl Document {
    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    pub fn has_selection(&self) -> bool {
        self.selection.is_some()
    }

    fn set_selection(&mut self, next: Option<Selection>) {
        let before = self.selection.take();
        // Al deseleccionar se recuerda la selección para "Reseleccionar".
        if next.is_none() && before.is_some() {
            self.last_selection = before.clone();
        }
        let before_packed = before.as_ref().map(PackedSelection::pack);
        let after_packed = next.as_ref().map(PackedSelection::pack);
        self.selection = next;
        self.selection_rev += 1;
        self.push_history(HistoryEntry::Selection { before: before_packed, after: after_packed });
    }

    /// Combina `shape` (máscara w*h 0..255) con la selección actual según `mode`.
    pub fn apply_selection_mask(&mut self, shape: Vec<u8>, mode: SelectMode) {
        let (w, h) = (self.width, self.height);
        let mut mask = match (&self.selection, mode) {
            (_, SelectMode::New) | (None, SelectMode::Add) => shape,
            (None, SelectMode::Subtract) | (None, SelectMode::Intersect) => return,
            (Some(cur), m) => {
                let mut out = cur.mask.clone();
                for (o, s) in out.iter_mut().zip(shape.iter()) {
                    let (a, b) = (*o as u32, *s as u32);
                    *o = match m {
                        SelectMode::Add => a.max(b),
                        SelectMode::Subtract => a * (255 - b) / 255,
                        _ => a.min(b),
                    } as u8;
                }
                out
            }
        };
        match mask_bounds(&mask, w, h) {
            Some(bounds) => {
                mask.shrink_to_fit();
                self.set_selection(Some(Selection { mask, bounds }));
            }
            None => self.set_selection(None),
        }
    }

    /// Rectángulo o elipse (con antialias en el borde de la elipse).
    pub fn select_rect(&mut self, r: [f32; 4], ellipse: bool, mode: SelectMode) {
        let (w, h) = (self.width, self.height);
        let (x0, y0, x1, y1) = (r[0].min(r[2]), r[1].min(r[3]), r[0].max(r[2]), r[1].max(r[3]));
        let mut mask = vec![0u8; (w * h) as usize];
        let (cx, cy, rx, ry) = ((x0 + x1) * 0.5, (y0 + y1) * 0.5, ((x1 - x0) * 0.5).max(0.5), ((y1 - y0) * 0.5).max(0.5));
        let ys = (y0.floor().max(0.0) as u32)..(y1.ceil().min(h as f32) as u32);
        for y in ys {
            for x in (x0.floor().max(0.0) as u32)..(x1.ceil().min(w as f32) as u32) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let m = if ellipse {
                    // Distancia con signo aproximada al borde de la elipse (en px) → antialias de 1 px.
                    let nx = (px - cx) / rx;
                    let ny = (py - cy) / ry;
                    let d = (nx * nx + ny * ny).sqrt();
                    ((1.0 - d) * rx.min(ry) + 0.5).clamp(0.0, 1.0)
                } else if px >= x0 && px <= x1 && py >= y0 && py <= y1 {
                    1.0
                } else {
                    0.0
                };
                mask[(y * w + x) as usize] = (m * 255.0) as u8;
            }
        }
        self.apply_selection_mask(mask, mode);
    }

    /// Lazo / polilínea: polígono cerrado (regla par-impar) con 4× supermuestreo vertical.
    pub fn select_polygon(&mut self, pts: &[[f32; 2]], mode: SelectMode) {
        if let Some(mask) = polygon_mask(self.width, self.height, pts) {
            self.apply_selection_mask(mask, mode);
        }
    }

    /// Selección automática (varita mágica) sobre la imagen de referencia elegida.
    pub fn select_magic(&mut self, x: f32, y: f32, tolerance: f32, reference: FillReference, contiguous: bool, mode: SelectMode) {
        let (w, h) = (self.width, self.height);
        if x < 0.0 || y < 0.0 || x >= w as f32 || y >= h as f32 {
            return;
        }
        let rgba = self.reference_rgba(reference, true);
        let out = SelectionCore::magic_wand_selection(&rgba, w, h, x as u32, y as u32, tolerance, contiguous, true);
        let mask: Vec<u8> = out.chunks_exact(4).map(|p| p[3]).collect();
        self.apply_selection_mask(mask, mode);
    }

    pub fn select_all(&mut self) {
        let n = (self.width * self.height) as usize;
        self.apply_selection_mask(vec![255u8; n], SelectMode::New);
    }

    pub fn deselect(&mut self) {
        if self.selection.is_some() {
            self.set_selection(None);
        }
    }

    pub fn invert_selection(&mut self) {
        let n = (self.width * self.height) as usize;
        let inv: Vec<u8> = match &self.selection {
            Some(s) => s.mask.iter().map(|m| 255 - m).collect(),
            None => vec![255u8; n],
        };
        self.apply_selection_mask(inv, SelectMode::New);
    }

    /// Expande (`px > 0`) o contrae (`px < 0`) la selección.
    pub fn grow_selection(&mut self, px: i32) {
        let Some(sel) = &self.selection else { return };
        let (w, h) = (self.width, self.height);
        let bin: Vec<u8> = sel.mask.iter().map(|&m| (m >= 128) as u8).collect();
        let mut core = oniri_brush_core::SmartFillCore::new();
        let out = if px >= 0 { core.dilate_binary_mask(&bin, w, h, px) } else { core.erode_binary_mask(&bin, w, h, -px) };
        let mask: Vec<u8> = out.iter().map(|&m| if m > 0 { 255 } else { 0 }).collect();
        self.apply_selection_mask(mask, SelectMode::New);
    }

    /// "Reseleccionar": recupera la última selección descartada. Devuelve `false` si no hay.
    pub fn reselect(&mut self) -> bool {
        if self.selection.is_some() {
            return false;
        }
        match self.last_selection.clone() {
            Some(s) => {
                self.set_selection(Some(s));
                true
            }
            None => false,
        }
    }

    /// Suaviza el borde de la selección (desenfoque separable de 3 pasadas de caja ≈ gaussiano).
    /// `radius` en px: la transición mide aproximadamente `radius` px a cada lado del borde.
    pub fn feather_selection(&mut self, radius: f32) {
        let Some(sel) = &self.selection else { return };
        if radius < 0.5 {
            return;
        }
        let (w, h) = (self.width, self.height);
        let b = ((radius * 0.5).round() as u32).max(1);
        let pad = 3 * b + 1;
        let bd = sel.bounds;
        let win = [bd[0].saturating_sub(pad), bd[1].saturating_sub(pad), (bd[2] + pad).min(w), (bd[3] + pad).min(h)];
        let (ww, wh) = ((win[2] - win[0]) as usize, (win[3] - win[1]) as usize);
        let mut buf = vec![0u8; ww * wh];
        for y in 0..wh {
            let s = (win[1] as usize + y) * w as usize + win[0] as usize;
            buf[y * ww..(y + 1) * ww].copy_from_slice(&sel.mask[s..s + ww]);
        }
        let mut tmp = vec![0u8; ww * wh];
        for _ in 0..3 {
            box_blur_h(&buf, &mut tmp, ww, wh, b as usize);
            box_blur_v(&tmp, &mut buf, ww, wh, b as usize);
        }
        let mut mask = vec![0u8; (w * h) as usize];
        for y in 0..wh {
            let d = (win[1] as usize + y) * w as usize + win[0] as usize;
            mask[d..d + ww].copy_from_slice(&buf[y * ww..(y + 1) * ww]);
        }
        self.apply_selection_mask(mask, SelectMode::New);
    }

    /// "Selección desde capa": el alfa del cel/capa activo pasa a ser la selección.
    pub fn select_from_layer(&mut self, mode: SelectMode) -> Result<(), &'static str> {
        let (w, h, frame) = (self.width, self.height, self.frame);
        let l = self.layers.get(self.active).ok_or("No hay capa activa")?;
        if l.paper.is_some() {
            return Err("La capa de papel no tiene píxeles");
        }
        let surf = l.surface(frame).ok_or("La capa está vacía en este frame")?;
        let mut mask = vec![0u8; (w * h) as usize];
        for t in surf.allocated_indices() {
            let r = surf.tile_rect(t);
            let tile = surf.tile(t).unwrap();
            for y in r[1]..r[3] {
                for x in r[0]..r[2] {
                    mask[(y * w + x) as usize] = tile[((((y - r[1]) * TILE) + (x - r[0])) * 4 + 3) as usize];
                }
            }
        }
        // La selección es lo que se ve: la máscara de capa recorta el alfa.
        if let Some(m) = l.mask.as_ref().filter(|_| l.mask_enabled) {
            for t in m.allocated_indices() {
                let r = m.tile_rect(t);
                let tile = m.tile(t).unwrap();
                for y in r[1]..r[3] {
                    for x in r[0]..r[2] {
                        let hide = tile[((((y - r[1]) * TILE) + (x - r[0])) * 4 + 3) as usize] as u32;
                        let p = &mut mask[(y * w + x) as usize];
                        *p = ((*p as u32 * (255 - hide) + 127) / 255) as u8;
                    }
                }
            }
        }
        if mask.iter().all(|&m| m == 0) {
            return Err("La capa está vacía en este frame");
        }
        self.apply_selection_mask(mask, mode);
        Ok(())
    }

    /// "Borde de selección": anillo de `width` px a cada lado del contorno (dilatar − contraer).
    pub fn border_selection(&mut self, width: i32) {
        let Some(sel) = &self.selection else { return };
        let (w, h) = (self.width, self.height);
        let width = width.max(1);
        let bin: Vec<u8> = sel.mask.iter().map(|&m| (m >= 128) as u8).collect();
        let mut core = oniri_brush_core::SmartFillCore::new();
        let dil = core.dilate_binary_mask(&bin, w, h, width);
        let ero = core.erode_binary_mask(&bin, w, h, width);
        let mask: Vec<u8> = dil.iter().zip(ero.iter()).map(|(&d, &e)| if d > 0 && e == 0 { 255 } else { 0 }).collect();
        self.apply_selection_mask(mask, SelectMode::New);
    }

    /// Segmentos del contorno para las "hormigas" (x0,y0,x1,y1 en px de documento).
    pub fn selection_outline(&self) -> Vec<f32> {
        let Some(sel) = &self.selection else { return Vec::new() };
        let b = sel.bounds;
        let bin: Vec<u8> = sel.mask.iter().map(|&m| if m >= 128 { 255 } else { 0 }).collect();
        SelectionCore::extract_boundary_segments(&bin, self.width, self.height, b[0] as i32, b[1] as i32, b[2] as i32, b[3] as i32, false)
    }
}

/// Estampa una cápsula (segmento `a`–`b` con radio `r`, borde antialias de 1 px) en `stroke`
/// (cobertura `w*h`) combinando con máximo. Devuelve el rectángulo tocado.
pub(crate) fn stamp_capsule(stroke: &mut [u8], w: u32, h: u32, a: [f32; 2], b: [f32; 2], r: f32) -> Option<Rect> {
    let pad = r + 1.5;
    let x0 = (a[0].min(b[0]) - pad).floor().max(0.0) as u32;
    let y0 = (a[1].min(b[1]) - pad).floor().max(0.0) as u32;
    let x1 = ((a[0].max(b[0]) + pad).ceil().max(0.0) as u32).min(w);
    let y1 = ((a[1].max(b[1]) + pad).ceil().max(0.0) as u32).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    for y in y0..y1 {
        let py = y as f32 + 0.5;
        for x in x0..x1 {
            let px = x as f32 + 0.5;
            let t = if l2 > 1e-6 { (((px - a[0]) * dx + (py - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
            let (cx, cy) = (a[0] + dx * t, a[1] + dy * t);
            let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
            let c = ((r - d + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            if c > 0 {
                let o = &mut stroke[(y * w + x) as usize];
                *o = (*o).max(c);
            }
        }
    }
    Some([x0, y0, x1, y1])
}

/// Sesión del "Pincel de selección" / "Borrar selección": acumula el trazo y actualiza la
/// selección en vivo; el historial recibe una sola entrada al terminar.
pub struct SelPenSession {
    base: Option<Selection>,
    stroke: Vec<u8>,
    erase: bool,
    radius: f32,
    last: Option<[f32; 2]>,
}

impl Document {
    /// Empieza un trazo de selección. `None` si no hay nada que borrar.
    pub fn sel_pen_begin(&mut self, erase: bool, radius: f32) -> Option<SelPenSession> {
        if erase && self.selection.is_none() {
            return None;
        }
        let n = (self.width * self.height) as usize;
        let base = self.selection.clone();
        if self.selection.is_none() {
            self.selection = Some(Selection { mask: vec![0u8; n], bounds: [0, 0, 0, 0] });
        }
        Some(SelPenSession { base, stroke: vec![0u8; n], erase, radius: radius.max(0.5), last: None })
    }

    /// Añade un punto al trazo (coordenadas de documento) y refresca la máscara en vivo.
    pub fn sel_pen_move(&mut self, s: &mut SelPenSession, p: [f32; 2]) {
        let (w, h) = (self.width, self.height);
        let from = s.last.unwrap_or(p);
        s.last = Some(p);
        let Some(r) = stamp_capsule(&mut s.stroke, w, h, from, p, s.radius) else { return };
        let Some(sel) = self.selection.as_mut() else { return };
        for y in r[1]..r[3] {
            for x in r[0]..r[2] {
                let i = (y * w + x) as usize;
                let st = s.stroke[i] as u32;
                if st == 0 {
                    continue;
                }
                let b = s.base.as_ref().map_or(0, |b| b.mask[i]) as u32;
                sel.mask[i] = if s.erase { (b * (255 - st) / 255) as u8 } else { b.max(st) as u8 };
            }
        }
        if !s.erase {
            let bd = &mut sel.bounds;
            if bd[2] <= bd[0] {
                *bd = r;
            } else {
                *bd = [bd[0].min(r[0]), bd[1].min(r[1]), bd[2].max(r[2]), bd[3].max(r[3])];
            }
        }
        self.selection_rev += 1;
    }

    /// Cierra el trazo: recalcula la caja y registra un único paso de historial.
    pub fn sel_pen_end(&mut self, s: SelPenSession) {
        let (w, h) = (self.width, self.height);
        let live = self.selection.take();
        self.selection = s.base;
        let mask = live.map(|l| l.mask).unwrap_or_default();
        if mask.len() == (w * h) as usize && mask_bounds(&mask, w, h).is_some() {
            self.apply_selection_mask(mask, SelectMode::New);
        } else {
            self.deselect();
        }
        self.selection_rev += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_limits_brush_and_modes() {
        let mut d = Document::new(64, 64);
        d.select_rect([10.0, 10.0, 20.0, 20.0], false, SelectMode::New);
        d.select_rect([15.0, 15.0, 30.0, 30.0], false, SelectMode::Add);
        assert_eq!(d.selection().unwrap().bounds, [10, 10, 30, 30]);
        // Pintar todo el lienzo: solo queda tinta dentro de la selección.
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([0, 0, 64, 64], true, &mut |buf, stride, ox, oy, a| {
            for y in a[1]..a[3] {
                for x in a[0]..a[2] {
                    let i = (((y - oy) as usize * stride) + (x - ox) as usize) * 4;
                    buf[i..i + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        });
        d.after_stamp([0, 0, 64, 64]);
        d.end_stroke();
        let s = d.layers[d.active].surface(1).unwrap();
        assert_eq!(s.pixel(12, 12)[3], 255);
        assert_eq!(s.pixel(5, 5)[3], 0);
        assert_eq!(s.pixel(25, 25)[3], 255);
        // Restar y deshacer.
        d.select_rect([0.0, 0.0, 64.0, 64.0], false, SelectMode::Subtract);
        assert!(!d.has_selection());
        d.undo();
        assert!(d.has_selection());
    }

    #[test]
    fn lasso_and_outline() {
        let mut d = Document::new(100, 100);
        d.select_polygon(&[[10.0, 10.0], [90.0, 10.0], [50.0, 90.0]], SelectMode::New);
        let sel = d.selection().unwrap();
        assert_eq!(sel.mask[(30 * 100 + 50) as usize], 255);
        assert_eq!(sel.mask[(5 * 100 + 5) as usize], 0);
        assert!(!d.selection_outline().is_empty());
        d.invert_selection();
        assert_eq!(d.selection().unwrap().mask[(5 * 100 + 5) as usize], 255);
    }

    #[test]
    fn selection_pen_adds_aa_disk_and_undo() {
        let mut d = Document::new(64, 64);
        let mut s = d.sel_pen_begin(false, 5.0).unwrap();
        d.sel_pen_move(&mut s, [30.0, 30.0]);
        d.sel_pen_move(&mut s, [40.0, 30.0]);
        // En vivo ya hay selección.
        assert!(d.has_selection());
        d.sel_pen_end(s);
        let sel = d.selection().unwrap();
        assert_eq!(sel.mask[30 * 64 + 35], 255);
        assert_eq!(sel.mask[10 * 64 + 10], 0);
        // Borde con antialias: algún valor intermedio.
        assert!(sel.mask.iter().any(|&m| m > 0 && m < 255));
        assert!(sel.bounds[0] <= 25 && sel.bounds[2] >= 45);
        d.undo();
        assert!(!d.has_selection());
        d.redo();
        assert!(d.has_selection());
    }

    #[test]
    fn selection_pen_erase() {
        let mut d = Document::new(64, 64);
        d.select_rect([10.0, 10.0, 50.0, 50.0], false, SelectMode::New);
        let mut s = d.sel_pen_begin(true, 6.0).unwrap();
        d.sel_pen_move(&mut s, [30.0, 30.0]);
        assert_eq!(d.selection().unwrap().mask[30 * 64 + 30], 0);
        d.sel_pen_end(s);
        let sel = d.selection().unwrap();
        assert_eq!(sel.mask[30 * 64 + 30], 0);
        assert_eq!(sel.mask[15 * 64 + 15], 255);
        d.undo();
        assert_eq!(d.selection().unwrap().mask[30 * 64 + 30], 255);
        // Sin selección no hay nada que borrar.
        let mut e = Document::new(8, 8);
        assert!(e.sel_pen_begin(true, 3.0).is_none());
    }
}
