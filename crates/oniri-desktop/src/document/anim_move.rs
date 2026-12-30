//! Edición de frames en la línea de tiempo: selección, arrastre (mover / copiar / insertar),
//! redimensionado de tramos, insertar y quitar frames, claves (F6 / F7) y portapapeles de frames.
//!
//! Reglas comunes:
//! * Los intervalos son `inicio..fin` (fin excluido); `fin == OPEN` es un tramo abierto.
//! * Solo viajan los frames con cel: los frames vacíos seleccionados no borran nada al soltar.
//! * Sobrescribir solo afecta a los frames cubiertos. Lo que se quita queda vacío.
//! * Un tramo abierto que se coloca cubre hasta el siguiente cel del destino (nunca lo borra); si
//!   no hay ninguno sigue abierto.
//! * En la misma pista se reutiliza el cel (cel vinculado); en otra pista se copian sus píxeles.
//! * Cada operación es un solo paso de historial; si no cambia nada, no deja rastro.

use super::{motion, Cel, Document, HistoryEntry, Layer, MotionMap, MAX_FRAME, MAX_MOTION_KEYS, MIN_START_FRAME};
use crate::tiles::TiledSurface;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Fin de un intervalo sin límite.
pub const OPEN: i32 = i32::MAX;
/// Máximo de cels nuevos que puede crear una sola orden de claves.
pub const MAX_KEYS_PER_OP: usize = 1000;
/// Máximo por omisión de memoria (comprimida) de los cels que crea una sola orden de claves.
pub(super) const DEFAULT_KEY_CAP_BYTES: usize = 1 << 30;

type Sheet = BTreeMap<i32, Option<u32>>;

/// Frames seleccionados por pista (id de capa → intervalos ordenados y disjuntos).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameSel {
    tracks: BTreeMap<u32, Vec<(i32, i32)>>,
}

impl FrameSel {
    pub fn single(layer: u32, a: i32, b: i32) -> Self {
        let mut s = Self::default();
        s.add(layer, a, b);
        s
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, i32, i32)> + '_ {
        self.tracks.iter().flat_map(|(l, v)| v.iter().map(move |(a, b)| (*l, *a, *b)))
    }

    pub fn ranges(&self, layer: u32) -> &[(i32, i32)] {
        self.tracks.get(&layer).map_or(&[], Vec::as_slice)
    }

    pub fn contains(&self, layer: u32, frame: i32) -> bool {
        self.ranges(layer).iter().any(|(a, b)| frame >= *a && (frame < *b || *b == OPEN))
    }

    /// ¿Está seleccionado entero el intervalo `a..b`?
    pub fn covers(&self, layer: u32, a: i32, b: i32) -> bool {
        self.ranges(layer).iter().any(|(x, y)| *x <= a && *y >= b)
    }

    pub fn add(&mut self, layer: u32, a: i32, b: i32) {
        if b <= a {
            return;
        }
        let v = self.tracks.entry(layer).or_default();
        v.push((a, b));
        v.sort_unstable();
        let mut out: Vec<(i32, i32)> = Vec::with_capacity(v.len());
        for &(a, b) in v.iter() {
            match out.last_mut() {
                Some(last) if a <= last.1 => last.1 = last.1.max(b),
                _ => out.push((a, b)),
            }
        }
        *v = out;
    }

    pub fn remove(&mut self, layer: u32, a: i32, b: i32) {
        let Some(v) = self.tracks.get_mut(&layer) else { return };
        let mut out = Vec::with_capacity(v.len() + 1);
        for &(x, y) in v.iter() {
            if x < a.min(y) {
                out.push((x, a.min(y)));
            }
            if y > b.max(x) {
                out.push((b.max(x), y));
            }
        }
        if out.is_empty() {
            self.tracks.remove(&layer);
        } else {
            *v = out;
        }
    }

    /// Añade el intervalo, o lo quita si ya estaba entero.
    pub fn toggle(&mut self, layer: u32, a: i32, b: i32) {
        if self.covers(layer, a, b) {
            self.remove(layer, a, b);
        } else {
            self.add(layer, a, b);
        }
    }

    pub fn retain_layers(&mut self, keep: impl Fn(u32) -> bool) {
        self.tracks.retain(|l, _| keep(*l));
    }
}

/// Tramo (o parte de él) incluido en una selección. `row` es la pista contada desde arriba.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub row: usize,
    pub start: i32,
    pub end: i32,
    pub cel: u32,
}

/// Qué hace soltar un arrastre: `copy` (Alt) conserva el origen; `insert` (Ctrl) empuja lo posterior.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DropMode {
    pub copy: bool,
    pub insert: bool,
}

/// Dónde caería un arrastre.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DropPreview {
    pub df: i32,
    pub dr: i32,
    pub pieces: Vec<Piece>,
    pub insert_at: Option<i32>,
    pub error: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

/// Genera un id de portapapeles único entre procesos y copias consecutivas.
fn next_clip_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    nanos ^ seq.rotate_left(23) ^ (std::process::id() as u64).rotate_left(41)
}

/// Metadatos y curvas de una pista copiada (se usan al pegar entre documentos o crear pistas faltantes).
#[derive(Clone, Debug)]
pub struct ClipTrackMeta {
    pub name: String,
    pub vector: bool,
    pub opacity: f32,
    pub blend: super::BlendMode,
    pub clip_below: bool,
    pub lock_alpha: bool,
    pub reference: bool,
    pub draft: bool,
    pub color_tag: Option<[u8; 3]>,
    /// Claves de movimiento dentro del rango copiado, relativas a `f0` (`frame - f0`).
    pub motion: MotionMap,
    /// Curvas de interpolación vectorial que empiezan en tramos copiados, relativas a `f0`.
    pub vector_tween: BTreeMap<i32, super::Ease>,
}

/// Cel copiado de la línea de tiempo, con posición relativa a la esquina superior izquierda.
#[derive(Clone, Debug)]
pub struct ClipItem {
    pub row: usize,
    pub start: i32,
    pub end: i32,
    pub layer: u32,
    pub cel_id: u32,
    pub cel: Cel,
}

/// Grupo de cels copiados de la línea de tiempo (multi-pista, con toda su información).
#[derive(Clone, Debug)]
pub struct FrameClip {
    pub clip_id: u64,
    /// `Document::doc_uid()` de origen (`0` si proviene de otro proceso / archivo en disco).
    pub src_doc: u64,
    pub w: u32,
    pub h: u32,
    /// Metadatos por pista relativa `0..tracks.len()`.
    pub tracks: Vec<ClipTrackMeta>,
    pub items: Vec<ClipItem>,
}

/// Opciones al pegar un grupo de cels en la línea de tiempo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PasteFrameOptions {
    /// Crea las pistas faltantes debajo de la activa (o en el nivel actual si no es animada).
    pub create_missing_tracks: bool,
    /// Inserta desplazando los frames/claves posteriores en lugar de sobrescribir.
    pub insert: bool,
    /// Nunca reutiliza cels existentes de la pista de destino (siempre crea copias independientes).
    pub force_unique: bool,
}

/// Adapta un cel a un lienzo de destino (centrando raster y vectores si cambia el tamaño).
fn adapt_cel_to_canvas(cel: &Cel, src_w: u32, src_h: u32, dst_w: u32, dst_h: u32, strip_vector: bool) -> Cel {
    if src_w == dst_w && src_h == dst_h {
        let mut out = cel.clone();
        if strip_vector && out.vector().is_some() {
            out.set_vector(None);
        }
        return out;
    }
    let ox = ((dst_w as i64 - src_w as i64) / 2) as i32;
    let oy = ((dst_h as i64 - src_h as i64) / 2) as i32;
    let surf = super::canvas_ops::translate_surface(&cel.to_hot(), dst_w, dst_h, ox, oy);
    let mut out = Cel::new(cel.name.clone(), surf);
    if !strip_vector {
        if let Some(mut vd) = cel.vector().cloned() {
            let (fx, fy) = (ox as f32, oy as f32);
            for s in &mut vd.strokes {
                for p in &mut s.points {
                    p.pos[0] += fx;
                    p.pos[1] += fy;
                    p.handle_in[0] += fx;
                    p.handle_in[1] += fy;
                    p.handle_out[0] += fx;
                    p.handle_out[1] += fy;
                }
            }
            out.set_vector(Some(vd));
        }
    }
    out.pack();
    out
}

/// Un tramo que hay que colocar en una pista.
struct Place<'a> {
    dest: usize,
    start: i32,
    end: i32,
    src_layer: u32,
    src_cel: u32,
    cel: &'a Cel,
    strip_vector: bool,
}

/// Cambios preparados sobre una pista; no tocan el documento hasta `commit_tracks`.
struct TrackPlan {
    idx: usize,
    sheet: Sheet,
    /// Claves de movimiento de la pista: insertar y quitar frames las desplaza con la hoja.
    motion: MotionMap,
    /// Curvas de interpolación vectorial de la pista: se desplazan y recortan con la hoja.
    vector_tween: BTreeMap<i32, super::Ease>,
    cels: Vec<(u32, Cel)>,
    next_cel: u32,
}

impl TrackPlan {
    fn new(idx: usize, l: &Layer) -> Self {
        Self {
            idx,
            sheet: l.exposure.clone(),
            motion: l.motion.clone(),
            vector_tween: l.vector_tween.clone(),
            cels: Vec::new(),
            next_cel: l.next_cel,
        }
    }

    /// Abre `d` frames desde `from` en la hoja, claves de movimiento e interpolaciones vectoriales.
    fn shift(&mut self, from: i32, d: i32) -> Result<(), &'static str> {
        room_for(&self.sheet, from, d)?;
        self.shift_motion(from, d)?;
        shift_keys(&mut self.sheet, from, d);
        shift_vector_tweens(&mut self.vector_tween, from, d);
        Ok(())
    }

    fn shift_motion(&mut self, from: i32, d: i32) -> Result<(), &'static str> {
        if motion::shift_from(&mut self.motion, from, d) {
            Ok(())
        } else {
            Err("No caben más frames al final de la línea de tiempo")
        }
    }

    /// Quita los frames `a..b` de la hoja, claves de movimiento e interpolaciones vectoriales.
    fn remove(&mut self, a: i32, b: i32) {
        remove_range(&mut self.sheet, a, b);
        if b != OPEN {
            motion::remove_range(&mut self.motion, a, b);
        }
        remove_vector_tweens(&mut self.vector_tween, a, b);
    }

    /// Reserva un cel nuevo (un dibujo distinto, que entra comprimido). Conserva `prefer` como nombre si está libre;
    /// si es un nombre personalizado repetido añade sufijo (`"Nombre 2"`), y si es numérico busca el siguiente libre.
    fn add_cel(&mut self, l: &Layer, mut cel: Cel, prefer: Option<&str>) -> u32 {
        let taken = |n: &str, planned: &[(u32, Cel)]| l.cels.values().chain(planned.iter().map(|c| &c.1)).any(|c| c.name == n);
        cel.name = match prefer.filter(|n| !n.is_empty()) {
            Some(n) if !taken(n, &self.cels) => n.to_string(),
            Some(n) if n.chars().any(|c| !c.is_ascii_digit()) => {
                let mut k = 2usize;
                loop {
                    let cand = format!("{n} {k}");
                    if !taken(&cand, &self.cels) {
                        break cand;
                    }
                    k += 1;
                }
            }
            _ => {
                let mut k = l.cels.len() + self.cels.len() + 1;
                while taken(&k.to_string(), &self.cels) {
                    k += 1;
                }
                k.to_string()
            }
        };
        cel.renew_serial();
        // Si se ve en el frame actual, la residencia lo descomprime al confirmar.
        cel.pack();
        let id = self.next_cel;
        self.next_cel += 1;
        self.cels.push((id, cel));
        id
    }
}

fn shift_vector_tweens(map: &mut BTreeMap<i32, super::Ease>, from: i32, d: i32) {
    if d == 0 || map.is_empty() {
        return;
    }
    let tail = map.split_off(&from);
    for (k, v) in tail {
        let nk = k.saturating_add(d);
        if nk <= MAX_FRAME {
            map.insert(nk, v);
        }
    }
}

fn remove_vector_tweens(map: &mut BTreeMap<i32, super::Ease>, a: i32, b: i32) {
    if map.is_empty() {
        return;
    }
    if b == OPEN {
        let _ = map.split_off(&a);
        return;
    }
    let tail = map.split_off(&b);
    let _ = map.split_off(&a);
    let d = b - a;
    for (k, v) in tail {
        map.insert(k - d, v);
    }
}

fn shown_end(playback_end: i32, start: i32) -> i32 {
    playback_end.max(start).saturating_add(1)
}

fn raw_at(s: &Sheet, f: i32) -> Option<u32> {
    s.range(..=f).next_back().and_then(|(_, v)| *v)
}

/// Escribe `v` en `a..b` (`b == OPEN`: hasta el final) sin cambiar nada fuera.
fn paint(s: &mut Sheet, a: i32, b: i32, v: Option<u32>) {
    if b <= a {
        return;
    }
    if b == OPEN {
        let _ = s.split_off(&a);
    } else {
        let after = raw_at(s, b);
        let inside: Vec<i32> = s.range(a..=b).map(|(k, _)| *k).collect();
        for k in inside {
            s.remove(&k);
        }
        s.insert(b, after);
    }
    s.insert(a, v);
}

/// Desplaza `d` frames todas las claves desde `from`.
fn shift_keys(s: &mut Sheet, from: i32, d: i32) {
    let tail = s.split_off(&from);
    for (k, v) in tail {
        s.insert(k.saturating_add(d), v);
    }
}

/// ¿Cabe desplazar `d` frames lo que hay desde `from`?
fn room_for(s: &Sheet, from: i32, d: i32) -> Result<(), &'static str> {
    match s.range(from..).next_back() {
        Some((k, _)) if k.saturating_add(d) > MAX_FRAME + 1 => Err("No caben más frames al final de la línea de tiempo"),
        _ => Ok(()),
    }
}

/// Quita los frames `a..b`: lo posterior retrocede. Un intervalo abierto simplemente se vacía.
fn remove_range(s: &mut Sheet, a: i32, b: i32) {
    if b == OPEN {
        paint(s, a, OPEN, None);
        return;
    }
    let after = raw_at(s, b);
    let tail = s.split_off(&b);
    let _ = s.split_off(&a);
    for (k, v) in tail {
        s.insert(k - (b - a), v);
    }
    s.insert(a, after);
}

/// Tramo resultante de llevar el borde `edge` del tramo que empieza en `start` hasta el límite
/// entre frames `boundary`. Sin `ripple` no invade cels vecinos; con `ripple` el tramo mantiene su
/// inicio, cambia de duración y lo posterior se desplaza. `shown_end`: fin dibujado de un tramo abierto.
pub fn resize_target(l: &Layer, start: i32, edge: Edge, boundary: i32, ripple: bool, shown_end: i32) -> Option<(i32, i32)> {
    let span = l.span_at(start).filter(|s| s.start == start)?;
    let open = span.end == OPEN;
    let ripple = ripple && !open;
    let end = if open { shown_end.max(start + 1) } else { span.end };
    Some(match edge {
        Edge::Right => {
            let limit = if ripple { MAX_FRAME + 1 } else { l.exposure.range(start + 1..).find(|(_, v)| v.is_some()).map_or(MAX_FRAME + 1, |(k, _)| *k) };
            (start, boundary.min(limit).max(start + 1))
        }
        Edge::Left if ripple => {
            let len = end.saturating_sub(boundary).clamp(1, MAX_FRAME + 1 - start);
            (start, start + len)
        }
        Edge::Left => {
            // El tramo anterior con cel marca el tope: se puede ocupar el hueco, no pisarlo.
            let limit = match l.exposure.range(..start).next_back() {
                Some((k, None)) => *k,
                Some((_, Some(_))) => start,
                None => MIN_START_FRAME,
            };
            let max = if open { MAX_FRAME } else { end - 1 };
            let s = boundary.clamp(limit.max(MIN_START_FRAME).min(start), max);
            (s, if open { OPEN } else { end })
        }
    })
}

impl Document {
    /// Pistas de la línea de tiempo (índices en `layers`), de arriba abajo.
    pub fn anim_tracks(&self) -> Vec<usize> {
        (0..self.layers.len()).rev().filter(|&i| self.layers[i].animated && self.layers[i].paper.is_none()).collect()
    }

    /// Fin con el que se dibuja un tramo abierto que empieza en `start`.
    pub fn open_shown_end(&self, start: i32) -> i32 {
        shown_end(self.playback_range().end, start)
    }

    /// Tramos (o partes) con cel dentro de la selección.
    pub fn selected_pieces(&self, sel: &FrameSel) -> Vec<Piece> {
        let mut out = Vec::new();
        for (row, &idx) in self.anim_tracks().iter().enumerate() {
            let l = &self.layers[idx];
            for &(a, b) in sel.ranges(l.id) {
                let a = a.max(MIN_START_FRAME);
                if b <= a {
                    continue;
                }
                for s in l.spans_in(a, if b == OPEN { OPEN } else { b - 1 }) {
                    let (start, end) = (s.start.max(a), s.end.min(b));
                    if end > start && start <= MAX_FRAME {
                        out.push(Piece { row, start, end, cel: s.cel });
                    }
                }
            }
        }
        out
    }

    /// Limita un desplazamiento para que nada salga de la extensión ni de las pistas.
    fn clamp_drop(&self, pieces: &[Piece], df: i32, dr: i32) -> (i32, i32) {
        let rows = self.anim_tracks().len() as i32;
        let (mut lo, mut hi, mut top, mut bottom) = (i32::MIN, i32::MAX, 0i32, i32::MAX);
        for p in pieces {
            lo = lo.max(MIN_START_FRAME - p.start);
            hi = hi.min(if p.end == OPEN { MAX_FRAME - p.start } else { (MAX_FRAME + 1).saturating_sub(p.end).max(0) });
            top = top.max(-(p.row as i32));
            bottom = bottom.min(rows - 1 - p.row as i32);
        }
        if pieces.is_empty() {
            return (0, 0);
        }
        (df.clamp(lo.min(0), hi.max(0)), dr.clamp(top, bottom.max(0)))
    }

    /// Bloqueo (propio o heredado de una carpeta) que impide soltar.
    fn drop_lock(&self, pieces: &[Piece], dr: i32, copy: bool) -> Option<&'static str> {
        let tracks = self.anim_tracks();
        for p in pieces {
            if self.is_locked(tracks[(p.row as i32 + dr) as usize]) {
                return Some("La pista de destino está bloqueada");
            }
            if !copy && self.is_locked(tracks[p.row]) {
                return Some("La pista de origen está bloqueada");
            }
        }
        None
    }

    /// Resultado previsto de soltar la selección desplazada `df` frames y `dr` pistas.
    pub fn anim_drop_preview(&self, sel: &FrameSel, df: i32, dr: i32, mode: DropMode) -> DropPreview {
        let src = self.selected_pieces(sel);
        let (df, dr) = self.clamp_drop(&src, df, dr);
        let moved = df != 0 || dr != 0;
        let error = if moved { self.drop_lock(&src, dr, mode.copy) } else { None };
        let pieces: Vec<Piece> = src
            .iter()
            .map(|p| Piece { row: (p.row as i32 + dr) as usize, start: p.start + df, end: if p.end == OPEN { OPEN } else { p.end + df }, cel: p.cel })
            .collect();
        let insert_at = (mode.insert && moved).then(|| pieces.iter().map(|p| p.start).min()).flatten();
        DropPreview { df, dr, pieces, insert_at, error }
    }

    fn can_edit_frames(&self) -> Result<(), &'static str> {
        if self.is_stroking() {
            Err("Hay un trazo en curso")
        } else if self.is_transforming() || self.is_liquifying() {
            Err("Termina la transformación o el licuado en curso")
        } else {
            Ok(())
        }
    }

    /// Aplica los cambios preparados como un solo paso de historial. `false`: nada cambió.
    fn commit_tracks(&mut self, plans: Vec<TrackPlan>) -> bool {
        let entries = self.collect_track_entries(plans);
        let entry = match entries.len() {
            0 => return false,
            1 => entries.into_iter().next().unwrap(),
            _ => HistoryEntry::Batch(entries),
        };
        self.push_history(entry);
        self.mark_all_dirty();
        true
    }

    fn collect_track_entries(&mut self, plans: Vec<TrackPlan>) -> Vec<HistoryEntry> {
        let mut entries = Vec::new();
        for mut p in plans {
            let l = &mut self.layers[p.idx];
            let before = l.exposure.clone();
            // Solo entran los cels que han quedado expuestos.
            p.cels.retain(|(id, _)| p.sheet.values().any(|v| *v == Some(*id)));
            let mut added = Vec::new();
            l.exposure = p.sheet;
            l.normalize_exposure();
            if l.motion != p.motion {
                let before = std::mem::replace(&mut l.motion, p.motion.clone());
                entries.push(HistoryEntry::Motion { layer_id: l.id, before, after: p.motion });
            }
            let tween_changed = l.vector_tween != p.vector_tween;
            if tween_changed {
                let before_tw = std::mem::replace(&mut l.vector_tween, p.vector_tween.clone());
                entries.push(HistoryEntry::VectorTween { layer_id: l.id, before: before_tw, after: p.vector_tween });
            }
            let exp_changed = l.exposure != before || !p.cels.is_empty();
            if exp_changed || tween_changed {
                l.vector_cache = None;
            }
            if !exp_changed {
                continue;
            }
            l.next_cel = l.next_cel.max(p.next_cel);
            for (id, cel) in p.cels {
                l.cels.insert(id, cel);
                added.push((id, None));
            }
            entries.push(HistoryEntry::Anim { layer_id: l.id, before, after: l.exposure.clone(), added, removed: Vec::new() });
        }
        entries
    }

    /// Calcula las hojas resultantes de vaciar `clear` (pista, inicio, fin) y colocar `places`.
    /// `insert`: `(punto, longitud)` que se abre en cada pista de destino antes de colocar.
    fn plan_places(
        &self,
        clear: &[(usize, i32, i32)],
        places: &[Place],
        insert: Option<(i32, i32)>,
        same_doc: bool,
        force_unique: bool,
        src_size: (u32, u32),
    ) -> Result<(BTreeMap<usize, TrackPlan>, FrameSel), &'static str> {
        let (dst_w, dst_h) = (self.width, self.height);
        let size_matches = src_size == (dst_w, dst_h);
        let mut plans: BTreeMap<usize, TrackPlan> = BTreeMap::new();
        for &(idx, a, b) in clear {
            let p = plans.entry(idx).or_insert_with(|| TrackPlan::new(idx, &self.layers[idx]));
            paint(&mut p.sheet, a, b, None);
        }
        // `true`: la pista tenía algo que empujar desde el punto de inserción.
        let mut pushed: BTreeMap<usize, bool> = BTreeMap::new();
        for pl in places {
            let p = plans.entry(pl.dest).or_insert_with(|| TrackPlan::new(pl.dest, &self.layers[pl.dest]));
            let Some((at, len)) = insert else { continue };
            if pushed.contains_key(&pl.dest) {
                continue;
            }
            let resume = raw_at(&p.sheet, at);
            let has = resume.is_some() || p.sheet.range(at..).any(|(_, v)| v.is_some());
            pushed.insert(pl.dest, has);
            if has {
                p.shift(at, len)?;
                p.sheet.entry(at + len).or_insert(resume);
            } else if p.motion.range(at..).next().is_some() || p.vector_tween.range(at..).next().is_some() {
                p.shift_motion(at, len)?;
                shift_vector_tweens(&mut p.vector_tween, at, len);
            }
        }
        let mut ids: HashMap<(usize, u32, u32), u32> = HashMap::new();
        let mut out = FrameSel::default();
        // Los tramos abiertos van al final: se detienen en el siguiente cel ya colocado.
        for open_pass in [false, true] {
            for pl in places.iter().filter(|p| (p.end == OPEN) == open_pass) {
                let l = &self.layers[pl.dest];
                let p = plans.get_mut(&pl.dest).unwrap();
                // El id solo vale si es el mismo documento y sigue siendo el mismo dibujo.
                let same = same_doc
                    && !force_unique
                    && size_matches
                    && !pl.strip_vector
                    && l.id == pl.src_layer
                    && l.cels.get(&pl.src_cel).is_some_and(|c| c.serial() == pl.cel.serial());
                let id = if same {
                    pl.src_cel
                } else {
                    *ids.entry((pl.dest, pl.src_layer, pl.src_cel)).or_insert_with(|| {
                        let adapted = adapt_cel_to_canvas(pl.cel, src_size.0, src_size.1, dst_w, dst_h, pl.strip_vector);
                        p.add_cel(l, adapted, Some(&pl.cel.name))
                    })
                };
                let mut end = pl.end;
                if end == OPEN {
                    end = match insert {
                        Some((at, len)) if pushed.get(&pl.dest) == Some(&true) => at + len,
                        _ => p.sheet.range(pl.start + 1..).find(|(_, v)| v.is_some()).map_or(OPEN, |(k, _)| *k),
                    };
                }
                paint(&mut p.sheet, pl.start, end, Some(id));
                out.add(l.id, pl.start, end);
            }
        }
        Ok((plans, out))
    }

    /// Mueve o copia la selección `df` frames y `dr` pistas (hacia abajo). Devuelve la selección en
    /// su nuevo sitio, o `None` si no cambió nada.
    pub fn anim_drop(&mut self, sel: &FrameSel, df: i32, dr: i32, mode: DropMode) -> Result<Option<FrameSel>, &'static str> {
        self.can_edit_frames()?;
        let src = self.selected_pieces(sel);
        let (df, dr) = self.clamp_drop(&src, df, dr);
        if src.is_empty() || (df == 0 && dr == 0) {
            return Ok(None);
        }
        if let Some(e) = self.drop_lock(&src, dr, mode.copy) {
            return Err(e);
        }
        let tracks = self.anim_tracks();
        let insert = mode.insert.then(|| {
            let first = src.iter().map(|p| p.start).min().unwrap();
            let last = src.iter().map(|p| if p.end == OPEN { self.open_shown_end(p.start) } else { p.end }).max().unwrap();
            (first + df, last - first)
        });
        let clear: Vec<(usize, i32, i32)> = if mode.copy { Vec::new() } else { src.iter().map(|p| (tracks[p.row], p.start, p.end)).collect() };
        let places: Vec<Place> = src
            .iter()
            .map(|p| {
                let from = &self.layers[tracks[p.row]];
                Place {
                    dest: tracks[(p.row as i32 + dr) as usize],
                    start: p.start + df,
                    end: if p.end == OPEN { OPEN } else { p.end + df },
                    src_layer: from.id,
                    src_cel: p.cel,
                    cel: &from.cels[&p.cel],
                    strip_vector: false,
                }
            })
            .collect();
        let (plans, out) = self.plan_places(&clear, &places, insert, true, false, (self.width, self.height))?;
        Ok(self.commit_tracks(plans.into_values().collect()).then_some(out))
    }

    /// Redimensiona el tramo que empieza en `start` (ver `resize_target`). `false`: sin cambios.
    pub fn anim_resize(&mut self, layer: u32, start: i32, edge: Edge, boundary: i32, ripple: bool) -> Result<bool, &'static str> {
        self.can_edit_frames()?;
        let idx = self.editable_track(layer)?;
        let l = &self.layers[idx];
        let shown = self.open_shown_end(start);
        let span = l.span_at(start).filter(|s| s.start == start).ok_or("No hay cel que empiece en ese frame")?;
        let (ns, ne) = resize_target(l, start, edge, boundary, ripple, shown).ok_or("No hay cel que empiece en ese frame")?;
        let old_end = if span.end == OPEN { shown } else { span.end };
        let unchanged = ns == start && (ne == span.end || (span.end == OPEN && edge == Edge::Right && ne == old_end));
        if unchanged {
            return Ok(false);
        }
        let mut p = TrackPlan::new(idx, l);
        if ripple && span.end != OPEN {
            let d = ne - span.end;
            if d > 0 {
                p.shift(span.end, d)?;
            } else {
                p.remove(ne, span.end);
            }
        } else if edge == Edge::Right {
            if ne < span.end {
                // Acortar deja vacío lo que se suelta; alargar solo ocupa el hueco.
                paint(&mut p.sheet, ne, span.end, None);
            } else {
                paint(&mut p.sheet, span.end, ne, Some(span.cel));
            }
        } else if ns > start {
            paint(&mut p.sheet, start, ns, None);
        } else {
            paint(&mut p.sheet, ns, start, Some(span.cel));
        }
        Ok(self.commit_tracks(vec![p]))
    }

    fn editable_track(&self, layer: u32) -> Result<usize, &'static str> {
        let idx = self.layers.iter().position(|l| l.id == layer).ok_or("No hay capa activa")?;
        if !self.layers[idx].animated {
            return Err("La capa activa no es una capa de animación");
        }
        if self.is_locked(idx) {
            return Err("La capa está bloqueada");
        }
        Ok(idx)
    }

    /// Prepara una edición por pista de los intervalos de `targets`, de derecha a izquierda.
    fn edit_tracks(&mut self, targets: &FrameSel, mut f: impl FnMut(&Layer, &mut TrackPlan, i32, i32) -> Result<(), &'static str>) -> Result<bool, &'static str> {
        self.can_edit_frames()?;
        let mut plans = Vec::new();
        for (layer, ranges) in &targets.tracks {
            let idx = self.editable_track(*layer)?;
            let l = &self.layers[idx];
            let mut p = TrackPlan::new(idx, l);
            for &(a, b) in ranges.iter().rev() {
                f(l, &mut p, a, b)?;
            }
            plans.push(p);
        }
        Ok(self.commit_tracks(plans))
    }

    /// Alarga la exposición: por cada intervalo de N frames inserta N frames a continuación de su
    /// último frame (con un solo frame, el cel visible dura uno más).
    pub fn anim_insert_frames(&mut self, targets: &FrameSel) -> Result<bool, &'static str> {
        let last = self.playback_range().end;
        self.edit_tracks(targets, |_, p, a, b| {
            let e = if b == OPEN { shown_end(last, a) } else { b };
            p.shift(e, e - a)
        })
    }

    /// Quita los frames de los intervalos: lo posterior retrocede.
    pub fn anim_remove_frames(&mut self, targets: &FrameSel) -> Result<bool, &'static str> {
        self.edit_tracks(targets, |_, p, a, b| {
            p.remove(a, b);
            Ok(())
        })
    }

    /// Vacía los frames de la selección sin desplazar nada (los cels siguen en su carpeta).
    pub fn anim_clear_frames(&mut self, sel: &FrameSel) -> Result<bool, &'static str> {
        self.edit_tracks(sel, |_, p, a, b| {
            paint(&mut p.sheet, a, b, None);
            Ok(())
        })
    }

    /// Pone una clave en cada frame de los intervalos que no sea ya inicio de un cel: copia del cel
    /// retenido (`blank == false`) o cel vacío. El último dibujo nuevo hereda el resto del tramo.
    pub fn anim_key_frames(&mut self, targets: &FrameSel, blank: bool) -> Result<bool, &'static str> {
        let (w, h) = (self.width, self.height);
        let last = self.playback_range().end;
        let end_of = move |a: i32, b: i32| if b == OPEN { shown_end(last, a) } else { b }.min(MAX_FRAME + 1);
        let total: usize = targets.iter().map(|(_, a, b)| end_of(a, b).saturating_sub(a).max(0) as usize).sum();
        if total > MAX_KEYS_PER_OP {
            return Err("Demasiados frames seleccionados para crear claves de una vez");
        }
        let cap = self.key_cap_bytes;
        let mut used = 0usize;
        // Cada dibujo de origen se comprime una sola vez y las copias parten de esa versión: un
        // rango grande no llega a tener cientos de superficies descomprimidas a la vez.
        let mut packed: HashMap<(u32, u32), Cel> = HashMap::new();
        self.edit_tracks(targets, |l, p, a, b| {
            // De izquierda a derecha sobre la hoja original: cada copia parte de lo que se veía ahí.
            for f in a..end_of(a, b) {
                let held = l.span_at(f);
                if held.is_some_and(|s| s.start == f) {
                    continue;
                }
                let source = held.filter(|_| !blank).and_then(|s| Some((s.cel, l.cels.get(&s.cel)?)));
                let cel = match source {
                    Some((id, c)) => packed
                        .entry((l.id, id))
                        .or_insert_with(|| {
                            let mut c = c.clone();
                            c.pack();
                            c
                        })
                        .clone(),
                    None => Cel::new(String::new(), TiledSurface::new(w, h)),
                };
                used = used.saturating_add(cel.bytes());
                if used > cap {
                    return Err("Las claves ocuparían demasiada memoria: selecciona menos frames");
                }
                let id = p.add_cel(l, cel, None);
                p.sheet.insert(f, Some(id));
            }
            Ok(())
        })
    }

    /// Convierte los frames seleccionados en dibujos independientes: los cels que además se ven
    /// fuera de la selección se duplican.
    pub fn anim_make_unique(&mut self, sel: &FrameSel) -> Result<bool, &'static str> {
        let pieces = self.selected_pieces(sel);
        let tracks = self.anim_tracks();
        let mut targets = FrameSel::default();
        for p in &pieces {
            let l = &self.layers[tracks[p.row]];
            let elsewhere = l.spans_in(i32::MIN, OPEN).iter().any(|s| s.cel == p.cel && !sel.covers(l.id, s.start, s.end));
            if elsewhere {
                targets.add(l.id, p.start, p.end);
            }
        }
        if targets.is_empty() {
            return Ok(false);
        }
        let mut ids: HashMap<(u32, u32), u32> = HashMap::new();
        self.edit_tracks(&targets, |l, p, a, b| {
            // Los intervalos de `targets` solo cubren dibujos compartidos.
            for s in l.spans_in(a, if b == OPEN { OPEN } else { b - 1 }) {
                let id = *ids.entry((l.id, s.cel)).or_insert_with(|| p.add_cel(l, l.cels[&s.cel].clone(), None));
                paint(&mut p.sheet, s.start.max(a), s.end.min(b), Some(id));
            }
            Ok(())
        })
    }

    pub fn has_frame_clipboard(&self) -> bool {
        self.frame_clipboard.is_some()
    }

    pub fn frame_clipboard(&self) -> Option<&FrameClip> {
        self.frame_clipboard.as_ref()
    }

    pub fn set_frame_clipboard(&mut self, clip: FrameClip) {
        self.frame_clipboard = Some(clip);
    }

    /// Construye un paquete autocontenido con los cels, nombres, trazos vectoriales, claves de
    /// movimiento, tweens vectoriales y metadatos de pista dentro de `sel`.
    pub fn build_frame_clip(&self, sel: &FrameSel) -> Result<FrameClip, &'static str> {
        let pieces = self.selected_pieces(sel);
        if pieces.is_empty() {
            return Err("No hay cels en los frames seleccionados");
        }
        let tracks = self.anim_tracks();
        let row0 = pieces.iter().map(|p| p.row).min().unwrap();
        let row_max = pieces.iter().map(|p| p.row).max().unwrap();
        let f0 = pieces.iter().map(|p| p.start).min().unwrap();
        let mut track_metas = Vec::with_capacity(row_max - row0 + 1);
        for r in row0..=row_max {
            let l = &self.layers[tracks[r]];
            let mut copied_motion = MotionMap::new();
            for (&k, &mk) in &l.motion {
                let covered = sel.ranges(l.id).iter().any(|&(a, b)| {
                    let end = if b == OPEN { self.open_shown_end(a) } else { b };
                    k >= a && k < end
                });
                if covered {
                    copied_motion.insert(k.saturating_sub(f0), mk.sanitized());
                }
            }
            let mut copied_tweens = BTreeMap::new();
            if l.vector {
                for p in pieces.iter().filter(|p| p.row == r) {
                    if let Some(&ease) = l.vector_tween.get(&p.start) {
                        copied_tweens.insert(p.start.saturating_sub(f0), ease.sanitized());
                    }
                }
            }
            track_metas.push(ClipTrackMeta {
                name: l.name.clone(),
                vector: l.vector,
                opacity: l.opacity,
                blend: l.blend.raster_mode(),
                clip_below: l.clip_below,
                lock_alpha: l.lock_alpha,
                reference: l.reference,
                draft: l.draft,
                color_tag: l.color_tag,
                motion: copied_motion,
                vector_tween: copied_tweens,
            });
        }
        let items = pieces
            .iter()
            .map(|p| {
                let l = &self.layers[tracks[p.row]];
                let mut cel = l.cels[&p.cel].clone();
                cel.pack();
                ClipItem {
                    row: p.row - row0,
                    start: p.start - f0,
                    end: if p.end == OPEN { OPEN } else { p.end - f0 },
                    layer: l.id,
                    cel_id: p.cel,
                    cel,
                }
            })
            .collect();
        Ok(FrameClip {
            clip_id: next_clip_id(),
            src_doc: self.doc_uid,
            w: self.width,
            h: self.height,
            tracks: track_metas,
            items,
        })
    }

    /// Copia los cels de la selección (con su separación y metadatos) al portapapeles de frames.
    pub fn anim_copy_frames(&mut self, sel: &FrameSel) -> Result<(), &'static str> {
        let clip = self.build_frame_clip(sel)?;
        self.frame_clipboard = Some(clip);
        Ok(())
    }

    /// Copia y vacía los frames seleccionados (un paso).
    pub fn anim_cut_frames(&mut self, sel: &FrameSel) -> Result<(), &'static str> {
        self.can_edit_frames()?;
        let tracks = self.anim_tracks();
        if self.selected_pieces(sel).iter().any(|p| self.is_locked(tracks[p.row])) {
            return Err("La capa está bloqueada");
        }
        self.anim_copy_frames(sel)?;
        let mut targets = FrameSel::default();
        for p in self.selected_pieces(sel) {
            targets.add(self.layers[tracks[p.row]].id, p.start, p.end);
        }
        self.anim_clear_frames(&targets).map(|_| ())
    }

    /// Pega un `FrameClip` arbitrario (propio, de otra pestaña o de otro proceso) en `frame`.
    pub fn anim_paste_clip(&mut self, clip: &FrameClip, frame: i32, opts: PasteFrameOptions) -> Result<Option<FrameSel>, &'static str> {
        self.can_edit_frames()?;
        if clip.items.is_empty() {
            return Ok(None);
        }
        let needed_rows = clip.tracks.len().max(clip.items.iter().map(|i| i.row + 1).max().unwrap_or(0));
        let tracks = self.anim_tracks();
        let (top_opt, existing_take) = match tracks.iter().position(|&i| i == self.active) {
            Some(top) => {
                let take = (tracks.len() - top).min(needed_rows);
                (Some(top), take)
            }
            None => {
                if !opts.create_missing_tracks {
                    return Err("La capa activa no es una capa de animación");
                }
                (None, 0)
            }
        };
        let missing = needed_rows - existing_take;
        if missing > 0 && !opts.create_missing_tracks {
            return Err("No hay suficientes pistas debajo de la activa");
        }
        // Validar pistas de destino existentes antes de modificar nada.
        if let Some(top) = top_opt {
            for r in 0..existing_take {
                let dest = tracks[top + r];
                if self.is_locked(dest) {
                    return Err("La pista de destino está bloqueada");
                }
                let src_is_vec = clip.tracks.get(r).is_some_and(|t| t.vector);
                let has_items = clip.items.iter().any(|it| it.row == r);
                if has_items && self.layers[dest].vector && !src_is_vec {
                    return Err("No se pueden pegar cels raster en una pista vectorial");
                }
            }
        }
        let frame = frame.clamp(MIN_START_FRAME, MAX_FRAME);
        let insert = opts.insert.then(|| {
            let max_end = clip
                .items
                .iter()
                .map(|it| {
                    if it.end == OPEN {
                        self.open_shown_end(frame.saturating_add(it.start)).saturating_sub(frame)
                    } else {
                        it.end
                    }
                })
                .max()
                .unwrap_or(1)
                .max(1);
            (frame, max_end)
        });
        let (ox, oy) = if (clip.w, clip.h) != (self.width, self.height) {
            (((self.width as i64 - clip.w as i64) / 2) as i32, ((self.height as i64 - clip.h as i64) / 2) as i32)
        } else {
            (0, 0)
        };
        let same_doc = clip.src_doc != 0 && clip.src_doc == self.doc_uid;
        let mut places = Vec::new();
        if let Some(top) = top_opt {
            for it in &clip.items {
                if it.row >= existing_take {
                    continue;
                }
                let dest = tracks[top + it.row];
                let start = frame.saturating_add(it.start);
                if start > MAX_FRAME {
                    continue;
                }
                let end = if it.end == OPEN { OPEN } else { frame.saturating_add(it.end).min(MAX_FRAME + 1) };
                let strip_vector = !self.layers[dest].vector && it.cel.vector().is_some();
                places.push(Place { dest, start, end, src_layer: it.layer, src_cel: it.cel_id, cel: &it.cel, strip_vector });
            }
        }
        let (mut plans, mut out) = self.plan_places(&[], &places, insert, same_doc, opts.force_unique, (clip.w, clip.h))?;

        // Mezclar claves de movimiento y tweens vectoriales en las pistas existentes.
        if let Some(top) = top_opt {
            for r in 0..existing_take {
                let Some(meta) = clip.tracks.get(r) else { continue };
                let dest = tracks[top + r];
                let is_vec = self.layers[dest].vector;
                if meta.motion.is_empty() && (!is_vec || meta.vector_tween.is_empty()) {
                    continue;
                }
                let p = plans.entry(dest).or_insert_with(|| TrackPlan::new(dest, &self.layers[dest]));
                for (&rel_f, &mk) in &meta.motion {
                    let tf = frame.saturating_add(rel_f);
                    if tf < MIN_START_FRAME || tf > MAX_FRAME {
                        continue;
                    }
                    let mut m = mk.sanitized();
                    m.anchor[0] += ox as f32;
                    m.anchor[1] += oy as f32;
                    if p.motion.len() < MAX_MOTION_KEYS || p.motion.contains_key(&tf) {
                        p.motion.insert(tf, m.sanitized());
                    }
                }
                if is_vec {
                    for (&rel_f, &ease) in &meta.vector_tween {
                        let tf = frame.saturating_add(rel_f);
                        if (MIN_START_FRAME..=MAX_FRAME).contains(&tf) {
                            p.vector_tween.insert(tf, ease.sanitized());
                        }
                    }
                }
            }
        }

        // Aplicar cambios de las pistas existentes antes de insertar nuevas (para mantener índices válidos).
        let track_entries = self.collect_track_entries(plans.into_values().collect());
        let mut batch = Vec::with_capacity(track_entries.len() + 1);

        // Crear pistas faltantes si procede.
        if missing > 0 {
            let tree_before = self.metas();
            let active_before = self.active;
            let (insert_idx, parent) = if let Some(top) = top_opt {
                let anchor_idx = tracks[top + existing_take - 1];
                let paper_count = self.layers.iter().take_while(|l| l.paper.is_some()).count();
                (anchor_idx.max(paper_count), self.layers[anchor_idx].parent)
            } else {
                self.new_layer_slot()
            };
            let (dst_w, dst_h) = (self.width, self.height);
            let mut new_layers: Vec<Layer> = Vec::with_capacity(missing);
            // `new_layers` en orden visual de abajo arriba (`r = needed_rows - 1` abajo, `existing_take` arriba).
            for r in (existing_take..needed_rows).rev() {
                let id = self.alloc_id();
                let meta = clip.tracks.get(r);
                let name = meta
                    .map(|m| m.name.trim())
                    .filter(|n| !n.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Animación {id}"));
                let mut layer = Layer::new(id, name, true);
                layer.parent = parent;
                if let Some(m) = meta {
                    layer.vector = m.vector;
                    layer.opacity = if m.opacity.is_finite() { m.opacity.clamp(0.0, 1.0) } else { 1.0 };
                    layer.blend = m.blend.raster_mode();
                    layer.clip_below = m.clip_below;
                    layer.lock_alpha = m.lock_alpha;
                    layer.reference = m.reference;
                    layer.draft = m.draft;
                    layer.color_tag = m.color_tag;
                    for (&rel_f, &mk) in &m.motion {
                        let tf = frame.saturating_add(rel_f);
                        if (MIN_START_FRAME..=MAX_FRAME).contains(&tf) && layer.motion.len() < MAX_MOTION_KEYS {
                            let mut mk = mk.sanitized();
                            mk.anchor[0] += ox as f32;
                            mk.anchor[1] += oy as f32;
                            layer.motion.insert(tf, mk.sanitized());
                        }
                    }
                    if layer.vector {
                        for (&rel_f, &ease) in &m.vector_tween {
                            let tf = frame.saturating_add(rel_f);
                            if (MIN_START_FRAME..=MAX_FRAME).contains(&tf) {
                                layer.vector_tween.insert(tf, ease.sanitized());
                            }
                        }
                    }
                }
                let mut row_items: Vec<&ClipItem> = clip.items.iter().filter(|it| it.row == r).collect();
                // Los tramos abiertos van al final para que se detengan en el siguiente cel colocado.
                row_items.sort_by_key(|it| (it.end == OPEN, it.start));
                let mut ids: HashMap<(u32, u32), u32> = HashMap::new();
                let mut next_cel = 1u32;
                let mut taken_names: std::collections::HashSet<String> = std::collections::HashSet::new();
                for it in row_items {
                    let start = frame.saturating_add(it.start);
                    if start > MAX_FRAME {
                        continue;
                    }
                    let cid = *ids.entry((it.layer, it.cel_id)).or_insert_with(|| {
                        let mut adapted = adapt_cel_to_canvas(&it.cel, clip.w, clip.h, dst_w, dst_h, !layer.vector);
                        let prefer = adapted.name.trim().to_string();
                        adapted.name = if !prefer.is_empty() && !taken_names.contains(&prefer) {
                            prefer
                        } else if !prefer.is_empty() && prefer.chars().any(|c| !c.is_ascii_digit()) {
                            let mut k = 2usize;
                            loop {
                                let cand = format!("{prefer} {k}");
                                if !taken_names.contains(&cand) {
                                    break cand;
                                }
                                k += 1;
                            }
                        } else {
                            let mut k = layer.cels.len() + 1;
                            while taken_names.contains(&k.to_string()) {
                                k += 1;
                            }
                            k.to_string()
                        };
                        taken_names.insert(adapted.name.clone());
                        adapted.renew_serial();
                        adapted.pack();
                        let cid = next_cel;
                        next_cel += 1;
                        layer.cels.insert(cid, adapted);
                        cid
                    });
                    let end = if it.end == OPEN {
                        layer.exposure.range(start + 1..).find(|(_, v)| v.is_some()).map_or(OPEN, |(k, _)| *k)
                    } else {
                        frame.saturating_add(it.end).min(MAX_FRAME + 1)
                    };
                    paint(&mut layer.exposure, start, end, Some(cid));
                    out.add(id, start, end);
                }
                layer.next_cel = next_cel;
                layer.normalize_exposure();
                new_layers.push(layer);
            }
            let top_new_idx = insert_idx + new_layers.len() - 1;
            self.layers.splice(insert_idx..insert_idx, new_layers);
            if top_opt.is_none() {
                self.active = top_new_idx;
            }
            batch.push(HistoryEntry::Tree {
                before: tree_before,
                after: self.metas(),
                active_before,
                active_after: self.active,
                spare: Vec::new(),
            });
        }
        batch.extend(track_entries);
        match batch.len() {
            0 => Ok(None),
            1 => {
                self.push_history(batch.pop().unwrap());
                self.mark_all_dirty();
                Ok(Some(out))
            }
            _ => {
                self.push_history(HistoryEntry::Batch(batch));
                self.mark_all_dirty();
                Ok(Some(out))
            }
        }
    }

    /// Pega los frames copiados (sobrescribiendo) en `frame`, desde la pista activa hacia abajo.
    pub fn anim_paste_frames(&mut self, frame: i32) -> Result<Option<FrameSel>, &'static str> {
        let clip = self.frame_clipboard.clone().ok_or("El portapapeles de frames está vacío")?;
        self.anim_paste_clip(&clip, frame, PasteFrameOptions::default())
    }
}

#[cfg(test)]
#[path = "anim_move_tests.rs"]
mod tests;
