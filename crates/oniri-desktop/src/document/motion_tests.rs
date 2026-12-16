//! Claves de movimiento sobre el documento: compositor, historial, estructura y lienzo.
use super::super::*;

fn key(op: f32, ease: Ease) -> MotionKey {
    MotionKey { opacity: op, ease, ..MotionKey::default() }
}

fn keys(v: &[(i32, f32, Ease)]) -> MotionMap {
    v.iter().map(|&(f, o, e)| (f, key(o, e))).collect()
}

/// Pinta de negro opaco el píxel (0, 0) de un cel que dura desde el frame 1 en adelante.
fn black_cel(d: &mut Document, idx: usize) {
    let (w, h) = (d.width, d.height);
    let l = &mut d.layers[idx];
    let mut s = TiledSurface::new(w, h);
    s.tile_mut_or_create(0)[..4].copy_from_slice(&[0, 0, 0, 255]);
    l.cels.insert(1, Cel::new("1".into(), s));
    l.next_cel = 2;
    l.exposure.insert(1, Some(1));
}

fn first_px(d: &mut Document) -> [u8; 4] {
    d.mark_all_dirty();
    d.composite_dirty();
    d.composite[..4].try_into().unwrap()
}

fn doc() -> Document {
    let mut d = Document::new(64, 64);
    black_cel(&mut d, 1);
    d.undo.clear();
    d
}

fn id(d: &Document, idx: usize) -> u32 {
    d.layers[idx].id
}

#[test]
fn opacity_keys_fade_the_layer_and_no_keys_cost_nothing() {
    let mut d = doc();
    let plain: Vec<u8> = {
        d.mark_all_dirty();
        d.composite_dirty();
        d.composite.clone()
    };
    // Una clave con opacidad 1 no cambia ni un píxel.
    d.layers[1].motion = keys(&[(1, 1.0, Ease::Linear)]);
    d.mark_all_dirty();
    d.composite_dirty();
    assert_eq!(d.composite, plain, "identidad: sin diferencia de píxeles");
    d.layers[1].motion = keys(&[(1, 1.0, Ease::Linear), (5, 0.0, Ease::Linear)]);
    for (f, want) in [(1, 0u8), (3, 128), (5, 255), (9, 255)] {
        d.frame = f;
        let p = first_px(&mut d);
        assert!((p[0] as i32 - want as i32).abs() <= 1, "frame {f}: {p:?}");
    }
    // Quitar las claves devuelve el aspecto de siempre.
    d.layers[1].motion.clear();
    d.frame = 3;
    assert_eq!(first_px(&mut d)[0], 0);
}

#[test]
fn folder_keys_multiply_the_group_like_folder_opacity() {
    for blend in [BlendMode::PassThrough, BlendMode::Normal] {
        let mut d = doc();
        d.active = 1;
        d.group_active_into_folder();
        let f = d.layers.iter().position(|l| l.folder).unwrap();
        d.layers[f].blend = blend;
        d.layers[f].opacity = 0.5;
        d.frame = 1;
        let reference = first_px(&mut d);
        d.layers[f].opacity = 1.0;
        d.layers[f].motion = keys(&[(1, 0.5, Ease::Hold)]);
        assert_eq!(first_px(&mut d), reference, "{blend:?}");
        // La opacidad propia y la de las claves se multiplican.
        d.layers[f].opacity = 0.5;
        d.layers[f].motion = keys(&[(1, 0.5, Ease::Hold)]);
        let p = first_px(&mut d);
        assert!((p[0] as i32 - 191).abs() <= 1, "{p:?}");
    }
}

#[test]
fn every_edit_is_one_exact_undo_step() {
    let mut d = doc();
    let l = id(&d, 1);
    d.frame = 4;
    assert_eq!(d.motion_add_key(l, 4), Ok(true));
    assert_eq!(d.motion_add_key(l, 4), Ok(false), "ya hay una");
    assert_eq!(d.undo.len(), 1);
    d.motion_add_key(l, 8).unwrap();
    let before = d.layers[1].motion.clone();
    // Mover.
    let sel = MotionSel::single(l, 4);
    let moved = d.motion_move(&sel, 2, false).unwrap().unwrap();
    assert!(moved.contains(l, 6) && d.layers[1].motion.contains_key(&6) && !d.layers[1].motion.contains_key(&4));
    assert_eq!(d.undo.len(), 3);
    assert!(d.undo());
    assert_eq!(d.layers[1].motion, before);
    assert!(d.redo());
    assert!(d.layers[1].motion.contains_key(&6));
    // Copiar, curva y borrar.
    let sel = MotionSel::single(l, 6);
    d.motion_move(&sel, 10, true).unwrap().unwrap();
    assert_eq!(d.layers[1].motion.keys().copied().collect::<Vec<_>>(), vec![6, 8, 16]);
    d.motion_set_ease(&sel, Ease::Smooth).unwrap();
    assert_eq!(d.layers[1].motion[&6].ease, Ease::Smooth);
    let all = d.layers[1].motion.clone();
    let mut every = MotionSel::default();
    for f in all.keys() {
        every.add(l, *f);
    }
    assert_eq!(d.motion_delete(&every), Ok(true));
    assert!(d.layers[1].motion.is_empty());
    // Deshacer todo, paso a paso, y rehacer: estados exactos.
    let mut states = vec![d.layers[1].motion.clone()];
    while d.undo() {
        states.push(d.layers[1].motion.clone());
    }
    assert!(states.last().unwrap().is_empty());
    assert_eq!(states.len(), d.redo.len() + 1);
    let mut again = Vec::new();
    while d.redo() {
        again.push(d.layers[1].motion.clone());
    }
    states.reverse();
    assert_eq!(&states[1..], &again[..]);
    // Las entradas cuentan para la memoria del historial.
    assert!(d.history_bytes > 0);
}

#[test]
fn moving_keys_replaces_targets_clamps_and_noop_leaves_no_trace() {
    let mut d = doc();
    let l = id(&d, 1);
    d.layers[1].motion = keys(&[(3, 0.1, Ease::Linear), (5, 0.9, Ease::Linear)]);
    let mut sel = MotionSel::single(l, 3);
    d.motion_move(&sel, 2, false).unwrap();
    assert_eq!(d.layers[1].motion.len(), 1);
    assert_eq!(d.layers[1].motion[&5].opacity, 0.1, "la movida sustituye a la clave de destino");
    // Hasta el extremo de la línea de tiempo, no más.
    sel = MotionSel::single(l, 5);
    assert_eq!(d.motion_clamp_delta(&sel, i32::MAX), MAX_FRAME - 5);
    assert_eq!(d.motion_clamp_delta(&sel, i32::MIN), MIN_START_FRAME - 5);
    d.undo.clear();
    assert_eq!(d.motion_move(&sel, 0, false), Ok(None));
    assert_eq!(d.motion_move(&MotionSel::default(), 4, false), Ok(None));
    assert!(d.undo.is_empty());
}

#[test]
fn live_edit_is_one_step_and_undo_closes_it() {
    let mut d = doc();
    let l = id(&d, 1);
    d.motion_add_key(l, 1).unwrap();
    d.undo.clear();
    for v in [0.9, 0.7, 0.4, 0.25] {
        d.motion_edit_key(l, 1, |k| k.opacity = v);
    }
    assert!(d.motion_gesture_active() && d.undo.is_empty());
    d.frame = 1;
    assert_eq!(first_px(&mut d)[0], 191, "se ve al momento");
    d.motion_close();
    assert_eq!(d.undo.len(), 1);
    assert!(d.undo());
    assert_eq!(d.layers[1].motion[&1].opacity, 1.0);
    // Deshacer en pleno gesto lo cierra primero.
    d.motion_edit_key(l, 1, |k| k.opacity = 0.5);
    assert!(d.undo());
    assert_eq!(d.layers[1].motion[&1].opacity, 1.0);
    assert!(d.redo());
    assert_eq!(d.layers[1].motion[&1].opacity, 0.5);
    // Valores no válidos se acotan.
    d.motion_edit_key(l, 1, |k| k.opacity = f32::NAN);
    assert_eq!(d.layers[1].motion[&1].opacity, 1.0);
    d.motion_close();
}

#[test]
fn locked_papers_and_missing_layers_refuse() {
    let mut d = doc();
    let paper = id(&d, 0);
    assert!(d.motion_add_key(paper, 1).is_err());
    assert!(d.motion_add_key(9999, 1).is_err());
    assert!(d.motion_add_key(id(&d, 1), MAX_FRAME + 1).is_err());
    d.layers[1].locked = true;
    assert_eq!(d.motion_add_key(id(&d, 1), 1), Err("La capa está bloqueada"));
    assert!(d.undo.is_empty());
}

#[test]
fn inserting_and_removing_frames_shift_keys_but_moving_cels_does_not() {
    let mut d = doc();
    let l = id(&d, 1);
    d.layers[1].motion = keys(&[(2, 0.2, Ease::Linear), (6, 0.6, Ease::Linear), (9, 0.9, Ease::Linear)]);
    // Insertar 3 frames tras el frame 5 (selección 3..6): lo posterior (6, 9) avanza 3.
    let sel = FrameSel::single(l, 3, 6);
    assert_eq!(d.anim_insert_frames(&sel), Ok(true));
    assert_eq!(d.layers[1].motion.keys().copied().collect::<Vec<_>>(), vec![2, 9, 12]);
    assert_eq!(d.undo.len(), 1, "hoja y claves en un solo paso");
    assert!(d.undo());
    assert_eq!(d.layers[1].motion.keys().copied().collect::<Vec<_>>(), vec![2, 6, 9]);
    assert!(d.redo());
    // Quitar los frames 7..9: la clave 9 retrocede; las de dentro desaparecen.
    d.layers[1].motion = keys(&[(2, 0.2, Ease::Linear), (7, 0.7, Ease::Linear), (9, 0.9, Ease::Linear), (11, 0.5, Ease::Linear)]);
    assert_eq!(d.anim_remove_frames(&FrameSel::single(l, 7, 9)), Ok(true));
    assert_eq!(d.layers[1].motion.keys().copied().collect::<Vec<_>>(), vec![2, 7, 9]);
    assert_eq!(d.layers[1].motion[&7].opacity, 0.9);
    // Mover cels no mueve las claves.
    d.layers[1].motion = keys(&[(2, 0.2, Ease::Linear)]);
    let before = d.layers[1].motion.clone();
    d.anim_drop(&FrameSel::single(l, 1, 2), 5, 0, DropMode::default()).unwrap();
    assert_eq!(d.layers[1].motion, before);
    assert!(d.layers[1].cel_at(6).is_some() && d.layers[1].cel_at(1).is_none());
}

#[test]
fn insert_mode_drop_and_ripple_resize_shift_keys() {
    let mut d = doc();
    let l = id(&d, 1);
    d.layers[1].exposure.clear();
    d.layers[1].exposure.insert(1, Some(1));
    d.layers[1].exposure.insert(4, None);
    d.layers[1].motion = keys(&[(10, 0.5, Ease::Linear)]);
    // Alargar con arrastre del borde y Ctrl desplaza lo posterior, claves incluidas.
    assert_eq!(d.anim_resize(l, 1, Edge::Right, 6, true), Ok(true));
    assert_eq!(d.layers[1].motion.keys().copied().collect::<Vec<_>>(), vec![12]);
    assert_eq!(d.undo.len(), 1);
    assert!(d.undo());
    assert_eq!(d.layers[1].motion.keys().copied().collect::<Vec<_>>(), vec![10]);
}

#[test]
fn duplicating_keeps_keys_and_flattening_or_merging_refuses() {
    let mut d = doc();
    let l = id(&d, 1);
    d.layers[1].motion = keys(&[(1, 1.0, Ease::Linear), (9, 0.3, Ease::Smooth)]);
    d.active = 1;
    d.duplicate_layer();
    assert_eq!(d.layers[2].motion, d.layers[1].motion, "la copia conserva las claves");
    assert!(d.undo());
    assert_eq!(d.layers.len(), 2);
    d.add_layer(true);
    let top = d.active;
    d.undo.clear();
    // Combinar hacia abajo (con claves en la inferior o en la superior) se rechaza sin tocar nada.
    for with_keys in [1, top] {
        d.active = top;
        (d.layers[1].motion, d.layers[top].motion) = (MotionMap::new(), MotionMap::new());
        d.layers[with_keys].motion = keys(&[(1, 1.0, Ease::Linear)]);
        let n = d.layers.len();
        assert_eq!(d.merge_down(), Err(motion::MERGE_REFUSED));
        assert_eq!((d.layers.len(), d.undo.len(), d.layers[with_keys].motion.len()), (n, 0, 1));
    }
    d.layers[top].motion.clear();
    d.layers[1].motion = keys(&[(1, 1.0, Ease::Linear), (9, 0.3, Ease::Smooth)]);
    assert_eq!(d.merge_visible(false), Err(motion::MERGE_REFUSED));
    assert_eq!(d.flatten(), Err(motion::MERGE_REFUSED));
    assert!(d.undo.is_empty() && d.layers[1].id == l);
    // Las originales se conservan: se hornea solo el frame actual y las claves siguen en su capa.
    assert_eq!(d.merge_visible(true), Ok(()));
    assert_eq!(d.layers[1].motion.len(), 2);
    assert!(d.layers.last().unwrap().motion.is_empty());
    d.undo();
    // Sin claves se combina como siempre.
    d.layers[1].motion.clear();
    assert_eq!(d.merge_visible(false), Ok(()));
}

#[test]
fn merging_a_folder_with_keys_refuses() {
    let mut d = doc();
    d.active = 1;
    d.group_active_into_folder();
    let f = d.layers.iter().position(|l| l.folder).unwrap();
    let child = d.layers.iter().position(|l| l.animated).unwrap();
    d.layers[child].motion = keys(&[(1, 0.5, Ease::Linear)]);
    d.undo.clear();
    assert_eq!(d.merge_folder(f), Err(motion::MERGE_REFUSED));
    assert!(d.undo.is_empty());
    d.layers[child].motion.clear();
    d.layers[f].motion = keys(&[(1, 0.5, Ease::Linear)]);
    assert_eq!(d.merge_folder(f), Err(motion::MERGE_REFUSED));
    d.layers[f].motion.clear();
    assert_eq!(d.merge_folder(f), Ok(()));
}

#[test]
fn moving_layers_between_folders_keeps_keys() {
    let mut d = doc();
    let folder = d.add_folder();
    d.layers[1].motion = keys(&[(3, 0.5, Ease::Hold)]);
    let want = d.layers[1].motion.clone();
    let l = id(&d, 1);
    d.move_layer_into(1, folder).unwrap();
    let i = d.layers.iter().position(|x| x.id == l).unwrap();
    assert_eq!(d.layers[i].motion, want);
    assert!(d.layers[i].parent.is_some());
    assert!(d.undo());
    let i = d.layers.iter().position(|x| x.id == l).unwrap();
    assert_eq!(d.layers[i].motion, want);
}

#[test]
fn canvas_operations_transform_anchor_and_position_and_undo_exactly() {
    let mut d = doc();
    let k = MotionKey { pos: [4.0, 6.0], anchor: [10.0, 20.0], scale: [2.0, 3.0], rot: 0.25, opacity: 0.5, ..MotionKey::default() };
    d.layers[1].motion = [(1, k)].into_iter().collect();
    let orig = d.layers[1].motion.clone();
    // Tamaño del lienzo con desplazamiento: la ancla viaja con el contenido, el desplazamiento no.
    d.resize_canvas_offset(100, 80, 8, 4).unwrap();
    assert_eq!((d.layers[1].motion[&1].anchor, d.layers[1].motion[&1].pos), ([18.0, 24.0], [4.0, 6.0]));
    assert!(d.undo());
    assert_eq!(d.layers[1].motion, orig);
    // Girar 90° (64×64): vector y punto, ejes de la escala intercambiados, ángulo igual.
    d.rotate_canvas(1).unwrap();
    let r = d.layers[1].motion[&1];
    assert_eq!((r.pos, r.anchor, r.scale, r.rot), ([-6.0, 4.0], [44.0, 10.0], [3.0, 2.0], 0.25));
    assert!(d.undo());
    assert_eq!(d.layers[1].motion, orig);
    d.rotate_canvas(1).unwrap();
    d.rotate_canvas(-1).unwrap();
    assert_eq!(d.layers[1].motion, orig, "girar y desgirar");
    d.flip_canvas(true).unwrap();
    let r = d.layers[1].motion[&1];
    assert_eq!((r.pos, r.anchor, r.rot), ([-4.0, 6.0], [54.0, 20.0], -0.25));
    d.flip_canvas(true).unwrap();
    assert_eq!(d.layers[1].motion, orig);
    // Resolución: ancla y posición escalan.
    d.change_resolution(128, 128, ResampleMode::Bilinear).unwrap();
    let r = d.layers[1].motion[&1];
    assert_eq!((r.pos, r.anchor), ([8.0, 12.0], [20.0, 40.0]));
    assert!(d.undo());
    assert_eq!(d.layers[1].motion, orig);
}

#[test]
fn cold_cels_stay_cold_and_keys_do_not_touch_them() {
    let mut d = doc();
    let (w, h) = (d.width, d.height);
    let mut s = TiledSurface::new(w, h);
    s.tile_mut_or_create(0)[..4].copy_from_slice(&[9, 9, 9, 255]);
    d.layers[1].cels.insert(2, Cel::new("2".into(), s));
    d.layers[1].next_cel = 3;
    d.layers[1].exposure.insert(200, Some(2));
    d.onion.enabled = false;
    d.layers[1].cels.get_mut(&2).unwrap().pack();
    assert!(!d.layers[1].cels[&2].is_hot());
    let l = id(&d, 1);
    d.motion_add_key(l, 1).unwrap();
    d.motion_add_key(l, 5).unwrap();
    d.motion_edit_key(l, 5, |k| k.opacity = 0.2);
    d.motion_close();
    d.frame = 3;
    first_px(&mut d);
    assert!(!d.layers[1].cels[&2].is_hot(), "el cel que no se ve sigue comprimido");
    // Y el que se ve se descomprime y se atenúa como siempre.
    d.frame = 200;
    let p = first_px(&mut d);
    assert!(d.layers[1].cels[&2].is_hot());
    assert!(p[0] > 200, "{p:?}");
}

#[test]
fn transform_keys_translate_scale_rotate_and_zero_scale_safe() {
    let mut d = Document::new(64, 64);
    d.onion.enabled = false;
    // Píxel negro en (10, 10) del cel.
    {
        let l = &mut d.layers[1];
        let mut s = TiledSurface::new(64, 64);
        let t = s.tile_mut_or_create(0);
        let idx = (10 * 64 + 10) * 4;
        t[idx..idx + 4].copy_from_slice(&[0, 0, 0, 255]);
        l.cels.insert(1, Cel::new("1".into(), s));
        l.exposure.insert(1, Some(1));
    }
    let l = id(&d, 1);
    d.motion_add_key(l, 1).unwrap();
    d.motion_edit_key(l, 1, |k| {
        k.pos = [20.0, 15.0];
        k.anchor = [10.0, 10.0];
    });
    d.motion_close();
    d.mark_all_dirty();
    d.composite_dirty();
    // (10, 10) -> (30, 25); (10, 10) queda transparente (papel blanco).
    assert_eq!(d.composite[(30 + 25 * 64) * 4], 0);
    assert_eq!(d.composite[(10 + 10 * 64) * 4], 255);

    // Escala cero: no entra en pánico y deja el lienzo limpio.
    d.motion_edit_key(l, 1, |k| k.scale = [0.0, 0.0]);
    d.motion_close();
    d.mark_all_dirty();
    d.composite_dirty();
    assert_eq!(d.composite[(30 + 25 * 64) * 4], 255);

    // Rotación 90 grados alrededor de (10, 10) sobre un píxel en (20, 10) -> (10, 20).
    let mut d2 = Document::new(64, 64);
    d2.onion.enabled = false;
    {
        let l2 = &mut d2.layers[1];
        let mut s = TiledSurface::new(64, 64);
        let t = s.tile_mut_or_create(0);
        let idx = (10 * 64 + 20) * 4;
        t[idx..idx + 4].copy_from_slice(&[0, 0, 0, 255]);
        l2.cels.insert(1, Cel::new("1".into(), s));
        l2.exposure.insert(1, Some(1));
    }
    let id2 = id(&d2, 1);
    d2.motion_add_key(id2, 1).unwrap();
    d2.motion_edit_key(id2, 1, |k| {
        k.anchor = [10.5, 10.5];
        k.rot = std::f32::consts::FRAC_PI_2;
    });
    d2.motion_close();
    d2.mark_all_dirty();
    d2.composite_dirty();
    assert!(d2.composite[(20 * 64 + 10) * 4] < 10);
}

#[test]
fn layer_parenting_inherits_transform_rejects_cycles_and_maps_painting() {
    let mut d = Document::new(64, 64);
    d.onion.enabled = false;
    d.add_layer(false); // índice 2 = hija, índice 1 = padre
    let parent_id = id(&d, 1);
    let child_id = id(&d, 2);

    // Emparentar y comprobar rechazo de ciclos.
    d.set_motion_parent(child_id, Some(parent_id)).unwrap();
    assert!(d.set_motion_parent(parent_id, Some(child_id)).is_err());
    assert!(d.set_motion_parent(child_id, Some(child_id)).is_err());

    // Desplazar padre (10, 5) e hija (4, 3): punto local (8, 8) aparece en (22, 16).
    d.motion_add_key(parent_id, 1).unwrap();
    d.motion_edit_key(parent_id, 1, |k| k.pos = [10.0, 5.0]);
    d.motion_close();
    d.motion_add_key(child_id, 1).unwrap();
    d.motion_edit_key(child_id, 1, |k| k.pos = [4.0, 3.0]);
    d.motion_close();

    // Dibujar en coordenada de pantalla (22, 16) sobre la capa hija debe mapearse a (8, 8) local.
    d.active = 2;
    let local = d.screen_doc_to_active_layer([22.0, 16.0]);
    assert!((local[0] - 8.0).abs() < 1e-3 && (local[1] - 8.0).abs() < 1e-3, "{local:?}");

    // Pintar (8, 8) en la capa hija y comprobar que se compone en (22, 16).
    d.layers[2].static_surf = Some({
        let mut s = TiledSurface::new(64, 64);
        s.tile_mut_or_create(0)[(8 * 64 + 8) * 4..(8 * 64 + 8) * 4 + 4].copy_from_slice(&[0, 0, 0, 255]);
        s
    });
    d.mark_all_dirty();
    d.composite_dirty();
    assert_eq!(d.composite[(16 * 64 + 22) * 4], 0);
}

#[test]
fn camera_and_motion_parent_roundtrip_oniri_file() {
    let mut d = Document::new(64, 64);
    d.add_layer(false);
    let p_id = id(&d, 1);
    let c_id = id(&d, 2);
    d.set_motion_parent(c_id, Some(p_id)).unwrap();
    d.camera_add_key(1).unwrap();
    d.camera_edit_key(1, |k| {
        k.pos = [5.0, -3.0];
        k.scale = [1.5, 1.5];
        k.ease = Ease::CubicBezier([0.42, 0.0, 0.58, 1.0]);
    });
    d.camera_close();

    let path = std::env::temp_dir().join(format!("oniri_m2_cam_{}.oniri", std::process::id()));
    crate::io::save_project(&path, &d, 24, FrameRange::new(1, 24)).unwrap();
    let (loaded, fps, _, _) = crate::io::load_project(&path).unwrap();
    std::fs::remove_file(&path).ok();

    assert_eq!(fps, 24);
    assert!(loaded.camera.enabled);
    assert_eq!(loaded.camera.motion[&1].pos, [5.0, -3.0]);
    assert_eq!(loaded.camera.motion[&1].scale, [1.5, 1.5]);
    assert_eq!(loaded.camera.motion[&1].ease, Ease::CubicBezier([0.42, 0.0, 0.58, 1.0]));
    assert_eq!(loaded.layers[2].motion_parent, Some(p_id));
}
