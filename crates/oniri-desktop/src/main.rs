#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appearance;
mod brush;
mod canvas_texture;
mod clipboard;
mod brush_engine;
mod io;
mod io_clip;
mod mcp;
mod document;
mod metrics;
mod pen;
mod shortcuts;
mod telemetry;
mod theme;
mod tiles;
mod ui;
mod updater;
mod viewport;
mod workspace;

use brush::{BrushPreset, BrushSettings, StrokeTracker};
use brush_engine::TipShape;
use document::{BlendMode, Document};
use eframe::egui;
use metrics::Metrics;
use std::sync::Arc;
use std::time::{Duration, Instant};
use theme::palette as pal;
use viewport::ViewportState;

#[derive(PartialEq, Clone, Copy, Debug)]
pub enum ToolMode {
    Brush,
    /// Pincel vectorial (siempre traza curvas editables).
    VectorBrush,
    Eraser,
    Eyedropper,
    Fill,
    Pan,
    /// Área de selección (rectángulo, elipse, lazo, polilínea, pincel): `ui/tool_select.rs`.
    Select,
    /// Selección automática (varita): `ui/tool_select.rs`.
    AutoSelect,
    /// Mover contenido de la capa / Transformar (Ctrl+T): `ui/tool_transform.rs`.
    Move,
    /// Figura (línea, rectángulo, elipse, polilínea): `ui/tool_shape.rs`.
    Shape,
    /// Rotar la vista: `ui/tool_shape.rs`.
    Rotate,
    /// Degradado: `ui/tool_gradient.rs`.
    Gradient,
    /// Reglas (simetría, perspectiva, lineal, velocidad): `ui/tool_ruler.rs`.
    Ruler,
    /// Licuar: `ui/tool_liquify.rs`.
    Liquify,
    /// Difuminar / desenfocar / dedo / tampón: `ui/tool_blend.rs`.
    Blend,
    /// Texto: `ui/tool_text.rs`.
    Text,
    /// Corrección vectorial: `ui/tool_vector.rs`.
    VectorEdit,
    /// Huesos / Armadura 2D: `ui/tool_bone.rs`.
    Bone,
}

/// Geometría del lienzo en pantalla para las herramientas (conversión doc ↔ pantalla).
#[derive(Clone, Copy, Debug)]
pub(crate) struct CanvasView {
    pub center: egui::Pos2,
    pub doc_w: f32,
    pub doc_h: f32,
    /// Rectángulo del panel central (zona de entrada).
    pub panel: egui::Rect,
    /// Rectángulo del papel en pantalla (sin rotación).
    pub paper: egui::Rect,
}

impl OniriApp {
    /// Pantalla → documento (sin recortar al lienzo).
    pub(crate) fn to_doc(&self, cv: CanvasView, p: egui::Pos2) -> egui::Pos2 {
        self.viewport.screen_to_doc_unclamped(p, cv.center, cv.doc_w, cv.doc_h)
    }
    /// Documento → pantalla.
    pub(crate) fn to_screen(&self, cv: CanvasView, p: egui::Pos2) -> egui::Pos2 {
        self.viewport.doc_to_screen(p, cv.center, cv.doc_w, cv.doc_h)
    }
}

/// Redimensionado del pincel en curso (Ctrl+Alt+arrastrar).
#[derive(Clone, Copy, Debug)]
struct BrushResize {
    /// Punto de pantalla donde se pulsó (ancla del cursor).
    start: egui::Pos2,
    start_size: f32,
}

/// ¿El trazo borra? `(goma || tinta transparente) ^ máscara`; la herramienta Difuminar nunca.
fn stroke_erase(blend_tool: bool, eraser_preset: bool, transparent: bool, editing_mask: bool) -> bool {
    !blend_tool && ((eraser_preset || transparent) ^ editing_mask)
}

/// Un evento `Touch` (lápiz o dedo) del frame, ya combinado con la muestra propia del lápiz.
#[derive(Clone, Copy, Debug)]
struct TouchPoint {
    id: egui::TouchId,
    phase: egui::TouchPhase,
    /// Posición en pantalla (sub-píxel cuando la muestra nativa lo informa).
    pos: egui::Pos2,
    /// Presión efectiva (con la curva global si es un lápiz).
    pressure: f32,
    /// Presión cruda de la muestra propia del lápiz mientras toca (`None`: dedo o sin muestra).
    raw: Option<f32>,
    /// Inclinación con la dirección en pantalla.
    tilt: pen::StrokeTilt,
    /// Extremo borrador del lápiz.
    eraser: bool,
    /// Marca de tiempo monótona en microsegundos (`0` si no está disponible).
    time_us: u64,
}

/// Evento de puntero/ratón del frame en estricto orden cronológico.
#[derive(Clone, Copy, Debug)]
enum PointerStep {
    Down(egui::Pos2),
    Move(egui::Pos2),
    Up(egui::Pos2),
}

/// Datos del lápiz del trazo en curso (por defecto: ratón, sin inclinación ni borrador).
#[derive(Clone, Copy, Debug, Default)]
struct PenStroke {
    /// Puntero que dibuja (`None` = ratón o trazo generado).
    touch: Option<egui::TouchId>,
    /// Trazo iniciado/dirigido por lápiz en modo ratón (p. ej. Wintab `CXO_SYSTEM`).
    pen_mouse: bool,
    /// Inclinación más reciente, con la dirección en el documento.
    tilt: pen::StrokeTilt,
    eraser: bool,
}

/// Tamaño durante Ctrl+Alt+arrastrar: `dx` es el desplazamiento horizontal en pantalla.
fn resized_brush_size(start_size: f32, dx: f32) -> f32 {
    (start_size + dx * 0.5).clamp(1.0, 200.0)
}

/// Contorno cerrado del cursor como desplazamientos en px de documento respecto al centro, con la
/// misma geometría de punta que el motor (rectángulo o elipse, grosor y rotación base).
/// `min_radius` (px de documento) garantiza un tamaño visible en pantalla.
fn brush_outline(shape: TipShape, diameter: f32, thickness: f32, rotation_deg: f32, min_radius: f32) -> Vec<egui::Vec2> {
    let r = (diameter * 0.5).max(min_radius);
    let thick = thickness.clamp(0.05, 1.0);
    let (sn, cs) = rotation_deg.to_radians().sin_cos();
    let rot = |u: f32, v: f32| egui::vec2(u * cs - v * sn, u * sn + v * cs);
    if shape == TipShape::Square {
        let b = (r * thick).max(0.8).max(min_radius * 0.5);
        vec![rot(-r, -b), rot(r, -b), rot(r, b), rot(-r, b)]
    } else {
        let b = (r * thick).max(min_radius * 0.5);
        const N: usize = 64;
        (0..N)
            .map(|i| {
                let a = i as f32 / N as f32 * std::f32::consts::TAU;
                rot(a.cos() * r, a.sin() * b)
            })
            .collect()
    }
}

/// Contornos del cursor: la silueta real en las puntas de imagen y de patrón; la figura
/// geométrica en el resto. Usa la misma transformación que el motor (grosor y luego giro).
fn cursor_loops(shape: TipShape, diameter: f32, thickness: f32, rotation_deg: f32, min_radius: f32) -> Vec<Vec<egui::Vec2>> {
    let loops: &[Vec<[f32; 2]>] = match shape {
        TipShape::Image(t) => brush_engine::tip::tip_outline(t),
        TipShape::Pattern(t) => brush_engine::decoration::pattern_outline(t),
        _ => &[],
    };
    if loops.is_empty() {
        return vec![brush_outline(shape, diameter, thickness, rotation_deg, min_radius)];
    }
    let r = (diameter * 0.5).max(min_radius);
    let b = (r * thickness.clamp(0.05, 1.0)).max(min_radius * 0.5);
    let (sn, cs) = rotation_deg.to_radians().sin_cos();
    loops
        .iter()
        .map(|l| l.iter().map(|p| {
            let (u, v) = (p[0] * r, p[1] * b);
            egui::vec2(u * cs - v * sn, u * sn + v * cs)
        }).collect())
        .collect()
}

/// Modo benchmark (`--bench [segundos] [salida.json]`): simula un lápiz a 240 Hz dibujando
/// trazos continuos sobre varias capas, mide y escribe un JSON con las métricas.
struct Bench {
    start: Instant,
    duration: Duration,
    out_path: String,
    samples_done: u64,
    strokes: u32,
    stroke_open: bool,
    /// Instante en que se pidió la captura interna de la ventana (fase final).
    shot_requested_at: Option<f32>,
}

pub struct OniriApp {
    doc: Document,
    fps: u32,
    is_playing: bool,
    /// Al llegar al fin del rango: volver al inicio (`true`) o detenerse.
    loop_playback: bool,
    last_playback_tick: Instant,

    tool_mode: ToolMode,
    brush_settings: BrushSettings,
    brush_color: [f32; 3],
    /// Color secundario (widget de color del riel) y colores recientes.
    secondary_color: [f32; 3],
    /// Ranura de color transparente (tecla C): el trazo de Pincel/Goma borra con su punta.
    transparent_ink: bool,
    /// Redimensionado del pincel en curso (Ctrl+Alt+arrastrar).
    brush_resize: Option<BrushResize>,
    recent_colors: Vec<[f32; 3]>,
    /// Opciones y motor del relleno (el motor reserva sus búferes al primer uso).
    fill_opts: document::FillOptions,
    fill_engine: Option<oniri_brush_core::SmartFillCore>,
    /// Última presión del lápiz y si la entrada actual viene de un lápiz (no ratón).
    pen_pressure: f32,
    pen_active: bool,
    /// Ajustes globales del lápiz (`pen.json`).
    pub(crate) pen_settings: pen::PenSettings,
    /// Atajos de teclado y ajustes de navegación (`controls.json`).
    pub(crate) controls: shortcuts::Controls,
    /// Acciones del frame (búfer reutilizado: sin reservas por frame).
    pub(crate) key_actions: Vec<shortcuts::Action>,
    /// Última muestra del lápiz, también al flotar (`None` hasta la primera).
    pub(crate) pen_live: Option<pen::PenSample>,
    /// Instante en que llegó la última muestra nativa del lápiz (para acoplar Wintab/ratón).
    pen_last_at: Option<Instant>,
    /// Muestras del lápiz recibidas en este frame, en orden (búfer reutilizado).
    pub(crate) pen_frame: Vec<pen::PenEntry>,
    /// Eventos `Touch` del frame ya resueltos (búfer reutilizado).
    touch_points: Vec<TouchPoint>,
    /// Último puntero reconocido como sensible a la presión.
    pressure_touch: Option<egui::TouchId>,
    pen_stroke: PenStroke,
    /// Estado de los paneles de la interfaz.
    ui: ui::UiState,
    /// Apariencia configurable (Ventana › Apariencia): colores, tipografía, disposición.
    appearance: appearance::Appearance,
    stroke_tracker: StrokeTracker,

    viewport: ViewportState,
    viewport_initialized: bool,
    /// Área del lienzo en el cuadro anterior (para ajustar sólo con un área estable).
    last_canvas_rect: egui::Rect,
    /// Centro del panel del lienzo en el último frame (pivote del zoom por menú/atajo).
    last_canvas_center: egui::Pos2,
    canvas_texture: canvas_texture::CanvasTexture,
    playback_cache: document::PlaybackCache,

    metrics: Metrics,
    show_metrics: bool,
    bench: Option<Bench>,
    status_msg: String,
}

impl OniriApp {
    fn new(bench: Option<Bench>, appearance: appearance::Appearance) -> Self {
        let mut doc = Document::new(1920, 1080);
        if bench.is_some() {
            // Escena realista: línea + color en multiplicar recortado + luces en añadir (brillo).
            doc.add_layer(false);
            doc.layers[doc.active].name = "Sombras".into();
            doc.layers[doc.active].blend = BlendMode::Multiply;
            doc.layers[doc.active].clip_below = true;
            doc.add_layer(false);
            doc.layers[doc.active].name = "Luces".into();
            doc.layers[doc.active].blend = BlendMode::AddGlow;
            doc.active = 1;
        }
        let mut app = Self {
            doc,
            fps: 12,
            is_playing: false,
            loop_playback: true,
            last_playback_tick: Instant::now(),
            tool_mode: ToolMode::Brush,
            brush_settings: BrushSettings::from_preset(BrushPreset::GPen),
            brush_color: [0.12, 0.11, 0.18],
            secondary_color: [1.0, 1.0, 1.0],
            recent_colors: Vec::new(),
            transparent_ink: false,
            brush_resize: None,
            ui: ui::UiState::default(),
            appearance,
            fill_opts: document::FillOptions::default(),
            fill_engine: None,
            pen_pressure: 1.0,
            pen_active: false,
            pen_settings: pen::PenSettings::default(),
            controls: shortcuts::Controls::default(),
            key_actions: Vec::new(),
            pen_live: None,
            pen_last_at: None,
            pen_frame: Vec::with_capacity(pen::CAPACITY),
            touch_points: Vec::new(),
            pressure_touch: None,
            pen_stroke: PenStroke::default(),
            stroke_tracker: StrokeTracker::default(),
            viewport: ViewportState::default(),
            viewport_initialized: false,
            last_canvas_rect: egui::Rect::NOTHING,
            last_canvas_center: egui::Pos2::ZERO,
            canvas_texture: Default::default(),
            playback_cache: document::PlaybackCache::default(),
            metrics: Metrics::new(),
            show_metrics: bench.is_some(),
            bench,
            status_msg: "Listo".to_string(),
        };
        app.init_tabs();
        app.mark_saved();
        app
    }

    /// Configura la ruta del portapapeles de grupo de cels compartido entre procesos.
    pub(crate) fn init_shared_clipboard(&mut self, path: std::path::PathBuf) {
        self.ui.shared_clip.disk_path = Some(path);
    }

    /// Añade el color actual al inicio de los recientes (sin duplicados, máx. 12).
    pub(crate) fn push_recent_color(&mut self) {
        let c = self.brush_color;
        self.recent_colors.retain(|r| r != &c);
        self.recent_colors.insert(0, c);
        self.recent_colors.truncate(12);
    }

    /// ¿Se dibuja con transparente? Solo afecta a Pincel/Goma: figuras y Difuminar (que también
    /// pasan por `stroke_begin`) usan el color real.
    pub(crate) fn ink_transparent(&self) -> bool {
        self.transparent_ink && matches!(self.tool_mode, ToolMode::Brush | ToolMode::Eraser)
    }

    /// Intercambia principal y secundario (tecla X y botones). En transparente solo vuelve al color.
    pub(crate) fn swap_colors(&mut self) {
        if self.transparent_ink {
            self.transparent_ink = false;
        } else {
            std::mem::swap(&mut self.brush_color, &mut self.secondary_color);
        }
        self.sync_rail_picker();
    }

    pub(crate) fn color_u8(&self) -> [u8; 4] {
        [
            (self.brush_color[0] * 255.0) as u8,
            (self.brush_color[1] * 255.0) as u8,
            (self.brush_color[2] * 255.0) as u8,
            255,
        ]
    }

    // ----- Trazo (compartido por el puntero real y el benchmark) -------------

    /// Selecciona la herramienta Pincel vectorial (si estaba en goma, vuelve a Plumilla G).
    pub(crate) fn select_vector_brush(&mut self) {
        if self.brush_settings.preset.is_eraser() {
            self.set_preset(BrushPreset::GPen);
        }
        self.tool_mode = ToolMode::VectorBrush;
    }

    /// Asegura una capa del tipo pedido (raster o vectorial) para separar Pincel normal vs Vectorial.
    pub(crate) fn ensure_stroke_layer_for_mode(&mut self, want_vector: bool) {
        if self.doc.editing_mask() {
            return;
        }
        let cur_ok = self.doc.active_layer().is_some_and(|l| !l.folder && l.paper.is_none() && l.vector == want_vector && !self.doc.is_locked(self.doc.active));
        if cur_ok {
            return;
        }
        let is_anim = self.doc.active_layer().is_some_and(|l| l.animated);
        // Busca primero una capa desbloqueada y visible del tipo deseado (preferiblemente la más cercana arriba).
        if let Some(idx) = self.doc.layers.iter().enumerate().rev().find(|(i, l)| {
            !l.folder && l.paper.is_none() && l.visible && l.vector == want_vector && !self.doc.is_locked(*i)
        }).map(|(i, _)| i) {
            self.doc.active = idx;
            return;
        }
        if want_vector {
            let name = if is_anim { "Animación vectorial" } else { "Capa vectorial" };
            self.doc.add_vector_layer(name, is_anim);
        } else {
            self.doc.add_layer(is_anim);
        }
    }

    pub(crate) fn stroke_begin(&mut self, pos: egui::Pos2, pressure: f32) {
        self.stroke_begin_timed(pos, pressure, pen::now_us());
    }

    pub(crate) fn stroke_begin_timed(&mut self, pos: egui::Pos2, pressure: f32, time_us: u64) {
        // La goma, la tinta transparente y las herramientas de difuminar solo actúan sobre lo que
        // ya hay: en un frame vacío no crean cel.
        let eraser = self.brush_settings.preset.is_eraser() || self.pen_stroke.eraser;
        let is_erasing = eraser || self.ink_transparent();
        let alters = match self.tool_mode {
            ToolMode::Blend => self.ui.blend_only_alters(),
            _ => is_erasing,
        };
        if !self.doc.editing_mask() && !is_erasing {
            if self.tool_mode == ToolMode::VectorBrush {
                self.ensure_stroke_layer_for_mode(true);
            } else if self.tool_mode == ToolMode::Brush {
                self.ensure_stroke_layer_for_mode(false);
            }
        }
        if matches!(self.tool_mode, ToolMode::VectorBrush | ToolMode::Eraser)
            && self.doc.active_is_vector()
            && self.vector_freehand_begin(pos, pressure, is_erasing)
        {
            if self.is_vector_freehand_active() && !self.is_vector_freehand_erasing() {
                let [lx, ly] = self.doc.screen_doc_to_active_layer([pos.x, pos.y]);
                let lp = self.ruler_begin_stroke(egui::pos2(lx, ly));
                self.stroke_tracker.begin_timed(lp, pressure, time_us);
                self.stroke_tracker.stabilizer.set_finish_line(self.brush_settings.finish_line);
                if self.pen_settings.low_latency_timer {
                    pen::set_high_res_timer(true);
                }
            }
            return;
        }
        let intent = if alters { document::StrokeIntent::Erase } else { document::StrokeIntent::Paint };
        if let Err(e) = self.doc.begin_stroke_for(intent) {
            self.status_msg = e.to_string();
            self.pen_stroke = PenStroke::default();
            return;
        }
        if self.pen_settings.low_latency_timer {
            pen::set_high_res_timer(true);
        }
        self.stroke_tracker.engine.tilt = self.pen_stroke.tilt.amount;
        self.stroke_tracker.engine.azimuth = self.pen_stroke.tilt.azimuth;
        let [lx, ly] = self.doc.screen_doc_to_active_layer([pos.x, pos.y]);
        let pos = self.ruler_begin_stroke(egui::pos2(lx, ly)); // gancho regla: ajuste al inicio
        let t0 = Instant::now();
        self.stroke_tracker.begin_timed(pos, pressure, time_us);
        self.stroke_tracker.stabilizer.set_finish_line(self.brush_settings.finish_line);
        let color = self.color_u8();
        // Herramienta Difuminar: parámetros propios; si no, gancho de mezcla de color del pincel.
        let blend_params = self.blend_stroke_setup(pos);
        // En máscara: el pincel revela (borra ocultación) y el borrador oculta.
        // El extremo borrador del lápiz cuenta como goma.
        let erase = stroke_erase(blend_params.is_some(), eraser, self.ink_transparent(), self.doc.editing_mask());
        let dirty = {
            let tracker = &mut self.stroke_tracker;
            let params = blend_params.as_ref().unwrap_or(&self.brush_settings.params);
            self.doc.stroke_canvas().and_then(|mut c| tracker.engine.begin(&mut c, params, color, erase, pos, pressure))
        };
        if let Some(r) = dirty {
            self.doc.after_stamp(r);
        }
        self.ruler_mirror_dab(pos, pressure); // gancho regla: sello simétrico inicial
        self.metrics.record_stroke_ms(t0.elapsed().as_secs_f32() * 1000.0);
    }

    fn stabilizer_cfg(&self, is_pen: bool) -> oniri_brush_core::StabilizerConfig {
        let s = &self.brush_settings;
        let delay_doc = if s.delay_enabled {
            s.delay_radius.clamp(5.0, 200.0) / self.viewport.zoom.max(0.01)
        } else {
            0.0
        };
        oniri_brush_core::StabilizerConfig {
            stabilization: s.stabilization,
            zoom: self.viewport.zoom.max(0.05),
            by_speed: s.stabilize_by_speed,
            by_zoom: s.stabilize_by_zoom,
            smooth_pressure: s.smooth_pressure,
            delay_radius_doc: delay_doc,
            finish_line: s.finish_line,
            stickness: s.stickness,
            is_pen,
        }
    }

    pub(crate) fn stroke_move(&mut self, pos: egui::Pos2, pressure: f32, is_pen: bool) {
        self.stroke_move_timed(pos, pressure, is_pen, pen::now_us());
    }

    pub(crate) fn stroke_move_timed(&mut self, pos: egui::Pos2, pressure: f32, is_pen: bool, time_us: u64) {
        let cfg = self.stabilizer_cfg(is_pen);
        if self.is_vector_freehand_active() {
            if self.is_vector_freehand_erasing() {
                self.vector_freehand_move(pos, pressure);
            } else {
                let [lx, ly] = self.doc.screen_doc_to_active_layer([pos.x, pos.y]);
                let lp = self.ruler_snap(egui::pos2(lx, ly));
                let n = self.stroke_tracker.stabilizer.add_raw_point_timed(lp.x, lp.y, pressure, time_us, cfg);
                self.push_stabilized_to_vector(n);
            }
            return;
        }
        if !self.doc.is_stroking() {
            return;
        }
        let [lx, ly] = self.doc.screen_doc_to_active_layer([pos.x, pos.y]);
        let pos = self.ruler_snap(egui::pos2(lx, ly)); // gancho regla: ajuste magnético
        let n = self.stroke_tracker.stabilizer.add_raw_point_timed(pos.x, pos.y, pressure, time_us, cfg);
        self.stroke_tracker.engine.external_speed = Some((self.stroke_tracker.stabilizer.screen_speed_px_s() / 1600.0).clamp(0.0, 1.0));
        self.stamp_emitted(n);
    }

    pub(crate) fn stroke_end(&mut self) {
        pen::set_high_res_timer(false);
        if self.is_vector_freehand_active() {
            if !self.is_vector_freehand_erasing() {
                let n = self.stroke_tracker.stabilizer.flush_tail_timed();
                self.push_stabilized_to_vector(n);
            }
            self.vector_freehand_end();
            self.stroke_tracker.reset();
            self.pen_stroke = PenStroke::default();
            return;
        }
        if self.doc.is_stroking() {
            let n = self.stroke_tracker.stabilizer.flush_tail_timed();
            self.stamp_emitted(n);
            // Borde acuoso y recomposición final del trazo.
            let fin = {
                let tracker = &mut self.stroke_tracker;
                self.doc.stroke_canvas().and_then(|mut c| tracker.engine.finish(&mut c))
            };
            if let Some(r) = fin {
                self.doc.after_stamp(r);
            }
            self.doc.end_stroke();
            self.ui.bug_report.telemetry.counters.strokes = self.ui.bug_report.telemetry.counters.strokes.saturating_add(1);
        }
        self.stroke_tracker.reset();
        self.pen_stroke = PenStroke::default();
    }

    fn push_stabilized_to_vector(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        let total_len = self.stroke_tracker.stabilizer.get_emitted_len();
        let ptr = self.stroke_tracker.stabilizer.get_emitted_ptr();
        // SAFETY: el estabilizador mantiene vivo su búfer de puntos emitidos hasta la próxima llamada mutable.
        let points: Vec<f32> = unsafe { std::slice::from_raw_parts(ptr, total_len) }[..count * 3].to_vec();
        for p in points.chunks_exact(3) {
            self.vector_freehand_push_local([p[0], p[1]], p[2]);
        }
    }

    fn stamp_emitted(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        let t0 = Instant::now();
        let total_len = self.stroke_tracker.stabilizer.get_emitted_len();
        let ptr = self.stroke_tracker.stabilizer.get_emitted_ptr();
        // SAFETY: el estabilizador mantiene vivo su búfer de puntos emitidos hasta la próxima llamada mutable.
        let points: Vec<f32> = unsafe { std::slice::from_raw_parts(ptr, total_len) }[..count * 3].to_vec();
        let mut dirty: Option<document::Rect> = None;
        {
            let engine = &mut self.stroke_tracker.engine;
            let Some(mut canvas) = self.doc.stroke_canvas() else { return };
            // El estabilizador no transporta la inclinación: se reparte entre los puntos emitidos,
            // desde la ya aplicada hasta la de la última muestra.
            let from = pen::StrokeTilt { amount: engine.tilt, azimuth: engine.azimuth };
            for (i, p) in points.chunks_exact(3).enumerate() {
                let tilt = from.lerp(self.pen_stroke.tilt, (i + 1) as f32 / count as f32);
                (engine.tilt, engine.azimuth) = (tilt.amount, tilt.azimuth);
                if let Some(r) = engine.move_to(&mut canvas, egui::pos2(p[0], p[1]), p[2]) {
                    dirty = Some(document::rect_union(dirty, r));
                }
            }
        }
        if let Some(r) = dirty {
            self.doc.after_stamp(r);
        }
        self.ruler_mirror_points(&points); // gancho regla: copias simétricas
        self.metrics.record_stroke_ms(t0.elapsed().as_secs_f32() * 1000.0);
    }

    // ----- Composición + subida parcial a GPU --------------------------------

    fn sync_canvas_texture(&mut self, ctx: &egui::Context) {
        // El tamaño del documento puede cambiar (lienzo / resolución / rotar, también al deshacer).
        let size = [self.doc.width, self.doc.height];
        if self.canvas_texture.size().is_some_and(|s| s != size) {
            self.canvas_texture.reset();
            self.viewport_initialized = false;
        }
        if self.canvas_texture.size().is_none() {
            self.doc.mark_all_dirty();
        }
        self.playback_cache.prune_stale(self.doc.edit_serial());
        if self.is_playing && self.playback_cache.enabled && self.doc.dirty_is_full() {
            let key = document::CacheKey {
                frame: self.doc.frame,
                serial: self.doc.edit_serial(),
                camera_preview: self.doc.camera.enabled && self.doc.camera.preview,
                onion_hash: self.doc.onion_signature(),
                visual_hash: self.doc.visual_signature(),
                half_res: self.playback_cache.half_res,
            };
            if self.playback_cache.get(key, &mut self.doc.composite, size[0], size[1]) {
                self.doc.clear_dirty();
                let t1 = Instant::now();
                let bytes = self.canvas_texture.upload(ctx, size, &self.doc.composite, [0, 0, size[0], size[1]]);
                self.metrics.record_upload(t1.elapsed().as_secs_f32() * 1000.0, bytes);
                return;
            }
            let t0 = Instant::now();
            let Some(r) = self.doc.composite_dirty() else { return };
            self.metrics.record_composite_ms(t0.elapsed().as_secs_f32() * 1000.0);
            self.playback_cache.put(key, &self.doc.composite, size[0], size[1]);
            let t1 = Instant::now();
            let bytes = self.canvas_texture.upload(ctx, size, &self.doc.composite, r);
            self.metrics.record_upload(t1.elapsed().as_secs_f32() * 1000.0, bytes);
            return;
        }
        let t0 = Instant::now();
        let Some(r) = self.doc.composite_dirty() else { return };
        self.metrics.record_composite_ms(t0.elapsed().as_secs_f32() * 1000.0);

        let t1 = Instant::now();
        let bytes = self.canvas_texture.upload(ctx, size, &self.doc.composite, r);
        self.metrics.record_upload(t1.elapsed().as_secs_f32() * 1000.0, bytes);
    }

    /// Mueve el cabezal a cualquier frame de la extensión editable, dentro o fuera del rango de
    /// reproducción.
    pub(crate) fn set_frame(&mut self, frame: i32) {
        let f = frame.clamp(document::MIN_START_FRAME, document::MAX_FRAME);
        if f != self.doc.frame {
            if self.doc.is_transforming() {
                self.tf_commit();
            }
            if !self.doc.is_stroking() {
                self.doc.set_frame(f);
            }
        }
    }

    /// Muestra en la barra de estado el aviso de cel creado automáticamente.
    pub(crate) fn poll_cel_notice(&mut self) -> bool {
        let Some(n) = self.doc.take_cel_notice() else { return false };
        self.status_msg = n;
        true
    }

    /// Rango de reproducción.
    pub(crate) fn frame_range(&self) -> document::FrameRange {
        self.doc.playback_range()
    }

    /// Reproducir / pausar. Al arrancar fuera del rango se empieza por su inicio.
    pub(crate) fn toggle_play(&mut self) {
        self.is_playing = !self.is_playing;
        if self.is_playing {
            let f = self.frame_range().play_from(self.doc.frame, self.loop_playback);
            self.set_frame(f);
            self.last_playback_tick = Instant::now();
        }
    }

    /// Avanza un frame de reproducción (o la detiene al final si no hay bucle).
    fn playback_step(&mut self) {
        match self.frame_range().next_playback_frame(self.doc.frame, self.loop_playback) {
            Some(f) => self.set_frame(f),
            None => self.is_playing = false,
        }
    }

    // ----- Benchmark -----------------------------------------------------------

    fn bench_tick(&mut self, ctx: &egui::Context) {
        let Some(b) = self.bench.as_mut() else { return };
        let t = b.start.elapsed().as_secs_f32();
        if t >= b.duration.as_secs_f32() {
            // Fase final: captura interna de la ventana (no toca el escritorio del usuario).
            if let Some(req) = b.shot_requested_at {
                let shot = ctx.input(|i| {
                    i.events.iter().find_map(|e| match e {
                        egui::Event::Screenshot { image, .. } => Some(image.clone()),
                        _ => None,
                    })
                });
                if let Some(img) = shot {
                    let png = b.out_path.trim_end_matches(".json").to_string() + ".png";
                    let _ = image::save_buffer(png, img.as_raw(), img.width() as u32, img.height() as u32, image::ExtendedColorType::Rgba8);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else if t - req > 3.0 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ctx.request_repaint();
                return;
            }
            if b.stroke_open {
                b.stroke_open = false;
                self.stroke_end();
            }
            // Prueba de exposición: el cel del frame 2 de "Capa 1" se extiende a 4 frames.
            self.doc.active = 1;
            let _ = self.doc.anim_set_duration(2, 4);
            // Prueba del relleno: capa "Color" bajo la línea, rellenando con referencia a todas las capas.
            self.doc.active = 1;
            self.doc.add_layer(true);
            self.doc.layers[self.doc.active].name = "Color".into();
            self.doc.move_active(-1);
            self.tool_mode = ToolMode::Fill;
            self.brush_color = [0.78, 0.72, 0.98];
            let opts = document::FillOptions { close_gap: 3, ..Default::default() };
            let engine = self.fill_engine.get_or_insert_with(oniri_brush_core::SmartFillCore::new);
            let tf = Instant::now();
            let color = [199, 184, 250, 255];
            let filled = self.doc.fill_at(self.doc.width as f32 * 0.5, self.doc.height as f32 * 0.5, color, &opts, engine).unwrap_or(0);
            let fill_ms = tf.elapsed().as_secs_f32() * 1000.0;
            // Fase 1: tiempos de edición (copiar/pegar/voltear/rotar/difuminar) sobre "Capa 1".
            let mut p1 = String::new();
            if let Some(i) = self.doc.layers.iter().position(|l| l.name == "Capa 1") {
                self.doc.active = i;
                let ms = |t: Instant| t.elapsed().as_secs_f32() * 1000.0;
                let t0 = Instant::now();
                let _ = self.doc.flip_active(true);
                let flip = ms(t0);
                let t0 = Instant::now();
                let _ = self.doc.rotate_active(2);
                let rot = ms(t0);
                let t0 = Instant::now();
                let _ = self.doc.copy_selection();
                let copy = ms(t0);
                let t0 = Instant::now();
                let ok = self.doc.paste().is_ok();
                if ok {
                    self.doc.commit_transform(document::XForm { dx: -300.0, ..Default::default() }, document::ResampleMode::Nearest);
                }
                let paste = ms(t0);
                self.doc.active = i;
                self.doc.select_rect([200.0, 200.0, 900.0, 800.0], false, document::SelectMode::New);
                let t0 = Instant::now();
                self.doc.feather_selection(8.0);
                let feather = ms(t0);
                self.doc.deselect();
                p1 = format!(",\"flip_ms\":{flip:.1},\"rot180_ms\":{rot:.1},\"copy_ms\":{copy:.1},\"paste_commit_ms\":{paste:.1},\"feather8_ms\":{feather:.1}");
            }
            // Carpetas y máscaras: agrupa "Sombras" y "Luces", enmascara una capa y mide merge_visible.
            let p2;
            {
                let ms = |t: Instant| t.elapsed().as_secs_f32() * 1000.0;
                let ids: Vec<u32> = self.doc.layers.iter().filter(|l| l.name == "Sombras" || l.name == "Luces").map(|l| l.id).collect();
                if let Some(&first) = ids.first() {
                    // Ambas son contiguas en el bench; se agrupan sobre la superior.
                    if let Some(i) = self.doc.index_of(*ids.last().unwrap()) {
                        self.doc.active = i;
                        self.doc.group_active_into_folder();
                        if let Some(f) = self.doc.layers.iter().position(|l| l.folder) {
                            let _ = self.doc.move_layer_into(self.doc.index_of(first).unwrap_or(0), f);
                        }
                    }
                }
                if let Some(i) = self.doc.layers.iter().position(|l| l.name == "Capa 1") {
                    self.doc.active = i;
                    self.doc.select_rect([300.0, 200.0, 1000.0, 700.0], true, document::SelectMode::New);
                    let _ = self.doc.add_mask();
                    self.doc.deselect();
                    self.doc.edit_mask = false;
                }
                let t0 = Instant::now();
                let ok = self.doc.merge_visible(true).is_ok();
                let mv = ms(t0);
                let t0 = Instant::now();
                if ok {
                    self.doc.undo();
                }
                let mv_undo = ms(t0);
                p2 = format!(",\"merge_visible_ms\":{mv:.1},\"merge_visible_undo_ms\":{mv_undo:.1},\"merge_visible_ok\":{ok}");
            }
            // Operaciones de lienzo (cada una se deshace; el documento termina en su tamaño original).
            let p3;
            {
                let ms = |t: Instant| t.elapsed().as_secs_f32() * 1000.0;
                let (w0, h0) = (self.doc.width, self.doc.height);
                let t0 = Instant::now();
                let _ = self.doc.resize_canvas(w0 + 256, h0, (0, 0));
                let resize = ms(t0);
                self.doc.undo();
                let t0 = Instant::now();
                let _ = self.doc.rotate_canvas(1);
                let rot = ms(t0);
                self.doc.undo();
                let t0 = Instant::now();
                let _ = self.doc.change_resolution(w0 / 2, h0 / 2, document::ResampleMode::Bilinear);
                let res = ms(t0);
                self.doc.undo();
                self.canvas_texture.reset();
                p3 =format!(",\"canvas_resize_ms\":{resize:.1},\"canvas_rot_ms\":{rot:.1},\"canvas_res_ms\":{res:.1},\"canvas_size_ok\":{}", self.doc.width == w0 && self.doc.height == h0);
            }
            self.viewport.flip_x = true;
            self.viewport.show_grid = true;
            // Demostración visual de selección + transformar + rotar vista (para la captura).
            if let Some(i) = self.doc.layers.iter().position(|l| l.name == "Capa 1") {
                self.doc.active = i;
                let ts = Instant::now();
                self.doc.select_rect([760.0, 120.0, 1120.0, 560.0], true, document::SelectMode::New);
                let sel_ms = ts.elapsed().as_secs_f32() * 1000.0;
                let _ = self.begin_gizmo_with(document::XForm { dx: 420.0, dy: 60.0, sx: 1.25, sy: 1.25, rot: 0.35 });
                self.status_msg = format!("Selección elíptica en {:.1} ms", sel_ms);
            }
            self.viewport.rotation_rad = 5f32.to_radians();
            let b = self.bench.as_mut().unwrap();
            b.shot_requested_at = Some(t);
            let (layer_b, hist_b) = self.doc.memory_bytes();
            let json = format!(
                "{{\"fill_ms\":{:.1},\"fill_px\":{},\"metrics\":{},\"strokes\":{},\"samples\":{},\"layer_mb\":{:.2},\"history_mb\":{:.2},\"doc\":\"{}x{}\",\"layers\":{}{}{}{}}}",
                fill_ms,
                filled,
                self.metrics.snapshot().to_json(),
                b.strokes,
                b.samples_done,
                layer_b as f64 / 1048576.0,
                hist_b as f64 / 1048576.0,
                self.doc.width,
                self.doc.height,
                self.doc.layers.len(),
                p1,
                p2,
                p3
            );
            let _ = std::fs::write(&b.out_path, json);
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
            ctx.request_repaint();
            return;
        }
        // Pluma simulada a 240 Hz; cada trazo dura 1.2 s; cada 3 s se cambia de frame y capa.
        let target = (t * 240.0) as u64;
        let (w, h) = (self.doc.width as f32, self.doc.height as f32);
        while self.bench.as_ref().unwrap().samples_done < target {
            let b = self.bench.as_mut().unwrap();
            b.samples_done += 1;
            let st = b.samples_done as f32 / 240.0;
            let stroke_idx = (st / 1.2) as u32;
            let local = st - stroke_idx as f32 * 1.2;
            let open = b.stroke_open;
            let k = stroke_idx as f32 * 0.7;
            let pos = egui::pos2(
                w * (0.5 + 0.4 * (local * 2.1 + k).sin() * (0.6 + 0.4 * (k * 1.3).cos())),
                h * (0.5 + 0.4 * (local * 3.3 + k * 0.5).cos()),
            );
            let pressure = 0.3 + 0.7 * (local / 1.2 * std::f32::consts::PI).sin().abs();
            if local > 1.1 {
                if open {
                    b.stroke_open = false;
                    b.strokes += 1;
                    self.stroke_end();
                    let f = (stroke_idx as i32 / 3) % 4 + 1;
                    self.set_frame(f);
                    self.doc.active = 1 + (stroke_idx as usize % 3).min(self.doc.layers.len() - 2);
                    self.brush_settings.size = 6.0 + (stroke_idx % 5) as f32 * 10.0;
                }
            } else if !open {
                b.stroke_open = true;
                self.stroke_begin(pos, pressure);
            } else {
                self.stroke_move(pos, pressure, true);
            }
        }
        ctx.request_repaint();
    }

    fn canvas(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(pal::BG_DEEP())).show(ctx, |ui| {
            self.doc_tab_bar(ui);
            self.paint_canvas_workspace(ctx, ui);
        });
    }

    pub(crate) fn paint_active_canvas(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
        let rect = response.rect;
        let center = rect.center();
        let (doc_w, doc_h) = (self.doc.width as f32, self.doc.height as f32);

        // Marca de agua: logo muy tenue centrado en el panel, bajo el papel.
        if self.appearance.layout.show_watermark {
            theme::paint_onigiri_with(
                &painter,
                egui::Rect::from_center_size(center, egui::Vec2::splat(rect.width().min(rect.height()) / 3.0)),
                theme::palette::ACCENT_LAVENDER().gamma_multiply(0.045),
                1.0,
            );
        }

        // Los primeros cuadros (o tras cambiar la escala de la interfaz) pueden traer un
        // área provisional: sólo se ajusta cuando el área es estable entre dos cuadros.
        let stable = rect == self.last_canvas_rect;
        self.last_canvas_rect = rect;
        if !self.viewport_initialized && stable && rect.width() > 10.0 && rect.height() > 10.0 {
            self.viewport.fit_to_rect(rect, doc_w, doc_h);
            self.viewport_initialized = true;
        }
        // Con un diálogo modal abierto (lápiz, nuevo documento, aviso de cambios sin guardar),
        // el lienzo no recibe gestos ni trazos.
        let input_enabled = !self.modal_open();
        if input_enabled {
            let hand = self.hand_held(ctx);
            self.viewport.handle_navigation(ui, &response, center, hand, self.controls.nav);
        }

        let p0 = self.viewport.doc_to_screen(egui::pos2(0.0, 0.0), center, doc_w, doc_h);
        let p1 = self.viewport.doc_to_screen(egui::pos2(doc_w, doc_h), center, doc_w, doc_h);
        let canvas_rect = egui::Rect::from_two_pos(p0, p1);
        if self.viewport.rotation_rad == 0.0 {
            painter.rect_filled(canvas_rect.expand(5.0), 6.0, egui::Color32::from_rgba_unmultiplied(4, 2, 10, 110));
        }

        // La entrada se procesa ANTES de componer y subir la textura: el trazo aparece en
        // este mismo frame (un frame menos de latencia).
        let cv = CanvasView { center, doc_w, doc_h, panel: rect, paper: canvas_rect };
        self.last_canvas_center = center;
        if self.bench.is_none() && input_enabled {
            self.canvas_input(ctx, &response, canvas_rect, center, doc_w, doc_h);
        }

        self.sync_canvas_texture(ctx);
        // El papel se dibuja como malla con sus 4 esquinas transformadas: así la rotación de la
        // vista (herramienta Rotar) se aplica en GPU sin coste extra.
        let corners = [
            self.viewport.doc_to_screen(egui::pos2(0.0, 0.0), center, doc_w, doc_h),
            self.viewport.doc_to_screen(egui::pos2(doc_w, 0.0), center, doc_w, doc_h),
            self.viewport.doc_to_screen(egui::pos2(doc_w, doc_h), center, doc_w, doc_h),
            self.viewport.doc_to_screen(egui::pos2(0.0, doc_h), center, doc_w, doc_h),
        ];
        self.canvas_texture.paint(&painter, |p| self.viewport.doc_to_screen(p, center, doc_w, doc_h));
        painter.add(egui::Shape::closed_line(corners.to_vec(), egui::Stroke::new(1.0_f32, pal::BORDER())));

        if self.viewport.show_grid {
            self.grid_overlay(&painter, cv);
        }
        self.guides_overlay(&painter, cv);
        self.motion_overlay(&painter, cv);

        // Superposiciones de herramientas (hormigas de selección, gizmo de transformar, figuras…).
        self.select_overlay(&painter, cv);
        self.transform_overlay(ctx, &painter, cv);
        self.shape_overlay(&painter, cv);
        self.gradient_overlay(ctx, &painter, cv);
        self.ruler_overlay(ctx, &painter, cv);
        self.liquify_overlay(ctx, &painter, cv);
        self.blend_overlay(ctx, &painter, cv);
        self.text_overlay(ctx, &painter, cv);
        self.vector_overlay(&painter, &response, cv);
        self.bone_overlay(&painter, cv);
        self.decoration_overlay(ctx, &painter, cv);
        self.stroke_prediction_overlay(&painter, cv);
        self.brush_cursor_overlay(&painter, &response, cv);

        if self.show_metrics {
            self.metrics.draw_overlay(&painter, rect);
        }
    }

    /// Vista previa temporal curva (baja latencia) entre la última tinta confirmada y el cursor/predicción.
    /// No modifica píxeles del documento; desaparece al converger el estabilizador.
    fn stroke_prediction_overlay(&self, painter: &egui::Painter, cv: CanvasView) {
        if !self.pen_settings.stroke_prediction
            || !self.doc.is_stroking()
            || self.brush_settings.delay_enabled
            || self.tool_mode != ToolMode::Brush
            || self.brush_settings.preset.is_eraser()
            || self.ink_transparent()
            || self.brush_settings.spray.enabled
            || self.doc.editing_mask()
        {
            return;
        }
        let max_lead_doc = 20.0 / self.viewport.zoom.max(0.05);
        let mut pts = Vec::with_capacity(6);
        self.stroke_tracker.stabilizer.prediction_points(max_lead_doc, &mut pts);
        if pts.len() < 2 {
            return;
        }
        let screen_pts: Vec<egui::Pos2> = pts.iter().map(|p| self.to_screen(cv, egui::pos2(p[0], p[1]))).collect();
        let size_f = if self.brush_settings.size_fx.pressure.is_some() {
            let p = self.pen_pressure.clamp(0.0, 1.0);
            let min_f = self.brush_settings.size_fx.min.clamp(0.0, 1.0);
            min_f + (1.0 - min_f) * p
        } else {
            1.0
        };
        let width = (self.brush_settings.size * size_f * self.viewport.zoom).clamp(1.0, 48.0);
        let c = self.color_u8();
        let alpha = (self.brush_settings.opacity * 210.0).clamp(24.0, 220.0) as u8;
        let col = egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], alpha);
        painter.add(egui::Shape::line(screen_pts, egui::Stroke::new(width, col)));
    }

    /// Cursor de pincel: contorno según la punta (doble línea), cruz central y, al redimensionar,
    /// HUD de tamaño anclado en el punto inicial.
    fn brush_cursor_overlay(&self, painter: &egui::Painter, response: &egui::Response, cv: CanvasView) {
        if !matches!(self.tool_mode, ToolMode::Brush | ToolMode::VectorBrush | ToolMode::Eraser) {
            return;
        }
        let anchor = match self.brush_resize {
            Some(rs) => rs.start,
            None => {
                let Some(hover) = response.hover_pos() else { return };
                // Prueba en espacio de documento: correcta con la vista rotada o volteada.
                if self.viewport.screen_to_doc(hover, cv.center, cv.doc_w, cv.doc_h).is_none() {
                    return;
                }
                hover
            }
        };
        let s = &self.brush_settings;
        let shape = s.tip.tips.first().copied().unwrap_or(TipShape::Round);
        // El espray reparte partículas en un disco: no se achata ni gira.
        let (shape, thickness) = if s.spray.enabled { (TipShape::Round, 1.0) } else { (shape, s.tip.thickness) };
        let c = self.to_doc(cv, anchor);
        let loops: Vec<Vec<egui::Pos2>> = cursor_loops(shape, s.size, thickness, s.tip.rotation, 2.0 / self.viewport.zoom)
            .into_iter()
            .map(|l| l.into_iter().map(|o| self.to_screen(cv, c + o)).collect())
            .collect();
        let color = if self.doc.editing_mask() {
            pal::ACCENT_LAVENDER() // editando máscara
        } else if self.tool_mode == ToolMode::Eraser || s.preset.is_eraser() || self.ink_transparent() {
            pal::DANGER()
        } else {
            egui::Color32::WHITE
        };
        let outer = egui::Stroke::new(2.5_f32, egui::Color32::from_black_alpha(190));
        let inner = egui::Stroke::new(1.0_f32, color);
        // Primero todos los bordes oscuros y encima los claros: las islas no se tapan entre sí.
        for stroke in [outer, inner] {
            for pts in &loops {
                painter.add(egui::Shape::closed_line(pts.clone(), stroke));
            }
        }
        for stroke in [outer, inner] {
            painter.line_segment([anchor - egui::vec2(4.0, 0.0), anchor + egui::vec2(4.0, 0.0)], stroke);
            painter.line_segment([anchor - egui::vec2(0.0, 4.0), anchor + egui::vec2(0.0, 4.0)], stroke);
        }
        if self.brush_resize.is_none() && s.delay_enabled {
            let r_px = s.delay_radius.clamp(5.0, 200.0);
            if self.doc.is_stroking() || (self.is_vector_freehand_active() && !self.is_vector_freehand_erasing()) {
                let (tx, ty) = self.stroke_tracker.stabilizer.delayed_tip();
                let tip_s = self.to_screen(cv, egui::pos2(tx, ty));
                let holding = self.stroke_tracker.stabilizer.is_delay_holding();
                let ring_col = if holding { pal::ACCENT_LAVENDER() } else { pal::ACCENT_LAVENDER().gamma_multiply(0.75) };
                painter.circle_stroke(tip_s, r_px, egui::Stroke::new(2.2_f32, egui::Color32::from_black_alpha(150)));
                painter.circle_stroke(tip_s, r_px, egui::Stroke::new(1.1_f32, ring_col));
                painter.line_segment([tip_s, anchor], egui::Stroke::new(2.0_f32, egui::Color32::from_black_alpha(140)));
                painter.line_segment([tip_s, anchor], egui::Stroke::new(1.0_f32, pal::ACCENT_LAVENDER()));
                painter.circle_filled(tip_s, 3.0, pal::ACCENT_LAVENDER());
            } else {
                painter.circle_stroke(anchor, r_px, egui::Stroke::new(1.0_f32, pal::ACCENT_LAVENDER().gamma_multiply(0.45)));
            }
        }
        if self.brush_resize.is_some() {
            let galley = painter.layout_no_wrap(format!("⌀ {:.0} px", s.size), egui::FontId::proportional(12.0), egui::Color32::WHITE);
            let size = galley.size();
            let wanted = anchor + egui::vec2(s.size * 0.5 * self.viewport.zoom + 12.0, -size.y * 0.5);
            // Se mantiene dentro del panel aunque el pincel sea enorme en pantalla.
            let pos = egui::pos2(
                wanted.x.min(cv.panel.right() - size.x - 8.0).max(cv.panel.left() + 8.0),
                wanted.y.min(cv.panel.bottom() - size.y - 8.0).max(cv.panel.top() + 8.0),
            );
            painter.rect_filled(egui::Rect::from_min_size(pos, size).expand(5.0), 4.0, egui::Color32::from_black_alpha(210));
            painter.galley(pos, galley, egui::Color32::WHITE);
        }
    }

    /// Cuadrícula en espacio de documento (sigue zoom, rotación y volteo). Si las celdas quedan
    /// muy pequeñas en pantalla se dibuja una de cada N líneas.
    fn grid_overlay(&self, painter: &egui::Painter, cv: CanvasView) {
        let (w, h) = (cv.doc_w, cv.doc_h);
        let mut step = self.viewport.grid_px.max(1.0);
        while step * self.viewport.zoom < 8.0 {
            step *= 2.0;
        }
        let thin = egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(150, 140, 220, 46));
        let major = egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(150, 140, 220, 96));
        let mut i = 1;
        let mut x = step;
        while x < w {
            let s = if i % 4 == 0 { major } else { thin };
            painter.line_segment([self.to_screen(cv, egui::pos2(x, 0.0)), self.to_screen(cv, egui::pos2(x, h))], s);
            x += step;
            i += 1;
        }
        let (mut i, mut y) = (1, step);
        while y < h {
            let s = if i % 4 == 0 { major } else { thin };
            painter.line_segment([self.to_screen(cv, egui::pos2(0.0, y)), self.to_screen(cv, egui::pos2(w, y))], s);
            y += step;
            i += 1;
        }
    }

    /// Entrada del lienzo: herramientas y trazo.
    fn canvas_input(&mut self, ctx: &egui::Context, response: &egui::Response, canvas_rect: egui::Rect, center: egui::Pos2, doc_w: f32, doc_h: f32) {
        {
            // Un redimensionado ya iniciado captura la entrada hasta soltar el botón.
            if self.brush_resize.is_some() {
                self.brush_resize_input(ctx, response);
                return;
            }

            // Mano (herramienta o tecla mantenida): es el ÚNICO sitio donde el clic primario mueve la
            // vista, con el arrastre atenuado según el zoom. Con Ctrl el arrastre hace zoom
            // (`handle_navigation`), así que aquí no se mueve.
            let hand = self.hand_held(ctx);
            if hand || self.tool_mode == ToolMode::Pan {
                if self.doc.is_stroking() {
                    self.stroke_end();
                }
                let zooming = hand && ctx.input(|i| i.modifiers.command);
                if !zooming && response.dragged_by(egui::PointerButton::Primary) {
                    self.viewport.pan_by(response.drag_delta(), self.controls.nav);
                }
                return;
            }
            let doc_pos = response
                .interact_pointer_pos()
                .and_then(|sp| self.viewport.screen_to_doc(sp, center, doc_w, doc_h));
            let cv = CanvasView { center, doc_w, doc_h, panel: response.rect, paper: canvas_rect };
            // Mientras hay contenido flotante, la transformación captura toda la entrada.
            if self.doc.is_transforming() {
                self.transform_input(ctx, response, cv);
                return;
            }
            // Con el diálogo de líneas de efecto abierto, el lienzo solo mueve su centro.
            if self.decoration_input(ctx, response, cv) {
                return;
            }
            // Gizmo de movimiento de claves / cámara 2D en el lienzo.
            if self.motion_input(ctx, response, cv) {
                return;
            }
            // Ctrl+Alt+arrastrar (Pincel/Goma): cambia el tamaño sin pintar. Espacio y la
            // transformación tienen prioridad (se resuelven arriba).
            if self.brush_resize_input(ctx, response) {
                return;
            }
            match self.tool_mode {
                ToolMode::Select | ToolMode::AutoSelect => self.select_input(ctx, response, cv),
                ToolMode::Move => self.transform_input(ctx, response, cv),
                ToolMode::Shape => self.shape_input(ctx, response, cv),
                ToolMode::Rotate => self.rotate_input(ctx, response, cv),
                ToolMode::Brush | ToolMode::VectorBrush | ToolMode::Eraser => {
                    self.brush_input(ctx, response, canvas_rect, center, doc_w, doc_h);
                }
                ToolMode::Eyedropper => {
                    if response.clicked() || response.dragged() {
                        if let Some(rgb) = doc_pos.and_then(|p| self.doc.sample_clean(p.x, p.y)) {
                            self.brush_color = rgb;
                            self.transparent_ink = false;
                        }
                    }
                    if response.drag_stopped() || response.clicked() {
                        self.tool_mode = if self.brush_settings.preset.is_eraser() { ToolMode::Eraser } else { ToolMode::Brush };
                    }
                }
                ToolMode::Fill => self.fill_input(ctx, response, cv),
                ToolMode::Pan => {}
                ToolMode::Gradient => self.gradient_input(ctx, response, cv),
                ToolMode::Ruler => self.ruler_input(ctx, response, cv),
                ToolMode::Liquify => self.liquify_input(ctx, response, cv),
                ToolMode::Blend => self.blend_input(ctx, response, cv),
                ToolMode::Text => self.text_input(ctx, response, cv),
                ToolMode::VectorEdit => self.vector_input(ctx, response, cv),
                ToolMode::Bone => self.bone_input(ctx, response, cv),
            }
        }
    }

    /// Ctrl+Alt+arrastrar. Usa los eventos del puntero (sin umbral de arrastre), de modo que la
    /// pulsación nunca llega a `brush_input`. Devuelve `true` si la entrada queda capturada.
    fn brush_resize_input(&mut self, ctx: &egui::Context, response: &egui::Response) -> bool {
        let (pressed_at, down, latest) = ctx.input(|i| {
            let pressed_at = i.events.iter().find_map(|e| match e {
                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers } if modifiers.ctrl && modifiers.alt => Some(*pos),
                _ => None,
            });
            (pressed_at, i.pointer.primary_down(), i.pointer.latest_pos())
        });
        if self.brush_resize.is_none() {
            let can_start = matches!(self.tool_mode, ToolMode::Brush | ToolMode::VectorBrush | ToolMode::Eraser) && !self.doc.is_stroking() && response.hovered();
            let Some(start) = pressed_at.filter(|_| can_start) else { return false };
            self.brush_resize = Some(BrushResize { start, start_size: self.brush_settings.size });
        }
        if let Some(rs) = self.brush_resize {
            if let Some(p) = latest {
                self.brush_settings.size = resized_brush_size(rs.start_size, p.x - rs.start.x);
            }
            if !down {
                self.brush_resize = None;
            }
            ctx.request_repaint();
        }
        true
    }

    fn mouse_pen_sample(&self, k: usize, n: usize) -> Option<pen::PenSample> {
        if let Some(s) = pen::sample_for_mouse(&self.pen_frame, k, n) {
            return Some(s);
        }
        if self.pen_last_at.is_some_and(|t| t.elapsed() <= Duration::from_millis(150)) {
            return self.pen_live.filter(|s| s.in_contact || s.pressure > 0.0);
        }
        None
    }

    /// Una vez por frame: vacía las muestras del lápiz y las combina con los eventos `Touch`
    /// (estrategia de correspondencia en `pen`).
    fn poll_pen(&mut self, ctx: &egui::Context) {
        self.pen_frame.clear();
        pen::drain_entries(&mut self.pen_frame);
        if let Some(e) = self.pen_frame.last() {
            self.pen_live = Some(e.sample);
            self.pen_last_at = Some(Instant::now());
            if e.sample.in_contact {
                self.pen_pressure = self.pen_settings.map_pressure(e.sample.pressure);
            }
        }
        self.touch_points.clear();
        let mut mouse_moved = false;
        let ppp = ctx.pixels_per_point().max(0.5);
        ctx.input(|i| {
            let id_of = |ev: &egui::Event| match ev {
                egui::Event::Touch { id, .. } => Some(*id),
                _ => None,
            };
            for (at, ev) in i.events.iter().enumerate() {
                mouse_moved |= matches!(ev, egui::Event::PointerMoved(_));
                let egui::Event::Touch { id, phase, pos, force, .. } = ev else { continue };
                let k = i.events[..at].iter().filter(|e| id_of(e) == Some(*id)).count();
                let n = k + i.events[at..].iter().filter(|e| id_of(e) == Some(*id)).count();
                let sample = pen::sample_for(&self.pen_frame, id.0, k, n);
                let known_pen = sample.is_some() || self.pressure_touch == Some(*id);
                if sample.is_some() || force.is_some_and(|f| f > 0.0) {
                    self.pressure_touch = Some(*id);
                }
                let tilt = match sample {
                    Some(s) if self.pen_settings.use_tilt => pen::StrokeTilt { amount: s.tilt_amount(), azimuth: s.azimuth_rad() },
                    _ => pen::StrokeTilt::default(),
                };
                let pressure = self.pen_settings.touch_pressure(sample.as_ref(), *force, known_pen);
                let contact = matches!(phase, egui::TouchPhase::Start | egui::TouchPhase::Move) && sample.is_none_or(|s| s.in_contact);
                if contact {
                    self.pen_pressure = pressure;
                }
                let raw = sample.filter(|s| contact && s.in_contact).map(|s| s.pressure);
                // Preferir coordenadas sub-píxel nativas si coinciden razonablemente con `Touch.pos`.
                let subpx_pos = sample
                    .and_then(|s| s.client_pos_px)
                    .map(|px| egui::pos2(px[0] / ppp, px[1] / ppp))
                    .filter(|&sp| sp.distance(*pos) <= 48.0)
                    .unwrap_or(*pos);
                let time_us = sample.map_or(0, |s| s.time_us);
                self.touch_points.push(TouchPoint {
                    id: *id,
                    phase: *phase,
                    pos: subpx_pos,
                    pressure,
                    raw,
                    tilt,
                    eraser: sample.is_some_and(|s| s.eraser),
                    time_us,
                });
            }
        });
        if !self.touch_points.is_empty() || !self.pen_frame.is_empty() {
            self.pen_active = true;
        } else if mouse_moved && !self.doc.is_stroking() && self.pen_last_at.is_none_or(|t| t.elapsed() > Duration::from_millis(250)) {
            // Movimiento solo de ratón fuera de un trazo: volver a presión de ratón.
            self.pen_active = false;
        }
    }

    /// Trazo con pincel/borrador:
    /// - empieza en el instante del clic (no al superar el umbral de arrastre);
    /// - procesa los eventos en estricto orden cronológico (sin ganchos pre-pulsación o post-suelta);
    /// - usa TODAS las muestras sub-píxel y marcas de tiempo del lápiz (Wintab / Windows Ink);
    /// - termina al soltar el botón aunque el puntero salga del lienzo.
    fn brush_input(&mut self, ctx: &egui::Context, response: &egui::Response, _canvas_rect: egui::Rect, center: egui::Pos2, doc_w: f32, doc_h: f32) {
        let mut steps: Vec<PointerStep> = Vec::new();
        let (primary_down, ppp, latest_pos) = ctx.input(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::PointerMoved(p) => steps.push(PointerStep::Move(*p)),
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => steps.push(PointerStep::Down(*pos)),
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, .. } => steps.push(PointerStep::Up(*pos)),
                    _ => {}
                }
            }
            (i.pointer.primary_down(), i.pixels_per_point.max(0.5), i.pointer.latest_pos())
        });
        let to_doc = |vp: &ViewportState, p: egui::Pos2| vp.screen_to_doc_unclamped(p, center, doc_w, doc_h);
        let doc_tilt = |vp: &ViewportState, t: pen::StrokeTilt| pen::StrokeTilt { azimuth: vp.screen_angle_to_doc(t.azimuth), ..t };
        let start = self.touch_points.iter().rposition(|t| t.phase == egui::TouchPhase::Start);
        let mut first_touch = 0;

        let mut began_this_frame = false;
        let mut released = false;
        let mut in_stroke_moves: Vec<egui::Pos2> = Vec::new();
        let mut active_now = self.doc.is_stroking() || self.is_vector_freehand_active();
        let mut stroke_down_pos: Option<egui::Pos2> = None;

        // 1) Recorrido cronológico estricto: solo los `Move` entre `Down` y `Up` pertenecen al trazo.
        for step in steps {
            match step {
                PointerStep::Down(sp) => {
                    if !active_now && response.hovered() {
                        stroke_down_pos = Some(sp);
                        began_this_frame = true;
                        active_now = true;
                        released = false;
                    }
                }
                PointerStep::Move(p) => {
                    if active_now && !released {
                        in_stroke_moves.push(p);
                    }
                }
                PointerStep::Up(_) => {
                    if active_now {
                        released = true;
                    }
                }
            }
        }

        if let Some(sp) = stroke_down_pos {
            if let Some(t) = start.map(|i| self.touch_points[i]) {
                self.pen_stroke = PenStroke {
                    touch: Some(t.id),
                    pen_mouse: false,
                    tilt: doc_tilt(&self.viewport, t.tilt),
                    eraser: t.eraser && self.pen_settings.eraser_end,
                };
                first_touch = start.map_or(0, |i| i + 1);
                let time_us = if t.time_us > 0 { t.time_us } else { pen::now_us() };
                self.stroke_begin_timed(to_doc(&self.viewport, t.pos), t.pressure, time_us);
            } else if let Some(s) = self.mouse_pen_sample(0, 1) {
                let tilt = if self.pen_settings.use_tilt {
                    doc_tilt(&self.viewport, pen::StrokeTilt { amount: s.tilt_amount(), azimuth: s.azimuth_rad() })
                } else {
                    pen::StrokeTilt::default()
                };
                self.pen_stroke = PenStroke {
                    touch: None,
                    pen_mouse: true,
                    tilt,
                    eraser: s.eraser && self.pen_settings.eraser_end,
                };
                let p = self.pen_settings.map_pressure(s.pressure);
                self.pen_pressure = p;
                let time_us = if s.time_us > 0 { s.time_us } else { pen::now_us() };
                self.stroke_begin_timed(to_doc(&self.viewport, sp), p, time_us);
            } else {
                self.pen_stroke = PenStroke::default();
                first_touch = 0;
                self.stroke_begin_timed(to_doc(&self.viewport, sp), 1.0, pen::now_us());
            }
        }

        // 2) Todas las muestras del frame, en orden.
        if self.doc.is_stroking() || self.is_vector_freehand_active() {
            if let Some(id) = self.pen_stroke.touch {
                for i in first_touch..self.touch_points.len() {
                    let t = self.touch_points[i];
                    if t.id != id {
                        continue;
                    }
                    // Al levantar no hay sello: su presión no significa nada.
                    if matches!(t.phase, egui::TouchPhase::End | egui::TouchPhase::Cancel) {
                        released = true;
                        break;
                    }
                    self.pen_stroke.tilt = doc_tilt(&self.viewport, t.tilt);
                    let d = to_doc(&self.viewport, t.pos);
                    let time_us = if t.time_us > 0 { t.time_us } else { pen::now_us() };
                    self.stroke_move_timed(d, t.pressure, true, time_us);
                }
            } else {
                if !self.pen_stroke.pen_mouse && !self.pen_frame.is_empty() {
                    self.pen_stroke.pen_mouse = true;
                }
                // Si Wintab entregó coordenadas sub-píxel nativas alineadas con el puntero,
                // transmitir TODOS los paquetes de alta frecuencia sin aplastarlos a 60 Hz.
                let ref_pos = in_stroke_moves.last().copied().or(latest_pos).or(stroke_down_pos);
                let mut wt_streamed = false;
                if self.pen_stroke.pen_mouse && !self.pen_frame.is_empty() {
                    let wt_samples: Vec<(egui::Pos2, pen::PenSample)> = self
                        .pen_frame
                        .iter()
                        .filter(|e| e.pointer_id == pen::WINTAB_POINTER_ID && e.sample.in_contact)
                        .filter_map(|e| {
                            let px = e.sample.client_pos_px?;
                            let lp = egui::pos2(px[0] / ppp, px[1] / ppp);
                            Some((lp, e.sample))
                        })
                        .collect();
                    let aligned = !wt_samples.is_empty()
                        && ref_pos.is_some_and(|rp| wt_samples.last().is_some_and(|(lp, _)| lp.distance(rp) <= 96.0));
                    if aligned {
                        wt_streamed = true;
                        for (lp, s) in wt_samples {
                            if self.pen_settings.use_tilt {
                                self.pen_stroke.tilt = doc_tilt(&self.viewport, pen::StrokeTilt { amount: s.tilt_amount(), azimuth: s.azimuth_rad() });
                            }
                            let pr = self.pen_settings.map_pressure(s.pressure);
                            self.pen_pressure = pr;
                            let time_us = if s.time_us > 0 { s.time_us } else { pen::now_us() };
                            self.stroke_move_timed(to_doc(&self.viewport, lp), pr, true, time_us);
                        }
                    }
                }
                if !wt_streamed {
                    let n = in_stroke_moves.len();
                    for (k, p) in in_stroke_moves.into_iter().enumerate() {
                        let d = to_doc(&self.viewport, p);
                        if self.pen_stroke.pen_mouse {
                            if let Some(s) = self.mouse_pen_sample(k, n) {
                                if self.pen_settings.use_tilt {
                                    self.pen_stroke.tilt = doc_tilt(&self.viewport, pen::StrokeTilt { amount: s.tilt_amount(), azimuth: s.azimuth_rad() });
                                }
                                let pr = self.pen_settings.map_pressure(s.pressure);
                                self.pen_pressure = pr;
                                let time_us = if s.time_us > 0 { s.time_us } else { pen::now_us() };
                                self.stroke_move_timed(d, pr, true, time_us);
                            } else {
                                self.stroke_move_timed(d, self.pen_pressure, true, pen::now_us());
                            }
                        } else {
                            self.stroke_move_timed(d, 1.0, false, pen::now_us());
                        }
                    }
                }
            }
            // 3) Fin al soltar (o si el botón ya no está pulsado).
            if released || (!primary_down && !began_this_frame) {
                self.stroke_end();
                ctx.request_repaint();
            } else if !self.touch_points[first_touch..].is_empty() || !self.pen_frame.is_empty() {
                ctx.request_repaint();
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.modal_open() {
            clipboard::take_paste_request(); // Ctrl+V con un diálogo abierto: se descarta
            clipboard::take_frame_clip_request();
            return;
        }
        let typing = ctx.wants_keyboard_input();
        if typing {
            clipboard::take_paste_request(); // Ctrl+V dentro de un campo de texto: se descarta
            clipboard::take_frame_clip_request();
        }
        // La selección de frames se pone al día antes de que ninguna orden la use.
        self.timeline_sync(ctx);
        // Teclas propias de cada herramienta (Intro, Esc, flechas, corchetes, Ctrl+C/X/V…): son fijas
        // y van antes para consumir lo suyo; el resto son acciones con atajo editable.
        if !typing {
            // Esc en pleno arrastre de frames lo cancela antes de que lo vea ninguna herramienta.
            self.timeline_cancel_drag(ctx);
            self.timeline_delete_keys(ctx);
            self.select_shortcuts(ctx);
            self.transform_shortcuts(ctx);
            self.shape_shortcuts(ctx);
            self.edit_shortcuts(ctx);
            self.gradient_shortcuts(ctx);
            self.ruler_shortcuts(ctx);
            self.liquify_shortcuts(ctx);
            self.blend_shortcuts(ctx);
            self.text_shortcuts(ctx);
            self.vector_shortcuts(ctx);
            self.bone_shortcuts(ctx);
            self.timeline_escape(ctx);
        }
        self.run_keymap(ctx, typing);
    }
}

impl eframe::App for OniriApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.metrics.begin_frame();
        self.handle_close_request(ctx);
        self.poll_pen(ctx);
        self.io_poll_clip(ctx);
        self.poll_mcp(ctx);
        self.poll_updater(ctx);
        self.handle_shortcuts(ctx);
        // Mesa de luz: confirma el arrastre de un valor al soltar el ratón (esté o no abierto el
        // panel) y recoge las imágenes que terminaron de decodificarse.
        if self.doc.lt_gesture_active() && !ctx.input(|i| i.pointer.any_down()) {
            self.doc.lt_commit();
        }
        if self.doc.lt_poll() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        if self.is_playing {
            let frame_dur = Duration::from_secs_f32(1.0 / self.fps.max(1) as f32);
            if self.last_playback_tick.elapsed() >= frame_dur {
                self.last_playback_tick = Instant::now();
                self.playback_step();
            }
            let wait = frame_dur.saturating_sub(self.last_playback_tick.elapsed());
            ctx.request_repaint_after(wait);
        }
        self.bench_tick(ctx);
        if self.show_metrics {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        // Orden: barras de ventana, riel, columnas acopladas, franja inferior (solo entre las
        // columnas) y el lienzo; los paneles flotantes van encima.
        self.window_frame(ctx);
        self.top_bar(ctx);
        if self.welcome_open() {
            if !ctx.input(|i| i.pointer.any_down()) {
                self.doc.end_range_edit();
            }
            self.welcome_view(ctx);
        } else {
            if self.arrangement().status_bar {
                self.status_bar(ctx);
            }
            self.tools_panel(ctx);
            self.dock_panels(ctx);
            // Un arrastre de rangos termina al soltar, aunque su panel ya no esté a la vista.
            if !ctx.input(|i| i.pointer.any_down()) {
                self.doc.end_range_edit();
            }
            self.canvas(ctx);
            self.floating_panels(ctx);
            self.graph_editor_window(ctx);
        }
        self.detached_doc_windows(ctx);
        self.shading_window(ctx);
        self.mcp_window(ctx);
        self.updater_window(ctx);
        self.bug_report_window(ctx);
        self.session_windows(ctx);
        self.recovery_window(ctx);
        self.workspaces_tick(ctx);
        self.tool_memory_tick(ctx);
        self.autosave_tick(ctx);
        if self.poll_cel_notice() {
            ctx.request_repaint();
        }
        if self.doc.is_dirty() && !self.welcome_open() {
            ctx.request_repaint();
        }
        self.window_outline(ctx);
        self.metrics.end_frame();
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        pen::inject_raw_input(ctx, raw_input);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_autosave();
        pen::shutdown();
        self.ui.tools.remember(&self.brush_settings);
        self.save_tool_memory();
        self.save_workspaces();
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Project file passed on the command line (file manager "open with", `.desktop` `%f`).
/// Accepts a plain path or a percent-encoded `file://` URI; flags are ignored.
fn startup_file(args: &[String]) -> Option<std::path::PathBuf> {
    args.iter().skip(1).filter(|a| !a.starts_with('-')).find_map(|a| {
        let p = match a.strip_prefix("file://") {
            Some(rest) => std::path::PathBuf::from(percent_decode(rest)),
            None => std::path::PathBuf::from(a),
        };
        if !p.is_file() {
            return None;
        }
        let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
        let ok = io::is_oniri_path(&p)
            || matches!(ext.as_deref(), Some("clip"))
            || (matches!(ext.as_deref(), Some("zip")) && io::is_oniri_archive(&p));
        ok.then_some(p)
    })
}

/// `--import-clip <archivo.clip> [salida.json]`: importa sin abrir ventana y escribe el informe
/// (tiempos, recuentos, RAM) como JSON; también lo imprime por la salida estándar.
fn cli_import_clip(file: &str, out: Option<&str>) -> i32 {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    let rss = || memory_stats::memory_stats().map(|m| m.physical_mem as u64).unwrap_or(0);
    let base = rss();
    let peak = std::sync::Arc::new(AtomicU64::new(base));
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let mon = {
        let (p, s) = (peak.clone(), stop.clone());
        std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                let r = memory_stats::memory_stats().map(|m| m.physical_mem as u64).unwrap_or(0);
                p.fetch_max(r, Ordering::Relaxed);
                std::thread::sleep(Duration::from_millis(15));
            }
        })
    };
    let t = Instant::now();
    let res = io_clip::import_clip(std::path::Path::new(file), &|_| {});
    let wall = t.elapsed().as_secs_f32() * 1000.0;
    let after = rss();
    let peak_import = peak.load(Ordering::Relaxed);
    let code;
    let json = match res {
        Ok((mut doc, fps, total, rep)) => {
            let t = Instant::now();
            doc.mark_all_dirty();
            doc.composite_dirty();
            let comp = t.elapsed().as_secs_f32() * 1000.0;
            let (cel_hot, cel_packed) = doc.cel_memory();
            let mut ks = [0usize; 5];
            for l in &doc.layers {
                for c in l.cels.values() {
                    if let Some(s) = c.packed_stats() {
                        ks[0] += s.0; ks[1] += s.1; ks[2] += s.2; ks[3] += s.3; ks[4] += s.4;
                    }
                }
            }
            let ram_import = rss();
            // Reproducción: recorre todos los frames (set_frame + composición) dos veces.
            let mut passes = Vec::new();
            for _ in 0..2 {
                let (mut sum, mut max, mut n, mut set_sum) = (0f32, 0f32, 0u32, 0f32);
                for f in rep.start_frame..=total.max(1) {
                    let t = Instant::now();
                    doc.set_frame(f);
                    set_sum += t.elapsed().as_secs_f32() * 1000.0;
                    doc.composite_dirty();
                    let ms = t.elapsed().as_secs_f32() * 1000.0;
                    sum += ms;
                    max = max.max(ms);
                    n += 1;
                }
                passes.push(serde_json::json!({ "frames": n, "avg_ms": sum / n.max(1) as f32, "set_frame_avg_ms": set_sum / n.max(1) as f32, "max_ms": max, "ram_after_mb": rss() as f64 / 1048576.0 }));
            }
            let (play_hot, play_packed) = doc.cel_memory();
            code = 0;
            serde_json::json!({
                "ok": true, "fps": fps, "start_frame": rep.start_frame, "total_frames": total, "frame": doc.frame, "layers_in_doc": doc.layers.len(),
                "import_wall_ms": wall, "composite_ms": comp,
                "ram_base_mb": base as f64 / 1048576.0, "ram_after_mb": after as f64 / 1048576.0,
                "ram_peak_mb": peak_import as f64 / 1048576.0,
                "ram_peak_with_playback_mb": peak.load(Ordering::Relaxed) as f64 / 1048576.0,
                "ram_after_import_mb": ram_import as f64 / 1048576.0,
                "pixel_hot_bytes": rep.pixel_hot_bytes, "pixel_packed_bytes": rep.pixel_packed_bytes,
                "cel_hot_bytes": cel_hot, "cel_packed_bytes": cel_packed,
                "cel_hot_bytes_after_playback": play_hot, "cel_packed_bytes_after_playback": play_packed,
                "packed_tiles_solid_lz4_raw_lz4bytes_rawbytes": ks,
                "cel_budget_mb": doc.cel_budget() / 1048576,
                "playback": passes,
                "report": rep,
            })
        }
        Err(e) => {
            code = 1;
            serde_json::json!({ "ok": false, "error": e })
        }
    };
    stop.store(true, Ordering::Relaxed);
    let _ = mon.join();
    let text = serde_json::to_string_pretty(&json).unwrap_or_default();
    if let Some(o) = out {
        if let Err(e) = std::fs::write(o, &text) {
            eprintln!("no se pudo escribir {o}: {e}");
        }
    }
    println!("{text}");
    code
}

fn install_crash_log_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let path = appearance::Appearance::config_path().with_file_name("last_crash.log");
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let thread = std::thread::current();
        let tname = thread.name().unwrap_or("unnamed");
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic>");
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".into());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(
                f,
                "[unix:{ts}] version={} channel={} sha={} os={} arch={} thread={tname} location={loc} panic={payload}",
                updater::CURRENT_VERSION,
                updater::BUILD_CHANNEL,
                updater::BUILD_COMMIT_SHORT,
                std::env::consts::OS,
                std::env::consts::ARCH
            );
            for crumb in telemetry::recent_crash_breadcrumbs() {
                let _ = writeln!(f, "  crumb: {crumb}");
            }
        }
        default_hook(info);
    }));
}

fn main() -> eframe::Result<()> {
    install_crash_log_hook();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mcp") {
        std::process::exit(mcp::server::run_mcp_stdio());
    }
    if let Some(i) = args.iter().position(|a| a == "--import-clip") {
        let Some(file) = args.get(i + 1) else {
            eprintln!("uso: oniri-desktop --import-clip <archivo.clip> [salida.json]");
            std::process::exit(2);
        };
        std::process::exit(cli_import_clip(file, args.get(i + 2).map(|s| s.as_str())));
    }
    let bench = args.iter().position(|a| a == "--bench").map(|i| Bench {
        start: Instant::now(),
        duration: Duration::from_secs_f32(args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(10.0)),
        out_path: args.get(i + 2).cloned().unwrap_or_else(|| "oniri_bench.json".into()),
        samples_done: 0,
        strokes: 0,
        stroke_open: false,
        shot_requested_at: None,
    });
    // Backend gráfico: Vulkan en Linux (el backend EGL de wgpu-hal 24 bloquea `eglSwapBuffers`
    // sin timeout cuando el compositor Wayland deja de enviar callbacks de frame en otro
    // escritorio, lo que provoca el aviso "is not responding") y GL en el resto de plataformas.
    // Se puede forzar con `--gpu vulkan|gl|dx12` o la variable WGPU_BACKEND.
    if let Some(i) = args.iter().position(|a| a == "--gpu") {
        if let Some(b) = args.get(i + 1) {
            std::env::set_var("WGPU_BACKEND", b);
        }
    } else if std::env::var_os("WGPU_BACKEND").is_none() {
        #[cfg(target_os = "linux")]
        std::env::set_var("WGPU_BACKEND", "vulkan");
        #[cfg(not(target_os = "linux"))]
        std::env::set_var("WGPU_BACKEND", "gl");
    }
    let uncapped = bench.is_some() || args.iter().any(|a| a == "--no-vsync");

    // El benchmark usa la apariencia de fábrica para que las medidas sean comparables.
    let appearance = if bench.is_some() { appearance::Appearance::default() } else { appearance::Appearance::load() };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Oniri")
        // Wayland app_id / X11 WM_CLASS: lets the desktop match the window to oniri.desktop.
        .with_app_id("oniri")
        // Barra de título integrada: la ventana nace sin la barra del sistema.
        .with_decorations(!(appearance.layout.custom_title_bar && bench.is_none()))
        .with_icon(Arc::new(theme::onigiri_icon(64)))
        .with_min_inner_size([900.0, 600.0]);
    viewport = if bench.is_some() && !args.iter().any(|a| a == "--visible") {
        // Benchmark discreto: fuera de pantalla, sin robar foco ni aparecer en la barra de tareas.
        viewport.with_inner_size([1600.0, 900.0]).with_position([-4000.0, -4000.0]).with_active(false).with_taskbar(false)
    } else {
        viewport.with_inner_size([1280.0, 780.0]).with_maximized(true)
    };
    let mut native_options = eframe::NativeOptions {
        viewport,
        vsync: !uncapped,
        ..Default::default()
    };
    if uncapped {
        native_options.wgpu_options.present_mode = eframe::egui_wgpu::wgpu::PresentMode::AutoNoVsync;
    }
    pen::install(&mut native_options);
    // El benchmark usa los ajustes de fábrica, como la apariencia.
    let pen_settings = if bench.is_some() { pen::PenSettings::default() } else { pen::PenSettings::load() };
    let controls = if bench.is_some() { shortcuts::Controls::default() } else { shortcuts::Controls::load() };
    let open_file = if bench.is_some() { None } else { startup_file(&args) };
    let new_window = args.iter().any(|a| a == "--new-window");

    eframe::run_native(
        "Oniri",
        native_options,
        Box::new(move |cc| {
            let font_err = theme::apply(&cc.egui_ctx, &appearance).err();
            let mut app = OniriApp::new(bench, appearance);
            app.pen_settings = pen_settings;
            app.controls = controls;
            if app.bench.is_none() {
                pen::start(cc);
                pen::apply_settings(&app.pen_settings);
                app.ui.bug_report.telemetry.init(
                    telemetry::TelemetryPrefs::default_path(),
                    &telemetry::TelemetryPrefs::crash_log_path(),
                );
                app.load_tool_memory(ui::ToolMemory::default_path());
                app.load_workspaces(workspace::profiles::Workspaces::config_path());
                app.load_anim_prefs(document::AnimPrefs::default_path());
                app.init_shared_clipboard(clipboard::cels::default_clipboard_path());
                app.init_welcome();
                app.init_updater(updater::UpdaterPrefs::default_path(), Some(&cc.egui_ctx));
                if let Some(p) = open_file {
                    app.io_open_path(p);
                } else if new_window {
                    app.ui.welcome.open = false;
                }
                app.init_autosave_with_recovery_prompt(!new_window);
            }
            if let Some(e) = font_err {
                app.status_msg = e;
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_file_accepts_paths_and_uris_and_skips_flags() {
        let dir = std::env::temp_dir().join(format!("oniri_startup_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.oniri");
        let doc = Document::new(16, 16);
        io::save_project(&p, &doc, 12, document::FrameRange::new(1, 1)).unwrap();

        let p_zip = dir.join("my drawing.oniri.zip");
        std::fs::copy(&p, &p_zip).unwrap();
        let p_oniri_as_zip = dir.join("renamed.zip");
        std::fs::copy(&p, &p_oniri_as_zip).unwrap();
        let p_plain_zip = dir.join("other.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&p_plain_zip).unwrap());
            w.start_file("hello.txt", zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut w, b"hello").unwrap();
            w.finish().unwrap();
        }

        let s = |v: &str| v.to_string();
        let exe = s("oniri");
        assert_eq!(startup_file(&[exe.clone(), p.to_string_lossy().into()]), Some(p.clone()));
        assert_eq!(startup_file(&[exe.clone(), format!("file://{}", p.display())]), Some(p.clone()));
        assert_eq!(startup_file(&[exe.clone(), s("--gpu"), p.to_string_lossy().into()]), Some(p.clone()));
        assert_eq!(startup_file(&[exe.clone(), p_zip.to_string_lossy().into()]), Some(p_zip.clone()));
        assert_eq!(
            startup_file(&[exe.clone(), format!("file://{}/my%20drawing.oniri.zip", dir.display())]),
            Some(p_zip.clone())
        );
        assert_eq!(startup_file(&[exe.clone(), p_oniri_as_zip.to_string_lossy().into()]), Some(p_oniri_as_zip));
        assert_eq!(startup_file(&[exe.clone(), p_plain_zip.to_string_lossy().into()]), None);
        assert_eq!(startup_file(&[exe.clone(), s("missing.oniri")]), None);
        assert_eq!(startup_file(&[exe, s("notes.txt")]), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stroke_erase_truth_table() {
        // (goma, transparente, máscara) -> borra
        for (eraser, transparent, mask, expected) in [
            (false, false, false, false),
            (true, false, false, true),
            (false, true, false, true),
            (true, true, false, true),
            (false, false, true, true),
            (true, false, true, false),
            (false, true, true, false),
            (true, true, true, false),
        ] {
            assert_eq!(stroke_erase(false, eraser, transparent, mask), expected, "{eraser} {transparent} {mask}");
            assert!(!stroke_erase(true, eraser, transparent, mask));
        }
    }

    #[test]
    fn resize_size_is_linear_and_clamped() {
        assert_eq!(resized_brush_size(20.0, 0.0), 20.0);
        assert_eq!(resized_brush_size(20.0, 30.0), 35.0);
        assert_eq!(resized_brush_size(20.0, -500.0), 1.0);
        assert_eq!(resized_brush_size(20.0, 5000.0), 200.0);
    }

    #[test]
    fn outline_round_is_a_circle() {
        let pts = brush_outline(TipShape::Round, 20.0, 1.0, 0.0, 0.1);
        assert!(pts.iter().all(|p| (p.length() - 10.0).abs() < 1e-3));
    }

    #[test]
    fn outline_ellipse_uses_thickness_and_rotation() {
        let pts = brush_outline(TipShape::Round, 20.0, 0.5, 90.0, 0.1);
        let max_x = pts.iter().fold(0.0f32, |m, p| m.max(p.x.abs()));
        let max_y = pts.iter().fold(0.0f32, |m, p| m.max(p.y.abs()));
        assert!((max_x - 5.0).abs() < 1e-3 && (max_y - 10.0).abs() < 1e-3);
    }

    #[test]
    fn outline_square_is_rotated_chisel() {
        let pts = brush_outline(TipShape::Square, 20.0, 0.28, 45.0, 0.1);
        assert_eq!(pts.len(), 4);
        // Lado largo (2r = 20) en diagonal y lado corto 2 * 2.8.
        let long = pts[1] - pts[0];
        assert!((long.length() - 20.0).abs() < 1e-3);
        assert!((long.x - long.y).abs() < 1e-3);
        assert!(((pts[2] - pts[1]).length() - 5.6).abs() < 1e-3);
        // El semieje menor nunca baja de 0.8 px de documento (como en el motor).
        let thin = brush_outline(TipShape::Square, 2.0, 0.05, 0.0, 0.1);
        assert!(((thin[2] - thin[1]).length() - 1.6).abs() < 1e-3);
    }

    #[test]
    fn image_tip_cursor_is_not_an_ellipse() {
        let tip = TipShape::Image(brush_engine::ProcTip::FlatBrush);
        let loops = cursor_loops(tip, 100.0, 0.5, 0.0, 0.1);
        let pts: Vec<egui::Vec2> = loops.into_iter().flatten().collect();
        // En una elipse de semiejes 50 x 25, (x/50)² + (y/25)² nunca pasa de 1.
        assert!(pts.iter().any(|p| (p.x / 50.0).powi(2) + (p.y / 25.0).powi(2) > 1.15));
        assert!(pts.iter().all(|p| p.x.abs() <= 55.0 && p.y.abs() <= 28.0));
    }

    #[test]
    fn outline_has_minimum_size() {
        let pts = brush_outline(TipShape::Round, 1.0, 1.0, 0.0, 4.0);
        assert!(pts.iter().all(|p| (p.length() - 4.0).abs() < 1e-3));
    }

    #[test]
    fn normal_vs_vector_brush_routing_and_default_layout() {
        use workspace::PanelKind::{Color, Layers, Subtools, Timeline, ToolProps};
        let mut app = OniriApp::new(None, appearance::Appearance::default());
        // Layout por defecto = referencia de la captura 1:
        let layout = &app.arrangement();
        assert_eq!(layout.left.len(), 1);
        assert_eq!(layout.left[0].groups[0].tabs, vec![Subtools]);
        assert_eq!(layout.left[0].groups[1].tabs, vec![Color]);
        assert_eq!(layout.right.len(), 1);
        assert_eq!(layout.right[0].groups[0].tabs, vec![ToolProps]);
        assert_eq!(layout.right[0].groups[1].tabs, vec![Layers]);
        assert_eq!(layout.bottom[0].tabs, vec![Timeline]);

        // Puntos vectoriales ocultos por defecto al dibujar:
        assert!(!app.ui.vector.show_control_points);

        // Pincel vectorial crea/selecciona capa vectorial automáticamente:
        assert!(!app.doc.active_is_vector());
        app.select_vector_brush();
        app.ensure_stroke_layer_for_mode(true);
        assert!(app.doc.active_is_vector());

        // Pincel normal vuelve automáticamente a una capa raster:
        app.tool_mode = ToolMode::Brush;
        app.ensure_stroke_layer_for_mode(false);
        assert!(!app.doc.active_is_vector());
    }

    #[test]
    fn brush_input_ignores_pre_press_and_post_release_moves() {
        let ctx = egui::Context::default();
        let mut app = OniriApp::new(None, appearance::Appearance::default());
        app.brush_settings.size = 10.0;
        app.brush_settings.stabilization = 0.0;
        app.viewport.zoom = 1.0;
        app.viewport.pan = egui::Vec2::ZERO;
        app.viewport_initialized = true;
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 300.0));
        let center = rect.center();
        // Warm up layout/response rect.
        let mut raw = egui::RawInput { screen_rect: Some(rect), ..Default::default() };
        let _ = ctx.run(raw.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.paint_active_canvas(ctx, ui);
            });
        });
        // Single frame: hover move far left -> Down at center -> Move right -> Up -> post-lift drift far down.
        let p_hover = egui::pos2(60.0, 150.0);
        let p_down = egui::pos2(200.0, 150.0);
        let p_mid = egui::pos2(240.0, 150.0);
        let p_post = egui::pos2(240.0, 260.0);
        raw.events = vec![
            egui::Event::PointerMoved(p_hover),
            egui::Event::PointerButton { pos: p_down, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
            egui::Event::PointerMoved(p_mid),
            egui::Event::PointerButton { pos: p_mid, button: egui::PointerButton::Primary, pressed: false, modifiers: Default::default() },
            egui::Event::PointerMoved(p_post),
        ];
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.paint_active_canvas(ctx, ui);
            });
        });
        // Stroke should have ended cleanly, painted between p_down and p_mid, and NOT touched hover or post-lift coords.
        assert!(!app.doc.is_stroking());
        let doc_hover = app.viewport.screen_to_doc_unclamped(p_hover, center, app.doc.width as f32, app.doc.height as f32);
        let doc_mid = app.viewport.screen_to_doc_unclamped(p_mid, center, app.doc.width as f32, app.doc.height as f32);
        let doc_post = app.viewport.screen_to_doc_unclamped(p_post, center, app.doc.width as f32, app.doc.height as f32);
        let surf = app.doc.layers[app.doc.active].surface(app.doc.frame).unwrap();
        assert_eq!(surf.pixel(doc_hover.x as u32, doc_hover.y as u32)[3], 0, "pre-press hover leaked into stroke");
        assert!(surf.pixel(doc_mid.x as u32, doc_mid.y as u32)[3] > 180, "single-frame flick missing");
        assert_eq!(surf.pixel(doc_post.x as u32, doc_post.y as u32)[3], 0, "post-release drift leaked into stroke");
    }
}
