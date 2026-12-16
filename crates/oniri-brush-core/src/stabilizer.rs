use wasm_bindgen::prelude::*;

#[derive(Clone, Copy, Debug)]
struct SmoothPoint {
    x: f32,
    y: f32,
    p: f32,
}

/// Motor nativo de estabilización adaptativa de trazo y subdivisión Bézier
#[wasm_bindgen]
pub struct StrokeStabilizerCore {
    smoothed_x: f32,
    smoothed_y: f32,
    raw_last_x: f32,
    raw_last_y: f32,
    vel_x: f32,
    vel_y: f32,
    total_dist: f32,
    current_speed: f32,
    hist: Vec<SmoothPoint>,
    emitted_points: Vec<f32>, // Stride 3: [x, y, pressure]
    delay_anchor_x: f32,
    delay_anchor_y: f32,
    delay_active: bool,
    delay_holding: bool,
    delay_radius_doc: f32,
    finish_line: bool,
}

#[wasm_bindgen]
impl StrokeStabilizerCore {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            smoothed_x: 0.0,
            smoothed_y: 0.0,
            raw_last_x: 0.0,
            raw_last_y: 0.0,
            vel_x: 0.0,
            vel_y: 0.0,
            total_dist: 0.0,
            current_speed: 0.0,
            hist: Vec::with_capacity(4),
            emitted_points: Vec::with_capacity(64),
            delay_anchor_x: 0.0,
            delay_anchor_y: 0.0,
            delay_active: false,
            delay_holding: false,
            delay_radius_doc: 0.0,
            finish_line: true,
        }
    }

    /// Inicia un nuevo trazo estabilizado
    pub fn begin_stroke(&mut self, x: f32, y: f32, pressure: f32) {
        self.smoothed_x = x;
        self.smoothed_y = y;
        self.raw_last_x = x;
        self.raw_last_y = y;
        self.vel_x = 0.0;
        self.vel_y = 0.0;
        self.total_dist = 0.0;
        self.current_speed = 0.0;
        self.delay_anchor_x = x;
        self.delay_anchor_y = y;
        self.delay_active = false;
        self.delay_holding = false;
        self.delay_radius_doc = 0.0;
        self.finish_line = true;

        self.hist.clear();
        self.hist.push(SmoothPoint { x, y, p: pressure });
        self.emitted_points.clear();
    }

    /// Procesa una muestra bruta del pointer (ratón o lápiz)
    /// Aplica filtrado de jitter, estabilización adaptativa a la velocidad y subdivisión Bézier.
    /// Retorna la cantidad de puntos interpolados emitidos (cada uno stride 3: [x, y, p]).
    pub fn add_raw_point(
        &mut self,
        x: f32,
        y: f32,
        pressure: f32,
        stabilization: f32,
        is_pen: bool,
    ) -> usize {
        self.emitted_points.clear();

        let dxr = x - self.raw_last_x;
        let dyr = y - self.raw_last_y;
        let step_dist = (dxr * dxr + dyr * dyr).sqrt();

        // Rechazo de temblor sub-píxel para evitar apilamiento repetido en reposo
        let min_dist = if is_pen { 0.08 } else { 0.25 };
        if step_dist < min_dist {
            return 0;
        }

        self.raw_last_x = x;
        self.raw_last_y = y;

        self.push_filtered_point(x, y, step_dist, dxr, dyr, pressure, stabilization)
    }

    /// Al soltar el lápiz, emite el segmento final hasta el último punto crudo aceptado:
    /// Bézier cuadrática desde el punto medio (donde quedó el trazo), con control en el último
    /// punto suavizado. Solo remata una vez.
    pub fn flush_tail(&mut self) -> usize {
        self.emitted_points.clear();
        if !self.finish_line {
            let p = self.hist.last().map_or(1.0, |h| h.p);
            self.hist.clear();
            self.hist.push(SmoothPoint {
                x: self.smoothed_x,
                y: self.smoothed_y,
                p,
            });
            return 0;
        }
        if self.hist.len() >= 2 {
            let last = self.hist[self.hist.len() - 1];
            let prev = self.hist[self.hist.len() - 2];
            let mx = (prev.x + last.x) * 0.5;
            let my = (prev.y + last.y) * 0.5;
            let mp = (prev.p + last.p) * 0.5;
            let (rx, ry) = (self.raw_last_x, self.raw_last_y);

            // Subdivisiones según la longitud del polígono de control (acota la curva).
            let len = ((last.x - mx).powi(2) + (last.y - my).powi(2)).sqrt()
                + ((rx - last.x).powi(2) + (ry - last.y).powi(2)).sqrt();
            let subdivisions = ((len / 6.0).ceil() as usize).clamp(2, 32);

            // Desde i = 1: el punto medio ya se emitió.
            for i in 1..=subdivisions {
                let t = (i as f32) / (subdivisions as f32);
                let mt = 1.0 - t;
                let x = mt * mt * mx + 2.0 * mt * t * last.x + t * t * rx;
                let y = mt * mt * my + 2.0 * mt * t * last.y + t * t * ry;
                // La presión no se suaviza: la del último punto es la cruda.
                let p = mt * mp + t * last.p;
                self.emitted_points.extend_from_slice(&[x, y, p]);
            }

            self.smoothed_x = rx;
            self.smoothed_y = ry;
            self.hist.clear();
            self.hist.push(SmoothPoint { x: rx, y: ry, p: last.p });
        } else if self.delay_active && self.hist.len() == 1 {
            let last = self.hist[0];
            let (rx, ry) = (self.raw_last_x, self.raw_last_y);
            let dx = rx - last.x;
            let dy = ry - last.y;
            let len = (dx * dx + dy * dy).sqrt();
            if len > 0.5 {
                let subdivisions = ((len / 6.0).ceil() as usize).clamp(2, 32);
                for i in 1..=subdivisions {
                    let t = (i as f32) / (subdivisions as f32);
                    let x = last.x + dx * t;
                    let y = last.y + dy * t;
                    self.emitted_points.extend_from_slice(&[x, y, last.p]);
                }
                self.smoothed_x = rx;
                self.smoothed_y = ry;
                self.hist.clear();
                self.hist.push(SmoothPoint { x: rx, y: ry, p: last.p });
            }
        }
        self.emitted_points.len() / 3
    }

    pub fn get_emitted_ptr(&self) -> *const f32 {
        self.emitted_points.as_ptr()
    }

    pub fn get_emitted_len(&self) -> usize {
        self.emitted_points.len()
    }

    pub fn get_speed(&self) -> f32 {
        self.current_speed
    }
}

impl StrokeStabilizerCore {
    /// Configura si `flush_tail` completa el tramo restante hasta el puntero al soltar.
    pub fn set_finish_line(&mut self, finish_line: bool) {
        self.finish_line = finish_line;
    }

    /// Posición actual de la punta retrasada del pincel en coordenadas de documento.
    pub fn delayed_tip(&self) -> (f32, f32) {
        (self.smoothed_x, self.smoothed_y)
    }

    /// Centro del círculo de zona muerta en coordenadas de documento.
    pub fn delay_anchor(&self) -> (f32, f32) {
        (self.delay_anchor_x, self.delay_anchor_y)
    }

    /// `true` mientras el puntero permanece dentro del círculo de retraso sin arrastrar la punta.
    pub fn is_delay_holding(&self) -> bool {
        self.delay_holding
    }

    /// `true` si el último movimiento usó círculo de retraso (`delay_radius > 0`).
    pub fn is_delay_active(&self) -> bool {
        self.delay_active
    }

    /// Procesa una muestra aplicando el círculo de zona muerta estilo Krita antes del suavizado.
    #[allow(clippy::too_many_arguments)]
    pub fn add_raw_point_with_delay(
        &mut self,
        x: f32,
        y: f32,
        pressure: f32,
        stabilization: f32,
        delay_radius: f32,
        finish_line: bool,
        is_pen: bool,
    ) -> usize {
        self.finish_line = finish_line;
        if delay_radius <= 0.0 {
            self.delay_active = false;
            self.delay_holding = false;
            self.delay_radius_doc = 0.0;
            return self.add_raw_point(x, y, pressure, stabilization, is_pen);
        }

        self.emitted_points.clear();
        self.delay_active = true;
        self.delay_radius_doc = delay_radius;
        self.raw_last_x = x;
        self.raw_last_y = y;

        let dx = x - self.delay_anchor_x;
        let dy = y - self.delay_anchor_y;
        let dist = (dx * dx + dy * dy).sqrt();
        if dist <= delay_radius {
            self.delay_holding = true;
            return 0;
        }

        self.delay_holding = false;
        let pull = (dist - delay_radius) / dist;
        let step_dx = dx * pull;
        let step_dy = dy * pull;
        let tx = self.delay_anchor_x + step_dx;
        let ty = self.delay_anchor_y + step_dy;
        let step_dist = (step_dx * step_dx + step_dy * step_dy).sqrt();
        let min_dist = if is_pen { 0.08 } else { 0.25 };
        if step_dist < min_dist {
            return 0;
        }
        self.delay_anchor_x = tx;
        self.delay_anchor_y = ty;

        self.push_filtered_point(tx, ty, step_dist, step_dx, step_dy, pressure, stabilization)
    }

    fn push_filtered_point(
        &mut self,
        tx: f32,
        ty: f32,
        step_dist: f32,
        dxv: f32,
        dyv: f32,
        pressure: f32,
        stabilization: f32,
    ) -> usize {
        self.total_dist += step_dist;
        self.vel_x = self.vel_x * 0.55 + dxv * 0.45;
        self.vel_y = self.vel_y * 0.55 + dyv * 0.45;

        let speed = (self.vel_x * self.vel_x + self.vel_y * self.vel_y).sqrt();
        self.current_speed = speed;

        if stabilization <= 0.0 {
            self.smoothed_x = tx;
            self.smoothed_y = ty;
            self.hist.clear();
            self.hist.push(SmoothPoint { x: tx, y: ty, p: pressure });
            self.emitted_points.extend_from_slice(&[tx, ty, pressure]);
            return 1;
        }

        let base_alpha = 1.0 / (1.0 + stabilization * 0.42);
        let speed_norm = ((speed - 2.0) / 36.0).clamp(0.0, 1.0);
        let fast_alpha = (base_alpha * 2.4).min(0.82).max(base_alpha);
        let alpha = base_alpha + (fast_alpha - base_alpha) * (speed_norm * speed_norm);
        self.smoothed_x += (tx - self.smoothed_x) * alpha;
        self.smoothed_y += (ty - self.smoothed_y) * alpha;

        let pt = SmoothPoint {
            x: self.smoothed_x,
            y: self.smoothed_y,
            p: pressure,
        };

        if self.hist.is_empty() {
            self.hist.push(pt);
            return 0;
        }

        let p1 = *self.hist.last().unwrap();
        let p0 = if self.hist.len() >= 2 {
            self.hist[self.hist.len() - 2]
        } else {
            self.hist[0]
        };

        let m1x = (p0.x + p1.x) * 0.5;
        let m1y = (p0.y + p1.y) * 0.5;
        let m1p = (p0.p + p1.p) * 0.5;

        let m2x = (p1.x + pt.x) * 0.5;
        let m2y = (p1.y + pt.y) * 0.5;
        let m2p = (p1.p + pt.p) * 0.5;

        let seg_dist = ((m2x - m1x).powi(2) + (m2y - m1y).powi(2)).sqrt();
        let subdivisions = if seg_dist > 24.0 {
            5
        } else if seg_dist > 8.0 {
            3
        } else {
            2
        };

        for i in 1..=subdivisions {
            let t = (i as f32) / (subdivisions as f32);
            let mt = 1.0 - t;
            let qx = mt * mt * m1x + 2.0 * mt * t * p1.x + t * t * m2x;
            let qy = mt * mt * m1y + 2.0 * mt * t * p1.y + t * t * m2y;
            let qp = m1p + (m2p - m1p) * t;

            self.emitted_points.push(qx);
            self.emitted_points.push(qy);
            self.emitted_points.push(qp);
        }

        self.hist.push(pt);
        if self.hist.len() > 3 {
            self.hist.remove(0);
        }

        self.emitted_points.len() / 3
    }
}
