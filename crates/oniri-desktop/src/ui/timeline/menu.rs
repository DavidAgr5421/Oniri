//! Menú contextual de la rejilla (acciones sobre cels) y preferencias del cel automático.
use crate::document::{AutoCel, CelLength, HeldFrame};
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
}

impl OniriApp {
    /// Restaura las preferencias del cel automático; los cambios se guardarán en `path`.
    pub(crate) fn load_anim_prefs(&mut self, path: PathBuf) {
        self.doc.auto_cel = AutoCel::load_from(&path);
        self.ui.anim_prefs = Some(path);
    }

    pub(crate) fn set_auto_cel(&mut self, prefs: AutoCel) {
        if prefs == self.doc.auto_cel {
            return;
        }
        self.doc.auto_cel = prefs;
        if let Some(Err(e)) = self.ui.anim_prefs.as_ref().map(|p| prefs.save_to(p)) {
            self.status_msg = format!("No se pudieron guardar los ajustes de animación: {e}");
        }
    }

    /// Opciones del cel automático (cabecera y menú contextual de la línea de tiempo).
    pub(super) fn auto_cel_options(&mut self, ui: &mut egui::Ui) {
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
                (C::Cut, "Cortar frames", None, "Ctrl+X"),
                (C::Copy, "Copiar frames", None, "Ctrl+C"),
                (C::Paste, "Pegar frames", None, "Ctrl+V"),
                (C::Clear, "Vaciar frames", None, ""),
            ],
        ];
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
                if ui.add_enabled(cmd != C::Paste || self.doc.has_frame_clipboard(), b).clicked() {
                    out = Some(cmd);
                }
            }
        }
        out
    }

    pub(super) fn timeline_menu(&mut self, ui: &mut egui::Ui, tl: &mut TimelineUi, idx: usize, frame: i32) {
        if self.doc.is_stroking() {
            ui.close_menu();
            return;
        }
        let Some(layer) = self.doc.layers.get(idx) else { return };
        let playback_end = self.frame_range().end;
        let span = layer.span_at(frame);
        // Fin del bloque tal como se ve (un tramo abierto llega al menos hasta el frame pulsado).
        let end = span.map(|s| super::block_end(s, playback_end.max(frame)));
        let cels = layer.cel_list();
        let has_clip = self.doc.has_cel_clipboard();
        let mut act: Option<Act> = None;
        // Las órdenes de frames trabajan sobre el estado del panel, que aquí está en `tl`.
        std::mem::swap(tl, &mut self.ui.timeline);
        let cmd = self.frame_menu_items(ui);
        if let Some(cmd) = cmd {
            ui.close_menu();
            self.doc.active = idx;
            self.set_frame(frame);
            self.frame_command(cmd);
        }
        std::mem::swap(tl, &mut self.ui.timeline);
        if cmd.is_some() {
            return;
        }
        ui.separator();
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
        ui.separator();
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

        let Some(act) = act else { return };
        ui.close_menu();
        self.doc.active = idx;
        let res = match act {
            Act::New => self.doc.anim_new_cel(frame),
            Act::Clear => self.doc.anim_clear_span(frame),
            Act::Copy => self.doc.anim_copy(frame),
            Act::Paste => self.doc.anim_paste(frame),
            Act::Dup => match span {
                Some(_) => self.doc.anim_copy(frame).and_then(|_| self.doc.anim_paste(end.unwrap_or(frame))),
                None => Ok(()),
            },
            Act::Assign(id) => self.doc.anim_expose(frame, id),
            Act::Dur(n) => span.map_or(Ok(()), |s| self.doc.anim_set_duration(s.start, n)),
            Act::DurDelta(d) => span.zip(end).map_or(Ok(()), |(s, e)| {
                self.doc.anim_set_duration(s.start, e.saturating_sub(s.start).saturating_add(d).max(1))
            }),
            Act::Delete(c) => self.doc.anim_delete_cel(c),
        };
        if let Err(m) = res {
            self.status_msg = m.to_string();
        }
    }
}
