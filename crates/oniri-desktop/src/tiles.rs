//! Superficie raster dispersa en teselas de 64×64 RGBA (no premultiplicado).
//!
//! Una tesela ausente (`None`) es totalmente transparente y ocupa 8 bytes (el puntero).
//! Un cel de 1920×1080 vacío ocupa ≈4 KB en lugar de 8 MB.

/// Lado de la tesela en píxeles (igual que la granularidad del historial).
pub const TILE: u32 = 64;
pub const TILE_BYTES: usize = (TILE * TILE * 4) as usize;

pub type Tile = Box<[u8]>;

#[inline]
pub fn new_tile() -> Tile {
    vec![0u8; TILE_BYTES].into_boxed_slice()
}

/// Rectángulo `[x0, y0, x1, y1)` en píxeles de documento.
pub type Rect = [u32; 4];

/// Destino de pintura recorrible por bloques contiguos (filas con `stride`).
pub trait Canvas {
    fn size(&self) -> (u32, u32);
    /// Llama a `f(datos, stride_px, origen_x, origen_y, area)` para cada bloque que intersecta
    /// `rect`. `area` está en coordenadas de documento y siempre dentro del bloque.
    /// Si `create` es falso, los bloques inexistentes (transparentes) se omiten.
    fn for_each_chunk_mut(&mut self, rect: Rect, create: bool, f: &mut dyn FnMut(&mut [u8], usize, u32, u32, Rect));
}

/// Búfer plano (útil para tests y herramientas puntuales).
pub struct FlatCanvas<'a> {
    pub buf: &'a mut [u8],
    pub w: u32,
    pub h: u32,
}

impl Canvas for FlatCanvas<'_> {
    fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }
    fn for_each_chunk_mut(&mut self, rect: Rect, _create: bool, f: &mut dyn FnMut(&mut [u8], usize, u32, u32, Rect)) {
        f(self.buf, self.w as usize, 0, 0, rect);
    }
}

#[derive(Clone, Debug)]
pub struct TiledSurface {
    pub w: u32,
    pub h: u32,
    pub tx: u32,
    pub ty: u32,
    tiles: Vec<Option<Tile>>,
    allocated: usize,
}

impl TiledSurface {
    pub fn new(w: u32, h: u32) -> Self {
        let tx = w.div_ceil(TILE);
        let ty = h.div_ceil(TILE);
        Self { w, h, tx, ty, tiles: vec![None; (tx * ty) as usize], allocated: 0 }
    }

    /// Crea una superficie a partir de un búfer RGBA plano; omite las teselas transparentes.
    pub fn from_rgba(w: u32, h: u32, rgba: &[u8], src_w: u32, src_h: u32) -> Self {
        let mut s = Self::new(w, h);
        let cw = src_w.min(w);
        let ch = src_h.min(h);
        let mut scratch = vec![0u8; TILE_BYTES];
        for t in 0..s.tiles.len() {
            let r = s.tile_rect(t);
            let y_end = r[3].min(ch);
            let x_end = r[2].min(cw);
            if y_end <= r[1] || x_end <= r[0] {
                continue;
            }
            let copy_w = (x_end - r[0]) as usize;
            let row_bytes = copy_w * 4;
            let full_tile = (y_end - r[1]) == TILE && copy_w == TILE as usize;
            if !full_tile {
                scratch.fill(0);
            }
            let mut any = false;
            for y in r[1]..y_end {
                let si = ((y * src_w + r[0]) * 4) as usize;
                let di = ((y - r[1]) * TILE * 4) as usize;
                let src_row = &rgba[si..si + row_bytes];
                scratch[di..di + row_bytes].copy_from_slice(src_row);
                if !any {
                    any = src_row.chunks_exact(4).any(|p| p[3] != 0);
                }
            }
            if any {
                s.tiles[t] = Some(scratch.clone().into_boxed_slice());
                s.allocated += 1;
            }
        }
        s
    }

    /// Construye una superficie a partir de una tabla de teselas ya rellena (importadores).
    /// `tiles.len()` debe ser `ceil(w/64) * ceil(h/64)`.
    pub(crate) fn from_tiles(w: u32, h: u32, tiles: Vec<Option<Tile>>) -> Self {
        let tx = w.div_ceil(TILE);
        let ty = h.div_ceil(TILE);
        debug_assert_eq!(tiles.len(), (tx * ty) as usize);
        let allocated = tiles.iter().filter(|t| t.is_some()).count();
        Self { w, h, tx, ty, tiles, allocated }
    }

    /// Ejecuta `f(índice, ranura)` en paralelo sobre las primeras `n` teselas.
    pub(crate) fn par_tiles_mut(&mut self, n: usize, f: impl Fn(usize, &mut Option<Tile>) + Sync + Send) {
        use rayon::prelude::*;
        self.tiles.par_iter_mut().enumerate().take(n).for_each(|(i, s)| f(i, s));
        self.allocated = self.tiles.iter().filter(|t| t.is_some()).count();
    }

    #[inline]
    pub fn tile_count(&self) -> usize {
        self.tiles.len()
    }

    #[inline]
    pub fn tile_index(&self, x: u32, y: u32) -> usize {
        ((y / TILE) * self.tx + x / TILE) as usize
    }

    /// Rectángulo (recortado al documento) de la tesela `t`.
    #[inline]
    pub fn tile_rect(&self, t: usize) -> Rect {
        let t = t as u32;
        let x0 = (t % self.tx) * TILE;
        let y0 = (t / self.tx) * TILE;
        [x0, y0, (x0 + TILE).min(self.w), (y0 + TILE).min(self.h)]
    }

    #[inline]
    pub fn tile(&self, t: usize) -> Option<&[u8]> {
        self.tiles[t].as_deref()
    }

    #[inline]
    pub fn tile_mut(&mut self, t: usize) -> Option<&mut [u8]> {
        self.tiles[t].as_deref_mut()
    }

    pub fn tile_mut_or_create(&mut self, t: usize) -> &mut [u8] {
        if self.tiles[t].is_none() {
            self.allocated += 1;
        }
        self.tiles[t].get_or_insert_with(new_tile)
    }

    /// Reemplaza la tesela `t` y devuelve la anterior.
    pub fn replace_tile(&mut self, t: usize, tile: Option<Tile>) -> Option<Tile> {
        let was_some = self.tiles[t].is_some();
        let now_some = tile.is_some();
        if was_some && !now_some {
            self.allocated -= 1;
        } else if !was_some && now_some {
            self.allocated += 1;
        }
        std::mem::replace(&mut self.tiles[t], tile)
    }

    pub fn clone_tile(&self, t: usize) -> Option<Tile> {
        self.tiles[t].clone()
    }

    /// Libera la tesela si quedó totalmente transparente. Devuelve true si se liberó.
    pub fn compact_tile(&mut self, t: usize) -> bool {
        let empty = match &self.tiles[t] {
            Some(tile) => tile.chunks_exact(4).all(|p| p[3] == 0),
            None => return false,
        };
        if empty {
            self.tiles[t] = None;
            self.allocated -= 1;
        }
        empty
    }

    #[inline]
    pub fn allocated_tiles(&self) -> usize {
        self.allocated
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.allocated == 0
    }

    /// Rectángulo envolvente de las teselas reservadas (`None` si está vacía).
    pub fn tile_bounds(&self) -> Option<Rect> {
        let mut out: Option<Rect> = None;
        for t in self.allocated_indices() {
            let r = self.tile_rect(t);
            out = Some(match out {
                None => r,
                Some(a) => [a[0].min(r[0]), a[1].min(r[1]), a[2].max(r[2]), a[3].max(r[3])],
            });
        }
        out
    }

    /// Bytes reservados (teselas + tabla de punteros).
    pub fn bytes(&self) -> usize {
        self.allocated_tiles() * TILE_BYTES + self.tiles.len() * std::mem::size_of::<Option<Tile>>()
    }

    pub fn clear(&mut self) {
        self.tiles.iter_mut().for_each(|t| *t = None);
        self.allocated = 0;
    }

    /// Índices de teselas reservadas.
    pub fn allocated_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.tiles.iter().enumerate().filter(|(_, t)| t.is_some()).map(|(i, _)| i)
    }

    /// Recorre la fila `y` entre `x0..x1` en tramos por tesela: `f(x_inicio, Some(pixeles) | None, longitud)`.
    #[inline]
    pub fn row_spans(&self, y: u32, x0: u32, x1: u32, mut f: impl FnMut(u32, Option<&[u8]>, u32)) {
        let ty = y / TILE;
        let ly = (y % TILE) as usize;
        let mut x = x0;
        while x < x1 {
            let tx = x / TILE;
            let end = ((tx + 1) * TILE).min(x1);
            let len = end - x;
            let t = (ty * self.tx + tx) as usize;
            match self.tiles[t].as_deref() {
                Some(tile) => {
                    let lx = (x % TILE) as usize;
                    let s = (ly * TILE as usize + lx) * 4;
                    f(x, Some(&tile[s..s + len as usize * 4]), len);
                }
                None => f(x, None, len),
            }
            x = end;
        }
    }

    /// Lee un píxel (transparente si no existe la tesela).
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        if x >= self.w || y >= self.h {
            return [0; 4];
        }
        match self.tiles[self.tile_index(x, y)].as_deref() {
            Some(t) => {
                let i = (((y % TILE) * TILE + x % TILE) * 4) as usize;
                [t[i], t[i + 1], t[i + 2], t[i + 3]]
            }
            None => [0; 4],
        }
    }

    /// Exporta a un búfer RGBA plano (para PNG / tests).
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = vec![0u8; (self.w * self.h * 4) as usize];
        for t in self.allocated_indices() {
            let r = self.tile_rect(t);
            let tile = self.tiles[t].as_deref().unwrap();
            for y in r[1]..r[3] {
                let n = ((r[2] - r[0]) * 4) as usize;
                let si = (((y - r[1]) * TILE) * 4) as usize;
                let di = ((y * self.w + r[0]) * 4) as usize;
                out[di..di + n].copy_from_slice(&tile[si..si + n]);
            }
        }
        out
    }
}

impl Canvas for TiledSurface {
    fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    fn for_each_chunk_mut(&mut self, rect: Rect, create: bool, f: &mut dyn FnMut(&mut [u8], usize, u32, u32, Rect)) {
        let r = [rect[0].min(self.w), rect[1].min(self.h), rect[2].min(self.w), rect[3].min(self.h)];
        if r[2] <= r[0] || r[3] <= r[1] {
            return;
        }
        for ty in r[1] / TILE..=(r[3] - 1) / TILE {
            for tx in r[0] / TILE..=(r[2] - 1) / TILE {
                let t = (ty * self.tx + tx) as usize;
                let (ox, oy) = (tx * TILE, ty * TILE);
                let area = [r[0].max(ox), r[1].max(oy), r[2].min(ox + TILE), r[3].min(oy + TILE)];
                let data: &mut [u8] = if create {
                    if self.tiles[t].is_none() {
                        self.allocated += 1;
                    }
                    self.tiles[t].get_or_insert_with(new_tile)
                } else {
                    match self.tiles[t].as_deref_mut() {
                        Some(d) => d,
                        None => continue,
                    }
                };
                f(data, TILE as usize, ox, oy, area);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Superficie empaquetada (cels "fríos")
// ---------------------------------------------------------------------------

/// Tesela comprimida (representación transitoria al empaquetar o en historial).
pub(crate) enum PackedTile {
    /// Tesela uniforme (un único color RGBA repetido): rellenos planos, teselas vacías reservadas.
    Solid([u8; 4]),
    /// Bloque LZ4 (sin cabecera de tamaño: la tesela descomprimida siempre mide `TILE_BYTES`).
    Lz4(Vec<u8>),
    /// Tesela incompresible (se guarda tal cual, para no crecer).
    Raw(Vec<u8>),
}

impl PackedTile {
    pub(crate) fn bytes(&self) -> usize {
        match self {
            PackedTile::Solid(_) => 4,
            PackedTile::Lz4(b) | PackedTile::Raw(b) => b.len(),
        }
    }
}

pub(crate) fn unpack_tile(p: PackedTile) -> Tile {
    match p {
        PackedTile::Solid(c) => {
            let mut tile = vec![0u8; TILE_BYTES];
            if c != [0; 4] {
                tile.chunks_exact_mut(4).for_each(|px| px.copy_from_slice(&c));
            }
            tile.into_boxed_slice()
        }
        PackedTile::Raw(b) => b.into_boxed_slice(),
        PackedTile::Lz4(b) => {
            let mut tile = vec![0u8; TILE_BYTES];
            let n = lz4_flex::block::decompress_into(&b, &mut tile).expect("tesela LZ4 corrupta");
            debug_assert_eq!(n, TILE_BYTES);
            tile.into_boxed_slice()
        }
    }
}

/// Entrada del índice de una `PackedSurface` (8 bytes por tesela).
/// * `len == SLOT_ABSENT`: tesela no reservada (transparente).
/// * `len == 0`: uniforme; el color RGBA está en `off`.
/// * `len == TILE_BYTES`: cruda en `data[off..off+len]`.
/// * otro `len` (< TILE_BYTES): bloque LZ4 en `data[off..off+len]`.
#[derive(Clone, Copy, Debug)]
struct Slot {
    off: u32,
    len: u32,
}

const SLOT_ABSENT: u32 = u32::MAX;

/// Comprime una tesela usando `scratch` (de al menos `get_maximum_output_size(TILE_BYTES)`).
pub(crate) fn pack_tile(tile: &[u8], scratch: &mut [u8]) -> PackedTile {
    let first = [tile[0], tile[1], tile[2], tile[3]];
    if tile.chunks_exact(4).all(|p| p == first) {
        return PackedTile::Solid(first);
    }
    match lz4_flex::block::compress_into(tile, scratch) {
        Ok(n) if n < TILE_BYTES * 7 / 8 => PackedTile::Lz4(scratch[..n].to_vec()),
        _ => PackedTile::Raw(tile.to_vec()),
    }
}

/// Superficie comprimida: misma geometría que `TiledSurface`; las teselas viven en un único búfer
/// contiguo (LZ4 / crudas) con un índice de 8 bytes por tesela (pocas reservas de heap, sin
/// fragmentación). Se desempaqueta de forma bit-exacta con [`PackedSurface::unpack`].
#[derive(Clone, Debug)]
pub struct PackedSurface {
    pub w: u32,
    pub h: u32,
    pub tx: u32,
    pub ty: u32,
    index: Vec<Slot>,
    data: Vec<u8>,
}

impl PackedSurface {
    /// Bytes reservados (datos + índice).
    pub fn bytes(&self) -> usize {
        self.data.capacity() + self.index.len() * std::mem::size_of::<Slot>()
    }

    pub fn tile_count(&self) -> usize {
        self.index.len()
    }

    pub fn allocated_tiles(&self) -> usize {
        self.index.iter().filter(|s| s.len != SLOT_ABSENT).count()
    }

    pub fn is_empty(&self) -> bool {
        self.index.iter().all(|s| s.len == SLOT_ABSENT)
    }

    /// Desglose para informes: (uniformes, LZ4, crudas, bytes LZ4, bytes crudos).
    pub fn kind_stats(&self) -> (usize, usize, usize, usize, usize) {
        let mut r = (0, 0, 0, 0, 0);
        for s in &self.index {
            match s.len {
                SLOT_ABSENT => {}
                0 => r.0 += 1,
                l if l as usize == TILE_BYTES => {
                    r.2 += 1;
                    r.4 += l as usize;
                }
                l => {
                    r.1 += 1;
                    r.3 += l as usize;
                }
            }
        }
        r
    }

    /// Descomprime la tesela `t` (`None` si no está reservada).
    pub fn tile(&self, t: usize) -> Option<Tile> {
        let s = self.index[t];
        match s.len {
            SLOT_ABSENT => None,
            0 => {
                let c = s.off.to_le_bytes();
                let mut tile = vec![0u8; TILE_BYTES];
                if c != [0; 4] {
                    tile.chunks_exact_mut(4).for_each(|px| px.copy_from_slice(&c));
                }
                Some(tile.into_boxed_slice())
            }
            l if l as usize == TILE_BYTES => Some(self.data[s.off as usize..][..TILE_BYTES].to_vec().into_boxed_slice()),
            l => {
                let mut tile = vec![0u8; TILE_BYTES];
                // Los datos los generamos nosotros: un fallo aquí es un error de programación.
                let n = lz4_flex::block::decompress_into(&self.data[s.off as usize..][..l as usize], &mut tile).expect("tesela LZ4 corrupta");
                debug_assert_eq!(n, TILE_BYTES);
                Some(tile.into_boxed_slice())
            }
        }
    }

    /// Descomprime la tesela `t` dentro de `out` (sin reservar heap). Devuelve `false` si está ausente.
    pub(crate) fn unpack_tile_into(&self, t: usize, out: &mut [u8; TILE_BYTES]) -> bool {
        let s = self.index[t];
        match s.len {
            SLOT_ABSENT => false,
            0 => {
                let c = s.off.to_le_bytes();
                if c == [0; 4] {
                    out.fill(0);
                } else {
                    out.chunks_exact_mut(4).for_each(|px| px.copy_from_slice(&c));
                }
                true
            }
            l if l as usize == TILE_BYTES => {
                out.copy_from_slice(&self.data[s.off as usize..][..TILE_BYTES]);
                true
            }
            l => {
                let n = lz4_flex::block::decompress_into(&self.data[s.off as usize..][..l as usize], out).expect("tesela LZ4 corrupta");
                debug_assert_eq!(n, TILE_BYTES);
                true
            }
        }
    }

    /// Descomprime a una superficie normal (paralelo por teselas).
    pub fn unpack(&self) -> TiledSurface {
        use rayon::prelude::*;
        let tiles: Vec<Option<Tile>> = (0..self.index.len()).into_par_iter().map(|t| self.tile(t)).collect();
        let allocated = tiles.iter().filter(|t| t.is_some()).count();
        TiledSurface { w: self.w, h: self.h, tx: self.tx, ty: self.ty, tiles, allocated }
    }

    /// Rectángulo (recortado al documento) de la tesela `t`.
    pub fn tile_rect(&self, t: usize) -> Rect {
        let t = t as u32;
        let x0 = (t % self.tx) * TILE;
        let y0 = (t / self.tx) * TILE;
        [x0, y0, (x0 + TILE).min(self.w), (y0 + TILE).min(self.h)]
    }

    /// Índices de teselas reservadas.
    pub fn allocated_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.index.iter().enumerate().filter(|(_, s)| s.len != SLOT_ABSENT).map(|(i, _)| i)
    }
}

impl TiledSurface {
    /// Comprime la superficie (paralelo por teselas). No modifica `self`.
    pub fn pack(&self) -> PackedSurface {
        use rayon::prelude::*;
        let max = lz4_flex::block::get_maximum_output_size(TILE_BYTES);
        let packed: Vec<Option<PackedTile>> = self
            .tiles
            .par_iter()
            .map_init(|| vec![0u8; max], |scratch, t| t.as_deref().map(|d| pack_tile(d, scratch)))
            .collect();
        let total: usize = packed
            .iter()
            .flatten()
            .map(|p| match p {
                PackedTile::Solid(_) => 0,
                PackedTile::Lz4(b) | PackedTile::Raw(b) => b.len(),
            })
            .sum();
        let mut data = Vec::with_capacity(total);
        let mut index = Vec::with_capacity(packed.len());
        for p in &packed {
            index.push(match p {
                None => Slot { off: 0, len: SLOT_ABSENT },
                Some(PackedTile::Solid(c)) => Slot { off: u32::from_le_bytes(*c), len: 0 },
                Some(PackedTile::Lz4(b)) | Some(PackedTile::Raw(b)) => {
                    let off = data.len() as u32;
                    data.extend_from_slice(b);
                    Slot { off, len: b.len() as u32 }
                }
            });
        }
        PackedSurface { w: self.w, h: self.h, tx: self.tx, ty: self.ty, index, data }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_surface_is_tiny() {
        let s = TiledSurface::new(1920, 1080);
        assert!(s.bytes() < 8 * 1024);
        assert_eq!(s.allocated_tiles(), 0);
    }

    #[test]
    fn chunks_cover_rect_and_roundtrip() {
        let mut s = TiledSurface::new(200, 100);
        s.for_each_chunk_mut([60, 10, 70, 20], true, &mut |d, stride, ox, oy, a| {
            for y in a[1]..a[3] {
                for x in a[0]..a[2] {
                    let i = (((y - oy) as usize * stride) + (x - ox) as usize) * 4;
                    d[i..i + 4].copy_from_slice(&[1, 2, 3, 255]);
                }
            }
        });
        assert_eq!(s.allocated_tiles(), 2); // cruza la frontera x=64
        assert_eq!(s.pixel(63, 10), [1, 2, 3, 255]);
        assert_eq!(s.pixel(64, 19), [1, 2, 3, 255]);
        assert_eq!(s.pixel(70, 10), [0, 0, 0, 0]);
        let flat = s.to_rgba();
        let back = TiledSurface::from_rgba(200, 100, &flat, 200, 100);
        assert_eq!(back.allocated_tiles(), 2);
        assert_eq!(back.pixel(64, 19), [1, 2, 3, 255]);
    }

    #[test]
    fn row_spans_split_by_tile() {
        let s = TiledSurface::new(200, 10);
        let mut lens = vec![];
        s.row_spans(0, 10, 150, |_, px, n| {
            assert!(px.is_none());
            lens.push(n)
        });
        assert_eq!(lens, vec![54, 64, 22]);
    }

    fn lcg(seed: &mut u32) -> u8 {
        *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (*seed >> 24) as u8
    }

    #[test]
    fn pack_roundtrip_is_bit_exact() {
        let mut s = TiledSurface::new(300, 200);
        let mut seed = 7u32;
        // tesela aleatoria (incompresible)
        s.tile_mut_or_create(0).iter_mut().for_each(|b| *b = lcg(&mut seed));
        // tesela uniforme
        s.tile_mut_or_create(1).chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[10, 20, 30, 255]));
        // tesela reservada pero vacía
        s.tile_mut_or_create(2);
        // tesela dispersa (compresible)
        let t = s.tile_mut_or_create(3);
        for i in (0..TILE_BYTES).step_by(97) {
            t[i] = (i % 251) as u8;
        }
        // tesela con degradado
        let t = s.tile_mut_or_create(6);
        for (i, b) in t.iter_mut().enumerate() {
            *b = (i / 16) as u8;
        }
        let p = s.pack();
        assert_eq!(p.allocated_tiles(), s.allocated_tiles());
        // 0 = cruda, 1 = uniforme, 2 = vacía reservada (uniforme), 3 y 6 = LZ4, el resto ausentes.
        assert_eq!(p.kind_stats().0, 2);
        assert_eq!(p.kind_stats().2, 1);
        assert_eq!(p.kind_stats().1, 2);
        assert_eq!(p.allocated_tiles(), 5);
        assert!(p.bytes() < s.bytes());
        let u = p.unpack();
        assert_eq!((u.w, u.h, u.tx, u.ty), (s.w, s.h, s.tx, s.ty));
        assert_eq!(u.to_rgba(), s.to_rgba());
        assert_eq!(u.allocated_tiles(), s.allocated_tiles());
        for t in 0..s.tile_count() {
            assert_eq!(u.tile(t), s.tile(t), "tesela {t}");
            assert_eq!(p.tile(t).as_deref(), s.tile(t));
        }
    }

    #[test]
    fn packed_empty_surface_is_tiny() {
        let p = TiledSurface::new(1920, 1080).pack();
        assert!(p.is_empty());
        assert!(p.unpack().is_empty());
    }

    #[test]
    fn allocated_tiles_counter_stays_exact() {
        let mut s = TiledSurface::new(192, 128);
        assert_eq!(s.allocated_tiles(), 0);
        assert!(s.is_empty());
        s.tile_mut_or_create(0)[3] = 255;
        assert_eq!(s.allocated_tiles(), 1);
        s.tile_mut_or_create(0)[7] = 128; // already allocated
        assert_eq!(s.allocated_tiles(), 1);
        s.replace_tile(1, Some(new_tile()));
        assert_eq!(s.allocated_tiles(), 2);
        s.compact_tile(1); // empty tile freed
        assert_eq!(s.allocated_tiles(), 1);
        s.replace_tile(0, None);
        assert_eq!(s.allocated_tiles(), 0);
        assert!(s.is_empty());
        let mut rgba = vec![0u8; 192 * 128 * 4];
        rgba[(10 * 192 + 70) * 4 + 3] = 255;
        let s2 = TiledSurface::from_rgba(192, 128, &rgba, 192, 128);
        assert_eq!(s2.allocated_tiles(), 1);
        let mut u = s2.pack().unpack();
        assert_eq!(u.allocated_tiles(), 1);
        u.clear();
        assert_eq!(u.allocated_tiles(), 0);
        assert!(u.is_empty());
    }
}
