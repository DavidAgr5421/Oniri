//! Interfaz de Oniri en módulos por panel. Cada archivo añade métodos `impl OniriApp`
//! (los módulos hijos ven los campos privados de `OniriApp`) y su propio estado de UI.
//! Especificación visual: crates/oniri-desktop/UI_SPEC.md

mod actions;
mod appearance_ui;
mod autosave;
mod bug_report;
mod canvas_ui;
mod color;
mod dock;
mod dock_area;
mod edit_menu;
mod filters;
mod graph_editor;
mod guides;
mod io_ui;
mod keys_ui;
mod tool_gradient;
mod tool_ruler;
mod tool_liquify;
mod tool_motion;
mod brush_props;
mod tool_blend;
mod tool_decoration;
mod tool_text;
mod tool_bone;
mod tool_vector;
mod tool_select;
mod tool_shape;
mod tool_transform;
mod layers;
mod light_table_ui;
mod mcp_ui;
mod menubar;
mod new_doc;
mod pen_settings;
mod rail;
mod session;
mod shading_ui;
mod subtool_cfg;
mod tabs;
mod tool_memory;
mod timeline;
mod titlebar;
mod updater_ui;
mod welcome;
mod widgets;
mod workspace_ui;

/// Estado de interfaz agrupado por panel (cada panel es dueño de su struct).
#[derive(Default)]
pub(crate) struct UiState {
    pub dock: dock::DockUi,
    pub color: color::ColorUi,
    pub layers: layers::LayersUi,
    pub timeline: timeline::TimelineUi,
    pub light: light_table_ui::LightUi,
    pub menubar: menubar::MenubarUi,
    pub rail: rail::RailUi,
    pub select: tool_select::SelectUi,
    pub transform: tool_transform::TransformUi,
    pub filters: filters::FiltersUi,
    pub graph: graph_editor::GraphEditorUi,
    pub shape: tool_shape::ShapeUi,
    pub io: io_ui::IoUi,
    pub gradient: tool_gradient::GradientUi,
    pub ruler: tool_ruler::RulerUi,
    pub liquify: tool_liquify::LiquifyUi,
    pub motion: tool_motion::MotionUi,
    pub blend: tool_blend::BlendUi,
    pub decoration: tool_decoration::DecorationUi,
    pub text: tool_text::TextUi,
    pub vector: tool_vector::VectorUi,
    pub bone: tool_bone::BoneUi,
    pub edit: edit_menu::EditMenuUi,
    /// Portapapeles compartido entre pestañas y ventanas (fuera de `DocTabSnapshot`).
    pub shared_clip: edit_menu::SharedClipboard,
    pub canvas: canvas_ui::CanvasUi,
    pub appearance: appearance_ui::AppearanceUi,
    pub titlebar: titlebar::TitlebarUi,
    pub pen: pen_settings::PenUi,
    pub keys: keys_ui::KeysUi,
    pub session: session::SessionUi,
    pub autosave: autosave::AutosaveUi,
    pub new_doc: new_doc::NewDocUi,
    pub welcome: welcome::WelcomeUi,
    pub shading: shading_ui::ShadingUi,
    pub mcp: mcp_ui::McpUi,
    pub updater: updater_ui::UpdaterUi,
    pub bug_report: bug_report::BugReportUi,
    pub tabs: tabs::TabsUi,
    pub tools: tool_memory::ToolMemory,
    pub subtool: subtool_cfg::SubtoolUi,
    pub panels: dock_area::PanelsUi,
    pub workspace: workspace_ui::WorkspaceUi,
    /// Dónde se guardan las preferencias de animación (`None` en tests y benchmark).
    pub anim_prefs: Option<std::path::PathBuf>,
    /// Hay ajustes del papel cebolla cambiados sin guardar (se guardan al soltar el control).
    pub onion_unsaved: bool,
}

impl UiState {
    /// ¿La subherramienta de Difuminar activa solo altera lo ya dibujado (no aporta tinta)?
    pub(crate) fn blend_only_alters(&self) -> bool {
        self.blend.only_alters()
    }
}

pub(crate) use tool_memory::ToolMemory;

pub(crate) mod prelude {
    #![allow(unused_imports)]
    pub(crate) use crate::brush::{BrushPreset, BrushSettings};
    pub(crate) use crate::document::{BlendMode, Document};
    pub(crate) use crate::theme::{self, palette as pal, Icon};
    pub(crate) use crate::{CanvasView, OniriApp, ToolMode};
    pub(crate) use eframe::egui;
}
