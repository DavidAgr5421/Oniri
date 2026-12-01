//! Dock izquierdo: subherramientas + propiedad de herramienta + color.
#![allow(unused_imports)]
use super::prelude::*;
use super::PanelDim;
use crate::brush::{render_polyline, BrushGroup};
use crate::tiles::FlatCanvas;
use egui::{Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};
use std::ops::RangeInclusive;

const HEADER_H: f32 = 28.0;
const PREVIEW_W: u32 = 240;
const PREVIEW_H: u32 = 56;
const COLOR_BODY_H: f32 = 300.0;
/// Alto mínimo reservado a "Propiedad de herramienta" (el resto se alcanza con scroll).
const PROPS_MIN_H: f32 = 140.0;
const SUBTOOLS_MIN_H: f32 = 70.0;
const GROUPS: [&str; 9] = ["Todas", "Pluma", "Lápiz", "Acuar.", "Tinta", "Aeróg.", "Goma", "Gruesa", "Decor."];
const ALL_PRESETS: [BrushPreset; 37] = BrushPreset::ALL;
const QUICK_SIZES: [f32; 8] = [3.0, 5.0, 8.0, 12.0, 18.0, 28.0, 45.0, 70.0];
const HARDNESS: [f32; 5] = [0.1, 0.35, 0.6, 0.8, 1.0];

/// Estado del dock izquierdo.
pub(crate) struct DockUi {
    // TODO: enlazar con rail (`self.ui.rail.dock_open`) cuando exista ese campo.
    pub open: bool,
    /// Alto de las subherramientas elegido con el divisor; `None` = proporcional a la ventana.
    pub subtools_h: Option<f32>,
    /// Grupo activo de pestañas (índice en GROUPS).
    pub group: usize,
    preview_sig: u64,
    preview_tex: Option<egui::TextureHandle>,
    preview_buf: Vec<u8>,
}

impl Default for DockUi {
    fn default() -> Self {
        Self {
            open: true,
            subtools_h: None,
            group: 0,
            preview_sig: 0,
            preview_tex: None,
            preview_buf: Vec::new(),
        }
    }
}

fn in_group(group: usize, p: BrushPreset) -> bool {
    group == 0 || p.group() == BrushGroup::ALL[(group - 1).min(7)]
}

/// Pestaña que debe mostrarse con el preset `p`: se conserva la actual si ya lo contiene
/// (incluida "Todas"); si no, la de su grupo.
fn group_for(current: usize, p: BrushPreset) -> usize {
    if in_group(current, p) {
        current
    } else {
        BrushGroup::ALL.iter().position(|g| *g == p.group()).map_or(0, |i| i + 1)
    }
}

/// Reparto vertical del dock para un alto disponible: (alto del bloque de color,
/// alto automático de subherramientas, máximo que admite el divisor).
fn dock_heights(avail: f32) -> (f32, f32, f32) {
    let color = (HEADER_H + COLOR_BODY_H).min(avail * 0.36);
    let max = (avail - color - PROPS_MIN_H).max(SUBTOOLS_MIN_H);
    let auto = (avail * 0.42).clamp(220.0, 400.0).min(max);
    (color, auto, max)
}

fn preset_icon(p: BrushPreset) -> Icon {
    match p {
        BrushPreset::GPen | BrushPreset::RealGPen | BrushPreset::NibPen => Icon::GPen,
        BrushPreset::MaruPen | BrushPreset::Marker | BrushPreset::FlatMarker | BrushPreset::BrushPen | BrushPreset::DryInk => Icon::MaruPen,
        BrushPreset::TexturedPen | BrushPreset::RoughPen => Icon::TexturedPen,
        BrushPreset::Calligraphy => Icon::Calligraphy,
        BrushPreset::HardEraser => Icon::HardEraser,
        BrushPreset::SoftEraser | BrushPreset::KneadedEraser => Icon::SoftEraser,
        _ => match p.group() {
            BrushGroup::Lapiz => Icon::Pencil,
            BrushGroup::Aerografo => Icon::Airbrush,
            BrushGroup::Acuarela => Icon::TexturedPen,
            _ => Icon::GPen,
        },
    }
}

/// Cabecera de sección de 28 px: icono + título en mayúsculas.
fn section_head(ui: &mut Ui, icon: Icon, title: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), HEADER_H), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, pal::BG_SECTION_HEADER());
    theme::paint_icon(
        p,
        Rect::from_center_size(Pos2::new(rect.left() + 17.0, rect.center().y), Vec2::splat(13.0)),
        icon,
        pal::TEXT_DIM(),
    );
    p.text(
        Pos2::new(rect.left() + 30.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title.to_uppercase(),
        FontId::proportional(11.0),
        pal::TEXT_DIM(),
    );
}

/// Slider minimalista: pista 4 px, parte llena, pulgar redondo de 12 px.
pub(super) fn oniri_slider(ui: &mut Ui, v: &mut f32, range: RangeInclusive<f32>) -> Response {
    let (lo, hi) = (*range.start(), *range.end());
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 16.0), Sense::click_and_drag());
    let (x0, x1) = (rect.left() + 6.0, rect.right() - 6.0);
    if resp.is_pointer_button_down_on() || resp.dragged() {
        if let Some(p) = resp.interact_pointer_pos() {
            let t = ((p.x - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
            let nv = lo + t * (hi - lo);
            if nv != *v {
                *v = nv;
                resp.mark_changed();
            }
        }
    }
    let t = ((*v - lo) / (hi - lo).max(f32::EPSILON)).clamp(0.0, 1.0);
    let tx = x0 + t * (x1 - x0);
    let cy = rect.center().y;
    let p = ui.painter();
    let track = Rect::from_min_max(Pos2::new(x0, cy - 2.0), Pos2::new(x1, cy + 2.0));
    p.rect_filled(track, 2.0, pal::BORDER());
    p.rect_filled(Rect::from_min_max(track.min, Pos2::new(tx, track.max.y)), 2.0, pal::ACTIVE_BORDER());
    let hot = resp.hovered() || resp.dragged();
    p.circle_filled(Pos2::new(tx, cy), 6.0, if hot { pal::TEXT() } else { pal::HIGHLIGHT() });
    p.circle_stroke(Pos2::new(tx, cy), 6.0, Stroke::new(1.0_f32, pal::ACTIVE_BORDER()));
    resp
}

/// Valor editable (clic = editar) alineado a la derecha, en HIGHLIGHT monoespaciado.
pub(super) fn value_drag(ui: &mut Ui, v: &mut f32, range: RangeInclusive<f32>, suffix: &str, decimals: usize) -> Response {
    ui.scope(|ui| {
        ui.style_mut().override_font_id = Some(FontId::monospace(11.0));
        let w = &mut ui.visuals_mut().widgets;
        for s in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            s.weak_bg_fill = Color32::TRANSPARENT;
            s.bg_fill = Color32::TRANSPARENT;
            s.bg_stroke = Stroke::NONE;
            s.fg_stroke.color = pal::HIGHLIGHT();
        }
        ui.spacing_mut().interact_size.y = 16.0;
        ui.add(
            egui::DragValue::new(v)
                .range(range)
                .speed(0.3)
                .fixed_decimals(decimals)
                .suffix(suffix),
        )
    })
    .inner
}

/// Fila "etiqueta ... valor".
pub(super) fn value_row(ui: &mut Ui, label: &str, value: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
        ui.label(egui::RichText::new(label).size(11.0).color(pal::TEXT_DIM()));
        ui.with_layout(Layout::right_to_left(Align::Center), value);
    });
}

fn sig_of(s: &BrushSettings, c: [f32; 3], transparent: bool) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.preset.hash(&mut h);
    transparent.hash(&mut h);
    format!("{:?}", s.params).hash(&mut h);
    for f in c {
        f.to_bits().hash(&mut h);
    }
    h.finish()
}

/// Pinta una curva en S con el motor real y la compone sobre papel blanco.
fn render_preview(buf: &mut Vec<u8>, s: &BrushSettings, color: [f32; 3], transparent: bool) -> egui::ColorImage {
    let (w, h) = (PREVIEW_W, PREVIEW_H);
    buf.clear();
    buf.resize((w * h * 4) as usize, 0);
    let erase = s.preset.is_eraser() || transparent;
    if erase {
        // El borrador necesita algo que borrar: pre-rellena con gris y borra una curva.
        for px in buf.chunks_exact_mut(4) {
            px.copy_from_slice(&[0x8E, 0x8A, 0xA8, 255]);
        }
    }
    let mut ps = s.clone();
    ps.size = ps.size.min(30.0);
    let col = [
        (color[0].clamp(0.0, 1.0) * 255.0) as u8,
        (color[1].clamp(0.0, 1.0) * 255.0) as u8,
        (color[2].clamp(0.0, 1.0) * 255.0) as u8,
        255,
    ];
    {
        let mut canvas = FlatCanvas { buf: &mut buf[..], w, h };
        let n = 56;
        let pt = |t: f32| {
            let x = 12.0 + t * (w as f32 - 24.0);
            let y = h as f32 * 0.5 - (t * std::f32::consts::TAU).sin() * h as f32 * 0.26;
            Pos2::new(x, y)
        };
        let press = |t: f32| {
            if t < 0.3 {
                0.2 + 0.8 * (t / 0.3)
            } else {
                1.0 - 0.7 * ((t - 0.3) / 0.7)
            }
        };
        let pts: Vec<(Pos2, f32)> = (0..=n).map(|i| { let t = i as f32 / n as f32; (pt(t), press(t)) }).collect();
        render_polyline(&mut canvas, &ps.params, col, erase, &pts);
    }
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in buf.chunks_exact(4) {
        let a = px[3] as u32;
        for &c in &px[..3] {
            rgb.push(((c as u32 * a + 255 * (255 - a)) / 255) as u8);
        }
    }
    egui::ColorImage::from_rgb([w as usize, h as usize], &rgb)
}

impl OniriApp {
    /// La pestaña de grupo sigue a la herramienta elegida por atajo o desde el riel.
    pub(crate) fn follow_dock_group(&mut self) {
        self.ui.dock.group = group_for(self.ui.dock.group, self.brush_settings.preset);
    }

    pub(crate) fn left_dock(&mut self, ctx: &egui::Context) {
        if !self.ui.rail.dock_open {
            return;
        }
        let lay = &self.appearance.layout;
        let (id, width, swapped) = (lay.panel_id("left_dock"), lay.left_dock_width, lay.swap_side_panels);
        let panel = if swapped { egui::SidePanel::right(id) } else { egui::SidePanel::left(id) };
        let out = panel
            .resizable(true)
            .default_width(width)
            .width_range(160.0..=600.0)
            .frame(egui::Frame::NONE.fill(pal::BG_DOCK()).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let avail = ui.available_height();
                let (color_h, auto_h, max_h) = dock_heights(avail);
                egui::TopBottomPanel::bottom("dock_color")
                    .resizable(false)
                    .exact_height(color_h)
                    .frame(egui::Frame::NONE.fill(pal::BG_DOCK()))
                    .show_inside(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                        section_head(ui, Icon::Eyedropper, "Color");
                        egui::ScrollArea::vertical()
                            .id_salt("dock_color_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.color_section(ui));
                    });
                egui::CentralPanel::default().frame(egui::Frame::NONE).show_inside(ui, |ui| {
                    let h = self.ui.dock.subtools_h.unwrap_or(auto_h).clamp(SUBTOOLS_MIN_H, max_h);
                    self.subtools_section(ui, h, max_h);
                    self.properties_section(ui);
                });
            });
        self.sync_panel_size(PanelDim::LeftDock, out.response.rect.width());
    }

    fn subtools_section(&mut self, ui: &mut Ui, h: f32, max_h: f32) {
        let w = ui.available_width();
        ui.allocate_ui_with_layout(Vec2::new(w, h), Layout::top_down(Align::Min), |ui| {
            ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            section_head(ui, Icon::GPen, "Subherramientas");
            match self.tool_mode {
                ToolMode::Fill => return self.fill_subtools(ui),
                ToolMode::Select => return self.select_subtools(ui),
                ToolMode::Move => return self.transform_subtools(ui),
                ToolMode::Shape | ToolMode::Rotate => return self.shape_subtools(ui),
                ToolMode::Gradient => return self.gradient_subtools(ui),
                ToolMode::Ruler => return self.ruler_subtools(ui),
                ToolMode::Liquify => return self.liquify_subtools(ui),
                ToolMode::Blend => return self.blend_subtools(ui),
                ToolMode::Text => return self.text_subtools(ui),
                _ => {}
            }

            // Pestañas de grupo.
            // Las pestañas se reparten en varias filas si no caben.
            let tab_w: Vec<f32> = GROUPS.iter().map(|n| ui.painter().layout_no_wrap(n.to_string(), FontId::proportional(10.5), pal::TEXT_DIM()).size().x + 12.0).collect();
            let (mut tab_rows, mut tx_) = (1usize, 6.0f32);
            for tw in &tab_w {
                if tx_ + tw > w - 2.0 && tx_ > 6.0 {
                    tab_rows += 1;
                    tx_ = 6.0;
                }
                tx_ += tw + 2.0;
            }
            let tabs_h = 6.0 + tab_rows as f32 * 21.0;
            let (trect, _) = ui.allocate_exact_size(Vec2::new(w, tabs_h), Sense::hover());
            let mut x = trect.left() + 6.0;
            let mut tab_row = 0usize;
            for (i, name) in GROUPS.iter().enumerate() {
                if x + tab_w[i] > trect.right() - 2.0 && x > trect.left() + 6.0 {
                    x = trect.left() + 6.0;
                    tab_row += 1;
                }
                let r = Rect::from_min_size(
                    Pos2::new(x, trect.top() + 3.0 + tab_row as f32 * 21.0),
                    Vec2::new(tab_w[i], 18.0),
                );
                let resp = ui.interact(r, ui.id().with(("grp", i)), Sense::click());
                let active = self.ui.dock.group == i;
                let p = ui.painter();
                if active {
                    p.rect_filled(r, CornerRadius::same(4), pal::BG_WIDGET());
                } else if resp.hovered() {
                    p.rect_filled(r, CornerRadius::same(4), pal::BG_HOVER());
                }
                let col = if active { pal::HIGHLIGHT() } else { pal::TEXT_DIM() };
                p.text(r.center(), egui::Align2::CENTER_CENTER, *name, FontId::proportional(10.5), col);
                if resp.clicked() {
                    self.ui.dock.group = i;
                }
                x = r.right() + 2.0;
            }

            // Lista de subherramientas.
            let list_h = (h - HEADER_H - tabs_h - 6.0).max(20.0);
            let group = self.ui.dock.group;
            let active_preset = self.brush_settings.preset;
            let cur_size = self.brush_settings.size;
            let mut pick: Option<BrushPreset> = None;
            let mut deco_cat = if group == 8 { self.ui.decoration.category } else { None };
            egui::ScrollArea::vertical()
                .id_salt("subtools_list")
                .max_height(list_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(0.0, 2.0);
                    if group == 8 {
                        super::tool_decoration::category_bar(ui, &mut deco_cat);
                    }
                    let deco_ok = |p: &BrushPreset| match (p, deco_cat) {
                        (BrushPreset::Deco(d), Some(c)) => d.category() == c,
                        _ => true,
                    };
                    for p in ALL_PRESETS.into_iter().chain(crate::brush_engine::decoration::DecoPreset::ALL.map(BrushPreset::Deco)).filter(|p| in_group(group, *p) && deco_ok(p)) {
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.0), Sense::click());
                        let rect = rect.shrink2(Vec2::new(4.0, 0.0));
                        let active = p == active_preset;
                        let painter = ui.painter();
                        if active {
                            painter.rect(
                                rect,
                                CornerRadius::same(4),
                                pal::ACTIVE_FILL(),
                                Stroke::new(1.0_f32, pal::ACTIVE_BORDER()),
                                egui::StrokeKind::Inside,
                            );
                        } else if resp.hovered() {
                            painter.rect_filled(rect, CornerRadius::same(4), pal::BG_HOVER());
                        }
                        let fg = if active { pal::TEXT() } else { pal::TEXT_DIM() };
                        theme::paint_icon(
                            painter,
                            Rect::from_center_size(Pos2::new(rect.left() + 14.0, rect.center().y), Vec2::splat(14.0)),
                            preset_icon(p),
                            fg,
                        );
                        painter.text(
                            Pos2::new(rect.left() + 28.0, rect.center().y),
                            egui::Align2::LEFT_CENTER,
                            p.name(),
                            FontId::proportional(11.5),
                            if active { pal::TEXT() } else { pal::TEXT() },
                        );
                        let size = if active { cur_size } else { BrushSettings::from_preset(p).size };
                        let badge = format!("{}", size.round() as i32);
                        let g = painter.layout_no_wrap(badge, FontId::monospace(9.5), pal::HIGHLIGHT());
                        let br = Rect::from_center_size(
                            Pos2::new(rect.right() - 7.0 - (g.size().x + 8.0) * 0.5, rect.center().y),
                            Vec2::new(g.size().x + 8.0, g.size().y + 4.0),
                        );
                        painter.rect_filled(br, CornerRadius::same(3), pal::BG_INPUT());
                        painter.galley(br.center() - g.size() * 0.5, g, pal::HIGHLIGHT());
                        if resp.clicked() {
                            pick = Some(p);
                        }
                    }
                });
            if group == 8 {
                self.ui.decoration.category = deco_cat;
            }
            if let Some(p) = pick {
                self.brush_settings = BrushSettings::from_preset(p);
                self.tool_mode = if p.is_eraser() { ToolMode::Eraser } else { ToolMode::Brush };
            }

            // Divisor arrastrable (6 px).
            let (srect, sresp) = ui.allocate_exact_size(Vec2::new(w, 6.0), Sense::drag());
            if sresp.hovered() || sresp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
            }
            if sresp.dragged() {
                self.ui.dock.subtools_h = Some((h + sresp.drag_delta().y).clamp(SUBTOOLS_MIN_H, max_h));
            }
            let line = if sresp.hovered() || sresp.dragged() { pal::ACTIVE_BORDER() } else { pal::BORDER() };
            ui.painter().hline(srect.x_range(), srect.center().y, Stroke::new(1.0_f32, line));
        });
    }

    /// Subherramientas del relleno: presets de referencia (como en Clip Studio).
    fn fill_subtools(&mut self, ui: &mut Ui) {
        use super::tool_select::FillKind;
        use crate::document::FillReference;
        let presets = [
            ("Referir otras capas", FillKind::Bucket, FillReference::AllLayers),
            ("Solo capa editada", FillKind::Bucket, FillReference::Editing),
            ("Capas de referencia", FillKind::Bucket, FillReference::ReferenceLayers),
            ("Cerrar y rellenar", FillKind::Enclose, self.fill_opts.reference),
            ("Relleno con lazo", FillKind::Lasso, self.fill_opts.reference),
            ("Rellenar restante", FillKind::Leftover, self.fill_opts.reference),
        ];
        egui::Frame::NONE.inner_margin(Margin::symmetric(6, 6)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 3.0);
            for (name, kind, r) in presets {
                let cur = self.ui.select.fill.kind;
                let active = cur == kind && (kind != FillKind::Bucket || self.fill_opts.reference == r);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
                let p = ui.painter();
                let (bg, border) = if active {
                    (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER())
                } else if resp.hovered() {
                    (pal::BG_HOVER(), pal::BORDER())
                } else {
                    (Color32::TRANSPARENT, Color32::TRANSPARENT)
                };
                p.rect_filled(rect, 4.0, bg);
                p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
                p.text(
                    Pos2::new(rect.left() + 10.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(11.5),
                    if active { pal::TEXT() } else { pal::TEXT_DIM() },
                );
                if resp.clicked() {
                    self.ui.select.fill.kind = kind;
                    if kind == FillKind::Bucket {
                        self.fill_opts.reference = r;
                    }
                }
            }
        });
    }

    /// Propiedades del relleno: referencia, margen de color, cerrar huecos, escalado de área.
    fn fill_properties(&mut self, ui: &mut Ui) {
        use super::tool_select::FillKind;
        use crate::document::FillReference;
        let kind = self.ui.select.fill.kind;
        let o = &mut self.fill_opts;
        value_row(ui, "Referir a", |ui| {
            egui::ComboBox::from_id_salt("fill_ref")
                .selected_text(o.reference.name())
                .width(140.0)
                .show_ui(ui, |ui| {
                    for r in FillReference::ALL {
                        ui.selectable_value(&mut o.reference, r, r.name());
                    }
                });
        });
        ui.add_space(4.0);
        if kind == FillKind::Lasso {
            ui.label(
                egui::RichText::new("Arrastra un lazo: el polígono se rellena directamente con el color principal (respeta la selección).")
                    .size(10.5)
                    .color(pal::TEXT_DIM()),
            );
            return;
        }
        if kind == FillKind::Bucket {
            value_row(ui, "Margen de color", |ui| {
                value_drag(ui, &mut o.tolerance, 0.0..=100.0, " %", 0);
            });
            oniri_slider(ui, &mut o.tolerance, 0.0..=100.0);
        }
        let mut gap = if kind == FillKind::Bucket { o.close_gap } else { self.ui.select.fill.gap } as f32;
        value_row(ui, "Cerrar huecos", |ui| {
            value_drag(ui, &mut gap, 0.0..=12.0, " px", 0);
        });
        oniri_slider(ui, &mut gap, 0.0..=12.0);
        if kind == FillKind::Bucket {
            o.close_gap = gap.round() as i32;
        } else {
            self.ui.select.fill.gap = gap.round() as i32;
        }
        let o = &mut self.fill_opts;
        if kind == FillKind::Leftover {
            let f = &mut self.ui.select.fill;
            value_row(ui, "Tamaño del pincel", |ui| {
                value_drag(ui, &mut f.size, 1.0..=300.0, " px", 0);
            });
            oniri_slider(ui, &mut f.size, 1.0..=300.0);
            let mut dust = f.dust as f32;
            value_row(ui, "Tamaño del polvo", |ui| {
                value_drag(ui, &mut dust, 0.0..=100.0, " px", 0);
            });
            oniri_slider(ui, &mut dust, 0.0..=100.0);
            f.dust = dust.round() as i32;
        }
        let mut scale = o.area_scaling as f32;
        value_row(ui, "Escalado de área", |ui| {
            value_drag(ui, &mut scale, -8.0..=8.0, " px", 0);
        });
        oniri_slider(ui, &mut scale, -8.0..=8.0);
        o.area_scaling = scale.round() as i32;
        ui.checkbox(&mut o.exclude_draft, egui::RichText::new("Excluir capas borrador").size(11.0));
        ui.add_space(6.0);
        let hint = match kind {
            FillKind::Enclose => "Arrastra un lazo alrededor del área: se rellenan las zonas cerradas por líneas que quedan dentro.",
            FillKind::Leftover => "Pinta sobre los huecos sin rellenar entre zonas ya rellenas para completarlos con el color principal.",
            _ => "",
        };
        if !hint.is_empty() {
            ui.label(egui::RichText::new(hint).size(10.5).color(pal::TEXT_DIM()));
            return;
        }
        ui.label(
            egui::RichText::new("Clic en el lienzo para rellenar con el color principal. Con \"Referir otras capas\", las líneas de cualquier capa visible delimitan el área.")
                .size(10.5)
                .color(pal::TEXT_DIM()),
        );
    }

    fn properties_section(&mut self, ui: &mut Ui) {
        section_head(ui, Icon::Draft, "Propiedad de herramienta");
        egui::ScrollArea::vertical()
            .id_salt("tool_props_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE.inner_margin(Margin::symmetric(10, 8)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    if self.tool_mode == ToolMode::Fill {
                        self.fill_properties(ui);
                    } else if self.tool_mode == ToolMode::Select {
                        self.select_properties(ui);
                    } else if self.tool_mode == ToolMode::Move {
                        self.transform_properties(ui);
                    } else if matches!(self.tool_mode, ToolMode::Shape | ToolMode::Rotate) {
                        self.shape_properties(ui);
                    } else if self.tool_mode == ToolMode::Gradient {
                        self.gradient_properties(ui);
                    } else if self.tool_mode == ToolMode::Ruler {
                        self.ruler_properties(ui);
                    } else if self.tool_mode == ToolMode::Liquify {
                        self.liquify_properties(ui);
                    } else if self.tool_mode == ToolMode::Blend {
                        self.blend_properties(ui);
                    } else if self.tool_mode == ToolMode::Text {
                        self.text_properties(ui);
                    } else {
                        if self.ink_transparent() {
                            ui.label(egui::RichText::new("Modo transparente: el trazo borra (C para volver al color)").size(11.0).color(pal::HIGHLIGHT()));
                        }
                        self.stroke_preview(ui);
                        self.property_controls(ui);
                    }
                });
            });
    }

    fn stroke_preview(&mut self, ui: &mut Ui) {
        let transparent = self.ink_transparent();
        let sig = sig_of(&self.brush_settings, self.brush_color, transparent);
        let dock = &mut self.ui.dock;
        if dock.preview_tex.is_none() || dock.preview_sig != sig {
            let img = render_preview(&mut dock.preview_buf, &self.brush_settings, self.brush_color, transparent);
            match &mut dock.preview_tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => {
                    dock.preview_tex = Some(ui.ctx().load_texture("oniri_stroke_preview", img, egui::TextureOptions::LINEAR))
                }
            }
            dock.preview_sig = sig;
        }
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), PREVIEW_H as f32), Sense::hover());
        if let Some(t) = &dock.preview_tex {
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(4), Color32::WHITE);
            p.image(
                t.id(),
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            p.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.0_f32, pal::BORDER()), egui::StrokeKind::Inside);
        }
    }

    fn property_controls(&mut self, ui: &mut Ui) {
        let s = &mut self.brush_settings;

        // (b) Tamaño.
        value_row(ui, "Tamaño del pincel", |ui| {
            value_drag(ui, &mut s.size, 1.0..=200.0, " px", 0);
        });
        if oniri_slider(ui, &mut s.size, 1.0..=200.0).changed() {
            s.size = s.size.round().clamp(1.0, 200.0);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(3.0, 0.0);
            let cw = ((ui.available_width() - 3.0 * 7.0) / 8.0).max(14.0);
            for q in QUICK_SIZES {
                let (r, resp) = ui.allocate_exact_size(Vec2::new(cw, 18.0), Sense::click());
                let active = (s.size - q).abs() < 0.5;
                let p = ui.painter();
                let bg = if active {
                    pal::ACTIVE_FILL()
                } else if resp.hovered() {
                    pal::BG_HOVER()
                } else {
                    pal::BG_WIDGET()
                };
                p.rect_filled(r, CornerRadius::same(3), bg);
                p.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{}", q as i32),
                    FontId::proportional(9.0),
                    if active { pal::TEXT() } else { pal::TEXT_DIM() },
                );
                if resp.clicked() {
                    s.size = q;
                }
            }
        });

        // (c) Opacidad.
        let mut pct = s.opacity * 100.0;
        value_row(ui, "Opacidad", |ui| {
            value_drag(ui, &mut pct, 1.0..=100.0, " %", 0);
        });
        oniri_slider(ui, &mut pct, 1.0..=100.0);
        s.opacity = (pct.round() / 100.0).clamp(0.01, 1.0);

        // (d) Densidad (flow).
        let mut fpct = s.flow * 100.0;
        value_row(ui, "Densidad", |ui| {
            value_drag(ui, &mut fpct, 1.0..=100.0, " %", 0);
        });
        oniri_slider(ui, &mut fpct, 1.0..=100.0);
        s.flow = (fpct.round() / 100.0).clamp(0.01, 1.0);

        // (e) Dureza.
        ui.label(egui::RichText::new("Dureza").size(11.0).color(pal::TEXT_DIM()));
        let nearest = HARDNESS
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 - s.hardness).abs().total_cmp(&(b.1 - s.hardness).abs()))
            .map(|(i, _)| i)
            .unwrap_or(0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
            for (i, v) in HARDNESS.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
                let p = ui.painter();
                let active = i == nearest;
                if active {
                    p.rect(
                        r,
                        CornerRadius::same(4),
                        pal::ACTIVE_FILL(),
                        Stroke::new(1.0_f32, pal::ACTIVE_BORDER()),
                        egui::StrokeKind::Inside,
                    );
                } else if resp.hovered() {
                    p.rect_filled(r, CornerRadius::same(4), pal::BG_HOVER());
                }
                let rad = 11.0 * (0.4 + 0.6 * *v);
                let col = if active { pal::HIGHLIGHT() } else { pal::TEXT_DIM() };
                p.circle_filled(r.center(), rad.min(10.0), col.gamma_multiply(0.35 + 0.65 * *v));
                if resp.clicked() {
                    s.hardness = *v;
                }
            }
        });

        // (e2) Intervalo (% del tamaño).
        let mut ipct = s.interval * 100.0;
        value_row(ui, "Intervalo", |ui| {
            value_drag(ui, &mut ipct, 1.0..=300.0, " %", 0);
        });
        if oniri_slider(ui, &mut ipct, 1.0..=300.0).changed() || ipct != s.interval * 100.0 {
            s.interval = (ipct / 100.0).max(0.01);
        }

        // (f) Estabilización.
        value_row(ui, "Estabilización", |ui| {
            value_drag(ui, &mut s.stabilization, 0.0..=40.0, "", 1);
        });
        if oniri_slider(ui, &mut s.stabilization, 0.0..=40.0).changed() {
            s.stabilization = (s.stabilization * 2.0).round() / 2.0;
        }

        // (f2) Inicio y fin (afinado inicial, como "Starting and ending" de Clip Studio).
        let mut taper_on = s.taper_start > 0.0;
        value_row(ui, "Inicio y fin", |ui| {
            if taper_on {
                value_drag(ui, &mut s.taper_start, 1.0..=120.0, " px", 0);
            }
        });
        if ui
            .checkbox(&mut taper_on, egui::RichText::new("Afinar el inicio del trazo").size(11.0).color(pal::TEXT_DIM()))
            .changed()
        {
            s.taper_start = if taper_on { 20.0 } else { 0.0 };
        }
        if taper_on {
            oniri_slider(ui, &mut s.taper_start, 1.0..=120.0);
            let mut pct = s.taper_min * 100.0;
            value_row(ui, "Tamaño inicial", |ui| {
                value_drag(ui, &mut pct, 5.0..=100.0, " %", 0);
            });
            if oniri_slider(ui, &mut pct, 5.0..=100.0).changed() || pct != s.taper_min * 100.0 {
                s.taper_min = (pct / 100.0).clamp(0.05, 1.0);
            }
        }

        // (g) Presión.
        let mut ps = s.size_fx.pressure.is_some();
        if ui.checkbox(&mut ps, egui::RichText::new("Tamaño por presión").size(11.0).color(pal::TEXT_DIM())).changed() {
            s.size_fx.pressure = ps.then(crate::brush_engine::Curve::linear);
        }
        let mut pf = s.flow_fx.pressure.is_some();
        if ui.checkbox(&mut pf, egui::RichText::new("Opacidad por presión").size(11.0).color(pal::TEXT_DIM())).changed() {
            s.flow_fx.pressure = pf.then(crate::brush_engine::Curve::linear);
        }
        if ui.small_button("Lápiz y tableta…").on_hover_text("Presión, inclinación y borrador del lápiz").clicked() {
            self.open_pen_dialog();
        }
        self.brush_advanced_controls(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_heights_leave_room_for_everything() {
        for avail in [500.0_f32, 600.0, 750.0, 1000.0, 1400.0] {
            let (color, auto, max) = dock_heights(avail);
            assert!(color >= 150.0 && auto <= max && auto >= 170.0, "{avail}: {color} {auto} {max}");
            assert!(avail - color - auto >= PROPS_MIN_H - 0.01, "{avail}");
        }
    }

    #[test]
    fn dock_group_follows_preset() {
        // "Todas" y la pestaña que ya contiene el preset se conservan.
        assert_eq!(group_for(0, BrushPreset::GPen), 0);
        assert_eq!(group_for(1, BrushPreset::GPen), 1);
        // Desde Decoración, B / E / P vuelven al grupo del preset.
        assert_eq!(group_for(8, BrushPreset::GPen), 1);
        assert_eq!(group_for(8, BrushPreset::HardEraser), 6);
        assert_eq!(group_for(8, BrushPreset::Airbrush), 5);
    }
}
