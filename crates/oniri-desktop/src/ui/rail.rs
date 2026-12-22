//! Riel de herramientas (izquierda, 48 px). Spec: crates/oniri-desktop/UI_SPEC.md
#![allow(unused_imports)]
use super::prelude::*;
use super::tool_memory::Family;
use crate::shortcuts::Action;
use super::dock_area::Dragged;
use crate::workspace::Side;
use egui::epaint::{CornerRadius, Shape, Stroke};
use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Sense, Vec2};

pub(crate) struct RailUi {
    /// Qué muestra del widget de color está activo (false = principal).
    secondary_active: bool,
    picker: egui::ecolor::Hsva,
}

impl Default for RailUi {
    fn default() -> Self {
        Self { secondary_active: false, picker: egui::ecolor::Hsva::new(0.0, 0.0, 0.0, 1.0) }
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
    VectorBrush,
    Vector,
    Bone,
    Rotate,
    FlipH,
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
    Gear,
    Wand,
    Ellipse,
    Lasso,
    Polyline,
    SelPen,
    SelErase,
    SelNew,
    SelAdd,
    SelSub,
    SelIntersect,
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
        Glyph::Vector => {
            // Curva Bézier con nodo central y tangentes.
            let mut curve = Vec::with_capacity(13);
            for i in 0..=12 {
                let t = i as f32 / 12.0;
                let u = 1.0 - t;
                let x = u * u * u * -0.9 + 3.0 * u * u * t * -0.25 + 3.0 * u * t * t * 0.25 + t * t * t * 0.9;
                let y = u * u * u * 0.7 + 3.0 * u * u * t * -0.8 + 3.0 * u * t * t * -0.8 + t * t * t * 0.7;
                curve.push((x, y));
            }
            line(&curve);
            line(&[(-0.65, -0.45), (0.65, -0.45)]);
            p.circle_filled(pt(-0.65, -0.45), 0.14 * r, col);
            p.circle_filled(pt(0.65, -0.45), 0.14 * r, col);
            p.rect_filled(Rect::from_center_size(pt(0.0, -0.45), Vec2::splat(0.38 * r)), 0.0, col);
        }
        Glyph::VectorBrush => {
            // Plumilla diagonal con curva vectorial y nodo de anclaje.
            line(&[(-0.85, 0.85), (0.25, -0.25), (0.65, -0.05), (0.85, -0.85), (0.05, -0.65), (0.25, -0.25)]);
            line(&[(-0.85, 0.35), (-0.45, -0.25), (0.05, -0.05)]);
            p.rect_filled(Rect::from_center_size(pt(-0.45, -0.25), Vec2::splat(0.32 * r)), 0.0, col);
            p.circle_filled(pt(-0.85, 0.85), 0.13 * r, col);
        }
        Glyph::Rotate => {
            line(&arc(0.0, 0.0, 0.85, -60.0, 220.0));
            line(&[(-0.55, -0.85), (-0.35, -0.6), (-0.1, -0.95)]);
        }
        Glyph::FlipH => {
            // Dos triángulos reflejados respecto al eje vertical central.
            let dash = [pt(0.0, -0.95), pt(0.0, 0.95)];
            p.extend(Shape::dashed_line(&dash, Stroke::new(1.1, col.gamma_multiply(0.75)), 2.2, 2.0));
            line(&[(-0.22, -0.6), (-0.88, 0.55), (-0.22, 0.55), (-0.22, -0.6)]);
            p.add(Shape::convex_polygon(vec![pt(0.22, -0.6), pt(0.88, 0.55), pt(0.22, 0.55)], col.gamma_multiply(0.85), Stroke::NONE));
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
        Glyph::Gear => {
            // Ocho dientes: dos vértices exteriores y dos interiores por diente.
            let mut v: Vec<(f32, f32)> = Vec::with_capacity(33);
            for k in 0..8 {
                for (off, rad) in [(-13.0f32, 1.0f32), (4.0, 1.0), (12.0, 0.72), (24.0, 0.72)] {
                    let a = (k as f32 * 45.0 + off).to_radians();
                    v.push((rad * a.cos(), rad * a.sin()));
                }
            }
            v.push(v[0]);
            line(&v);
            p.circle_stroke(c, 0.32 * r, st);
        }
        Glyph::Wand => {
            line(&[(-0.9, 0.9), (0.15, -0.15)]);
            for (x, y, s) in [(0.45f32, -0.5f32, 0.45f32), (-0.35, -0.65, 0.22), (0.7, 0.35, 0.22)] {
                line(&[(x - s, y), (x + s, y)]);
                line(&[(x, y - s), (x, y + s)]);
            }
        }
        Glyph::Ellipse => {
            let v: Vec<Pos2> = arc(0.0, 0.0, 0.9, 0.0, 360.0).iter().map(|&(x, y)| pt(x, y * 0.8)).collect();
            p.extend(Shape::dashed_line(&v, st, 2.5, 2.0));
        }
        Glyph::Lasso => {
            let v: Vec<(f32, f32)> = arc(0.0, -0.25, 0.9, 0.0, 360.0).iter().map(|&(x, y)| (x, y * 0.7 - 0.05)).collect();
            line(&v);
            line(&[(-0.5, 0.25), (-0.75, 0.55), (-0.45, 0.95)]);
        }
        Glyph::Polyline => {
            let v = [(-0.9, 0.7), (-0.55, -0.75), (0.15, -0.1), (0.85, -0.8), (0.75, 0.75), (-0.9, 0.7)];
            line(&v);
            for &(x, y) in &v[..5] {
                p.circle_filled(pt(x, y), 0.14 * r, col);
            }
        }
        Glyph::SelPen | Glyph::SelErase => {
            let v: Vec<Pos2> = arc(-0.25, 0.25, 0.65, 0.0, 360.0).iter().map(|&(x, y)| pt(x, y)).collect();
            p.extend(Shape::dashed_line(&v, st, 2.0, 1.6));
            line(&[(0.3, -0.55), (0.95, -0.55)]);
            if g == Glyph::SelPen {
                line(&[(0.625, -0.9), (0.625, -0.2)]);
            }
        }
        Glyph::SelNew => {
            p.rect_filled(Rect::from_two_pos(pt(-0.7, -0.7), pt(0.7, 0.7)), 0.0, col);
        }
        Glyph::SelAdd | Glyph::SelSub | Glyph::SelIntersect => {
            let a = Rect::from_two_pos(pt(-0.95, -0.95), pt(0.3, 0.3));
            let b = Rect::from_two_pos(pt(-0.3, -0.3), pt(0.95, 0.95));
            let soft = col.gamma_multiply(0.85);
            match g {
                Glyph::SelAdd => {
                    p.rect_filled(a, 0.0, soft);
                    p.rect_filled(b, 0.0, soft);
                }
                Glyph::SelSub => {
                    p.rect_filled(a, 0.0, soft);
                    p.rect_filled(a.intersect(b), 0.0, pal::BG_INPUT());
                    p.rect_stroke(b, 0.0, Stroke::new(1.0, col), egui::StrokeKind::Inside);
                }
                _ => {
                    p.rect_filled(a.intersect(b), 0.0, soft);
                    p.rect_stroke(a, 0.0, Stroke::new(1.0, col), egui::StrokeKind::Inside);
                    p.rect_stroke(b, 0.0, Stroke::new(1.0, col), egui::StrokeKind::Inside);
                }
            }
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

/// Herramientas del riel. El orden de `TOOLS` es el de pantalla.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RailTool {
    Move,
    Select,
    Wand,
    Eyedropper,
    Pen,
    Pencil,
    Brush,
    VectorBrush,
    Decoration,
    Eraser,
    Blend,
    Fill,
    Gradient,
    Shape,
    Ruler,
    Text,
    Liquify,
    Vector,
    Bone,
    Hand,
    Rotate,
}

struct Tool {
    id: RailTool,
    tip: &'static str,
    action: Option<Action>,
    icon: ToolIcon,
    /// Línea separadora antes del botón (cambio de grupo).
    gap: bool,
}

const fn tool(id: RailTool, tip: &'static str, action: Option<Action>, icon: ToolIcon, gap: bool) -> Tool {
    Tool { id, tip, action, icon, gap }
}

const TOOLS: [Tool; 21] = [
    tool(RailTool::Move, "Mover", Some(Action::ToolMove), ToolIcon::Local(Glyph::Move), false),
    tool(RailTool::Select, "Área de selección", Some(Action::ToolSelect), ToolIcon::Local(Glyph::Select), false),
    tool(RailTool::Wand, "Selección automática", Some(Action::ToolWand), ToolIcon::Local(Glyph::Wand), false),
    tool(RailTool::Eyedropper, "Cuentagotas", Some(Action::ToolEyedropper), ToolIcon::Theme(Icon::Eyedropper), false),
    tool(RailTool::Pen, "Pluma", Some(Action::ToolPen), ToolIcon::Theme(Icon::GPen), true),
    tool(RailTool::Pencil, "Lápiz", Some(Action::ToolPencil), ToolIcon::Theme(Icon::Pencil), false),
    tool(RailTool::Brush, "Pincel", Some(Action::ToolBrush), ToolIcon::Theme(Icon::Airbrush), false),
    tool(RailTool::VectorBrush, "Pincel vectorial", Some(Action::ToolVectorBrush), ToolIcon::Local(Glyph::VectorBrush), false),
    tool(RailTool::Decoration, "Decoración", Some(Action::ToolDecoration), ToolIcon::Local(Glyph::Decoration), false),
    tool(RailTool::Eraser, "Borrador", Some(Action::ToolEraser), ToolIcon::Theme(Icon::HardEraser), false),
    tool(RailTool::Blend, "Difuminar", Some(Action::ToolBlend), ToolIcon::Local(Glyph::Blend), false),
    tool(RailTool::Fill, "Relleno", Some(Action::ToolFill), ToolIcon::Local(Glyph::Fill), true),
    tool(RailTool::Gradient, "Degradado", Some(Action::ToolGradient), ToolIcon::Local(Glyph::Gradient), false),
    tool(RailTool::Shape, "Figura", Some(Action::ToolShape), ToolIcon::Local(Glyph::Shape), false),
    tool(RailTool::Ruler, "Regla", Some(Action::ToolRuler), ToolIcon::Local(Glyph::Ruler), false),
    tool(RailTool::Text, "Texto", Some(Action::ToolText), ToolIcon::Local(Glyph::Text), false),
    tool(RailTool::Liquify, "Licuar", Some(Action::ToolLiquify), ToolIcon::Local(Glyph::Liquify), false),
    tool(RailTool::Vector, "Corrección vectorial", Some(Action::ToolVector), ToolIcon::Local(Glyph::Vector), false),
    tool(RailTool::Bone, "Hueso", Some(Action::ToolBone), ToolIcon::Local(Glyph::Bone), false),
    tool(RailTool::Hand, "Mano", Some(Action::ToolHand), ToolIcon::Theme(Icon::Hand), true),
    tool(RailTool::Rotate, "Rotar vista", Some(Action::ToolRotate), ToolIcon::Local(Glyph::Rotate), false),
];

/// Botón del riel: cuadro de 34x29 con icono de 19 px; el atajo va en el texto emergente.
fn rail_button(ui: &mut egui::Ui, icon: ToolIcon, active: bool, enabled: bool, tip: &str) -> egui::Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(34.0, 29.0), sense);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let r = CornerRadius::same(3);
        let hovered = resp.hovered() && enabled;
        if active {
            p.rect_filled(rect, r, pal::ACTIVE_FILL());
            p.rect_stroke(rect, r, Stroke::new(1.0, pal::ACTIVE_BORDER()), egui::StrokeKind::Inside);
            // Barra de acento lateral izquierda estilo CSP/Figma.
            let bar = Rect::from_min_size(pos2(rect.left() - 1.0, rect.top() + 4.0), vec2(3.0, rect.height() - 8.0));
            p.rect_filled(bar, CornerRadius::same(2), pal::ACCENT_LAVENDER());
        } else if hovered {
            p.rect_filled(rect, r, pal::BG_HOVER());
        }
        let fg = if !enabled {
            pal::TEXT_DIM().gamma_multiply(0.45)
        } else if active || hovered {
            pal::TEXT()
        } else {
            pal::TEXT_DIM()
        };
        icon.paint(p, Rect::from_center_size(rect.center(), Vec2::splat(19.0)), fg);
    }
    resp.on_hover_text(if enabled { tip.to_string() } else { format!("{tip}: próximamente") })
}

fn rail_line(ui: &mut egui::Ui) {
    ui.add_space(2.0);
    let (sep, _) = ui.allocate_exact_size(vec2(28.0, 1.0), Sense::hover());
    ui.painter().rect_filled(sep, 0.0, pal::BORDER());
    ui.add_space(2.0);
}

impl OniriApp {
    /// Resincroniza el picker del riel con la muestra activa (tras cambios externos de color).
    pub(crate) fn sync_rail_picker(&mut self) {
        let cur = if self.ui.rail.secondary_active { self.secondary_color } else { self.brush_color };
        self.ui.rail.picker = egui::ecolor::Hsva::from_rgb(cur);
    }

    pub(crate) fn select_tool(&mut self, t: RailTool) {
        if self.doc.is_transforming() && !matches!(t, RailTool::Move | RailTool::Hand | RailTool::Rotate) {
            self.tf_commit();
        }
        let mode = match t {
            RailTool::Pen => return self.select_family(Family::Pen),
            RailTool::Pencil => return self.select_family(Family::Pencil),
            RailTool::Brush => return self.select_family(Family::Brush),
            RailTool::VectorBrush => return self.select_vector_brush(),
            RailTool::Decoration => return self.select_family(Family::Decoration),
            RailTool::Eraser => return self.select_family(Family::Eraser),
            RailTool::Move => ToolMode::Move,
            RailTool::Select => ToolMode::Select,
            RailTool::Wand => ToolMode::AutoSelect,
            RailTool::Eyedropper => ToolMode::Eyedropper,
            RailTool::Blend => ToolMode::Blend,
            RailTool::Fill => ToolMode::Fill,
            RailTool::Gradient => ToolMode::Gradient,
            RailTool::Shape => ToolMode::Shape,
            RailTool::Ruler => ToolMode::Ruler,
            RailTool::Text => ToolMode::Text,
            RailTool::Liquify => ToolMode::Liquify,
            RailTool::Vector => ToolMode::VectorEdit,
            RailTool::Bone => ToolMode::Bone,
            RailTool::Hand => ToolMode::Pan,
            RailTool::Rotate => ToolMode::Rotate,
        };
        if mode != self.tool_mode {
            // Un lazo o polilínea a medias no pasa a la herramienta siguiente.
            self.ui.select.cancel();
        }
        self.tool_mode = mode;
    }

    fn tool_active(&self, t: RailTool) -> bool {
        let painting = |f| self.tool_mode == ToolMode::Brush && Family::of(self.brush_settings.preset) == f;
        let mode = self.tool_mode;
        match t {
            RailTool::Pen => painting(Family::Pen),
            RailTool::Pencil => painting(Family::Pencil),
            RailTool::Brush => painting(Family::Brush),
            RailTool::VectorBrush => mode == ToolMode::VectorBrush,
            RailTool::Decoration => painting(Family::Decoration),
            RailTool::Eraser => mode == ToolMode::Eraser,
            RailTool::Move => mode == ToolMode::Move,
            RailTool::Select => mode == ToolMode::Select,
            RailTool::Wand => mode == ToolMode::AutoSelect,
            RailTool::Eyedropper => mode == ToolMode::Eyedropper,
            RailTool::Blend => mode == ToolMode::Blend,
            RailTool::Fill => mode == ToolMode::Fill,
            RailTool::Gradient => mode == ToolMode::Gradient,
            RailTool::Shape => mode == ToolMode::Shape,
            RailTool::Ruler => mode == ToolMode::Ruler,
            RailTool::Text => mode == ToolMode::Text,
            RailTool::Liquify => mode == ToolMode::Liquify,
            RailTool::Vector => mode == ToolMode::VectorEdit,
            RailTool::Bone => mode == ToolMode::Bone,
            RailTool::Hand => mode == ToolMode::Pan,
            RailTool::Rotate => mode == ToolMode::Rotate,
        }
    }

    pub(crate) fn tools_panel(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new().fill(pal::BG_RAIL()).inner_margin(egui::Margin::symmetric(6, 6));
        let panel = if self.arrangement().rail_right { egui::SidePanel::right("tools_panel") } else { egui::SidePanel::left("tools_panel") };
        panel.resizable(false).exact_width(48.0).frame(frame).show(ctx, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
            // Primero el pie, para que la lista de herramientas se desplace si no cabe.
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                // Pliega a iconos (o despliega) las columnas del lado del riel; si no hay, las otras.
                let near = if self.arrangement().rail_right { Side::Right } else { Side::Left };
                let side = if self.arrangement().columns(near).is_empty() { near.other() } else { near };
                let open = self.arrangement().columns(side).iter().any(|c| !c.iconized);
                let g = if open == (side == Side::Left) { Glyph::ChevronLeft } else { Glyph::ChevronRight };
                let tip = if open { "Plegar paneles a iconos" } else { "Desplegar paneles" };
                if rail_button(ui, ToolIcon::Local(g), false, true, tip).clicked() {
                    for c in self.arrangement_mut().columns_mut(side) {
                        c.iconized = open;
                    }
                }
                ui.add_space(4.0);
                self.color_widget(ui);
                ui.add_space(4.0);
                let can_redo = self.doc.can_redo() && !self.doc.is_transforming();
                if rail_button(ui, ToolIcon::Local(Glyph::Redo), false, can_redo, &self.tip("Rehacer", Action::Redo)).clicked() {
                    self.edit_redo();
                }
                let can_undo = self.doc.can_undo() || self.doc.is_transforming();
                if rail_button(ui, ToolIcon::Local(Glyph::Undo), false, can_undo, &self.tip("Deshacer", Action::Undo)).clicked() {
                    self.edit_undo();
                }
                rail_line(ui);

                ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                    self.rail_grip(ui);
                    egui::ScrollArea::vertical()
                        .id_salt("rail_tools")
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
                            ui.vertical_centered(|ui| {
                                for t in &TOOLS {
                                    if t.gap {
                                        rail_line(ui);
                                    }
                                    let tip = match t.action {
                                        Some(a) => self.tip(t.tip, a),
                                        None => t.tip.to_string(),
                                    };
                                    if rail_button(ui, t.icon, self.tool_active(t.id), t.action.is_some(), &tip).clicked() {
                                        self.select_tool(t.id);
                                    }
                                }
                            });
                        });
                });
            });
        });
    }

    /// Asa superior del riel: arrastrándola pasa al otro lado de la ventana.
    fn rail_grip(&mut self, ui: &mut egui::Ui) {
        let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 8.0), Sense::click_and_drag());
        let c = if resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM().gamma_multiply(0.6) };
        for dx in [-6.0, -2.0, 2.0, 6.0] {
            for dy in [-1.5, 1.5] {
                ui.painter().circle_filled(rect.center() + vec2(dx, dy), 0.8, c);
            }
        }
        if resp.drag_started() {
            self.start_drag(Dragged::Rail, Vec2::ZERO);
        }
        resp.on_hover_text("Arrastra para pasar el riel al otro lado");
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
                if act {
                    p.rect_stroke(rect.shrink(1.0), rad, Stroke::new(1.0, pal::BG_DEEP()), egui::StrokeKind::Inside);
                    p.rect_stroke(rect, rad, Stroke::new(2.0, pal::ACTIVE_BORDER()), egui::StrokeKind::Inside);
                } else {
                    p.rect_stroke(rect, rad, Stroke::new(1.0, pal::BORDER()), egui::StrokeKind::Inside);
                }
            }
            let sc = if r_swap.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
            paint_glyph(p, swap, Glyph::Swap, sc);
            paint_checker(p, clear, 3.0);
            if transparent {
                p.line_segment([clear.left_bottom() + vec2(1.5, -1.5), clear.right_top() + vec2(-1.5, 1.5)], Stroke::new(1.8, pal::DANGER()));
            }
            let stroke = if transparent { Stroke::new(2.0, pal::ACTIVE_BORDER()) } else { Stroke::new(1.0, pal::BORDER()) };
            p.rect_stroke(clear, CornerRadius::same(2), stroke, egui::StrokeKind::Outside);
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
