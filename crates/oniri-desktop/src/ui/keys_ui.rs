//! Ventana "Atajos de teclado y navegación" (Edición): reasignar atajos, ajustar el arrastre de la
//! mano y la rueda, y manejar conjuntos con nombre (guardar como, cambiar, renombrar, eliminar,
//! importar y exportar; las operaciones con archivos de conjuntos son inmediatas). Es modal (bloquea lienzo y atajos, como "Lápiz y tableta"); el estado se
//! libera al cerrarla. Aceptar guarda `controls.json`; Cancelar restaura lo anterior.

use super::prelude::*;
use crate::shortcuts::{Action, Binding, Controls, Group, SetStore, INFO};
use egui::{Align, Layout, Modifiers, RichText};

/// Teclas que no se pueden cambiar (y por qué), para que el usuario no las busque en la lista.
const FIXED_KEYS: &[(&str, &str)] = &[
    ("Esc", "Cancelar / cerrar el diálogo o la operación en curso"),
    ("Intro", "Confirmar una transformación, figura o selección"),
    ("Ctrl+C / Ctrl+X / Ctrl+V", "Copiar, cortar y pegar"),
    ("[  ]", "Tamaño del pincel (Difuminar, Licuar)"),
    ("Flechas", "Mover una transformación (Mayús: ×10)"),
    ("Ctrl+Mayús+1", "Ajustar a regla"),
];

pub(crate) struct KeysDialog {
    backup: Controls,
    filter: String,
    /// Acción y hueco que esperan la próxima tecla.
    capture: Option<(Action, usize)>,
    notice: String,
    store: SetStore,
    /// Nombres en disco; se releen solo tras una operación.
    sets: Vec<String>,
    name: String,
    confirm_delete: bool,
    /// Ya se escribió en los conjuntos: al cerrar hay que dejar el disco coherente.
    files_changed: bool,
}

impl KeysDialog {
    fn refresh(&mut self) {
        self.sets = self.store.list();
        self.confirm_delete = false;
    }

    /// Cambia de conjunto (`None` = de fábrica); lo editado en el que se deja se guarda en su archivo.
    fn switch(&mut self, controls: &mut Controls, to: Option<&str>) {
        self.capture = None;
        self.notice.clear();
        let next = match to.map(|n| self.store.load(n)) {
            Some(Ok(c)) => c,
            Some(Err(e)) => {
                self.notice = format!("No se pudo abrir el conjunto: {e}");
                return self.refresh();
            }
            None => Controls::default(),
        };
        if let Some(old) = controls.set.as_deref() {
            if self.store.load(old).is_ok_and(|saved| !saved.same_settings(controls)) {
                if let Err(e) = self.store.save(old, controls) {
                    self.notice = format!("No se pudo guardar «{old}»: {e}");
                    return;
                }
                self.files_changed = true;
                self.notice = format!("Cambios guardados en «{old}»");
            }
        }
        *controls = next;
        self.name = controls.set.clone().unwrap_or_default();
        self.confirm_delete = false;
    }

    fn save_as(&mut self, controls: &mut Controls) {
        match self.store.create(&self.name, controls) {
            Ok(n) => {
                self.files_changed = true;
                self.notice = format!("Conjunto «{n}» creado");
                self.name = n.clone();
                controls.set = Some(n);
                self.refresh();
            }
            Err(e) => self.notice = e,
        }
    }

    fn rename(&mut self, controls: &mut Controls) {
        let Some(old) = controls.set.clone() else { return };
        match self.store.rename(&old, &self.name) {
            Ok(n) => {
                self.files_changed = true;
                self.notice = format!("«{old}» ahora es «{n}»");
                // Cancelar no debe volver a un nombre que ya no existe.
                if self.backup.set.as_ref() == Some(&old) {
                    self.backup.set = Some(n.clone());
                }
                self.name = n.clone();
                controls.set = Some(n);
                self.refresh();
            }
            Err(e) => self.notice = e,
        }
    }

    /// Borra el archivo del conjunto en uso; sus atajos siguen activos, ya sin nombre.
    fn delete(&mut self, controls: &mut Controls) {
        let Some(old) = controls.set.clone() else { return };
        match self.store.delete(&old) {
            Ok(()) => {
                self.files_changed = true;
                self.notice = format!("Conjunto «{old}» eliminado");
                if self.backup.set.as_ref() == Some(&old) {
                    self.backup.set = None;
                }
                controls.set = None;
                self.name.clear();
                self.refresh();
            }
            Err(e) => self.notice = e,
        }
    }

    fn import(&mut self, controls: &mut Controls, path: &std::path::Path) {
        match self.store.import(path) {
            Ok(n) => {
                self.files_changed = true;
                self.refresh();
                self.switch(controls, Some(&n));
                self.notice = format!("Importado como «{n}»");
            }
            Err(e) => self.notice = format!("No se pudo importar: {e}"),
        }
    }
}

#[derive(Default)]
pub(crate) struct KeysUi {
    dialog: Option<Box<KeysDialog>>,
}

/// Tecla del evento → asignación (Ctrl = `command`).
fn binding_from(key: egui::Key, m: Modifiers) -> Binding {
    Binding { key, ctrl: m.command, shift: m.shift, alt: m.alt }
}

/// Primera pulsación nueva del frame (ignora repeticiones y soltar).
fn pressed_key(ctx: &egui::Context) -> Option<Binding> {
    ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => Some(binding_from(*key, *modifiers)),
            _ => None,
        })
    })
}

impl OniriApp {
    pub(crate) fn keys_dialog_open(&self) -> bool {
        self.ui.keys.dialog.is_some()
    }

    pub(crate) fn open_keys_dialog(&mut self) {
        if self.ui.keys.dialog.is_some() {
            return;
        }
        self.stroke_end();
        self.brush_resize = None;
        let store = SetStore::user();
        self.ui.keys.dialog = Some(Box::new(KeysDialog {
            backup: self.controls.clone(),
            filter: String::new(),
            capture: None,
            notice: String::new(),
            sets: store.list(),
            store,
            name: self.controls.set.clone().unwrap_or_default(),
            confirm_delete: false,
            files_changed: false,
        }));
    }

    fn close_keys_dialog(&mut self, accept: bool) {
        let Some(d) = self.ui.keys.dialog.take() else { return };
        if !accept {
            self.controls = d.backup.clone();
        }
        // Sin cambios ni operaciones con conjuntos no se toca el disco.
        if !d.files_changed && self.controls == d.backup {
            return;
        }
        // El conjunto en uso queda igual que lo aceptado (o que lo restaurado al cancelar).
        let set = match self.controls.set.as_deref() {
            Some(n) => d.store.save(n, &self.controls),
            None => Ok(()),
        };
        match set.and(self.controls.save_to(&d.store.active_file())) {
            Ok(()) if accept => self.status_msg = "Atajos y navegación guardados".into(),
            Ok(()) => {}
            Err(e) => self.status_msg = format!("No se pudieron guardar los atajos: {e}"),
        }
    }

    pub(crate) fn keys_window(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.ui.keys.dialog.take() else { return };
        // Captura: la próxima tecla se asigna; Esc la cancela (sin cerrar la ventana).
        let mut esc_used = false;
        if let Some((a, slot)) = d.capture {
            if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, egui::Key::Escape)) {
                d.capture = None;
                esc_used = true;
            } else if let Some(b) = pressed_key(ctx) {
                d.capture = None;
                d.notice = match self.controls.keymap.set(a, slot, Some(b)) {
                    Ok(Some(o)) => format!("«{}» se quitó de «{}»", b.label(), o.info().label),
                    Ok(None) => String::new(),
                    Err(e) => e.to_string(),
                };
            }
        }

        let mut open = true;
        let mut result: Option<bool> = None;
        let max_h = (ctx.screen_rect().height() - 90.0).max(240.0);
        egui::Window::new("Atajos de teclado y navegación")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
                ui.set_width(540.0);
                egui::ScrollArea::vertical().max_height(max_h - 90.0).show(ui, |ui| {
                    self.keys_sets_ui(ui, &mut d);
                    ui.separator();
                    self.keys_nav_ui(ui);
                    ui.add_space(6.0);
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut d.filter).hint_text("Buscar acción o tecla…").desired_width(220.0));
                    });
                    ui.add_space(4.0);
                    self.keys_list_ui(ui, &mut d);
                    ui.add_space(6.0);
                    ui.collapsing("Teclas fijas", |ui| {
                        for (k, what) in FIXED_KEYS {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(*k).monospace().color(pal::ACCENT_LAVENDER()));
                                ui.label(RichText::new(*what).size(11.0).color(pal::TEXT_DIM()));
                            });
                        }
                    });
                });
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button("Restablecer todo").on_hover_text("Atajos y navegación de fábrica (en el conjunto en uso)").clicked() {
                        self.controls = Controls { set: self.controls.set.take(), ..Controls::default() };
                        d.capture = None;
                        d.notice.clear();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Cancelar").clicked() {
                            result = Some(false);
                        }
                        if ui.button("Aceptar").clicked() {
                            result = Some(true);
                        }
                    });
                });
            });
        // Esc cierra (cancela) salvo que acabe de cancelar una captura.
        if !esc_used && d.capture.is_none() && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, egui::Key::Escape)) || !open {
            result = result.or(Some(false));
        }
        self.ui.keys.dialog = Some(d);
        if let Some(accept) = result {
            self.close_keys_dialog(accept);
            ctx.request_repaint();
        }
    }

    fn keys_sets_ui(&mut self, ui: &mut egui::Ui, d: &mut KeysDialog) {
        const FACTORY: &str = "Predeterminado";
        let current = self.controls.set.clone();
        let shown = current.clone().unwrap_or_else(|| {
            if self.controls.same_settings(&Controls::default()) { FACTORY.into() } else { format!("{FACTORY} (modificado)") }
        });
        let mut pick: Option<Option<String>> = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Conjunto de atajos").strong().color(pal::ACCENT_LAVENDER()));
            egui::ComboBox::from_id_salt("keys_set").width(220.0).selected_text(shown).show_ui(ui, |ui| {
                if ui.selectable_label(current.is_none(), FACTORY).on_hover_text("Los atajos de fábrica").clicked() {
                    pick = Some(None);
                }
                for n in &d.sets {
                    if ui.selectable_label(current.as_ref() == Some(n), n).clicked() && current.as_ref() != Some(n) {
                        pick = Some(Some(n.clone()));
                    }
                }
            });
        });
        if let Some(to) = pick {
            d.switch(&mut self.controls, to.as_deref());
        }
        let named = self.controls.set.is_some();
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut d.name).hint_text("Nombre del conjunto").char_limit(crate::shortcuts::MAX_SET_NAME).desired_width(220.0));
            let has_name = !d.name.trim().is_empty();
            if ui.add_enabled(has_name, egui::Button::new("Guardar como nuevo")).on_hover_text("Crea un conjunto con los atajos actuales").clicked() {
                d.save_as(&mut self.controls);
            }
            if ui.add_enabled(named && has_name, egui::Button::new("Renombrar")).clicked() {
                d.rename(&mut self.controls);
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Importar…").clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Atajos de Oniri", &["oniriatajos", "json"]).pick_file() {
                    d.import(&mut self.controls, &path);
                }
            }
            if ui.button("Exportar…").clicked() {
                let file = format!("{}.oniriatajos", self.controls.set.as_deref().unwrap_or("atajos"));
                if let Some(path) = rfd::FileDialog::new().add_filter("Atajos de Oniri", &["oniriatajos"]).set_file_name(file).save_file() {
                    d.notice = match std::fs::write(&path, self.controls.to_set_json()) {
                        Ok(()) => "Atajos exportados".into(),
                        Err(e) => format!("No se pudo exportar: {e}"),
                    };
                }
            }
            let text = if d.confirm_delete { "¿Eliminar? Pulsa otra vez" } else { "Eliminar conjunto" };
            if ui.add_enabled(named, egui::Button::new(text)).clicked() {
                if d.confirm_delete {
                    d.delete(&mut self.controls);
                } else {
                    d.confirm_delete = true;
                }
            }
        });
        if !d.notice.is_empty() {
            ui.label(RichText::new(&d.notice).size(11.0).color(pal::HIGHLIGHT()));
        }
    }

    fn keys_nav_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Navegación").strong().color(pal::ACCENT_LAVENDER()));
        egui::Grid::new("keys_nav").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Arrastre de la mano con zoom");
            ui.add(egui::Slider::new(&mut self.controls.nav.pan_damping, 0.0..=1.0).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)).custom_parser(|s| s.trim_end_matches('%').trim().parse::<f64>().ok().map(|v| v / 100.0)))
                .on_hover_text("0 %: la vista sigue siempre al cursor. Más: con zoom alto se mueve menos por cada píxel que arrastras.");
            ui.end_row();
            ui.label("");
            let n = self.controls.nav;
            ui.label(
                RichText::new(format!("A 400 %: {:.0} % · a 1600 %: {:.0} % del movimiento del cursor", n.pan_gain(4.0) * 100.0, n.pan_gain(16.0) * 100.0))
                    .size(10.5)
                    .color(pal::TEXT_DIM()),
            );
            ui.end_row();
            ui.label("Velocidad de la rueda");
            ui.add(egui::Slider::new(&mut self.controls.nav.wheel_speed, 0.25..=3.0).custom_formatter(|v, _| format!("×{v:.2}")))
                .on_hover_text("×1: cada muesca cambia el zoom un 15 %");
            ui.end_row();
        });
    }

    fn keys_list_ui(&mut self, ui: &mut egui::Ui, d: &mut KeysDialog) {
        let f = d.filter.trim().to_lowercase();
        for g in Group::ALL {
            let rows: Vec<Action> = INFO
                .iter()
                .filter(|i| i.group == g)
                .map(|i| i.action)
                .filter(|a| {
                    f.is_empty()
                        || a.info().label.to_lowercase().contains(&f)
                        || self.controls.keymap.slots(*a).iter().flatten().any(|b| b.label().to_lowercase().contains(&f))
                })
                .collect();
            if rows.is_empty() {
                continue;
            }
            ui.label(RichText::new(g.name()).strong().color(pal::ACCENT_LAVENDER()));
            egui::Grid::new(("keys_grid", g.name())).num_columns(4).spacing([8.0, 4.0]).min_col_width(24.0).show(ui, |ui| {
                for a in rows {
                    ui.label(a.info().label);
                    for slot in 0..2 {
                        self.key_slot_button(ui, d, a, slot);
                    }
                    let is_default = self.controls.keymap.is_default(a);
                    if ui.add_enabled(!is_default, egui::Button::new("↺").small()).on_hover_text("Restablecer esta acción").clicked() {
                        self.controls.keymap.reset_action(a);
                        d.notice.clear();
                    }
                    ui.end_row();
                }
            });
            ui.add_space(6.0);
        }
    }

    fn key_slot_button(&mut self, ui: &mut egui::Ui, d: &mut KeysDialog, a: Action, slot: usize) {
        let capturing = d.capture == Some((a, slot));
        let b = self.controls.keymap.slots(a)[slot];
        let text = if capturing {
            "Pulsa una tecla…".to_string()
        } else {
            b.map_or_else(|| "—".to_string(), |b| if matches!(a, Action::HandHold) { crate::shortcuts::Binding::plain(b.key).label() } else { b.label() })
        };
        let mut btn = egui::Button::new(RichText::new(text).monospace().size(11.5)).min_size(egui::vec2(132.0, 0.0));
        if capturing {
            btn = btn.fill(pal::ACCENT_LAVENDER().gamma_multiply(0.35));
        }
        let r = ui.add(btn).on_hover_text("Clic y pulsa la nueva tecla · clic derecho: quitar");
        if r.clicked() {
            d.capture = if capturing { None } else { Some((a, slot)) };
            d.notice.clear();
        }
        if r.secondary_clicked() && b.is_some() {
            let _ = self.controls.keymap.set(a, slot, None);
            d.capture = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_app() -> OniriApp {
        OniriApp::new(None, crate::appearance::Appearance::default())
    }

    /// Un frame sin ventana del sistema, como `update`: atajos, diálogo y lienzo.
    fn frame(app: &mut OniriApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        // Como egui-winit: los modificadores del frame son los de las teclas que llegan.
        let modifiers = events.iter().find_map(|e| if let egui::Event::Key { modifiers, .. } = e { Some(*modifiers) } else { None }).unwrap_or_default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0))),
            modifiers,
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            app.handle_shortcuts(ctx);
            app.keys_window(ctx);
            app.canvas(ctx);
        });
    }

    fn key(k: egui::Key, modifiers: Modifiers, pressed: bool) -> egui::Event {
        egui::Event::Key { key: k, physical_key: Some(k), pressed, repeat: false, modifiers }
    }

    fn tap(app: &mut OniriApp, ctx: &egui::Context, k: egui::Key, m: Modifiers) {
        frame(app, ctx, vec![key(k, m, true), key(k, m, false)]);
    }

    /// App con el lienzo ya dispuesto (los primeros frames ajustan la vista).
    fn ready() -> (OniriApp, egui::Context) {
        let ctx = egui::Context::default();
        let mut app = new_app();
        for _ in 0..3 {
            frame(&mut app, &ctx, vec![]);
        }
        (app, ctx)
    }

    #[test]
    fn key_runs_its_action_and_remapping_moves_it() {
        let (mut app, ctx) = ready();
        assert_ne!(app.tool_mode, ToolMode::Pan);
        tap(&mut app, &ctx, egui::Key::H, Modifiers::NONE);
        assert_eq!(app.tool_mode, ToolMode::Pan);

        app.tool_mode = ToolMode::Brush;
        app.controls.keymap.set(Action::ToolHand, 0, Binding::parse("K")).unwrap();
        tap(&mut app, &ctx, egui::Key::H, Modifiers::NONE);
        assert_eq!(app.tool_mode, ToolMode::Brush, "la tecla vieja ya no hace nada");
        tap(&mut app, &ctx, egui::Key::K, Modifiers::NONE);
        assert_eq!(app.tool_mode, ToolMode::Pan);
        assert_eq!(app.sc(Action::ToolHand), "K");
        // El menú muestra la tecla nueva.
        assert_eq!(app.tip("Mano", Action::ToolHand), "Mano (K)");
    }

    #[test]
    fn modifier_variants_do_not_fire_the_plain_action() {
        let (mut app, ctx) = ready();
        // Ctrl+Mayús+G no es "Relleno" (G) ni "Degradado" (Mayús+G): no hace nada.
        tap(&mut app, &ctx, egui::Key::G, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_ne!(app.tool_mode, ToolMode::Fill);
        assert_ne!(app.tool_mode, ToolMode::Gradient);
        tap(&mut app, &ctx, egui::Key::G, Modifiers::SHIFT);
        assert_eq!(app.tool_mode, ToolMode::Gradient);
        tap(&mut app, &ctx, egui::Key::G, Modifiers::NONE);
        assert_eq!(app.tool_mode, ToolMode::Fill);
        // Alt+B no es Pincel.
        app.tool_mode = ToolMode::Fill;
        tap(&mut app, &ctx, egui::Key::B, Modifiers::ALT);
        assert_eq!(app.tool_mode, ToolMode::Fill);
    }

    #[test]
    fn zoom_keys_step_through_the_table() {
        let (mut app, ctx) = ready();
        app.viewport.zoom = 1.0;
        tap(&mut app, &ctx, egui::Key::Plus, Modifiers::COMMAND);
        assert_eq!(app.viewport.zoom, 1.5);
        tap(&mut app, &ctx, egui::Key::Equals, Modifiers::COMMAND);
        assert_eq!(app.viewport.zoom, 2.0);
        tap(&mut app, &ctx, egui::Key::Minus, Modifiers::COMMAND);
        assert_eq!(app.viewport.zoom, 1.5);
        tap(&mut app, &ctx, egui::Key::Num1, Modifiers::COMMAND);
        assert_eq!(app.viewport.zoom, 1.0);
    }

    /// Arrastra con Espacio pulsado `frames` pasos de 10 px y devuelve cuánto se movió la vista.
    fn space_drag(zoom: f32, damping: f32, frames: usize) -> f32 {
        let (mut app, ctx) = ready();
        app.viewport.zoom = zoom;
        app.viewport.pan = egui::Vec2::ZERO;
        app.controls.nav.pan_damping = damping;
        let p = egui::pos2(640.0, 360.0);
        let btn = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frame(&mut app, &ctx, vec![key(egui::Key::Space, Modifiers::NONE, true), egui::Event::PointerMoved(p)]);
        frame(&mut app, &ctx, vec![btn(true)]);
        let before = app.viewport.pan.x;
        for k in 1..=frames {
            frame(&mut app, &ctx, vec![egui::Event::PointerMoved(p + egui::vec2(10.0 * k as f32, 0.0))]);
        }
        frame(&mut app, &ctx, vec![btn(false), key(egui::Key::Space, Modifiers::NONE, false)]);
        app.viewport.pan.x - before
    }

    #[test]
    fn space_drag_moves_the_view_once_and_slower_when_zoomed() {
        let moved = 60.0;
        let at_100 = space_drag(1.0, 0.5, 6);
        assert!(at_100 > 20.0, "la vista debe seguir al cursor: {at_100}");
        // Antes se aplicaba dos veces (navegación + entrada del lienzo): nunca más que el cursor.
        assert!(at_100 <= moved + 0.5, "desplazamiento duplicado: {at_100}");
        let at_1600 = space_drag(16.0, 0.5, 6);
        let ratio = at_1600 / at_100;
        assert!((ratio - 0.25).abs() < 0.06, "a 1600 % debe moverse ~1/4: {ratio} ({at_1600} vs {at_100})");
        // Sin amortiguado, igual que a 100 %.
        let raw = space_drag(16.0, 0.0, 6);
        assert!((raw - at_100).abs() < 1.0, "{raw} vs {at_100}");
    }

    #[test]
    fn dialog_blocks_shortcuts_and_cancel_restores() {
        let (mut app, ctx) = ready();
        app.open_keys_dialog();
        assert!(app.modal_open());
        tap(&mut app, &ctx, egui::Key::H, Modifiers::NONE);
        assert_ne!(app.tool_mode, ToolMode::Pan, "con la ventana abierta no hay atajos");

        // Captura: la próxima tecla se asigna a la acción.
        app.ui.keys.dialog.as_mut().unwrap().capture = Some((Action::ToolHand, 0));
        frame(&mut app, &ctx, vec![key(egui::Key::K, Modifiers::NONE, true)]);
        assert_eq!(app.controls.keymap.slots(Action::ToolHand)[0], Binding::parse("K"));
        assert!(app.ui.keys.dialog.as_ref().unwrap().capture.is_none());

        // Esc durante una captura solo la cancela; Esc sin captura cierra y restaura.
        app.ui.keys.dialog.as_mut().unwrap().capture = Some((Action::ToolHand, 1));
        tap(&mut app, &ctx, egui::Key::Escape, Modifiers::NONE);
        assert!(app.keys_dialog_open(), "Esc cancela la captura, no la ventana");
        tap(&mut app, &ctx, egui::Key::Escape, Modifiers::NONE);
        assert!(!app.keys_dialog_open());
        assert_eq!(app.controls, crate::shortcuts::Controls::default(), "Cancelar restaura");
        assert!(!app.modal_open());
    }

    #[test]
    fn switching_sets_keeps_edits_and_cancel_restores_the_previous_one() {
        let (mut app, ctx) = ready();
        let dir = std::env::temp_dir().join(format!("oniri_keys_ui_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        app.open_keys_dialog();
        let mut d = app.ui.keys.dialog.take().unwrap();
        // Carpeta propia: ni los conjuntos ni controls.json tocan los del usuario.
        d.store = SetStore::at(dir.join("atajos"));
        d.refresh();

        d.name = "A".into();
        d.save_as(&mut app.controls);
        app.controls.keymap.set(Action::ToolHand, 0, Binding::parse("K")).unwrap();
        // Volver a fábrica guarda lo editado en «A».
        d.switch(&mut app.controls, None);
        assert_eq!(app.controls, Controls::default());
        d.switch(&mut app.controls, Some("A"));
        assert_eq!(app.controls.keymap.slots(Action::ToolHand)[0], Binding::parse("K"));

        d.name = "B".into();
        d.rename(&mut app.controls);
        assert_eq!(d.sets, ["B"]);
        d.delete(&mut app.controls);
        assert!(d.sets.is_empty());
        assert_eq!(app.controls.set, None);
        assert_eq!(app.controls.keymap.slots(Action::ToolHand)[0], Binding::parse("K"), "eliminar no toca los atajos activos");

        // Esc cancela: vuelve lo que había al abrir.
        app.ui.keys.dialog = Some(d);
        tap(&mut app, &ctx, egui::Key::Escape, Modifiers::NONE);
        assert_eq!(app.controls, Controls::default());

        // Cancelar tras cambiar de conjunto deja el conjunto de partida como estaba.
        app.controls.set = Some("C".into());
        let start = app.controls.clone();
        app.open_keys_dialog();
        let mut d = app.ui.keys.dialog.take().unwrap();
        d.store = SetStore::at(dir.join("atajos"));
        d.store.save("C", &start).unwrap();
        app.controls.keymap.set(Action::ToolHand, 0, Binding::parse("K")).unwrap();
        d.switch(&mut app.controls, None);
        app.ui.keys.dialog = Some(d);
        tap(&mut app, &ctx, egui::Key::Escape, Modifiers::NONE);
        assert_eq!(app.controls, start);
        let store = SetStore::at(dir.join("atajos"));
        assert!(store.load("C").unwrap().same_settings(&start));
        assert_eq!(Controls::from_json(&std::fs::read_to_string(store.active_file()).unwrap()), start);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Un frame con la barra de menú; devuelve los textos pintados y dónde quedaron.
    fn menu_frame(app: &mut OniriApp, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        fn texts(s: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match s {
                egui::Shape::Text(t) => out.push((t.galley.text().to_string(), t.visual_bounding_rect().center())),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 900.0))), events, ..Default::default() };
        let full = ctx.run(input, |ctx| app.top_bar(ctx));
        let mut out = Vec::new();
        full.shapes.iter().for_each(|c| texts(&c.shape, &mut out));
        out
    }

    fn click_text(app: &mut OniriApp, ctx: &egui::Context, text: &str) {
        let mut seen = Vec::new();
        for _ in 0..3 {
            seen = menu_frame(app, ctx, vec![]);
        }
        let pos = seen.iter().find(|(t, _)| t == text).unwrap_or_else(|| panic!("no se ve «{text}»: {seen:?}")).1;
        let btn = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        menu_frame(app, ctx, vec![egui::Event::PointerMoved(pos)]);
        menu_frame(app, ctx, vec![btn(true)]);
        menu_frame(app, ctx, vec![btn(false)]);
    }

    #[test]
    fn dialog_is_reachable_from_the_menus() {
        for (menu, item) in [("Edición", "Atajos de teclado y navegación…"), ("Ayuda", "Atajos de teclado…")] {
            let ctx = egui::Context::default();
            let mut app = new_app();
            click_text(&mut app, &ctx, menu);
            click_text(&mut app, &ctx, item);
            assert!(app.keys_dialog_open(), "{menu} › {item}");
            let seen = menu_frame(&mut app, &ctx, vec![]);
            let seen = if seen.iter().any(|(t, _)| t == "Guardar como nuevo") { seen } else { menu_frame(&mut app, &ctx, vec![]) };
            assert!(seen.iter().any(|(t, _)| t == "Guardar como nuevo"), "la ventana muestra los conjuntos");
        }
    }

    #[test]
    fn event_modifiers_become_binding() {
        let b = binding_from(egui::Key::S, Modifiers::COMMAND | Modifiers::SHIFT);
        assert_eq!(b, Binding::parse("Ctrl+Shift+S").unwrap());
        assert_eq!(binding_from(egui::Key::F3, Modifiers::NONE), Binding::parse("F3").unwrap());
    }
}
