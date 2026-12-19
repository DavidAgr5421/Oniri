//! Paneles acoplables: columnas laterales, franja inferior y ventanas flotantes con pestañas que
//! se arrastran para recolocarlas (como las paletas de Clip Studio y los paneles de Adobe).
//! El modelo está en `crate::workspace`; aquí se pinta y se traducen los gestos.

use super::prelude::*;
use super::rail::{paint_glyph, Glyph};
use crate::workspace::profiles::Workspaces;
use crate::workspace::{distribute, Arrangement, PanelKind, Side, Source, Target, BOTTOM_MAX_H, BOTTOM_MIN_H, COLUMN_MAX_W, COLUMN_MIN_W, FLOAT_MAX, FLOAT_MIN};
use egui::{pos2, vec2, Align, Color32, CornerRadius, CursorIcon, FontId, Id, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(super) const TAB_H: f32 = 24.0;
const MENU_W: f32 = 20.0;
const SPLITTER: f32 = 4.0;
const COLUMN_HEAD_H: f32 = 14.0;
const STRIP_W: f32 = 36.0;
const GROUP_MIN_H: f32 = TAB_H + 50.0;
/// Ancho mínimo que se reserva al lienzo al ensanchar columnas.
const CANVAS_MIN_W: f32 = 240.0;
/// Franja sensible en los bordes de una columna para crear otra al lado.
const COLUMN_EDGE: f32 = 18.0;
/// Franja sensible en los bordes del lienzo para acoplar donde aún no hay nada.
const CANVAS_EDGE: f32 = 56.0;
const AUTOSAVE: Duration = Duration::from_millis(800);

/// Gesto de arrastre en curso.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Dragged {
    Dock(Source),
    Rail,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    what: Dragged,
    /// Puntero respecto a la esquina de la ventana flotante resultante.
    grab: Vec2,
}

/// Dónde está un grupo pintado en este fotograma.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Column { side: Side, index: usize, column: Rect },
    Bottom,
    Floating,
}

#[derive(Clone, Debug)]
struct Zone {
    group: u32,
    rect: Rect,
    tab_bar: Rect,
    tabs: Vec<Rect>,
    place: Place,
}

/// Marca visual del destino.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mark {
    /// Línea gruesa de inserción.
    Line(Rect),
    /// Área que recibirá las pestañas.
    Area(Rect),
    /// Contorno de la futura ventana flotante.
    Ghost(Pos2),
}

/// Cambios pedidos mientras se pinta; se aplican al terminar.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Op {
    Activate(u32, usize),
    ToggleCollapse(u32),
    Close(PanelKind),
    CloseGroup(u32),
    Move(Source, Target),
    Iconize(u32, bool),
    MoveColumn(u32),
}

pub(crate) struct PanelsUi {
    pub ws: Workspaces,
    /// Cambia al reorganizar: así egui olvida los tamaños de los paneles anteriores.
    rev: u32,
    /// Tab: oculta todos los paneles sin tocar la disposición.
    pub hidden: bool,
    drag: Option<Drag>,
    zones: Vec<Zone>,
    /// Panel desplegado desde una columna plegada a iconos.
    flyout: Option<PanelKind>,
    /// Archivo donde se guarda; `None` en pruebas y benchmark.
    path: Option<PathBuf>,
    persisted: Workspaces,
    changed_at: Option<Instant>,
}

impl Default for PanelsUi {
    fn default() -> Self {
        Self {
            ws: Workspaces::default(),
            rev: 0,
            hidden: false,
            drag: None,
            zones: Vec::new(),
            flyout: None,
            path: None,
            persisted: Workspaces::default(),
            changed_at: None,
        }
    }
}

impl PanelsUi {
    /// Tras cambiar de espacio o recolocar paneles.
    pub(super) fn invalidate(&mut self) {
        self.rev = self.rev.wrapping_add(1);
        self.flyout = None;
        self.drag = None;
    }
}

fn panel_icon(p: PanelKind) -> Icon {
    match p {
        PanelKind::Subtools => Icon::GPen,
        PanelKind::ToolProps => Icon::Draft,
        PanelKind::Color => Icon::Eyedropper,
        PanelKind::Layers => Icon::Duplicate,
        PanelKind::Timeline => Icon::Film,
        PanelKind::LightTable => Icon::Reference,
    }
}

/// Índice de pestaña en el que caería algo soltado en `x`.
fn tab_index(tabs: &[Rect], x: f32) -> usize {
    tabs.iter().position(|t| x < t.center().x).unwrap_or(tabs.len())
}

fn vline(x: f32, r: Rect) -> Rect {
    Rect::from_min_max(pos2(x - 2.0, r.top()), pos2(x + 2.0, r.bottom()))
}

fn hline(y: f32, r: Rect) -> Rect {
    Rect::from_min_max(pos2(r.left(), y - 2.0), pos2(r.right(), y + 2.0))
}

/// Destino de soltar en `p`, y cómo señalarlo. `zones` va en orden de pintado.
fn resolve_drop(zones: &[Zone], arr: &Arrangement, canvas: Rect, dragged: Source, p: Pos2, grab: Vec2) -> (Target, Mark) {
    let float = (Target::Float { pos: [(p.x - grab.x).max(0.0), (p.y - grab.y).max(0.0)] }, Mark::Ghost(p - grab));
    // Los flotantes se pintan al final: se miran primero.
    for z in zones.iter().rev() {
        if !z.rect.contains(p) || (z.place == Place::Floating && dragged == Source::Group(z.group)) {
            continue;
        }
        if z.tab_bar.contains(p) {
            let index = tab_index(&z.tabs, p.x);
            let x = z.tabs.get(index).map(|t| t.left()).or_else(|| z.tabs.last().map(|t| t.right())).unwrap_or(z.tab_bar.left());
            return (Target::Tab { group: z.group, index }, Mark::Line(vline(x.max(z.tab_bar.left() + 2.0), z.tab_bar)));
        }
        let end = (Target::Tab { group: z.group, index: usize::MAX }, Mark::Area(z.rect));
        return match z.place {
            Place::Floating => end,
            Place::Column { side, index, column } => {
                let (to_left, to_right) = (p.x - column.left() < COLUMN_EDGE, column.right() - p.x < COLUMN_EDGE);
                if to_left || to_right {
                    // `at` cuenta desde el borde de la ventana: hacia dentro es la posición siguiente.
                    let outer = (side == Side::Left) == to_left;
                    let at = if outer { index } else { index + 1 };
                    let x = if to_left { column.left() + 2.0 } else { column.right() - 2.0 };
                    return (Target::NewColumn { side, at }, Mark::Line(vline(x, column)));
                }
                let third = z.rect.height() / 3.0;
                if p.y < z.rect.top() + third {
                    (Target::Split { group: z.group, after: false }, Mark::Line(hline(z.rect.top() + 2.0, z.rect)))
                } else if p.y > z.rect.bottom() - third {
                    (Target::Split { group: z.group, after: true }, Mark::Line(hline(z.rect.bottom() - 2.0, z.rect)))
                } else {
                    end
                }
            }
            Place::Bottom => {
                let quarter = z.rect.width() / 4.0;
                if p.x < z.rect.left() + quarter {
                    (Target::Split { group: z.group, after: false }, Mark::Line(vline(z.rect.left() + 2.0, z.rect)))
                } else if p.x > z.rect.right() - quarter {
                    (Target::Split { group: z.group, after: true }, Mark::Line(vline(z.rect.right() - 2.0, z.rect)))
                } else {
                    end
                }
            }
        };
    }
    if canvas.contains(p) {
        if p.x - canvas.left() < CANVAS_EDGE {
            return (Target::NewColumn { side: Side::Left, at: arr.left.len() }, Mark::Line(vline(canvas.left() + 2.0, canvas)));
        }
        if canvas.right() - p.x < CANVAS_EDGE {
            return (Target::NewColumn { side: Side::Right, at: arr.right.len() }, Mark::Line(vline(canvas.right() - 2.0, canvas)));
        }
        if arr.bottom.is_empty() && canvas.bottom() - p.y < CANVAS_EDGE {
            return (Target::Bottom, Mark::Line(hline(canvas.bottom() - 2.0, canvas)));
        }
    }
    float
}

impl OniriApp {
    pub(crate) fn load_workspaces(&mut self, path: PathBuf) {
        let panels = &mut self.ui.panels;
        panels.ws = Workspaces::load();
        panels.persisted = panels.ws.clone();
        panels.path = Some(path);
        panels.invalidate();
    }

    pub(crate) fn arrangement(&self) -> &Arrangement {
        &self.ui.panels.ws.current().layout
    }

    pub(crate) fn arrangement_mut(&mut self) -> &mut Arrangement {
        &mut self.ui.panels.ws.current_mut().layout
    }

    pub(super) fn panels_locked(&self) -> bool {
        self.ui.panels.ws.locked
    }

    pub(super) fn panel_dragging(&self) -> bool {
        self.ui.panels.drag.is_some()
    }

    pub(super) fn start_drag(&mut self, what: Dragged, grab: Vec2) {
        if !self.panels_locked() {
            self.end_interactions();
            self.ui.panels.flyout = None;
            self.ui.panels.drag = Some(Drag { what, grab });
        }
    }

    pub(crate) fn save_workspaces(&mut self) {
        let panels = &mut self.ui.panels;
        panels.changed_at = None;
        if let Some(path) = &panels.path {
            if let Err(e) = panels.ws.save_to(path) {
                self.status_msg = format!("No se pudo guardar la disposición: {e}");
            }
            // Aunque falle, no se reintenta en cada fotograma.
            panels.persisted = panels.ws.clone();
        }
    }

    /// Autoguardado diferido; se llama cada fotograma.
    pub(crate) fn workspaces_tick(&mut self, ctx: &egui::Context) {
        let panels = &mut self.ui.panels;
        if panels.path.is_none() || panels.ws == panels.persisted {
            panels.changed_at = None;
            return;
        }
        let since = panels.changed_at.get_or_insert_with(Instant::now).elapsed();
        if since >= AUTOSAVE {
            self.save_workspaces();
        } else {
            ctx.request_repaint_after(AUTOSAVE - since + Duration::from_millis(20));
        }
    }

    /// Columnas laterales y franja inferior. Va antes del lienzo.
    pub(crate) fn dock_panels(&mut self, ctx: &egui::Context) {
        self.ui.panels.zones.clear();
        if self.ui.panels.hidden {
            return;
        }
        let mut ops = Vec::new();
        for side in [Side::Left, Side::Right] {
            for index in 0..self.arrangement().columns(side).len() {
                self.dock_column(ctx, side, index, &mut ops);
            }
        }
        self.bottom_dock(ctx, &mut ops);
        self.apply_ops(ops);
    }

    /// Flotantes, panel desplegado desde iconos y arrastre en curso. Va después del lienzo.
    pub(crate) fn floating_panels(&mut self, ctx: &egui::Context) {
        if !self.ui.panels.hidden {
            let mut ops = Vec::new();
            for index in 0..self.arrangement().floating.len() {
                self.floating_window(ctx, index, &mut ops);
            }
            self.flyout_window(ctx);
            self.apply_ops(ops);
        }
        self.drag_overlay(ctx);
        self.poll_subtool_gear(ctx);
    }

    fn apply_ops(&mut self, ops: Vec<Op>) {
        for op in ops {
            let locked = self.panels_locked();
            let a = self.arrangement_mut();
            let mut moved = false;
            match op {
                Op::Activate(g, i) => {
                    if let Some(g) = a.group_mut(g) {
                        g.active = i;
                        g.collapsed = false;
                    }
                }
                Op::ToggleCollapse(g) => {
                    if let Some(g) = a.group_mut(g) {
                        g.collapsed = !g.collapsed;
                    }
                }
                Op::Iconize(c, on) => {
                    if let Some(c) = a.column_mut(c) {
                        c.iconized = on;
                        moved = true;
                    }
                }
                _ if locked => {}
                Op::Close(p) => {
                    a.close(p);
                    moved = true;
                    self.status_msg = format!("{} cerrado: ábrelo desde el menú Ventana", p.title());
                }
                Op::CloseGroup(g) => {
                    let tabs = a.group(g).map(|g| g.tabs.clone()).unwrap_or_default();
                    tabs.into_iter().for_each(|p| a.close(p));
                    moved = true;
                }
                Op::Move(s, t) => moved = a.move_to(s, t),
                Op::MoveColumn(c) => {
                    a.move_column_across(c);
                    moved = true;
                }
            }
            if moved {
                self.ui.panels.invalidate();
            }
        }
    }

    // ------------------------------------------------------------ Columnas

    fn dock_column(&mut self, ctx: &egui::Context, side: Side, index: usize, ops: &mut Vec<Op>) {
        let Some(col) = self.arrangement().columns(side).get(index) else { return };
        let (id, width, iconized) = (col.id, col.width, col.iconized);
        let (rev, locked) = (self.ui.panels.rev, self.panels_locked());
        let egui_id = Id::new(("oniri_dock_column", rev, id));
        let panel = match side {
            Side::Left => egui::SidePanel::left(egui_id),
            Side::Right => egui::SidePanel::right(egui_id),
        };
        let frame = egui::Frame::NONE.fill(pal::BG_DOCK()).inner_margin(egui::Margin::ZERO);
        if iconized {
            panel.resizable(false).exact_width(STRIP_W).frame(frame).show(ctx, |ui| self.icon_strip(ui, side, id, ops));
            return;
        }
        let max = (ctx.available_rect().width() - CANVAS_MIN_W).clamp(COLUMN_MIN_W, COLUMN_MAX_W);
        let shown = width.min(max);
        let panel = if locked { panel.resizable(false).exact_width(shown) } else { panel.resizable(true).default_width(shown).width_range(COLUMN_MIN_W..=max) };
        let out = panel.frame(frame).show(ctx, |ui| {
            let full = ui.available_rect_before_wrap();
            ui.allocate_rect(full, Sense::hover());
            self.column_head(ui, Rect::from_min_size(full.min, vec2(full.width(), COLUMN_HEAD_H)), side, id, ops);
            let body = Rect::from_min_max(pos2(full.left(), full.top() + COLUMN_HEAD_H), full.max);
            self.column_groups(ui, body, side, index, full, ops);
        });
        let actual = out.response.rect.width();
        if !locked && (actual - shown).abs() > 0.5 {
            if let Some(c) = self.arrangement_mut().column_mut(id) {
                c.width = actual.clamp(COLUMN_MIN_W, COLUMN_MAX_W);
            }
        }
    }

    /// Franja superior de una columna: plegar a iconos y (menú contextual) cambiar de lado.
    fn column_head(&mut self, ui: &mut Ui, rect: Rect, side: Side, id: u32, ops: &mut Vec<Op>) {
        ui.painter().rect_filled(rect, 0.0, pal::BG_DEEP());
        let x = if side == Side::Left { rect.right() - 16.0 } else { rect.left() + 16.0 };
        let button = Rect::from_center_size(pos2(x, rect.center().y), vec2(24.0, rect.height()));
        let resp = ui.interact(button, ui.id().with(("iconize", id)), Sense::click()).on_hover_text("Plegar a iconos");
        let col = if resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
        let glyph = if side == Side::Left { Glyph::ChevronLeft } else { Glyph::ChevronRight };
        for dx in [-3.0, 3.0] {
            paint_glyph(ui.painter(), Rect::from_center_size(button.center() + vec2(dx, 0.0), Vec2::splat(11.0)), glyph, col);
        }
        if resp.clicked() {
            ops.push(Op::Iconize(id, true));
        }
        let bar = ui.interact(rect, ui.id().with(("column_head", id)), Sense::click());
        let locked = self.panels_locked();
        for r in [bar, resp] {
            r.context_menu(|ui| {
                if ui.button("Plegar a iconos").clicked() {
                    ops.push(Op::Iconize(id, true));
                    ui.close_menu();
                }
                let label = if side == Side::Left { "Pasar la columna a la derecha" } else { "Pasar la columna a la izquierda" };
                if ui.add_enabled(!locked, egui::Button::new(label)).clicked() {
                    ops.push(Op::MoveColumn(id));
                    ui.close_menu();
                }
            });
        }
    }

    fn column_groups(&mut self, ui: &mut Ui, body: Rect, side: Side, index: usize, column: Rect, ops: &mut Vec<Op>) {
        let Some(col) = self.arrangement().columns(side).get(index) else { return };
        let ids: Vec<u32> = col.groups.iter().map(|g| g.id).collect();
        let shape: Vec<(f32, bool)> = col.groups.iter().map(|g| (g.weight, g.collapsed)).collect();
        let total = body.height() - SPLITTER * ids.len().saturating_sub(1) as f32;
        let heights = distribute(total, &shape, TAB_H, GROUP_MIN_H);
        let mut y = body.top();
        for (i, &group) in ids.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), heights[i]));
            self.draw_group(ui, rect, group, Place::Column { side, index, column }, ops);
            y = rect.bottom();
            if i + 1 < ids.len() {
                let split = Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), SPLITTER));
                self.splitter(ui, split, false, &ids, &shape, &heights, i);
                y = split.bottom();
            }
        }
    }

    /// Divisor entre el grupo `i` y el siguiente (`across`: franja inferior, divisor vertical).
    #[allow(clippy::too_many_arguments)]
    fn splitter(&mut self, ui: &mut Ui, rect: Rect, across: bool, ids: &[u32], shape: &[(f32, bool)], sizes: &[f32], i: usize) {
        // Se redimensionan los grupos desplegados más cercanos a cada lado.
        let before = (0..=i).rev().find(|&k| !shape[k].1);
        let after = (i + 1..ids.len()).find(|&k| !shape[k].1);
        let usable = !self.panels_locked() && before.is_some() && after.is_some();
        let sense = if usable { Sense::drag() } else { Sense::hover() };
        let resp = ui.interact(rect.expand(1.0), ui.id().with(("splitter", ids[i])), sense);
        let hot = usable && (resp.hovered() || resp.dragged());
        if hot {
            ui.ctx().set_cursor_icon(if across { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
        }
        ui.painter().rect_filled(rect, 0.0, if hot { pal::ACTIVE_BORDER().gamma_multiply(0.85) } else { pal::BG_DEEP() });
        if hot {
            // Tres puntos de agarre discretos centrados en el divisor activo.
            let c = rect.center();
            for off in [-6.0_f32, 0.0, 6.0] {
                let pt = if across { c + vec2(0.0, off) } else { c + vec2(off, 0.0) };
                ui.painter().circle_filled(pt, 1.1, pal::TEXT());
            }
        }
        let (Some(a), Some(b), true) = (before, after, resp.dragged()) else { return };
        let delta = resp.drag_delta();
        let min = if across { 120.0 } else { GROUP_MIN_H };
        let d = (if across { delta.x } else { delta.y }).clamp((min - sizes[a]).min(0.0), (sizes[b] - min).max(0.0));
        if d == 0.0 {
            return;
        }
        let arr = self.arrangement_mut();
        // Los pesos pasan a ser píxeles: así el divisor sigue al puntero.
        for (k, &id) in ids.iter().enumerate() {
            if let Some(g) = arr.group_mut(id).filter(|g| !g.collapsed) {
                let px = sizes[k] + if k == a { d } else if k == b { -d } else { 0.0 };
                g.weight = px.max(1.0);
            }
        }
    }

    fn icon_strip(&mut self, ui: &mut Ui, side: Side, id: u32, ops: &mut Vec<Op>) {
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        let Some(col) = self.arrangement().columns(side).iter().find(|c| c.id == id) else { return };
        let groups: Vec<Vec<PanelKind>> = col.groups.iter().map(|g| g.tabs.clone()).collect();
        let head = Rect::from_min_size(full.min, vec2(full.width(), 18.0));
        let resp = ui.interact(head, ui.id().with(("expand", id)), Sense::click()).on_hover_text("Desplegar columna");
        ui.painter().rect_filled(head, 0.0, pal::BG_DEEP());
        let glyph = if side == Side::Left { Glyph::ChevronRight } else { Glyph::ChevronLeft };
        let c = if resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
        paint_glyph(ui.painter(), Rect::from_center_size(head.center(), Vec2::splat(12.0)), glyph, c);
        if resp.clicked() {
            ops.push(Op::Iconize(id, false));
        }
        let mut y = head.bottom() + 4.0;
        for tabs in groups {
            for p in tabs {
                let r = Rect::from_min_size(pos2(full.left() + 3.0, y), vec2(full.width() - 6.0, 30.0));
                let resp = ui.interact(r, ui.id().with(("strip", p)), Sense::click_and_drag());
                let open = self.ui.panels.flyout == Some(p);
                if open {
                    ui.painter().rect(r, CornerRadius::same(5), pal::ACTIVE_FILL(), Stroke::new(1.0_f32, pal::ACTIVE_BORDER()), StrokeKind::Inside);
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, CornerRadius::same(5), pal::BG_HOVER());
                }
                let c = if open || resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
                theme::paint_icon(ui.painter(), Rect::from_center_size(r.center(), Vec2::splat(17.0)), panel_icon(p), c);
                if resp.clicked() {
                    self.ui.panels.flyout = (!open).then_some(p);
                }
                if resp.drag_started() {
                    self.start_drag(Dragged::Dock(Source::Panel(p)), vec2(60.0, 12.0));
                }
                resp.on_hover_text(p.title());
                y = r.bottom() + 2.0;
            }
            ui.painter().hline(full.x_range().shrink(8.0), y + 2.0, Stroke::new(1.0_f32, pal::BORDER()));
            y += 7.0;
        }
    }

    // ------------------------------------------------------ Franja inferior

    fn bottom_dock(&mut self, ctx: &egui::Context, ops: &mut Vec<Op>) {
        if self.arrangement().bottom.is_empty() {
            return;
        }
        let (rev, locked) = (self.ui.panels.rev, self.panels_locked());
        let all_collapsed = self.arrangement().bottom.iter().all(|g| g.collapsed);
        let max = (ctx.available_rect().height() - 160.0).clamp(BOTTOM_MIN_H, BOTTOM_MAX_H);
        let shown = self.arrangement().bottom_height.min(max);
        let panel = egui::TopBottomPanel::bottom(Id::new(("oniri_dock_bottom", rev, all_collapsed)));
        let panel = if all_collapsed {
            panel.resizable(false).exact_height(TAB_H)
        } else if locked {
            panel.resizable(false).exact_height(shown)
        } else {
            panel.resizable(true).default_height(shown).height_range(BOTTOM_MIN_H..=max)
        };
        let frame = egui::Frame::NONE.fill(pal::BG_DOCK()).inner_margin(egui::Margin::ZERO);
        let out = panel.frame(frame).show(ctx, |ui| {
            let full = ui.available_rect_before_wrap();
            ui.allocate_rect(full, Sense::hover());
            let groups = &self.arrangement().bottom;
            let ids: Vec<u32> = groups.iter().map(|g| g.id).collect();
            // A lo ancho, plegar no encoge el grupo: solo oculta su contenido.
            let shape: Vec<(f32, bool)> = groups.iter().map(|g| (g.weight, false)).collect();
            let total = full.width() - SPLITTER * ids.len().saturating_sub(1) as f32;
            let widths = distribute(total, &shape, 0.0, 120.0);
            let mut x = full.left();
            for (i, &group) in ids.iter().enumerate() {
                let rect = Rect::from_min_size(pos2(x, full.top()), vec2(widths[i], full.height()));
                self.draw_group(ui, rect, group, Place::Bottom, ops);
                x = rect.right();
                if i + 1 < ids.len() {
                    let split = Rect::from_min_size(pos2(x, full.top()), vec2(SPLITTER, full.height()));
                    self.splitter(ui, split, true, &ids, &shape, &widths, i);
                    x = split.right();
                }
            }
        });
        let actual = out.response.rect.height();
        if !locked && !all_collapsed && (actual - shown).abs() > 0.5 {
            self.arrangement_mut().bottom_height = actual.clamp(BOTTOM_MIN_H, BOTTOM_MAX_H);
        }
    }

    // -------------------------------------------------------------- Grupos

    fn draw_group(&mut self, ui: &mut Ui, rect: Rect, id: u32, place: Place, ops: &mut Vec<Op>) {
        let Some(g) = self.arrangement().group(id) else { return };
        let (tabs, collapsed) = (g.tabs.clone(), g.collapsed);
        let Some(active) = g.active_panel() else { return };
        let locked = self.panels_locked();
        let sense = if locked { Sense::click() } else { Sense::click_and_drag() };
        let bar = Rect::from_min_size(rect.min, vec2(rect.width(), TAB_H.min(rect.height())));
        ui.painter().rect_filled(bar, 0.0, pal::BG_SECTION_HEADER());

        // El hueco libre de la barra mueve el grupo entero.
        let bar_resp = ui.interact(bar, ui.id().with(("group_bar", id)), sense);
        let font = FontId::proportional(11.0);
        let room = bar.width() - MENU_W;
        let measure = |ui: &Ui, s: &str| ui.painter().layout_no_wrap(s.to_string(), font.clone(), pal::TEXT()).size().x + 30.0;
        let long: f32 = tabs.iter().map(|p| measure(ui, p.title())).sum();
        let names: Vec<&str> = tabs.iter().map(|p| if long > room { p.short() } else { p.title() }).collect();
        let wanted: Vec<f32> = names.iter().map(|n| measure(ui, n)).collect();
        let squeeze = (room / wanted.iter().sum::<f32>()).min(1.0);

        let mut rects = Vec::with_capacity(tabs.len());
        let mut x = bar.left();
        for (i, &p) in tabs.iter().enumerate() {
            let r = Rect::from_min_size(pos2(x, bar.top()), vec2(wanted[i] * squeeze, bar.height()));
            x = r.right() + 1.0;
            rects.push(r);
            let resp = ui.interact(r, ui.id().with(("tab", p)), sense);
            let on = p == active;
            let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
            if on {
                painter.rect_filled(r, 0.0, pal::BG_DOCK());
                painter.rect_filled(Rect::from_min_size(r.min, vec2(r.width(), 2.5)), 0.0, pal::ACTIVE_BORDER());
                painter.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0_f32, pal::BG_DOCK()));
            } else if resp.hovered() {
                painter.rect_filled(r, 0.0, pal::BG_HOVER().gamma_multiply(0.85));
                painter.rect_filled(Rect::from_min_size(pos2(r.left() + 6.0, r.top()), vec2((r.width() - 12.0).max(0.0), 1.5)), 0.0, pal::BORDER());
            }
            let color = if on { pal::TEXT() } else { pal::TEXT_DIM() };
            theme::paint_icon(&painter, Rect::from_center_size(pos2(r.left() + 13.0, r.center().y + 1.0), Vec2::splat(12.0)), panel_icon(p), color);
            painter.text(pos2(r.left() + 24.0, r.center().y + 1.0), egui::Align2::LEFT_CENTER, names[i], font.clone(), color);
            if resp.double_clicked() {
                ops.push(Op::ToggleCollapse(id));
            } else if resp.clicked() {
                ops.push(Op::Activate(id, i));
            }
            if resp.drag_started() {
                self.start_drag(Dragged::Dock(Source::Panel(p)), vec2(60.0, 12.0));
            }
            let float_at = r.left_bottom() + vec2(30.0, 30.0);
            resp.context_menu(|ui| self.group_menu(ui, id, p, float_at, ops));
        }
        if bar_resp.double_clicked() {
            ops.push(Op::ToggleCollapse(id));
        }
        if bar_resp.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(bar.min);
            let grab = match place {
                Place::Floating => origin - bar.min,
                _ => vec2(60.0, 12.0),
            };
            self.start_drag(Dragged::Dock(Source::Group(id)), grab);
        }
        let float_at = bar.left_bottom() + vec2(30.0, 30.0);
        bar_resp.context_menu(|ui| self.group_menu(ui, id, active, float_at, ops));

        let menu = Rect::from_min_max(pos2(bar.right() - MENU_W, bar.top()), bar.max);
        let mut child = ui.new_child(UiBuilder::new().max_rect(menu).id_salt(("group_menu", id)).layout(Layout::centered_and_justified(egui::Direction::LeftToRight)));
        child.spacing_mut().button_padding = vec2(2.0, 0.0);
        child.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        child.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
        // Las tres rayas se pintan: la fuente no trae el carácter.
        let c = child.menu_button("    ", |ui| self.group_menu(ui, id, active, float_at, ops)).response.rect.center();
        for dy in [-3.5, 0.0, 3.5] {
            child.painter().line_segment([c + vec2(-4.5, dy), c + vec2(4.5, dy)], Stroke::new(1.2_f32, pal::TEXT_DIM()));
        }

        if !collapsed && rect.height() > TAB_H + 4.0 {
            let body = Rect::from_min_max(pos2(rect.left(), bar.bottom()), rect.max);
            self.draw_panel(ui, body, active);
        }
        self.ui.panels.zones.push(Zone { group: id, rect, tab_bar: bar, tabs: rects, place });
    }

    /// Menú de un grupo (botón ≡ o clic derecho): lo mismo que se consigue arrastrando.
    fn group_menu(&mut self, ui: &mut Ui, group: u32, panel: PanelKind, float_at: Pos2, ops: &mut Vec<Op>) {
        ui.set_min_width(230.0);
        let free = !self.panels_locked();
        let Some(g) = self.arrangement().group(group) else { return };
        let (many, collapsed) = (g.tabs.len() > 1, g.collapsed);
        let mut item = |ui: &mut Ui, label: String, enabled: bool, op: Op| {
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                ops.push(op);
                ui.close_menu();
            }
        };
        let one = Source::Panel(panel);
        item(ui, if collapsed { "Desplegar grupo".into() } else { "Plegar grupo".into() }, true, Op::ToggleCollapse(group));
        ui.separator();
        item(ui, format!("Flotar «{}»", panel.title()), free, Op::Move(one, Target::Float { pos: [float_at.x, float_at.y] }));
        item(ui, "Acoplar a la izquierda".into(), free, Op::Move(one, Target::NewColumn { side: Side::Left, at: usize::MAX }));
        item(ui, "Acoplar a la derecha".into(), free, Op::Move(one, Target::NewColumn { side: Side::Right, at: usize::MAX }));
        item(ui, "Acoplar abajo".into(), free, Op::Move(one, Target::Bottom));
        ui.separator();
        item(ui, format!("Cerrar «{}»", panel.title()), free, Op::Close(panel));
        if many {
            item(ui, "Cerrar el grupo".into(), free, Op::CloseGroup(group));
        }
    }

    /// Contenido de un panel dentro de `rect`, sin que pueda ensanchar a su contenedor.
    fn draw_panel(&mut self, ui: &mut Ui, rect: Rect, panel: PanelKind) {
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(("panel", panel)).layout(Layout::top_down(Align::Min)));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        match panel {
            PanelKind::Subtools => self.subtools_panel(&mut child),
            PanelKind::ToolProps => self.properties_panel(&mut child),
            PanelKind::Color => self.color_panel(&mut child),
            PanelKind::Layers => self.layers_panel(&mut child),
            PanelKind::Timeline => self.timeline_panel(&mut child),
            PanelKind::LightTable => self.light_table_panel(&mut child),
        }
    }

    // ----------------------------------------------------------- Flotantes

    fn floating_window(&mut self, ctx: &egui::Context, index: usize, ops: &mut Vec<Op>) {
        let Some(f) = self.arrangement().floating.get(index) else { return };
        let (id, pos, size, collapsed) = (f.group.id, f.pos, f.size, f.group.collapsed);
        let screen = ctx.screen_rect();
        // Siempre queda a la vista parte de la barra, aunque la ventana se haya encogido.
        let at = pos2(pos[0].min(screen.right() - 60.0).max(0.0), pos[1].min(screen.bottom() - TAB_H).max(0.0));
        let size = vec2(size[0], if collapsed { TAB_H } else { size[1] });
        egui::Area::new(Id::new(("oniri_float", self.ui.panels.rev, id)))
            .order(egui::Order::Middle)
            .fixed_pos(at)
            .constrain(false)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::click_and_drag());
                ui.painter().add(ui.visuals().popup_shadow.as_shape(rect, CornerRadius::same(4)));
                ui.painter().rect_filled(rect, CornerRadius::same(4), pal::BG_DOCK());
                ui.set_clip_rect(rect);
                self.draw_group(ui, rect, id, Place::Floating, ops);
                ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0_f32, pal::BORDER()), StrokeKind::Inside);
                if collapsed || self.panels_locked() {
                    return;
                }
                let corner = Rect::from_min_max(rect.max - Vec2::splat(14.0), rect.max);
                let resp = ui.interact(corner, ui.id().with("resize"), Sense::drag());
                let c = if resp.hovered() || resp.dragged() { pal::ACTIVE_BORDER() } else { pal::TEXT_DIM() };
                for k in [4.0, 8.0] {
                    ui.painter().line_segment([pos2(rect.right() - k, rect.bottom() - 2.0), pos2(rect.right() - 2.0, rect.bottom() - k)], Stroke::new(1.0_f32, c));
                }
                if resp.hovered() || resp.dragged() {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
                }
                if resp.dragged() {
                    let d = resp.drag_delta();
                    if let Some(f) = self.arrangement_mut().floating.get_mut(index) {
                        f.size = [(f.size[0] + d.x).clamp(FLOAT_MIN[0], FLOAT_MAX[0]), (f.size[1] + d.y).clamp(FLOAT_MIN[1], FLOAT_MAX[1])];
                    }
                }
            });
    }

    /// Panel abierto desde una columna de iconos; se cierra al pulsar fuera o con Esc.
    fn flyout_window(&mut self, ctx: &egui::Context) {
        let Some(panel) = self.ui.panels.flyout else { return };
        let a = self.arrangement();
        let found = [Side::Left, Side::Right].into_iter().find(|s| a.columns(*s).iter().any(|c| c.iconized && c.groups.iter().any(|g| g.tabs.contains(&panel))));
        let Some(side) = found else {
            self.ui.panels.flyout = None;
            return;
        };
        // Justo al lado del lienzo, que empieza donde acaban las columnas.
        let canvas = self.last_canvas_rect;
        if !canvas.is_positive() {
            return;
        }
        let want = panel.float_size();
        let size = vec2(want[0].min(canvas.width()), want[1].max(320.0).min(canvas.height()));
        let x = if side == Side::Left { canvas.left() } else { canvas.right() - size.x };
        let out = egui::Area::new(Id::new(("oniri_flyout", panel)))
            .order(egui::Order::Middle)
            .fixed_pos(pos2(x, canvas.top()))
            .constrain(false)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(size, Sense::click_and_drag());
                ui.painter().add(ui.visuals().popup_shadow.as_shape(rect, CornerRadius::same(4)));
                ui.painter().rect_filled(rect, CornerRadius::same(4), pal::BG_DOCK());
                ui.set_clip_rect(rect);
                let head = Rect::from_min_size(rect.min, vec2(rect.width(), TAB_H));
                ui.painter().rect_filled(head, 0.0, pal::BG_SECTION_HEADER());
                ui.painter().text(head.left_center() + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, panel.title(), FontId::proportional(11.0), pal::TEXT());
                self.draw_panel(ui, Rect::from_min_max(head.left_bottom(), rect.max), panel);
                ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0_f32, pal::ACTIVE_BORDER()), StrokeKind::Inside);
            });
        let rect = out.response.rect;
        let popup = ctx.memory(|m| m.any_popup_open());
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| canvas.contains(p) && !rect.contains(p)));
        if !popup && !self.modal_open() && (outside || ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
            self.ui.panels.flyout = None;
            ctx.request_repaint();
        }
    }

    // ------------------------------------------------------------ Arrastre

    fn drag_overlay(&mut self, ctx: &egui::Context) {
        let Some(drag) = self.ui.panels.drag else { return };
        let (pointer, down) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) || self.panels_locked() {
            self.ui.panels.drag = None;
            ctx.request_repaint();
            return;
        }
        let Some(p) = pointer else {
            if !down {
                self.ui.panels.drag = None;
            }
            return;
        };
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("oniri_drag")));
        let accent = pal::ACCENT_BLUE();
        let screen = ctx.screen_rect();
        let (label, drop) = match drag.what {
            Dragged::Rail => {
                let right = p.x > screen.center().x;
                let x = if right { screen.right() - 3.0 } else { screen.left() + 3.0 };
                painter.rect_filled(vline(x, screen), 0.0, accent);
                ("Riel de herramientas".to_string(), None)
            }
            Dragged::Dock(source) => {
                // Una ventana flotante acompaña al puntero mientras se arrastra.
                if let Source::Group(g) = source {
                    let a = self.arrangement_mut();
                    if let Some(i) = a.floating_index(g) {
                        a.floating[i].pos = [(p.x - drag.grab.x).max(0.0), (p.y - drag.grab.y).max(0.0)];
                    }
                }
                let a = self.arrangement();
                let label = match source {
                    Source::Panel(k) => k.title().to_string(),
                    Source::Group(g) => a.group(g).map(|g| g.tabs.iter().map(|k| k.short()).collect::<Vec<_>>().join(" · ")).unwrap_or_default(),
                };
                let (target, mark) = resolve_drop(&self.ui.panels.zones, a, self.last_canvas_rect, source, p, drag.grab);
                let floating = matches!(source, Source::Group(g) if a.floating_index(g).is_some());
                match mark {
                    Mark::Line(r) => {
                        painter.rect_filled(r, 2.0, accent);
                        painter.circle_filled(r.center_top(), 3.0, accent);
                        painter.circle_filled(r.center_bottom(), 3.0, accent);
                    }
                    Mark::Area(r) => {
                        painter.rect(r.shrink(2.0), 6.0, accent.gamma_multiply(0.18), Stroke::new(2.0_f32, accent), StrokeKind::Inside);
                    }
                    Mark::Ghost(at) if !floating => {
                        painter.rect(
                            Rect::from_min_size(at, vec2(220.0, 160.0)),
                            6.0,
                            accent.gamma_multiply(0.08),
                            Stroke::new(1.2_f32, accent.gamma_multiply(0.75)),
                            StrokeKind::Inside,
                        );
                    }
                    Mark::Ghost(_) => {}
                }
                (label, Some(Op::Move(source, target)))
            }
        };
        let galley = painter.layout_no_wrap(label, FontId::proportional(12.0), pal::TEXT());
        let tag = Rect::from_min_size(p + vec2(14.0, 16.0), galley.size() + vec2(16.0, 8.0));
        painter.rect(tag, 4.0, pal::BG_PANEL(), Stroke::new(1.0_f32, accent), StrokeKind::Inside);
        painter.galley(tag.min + vec2(8.0, 4.0), galley, pal::TEXT());
        if down {
            ctx.request_repaint();
            return;
        }
        self.ui.panels.drag = None;
        match drop {
            Some(op) => self.apply_ops(vec![op]),
            None => self.arrangement_mut().rail_right = p.x > screen.center().x,
        }
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::Appearance;

    fn app() -> OniriApp {
        OniriApp::new(None, Appearance::default())
    }

    fn frame(a: &mut OniriApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1400.0, 900.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            a.tools_panel(ctx);
            a.dock_panels(ctx);
            a.canvas(ctx);
            a.floating_panels(ctx);
        });
    }

    fn tab_center(a: &OniriApp, panel: PanelKind) -> Pos2 {
        let arr = a.arrangement();
        let z = a.ui.panels.zones.iter().find(|z| arr.group(z.group).is_some_and(|g| g.tabs.contains(&panel))).unwrap();
        let i = arr.group(z.group).unwrap().tabs.iter().position(|p| *p == panel).unwrap();
        z.tabs[i].center()
    }

    fn button(pos: Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }
    }

    fn drag(a: &mut OniriApp, ctx: &egui::Context, from: Pos2, to: Pos2) {
        frame(a, ctx, vec![egui::Event::PointerMoved(from)]);
        frame(a, ctx, vec![button(from, true)]);
        frame(a, ctx, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        frame(a, ctx, vec![egui::Event::PointerMoved(to)]);
        frame(a, ctx, vec![button(to, false)]);
        frame(a, ctx, vec![]);
    }

    #[test]
    fn every_factory_workspace_draws_with_all_tools() {
        let mut a = app();
        let ctx = egui::Context::default();
        let names: Vec<String> = a.ui.panels.ws.profiles.iter().map(|p| p.name.clone()).collect();
        for name in names {
            a.ui.panels.ws.switch(&name);
            a.ui.panels.invalidate();
            for mode in [ToolMode::Brush, ToolMode::Fill, ToolMode::Select, ToolMode::Text] {
                a.tool_mode = mode;
                frame(&mut a, &ctx, vec![]);
                frame(&mut a, &ctx, vec![]);
            }
            for p in PanelKind::ALL {
                a.ui.panels.flyout = Some(p);
                frame(&mut a, &ctx, vec![]);
            }
            assert!(a.last_canvas_rect.width() >= CANVAS_MIN_W, "{name}: {:?}", a.last_canvas_rect);
            assert!(!a.ui.panels.ws.current().modified(), "{name}: pintar no debe modificar la disposición");
        }
    }

    #[test]
    fn dragging_a_tab_floats_and_docks_it_again() {
        let mut a = app();
        let ctx = egui::Context::default();
        frame(&mut a, &ctx, vec![]);
        frame(&mut a, &ctx, vec![]);
        // Al centro del lienzo: flota.
        let from = tab_center(&a, PanelKind::Color);
        let mid = a.last_canvas_rect.center();
        drag(&mut a, &ctx, from, mid);
        assert_eq!(a.arrangement().floating.len(), 1, "{:?}", a.arrangement());
        assert!(!a.doc.can_undo(), "arrastrar un panel no pinta");
        // Sobre la barra de pestañas de Capas: se agrupa.
        frame(&mut a, &ctx, vec![]);
        let from = tab_center(&a, PanelKind::Color);
        let onto = tab_center(&a, PanelKind::Layers);
        drag(&mut a, &ctx, from, onto + vec2(12.0, 0.0));
        let arr = a.arrangement();
        assert!(arr.floating.is_empty());
        assert_eq!(arr.right[0].groups[1].tabs, vec![PanelKind::Layers, PanelKind::Color]);
    }

    #[test]
    fn locked_workspace_ignores_drags() {
        let mut a = app();
        a.ui.panels.ws.locked = true;
        let ctx = egui::Context::default();
        frame(&mut a, &ctx, vec![]);
        frame(&mut a, &ctx, vec![]);
        let before = a.arrangement().clone();
        let from = tab_center(&a, PanelKind::Color);
        let mid = a.last_canvas_rect.center();
        drag(&mut a, &ctx, from, mid);
        assert_eq!(*a.arrangement(), before);
    }

    #[test]
    fn drop_zones() {
        let column = Rect::from_min_size(Pos2::ZERO, vec2(250.0, 600.0));
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(250.0, 300.0));
        let tab_bar = Rect::from_min_size(rect.min, vec2(250.0, TAB_H));
        let tab = Rect::from_min_size(rect.min, vec2(80.0, TAB_H));
        let zones = [Zone { group: 7, rect, tab_bar, tabs: vec![tab], place: Place::Column { side: Side::Left, index: 0, column } }];
        let canvas = Rect::from_min_max(pos2(250.0, 0.0), pos2(1000.0, 600.0));
        let arr = Workspaces::default().current().layout.clone();
        let at = |x, y| resolve_drop(&zones, &arr, canvas, Source::Panel(PanelKind::Color), pos2(x, y), Vec2::ZERO).0;
        assert_eq!(at(20.0, 10.0), Target::Tab { group: 7, index: 0 });
        assert_eq!(at(200.0, 10.0), Target::Tab { group: 7, index: 1 });
        assert_eq!(at(120.0, 40.0), Target::Split { group: 7, after: false });
        assert_eq!(at(120.0, 280.0), Target::Split { group: 7, after: true });
        assert_eq!(at(120.0, 150.0), Target::Tab { group: 7, index: usize::MAX });
        assert_eq!(at(5.0, 150.0), Target::NewColumn { side: Side::Left, at: 0 });
        assert_eq!(at(245.0, 150.0), Target::NewColumn { side: Side::Left, at: 1 });
        assert_eq!(at(260.0, 150.0), Target::NewColumn { side: Side::Left, at: arr.left.len() });
        assert_eq!(at(990.0, 150.0), Target::NewColumn { side: Side::Right, at: arr.right.len() });
        assert_eq!(at(600.0, 300.0), Target::Float { pos: [600.0, 300.0] });
    }
}
