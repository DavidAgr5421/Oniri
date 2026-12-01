//! Motor de pincel estilo Clip Studio Paint.
//!
//! - `params`: `BrushParams` (serializable) con punta, efectores, textura, borde acuoso, espray, pincel doble…
//! - `curve`: curvas lineales a trozos y `Effector` (presión / inclinación / velocidad / aleatorio).
//! - `tip` / `texture`: puntas y papeles procedurales (propios, cacheados).
//! - `stroke_buf`: búfer de trazo (opacidad por trazo, densidad por sello) y composición con modos.
//! - `engine`: `StrokeEngine` (espaciado, sellos, espray, gancho `DabHook` para mezcla/difuminado).
//! - `wateredge`: borde acuoso al terminar el trazo.
//! - `presets`: valores de cada preset (`BrushPreset` → `BrushParams`).
#![allow(dead_code)]

pub mod curve;
pub mod decoration;
pub mod engine;
pub mod mix;
pub mod noise;
pub mod outline;
pub mod params;
pub mod presets;
pub mod stroke_buf;
pub mod texture;
pub mod tip;
pub mod wateredge;

pub use curve::{Curve, DabInputs, Effector};
pub use engine::{DabHook, DabInfo, DabPatch, PixelSource, StrokeEngine};
pub use params::{
    BrushParams, DualParams, IntervalMode, JitterParams, MixParams, PaperKind, SprayParams, StrokeBlend, TextureMode, TextureParams, TipCycle,
    TipParams, TipShape, WaterEdge,
};
pub use tip::ProcTip;

#[cfg(test)]
mod tests;
