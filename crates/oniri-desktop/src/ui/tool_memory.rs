//! Memoria de herramientas: cada subherramienta de pincel conserva sus ajustes (tamaño, opacidad,
//! punta…) y cada herramienta recuerda la última subherramienta usada, también entre sesiones
//! (`%APPDATA%\Oniri\tools.json`).

use super::prelude::*;
use crate::brush::BrushGroup;
use crate::brush_engine::decoration::DecoPreset;
use crate::brush_engine::presets::params_for;
use crate::brush_engine::BrushParams;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const AUTOSAVE: Duration = Duration::from_millis(900);
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// Mismo tope que el botón "+ punta".
const MAX_TIPS: usize = 6;

/// Herramientas del riel que pintan con un pincel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Family {
    Pen,
    Pencil,
    Brush,
    Decoration,
    Eraser,
}

impl Family {
    pub const ALL: [Family; 5] = [Self::Pen, Self::Pencil, Self::Brush, Self::Decoration, Self::Eraser];

    pub fn of(p: BrushPreset) -> Self {
        match p.group() {
            BrushGroup::Pluma => Self::Pen,
            BrushGroup::Lapiz => Self::Pencil,
            BrushGroup::Acuarela | BrushGroup::Tinta | BrushGroup::Aerografo | BrushGroup::Gruesa => Self::Brush,
            BrushGroup::Decoracion => Self::Decoration,
            BrushGroup::Goma => Self::Eraser,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    fn initial(self) -> BrushPreset {
        match self {
            Self::Pen => BrushPreset::GPen,
            Self::Pencil => BrushPreset::PencilCsp,
            Self::Brush => BrushPreset::Airbrush,
            Self::Decoration => BrushPreset::Deco(DecoPreset::Sparkles),
            Self::Eraser => BrushPreset::HardEraser,
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct FileData {
    current: Option<serde_json::Value>,
    last: Vec<serde_json::Value>,
    /// Pares (preset, parámetros); se leen uno a uno para que uno inválido no tire el resto.
    presets: Vec<(serde_json::Value, serde_json::Value)>,
}

pub(crate) struct ToolMemory {
    params: HashMap<BrushPreset, BrushParams>,
    last: [BrushPreset; 5],
    current: BrushPreset,
    /// `None` = no se guarda (pruebas y benchmark).
    path: Option<PathBuf>,
    changed: Option<Instant>,
}

impl Default for ToolMemory {
    fn default() -> Self {
        Self { params: HashMap::new(), last: Family::ALL.map(Family::initial), current: BrushPreset::GPen, path: None, changed: None }
    }
}

fn sanitize(p: &mut BrushParams) -> bool {
    if p.tip.tips.is_empty() {
        return false;
    }
    p.tip.tips.truncate(MAX_TIPS);
    p.size = p.size.clamp(1.0, 200.0);
    p.opacity = p.opacity.clamp(0.01, 1.0);
    p.flow = p.flow.clamp(0.01, 1.0);
    for e in [&mut p.size_fx, &mut p.flow_fx, &mut p.opacity_fx, &mut p.thickness_fx, &mut p.texture_fx, &mut p.spray_density_fx] {
        for c in [&mut e.pressure, &mut e.tilt, &mut e.velocity].into_iter().flatten() {
            c.sanitize();
        }
    }
    true
}

impl ToolMemory {
    /// Ajustes guardados de `p`, o los de fábrica.
    pub fn settings(&self, p: BrushPreset) -> BrushSettings {
        BrushSettings { preset: p, params: self.params.get(&p).cloned().unwrap_or_else(|| params_for(p)) }
    }

    pub fn size_of(&self, p: BrushPreset) -> f32 {
        self.params.get(&p).map_or_else(|| params_for(p).size, |s| s.size)
    }

    pub fn last(&self, f: Family) -> BrushPreset {
        self.last[f.index()]
    }

    /// Anota el pincel en uso. Solo marca cambios si algo difiere de lo recordado.
    pub fn remember(&mut self, s: &BrushSettings) {
        let f = Family::of(s.preset).index();
        let same = self.current == s.preset && self.last[f] == s.preset && self.params.get(&s.preset) == Some(&s.params);
        if same {
            return;
        }
        self.current = s.preset;
        self.last[f] = s.preset;
        self.params.insert(s.preset, s.params.clone());
        self.changed = Some(Instant::now());
    }

    fn from_json(text: &str) -> Self {
        let data: FileData = serde_json::from_str(text).unwrap_or_default();
        let mut m = Self::default();
        for (k, v) in data.presets {
            let (Ok(k), Ok(mut v)) = (serde_json::from_value::<BrushPreset>(k), serde_json::from_value::<BrushParams>(v)) else { continue };
            if sanitize(&mut v) {
                m.params.insert(k, v);
            }
        }
        for p in data.last.into_iter().filter_map(|v| serde_json::from_value::<BrushPreset>(v).ok()) {
            m.last[Family::of(p).index()] = p;
        }
        if let Some(p) = data.current.and_then(|v| serde_json::from_value(v).ok()) {
            m.current = p;
        }
        m
    }

    fn to_json(&self) -> Result<String, String> {
        let value = |p: &BrushPreset| serde_json::to_value(p).map_err(|e| e.to_string());
        let mut presets = Vec::with_capacity(self.params.len());
        for (k, v) in &self.params {
            presets.push((value(k)?, serde_json::to_value(v).map_err(|e| e.to_string())?));
        }
        let data = FileData { current: Some(value(&self.current)?), last: self.last.iter().map(value).collect::<Result<_, _>>()?, presets };
        serde_json::to_string(&data).map_err(|e| e.to_string())
    }

    /// Lee la memoria de `path`; archivo ausente, enorme o corrupto = de fábrica.
    pub fn load(path: PathBuf) -> Self {
        use std::io::Read;
        let read = |path: &Path| -> std::io::Result<String> {
            let mut text = String::new();
            std::fs::File::open(path)?.take(MAX_FILE_BYTES).read_to_string(&mut text)?;
            Ok(text)
        };
        let mut m = read(&path).map_or_else(|_| Self::default(), |t| Self::from_json(&t));
        m.path = Some(path);
        m
    }

    pub fn default_path() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("tools.json")
    }

    pub fn save(&mut self) -> Result<(), String> {
        self.changed = None;
        let Some(path) = &self.path else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json()?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }
}

impl OniriApp {
    /// Restaura la memoria guardada y el último pincel usado.
    pub(crate) fn load_tool_memory(&mut self, path: PathBuf) {
        self.ui.tools = ToolMemory::load(path);
        self.brush_settings = self.ui.tools.settings(self.ui.tools.current);
        self.tool_mode = if self.brush_settings.preset.is_eraser() { ToolMode::Eraser } else { ToolMode::Brush };
        self.follow_dock_group();
    }

    /// Única vía para cambiar de subherramienta de pincel: guarda los ajustes de la que se deja y
    /// recupera los de la nueva.
    pub(crate) fn set_preset(&mut self, p: BrushPreset) {
        if p != self.brush_settings.preset {
            self.ui.tools.remember(&self.brush_settings);
            self.brush_settings = self.ui.tools.settings(p);
        }
        self.tool_mode = if p.is_eraser() { ToolMode::Eraser } else { ToolMode::Brush };
        self.follow_dock_group();
    }

    /// Activa una herramienta de pincel con la última subherramienta que se usó en ella.
    pub(crate) fn select_family(&mut self, f: Family) {
        let current = self.brush_settings.preset;
        let p = if Family::of(current) == f { current } else { self.ui.tools.last(f) };
        self.set_preset(p);
    }

    /// Devuelve la subherramienta actual a sus valores de fábrica.
    pub(crate) fn reset_preset(&mut self) {
        self.brush_settings = BrushSettings::from_preset(self.brush_settings.preset);
    }

    /// Recoge los cambios del fotograma y guarda en disco tras una pausa.
    pub(crate) fn tool_memory_tick(&mut self, ctx: &egui::Context) {
        // El benchmark y un trazo en curso no cambian preferencias.
        if self.doc.is_stroking() {
            return;
        }
        self.ui.tools.remember(&self.brush_settings);
        let Some(t) = self.ui.tools.changed else { return };
        let el = t.elapsed();
        if el >= AUTOSAVE {
            self.save_tool_memory();
        } else {
            ctx.request_repaint_after(AUTOSAVE - el + Duration::from_millis(20));
        }
    }

    pub(crate) fn save_tool_memory(&mut self) {
        if let Err(e) = self.ui.tools.save() {
            self.status_msg = format!("No se pudieron guardar los ajustes de herramientas: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> OniriApp {
        OniriApp::new(None, crate::appearance::Appearance::default())
    }

    #[test]
    fn each_tool_keeps_its_subtool_and_settings() {
        use crate::ui::rail::RailTool;
        let mut a = app();
        a.set_preset(BrushPreset::MaruPen);
        a.brush_settings.size = 33.0;
        a.select_tool(RailTool::Eraser); // Borrador
        assert_eq!((a.brush_settings.preset, a.tool_mode), (BrushPreset::HardEraser, ToolMode::Eraser));
        a.set_preset(BrushPreset::SoftEraser);
        a.brush_settings.size = 77.0;
        a.select_tool(RailTool::Brush); // Pincel
        a.set_preset(BrushPreset::OilPaint);
        a.brush_settings.opacity = 0.4;
        a.select_tool(RailTool::Pencil); // Lápiz
        a.set_preset(BrushPreset::Charcoal);
        a.brush_settings.size = 24.0;
        a.select_tool(RailTool::Decoration); // Decoración
        a.select_tool(RailTool::Pen); // Pluma
        assert_eq!((a.brush_settings.preset, a.brush_settings.size), (BrushPreset::MaruPen, 33.0));
        a.select_tool(RailTool::Pencil);
        assert_eq!((a.brush_settings.preset, a.brush_settings.size), (BrushPreset::Charcoal, 24.0));
        a.select_tool(RailTool::Eraser);
        assert_eq!((a.brush_settings.preset, a.brush_settings.size), (BrushPreset::SoftEraser, 77.0));
        a.select_tool(RailTool::Brush);
        assert_eq!((a.brush_settings.preset, a.brush_settings.opacity), (BrushPreset::OilPaint, 0.4));
        // Cambiar de subherramienta dentro de la misma herramienta tampoco pierde nada.
        a.set_preset(BrushPreset::Airbrush);
        a.set_preset(BrushPreset::OilPaint);
        assert_eq!(a.brush_settings.opacity, 0.4);
        a.reset_preset();
        assert_eq!(a.brush_settings.opacity, params_for(BrushPreset::OilPaint).opacity);
    }

    #[test]
    fn memory_survives_a_restart() {
        let dir = std::env::temp_dir().join(format!("oniri_tools_{}", std::process::id()));
        let path = dir.join("tools.json");
        let mut a = app();
        a.load_tool_memory(path.clone());
        a.set_preset(BrushPreset::Deco(DecoPreset::Sparkles));
        a.brush_settings.size = 51.0;
        a.set_preset(BrushPreset::KneadedEraser);
        a.brush_settings.size = 12.0;
        a.ui.tools.remember(&a.brush_settings);
        a.save_tool_memory();

        let mut b = app();
        b.load_tool_memory(path);
        assert_eq!((b.brush_settings.preset, b.brush_settings.size, b.tool_mode), (BrushPreset::KneadedEraser, 12.0, ToolMode::Eraser));
        b.select_family(Family::Decoration);
        assert_eq!(b.brush_settings.size, 51.0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn corrupt_entries_are_skipped() {
        assert!(ToolMemory::from_json("basura").params.is_empty());
        let mut m = ToolMemory::default();
        m.remember(&BrushSettings::from_preset(BrushPreset::GPen));
        let text = m.to_json().unwrap().replace("\"presets\":[", "\"presets\":[[\"NoExiste\",{}],");
        let back = ToolMemory::from_json(&text);
        assert_eq!(back.params.len(), 1);
    }
}
