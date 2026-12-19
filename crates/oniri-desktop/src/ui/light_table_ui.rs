//! Panel «Mesa de luz»: referencias que se ven bajo el dibujo de la pista de animación activa.
//! La tabla general sirve a todos sus cels; la del cel, solo mientras se edita ese. El modelo y el
//! dibujo están en `document/light_table.rs`; aquí solo se editan las entradas.

use super::prelude::*;
use super::widgets;
use crate::document::{LtEntry, LtSource, OnionColor, LT_DEFAULT_TINT, MAX_LT_ENTRIES};
use egui::{vec2, Align, Layout, Rect, Sense};

#[derive(Default)]
pub(crate) struct LightUi {
    /// Destino de lo que se añade: `true` = tabla general, `false` = la del cel actual.
    pub add_general: bool,
    /// Entrada desplegada: (tabla general, posición).
    open: Option<(bool, usize)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    Delete,
    Up,
    Down,
}

/// Resultado de dibujar las filas: si algo cambió y si ese cambio ya es definitivo (un valor que
/// se está arrastrando se aplica pero no entra en el historial hasta soltarlo).
struct Edit {
    changed: bool,
    commit: bool,
    act: Option<(bool, usize, Act)>,
}

impl Edit {
    fn track(&mut self, r: &egui::Response) {
        if r.changed() {
            self.changed = true;
            if r.dragged() {
                self.commit = false;
            }
        }
    }
}

/// Botón cuadrado con un icono pintado (la fuente no tiene glifos para ellos).
fn icon_btn(ui: &mut egui::Ui, icon: Icon, tip: &str, on: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let fg = if on { pal::TEXT() } else { pal::TEXT_DIM().gamma_multiply(0.7) };
        if r.hovered() {
            ui.painter().rect_filled(rect, 4.0, pal::BG_HOVER());
        }
        theme::paint_icon(ui.painter(), Rect::from_center_size(rect.center(), vec2(14.0, 14.0)), icon, fg);
    }
    r.on_hover_text(tip).clicked()
}

/// Nombre del origen y si falta.
fn describe(doc: &Document, s: &LtSource) -> (String, bool) {
    match s {
        LtSource::Cel { layer_id, cel_id } => match doc.layers.iter().find(|l| l.id == *layer_id) {
            Some(l) => match l.cel(*cel_id) {
                Some(c) => (format!("{} › {}", l.name, c.name), false),
                None => (format!("{} › cel {} (falta)", l.name, cel_id), true),
            },
            None => (format!("Pista {layer_id} (falta)"), true),
        },
        LtSource::Image { path } => {
            let name = std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            let missing = !doc.lt_file_exists(path);
            (if missing { format!("{name} (falta)") } else { name }, missing)
        }
    }
}

impl OniriApp {
    pub(super) fn light_table_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(4.0);
            self.light_table_body(ui);
        });
    }

    fn light_table_body(&mut self, ui: &mut egui::Ui) {
        let mut on = self.doc.light_table_enabled;
        widgets::card_frame(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui.checkbox(&mut on, "Mesa de luz visible").on_hover_text(self.tip("Muestra u oculta las referencias", crate::shortcuts::Action::ToggleLightTable)).changed() {
                    self.doc.lt_toggle();
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    let (lbl, col) = if on { ("ACTIVA", pal::ACCENT_LAVENDER()) } else { ("INACTIVA", pal::TEXT_DIM()) };
                    widgets::status_dot_pill(ui, lbl, col, false);
                });
            });
        });
        let Some(li) = self.doc.lt_layer() else {
            widgets::hint(ui, "Elige una pista de animación: cada una tiene su propia mesa de luz.");
            return;
        };
        let (id, cur) = (self.doc.layers[li].id, self.doc.lt_current_cel());
        let cur_name = cur.and_then(|c| self.doc.layers[li].cel(c)).map(|c| c.name.clone());
        let lt_ref = &self.doc.layers[li].lt;
        let (full_general, full_cel) = (lt_ref.list(None).len() >= MAX_LT_ENTRIES, cur.is_some_and(|c| lt_ref.list(Some(c)).len() >= MAX_LT_ENTRIES));

        // ----- Añadir -----------------------------------------------------------------
        widgets::section(ui, "Añadir a");
        if cur.is_none() {
            self.ui.light.add_general = true;
        }
        let sel = if self.ui.light.add_general { 1 } else { 0 };
        if let Some(pick) = widgets::segmented_tabs(ui, &["Este cel", "General"], sel) {
            if pick == 0 && cur.is_some() {
                self.ui.light.add_general = false;
            } else if pick == 1 {
                self.ui.light.add_general = true;
            }
        }
        let general = self.ui.light.add_general;
        // Cada tabla tiene su propio tope.
        let full = if general { full_general } else { full_cel };
        let mut add: Option<LtSource> = None;
        let mut register = false;
        ui.add_enabled_ui(!full, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.menu_button("Cel…", |ui| {
                    ui.set_min_width(160.0);
                    let mut any = false;
                    for l in self.doc.layers.iter().filter(|l| l.animated && !l.folder && !l.cels.is_empty()) {
                        any = true;
                        // Id propio por pista: dos pistas pueden llamarse igual.
                        ui.push_id(l.id, |ui| {
                            ui.menu_button(&l.name, |ui| {
                                egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                    for (cid, name, _) in l.cel_list() {
                                        if ui.button(name).clicked() {
                                            add = Some(LtSource::Cel { layer_id: l.id, cel_id: cid });
                                            ui.close_menu();
                                        }
                                    }
                                });
                            });
                        });
                    }
                    if !any {
                        ui.label("No hay cels");
                    }
                });
                if ui.button("Imagen…").on_hover_text("Archivo PNG, JPG o GIF (solo se guarda la ruta)").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Imágenes", &["png", "jpg", "jpeg", "gif"]).pick_file() {
                        add = Some(LtSource::Image { path: p.to_string_lossy().into_owned() });
                    }
                }
                if ui.button("Registrar papel cebolla").on_hover_text("Añade los dibujos del papel cebolla actual, con su color y opacidad").clicked() {
                    register = true;
                }
            });
        });
        if full {
            widgets::hint(ui, "Esta tabla está llena (máx. 16 entradas).");
        }
        if ui.small_button("Recargar archivos").on_hover_text("Vuelve a mirar en disco las imágenes de referencia").clicked() {
            self.doc.lt_reload_files();
        }

        // ----- Listas -----------------------------------------------------------------
        let mut lt = self.doc.layers[li].lt.clone();
        let mut ed = Edit { changed: false, commit: true, act: None };
        let doc = &self.doc;
        let st = &mut self.ui.light;
        for (is_general, title) in [(true, "General (todos los cels)".to_string()), (false, format!("Este cel{}", cur_name.as_deref().map_or(String::new(), |n| format!(": {n}"))))] {
            if !is_general && cur.is_none() {
                continue;
            }
            widgets::section(ui, &title);
            let cel = if is_general { None } else { cur };
            let n = lt.list(cel).len();
            if n == 0 {
                widgets::hint(ui, "Vacía.");
            }
            for i in 0..n {
                let e = &mut lt.list_mut(cel)[i];
                entry_row(ui, doc, st, (is_general, i), n, e, &mut ed);
            }
        }

        // ----- Aplicar ----------------------------------------------------------------
        if let Some((is_general, i, act)) = ed.act {
            let list = lt.list_mut(if is_general { None } else { cur });
            match act {
                Act::Delete if i < list.len() => {
                    list.remove(i);
                }
                Act::Up if i > 0 && i < list.len() => list.swap(i - 1, i),
                Act::Down if i + 1 < list.len() => list.swap(i, i + 1),
                _ => {}
            }
            self.ui.light.open = None;
            ed.changed = true;
            ed.commit = true;
        }
        if ed.changed {
            self.doc.lt_apply(id, lt, ed.commit);
        }
        if self.doc.lt_gesture_active() && !ui.input(|i| i.pointer.any_down()) {
            self.doc.lt_commit();
        }
        if let Some(src) = add {
            match self.doc.lt_add(li, general, src) {
                Ok(_) => {}
                Err(m) => self.status_msg = m.to_string(),
            }
        }
        if register {
            self.register_onion_in_light_table(li);
        }
    }

    /// «Añadir a la mesa de luz» desde el menú del cel `cel` de la pista `idx`: va a la mesa de la
    /// pista que se está editando (la activa, si es de animación) y no cambia la selección.
    pub(crate) fn add_cel_to_light_table(&mut self, idx: usize, cel: u32) {
        let target = self.doc.lt_layer().unwrap_or(idx);
        let source = LtSource::Cel { layer_id: self.doc.layers[idx].id, cel_id: cel };
        let general = self.ui.light.add_general;
        let res = self.doc.lt_add(target, general, source).or_else(|_| self.doc.lt_add(target, true, LtSource::Cel { layer_id: self.doc.layers[idx].id, cel_id: cel }));
        self.status_msg = match res {
            Ok(_) => "Añadido a la mesa de luz".into(),
            Err(m) => m.to_string(),
        };
    }

    /// «Registrar papel cebolla en la mesa de luz» de la pista que se está editando.
    pub(crate) fn register_onion_in_light_table(&mut self, idx: usize) {
        let target = self.doc.lt_layer().unwrap_or(idx);
        self.status_msg = match self.doc.lt_register_onion(target) {
            Ok(n) => format!("Registradas {n} entradas del papel cebolla en la mesa de luz"),
            Err(m) => m.to_string(),
        };
    }
}

fn entry_row(ui: &mut egui::Ui, doc: &Document, st: &mut LightUi, key: (bool, usize), n: usize, e: &mut LtEntry, ed: &mut Edit) {
    let (name, missing) = describe(doc, &e.source);
    let open = st.open == Some(key);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if icon_btn(ui, if e.visible { Icon::Eye } else { Icon::EyeOff }, "Mostrar / ocultar", e.visible) {
            e.visible = !e.visible;
            ed.changed = true;
            ed.commit = true;
        }
        let color = if missing { pal::DANGER() } else if e.visible { pal::TEXT() } else { pal::TEXT_DIM() };
        let w = (ui.available_width() - 66.0).max(40.0);
        let label = egui::SelectableLabel::new(open, egui::RichText::new(&name).color(color));
        if ui.add_sized([w, 20.0], label).on_hover_text(&name).clicked() {
            st.open = if open { None } else { Some(key) };
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if icon_btn(ui, Icon::Trash, "Quitar de la mesa de luz", true) {
                ed.act = Some((key.0, key.1, Act::Delete));
            }
            if key.1 + 1 < n && icon_btn(ui, Icon::ArrowDown, "Bajar (se ve más arriba)", true) {
                ed.act = Some((key.0, key.1, Act::Down));
            }
            if key.1 > 0 && icon_btn(ui, Icon::ArrowUp, "Subir (se ve más abajo)", true) {
                ed.act = Some((key.0, key.1, Act::Up));
            }
        });
    });
    if !open {
        return;
    }
    egui::Frame::NONE.inner_margin(egui::Margin { left: 22, right: 4, top: 2, bottom: 6 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let mut pct = e.opacity * 100.0;
        let r = ui.add(egui::Slider::new(&mut pct, 0.0..=100.0).text("Opacidad").custom_formatter(|v, _| format!("{v:.0} %")));
        if r.changed() {
            e.opacity = pct / 100.0;
        }
        ed.track(&r);
        ui.horizontal(|ui| {
            for (m, t) in [(OnionColor::Color, "Color"), (OnionColor::HalfColor, "Medio"), (OnionColor::Mono, "Mono")] {
                let r = ui.selectable_value(&mut e.color, m, t);
                ed.track(&r);
            }
            let mut tint = e.tint.unwrap_or(LT_DEFAULT_TINT);
            let r = ui.color_edit_button_srgb(&mut tint).on_hover_text("Tinte");
            if r.changed() {
                e.tint = Some(tint);
            }
            ed.track(&r);
        });
        ui.horizontal(|ui| {
            ui.label("Posición");
            for v in &mut e.offset {
                let r = ui.add(egui::DragValue::new(v).speed(1.0).suffix(" px").range(-20000.0..=20000.0));
                ed.track(&r);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Escala");
            for v in &mut e.scale {
                let mut p = *v * 100.0;
                let r = ui.add(egui::DragValue::new(&mut p).speed(0.5).suffix(" %").range(5.0..=5000.0).max_decimals(1));
                if r.changed() {
                    *v = p / 100.0;
                }
                ed.track(&r);
            }
            if ui.small_button("=").on_hover_text("Igualar Y a X").clicked() {
                e.scale[1] = e.scale[0];
                ed.changed = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label("Giro");
            let r = ui.add(egui::DragValue::new(&mut e.rotation).speed(0.5).suffix("°").range(-360.0..=360.0).max_decimals(1));
            ed.track(&r);
            let r = ui.checkbox(&mut e.flip_x, "Voltear H");
            ed.track(&r);
            let r = ui.checkbox(&mut e.flip_y, "V");
            ed.track(&r);
        });
        if ui.small_button("Restablecer transformación").clicked() {
            e.offset = [0.0; 2];
            e.scale = [1.0; 2];
            e.rotation = 0.0;
            e.flip_x = false;
            e.flip_y = false;
            ed.changed = true;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(a: &mut OniriApp, ctx: &egui::Context) {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 600.0))), ..Default::default() };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| a.light_table_panel(ui));
        });
    }

    #[test]
    fn panel_draws_with_entries_missing_sources_and_no_animated_track() {
        let mut a = OniriApp::new(None, crate::appearance::Appearance::default());
        let ctx = egui::Context::default();
        a.doc.active = 0; // pista de papel: no animada
        frame(&mut a, &ctx);
        a.doc.active = a.doc.layers.iter().position(|l| l.animated).unwrap();
        a.doc.anim_new_cel(1).unwrap();
        let (li, id) = (a.doc.active, a.doc.layers[a.doc.active].id);
        a.add_cel_to_light_table(li, 1);
        a.doc.lt_add(li, true, LtSource::Image { path: "no/existe.png".into() }).unwrap();
        a.doc.lt_add(li, true, LtSource::Cel { layer_id: 4242, cel_id: 1 }).unwrap();
        assert_eq!(a.doc.layers[li].lt.list(Some(1)).len() + a.doc.layers[li].lt.general.len(), 3);
        a.ui.light.open = Some((true, 0));
        frame(&mut a, &ctx);
        a.ui.light.open = Some((false, 0));
        frame(&mut a, &ctx);
        assert_eq!(a.doc.layers[li].id, id);
        a.register_onion_in_light_table(li);
        assert!(!a.status_msg.is_empty());
    }
}
