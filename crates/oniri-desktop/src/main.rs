#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod appearance;
mod brush;
mod brush_engine;
mod io;
mod io_clip;
mod document;
mod metrics;
mod theme;
mod tiles;
mod ui;
mod viewport;

use brush::{BrushPreset, BrushSettings, StrokeTracker};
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
    Eraser,
    Eyedropper,
    Fill,
    Pan,
    /// Selección (rectángulo, elipse, lazo, polilínea, varita): `ui/tool_select.rs`.
    Select,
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
    total_frames: i32,
    fps: u32,
    is_playing: bool,
    last_playback_tick: Instant,

    tool_mode: ToolMode,
    brush_settings: BrushSettings,
    brush_color: [f32; 3],
    /// Color secundario (widget de color del riel) y colores recientes.
    secondary_color: [f32; 3],
    recent_colors: Vec<[f32; 3]>,
    /// Opciones y motor del relleno (el motor reserva sus búferes al primer uso).
    fill_opts: document::FillOptions,
    fill_engine: Option<oniri_brush_core::SmartFillCore>,
    /// Última presión del lápiz y si la entrada actual viene de un lápiz (no ratón).
    pen_pressure: f32,
    pen_active: bool,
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
    canvas_texture: Option<egui::TextureHandle>,
    upload_scratch: Vec<u8>,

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
        Self {
            doc,
            total_frames: 24,
            fps: 12,
            is_playing: false,
            last_playback_tick: Instant::now(),
            tool_mode: ToolMode::Brush,
            brush_settings: BrushSettings::from_preset(BrushPreset::GPen),
            brush_color: [0.12, 0.11, 0.18],
            secondary_color: [1.0, 1.0, 1.0],
            recent_colors: Vec::new(),
            ui: ui::UiState::default(),
            appearance,
            fill_opts: document::FillOptions::default(),
            fill_engine: None,
            pen_pressure: 1.0,
            pen_active: false,
            stroke_tracker: StrokeTracker::default(),
            viewport: ViewportState::default(),
            viewport_initialized: false,
            last_canvas_rect: egui::Rect::NOTHING,
            last_canvas_center: egui::Pos2::ZERO,
            canvas_texture: None,
            upload_scratch: Vec::new(),
            metrics: Metrics::new(),
            show_metrics: bench.is_some(),
            bench,
            status_msg: "Listo".to_string(),
        }
    }

    /// Añade el color actual al inicio de los recientes (sin duplicados, máx. 12).
    pub(crate) fn push_recent_color(&mut self) {
        let c = self.brush_color;
        self.recent_colors.retain(|r| r != &c);
        self.recent_colors.insert(0, c);
        self.recent_colors.truncate(12);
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

    pub(crate) fn stroke_begin(&mut self, pos: egui::Pos2, pressure: f32) {
        if let Err(e) = self.doc.begin_stroke() {
            self.status_msg = e.to_string();
            return;
        }
        let pos = self.ruler_begin_stroke(pos); // gancho regla: ajuste al inicio
        let t0 = Instant::now();
        self.stroke_tracker.begin(pos, pressure);
        let color = self.color_u8();
        // Herramienta Difuminar: parámetros propios; si no, gancho de mezcla de color del pincel.
        let blend_params = self.blend_stroke_setup(pos);
        // En máscara: el pincel revela (borra ocultación) y el borrador oculta.
        let erase = blend_params.is_none() && (self.brush_settings.preset.is_eraser() ^ self.doc.editing_mask());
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

    pub(crate) fn stroke_move(&mut self, pos: egui::Pos2, pressure: f32, is_pen: bool) {
        if !self.doc.is_stroking() {
            return;
        }
        let pos = self.ruler_snap(pos); // gancho regla: ajuste magnético
        let stab = self.brush_settings.stabilization;
        let n = self.stroke_tracker.stabilizer.add_raw_point(pos.x, pos.y, pressure, stab, is_pen);
        self.stamp_emitted(n);
    }

    pub(crate) fn stroke_end(&mut self) {
        if self.doc.is_stroking() {
            let n = self.stroke_tracker.stabilizer.flush_tail();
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
        }
        self.stroke_tracker.reset();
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
            for p in points.chunks_exact(3) {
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
        let size = [self.doc.width as usize, self.doc.height as usize];
        if self.canvas_texture.as_ref().is_some_and(|t| t.size() != size) {
            self.canvas_texture = None;
            self.upload_scratch = Vec::new();
            self.viewport_initialized = false;
        }
        if self.canvas_texture.is_none() {
            self.doc.mark_all_dirty();
        }
        let t0 = Instant::now();
        let Some(r) = self.doc.composite_dirty() else { return };
        self.metrics.record_composite_ms(t0.elapsed().as_secs_f32() * 1000.0);

        let t1 = Instant::now();
        let (rw, rh) = ((r[2] - r[0]) as usize, (r[3] - r[1]) as usize);
        match &mut self.canvas_texture {
            Some(tex) => {
                self.doc.copy_composite_rect(r, &mut self.upload_scratch);
                let img = egui::ColorImage::from_rgba_unmultiplied([rw, rh], &self.upload_scratch);
                tex.set_partial([r[0] as usize, r[1] as usize], img, egui::TextureOptions::LINEAR);
            }
            None => {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [self.doc.width as usize, self.doc.height as usize],
                    &self.doc.composite,
                );
                self.canvas_texture = Some(ctx.load_texture("oniri_canvas", img, egui::TextureOptions::LINEAR));
            }
        }
        self.metrics.record_upload(t1.elapsed().as_secs_f32() * 1000.0, rw * rh * 4);
    }

    pub(crate) fn set_frame(&mut self, f: i32) {
        let f = f.clamp(1, self.total_frames);
        if f != self.doc.frame && !self.doc.is_stroking() {
            self.doc.set_frame(f);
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
                self.canvas_texture = None;
                p3 = format!(",\"canvas_resize_ms\":{resize:.1},\"canvas_rot_ms\":{rot:.1},\"canvas_res_ms\":{res:.1},\"canvas_size_ok\":{}", self.doc.width == w0 && self.doc.height == h0);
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
            self.viewport.handle_navigation(ui, &response, center);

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
            if self.bench.is_none() {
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
            if let Some(tex) = &self.canvas_texture {
                let uv = [egui::pos2(0.0, 0.0), egui::pos2(1.0, 0.0), egui::pos2(1.0, 1.0), egui::pos2(0.0, 1.0)];
                let mut mesh = egui::Mesh::with_texture(tex.id());
                for (p, t) in corners.iter().zip(uv) {
                    mesh.vertices.push(egui::epaint::Vertex { pos: *p, uv: t, color: egui::Color32::WHITE });
                }
                mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
                painter.add(egui::Shape::mesh(mesh));
            }
            painter.add(egui::Shape::closed_line(corners.to_vec(), egui::Stroke::new(1.0_f32, pal::BORDER())));

            if let Some(hover) = response.hover_pos() {
                if canvas_rect.contains(hover) && matches!(self.tool_mode, ToolMode::Brush | ToolMode::Eraser) {
                    let r = (self.brush_settings.size * 0.5 * self.viewport.zoom).max(1.5);
                    let c = if self.doc.editing_mask() {
                        pal::ACCENT_LAVENDER() // editando máscara
                    } else if self.tool_mode == ToolMode::Eraser {
                        pal::DANGER()
                    } else {
                        egui::Color32::from_white_alpha(190)
                    };
                    painter.circle_stroke(hover, r, egui::Stroke::new(1.2_f32, c));
                }
            }

            if self.viewport.show_grid {
                self.grid_overlay(&painter, cv);
            }

            // Superposiciones de herramientas (hormigas de selección, gizmo de transformar, figuras…).
            self.select_overlay(&painter, cv);
            self.transform_overlay(ctx, &painter, cv);
            self.shape_overlay(&painter, cv);
            self.gradient_overlay(ctx, &painter, cv);
            self.ruler_overlay(ctx, &painter, cv);
            self.liquify_overlay(ctx, &painter, cv);
            self.blend_overlay(ctx, &painter, cv);
            self.text_overlay(ctx, &painter, cv);
            self.decoration_overlay(ctx, &painter, cv);

            if self.show_metrics {
                self.metrics.draw_overlay(&painter, rect);
            }
        });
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

    /// Zoom por pasos centrado en el lienzo (menú Ver / Ctrl + / Ctrl -).
    pub(crate) fn zoom_by(&mut self, factor: f32) {
        let c = self.last_canvas_center;
        self.viewport.zoom_step(factor, c, c);
    }

    /// Entrada del lienzo: herramientas y trazo.
    fn canvas_input(&mut self, ctx: &egui::Context, response: &egui::Response, canvas_rect: egui::Rect, center: egui::Pos2, doc_w: f32, doc_h: f32) {
        {

            let wants_pan = self.tool_mode == ToolMode::Pan || ctx.input(|i| i.key_down(egui::Key::Space));
            if wants_pan {
                if self.doc.is_stroking() {
                    self.stroke_end();
                }
                if response.dragged_by(egui::PointerButton::Primary) {
                    self.viewport.pan += response.drag_delta();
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
            match self.tool_mode {
                ToolMode::Select => self.select_input(ctx, response, cv),
                ToolMode::Move => self.transform_input(ctx, response, cv),
                ToolMode::Shape => self.shape_input(ctx, response, cv),
                ToolMode::Rotate => self.rotate_input(ctx, response, cv),
                ToolMode::Brush | ToolMode::Eraser => {
                    self.brush_input(ctx, response, canvas_rect, center, doc_w, doc_h);
                }
                ToolMode::Eyedropper => {
                    if response.clicked() || response.dragged() {
                        if let Some(rgb) = doc_pos.and_then(|p| self.doc.sample_composite(p.x, p.y)) {
                            self.brush_color = rgb;
                        }
                    }
                    if response.drag_stopped() || response.clicked() {
                        self.tool_mode = ToolMode::Brush;
                    }
                }
                ToolMode::Fill => self.fill_input(ctx, response, cv),
                ToolMode::Pan => {}
                ToolMode::Gradient => self.gradient_input(ctx, response, cv),
                ToolMode::Ruler => self.ruler_input(ctx, response, cv),
                ToolMode::Liquify => self.liquify_input(ctx, response, cv),
                ToolMode::Blend => self.blend_input(ctx, response, cv),
                ToolMode::Text => self.text_input(ctx, response, cv),
            }
        }
    }

    /// Trazo con pincel/borrador, al estilo de Clip Studio:
    /// - empieza en el instante del clic (no al superar el umbral de arrastre);
    /// - usa TODAS las muestras del puntero/lápiz del frame (no solo la última), cada una con su presión;
    /// - termina al soltar el botón aunque el puntero salga del lienzo.
    fn brush_input(&mut self, ctx: &egui::Context, response: &egui::Response, _canvas_rect: egui::Rect, center: egui::Pos2, doc_w: f32, doc_h: f32) {
        let mut pressed_at: Option<egui::Pos2> = None;
        let mut released = false;
        let mut touches: Vec<(egui::Pos2, f32)> = Vec::new();
        let mut moves: Vec<egui::Pos2> = Vec::new();
        let primary_down = ctx.input(|i| {
            for ev in &i.events {
                match ev {
                    egui::Event::Touch { pos, force, .. } => touches.push((*pos, force.unwrap_or(1.0))),
                    egui::Event::PointerMoved(p) => moves.push(*p),
                    egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, .. } => pressed_at = Some(*pos),
                    egui::Event::PointerButton { button: egui::PointerButton::Primary, pressed: false, .. } => released = true,
                    _ => {}
                }
            }
            i.pointer.primary_down()
        });
        if let Some(&(_, f)) = touches.last() {
            self.pen_pressure = f;
            self.pen_active = true;
        } else if !moves.is_empty() && !self.doc.is_stroking() {
            // Movimiento solo de ratón fuera de un trazo: volver a presión de ratón.
            self.pen_active = false;
        }
        let to_doc = |vp: &ViewportState, p: egui::Pos2| vp.screen_to_doc_unclamped(p, center, doc_w, doc_h);

        // 1) Inicio inmediato al presionar sobre el lienzo.
        if let Some(sp) = pressed_at {
            if !self.doc.is_stroking() && response.hovered() {
                let pressure = if self.pen_active { touches.first().map_or(self.pen_pressure, |t| t.1) } else { 1.0 };
                self.stroke_begin(to_doc(&self.viewport, sp), pressure);
            }
        }

        // 2) Todas las muestras del frame, en orden.
        if self.doc.is_stroking() {
            let is_pen = !touches.is_empty() || self.pen_active;
            if !touches.is_empty() {
                for (p, f) in touches {
                    let d = to_doc(&self.viewport, p);
                    self.stroke_move(d, f, true);
                }
            } else {
                let pressure = if is_pen { self.pen_pressure } else { 1.0 };
                for p in moves {
                    let d = to_doc(&self.viewport, p);
                    self.stroke_move(d, pressure, is_pen);
                }
            }
            // 3) Fin al soltar (o si el botón ya no está pulsado).
            if released || !primary_down {
                self.stroke_end();
            }
            ctx.request_repaint();
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let typing = ctx.wants_keyboard_input();
        self.appearance_shortcuts(ctx);
        // Atajos propios de cada herramienta / menú (Ctrl+A, Ctrl+T, Ctrl+S…).
        if !typing {
            self.select_shortcuts(ctx);
            self.transform_shortcuts(ctx);
            self.io_shortcuts(ctx);
            self.shape_shortcuts(ctx);
            self.edit_shortcuts(ctx);
            self.gradient_shortcuts(ctx);
            self.ruler_shortcuts(ctx);
            self.liquify_shortcuts(ctx);
            self.blend_shortcuts(ctx);
            self.text_shortcuts(ctx);
            self.layer_order_shortcuts(ctx);
            if !self.doc.is_transforming() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
                self.toggle_all_panels();
            }
        }
        let mut zoom: Option<f32> = None;
        ctx.input(|i| {
            if !typing && i.modifiers.command && i.key_pressed(egui::Key::Z) {
                if i.modifiers.shift { self.doc.redo(); } else { self.doc.undo(); }
            } else if !typing && i.modifiers.command && i.key_pressed(egui::Key::Y) {
                self.doc.redo();
            } else if i.modifiers.command && i.key_pressed(egui::Key::Num0) {
                self.viewport_initialized = false;
            } else if i.modifiers.command && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)) {
                zoom = Some(1.25);
            } else if i.modifiers.command && i.key_pressed(egui::Key::Minus) {
                zoom = Some(0.8);
            } else if i.modifiers.command && i.key_pressed(egui::Key::Num1) {
                self.viewport.zoom = 1.0;
                self.viewport.pan = egui::Vec2::ZERO;
            } else if i.modifiers.command && i.key_pressed(egui::Key::Quote) {
                self.viewport.show_grid = !self.viewport.show_grid;
            }
            if i.key_pressed(egui::Key::F3) {
                self.show_metrics = !self.show_metrics;
            }
            if typing || i.modifiers.command || i.modifiers.alt {
                return;
            }
            // "-" y "^" en CSP; aquí F/Shift+F no chocan con herramientas: F voltea la vista.
            if i.key_pressed(egui::Key::F) {
                if i.modifiers.shift { self.viewport.flip_y = !self.viewport.flip_y; } else { self.viewport.flip_x = !self.viewport.flip_x; }
            }
            if i.key_pressed(egui::Key::B) {
                self.tool_mode = ToolMode::Brush;
                if self.brush_settings.preset.is_eraser() {
                    self.brush_settings = BrushSettings::from_preset(BrushPreset::GPen);
                }
            } else if i.key_pressed(egui::Key::E) {
                self.tool_mode = ToolMode::Eraser;
                if !self.brush_settings.preset.is_eraser() {
                    self.brush_settings = BrushSettings::from_preset(BrushPreset::HardEraser);
                }
            } else if i.key_pressed(egui::Key::I) {
                self.tool_mode = ToolMode::Eyedropper;
            } else if i.key_pressed(egui::Key::G) {
                self.tool_mode = if i.modifiers.shift { ToolMode::Gradient } else { ToolMode::Fill };
            } else if i.key_pressed(egui::Key::M) {
                self.tool_mode = ToolMode::Select;
            } else if i.key_pressed(egui::Key::V) {
                self.tool_mode = ToolMode::Move;
            } else if i.key_pressed(egui::Key::U) {
                self.tool_mode = if i.modifiers.shift { ToolMode::Ruler } else { ToolMode::Shape };
            } else if i.key_pressed(egui::Key::L) {
                self.tool_mode = ToolMode::Liquify;
            } else if i.key_pressed(egui::Key::N) {
                self.tool_mode = ToolMode::Blend;
            } else if i.key_pressed(egui::Key::T) {
                self.tool_mode = ToolMode::Text;
            } else if i.key_pressed(egui::Key::R) {
                self.tool_mode = ToolMode::Rotate;
            } else if i.key_pressed(egui::Key::H) {
                self.tool_mode = ToolMode::Pan;
            } else if i.key_pressed(egui::Key::O) {
                self.doc.onion.enabled = !self.doc.onion.enabled;
                self.doc.mark_all_dirty();
            } else if i.key_pressed(egui::Key::Enter) {
                self.is_playing = !self.is_playing;
            } else if i.key_pressed(egui::Key::Delete) {
                if let Err(e) = self.doc.clear_active() {
                    self.status_msg = e.into();
                }
            } else if i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::Comma) {
                let f = self.doc.frame - 1;
                self.set_frame(f);
            } else if i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::Period) {
                let f = self.doc.frame + 1;
                self.set_frame(f);
            }
        });
        if let Some(f) = zoom {
            self.zoom_by(f);
        }
    }
}

impl eframe::App for OniriApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.metrics.begin_frame();
        self.io_poll_clip(ctx);
        self.handle_shortcuts(ctx);

        if self.is_playing {
            let frame_dur = Duration::from_secs_f32(1.0 / self.fps.max(1) as f32);
            if self.last_playback_tick.elapsed() >= frame_dur {
                self.last_playback_tick = Instant::now();
                let next = if self.doc.frame >= self.total_frames { 1 } else { self.doc.frame + 1 };
                self.set_frame(next);
            }
            ctx.request_repaint();
        }
        self.bench_tick(ctx);
        if self.show_metrics {
            ctx.request_repaint_after(Duration::from_millis(250));
        }

        // Orden: barras de ventana, laterales y luego la línea de tiempo (solo entre los docks,
        // como en la versión web) y el lienzo.
        self.window_frame(ctx);
        self.top_bar(ctx);
        if self.appearance.layout.show_status_bar {
            self.status_bar(ctx);
        }
        self.tools_panel(ctx);
        if self.appearance.layout.show_left_dock {
            self.left_dock(ctx);
        }
        if self.appearance.layout.show_layers {
            self.right_panel(ctx);
        }
        if self.appearance.layout.show_timeline {
            self.timeline_panel(ctx);
        }
        self.canvas(ctx);
        self.window_outline(ctx);
        self.metrics.end_frame();
    }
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
                for f in 1..=total.max(1) {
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
                "ok": true, "fps": fps, "total_frames": total, "frame": doc.frame, "layers_in_doc": doc.layers.len(),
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

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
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
    // Backend gráfico: GL por defecto (≈150 MB en reposo frente a ≈350 MB de Vulkan/DX12,
    // y >250 FPS). Se puede forzar con `--gpu dx12|vulkan|gl` o la variable WGPU_BACKEND.
    if let Some(i) = args.iter().position(|a| a == "--gpu") {
        if let Some(b) = args.get(i + 1) {
            std::env::set_var("WGPU_BACKEND", b);
        }
    } else if std::env::var_os("WGPU_BACKEND").is_none() {
        std::env::set_var("WGPU_BACKEND", "gl");
    }
    let uncapped = bench.is_some() || args.iter().any(|a| a == "--no-vsync");

    // El benchmark usa la apariencia de fábrica para que las medidas sean comparables.
    let appearance = if bench.is_some() { appearance::Appearance::default() } else { appearance::Appearance::load() };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Oniri")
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

    eframe::run_native(
        "Oniri",
        native_options,
        Box::new(move |cc| {
            let font_err = theme::apply(&cc.egui_ctx, &appearance).err();
            let mut app = OniriApp::new(bench, appearance);
            if let Some(e) = font_err {
                app.status_msg = e;
            }
            Ok(Box::new(app))
        }),
    )
}
