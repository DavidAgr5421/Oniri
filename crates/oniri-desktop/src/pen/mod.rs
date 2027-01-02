//! Lápiz y tableta: muestras completas (presión, inclinación, giro, borrador) y ajustes globales.
//!
//! winit 0.30 solo entrega posición y presión (y repite la presión del último mensaje en todo el
//! historial coalescido), así que en Windows se leen las muestras con un gancho de mensajes
//! (`win.rs`). `WM_POINTERDOWN/UPDATE/UP` son mensajes *publicados* (posted), por lo que pasan por
//! `PeekMessageW` y el gancho `with_msg_hook` los ve antes de que winit los despache. Los
//! `WM_POINTERENTER/LEAVE` son *enviados* (no pasan por el gancho), pero no se necesitan.
//!
//! Uso: [`install`] antes de `eframe::run_native`; la app vacía el búfer una vez por frame con
//! [`drain_entries`] (la UI no debe vaciarlo: lee `OniriApp::pen_live`).
//!
//! # Correspondencia con `egui::Event::Touch`
//! El id del `Touch` de egui es el `pointerId` de Windows, así que las muestras se agrupan por id
//! (un dedo no tiene muestras de lápiz y no se confunde). Dentro de un id ambas secuencias van en
//! orden cronológico y normalmente tienen la misma longitud (winit emite un `Touch` por entrada
//! del historial). Si difieren (entrada descartada por winit, historial > 64, búfer lleno) el
//! reparto es proporcional y anclado por el final: el último evento recibe la última muestra y
//! nunca se retrocede (ver [`matched_index`]).

use crate::brush_engine::Curve;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::Path;

#[cfg(windows)]
mod win;
#[cfg(windows)]
mod wintab;
#[cfg(target_os = "linux")]
mod wayland;

/// Capacidad fija del búfer de muestras (más de 2 s de un lápiz a 240 Hz).
pub const CAPACITY: usize = 512;
/// Identificador reservado para muestras provenientes del controlador Wintab.
#[cfg_attr(not(windows), allow(dead_code))]
pub const WINTAB_POINTER_ID: u64 = u64::MAX - 1;
/// Inclinación (0..1) por debajo de la cual la dirección no es fiable (≈ 2.7°).
pub const TILT_MIN: f32 = 0.03;
/// Máximo de puntos aceptados en la curva leída de disco.
const MAX_CURVE_POINTS: usize = 32;
/// `pen.json` ocupa menos de 1 KB; un archivo mucho mayor se considera corrupto.
const MAX_FILE_BYTES: u64 = 16 * 1024;

/// Reloj monótono compartido en microsegundos para marcas de tiempo del lápiz.
pub fn now_us() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

/// Una muestra del lápiz.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PenSample {
    /// Presión cruda 0..1 (puede ser 0: lápiz flotando o apoyándose). Un lápiz sin sensor de
    /// presión informa 1 mientras toca.
    pub pressure: f32,
    /// -90..90 grados; positivo = inclinado hacia la derecha.
    pub tilt_x_deg: f32,
    /// -90..90 grados; positivo = inclinado hacia el usuario (abajo en pantalla).
    pub tilt_y_deg: f32,
    /// Giro sobre el eje del lápiz, 0..359 en sentido horario (0 si no se informa).
    pub rotation_deg: f32,
    /// Extremo borrador (lápiz invertido o borrador apoyado).
    pub eraser: bool,
    /// Botón lateral pulsado.
    pub barrel: bool,
    /// Tocando la tableta (false = flotando).
    pub in_contact: bool,
    /// Coordenadas sub-píxel de cliente en píxeles físicos (`None` si no están disponibles).
    pub client_pos_px: Option<[f32; 2]>,
    /// Marca de tiempo monótona en microsegundos (`0` si es sintética).
    pub time_us: u64,
}

impl PenSample {
    /// Vector horizontal (x derecha, y abajo) de la dirección del lápiz para una altura 1:
    /// `(tan tiltX, tan tiltY)`. Los ángulos se recortan a ±89.9° para evitar el infinito.
    fn lean(&self) -> (f32, f32) {
        let t = |d: f32| if d.is_finite() { d.clamp(-89.9, 89.9).to_radians().tan() } else { 0.0 };
        (t(self.tilt_x_deg), t(self.tilt_y_deg))
    }

    /// 0 = vertical, 1 = tumbado. `tiltX/tiltY` son los ángulos de las proyecciones del lápiz en
    /// los planos XZ e YZ, así que su dirección es `(tan tx, tan ty, 1)` y el ángulo respecto a la
    /// vertical es `θ = atan(√(tan² tx + tan² ty))`; se devuelve `θ / 90°`.
    pub fn tilt_amount(&self) -> f32 {
        let (x, y) = self.lean();
        (x.hypot(y).atan() / std::f32::consts::FRAC_PI_2).clamp(0.0, 1.0)
    }

    /// Dirección hacia la que se inclina el lápiz, en pantalla: `atan2(tan ty, tan tx)`; 0 = a la
    /// derecha, π/2 = abajo (mismo sentido que los ángulos del motor). Vertical = 0.
    pub fn azimuth_rad(&self) -> f32 {
        let (x, y) = self.lean();
        if x == 0.0 && y == 0.0 {
            0.0
        } else {
            y.atan2(x)
        }
    }
}

/// Muestra etiquetada con el `pointerId` (= `egui::TouchId`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PenEntry {
    pub pointer_id: u64,
    pub sample: PenSample,
}

/// Inclinación aplicada al motor.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StrokeTilt {
    /// 0..1.
    pub amount: f32,
    /// Radianes (en pantalla o en documento, según el contexto).
    pub azimuth: f32,
}

impl StrokeTilt {
    /// Interpola hacia `to` (`t` en 0..1); la dirección va por el arco corto. Desde un lápiz
    /// vertical se toma directamente la dirección de destino.
    pub fn lerp(self, to: Self, t: f32) -> Self {
        use std::f32::consts::{PI, TAU};
        let azimuth = if self.amount <= TILT_MIN {
            to.azimuth
        } else if to.amount <= TILT_MIN {
            self.azimuth
        } else {
            self.azimuth + ((to.azimuth - self.azimuth + PI).rem_euclid(TAU) - PI) * t
        };
        Self { amount: self.amount + (to.amount - self.amount) * t, azimuth }
    }
}

/// Búfer de capacidad fija: al llenarse descarta lo más viejo.
struct Ring(VecDeque<PenEntry>);

impl Ring {
    fn new() -> Self {
        Self(VecDeque::with_capacity(CAPACITY))
    }
    fn push(&mut self, e: PenEntry) {
        if self.0.len() >= CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back(e);
    }
}

thread_local! {
    // El gancho y `App::update` corren en el mismo hilo (el del bucle de eventos).
    static QUEUE: RefCell<Ring> = RefCell::new(Ring::new());
}

#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn push(e: PenEntry) {
    QUEUE.with(|q| {
        if let Ok(mut q) = q.try_borrow_mut() {
            q.push(e);
        }
    });
}

#[cfg(test)]
pub(crate) fn push_test_entry(e: PenEntry) {
    push(e);
}

/// Instala la captura del lápiz (fuera de Windows no hace nada).
pub fn install(options: &mut eframe::NativeOptions) {
    #[cfg(windows)]
    win::install(options);
    #[cfg(not(windows))]
    let _ = options;
}

/// Backend preferido para lectura de tableta en Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum TabletApi {
    #[default]
    Auto = 0,
    WindowsInk = 1,
    Wintab = 2,
}

impl TabletApi {
    pub fn label(self) -> &'static str {
        match self {
            TabletApi::Auto => "Automático (Windows Ink / Wintab)",
            TabletApi::WindowsInk => "Windows Ink (WM_POINTER)",
            TabletApi::Wintab => "Wintab (wintab32.dll)",
        }
    }
}

/// Fuente activa de muestras de lápiz reportada en diagnósticos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PenSource {
    #[default]
    None,
    WindowsInk,
    Wintab,
    Wayland,
}

impl PenSource {
    pub fn short_label(self) -> &'static str {
        match self {
            PenSource::None => "Sin detectar",
            PenSource::WindowsInk => "Windows Ink",
            PenSource::Wintab => "Wintab",
            PenSource::Wayland => "Wayland",
        }
    }
}

/// Estado técnico del subsistema de tableta (mostrado en "Lápiz y tableta" y reportes de error).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabletDiagnostics {
    pub api: TabletApi,
    pub active_source: PenSource,
    pub wintab_dll_found: bool,
    pub wintab_context_open: bool,
    pub device_name: Option<String>,
    pub pressure_levels: u32,
    pub winink_packets: u64,
    pub wintab_packets: u64,
}

/// Arranca el lector nativo de tableta una vez creada la ventana (Windows Wintab o Wayland tablet-v2).
pub fn start(cc: &eframe::CreationContext) {
    #[cfg(windows)]
    win::start(cc);
    #[cfg(target_os = "linux")]
    wayland::start(cc);
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = cc;
}

/// Detiene el lector nativo de tableta antes de cerrar la ventana.
pub fn shutdown() {
    #[cfg(windows)]
    win::shutdown();
    #[cfg(target_os = "linux")]
    wayland::shutdown();
}

/// Activa o desactiva el temporizador de alta precisión (1 ms) en Windows durante trazos activos.
pub fn set_high_res_timer(active: bool) {
    #[cfg(windows)]
    win::set_high_res_timer(active);
    #[cfg(not(windows))]
    let _ = active;
}

/// Aplica en caliente los ajustes de backend de tableta sin reiniciar.
pub fn apply_settings(settings: &PenSettings) {
    #[cfg(windows)]
    win::apply_mode(settings.tablet_api);
    #[cfg(not(windows))]
    let _ = settings;
}

/// Diagnóstico actual del controlador de tableta.
pub fn diagnostics() -> TabletDiagnostics {
    #[cfg(windows)]
    {
        win::diagnostics()
    }
    #[cfg(target_os = "linux")]
    {
        TabletDiagnostics {
            active_source: PenSource::Wayland,
            ..Default::default()
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        TabletDiagnostics::default()
    }
}

/// Inyecta las muestras nativas del lápiz en `egui::RawInput` antes de procesar el frame.
pub fn inject_raw_input(ctx: &egui::Context, raw_input: &mut egui::RawInput) {
    #[cfg(target_os = "linux")]
    wayland::inject_raw_input(ctx, raw_input);
    #[cfg(not(target_os = "linux"))]
    let _ = (ctx, raw_input);
}

/// Mueve las muestras pendientes (orden cronológico) al final de `out`. Llamar desde el hilo de
/// la interfaz. Con un `out` vaciado en cada frame y capacidad [`CAPACITY`], no reserva memoria.
#[allow(dead_code)]
pub fn drain_into(out: &mut Vec<PenSample>) {
    QUEUE.with(|q| out.extend(q.borrow_mut().0.drain(..).map(|e| e.sample)));
}

/// Como [`drain_into`] pero conserva el id de puntero (lo usa la app; ambas vacían el mismo búfer).
pub fn drain_entries(out: &mut Vec<PenEntry>) {
    QUEUE.with(|q| out.extend(q.borrow_mut().0.drain(..)));
}

/// Índice (0..m) de la muestra para el evento `k` de `n` del mismo puntero.
pub fn matched_index(k: usize, n: usize, m: usize) -> Option<usize> {
    if m == 0 || k >= n {
        return None;
    }
    Some(m - 1 - (n - 1 - k) * m / n)
}

/// Muestra que corresponde al evento `k` de los `n` eventos `Touch` del puntero `id` en el frame.
pub fn sample_for(entries: &[PenEntry], id: u64, k: usize, n: usize) -> Option<PenSample> {
    let of_id = || entries.iter().filter(|e| e.pointer_id == id);
    let i = matched_index(k, n, of_id().count())?;
    of_id().nth(i).map(|e| e.sample)
}

/// Muestra para eventos de puntero acoplados a ratón (p. ej. Wintab `CXO_SYSTEM` o drivers que
/// separan `WM_POINTER*` y `WM_LBUTTONDOWN` en frames distintos).
pub fn sample_for_mouse(entries: &[PenEntry], k: usize, n: usize) -> Option<PenSample> {
    let i = matched_index(k, n, entries.len())?;
    entries.get(i).map(|e| e.sample)
}

fn default_true() -> bool {
    true
}

/// Ajustes globales del lápiz (`%APPDATA%\Oniri\pen.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PenSettings {
    /// Curva global de presión (entrada cruda → presión del motor).
    pub curve: Curve,
    /// Usar la inclinación del lápiz.
    pub use_tilt: bool,
    /// El extremo borrador del lápiz borra.
    pub eraser_end: bool,
    /// Backend preferido en Windows (`Auto` usa Windows Ink y cae automáticamente a Wintab).
    pub tablet_api: TabletApi,
    /// Vista previa curva de baja latencia entre la tinta confirmada y el cursor.
    #[serde(default = "default_true")]
    pub stroke_prediction: bool,
    /// Temporizador de alta precisión (1 ms) durante trazos activos en Windows.
    #[serde(default = "default_true")]
    pub low_latency_timer: bool,
}

impl Default for PenSettings {
    fn default() -> Self {
        Self {
            curve: Curve::linear(),
            use_tilt: true,
            eraser_end: true,
            tablet_api: TabletApi::Auto,
            stroke_prediction: true,
            low_latency_timer: true,
        }
    }
}

impl PenSettings {
    /// Presión cruda → presión efectiva (curva global).
    pub fn map_pressure(&self, raw: f32) -> f32 {
        let raw = if raw.is_finite() { raw.clamp(0.0, 1.0) } else { 0.0 };
        self.curve.eval(raw).clamp(0.0, 1.0)
    }

    /// Presión de un evento `Touch`. Con muestra propia (`pen`) manda ella, aunque sea 0. Sin
    /// muestra: un puntero ya reconocido como sensible a la presión (`known_pen`) trata "sin dato"
    /// como 0; un dedo (o dispositivo sin presión) sin dato o con 0 vale 1, como el ratón.
    pub fn touch_pressure(&self, pen: Option<&PenSample>, force: Option<f32>, known_pen: bool) -> f32 {
        match pen {
            Some(p) => self.map_pressure(p.pressure),
            None if known_pen => self.map_pressure(force.unwrap_or(0.0)),
            None => force.filter(|f| *f > 0.0).map_or(1.0, |f| f.min(1.0)),
        }
    }

    fn from_json(text: &str) -> Self {
        let mut s: Self = serde_json::from_str(text).unwrap_or_default();
        s.curve.pts.truncate(MAX_CURVE_POINTS);
        s.curve.sanitize();
        s
    }

    fn path() -> std::path::PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("pen.json")
    }

    fn load_from(path: &Path) -> Self {
        use std::io::Read;
        let read = || -> std::io::Result<String> {
            let mut text = String::new();
            std::fs::File::open(path)?.take(MAX_FILE_BYTES).read_to_string(&mut text)?;
            Ok(text)
        };
        read().map_or_else(|_| Self::default(), |t| Self::from_json(&t))
    }

    /// Lee los ajustes; archivo ausente o corrupto = valores por defecto.
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    /// Guarda los ajustes.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};

    fn tilted(x: f32, y: f32) -> PenSample {
        PenSample { tilt_x_deg: x, tilt_y_deg: y, ..Default::default() }
    }

    #[test]
    fn tilt_amount_from_both_axes() {
        assert_eq!(tilted(0.0, 0.0).tilt_amount(), 0.0);
        assert!((tilted(45.0, 0.0).tilt_amount() - 0.5).abs() < 1e-4);
        assert!((tilted(0.0, -45.0).tilt_amount() - 0.5).abs() < 1e-4);
        // 45° en ambos ejes: atan(√2) = 54.7356°.
        assert!((tilted(45.0, 45.0).tilt_amount() - 54.7356 / 90.0).abs() < 1e-4);
        assert!(tilted(90.0, 0.0).tilt_amount() > 0.99);
        assert!(tilted(90.0, 90.0).tilt_amount() <= 1.0);
        assert_eq!(tilted(f32::NAN, 0.0).tilt_amount(), 0.0);
    }

    #[test]
    fn azimuth_is_screen_space_y_down() {
        assert_eq!(tilted(0.0, 0.0).azimuth_rad(), 0.0);
        assert!(tilted(30.0, 0.0).azimuth_rad().abs() < 1e-5);
        assert!((tilted(0.0, 30.0).azimuth_rad() - FRAC_PI_2).abs() < 1e-5);
        assert!((tilted(0.0, -30.0).azimuth_rad() + FRAC_PI_2).abs() < 1e-5);
        assert!((tilted(-30.0, 0.0).azimuth_rad().abs() - PI).abs() < 1e-5);
        assert!((tilted(30.0, 30.0).azimuth_rad() - FRAC_PI_4).abs() < 1e-5);
    }

    #[test]
    fn tilt_lerp_takes_short_arc() {
        let a = StrokeTilt { amount: 0.5, azimuth: PI - 0.1 };
        let b = StrokeTilt { amount: 0.7, azimuth: -PI + 0.1 };
        let m = a.lerp(b, 0.5);
        assert!((m.amount - 0.6).abs() < 1e-5);
        assert!((m.azimuth - PI).abs() < 1e-5);
        assert_eq!(StrokeTilt::default().lerp(b, 0.5).azimuth, b.azimuth);
    }

    #[test]
    fn curve_maps_pressure() {
        let mut s = PenSettings::default();
        assert_eq!(s.map_pressure(0.0), 0.0);
        assert_eq!(s.map_pressure(0.3), 0.3);
        assert_eq!(s.map_pressure(7.0), 1.0);
        assert_eq!(s.map_pressure(f32::NAN), 0.0);
        s.curve = Curve::from_points(&[(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)]);
        assert!((s.map_pressure(0.25) - 0.4).abs() < 1e-5);
    }

    #[test]
    fn pressure_selection() {
        let s = PenSettings::default();
        let pen = PenSample { pressure: 0.0, ..Default::default() };
        // Lápiz con presión 0 o "sin dato": nunca máxima.
        assert_eq!(s.touch_pressure(Some(&pen), None, true), 0.0);
        assert_eq!(s.touch_pressure(Some(&pen), Some(0.9), false), 0.0);
        assert_eq!(s.touch_pressure(None, None, true), 0.0);
        assert_eq!(s.touch_pressure(None, Some(0.0), true), 0.0);
        // La muestra propia manda sobre la de winit.
        let half = PenSample { pressure: 0.5, ..Default::default() };
        assert_eq!(s.touch_pressure(Some(&half), Some(0.9), true), 0.5);
        // Dedo sin presión: como antes.
        assert_eq!(s.touch_pressure(None, None, false), 1.0);
        assert_eq!(s.touch_pressure(None, Some(0.0), false), 1.0);
        assert_eq!(s.touch_pressure(None, Some(0.4), false), 0.4);
    }

    #[test]
    fn matching_tolerates_different_counts() {
        let map = |n: usize, m: usize| (0..n).map(|k| matched_index(k, n, m).unwrap()).collect::<Vec<_>>();
        assert_eq!(map(4, 4), [0, 1, 2, 3]);
        assert_eq!(map(2, 4), [1, 3]);
        assert_eq!(map(4, 2), [0, 0, 1, 1]);
        assert_eq!(map(3, 1), [0, 0, 0]);
        assert_eq!(matched_index(0, 3, 0), None);
        for (n, m) in [(7, 3), (3, 7), (64, 63), (1, 64)] {
            let v = map(n, m);
            assert!(v.windows(2).all(|w| w[0] <= w[1]));
            assert_eq!(*v.last().unwrap(), m - 1);
        }
    }

    #[test]
    fn matching_ignores_other_pointers() {
        let e = |id, pressure| PenEntry { pointer_id: id, sample: PenSample { pressure, ..Default::default() } };
        let list = [e(1, 0.1), e(2, 0.9), e(1, 0.2)];
        assert_eq!(sample_for(&list, 1, 0, 2).unwrap().pressure, 0.1);
        assert_eq!(sample_for(&list, 1, 1, 2).unwrap().pressure, 0.2);
        assert_eq!(sample_for(&list, 3, 0, 1), None);
    }

    #[test]
    fn ring_drops_oldest_without_growing() {
        let mut r = Ring::new();
        let cap = r.0.capacity();
        for i in 0..CAPACITY as u64 + 10 {
            r.push(PenEntry { pointer_id: i, ..Default::default() });
        }
        assert_eq!(r.0.len(), CAPACITY);
        assert_eq!(r.0.capacity(), cap);
        assert_eq!(r.0.front().unwrap().pointer_id, 10);
    }

    #[test]
    fn invalid_or_missing_json_gives_defaults() {
        for bad in ["", "no es json", "[1,2]", "{\"use_tilt\": 3}", "{\"curve\": {\"pts\": [[0]]}}"] {
            assert_eq!(PenSettings::from_json(bad), PenSettings::default(), "{bad}");
        }
        assert_eq!(PenSettings::load_from(Path::new("no/existe/pen.json")), PenSettings::default());
        // Parcial: el resto por defecto; curva insuficiente → lineal.
        let s = PenSettings::from_json("{\"eraser_end\": false, \"curve\": {\"pts\": []}}");
        assert_eq!(s, PenSettings { eraser_end: false, ..Default::default() });
        // Ida y vuelta, por debajo de 1 KB.
        let s = PenSettings {
            curve: Curve::gamma(2.0),
            use_tilt: false,
            eraser_end: false,
            tablet_api: TabletApi::Wintab,
            stroke_prediction: false,
            low_latency_timer: false,
        };
        let text = serde_json::to_string(&s).unwrap();
        assert!(text.len() < 1024);
        assert_eq!(PenSettings::from_json(&text), s);
    }
}
