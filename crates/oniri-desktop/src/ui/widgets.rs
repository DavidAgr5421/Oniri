//! Componentes comunes de los paneles de herramienta (estilo CSP / Adobe): secciones con
//! separador, filas "rótulo + control", deslizador numérico en barra con campo y flechas,
//! casillas cuadradas, botoneras y combos.
#![allow(dead_code)]

use super::prelude::*;
use super::rail::ToolIcon;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::ops::RangeInclusive;

pub(super) const RADIUS: f32 = 3.0;
/// Alto de una fila de propiedad.
pub(super) const CTRL_H: f32 = 22.0;
const LABEL_MAX_W: f32 = 94.0;
const VALUE_W: f32 = 52.0;
const STEP_W: f32 = 12.0;
const FONT: f32 = 11.5;

fn font() -> FontId {
    FontId::proportional(FONT)
}

/// Línea de 1 px a todo el ancho.
pub(super) fn separator(ui: &mut Ui) {
    ui.add_space(1.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, pal::BORDER());
    ui.add_space(1.0);
}

/// Separador seguido del título de la sección (micro-encabezado estilo estudio con indicador lateral).
pub(super) fn section(ui: &mut Ui, title: &str) {
    separator(ui);
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (pip, _) = ui.allocate_exact_size(vec2(2.5, 11.0), Sense::hover());
        ui.painter().rect_filled(pip, 1.0, pal::ACTIVE_BORDER().gamma_multiply(0.85));
        ui.label(
            egui::RichText::new(title.to_uppercase())
                .size(10.0)
                .strong()
                .color(pal::TEXT_DIM())
                .extra_letter_spacing(0.7),
        );
    });
    ui.add_space(1.0);
}

/// Etiqueta micro redondeada (p. ej. `VEC`, `RASTER`, `TXT`, `F1`).
pub(super) fn pill_badge(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(9.5), fg);
    let size = galley.size() + vec2(10.0, 4.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 4.0, bg);
    p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, fg.gamma_multiply(0.32)), StrokeKind::Inside);
    p.galley(rect.center() - galley.size() * 0.5, galley, fg);
    resp
}

/// Píldora interactiva con punto de estado pintado (sin glifos Unicode).
pub(super) fn status_dot_pill(ui: &mut Ui, text: &str, dot_color: Color32, clickable: bool) -> Response {
    let fg = pal::TEXT();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(10.5), fg);
    let size = vec2(galley.size().x + 22.0, 18.0);
    let sense = if clickable { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hovered = clickable && resp.hovered();
    let bg = if hovered { pal::BG_HOVER() } else { pal::BG_INPUT() };
    let border = if hovered { dot_color } else { dot_color.gamma_multiply(0.45) };
    let p = ui.painter();
    p.rect_filled(rect, 9.0, bg);
    p.rect_stroke(rect, 9.0, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    p.circle_filled(pos2(rect.left() + 8.5, rect.center().y), 3.0, dot_color);
    p.galley(pos2(rect.left() + 15.0, rect.center().y - galley.size().y * 0.5), galley, fg);
    resp
}

/// Botón primario con acento de estudio (confirmaciones y acciones principales).
pub(super) fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let enabled = ui.is_enabled();
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font(), pal::TEXT());
    let size = vec2((galley.size().x + 20.0).max(76.0), 25.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let (fill, border, fg) = if !enabled {
        (pal::BG_WIDGET(), pal::BORDER(), pal::TEXT_DIM().gamma_multiply(0.5))
    } else if resp.is_pointer_button_down_on() {
        (pal::ACCENT_PURPLE().gamma_multiply(0.55), pal::ACCENT_LAVENDER(), pal::TEXT())
    } else if resp.hovered() {
        (pal::ACTIVE_BORDER().gamma_multiply(0.45), pal::ACCENT_LAVENDER(), pal::TEXT())
    } else {
        (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER(), pal::TEXT())
    };
    let p = ui.painter();
    p.rect_filled(rect, 4.0, fill);
    p.rect_stroke(rect, 4.0, Stroke::new(1.1_f32, border), StrokeKind::Inside);
    let galley = p.layout_no_wrap(text.to_owned(), font(), fg);
    p.galley(rect.center() - galley.size() * 0.5, galley, fg);
    resp
}

/// Contenedor de tarjeta sutil para agrupar resúmenes, avisos y parámetros.
pub(super) fn card_frame<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    egui::Frame::new()
        .fill(pal::BG_WIDGET())
        .stroke(Stroke::new(1.0_f32, pal::BORDER()))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(8))
        .show(ui, add)
}

/// Pestañas segmentadas dentro de un riel hundido `BG_INPUT` con píldora elevada activa.
pub(super) fn segmented_tabs(ui: &mut Ui, items: &[&str], selected: usize) -> Option<usize> {
    let mut out = None;
    let total_w = ui.available_width().max(60.0);
    let n = items.len().max(1);
    egui::Frame::new()
        .fill(pal::BG_INPUT())
        .stroke(Stroke::new(1.0_f32, pal::BORDER()))
        .corner_radius(egui::CornerRadius::same(5))
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            let inner_w = (total_w - 6.0).max(40.0);
            let share = ((inner_w - 2.0 * (n - 1) as f32) / n as f32).floor().max(24.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                for (i, name) in items.iter().enumerate() {
                    let (rect, resp) = ui.allocate_exact_size(vec2(share, 20.0), Sense::click());
                    let active = i == selected;
                    let p = ui.painter();
                    if active {
                        p.rect_filled(rect, 4.0, pal::ACTIVE_FILL());
                        p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, pal::ACTIVE_BORDER().gamma_multiply(0.85)), StrokeKind::Inside);
                    } else if resp.hovered() {
                        p.rect_filled(rect, 4.0, pal::BG_HOVER());
                    }
                    let fg = if active || resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
                    let galley = p.layout_no_wrap((*name).to_owned(), FontId::proportional(11.0), fg);
                    let clip = p.with_clip_rect(rect.shrink2(vec2(3.0, 0.0)));
                    clip.galley(rect.center() - galley.size() * 0.5, galley, fg);
                    if resp.clicked() {
                        out = Some(i);
                    }
                }
            });
        });
    out
}

/// Insignia tipo tecla física (keycap) para mostrar atajos de teclado.
pub(super) fn keycap(ui: &mut Ui, text: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::monospace(10.0), pal::TEXT());
    let size = vec2((galley.size().x + 12.0).max(22.0), 19.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 4.0, pal::BG_INPUT());
    // Borde inferior ligeramente más grueso para efecto de tecla física.
    p.rect_filled(Rect::from_min_max(pos2(rect.left() + 1.0, rect.bottom() - 2.5), rect.max - vec2(1.0, 0.5)), 2.0, pal::BORDER());
    p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, pal::BORDER()), StrokeKind::Inside);
    p.galley(pos2(rect.center().x - galley.size().x * 0.5, rect.center().y - galley.size().y * 0.5 - 0.5), galley, pal::TEXT());
    resp
}

/// Píldora compacta de telemetría (no interactiva, `BG_INPUT` + borde fino).
pub(super) fn info_chip(ui: &mut Ui, text: &str, fg: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::monospace(10.5), fg);
    let size = vec2(galley.size().x + 12.0, 18.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 4.0, pal::BG_INPUT());
    p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, pal::BORDER().gamma_multiply(0.8)), StrokeKind::Inside);
    p.galley(rect.center() - galley.size() * 0.5, galley, fg);
    resp
}

/// Texto de ayuda atenuado.
pub(super) fn hint(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(egui::RichText::new(text).size(10.5).color(pal::TEXT_DIM())).wrap());
}

/// Rótulo de ancho fijo a la izquierda de una fila.
fn field_label(ui: &mut Ui, label: &str) {
    let w = (ui.available_width() * 0.40).clamp(56.0, LABEL_MAX_W);
    let (r, resp) = ui.allocate_exact_size(vec2(w, CTRL_H), Sense::hover());
    let g = ui.painter().layout_no_wrap(label.to_owned(), font(), pal::TEXT_DIM());
    let clipped = g.size().x > r.width();
    ui.painter()
        .with_clip_rect(r.intersect(ui.clip_rect()))
        .galley(pos2(r.left(), r.center().y - g.size().y * 0.5), g, pal::TEXT_DIM());
    if clipped {
        resp.on_hover_text(label);
    }
}

/// Fila "rótulo | control".
pub(super) fn field<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        field_label(ui, label);
        add(ui)
    })
    .inner
}

/// Combo que llena el resto de la fila.
pub(super) fn select(ui: &mut Ui, label: &str, id_salt: &str, selected: &str, add: impl FnOnce(&mut Ui)) {
    field(ui, label, |ui| {
        let w = (ui.available_width() - 4.0).max(60.0);
        egui::ComboBox::from_id_salt(id_salt).selected_text(selected).width(w).truncate().show_ui(ui, add);
    });
}

fn step_of(decimals: usize) -> f32 {
    match decimals {
        0 => 1.0,
        1 => 0.5,
        _ => 0.05,
    }
}

fn to_unit(v: f32, lo: f32, hi: f32, log: bool) -> f32 {
    let t = if log {
        let (lo, hi) = (lo.max(1e-3), hi.max(2e-3));
        (v.max(lo) / lo).ln() / (hi / lo).ln()
    } else {
        (v - lo) / (hi - lo).max(f32::EPSILON)
    };
    t.clamp(0.0, 1.0)
}

fn from_unit(t: f32, lo: f32, hi: f32, log: bool) -> f32 {
    if log {
        let (lo, hi) = (lo.max(1e-3), hi.max(2e-3));
        lo * (hi / lo).powf(t)
    } else {
        lo + t * (hi - lo)
    }
}

/// Barra rellena plana: arrastrar o pulsar fija el valor.
pub(super) fn bar(ui: &mut Ui, width: f32, v: &mut f32, range: RangeInclusive<f32>, log: bool) -> Response {
    let (lo, hi) = (*range.start(), *range.end());
    let (rect, mut resp) = ui.allocate_exact_size(vec2(width, CTRL_H), Sense::click_and_drag());
    let track = rect.shrink2(vec2(0.0, 5.0));
    if resp.is_pointer_button_down_on() || resp.dragged() {
        if let Some(p) = resp.interact_pointer_pos() {
            let t = ((p.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
            let nv = from_unit(t, lo, hi, log).clamp(lo, hi);
            if nv != *v {
                *v = nv;
                resp.mark_changed();
            }
        }
    }
    let x = track.left() + to_unit(*v, lo, hi, log) * track.width();
    let hot = resp.hovered() || resp.dragged();
    let p = ui.painter();
    p.rect_filled(track, 3.0, pal::BG_INPUT());
    let fill_col = if hot { pal::ACTIVE_BORDER() } else { pal::ACTIVE_BORDER().gamma_multiply(0.75) };
    p.rect_filled(Rect::from_min_max(track.min, pos2(x, track.max.y)), 3.0, fill_col);
    p.rect_stroke(track, 3.0, Stroke::new(1.0_f32, if hot { pal::ACTIVE_BORDER() } else { pal::BORDER() }), StrokeKind::Inside);
    let hx = x.clamp(track.left() + 2.0, track.right() - 2.0);
    let hw = if hot { 5.0 } else { 3.5 };
    let hh = if hot { track.height() + 5.0 } else { track.height() + 3.0 };
    let thumb = Rect::from_center_size(pos2(hx, track.center().y), vec2(hw, hh));
    p.rect_filled(thumb, 2.0, pal::TEXT());
    p.rect_stroke(thumb, 2.0, Stroke::new(1.0_f32, pal::BG_DEEP().gamma_multiply(0.7)), StrokeKind::Outside);
    resp
}

/// Flechas apiladas arriba / abajo. Devuelve -1, 0 o 1.
fn stepper(ui: &mut Ui, id: egui::Id) -> i32 {
    let (rect, _) = ui.allocate_exact_size(vec2(STEP_W, CTRL_H), Sense::hover());
    let mut out = 0;
    for (dir, r) in [
        (1, Rect::from_min_max(rect.min, pos2(rect.right(), rect.center().y))),
        (-1, Rect::from_min_max(pos2(rect.left(), rect.center().y), rect.max)),
    ] {
        let resp = ui.interact(r, id.with(("step", dir)), Sense::click());
        if resp.clicked() {
            out = dir;
        }
        let col = if resp.hovered() { pal::TEXT() } else { pal::TEXT_DIM() };
        let c = r.center();
        let d = dir as f32;
        ui.painter().add(egui::Shape::convex_polygon(
            vec![pos2(c.x - 3.5, c.y + 2.0 * d), pos2(c.x, c.y - 2.5 * d), pos2(c.x + 3.5, c.y + 2.0 * d)],
            col,
            Stroke::NONE,
        ));
    }
    out
}

/// Campo numérico editable con fondo propio.
pub(super) fn number(ui: &mut Ui, width: f32, v: &mut f32, range: RangeInclusive<f32>, suffix: &str, decimals: usize) -> Response {
    ui.scope(|ui| {
        ui.style_mut().override_font_id = Some(FontId::monospace(11.0));
        let w = &mut ui.visuals_mut().widgets;
        for s in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            s.weak_bg_fill = pal::BG_INPUT();
            s.bg_fill = pal::BG_INPUT();
        }
        ui.spacing_mut().button_padding = vec2(3.0, 1.0);
        ui.spacing_mut().interact_size = vec2(width, CTRL_H - 4.0);
        ui.add_sized(
            vec2(width, CTRL_H - 2.0),
            egui::DragValue::new(v).range(range).speed(if decimals == 0 { 0.3 } else { 0.05 }).max_decimals(decimals).suffix(suffix),
        )
    })
    .inner
}

fn slider_impl(ui: &mut Ui, label: &str, v: &mut f32, range: RangeInclusive<f32>, suffix: &str, decimals: usize, log: bool) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        field_label(ui, label);
        let bar_w = (ui.available_width() - VALUE_W - STEP_W - 10.0).max(24.0);
        let mut resp = bar(ui, bar_w, v, range.clone(), log);
        let value = number(ui, VALUE_W, v, range.clone(), suffix, decimals);
        let step = stepper(ui, resp.id);
        let value_changed = value.changed();
        resp = resp.union(value);
        if step != 0 {
            let nv = (*v + step as f32 * step_of(decimals)).clamp(*range.start(), *range.end());
            if nv != *v {
                *v = nv;
                resp.mark_changed();
            }
        }
        if value_changed {
            resp.mark_changed();
        }
        resp
    })
    .inner
}

/// Fila CSP: rótulo, barra, valor y flechas.
pub(super) fn num_slider(ui: &mut Ui, label: &str, v: &mut f32, range: RangeInclusive<f32>, suffix: &str, decimals: usize) -> Response {
    slider_impl(ui, label, v, range, suffix, decimals, false)
}

/// Como `num_slider`, con barra logarítmica (rangos amplios como tamaños).
pub(super) fn num_slider_log(ui: &mut Ui, label: &str, v: &mut f32, range: RangeInclusive<f32>, suffix: &str, decimals: usize) -> Response {
    slider_impl(ui, label, v, range, suffix, decimals, true)
}

/// `num_slider` para enteros.
pub(super) fn int_slider(ui: &mut Ui, label: &str, v: &mut i32, range: RangeInclusive<i32>, suffix: &str) -> Response {
    let mut f = *v as f32;
    let mut resp = num_slider(ui, label, &mut f, *range.start() as f32..=*range.end() as f32, suffix, 0);
    let n = f.round() as i32;
    if n != *v {
        *v = n;
        resp.mark_changed();
    }
    resp
}

/// Casilla cuadrada de 14 px.
pub(super) fn check(ui: &mut Ui, v: &mut bool, label: &str) -> Response {
    let wrap = (ui.available_width() - 20.0).max(40.0);
    let enabled = ui.is_enabled();
    let g = ui.painter().layout(label.to_owned(), font(), pal::TEXT(), wrap);
    let size = vec2(20.0 + g.size().x, g.size().y.max(18.0));
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *v = !*v;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, *v, label));
    let b = Rect::from_center_size(pos2(rect.left() + 7.0, rect.center().y), Vec2::splat(14.0));
    let p = ui.painter();
    if *v {
        p.rect_filled(b, 2.0, pal::ACTIVE_BORDER());
        p.add(egui::Shape::line(
            vec![pos2(b.left() + 3.0, b.center().y), pos2(b.left() + 6.0, b.bottom() - 4.0), pos2(b.right() - 3.0, b.top() + 4.0)],
            Stroke::new(1.8_f32, pal::BG_INPUT()),
        ));
    } else {
        p.rect_filled(b, 2.0, pal::BG_INPUT());
        let col = if resp.hovered() { pal::ACTIVE_BORDER() } else { pal::TEXT_DIM().gamma_multiply(0.7) };
        p.rect_stroke(b, 2.0, Stroke::new(1.0_f32, col), StrokeKind::Inside);
    }
    p.galley(pos2(rect.left() + 20.0, rect.center().y - g.size().y * 0.5), g, pal::TEXT());
    resp
}

fn paint_toggle(ui: &Ui, rect: Rect, active: bool, hovered: bool) -> Color32 {
    let (bg, border) = if active {
        (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER())
    } else if hovered {
        (pal::BG_HOVER(), pal::BORDER())
    } else {
        (pal::BG_WIDGET(), pal::BORDER())
    };
    let p = ui.painter();
    p.rect_filled(rect, RADIUS, bg);
    p.rect_stroke(rect, RADIUS, Stroke::new(1.0_f32, border), StrokeKind::Inside);
    if active || hovered {
        pal::TEXT()
    } else {
        pal::TEXT_DIM()
    }
}

/// Botón cuadrado de icono con estado.
pub(super) fn icon_toggle(ui: &mut Ui, icon: ToolIcon, active: bool, tip: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 24.0), Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, tip));
    let fg = paint_toggle(ui, rect, active, resp.hovered());
    icon.paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(16.0)), fg);
    resp.on_hover_text(tip)
}

/// Fila de iconos excluyentes (con rótulo opcional). Devuelve el índice pulsado.
pub(super) fn icon_toggles(ui: &mut Ui, label: &str, items: &[(ToolIcon, &str)], selected: usize) -> Option<usize> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
        if !label.is_empty() {
            field_label(ui, label);
        }
        for (i, (icon, tip)) in items.iter().enumerate() {
            if icon_toggle(ui, *icon, i == selected, tip).clicked() {
                out = Some(i);
            }
        }
    });
    out
}

/// Botonera de texto excluyente que llena el ancho (pasa de línea si no cabe).
pub(super) fn segmented(ui: &mut Ui, items: &[&str], selected: usize) -> Option<usize> {
    let mut out = None;
    let share = ((ui.available_width() - 2.0 * (items.len().max(1) - 1) as f32) / items.len().max(1) as f32).floor();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        for (i, name) in items.iter().enumerate() {
            let natural = ui.painter().layout_no_wrap((*name).to_owned(), font(), pal::TEXT()).size().x + 10.0;
            let (rect, resp) = ui.allocate_exact_size(vec2(share.max(natural), CTRL_H), Sense::click());
            let enabled = ui.is_enabled();
            let active = i == selected;
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, active, *name));
            let fg = paint_toggle(ui, rect, active, resp.hovered());
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, *name, font(), fg);
            if resp.clicked() {
                out = Some(i);
            }
        }
    });
    out
}

/// Botones planos que se reparten el ancho. `items`: (texto, habilitado). Devuelve el pulsado.
pub(super) fn button_row(ui: &mut Ui, items: &[(&str, bool)]) -> Option<usize> {
    let mut out = None;
    let n = items.len().max(1) as f32;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);
        ui.spacing_mut().button_padding = vec2(4.0, 3.0);
        let w = ((ui.available_width() - 4.0 * (n - 1.0)) / n).floor();
        for (i, (name, enabled)) in items.iter().enumerate() {
            let b = egui::Button::new(egui::RichText::new(*name).size(FONT)).truncate();
            let resp = ui.add_enabled_ui(*enabled, |ui| ui.add_sized(vec2(w, 24.0), b)).inner;
            if resp.clicked() {
                out = Some(i);
            }
        }
    });
    out
}

/// Botón plano a todo el ancho.
pub(super) fn wide_button(ui: &mut Ui, text: &str) -> Response {
    let w = ui.available_width();
    ui.add_sized(vec2(w, 24.0), egui::Button::new(egui::RichText::new(text).size(FONT)).truncate())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_mapping_roundtrips() {
        for log in [false, true] {
            for v in [1.0, 10.0, 150.0, 300.0] {
                let back = from_unit(to_unit(v, 1.0, 300.0, log), 1.0, 300.0, log);
                assert!((back - v).abs() < 0.01, "{log} {v} {back}");
            }
        }
    }
}
