//! Importación (solo lectura) de archivos `.clip` de Clip Studio Paint.
//!
//! Importa el árbol de capas (carpetas, modo de fusión, opacidad, visibilidad, recorte, máscaras,
//! papel) y la animación (carpetas de animación → capas animadas de Oniri con cels y hoja de
//! exposición recuperada de las pistas `TrackActionMixer*`), el tamaño del lienzo, los fps y el
//! número de frames.
//!
//! # Pipeline
//! 1. El archivo se mapea en memoria; se recorre el contenedor (`container.rs`) y la base SQLite se
//!    deserializa desde memoria (sin archivos temporales).
//! 2. Se planifica el árbol y se recopilan los "trabajos" de píxeles (capa y máscara).
//! 3. Todos los bloques de 256×256 de todas las capas se descomprimen EN PARALELO (rayon) y se
//!    vuelcan directamente a teselas de 64×64 de Oniri; nunca se reservan teselas transparentes y
//!    solo hay un bloque descomprimido por hilo en memoria.
//! 4. Se construyen las capas de Oniri (`Layer`) y se normaliza con `Document::from_layers`.
//!
//! # Decisiones
//! * Cels que son carpetas: se aplanan (composición normal con opacidad y visibilidad de los hijos;
//!   se ignoran modos de fusión y máscaras internas, con aviso).
//! * Capas de texto / vector / relleno: se importa el render que guarda CSP (`LayerRenderMipmap`).
//!   Las capas de corrección / filtro no tienen píxeles y se omiten (consta en el informe).
//! * Máscara de CSP: valor 255 = visible; Oniri guarda la OCULTACIÓN en el alfa (`255 − valor`).

mod binc;
mod container;

use crate::document::{check_load_size, BlendMode, Cel, DocMeta, Document, Layer, MIN_START_FRAME};
use crate::tiles::{new_tile, PackedSurface, Tile, TiledSurface, TILE};
use container::{block_to_rgba, parse_blocks, BlockRec, Container, OffAttr, BLOCK};
use rayon::prelude::*;
use rusqlite::types::Value;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

// ---------------------------------------------------------------------------------------------
// Informe
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize)]
pub struct Skipped {
    pub name: String,
    pub layer_type: i64,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Timings {
    pub container_ms: f32,
    pub database_ms: f32,
    pub plan_ms: f32,
    pub decode_ms: f32,
    pub assemble_ms: f32,
    pub total_ms: f32,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ImportReport {
    pub file: String,
    pub file_bytes: u64,
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub dpi: f64,
    pub fps: u32,
    /// Primer frame de la línea de tiempo importada (< 1 si hay cels en pre-roll).
    pub start_frame: i32,
    /// Último frame.
    pub total_frames: i32,
    /// Frame en el que estaba CSP al guardar (el 1 es el inicio del clip de CSP).
    pub current_frame: i32,
    /// Capas raster importadas (sin contar cels).
    pub layers: u32,
    pub folders: u32,
    /// Carpetas de animación → capas animadas.
    pub anim_layers: u32,
    /// Cels importados en total.
    pub cels: u32,
    pub masks: u32,
    pub paper: bool,
    /// Capas animadas cuya exposición se recuperó de la pista de CSP.
    pub anim_with_track: u32,
    /// Capas animadas sin pista usable (se expone un cel por frame en orden numérico).
    pub anim_fallback: u32,
    pub skipped: Vec<Skipped>,
    pub warnings: Vec<String>,
    pub blocks_total: u64,
    pub blocks_stored: u64,
    pub blocks_failed: u64,
    pub tiles_allocated: u64,
    /// Bytes de píxeles reservados en el documento (teselas + tablas).
    pub pixel_bytes: u64,
    /// De ellos, píxeles descomprimidos (capas estáticas, máscaras y cels calientes).
    pub pixel_hot_bytes: u64,
    /// De ellos, cels comprimidos (LZ4).
    pub pixel_packed_bytes: u64,
    pub timings: Timings,
}

// ---------------------------------------------------------------------------------------------
// Filas SQLite
// ---------------------------------------------------------------------------------------------

#[derive(Default, Clone)]
struct Row(HashMap<String, Value>);

impl Row {
    fn int(&self, k: &str) -> i64 {
        match self.0.get(k) {
            Some(Value::Integer(i)) => *i,
            Some(Value::Real(f)) => *f as i64,
            _ => 0,
        }
    }
    fn real(&self, k: &str) -> f64 {
        match self.0.get(k) {
            Some(Value::Integer(i)) => *i as f64,
            Some(Value::Real(f)) => *f,
            _ => 0.0,
        }
    }
    fn text(&self, k: &str) -> Option<String> {
        match self.0.get(k) {
            Some(Value::Text(s)) => Some(s.clone()),
            Some(Value::Blob(b)) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }
    fn bytes(&self, k: &str) -> Option<&[u8]> {
        match self.0.get(k) {
            Some(Value::Blob(b)) => Some(b),
            Some(Value::Text(s)) => Some(s.as_bytes()),
            _ => None,
        }
    }
    fn is_set(&self, k: &str) -> bool {
        !matches!(self.0.get(k), None | Some(Value::Null))
    }
    fn truthy(&self, k: &str) -> bool {
        match self.0.get(k) {
            Some(Value::Integer(i)) => *i != 0,
            Some(Value::Real(f)) => *f != 0.0,
            Some(Value::Blob(b)) => !b.is_empty(),
            Some(Value::Text(s)) => !s.is_empty(),
            _ => false,
        }
    }
}

/// Lee una tabla completa (vacía si no existe: el esquema varía entre versiones de CSP).
fn read_table(conn: &Connection, table: &str) -> Result<Vec<Row>, String> {
    let exists: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1", [table], |r| r.get(0))
        .map_err(|e| format!("sqlite: {e}"))?;
    if exists == 0 {
        return Ok(Vec::new());
    }
    let mut st = conn.prepare(&format!("SELECT * FROM \"{table}\"")).map_err(|e| format!("sqlite {table}: {e}"))?;
    let names: Vec<String> = st.column_names().into_iter().map(|s| s.to_string()).collect();
    let rows = st
        .query_map([], |r| {
            let mut m = HashMap::with_capacity(names.len());
            for (i, n) in names.iter().enumerate() {
                let v: Value = r.get(i)?;
                if !matches!(v, Value::Null) {
                    m.insert(n.clone(), v);
                }
            }
            Ok(Row(m))
        })
        .map_err(|e| format!("sqlite {table}: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("sqlite {table}: {e}"))
}

fn by_main_id(rows: &[Row]) -> HashMap<i64, usize> {
    rows.iter().enumerate().map(|(i, r)| (r.int("MainId"), i)).collect()
}

// ---------------------------------------------------------------------------------------------
// Decodificación paralela de bloques a teselas
// ---------------------------------------------------------------------------------------------

struct Job<'a> {
    mask: bool,
    attr: OffAttr,
    data: &'a [u8],
    /// Posición del píxel (0,0) del offscreen en el lienzo.
    ox: i64,
    oy: i64,
    /// Píxeles de un cel de animación: se comprimen nada más decodificarlos (pico de RAM bajo).
    pack: bool,
}

/// Superficie decodificada: caliente, o ya comprimida si pertenece a un cel.
enum Surf {
    Hot(TiledSurface),
    Packed(PackedSurface),
}

impl Surf {
    fn into_hot(self) -> TiledSurface {
        match self {
            Surf::Hot(s) => s,
            Surf::Packed(p) => p.unpack(),
        }
    }
}

/// Superficie en construcción: una tesela por `Mutex` (un bloque de 256 toca como mucho 5×5 teselas
/// y los bloques solo se solapan en los bordes de tesela).
struct Builder {
    w: u32,
    h: u32,
    tx: u32,
    tiles: Vec<Mutex<Option<Tile>>>,
    /// En máscaras: ocultación de los bloques no guardados (se pre-rellena si no es 0).
    default_hide: u8,
}

impl Builder {
    fn new(w: u32, h: u32, mask: bool, attr: &OffAttr) -> Self {
        let (tx, ty) = (w.div_ceil(TILE), h.div_ceil(TILE));
        let default_hide = if mask { 255 - attr.init_alpha.unwrap_or(0) } else { 0 };
        let tiles = (0..tx * ty)
            .map(|_| {
                Mutex::new(if default_hide != 0 {
                    let mut t = new_tile();
                    for p in t.chunks_exact_mut(4) {
                        p[3] = default_hide;
                    }
                    Some(t)
                } else {
                    None
                })
            })
            .collect();
        Self { w, h, tx, tiles, default_hide }
    }

    /// Copia un bloque RGBA 256×256 (esquina en `(x0, y0)` del lienzo, `vw × vh` píxeles válidos).
    fn blit(&self, rgba: &[u8], x0: i64, y0: i64, vw: u32, vh: u32) {
        let (rx0, ry0) = (x0.max(0), y0.max(0));
        let (rx1, ry1) = ((x0 + vw as i64).min(self.w as i64), (y0 + vh as i64).min(self.h as i64));
        if rx1 <= rx0 || ry1 <= ry0 {
            return;
        }
        let t = TILE as i64;
        for ty in (ry0 / t)..=((ry1 - 1) / t) {
            for tx in (rx0 / t)..=((rx1 - 1) / t) {
                let (sx0, sx1) = (rx0.max(tx * t), rx1.min(tx * t + t));
                let (sy0, sy1) = (ry0.max(ty * t), ry1.min(ty * t + t));
                let n = ((sx1 - sx0) * 4) as usize;
                if self.default_hide == 0 {
                    // nunca se reservan teselas totalmente transparentes
                    let any = (sy0..sy1).any(|y| {
                        let s = (((y - y0) * BLOCK as i64 + (sx0 - x0)) * 4) as usize;
                        rgba[s..s + n].chunks_exact(4).any(|p| p[3] != 0)
                    });
                    if !any {
                        continue;
                    }
                }
                let mut g = self.tiles[(ty * self.tx as i64 + tx) as usize].lock().unwrap();
                let tile = g.get_or_insert_with(new_tile);
                for y in sy0..sy1 {
                    let s = (((y - y0) * BLOCK as i64 + (sx0 - x0)) * 4) as usize;
                    let d = (((y - ty * t) * t + (sx0 - tx * t)) * 4) as usize;
                    tile[d..d + n].copy_from_slice(&rgba[s..s + n]);
                }
            }
        }
    }

    fn finish(self) -> TiledSurface {
        let tiles: Vec<Option<Tile>> = self.tiles.into_iter().map(|m| m.into_inner().unwrap()).collect();
        TiledSurface::from_tiles(self.w, self.h, tiles)
    }
}

struct Scratch {
    z: flate2::Decompress,
    raw: Vec<u8>,
    rgba: Vec<u8>,
}

impl Scratch {
    fn new() -> Self {
        Self { z: flate2::Decompress::new(true), raw: Vec::new(), rgba: vec![0u8; (BLOCK * BLOCK * 4) as usize] }
    }
}

/// Descomprime `z` en `out` (de tamaño exacto `need`). `false` si el flujo está dañado o es corto.
fn inflate_into(z: &mut flate2::Decompress, input: &[u8], out: &mut Vec<u8>, need: usize) -> bool {
    z.reset(true);
    out.clear();
    out.resize(need, 0);
    match z.decompress(input, out, flate2::FlushDecompress::Finish) {
        Ok(_) => z.total_out() as usize >= need,
        Err(_) => false,
    }
}

struct DecodeStats {
    stored: AtomicUsize,
    failed: AtomicUsize,
}

/// Descodifica todos los trabajos por lotes. `on_progress` se llama desde el hilo que invoca.
/// Las superficies de cels (`Job::pack`) salen ya comprimidas.
fn decode_jobs(jobs: &[Job], w: u32, h: u32, on_progress: &dyn Fn(f32), report: &mut ImportReport) -> Vec<Surf> {
    let mut out = Vec::with_capacity(jobs.len());
    let batch_size = (64 * 1024 * 1024 / (w as usize * h as usize * 4).max(1)).clamp(2, 8);
    let nb = jobs.len().div_ceil(batch_size).max(1);
    for (bi, batch) in jobs.chunks(batch_size).enumerate() {
        let prog = |p: f32| on_progress((bi as f32 + p) / nb as f32);
        let surfs = decode_batch(batch, w, h, &prog, report);
        let packed: Vec<Surf> = batch
            .iter()
            .zip(surfs)
            .collect::<Vec<_>>()
            .into_par_iter()
            .map(|(j, s)| if j.pack { Surf::Packed(s.pack()) } else { Surf::Hot(s) })
            .collect();
        out.extend(packed);
    }
    on_progress(1.0);
    out
}

fn decode_batch(jobs: &[Job], w: u32, h: u32, on_progress: &dyn Fn(f32), report: &mut ImportReport) -> Vec<TiledSurface> {
    let builders: Vec<Builder> = jobs.iter().map(|j| Builder::new(w, h, j.mask, &j.attr)).collect();
    let lists: Vec<Vec<BlockRec>> = jobs.par_iter().map(|j| parse_blocks(j.data).unwrap_or_default()).collect();
    let tasks: Vec<(usize, BlockRec)> = lists.iter().enumerate().flat_map(|(ji, l)| l.iter().map(move |b| (ji, *b))).collect();
    let total = tasks.len().max(1);
    report.blocks_total += tasks.len() as u64;
    let done = AtomicUsize::new(0);
    let stats = DecodeStats { stored: AtomicUsize::new(0), failed: AtomicUsize::new(0) };

    std::thread::scope(|s| {
        let worker = s.spawn(|| {
            tasks.par_iter().for_each_init(Scratch::new, |sc, (ji, rec)| {
                let (job, b) = (&jobs[*ji], &builders[*ji]);
                decode_block(job, b, rec, &stats, sc);
                done.fetch_add(1, Ordering::Relaxed);
            });
        });
        while !worker.is_finished() {
            on_progress(done.load(Ordering::Relaxed) as f32 / total as f32);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = worker.join();
    });
    report.blocks_stored += stats.stored.load(Ordering::Relaxed) as u64;
    report.blocks_failed += stats.failed.load(Ordering::Relaxed) as u64;
    builders.into_iter().map(Builder::finish).collect()
}

fn decode_block(job: &Job, b: &Builder, rec: &BlockRec, stats: &DecodeStats, sc: &mut Scratch) {
    let at = &job.attr;
    if rec.index >= at.bx * at.by {
        return;
    }
    let (bx, by) = (rec.index % at.bx, rec.index / at.bx);
    let (x0, y0) = (job.ox + (bx * BLOCK) as i64, job.oy + (by * BLOCK) as i64);
    let (vw, vh) = (BLOCK.min(at.width - bx * BLOCK), BLOCK.min(at.height - by * BLOCK));
    let Some(z) = rec.zlib else {
        // Bloque no guardado: solo importa si el offscreen se inicializa con color (no máscaras).
        if !job.mask {
            if let Some(a) = at.init_alpha.filter(|a| *a != 0) {
                for p in sc.rgba.chunks_exact_mut(4) {
                    p.copy_from_slice(&[255, 255, 255, a]);
                }
                b.blit(&sc.rgba, x0, y0, vw, vh);
            }
        }
        return;
    };
    stats.stored.fetch_add(1, Ordering::Relaxed);
    let need = at.block_bytes();
    if !inflate_into(&mut sc.z, z, &mut sc.raw, need) {
        stats.failed.fetch_add(1, Ordering::Relaxed);
        return;
    }
    block_to_rgba(at, &sc.raw, job.mask, &mut sc.rgba);
    b.blit(&sc.rgba, x0, y0, vw, vh);
}

// ---------------------------------------------------------------------------------------------
// Planificación del árbol
// ---------------------------------------------------------------------------------------------

enum PlanKind {
    Raster { px: Option<usize> },
    Folder { kids: Vec<Plan> },
    Paper([u8; 3]),
    Anim { cels: Vec<CelPlan>, curve: Option<binc::CelCurve>, fallback_reason: Option<String> },
}

struct Plan {
    row: usize,
    kind: PlanKind,
    mask: Option<usize>,
}

struct CelPlan {
    name: String,
    /// Capas a aplanar de abajo arriba: (fila, trabajo de píxeles, opacidad acumulada).
    parts: Vec<(usize, Option<usize>, f32)>,
    /// Máscara del cel (solo cels de una capa): se hornea en el alfa del cel.
    mask: Option<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LKind {
    Root,
    Paper,
    Story,
    Folder,
    AnimFolder,
    Correction,
    Pixels,
}

fn classify(r: &Row) -> LKind {
    let ty = r.int("LayerType");
    if ty == 256 {
        return LKind::Root;
    }
    if ty == 1584 {
        return LKind::Paper;
    }
    if ty == 800 {
        return LKind::Story;
    }
    if r.int("LayerFolder") & 1 != 0 {
        return if r.int("AnimationFolder") == 1 { LKind::AnimFolder } else { LKind::Folder };
    }
    if r.truthy("FilterLayerInfo") || ty & 4096 != 0 {
        return LKind::Correction;
    }
    LKind::Pixels
}

struct Tables {
    layers: Vec<Row>,
    layer_idx: HashMap<i64, usize>,
    mipmap: HashMap<i64, i64>,
    mipmap_info: HashMap<i64, i64>,
    offscreen: HashMap<i64, (Vec<u8>, Vec<u8>)>,
}

impl Tables {
    /// (atributo, id externo) del offscreen base de un `Mipmap`.
    fn offscreen_of(&self, mipmap_id: i64) -> Option<(&[u8], &[u8])> {
        let info = self.mipmap.get(&mipmap_id)?;
        let off = self.mipmap_info.get(info)?;
        let (a, d) = self.offscreen.get(off)?;
        Some((a, d))
    }

    fn children(&self, parent: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut cur = self.layers[parent].int("LayerFirstChildIndex");
        while cur != 0 {
            let Some(&i) = self.layer_idx.get(&cur) else { break };
            if !seen.insert(cur) {
                break; // ciclo
            }
            out.push(i);
            cur = self.layers[i].int("LayerNextIndex");
        }
        out // de abajo hacia arriba
    }
}

struct Planner<'a, 'c> {
    t: &'a Tables,
    c: &'a Container<'c>,
    jobs: Vec<Job<'c>>,
    tracks: &'a HashMap<String, Vec<Vec<u8>>>,
    report: &'a mut ImportReport,
}

fn uuid_key(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_hexdigit()).collect::<String>().to_ascii_lowercase()
}

impl<'a, 'c> Planner<'a, 'c> {
    fn warn(&mut self, m: String) {
        if self.report.warnings.len() < 200 {
            self.report.warnings.push(m);
        }
    }

    fn pixel_job(&mut self, row: usize, mask: bool) -> Option<usize> {
        let t = self.t;
        let r = &t.layers[row];
        let (mm, origin) = if mask {
            (
                r.int("LayerLayerMaskMipmap"),
                (
                    r.int("LayerOffsetX") + r.int("LayerMaskOffsetX") + r.int("LayerMaskOffscrOffsetX"),
                    r.int("LayerOffsetY") + r.int("LayerMaskOffsetY") + r.int("LayerMaskOffscrOffsetY"),
                ),
            )
        } else {
            (
                r.int("LayerRenderMipmap"),
                (r.int("LayerOffsetX") + r.int("LayerRenderOffscrOffsetX"), r.int("LayerOffsetY") + r.int("LayerRenderOffscrOffsetY")),
            )
        };
        if mm == 0 {
            return None;
        }
        let name = r.text("LayerName").unwrap_or_default();
        let (attr_b, id) = t.offscreen_of(mm)?;
        let attr = match OffAttr::parse(attr_b) {
            Ok(a) => a,
            Err(e) => {
                self.warn(format!("«{name}»: {e}"));
                return None;
            }
        };
        let data = self.c.external(id).unwrap_or(&[]);
        self.jobs.push(Job { mask, attr, data, ox: origin.0, oy: origin.1, pack: false });
        Some(self.jobs.len() - 1)
    }

    fn skip(&mut self, row: usize, reason: &str) {
        let t = self.t;
        let r = &t.layers[row];
        self.report.skipped.push(Skipped { name: r.text("LayerName").unwrap_or_default(), layer_type: r.int("LayerType"), reason: reason.into() });
    }

    fn plan_children(&mut self, parent: usize) -> Vec<Plan> {
        let mut out = Vec::new();
        let t = self.t;
        for ci in t.children(parent) {
            if let Some(p) = self.plan_layer(ci) {
                out.push(p);
            }
        }
        out
    }

    fn plan_layer(&mut self, row: usize) -> Option<Plan> {
        let t = self.t;
        let r = &t.layers[row];
        match classify(r) {
            LKind::Root => None,
            LKind::Story => {
                self.skip(row, "capa de información de la obra (cómic), no tiene dibujo");
                None
            }
            LKind::Correction => {
                self.skip(row, "capa de corrección / filtro: no tiene píxeles y Oniri no la soporta");
                None
            }
            LKind::Paper => {
                let ch = |k: &str| (r.real(k) as u64 >> 24) as u8;
                let rgb = if r.is_set("DrawColorMainRed") { [ch("DrawColorMainRed"), ch("DrawColorMainGreen"), ch("DrawColorMainBlue")] } else { [255, 255, 255] };
                self.report.paper = true;
                Some(Plan { row, kind: PlanKind::Paper(rgb), mask: None })
            }
            LKind::Folder => {
                let kids = self.plan_children(row);
                let mask = self.pixel_job(row, true);
                Some(Plan { row, kind: PlanKind::Folder { kids }, mask })
            }
            LKind::AnimFolder => Some(self.plan_anim(row)),
            LKind::Pixels => {
                if r.int("LayerRenderMipmap") == 0 {
                    self.skip(row, "capa sin píxeles (sin render de CSP)");
                    return None;
                }
                if r.is_set("TextLayerString") || r.truthy("VectorNormalStrokeIndex") {
                    // texto / vector: se importa el render guardado por CSP
                }
                let px = self.pixel_job(row, false);
                let mask = self.pixel_job(row, true);
                Some(Plan { row, kind: PlanKind::Raster { px }, mask })
            }
        }
    }

    /// Recoge las capas raster de un cel que es una carpeta (aplanado).
    fn collect_parts(&mut self, row: usize, opacity: f32, out: &mut Vec<(usize, Option<usize>, f32)>) {
        let t = self.t;
        for ci in t.children(row) {
            let r = &t.layers[ci];
            if r.int("LayerVisibility") & 1 == 0 {
                continue;
            }
            let op = opacity * (r.int("LayerOpacity") as f32 / 256.0).clamp(0.0, 1.0);
            match classify(r) {
                LKind::Folder | LKind::AnimFolder => self.collect_parts(ci, op, out),
                LKind::Pixels if r.int("LayerRenderMipmap") != 0 => {
                    let px = self.pixel_job(ci, false);
                    if let Some(j) = px {
                        self.jobs[j].pack = true;
                    }
                    out.push((ci, px, op));
                }
                _ => {}
            }
        }
    }

    fn plan_anim(&mut self, row: usize) -> Plan {
        let mut cels: Vec<CelPlan> = Vec::new();
        let t = self.t;
        for ci in t.children(row) {
            let r = &t.layers[ci];
            let name = r.text("LayerName").unwrap_or_default();
            match classify(r) {
                LKind::Pixels if r.int("LayerRenderMipmap") != 0 => {
                    let px = self.pixel_job(ci, false);
                    if let Some(j) = px {
                        self.jobs[j].pack = true;
                    }
                    let mask = self.pixel_job(ci, true);
                    if let Some(j) = mask {
                        self.jobs[j].pack = true;
                    }
                    let cel_op = (r.int("LayerOpacity") as f32 / 256.0).clamp(0.0, 1.0);
                    cels.push(CelPlan { name, parts: vec![(ci, px, cel_op)], mask });
                }
                LKind::Folder | LKind::AnimFolder => {
                    let mut parts = Vec::new();
                    self.collect_parts(ci, (r.int("LayerOpacity") as f32 / 256.0).clamp(0.0, 1.0), &mut parts);
                    if parts.len() > 1 {
                        self.warn(format!("cel «{name}» es una carpeta: se aplana (se ignoran modos de fusión y máscaras internas)"));
                    }
                    cels.push(CelPlan { name, parts, mask: None });
                }
                _ => self.skip(ci, "elemento de carpeta de animación que no es un cel dibujable"),
            }
        }
        // Pista de CSP
        let uuid = t.layers[row].text("LayerUuid").map(|s| uuid_key(&s)).unwrap_or_default();
        let mut curve = None;
        let mut reason = None;
        match self.tracks.get(&uuid) {
            None => reason = Some("sin pista de tiempo para esta carpeta".to_string()),
            Some(mixers) => {
                let mut last_err = String::from("la pista no contiene ActionNodeClip/ImageCelName");
                for m in mixers {
                    match binc::parse_mixer(m) {
                        Ok(root) => {
                            if let Some(c) = binc::cel_curve(&root) {
                                curve = Some(c);
                                break;
                            }
                        }
                        Err(e) => last_err = e,
                    }
                }
                if curve.is_none() {
                    reason = Some(last_err);
                }
            }
        }
        let mask = self.pixel_job(row, true);
        Plan { row, kind: PlanKind::Anim { cels, curve, fallback_reason: reason }, mask }
    }
}

// ---------------------------------------------------------------------------------------------
// Ensamblado de capas de Oniri
// ---------------------------------------------------------------------------------------------

fn csp_blend(id: i64, folder: bool) -> BlendMode {
    use BlendMode::*;
    match id {
        0 => Normal,
        1 => Darken,
        2 => Multiply,
        3 => ColorBurn,
        4 => LinearBurn,
        5 => Subtract,
        6 => DarkerColor,
        7 => Lighten,
        8 => Screen,
        9 => ColorDodge,
        10 => GlowDodge,
        11 => Add,
        12 => AddGlow,
        13 => LighterColor,
        14 => Overlay,
        15 => SoftLight,
        16 => HardLight,
        17 => VividLight,
        18 => LinearLight,
        19 => PinLight,
        20 => HardMix,
        21 => Difference,
        22 => Exclusion,
        23 => Hue,
        24 => Saturation,
        25 => Color,
        26 => Luminosity,
        30 if folder => PassThrough,
        36 => Divide,
        _ => {
            if folder {
                PassThrough
            } else {
                Normal
            }
        }
    }
}

struct Asm<'a> {
    t: &'a Tables,
    surfaces: Vec<Option<Surf>>,
    next_id: u32,
    w: u32,
    h: u32,
    report: &'a mut ImportReport,
}

fn apply_common(l: &mut Layer, r: &Row, folder: bool) {
    l.visible = r.int("LayerVisibility") & 1 != 0;
    l.opacity = if r.is_set("LayerOpacity") { (r.int("LayerOpacity") as f32 / 256.0).clamp(0.0, 1.0) } else { 1.0 };
    l.blend = csp_blend(r.int("LayerComposite"), folder);
    l.clip_below = r.int("LayerClip") != 0;
    l.locked = r.int("LayerLock") != 0;
    l.draft = r.int("DraftLayer") != 0;
    if folder {
        l.expanded = r.int("LayerFolder") & 16 != 0;
    }
}

/// `dst = src (con opacidad) sobre dst`, mezcla normal con alfa recto.
fn composite_over(dst: &mut TiledSurface, src: &TiledSurface, opacity: f32) {
    let n = src.tile_count().min(dst.tile_count());
    dst.par_tiles_mut(n, |t, slot| {
        let Some(s) = src.tile(t) else { return };
        let d = slot.get_or_insert_with(new_tile);
        for (dp, sp) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
            let sa = sp[3] as f32 / 255.0 * opacity;
            if sa <= 0.0 {
                continue;
            }
            let da = dp[3] as f32 / 255.0;
            let oa = sa + da * (1.0 - sa);
            for c in 0..3 {
                dp[c] = ((sp[c] as f32 * sa + dp[c] as f32 * da * (1.0 - sa)) / oa).round().clamp(0.0, 255.0) as u8;
            }
            dp[3] = (oa * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        if d.chunks_exact(4).all(|p| p[3] == 0) {
            *slot = None;
        }
    });
}

/// Multiplica el alfa de `surf` por `1 − ocultación/255` (máscara de CSP ya convertida).
fn bake_mask(surf: &mut TiledSurface, mask: &TiledSurface) {
    for t in 0..surf.tile_count().min(mask.tile_count()) {
        let Some(m) = mask.tile(t) else { continue };
        if let Some(d) = surf.tile_mut(t) {
            for (p, mp) in d.chunks_exact_mut(4).zip(m.chunks_exact(4)) {
                p[3] = ((p[3] as u32 * (255 - mp[3] as u32) + 127) / 255) as u8;
            }
            surf.compact_tile(t);
        }
    }
}

fn natural_key(name: &str) -> (u64, String) {
    let digits: String = name.chars().take_while(|c| c.is_ascii_digit()).collect();
    (digits.parse().unwrap_or(u64::MAX), name.to_string())
}

impl Asm<'_> {
    fn alloc(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn name(&self, row: usize, fallback: &str) -> String {
        let n = self.t.layers[row].text("LayerName").unwrap_or_default();
        if n.is_empty() {
            fallback.to_string()
        } else {
            n
        }
    }

    fn take_mask(&mut self, l: &mut Layer, r: &Row, mask: Option<usize>) {
        if let Some(j) = mask {
            if let Some(m) = self.take_hot(j) {
                l.mask = Some(m);
                l.mask_enabled = r.int("LayerVisibility") & 2 != 0;
                self.report.masks += 1;
            }
        }
    }

    fn build(&mut self, plans: Vec<Plan>, parent: Option<u32>, out: &mut Vec<Layer>, fps: f64, start_frame: i32) {
        for p in plans {
            let r = self.t.layers[p.row].clone();
            match p.kind {
                PlanKind::Paper(rgb) => {
                    let id = self.alloc();
                    let mut l = Layer::new(id, self.name(p.row, "Papel"), false);
                    apply_common(&mut l, &r, false);
                    l.paper = Some(rgb);
                    l.locked = true;
                    l.parent = parent;
                    out.push(l);
                }
                PlanKind::Raster { px } => {
                    let id = self.alloc();
                    let mut l = Layer::new(id, self.name(p.row, "Capa"), false);
                    apply_common(&mut l, &r, false);
                    l.parent = parent;
                    l.static_surf = Some(px.and_then(|j| self.take_hot(j)).unwrap_or_else(|| TiledSurface::new(self.w, self.h)));
                    self.take_mask(&mut l, &r, p.mask);
                    self.report.layers += 1;
                    out.push(l);
                }
                PlanKind::Folder { kids } => {
                    let id = self.alloc();
                    self.build(kids, Some(id), out, fps, start_frame);
                    let mut l = Layer::new_folder(id, self.name(p.row, "Carpeta"));
                    apply_common(&mut l, &r, true);
                    l.parent = parent;
                    self.take_mask(&mut l, &r, p.mask);
                    self.report.folders += 1;
                    out.push(l);
                }
                PlanKind::Anim { cels, curve, fallback_reason } => {
                    let id = self.alloc();
                    let mut l = Layer::new(id, self.name(p.row, "Animación"), true);
                    apply_common(&mut l, &r, false);
                    l.parent = parent;
                    let names: Vec<String> = cels.iter().map(|c| c.name.clone()).collect();
                    for (i, c) in cels.into_iter().enumerate() {
                        let mask = c.mask.and_then(|j| self.take_hot(j));
                        if mask.is_some() {
                            self.report.masks += 1;
                        }
                        let cel = self.make_cel(c.name, c.parts, mask);
                        l.cels.insert(i as u32 + 1, cel);
                    }
                    l.next_cel = names.len() as u32 + 1;
                    self.expose(&mut l, &names, curve, fallback_reason, fps, start_frame);
                    self.take_mask(&mut l, &r, p.mask);
                    self.report.anim_layers += 1;
                    self.report.cels += names.len() as u32;
                    out.push(l);
                }
            }
        }
    }

    fn take_hot(&mut self, j: usize) -> Option<TiledSurface> {
        self.surfaces[j].take().map(Surf::into_hot)
    }

    /// Construye el cel (siempre frío: comprimido). Si es una única capa a opacidad 1 sin máscara,
    /// reutiliza la superficie ya comprimida durante la decodificación.
    fn make_cel(&mut self, name: String, parts: Vec<(usize, Option<usize>, f32)>, mask: Option<TiledSurface>) -> Cel {
        if parts.len() == 1 && mask.is_none() && (parts[0].2 - 1.0).abs() < 1e-3 {
            match parts[0].1.and_then(|j| self.surfaces[j].take()) {
                Some(Surf::Packed(p)) => return Cel::from_packed(name, p),
                Some(Surf::Hot(s)) => return Self::cold_cel(name, s),
                None => {}
            }
        }
        let mut d = TiledSurface::new(self.w, self.h);
        if parts.len() == 1 {
            if let Some(s) = parts[0].1.and_then(|j| self.take_hot(j)) {
                composite_over(&mut d, &s, parts[0].2);
            }
        } else {
            for (_, px, op) in parts {
                if let Some(s) = px.and_then(|j| self.take_hot(j)) {
                    composite_over(&mut d, &s, op);
                }
            }
        }
        if let Some(m) = mask {
            bake_mask(&mut d, &m);
        }
        Self::cold_cel(name, d)
    }

    fn cold_cel(name: String, s: TiledSurface) -> Cel {
        let mut c = Cel::new(name, s);
        c.pack();
        c
    }

    fn expose(&mut self, l: &mut Layer, names: &[String], curve: Option<binc::CelCurve>, reason: Option<String>, fps: f64, start_frame: i32) {
        let mut raw: BTreeMap<i32, Option<u32>> = BTreeMap::new();
        match curve {
            Some(c) if !c.keys.is_empty() => {
                let tpf = if c.time_rate > 0.0 && fps > 0.0 { c.time_rate / fps } else { 2.5 };
                let to_frame = |t: f64| ((t - c.motion_start + c.time_start) / tpf + 1e-6).round() as i32 - start_frame + 1;
                let mut unknown = 0;
                for (t, v, tag) in &c.keys {
                    let cel = if !tag.is_empty() {
                        names.iter().position(|n| n == tag)
                    } else if *v >= 0.0 {
                        Some(v.round() as usize).filter(|i| *i < names.len())
                    } else {
                        None
                    };
                    if cel.is_none() && !tag.is_empty() {
                        unknown += 1;
                    }
                    raw.insert(to_frame(*t), cel.map(|i| i as u32 + 1));
                }
                // fin del clip: no se muestra nada después
                let end = ((c.time_end / tpf) + 1e-6).round() as i32 - start_frame + 1;
                if let Some((&last, _)) = raw.iter().next_back() {
                    if end > last {
                        raw.entry(end).or_insert(None);
                    }
                }
                if unknown > 0 {
                    self.report.warnings.push(format!("«{}»: {unknown} claves de exposición referencian cels inexistentes", l.name));
                }
                self.report.anim_with_track += 1;
            }
            _ => {
                // Sin pista: un cel por frame en orden numérico de nombre.
                let mut order: Vec<usize> = (0..names.len()).collect();
                order.sort_by_key(|i| natural_key(&names[*i]));
                for (k, i) in order.into_iter().enumerate() {
                    raw.insert(k as i32 + 1, Some(i as u32 + 1));
                }
                self.report.anim_fallback += 1;
                self.report.warnings.push(format!(
                    "«{}»: exposición por defecto (un cel por frame en orden numérico): {}",
                    l.name,
                    reason.unwrap_or_else(|| "pista vacía".into())
                ));
            }
        }
        // Las claves <= 0 se conservan como pre-roll. Las anteriores a `MIN_START_FRAME` colapsan
        // en ese límite (gana la última, es decir, la vigente ahí); luego se quitan vacíos
        // iniciales y claves repetidas (mismo invariante que `Layer::normalize_exposure`).
        for (f, v) in raw {
            l.exposure.insert(f.max(MIN_START_FRAME), v);
        }
        let mut prev: Option<Option<u32>> = None;
        let mut remove = Vec::new();
        for (k, v) in l.exposure.iter() {
            match prev {
                None if v.is_none() => remove.push(*k),
                Some(p) if p == *v => remove.push(*k),
                _ => prev = Some(*v),
            }
        }
        for k in remove {
            l.exposure.remove(&k);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Punto de entrada
// ---------------------------------------------------------------------------------------------

/// Abre un `.clip` (mapeado en memoria) y lo convierte en un `Document` de Oniri.
/// Devuelve `(documento, fps, último frame, informe)`; el primer frame va en `informe.start_frame`.
pub fn import_clip(path: &Path, progress: &dyn Fn(f32)) -> Result<(Document, u32, i32, ImportReport), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("abrir: {e}"))?;
    // SAFETY: solo lectura; si otro proceso trunca el archivo durante la importación, falla el acceso.
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("mapear archivo: {e}"))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    import_clip_bytes(&map, &name, progress)
}

pub fn import_clip_bytes(data: &[u8], name: &str, progress: &dyn Fn(f32)) -> Result<(Document, u32, i32, ImportReport), String> {
    let t_all = Instant::now();
    let mut report = ImportReport { file: name.to_string(), file_bytes: data.len() as u64, ..Default::default() };
    let ms = |t: Instant| t.elapsed().as_secs_f32() * 1000.0;

    // 1. contenedor + base de datos
    let t0 = Instant::now();
    let container = Container::parse(data)?;
    report.warnings.extend(container.warnings.iter().cloned());
    report.timings.container_ms = ms(t0);
    progress(0.01);

    let t0 = Instant::now();
    let mut conn = Connection::open_in_memory().map_err(|e| format!("sqlite: {e}"))?;
    conn.deserialize_read_exact(rusqlite::MAIN_DB, container.sqlite, container.sqlite.len(), true)
        .map_err(|e| format!("base de datos incrustada inválida: {e}"))?;
    let canvas_rows = read_table(&conn, "Canvas")?;
    let canvas = canvas_rows.first().ok_or("el archivo no tiene lienzo (tabla Canvas)")?;
    let dpi = canvas.real("CanvasResolution").max(1.0);
    let px = |v: f64| -> f64 {
        match canvas.int("CanvasUnit") {
            1 => v * dpi / 2.54,
            2 => v * dpi / 25.4,
            3 => v * dpi,
            5 => v * dpi / 72.0,
            _ => v,
        }
    };
    let (cw, ch) = (px(canvas.real("CanvasWidth")).round() as i64, px(canvas.real("CanvasHeight")).round() as i64);
    // Fuera de `u32` (o negativo) queda en 0, que la comprobación común rechaza.
    let (w, h) = (u32::try_from(cw).unwrap_or(0), u32::try_from(ch).unwrap_or(0));
    check_load_size(w, h).map_err(|e| format!("tamaño de lienzo no soportado: {cw}×{ch} ({e})"))?;
    report.canvas_width = w;
    report.canvas_height = h;
    report.dpi = dpi;

    let layers = read_table(&conn, "Layer")?;
    let layer_idx = by_main_id(&layers);
    let to_map = |rows: Vec<Row>, key: &str| -> HashMap<i64, i64> { rows.iter().map(|r| (r.int("MainId"), r.int(key))).collect() };
    let mipmap = to_map(read_table(&conn, "Mipmap")?, "BaseMipmapInfo");
    let mipmap_info = to_map(read_table(&conn, "MipmapInfo")?, "Offscreen");
    let offscreen: HashMap<i64, (Vec<u8>, Vec<u8>)> = read_table(&conn, "Offscreen")?
        .into_iter()
        .filter_map(|r| Some((r.int("MainId"), (r.bytes("Attribute")?.to_vec(), r.bytes("BlockData")?.to_vec()))))
        .collect();
    let mut tables = Tables { layers, layer_idx, mipmap, mipmap_info, offscreen };
    let has_dpi = canvas.real("CanvasResolution") >= 1.0;
    let root_id = canvas.int("CanvasRootFolder");
    drop(canvas_rows);

    // Línea de tiempo y pistas
    let timelines = read_table(&conn, "TimeLine")?;
    let track_rows = read_table(&conn, "Track")?;
    let track_idx = by_main_id(&track_rows);
    let (mut fps_f, mut start_f, mut end_f, mut cur_f) = (24.0f64, 0.0f64, 0.0f64, 0.0f64);
    let mut tracks: HashMap<String, Vec<Vec<u8>>> = HashMap::new();
    let has_timeline = !timelines.is_empty();
    if let Some(tl) = timelines.first() {
        if timelines.len() > 1 {
            report.warnings.push(format!("el archivo tiene {} líneas de tiempo; se usa la primera", timelines.len()));
        }
        fps_f = tl.real("FrameRate");
        if fps_f <= 0.0 {
            fps_f = 24.0;
        }
        start_f = tl.real("StartFrame");
        end_f = tl.real("EndFrame");
        cur_f = tl.real("CurrentFrame");
        let mut seen = HashSet::new();
        let mut cur = tl.int("FirstTrack");
        while cur != 0 {
            let Some(&i) = track_idx.get(&cur) else { break };
            if !seen.insert(cur) {
                break;
            }
            let tr = &track_rows[i];
            if let Some(u) = tr.bytes("LayerUuidWithTrack") {
                let key: String = u.iter().map(|b| format!("{b:02x}")).collect();
                let mut mixers = Vec::new();
                for col in ["TrackActionMixer", "TrackActionMixer2"] {
                    if let Some(ext) = tr.bytes(col).and_then(|id| container.external(id)) {
                        mixers.push(ext.to_vec());
                    }
                }
                if !mixers.is_empty() {
                    tracks.entry(key).or_default().extend(mixers);
                }
            }
            cur = tr.int("TrackNextIndex");
        }
    }
    drop(timelines);
    drop(track_rows);
    drop(track_idx);
    drop(conn);
    report.timings.database_ms = ms(t0);
    progress(0.03);

    // 2. plan
    let t0 = Instant::now();
    let root = tables.layer_idx.get(&root_id).copied().or_else(|| tables.layers.iter().position(|r| r.int("LayerType") == 256)).ok_or("no se encontró la carpeta raíz de capas")?;
    let mut planner = Planner { t: &tables, c: &container, jobs: Vec::new(), tracks: &tracks, report: &mut report };
    let plans = planner.plan_children(root);
    let jobs = std::mem::take(&mut planner.jobs);
    drop(tracks);
    tables.mipmap.clear();
    tables.mipmap.shrink_to_fit();
    tables.mipmap_info.clear();
    tables.mipmap_info.shrink_to_fit();
    tables.offscreen.clear();
    tables.offscreen.shrink_to_fit();
    report.timings.plan_ms = ms(t0);
    progress(0.05);

    // 3. píxeles
    let t0 = Instant::now();
    let surfaces = decode_jobs(&jobs, w, h, &|p| progress(0.05 + 0.9 * p), &mut report);
    report.timings.decode_ms = ms(t0);
    drop(jobs);
    progress(0.95);

    // 4. capas
    let t0 = Instant::now();
    let fps = fps_f.round().max(1.0) as u32;
    if (fps_f - fps as f64).abs() > 1e-3 {
        report.warnings.push(format!("fps no entero ({fps_f}); se redondea a {fps}"));
    }
    let start_frame = start_f.round() as i32;
    let mut total = (end_f - start_f).round() as i32;
    let mut asm = Asm { t: &tables, surfaces: surfaces.into_iter().map(Some).collect(), next_id: 1, w, h, report: &mut report };
    let mut out = Vec::new();
    asm.build(plans, None, &mut out, fps_f, start_frame);
    if out.is_empty() {
        return Err("el archivo no contiene capas importables".into());
    }
    if !has_timeline {
        // sin línea de tiempo: lo justo para ver todos los cels
        total = out.iter().map(|l| l.exposure.keys().next_back().copied().unwrap_or(1)).max().unwrap_or(1);
    }
    let total = total.max(1);
    // Inicio de la línea de tiempo: 1, o antes si algún cel se expone en frames <= 0.
    let preroll = out
        .iter()
        .flat_map(|l| l.exposure.iter())
        .filter(|(_, v)| v.is_some())
        .map(|(k, _)| *k)
        .min()
        .unwrap_or(1)
        .clamp(MIN_START_FRAME, 1);
    let frame = ((cur_f - start_f).round() as i32 + 1).clamp(preroll, total);
    let active = out.iter().rposition(|l| !l.folder && l.paper.is_none()).unwrap_or(0);
    let mut doc = Document::from_layers(w, h, out, active, frame);
    // Sin resolución en el archivo queda la predeterminada (`dpi` se había forzado a >= 1).
    if has_dpi {
        doc.set_meta(DocMeta { dpi: dpi as f32, ..DocMeta::default() });
    }
    report.fps = fps;
    report.start_frame = preroll;
    report.total_frames = total;
    report.current_frame = frame;
    report.tiles_allocated = doc.layers.iter().map(|l| l.allocated_tiles() as u64).sum();
    report.pixel_bytes = doc.layers.iter().map(|l| l.bytes() as u64).sum();
    report.pixel_hot_bytes = doc.layers.iter().map(|l| l.memory_split().0 as u64).sum();
    report.pixel_packed_bytes = doc.layers.iter().map(|l| l.memory_split().1 as u64).sum();
    report.timings.assemble_ms = ms(t0);
    report.timings.total_ms = ms(t_all);
    progress(1.0);
    Ok((doc, fps, total, report))
}

// ---------------------------------------------------------------------------------------------
// Pruebas
// ---------------------------------------------------------------------------------------------

#[cfg(test)]
mod tests;
