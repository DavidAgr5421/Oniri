//! Propiedad de herramienta del pincel: secciones avanzadas del motor de pincel (punta, textura, efectos,
//! borde acuoso, espray, pincel doble) y editor de curvas de efectores.
use super::prelude::*;
use super::widgets;
use crate::brush_engine::{
    BrushParams, Curve, Effector, IntervalMode, PaperKind, ProcTip, StrokeBlend, TipCycle, TipShape,
};
use egui::{Pos2, Rect, Sense, Stroke, Ui, Vec2};
use std::ops::RangeInclusive;

/// Editor de curva 0..1 → 0..1 con puntos arrastrables. Doble clic = añadir punto; clic secundario
/// sobre un punto intermedio = quitarlo. Devuelve `true` si cambió.
pub(crate) fn curve_editor(ui: &mut Ui, id: egui::Id, c: &mut Curve) -> bool {
    let w = ui.available_width().min(220.0);
    curve_editor_sized(ui, id, c, Vec2::new(w, 70.0)).0
}

/// Como [`curve_editor`] con tamaño fijo; devuelve además el área 0..1 de la gráfica, para
/// superponer información.
pub(crate) fn curve_editor_sized(ui: &mut Ui, id: egui::Id, c: &mut Curve, size: Vec2) -> (bool, Rect) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let p = ui.painter();
    p.rect_filled(rect, 3.0, pal::BG_INPUT());
    p.rect_stroke(rect, 3.0, Stroke::new(1.0_f32, pal::BORDER()), egui::StrokeKind::Inside);
    let inner = rect.shrink(5.0);
    let to_s = |q: [f32; 2]| Pos2::new(inner.left() + q[0] * inner.width(), inner.bottom() - q[1] * inner.height());
    for k in 1..4 {
        let t = k as f32 / 4.0;
        p.line_segment(
            [Pos2::new(inner.left() + t * inner.width(), inner.top()), Pos2::new(inner.left() + t * inner.width(), inner.bottom())],
            Stroke::new(0.5_f32, pal::BORDER()),
        );
        p.line_segment(
            [Pos2::new(inner.left(), inner.top() + t * inner.height()), Pos2::new(inner.right(), inner.top() + t * inner.height())],
            Stroke::new(0.5_f32, pal::BORDER()),
        );
    }
    let line: Vec<Pos2> = c.pts.iter().map(|q| to_s(*q)).collect();
    p.add(egui::Shape::line(line, Stroke::new(1.5_f32, pal::HIGHLIGHT())));
    for q in &c.pts {
        p.circle_filled(to_s(*q), 3.5, pal::TEXT());
    }
    let mut changed = false;
    let from_s = |pos: Pos2| -> [f32; 2] {
        [((pos.x - inner.left()) / inner.width()).clamp(0.0, 1.0), ((inner.bottom() - pos.y) / inner.height()).clamp(0.0, 1.0)]
    };
    let drag_id = id.with("drag");
    if resp.drag_started() {
        // Un arrastre que no empieza sobre un punto no debe mover el último arrastrado.
        ui.ctx().data_mut(|dm| dm.remove::<usize>(drag_id));
        if let Some(pos) = resp.interact_pointer_pos() {
            let near = c.pts.iter().enumerate().map(|(i, q)| (i, to_s(*q).distance(pos))).min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, d)) = near {
                if d < 10.0 {
                    ui.ctx().data_mut(|dm| dm.insert_temp(drag_id, i));
                }
            }
        }
    }
    if resp.dragged() {
        if let (Some(pos), Some(i)) = (resp.interact_pointer_pos(), ui.ctx().data(|dm| dm.get_temp::<usize>(drag_id))) {
            if i < c.pts.len() {
                let mut q = from_s(pos);
                let last = c.pts.len() - 1;
                if i == 0 {
                    q[0] = 0.0;
                } else if i == last {
                    q[0] = 1.0;
                } else {
                    q[0] = q[0].clamp(c.pts[i - 1][0], c.pts[i + 1][0]);
                }
                c.pts[i] = q;
                changed = true;
            }
        }
    }
    if resp.double_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            c.pts.push(from_s(pos));
            c.sanitize();
            changed = true;
        }
    }
    if resp.secondary_clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let last = c.pts.len().saturating_sub(1);
            if let Some(i) = (1..last).find(|&i| to_s(c.pts[i]).distance(pos) < 10.0) {
                c.pts.remove(i);
                changed = true;
            }
        }
    }
    resp.on_hover_text("Arrastra los puntos · doble clic: añadir · clic derecho: quitar");
    (changed, inner)
}

/// Casilla + editor de curva para una fuente (presión / inclinación / velocidad).
fn source_row(ui: &mut Ui, id: egui::Id, label: &str, slot: &mut Option<Curve>, default: Curve) {
    let mut on = slot.is_some();
    if widgets::check(ui, &mut on, label).changed() {
        *slot = on.then(|| default.clone());
    }
    if let Some(c) = slot {
        curve_editor(ui, id, c);
    }
}

/// Efector completo: fuentes, aleatorio y mínimo.
fn effector_ui(ui: &mut Ui, id: &str, title: &str, e: &mut Effector) {
    let active = e.is_active();
    egui::CollapsingHeader::new(egui::RichText::new(format!("{}{}", title, if active { " •" } else { "" })).size(11.0))
        .id_salt(id)
        .default_open(false)
        .show(ui, |ui| {
            let base = egui::Id::new(id);
            source_row(ui, base.with("p"), "Presión", &mut e.pressure, Curve::linear());
            source_row(ui, base.with("t"), "Inclinación", &mut e.tilt, Curve::linear());
            source_row(ui, base.with("v"), "Velocidad", &mut e.velocity, Curve::inverse());
            pct_slider(ui, "Aleatorio", &mut e.random, 0.0, 1.0);
            pct_slider(ui, "Mínimo", &mut e.min, 0.0, 1.0);
        });
}

/// Deslizador que solo escribe cuando el usuario cambia el valor: un ajuste guardado fuera del
/// rango del control no se recorta por el mero hecho de mostrarlo.
fn kept_slider(ui: &mut Ui, label: &str, v: &mut f32, range: RangeInclusive<f32>, suffix: &str, decimals: usize) {
    let shown = v.clamp(*range.start(), *range.end());
    let mut new = *v;
    if widgets::num_slider(ui, label, &mut new, range, suffix, decimals).changed() && new != shown {
        *v = new;
    }
}

/// Valor 0..1 mostrado en %.
fn pct_slider(ui: &mut Ui, label: &str, v: &mut f32, lo: f32, hi: f32) {
    let old = *v * 100.0;
    let mut p = old;
    // Rangos muy estrechos (densidad de espray) necesitan decimales.
    let decimals = if lo > 0.0 && lo < 0.01 { 1 } else { 0 };
    kept_slider(ui, label, &mut p, lo * 100.0..=hi * 100.0, " %", decimals);
    if p != old {
        *v = p / 100.0;
    }
}

fn px_slider(ui: &mut Ui, label: &str, v: &mut f32, lo: f32, hi: f32) {
    kept_slider(ui, label, v, lo..=hi, " px", 1);
}

/// Sección plegable separada por una línea con encabezado estilo estudio.
fn fold(ui: &mut Ui, id: &str, title: &str, add: impl FnOnce(&mut Ui)) {
    widgets::separator(ui);
    egui::CollapsingHeader::new(
        egui::RichText::new(title.to_uppercase())
            .size(10.0)
            .strong()
            .color(pal::TEXT_DIM())
            .extra_letter_spacing(0.7),
    )
    .id_salt(id)
    .default_open(false)
    .show(ui, add);
}

impl OniriApp {
    /// Secciones colapsables del motor de pincel.
    pub(crate) fn brush_advanced_controls(&mut self, ui: &mut Ui) {
        let s = &mut self.brush_settings.params;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
            let w = &mut ui.visuals_mut().widgets;
            for v in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
                v.corner_radius = egui::CornerRadius::same(widgets::RADIUS as u8);
            }
            advanced(ui, s);
        });
    }
}

fn advanced(ui: &mut Ui, s: &mut BrushParams) {
    widgets::separator(ui);

    // Modo de fusión del trazo.
    widgets::select(ui, "Modo del trazo", "stroke_blend", s.blend.name(), |ui| {
        for b in StrokeBlend::ALL {
            ui.selectable_value(&mut s.blend, b, b.name());
        }
    });
    let interval_name = match s.interval_mode {
        IntervalMode::Ratio => "% del tamaño",
        IntervalMode::Pixels => "Píxeles",
        IntervalMode::Auto => "Automático",
    };
    widgets::select(ui, "Tipo de intervalo", "interval_mode", interval_name, |ui| {
        ui.selectable_value(&mut s.interval_mode, IntervalMode::Ratio, "% del tamaño");
        ui.selectable_value(&mut s.interval_mode, IntervalMode::Pixels, "Píxeles");
        ui.selectable_value(&mut s.interval_mode, IntervalMode::Auto, "Automático");
    });
    widgets::check(ui, &mut s.adjust_flow_by_interval, "Ajustar densidad al intervalo");
    widgets::check(ui, &mut s.stabilize_by_zoom, "Escalar estabilización con el zoom");
    pct_slider(ui, "Afinado al levantar", &mut s.stickness, 0.0, 1.0);

    fold(ui, "bp_tip", "Punta", |ui| {
        let n = s.tip.tips.len();
        for i in 0..n {
            let mut cur = s.tip.tips[i];
            let name = cur.name().to_string();
            widgets::select(ui, &format!("Punta {}", i + 1), &format!("tip_sel_{i}"), &name, |ui| {
                for t in TipShape::all() {
                    ui.selectable_value(&mut cur, t, t.name());
                }
            });
            s.tip.tips[i] = cur;
        }
        match widgets::button_row(ui, &[("+ punta", n < 6), ("− punta", n > 1)]) {
            Some(0) if n < 6 => s.tip.tips.push(TipShape::Image(ProcTip::PencilGrain1)),
            Some(1) if n > 1 => {
                s.tip.tips.pop();
            }
            _ => {}
        }
        if n > 1 {
            let name = if s.tip.cycle == TipCycle::Sequential { "Secuencial" } else { "Aleatorio" };
            widgets::select(ui, "Ciclo", "tip_cycle", name, |ui| {
                ui.selectable_value(&mut s.tip.cycle, TipCycle::Sequential, "Secuencial");
                ui.selectable_value(&mut s.tip.cycle, TipCycle::Random, "Aleatorio");
            });
        }
        pct_slider(ui, "Grosor", &mut s.tip.thickness, 0.05, 1.0);
        kept_slider(ui, "Rotación", &mut s.tip.rotation, -180.0..=180.0, "°", 0);
        widgets::check(ui, &mut s.tip.follow_direction, "Seguir la dirección del trazo");
        widgets::check(ui, &mut s.tip.follow_tilt, "Ángulo según la inclinación del lápiz");
        pct_slider(ui, "Rotación aleatoria", &mut s.tip.random_rotation, 0.0, 1.0);
    });

    fold(ui, "bp_tex", "Textura", |ui| {
        widgets::check(ui, &mut s.texture.enabled, "Usar textura de papel");
        if s.texture.enabled {
            let name = s.texture.mode.name().to_string();
            widgets::select(ui, "Modo", "tex_mode", &name, |ui| {
                for m in crate::brush_engine::TextureMode::ALL {
                    ui.selectable_value(&mut s.texture.mode, m, m.name());
                }
            });
            let name = s.texture.kind.name().to_string();
            widgets::select(ui, "Material", "tex_kind", &name, |ui| {
                for k in PaperKind::ALL {
                    ui.selectable_value(&mut s.texture.kind, k, k.name());
                }
            });
            pct_slider(ui, "Escala", &mut s.texture.scale, 0.1, 4.0);
            pct_slider(ui, "Densidad", &mut s.texture.density, 0.0, 1.0);
            pct_slider(ui, "Contraste", &mut s.texture.contrast, -1.0, 1.0);
            pct_slider(ui, "Brillo", &mut s.texture.brightness, -1.0, 1.0);
            widgets::check(ui, &mut s.texture.reverse, "Invertir");
            widgets::check(ui, &mut s.texture.per_stroke, "Aplicar al trazo completo");
            effector_ui(ui, "fx_tex", "Densidad de textura (efecto)", &mut s.texture_fx);
        }
    });

    fold(ui, "bp_fx", "Efectos (presión / inclinación / velocidad)", |ui| {
        effector_ui(ui, "fx_size", "Tamaño", &mut s.size_fx);
        effector_ui(ui, "fx_flow", "Densidad", &mut s.flow_fx);
        effector_ui(ui, "fx_opacity", "Opacidad del sello", &mut s.opacity_fx);
        effector_ui(ui, "fx_thick", "Grosor", &mut s.thickness_fx);
        widgets::section(ui, "Variación de color");
        let j = &mut s.jitter;
        pct_slider(ui, "Tono", &mut j.hue, 0.0, 0.5);
        pct_slider(ui, "Saturación", &mut j.saturation, 0.0, 0.5);
        pct_slider(ui, "Valor", &mut j.value, 0.0, 0.5);
        widgets::check(ui, &mut j.per_stroke, "Una variación por trazo");
    });

    fold(ui, "bp_water", "Borde acuoso", |ui| {
        let w = &mut s.water_edge;
        widgets::check(ui, &mut w.enabled, "Activar borde acuoso");
        if w.enabled {
            px_slider(ui, "Radio", &mut w.radius, 1.0, 20.0);
            pct_slider(ui, "Potencia de opacidad", &mut w.alpha_power, 0.0, 1.0);
            pct_slider(ui, "Potencia de valor", &mut w.value_power, 0.0, 1.0);
            px_slider(ui, "Desenfoque", &mut w.blur, 0.0, 10.0);
        }
    });

    fold(ui, "bp_spray", "Espray", |ui| {
        let sp = &mut s.spray;
        widgets::check(ui, &mut sp.enabled, "Usar espray");
        if sp.enabled {
            px_slider(ui, "Tamaño de partícula", &mut sp.particle_size, 0.8, 60.0);
            pct_slider(ui, "Densidad", &mut sp.density, 0.001, 0.5);
            pct_slider(ui, "Sesgo (borde ↔ centro)", &mut sp.bias, -1.0, 1.0);
            pct_slider(ui, "Variación de tamaño", &mut sp.size_random, 0.0, 1.0);
            effector_ui(ui, "fx_spray", "Densidad de espray (efecto)", &mut s.spray_density_fx);
        }
    });

    fold(ui, "bp_dual", "Pincel doble", |ui| {
        let d = &mut s.dual;
        widgets::check(ui, &mut d.enabled, "Usar pincel doble");
        if d.enabled {
            let name = d.tip.name().to_string();
            widgets::select(ui, "Punta", "dual_tip", &name, |ui| {
                for t in ProcTip::ALL {
                    ui.selectable_value(&mut d.tip, t, t.name());
                }
            });
            px_slider(ui, "Tamaño", &mut d.size, 2.0, 200.0);
            pct_slider(ui, "Densidad", &mut d.flow, 0.0, 1.0);
            widgets::check(ui, &mut d.subtract, "Sustraer");
        }
    });
}
