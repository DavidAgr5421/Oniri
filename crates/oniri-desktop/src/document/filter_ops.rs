//! Filtros sobre el cel/capa activo (menú Filtro), reutilizando `FilterCore`. Respetan la
//! selección y el bloqueo de alfa (pasan por `after_stamp`) y se pueden deshacer.

use super::*;
use oniri_brush_core::FilterCore;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FilterKind {
    Invert,
    BrightnessContrast { brightness: f32, contrast: f32 },
    HueSatVal { hue: f32, sat: f32, val: f32 },
    GaussianBlur { radius: f32 },
    Binarize { threshold: u8 },
    UnsharpMask { radius: f32, amount: f32, threshold: u8 },
    ExtractLineart { darkness: f32, threshold: u8 },
}

impl FilterKind {
    pub fn name(&self) -> &'static str {
        match self {
            FilterKind::Invert => "Invertir color",
            FilterKind::BrightnessContrast { .. } => "Brillo y contraste",
            FilterKind::HueSatVal { .. } => "Tono, saturación y luminosidad",
            FilterKind::GaussianBlur { .. } => "Desenfoque gaussiano",
            FilterKind::Binarize { .. } => "Binarizar",
            FilterKind::UnsharpMask { .. } => "Máscara de enfoque",
            FilterKind::ExtractLineart { .. } => "Extraer línea",
        }
    }

    /// Aplica el filtro a un búfer RGBA plano `w`×`h`.
    pub fn run(&self, rgba: &mut Vec<u8>, w: u32, h: u32) {
        match *self {
            FilterKind::Invert => FilterCore::invert_colors(rgba),
            FilterKind::BrightnessContrast { brightness, contrast } => FilterCore::adjust_brightness_contrast(rgba, brightness, contrast),
            FilterKind::HueSatVal { hue, sat, val } => FilterCore::adjust_hsv(rgba, hue, sat, val),
            FilterKind::GaussianBlur { radius } => *rgba = FilterCore::gaussian_blur(rgba, w as usize, h as usize, radius),
            FilterKind::Binarize { threshold } => FilterCore::binarize(rgba, threshold),
            FilterKind::UnsharpMask { radius, amount, threshold } => FilterCore::unsharp_mask(rgba, w as usize, h as usize, radius, amount, threshold),
            FilterKind::ExtractLineart { darkness, threshold } => FilterCore::extract_lineart_transparent(rgba, darkness, threshold),
        }
    }
}

impl Document {
    /// Aplica `kind` al cel/capa activo dentro de la selección (o a todo el lienzo).
    pub fn apply_filter(&mut self, kind: FilterKind) -> Result<(), &'static str> {
        let is_pointwise = matches!(
            kind,
            FilterKind::Invert
                | FilterKind::BrightnessContrast { .. }
                | FilterKind::HueSatVal { .. }
                | FilterKind::Binarize { .. }
                | FilterKind::ExtractLineart { .. }
        );
        if is_pointwise {
            let region = self.selection.as_ref().map_or([0, 0, self.width, self.height], |s| s.bounds);
            self.begin_stroke_for(StrokeIntent::Modify)?;
            if let Some(mut c) = self.stroke_canvas() {
                c.for_each_chunk_mut(region, false, &mut |d, stride, _ox, _oy, a| {
                    let rw = (a[2] - a[0]) as usize;
                    for y in a[1]..a[3] {
                        let start = ((y % crate::tiles::TILE) as usize * stride + (a[0] % crate::tiles::TILE) as usize) * 4;
                        let slice = &mut d[start..start + rw * 4];
                        match kind {
                            FilterKind::Invert => FilterCore::invert_colors(slice),
                            FilterKind::BrightnessContrast { brightness, contrast } => {
                                FilterCore::adjust_brightness_contrast(slice, brightness, contrast);
                            }
                            FilterKind::HueSatVal { hue, sat, val } => FilterCore::adjust_hsv(slice, hue, sat, val),
                            FilterKind::Binarize { threshold } => FilterCore::binarize(slice, threshold),
                            FilterKind::ExtractLineart { darkness, threshold } => {
                                FilterCore::extract_lineart_transparent(slice, darkness, threshold);
                            }
                            _ => unreachable!(),
                        }
                    }
                });
            }
            self.after_stamp(region);
            self.end_stroke();
            return Ok(());
        }
        self.apply_filter_with(|rgba, w, h| kind.run(rgba, w, h))
    }

    /// Variante genérica: `f` recibe el recorte RGBA de la región afectada.
    pub fn apply_filter_with(&mut self, f: impl FnOnce(&mut Vec<u8>, u32, u32)) -> Result<(), &'static str> {
        self.rewrite_region(StrokeIntent::Modify, f)
    }

    /// Como `apply_filter_with`, pero para pintar contenido nuevo (relleno de figuras): en un
    /// frame vacío crea el cel.
    pub fn paint_region_with(&mut self, f: impl FnOnce(&mut Vec<u8>, u32, u32)) -> Result<(), &'static str> {
        self.rewrite_region(StrokeIntent::Paint, f)
    }

    fn rewrite_region(&mut self, intent: StrokeIntent, f: impl FnOnce(&mut Vec<u8>, u32, u32)) -> Result<(), &'static str> {
        let region = self.selection.as_ref().map_or([0, 0, self.width, self.height], |s| s.bounds);
        let (rw, rh) = (region[2] - region[0], region[3] - region[1]);
        self.begin_stroke_for(intent)?;
        let mut crop = vec![0u8; (rw * rh * 4) as usize];
        if let Some(mut c) = self.stroke_canvas() {
            c.for_each_chunk_mut(region, false, &mut |d, stride, ox, oy, a| {
                for y in a[1]..a[3] {
                    let si = ((y - oy) as usize * stride + (a[0] - ox) as usize) * 4;
                    let di = (((y - region[1]) * rw + (a[0] - region[0])) * 4) as usize;
                    let n = ((a[2] - a[0]) * 4) as usize;
                    crop[di..di + n].copy_from_slice(&d[si..si + n]);
                }
            });
        }
        f(&mut crop, rw, rh);
        if crop.len() != (rw * rh * 4) as usize {
            self.cancel_stroke();
            return Err("El filtro devolvió un tamaño inválido");
        }
        if let Some(mut c) = self.stroke_canvas() {
            c.for_each_chunk_mut(region, true, &mut |d, stride, ox, oy, a| {
                for y in a[1]..a[3] {
                    let di = ((y - oy) as usize * stride + (a[0] - ox) as usize) * 4;
                    let si = (((y - region[1]) * rw + (a[0] - region[0])) * 4) as usize;
                    let n = ((a[2] - a[0]) * 4) as usize;
                    d[di..di + n].copy_from_slice(&crop[si..si + n]);
                }
            });
        }
        self.after_stamp(region);
        self.end_stroke();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invert_respects_selection_and_undo() {
        let mut d = Document::new(64, 64);
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([0, 0, 64, 64], true, &mut |b, st, ox, oy, a| {
            for y in a[1]..a[3] {
                for x in a[0]..a[2] {
                    let i = (((y - oy) as usize * st) + (x - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&[10, 20, 30, 255]);
                }
            }
        });
        d.after_stamp([0, 0, 64, 64]);
        d.end_stroke();
        d.select_rect([0.0, 0.0, 32.0, 64.0], false, SelectMode::New);
        d.apply_filter(FilterKind::Invert).unwrap();
        let s = d.layers[d.active].surface(1).unwrap();
        assert_eq!(s.pixel(5, 5), [245, 235, 225, 255]);
        assert_eq!(s.pixel(50, 5), [10, 20, 30, 255]);
        d.undo();
        assert_eq!(d.layers[d.active].surface(1).unwrap().pixel(5, 5), [10, 20, 30, 255]);
    }
}
