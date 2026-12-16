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

use super::{motion, Cel, Document, HistoryEntry, Layer, MotionMap, MAX_FRAME, MIN_START_FRAME};
use crate::tiles::TiledSurface;
use std::collections::{BTreeMap, HashMap};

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

/// Cels copiados de la línea de tiempo, con posiciones relativas a la esquina superior izquierda.
pub(super) struct FrameClip {
    items: Vec<ClipItem>,
    pub(super) w: u32,
    pub(super) h: u32,
}

struct ClipItem {
    row: usize,
    start: i32,
    end: i32,
    layer: u32,
    cel_id: u32,
    cel: Cel,
}

/// Un tramo que hay que colocar en una pista.
struct Place<'a> {
    dest: usize,
    start: i32,
    end: i32,
    src_layer: u32,
    src_cel: u32,
    cel: &'a Cel,
}

/// Cambios preparados sobre una pista; no tocan el documento hasta `commit_tracks`.
struct TrackPlan {
    idx: usize,
    sheet: Sheet,
    /// Claves de movimiento de la pista: insertar y quitar frames las desplaza con la hoja.
    motion: MotionMap,
    cels: Vec<(u32, Cel)>,
    next_cel: u32,
}

impl TrackPlan {
    fn new(idx: usize, l: &Layer) -> Self {
        Self { idx, sheet: l.exposure.clone(), motion: l.motion.clone(), cels: Vec::new(), next_cel: l.next_cel }
    }

    /// Abre `d` frames desde `from` en la hoja y en las claves de movimiento.
    fn shift(&mut self, from: i32, d: i32) -> Result<(), &'static str> {
        room_for(&self.sheet, from, d)?;
        self.shift_motion(from, d)?;
        shift_keys(&mut self.sheet, from, d);
        Ok(())
    }

    fn shift_motion(&mut self, from: i32, d: i32) -> Result<(), &'static str> {
        if motion::shift_from(&mut self.motion, from, d) {
            Ok(())
        } else {
            Err("No caben más frames al final de la línea de tiempo")
        }
    }

    /// Quita los frames `a..b` de la hoja y de las claves de movimiento (un tramo abierto solo vacía la hoja).
    fn remove(&mut self, a: i32, b: i32) {
        remove_range(&mut self.sheet, a, b);
        if b != OPEN {
            motion::remove_range(&mut self.motion, a, b);
        }
    }

    /// Reserva un cel nuevo (un dibujo distinto, que entra comprimido). Conserva `prefer` como nombre si está libre; si no, el número siguiente.
    fn add_cel(&mut self, l: &Layer, mut cel: Cel, prefer: Option<&str>) -> u32 {
        let taken = |n: &str, planned: &[(u32, Cel)]| l.cels.values().chain(planned.iter().map(|c| &c.1)).any(|c| c.name == n);
        cel.name = match prefer.filter(|n| !taken(n, &self.cels)) {
            Some(n) => n.to_string(),
            None => {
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
            if l.exposure == before && p.cels.is_empty() {
                continue;
            }
            l.next_cel = l.next_cel.max(p.next_cel);
            for (id, cel) in p.cels {
                l.cels.insert(id, cel);
                added.push((id, None));
            }
            entries.push(HistoryEntry::Anim { layer_id: l.id, before, after: l.exposure.clone(), added, removed: Vec::new() });
        }
        let entry = match entries.len() {
            0 => return false,
            1 => entries.pop().unwrap(),
            _ => HistoryEntry::Batch(entries),
        };
        self.push_history(entry);
        self.mark_all_dirty();
        true
    }

    /// Calcula las hojas resultantes de vaciar `clear` (pista, inicio, fin) y colocar `places`.
    /// `insert`: `(punto, longitud)` que se abre en cada pista de destino antes de colocar.
    fn plan_places(&self, clear: &[(usize, i32, i32)], places: &[Place], insert: Option<(i32, i32)>) -> Result<(Vec<TrackPlan>, FrameSel), &'static str> {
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
            } else if p.motion.range(at..).next().is_some() {
                p.shift_motion(at, len)?;
            }
        }
        let mut ids: HashMap<(usize, u32, u32), u32> = HashMap::new();
        let mut out = FrameSel::default();
        // Los tramos abiertos van al final: se detienen en el siguiente cel ya colocado.
        for open_pass in [false, true] {
            for pl in places.iter().filter(|p| (p.end == OPEN) == open_pass) {
                let l = &self.layers[pl.dest];
                let p = plans.get_mut(&pl.dest).unwrap();
                // El id solo vale si sigue siendo el mismo dibujo (deshacer puede repartirlo otra vez).
                let same = l.id == pl.src_layer && l.cels.get(&pl.src_cel).is_some_and(|c| c.serial() == pl.cel.serial());
                let id = if same {
                    pl.src_cel
                } else {
                    *ids.entry((pl.dest, pl.src_layer, pl.src_cel)).or_insert_with(|| p.add_cel(l, pl.cel.clone(), Some(&pl.cel.name)))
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
        Ok((plans.into_values().collect(), out))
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
                }
            })
            .collect();
        let (plans, out) = self.plan_places(&clear, &places, insert)?;
        Ok(self.commit_tracks(plans).then_some(out))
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

    /// Copia los cels de la selección (con su separación) al portapapeles de frames.
    pub fn anim_copy_frames(&mut self, sel: &FrameSel) -> Result<(), &'static str> {
        let pieces = self.selected_pieces(sel);
        if pieces.is_empty() {
            return Err("No hay cels en los frames seleccionados");
        }
        let tracks = self.anim_tracks();
        let row0 = pieces.iter().map(|p| p.row).min().unwrap();
        let f0 = pieces.iter().map(|p| p.start).min().unwrap();
        let items = pieces
            .iter()
            .map(|p| {
                let l = &self.layers[tracks[p.row]];
                let mut cel = l.cels[&p.cel].clone();
                cel.pack();
                ClipItem { row: p.row - row0, start: p.start - f0, end: if p.end == OPEN { OPEN } else { p.end - f0 }, layer: l.id, cel_id: p.cel, cel }
            })
            .collect();
        self.frame_clipboard = Some(FrameClip { items, w: self.width, h: self.height });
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

    /// Pega los frames copiados (sobrescribiendo) en `frame`, desde la pista activa hacia abajo.
    pub fn anim_paste_frames(&mut self, frame: i32) -> Result<Option<FrameSel>, &'static str> {
        self.can_edit_frames()?;
        let tracks = self.anim_tracks();
        let top = tracks.iter().position(|&i| i == self.active).ok_or("La capa activa no es una capa de animación")?;
        let clip = self.frame_clipboard.as_ref().ok_or("El portapapeles de frames está vacío")?;
        let frame = frame.clamp(MIN_START_FRAME, MAX_FRAME);
        let mut places = Vec::new();
        for it in &clip.items {
            let dest = *tracks.get(top + it.row).ok_or("No hay suficientes pistas debajo de la activa")?;
            if self.is_locked(dest) {
                return Err("La pista de destino está bloqueada");
            }
            let start = frame.saturating_add(it.start);
            if start > MAX_FRAME {
                continue;
            }
            let end = if it.end == OPEN { OPEN } else { frame.saturating_add(it.end).min(MAX_FRAME + 1) };
            places.push(Place { dest, start, end, src_layer: it.layer, src_cel: it.cel_id, cel: &it.cel });
        }
        let (plans, out) = self.plan_places(&[], &places, None)?;
        Ok(self.commit_tracks(plans).then_some(out))
    }
}

#[cfg(test)]
#[path = "anim_move_tests.rs"]
mod tests;
