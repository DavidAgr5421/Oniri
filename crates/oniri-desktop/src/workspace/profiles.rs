//! Espacios de trabajo: disposiciones con nombre, como en Adobe (Esencial, Clásico…) y en Clip
//! Studio (Ventana › Espacio de trabajo). Cada uno recuerda los cambios que se le hacen
//! (`layout`) y conserva la versión guardada (`saved`) a la que vuelve "Restablecer".
//! Persisten en `%APPDATA%\Oniri\workspaces.json`; se exportan sueltos como `.oniriworkspace`.

use super::{Arrangement, Column, Group, PanelKind, COLUMN_MAX_W, COLUMN_MIN_W};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use PanelKind::{Color, Layers, Subtools, Timeline, ToolProps};

pub const DEFAULT_NAME: &str = "Esencial";
const MAX_NAME: usize = 40;

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    /// Disposición en uso (con los cambios del usuario).
    pub layout: Arrangement,
    /// Versión a la que vuelve "Restablecer".
    pub saved: Arrangement,
    /// De fábrica: no se renombra, ni se borra, ni se sobrescribe su versión guardada.
    #[serde(skip)]
    pub builtin: bool,
}

impl Profile {
    fn new(name: String, layout: Arrangement) -> Profile {
        Profile { name, saved: layout.clone(), layout, builtin: false }
    }

    pub fn modified(&self) -> bool {
        self.layout != self.saved
    }
}

fn column(width: f32, groups: Vec<Group>) -> Column {
    Column::new(width, groups)
}

fn group(tabs: &[PanelKind], weight: f32) -> Group {
    Group::new(tabs, weight)
}

/// Espacios de fábrica: (nombre, descripción, disposición).
pub fn builtins() -> Vec<(&'static str, &'static str, Arrangement)> {
    let base = Arrangement::default;
    let mut list = vec![
        (
            DEFAULT_NAME,
            "Disposición de estudio: subherramientas y color a la izquierda, propiedades y capas a la derecha, línea de tiempo abajo",
            Arrangement {
                left: vec![column(220.0, vec![group(&[Subtools], 0.60), group(&[Color], 0.40)])],
                right: vec![column(260.0, vec![group(&[ToolProps], 0.50), group(&[Layers], 0.50)])],
                bottom: vec![group(&[Timeline], 1.0)],
                bottom_height: 155.0,
                ..base()
            },
        ),
        (
            "Ilustrador",
            "Color grande a mano y sin línea de tiempo: más lienzo para dibujar",
            Arrangement {
                left: vec![column(270.0, vec![group(&[Color], 0.46), group(&[Subtools], 0.30), group(&[ToolProps], 0.24)])],
                right: vec![column(240.0, vec![group(&[Layers], 1.0)])],
                ..base()
            },
        ),
        (
            "Profesional",
            "Todo a la vista: dos columnas a la derecha, capas altas y línea de tiempo",
            Arrangement {
                left: vec![column(240.0, vec![group(&[Subtools], 0.55), group(&[Color], 0.45)])],
                right: vec![column(260.0, vec![group(&[Layers], 1.0)]), column(250.0, vec![group(&[ToolProps], 1.0)])],
                bottom: vec![group(&[Timeline], 1.0)],
                bottom_height: 170.0,
                ..base()
            },
        ),
        (
            "Clásico",
            "Riel de herramientas a la izquierda y todos los paneles apilados a la derecha",
            Arrangement {
                right: vec![column(290.0, vec![group(&[Color], 0.34), group(&[Subtools, ToolProps], 0.32), group(&[Layers], 0.34)])],
                ..base()
            },
        ),
        (
            "Animación",
            "Línea de tiempo amplia con la misma disposición ergonómica de estudio",
            Arrangement {
                left: vec![column(220.0, vec![group(&[Subtools], 0.60), group(&[Color], 0.40)])],
                right: vec![column(260.0, vec![group(&[ToolProps], 0.48), group(&[Layers], 0.52)])],
                bottom: vec![group(&[Timeline], 1.0)],
                bottom_height: 220.0,
                ..base()
            },
        ),
        (
            "Enfoque",
            "Solo el lienzo: los paneles quedan plegados como iconos",
            Arrangement {
                left: vec![Column { iconized: true, ..column(260.0, vec![group(&[Subtools], 0.4), group(&[ToolProps], 0.3), group(&[Color], 0.3)]) }],
                right: vec![Column { iconized: true, ..column(260.0, vec![group(&[Layers], 1.0)]) }],
                command_bar: false,
                status_bar: false,
                ..base()
            },
        ),
    ];
    for (_, _, a) in &mut list {
        a.sanitize();
    }
    list
}

pub fn builtin_hint(name: &str) -> Option<&'static str> {
    builtins().into_iter().find(|b| b.0 == name).map(|b| b.1)
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspaces {
    pub active: String,
    /// Bloquea mover, redimensionar y cerrar paneles.
    pub locked: bool,
    pub profiles: Vec<Profile>,
}

impl Default for Workspaces {
    fn default() -> Self {
        let mut w = Workspaces { active: DEFAULT_NAME.into(), locked: false, profiles: Vec::new() };
        w.sanitize();
        w
    }
}

impl Workspaces {
    pub fn config_path() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("workspaces.json")
    }

    /// Carga los espacios guardados. Sin archivo, parte de fábrica heredando los tamaños y lados
    /// que antes vivían en `appearance.json`.
    pub fn load() -> Workspaces {
        let path = Self::config_path();
        if path.exists() {
            return Self::load_from(&path).unwrap_or_default();
        }
        let mut w = Workspaces::default();
        if let Ok(text) = std::fs::read_to_string(crate::appearance::Appearance::config_path()) {
            w.adopt_legacy(&text);
        }
        w
    }

    pub fn load_from(path: &Path) -> Result<Workspaces, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut w: Workspaces = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        w.sanitize();
        Ok(w)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        write_json(path, self)
    }

    fn adopt_legacy(&mut self, appearance_json: &str) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(appearance_json) else { return };
        let l = &v["layout"];
        let num = |k: &str| l[k].as_f64().map(|v| v as f32);
        let flag = |k: &str| l[k].as_bool();
        let a = &mut self.current_mut().layout;
        if let (Some(w), Some(c)) = (num("left_dock_width"), a.left.first_mut()) {
            c.width = w.clamp(COLUMN_MIN_W, COLUMN_MAX_W);
        }
        if let (Some(w), Some(c)) = (num("right_panel_width"), a.right.first_mut()) {
            c.width = w.clamp(COLUMN_MIN_W, COLUMN_MAX_W);
        }
        if let Some(h) = num("timeline_height") {
            a.bottom_height = h;
        }
        for (key, panels) in [
            ("show_left_dock", &[Subtools, ToolProps, Color][..]),
            ("show_layers", &[Layers][..]),
            ("show_timeline", &[Timeline][..]),
        ] {
            if flag(key) == Some(false) {
                panels.iter().for_each(|p| a.close(*p));
            }
        }
        if flag("swap_side_panels") == Some(true) {
            a.swap_sides();
        }
        a.rail_right = flag("rail_on_right").unwrap_or(a.rail_right);
        a.command_bar = flag("show_command_bar").unwrap_or(a.command_bar);
        a.status_bar = flag("show_status_bar").unwrap_or(a.status_bar);
        a.sanitize();
    }

    /// Los de fábrica van primero y siempre están; su versión guardada es la del programa.
    pub fn sanitize(&mut self) {
        let mut stored = std::mem::take(&mut self.profiles);
        for (name, _, factory) in builtins() {
            let layout = match stored.iter().position(|p| p.name == name) {
                Some(i) => stored.remove(i).layout,
                None => factory.clone(),
            };
            self.profiles.push(Profile { name: name.into(), layout, saved: factory, builtin: true });
        }
        for mut p in stored {
            p.builtin = false;
            p.name = self.unique_name(&p.name, None);
            self.profiles.push(p);
        }
        for p in &mut self.profiles {
            p.layout.sanitize();
            p.saved.sanitize();
        }
        if self.index_of(&self.active).is_none() {
            self.active = DEFAULT_NAME.into();
        }
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.profiles.iter().position(|p| p.name == name)
    }

    fn active_index(&self) -> usize {
        self.index_of(&self.active).unwrap_or(0)
    }

    pub fn current(&self) -> &Profile {
        &self.profiles[self.active_index()]
    }

    pub fn current_mut(&mut self) -> &mut Profile {
        let i = self.active_index();
        &mut self.profiles[i]
    }

    pub fn switch(&mut self, name: &str) -> bool {
        if self.active == name || self.index_of(name).is_none() {
            return false;
        }
        self.active = name.to_string();
        true
    }

    /// Nombre válido y sin repetir (sin distinguir mayúsculas); `skip` es el que se está renombrando.
    pub fn unique_name(&self, wanted: &str, skip: Option<usize>) -> String {
        let base: String = wanted.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
        let base = if base.is_empty() { "Mi espacio".to_string() } else { base };
        let taken = |n: &str| self.profiles.iter().enumerate().any(|(i, p)| Some(i) != skip && p.name.to_lowercase() == n.to_lowercase());
        let mut name = base.clone();
        let mut k = 2;
        while taken(&name) {
            name = format!("{base} {k}");
            k += 1;
        }
        name
    }

    /// Crea un espacio con la disposición actual y lo activa. Devuelve el nombre asignado.
    pub fn create(&mut self, name: &str) -> String {
        let name = self.unique_name(name, None);
        let layout = self.current().layout.clone();
        self.profiles.push(Profile::new(name.clone(), layout));
        self.active = name.clone();
        name
    }

    /// Copia de un espacio cualquiera, sin cambiar el activo.
    pub fn duplicate(&mut self, name: &str) -> Option<String> {
        let layout = self.profiles[self.index_of(name)?].layout.clone();
        let copy = self.unique_name(&format!("{name} (copia)"), None);
        self.profiles.push(Profile::new(copy.clone(), layout));
        Some(copy)
    }

    pub fn rename(&mut self, name: &str, new: &str) -> Option<String> {
        let i = self.index_of(name).filter(|&i| !self.profiles[i].builtin)?;
        if new.trim().is_empty() {
            return None;
        }
        let new = self.unique_name(new, Some(i));
        if self.active == name {
            self.active = new.clone();
        }
        self.profiles[i].name = new.clone();
        Some(new)
    }

    /// Borra un espacio propio. Si era el activo, vuelve al de fábrica.
    pub fn delete(&mut self, name: &str) -> bool {
        let Some(i) = self.index_of(name).filter(|&i| !self.profiles[i].builtin) else { return false };
        self.profiles.remove(i);
        if self.active == name {
            self.active = DEFAULT_NAME.into();
        }
        true
    }

    /// Fija la disposición actual como la guardada del espacio activo (solo en los propios).
    pub fn store(&mut self) -> bool {
        let p = self.current_mut();
        if p.builtin {
            return false;
        }
        p.saved = p.layout.clone();
        true
    }

    /// Devuelve el espacio activo a su versión guardada.
    pub fn reset(&mut self) {
        let p = self.current_mut();
        p.layout = p.saved.clone();
    }

    pub fn export(&self, name: &str, path: &Path) -> Result<(), String> {
        let i = self.index_of(name).ok_or("No existe ese espacio de trabajo")?;
        let p = &self.profiles[i];
        write_json(path, &Profile::new(p.name.clone(), p.layout.clone()))
    }

    /// Añade el espacio de un archivo y lo activa.
    pub fn import(&mut self, path: &Path) -> Result<String, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        if v.get("name").is_none() || v.get("layout").is_none() {
            return Err("El archivo no es un espacio de trabajo de Oniri".into());
        }
        let mut p: Profile = serde_json::from_value(v).map_err(|e| e.to_string())?;
        p.layout.sanitize();
        let name = self.unique_name(&p.name, None);
        self.profiles.push(Profile::new(name.clone(), p.layout));
        self.active = name.clone();
        Ok(name)
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("oniri-ws-{}-{name}", std::process::id()))
    }

    #[test]
    fn factory_profiles_have_each_panel_at_most_once() {
        let w = Workspaces::default();
        assert_eq!(w.active, DEFAULT_NAME);
        assert_eq!(w.profiles.len(), builtins().len());
        for p in &w.profiles {
            let tabs: Vec<_> = p.layout.groups().flat_map(|g| g.tabs.clone()).collect();
            let set: std::collections::HashSet<_> = tabs.iter().collect();
            assert_eq!(tabs.len(), set.len(), "{}", p.name);
            assert!(p.builtin && !p.modified());
        }
    }

    #[test]
    fn create_rename_delete_and_protect_factory() {
        let mut w = Workspaces::default();
        assert_eq!(w.create("  Mío "), "Mío");
        assert_eq!(w.create("mío"), "mío 2");
        assert_eq!(w.rename("mío 2", "MÍO"), Some("MÍO 2".into()));
        assert_eq!(w.active, "MÍO 2");
        assert!(w.rename(DEFAULT_NAME, "Otro").is_none() && !w.delete(DEFAULT_NAME));
        assert!(w.rename("Mío", "   ").is_none());
        assert!(w.delete("MÍO 2"));
        assert_eq!(w.active, DEFAULT_NAME);
        assert!(!w.store(), "el de fábrica no se sobrescribe");
    }

    #[test]
    fn each_profile_keeps_its_changes_until_reset() {
        let mut w = Workspaces::default();
        w.current_mut().layout.close(Timeline);
        assert!(w.switch("Clásico"));
        assert!(w.switch(DEFAULT_NAME));
        assert!(w.current().modified() && !w.current().layout.contains(Timeline));
        w.reset();
        assert!(w.current().layout.contains(Timeline));

        w.create("Propio");
        w.current_mut().layout.close(Color);
        assert!(w.store());
        w.current_mut().layout.close(Layers);
        w.reset();
        assert!(!w.current().layout.contains(Color) && w.current().layout.contains(Layers));
    }

    #[test]
    fn save_load_export_import_roundtrip() {
        let (all, one) = (temp("all.json"), temp("one.oniriworkspace"));
        let mut w = Workspaces::default();
        w.current_mut().layout.rail_right = true;
        w.create("Viaje");
        w.locked = true;
        w.save_to(&all).unwrap();
        assert_eq!(Workspaces::load_from(&all).unwrap(), w);
        w.export("Viaje", &one).unwrap();
        assert_eq!(w.import(&one).unwrap(), "Viaje 2");
        assert!(w.current().layout.rail_right && !w.current().builtin);
        std::fs::write(&one, "{\"otra\": 1}").unwrap();
        assert!(w.import(&one).is_err());
        let _ = (std::fs::remove_file(all), std::fs::remove_file(one));
    }

    #[test]
    fn inherits_the_old_appearance_layout() {
        let mut w = Workspaces::default();
        w.adopt_legacy(r#"{"layout":{"left_dock_width":320.0,"right_panel_width":9000.0,"timeline_height":240.0,"swap_side_panels":true,"show_timeline":false,"rail_on_right":true,"show_status_bar":false}}"#);
        let a = &w.current().layout;
        assert_eq!((a.right[0].width, a.left[0].width), (320.0, COLUMN_MAX_W));
        assert!(a.right[0].groups.iter().any(|g| g.tabs.contains(&Subtools)));
        assert!(!a.contains(Timeline) && a.rail_right && !a.status_bar && a.command_bar);
    }
}
