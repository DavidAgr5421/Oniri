use wasm_bindgen::prelude::*;

#[derive(Clone, Copy, Debug)]
struct SmoothPoint {
    x: f32,
    y: f32,
    p: f32,
}

/// Configuración de estabilización consciente del tiempo, zoom y velocidad.
#[derive(Clone, Copy, Debug)]
pub struct StabilizerConfig {
    /// Nivel de estabilización (0..40; 0 = paso directo sin retraso).
    pub stabilization: f32,
    /// Zoom actual de la vista (doc -> pantalla).
    pub zoom: f32,
    /// Reduce el retraso a alta velocidad (estilo CSP FlickerReductionBySpeed).
    pub by_speed: bool,
    /// Escala el umbral mínimo con el zoom para trazos precisos al acercar.
    pub by_zoom: bool,
    /// Suaviza la presión en fase con la posición suavizada.
    pub smooth_pressure: bool,
    /// Radio del círculo de zona muerta en px de documento (0 = desactivado).
    pub delay_radius_doc: f32,
    /// Al soltar, completa el tramo restante hasta el puntero.
    pub finish_line: bool,
    /// Inercia / afinado suave al levantar el lápiz (0..1).
    pub stickness: f32,
    pub is_pen: bool,
}

impl Default for StabilizerConfig {
    fn default() -> Self {
        Self {
            stabilization: 2.0,
            zoom: 1.0,
            by_speed: true,
            by_zoom: true,
            smooth_pressure: true,
            delay_radius_doc: 0.0,
            finish_line: true,
            stickness: 0.0,
            is_pen: true,
        }
    }
}

/// Motor nativo de estabilización adaptativa de trazo y subdivisión Bézier
#[wasm_bindgen]
pub struct StrokeStabilizerCore {
    smoothed_x: f32,
    smoothed_y: f32,
    smoothed_p: f32,
    raw_last_x: f32,
    raw_last_y: f32,
    vel_x: f32,
    vel_y: f32,
    total_dist: f32,
    current_speed: f32,
    screen_speed_px_s: f32,
    last_time_us: u64,
    emitted_last_x: f32,
    emitted_last_y: f32,
    emitted_last_p: f32,
    prev_tan_x: f32,
    prev_tan_y: f32,
    have_tan: bool,
    raw_vel_x: f32,
    raw_vel_y: f32,
    last_heading: f32,
    have_heading: bool,
    angular_diff: f32,
    hist: Vec<SmoothPoint>,
    emitted_points: Vec<f32>, // Stride 3: [x, y, pressure]
    delay_anchor_x: f32,
    delay_anchor_y: f32,
    delay_active: bool,
    delay_holding: bool,
    delay_radius_doc: f32,
    finish_line: bool,
    stickness: f32,
    used_timed: bool,
    last_zoom: f32,
}

#[wasm_bindgen]
impl StrokeStabilizerCore {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            smoothed_x: 0.0,
            smoothed_y: 0.0,
            smoothed_p: 1.0,
            raw_last_x: 0.0,
            raw_last_y: 0.0,
            vel_x: 0.0,
            vel_y: 0.0,
            total_dist: 0.0,
            current_speed: 0.0,
            screen_speed_px_s: 0.0,
            last_time_us: 0,
            emitted_last_x: 0.0,
            emitted_last_y: 0.0,
            emitted_last_p: 1.0,
            prev_tan_x: 0.0,
            prev_tan_y: 0.0,
            have_tan: false,
            raw_vel_x: 0.0,
            raw_vel_y: 0.0,
            last_heading: 0.0,
            have_heading: false,
            angular_diff: 0.0,
            hist: Vec::with_capacity(4),
            emitted_points: Vec::with_capacity(64),
            delay_anchor_x: 0.0,
            delay_anchor_y: 0.0,
            delay_active: false,
            delay_holding: false,
            delay_radius_doc: 0.0,
            finish_line: true,
            stickness: 0.0,
            used_timed: false,
            last_zoom: 1.0,
        }
    }

    /// Inicia un nuevo trazo estabilizado
    pub fn begin_stroke(&mut self, x: f32, y: f32, pressure: f32) {
        self.smoothed_x = x;
        self.smoothed_y = y;
        self.smoothed_p = pressure;
        self.raw_last_x = x;
        self.raw_last_y = y;
        self.vel_x = 0.0;
        self.vel_y = 0.0;
        self.total_dist = 0.0;
        self.current_speed = 0.0;
        self.screen_speed_px_s = 0.0;
        self.last_time_us = 0;
        self.emitted_last_x = x;
        self.emitted_last_y = y;
        self.emitted_last_p = pressure;
        self.prev_tan_x = 0.0;
        self.prev_tan_y = 0.0;
        self.have_tan = false;
        self.raw_vel_x = 0.0;
        self.raw_vel_y = 0.0;
        self.last_heading = 0.0;
        self.have_heading = false;
        self.angular_diff = 0.0;
        self.delay_anchor_x = x;
        self.delay_anchor_y = y;
        self.delay_active = false;
        self.delay_holding = false;
        self.delay_radius_doc = 0.0;
        self.finish_line = true;
        self.stickness = 0.0;
        self.used_timed = false;
        self.last_zoom = 1.0;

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
    /// Inicia un nuevo trazo con marca de tiempo monótona en microsegundos.
    pub fn begin_stroke_timed(&mut self, x: f32, y: f32, pressure: f32, time_us: u64) {
        self.begin_stroke(x, y, pressure);
        self.last_time_us = time_us;
        self.used_timed = true;
    }

    /// Última posición realmente emitida al motor de pincel (coordenadas de documento).
    pub fn emitted_tip(&self) -> (f32, f32) {
        if self.used_timed {
            (self.emitted_last_x, self.emitted_last_y)
        } else {
            (self.smoothed_x, self.smoothed_y)
        }
    }

    /// Último punto crudo recibido del puntero (coordenadas de documento).
    pub fn raw_last(&self) -> (f32, f32) {
        (self.raw_last_x, self.raw_last_y)
    }

    /// Velocidad suavizada en píxeles de pantalla por segundo.
    pub fn screen_speed_px_s(&self) -> f32 {
        self.screen_speed_px_s
    }

    /// Configura si `flush_tail` completa el tramo restante hasta el puntero al soltar.
    pub fn set_finish_line(&mut self, finish_line: bool) {
        self.finish_line = finish_line;
    }

    /// Genera puntos de una curva Bézier cuadrática desde la punta emitida hasta la punta
    /// predicha (con amortiguación angular > 25° para evitar varillas rectas en curvas cerradas).
    pub fn prediction_points(&self, max_lead_doc: f32, out: &mut Vec<[f32; 2]>) {
        out.clear();
        let (ex, ey) = self.emitted_tip();
        let (rx, ry) = (self.raw_last_x, self.raw_last_y);
        let gap_x = rx - ex;
        let gap_y = ry - ey;
        let gap_len = (gap_x * gap_x + gap_y * gap_y).sqrt();

        let (mut tx, mut ty) = (rx, ry);
        // Solo proyecta hacia adelante si el trazo es rápido y no está girando bruscamente.
        let raw_speed = (self.raw_vel_x * self.raw_vel_x + self.raw_vel_y * self.raw_vel_y).sqrt();
        if max_lead_doc > 0.0 && raw_speed > 120.0 && self.angular_diff < 0.436 {
            let damp = 1.0 - (self.angular_diff / 0.436).clamp(0.0, 1.0);
            let lead = (raw_speed * 0.008 / self.last_zoom.max(0.05)).min(max_lead_doc) * damp;
            tx += (self.raw_vel_x / raw_speed) * lead;
            ty += (self.raw_vel_y / raw_speed) * lead;
        }

        let total_dx = tx - ex;
        let total_dy = ty - ey;
        let total_len = (total_dx * total_dx + total_dy * total_dy).sqrt();
        if total_len < 0.75 || (gap_len < 0.75 && total_len < 1.5) {
            return;
        }

        // Punto de control C: respeta la tangente previa del trazo (C1) acotado a la mitad del hueco.
        let (cx, cy) = if self.have_tan {
            let tl = (self.prev_tan_x * self.prev_tan_x + self.prev_tan_y * self.prev_tan_y).sqrt();
            if tl > 1e-4 {
                let half = total_len * 0.5;
                (ex + (self.prev_tan_x / tl) * half, ey + (self.prev_tan_y / tl) * half)
            } else {
                (self.smoothed_x, self.smoothed_y)
            }
        } else {
            (self.smoothed_x, self.smoothed_y)
        };

        const STEPS: usize = 5;
        out.push([ex, ey]);
        for i in 1..=STEPS {
            let t = i as f32 / STEPS as f32;
            let mt = 1.0 - t;
            let qx = mt * mt * ex + 2.0 * mt * t * cx + t * t * tx;
            let qy = mt * mt * ey + 2.0 * mt * t * cy + t * t * ty;
            out.push([qx, qy]);
        }
    }

    /// Procesa una muestra con filtro exponencial basado en `dt`, velocidad en pantalla y zoom.
    /// Elimina el retraso fijo de 0.5 muestras y mantiene la presión en fase con la posición.
    pub fn add_raw_point_timed(
        &mut self,
        x: f32,
        y: f32,
        pressure: f32,
        time_us: u64,
        cfg: StabilizerConfig,
    ) -> usize {
        self.emitted_points.clear();
        self.used_timed = true;
        self.finish_line = cfg.finish_line;
        self.stickness = cfg.stickness.clamp(0.0, 1.0);
        let zoom = cfg.zoom.max(0.05);
        self.last_zoom = zoom;

        let dt_s = if self.last_time_us > 0 && time_us > self.last_time_us {
            ((time_us - self.last_time_us) as f32 * 1e-6).clamp(0.0005, 0.05)
        } else if time_us == 0 && self.last_time_us == 0 {
            1.0 / 120.0
        } else {
            1.0 / 240.0
        };
        if time_us > self.last_time_us || self.last_time_us == 0 {
            self.last_time_us = time_us;
        }

        let prev_rx = self.raw_last_x;
        let prev_ry = self.raw_last_y;
        self.raw_last_x = x;
        self.raw_last_y = y;

        // Zona muerta opcional (círculo estilo Krita).
        let (tx, ty, step_dx, step_dy) = if cfg.delay_radius_doc > 0.0 {
            self.delay_active = true;
            self.delay_radius_doc = cfg.delay_radius_doc;
            let dx = x - self.delay_anchor_x;
            let dy = y - self.delay_anchor_y;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= cfg.delay_radius_doc {
                self.delay_holding = true;
                return 0;
            }
            self.delay_holding = false;
            let pull = (dist - cfg.delay_radius_doc) / dist;
            let sdx = dx * pull;
            let sdy = dy * pull;
            let nx = self.delay_anchor_x + sdx;
            let ny = self.delay_anchor_y + sdy;
            (nx, ny, sdx, sdy)
        } else {
            self.delay_active = false;
            self.delay_holding = false;
            self.delay_radius_doc = 0.0;
            (x, y, x - prev_rx, y - prev_ry)
        };

        let step_dist = (step_dx * step_dx + step_dy * step_dy).sqrt();
        let base_min = if cfg.is_pen { 0.12 } else { 0.30 };
        let min_dist = if cfg.by_zoom { (base_min / zoom).clamp(0.02, 0.5) } else { base_min };
        if step_dist < min_dist {
            // Restaurar raw_last para acumular micro-desplazamientos lentos sin perderlos.
            self.raw_last_x = prev_rx;
            self.raw_last_y = prev_ry;
            return 0;
        }
        if cfg.delay_radius_doc > 0.0 {
            self.delay_anchor_x = tx;
            self.delay_anchor_y = ty;
        }

        // Velocidad real en px de pantalla / segundo (invariante a frecuencia y zoom).
        let raw_dx = x - prev_rx;
        let raw_dy = y - prev_ry;
        let inst_vx = (raw_dx * zoom) / dt_s;
        let inst_vy = (raw_dy * zoom) / dt_s;
        let speed_alpha = 1.0 - (-dt_s / 0.025).exp();
        self.raw_vel_x += (inst_vx - self.raw_vel_x) * speed_alpha;
        self.raw_vel_y += (inst_vy - self.raw_vel_y) * speed_alpha;
        let inst_speed = ((step_dist * zoom) / dt_s).min(8000.0);
        self.screen_speed_px_s += (inst_speed - self.screen_speed_px_s) * speed_alpha;
        self.current_speed = self.screen_speed_px_s;
        self.total_dist += step_dist;

        let heading = step_dy.atan2(step_dx);
        if self.have_heading {
            let mut diff = heading - self.last_heading;
            diff = (diff + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            self.angular_diff = diff.abs();
        } else {
            self.angular_diff = 0.0;
            self.have_heading = true;
        }
        self.last_heading = heading;

        if cfg.stabilization <= 0.0 {
            self.smoothed_x = tx;
            self.smoothed_y = ty;
            self.smoothed_p = pressure;
            self.prev_tan_x = tx - self.emitted_last_x;
            self.prev_tan_y = ty - self.emitted_last_y;
            self.have_tan = step_dist > 0.25;
            self.emitted_last_x = tx;
            self.emitted_last_y = ty;
            self.emitted_last_p = pressure;
            self.hist.clear();
            self.hist.push(SmoothPoint { x: tx, y: ty, p: pressure });
            self.emitted_points.extend_from_slice(&[tx, ty, pressure]);
            return 1;
        }

        // Constante de tiempo calibrada contra CSP FlickerReduction (2 => ~6ms, 6 => ~19ms, 20 => ~64ms).
        let base_tau = (cfg.stabilization * 0.0032).clamp(0.0, 0.16);
        let eff_tau = if cfg.by_speed {
            let speed_norm = ((self.screen_speed_px_s - 180.0) / 1400.0).clamp(0.0, 1.0);
            base_tau * (1.0 - 0.72 * speed_norm * speed_norm)
        } else {
            base_tau
        };
        let alpha = (1.0 - (-dt_s / eff_tau.max(1e-4)).exp()).clamp(0.02, 1.0);

        self.smoothed_x += (tx - self.smoothed_x) * alpha;
        self.smoothed_y += (ty - self.smoothed_y) * alpha;
        // Presión co-temporal: filtrada con el mismo ritmo (con suelo 0.35 para no embotar toques rápidos).
        self.smoothed_p = if cfg.smooth_pressure {
            self.smoothed_p + (pressure - self.smoothed_p) * alpha.max(0.35)
        } else {
            pressure
        };

        // Emisión Hermite / Bézier cuadrática que llega HASTA la punta suavizada actual
        // (sin el retraso permanente de 0.5 muestras del punto medio).
        let (x0, y0, p0) = (self.emitted_last_x, self.emitted_last_y, self.emitted_last_p);
        let (x1, y1, p1) = (self.smoothed_x, self.smoothed_y, self.smoothed_p);
        let seg_dx = x1 - x0;
        let seg_dy = y1 - y0;
        let seg_len = (seg_dx * seg_dx + seg_dy * seg_dy).sqrt();
        if seg_len < 1e-4 {
            return 0;
        }

        let (cx, cy) = if self.have_tan {
            let tlen = (self.prev_tan_x * self.prev_tan_x + self.prev_tan_y * self.prev_tan_y).sqrt();
            if tlen > 1e-4 {
                // Acotar el mango de control a <= 0.45 * seg_len evita sobrepaso en giros cerrados.
                let handle = (seg_len * 0.35).min(tlen * 0.5);
                let dir_dot = (self.prev_tan_x * seg_dx + self.prev_tan_y * seg_dy) / (tlen * seg_len);
                let w = dir_dot.clamp(0.0, 1.0);
                let mx = (x0 + x1) * 0.5;
                let my = (y0 + y1) * 0.5;
                let hx = x0 + (self.prev_tan_x / tlen) * handle;
                let hy = y0 + (self.prev_tan_y / tlen) * handle;
                (mx + (hx - mx) * w, my + (hy - my) * w)
            } else {
                ((x0 + x1) * 0.5, (y0 + y1) * 0.5)
            }
        } else {
            ((x0 + x1) * 0.5, (y0 + y1) * 0.5)
        };

        let subdivisions = if seg_len > 24.0 {
            5
        } else if seg_len > 8.0 {
            3
        } else {
            2
        };

        for i in 1..=subdivisions {
            let t = i as f32 / subdivisions as f32;
            let mt = 1.0 - t;
            let qx = mt * mt * x0 + 2.0 * mt * t * cx + t * t * x1;
            let qy = mt * mt * y0 + 2.0 * mt * t * cy + t * t * y1;
            let qp = p0 + (p1 - p0) * t;
            self.emitted_points.extend_from_slice(&[qx, qy, qp]);
        }

        // Tangente saliente en x1 para continuidad C1 con el siguiente segmento.
        self.prev_tan_x = x1 - cx;
        self.prev_tan_y = y1 - cy;
        self.have_tan = true;
        self.emitted_last_x = x1;
        self.emitted_last_y = y1;
        self.emitted_last_p = p1;

        self.hist.push(SmoothPoint { x: x1, y: y1, p: p1 });
        if self.hist.len() > 3 {
            self.hist.remove(0);
        }

        self.emitted_points.len() / 3
    }

    /// Remata el trazo desde la última punta emitida hasta la coordenada cruda final.
    /// Aplica afinado suave al levantar si `stickness > 0` y el trazo terminó rápido.
    pub fn flush_tail_timed(&mut self) -> usize {
        if !self.used_timed {
            return self.flush_tail();
        }
        self.emitted_points.clear();
        if !self.finish_line {
            return 0;
        }
        let (x0, y0, p0) = (self.emitted_last_x, self.emitted_last_y, self.emitted_last_p);
        let (rx, ry) = (self.raw_last_x, self.raw_last_y);
        let dx = rx - x0;
        let dy = ry - y0;
        let len = (dx * dx + dy * dy).sqrt();
        if len <= 0.35 {
            return 0;
        }
        // Con stickness y trazo rápido, el final se afina suavemente hacia el punto de despegue.
        let speed_k = ((self.screen_speed_px_s - 250.0) / 1000.0).clamp(0.0, 1.0);
        let taper = (self.stickness * speed_k).clamp(0.0, 1.0);
        let end_p = p0 * (1.0 - taper * 0.78);

        let (cx, cy) = if self.have_tan {
            let tl = (self.prev_tan_x * self.prev_tan_x + self.prev_tan_y * self.prev_tan_y).sqrt();
            if tl > 1e-4 {
                let handle = len * 0.45;
                let dir_dot = (self.prev_tan_x * dx + self.prev_tan_y * dy) / (tl * len);
                let w = dir_dot.clamp(0.0, 1.0);
                let mx = (x0 + rx) * 0.5;
                let my = (y0 + ry) * 0.5;
                (mx + (x0 + self.prev_tan_x / tl * handle - mx) * w, my + (y0 + self.prev_tan_y / tl * handle - my) * w)
            } else {
                ((x0 + rx) * 0.5, (y0 + ry) * 0.5)
            }
        } else {
            ((x0 + rx) * 0.5, (y0 + ry) * 0.5)
        };

        let subdivisions = ((len / 6.0).ceil() as usize).clamp(2, 32);
        for i in 1..=subdivisions {
            let t = i as f32 / subdivisions as f32;
            let mt = 1.0 - t;
            let qx = mt * mt * x0 + 2.0 * mt * t * cx + t * t * rx;
            let qy = mt * mt * y0 + 2.0 * mt * t * cy + t * t * ry;
            let qp = p0 + (end_p - p0) * (t * t);
            self.emitted_points.extend_from_slice(&[qx, qy, qp]);
        }

        self.smoothed_x = rx;
        self.smoothed_y = ry;
        self.smoothed_p = end_p;
        self.emitted_last_x = rx;
        self.emitted_last_y = ry;
        self.emitted_last_p = end_p;
        self.emitted_points.len() / 3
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

    /// Procesa una muestra aplicando el círculo de zona muerta antes del suavizado.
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
