//! Espacios de trabajo en la interfaz: selector de la barra de menús, menú Ventana y diálogos
//! para crear, renombrar, duplicar, borrar, importar y exportar disposiciones.

use super::prelude::*;
use crate::workspace::profiles::builtin_hint;
use crate::workspace::PanelKind;
use egui::Vec2;

const EXT: &str = "oniriworkspace";

#[derive(Default)]
pub(crate) struct WorkspaceUi {
    dialog: Option<Dialog>,
}

enum Dialog {
    New { name: String, focus: bool },
    Manage { selected: String, name: String, confirm_delete: bool },
}

/// Operación pedida desde un menú o diálogo.
enum Cmd {
    Switch(String),
    OpenNew,
    OpenManage,
    Store,
    Reset,
    Import,
    Export(String),
}

impl OniriApp {
    pub(super) fn workspace_dialog_open(&self) -> bool {
        self.ui.workspace.dialog.is_some()
    }

    pub(super) fn close_workspace_dialog(&mut self) {
        self.ui.workspace.dialog = None;
    }

    pub(crate) fn switch_workspace(&mut self, name: &str) {
        if self.ui.panels.ws.switch(name) {
            self.ui.panels.hidden = false;
            self.ui.panels.invalidate();
            self.status_msg = format!("Espacio de trabajo: {name}");
        }
    }

    pub(crate) fn reset_workspace(&mut self) {
        self.ui.panels.ws.reset();
        self.ui.panels.hidden = false;
        self.ui.panels.invalidate();
        self.status_msg = format!("Disposición de «{}» restablecida", self.ui.panels.ws.active);
    }

    fn open_new_workspace(&mut self) {
        self.end_interactions();
        let name = self.ui.panels.ws.unique_name("Mi espacio", None);
        self.ui.workspace.dialog = Some(Dialog::New { name, focus: true });
    }

    fn open_manage_workspaces(&mut self) {
        self.end_interactions();
        let selected = self.ui.panels.ws.active.clone();
        self.ui.workspace.dialog = Some(Dialog::Manage { name: selected.clone(), selected, confirm_delete: false });
    }

    fn import_workspace(&mut self) -> Option<String> {
        let path = rfd::FileDialog::new().add_filter("Espacio de trabajo de Oniri", &[EXT, "json"]).pick_file()?;
        match self.ui.panels.ws.import(&path) {
            Ok(name) => {
                self.ui.panels.invalidate();
                self.status_msg = format!("Espacio de trabajo «{name}» importado");
                Some(name)
            }
            Err(e) => {
                self.status_msg = format!("No se pudo importar: {e}");
                None
            }
        }
    }

    fn export_workspace(&mut self, name: &str) {
        let file: String = name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
        let dialog = rfd::FileDialog::new().add_filter("Espacio de trabajo de Oniri", &[EXT]).set_file_name(format!("{file}.{EXT}"));
        let Some(path) = dialog.save_file() else { return };
        self.status_msg = match self.ui.panels.ws.export(name, &path) {
            Ok(()) => "Espacio de trabajo exportado".into(),
            Err(e) => format!("No se pudo exportar: {e}"),
        };
    }

    fn run_workspace_cmd(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Switch(n) => self.switch_workspace(&n),
            Cmd::OpenNew => self.open_new_workspace(),
            Cmd::OpenManage => self.open_manage_workspaces(),
            Cmd::Store => {
                if self.ui.panels.ws.store() {
                    self.status_msg = format!("Cambios guardados en «{}»", self.ui.panels.ws.active);
                }
            }
            Cmd::Reset => self.reset_workspace(),
            Cmd::Import => {
                self.import_workspace();
            }
            Cmd::Export(n) => self.export_workspace(&n),
        }
    }

    /// Contenido del menú de espacios de trabajo (selector y menú Ventana).
    pub(super) fn menu_workspaces(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(260.0);
        let ws = &self.ui.panels.ws;
        let mut cmd = None;
        let mut own = false;
        for p in &ws.profiles {
            if !p.builtin && !own {
                own = true;
                ui.separator();
            }
            let r = ui.radio(p.name == ws.active, &p.name);
            let r = match builtin_hint(&p.name) {
                Some(hint) => r.on_hover_text(hint),
                None => r,
            };
            if r.clicked() {
                cmd = Some(Cmd::Switch(p.name.clone()));
            }
        }
        ui.separator();
        let current = ws.current();
        let (name, modified, builtin) = (current.name.clone(), current.modified(), current.builtin);
        if ui.button("Nuevo espacio de trabajo…").clicked() {
            cmd = Some(Cmd::OpenNew);
        }
        let store = ui
            .add_enabled(modified && !builtin, egui::Button::new(format!("Guardar cambios en «{name}»")))
            .on_disabled_hover_text(if builtin { "Los de fábrica no se sobrescriben: crea uno nuevo" } else { "No hay cambios" });
        if store.clicked() {
            cmd = Some(Cmd::Store);
        }
        if ui.add_enabled(modified, egui::Button::new(format!("Restablecer «{name}»"))).clicked() {
            cmd = Some(Cmd::Reset);
        }
        ui.separator();
        if ui.button("Administrar espacios de trabajo…").clicked() {
            cmd = Some(Cmd::OpenManage);
        }
        if ui.button("Importar…").clicked() {
            cmd = Some(Cmd::Import);
        }
        if ui.button(format!("Exportar «{name}»…")).clicked() {
            cmd = Some(Cmd::Export(name));
        }
        if let Some(c) = cmd {
            ui.close_menu();
            self.run_workspace_cmd(c);
        }
    }

    /// Selector de la barra de menús.
    pub(super) fn workspace_switcher(&mut self, ui: &mut egui::Ui) {
        let current = self.ui.panels.ws.current();
        let mark = if current.modified() { " •" } else { "" };
        let text = egui::RichText::new(format!("Espacio: {}{mark}", current.name)).color(pal::ACCENT_BLUE());
        ui.add_space(6.0);
        ui.menu_button(text, |ui| self.menu_workspaces(ui)).response.on_hover_text("Espacio de trabajo");
    }

    /// Menú Ventana: lienzos/pestañas, paneles, barras, bloqueo y espacios de trabajo.
    pub(super) fn menu_window(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("Lienzo", |ui| {
            let active_id = self.active_doc_id();
            let count = self.tab_count();
            if ui.button("Nueva ventana de vista").clicked() {
                self.open_detached_window(active_id, true);
                ui.close_menu();
            }
            if ui.button("Desacoplar pestaña en ventana").clicked() {
                self.open_detached_window(active_id, false);
                ui.close_menu();
            }
            ui.separator();
            let cur_layout = self.ui.tabs.layout;
            for layout in [
                super::tabs::CanvasLayout::Tabs,
                super::tabs::CanvasLayout::TileHorizontal,
                super::tabs::CanvasLayout::TileVertical,
            ] {
                let enabled = layout == super::tabs::CanvasLayout::Tabs || count >= 2;
                if ui.add_enabled(enabled, egui::RadioButton::new(cur_layout == layout, layout.label())).clicked() {
                    self.set_canvas_layout(layout);
                    ui.close_menu();
                }
            }
            ui.separator();
            let next_sc = self.sc(crate::shortcuts::Action::NextTab);
            if ui.add_enabled(count >= 2, egui::Button::new("Pestaña siguiente").shortcut_text(next_sc)).clicked() {
                self.cycle_tab(1);
                ui.close_menu();
            }
            let prev_sc = self.sc(crate::shortcuts::Action::PrevTab);
            if ui.add_enabled(count >= 2, egui::Button::new("Pestaña anterior").shortcut_text(prev_sc)).clicked() {
                self.cycle_tab(-1);
                ui.close_menu();
            }
            ui.separator();
            let active_idx = self.active_tab_index();
            let titles: Vec<(usize, String, bool)> = (0..count)
                .map(|i| (i, self.tab_title(i), self.tab_is_dirty(i)))
                .collect();
            for (i, title, dirty) in titles {
                let lbl = if dirty { format!("• {title}") } else { title };
                if ui.selectable_label(i == active_idx, lbl).clicked() {
                    self.switch_tab(i);
                    ui.close_menu();
                }
            }
        });
        ui.menu_button("Espacio de trabajo", |ui| self.menu_workspaces(ui));
        ui.separator();
        for p in PanelKind::ALL {
            let mut on = self.arrangement().contains(p);
            if ui.add_enabled(!self.panels_locked(), egui::Checkbox::new(&mut on, p.title())).changed() {
                self.arrangement_mut().toggle(p);
                self.ui.panels.hidden = false;
                self.ui.panels.invalidate();
            }
        }
        ui.separator();
        let a = self.arrangement_mut();
        ui.checkbox(&mut a.command_bar, "Barra de comandos");
        ui.checkbox(&mut a.status_bar, "Barra de estado");
        ui.checkbox(&mut a.rail_right, "Riel de herramientas a la derecha");
        ui.separator();
        ui.checkbox(&mut self.ui.panels.ws.locked, "Bloquear paneles").on_hover_text("Impide moverlos, redimensionarlos o cerrarlos sin querer");
        if ui.add(egui::Button::new("Ocultar / mostrar todos los paneles").shortcut_text("Tab")).clicked() {
            self.toggle_all_panels();
            ui.close_menu();
        }
        if ui.add_enabled(!self.panels_locked(), egui::Button::new("Intercambiar lados")).clicked() {
            self.arrangement_mut().swap_sides();
            self.ui.panels.invalidate();
            ui.close_menu();
        }
        if ui.button("Restablecer disposición").clicked() {
            self.reset_workspace();
            ui.close_menu();
        }
    }

    /// Tab: oculta todos los paneles; otra vez los devuelve.
    pub(crate) fn toggle_all_panels(&mut self) {
        self.ui.panels.hidden = !self.ui.panels.hidden;
    }

    /// Diálogos de espacios de trabajo.
    pub(super) fn workspace_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.ui.workspace.dialog.take() else { return };
        let mut open = true;
        egui::Modal::new(egui::Id::new("oniri_workspaces")).show(ctx, |ui| match &mut dialog {
            Dialog::New { name, focus } => {
                ui.set_width(340.0);
                ui.label(egui::RichText::new("Nuevo espacio de trabajo").strong().size(15.0).color(pal::ACCENT_LAVENDER()));
                ui.label("Guarda la disposición actual con un nombre.");
                ui.add_space(6.0);
                let r = ui.add(egui::TextEdit::singleline(name).desired_width(f32::INFINITY).hint_text("Nombre"));
                if std::mem::take(focus) {
                    r.request_focus();
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let valid = !name.trim().is_empty();
                    if ui.add_enabled_ui(valid, |ui| super::widgets::primary_button(ui, "Crear")).inner.clicked() || (enter && valid) {
                        let made = self.ui.panels.ws.create(name);
                        self.status_msg = format!("Espacio de trabajo «{made}» creado");
                        open = false;
                    }
                    if ui.button("Cancelar").clicked() {
                        open = false;
                    }
                });
            }
            Dialog::Manage { selected, name, confirm_delete } => {
                ui.set_width(460.0);
                ui.label(egui::RichText::new("Administrar espacios de trabajo").strong().size(15.0).color(pal::ACCENT_LAVENDER()));
                ui.add_space(6.0);
                let mut pick = None;
                egui::ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    for p in &self.ui.panels.ws.profiles {
                        let mut text = p.name.clone();
                        if p.builtin {
                            text.push_str("  (de fábrica)");
                        }
                        if p.name == self.ui.panels.ws.active {
                            text.push_str("  — en uso");
                        }
                        if ui.add_sized(Vec2::new(ui.available_width(), 20.0), egui::SelectableLabel::new(p.name == *selected, text)).clicked() {
                            pick = Some(p.name.clone());
                        }
                    }
                });
                if let Some(p) = pick {
                    (*selected, *name, *confirm_delete) = (p.clone(), p, false);
                }
                ui.separator();
                let builtin = self.ui.panels.ws.index_of(selected).is_none_or(|i| self.ui.panels.ws.profiles[i].builtin);
                ui.horizontal(|ui| {
                    ui.label("Nombre");
                    ui.add_enabled(!builtin, egui::TextEdit::singleline(name).desired_width(240.0));
                    if ui.add_enabled(!builtin && name.trim() != selected.as_str(), egui::Button::new("Renombrar")).clicked() {
                        if let Some(n) = self.ui.panels.ws.rename(selected, name) {
                            (*selected, *name) = (n.clone(), n);
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Usar").clicked() {
                        self.switch_workspace(selected);
                    }
                    if ui.button("Duplicar").clicked() {
                        if let Some(n) = self.ui.panels.ws.duplicate(selected) {
                            (*selected, *name) = (n.clone(), n);
                        }
                    }
                    let label = if *confirm_delete { "Confirmar eliminación" } else { "Eliminar" };
                    if ui.add_enabled(!builtin, egui::Button::new(egui::RichText::new(label).color(pal::DANGER()))).clicked() {
                        if *confirm_delete {
                            let active = self.ui.panels.ws.active == *selected;
                            if self.ui.panels.ws.delete(selected) {
                                if active {
                                    self.ui.panels.invalidate();
                                }
                                *selected = self.ui.panels.ws.active.clone();
                                *name = selected.clone();
                            }
                        }
                        *confirm_delete = !*confirm_delete;
                    }
                    if ui.button("Exportar…").clicked() {
                        self.export_workspace(selected);
                    }
                    if ui.button("Importar…").clicked() {
                        if let Some(n) = self.import_workspace() {
                            (*selected, *name) = (n.clone(), n);
                        }
                    }
                });
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cerrar").clicked() {
                        open = false;
                    }
                });
            }
        });
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            open = false;
        }
        if open {
            self.ui.workspace.dialog = Some(dialog);
        } else {
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_block_input_and_draw() {
        let mut a = OniriApp::new(None, crate::appearance::Appearance::default());
        let ctx = egui::Context::default();
        for manage in [false, true] {
            if manage {
                a.open_manage_workspaces();
            } else {
                a.open_new_workspace();
            }
            assert!(a.modal_open());
            for _ in 0..2 {
                let _ = ctx.run(egui::RawInput::default(), |ctx| a.workspace_window(ctx));
            }
            assert!(a.workspace_dialog_open());
            a.close_workspace_dialog();
            assert!(!a.modal_open());
        }
    }

    #[test]
    fn switching_shows_hidden_panels_again() {
        let mut a = OniriApp::new(None, crate::appearance::Appearance::default());
        a.toggle_all_panels();
        a.switch_workspace("Clásico");
        assert!(!a.ui.panels.hidden && a.arrangement().left.is_empty());
    }
}
