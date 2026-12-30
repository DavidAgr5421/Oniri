//! Serialización binaria entre procesos (`ONCL` v1) del portapapeles de grupo de cels.
//!
//! Permite copiar un grupo de cels (multi-pista, nombres, teselas LZ4, vectores, claves de
//! movimiento y tweens vectoriales) y pegarlo en otro archivo abierto en una pestaña o en otra
//! ventana/proceso de Oniri (`--new-window`), **sin sobrescribir** el portapapeles de imagen del SO.

use crate::document::{
    check_canvas_size, sanitize_motion, BlendMode, Cel, ClipItem, ClipTrackMeta, Ease, FrameClip, MotionKey, MotionMap, VectorDrawing,
};
use crate::tiles::{TiledSurface, TILE_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"ONCL";
const FORMAT_VERSION: u16 = 1;
const HEADER_LEN: usize = 4 + 2 + 8 + 4 + 4 + 4; // 26 bytes
const MAX_CLIP_BYTES: usize = 256 << 20;
const MAX_CLIP_CELS: usize = 4096;
const MAX_CLIP_ITEMS: usize = 65_536;
const MAX_CLIP_TRACKS: usize = 1024;
const TILE_REC_BYTES: usize = TILE_BYTES + 4;

#[derive(Serialize, Deserialize)]
struct WireMeta {
    tracks: Vec<WireTrackMeta>,
    items: Vec<WireItem>,
    cels: Vec<WireCelMeta>,
}

#[derive(Serialize, Deserialize)]
struct WireTrackMeta {
    name: String,
    vector: bool,
    opacity: f32,
    blend: usize,
    clip_below: bool,
    lock_alpha: bool,
    reference: bool,
    draft: bool,
    color_tag: Option<[u8; 3]>,
    motion: Vec<(i32, MotionKey)>,
    vector_tween: Vec<(i32, Ease)>,
}

#[derive(Serialize, Deserialize)]
struct WireItem {
    row: usize,
    start: i32,
    end: i32,
    layer: u32,
    cel_id: u32,
    cel_idx: usize,
}

#[derive(Serialize, Deserialize)]
struct WireCelMeta {
    name: String,
    vector: Option<VectorDrawing>,
    tile_blob_len: u32,
}

fn encode_cel_tiles(cel: &Cel) -> Vec<u8> {
    let mut raw = Vec::new();
    let surf = cel.to_hot();
    for t in surf.allocated_indices() {
        if let Some(tile) = surf.tile(t) {
            raw.extend_from_slice(&(t as u32).to_le_bytes());
            raw.extend_from_slice(tile);
        }
    }
    lz4_flex::compress_prepend_size(&raw)
}

fn decode_cel_tiles(blob: &[u8], w: u32, h: u32) -> Result<TiledSurface, String> {
    if blob.len() < 4 {
        return Err("bloque de teselas truncado".into());
    }
    let raw_len = u32::from_le_bytes([blob[0], blob[1], blob[2], blob[3]]) as usize;
    let mut surf = TiledSurface::new(w, h);
    let max_raw = surf.tile_count().saturating_mul(TILE_REC_BYTES).min(MAX_CLIP_BYTES);
    if raw_len > max_raw || raw_len % TILE_REC_BYTES != 0 {
        return Err("tamaño de teselas inválido en portapapeles de cels".into());
    }
    let raw = lz4_flex::decompress_size_prepended(blob).map_err(|e| format!("LZ4 inválido: {e}"))?;
    if raw.len() != raw_len {
        return Err("longitud descomprimida inconsistente".into());
    }
    let tile_count = surf.tile_count();
    for rec in raw.chunks_exact(TILE_REC_BYTES) {
        let t = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]) as usize;
        if t >= tile_count {
            return Err("índice de tesela fuera de rango".into());
        }
        surf.replace_tile(t, Some(rec[4..].to_vec().into_boxed_slice()));
    }
    Ok(surf)
}

/// Codifica un `FrameClip` en el formato binario `ONCL` v1 (deduplicando cels compartidos).
pub fn encode_frame_clip(clip: &FrameClip) -> Result<Vec<u8>, String> {
    if clip.tracks.len() > MAX_CLIP_TRACKS {
        return Err("demasiadas pistas en el grupo de cels".into());
    }
    if clip.items.len() > MAX_CLIP_ITEMS {
        return Err("demasiados tramos en el grupo de cels".into());
    }
    check_canvas_size(clip.w, clip.h).map_err(str::to_string)?;

    let mut dedup: HashMap<(usize, u32, u32), usize> = HashMap::new();
    let mut cels_meta = Vec::new();
    let mut blobs = Vec::new();
    let mut items_meta = Vec::with_capacity(clip.items.len());
    let mut blobs_total = 0usize;

    for it in &clip.items {
        let key = (it.row, it.layer, it.cel_id);
        let cel_idx = match dedup.get(&key).copied() {
            Some(idx) => idx,
            None => {
                if cels_meta.len() >= MAX_CLIP_CELS {
                    return Err("demasiados cels distintos en el grupo".into());
                }
                let blob = encode_cel_tiles(&it.cel);
                blobs_total = blobs_total.saturating_add(blob.len());
                if blobs_total > MAX_CLIP_BYTES {
                    return Err("el grupo de cels supera el tamaño máximo del portapapeles".into());
                }
                let idx = cels_meta.len();
                let tile_blob_len = u32::try_from(blob.len()).map_err(|_| "bloque de cel demasiado grande".to_string())?;
                cels_meta.push(WireCelMeta {
                    name: it.cel.name.clone(),
                    vector: it.cel.vector().cloned(),
                    tile_blob_len,
                });
                blobs.push(blob);
                dedup.insert(key, idx);
                idx
            }
        };
        items_meta.push(WireItem {
            row: it.row,
            start: it.start,
            end: it.end,
            layer: it.layer,
            cel_id: it.cel_id,
            cel_idx,
        });
    }

    let tracks_meta = clip
        .tracks
        .iter()
        .map(|t| WireTrackMeta {
            name: t.name.clone(),
            vector: t.vector,
            opacity: t.opacity,
            blend: BlendMode::ALL.iter().position(|b| *b == t.blend.raster_mode()).unwrap_or(0),
            clip_below: t.clip_below,
            lock_alpha: t.lock_alpha,
            reference: t.reference,
            draft: t.draft,
            color_tag: t.color_tag,
            motion: t.motion.iter().map(|(&f, &k)| (f, k)).collect(),
            vector_tween: t.vector_tween.iter().map(|(&f, &e)| (f, e)).collect(),
        })
        .collect();

    let meta_bytes = serde_json::to_vec(&WireMeta {
        tracks: tracks_meta,
        items: items_meta,
        cels: cels_meta,
    })
    .map_err(|e| format!("error serializando metadatos de cels: {e}"))?;

    let meta_len = u32::try_from(meta_bytes.len()).map_err(|_| "metadatos demasiado grandes".to_string())?;
    let total = HEADER_LEN.saturating_add(meta_bytes.len()).saturating_add(blobs_total);
    if total > MAX_CLIP_BYTES {
        return Err("el grupo de cels supera el tamaño máximo del portapapeles".into());
    }

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&clip.clip_id.to_le_bytes());
    out.extend_from_slice(&clip.w.to_le_bytes());
    out.extend_from_slice(&clip.h.to_le_bytes());
    out.extend_from_slice(&meta_len.to_le_bytes());
    out.extend_from_slice(&meta_bytes);
    for blob in blobs {
        out.extend_from_slice(&blob);
    }
    Ok(out)
}

/// Decodifica un buffer `ONCL` v1 en un `FrameClip` con `src_doc = 0` (origen externo).
pub fn decode_frame_clip(bytes: &[u8]) -> Result<FrameClip, String> {
    if bytes.len() < HEADER_LEN {
        return Err("portapapeles de cels truncado".into());
    }
    if bytes.len() > MAX_CLIP_BYTES {
        return Err("portapapeles de cels demasiado grande".into());
    }
    if &bytes[0..4] != MAGIC {
        return Err("firma ONCL inválida".into());
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != FORMAT_VERSION {
        return Err(format!("versión ONCL no soportada: {version}"));
    }
    let clip_id = u64::from_le_bytes(bytes[6..14].try_into().unwrap());
    let w = u32::from_le_bytes(bytes[14..18].try_into().unwrap());
    let h = u32::from_le_bytes(bytes[18..22].try_into().unwrap());
    let meta_len = u32::from_le_bytes(bytes[22..26].try_into().unwrap()) as usize;
    check_canvas_size(w, h).map_err(str::to_string)?;

    let meta_end = HEADER_LEN.checked_add(meta_len).ok_or("cabecera ONCL corrupta")?;
    if meta_end > bytes.len() {
        return Err("metadatos ONCL truncados".into());
    }
    let meta: WireMeta = serde_json::from_slice(&bytes[HEADER_LEN..meta_end]).map_err(|e| format!("JSON ONCL inválido: {e}"))?;
    if meta.tracks.len() > MAX_CLIP_TRACKS || meta.cels.len() > MAX_CLIP_CELS || meta.items.len() > MAX_CLIP_ITEMS {
        return Err("límites ONCL excedidos".into());
    }
    for it in &meta.items {
        if it.cel_idx >= meta.cels.len() || it.row >= meta.tracks.len() {
            return Err("índice inválido en ONCL".into());
        }
    }

    let mut offset = meta_end;
    let mut decoded_cels = Vec::with_capacity(meta.cels.len());
    for cm in meta.cels {
        let blen = cm.tile_blob_len as usize;
        let end = offset.checked_add(blen).ok_or("bloque de cel fuera de rango")?;
        if end > bytes.len() {
            return Err("datos de teselas ONCL truncados".into());
        }
        let surf = decode_cel_tiles(&bytes[offset..end], w, h)?;
        offset = end;
        let mut cel = Cel::new(cm.name, surf);
        if cm.vector.is_some() {
            cel.set_vector(cm.vector);
        }
        cel.pack();
        decoded_cels.push(cel);
    }
    if offset != bytes.len() {
        return Err("bytes sobrantes en ONCL".into());
    }

    let tracks = meta
        .tracks
        .into_iter()
        .map(|t| {
            let mut motion: MotionMap = t.motion.into_iter().collect();
            sanitize_motion(&mut motion);
            let vector_tween: BTreeMap<i32, Ease> = t.vector_tween.into_iter().map(|(f, e)| (f, e.sanitized())).collect();
            ClipTrackMeta {
                name: t.name,
                vector: t.vector,
                opacity: if t.opacity.is_finite() { t.opacity.clamp(0.0, 1.0) } else { 1.0 },
                blend: BlendMode::ALL.get(t.blend).copied().unwrap_or(BlendMode::Normal),
                clip_below: t.clip_below,
                lock_alpha: t.lock_alpha,
                reference: t.reference,
                draft: t.draft,
                color_tag: t.color_tag,
                motion,
                vector_tween,
            }
        })
        .collect();

    let items = meta
        .items
        .into_iter()
        .map(|it| ClipItem {
            row: it.row,
            start: it.start,
            end: it.end,
            layer: it.layer,
            cel_id: it.cel_id,
            cel: decoded_cels[it.cel_idx].clone(),
        })
        .collect();

    Ok(FrameClip { clip_id, src_doc: 0, w, h, tracks, items })
}

/// Ruta por defecto del archivo compartido entre ventanas de Oniri.
pub fn default_clipboard_path() -> PathBuf {
    crate::appearance::Appearance::config_path().with_file_name("clipboard_cels.bin")
}

/// Escribe `clip` de forma atómica en `path`, con reintentos breves ante bloqueos transitorios.
pub fn write_clip_file(path: &Path, clip: &FrameClip) -> Result<(), String> {
    let bytes = encode_frame_clip(clip)?;
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| format!("no se pudo crear carpeta de portapapeles: {e}"))?;
        }
    }
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), clip.clip_id));
    if let Err(e) = std::fs::write(&tmp, &bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("no se pudo escribir portapapeles de cels: {e}"));
    }
    let mut last_err = None;
    for attempt in 0..3 {
        match std::fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let _ = std::fs::remove_file(path);
                match std::fs::rename(&tmp, path) {
                    Ok(()) => return Ok(()),
                    Err(e2) => {
                        last_err = Some(format!("{e}; {e2}"));
                        if attempt < 2 {
                            std::thread::sleep(std::time::Duration::from_millis(15));
                        }
                    }
                }
            }
        }
    }
    let fallback_res = std::fs::write(path, &bytes);
    let _ = std::fs::remove_file(&tmp);
    match fallback_res {
        Ok(()) => Ok(()),
        Err(e3) => Err(format!(
            "no se pudo reemplazar portapapeles de cels ({}; fallback: {e3})",
            last_err.unwrap_or_default()
        )),
    }
}

/// Lee únicamente los primeros 14 bytes de `path` para detectar si otro proceso copió un grupo nuevo.
pub fn peek_clip_id(path: &Path) -> Option<u64> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut hdr = [0u8; 14];
    f.read_exact(&mut hdr).ok()?;
    if &hdr[0..4] != MAGIC {
        return None;
    }
    if u16::from_le_bytes([hdr[4], hdr[5]]) != FORMAT_VERSION {
        return None;
    }
    Some(u64::from_le_bytes(hdr[6..14].try_into().unwrap()))
}

/// Lee y decodifica `path`. Devuelve `Ok(None)` si el archivo no existe.
pub fn read_clip_file(path: &Path) -> Result<Option<FrameClip>, String> {
    let mut retried = false;
    let bytes = loop {
        match std::fs::metadata(path) {
            Ok(m) if m.len() > MAX_CLIP_BYTES as u64 => {
                return Err("archivo de portapapeles de cels demasiado grande".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if !retried {
                    retried = true;
                    std::thread::sleep(std::time::Duration::from_millis(15));
                    continue;
                }
                return Ok(None);
            }
            Err(e) => return Err(format!("error consultando portapapeles de cels: {e}")),
        }
        match std::fs::read(path) {
            Ok(b) => break b,
            Err(e) if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::NotFound) && !retried => {
                retried = true;
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("error leyendo portapapeles de cels: {e}")),
        }
    };
    decode_frame_clip(&bytes).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::BrushPreset;
    use crate::document::{Document, FrameSel, MotionKey, VectorDrawing, VectorPoint, VectorStroke};
    use crate::tiles::Canvas;

    fn dab(d: &mut Document, x: u32, y: u32, rgba: [u8; 4]) {
        d.begin_stroke().unwrap();
        if let Some(mut c) = d.stroke_canvas() {
            c.for_each_chunk_mut([x, y, x + 1, y + 1], true, &mut |buf, stride, ox, oy, a| {
                for py in a[1]..a[3] {
                    for px in a[0]..a[2] {
                        let i = ((py - oy) as usize * stride + (px - ox) as usize) * 4;
                        buf[i..i + 4].copy_from_slice(&rgba);
                    }
                }
            });
        }
        d.end_stroke();
    }

    #[test]
    fn roundtrip_encode_decode_preserves_tracks_vectors_motion_tweens_and_dedups() {
        let mut d = Document::new(64, 64);
        let r_idx = d.active;
        d.layers[r_idx].name = "Tinta".into();
        d.layers[r_idx].color_tag = Some([12, 34, 56]);
        d.layers[r_idx].opacity = 0.75;
        d.set_frame(1);
        d.anim_new_cel(1).unwrap();
        d.anim_set_duration(1, 2).unwrap();
        let c1 = d.layers[r_idx].cel_at(1).unwrap();
        d.anim_rename_cel(c1, "Hero_Idle".into());
        dab(&mut d, 5, 6, [200, 10, 20, 255]);
        // Exposición vinculada en frame 4..6 al mismo cel.
        d.anim_expose(4, c1).unwrap();
        d.anim_set_duration(4, 2).unwrap();
        d.layers[r_idx].motion.insert(
            2,
            MotionKey { pos: [10.0, -5.0], scale: [1.5, 1.5], rot: 0.25, anchor: [32.0, 32.0], opacity: 0.8, ease: Ease::Smooth, over: Default::default() },
        );

        // Segunda pista: vectorial con trazo Bézier y tween.
        d.add_vector_layer("LineaVec", true);
        let v_idx = d.active;
        d.set_frame(1);
        d.anim_new_cel(1).unwrap();
        d.anim_set_duration(1, 3).unwrap();
        let vc = d.layers[v_idx].cel_at(1).unwrap();
        let vd = VectorDrawing {
            strokes: vec![VectorStroke {
                id: 7,
                points: vec![VectorPoint::corner([4.0, 5.0], 3.0), VectorPoint::corner([20.0, 25.0], 6.0)],
                closed: false,
                color: [10, 20, 255, 255],
                preset: BrushPreset::GPen,
                base_size: 4.0,
                params: None,
                fill: Some([255, 0, 0, 128]),
                bone_weights: vec![vec![(1, 1.0)], vec![(1, 1.0)]],
            }],
            next_id: 8,
            serial: 0,
        };
        d.layers[v_idx].cel_mut(vc).unwrap().set_vector(Some(vd.clone()));
        d.layers[v_idx].vector_tween.insert(1, Ease::CubicInOut);

        let mut sel = FrameSel::single(d.layers[r_idx].id, 1, 6);
        sel.add(d.layers[v_idx].id, 1, 4);
        let clip = d.build_frame_clip(&sel).unwrap();
        let bytes = encode_frame_clip(&clip).unwrap();
        let decoded = decode_frame_clip(&bytes).unwrap();

        assert_eq!(decoded.src_doc, 0);
        assert_eq!(decoded.clip_id, clip.clip_id);
        assert_eq!((decoded.w, decoded.h), (64, 64));
        assert_eq!(decoded.tracks.len(), 2);
        assert_eq!(decoded.tracks[0].name, "LineaVec");
        assert!(decoded.tracks[0].vector);
        assert_eq!(decoded.tracks[0].vector_tween.get(&0), Some(&Ease::CubicInOut));
        assert_eq!(decoded.tracks[1].name, "Tinta");
        assert_eq!(decoded.tracks[1].color_tag, Some([12, 34, 56]));
        assert_eq!(decoded.tracks[1].motion.get(&1).map(|m| m.pos), Some([10.0, -5.0]));

        let vec_item = decoded.items.iter().find(|it| it.row == 0).unwrap();
        assert_eq!(vec_item.cel.vector(), Some(&vd));
        let r_items: Vec<&ClipItem> = decoded.items.iter().filter(|it| it.row == 1).collect();
        assert_eq!(r_items.len(), 2);
        assert_eq!(r_items[0].cel.name, "Hero_Idle");
        assert_eq!(r_items[0].cel.to_hot().pixel(5, 6), [200, 10, 20, 255]);
        assert_eq!(r_items[1].cel.to_hot().pixel(5, 6), [200, 10, 20, 255]);
        assert_eq!(r_items[0].cel_id, r_items[1].cel_id);
    }

    #[test]
    fn write_peek_read_clip_file_and_reject_corrupt_data() {
        let mut d = Document::new(32, 32);
        d.anim_new_cel(1).unwrap();
        dab(&mut d, 2, 3, [55, 66, 77, 255]);
        let sel = FrameSel::single(d.layers[d.active].id, 1, 2);
        let clip = d.build_frame_clip(&sel).unwrap();

        let path = std::env::temp_dir().join(format!("oniri_test_cels_{}_{}.bin", std::process::id(), clip.clip_id));
        let _ = std::fs::remove_file(&path);
        assert_eq!(peek_clip_id(&path), None);
        assert!(read_clip_file(&path).unwrap().is_none());

        write_clip_file(&path, &clip).unwrap();
        assert_eq!(peek_clip_id(&path), Some(clip.clip_id));
        let loaded = read_clip_file(&path).unwrap().unwrap();
        assert_eq!(loaded.clip_id, clip.clip_id);
        assert_eq!(loaded.items[0].cel.to_hot().pixel(2, 3), [55, 66, 77, 255]);

        // Sobrescribir el archivo existente actualiza `peek_clip_id` y devuelve el clip nuevo.
        dab(&mut d, 4, 5, [9, 88, 177, 255]);
        let clip2 = d.build_frame_clip(&sel).unwrap();
        assert_ne!(clip2.clip_id, clip.clip_id);
        write_clip_file(&path, &clip2).unwrap();
        assert_eq!(peek_clip_id(&path), Some(clip2.clip_id));
        let loaded2 = read_clip_file(&path).unwrap().unwrap();
        assert_eq!(loaded2.clip_id, clip2.clip_id);
        assert_eq!(loaded2.items[0].cel.to_hot().pixel(4, 5), [9, 88, 177, 255]);
        let _ = std::fs::remove_file(&path);

        assert!(decode_frame_clip(&[]).is_err());
        assert!(decode_frame_clip(b"NOPE012345678901234567890123").is_err());
        let mut bad_ver = encode_frame_clip(&clip).unwrap();
        bad_ver[4] = 99;
        assert!(decode_frame_clip(&bad_ver).is_err());
        let mut trunc = encode_frame_clip(&clip).unwrap();
        trunc.pop();
        assert!(decode_frame_clip(&trunc).is_err());
    }
}
