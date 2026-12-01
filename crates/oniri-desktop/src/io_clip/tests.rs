//! Pruebas del importador `.clip`.
//!
//! * Las sintéticas construyen en memoria un contenedor mínimo (SQLite + bloques zlib + pista binc)
//!   y se ejecutan siempre.
//! * Las de muestras reales están `#[ignore]` (se ejecutan con `-- --ignored`) y se omiten si los
//!   archivos no existen. Los archivos del usuario se leen solo localmente.

use super::container::synth::*;
use super::*;

fn bgr_block(alpha: &[(usize, u8)], color: [u8; 3]) -> Vec<u8> {
    let mut raw = vec![0u8; 327_680];
    for &(i, a) in alpha {
        raw[i] = a;
        raw[65_536 + i * 4..65_536 + i * 4 + 3].copy_from_slice(&[color[2], color[1], color[0]]);
    }
    raw
}

struct Fixture {
    file: Vec<u8>,
}

/// 600×300 px, un papel rojo, una capa raster (con máscara), una carpeta con una capa Multiplicar y
/// una carpeta de animación con dos cels y una pista de exposición.
fn fixture(with_track: bool) -> Fixture {
    fixture_from(with_track, 0)
}

/// Como `fixture`, con la línea de tiempo empezando en `start_frame` (lo anterior es pre-roll).
fn fixture_from(with_track: bool, start_frame: i32) -> Fixture {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE Canvas(MainId INTEGER, CanvasUnit INTEGER, CanvasWidth REAL, CanvasHeight REAL, CanvasResolution REAL, CanvasRootFolder INTEGER);
         CREATE TABLE Layer(MainId INTEGER, LayerName TEXT, LayerType INTEGER, LayerClip INTEGER, LayerOffsetX INTEGER, LayerOffsetY INTEGER,
            LayerRenderOffscrOffsetX INTEGER, LayerRenderOffscrOffsetY INTEGER, LayerMaskOffsetX INTEGER, LayerMaskOffsetY INTEGER,
            LayerMaskOffscrOffsetX INTEGER, LayerMaskOffscrOffsetY INTEGER, LayerOpacity INTEGER, LayerComposite INTEGER, LayerFolder INTEGER,
            LayerVisibility INTEGER, LayerNextIndex INTEGER, LayerFirstChildIndex INTEGER, LayerUuid TEXT, LayerRenderMipmap INTEGER,
            LayerLayerMaskMipmap INTEGER, AnimationFolder INTEGER, DrawColorMainRed INTEGER, DrawColorMainGreen INTEGER, DrawColorMainBlue INTEGER);
         CREATE TABLE Mipmap(MainId INTEGER, BaseMipmapInfo INTEGER);
         CREATE TABLE MipmapInfo(MainId INTEGER, Offscreen INTEGER);
         CREATE TABLE Offscreen(MainId INTEGER, Attribute BLOB, BlockData BLOB);
         CREATE TABLE TimeLine(MainId INTEGER, FrameRate REAL, StartFrame REAL, EndFrame REAL, CurrentFrame REAL, FirstTrack INTEGER);
         CREATE TABLE Track(MainId INTEGER, TrackNextIndex INTEGER, TrackActionMixer BLOB, TrackActionMixer2 BLOB, LayerUuidWithTrack BLOB);",
    )
    .unwrap();
    db.execute("INSERT INTO Canvas VALUES(1,0,600,300,350,1)", []).unwrap();
    let cols = "MainId,LayerName,LayerType,LayerClip,LayerOffsetX,LayerOffsetY,LayerRenderOffscrOffsetX,LayerRenderOffscrOffsetY,LayerMaskOffsetX,LayerMaskOffsetY,LayerMaskOffscrOffsetX,LayerMaskOffscrOffsetY,LayerOpacity,LayerComposite,LayerFolder,LayerVisibility,LayerNextIndex,LayerFirstChildIndex,LayerUuid,LayerRenderMipmap,LayerLayerMaskMipmap,AnimationFolder";
    let ins = |vals: &str| db.execute(&format!("INSERT INTO Layer({cols}) VALUES({vals})"), []).unwrap();
    // raíz (hijo inferior = 2)
    ins("1,'',256,0,0,0,0,0,0,0,0,0,256,0,1,1,0,2,'',0,0,NULL");
    // 2 papel → 3 raster → 4 carpeta → 7 animación
    ins("2,'Paper',1584,0,0,0,0,0,0,0,0,0,256,0,0,1,3,0,'',0,0,NULL");
    db.execute("UPDATE Layer SET DrawColorMainRed=4294967295, DrawColorMainGreen=0, DrawColorMainBlue=0 WHERE MainId=2", []).unwrap();
    // raster 3: desplazada (100, 20) con offset de render (−100, 0) → origen real (0, 20); opacidad 128; con máscara
    ins("3,'dibujo',1,0,100,20,-100,0,0,0,0,0,128,0,0,1,4,0,'',10,20,NULL");
    // carpeta 4 con la capa 5 (multiplicar, recorte)
    ins("4,'grupo',0,0,0,0,0,0,0,0,0,0,256,30,17,1,7,5,'',0,0,NULL");
    ins("5,'sombra',1,1,0,0,0,0,0,0,0,0,200,2,0,1,0,0,'',11,0,NULL");
    // carpeta de animación 7 con cels 8 ('2') y 9 ('1')
    ins("7,'anim',0,0,0,0,0,0,0,0,0,0,256,0,1,1,0,8,'0123456789abcdef0123456789abcdef',0,0,1");
    ins("8,'2',1,0,0,0,0,0,0,0,0,0,256,0,0,1,9,0,'',12,0,NULL");
    ins("9,'1',1,0,0,0,0,0,0,0,0,0,256,0,0,1,0,0,'',13,0,NULL");
    for (m, mi, off) in [(10, 110, 210), (20, 120, 220), (11, 111, 211), (12, 112, 212), (13, 113, 213)] {
        db.execute("INSERT INTO Mipmap VALUES(?1,?2)", [m, mi]).unwrap();
        db.execute("INSERT INTO MipmapInfo VALUES(?1,?2)", [mi, off]).unwrap();
    }
    let attr = color_attr(600, 300, None);
    let ext = |n: u32| format!("extrnlid{n:032X}");
    // máscara: atributo de un solo plano (orden 0x01)
    let mask_attr = {
        let mut a = color_attr(600, 300, Some(0xFFFF_FFFF));
        // reutiliza el diseño de color pero con valores de máscara: orden de canales 0x01, 0 canales de imagen
        let pos = a.windows(4).position(|w| w == 0x21u32.to_be_bytes()).unwrap();
        a[pos..pos + 4].copy_from_slice(&1u32.to_be_bytes());
        a[pos + 8..pos + 12].copy_from_slice(&0u32.to_be_bytes()); // image_channels
        a
    };
    let put = |id: i64, a: &[u8], e: &str| {
        db.execute("INSERT INTO Offscreen VALUES(?1,?2,?3)", rusqlite::params![id, a, e.as_bytes()]).unwrap();
    };
    put(210, &attr, &ext(1));
    put(220, &mask_attr, &ext(2));
    for (o, n) in [(211, 3), (212, 4), (213, 5)] {
        put(o, &attr, &ext(n));
    }

    // Datos de bloques: 3×2 bloques (600×300)
    let blocks = |first: Option<Vec<u8>>| -> Vec<u8> {
        let mut d = Vec::new();
        for i in 0..6u32 {
            let z = if i == 0 { first.as_ref().map(|r| zlib(r)) } else { None };
            d.extend(block_record(i, 327_680, z.as_deref()));
        }
        d
    };
    // capa 3: píxeles opacos verdes en (0,0) y (1,0) del bloque 0 → lienzo (0,20) y (1,20)
    let l3 = blocks(Some(bgr_block(&[(0, 255), (1, 255)], [0, 200, 0])));
    // máscara: un bloque 0 con 255 (visible) salvo el píxel 1 (oculto, 0)
    let mask_raw = {
        let mut m = vec![255u8; 65_536];
        m[1] = 0;
        m
    };
    let mut l2 = Vec::new();
    for i in 0..6u32 {
        let z = (i == 0).then(|| zlib(&mask_raw));
        l2.extend(block_record(i, 65_536, z.as_deref()));
    }
    let l5 = blocks(Some(bgr_block(&[(5, 255)], [10, 20, 30])));
    let l_a = blocks(Some(bgr_block(&[(0, 255)], [255, 0, 0]))); // cel '2'
    let l_b = blocks(Some(bgr_block(&[(0, 255)], [0, 0, 255]))); // cel '1'

    let mut externals: Vec<(String, Vec<u8>)> = vec![(ext(1), l3), (ext(2), l2), (ext(3), l5), (ext(4), l_a), (ext(5), l_b)];

    // línea de tiempo 24 fps, frames 0..48; pista: cel '1' desde el frame 0, cel '2' desde el 3
    db.execute("INSERT INTO TimeLine VALUES(1,24,?1,48,5,100)", [start_frame]).unwrap();
    let uuid_bytes: Vec<u8> = (0..16).map(|i| ((i * 0x11) as u8) & 0xff).collect();
    // el uuid de la capa en la base debe coincidir con los bytes de la pista
    let hex: String = uuid_bytes.iter().map(|b| format!("{b:02x}")).collect();
    db.execute("UPDATE Layer SET LayerUuid=?1 WHERE MainId=7", [&hex]).unwrap();
    if with_track {
        // tiempo en ticks de 60 por segundo: 2.5 ticks por frame a 24 fps
        let binc = super::binc::synth::build(b"0100", &[(10.0, 1.0, "1"), (17.5, 0.0, "2")], (0.0, 120.0, 60.0), (10.0, 130.0, 60.0));
        let mut mixer = (zlib(&binc).len() as u32).to_le_bytes().to_vec();
        mixer.extend(zlib(&binc));
        externals.push((ext(6), mixer));
        db.execute("INSERT INTO Track VALUES(100,0,?1,NULL,?2)", rusqlite::params![ext(6).as_bytes(), uuid_bytes]).unwrap();
    } else {
        db.execute("INSERT INTO Track VALUES(100,0,NULL,NULL,?1)", rusqlite::params![vec![1u8; 16]]).unwrap();
    }
    let mut db = db;
    let sqlite = db.serialize(rusqlite::MAIN_DB).unwrap().to_vec();
    let ext_refs: Vec<(&str, Vec<u8>)> = externals.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
    Fixture { file: container(&sqlite, &ext_refs) }
}

fn px(doc: &Document, layer: usize, x: u32, y: u32) -> [u8; 4] {
    doc.layers[layer].surface(1).map(|s| s.pixel(x, y)).unwrap_or([0; 4])
}

#[test]
fn imports_synthetic_layers_tree_and_masks() {
    let fx = fixture(true);
    let (doc, fps, total, rep) = import_clip_bytes(&fx.file, "sint.clip", &|_| {}).expect("import");
    assert_eq!((doc.width, doc.height, fps, total), (600, 300, 24, 48));
    assert_eq!(rep.start_frame, 1);
    assert_eq!(rep.blocks_failed, 0);
    assert!(rep.paper);
    // la resolución del lienzo pasa a los metadatos del documento
    assert_eq!((rep.dpi, doc.meta().dpi as f64), (350.0, 350.0));
    assert_eq!((rep.layers, rep.folders, rep.anim_layers, rep.cels, rep.masks), (2, 1, 1, 2, 1));
    // orden de abajo arriba: papel, dibujo, sombra, grupo, anim
    let names: Vec<&str> = doc.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Paper", "dibujo", "sombra", "grupo", "anim"]);
    assert_eq!(doc.layers[0].paper, Some([255, 0, 0]));
    // capa dibujo: opacidad 128/256, píxeles desplazados a (0, 20), máscara oculta el píxel 1
    let d = &doc.layers[1];
    assert!((d.opacity - 0.5).abs() < 1e-6);
    assert_eq!(px(&doc, 1, 0, 20), [0, 200, 0, 255]);
    assert_eq!(px(&doc, 1, 0, 0), [0, 0, 0, 0]);
    let m = d.mask_surface().expect("máscara");
    assert_eq!(m.pixel(0, 20)[3], 0, "visible → ocultación 0");
    // la máscara (255 visible, 0 oculto en el píxel 1) cubre desde (0,20)? origen de máscara = (100,20)+(0)… no desplazada por render
    assert_eq!(m.pixel(101, 20)[3], 255, "valor 0 en CSP = oculto");
    // carpeta: pasar a través; hija: multiplicar, recorte, opacidad 200/256
    assert_eq!(doc.layers[3].blend, BlendMode::PassThrough);
    assert!(doc.layers[3].folder && doc.layers[2].parent == Some(doc.layers[3].id));
    assert_eq!(doc.layers[2].blend, BlendMode::Multiply);
    assert!(doc.layers[2].clip_below);
    assert_eq!(px(&doc, 2, 5, 0), [10, 20, 30, 255]);
    // animación: frame actual = 5 + 1
    assert_eq!(doc.frame, 6);
}

#[test]
fn recovers_exposure_from_track() {
    let fx = fixture(true);
    let (doc, _, _, rep) = import_clip_bytes(&fx.file, "sint.clip", &|_| {}).unwrap();
    assert_eq!((rep.anim_with_track, rep.anim_fallback), (1, 0));
    let a = doc.layers.iter().find(|l| l.animated).unwrap();
    let name_at = |f: i32| a.cel_at(f).and_then(|c| a.cel(c)).map(|c| c.name.clone());
    // clip: TimeClip.Start 0 → frame 0 (Oniri 1); tick 10 = MotionClip.Start → cel "1" desde el frame 1;
    // tick 17.5 → +3 frames → cel "2" desde el frame 4; fin del clip en el tick 120 = frame 48.
    assert_eq!(name_at(1).as_deref(), Some("1"));
    assert_eq!(name_at(3).as_deref(), Some("1"));
    assert_eq!(name_at(4).as_deref(), Some("2"));
    assert_eq!(name_at(40).as_deref(), Some("2"));
    assert_eq!(name_at(60), None, "después del fin del clip no hay nada");
}

#[test]
fn keeps_keys_before_frame_one_as_preroll() {
    // StartFrame 5: las claves caen en los frames -4 (cel "1") y -1 (cel "2").
    let fx = fixture_from(true, 5);
    let (doc, _, total, rep) = import_clip_bytes(&fx.file, "sint.clip", &|_| {}).unwrap();
    assert_eq!((rep.start_frame, total, doc.frame), (-4, 43, 1));
    let a = doc.layers.iter().find(|l| l.animated).unwrap();
    let name_at = |f: i32| a.cel_at(f).and_then(|c| a.cel(c)).map(|c| c.name.clone());
    assert_eq!(name_at(-4).as_deref(), Some("1"));
    assert_eq!(name_at(-1).as_deref(), Some("2"));
    assert_eq!(name_at(-5), None);
    // StartFrame 260 (claves en -259 y -256): se recorta a -240 con el cel vigente ahí.
    let fx = fixture_from(true, 260);
    let (doc, _, _, rep) = import_clip_bytes(&fx.file, "sint.clip", &|_| {}).unwrap();
    assert_eq!((rep.start_frame, doc.frame), (MIN_START_FRAME, MIN_START_FRAME));
    let a = doc.layers.iter().find(|l| l.animated).unwrap();
    assert_eq!(a.cel_at(MIN_START_FRAME).and_then(|c| a.cel(c)).map(|c| c.name.as_str()), Some("2"));
}

#[test]
fn falls_back_to_numeric_order_without_track() {
    let fx = fixture(false);
    let (doc, _, _, rep) = import_clip_bytes(&fx.file, "sint.clip", &|_| {}).unwrap();
    assert_eq!(rep.anim_fallback, 1);
    assert!(rep.warnings.iter().any(|w| w.contains("exposición por defecto")));
    let a = doc.layers.iter().find(|l| l.animated).unwrap();
    let name_at = |f: i32| a.cel_at(f).and_then(|c| a.cel(c)).map(|c| c.name.clone());
    assert_eq!((name_at(1).as_deref(), name_at(2).as_deref()), (Some("1"), Some("2")));
}

#[test]
fn blend_table_matches_csp_ids() {
    assert_eq!(csp_blend(2, false), BlendMode::Multiply);
    assert_eq!(csp_blend(8, false), BlendMode::Screen);
    assert_eq!(csp_blend(36, false), BlendMode::Divide);
    assert_eq!(csp_blend(30, true), BlendMode::PassThrough);
    assert_eq!(csp_blend(999, false), BlendMode::Normal);
    assert_eq!(csp_blend(999, true), BlendMode::PassThrough);
}

#[test]
fn rejects_non_clip_files() {
    assert!(import_clip_bytes(b"PK\x03\x04 definitely not a clip", "x", &|_| {}).is_err());
}

// ---------------------------------------------------------------------------------------------
// Muestras reales (ignoradas por defecto)
// ---------------------------------------------------------------------------------------------

/// Archivos .clip de prueba: rutas separadas por `;` en la variable `ONIRI_CLIP_SAMPLES`.
fn samples() -> Vec<std::path::PathBuf> {
    std::env::var("ONIRI_CLIP_SAMPLES")
        .unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.exists())
        .collect()
}

fn preview_png(data: &[u8]) -> Option<Vec<u8>> {
    let c = Container::parse(data).ok()?;
    let mut conn = Connection::open_in_memory().ok()?;
    conn.deserialize_read_exact(rusqlite::MAIN_DB, c.sqlite, c.sqlite.len(), true).ok()?;
    conn.query_row("SELECT ImageData FROM CanvasPreview LIMIT 1", [], |r| r.get::<_, Vec<u8>>(0)).ok()
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let n = a.len() / 4;
    let mut se = 0f64;
    for i in 0..n {
        for c in 0..3 {
            let d = a[i * 4 + c] as f64 - b[i * 4 + c] as f64;
            se += d * d;
        }
    }
    let mse = se / (n as f64 * 3.0);
    if mse == 0.0 {
        99.0
    } else {
        10.0 * (255.0f64 * 255.0 / mse).log10()
    }
}

fn out_dir() -> std::path::PathBuf {
    let d = std::env::var("ONIRI_CLIP_OUT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("oniri_clip_test"));
    let _ = std::fs::create_dir_all(&d);
    d
}

#[test]
#[ignore]
fn real_samples_import_and_match_preview() {
    let files = samples();
    if files.is_empty() {
        eprintln!("(sin muestras locales: se omite)");
        return;
    }
    for (n, path) in files.iter().enumerate() {
        let data = std::fs::read(path).unwrap();
        let png = preview_png(&data).expect("CanvasPreview");
        let prev = image::load_from_memory(&png).expect("png").to_rgba8();
        let t = Instant::now();
        let (mut doc, fps, total, rep) = import_clip(path, &|_| {}).expect("import");
        let import_ms = t.elapsed().as_millis();
        eprintln!(
            "\n== {} ({} MB)\n  import {import_ms} ms, fps {fps}, frames {total}, frame actual {}, capas {} carpetas {} anim {} cels {} máscaras {} (con pista {} / sin pista {}), bloques {}/{} fallidos {}, teselas {}, píxeles {:.1} MB\n  tiempos {:?}\n  omitidas {:?}\n  avisos {:?}",
            path.file_name().unwrap().to_string_lossy(),
            data.len() >> 20,
            rep.current_frame,
            rep.layers,
            rep.folders,
            rep.anim_layers,
            rep.cels,
            rep.masks,
            rep.anim_with_track,
            rep.anim_fallback,
            rep.blocks_stored,
            rep.blocks_total,
            rep.blocks_failed,
            rep.tiles_allocated,
            rep.pixel_bytes as f64 / 1048576.0,
            rep.timings,
            rep.skipped,
            &rep.warnings[..rep.warnings.len().min(6)],
        );
        assert_eq!(rep.blocks_failed, 0);
        // compone en el frame actual y compara con la vista previa de CSP (sin papel cebolla,
        // que CSP no incluye en su vista previa)
        doc.onion.enabled = false;
        doc.mark_all_dirty();
        let t = Instant::now();
        doc.composite_dirty();
        eprintln!("  composición {} ms", t.elapsed().as_millis());
        let (w, h) = (doc.width, doc.height);
        let prev = if (prev.width(), prev.height()) != (w, h) { image::imageops::resize(&prev, w, h, image::imageops::FilterType::Triangle) } else { prev };
        let db = psnr(&doc.composite, prev.as_raw());
        // mejor frame alrededor del actual (por si el desfase de exposición difiere)
        let mut best = (doc.frame, db);
        for f in [doc.frame - 2, doc.frame - 1, doc.frame + 1, doc.frame + 2] {
            if f < rep.start_frame || f > total {
                continue;
            }
            doc.set_frame(f);
            doc.mark_all_dirty();
            doc.composite_dirty();
            let p = psnr(&doc.composite, prev.as_raw());
            if p > best.1 {
                best = (f, p);
            }
        }
        doc.set_frame(best.0);
        doc.mark_all_dirty();
        doc.composite_dirty();
        eprintln!("  PSNR en frame actual {:.2} dB; mejor frame {} → {:.2} dB", db, best.0, best.1);
        // lado a lado: Oniri | CSP
        let mut sbs = image::RgbaImage::new(w * 2, h);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                sbs.put_pixel(x, y, image::Rgba([doc.composite[i], doc.composite[i + 1], doc.composite[i + 2], 255]));
                sbs.put_pixel(x + w, y, *prev.get_pixel(x, y));
            }
        }
        let small = image::imageops::resize(&sbs, w, h / 2, image::imageops::FilterType::Triangle);
        small.save(out_dir().join(format!("cmp_{n}.png"))).unwrap();
        assert!(db > 25.0 || best.1 > 25.0, "PSNR demasiado bajo: {db:.2} dB (mejor {:.2})", best.1);
    }
}
