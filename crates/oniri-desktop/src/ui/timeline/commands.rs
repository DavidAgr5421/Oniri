//! Órdenes sobre frames (teclado, menú Animación y menú contextual) y teclas fijas de la línea
//! de tiempo (Esc y Ctrl+C / X / V con el puntero encima).
//!
//! F5 / Mayús+F5 / F6 / F7 actúan en el cabezal sobre la capa activa; si hay un rango elegido a
//! mano (recuadro, Mayús o Ctrl), actúan sobre todo el rango.
use super::select::Gesture;
use super::TimelineUi;
use crate::clipboard::cels;
use crate::document::{FrameClip, FrameSel, PasteFrameOptions};
use crate::ui::prelude::*;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum FrameCmd {
    Insert,
    Remove,
    Key,
    Blank,
    Unique,
    Clear,
    Copy,
    Cut,
    Paste,
    PasteInsert,
    PasteUnique,
}

impl TimelineUi {
    /// Da por buena la selección con el cabezal y la capa activa actuales.
    pub(super) fn remember(&mut self, doc: &Document) {
        self.sel_at = (doc.frame, doc.active_layer().map(|l| l.id));
    }

    /// Descarta de la selección lo que ya no vale: las capas desaparecidas; todo, si cambió la
    /// capa activa; y la selección de un clic, también si se movió el cabezal.
    pub(super) fn revalidate(&mut self, doc: &Document) {
        let tracks = doc.anim_tracks();
        self.sel.retain_layers(|id| tracks.iter().any(|&i| doc.layers[i].id == id));
        self.revalidate_keys(doc);
        let (frame, layer) = self.sel_at;
        // En pleno gesto el cabezal puede moverse solo (reproducción).
        let moved = !self.sel_range && frame != doc.frame && matches!(self.gesture, Gesture::Idle);
        if self.sel.is_empty() {
            self.sel_range = false;
        } else if moved || layer != doc.active_layer().map(|l| l.id) {
            self.clear_selection();
        }
        self.remember(doc);
    }
}

impl OniriApp {
    /// Antes de atender órdenes: con la línea de tiempo oculta no queda selección.
    pub(crate) fn timeline_sync(&mut self, ctx: &egui::Context) {
        let pass = ctx.cumulative_pass_nr();
        let tl = &mut self.ui.timeline;
        if tl.seen_pass.is_some_and(|p| pass.saturating_sub(p) <= 1) {
            tl.revalidate(&self.doc);
        } else {
            tl.clear_selection();
        }
    }

    /// Intervalos sobre los que actúan F5 / Mayús+F5 / F6 / F7.
    fn key_targets(&self) -> Result<FrameSel, &'static str> {
        let tl = &self.ui.timeline;
        if tl.sel_range && !tl.sel.is_empty() {
            return Ok(tl.sel.clone());
        }
        let l = self.doc.active_layer().filter(|l| l.animated).ok_or("La capa activa no es una capa de animación")?;
        Ok(FrameSel::single(l.id, self.doc.frame, self.doc.frame + 1))
    }

    /// La selección o, sin ella, el tramo del cabezal en la capa activa.
    fn selection_or_span(&self) -> FrameSel {
        if !self.ui.timeline.sel.is_empty() {
            return self.ui.timeline.sel.clone();
        }
        let span = self.doc.active_layer().and_then(|l| l.span_at(self.doc.frame).map(|s| FrameSel::single(l.id, s.start, s.end)));
        span.unwrap_or_default()
    }

    /// Sin rango a mano, la selección vuelve a ser el tramo del cabezal.
    fn reselect_playhead(&mut self) {
        if self.ui.timeline.sel_range || self.ui.timeline.sel.is_empty() {
            return;
        }
        match self.doc.active_layer().and_then(|l| l.span_at(self.doc.frame).map(|s| (l.id, s.start, s.end))) {
            Some((l, a, b)) => self.ui.timeline.select_only(l, a, b),
            None => self.ui.timeline.clear_selection(),
        }
    }

    fn publish_frame_clip(&mut self, clip: FrameClip) -> Option<String> {
        let clip_id = clip.clip_id;
        let disk_err = self
            .ui
            .shared_clip
            .disk_path
            .as_deref()
            .and_then(|path| cels::write_clip_file(path, &clip).err());
        if let Some(err) = &disk_err {
            self.ui.bug_report.telemetry.record("clipboard", format!("error guardando portapapeles de cels: {err}"));
        }
        self.ui.shared_clip.last_disk_id = Some(clip_id);
        self.ui.shared_clip.frames = Some(Arc::new(clip.clone()));
        self.doc.set_frame_clipboard(clip);
        let mark = (self.ui.timeline.probe)();
        self.ui.timeline.frame_mark = mark;
        self.ui.shared_clip.frames_mark = mark;
        disk_err
    }

    fn refresh_external_frame_clip(&mut self) {
        let Some(path) = self.ui.shared_clip.disk_path.clone() else { return };
        let Some(disk_id) = cels::peek_clip_id(&path) else { return };
        if self.ui.shared_clip.last_disk_id == Some(disk_id)
            || self.ui.shared_clip.frames.as_ref().is_some_and(|c| c.clip_id == disk_id)
        {
            return;
        }
        match cels::read_clip_file(&path) {
            Ok(Some(clip)) => {
                self.ui.shared_clip.last_disk_id = Some(clip.clip_id);
                self.ui.shared_clip.frames = Some(Arc::new(clip));
                let mark = (self.ui.timeline.probe)();
                self.ui.timeline.frame_mark = mark;
                self.ui.shared_clip.frames_mark = mark;
            }
            Ok(None) => {}
            Err(e) => {
                self.ui.bug_report.telemetry.record("clipboard", format!("error leyendo portapapeles de cels: {e}"));
                if self.ui.shared_clip.frames.is_none() {
                    self.status_msg = format!("Error leyendo portapapeles de cels: {e}");
                }
            }
        }
    }

    pub(crate) fn has_any_frame_clipboard(&self) -> bool {
        self.doc.has_frame_clipboard()
            || self.ui.shared_clip.frames.is_some()
            || self.ui.shared_clip.disk_path.as_deref().and_then(cels::peek_clip_id).is_some()
    }

    fn active_frame_clip(&mut self) -> Option<Arc<FrameClip>> {
        self.refresh_external_frame_clip();
        self.ui
            .shared_clip
            .frames
            .clone()
            .or_else(|| self.doc.frame_clipboard().cloned().map(Arc::new))
    }

    pub(crate) fn frame_command(&mut self, cmd: FrameCmd) {
        use FrameCmd as C;
        if self.ui.timeline.gesture.dragging() {
            return;
        }
        self.ui.timeline.revalidate(&self.doc);
        let r: Result<&str, &str> = match cmd {
            C::Insert | C::Remove | C::Key | C::Blank => self.key_targets().and_then(|t| {
                let (changed, ok) = match cmd {
                    C::Insert => (self.doc.anim_insert_frames(&t)?, "Frames insertados"),
                    C::Remove => (self.doc.anim_remove_frames(&t)?, "Frames quitados"),
                    C::Key => (self.doc.anim_key_frames(&t, false)?, "Cel nuevo como copia"),
                    _ => (self.doc.anim_key_frames(&t, true)?, "Cel nuevo vacío"),
                };
                if !changed {
                    return Ok(match cmd {
                        C::Insert | C::Remove => "No hay frames posteriores que desplazar",
                        _ => "Ya hay un cel que empieza ahí",
                    });
                }
                if cmd == C::Remove && self.ui.timeline.sel_range {
                    self.ui.timeline.clear_selection();
                }
                self.reselect_playhead();
                Ok(ok)
            }),
            C::Unique => {
                let s = self.selection_or_span();
                self.doc.anim_make_unique(&s).map(|c| if c { "Dibujo duplicado" } else { "Esos dibujos ya son independientes" })
            }
            C::Clear => {
                let s = self.selection_or_span();
                self.doc.anim_clear_frames(&s).map(|c| if c { "Frames vaciados" } else { "Esos frames ya están vacíos" })
            }
            C::Copy => {
                let s = self.selection_or_span();
                match self.doc.build_frame_clip(&s) {
                    Ok(clip) => {
                        if self.publish_frame_clip(clip).is_some() {
                            Ok("Grupo de cels copiado (no se pudo sincronizar con otras ventanas)")
                        } else {
                            Ok("Grupo de cels copiado")
                        }
                    }
                    Err(e) => Err(e),
                }
            }
            C::Cut => {
                let s = self.selection_or_span();
                let r = self.doc.anim_cut_frames(&s);
                let mut disk_warn = false;
                if r.is_ok() {
                    if let Some(clip) = self.doc.frame_clipboard().cloned() {
                        disk_warn = self.publish_frame_clip(clip).is_some();
                    }
                    self.ui.timeline.clear_selection();
                }
                r.map(|_| {
                    if disk_warn {
                        "Grupo de cels cortado (no se pudo sincronizar con otras ventanas)"
                    } else {
                        "Grupo de cels cortado"
                    }
                })
            }
            C::Paste | C::PasteInsert | C::PasteUnique => {
                let at = self.doc.frame;
                let opts = PasteFrameOptions {
                    create_missing_tracks: true,
                    insert: cmd == C::PasteInsert,
                    force_unique: cmd == C::PasteUnique,
                };
                match self.active_frame_clip() {
                    Some(clip) => self.doc.anim_paste_clip(&clip, at, opts).map(|sel| match sel {
                        Some(sel) => {
                            self.ui.timeline.sel = sel;
                            self.ui.timeline.sel_range = false;
                            match cmd {
                                C::PasteInsert => "Grupo de cels insertado",
                                C::PasteUnique => "Grupo de cels pegado (copias independientes)",
                                _ => "Grupo de cels pegado",
                            }
                        }
                        None => "No había nada que cambiar",
                    }),
                    None => Err("El portapapeles de grupo de cels está vacío"),
                }
            }
        };
        self.ui.timeline.remember(&self.doc);
        self.status_msg = match r {
            Ok(m) | Err(m) => m.into(),
        };
    }

    /// Ctrl+C / X / V con el puntero sobre la línea de tiempo actúan sobre frames. `true`: la
    /// petición queda atendida (si no, sigue siendo del lienzo).
    pub(crate) fn timeline_clipboard(&mut self, ctx: &egui::Context, copy: bool, cut: bool, paste: bool) -> bool {
        let over = self.ui.timeline.hover_pass.is_some_and(|p| ctx.cumulative_pass_nr().saturating_sub(p) <= 1);
        if !over {
            return false;
        }
        let cmd = if (copy || cut) && !self.ui.timeline.sel.is_empty() {
            if copy { FrameCmd::Copy } else { FrameCmd::Cut }
        } else if paste && self.frames_are_pastable() {
            FrameCmd::Paste
        } else {
            return false;
        };
        self.frame_command(cmd);
        true
    }

    /// Ctrl+V es para los frames copiados si no se ha copiado nada después en el portapapeles
    /// del sistema (salvo que haya un grupo más reciente en disco). Funciona incluso si la capa
    /// activa no es animada porque `FrameCmd::Paste` crea las pistas faltantes.
    fn frames_are_pastable(&self) -> bool {
        let external_newer = self
            .ui
            .shared_clip
            .disk_path
            .as_deref()
            .and_then(cels::peek_clip_id)
            .is_some_and(|id| self.ui.shared_clip.last_disk_id != Some(id));
        let mark = self.ui.shared_clip.frames_mark.or(self.ui.timeline.frame_mark);
        let os_newer = !external_newer && matches!((mark, (self.ui.timeline.probe)()), (Some(then), Some(now)) if then != now);
        self.has_any_frame_clipboard() && !os_newer
    }

    /// Esc en pleno arrastre lo cancela (va antes que las teclas de las herramientas).
    pub(crate) fn timeline_cancel_drag(&mut self, ctx: &egui::Context) {
        let keys = self.ui.timeline.kgesture.dragging() && !matches!(self.ui.timeline.kgesture, super::keys::KeyGesture::Scrub);
        if keys && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.ui.timeline.kgesture = super::keys::KeyGesture::Ignore;
            return;
        }
        if self.ui.timeline.gesture.dragging() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            // Un recuadro a medias no deja selección.
            if matches!(self.ui.timeline.gesture, Gesture::Box { .. }) {
                self.ui.timeline.clear_selection();
            }
            self.ui.timeline.gesture = Gesture::Ignore;
        }
    }

    /// Esc sin nada más que cancelar deselecciona los frames.
    pub(crate) fn timeline_escape(&mut self, ctx: &egui::Context) {
        if (!self.ui.timeline.sel.is_empty() || !self.ui.timeline.ksel.is_empty()) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.ui.timeline.clear_selection();
            self.ui.timeline.clear_keys();
        }
    }
}
