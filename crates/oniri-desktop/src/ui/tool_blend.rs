//! Herramienta Difuminar (ToolMode::Blend): Difuminar, Desenfocar, Dedo, Mezclador pictórico /
//! húmedo / texturizado y Tampón de clonar. Todas pasan por la sesión de trazo normal
//! (`stroke_begin` / `stroke_move` / `stroke_end`: un paso de deshacer, selección, bloqueo de alfa y
//! edición de máscara incluidos) con un gancho de `brush_engine::mix` y el motor en modo `replace`.
//! Aquí viven el estado, los paneles, la entrada (Alt + clic fija el origen del tampón) y el cursor.
use super::prelude::*;
use crate::brush_engine::mix::{self, PatchKind};
use crate::brush_engine::{BrushParams, DabHook, Effector, PaperKind, StrokeBlend, TextureParams, TipParams, TipShape};
use egui::{Color32, Pos2, Sense, Stroke, Vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum BlendTool {
    Blend,
    Blur,
    Finger,
    Mixer,
    MixerWet,
    MixerTex,
    Clone,
}

impl BlendTool {
    pub const ALL: [BlendTool; 7] = [Self::Blend, Self::Blur, Self::Finger, Self::Mixer, Self::MixerWet, Self::MixerTex, Self::Clone];

    pub fn name(self) -> &'static str {
        match self {
            Self::Blend => "Difuminar",
            Self::Blur => "Desenfocar",
            Self::Finger => "Dedo",
            Self::Mixer => "Mezclador pictórico",
            Self::MixerWet => "Mezclador húmedo",
            Self::MixerTex => "Mezclador texturizado",
            Self::Clone => "Tampón de clonar",
        }
    }

    /// (tamaño px, fuerza %, dureza %).
    fn defaults(self) -> ToolCfg {
        let (size, strength, hardness) = match self {
            Self::Blend => (40.0, 60.0, 50.0),
            Self::Blur => (50.0, 60.0, 60.0),
            Self::Finger => (40.0, 70.0, 70.0),
            Self::Mixer => (50.0, 60.0, 70.0),
            Self::MixerWet => (60.0, 60.0, 50.0),
            Self::MixerTex => (50.0, 60.0, 70.0),
            Self::Clone => (60.0, 100.0, 70.0),
        };
        ToolCfg { size, strength, hardness }
    }

    /// Intervalo entre sellos (fracción del diámetro).
    fn interval(self) -> f32 {
        match self {
            Self::Blur => 0.25,
            Self::Clone => 0.10,
            _ => 0.12,
        }
    }
}

#[derive(Clone, Copy)]
struct ToolCfg {
    size: f32,
    strength: f32,
    hardness: f32,
}

pub(crate) struct BlendUi {
    tool: BlendTool,
    cfg: [ToolCfg; 7],
    /// La presión del lápiz modula el tamaño / la fuerza.
    pressure_size: bool,
    pressure_strength: bool,
    /// Tampón: el desplazamiento origen→destino se conserva entre trazos.
    aligned: bool,
    /// Origen del tampón (Alt + clic) y desplazamiento origen − posición del trazo.
    clone_src: Option<[f32; 2]>,
    clone_offset: Option<[f32; 2]>,
}

impl Default for BlendUi {
    fn default() -> Self {
        Self {
            tool: BlendTool::Blend,
            cfg: BlendTool::ALL.map(|t| t.defaults()),
            pressure_size: false,
            pressure_strength: true,
            aligned: true,
            clone_src: None,
            clone_offset: None,
        }
    }
}

impl BlendUi {
    /// Al cambiar de documento: el origen del tampón apuntaba al anterior.
    pub(super) fn reset_document(&mut self) {
        (self.clone_src, self.clone_offset) = (None, None);
    }
    fn idx(&self) -> usize {
        BlendTool::ALL.iter().position(|t| *t == self.tool).unwrap_or(0)
    }
    fn cur(&self) -> ToolCfg {
        self.cfg[self.idx()]
    }
    fn cur_mut(&mut self) -> &mut ToolCfg {
        let i = self.idx();
        &mut self.cfg[i]
    }

    /// Parámetros de pincel del subherramienta activo (punta redonda, sin textura salvo el texturizado).
    pub(crate) fn params(&self) -> BrushParams {
        let c = self.cur();
        let mut p = BrushParams {
            size: c.size,
            opacity: 1.0,
            flow: 1.0,
            hardness: (c.hardness / 100.0).clamp(0.0, 1.0),
            interval: self.tool.interval(),
            stabilization: 2.0,
            blend: StrokeBlend::Normal,
            tip: TipParams { tips: vec![TipShape::Round], ..TipParams::default() },
            size_fx: if self.pressure_size { Effector::pressure(0.25) } else { Effector::none() },
            ..BrushParams::default()
        };
        if self.tool == BlendTool::MixerTex {
            p.texture = TextureParams { enabled: true, mode: Default::default(), kind: PaperKind::Canvas, scale: 1.0, density: 0.7, contrast: 0.0, brightness: 0.0, reverse: false, per_stroke: false };
        }
        p
    }

    /// Gancho del subherramienta (el desplazamiento del tampón ya debe estar fijado).
    pub(crate) fn hook(&self) -> Box<dyn DabHook> {
        let s = (self.cur().strength / 100.0).clamp(0.0, 1.0);
        let ps = self.pressure_strength;
        match self.tool {
            BlendTool::Blend => mix::smudge_color_hook(s, 0.9, true),
            BlendTool::Blur => mix::patch_hook(PatchKind::Blur, s, ps),
            BlendTool::Finger => mix::patch_hook(PatchKind::Finger, s, ps),
            BlendTool::Mixer | BlendTool::MixerTex => mix::patch_hook(PatchKind::Mixer, s, ps),
            BlendTool::MixerWet => mix::patch_hook(PatchKind::MixerWet, s, ps),
            BlendTool::Clone => mix::patch_hook(PatchKind::Clone { offset: self.clone_offset.unwrap_or([0.0, 0.0]) }, s, ps),
        }
    }
}

fn subtool_row(ui: &mut egui::Ui, name: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
    let p = ui.painter();
    let (bg, border) = if active {
        (pal::ACTIVE_FILL(), pal::ACTIVE_BORDER())
    } else if resp.hovered() {
        (pal::BG_HOVER(), pal::BORDER())
    } else {
        (Color32::TRANSPARENT, Color32::TRANSPARENT)
    };
    p.rect_filled(rect, 4.0, bg);
    p.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, border), egui::StrokeKind::Inside);
    p.text(
        Pos2::new(rect.left() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(11.5),
        if active { pal::TEXT() } else { pal::TEXT_DIM() },
    );
    resp
}

impl OniriApp {
    /// Prepara el motor para un trazo nuevo (llamado desde `stroke_begin`). Con la herramienta Difuminar
    /// devuelve los parámetros de pincel a usar; con cualquier otra instala (o quita) el gancho de
    /// mezcla de color del pincel y devuelve `None`.
    pub(crate) fn blend_stroke_setup(&mut self, pos: Pos2) -> Option<BrushParams> {
        if self.tool_mode != ToolMode::Blend {
            // Sin mezcla de color al borrar (goma o transparente) ni sobre máscara.
            let mix_ok = !self.brush_settings.preset.is_eraser() && !self.ink_transparent() && !self.doc.editing_mask();
            let hook = if mix_ok { mix::color_hook(&self.brush_settings.params) } else { None };
            let eng = &mut self.stroke_tracker.engine;
            eng.replace = false;
            eng.set_hook(hook);
            return None;
        }
        let b = &mut self.ui.blend;
        if b.tool == BlendTool::Clone {
            if let Some(src) = b.clone_src {
                if !(b.aligned && b.clone_offset.is_some()) {
                    b.clone_offset = Some([src[0] - pos.x, src[1] - pos.y]);
                }
            }
        }
        let (params, hook) = (b.params(), b.hook());
        let eng = &mut self.stroke_tracker.engine;
        eng.replace = true;
        eng.set_hook(Some(hook));
        Some(params)
    }

    /// Entrada sobre el lienzo cuando la herramienta está activa.
    pub(crate) fn blend_input(&mut self, ctx: &egui::Context, response: &egui::Response, cv: CanvasView) {
        if self.ui.blend.tool == BlendTool::Clone && !self.doc.is_stroking() {
            let (alt, pressed) = ctx.input(|i| (i.modifiers.alt, i.pointer.primary_pressed()));
            if pressed {
                if let Some(p) = ctx.input(|i| i.pointer.interact_pos()).filter(|p| cv.panel.contains(*p)) {
                    if alt {
                        // Alt + clic: fija el origen y reinicia el desplazamiento.
                        let d = self.to_doc(cv, p);
                        self.ui.blend.clone_src = Some([d.x, d.y]);
                        self.ui.blend.clone_offset = None;
                        self.status_msg = format!("Origen del tampón: {:.0}, {:.0}", d.x, d.y);
                        return;
                    }
                    if self.ui.blend.clone_src.is_none() {
                        self.status_msg = "Tampón de clonar: Alt + clic para fijar el origen".into();
                        return;
                    }
                }
            }
            if alt {
                return;
            }
        }
        self.brush_input(ctx, response, cv.paper, cv.center, cv.doc_w, cv.doc_h);
    }

    /// Superposición sobre el lienzo (siempre se llama; dibuja solo si hace falta).
    pub(crate) fn blend_overlay(&mut self, ctx: &egui::Context, painter: &egui::Painter, cv: CanvasView) {
        if self.tool_mode != ToolMode::Blend {
            return;
        }
        let Some(h) = ctx.input(|i| i.pointer.hover_pos()) else { return };
        if !cv.panel.contains(h) {
            return;
        }
        let c = self.to_doc(cv, h);
        let r_doc = self.ui.blend.cur().size * 0.5;
        let e = self.to_screen(cv, Pos2::new(c.x + r_doc, c.y));
        let r = (e - h).length().max(2.0);
        painter.circle_stroke(h, r, Stroke::new(2.5_f32, Color32::from_black_alpha(110)));
        painter.circle_stroke(h, r, Stroke::new(1.0_f32, Color32::WHITE));
        painter.circle_filled(h, 1.5, Color32::WHITE);
        if self.ui.blend.tool == BlendTool::Clone {
            let b = &self.ui.blend;
            // El origen sigue al cursor con el desplazamiento fijado; antes del primer trazo, es el punto marcado.
            let src = match (b.clone_offset, b.clone_src) {
                (Some(o), _) if b.aligned || self.doc.is_stroking() => Some([c.x + o[0], c.y + o[1]]),
                (_, Some(s)) => Some(s),
                _ => None,
            };
            if let Some(s) = src {
                let sp = self.to_screen(cv, Pos2::new(s[0], s[1]));
                for (w, col) in [(3.0_f32, Color32::from_black_alpha(140)), (1.2_f32, Color32::from_rgb(255, 90, 90))] {
                    painter.line_segment([sp - Vec2::new(9.0, 0.0), sp + Vec2::new(9.0, 0.0)], Stroke::new(w, col));
                    painter.line_segment([sp - Vec2::new(0.0, 9.0), sp + Vec2::new(0.0, 9.0)], Stroke::new(w, col));
                    painter.circle_stroke(sp, r, Stroke::new(w * 0.6, col));
                }
            }
        }
    }

    /// Panel "Subherramientas".
    pub(crate) fn blend_subtools(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 6)).show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(0.0, 3.0);
            for t in BlendTool::ALL {
                if subtool_row(ui, t.name(), self.ui.blend.tool == t).clicked() {
                    self.ui.blend.tool = t;
                }
            }
        });
    }

    /// Panel "Propiedad de herramienta".
    pub(crate) fn blend_properties(&mut self, ui: &mut egui::Ui) {
        let b = &mut self.ui.blend;
        let tool = b.tool;
        egui::Grid::new("blend_props").num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            let c = b.cur_mut();
            ui.label("Tamaño");
            ui.add(egui::Slider::new(&mut c.size, 2.0..=500.0).logarithmic(true));
            ui.end_row();
            ui.label(if tool == BlendTool::Clone { "Opacidad" } else { "Fuerza" });
            ui.add(egui::Slider::new(&mut c.strength, 1.0..=100.0));
            ui.end_row();
            ui.label("Dureza");
            ui.add(egui::Slider::new(&mut c.hardness, 0.0..=100.0));
            ui.end_row();
        });
        ui.checkbox(&mut b.pressure_size, "Presión del lápiz afecta el tamaño");
        ui.checkbox(&mut b.pressure_strength, "Presión del lápiz afecta la fuerza");
        if tool == BlendTool::Clone {
            ui.checkbox(&mut b.aligned, "Alineado (conservar el desplazamiento)");
            let txt = match b.clone_src {
                Some(s) => format!("Origen: {:.0}, {:.0}", s[0], s[1]),
                None => "Alt + clic en el lienzo para fijar el origen".to_string(),
            };
            ui.label(egui::RichText::new(txt).color(pal::TEXT_DIM()).size(11.0));
        }
        ui.add_space(4.0);
        ui.label(egui::RichText::new(tool.name()).color(pal::TEXT_DIM()).size(11.0));
    }

    /// Atajos propios (se llama cada frame si no se está escribiendo).
    pub(crate) fn blend_shortcuts(&mut self, ctx: &egui::Context) {
        if self.tool_mode != ToolMode::Blend {
            return;
        }
        use egui::{Key, Modifiers};
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::OpenBracket)) {
            let c = self.ui.blend.cur_mut();
            c.size = (c.size * 0.85).max(2.0);
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::CloseBracket)) {
            let c = self.ui.blend.cur_mut();
            c.size = (c.size / 0.85).min(500.0);
        }
    }
}
