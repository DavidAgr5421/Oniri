//! Mesa de luz (como la de Clip Studio): dibujos de referencia que se ven debajo del lienzo
//! mientras se trabaja, sin tocar nunca los originales.
//!
//! Hay dos tablas por pista de animación: la **general** (se ve en todos sus cels) y la **de cel**
//! (solo mientras ese cel es el que se edita). Cada entrada apunta a un cel de cualquier pista o a
//! un archivo de imagen (solo se guarda la ruta, nunca los píxeles) y lleva su propia posición,
//! escala, giro, volteo, opacidad y modo de color (los mismos que el papel cebolla).
//!
//! Dibujo: las entradas visibles entran en la lista del papel cebolla (`OnionEntry`), **debajo** de
//! él. Una entrada sin transformar usa la superficie original sin copiarla; una transformada se
//! remuestrea con `TransformResampleCore::resample_affine` por teselas de 64×64 y solo las que
//! caen en el rectángulo sucio. El resultado vive en una caché (`LtCache`) con presupuesto
//! propio (`LT_CACHE_BUDGET`), reemplazable por LRU, que nunca entra en el historial ni en el
//! archivo. Nada de esto se usa al exportar, combinar ni al hacer miniaturas.
//!
//! Un origen que ya no existe (cel borrado, capa eliminada, imagen ausente) no se pinta y la lista
//! lo marca como «falta»; así deshacer el borrado lo recupera sin más.

use super::{rgb_f, Document, HistoryEntry, Layer, OnionColor, OnionEntry};
use crate::tiles::{new_tile, Rect, Tile, TiledSurface, TILE};
use oniri_brush_core::{ResampleMode, TransformResampleCore};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::hash::{Hash, Hasher};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Presupuesto de la caché de resultados remuestreados e imágenes decodificadas (128 MB). Lo que
/// se usa en la composición actual nunca se expulsa, aunque supere el presupuesto.
pub const LT_CACHE_BUDGET: usize = 128 * 1024 * 1024;
/// Entradas máximas por tabla (la general y la de cada cel cuentan por separado).
pub const MAX_LT_ENTRIES: usize = 16;
/// Entradas que se pintan a la vez como máximo (general + del cel).
pub const MAX_LT_PLAN: usize = 2 * MAX_LT_ENTRIES;
/// Escala mínima de una entrada (por debajo, cada tesela leería un trozo enorme del origen).
pub const MIN_LT_SCALE: f32 = 0.05;
/// Lado máximo en megapíxeles de una imagen que se acepta decodificar.
const MAX_IMAGE_PX: u64 = 40_000_000;
/// Tinte por defecto de las entradas sin tinte propio.
pub const LT_DEFAULT_TINT: [u8; 3] = [96, 176, 124];

/// De dónde sale el dibujo de una entrada.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LtSource {
    /// Un cel de cualquier pista (por id de capa y de cel).
    Cel { layer_id: u32, cel_id: u32 },
    /// Un archivo de imagen (solo la ruta).
    Image { path: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LtEntry {
    pub source: LtSource,
    /// Desplazamiento en píxeles del documento.
    pub offset: [f32; 2],
    /// Escala por eje (1 = tamaño original; el volteo va aparte).
    pub scale: [f32; 2],
    /// Giro en grados alrededor del centro del lienzo.
    pub rotation: f32,
    pub flip_x: bool,
    pub flip_y: bool,
    pub opacity: f32,
    pub color: OnionColor,
    /// Tinte propio; `None` = `LT_DEFAULT_TINT`.
    pub tint: Option<[u8; 3]>,
    pub visible: bool,
}

impl Default for LtEntry {
    fn default() -> Self {
        Self {
            source: LtSource::Cel { layer_id: 0, cel_id: 0 },
            offset: [0.0; 2],
            scale: [1.0; 2],
            rotation: 0.0,
            flip_x: false,
            flip_y: false,
            opacity: 0.5,
            color: OnionColor::Mono,
            tint: None,
            visible: true,
        }
    }
}

impl LtEntry {
    pub fn new(source: LtSource) -> Self {
        Self { source, ..Self::default() }
    }

    /// Sin transformación: se pinta la superficie original tal cual.
    pub fn is_identity(&self) -> bool {
        self.offset == [0.0; 2] && self.scale == [1.0; 2] && self.rotation == 0.0 && !self.flip_x && !self.flip_y
    }

    /// Acota los valores (un archivo editado a mano o corrupto no debe romper nada).
    pub fn sanitized(mut self) -> Self {
        let fix = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.offset = [fix(self.offset[0], -1e5, 1e5, 0.0), fix(self.offset[1], -1e5, 1e5, 0.0)];
        self.scale = [fix(self.scale[0], MIN_LT_SCALE, 50.0, 1.0), fix(self.scale[1], MIN_LT_SCALE, 50.0, 1.0)];
        self.rotation = fix(self.rotation, -3600.0, 3600.0, 0.0);
        self.opacity = fix(self.opacity, 0.0, 1.0, 0.5);
        self
    }

    fn xf(&self) -> Xf {
        Xf { offset: self.offset, scale: self.scale, rot: self.rotation, flip: [self.flip_x, self.flip_y] }
    }
}

/// Las dos tablas de una pista.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LightTable {
    /// Se ve en todos los cels de la pista (de abajo arriba).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub general: Vec<LtEntry>,
    /// Se ve solo mientras se edita ese cel (por id de cel).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_cel: BTreeMap<u32, Vec<LtEntry>>,
}

impl LightTable {
    pub fn is_empty(&self) -> bool {
        self.general.is_empty() && self.per_cel.values().all(|v| v.is_empty())
    }

    /// Acota entradas y listas; descarta las tablas de cel vacías.
    pub fn sanitized(mut self) -> Self {
        self.general.truncate(MAX_LT_ENTRIES);
        self.general = self.general.into_iter().map(LtEntry::sanitized).collect();
        self.per_cel = self
            .per_cel
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| (k, v.into_iter().take(MAX_LT_ENTRIES).map(LtEntry::sanitized).collect()))
            .collect();
        self
    }

    /// Entradas de la tabla general o de la del cel `cel`.
    pub fn list(&self, cel: Option<u32>) -> &[LtEntry] {
        match cel {
            None => &self.general,
            Some(c) => self.per_cel.get(&c).map_or(&[], |v| v),
        }
    }

    pub fn list_mut(&mut self, cel: Option<u32>) -> &mut Vec<LtEntry> {
        match cel {
            None => &mut self.general,
            Some(c) => self.per_cel.entry(c).or_default(),
        }
    }

    fn weight(&self) -> usize {
        (self.general.len() + self.per_cel.values().map(|v| v.len()).sum::<usize>()) * std::mem::size_of::<LtEntry>()
    }
}

// ---------------------------------------------------------------------------
// Plan de pintado
// ---------------------------------------------------------------------------

/// Transformación de una entrada, comparable y con hash (los `f32` por sus bits).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Xf {
    offset: [f32; 2],
    scale: [f32; 2],
    rot: f32,
    flip: [bool; 2],
}

impl Xf {
    fn bits(&self) -> [u32; 7] {
        [
            self.offset[0].to_bits(),
            self.offset[1].to_bits(),
            self.scale[0].to_bits(),
            self.scale[1].to_bits(),
            self.rot.to_bits(),
            self.flip[0] as u32,
            self.flip[1] as u32,
        ]
    }

    fn identity(&self) -> bool {
        self.offset == [0.0; 2] && self.scale == [1.0; 2] && self.rot == 0.0 && self.flip == [false; 2]
    }

    /// Traslación entera pura: se copia sin interpolar.
    fn integer_shift(&self) -> bool {
        self.scale == [1.0; 2] && self.rot == 0.0 && self.flip == [false; 2] && self.offset.iter().all(|o| o.fract() == 0.0)
    }

    /// Matriz inversa destino → origen (coordenadas de índice de píxel, lienzo `w`×`h`).
    fn inverse(&self, w: u32, h: u32) -> [f32; 6] {
        let (cx, cy) = (w as f32 * 0.5 - 0.5, h as f32 * 0.5 - 0.5);
        let sx = self.scale[0] * if self.flip[0] { -1.0 } else { 1.0 };
        let sy = self.scale[1] * if self.flip[1] { -1.0 } else { 1.0 };
        let m = TransformResampleCore::compute_inverse_transform_matrix(cx, cy, cx + self.offset[0], cy + self.offset[1], sx, sy, self.rot.to_radians());
        [m[0], m[1], m[2], m[3], m[4], m[5]]
    }
}

/// Origen ya resuelto de una entrada del plan.
#[derive(Clone, Debug)]
pub(super) enum LtSrc {
    /// `ver` identifica el contenido del cel (cambia con cada edición).
    Cel { layer: usize, cel: u32, ver: u64 },
    /// `mtime` = 0 cuando no se ha consultado (solo hace falta al pintar).
    Image { path: String, mtime: u64 },
}

/// Una entrada visible lista para pintar.
#[derive(Clone, Debug)]
pub(super) struct LtItem {
    src: LtSrc,
    xf: Xf,
    opacity: f32,
    mode: OnionColor,
    tint: [f32; 3],
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum SrcKey {
    Cel(u64),
    Image(String, u64),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct SlotKey {
    src: SrcKey,
    xf: [u32; 7],
    w: u32,
    h: u32,
}

impl LtItem {
    fn src_key(&self) -> SrcKey {
        match &self.src {
            LtSrc::Cel { ver, .. } => SrcKey::Cel(*ver),
            LtSrc::Image { path, mtime } => SrcKey::Image(path.clone(), *mtime),
        }
    }

    fn slot_key(&self, w: u32, h: u32) -> SlotKey {
        SlotKey { src: self.src_key(), xf: self.xf.bits(), w, h }
    }

    fn img_key(&self) -> Option<ImgKey> {
        match &self.src {
            LtSrc::Image { path, mtime } => Some((path.clone(), *mtime)),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Caché
// ---------------------------------------------------------------------------

/// Resultado remuestreado de una entrada: teselas calculadas bajo demanda.
struct Slot {
    surf: TiledSurface,
    done: Vec<bool>,
    stamp: u64,
}

/// Imagen decodificada (sin ajustar al lienzo) y sus versiones ajustadas por tamaño de lienzo.
struct RawImg {
    img: Arc<image::RgbaImage>,
    fitted: HashMap<(u32, u32), Arc<TiledSurface>>,
}

enum ImgState {
    /// Decodificándose en un hilo aparte: la entrada no se pinta hasta que termine.
    Pending,
    /// No se pudo leer (no se reintenta hasta que cambie el archivo).
    Failed,
    Ready(RawImg),
}

struct ImgSlot {
    state: ImgState,
    stamp: u64,
}

impl ImgSlot {
    fn bytes(&self) -> usize {
        match &self.state {
            ImgState::Ready(r) => r.img.as_raw().len() + r.fitted.values().map(|s| s.bytes()).sum::<usize>(),
            _ => 0,
        }
    }
}

/// Clave de una imagen: ruta y fecha del archivo (el tamaño del lienzo no cuenta).
type ImgKey = (String, u64);

struct Decoded {
    key: ImgKey,
    img: Option<image::RgbaImage>,
}

/// Cada cuánto se vuelve a consultar el disco por una ruta.
const STAT_REFRESH: std::time::Duration = std::time::Duration::from_secs(1);

/// Caché de la mesa de luz (vive en `Document`, no se clona ni se guarda).
pub struct LtCache {
    slots: HashMap<SlotKey, Slot>,
    images: HashMap<ImgKey, ImgSlot>,
    tick: u64,
    tx: Sender<Decoded>,
    rx: Mutex<Receiver<Decoded>>,
    /// Existencia y fecha de los archivos, con refresco cada `STAT_REFRESH`.
    files: Mutex<HashMap<String, (Instant, u64, bool)>>,
}

impl Default for LtCache {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self { slots: HashMap::new(), images: HashMap::new(), tick: 0, tx, rx: Mutex::new(rx), files: Mutex::new(HashMap::new()) }
    }
}

impl LtCache {
    /// Bytes reservados por la caché.
    pub fn bytes(&self) -> usize {
        let img = |i: &ImgSlot| match &i.state {
            ImgState::Ready(r) => r.img.as_raw().len() + r.fitted.values().map(|s| s.bytes()).sum::<usize>(),
            _ => 0,
        };
        self.slots.values().map(|s| s.surf.bytes()).sum::<usize>() + self.images.values().map(img).sum::<usize>()
    }

    /// Resultados remuestreados guardados.
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.images.is_empty()
    }

    /// Vacía resultados e imágenes (las decodificaciones en curso se descartan al terminar).
    pub fn clear(&mut self) {
        self.slots.clear();
        self.images.clear();
    }

    /// Existencia y fecha de un archivo, sin consultar el disco más de una vez por segundo.
    pub fn stat(&self, path: &str) -> (bool, u64) {
        let mut files = self.files.lock().unwrap();
        if let Some((t, m, e)) = files.get(path) {
            if t.elapsed() < STAT_REFRESH {
                return (*e, *m);
            }
        }
        let md = std::fs::metadata(Path::new(path));
        let exists = md.as_ref().is_ok_and(|m| m.is_file());
        let mtime = md
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        files.insert(path.to_string(), (Instant::now(), mtime, exists));
        (exists, mtime)
    }

    /// Olvida lo consultado del disco (recarga explícita).
    pub fn forget_files(&self) {
        self.files.lock().unwrap().clear();
    }

    /// Recoge las imágenes que los hilos terminaron. Devuelve (hay novedades, quedan pendientes).
    pub fn poll(&mut self) -> (bool, bool) {
        let mut changed = false;
        let done: Vec<Decoded> = match self.rx.lock() {
            Ok(rx) => rx.try_iter().collect(),
            Err(_) => Vec::new(),
        };
        for d in done {
            // Un resultado sin ranura (la caché se vació mientras tanto) se descarta.
            if let Some(slot) = self.images.get_mut(&d.key) {
                slot.state = match d.img {
                    Some(img) => ImgState::Ready(RawImg { img: Arc::new(img), fitted: HashMap::new() }),
                    None => ImgState::Failed,
                };
                changed = true;
            }
        }
        (changed, self.images.values().any(|i| matches!(i.state, ImgState::Pending)))
    }

    /// Expulsa lo menos usado hasta caber en `budget`; no toca lo usado en la pasada actual.
    fn evict(&mut self, budget: usize) {
        let mut total = self.bytes();
        while total > budget {
            let tick = self.tick;
            let old_slot = self.slots.iter().filter(|(_, s)| s.stamp < tick).min_by_key(|(_, s)| s.stamp).map(|(k, s)| (k.clone(), s.stamp));
            let old_img = self
                .images
                .iter()
                .filter(|(_, s)| s.stamp < tick && !matches!(s.state, ImgState::Pending))
                .min_by_key(|(_, s)| s.stamp)
                .map(|(k, s)| (k.clone(), s.stamp));
            let freed = match (old_slot, old_img) {
                (Some((k, a)), Some((_, b))) if a <= b => self.slots.remove(&k).map_or(0, |s| s.surf.bytes()),
                (Some((k, _)), None) => self.slots.remove(&k).map_or(0, |s| s.surf.bytes()),
                (_, Some((k, _))) => self.images.remove(&k).map_or(0, |s| s.bytes()),
                (None, None) => break,
            };
            total = total.saturating_sub(freed);
        }
    }

    /// Imagen centrada en un lienzo `w`×`h`. Si aún no se ha pedido, lanza su decodificación en un
    /// hilo y devuelve `None` hasta que termine (ver `poll`).
    fn image(&mut self, key: &ImgKey, w: u32, h: u32) -> Option<Arc<TiledSurface>> {
        let tick = self.tick;
        if !self.images.contains_key(key) {
            let (tx, k) = (self.tx.clone(), key.clone());
            let spawned = std::thread::Builder::new().name("oniri-lt-decode".into()).spawn(move || {
                let img = decode_image(&k.0);
                let _ = tx.send(Decoded { key: k, img });
            });
            let state = if spawned.is_ok() { ImgState::Pending } else { ImgState::Failed };
            self.images.insert(key.clone(), ImgSlot { state, stamp: tick });
            return None;
        }
        let slot = self.images.get_mut(key)?;
        slot.stamp = tick;
        match &mut slot.state {
            ImgState::Ready(r) => Some(r.fitted.entry((w, h)).or_insert_with(|| Arc::new(fit_image(&r.img, w, h))).clone()),
            _ => None,
        }
    }

    /// Deja calculado lo que `plan` necesita dentro de `rect` y libera lo que sobre.
    pub(super) fn prepare(&mut self, layers: &[Layer], plan: &[LtItem], w: u32, h: u32, rect: Rect) {
        self.tick += 1;
        let tick = self.tick;
        for it in plan {
            let img = it.img_key().map(|k| self.image(&k, w, h));
            if it.xf.identity() {
                continue;
            }
            let key = it.slot_key(w, h);
            let (hot, arc);
            let src: &TiledSurface = match (&it.src, img) {
                (LtSrc::Cel { layer, cel, .. }, _) => match layers.get(*layer).and_then(|l| l.cels.get(cel)) {
                    Some(c) => {
                        hot = c.to_hot();
                        &hot
                    }
                    None => continue,
                },
                (LtSrc::Image { .. }, Some(Some(a))) => {
                    arc = a;
                    &arc
                }
                _ => continue,
            };
            let slot = self.slots.entry(key).or_insert_with(|| Slot { surf: TiledSurface::new(w, h), done: vec![false; (w.div_ceil(TILE) * h.div_ceil(TILE)) as usize], stamp: tick });
            slot.stamp = tick;
            let tiles: Vec<usize> = {
                let tx = slot.surf.tx;
                (rect[1] / TILE..=(rect[3].max(1) - 1) / TILE)
                    .flat_map(|ty| (rect[0] / TILE..=(rect[2].max(1) - 1) / TILE).map(move |x| (ty * tx + x) as usize))
                    .filter(|t| *t < slot.done.len() && !slot.done[*t])
                    .collect()
            };
            if tiles.is_empty() {
                continue;
            }
            let (xf, surf) = (it.xf, &slot.surf);
            let out: Vec<(usize, Option<Tile>)> = tiles.par_iter().map(|&t| (t, resample_tile(src, &xf, surf.tile_rect(t)))).collect();
            for (t, tile) in out {
                slot.done[t] = true;
                if tile.is_some() {
                    slot.surf.replace_tile(t, tile);
                }
            }
        }
        self.evict(LT_CACHE_BUDGET);
    }

    /// Superficie que se pinta para `it` (original o remuestreada).
    fn surface<'a>(&'a self, layers: &'a [Layer], it: &LtItem, w: u32, h: u32) -> Option<&'a TiledSurface> {
        if it.xf.identity() {
            return match &it.src {
                LtSrc::Cel { layer, cel, .. } => layers.get(*layer)?.cels.get(cel).filter(|c| c.is_hot()).map(|c| c.surf()),
                LtSrc::Image { .. } => match &self.images.get(&it.img_key()?)?.state {
                    ImgState::Ready(r) => r.fitted.get(&(w, h)).map(|s| &**s),
                    _ => None,
                },
            };
        }
        self.slots.get(&it.slot_key(w, h)).map(|s| &s.surf)
    }
}

/// Remuestrea la tesela `rect` de `src` con la transformación `xf` (la devuelve `None` si queda
/// transparente). Solo lee del origen el trozo que hace falta (con margen para la interpolación).
/// En reducciones fuertes promedia bloques de `k`×`k` píxeles del origen antes de interpolar: el
/// búfer temporal queda acotado (≈100×100 como mucho) y la imagen no se ve con dientes de sierra.
fn resample_tile(src: &TiledSurface, xf: &Xf, rect: Rect) -> Option<Tile> {
    let (tw, th) = (rect[2] - rect[0], rect[3] - rect[1]);
    let inv = xf.inverse(src.w, src.h);
    let nearest = xf.integer_shift();
    let k: u32 = if nearest { 1 } else { (1.0 / xf.scale[0].min(xf.scale[1]).max(MIN_LT_SCALE)).floor().clamp(1.0, 20.0) as u32 };
    let pad = 3.0 * k as f32;
    let map = |x: f32, y: f32| (inv[0] * x + inv[2] * y + inv[4], inv[1] * x + inv[3] * y + inv[5]);
    let (fx0, fy0, fx1, fy1) = (rect[0] as f32, rect[1] as f32, (rect[2] - 1) as f32, (rect[3] - 1) as f32);
    let cs = [map(fx0, fy0), map(fx1, fy0), map(fx0, fy1), map(fx1, fy1)];
    let lo = |f: fn(&(f32, f32)) -> f32| cs.iter().map(f).fold(f32::MAX, f32::min);
    let hi = |f: fn(&(f32, f32)) -> f32| cs.iter().map(f).fold(f32::MIN, f32::max);
    let (bx0, by0) = ((lo(|c| c.0).floor() - pad).max(0.0) as u32, (lo(|c| c.1).floor() - pad).max(0.0) as u32);
    let (bx1, by1) = (((hi(|c| c.0).ceil() + pad).min(src.w as f32)).max(0.0) as u32, ((hi(|c| c.1).ceil() + pad).min(src.h as f32)).max(0.0) as u32);
    if bx1 <= bx0 || by1 <= by0 {
        return None;
    }
    let ku = k as usize;
    let (bw, bh) = ((bx1 - bx0) as usize, (by1 - by0) as usize);
    let (cw, ch) = (bw.div_ceil(ku), bh.div_ceil(ku));
    let mut buf = vec![0u8; cw * ch * 4];
    let mut any = false;
    if k == 1 {
        for y in by0..by1 {
            let row = (y - by0) as usize * bw;
            src.row_spans(y, bx0, bx1, |xs, px, n| {
                let Some(p) = px else { return };
                let o = (row + (xs - bx0) as usize) * 4;
                let dst = &mut buf[o..o + n as usize * 4];
                if nearest {
                    dst.copy_from_slice(p);
                    any |= p.chunks_exact(4).any(|q| q[3] != 0);
                } else {
                    // Premultiplicado: la interpolación no arrastra el color de los píxeles transparentes.
                    for (d, s) in dst.chunks_exact_mut(4).zip(p.chunks_exact(4)) {
                        let a = s[3] as u32;
                        if a != 0 {
                            any = true;
                            d[0] = ((s[0] as u32 * a + 127) / 255) as u8;
                            d[1] = ((s[1] as u32 * a + 127) / 255) as u8;
                            d[2] = ((s[2] as u32 * a + 127) / 255) as u8;
                            d[3] = s[3];
                        }
                    }
                }
            });
        }
    } else {
        let mut sums = vec![0u32; cw * ch * 4];
        for y in by0..by1 {
            let cy = (y - by0) as usize / ku;
            src.row_spans(y, bx0, bx1, |xs, px, n| {
                let Some(p) = px else { return };
                for (i, s) in p.chunks_exact(4).take(n as usize).enumerate() {
                    let a = s[3] as u32;
                    if a != 0 {
                        any = true;
                        let o = (cy * cw + ((xs - bx0) as usize + i) / ku) * 4;
                        for c in 0..3 {
                            sums[o + c] += (s[c] as u32 * a + 127) / 255;
                        }
                        sums[o + 3] += a;
                    }
                }
            });
        }
        let area = k * k;
        for (d, s) in buf.iter_mut().zip(&sums) {
            *d = ((*s + area / 2) / area).min(255) as u8;
        }
    }
    if !any {
        return None;
    }
    // Matriz local de la tesela y del trozo de origen (y de las celdas de `k` píxeles).
    let (a, b, c, d) = (inv[0], inv[1], inv[2], inv[3]);
    let mut m = [a, b, c, d, inv[4] + a * rect[0] as f32 + c * rect[1] as f32 - bx0 as f32, inv[5] + b * rect[0] as f32 + d * rect[1] as f32 - by0 as f32];
    if k > 1 {
        let (kf, half) = (k as f32, (k - 1) as f32 * 0.5);
        m = [m[0] / kf, m[1] / kf, m[2] / kf, m[3] / kf, (m[4] - half) / kf, (m[5] - half) / kf];
    }
    let mode = if nearest { ResampleMode::Nearest } else { ResampleMode::Bilinear };
    let out = TransformResampleCore::resample_affine(&buf, cw, ch, tw as usize, th as usize, &m, mode);
    if out.len() != (tw * th * 4) as usize {
        return None;
    }
    let mut tile = new_tile();
    let mut seen = false;
    for y in 0..th as usize {
        let (s, e) = (y * tw as usize * 4, (y + 1) * tw as usize * 4);
        let dst = &mut tile[y * TILE as usize * 4..y * TILE as usize * 4 + tw as usize * 4];
        dst.copy_from_slice(&out[s..e]);
        for q in dst.chunks_exact_mut(4) {
            let a = q[3] as u32;
            if a == 0 {
                q[0] = 0;
                q[1] = 0;
                q[2] = 0;
            } else {
                seen = true;
                if !nearest && a < 255 {
                    for k in 0..3 {
                        q[k] = ((q[k] as u32 * 255 + a / 2) / a).min(255) as u8;
                    }
                }
            }
        }
    }
    seen.then_some(tile)
}

/// Lado máximo que se conserva de una imagen decodificada (más grande se reduce al leerla).
const MAX_RAW_SIDE: u32 = 4096;

/// Decodifica `path` (en un hilo aparte). `None` si no se puede leer o es desmesurada.
fn decode_image(path: &str) -> Option<image::RgbaImage> {
    let (iw, ih) = image::image_dimensions(path).ok()?;
    if iw == 0 || ih == 0 || iw as u64 * ih as u64 > MAX_IMAGE_PX {
        return None;
    }
    let img = image::open(path).ok()?.to_rgba8();
    if iw > MAX_RAW_SIDE || ih > MAX_RAW_SIDE {
        let k = (MAX_RAW_SIDE as f32 / iw as f32).min(MAX_RAW_SIDE as f32 / ih as f32);
        let (nw, nh) = (((iw as f32 * k).round() as u32).max(1), ((ih as f32 * k).round() as u32).max(1));
        return Some(image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle));
    }
    Some(img)
}

/// Reduce la imagen para que quepa en el lienzo `w`×`h` y la centra.
fn fit_image(img: &image::RgbaImage, w: u32, h: u32) -> TiledSurface {
    let (iw, ih) = img.dimensions();
    let resized;
    let img = if iw > w || ih > h {
        let k = (w as f32 / iw as f32).min(h as f32 / ih as f32);
        let (nw, nh) = (((iw as f32 * k).round() as u32).clamp(1, w), ((ih as f32 * k).round() as u32).clamp(1, h));
        resized = image::imageops::resize(img, nw, nh, image::imageops::FilterType::Triangle);
        &resized
    } else {
        img
    };
    let (iw, ih) = img.dimensions();
    let (ox, oy) = ((w - iw) / 2, (h - ih) / 2);
    let mut s = TiledSurface::new(w, h);
    let raw = img.as_raw();
    for t in 0..s.tile_count() {
        let r = s.tile_rect(t);
        let (x0, y0, x1, y1) = (r[0].max(ox), r[1].max(oy), r[2].min(ox + iw), r[3].min(oy + ih));
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let mut tile = new_tile();
        let mut seen = false;
        for y in y0..y1 {
            let si = (((y - oy) * iw + (x0 - ox)) * 4) as usize;
            let di = (((y - r[1]) * TILE + (x0 - r[0])) * 4) as usize;
            let n = ((x1 - x0) * 4) as usize;
            tile[di..di + n].copy_from_slice(&raw[si..si + n]);
            seen |= raw[si..si + n].chunks_exact(4).any(|q| q[3] != 0);
        }
        if seen {
            s.replace_tile(t, Some(tile));
        }
    }
    s
}

/// Entradas de pintado de `plan`, del fondo hacia arriba; se omiten las que no tienen origen.
pub(super) fn entries<'a>(layers: &'a [Layer], cache: &'a LtCache, plan: &[LtItem], w: u32, h: u32) -> Vec<OnionEntry<'a>> {
    plan.iter()
        .filter_map(|it| Some(OnionEntry { surf: cache.surface(layers, it, w, h)?, tint: it.tint, opacity: it.opacity, mode: it.mode, inv: None }))
        .collect()
}

// ---------------------------------------------------------------------------
// Documento
// ---------------------------------------------------------------------------

impl Document {
    /// Pista cuya mesa de luz se usa: la activa si es de animación.
    pub fn lt_layer(&self) -> Option<usize> {
        self.layers.get(self.active).filter(|l| l.animated && !l.folder).map(|_| self.active)
    }

    /// Cel que se edita ahora en la pista de la mesa de luz.
    pub fn lt_current_cel(&self) -> Option<u32> {
        self.lt_layer().and_then(|i| self.layers[i].cel_at(self.frame))
    }

    /// Entradas visibles ahora (primero la general, encima la del cel), resueltas. Con
    /// `files` se consulta la fecha de los archivos de imagen (solo hace falta para pintar).
    pub(super) fn lt_plan(&self, files: bool) -> Vec<LtItem> {
        let mut out = Vec::new();
        if !self.light_table_enabled {
            return out;
        }
        let Some(i) = self.lt_layer() else { return out };
        let l = &self.layers[i];
        if l.lt.is_empty() {
            return out;
        }
        let cur = l.cel_at(self.frame);
        for e in l.lt.list(None).iter().chain(cur.map_or(&[][..], |c| l.lt.list(Some(c))).iter()) {
            if !e.visible || e.opacity <= 0.0 || out.len() >= MAX_LT_PLAN {
                continue;
            }
            let src = match &e.source {
                LtSource::Cel { layer_id, cel_id } => {
                    let Some(li) = self.layers.iter().position(|x| x.id == *layer_id) else { continue };
                    let Some(c) = self.layers[li].cels.get(cel_id) else { continue };
                    LtSrc::Cel { layer: li, cel: *cel_id, ver: c.ver() }
                }
                LtSource::Image { path } => LtSrc::Image { path: path.clone(), mtime: if files { self.lt_cache.stat(path).1 } else { 0 } },
            };
            out.push(LtItem { src, xf: e.xf(), opacity: e.opacity, mode: e.color, tint: rgb_f(e.tint.unwrap_or(LT_DEFAULT_TINT)) });
        }
        out
    }

    /// Cels que deben estar descomprimidos para pintar la mesa de luz.
    pub(super) fn lt_required(&self) -> Vec<(usize, u32)> {
        self.lt_plan(false)
            .into_iter()
            .filter_map(|it| match it.src {
                LtSrc::Cel { layer, cel, ver } => {
                    if !it.xf.identity() {
                        let key = SlotKey {
                            src: SrcKey::Cel(ver),
                            xf: it.xf.bits(),
                            w: self.width,
                            h: self.height,
                        };
                        if self.lt_cache.slots.contains_key(&key) {
                            return None;
                        }
                    }
                    Some((layer, cel))
                }
                _ => None,
            })
            .collect()
    }

    /// Prepara la caché para `rect` y devuelve el plan que `entries` convertirá en entradas.
    ///
    /// Si cambió el contenido de algún origen transformado (un trazo, deshacer o rehacer de ese
    /// cel), la copia remuestreada cae fuera del rectángulo sucio: se amplía a todo el lienzo.
    pub(super) fn lt_prepare(&mut self, rect: &mut Rect) -> Vec<LtItem> {
        let plan = self.lt_plan(true);
        if plan.is_empty() {
            // Sin nada que pintar no se retiene memoria.
            if !self.lt_cache.is_empty() {
                self.lt_cache.clear();
            }
            self.lt_sig = 0;
            return plan;
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for it in plan.iter().filter(|it| !it.xf.identity()) {
            it.src_key().hash(&mut h);
            it.xf.bits().hash(&mut h);
        }
        let sig = h.finish().max(1);
        if sig != self.lt_sig {
            self.lt_sig = sig;
            *rect = [0, 0, self.width, self.height];
        }
        self.lt_cache.prepare(&self.layers, &plan, self.width, self.height, *rect);
        plan
    }

    /// Recoge las imágenes que ya se decodificaron y repinta si hay novedades. Devuelve `true` si
    /// quedan decodificaciones en curso (conviene volver a llamar en un rato).
    pub fn lt_poll(&mut self) -> bool {
        let (changed, pending) = self.lt_cache.poll();
        if changed {
            self.mark_all_dirty();
        }
        pending
    }

    /// ¿Existe el archivo de imagen? (consulta cacheada ~1 s)
    pub fn lt_file_exists(&self, path: &str) -> bool {
        self.lt_cache.stat(path).0
    }

    /// Recarga explícita: vuelve a mirar el disco y repinta.
    pub fn lt_reload_files(&mut self) {
        self.lt_cache.forget_files();
        self.mark_all_dirty();
    }

    /// Enciende o apaga la mesa de luz (al apagarla se libera su caché).
    pub fn lt_toggle(&mut self) {
        self.light_table_enabled = !self.light_table_enabled;
        if !self.light_table_enabled {
            self.lt_cache.clear();
        }
        self.mark_all_dirty();
    }

    /// Entradas que se pintarían ahora (0 con la mesa apagada).
    pub fn lt_plan_len(&self) -> usize {
        self.lt_plan(false).len()
    }

    pub fn lt_cache_bytes(&self) -> usize {
        self.lt_cache.bytes()
    }

    pub fn lt_gesture_active(&self) -> bool {
        self.lt_gesture.is_some()
    }

    /// Cambia la mesa de luz de la pista `layer_id`. Un gesto (arrastre de un valor) son muchas
    /// llamadas con `commit = false` y una última con `true` (o `lt_commit`): un solo paso de deshacer.
    pub fn lt_apply(&mut self, layer_id: u32, new: LightTable, commit: bool) {
        let Some(i) = self.layers.iter().position(|l| l.id == layer_id) else { return };
        let new = new.sanitized();
        if self.lt_gesture.as_ref().is_some_and(|(id, ..)| *id != layer_id) {
            self.lt_commit();
        }
        if self.lt_gesture.is_none() {
            if self.layers[i].lt == new {
                return;
            }
            self.lt_gesture = Some((layer_id, self.layers[i].lt.clone(), self.frame));
        }
        if self.layers[i].lt != new {
            self.layers[i].lt = new;
            self.ensure_resident();
            self.mark_all_dirty();
        }
        if commit {
            self.lt_commit();
        }
    }

    /// Cierra el gesto en curso y, si cambió algo, lo deja como un paso del historial.
    pub fn lt_commit(&mut self) {
        let Some((id, before, frame)) = self.lt_gesture.take() else { return };
        let Some(l) = self.layers.iter().find(|l| l.id == id) else { return };
        if l.lt != before {
            let after = l.lt.clone();
            self.push_history(HistoryEntry::LightTable { layer_id: id, before: Box::new(before), after: Box::new(after), frame });
        }
    }

    /// Añade una entrada a la tabla general o a la del cel actual de la pista `idx`
    /// (un paso de deshacer). Devuelve su posición en la lista.
    pub fn lt_add(&mut self, idx: usize, general: bool, source: LtSource) -> Result<usize, &'static str> {
        self.lt_add_many(idx, general, vec![LtEntry::new(source)]).map(|n| n.saturating_sub(1))
    }

    fn lt_add_many(&mut self, idx: usize, general: bool, entries: Vec<LtEntry>) -> Result<usize, &'static str> {
        let l = self.layers.get(idx).filter(|l| l.animated && !l.folder).ok_or("Elige una pista de animación")?;
        let cel = if general { None } else { Some(l.cel_at(self.frame).ok_or("Este frame no tiene cel: usa la tabla general")?) };
        let mut lt = l.lt.clone();
        let list = lt.list_mut(cel);
        if list.len() + entries.len() > MAX_LT_ENTRIES {
            return Err("La mesa de luz está llena");
        }
        list.extend(entries);
        let n = list.len();
        let id = l.id;
        self.lt_apply(id, lt, true);
        Ok(n)
    }

    /// Registra en la mesa de luz los cels del papel cebolla actual de la pista `idx` (con su
    /// opacidad, modo y tinte): en la tabla del cel actual o, si no hay cel, en la general.
    /// Devuelve cuántas entradas añadió.
    pub fn lt_register_onion(&mut self, idx: usize) -> Result<usize, &'static str> {
        let l = self.layers.get(idx).filter(|l| l.animated && !l.folder).ok_or("Elige una pista de animación")?;
        let o = self.onion;
        let (frame, lid) = (self.frame, l.id);
        let entries: Vec<LtEntry> = l
            .onion_cels(frame, o.prev_count, o.next_count)
            .into_iter()
            .rev() // del más lejano al más cercano
            .map(|c| LtEntry {
                opacity: o.opacity_at(c.dist),
                color: o.color_mode,
                tint: Some(if c.next { o.next_tint } else { o.prev_tint }),
                ..LtEntry::new(LtSource::Cel { layer_id: lid, cel_id: c.cel })
            })
            .collect();
        if entries.is_empty() {
            return Err("No hay dibujos de papel cebolla que registrar");
        }
        let n = entries.len();
        self.lt_add_many(idx, l.cel_at(frame).is_none(), entries)?;
        Ok(n)
    }

    /// Peso aproximado de una entrada del historial (ver `HistoryEntry::bytes`).
    pub(super) fn lt_history_bytes(before: &LightTable, after: &LightTable) -> usize {
        before.weight() + after.weight()
    }

    /// Restaura la tabla de `layer_id` (deshacer / rehacer).
    pub(super) fn lt_restore(&mut self, layer_id: u32, lt: &LightTable, frame: i32) {
        if let Some(i) = self.layers.iter().position(|l| l.id == layer_id) {
            self.layers[i].lt = lt.clone();
            self.active = i;
            // Se vuelve al frame donde se hizo el cambio para que se vea.
            self.frame = frame;
            self.ensure_resident();
            self.mark_all_dirty();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::paint;
    use crate::document::{CelLength, Document};

    const RED: [u8; 4] = [255, 0, 0, 255];

    /// Pista 1 con cel 1 en el frame 1 (píxel en (4,4)) y cel 2 en el 3 (píxel en (9,9)).
    fn doc() -> Document {
        let mut d = Document::new(64, 64);
        d.auto_cel.length = CelLength::OneFrame;
        d.onion.enabled = false; // que el papel cebolla no se confunda con la mesa de luz
        paint(&mut d, 4, 4, RED);
        d.set_frame(3);
        paint(&mut d, 9, 9, RED);
        d.set_frame(1);
        d
    }

    fn lid(d: &Document) -> u32 {
        d.layers[d.active].id
    }

    fn cel_src(d: &Document, cel: u32) -> LtSource {
        LtSource::Cel { layer_id: lid(d), cel_id: cel }
    }

    fn px(d: &Document, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * d.width + x) * 4) as usize;
        d.composite[i..i + 4].try_into().unwrap()
    }

    fn render(d: &mut Document) {
        d.mark_all_dirty();
        d.composite_dirty();
    }

    #[test]
    fn selects_cel_table_only_for_its_cel_and_general_for_all() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        // Tabla del cel 1: otro dibujo.
        d.lt_add(a, false, cel_src(&d, 2)).unwrap();
        assert_eq!(d.lt_plan(false).len(), 2, "en el cel 1: general + de cel");
        d.set_frame(3);
        assert_eq!(d.lt_plan(false).len(), 1, "en el cel 2 solo la general");
        d.set_frame(2); // hueco tras el cel 1 (cels de 1 frame): solo la general
        assert_eq!(d.lt_plan(false).len(), 1);
        // Sin cel actual no se puede añadir a la tabla del cel.
        d.set_frame(30);
        assert!(d.lt_add(a, false, cel_src(&d, 1)).is_err());
        assert!(d.lt_add(a, true, cel_src(&d, 1)).is_ok());
    }

    #[test]
    fn hidden_zero_opacity_and_disabled_are_not_drawn() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].visible = false;
        d.lt_apply(lid(&d), lt.clone(), true);
        assert!(d.lt_plan(false).is_empty());
        lt.general[0].visible = true;
        lt.general[0].opacity = 0.0;
        d.lt_apply(lid(&d), lt.clone(), true);
        assert!(d.lt_plan(false).is_empty());
        lt.general[0].opacity = 1.0;
        d.lt_apply(lid(&d), lt, true);
        assert_eq!(d.lt_plan(false).len(), 1);
        d.lt_toggle();
        assert!(d.lt_plan(false).is_empty());
    }

    #[test]
    fn draws_reference_beneath_without_touching_the_original() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].opacity = 1.0;
        lt.general[0].color = OnionColor::Color;
        d.lt_apply(lid(&d), lt, true);
        render(&mut d);
        // El píxel del cel 2 (9,9) se ve sobre el papel blanco; el de edición (4,4) sigue rojo.
        assert_ne!(px(&d, 9, 9), [255, 255, 255, 255]);
        assert_eq!(px(&d, 4, 4), RED);
        let before = d.layers[a].cels[&2].surf().to_rgba();
        render(&mut d);
        assert_eq!(d.layers[a].cels[&2].surf().to_rgba(), before);
    }

    #[test]
    fn missing_sources_are_skipped_and_come_back_with_undo() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        d.lt_add(a, true, LtSource::Image { path: "no/existe.png".into() }).unwrap();
        d.lt_add(a, true, LtSource::Cel { layer_id: 999, cel_id: 1 }).unwrap();
        assert_eq!(d.lt_plan(false).len(), 2, "la capa 999 no existe");
        render(&mut d); // la imagen ausente no rompe nada
        d.anim_delete_cel(2).unwrap();
        assert_eq!(d.lt_plan(false).len(), 1, "solo queda la imagen (ausente al pintar)");
        render(&mut d);
        assert_eq!(d.layers[a].lt.general.len(), 3, "la entrada sigue ahí, marcada como que falta");
        d.undo();
        assert_eq!(d.lt_plan(false).len(), 2, "al deshacer el borrado el cel vuelve a verse");
    }

    #[test]
    fn cold_cels_are_made_resident() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].offset = [3.0, 0.0];
        d.lt_apply(lid(&d), lt, true);
        d.layers[a].cels.get_mut(&2).unwrap().pack();
        assert!(!d.layers[a].cels[&2].is_hot());
        assert!(d.lt_required().contains(&(a, 2)));
        d.ensure_resident();
        assert!(d.layers[a].cels[&2].is_hot(), "required_cels incluye la mesa de luz");
        d.layers[a].cels.get_mut(&2).unwrap().pack();
        render(&mut d); // aunque estuviera frío no hay pánico
    }

    #[test]
    fn translated_entry_is_resampled_to_the_right_place() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].offset = [10.0, 5.0];
        lt.general[0].opacity = 1.0;
        lt.general[0].color = OnionColor::Color;
        d.lt_apply(lid(&d), lt, true);
        render(&mut d);
        assert_ne!(px(&d, 19, 14), [255, 255, 255, 255], "(9,9) + (10,5)");
        assert_eq!(px(&d, 9, 9), [255, 255, 255, 255]);
        assert!(d.lt_cache.slot_count() == 1);
    }

    #[test]
    fn flip_and_rotation_move_pixels_about_the_canvas_centre() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].flip_x = true;
        lt.general[0].opacity = 1.0;
        lt.general[0].color = OnionColor::Color;
        d.lt_apply(lid(&d), lt.clone(), true);
        render(&mut d);
        assert_ne!(px(&d, 54, 9), [255, 255, 255, 255], "x = 63 - 9");
        lt.general[0].flip_x = false;
        lt.general[0].rotation = 180.0;
        d.lt_apply(lid(&d), lt, true);
        render(&mut d);
        assert_ne!(px(&d, 54, 54), [255, 255, 255, 255], "(63-9, 63-9)");
    }

    #[test]
    fn cache_is_keyed_by_transform_and_content_and_evicts() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let set = |d: &mut Document, off: f32| {
            let mut lt = d.layers[a].lt.clone();
            lt.general[0].offset = [off, 0.0];
            d.lt_apply(lid(d), lt, true);
            render(d);
        };
        set(&mut d, 2.0);
        assert_eq!(d.lt_cache.slot_count(), 1);
        set(&mut d, 2.0);
        assert_eq!(d.lt_cache.slot_count(), 1, "misma clave: se reutiliza");
        set(&mut d, 3.0);
        assert_eq!(d.lt_cache.slot_count(), 2, "otra transformación: otra ranura");
        // Editar el cel de origen cambia su versión y obliga a recalcular.
        d.set_frame(3);
        paint(&mut d, 20, 20, RED);
        d.set_frame(1);
        render(&mut d);
        assert_eq!(d.lt_cache.slot_count(), 3);
        // Evicción: con presupuesto 0 solo sobrevive lo usado en esta pasada.
        d.lt_cache.tick += 1;
        d.lt_cache.evict(0);
        assert_eq!(d.lt_cache.slot_count(), 0);
        render(&mut d);
        assert_eq!(d.lt_cache.slot_count(), 1, "se recalcula bajo demanda");
        assert!(d.lt_cache_bytes() < LT_CACHE_BUDGET);
        d.lt_toggle();
        assert_eq!(d.lt_cache_bytes(), 0, "apagar libera la caché");
    }

    #[test]
    fn only_dirty_tiles_are_resampled() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].scale = [0.5, 0.5];
        d.lt_apply(lid(&d), lt, true);
        let plan = d.lt_plan(true);
        d.lt_cache.prepare(&d.layers, &plan, 64, 64, [0, 0, 64, 64]);
        let slot = d.lt_cache.slots.values().next().unwrap();
        assert_eq!(slot.done.iter().filter(|x| **x).count(), 1, "el lienzo de 64×64 es una sola tesela");
        let mut big = Document::new(200, 200);
        big.auto_cel.length = CelLength::OneFrame;
        paint(&mut big, 5, 5, RED);
        let (b, id) = (big.active, big.layers[big.active].id);
        big.lt_add(b, true, LtSource::Cel { layer_id: id, cel_id: 1 }).unwrap();
        let mut lt = big.layers[b].lt.clone();
        lt.general[0].scale = [0.5, 0.5];
        big.lt_apply(id, lt, true);
        let plan = big.lt_plan(true);
        big.lt_cache.prepare(&big.layers, &plan, 200, 200, [0, 0, 64, 64]);
        let slot = big.lt_cache.slots.values().next().unwrap();
        assert_eq!(slot.done.iter().filter(|x| **x).count(), 1, "solo la tesela sucia");
    }

    #[test]
    fn images_are_decoded_lazily_and_fit_the_canvas() {
        let dir = std::env::temp_dir().join(format!("oniri_lt_img_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("big.png");
        image::RgbaImage::from_pixel(256, 128, image::Rgba([0, 0, 255, 255])).save(&p).unwrap();
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, LtSource::Image { path: p.to_string_lossy().into() }).unwrap();
        assert_eq!(d.lt_cache.images.len(), 0, "añadir no decodifica");
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].opacity = 1.0;
        lt.general[0].color = OnionColor::Color;
        lt.general[0].tint = Some([0, 0, 255]);
        d.lt_apply(lid(&d), lt, true);
        render(&mut d);
        assert_eq!(d.lt_cache.images.len(), 1, "la decodificación ya está pedida");
        assert_eq!(px(&d, 32, 32), [255, 255, 255, 255], "mientras se decodifica la entrada no se pinta");
        // Se decodifica en un hilo aparte: se espera a que termine y se repinta.
        let t0 = std::time::Instant::now();
        while d.lt_poll() && t0.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        render(&mut d);
        // 256×128 → 64×32 centrada: (32,32) cae dentro, (32,5) fuera.
        assert_eq!(&px(&d, 32, 32)[..3], &[0, 0, 255]);
        assert_eq!(px(&d, 32, 5), [255, 255, 255, 255]);
        // Cambiar el tamaño del lienzo no obliga a decodificar otra vez: la imagen cruda se conserva.
        let ImgState::Ready(r) = &d.lt_cache.images.values().next().unwrap().state else { panic!("lista") };
        assert_eq!(r.img.dimensions(), (256, 128));
        assert!(r.fitted[&(64, 64)].bytes() < 64 * 64 * 4 * 2);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn undo_redo_one_gesture_is_one_step() {
        let mut d = doc();
        let a = d.active;
        let id = lid(&d);
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let steps = d.undo.len();
        // Un arrastre: muchas actualizaciones sin confirmar y una confirmación.
        for k in 1..=10 {
            let mut lt = d.layers[a].lt.clone();
            lt.general[0].offset = [k as f32, 0.0];
            d.lt_apply(id, lt, false);
        }
        assert!(d.lt_gesture_active());
        assert_eq!(d.undo.len(), steps, "aún sin historial");
        d.lt_commit();
        assert_eq!(d.undo.len(), steps + 1);
        assert_eq!(d.layers[a].lt.general[0].offset, [10.0, 0.0]);
        assert!(d.undo());
        assert_eq!(d.layers[a].lt.general[0].offset, [0.0, 0.0]);
        assert!(d.redo());
        assert_eq!(d.layers[a].lt.general[0].offset, [10.0, 0.0]);
        assert!(d.undo() && d.undo());
        assert!(d.layers[a].lt.is_empty(), "deshacer el alta la quita");
        // Un gesto sin cambios no deja paso.
        let n = d.undo.len();
        let same = d.layers[a].lt.clone();
        d.lt_apply(id, same, true);
        assert_eq!(d.undo.len(), n);
    }

    #[test]
    fn register_onion_adds_neighbours_with_their_look() {
        let mut d = doc();
        let a = d.active;
        d.set_frame(3); // cel 2: anterior = cel 1
        d.onion.prev_count = 1;
        d.onion.next_count = 0;
        let n = d.lt_register_onion(a).unwrap();
        assert_eq!(n, 1);
        let e = &d.layers[a].lt.per_cel[&2][0];
        assert_eq!(e.source, cel_src(&d, 1));
        assert_eq!(e.tint, Some(d.onion.prev_tint));
        assert_eq!(e.opacity, d.onion.opacity_at(1));
        d.set_frame(1);
        d.onion.prev_count = 0;
        d.onion.next_count = 0;
        assert!(d.lt_register_onion(a).is_err());
        assert_eq!(MAX_LT_ENTRIES, 16);
    }

    /// Rellena el cel `cel` de la pista activa de rojo opaco.
    fn fill_cel(d: &mut Document, cel: u32) {
        let a = d.active;
        let s = d.layers[a].cels.get_mut(&cel).unwrap().surf_mut();
        for t in 0..s.tile_count() {
            s.tile_mut_or_create(t).chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&RED));
        }
    }

    #[test]
    fn each_table_has_its_own_cap_and_the_plan_holds_both() {
        let mut d = doc();
        let a = d.active;
        for _ in 0..MAX_LT_ENTRIES {
            d.lt_add(a, true, cel_src(&d, 2)).unwrap();
            d.lt_add(a, false, cel_src(&d, 2)).unwrap();
        }
        assert_eq!(d.lt_plan(false).len(), MAX_LT_PLAN, "las 32 se pintan, también las de arriba");
        assert!(d.lt_add(a, true, cel_src(&d, 2)).is_err());
        assert!(d.lt_add(a, false, cel_src(&d, 2)).is_err());
        // Llenar una no llena la otra.
        d.set_frame(3);
        assert!(d.lt_add(a, false, cel_src(&d, 1)).is_ok());
    }

    #[test]
    fn clean_sampling_ignores_light_table_and_onion() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].opacity = 1.0;
        lt.general[0].color = OnionColor::Color;
        d.lt_apply(lid(&d), lt, true);
        d.onion.enabled = true;
        render(&mut d);
        let shown = d.sample_composite(9.5, 9.5).unwrap();
        assert_ne!(shown, [1.0, 1.0, 1.0], "en pantalla la referencia se ve");
        assert_eq!(d.sample_clean(9.5, 9.5), Some([1.0, 1.0, 1.0]), "el cuentagotas ve el papel");
        assert_eq!(d.sample_clean(4.5, 4.5), Some([1.0, 0.0, 0.0]));
        assert_eq!(d.sample_clean(-1.0, 3.0), None);
        let all = d.render_clean();
        assert_eq!(&all[(9 * 64 + 9) * 4..(9 * 64 + 9) * 4 + 4], &[255, 255, 255, 255]);
    }

    #[test]
    fn strong_reduction_stays_bounded_and_correct() {
        let mut d = Document::new(256, 256);
        d.auto_cel.length = CelLength::OneFrame;
        d.onion.enabled = false;
        paint(&mut d, 0, 0, RED);
        let a = d.active;
        fill_cel(&mut d, 1);
        d.lt_add(a, true, cel_src(&d, 1)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].scale = [0.0, 0.0]; // se acota a MIN_LT_SCALE
        lt.general[0].opacity = 1.0;
        lt.general[0].color = OnionColor::Color;
        d.lt_apply(lid(&d), lt, true);
        assert_eq!(d.layers[a].lt.general[0].scale, [MIN_LT_SCALE; 2]);
        // La edición del frame 1 tapa el dibujo; se mira otro frame vacío con la tabla general.
        d.set_frame(30);
        render(&mut d);
        // 256 × 0,05 ≈ 12,8 px en el centro; el resto, papel.
        assert_ne!(px(&d, 128, 128), [255, 255, 255, 255]);
        assert_eq!(px(&d, 10, 10), [255, 255, 255, 255]);
        assert_eq!(px(&d, 128 + 20, 128), [255, 255, 255, 255]);
    }

    #[test]
    fn editing_a_source_redraws_its_transformed_copy_elsewhere() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].offset = [20.0, 0.0];
        lt.general[0].opacity = 1.0;
        lt.general[0].color = OnionColor::Color;
        d.lt_apply(lid(&d), lt, true);
        d.set_frame(3); // se edita el cel 2, que también es el origen de la copia
        render(&mut d);
        assert_eq!(px(&d, 40, 30), [255, 255, 255, 255]);
        paint(&mut d, 20, 30, RED); // el sucio es solo (20,30); la copia aparece 20 px a la derecha
        assert_ne!(px(&d, 40, 30), [255, 255, 255, 255], "la copia se actualiza fuera del rectángulo sucio");
        // Deshacer también la actualiza.
        assert!(d.undo());
        d.composite_dirty();
        assert_eq!(px(&d, 40, 30), [255, 255, 255, 255]);
    }

    #[test]
    fn cache_is_released_when_nothing_is_drawn_or_the_canvas_changes() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, true, cel_src(&d, 2)).unwrap();
        let mut lt = d.layers[a].lt.clone();
        lt.general[0].offset = [2.0, 1.0];
        d.lt_apply(lid(&d), lt.clone(), true);
        render(&mut d);
        assert_eq!(d.lt_cache.slot_count(), 1);
        lt.general[0].visible = false;
        d.lt_apply(lid(&d), lt.clone(), true);
        render(&mut d);
        assert!(d.lt_cache.is_empty(), "plan vacío: se libera");
        lt.general[0].visible = true;
        d.lt_apply(lid(&d), lt, true);
        render(&mut d);
        assert_eq!(d.lt_cache.slot_count(), 1);
        d.flip_canvas(true).unwrap();
        assert!(d.lt_cache.is_empty(), "cambio de lienzo: se vacía");
        render(&mut d);
        assert_eq!(d.lt_cache.slot_count(), 1, "y se rehace al tamaño nuevo");
    }

    #[test]
    fn deleting_a_cel_takes_its_table_in_the_same_undo_step() {
        let mut d = doc();
        let a = d.active;
        d.lt_add(a, false, cel_src(&d, 2)).unwrap(); // tabla del cel 1
        d.set_frame(3);
        d.lt_add(a, false, cel_src(&d, 1)).unwrap(); // tabla del cel 2
        assert_eq!(d.layers[a].lt.per_cel.len(), 2);
        d.anim_delete_cel(2).unwrap();
        assert!(!d.layers[a].lt.per_cel.contains_key(&2), "la tabla del cel eliminado se va");
        assert!(d.layers[a].lt.per_cel.contains_key(&1));
        assert!(d.undo());
        assert!(d.layers[a].cels.contains_key(&2) && d.layers[a].lt.per_cel.contains_key(&2), "un solo paso lo devuelve todo");
        assert!(d.redo());
        assert!(!d.layers[a].lt.per_cel.contains_key(&2));
    }

    #[test]
    fn undo_shows_the_frame_where_the_change_was_made() {
        let mut d = doc();
        let a = d.active;
        d.set_frame(3);
        d.lt_add(a, true, cel_src(&d, 1)).unwrap();
        d.set_frame(1);
        assert!(d.undo());
        assert_eq!(d.frame, 3);
    }

    #[test]
    fn file_checks_are_cached_until_reloaded() {
        let dir = std::env::temp_dir().join(format!("oniri_lt_stat_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.png").to_string_lossy().into_owned();
        let d = &mut doc();
        assert!(!d.lt_file_exists(&p));
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255])).save(&p).unwrap();
        assert!(!d.lt_file_exists(&p), "la respuesta se reutiliza durante ~1 s");
        d.lt_reload_files();
        assert!(d.lt_file_exists(&p), "recargar vuelve a mirar el disco");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn sanitizing_bounds_every_field() {
        let e = LtEntry { offset: [f32::NAN, 1e9], scale: [0.0, f32::INFINITY], rotation: f32::NAN, opacity: 7.0, ..LtEntry::default() }.sanitized();
        assert_eq!(e.offset, [0.0, 1e5]);
        assert_eq!(e.scale, [MIN_LT_SCALE, 1.0]);
        assert_eq!((e.rotation, e.opacity), (0.0, 1.0));
        let lt = LightTable { general: vec![LtEntry::default(); 40], per_cel: [(1, vec![]), (2, vec![LtEntry::default()])].into() }.sanitized();
        assert_eq!(lt.general.len(), MAX_LT_ENTRIES);
        assert_eq!(lt.per_cel.len(), 1, "las tablas vacías se descartan");
    }
}
