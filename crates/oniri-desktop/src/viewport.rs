use eframe::egui;

/// Gestiona las transformaciones 2D del lienzo: paneo, zoom suave centrado y rotación
#[derive(Clone, Debug)]
pub struct ViewportState {
    pub pan: egui::Vec2,
    pub zoom: f32,
    pub rotation_rad: f32,
    /// Volteo horizontal de la vista (espejo no destructivo, como "Voltear horizontal" de CSP).
    pub flip_x: bool,
    /// Volteo vertical de la vista.
    pub flip_y: bool,
    /// Cuadrícula sobre el lienzo (Ver > Cuadrícula) y su paso en px de documento.
    pub show_grid: bool,
    pub grid_px: f32,
    /// Guías de página del documento (Ver > Guías de página).
    pub show_guides: bool,
}

/// Zoom mínimo de los controles (rueda, pasos).
const MIN_ZOOM: f32 = 0.05;
/// Zoom mínimo al ajustar a pantalla: una tira de 40000 px también tiene que caber.
const MIN_FIT_ZOOM: f32 = 0.001;

/// Acota un zoom pedido desde `old`. Si se estaba por debajo del mínimo (tras ajustar un lienzo
/// enorme), alejar no salta hacia arriba.
fn clamp_zoom(new: f32, old: f32) -> f32 {
    new.clamp(MIN_ZOOM.min(old), 64.0)
}

/// Ajustes de navegación (se guardan junto a los atajos, en `controls.json`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Nav {
    /// 0 = el arrastre de la mano sigue al cursor siempre; 1 = a más zoom, proporcionalmente menos.
    pub pan_damping: f32,
    /// Multiplicador de la rueda: 1 = ×1,15 por muesca.
    pub wheel_speed: f32,
}

impl Default for Nav {
    fn default() -> Self {
        Self { pan_damping: 0.5, wheel_speed: 1.0 }
    }
}

/// Con zoom alto el arrastre nunca baja de esta fracción.
const MIN_PAN_GAIN: f32 = 0.08;

impl Nav {
    /// Acota los valores (un archivo dañado o a mano no debe dar un zoom o un paneo imposibles).
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let fix = |v: f32, lo: f32, hi: f32, def: f32| if v.is_finite() { v.clamp(lo, hi) } else { def };
        Self { pan_damping: fix(self.pan_damping, 0.0, 1.0, d.pan_damping), wheel_speed: fix(self.wheel_speed, 0.25, 4.0, d.wheel_speed) }
    }

    /// Fracción del movimiento del cursor que desplaza la vista: 1 hasta 100 %, y a partir de ahí
    /// `zoom^-amortiguado` (con 0,5: a 400 % la vista se mueve la mitad; a 1600 %, un cuarto).
    pub fn pan_gain(&self, zoom: f32) -> f32 {
        if !(zoom > 1.0) {
            return 1.0;
        }
        (1.0 / zoom).powf(self.pan_damping).clamp(MIN_PAN_GAIN, 1.0)
    }
}

/// Pasos del zoom por teclado y menú (fracción de 1 = 100 %). Incluye 100 % exacto.
pub const ZOOM_STEPS: [f32; 21] = [
    0.0625, 0.0833, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0,
];

/// Paso siguiente al zoom actual (`up`: acercar). Sin paso en esa dirección devuelve el actual.
pub fn step_zoom(current: f32, up: bool) -> f32 {
    const EPS: f32 = 1.0005;
    if up {
        ZOOM_STEPS.iter().copied().find(|s| *s > current * EPS).unwrap_or(current)
    } else {
        ZOOM_STEPS.iter().rev().copied().find(|s| *s < current / EPS).unwrap_or(current)
    }
}

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            pan: egui::Vec2::ZERO,
            zoom: 1.0,
            rotation_rad: 0.0,
            flip_x: false,
            flip_y: false,
            show_grid: false,
            grid_px: 64.0,
            show_guides: true,
        }
    }
}

impl ViewportState {
    /// Ajusta el documento para que encaje cómodamente en el área disponible
    pub fn fit_to_rect(&mut self, rect: egui::Rect, doc_w: f32, doc_h: f32) {
        let pad = 40.0;
        let avail_w = (rect.width() - pad * 2.0).max(10.0);
        let avail_h = (rect.height() - pad * 2.0).max(10.0);

        let scale_w = avail_w / doc_w;
        let scale_h = avail_h / doc_h;
        self.zoom = scale_w.min(scale_h).clamp(MIN_FIT_ZOOM, 50.0);
        self.pan = egui::Vec2::ZERO;
        self.rotation_rad = 0.0;
    }

    /// Signo de espejo por eje (se aplica en espacio de documento centrado, antes del zoom).
    #[inline]
    fn mirror(&self, v: egui::Vec2) -> egui::Vec2 {
        egui::vec2(if self.flip_x { -v.x } else { v.x }, if self.flip_y { -v.y } else { v.y })
    }

    /// Dirección de pantalla (radianes, y hacia abajo) → dirección en el documento, deshaciendo la
    /// rotación y el volteo de la vista.
    pub fn screen_angle_to_doc(&self, angle: f32) -> f32 {
        let (s, c) = (angle - self.rotation_rad).sin_cos();
        let v = self.mirror(egui::vec2(c, s));
        v.y.atan2(v.x)
    }

    /// Zoom por factor centrado en `pivot` (pantalla). `factor` > 1 acerca.
    pub fn zoom_step(&mut self, factor: f32, pivot: egui::Pos2, center: egui::Pos2) {
        self.zoom_to(self.zoom * factor, pivot, center);
    }

    /// Lleva el zoom a `target` (acotado) dejando quieto el punto de pantalla `pivot`.
    pub fn zoom_to(&mut self, target: f32, pivot: egui::Pos2, center: egui::Pos2) {
        let old = self.zoom;
        let new = clamp_zoom(target, old);
        let rel = pivot - (center + self.pan);
        self.pan += rel * (1.0 - new / old);
        self.zoom = new;
    }

    /// Siguiente paso de `ZOOM_STEPS` (acercar o alejar) alrededor de `pivot`.
    pub fn zoom_stepped(&mut self, up: bool, pivot: egui::Pos2, center: egui::Pos2) {
        self.zoom_to(step_zoom(self.zoom, up), pivot, center);
    }

    /// Desplaza la vista con la mano: el movimiento del cursor se atenúa cuanto más zoom hay.
    pub fn pan_by(&mut self, delta: egui::Vec2, nav: Nav) {
        self.pan += delta * nav.pan_gain(self.zoom);
    }

    /// Convierte una coordenada de pantalla (píxeles de ventana) a coordenadas del documento (0..doc_w, 0..doc_h)
    pub fn screen_to_doc(
        &self,
        screen_pos: egui::Pos2,
        center: egui::Pos2,
        doc_w: f32,
        doc_h: f32,
    ) -> Option<egui::Pos2> {
        // 1. Restar el centro del viewport y el paneo
        let rel = screen_pos - (center + self.pan);

        // 2. Deshacer la rotación
        let cos = (-self.rotation_rad).cos();
        let sin = (-self.rotation_rad).sin();
        let unrotated = egui::vec2(rel.x * cos - rel.y * sin, rel.x * sin + rel.y * cos);

        // 3. Deshacer el zoom
        let unscaled = self.mirror(unrotated / self.zoom);

        // 4. Centrar relativo al documento
        let doc_x = unscaled.x + doc_w * 0.5;
        let doc_y = unscaled.y + doc_h * 0.5;

        if doc_x >= 0.0 && doc_x <= doc_w && doc_y >= 0.0 && doc_y <= doc_h {
            Some(egui::pos2(doc_x, doc_y))
        } else {
            // Fuera de los límites del lienzo
            None
        }
    }

    /// Como `screen_to_doc` pero sin recortar: un trazo que sale del lienzo sigue siendo continuo
    /// (los sellos ya se recortan contra el documento).
    pub fn screen_to_doc_unclamped(&self, screen_pos: egui::Pos2, center: egui::Pos2, doc_w: f32, doc_h: f32) -> egui::Pos2 {
        let rel = screen_pos - (center + self.pan);
        let (sin, cos) = (-self.rotation_rad).sin_cos();
        let unrotated = self.mirror(egui::vec2(rel.x * cos - rel.y * sin, rel.x * sin + rel.y * cos) / self.zoom);
        egui::pos2(unrotated.x + doc_w * 0.5, unrotated.y + doc_h * 0.5)
    }

    /// Convierte coordenadas del documento a coordenadas de pantalla para renderizado
    pub fn doc_to_screen(
        &self,
        doc_pos: egui::Pos2,
        center: egui::Pos2,
        doc_w: f32,
        doc_h: f32,
    ) -> egui::Pos2 {
        let centered = egui::vec2(doc_pos.x - doc_w * 0.5, doc_pos.y - doc_h * 0.5);
        let scaled = self.mirror(centered) * self.zoom;

        let cos = self.rotation_rad.cos();
        let sin = self.rotation_rad.sin();
        let rotated = egui::vec2(scaled.x * cos - scaled.y * sin, scaled.x * sin + scaled.y * cos);

        (center + self.pan) + rotated
    }

    /// Gestos de vista: rueda (zoom bajo el cursor), botón central (mano) y, con la tecla de mano
    /// pulsada, Ctrl+arrastre (zoom). El arrastre de mano con clic primario (tecla de mano o
    /// herramienta Mano) lo resuelve `canvas_input`, con la misma `pan_by`.
    pub fn handle_navigation(&mut self, ui: &egui::Ui, response: &egui::Response, center: egui::Pos2, hand_held: bool, nav: Nav) {
        // 1. Rueda: zoom exponencial centrado en el puntero. Una muesca (50 px) = ×1,15 con la
        //    velocidad por defecto; los gestos finos del panel táctil dan pasos proporcionales.
        //    Solo con el puntero sobre el lienzo: no zoom al desplazar un panel lateral.
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll != 0.0 && response.hovered() {
            let pivot = ui.input(|i| i.pointer.hover_pos()).unwrap_or(center);
            let k = (scroll / 50.0).clamp(-4.0, 4.0);
            self.zoom_step((k * 0.1398 * nav.wheel_speed).exp(), pivot, center);
        }

        // 2. Mano con el botón central del ratón.
        if response.dragged_by(egui::PointerButton::Middle) {
            self.pan_by(response.drag_delta(), nav);
        }

        // 3. Mano + Ctrl + arrastre: zoom (derecha/arriba acerca), anclado al cursor.
        if hand_held && response.dragged_by(egui::PointerButton::Primary) && ui.input(|i| i.modifiers.command) {
            let d = response.drag_delta();
            if let Some(pivot) = ui.input(|i| i.pointer.press_origin()).or(response.interact_pointer_pos()) {
                self.zoom_step(((d.x - d.y) * 0.008).exp(), pivot, center);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tall_strip_fits_and_zoom_controls_do_not_jump() {
        let mut v = ViewportState::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        v.fit_to_rect(rect, 1000.0, 40000.0);
        assert!(v.zoom * 40000.0 <= 600.0);
        let fit = v.zoom;
        v.zoom_step(0.8, rect.center(), rect.center());
        assert_eq!(v.zoom, fit);
        v.zoom_step(1.25, rect.center(), rect.center());
        assert!((v.zoom - fit * 1.25).abs() < 1e-6);
        v.zoom = 0.06;
        v.zoom_step(0.5, rect.center(), rect.center());
        assert_eq!(v.zoom, 0.05);
    }

    #[test]
    fn pan_slows_down_when_zoomed_in() {
        let nav = Nav::default();
        // Hasta 100 % la mano sigue al cursor sin atenuar.
        for z in [0.001, 0.5, 1.0] {
            assert_eq!(nav.pan_gain(z), 1.0);
        }
        // Con 0,5: 400 % → la mitad; 1600 % → un cuarto.
        assert!((nav.pan_gain(4.0) - 0.5).abs() < 1e-6);
        assert!((nav.pan_gain(16.0) - 0.25).abs() < 1e-6);
        // Monótona decreciente y con suelo.
        let mut last = 1.0;
        for z in ZOOM_STEPS {
            let g = nav.pan_gain(z);
            assert!(g <= last + 1e-6 && g >= MIN_PAN_GAIN, "zoom {z}: {g}");
            last = g;
        }
        // Amortiguado 0 = desactivado; 1 = el desplazamiento sigue a un píxel de documento por píxel de cursor.
        assert_eq!(Nav { pan_damping: 0.0, ..nav }.pan_gain(16.0), 1.0);
        assert!((Nav { pan_damping: 1.0, ..nav }.pan_gain(10.0) - 0.1).abs() < 1e-6);
        let mut v = ViewportState { zoom: 16.0, ..Default::default() };
        v.pan_by(egui::vec2(40.0, -8.0), nav);
        assert_eq!(v.pan, egui::vec2(10.0, -2.0));
    }

    #[test]
    fn nav_values_are_bounded() {
        let bad = Nav { pan_damping: f32::NAN, wheel_speed: f32::INFINITY }.sanitized();
        assert_eq!(bad, Nav::default());
        let wild = Nav { pan_damping: 50.0, wheel_speed: -1.0 }.sanitized();
        assert_eq!((wild.pan_damping, wild.wheel_speed), (1.0, 0.25));
    }

    #[test]
    fn zoom_steps_walk_the_table_and_hit_100() {
        assert!(ZOOM_STEPS.windows(2).all(|w| w[0] < w[1]));
        assert!(ZOOM_STEPS.contains(&1.0));
        assert_eq!(step_zoom(1.0, true), 1.5);
        assert_eq!(step_zoom(1.0, false), 0.6667);
        // Desde un zoom intermedio (rueda) se llega al paso vecino, no al de al lado.
        assert_eq!(step_zoom(1.2, true), 1.5);
        assert_eq!(step_zoom(1.2, false), 1.0);
        // Subir y bajar desde 100 % pasa siempre por 100 %.
        let mut z = 1.0;
        for _ in 0..4 {
            z = step_zoom(z, true);
        }
        for _ in 0..4 {
            z = step_zoom(z, false);
        }
        assert_eq!(z, 1.0);
        // En los extremos no se mueve, y un ajuste muy por debajo del mínimo sube al primer paso.
        assert_eq!(step_zoom(64.0, true), 64.0);
        assert_eq!(step_zoom(ZOOM_STEPS[0], false), ZOOM_STEPS[0]);
        assert_eq!(step_zoom(0.001, true), ZOOM_STEPS[0]);
        assert_eq!(step_zoom(0.001, false), 0.001);
    }

    #[test]
    fn stepping_keeps_the_pivot_still() {
        let c = egui::pos2(400.0, 300.0);
        let mut v = ViewportState::default();
        let p = egui::pos2(520.0, 380.0);
        let before = v.screen_to_doc_unclamped(p, c, 1000.0, 800.0);
        v.zoom_stepped(true, p, c);
        v.zoom_stepped(true, p, c);
        let after = v.screen_to_doc_unclamped(p, c, 1000.0, 800.0);
        assert!((before - after).length() < 1e-3);
        assert_eq!(v.zoom, 2.0);
    }

    #[test]
    fn screen_angle_matches_point_mapping() {
        for (rot, fx, fy) in [(0.0, false, false), (0.7, false, false), (0.7, true, false), (-2.0, false, true), (1.3, true, true)] {
            let v = ViewportState { rotation_rad: rot, flip_x: fx, flip_y: fy, zoom: 1.7, ..Default::default() };
            let c = egui::pos2(100.0, 80.0);
            let a = 0.4f32;
            let p = v.screen_to_doc_unclamped(c, c, 200.0, 100.0);
            let q = v.screen_to_doc_unclamped(c + egui::vec2(a.cos(), a.sin()) * 10.0, c, 200.0, 100.0);
            let expected = (q - p).normalized();
            let got = v.screen_angle_to_doc(a);
            assert!((egui::vec2(got.cos(), got.sin()) - expected).length() < 1e-4, "{rot} {fx} {fy}");
        }
    }

    #[test]
    fn test_viewport_coord_roundtrip() {
        let viewport = ViewportState {
            pan: egui::vec2(50.0, -30.0),
            zoom: 2.0,
            rotation_rad: 0.3,
            flip_x: true,
            flip_y: false,
            ..Default::default()
        };
        let center = egui::pos2(500.0, 400.0);
        let doc_w = 1920.0;
        let doc_h = 1080.0;

        let original_doc_pos = egui::pos2(960.0, 540.0);
        let screen_pos = viewport.doc_to_screen(original_doc_pos, center, doc_w, doc_h);
        let recovered_doc_pos = viewport
            .screen_to_doc(screen_pos, center, doc_w, doc_h)
            .expect("Debe estar dentro del documento");

        assert!((recovered_doc_pos.x - original_doc_pos.x).abs() < 1e-3);
        assert!((recovered_doc_pos.y - original_doc_pos.y).abs() < 1e-3);
    }
}

