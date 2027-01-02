//! Panel de capas (derecha). Especificación: crates/oniri-desktop/UI_SPEC.md
#![allow(unused_imports)]
use super::prelude::*;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

const THUMB_REFRESH: Duration = Duration::from_millis(200);
/// Sangría por nivel de carpeta (px).
const INDENT: f32 = 14.0;

/// Dónde cae una fila arrastrada respecto a la fila bajo el puntero.
#[derive(Clone, Copy, PartialEq, Debug)]
enum DropZone {
    Above,
    Below,
    Into,
}

/// Miniatura cacheada de una capa.
struct Thumb {
    tex: egui::TextureHandle,
    revision: u64,
    frame: i32,
    at: Instant,
}

#[derive(Default)]
pub(crate) struct LayersUi {
    thumbs: HashMap<u32, Thumb>,
    /// Renombrado en curso: (id de capa, texto).
    rename: Option<(u32, String)>,
    rename_focus: bool,
    /// Carpetas de animación colapsadas (por id de capa); por defecto están expandidas.
    collapsed: HashSet<u32>,
    /// Miniaturas de máscaras (por id de capa), cacheadas igual que las de capas.
    mask_thumbs: HashMap<u32, Thumb>,
    /// Id de la capa que se está arrastrando (reordenar / meter en carpeta).
    drag: Option<u32>,
    /// Miniaturas de cels: (id de capa, id de cel).
    cel_thumbs: HashMap<(u32, u32), Thumb>,
    /// Renombrado de cel en curso: (id de capa, id de cel, texto).
    cel_rename: Option<(u32, u32, String)>,
}

/// Acciones diferidas (se aplican tras pintar la lista).
enum Act {
    /// Activa la capa (si cambia de capa, sale de la edición de máscara).
    Select(usize),
    /// Clic en la capa: activa y edita sus píxeles.
    SelectLayer(usize),
    /// Clic en la miniatura de máscara: activa y edita la máscara.
    SelectMask(usize),
    ToggleMaskEnabled(usize),
    ToggleExpand(usize),
    NewFolder,
    Group,
    Ungroup(usize),
    MoveOut(usize),
    MergeFolder(usize),
    MaskAdd,
    MaskSel,
    MaskApply,
    MaskDelete,
    MaskEnable(bool),
    MaskInvert,
    SetEditMask(bool),
    /// Arrastrar: (capa origen, fila destino, zona).
    Drop(usize, usize, DropZone),
    ToggleVis(usize),
    Duplicate,
    /// Rasteriza la capa de texto activa.
    Rasterize,
    MergeDown,
    Clear,
    Delete,
    Tag(usize, Option<[u8; 3]>),
    Rename(usize, String),
    NewCel,
    /// Selecciona la carpeta y salta a un frame.
    SelectGoto(usize, Option<i32>),
    CelExpose(usize, u32),
    CelCopy(usize, i32),
    CelDelete(usize, u32),
    CelRename(usize, u32, String),
    PasteToCel(usize),
    PasteNewCel(usize),
    ImportImageToCel(usize),
    SetMotionParent(u32, Option<u32>),
}

const TAGS: [(&str, [u8; 3]); 6] = [
    ("Rojo", [0xF4, 0x8F, 0xB1]),
    ("Naranja", [0xFD, 0xBA, 0x8C]),
    ("Amarillo", [0xFD, 0xE6, 0x8A]),
    ("Verde", [0x86, 0xEF, 0xAC]),
    ("Azul", [0x93, 0xC5, 0xFD]),
    ("Violeta", [0xC4, 0xB5, 0xFD]),
];

/// Botón 22x22 con icono; `on` = estado activado (ACTIVE_FILL).
fn mini_btn(ui: &mut egui::Ui, icon: Icon, on: bool, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    let enabled = ui.is_enabled();
    if ui.is_rect_visible(rect) {
        let (bg, fg) = if on {
            (pal::ACTIVE_FILL(), pal::TEXT())
        } else if resp.hovered() {
            (pal::BG_HOVER(), pal::TEXT())
        } else {
            (egui::Color32::TRANSPARENT, pal::TEXT_DIM())
        };
        if bg != egui::Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 4.0, bg);
        }
        let fg = if enabled { fg } else { fg.gamma_multiply(0.4) };
        theme::paint_icon(ui.painter(), egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0)), icon, fg);
    }
    if enabled { resp.on_hover_text(tip) } else { resp.on_disabled_hover_text(tip) }
}

/// Salta de fila si no cabe otro botón: los `add_enabled_ui` no se ajustan solos y
/// ensancharían el panel.
fn wrap_if_full(ui: &mut egui::Ui) {
    if ui.available_size_before_wrap().x < 22.0 {
        ui.end_row();
    }
}

fn group_sep(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(7.0, 22.0), egui::Sense::hover());
    ui.painter().line_segment([r.center_top() + egui::vec2(0.0, 4.0), r.center_bottom() - egui::vec2(0.0, 4.0)], egui::Stroke::new(1.0_f32, pal::BORDER()));
}

fn checker(p: &egui::Painter, r: egui::Rect) {
    let p = p.with_clip_rect(r);
    // Damero claro (como el papel): la tinta oscura, que es lo habitual, se ve en la miniatura.
    p.rect_filled(r, 0.0, egui::Color32::from_gray(0xF2));
    let c = 5.5;
    let dark = egui::Color32::from_gray(0xDC);
    let mut y = 0;
    let mut yy = r.min.y;
    while yy < r.max.y {
        let mut x = (y % 2) as f32;
        while r.min.x + x * c < r.max.x {
            p.rect_filled(egui::Rect::from_min_size(egui::pos2(r.min.x + x * c, yy), egui::vec2(c, c)), 0.0, dark);
            x += 2.0;
        }
        yy += c;
        y += 1;
    }
}

/// ¿Hay que regenerar la miniatura? Respeta el límite de frecuencia (y no regenera durante un trazo).
fn thumb_stale(t: Option<&Thumb>, doc: &Document, by_frame: bool, now: Instant, stroking: bool, stale_pending: &mut bool) -> bool {
    match t {
        None => true,
        Some(t) => {
            let stale = t.revision != doc.revision || (by_frame && t.frame != doc.frame);
            if stale && (stroking || now.duration_since(t.at) < THUMB_REFRESH) {
                *stale_pending = true;
                false
            } else {
                stale
            }
        }
    }
}

/// Guarda la miniatura en la caché (reutiliza la textura si ya existe).
#[allow(clippy::too_many_arguments)]
fn thumb_store(cache: &mut HashMap<u32, Thumb>, ctx: &egui::Context, key: u32, prefix: &str, size: [usize; 2], rgba: &[u8], doc: &Document, now: Instant) {
    let img = egui::ColorImage::from_rgba_unmultiplied(size, rgba);
    match cache.get_mut(&key) {
        Some(t) => {
            t.tex.set(img, egui::TextureOptions::LINEAR);
            t.revision = doc.revision;
            t.frame = doc.frame;
            t.at = now;
        }
        None => {
            let tex = ctx.load_texture(format!("{prefix}_{key}"), img, egui::TextureOptions::LINEAR);
            cache.insert(key, Thumb { tex, revision: doc.revision, frame: doc.frame, at: now });
        }
    }
}

/// Carpeta con contorno (carpetas normales); abierta = línea de tapa.
fn paint_folder_glyph(p: &egui::Painter, fc: egui::Rect, col: egui::Color32, open: bool) {
    let st = egui::Stroke::new(1.3_f32, col);
    let tab = vec![
        fc.min,
        fc.min + egui::vec2(8.0, 0.0),
        fc.min + egui::vec2(10.0, 2.5),
        egui::pos2(fc.max.x, fc.min.y + 2.5),
        egui::pos2(fc.max.x, fc.max.y),
        egui::pos2(fc.min.x, fc.max.y),
    ];
    p.add(egui::Shape::convex_polygon(tab, col.gamma_multiply(0.22), st));
    if open {
        p.line_segment([egui::pos2(fc.min.x + 1.0, fc.min.y + 6.0), egui::pos2(fc.max.x - 1.0, fc.min.y + 6.0)], egui::Stroke::new(1.0_f32, col));
    }
}

/// Botón 22x22 con glifo dibujado a mano.
fn mini_btn_g(ui: &mut egui::Ui, on: bool, tip: &str, draw: impl FnOnce(&egui::Painter, egui::Rect, egui::Color32)) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
    let enabled = ui.is_enabled();
    if ui.is_rect_visible(rect) {
        let (bg, fg) = if on {
            (pal::ACTIVE_FILL(), pal::TEXT())
        } else if resp.hovered() {
            (pal::BG_HOVER(), pal::TEXT())
        } else {
            (egui::Color32::TRANSPARENT, pal::TEXT_DIM())
        };
        if bg != egui::Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, 4.0, bg);
        }
        let fg = if enabled { fg } else { fg.gamma_multiply(0.4) };
        draw(ui.painter(), egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0)), fg);
    }
    if enabled { resp.on_hover_text(tip) } else { resp.on_disabled_hover_text(tip) }
}

/// Actualiza (con límite de frecuencia) la miniatura cacheada de un cel, claveada por `cel.ver()`.
#[allow(clippy::too_many_arguments)]
fn cel_thumb(
    cache: &mut HashMap<(u32, u32), Thumb>,
    ctx: &egui::Context,
    doc: &Document,
    idx: usize,
    layer_id: u32,
    cel: u32,
    cel_ver: u64,
    now: Instant,
    stroking: bool,
    stale_pending: &mut bool,
) {
    let need = match cache.get(&(layer_id, cel)) {
        None => true,
        Some(t) => {
            let stale = t.revision != cel_ver;
            if stale && (stroking || now.duration_since(t.at) < THUMB_REFRESH) {
                *stale_pending = true;
                false
            } else {
                stale
            }
        }
    };
    if !need {
        return;
    }
    let rgba = doc.cel_thumbnail(idx, cel, 60, 36);
    let img = egui::ColorImage::from_rgba_unmultiplied([60, 36], &rgba);
    match cache.get_mut(&(layer_id, cel)) {
        Some(t) => {
            t.tex.set(img, egui::TextureOptions::LINEAR);
            t.revision = cel_ver;
            t.at = now;
        }
        None => {
            let tex = ctx.load_texture(format!("cel_thumb_{}_{}", layer_id, cel), img, egui::TextureOptions::LINEAR);
            cache.insert((layer_id, cel), Thumb { tex, revision: cel_ver, frame: 0, at: now });
        }
    }
}

impl OniriApp {
    /// Panel "Capas".
    pub(super) fn layers_panel(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
        self.layers_controls(ui);
        let mut acts: Vec<Act> = Vec::new();
        self.layers_actions_bar(ui, &mut acts);
        let ctx = ui.ctx().clone();
        self.layers_list(&ctx, ui, &mut acts);
        self.layers_apply(acts);
    }

    fn layers_controls(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        egui::Frame::NONE.fill(pal::BG_CONTROL_ROW()).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
            let Some(l) = self.doc.layers.get_mut(self.doc.active) else { return };
            ui.horizontal(|ui| {
                if let Some(pc) = l.paper.as_mut() {
                    ui.label(egui::RichText::new("Color del papel").size(11.0).color(pal::TEXT()));
                    changed |= ui.color_edit_button_srgb(pc).changed();
                    return;
                }
                egui::ComboBox::from_id_salt("blend_mode")
                    .selected_text(egui::RichText::new(l.blend.name()).size(11.0))
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        let modes: &[BlendMode] = if l.folder { &BlendMode::ALL_FOLDER } else { &BlendMode::ALL };
                        for &m in modes {
                            changed |= ui.selectable_value(&mut l.blend, m, m.name()).changed();
                        }
                    });
                // Slider de opacidad de barra rellena (74 px).
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(74.0, 18.0), egui::Sense::click_and_drag());
                if resp.dragged() || resp.clicked() {
                    if let Some(pp) = resp.interact_pointer_pos() {
                        let t = ((pp.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
                        if (t - l.opacity).abs() > f32::EPSILON {
                            l.opacity = t;
                            changed = true;
                        }
                    }
                }
                let p = ui.painter();
                let track = rect.shrink2(egui::vec2(0.0, 2.0));
                let hot = resp.hovered() || resp.dragged();
                p.rect_filled(track, 3.0, pal::BG_INPUT());
                let fill_w = (l.opacity.clamp(0.0, 1.0) * track.width()).max(0.0);
                p.rect_filled(egui::Rect::from_min_size(track.min, egui::vec2(fill_w, track.height())), 3.0, if hot { pal::ACTIVE_BORDER() } else { pal::ACTIVE_BORDER().gamma_multiply(0.75) });
                p.rect_stroke(track, 3.0, egui::Stroke::new(1.0_f32, if hot { pal::ACTIVE_BORDER() } else { pal::BORDER() }), egui::StrokeKind::Inside);
                p.text(
                    track.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{:.0}%", l.opacity * 100.0),
                    egui::FontId::monospace(9.5),
                    pal::TEXT(),
                );
            });
        });
        if changed {
            self.doc.mark_all_dirty();
        }
    }

    fn layers_actions_bar(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let mut changed = false;
        let active = self.doc.active;
        egui::Frame::NONE.fill(pal::BG_LIST()).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(2.0, 3.0);
                if let Some(l) = self.doc.layers.get_mut(active) {
                    let is_paper = l.paper.is_some();
                    let flag = |ui: &mut egui::Ui, v: &mut bool, icon: Icon, tip: &str| {
                        if mini_btn(ui, icon, *v, tip).clicked() {
                            *v = !*v;
                            true
                        } else {
                            false
                        }
                    };
                    changed |= flag(ui, &mut l.clip_below, Icon::ClipBelow, "Recortar a la capa inferior");
                    changed |= flag(ui, &mut l.lock_alpha, Icon::LockAlpha, "Bloquear píxeles transparentes");
                    if !is_paper {
                        changed |= flag(ui, &mut l.locked, Icon::Lock, "Bloquear capa");
                    }
                    changed |= flag(ui, &mut l.reference, Icon::Reference, "Capa de referencia");
                    changed |= flag(ui, &mut l.draft, Icon::Draft, "Capa borrador (no se exporta)");
                }
                group_sep(ui);
                if mini_btn(ui, Icon::Plus, false, "Nueva capa raster").clicked() {
                    self.doc.add_layer(false);
                    changed = true;
                }
                if mini_btn(ui, Icon::Film, false, "Nueva capa de animación").clicked() {
                    self.doc.add_layer(true);
                    changed = true;
                }
                if mini_btn_g(ui, false, "Nueva capa vectorial", |p, r, c| {
                    let st = egui::Stroke::new(1.4_f32, c);
                    p.line_segment([egui::pos2(r.left() + 2.0, r.top() + 2.5), egui::pos2(r.center().x, r.bottom() - 2.0)], st);
                    p.line_segment([egui::pos2(r.center().x, r.bottom() - 2.0), egui::pos2(r.right() - 2.0, r.top() + 2.5)], st);
                    p.circle_filled(egui::pos2(r.center().x, r.bottom() - 2.0), 1.6, c);
                }).clicked() {
                    self.doc.add_vector_layer("Capa vectorial", false);
                    changed = true;
                }
                if mini_btn_g(ui, false, "Nueva animación vectorial", |p, r, c| {
                    let st = egui::Stroke::new(1.3_f32, c);
                    p.rect_stroke(r, 2.0, st, egui::StrokeKind::Inside);
                    p.line_segment([egui::pos2(r.left() + 3.0, r.top() + 3.5), egui::pos2(r.center().x, r.bottom() - 3.5)], st);
                    p.line_segment([egui::pos2(r.center().x, r.bottom() - 3.5), egui::pos2(r.right() - 3.0, r.top() + 3.5)], st);
                }).clicked() {
                    self.doc.add_vector_layer("Animación vectorial", true);
                    changed = true;
                }
                if mini_btn_g(ui, false, "Nueva carpeta", |p, r, c| paint_folder_glyph(p, r.shrink2(egui::vec2(0.0, 1.5)), c, false)).clicked() {
                    acts.push(Act::NewFolder);
                }
                let (has_mask, editing) = (self.doc.active_has_mask(), self.doc.editing_mask());
                let mask_tip = if has_mask { "Máscara de capa (editar / volver a la capa)" } else { "Añadir máscara de capa (con selección: oculta lo de fuera)" };
                let can_mask = self.doc.layers.get(active).is_some_and(|l| l.paper.is_none());
                wrap_if_full(ui);
                let r = ui.add_enabled_ui(can_mask, |ui| {
                    mini_btn_g(ui, editing, mask_tip, |p, r, c| {
                        let st = egui::Stroke::new(1.3_f32, c);
                        p.rect_stroke(r, 2.0, st, egui::StrokeKind::Inside);
                        p.circle_stroke(r.center(), r.width() * 0.28, st);
                        p.rect_filled(egui::Rect::from_min_max(r.center(), r.max).shrink(1.5), 0.0, c.gamma_multiply(0.6));
                    })
                });
                if r.inner.clicked() {
                    acts.push(if has_mask { Act::SetEditMask(!editing) } else { Act::MaskAdd });
                }
                let anim_active = self.doc.layers.get(active).is_some_and(|l| l.animated);
                wrap_if_full(ui);
                let r = ui
                    .add_enabled_ui(anim_active, |ui| mini_btn(ui, Icon::Film, false, "Nuevo cel de animación (en el frame actual)"))
                    .inner;
                {
                    // Pequeño "+" sobre la película.
                    let c = r.rect.right_bottom() - egui::vec2(5.0, 5.0);
                    let col = if anim_active { pal::TEXT() } else { pal::TEXT_DIM().gamma_multiply(0.4) };
                    let p = ui.painter();
                    p.circle_filled(c, 4.5, pal::BG_LIST());
                    let st = egui::Stroke::new(1.3_f32, col);
                    p.line_segment([c - egui::vec2(3.0, 0.0), c + egui::vec2(3.0, 0.0)], st);
                    p.line_segment([c - egui::vec2(0.0, 3.0), c + egui::vec2(0.0, 3.0)], st);
                }
                if anim_active && r.clicked() {
                    acts.push(Act::NewCel);
                }
                if mini_btn(ui, Icon::Duplicate, false, "Duplicar capa").clicked() {
                    acts.push(Act::Duplicate);
                }
                if mini_btn(ui, Icon::MergeDown, false, "Combinar con la inferior").clicked() {
                    acts.push(Act::MergeDown);
                }
                if mini_btn(ui, Icon::SoftEraser, false, "Borrar contenido de la capa").clicked() {
                    acts.push(Act::Clear);
                }
                if mini_btn(ui, Icon::Trash, false, "Eliminar capa").clicked() {
                    acts.push(Act::Delete);
                }
                if mini_btn(ui, Icon::ArrowUp, false, "Subir capa").clicked() {
                    self.doc.move_active(1);
                    changed = true;
                }
                if mini_btn(ui, Icon::ArrowDown, false, "Bajar capa").clicked() {
                    self.doc.move_active(-1);
                    changed = true;
                }
            });
        });
        if changed {
            self.doc.mark_all_dirty();
        }
    }

    fn layers_list(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, acts: &mut Vec<Act>) {
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0.0, pal::BG_LIST());
        let stroking = self.doc.is_stroking();
        let doc = &self.doc;
        let lu = &mut self.ui.layers;
        let now = Instant::now();
        let mut stale_pending = false;
        // Descarta miniaturas de capas que ya no existen.
        if lu.thumbs.len() > doc.layers.len() {
            lu.thumbs.retain(|id, _| doc.layers.iter().any(|l| l.id == *id));
        }
        if lu.mask_thumbs.len() > doc.layers.len() {
            lu.mask_thumbs.retain(|id, _| doc.layers.iter().any(|l| l.id == *id));
        }
        let mut rename_commit: Option<(usize, String)> = None;
        let mut rename_end = false;
        let mut cel_rename_commit: Option<(usize, u32, String)> = None;
        let mut cel_rename_end = false;
        let mut seen_cels: HashSet<(u32, u32)> = HashSet::new();

        // Arrastre: bloque que se arrastra (para no soltarlo dentro de sí mismo), destino y fin.
        let drag_idx = lu.drag.and_then(|id| doc.index_of(id));
        let drag_range = drag_idx.map(|d| doc.subtree_range(d).start..=d);
        let pointer = ui.input(|i| i.pointer.interact_pos());
        let mut drop_target: Option<(usize, DropZone)> = None;
        let mut drag_finished = false;
        let editing_mask = doc.editing_mask();

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            for i in (0..doc.layers.len()).rev() {
                if doc.ancestors_collapsed(i) {
                    continue;
                }
                let l = &doc.layers[i];
                let active = i == doc.active;
                let indent = doc.depth(i) as f32 * INDENT;
                let dim = if doc.is_shown(i) { 1.0_f32 } else { 0.45 };
                let tint = egui::Color32::WHITE.gamma_multiply(dim);
                let is_folder = l.folder;
                let has_mask = l.has_mask();
                let target_mask = active && editing_mask;

                // Miniatura cacheada (las capas de papel pintan su color directamente).
                if l.paper.is_none() && !l.animated && !is_folder {
                    if thumb_stale(lu.thumbs.get(&l.id), doc, false, now, stroking, &mut stale_pending) {
                        let rgba = doc.layer_thumbnail(i, doc.frame, 72, 44);
                        thumb_store(&mut lu.thumbs, ctx, l.id, "layer_thumb", [72, 44], &rgba, doc, now);
                    }
                }
                // Miniatura de la máscara (misma política de caché, solo depende de la revisión).
                if has_mask && thumb_stale(lu.mask_thumbs.get(&l.id), doc, false, now, stroking, &mut stale_pending) {
                    let rgba = doc.mask_thumbnail(i, 64, 44);
                    thumb_store(&mut lu.mask_thumbs, ctx, l.id, "mask_thumb", [64, 44], &rgba, doc, now);
                }

                let (row, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click_and_drag());
                let p = ui.painter_at(row);
                let dragging_this = lu.drag == Some(l.id);
                let bg = if active { pal::ACTIVE_FILL() } else if resp.hovered() { pal::BG_HOVER() } else { egui::Color32::TRANSPARENT };
                if bg != egui::Color32::TRANSPARENT {
                    p.rect_filled(row, 0.0, if dragging_this { bg.gamma_multiply(0.5) } else { bg });
                }
                p.line_segment([row.left_bottom(), row.right_bottom()], egui::Stroke::new(1.0_f32, pal::BG_DEEP()));
                if let Some(c) = l.color_tag {
                    p.rect_filled(egui::Rect::from_min_size(row.min, egui::vec2(3.5, row.height())), 0.0, egui::Color32::from_rgb(c[0], c[1], c[2]));
                } else if active {
                    // Indicador lateral izquierdo en la capa activa.
                    p.rect_filled(egui::Rect::from_min_size(row.min, egui::vec2(3.0, row.height())), 0.0, pal::ACTIVE_BORDER());
                }
                // Guías de anidación (líneas verticales + conector en L).
                let depth = doc.depth(i);
                for d in 0..depth {
                    let x = row.min.x + 36.0 + d as f32 * INDENT;
                    let col = pal::BORDER().gamma_multiply(0.7);
                    p.line_segment([egui::pos2(x, row.min.y), egui::pos2(x, row.max.y)], egui::Stroke::new(1.0_f32, col));
                    if d + 1 == depth {
                        p.line_segment([egui::pos2(x, row.center().y), egui::pos2(x + 8.0, row.center().y)], egui::Stroke::new(1.0_f32, col));
                    }
                }

                // Ojo con fondo al pasar el cursor.
                let eye = egui::Rect::from_center_size(row.left_center() + egui::vec2(16.0, 0.0), egui::vec2(22.0, 22.0));
                let eye_resp = ui.interact(eye, ui.id().with(("layer_eye", l.id)), egui::Sense::click());
                if eye_resp.hovered() {
                    p.rect_filled(eye, 4.0, pal::BG_HOVER());
                }
                theme::paint_icon(
                    &p,
                    egui::Rect::from_center_size(eye.center(), egui::vec2(15.0, 15.0)),
                    if l.visible { Icon::Eye } else { Icon::EyeOff },
                    if l.visible { pal::TEXT() } else { pal::TEXT_DIM() },
                );
                if eye_resp.clicked() {
                    acts.push(Act::ToggleVis(i));
                }

                // Chevrón (carpetas normales y de animación)
                let mut chev_hot = false;
                let chev_state = if is_folder {
                    Some(l.expanded)
                } else if l.animated {
                    Some(!lu.collapsed.contains(&l.id))
                } else {
                    None
                };
                if let Some(expanded) = chev_state {
                    let cr = egui::Rect::from_center_size(egui::pos2(row.min.x + 36.0 + indent, row.center().y), egui::vec2(12.0, 22.0));
                    let r = ui.interact(cr, ui.id().with(("layer_chev", l.id)), egui::Sense::click());
                    let c = cr.center();
                    let pts = if expanded {
                        vec![c + egui::vec2(-3.5, -2.0), c + egui::vec2(3.5, -2.0), c + egui::vec2(0.0, 2.5)]
                    } else {
                        vec![c + egui::vec2(-2.0, -3.5), c + egui::vec2(2.5, 0.0), c + egui::vec2(-2.0, 3.5)]
                    };
                    p.add(egui::Shape::convex_polygon(pts, if r.hovered() { pal::TEXT() } else { pal::TEXT_DIM() }, egui::Stroke::NONE));
                    if r.clicked() {
                        if is_folder {
                            acts.push(Act::ToggleExpand(i));
                        } else if expanded {
                            lu.collapsed.insert(l.id);
                        } else {
                            lu.collapsed.remove(&l.id);
                        }
                    }
                    chev_hot = r.hovered();
                }

                // Miniatura 36x22
                let thumb = egui::Rect::from_min_size(egui::pos2(row.min.x + 46.0 + indent, row.center().y - 11.0), egui::vec2(36.0, 22.0));
                if let Some(c) = l.paper {
                    p.rect_filled(thumb, 0.0, egui::Color32::from_rgb(c[0], c[1], c[2]));
                } else if l.animated {
                    // Carpeta de animación (rellena, color carpeta).
                    p.rect_filled(thumb, 3.0, pal::BG_ROW_FOLDER());
                    let fc = egui::Rect::from_center_size(thumb.center(), egui::vec2(22.0, 15.0));
                    p.rect_filled(egui::Rect::from_min_size(fc.min, egui::vec2(9.0, 4.0)), 1.5, pal::FOLDER());
                    p.rect_filled(egui::Rect::from_min_max(fc.min + egui::vec2(0.0, 2.5), fc.max), 2.0, pal::FOLDER().gamma_multiply(0.85));
                } else if is_folder {
                    // Carpeta normal: contorno azul sobre fondo neutro (se distingue de la de animación).
                    p.rect_filled(thumb, 3.0, pal::BG_CONTROL_ROW());
                    paint_folder_glyph(&p, egui::Rect::from_center_size(thumb.center(), egui::vec2(22.0, 15.0)), pal::ACCENT_BLUE().gamma_multiply(dim), l.expanded);
                } else {
                    checker(&p, thumb);
                    if let Some(t) = lu.thumbs.get(&l.id) {
                        p.image(t.tex.id(), thumb, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), tint);
                    }
                }
                if dim < 1.0 && l.paper.is_none() && !is_folder {
                    p.rect_filled(thumb, 0.0, pal::BG_LIST().gamma_multiply(0.35));
                }
                let layer_target = active && !target_mask;
                p.rect_stroke(
                    thumb,
                    0.0,
                    if layer_target && has_mask { egui::Stroke::new(2.0_f32, pal::ACTIVE_BORDER()) } else { egui::Stroke::new(1.0_f32, if active { pal::TEXT() } else { pal::BORDER() }) },
                    egui::StrokeKind::Inside,
                );
                if l.text.is_some() {
                    // Insignia "TXT": capa de texto editable.
                    let b = egui::Rect::from_min_size(thumb.right_bottom() - egui::vec2(19.0, 11.0), egui::vec2(19.0, 11.0));
                    p.rect_filled(b, 2.0, pal::ACTIVE_BORDER());
                    p.text(b.center(), egui::Align2::CENTER_CENTER, "TXT", egui::FontId::monospace(7.5), egui::Color32::WHITE);
                } else if l.vector {
                    // Insignia "VEC": capa vectorial editable.
                    let b = egui::Rect::from_min_size(thumb.right_bottom() - egui::vec2(20.0, 11.0), egui::vec2(20.0, 11.0));
                    p.rect_filled(b, 2.0, egui::Color32::from_rgb(38, 130, 148));
                    p.text(b.center(), egui::Align2::CENTER_CENTER, "VEC", egui::FontId::monospace(7.5), egui::Color32::WHITE);
                }

                // Miniatura de la máscara (a la derecha de la de la capa).
                let mut mask_hot = false;
                let mut right_x = thumb.max.x;
                if has_mask {
                    let mr = egui::Rect::from_min_size(egui::pos2(thumb.max.x + 4.0, thumb.min.y), egui::vec2(32.0, 22.0));
                    right_x = mr.max.x;
                    let mresp = ui.interact(mr, ui.id().with(("layer_mask", l.id)), egui::Sense::click());
                    let mdim = if l.mask_enabled { dim } else { dim * 0.4 };
                    if let Some(t) = lu.mask_thumbs.get(&l.id) {
                        p.image(
                            t.tex.id(),
                            mr,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE.gamma_multiply(mdim),
                        );
                    } else {
                        p.rect_filled(mr, 0.0, egui::Color32::from_gray(0xF2).gamma_multiply(mdim));
                    }
                    if !l.mask_enabled {
                        p.line_segment([mr.left_bottom(), mr.right_top()], egui::Stroke::new(1.5_f32, pal::DANGER()));
                    }
                    p.rect_stroke(
                        mr,
                        0.0,
                        if target_mask { egui::Stroke::new(2.0_f32, pal::ACTIVE_BORDER()) } else { egui::Stroke::new(1.0_f32, pal::BORDER()) },
                        egui::StrokeKind::Inside,
                    );
                    if mresp.clicked() {
                        if ui.input(|i| i.modifiers.shift) {
                            acts.push(Act::ToggleMaskEnabled(i));
                        } else {
                            acts.push(Act::SelectMask(i));
                        }
                    }
                    mresp.on_hover_text("Máscara de capa (clic: editar · Mayús+clic: activar/desactivar)");
                    mask_hot = ui.rect_contains_pointer(mr);
                }

                // Marca de recorte (barra vertical + flecha descendente).
                if l.clip_below {
                    let bx = right_x + 3.0;
                    p.rect_filled(egui::Rect::from_min_size(egui::pos2(bx, thumb.min.y), egui::vec2(3.5, 22.0)), 1.5, pal::CLIP_MARK());
                    let ay = thumb.max.y - 2.0;
                    p.line_segment([egui::pos2(bx - 1.0, ay - 3.0), egui::pos2(bx + 1.75, ay)], egui::Stroke::new(1.2_f32, pal::CLIP_MARK()));
                    p.line_segment([egui::pos2(bx + 4.5, ay - 3.0), egui::pos2(bx + 1.75, ay)], egui::Stroke::new(1.2_f32, pal::CLIP_MARK()));
                }
                let name_x = right_x + if l.clip_below { 12.0 } else { 8.0 };

                // Insignias a la derecha
                let mut fx = row.max.x - 12.0;
                for (on, ic, col) in [
                    (l.locked, Icon::Lock, pal::LOCK_BADGE()),
                    (l.lock_alpha, Icon::LockAlpha, pal::ALPHA_LOCK_BADGE()),
                    (l.reference, Icon::Reference, pal::TEXT_DIM()),
                    (l.animated, Icon::Film, pal::ACCENT_LAVENDER()),
                ] {
                    if on {
                        theme::paint_icon(&p, egui::Rect::from_center_size(egui::pos2(fx, row.center().y), egui::vec2(12.0, 12.0)), ic, col);
                        fx -= 15.0;
                    }
                }
                let name_w = (fx - name_x).max(20.0);
                let name_pos = egui::pos2(name_x, row.center().y - 14.0);

                let renaming = matches!(&lu.rename, Some((id, _)) if *id == l.id);
                if renaming {
                    let nr = egui::Rect::from_min_size(egui::pos2(name_x, row.min.y + 3.0), egui::vec2(name_w, 17.0));
                    let first = lu.rename_focus;
                    if let Some((_, buf)) = lu.rename.as_mut() {
                        let te = egui::TextEdit::singleline(buf).font(egui::FontId::proportional(11.0)).margin(egui::vec2(3.0, 1.0));
                        let r = ui.put(nr, te);
                        if first {
                            r.request_focus();
                        }
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                        if esc {
                            rename_end = true;
                        } else if enter || (r.lost_focus() && !first) {
                            rename_commit = Some((i, buf.clone()));
                            rename_end = true;
                        }
                    }
                    lu.rename_focus = false;
                } else {
                    let mut job = egui::text::LayoutJob::simple_singleline(
                        l.name.clone(),
                        egui::FontId::proportional(11.0),
                        if l.draft { pal::TEXT_DIM() } else { pal::TEXT() }.gamma_multiply(dim),
                    );
                    job.wrap.max_width = name_w;
                    job.wrap.max_rows = 1;
                    job.wrap.break_anywhere = true;
                    if l.draft {
                        for s in &mut job.sections {
                            s.format.italics = true;
                        }
                    }
                    let galley = ui.fonts(|f| f.layout_job(job));
                    p.galley(name_pos, galley, pal::TEXT());
                }
                if !renaming {
                    p.text(
                        egui::pos2(name_x, row.center().y + 7.0),
                        egui::Align2::LEFT_CENTER,
                        if l.paper.is_some() { "Papel".to_string() } else { format!("{} · {:.0}%", l.blend.name(), l.opacity * 100.0) },
                        egui::FontId::proportional(9.5),
                        pal::TEXT_DIM().gamma_multiply(dim),
                    );
                    // Micro barra de opacidad cuando la capa es semitransparente.
                    if l.paper.is_none() && l.opacity < 0.995 {
                        let mw = (name_w * 0.55).clamp(24.0, 56.0);
                        let mb = egui::Rect::from_min_size(egui::pos2(name_x, row.max.y - 3.5), egui::vec2(mw, 1.8));
                        p.rect_filled(mb, 1.0, pal::BG_INPUT());
                        p.rect_filled(egui::Rect::from_min_size(mb.min, egui::vec2(mw * l.opacity.clamp(0.0, 1.0), 1.8)), 1.0, pal::ACTIVE_BORDER().gamma_multiply(0.8));
                    }
                }

                // Interacción de la fila
                let name_rect = egui::Rect::from_min_size(egui::pos2(name_x, row.min.y), egui::vec2(name_w, row.height()));
                let sub_hot = eye_resp.hovered() || chev_hot || mask_hot;
                if resp.clicked() && !sub_hot {
                    acts.push(Act::SelectLayer(i));
                }
                if resp.double_clicked() && !renaming && l.paper.is_none() && resp.interact_pointer_pos().is_some_and(|pp| name_rect.contains(pp)) {
                    lu.rename = Some((l.id, l.name.clone()));
                    lu.rename_focus = true;
                }
                if resp.secondary_clicked() {
                    acts.push(Act::Select(i));
                }

                // Arrastrar y soltar para reordenar / meter en carpetas.
                if resp.drag_started() && !renaming && l.paper.is_none() && !sub_hot {
                    lu.drag = Some(l.id);
                }
                if dragging_this {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    if resp.drag_stopped() {
                        drag_finished = true;
                    }
                }
                if let (Some(_), Some(pp)) = (lu.drag, pointer) {
                    let inside_drag = drag_range.as_ref().is_some_and(|r| r.contains(&i));
                    if row.contains(pp) && !inside_drag {
                        let frac = (pp.y - row.min.y) / row.height();
                        let open_folder = is_folder && l.expanded && !doc.subtree_range(i).is_empty();
                        let zone = if l.paper.is_some() || frac < 0.33 {
                            DropZone::Above
                        } else if frac > 0.67 {
                            if open_folder { DropZone::Into } else { DropZone::Below }
                        } else if is_folder {
                            DropZone::Into
                        } else if frac < 0.5 {
                            DropZone::Above
                        } else {
                            DropZone::Below
                        };
                        drop_target = Some((i, zone));
                        let ip = ui.painter();
                        let st = egui::Stroke::new(2.0_f32, pal::ACTIVE_BORDER());
                        let x0 = row.min.x + 40.0 + indent;
                        match zone {
                            DropZone::Above => {
                                ip.line_segment([egui::pos2(x0, row.min.y + 1.0), egui::pos2(row.max.x - 4.0, row.min.y + 1.0)], st);
                                ip.circle_filled(egui::pos2(x0, row.min.y + 1.0), 3.0, pal::ACTIVE_BORDER());
                            }
                            DropZone::Below => {
                                ip.line_segment([egui::pos2(x0, row.max.y - 1.0), egui::pos2(row.max.x - 4.0, row.max.y - 1.0)], st);
                                ip.circle_filled(egui::pos2(x0, row.max.y - 1.0), 3.0, pal::ACTIVE_BORDER());
                            }
                            DropZone::Into => {
                                ip.rect_stroke(row.shrink(1.0), 3.0, st, egui::StrokeKind::Inside);
                            }
                        }
                    }
                }

                resp.context_menu(|ui| {
                    ui.set_min_width(230.0);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    let paper = l.paper.is_some();
                    if ui.button("Nueva carpeta").clicked() {
                        acts.push(Act::Select(i));
                        acts.push(Act::NewFolder);
                        ui.close_menu();
                    }
                    if ui.add_enabled(!paper, egui::Button::new("Crear carpeta e insertar capa  (Ctrl+G)")).clicked() {
                        acts.push(Act::Select(i));
                        acts.push(Act::Group);
                        ui.close_menu();
                    }
                    if is_folder {
                        if ui.button("Desagrupar carpeta").clicked() {
                            acts.push(Act::Ungroup(i));
                            ui.close_menu();
                        }
                        if ui.button("Combinar carpeta").clicked() {
                            acts.push(Act::MergeFolder(i));
                            ui.close_menu();
                        }
                    }
                    if l.parent.is_some() && ui.button("Sacar de la carpeta").clicked() {
                        acts.push(Act::MoveOut(i));
                        ui.close_menu();
                    }
                    if !paper {
                        ui.menu_button("Emparentar movimiento con", |ui| {
                            if ui.selectable_label(l.motion_parent.is_none(), "Ninguna").clicked() {
                                acts.push(Act::SetMotionParent(l.id, None));
                                ui.close_menu();
                            }
                            ui.separator();
                            for cand in doc.layers.iter().rev() {
                                if cand.id == l.id || cand.paper.is_some() {
                                    continue;
                                }
                                let sel = l.motion_parent == Some(cand.id);
                                if ui.selectable_label(sel, &cand.name).clicked() {
                                    acts.push(Act::SetMotionParent(l.id, Some(cand.id)));
                                    ui.close_menu();
                                }
                            }
                        });
                    }
                    ui.separator();
                    ui.menu_button("Máscara", |ui| {
                        let sel = doc.has_selection();
                        if !has_mask {
                            let label = if sel { "Ocultar fuera de la selección" } else { "Añadir máscara" };
                            if ui.button(label).clicked() {
                                acts.push(Act::Select(i));
                                acts.push(Act::MaskAdd);
                                ui.close_menu();
                            }
                        }
                        if ui.add_enabled(sel, egui::Button::new("Ocultar selección")).clicked() {
                            acts.push(Act::Select(i));
                            acts.push(Act::MaskSel);
                            ui.close_menu();
                        }
                        if has_mask {
                            if ui.add_enabled(!is_folder, egui::Button::new("Aplicar máscara")).clicked() {
                                acts.push(Act::Select(i));
                                acts.push(Act::MaskApply);
                                ui.close_menu();
                            }
                            if ui.button("Eliminar máscara").clicked() {
                                acts.push(Act::Select(i));
                                acts.push(Act::MaskDelete);
                                ui.close_menu();
                            }
                            ui.separator();
                            let mut en = l.mask_enabled;
                            if ui.checkbox(&mut en, "Máscara activada").clicked() {
                                acts.push(Act::Select(i));
                                acts.push(Act::MaskEnable(en));
                                ui.close_menu();
                            }
                            if ui.button("Invertir máscara").clicked() {
                                acts.push(Act::Select(i));
                                acts.push(Act::MaskInvert);
                                ui.close_menu();
                            }
                            let mut ed = target_mask;
                            if ui.checkbox(&mut ed, "Editar máscara").clicked() {
                                acts.push(Act::Select(i));
                                acts.push(Act::SetEditMask(ed));
                                ui.close_menu();
                            }
                        }
                    });
                    ui.separator();
                    if ui.button("Duplicar").clicked() {
                        acts.push(Act::Select(i));
                        acts.push(Act::Duplicate);
                        ui.close_menu();
                    }
                    if ui.add_enabled(l.text.is_some() || l.vector, egui::Button::new("Rasterizar")).clicked() {
                        acts.push(Act::Select(i));
                        acts.push(Act::Rasterize);
                        ui.close_menu();
                    }
                    if ui.add_enabled(!is_folder, egui::Button::new("Combinar abajo")).clicked() {
                        acts.push(Act::Select(i));
                        acts.push(Act::MergeDown);
                        ui.close_menu();
                    }
                    if ui.add_enabled(!is_folder, egui::Button::new("Borrar contenido")).clicked() {
                        acts.push(Act::Select(i));
                        acts.push(Act::Clear);
                        ui.close_menu();
                    }
                    if ui.button("Eliminar").clicked() {
                        acts.push(Act::Select(i));
                        acts.push(Act::Delete);
                        ui.close_menu();
                    }
                    if l.animated && !l.vector && !is_folder {
                        ui.separator();
                        if ui.button("Pegar imagen en este cel").clicked() {
                            acts.push(Act::PasteToCel(i));
                            ui.close_menu();
                        }
                        if ui.button("Pegar imagen en cel nuevo").clicked() {
                            acts.push(Act::PasteNewCel(i));
                            ui.close_menu();
                        }
                        if ui.button("Importar imagen en este cel…").clicked() {
                            acts.push(Act::ImportImageToCel(i));
                            ui.close_menu();
                        }
                    }
                    ui.separator();
                    ui.menu_button("Color de capa", |ui| {
                        for (name, c) in TAGS {
                            let (r, rr) = ui.allocate_exact_size(egui::vec2(120.0, 18.0), egui::Sense::click());
                            if rr.hovered() {
                                ui.painter().rect_filled(r, 3.0, pal::BG_HOVER());
                            }
                            ui.painter().rect_filled(egui::Rect::from_min_size(r.min + egui::vec2(2.0, 3.0), egui::vec2(12.0, 12.0)), 3.0, egui::Color32::from_rgb(c[0], c[1], c[2]));
                            ui.painter().text(r.min + egui::vec2(20.0, 9.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(12.0), pal::TEXT());
                            if rr.clicked() {
                                acts.push(Act::Tag(i, Some(c)));
                                ui.close_menu();
                            }
                        }
                        if ui.button("Ninguno").clicked() {
                            acts.push(Act::Tag(i, None));
                            ui.close_menu();
                        }
                    });
                });

                if l.animated && !lu.collapsed.contains(&l.id) {
                    let cur = l.cel_at(doc.frame);
                    for (cid, cname, first) in l.cel_list() {
                        seen_cels.insert((l.id, cid));
                        let (crow, cresp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
                        let visible = ui.is_rect_visible(crow);
                        let p = ui.painter_at(crow);
                        let shown = cur == Some(cid);
                        let th = egui::Rect::from_min_size(egui::pos2(crow.min.x + 18.0 + 28.0 + indent, crow.center().y - 9.0), egui::vec2(30.0, 18.0));
                        let mut renaming = false;
                        let mut nx = th.max.x + 8.0;
                        let mut nw = 20.0;
                        if visible {
                            let cel_ver = l.cel(cid).map_or(0, |c| c.ver());
                            cel_thumb(&mut lu.cel_thumbs, ctx, doc, i, l.id, cid, cel_ver, now, stroking, &mut stale_pending);
                            if shown && active {
                                p.rect_filled(crow, 0.0, pal::ACTIVE_FILL());
                            } else if cresp.hovered() {
                                p.rect_filled(crow, 0.0, pal::BG_HOVER());
                            }
                            p.line_segment([crow.left_bottom(), crow.right_bottom()], egui::Stroke::new(1.0_f32, pal::BG_DEEP()));
                            if shown && !active {
                                p.rect_filled(egui::Rect::from_min_size(crow.min, egui::vec2(2.0, crow.height())), 0.0, pal::ACTIVE_BORDER());
                            }
                            checker(&p, th);
                            if let Some(t) = lu.cel_thumbs.get(&(l.id, cid)) {
                                p.image(t.tex.id(), th, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
                            }
                            p.rect_stroke(th, 0.0, egui::Stroke::new(1.0_f32, if shown { pal::TEXT() } else { pal::BORDER() }), egui::StrokeKind::Inside);

                            let ftxt = match first {
                                Some(f) => format!("f {}", f),
                                None => "—".to_string(),
                            };
                            let fr = p.text(
                                egui::pos2(crow.max.x - 10.0, crow.center().y),
                                egui::Align2::RIGHT_CENTER,
                                ftxt,
                                egui::FontId::proportional(10.0),
                                pal::TEXT_DIM(),
                            );
                            nx = th.max.x + 8.0;
                            nw = (fr.min.x - 6.0 - nx).max(20.0);
                            renaming = matches!(&lu.cel_rename, Some((lid, c, _)) if *lid == l.id && *c == cid);
                            if renaming {
                                let nr = egui::Rect::from_min_size(egui::pos2(nx, crow.center().y - 8.5), egui::vec2(nw, 17.0));
                                let first_frame = lu.rename_focus;
                                if let Some((_, _, buf)) = lu.cel_rename.as_mut() {
                                    let te = egui::TextEdit::singleline(buf).font(egui::FontId::proportional(11.0)).margin(egui::vec2(3.0, 1.0));
                                    let r = ui.put(nr, te);
                                    if first_frame {
                                        r.request_focus();
                                    }
                                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                    if esc {
                                        cel_rename_end = true;
                                    } else if enter || (r.lost_focus() && !first_frame) {
                                        cel_rename_commit = Some((i, cid, buf.clone()));
                                        cel_rename_end = true;
                                    }
                                }
                                lu.rename_focus = false;
                            } else {
                                let mut job = egui::text::LayoutJob::simple_singleline(cname.clone(), egui::FontId::proportional(11.0), pal::TEXT());
                                job.wrap.max_width = nw;
                                job.wrap.max_rows = 1;
                                job.wrap.break_anywhere = true;
                                let galley = ui.fonts(|f| f.layout_job(job));
                                let gp = egui::pos2(nx, crow.center().y - galley.size().y * 0.5);
                                p.galley(gp, galley, pal::TEXT());
                            }
                        }

                        let name_rect = egui::Rect::from_min_size(egui::pos2(nx, crow.min.y), egui::vec2(nw, crow.height()));
                        if cresp.clicked() {
                            acts.push(Act::SelectGoto(i, first));
                        }
                        if cresp.double_clicked() && !renaming && cresp.interact_pointer_pos().is_some_and(|pp| name_rect.contains(pp)) {
                            lu.cel_rename = Some((l.id, cid, cname.clone()));
                            lu.rename_focus = true;
                        }
                        if cresp.secondary_clicked() {
                            acts.push(Act::Select(i));
                        }
                        cresp.context_menu(|ui| {
                            ui.set_min_width(230.0);
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            if ui.button("Asignar al frame actual").clicked() {
                                acts.push(Act::CelExpose(i, cid));
                                ui.close_menu();
                            }
                            if ui.add_enabled(first.is_some(), egui::Button::new("Ir a su primer frame")).clicked() {
                                acts.push(Act::SelectGoto(i, first));
                                ui.close_menu();
                            }
                            if ui.add_enabled(first.is_some(), egui::Button::new("Copiar cel")).clicked() {
                                if let Some(f) = first {
                                    acts.push(Act::CelCopy(i, f));
                                }
                                ui.close_menu();
                            }
                            if !l.vector {
                                if ui.button("Pegar imagen en este cel").clicked() {
                                    if first.is_some() {
                                        acts.push(Act::SelectGoto(i, first));
                                    } else {
                                        acts.push(Act::CelExpose(i, cid));
                                    }
                                    acts.push(Act::PasteToCel(i));
                                    ui.close_menu();
                                }
                                if ui.button("Pegar imagen en cel nuevo").clicked() {
                                    acts.push(Act::PasteNewCel(i));
                                    ui.close_menu();
                                }
                                if ui.button("Importar imagen en este cel…").clicked() {
                                    if first.is_some() {
                                        acts.push(Act::SelectGoto(i, first));
                                    } else {
                                        acts.push(Act::CelExpose(i, cid));
                                    }
                                    acts.push(Act::ImportImageToCel(i));
                                    ui.close_menu();
                                }
                            }
                            if ui.button(egui::RichText::new("Eliminar cel").color(pal::DANGER())).clicked() {
                                acts.push(Act::CelDelete(i, cid));
                                ui.close_menu();
                            }
                        });
                    }
                }
            }
        });

        // Fin del arrastre: aplica el destino bajo el puntero.
        if lu.drag.is_some() {
            if drag_finished {
                if let (Some(d), Some((t, z))) = (drag_idx, drop_target) {
                    acts.push(Act::Drop(d, t, z));
                }
                lu.drag = None;
            } else if !ctx.input(|i| i.pointer.any_down()) {
                lu.drag = None;
            } else {
                ctx.request_repaint();
            }
        }

        if lu.cel_thumbs.len() != seen_cels.len() {
            lu.cel_thumbs.retain(|k, _| seen_cels.contains(k));
        }
        if cel_rename_end {
            lu.cel_rename = None;
        }
        if let Some((i, c, s)) = cel_rename_commit {
            acts.push(Act::CelRename(i, c, s));
        }
        if rename_end {
            lu.rename = None;
        }
        if let Some((i, s)) = rename_commit {
            acts.push(Act::Rename(i, s));
        }
        if stale_pending {
            ctx.request_repaint_after(THUMB_REFRESH);
        }
    }

    fn layers_apply(&mut self, acts: Vec<Act>) {
        let mut dirty = false;
        for a in acts {
            if self.doc.is_transforming()
                && !matches!(a, Act::ToggleVis(_) | Act::ToggleExpand(_) | Act::ToggleMaskEnabled(_) | Act::MaskEnable(_) | Act::Tag(_, _) | Act::Rename(_, _) | Act::CelRename(_, _, _) | Act::CelCopy(_, _) | Act::SetMotionParent(_, _))
            {
                self.tf_commit();
            }
            match a {
                Act::Select(i) => {
                    if i < self.doc.layers.len() {
                        if i != self.doc.active {
                            self.doc.edit_mask = false;
                        }
                        self.doc.active = i;
                        dirty = true; // el papel cebolla depende de la capa activa
                    }
                }
                Act::SelectLayer(i) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        self.doc.edit_mask = false;
                        dirty = true;
                    }
                }
                Act::SelectMask(i) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        self.doc.edit_mask = true;
                        dirty = true;
                    }
                }
                Act::ToggleMaskEnabled(i) => {
                    if let Some(l) = self.doc.layers.get(i) {
                        let on = !l.mask_enabled;
                        let prev = self.doc.active;
                        self.doc.active = i;
                        self.doc.set_mask_enabled(on);
                        self.doc.active = prev;
                        dirty = true;
                    }
                }
                Act::ToggleExpand(i) => {
                    if let Some(l) = self.doc.layers.get_mut(i) {
                        l.expanded = !l.expanded;
                    }
                }
                Act::NewFolder => {
                    self.doc.add_folder();
                    dirty = true;
                }
                Act::Group => {
                    self.doc.group_active_into_folder();
                    dirty = true;
                }
                Act::Ungroup(i) => {
                    self.doc.ungroup_folder(i);
                    dirty = true;
                }
                Act::MoveOut(i) => {
                    if let Err(e) = self.doc.move_out_of_folder(i) {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::MergeFolder(i) => {
                    if let Err(e) = self.doc.merge_folder(i) {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::MaskAdd => {
                    if let Err(e) = self.doc.add_mask() {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::MaskSel => {
                    if let Err(e) = self.doc.mask_selection() {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::MaskApply => {
                    if let Err(e) = self.doc.apply_mask() {
                        self.status_msg = e.into();
                    }
                    self.doc.edit_mask = false;
                    dirty = true;
                }
                Act::MaskDelete => {
                    if let Err(e) = self.doc.delete_mask() {
                        self.status_msg = e.into();
                    }
                    self.doc.edit_mask = false;
                    dirty = true;
                }
                Act::MaskEnable(on) => {
                    self.doc.set_mask_enabled(on);
                    dirty = true;
                }
                Act::MaskInvert => {
                    if let Err(e) = self.doc.invert_mask() {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::SetEditMask(on) => {
                    self.doc.edit_mask = on && self.doc.active_has_mask();
                    dirty = true;
                }
                Act::Drop(from, to, zone) => {
                    let r = match zone {
                        DropZone::Above => self.doc.move_layer_above(from, to),
                        DropZone::Below => self.doc.move_layer_below(from, to),
                        DropZone::Into => self.doc.move_layer_into(from, to),
                    };
                    if let Err(e) = r {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::ToggleVis(i) => {
                    if let Some(l) = self.doc.layers.get_mut(i) {
                        l.visible = !l.visible;
                        dirty = true;
                    }
                }
                Act::Duplicate => {
                    self.doc.duplicate_layer();
                    dirty = true;
                }
                Act::Rasterize => {
                    if self.doc.active_is_vector() {
                        if let Err(e) = self.doc.rasterize_vector_layer() {
                            self.status_msg = e.into();
                        }
                    } else {
                        self.text_rasterize_active();
                    }
                    dirty = true;
                }
                Act::MergeDown => {
                    if let Err(e) = self.doc.merge_down() {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::Clear => {
                    self.clear_active_cel();
                    dirty = true;
                }
                Act::Delete => {
                    self.doc.delete_layer();
                    dirty = true;
                }
                Act::Tag(i, c) => {
                    if let Some(l) = self.doc.layers.get_mut(i) {
                        l.color_tag = c;
                    }
                }
                Act::SetMotionParent(id, pid) => {
                    if let Err(e) = self.doc.set_motion_parent(id, pid) {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::NewCel => {
                    if let Err(e) = self.doc.anim_new_cel(self.doc.frame) {
                        self.status_msg = e.into();
                    }
                    dirty = true;
                }
                Act::SelectGoto(i, f) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        if let Some(f) = f {
                            self.set_frame(f);
                        }
                        dirty = true;
                    }
                }
                Act::CelExpose(i, c) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        if let Err(e) = self.doc.anim_expose(self.doc.frame, c) {
                            self.status_msg = e.into();
                        }
                        dirty = true;
                    }
                }
                Act::CelCopy(i, f) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        match self.doc.anim_copy(f) {
                            Ok(()) => {
                                self.ui.shared_clip.single_cel = self.doc.cel_clipboard().cloned();
                            }
                            Err(e) => {
                                self.status_msg = e.into();
                            }
                        }
                    }
                }
                Act::CelDelete(i, c) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        if let Err(e) = self.doc.anim_delete_cel(c) {
                            self.status_msg = e.into();
                        }
                        dirty = true;
                    }
                }
                Act::CelRename(i, c, s) => {
                    let s = s.trim();
                    if i < self.doc.layers.len() && !s.is_empty() {
                        self.doc.active = i;
                        self.doc.anim_rename_cel(c, s.to_string());
                    }
                }
                Act::PasteToCel(i) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        self.doc.edit_mask = false;
                        self.edit_paste_into_cel();
                        dirty = true;
                    }
                }
                Act::PasteNewCel(i) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        self.doc.edit_mask = false;
                        self.edit_paste_new_cel();
                        dirty = true;
                    }
                }
                Act::ImportImageToCel(i) => {
                    if i < self.doc.layers.len() {
                        self.doc.active = i;
                        self.doc.edit_mask = false;
                        self.import_image_into_cel(false);
                        dirty = true;
                    }
                }
                Act::Rename(i, s) => {
                    if let Some(l) = self.doc.layers.get_mut(i) {
                        let s = s.trim();
                        if !s.is_empty() {
                            l.name = s.to_string();
                        }
                    }
                }
            }
        }
        if dirty {
            self.doc.mark_all_dirty();
        }
    }
}
