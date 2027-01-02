//! Contenido de los paneles "Subherramientas", "Propiedad de herramienta" y "Color".
#![allow(unused_imports)]
use super::prelude::*;
use super::rail::{Glyph, ToolIcon};
use super::subtool_cfg::{gear_button, row_background, subtool_list, subtool_row_icon, GEAR_W, ROW_H};
use super::tool_memory::Family;
use super::widgets;
use crate::brush::{render_polyline, BrushGroup};
use crate::tiles::FlatCanvas;
use egui::{Align, Color32, CornerRadius, FontId, Layout, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2};

const PREVIEW_W: u32 = 240;
const PREVIEW_H: u32 = 56;
/// Alto de la cabecera y de la barra inferior de "Propiedad de herramienta".
const HEADER_H: f32 = 24.0;
const FOOTER_H: f32 = 29.0;
/// Alto de una fila de pestañas de grupo (incluida la regla inferior).
const TAB_ROW_H: f32 = 22.0;
const GROUPS: [&str; 9] = ["Todas", "Pluma", "Lápiz", "Acuar.", "Tinta", "Aeróg.", "Goma", "Gruesa", "Decor."];
const ALL_PRESETS: [BrushPreset; 37] = BrushPreset::ALL;
const QUICK_SIZES: [f32; 8] = [3.0, 5.0, 8.0, 12.0, 18.0, 28.0, 45.0, 70.0];
const HARDNESS: [f32; 5] = [0.1, 0.35, 0.6, 0.8, 1.0];

/// Estado de los paneles de herramienta.
pub(crate) struct DockUi {
    /// Pestaña activa (índice en GROUPS) de cada herramienta de pincel.
    pub groups: [usize; 5],
    pub vector_brush_group: usize,
    preview_sig: u64,
    preview_tex: Option<egui::TextureHandle>,
    preview_buf: Vec<u8>,
}

impl Default for DockUi {
    fn default() -> Self {
        Self {
            groups: [1, 2, 0, 8, 6],
            vector_brush_group: 0,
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

/// Pestañas (índices en GROUPS) que muestra cada herramienta.
fn tabs_of(f: Family) -> &'static [usize] {
    match f {
        Family::Pen => &[1],
        Family::Pencil => &[2],
        Family::Brush => &[0, 3, 4, 5, 7],
        Family::Decoration => &[8],
        Family::Eraser => &[6],
    }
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
    /// La pestaña de grupo sigue a la subherramienta elegida por atajo o desde el riel.
    pub(crate) fn follow_dock_group(&mut self) {
        let p = self.brush_settings.preset;
        let f = Family::of(p);
        // Las herramientas con una sola pestaña no la cambian.
        if tabs_of(f).len() > 1 {
            let group = &mut self.ui.dock.groups[f.index()];
            *group = group_for(*group, p);
        }
    }

    /// Panel "Color".
    pub(super) fn color_panel(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
        egui::ScrollArea::vertical()
            .id_salt("dock_color_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| self.color_section(ui));
    }

    /// Panel "Subherramientas".
    pub(super) fn subtools_panel(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        if !self.uses_brush_properties() {
            egui::ScrollArea::vertical().id_salt("subtools_scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                match self.tool_mode {
                    ToolMode::Fill => self.fill_subtools(ui),
                    ToolMode::Select => self.select_subtools(ui),
                    ToolMode::AutoSelect => self.wand_subtools(ui),
                    ToolMode::Move => self.transform_subtools(ui),
                    ToolMode::Shape | ToolMode::Rotate => self.shape_subtools(ui),
                    ToolMode::Gradient => self.gradient_subtools(ui),
                    ToolMode::Ruler => self.ruler_subtools(ui),
                    ToolMode::Liquify => self.liquify_subtools(ui),
                    ToolMode::Blend => self.blend_subtools(ui),
                    ToolMode::Text => self.text_subtools(ui),
                    ToolMode::VectorEdit => self.vector_subtools(ui),
                    ToolMode::Bone => self.bone_subtools(ui),
                    _ => {}
                }
            });
            return;
        }
        let w = ui.available_width();

        let is_vec_brush = self.tool_mode == ToolMode::VectorBrush;
        // Franja compacta de modo de dibujo (RASTER vs VECTORIAL).
        let (mode_lbl, mode_fg, mode_bg) = if is_vec_brush {
            ("VECTORIAL", Color32::from_rgb(100, 215, 225), pal::BG_INPUT())
        } else if self.tool_mode == ToolMode::Eraser {
            if self.doc.active_is_vector() {
                ("GOMA VEC.", Color32::from_rgb(100, 215, 225), pal::BG_INPUT())
            } else {
                ("GOMA", pal::TEXT_DIM(), pal::BG_INPUT())
            }
        } else {
            ("RASTER", pal::ACCENT_LAVENDER(), pal::BG_INPUT())
        };
        let (hdr_r, _) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
        ui.painter().rect_filled(hdr_r, 0.0, pal::BG_SECTION_HEADER());
        ui.painter().hline(hdr_r.x_range(), hdr_r.bottom() - 0.5, Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.7)));
        ui.allocate_new_ui(UiBuilder::new().max_rect(hdr_r.shrink2(Vec2::new(6.0, 2.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
            widgets::pill_badge(ui, mode_lbl, mode_fg, mode_bg);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(egui::RichText::new(self.brush_settings.preset.group().name()).size(9.5).color(pal::TEXT_DIM()));
            });
        });

        // Pestañas de grupo: solo las de la herramienta en uso (o todas las no-goma en Pincel vectorial).
        let family = Family::of(self.brush_settings.preset);
        let tabs: &[usize] = if is_vec_brush { &[0, 1, 2, 3, 4, 5, 7] } else { tabs_of(family) };
        if tabs.len() > 1 {
            // Se reparten en varias filas si no caben.
            let tab_w: Vec<f32> = tabs.iter().map(|&i| ui.painter().layout_no_wrap(GROUPS[i].to_string(), FontId::proportional(10.5), pal::TEXT_DIM()).size().x + 12.0).collect();
            let (mut x, mut row) = (4.0f32, 0usize);
            let places: Vec<(f32, usize)> = tab_w
                .iter()
                .map(|&tw| {
                    if x + tw > w - 2.0 && x > 4.0 {
                        x = 4.0;
                        row += 1;
                    }
                    let at = (x, row);
                    x += tw + 1.0;
                    at
                })
                .collect();
            let rows = row + 1;
            let (trect, _) = ui.allocate_exact_size(Vec2::new(w, 3.0 + rows as f32 * TAB_ROW_H), Sense::hover());
            for k in 0..rows {
                let y = trect.top() + 3.0 + (k + 1) as f32 * TAB_ROW_H;
                ui.painter().rect_filled(Rect::from_min_max(Pos2::new(trect.left(), y - 1.0), Pos2::new(trect.right(), y)), 0.0, pal::BORDER());
            }
            for ((&i, &tw), &(tx, k)) in tabs.iter().zip(&tab_w).zip(&places) {
                let r = Rect::from_min_size(Pos2::new(trect.left() + tx, trect.top() + 3.0 + k as f32 * TAB_ROW_H), Vec2::new(tw, TAB_ROW_H - 1.0));
                let resp = ui.interact(r, ui.id().with(("grp", i)), Sense::click());
                let cur_grp = if is_vec_brush { self.ui.dock.vector_brush_group } else { self.ui.dock.groups[family.index()] };
                let active = cur_grp == i;
                let enabled = ui.is_enabled();
                resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, active, GROUPS[i]));
                let p = ui.painter();
                let top = CornerRadius { nw: 2, ne: 2, sw: 0, se: 0 };
                if active {
                    p.rect_filled(r, top, pal::ACTIVE_FILL());
                    p.rect_filled(Rect::from_min_max(Pos2::new(r.left(), r.bottom() - 2.0), Pos2::new(r.right(), r.bottom() + 1.0)), 0.0, pal::ACTIVE_BORDER());
                } else if resp.hovered() {
                    p.rect_filled(r, top, pal::BG_HOVER());
                }
                let col = if active { pal::TEXT() } else { pal::TEXT_DIM() };
                p.text(r.center(), egui::Align2::CENTER_CENTER, GROUPS[i], FontId::proportional(10.5), col);
                if resp.clicked() {
                    if is_vec_brush {
                        self.ui.dock.vector_brush_group = i;
                    } else {
                        self.ui.dock.groups[family.index()] = i;
                    }
                }
            }
        }

        // Lista de subherramientas.
        let list_h = ui.available_height().max(20.0);
        let group = if is_vec_brush { self.ui.dock.vector_brush_group } else { self.ui.dock.groups[family.index()] };
        let active_preset = self.brush_settings.preset;
        let cur_size = self.brush_settings.size;
        let mut pick: Option<BrushPreset> = None;
        let mut deco_cat = if group == 8 { self.ui.decoration.category } else { None };
        let tools = &self.ui.tools;
        egui::ScrollArea::vertical()
            .id_salt("subtools_list")
            .max_height(list_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                if group == 8 {
                    super::tool_decoration::category_bar(ui, &mut deco_cat);
                }
                let deco_ok = |p: &BrushPreset| match (p, deco_cat) {
                    (BrushPreset::Deco(d), Some(c)) => d.category() == c,
                    _ => true,
                };
                for p in ALL_PRESETS
                    .into_iter()
                    .chain(crate::brush_engine::decoration::DecoPreset::ALL.map(BrushPreset::Deco))
                    .filter(|p| {
                        let fam_ok = if is_vec_brush { !p.is_eraser() } else { Family::of(*p) == family };
                        fam_ok && in_group(group, *p) && deco_ok(p)
                    })
                {
                    let active = p == active_preset;
                    let size = if active { cur_size } else { tools.size_of(p) };
                    if brush_row(ui, p, size, active).clicked() {
                        pick = Some(p);
                    }
                }
            });
        if group == 8 {
            self.ui.decoration.category = deco_cat;
        }
        if let Some(p) = pick {
            self.set_preset(p);
            if is_vec_brush && !p.is_eraser() {
                self.tool_mode = ToolMode::VectorBrush;
            }
        }
    }

    /// Subherramientas del relleno: presets de referencia.
    fn fill_subtools(&mut self, ui: &mut Ui) {
        use super::tool_select::FillKind;
        use crate::document::FillReference;
        let presets = [
            ("Referir otras capas", Glyph::Fill, FillKind::Bucket, FillReference::AllLayers),
            ("Solo capa editada", Glyph::Fill, FillKind::Bucket, FillReference::Editing),
            ("Capas de referencia", Glyph::Fill, FillKind::Bucket, FillReference::ReferenceLayers),
            ("Cerrar y rellenar", Glyph::Lasso, FillKind::Enclose, self.fill_opts.reference),
            ("Relleno con lazo", Glyph::Polyline, FillKind::Lasso, self.fill_opts.reference),
            ("Rellenar restante", Glyph::SelPen, FillKind::Leftover, self.fill_opts.reference),
        ];
        subtool_list(ui, |ui| {
            for (name, glyph, kind, r) in presets {
                let cur = self.ui.select.fill.kind;
                let active = cur == kind && (kind != FillKind::Bucket || self.fill_opts.reference == r);
                if subtool_row_icon(ui, Some(ToolIcon::Local(glyph)), name, active).clicked() {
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
        widgets::select(ui, "Referir a", "fill_ref", o.reference.name(), |ui| {
            for r in FillReference::ALL {
                ui.selectable_value(&mut o.reference, r, r.name());
            }
        });
        if kind == FillKind::Lasso {
            widgets::hint(ui, "Arrastra un lazo: el polígono se rellena directamente con el color principal (respeta la selección).");
            return;
        }
        let f = &mut self.ui.select.fill;
        if kind == FillKind::Bucket {
            widgets::num_slider(ui, "Margen de color", &mut o.tolerance, 0.0..=100.0, " %", 0);
            widgets::int_slider(ui, "Cerrar huecos", &mut o.close_gap, 0..=12, " px");
        } else {
            widgets::int_slider(ui, "Cerrar huecos", &mut f.gap, 0..=12, " px");
        }
        if kind == FillKind::Leftover {
            widgets::num_slider_log(ui, "Tamaño del pincel", &mut f.size, 1.0..=300.0, " px", 0);
            widgets::int_slider(ui, "Tamaño del polvo", &mut f.dust, 0..=100, " px");
        }
        widgets::int_slider(ui, "Escalado de área", &mut o.area_scaling, -8..=8, " px");
        widgets::check(ui, &mut o.exclude_draft, "Excluir capas borrador");
        widgets::separator(ui);
        widgets::hint(
            ui,
            match kind {
                FillKind::Enclose => "Arrastra un lazo alrededor del área: se rellenan las zonas cerradas por líneas que quedan dentro.",
                FillKind::Leftover => "Pinta sobre los huecos sin rellenar entre zonas ya rellenas para completarlos con el color principal.",
                _ => "Clic en el lienzo para rellenar con el color principal. Con \"Referir otras capas\", las líneas de cualquier capa visible delimitan el área.",
            },
        );
    }

    /// Panel "Propiedad de herramienta": cabecera, cuerpo desplazable y barra inferior fija.
    pub(super) fn properties_panel(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let full = ui.available_rect_before_wrap();
        ui.allocate_rect(full, Sense::hover());
        // Si el panel es muy bajo, la barra inferior tiene prioridad y el cuerpo desaparece.
        let foot_top = (full.bottom() - FOOTER_H).max(full.top());
        let head_bottom = (full.top() + HEADER_H).min(foot_top);

        let head = Rect::from_min_max(full.min, Pos2::new(full.right(), head_bottom));
        if head.height() >= 1.0 {
            let p = ui.painter().with_clip_rect(head.intersect(ui.clip_rect()));
            p.rect_filled(head, 0.0, pal::BG_WIDGET());
            p.text(Pos2::new(head.left() + 8.0, head.center().y), egui::Align2::LEFT_CENTER, self.subtool_title(), FontId::proportional(12.0), pal::TEXT());
            p.rect_filled(Rect::from_min_max(Pos2::new(head.left(), head.bottom() - 1.0), head.max), 0.0, pal::BORDER());
        }

        let body = Rect::from_min_max(Pos2::new(full.left(), head_bottom), Pos2::new(full.right(), foot_top));
        if body.height() >= 1.0 {
            let mut child = ui.new_child(UiBuilder::new().max_rect(body).id_salt("tool_props_body").layout(Layout::top_down(Align::Min)));
            child.set_clip_rect(body.intersect(ui.clip_rect()));
            egui::ScrollArea::vertical()
                .id_salt("tool_props_scroll")
                .auto_shrink([false, false])
                .max_height(body.height())
                .min_scrolled_height(0.0)
                .show(&mut child, |ui| {
                    egui::Frame::NONE.inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                        self.tool_properties(ui);
                    });
                });
        }

        let foot = Rect::from_min_max(Pos2::new(full.left(), foot_top), full.max);
        if foot.height() >= 1.0 {
            self.properties_footer(ui, foot);
        }
    }

    /// Barra inferior: restablecer y lápiz (solo pinceles) y configuración de la subherramienta.
    fn properties_footer(&mut self, ui: &mut Ui, rect: Rect) {
        ui.painter().rect_filled(Rect::from_min_size(rect.min, Vec2::new(rect.width(), 1.0)), 0.0, pal::BORDER());
        let inner = Rect::from_min_max(rect.min + Vec2::new(6.0, 3.0), rect.max - Vec2::new(6.0, 1.0));
        if inner.width() < 28.0 || inner.height() < 16.0 {
            return;
        }
        let brush = self.uses_brush_properties();
        let (mut reset, mut pen) = (false, false);
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).id_salt("tool_props_footer").layout(Layout::right_to_left(Align::Center)));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
        child.spacing_mut().button_padding = Vec2::new(5.0, 2.0);
        let config = widgets::icon_toggle(&mut child, ToolIcon::Local(Glyph::Gear), false, "Configurar subherramienta").clicked();
        if brush {
            child.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let button = |text: &str| egui::Button::new(egui::RichText::new(text).size(11.0)).min_size(Vec2::new(0.0, 22.0));
                reset = ui.add(button("Restablecer")).on_hover_text("Vuelve a los ajustes de fábrica de esta subherramienta").clicked();
                pen = ui.add(button("Lápiz y tableta…").truncate()).on_hover_text("Presión, inclinación y borrador del lápiz").clicked();
            });
        }
        if reset {
            self.reset_preset();
        }
        if pen {
            self.open_pen_dialog();
        }
        if config {
            self.open_subtool_dialog();
        }
    }

    /// ¿Las propiedades mostradas son las del pincel (Pluma, Pincel, Decoración, Borrador)?
    pub(super) fn uses_brush_properties(&self) -> bool {
        matches!(self.tool_mode, ToolMode::Brush | ToolMode::VectorBrush | ToolMode::Eraser | ToolMode::Eyedropper | ToolMode::Pan)
    }

    /// Nombre de la herramienta o subherramienta en uso (título del modal de configuración).
    pub(super) fn subtool_title(&self) -> &'static str {
        match self.tool_mode {
            ToolMode::Fill => "Relleno",
            ToolMode::Select => "Área de selección",
            ToolMode::AutoSelect => "Selección automática",
            ToolMode::Move => "Mover y transformar",
            ToolMode::Shape => "Figura",
            ToolMode::Rotate => "Rotar vista",
            ToolMode::Gradient => "Degradado",
            ToolMode::Ruler => "Regla",
            ToolMode::Liquify => "Licuar",
            ToolMode::Blend => "Difuminar",
            ToolMode::Text => "Texto",
            ToolMode::VectorEdit => self.ui.vector.subtool.name(),
            ToolMode::Bone => "Hueso / Armadura",
            ToolMode::VectorBrush => "Pincel vectorial",
            ToolMode::Brush | ToolMode::Eraser | ToolMode::Eyedropper | ToolMode::Pan => self.brush_settings.preset.name(),
        }
    }

    /// Propiedades de la herramienta en uso (panel del dock y modal de configuración).
    pub(super) fn tool_properties(&mut self, ui: &mut Ui) {
        match self.tool_mode {
            ToolMode::Fill => self.fill_properties(ui),
            ToolMode::Select => self.select_properties(ui),
            ToolMode::AutoSelect => self.wand_properties(ui),
            ToolMode::Move => self.transform_properties(ui),
            ToolMode::Shape | ToolMode::Rotate => self.shape_properties(ui),
            ToolMode::Gradient => self.gradient_properties(ui),
            ToolMode::Ruler => self.ruler_properties(ui),
            ToolMode::Liquify => self.liquify_properties(ui),
            ToolMode::Blend => self.blend_properties(ui),
            ToolMode::Text => self.text_properties(ui),
            ToolMode::VectorEdit => self.vector_properties(ui),
            ToolMode::Bone => self.bone_properties(ui),
            ToolMode::Brush | ToolMode::VectorBrush | ToolMode::Eraser | ToolMode::Eyedropper | ToolMode::Pan => {
                if self.ink_transparent() {
                    ui.label(egui::RichText::new("Modo transparente: el trazo borra (C para volver al color)").size(11.0).color(pal::HIGHLIGHT()));
                }
                self.stroke_preview(ui);
                let is_eraser = self.tool_mode == ToolMode::Eraser || self.brush_settings.preset.is_eraser();
                self.vector_brush_section(ui, is_eraser);
                self.property_controls(ui);
            }
        }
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
            let rad = CornerRadius::same(5);
            p.rect_filled(rect, rad, Color32::WHITE);
            p.image(
                t.id(),
                rect.shrink(1.0),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
            // Línea base sutil de guía + píldoras de tamaño/opacidad en la esquina superior derecha.
            p.line_segment(
                [Pos2::new(rect.left() + 8.0, rect.center().y), Pos2::new(rect.right() - 8.0, rect.center().y)],
                Stroke::new(0.7_f32, Color32::from_rgba_unmultiplied(120, 115, 145, 55)),
            );
            let meta = format!("{:.0} px · {:.0}%", self.brush_settings.size, self.brush_settings.opacity * 100.0);
            let mg = p.layout_no_wrap(meta, FontId::monospace(9.0), Color32::from_rgb(240, 238, 250));
            let mb = Rect::from_min_size(
                Pos2::new(rect.right() - mg.size().x - 12.0, rect.top() + 4.0),
                Vec2::new(mg.size().x + 8.0, 14.0),
            );
            p.rect_filled(mb, 3.0, Color32::from_rgba_unmultiplied(24, 20, 38, 195));
            p.galley(mb.center() - mg.size() * 0.5, mg, Color32::from_rgb(240, 238, 250));
            p.rect_stroke(rect, rad, Stroke::new(1.0_f32, pal::BORDER()), StrokeKind::Inside);
        }
    }

    fn property_controls(&mut self, ui: &mut Ui) {
        let s = &mut self.brush_settings;

        // (b) Tamaño.
        if widgets::num_slider_log(ui, "Tamaño", &mut s.size, 1.0..=200.0, " px", 0).changed() {
            s.size = s.size.round().clamp(1.0, 200.0);
        }
        quick_sizes(ui, &mut s.size);

        // (c) Opacidad.
        let mut pct = s.opacity * 100.0;
        widgets::num_slider(ui, "Opacidad", &mut pct, 1.0..=100.0, " %", 0);
        s.opacity = (pct.round() / 100.0).clamp(0.01, 1.0);

        // (d) Densidad (flow).
        let mut fpct = s.flow * 100.0;
        widgets::num_slider(ui, "Densidad", &mut fpct, 1.0..=100.0, " %", 0);
        s.flow = (fpct.round() / 100.0).clamp(0.01, 1.0);

        widgets::separator(ui);
        // (e) Dureza.
        hardness_row(ui, &mut s.hardness);

        // (e2) Intervalo (% del tamaño).
        let mut ipct = s.interval * 100.0;
        if widgets::num_slider_log(ui, "Intervalo", &mut ipct, 1.0..=300.0, " %", 0).changed() || ipct != s.interval * 100.0 {
            s.interval = (ipct / 100.0).max(0.01);
        }

        // (f) Estabilización y retraso de línea con zona muerta.
        if widgets::num_slider(ui, "Estabilización", &mut s.stabilization, 0.0..=40.0, "", 1).changed() {
            s.stabilization = (s.stabilization * 2.0).round() / 2.0;
        }
        widgets::check(ui, &mut s.stabilize_by_speed, "Ajustar por velocidad")
            .on_hover_text("Reduce el retraso automáticamente en trazos rápidos (estilo CSP)");
        widgets::check(ui, &mut s.smooth_pressure, "Suavizar presión")
            .on_hover_text("Mantiene la presión en fase con la punta estabilizada");
        widgets::check(ui, &mut s.delay_enabled, "Retraso de línea (círculo)")
            .on_hover_text("Círculo de zona muerta: el trazo espera hasta salir del radio");
        if s.delay_enabled {
            ui.horizontal(|ui| {
                // Mini vista previa proporcional del círculo de zona muerta.
                let (dr, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                let dp = ui.painter();
                dp.rect_filled(dr, 4.0, pal::BG_INPUT());
                dp.rect_stroke(dr, 4.0, Stroke::new(1.0_f32, pal::BORDER()), StrokeKind::Inside);
                let rr = ((s.delay_radius / 200.0).sqrt() * 10.0).clamp(2.5, 10.0);
                dp.circle_stroke(dr.center(), rr, Stroke::new(1.2_f32, pal::ACCENT_LAVENDER()));
                dp.circle_filled(dr.center(), 1.5, pal::HIGHLIGHT());
                ui.vertical(|ui| {
                    widgets::num_slider(ui, "Radio retraso", &mut s.delay_radius, 5.0..=200.0, " px", 0);
                    s.delay_radius = s.delay_radius.clamp(5.0, 200.0);
                });
            });
            widgets::check(ui, &mut s.finish_line, "Completar línea al soltar")
                .on_hover_text("Al levantar el lápiz, completa el trazo hasta la posición del cursor");
        }

        // (f2) Inicio y fin (afinado inicial).
        widgets::section(ui, "Inicio y fin");
        let mut taper_on = s.taper_start > 0.0;
        if widgets::check(ui, &mut taper_on, "Afinar el inicio del trazo").changed() {
            s.taper_start = if taper_on { 20.0 } else { 0.0 };
        }
        if taper_on {
            widgets::num_slider(ui, "Longitud", &mut s.taper_start, 1.0..=120.0, " px", 0);
            let mut pct = s.taper_min * 100.0;
            if widgets::num_slider(ui, "Tamaño inicial", &mut pct, 5.0..=100.0, " %", 0).changed() || pct != s.taper_min * 100.0 {
                s.taper_min = (pct / 100.0).clamp(0.05, 1.0);
            }
        }

        // (g) Presión.
        widgets::section(ui, "Presión");
        let mut ps = s.size_fx.pressure.is_some();
        if widgets::check(ui, &mut ps, "Tamaño por presión").changed() {
            s.size_fx.pressure = ps.then(crate::brush_engine::Curve::linear);
        }
        let mut pf = s.flow_fx.pressure.is_some();
        if widgets::check(ui, &mut pf, "Opacidad por presión").changed() {
            s.flow_fx.pressure = pf.then(crate::brush_engine::Curve::linear);
        }
    }
}

/// Fila densa de la lista de pinceles: icono, nombre, tamaño y tuerca en la seleccionada.
fn brush_row(ui: &mut Ui, preset: BrushPreset, size: f32, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, active, preset.name()));
    let painter = ui.painter();
    row_background(painter, rect, active, resp.hovered());
    let fg = if active { pal::TEXT() } else { pal::TEXT_DIM() };
    theme::paint_icon(painter, Rect::from_center_size(Pos2::new(rect.left() + 16.0, rect.center().y), Vec2::splat(14.0)), preset_icon(preset), fg);
    let right = rect.right() - if active { GEAR_W } else { 0.0 };
    let g = painter.layout_no_wrap(format!("{}", size.round() as i32), FontId::monospace(9.5), pal::HIGHLIGHT());
    let badge = Rect::from_center_size(Pos2::new(right - 6.0 - (g.size().x + 8.0).max(22.0) * 0.5, rect.center().y), Vec2::new((g.size().x + 8.0).max(22.0), 15.0));
    painter.rect_filled(badge, 2.0, pal::BG_INPUT());
    painter.galley(badge.center() - g.size() * 0.5, g, pal::HIGHLIGHT());
    // El nombre se recorta antes de la insignia.
    let name_area = Rect::from_min_max(Pos2::new(rect.left() + 30.0, rect.top()), Pos2::new((badge.left() - 4.0).max(rect.left() + 30.0), rect.bottom()));
    painter.with_clip_rect(name_area.intersect(ui.clip_rect())).text(
        Pos2::new(name_area.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        preset.name(),
        FontId::proportional(11.5),
        pal::TEXT(),
    );
    if active {
        gear_button(ui, rect, resp.id);
    }
    resp
}

fn cell_colors(active: bool, hovered: bool) -> (Color32, Color32) {
    if active {
        (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER())
    } else if hovered {
        (pal::BG_HOVER(), pal::BORDER())
    } else {
        (pal::BG_WIDGET(), pal::BORDER())
    }
}

/// Tamaños rápidos: puntos proporcionales + etiqueta de diámetro.
fn quick_sizes(ui: &mut Ui, size: &mut f32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
        let n = QUICK_SIZES.len() as f32;
        let cw = ((ui.available_width() - 2.0 * (n - 1.0)) / n).floor().max(16.0);
        for q in QUICK_SIZES {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(cw, 26.0), Sense::click());
            let active = (*size - q).abs() < 0.5;
            let (bg, border) = cell_colors(active, resp.hovered());
            let p = ui.painter();
            p.rect(r, 3.0, bg, Stroke::new(1.0_f32, if active { pal::ACCENT_LAVENDER() } else { border }), StrokeKind::Inside);
            let dot_r = ((q / 70.0).sqrt() * 5.2).clamp(1.2, 5.2);
            let dc = Pos2::new(r.center().x, r.top() + 8.5);
            p.circle_filled(dc, dot_r, if active { pal::ACCENT_LAVENDER() } else { pal::TEXT() });
            p.text(Pos2::new(r.center().x, r.bottom() - 6.5), egui::Align2::CENTER_CENTER, format!("{}", q as i32), FontId::monospace(8.5), if active { pal::TEXT() } else { pal::TEXT_DIM() });
            if resp.on_hover_text(format!("{} px", q as i32)).clicked() {
                *size = q;
            }
        }
    });
}

/// Dureza: casillas cuadradas con una muestra del borde.
fn hardness_row(ui: &mut Ui, hardness: &mut f32) {
    let nearest = HARDNESS
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - *hardness).abs().total_cmp(&(b.1 - *hardness).abs()))
        .map(|(i, _)| i)
        .unwrap_or(0);
    widgets::field(ui, "Dureza", |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
        let n = HARDNESS.len() as f32;
        let cw = ((ui.available_width() - 2.0 * (n - 1.0)) / n).floor().clamp(16.0, 28.0);
        for (i, v) in HARDNESS.iter().enumerate() {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(cw, 24.0), Sense::click());
            let active = i == nearest;
            let enabled = ui.is_enabled();
            let tip = format!("Dureza {:.0} %", v * 100.0);
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, tip.as_str()));
            let (bg, border) = cell_colors(active, resp.hovered());
            let p = ui.painter();
            p.rect(r, widgets::RADIUS, bg, Stroke::new(1.0_f32, border), StrokeKind::Inside);
            let rad = (11.0 * (0.4 + 0.6 * *v)).min(cw * 0.5 - 3.0).min(9.0);
            let col = if active { pal::HIGHLIGHT() } else { pal::TEXT_DIM() };
            p.circle_filled(r.center(), rad, col.gamma_multiply(0.35 + 0.65 * *v));
            if resp.on_hover_text(tip.as_str()).clicked() {
                *hardness = *v;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn properties_panel_survives_short_panels() {
        let mut a = OniriApp::new(None, crate::appearance::Appearance::default());
        let ctx = egui::Context::default();
        for mode in [ToolMode::Brush, ToolMode::Fill] {
            a.tool_mode = mode;
            for h in [0.0, 10.0, 28.0, 40.0, 60.0, 600.0] {
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    egui::Area::new(egui::Id::new("props_test")).show(ctx, |ui| {
                        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(220.0, h));
                        let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
                        a.properties_panel(&mut child);
                    });
                });
            }
        }
    }
}
