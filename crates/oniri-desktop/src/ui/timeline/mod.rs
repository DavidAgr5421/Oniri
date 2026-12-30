//! Panel de línea de tiempo (cabecera de transporte, columna de pistas, regla y rejilla de cels).
//! Especificación: crates/oniri-desktop/UI_SPEC.md ("Línea de tiempo").
//!
//! El desplazamiento se gestiona a mano (`scroll_x` / `scroll_y`) para que la regla quede fija
//! arriba y la columna de pistas comparta el desplazamiento vertical con la rejilla. Solo se
//! pintan las columnas visibles, así que 10000 frames cuestan lo mismo que 24.
//!
//! La línea de tiempo se puede recorrer y editar en toda su extensión (desde `MIN_START_FRAME`
//! hasta más allá del último contenido). El rango de reproducción solo marca qué se reproduce:
//! sus extremos se arrastran en la regla y lo que queda fuera se ve atenuado.
#![allow(unused_imports)]
use super::prelude::*;
use crate::clipboard::ClipMark;
use crate::document::{CelSpan, FrameRange, FrameSel, MotionSel, MAX_FRAME, MIN_START_FRAME};
use egui::vec2;

mod commands;
#[cfg(test)]
mod gesture_tests;
mod grid;
mod header;
mod keys;
mod menu;
mod select;

pub(crate) use commands::FrameCmd;

pub(crate) struct TimelineUi {
    /// Ancho de celda (px) del zoom: 10..=64.
    pub cell_w: f32,
    /// Ancho de la columna de pistas: 120..=380.
    pub track_w: f32,
    /// Desplazamiento desde el borde izquierdo de la extensión (`MIN_START_FRAME`).
    pub scroll_x: f32,
    pub scroll_y: f32,
    /// Colocar la vista sobre el inicio de reproducción en el próximo pintado.
    home: bool,
    /// Ancho de celda y frame actual del pintado anterior.
    last_cw: f32,
    last_frame: Option<i32>,
    /// Caché (id de capa, nº de cels) refrescada cada ~0.3 s.
    counts: Vec<(u32, i32)>,
    counts_t: f64,
    /// Frames seleccionados.
    sel: FrameSel,
    /// La selección es un rango elegido a mano (recuadro, Mayús o Ctrl): F5-F7 actúan sobre él.
    sel_range: bool,
    /// Punto desde el que extiende Mayús.
    anchor: Option<select::Anchor>,
    /// Cabezal y capa activa (id) con los que la selección sigue valiendo.
    sel_at: (i32, Option<u32>),
    /// Estado del portapapeles del sistema al copiar frames, y cómo consultarlo.
    frame_mark: Option<ClipMark>,
    probe: fn() -> Option<ClipMark>,
    /// Pulsación o arrastre en curso sobre la rejilla.
    gesture: select::Gesture,
    /// Último fotograma en que se pintó el panel / tuvo el puntero encima.
    seen_pass: Option<u64>,
    hover_pass: Option<u64>,
    /// Arrastre de un extremo del rango de reproducción.
    range_drag: Option<RangeDrag>,
    /// Arrastre de un corchete del papel cebolla.
    onion_drag: Option<OnionDrag>,
    /// Capa y frame bajo el último clic derecho (para el menú contextual).
    ctx: Option<(usize, i32)>,
    /// Frame bajo el último clic derecho en zona vacía de la línea de tiempo.
    empty_ctx: Option<i32>,
    /// Claves de movimiento seleccionadas, la última pulsada y el gesto en curso sobre su fila.
    ksel: MotionSel,
    kprimary: Option<(u32, i32)>,
    kgesture: keys::KeyGesture,
    /// Capa y frame bajo el último clic derecho en la fila de claves.
    key_ctx: Option<(u32, i32)>,
    /// Inspector de la clave abierto.
    kinspect: bool,
    /// Último clic sobre una clave (capa, frame, instante), para detectar el doble clic.
    last_key_click: Option<(u32, i32, f64)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Handle {
    Start,
    End,
}

/// Corchete del papel cebolla arrastrado (`next` = el de los dibujos siguientes).
#[derive(Clone, Copy)]
struct OnionDrag {
    next: bool,
    /// Distancia del puntero al borde del corchete al empezar.
    offset: f32,
    /// Dibujos que abarcaba el corchete al pulsar (con la posición ajustada a los dibujos que hay).
    n0: u8,
    /// El puntero ya movió el borde a otro inicio de dibujo: antes no se cambia ninguna cuenta.
    moved: bool,
}

#[derive(Clone, Copy)]
struct RangeDrag {
    handle: Handle,
    /// Distancia del puntero al límite arrastrado al empezar.
    offset: f32,
}

impl TimelineUi {
    /// Al cambiar de documento (se conservan los anchos de celda y de pistas).
    pub(super) fn reset_document(&mut self) {
        (self.scroll_x, self.scroll_y) = (0.0, 0.0);
        (self.home, self.last_frame) = (true, None);
        self.counts.clear();
        self.counts_t = f64::NEG_INFINITY;
        (self.range_drag, self.ctx, self.empty_ctx) = (None, None, None);
        self.gesture = Default::default();
        self.clear_selection();
        self.clear_keys();
        (self.key_ctx, self.kinspect) = (None, false);
    }
}

impl Default for TimelineUi {
    fn default() -> Self {
        Self {
            cell_w: 24.0,
            track_w: 180.0,
            scroll_x: 0.0,
            scroll_y: 0.0,
            home: true,
            last_cw: 24.0,
            last_frame: None,
            counts: Vec::new(),
            counts_t: f64::NEG_INFINITY,
            sel: FrameSel::default(),
            sel_range: false,
            anchor: None,
            sel_at: (0, None),
            frame_mark: None,
            probe: crate::clipboard::quick_mark,
            gesture: Default::default(),
            seen_pass: None,
            hover_pass: None,
            range_drag: None,
            onion_drag: None,
            ctx: None,
            empty_ctx: None,
            ksel: MotionSel::default(),
            kprimary: None,
            kgesture: Default::default(),
            key_ctx: None,
            kinspect: false,
            last_key_click: None,
        }
    }
}

/// Margen a la izquierda del primer frame, para que quepa el tirador de inicio.
const LEAD: f32 = 10.0;
/// Columnas libres que se pueden recorrer más allá del último contenido.
const EXTENT_PAD: i32 = 100;
/// Columnas que se dejan a la izquierda al llevar la vista a un frame.
const HOME_COLS: f32 = 2.0;

/// Desplazamiento horizontal (px, sin scroll) del borde izquierdo de la columna del frame `f`.
fn frame_to_x(f: i32, cw: f32) -> f32 {
    LEAD + f.saturating_sub(MIN_START_FRAME) as f32 * cw
}

/// Frame cuya columna contiene el desplazamiento `x` (inversa de `frame_to_x`, sin recortar).
fn x_to_frame(x: f32, cw: f32) -> i32 {
    (((x - LEAD) / cw).floor() as i32).saturating_add(MIN_START_FRAME)
}

/// Frame cuyo borde izquierdo está más cerca del desplazamiento `x`.
fn boundary_at(x: f32, cw: f32) -> i32 {
    (((x - LEAD) / cw).round() as i32).saturating_add(MIN_START_FRAME)
}

/// Último frame hasta el que se puede desplazar la vista: crece con el contenido, con los rangos
/// y con el cabezal, así que siempre se puede seguir avanzando.
fn extent_end(playback: FrameRange, export: FrameRange, last_key: Option<i32>, cur: i32) -> i32 {
    playback.end.max(export.end).max(cur).max(last_key.unwrap_or(cur)).saturating_add(EXTENT_PAD).min(MAX_FRAME)
}

/// Desplazamiento que deja `frame` cerca del borde izquierdo.
fn scroll_to_frame(frame: i32, cw: f32) -> f32 {
    (frame_to_x(frame, cw) - HOME_COLS * cw).max(0.0)
}

/// Conserva el frame del borde izquierdo al cambiar el ancho de celda.
fn zoom_scroll(sx: f32, old_cw: f32, cw: f32) -> f32 {
    ((sx - LEAD) * cw / old_cw + LEAD).max(0.0)
}

/// Limita el desplazamiento. Si la extensión encoge (el cabezal retrocede), la vista no salta:
/// solo no deja avanzar más allá de donde ya estaba.
fn clamp_scroll(wanted: f32, previous: f32, max: f32) -> f32 {
    wanted.clamp(0.0, max.max(previous))
}

/// Primer y último frame con columna visible en una vista de `width` px.
fn visible_frames(sx: f32, width: f32, cw: f32) -> (i32, i32) {
    (x_to_frame(sx, cw).clamp(MIN_START_FRAME, MAX_FRAME), x_to_frame(sx + width, cw).clamp(MIN_START_FRAME, MAX_FRAME))
}

/// Rango resultante de llevar un extremo hasta el límite entre frames `boundary`.
fn drag_range(range: FrameRange, handle: Handle, boundary: i32) -> FrameRange {
    match handle {
        Handle::Start => FrameRange::new(boundary.min(range.end), range.end),
        Handle::End => FrameRange::new(range.start, boundary.saturating_sub(1).max(range.start)),
    }
}

/// Fin (exclusivo) del bloque que se dibuja para un tramo: el que queda abierto llega hasta el
/// fin de reproducción, donde está su borde arrastrable.
fn block_end(span: CelSpan, playback_end: i32) -> i32 {
    if span.end == i32::MAX {
        playback_end.max(span.start).saturating_add(1)
    } else {
        span.end
    }
}

impl OniriApp {
    /// Panel "Línea de tiempo".
    pub(super) fn timeline_panel(&mut self, ui: &mut egui::Ui) {
        let mut tl = std::mem::take(&mut self.ui.timeline);
        let panel_rect = ui.available_rect_before_wrap();
        if ui.rect_contains_pointer(panel_rect) {
            tl.hover_pass = Some(ui.ctx().cumulative_pass_nr());
        }
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        self.timeline_header(ui, &mut tl);
        self.timeline_body(ui, &mut tl);
        self.key_inspector(ui.ctx(), &mut tl);
        self.ui.timeline = tl;
        // Un cambio de rango (arrastre o campo numérico) entra en el historial al soltar.
        if !ui.input(|i| i.pointer.any_down()) {
            self.doc.end_range_edit();
            // Igual con la edición de una clave en el inspector.
            self.doc.motion_close();
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Ranges;

    fn app() -> OniriApp {
        OniriApp::new(None, crate::appearance::Appearance::default())
    }

    fn drag(a: &mut OniriApp) {
        a.stroke_begin(egui::pos2(100.0, 100.0), 1.0);
        a.stroke_move(egui::pos2(200.0, 160.0), 1.0, false);
        a.stroke_end();
    }

    #[test]
    fn app_strokes_create_cels_only_when_painting() {
        use crate::brush::BrushPreset;
        let mut a = app();
        a.set_frame(3);
        let pen = a.brush_settings.preset;
        let eraser = BrushPreset::ALL.into_iter().find(|p| p.is_eraser()).unwrap();
        a.set_preset(eraser);
        drag(&mut a);
        assert!(!a.doc.can_undo() && !a.has_unsaved_changes());
        assert!(a.doc.layers[a.doc.active].cel_list().is_empty());
        assert!(a.status_msg.starts_with("Frame vacío"));
        a.set_preset(pen);
        drag(&mut a);
        assert!(a.poll_cel_notice());
        assert_eq!(a.status_msg, "Nuevo cel «1» en el frame 3");
        assert!(a.doc.undo());
        assert!(!a.doc.can_undo());
        assert!(a.doc.layers[a.doc.active].cel_list().is_empty());
    }

    #[test]
    fn auto_cel_prefs_are_saved_and_restored() {
        use crate::document::{AutoCel, CelLength, HeldFrame};
        let path = std::env::temp_dir().join(format!("oniri-anim-app-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut a = app();
        a.load_anim_prefs(path.clone());
        let p = AutoCel { held: HeldFrame::NewBlank, length: CelLength::OneFrame };
        a.set_auto_cel(p);
        let mut b = app();
        b.load_anim_prefs(path.clone());
        assert_eq!(b.doc.auto_cel, p);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn frame_x_conversion_covers_the_whole_extent() {
        let cw = 24.0;
        assert_eq!(frame_to_x(MIN_START_FRAME, cw), LEAD);
        assert_eq!(frame_to_x(1, cw), LEAD + 241.0 * cw);
        for f in [MIN_START_FRAME, -37, -1, 0, 1, 7, 100, 5000] {
            let x = frame_to_x(f, cw);
            assert_eq!(x_to_frame(x, cw), f);
            assert_eq!(x_to_frame(x + cw - 0.5, cw), f);
            assert_eq!(boundary_at(x + cw * 0.4, cw), f);
            assert_eq!(boundary_at(x - cw * 0.4, cw), f);
        }
        // En el margen izquierdo no hay columna.
        assert_eq!(x_to_frame(0.0, cw), MIN_START_FRAME - 1);
        assert_eq!(visible_frames(0.0, 240.0, cw), (MIN_START_FRAME, MIN_START_FRAME + 9));
    }

    #[test]
    fn scroll_reaches_left_of_the_playback_start() {
        let cw = 20.0;
        let range = FrameRange::new(10, 30);
        let home = scroll_to_frame(range.start, cw);
        assert_eq!(x_to_frame(home + 0.1, cw), 8);
        // Desde ahí se puede retroceder hasta el primer frame editable.
        assert_eq!(clamp_scroll(home - 10_000.0, home, 9000.0), 0.0);
        assert_eq!(scroll_to_frame(MIN_START_FRAME, cw), 0.0);
        // La extensión crece con contenido y cabezal; al encoger, la vista no salta.
        assert_eq!(extent_end(range, range, None, 1), 30 + EXTENT_PAD);
        assert_eq!(extent_end(range, FrameRange::new(1, 60), Some(45), -5), 60 + EXTENT_PAD);
        assert_eq!(extent_end(range, range, Some(90), 200), 200 + EXTENT_PAD);
        assert_eq!(extent_end(range, range, None, MAX_FRAME), MAX_FRAME);
        assert_eq!(clamp_scroll(500.0, 500.0, 100.0), 500.0);
        assert_eq!(clamp_scroll(600.0, 500.0, 100.0), 500.0);
        assert_eq!(clamp_scroll(400.0, 500.0, 100.0), 400.0);
        // El zoom conserva el frame de la izquierda.
        assert_eq!(x_to_frame(zoom_scroll(frame_to_x(-12, cw), cw, 48.0) + 0.1, 48.0), -12);
    }

    #[test]
    fn range_handles_clamp_to_each_other_and_the_extent() {
        let r = FrameRange::new(1, 24);
        assert_eq!(drag_range(r, Handle::Start, -8), FrameRange::new(-8, 24));
        assert_eq!(drag_range(r, Handle::Start, 12), FrameRange::new(12, 24));
        assert_eq!(drag_range(r, Handle::Start, 99), FrameRange::new(24, 24));
        assert_eq!(drag_range(r, Handle::Start, -999), FrameRange::new(MIN_START_FRAME, 24));
        assert_eq!(drag_range(r, Handle::End, 49), FrameRange::new(1, 48));
        assert_eq!(drag_range(r, Handle::End, -50), FrameRange::new(1, 1));
        assert_eq!(FrameRange::new(-9, -4), FrameRange { start: -9, end: -4 });
        assert_eq!(FrameRange::new(30, 10), FrameRange { start: 30, end: 30 });
        assert_eq!(block_end(CelSpan { start: -4, end: 3, cel: 1 }, 24), 3);
        assert_eq!(block_end(CelSpan { start: -4, end: i32::MAX, cel: 1 }, 24), 25);
        assert_eq!(block_end(CelSpan { start: 40, end: i32::MAX, cel: 1 }, 24), 41);
    }

    #[test]
    fn range_change_is_one_undo_step_per_gesture() {
        let mut a = app();
        let set = |a: &mut OniriApp, s, e| a.doc.edit_ranges(Ranges { playback: FrameRange::new(s, e), export: None });
        set(&mut a, -1, 24);
        set(&mut a, -2, 24);
        set(&mut a, -6, 30);
        assert!(!a.doc.can_undo() && a.has_unsaved_changes());
        a.doc.end_range_edit();
        assert!(a.doc.undo());
        assert_eq!(a.frame_range(), FrameRange::new(1, 24));
        assert!(!a.doc.can_undo() && !a.has_unsaved_changes());
        assert!(a.doc.redo());
        assert_eq!(a.frame_range(), FrameRange::new(-6, 30));
        // Un gesto que vuelve a su punto de partida no deja rastro ni pierde el rehacer.
        a.doc.undo();
        set(&mut a, 5, 24);
        set(&mut a, 1, 24);
        a.doc.end_range_edit();
        assert!(!a.doc.can_undo() && a.doc.can_redo());
        // Deshacer en pleno arrastre cierra primero el gesto.
        set(&mut a, 3, 24);
        assert!(a.doc.undo());
        assert_eq!(a.frame_range(), FrameRange::new(1, 24));
    }

    #[test]
    fn export_range_follows_playback_unless_set() {
        let mut a = app();
        let playback = FrameRange::new(3, 9);
        a.doc.set_ranges(Ranges { playback, export: None });
        assert_eq!(a.doc.export_range(), playback);
        a.doc.set_ranges(Ranges { playback, export: Some(FrameRange::new(-4, 2)) });
        assert_eq!(a.doc.export_range(), FrameRange::new(-4, 2));
        assert!(a.doc.undo());
        assert_eq!(a.doc.export_range(), playback);
    }

    #[test]
    fn playback_steps_with_and_without_loop() {
        let r = FrameRange::new(-2, 3);
        assert_eq!(r.next_playback_frame(-2, false), Some(-1));
        assert_eq!(r.next_playback_frame(3, true), Some(-2));
        assert_eq!(r.next_playback_frame(3, false), None);
        assert_eq!(r.next_playback_frame(-9, false), Some(-2));
        assert_eq!(r.next_playback_frame(40, true), Some(-2));
        assert_eq!(r.play_from(0, false), 0);
        assert_eq!(r.play_from(3, true), 3);
        assert_eq!(r.play_from(3, false), -2);
        assert_eq!(r.play_from(-3, true), -2);
        assert_eq!(r.play_from(4, true), -2);

        let mut a = app();
        a.doc.set_ranges(Ranges { playback: FrameRange::new(5, 6), export: None });
        a.loop_playback = false;
        a.toggle_play();
        assert_eq!((a.doc.frame, a.is_playing), (5, true));
        a.playback_step();
        assert_eq!((a.doc.frame, a.is_playing), (6, true));
        a.playback_step();
        assert_eq!((a.doc.frame, a.is_playing), (6, false));
        a.toggle_play();
        assert_eq!((a.doc.frame, a.is_playing), (5, true));
        a.loop_playback = true;
        a.playback_step();
        a.playback_step();
        assert_eq!((a.doc.frame, a.is_playing), (5, true));
    }

    #[test]
    fn drawing_outside_the_playback_range_creates_a_cel_and_keeps_it() {
        let mut a = app();
        a.doc.auto_cel.held = crate::document::HeldFrame::NewBlank;
        a.doc.set_ranges(Ranges { playback: FrameRange::new(5, 10), export: None });
        for f in [-30, 60] {
            a.set_frame(f);
            assert_eq!(a.doc.frame, f);
            drag(&mut a);
            assert!(a.poll_cel_notice());
            assert!(a.doc.layers[a.doc.active].cel_at(f).is_some());
        }
        a.doc.set_ranges(Ranges { playback: FrameRange::new(20, 22), export: None });
        let l = &a.doc.layers[a.doc.active];
        assert_eq!(l.cel_list().len(), 2);
        let spans: Vec<_> = l.spans_in(MIN_START_FRAME, 100).iter().map(|s| (s.start, s.end)).collect();
        assert_eq!(spans, vec![(-30, 60), (60, i32::MAX)]);
        assert_eq!(l.spans_in(0, 5).len(), 1);
        assert!(l.spans_in(MIN_START_FRAME, -31).is_empty());
        assert_eq!(a.doc.last_key_frame(), Some(60));
    }

    /// Un fotograma del panel con la entrada dada.
    fn panel_frame(a: &mut OniriApp, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 220.0))),
            events,
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| a.timeline_panel(ui));
        });
    }

    fn button(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() },
        ]
    }

    /// Pulsa en `from`, arrastra hasta `to` y suelta.
    fn panel_drag(a: &mut OniriApp, ctx: &egui::Context, from: egui::Pos2, to: egui::Pos2) {
        panel_frame(a, ctx, vec![egui::Event::PointerMoved(from)]);
        panel_frame(a, ctx, button(from, true));
        panel_frame(a, ctx, vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
        panel_frame(a, ctx, vec![egui::Event::PointerMoved(to)]);
        panel_frame(a, ctx, button(to, false));
        panel_frame(a, ctx, vec![]);
    }

    #[test]
    fn ruler_handles_change_the_range_and_the_rest_of_the_ruler_scrubs() {
        let (mut a, ctx) = (app(), egui::Context::default());
        panel_frame(&mut a, &ctx, vec![]);
        let (cw, sx, grid_x) = (a.ui.timeline.cell_w, a.ui.timeline.scroll_x, a.ui.timeline.track_w);
        let x_of = |f: i32| grid_x - sx + frame_to_x(f, cw);
        // Cabecera (38 px + 4 de separación) y regla debajo: tiradores en su franja inferior.
        let (top, low) = (42.0 + 6.0, 42.0 + 22.0);

        let end = egui::pos2(x_of(25) + 4.0, low);
        panel_drag(&mut a, &ctx, end, end + vec2(6.0 * cw, 0.0));
        assert_eq!((a.frame_range(), a.doc.frame), (FrameRange::new(1, 30), 1));
        let start = egui::pos2(x_of(1) - 4.0, low);
        panel_drag(&mut a, &ctx, start, start - vec2(cw, 0.0));
        assert_eq!((a.frame_range(), a.doc.frame), (FrameRange::new(0, 30), 1));
        assert!(a.doc.undo());
        assert_eq!(a.frame_range(), FrameRange::new(1, 30));
        assert!(a.doc.undo());
        assert_eq!(a.frame_range(), FrameRange::new(1, 24));
        assert!(!a.doc.can_undo());

        // Por encima de los tiradores la regla sigue moviendo el cabezal, también fuera del rango.
        let from = egui::pos2(x_of(25) + 4.0, top);
        panel_drag(&mut a, &ctx, from, egui::pos2(x_of(-1) + 4.0, top));
        assert_eq!((a.frame_range(), a.doc.frame), (FrameRange::new(1, 24), -1));
        assert!(!a.doc.can_undo());
    }

    #[test]
    fn panel_scrolls_home_and_left_of_the_start() {
        let (mut a, ctx) = (app(), egui::Context::default());
        panel_frame(&mut a, &ctx, vec![]);
        let cw = a.ui.timeline.cell_w;
        assert_eq!(a.ui.timeline.scroll_x, scroll_to_frame(1, cw));
        panel_frame(&mut a, &ctx, vec![
            egui::Event::PointerMoved(egui::pos2(600.0, 150.0)),
            egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(100_000.0, 0.0), modifiers: Default::default() },
        ]);
        for _ in 0..60 {
            panel_frame(&mut a, &ctx, vec![]);
        }
        assert_eq!(a.ui.timeline.scroll_x, 0.0);
    }
}
