//! Apariencia configurable por el usuario: colores (tokens de la paleta), tipografía y
//! disposición. Se guarda en `%APPDATA%\Oniri\appearance.json` y se puede exportar/importar
//! como archivo `.oniritheme` (mismo JSON).
//!
//! La paleta activa vive en un `RwLock` global para que `theme::palette::X()` siga
//! siendo una llamada barata desde cualquier panel sin pasar el estado por todas partes.

use egui::Color32;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::RwLock;

// ---------------------------------------------------------------------------
// Color <-> "#RRGGBB" / "#RRGGBBAA"
// ---------------------------------------------------------------------------

pub fn to_hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 { format!("#{r:02X}{g:02X}{b:02X}") } else { format!("#{r:02X}{g:02X}{b:02X}{a:02X}") }
}

pub fn from_hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_start_matches('#');
    let byte = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok();
    match s.len() {
        6 => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
        _ => None,
    }
}

mod hex_serde {
    use super::*;
    pub fn serialize<S: serde::Serializer>(c: &Color32, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&to_hex(*c))
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Color32, D::Error> {
        let s = String::deserialize(d)?;
        from_hex(&s).ok_or_else(|| serde::de::Error::custom(format!("color inválido: {s}")))
    }
}

// ---------------------------------------------------------------------------
// Tokens de color: una sola lista genera el struct, el valor por defecto,
// las funciones `palette::NOMBRE()` y la tabla para el editor.
// ---------------------------------------------------------------------------

/// Grupo de un token en el editor de colores.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TokenGroup {
    Base,
    Accent,
    Panels,
    Timeline,
    Badges,
}

impl TokenGroup {
    pub const ALL: [TokenGroup; 5] = [Self::Base, Self::Accent, Self::Panels, Self::Timeline, Self::Badges];
    pub fn label(self) -> &'static str {
        match self {
            Self::Base => "Base",
            Self::Accent => "Acentos",
            Self::Panels => "Paneles y listas",
            Self::Timeline => "Línea de tiempo",
            Self::Badges => "Insignias y marcas",
        }
    }
}

macro_rules! color_tokens {
    ($( $CONST:ident / $field:ident : $group:ident, $label:literal = $r:literal, $g:literal, $b:literal $(, $a:literal)? ; )*) => {
        /// Todos los colores de la interfaz.
        #[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
        #[serde(default)]
        pub struct Colors {
            $( #[serde(with = "hex_serde")] pub $field: Color32, )*
        }

        /// Paleta Índigo (derivada del icono de la app). Es la de fábrica.
        pub const INDIGO: Colors = Colors {
            $( $field: color_tokens!(@c $r, $g, $b $(, $a)?), )*
        };

        impl Default for Colors {
            fn default() -> Self { INDIGO }
        }

        impl Colors {
            /// (etiqueta, grupo, referencia mutable) de cada token, para el editor.
            pub fn tokens_mut(&mut self) -> Vec<(&'static str, TokenGroup, &mut Color32)> {
                vec![ $( ($label, TokenGroup::$group, &mut self.$field), )* ]
            }
        }

        /// Paleta activa. Cada token es una función (`palette::TEXT()`) que lee la
        /// paleta global; así el usuario puede cambiarla en caliente.
        #[allow(non_snake_case)]
        pub mod palette_fns {
            use egui::Color32;
            $( #[inline] pub fn $CONST() -> Color32 { super::current_colors().$field } )*
        }
    };
    (@c $r:literal, $g:literal, $b:literal) => { Color32::from_rgb($r, $g, $b) };
    (@c $r:literal, $g:literal, $b:literal, $a:literal) => { Color32::from_rgba_premultiplied($r, $g, $b, $a) };
}

color_tokens! {
    LOGO_BG / logo_bg : Base, "Fondo del logo" = 0x17, 0x0F, 0x26;
    BG_DEEP / bg_deep : Base, "Fondo profundo (lienzo, barras)" = 0x13, 0x0C, 0x20;
    BG_PANEL / bg_panel : Base, "Fondo de panel / ventana" = 0x1A, 0x12, 0x2B;
    BG_WIDGET / bg_widget : Base, "Controles" = 0x25, 0x1C, 0x3B;
    BG_HOVER / bg_hover : Base, "Controles (hover)" = 0x30, 0x26, 0x4C;
    BORDER / border : Base, "Bordes" = 0x34, 0x29, 0x50;
    TEXT / text : Base, "Texto" = 0xEE, 0xE8, 0xFB;
    TEXT_DIM / text_dim : Base, "Texto secundario" = 0x9C, 0x90, 0xBF;
    ACCENT_LAVENDER / accent_lavender : Accent, "Acento principal (logo)" = 0xD8, 0xC8, 0xF4;
    ACCENT_PURPLE / accent_purple : Accent, "Acento intenso" = 0xB4, 0x9C, 0xF2;
    ACCENT_BLUE / accent_blue : Accent, "Acento frío / enlaces" = 0xA4, 0xB8, 0xF6;
    ACCENT_PERIWINKLE / accent_periwinkle : Accent, "Avisos" = 0xB3, 0xB6, 0xF7;
    DANGER / danger : Accent, "Peligro / borrador" = 0xF5, 0xA9, 0xD0;
    SELECTION / selection : Accent, "Selección (con alfa)" = 0x3F, 0x36, 0x55, 0x59;
    ACTIVE_FILL / active_fill : Accent, "Elemento activo" = 0x4A, 0x3A, 0x80;
    ACTIVE_BORDER / active_border : Accent, "Borde activo" = 0xD8, 0xC8, 0xF4;
    HIGHLIGHT / highlight : Accent, "Resaltado de valores" = 0xA4, 0xB8, 0xF6;
    BG_RAIL / bg_rail : Panels, "Riel de herramientas" = 0x16, 0x0F, 0x25;
    BG_DOCK / bg_dock : Panels, "Panel lateral" = 0x18, 0x10, 0x28;
    BG_SECTION_HEADER / bg_section_header : Panels, "Cabecera de sección" = 0x1F, 0x16, 0x33;
    BG_LIST / bg_list : Panels, "Fondo de lista" = 0x12, 0x0C, 0x1F;
    BG_ROW / bg_row : Panels, "Fila" = 0x1E, 0x16, 0x32;
    BG_ROW_FOLDER / bg_row_folder : Panels, "Fila de carpeta" = 0x24, 0x1B, 0x3A;
    BG_CONTROL_ROW / bg_control_row : Panels, "Fila de controles" = 0x21, 0x18, 0x36;
    BG_INPUT / bg_input : Panels, "Campos de texto" = 0x0F, 0x09, 0x1A;
    PLAYHEAD / playhead : Timeline, "Cabezal" = 0xF4, 0x9C, 0xC4;
    KEYFRAME / keyframe : Timeline, "Fotograma clave" = 0xFB, 0xE3, 0x9A;
    CEL / cel : Timeline, "Cel" = 0x2B, 0x24, 0x4C;
    CEL_BORDER / cel_border : Timeline, "Borde de cel" = 0x55, 0x48, 0x8C;
    CEL_ACTIVE / cel_active : Timeline, "Cel activo" = 0x44, 0x36, 0x7E;
    CEL_ACTIVE_BORDER / cel_active_border : Timeline, "Borde de cel activo" = 0xD8, 0xC8, 0xF4;
    CEL_DOT / cel_dot : Timeline, "Punto de cel" = 0xA4, 0xB8, 0xF6;
    TIMELINE_GRID / timeline_grid : Timeline, "Rejilla" = 0x11, 0x0B, 0x1D;
    RULER / ruler : Timeline, "Regla" = 0x1C, 0x14, 0x2E;
    FOLDER / folder : Badges, "Carpeta" = 0xE9, 0xC4, 0x6A;
    CLIP_MARK / clip_mark : Badges, "Marca de recorte" = 0xF4, 0x9C, 0xC4;
    LOCK_BADGE / lock_badge : Badges, "Bloqueo" = 0xFC, 0xD3, 0x4D;
    ALPHA_LOCK_BADGE / alpha_lock_badge : Badges, "Bloqueo de alfa" = 0xA4, 0xB8, 0xF6;
    RICE / rice : Badges, "Arroz (logo)" = 0xF4, 0xF1, 0xFA;
    NORI / nori : Badges, "Nori (logo)" = 0x17, 0x0F, 0x26;
}

static COLORS: RwLock<Colors> = RwLock::new(INDIGO);

#[inline]
pub fn current_colors() -> Colors {
    *COLORS.read().unwrap_or_else(|e| e.into_inner())
}

pub fn set_colors(c: Colors) {
    *COLORS.write().unwrap_or_else(|e| e.into_inner()) = c;
}

// ---------------------------------------------------------------------------
// Derivación de una paleta completa a partir de unas pocas semillas
// ---------------------------------------------------------------------------

/// Semillas editables en "Colores básicos": el resto de tokens se derivan de ellas.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Seeds {
    #[serde(with = "hex_serde")]
    pub background: Color32,
    #[serde(with = "hex_serde")]
    pub accent: Color32,
    #[serde(with = "hex_serde")]
    pub text: Color32,
    #[serde(with = "hex_serde")]
    pub secondary: Color32,
}

impl Default for Seeds {
    fn default() -> Self {
        Seeds { background: INDIGO.bg_deep, accent: INDIGO.accent_lavender, text: INDIGO.text, secondary: INDIGO.accent_blue }
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn luminance(c: Color32) -> f32 {
    (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
}

impl Colors {
    /// Paleta completa coherente a partir de las semillas (sirve para temas claros y oscuros).
    pub fn derive(s: Seeds) -> Colors {
        let bg = s.background;
        let light = luminance(bg) > 0.5;
        // En temas claros las superficies "más profundas" se oscurecen un poco.
        let deep = if light { Color32::from_rgb(0x50, 0x48, 0x60) } else { Color32::BLACK };
        let up = |t: f32| mix(bg, s.accent, t);
        let down = |t: f32| mix(bg, deep, t);
        let strong = if light { mix(s.accent, s.text, 0.25) } else { mix(s.accent, bg, 0.15) };
        let [sr, sg, sb, _] = strong.to_array();
        let sel_a = 0x59u16;
        let pm = |c: u8| ((c as u16 * sel_a) / 255) as u8;
        Colors {
            logo_bg: bg,
            bg_deep: bg,
            bg_panel: up(0.05),
            bg_widget: up(0.10),
            bg_hover: up(0.16),
            border: up(0.18),
            text: s.text,
            text_dim: mix(s.text, bg, 0.38),
            accent_lavender: s.accent,
            accent_purple: strong,
            accent_blue: s.secondary,
            accent_periwinkle: mix(s.accent, s.secondary, 0.5),
            danger: INDIGO.danger,
            selection: Color32::from_rgba_premultiplied(pm(sr), pm(sg), pm(sb), sel_a as u8),
            active_fill: up(if light { 0.30 } else { 0.35 }),
            active_border: s.accent,
            highlight: s.secondary,
            bg_rail: up(0.02),
            bg_dock: up(0.035),
            bg_section_header: up(0.08),
            bg_list: down(0.06),
            bg_row: up(0.08),
            bg_row_folder: up(0.11),
            bg_control_row: up(0.095),
            bg_input: down(0.18),
            playhead: INDIGO.playhead,
            keyframe: INDIGO.keyframe,
            cel: mix(bg, s.secondary, 0.18),
            cel_border: mix(bg, s.secondary, 0.40),
            cel_active: up(0.33),
            cel_active_border: s.accent,
            cel_dot: s.secondary,
            timeline_grid: down(0.08),
            ruler: up(0.07),
            folder: INDIGO.folder,
            clip_mark: INDIGO.clip_mark,
            lock_badge: INDIGO.lock_badge,
            alpha_lock_badge: s.secondary,
            rice: INDIGO.rice,
            nori: bg,
        }
    }

    pub fn is_light(&self) -> bool {
        luminance(self.bg_panel) > 0.5
    }
}

// ---------------------------------------------------------------------------
// Tipografía y disposición
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Fonts {
    /// Archivo .ttf/.otf para la interfaz; `None` = fuente integrada.
    pub ui_font: Option<PathBuf>,
    /// Archivo .ttf/.otf monoespaciado; `None` = fuente integrada.
    pub mono_font: Option<PathBuf>,
    pub body_size: f32,
    pub small_size: f32,
    pub heading_size: f32,
    pub mono_size: f32,
    /// Escala global de la interfaz (zoom de egui).
    pub ui_scale: f32,
}

impl Default for Fonts {
    fn default() -> Self {
        Fonts { ui_font: None, mono_font: None, body_size: 13.0, small_size: 11.0, heading_size: 16.0, mono_size: 12.0, ui_scale: 1.0 }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Multiplicador de márgenes y separaciones (0.6 compacto … 1.6 amplio).
    pub density: f32,
    pub corner_radius: u8,
    pub window_radius: u8,
    pub border_width: f32,
    pub shadows: bool,
    pub left_dock_width: f32,
    pub right_panel_width: f32,
    pub timeline_height: f32,
    /// Intercambia el panel de herramientas/color con el de capas.
    pub swap_side_panels: bool,
    /// Riel de herramientas a la derecha.
    pub rail_on_right: bool,
    pub show_command_bar: bool,
    pub show_status_bar: bool,
    pub show_left_dock: bool,
    pub show_layers: bool,
    pub show_timeline: bool,
    pub show_watermark: bool,
    /// Barra de título integrada: sin barra del sistema, la barra de menús ocupa su lugar
    /// (arrastre, doble clic para maximizar y botones de ventana), como Clip Studio.
    pub custom_title_bar: bool,
    /// Se incrementa cuando el usuario fija tamaños desde el editor, para que
    /// los paneles redimensionables vuelvan a tomar el tamaño indicado.
    #[serde(skip)]
    pub generation: u32,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            density: 1.0,
            corner_radius: 7,
            window_radius: 12,
            border_width: 1.0,
            shadows: true,
            left_dock_width: 250.0,
            right_panel_width: 250.0,
            timeline_height: 190.0,
            swap_side_panels: false,
            rail_on_right: false,
            show_command_bar: true,
            show_status_bar: true,
            show_left_dock: true,
            show_layers: true,
            show_timeline: true,
            show_watermark: true,
            custom_title_bar: true,
            generation: 0,
        }
    }
}

impl Layout {
    /// Id de panel que cambia con `generation` (reinicia el ancho guardado por egui).
    pub fn panel_id(&self, base: &str) -> egui::Id {
        egui::Id::new((base, self.generation))
    }
}

// ---------------------------------------------------------------------------
// Apariencia completa + temas predefinidos + persistencia
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    /// Nombre del tema (predefinido o del usuario).
    pub name: String,
    pub seeds: Seeds,
    pub colors: Colors,
    pub fonts: Fonts,
    pub layout: Layout,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { name: "Índigo".into(), seeds: Seeds::default(), colors: INDIGO, fonts: Fonts::default(), layout: Layout::default() }
    }
}

/// Tema predefinido: nombre + semillas (Índigo usa la paleta ajustada a mano).
pub struct Preset {
    pub name: &'static str,
    pub seeds: Seeds,
}

pub fn presets() -> Vec<Preset> {
    let s = |bg: &str, accent: &str, text: &str, secondary: &str| Seeds {
        background: from_hex(bg).unwrap(),
        accent: from_hex(accent).unwrap(),
        text: from_hex(text).unwrap(),
        secondary: from_hex(secondary).unwrap(),
    };
    vec![
        Preset { name: "Índigo", seeds: Seeds::default() },
        Preset { name: "Medianoche", seeds: s("#121216", "#C9C3E6", "#E8E8EE", "#9DB4D8") },
        Preset { name: "Sakura", seeds: s("#1D0F19", "#F4B6CF", "#F8EAF1", "#C7B4F2") },
        Preset { name: "Matcha", seeds: s("#0F1914", "#B5E3C0", "#E6F2EA", "#A8D8E0") },
        Preset { name: "Océano", seeds: s("#0B1522", "#9FD3F5", "#E4F0FA", "#B4B8F6") },
        Preset { name: "Papel", seeds: s("#F3EFF9", "#6E55C8", "#261D3A", "#3D7BD9") },
    ]
}

impl Appearance {
    /// Aplica un tema predefinido conservando tipografía y disposición.
    pub fn apply_preset(&mut self, p: &Preset) {
        self.name = p.name.to_string();
        self.seeds = p.seeds;
        self.colors = if p.name == "Índigo" { INDIGO } else { Colors::derive(p.seeds) };
    }

    pub fn config_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Oniri").join("appearance.json")
    }

    /// Carga la apariencia guardada; si no existe o es inválida, la de fábrica.
    pub fn load() -> Appearance {
        Self::load_from(&Self::config_path()).unwrap_or_default()
    }

    pub fn load_from(path: &std::path::Path) -> Result<Appearance, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut a: Appearance = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        a.sanitize();
        Ok(a)
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::config_path())
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }

    /// Acota valores fuera de rango (archivos editados a mano).
    pub fn sanitize(&mut self) {
        let f = &mut self.fonts;
        f.body_size = f.body_size.clamp(8.0, 28.0);
        f.small_size = f.small_size.clamp(7.0, 24.0);
        f.heading_size = f.heading_size.clamp(9.0, 36.0);
        f.mono_size = f.mono_size.clamp(8.0, 28.0);
        f.ui_scale = f.ui_scale.clamp(0.6, 2.5);
        let l = &mut self.layout;
        l.density = l.density.clamp(0.5, 2.0);
        l.corner_radius = l.corner_radius.min(20);
        l.window_radius = l.window_radius.min(28);
        l.border_width = l.border_width.clamp(0.0, 3.0);
        l.left_dock_width = l.left_dock_width.clamp(160.0, 600.0);
        l.right_panel_width = l.right_panel_width.clamp(160.0, 600.0);
        l.timeline_height = l.timeline_height.clamp(90.0, 600.0);
    }
}
