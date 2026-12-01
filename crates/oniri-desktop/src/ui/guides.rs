//! Guías de página sobre el lienzo. Se dibujan en pantalla (siguen zoom, rotación y volteo) y
//! nunca forman parte de la composición ni de la exportación.

use super::prelude::*;
use egui::{Color32, Pos2, Rect, Shape, Stroke};

const DASH: f32 = 7.0;
const GAP: f32 = 5.0;

/// Recorta el segmento `a`-`b` a `r` (Liang-Barsky). Así el discontinuo no genera miles de
/// tramos fuera de pantalla con mucho zoom.
fn clip_segment(a: Pos2, b: Pos2, r: Rect) -> Option<[Pos2; 2]> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-d.x, a.x - r.min.x), (d.x, r.max.x - a.x), (-d.y, a.y - r.min.y), (d.y, r.max.y - a.y)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then(|| [a + d * t0, a + d * t1])
}

struct GuidePainter<'a> {
    app: &'a OniriApp,
    painter: egui::Painter,
    cv: CanvasView,
}

impl GuidePainter<'_> {
    /// Segmento en px de documento, con halo oscuro para que se vea sobre cualquier color.
    fn segment(&self, a: [f32; 2], b: [f32; 2], color: Color32, width: f32, dashed: bool) {
        let a = self.app.to_screen(self.cv, Pos2::new(a[0], a[1]));
        let b = self.app.to_screen(self.cv, Pos2::new(b[0], b[1]));
        let Some(seg) = clip_segment(a, b, self.cv.panel.expand(4.0)) else { return };
        let halo = Stroke::new(width + 1.5, Color32::from_black_alpha(90));
        let stroke = Stroke::new(width, color);
        for s in [halo, stroke] {
            if dashed {
                self.painter.extend(Shape::dashed_line(&seg, s, DASH, GAP));
            } else {
                self.painter.line_segment(seg, s);
            }
        }
    }

    fn rect(&self, r: [u32; 4], color: Color32, width: f32, dashed: bool) {
        let [x0, y0, x1, y1] = r.map(|v| v as f32);
        for (a, b) in [([x0, y0], [x1, y0]), ([x1, y0], [x1, y1]), ([x1, y1], [x0, y1]), ([x0, y1], [x0, y0])] {
            self.segment(a, b, color, width, dashed);
        }
    }
}

/// Leyenda de colores (ayuda emergente del menú Ver).
pub(super) const GUIDES_HELP: &str = "Cómic: corte (azul), sangrado (rojo discontinuo), marco interior (lavanda), \
seguridad (resaltado discontinuo).\nWebtoon: divisiones de página (azul discontinuo).\n\
Animación: marco de salida (rojo grueso), área de títulos (morado discontinuo).\nNunca se exportan.";

impl OniriApp {
    pub(crate) fn guides_overlay(&self, painter: &egui::Painter, cv: CanvasView) {
        if !self.viewport.show_guides {
            return;
        }
        let g = self.doc.meta().guides;
        let (w, h) = (self.doc.width, self.doc.height);
        let p = GuidePainter { app: self, painter: painter.with_clip_rect(cv.panel), cv };
        if let (Some(t), Some(b)) = (g.trim, g.bleed) {
            let r = [t[0].saturating_sub(b), t[1].saturating_sub(b), (t[2] + b).min(w), (t[3] + b).min(h)];
            p.rect(r, pal::DANGER(), 1.0, true);
        }
        if let Some(r) = g.trim {
            p.rect(r, pal::ACCENT_BLUE(), 1.5, false);
        }
        if let Some(r) = g.inner_border {
            p.rect(r, pal::ACCENT_LAVENDER(), 1.0, false);
        }
        if let Some(r) = g.safety {
            p.rect(r, pal::HIGHLIGHT(), 1.0, true);
        }
        if let Some(n) = g.page_divisions {
            for i in 1..n {
                let y = (h as f64 * i as f64 / n as f64) as f32;
                p.segment([0.0, y], [w as f32, y], pal::ACCENT_BLUE(), 1.5, true);
            }
        }
        if let Some(r) = g.output_frame {
            p.rect(r, pal::DANGER(), 2.0, false);
        }
        if let Some(r) = g.title_safe {
            p.rect(r, pal::ACCENT_PURPLE(), 1.0, true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_segments_to_panel() {
        let r = Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 50.0));
        let s = clip_segment(Pos2::new(-1e6, 10.0), Pos2::new(1e6, 10.0), r).unwrap();
        assert!((s[0].x - 0.0).abs() < 0.5 && (s[1].x - 100.0).abs() < 0.5);
        assert!(clip_segment(Pos2::new(-10.0, 60.0), Pos2::new(200.0, 60.0), r).is_none());
        assert!(clip_segment(Pos2::new(120.0, -10.0), Pos2::new(120.0, 90.0), r).is_none());
    }
}
