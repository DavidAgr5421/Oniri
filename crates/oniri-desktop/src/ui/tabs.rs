//! Pestañas de documento, vistas en mosaico (horizontal/vertical) y ventanas nativas de lienzo
//! independientes para trabajar con múltiples documentos en paralelo.
//!
//! Patrón *Active-Slot Swap*: el documento activo permanece directamente en `OniriApp` para no
//! alterar ninguna herramienta; las pestañas inactivas se guardan en `Box<DocTabSnapshot>` y se
//! intercambian en O(1) sin clonar píxeles ni texturas.

use super::autosave::new_autosave_session_id;
use super::prelude::*;
use super::session::DocStamp;
use super::{
    canvas_ui, edit_menu, filters, graph_editor, layers, light_table_ui, timeline, tool_blend, tool_decoration,
    tool_gradient, tool_liquify, tool_motion, tool_ruler, tool_select, tool_shape, tool_text, tool_transform,
};
use crate::canvas_texture::CanvasTexture;
use crate::document::{FrameRange, PlaybackCache};
use crate::viewport::ViewportState;
use egui::{pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Rect, Sense, Stroke, StrokeKind, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId};
use std::path::{Path, PathBuf};
use std::time::Instant;

const TAB_BAR_H: f32 = 28.0;
const PANE_HEADER_H: f32 = 22.0;
const SPLITTER_PX: f32 = 4.0;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum CanvasLayout {
    #[default]
    Tabs,
    TileHorizontal,
    TileVertical,
}

impl CanvasLayout {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tabs => "Modo pestañas",
            Self::TileHorizontal => "Mosaico horizontal (lado a lado)",
            Self::TileVertical => "Mosaico vertical (arriba / abajo)",
        }
    }
}

pub(crate) struct DocTabSnapshot {
    pub id: u64,
    pub doc: Document,
    pub fps: u32,
    pub viewport: ViewportState,
    pub viewport_initialized: bool,
    pub last_canvas_rect: Rect,
    pub last_canvas_center: egui::Pos2,
    pub canvas_texture: CanvasTexture,
    pub playback_cache: PlaybackCache,
    pub current_path: Option<PathBuf>,
    pub doc_name: Option<String>,
    pub saved: Option<DocStamp>,
    pub autosave_session_id: String,
    pub last_autosaved: Option<DocStamp>,
    pub dirty_since: Option<Instant>,
    pub layers: layers::LayersUi,
    pub timeline: timeline::TimelineUi,
    pub light: light_table_ui::LightUi,
    pub canvas: canvas_ui::CanvasUi,
    pub edit: edit_menu::EditMenuUi,
    pub filters: filters::FiltersUi,
    pub select: tool_select::SelectUi,
    pub transform: tool_transform::TransformUi,
    pub shape: tool_shape::ShapeUi,
    pub gradient: tool_gradient::GradientUi,
    pub ruler: tool_ruler::RulerUi,
    pub liquify: tool_liquify::LiquifyUi,
    pub blend: tool_blend::BlendUi,
    pub decoration: tool_decoration::DecorationUi,
    pub text: tool_text::TextUi,
    pub motion: tool_motion::MotionUi,
    pub graph: graph_editor::GraphEditorUi,
}

pub(crate) enum TabSlot {
    Active { id: u64 },
    Inactive(Box<DocTabSnapshot>),
}

impl TabSlot {
    pub fn id(&self) -> u64 {
        match self {
            Self::Active { id } => *id,
            Self::Inactive(s) => s.id,
        }
    }
}

/// Ventana secundaria de vista de lienzo (espejo del documento activo o pestaña desacoplada).
pub(crate) struct DetachedWindow {
    pub win_id: u64,
    pub doc_id: u64,
    pub viewport: ViewportState,
    pub viewport_initialized: bool,
    pub last_rect: Rect,
    pub is_mirror_view: bool,
}

pub(crate) struct TabsUi {
    pub slots: Vec<TabSlot>,
    pub active: usize,
    pub next_id: u64,
    pub layout: CanvasLayout,
    pub split_ratio: f32,
    pub secondary_doc_id: Option<u64>,
    pub detached: Vec<DetachedWindow>,
    pub drag_tab: Option<usize>,
    /// Verdadero solo mientras la pestaña inicial no haya sido reemplazada ni creada por el usuario.
    pub pristine_startup: bool,
}

impl Default for TabsUi {
    fn default() -> Self {
        Self {
            slots: vec![TabSlot::Active { id: 1 }],
            active: 0,
            next_id: 2,
            layout: CanvasLayout::Tabs,
            split_ratio: 0.5,
            secondary_doc_id: None,
            detached: Vec::new(),
            drag_tab: None,
            pristine_startup: true,
        }
    }
}

fn same_file_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn display_title(path: Option<&Path>, doc_name: Option<&str>) -> String {
    path.and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| doc_name.filter(|s| !s.is_empty()).map(|s| s.to_string()))
        .unwrap_or_else(|| "Sin título".into())
}

fn ensure_inactive_texture(snap: &mut DocTabSnapshot, ctx: &egui::Context) {
    let (w, h) = (snap.doc.width, snap.doc.height);
    if w == 0 || h == 0 {
        return;
    }
    if snap.canvas_texture.size() != Some([w, h]) {
        snap.doc.mark_all_dirty();
        let _ = snap.doc.composite_dirty();
        snap.canvas_texture.upload(ctx, [w, h], &snap.doc.composite, [0, 0, w, h]);
    } else if let Some(r) = snap.doc.composite_dirty() {
        snap.canvas_texture.upload(ctx, [w, h], &snap.doc.composite, r);
    }
}

fn paint_close_x(p: &egui::Painter, rect: Rect, col: Color32) {
    let c = rect.center();
    let d = 3.2;
    let st = Stroke::new(1.3_f32, col);
    p.line_segment([pos2(c.x - d, c.y - d), pos2(c.x + d, c.y + d)], st);
    p.line_segment([pos2(c.x + d, c.y - d), pos2(c.x - d, c.y + d)], st);
}

fn paint_plus_glyph(p: &egui::Painter, rect: Rect, col: Color32) {
    let c = rect.center();
    let d = 4.2;
    let st = Stroke::new(1.4_f32, col);
    p.line_segment([pos2(c.x - d, c.y), pos2(c.x + d, c.y)], st);
    p.line_segment([pos2(c.x, c.y - d), pos2(c.x, c.y + d)], st);
}

fn paint_layout_icon(p: &egui::Painter, rect: Rect, layout: CanvasLayout, col: Color32) {
    let r = rect.shrink(2.5);
    let st = Stroke::new(1.2_f32, col);
    p.rect_stroke(r, 1.5, st, StrokeKind::Inside);
    match layout {
        CanvasLayout::Tabs => {
            let y = r.top() + 3.0;
            p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], st);
        }
        CanvasLayout::TileHorizontal => {
            let x = r.center().x;
            p.line_segment([pos2(x, r.top()), pos2(x, r.bottom())], st);
        }
        CanvasLayout::TileVertical => {
            let y = r.center().y;
            p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], st);
        }
    }
}

fn paint_popout_icon(p: &egui::Painter, rect: Rect, col: Color32) {
    let r = rect.shrink(2.5);
    let st = Stroke::new(1.2_f32, col);
    p.rect_stroke(Rect::from_min_max(pos2(r.left(), r.top() + 2.0), pos2(r.right() - 2.0, r.bottom())), 1.0, st, StrokeKind::Inside);
    p.line_segment([pos2(r.center().x - 1.0, r.center().y + 1.0), pos2(r.right(), r.top())], st);
    p.line_segment([pos2(r.right() - 3.5, r.top()), pos2(r.right(), r.top())], st);
    p.line_segment([pos2(r.right(), r.top()), pos2(r.right(), r.top() + 3.5)], st);
}

impl OniriApp {
    pub(crate) fn init_tabs(&mut self) {
        if self.ui.tabs.slots.is_empty() {
            let id = self.alloc_tab_id();
            self.ui.tabs.slots.push(TabSlot::Active { id });
            self.ui.tabs.active = 0;
        }
    }

    fn alloc_tab_id(&mut self) -> u64 {
        let id = self.ui.tabs.next_id;
        self.ui.tabs.next_id = self.ui.tabs.next_id.saturating_add(1);
        id
    }

    pub(crate) fn tab_count(&self) -> usize {
        self.ui.tabs.slots.len()
    }

    pub(crate) fn active_tab_index(&self) -> usize {
        self.ui.tabs.active.min(self.ui.tabs.slots.len().saturating_sub(1))
    }

    pub(crate) fn active_doc_id(&self) -> u64 {
        self.ui.tabs.slots.get(self.active_tab_index()).map_or(1, TabSlot::id)
    }

    pub(crate) fn tab_index_by_id(&self, id: u64) -> Option<usize> {
        self.ui.tabs.slots.iter().position(|s| s.id() == id)
    }

    pub(crate) fn tab_title(&self, idx: usize) -> String {
        match self.ui.tabs.slots.get(idx) {
            Some(TabSlot::Active { .. }) => display_title(self.ui.io.current_path.as_deref(), self.ui.session.doc_name.as_deref()),
            Some(TabSlot::Inactive(s)) => display_title(s.current_path.as_deref(), s.doc_name.as_deref()),
            None => "Sin título".into(),
        }
    }

    pub(crate) fn tab_title_by_id(&self, id: u64) -> String {
        self.tab_index_by_id(id).map_or_else(|| "Sin título".into(), |i| self.tab_title(i))
    }

    pub(crate) fn tab_zoom_pct(&self, idx: usize) -> f32 {
        match self.ui.tabs.slots.get(idx) {
            Some(TabSlot::Active { .. }) => self.viewport.zoom * 100.0,
            Some(TabSlot::Inactive(s)) => s.viewport.zoom * 100.0,
            None => 100.0,
        }
    }

    pub(crate) fn tab_path(&self, idx: usize) -> Option<PathBuf> {
        match self.ui.tabs.slots.get(idx) {
            Some(TabSlot::Active { .. }) => self.ui.io.current_path.clone(),
            Some(TabSlot::Inactive(s)) => s.current_path.clone(),
            None => None,
        }
    }

    pub(crate) fn tab_is_dirty(&self, idx: usize) -> bool {
        match self.ui.tabs.slots.get(idx) {
            Some(TabSlot::Active { .. }) => self.has_unsaved_changes(),
            Some(TabSlot::Inactive(s)) => match &s.saved {
                None => true,
                Some(saved) => {
                    saved.serial != s.doc.edit_serial()
                        || saved.hash != crate::io::content_hash(&s.doc, s.fps, s.doc.ranges().playback)
                }
            },
            None => false,
        }
    }

    pub(crate) fn any_tab_dirty(&self) -> bool {
        (0..self.ui.tabs.slots.len()).any(|i| self.tab_is_dirty(i))
    }

    /// Devuelve los `doc_id` con cambios sin guardar (priorizando la pestaña activa).
    pub(crate) fn dirty_tab_ids(&self) -> Vec<u64> {
        let mut out = Vec::new();
        let active = self.active_tab_index();
        if self.tab_is_dirty(active) {
            out.push(self.active_doc_id());
        }
        for (i, s) in self.ui.tabs.slots.iter().enumerate() {
            if i != active && self.tab_is_dirty(i) {
                out.push(s.id());
            }
        }
        out
    }

    pub(crate) fn all_tab_autosave_sessions(&self) -> Vec<String> {
        self.ui
            .tabs
            .slots
            .iter()
            .filter_map(|s| match s {
                TabSlot::Active { .. } => None,
                TabSlot::Inactive(snap) => Some(snap.autosave_session_id.clone()),
            })
            .collect()
    }

    pub(crate) fn record_background_tab_autosave(&mut self, sid: &str, stamp: DocStamp) {
        for s in &mut self.ui.tabs.slots {
            if let TabSlot::Inactive(snap) = s {
                if snap.autosave_session_id == sid {
                    snap.last_autosaved = Some(stamp);
                    snap.dirty_since = None;
                    return;
                }
            }
        }
    }

    pub(crate) fn is_pristine_single_tab(&self) -> bool {
        self.ui.tabs.pristine_startup
            && self.ui.tabs.slots.len() == 1
            && !self.has_unsaved_changes()
            && self.ui.io.current_path.is_none()
            && self.ui.session.doc_name.is_none()
            && self.doc.edit_serial() == 0
    }

    pub(crate) fn find_tab_by_path(&self, path: &Path) -> Option<usize> {
        self.ui.tabs.slots.iter().position(|s| match s {
            TabSlot::Active { .. } => self.ui.io.current_path.as_deref().is_some_and(|p| same_file_path(p, path)),
            TabSlot::Inactive(snap) => snap.current_path.as_deref().is_some_and(|p| same_file_path(p, path)),
        })
    }

    fn pack_active_snapshot(&mut self, id: u64) -> Box<DocTabSnapshot> {
        let (autosave_session_id, last_autosaved, dirty_since) = self.take_autosave_slot();
        let blank_doc = Document::new(16, 16);
        let doc = std::mem::replace(&mut self.doc, blank_doc);
        let saved = self.ui.session.saved_stamp();
        self.ui.session.set_saved_stamp(None);
        Box::new(DocTabSnapshot {
            id,
            doc,
            fps: self.fps,
            viewport: self.viewport.clone(),
            viewport_initialized: self.viewport_initialized,
            last_canvas_rect: self.last_canvas_rect,
            last_canvas_center: self.last_canvas_center,
            canvas_texture: std::mem::take(&mut self.canvas_texture),
            playback_cache: std::mem::take(&mut self.playback_cache),
            current_path: self.ui.io.current_path.take(),
            doc_name: self.ui.session.doc_name.take(),
            saved,
            autosave_session_id,
            last_autosaved,
            dirty_since,
            layers: std::mem::take(&mut self.ui.layers),
            timeline: std::mem::take(&mut self.ui.timeline),
            light: std::mem::take(&mut self.ui.light),
            canvas: std::mem::take(&mut self.ui.canvas),
            edit: std::mem::take(&mut self.ui.edit),
            filters: std::mem::take(&mut self.ui.filters),
            select: std::mem::take(&mut self.ui.select),
            transform: std::mem::take(&mut self.ui.transform),
            shape: std::mem::take(&mut self.ui.shape),
            gradient: std::mem::take(&mut self.ui.gradient),
            ruler: std::mem::take(&mut self.ui.ruler),
            liquify: std::mem::take(&mut self.ui.liquify),
            blend: std::mem::take(&mut self.ui.blend),
            decoration: std::mem::take(&mut self.ui.decoration),
            text: std::mem::take(&mut self.ui.text),
            motion: std::mem::take(&mut self.ui.motion),
            graph: std::mem::take(&mut self.ui.graph),
        })
    }

    fn unpack_snapshot(&mut self, snap: Box<DocTabSnapshot>) {
        let s = *snap;
        self.doc = s.doc;
        self.fps = s.fps;
        self.viewport = s.viewport;
        self.viewport_initialized = s.viewport_initialized;
        self.last_canvas_rect = s.last_canvas_rect;
        self.last_canvas_center = s.last_canvas_center;
        self.canvas_texture = s.canvas_texture;
        self.playback_cache = s.playback_cache;
        self.ui.io.current_path = s.current_path;
        self.ui.session.doc_name = s.doc_name;
        self.ui.session.set_saved_stamp(s.saved);
        self.restore_autosave_slot(s.autosave_session_id, s.last_autosaved, s.dirty_since);
        self.ui.layers = s.layers;
        self.ui.timeline = s.timeline;
        self.ui.light = s.light;
        self.ui.canvas = s.canvas;
        self.ui.edit = s.edit;
        self.ui.filters = s.filters;
        self.ui.select = s.select;
        self.ui.transform = s.transform;
        self.ui.shape = s.shape;
        self.ui.gradient = s.gradient;
        self.ui.ruler = s.ruler;
        self.ui.liquify = s.liquify;
        self.ui.blend = s.blend;
        self.ui.decoration = s.decoration;
        self.ui.text = s.text;
        self.ui.motion = s.motion;
        self.ui.graph = s.graph;
    }

    /// Abre `doc` en una nueva pestaña (o sustituye la pestaña única si está intacta y sin nombre).
    pub(super) fn open_document_in_tab(
        &mut self,
        doc: Document,
        fps: u32,
        range: FrameRange,
        path: Option<PathBuf>,
        name: Option<String>,
    ) {
        self.init_tabs();
        if self.is_pristine_single_tab() {
            self.replace_document(doc, fps, range, path, name);
            return;
        }
        self.finish_pending_edits();
        self.is_playing = false;

        let active_idx = self.active_tab_index();
        let active_id = self.ui.tabs.slots[active_idx].id();
        let prev_snap = self.pack_active_snapshot(active_id);
        self.ui.tabs.slots[active_idx] = TabSlot::Inactive(prev_snap);

        let new_id = self.alloc_tab_id();
        let new_idx = self.ui.tabs.slots.len();
        self.ui.tabs.slots.push(TabSlot::Active { id: new_id });
        self.ui.tabs.active = new_idx;
        self.restore_autosave_slot(new_autosave_session_id(), None, None);

        self.install_fresh_document(doc, fps, range, path, name);
        self.ensure_valid_secondary();
    }

    pub(crate) fn switch_tab(&mut self, target_idx: usize) {
        self.init_tabs();
        let cur_idx = self.active_tab_index();
        if target_idx == cur_idx || target_idx >= self.ui.tabs.slots.len() {
            return;
        }
        self.finish_pending_edits();
        self.is_playing = false;
        self.stroke_tracker.reset();
        self.pen_stroke = Default::default();
        self.brush_resize = None;

        let cur_id = self.ui.tabs.slots[cur_idx].id();
        let target_id = self.ui.tabs.slots[target_idx].id();
        let prev_snap = self.pack_active_snapshot(cur_id);
        let old_slot = std::mem::replace(&mut self.ui.tabs.slots[target_idx], TabSlot::Active { id: target_id });
        self.ui.tabs.slots[cur_idx] = TabSlot::Inactive(prev_snap);

        if let TabSlot::Inactive(target_snap) = old_slot {
            self.unpack_snapshot(target_snap);
        }
        self.ui.tabs.active = target_idx;
        self.ui.welcome.open = false;
        self.ui.welcome.error = None;
        self.last_playback_tick = Instant::now();
        self.ensure_valid_secondary();
        self.status_msg = format!("Pestaña activa: {}", self.tab_title(target_idx));
    }

    pub(crate) fn cycle_tab(&mut self, delta: isize) {
        let len = self.ui.tabs.slots.len();
        if len < 2 {
            return;
        }
        let cur = self.active_tab_index() as isize;
        let next = (cur + delta).rem_euclid(len as isize) as usize;
        self.switch_tab(next);
    }

    pub(crate) fn move_tab(&mut self, from: usize, to: usize) {
        let len = self.ui.tabs.slots.len();
        if from >= len || to >= len || from == to {
            return;
        }
        let active_id = self.active_doc_id();
        let item = self.ui.tabs.slots.remove(from);
        self.ui.tabs.slots.insert(to, item);
        if let Some(new_active) = self.tab_index_by_id(active_id) {
            self.ui.tabs.active = new_active;
        }
    }

    pub(super) fn close_tab_immediate(&mut self, idx: usize) {
        self.init_tabs();
        if idx >= self.ui.tabs.slots.len() {
            return;
        }
        let target_id = self.ui.tabs.slots[idx].id();
        self.ui.tabs.detached.retain(|w| w.doc_id != target_id);
        if self.ui.tabs.secondary_doc_id == Some(target_id) {
            self.ui.tabs.secondary_doc_id = None;
        }

        if self.ui.tabs.slots.len() == 1 {
            self.clear_session_autosave();
            self.replace_document(Document::new(1920, 1080), 12, FrameRange::new(1, 24), None, None);
            self.ui.tabs.pristine_startup = true;
            self.ui.tabs.layout = CanvasLayout::Tabs;
            self.open_welcome();
            return;
        }

        let cur = self.active_tab_index();
        if idx == cur {
            let next = if idx > 0 { idx - 1 } else { 1 };
            self.switch_tab(next);
            let old_sid = self.current_autosave_session_id();
            if let Some(remove_idx) = self.tab_index_by_id(target_id) {
                let removed = self.ui.tabs.slots.remove(remove_idx);
                if let TabSlot::Inactive(snap) = removed {
                    self.remove_autosave_session(&snap.autosave_session_id);
                } else {
                    self.remove_autosave_session(&old_sid);
                }
                if remove_idx < self.ui.tabs.active {
                    self.ui.tabs.active -= 1;
                }
            }
        } else {
            let removed = self.ui.tabs.slots.remove(idx);
            if let TabSlot::Inactive(snap) = removed {
                self.remove_autosave_session(&snap.autosave_session_id);
            }
            if idx < self.ui.tabs.active {
                self.ui.tabs.active -= 1;
            }
        }

        if self.ui.tabs.slots.len() < 2 {
            self.ui.tabs.layout = CanvasLayout::Tabs;
            self.ui.tabs.secondary_doc_id = None;
        } else {
            self.ensure_valid_secondary();
        }
    }

    fn ensure_valid_secondary(&mut self) {
        if self.ui.tabs.slots.len() < 2 {
            self.ui.tabs.secondary_doc_id = None;
            return;
        }
        let active_id = self.active_doc_id();
        let valid = self
            .ui
            .tabs
            .secondary_doc_id
            .is_some_and(|id| id != active_id && self.tab_index_by_id(id).is_some());
        if !valid {
            self.ui.tabs.secondary_doc_id = self
                .ui
                .tabs
                .slots
                .iter()
                .map(TabSlot::id)
                .find(|&id| id != active_id);
        }
    }

    pub(crate) fn set_canvas_layout(&mut self, layout: CanvasLayout) {
        if layout != CanvasLayout::Tabs && self.ui.tabs.slots.len() < 2 {
            self.status_msg = "Abre al menos dos archivos para usar vista en mosaico".into();
            return;
        }
        self.ui.tabs.layout = layout;
        if layout != CanvasLayout::Tabs {
            self.ensure_valid_secondary();
        }
    }

    pub(crate) fn open_detached_window(&mut self, doc_id: u64, is_mirror_view: bool) {
        if self.tab_index_by_id(doc_id).is_none() {
            return;
        }
        let win_id = self.alloc_tab_id();
        self.ui.tabs.detached.push(DetachedWindow {
            win_id,
            doc_id,
            viewport: ViewportState::default(),
            viewport_initialized: false,
            last_rect: Rect::NOTHING,
            is_mirror_view,
        });
        let title = self.tab_title_by_id(doc_id);
        self.status_msg = if is_mirror_view {
            format!("Nueva ventana de vista abierta: {title}")
        } else {
            format!("Ventana flotante abierta: {title}")
        };
    }

    /// Lanza una nueva instancia independiente de Oniri (`--new-window`), opcionalmente con un archivo.
    pub(crate) fn spawn_new_app_window(&mut self, path: Option<&Path>) {
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                self.status_msg = format!("No se pudo obtener el ejecutable de Oniri: {e}");
                return;
            }
        };
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--new-window");
        if let Some(p) = path {
            cmd.arg(p);
        }
        match cmd.spawn() {
            Ok(_) => {
                self.status_msg = match path {
                    Some(p) => format!("Abriendo en ventana nueva: {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                    None => "Nueva ventana de Oniri iniciada".into(),
                };
            }
            Err(e) => {
                self.status_msg = format!("No se pudo abrir nueva ventana: {e}");
            }
        }
    }

    // ----- Barra de pestañas de documento -----------------------------------

    pub(crate) fn doc_tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut switch_to: Option<usize> = None;
        let mut close_idx: Option<usize> = None;
        let mut close_others: Option<usize> = None;
        let mut close_all = false;
        let mut move_req: Option<(usize, usize)> = None;
        let mut open_new = false;
        let mut open_mirror: Option<u64> = None;
        let mut open_float: Option<u64> = None;
        let mut spawn_win: Option<Option<PathBuf>> = None;
        let mut tile_with: Option<(CanvasLayout, Option<u64>)> = None;

        let tab_count = self.ui.tabs.slots.len();
        let active = self.active_tab_index();
        let cur_layout = self.ui.tabs.layout;
        let active_id = self.active_doc_id();
        let metas: Vec<(u64, String, bool, f32, Option<PathBuf>)> = (0..tab_count)
            .map(|i| (self.ui.tabs.slots[i].id(), self.tab_title(i), self.tab_is_dirty(i), self.tab_zoom_pct(i), self.tab_path(i)))
            .collect();

        let right_controls_w = if tab_count >= 2 { 104.0 } else { 28.0 };
        let mut tab_rects: Vec<Rect> = Vec::with_capacity(tab_count);
        let mut drag_started_idx: Option<usize> = None;

        let bar_frame = egui::Frame::NONE
            .fill(pal::BG_DEEP())
            .inner_margin(egui::Margin::symmetric(4, 2))
            .stroke(Stroke::new(1.0_f32, pal::BORDER()));

        egui::TopBottomPanel::top("oniri_doc_tab_bar")
            .exact_height(TAB_BAR_H)
            .frame(bar_frame)
            .show_inside(ui, |ui| {
                // Controles de disposición alineados a la derecha (se reservan primero).
                egui::SidePanel::right("oniri_doc_tab_actions")
                    .exact_width(right_controls_w)
                    .resizable(false)
                    .frame(egui::Frame::NONE)
                    .show_inside(ui, |ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let (pop_r, pop_resp) = ui.allocate_exact_size(vec2(22.0, 20.0), Sense::click());
                            if pop_resp.hovered() {
                                ui.painter().rect_filled(pop_r, 3.0, pal::BG_HOVER());
                            }
                            paint_popout_icon(ui.painter(), pop_r, if pop_resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() });
                            if pop_resp.on_hover_text("Nueva ventana de vista del lienzo activo").clicked() {
                                open_mirror = Some(active_id);
                            }
                            if tab_count >= 2 {
                                for layout in [CanvasLayout::TileVertical, CanvasLayout::TileHorizontal, CanvasLayout::Tabs] {
                                    let on = cur_layout == layout;
                                    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 20.0), Sense::click());
                                    if on {
                                        ui.painter().rect_filled(r, 3.0, pal::ACTIVE_FILL());
                                    } else if resp.hovered() {
                                        ui.painter().rect_filled(r, 3.0, pal::BG_HOVER());
                                    }
                                    paint_layout_icon(ui.painter(), r, layout, if on || resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() });
                                    if resp.on_hover_text(layout.label()).clicked() {
                                        tile_with = Some((layout, None));
                                    }
                                }
                            }
                        });
                    });

                // Pestañas desplazables horizontalmente ocupando todo el espacio restante.
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show_inside(ui, |ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("doc_tab_scroll")
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                            .show(ui, |ui| {
                                ui.horizontal_centered(|ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    let tab_h = (TAB_BAR_H - 5.0).max(20.0);
                                    for (i, (id, title, dirty, zoom, path)) in metas.iter().enumerate() {
                                        let is_active = i == active;
                                        let dot = if *dirty { "• " } else { "" };
                                        let label = format!("{dot}{title}");
                                        let short_label: String = if label.chars().count() > 26 {
                                            format!("{}…", label.chars().take(25).collect::<String>())
                                        } else {
                                            label
                                        };
                                        let text_w = (short_label.chars().count() as f32 * 6.5).clamp(58.0, 174.0);
                                        let zoom_txt = format!("{zoom:.0}%");
                                        let show_zoom = text_w < 130.0;
                                        let tab_w = text_w + if show_zoom { 56.0 } else { 30.0 };
                                        let (rect, resp) = ui.allocate_exact_size(vec2(tab_w, tab_h), Sense::click_and_drag());
                                        tab_rects.push(rect);

                                        let bg = if is_active {
                                            pal::BG_PANEL()
                                        } else if resp.hovered() {
                                            pal::BG_HOVER()
                                        } else {
                                            pal::BG_LIST()
                                        };
                                        let border = if is_active {
                                            pal::ACTIVE_BORDER().gamma_multiply(0.55)
                                        } else {
                                            pal::BORDER()
                                        };
                                        let radius = CornerRadius::same(4);
                                        let p = ui.painter();
                                        p.rect_filled(rect, radius, bg);
                                        p.rect_stroke(rect, radius, Stroke::new(1.0_f32, border), StrokeKind::Inside);
                                        if is_active {
                                            p.line_segment(
                                                [pos2(rect.left() + 2.0, rect.top() + 1.0), pos2(rect.right() - 2.0, rect.top() + 1.0)],
                                                Stroke::new(2.0_f32, pal::ACTIVE_BORDER()),
                                            );
                                        }

                                        let fg = if is_active { pal::TEXT() } else { pal::TEXT_DIM() };
                                        let title_max_x = rect.right() - if show_zoom { 54.0 } else { 22.0 };
                                        let title_clip = Rect::from_min_max(
                                            pos2(rect.left() + 4.0, rect.top()),
                                            pos2(title_max_x.max(rect.left() + 8.0), rect.bottom()),
                                        );
                                        p.with_clip_rect(title_clip).text(
                                            pos2(rect.left() + 8.0, rect.center().y),
                                            Align2::LEFT_CENTER,
                                            &short_label,
                                            FontId::proportional(11.0),
                                            fg,
                                        );
                                        if show_zoom {
                                            p.text(
                                                pos2(rect.right() - 24.0, rect.center().y),
                                                Align2::RIGHT_CENTER,
                                                &zoom_txt,
                                                FontId::monospace(9.5),
                                                pal::TEXT_DIM().gamma_multiply(0.8),
                                            );
                                        }

                                        let close_rect = Rect::from_center_size(pos2(rect.right() - 11.0, rect.center().y), vec2(15.0, 15.0));
                                        let close_id = Id::new(("doc_tab_close", *id));
                                        let cresp = ui.interact(close_rect, close_id, Sense::click());
                                        if cresp.hovered() {
                                            p.rect_filled(close_rect, 3.0, pal::BG_WIDGET());
                                        }
                                        paint_close_x(p, close_rect, if cresp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() });

                                        if cresp.on_hover_text("Cerrar pestaña (Ctrl+W)").clicked() {
                                            close_idx = Some(i);
                                        } else if resp.middle_clicked() {
                                            close_idx = Some(i);
                                        } else if resp.clicked() {
                                            switch_to = Some(i);
                                        }

                                        if resp.drag_started() {
                                            drag_started_idx = Some(i);
                                        }

                                        resp.context_menu(|ui| {
                                            ui.set_min_width(220.0);
                                            if ui.button("Nueva ventana de vista (2º monitor)").clicked() {
                                                open_mirror = Some(*id);
                                                ui.close_menu();
                                            }
                                            if ui.button("Desacoplar en ventana flotante").clicked() {
                                                open_float = Some(*id);
                                                ui.close_menu();
                                            }
                                            if ui.button("Abrir en nueva ventana de Oniri").clicked() {
                                                spawn_win = Some(path.clone());
                                                ui.close_menu();
                                            }
                                            ui.separator();
                                            if ui.add_enabled(tab_count >= 2, egui::Button::new("Mosaico lado a lado")).clicked() {
                                                tile_with = Some((CanvasLayout::TileHorizontal, Some(*id)));
                                                ui.close_menu();
                                            }
                                            ui.separator();
                                            if ui.button("Cerrar pestaña").clicked() {
                                                close_idx = Some(i);
                                                ui.close_menu();
                                            }
                                            if ui.add_enabled(tab_count >= 2, egui::Button::new("Cerrar otras pestañas")).clicked() {
                                                close_others = Some(i);
                                                ui.close_menu();
                                            }
                                            if ui.button("Cerrar todas las pestañas").clicked() {
                                                close_all = true;
                                                ui.close_menu();
                                            }
                                        });
                                    }

                                    // Botón "+" para abrir nuevo documento en otra pestaña.
                                    let (plus_rect, plus_resp) = ui.allocate_exact_size(vec2(24.0, tab_h), Sense::click());
                                    if plus_resp.hovered() {
                                        ui.painter().rect_filled(plus_rect.shrink(2.0), 3.0, pal::BG_HOVER());
                                    }
                                    paint_plus_glyph(ui.painter(), plus_rect, if plus_resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() });
                                    if plus_resp.on_hover_text("Nuevo documento en pestaña (Ctrl+N)").clicked() {
                                        open_new = true;
                                    }
                                });
                            });
                    });
            });

        if let Some(i) = drag_started_idx {
            self.ui.tabs.drag_tab = Some(i);
        }

        // Reordenamiento de pestañas por arrastre horizontal.
        if let Some(drag_from) = self.ui.tabs.drag_tab {
            if ui.input(|i| i.pointer.any_released()) {
                if let Some(pp) = ui.input(|i| i.pointer.latest_pos()) {
                    if let Some(to) = tab_rects.iter().position(|r| pp.x >= r.left() && pp.x <= r.right()) {
                        if to != drag_from {
                            move_req = Some((drag_from, to));
                        }
                    }
                }
                self.ui.tabs.drag_tab = None;
            } else {
                ui.ctx().request_repaint();
            }
        }

        if let Some((from, to)) = move_req {
            self.move_tab(from, to);
        }
        if let Some(i) = switch_to {
            self.switch_tab(i);
        }
        if let Some((layout, sec)) = tile_with {
            if let Some(id) = sec {
                if id != self.active_doc_id() {
                    self.ui.tabs.secondary_doc_id = Some(id);
                }
            }
            self.set_canvas_layout(layout);
        }
        if let Some(id) = open_mirror {
            self.open_detached_window(id, true);
        }
        if let Some(id) = open_float {
            self.open_detached_window(id, false);
        }
        if let Some(p) = spawn_win {
            self.spawn_new_app_window(p.as_deref());
        }
        if open_new {
            self.open_new_doc_dialog();
        }
        if let Some(i) = close_idx {
            self.request_close_tab(i);
        } else if let Some(keep) = close_others {
            self.request_close_other_tabs(keep);
        } else if close_all {
            self.request_close_all_tabs();
        }
    }

    // ----- Mosaico de lienzos (split view) ----------------------------------

    pub(crate) fn paint_canvas_workspace(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        if self.ui.tabs.layout == CanvasLayout::Tabs || self.ui.tabs.slots.len() < 2 {
            self.paint_active_canvas(ctx, ui);
            return;
        }
        self.ensure_valid_secondary();
        let Some(sec_id) = self.ui.tabs.secondary_doc_id else {
            self.paint_active_canvas(ctx, ui);
            return;
        };
        let Some(sec_idx) = self.tab_index_by_id(sec_id) else {
            self.paint_active_canvas(ctx, ui);
            return;
        };
        if sec_idx == self.active_tab_index() {
            self.paint_active_canvas(ctx, ui);
            return;
        }

        let total = ui.available_rect_before_wrap();
        let horiz = self.ui.tabs.layout == CanvasLayout::TileHorizontal;
        let ratio = self.ui.tabs.split_ratio.clamp(0.2, 0.8);

        let (rect_a, split_rect, rect_b) = if horiz {
            let aw = ((total.width() - SPLITTER_PX) * ratio).max(80.0);
            let a = Rect::from_min_max(total.min, pos2(total.left() + aw, total.bottom()));
            let sp = Rect::from_min_max(pos2(a.right(), total.top()), pos2(a.right() + SPLITTER_PX, total.bottom()));
            let b = Rect::from_min_max(pos2(sp.right(), total.top()), total.max);
            (a, sp, b)
        } else {
            let ah = ((total.height() - SPLITTER_PX) * ratio).max(80.0);
            let a = Rect::from_min_max(total.min, pos2(total.right(), total.top() + ah));
            let sp = Rect::from_min_max(pos2(total.left(), a.bottom()), pos2(total.right(), a.bottom() + SPLITTER_PX));
            let b = Rect::from_min_max(pos2(total.left(), sp.bottom()), total.max);
            (a, sp, b)
        };

        // Divisor arrastrable.
        let sp_resp = ui.interact(split_rect, Id::new("oniri_canvas_splitter"), Sense::drag());
        if sp_resp.dragged() {
            let delta = sp_resp.drag_delta();
            let nr = if horiz {
                ratio + delta.x / (total.width() - SPLITTER_PX).max(1.0)
            } else {
                ratio + delta.y / (total.height() - SPLITTER_PX).max(1.0)
            };
            self.ui.tabs.split_ratio = nr.clamp(0.2, 0.8);
        }
        if sp_resp.hovered() || sp_resp.dragged() {
            ctx.set_cursor_icon(if horiz { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical });
        }
        ui.painter().rect_filled(
            split_rect,
            0.0,
            if sp_resp.hovered() || sp_resp.dragged() { pal::ACTIVE_BORDER() } else { pal::BORDER() },
        );

        // Panel A (documento activo).
        let hdr_a = Rect::from_min_size(rect_a.min, vec2(rect_a.width(), PANE_HEADER_H));
        let body_a = Rect::from_min_max(pos2(rect_a.left(), hdr_a.bottom()), rect_a.max);
        let active_title = self.tab_title(self.active_tab_index());
        let active_dirty = if self.has_unsaved_changes() { "• " } else { "" };
        let active_zoom = self.viewport.zoom * 100.0;
        let mut close_tile = false;

        ui.painter().rect_filled(hdr_a, 0.0, pal::BG_PANEL());
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(hdr_a), |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(format!("{active_dirty}{active_title}")).strong().size(11.0).color(pal::TEXT()));
                ui.label(egui::RichText::new(format!("{active_zoom:.0}%")).monospace().size(10.0).color(pal::TEXT_DIM()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    let (cr, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                    paint_close_x(ui.painter(), cr, if resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() });
                    if resp.on_hover_text("Salir del modo mosaico").clicked() {
                        close_tile = true;
                    }
                });
            });
        });
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body_a), |ui| {
            self.paint_active_canvas(ctx, ui);
        });
        ui.painter().rect_stroke(rect_a.shrink(0.75), 0.0, Stroke::new(1.5_f32, pal::ACTIVE_BORDER()), StrokeKind::Inside);

        // Panel B (documento secundario inactivo, interactivo para navegación y activación).
        let hdr_b = Rect::from_min_size(rect_b.min, vec2(rect_b.width(), PANE_HEADER_H));
        let body_b = Rect::from_min_max(pos2(rect_b.left(), hdr_b.bottom()), rect_b.max);
        let active_id = self.active_doc_id();
        let choices: Vec<(u64, String)> = self
            .ui
            .tabs
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.id() != active_id)
            .map(|(i, s)| (s.id(), self.tab_title(i)))
            .collect();
        let mut pick_sec: Option<u64> = None;
        let mut activate_sec = false;
        let mut popout_sec = false;
        let sec_title = self.tab_title(sec_idx);
        let sec_zoom = self.tab_zoom_pct(sec_idx);
        let nav = self.controls.nav;

        ui.painter().rect_filled(hdr_b, 0.0, pal::BG_LIST());
        ui.allocate_new_ui(egui::UiBuilder::new().max_rect(hdr_b), |ui| {
            ui.horizontal_centered(|ui| {
                ui.add_space(6.0);
                if choices.len() > 1 {
                    egui::ComboBox::from_id_salt("tile_sec_picker")
                        .selected_text(egui::RichText::new(&sec_title).size(11.0))
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for (cid, cname) in &choices {
                                if ui.selectable_label(*cid == sec_id, cname).clicked() {
                                    pick_sec = Some(*cid);
                                }
                            }
                        });
                } else {
                    ui.label(egui::RichText::new(&sec_title).size(11.0).color(pal::TEXT_DIM()));
                }
                ui.label(egui::RichText::new(format!("{sec_zoom:.0}%")).monospace().size(10.0).color(pal::TEXT_DIM()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    let (cr, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                    paint_close_x(ui.painter(), cr, if resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() });
                    if resp.on_hover_text("Salir del modo mosaico").clicked() {
                        close_tile = true;
                    }
                    let (pr, presp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                    paint_popout_icon(ui.painter(), pr, if presp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() });
                    if presp.on_hover_text("Desacoplar en ventana flotante").clicked() {
                        popout_sec = true;
                    }
                    if ui.small_button("Activar").clicked() {
                        activate_sec = true;
                    }
                });
            });
        });

        let hand = self.hand_held(ctx);
        if let Some(TabSlot::Inactive(snap)) = self.ui.tabs.slots.get_mut(sec_idx) {
            ensure_inactive_texture(snap, ctx);
            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(body_b), |ui| {
                let (resp, painter) = ui.allocate_painter(body_b.size(), Sense::click_and_drag());
                painter.rect_filled(body_b, 0.0, pal::BG_DEEP());
                let (dw, dh) = (snap.doc.width as f32, snap.doc.height as f32);
                let center = body_b.center();
                let stable = body_b == snap.last_canvas_rect;
                snap.last_canvas_rect = body_b;
                if !snap.viewport_initialized && stable && body_b.width() > 10.0 && body_b.height() > 10.0 {
                    snap.viewport.fit_to_rect(body_b, dw, dh);
                    snap.viewport_initialized = true;
                }
                snap.viewport.handle_navigation(ui, &resp, center, hand, nav);
                let vp = snap.viewport.clone();
                snap.canvas_texture.paint(&painter, |p| vp.doc_to_screen(p, center, dw, dh));
                let corners = [
                    vp.doc_to_screen(pos2(0.0, 0.0), center, dw, dh),
                    vp.doc_to_screen(pos2(dw, 0.0), center, dw, dh),
                    vp.doc_to_screen(pos2(dw, dh), center, dw, dh),
                    vp.doc_to_screen(pos2(0.0, dh), center, dw, dh),
                ];
                painter.add(egui::Shape::closed_line(corners.to_vec(), Stroke::new(1.0_f32, pal::BORDER())));
                if resp.clicked() {
                    activate_sec = true;
                }
            });
        }
        ui.painter().rect_stroke(rect_b.shrink(0.5), 0.0, Stroke::new(1.0_f32, pal::BORDER()), StrokeKind::Inside);

        if let Some(cid) = pick_sec {
            self.ui.tabs.secondary_doc_id = Some(cid);
        }
        if popout_sec {
            self.open_detached_window(sec_id, false);
        }
        if close_tile {
            self.ui.tabs.layout = CanvasLayout::Tabs;
        }
        if activate_sec {
            self.switch_tab(sec_idx);
        }
    }

    // ----- Ventanas nativas de vista / desacopladas -------------------------

    pub(crate) fn detached_doc_windows(&mut self, ctx: &egui::Context) {
        if self.ui.tabs.detached.is_empty() {
            return;
        }
        let windows = std::mem::take(&mut self.ui.tabs.detached);
        let mut keep_windows = Vec::with_capacity(windows.len());
        let mut activate_doc_id: Option<u64> = None;
        let nav = self.controls.nav;
        let active_id = self.active_doc_id();

        for mut win in windows {
            let Some(idx) = self.tab_index_by_id(win.doc_id) else {
                continue;
            };
            let title = self.tab_title(idx);
            let is_active = win.doc_id == active_id;
            let dirty = if self.tab_is_dirty(idx) { "• " } else { "" };
            let win_title = if win.is_mirror_view {
                format!("{dirty}{title} — Vista secundaria · Oniri")
            } else {
                format!("{dirty}{title} · Oniri")
            };
            let vid = ViewportId::from_hash_of(("oniri_doc_viewport", win.win_id));
            let builder = ViewportBuilder::default()
                .with_title(&win_title)
                .with_inner_size([960.0, 680.0])
                .with_min_inner_size([360.0, 260.0])
                .with_decorations(true);

            let mut keep = true;
            let mut req_activate = false;
            let mut req_dock = false;

            ctx.show_viewport_immediate(vid, builder, |vctx, class| {
                if vctx.input(|i| i.viewport().close_requested()) {
                    keep = false;
                    return;
                }
                let mut render_body = |ui: &mut egui::Ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{dirty}{title}")).strong().size(11.5).color(pal::TEXT()));
                        ui.label(egui::RichText::new(format!("{:.0}%", win.viewport.zoom * 100.0)).monospace().size(10.5).color(pal::TEXT_DIM()));
                        if ui.small_button("Ajustar").clicked() {
                            win.viewport_initialized = false;
                        }
                        if ui.small_button(if win.viewport.flip_x { "Voltear H ✓" } else { "Voltear H" }).clicked() {
                            win.viewport.flip_x = !win.viewport.flip_x;
                        }
                        if !is_active && ui.small_button("Activar en principal").clicked() {
                            req_activate = true;
                        }
                        if ui.small_button("Acoplar").clicked() {
                            req_dock = true;
                        }
                    });
                    ui.separator();
                    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
                    let rect = resp.rect;
                    painter.rect_filled(rect, 0.0, pal::BG_DEEP());
                    let center = rect.center();
                    let (dw, dh) = if is_active {
                        (self.doc.width as f32, self.doc.height as f32)
                    } else if let Some(TabSlot::Inactive(snap)) = self.ui.tabs.slots.get(idx) {
                        (snap.doc.width as f32, snap.doc.height as f32)
                    } else {
                        return;
                    };
                    let stable = rect == win.last_rect;
                    win.last_rect = rect;
                    if !win.viewport_initialized && stable && rect.width() > 10.0 && rect.height() > 10.0 {
                        win.viewport.fit_to_rect(rect, dw, dh);
                        win.viewport_initialized = true;
                    }
                    win.viewport.handle_navigation(ui, &resp, center, false, nav);
                    let vp = win.viewport.clone();
                    if is_active {
                        self.canvas_texture.paint(&painter, |p| vp.doc_to_screen(p, center, dw, dh));
                    } else if let Some(TabSlot::Inactive(snap)) = self.ui.tabs.slots.get_mut(idx) {
                        ensure_inactive_texture(snap, vctx);
                        snap.canvas_texture.paint(&painter, |p| vp.doc_to_screen(p, center, dw, dh));
                    }
                    let corners = [
                        vp.doc_to_screen(pos2(0.0, 0.0), center, dw, dh),
                        vp.doc_to_screen(pos2(dw, 0.0), center, dw, dh),
                        vp.doc_to_screen(pos2(dw, dh), center, dw, dh),
                        vp.doc_to_screen(pos2(0.0, dh), center, dw, dh),
                    ];
                    painter.add(egui::Shape::closed_line(corners.to_vec(), Stroke::new(1.0_f32, pal::BORDER())));
                    if !is_active && resp.double_clicked() {
                        req_activate = true;
                    }
                };

                if class == ViewportClass::Embedded {
                    let mut open = keep;
                    egui::Window::new(&win_title)
                        .id(Id::new(("oniri_doc_embedded", win.win_id)))
                        .open(&mut open)
                        .default_size([560.0, 400.0])
                        .show(vctx, |ui| render_body(ui));
                    if !open {
                        keep = false;
                    }
                } else {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE.fill(pal::BG_PANEL()).inner_margin(egui::Margin::same(6)))
                        .show(vctx, |ui| render_body(ui));
                    if !keep {
                        vctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
            });

            if req_activate {
                activate_doc_id = Some(win.doc_id);
            }
            if req_dock {
                activate_doc_id = Some(win.doc_id);
                keep = false;
            }
            if keep {
                keep_windows.push(win);
            }
        }

        self.ui.tabs.detached = keep_windows;
        if let Some(id) = activate_doc_id {
            if let Some(i) = self.tab_index_by_id(id) {
                self.switch_tab(i);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> OniriApp {
        let mut a = OniriApp::new(None, crate::appearance::Appearance::default());
        a.init_tabs();
        a
    }

    fn paint(a: &mut OniriApp) {
        a.stroke_begin(pos2(40.0, 40.0), 1.0);
        a.stroke_move(pos2(80.0, 60.0), 1.0, false);
        a.stroke_end();
    }

    #[test]
    fn open_switch_cycle_move_and_close_tabs() {
        let mut a = app();
        assert_eq!(a.tab_count(), 1);
        paint(&mut a);
        assert!(a.tab_is_dirty(0));

        // Abrir segundo documento en pestaña nueva conserva el primero sucio y separado.
        a.open_document_in_tab(Document::new(64, 48), 24, FrameRange::new(1, 12), None, Some("Dos".into()));
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.active_tab_index(), 1);
        assert_eq!(a.tab_title(1), "Dos");
        assert!(a.tab_is_dirty(0));
        assert!(!a.tab_is_dirty(1));

        // Tercer documento y cambio de pestaña preservan dimensiones, fps y cambios.
        a.open_document_in_tab(Document::new(128, 96), 30, FrameRange::new(1, 6), None, Some("Tres".into()));
        assert_eq!(a.tab_count(), 3);
        a.cycle_tab(1);
        assert_eq!(a.active_tab_index(), 0);
        assert_eq!(a.doc.width, 1920);
        assert!(a.doc.can_undo());

        a.cycle_tab(-1);
        assert_eq!(a.active_tab_index(), 2);
        assert_eq!((a.doc.width, a.doc.height, a.fps), (128, 96, 30));

        // Reordenar pestañas mantiene apuntando al documento activo.
        let active_id = a.active_doc_id();
        a.move_tab(2, 0);
        assert_eq!(a.active_doc_id(), active_id);
        assert_eq!(a.active_tab_index(), 0);
        assert_eq!(a.tab_title(0), "Tres");

        // Cerrar una pestaña inactiva conserva el activo y vuelve a Tabs si queda 1.
        a.set_canvas_layout(CanvasLayout::TileHorizontal);
        a.close_tab_immediate(2);
        assert_eq!(a.tab_count(), 2);
        assert_eq!(a.active_doc_id(), active_id);
        a.close_tab_immediate(1);
        assert_eq!(a.tab_count(), 1);
        assert_eq!(a.ui.tabs.layout, CanvasLayout::Tabs);
    }

    #[test]
    fn pristine_single_tab_is_replaced_in_place() {
        let mut a = app();
        assert!(a.is_pristine_single_tab());
        a.open_document_in_tab(Document::new(320, 240), 24, FrameRange::new(1, 10), None, Some("Unico".into()));
        assert_eq!(a.tab_count(), 1);
        assert_eq!((a.doc.width, a.doc.height), (320, 240));
        assert_eq!(a.tab_title(0), "Unico");
    }

    #[test]
    fn detached_viewport_renders_in_embedded_headless_ctx() {
        let mut a = app();
        let id = a.active_doc_id();
        a.open_detached_window(id, true);
        assert_eq!(a.ui.tabs.detached.len(), 1);
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| a.detached_doc_windows(ctx));
        assert_eq!(a.ui.tabs.detached.len(), 1);
        a.close_tab_immediate(0);
        assert!(a.ui.tabs.detached.is_empty());
    }

    #[test]
    fn unnamed_new_doc_is_not_overwritten_by_second_open() {
        let mut a = app();
        a.open_document_in_tab(Document::new(320, 240), 24, FrameRange::new(1, 10), None, None);
        assert_eq!(a.tab_count(), 1);
        assert!(!a.ui.tabs.pristine_startup);
        a.open_document_in_tab(Document::new(640, 480), 24, FrameRange::new(1, 10), None, None);
        assert_eq!(a.tab_count(), 2);
    }

    #[test]
    fn doc_tab_bar_renders_two_tabs_cleanly() {
        let mut a = app();
        a.open_document_in_tab(Document::new(320, 240), 24, FrameRange::new(1, 10), None, Some("Primero".into()));
        a.open_document_in_tab(Document::new(640, 480), 24, FrameRange::new(1, 10), None, Some("Segundo".into()));
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 720.0)));
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
                a.doc_tab_bar(ui);
                a.paint_canvas_workspace(ctx, ui);
            });
        });
        assert_eq!(a.tab_count(), 2);
    }
}
