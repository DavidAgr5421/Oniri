use super::*;
use crate::tiles::FlatCanvas;
use egui::pos2;

const W: u32 = 200;
const H: u32 = 100;

fn canvas_buf(fill: [u8; 4]) -> Vec<u8> {
    let mut b = vec![0u8; (W * H * 4) as usize];
    for p in b.chunks_exact_mut(4) {
        p.copy_from_slice(&fill);
    }
    b
}

fn px(b: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * W + x) * 4) as usize;
    [b[i], b[i + 1], b[i + 2], b[i + 3]]
}

fn run(params: &BrushParams, buf: &mut Vec<u8>, color: [u8; 4], pts: &[(f32, f32)]) -> u32 {
    let mut c = FlatCanvas { buf, w: W, h: H };
    let mut e = StrokeEngine::new();
    e.seed = 3;
    e.begin(&mut c, params, color, params.blend == StrokeBlend::Erase, pos2(pts[0].0, pts[0].1), 1.0);
    for p in &pts[1..] {
        e.move_to(&mut c, pos2(p.0, p.1), 1.0);
    }
    let n = e.dab_count;
    e.finish(&mut c);
    n
}

#[test]
fn curve_and_effector() {
    let c = Curve::from_points(&[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
    assert!((c.eval(0.25) - 0.5).abs() < 1e-5);
    assert!((c.eval(0.5) - 1.0).abs() < 1e-5);
    assert!((c.eval(2.0) - 0.0).abs() < 1e-5);
    let e = Effector::pressure(0.2);
    let f0 = e.factor(&DabInputs { pressure: 0.0, ..Default::default() }, 0.0);
    let f1 = e.factor(&DabInputs { pressure: 1.0, ..Default::default() }, 0.0);
    assert!((f0 - 0.2).abs() < 1e-5 && (f1 - 1.0).abs() < 1e-5);
    assert_eq!(Effector::none().factor(&DabInputs::default(), 0.7), 1.0);
    let r = Effector::none().with_random(1.0);
    assert!(r.factor(&DabInputs::default(), 1.0) < 0.01);
}

#[test]
fn tip_generation_is_deterministic() {
    for t in ProcTip::ALL {
        let a = tip::tip_image(t);
        let b = tip::tip_image(t);
        assert!(std::ptr::eq(a, b));
        assert!(a.a.iter().any(|&v| v > 100), "{t:?} vacío");
    }
    // Mismo resultado al regenerar (determinismo del contenido).
    let first: Vec<u8> = tip::tip_image(ProcTip::Charcoal).a.clone();
    assert_eq!(first, tip::tip_image(ProcTip::Charcoal).a);
}

#[test]
fn interval_gives_expected_dab_count() {
    let p = BrushParams { size: 20.0, interval: 0.5, ..BrushParams::default() };
    let mut buf = canvas_buf([0; 4]);
    let n = run(&p, &mut buf, [0, 0, 0, 255], &[(20.0, 50.0), (120.0, 50.0)]);
    assert!((10..=11).contains(&n), "dabs = {n}");
}

#[test]
fn stroke_opacity_cap() {
    let p = BrushParams { size: 30.0, opacity: 0.5, interval: 0.05, ..BrushParams::default() };
    let mut buf = canvas_buf([0; 4]);
    run(&p, &mut buf, [0, 0, 0, 255], &[(20.0, 50.0), (150.0, 50.0), (20.0, 52.0)]);
    let max_a = buf.chunks_exact(4).map(|p| p[3]).max().unwrap();
    assert!(max_a <= 129 && max_a >= 120, "alpha máx = {max_a}");
}

#[test]
fn multiply_composite() {
    let p = BrushParams { size: 30.0, blend: StrokeBlend::Multiply, ..BrushParams::default() };
    let mut buf = canvas_buf([128, 128, 128, 255]);
    run(&p, &mut buf, [128, 128, 128, 255], &[(50.0, 50.0), (100.0, 50.0)]);
    let v = px(&buf, 75, 50);
    assert!((v[0] as i32 - 64).abs() <= 2, "{v:?}");
    assert_eq!(px(&buf, 75, 5), [128, 128, 128, 255]);
}

#[test]
fn erase_removes_alpha() {
    let p = BrushParams { size: 30.0, blend: StrokeBlend::Erase, ..BrushParams::default() };
    let mut buf = canvas_buf([10, 20, 30, 255]);
    run(&p, &mut buf, [0, 0, 0, 255], &[(50.0, 50.0), (100.0, 50.0)]);
    assert_eq!(px(&buf, 75, 50)[3], 0);
    assert_eq!(px(&buf, 75, 5)[3], 255);
}

#[test]
fn water_edge_boosts_borders() {
    let mut p = BrushParams { size: 40.0, opacity: 0.5, interval: 0.1, ..BrushParams::default() };
    let mut plain = canvas_buf([0; 4]);
    run(&p, &mut plain, [20, 20, 60, 255], &[(40.0, 50.0), (160.0, 50.0)]);
    p.water_edge = WaterEdge { enabled: true, radius: 3.0, alpha_power: 1.0, value_power: 0.8, blur: 0.0 };
    let mut wet = canvas_buf([0; 4]);
    run(&p, &mut wet, [20, 20, 60, 255], &[(40.0, 50.0), (160.0, 50.0)]);
    // Interior igual; borde (y = 50 ± 19) más opaco.
    assert_eq!(px(&plain, 100, 50)[3], px(&wet, 100, 50)[3]);
    let edge_plain = px(&plain, 100, 32)[3];
    let edge_wet = px(&wet, 100, 32)[3];
    assert!(edge_wet > edge_plain + 20, "{edge_plain} -> {edge_wet}");
}

#[test]
fn spray_stays_in_radius() {
    let p = BrushParams {
        size: 60.0,
        interval: 2.0,
        spray: SprayParams { enabled: true, particle_size: 3.0, density: 0.1, bias: 0.0, size_random: 0.0 },
        ..BrushParams::default()
    };
    let mut buf = canvas_buf([0; 4]);
    run(&p, &mut buf, [0, 0, 0, 255], &[(100.0, 50.0)]);
    let mut n = 0;
    for y in 0..H {
        for x in 0..W {
            if px(&buf, x, y)[3] > 0 {
                n += 1;
                let d = (((x as f32 - 100.0).powi(2) + (y as f32 - 50.0).powi(2)) as f32).sqrt();
                assert!(d <= 30.0 + 3.0, "partícula fuera: {d}");
            }
        }
    }
    assert!(n > 20, "espray vacío ({n})");
}

#[test]
fn texture_modulates_alpha() {
    let mut p = BrushParams { size: 50.0, interval: 0.2, ..BrushParams::default() };
    let mut flat = canvas_buf([0; 4]);
    run(&p, &mut flat, [0, 0, 0, 255], &[(60.0, 50.0), (140.0, 50.0)]);
    p.texture = TextureParams { enabled: true, density: 1.0, per_stroke: true, ..TextureParams::default() };
    let mut tx = canvas_buf([0; 4]);
    run(&p, &mut tx, [0, 0, 0, 255], &[(60.0, 50.0), (140.0, 50.0)]);
    let vals: Vec<u8> = (80..120).map(|x| px(&tx, x, 50)[3]).collect();
    let (mn, mx) = (*vals.iter().min().unwrap(), *vals.iter().max().unwrap());
    assert!(mx - mn > 80, "sin variación ({mn}..{mx})");
    assert!(vals.iter().all(|&v| v == 255) == false);
    assert_eq!(px(&flat, 100, 50)[3], 255);
}

#[test]
fn presets_roundtrip_serde() {
    for pr in crate::brush::BrushPreset::ALL {
        let p = presets::params_for(pr);
        let j = serde_json::to_string(&p).unwrap();
        let q: BrushParams = serde_json::from_str(&j).unwrap();
        assert_eq!(p, q);
    }
}

#[test]
fn pens_have_no_initial_taper() {
    use crate::brush::BrushPreset as P;
    let pens = [
        (P::GPen, 0.3),
        (P::MaruPen, 0.3),
        (P::TexturedPen, 0.3),
        (P::Calligraphy, 0.3),
        (P::RealGPen, 0.25),
        (P::NibPen, 0.2),
        (P::RoughPen, 0.3),
    ];
    for (pr, taper_min) in pens {
        let p = presets::params_for(pr);
        assert_eq!(p.taper_start, 0.0, "{pr:?}");
        // Se conserva para cuando el usuario active el afinado.
        assert_eq!(p.taper_min, taper_min, "{pr:?}");
    }
}

#[test]
fn symmetric_lane_paints_mirror() {
    let p = BrushParams { size: 10.0, ..BrushParams::default() };
    let mut buf = canvas_buf([0; 4]);
    let mut c = FlatCanvas { buf: &mut buf, w: W, h: H };
    let mut e = StrokeEngine::new();
    e.begin(&mut c, &p, [0, 0, 0, 255], false, pos2(20.0, 20.0), 1.0);
    let (i, _) = e.add_lane(&mut c, pos2(20.0, 80.0), 1.0);
    e.move_to(&mut c, pos2(100.0, 20.0), 1.0);
    e.move_lane(&mut c, i, pos2(100.0, 80.0), 1.0);
    e.finish(&mut c);
    assert!(px(&buf, 60, 20)[3] > 200 && px(&buf, 60, 80)[3] > 200);
}
