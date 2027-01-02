//! Menú contextual de la rejilla (acciones sobre cels) y preferencias del cel automático.
use crate::document::{AnimPrefs, AutoCel, CelLength, HeldFrame, OnionColor, OnionSkin, MAX_ONION};
use super::{FrameCmd, TimelineUi};
use crate::shortcuts::Action;
use crate::ui::prelude::*;
use std::path::PathBuf;

enum Act {
    New,
    Clear,
    Copy,
    Paste,
    Dup,
    Assign(u32),
    Dur(i32),
    DurDelta(i32),
    Delete(u32),
    /// Mesa de luz: añadir un cel / registrar el papel cebolla (no cambian la pista activa).
    AddLight(u32),
    RegisterOnion,
    /// Interpolación vectorial del tramo actual y horneado a cel real.
    VecTween(Option<crate::document::Ease>),
    VecBake,
    PasteImage,
    PasteImageNewCel,
    ImportImage,
}

impl OniriApp {
    /// Restaura las preferencias de animación (cel automático y papel cebolla); los cambios se
    /// guardarán en `path`. El interruptor del papel cebolla (`enabled`) no se persiste.
    pub(crate) fn load_anim_prefs(&mut self, path: PathBuf) {
        let p = AnimPrefs::load_from(&path);
        self.doc.auto_cel = p.auto_cel;
        let enabled = self.doc.onion.enabled;
        self.doc.onion = OnionSkin { enabled, ..p.onion };
        self.ui.anim_prefs = Some(path);
    }

    pub(super) fn save_anim_prefs(&mut self) {
        let prefs = AnimPrefs { auto_cel: self.doc.auto_cel, onion: self.doc.onion };
        if let Some(Err(e)) = self.ui.anim_prefs.as_ref().map(|p| prefs.save_to(p)) {
            self.status_msg = format!("No se pudieron guardar los ajustes de animación: {e}");
        }
    }

    pub(crate) fn set_auto_cel(&mut self, prefs: AutoCel) {
        if prefs == self.doc.auto_cel {
            return;
        }
        self.doc.auto_cel = prefs;
        self.save_anim_prefs();
    }

    /// Cambia los ajustes del papel cebolla (acotados) y repinta; se guardan al soltar el ratón.
    pub(crate) fn set_onion(&mut self, onion: OnionSkin) {
        let onion = onion.sanitized();
        if onion == self.doc.onion {
            return;
        }
        self.doc.onion = onion;
        self.doc.mark_all_dirty();
        self.ui.onion_unsaved = true;
    }

    /// Ventana de ajustes del papel cebolla (botón de la cabecera y clic derecho).
    pub(super) fn onion_options(&mut self, ui: &mut egui::Ui) {
        let mut o = self.doc.onion;
        ui.set_min_width(250.0);
        ui.label(egui::RichText::new("Dibujos mostrados").color(pal::TEXT_DIM()));
        ui.horizontal(|ui| {
            ui.label("Anteriores");
            ui.add(egui::DragValue::new(&mut o.prev_count).range(0..=MAX_ONION));
            ui.add_space(8.0);
            ui.label("Siguientes");
            ui.add(egui::DragValue::new(&mut o.next_count).range(0..=MAX_ONION));
        });
        ui.separator();
        ui.label(egui::RichText::new("Color").color(pal::TEXT_DIM()));
        ui.radio_value(&mut o.color_mode, OnionColor::Color, "Color (silueta del tinte)");
        ui.radio_value(&mut o.color_mode, OnionColor::HalfColor, "Medio color (tinte y original)");
        ui.radio_value(&mut o.color_mode, OnionColor::Mono, "Monocromo (tinte con luminancia)");
        ui.horizontal(|ui| {
            ui.label("Anterior");
            ui.color_edit_button_srgb(&mut o.prev_tint);
            ui.add_space(8.0);
            ui.label("Siguiente");
            ui.color_edit_button_srgb(&mut o.next_tint);
        });
        ui.separator();
        ui.label(egui::RichText::new("Opacidad").color(pal::TEXT_DIM()));
        ui.add(egui::Slider::new(&mut o.start_opacity, 0.0..=1.0).text("Inicial").custom_formatter(|v, _| format!("{:.0} %", v * 100.0)));
        ui.add(egui::Slider::new(&mut o.step, 0.0..=1.0).text("Caída por dibujo").custom_formatter(|v, _| format!("x{v:.2}")))
            .on_hover_text("Cada dibujo más lejano se ve con esta fracción de la opacidad del anterior");
        ui.separator();
        ui.checkbox(&mut o.hide_locked, "Ocultar en pistas bloqueadas");
        ui.label(egui::RichText::new("Pistas: botón de cebolla en su cabecera (Alt+clic = solo esa)").size(10.0).color(pal::TEXT_DIM()));
        if ui.button("Restablecer").clicked() {
            o = OnionSkin { enabled: o.enabled, ..OnionSkin::default() };
        }
        self.set_onion(o);
        // Mientras se arrastra un deslizador solo se aplica; a disco va al soltar.
        if self.ui.onion_unsaved && !ui.input(|i| i.pointer.any_down()) {
            self.ui.onion_unsaved = false;
            self.save_anim_prefs();
        }
    }

    /// Opciones del cel automático (cabecera y menú contextual de la línea de tiempo).
    pub(super) fn auto_cel_options(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(240.0);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let mut p = self.doc.auto_cel;
        ui.label(egui::RichText::new("Al dibujar en un frame retenido").color(pal::TEXT_DIM()));
        ui.radio_value(&mut p.held, HeldFrame::EditCel, "Editar el cel retenido");
        ui.radio_value(&mut p.held, HeldFrame::NewBlank, "Cel nuevo vacío en este frame");
        ui.radio_value(&mut p.held, HeldFrame::NewCopy, "Copia del cel retenido en este frame");
        ui.separator();
        ui.label(egui::RichText::new("Duración del cel automático").color(pal::TEXT_DIM()));
        ui.radio_value(&mut p.length, CelLength::UntilNext, "Hasta el siguiente cel");
        ui.radio_value(&mut p.length, CelLength::OneFrame, "1 frame");
        self.set_auto_cel(p);
    }

    /// Entradas de frames (menú Animación y menú contextual). Devuelve la elegida.
    pub(crate) fn frame_menu_items(&mut self, ui: &mut egui::Ui) -> Option<FrameCmd> {
        use FrameCmd as C;
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let mut out = None;
        let groups: [&[(FrameCmd, &str, Option<Action>, &str)]; 2] = [
            &[
                (C::Insert, "Insertar frame (extender)", Some(Action::InsertFrame), ""),
                (C::Remove, "Quitar frame", Some(Action::RemoveFrame), ""),
                (C::Key, "Cel nuevo como copia", Some(Action::KeyCel), ""),
                (C::Blank, "Cel nuevo vacío", Some(Action::BlankCel), ""),
                (C::Unique, "Duplicar dibujo (copia independiente)", Some(Action::UniqueCel), ""),
            ],
            &[
                (C::Cut, "Cortar grupo de cels", Some(Action::CutFrames), ""),
                (C::Copy, "Copiar grupo de cels", Some(Action::CopyFrames), ""),
                (C::Paste, "Pegar grupo de cels", Some(Action::PasteFrames), ""),
                (C::PasteInsert, "Pegar grupo de cels (insertar)", Some(Action::PasteFramesInsert), ""),
                (C::PasteUnique, "Pegar cels (copias independientes)", None, ""),
                (C::Clear, "Vaciar frames", None, ""),
            ],
        ];
        let has_group = self.has_any_frame_clipboard();
        for (i, group) in groups.iter().enumerate() {
            if i > 0 {
                ui.separator();
            }
            for &(cmd, label, action, fixed) in group.iter() {
                let sc = action.map_or_else(|| fixed.to_string(), |a| self.sc(a));
                let mut b = egui::Button::new(label);
                if !sc.is_empty() {
                    b = b.shortcut_text(egui::RichText::new(sc).color(pal::TEXT_DIM()));
                }
                let is_paste = matches!(cmd, C::Paste | C::PasteInsert | C::PasteUnique);
                if ui.add_enabled(!is_paste || has_group, b).clicked() {
                    out = Some(cmd);
                }
            }
        }
        out
    }

    /// Menú contextual al hacer clic derecho en una zona vacía de la rejilla (p. ej. sin pistas animadas).
    pub(super) fn empty_timeline_menu(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi, frame: i32) {
        if self.doc.is_stroking() {
            ui.close_menu();
            return;
        }
        ui.set_min_width(290.0);
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let has_group = self.has_any_frame_clipboard();
        let mut chosen = None;
        for (cmd, label, action) in [
            (FrameCmd::Paste, "Pegar grupo de cels", Some(Action::PasteFrames)),
            (FrameCmd::PasteInsert, "Pegar grupo de cels (insertar)", Some(Action::PasteFramesInsert)),
            (FrameCmd::PasteUnique, "Pegar cels (copias independientes)", None),
        ] {
            let sc = action.map_or_else(String::new, |a| self.sc(a));
            let mut b = egui::Button::new(label);
            if !sc.is_empty() {
                b = b.shortcut_text(egui::RichText::new(sc).color(pal::TEXT_DIM()));
            }
            if ui.add_enabled(has_group, b).clicked() {
                chosen = Some(cmd);
            }
        }
        ui.separator();
        let new_track = ui.button("Nueva capa de animación").clicked();
        if let Some(cmd) = chosen {
            ui.close_menu();
            std::mem::swap(tl, &mut self.ui.timeline);
            self.set_frame(frame);
            self.frame_command(cmd);
            std::mem::swap(tl, &mut self.ui.timeline);
        } else if new_track {
            ui.close_menu();
            self.doc.add_layer(true);
        }
    }

    pub(super) fn timeline_menu(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi, idx: usize, frame: i32) {
        if self.doc.is_stroking() {
            ui.close_menu();
            return;
        }
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        let Some(layer) = self.doc.layers.get(idx) else { return };
        let playback_end = self.frame_range().end;
        let span = layer.span_at(frame);
        // Fin del bloque tal como se ve (un tramo abierto llega al menos hasta el frame pulsado).
        let end = span.map(|s| super::block_end(s, playback_end.max(frame)));
        let cels = layer.cel_list();
        let is_vec = layer.vector;
        let is_vec_anim = layer.vector && layer.animated;
        let has_vec_tween = layer.vector_tween_at(frame).is_some();
        let cur_tween_ease = span.and_then(|s| layer.vector_tween.get(&s.start).copied());
        let has_clip = self.doc.has_cel_clipboard() || self.ui.shared_clip.single_cel.is_some();
        let mut cmd: Option<FrameCmd> = None;
        let mut act: Option<Act> = None;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            ui.allocate_ui_with_layout(
                egui::vec2(280.0, 0.0),
                egui::Layout::top_down_justified(egui::Align::LEFT),
                |ui| {
                    ui.set_width(280.0);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.label(egui::RichText::new("Frames y grupo de cels").size(10.5).color(pal::TEXT_DIM()));
                    ui.add_space(2.0);
                    // Las órdenes de frames trabajan sobre el estado del panel, que aquí está en `tl`.
                    std::mem::swap(tl, &mut self.ui.timeline);
                    cmd = self.frame_menu_items(ui);
                    std::mem::swap(tl, &mut self.ui.timeline);
                },
            );
            ui.separator();
            ui.allocate_ui_with_layout(
                egui::vec2(240.0, 0.0),
                egui::Layout::top_down_justified(egui::Align::LEFT),
                |ui| {
                    ui.set_width(240.0);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    ui.label(egui::RichText::new("Cel y pista").size(10.5).color(pal::TEXT_DIM()));
                    ui.add_space(2.0);
                    if ui.button("Nuevo cel de animación").clicked() {
                        act = Some(Act::New);
                    }
                    ui.menu_button("Cel automático", |ui| self.auto_cel_options(ui));
                    if ui.add_enabled(span.is_some(), egui::Button::new("Quitar cel")).clicked() {
                        act = Some(Act::Clear);
                    }
                    if ui.add_enabled(span.is_some(), egui::Button::new("Copiar cel")).clicked() {
                        act = Some(Act::Copy);
                    }
                    if ui.add_enabled(has_clip, egui::Button::new("Pegar cel")).clicked() {
                        act = Some(Act::Paste);
                    }
                    if ui.add_enabled(span.is_some(), egui::Button::new("Duplicar cel")).clicked() {
                        act = Some(Act::Dup);
                    }
                    if !is_vec {
                        ui.separator();
                        if ui.button("Pegar imagen en este cel").clicked() {
                            act = Some(Act::PasteImage);
                        }
                        if ui.button("Pegar imagen en cel nuevo").clicked() {
                            act = Some(Act::PasteImageNewCel);
                        }
                        if ui.button("Importar imagen en este cel…").clicked() {
                            act = Some(Act::ImportImage);
                        }
                    }
                    ui.separator();
                    ui.add_enabled_ui(!cels.is_empty(), |ui| {
                        ui.menu_button("Asignar cel", |ui| {
                            for (id, name, _) in &cels {
                                if ui.button(name).clicked() {
                                    act = Some(Act::Assign(*id));
                                }
                            }
                        });
                    });
                    ui.add_enabled_ui(span.is_some(), |ui| {
                        ui.menu_button("Duración", |ui| {
                            if ui.button("+1 frame").clicked() {
                                act = Some(Act::DurDelta(1));
                            }
                            if ui.button("−1 frame").clicked() {
                                act = Some(Act::DurDelta(-1));
                            }
                            for n in [2, 3, 4, 6, 8] {
                                if ui.button(format!("{} frames", n)).clicked() {
                                    act = Some(Act::Dur(n));
                                }
                            }
                        });
                    });
                    if is_vec_anim {
                        ui.separator();
                        ui.add_enabled_ui(span.is_some(), |ui| {
                            ui.menu_button("Interpolación vectorial", |ui| {
                                if ui.selectable_label(cur_tween_ease.is_none(), "Desactivada").clicked() {
                                    act = Some(Act::VecTween(None));
                                }
                                ui.separator();
                                for e in crate::document::Ease::PRESETS {
                                    if ui.selectable_label(cur_tween_ease == Some(e), e.name()).clicked() {
                                        act = Some(Act::VecTween(Some(e)));
                                    }
                                }
                            });
                        });
                        if ui.add_enabled(has_vec_tween, egui::Button::new("Hornear intermedio a cel")).clicked() {
                            act = Some(Act::VecBake);
                        }
                    }
                    ui.separator();
                    if ui.add_enabled(span.is_some(), egui::Button::new("Añadir a la mesa de luz")).clicked() {
                        act = span.map(|s| Act::AddLight(s.cel));
                    }
                    if ui.button("Registrar papel cebolla en la mesa de luz").clicked() {
                        act = Some(Act::RegisterOnion);
                    }
                    ui.separator();
                    let del = span.map(|s| s.cel);
                    if ui
                        .add_enabled(del.is_some(), egui::Button::new(egui::RichText::new("Eliminar cel de la carpeta").color(pal::DANGER())))
                        .clicked()
                    {
                        if let Some(c) = del {
                            act = Some(Act::Delete(c));
                        }
                    }
                },
            );
        });

        if let Some(cmd) = cmd {
            ui.close_menu();
            std::mem::swap(tl, &mut self.ui.timeline);
            self.doc.active = idx;
            self.set_frame(frame);
            self.frame_command(cmd);
            std::mem::swap(tl, &mut self.ui.timeline);
            return;
        }

        let Some(act) = act else { return };
        ui.close_menu();
        match act {
            Act::AddLight(c) => return self.add_cel_to_light_table(idx, c),
            Act::RegisterOnion => return self.register_onion_in_light_table(idx),
            Act::PasteImage => {
                self.doc.active = idx;
                self.doc.edit_mask = false;
                self.set_frame(frame);
                self.edit_paste_into_cel();
                return;
            }
            Act::PasteImageNewCel => {
                self.doc.active = idx;
                self.doc.edit_mask = false;
                self.set_frame(frame);
                self.edit_paste_new_cel();
                return;
            }
            Act::ImportImage => {
                self.doc.active = idx;
                self.doc.edit_mask = false;
                self.set_frame(frame);
                self.import_image_into_cel(false);
                return;
            }
            _ => {}
        }
        self.doc.active = idx;
        let res = match act {
            Act::New => self.doc.anim_new_cel(frame),
            Act::Clear => self.doc.anim_clear_span(frame),
            Act::Copy => {
                let r = self.doc.anim_copy(frame);
                if r.is_ok() {
                    self.ui.shared_clip.single_cel = self.doc.cel_clipboard().cloned();
                }
                r
            }
            Act::Paste => {
                if let Some(surf) = self.ui.shared_clip.single_cel.clone() {
                    self.doc.anim_paste_surface(&surf, frame)
                } else {
                    self.doc.anim_paste(frame)
                }
            }
            Act::Dup => match span {
                Some(_) => self.doc.anim_copy(frame).and_then(|_| {
                    self.ui.shared_clip.single_cel = self.doc.cel_clipboard().cloned();
                    self.doc.anim_paste(end.unwrap_or(frame))
                }),
                None => Ok(()),
            },
            Act::Assign(id) => self.doc.anim_expose(frame, id),
            Act::Dur(n) => span.map_or(Ok(()), |s| self.doc.anim_set_duration(s.start, n)),
            Act::DurDelta(d) => span.zip(end).map_or(Ok(()), |(s, e)| {
                self.doc.anim_set_duration(s.start, e.saturating_sub(s.start).saturating_add(d).max(1))
            }),
            Act::Delete(c) => self.doc.anim_delete_cel(c),
            Act::VecTween(ease) => span.map_or(Ok(()), |s| self.doc.set_vector_tween(idx, s.start, ease)),
            Act::VecBake => self.doc.bake_vector_inbetween(idx, frame).map(|_| ()),
            Act::AddLight(_) | Act::RegisterOnion | Act::PasteImage | Act::PasteImageNewCel | Act::ImportImage => Ok(()),
        };
        if let Err(m) = res {
            self.status_msg = m.to_string();
        }
    }
}
