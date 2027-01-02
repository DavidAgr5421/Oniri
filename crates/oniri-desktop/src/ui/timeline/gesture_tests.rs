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
        pos2(self.x(f) + self.a.ui.timeline.cell_w * 0.5, 70.0 + select::ROW_H * row as f32 + select::CEL_H * 0.5)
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
    r.click(pos2(10.0, 10.0), NONE);
    let p = r.at(2, 20);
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
    assert!(paste(&mut r), "pegar sobre capa no animada debe crear la pista de destino");
    assert_eq!(r.a.doc.anim_tracks().len(), 2);
}

#[test]
fn onion_brackets_follow_the_playhead_snap_to_drawings_and_persist() {
    use crate::document::AnimPrefs;
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 2), (4, 2), (7, 2), (10, 2), (13, 2), (16, 2)]);
    let path = std::env::temp_dir().join(format!("oniri-onion-brackets-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    r.a.load_anim_prefs(path.clone());
    r.a.set_frame(7);
    r.frame(NONE, vec![]);
    let counts = |r: &Rig| (r.a.doc.onion.prev_count, r.a.doc.onion.next_count);
    assert_eq!(counts(&r), (1, 1));
    let depth = r.undo_depth();
    let y = 48.0; // franja superior de la regla; los tiradores del rango usan la inferior

    // Siguiente: el corchete está junto al inicio del primer dibujo posterior (10); arrastrarlo
    // hasta el frame 14 abarca los dibujos que empiezan en 10 y 13.
    r.drag(pos2(r.x(11) + 4.0, y), pos2(r.x(14) + 4.0, y), NONE);
    assert_eq!(counts(&r), (1, 2));
    // Anterior: de 4 a 1.
    r.drag(pos2(r.x(4) - 4.0, y), pos2(r.x(1) - 4.0, y), NONE);
    assert_eq!(counts(&r), (2, 2));
    // Ctrl mueve los dos lados con el mismo valor.
    r.drag(pos2(r.x(14) + 4.0, y), pos2(r.x(17) + 4.0, y), CTRL);
    assert_eq!(counts(&r), (3, 3));
    // Hasta el cabezal: cero dibujos de ese lado; más allá del cabezal no pasa.
    r.drag(pos2(r.x(1) - 4.0, y), pos2(r.x(12) - 4.0, y), NONE);
    assert_eq!(counts(&r), (0, 3));
    // Nunca pasa de 5 ni de los dibujos que hay.
    r.drag(pos2(r.x(17) + 4.0, y), pos2(r.x(200) + 4.0, y), NONE);
    assert_eq!(counts(&r).1, 3);
    // Se guardó al soltar.
    assert_eq!(AnimPrefs::load_from(&path).onion.next_count, 3);
    assert_eq!(AnimPrefs::load_from(&path).onion.prev_count, 0);

    // No toca el rango de reproducción ni el historial; el resto de la regla sigue moviendo el cabezal.
    assert_eq!((r.a.frame_range(), r.undo_depth()), (FrameRange::new(1, 24), depth));
    r.drag(pos2(r.x(20) + 4.0, y), pos2(r.x(2) + 4.0, y), NONE);
    assert_eq!((r.a.doc.frame, counts(&r)), (2, (0, 3)));
    // Con el papel cebolla apagado no hay corchetes que arrastrar: la regla mueve el cabezal.
    r.a.doc.onion.enabled = false;
    let (from, to) = (pos2(r.x(3) + 4.0, y), pos2(r.x(6) + 4.0, y));
    r.drag(from, to, NONE);
    assert_eq!(r.a.doc.frame, 6);
    std::fs::remove_file(&path).ok();
}

#[test]
fn pressing_a_bracket_keeps_a_count_above_the_available_drawings() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 2), (4, 2), (7, 2), (10, 2), (13, 2), (16, 2)]);
    let path = std::env::temp_dir().join(format!("oniri-onion-press-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    r.a.load_anim_prefs(path.clone());
    r.a.set_frame(7);
    r.a.doc.onion.next_count = 5; // solo hay 3 dibujos posteriores (10, 13 y 16)
    r.frame(NONE, vec![]);
    let y = 48.0;
    let edge = pos2(r.x(17) + 4.0, y);
    // Pulsar y soltar sin mover no toca la cuenta ni guarda nada.
    r.click(edge, NONE);
    assert_eq!(r.a.doc.onion.next_count, 5);
    assert!(!path.exists());
    // Un arrastre que no cambia de dibujo tampoco.
    r.drag(edge, edge + vec2(3.0, 0.0), NONE);
    assert_eq!(r.a.doc.onion.next_count, 5);
    // Moverlo a otro inicio sí cambia la cuenta.
    r.drag(edge, pos2(r.x(14) + 4.0, y), NONE);
    assert_eq!(r.a.doc.onion.next_count, 2);
    // Apagar el papel cebolla a mitad del arrastre lo cancela.
    r.hold_drag(pos2(r.x(14) + 4.0, y), pos2(r.x(11) + 4.0, y), NONE);
    r.a.doc.onion.enabled = false;
    r.frame(NONE, vec![]);
    assert!(r.a.ui.timeline.onion_drag.is_none());
    std::fs::remove_file(&path).ok();
}

/// Centro de la celda (fila, frame) en la fila de claves, bajo los cels.
fn lane(r: &Rig, row: usize, f: i32) -> Pos2 {
    pos2(r.x(f) + r.a.ui.timeline.cell_w * 0.5, 70.0 + select::ROW_H * row as f32 + select::CEL_H + select::KEY_H * 0.5)
}

fn keys_of(r: &Rig, row: usize) -> Vec<i32> {
    r.a.doc.layers[r.a.doc.anim_tracks()[row]].motion.keys().copied().collect()
}

fn put_keys(r: &mut Rig, row: usize, frames: &[i32]) {
    let i = r.a.doc.anim_tracks()[row];
    for &f in frames {
        let id = r.a.doc.layers[i].id;
        r.a.doc.motion_add_key(id, f).unwrap();
    }
    r.frame(NONE, vec![]);
}

fn selected_keys(r: &Rig) -> Vec<i32> {
    r.a.ui.timeline.ksel.iter().map(|(_, f)| f).collect()
}

#[test]
fn clicking_the_key_lane_selects_keys_and_moves_the_playhead() {
    let mut r = Rig::new(2);
    r.cels(0, &[(1, 3)]);
    put_keys(&mut r, 0, &[3, 6, 9]);
    let base = r.undo_depth();
    r.click(lane(&r, 0, 6), NONE);
    assert_eq!((selected_keys(&r), r.a.doc.frame), (vec![6], 6));
    assert!(r.a.ui.timeline.sel.is_empty(), "no selecciona frames de cel");
    // Mayús extiende por la pista; Ctrl añade y quita.
    r.click(lane(&r, 0, 9), Modifiers::SHIFT);
    assert_eq!(selected_keys(&r), vec![6, 9]);
    r.click(lane(&r, 0, 3), CTRL);
    assert_eq!(selected_keys(&r), vec![3, 6, 9]);
    r.click(lane(&r, 0, 6), CTRL);
    assert_eq!(selected_keys(&r), vec![3, 9]);
    // Un clic simple sobre una de varias la deja sola; un hueco las suelta y mueve el cabezal.
    r.click(lane(&r, 0, 9), NONE);
    assert_eq!(selected_keys(&r), vec![9]);
    r.click(lane(&r, 0, 12), NONE);
    assert_eq!((selected_keys(&r), r.a.doc.frame), (vec![], 12));
    // Pulsar la franja de cels suelta las claves y sí selecciona el cel.
    r.click(lane(&r, 0, 6), NONE);
    r.click(r.at(0, 2), NONE);
    assert!(selected_keys(&r).is_empty());
    assert_eq!(r.selection(0), vec![(1, 4)]);
    // Esc deselecciona.
    r.click(lane(&r, 0, 6), NONE);
    r.key(Key::Escape, NONE);
    assert!(selected_keys(&r).is_empty());
    assert_eq!(r.undo_depth(), base, "seleccionar no deja historial");
}

#[test]
fn dragging_keys_retimes_copies_with_alt_cancels_with_escape_in_one_step() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 3)]);
    put_keys(&mut r, 0, &[3, 6]);
    let base = r.undo_depth();
    // Arrastrar una clave sin seleccionarla antes también la mueve.
    r.drag(lane(&r, 0, 3), lane(&r, 0, 8), NONE);
    assert_eq!(keys_of(&r, 0), vec![6, 8]);
    assert_eq!((selected_keys(&r), r.undo_depth()), (vec![8], base + 1));
    assert!(r.a.doc.undo());
    assert_eq!(keys_of(&r, 0), vec![3, 6]);
    // Con varias seleccionadas viajan juntas; Alt al soltar copia.
    r.click(lane(&r, 0, 3), NONE);
    r.click(lane(&r, 0, 6), CTRL);
    r.drag(lane(&r, 0, 6), lane(&r, 0, 16), Modifiers::ALT);
    assert_eq!(keys_of(&r, 0), vec![3, 6, 13, 16]);
    assert_eq!(selected_keys(&r), vec![13, 16]);
    assert!(r.a.doc.undo());
    assert_eq!(keys_of(&r, 0), vec![3, 6]);
    // Esc cancela sin historial.
    let depth = r.undo_depth();
    r.hold_drag(lane(&r, 0, 6), lane(&r, 0, 11), NONE);
    assert!(r.a.ui.timeline.kgesture.dragging());
    r.key(Key::Escape, NONE);
    assert!(!r.a.ui.timeline.kgesture.dragging());
    r.frame(NONE, vec![Event::PointerMoved(lane(&r, 0, 12))]);
    r.button(lane(&r, 0, 12), false, NONE);
    r.frame(NONE, vec![]);
    assert_eq!((keys_of(&r, 0), r.undo_depth()), (vec![3, 6], depth));
    // Soltar donde estaba no deja rastro; el arrastre no pasa de los límites de la línea de tiempo.
    r.drag(lane(&r, 0, 3), lane(&r, 0, 3) + vec2(2.0, 0.0), NONE);
    assert_eq!(r.undo_depth(), depth);
    r.a.ui.timeline.select_key_only(r.a.doc.layers[r.a.doc.anim_tracks()[0]].id, 3);
    assert_eq!(r.a.doc.motion_clamp_delta(&r.a.ui.timeline.ksel, i32::MIN), MIN_START_FRAME - 3);
}

#[test]
fn dragging_from_an_empty_lane_scrubs_and_delete_and_f8_edit_keys() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 3)]);
    let base = r.undo_depth();
    r.drag(lane(&r, 0, 2), lane(&r, 0, 7), NONE);
    assert_eq!((r.a.doc.frame, r.undo_depth()), (7, base));
    // F8: clave en el cabezal de la pista activa, con lo que ya se ve.
    r.key(Key::F8, NONE);
    assert_eq!(keys_of(&r, 0), vec![7]);
    assert_eq!(selected_keys(&r), vec![7]);
    assert_eq!(r.undo_depth(), base + 1);
    r.key(Key::F8, NONE);
    assert_eq!((keys_of(&r, 0), r.undo_depth()), (vec![7], base + 1), "ya había una");
    // Supr con el puntero sobre la línea de tiempo borra las seleccionadas.
    r.frame(NONE, vec![Event::PointerMoved(lane(&r, 0, 7))]);
    r.key(Key::Delete, NONE);
    assert!(keys_of(&r, 0).is_empty());
    assert!(r.a.ui.timeline.ksel.is_empty());
    assert!(r.a.doc.undo());
    assert_eq!(keys_of(&r, 0), vec![7]);
}

#[test]
fn right_clicking_a_key_opens_its_menu_state_and_double_click_opens_the_inspector() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 3)]);
    put_keys(&mut r, 0, &[4]);
    let base = r.undo_depth();
    let p = lane(&r, 0, 4);
    r.frame(NONE, vec![Event::PointerMoved(p)]);
    r.frame(NONE, vec![Event::PointerButton { pos: p, button: PointerButton::Secondary, pressed: true, modifiers: NONE }]);
    r.frame(NONE, vec![Event::PointerButton { pos: p, button: PointerButton::Secondary, pressed: false, modifiers: NONE }]);
    let id = r.a.doc.layers[r.a.doc.anim_tracks()[0]].id;
    assert_eq!(r.a.ui.timeline.key_ctx, Some((id, 4)));
    assert_eq!(selected_keys(&r), vec![4]);
    // Cambiar la curva de las seleccionadas es un paso de historial.
    let sel = r.a.ui.timeline.ksel.clone();
    r.a.doc.motion_set_ease(&sel, crate::document::Ease::Hold).unwrap();
    assert_eq!(r.undo_depth(), base + 1);
    // Un clic derecho en los cels deja el menú de cels.
    let q = r.at(0, 2);
    r.frame(NONE, vec![Event::PointerMoved(q)]);
    r.frame(NONE, vec![Event::PointerButton { pos: q, button: PointerButton::Secondary, pressed: true, modifiers: NONE }]);
    r.frame(NONE, vec![Event::PointerButton { pos: q, button: PointerButton::Secondary, pressed: false, modifiers: NONE }]);
    assert!(r.a.ui.timeline.key_ctx.is_none());
    // Doble clic sobre una clave abre el inspector (el primer clic fuera cierra el menú abierto).
    r.click(pos2(10.0, 10.0), NONE);
    assert!(!r.a.ui.timeline.kinspect);
    r.click(p, NONE);
    r.click(p, NONE);
    assert!(r.a.ui.timeline.kinspect);
    r.frame(NONE, vec![]);
    // Las ediciones del inspector son un paso de historial al soltar.
    r.a.doc.motion_edit_key(id, 4, |k| k.opacity = 0.3);
    r.a.doc.motion_edit_key(id, 4, |k| k.opacity = 0.2);
    r.frame(NONE, vec![]);
    assert!(!r.a.doc.motion_gesture_active());
    assert_eq!(r.a.doc.layers[r.a.doc.anim_tracks()[0]].motion[&4].opacity, 0.2);
    assert_eq!(r.undo_depth(), base + 2);
}

#[test]
fn delete_key_clears_raster_and_vector_cels() {
    use crate::brush::BrushPreset;
    use crate::document::vector::{VectorPoint, VectorStroke};
    use crate::document::StrokeIntent;
    use crate::tiles::Canvas;

    let stroke = |y: f32| VectorStroke {
        id: 0,
        points: vec![VectorPoint::corner([10.0, y], 6.0), VectorPoint::corner([90.0, y], 6.0)],
        closed: false,
        color: [0, 0, 0, 255],
        preset: BrushPreset::GPen,
        base_size: 6.0,
        params: None,
        fill: None,
        bone_weights: Vec::new(),
    };

    // 1. Cel raster activo: Supr borra todo.
    let mut r = Rig::new(1);
    r.a.doc.set_frame(1);
    r.a.doc.begin_stroke().unwrap();
    r.a.doc.stroke_canvas().unwrap().for_each_chunk_mut([0, 0, 16, 16], true, &mut |b, st, ox, oy, a| {
        for yy in a[1]..a[3] {
            for xx in a[0]..a[2] {
                let i = (((yy - oy) as usize * st) + (xx - ox) as usize) * 4;
                b[i..i + 4].copy_from_slice(&[20, 40, 60, 255]);
            }
        }
    });
    r.a.doc.after_stamp([0, 0, 16, 16]);
    r.a.doc.end_stroke();
    assert!(r.a.doc.layers[r.a.doc.active].surface(1).unwrap().allocated_tiles() > 0);
    r.key(Key::Delete, NONE);
    assert_eq!(r.a.doc.layers[r.a.doc.active].surface(1).unwrap().allocated_tiles(), 0);

    // 2. Capa vectorial en VectorEdit: con un trazo seleccionado borra solo ese trazo.
    r.a.doc.add_vector_layer("Vec", true);
    r.a.doc.set_frame(1);
    let (cel, before, pending) = r.a.doc.begin_vector_edit(StrokeIntent::Paint).unwrap();
    let mut after = before.clone();
    after.push_stroke(stroke(20.0));
    after.push_stroke(stroke(60.0));
    r.a.doc.commit_vector_edit(cel, before, after, pending);
    r.a.tool_mode = ToolMode::VectorEdit;
    r.a.ui.vector.selected_stroke = Some(0);
    r.key(Key::Delete, NONE);
    assert_eq!(r.a.doc.active_vector_drawing().unwrap().strokes.len(), 1);
    assert_eq!(r.a.ui.vector.selected_stroke, None);

    // 3. Sin trazo seleccionado en VectorEdit: Supr borra todo el cel vectorial.
    r.key(Key::Delete, NONE);
    assert!(r.a.doc.active_vector_drawing().unwrap().strokes.is_empty());
    assert_eq!(r.a.doc.layers[r.a.doc.active].surface(1).unwrap().allocated_tiles(), 0);

    // 4. Deshacer restaura el trazo; Retroceso vuelve a borrar el cel.
    assert!(r.a.doc.undo());
    assert_eq!(r.a.doc.active_vector_drawing().unwrap().strokes.len(), 1);
    r.key(Key::Backspace, NONE);
    assert!(r.a.doc.active_vector_drawing().unwrap().strokes.is_empty());
}

#[test]
fn cel_group_and_drawing_clipboards_are_independent_across_tabs() {
    use crate::document::ResampleMode;
    use crate::tiles::Canvas;
    let mut r = Rig::new(2);
    r.cels(0, &[(1, 3)]);
    r.cels(1, &[(2, 2)]);
    // Pintar un píxel rojo en la pista 0, frame 1.
    let top = r.a.doc.anim_tracks()[0];
    r.a.doc.active = top;
    r.a.set_frame(1);
    r.a.doc.begin_stroke().unwrap();
    r.a.doc.stroke_canvas().unwrap().for_each_chunk_mut([10, 10, 14, 14], true, &mut |b, st, ox, oy, a| {
        for yy in a[1]..a[3] {
            for xx in a[0]..a[2] {
                let i = ((yy - oy) as usize * st + (xx - ox) as usize) * 4;
                b[i..i + 4].copy_from_slice(&[220, 20, 40, 255]);
            }
        }
    });
    r.a.doc.end_stroke();

    // 1. Copiar el DIBUJO del cel actual.
    r.a.doc.copy_selection().unwrap();
    r.a.ui.shared_clip.drawing = r.a.doc.clipboard_image().cloned();
    r.a.ui.shared_clip.drawing_mark = crate::clipboard::quick_mark();

    // 2. Copiar un GRUPO DE CELS (2 pistas) con la acción global Ctrl+Alt+C.
    let mut s = FrameSel::single(r.a.doc.layers[r.a.doc.anim_tracks()[0]].id, 1, 4);
    s.add(r.a.doc.layers[r.a.doc.anim_tracks()[1]].id, 2, 4);
    r.a.ui.timeline.sel = s;
    r.a.ui.timeline.sel_range = true;
    r.a.run_key_action(crate::shortcuts::Action::CopyFrames);
    assert!(r.a.ui.shared_clip.frames.is_some());
    assert!(r.a.ui.shared_clip.drawing.is_some(), "copiar grupo de cels no debe borrar el dibujo copiado");

    // 3. Abrir una segunda pestaña con un solo track y tamaño distinto.
    let tab2 = Document::new(96, 96);
    r.a.open_document_in_tab(tab2, 24, FrameRange::new(1, 24), None, Some("Tab2".into()));
    r.a.set_frame(5);
    assert_eq!(r.a.doc.anim_tracks().len(), 1);

    // 4. Pegar el grupo de cels en Tab 2: debe crear la pista faltante y conservar los tramos.
    r.a.run_key_action(crate::shortcuts::Action::PasteFrames);
    assert_eq!(r.a.doc.anim_tracks().len(), 2);
    let t0 = r.a.doc.anim_tracks()[0];
    let t1 = r.a.doc.anim_tracks()[1];
    assert_eq!(r.a.doc.layers[t0].spans_in(1, 24).iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(5, 8)]);
    assert_eq!(r.a.doc.layers[t1].spans_in(1, 24).iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(6, 8)]);

    // 5. El dibujo copiado antes sigue intacto y se puede pegar en otro cel.
    r.a.doc.active = t0;
    r.a.set_frame(12);
    let shared_draw = r.a.ui.shared_clip.drawing.clone().unwrap();
    r.a.doc.set_clipboard_image(shared_draw.rgba, shared_draw.w, shared_draw.h);
    r.a.doc.paste_into_new_cel().unwrap();
    r.a.doc.commit_transform(crate::document::XForm::default(), ResampleMode::Nearest);
    assert_eq!(r.a.doc.layers[t0].surface_cow(12).unwrap().pixel(48, 48), [220, 20, 40, 255]);
}

#[test]
fn cross_window_cel_group_paste_via_disk_clipboard() {
    let path = std::env::temp_dir().join(format!("oniri_cross_win_{}.bin", std::process::id()));
    let _ = std::fs::remove_file(&path);

    let mut r1 = Rig::new(2);
    r1.a.init_shared_clipboard(path.clone());
    r1.cels(0, &[(1, 2)]);
    r1.cels(1, &[(3, 2)]);
    let c0 = r1.a.doc.layers[r1.a.doc.anim_tracks()[0]].cel_at(1).unwrap();
    r1.a.doc.anim_rename_cel(c0, "Walk_1".into());
    let mut s = FrameSel::single(r1.a.doc.layers[r1.a.doc.anim_tracks()[0]].id, 1, 3);
    s.add(r1.a.doc.layers[r1.a.doc.anim_tracks()[1]].id, 3, 5);
    r1.a.ui.timeline.sel = s;
    r1.a.ui.timeline.sel_range = true;
    r1.a.run_key_action(crate::shortcuts::Action::CopyFrames);

    // Segunda instancia independiente apuntando al mismo archivo en disco.
    let mut r2 = Rig::new(1);
    r2.a.init_shared_clipboard(path.clone());
    r2.a.set_frame(7);
    r2.a.run_key_action(crate::shortcuts::Action::PasteFrames);
    let _ = std::fs::remove_file(&path);

    assert_eq!(r2.a.doc.anim_tracks().len(), 2);
    let t0 = r2.a.doc.anim_tracks()[0];
    let t1 = r2.a.doc.anim_tracks()[1];
    let pasted_id = r2.a.doc.layers[t0].cel_at(7).unwrap();
    assert_eq!(r2.a.doc.layers[t0].cel(pasted_id).unwrap().name, "Walk_1");
    assert_eq!(r2.a.doc.layers[t1].spans_in(1, 24).iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(9, 11)]);
}

#[test]
fn ctrl_alt_v_does_not_trigger_canvas_drawing_paste() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 2)]);
    r.a.doc.set_clipboard_image(vec![255u8; 4 * 4 * 4], 4, 4);
    let ctrl_alt = Modifiers { alt: true, ctrl: true, shift: false, mac_cmd: false, command: true };
    let p = r.at(0, 1);
    r.click(p, NONE);
    r.key(Key::C, ctrl_alt);
    assert!(r.a.ui.shared_clip.frames.is_some());
    assert!(!r.a.doc.is_transforming());

    r.a.set_frame(6);
    r.key(Key::V, ctrl_alt);
    assert!(!r.a.doc.is_transforming(), "Ctrl+Alt+V no debe pegar imagen en el lienzo");
    assert_eq!(r.spans(0), vec![(1, 3), (6, 8)]);
}

#[test]
fn ctrl_v_pastes_cel_group_into_other_file_with_no_animated_tracks() {
    let mut r = Rig::new(2);
    r.cels(0, &[(1, 3)]);
    r.cels(1, &[(2, 2)]);
    let mut s = FrameSel::single(r.a.doc.layers[r.a.doc.anim_tracks()[0]].id, 1, 4);
    s.add(r.a.doc.layers[r.a.doc.anim_tracks()[1]].id, 2, 4);
    r.a.ui.timeline.sel = s;
    r.a.ui.timeline.sel_range = true;
    r.a.run_key_action(crate::shortcuts::Action::CopyFrames);

    // Segundo archivo sin ninguna pista animada (solo Papel + capa raster estática).
    let mut tab2 = Document::new(128, 128);
    tab2.layers[1].animated = false;
    r.a.open_document_in_tab(tab2, 24, FrameRange::new(1, 24), None, Some("SinPistas".into()));
    assert!(r.a.doc.anim_tracks().is_empty());
    r.a.set_frame(4);
    r.a.ui.timeline.hover_pass = Some(r.ctx.cumulative_pass_nr());
    let ctx = r.ctx.clone();
    assert!(r.a.timeline_clipboard(&ctx, false, false, true));
    assert_eq!(r.a.doc.anim_tracks().len(), 2);
    let t0 = r.a.doc.anim_tracks()[0];
    let t1 = r.a.doc.anim_tracks()[1];
    assert_eq!(r.a.doc.layers[t0].spans_in(1, 24).iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(4, 7)]);
    assert_eq!(r.a.doc.layers[t1].spans_in(1, 24).iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(5, 7)]);

    // Tercer archivo sin pistas animadas y sin imagen copiada: `edit_paste` (Ctrl+V) recurre al grupo de cels.
    let mut tab3 = Document::new(128, 128);
    tab3.layers[1].animated = false;
    r.a.open_document_in_tab(tab3, 24, FrameRange::new(1, 24), None, Some("Fallback".into()));
    assert!(r.a.doc.anim_tracks().is_empty());
    r.a.ui.shared_clip.drawing = None;
    r.a.ui.shared_clip.drawing_mark = crate::clipboard::quick_mark();
    r.a.set_frame(2);
    r.a.edit_paste();
    assert_eq!(r.a.doc.anim_tracks().len(), 2);
    assert!(!r.a.doc.is_transforming());
}

#[test]
fn win_frame_clip_hook_pastes_across_files_without_double_fire() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 2)]);
    let p = r.at(0, 1);
    r.click(p, NONE);
    r.a.run_key_action(crate::shortcuts::Action::CopyFrames);

    let tab2 = Document::new(128, 128);
    r.a.open_document_in_tab(tab2, 24, FrameRange::new(1, 24), None, Some("Tab2".into()));
    r.a.doc.set_clipboard_image(vec![255u8; 4 * 4 * 4], 4, 4);
    r.a.set_frame(6);

    let ctrl_alt = Modifiers { alt: true, ctrl: true, shift: false, mac_cmd: false, command: true };
    crate::clipboard::request_frame_clip(crate::clipboard::FrameClipKey::Paste);
    r.key(Key::V, ctrl_alt);

    assert!(!r.a.doc.is_transforming(), "Ctrl+Alt+V no debe pegar imagen en el lienzo");
    assert_eq!(r.a.doc.anim_tracks().len(), 1, "no debe pegar dos veces ni crear pistas duplicadas");
    let t0 = r.a.doc.anim_tracks()[0];
    assert_eq!(r.a.doc.layers[t0].spans_in(1, 24).iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(6, 8)]);
}

#[test]
fn timeline_context_menu_is_wide_two_column_not_narrow_tower() {
    let mut r = Rig::new(1);
    r.cels(0, &[(1, 3)]);
    let idx = r.a.doc.anim_tracks()[0];
    let mut main_rect = egui::Rect::NOTHING;
    let mut empty_rect = egui::Rect::NOTHING;
    let mut tl = std::mem::take(&mut r.a.ui.timeline);
    let _ = r.ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 800.0))),
            ..Default::default()
        },
        |ctx| {
            let a1 = egui::Area::new(egui::Id::new("test_tl_menu")).fixed_pos(pos2(20.0, 20.0)).show(ctx, |ui| {
                r.a.timeline_menu(ui, &mut tl, idx, 1);
            });
            main_rect = a1.response.rect;
            let a2 = egui::Area::new(egui::Id::new("test_empty_tl_menu")).fixed_pos(pos2(20.0, 420.0)).show(ctx, |ui| {
                r.a.empty_timeline_menu(ui, &mut tl, 1);
            });
            empty_rect = a2.response.rect;
        },
    );
    r.a.ui.timeline = tl;
    assert!(
        main_rect.width() >= 500.0 && main_rect.width() <= 640.0 && main_rect.width() > main_rect.height(),
        "expected wide bounded two-column timeline menu, got {main_rect:?}"
    );
    assert!(empty_rect.width() >= 280.0, "expected wide empty timeline menu, got {empty_rect:?}");
}
