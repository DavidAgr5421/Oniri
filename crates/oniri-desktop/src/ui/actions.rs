//! Ejecución de los atajos de teclado: `Keymap::poll` convierte las teclas del frame en acciones y
//! `run_action` las ejecuta. Aquí no hay ninguna tecla escrita a mano; las asignaciones viven en
//! `shortcuts.rs` y el usuario las edita en Edición › Atajos de teclado.

use super::prelude::*;
use super::rail::RailTool;
use super::timeline::FrameCmd;
use crate::shortcuts::Action;

impl OniriApp {
    /// Texto del atajo de una acción para menús y ayudas (vacío si no tiene).
    pub(crate) fn sc(&self, a: Action) -> String {
        self.controls.keymap.label(a)
    }

    /// Texto de ayuda con el atajo: `"Deshacer (Ctrl+Z)"`.
    pub(crate) fn tip(&self, text: &str, a: Action) -> String {
        match self.sc(a) {
            s if s.is_empty() => text.to_string(),
            s => format!("{text} ({s})"),
        }
    }

    /// ¿Está pulsada la tecla de mano temporal (Espacio por defecto)?
    pub(crate) fn hand_held(&self, ctx: &egui::Context) -> bool {
        let Some(k) = self.controls.keymap.hold_key(Action::HandHold) else { return false };
        !ctx.wants_keyboard_input() && ctx.input(|i| i.key_down(k))
    }

    /// Consume las teclas del frame y ejecuta las acciones asignadas. `typing`: foco en un campo de texto.
    pub(crate) fn run_keymap(&mut self, ctx: &egui::Context, typing: bool) {
        let mut hits = std::mem::take(&mut self.key_actions);
        hits.clear();
        ctx.input_mut(|i| self.controls.keymap.poll(i, typing, &mut hits));
        for a in hits.drain(..) {
            // Una acción puede abrir un diálogo (Nuevo, Abrir…): el resto de teclas se descarta.
            if self.modal_open() {
                break;
            }
            self.run_key_action(a);
        }
        self.key_actions = hits;
    }

    /// Zoom por pasos centrado en el lienzo (menú Ver y atajos).
    pub(crate) fn zoom_stepped(&mut self, up: bool) {
        let c = self.last_canvas_center;
        self.viewport.zoom_stepped(up, c, c);
    }

    /// Borra todo el contenido del cel, capa o máscara activa y limpia la selección vectorial.
    pub(crate) fn clear_active_cel(&mut self) {
        match self.doc.clear_active() {
            Ok(()) => {
                self.ui.vector.selected_stroke = None;
                self.ui.vector.selected_point = None;
                self.status_msg = if self.doc.editing_mask() {
                    "Máscara borrada"
                } else if self.doc.active_layer().is_some_and(|l| l.animated) {
                    "Cel borrado"
                } else {
                    "Capa borrada"
                }
                .into();
            }
            Err(e) => {
                self.status_msg = e.into();
            }
        }
    }

    /// Deshace el último paso (o cancela la transformación activa).
    pub(crate) fn edit_undo(&mut self) {
        if self.doc.is_transforming() {
            self.tf_cancel();
            self.status_msg = "Transformación cancelada".into();
        } else if self.doc.can_undo() {
            self.doc.undo();
            self.ui.bug_report.telemetry.counters.undos += 1;
            self.ui.bug_report.telemetry.record("edit", "undo");
        }
    }

    /// Rehace el último paso si no hay una transformación abierta.
    pub(crate) fn edit_redo(&mut self) {
        if !self.doc.is_transforming() && self.doc.can_redo() {
            self.doc.redo();
            self.ui.bug_report.telemetry.counters.redos += 1;
            self.ui.bug_report.telemetry.record("edit", "redo");
        }
    }

    fn commit_if_transforming(&mut self) {
        if self.doc.is_transforming() {
            self.tf_commit();
        }
    }

    pub(crate) fn run_key_action(&mut self, a: Action) {
        use Action as A;
        match a {
            A::New => { self.open_new_doc_dialog(); }
            A::NewWindow => { self.spawn_new_app_window(None); }
            A::Open => { self.io_open_pick(); }
            A::Save => {
                self.io_save(false);
            }
            A::SaveAs => {
                self.io_save(true);
            }
            A::CloseTab => { self.request_close_active_tab(); }
            A::NextTab => { self.cycle_tab(1); }
            A::PrevTab => { self.cycle_tab(-1); }

            A::Undo => { self.edit_undo(); }
            A::Redo => { self.edit_redo(); }
            A::ClearCel => { self.clear_active_cel(); }
            A::FillColor => {
                if self.doc.editing_mask() {
                    let _ = self.doc.fill_mask(false);
                } else {
                    let col = self.brush_color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
                    let _ = self.doc.fill_selection(col);
                }
            }
            A::SelectAll => { self.doc.select_all(); }
            A::Deselect => { self.doc.deselect(); }
            A::Reselect => { self.doc.reselect(); }
            A::InvertSel => { self.doc.invert_selection(); }
            A::Transform => {
                if !self.doc.is_transforming() && self.tf_begin(true) {
                    self.tool_mode = ToolMode::Move;
                }
            }

            A::LayerUp => { self.doc.move_active(1); }
            A::LayerDown => { self.doc.move_active(-1); }
            A::LayerFront => { self.doc.move_active_to(true); }
            A::LayerBack => { self.doc.move_active_to(false); }
            A::GroupFolder => { self.doc.group_active_into_folder(); }
            A::MergeVisible => {
                let r = self.doc.merge_visible(false);
                self.report_mut(r, "Capas visibles combinadas");
            }
            A::MergeVisibleNew => {
                let r = self.doc.merge_visible(true);
                self.report_mut(r, "Visibles combinadas en una capa nueva");
            }

            A::ToolBrush => { self.select_tool(RailTool::Brush); }
            A::ToolVectorBrush => { self.select_tool(RailTool::VectorBrush); }
            A::ToolEraser => { self.select_tool(RailTool::Eraser); }
            A::ToolPen => { self.select_tool(RailTool::Pen); }
            A::ToolPencil => { self.select_tool(RailTool::Pencil); }
            A::ToolDecoration => { self.select_tool(RailTool::Decoration); }
            A::ToolEyedropper => { self.commit_if_transforming(); self.tool_mode = ToolMode::Eyedropper; }
            A::ToolFill => { self.commit_if_transforming(); self.tool_mode = ToolMode::Fill; }
            A::ToolGradient => { self.commit_if_transforming(); self.tool_mode = ToolMode::Gradient; }
            A::ToolSelect => { self.select_tool(RailTool::Select); }
            A::ToolWand => { self.select_tool(RailTool::Wand); }
            A::ToolMove => { self.tool_mode = ToolMode::Move; }
            A::ToolShape => { self.commit_if_transforming(); self.tool_mode = ToolMode::Shape; }
            A::ToolRuler => { self.commit_if_transforming(); self.tool_mode = ToolMode::Ruler; }
            A::ToolLiquify => { self.commit_if_transforming(); self.tool_mode = ToolMode::Liquify; }
            A::ToolBlend => { self.commit_if_transforming(); self.tool_mode = ToolMode::Blend; }
            A::ToolText => { self.commit_if_transforming(); self.tool_mode = ToolMode::Text; }
            A::ToolVector => { self.select_tool(RailTool::Vector); }
            A::ToolBone => { self.select_tool(RailTool::Bone); }
            A::ToolRotate => { self.tool_mode = ToolMode::Rotate; }
            A::ToolHand => { self.tool_mode = ToolMode::Pan; }

            A::SwapColors => { self.swap_colors(); }
            A::TransparentInk => {
                self.transparent_ink = !self.transparent_ink;
                self.status_msg = if self.transparent_ink { "Color transparente: Pincel y Goma borran con su punta".into() } else { "Color de dibujo".into() };
            }

            A::ZoomIn => { self.zoom_stepped(true); }
            A::ZoomOut => { self.zoom_stepped(false); }
            A::Zoom100 => {
                self.viewport.zoom = 1.0;
                self.viewport.pan = egui::Vec2::ZERO;
            }
            A::FitView => { self.viewport_initialized = false; }
            A::FlipH => { self.viewport.flip_x = !self.viewport.flip_x; }
            A::FlipV => { self.viewport.flip_y = !self.viewport.flip_y; }
            A::ToggleGrid => { self.viewport.show_grid = !self.viewport.show_grid; }
            A::TogglePanels => {
                if !self.doc.is_transforming() {
                    self.toggle_all_panels();
                }
            }
            A::ToggleMetrics => { self.show_metrics = !self.show_metrics; }
            A::Appearance => { self.ui.appearance.open = !self.ui.appearance.open; }
            A::HandHold => {}

            A::PlayPause => { self.toggle_play(); }
            A::PrevFrame => {
                let f = self.doc.frame - 1;
                self.set_frame(f);
            }
            A::NextFrame => {
                let f = self.doc.frame + 1;
                self.set_frame(f);
            }
            A::InsertFrame => { self.frame_command(FrameCmd::Insert); }
            A::RemoveFrame => { self.frame_command(FrameCmd::Remove); }
            A::KeyCel => { self.frame_command(FrameCmd::Key); }
            A::BlankCel => { self.frame_command(FrameCmd::Blank); }
            A::UniqueCel => { self.frame_command(FrameCmd::Unique); }
            A::CopyFrames => { self.frame_command(FrameCmd::Copy); }
            A::CutFrames => { self.frame_command(FrameCmd::Cut); }
            A::PasteFrames => { self.frame_command(FrameCmd::Paste); }
            A::PasteFramesInsert => { self.frame_command(FrameCmd::PasteInsert); }
            A::AddMotionKey => { self.add_motion_key_active(); }
            A::ToggleOnion => {
                self.doc.onion.enabled = !self.doc.onion.enabled;
                self.doc.mark_all_dirty();
            }
            A::ToggleLightTable => self.doc.lt_toggle(),
        }
    }
}
