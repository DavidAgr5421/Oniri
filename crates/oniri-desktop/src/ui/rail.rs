//! Riel de herramientas (izquierda, 48 px). Spec: crates/oniri-desktop/UI_SPEC.md
#![allow(unused_imports)]
use super::prelude::*;
use crate::shortcuts::Action;
use egui::epaint::{CornerRadius, Shape, Stroke};
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Sense, Vec2};

pub(crate) struct RailUi {
    /// Dock izquierdo desplegado (el botón chevron del riel lo conmuta).
    pub dock_open: bool,
    /// Qué muestra del widget de color está activo (false = principal).
    secondary_active: bool,
    picker: egui::ecolor::Hsva,
}

impl Default for RailUi {
    fn default() -> Self {
        Self { dock_open: true, secondary_active: false, picker: egui::ecolor::Hsva::new(0.0, 0.0, 0.0, 1.0) }
    }
}

/// Glifos de línea dibujados localmente (los que `theme::Icon` no cubre).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Glyph {
    Move,
    Select,
    Decoration,
    Fill,
    Shape,
    Bone,
    Rotate,
    Gradient,
    Ruler,
    Liquify,
    Blend,
    Text,
    Undo,
    Redo,
    ChevronLeft,
    ChevronRight,
    Swap,
    Fit,
    Zoom,
    Metrics,
}

/// Icono: del set del tema o glifo local.
#[derive(Clone, Copy)]
pub(crate) enum ToolIcon {
    Theme(Icon),
    Local(Glyph),
}

impl ToolIcon {
    pub(crate) fn paint(self, p: &Painter, rect: Rect, color: Color32) {
        match self {
            ToolIcon::Theme(i) => theme::paint_icon(p, rect, i, color),
            ToolIcon::Local(g) => paint_glyph(p, rect, g, color),
        }
    }
}

pub(crate) fn paint_glyph(p: &Painter, rect: Rect, g: Glyph, col: Color32) {
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.42;
    let st = Stroke::new(1.4, col);
    let pt = |x: f32, y: f32| pos2(c.x + x * r, c.y + y * r);
    let line = |v: &[(f32, f32)]| {
        p.add(Shape::line(v.iter().map(|&(x, y)| pt(x, y)).collect(), st));
    };
    let arc = |cx: f32, cy: f32, rad: f32, a0: f32, a1: f32| -> Vec<(f32, f32)> {
        (0..=14)
            .map(|i| {
                let t = (a0 + (a1 - a0) * i as f32 / 14.0).to_radians();
                (cx + rad * t.cos(), cy + rad * t.sin())
            })
            .collect()
    };
    match g {
        Glyph::Move => {
            line(&[(-1.0, 0.0), (1.0, 0.0)]);
            line(&[(0.0, -1.0), (0.0, 1.0)]);
            line(&[(-0.7, -0.3), (-1.0, 0.0), (-0.7, 0.3)]);
            line(&[(0.7, -0.3), (1.0, 0.0), (0.7, 0.3)]);
            line(&[(-0.3, -0.7), (0.0, -1.0), (0.3, -0.7)]);
            line(&[(-0.3, 0.7), (0.0, 1.0), (0.3, 0.7)]);
        }
        Glyph::Select => {
            let v = [(-0.85, -0.85), (0.85, -0.85), (0.85, 0.85), (-0.85, 0.85), (-0.85, -0.85)];
            let pts: Vec<Pos2> = v.iter().map(|&(x, y)| pt(x, y)).collect();
            p.extend(Shape::dashed_line(&pts, st, 2.5, 2.0));
        }
        Glyph::Decoration => {
            line(&[(0.0, -1.0), (0.2, -0.2), (1.0, 0.0), (0.2, 0.2), (0.0, 1.0), (-0.2, 0.2), (-1.0, 0.0), (-0.2, -0.2), (0.0, -1.0)]);
        }
        Glyph::Fill => {
            line(&[(-0.9, 0.0), (-0.1, -0.8), (0.7, 0.0), (-0.1, 0.8), (-0.9, 0.0)]);
            line(&[(-0.5, -0.4), (0.3, 0.4)]);
            line(&[(-0.1, -0.8), (-0.1, -1.0)]);
            p.circle_filled(pt(0.95, 0.55), 0.18 * r, col);
        }
        Glyph::Shape => {
            p.circle_stroke(pt(-0.25, -0.25), 0.6 * r, st);
            line(&[(0.0, 0.0), (0.9, 0.0), (0.9, 0.9), (0.0, 0.9), (0.0, 0.0)]);
        }
        Glyph::Bone => {
            line(&[(-0.6, 0.6), (0.6, -0.6)]);
            p.circle_stroke(pt(-0.7, 0.7), 0.28 * r, st);
            p.circle_stroke(pt(0.7, -0.7), 0.28 * r, st);
        }
        Glyph::Gradient => {
            line(&[(-0.9, -0.9), (0.9, -0.9), (0.9, 0.9), (-0.9, 0.9), (-0.9, -0.9)]);
            for (i, a) in [0.35f32, 0.6, 0.85].iter().enumerate() {
                let x = -0.9 + 0.45 * (i as f32 + 1.0);
                p.line_segment([pt(x, -0.9), pt(x, 0.9)], Stroke::new(1.2, col.gamma_multiply(*a)));
            }
        }
        Glyph::Ruler => {
            line(&[(-1.0, 0.45), (0.45, -1.0), (1.0, -0.45), (-0.45, 1.0), (-1.0, 0.45)]);
            for k in 0..4 {
                let t = -0.55 + 0.3 * k as f32;
                line(&[(t, t), (t + 0.18, t - 0.18)]);
            }
        }
        Glyph::Liquify => {
            line(&arc(0.0, 0.0, 0.85, 0.0, 270.0));
            line(&arc(0.0, 0.0, 0.45, 90.0, 330.0));
            p.circle_filled(pt(0.0, 0.0), 0.12 * r, col);
        }
        Glyph::Blend => {
            line(&[(-0.2, 0.9), (-0.2, -0.1), (0.2, -0.9), (0.6, -0.1), (0.6, 0.9)]);
            line(&[(-0.9, 0.9), (0.9, 0.9)]);
        }
        Glyph::Text => {
            line(&[(-0.8, -0.85), (0.8, -0.85)]);
            line(&[(0.0, -0.85), (0.0, 0.9)]);
            line(&[(-0.3, 0.9), (0.3, 0.9)]);
        }
        Glyph::Rotate => {
            line(&arc(0.0, 0.0, 0.85, -60.0, 220.0));
            line(&[(-0.55, -0.85), (-0.35, -0.6), (-0.1, -0.95)]);
        }
        Glyph::Undo | Glyph::Redo => {
            let s = if g == Glyph::Undo { 1.0 } else { -1.0 };
            line(&[(-0.2 * s, -0.7), (-0.8 * s, -0.2), (-0.2 * s, 0.3)]);
            let mut v: Vec<(f32, f32)> = vec![(-0.8 * s, -0.2), (0.2 * s, -0.2)];
            let end = if s > 0.0 { 90.0 } else { -270.0 };
            v.extend(arc(0.2 * s, 0.25, 0.45, -90.0, end));
            v.push((-0.1 * s, 0.7));
            line(&v);
        }
        Glyph::ChevronLeft => line(&[(0.35, -0.7), (-0.35, 0.0), (0.35, 0.7)]),
        Glyph::ChevronRight => line(&[(-0.35, -0.7), (0.35, 0.0), (-0.35, 0.7)]),
        Glyph::Swap => {
            line(&[(-0.9, -0.4), (0.9, -0.4)]);
            line(&[(0.5, -0.8), (0.9, -0.4), (0.5, 0.0)]);
            line(&[(0.9, 0.5), (-0.9, 0.5)]);
            line(&[(-0.5, 0.1), (-0.9, 0.5), (-0.5, 0.9)]);
        }
        Glyph::Fit => {
            line(&[(-0.9, -0.4), (-0.9, -0.9), (-0.4, -0.9)]);
            line(&[(0.4, -0.9), (0.9, -0.9), (0.9, -0.4)]);
            line(&[(0.9, 0.4), (0.9, 0.9), (0.4, 0.9)]);
            line(&[(-0.4, 0.9), (-0.9, 0.9), (-0.9, 0.4)]);
        }
        Glyph::Zoom => {
            p.circle_stroke(pt(-0.2, -0.2), 0.65 * r, st);
            line(&[(0.28, 0.28), (0.95, 0.95)]);
        }
        Glyph::Metrics => {
            line(&[(-0.9, 0.9), (0.9, 0.9)]);
            line(&[(-0.6, 0.9), (-0.6, 0.2)]);
            line(&[(0.0, 0.9), (0.0, -0.6)]);
            line(&[(0.6, 0.9), (0.6, -0.2)]);
        }
    }
}

/// Damero que representa el color transparente.
pub(crate) fn paint_checker(p: &Painter, rect: Rect, cell: f32) {
    p.rect_filled(rect, 0.0, Color32::from_gray(235));
    let cols = (rect.width() / cell).ceil() as i32;
    let rows = (rect.height() / cell).ceil() as i32;
    for j in 0..rows {
        for i in 0..cols {
            if (i + j) % 2 == 1 {
                let r = Rect::from_min_size(rect.min + vec2(i as f32 * cell, j as f32 * cell), Vec2::splat(cell));
                p.rect_filled(r.intersect(rect), 0.0, Color32::from_gray(140));
            }
        }
    }
}

struct Tool {
    key: &'static str,
    tip: &'static str,
    icon: ToolIcon,
    enabled: bool,
}

const TOOLS: [Tool; 17] = [
    Tool { key: "V", tip: "Mover", icon: ToolIcon::Local(Glyph::Move), enabled: true },
    Tool { key: "M", tip: "Selección", icon: ToolIcon::Local(Glyph::Select), enabled: true },
    Tool { key: "P", tip: "Pluma", icon: ToolIcon::Theme(Icon::GPen), enabled: true },
    Tool { key: "B", tip: "Pincel", icon: ToolIcon::Theme(Icon::Airbrush), enabled: true },
    Tool { key: "D", tip: "Decoración", icon: ToolIcon::Local(Glyph::Decoration), enabled: true },
    Tool { key: "E", tip: "Borrador", icon: ToolIcon::Theme(Icon::HardEraser), enabled: true },
    Tool { key: "I", tip: "Cuentagotas", icon: ToolIcon::Theme(Icon::Eyedropper), enabled: true },
    Tool { key: "G", tip: "Relleno", icon: ToolIcon::Local(Glyph::Fill), enabled: true },
    Tool { key: "U", tip: "Figura", icon: ToolIcon::Local(Glyph::Shape), enabled: true },
    Tool { key: "J", tip: "Hueso", icon: ToolIcon::Local(Glyph::Bone), enabled: false },
    Tool { key: "H", tip: "Mano (Espacio)", icon: ToolIcon::Theme(Icon::Hand), enabled: true },
    Tool { key: "R", tip: "Rotar", icon: ToolIcon::Local(Glyph::Rotate), enabled: true },
    Tool { key: "S+G", tip: "Degradado", icon: ToolIcon::Local(Glyph::Gradient), enabled: true },
    Tool { key: "S+U", tip: "Regla", icon: ToolIcon::Local(Glyph::Ruler), enabled: true },
    Tool { key: "L", tip: "Licuar", icon: ToolIcon::Local(Glyph::Liquify), enabled: true },
    Tool { key: "N", tip: "Difuminar", icon: ToolIcon::Local(Glyph::Blend), enabled: true },
    Tool { key: "T", tip: "Texto", icon: ToolIcon::Local(Glyph::Text), enabled: true },
];

/// Botón del riel (36x38 con letra, 36x30 sin ella): icono 20 px + atajo.
fn rail_button(ui: &mut egui::Ui, icon: ToolIcon, key: Option<&str>, active: bool, enabled: bool, tip: &str) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(36.0, if key.is_some() { 38.0 } else { 30.0 }), sense);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let r = CornerRadius::same(5);
        let hovered = resp.hovered() && enabled;
        if active {
            p.rect_filled(rect, r, pal::ACTIVE_FILL());
            p.rect_stroke(rect, r, Stroke::new(1.0, pal::ACTIVE_BORDER()), egui::StrokeKind::Inside);
        } else if hovered {
            p.rect_filled(rect, r, pal::BG_HOVER());
        }
        let dim = pal::TEXT_DIM().gamma_multiply(0.45);
        let fg = if !enabled {
            dim
        } else if active || hovered {
            pal::TEXT()
        } else {
            pal::TEXT_DIM()
        };
        let icon_c = if key.is_some() { rect.center() - vec2(0.0, 6.0) } else { rect.center() };
        icon.paint(p, Rect::from_center_size(icon_c, Vec2::splat(20.0)), fg);
        if let Some(k) = key {
            p.text(
                pos2(rect.center().x, rect.bottom() - 6.0),
                egui::Align2::CENTER_CENTER,
                k,
                egui::FontId::proportional(8.0),
                if enabled { pal::TEXT_DIM() } else { dim },
            );
        }
    }
    let text = if !enabled {
        "Próximamente".to_string()
    } else {
        match key {
            Some(k) => format!("{tip} ({k})"),
            None => tip.to_string(),
        }
    };
    resp.on_hover_text(text)
}

impl OniriApp {
    /// Botón "Pluma": grupos Pluma y Lápiz.
    fn is_pen_preset(&self) -> bool {
        use crate::brush::BrushGroup as G;
        matches!(self.brush_settings.preset.group(), G::Pluma | G::Lapiz)
    }

    /// Botón "Pincel": grupos Acuarela, Tinta y Aerógrafo.
    fn is_brush_group_preset(&self) -> bool {
        use crate::brush::BrushGroup as G;
        matches!(self.brush_settings.preset.group(), G::Acuarela | G::Tinta | G::Aerografo)
    }

    /// Resincroniza el picker del riel con la muestra activa (tras cambios externos de color).
    pub(crate) fn sync_rail_picker(&mut self) {
        let cur = if self.ui.rail.secondary_active { self.secondary_color } else { self.brush_color };
        self.ui.rail.picker = egui::ecolor::Hsva::from_rgb(cur);
    }

    pub(crate) fn select_tool(&mut self, idx: usize) {
        match idx {
            2 => {
                if !self.is_pen_preset() {
                    self.brush_settings = BrushSettings::from_preset(BrushPreset::GPen);
                }
                self.tool_mode = ToolMode::Brush;
            }
            3 => {
                if !self.is_brush_group_preset() {
                    self.brush_settings = BrushSettings::from_preset(BrushPreset::Airbrush);
                }
                self.tool_mode = ToolMode::Brush;
            }
            4 => self.select_decoration(),
            5 => {
                if !self.brush_settings.preset.is_eraser() {
                    self.brush_settings = BrushSettings::from_preset(BrushPreset::HardEraser);
                }
                self.tool_mode = ToolMode::Eraser;
            }
            6 => self.tool_mode = ToolMode::Eyedropper,
            7 => self.tool_mode = ToolMode::Fill,
            0 => self.tool_mode = ToolMode::Move,
            1 => self.tool_mode = ToolMode::Select,
            8 => self.tool_mode = ToolMode::Shape,
            11 => self.tool_mode = ToolMode::Rotate,
            10 => self.tool_mode = ToolMode::Pan,
            12 => self.tool_mode = ToolMode::Gradient,
            13 => self.tool_mode = ToolMode::Ruler,
            14 => self.tool_mode = ToolMode::Liquify,
            15 => self.tool_mode = ToolMode::Blend,
            16 => self.tool_mode = ToolMode::Text,
            _ => {}
        }
        if matches!(idx, 2 | 3 | 5) {
            self.follow_dock_group();
        }
    }

    fn tool_active(&self, idx: usize) -> bool {
        match idx {
            2 => self.tool_mode == ToolMode::Brush && self.is_pen_preset(),
            3 => self.tool_mode == ToolMode::Brush && !self.is_pen_preset() && !self.is_decoration_preset(),
            4 => self.tool_mode == ToolMode::Brush && self.is_decoration_preset(),
            5 => self.tool_mode == ToolMode::Eraser,
            6 => self.tool_mode == ToolMode::Eyedropper,
            7 => self.tool_mode == ToolMode::Fill,
            0 => self.tool_mode == ToolMode::Move,
            1 => self.tool_mode == ToolMode::Select,
            8 => self.tool_mode == ToolMode::Shape,
            11 => self.tool_mode == ToolMode::Rotate,
            10 => self.tool_mode == ToolMode::Pan,
            12 => self.tool_mode == ToolMode::Gradient,
            13 => self.tool_mode == ToolMode::Ruler,
            14 => self.tool_mode == ToolMode::Liquify,
            15 => self.tool_mode == ToolMode::Blend,
            16 => self.tool_mode == ToolMode::Text,
            _ => false,
        }
    }

    pub(crate) fn tools_panel(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new().fill(pal::BG_RAIL()).inner_margin(egui::Margin::symmetric(6, 6));
        let panel = if self.appearance.layout.rail_on_right { egui::SidePanel::right("tools_panel") } else { egui::SidePanel::left("tools_panel") };
        panel.resizable(false).exact_width(48.0).frame(frame).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                for (i, t) in TOOLS.iter().enumerate() {
                    let active = self.tool_active(i);
                    if rail_button(ui, t.icon, Some(t.key), active, t.enabled, t.tip).clicked() {
                        self.select_tool(i);
                    }
                }
                ui.add_space(4.0);
                let (sep, _) = ui.allocate_exact_size(vec2(28.0, 1.0), Sense::hover());
                ui.painter().rect_filled(sep, 0.0, pal::BORDER());
                ui.add_space(4.0);
                let can_undo = self.doc.can_undo();
                if rail_button(ui, ToolIcon::Local(Glyph::Undo), None, false, can_undo, &self.tip("Deshacer", Action::Undo)).clicked() {
                    self.doc.undo();
                }
                let can_redo = self.doc.can_redo();
                if rail_button(ui, ToolIcon::Local(Glyph::Redo), None, false, can_redo, &self.tip("Rehacer", Action::Redo)).clicked() {
                    self.doc.redo();
                }
            });

            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                let open = self.ui.rail.dock_open;
                let (g, tip) = if open { (Glyph::ChevronLeft, "Plegar panel") } else { (Glyph::ChevronRight, "Desplegar panel") };
                if rail_button(ui, ToolIcon::Local(g), None, false, true, tip).clicked() {
                    self.ui.rail.dock_open = !open;
                }
                ui.add_space(4.0);
                self.color_widget(ui);
            });
        });
    }

    fn color_widget(&mut self, ui: &mut egui::Ui) {
        let (area, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
        let prim = Rect::from_min_size(area.min, Vec2::splat(22.0));
        let sec = Rect::from_min_size(area.min + vec2(14.0, 14.0), Vec2::splat(22.0));
        let swap = Rect::from_min_size(area.min + vec2(24.0, 0.0), Vec2::splat(12.0));
        // Casilla de color transparente, en el hueco bajo el principal.
        let clear = Rect::from_min_size(area.min + vec2(0.0, 24.0), Vec2::splat(12.0));
        let to_c = |c: [f32; 3]| {
            Color32::from_rgb((c[0] * 255.0 + 0.5) as u8, (c[1] * 255.0 + 0.5) as u8, (c[2] * 255.0 + 0.5) as u8)
        };
        let base = ui.id().with("color_widget");
        let r_sec = ui.interact(sec, base.with("sec"), Sense::click());
        let r_prim = ui.interact(prim, base.with("prim"), Sense::click());
        let r_swap = ui.interact(swap, base.with("swap"), Sense::click());
        let r_clear = ui.interact(clear, base.with("clear"), Sense::click());
        let transparent = self.transparent_ink;
        let sec_active = self.ui.rail.secondary_active;
        {
            let p = ui.painter();
            let rad = CornerRadius::same(3);
            // El secundario se pinta primero; el principal queda encima.
            for (rect, col, act) in [(sec, self.secondary_color, sec_active && !transparent), (prim, self.brush_color, !sec_active && !transparent)] {
                p.rect_filled(rect, rad, to_c(col));
                let stroke = if act { Stroke::new(2.0, pal::ACTIVE_BORDER()) } else { Stroke::new(1.0, pal::BORDER()) };
                p.rect_stroke(rect, rad, stroke, egui::StrokeKind::Inside);
            }
            let sc = if r_swap.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
            paint_glyph(p, swap, Glyph::Swap, sc);
            paint_checker(p, clear, 3.0);
            let stroke = if transparent { Stroke::new(2.0, pal::ACTIVE_BORDER()) } else { Stroke::new(1.0, pal::BORDER()) };
            p.rect_stroke(clear, CornerRadius::ZERO, stroke, egui::StrokeKind::Outside);
        }
        if r_clear.clicked() {
            self.transparent_ink = !self.transparent_ink;
        }
        let popup_id = base.with("popup");
        let clicked_sec = r_sec.clicked() && !r_prim.clicked();
        if r_prim.clicked() {
            self.transparent_ink = false;
        }
        if r_prim.clicked() || clicked_sec {
            let was_open = ui.memory(|m| m.is_popup_open(popup_id));
            let same = clicked_sec == sec_active;
            self.ui.rail.secondary_active = clicked_sec;
            let cur = if clicked_sec { self.secondary_color } else { self.brush_color };
            self.ui.rail.picker = egui::ecolor::Hsva::from_rgb(cur);
            ui.memory_mut(|m| {
                if was_open && same {
                    m.close_popup();
                } else {
                    m.open_popup(popup_id);
                }
            });
        }
        if r_swap.clicked() {
            self.swap_colors();
        }
        r_prim.clone().on_hover_text("Color principal");
        r_sec.on_hover_text("Color secundario");
        r_swap.on_hover_text("Intercambiar colores (X)");
        r_clear.on_hover_text("Color transparente (C)");

        let mut hsva = self.ui.rail.picker;
        let mut changed = false;
        #[allow(deprecated)]
        egui::popup::popup_above_or_below_widget(
            ui,
            popup_id,
            &r_prim,
            egui::AboveOrBelow::Above,
            egui::popup::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(200.0);
                changed = egui::color_picker::color_picker_hsva_2d(ui, &mut hsva, egui::color_picker::Alpha::Opaque);
            },
        );
        if changed {
            self.transparent_ink = false;
            self.ui.rail.picker = hsva;
            let rgb = hsva.to_rgb();
            if self.ui.rail.secondary_active {
                self.secondary_color = rgb;
            } else {
                self.brush_color = rgb;
            }
        }
    }
}
