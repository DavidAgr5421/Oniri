//! Metricas de rendimiento en vivo (FPS, tiempos de frame, trazo, RAM).
//! Sin asignaciones en la ruta caliente: todo usa buffers circulares fijos.

use std::time::Instant;

const FRAME_RING: usize = 240;
const SAMPLE_RING: usize = 120;
const FPS_WINDOW_SECS: f32 = 1.0;
const RAM_REFRESH_MS: u128 = 250;

/// Buffer circular de tamano fijo para muestras f32.
struct Ring<const N: usize> {
    buf: [f32; N],
    len: usize,
    head: usize,
}

impl<const N: usize> Ring<N> {
    fn new() -> Self {
        Self { buf: [0.0; N], len: 0, head: 0 }
    }
    fn push(&mut self, v: f32) {
        self.buf[self.head] = v;
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
    }
    fn avg(&self) -> f32 {
        if self.len == 0 {
            return 0.0;
        }
        self.buf[..self.len].iter().sum::<f32>() / self.len as f32
    }
    /// Percentil (0..1) usando un arreglo en pila, sin heap.
    fn percentile(&self, p: f32) -> f32 {
        if self.len == 0 {
            return 0.0;
        }
        let mut tmp = [0.0f32; N];
        tmp[..self.len].copy_from_slice(&self.buf[..self.len]);
        let s = &mut tmp[..self.len];
        s.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let idx = ((self.len as f32 * p).ceil() as usize).clamp(1, self.len) - 1;
        s[idx]
    }
}

/// Copia plana de todas las metricas actuales.
#[derive(Clone, Copy, Debug, Default)]
pub struct MetricsSnapshot {
    pub fps: f32,
    pub frame_ms_avg: f32,
    pub frame_ms_p99: f32,
    pub stroke_ms_avg: f32,
    pub stroke_ms_max: f32,
    pub composite_ms_avg: f32,
    pub upload_ms_avg: f32,
    pub upload_kb_avg: f32,
    pub ram_mb: f32,
    pub peak_ram_mb: f32,
    pub frames_total: u64,
}

impl MetricsSnapshot {
    /// Serializa a JSON escrito a mano (sin serde).
    pub fn to_json(&self) -> String {
        let f = |v: f32| if v.is_finite() { v } else { 0.0 };
        format!(
            "{{\"fps\":{:.2},\"frame_ms_avg\":{:.3},\"frame_ms_p99\":{:.3},\"stroke_ms_avg\":{:.3},\"stroke_ms_max\":{:.3},\"composite_ms_avg\":{:.3},\"upload_ms_avg\":{:.3},\"upload_kb_avg\":{:.2},\"ram_mb\":{:.1},\"peak_ram_mb\":{:.1},\"frames_total\":{}}}",
            f(self.fps), f(self.frame_ms_avg), f(self.frame_ms_p99), f(self.stroke_ms_avg),
            f(self.stroke_ms_max), f(self.composite_ms_avg), f(self.upload_ms_avg),
            f(self.upload_kb_avg), f(self.ram_mb), f(self.peak_ram_mb), self.frames_total
        )
    }
}

/// Recolector de metricas. Llamar `begin_frame`/`end_frame` alrededor de `App::update`.
pub struct Metrics {
    start: Instant,
    frame_begin: Option<Instant>,
    /// Instantes (segundos desde `start`) de inicio de frame, para FPS.
    starts: Ring<FRAME_RING>,
    frame_ms: Ring<FRAME_RING>,
    stroke: Ring<SAMPLE_RING>,
    stroke_max: f32,
    composite: Ring<SAMPLE_RING>,
    upload_ms: Ring<SAMPLE_RING>,
    upload_kb: Ring<SAMPLE_RING>,
    ram_mb: f32,
    peak_ram_mb: f32,
    ram_checked: Option<Instant>,
    frames_total: u64,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            frame_begin: None,
            starts: Ring::new(),
            frame_ms: Ring::new(),
            stroke: Ring::new(),
            stroke_max: 0.0,
            composite: Ring::new(),
            upload_ms: Ring::new(),
            upload_kb: Ring::new(),
            ram_mb: 0.0,
            peak_ram_mb: 0.0,
            ram_checked: None,
            frames_total: 0,
        }
    }

    /// Llamar una vez al inicio de `App::update`.
    pub fn begin_frame(&mut self) {
        let now = Instant::now();
        self.starts.push(now.duration_since(self.start).as_secs_f32());
        self.frame_begin = Some(now);
    }

    /// Llamar una vez al final de `App::update`.
    pub fn end_frame(&mut self) {
        if let Some(b) = self.frame_begin.take() {
            self.frame_ms.push(b.elapsed().as_secs_f32() * 1000.0);
        }
        self.frames_total += 1;
        self.refresh_ram();
    }

    /// Registra el costo (ms) de un paso de procesamiento de trazo.
    pub fn record_stroke_ms(&mut self, ms: f32) {
        self.stroke.push(ms);
        if ms > self.stroke_max {
            self.stroke_max = ms;
        }
    }

    /// Registra el costo (ms) de una composicion.
    pub fn record_composite_ms(&mut self, ms: f32) {
        self.composite.push(ms);
    }

    /// Registra una subida a GPU: duracion (ms) y bytes.
    pub fn record_upload(&mut self, ms: f32, bytes: usize) {
        self.upload_ms.push(ms);
        self.upload_kb.push(bytes as f32 / 1024.0);
    }

    /// FPS promedio sobre los intervalos de inicio de frame de ~1s.
    pub fn fps(&self) -> f32 {
        let n = self.starts.len;
        if n < 2 {
            return 0.0;
        }
        let newest_idx = (self.starts.head + FRAME_RING - 1) % FRAME_RING;
        let newest = self.starts.buf[newest_idx];
        let mut oldest = newest;
        let mut count = 0usize;
        for i in 1..n {
            let t = self.starts.buf[(newest_idx + FRAME_RING - i) % FRAME_RING];
            if newest - t > FPS_WINDOW_SECS {
                break;
            }
            oldest = t;
            count = i;
        }
        let dt = newest - oldest;
        if count == 0 || dt <= 0.0 {
            0.0
        } else {
            count as f32 / dt
        }
    }

    /// Tiempo CPU promedio (ms) entre begin/end.
    pub fn frame_ms_avg(&self) -> f32 {
        self.frame_ms.avg()
    }

    /// Percentil 99 (ms) de los ultimos 240 frames.
    pub fn frame_ms_p99(&self) -> f32 {
        self.frame_ms.percentile(0.99)
    }

    /// RAM fisica (working set) en MB, refrescada como maximo cada 250 ms.
    pub fn ram_mb(&self) -> f32 {
        self.ram_mb
    }

    fn refresh_ram(&mut self) {
        let due = match self.ram_checked {
            Some(t) => t.elapsed().as_millis() >= RAM_REFRESH_MS,
            None => true,
        };
        if due {
            self.ram_checked = Some(Instant::now());
            if let Some(s) = memory_stats::memory_stats() {
                self.ram_mb = s.physical_mem as f32 / (1024.0 * 1024.0);
                if self.ram_mb > self.peak_ram_mb {
                    self.peak_ram_mb = self.ram_mb;
                }
            }
        }
    }

    /// Copia de todos los valores actuales.
    pub fn snapshot(&self) -> MetricsSnapshot {
        MetricsSnapshot {
            fps: self.fps(),
            frame_ms_avg: self.frame_ms_avg(),
            frame_ms_p99: self.frame_ms_p99(),
            stroke_ms_avg: self.stroke.avg(),
            stroke_ms_max: self.stroke_max,
            composite_ms_avg: self.composite.avg(),
            upload_ms_avg: self.upload_ms.avg(),
            upload_kb_avg: self.upload_kb.avg(),
            ram_mb: self.ram_mb,
            peak_ram_mb: self.peak_ram_mb,
            frames_total: self.frames_total,
        }
    }

    /// Overlay compacto arriba a la derecha de `rect`.
    pub fn draw_overlay(&self, painter: &egui::Painter, rect: egui::Rect) {
        use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, Vec2};
        let s = self.snapshot();
        let accent = crate::theme::palette::ACCENT_PURPLE();
        let text = crate::theme::palette::TEXT();
        let font = FontId::monospace(10.5);
        let rows: [(&str, String); 7] = [
            ("FPS    ", format!("{:.0}", s.fps)),
            ("frame  ", format!("{:.2} / p99 {:.2} ms", s.frame_ms_avg, s.frame_ms_p99)),
            ("stroke ", format!("{:.2} (max {:.2}) ms", s.stroke_ms_avg, s.stroke_ms_max)),
            ("comp   ", format!("{:.2} ms", s.composite_ms_avg)),
            ("upload ", format!("{:.2} ms {:.0} KB", s.upload_ms_avg, s.upload_kb_avg)),
            ("RAM    ", format!("{:.0} MB (peak {:.0})", s.ram_mb, s.peak_ram_mb)),
            ("frames ", format!("{}", s.frames_total)),
        ];
        let line_h = 13.0;
        let pad = 6.0;
        let width = 232.0;
        let height = pad * 2.0 + line_h * rows.len() as f32;
        let min = Pos2::new(rect.right() - width - 8.0, rect.top() + 8.0);
        let bx = Rect::from_min_size(min, Vec2::new(width, height));
        painter.rect_filled(bx, 6.0, {
            let b = crate::theme::palette::BG_DEEP();
            Color32::from_rgba_unmultiplied(b.r(), b.g(), b.b(), 220)
        });
        painter.rect_stroke(
            bx,
            6.0,
            Stroke::new(1.0_f32, crate::theme::palette::ACCENT_PURPLE().gamma_multiply(0.27)),
            egui::StrokeKind::Inside,
        );
        for (i, (label, val)) in rows.iter().enumerate() {
            let y = bx.top() + pad + i as f32 * line_h;
            let lx = bx.left() + pad;
            let r = painter.text(Pos2::new(lx, y), Align2::LEFT_TOP, *label, font.clone(), accent);
            painter.text(Pos2::new(r.right(), y), Align2::LEFT_TOP, val, font.clone(), text);
        }
    }
}
