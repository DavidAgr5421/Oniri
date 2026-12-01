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

    /// Zoom por pasos centrado en `pivot` (pantalla). `factor` > 1 acerca.
    pub fn zoom_step(&mut self, factor: f32, pivot: egui::Pos2, center: egui::Pos2) {
        let old = self.zoom;
        let new = clamp_zoom(old * factor, old);
        let rel = pivot - (center + self.pan);
        self.pan += rel * (1.0 - new / old);
        self.zoom = new;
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

    /// Procesa gestos de paneo (clic central o Espacio+arrastre) y zoom con la rueda
    pub fn handle_navigation(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        center: egui::Pos2,
    ) {
        // 1. Zoom con la rueda del ratón centrado en el puntero
        let scroll_delta = ui.input(|i| i.raw_scroll_delta.y);
        if scroll_delta != 0.0 {
            let pointer_pos = ui.input(|i| i.pointer.hover_pos()).unwrap_or(center);
            let zoom_factor = if scroll_delta > 0.0 { 1.15 } else { 1.0 / 1.15 };
            let old_zoom = self.zoom;
            let new_zoom = clamp_zoom(old_zoom * zoom_factor, old_zoom);

            // Ajustar el paneo para que el punto bajo el cursor permanezca inmóvil
            let pivot = pointer_pos - (center + self.pan);
            self.pan += pivot * (1.0 - new_zoom / old_zoom);
            self.zoom = new_zoom;
        }

        // 2. Paneo con botón central del ratón
        if response.dragged_by(egui::PointerButton::Middle) {
            self.pan += response.drag_delta();
        }

        // 3. Paneo con barra espaciadora pulsada + clic primario
        let space_down = ui.input(|i| i.key_down(egui::Key::Space));
        if space_down && response.dragged_by(egui::PointerButton::Primary) {
            self.pan += response.drag_delta();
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

