//! Cel de animación con almacenamiento "caliente" (superficie normal) o "frío" (comprimida LZ4),
//! y gestión de residencia (LRU con presupuesto) en `Document`.
//!
//! Una animación grande (cientos de cels a resolución completa) no cabe en RAM sin comprimir.
//! Los cels que no se ven en el frame actual se empaquetan (lossless, bit-exacto); solo el
//! conjunto de trabajo (cels expuestos en el frame actual, vecinos del papel cebolla, el que se
//! edita) y los usados más recientemente permanecen descomprimidos, hasta `cel_budget_bytes`.
//!
//! Invariantes:
//! * `hot` o `packed` (o ambos) está presente. Si están los dos, `packed` es una copia
//!   idéntica de `hot` ("caché limpia"): evictar un cel sin tocar no cuesta nada.
//! * Todo acceso mutable (`surf_mut`) descarta la caché empaquetada y la miniatura.
//! * `surf()` (lectura sin copia) exige un cel caliente y entra en pánico si está frío: los sitios
//!   de llamada usan `to_hot()` (copia temporal) o dependen de `Document::ensure_resident`.

use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::{Document, Layer};
use crate::tiles::{PackedSurface, TiledSurface};

/// Miniatura cacheada: (ancho doc, alto doc, tw, th) → RGBA.
type ThumbKey = (u32, u32, u32, u32);

#[derive(Default)]
struct ThumbCache(Mutex<Option<(ThumbKey, Arc<Vec<u8>>)>>);

impl Clone for ThumbCache {
    fn clone(&self) -> Self {
        // El clon recalcula su miniatura (las copias de cels se editan por separado).
        ThumbCache::default()
    }
}

impl std::fmt::Debug for ThumbCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ThumbCache")
    }
}

/// Siguiente número de serie de dibujo (único mientras dure el programa).
fn next_serial() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Cel de animación: un dibujo con nombre que puede exponerse durante varios frames.
#[derive(Clone, Debug)]
pub struct Cel {
    pub name: String,
    /// Identidad del dibujo: los clones (historial, portapapeles) la conservan. Los ids de cel
    /// se pueden repetir tras deshacer; esto no. No se guarda en el proyecto.
    serial: u64,
    /// Versión del contenido: número único nuevo cada vez que se pide la superficie para
    /// escribir. Clave de las cachés derivadas (mesa de luz). No se guarda.
    ver: u64,
    hot: Option<TiledSurface>,
    packed: Option<PackedSurface>,
    /// Último "tick" de residencia en que fue necesario (LRU).
    stamp: u64,
    thumb: ThumbCache,
    /// Datos vectoriales si el cel pertenece a una capa vectorial (siempre pequeños en RAM).
    vector: Option<super::vector::VectorDrawing>,
}

impl Cel {
    /// Cel caliente nuevo.
    pub fn new(name: String, surf: TiledSurface) -> Self {
        Self { name, serial: next_serial(), ver: next_serial(), hot: Some(surf), packed: None, stamp: 0, thumb: ThumbCache::default(), vector: None }
    }

    /// Cel frío (ya comprimido).
    pub fn from_packed(name: String, packed: PackedSurface) -> Self {
        Self { name, serial: next_serial(), ver: next_serial(), hot: None, packed: Some(packed), stamp: 0, thumb: ThumbCache::default(), vector: None }
    }

    pub fn vector(&self) -> Option<&super::vector::VectorDrawing> {
        self.vector.as_ref()
    }

    pub fn vector_mut(&mut self) -> Option<&mut super::vector::VectorDrawing> {
        self.vector.as_mut()
    }

    pub fn set_vector(&mut self, v: Option<super::vector::VectorDrawing>) {
        self.vector = v;
        self.ver = next_serial();
        *self.thumb.0.get_mut().unwrap() = None;
    }

    pub(super) fn serial(&self) -> u64 {
        self.serial
    }

    /// Este cel pasa a ser un dibujo distinto de aquel del que se clonó.
    pub(super) fn renew_serial(&mut self) {
        self.serial = next_serial();
    }

    /// Este cel sigue siendo el dibujo `of` (transformado).
    pub(super) fn keep_serial(&mut self, of: &Cel) {
        self.serial = of.serial;
    }

    #[inline]
    pub fn ver(&self) -> u64 {
        self.ver
    }

    #[inline]
    pub fn is_hot(&self) -> bool {
        self.hot.is_some()
    }

    #[inline]
    pub(crate) fn packed(&self) -> Option<&PackedSurface> {
        self.packed.as_ref()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        match (&self.hot, &self.packed) {
            (Some(s), _) => s.is_empty(),
            (None, Some(p)) => p.is_empty(),
            (None, None) => true,
        }
    }

    /// Superficie sin copia. **Exige cel caliente** (ver invariantes).
    #[inline]
    pub fn surf(&self) -> &TiledSurface {
        self.hot.as_ref().expect("cel frío: usar to_hot() o Document::ensure_resident()")
    }

    /// Superficie mutable. Si estaba fría la descomprime; descarta la copia empaquetada y la miniatura.
    pub fn surf_mut(&mut self) -> &mut TiledSurface {
        self.make_hot();
        self.packed = None;
        self.ver = next_serial();
        *self.thumb.0.get_mut().unwrap() = None;
        self.hot.as_mut().unwrap()
    }

    /// Reemplaza el contenido por `s` (caliente).
    pub fn set_surf(&mut self, s: TiledSurface) {
        self.hot = Some(s);
        self.packed = None;
        self.ver = next_serial();
        *self.thumb.0.get_mut().unwrap() = None;
    }

    /// Descomprime si hace falta (conserva la copia empaquetada como caché limpia).
    pub fn make_hot(&mut self) {
        if self.hot.is_none() {
            self.hot = self.packed.as_ref().map(|p| p.unpack());
        }
    }

    /// Lectura temporal: sin copia si está caliente, descomprimida al vuelo si está fría.
    pub fn to_hot(&self) -> Cow<'_, TiledSurface> {
        match (&self.hot, &self.packed) {
            (Some(s), _) => Cow::Borrowed(s),
            (None, Some(p)) => Cow::Owned(p.unpack()),
            (None, None) => unreachable!("cel sin datos"),
        }
    }

    /// Devuelve la superficie caliente consumiendo el cel.
    pub fn into_surface(self) -> TiledSurface {
        match (self.hot, self.packed) {
            (Some(s), _) => s,
            (None, Some(p)) => p.unpack(),
            (None, None) => unreachable!("cel sin datos"),
        }
    }

    /// Edita el contenido sin dejar el cel caliente si estaba frío (descomprime, aplica `f`, vuelve a comprimir).
    pub fn edit_staying_cold<R>(&mut self, f: impl FnOnce(&mut TiledSurface) -> R) -> R {
        let was_cold = !self.is_hot();
        let r = f(self.surf_mut());
        if was_cold {
            self.pack();
        }
        r
    }

    /// Pasa a frío: conserva la copia empaquetada (la crea si no hay caché limpia) y libera la caliente.
    pub fn pack(&mut self) {
        if let Some(s) = self.hot.take() {
            if self.packed.is_none() {
                self.packed = Some(s.pack());
            }
        }
    }

    /// Bytes de la superficie caliente (0 si está fría).
    pub fn hot_bytes(&self) -> usize {
        self.hot.as_ref().map_or(0, |s| s.bytes())
    }

    /// Bytes de la copia empaquetada (0 si no hay).
    pub fn packed_bytes(&self) -> usize {
        self.packed.as_ref().map_or(0, |p| p.bytes())
    }

    /// Bytes totales reservados por el cel.
    pub fn bytes(&self) -> usize {
        self.hot_bytes() + self.packed_bytes()
    }

    /// Desglose de las teselas comprimidas (ver `PackedSurface::kind_stats`).
    pub fn packed_stats(&self) -> Option<(usize, usize, usize, usize, usize)> {
        self.packed.as_ref().map(|p| p.kind_stats())
    }

    pub fn allocated_tiles(&self) -> usize {
        match (&self.hot, &self.packed) {
            (Some(s), _) => s.allocated_tiles(),
            (None, Some(p)) => p.allocated_tiles(),
            _ => 0,
        }
    }

    /// Miniatura RGBA `tw`×`th` por máxima cobertura. Se cachea en el cel (se invalida al editarlo);
    /// un cel frío se reduce teselas a teselas sin descomprimirlo entero.
    pub fn thumbnail(&self, doc_w: u32, doc_h: u32, tw: u32, th: u32) -> Arc<Vec<u8>> {
        let key = (doc_w, doc_h, tw, th);
        if let Some((k, v)) = self.thumb.0.lock().unwrap().as_ref() {
            if *k == key {
                return v.clone();
            }
        }
        let mut out = vec![0u8; (tw * th * 4) as usize];
        match (&self.hot, &self.packed) {
            (Some(s), _) => {
                for t in s.allocated_indices() {
                    super::thumb_blit(&mut out, doc_w, doc_h, tw, th, s.tile_rect(t), s.tile(t).unwrap());
                }
            }
            (None, Some(p)) => {
                for t in p.allocated_indices() {
                    let tile = p.tile(t).unwrap();
                    super::thumb_blit(&mut out, doc_w, doc_h, tw, th, p.tile_rect(t), &tile);
                }
            }
            _ => {}
        }
        let v = Arc::new(out);
        *self.thumb.0.lock().unwrap() = Some((key, v.clone()));
        v
    }
}

impl Layer {
    /// Superficie visible en `frame` para lecturas puntuales: sin copia si está caliente,
    /// descomprimida al vuelo si el cel está frío.
    pub fn surface_cow(&self, frame: i32) -> Option<Cow<'_, TiledSurface>> {
        if self.animated {
            self.cel_at(frame).and_then(|c| self.cels.get(&c)).map(|c| c.to_hot())
        } else {
            self.static_surf.as_ref().map(Cow::Borrowed)
        }
    }
}

/// Presupuesto por defecto de píxeles descomprimidos de cels (256 MB).
pub const DEFAULT_CEL_BUDGET: usize = 256 * 1024 * 1024;

impl Document {
    /// Presupuesto de memoria de cels descomprimidos (el conjunto de trabajo siempre se respeta,
    /// aunque lo supere).
    pub fn cel_budget(&self) -> usize {
        self.cel_budget_bytes
    }

    pub fn set_cel_budget(&mut self, bytes: usize) {
        self.cel_budget_bytes = bytes;
        self.ensure_resident();
    }

    /// (bytes calientes, bytes empaquetados) de todos los cels de animación.
    pub fn cel_memory(&self) -> (usize, usize) {
        let mut hot = 0;
        let mut packed = 0;
        for l in &self.layers {
            for c in l.cels.values() {
                hot += c.hot_bytes();
                packed += c.packed_bytes();
            }
        }
        (hot, packed)
    }

    /// Cels que deben estar descomprimidos ahora: expuestos en el frame actual en cualquier capa
    /// animada, vecinos del papel cebolla de las pistas que lo muestran y el cel que se está pintando.
    fn required_cels(&self) -> Vec<(usize, u32)> {
        let frame = self.frame;
        let mut req = Vec::new();
        for (i, l) in self.layers.iter().enumerate() {
            if l.folder || !l.animated {
                continue;
            }
            if let Some(c) = l.cel_at(frame) {
                req.push((i, c));
            }
        }
        // Papel cebolla: todos los dibujos vecinos visibles de las pistas que lo muestran.
        req.extend(self.onion_plan().into_iter().map(|(i, oc)| (i, oc.cel)));
        // Mesa de luz: los cels de referencia visibles ahora.
        req.extend(self.lt_required());
        if let Some((idx, Some(c))) = self.stroke_cel() {
            req.push((idx, c));
        }
        req
    }

    /// Garantiza que el conjunto de trabajo está caliente y evicta (comprime) los cels menos
    /// usados recientemente por encima del presupuesto. Barato cuando no hay nada que hacer.
    pub fn ensure_resident(&mut self) {
        self.cel_tick += 1;
        let tick = self.cel_tick;
        for (i, c) in self.required_cels() {
            if let Some(cel) = self.layers.get_mut(i).and_then(|l| l.cels.get_mut(&c)) {
                cel.stamp = tick;
                cel.make_hot();
            }
        }
        // Evicción LRU.
        let mut total = 0usize;
        let mut cand: Vec<(u64, usize, u32, usize)> = Vec::new();
        for (i, l) in self.layers.iter().enumerate() {
            for (id, c) in &l.cels {
                let hb = c.hot_bytes();
                if hb > 0 {
                    total += hb;
                    if c.stamp != tick {
                        cand.push((c.stamp, i, *id, hb));
                    }
                }
            }
        }
        if total <= self.cel_budget_bytes {
            return;
        }
        cand.sort_unstable();
        for (_, i, id, hb) in cand {
            if total <= self.cel_budget_bytes {
                break;
            }
            if let Some(c) = self.layers[i].cels.get_mut(&id) {
                c.pack();
                total = total.saturating_sub(hb);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::Canvas;

    /// Documento con una capa animada de `n` cels (cel k en el frame k), cada uno con contenido distinto.
    fn anim_doc(n: u32, budget: usize) -> Document {
        let mut d = Document::new(200, 130);
        d.onion.enabled = false;
        for k in 1..=n {
            let mut s = TiledSurface::new(200, 130);
            let t = s.tile_mut_or_create((k % 6) as usize);
            for (i, b) in t.iter_mut().enumerate() {
                *b = ((i as u32 * 7 + k * 13) % 251) as u8;
            }
            t.chunks_exact_mut(4).for_each(|p| p[3] = 255);
            // un cel con teselas uniformes
            s.tile_mut_or_create(6).chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[k as u8, 9, 9, 255]));
            let l = &mut d.layers[1];
            l.cels.insert(k, Cel::new(k.to_string(), s));
            l.exposure.insert(k as i32, Some(k));
        }
        d.layers[1].next_cel = n + 1;
        d.set_cel_budget(budget);
        d
    }

    fn comp_at(d: &mut Document, f: i32) -> Vec<u8> {
        d.set_frame(f);
        d.mark_all_dirty();
        d.composite_dirty();
        d.composite.clone()
    }

    fn hot_count(d: &Document) -> usize {
        d.layers[1].cels.values().filter(|c| c.is_hot()).count()
    }

    #[test]
    fn small_budget_composites_bit_exact() {
        let mut a = anim_doc(50, usize::MAX);
        let mut b = anim_doc(50, 1);
        for f in (1..=50).chain((1..=50).rev()) {
            assert_eq!(comp_at(&mut a, f), comp_at(&mut b, f), "frame {f}");
            assert!(hot_count(&b) <= 2, "solo el conjunto de trabajo debe estar caliente");
        }
        assert_eq!(hot_count(&a), 50);
        let (hot, packed) = b.cel_memory();
        assert!(packed > 0 && hot < packed * 4);
    }

    fn stroke_px(d: &mut Document, x: u32, y: u32, rgba: [u8; 4]) {
        d.begin_stroke().unwrap();
        {
            let mut c = d.stroke_canvas().unwrap();
            c.for_each_chunk_mut([x, y, x + 1, y + 1], true, &mut |buf, stride, ox, oy, _| {
                let i = (((y - oy) as usize * stride) + (x - ox) as usize) * 4;
                buf[i..i + 4].copy_from_slice(&rgba);
            });
        }
        d.after_stamp([x, y, x + 1, y + 1]);
        d.end_stroke();
        d.composite_dirty();
    }

    #[test]
    fn undo_redo_on_evicted_cel() {
        let mut d = anim_doc(30, 1);
        d.set_frame(5);
        let before = comp_at(&mut d, 5);
        stroke_px(&mut d, 3, 3, [1, 2, 3, 255]);
        assert_eq!(d.layers[1].surface(5).unwrap().pixel(3, 3), [1, 2, 3, 255]);
        let after = comp_at(&mut d, 5);
        for f in 10..30 {
            d.set_frame(f); // el cel 5 se evicta
        }
        assert!(!d.layers[1].cel(5).unwrap().is_hot());
        assert!(d.undo());
        assert_eq!(d.frame, 5, "salta al frame del cel");
        assert_eq!(comp_at(&mut d, 5), before);
        for f in 10..30 {
            d.set_frame(f);
        }
        assert!(d.redo());
        assert_eq!(comp_at(&mut d, 5), after);
    }

    #[test]
    fn anim_ops_on_cold_cels() {
        let mut d = anim_doc(20, 1);
        let want = d.layers[1].cel(3).unwrap().to_hot().to_rgba();
        d.set_frame(15);
        assert!(!d.layers[1].cel(3).unwrap().is_hot());
        // copiar un cel frío y pegarlo en otro frame
        d.anim_copy(3).unwrap();
        d.anim_paste(25).unwrap();
        d.set_frame(25);
        assert_eq!(d.layers[1].surface(25).unwrap().to_rgba(), want);
        // eliminar un cel frío y deshacer
        d.set_frame(15);
        d.anim_delete_cel(4).unwrap();
        assert!(d.layers[1].cel(4).is_none());
        assert!(d.undo());
        assert_eq!(d.layers[1].cel(4).unwrap().to_hot().tile(4 % 6).map(|t| t[0]), Some(((4u32 * 13) % 251) as u8));
    }

    #[test]
    fn canvas_ops_on_cold_cels() {
        let mut a = anim_doc(20, usize::MAX);
        let mut b = anim_doc(20, 1);
        a.flip_canvas(true).unwrap();
        b.flip_canvas(true).unwrap();
        a.resize_canvas(256, 192, (1, 1)).unwrap();
        b.resize_canvas(256, 192, (1, 1)).unwrap();
        for f in [1, 7, 20] {
            assert_eq!(comp_at(&mut a, f), comp_at(&mut b, f), "frame {f}");
        }
        assert!(b.layers[1].cels.values().filter(|c| !c.is_hot()).count() >= 15);
        assert!(b.undo() && b.undo());
        assert!(a.undo() && a.undo());
        assert_eq!(comp_at(&mut a, 9), comp_at(&mut b, 9));
    }

    #[test]
    fn save_load_roundtrip_with_cold_cels() {
        let mut d = anim_doc(24, 1);
        d.set_frame(12);
        let dir = std::env::temp_dir().join(format!("oniri_cold_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("c.oniri");
        crate::io::save_project(&p, &d, 24, crate::document::FrameRange::new(1, 24)).unwrap();
        let (mut d2, ..) = crate::io::load_project(&p).unwrap();
        d2.onion.enabled = false;
        let mut a = anim_doc(24, usize::MAX);
        for f in 1..=24 {
            assert_eq!(comp_at(&mut a, f), comp_at(&mut d2, f), "frame {f}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cold_thumbnail_equals_hot() {
        let hot = anim_doc(10, usize::MAX);
        let cold = anim_doc(10, 1);
        for k in 1..=10 {
            let t_hot = hot.cel_thumbnail(1, k, 60, 36);
            let t_cold = cold.cel_thumbnail(1, k, 60, 36);
            assert_eq!(t_hot, t_cold, "cel {k}");
        }
        assert!(cold.layers[1].cels.values().filter(|c| !c.is_hot()).count() >= 8);
        // la miniatura de un cel frío no lo calienta
        assert!(!cold.layers[1].cel(1).unwrap().is_hot() || hot_count(&cold) <= 2);
    }

    #[test]
    fn is_empty_works_for_hot_and_cold_cels() {
        let mut empty = Cel::new("empty".into(), TiledSurface::new(64, 64));
        assert!(empty.is_empty());
        empty.pack();
        assert!(!empty.is_hot());
        assert!(empty.is_empty());

        let mut surf = TiledSurface::new(64, 64);
        surf.tile_mut_or_create(0)[3] = 255;
        let mut filled = Cel::new("filled".into(), surf);
        assert!(!filled.is_empty());
        filled.pack();
        assert!(!filled.is_hot());
        assert!(!filled.is_empty());
    }
}
