//! Atajos de teclado: registro único de acciones, asignaciones editables y su archivo
//! (`%APPDATA%\Oniri\controls.json`), más conjuntos con nombre (`%APPDATA%\Oniri\atajos\*.json`)
//! que se guardan, cambian, importan y exportan en archivos locales.
//!
//! - Cada acción tiene hasta DOS asignaciones. Las de fábrica están en la
//!   tabla `INFO`; el archivo guarda solo lo que el usuario cambió (suele ser < 1 KB).
//! - `poll` consume las teclas en orden de más a menos específico: `Ctrl+Mayús+S` se resuelve antes
//!   que `Ctrl+S` (egui admite Mayús/Alt de más en un atajo).
//! - Sin asignaciones duplicadas: asignar una tecla ya usada se la quita a la otra acción.
//! - Fijos (no editables): Esc, Ctrl+C/X/V, y las teclas propias de cada herramienta (Intro,
//!   corchetes, flechas durante una transformación…).
//!
//! Este módulo no depende de la interfaz: se prueba por separado.

use crate::viewport::Nav;
use eframe::egui::{self, Key, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Tope de lectura del archivo: uno corrupto o enorme nunca se carga entero.
const MAX_FILE_BYTES: u64 = 64 * 1024;

/// La acción también funciona con el foco en un campo de texto.
const TYPING_OK: u8 = 1;
/// Tecla que se mantiene pulsada (no se dispara con la pulsación).
const HOLD: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    File,
    Edit,
    Layer,
    Tool,
    Color,
    View,
    Anim,
}

impl Group {
    pub const ALL: [Group; 7] = [Group::File, Group::Edit, Group::Layer, Group::Tool, Group::Color, Group::View, Group::Anim];

    pub fn name(self) -> &'static str {
        match self {
            Group::File => "Archivo",
            Group::Edit => "Edición y selección",
            Group::Layer => "Capas",
            Group::Tool => "Herramientas",
            Group::Color => "Color",
            Group::View => "Vista",
            Group::Anim => "Animación",
        }
    }
}

pub struct Info {
    pub action: Action,
    pub id: &'static str,
    pub label: &'static str,
    pub group: Group,
    /// Asignaciones de fábrica (hasta dos), en el formato de `Binding::parse`.
    pub defaults: &'static [&'static str],
    flags: u8,
}

macro_rules! actions {
    ($( $v:ident, $id:literal, $label:literal, $group:ident, [$($d:literal),*], $flags:expr; )*) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        #[repr(u8)]
        pub enum Action { $($v),* }
        /// Una fila por acción, en el orden del `enum` (lo comprueba una prueba).
        pub const INFO: &[Info] = &[
            $( Info { action: Action::$v, id: $id, label: $label, group: Group::$group, defaults: &[$($d),*], flags: $flags } ),*
        ];
    };
}

actions! {
    New, "file.new", "Nuevo…", File, ["Ctrl+N"], 0;
    NewWindow, "file.new_window", "Nueva ventana", File, ["Ctrl+Shift+N"], 0;
    Open, "file.open", "Abrir…", File, ["Ctrl+O"], 0;
    Save, "file.save", "Guardar", File, ["Ctrl+S"], 0;
    SaveAs, "file.save_as", "Guardar como…", File, ["Ctrl+Shift+S"], 0;
    CloseTab, "file.close_tab", "Cerrar pestaña", File, ["Ctrl+W"], 0;
    NextTab, "file.next_tab", "Pestaña siguiente", File, ["Ctrl+Tab"], 0;
    PrevTab, "file.prev_tab", "Pestaña anterior", File, ["Ctrl+Shift+Tab"], 0;

    Undo, "edit.undo", "Deshacer", Edit, ["Ctrl+Z"], 0;
    Redo, "edit.redo", "Rehacer", Edit, ["Ctrl+Y", "Ctrl+Shift+Z"], 0;
    ClearCel, "edit.clear", "Borrar cel / capa", Edit, ["Delete", "Backspace"], 0;
    FillColor, "edit.fill_color", "Rellenar con color de dibujo", Edit, ["Alt+Delete", "Alt+Backspace"], 0;
    SelectAll, "sel.all", "Seleccionar todo", Edit, ["Ctrl+A"], 0;
    Deselect, "sel.none", "Deseleccionar", Edit, ["Ctrl+D"], 0;
    Reselect, "sel.again", "Volver a seleccionar", Edit, ["Ctrl+Shift+D"], 0;
    InvertSel, "sel.invert", "Invertir selección", Edit, ["Ctrl+Shift+I"], 0;
    Transform, "edit.transform", "Transformar (escalar / rotar)", Edit, ["Ctrl+T"], 0;

    LayerUp, "layer.up", "Subir capa", Layer, ["Ctrl+CloseBracket"], 0;
    LayerDown, "layer.down", "Bajar capa", Layer, ["Ctrl+OpenBracket"], 0;
    LayerFront, "layer.front", "Traer al frente", Layer, ["Ctrl+Shift+CloseBracket"], 0;
    LayerBack, "layer.back", "Enviar al fondo", Layer, ["Ctrl+Shift+OpenBracket"], 0;
    GroupFolder, "layer.group", "Crear carpeta e insertar capa", Layer, ["Ctrl+G"], 0;
    MergeVisible, "layer.merge", "Combinar capas visibles", Layer, ["Ctrl+Shift+E"], 0;
    MergeVisibleNew, "layer.merge_new", "Combinar visibles en capa nueva", Layer, ["Ctrl+Shift+Alt+E"], 0;

    ToolBrush, "tool.brush", "Pincel", Tool, ["B"], 0;
    ToolVectorBrush, "tool.vector_brush", "Pincel vectorial", Tool, ["Shift+B"], 0;
    ToolEraser, "tool.eraser", "Goma", Tool, ["E"], 0;
    ToolPen, "tool.pen", "Pluma", Tool, ["P"], 0;
    ToolPencil, "tool.pencil", "Lápiz", Tool, ["Shift+P"], 0;
    ToolDecoration, "tool.decoration", "Decoración", Tool, ["D"], 0;
    ToolEyedropper, "tool.eyedropper", "Cuentagotas", Tool, ["I"], 0;
    ToolFill, "tool.fill", "Relleno", Tool, ["G"], 0;
    ToolGradient, "tool.gradient", "Degradado", Tool, ["Shift+G"], 0;
    ToolSelect, "tool.select", "Área de selección", Tool, ["M"], 0;
    ToolWand, "tool.wand", "Selección automática", Tool, ["W"], 0;
    ToolMove, "tool.move", "Mover", Tool, ["V"], 0;
    ToolShape, "tool.shape", "Figura", Tool, ["U"], 0;
    ToolRuler, "tool.ruler", "Regla", Tool, ["Shift+U"], 0;
    ToolLiquify, "tool.liquify", "Licuar", Tool, ["L"], 0;
    ToolBlend, "tool.blend", "Difuminar", Tool, ["N"], 0;
    ToolText, "tool.text", "Texto", Tool, ["T"], 0;
    ToolVector, "tool.vector", "Corrección vectorial", Tool, ["Y"], 0;
    ToolBone, "tool.bone", "Hueso", Tool, ["K"], 0;
    ToolRotate, "tool.rotate", "Rotar vista", Tool, ["R"], 0;
    ToolHand, "tool.hand", "Mano", Tool, ["H"], 0;

    SwapColors, "color.swap", "Intercambiar colores", Color, ["X"], 0;
    TransparentInk, "color.transparent", "Color transparente", Color, ["C"], 0;

    ZoomIn, "view.zoom_in", "Acercar", View, ["Ctrl+Plus", "Ctrl+Equals"], TYPING_OK;
    ZoomOut, "view.zoom_out", "Alejar", View, ["Ctrl+Minus"], TYPING_OK;
    Zoom100, "view.zoom_100", "Zoom 100 %", View, ["Ctrl+1"], TYPING_OK;
    FitView, "view.fit", "Ajustar a pantalla", View, ["Ctrl+0"], TYPING_OK;
    FlipH, "view.flip_h", "Voltear vista horizontal", View, ["F"], 0;
    FlipV, "view.flip_v", "Voltear vista vertical", View, ["Shift+F"], 0;
    ToggleGrid, "view.grid", "Cuadrícula", View, ["Ctrl+Quote"], TYPING_OK;
    TogglePanels, "view.panels", "Ocultar / mostrar paneles", View, ["Tab"], 0;
    ToggleMetrics, "view.metrics", "Métricas de rendimiento", View, ["F3"], TYPING_OK;
    Appearance, "view.appearance", "Preferencias de apariencia", View, ["Ctrl+Comma"], TYPING_OK;
    HandHold, "view.hand_hold", "Mano temporal (mantener pulsada)", View, ["Space"], HOLD;

    PlayPause, "anim.play", "Reproducir / pausar", Anim, ["Enter"], 0;
    PrevFrame, "anim.prev", "Frame anterior", Anim, ["Left", "Comma"], 0;
    NextFrame, "anim.next", "Frame siguiente", Anim, ["Right", "Period"], 0;
    ToggleOnion, "anim.onion", "Papel cebolla", Anim, ["O"], 0;
    ToggleLightTable, "anim.light_table", "Mesa de luz", Anim, ["Shift+O"], 0;
    InsertFrame, "anim.insert_frame", "Insertar frame (extender exposición)", Anim, ["F5"], 0;
    RemoveFrame, "anim.remove_frame", "Quitar frame", Anim, ["Shift+F5"], 0;
    KeyCel, "anim.key_cel", "Cel nuevo como copia en el cabezal", Anim, ["F6"], 0;
    BlankCel, "anim.blank_cel", "Cel nuevo vacío en el cabezal", Anim, ["F7"], 0;
    UniqueCel, "anim.unique_cel", "Duplicar dibujo (copia independiente)", Anim, [], 0;
    CopyFrames, "anim.copy_frames", "Copiar grupo de cels / frames", Anim, ["Ctrl+Alt+C"], 0;
    CutFrames, "anim.cut_frames", "Cortar grupo de cels / frames", Anim, ["Ctrl+Alt+X"], 0;
    PasteFrames, "anim.paste_frames", "Pegar grupo de cels / frames", Anim, ["Ctrl+Alt+V"], 0;
    PasteFramesInsert, "anim.paste_frames_insert", "Pegar grupo de cels (insertar)", Anim, ["Ctrl+Shift+Alt+V"], 0;
    AddMotionKey, "anim.motion_key", "Clave de movimiento en el cabezal", Anim, ["F8"], 0;
}

impl Action {
    pub fn info(self) -> &'static Info {
        &INFO[self as usize]
    }

    pub fn from_id(id: &str) -> Option<Action> {
        INFO.iter().find(|i| i.id == id).map(|i| i.action)
    }

    fn is_hold(self) -> bool {
        self.info().flags & HOLD != 0
    }

    fn works_typing(self) -> bool {
        self.info().flags & TYPING_OK != 0
    }
}

/// Tecla con modificadores. `ctrl` es Ctrl (Cmd en Mac), como `Modifiers::COMMAND`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Binding {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Binding {
    pub fn plain(key: Key) -> Self {
        Self { key, ctrl: false, shift: false, alt: false }
    }

    fn mods(&self) -> Modifiers {
        let mut m = Modifiers::NONE;
        if self.ctrl {
            m = m | Modifiers::COMMAND;
        }
        if self.shift {
            m = m | Modifiers::SHIFT;
        }
        if self.alt {
            m = m | Modifiers::ALT;
        }
        m
    }

    fn specificity(&self) -> u8 {
        self.ctrl as u8 + self.shift as u8 + self.alt as u8
    }

    /// `"Ctrl+Shift+S"`, `"F3"`, `"Ctrl+Plus"` (nombres de `egui::Key`).
    pub fn parse(text: &str) -> Option<Binding> {
        let mut b = Binding { key: Key::A, ctrl: false, shift: false, alt: false };
        let mut parts = text.split('+').peekable();
        // Un "+" suelto al final significaría la tecla "+": se escribe "Plus".
        let mut key = None;
        while let Some(p) = parts.next() {
            let p = p.trim();
            if parts.peek().is_some() {
                match p {
                    "Ctrl" => b.ctrl = true,
                    "Shift" => b.shift = true,
                    "Alt" => b.alt = true,
                    _ => return None,
                }
            } else {
                key = Key::from_name(p);
            }
        }
        b.key = key?;
        Some(b)
    }

    /// Texto del archivo (inverso de `parse`).
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        s.push_str(self.key.name());
        s
    }

    /// Texto para el usuario (menús y la ventana de atajos).
    pub fn label(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.shift {
            s.push_str("Mayús+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        s.push_str(key_label(self.key));
        s
    }

    /// No se puede asignar: Esc cancela en todas partes y el portapapeles es del sistema.
    pub fn is_reserved(&self) -> bool {
        self.key == Key::Escape || (self.ctrl && !self.alt && matches!(self.key, Key::C | Key::X | Key::V))
    }
}

fn key_label(key: Key) -> &'static str {
    match key {
        Key::Plus => "+",
        Key::Minus => "-",
        Key::Equals => "=",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Quote => "'",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::Delete => "Supr",
        Key::Backspace => "Retroceso",
        Key::Enter => "Intro",
        Key::Space => "Espacio",
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::PageUp => "Re Pág",
        Key::PageDown => "Av Pág",
        Key::Home => "Inicio",
        Key::End => "Fin",
        Key::Insert => "Insertar",
        other => other.name(),
    }
}

const SLOTS: usize = 2;
type Slots = [Option<Binding>; SLOTS];

fn default_slots(a: Action) -> Slots {
    let mut s: Slots = [None; SLOTS];
    for (i, d) in a.info().defaults.iter().take(SLOTS).enumerate() {
        s[i] = Binding::parse(d);
    }
    s
}

/// Asignaciones vigentes de todas las acciones.
#[derive(Clone, Debug, PartialEq)]
pub struct Keymap {
    slots: Vec<Slots>,
    /// (modificadores, tecla, acción) de más a menos específico; sin las acciones de "mantener".
    order: Vec<(Modifiers, Binding, Action)>,
}

impl Default for Keymap {
    fn default() -> Self {
        let mut k = Self { slots: INFO.iter().map(|i| default_slots(i.action)).collect(), order: Vec::new() };
        k.rebuild();
        k
    }
}

impl Keymap {
    fn rebuild(&mut self) {
        self.order.clear();
        for i in INFO {
            if i.action.is_hold() {
                continue;
            }
            for b in self.slots[i.action as usize].iter().flatten() {
                self.order.push((b.mods(), *b, i.action));
            }
        }
        self.order.sort_by_key(|(_, b, _)| std::cmp::Reverse(b.specificity()));
    }

    pub fn slots(&self, a: Action) -> Slots {
        self.slots[a as usize]
    }

    /// Texto de la primera asignación (para menús); vacío si no tiene.
    pub fn label(&self, a: Action) -> String {
        self.slots[a as usize].iter().flatten().next().map(Binding::label).unwrap_or_default()
    }

    /// Tecla de una acción "mantener pulsada".
    pub fn hold_key(&self, a: Action) -> Option<Key> {
        self.slots[a as usize].iter().flatten().next().map(|b| b.key)
    }

    /// ¿Qué acción usa ya esa asignación?
    pub fn owner_of(&self, b: &Binding) -> Option<Action> {
        INFO.iter().map(|i| i.action).find(|a| self.slots[*a as usize].iter().flatten().any(|x| x == b))
    }

    /// Asigna `b` al hueco `slot` de `a` (`None` lo vacía). Si otra acción la usaba, se la quita y la
    /// devuelve. `Err` si la tecla está reservada.
    pub fn set(&mut self, a: Action, slot: usize, b: Option<Binding>) -> Result<Option<Action>, &'static str> {
        if slot >= SLOTS {
            return Err("Hueco inválido");
        }
        let b = b.map(|b| if a.is_hold() { Binding::plain(b.key) } else { b });
        let mut taken = None;
        if let Some(b) = b {
            if b.is_reserved() {
                return Err("Esa tecla está reservada");
            }
            if let Some(o) = self.owner_of(&b) {
                if o != a || self.slots[a as usize][slot] != Some(b) {
                    taken = Some(o);
                }
                for s in self.slots[o as usize].iter_mut() {
                    if *s == Some(b) {
                        *s = None;
                    }
                }
            }
        }
        self.slots[a as usize][slot] = b;
        self.rebuild();
        Ok(taken.filter(|o| *o != a))
    }

    pub fn reset_action(&mut self, a: Action) {
        self.slots[a as usize] = default_slots(a);
        self.dedupe();
        self.rebuild();
    }

    pub fn reset_all(&mut self) {
        *self = Self::default();
    }

    pub fn is_default(&self, a: Action) -> bool {
        self.slots[a as usize] == default_slots(a)
    }

    /// Quita asignaciones repetidas (archivo editado a mano): se queda la de la acción anterior.
    fn dedupe(&mut self) {
        let mut seen: Vec<Binding> = Vec::new();
        for i in INFO {
            for s in self.slots[i.action as usize].iter_mut() {
                if let Some(b) = *s {
                    if seen.contains(&b) {
                        *s = None;
                    } else {
                        seen.push(b);
                    }
                }
            }
        }
    }

    /// Consume las teclas de este frame que coinciden con alguna asignación y las añade a `out`.
    /// `typing`: con foco en un campo de texto solo funcionan las acciones `TYPING_OK`.
    pub fn poll(&self, input: &mut egui::InputState, typing: bool, out: &mut Vec<Action>) {
        for (mods, b, a) in &self.order {
            if typing && !a.works_typing() {
                continue;
            }
            // egui admite Alt de más; una tecla sin Alt no debe dispararse con Alt pulsado.
            if !b.alt && input.modifiers.alt {
                continue;
            }
            if input.consume_key(*mods, b.key) {
                out.push(*a);
            }
        }
    }
}

/// Ajustes de control guardados: atajos y navegación.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Controls {
    pub keymap: Keymap,
    pub nav: Nav,
    /// Conjunto con nombre en uso; `None` = predeterminado (con o sin cambios sueltos).
    pub set: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct FileData {
    keys: BTreeMap<String, Vec<Option<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pan_damping: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wheel_speed: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    set: Option<String>,
}

fn read_bounded(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)?.take(MAX_FILE_BYTES).read_to_string(&mut text)?;
    Ok(text)
}

/// Escritura por archivo temporal: un corte a medias no deja el anterior roto.
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

impl Controls {
    pub fn from_json(text: &str) -> Self {
        let data: FileData = serde_json::from_str(text).unwrap_or_default();
        let mut c = Controls::default();
        for (id, slots) in &data.keys {
            let Some(a) = Action::from_id(id) else { continue };
            for (i, s) in slots.iter().take(SLOTS).enumerate() {
                c.keymap.slots[a as usize][i] = match s {
                    None => None,
                    Some(t) => match Binding::parse(t) {
                        Some(b) if !b.is_reserved() => Some(if a.is_hold() { Binding::plain(b.key) } else { b }),
                        _ => default_slots(a)[i],
                    },
                };
            }
        }
        c.keymap.dedupe();
        c.keymap.rebuild();
        c.set = data.set.as_deref().and_then(clean_set_name);
        c.nav = Nav { pan_damping: data.pan_damping.unwrap_or(Nav::default().pan_damping), wheel_speed: data.wheel_speed.unwrap_or(Nav::default().wheel_speed) }.sanitized();
        c
    }

    /// Solo lo que difiere de fábrica.
    pub fn to_json(&self) -> String {
        self.json(self.set.clone())
    }

    /// Contenido de un conjunto (para su archivo o para exportar): sin el nombre del conjunto activo.
    pub fn to_set_json(&self) -> String {
        self.json(None)
    }

    fn json(&self, set: Option<String>) -> String {
        let mut data = FileData { set, ..Default::default() };
        for i in INFO {
            if !self.keymap.is_default(i.action) {
                data.keys.insert(i.id.to_string(), self.keymap.slots(i.action).iter().map(|s| s.as_ref().map(Binding::to_text)).collect());
            }
        }
        let d = Nav::default();
        if self.nav.pan_damping != d.pan_damping {
            data.pan_damping = Some(self.nav.pan_damping);
        }
        if self.nav.wheel_speed != d.wheel_speed {
            data.wheel_speed = Some(self.nav.wheel_speed);
        }
        serde_json::to_string_pretty(&data).unwrap_or_default()
    }

    /// Mismos atajos y navegación, sin mirar a qué conjunto pertenecen.
    pub fn same_settings(&self, other: &Controls) -> bool {
        self.keymap == other.keymap && self.nav == other.nav
    }

    fn path() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("controls.json")
    }

    fn load_from(path: &Path) -> Self {
        read_bounded(path).map_or_else(|_| Self::default(), |t| Self::from_json(&t))
    }

    /// Lee los ajustes; archivo ausente o dañado = valores de fábrica.
    pub fn load() -> Self {
        let mut c = Self::load_from(&Self::path());
        // El conjunto pudo borrarse a mano: se conservan los atajos, sin nombre.
        if c.set.as_deref().is_some_and(|n| !SetStore::user().exists(n)) {
            c.set = None;
        }
        c
    }

    /// Guarda; con todo de fábrica borra el archivo en vez de dejar uno vacío.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if *self == Controls::default() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            };
        }
        write_atomic(path, &self.to_json())
    }
}

/// Máximo de conjuntos y largo de su nombre.
pub const MAX_SETS: usize = 64;
pub const MAX_SET_NAME: usize = 40;

/// Nombre válido como archivo (letras, números, espacio, `-` y `_`), o `None`.
pub fn clean_set_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    if name.is_empty() || name.chars().count() > MAX_SET_NAME || !name.chars().all(name_char) {
        return None;
    }
    let up = name.to_ascii_uppercase();
    let device = matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (up.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT")) && up.ends_with(|c: char| c.is_ascii_digit()));
    (!device).then(|| name.to_string())
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')
}

/// Conjuntos de atajos guardados: un archivo JSON por conjunto. Nada queda en memoria.
#[derive(Clone, Debug)]
pub struct SetStore {
    dir: PathBuf,
}

impl SetStore {
    pub fn user() -> Self {
        Self::at(crate::appearance::Appearance::config_path().with_file_name("atajos"))
    }

    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Archivo de los ajustes en uso, junto a la carpeta de conjuntos.
    pub fn active_file(&self) -> PathBuf {
        self.dir.with_file_name("controls.json")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }

    pub fn list(&self) -> Vec<String> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut names: Vec<String> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .filter_map(|p| p.file_stem().and_then(|s| s.to_str()).and_then(|s| clean_set_name(s).filter(|c| c == s)))
            .collect();
        names.sort_by_key(|n| n.to_lowercase());
        names.truncate(MAX_SETS);
        names
    }

    pub fn exists(&self, name: &str) -> bool {
        clean_set_name(name).is_some() && self.file(name).is_file()
    }

    /// Nombre ya usado, sin distinguir mayúsculas (así lo trata el sistema de archivos).
    fn taken(&self, name: &str) -> bool {
        let low = name.to_lowercase();
        self.list().iter().any(|n| n.to_lowercase() == low)
    }

    pub fn load(&self, name: &str) -> Result<Controls, String> {
        let name = clean_set_name(name).ok_or("Nombre de conjunto no válido")?;
        let text = read_bounded(&self.file(&name)).map_err(|e| e.to_string())?;
        let mut c = Controls::from_json(&text);
        c.set = Some(name);
        Ok(c)
    }

    /// Escribe (o sobrescribe) un conjunto.
    pub fn save(&self, name: &str, c: &Controls) -> Result<(), String> {
        let name = clean_set_name(name).ok_or("Nombre de conjunto no válido")?;
        write_atomic(&self.file(&name), &c.to_set_json())
    }

    /// Crea un conjunto nuevo; no pisa uno existente. Devuelve el nombre final.
    pub fn create(&self, raw: &str, c: &Controls) -> Result<String, String> {
        let name = clean_set_name(raw).ok_or_else(|| format!("Escribe un nombre (letras, números, espacio, - o _; máx. {MAX_SET_NAME})"))?;
        if self.taken(&name) {
            return Err(format!("Ya existe el conjunto «{name}»"));
        }
        if self.list().len() >= MAX_SETS {
            return Err(format!("Máximo {MAX_SETS} conjuntos"));
        }
        self.save(&name, c)?;
        Ok(name)
    }

    pub fn rename(&self, old: &str, raw: &str) -> Result<String, String> {
        if !self.exists(old) {
            return Err("Ese conjunto ya no existe".into());
        }
        let name = clean_set_name(raw).ok_or("Nombre de conjunto no válido")?;
        // Cambiar solo mayúsculas está permitido; chocar con otro conjunto, no.
        if name.to_lowercase() != old.to_lowercase() && self.taken(&name) {
            return Err(format!("Ya existe el conjunto «{name}»"));
        }
        std::fs::rename(self.file(old), self.file(&name)).map_err(|e| e.to_string())?;
        Ok(name)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        if !self.exists(name) {
            return Err("Ese conjunto ya no existe".into());
        }
        std::fs::remove_file(self.file(name)).map_err(|e| e.to_string())
    }

    /// Copia un archivo exportado como conjunto nuevo (si el nombre está usado, añade un número).
    /// Rechaza lo que no sea un archivo de atajos, en vez de crear un conjunto de fábrica por error.
    pub fn import(&self, path: &Path) -> Result<String, String> {
        let text = read_bounded(path).map_err(|e| e.to_string())?;
        serde_json::from_str::<FileData>(&text).map_err(|_| "No es un archivo de atajos de Oniri".to_string())?;
        let stem: String = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().chars().filter(|c| name_char(*c)).take(MAX_SET_NAME - 4).collect();
        let stem = stem.split_whitespace().collect::<Vec<_>>().join(" ");
        let base = clean_set_name(&stem).unwrap_or_else(|| "Importado".into());
        let name = std::iter::once(base.clone())
            .chain((2..=MAX_SETS + 1).map(|n| format!("{base} {n}")))
            .find(|n| !self.taken(n))
            .ok_or("No queda un nombre libre")?;
        self.create(&name, &Controls::from_json(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_order_matches_enum() {
        for (i, info) in INFO.iter().enumerate() {
            assert_eq!(info.action as usize, i, "{}", info.id);
        }
        let mut ids: Vec<_> = INFO.iter().map(|i| i.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), INFO.len(), "ids repetidos");
    }

    #[test]
    fn defaults_parse_and_do_not_collide() {
        let mut seen: Vec<(Binding, &str)> = Vec::new();
        for i in INFO {
            assert!(i.defaults.len() <= SLOTS, "{}", i.id);
            for d in i.defaults {
                let b = Binding::parse(d).unwrap_or_else(|| panic!("{} no se entiende: {d}", i.id));
                assert!(!b.is_reserved(), "{} usa una tecla reservada", i.id);
                assert_eq!(b.to_text(), *d, "formato canónico de {}", i.id);
                if let Some((_, other)) = seen.iter().find(|(x, _)| *x == b) {
                    panic!("{} y {} comparten {d}", i.id, other);
                }
                seen.push((b, i.id));
            }
        }
    }

    #[test]
    fn every_key_roundtrips() {
        for &k in Key::ALL {
            let b = Binding { key: k, ctrl: true, shift: true, alt: true };
            assert_eq!(Binding::parse(&b.to_text()), Some(b), "{k:?}");
            assert!(!Binding::plain(k).label().is_empty());
        }
    }

    #[test]
    fn parse_rejects_garbage() {
        for t in ["", "+", "Ctrl+", "Hyper+A", "Ctrl+Nope", "A+B"] {
            assert_eq!(Binding::parse(t), None, "{t:?}");
        }
    }

    #[test]
    fn more_specific_bindings_come_first() {
        let k = Keymap::default();
        let pos = |a: Action, key: Key| k.order.iter().position(|(_, b, x)| *x == a && b.key == key).unwrap();
        assert!(pos(Action::SaveAs, Key::S) < pos(Action::Save, Key::S));
        assert!(pos(Action::Redo, Key::Z) < pos(Action::Undo, Key::Z));
        assert!(pos(Action::ToolGradient, Key::G) < pos(Action::ToolFill, Key::G));
        assert!(pos(Action::MergeVisibleNew, Key::E) < pos(Action::MergeVisible, Key::E));
        // "Mantener" no entra en la lista de pulsaciones.
        assert!(k.order.iter().all(|(_, _, a)| *a != Action::HandHold));
        assert_eq!(k.hold_key(Action::HandHold), Some(Key::Space));
    }

    #[test]
    fn set_takes_key_from_previous_owner() {
        let mut k = Keymap::default();
        let b = Binding::parse("Ctrl+S").unwrap();
        let taken = k.set(Action::ToolBrush, 1, Some(b)).unwrap();
        assert_eq!(taken, Some(Action::Save));
        assert_eq!(k.owner_of(&b), Some(Action::ToolBrush));
        assert_eq!(k.slots(Action::Save), [None, None]);
        // Reasignar lo mismo al mismo hueco no se roba a sí misma.
        assert_eq!(k.set(Action::ToolBrush, 1, Some(b)).unwrap(), None);
        k.reset_all();
        assert_eq!(k, Keymap::default());
    }

    #[test]
    fn reserved_keys_are_refused() {
        let mut k = Keymap::default();
        assert!(k.set(Action::ToolBrush, 0, Binding::parse("Escape")).is_err());
        assert!(k.set(Action::ToolBrush, 0, Binding::parse("Ctrl+V")).is_err());
        assert!(k.set(Action::ToolBrush, 2, None).is_err());
        assert_eq!(k, Keymap::default());
    }

    #[test]
    fn hold_action_ignores_modifiers() {
        let mut k = Keymap::default();
        k.set(Action::HandHold, 0, Binding::parse("Ctrl+K")).unwrap();
        assert_eq!(k.slots(Action::HandHold)[0], Some(Binding::plain(Key::K)));
    }

    #[test]
    fn file_stores_only_changes() {
        let mut c = Controls::default();
        let empty = c.to_json();
        assert!(!empty.contains("tool.") && !empty.contains("pan_damping") && !empty.contains("wheel_speed"), "{empty}");
        c.keymap.set(Action::ToolBrush, 0, Binding::parse("Ctrl+B")).unwrap();
        c.nav.pan_damping = 0.8;
        let text = c.to_json();
        assert!(text.contains("tool.brush") && !text.contains("tool.eraser"), "{text}");
        assert_eq!(Controls::from_json(&text), c);
    }

    #[test]
    fn damaged_or_hostile_files_fall_back_to_defaults() {
        assert_eq!(Controls::from_json("no es json"), Controls::default());
        assert_eq!(Controls::from_json(""), Controls::default());
        let c = Controls::from_json(
            r#"{"keys":{"tool.brush":["Ctrl+V","Hyper+Q"],"nope":["A"],"tool.eraser":["B"]},"pan_damping":0.25}"#,
        );
        // Reservada y no entendida: vuelven a fábrica. "B" ya era del pincel: la goma pierde la repetida.
        assert_eq!(c.keymap.slots(Action::ToolBrush), default_slots(Action::ToolBrush));
        assert_eq!(c.keymap.slots(Action::ToolEraser)[0], None);
        assert_eq!(c.nav.pan_damping, 0.25);
        // Un tipo equivocado en el archivo = todo de fábrica (nunca un estado a medias).
        let bad = r#"{"keys":{"tool.brush":["Ctrl+B"]},"pan_damping":"x"}"#;
        assert_eq!(Controls::from_json(bad), Controls::default());
        let c = Controls::from_json(r#"{"pan_damping":99.0,"wheel_speed":-3.0}"#);
        assert!(c.nav.pan_damping <= 1.0 && c.nav.wheel_speed > 0.0);
        assert_eq!(Controls::from_json(r#"{"pan_damping":NaN}"#), Controls::default());
    }

    #[test]
    fn default_controls_leave_no_file_content() {
        let path = std::env::temp_dir().join(format!("oniri_controls_{}.json", std::process::id()));
        std::fs::write(&path, Controls::default().to_json()).unwrap();
        assert_eq!(Controls::load_from(&path), Controls::default());
        let _ = std::fs::remove_file(&path);
        assert_eq!(Controls::load_from(&path), Controls::default());
    }

    fn temp_store(tag: &str) -> SetStore {
        let dir = std::env::temp_dir().join(format!("oniri_sets_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        SetStore::at(dir)
    }

    #[test]
    fn set_names_are_safe_file_names() {
        assert_eq!(clean_set_name("  Mi cómic_2 "), Some("Mi cómic_2".into()));
        for bad in ["", "   ", "a/b", "..", "a.json", "con", "LPT1", "x\\y", &"a".repeat(MAX_SET_NAME + 1)] {
            assert_eq!(clean_set_name(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn sets_are_created_loaded_renamed_and_deleted() {
        let store = temp_store("crud");
        assert!(store.list().is_empty());
        let mut c = Controls::default();
        c.keymap.set(Action::ToolBrush, 0, Binding::parse("K")).unwrap();
        c.nav.wheel_speed = 2.0;
        assert_eq!(store.create("Dibujo", &c).unwrap(), "Dibujo");
        assert!(store.create("dibujo", &c).is_err(), "no pisa uno existente");
        // De fábrica también se puede guardar como conjunto.
        store.create("Base", &Controls::default()).unwrap();
        assert_eq!(store.list(), ["Base", "Dibujo"]);

        let back = store.load("Dibujo").unwrap();
        assert!(back.same_settings(&c));
        assert_eq!(back.set.as_deref(), Some("Dibujo"));
        // El archivo activo recuerda el conjunto; el del conjunto no se nombra a sí mismo.
        assert_eq!(Controls::from_json(&back.to_json()), back);
        assert!(!back.to_set_json().contains("Dibujo"));

        assert!(store.rename("Dibujo", "Base").is_err());
        assert_eq!(store.rename("Dibujo", "Tinta").unwrap(), "Tinta");
        assert!(store.load("Tinta").unwrap().same_settings(&c));
        store.delete("Tinta").unwrap();
        assert!(store.delete("Tinta").is_err());
        assert_eq!(store.list(), ["Base"]);
        let _ = std::fs::remove_dir_all(&store.dir);
    }

    #[test]
    fn export_file_imports_as_a_new_set() {
        let store = temp_store("import");
        let mut c = Controls::default();
        c.keymap.set(Action::ToolHand, 0, Binding::parse("K")).unwrap();
        std::fs::create_dir_all(&store.dir).unwrap();
        let file = store.dir.join("Mesa (casa).oniriatajos");
        std::fs::write(&file, c.to_set_json()).unwrap();
        let a = store.import(&file).unwrap();
        assert_eq!(a, "Mesa casa");
        assert!(store.load(&a).unwrap().same_settings(&c));
        assert_eq!(store.import(&file).unwrap(), "Mesa casa 2");
        std::fs::write(&file, "no soy json").unwrap();
        assert!(store.import(&file).is_err());
        assert_eq!(store.list().len(), 2);
        let _ = std::fs::remove_dir_all(&store.dir);
    }

    #[test]
    fn clear_cel_binds_delete_and_backspace() {
        let km = Keymap::default();
        assert_eq!(km.label(Action::ClearCel), "Supr");
        let poll_one = |key: Key, modifiers: Modifiers| {
            let mut input = egui::InputState::default();
            input.modifiers = modifiers;
            input.events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            });
            let mut out = Vec::new();
            km.poll(&mut input, false, &mut out);
            out
        };
        assert_eq!(poll_one(Key::Delete, Modifiers::NONE), vec![Action::ClearCel]);
        assert_eq!(poll_one(Key::Backspace, Modifiers::NONE), vec![Action::ClearCel]);
        assert_eq!(poll_one(Key::Delete, Modifiers::ALT), vec![Action::FillColor]);
        assert_eq!(poll_one(Key::Backspace, Modifiers::ALT), vec![Action::FillColor]);
    }
}
