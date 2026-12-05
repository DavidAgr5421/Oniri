//! Gestos de la rejilla con entrada simulada de egui.
use super::*;
use egui::{pos2, Event, Key, Modifiers, PointerButton, Pos2};

struct Rig {
    a: OniriApp,
    ctx: egui::Context,
}

const NONE: Modifiers = Modifiers::NONE;
const CTRL: Modifiers = Modifiers { alt: false, ctrl: true, shift: false, mac_cmd: false, command: true };

impl Rig {
    /// `tracks` pistas; la de arriba (fila 0) queda activa.
    fn new(tracks: usize) -> Self {
        let mut a = OniriApp::new(None, crate::appearance::Appearance::default());
        for _ in 1..tracks {
            a.doc.add_layer(true);
        }
        a.doc.active = a.doc.anim_tracks()[0];
        // Las pruebas no dependen del portapapeles real del sistema.
        a.ui.timeline.probe = || None;
        let mut r = Rig { a, ctx: egui::Context::default() };
        r.frame(NONE, vec![]);
        r
    }

    /// Pone cels `(inicio, duración)` en la fila `row`.
    fn cels(&mut self, row: usize, spans: &[(i32, i32)]) {
        self.a.doc.active = self.a.doc.anim_tracks()[row];
        for &(f, len) in spans {
            self.a.doc.anim_new_cel(f).unwrap();
            self.a.doc.anim_set_duration(f, len).unwrap();
        }
        self.a.doc.active = self.a.doc.anim_tracks()[0];
    }

    fn spans(&self, row: usize) -> Vec<(i32, i32)> {
        let l = &self.a.doc.layers[self.a.doc.anim_tracks()[row]];
        l.spans_in(MIN_START_FRAME, MAX_FRAME).iter().map(|s| (s.start, s.end)).collect()
    }

    fn selection(&self, row: usize) -> Vec<(i32, i32)> {
        let l = &self.a.doc.layers[self.a.doc.anim_tracks()[row]];
        self.a.ui.timeline.sel.ranges(l.id).to_vec()
    }

    /// Un fotograma: atajos y panel, como en `update`.
    fn frame(&mut self, mods: Modifiers, events: Vec<Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 220.0))),
            modifiers: mods,
            events,
            ..Default::default()
        };
        let a = &mut self.a;
        let _ = self.ctx.run(input, |ctx| {
            a.handle_shortcuts(ctx);
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| a.timeline_panel(ui));
        });
    }

    fn x(&self, f: i32) -> f32 {
        let tl = &self.a.ui.timeline;
        tl.track_w - tl.scroll_x + frame_to_x(f, tl.cell_w)
    }

    /// Centro de la celda (fila, frame).
    fn at(&self, row: usize, f: i32) -> Pos2 {
        pos2(self.x(f) + self.a.ui.timeline.cell_w * 0.5, 70.0 + 38.0 * row as f32 + 19.0)
    }

    fn button(&mut self, p: Pos2, pressed: bool, mods: Modifiers) {
        self.frame(mods, vec![Event::PointerMoved(p), Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: mods }]);
    }

    fn click(&mut self, p: Pos2, mods: Modifiers) {
        self.frame(mods, vec![Event::PointerMoved(p)]);
        self.button(p, true, mods);
        self.button(p, false, mods);
        self.frame(NONE, vec![]);
    }

    /// Pulsa en `from` y arrastra hasta `to` sin soltar.
    fn hold_drag(&mut self, from: Pos2, to: Pos2, mods: Modifiers) {
        self.frame(NONE, vec![Event::PointerMoved(from)]);
        self.button(from, true, NONE);
        self.frame(mods, vec![Event::PointerMoved(from.lerp(to, 0.5))]);
        self.frame(mods, vec![Event::PointerMoved(to)]);
    }

    fn drag(&mut self, from: Pos2, to: Pos2, mods: Modifiers) {
        self.hold_drag(from, to, mods);
        self.button(to, false, mods);
        self.frame(NONE, vec![]);
    }

    fn key(&mut self, key: Key, mods: Modifiers) {
        self.frame(mods, vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: mods }]);
        self.frame(NONE, vec![]);
    }

    fn undo_depth(&mut self) -> usize {
        let mut n = 0;
        while self.a.doc.undo() {
            n += 1;
        }
        for _ in 0..n {
            assert!(self.a.doc.redo());
        }
        n
    }
}

#[test]
fn click_shift_ctrl_and_escape_select_frames() {
    let mut r = Rig::new(2);
    r.cels(0, &[(1, 3), (6, 2)]);
    r.cels(1, &[(2, 2)]);
    let p = r.at(0, 2);
    r.click(p, NONE);
    assert_eq!((r.selection(0), r.a.doc.frame), (vec![(1, 4)], 2));
    // Clic en un hueco: se selecciona el frame.
    let p = r.at(1, 9);
    r.click(p, NONE);
    assert_eq!((r.selection(0), r.selection(1), r.a.doc.frame), (vec![], vec![(9, 10)], 9));
    assert_eq!(r.a.doc.active, r.a.doc.anim_tracks()[1]);
    // Mayús: recuadro desde el ancla hasta el tramo pulsado.
    let p = r.at(0, 2);
    r.click(p, NONE);
    let p = r.at(1, 3);
    r.click(p, Modifiers::SHIFT);
    assert_eq!((r.selection(0), r.selection(1)), (vec![(1, 4)], vec![(1, 4)]));
    assert!(r.a.ui.timeline.sel_range);
    // Ctrl añade y quita.
    let p = r.at(0, 6);
    r.click(p, CTRL);
    assert_eq!(r.selection(0), vec![(1, 4), (6, 8)]);
    let p = r.at(0, 7);
    r.click(p, CTRL);
    assert_eq!(r.selection(0), vec![(1, 4)]);
    r.key(Key::Escape, NONE);
    assert!(r.a.ui.timeline.sel.is_empty());
}

#[test]
fn dragging_a_span_moves_copies_or_inserts_in_one_step() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 3), (6, 2)]);
    let base = r.undo_depth();
    let (from, to) = (r.at(0, 2), r.at(0, 12));
    r.drag(from, to, NONE);
    assert_eq!(r.spans(0), vec![(6, 8), (11, 14)]);
    assert_eq!((r.selection(0), r.a.doc.frame), (vec![(11, 14)], 12));
    assert_eq!(r.undo_depth(), base + 1);
    assert!(r.a.doc.undo());
    assert_eq!(r.spans(0), vec![(1, 4), (6, 8)]);
    // Alt al soltar copia (mismo cel).
    let (from, to) = (r.at(0, 1 + 1), r.at(0, 12));
    r.drag(from, to, Modifiers::ALT);
    assert_eq!(r.spans(0), vec![(1, 4), (6, 8), (11, 14)]);
    let l = &r.a.doc.layers[r.a.doc.active];
    assert_eq!(l.cel_at(1), l.cel_at(11));
    assert!(r.a.doc.undo());
    // Ctrl al soltar inserta y empuja.
    r.key(Key::Escape, NONE);
    let (from, to) = (r.at(0, 6), r.at(0, 1));
    r.drag(from + vec2(2.0, 0.0), to + vec2(2.0, 0.0), CTRL);
    assert_eq!(r.spans(0), vec![(1, 3), (3, 6)]);
    // Soltar donde estaba no crea historial.
    r.key(Key::Escape, NONE);
    let depth = r.undo_depth();
    let from = r.at(0, 4);
    r.drag(from, from + vec2(5.0, 0.0), NONE);
    assert_eq!(r.undo_depth(), depth);
}

#[test]
fn escape_cancels_a_drag() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 3)]);
    let depth = r.undo_depth();
    let (from, to) = (r.at(0, 2), r.at(0, 9));
    r.hold_drag(from, to, NONE);
    assert!(r.a.ui.timeline.gesture.dragging());
    r.key(Key::Escape, NONE);
    assert!(!r.a.ui.timeline.gesture.dragging());
    assert_eq!(r.selection(0), vec![(1, 4)], "Esc cancela el arrastre, no la selección");
    r.frame(NONE, vec![Event::PointerMoved(r.at(0, 10))]);
    r.button(r.at(0, 10), false, NONE);
    r.frame(NONE, vec![]);
    assert_eq!((r.spans(0), r.undo_depth()), (vec![(1, 4)], depth));
}

#[test]
fn box_selection_across_tracks_drags_together_and_keys_every_frame() {
    let mut r = Rig::new(3);
    r.cels(0, &[(2, 3)]);
    r.cels(1, &[(3, 2)]);
    let (from, to) = (r.at(0, 1), r.at(1, 5));
    r.drag(from, to, NONE);
    assert_eq!((r.selection(0), r.selection(1)), (vec![(1, 6)], vec![(1, 6)]));
    // Arrastrar desde dentro de la selección mueve las dos pistas, una fila abajo.
    let (from, to) = (r.at(0, 3), r.at(1, 8));
    r.drag(from, to, NONE);
    assert_eq!((r.spans(0), r.spans(1), r.spans(2)), (vec![], vec![(7, 10)], vec![(8, 10)]));
    assert!(r.a.doc.undo());
    assert_eq!((r.spans(0), r.spans(1), r.spans(2)), (vec![(2, 5)], vec![(3, 5)], vec![]));
    // F6 con rango: clave en cada frame, sin tocar las existentes.
    r.key(Key::Escape, NONE);
    let (from, to) = (r.at(0, 1), r.at(0, 4));
    r.drag(from, to, NONE);
    r.key(Key::F6, NONE);
    assert_eq!(r.spans(0), vec![(1, 2), (2, 3), (3, 4), (4, 5)]);
}

#[test]
fn function_keys_edit_frames_at_the_playhead() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 4), (5, 2)]);
    let p = r.at(0, 3);
    r.click(p, NONE);
    r.key(Key::F5, NONE);
    assert_eq!(r.spans(0), vec![(1, 6), (6, 8)], "F5 con clic simple: un solo frame");
    r.key(Key::F5, Modifiers::SHIFT);
    assert_eq!(r.spans(0), vec![(1, 5), (5, 7)]);
    r.key(Key::F6, NONE);
    assert_eq!(r.spans(0), vec![(1, 3), (3, 5), (5, 7)]);
    r.a.set_frame(9);
    r.key(Key::F7, NONE);
    assert_eq!(r.spans(0), vec![(1, 3), (3, 5), (5, 7), (9, i32::MAX)]);
    // Escribiendo en un campo de texto las teclas no editan frames.
    let depth = r.undo_depth();
    let input = egui::RawInput {
        events: vec![Event::Key { key: Key::F5, physical_key: None, pressed: true, repeat: false, modifiers: NONE }],
        ..Default::default()
    };
    let a = &mut r.a;
    let _ = r.ctx.run(input, |ctx| a.run_keymap(ctx, true));
    assert_eq!(r.undo_depth(), depth);
}

#[test]
fn both_edges_resize_and_ctrl_ripples() {
    let mut r = Rig::new(1);
    r.cels(0, &[(4, 3), (7, 2)]);
    let depth = r.undo_depth();
    // Borde derecho del segundo tramo.
    let edge = pos2(r.x(9) - 2.0, r.at(0, 8).y);
    r.drag(edge, edge + vec2(3.0 * 24.0, 0.0), NONE);
    assert_eq!(r.spans(0), vec![(4, 7), (7, 12)]);
    assert_eq!(r.undo_depth(), depth + 1);
    // Borde izquierdo del primero: ocupa el hueco anterior.
    let edge = pos2(r.x(4) + 3.0, r.at(0, 4).y);
    r.drag(edge, edge - vec2(2.0 * 24.0, 0.0), NONE);
    assert_eq!(r.spans(0), vec![(2, 7), (7, 12)]);
    // Con Ctrl el borde derecho empuja lo posterior.
    let edge = pos2(r.x(7) - 2.0, r.at(0, 6).y);
    r.drag(edge, edge + vec2(2.0 * 24.0, 0.0), CTRL);
    assert_eq!(r.spans(0), vec![(2, 9), (9, 14)]);
    // Pulsar un borde sin arrastrar no edita.
    let depth = r.undo_depth();
    let edge = pos2(r.x(9) - 2.0, r.at(0, 8).y);
    r.click(edge, NONE);
    assert_eq!(r.undo_depth(), depth);
    assert_eq!(r.selection(0), vec![(2, 9)]);
}

#[test]
fn dragging_against_the_left_edge_scrolls_into_negative_frames() {
    let mut r = Rig::new(1);
    r.cels(0, &[(5, 2)]);
    let from = r.at(0, 5);
    let to = pos2(r.a.ui.timeline.track_w + 2.0, from.y);
    r.hold_drag(from, to, NONE);
    for _ in 0..60 {
        r.frame(NONE, vec![]);
    }
    assert!(r.a.ui.timeline.scroll_x < frame_to_x(-20, 24.0));
    r.button(to, false, NONE);
    r.frame(NONE, vec![]);
    let spans = r.spans(0);
    assert_eq!(spans.len(), 1);
    assert!(spans[0].0 < -20 && spans[0].0 >= MIN_START_FRAME && spans[0].1 - spans[0].0 == 2, "{spans:?}");
}

#[test]
fn clipboard_keys_over_the_timeline_act_on_frames() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 2)]);
    let p = r.at(0, 1);
    r.click(p, NONE);
    r.frame(NONE, vec![Event::Copy]);
    assert!(r.a.doc.has_frame_clipboard());
    let p = r.at(0, 8);
    r.click(p, NONE);
    r.frame(NONE, vec![Event::Paste("x".into())]);
    assert_eq!(r.spans(0), vec![(1, 3), (8, 10)]);
    r.frame(NONE, vec![Event::Cut]);
    assert_eq!(r.spans(0), vec![(1, 3)]);
}

#[test]
fn right_click_below_the_tracks_forgets_the_previous_context() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 3)]);
    let secondary = |r: &mut Rig, p: Pos2| {
        r.frame(NONE, vec![Event::PointerMoved(p)]);
        for pressed in [true, false] {
            r.frame(NONE, vec![Event::PointerButton { pos: p, button: PointerButton::Secondary, pressed, modifiers: NONE }]);
        }
        r.frame(NONE, vec![]);
    };
    let p = r.at(0, 2);
    secondary(&mut r, p);
    assert!(r.a.ui.timeline.ctx.is_some());
    r.key(Key::Escape, NONE);
    // Lejos del menú que se abrió: se cierra con un clic y se pulsa bajo la última pista.
    let p = r.at(2, 20);
    r.click(p, NONE);
    secondary(&mut r, p);
    assert_eq!(r.a.ui.timeline.ctx, None);
}

#[test]
fn selection_does_not_survive_changes_made_outside_the_grid() {
    let mut r = Rig::new(2);
    r.cels(0, &[(1, 3), (6, 2)]);
    // Selección simple: se descarta al mover el cabezal o cambiar de capa.
    let p = r.at(0, 2);
    r.click(p, NONE);
    r.a.set_frame(7);
    r.frame(NONE, vec![]);
    assert!(r.a.ui.timeline.sel.is_empty());
    r.click(p, NONE);
    r.a.doc.active = r.a.doc.anim_tracks()[1];
    r.frame(NONE, vec![]);
    assert!(r.a.ui.timeline.sel.is_empty());
    // Un rango aguanta el cabezal, pero no el cambio de capa.
    r.a.doc.active = r.a.doc.anim_tracks()[0];
    let (from, to) = (r.at(0, 10), r.at(0, 1));
    r.drag(from, to, NONE);
    r.a.set_frame(20);
    r.frame(NONE, vec![]);
    assert!(!r.a.ui.timeline.sel.is_empty() && r.a.ui.timeline.sel_range);
    r.a.doc.active = r.a.doc.anim_tracks()[1];
    r.a.frame_command(FrameCmd::Clear);
    assert_eq!(r.spans(0), vec![(1, 4), (6, 8)]);
    assert!(r.a.ui.timeline.sel.is_empty());
    // Con la línea de tiempo oculta tampoco queda nada que capture órdenes.
    r.a.doc.active = r.a.doc.anim_tracks()[0];
    r.frame(NONE, vec![]);
    let (from, to) = (r.at(0, 10), r.at(0, 1));
    r.drag(from, to, NONE);
    assert!(!r.a.ui.timeline.sel.is_empty());
    for _ in 0..3 {
        let a = &mut r.a;
        let _ = r.ctx.run(egui::RawInput::default(), |ctx| a.handle_shortcuts(ctx));
    }
    assert!(r.a.ui.timeline.sel.is_empty());
}

#[test]
fn shift_extending_from_an_open_span_stays_finite() {
    let mut r = Rig::new(2);
    r.cels(1, &[(2, 2)]);
    // F7 sin nada después deja el tramo abierto.
    r.key(Key::F7, NONE);
    let end = r.a.doc.open_shown_end(1);
    assert_eq!(r.spans(0), vec![(1, i32::MAX)]);
    let p = r.at(0, 2);
    r.click(p, NONE);
    let p = r.at(1, 3);
    r.click(p, Modifiers::SHIFT);
    assert_eq!((r.selection(0), r.selection(1)), (vec![(1, end)], vec![(1, end)]));
    // Y al revés, pulsando el tramo abierto.
    r.key(Key::Escape, NONE);
    let p = r.at(1, 2);
    r.click(p, NONE);
    let p = r.at(0, 3);
    r.click(p, Modifiers::SHIFT);
    assert_eq!((r.selection(0), r.selection(1)), (vec![(1, end)], vec![(1, end)]));
    // Recuadro arrastrado con Mayús desde un ancla abierta.
    r.key(Key::Escape, NONE);
    let p = r.at(0, 2);
    r.click(p, NONE);
    let (from, to) = (r.at(1, 8), r.at(1, 9));
    r.frame(Modifiers::SHIFT, vec![Event::PointerMoved(from)]);
    r.button(from, true, Modifiers::SHIFT);
    r.frame(Modifiers::SHIFT, vec![Event::PointerMoved(to)]);
    r.button(to, false, Modifiers::SHIFT);
    r.frame(NONE, vec![]);
    assert_eq!(r.selection(1), vec![(1, end)]);
}

#[test]
fn ctrl_v_over_the_timeline_yields_to_a_newer_system_clipboard() {
    use crate::clipboard::ClipMark;
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 2)]);
    let p = r.at(0, 1);
    r.click(p, NONE);
    r.a.ui.timeline.probe = || Some(ClipMark::Seq(1));
    r.frame(NONE, vec![Event::Copy]);
    let paste = |r: &mut Rig| {
        r.a.ui.timeline.hover_pass = Some(r.ctx.cumulative_pass_nr());
        let ctx = r.ctx.clone();
        r.a.timeline_clipboard(&ctx, false, false, true)
    };
    assert!(paste(&mut r));
    r.a.ui.timeline.probe = || Some(ClipMark::Seq(2));
    assert!(!paste(&mut r), "el portapapeles del sistema es más reciente");
    r.a.ui.timeline.probe = || Some(ClipMark::Seq(1));
    r.a.doc.add_layer(false);
    assert!(!paste(&mut r), "la capa activa no es de animación");
}
