//! Propiedad de herramienta del pincel: secciones avanzadas del motor CSP (punta, textura, efectos,
//! borde acuoso, espray, pincel doble) y editor de curvas de efectores.
use super::dock::{oniri_slider, value_row};
use super::prelude::*;
use crate::brush_engine::{
    Curve, Effector, IntervalMode, PaperKind, ProcTip, StrokeBlend, TipCycle, TipShape,
};
use egui::{Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2};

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

fn small_label(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).size(11.0).color(pal::TEXT_DIM()));
}

/// Casilla + editor de curva para una fuente (presión / inclinación / velocidad).
fn source_row(ui: &mut Ui, id: egui::Id, label: &str, slot: &mut Option<Curve>, default: Curve) {
    let mut on = slot.is_some();
    if ui.checkbox(&mut on, egui::RichText::new(label).size(11.0).color(pal::TEXT_DIM())).changed() {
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
            let mut r = e.random * 100.0;
            value_row(ui, "Aleatorio", |ui| {
                ui.label(egui::RichText::new(format!("{:.0} %", r)).size(10.5).color(pal::HIGHLIGHT()));
            });
            oniri_slider(ui, &mut r, 0.0..=100.0);
            e.random = r / 100.0;
            let mut m = e.min * 100.0;
            value_row(ui, "Mínimo", |ui| {
                ui.label(egui::RichText::new(format!("{:.0} %", m)).size(10.5).color(pal::HIGHLIGHT()));
            });
            oniri_slider(ui, &mut m, 0.0..=100.0);
            e.min = m / 100.0;
        });
}

fn pct_slider(ui: &mut Ui, label: &str, v: &mut f32, lo: f32, hi: f32) {
    let mut p = *v * 100.0;
    value_row(ui, label, |ui| {
        ui.label(egui::RichText::new(format!("{:.0} %", p)).size(10.5).color(pal::HIGHLIGHT()));
    });
    oniri_slider(ui, &mut p, lo * 100.0..=hi * 100.0);
    *v = p / 100.0;
}

fn px_slider(ui: &mut Ui, label: &str, v: &mut f32, lo: f32, hi: f32) {
    value_row(ui, label, |ui| {
        ui.label(egui::RichText::new(format!("{:.1} px", *v)).size(10.5).color(pal::HIGHLIGHT()));
    });
    oniri_slider(ui, v, lo..=hi);
}

impl OniriApp {
    /// Secciones colapsables del motor de pincel.
    pub(crate) fn brush_advanced_controls(&mut self, ui: &mut Ui) {
        let s = &mut self.brush_settings.params;
        ui.add_space(4.0);

        // Modo de fusión del trazo.
        value_row(ui, "Modo del trazo", |ui| {
            egui::ComboBox::from_id_salt("stroke_blend").selected_text(s.blend.name()).width(130.0).show_ui(ui, |ui| {
                for b in StrokeBlend::ALL {
                    ui.selectable_value(&mut s.blend, b, b.name());
                }
            });
        });
        value_row(ui, "Tipo de intervalo", |ui| {
            egui::ComboBox::from_id_salt("interval_mode")
                .selected_text(match s.interval_mode {
                    IntervalMode::Ratio => "% del tamaño",
                    IntervalMode::Pixels => "Píxeles",
                    IntervalMode::Auto => "Automático",
                })
                .width(130.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut s.interval_mode, IntervalMode::Ratio, "% del tamaño");
                    ui.selectable_value(&mut s.interval_mode, IntervalMode::Pixels, "Píxeles");
                    ui.selectable_value(&mut s.interval_mode, IntervalMode::Auto, "Automático");
                });
        });

        egui::CollapsingHeader::new(egui::RichText::new("Punta").size(11.5)).id_salt("bp_tip").default_open(false).show(ui, |ui| {
            let n = s.tip.tips.len();
            for i in 0..n {
                let mut cur = s.tip.tips[i];
                egui::ComboBox::from_id_salt(("tip_sel", i)).selected_text(cur.name()).width(160.0).show_ui(ui, |ui| {
                    for t in TipShape::all() {
                        ui.selectable_value(&mut cur, t, t.name());
                    }
                });
                s.tip.tips[i] = cur;
            }
            ui.horizontal(|ui| {
                if ui.small_button("+ punta").clicked() && n < 6 {
                    s.tip.tips.push(TipShape::Image(ProcTip::PencilGrain1));
                }
                if ui.small_button("− punta").clicked() && n > 1 {
                    s.tip.tips.pop();
                }
            });
            if n > 1 {
                value_row(ui, "Ciclo", |ui| {
                    egui::ComboBox::from_id_salt("tip_cycle")
                        .selected_text(if s.tip.cycle == TipCycle::Sequential { "Secuencial" } else { "Aleatorio" })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.tip.cycle, TipCycle::Sequential, "Secuencial");
                            ui.selectable_value(&mut s.tip.cycle, TipCycle::Random, "Aleatorio");
                        });
                });
            }
            pct_slider(ui, "Grosor", &mut s.tip.thickness, 0.05, 1.0);
            value_row(ui, "Rotación", |ui| {
                ui.label(egui::RichText::new(format!("{:.0}°", s.tip.rotation)).size(10.5).color(pal::HIGHLIGHT()));
            });
            oniri_slider(ui, &mut s.tip.rotation, -180.0..=180.0);
            ui.checkbox(&mut s.tip.follow_direction, egui::RichText::new("Seguir la dirección del trazo").size(11.0).color(pal::TEXT_DIM()));
            ui.checkbox(&mut s.tip.follow_tilt, egui::RichText::new("Ángulo según la inclinación del lápiz").size(11.0).color(pal::TEXT_DIM()));
            pct_slider(ui, "Rotación aleatoria", &mut s.tip.random_rotation, 0.0, 1.0);
        });

        egui::CollapsingHeader::new(egui::RichText::new("Textura").size(11.5)).id_salt("bp_tex").default_open(false).show(ui, |ui| {
            ui.checkbox(&mut s.texture.enabled, egui::RichText::new("Usar textura de papel").size(11.0).color(pal::TEXT_DIM()));
            if s.texture.enabled {
                value_row(ui, "Modo", |ui| {
                    egui::ComboBox::from_id_salt("tex_mode").selected_text(s.texture.mode.name()).show_ui(ui, |ui| {
                        for m in crate::brush_engine::TextureMode::ALL {
                            ui.selectable_value(&mut s.texture.mode, m, m.name());
                        }
                    });
                });
                value_row(ui, "Material", |ui| {
                    egui::ComboBox::from_id_salt("tex_kind").selected_text(s.texture.kind.name()).show_ui(ui, |ui| {
                        for k in PaperKind::ALL {
                            ui.selectable_value(&mut s.texture.kind, k, k.name());
                        }
                    });
                });
                pct_slider(ui, "Escala", &mut s.texture.scale, 0.1, 4.0);
                pct_slider(ui, "Densidad", &mut s.texture.density, 0.0, 1.0);
                pct_slider(ui, "Contraste", &mut s.texture.contrast, -1.0, 1.0);
                pct_slider(ui, "Brillo", &mut s.texture.brightness, -1.0, 1.0);
                ui.checkbox(&mut s.texture.reverse, egui::RichText::new("Invertir").size(11.0).color(pal::TEXT_DIM()));
                ui.checkbox(&mut s.texture.per_stroke, egui::RichText::new("Aplicar al trazo completo").size(11.0).color(pal::TEXT_DIM()));
                effector_ui(ui, "fx_tex", "Densidad de textura (efecto)", &mut s.texture_fx);
            }
        });

        egui::CollapsingHeader::new(egui::RichText::new("Efectos (presión / inclinación / velocidad)").size(11.5))
            .id_salt("bp_fx")
            .default_open(false)
            .show(ui, |ui| {
                effector_ui(ui, "fx_size", "Tamaño", &mut s.size_fx);
                effector_ui(ui, "fx_flow", "Densidad", &mut s.flow_fx);
                effector_ui(ui, "fx_opacity", "Opacidad del sello", &mut s.opacity_fx);
                effector_ui(ui, "fx_thick", "Grosor", &mut s.thickness_fx);
                ui.add_space(2.0);
                small_label(ui, "Variación de color");
                let j = &mut s.jitter;
                pct_slider(ui, "Tono", &mut j.hue, 0.0, 0.5);
                pct_slider(ui, "Saturación", &mut j.saturation, 0.0, 0.5);
                pct_slider(ui, "Valor", &mut j.value, 0.0, 0.5);
                ui.checkbox(&mut j.per_stroke, egui::RichText::new("Una variación por trazo").size(11.0).color(pal::TEXT_DIM()));
            });

        egui::CollapsingHeader::new(egui::RichText::new("Borde acuoso").size(11.5)).id_salt("bp_water").default_open(false).show(ui, |ui| {
            let w = &mut s.water_edge;
            ui.checkbox(&mut w.enabled, egui::RichText::new("Activar borde acuoso").size(11.0).color(pal::TEXT_DIM()));
            if w.enabled {
                px_slider(ui, "Radio", &mut w.radius, 1.0, 20.0);
                pct_slider(ui, "Potencia de opacidad", &mut w.alpha_power, 0.0, 1.0);
                pct_slider(ui, "Potencia de valor", &mut w.value_power, 0.0, 1.0);
                px_slider(ui, "Desenfoque", &mut w.blur, 0.0, 10.0);
            }
        });

        egui::CollapsingHeader::new(egui::RichText::new("Espray").size(11.5)).id_salt("bp_spray").default_open(false).show(ui, |ui| {
            let sp = &mut s.spray;
            ui.checkbox(&mut sp.enabled, egui::RichText::new("Usar espray").size(11.0).color(pal::TEXT_DIM()));
            if sp.enabled {
                px_slider(ui, "Tamaño de partícula", &mut sp.particle_size, 0.8, 60.0);
                pct_slider(ui, "Densidad", &mut sp.density, 0.001, 0.5);
                pct_slider(ui, "Sesgo (borde ↔ centro)", &mut sp.bias, -1.0, 1.0);
                pct_slider(ui, "Variación de tamaño", &mut sp.size_random, 0.0, 1.0);
                effector_ui(ui, "fx_spray", "Densidad de espray (efecto)", &mut s.spray_density_fx);
            }
        });

        egui::CollapsingHeader::new(egui::RichText::new("Pincel doble").size(11.5)).id_salt("bp_dual").default_open(false).show(ui, |ui| {
            let d = &mut s.dual;
            ui.checkbox(&mut d.enabled, egui::RichText::new("Usar pincel doble").size(11.0).color(pal::TEXT_DIM()));
            if d.enabled {
                value_row(ui, "Punta", |ui| {
                    egui::ComboBox::from_id_salt("dual_tip").selected_text(d.tip.name()).show_ui(ui, |ui| {
                        for t in ProcTip::ALL {
                            ui.selectable_value(&mut d.tip, t, t.name());
                        }
                    });
                });
                px_slider(ui, "Tamaño", &mut d.size, 2.0, 200.0);
                pct_slider(ui, "Densidad", &mut d.flow, 0.0, 1.0);
                ui.checkbox(&mut d.subtract, egui::RichText::new("Sustraer").size(11.0).color(pal::TEXT_DIM()));
            }
        });
        let _ = (Color32::WHITE, Rect::NOTHING);
    }
}
