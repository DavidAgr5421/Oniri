//! Capas de texto editables.
//!
//! Una capa de texto es una `Layer` con `text: Some(TextData)`. Sus píxeles viven en la
//! superficie estática y se REGENERAN desde `TextData` cada vez que este cambia, de modo que el
//! compositor no necesita saber nada de texto. "Rasterizar" = quitar `TextData` (los píxeles se
//! conservan).
//!
//! # Pila tipográfica (solo Rust, ligera)
//! * `ab_glyph`: lectura de fuentes TrueType/OpenType (contornos, avances, kerning de la tabla
//!   `kern`). Es la misma que usa `egui`, así que ya estaba compilada.
//! * `ab_glyph_rasterizer`: rasterizador de cobertura analítica; permite dibujar los contornos
//!   YA transformados (rotación para texto circular, escala H/V, cursiva sintética), algo que
//!   `ab_glyph::outline_glyph` no admite.
//! * `ttf-parser` (ya dependencia de `ab_glyph`): tabla `name` para descubrir familias y estilos
//!   de las fuentes del sistema sin cargar `font-kit` (pesado). Se mapean con `memmap2`.
//! No hay modelado complejo (rustybuzz): ligaduras y escrituras con formas contextuales no se
//! aplican; el kerning GPOS tampoco (solo `kern`).
//!
//! # Modelo
//! La posición `(x, y)` es la esquina superior izquierda de la caja del texto en horizontal, la
//! esquina superior izquierda del bloque de columnas en vertical, y el centro-arriba del círculo
//! en texto circular (el centro del círculo queda `circular_radius` px debajo).

use super::*;
use ab_glyph::{Font, FontVec, GlyphId, OutlineCurve};
use ab_glyph_rasterizer::{point, Point, Rasterizer};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::f32::consts::FRAC_PI_2;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Inclinación de la cursiva sintética (tangente del ángulo).
const SHEAR: f32 = 0.21;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Parámetros de una capa de texto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextData {
    pub text: String,
    pub family: String,
    /// Tamaño del em en píxeles de documento.
    pub size: f32,
    pub color: [u8; 4],
    /// Interlineado (1.2 = 120 %).
    pub line_spacing: f32,
    pub align: TextAlign,
    pub bold: bool,
    pub italic: bool,
    /// Escritura vertical: caracteres de arriba abajo, columnas de derecha a izquierda.
    pub vertical: bool,
    /// Grosor del borde (px); 0 = sin borde.
    pub outline_width: f32,
    pub outline_color: [u8; 4],
    /// Color de la caja de fondo, si hay.
    pub background: Option<[u8; 4]>,
    /// Proporción horizontal / vertical (1.0 = 100 %).
    pub h_scale: f32,
    pub v_scale: f32,
    pub x: f32,
    pub y: f32,
    /// Radio del texto circular (px); 0 = texto recto.
    pub circular_radius: f32,
}

impl Default for TextData {
    fn default() -> Self {
        Self {
            text: String::new(),
            family: "Arial".into(),
            size: 30.0,
            color: [0, 0, 0, 255],
            line_spacing: 1.2,
            align: TextAlign::Left,
            bold: false,
            italic: false,
            vertical: false,
            outline_width: 0.0,
            outline_color: [255, 255, 255, 255],
            background: None,
            h_scale: 1.0,
            v_scale: 1.0,
            x: 0.0,
            y: 0.0,
            circular_radius: 0.0,
        }
    }
}

// ---------------------------------------------------------------------------
// Fuentes del sistema
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub enum FontSrc {
    File(PathBuf, u32),
    /// Fuente integrada en egui (clave de `FontDefinitions::default().font_data`).
    Embedded(&'static str),
}

#[derive(Clone, Debug)]
pub struct FontFace {
    pub src: FontSrc,
    weight: u16,
}

/// Familia con hasta cuatro caras: índice = `negrita as usize + 2 * cursiva as usize`.
#[derive(Clone, Debug)]
pub struct FontFamilyInfo {
    pub name: String,
    pub faces: [Option<FontFace>; 4],
}

impl FontFamilyInfo {
    pub fn has_bold(&self) -> bool {
        self.faces[1].is_some() || self.faces[3].is_some()
    }
    pub fn has_italic(&self) -> bool {
        self.faces[2].is_some() || self.faces[3].is_some()
    }
}

static FAMILIES: OnceLock<Vec<FontFamilyInfo>> = OnceLock::new();

/// Familias disponibles (ordenadas). Bloquea la primera vez mientras escanea el disco.
pub fn font_families() -> &'static [FontFamilyInfo] {
    FAMILIES.get_or_init(scan_fonts)
}

/// Igual que [`font_families`] pero sin bloquear: `None` mientras el escaneo no ha terminado.
pub fn font_families_ready() -> Option<&'static [FontFamilyInfo]> {
    FAMILIES.get().map(|v| v.as_slice())
}

/// Lanza el escaneo en segundo plano (idempotente).
pub fn prefetch_fonts() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_ok() {
        std::thread::spawn(|| {
            font_families();
        });
    }
}

fn font_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        let win = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        v.push(Path::new(&win).join("Fonts"));
        if let Ok(l) = std::env::var("LOCALAPPDATA") {
            v.push(Path::new(&l).join("Microsoft").join("Windows").join("Fonts"));
        }
    } else {
        v.push("/System/Library/Fonts".into());
        v.push("/Library/Fonts".into());
        v.push("/usr/share/fonts".into());
        if let Ok(h) = std::env::var("HOME") {
            v.push(Path::new(&h).join(".fonts"));
            v.push(Path::new(&h).join(".local/share/fonts"));
            v.push(Path::new(&h).join("Library/Fonts"));
        }
    }
    v
}

fn walk_fonts(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth < 3 {
                walk_fonts(&p, depth + 1, out);
            }
        } else if p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc" | "otc"))
        {
            out.push(p);
        }
    }
}

fn name_string(face: &ttf_parser::Face, ids: &[u16]) -> Option<String> {
    for &id in ids {
        let s = face
            .names()
            .into_iter()
            .filter(|n| n.name_id == id && n.is_unicode())
            .filter_map(|n| n.to_string())
            .find(|s| !s.trim().is_empty());
        if s.is_some() {
            return s;
        }
    }
    None
}

fn consider(map: &mut BTreeMap<String, FontFamilyInfo>, name: String, slot: usize, face: FontFace) {
    let target = if slot & 1 == 1 { 700i32 } else { 400 };
    let entry = map.entry(name.to_lowercase()).or_insert_with(|| FontFamilyInfo { name, faces: [None, None, None, None] });
    let better = match &entry.faces[slot] {
        None => true,
        Some(old) => (face.weight as i32 - target).abs() < (old.weight as i32 - target).abs(),
    };
    if better {
        entry.faces[slot] = Some(face);
    }
}

fn scan_fonts() -> Vec<FontFamilyInfo> {
    let mut files = Vec::new();
    for d in font_dirs() {
        walk_fonts(&d, 0, &mut files);
    }
    let mut map: BTreeMap<String, FontFamilyInfo> = BTreeMap::new();
    for path in files {
        let Ok(file) = std::fs::File::open(&path) else { continue };
        // SAFETY: solo lectura; si otro proceso trunca la fuente durante el escaneo es un riesgo
        // aceptado (ocurre igual con cualquier lector de fuentes mapeadas).
        let Ok(mm) = (unsafe { memmap2::Mmap::map(&file) }) else { continue };
        let n = ttf_parser::fonts_in_collection(&mm).unwrap_or(1);
        for i in 0..n {
            let Ok(face) = ttf_parser::Face::parse(&mm, i) else { continue };
            let Some(family) = name_string(&face, &[16, 1]) else { continue };
            let slot = face.is_bold() as usize + 2 * (face.is_italic() || face.is_oblique()) as usize;
            let weight = face.weight().to_number();
            consider(&mut map, family, slot, FontFace { src: FontSrc::File(path.clone(), i), weight });
        }
    }
    consider(&mut map, "Ubuntu".into(), 0, FontFace { src: FontSrc::Embedded("Ubuntu-Light"), weight: 400 });
    consider(&mut map, "Hack".into(), 0, FontFace { src: FontSrc::Embedded("Hack"), weight: 400 });
    map.into_values().collect()
}

fn load_face(face: &FontFace) -> Option<Arc<FontVec>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<FontVec>>>> = OnceLock::new();
    let key = match &face.src {
        FontSrc::File(p, i) => format!("{}#{i}", p.display()),
        FontSrc::Embedded(k) => format!("emb:{k}"),
    };
    let cache = CACHE.get_or_init(Default::default);
    if let Some(f) = cache.lock().ok()?.get(&key) {
        return Some(f.clone());
    }
    let font = match &face.src {
        FontSrc::File(p, i) => FontVec::try_from_vec_and_index(std::fs::read(p).ok()?, *i).ok()?,
        FontSrc::Embedded(k) => {
            let defs = egui::FontDefinitions::default();
            FontVec::try_from_vec(defs.font_data.get(*k)?.font.to_vec()).ok()?
        }
    };
    let font = Arc::new(font);
    cache.lock().ok()?.insert(key, font.clone());
    Some(font)
}

/// Fuentes resueltas para un texto: la principal y, detrás, la de respaldo.
pub struct FontSet {
    fonts: Vec<Arc<FontVec>>,
    synth_bold: bool,
    synth_italic: bool,
}

/// Resuelve `family` (insensible a mayúsculas) con el estilo pedido. Si falta la cara exacta se
/// elige la más cercana y se sintetiza lo que falte (cursiva por inclinación, negrita por engrosado).
pub fn resolve_fonts(family: &str, bold: bool, italic: bool) -> Option<FontSet> {
    let fams = font_families();
    let find = |n: &str| fams.iter().find(|f| f.name.eq_ignore_ascii_case(n));
    let fam = find(family).or_else(|| find("Arial")).or_else(|| find("Segoe UI")).or_else(|| find("Ubuntu"))?;
    let (slot, _) = (0..4usize)
        .filter(|s| fam.faces[*s].is_some())
        .map(|s| (s, (bold != (s & 1 == 1)) as u32 * 2 + (italic != (s >> 1 == 1)) as u32 * 2))
        .min_by_key(|(_, c)| *c)?;
    let primary = load_face(fam.faces[slot].as_ref()?)?;
    let mut fonts = vec![primary];
    if let Some(fb) = find("Ubuntu").and_then(|f| f.faces[0].as_ref()).and_then(load_face) {
        if !Arc::ptr_eq(&fb, &fonts[0]) {
            fonts.push(fb);
        }
    }
    Some(FontSet { fonts, synth_bold: bold && slot & 1 == 0, synth_italic: italic && slot >> 1 == 0 })
}

impl FontSet {
    fn pick(&self, c: char) -> (usize, GlyphId) {
        for (i, f) in self.fonts.iter().enumerate() {
            let id = f.glyph_id(c);
            if id.0 != 0 {
                return (i, id);
            }
        }
        (0, GlyphId(0))
    }
}

fn upem(f: &FontVec) -> f32 {
    f.units_per_em().unwrap_or(1000.0).max(1.0)
}

// ---------------------------------------------------------------------------
// Composición del texto (layout)
// ---------------------------------------------------------------------------

/// Glifo colocado: `origin` es el inicio de su línea base y `angle` el giro (radianes) alrededor de él.
#[derive(Clone, Debug)]
pub struct PlacedGlyph {
    pub ch: char,
    pub font: usize,
    pub id: u16,
    pub origin: [f32; 2],
    pub angle: f32,
    /// Avance horizontal del glifo (px, con proporción H aplicada).
    pub adv: f32,
    /// Píxeles por unidad de fuente, ya con proporciones H / V.
    pub sx: f32,
    pub sy: f32,
}

#[derive(Clone, Debug, Default)]
pub struct TextLayout {
    pub glyphs: Vec<PlacedGlyph>,
    /// Caja del texto (avances y alturas de línea) `[x0, y0, x1, y1]` en px de documento.
    pub bounds: [f32; 4],
    /// Caja ajustada a los contornos (None si no hay tinta).
    pub ink: Option<[f32; 4]>,
}

struct Item {
    ch: char,
    font: usize,
    id: GlyphId,
    adv: f32,
    /// Posición del glifo a lo largo de la línea (px, con kerning).
    x: f32,
}

fn measure(fs: &FontSet, line: &str, size: f32, hs: f32, kern: bool) -> (Vec<Item>, f32) {
    let mut items = Vec::new();
    let mut pen = 0.0f32;
    let mut prev: Option<(usize, GlyphId)> = None;
    for ch in line.chars() {
        let (fi, id) = fs.pick(ch);
        let f = &fs.fonts[fi];
        let k = size / upem(f) * hs;
        if kern {
            if let Some((pf, pid)) = prev {
                if pf == fi {
                    pen += f.kern_unscaled(pid, id) * k;
                }
            }
        }
        let adv = f.h_advance_unscaled(id) * k;
        items.push(Item { ch, font: fi, id, adv, x: pen });
        pen += adv;
        prev = Some((fi, id));
    }
    (items, pen)
}

/// Transformación de un glifo: unidades de fuente → documento.
#[derive(Clone, Copy)]
struct Xf {
    ox: f32,
    oy: f32,
    cos: f32,
    sin: f32,
    sx: f32,
    sy: f32,
    shear: f32,
}

impl Xf {
    fn new(g: &PlacedGlyph, synth_italic: bool) -> Self {
        Self {
            ox: g.origin[0],
            oy: g.origin[1],
            cos: g.angle.cos(),
            sin: g.angle.sin(),
            sx: g.sx,
            sy: g.sy,
            shear: if synth_italic { SHEAR * g.sy } else { 0.0 },
        }
    }
    fn apply(&self, p: Point) -> Point {
        let lx = p.x * self.sx + p.y * self.shear;
        let ly = -p.y * self.sy;
        point(self.ox + lx * self.cos - ly * self.sin, self.oy + lx * self.sin + ly * self.cos)
    }
}

/// Compone el texto según `td` (no rasteriza).
pub fn layout(td: &TextData, fs: &FontSet) -> TextLayout {
    let hs = td.h_scale.clamp(0.1, 5.0);
    let vs = td.v_scale.clamp(0.1, 5.0);
    let size = td.size.clamp(1.0, 4000.0);
    let text = td.text.replace('\r', "").replace('\t', "    ");
    let lines: Vec<&str> = text.split('\n').collect();
    let f0 = &fs.fonts[0];
    let k0 = size / upem(f0);
    let asc = f0.ascent_unscaled() * k0 * vs;
    let desc = -f0.descent_unscaled() * k0 * vs;
    let spacing = td.line_spacing.clamp(0.1, 10.0);
    let (x, y) = (td.x, td.y);
    let mut glyphs: Vec<PlacedGlyph> = Vec::new();
    let mk = |it: &Item, origin: [f32; 2], angle: f32| {
        let k = size / upem(&fs.fonts[it.font]);
        PlacedGlyph { ch: it.ch, font: it.font, id: it.id.0, origin, angle, adv: it.adv, sx: k * hs, sy: k * vs }
    };
    let bounds;
    if td.circular_radius > 0.0 {
        let r = td.circular_radius.max(1.0);
        let pitch = size * spacing * vs;
        let c = [x, y + asc + r];
        let mut min = [f32::MAX; 2];
        let mut max = [f32::MIN; 2];
        for (li, line) in lines.iter().enumerate() {
            let ri = (r - li as f32 * pitch).max(1.0);
            let (items, w) = measure(fs, line, size, hs, true);
            let span = w / ri;
            let start = match td.align {
                TextAlign::Left => -FRAC_PI_2,
                TextAlign::Center => -FRAC_PI_2 - span / 2.0,
                TextAlign::Right => -FRAC_PI_2 - span,
            };
            for it in &items {
                let th = start + (it.x + it.adv / 2.0) / ri;
                let (px, py) = (c[0] + ri * th.cos(), c[1] + ri * th.sin());
                let phi = th + FRAC_PI_2;
                let o = [px - it.adv / 2.0 * phi.cos(), py - it.adv / 2.0 * phi.sin()];
                min = [min[0].min(px), min[1].min(py)];
                max = [max[0].max(px), max[1].max(py)];
                glyphs.push(mk(it, o, phi));
            }
        }
        bounds = if min[0] <= max[0] { [min[0] - size, min[1] - size, max[0] + size, max[1] + size] } else { [x, y, x, y] };
    } else if td.vertical {
        let cell = size * vs;
        let pitch = size * spacing * hs;
        let cols: Vec<Vec<Item>> = lines.iter().map(|l| measure(fs, l, size, hs, false).0).collect();
        let big_w = cols.len() as f32 * pitch;
        let big_h = cols.iter().map(|c| c.len()).max().unwrap_or(0) as f32 * cell;
        for (li, col) in cols.iter().enumerate() {
            let colh = col.len() as f32 * cell;
            let off = match td.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (big_h - colh) / 2.0,
                TextAlign::Right => big_h - colh,
            };
            let cx = x + big_w - pitch * (li as f32 + 0.5);
            for (i, it) in col.iter().enumerate() {
                glyphs.push(mk(it, [cx - it.adv / 2.0, y + off + i as f32 * cell + asc], 0.0));
            }
        }
        bounds = [x, y, x + big_w, y + big_h];
    } else {
        let pitch = size * spacing * vs;
        let meas: Vec<(Vec<Item>, f32)> = lines.iter().map(|l| measure(fs, l, size, hs, true)).collect();
        let maxw = meas.iter().map(|m| m.1).fold(0.0f32, f32::max);
        for (li, (items, w)) in meas.iter().enumerate() {
            let dx = match td.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (maxw - w) / 2.0,
                TextAlign::Right => maxw - w,
            };
            let by = y + asc + li as f32 * pitch;
            for it in items {
                glyphs.push(mk(it, [x + dx + it.x, by], 0.0));
            }
        }
        bounds = [x, y, x + maxw, y + asc + desc + (lines.len() - 1) as f32 * pitch];
    }
    // Caja ajustada a los contornos.
    let mut ink: Option<[f32; 4]> = None;
    for g in &glyphs {
        let Some(o) = fs.fonts[g.font].outline(GlyphId(g.id)) else { continue };
        let xf = Xf::new(g, fs.synth_italic);
        for c in [point(o.bounds.min.x, o.bounds.min.y), point(o.bounds.max.x, o.bounds.min.y), point(o.bounds.max.x, o.bounds.max.y), point(o.bounds.min.x, o.bounds.max.y)] {
            let p = xf.apply(c);
            ink = Some(match ink {
                None => [p.x, p.y, p.x, p.y],
                Some(b) => [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)],
            });
        }
    }
    TextLayout { glyphs, bounds, ink }
}

// ---------------------------------------------------------------------------
// Rasterizado
// ---------------------------------------------------------------------------

/// Margen (px) que se añade alrededor de la tinta: borde, negrita sintética y antialias.
fn ink_margin(td: &TextData, fs: &FontSet) -> f32 {
    td.outline_width.max(0.0).ceil() + if fs.synth_bold { (td.size / 40.0).ceil() } else { 0.0 } + 3.0
}

/// Rectángulo de píxeles (recortado al documento) que ocupa el texto renderizado.
fn pixel_rect(td: &TextData, fs: &FontSet, lay: &TextLayout, w: u32, h: u32) -> Option<Rect> {
    let m = ink_margin(td, fs);
    let mut r: Option<[f32; 4]> = lay.ink.map(|b| [b[0] - m, b[1] - m, b[2] + m, b[3] + m]);
    if td.background.is_some() && !lay.glyphs.is_empty() {
        let pad = bg_pad(td);
        let b = [lay.bounds[0] - pad, lay.bounds[1] - pad, lay.bounds[2] + pad, lay.bounds[3] + pad];
        r = Some(match r {
            None => b,
            Some(a) => [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])],
        });
    }
    let r = r?;
    let x0 = r[0].floor().max(0.0) as i64;
    let y0 = r[1].floor().max(0.0) as i64;
    let x1 = (r[2].ceil() as i64).min(w as i64);
    let y1 = (r[3].ceil() as i64).min(h as i64);
    (x1 > x0 && y1 > y0).then(|| [x0 as u32, y0 as u32, x1 as u32, y1 as u32])
}

fn bg_pad(td: &TextData) -> f32 {
    td.size * 0.15
}

/// Rectángulo de píxeles que ocupa `td` en un documento `w`×`h` (para marcar zonas sucias).
pub fn text_pixel_rect(td: &TextData, w: u32, h: u32) -> Option<Rect> {
    let fs = resolve_fonts(&td.family, td.bold, td.italic)?;
    let lay = layout(td, &fs);
    pixel_rect(td, &fs, &lay, w, h)
}

/// Caja del texto `[x0, y0, x1, y1]` en px de documento (para dibujar el marco de edición).
pub fn text_bounds(td: &TextData) -> Option<[f32; 4]> {
    let fs = resolve_fonts(&td.family, td.bold, td.italic)?;
    Some(layout(td, &fs).bounds)
}

/// Dilatación por disco de radio `r` (máximo local) de una máscara de cobertura.
fn dilate(src: &[f32], w: usize, h: usize, r: f32) -> Vec<f32> {
    if r <= 0.0 {
        return src.to_vec();
    }
    let ri = r.ceil() as i32;
    let mut out = src.to_vec();
    let mut cache: HashMap<i32, Vec<f32>> = HashMap::new();
    for dy in -ri..=ri {
        let d2 = (dy * dy) as f32;
        if d2 > r * r {
            continue;
        }
        let hw = (r * r - d2).sqrt().floor() as i32;
        let hm = cache.entry(hw).or_insert_with(|| {
            let mut m = src.to_vec();
            for y in 0..h {
                let row = &src[y * w..(y + 1) * w];
                for x in 0..w {
                    let (a, b) = ((x as i32 - hw).max(0) as usize, (x as i32 + hw).min(w as i32 - 1) as usize);
                    let mut v = 0.0f32;
                    for s in &row[a..=b] {
                        v = v.max(*s);
                    }
                    m[y * w + x] = v;
                }
            }
            m
        });
        for y in 0..h as i32 {
            let sy = y + dy;
            if sy < 0 || sy >= h as i32 {
                continue;
            }
            let (dst, srow) = (&mut out[y as usize * w..(y as usize + 1) * w], &hm[sy as usize * w..(sy as usize + 1) * w]);
            for (d, s) in dst.iter_mut().zip(srow) {
                if *s > *d {
                    *d = *s;
                }
            }
        }
    }
    out
}

/// Dibuja el texto en una superficie del tamaño del documento. Devuelve la superficie y el
/// rectángulo de píxeles ocupado (`None` si no hay nada que dibujar).
pub fn render_text(td: &TextData, w: u32, h: u32) -> (TiledSurface, Option<Rect>) {
    let mut surf = TiledSurface::new(w, h);
    let Some(fs) = resolve_fonts(&td.family, td.bold, td.italic) else { return (surf, None) };
    let lay = layout(td, &fs);
    let Some(rect) = pixel_rect(td, &fs, &lay, w, h) else { return (surf, None) };
    let (bx0, by0) = (rect[0] as i32, rect[1] as i32);
    let (bw, bh) = ((rect[2] - rect[0]) as usize, (rect[3] - rect[1]) as usize);
    let mut mask = vec![0.0f32; bw * bh];
    for g in &lay.glyphs {
        let font = &fs.fonts[g.font];
        let Some(o) = font.outline(GlyphId(g.id)) else { continue };
        let xf = Xf::new(g, fs.synth_italic);
        let (mut mn, mut mx) = ([f32::MAX; 2], [f32::MIN; 2]);
        for c in [point(o.bounds.min.x, o.bounds.min.y), point(o.bounds.max.x, o.bounds.min.y), point(o.bounds.max.x, o.bounds.max.y), point(o.bounds.min.x, o.bounds.max.y)] {
            let p = xf.apply(c);
            mn = [mn[0].min(p.x), mn[1].min(p.y)];
            mx = [mx[0].max(p.x), mx[1].max(p.y)];
        }
        let rx0 = (mn[0].floor() as i32 - 1).max(bx0);
        let ry0 = (mn[1].floor() as i32 - 1).max(by0);
        let rx1 = (mx[0].ceil() as i32 + 1).min(bx0 + bw as i32);
        let ry1 = (mx[1].ceil() as i32 + 1).min(by0 + bh as i32);
        if rx1 <= rx0 || ry1 <= ry0 {
            continue;
        }
        let (ox, oy) = (rx0 as f32, ry0 as f32);
        let sh = |p: Point| {
            let q = xf.apply(p);
            point(q.x - ox, q.y - oy)
        };
        let mut ras = Rasterizer::new((rx1 - rx0) as usize, (ry1 - ry0) as usize);
        for c in &o.curves {
            match *c {
                OutlineCurve::Line(a, b) => ras.draw_line(sh(a), sh(b)),
                OutlineCurve::Quad(a, b, c) => ras.draw_quad(sh(a), sh(b), sh(c)),
                OutlineCurve::Cubic(a, b, c, d) => ras.draw_cubic(sh(a), sh(b), sh(c), sh(d)),
            }
        }
        ras.for_each_pixel_2d(|px, py, cov| {
            let i = (ry0 - by0 + py as i32) as usize * bw + (rx0 - bx0 + px as i32) as usize;
            let c = cov.clamp(0.0, 1.0);
            mask[i] = mask[i] + c - mask[i] * c;
        });
    }
    if fs.synth_bold {
        mask = dilate(&mask, bw, bh, td.size / 40.0);
    }
    let outline = (td.outline_width > 0.0).then(|| dilate(&mask, bw, bh, td.outline_width));
    // Composición en flotante premultiplicado: fondo → borde → relleno.
    let (bg_x0, bg_y0, bg_x1, bg_y1) = {
        let pad = bg_pad(td);
        (lay.bounds[0] - pad, lay.bounds[1] - pad, lay.bounds[2] + pad, lay.bounds[3] + pad)
    };
    let mut buf = vec![0u8; bw * bh * 4];
    let over = |acc: &mut [f32; 4], c: [u8; 4], cov: f32| {
        let sa = c[3] as f32 / 255.0 * cov;
        if sa <= 0.0 {
            return;
        }
        for k in 0..3 {
            acc[k] = c[k] as f32 / 255.0 * sa + acc[k] * (1.0 - sa);
        }
        acc[3] = sa + acc[3] * (1.0 - sa);
    };
    for y in 0..bh {
        for x in 0..bw {
            let i = y * bw + x;
            let mut acc = [0.0f32; 4];
            if let Some(bg) = td.background {
                let (fx, fy) = ((bx0 + x as i32) as f32 + 0.5, (by0 + y as i32) as f32 + 0.5);
                if fx >= bg_x0 && fx <= bg_x1 && fy >= bg_y0 && fy <= bg_y1 {
                    over(&mut acc, bg, 1.0);
                }
            }
            if let Some(o) = &outline {
                over(&mut acc, td.outline_color, o[i]);
            }
            over(&mut acc, td.color, mask[i]);
            if acc[3] > 0.0 {
                let a = acc[3];
                buf[i * 4] = (acc[0] / a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                buf[i * 4 + 1] = (acc[1] / a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                buf[i * 4 + 2] = (acc[2] / a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                buf[i * 4 + 3] = (a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
    // Volcado a teselas.
    for t in 0..surf.tile_count() {
        let tr = surf.tile_rect(t);
        let (x0, y0, x1, y1) = (tr[0].max(rect[0]), tr[1].max(rect[1]), tr[2].min(rect[2]), tr[3].min(rect[3]));
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let mut any = false;
        for y in y0..y1 {
            let si = (((y - rect[1]) as usize) * bw + (x0 - rect[0]) as usize) * 4;
            let n = (x1 - x0) as usize * 4;
            if buf[si..si + n].chunks_exact(4).any(|p| p[3] != 0) {
                any = true;
                break;
            }
        }
        if !any {
            continue;
        }
        let tile = surf.tile_mut_or_create(t);
        for y in y0..y1 {
            let si = (((y - rect[1]) as usize) * bw + (x0 - rect[0]) as usize) * 4;
            let di = (((y - tr[1]) * TILE + (x0 - tr[0])) * 4) as usize;
            let n = (x1 - x0) as usize * 4;
            tile[di..di + n].copy_from_slice(&buf[si..si + n]);
        }
    }
    (surf, Some(rect))
}

// ---------------------------------------------------------------------------
// Operaciones del documento
// ---------------------------------------------------------------------------

fn auto_name(td: &TextData) -> String {
    let first: String = td.text.lines().next().unwrap_or("").chars().take(24).collect();
    if first.trim().is_empty() {
        "Texto".into()
    } else {
        format!("Texto: {}", first.trim())
    }
}

impl Document {
    fn text_index(&self, id: u32) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    /// Datos de texto de la capa `idx`, si es de texto.
    pub fn layer_text(&self, idx: usize) -> Option<&TextData> {
        self.layers.get(idx).and_then(|l| l.text.as_ref())
    }

    /// Estado actual (texto + superficie) para poder deshacer una edición después.
    pub fn text_snapshot(&self, id: u32) -> Option<(TextData, Option<TiledSurface>)> {
        let l = &self.layers[self.text_index(id)?];
        Some((l.text.clone()?, l.static_surf.clone()))
    }

    /// Regenera los píxeles de la capa `id` desde `td` (sin historial). Marca solo la zona
    /// afectada (la antigua y la nueva).
    pub fn text_apply(&mut self, id: u32, td: &TextData) -> bool {
        let Some(idx) = self.text_index(id) else { return false };
        let (w, h) = (self.width, self.height);
        let old = self.layers[idx].text.as_ref().and_then(|t| text_pixel_rect(t, w, h));
        let (surf, rect) = render_text(td, w, h);
        let l = &mut self.layers[idx];
        if l.name.starts_with("Texto") {
            l.name = auto_name(td);
        }
        l.static_surf = Some(surf);
        l.text = Some(td.clone());
        match (old, rect) {
            (None, None) => {}
            (a, b) => {
                let u = match (a, b) {
                    (Some(a), Some(b)) => rect_union(Some(a), b),
                    (Some(r), None) | (None, Some(r)) => r,
                    _ => unreachable!(),
                };
                self.mark_dirty(u);
            }
        }
        true
    }

    /// Crea una capa de texto (sin historial: usar `text_commit_new` al terminar la edición).
    pub fn text_new_layer(&mut self, td: &TextData) -> u32 {
        let id = self.alloc_id();
        let mut layer = Layer::new(id, "Texto", false);
        let (index, parent) = self.new_layer_slot();
        layer.parent = parent;
        self.layers.insert(index, layer);
        self.active = index;
        self.text_apply(id, td);
        self.mark_all_dirty();
        id
    }

    /// Registra en el historial la creación de la capa de texto `id`.
    pub fn text_commit_new(&mut self, id: u32) {
        if let Some(index) = self.text_index(id) {
            self.push_history(HistoryEntry::LayerAdded { index, layer: None });
        }
    }

    /// Registra la edición de una capa de texto; `before_*` es el estado previo (de `text_snapshot`).
    pub fn text_commit_edit(&mut self, id: u32, before_text: TextData, before_surf: Option<TiledSurface>) {
        if self.text_index(id).is_some() {
            self.push_history(HistoryEntry::TextSwap { layer_id: id, text: Some(before_text), surf: Some(before_surf) });
        }
    }

    /// Elimina una capa de texto recién creada y aún sin historial (texto vaciado).
    pub fn text_remove_silent(&mut self, id: u32) {
        if let Some(idx) = self.text_index(id) {
            self.layers.remove(idx);
            self.active = self.active.min(self.layers.len().saturating_sub(1));
            self.mark_all_dirty();
        }
    }

    /// Capa de texto visible bajo el punto del documento `(x, y)` (la más alta primero).
    pub fn text_layer_at(&self, x: f32, y: f32) -> Option<usize> {
        for (i, l) in self.layers.iter().enumerate().rev() {
            let Some(td) = &l.text else { continue };
            if !l.visible || td.text.is_empty() {
                continue;
            }
            let Some(fs) = resolve_fonts(&td.family, td.bold, td.italic) else { continue };
            let b = layout(td, &fs).bounds;
            let pad = (td.size * 0.1).max(2.0);
            if x >= b[0] - pad && x <= b[2] + pad && y >= b[1] - pad && y <= b[3] + pad {
                return Some(i);
            }
        }
        None
    }

    /// Rasteriza la capa de texto `idx`: conserva los píxeles y descarta `TextData` (deshacible).
    pub fn rasterize_text_layer(&mut self, idx: usize) -> Result<(), &'static str> {
        let Some(l) = self.layers.get_mut(idx) else { return Err("No hay capa") };
        let Some(td) = l.text.take() else { return Err("La capa no es de texto") };
        let id = l.id;
        self.push_history(HistoryEntry::TextSwap { layer_id: id, text: Some(td), surf: None });
        Ok(())
    }

    pub(super) fn apply_text_swap(&mut self, layer_id: u32, mut text: Option<TextData>, mut surf: Option<Option<TiledSurface>>) -> HistoryEntry {
        if let Some(idx) = self.text_index(layer_id) {
            let l = &mut self.layers[idx];
            std::mem::swap(&mut l.text, &mut text);
            if let Some(s) = surf.as_mut() {
                std::mem::swap(&mut l.static_surf, s);
            }
            if let Some(t) = &l.text {
                if l.name.starts_with("Texto") {
                    l.name = auto_name(t);
                }
            }
            self.active = idx;
            self.mark_all_dirty();
        }
        HistoryEntry::TextSwap { layer_id, text, surf }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn td(text: &str) -> TextData {
        // "Ubuntu" va integrada en egui: los tests no dependen de las fuentes del sistema.
        TextData { text: text.into(), family: "Ubuntu".into(), x: 40.0, y: 30.0, ..TextData::default() }
    }

    fn alpha_bbox(s: &TiledSurface) -> Option<[u32; 4]> {
        let mut b: Option<[u32; 4]> = None;
        for y in 0..s.h {
            for x in 0..s.w {
                if s.pixel(x, y)[3] > 0 {
                    b = Some(match b {
                        None => [x, y, x + 1, y + 1],
                        Some(b) => [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)],
                    });
                }
            }
        }
        b
    }

    #[test]
    fn hola_renders_inside_expected_bbox() {
        let t = td("Hola");
        let (s, rect) = render_text(&t, 400, 200);
        let rect = rect.expect("hay tinta");
        let bb = alpha_bbox(&s).expect("alfa no vacío");
        assert!(bb[0] >= rect[0] && bb[1] >= rect[1] && bb[2] <= rect[2] && bb[3] <= rect[3]);
        // Empieza cerca de x=40 y de y=30 y mide algo razonable para 30 px.
        assert!(bb[0] >= 38 && bb[0] <= 50, "{bb:?}");
        assert!(bb[1] >= 30 && bb[1] <= 45, "{bb:?}");
        assert!(bb[2] - bb[0] > 40 && bb[2] - bb[0] < 120, "{bb:?}");
        assert!(bb[3] - bb[1] > 15 && bb[3] - bb[1] < 45, "{bb:?}");
        let px = (0..s.w).flat_map(|x| (0..s.h).map(move |y| (x, y))).find(|&(x, y)| s.pixel(x, y)[3] == 255).map(|(x, y)| s.pixel(x, y));
        assert_eq!(px.map(|p| [p[0], p[1], p[2]]), Some([0, 0, 0]));
    }

    #[test]
    fn size_changes_bbox() {
        let a = alpha_bbox(&render_text(&td("Hola"), 600, 300).0).unwrap();
        let mut big = td("Hola");
        big.size = 60.0;
        let b = alpha_bbox(&render_text(&big, 600, 300).0).unwrap();
        assert!((b[2] - b[0]) as f32 > (a[2] - a[0]) as f32 * 1.7);
        assert!((b[3] - b[1]) as f32 > (a[3] - a[1]) as f32 * 1.7);
    }

    #[test]
    fn outline_and_background_grow_ink() {
        let plain = alpha_bbox(&render_text(&td("Hola"), 400, 200).0).unwrap();
        let mut o = td("Hola");
        o.outline_width = 4.0;
        let ob = alpha_bbox(&render_text(&o, 400, 200).0).unwrap();
        assert!(ob[0] + 3 <= plain[0] && ob[2] >= plain[2] + 3);
        let mut b = td("Hola");
        b.background = Some([255, 255, 0, 255]);
        let bb = alpha_bbox(&render_text(&b, 400, 200).0).unwrap();
        assert!(bb[0] < plain[0] && bb[2] > plain[2]);
    }

    #[test]
    fn vertical_layout_stacks_chars() {
        let fs = resolve_fonts("Ubuntu", false, false).unwrap();
        let mut t = td("ABC");
        t.vertical = true;
        let l = layout(&t, &fs);
        assert_eq!(l.glyphs.len(), 3);
        for w in l.glyphs.windows(2) {
            assert!((w[1].origin[1] - w[0].origin[1] - 30.0).abs() < 0.01, "paso = tamaño");
        }
        // Centros horizontales alineados en la misma columna.
        let cx: Vec<f32> = l.glyphs.iter().map(|g| g.origin[0] + g.adv / 2.0).collect();
        assert!(cx.iter().all(|c| (c - cx[0]).abs() < 0.01));
        // Dos columnas: la primera línea queda a la derecha.
        t.text = "AB\nCD".into();
        let l = layout(&t, &fs);
        assert!(l.glyphs[0].origin[0] > l.glyphs[2].origin[0]);
        let (s, _) = render_text(&t, 300, 300);
        assert!(alpha_bbox(&s).is_some());
    }

    #[test]
    fn circular_layout_follows_circle() {
        let fs = resolve_fonts("Ubuntu", false, false).unwrap();
        let mut t = td("Hola mundo");
        t.circular_radius = 100.0;
        t.align = TextAlign::Center;
        t.x = 200.0;
        t.y = 20.0;
        let l = layout(&t, &fs);
        let asc = fs.fonts[0].ascent_unscaled() * 30.0 / upem(&fs.fonts[0]);
        let c = [200.0, 20.0 + asc + 100.0];
        for g in &l.glyphs {
            let mid = [g.origin[0] + g.adv / 2.0 * g.angle.cos(), g.origin[1] + g.adv / 2.0 * g.angle.sin()];
            let d = ((mid[0] - c[0]).powi(2) + (mid[1] - c[1]).powi(2)).sqrt();
            assert!((d - 100.0).abs() < 0.5, "d={d}");
        }
        // Centrado arriba: el primero a la izquierda del eje, el último a la derecha, giros crecientes.
        let (a, z) = (&l.glyphs[0], l.glyphs.last().unwrap());
        assert!(a.origin[0] < 200.0 && z.origin[0] > 200.0, "{:?} {:?}", a, z);
        assert!(a.angle < 0.0 && z.angle > 0.0);
        let (s, _) = render_text(&t, 400, 300);
        assert!(alpha_bbox(&s).is_some());
    }

    #[test]
    fn undo_redo_text_edit_and_rasterize() {
        let mut doc = Document::new(400, 200);
        let id = doc.text_new_layer(&td("Hola"));
        doc.text_commit_new(id);
        let n = doc.layers.len();
        let (before_t, before_s) = doc.text_snapshot(id).unwrap();
        let mut t2 = before_t.clone();
        t2.text = "Hola mundo".into();
        doc.text_apply(id, &t2);
        doc.text_commit_edit(id, before_t.clone(), before_s);
        let idx = doc.text_index(id).unwrap();
        let wide = alpha_bbox(doc.layers[idx].static_surf.as_ref().unwrap()).unwrap();
        assert_eq!(doc.layer_text(idx).unwrap().text, "Hola mundo");
        assert!(doc.undo());
        let narrow = alpha_bbox(doc.layers[idx].static_surf.as_ref().unwrap()).unwrap();
        assert_eq!(doc.layer_text(idx).unwrap().text, "Hola");
        assert!(narrow[2] < wide[2]);
        assert!(doc.redo());
        assert_eq!(doc.layer_text(idx).unwrap().text, "Hola mundo");
        // Rasterizar: conserva píxeles, quita TextData, se deshace.
        let before = doc.layers[idx].static_surf.as_ref().unwrap().to_rgba();
        doc.rasterize_text_layer(idx).unwrap();
        assert!(doc.layer_text(idx).is_none());
        assert_eq!(doc.layers[idx].static_surf.as_ref().unwrap().to_rgba(), before);
        assert!(doc.undo());
        assert!(doc.layer_text(idx).is_some());
        // Deshacer la creación elimina la capa.
        assert!(doc.undo());
        assert!(doc.undo());
        assert_eq!(doc.layers.len(), n - 1);
    }

    #[test]
    fn hit_test_finds_text_layer() {
        let mut doc = Document::new(400, 200);
        let id = doc.text_new_layer(&td("Hola"));
        let idx = doc.text_index(id).unwrap();
        assert_eq!(doc.text_layer_at(50.0, 45.0), Some(idx));
        assert_eq!(doc.text_layer_at(390.0, 190.0), None);
    }

    #[test]
    fn save_load_roundtrip_keeps_text() {
        let mut doc = Document::new(300, 150);
        let mut t = td("Hola");
        t.outline_width = 2.0;
        t.align = TextAlign::Center;
        t.background = Some([1, 2, 3, 200]);
        let id = doc.text_new_layer(&t);
        doc.text_commit_new(id);
        let idx = doc.text_index(id).unwrap();
        let path = std::env::temp_dir().join(format!("oniri_text_{}.oniri", std::process::id()));
        crate::io::save_project(&path, &doc, 24, crate::document::FrameRange::new(1, 24)).unwrap();
        let (d2, ..) = crate::io::load_project(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(d2.layer_text(idx), Some(&t));
        assert_eq!(d2.layers[idx].static_surf.as_ref().unwrap().to_rgba(), doc.layers[idx].static_surf.as_ref().unwrap().to_rgba());
    }

    #[test]
    fn system_fonts_scan_is_sane() {
        let f = font_families();
        assert!(f.iter().any(|f| f.name == "Ubuntu"));
        assert!(f.windows(2).all(|w| w[0].name.to_lowercase() <= w[1].name.to_lowercase()));
    }
}
