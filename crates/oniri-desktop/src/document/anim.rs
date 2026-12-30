//! Animación: tramos y hoja de exposición de las carpetas de animación (cels), rango de la
//! línea de tiempo y operaciones `anim_*` sobre la capa activa.

use super::{Cel, Document, HistoryEntry, Layer};
use crate::tiles::TiledSurface;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Qué pasa al dibujar en un frame retenido (muestra un cel cuya clave es anterior).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HeldFrame {
    /// Se edita el cel retenido (se ve en todos sus frames).
    #[default]
    EditCel,
    /// Cel vacío nuevo desde este frame.
    NewBlank,
    /// Copia nueva del cel retenido desde este frame.
    NewCopy,
}

/// Duración de un cel creado automáticamente al dibujar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CelLength {
    /// Hasta la siguiente clave de exposición; si no hay ninguna, queda abierto hasta el final.
    #[default]
    UntilNext,
    OneFrame,
}

/// Preferencias del cel automático.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoCel {
    pub held: HeldFrame,
    pub length: CelLength,
}

/// Preferencias de animación (`%APPDATA%\Oniri\animation.json`): cel automático (campos al
/// nivel raíz, como siempre) y ajustes del papel cebolla (`onion`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimPrefs {
    #[serde(flatten)]
    pub auto_cel: AutoCel,
    pub onion: super::OnionSkin,
}

/// `animation.json` ocupa menos de 1 KB; un archivo mucho mayor se considera corrupto.
const MAX_PREFS_BYTES: u64 = 64 * 1024;

impl AnimPrefs {
    pub fn default_path() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("animation.json")
    }

    /// Lee las preferencias; archivo ausente o corrupto = valores por defecto.
    pub fn load_from(path: &Path) -> Self {
        use std::io::Read;
        let read = || -> std::io::Result<String> {
            let mut text = String::new();
            std::fs::File::open(path)?.take(MAX_PREFS_BYTES).read_to_string(&mut text)?;
            Ok(text)
        };
        let mut p: Self = read().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        p.onion = p.onion.sanitized();
        p
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| e.to_string())
    }
}

/// Qué quiere hacer la operación que abre un trazo: decide qué pasa en frames sin cel propio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeIntent {
    /// Crea contenido (pincel, figuras, rellenos, degradado): puede crear un cel.
    Paint,
    /// Trazo que solo actúa sobre lo que ya hay (goma, difuminar): nunca crea un cel vacío.
    Erase,
    /// Orden sobre el contenido existente (borrar, filtros, licuar, transformar): nunca crea un
    /// cel; en un frame retenido edita ese cel.
    Modify,
}

/// Cel creado para el trazo en curso. Solo entra en el historial si el trazo cambia píxeles;
/// si no, se retira sin dejar rastro.
pub(crate) struct PendingCel {
    pub(super) id: u32,
    frame: i32,
    /// Estado previo de la capa.
    next_cel: u32,
    exposure: BTreeMap<i32, Option<u32>>,
}

impl Layer {
    /// Crea el cel automático en `frame` (vacío, o copia de `copy_of`).
    pub(super) fn add_pending_cel(&mut self, frame: i32, w: u32, h: u32, copy_of: Option<u32>, length: CelLength) -> PendingCel {
        let (next_cel, exposure) = (self.next_cel, self.exposure.clone());
        let copy = copy_of.and_then(|c| self.cels.get(&c)).map(|c| c.to_hot().into_owned());
        let copy_vec = copy_of.and_then(|c| self.cels.get(&c)).and_then(|c| c.vector().cloned());
        let id = self.create_cel(w, h);
        if let (Some(s), Some(c)) = (copy, self.cels.get_mut(&id)) {
            c.set_surf(s);
        }
        if let Some(c) = self.cels.get_mut(&id) {
            if let Some(v) = copy_vec {
                c.set_vector(Some(v));
            } else if self.vector && c.vector().is_none() {
                c.set_vector(Some(super::vector::VectorDrawing::default()));
            }
        }
        match length {
            CelLength::UntilNext => {
                self.exposure.insert(frame, Some(id));
                self.normalize_exposure();
            }
            CelLength::OneFrame => self.expose_one(frame, Some(id)),
        }
        PendingCel { id, frame, next_cel, exposure }
    }
}

impl Document {
    /// Cel sobre el que actuará un trazo en la capa de animación `idx`, creando uno pendiente si
    /// corresponde. El `bool` indica que lo que se ve en pantalla cambia al crearlo.
    pub(super) fn stroke_target_cel(&mut self, idx: usize, intent: StrokeIntent) -> Result<(u32, Option<PendingCel>, bool), &'static str> {
        let (w, h, frame, prefs) = (self.width, self.height, self.frame, self.auto_cel);
        let layer = &mut self.layers[idx];
        let copy_of = match layer.span_at(frame) {
            None => match intent {
                StrokeIntent::Paint => None,
                StrokeIntent::Erase => return Err("Frame vacío: no hay dibujo sobre el que actuar"),
                StrokeIntent::Modify => return Err("Frame vacío: no hay nada que modificar"),
            },
            Some(span) if span.start < frame && intent != StrokeIntent::Modify => match (prefs.held, intent) {
                (HeldFrame::EditCel, _) => return Ok((span.cel, None, false)),
                (HeldFrame::NewBlank, StrokeIntent::Erase) => {
                    return Err("Frame retenido en modo «cel nuevo vacío»: no hay nada sobre lo que actuar")
                }
                (HeldFrame::NewBlank, _) => None,
                (HeldFrame::NewCopy, _) => Some(span.cel),
            },
            Some(span) => return Ok((span.cel, None, false)),
        };
        let held = layer.span_at(frame).is_some();
        let p = layer.add_pending_cel(frame, w, h, copy_of, prefs.length);
        Ok((p.id, Some(p), held))
    }

    /// Hay un cel automático sin confirmar (el historial no puede moverse bajo él).
    pub(super) fn has_pending_cel(&self) -> bool {
        self.stroke.as_ref().is_some_and(|s| s.pending.is_some())
    }

    /// Retira un cel pendiente: la capa queda como antes del trazo (también la numeración).
    pub(super) fn discard_pending_cel(&mut self, idx: usize, p: PendingCel) {
        if let Some(l) = self.layers.get_mut(idx) {
            l.cels.remove(&p.id);
            l.exposure = p.exposure;
            l.next_cel = p.next_cel;
        }
        self.ensure_resident();
        self.mark_all_dirty();
    }

    /// Convierte un cel pendiente en su entrada de historial y deja el aviso para la interfaz.
    pub(super) fn confirm_pending_cel(&mut self, idx: usize, p: PendingCel) -> HistoryEntry {
        let l = &self.layers[idx];
        let name = l.cel(p.id).map_or("?", |c| c.name.as_str());
        self.new_cel_notice = Some(format!("Nuevo cel «{}» en el frame {}", name, p.frame));
        HistoryEntry::Anim { layer_id: l.id, before: p.exposure, after: l.exposure.clone(), added: vec![(p.id, None)], removed: vec![] }
    }

    /// Aviso del último cel creado automáticamente (se entrega una sola vez).
    pub fn take_cel_notice(&mut self) -> Option<String> {
        self.new_cel_notice.take()
    }
}

/// Tramo de la hoja de exposición: el cel `cel` se ve en los frames `start..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CelSpan {
    pub start: i32,
    pub end: i32,
    pub cel: u32,
}

#[cfg(test)]
impl CelSpan {
    /// Duración en frames (saturada: el último tramo de `span_at` termina en `i32::MAX`).
    pub fn len(&self) -> i32 {
        self.end.saturating_sub(self.start)
    }
}

/// Primer frame editable de la línea de tiempo (pre-roll: 0, -1, ...).
pub const MIN_START_FRAME: i32 = -240;
/// Último frame editable de la línea de tiempo.
pub const MAX_FRAME: i32 = 1_000_000;

/// Rango inclusivo `start..=end` de frames (reproducción o exportación). No limita lo que se
/// puede ver o editar: eso es la extensión `MIN_START_FRAME..=MAX_FRAME`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRange {
    pub start: i32,
    pub end: i32,
}

impl FrameRange {
    /// Normaliza: ambos extremos dentro de la extensión y `start <= end`.
    pub fn new(start: i32, end: i32) -> Self {
        let start = start.clamp(MIN_START_FRAME, MAX_FRAME);
        Self { start, end: end.clamp(start, MAX_FRAME) }
    }

    /// Duración en frames.
    pub fn count(&self) -> i32 {
        self.end.saturating_sub(self.start).saturating_add(1)
    }

    pub fn frames(&self) -> std::ops::RangeInclusive<i32> {
        self.start..=self.end
    }

    pub fn contains(&self, frame: i32) -> bool {
        self.frames().contains(&frame)
    }

    /// Frame desde el que arranca la reproducción al pulsar «Reproducir»: fuera del rango (o
    /// parado en el último frame sin bucle) se empieza por el inicio.
    pub fn play_from(&self, frame: i32, looping: bool) -> i32 {
        if !self.contains(frame) || (!looping && frame == self.end) {
            self.start
        } else {
            frame
        }
    }

    /// Frame que sigue a `frame` durante la reproducción; `None` = detenerse (sin bucle).
    pub fn next_playback_frame(&self, frame: i32, looping: bool) -> Option<i32> {
        if !self.contains(frame) {
            Some(self.start)
        } else if frame < self.end {
            Some(frame + 1)
        } else {
            looping.then_some(self.start)
        }
    }
}

/// Rangos del documento: reproducción y, si difiere de ella, exportación.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ranges {
    pub playback: FrameRange,
    /// `None` = la exportación sigue al rango de reproducción.
    pub export: Option<FrameRange>,
}

impl Default for Ranges {
    fn default() -> Self {
        Self { playback: FrameRange::new(1, 24), export: None }
    }
}

impl Document {
    pub fn ranges(&self) -> Ranges {
        self.ranges
    }

    pub fn playback_range(&self) -> FrameRange {
        self.ranges.playback
    }

    /// Rango que exportan la secuencia PNG y el GIF.
    pub fn export_range(&self) -> FrameRange {
        self.ranges.export.unwrap_or(self.ranges.playback)
    }

    /// Fija los rangos al cargar o crear el documento (sin historial).
    pub fn init_ranges(&mut self, ranges: Ranges) {
        self.ranges = ranges;
        self.range_gesture = None;
    }

    /// Cambia los rangos dentro de un gesto (arrastre): se ve al momento y entra en el historial
    /// como un solo paso al llamar a `end_range_edit`.
    pub fn edit_ranges(&mut self, ranges: Ranges) {
        if ranges == self.ranges || self.is_stroking() {
            return;
        }
        self.range_gesture.get_or_insert(self.ranges);
        self.ranges = ranges;
    }

    /// Cierra el gesto en curso; si los rangos acaban como empezaron no deja rastro.
    pub fn end_range_edit(&mut self) {
        if let Some(before) = self.range_gesture.take() {
            if before != self.ranges {
                self.push_history(HistoryEntry::Range(before));
            }
        }
    }

    /// Cambio de rangos de un solo paso.
    pub fn set_ranges(&mut self, ranges: Ranges) {
        self.end_range_edit();
        self.edit_ranges(ranges);
        self.end_range_edit();
    }

    /// Mayor frame con una clave de exposición en alguna capa de animación.
    pub fn last_key_frame(&self) -> Option<i32> {
        self.layers.iter().filter_map(|l| l.exposure.range(..=MAX_FRAME).next_back().map(|(k, _)| *k)).max()
    }
}

impl Layer {
    /// Cel expuesto en `frame` (o `None` si está vacío).
    #[inline]
    pub fn cel_at(&self, frame: i32) -> Option<u32> {
        self.exposure.range(..=frame).next_back().and_then(|(_, c)| *c)
    }

    /// Cels de la carpeta en orden de creación: (id, nombre, primer frame donde se expone).
    pub fn cel_list(&self) -> Vec<(u32, String, Option<i32>)> {
        let mut first_frame: HashMap<u32, i32> = HashMap::with_capacity(self.cels.len());
        for (&f, &v) in &self.exposure {
            if let Some(id) = v {
                first_frame.entry(id).or_insert(f);
            }
        }
        self.cels
            .iter()
            .map(|(id, c)| (*id, c.name.clone(), first_frame.get(id).copied()))
            .collect()
    }

    /// Tramos de exposición visibles en `min_frame..=max_frame` (recortados a ese rango).
    pub fn spans(&self, min_frame: i32, max_frame: i32) -> Vec<CelSpan> {
        let limit = max_frame.saturating_add(1);
        let keys: Vec<(i32, Option<u32>)> = self.exposure.iter().map(|(k, v)| (*k, *v)).collect();
        let mut out = Vec::new();
        for (i, (start, v)) in keys.iter().enumerate() {
            let Some(cel) = v else { continue };
            let end = keys.get(i + 1).map_or(limit, |n| n.0);
            let (s, e) = ((*start).max(min_frame), end.min(limit));
            if e > s {
                out.push(CelSpan { start: s, end: e, cel: *cel });
            }
        }
        out
    }

    /// Tramos que tocan la ventana `first..=last`, sin recortar (el que queda abierto termina en
    /// `i32::MAX`). Solo recorre las claves de la ventana, no toda la hoja.
    pub fn spans_in(&self, first: i32, last: i32) -> Vec<CelSpan> {
        let from = self.exposure.range(..=first).next_back().map_or(first, |(k, _)| *k);
        let mut out = Vec::new();
        if from > last {
            return out;
        }
        let mut keys = self.exposure.range(from..).peekable();
        while let Some((&start, &v)) = keys.next() {
            if start > last {
                break;
            }
            let end = keys.peek().map_or(i32::MAX, |(k, _)| **k);
            if let Some(cel) = v.filter(|_| end > first) {
                out.push(CelSpan { start, end, cel });
            }
        }
        out
    }

    /// Tramo que contiene `frame`, si hay un cel expuesto ahí.
    pub fn span_at(&self, frame: i32) -> Option<CelSpan> {
        let (start, cel) = self.exposure.range(..=frame).next_back().map(|(k, v)| (*k, *v))?;
        let cel = cel?;
        let end = self.exposure.range(frame + 1..).next().map_or(i32::MAX, |(k, _)| *k);
        Some(CelSpan { start, end, cel })
    }

    /// Número de tramos de cel visibles en `min_frame..=max_frame`.
    pub fn cel_count(&self, min_frame: i32, max_frame: i32) -> usize {
        let limit = max_frame.saturating_add(1);
        let mut count = 0usize;
        let mut iter = self.exposure.iter().peekable();
        while let Some((&start, &v)) = iter.next() {
            if v.is_none() {
                continue;
            }
            let end = iter.peek().map_or(limit, |(&k, _)| k);
            if end.min(limit) > start.max(min_frame) {
                count += 1;
            }
        }
        count
    }

    /// Crea un cel vacío (nombre = número consecutivo) y devuelve su id.
    pub(super) fn create_cel(&mut self, w: u32, h: u32) -> u32 {
        let id = self.next_cel;
        self.next_cel += 1;
        let n = self.cels.len() + 1;
        let mut name = n.to_string();
        let mut k = n;
        while self.cels.values().any(|c| c.name == name) {
            k += 1;
            name = k.to_string();
        }
        let mut cel = Cel::new(name, TiledSurface::new(w, h));
        if self.vector {
            cel.set_vector(Some(super::vector::VectorDrawing::default()));
        }
        self.cels.insert(id, cel);
        id
    }

    /// Expone `cel` solo en `frame` (1 frame); lo que se veía después continúa desde `frame + 1`.
    pub(super) fn expose_one(&mut self, frame: i32, cel: Option<u32>) {
        let before_next = self.raw_at(frame + 1);
        self.exposure.insert(frame, cel);
        self.exposure.entry(frame + 1).or_insert(before_next);
        self.normalize_exposure();
    }

    /// Valor de exposición vigente en `frame` (incluye vacío explícito).
    pub(super) fn raw_at(&self, frame: i32) -> Option<u32> {
        self.exposure.range(..=frame).next_back().and_then(|(_, v)| *v)
    }

    /// Prepara la hoja de la capa para combinar encima la de `upper` (ver `merge_down`): cada par
    /// distinto (cel inferior, cel superior) que se ve en algún frame acaba en un cel propio, de
    /// modo que un cel compartido nunca recibe tinta de otros frames. Devuelve los pares
    /// (cel superior, cel destino) cuyos píxeles falta fundir. Con `upper_hidden` la superior no
    /// aporta tinta.
    pub(super) fn merge_exposure(&mut self, upper: &Layer, upper_hidden: bool, w: u32, h: u32) -> Vec<(u32, u32)> {
        // La hoja combinada solo cambia donde cambia alguna de las dos: no hacen falta más claves
        // (un tramo abierto sigue abierto).
        let keys: BTreeSet<i32> = self.exposure.keys().chain(upper.exposure.keys()).copied().collect();
        let segments: Vec<(i32, Option<u32>, Option<u32>)> = keys
            .into_iter()
            .map(|k| {
                let lo = self.raw_at(k);
                // Sobre un cel inferior, un dibujo sin tinta equivale a no tener nada encima.
                let hi = upper.raw_at(k).filter(|u| lo.is_none() || (!upper_hidden && upper.cel(*u).is_some_and(|c| !c.is_empty())));
                (k, lo, hi)
            })
            .collect();
        // Cels inferiores que en algún frame se ven solos: su original no se puede tocar.
        let mut taken: HashSet<u32> = segments.iter().filter(|s| s.2.is_none()).filter_map(|s| s.1).collect();
        let mut targets: HashMap<(Option<u32>, u32), u32> = HashMap::new();
        let mut pairs = Vec::new();
        let mut exposure = BTreeMap::new();
        // Las copias se hacen aquí, antes de fundir nada: parten del cel inferior intacto.
        for (k, lo, hi) in segments {
            let value = match hi {
                None => lo,
                Some(u) => Some(*targets.entry((lo, u)).or_insert_with(|| {
                    let target = match lo {
                        Some(l) if taken.insert(l) => l,
                        _ => {
                            let copy = lo.and_then(|l| self.cels.get(&l)).map(|c| c.to_hot().into_owned());
                            let id = self.create_cel(w, h);
                            if let (Some(s), Some(c)) = (copy, self.cels.get_mut(&id)) {
                                c.set_surf(s);
                            }
                            id
                        }
                    };
                    pairs.push((u, target));
                    target
                })),
            };
            exposure.insert(k, value);
        }
        self.exposure = exposure;
        self.normalize_exposure();
        pairs
    }

    /// Elimina claves redundantes (igual a la anterior) y vacíos iniciales.
    pub(super) fn normalize_exposure(&mut self) {
        let mut prev: Option<Option<u32>> = None;
        let mut remove = Vec::new();
        for (k, v) in self.exposure.iter() {
            match prev {
                None if v.is_none() => remove.push(*k),
                Some(p) if p == *v => remove.push(*k),
                _ => prev = Some(*v),
            }
        }
        for k in remove {
            self.exposure.remove(&k);
        }
    }
}

// ---------------------------------------------------------------------------
// Hoja de exposición (cels de animación)
// ---------------------------------------------------------------------------

impl Document {
    /// Aplica `f` a la capa de animación activa registrando el cambio en el historial.
    fn anim_edit(&mut self, f: impl FnOnce(&mut Layer, u32, u32, &mut Vec<(u32, Option<Cel>)>, &mut Vec<(u32, Option<Cel>)>) -> Result<(), &'static str>) -> Result<(), &'static str> {
        let (w, h) = (self.width, self.height);
        if self.has_pending_cel() {
            return Err("Hay un trazo en curso");
        }
        let locked = self.is_locked(self.active);
        let l = self.layers.get_mut(self.active).ok_or("No hay capa activa")?;
        if !l.animated {
            return Err("La capa activa no es una capa de animación");
        }
        if locked {
            return Err("La capa está bloqueada");
        }
        let before = l.exposure.clone();
        let lt_before = l.lt.clone();
        let (mut added, mut removed) = (Vec::new(), Vec::new());
        f(l, w, h, &mut added, &mut removed)?;
        l.normalize_exposure();
        let after = l.exposure.clone();
        let layer_id = l.id;
        // Un cel eliminado se lleva su tabla de mesa de luz (los ids se pueden reutilizar al
        // deshacer): va en el mismo paso, así deshacer la devuelve.
        for (id, _) in &removed {
            l.lt.per_cel.remove(id);
        }
        let lt_after = l.lt.clone();
        if before != after || !added.is_empty() || !removed.is_empty() {
            let anim = HistoryEntry::Anim { layer_id, before, after, added, removed };
            let frame = self.frame;
            if lt_before != lt_after {
                let lt = HistoryEntry::LightTable { layer_id, before: Box::new(lt_before), after: Box::new(lt_after), frame };
                self.push_history(HistoryEntry::Batch(vec![anim, lt]));
            } else {
                self.push_history(anim);
            }
            self.mark_all_dirty();
        }
        self.ensure_resident();
        Ok(())
    }

    /// Crea un cel vacío expuesto en `frame` (1 frame) en la capa de animación activa.
    pub fn anim_new_cel(&mut self, frame: i32) -> Result<(), &'static str> {
        self.anim_edit(|l, w, h, added, _| {
            let id = l.create_cel(w, h);
            l.expose_one(frame, Some(id));
            added.push((id, None));
            Ok(())
        })
    }

    /// Deja vacío el tramo que contiene `frame` (el cel sigue existiendo en la carpeta).
    pub fn anim_clear_span(&mut self, frame: i32) -> Result<(), &'static str> {
        self.anim_edit(|l, _, _, _, _| {
            let span = l.span_at(frame).ok_or("No hay cel en ese frame")?;
            l.exposure.insert(span.start, None);
            Ok(())
        })
    }

    /// Cambia la duración (en frames) del tramo que empieza en `start`. Se detiene en el siguiente cel.
    pub fn anim_set_duration(&mut self, start: i32, len: i32) -> Result<(), &'static str> {
        self.anim_edit(|l, _, _, _, _| {
            let span = l.span_at(start).filter(|s| s.start == start).ok_or("No hay cel que empiece en ese frame")?;
            let next_cel_key = l.exposure.range(start + 1..).find(|(_, v)| v.is_some()).map_or(i32::MAX, |(k, _)| *k);
            let new_end = (start + len.max(1)).min(next_cel_key);
            if new_end == span.end {
                return Ok(());
            }
            let after = if new_end < span.end { None } else { l.raw_at(new_end) };
            l.exposure.retain(|k, _| *k <= start || *k >= new_end);
            l.exposure.insert(new_end, after);
            Ok(())
        })
    }

    /// Copia el cel visible en `frame` al portapapeles de cels.
    pub fn anim_copy(&mut self, frame: i32) -> Result<(), &'static str> {
        let l = self.active_layer().ok_or("No hay capa activa")?;
        let surf = l.animated.then(|| l.surface_cow(frame)).flatten().ok_or("No hay cel en ese frame")?;
        self.cel_clipboard = Some(surf.into_owned());
        Ok(())
    }

    pub fn has_cel_clipboard(&self) -> bool {
        self.cel_clipboard.is_some()
    }

    pub fn cel_clipboard(&self) -> Option<&TiledSurface> {
        self.cel_clipboard.as_ref()
    }

    /// Pega una superficie cualquiera como un cel nuevo de 1 frame en `frame` (centrada si cambia el tamaño).
    pub fn anim_paste_surface(&mut self, clip: &TiledSurface, frame: i32) -> Result<(), &'static str> {
        let (dw, dh) = (self.width, self.height);
        let surf = if clip.w == dw && clip.h == dh {
            clip.clone()
        } else {
            let ox = ((dw as i64 - clip.w as i64) / 2) as i32;
            let oy = ((dh as i64 - clip.h as i64) / 2) as i32;
            super::canvas_ops::translate_surface(clip, dw, dh, ox, oy)
        };
        self.anim_edit(|l, w, h, added, _| {
            let id = l.create_cel(w, h);
            l.cels.get_mut(&id).unwrap().set_surf(surf);
            l.expose_one(frame, Some(id));
            added.push((id, None));
            Ok(())
        })
    }

    /// Pega el portapapeles como un cel nuevo de 1 frame en `frame`.
    pub fn anim_paste(&mut self, frame: i32) -> Result<(), &'static str> {
        let clip = self.cel_clipboard.clone().ok_or("El portapapeles de cels está vacío")?;
        self.anim_paste_surface(&clip, frame)
    }

    /// Expone un cel existente de la carpeta en `frame` (1 frame).
    pub fn anim_expose(&mut self, frame: i32, cel: u32) -> Result<(), &'static str> {
        self.anim_edit(|l, _, _, _, _| {
            if !l.cels.contains_key(&cel) {
                return Err("Ese cel no existe");
            }
            l.expose_one(frame, Some(cel));
            Ok(())
        })
    }

    /// Elimina un cel de la carpeta y todas sus exposiciones.
    pub fn anim_delete_cel(&mut self, cel: u32) -> Result<(), &'static str> {
        self.anim_edit(|l, _, _, _, removed| {
            let c = l.cels.remove(&cel).ok_or("Ese cel no existe")?;
            for v in l.exposure.values_mut() {
                if *v == Some(cel) {
                    *v = None;
                }
            }
            removed.push((cel, Some(c)));
            Ok(())
        })
    }

    /// Renombra un cel de la capa activa.
    pub fn anim_rename_cel(&mut self, cel: u32, name: String) {
        if let Some(c) = self.layers.get_mut(self.active).and_then(|l| l.cel_mut(cel)) {
            c.name = name;
        }
    }

    /// Miniatura de un cel concreto (para la lista de cels de la carpeta).
    pub fn cel_thumbnail(&self, idx: usize, cel: u32, tw: u32, th: u32) -> Vec<u8> {
        match self.layers.get(idx).and_then(|l| l.cel(cel)) {
            Some(c) => (*c.thumbnail(self.width, self.height, tw, th)).clone(),
            None => vec![0u8; (tw * th * 4) as usize],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::paint;
    use crate::tiles::Canvas;

    /// Documento cuyos cels automáticos duran 1 frame.
    fn one_frame_doc(side: u32) -> Document {
        let mut d = Document::new(side, side);
        d.auto_cel.length = CelLength::OneFrame;
        d
    }

    #[test]
    fn cel_duration_hold_and_clamp() {
        let mut d = one_frame_doc(64);
        paint(&mut d, 1, 1, [0, 0, 0, 255]); // frame 1 → cel "1" (1 frame)
        let l = d.active;
        assert_eq!(d.layers[l].spans(1, 24), vec![CelSpan { start: 1, end: 2, cel: 1 }]);
        // Extender a 4 frames: el mismo cel se ve en 1..=4.
        d.anim_set_duration(1, 4).unwrap();
        assert_eq!(d.layers[l].cel_at(4), Some(1));
        assert_eq!(d.layers[l].cel_at(5), None);
        // Dibujar en el frame 3 (retenido) edita el MISMO cel, no crea otro.
        d.set_frame(3);
        paint(&mut d, 2, 2, [0, 0, 0, 255]);
        assert_eq!(d.layers[l].cel_list().len(), 1);
        // Nuevo cel en el frame 6, luego extender el primero: se detiene en el 6.
        d.anim_new_cel(6).unwrap();
        d.anim_set_duration(1, 20).unwrap();
        let spans = d.layers[l].spans(1, 24);
        assert_eq!(spans[0], CelSpan { start: 1, end: 6, cel: 1 });
        assert_eq!(spans[1].start, 6);
        // Acortar a 2 frames deja vacío 3..6.
        d.anim_set_duration(1, 2).unwrap();
        assert_eq!(d.layers[l].cel_at(3), None);
        assert_eq!(d.layers[l].cel_at(6), Some(spans[1].cel));
        // Deshacer restaura la duración anterior.
        d.undo();
        assert_eq!(d.layers[l].cel_at(5), Some(1));
    }

    /// Capa de animación activa.
    fn layer(d: &Document) -> &Layer {
        &d.layers[d.active]
    }

    fn pixel(d: &Document, frame: i32, x: u32) -> Option<[u8; 4]> {
        layer(d).surface_cow(frame).map(|s| s.pixel(x, x))
    }

    /// Cel "1" con tinta en (1,1), abierto desde el frame 1; deja el documento en `frame`.
    fn held_doc(frame: i32, held: HeldFrame) -> Document {
        let mut d = Document::new(64, 64);
        paint(&mut d, 1, 1, INK);
        d.auto_cel.held = held;
        d.set_frame(frame);
        d.take_cel_notice();
        d
    }

    const INK: [u8; 4] = [10, 20, 30, 255];

    /// Estado observable que un trazo descartado no debe tocar.
    fn trace(d: &Document) -> (usize, BTreeMap<i32, Option<u32>>, u32, u64, usize, usize) {
        let l = layer(d);
        (l.cels.len(), l.exposure.clone(), l.next_cel, d.edit_serial(), d.undo.len(), d.redo.len())
    }

    /// Documento en el frame 3, sin cels y con algo pendiente de rehacer.
    fn blank_doc_with_redo() -> Document {
        let mut d = Document::new(64, 64);
        paint(&mut d, 1, 1, INK);
        assert!(d.undo());
        d.set_frame(3);
        d
    }

    #[test]
    fn auto_cel_is_a_single_undo_step() {
        let mut d = Document::new(64, 64);
        d.set_frame(3);
        paint(&mut d, 1, 1, INK);
        assert_eq!(d.undo.len(), 1);
        assert_eq!(d.take_cel_notice().as_deref(), Some("Nuevo cel «1» en el frame 3"));
        assert_eq!(d.take_cel_notice(), None);
        assert!(d.undo());
        assert!(layer(&d).cels.is_empty() && layer(&d).exposure.is_empty());
        assert!(!d.can_undo());
        assert!(d.redo());
        assert_eq!(pixel(&d, 3, 1), Some(INK));
        assert!(!d.can_redo());
        assert!(d.undo() && d.redo()); // ida y vuelta repetida
        assert_eq!(pixel(&d, 3, 1), Some(INK));
    }

    #[test]
    fn empty_stroke_leaves_no_trace() {
        let mut d = blank_doc_with_redo();
        d.take_cel_notice();
        let before = trace(&d);
        d.begin_stroke().unwrap();
        d.end_stroke();
        assert_eq!(trace(&d), before);
        // Tocar teselas sin cambiar ningún píxel tampoco cuenta.
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([0, 0, 8, 8], true, &mut |_, _, _, _, _| {});
        d.after_stamp([0, 0, 8, 8]);
        d.end_stroke();
        assert_eq!(trace(&d), before);
        assert_eq!(d.take_cel_notice(), None);
        assert!(d.redo());
        assert_eq!(pixel(&d, 1, 1), Some(INK));
    }

    #[test]
    fn cancelled_stroke_discards_the_pending_cel() {
        let mut d = blank_doc_with_redo();
        let before = trace(&d);
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([2, 2, 3, 3], true, &mut |p, _, _, _, _| p.fill(255));
        d.after_stamp([2, 2, 3, 3]);
        // Con el cel sin confirmar el historial y la hoja de exposición no se mueven.
        assert!(!d.undo() && !d.redo());
        assert!(d.anim_new_cel(9).is_err());
        assert!(d.begin_stroke().is_err());
        d.cancel_stroke();
        assert_eq!(trace(&d), before);
        assert!(d.can_redo());
    }

    #[test]
    fn erase_and_commands_do_nothing_on_blank_frames() {
        let mut d = blank_doc_with_redo();
        let before = trace(&d);
        assert!(d.begin_stroke_for(StrokeIntent::Erase).is_err());
        assert!(d.clear_active().is_err());
        assert!(d.apply_filter(crate::document::FilterKind::Invert).is_err());
        assert!(d.remove_dust(4).is_err());
        assert!(d.liquify_begin().is_err());
        assert!(!d.is_liquifying());
        assert!(d.lift_for_transform().is_err());
        assert!(d.brightness_to_opacity().is_err());
        assert!(!d.is_stroking());
        assert_eq!(trace(&d), before);
        // Rellenar sí crea contenido, en un solo paso.
        d.fill_selection([1, 2, 3]).unwrap();
        assert_eq!(d.undo.len(), 1);
        assert_eq!(pixel(&d, 3, 5), Some([1, 2, 3, 255]));
        assert!(d.undo());
        assert!(layer(&d).cels.is_empty());
    }

    #[test]
    fn held_frame_edit_mode_paints_the_held_cel() {
        let mut d = held_doc(3, HeldFrame::EditCel);
        paint(&mut d, 2, 2, INK);
        assert_eq!(layer(&d).cels.len(), 1);
        assert_eq!(pixel(&d, 1, 2), Some(INK));
        assert_eq!(d.take_cel_notice(), None);
    }

    #[test]
    fn held_frame_new_blank_mode() {
        let mut d = held_doc(3, HeldFrame::NewBlank);
        let before = trace(&d);
        // La goma no tiene nada sobre lo que actuar en un cel vacío.
        assert!(d.begin_stroke_for(StrokeIntent::Erase).is_err());
        d.begin_stroke().unwrap();
        d.end_stroke();
        assert_eq!(trace(&d), before);
        assert_eq!(pixel(&d, 3, 1), Some(INK)); // vuelve a verse el retenido
        paint(&mut d, 2, 2, INK);
        assert_eq!(d.undo.len(), 2);
        assert_eq!(layer(&d).cels.len(), 2);
        assert_eq!(pixel(&d, 3, 1), Some([0; 4]));
        assert_eq!(pixel(&d, 3, 2), Some(INK));
        assert_eq!(pixel(&d, 2, 2), Some([0; 4])); // el cel anterior no cambia
        assert!(d.undo());
        assert_eq!((layer(&d).cels.len(), pixel(&d, 3, 1)), (1, Some(INK)));
        assert!(d.redo());
        assert_eq!(pixel(&d, 3, 2), Some(INK));
        // En el frame clave del cel se edita ese cel.
        paint(&mut d, 4, 4, INK);
        assert_eq!(layer(&d).cels.len(), 2);
    }

    #[test]
    fn held_frame_new_copy_mode() {
        let mut d = held_doc(3, HeldFrame::NewCopy);
        let before = trace(&d);
        // Borrar donde no hay nada: la copia se descarta.
        d.begin_stroke_for(StrokeIntent::Erase).unwrap();
        d.end_stroke();
        assert_eq!(trace(&d), before);
        paint(&mut d, 2, 2, INK);
        assert_eq!(layer(&d).cels.len(), 2);
        assert_eq!((pixel(&d, 3, 1), pixel(&d, 3, 2)), (Some(INK), Some(INK)));
        assert_eq!(pixel(&d, 2, 2), Some([0; 4]));
        assert!(d.undo());
        assert_eq!((layer(&d).cels.len(), pixel(&d, 3, 2)), (1, Some([0; 4])));
    }

    #[test]
    fn commands_on_held_frames_edit_the_held_cel() {
        for held in [HeldFrame::NewBlank, HeldFrame::NewCopy] {
            let mut d = held_doc(3, held);
            d.clear_active().unwrap();
            assert_eq!(layer(&d).cels.len(), 1);
            assert_eq!(pixel(&d, 1, 1), Some([0; 4]));
        }
    }

    #[test]
    fn auto_cel_length_modes() {
        let spans = |d: &Document| layer(d).spans(MIN_START_FRAME, 24).iter().map(|s| (s.start, s.end)).collect::<Vec<_>>();
        // Hasta el siguiente cel (por defecto).
        let mut d = Document::new(64, 64);
        d.anim_new_cel(10).unwrap();
        d.set_frame(3);
        paint(&mut d, 1, 1, INK);
        assert_eq!(spans(&d), vec![(3, 10), (10, 11)]);
        // Tras un vacío explícito y sin claves posteriores: abierto hasta el final.
        d.set_frame(15);
        paint(&mut d, 1, 1, INK);
        assert_eq!(spans(&d), vec![(3, 10), (10, 11), (15, 25)]);
        assert_eq!(layer(&d).cel_at(i32::MAX - 1), layer(&d).cel_at(15));
        // 1 frame.
        let mut d = Document::new(64, 64);
        d.auto_cel.length = CelLength::OneFrame;
        d.set_frame(3);
        paint(&mut d, 1, 1, INK);
        assert_eq!(spans(&d), vec![(3, 4)]);
        // Sobre un frame retenido: hasta el final del tramo, o 1 frame y vuelve el retenido.
        for (length, expected) in [(CelLength::UntilNext, vec![(1, 3), (3, 8)]), (CelLength::OneFrame, vec![(1, 3), (3, 4), (4, 8)])] {
            let mut d = held_doc(3, HeldFrame::NewBlank);
            d.anim_set_duration(1, 7).unwrap();
            d.auto_cel.length = length;
            paint(&mut d, 2, 2, INK);
            assert_eq!(spans(&d), expected);
        }
    }

    #[test]
    fn auto_cel_on_negative_frames() {
        let mut d = Document::new(64, 64);
        d.set_frame(-5);
        paint(&mut d, 1, 1, INK);
        assert_eq!(d.take_cel_notice().as_deref(), Some("Nuevo cel «1» en el frame -5"));
        d.auto_cel.held = HeldFrame::NewCopy;
        d.set_frame(-2);
        paint(&mut d, 2, 2, INK);
        let spans: Vec<_> = layer(&d).spans(MIN_START_FRAME, 24).iter().map(|s| (s.start, s.end)).collect();
        assert_eq!(spans, vec![(-5, -2), (-2, 25)]);
        assert!(d.undo() && d.undo());
        assert!(layer(&d).cels.is_empty());
        assert!(d.redo() && d.redo());
        assert_eq!((pixel(&d, -2, 1), pixel(&d, -3, 2)), (Some(INK), Some([0; 4])));
    }

    #[test]
    fn locked_folder_prevents_auto_cel() {
        let mut d = Document::new(64, 64);
        d.group_active_into_folder();
        let folder = d.active;
        d.layers[folder].locked = true;
        d.active = d.layers.iter().position(|l| l.animated).unwrap();
        let before = trace(&d);
        assert_eq!(d.begin_stroke(), Err("La capa está bloqueada"));
        assert_eq!(d.begin_stroke_for(StrokeIntent::Erase), Err("La capa está bloqueada"));
        assert_eq!(d.anim_new_cel(2), Err("La capa está bloqueada"));
        assert_eq!(trace(&d), before);
    }

    #[test]
    fn text_survives_discarded_strokes_and_returns_on_undo() {
        let mut d = Document::new(64, 64);
        d.add_layer(false);
        let i = d.active;
        d.layers[i].text = Some(Default::default());
        d.begin_stroke().unwrap();
        d.end_stroke();
        assert!(d.layers[i].text.is_some());
        paint(&mut d, 1, 1, INK);
        assert!(d.layers[i].text.is_none());
        d.lift_for_transform().unwrap();
        d.cancel_transform();
        assert!(d.undo());
        assert!(d.layers[i].text.is_some());
        // Cancelar una transformación conserva texto y píxeles.
        assert!(d.redo() && d.undo());
        assert!(d.redo());
        d.layers[i].text = Some(Default::default());
        d.lift_for_transform().unwrap();
        d.cancel_transform();
        assert!(d.layers[i].text.is_some());
        assert_eq!(d.layers[i].surface(1).unwrap().pixel(1, 1), INK);
    }

    #[test]
    fn auto_cel_prefs_round_trip() {
        let path = std::env::temp_dir().join(format!("oniri-anim-prefs-{}.json", std::process::id()));
        let mut p = AnimPrefs { auto_cel: AutoCel { held: HeldFrame::NewCopy, length: CelLength::OneFrame }, ..Default::default() };
        p.onion.prev_count = 3;
        p.onion.color_mode = crate::document::OnionColor::HalfColor;
        p.onion.hide_locked = false;
        p.save_to(&path).unwrap();
        assert_eq!(AnimPrefs::load_from(&path), p);
        // Un archivo anterior (solo cel automático) carga con el papel cebolla por defecto.
        std::fs::write(&path, r#"{"held":"NewBlank","length":"OneFrame"}"#).unwrap();
        let old = AnimPrefs::load_from(&path);
        assert_eq!((old.auto_cel.held, old.onion), (HeldFrame::NewBlank, crate::document::OnionSkin::default()));
        // Valores fuera de rango se acotan.
        std::fs::write(&path, r#"{"onion":{"prev_count":99,"start_opacity":7.0,"step":-1.0}}"#).unwrap();
        let wild = AnimPrefs::load_from(&path).onion;
        assert_eq!((wild.prev_count, wild.start_opacity, wild.step), (5, 1.0, 0.0));
        std::fs::write(&path, "basura").unwrap();
        assert_eq!(AnimPrefs::load_from(&path), AnimPrefs::default());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn preroll_spans_and_len() {
        let mut d = one_frame_doc(64);
        d.set_frame(-3);
        paint(&mut d, 1, 1, [0, 0, 0, 255]); // cel 1 en -3
        d.anim_set_duration(-3, 6).unwrap(); // -3..=2
        let l = &d.layers[d.active];
        assert_eq!(l.spans(MIN_START_FRAME, 24), vec![CelSpan { start: -3, end: 3, cel: 1 }]);
        assert_eq!(l.spans(1, 24), vec![CelSpan { start: 1, end: 3, cel: 1 }]); // inicio subido: se recorta
        assert!(l.spans(3, 24).is_empty());
        assert_eq!(l.cel_count(-3, 24), 1);
        assert_eq!(l.cel_at(-3), Some(1)); // ocultar no borra
        assert_eq!(l.span_at(-2).map(|s| s.len()), Some(6));
        // Tramo abierto que empieza en negativo: `len` satura en vez de desbordar.
        let open = CelSpan { start: -3, end: i32::MAX, cel: 1 };
        assert_eq!(open.len(), i32::MAX);
        assert_eq!(FrameRange::new(-3, 10).count(), 14);
        assert_eq!(FrameRange::new(-999, 0), FrameRange { start: MIN_START_FRAME, end: 0 });
    }

    #[test]
    fn merge_down_keeps_preroll_exposures() {
        let mut d = one_frame_doc(64);
        d.set_frame(-3);
        paint(&mut d, 1, 1, [10, 0, 0, 255]); // capa inferior en -3
        d.add_layer(true);
        d.set_frame(-5);
        paint(&mut d, 2, 2, [0, 20, 0, 255]);
        d.set_frame(0);
        paint(&mut d, 3, 3, [0, 0, 30, 255]);
        d.set_frame(2);
        paint(&mut d, 4, 4, [40, 40, 0, 255]);
        d.merge_down().unwrap();
        let l = &d.layers[d.active];
        let at = |f: i32, x: u32| l.surface(f).map(|s| s.pixel(x, x));
        assert_eq!(at(-5, 2), Some([0, 20, 0, 255]));
        assert_eq!(at(-3, 1), Some([10, 0, 0, 255]));
        assert_eq!(at(0, 3), Some([0, 0, 30, 255]));
        assert_eq!(at(2, 4), Some([40, 40, 0, 255]));
    }

    // ----- Combinar hacia abajo: hojas de exposición ------------------------

    /// Hoja de exposición de prueba: (frame, índice de dibujo o vacío).
    type Sheet<'a> = &'a [(i32, Option<usize>)];

    /// Rellena la capa `idx` con cels propios (tinta opaca o semitransparente en un píxel
    /// distinto por dibujo y en el (0,0) común) y le asigna la hoja `sheet`.
    fn fill_sheet(d: &mut Document, idx: usize, row: u32, alpha: u8, sheet: Sheet) {
        let (w, h) = (d.width, d.height);
        let l = &mut d.layers[idx];
        let count = sheet.iter().filter_map(|(_, c)| *c).max().map_or(0, |m| m + 1);
        let ids: Vec<u32> = (0..count).map(|_| l.create_cel(w, h)).collect();
        for (n, id) in ids.iter().enumerate() {
            let t = l.cels.get_mut(id).unwrap().surf_mut().tile_mut_or_create(0);
            let ink = [(row * 90) as u8, (n * 60 + 30) as u8, 200, alpha];
            for (x, y) in [(0, 0), (n as u32 + 1, row)] {
                let i = ((y * crate::tiles::TILE + x) * 4) as usize;
                t[i..i + 4].copy_from_slice(&ink);
            }
        }
        l.exposure = sheet.iter().map(|(f, c)| (*f, c.map(|n| ids[n]))).collect();
    }

    /// Documento con dos capas animadas (inferior = 1, superior = 2, activa).
    fn two_sheets(lower: Sheet, upper: Sheet, upper_alpha: u8) -> Document {
        let mut d = Document::new(8, 8);
        d.add_layer(true);
        fill_sheet(&mut d, 1, 1, 255, lower);
        fill_sheet(&mut d, 2, 2, upper_alpha, upper);
        d.onion.enabled = false; // solo interesa lo que componen las dos capas
        d.mark_all_dirty();
        d
    }

    /// Frames a comprobar: pre-roll, cada clave y sus vecinos, y muy lejos del rango.
    fn probe_frames(d: &Document) -> Vec<i32> {
        let mut v: Vec<i32> = (-20..=40).collect();
        v.extend([i32::MIN, -100_000, 100_000, i32::MAX - 1, i32::MAX]);
        for l in &d.layers {
            for k in l.exposure.keys() {
                v.extend([k.saturating_sub(1), *k, k.saturating_add(1)]);
            }
        }
        v.sort_unstable();
        v.dedup();
        v
    }

    fn shot(d: &mut Document, frame: i32) -> Vec<u8> {
        d.frame = frame;
        d.mark_all_dirty();
        d.composite_dirty();
        d.composite.clone()
    }

    /// Combina hacia abajo y comprueba que cada frame se compone como antes (±`tol` por el
    /// redondeo al hornear), sin claves en `i32::MAX`; deshacer y rehacer restauran exacto.
    fn check_merge(mut d: Document, tol: u8) -> Document {
        d.active = 2;
        let frames = probe_frames(&d);
        let before: Vec<Vec<u8>> = frames.iter().map(|f| shot(&mut d, *f)).collect();
        let state = |d: &Document| -> Vec<_> {
            d.layers
                .iter()
                .map(|l| {
                    let cels: Vec<(u32, String, Vec<u8>)> =
                        l.cels.iter().map(|(i, c)| (*i, c.name.clone(), c.to_hot().to_rgba())).collect();
                    (l.id, l.exposure.clone(), l.next_cel, cels)
                })
                .collect()
        };
        let original = state(&d);
        d.merge_down().unwrap();
        assert_eq!(d.layers.len(), 2);
        let sheet = &d.layers[1].exposure;
        assert!(!sheet.contains_key(&i32::MAX), "clave en i32::MAX: {sheet:?}");
        assert!(sheet.values().flatten().all(|c| d.layers[1].cels.contains_key(c)));
        let check = |d: &mut Document| {
            for (f, want) in frames.iter().zip(&before) {
                let got = shot(d, *f);
                let diff = got.iter().zip(want).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(diff <= tol, "frame {f}: difiere en {diff}; hoja {:?}", d.layers[1].exposure);
            }
        };
        check(&mut d);
        let merged = state(&d);
        assert!(d.undo());
        assert_eq!(state(&d), original);
        assert!(d.redo());
        assert_eq!(state(&d), merged);
        check(&mut d);
        assert!(d.undo());
        assert_eq!(state(&d), original);
        assert!(d.redo());
        d
    }

    #[test]
    fn merge_down_keeps_later_lower_cels_inside_upper_span() {
        // Inferior vacía donde empieza el tramo superior, con un cel más adelante dentro de él.
        check_merge(two_sheets(&[(5, Some(0)), (6, None)], &[(1, Some(0)), (11, None)], 255), 0);
    }

    #[test]
    fn merge_down_open_upper_span_over_later_lower_cels() {
        let d = check_merge(two_sheets(&[(5, Some(0)), (8, None), (12, Some(1))], &[(1, Some(0))], 255), 0);
        // Un dibujo nuevo para los huecos y uno por cada cel inferior tapado.
        assert_eq!(d.layers[1].cels.len(), 3);
    }

    #[test]
    fn merge_down_shared_lower_cel_gets_only_its_own_upper_pixels() {
        // El cel inferior 0 se ve bajo dos dibujos superiores distintos y también solo.
        let lower: Sheet = &[(1, Some(0)), (4, None), (10, Some(0)), (13, None), (20, Some(0)), (22, None)];
        let upper: Sheet = &[(1, Some(0)), (4, None), (10, Some(1)), (13, None)];
        let d = check_merge(two_sheets(lower, upper, 255), 0);
        assert_eq!(d.layers[1].cel_at(20), Some(1), "el cel sin superior encima no se toca");
        assert_eq!(d.layers[1].cels.len(), 3);
        // Sin ningún tramo "solo", el primero reutiliza el cel original.
        let d = check_merge(two_sheets(&[(1, Some(0))], &[(1, Some(0)), (5, Some(1))], 255), 0);
        assert_eq!(d.layers[1].cel_at(1), Some(1));
        assert_eq!(d.layers[1].cels.len(), 2);
    }

    #[test]
    fn merge_down_reuses_cels_for_repeated_pairs() {
        let lower: Sheet = &[(1, Some(0)), (3, None), (7, Some(0)), (9, None)];
        let upper: Sheet = &[(1, Some(0)), (3, Some(1)), (5, None), (7, Some(0)), (9, Some(1)), (11, None)];
        let d = check_merge(two_sheets(lower, upper, 255), 0);
        assert_eq!(d.layers[1].cels.len(), 2);
    }

    #[test]
    fn merge_down_preroll_and_open_ends() {
        check_merge(two_sheets(&[(-7, Some(0)), (-2, None), (3, Some(1))], &[(-12, Some(0)), (-5, None), (-4, Some(1))], 255), 0);
        check_merge(two_sheets(&[(-3, Some(0))], &[(-9, Some(0)), (30, None)], 255), 0);
        // Una de las dos hojas vacía.
        check_merge(two_sheets(&[], &[(2, Some(0))], 255), 0);
        check_merge(two_sheets(&[(2, Some(0))], &[], 255), 0);
    }

    #[test]
    fn merge_down_exposure_combinations() {
        // Barrido pseudoaleatorio determinista, con tinta superior semitransparente.
        let mut seed = 0x2545_f491_u32;
        let mut next = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        for case in 0..60 {
            let mut sheet = || -> Vec<(i32, Option<usize>)> {
                let mut f = -6 + next(5) as i32;
                (0..1 + next(6))
                    .map(|_| {
                        f += 1 + next(4) as i32;
                        let v = next(4);
                        (f, (v > 0).then(|| v as usize - 1))
                    })
                    .collect()
            };
            let (lo, hi) = (sheet(), sheet());
            check_merge(two_sheets(&lo, &hi, if case % 2 == 0 { 255 } else { 128 }), 1);
        }
    }

    #[test]
    fn merge_down_masks_and_hidden_upper_keep_every_frame() {
        let lower: Sheet = &[(4, Some(0)), (6, None), (8, Some(0))];
        let upper: Sheet = &[(1, Some(0))];
        let mut d = two_sheets(lower, upper, 255);
        for i in [1usize, 2] {
            let mut m = TiledSurface::new(8, 8);
            m.tile_mut_or_create(0)[3] = if i == 1 { 255 } else { 128 }; // (0,0) oculto / a medias
            d.layers[i].mask = Some(m);
            d.layers[i].mask_enabled = true;
        }
        check_merge(d, 1);
        let mut d = two_sheets(lower, upper, 255);
        d.layers[2].visible = false;
        let d = check_merge(d, 0);
        assert_eq!(d.layers[1].cel_at(4), d.layers[1].cel_at(8), "una superior oculta no duplica cels");
    }

    #[test]
    fn merge_down_rejects_static_animated_mixes() {
        for (lo, hi) in [(true, false), (false, true)] {
            let mut d = Document::new(8, 8);
            d.layers[1].animated = lo;
            d.add_layer(hi);
            let steps = d.undo.len();
            assert!(d.merge_down().is_err());
            assert_eq!((d.layers.len(), d.undo.len()), (3, steps));
        }
    }

    #[test]
    fn undo_jumps_to_negative_frame() {
        let mut d = Document::new(64, 64);
        d.anim_new_cel(-3).unwrap();
        d.set_frame(-3);
        paint(&mut d, 1, 1, [1, 2, 3, 255]);
        d.set_frame(5);
        assert!(d.undo());
        assert_eq!(d.frame, -3);
        d.set_frame(5);
        assert!(d.redo());
        assert_eq!(d.frame, -3);
    }

    #[test]
    fn cel_copy_paste_remove_delete() {
        let mut d = one_frame_doc(64);
        paint(&mut d, 1, 1, [9, 9, 9, 255]);
        let l = d.active;
        d.anim_copy(1).unwrap();
        d.anim_paste(5).unwrap();
        let c5 = d.layers[l].cel_at(5).unwrap();
        assert_ne!(c5, 1);
        assert_eq!(d.layers[l].surface(5).unwrap().pixel(1, 1), [9, 9, 9, 255]);
        // Quitar la exposición deja el frame vacío pero el cel sigue en la carpeta.
        d.anim_clear_span(5).unwrap();
        assert_eq!(d.layers[l].cel_at(5), None);
        assert_eq!(d.layers[l].cel_list().len(), 2);
        // Volver a exponerlo y luego eliminar el cel por completo (deshacible).
        d.anim_expose(8, c5).unwrap();
        d.anim_delete_cel(c5).unwrap();
        assert_eq!(d.layers[l].cel_list().len(), 1);
        assert_eq!(d.layers[l].cel_at(8), None);
        d.undo();
        assert_eq!(d.layers[l].cel_at(8), Some(c5));
        assert_eq!(d.layers[l].cel(c5).unwrap().surf().pixel(1, 1), [9, 9, 9, 255]);
    }

    #[test]
    fn onion_uses_neighbor_cels_not_frames() {
        let mut d = one_frame_doc(16);
        paint(&mut d, 1, 1, [0, 0, 0, 255]); // cel A en 1
        d.anim_set_duration(1, 3).unwrap(); // A en 1..=3
        d.set_frame(4);
        paint(&mut d, 2, 2, [0, 0, 0, 255]); // cel B en 4
        d.set_frame(7);
        paint(&mut d, 3, 3, [0, 0, 0, 255]); // cel C en 7
        let l = &d.layers[d.active];
        let (a, b, c) = (l.cel_at(1).unwrap(), l.cel_at(4).unwrap(), l.cel_at(7).unwrap());
        let cels = |f| l.onion_cels(f, 1, 1).iter().map(|o| (o.cel, o.next)).collect::<Vec<_>>();
        // En el frame 4 (cel B): anterior = A, siguiente = C (aunque el frame 5 esté vacío).
        assert_eq!(cels(4), vec![(a, false), (c, true)]);
        // En el frame 2 (A retenido): no hay anterior, siguiente = B.
        assert_eq!(cels(2), vec![(b, true)]);
    }
}
