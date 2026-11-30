//! Contenedor `.clip` de Clip Studio Paint (big-endian): fragmentos, bloques de píxeles y
//! atributos de offscreen. Solo lectura; todo se lee por referencia sobre el archivo mapeado.

use std::collections::HashMap;

pub const BLOCK: u32 = 256;
const MAGIC: &[u8; 8] = b"CSFCHUNK";

#[inline]
pub fn be32(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

#[inline]
fn be64(d: &[u8], o: usize) -> Option<u64> {
    d.get(o..o + 8).map(|b| u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

/// Vista del contenedor: base SQLite y datos externos (`extrnlid…`) por identificador.
pub struct Container<'a> {
    /// Base de datos SQLite completa (fragmento `CHNKSQLi`).
    pub sqlite: &'a [u8],
    /// Datos externos por id (`extrnlid` + 32 hex), sin la cabecera del fragmento.
    pub externals: HashMap<&'a [u8], &'a [u8]>,
    /// Avisos no fatales (cola truncada, etc.).
    pub warnings: Vec<String>,
}

impl<'a> Container<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, String> {
        if data.len() < 24 || &data[..8] != MAGIC {
            return Err("no es un archivo de Clip Studio (.clip): falta la firma CSFCHUNK".into());
        }
        let mut sqlite: Option<&[u8]> = None;
        let mut externals: HashMap<&[u8], &[u8]> = HashMap::new();
        let mut warnings = Vec::new();
        let mut off = 24usize;
        while off + 16 <= data.len() {
            let ty = &data[off..off + 8];
            if &ty[..4] != b"CHNK" {
                warnings.push(format!("fragmento desconocido en el desplazamiento {off}; se ignora el resto"));
                break;
            }
            let len = be64(data, off + 8).unwrap_or(0) as usize;
            let start = off + 16;
            let Some(end) = start.checked_add(len).filter(|e| *e <= data.len()) else {
                warnings.push(format!("fragmento truncado en el desplazamiento {off}"));
                break;
            };
            let body = &data[start..end];
            match &ty[4..] {
                b"SQLi" => sqlite = Some(body),
                b"Exta" => {
                    // u64 longitud del id (40) | id | u64 longitud de datos | datos
                    let name_len = be64(body, 0).unwrap_or(0) as usize;
                    if name_len > 0 && 8 + name_len + 8 <= body.len() {
                        let id = &body[8..8 + name_len];
                        let dlen = be64(body, 8 + name_len).unwrap_or(0) as usize;
                        let ds = 8 + name_len + 8;
                        let de = ds.saturating_add(dlen).min(body.len());
                        externals.insert(id, &body[ds..de]);
                    }
                }
                _ => {}
            }
            off = end;
        }
        let sqlite = sqlite.ok_or("el archivo no contiene la base de datos (CHNKSQLi)")?;
        Ok(Self { sqlite, externals, warnings })
    }

    /// Datos externos referenciados por una celda (`BlockData`, `TrackActionMixer`, …).
    pub fn external(&self, id: &[u8]) -> Option<&'a [u8]> {
        self.externals.get(id).copied()
    }
}

/// Un registro de bloque dentro de un dato externo de píxeles.
#[derive(Clone, Copy, Debug)]
pub struct BlockRec<'a> {
    /// Posición en la rejilla (fila por fila).
    pub index: u32,
    /// zlib del bloque, o `None` si el bloque está vacío.
    pub zlib: Option<&'a [u8]>,
}

fn is_utf16be(d: &[u8], o: usize, s: &str) -> bool {
    let n = s.len();
    if o + n * 2 > d.len() {
        return false;
    }
    s.bytes().enumerate().all(|(i, c)| d[o + i * 2] == 0 && d[o + i * 2 + 1] == c)
}

/// Recorre los registros `BlockDataBeginChunk … BlockDataEndChunk` (se detiene en las tablas finales
/// `BlockStatus` / `BlockCheckSum`).
pub fn parse_blocks(d: &[u8]) -> Result<Vec<BlockRec<'_>>, String> {
    let mut out = Vec::new();
    let mut o = 0usize;
    while o + 8 <= d.len() {
        let rec_len = be32(d, o).unwrap_or(0) as usize;
        let name_len = be32(d, o + 4).unwrap_or(0);
        if name_len != 19 || !is_utf16be(d, o + 8, "BlockDataBeginChunk") {
            break; // tablas finales u otro contenido
        }
        if rec_len < 104 || o + rec_len > d.len() {
            return Err(format!("registro de bloque truncado en {o}"));
        }
        let rec = &d[o..o + rec_len];
        let index = be32(rec, 46).ok_or("registro corto")?;
        let has = be32(rec, 62).ok_or("registro corto")?;
        let zlib = if has != 0 {
            // u32 (n+4) | u32 LE n | zlib(n)
            let n = rec.get(70..74).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or("registro corto")? as usize;
            let z = rec.get(74..74 + n).ok_or_else(|| format!("zlib fuera del registro del bloque {index}"))?;
            Some(z)
        } else {
            None
        };
        out.push(BlockRec { index, zlib });
        o += rec_len;
    }
    Ok(out)
}

/// Descripción de un offscreen (atributo `Offscreen.Attribute`).
#[derive(Clone, Copy, Debug, Default)]
pub struct OffAttr {
    pub width: u32,
    pub height: u32,
    pub bx: u32,
    pub by: u32,
    pub channel_order: u32,
    pub image_channels: u32,
    pub image_offset: u32,
    pub image_row_bytes: u32,
    pub alpha_row_bytes: u32,
    /// Alfa (0..255) con el que se inicializan los bloques no guardados, si `do_initialize`.
    pub init_alpha: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelKind {
    /// BGRA con plano alfa separado.
    Color,
    /// Gris 8 bit con alfa.
    Gray,
    /// 1 bit con alfa de 1 bit.
    Mono,
    /// Un solo plano (máscaras).
    Alpha,
    Unknown,
}

impl OffAttr {
    pub fn kind(&self) -> PixelKind {
        match (self.channel_order, self.image_channels, self.alpha_row_bytes) {
            (0x21, 4, _) => PixelKind::Color,
            (0x11, 1, 32) => PixelKind::Mono,
            (0x11, 1, _) => PixelKind::Gray,
            (0x01, 0, _) => PixelKind::Alpha,
            _ => PixelKind::Unknown,
        }
    }

    /// Bytes de un bloque descomprimido.
    pub fn block_bytes(&self) -> usize {
        let alpha = self.alpha_row_bytes as usize * BLOCK as usize;
        let image = self.image_row_bytes as usize * BLOCK as usize;
        if self.image_channels == 0 {
            alpha
        } else {
            (self.image_offset as usize).max(alpha) + image
        }
    }

    pub fn parse(a: &[u8]) -> Result<Self, String> {
        let bad = || "atributo de offscreen inválido".to_string();
        if be32(a, 0).ok_or_else(bad)? != 16 {
            return Err(bad());
        }
        let lens = [be32(a, 4).ok_or_else(bad)? as usize, be32(a, 8).ok_or_else(bad)? as usize, be32(a, 12).ok_or_else(bad)? as usize];
        let mut pos = 16usize;
        let mut sections: HashMap<String, Vec<u32>> = HashMap::new();
        for len in lens {
            let end = pos.checked_add(len).filter(|e| *e <= a.len()).ok_or_else(bad)?;
            let nchars = be32(a, pos).ok_or_else(bad)? as usize;
            let mut p = pos + 4;
            let mut name = String::new();
            for i in 0..nchars {
                let hi = *a.get(p + i * 2).ok_or_else(bad)?;
                let lo = *a.get(p + i * 2 + 1).ok_or_else(bad)?;
                name.push(char::from_u32(((hi as u32) << 8) | lo as u32).unwrap_or('?'));
            }
            p += nchars * 2;
            let mut vals = Vec::new();
            while p + 4 <= end {
                vals.push(be32(a, p).ok_or_else(bad)?);
                p += 4;
            }
            sections.insert(name, vals);
            pos = end;
        }
        let v = sections.get("Parameter").ok_or_else(bad)?;
        if v.len() < 18 {
            return Err(bad());
        }
        let mut at = OffAttr {
            width: v[0],
            height: v[1],
            bx: v[2],
            by: v[3],
            channel_order: v[4],
            image_channels: v[6],
            image_offset: v[8],
            image_row_bytes: v[10],
            alpha_row_bytes: v[12],
            init_alpha: None,
        };
        if v[14] != BLOCK || v[15] != BLOCK {
            return Err(format!("tamaño de bloque no soportado {}x{}", v[14], v[15]));
        }
        if at.width > 1 << 20 || at.height > 1 << 20 {
            return Err("offscreen demasiado grande".into());
        }
        if at.bx != at.width.div_ceil(BLOCK) || at.by != at.height.div_ceil(BLOCK) {
            return Err("la rejilla de bloques no coincide con el tamaño".into());
        }
        if let Some(i) = sections.get("InitColor") {
            // [20, do_initialize, alpha, nvalores, 4, valores…]
            if i.len() >= 3 && i[1] != 0 {
                at.init_alpha = Some((i[2] & 0xff) as u8);
            }
        }
        if at.kind() == PixelKind::Unknown {
            return Err(format!("disposición de píxeles desconocida (orden de canales {:#x})", at.channel_order));
        }
        Ok(at)
    }
}

/// Valor del píxel `(x, y)` de un plano (8 bit directo; 1 bit → 0/255, MSB primero).
#[inline]
pub fn plane_value(raw: &[u8], offset: usize, row_bytes: u32, x: usize, y: usize) -> u8 {
    if row_bytes == BLOCK / 8 {
        let byte = raw.get(offset + y * row_bytes as usize + x / 8).copied().unwrap_or(0);
        if byte & (0x80 >> (x % 8)) != 0 {
            255
        } else {
            0
        }
    } else {
        raw.get(offset + y * row_bytes as usize + x).copied().unwrap_or(0)
    }
}

/// Convierte un bloque descomprimido a RGBA 256×256 (no premultiplicado). Devuelve `true` si algún
/// píxel tiene alfa. En modo máscara escribe `[0,0,0,ocultación]` con `ocultación = 255 − valor`.
pub fn block_to_rgba(at: &OffAttr, raw: &[u8], mask: bool, out: &mut [u8]) -> bool {
    debug_assert_eq!(out.len(), (BLOCK * BLOCK * 4) as usize);
    let n = (BLOCK * BLOCK) as usize;
    let mut any = false;
    if mask {
        for i in 0..n {
            let (x, y) = (i & 255, i >> 8);
            let v = plane_value(raw, 0, at.alpha_row_bytes, x, y);
            let hide = 255 - v;
            any |= hide != 0;
            out[i * 4..i * 4 + 4].copy_from_slice(&[0, 0, 0, hide]);
        }
        return any;
    }
    match at.kind() {
        PixelKind::Color if at.alpha_row_bytes == 256 && at.image_row_bytes == 1024 && at.image_offset as usize == n => {
            let (alpha, img) = (&raw[..n], &raw[n..n + n * 4]);
            for ((o, &a), p) in out.chunks_exact_mut(4).zip(alpha).zip(img.chunks_exact(4)) {
                if a == 0 {
                    o.copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    any = true;
                    o.copy_from_slice(&[p[2], p[1], p[0], a]);
                }
            }
        }
        PixelKind::Color => {
            for i in 0..n {
                let (x, y) = (i & 255, i >> 8);
                let a = plane_value(raw, 0, at.alpha_row_bytes, x, y);
                let at_ = at.image_offset as usize + y * at.image_row_bytes as usize + x * 4;
                let px = raw.get(at_..at_ + 3);
                let o = &mut out[i * 4..i * 4 + 4];
                match (a, px) {
                    (0, _) | (_, None) => o.copy_from_slice(&[0, 0, 0, 0]),
                    (a, Some(p)) => {
                        any = true;
                        o.copy_from_slice(&[p[2], p[1], p[0], a]);
                    }
                }
            }
        }
        _ => {
            // gris / 1 bit
            for i in 0..n {
                let (x, y) = (i & 255, i >> 8);
                let a = plane_value(raw, 0, at.alpha_row_bytes, x, y);
                let o = &mut out[i * 4..i * 4 + 4];
                if a == 0 {
                    o.copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    any = true;
                    let g = plane_value(raw, at.image_offset as usize, at.image_row_bytes, x, y);
                    o.copy_from_slice(&[g, g, g, a]);
                }
            }
        }
    }
    any
}

// ---------------------------------------------------------------------------------------------
// Tests con datos sintéticos (no necesitan archivos de muestra)
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
pub(crate) mod synth {
    //! Constructores de contenedores `.clip` mínimos para pruebas.
    use super::*;

    pub fn be32b(v: u32) -> [u8; 4] {
        v.to_be_bytes()
    }

    pub fn utf16(s: &str) -> Vec<u8> {
        s.bytes().flat_map(|c| [0u8, c]).collect()
    }

    pub fn zlib(raw: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(raw).unwrap();
        e.finish().unwrap()
    }

    /// Registro de bloque (con datos si `z` es `Some`).
    pub fn block_record(index: u32, raw_size: u32, z: Option<&[u8]>) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend(be32b(19));
        body.extend(utf16("BlockDataBeginChunk"));
        body.extend(be32b(index));
        body.extend(be32b(raw_size));
        body.extend(be32b(256));
        body.extend(be32b(256));
        match z {
            Some(z) => {
                body.extend(be32b(1));
                body.extend(be32b(z.len() as u32 + 4));
                body.extend((z.len() as u32).to_le_bytes());
                body.extend(z);
            }
            None => body.extend(be32b(0)),
        }
        body.extend(be32b(17));
        body.extend(utf16("BlockDataEndChunk"));
        let mut rec = Vec::new();
        rec.extend(be32b(body.len() as u32 + 4));
        rec.extend(body);
        rec
    }

    /// Atributo de offscreen de color `w × h`.
    pub fn color_attr(w: u32, h: u32, init_alpha: Option<u32>) -> Vec<u8> {
        let (bx, by) = (w.div_ceil(256), h.div_ceil(256));
        let mut param = utf16("Parameter");
        let mut sec_p = Vec::new();
        sec_p.extend(be32b(9));
        sec_p.append(&mut param);
        for v in [w, h, bx, by, 0x21, 1, 4, 5, 65536, 4, 1024, 1, 256, 65536, 256, 256, 8, 8, 0, 0] {
            sec_p.extend(be32b(v));
        }
        let mut sec_i = Vec::new();
        sec_i.extend(be32b(9));
        sec_i.extend(utf16("InitColor"));
        for v in [20, init_alpha.is_some() as u32, init_alpha.unwrap_or(0), 0, 4] {
            sec_i.extend(be32b(v));
        }
        let mut sec_b = Vec::new();
        sec_b.extend(be32b(9));
        sec_b.extend(utf16("BlockSize"));
        for v in [12, bx * by, 4] {
            sec_b.extend(be32b(v));
        }
        let mut a = Vec::new();
        a.extend(be32b(16));
        a.extend(be32b(sec_p.len() as u32));
        a.extend(be32b(sec_i.len() as u32));
        a.extend(be32b(sec_b.len() as u32));
        a.extend(sec_p);
        a.extend(sec_i);
        a.extend(sec_b);
        a
    }

    /// Contenedor completo con una base SQLite dada y datos externos `(id, datos)`.
    pub fn container(sqlite: &[u8], externals: &[(&str, Vec<u8>)]) -> Vec<u8> {
        fn chunk(ty: &[u8; 4], body: &[u8]) -> Vec<u8> {
            let mut c = b"CHNK".to_vec();
            c.extend(ty);
            c.extend((body.len() as u64).to_be_bytes());
            c.extend(body);
            c
        }
        let mut f = b"CSFCHUNK".to_vec();
        f.extend(0u64.to_be_bytes());
        f.extend(24u64.to_be_bytes());
        f.extend(chunk(b"Head", &[0u8; 40]));
        for (id, data) in externals {
            let mut b = Vec::new();
            b.extend(40u64.to_be_bytes());
            b.extend(id.as_bytes());
            b.extend((data.len() as u64).to_be_bytes());
            b.extend(data);
            f.extend(chunk(b"Exta", &b));
        }
        f.extend(chunk(b"SQLi", sqlite));
        f.extend(chunk(b"Foot", &[]));
        let n = f.len() as u64;
        f[8..16].copy_from_slice(&n.to_be_bytes());
        f
    }
}

#[cfg(test)]
mod tests {
    use super::synth::*;
    use super::*;

    #[test]
    fn parses_container_blocks_and_attribute() {
        let mut raw = vec![0u8; 327_680];
        raw[0] = 200; // alfa del píxel (0,0)
        raw[65_536..65_540].copy_from_slice(&[10, 20, 30, 0]); // B,G,R,X
        let z = zlib(&raw);
        let mut data = block_record(0, 327_680, Some(&z));
        data.extend(block_record(1, 327_680, None));
        let id = format!("extrnlid{:032X}", 0xABCDu32);
        let file = container(b"sqlite-bytes", &[(&id, data)]);
        let c = Container::parse(&file).unwrap();
        assert_eq!(c.sqlite, b"sqlite-bytes");
        let ext = c.external(id.as_bytes()).expect("externo");
        let blocks = parse_blocks(ext).unwrap();
        assert_eq!(blocks.len(), 2);
        assert!(blocks[0].zlib.is_some() && blocks[1].zlib.is_none());
        let at = OffAttr::parse(&color_attr(512, 256, None)).unwrap();
        assert_eq!((at.width, at.bx, at.by, at.kind()), (512, 2, 1, PixelKind::Color));
        assert_eq!(at.block_bytes(), 327_680);
        let mut out = vec![0u8; 256 * 256 * 4];
        assert!(block_to_rgba(&at, &raw, false, &mut out));
        assert_eq!(&out[..4], &[30, 20, 10, 200]); // BGR → RGB
        assert_eq!(&out[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn rejects_garbage() {
        assert!(Container::parse(b"nope").is_err());
        assert!(OffAttr::parse(&[0, 0, 0, 1]).is_err());
    }

    #[test]
    fn init_color_is_read() {
        let at = OffAttr::parse(&color_attr(10, 10, Some(0xFFFF_FFFF))).unwrap();
        assert_eq!(at.init_alpha, Some(255));
    }
}
