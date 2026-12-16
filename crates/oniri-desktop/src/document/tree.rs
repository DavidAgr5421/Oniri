//! Árbol de capas: carpetas anidadas, mover / duplicar / borrar subárboles, agrupar y combinar.
//!
//! # Invariante del modelo
//! `Document::layers` va de ABAJO a ARRIBA. Una carpeta (`Layer::folder`) no tiene píxeles; sus
//! descendientes ocupan el rango contiguo de índices INMEDIATAMENTE POR DEBAJO de ella, es decir
//! `subtree_range(i) = inicio..i`. `Layer::parent` guarda el id de la carpeta contenedora
//! (`None` = raíz) y siempre apunta a una carpeta con índice MAYOR. El papel es la capa 0 y vive en
//! la raíz. Todas las operaciones de este módulo conservan el invariante; `normalize_tree` lo
//! restablece al cargar un proyecto.
//!
//! # Deshacer
//! Los cambios estructurales guardan solo `Vec<LayerMeta>` (orden de ids + carpeta padre) antes y
//! después (`HistoryEntry::Tree`). Las capas se mueven por id: los píxeles NUNCA se copian; las
//! capas que no están en el documento (borradas / ocultas por el deshacer) quedan en `spare`.

use super::*;
use std::collections::HashMap;
use std::ops::Range;

/// Posición de una capa en el árbol (id + carpeta padre), para restaurar el orden al deshacer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerMeta {
    pub id: u32,
    pub parent: Option<u32>,
}

/// Primer índice del bloque de la carpeta `idx` (`idx` si no es carpeta o está vacía).
pub(super) fn subtree_start(layers: &[Layer], idx: usize) -> usize {
    let Some(f) = layers.get(idx) else { return idx };
    if !f.folder {
        return idx;
    }
    let mut ids: Vec<u32> = vec![f.id];
    let mut j = idx;
    while j > 0 {
        let c = &layers[j - 1];
        match c.parent {
            Some(p) if ids.contains(&p) => {
                if c.folder {
                    ids.push(c.id);
                }
                j -= 1;
            }
            _ => break,
        }
    }
    j
}

/// Repara el árbol de un documento cargado: padres inexistentes / ciclos → raíz y reordena para
/// que los hijos queden contiguos justo debajo de su carpeta (identidad si ya era válido).
pub(super) fn normalize_tree(layers: &mut Vec<Layer>) {
    let n = layers.len();
    let folder_ids: HashMap<u32, usize> = layers.iter().enumerate().filter(|(_, l)| l.folder).map(|(i, l)| (l.id, i)).collect();
    for l in layers.iter_mut() {
        if let Some(p) = l.parent {
            if p == l.id || !folder_ids.contains_key(&p) {
                l.parent = None;
            }
        }
    }
    let mut children: HashMap<Option<u32>, Vec<usize>> = HashMap::new();
    for (i, l) in layers.iter().enumerate() {
        children.entry(l.parent).or_default().push(i);
    }
    let mut order: Vec<usize> = Vec::with_capacity(n);
    let mut seen = vec![false; n];
    fn emit(i: usize, layers: &[Layer], children: &HashMap<Option<u32>, Vec<usize>>, seen: &mut [bool], order: &mut Vec<usize>) {
        if seen[i] {
            return;
        }
        seen[i] = true;
        if let Some(kids) = children.get(&Some(layers[i].id)) {
            for &k in kids {
                emit(k, layers, children, seen, order);
            }
        }
        order.push(i);
    }
    if let Some(roots) = children.get(&None) {
        for &r in roots {
            emit(r, layers, &children, &mut seen, &mut order);
        }
    }
    // Ciclos (carpetas que se contienen entre sí): se sacan a la raíz.
    for i in 0..n {
        if !seen[i] {
            layers[i].parent = None;
            emit(i, layers, &children, &mut seen, &mut order);
        }
    }
    if order.iter().enumerate().all(|(a, b)| a == *b) {
        return;
    }
    let mut slots: Vec<Option<Layer>> = std::mem::take(layers).into_iter().map(Some).collect();
    *layers = order.into_iter().filter_map(|i| slots[i].take()).collect();
}

impl Document {
    // ----- Consultas ---------------------------------------------------------

    /// Índice de la capa con ese id.
    pub fn index_of(&self, id: u32) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    /// Descendientes de la carpeta `idx` (SIN la propia carpeta): `inicio..idx`. Vacío si no es
    /// carpeta o no tiene hijos.
    pub fn subtree_range(&self, idx: usize) -> Range<usize> {
        if idx >= self.layers.len() {
            return idx..idx;
        }
        subtree_start(&self.layers, idx)..idx
    }

    /// Índice de la carpeta que contiene a `idx`.
    pub fn parent_index(&self, idx: usize) -> Option<usize> {
        self.layers.get(idx)?.parent.and_then(|p| self.index_of(p))
    }

    /// Profundidad de anidación (0 = raíz): para la sangría del panel.
    pub fn depth(&self, idx: usize) -> usize {
        let mut d = 0;
        let mut cur = idx;
        while let Some(p) = self.parent_index(cur) {
            d += 1;
            cur = p;
            if d > self.layers.len() {
                break;
            }
        }
        d
    }

    /// `true` si todos los ancestros de `idx` cumplen `f`.
    fn all_ancestors(&self, idx: usize, mut f: impl FnMut(&Layer) -> bool) -> bool {
        let mut cur = idx;
        for _ in 0..self.layers.len() {
            let Some(p) = self.parent_index(cur) else { return true };
            if !f(&self.layers[p]) {
                return false;
            }
            cur = p;
        }
        true
    }

    /// La capa y todas sus carpetas contenedoras son visibles.
    pub fn is_shown(&self, idx: usize) -> bool {
        self.layers.get(idx).is_some_and(|l| l.visible) && self.all_ancestors(idx, |a| a.visible)
    }

    /// La capa o alguna carpeta contenedora está bloqueada.
    pub fn is_locked(&self, idx: usize) -> bool {
        self.layers.get(idx).is_some_and(|l| l.locked) || !self.all_ancestors(idx, |a| !a.locked)
    }

    /// Alguna carpeta contenedora está plegada (el panel debe ocultar la fila).
    pub fn ancestors_collapsed(&self, idx: usize) -> bool {
        !self.all_ancestors(idx, |a| a.expanded)
    }

    /// Producto de las opacidades de las carpetas contenedoras.
    pub(super) fn ancestors_opacity(&self, idx: usize) -> f32 {
        let mut o = 1.0;
        self.all_ancestors(idx, |a| {
            o *= a.opacity * a.motion_opacity(self.frame);
            true
        });
        o
    }

    /// Hueco para una capa nueva: encima de la activa y en su misma carpeta.
    pub(super) fn new_layer_slot(&self) -> (usize, Option<u32>) {
        ((self.active + 1).min(self.layers.len()), self.layers.get(self.active).and_then(|l| l.parent))
    }

    // ----- Historial ---------------------------------------------------------

    pub(super) fn metas(&self) -> Vec<LayerMeta> {
        self.layers.iter().map(|l| LayerMeta { id: l.id, parent: l.parent }).collect()
    }

    /// Reconstruye `layers` en el orden de `target`, tomando las capas del documento o de `spare`;
    /// las que sobran pasan a `spare`.
    pub(super) fn apply_tree(&mut self, target: &[LayerMeta], spare: &mut Vec<Layer>) {
        let mut pool: HashMap<u32, Layer> = self.layers.drain(..).map(|l| (l.id, l)).collect();
        for l in spare.drain(..) {
            pool.insert(l.id, l);
        }
        let mut out = Vec::with_capacity(target.len());
        for m in target {
            if let Some(mut l) = pool.remove(&m.id) {
                l.parent = m.parent;
                out.push(l);
            }
        }
        let mut rest: Vec<Layer> = pool.into_values().collect();
        rest.sort_by_key(|l| l.id);
        *spare = rest;
        self.layers = out;
    }

    /// Registra un cambio estructural ya aplicado. `spare`: capas que salieron del documento.
    fn push_tree(&mut self, before: Vec<LayerMeta>, active_before: usize, spare: Vec<Layer>) {
        let after = self.metas();
        self.active = self.active.min(self.layers.len().saturating_sub(1));
        if before == after && spare.is_empty() {
            self.mark_all_dirty();
            return;
        }
        let active_after = self.active;
        self.push_history(HistoryEntry::Tree { before, after, active_before, active_after, spare });
        self.mark_all_dirty();
    }

    // ----- Crear / agrupar ---------------------------------------------------

    /// Crea una carpeta vacía encima de la capa activa (o de la carpeta activa), en el mismo
    /// nivel que ella. Devuelve su índice.
    pub fn add_folder(&mut self) -> usize {
        let id = self.alloc_id();
        let n = self.layers.iter().filter(|l| l.folder).count() + 1;
        let mut f = Layer::new_folder(id, format!("Carpeta {n}"));
        let (index, parent) = self.new_layer_slot();
        f.parent = parent;
        self.layers.insert(index, f);
        self.active = index;
        self.push_history(HistoryEntry::LayerAdded { index, layer: None });
        self.mark_all_dirty();
        index
    }

    /// "Crear carpeta e insertar capa" (Ctrl+G): mete la capa activa (o la carpeta activa con
    /// todo su contenido) en una carpeta nueva que ocupa su lugar. La carpeta nueva queda activa.
    pub fn group_active_into_folder(&mut self) {
        let a = self.active;
        if a >= self.layers.len() || self.layers[a].paper.is_some() {
            return;
        }
        let before = self.metas();
        let id = self.alloc_id();
        let n = self.layers.iter().filter(|l| l.folder).count() + 1;
        let mut f = Layer::new_folder(id, format!("Carpeta {n}"));
        f.parent = self.layers[a].parent;
        self.layers[a].parent = Some(id);
        self.layers.insert(a + 1, f);
        self.active = a + 1;
        self.push_tree(before, a, Vec::new());
    }

    /// Disuelve la carpeta `idx`: sus hijos pasan a la carpeta padre de ésta.
    pub fn ungroup_folder(&mut self, idx: usize) {
        if idx >= self.layers.len() || !self.layers[idx].folder {
            return;
        }
        let before = self.metas();
        let ab = self.active;
        let (id, parent) = (self.layers[idx].id, self.layers[idx].parent);
        for l in self.layers.iter_mut() {
            if l.parent == Some(id) {
                l.parent = parent;
            }
        }
        let folder = self.layers.remove(idx);
        self.active = match ab {
            a if a == idx => idx.saturating_sub(1).max(if self.layers.len() > 1 { 1 } else { 0 }),
            a if a > idx => a - 1,
            a => a,
        };
        self.push_tree(before, ab, vec![folder]);
    }

    // ----- Mover -------------------------------------------------------------

    /// ¿Es válido insertar un bloque en el hueco `p` (índice de `layers` ya sin el bloque) como
    /// hijo de `parent`? El hueco debe pertenecer a ese nivel del árbol.
    fn slot_ok(&self, p: usize, parent: Option<u32>) -> bool {
        let ls = &self.layers;
        // Carpeta más interna que contiene el hueco estrictamente (con hijos por debajo del hueco).
        let inner: Option<u32> = (p..ls.len()).find(|&y| ls[y].folder && subtree_start(ls, y) < p).map(|y| ls[y].id);
        if parent == inner {
            return true;
        }
        // Borde inferior de carpetas anidadas que empiezan justo en `p` (o carpetas vacías en `p`).
        let Some(pid) = parent else { return false };
        let Some(mut c) = self.index_of(pid) else { return false };
        for _ in 0..ls.len() {
            if !ls[c].folder || subtree_start(ls, c) != p {
                return false;
            }
            if ls[c].parent == inner {
                return true;
            }
            match self.parent_index(c) {
                Some(n) => c = n,
                None => return false,
            }
        }
        false
    }

    /// Mueve el bloque (capa o carpeta con su subárbol) de `idx` de modo que su base quede en el
    /// hueco `insert_at` (índice contando SIN el bloque) y pase a ser hijo de `parent`.
    fn move_block(&mut self, idx: usize, insert_at: usize, parent: Option<u32>) -> Result<(), &'static str> {
        let n = self.layers.len();
        if idx >= n {
            return Err("La capa no existe");
        }
        if self.layers[idx].paper.is_some() {
            return Err("El papel no se puede mover");
        }
        let s = subtree_start(&self.layers, idx);
        let len = idx + 1 - s;
        if insert_at > n - len {
            return Err("Posición fuera de rango");
        }
        if let Some(pid) = parent {
            let pi = self.index_of(pid).ok_or("La carpeta no existe")?;
            if !self.layers[pi].folder {
                return Err("El destino no es una carpeta");
            }
            if (s..=idx).contains(&pi) {
                return Err("No se puede mover una carpeta dentro de sí misma");
            }
        }
        let before = self.metas();
        let ab = self.active;
        let mut block: Vec<Layer> = self.layers.drain(s..=idx).collect();
        let paper_floor = self.layers.first().is_some_and(|l| l.paper.is_some()) as usize;
        if insert_at < paper_floor || !self.slot_ok(insert_at, parent) {
            self.layers.splice(s..s, block);
            return Err("Posición no válida");
        }
        block.last_mut().unwrap().parent = parent;
        let top = insert_at + len - 1;
        self.layers.splice(insert_at..insert_at, block);
        self.active = top;
        self.push_tree(before, ab, Vec::new());
        Ok(())
    }

    /// Ajusta un hueco expresado en índices ACTUALES al sistema "sin el bloque" `s..=idx`.
    fn shift_slot(p: usize, s: usize, idx: usize) -> usize {
        if p > idx {
            p - (idx + 1 - s)
        } else {
            p
        }
    }

    /// Mueve la capa / carpeta `idx` (con su subárbol) a una posición.
    /// `target_idx` es el índice de la base del bloque en la lista RESULTANTE contando solo las
    /// demás capas (equivale a "insertar antes de la capa `target_idx` de la lista sin el bloque");
    /// `parent` es la carpeta destino (`None` = raíz) y debe corresponder a ese hueco. Rechaza
    /// mover una carpeta a sí misma / sus descendientes y colocar nada bajo el papel.
    /// La capa movida queda activa. Un solo paso de deshacer.
    pub fn move_layer_to(&mut self, idx: usize, target_idx: usize, parent: Option<u32>) -> Result<(), &'static str> {
        self.move_block(idx, target_idx, parent)
    }

    /// Mueve `idx` al interior de la carpeta `folder_idx`, como hija superior (justo bajo ella).
    pub fn move_layer_into(&mut self, idx: usize, folder_idx: usize) -> Result<(), &'static str> {
        if idx >= self.layers.len() || folder_idx >= self.layers.len() {
            return Err("La capa no existe");
        }
        if !self.layers[folder_idx].folder {
            return Err("El destino no es una carpeta");
        }
        let s = subtree_start(&self.layers, idx);
        if (s..=idx).contains(&folder_idx) {
            return Err("No se puede mover una carpeta dentro de sí misma");
        }
        let p = Self::shift_slot(folder_idx, s, idx);
        let id = self.layers[folder_idx].id;
        self.move_block(idx, p, Some(id))
    }

    /// Mueve `idx` justo ENCIMA de `ref_idx` (y a su mismo nivel / carpeta).
    pub fn move_layer_above(&mut self, idx: usize, ref_idx: usize) -> Result<(), &'static str> {
        if idx >= self.layers.len() || ref_idx >= self.layers.len() {
            return Err("La capa no existe");
        }
        let s = subtree_start(&self.layers, idx);
        if (s..=idx).contains(&ref_idx) {
            return Err("Destino dentro del bloque movido");
        }
        let p = Self::shift_slot(ref_idx + 1, s, idx);
        let parent = self.layers[ref_idx].parent;
        self.move_block(idx, p, parent)
    }

    /// Mueve `idx` justo DEBAJO de `ref_idx` (y de todo su contenido si es carpeta), en su nivel.
    pub fn move_layer_below(&mut self, idx: usize, ref_idx: usize) -> Result<(), &'static str> {
        if idx >= self.layers.len() || ref_idx >= self.layers.len() {
            return Err("La capa no existe");
        }
        let s = subtree_start(&self.layers, idx);
        if (s..=idx).contains(&ref_idx) {
            return Err("Destino dentro del bloque movido");
        }
        let p = Self::shift_slot(subtree_start(&self.layers, ref_idx), s, idx);
        let parent = self.layers[ref_idx].parent;
        self.move_block(idx, p, parent)
    }

    /// Saca `idx` de su carpeta: queda justo encima de ella, en el nivel superior.
    pub fn move_out_of_folder(&mut self, idx: usize) -> Result<(), &'static str> {
        let p = self.parent_index(idx).ok_or("Ya está en el nivel superior")?;
        self.move_layer_above(idx, p)
    }

    /// Mueve la capa activa (`+1` arriba, `-1` abajo) intercambiándola con el HERMANO adyacente
    /// (un subárbol entero si es carpeta). No entra ni sale de carpetas: para eso están
    /// `move_layer_into` / `move_out_of_folder`. El papel queda siempre al fondo.
    pub fn move_active(&mut self, dir: i32) {
        for _ in 0..dir.unsigned_abs() {
            let i = self.active;
            if i >= self.layers.len() || self.layers[i].paper.is_some() {
                return;
            }
            let parent = self.layers[i].parent;
            let r = if dir > 0 {
                let mut sib = None;
                for j in i + 1..self.layers.len() {
                    if Some(self.layers[j].id) == parent {
                        break;
                    }
                    if self.layers[j].parent == parent {
                        sib = Some(j);
                        break;
                    }
                }
                match sib {
                    Some(j) => self.move_layer_above(i, j),
                    None => return,
                }
            } else {
                let s = subtree_start(&self.layers, i);
                if s == 0 {
                    return;
                }
                let j = s - 1;
                if self.layers[j].parent != parent || self.layers[j].paper.is_some() {
                    return;
                }
                self.move_layer_below(i, j)
            };
            if r.is_err() {
                return;
            }
        }
    }

    /// Mueve la capa / carpeta activa al frente (`top`) o al fondo de su nivel, siempre encima
    /// del papel.
    pub fn move_active_to(&mut self, top: bool) {
        let i = self.active;
        if i >= self.layers.len() || self.layers[i].paper.is_some() {
            return;
        }
        let s = subtree_start(&self.layers, i);
        let len = i + 1 - s;
        let parent = self.layers[i].parent;
        let pi = self.parent_index(i);
        let p = match (top, pi) {
            (true, None) => self.layers.len() - len,
            (true, Some(pi)) => Self::shift_slot(pi, s, i),
            (false, None) => self.layers.first().is_some_and(|l| l.paper.is_some()) as usize,
            (false, Some(pi)) => Self::shift_slot(subtree_start(&self.layers, pi), s, i),
        };
        let _ = self.move_block(i, p, parent);
    }

    // ----- Duplicar / borrar -------------------------------------------------

    /// Duplica la capa activa; una carpeta se duplica con todo su subárbol (ids nuevos).
    pub fn duplicate_layer(&mut self) {
        let idx = self.active;
        if idx >= self.layers.len() || self.layers[idx].paper.is_some() {
            return;
        }
        let before = self.metas();
        let s = subtree_start(&self.layers, idx);
        let mut copies: Vec<Layer> = self.layers[s..=idx].to_vec();
        let mut map: HashMap<u32, u32> = HashMap::new();
        for c in copies.iter() {
            let nid = self.alloc_id();
            map.insert(c.id, nid);
        }
        for c in copies.iter_mut() {
            c.id = map[&c.id];
            c.onion = false; // la marca de papel cebolla no se hereda en las copias
            if let Some(np) = c.parent.and_then(|p| map.get(&p)) {
                c.parent = Some(*np);
            }
        }
        let n = copies.len();
        if let Some(top) = copies.last_mut() {
            top.name = format!("{} copia", top.name);
        }
        self.layers.splice(idx + 1..idx + 1, copies);
        self.active = idx + n;
        self.push_tree(before, idx, Vec::new());
    }

    /// Borra la capa activa; una carpeta se borra con todo su contenido. Siempre queda al menos
    /// una capa raster.
    pub fn delete_layer(&mut self) {
        let idx = self.active;
        if idx >= self.layers.len() || self.layers[idx].paper.is_some() {
            return;
        }
        let s = subtree_start(&self.layers, idx);
        let remaining_raster = self.layers.iter().enumerate().filter(|(i, l)| !(s..=idx).contains(i) && l.paper.is_none() && !l.folder).count();
        if remaining_raster == 0 {
            return;
        }
        let before = self.metas();
        let block: Vec<Layer> = self.layers.drain(s..=idx).collect();
        let deleted_ids: Vec<u32> = block.iter().map(|l| l.id).collect();
        for l in &mut self.layers {
            if l.motion_parent.is_some_and(|p| deleted_ids.contains(&p)) {
                l.motion_parent = None;
            }
        }
        let new_len = self.layers.len();
        let cand = s.saturating_sub(1);
        self.active = if cand == 0 && new_len > 1 { 1 } else { cand.min(new_len.saturating_sub(1)) };
        self.push_tree(before, idx, block);
    }

    // ----- Combinar ----------------------------------------------------------

    /// Capas que entran en una combinación: visibles (con sus carpetas), no borrador y, solo si
    /// `include_paper`, el papel.
    fn merge_flags(&self, include_paper: bool) -> Vec<bool> {
        let n = self.layers.len();
        let idmap: HashMap<u32, usize> = self.layers.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
        let mut flags = vec![false; n];
        for i in (0..n).rev() {
            let l = &self.layers[i];
            let own = l.visible && !l.draft && (l.paper.is_none() || include_paper);
            let par = l.parent.is_none_or(|p| idmap.get(&p).is_none_or(|&pi| flags[pi]));
            flags[i] = own && par;
        }
        flags
    }

    /// Combina la carpeta `idx` en UNA capa raster estática (en su lugar). Se compone el frame
    /// actual (si hay capas animadas dentro, solo se conserva este frame); los hijos se componen
    /// como grupo aislado, se hornea la máscara de la carpeta y la capa resultante hereda su
    /// nombre, opacidad, modo (`Pasar a través` → `Normal`), visibilidad y recorte.
    pub fn merge_folder(&mut self, idx: usize) -> Result<(), &'static str> {
        let f = self.layers.get(idx).ok_or("La capa no existe")?;
        if !f.folder {
            return Err("La capa no es una carpeta");
        }
        if self.is_locked(idx) {
            return Err("La carpeta está bloqueada");
        }
        let s = subtree_start(&self.layers, idx);
        if self.layers[s..=idx].iter().any(|l| !l.motion.is_empty()) {
            return Err(motion::MERGE_REFUSED);
        }
        let plan = build_scope(&self.layers, Some(f.id), s, idx, None);
        let (w, h) = (self.width, self.height);
        let buf = self.render_plan(&plan);
        let mut surf = TiledSurface::from_rgba(w, h, &buf, w, h);
        if let Some(m) = f.mask.as_ref().filter(|_| f.mask_enabled) {
            mask::bake_mask_surface(&mut surf, m);
        }
        let mut nl = Layer::new(self.next_id, f.name.clone(), false);
        nl.opacity = f.opacity;
        nl.blend = f.blend.raster_mode();
        nl.visible = f.visible;
        nl.clip_below = f.clip_below;
        nl.draft = f.draft;
        nl.color_tag = f.color_tag;
        nl.parent = f.parent;
        nl.static_surf = Some(surf);
        self.next_id += 1;
        let before = self.metas();
        let ab = self.active;
        let block: Vec<Layer> = self.layers.drain(s..=idx).collect();
        self.layers.insert(s, nl);
        self.active = s;
        self.push_tree(before, ab, block);
        Ok(())
    }

    /// Núcleo de "combinar visibles" y "acoplar": compone lo visible del frame actual en una capa
    /// raster nueva. Si `keep_original` las capas se conservan; si no, se eliminan (las ocultas /
    /// borradores quedan, reubicadas fuera de las carpetas eliminadas). `at_bottom`: la capa
    /// resultante se coloca justo sobre el papel (si no, en lo alto de la raíz).
    fn merge_shown(&mut self, include_paper: bool, keep_original: bool, at_bottom: bool, name: &str) -> Result<(), &'static str> {
        let flags = self.merge_flags(include_paper);
        if !self.layers.iter().enumerate().any(|(i, l)| flags[i] && l.paper.is_none() && !l.folder) {
            return Err("No hay capas visibles que combinar");
        }
        // Si las originales se eliminan, sus claves se perderían; conservándolas, la capa nueva
        // hornea solo lo que se ve en el frame actual.
        if !keep_original && self.layers.iter().enumerate().any(|(i, l)| flags[i] && l.paper.is_none() && !l.motion.is_empty()) {
            return Err(motion::MERGE_REFUSED);
        }
        let (w, h) = (self.width, self.height);
        let plan = build_plan(&self.layers, Some(&flags));
        let buf = self.render_plan(&plan);
        let mut nl = Layer::new(self.next_id, name, false);
        self.next_id += 1;
        nl.static_surf = Some(TiledSurface::from_rgba(w, h, &buf, w, h));
        let nid = nl.id;
        let before = self.metas();
        let ab = self.active;
        let mut spare = Vec::new();
        if keep_original {
            self.layers.push(nl);
        } else {
            let removed: HashMap<u32, Option<u32>> = self
                .layers
                .iter()
                .enumerate()
                .filter(|(i, l)| flags[*i] && l.paper.is_none())
                .map(|(_, l)| (l.id, l.parent))
                .collect();
            let old = std::mem::take(&mut self.layers);
            let mut kept = Vec::new();
            for l in old {
                if removed.contains_key(&l.id) {
                    spare.push(l);
                } else {
                    let mut l = l;
                    // Padre = ancestro más cercano que se conserva.
                    let mut p = l.parent;
                    while let Some(pid) = p {
                        match removed.get(&pid) {
                            Some(pp) => p = *pp,
                            None => break,
                        }
                    }
                    l.parent = p;
                    kept.push(l);
                }
            }
            let at = if at_bottom { 1.min(kept.len()) } else { kept.len() };
            kept.insert(at, nl);
            self.layers = kept;
        }
        self.active = self.index_of(nid).unwrap_or(0);
        self.push_tree(before, ab, spare);
        Ok(())
    }

    /// "Combinar capas visibles": todas las capas visibles (no borrador, sin papel) del frame
    /// actual se funden en UNA capa raster. `keep_original = true` ("Combinar visibles en una
    /// capa nueva") conserva las originales. Un solo paso de deshacer.
    pub fn merge_visible(&mut self, keep_original: bool) -> Result<(), &'static str> {
        self.merge_shown(false, keep_original, false, "Capa combinada")
    }

    /// "Acoplar" / "Combinar todo": lo visible, papel incluido, en una única capa raster estática
    /// (opaca si el papel es visible y opaco), situada sobre el papel. El papel se conserva como
    /// capa 0 (el resultado ya lo lleva horneado, así que el aspecto no cambia). Las capas ocultas
    /// y los borradores se conservan encima.
    pub fn flatten(&mut self) -> Result<(), &'static str> {
        self.merge_shown(true, false, true, "Imagen acoplada")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(d: &mut Document, r: Rect, c: [u8; 4]) {
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut(r, true, &mut |b, st, ox, oy, a| {
            for yy in a[1]..a[3] {
                for xx in a[0]..a[2] {
                    let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                    b[i..i + 4].copy_from_slice(&c);
                }
            }
        });
        d.after_stamp(r);
        d.end_stroke();
    }

    fn px(d: &mut Document, x: u32, y: u32) -> [u8; 4] {
        d.composite_dirty();
        let i = ((y * d.width + x) * 4) as usize;
        d.composite[i..i + 4].try_into().unwrap()
    }

    fn ids(d: &Document) -> Vec<(u32, Option<u32>)> {
        d.layers.iter().map(|l| (l.id, l.parent)).collect()
    }

    fn names(d: &Document) -> Vec<String> {
        d.layers.iter().map(|l| l.name.clone()).collect()
    }

    /// Papel + A, B, C (capas raster nombradas) en la raíz, C activa.
    fn doc3() -> Document {
        let mut d = Document::new(8, 8);
        d.layers[1].name = "A".into();
        d.add_layer(false);
        d.layers[2].name = "B".into();
        d.add_layer(false);
        d.layers[3].name = "C".into();
        d
    }

    fn invariant_ok(d: &Document) {
        for (i, l) in d.layers.iter().enumerate() {
            if let Some(p) = l.parent {
                let pi = d.index_of(p).expect("padre existe");
                assert!(pi > i && d.layers[pi].folder, "padre {pi} de {i}");
                assert!(d.subtree_range(pi).contains(&i), "{i} dentro del rango de {pi}");
            }
        }
        assert!(d.layers[0].paper.is_some());
    }

    #[test]
    fn group_ungroup_undo_redo_restore_order() {
        let mut d = doc3();
        let orig = ids(&d);
        d.active = 2; // B
        d.group_active_into_folder();
        assert_eq!(names(&d), ["Papel", "A", "B", "Carpeta 1", "C"]);
        assert_eq!(d.layers[2].parent, Some(d.layers[3].id));
        assert_eq!(d.layers[d.active].name, "Carpeta 1");
        invariant_ok(&d);
        let grouped = ids(&d);
        let fidx = d.active;
        d.ungroup_folder(fidx);
        assert_eq!(ids(&d), orig);
        d.undo();
        assert_eq!(ids(&d), grouped);
        assert!(d.layers[3].folder);
        d.undo();
        assert_eq!(ids(&d), orig);
        d.redo();
        assert_eq!(ids(&d), grouped);
        d.redo();
        assert_eq!(ids(&d), orig);
    }

    #[test]
    fn add_folder_and_move_into_and_out() {
        let mut d = doc3();
        d.active = 1; // A
        let f = d.add_folder();
        assert_eq!(f, 2);
        assert_eq!(names(&d), ["Papel", "A", "Carpeta 1", "B", "C"]);
        d.move_layer_into(3, f).unwrap(); // B dentro
        // B queda justo debajo de la carpeta y es su hija.
        assert_eq!(names(&d), ["Papel", "A", "B", "Carpeta 1", "C"]);
        assert_eq!(d.layers[2].parent, Some(d.layers[3].id));
        invariant_ok(&d);
        assert_eq!(d.subtree_range(3), 2..3);
        assert_eq!(d.depth(2), 1);
        // C dentro también (encima de B).
        d.move_layer_into(4, 3).unwrap();
        assert_eq!(names(&d), ["Papel", "A", "B", "C", "Carpeta 1"]);
        invariant_ok(&d);
        // Sacar C de la carpeta.
        d.move_out_of_folder(3).unwrap();
        assert_eq!(names(&d), ["Papel", "A", "B", "Carpeta 1", "C"]);
        assert_eq!(d.layers[4].parent, None);
        invariant_ok(&d);
        d.undo();
        assert_eq!(names(&d), ["Papel", "A", "B", "C", "Carpeta 1"]);
        invariant_ok(&d);
    }

    #[test]
    fn cannot_move_folder_into_itself_or_under_paper() {
        let mut d = doc3();
        d.active = 2;
        d.group_active_into_folder(); // Papel A B Carpeta C
        let f = 3;
        assert!(d.move_layer_into(f, f).is_err());
        // Carpeta dentro de su propio hijo.
        assert!(d.move_layer_into(f, 2).is_err());
        assert!(d.move_layer_to(2, 0, None).is_err()); // por debajo del papel
        assert!(d.move_layer_to(0, 2, None).is_err()); // el papel no se mueve
        invariant_ok(&d);
        // Hueco que no corresponde al padre indicado.
        assert!(d.move_layer_to(1, 3, Some(d.layers[f].id)).is_err());
        // En cambio, el borde inferior de la carpeta sí es un hueco válido para sus hijos.
        assert!(d.move_layer_to(1, 1, Some(d.layers[f].id)).is_ok());
        invariant_ok(&d);
        d.undo();
        assert_eq!(names(&d), ["Papel", "A", "B", "Carpeta 1", "C"]);
    }

    #[test]
    fn move_active_swaps_sibling_subtrees() {
        let mut d = doc3();
        d.active = 2; // B
        d.group_active_into_folder(); // Papel A [B] F C
        d.active = 1; // A sube: salta la carpeta entera
        d.move_active(1);
        assert_eq!(names(&d), ["Papel", "B", "Carpeta 1", "A", "C"]);
        invariant_ok(&d);
        assert_eq!(d.active, 3);
        d.move_active(-1);
        assert_eq!(names(&d), ["Papel", "A", "B", "Carpeta 1", "C"]);
        // Dentro de la carpeta no hay hermanos: no se sale.
        d.active = 2;
        d.move_active(1);
        assert_eq!(names(&d), ["Papel", "A", "B", "Carpeta 1", "C"]);
        // Mover la carpeta entera arriba.
        d.active = 3;
        d.move_active(1);
        assert_eq!(names(&d), ["Papel", "A", "C", "B", "Carpeta 1"]);
        invariant_ok(&d);
        // Nunca por debajo del papel.
        d.active = 1;
        d.move_active(-1);
        assert_eq!(d.layers[0].name, "Papel");
        d.undo();
        d.undo();
        d.undo();
        invariant_ok(&d);
    }

    #[test]
    fn move_to_top_and_bottom_respect_parent() {
        let mut d = doc3();
        d.active = 1;
        d.move_active_to(true);
        assert_eq!(names(&d), ["Papel", "B", "C", "A"]);
        d.move_active_to(false);
        assert_eq!(names(&d), ["Papel", "A", "B", "C"]);
        d.active = 2;
        d.group_active_into_folder();
        d.active = 3; // C? names: Papel A B Carpeta C -> índice 3 es la carpeta
        d.move_active_to(true);
        assert_eq!(names(&d), ["Papel", "A", "C", "B", "Carpeta 1"]);
        invariant_ok(&d);
    }

    #[test]
    fn delete_folder_deletes_subtree_and_undo() {
        let mut d = doc3();
        d.active = 2;
        d.group_active_into_folder(); // Papel A B F C
        d.move_layer_into(1, 3).unwrap(); // A dentro, encima de B → Papel B A F C
        assert_eq!(names(&d), ["Papel", "B", "A", "Carpeta 1", "C"]);
        invariant_ok(&d);
        d.active = 1;
        fill(&mut d, [0, 0, 2, 2], [9, 9, 9, 255]);
        let before = ids(&d);
        d.active = 3; // la carpeta
        d.delete_layer();
        assert_eq!(names(&d), ["Papel", "C"]);
        assert_eq!(d.active, 1);
        d.undo();
        assert_eq!(ids(&d), before);
        invariant_ok(&d);
        // Los píxeles no se copiaron: siguen ahí.
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(0, 0), [9, 9, 9, 255]);
        d.redo();
        assert_eq!(names(&d), ["Papel", "C"]);
        d.undo();
        assert_eq!(ids(&d), before);
    }

    #[test]
    fn delete_keeps_one_raster_layer() {
        let mut d = Document::new(8, 8);
        d.delete_layer(); // única capa raster: se conserva
        assert_eq!(d.layers.len(), 2);
        d.group_active_into_folder();
        d.active = 2; // la carpeta: borrarla dejaría sin capas raster
        d.delete_layer();
        assert_eq!(d.layers.len(), 3);
    }

    #[test]
    fn duplicate_folder_copies_subtree_with_new_ids() {
        let mut d = doc3();
        d.active = 2;
        d.group_active_into_folder(); // Papel A B F C
        d.active = 3;
        d.duplicate_layer();
        assert_eq!(names(&d), ["Papel", "A", "B", "Carpeta 1", "B", "Carpeta 1 copia", "C"]);
        invariant_ok(&d);
        // Hijo duplicado apunta a la carpeta duplicada, no a la original.
        assert_eq!(d.layers[4].parent, Some(d.layers[5].id));
        assert_eq!(d.layers[2].parent, Some(d.layers[3].id));
        let mut all: Vec<u32> = d.layers.iter().map(|l| l.id).collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), d.layers.len());
        d.undo();
        assert_eq!(d.layers.len(), 5);
        d.redo();
        assert_eq!(d.layers.len(), 7);
        invariant_ok(&d);
    }

    #[test]
    fn new_layer_goes_into_active_folder_level() {
        let mut d = doc3();
        d.active = 2;
        d.group_active_into_folder(); // Papel A B F C
        d.active = 2; // B dentro de F
        d.add_layer(false);
        assert_eq!(d.layers[3].parent, Some(d.layers[4].id));
        assert!(d.layers[4].folder);
        invariant_ok(&d);
        assert_eq!(d.depth(3), 1);
        assert!(d.is_shown(3));
        d.layers[4].visible = false;
        assert!(!d.is_shown(3));
        d.layers[4].expanded = false;
        assert!(d.ancestors_collapsed(3));
        assert!(!d.ancestors_collapsed(4));
    }

    #[test]
    fn cannot_paint_folder() {
        let mut d = doc3();
        d.add_folder();
        assert_eq!(d.begin_stroke(), Err("Selecciona una capa dentro de la carpeta"));
        assert!(d.layers[d.active].static_surf.is_none() && !d.layers[d.active].animated);
        // Capa dentro de carpeta oculta: no se pinta.
        d.active = 1;
        d.group_active_into_folder();
        let f = d.active;
        d.layers[f].visible = false;
        d.active = 1;
        assert_eq!(d.begin_stroke(), Err("La capa está oculta"));
        d.layers[f].visible = true;
        d.layers[f].locked = true;
        assert_eq!(d.begin_stroke(), Err("La capa está bloqueada"));
    }

    #[test]
    fn normalize_repairs_broken_order() {
        let mut d = doc3();
        d.active = 2;
        d.group_active_into_folder(); // Papel A B F C
        let mut layers = d.layers.clone();
        layers.swap(1, 2); // B (hija) antes que A: sigue siendo válido
        layers.swap(2, 4); // hijo B lejos de su carpeta
        layers[0].parent = Some(9999); // padre inexistente
        normalize_tree(&mut layers);
        let mut tmp = Document::new(8, 8);
        tmp.layers = layers;
        invariant_ok(&tmp);
        assert_eq!(tmp.layers.len(), 5);
    }

    // ----- Compositor --------------------------------------------------------

    fn scene(folder: Option<(BlendMode, f32)>) -> Document {
        let mut d = Document::new(8, 8);
        fill(&mut d, [0, 0, 4, 8], [255, 0, 0, 255]);
        d.add_layer(false);
        fill(&mut d, [2, 0, 6, 8], [0, 0, 255, 128]);
        if let Some((blend, op)) = folder {
            d.group_active_into_folder();
            let f = d.active;
            d.layers[f].blend = blend;
            d.layers[f].opacity = op;
        }
        d.composite_dirty();
        d
    }

    fn close(a: &[u8], b: &[u8]) {
        assert_eq!(a.len(), b.len());
        for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
            assert!((*x as i32 - *y as i32).abs() <= 1, "byte {i}: {x} vs {y}");
        }
    }

    #[test]
    fn folder_normal_and_passthrough_equal_flat() {
        let flat = scene(None);
        let normal = scene(Some((BlendMode::Normal, 1.0)));
        let pass = scene(Some((BlendMode::PassThrough, 1.0)));
        close(&flat.composite, &normal.composite);
        close(&flat.composite, &pass.composite);
    }

    #[test]
    fn passthrough_opacity_multiplies_children() {
        let mut flat = Document::new(8, 8);
        fill(&mut flat, [0, 0, 4, 8], [255, 0, 0, 255]);
        flat.add_layer(false);
        fill(&mut flat, [2, 0, 6, 8], [0, 0, 255, 255]);
        flat.layers[2].opacity = 0.5;
        let mut g = Document::new(8, 8);
        fill(&mut g, [0, 0, 4, 8], [255, 0, 0, 255]);
        g.add_layer(false);
        fill(&mut g, [2, 0, 6, 8], [0, 0, 255, 255]);
        g.group_active_into_folder();
        let f = g.active;
        g.layers[f].opacity = 0.5;
        assert_eq!(g.layers[f].blend, BlendMode::PassThrough);
        flat.composite_dirty();
        g.composite_dirty();
        close(&flat.composite, &g.composite);
        assert_eq!(px(&mut g, 3, 0), [128, 0, 128, 255]);
    }

    #[test]
    fn passthrough_blends_with_below_but_normal_is_isolated() {
        let make = |blend: BlendMode| {
            let mut d = Document::new(8, 8);
            fill(&mut d, [0, 0, 8, 8], [255, 0, 0, 255]);
            d.add_layer(false);
            fill(&mut d, [0, 0, 8, 8], [0, 255, 0, 255]);
            d.layers[d.active].blend = BlendMode::Multiply;
            d.group_active_into_folder();
            let f = d.active;
            d.layers[f].blend = blend;
            d
        };
        let mut pass = make(BlendMode::PassThrough);
        let mut iso = make(BlendMode::Normal);
        assert_eq!(px(&mut pass, 1, 1), [0, 0, 0, 255]); // rojo × verde
        assert_eq!(px(&mut iso, 1, 1), [0, 255, 0, 255]); // multiplicar contra transparente = normal
    }

    #[test]
    fn hidden_folder_hides_subtree() {
        let mut d = scene(Some((BlendMode::PassThrough, 1.0)));
        assert_eq!(px(&mut d, 5, 0)[2], 255);
        let f = d.active;
        d.layers[f].visible = false;
        d.mark_all_dirty();
        assert_eq!(px(&mut d, 5, 0), [255, 255, 255, 255]);
        d.layers[f].visible = true;
        d.layers[f].blend = BlendMode::Normal;
        d.layers[f].visible = false;
        d.mark_all_dirty();
        assert_eq!(px(&mut d, 5, 0), [255, 255, 255, 255]);
    }

    #[test]
    fn clipping_inside_folder_stays_inside() {
        for blend in [BlendMode::PassThrough, BlendMode::Normal] {
            let mut d = Document::new(8, 8);
            // Capa raíz roja a todo el ancho: fuera de la carpeta.
            fill(&mut d, [0, 0, 8, 8], [255, 0, 0, 255]);
            d.add_layer(false);
            fill(&mut d, [0, 0, 1, 1], [0, 255, 0, 255]); // base dentro de la carpeta
            d.group_active_into_folder(); // Papel R base F
            let f = d.active;
            d.layers[f].blend = blend;
            d.active = 2;
            d.add_layer(false); // nace dentro de la carpeta, encima de la base
            assert_eq!(d.layers[d.active].parent, Some(d.layers[f + 1].id));
            d.layers[d.active].clip_below = true;
            fill(&mut d, [0, 0, 4, 1], [0, 0, 255, 255]); // recortada a la base
            invariant_ok(&d);
            assert_eq!(px(&mut d, 0, 0), [0, 0, 255, 255], "recortada sobre su base");
            assert_eq!(px(&mut d, 1, 0), [255, 0, 0, 255], "fuera de la base no pinta; se ve la capa roja");

            // Una capa recortada sola en la carpeta no se recorta a lo que hay fuera de ella.
            let mut d = Document::new(8, 8);
            fill(&mut d, [0, 0, 8, 8], [255, 0, 0, 255]);
            d.add_layer(false);
            d.layers[d.active].clip_below = true;
            fill(&mut d, [0, 0, 4, 1], [0, 0, 255, 255]);
            assert_eq!(px(&mut d, 0, 0), [0, 0, 255, 255]); // en la raíz sí recorta a la roja
            d.group_active_into_folder();
            let f = d.active;
            d.layers[f].blend = blend;
            assert_eq!(px(&mut d, 0, 0), [255, 0, 0, 255], "{blend:?}");
        }
    }

    #[test]
    fn clipping_to_folder_alpha_from_above() {
        let mut d = Document::new(8, 8);
        fill(&mut d, [0, 0, 1, 8], [255, 0, 0, 255]);
        d.group_active_into_folder();
        d.add_layer(false); // encima de la carpeta, en la raíz
        d.layers[d.active].clip_below = true;
        fill(&mut d, [0, 0, 3, 8], [0, 0, 255, 255]);
        assert_eq!(px(&mut d, 0, 0), [0, 0, 255, 255]);
        assert_eq!(px(&mut d, 1, 0), [255, 255, 255, 255]);
    }

    #[test]
    fn nested_folders_compose() {
        let mut d = Document::new(8, 8);
        fill(&mut d, [0, 0, 8, 8], [255, 0, 0, 255]);
        d.group_active_into_folder();
        d.group_active_into_folder(); // carpeta dentro de carpeta
        invariant_ok(&d);
        assert_eq!(d.depth(1), 2);
        let outer = d.active;
        d.layers[outer].opacity = 0.5;
        assert_eq!(px(&mut d, 1, 1), [255, 128, 128, 255]);
        d.undo();
        d.undo();
        assert_eq!(d.layers.len(), 2);
    }

    // ----- Combinar ----------------------------------------------------------

    #[test]
    fn merge_visible_replaces_and_keeps_original() {
        let mut d = scene(None);
        let flat = d.composite.clone();
        d.merge_visible(true).unwrap();
        assert_eq!(d.layers.len(), 4);
        assert_eq!(d.layers[3].name, "Capa combinada");
        d.undo();
        assert_eq!(d.layers.len(), 3);
        d.merge_visible(false).unwrap();
        assert_eq!(d.layers.len(), 2);
        d.mark_all_dirty();
        d.composite_dirty();
        close(&flat, &d.composite);
        d.undo();
        assert_eq!(d.layers.len(), 3);
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(0, 0), [255, 0, 0, 255]);
        d.redo();
        assert_eq!(d.layers.len(), 2);
    }

    #[test]
    fn merge_visible_leaves_hidden_layers_and_reparents() {
        let mut d = doc3(); // Papel A B C
        fill(&mut d, [0, 0, 2, 2], [0, 255, 0, 255]); // C
        d.active = 2;
        fill(&mut d, [4, 4, 6, 6], [0, 0, 255, 255]); // B
        d.layers[2].visible = false;
        d.group_active_into_folder(); // B oculta dentro de F
        d.active = 3;
        d.merge_visible(false).unwrap();
        // Quedan: papel, B (oculta, ahora en la raíz) y la capa combinada arriba.
        assert_eq!(names(&d), ["Papel", "B", "Capa combinada"]);
        invariant_ok(&d);
        assert_eq!(d.layers[1].parent, None);
        d.undo();
        assert_eq!(names(&d), ["Papel", "A", "B", "Carpeta 1", "C"]);
        assert_eq!(d.layers[2].parent, Some(d.layers[3].id));
    }

    #[test]
    fn flatten_makes_single_opaque_layer_over_paper() {
        let mut d = scene(Some((BlendMode::PassThrough, 0.7)));
        let before = d.composite.clone();
        d.flatten().unwrap();
        assert_eq!(names(&d), ["Papel", "Imagen acoplada"]);
        d.mark_all_dirty();
        d.composite_dirty();
        close(&before, &d.composite);
        let flat = &d.layers[1];
        assert!(!flat.animated && !flat.folder);
        assert!(flat.surface(1).unwrap().pixel(7, 7)[3] == 255);
        d.undo();
        assert_eq!(d.layers.len(), 4);
        invariant_ok(&d);
        d.composite_dirty();
        d.mark_all_dirty();
        d.composite_dirty();
        close(&before, &d.composite);
    }

    #[test]
    fn merge_folder_flattens_group() {
        let mut d = scene(Some((BlendMode::Normal, 0.8)));
        let before = d.composite.clone();
        let f = d.active;
        d.merge_folder(f).unwrap();
        assert_eq!(names(&d), ["Papel", "Capa 1", "Carpeta 1"]);
        assert!(!d.layers[2].folder);
        assert_eq!(d.layers[2].opacity, 0.8);
        d.mark_all_dirty();
        d.composite_dirty();
        close(&before, &d.composite);
        d.undo();
        assert!(d.layers[3].folder);
        assert_eq!(d.layers.len(), 4);
        assert!(d.merge_folder(1).is_err());
    }

    #[test]
    fn merge_down_rejects_folders_and_other_parents() {
        let mut d = doc3();
        d.active = 2;
        d.group_active_into_folder(); // Papel A B F C
        d.active = 3; // F
        assert!(d.merge_down().is_err());
        d.active = 4; // C: debajo hay una carpeta
        assert!(d.merge_down().is_err());
        d.active = 2; // B dentro de F: debajo está A en otra carpeta
        assert!(d.merge_down().is_err());
    }

    #[test]
    fn folder_composite_timing() {
        let mut d = Document::new(1920, 1080);
        for k in 0..6u32 {
            fill(&mut d, [100 * k, 80 * k, 1500 + 50 * k, 900], [40 * k as u8, 100, 200 - 20 * k as u8, 200]);
            d.layers[d.active].opacity = 0.8;
            d.add_layer(false);
        }
        d.composite_dirty();
        let time = |d: &mut Document| {
            let t = std::time::Instant::now();
            for _ in 0..40 {
                d.mark_all_dirty();
                d.composite_dirty();
            }
            t.elapsed().as_secs_f32() * 1000.0 / 40.0
        };
        let flat = time(&mut d);
        // Mismas capas, tres dentro de una carpeta "pasar a través" y tres en una aislada.
        d.active = 3;
        d.group_active_into_folder();
        let f1 = d.active;
        d.move_layer_into(1, f1).unwrap();
        d.move_layer_into(1, f1).unwrap();
        let pass = time(&mut d);
        d.layers[f1].blend = BlendMode::Normal;
        let iso = time(&mut d);
        println!("composite 1920x1080: plano {flat:.2} ms, con carpeta pasar-a-través {pass:.2} ms, aislada {iso:.2} ms");
    }
}
