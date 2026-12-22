//! Textura del lienzo como mosaico de texturas de egui.
//!
//! La GPU limita el lado de una textura (`max_texture_side`, 8192 con egui-wgpu) y el lienzo puede
//! ser mayor. Si cabe en una sola textura se usa una única tesela sin margen y con UV `0..1`. Si
//! no, se parte en teselas de como mucho `TILE_SIDE` px, cada una con 1 px de margen copiado de sus
//! vecinas y los UV metidos hacia dentro: el filtrado lineal en las juntas lee los mismos téxeles
//! que leería una textura única (sin costuras con cualquier zoom, rotación o volteo).

use crate::document::Rect;
use eframe::egui;

/// Lado máximo (margen incluido) de cada tesela cuando el lienzo no cabe en una sola textura.
const TILE_SIDE: u32 = 4096;
const OPTIONS: egui::TextureOptions = egui::TextureOptions::LINEAR;

/// Una tesela en px de documento `[x0, y0, x1, y1)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TileLayout {
    /// Zona que la tesela dibuja en pantalla (las de todas las teselas no se solapan).
    content: Rect,
    /// Zona copiada en la textura: `content` más el margen en los lados con vecina.
    tex: Rect,
}

impl TileLayout {
    /// UV de `content` dentro de la textura.
    fn uv(&self) -> egui::Rect {
        let (c, t) = (self.content, self.tex);
        let (w, h) = ((t[2] - t[0]) as f32, (t[3] - t[1]) as f32);
        egui::Rect::from_min_max(
            egui::pos2((c[0] - t[0]) as f32 / w, (c[1] - t[1]) as f32 / h),
            egui::pos2((c[2] - t[0]) as f32 / w, (c[3] - t[1]) as f32 / h),
        )
    }

    /// Parte del rectángulo sucio que hay que re-subir a esta tesela (margen incluido).
    fn upload_rect(&self, dirty: Rect) -> Option<Rect> {
        let t = self.tex;
        let r = [dirty[0].max(t[0]), dirty[1].max(t[1]), dirty[2].min(t[2]), dirty[3].min(t[3])];
        (r[2] > r[0] && r[3] > r[1]).then_some(r)
    }
}

/// Tramos de un eje como `(contenido0, contenido1, textura0, textura1)`.
fn axis_spans(len: u32, side: u32) -> Vec<(u32, u32, u32, u32)> {
    if len <= side {
        return vec![(0, len, 0, len)];
    }
    let step = side - 2;
    (0..len.div_ceil(step))
        .map(|i| {
            let (c0, c1) = (i * step, ((i + 1) * step).min(len));
            (c0, c1, c0.saturating_sub(1), (c1 + 1).min(len))
        })
        .collect()
}

/// Reparto en teselas de un lienzo de `w`×`h` con texturas de como mucho `max_side` px por lado.
fn layout(w: u32, h: u32, max_side: u32) -> Vec<TileLayout> {
    let max_side = max_side.max(3);
    // Caso común: una sola textura.
    let side = if w <= max_side && h <= max_side { max_side } else { max_side.min(TILE_SIDE) };
    let xs = axis_spans(w, side);
    axis_spans(h, side)
        .into_iter()
        .flat_map(|(y0, y1, ty0, ty1)| {
            xs.iter().map(move |&(x0, x1, tx0, tx1)| TileLayout { content: [x0, y0, x1, y1], tex: [tx0, ty0, tx1, ty1] })
        })
        .collect()
}

/// Imagen del rectángulo `r` leída directamente de la composición RGBA (de `width` px de ancho).
fn rect_image(composite: &[u8], width: u32, r: Rect) -> egui::ColorImage {
    let (w, h) = ((r[2] - r[0]) as usize, (r[3] - r[1]) as usize);
    let mut pixels = Vec::with_capacity(w * h);
    for y in r[1] as usize..r[3] as usize {
        let at = (y * width as usize + r[0] as usize) * 4;
        pixels.extend(
            composite[at..at + w * 4].chunks_exact(4).map(|p| egui::Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3])),
        );
    }
    egui::ColorImage { size: [w, h], pixels }
}

/// La composición del lienzo en la GPU. Vacía hasta la primera subida.
#[derive(Default)]
pub(crate) struct CanvasTexture {
    size: [u32; 2],
    tiles: Vec<(TileLayout, egui::TextureHandle)>,
}

impl CanvasTexture {
    /// Libera las texturas; la siguiente subida las recrea completas.
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Tamaño de documento de las texturas actuales (`None` si no hay ninguna).
    pub(crate) fn size(&self) -> Option<[u32; 2]> {
        (!self.tiles.is_empty()).then_some(self.size)
    }

    /// Sube `dirty` desde `composite` (RGBA recto de `size` px). Sin texturas, o si cambió el
    /// tamaño, las crea completas. Devuelve los bytes subidos.
    pub(crate) fn upload(&mut self, ctx: &egui::Context, size: [u32; 2], composite: &[u8], dirty: Rect) -> usize {
        let mut texels = 0;
        if self.size() != Some(size) {
            let max_side = ctx.input(|i| i.max_texture_side).min(u32::MAX as usize) as u32;
            // Primero se sueltan las anteriores. Cada imagen mide como mucho una tesela.
            self.reset();
            self.size = size;
            self.tiles = layout(size[0], size[1], max_side)
                .into_iter()
                .map(|t| {
                    let img = rect_image(composite, size[0], t.tex);
                    texels += img.pixels.len();
                    (t, ctx.load_texture("oniri_canvas", img, OPTIONS))
                })
                .collect();
        } else {
            for (t, tex) in &mut self.tiles {
                let Some(r) = t.upload_rect(dirty) else { continue };
                let img = rect_image(composite, size[0], r);
                texels += img.pixels.len();
                if r == t.tex {
                    tex.set(img, OPTIONS);
                } else {
                    tex.set_partial([(r[0] - t.tex[0]) as usize, (r[1] - t.tex[1]) as usize], img, OPTIONS);
                }
            }
        }
        texels * 4
    }

    /// Dibuja el lienzo; `to_screen` convierte documento → pantalla (afín: zoom, giro y volteo).
    /// Omite las teselas cuya caja en pantalla queda fuera del recorte del pintor.
    pub(crate) fn paint(&self, painter: &egui::Painter, to_screen: impl Fn(egui::Pos2) -> egui::Pos2) {
        let clip = painter.clip_rect();
        for (t, tex) in &self.tiles {
            let [x0, y0, x1, y1] = t.content.map(|v| v as f32);
            // Las esquinas compartidas salen de las mismas coordenadas: no quedan rendijas.
            let corners = [egui::pos2(x0, y0), egui::pos2(x1, y0), egui::pos2(x1, y1), egui::pos2(x0, y1)].map(&to_screen);
            if !egui::Rect::from_points(&corners).intersects(clip) {
                continue;
            }
            let uv = t.uv();
            let uvs = [uv.left_top(), uv.right_top(), uv.right_bottom(), uv.left_bottom()];
            let mut mesh = egui::Mesh::with_texture(tex.id());
            for (pos, uv) in corners.into_iter().zip(uvs) {
                mesh.vertices.push(egui::epaint::Vertex { pos, uv, color: egui::Color32::WHITE });
            }
            mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
            painter.add(egui::Shape::mesh(mesh));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Las teselas cubren el lienzo sin huecos ni solapes, caben en la GPU y el margen es de 1 px
    /// exactamente en los lados con vecina.
    fn check_layout(w: u32, h: u32, max: u32) -> Vec<TileLayout> {
        let tiles = layout(w, h, max);
        let mut area = 0u64;
        for (i, t) in tiles.iter().enumerate() {
            let (c, x) = (t.content, t.tex);
            assert!(c[2] > c[0] && c[3] > c[1]);
            assert!(x[2] - x[0] <= max && x[3] - x[1] <= max, "{w}x{h}/{max}: {t:?}");
            assert_eq!(x, [c[0].saturating_sub(1), c[1].saturating_sub(1), (c[2] + 1).min(w), (c[3] + 1).min(h)]);
            area += (c[2] - c[0]) as u64 * (c[3] - c[1]) as u64;
            for o in &tiles[i + 1..] {
                let o = o.content;
                assert!(c[2] <= o[0] || o[2] <= c[0] || c[3] <= o[1] || o[3] <= c[1], "solape");
            }
        }
        assert_eq!(area, w as u64 * h as u64);
        tiles
    }

    #[test]
    fn fitting_canvas_is_one_plain_texture() {
        for (w, h, max) in [(1920, 1080, 8192), (8192, 8192, 8192), (4961, 7016, 8192), (2048, 1, 2048)] {
            let t = layout(w, h, max);
            assert_eq!(t, [TileLayout { content: [0, 0, w, h], tex: [0, 0, w, h] }]);
            assert_eq!(t[0].uv(), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)));
        }
    }

    #[test]
    fn large_canvas_tiles_cover_without_overlap() {
        // Webtoon: solo se parte el eje largo.
        assert_eq!(check_layout(1600, 40000, 8192).len(), 40000usize.div_ceil(4094));
        assert_eq!(check_layout(40000, 1600, 8192).len(), 10);
        assert_eq!(check_layout(16000, 16000, 8192).len(), 16);
        check_layout(8193, 5000, 8192);
        // Última tesela con 1 px de contenido y GPU con límite pequeño.
        check_layout(4094 * 2 + 1, 4097, 4096);
        check_layout(5000, 3000, 2048);
        check_layout(17, 11, 5);
    }

    #[test]
    fn uvs_are_inset_by_the_gutter() {
        let tiles = check_layout(10000, 100, 8192);
        assert_eq!(tiles[1], TileLayout { content: [4094, 0, 8188, 100], tex: [4093, 0, 8189, 100] });
        let uv = tiles[1].uv();
        assert_eq!((uv.min.x, uv.max.x, uv.min.y, uv.max.y), (1.0 / 4096.0, 4095.0 / 4096.0, 0.0, 1.0));
        // En los bordes del lienzo no hay margen.
        assert_eq!(tiles[0].uv().min.x, 0.0);
        assert_eq!(tiles[2].uv().max.x, 1.0);
    }

    #[test]
    fn dirty_rect_reaches_neighbour_gutters() {
        let tiles = layout(10000, 100, 8192);
        let split = |d: Rect| tiles.iter().map(|t| t.upload_rect(d)).collect::<Vec<_>>();
        // Interior de una tesela.
        assert_eq!(split([10, 10, 20, 20]), [Some([10, 10, 20, 20]), None, None]);
        // Último px de contenido de la primera: también es el margen de la segunda.
        assert_eq!(split([4093, 0, 4094, 1]), [Some([4093, 0, 4094, 1]), Some([4093, 0, 4094, 1]), None]);
        // Primer px de contenido de la segunda: también es el margen de la primera.
        assert_eq!(split([4094, 0, 4095, 1]), [Some([4094, 0, 4095, 1]), Some([4094, 0, 4095, 1]), None]);
        // A caballo de una junta.
        assert_eq!(split([8000, 5, 8300, 9]), [None, Some([8000, 5, 8189, 9]), Some([8187, 5, 8300, 9])]);
    }

    /// Aplica las subidas de egui a copias en memoria y comprueba que cada textura (margen
    /// incluido) acaba igual que su zona de la composición.
    #[test]
    fn uploads_keep_textures_in_sync() {
        use std::collections::HashMap;
        let (w, h) = (23u32, 14u32);
        let mut comp: Vec<u8> = (0..w * h * 4).map(|i| if i % 4 == 3 { 255 } else { (i % 251) as u8 }).collect();
        let ctx = egui::Context::default();
        let mut gpu: HashMap<egui::TextureId, egui::ColorImage> = HashMap::new();
        let flush = |ctx: &egui::Context, gpu: &mut HashMap<egui::TextureId, egui::ColorImage>| {
            for (id, delta) in ctx.tex_manager().write().take_delta().set {
                let egui::ImageData::Color(img) = delta.image else { continue };
                match delta.pos {
                    None => {
                        gpu.insert(id, (*img).clone());
                    }
                    Some([px, py]) => {
                        let dst = gpu.get_mut(&id).unwrap();
                        for y in 0..img.height() {
                            for x in 0..img.width() {
                                dst.pixels[(py + y) * dst.size[0] + px + x] = img.pixels[y * img.width() + x];
                            }
                        }
                    }
                }
            }
        };
        let mut tex = CanvasTexture::default();
        // El contexto sin ventana informa 2048: se fuerza el reparto en teselas pequeñas.
        tex.size = [w, h];
        tex.tiles = layout(w, h, 8)
            .into_iter()
            .map(|t| (t, ctx.load_texture("t", rect_image(&comp, w, t.tex), OPTIONS)))
            .collect();
        assert!(tex.tiles.len() > 4);
        flush(&ctx, &mut gpu);
        for dirty in [[5, 5, 6, 6], [6, 0, 13, 14], [0, 11, 23, 12], [22, 13, 23, 14]] {
            for y in dirty[1]..dirty[3] {
                for x in dirty[0]..dirty[2] {
                    let at = ((y * w + x) * 4) as usize;
                    comp[at] = comp[at].wrapping_add(97);
                }
            }
            assert!(tex.upload(&ctx, [w, h], &comp, dirty) > 0);
            flush(&ctx, &mut gpu);
            for (t, handle) in &tex.tiles {
                assert_eq!(gpu[&handle.id()], rect_image(&comp, w, t.tex), "{dirty:?} {t:?}");
            }
        }
        // Cambiar de tamaño recrea las texturas; `reset` las suelta.
        assert_eq!(tex.upload(&ctx, [4, 4], &comp[..64], [0, 0, 1, 1]), 64);
        assert_eq!(tex.size(), Some([4, 4]));
        tex.reset();
        assert_eq!(tex.size(), None);
    }
}
