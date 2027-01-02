use super::*;
use crate::document::tests::paint as dab;
use crate::document::{CelLength, FrameRange, Ranges};

/// Hoja como lista `(inicio, fin, nombre del cel)`.
fn sheet(d: &Document, idx: usize) -> Vec<(i32, i32, String)> {
    let l = &d.layers[idx];
    l.spans_in(MIN_START_FRAME, MAX_FRAME).iter().map(|s| (s.start, s.end, l.cels[&s.cel].name.clone())).collect()
}

fn want(v: &[(i32, i32, &str)]) -> Vec<(i32, i32, String)> {
    v.iter().map(|(a, b, n)| (*a, *b, n.to_string())).collect()
}

/// Tinta que identifica a cada cel.
fn ink(n: u8) -> [u8; 4] {
    [n, 100, 50, 255]
}

/// Pone en la pista `idx` los tramos `(inicio, fin, número de cel)`; el mismo número comparte cel.
fn fill(d: &mut Document, idx: usize, spans: &[(i32, i32, u8)]) {
    let (w, h) = (d.width, d.height);
    let mut ids = HashMap::new();
    for &(a, b, n) in spans {
        let l = &mut d.layers[idx];
        let id = *ids.entry(n).or_insert_with(|| {
            let id = l.next_cel;
            l.next_cel += 1;
            let mut s = TiledSurface::new(w, h);
            s.tile_mut_or_create(0)[..4].copy_from_slice(&ink(n));
            l.cels.insert(id, Cel::new(n.to_string(), s));
            id
        });
        paint(&mut l.exposure, a, b, Some(id));
        l.normalize_exposure();
    }
    d.ensure_resident();
}

/// Documento con `n` pistas; la 0 de la lista es la de arriba.
fn doc(n: usize) -> (Document, Vec<usize>) {
    let mut d = Document::new(64, 64);
    for _ in 1..n {
        d.add_layer(true);
    }
    d.undo.clear();
    let tracks = d.anim_tracks();
    assert_eq!(tracks.len(), n);
    d.active = tracks[0];
    (d, tracks)
}

fn sel(d: &Document, idx: usize, a: i32, b: i32) -> FrameSel {
    FrameSel::single(d.layers[idx].id, a, b)
}

fn mv() -> DropMode {
    DropMode::default()
}
const COPY: DropMode = DropMode { copy: true, insert: false };
const INSERT: DropMode = DropMode { copy: false, insert: true };

fn pixel(d: &Document, idx: usize, f: i32) -> Option<[u8; 4]> {
    d.layers[idx].surface_cow(f).map(|s| s.pixel(0, 0))
}

type State = Vec<(Vec<(i32, i32, String)>, Vec<[u8; 4]>)>;

fn state(d: &Document) -> State {
    d.anim_tracks()
        .into_iter()
        .map(|i| (sheet(d, i), d.layers[i].cels.values().map(|c| c.to_hot().pixel(0, 0)).collect()))
        .collect()
}

/// La orden fue un solo paso y deshacer / rehacer son exactos.
fn one_step(d: &mut Document, before: &State) {
    let after = state(d);
    assert_eq!(d.undo.len(), 1, "un solo paso");
    assert!(d.undo());
    assert_eq!(&state(d), before);
    assert!(d.redo());
    assert_eq!(state(d), after);
}

#[test]
fn selection_merges_removes_and_toggles() {
    let mut s = FrameSel::default();
    s.add(1, 1, 4);
    s.add(1, 4, 6);
    s.add(1, 10, OPEN);
    assert_eq!(s.ranges(1), [(1, 6), (10, OPEN)]);
    assert!(s.contains(1, 5) && !s.contains(1, 6) && s.contains(1, 5000) && !s.contains(2, 5));
    s.remove(1, 2, 3);
    assert_eq!(s.ranges(1), [(1, 2), (3, 6), (10, OPEN)]);
    s.toggle(1, 3, 6);
    s.toggle(1, 7, 8);
    assert_eq!(s.ranges(1), [(1, 2), (7, 8), (10, OPEN)]);
    s.remove(1, MIN_START_FRAME, OPEN);
    assert!(s.is_empty());
}

#[test]
fn move_keeps_spacing_and_durations_and_leaves_blanks() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (3, 4, 2), (6, 9, 3)]);
    let before = state(&d);
    let mut s = sel(&d, t[0], 1, 4);
    s.add(d.layers[t[0]].id, 6, 9);
    let out = d.anim_drop(&s, 10, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(11, 13, "1"), (13, 14, "2"), (16, 19, "3")]));
    assert_eq!(out.ranges(d.layers[t[0]].id), [(11, 14), (16, 19)]);
    assert_eq!(d.layers[t[0]].cels.len(), 3, "misma pista: mismo cel");
    one_step(&mut d, &before);
}

#[test]
fn drop_overwrites_only_the_covered_frames() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (5, 15, 2)]);
    let before = state(&d);
    d.anim_drop(&sel(&d, t[0], 1, 3), 7, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(5, 8, "2"), (8, 10, "1"), (10, 15, "2")]));
    one_step(&mut d, &before);
}

#[test]
fn self_overlap_moves_correctly_both_ways() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 5, 1), (5, 7, 2), (7, 9, 3)]);
    d.anim_drop(&sel(&d, t[0], 1, 7), 1, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(2, 6, "1"), (6, 8, "2"), (8, 9, "3")]));
    d.anim_drop(&sel(&d, t[0], 2, 8), -3, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(-1, 3, "1"), (3, 5, "2"), (8, 9, "3")]));
    // Copia solapada consigo misma.
    d.anim_drop(&sel(&d, t[0], -1, 5), 2, 0, COPY).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(-1, 5, "1"), (5, 7, "2"), (8, 9, "3")]));
}

#[test]
fn copy_reuses_the_cel_on_the_same_track() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1)]);
    let before = state(&d);
    d.anim_drop(&sel(&d, t[0], 1, 3), 5, 0, COPY).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(1, 3, "1"), (6, 8, "1")]));
    assert_eq!(d.layers[t[0]].cel_at(1), d.layers[t[0]].cel_at(6));
    one_step(&mut d, &before);
    // Dibujo independiente a partir de la copia vinculada.
    d.undo.clear();
    let before = state(&d);
    assert!(d.anim_make_unique(&sel(&d, t[0], 6, 8)).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 3, "1"), (6, 8, "2")]));
    assert_eq!(pixel(&d, t[0], 6), Some(ink(1)));
    one_step(&mut d, &before);
    assert!(!d.anim_make_unique(&sel(&d, t[0], 6, 8)).unwrap(), "ya es independiente");
}

#[test]
fn negative_frames_are_clamped_to_the_extent() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (5, 6, 2)]);
    let mut s = sel(&d, t[0], 1, 3);
    s.add(d.layers[t[0]].id, 5, 6);
    d.anim_drop(&s, -10_000, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(-240, -238, "1"), (-236, -235, "2")]));
}

#[test]
fn open_ended_span_moves_and_never_eats_later_cels() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (3, OPEN, 2)]);
    // Tramo abierto hacia la derecha: sigue abierto y deja hueco.
    d.anim_drop(&sel(&d, t[0], 3, OPEN), 4, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(1, 3, "1"), (7, OPEN, "2")]));
    // Hacia la izquierda sobre otro: sobrescribe y sigue abierto.
    d.anim_drop(&sel(&d, t[0], 7, OPEN), -5, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(1, 2, "1"), (2, OPEN, "2")]));
    // Antes de un cel posterior: llega solo hasta él.
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(10, 12, 1), (20, OPEN, 2)]);
    let out = d.anim_drop(&sel(&d, t[0], 20, OPEN), -18, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(2, 10, "2"), (10, 12, "1")]));
    assert_eq!(out.ranges(d.layers[t[0]].id), [(2, 10)]);
    // Un tramo finito sobre uno abierto solo cambia lo que cubre.
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (5, OPEN, 2)]);
    d.anim_drop(&sel(&d, t[0], 1, 3), 6, 0, mv()).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(5, 7, "2"), (7, 9, "1"), (9, OPEN, "2")]));
}

#[test]
fn insert_pushes_later_frames() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 5, 1), (5, 7, 2), (10, 12, 3)]);
    let before = state(&d);
    d.anim_drop(&sel(&d, t[0], 10, 12), -7, 0, INSERT).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(1, 3, "1"), (3, 5, "3"), (5, 7, "1"), (7, 9, "2")]));
    one_step(&mut d, &before);
    // Insertar una copia en el inicio de un tramo.
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (3, OPEN, 2)]);
    d.anim_drop(&sel(&d, t[0], 1, 3), 2, 0, DropMode { copy: true, insert: true }).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(1, 5, "1"), (5, OPEN, "2")]));
    // Un tramo abierto insertado toma la duración dibujada (fin de reproducción 24).
    let (mut d, t) = doc(1);
    d.set_ranges(Ranges { playback: FrameRange::new(1, 12), export: None });
    d.undo.clear();
    fill(&mut d, t[0], &[(1, 3, 1), (10, OPEN, 2)]);
    d.anim_drop(&sel(&d, t[0], 10, OPEN), -9, 0, INSERT).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "2"), (4, 6, "1")]));
}

#[test]
fn cross_track_copies_pixels_once_per_source_cel() {
    let (mut d, t) = doc(2);
    fill(&mut d, t[0], &[(1, 3, 1), (4, 5, 1), (6, 7, 2)]);
    fill(&mut d, t[1], &[(1, 10, 1)]);
    let before = state(&d);
    let id = d.layers[t[0]].id;
    let mut s = FrameSel::single(id, 1, 7);
    s.add(id, 1, 7);
    let out = d.anim_drop(&s, 1, 1, mv()).unwrap().unwrap();
    assert!(sheet(&d, t[0]).is_empty(), "mover quita del origen");
    assert_eq!(d.layers[t[0]].cels.len(), 2, "los dibujos siguen en la carpeta de origen");
    assert_eq!(sheet(&d, t[1]), want(&[(1, 2, "1"), (2, 4, "2"), (4, 5, "1"), (5, 6, "2"), (6, 7, "1"), (7, 8, "3"), (8, 10, "1")]));
    assert_eq!(d.layers[t[1]].cels.len(), 3, "un cel por cada cel de origen");
    assert_eq!(d.layers[t[1]].cel_at(2), d.layers[t[1]].cel_at(5));
    assert_eq!((pixel(&d, t[1], 2), pixel(&d, t[1], 7)), (Some(ink(1)), Some(ink(2))));
    assert_eq!(out.ranges(d.layers[t[1]].id), [(2, 4), (5, 6), (7, 8)]);
    one_step(&mut d, &before);
}

#[test]
fn multi_track_selection_moves_together() {
    let (mut d, t) = doc(3);
    fill(&mut d, t[0], &[(1, 3, 1)]);
    fill(&mut d, t[1], &[(2, 6, 2)]);
    let before = state(&d);
    let mut s = sel(&d, t[0], 1, 3);
    s.add(d.layers[t[1]].id, 2, 6);
    // El desplazamiento de pistas se limita a las que existen.
    d.anim_drop(&s, 2, 9, mv()).unwrap().unwrap();
    assert!(sheet(&d, t[0]).is_empty());
    assert_eq!(sheet(&d, t[1]), want(&[(3, 5, "1")]));
    assert_eq!(sheet(&d, t[2]), want(&[(4, 8, "2")]));
    assert_eq!((pixel(&d, t[1], 3), pixel(&d, t[2], 4)), (Some(ink(1)), Some(ink(2))));
    one_step(&mut d, &before);
}

#[test]
fn drops_that_change_nothing_leave_no_history() {
    let (mut d, t) = doc(2);
    fill(&mut d, t[0], &[(1, OPEN, 1)]);
    let s = sel(&d, t[0], 1, OPEN);
    for (df, dr, m) in [(0, 0, mv()), (0, 0, INSERT), (0, 0, COPY), (5, 0, COPY), (0, -4, mv())] {
        assert_eq!(d.anim_drop(&s, df, dr, m), Ok(None), "{df} {dr} {m:?}");
    }
    // Una selección vacía de dibujos tampoco.
    assert_eq!(d.anim_drop(&sel(&d, t[1], 1, 9), 3, 0, mv()), Ok(None));
    assert!(!d.can_undo());
    assert_eq!(d.layers[t[0]].next_cel, 2);
}

#[test]
fn locks_include_inherited_folder_locks() {
    let (mut d, t) = doc(2);
    fill(&mut d, t[0], &[(1, 3, 1)]);
    d.active = t[1];
    d.group_active_into_folder();
    let folder = d.active;
    d.layers[folder].locked = true;
    d.undo.clear();
    let t = d.anim_tracks();
    let (full, empty) = if sheet(&d, t[0]).is_empty() { (t[1], t[0]) } else { (t[0], t[1]) };
    let locked = if d.is_locked(empty) { empty } else { full };
    assert!(!d.layers[locked].locked, "solo bloqueo heredado");
    let free = if locked == empty { full } else { empty };
    if locked == empty {
        let dr = if empty > full { -1 } else { 1 };
        assert!(d.anim_drop(&sel(&d, full, 1, 3), 0, dr, COPY).is_err());
        assert!(d.anim_drop_preview(&sel(&d, full, 1, 3), 0, dr, mv()).error.is_some());
    }
    let l = sel(&d, locked, 1, 9);
    assert!(d.anim_insert_frames(&l).is_err());
    assert!(d.anim_remove_frames(&l).is_err());
    assert!(d.anim_key_frames(&l, true).is_err());
    assert!(d.anim_clear_frames(&l).is_err());
    assert!(d.anim_resize(d.layers[locked].id, 1, Edge::Right, 9, false).is_err());
    assert!(!d.can_undo());
    assert!(d.anim_key_frames(&sel(&d, free, 20, 21), true).unwrap());
}

#[test]
fn locked_source_can_be_copied_but_not_moved() {
    let (mut d, t) = doc(2);
    fill(&mut d, t[0], &[(1, 3, 1)]);
    d.layers[t[0]].locked = true;
    let s = sel(&d, t[0], 1, 3);
    assert!(d.anim_drop(&s, 0, 1, mv()).is_err());
    assert!(d.anim_cut_frames(&s).is_err());
    assert!(!d.can_undo());
    d.anim_drop(&s, 0, 1, COPY).unwrap().unwrap();
    assert_eq!(sheet(&d, t[1]), want(&[(1, 3, "1")]));
}

#[test]
fn resize_from_both_edges() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (6, 10, 2), (10, 12, 3)]);
    let id = d.layers[t[0]].id;
    // Izquierda: ocupa el hueco pero no invade al vecino.
    assert!(d.anim_resize(id, 6, Edge::Left, -50, false).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 3, "1"), (3, 10, "2"), (10, 12, "3")]));
    // Encoger por la izquierda deja hueco; nunca menos de 1 frame.
    assert!(d.anim_resize(id, 3, Edge::Left, 99, false).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 3, "1"), (9, 10, "2"), (10, 12, "3")]));
    // Derecha sin empujar: se detiene en el siguiente cel.
    assert!(d.anim_resize(id, 1, Edge::Right, 99, false).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 9, "1"), (9, 10, "2"), (10, 12, "3")]));
    assert!(!d.anim_resize(id, 1, Edge::Right, 99, false).unwrap(), "sin cambios");
    assert!(d.anim_resize(id, 1, Edge::Right, 4, false).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "1"), (9, 10, "2"), (10, 12, "3")]));
    // Empujando por la derecha.
    assert!(d.anim_resize(id, 9, Edge::Right, 13, true).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "1"), (9, 13, "2"), (13, 15, "3")]));
    assert!(d.anim_resize(id, 9, Edge::Right, 10, true).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "1"), (9, 10, "2"), (10, 12, "3")]));
    // Empujando por la izquierda: el inicio no se mueve, cambia la duración.
    d.undo.clear();
    let before = state(&d);
    assert!(d.anim_resize(id, 9, Edge::Left, 7, true).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "1"), (9, 12, "2"), (12, 14, "3")]));
    one_step(&mut d, &before);
}

#[test]
fn resize_open_span_and_negative_limit() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(5, OPEN, 1)]);
    let id = d.layers[t[0]].id;
    // Soltar en el fin dibujado no cambia nada.
    assert!(!d.anim_resize(id, 5, Edge::Right, 25, false).unwrap());
    assert!(d.anim_resize(id, 5, Edge::Left, -999, false).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(-240, OPEN, "1")]));
    assert!(d.anim_resize(id, -240, Edge::Left, 30, false).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(30, OPEN, "1")]));
    assert!(d.anim_resize(id, 30, Edge::Right, 33, true).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(30, 33, "1")]));
}

#[test]
fn insert_and_remove_frames() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (3, 5, 2), (8, OPEN, 3)]);
    // F5 en el frame 2: el primer cel dura uno más.
    assert!(d.anim_insert_frames(&sel(&d, t[0], 2, 3)).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "1"), (4, 6, "2"), (9, OPEN, "3")]));
    // Con rango de 3 frames inserta 3.
    assert!(d.anim_insert_frames(&sel(&d, t[0], 3, 6)).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "1"), (4, 9, "2"), (12, OPEN, "3")]));
    assert!(d.anim_remove_frames(&sel(&d, t[0], 3, 6)).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 3, "1"), (3, 6, "2"), (9, OPEN, "3")]));
    // Quitar un cel entero de 2 frames.
    assert!(d.anim_remove_frames(&sel(&d, t[0], 1, 3)).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "2"), (7, OPEN, "3")]));
    // En un tramo abierto sin nada detrás no hay nada que desplazar.
    d.undo.clear();
    assert!(!d.anim_insert_frames(&sel(&d, t[0], 20, 21)).unwrap());
    assert!(!d.anim_remove_frames(&sel(&d, t[0], 20, 21)).unwrap());
    assert!(!d.can_undo());
    // Un intervalo abierto seleccionado se vacía.
    assert!(d.anim_remove_frames(&sel(&d, t[0], 7, OPEN)).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "2")]));
}

#[test]
fn key_frames_copy_and_blank() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 8, 1)]);
    let before = state(&d);
    // F6 en mitad de un tramo: copia independiente que hereda el resto.
    assert!(d.anim_key_frames(&sel(&d, t[0], 4, 5), false).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 4, "1"), (4, 8, "2")]));
    assert_eq!(pixel(&d, t[0], 4), Some(ink(1)));
    one_step(&mut d, &before);
    d.undo.clear();
    // En una clave existente no hace nada.
    assert!(!d.anim_key_frames(&sel(&d, t[0], 4, 5), false).unwrap());
    assert!(!d.anim_key_frames(&sel(&d, t[0], 1, 2), true).unwrap());
    assert!(!d.can_undo());
    // F7 sobre un rango conserva las claves existentes.
    let before = state(&d);
    assert!(d.anim_key_frames(&sel(&d, t[0], 3, 6), true).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 3, "1"), (3, 4, "3"), (4, 5, "2"), (5, 8, "4")]));
    assert_eq!((pixel(&d, t[0], 3), pixel(&d, t[0], 5)), (Some([0; 4]), Some([0; 4])));
    one_step(&mut d, &before);
    // F6 en un rango: cada copia parte de lo que se veía en su frame.
    let (mut d, t) = doc(2);
    fill(&mut d, t[0], &[(1, 3, 1), (3, 5, 2)]);
    let mut s = sel(&d, t[0], 1, 5);
    s.add(d.layers[t[1]].id, -3, -1);
    let before = state(&d);
    assert!(d.anim_key_frames(&s, false).unwrap());
    assert_eq!(sheet(&d, t[0]), want(&[(1, 2, "1"), (2, 3, "3"), (3, 4, "2"), (4, 5, "4")]));
    assert_eq!((pixel(&d, t[0], 2), pixel(&d, t[0], 4)), (Some(ink(1)), Some(ink(2))));
    // En frames vacíos se crean cels vacíos; el último queda abierto.
    assert_eq!(sheet(&d, t[1]), want(&[(-3, -2, "1"), (-2, OPEN, "2")]));
    one_step(&mut d, &before);
    assert!(d.anim_key_frames(&sel(&d, t[0], 0, 5000), true).is_err());
}

#[test]
fn clipboard_cut_copy_paste_across_tracks() {
    let (mut d, t) = doc(3);
    fill(&mut d, t[0], &[(1, 3, 1)]);
    fill(&mut d, t[1], &[(2, 6, 2)]);
    let mut s = sel(&d, t[0], 1, 3);
    s.add(d.layers[t[1]].id, 2, 6);
    let before = state(&d);
    d.anim_cut_frames(&s).unwrap();
    assert!(sheet(&d, t[0]).is_empty() && sheet(&d, t[1]).is_empty());
    one_step(&mut d, &before);
    // Pegar en la misma pista reutiliza el cel.
    d.undo.clear();
    d.active = t[0];
    d.anim_paste_frames(10).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(10, 12, "1")]));
    assert_eq!(sheet(&d, t[1]), want(&[(11, 15, "2")]));
    assert_eq!((d.layers[t[0]].cels.len(), d.layers[t[1]].cels.len(), d.undo.len()), (1, 1, 1));
    // Desde una pista más abajo copia los píxeles.
    d.undo.clear();
    d.active = t[1];
    let before = state(&d);
    d.anim_paste_frames(-20).unwrap().unwrap();
    assert_eq!((pixel(&d, t[1], -20), pixel(&d, t[2], -19)), (Some(ink(1)), Some(ink(2))));
    one_step(&mut d, &before);
    d.active = t[2];
    assert!(d.anim_paste_frames(1).is_err(), "no caben las pistas");
}

#[test]
fn cold_cels_survive_every_operation() {
    let (mut d, t) = doc(2);
    d.onion.enabled = false;
    fill(&mut d, t[0], &[(1, 2, 1), (2, 3, 2), (3, 4, 3)]);
    d.set_frame(100);
    d.set_cel_budget(0);
    assert!(d.layers[t[0]].cels.values().filter(|c| !c.is_hot()).count() >= 2);
    d.anim_drop(&sel(&d, t[0], 1, 2), 0, 1, COPY).unwrap().unwrap();
    d.anim_drop(&sel(&d, t[0], 2, 3), 4, 1, mv()).unwrap().unwrap();
    assert_eq!((pixel(&d, t[1], 1), pixel(&d, t[1], 6)), (Some(ink(1)), Some(ink(2))));
    assert!(d.anim_resize(d.layers[t[1]].id, 6, Edge::Right, 9, false).unwrap());
    d.anim_key_frames(&sel(&d, t[1], 7, 8), false).unwrap();
    assert_eq!(pixel(&d, t[1], 7), Some(ink(2)));
    d.anim_copy_frames(&sel(&d, t[0], 3, 4)).unwrap();
    d.active = t[1];
    d.anim_paste_frames(20).unwrap().unwrap();
    assert_eq!(pixel(&d, t[1], 20), Some(ink(3)));
    d.anim_drop(&sel(&d, t[1], 20, 21), 3, 0, COPY).unwrap().unwrap();
    d.anim_make_unique(&sel(&d, t[1], 23, 24)).unwrap();
    assert_eq!(pixel(&d, t[1], 23), Some(ink(3)));
    while d.undo() {}
    while d.redo() {}
    assert_eq!(pixel(&d, t[1], 23), Some(ink(3)));
    d.set_frame(23);
    d.composite_dirty();
}

#[test]
fn edits_are_refused_during_a_stroke_and_painting_follows_moves() {
    let (mut d, t) = doc(1);
    d.auto_cel.length = CelLength::OneFrame;
    dab(&mut d, 1, 1, ink(9));
    d.undo.clear();
    d.set_frame(1);
    d.begin_stroke().unwrap();
    assert!(d.anim_drop(&sel(&d, t[0], 1, 2), 3, 0, mv()).is_err());
    assert!(d.anim_insert_frames(&sel(&d, t[0], 1, 2)).is_err());
    d.cancel_stroke();
    d.anim_drop(&sel(&d, t[0], 1, 2), 3, 0, mv()).unwrap().unwrap();
    assert_eq!(d.layers[t[0]].surface_cow(4).unwrap().pixel(1, 1), ink(9));
}

#[test]
fn key_range_packs_new_cels_and_is_limited_by_bytes() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, OPEN, 1)]);
    d.set_frame(1);
    assert!(d.anim_key_frames(&sel(&d, t[0], 1, 20), false).unwrap());
    // Solo los cels que hacen falta (el visible y sus vecinos) quedan descomprimidos.
    let hot = d.layers[t[0]].cels.values().filter(|c| c.is_hot()).count();
    assert!(hot <= 2, "{hot} cels calientes");
    assert_eq!(pixel(&d, t[0], 15), Some(ink(1)));
    assert!(d.undo());

    d.undo.clear();
    d.key_cap_bytes = 64;
    let before = state(&d);
    assert!(d.anim_key_frames(&sel(&d, t[0], 1, 20), false).is_err());
    assert_eq!(state(&d), before);
    assert!(!d.can_undo());
}

#[test]
fn frame_paste_does_not_mistake_a_reused_cel_id_for_the_copied_drawing() {
    let (mut d, t) = doc(2);
    fill(&mut d, t[1], &[(1, 10, 1)]);
    fill(&mut d, t[0], &[(5, 8, 2)]);
    d.active = t[0];
    d.merge_down().unwrap();
    let low = d.anim_tracks()[0];
    let merged = d.layers[low].cel_at(5).unwrap();
    let copied = pixel(&d, low, 5);
    d.anim_copy_frames(&sel(&d, low, 5, 6)).unwrap();
    assert!(d.undo());
    // El id del cel combinado se vuelve a repartir a otro dibujo.
    let low = d.anim_tracks()[1];
    d.active = low;
    d.anim_new_cel(20).unwrap();
    assert_eq!(d.layers[low].cel_at(20), Some(merged));
    d.set_frame(20);
    dab(&mut d, 0, 0, ink(9));
    d.anim_paste_frames(30).unwrap().unwrap();
    assert_eq!(pixel(&d, low, 30), copied);
}

#[test]
fn frame_paste_stays_linked_after_undo_and_redo() {
    let (mut d, t) = doc(1);
    d.anim_new_cel(1).unwrap();
    d.anim_copy_frames(&sel(&d, t[0], 1, 2)).unwrap();
    assert!(d.undo());
    assert!(d.redo());
    d.anim_paste_frames(10).unwrap().unwrap();
    let l = &d.layers[t[0]];
    assert_eq!((l.cel_at(10), l.cels.len()), (l.cel_at(1), 1));
}

#[test]
fn cross_document_paste_preserves_cels_names_vectors_motion_and_tweens() {
    use crate::brush::BrushPreset;
    use crate::document::{Ease, MotionKey, VectorDrawing, VectorPoint, VectorStroke};

    let mut src = Document::new(64, 64);
    let r_idx = src.active;
    src.layers[r_idx].name = "Personaje".into();
    src.layers[r_idx].color_tag = Some([200, 100, 50]);
    src.layers[r_idx].opacity = 0.8;
    src.set_frame(1);
    src.anim_new_cel(1).unwrap();
    src.anim_set_duration(1, 2).unwrap();
    let c1 = src.layers[r_idx].cel_at(1).unwrap();
    src.anim_rename_cel(c1, "Blink_A".into());
    dab(&mut src, 10, 12, ink(7));
    src.anim_expose(4, c1).unwrap();
    src.anim_set_duration(4, 2).unwrap();
    src.layers[r_idx].motion.insert(
        2,
        MotionKey { pos: [5.0, 6.0], scale: [1.0, 1.0], rot: 0.0, anchor: [32.0, 32.0], opacity: 0.9, ease: Ease::Smooth, over: Default::default() },
    );

    src.add_vector_layer("LineaVec", true);
    let v_idx = src.active;
    src.set_frame(1);
    src.anim_new_cel(1).unwrap();
    src.anim_set_duration(1, 3).unwrap();
    let vc = src.layers[v_idx].cel_at(1).unwrap();
    src.anim_rename_cel(vc, "Vec_Key".into());
    let vd = VectorDrawing {
        strokes: vec![VectorStroke {
            id: 1,
            points: vec![VectorPoint::corner([10.0, 10.0], 2.0), VectorPoint::corner([20.0, 20.0], 4.0)],
            closed: false,
            color: [0, 0, 255, 255],
            preset: BrushPreset::GPen,
            base_size: 3.0,
            params: None,
            fill: None,
            bone_weights: vec![],
        }],
        next_id: 2,
        serial: 1,
    };
    src.layers[v_idx].cel_mut(vc).unwrap().set_vector(Some(vd));
    src.layers[v_idx].vector_tween.insert(1, Ease::QuadOut);

    let mut s = FrameSel::single(src.layers[r_idx].id, 1, 6);
    s.add(src.layers[v_idx].id, 1, 4);
    let clip = src.build_frame_clip(&s).unwrap();

    // Destino más grande (128x128 => offset +32,+32) con solo 1 pista vectorial.
    let mut dst = Document::new(128, 128);
    dst.add_vector_layer("DestinoVec", true);
    // Dejar solo una pista animada debajo de la cual faltará la segunda pista (Personaje).
    dst.layers.retain(|l| l.paper.is_some() || l.vector);
    dst.active = dst.anim_tracks()[0];
    dst.undo.clear();
    let before_count = dst.layers.len();

    let opts = PasteFrameOptions { create_missing_tracks: true, insert: false, force_unique: false };
    dst.anim_paste_clip(&clip, 10, opts).unwrap().unwrap();
    assert_eq!(dst.layers.len(), before_count + 1);
    let dst_tracks = dst.anim_tracks();
    let dv = &dst.layers[dst_tracks[0]];
    let dr = &dst.layers[dst_tracks[1]];
    assert!(dv.vector);
    let dvc = dv.cel_at(10).unwrap();
    assert_eq!(dv.cel(dvc).unwrap().name, "Vec_Key");
    assert_eq!(dv.vector_tween.get(&10), Some(&Ease::QuadOut));
    assert_eq!(dv.cel(dvc).unwrap().vector().unwrap().strokes[0].points[0].pos, [42.0, 42.0]);

    assert_eq!(dr.name, "Personaje");
    assert_eq!(dr.color_tag, Some([200, 100, 50]));
    assert!((dr.opacity - 0.8).abs() < 1e-5);
    let c10 = dr.cel_at(10).unwrap();
    let c13 = dr.cel_at(13).unwrap();
    assert_eq!(c10, c13, "los cels vinculados se mantienen en destino");
    assert_eq!(dr.cel(c10).unwrap().name, "Blink_A");
    assert_eq!(dr.surface_cow(10).unwrap().pixel(42, 44), ink(7));
    assert_eq!(dr.motion.get(&11).map(|m| (m.pos, m.anchor)), Some(([5.0, 6.0], [64.0, 64.0])));

    // Un solo paso de deshacer retira tanto los cels pegados como la pista creada.
    assert!(dst.undo());
    assert_eq!(dst.layers.len(), before_count);
    assert!(dst.layers[dst.anim_tracks()[0]].cels.is_empty());
    assert!(!dst.undo());
    assert!(dst.redo());
    assert_eq!(dst.layers.len(), before_count + 1);
    assert_eq!(dst.layers[dst.anim_tracks()[1]].surface_cow(10).unwrap().pixel(42, 44), ink(7));
}

#[test]
fn paste_insert_shifts_existing_frames_and_undoes_in_one_step() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1), (4, 6, 2)]);
    let clip = d.build_frame_clip(&sel(&d, t[0], 4, 6)).unwrap();
    d.undo.clear();
    let before = state(&d);
    let opts = PasteFrameOptions { create_missing_tracks: false, insert: true, force_unique: false };
    d.anim_paste_clip(&clip, 2, opts).unwrap().unwrap();
    assert_eq!(sheet(&d, t[0]), want(&[(1, 2, "1"), (2, 4, "2"), (4, 5, "1"), (6, 8, "2")]));
    one_step(&mut d, &before);
}

#[test]
fn paste_force_unique_breaks_same_track_link() {
    let (mut d, t) = doc(1);
    fill(&mut d, t[0], &[(1, 3, 1)]);
    let clip = d.build_frame_clip(&sel(&d, t[0], 1, 3)).unwrap();
    let opts = PasteFrameOptions { create_missing_tracks: false, insert: false, force_unique: true };
    d.anim_paste_clip(&clip, 8, opts).unwrap().unwrap();
    let l = &d.layers[t[0]];
    assert_ne!(l.cel_at(1), l.cel_at(8));
    assert_eq!(l.cels.len(), 2);
}

#[test]
fn paste_raster_onto_vector_track_rejected_while_vector_onto_raster_rasterizes() {
    let mut d = Document::new(64, 64);
    let r_idx = d.active;
    d.anim_new_cel(1).unwrap();
    dab(&mut d, 5, 5, ink(3));
    let raster_clip = d.build_frame_clip(&sel(&d, r_idx, 1, 2)).unwrap();

    d.add_vector_layer("Vec", true);
    let v_idx = d.active;
    d.anim_new_cel(1).unwrap();
    let vc = d.layers[v_idx].cel_at(1).unwrap();
    d.layers[v_idx].cel_mut(vc).unwrap().set_vector(Some(crate::document::VectorDrawing::default()));
    let vec_clip = d.build_frame_clip(&sel(&d, v_idx, 1, 2)).unwrap();

    let opts = PasteFrameOptions { create_missing_tracks: true, insert: false, force_unique: false };
    assert!(d.anim_paste_clip(&raster_clip, 5, opts).is_err());

    d.active = r_idx;
    d.anim_paste_clip(&vec_clip, 5, opts).unwrap().unwrap();
    let c5 = d.layers[r_idx].cel_at(5).unwrap();
    assert!(d.layers[r_idx].cel(c5).unwrap().vector().is_none());
}

#[test]
fn cross_file_paste_renames_colliding_numeric_cels_and_preserves_drawings() {
    let mut src = Document::new(64, 64);
    let st = src.active;
    for (f, px) in [(1, ink(10)), (2, ink(20)), (3, ink(30))] {
        src.frame = f;
        src.anim_new_cel(f).unwrap();
        dab(&mut src, f as u32, 4, px);
    }
    assert_eq!(
        src.layers[st].cel_list().into_iter().map(|(_, n, _)| n).collect::<Vec<_>>(),
        vec!["1", "2", "3"]
    );
    let clip = src.build_frame_clip(&sel(&src, st, 1, 4)).unwrap();

    // Destino con pista animada cuyos cels ya usan los nombres "1", "2", "3" con otros dibujos.
    let mut dst_existing = Document::new(64, 64);
    let dt = dst_existing.active;
    for (f, px) in [(1, ink(101)), (2, ink(102)), (3, ink(103))] {
        dst_existing.frame = f;
        dst_existing.anim_new_cel(f).unwrap();
        dab(&mut dst_existing, f as u32, 4, px);
    }
    let opts = PasteFrameOptions { create_missing_tracks: true, insert: false, force_unique: false };
    dst_existing.anim_paste_clip(&clip, 10, opts).unwrap().unwrap();

    let l = &dst_existing.layers[dt];
    for (f, orig_px, src_f, src_px) in [(1, ink(101), 10, ink(10)), (2, ink(102), 11, ink(20)), (3, ink(103), 12, ink(30))] {
        let orig_id = l.cel_at(f).unwrap();
        assert_eq!(l.cel(orig_id).unwrap().name, f.to_string());
        assert_eq!(l.surface_cow(f).unwrap().pixel(f as u32, 4), orig_px);
        let pasted_id = l.cel_at(src_f).unwrap();
        assert_eq!(l.cel(pasted_id).unwrap().name, (f + 3).to_string());
        assert_eq!(l.surface_cow(src_f).unwrap().pixel(f as u32, 4), src_px);
    }

    // Destino sin ninguna pista animada: se crea automáticamente al pegar con los dibujos intactos.
    let mut dst_no_anim = Document::new(64, 64);
    dst_no_anim.layers[1].animated = false;
    assert!(dst_no_anim.anim_tracks().is_empty());
    dst_no_anim.anim_paste_clip(&clip, 5, opts).unwrap().unwrap();
    assert_eq!(dst_no_anim.anim_tracks().len(), 1);
    let nt = dst_no_anim.anim_tracks()[0];
    let nl = &dst_no_anim.layers[nt];
    for (f, px) in [(1, ink(10)), (2, ink(20)), (3, ink(30))] {
        let pf = f + 4;
        let cid = nl.cel_at(pf).unwrap();
        assert_eq!(nl.cel(cid).unwrap().name, f.to_string());
        assert_eq!(nl.surface_cow(pf).unwrap().pixel(f as u32, 4), px);
    }
}
