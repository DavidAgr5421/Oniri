//! Disposición de la interfaz: qué paneles hay, dónde están acoplados y cómo se agrupan.
//! Modelo puro (sin pintar nada) para poder probarlo: `ui/dock_area.rs` lo dibuja y le aplica los
//! arrastres; `profiles.rs` guarda varias disposiciones con nombre (espacios de trabajo).
//!
//! Estructura, al estilo de Clip Studio / Adobe:
//! - `left` / `right`: columnas acopladas a cada lado (el índice 0 es la pegada al borde);
//! - cada columna apila grupos; cada grupo muestra sus paneles como pestañas;
//! - `bottom`: franja inferior con grupos uno al lado del otro;
//! - `floating`: grupos sueltos sobre la ventana.

pub mod profiles;

use serde::{Deserialize, Serialize};

pub const COLUMN_MIN_W: f32 = 160.0;
pub const COLUMN_MAX_W: f32 = 600.0;
pub const BOTTOM_MIN_H: f32 = 90.0;
pub const BOTTOM_MAX_H: f32 = 600.0;
pub const FLOAT_MIN: [f32; 2] = [200.0, 120.0];
pub const FLOAT_MAX: [f32; 2] = [900.0, 900.0];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum PanelKind {
    Subtools,
    ToolProps,
    Color,
    Layers,
    Timeline,
    LightTable,
}

impl PanelKind {
    pub const ALL: [PanelKind; 6] = [Self::Subtools, Self::ToolProps, Self::Color, Self::Layers, Self::Timeline, Self::LightTable];

    pub fn title(self) -> &'static str {
        match self {
            Self::Subtools => "Subherramientas",
            Self::ToolProps => "Propiedad de herramienta",
            Self::Color => "Color",
            Self::Layers => "Capas",
            Self::Timeline => "Línea de tiempo",
            Self::LightTable => "Mesa de luz",
        }
    }

    /// Nombre corto para pestañas estrechas.
    pub fn short(self) -> &'static str {
        match self {
            Self::Subtools => "Subherr.",
            Self::ToolProps => "Propiedad",
            Self::Color => "Color",
            Self::Layers => "Capas",
            Self::Timeline => "Tiempo",
            Self::LightTable => "Luz",
        }
    }

    /// Tamaño inicial al soltarlo como ventana flotante.
    pub fn float_size(self) -> [f32; 2] {
        match self {
            Self::Subtools => [250.0, 320.0],
            Self::ToolProps => [270.0, 380.0],
            Self::Color => [260.0, 400.0],
            Self::Layers => [270.0, 420.0],
            Self::Timeline => [640.0, 220.0],
            Self::LightTable => [280.0, 420.0],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

/// Grupo de pestañas: la unidad que se apila, se pliega o flota.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub id: u32,
    pub tabs: Vec<PanelKind>,
    pub active: usize,
    /// Reparto del alto (columnas) o del ancho (franja inferior).
    pub weight: f32,
    /// Plegado: solo se ve la fila de pestañas.
    pub collapsed: bool,
}

impl Default for Group {
    fn default() -> Self {
        Group { id: 0, tabs: Vec::new(), active: 0, weight: 1.0, collapsed: false }
    }
}

impl Group {
    pub fn new(tabs: &[PanelKind], weight: f32) -> Group {
        Group { tabs: tabs.to_vec(), weight, ..Default::default() }
    }

    pub fn active_panel(&self) -> Option<PanelKind> {
        self.tabs.get(self.active).or_else(|| self.tabs.first()).copied()
    }

    fn remove(&mut self, p: PanelKind) -> bool {
        let Some(i) = self.tabs.iter().position(|t| *t == p) else { return false };
        self.tabs.remove(i);
        if self.active > i || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        true
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Column {
    pub id: u32,
    pub width: f32,
    /// Reducida a iconos (como "plegar a iconos" de Adobe o la vista simple de CSP).
    pub iconized: bool,
    pub groups: Vec<Group>,
}

impl Default for Column {
    fn default() -> Self {
        Column { id: 0, width: 250.0, iconized: false, groups: Vec::new() }
    }
}

impl Column {
    pub fn new(width: f32, groups: Vec<Group>) -> Column {
        Column { width, groups, ..Default::default() }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Floating {
    pub group: Group,
    pub pos: [f32; 2],
    pub size: [f32; 2],
}

impl Default for Floating {
    fn default() -> Self {
        Floating { group: Group::default(), pos: [200.0, 120.0], size: [260.0, 360.0] }
    }
}

/// Lo que se arrastra: una pestaña suelta o un grupo entero.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Panel(PanelKind),
    Group(u32),
}

/// Dónde se suelta.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    /// Como pestaña(s) de un grupo, en la posición `index`.
    Tab { group: u32, index: usize },
    /// Grupo nuevo junto a otro: encima/debajo en una columna, izquierda/derecha en la franja inferior.
    Split { group: u32, after: bool },
    /// Columna nueva en un lado; `at` es la posición en la lista (0 = pegada al borde).
    NewColumn { side: Side, at: usize },
    /// Al final de la franja inferior (la crea si no existe).
    Bottom,
    /// Ventana flotante en esa posición.
    Float { pos: [f32; 2] },
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Arrangement {
    pub left: Vec<Column>,
    pub right: Vec<Column>,
    pub bottom: Vec<Group>,
    pub bottom_height: f32,
    pub floating: Vec<Floating>,
    /// Riel de herramientas a la derecha.
    pub rail_right: bool,
    pub command_bar: bool,
    pub status_bar: bool,
}

impl Default for Arrangement {
    fn default() -> Self {
        Arrangement {
            left: Vec::new(),
            right: Vec::new(),
            bottom: Vec::new(),
            bottom_height: 190.0,
            floating: Vec::new(),
            rail_right: false,
            command_bar: true,
            status_bar: true,
        }
    }
}

impl Arrangement {
    pub fn columns(&self, side: Side) -> &Vec<Column> {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn columns_mut(&mut self, side: Side) -> &mut Vec<Column> {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        self.left
            .iter()
            .chain(&self.right)
            .flat_map(|c| &c.groups)
            .chain(&self.bottom)
            .chain(self.floating.iter().map(|f| &f.group))
    }

    pub fn groups_mut(&mut self) -> impl Iterator<Item = &mut Group> {
        self.left
            .iter_mut()
            .chain(self.right.iter_mut())
            .flat_map(|c| c.groups.iter_mut())
            .chain(self.bottom.iter_mut())
            .chain(self.floating.iter_mut().map(|f| &mut f.group))
    }

    pub fn group(&self, id: u32) -> Option<&Group> {
        self.groups().find(|g| g.id == id)
    }

    pub fn group_mut(&mut self, id: u32) -> Option<&mut Group> {
        self.groups_mut().find(|g| g.id == id)
    }

    pub fn column_mut(&mut self, id: u32) -> Option<&mut Column> {
        self.left.iter_mut().chain(self.right.iter_mut()).find(|c| c.id == id)
    }

    /// Lado en el que está la columna.
    pub fn column_side(&self, id: u32) -> Option<Side> {
        [Side::Left, Side::Right].into_iter().find(|s| self.columns(*s).iter().any(|c| c.id == id))
    }

    pub fn floating_index(&self, group: u32) -> Option<usize> {
        self.floating.iter().position(|f| f.group.id == group)
    }

    pub fn contains(&self, p: PanelKind) -> bool {
        self.groups().any(|g| g.tabs.contains(&p))
    }

    fn next_id(&self) -> u32 {
        let cols = self.left.iter().chain(&self.right).map(|c| c.id);
        cols.chain(self.groups().map(|g| g.id)).max().unwrap_or(0) + 1
    }

    /// Mueve una pestaña o un grupo. Devuelve `false` si no cambia nada o el destino no existe.
    pub fn move_to(&mut self, source: Source, target: Target) -> bool {
        // Pestañas que se mueven y grupo de origen.
        let (tabs, from, active) = match source {
            Source::Panel(p) => {
                let Some(g) = self.groups().find(|g| g.tabs.contains(&p)) else { return false };
                (vec![p], g.id, 0)
            }
            Source::Group(id) => {
                let Some(g) = self.group(id) else { return false };
                (g.tabs.clone(), id, g.active)
            }
        };
        let whole = self.group(from).is_some_and(|g| g.tabs.len() == tabs.len());
        match target {
            // Soltar un grupo entero sobre sí mismo (o junto a sí mismo) no hace nada.
            Target::Split { group, .. } if group == from && whole => return false,
            Target::Tab { group, .. } if group == from && whole => return false,
            Target::Tab { group, .. } | Target::Split { group, .. } if self.group(group).is_none() => return false,
            _ => {}
        }
        let before = self.clone();
        let size = match self.floating_index(from) {
            Some(i) if whole => self.floating[i].size,
            _ => tabs[active.min(tabs.len() - 1)].float_size(),
        };
        // Posición de la pestaña en su grupo, para corregir el índice al reordenar.
        let old_index = self.group(from).and_then(|g| g.tabs.iter().position(|t| *t == tabs[0]));
        if let Some(g) = self.group_mut(from) {
            for p in &tabs {
                g.remove(*p);
            }
        }
        // Los grupos vacíos se podan al final: así los destinos siguen siendo válidos.
        let id = self.next_id();
        let mut fresh = Group { id, tabs: tabs.clone(), active, weight: 1.0, collapsed: false };
        match target {
            Target::Tab { group, mut index } => {
                if group == from && old_index.is_some_and(|o| o < index) {
                    index -= 1;
                }
                if let Some(g) = self.group_mut(group) {
                    let index = index.min(g.tabs.len());
                    for (k, p) in tabs.iter().enumerate() {
                        g.tabs.insert(index + k, *p);
                    }
                    g.active = index + active;
                    g.collapsed = false;
                }
            }
            Target::Split { group, after } => self.insert_beside(group, after, fresh),
            Target::NewColumn { side, at } => {
                let width = if tabs.contains(&PanelKind::Timeline) { 420.0 } else { 250.0 };
                let cols = self.columns_mut(side);
                let at = at.min(cols.len());
                cols.insert(at, Column { id: id + 1, width, iconized: false, groups: vec![fresh] });
            }
            Target::Bottom => {
                fresh.weight = self.bottom.iter().map(|g| g.weight).sum::<f32>() / self.bottom.len().max(1) as f32;
                if self.bottom.is_empty() {
                    fresh.weight = 1.0;
                }
                self.bottom.push(fresh);
            }
            Target::Float { pos } => {
                // Un flotante entero solo cambia de sitio.
                match self.floating_index(from).filter(|_| whole) {
                    Some(i) => {
                        let g = &mut self.floating[i].group;
                        g.tabs = tabs;
                        g.active = active;
                        self.floating[i].pos = pos;
                        let f = self.floating.remove(i);
                        self.floating.push(f);
                    }
                    None => self.floating.push(Floating { group: fresh, pos, size }),
                }
            }
        }
        self.prune();
        *self != before
    }

    fn insert_beside(&mut self, anchor: u32, after: bool, mut fresh: Group) {
        let off = usize::from(after);
        for c in self.left.iter_mut().chain(self.right.iter_mut()) {
            if let Some(i) = c.groups.iter().position(|g| g.id == anchor) {
                // El nuevo y el ancla se reparten el hueco del ancla.
                let half = c.groups[i].weight * 0.5;
                c.groups[i].weight = half;
                fresh.weight = half;
                c.groups.insert(i + off, fresh);
                c.iconized = false;
                return;
            }
        }
        if let Some(i) = self.bottom.iter().position(|g| g.id == anchor) {
            let half = self.bottom[i].weight * 0.5;
            self.bottom[i].weight = half;
            fresh.weight = half;
            self.bottom.insert(i + off, fresh);
        } else if let Some(i) = self.floating_index(anchor) {
            let (pos, size) = (self.floating[i].pos, self.floating[i].size);
            let y = if after { pos[1] + size[1] } else { (pos[1] - size[1]).max(0.0) };
            self.floating.push(Floating { group: fresh, pos: [pos[0], y], size });
        }
    }

    /// Quita grupos y columnas vacíos.
    pub fn prune(&mut self) {
        for c in self.left.iter_mut().chain(self.right.iter_mut()) {
            c.groups.retain(|g| !g.tabs.is_empty());
        }
        self.left.retain(|c| !c.groups.is_empty());
        self.right.retain(|c| !c.groups.is_empty());
        self.bottom.retain(|g| !g.tabs.is_empty());
        self.floating.retain(|f| !f.group.tabs.is_empty());
    }

    /// Cierra un panel (se puede volver a abrir desde Ventana).
    pub fn close(&mut self, p: PanelKind) {
        for g in self.groups_mut() {
            g.remove(p);
        }
        self.prune();
    }

    /// Muestra un panel en su sitio habitual; si ya está, lo trae al frente.
    pub fn open(&mut self, p: PanelKind) {
        if self.contains(p) {
            self.reveal(p);
            return;
        }
        let id = self.next_id();
        let group = Group { id, tabs: vec![p], ..Default::default() };
        match p {
            PanelKind::Timeline => self.bottom.push(group),
            _ => {
                let side = if p == PanelKind::Layers { Side::Right } else { Side::Left };
                let cols = self.columns_mut(side);
                match cols.first_mut() {
                    Some(c) => {
                        let weight = c.groups.iter().map(|g| g.weight).sum::<f32>() / c.groups.len().max(1) as f32;
                        c.iconized = false;
                        c.groups.push(Group { weight, ..group });
                    }
                    None => cols.push(Column { id: id + 1, groups: vec![group], ..Default::default() }),
                }
            }
        }
    }

    /// Activa la pestaña del panel y despliega su grupo.
    pub fn reveal(&mut self, p: PanelKind) {
        for g in self.groups_mut() {
            if let Some(i) = g.tabs.iter().position(|t| *t == p) {
                g.active = i;
                g.collapsed = false;
            }
        }
    }

    pub fn toggle(&mut self, p: PanelKind) {
        if self.contains(p) {
            self.close(p);
        } else {
            self.open(p);
        }
    }

    /// Pasa una columna entera al otro lado (queda pegada al borde).
    pub fn move_column_across(&mut self, id: u32) {
        let Some(side) = self.column_side(id) else { return };
        let cols = self.columns_mut(side);
        let Some(i) = cols.iter().position(|c| c.id == id) else { return };
        let col = cols.remove(i);
        self.columns_mut(side.other()).insert(0, col);
    }

    /// Intercambia los dos lados.
    pub fn swap_sides(&mut self) {
        std::mem::swap(&mut self.left, &mut self.right);
    }

    /// Repara disposiciones editadas a mano: sin paneles repetidos, ids únicos y valores en rango.
    pub fn sanitize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        for g in self.groups_mut() {
            g.tabs.retain(|p| seen.insert(*p));
        }
        self.prune();
        let mut id = 0;
        let mut take = || {
            id += 1;
            id
        };
        let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
        for c in self.left.iter_mut().chain(self.right.iter_mut()) {
            c.id = take();
            c.width = finite(c.width, 250.0).clamp(COLUMN_MIN_W, COLUMN_MAX_W);
        }
        for g in self.groups_mut() {
            g.id = take();
            g.active = g.active.min(g.tabs.len().saturating_sub(1));
            g.weight = finite(g.weight, 1.0).clamp(0.001, 100_000.0);
        }
        for f in &mut self.floating {
            for i in 0..2 {
                f.size[i] = finite(f.size[i], FLOAT_MIN[i]).clamp(FLOAT_MIN[i], FLOAT_MAX[i]);
                f.pos[i] = finite(f.pos[i], 100.0).clamp(0.0, 8000.0);
            }
        }
        self.bottom_height = finite(self.bottom_height, 190.0).clamp(BOTTOM_MIN_H, BOTTOM_MAX_H);
    }
}

/// Reparte `total` px entre grupos según su peso. Los plegados ocupan `collapsed_h` y los demás
/// no bajan de `min` mientras quepan.
pub fn distribute(total: f32, groups: &[(f32, bool)], collapsed_h: f32, min: f32) -> Vec<f32> {
    let mut out = vec![0.0; groups.len()];
    let mut free = total;
    let mut open: Vec<usize> = Vec::new();
    for (i, (_, collapsed)) in groups.iter().enumerate() {
        if *collapsed {
            out[i] = collapsed_h;
            free -= collapsed_h;
        } else {
            open.push(i);
        }
    }
    let free = free.max(0.0);
    let floor = min.min(free / open.len().max(1) as f32);
    // Los que quedarían por debajo del mínimo se fijan en él y el resto se reparte de nuevo.
    let mut fixed = 0.0;
    loop {
        let weight: f32 = open.iter().map(|&i| groups[i].0).sum();
        let rest = free - fixed;
        let small = open.iter().position(|&i| rest * groups[i].0 / weight.max(f32::EPSILON) < floor);
        match small {
            Some(k) if open.len() > 1 => {
                out[open.remove(k)] = floor;
                fixed += floor;
            }
            _ => {
                for &i in &open {
                    out[i] = rest * groups[i].0 / weight.max(f32::EPSILON);
                }
                return out;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PanelKind::*;

    fn sample() -> Arrangement {
        let mut a = Arrangement {
            left: vec![Column::new(250.0, vec![Group::new(&[Subtools], 1.0), Group::new(&[ToolProps], 1.0), Group::new(&[Color], 1.0)])],
            right: vec![Column::new(250.0, vec![Group::new(&[Layers], 1.0)])],
            bottom: vec![Group::new(&[Timeline], 1.0)],
            ..Default::default()
        };
        a.sanitize();
        a
    }

    fn gid(a: &Arrangement, p: PanelKind) -> u32 {
        a.groups().find(|g| g.tabs.contains(&p)).unwrap().id
    }

    fn all_unique(a: &Arrangement) {
        let mut panels = std::collections::HashSet::new();
        let mut ids = std::collections::HashSet::new();
        for g in a.groups() {
            assert!(!g.tabs.is_empty() && g.active < g.tabs.len(), "{g:?}");
            assert!(ids.insert(g.id), "id repetido {}", g.id);
            assert!(g.tabs.iter().all(|p| panels.insert(*p)), "panel repetido");
        }
        for c in a.left.iter().chain(&a.right) {
            assert!(!c.groups.is_empty() && ids.insert(c.id));
        }
    }

    #[test]
    fn dropping_on_a_group_makes_tabs() {
        let mut a = sample();
        let target = gid(&a, Layers);
        assert!(a.move_to(Source::Panel(Color), Target::Tab { group: target, index: 9 }));
        assert_eq!(a.group(target).unwrap().tabs, vec![Layers, Color]);
        assert_eq!(a.group(target).unwrap().active_panel(), Some(Color));
        assert_eq!(a.left[0].groups.len(), 2);
        all_unique(&a);
    }

    #[test]
    fn reordering_tabs_corrects_the_index() {
        let mut a = sample();
        let g = gid(&a, Layers);
        a.move_to(Source::Panel(Color), Target::Tab { group: g, index: 1 });
        // Capas (0) detrás de Color: índice 2 antes de quitarla.
        assert!(a.move_to(Source::Panel(Layers), Target::Tab { group: g, index: 2 }));
        assert_eq!(a.group(g).unwrap().tabs, vec![Color, Layers]);
        // Soltarla donde ya está no cambia nada.
        assert!(!a.move_to(Source::Panel(Layers), Target::Tab { group: g, index: 2 }));
    }

    #[test]
    fn split_new_column_bottom_and_float() {
        let mut a = sample();
        let layers = gid(&a, Layers);
        assert!(a.move_to(Source::Panel(Color), Target::Split { group: layers, after: false }));
        assert_eq!(a.right[0].groups[0].tabs, vec![Color]);
        assert!(a.move_to(Source::Panel(ToolProps), Target::NewColumn { side: Side::Right, at: 1 }));
        assert_eq!(a.right.len(), 2);
        assert!(a.move_to(Source::Panel(Subtools), Target::Bottom));
        assert!(a.left.is_empty(), "la columna vacía desaparece");
        assert_eq!(a.bottom.len(), 2);
        assert!(a.move_to(Source::Panel(Timeline), Target::Float { pos: [40.0, 50.0] }));
        assert_eq!(a.floating[0].group.tabs, vec![Timeline]);
        assert_eq!(a.floating[0].size, Timeline.float_size());
        all_unique(&a);
    }

    #[test]
    fn whole_groups_move_and_self_drops_are_ignored() {
        let mut a = sample();
        let layers = gid(&a, Layers);
        let color = gid(&a, Color);
        a.move_to(Source::Panel(Color), Target::Tab { group: layers, index: 1 });
        assert!(a.group(color).is_none());
        assert!(!a.move_to(Source::Group(layers), Target::Tab { group: layers, index: 0 }));
        assert!(!a.move_to(Source::Group(layers), Target::Split { group: layers, after: true }));
        assert!(a.move_to(Source::Group(layers), Target::NewColumn { side: Side::Left, at: 0 }));
        assert_eq!(a.left[0].groups[0].tabs, vec![Layers, Color]);
        assert!(a.right.is_empty());
        all_unique(&a);
        // Una sola pestaña de un grupo sí puede separarse junto a él.
        let g = gid(&a, Layers);
        assert!(a.move_to(Source::Panel(Color), Target::Split { group: g, after: true }));
        assert_eq!(a.left[0].groups.len(), 2);
        all_unique(&a);
    }

    #[test]
    fn floating_group_only_changes_position() {
        let mut a = sample();
        a.move_to(Source::Panel(Color), Target::Float { pos: [10.0, 10.0] });
        a.floating[0].size = [333.0, 222.0];
        let g = a.floating[0].group.id;
        assert!(a.move_to(Source::Group(g), Target::Float { pos: [90.0, 80.0] }));
        assert_eq!((a.floating[0].group.id, a.floating[0].pos, a.floating[0].size), (g, [90.0, 80.0], [333.0, 222.0]));
    }

    #[test]
    fn close_and_reopen_every_panel() {
        let mut a = sample();
        for p in PanelKind::ALL {
            a.close(p); // la mesa de luz no está en la disposición de fábrica
            assert!(!a.contains(p));
        }
        assert!(a.left.is_empty() && a.right.is_empty() && a.bottom.is_empty());
        for p in PanelKind::ALL {
            a.toggle(p);
            assert!(a.contains(p));
        }
        all_unique(&a);
        assert_eq!(a.bottom[0].tabs, vec![Timeline]);
        assert!(a.right[0].groups[0].tabs.contains(&Layers));
    }

    #[test]
    fn sanitize_repairs_broken_data() {
        let mut a = sample();
        a.right[0].groups[0].tabs = vec![Color, Layers];
        a.right[0].groups[0].active = 7;
        a.right[0].width = f32::NAN;
        a.bottom_height = 9999.0;
        a.sanitize();
        all_unique(&a);
        assert_eq!(a.right[0].groups[0].tabs, vec![Layers], "Color ya estaba a la izquierda");
        assert_eq!((a.right[0].width, a.bottom_height), (250.0, BOTTOM_MAX_H));
    }

    #[test]
    fn heights_follow_weights_and_respect_minimums() {
        let h = distribute(600.0, &[(1.0, false), (2.0, false)], 24.0, 60.0);
        assert_eq!(h, vec![200.0, 400.0]);
        let h = distribute(600.0, &[(1.0, false), (1.0, true), (0.001, false)], 24.0, 60.0);
        assert_eq!((h[1], h[2]), (24.0, 60.0));
        assert!((h.iter().sum::<f32>() - 600.0).abs() < 0.01);
        // Sin sitio para los mínimos: se reparte lo que hay.
        let h = distribute(90.0, &[(1.0, false), (1.0, false), (1.0, false)], 24.0, 60.0);
        assert!((h.iter().sum::<f32>() - 90.0).abs() < 0.01);
    }
}
