//! Capa de órdenes serializables de Oniri (`enum Command`).
//! Ejecuta la misma lógica que la interfaz sobre `&mut Document` y es 100% comprobable sin ventana.

use super::b64_decode;
use super::b64_encode;
use crate::brush::{BrushPreset, BrushSettings};
use crate::brush_engine::StrokeEngine;
use crate::document::vector::{fit_polyline_to_stroke, rasterize_vector_drawing};
use crate::document::{
    BlendMode, Document, Ease, FillOptions, FillReference, ShadingConfig, ShadingStyle, StrokeIntent,
};
use crate::tiles::TiledSurface;
use eframe::egui;
use image::{imageops::FilterType, ImageEncoder, RgbaImage};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StrokeCmd {
    pub preset: Option<String>,
    pub size: f32,
    pub color: [u8; 4],
    /// Lista de puntos `[x, y, presión]` en coordenadas de documento.
    pub points: Vec<[f32; 3]>,
    #[serde(default)]
    pub erase: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegionFillCmd {
    pub seed: [f32; 2],
    pub color: [u8; 4],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    DocInfo,
    ListLayers,
    ListBrushes,
    TimelineInfo,
    Render {
        frame: Option<i32>,
        max_width: Option<u32>,
        include_onion: Option<bool>,
    },
    RenderKeyframePair {
        layer_id: Option<u32>,
        frame_a: i32,
        frame_b: i32,
        target_frame: i32,
        max_width: Option<u32>,
    },
    StrokeBatch {
        strokes: Vec<StrokeCmd>,
        layer_id: Option<u32>,
    },
    Fill {
        x: f32,
        y: f32,
        color: [u8; 4],
        tolerance: Option<f32>,
        refer_all_layers: Option<bool>,
    },
    MoveLayer {
        layer_id: Option<u32>,
        dx: f32,
        dy: f32,
        rot_deg: Option<f32>,
        scale: Option<[f32; 2]>,
        frame: Option<i32>,
    },
    SegmentRegions {
        reference_layer_id: Option<u32>,
        min_area: Option<u32>,
        max_regions: Option<usize>,
    },
    ColorizeRegions {
        target_layer_name: Option<String>,
        fills: Vec<RegionFillCmd>,
        reference_layer_id: Option<u32>,
        tolerance: Option<f32>,
    },
    ShadingAssist {
        light_angle_deg: f32,
        depth: f32,
        cel: bool,
        shadow_color: [u8; 3],
        shadow_opacity: f32,
        separate_shadow_line: bool,
        shadow_line_color: [u8; 3],
    },
    TraceImage {
        png_base64: String,
        threshold: Option<u8>,
        target_layer_name: Option<String>,
        preset: Option<String>,
        size: Option<f32>,
        color: Option<[u8; 4]>,
        as_vector: Option<bool>,
        draft_guide: Option<bool>,
    },
    BakeVectorInbetween {
        layer_id: Option<u32>,
        frame: i32,
        ease: Option<String>,
    },
    CreateLayer {
        name: String,
        animated: Option<bool>,
        vector: Option<bool>,
        blend: Option<String>,
        clip_below: Option<bool>,
        draft: Option<bool>,
    },
    DeleteLayer {
        layer_id: u32,
    },
    SelectLayer {
        layer_id: u32,
    },
    SetLayerProps {
        layer_id: u32,
        name: Option<String>,
        visible: Option<bool>,
        opacity: Option<f32>,
        blend: Option<String>,
        clip_below: Option<bool>,
        reference: Option<bool>,
        draft: Option<bool>,
    },
    SetFrame {
        frame: i32,
    },
    NewCel {
        frame: Option<i32>,
        copy_previous: Option<bool>,
    },
    DeleteCel {
        cel_id: u32,
    },
    ClearCel,
    Undo,
    Redo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// Imagen PNG opcional en base64 devuelta por `render`, `render_keyframe_pair` o `segment_regions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_png_base64: Option<String>,
}

impl CommandResponse {
    pub fn ok(data: serde_json::Value) -> Self {
        Self { ok: true, error: None, data: Some(data), image_png_base64: None }
    }
    pub fn ok_img(data: serde_json::Value, png_bytes: &[u8]) -> Self {
        Self { ok: true, error: None, data: Some(data), image_png_base64: Some(b64_encode(png_bytes)) }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Self { ok: false, error: Some(msg.into()), data: None, image_png_base64: None }
    }
}

fn parse_preset(name: Option<&str>) -> BrushPreset {
    let Some(n) = name else { return BrushPreset::GPen };
    let lo = n.to_lowercase();
    BrushPreset::ALL
        .into_iter()
        .find(|p| p.name().to_lowercase() == lo || format!("{p:?}").to_lowercase() == lo)
        .unwrap_or(BrushPreset::GPen)
}

fn parse_blend(name: &str) -> Option<BlendMode> {
    let lo = name.to_lowercase();
    BlendMode::ALL_FOLDER
        .into_iter()
        .find(|b| b.name().to_lowercase() == lo || format!("{b:?}").to_lowercase() == lo)
}

fn parse_ease(name: Option<&str>) -> Ease {
    let Some(n) = name else { return Ease::Linear };
    let lo = n.to_lowercase();
    Ease::PRESETS
        .into_iter()
        .find(|e| e.name().to_lowercase() == lo || format!("{e:?}").to_lowercase() == lo)
        .unwrap_or(Ease::Linear)
}

fn encode_png(rgba: &[u8], w: u32, h: u32, max_width: Option<u32>) -> Result<(Vec<u8>, u32, u32), String> {
    let Some(img) = RgbaImage::from_raw(w, h, rgba.to_vec()) else {
        return Err("búfer RGBA inválido".into());
    };
    let mw = max_width.unwrap_or(768).clamp(64, 2048);
    let final_img = if w > mw {
        let nh = ((h as u64 * mw as u64) / w.max(1) as u64).max(1) as u32;
        image::imageops::resize(&img, mw, nh, FilterType::Triangle)
    } else {
        img
    };
    let (ow, oh) = final_img.dimensions();
    let mut out = Vec::new();
    let enc = image::codecs::png::PngEncoder::new(&mut out);
    enc.write_image(&final_img, ow, oh, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("error codificando PNG: {e}"))?;
    Ok((out, ow, oh))
}

fn ensure_writable_layer(
    doc: &mut Document,
    requested_id: Option<u32>,
    allow_edit_existing: bool,
    ai_layers: &mut HashSet<u32>,
    auto_name: &str,
    want_vector: Option<bool>,
) -> Result<usize, String> {
    if let Some(lid) = requested_id {
        let idx = doc.layers.iter().position(|l| l.id == lid).ok_or_else(|| "capa no encontrada".to_string())?;
        if !allow_edit_existing && !ai_layers.contains(&lid) {
            return Err("permiso denegado: activa «Permitir editar capas existentes» para modificar capas del usuario".into());
        }
        doc.active = idx;
        return Ok(idx);
    }
    if let Some(l) = doc.active_layer() {
        if !l.folder && l.paper.is_none() && (allow_edit_existing || ai_layers.contains(&l.id)) {
            return Ok(doc.active);
        }
    }
    // Crea automáticamente una capa segura de trabajo para la IA.
    let idx = if want_vector.unwrap_or(false) {
        doc.add_vector_layer(auto_name, false)
    } else {
        doc.add_layer(false);
        let i = doc.active;
        doc.layers[i].name = auto_name.to_string();
        i
    };
    ai_layers.insert(doc.layers[idx].id);
    Ok(idx)
}

fn surface_to_rgba(surf: &TiledSurface, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for t in surf.allocated_indices() {
        let r = surf.tile_rect(t);
        if let Some(tile) = surf.tile(t) {
            let tw = (r[2] - r[0]) as usize;
            for y in r[1]..r[3] {
                let src = ((y - r[1]) as usize * crate::tiles::TILE as usize) * 4;
                let dst = (y as usize * w as usize + r[0] as usize) * 4;
                out[dst..dst + tw * 4].copy_from_slice(&tile[src..src + tw * 4]);
            }
        }
    }
    out
}

/// Esqueletización Zhang-Suen simplificada sobre mapa binario (1 = trazo, 0 = fondo) para `trace_image`.
fn zhang_suen_thin(src: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut img = src.to_vec();
    let mut to_clear = Vec::new();
    for _ in 0..24 {
        let mut changed = false;
        for pass in 0..2 {
            to_clear.clear();
            for y in 1..(h.saturating_sub(1)) {
                for x in 1..(w.saturating_sub(1)) {
                    let i = y * w + x;
                    if img[i] == 0 {
                        continue;
                    }
                    let p2 = img[(y - 1) * w + x];
                    let p3 = img[(y - 1) * w + x + 1];
                    let p4 = img[y * w + x + 1];
                    let p5 = img[(y + 1) * w + x + 1];
                    let p6 = img[(y + 1) * w + x];
                    let p7 = img[(y + 1) * w + x - 1];
                    let p8 = img[y * w + x - 1];
                    let p9 = img[(y - 1) * w + x - 1];
                    let b = p2 + p3 + p4 + p5 + p6 + p7 + p8 + p9;
                    if !(2..=6).contains(&b) {
                        continue;
                    }
                    let seq = [p2, p3, p4, p5, p6, p7, p8, p9, p2];
                    let a = seq.windows(2).filter(|s| s[0] == 0 && s[1] == 1).count();
                    if a != 1 {
                        continue;
                    }
                    let cond = if pass == 0 {
                        (p2 * p4 * p6 == 0) && (p4 * p6 * p8 == 0)
                    } else {
                        (p2 * p4 * p8 == 0) && (p2 * p6 * p8 == 0)
                    };
                    if cond {
                        to_clear.push(i);
                    }
                }
            }
            if !to_clear.is_empty() {
                changed = true;
                for &idx in &to_clear {
                    img[idx] = 0;
                }
            }
        }
        if !changed {
            break;
        }
    }
    img
}

/// Extrae polilíneas ordenadas desde un mapa de esqueleto binario (8 vecinos).
fn trace_skeleton_polylines(skel: &[u8], w: usize, h: usize, min_len: usize) -> Vec<Vec<[f32; 2]>> {
    let mut visited = vec![false; w * h];
    let mut lines = Vec::new();
    let neighbors: [(i32, i32); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];

    for y in 0..h {
        for x in 0..w {
            let start = y * w + x;
            if skel[start] == 0 || visited[start] {
                continue;
            }
            let mut path = Vec::new();
            let mut cur = (x as i32, y as i32);
            loop {
                let ci = (cur.1 as usize) * w + (cur.0 as usize);
                if visited[ci] {
                    break;
                }
                visited[ci] = true;
                path.push([cur.0 as f32, cur.1 as f32]);
                let mut next = None;
                for &(dx, dy) in &neighbors {
                    let nx = cur.0 + dx;
                    let ny = cur.1 + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h {
                        let ni = (ny as usize) * w + (nx as usize);
                        if skel[ni] != 0 && !visited[ni] {
                            next = Some((nx, ny));
                            break;
                        }
                    }
                }
                match next {
                    Some(n) => cur = n,
                    None => break,
                }
            }
            if path.len() >= min_len {
                lines.push(path);
            }
        }
    }
    lines
}

/// Segmenta regiones cerradas vacías respecto a la máscara de línea (componentes conexas de 4 vecinos).
fn segment_line_art_regions(line_rgba: &[u8], w: u32, h: u32, min_area: u32, max_regions: usize) -> (Vec<serde_json::Value>, Vec<u8>) {
    let (wi, hi) = (w as usize, h as usize);
    let len = wi * hi;
    let mut visited = vec![false; len];
    let mut preview = vec![0u8; len * 4];
    for i in 0..len {
        let p = i * 4;
        if line_rgba[p + 3] > 64 {
            preview[p..p + 4].copy_from_slice(&[20, 20, 20, 255]);
            visited[i] = true;
        } else {
            preview[p..p + 4].copy_from_slice(&[245, 245, 245, 255]);
        }
    }

    let mut q = VecDeque::new();
    let mut regions = Vec::new();
    let palette: [[u8; 3]; 8] = [
        [235, 130, 140], [130, 195, 240], [140, 220, 155], [245, 205, 110],
        [190, 150, 240], [245, 160, 115], [120, 220, 210], [215, 145, 200],
    ];

    let mut next_id = 1u32;
    for y in 0..hi {
        for x in 0..wi {
            let start = y * wi + x;
            if visited[start] {
                continue;
            }
            visited[start] = true;
            q.clear();
            q.push_back((x, y));
            let mut area = 0u32;
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (x, y, x, y);
            let mut touches_border = false;
            let mut pixels = Vec::new();
            while let Some((cx, cy)) = q.pop_front() {
                area += 1;
                if cx == 0 || cy == 0 || cx + 1 == wi || cy + 1 == hi {
                    touches_border = true;
                }
                min_x = min_x.min(cx);
                min_y = min_y.min(cy);
                max_x = max_x.max(cx);
                max_y = max_y.max(cy);
                pixels.push(cy * wi + cx);
                for (nx, ny) in [(cx.wrapping_sub(1), cy), (cx + 1, cy), (cx, cy.wrapping_sub(1)), (cx, cy + 1)] {
                    if nx < wi && ny < hi {
                        let ni = ny * wi + nx;
                        if !visited[ni] {
                            visited[ni] = true;
                            q.push_back((nx, ny));
                        }
                    }
                }
            }
            if touches_border || area < min_area {
                continue;
            }
            let seed = pixels[pixels.len() / 2];
            let sx = (seed % wi) as u32;
            let sy = (seed / wi) as u32;
            let col = palette[(next_id as usize) % palette.len()];
            for &pi in &pixels {
                let p = pi * 4;
                preview[p] = col[0];
                preview[p + 1] = col[1];
                preview[p + 2] = col[2];
                preview[p + 3] = 255;
            }
            regions.push(serde_json::json!({
                "id": next_id,
                "area": area,
                "bbox": [min_x, min_y, max_x + 1, max_y + 1],
                "seed": [sx, sy],
                "color_hint": col,
            }));
            next_id += 1;
            if regions.len() >= max_regions {
                return (regions, preview);
            }
        }
    }
    (regions, preview)
}

/// Ejecuta una orden MCP sobre `doc`.
pub fn execute_command(
    doc: &mut Document,
    fps: u32,
    allow_edit_existing: bool,
    ai_layers: &mut HashSet<u32>,
    cmd: Command,
) -> CommandResponse {
    match cmd {
        Command::DocInfo => {
            let pb = doc.playback_range();
            CommandResponse::ok(serde_json::json!({
                "width": doc.width,
                "height": doc.height,
                "fps": fps,
                "frame": doc.frame,
                "playback_start": pb.start,
                "playback_end": pb.end,
                "active_layer": doc.active_layer().map(|l| l.id),
                "layer_count": doc.layers.len(),
                "armature_count": doc.armatures.len(),
            }))
        }
        Command::ListLayers => {
            let layers: Vec<serde_json::Value> = doc
                .layers
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    serde_json::json!({
                        "index": i,
                        "id": l.id,
                        "name": l.name,
                        "visible": l.visible,
                        "opacity": l.opacity,
                        "blend": l.blend.name(),
                        "animated": l.animated,
                        "vector": l.vector,
                        "folder": l.folder,
                        "clip_below": l.clip_below,
                        "reference": l.reference,
                        "draft": l.draft,
                        "paper": l.paper.is_some(),
                        "active": i == doc.active,
                        "ai_owned": ai_layers.contains(&l.id),
                        "cel_count": l.cels.len(),
                    })
                })
                .collect();
            CommandResponse::ok(serde_json::json!({ "layers": layers }))
        }
        Command::ListBrushes => {
            let brushes: Vec<serde_json::Value> = BrushPreset::ALL
                .into_iter()
                .map(|p| serde_json::json!({ "id": format!("{p:?}"), "name": p.name(), "group": p.group().name(), "eraser": p.is_eraser() }))
                .collect();
            CommandResponse::ok(serde_json::json!({ "brushes": brushes }))
        }
        Command::TimelineInfo => {
            let pb = doc.playback_range();
            let tracks: Vec<serde_json::Value> = doc
                .layers
                .iter()
                .filter(|l| l.animated)
                .map(|l| {
                    let cels: Vec<serde_json::Value> = l
                        .cel_list()
                        .into_iter()
                        .map(|(id, name, start)| serde_json::json!({ "id": id, "name": name, "first_frame": start }))
                        .collect();
                    let tweens: Vec<serde_json::Value> = l
                        .vector_tween
                        .iter()
                        .map(|(f, e)| serde_json::json!({ "frame": f, "ease": e.name() }))
                        .collect();
                    serde_json::json!({ "layer_id": l.id, "name": l.name, "vector": l.vector, "cels": cels, "vector_tweens": tweens })
                })
                .collect();
            CommandResponse::ok(serde_json::json!({
                "fps": fps,
                "frame": doc.frame,
                "start": pb.start,
                "end": pb.end,
                "tracks": tracks,
            }))
        }
        Command::Render { frame, max_width, include_onion } => {
            let saved_frame = doc.frame;
            let saved_onion = doc.onion.enabled;
            if let Some(f) = frame {
                doc.set_frame(f);
            }
            doc.onion.enabled = include_onion.unwrap_or(false);
            doc.mark_all_dirty();
            doc.composite_dirty();
            let rgba = if include_onion.unwrap_or(false) {
                doc.composite.clone()
            } else {
                doc.render_clean()
            };
            let used_frame = doc.frame;
            doc.onion.enabled = saved_onion;
            if frame.is_some() {
                doc.set_frame(saved_frame);
            }
            match encode_png(&rgba, doc.width, doc.height, max_width) {
                Ok((png, ow, oh)) => CommandResponse::ok_img(
                    serde_json::json!({ "frame": used_frame, "width": ow, "height": oh }),
                    &png,
                ),
                Err(e) => CommandResponse::err(e),
            }
        }
        Command::RenderKeyframePair { layer_id, frame_a, frame_b, target_frame, max_width } => {
            let saved_frame = doc.frame;
            let (w, h) = (doc.width, doc.height);
            let grab = |d: &mut Document, f: i32| -> Vec<u8> {
                d.set_frame(f);
                d.mark_all_dirty();
                d.composite_dirty();
                if let Some(lid) = layer_id {
                    if let Some(l) = d.layers.iter().find(|l| l.id == lid) {
                        if let Some(s) = l.surface(f) {
                            return surface_to_rgba(s, w, h);
                        }
                    }
                    return vec![0u8; w as usize * h as usize * 4];
                }
                d.render_clean()
            };
            let a = grab(doc, frame_a);
            let b = grab(doc, frame_b);
            doc.set_frame(saved_frame);

            // Overlay estilo papel cebolla: Frame A en magenta, Frame B en cian sobre fondo blanco.
            let mut overlay = vec![255u8; w as usize * h as usize * 4];
            for i in 0..(w as usize * h as usize) {
                let p = i * 4;
                let la = (a[p] as f32 + a[p + 1] as f32 + a[p + 2] as f32) / (3.0 * 255.0);
                let lb = (b[p] as f32 + b[p + 1] as f32 + b[p + 2] as f32) / (3.0 * 255.0);
                let ink_a = (a[p + 3] as f32 / 255.0) * (1.0 - la);
                let ink_b = (b[p + 3] as f32 / 255.0) * (1.0 - lb);
                let r = (255.0 * (1.0 - ink_b * 0.85)).clamp(0.0, 255.0) as u8;
                let g = (255.0 * (1.0 - (ink_a + ink_b).min(1.0) * 0.8)).clamp(0.0, 255.0) as u8;
                let bl = (255.0 * (1.0 - ink_a * 0.85)).clamp(0.0, 255.0) as u8;
                overlay[p] = r;
                overlay[p + 1] = g;
                overlay[p + 2] = bl;
                overlay[p + 3] = 255;
            }

            let denom = (frame_b - frame_a) as f32;
            let t = if denom.abs() > 1e-4 { (target_frame - frame_a) as f32 / denom } else { 0.5 };
            let png_a = encode_png(&a, w, h, max_width);
            let png_b = encode_png(&b, w, h, max_width);
            let png_ov = encode_png(&overlay, w, h, max_width);
            match (png_a, png_b, png_ov) {
                (Ok((pa, ow, oh)), Ok((pb, _, _)), Ok((po, _, _))) => CommandResponse::ok_img(
                    serde_json::json!({
                        "frame_a": frame_a,
                        "frame_b": frame_b,
                        "target_frame": target_frame,
                        "t": t,
                        "fps": fps,
                        "width": ow,
                        "height": oh,
                        "frame_a_png_base64": b64_encode(&pa),
                        "frame_b_png_base64": b64_encode(&pb),
                    }),
                    &po,
                ),
                _ => CommandResponse::err("error renderizando par de keyframes"),
            }
        }
        Command::StrokeBatch { strokes, layer_id } => {
            if strokes.is_empty() {
                return CommandResponse::ok(serde_json::json!({ "drawn": 0 }));
            }
            let idx = match ensure_writable_layer(doc, layer_id, allow_edit_existing, ai_layers, "IA - Trazos", None) {
                Ok(i) => i,
                Err(e) => return CommandResponse::err(e),
            };
            let is_vec = doc.layers[idx].vector;
            let mut drawn = 0usize;
            if is_vec {
                let (cel, before, pending) = match doc.begin_vector_edit(StrokeIntent::Paint) {
                    Ok(v) => v,
                    Err(e) => return CommandResponse::err(e),
                };
                let mut after = before.clone();
                for s in strokes {
                    if s.points.is_empty() || s.erase {
                        continue;
                    }
                    let preset = parse_preset(s.preset.as_deref());
                    let samples: Vec<([f32; 2], f32)> = s.points.iter().map(|p| ([p[0], p[1]], p[2].clamp(0.05, 1.0))).collect();
                    if let Some(st) = fit_polyline_to_stroke(&samples, 1.5, s.color, preset, s.size.clamp(0.5, 200.0), None) {
                        after.push_stroke(st);
                        drawn += 1;
                    }
                }
                if drawn > 0 {
                    doc.commit_vector_edit(cel, before, after, pending);
                } else {
                    doc.cancel_vector_edit(pending);
                }
            } else {
                for s in strokes {
                    if s.points.is_empty() {
                        continue;
                    }
                    let preset = parse_preset(s.preset.as_deref());
                    let mut bs = BrushSettings::from_preset(preset);
                    bs.size = s.size.clamp(1.0, 200.0);
                    let intent = if s.erase { StrokeIntent::Erase } else { StrokeIntent::Paint };
                    if doc.begin_stroke_for(intent).is_err() {
                        continue;
                    }
                    let mut engine = StrokeEngine::new();
                    let p0 = s.points[0];
                    let dirty0 = doc.stroke_canvas().and_then(|mut c| {
                        engine.begin(&mut c, &bs.params, s.color, s.erase, egui::pos2(p0[0], p0[1]), p0[2].clamp(0.05, 1.0))
                    });
                    if let Some(r) = dirty0 {
                        doc.after_stamp(r);
                    }
                    for pt in &s.points[1..] {
                        let d = doc.stroke_canvas().and_then(|mut c| {
                            engine.move_to(&mut c, egui::pos2(pt[0], pt[1]), pt[2].clamp(0.05, 1.0))
                        });
                        if let Some(r) = d {
                            doc.after_stamp(r);
                        }
                    }
                    let fin = doc.stroke_canvas().and_then(|mut c| engine.finish(&mut c));
                    if let Some(r) = fin {
                        doc.after_stamp(r);
                    }
                    doc.end_stroke();
                    drawn += 1;
                }
            }
            CommandResponse::ok(serde_json::json!({ "drawn": drawn, "layer_id": doc.layers[idx].id }))
        }
        Command::Fill { x, y, color, tolerance, refer_all_layers } => {
            let idx = match ensure_writable_layer(doc, None, allow_edit_existing, ai_layers, "IA - Color", Some(false)) {
                Ok(i) => i,
                Err(e) => return CommandResponse::err(e),
            };
            let opts = FillOptions {
                tolerance: tolerance.unwrap_or(20.0).clamp(0.0, 100.0),
                reference: if refer_all_layers.unwrap_or(true) { FillReference::AllLayers } else { FillReference::Editing },
                ..FillOptions::default()
            };
            let mut fill_engine = oniri_brush_core::SmartFillCore::new();
            match doc.fill_at(x, y, color, &opts, &mut fill_engine) {
                Ok(px) => CommandResponse::ok(serde_json::json!({ "filled_pixels": px, "layer_id": doc.layers[idx].id })),
                Err(e) => CommandResponse::err(e),
            }
        }
        Command::MoveLayer { layer_id, dx, dy, rot_deg, scale, frame } => {
            let lid = match layer_id.or_else(|| doc.active_layer().map(|l| l.id)) {
                Some(id) => id,
                None => return CommandResponse::err("no hay capa activa"),
            };
            if !allow_edit_existing && !ai_layers.contains(&lid) {
                return CommandResponse::err("permiso denegado: activa «Permitir editar capas existentes»");
            }
            let f = frame.unwrap_or(doc.frame);
            if !doc.layers.iter().any(|l| l.id == lid) {
                return CommandResponse::err("capa no encontrada");
            }
            if let Err(e) = doc.motion_add_key(lid, f) {
                return CommandResponse::err(e);
            }
            doc.motion_edit_key(lid, f, |mk| {
                mk.pos = [mk.pos[0] + dx, mk.pos[1] + dy];
                if let Some(r) = rot_deg {
                    mk.rot += r;
                }
                if let Some(s) = scale {
                    mk.scale = s;
                }
            });
            doc.motion_close();
            let k = doc.layers.iter().find(|l| l.id == lid).and_then(|l| l.motion.get(&f)).copied().unwrap_or_default();
            CommandResponse::ok(serde_json::json!({ "layer_id": lid, "frame": f, "pos": k.pos, "rot": k.rot, "scale": k.scale }))
        }
        Command::SegmentRegions { reference_layer_id, min_area, max_regions } => {
            let (w, h) = (doc.width, doc.height);
            let rgba = if let Some(lid) = reference_layer_id {
                let Some(l) = doc.layers.iter().find(|l| l.id == lid) else {
                    return CommandResponse::err("capa de referencia no encontrada");
                };
                match l.surface(doc.frame) {
                    Some(s) => surface_to_rgba(s, w, h),
                    None => return CommandResponse::err("la capa de referencia está vacía"),
                }
            } else {
                // Combina capas visibles de referencia o la capa activa.
                let ref_layer = doc.layers.iter().find(|l| l.visible && l.reference).or_else(|| doc.active_layer());
                match ref_layer.and_then(|l| l.surface(doc.frame)) {
                    Some(s) => surface_to_rgba(s, w, h),
                    None => return CommandResponse::err("no hay líneas en la capa activa o de referencia"),
                }
            };
            let (regions, preview) = segment_line_art_regions(&rgba, w, h, min_area.unwrap_or(24), max_regions.unwrap_or(64).clamp(1, 256));
            match encode_png(&preview, w, h, Some(768)) {
                Ok((png, ow, oh)) => CommandResponse::ok_img(
                    serde_json::json!({ "count": regions.len(), "regions": regions, "width": ow, "height": oh }),
                    &png,
                ),
                Err(e) => CommandResponse::err(e),
            }
        }
        Command::ColorizeRegions { target_layer_name, fills, reference_layer_id, tolerance } => {
            let name = target_layer_name.unwrap_or_else(|| "IA - Color base".into());
            // Marca temporalmente la capa de referencia si se especificó.
            let prev_ref = reference_layer_id.and_then(|rid| {
                doc.layers.iter_mut().find(|l| l.id == rid).map(|l| {
                    let old = l.reference;
                    l.reference = true;
                    (rid, old)
                })
            });
            doc.add_layer(false);
            let tid = doc.layers[doc.active].id;
            doc.layers[doc.active].name = name;
            ai_layers.insert(tid);
            let opts = FillOptions {
                tolerance: tolerance.unwrap_or(25.0).clamp(0.0, 100.0),
                reference: if reference_layer_id.is_some() { FillReference::ReferenceLayers } else { FillReference::AllLayers },
                close_gap: 2,
                ..FillOptions::default()
            };
            let mut total_px = 0u64;
            let mut count = 0usize;
            let mut fill_engine = oniri_brush_core::SmartFillCore::new();
            for f in fills {
                if let Ok(px) = doc.fill_at(f.seed[0], f.seed[1], f.color, &opts, &mut fill_engine) {
                    total_px += px as u64;
                    count += 1;
                }
            }
            if let Some((rid, old)) = prev_ref {
                if let Some(l) = doc.layers.iter_mut().find(|l| l.id == rid) {
                    l.reference = old;
                }
            }
            CommandResponse::ok(serde_json::json!({ "layer_id": tid, "regions_filled": count, "pixels": total_px }))
        }
        Command::ShadingAssist { light_angle_deg, depth, cel, shadow_color, shadow_opacity, separate_shadow_line, shadow_line_color } => {
            let cfg = ShadingConfig {
                light_angle_deg,
                depth,
                style: if cel { ShadingStyle::Cel } else { ShadingStyle::Smooth },
                shadow_color,
                shadow_opacity,
                use_reference_lines: true,
                separate_shadow_line,
                shadow_line_color,
                shadow_line_width: 2,
            };
            match doc.apply_shading_assist(&cfg) {
                Ok((si, li)) => {
                    ai_layers.insert(doc.layers[si].id);
                    let lid = li.map(|i| {
                        ai_layers.insert(doc.layers[i].id);
                        doc.layers[i].id
                    });
                    CommandResponse::ok(serde_json::json!({
                        "shadow_layer_id": doc.layers[si].id,
                        "shadow_line_layer_id": lid,
                    }))
                }
                Err(e) => CommandResponse::err(e),
            }
        }
        Command::TraceImage { png_base64, threshold, target_layer_name, preset, size, color, as_vector, draft_guide } => {
            let bytes = match b64_decode(&png_base64) {
                Ok(b) => b,
                Err(e) => return CommandResponse::err(e),
            };
            let decoded = match image::load_from_memory(&bytes) {
                Ok(img) => img.to_rgba8(),
                Err(e) => return CommandResponse::err(format!("PNG inválido: {e}")),
            };
            let (w, h) = (doc.width, doc.height);
            let resized = if decoded.dimensions() != (w, h) {
                image::imageops::resize(&decoded, w, h, FilterType::Triangle)
            } else {
                decoded
            };
            if draft_guide.unwrap_or(false) {
                let name = target_layer_name.unwrap_or_else(|| "IA - Guía".into());
                doc.add_image_layer(name, &resized, w, h);
                let i = doc.active;
                doc.layers[i].draft = true;
                doc.layers[i].opacity = 0.4;
                ai_layers.insert(doc.layers[i].id);
                return CommandResponse::ok(serde_json::json!({ "layer_id": doc.layers[i].id, "mode": "draft_guide" }));
            }

            let thr = threshold.unwrap_or(140) as f32;
            let (wi, hi) = (w as usize, h as usize);
            let mut bin = vec![0u8; wi * hi];
            for i in 0..(wi * hi) {
                let p = i * 4;
                let a = resized.as_raw()[p + 3] as f32;
                let lum = 0.299 * resized.as_raw()[p] as f32 + 0.587 * resized.as_raw()[p + 1] as f32 + 0.114 * resized.as_raw()[p + 2] as f32;
                if a > 64.0 && lum < thr {
                    bin[i] = 1;
                }
            }
            let thinned = zhang_suen_thin(&bin, wi, hi);
            let polylines = trace_skeleton_polylines(&thinned, wi, hi, 4);
            let use_vec = as_vector.unwrap_or(true);
            let name = target_layer_name.unwrap_or_else(|| "IA - Calco".into());
            let pr = parse_preset(preset.as_deref());
            let sz = size.unwrap_or(3.0).clamp(0.5, 80.0);
            let col = color.unwrap_or([20, 20, 28, 255]);

            if use_vec {
                let idx = doc.add_vector_layer(name, false);
                ai_layers.insert(doc.layers[idx].id);
                let (cel, before, pending) = match doc.begin_vector_edit(StrokeIntent::Paint) {
                    Ok(v) => v,
                    Err(e) => return CommandResponse::err(e),
                };
                let mut after = before.clone();
                let mut count = 0usize;
                for pl in &polylines {
                    let samples: Vec<([f32; 2], f32)> = pl.iter().map(|&p| (p, 0.85)).collect();
                    if let Some(st) = fit_polyline_to_stroke(&samples, 1.5, col, pr, sz, None) {
                        after.push_stroke(st);
                        count += 1;
                    }
                }
                doc.commit_vector_edit(cel, before, after, pending);
                CommandResponse::ok(serde_json::json!({ "layer_id": doc.layers[idx].id, "strokes": count, "vector": true }))
            } else {
                let mut draw = crate::document::VectorDrawing::default();
                for pl in &polylines {
                    let samples: Vec<([f32; 2], f32)> = pl.iter().map(|&p| (p, 0.85)).collect();
                    if let Some(st) = fit_polyline_to_stroke(&samples, 1.5, col, pr, sz, None) {
                        draw.push_stroke(st);
                    }
                }
                let surf = rasterize_vector_drawing(&draw, w, h);
                doc.add_layer(false);
                let idx = doc.active;
                doc.layers[idx].name = name;
                doc.layers[idx].static_surf = Some(surf);
                ai_layers.insert(doc.layers[idx].id);
                doc.mark_all_dirty();
                CommandResponse::ok(serde_json::json!({ "layer_id": doc.layers[idx].id, "strokes": draw.strokes.len(), "vector": false }))
            }
        }
        Command::BakeVectorInbetween { layer_id, frame, ease } => {
            let idx = layer_id
                .and_then(|id| doc.layers.iter().position(|l| l.id == id))
                .unwrap_or(doc.active);
            if let Some(e) = ease {
                let start = doc.layers.get(idx).and_then(|l| l.span_at(frame)).map(|s| s.start);
                if let Some(sf) = start {
                    let _ = doc.set_vector_tween(idx, sf, Some(parse_ease(Some(&e))));
                }
            }
            match doc.bake_vector_inbetween(idx, frame) {
                Ok(cid) => CommandResponse::ok(serde_json::json!({ "cel_id": cid, "frame": frame })),
                Err(e) => CommandResponse::err(e),
            }
        }
        Command::CreateLayer { name, animated, vector, blend, clip_below, draft } => {
            let idx = if vector.unwrap_or(false) {
                doc.add_vector_layer(name, animated.unwrap_or(false))
            } else {
                doc.add_layer(animated.unwrap_or(false));
                let i = doc.active;
                doc.layers[i].name = name;
                i
            };
            if let Some(b) = blend.as_deref().and_then(parse_blend) {
                doc.layers[idx].blend = b;
            }
            if let Some(c) = clip_below {
                doc.layers[idx].clip_below = c;
            }
            if let Some(d) = draft {
                doc.layers[idx].draft = d;
            }
            let lid = doc.layers[idx].id;
            ai_layers.insert(lid);
            doc.mark_all_dirty();
            CommandResponse::ok(serde_json::json!({ "layer_id": lid, "index": idx }))
        }
        Command::DeleteLayer { layer_id } => {
            if !allow_edit_existing && !ai_layers.contains(&layer_id) {
                return CommandResponse::err("permiso denegado: no puedes eliminar capas del usuario");
            }
            let Some(idx) = doc.layers.iter().position(|l| l.id == layer_id) else {
                return CommandResponse::err("capa no encontrada");
            };
            doc.active = idx;
            doc.delete_layer();
            ai_layers.remove(&layer_id);
            CommandResponse::ok(serde_json::json!({ "deleted": layer_id }))
        }
        Command::SelectLayer { layer_id } => {
            let Some(idx) = doc.layers.iter().position(|l| l.id == layer_id) else {
                return CommandResponse::err("capa no encontrada");
            };
            doc.active = idx;
            CommandResponse::ok(serde_json::json!({ "active": layer_id }))
        }
        Command::SetLayerProps { layer_id, name, visible, opacity, blend, clip_below, reference, draft } => {
            if !allow_edit_existing && !ai_layers.contains(&layer_id) {
                return CommandResponse::err("permiso denegado: activa «Permitir editar capas existentes»");
            }
            let Some(l) = doc.layers.iter_mut().find(|l| l.id == layer_id) else {
                return CommandResponse::err("capa no encontrada");
            };
            if let Some(n) = name { l.name = n; }
            if let Some(v) = visible { l.visible = v; }
            if let Some(o) = opacity { l.opacity = o.clamp(0.0, 1.0); }
            if let Some(b) = blend.as_deref().and_then(parse_blend) { l.blend = b; }
            if let Some(c) = clip_below { l.clip_below = c; }
            if let Some(r) = reference { l.reference = r; }
            if let Some(d) = draft { l.draft = d; }
            doc.mark_all_dirty();
            CommandResponse::ok(serde_json::json!({ "layer_id": layer_id }))
        }
        Command::SetFrame { frame } => {
            doc.set_frame(frame);
            CommandResponse::ok(serde_json::json!({ "frame": doc.frame }))
        }
        Command::NewCel { frame, copy_previous } => {
            let f = frame.unwrap_or(doc.frame);
            doc.set_frame(f);
            let res = if copy_previous.unwrap_or(false) {
                doc.anim_copy(f - 1).and_then(|_| doc.anim_paste(f))
            } else {
                doc.anim_new_cel(f)
            };
            match res {
                Ok(()) => CommandResponse::ok(serde_json::json!({ "frame": f })),
                Err(e) => CommandResponse::err(e),
            }
        }
        Command::DeleteCel { cel_id } => {
            match doc.anim_delete_cel(cel_id) {
                Ok(()) => CommandResponse::ok(serde_json::json!({ "deleted_cel": cel_id })),
                Err(e) => CommandResponse::err(e),
            }
        }
        Command::ClearCel => {
            if let Some(l) = doc.active_layer() {
                if !allow_edit_existing && !ai_layers.contains(&l.id) {
                    return CommandResponse::err("permiso denegado: activa «Permitir editar capas existentes»");
                }
            }
            match doc.clear_active() {
                Ok(()) => CommandResponse::ok(serde_json::json!({ "cleared": true })),
                Err(e) => CommandResponse::err(e),
            }
        }
        Command::Undo => CommandResponse::ok(serde_json::json!({ "undone": doc.undo() })),
        Command::Redo => CommandResponse::ok(serde_json::json!({ "redone": doc.redo() })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_doc_stroke_segment_colorize_and_trace() {
        let mut doc = Document::new(96, 96);
        let mut ai = HashSet::new();

        let info = execute_command(&mut doc, 24, true, &mut ai, Command::DocInfo);
        assert!(info.ok);
        assert_eq!(info.data.unwrap()["width"], 96);

        // Trazo raster y render PNG
        let s = execute_command(
            &mut doc,
            24,
            true,
            &mut ai,
            Command::StrokeBatch {
                strokes: vec![StrokeCmd {
                    preset: Some("GPen".into()),
                    size: 6.0,
                    color: [10, 10, 10, 255],
                    points: vec![[16.0, 48.0, 0.9], [80.0, 48.0, 0.9]],
                    erase: false,
                }],
                layer_id: None,
            },
        );
        assert!(s.ok);
        let rend = execute_command(&mut doc, 24, true, &mut ai, Command::Render { frame: None, max_width: Some(96), include_onion: None });
        assert!(rend.ok && rend.image_png_base64.is_some());

        // Protección de capas del usuario cuando allow_edit_existing = false
        let user_id = doc.layers[1].id;
        let denied = execute_command(&mut doc, 24, false, &mut ai, Command::DeleteLayer { layer_id: user_id });
        assert!(!denied.ok);

        // Segmentación y coloreado de una caja cerrada
        let line = execute_command(&mut doc, 24, true, &mut ai, Command::CreateLayer { name: "LineArt".into(), animated: Some(false), vector: Some(false), blend: None, clip_below: None, draft: None });
        let lid = line.data.unwrap()["layer_id"].as_u64().unwrap() as u32;
        let mut box_rgba = vec![0u8; 96 * 96 * 4];
        for i in 20..=76 {
            for (x, y) in [(i, 20), (i, 76), (20, i), (76, i)] {
                let p = (y * 96 + x) * 4;
                box_rgba[p..p + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        doc.layers.iter_mut().find(|l| l.id == lid).unwrap().static_surf = Some(TiledSurface::from_rgba(96, 96, &box_rgba, 96, 96));
        let seg = execute_command(&mut doc, 24, true, &mut ai, Command::SegmentRegions { reference_layer_id: Some(lid), min_area: Some(100), max_regions: Some(8) });
        assert!(seg.ok);
        assert_eq!(seg.data.as_ref().unwrap()["count"], 1);
        let col = execute_command(&mut doc, 24, true, &mut ai, Command::ColorizeRegions {
            target_layer_name: Some("Color".into()),
            fills: vec![RegionFillCmd { seed: [48.0, 48.0], color: [240, 120, 80, 255] }],
            reference_layer_id: Some(lid),
            tolerance: Some(15.0),
        });
        assert!(col.ok);

        // TraceImage sintético -> capa vectorial con trazos
        let (png_bytes, _, _) = encode_png(&box_rgba, 96, 96, None).unwrap();
        let tr = execute_command(&mut doc, 24, true, &mut ai, Command::TraceImage {
            png_base64: b64_encode(&png_bytes),
            threshold: Some(128),
            target_layer_name: Some("Calco".into()),
            preset: None,
            size: Some(3.0),
            color: Some([0, 0, 0, 255]),
            as_vector: Some(true),
            draft_guide: Some(false),
        });
        assert!(tr.ok);
        assert!(tr.data.unwrap()["strokes"].as_u64().unwrap() >= 1);
    }
}
