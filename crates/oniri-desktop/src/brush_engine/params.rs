//! `BrushParams`: modelo de pincel de Oniri (serializable para ficheros de preset).

use super::curve::Effector;
use super::decoration::{DecoParams, PatternTip};
use super::tip::ProcTip;
use serde::{Deserialize, Serialize};

/// Modo de fusión del trazo completo con la capa.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum StrokeBlend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    /// Añadir (resplandor).
    Add,
    Darken,
    Lighten,
    Erase,
}

impl StrokeBlend {
    pub const ALL: [StrokeBlend; 8] = [
        Self::Normal, Self::Multiply, Self::Screen, Self::Overlay, Self::Add, Self::Darken, Self::Lighten, Self::Erase,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Multiply => "Multiplicar",
            Self::Screen => "Trama",
            Self::Overlay => "Superponer",
            Self::Add => "Añadir (resplandor)",
            Self::Darken => "Oscurecer",
            Self::Lighten => "Aclarar",
            Self::Erase => "Borrar",
        }
    }
}

/// Forma de la punta.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum TipShape {
    /// Círculo con borde regulado por la dureza.
    Round,
    /// Caída gaussiana (aerógrafo).
    Gauss,
    /// Caída `(1 - r)²` (borrador suave).
    Quad,
    /// Rectángulo (cincel / marcador plano; con grosor y rotación).
    Square,
    /// Punta de imagen generada proceduralmente.
    Image(ProcTip),
    /// Punta de patrón de decoración (procedural).
    Pattern(PatternTip),
}

impl TipShape {
    pub fn name(self) -> &'static str {
        match self {
            Self::Round => "Círculo",
            Self::Gauss => "Gaussiana",
            Self::Quad => "Cuadrática",
            Self::Square => "Rectángulo",
            Self::Image(t) => t.name(),
            Self::Pattern(t) => t.name(),
        }
    }
    pub fn all() -> Vec<TipShape> {
        let mut v = vec![Self::Round, Self::Gauss, Self::Quad, Self::Square];
        v.extend(ProcTip::ALL.iter().map(|t| Self::Image(*t)));
        v.extend(PatternTip::ALL.iter().map(|t| Self::Pattern(*t)));
        v
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum TipCycle {
    #[default]
    Sequential,
    Random,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TipParams {
    /// Matriz de puntas (si hay varias se alternan según `cycle`).
    pub tips: Vec<TipShape>,
    pub cycle: TipCycle,
    /// Grosor (relación de aspecto 0.05..1; 1 = redonda).
    pub thickness: f32,
    /// Rotación base en grados.
    pub rotation: f32,
    /// Orientar la punta según la dirección del trazo.
    pub follow_direction: bool,
    /// 0..1: rotación aleatoria adicional (1 = ±180°).
    pub random_rotation: f32,
    /// Sumar al ángulo la dirección en que se inclina el lápiz.
    #[serde(default)]
    pub follow_tilt: bool,
}

impl Default for TipParams {
    fn default() -> Self {
        Self { tips: vec![TipShape::Round], cycle: TipCycle::Sequential, thickness: 1.0, rotation: 0.0, follow_direction: false, random_rotation: 0.0, follow_tilt: false }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum IntervalMode {
    /// Porcentaje del tamaño.
    #[default]
    Ratio,
    /// Píxeles fijos.
    Pixels,
    /// Automático según la dureza.
    Auto,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum PaperKind {
    #[default]
    Paper,
    RoughPaper,
    Canvas,
    Sand,
    Impasto,
}

impl PaperKind {
    pub const ALL: [PaperKind; 5] = [Self::Paper, Self::RoughPaper, Self::Canvas, Self::Sand, Self::Impasto];
    pub fn name(self) -> &'static str {
        match self {
            Self::Paper => "Papel",
            Self::RoughPaper => "Papel rugoso",
            Self::Canvas => "Lienzo",
            Self::Sand => "Arena",
            Self::Impasto => "Empaste",
        }
    }
}

/// Cómo se combina el papel con la cobertura de la tinta (modos propios de Oniri).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum TextureMode {
    /// El papel atenúa la tinta de forma proporcional.
    #[default]
    Multiply,
    /// El papel resta cobertura: los trazos suaves desaparecen en los valles.
    Subtract,
    /// Como restar, pero con corte duro: grano seco que solo se llena con tinta densa.
    Relief,
}

impl TextureMode {
    pub const ALL: [TextureMode; 3] = [Self::Multiply, Self::Subtract, Self::Relief];

    pub fn name(self) -> &'static str {
        match self {
            Self::Multiply => "Multiplicar",
            Self::Subtract => "Restar",
            Self::Relief => "Relieve",
        }
    }

    /// `cover` y `paper` en 0..1 (`paper` = 1 es la cresta del grano). Nunca supera `cover`.
    #[inline(always)]
    pub fn apply(self, cover: f32, density: f32, paper: f32) -> f32 {
        let cut = density * (1.0 - paper);
        match self {
            Self::Multiply => cover * (1.0 - cut),
            Self::Subtract => (cover - cut).max(0.0),
            Self::Relief => ((cover - cut) * 3.0).clamp(0.0, cover.max(0.0)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextureParams {
    pub enabled: bool,
    #[serde(default)]
    pub mode: TextureMode,
    pub kind: PaperKind,
    /// Escala (1 = 100 %: un píxel de textura por píxel de documento).
    pub scale: f32,
    /// 0..1.
    pub density: f32,
    /// -1..1.
    pub contrast: f32,
    /// -1..1.
    pub brightness: f32,
    pub reverse: bool,
    /// `true`: se aplica una vez al trazo acumulado ("ForPlot"); `false`: en cada sello.
    pub per_stroke: bool,
}

impl Default for TextureParams {
    fn default() -> Self {
        Self { enabled: false, mode: TextureMode::Multiply, kind: PaperKind::Paper, scale: 1.0, density: 0.5, contrast: 0.0, brightness: 0.0, reverse: false, per_stroke: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WaterEdge {
    pub enabled: bool,
    /// Radio del borde en px.
    pub radius: f32,
    /// 0..1: refuerzo de opacidad en el borde.
    pub alpha_power: f32,
    /// 0..1: oscurecimiento del color en el borde.
    pub value_power: f32,
    /// px: suavizado del borde.
    pub blur: f32,
}

impl Default for WaterEdge {
    fn default() -> Self {
        Self { enabled: false, radius: 2.0, alpha_power: 0.25, value_power: 0.2, blur: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SprayParams {
    pub enabled: bool,
    /// Diámetro de cada partícula (px).
    pub particle_size: f32,
    /// 0..1: fracción del área del sello cubierta por partículas.
    pub density: f32,
    /// -1..1: negativo = hacia el borde, positivo = hacia el centro.
    pub bias: f32,
    /// 0..1: variación aleatoria del tamaño de partícula.
    pub size_random: f32,
}

impl Default for SprayParams {
    fn default() -> Self {
        Self { enabled: false, particle_size: 2.0, density: 0.05, bias: 0.0, size_random: 0.0 }
    }
}

/// Pincel doble: una segunda punta (en mosaico) enmascara a la primera.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DualParams {
    pub enabled: bool,
    pub tip: ProcTip,
    /// Tamaño de la punta secundaria en px.
    pub size: f32,
    /// 0..1: intensidad de la máscara.
    pub flow: f32,
    /// `true`: sustrae en vez de intersectar.
    pub subtract: bool,
}

impl Default for DualParams {
    fn default() -> Self {
        Self { enabled: false, tip: ProcTip::Noise, size: 12.0, flow: 0.9, subtract: false }
    }
}

/// Variación de color (fracción: 0.1 = ±10 % del rango).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct JitterParams {
    pub hue: f32,
    pub saturation: f32,
    pub value: f32,
    /// `true`: una sola variación por trazo; `false`: por sello.
    pub per_stroke: bool,
}

impl JitterParams {
    pub fn is_active(&self) -> bool {
        self.hue != 0.0 || self.saturation != 0.0 || self.value != 0.0
    }
}

/// Parámetros de mezcla de color (lote B los consume; el motor solo los transporta).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MixParams {
    /// 0..1: cuánto color recoge del lienzo.
    pub mix_color: f32,
    /// 0..1: cantidad de pintura que aporta el pincel.
    pub paint_amount: f32,
    /// 0..1: arrastre del color a lo largo del trazo.
    pub color_stretch: f32,
    /// 0..1: desenfoque aplicado al muestrear.
    pub blur: f32,
    /// Mezclar en espacio perceptual (OkLab) en vez de sRGB directo.
    #[serde(default = "default_true")]
    pub perceptual: bool,
}

impl Default for MixParams {
    fn default() -> Self {
        Self { mix_color: 0.0, paint_amount: 1.0, color_stretch: 0.0, blur: 0.0, perceptual: true }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrushParams {
    // --- Principales ---
    pub size: f32,
    pub opacity: f32,
    /// Densidad por sello.
    pub flow: f32,
    pub hardness: f32,
    /// Intervalo: fracción del tamaño (0.1 = 10 %) o px según `interval_mode`.
    pub interval: f32,
    pub interval_mode: IntervalMode,
    pub stabilization: f32,
    /// Reduce el retraso de estabilización al dibujar rápido (estilo CSP FlickerReductionBySpeed).
    #[serde(default = "default_true")]
    pub stabilize_by_speed: bool,
    /// Escala el umbral mínimo de estabilización según el zoom (estilo CSP BrushRevisionByViewScale).
    #[serde(default = "default_true")]
    pub stabilize_by_zoom: bool,
    /// Suaviza la presión en fase con la posición estabilizada.
    #[serde(default = "default_true")]
    pub smooth_pressure: bool,
    /// Inercia / afinado suave al levantar rápido el lápiz (0..1, estilo CSP Stickness).
    #[serde(default)]
    pub stickness: f32,
    /// Compensa la densidad por sello según el intervalo efectivo (estilo CSP AdjustFlowByInterval).
    #[serde(default)]
    pub adjust_flow_by_interval: bool,
    /// Retraso de línea (círculo de zona muerta).
    #[serde(default)]
    pub delay_enabled: bool,
    /// Radio del círculo de retraso en píxeles de pantalla (5..=200 px).
    #[serde(default = "default_delay_radius")]
    pub delay_radius: f32,
    /// Al soltar el trazo, completar la línea hasta el cursor.
    #[serde(default = "default_true")]
    pub finish_line: bool,
    pub taper_start: f32,
    pub taper_min: f32,
    pub blend: StrokeBlend,
    // --- Punta y efectores ---
    pub tip: TipParams,
    pub size_fx: Effector,
    pub flow_fx: Effector,
    pub opacity_fx: Effector,
    pub thickness_fx: Effector,
    pub texture_fx: Effector,
    pub spray_density_fx: Effector,
    // --- Módulos ---
    pub texture: TextureParams,
    pub water_edge: WaterEdge,
    pub spray: SprayParams,
    pub dual: DualParams,
    pub jitter: JitterParams,
    pub mix: MixParams,
    /// Decoración: cinta continua y dispersión de sellos.
    #[serde(default)]
    pub deco: DecoParams,
}

impl Default for BrushParams {
    fn default() -> Self {
        Self {
            size: 10.0,
            opacity: 1.0,
            flow: 1.0,
            hardness: 1.0,
            interval: 0.08,
            interval_mode: IntervalMode::Ratio,
            stabilization: 2.0,
            stabilize_by_speed: true,
            stabilize_by_zoom: true,
            smooth_pressure: true,
            stickness: 0.0,
            adjust_flow_by_interval: false,
            delay_enabled: false,
            delay_radius: default_delay_radius(),
            finish_line: true,
            taper_start: 0.0,
            taper_min: 0.3,
            blend: StrokeBlend::Normal,
            tip: TipParams::default(),
            size_fx: Effector::none(),
            flow_fx: Effector::none(),
            opacity_fx: Effector::none(),
            thickness_fx: Effector::none(),
            texture_fx: Effector::none(),
            spray_density_fx: Effector::none(),
            texture: TextureParams::default(),
            water_edge: WaterEdge::default(),
            spray: SprayParams::default(),
            dual: DualParams::default(),
            jitter: JitterParams::default(),
            mix: MixParams::default(),
            deco: DecoParams::default(),
        }
    }
}

impl BrushParams {
    /// Paso entre sellos en px para un diámetro dado.
    pub fn step_px(&self, diameter: f32) -> f32 {
        let s = match self.interval_mode {
            IntervalMode::Ratio => diameter * self.interval,
            IntervalMode::Pixels => self.interval,
            IntervalMode::Auto => diameter * (0.05 + 0.2 * (1.0 - self.hardness.clamp(0.0, 1.0))),
        };
        let floor = (diameter * 0.15).clamp(0.25, 0.75);
        s.max(floor)
    }
}

fn default_true() -> bool {
    true
}

fn default_delay_radius() -> f32 {
    30.0
}
