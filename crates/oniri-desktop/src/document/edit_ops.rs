//! Operaciones de edición a nivel de documento (menú Editar / Capa): portapapeles de píxeles,
//! rellenar y borrar con la selección, conversiones de color y de brillo, voltear / rotar y
//! ordenar capas. Cada operación de píxeles es UN paso de deshacer y respeta selección y
//! bloqueo de alfa (mismo patrón que `apply_filter_with`).

use super::*;

/// Caja ajustada al contenido (alfa > 0) de una superficie.
fn content_bounds(s: &TiledSurface) -> Option<Rect> {
    let mut r: Option<Rect> = None;
    for t in s.allocated_indices() {
        let tr = s.tile_rect(t);
        let tile = s.tile(t).unwrap();
        for y in tr[1]..tr[3] {
            for x in tr[0]..tr[2] {
                if tile[((((y - tr[1]) * TILE) + (x - tr[0])) * 4 + 3) as usize] > 0 {
                    r = Some(rect_union(r, [x, y, x + 1, y + 1]));
                }
            }
        }
    }
    r
}

/// Mezcla `old` → `new` con cobertura `m` (0..255).
#[inline]
fn mix(old: [u8; 4], new: [u8; 4], m: u8) -> [u8; 4] {
    if m == 255 {
        return new;
    }
    let m = m as u32;
    let mut o = [0u8; 4];
    for k in 0..4 {
        o[k] = ((old[k] as u32 * (255 - m) + new[k] as u32 * m + 127) / 255) as u8;
    }
    o
}

impl Document {
    /// Región que afectan las operaciones de relleno / color: caja de la selección o el lienzo.
    fn edit_region(&self) -> Rect {
        self.selection.as_ref().map_or([0, 0, self.width, self.height], |s| s.bounds)
    }

    /// Aplica `f(píxel_antiguo, cobertura_de_selección) -> píxel_nuevo` sobre `region` del
    /// cel/capa activo como un único paso de deshacer. `cobertura` es 255 sin selección y se
    /// pasa también cuando vale 0 (`f` decide). Con "bloquear píxeles transparentes" solo se
    /// tocan píxeles con alfa > 0 y el alfa se conserva.
    fn map_active_pixels(&mut self, region: Rect, create: bool, mut f: impl FnMut([u8; 4], u8) -> [u8; 4]) -> Result<(), &'static str> {
        let w = self.width;
        // El bloqueo de alfa no se aplica a la máscara.
        let lock = self.layers.get(self.active).is_some_and(|l| l.lock_alpha) && !self.editing_mask();
        // Solo las operaciones que pueden crear teselas (rellenar) crean contenido.
        self.begin_stroke_for(if create { StrokeIntent::Paint } else { StrokeIntent::Modify })?;
        let mask = self.selection.as_ref().map(|s| s.mask.clone());
        if let Some(mut c) = self.stroke_canvas() {
            c.for_each_chunk_mut(region, create, &mut |d, stride, ox, oy, a| {
                for y in a[1]..a[3] {
                    for x in a[0]..a[2] {
                        let i = ((y - oy) as usize * stride + (x - ox) as usize) * 4;
                        let m = mask.as_ref().map_or(255u8, |m| m[(y * w + x) as usize]);
                        let old = [d[i], d[i + 1], d[i + 2], d[i + 3]];
                        if lock && old[3] == 0 {
                            continue;
                        }
                        let mut new = f(old, m);
                        if lock {
                            new[3] = old[3];
                        }
                        if new != old {
                            d[i..i + 4].copy_from_slice(&new);
                        }
                    }
                }
            });
        }
        self.mark_dirty(region);
        self.end_stroke();
        Ok(())
    }

    // ----- Portapapeles ------------------------------------------------------

    /// Copia el contenido del cel activo dentro de la selección (ponderado por la cobertura de
    /// la selección) o, sin selección, todo su contenido. No crea paso de deshacer.
    pub fn copy_selection(&mut self) -> Result<(), &'static str> {
        let w = self.width;
        let l = self.layers.get(self.active).ok_or("No hay capa activa")?;
        if l.paper.is_some() {
            return Err("La capa de papel no se puede copiar");
        }
        let surf = l.surface(self.frame).ok_or("La capa está vacía en este frame")?;
        let content = content_bounds(surf).ok_or("La capa está vacía en este frame")?;
        let region = match &self.selection {
            Some(sel) => {
                let b = sel.bounds;
                let i = [b[0].max(content[0]), b[1].max(content[1]), b[2].min(content[2]), b[3].min(content[3])];
                if i[2] <= i[0] || i[3] <= i[1] {
                    return Err("No hay dibujo dentro de la selección");
                }
                i
            }
            None => content,
        };
        let (rw, rh) = (region[2] - region[0], region[3] - region[1]);
        let mut rgba = vec![0u8; (rw * rh * 4) as usize];
        for y in region[1]..region[3] {
            for x in region[0]..region[2] {
                let p = surf.pixel(x, y);
                let m = self.selection.as_ref().map_or(255u32, |s| s.mask[(y * w + x) as usize] as u32);
                if p[3] == 0 || m == 0 {
                    continue;
                }
                let o = (((y - region[1]) * rw + (x - region[0])) * 4) as usize;
                rgba[o..o + 3].copy_from_slice(&p[..3]);
                rgba[o + 3] = ((p[3] as u32 * m) / 255) as u8;
            }
        }
        self.clipboard = Some(Floating { rgba, w: rw, h: rh, origin: [region[0] as f32, region[1] as f32], rev: self.revision });
        Ok(())
    }

    /// Copia y borra lo copiado (con selección: dentro de ella). Un paso de deshacer.
    pub fn cut_selection(&mut self) -> Result<(), &'static str> {
        self.copy_selection()?;
        self.clear_active()
    }

    /// Contenido actual del portapapeles interno.
    pub fn clipboard_image(&self) -> Option<&Floating> {
        self.clipboard.as_ref()
    }

    /// Coloca una imagen RGBA (p. ej. del portapapeles del sistema) en el portapapeles interno,
    /// centrada en el lienzo.
    pub fn set_clipboard_image(&mut self, rgba: Vec<u8>, w: u32, h: u32) {
        if w == 0 || h == 0 || rgba.len() != (w * h * 4) as usize {
            return;
        }
        let ox = ((self.width as f32 - w as f32) * 0.5).floor();
        let oy = ((self.height as f32 - h as f32) * 0.5).floor();
        self.clipboard = Some(Floating { rgba, w, h, origin: [ox, oy], rev: self.revision });
    }

    /// Pega el portapapeles en el destino adecuado: si la capa activa es una carpeta de animación
    /// raster, pega en su cel actual (o crea uno nuevo si el frame está vacío); en caso contrario,
    /// crea una capa raster nueva llamada "Capa pegada" (dentro de la carpeta si está seleccionada)
    /// y la deja levantada para transformación flotante (`lift_for_transform`).
    ///
    /// La UI debe, tras `Ok`: comprobar `is_transforming()` y abrir el gizmo de transformación;
    /// al confirmar llamar a `commit_transform(..)` (aunque sea identidad) y al cancelar a
    /// `cancel_transform()`. Llamar de nuevo a `lift_for_transform()` es inocuo.
    pub fn paste(&mut self) -> Result<(), &'static str> {
        if self.floating.is_some() || self.stroke.is_some() {
            return Err("Hay una operación en curso");
        }
        let active_is_raster_anim = self.layers.get(self.active).is_some_and(|l| l.animated && !l.vector && !l.folder);
        if active_is_raster_anim {
            self.paste_into_animation(false)
        } else {
            self.paste_as_new_layer()
        }
    }

    /// Pega el portapapeles en el cel actual de la carpeta de animación raster activa (o crea uno
    /// si el frame está vacío).
    pub fn paste_into_current_cel(&mut self) -> Result<(), &'static str> {
        self.paste_into_animation(false)
    }

    /// Pega el portapapeles creando siempre un cel nuevo en la carpeta de animación raster activa.
    pub fn paste_into_new_cel(&mut self) -> Result<(), &'static str> {
        self.paste_into_animation(true)
    }

    /// Coloca una imagen RGBA (p. ej. importada desde archivo) centrada en el cel activo (o en uno
    /// nuevo si `force_new_cel` es `true`) sin modificar el portapapeles interno.
    pub fn place_image_into_cel(&mut self, rgba: Vec<u8>, w: u32, h: u32, force_new_cel: bool) -> Result<(), &'static str> {
        if w == 0 || h == 0 || rgba.len() != (w * h * 4) as usize {
            return Err("Imagen inválida");
        }
        let ox = ((self.width as f32 - w as f32) * 0.5).floor();
        let oy = ((self.height as f32 - h as f32) * 0.5).floor();
        let clip = Floating { rgba, w, h, origin: [ox, oy], rev: self.revision };
        self.place_floating_into_animation(clip, force_new_cel)
    }

    fn paste_into_animation(&mut self, force_new_cel: bool) -> Result<(), &'static str> {
        if self.floating.is_some() || self.stroke.is_some() {
            return Err("Hay una operación en curso");
        }
        let clip = self.clipboard.clone().ok_or("El portapapeles está vacío")?;
        self.place_floating_into_animation(clip, force_new_cel)
    }

    fn place_floating_into_animation(&mut self, clip: Floating, force_new_cel: bool) -> Result<(), &'static str> {
        if self.floating.is_some() || self.stroke.is_some() {
            return Err("Hay una operación en curso");
        }
        let (dw, dh) = (self.width, self.height);
        let (ox, oy) = (clip.origin[0].round() as i64, clip.origin[1].round() as i64);
        let region = [
            ox.max(0).min(dw as i64) as u32,
            oy.max(0).min(dh as i64) as u32,
            (ox + clip.w as i64).max(0).min(dw as i64) as u32,
            (oy + clip.h as i64).max(0).min(dh as i64) as u32,
        ];
        if region[2] <= region[0] || region[3] <= region[1] {
            return Err("El contenido queda fuera del lienzo");
        }
        if !clip.rgba.chunks_exact(4).any(|p| p[3] > 0) {
            return Err("La imagen no tiene píxeles visibles");
        }
        if !self.layers.get(self.active).is_some_and(|l| l.animated && !l.vector && !l.folder) {
            return Err("La capa activa no es una carpeta de animación raster");
        }
        self.edit_mask = false;
        if force_new_cel {
            self.begin_new_cel_stroke()?;
        } else {
            self.begin_stroke_for(StrokeIntent::Paint)?;
        }
        let rev = self.next_floating_rev();
        self.floating = Some(Floating {
            rgba: clip.rgba,
            w: clip.w,
            h: clip.h,
            origin: [ox as f32, oy as f32],
            rev,
        });
        self.mark_all_dirty();
        Ok(())
    }

    /// Pega el portapapeles como una capa nueva (raster, no animada) llamada "Capa pegada".
    /// Si la capa activa es una carpeta normal, la inserta dentro como hija superior.
    pub fn paste_as_new_layer(&mut self) -> Result<(), &'static str> {
        if self.floating.is_some() || self.stroke.is_some() {
            return Err("Hay una operación en curso");
        }
        let clip = self.clipboard.clone().ok_or("El portapapeles está vacío")?;
        let (dw, dh) = (self.width, self.height);
        let (ox, oy) = (clip.origin[0].round() as i64, clip.origin[1].round() as i64);
        let region = [
            ox.max(0).min(dw as i64) as u32,
            oy.max(0).min(dh as i64) as u32,
            (ox + clip.w as i64).max(0).min(dw as i64) as u32,
            (oy + clip.h as i64).max(0).min(dh as i64) as u32,
        ];
        if region[2] <= region[0] || region[3] <= region[1] {
            return Err("El contenido queda fuera del lienzo");
        }
        let (index, parent) = if self.layers.get(self.active).is_some_and(|l| l.folder) {
            if self.is_locked(self.active) {
                return Err("La carpeta está bloqueada");
            }
            if !self.is_shown(self.active) {
                return Err("La carpeta está oculta");
            }
            let fid = self.layers[self.active].id;
            self.layers[self.active].expanded = true;
            // Se inserta en `self.active`: la carpeta pasa a `self.active + 1` y el hijo queda
            // contiguo justo debajo de ella, preservando el invariante de `tree.rs`.
            (self.active, Some(fid))
        } else {
            self.new_layer_slot()
        };
        let mut surf = TiledSurface::new(dw, dh);
        surf.for_each_chunk_mut(region, true, &mut |d, stride, tx, ty, a| {
            for y in a[1]..a[3] {
                for x in a[0]..a[2] {
                    let si = ((((y as i64 - oy) * clip.w as i64) + (x as i64 - ox)) * 4) as usize;
                    let di = ((y - ty) as usize * stride + (x - tx) as usize) * 4;
                    d[di..di + 4].copy_from_slice(&clip.rgba[si..si + 4]);
                }
            }
        });
        for t in 0..surf.tile_count() {
            surf.compact_tile(t);
        }
        if surf.is_empty() {
            return Err("El portapapeles no tiene píxeles visibles");
        }
        let id = self.alloc_id();
        let mut layer = Layer::new(id, "Capa pegada", false);
        layer.static_surf = Some(surf);
        layer.parent = parent;
        self.layers.insert(index, layer);
        self.active = index;
        self.push_history(HistoryEntry::LayerAdded { index, layer: None });
        self.mark_all_dirty();
        // Levanta toda la capa nueva ignorando la selección actual (que se conserva).
        let sel = self.selection.take();
        let r = self.lift_for_transform();
        self.selection = sel;
        // La capa de lienzo solo recorta lo visible: el flotante lleva la imagen completa (aunque
        // se salga del lienzo) para que se pueda mover y escalar antes de confirmar.
        if r.is_ok() {
            let rev = self.next_floating_rev();
            if let Some(f) = self.floating.as_mut() {
                f.rgba = clip.rgba;
                f.w = clip.w;
                f.h = clip.h;
                f.origin = [ox as f32, oy as f32];
                f.rev = rev;
            }
        }
        r
    }

    // ----- Relleno / borrado con selección ----------------------------------

    /// Borra lo que queda fuera de la selección (parcialmente donde la cobertura es parcial).
    pub fn delete_outside_selection(&mut self) -> Result<(), &'static str> {
        if self.selection.is_none() {
            return Err("No hay selección");
        }
        let region = [0, 0, self.width, self.height];
        self.map_active_pixels(region, false, |p, m| {
            if m == 255 {
                p
            } else {
                [p[0], p[1], p[2], ((p[3] as u32 * m as u32) / 255) as u8]
            }
        })
    }

    /// Rellena la selección (o todo el lienzo) con `color`; la cobertura de la selección actúa
    /// como alfa y se compone sobre los píxeles existentes.
    pub fn fill_selection(&mut self, color: [u8; 3]) -> Result<(), &'static str> {
        let region = self.edit_region();
        self.map_active_pixels(region, true, |old, m| {
            if m == 0 {
                return old;
            }
            let sa = m as f32 / 255.0;
            let da = old[3] as f32 / 255.0;
            let oa = sa + da * (1.0 - sa);
            let mut o = [0u8; 4];
            for k in 0..3 {
                let v = (color[k] as f32 * sa + old[k] as f32 * da * (1.0 - sa)) / oa.max(1e-6);
                o[k] = v.round().clamp(0.0, 255.0) as u8;
            }
            o[3] = (oa * 255.0).round() as u8;
            o
        })
    }

    // ----- Conversiones de color ---------------------------------------------

    /// "Convertir brillo en opacidad": `alfa' = alfa · (255 − L) / 255` con L = luma Rec. 601.
    /// El blanco queda transparente y el negro conserva su alfa; el RGB no cambia.
    pub fn brightness_to_opacity(&mut self) -> Result<(), &'static str> {
        let region = self.edit_region();
        self.map_active_pixels(region, false, |p, m| {
            if p[3] == 0 {
                return p;
            }
            let l = (299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000;
            let a = (p[3] as u32 * (255 - l.min(255)) + 127) / 255;
            mix(p, [p[0], p[1], p[2], a as u8], m)
        })
    }

    /// "Convertir a color de dibujo": RGB de todo píxel no transparente = `color`, alfa intacto.
    pub fn convert_to_drawing_color(&mut self, color: [u8; 3]) -> Result<(), &'static str> {
        let region = self.edit_region();
        self.map_active_pixels(region, false, |p, m| {
            if p[3] == 0 {
                return p;
            }
            mix(p, [color[0], color[1], color[2], p[3]], m)
        })
    }

    // ----- Voltear / rotar ---------------------------------------------------

    /// Levanta el contenido, aplica `x(centro_contenido, centro_de_giro)` y confirma, todo en
    /// un paso de deshacer. El giro se hace alrededor del centro de la selección (o del
    /// lienzo si no hay) y la selección se conserva.
    fn transform_active(&mut self, make: impl FnOnce([f32; 2]) -> XForm) -> Result<(), &'static str> {
        let sel = self.selection.clone();
        let pivot = match &sel {
            Some(s) => [(s.bounds[0] + s.bounds[2]) as f32 * 0.5, (s.bounds[1] + s.bounds[3]) as f32 * 0.5],
            None => [self.width as f32 * 0.5, self.height as f32 * 0.5],
        };
        self.lift_for_transform()?;
        let f = self.floating.as_ref().ok_or("No hay contenido levantado")?;
        let c = [f.origin[0] + f.w as f32 * 0.5, f.origin[1] + f.h as f32 * 0.5];
        // v = pivote − centro del contenido; la traslación vale (I − M)·v, donde M es la parte lineal.
        let x = make([pivot[0] - c[0], pivot[1] - c[1]]);
        self.commit_transform(x, ResampleMode::Nearest);
        if sel.is_some() {
            self.selection = sel;
            self.selection_rev += 1;
        }
        Ok(())
    }

    /// Voltea la capa activa (o la selección) horizontal o verticalmente.
    pub fn flip_active(&mut self, horizontal: bool) -> Result<(), &'static str> {
        self.transform_active(|v| {
            if horizontal {
                XForm { sx: -1.0, dx: 2.0 * v[0], ..Default::default() }
            } else {
                XForm { sy: -1.0, dy: 2.0 * v[1], ..Default::default() }
            }
        })
    }

    /// Rota la capa activa (o la selección) `quarter_turns` × 90° en sentido horario
    /// (1 = 90° CW, 2 = 180°, 3 = 270°; negativos = antihorario).
    pub fn rotate_active(&mut self, quarter_turns: i32) -> Result<(), &'static str> {
        let k = quarter_turns.rem_euclid(4);
        if k == 0 {
            return Ok(());
        }
        self.transform_active(|v| {
            // R·v para giros horarios en pantalla (y hacia abajo): 90° → (−y, x).
            let rv = match k {
                1 => [-v[1], v[0]],
                2 => [-v[0], -v[1]],
                _ => [v[1], -v[0]],
            };
            XForm {
                dx: v[0] - rv[0],
                dy: v[1] - rv[1],
                rot: k as f32 * std::f32::consts::FRAC_PI_2,
                ..Default::default()
            }
        })
    }

    // ----- Capas -------------------------------------------------------------

    /// Alterna "Mostrar solo esta capa": oculta las demás (excepto el papel); al repetir
    /// restaura la visibilidad anterior (guardada por id de capa).
    pub fn show_only_active(&mut self) {
        match self.solo_restore.take() {
            Some(saved) => {
                for l in self.layers.iter_mut() {
                    if let Some((_, v)) = saved.iter().find(|(id, _)| *id == l.id) {
                        l.visible = *v;
                    }
                }
            }
            None => {
                let active = self.active;
                self.solo_restore = Some(self.layers.iter().map(|l| (l.id, l.visible)).collect());
                // Se mantienen visibles la capa activa, sus carpetas contenedoras y, si es una
                // carpeta, todo su contenido.
                let mut keep = vec![false; self.layers.len()];
                if active < keep.len() {
                    keep[active] = true;
                    let mut cur = active;
                    while let Some(p) = self.parent_index(cur) {
                        keep[p] = true;
                        cur = p;
                    }
                    for i in self.subtree_range(active) {
                        keep[i] = true;
                    }
                }
                for (i, l) in self.layers.iter_mut().enumerate() {
                    if l.paper.is_none() {
                        l.visible = keep[i];
                    }
                }
            }
        }
        self.mark_all_dirty();
    }

    /// `true` mientras "Mostrar solo esta capa" está activo.
    pub fn is_solo_active(&self) -> bool {
        self.solo_restore.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint(d: &mut Document, r: Rect, c: [u8; 4]) {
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

    fn px(d: &Document, x: u32, y: u32) -> [u8; 4] {
        d.layers[d.active].surface(d.frame).map_or([0; 4], |s| s.pixel(x, y))
    }

    const RED: [u8; 4] = [200, 0, 0, 255];

    #[test]
    fn copy_paste_creates_layer_at_same_position() {
        let mut d = Document::new(64, 64);
        d.layers[1].animated = false;
        paint(&mut d, [10, 10, 14, 14], RED);
        d.select_rect([8.0, 8.0, 20.0, 20.0], false, SelectMode::New);
        d.copy_selection().unwrap();
        d.deselect();
        let n = d.layers.len();
        d.paste().unwrap();
        assert_eq!(d.layers.len(), n + 1);
        assert_eq!(d.layers[d.active].name, "Capa pegada");
        assert!(d.is_transforming());
        assert_eq!(d.floating().unwrap().origin, [10.0, 10.0]);
        d.commit_transform(XForm::default(), ResampleMode::Nearest);
        assert_eq!(px(&d, 11, 11), RED);
        assert_eq!(px(&d, 20, 20)[3], 0);
        // La capa original conserva su dibujo.
        assert_eq!(d.layers[d.active - 1].surface(1).unwrap().pixel(11, 11), RED);
    }

    fn oversized_clip(d: &mut Document, w: u32, h: u32, c: [u8; 4]) {
        d.set_clipboard_image(c.repeat((w * h) as usize), w, h);
    }

    #[test]
    fn oversized_paste_keeps_whole_image_after_scale_and_commit() {
        let mut d = Document::new(64, 64);
        d.layers[1].animated = false;
        oversized_clip(&mut d, 100, 100, RED); // centrada: origen (-18, -18)
        let n = d.layers.len();
        d.paste().unwrap();
        let f = d.floating().unwrap();
        assert_eq!((f.w, f.h, f.origin), (100, 100, [-18.0, -18.0]));
        // Escala a la mitad alrededor del centro: ocupa [7, 57) del lienzo.
        d.commit_transform(XForm { sx: 0.5, sy: 0.5, ..XForm::default() }, ResampleMode::Nearest);
        assert!(!d.is_transforming());
        for y in 7..57 {
            for x in 7..57 {
                assert_eq!(px(&d, x, y), RED, "({x},{y})");
            }
        }
        assert_eq!(px(&d, 6, 6)[3], 0);
        assert_eq!(px(&d, 57, 57)[3], 0);
        // Deshacer la transformación (un solo paso) vuelve al pegado; deshacer el pegado la quita.
        assert!(d.undo());
        assert_eq!(px(&d, 20, 20), RED);
        assert!(d.undo());
        assert_eq!(d.layers.len(), n);
    }

    #[test]
    fn oversized_paste_cancel_keeps_clipboard_whole() {
        let mut d = Document::new(64, 64);
        d.layers[1].animated = false;
        oversized_clip(&mut d, 100, 100, RED);
        let n = d.layers.len();
        d.paste().unwrap();
        d.cancel_transform();
        assert!(!d.is_transforming());
        assert_eq!(d.layers.len(), n + 1);
        // La parte visible vuelve a su sitio y el portapapeles conserva la imagen completa.
        assert_eq!(px(&d, 0, 0), RED);
        assert_eq!(px(&d, 63, 63), RED);
        assert_eq!(d.clipboard_image().map(|c| (c.w, c.h)), Some((100, 100)));
    }

    #[test]
    fn paste_into_empty_animation_cel_commits_and_undoes_in_one_step() {
        let mut d = Document::new(64, 64);
        assert!(d.layers[d.active].animated);
        d.set_frame(3);
        d.set_clipboard_image(RED.repeat(10 * 10), 10, 10);
        let n = d.layers.len();
        d.paste().unwrap();
        assert_eq!(d.layers.len(), n);
        assert!(d.is_transforming());
        // Mientras está flotando, deshacer no muta el documento.
        assert!(!d.undo());
        d.commit_transform(XForm::default(), ResampleMode::Nearest);
        assert!(!d.is_transforming());
        assert_eq!(d.layers[d.active].cel_list().len(), 1);
        assert_eq!(px(&d, 30, 30), RED);
        // Un solo paso de deshacer elimina el cel y sus píxeles.
        assert!(d.undo());
        assert!(d.layers[d.active].cel_list().is_empty());
        assert_eq!(px(&d, 30, 30)[3], 0);
    }

    #[test]
    fn paste_into_empty_animation_cel_cancel_discards_pending_cel() {
        let mut d = Document::new(64, 64);
        d.set_frame(4);
        d.set_clipboard_image(RED.repeat(8 * 8), 8, 8);
        d.paste().unwrap();
        assert!(d.is_transforming());
        d.cancel_transform();
        assert!(!d.is_transforming());
        assert!(d.layers[d.active].cel_list().is_empty());
        assert!(!d.can_undo());
    }

    #[test]
    fn paste_into_existing_animation_cel_preserves_existing_drawing() {
        let blue = [0, 0, 255, 255];
        let mut d = Document::new(64, 64);
        paint(&mut d, [2, 2, 6, 6], blue);
        d.set_clipboard_image(RED.repeat(8 * 8), 8, 8);
        d.paste().unwrap();
        d.commit_transform(XForm::default(), ResampleMode::Nearest);
        assert_eq!(d.layers[d.active].cel_list().len(), 1);
        assert_eq!(px(&d, 3, 3), blue);
        assert_eq!(px(&d, 32, 32), RED);
        assert!(d.undo());
        assert_eq!(px(&d, 3, 3), blue);
        assert_eq!(px(&d, 32, 32)[3], 0);
    }

    #[test]
    fn paste_into_new_cel_creates_separate_cel_on_occupied_frame() {
        let blue = [0, 0, 255, 255];
        let mut d = Document::new(64, 64);
        paint(&mut d, [2, 2, 6, 6], blue);
        d.set_frame(3);
        d.set_clipboard_image(RED.repeat(8 * 8), 8, 8);
        d.paste_into_new_cel().unwrap();
        d.commit_transform(XForm::default(), ResampleMode::Nearest);
        assert_eq!(d.layers[d.active].cel_list().len(), 2);
        // Frame 1 conserva el dibujo original; frame 3 solo tiene la imagen pegada.
        assert_eq!(d.layers[d.active].surface(1).unwrap().pixel(3, 3), blue);
        assert_eq!(d.layers[d.active].surface(3).unwrap().pixel(3, 3)[3], 0);
        assert_eq!(d.layers[d.active].surface(3).unwrap().pixel(32, 32), RED);
        assert!(d.undo());
        assert_eq!(d.layers[d.active].cel_list().len(), 1);
    }

    #[test]
    fn paste_oversized_into_animation_cel_scales_and_commits() {
        let mut d = Document::new(64, 64);
        oversized_clip(&mut d, 100, 100, RED);
        d.paste().unwrap();
        let f = d.floating().unwrap();
        assert_eq!((f.w, f.h, f.origin), (100, 100, [-18.0, -18.0]));
        d.commit_transform(XForm { sx: 0.5, sy: 0.5, ..XForm::default() }, ResampleMode::Bilinear);
        assert_eq!(px(&d, 32, 32), RED);
        assert_eq!(px(&d, 2, 2)[3], 0);
    }

    #[test]
    fn paste_into_regular_folder_places_layer_inside_folder() {
        let mut d = Document::new(64, 64);
        let fi = d.add_folder();
        let fid = d.layers[fi].id;
        d.layers[fi].expanded = false;
        d.set_clipboard_image(RED.repeat(8 * 8), 8, 8);
        d.paste().unwrap();
        d.commit_transform(XForm::default(), ResampleMode::Nearest);
        assert_eq!(d.layers[d.active].name, "Capa pegada");
        assert_eq!(d.layers[d.active].parent, Some(fid));
        let new_fi = d.index_of(fid).unwrap();
        assert!(d.layers[new_fi].expanded);
        assert!(d.subtree_range(new_fi).contains(&d.active));
        assert_eq!(px(&d, 32, 32), RED);
    }

    #[test]
    fn transform_commit_with_lock_alpha_preserves_resized_pixels() {
        let mut d = Document::new(64, 64);
        paint(&mut d, [10, 10, 20, 20], RED);
        d.layers[d.active].lock_alpha = true;
        d.lift_for_transform().unwrap();
        d.commit_transform(XForm { dx: 20.0, sx: 1.5, sy: 1.5, ..XForm::default() }, ResampleMode::Nearest);
        // El contenido se movió a x≈35: no debe ser recortado por el alfa vacío previo.
        assert_eq!(px(&d, 35, 15), RED);
        assert_eq!(px(&d, 15, 15)[3], 0);
    }

    #[test]
    fn cut_and_undo() {
        let mut d = Document::new(64, 64);
        paint(&mut d, [10, 10, 14, 14], RED);
        d.cut_selection().unwrap();
        assert_eq!(px(&d, 11, 11)[3], 0);
        assert!(d.clipboard_image().is_some());
        d.undo();
        assert_eq!(px(&d, 11, 11), RED);
    }

    #[test]
    fn delete_outside() {
        let mut d = Document::new(64, 64);
        paint(&mut d, [0, 0, 64, 64], [0, 0, 0, 255]);
        d.select_rect([10.0, 10.0, 20.0, 20.0], false, SelectMode::New);
        d.delete_outside_selection().unwrap();
        assert_eq!(px(&d, 5, 5)[3], 0);
        assert_eq!(px(&d, 15, 15)[3], 255);
        d.undo();
        assert_eq!(px(&d, 5, 5)[3], 255);
    }

    #[test]
    fn fill_selection_and_undo() {
        let mut d = Document::new(64, 64);
        d.select_rect([10.0, 10.0, 20.0, 20.0], false, SelectMode::New);
        d.fill_selection([0, 255, 0]).unwrap();
        assert_eq!(px(&d, 15, 15), [0, 255, 0, 255]);
        assert_eq!(px(&d, 5, 5)[3], 0);
        d.undo();
        assert_eq!(px(&d, 15, 15)[3], 0);
    }

    #[test]
    fn brightness_to_opacity_white_and_black() {
        let mut d = Document::new(64, 64);
        paint(&mut d, [0, 0, 4, 4], [255, 255, 255, 255]);
        paint(&mut d, [10, 0, 14, 4], [0, 0, 0, 255]);
        d.brightness_to_opacity().unwrap();
        assert_eq!(px(&d, 1, 1)[3], 0);
        assert_eq!(px(&d, 11, 1)[3], 255);
    }

    #[test]
    fn convert_to_drawing_color_keeps_alpha() {
        let mut d = Document::new(64, 64);
        paint(&mut d, [0, 0, 4, 4], [10, 20, 30, 128]);
        d.convert_to_drawing_color([1, 2, 3]).unwrap();
        assert_eq!(px(&d, 1, 1), [1, 2, 3, 128]);
        assert_eq!(px(&d, 8, 8)[3], 0);
    }

    #[test]
    fn flip_horizontal_mirrors_exactly() {
        let mut d = Document::new(64, 64);
        paint(&mut d, [10, 20, 14, 24], RED);
        paint(&mut d, [10, 20, 11, 21], [0, 0, 255, 255]);
        d.flip_active(true).unwrap();
        assert_eq!(px(&d, 63 - 10, 20), [0, 0, 255, 255]);
        assert_eq!(px(&d, 63 - 13, 23), RED);
        assert_eq!(px(&d, 10, 20)[3], 0);
        d.flip_active(false).unwrap();
        assert_eq!(px(&d, 63 - 10, 63 - 20), [0, 0, 255, 255]);
        d.undo();
        assert_eq!(px(&d, 63 - 10, 20), [0, 0, 255, 255]);
    }

    #[test]
    fn rotate_quarter_turns() {
        let mut d = Document::new(64, 64);
        d.select_rect([8.0, 8.0, 40.0, 40.0], false, SelectMode::New);
        paint(&mut d, [10, 12, 18, 15], RED);
        paint(&mut d, [10, 12, 11, 13], [0, 0, 255, 255]);
        let before = d.layers[d.active].surface(1).unwrap().to_rgba();
        d.rotate_active(1).unwrap();
        // (x, y) → (47 − y, x) alrededor del centro (24, 24).
        assert_eq!(px(&d, 47 - 12, 10), [0, 0, 255, 255]);
        assert!(d.has_selection());
        for _ in 0..3 {
            d.rotate_active(1).unwrap();
        }
        // Con alfa 0 el RGB residual no cuenta.
        let norm = |v: Vec<u8>| -> Vec<u8> {
            let mut v = v;
            v.chunks_exact_mut(4).filter(|p| p[3] == 0).for_each(|p| p.fill(0));
            v
        };
        let (before, after) = (norm(before), norm(d.layers[d.active].surface(1).unwrap().to_rgba()));
        let diffs: Vec<usize> = (0..64 * 64).filter(|&i| before[i * 4..i * 4 + 4] != after[i * 4..i * 4 + 4]).take(10).collect();
        assert!(diffs.is_empty(), "{diffs:?}");
        d.rotate_active(2).unwrap();
        assert_eq!(px(&d, 47 - 10, 47 - 12), [0, 0, 255, 255]);
    }

    #[test]
    fn feather_makes_intermediate_values() {
        let mut d = Document::new(64, 64);
        d.select_rect([20.0, 20.0, 44.0, 44.0], false, SelectMode::New);
        d.feather_selection(4.0);
        let m = &d.selection().unwrap().mask;
        let edge = m[30 * 64 + 20];
        assert!(edge > 0 && edge < 255, "edge = {edge}");
        assert!(m[30 * 64 + 18] > 0);
        assert_eq!(m[32 * 64 + 32], 255);
    }

    #[test]
    fn reselect_after_deselect() {
        let mut d = Document::new(64, 64);
        d.select_rect([10.0, 10.0, 20.0, 20.0], false, SelectMode::New);
        d.deselect();
        assert!(!d.has_selection());
        assert!(d.reselect());
        assert_eq!(d.selection().unwrap().bounds, [10, 10, 20, 20]);
    }

    #[test]
    fn selection_from_layer_and_border() {
        let mut d = Document::new(64, 64);
        paint(&mut d, [10, 10, 30, 30], RED);
        d.select_from_layer(SelectMode::New).unwrap();
        assert_eq!(d.selection().unwrap().bounds, [10, 10, 30, 30]);
        d.border_selection(2);
        let m = &d.selection().unwrap().mask;
        assert_eq!(m[20 * 64 + 20], 0);
        assert_eq!(m[20 * 64 + 10], 255);
    }

    #[test]
    fn layer_order_and_solo() {
        let mut d = Document::new(64, 64);
        d.add_layer(false);
        d.add_layer(false);
        d.active = 1;
        d.move_active_to(true);
        assert_eq!(d.active, d.layers.len() - 1);
        d.move_active_to(false);
        assert_eq!(d.active, 1);
        assert!(d.layers[0].paper.is_some());
        d.show_only_active();
        assert!(d.layers[2].visible == false && d.layers[1].visible);
        d.show_only_active();
        assert!(d.layers.iter().all(|l| l.visible));
    }

    #[test]
    fn paste_into_current_cel_requires_raster_animation_layer() {
        let mut d = Document::new(64, 64);
        let img = vec![255u8; 4 * 4 * 4];
        d.set_clipboard_image(img, 4, 4);
        // Capa estática normal: debe rechazar.
        d.add_layer(false);
        assert!(d.paste_into_current_cel().is_err());
        // Capa vectorial animada: debe rechazar.
        d.add_vector_layer("VecAnim", true);
        assert!(d.paste_into_current_cel().is_err());
        // Capa de animación raster: debe aceptar y dejar flotando.
        d.add_layer(true);
        d.paste_into_current_cel().unwrap();
        assert!(d.is_transforming());
        d.commit_transform(XForm::default(), ResampleMode::Nearest);
        assert_eq!(px(&d, 32, 32), [255, 255, 255, 255]);
    }

    #[test]
    fn place_image_into_cel_places_without_overwriting_clipboard() {
        let mut d = Document::new(64, 64);
        let orig_clip = vec![10, 20, 30, 255].repeat(4);
        d.set_clipboard_image(orig_clip.clone(), 2, 2);
        d.add_layer(true);
        let img = vec![255, 0, 128, 255].repeat(16);
        d.place_image_into_cel(img, 4, 4, false).unwrap();
        assert!(d.is_transforming());
        d.commit_transform(XForm::default(), ResampleMode::Nearest);
        assert_eq!(px(&d, 32, 32), [255, 0, 128, 255]);
        let clip_after = d.clipboard_image().unwrap();
        assert_eq!(clip_after.w, 2);
        assert_eq!(clip_after.h, 2);
        assert_eq!(clip_after.rgba, orig_clip);
    }
}
