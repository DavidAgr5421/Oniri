//! Metadatos del documento (tipo, resolución, modo de color y guías de página), límites de
//! tamaño del lienzo y constructor validado para "Archivo › Nuevo…".
//!
//! Las guías se guardan en PÍXELES de documento y nunca se pintan en las capas ni se exportan
//! (salvo el marco de salida de animación, que recorta la exportación). El modo de color es una
//! conversión NO destructiva de la composición: las capas siguen siendo RGBA.

use super::*;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

// ----- Límites de tamaño -----------------------------------------------------

/// Lado mínimo del lienzo en píxeles.
pub const MIN_CANVAS_SIDE: u32 = 1;
/// Lado máximo del lienzo en píxeles (tiras de webtoon de hasta 40000 px de alto).
pub const MAX_CANVAS_SIDE: u32 = 40_000;
/// Área máxima (px): acota la memoria de la composición (4 bytes/px) y de los buffers temporales.
pub const MAX_CANVAS_PIXELS: u64 = 64 * 1024 * 1024;

/// Comprobación única de tamaño (nuevo documento, operaciones de lienzo, carga e importación).
/// El área se calcula en `u64`: no desborda con ningún par de `u32`.
pub fn check_canvas_size(w: u32, h: u32) -> Result<(), &'static str> {
    if w < MIN_CANVAS_SIDE || h < MIN_CANVAS_SIDE {
        return Err("El lienzo no puede quedar vacío");
    }
    if w > MAX_CANVAS_SIDE || h > MAX_CANVAS_SIDE {
        return Err("El lado máximo es 40000 px");
    }
    if w as u64 * h as u64 > MAX_CANVAS_PIXELS {
        return Err("El lienzo es demasiado grande (máx. 64 megapíxeles)");
    }
    Ok(())
}

/// Área máxima al abrir o importar un archivo existente: lo que ya se admitía antes
/// (16384×16384), para que ningún archivo anterior deje de abrirse.
pub const MAX_LOAD_PIXELS: u64 = 16_384 * 16_384;

/// Comprobación de tamaño para carga de `.oniri` e importación de `.clip`.
pub fn check_load_size(w: u32, h: u32) -> Result<(), &'static str> {
    if w < MIN_CANVAS_SIDE || h < MIN_CANVAS_SIDE {
        return Err("El lienzo no puede quedar vacío");
    }
    if w > MAX_CANVAS_SIDE || h > MAX_CANVAS_SIDE {
        return Err("El lado máximo es 40000 px");
    }
    if w as u64 * h as u64 > MAX_LOAD_PIXELS {
        return Err("El lienzo es demasiado grande para abrirlo (máx. 256 megapíxeles)");
    }
    Ok(())
}

// ----- Tipos -----------------------------------------------------------------

pub const DEFAULT_DPI: f32 = 72.0;
pub const MIN_DPI: f32 = 1.0;
pub const MAX_DPI: f32 = 10_000.0;
/// Tope de divisiones de página de una tira de webtoon.
pub const MAX_PAGE_DIVISIONS: u32 = 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocKind {
    #[default]
    Illustration,
    Comic,
    Manga,
    Fanzine,
    Webtoon,
    Animation,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorMode {
    #[default]
    Color,
    /// Luminancia (Rec. 601); el alfa no cambia.
    Gray,
    /// Blanco / negro por umbral; el alfa también se umbraliza (0 o 255).
    Mono,
}

impl ColorMode {
    /// Convierte en el sitio un tramo RGBA8 no premultiplicado.
    pub fn apply(self, rgba: &mut [u8]) {
        #[inline]
        fn luma(p: &[u8]) -> u8 {
            ((77 * p[0] as u32 + 150 * p[1] as u32 + 29 * p[2] as u32 + 128) >> 8) as u8
        }
        match self {
            ColorMode::Color => {}
            ColorMode::Gray => {
                for p in rgba.chunks_exact_mut(4) {
                    let l = luma(p);
                    p[..3].fill(l);
                }
            }
            ColorMode::Mono => {
                for p in rgba.chunks_exact_mut(4) {
                    if p[3] < 128 {
                        p.fill(0);
                    } else {
                        let v = if luma(p) >= 128 { 255 } else { 0 };
                        p[..3].fill(v);
                        p[3] = 255;
                    }
                }
            }
        }
    }
}

/// Guías de página en píxeles de documento; los rectángulos son `[x0, y0, x1, y1)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PageGuides {
    /// Cómic: tamaño de corte.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trim: Option<Rect>,
    /// Cómic: ancho del sangrado, por fuera del corte (requiere `trim` y caber en el lienzo).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bleed: Option<u32>,
    /// Cómic: marco interior.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inner_border: Option<Rect>,
    /// Cómic: margen de seguridad.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub safety: Option<Rect>,
    /// Webtoon: número de páginas en que se divide el alto (N páginas = N − 1 líneas).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_divisions: Option<u32>,
    /// Animación: marco de salida (recorta la secuencia PNG y el GIF).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_frame: Option<Rect>,
    /// Animación: área segura de títulos.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_safe: Option<Rect>,
}

fn rect_ok(r: Rect, w: u32, h: u32) -> bool {
    r[0] < r[2] && r[1] < r[3] && r[2] <= w && r[3] <= h
}

/// Distancia mínima del rectángulo (ya validado) a los bordes del lienzo.
fn min_margin(r: Rect, w: u32, h: u32) -> u32 {
    r[0].min(r[1]).min(w - r[2]).min(h - r[3])
}

impl PageGuides {
    /// Descarta en silencio cada guía que no quepa en un lienzo `w`×`h` (datos no fiables).
    pub fn sanitized(mut self, w: u32, h: u32) -> Self {
        for r in [&mut self.trim, &mut self.inner_border, &mut self.safety, &mut self.output_frame, &mut self.title_safe] {
            if r.is_some_and(|r| !rect_ok(r, w, h)) {
                *r = None;
            }
        }
        self.bleed = self.bleed.filter(|&b| b > 0 && self.trim.is_some_and(|t| b <= min_margin(t, w, h)));
        self.page_divisions = self.page_divisions.filter(|&n| n > 0 && n <= MAX_PAGE_DIVISIONS && n <= h);
        self
    }

    /// Como `sanitized`, pero devuelve el primer problema (para el diálogo "Nuevo").
    pub fn validate(&self, w: u32, h: u32) -> Result<(), &'static str> {
        let s = self.sanitized(w, h);
        let checks = [
            (s.trim == self.trim, "El tamaño de corte no cabe en el lienzo"),
            (s.bleed == self.bleed, "El sangrado no cabe entre el corte y el borde del lienzo"),
            (s.inner_border == self.inner_border, "El marco interior no cabe en el lienzo"),
            (s.safety == self.safety, "El margen de seguridad no cabe en el lienzo"),
            (s.page_divisions == self.page_divisions, "Número de divisiones de página no válido"),
            (s.output_frame == self.output_frame, "El marco de salida no cabe en el lienzo"),
            (s.title_safe == self.title_safe, "El área segura de títulos no cabe en el lienzo"),
        ];
        checks.iter().find(|c| !c.0).map_or(Ok(()), |c| Err(c.1))
    }

    /// Aplica `f` a todos los rectángulos (`None` = la guía no se puede conservar).
    fn map_rects(mut self, f: impl Fn(Rect) -> Option<Rect>) -> Self {
        for r in [&mut self.trim, &mut self.inner_border, &mut self.safety, &mut self.output_frame, &mut self.title_safe] {
            *r = r.and_then(&f);
        }
        self
    }

    /// Cambio de tamaño / recorte: el píxel `(x, y)` pasa a `(x+ox, y+oy)` en un lienzo
    /// `nw`×`nh`. Una guía que deje de caber entera se descarta (recortarla la falsearía).
    pub(super) fn translated(self, ox: i32, oy: i32, nw: u32, nh: u32) -> Self {
        self.map_rects(|r| {
            let x = |v: u32| u32::try_from(v as i64 + ox as i64).ok();
            let y = |v: u32| u32::try_from(v as i64 + oy as i64).ok();
            Some([x(r[0])?, y(r[1])?, x(r[2])?, y(r[3])?])
        })
        .sanitized(nw, nh)
    }

    /// Volteo de un lienzo `w`×`h`. Las guías deben estar saneadas.
    pub(super) fn flipped(self, horizontal: bool, w: u32, h: u32) -> Self {
        self.map_rects(|r| {
            Some(if horizontal { [w - r[2], r[1], w - r[0], r[3]] } else { [r[0], h - r[3], r[2], h - r[1]] })
        })
    }

    /// Giro de `q` cuartos horarios (1..=3) de un lienzo `w`×`h`. En 90°/270° se descartan las
    /// divisiones de webtoon: dejan de repartir el alto de la tira.
    pub(super) fn rotated(self, q: i32, w: u32, h: u32) -> Self {
        let mut g = self.map_rects(|r| {
            Some(match q {
                1 => [h - r[3], r[0], h - r[1], r[2]],
                2 => [w - r[2], h - r[3], w - r[0], h - r[1]],
                _ => [r[1], w - r[2], r[3], w - r[0]],
            })
        });
        if q != 2 {
            g.page_divisions = None;
        }
        g
    }

    /// Escalado de `w`×`h` a `nw`×`nh` (cambio de resolución).
    pub(super) fn scaled(self, w: u32, h: u32, nw: u32, nh: u32) -> Self {
        let sc = |v: u32, old: u32, new: u32| ((v as u64 * new as u64 + old as u64 / 2) / old.max(1) as u64) as u32;
        // Un lado no puede quedar vacío al reducir mucho.
        let span = |a: u32, b: u32, old: u32, new: u32| {
            let a = sc(a, old, new).min(new.saturating_sub(1));
            (a, sc(b, old, new).clamp(a + 1, new.max(a + 1)))
        };
        let mut g = self.map_rects(|r| {
            let ((x0, x1), (y0, y1)) = (span(r[0], r[2], w, nw), span(r[1], r[3], h, nh));
            Some([x0, y0, x1, y1])
        });
        // El redondeo puede dejar el margen 1 px corto: el sangrado se ajusta al margen.
        g.bleed = g.bleed.zip(g.trim).map(|(b, t)| {
            let s = (nw as f64 / w.max(1) as f64).min(nh as f64 / h.max(1) as f64);
            ((b as f64 * s).round() as u32).min(min_margin(t, nw, nh))
        });
        g.sanitized(nw, nh)
    }
}

/// Metadatos del documento (se guardan en `.oniri` como `doc_meta`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct DocMeta {
    pub kind: DocKind,
    pub dpi: f32,
    pub color_mode: ColorMode,
    pub guides: PageGuides,
}

impl Default for DocMeta {
    fn default() -> Self {
        Self { kind: DocKind::default(), dpi: DEFAULT_DPI, color_mode: ColorMode::default(), guides: PageGuides::default() }
    }
}

/// Resolución dentro de rango (`DEFAULT_DPI` si no es un número finito).
fn clamp_dpi(dpi: f32) -> f32 {
    if dpi.is_finite() {
        dpi.clamp(MIN_DPI, MAX_DPI)
    } else {
        DEFAULT_DPI
    }
}

impl DocMeta {
    pub fn sanitized(self, w: u32, h: u32) -> Self {
        Self { dpi: clamp_dpi(self.dpi), guides: self.guides.sanitized(w, h), ..self }
    }

    pub fn validate(&self, w: u32, h: u32) -> Result<(), &'static str> {
        if !(MIN_DPI..=MAX_DPI).contains(&self.dpi) {
            return Err("La resolución debe estar entre 1 y 10000 ppp");
        }
        self.guides.validate(w, h)
    }

    /// Lectura tolerante de un `doc_meta` de archivo: cada campo (y cada guía) ausente o mal
    /// formado toma su valor por defecto sin arrastrar a los demás. Falta sanear.
    pub(crate) fn from_json(v: &serde_json::Value) -> Self {
        fn field<T: DeserializeOwned>(v: &serde_json::Value, key: &str) -> Option<T> {
            v.get(key).and_then(|x| T::deserialize(x).ok())
        }
        let d = Self::default();
        let guides = v.get("guides").map_or(d.guides, |g| PageGuides {
            trim: field(g, "trim"),
            bleed: field(g, "bleed"),
            inner_border: field(g, "inner_border"),
            safety: field(g, "safety"),
            page_divisions: field(g, "page_divisions"),
            output_frame: field(g, "output_frame"),
            title_safe: field(g, "title_safe"),
        });
        Self {
            kind: field(v, "kind").unwrap_or(d.kind),
            dpi: field(v, "dpi").unwrap_or(d.dpi),
            color_mode: field(v, "color_mode").unwrap_or(d.color_mode),
            guides,
        }
    }
}

// ----- Documento nuevo -------------------------------------------------------

/// Ajustes de un documento nuevo.
#[derive(Clone, Debug, PartialEq)]
pub struct NewDocSettings {
    pub width: u32,
    pub height: u32,
    /// Color del papel; `None` = transparente (la capa "Papel" existe, pero oculta).
    pub paper: Option<[u8; 3]>,
    pub meta: DocMeta,
    /// "Capa 1" como capa de animación.
    pub animated: bool,
}

impl Document {
    /// Documento nuevo validado. A diferencia de `new`, rechaza tamaños y metadatos inválidos.
    pub fn with_settings(s: &NewDocSettings) -> Result<Document, String> {
        check_canvas_size(s.width, s.height)?;
        s.meta.validate(s.width, s.height)?;
        let mut doc = Document::new(s.width, s.height);
        // Los índices no cambian: 0 = Papel, 1 = Capa 1.
        match s.paper {
            Some(c) => doc.layers[0].paper = Some(c),
            None => doc.layers[0].visible = false,
        }
        doc.layers[1].animated = s.animated;
        doc.set_meta(s.meta);
        Ok(doc)
    }

    pub fn meta(&self) -> &DocMeta {
        &self.meta
    }

    /// Sustituye los metadatos (saneados para el tamaño actual). Si cambian, marca todo sucio:
    /// el modo de color afecta a la composición y `revision` señala cambios sin guardar. No entra
    /// en el historial de deshacer.
    pub fn set_meta(&mut self, meta: DocMeta) {
        let meta = meta.sanitized(self.width, self.height);
        if meta != self.meta {
            self.meta = meta;
            self.mark_all_dirty();
        }
    }

    /// Rectángulo que exportan la secuencia PNG y el GIF: el marco de salida o todo el lienzo.
    pub fn export_rect(&self) -> Rect {
        self.meta.guides.output_frame.filter(|&r| rect_ok(r, self.width, self.height)).unwrap_or([0, 0, self.width, self.height])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(w: u32, h: u32) -> NewDocSettings {
        NewDocSettings { width: w, height: h, paper: Some([255, 255, 255]), meta: DocMeta::default(), animated: false }
    }

    fn comic_guides() -> PageGuides {
        PageGuides {
            trim: Some([20, 10, 180, 90]),
            bleed: Some(10),
            inner_border: Some([30, 20, 170, 80]),
            safety: Some([25, 15, 175, 85]),
            page_divisions: Some(4),
            output_frame: Some([40, 20, 140, 70]),
            title_safe: Some([50, 25, 130, 65]),
        }
    }

    fn comic_doc() -> Document {
        let mut s = settings(200, 100);
        s.meta = DocMeta { kind: DocKind::Comic, dpi: 600.0, color_mode: ColorMode::Color, guides: comic_guides() };
        Document::with_settings(&s).unwrap()
    }

    fn paint(d: &mut Document, x: u32, y: u32, c: [u8; 4]) {
        d.begin_stroke().unwrap();
        d.stroke_canvas().unwrap().for_each_chunk_mut([x, y, x + 1, y + 1], true, &mut |b, st, ox, oy, _| {
            let i = ((y - oy) as usize * st + (x - ox) as usize) * 4;
            b[i..i + 4].copy_from_slice(&c);
        });
        d.after_stamp([x, y, x + 1, y + 1]);
        d.end_stroke();
    }

    fn comp(d: &mut Document, x: u32, y: u32) -> [u8; 4] {
        d.composite_dirty();
        let i = ((y * d.width + x) * 4) as usize;
        d.composite[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn size_limits_without_overflow() {
        assert!(check_canvas_size(0, 10).is_err());
        assert!(check_canvas_size(10, 0).is_err());
        assert!(check_canvas_size(1, 1).is_ok());
        assert!(check_canvas_size(MAX_CANVAS_SIDE, 1).is_ok());
        assert!(check_canvas_size(MAX_CANVAS_SIDE + 1, 1).is_err());
        assert!(check_canvas_size(1, MAX_CANVAS_SIDE + 1).is_err());
        assert!(check_canvas_size(8192, 8192).is_ok());
        assert!(check_canvas_size(8193, 8192).is_err());
        assert!(check_canvas_size(1600, 40000).is_ok());
        // 40000² · 4 no cabe en u32: se rechaza sin desbordar.
        assert!(check_canvas_size(40000, 40000).is_err());
        assert!(check_canvas_size(65536, 65536).is_err());
        assert!(check_canvas_size(u32::MAX, u32::MAX).is_err());
        for (w, h) in [(0, 5), (40001, 1), (u32::MAX, u32::MAX)] {
            assert!(Document::with_settings(&settings(w, h)).is_err());
        }
    }

    #[test]
    fn new_keeps_defaults() {
        let d = Document::new(64, 32);
        assert_eq!(*d.meta(), DocMeta::default());
        assert!(d.layers[0].visible && d.layers[0].locked && d.layers[1].animated);
        assert_eq!(d.layers[0].paper, Some([255, 255, 255]));
        assert_eq!(d.export_rect(), [0, 0, 64, 32]);
    }

    #[test]
    fn with_settings_paper_and_animation() {
        let mut s = settings(32, 16);
        s.paper = Some([10, 20, 30]);
        let mut d = Document::with_settings(&s).unwrap();
        assert_eq!((d.layers.len(), d.active, d.layers[1].animated), (2, 1, false));
        assert_eq!(comp(&mut d, 0, 0), [10, 20, 30, 255]);
        paint(&mut d, 3, 3, [200, 0, 0, 255]);
        assert_eq!(comp(&mut d, 3, 3), [200, 0, 0, 255]);

        s.paper = None;
        s.animated = true;
        let mut d = Document::with_settings(&s).unwrap();
        assert_eq!(d.layers.len(), 2);
        assert!(!d.layers[0].visible && d.layers[0].paper.is_some() && d.layers[0].locked && d.layers[1].animated);
        assert_eq!(comp(&mut d, 0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn validate_and_sanitize_guides() {
        let g = comic_guides();
        assert!(g.validate(200, 100).is_ok());
        assert_eq!(g.sanitized(200, 100), g);
        for bad in [
            PageGuides { trim: Some([0, 0, 201, 100]), ..g },
            PageGuides { bleed: Some(11), ..g },
            PageGuides { bleed: Some(u32::MAX), ..g },
            PageGuides { trim: None, ..g },
            PageGuides { safety: Some([10, 10, 10, 20]), ..g },
            PageGuides { inner_border: Some([50, 50, 40, 60]), ..g },
            PageGuides { title_safe: Some([u32::MAX, 0, u32::MAX, u32::MAX]), ..g },
            PageGuides { page_divisions: Some(0), ..g },
            PageGuides { page_divisions: Some(101), ..g },
        ] {
            assert!(bad.validate(200, 100).is_err(), "{bad:?}");
            assert!(bad.sanitized(200, 100).validate(200, 100).is_ok());
        }
        let mut s = settings(200, 100);
        for dpi in [0.0, -1.0, f32::NAN, f32::INFINITY, 20000.0] {
            s.meta.dpi = dpi;
            assert!(Document::with_settings(&s).is_err());
            let c = s.meta.sanitized(200, 100).dpi;
            assert!((MIN_DPI..=MAX_DPI).contains(&c));
        }
    }

    #[test]
    fn malformed_json_falls_back_per_field() {
        let parse = |t: &str| DocMeta::from_json(&serde_json::from_str(t).unwrap()).sanitized(200, 100);
        for t in ["null", "5", "\"x\"", "[]", "{}", r#"{"guides":7}"#, r#"{"guides":null}"#] {
            assert_eq!(parse(t), DocMeta::default(), "{t}");
        }
        let m = parse(
            r#"{"kind":"holograma","dpi":"mucho","color_mode":"gray","extra":1,
                "guides":{"trim":[1,2,3],"safety":[-1,0,5,5],"bleed":-3,"inner_border":[1,1,9,9],
                          "output_frame":[0,0,4294967295,4294967295],"page_divisions":99999999999}}"#,
        );
        assert_eq!((m.kind, m.dpi, m.color_mode), (DocKind::Illustration, DEFAULT_DPI, ColorMode::Gray));
        assert_eq!(m.guides, PageGuides { inner_border: Some([1, 1, 9, 9]), ..PageGuides::default() });
        assert_eq!(parse(r#"{"dpi":1e300}"#).dpi, DEFAULT_DPI);
        assert_eq!(parse(r#"{"dpi":-5}"#).dpi, MIN_DPI);
    }

    #[test]
    fn gray_and_mono_composite_are_non_destructive() {
        let mut d = Document::new(8, 4);
        paint(&mut d, 1, 1, [255, 0, 0, 255]);
        paint(&mut d, 2, 1, [250, 250, 90, 255]);
        let color = comp(&mut d, 1, 1);
        let rev = d.revision;

        d.set_meta(DocMeta { color_mode: ColorMode::Gray, ..*d.meta() });
        assert!(d.revision > rev && d.is_dirty());
        assert_eq!(d.composite_dirty(), Some([0, 0, 8, 4]));
        assert_eq!(comp(&mut d, 1, 1), [77, 77, 77, 255]);
        assert_eq!(comp(&mut d, 0, 0), [255, 255, 255, 255]);
        let s = d.sample_composite(1.0, 1.0).unwrap();
        assert!(s[0] == s[1] && s[1] == s[2]);

        d.set_meta(DocMeta { color_mode: ColorMode::Mono, ..*d.meta() });
        assert_eq!(comp(&mut d, 1, 1), [0, 0, 0, 255]);
        assert_eq!(comp(&mut d, 2, 1), [255, 255, 255, 255]);
        // Una recomposición parcial también convierte.
        paint(&mut d, 3, 1, [0, 0, 200, 255]);
        assert_eq!(comp(&mut d, 3, 1), [0, 0, 0, 255]);
        // Las capas conservan el color.
        assert_eq!(d.layers[1].surface(1).unwrap().pixel(1, 1), [255, 0, 0, 255]);

        // Fijar lo mismo no ensucia.
        let rev = d.revision;
        d.set_meta(*d.meta());
        assert_eq!(d.revision, rev);

        d.set_meta(DocMeta { color_mode: ColorMode::Color, ..*d.meta() });
        assert_eq!(comp(&mut d, 1, 1), color);
    }

    #[test]
    fn mono_thresholds_alpha() {
        let mut px = [10, 10, 10, 127, 10, 10, 10, 128, 240, 240, 240, 200];
        ColorMode::Mono.apply(&mut px);
        assert_eq!(px, [0, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255]);
        let mut px = [255, 0, 0, 40];
        ColorMode::Gray.apply(&mut px);
        assert_eq!(px, [77, 77, 77, 40]);
    }

    #[test]
    fn merges_do_not_bake_color_mode() {
        let mut d = Document::new(8, 4);
        paint(&mut d, 1, 1, [255, 0, 0, 255]);
        d.set_meta(DocMeta { color_mode: ColorMode::Mono, ..*d.meta() });
        d.merge_visible(false).unwrap();
        let s = d.layers[d.active].surface(1).unwrap();
        assert_eq!(s.pixel(1, 1), [255, 0, 0, 255]);
        d.undo();
        d.flatten().unwrap();
        let s = d.layers[d.active].surface(1).unwrap();
        assert_eq!(s.pixel(1, 1), [255, 0, 0, 255]);
    }

    #[test]
    fn guides_follow_canvas_ops_and_undo() {
        let mut d = comic_doc();
        let orig = *d.meta();

        // Ampliar: se desplazan.
        d.resize_canvas_offset(220, 130, 20, 30).unwrap();
        let g = d.meta().guides;
        assert_eq!((g.trim, g.bleed, g.output_frame), (Some([40, 40, 200, 120]), Some(10), Some([60, 50, 160, 100])));
        d.undo();
        assert_eq!(*d.meta(), orig);
        d.redo();
        assert_eq!(d.meta().guides, g);
        d.undo();

        // Recortar al marco de salida: se conserva lo que cabe entero.
        d.resize_canvas_offset(100, 50, -40, -20).unwrap();
        let g = d.meta().guides;
        assert_eq!((g.output_frame, g.title_safe), (Some([0, 0, 100, 50]), Some([10, 5, 90, 45])));
        assert_eq!((g.trim, g.bleed, g.inner_border, g.safety), (None, None, None, None));
        assert_eq!(g.page_divisions, Some(4));
        d.undo();
        assert_eq!(*d.meta(), orig);

        // Volteos y giros.
        d.flip_canvas(true).unwrap();
        assert_eq!(d.meta().guides.output_frame, Some([60, 20, 160, 70]));
        d.flip_canvas(false).unwrap();
        assert_eq!(d.meta().guides.output_frame, Some([60, 30, 160, 80]));
        d.rotate_canvas(2).unwrap();
        assert_eq!(d.meta().guides, orig.guides);
        d.rotate_canvas(1).unwrap();
        let g = d.meta().guides;
        assert_eq!((g.output_frame, g.bleed, g.page_divisions), (Some([30, 40, 80, 140]), Some(10), None));
        assert!(g.validate(100, 200).is_ok());
        d.rotate_canvas(-1).unwrap();
        assert_eq!(d.meta().guides, PageGuides { page_divisions: None, ..orig.guides });
        for _ in 0..5 {
            assert!(d.undo());
        }
        assert_eq!(*d.meta(), orig);
    }

    #[test]
    fn change_resolution_scales_guides_and_dpi() {
        let mut d = comic_doc();
        let orig = *d.meta();
        d.change_resolution(100, 50, ResampleMode::Bilinear).unwrap();
        let m = *d.meta();
        assert_eq!((m.dpi, m.guides.trim, m.guides.bleed), (300.0, Some([10, 5, 90, 45]), Some(5)));
        assert_eq!(m.guides.page_divisions, Some(4));
        assert!(m.guides.validate(100, 50).is_ok());
        d.undo();
        assert_eq!(*d.meta(), orig);
        d.redo();
        assert_eq!(*d.meta(), m);
        d.undo();
        // Escalas no proporcionales y con redondeo: nunca quedan guías fuera.
        for (w, h) in [(16, 16), (333, 77), (17, 999)] {
            d.change_resolution(w, h, ResampleMode::Nearest).unwrap();
            assert!(d.meta().guides.validate(w, h).is_ok(), "{w}x{h}: {:?}", d.meta().guides);
            assert!(d.meta().guides.trim.is_some());
            d.undo();
        }
        // Una operación que no toca la resolución no la revierte al deshacer.
        d.rotate_canvas(2).unwrap();
        d.set_meta(DocMeta { dpi: 144.0, color_mode: ColorMode::Gray, ..*d.meta() });
        d.undo();
        assert_eq!((d.meta().dpi, d.meta().color_mode), (144.0, ColorMode::Gray));
    }
}
