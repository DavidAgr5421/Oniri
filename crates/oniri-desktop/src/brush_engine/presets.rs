//! Valores de cada preset de pincel (puntas y texturas procedurales propias).

use super::curve::{Curve, Effector};
use super::params::*;
use super::tip::ProcTip;
use crate::brush::BrushPreset;

fn img(t: ProcTip) -> TipShape {
    TipShape::Image(t)
}

fn tex_mode(mode: TextureMode, t: TextureParams) -> TextureParams {
    TextureParams { mode, ..t }
}

/// Punta de imagen con grosor, giro (grados, horario en pantalla) y seguimiento del trazo.
fn shaped(t: ProcTip, thickness: f32, rotation: f32, follow_direction: bool) -> TipParams {
    TipParams { tips: vec![img(t)], thickness, rotation, follow_direction, ..TipParams::default() }
}

fn tip(shape: TipShape) -> TipParams {
    TipParams { tips: vec![shape], ..TipParams::default() }
}

fn tex(kind: PaperKind, density: f32, scale: f32, contrast: f32, per_stroke: bool) -> TextureParams {
    TextureParams { enabled: true, mode: TextureMode::Multiply, kind, scale, density, contrast, brightness: 0.0, reverse: false, per_stroke }
}

pub fn params_for(preset: BrushPreset) -> BrushParams {
    use BrushPreset as P;
    let base = BrushParams::default();
    match preset {
        // ----- Los 8 presets originales ----------------------------------------------------
        P::GPen => BrushParams {
            size: 10.0, interval: 0.08, stabilization: 2.0, stickness: 0.15, taper_start: 0.0, taper_min: 0.3,
            size_fx: Effector::pressure(0.04).with_velocity(Curve::from_points(&[(0.0, 1.0), (0.35, 0.92), (0.75, 0.65), (1.0, 0.45)])),
            ..base
        },
        P::MaruPen => BrushParams {
            size: 5.0, interval: 0.07, stabilization: 3.5, stickness: 0.15, taper_start: 0.0, taper_min: 0.3,
            size_fx: Effector::pressure_curve(Curve::gamma(1.1), 0.06),
            ..base
        },
        P::TexturedPen => BrushParams {
            size: 14.0, hardness: 0.95, interval: 0.09, stabilization: 2.0, taper_start: 0.0, taper_min: 0.3,
            tip: TipParams { thickness: 0.6, ..TipParams::default() },
            size_fx: Effector::pressure(0.12),
            ..base
        },
        P::Calligraphy => BrushParams {
            size: 20.0, interval: 0.035, stabilization: 2.0, stickness: 0.15, taper_start: 0.0, taper_min: 0.3,
            // Plumilla elíptica "/" a 30°: ancha en un sentido y fina en el otro.
            tip: TipParams { thickness: 0.18, rotation: -30.0, ..TipParams::default() },
            size_fx: Effector::pressure(0.18),
            ..base
        },
        P::Pencil => BrushParams {
            size: 10.0, opacity: 0.85, flow: 0.60, hardness: 0.55, interval: 0.12, stabilization: 1.5, adjust_flow_by_interval: true,
            size_fx: Effector::pressure_curve(Curve::gamma(0.92), 0.35),
            flow_fx: Effector::pressure_curve(Curve::gamma(1.15), 0.0),
            texture: tex(PaperKind::Paper, 0.45, 1.0, 0.2, false),
            ..base
        },
        P::Airbrush => BrushParams {
            size: 48.0, opacity: 0.45, flow: 0.25, hardness: 0.15, interval: 0.08, stabilization: 0.0, adjust_flow_by_interval: true,
            tip: tip(TipShape::Gauss),
            flow_fx: Effector::pressure_curve(Curve::gamma(1.25), 0.0),
            ..base
        },
        P::HardEraser => BrushParams {
            size: 30.0, interval: 0.10, stabilization: 1.0, blend: StrokeBlend::Erase,
            size_fx: Effector::pressure(0.20),
            ..base
        },
        P::SoftEraser => BrushParams {
            size: 36.0, opacity: 0.70, flow: 0.50, hardness: 0.35, interval: 0.12, stabilization: 0.0, adjust_flow_by_interval: true, blend: StrokeBlend::Erase,
            tip: tip(TipShape::Quad),
            size_fx: Effector::pressure(0.30),
            flow_fx: Effector::pressure_curve(Curve::gamma(1.15), 0.0),
            ..base
        },

        // ----- Lápiz -------------------------------------------------------------------------
        P::PencilCsp => BrushParams {
            size: 10.0, opacity: 0.9, flow: 0.85, hardness: 0.8, interval: 0.10, stabilization: 1.5, stickness: 0.10,
            tip: TipParams {
                tips: vec![img(ProcTip::PencilGrain1), img(ProcTip::PencilGrain2), img(ProcTip::PencilGrain3)],
                cycle: TipCycle::Sequential,
                thickness: 1.0, rotation: 0.0, follow_direction: false, random_rotation: 0.3, follow_tilt: false,
            },
            size_fx: Effector::pressure(0.10),
            flow_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.5, 0.15), (0.8, 0.55), (1.0, 1.0)]), 0.5).with_random(0.3),
            texture: tex(PaperKind::RoughPaper, 0.8, 1.0, 0.5, true),
            texture_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.8), (0.4, 0.5), (1.0, 0.0)]), 0.3),
            ..base
        },
        P::MechPencil => BrushParams {
            size: 5.0, opacity: 1.0, flow: 0.85, hardness: 0.9, interval: 0.05, stabilization: 2.0, adjust_flow_by_interval: true,
            tip: TipParams { tips: vec![img(ProcTip::PencilGrain2)], random_rotation: 0.1, ..TipParams::default() },
            size_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.23, 0.0), (0.68, 1.0), (1.0, 1.0)]), 0.3),
            flow_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.85, 0.12), (1.0, 1.0)]), 0.6),
            texture: tex(PaperKind::Paper, 0.45, 1.0, -0.3, true),
            ..base
        },
        P::Charcoal => BrushParams {
            size: 20.0, flow: 1.0, hardness: 0.7, interval: 0.10, stabilization: 0.0, taper_start: 5.0, taper_min: 0.4,
            tip: TipParams { tips: vec![img(ProcTip::Charcoal), img(ProcTip::Chalk)], cycle: TipCycle::Random, random_rotation: 1.0, ..TipParams::default() },
            size_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.26, 0.0), (0.75, 1.0), (1.0, 1.0)]), 0.5),
            flow_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.6, 0.35), (1.0, 1.0)]), 0.3),
            texture: tex_mode(TextureMode::Relief, tex(PaperKind::RoughPaper, 0.7, 1.0, 0.2, true)),
            jitter: JitterParams { value: 0.05, ..JitterParams::default() },
            water_edge: WaterEdge { enabled: true, radius: 1.0, alpha_power: 0.1, value_power: 0.0, blur: 0.0 },
            ..base
        },
        P::Crayon => BrushParams {
            size: 30.0, flow: 0.8, hardness: 0.6, interval: 0.20, stabilization: 0.0,
            tip: TipParams { tips: vec![img(ProcTip::Chalk), img(ProcTip::PencilGrain3)], cycle: TipCycle::Random, thickness: 0.8, random_rotation: 0.8, ..TipParams::default() },
            size_fx: Effector::pressure(0.30),
            flow_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.25, 0.08), (0.99, 0.72), (1.0, 1.0)]), 0.0).with_random(0.13),
            texture: tex(PaperKind::Sand, 0.9, 0.8, 0.08, true),
            jitter: JitterParams { hue: 0.03, saturation: 0.06, value: 0.03, per_stroke: false },
            ..base
        },
        P::Pastel => BrushParams {
            size: 40.0, flow: 0.5, hardness: 0.3, interval: 0.10, stabilization: 0.0,
            tip: TipParams { tips: vec![img(ProcTip::Pastel), img(ProcTip::Chalk)], cycle: TipCycle::Random, random_rotation: 1.0, ..TipParams::default() },
            size_fx: Effector::pressure(0.40),
            flow_fx: Effector::pressure(0.15).with_random(0.3),
            texture: tex(PaperKind::RoughPaper, 0.6, 0.6, -0.3, true),
            jitter: JitterParams { saturation: 0.05, ..JitterParams::default() },
            ..base
        },
        P::Chalk => BrushParams {
            size: 30.0, flow: 1.0, hardness: 0.81, interval: 0.10, stabilization: 0.0, taper_start: 5.0, taper_min: 0.5,
            tip: TipParams { tips: vec![img(ProcTip::Chalk)], thickness: 0.5, random_rotation: 0.04, follow_direction: true, ..TipParams::default() },
            size_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.14, 0.69), (0.75, 1.0), (1.0, 1.0)]), 0.5),
            flow_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.6, 0.0), (0.69, 1.0), (1.0, 1.0)]), 0.5),
            texture: tex_mode(TextureMode::Relief, tex(PaperKind::RoughPaper, 0.6, 0.9, 0.0, true)),
            jitter: JitterParams { saturation: 0.05, value: 0.10, ..JitterParams::default() },
            ..base
        },

        // ----- Pluma -------------------------------------------------------------------------
        P::RealGPen => BrushParams {
            size: 10.0, interval: 0.10, stabilization: 2.5, stickness: 0.15, taper_start: 0.0, taper_min: 0.25,
            tip: shaped(ProcTip::RoughEdge, 0.85, 0.0, true),
            size_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.75, 0.25), (1.0, 1.0)]), 0.04)
                .with_velocity(Curve::from_points(&[(0.0, 1.0), (0.4, 0.92), (0.8, 0.68), (1.0, 0.48)])),
            thickness_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.35, 0.0), (0.66, 0.95), (1.0, 1.0)]), 0.35),
            ..base
        },
        P::NibPen => BrushParams {
            size: 8.0, interval: 0.10, stabilization: 2.5, taper_start: 0.0, taper_min: 0.2,
            size_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.18, 0.4), (0.7, 0.96), (1.0, 1.0)]), 0.06),
            ..base
        },
        P::RoughPen => BrushParams {
            size: 12.0, hardness: 0.9, interval: 0.10, stabilization: 2.0, taper_start: 0.0, taper_min: 0.3,
            tip: TipParams { tips: vec![img(ProcTip::Bristle)], thickness: 0.9, follow_direction: true, ..TipParams::default() },
            size_fx: Effector::pressure(0.25).with_velocity(Curve::from_points(&[(0.0, 1.0), (0.3, 1.0), (1.0, 0.45)])).with_random(0.15),
            ..base
        },
        P::Marker => BrushParams {
            size: 20.0, interval: 0.10, stabilization: 2.0,
            tip: TipParams { thickness: 0.8, ..TipParams::default() },
            size_fx: Effector::pressure(0.70),
            flow_fx: Effector::velocity_inv(0.0).with_velocity(Curve::from_points(&[(0.0, 1.0), (0.5, 1.0), (0.8, 0.5), (1.0, 0.4)])),
            ..base
        },
        P::FlatMarker => BrushParams {
            size: 50.0, opacity: 0.85, flow: 1.0, hardness: 0.7, interval: 0.05, stabilization: 2.0, blend: StrokeBlend::Multiply,
            tip: TipParams { thickness: 0.3, ..TipParams::default() },
            size_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.56, 0.06), (0.93, 0.6), (1.0, 1.0)]), 0.6),
            texture: tex(PaperKind::Canvas, 0.44, 0.25, 0.0, false),
            ..base
        },

        // ----- Acuarela ----------------------------------------------------------------------
        P::RoundWatercolor => BrushParams {
            size: 80.0, opacity: 0.8, flow: 0.6, hardness: 0.6, interval: 0.10, stabilization: 0.0, blend: StrokeBlend::Multiply,
            texture: tex(PaperKind::RoughPaper, 0.7, 1.0, 0.0, true),
            water_edge: WaterEdge { enabled: true, radius: 2.0, alpha_power: 0.30, value_power: 0.25, blur: 0.0 },
            mix: MixParams { mix_color: 0.3, ..MixParams::default() },
            ..base
        },
        P::FlatWatercolor => BrushParams {
            size: 100.0, opacity: 0.7, flow: 1.0, hardness: 0.5, interval: 0.05, stabilization: 0.0, blend: StrokeBlend::Multiply,
            tip: shaped(ProcTip::FlatBrush, 0.22, 90.0, false),
            texture: tex(PaperKind::RoughPaper, 0.6, 1.0, 0.0, true),
            water_edge: WaterEdge { enabled: true, radius: 2.0, alpha_power: 0.35, value_power: 0.25, blur: 0.0 },
            mix: MixParams { mix_color: 0.25, ..MixParams::default() },
            ..base
        },
        P::SoftBleed => BrushParams {
            size: 120.0, opacity: 0.8, flow: 0.5, hardness: 0.3, interval: 0.15, stabilization: 0.0, blend: StrokeBlend::Multiply,
            tip: tip(img(ProcTip::Bleed)),
            flow_fx: Effector::pressure(0.2),
            texture: tex(PaperKind::RoughPaper, 0.8, 1.0, 0.0, true),
            water_edge: WaterEdge { enabled: true, radius: 3.0, alpha_power: 0.25, value_power: 0.20, blur: 4.0 },
            mix: MixParams { mix_color: 0.3, ..MixParams::default() },
            ..base
        },
        P::WetWash => BrushParams {
            size: 120.0, opacity: 0.7, flow: 1.0, hardness: 0.4, interval: 0.05, stabilization: 0.0, blend: StrokeBlend::Multiply,
            tip: tip(TipShape::Gauss),
            spray: SprayParams { enabled: true, particle_size: 16.0, density: 0.12, bias: -0.5, size_random: 0.4 },
            texture: tex(PaperKind::RoughPaper, 0.54, 1.0, 0.0, true),
            water_edge: WaterEdge { enabled: true, radius: 2.0, alpha_power: 0.15, value_power: 0.15, blur: 2.0 },
            mix: MixParams { mix_color: 0.7, ..MixParams::default() },
            ..base
        },
        P::WateryBrush => BrushParams {
            size: 120.0, opacity: 0.75, flow: 0.7, hardness: 0.5, interval: 0.15, stabilization: 0.0,
            tip: tip(img(ProcTip::Bleed)),
            texture: tex(PaperKind::Paper, 0.7, 1.0, 0.0, true),
            water_edge: WaterEdge { enabled: true, radius: 2.0, alpha_power: 0.10, value_power: 0.35, blur: 0.0 },
            ..base
        },

        // ----- Tinta -------------------------------------------------------------------------
        P::BrushPen => BrushParams {
            size: 70.0, flow: 1.0, hardness: 0.9, interval: 0.02, stabilization: 3.0,
            tip: shaped(ProcTip::InkBrush, 0.6, -135.0, false),
            size_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.4, 0.35), (1.0, 1.0)]), 0.10),
            texture: tex(PaperKind::Paper, 1.0, 1.0, 0.0, false),
            water_edge: WaterEdge { enabled: true, radius: 2.0, alpha_power: 0.10, value_power: 0.0, blur: 0.0 },
            mix: MixParams { mix_color: 0.3, ..MixParams::default() },
            ..base
        },
        P::DryInk => BrushParams {
            size: 60.0, flow: 1.0, hardness: 0.9, interval: 0.02, stabilization: 3.0, blend: StrokeBlend::Multiply,
            tip: TipParams { tips: vec![img(ProcTip::Bristle)], follow_direction: true, ..TipParams::default() },
            size_fx: Effector::pressure(0.2),
            texture: tex_mode(TextureMode::Subtract, tex(PaperKind::RoughPaper, 0.5, 1.0, 0.3, true)),
            water_edge: WaterEdge { enabled: true, radius: 1.5, alpha_power: 0.05, value_power: 0.0, blur: 0.0 },
            mix: MixParams { mix_color: 0.3, ..MixParams::default() },
            ..base
        },

        // ----- Aerógrafo ---------------------------------------------------------------------
        P::Spray => BrushParams {
            size: 120.0, flow: 1.0, interval: 0.10, stabilization: 0.0,
            spray: SprayParams { enabled: true, particle_size: 1.6, density: 0.05, bias: 0.0, size_random: 0.3 },
            spray_density_fx: Effector::pressure_curve(Curve::from_points(&[(0.0, 0.0), (0.96, 0.01), (1.0, 1.0)]), 0.3),
            ..base
        },
        P::Droplets => BrushParams {
            size: 150.0, flow: 1.0, interval: 0.30, stabilization: 0.0,
            spray: SprayParams { enabled: true, particle_size: 12.0, density: 0.05, bias: 0.2, size_random: 0.8 },
            spray_density_fx: Effector::pressure(0.3),
            ..base
        },
        P::NoiseSpray => BrushParams {
            size: 150.0, opacity: 0.8, flow: 0.6, hardness: 0.8, interval: 0.15, stabilization: 0.0,
            tip: TipParams { tips: vec![img(ProcTip::Noise)], random_rotation: 1.0, ..TipParams::default() },
            ..base
        },

        // ----- Goma --------------------------------------------------------------------------
        P::KneadedEraser => BrushParams {
            size: 40.0, opacity: 0.8, flow: 0.35, hardness: 0.3, interval: 0.10, stabilization: 1.0, blend: StrokeBlend::Erase,
            tip: TipParams { tips: vec![img(ProcTip::Putty)], random_rotation: 0.15, ..TipParams::default() },
            flow_fx: Effector::pressure(0.2),
            texture: tex(PaperKind::Paper, 0.3, 1.0, 0.0, false),
            ..base
        },

        // ----- Pintura gruesa (mezcla de color: ver brush_engine/mix.rs) ----------------------
        P::MixBrush => BrushParams {
            size: 60.0, flow: 1.0, hardness: 0.7, interval: 0.06, stabilization: 0.0,
            size_fx: Effector::pressure(0.3),
            mix: MixParams { mix_color: 0.6, paint_amount: 0.7, color_stretch: 0.5, blur: 0.0, perceptual: true },
            ..base
        },
        P::Gouache => BrushParams {
            size: 50.0, flow: 1.0, hardness: 0.8, interval: 0.05, stabilization: 0.0,
            tip: shaped(ProcTip::GouacheBlock, 1.0, 45.0, false),
            size_fx: Effector::pressure(0.4),
            texture: tex(PaperKind::Canvas, 0.2, 1.0, 0.0, false),
            mix: MixParams { mix_color: 0.25, paint_amount: 0.9, color_stretch: 0.3, blur: 0.0, perceptual: true },
            ..base
        },
        P::DryGouache => BrushParams {
            size: 50.0, flow: 0.9, hardness: 0.8, interval: 0.05, stabilization: 0.0,
            tip: shaped(ProcTip::GouacheBlock, 1.0, 45.0, false),
            size_fx: Effector::pressure(0.4),
            texture: tex(PaperKind::RoughPaper, 0.6, 1.0, 0.2, false),
            mix: MixParams { mix_color: 0.2, paint_amount: 0.8, color_stretch: 0.4, blur: 0.0, perceptual: true },
            ..base
        },
        P::OilPaint => BrushParams {
            size: 60.0, flow: 1.0, hardness: 0.85, interval: 0.05, stabilization: 0.0,
            tip: shaped(ProcTip::OilTufts, 0.65, 70.0, false),
            size_fx: Effector::pressure(0.4),
            texture: tex(PaperKind::Impasto, 0.25, 1.0, 0.0, false),
            mix: MixParams { mix_color: 0.5, paint_amount: 0.85, color_stretch: 0.7, blur: 0.0, perceptual: true },
            ..base
        },
        P::ThickOil => BrushParams {
            size: 70.0, flow: 1.0, hardness: 0.9, interval: 0.04, stabilization: 0.0,
            tip: shaped(ProcTip::OilBrush, 0.4, 70.0, false),
            size_fx: Effector::pressure(0.4),
            texture: tex(PaperKind::Impasto, 0.45, 1.0, 0.2, false),
            mix: MixParams { mix_color: 0.55, paint_amount: 1.0, color_stretch: 0.8, blur: 0.0, perceptual: true },
            ..base
        },
        P::Pointillism => BrushParams {
            size: 60.0, flow: 1.0, interval: 0.20, stabilization: 0.0,
            spray: SprayParams { enabled: true, particle_size: 9.0, density: 0.12, bias: 0.0, size_random: 0.4 },
            mix: MixParams { mix_color: 0.1, paint_amount: 1.0, color_stretch: 0.0, blur: 0.0, perceptual: true },
            ..base
        },
        P::PaintApply => BrushParams {
            size: 50.0, flow: 1.0, hardness: 0.9, interval: 0.05, stabilization: 0.0,
            size_fx: Effector::pressure(0.4),
            mix: MixParams { mix_color: 0.8, paint_amount: 0.5, color_stretch: 0.9, blur: 0.0, perceptual: true },
            ..base
        },

        // ----- Decoración (catálogo en `decoration.rs`) ----------------------------------------
        P::Deco(d) => d.params(),
    }
}
