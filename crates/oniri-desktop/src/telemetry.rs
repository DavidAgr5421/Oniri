//! Telemetría local y privada para reportes de errores y diagnóstico.
//!
//! - **Nunca** envía datos por red de forma automática.
//! - Guarda un buffer circular acotado de eventos recientes (`CAP = 120`) y contadores de sesión.
//! - Replica los últimos 16 eventos en un buffer global ligero para incluirlos en `last_crash.log`
//!   si ocurre un `panic`.
//! - Redacta nombres de usuario y rutas personales antes de generar Markdown o JSON.

use crate::metrics::MetricsSnapshot;
use crate::pen::TabletDiagnostics;
use crate::updater::{BUILD_CHANNEL, BUILD_COMMIT_SHORT, CURRENT_VERSION, REPO_NAME, REPO_OWNER};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const EVENT_CAP: usize = 120;
const CRASH_BREADCRUMB_CAP: usize = 16;
const MAX_FILE_BYTES: u64 = 16 * 1024;
const MAX_GITHUB_URL_LEN: usize = 6000;

static CRASH_BREADCRUMBS: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn push_crash_breadcrumb(line: String) {
    let lock = CRASH_BREADCRUMBS.get_or_init(|| Mutex::new(VecDeque::with_capacity(CRASH_BREADCRUMB_CAP)));
    if let Ok(mut q) = lock.lock() {
        if q.len() >= CRASH_BREADCRUMB_CAP {
            q.pop_front();
        }
        q.push_back(line);
    }
}

/// Devuelve los últimos eventos registrados en memoria (seguro para llamarlo desde el panic hook).
pub fn recent_crash_breadcrumbs() -> Vec<String> {
    let Some(lock) = CRASH_BREADCRUMBS.get() else {
        return Vec::new();
    };
    lock.lock().map(|q| q.iter().cloned().collect()).unwrap_or_default()
}

fn now_unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Categorías mostradas en el formulario de reporte de errores.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BugCategory {
    Tablet,
    Ui,
    Timeline,
    Brush,
    Files,
    Crash,
    #[default]
    Other,
}

impl BugCategory {
    pub const ALL: [BugCategory; 7] = [
        BugCategory::Tablet,
        BugCategory::Ui,
        BugCategory::Timeline,
        BugCategory::Brush,
        BugCategory::Files,
        BugCategory::Crash,
        BugCategory::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BugCategory::Tablet => "Tableta / Presión",
            BugCategory::Ui => "Interfaz / Vista",
            BugCategory::Timeline => "Línea de tiempo / Animación",
            BugCategory::Brush => "Pinceles / Dibujo",
            BugCategory::Files => "Archivos / Guardado",
            BugCategory::Crash => "Rendimiento / Cierre inesperado",
            BugCategory::Other => "Otro",
        }
    }

    pub fn github_label(self) -> &'static str {
        match self {
            BugCategory::Tablet => "bug,tablet",
            BugCategory::Ui => "bug,ui",
            BugCategory::Timeline => "bug,animation",
            BugCategory::Brush => "bug,brush",
            BugCategory::Files => "bug,io",
            BugCategory::Crash => "bug,crash",
            BugCategory::Other => "bug",
        }
    }
}

/// Preferencias locales de diagnóstico (`<config>/Oniri/telemetry.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetryPrefs {
    pub collect_breadcrumbs: bool,
    pub include_tablet_info: bool,
    pub include_metrics: bool,
    pub include_crash_log: bool,
    pub last_seen_crash_ts: Option<u64>,
}

impl Default for TelemetryPrefs {
    fn default() -> Self {
        Self {
            collect_breadcrumbs: true,
            include_tablet_info: true,
            include_metrics: true,
            include_crash_log: true,
            last_seen_crash_ts: None,
        }
    }
}

impl TelemetryPrefs {
    pub fn default_path() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("telemetry.json")
    }

    pub fn crash_log_path() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("last_crash.log")
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(meta) = std::fs::metadata(path) else {
            return Self::default();
        };
        if meta.len() > MAX_FILE_BYTES {
            return Self::default();
        }
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
        }
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, &json) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(path);
            if let Err(e2) = std::fs::rename(&tmp, path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(format!("{e}; {e2}"));
            }
        }
        Ok(())
    }
}

/// Evento individual dentro del registro circular local.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryEvent {
    pub unix_secs: u64,
    pub category: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCounters {
    pub strokes: u64,
    pub undos: u64,
    pub redos: u64,
    pub tabs_opened: u64,
    pub errors: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocSummary {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub layers: usize,
    pub animated_layers: usize,
    pub vector_layers: usize,
    pub tabs_open: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetricsSummary {
    pub fps: f32,
    pub frame_ms_avg: f32,
    pub frame_ms_p99: f32,
    pub stroke_ms_avg: f32,
    pub stroke_ms_max: f32,
    pub composite_ms_avg: f32,
    pub ram_mb: f32,
    pub peak_ram_mb: f32,
    pub frames_total: u64,
}

impl From<MetricsSnapshot> for MetricsSummary {
    fn from(m: MetricsSnapshot) -> Self {
        Self {
            fps: m.fps,
            frame_ms_avg: m.frame_ms_avg,
            frame_ms_p99: m.frame_ms_p99,
            stroke_ms_avg: m.stroke_ms_avg,
            stroke_ms_max: m.stroke_ms_max,
            composite_ms_avg: m.composite_ms_avg,
            ram_mb: m.ram_mb,
            peak_ram_mb: m.peak_ram_mb,
            frames_total: m.frames_total,
        }
    }
}

/// Instantánea exportable de diagnóstico (Markdown o JSON).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiagnosticSnapshot {
    pub version: String,
    pub build_channel: String,
    pub git_sha: String,
    pub os: String,
    pub arch: String,
    pub gpu_backend: String,
    pub uptime_secs: u64,
    pub doc: DocSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<MetricsSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tablet: Option<TabletDiagnostics>,
    pub counters: SessionCounters,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_events: Vec<TelemetryEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_crash_excerpt: Option<String>,
}

/// Flags de privacidad seleccionados por la persona al generar un reporte.
#[derive(Clone, Copy, Debug)]
pub struct ReportIncludeFlags {
    pub metrics: bool,
    pub tablet: bool,
    pub crash_log: bool,
    pub events: bool,
}

/// Estado local de telemetría de la sesión actual.
pub struct TelemetrySession {
    pub prefs: TelemetryPrefs,
    pub prefs_path: Option<PathBuf>,
    pub counters: SessionCounters,
    pub events: VecDeque<TelemetryEvent>,
    pub started_at: Instant,
    /// Último fallo no visto en `last_crash.log` al iniciar la app: `(unix_ts, extracto)`.
    pub unseen_crash: Option<(u64, String)>,
    pub latest_crash: Option<(u64, String)>,
}

impl Default for TelemetrySession {
    fn default() -> Self {
        Self {
            prefs: TelemetryPrefs::default(),
            prefs_path: None,
            counters: SessionCounters::default(),
            events: VecDeque::with_capacity(EVENT_CAP),
            started_at: Instant::now(),
            unseen_crash: None,
            latest_crash: None,
        }
    }
}

impl TelemetrySession {
    pub fn init(&mut self, prefs_path: PathBuf, crash_log_path: &Path) {
        self.prefs = TelemetryPrefs::load_from(&prefs_path);
        self.prefs_path = Some(prefs_path);
        self.latest_crash = read_latest_crash(crash_log_path);
        if let Some((ts, excerpt)) = &self.latest_crash {
            if self.prefs.last_seen_crash_ts.is_none_or(|seen| *ts > seen) {
                self.unseen_crash = Some((*ts, excerpt.clone()));
            }
        }
        self.record("app", format!("inicio v{CURRENT_VERSION} ({BUILD_CHANNEL}/{BUILD_COMMIT_SHORT})"));
    }

    pub fn save_prefs(&self) {
        if let Some(p) = &self.prefs_path {
            let _ = self.prefs.save_to(p);
        }
    }

    pub fn mark_crash_seen(&mut self) {
        if let Some((ts, _)) = self.unseen_crash.take() {
            self.prefs.last_seen_crash_ts = Some(ts);
            self.save_prefs();
        }
    }

    pub fn record(&mut self, category: &str, message: impl Into<String>) {
        if !self.prefs.collect_breadcrumbs {
            return;
        }
        let msg = redact_paths(&message.into());
        let ts = now_unix_secs();
        if self.events.len() >= EVENT_CAP {
            self.events.pop_front();
        }
        push_crash_breadcrumb(format!("{ts}:{category}:{msg}"));
        self.events.push_back(TelemetryEvent {
            unix_secs: ts,
            category: category.to_string(),
            message: msg,
        });
    }

    pub fn record_error(&mut self, category: &str, message: impl Into<String>) {
        self.counters.errors = self.counters.errors.saturating_add(1);
        self.record(category, message);
    }

    pub fn build_snapshot(
        &self,
        doc: DocSummary,
        metrics: MetricsSnapshot,
        tablet: TabletDiagnostics,
        flags: ReportIncludeFlags,
    ) -> DiagnosticSnapshot {
        let gpu_backend = std::env::var("WGPU_BACKEND").unwrap_or_else(|_| "auto".into());
        let recent_events = if flags.events {
            self.events.iter().rev().take(25).cloned().collect::<Vec<_>>().into_iter().rev().collect()
        } else {
            Vec::new()
        };
        let last_crash_excerpt = if flags.crash_log {
            self.latest_crash.as_ref().map(|(_, text)| redact_paths(text))
        } else {
            None
        };
        DiagnosticSnapshot {
            version: CURRENT_VERSION.to_string(),
            build_channel: BUILD_CHANNEL.to_string(),
            git_sha: BUILD_COMMIT_SHORT.to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            gpu_backend,
            uptime_secs: self.started_at.elapsed().as_secs(),
            doc,
            metrics: flags.metrics.then(|| MetricsSummary::from(metrics)),
            tablet: flags.tablet.then_some(tablet),
            counters: self.counters,
            recent_events,
            last_crash_excerpt,
        }
    }
}

/// Redacta rutas de perfil personal (`USERPROFILE`, `HOME`, `USERNAME`, `USER`) antes de exportar.
pub fn redact_paths(input: &str) -> String {
    let mut out = input.to_string();
    for var in ["USERPROFILE", "HOME"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim_end_matches(['\\', '/']);
            if trimmed.len() >= 3 {
                out = out.replace(trimmed, "<HOME>");
                let alt = trimmed.replace('\\', "/");
                if alt != trimmed {
                    out = out.replace(&alt, "<HOME>");
                }
            }
        }
    }
    for var in ["USERNAME", "USER"] {
        if let Ok(name) = std::env::var(var) {
            if name.len() >= 3 {
                out = out.replace(&format!("\\{name}\\"), "\\<USER>\\");
                out = out.replace(&format!("/{name}/"), "/<USER>/");
            }
        }
    }
    out
}

/// Parsea el registro de cierre más reciente `[unix:<ts>] ...` de `last_crash.log`.
pub fn read_latest_crash(path: &Path) -> Option<(u64, String)> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() == 0 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    // Limitar lectura a los últimos 16 KB.
    let tail = if bytes.len() > 16 * 1024 { &bytes[bytes.len() - 16 * 1024..] } else { &bytes[..] };
    let text = String::from_utf8_lossy(tail);
    let mut last_ts: Option<u64> = None;
    let mut block = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("[unix:") {
            if let Some((ts_str, _)) = rest.split_once(']') {
                if let Ok(ts) = ts_str.parse::<u64>() {
                    last_ts = Some(ts);
                    block.clear();
                }
            }
        }
        if last_ts.is_some() {
            block.push(line);
        }
    }
    let ts = last_ts?;
    if block.is_empty() {
        return None;
    }
    // Conservar como máximo 20 líneas del último incidente.
    if block.len() > 20 {
        block.truncate(20);
    }
    Some((ts, redact_paths(&block.join("\n"))))
}

/// Construye el reporte en formato Markdown legible para pegar en GitHub Issues.
pub fn build_markdown_report(
    category: BugCategory,
    title: &str,
    description: &str,
    steps: &str,
    snap: &DiagnosticSnapshot,
) -> String {
    let mut s = String::new();
    let heading = if title.trim().is_empty() { category.label() } else { title.trim() };
    s.push_str(&format!("### [{cat}] {heading}\n\n", cat = category.label()));

    if !description.trim().is_empty() {
        s.push_str("#### Descripción\n");
        s.push_str(&redact_paths(description.trim()));
        s.push_str("\n\n");
    }
    if !steps.trim().is_empty() {
        s.push_str("#### Pasos para reproducir\n");
        s.push_str(&redact_paths(steps.trim()));
        s.push_str("\n\n");
    }

    s.push_str("#### Entorno\n");
    s.push_str(&format!(
        "- **Oniri**: v{} (`{}` / `{}`)\n- **Sistema**: {} ({})\n- **Backend GPU**: `{}`\n- **Tiempo de sesión**: {} s\n- **Documento**: {}×{} px · {} fps · {} capas ({} anim., {} vec.) · {} pestañas\n- **Contadores**: trazos {}, deshacer {}, rehacer {}, errores {}\n\n",
        snap.version,
        snap.build_channel,
        snap.git_sha,
        snap.os,
        snap.arch,
        snap.gpu_backend,
        snap.uptime_secs,
        snap.doc.width,
        snap.doc.height,
        snap.doc.fps,
        snap.doc.layers,
        snap.doc.animated_layers,
        snap.doc.vector_layers,
        snap.doc.tabs_open,
        snap.counters.strokes,
        snap.counters.undos,
        snap.counters.redos,
        snap.counters.errors,
    ));

    if let Some(t) = &snap.tablet {
        s.push_str("#### Tableta / Lápiz\n");
        s.push_str(&format!(
            "- **Modo configurado**: {}\n- **Fuente activa**: {}\n- **wintab32.dll**: {} · **contexto abierto**: {}\n- **Dispositivo**: {}\n- **Niveles de presión**: {}\n- **Paquetes**: Windows Ink {}, Wintab {}\n\n",
            t.api.label(),
            t.active_source.short_label(),
            if t.wintab_dll_found { "sí" } else { "no" },
            if t.wintab_context_open { "sí" } else { "no" },
            t.device_name.as_deref().unwrap_or("desconocido"),
            t.pressure_levels,
            t.winink_packets,
            t.wintab_packets,
        ));
    }

    if let Some(m) = &snap.metrics {
        s.push_str("#### Rendimiento\n");
        s.push_str(&format!(
            "- **FPS**: {:.1} · **Frame avg/p99**: {:.2} / {:.2} ms\n- **Trazo avg/max**: {:.2} / {:.2} ms · **Composición**: {:.2} ms\n- **RAM / pico**: {:.1} / {:.1} MB\n\n",
            m.fps, m.frame_ms_avg, m.frame_ms_p99, m.stroke_ms_avg, m.stroke_ms_max, m.composite_ms_avg, m.ram_mb, m.peak_ram_mb
        ));
    }

    if let Some(crash) = &snap.last_crash_excerpt {
        s.push_str("#### Último cierre inesperado (`last_crash.log`)\n```\n");
        s.push_str(crash);
        s.push_str("\n```\n\n");
    }

    if !snap.recent_events.is_empty() {
        s.push_str("#### Eventos recientes\n```\n");
        for ev in &snap.recent_events {
            s.push_str(&format!("[{}] {}: {}\n", ev.unix_secs, ev.category, ev.message));
        }
        s.push_str("```\n");
    }
    s
}

/// Codificación RFC 3986 para parámetros query de URL (sin crates externos).
fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// Construye la URL de GitHub Issues pre-rellenada. Si excede `MAX_GITHUB_URL_LEN`,
/// recorta el cuerpo y devuelve `truncated = true` para que la UI copie el reporte completo.
pub fn build_github_issue_url(category: BugCategory, title: &str, markdown_body: &str) -> (String, bool) {
    let issue_title = if title.trim().is_empty() {
        format!("[{}] Reporte de error", category.label())
    } else {
        format!("[{}] {}", category.label(), title.trim())
    };
    let prefix = format!(
        "https://github.com/{REPO_OWNER}/{REPO_NAME}/issues/new?labels={}&title={}&body=",
        pct_encode(category.github_label()),
        pct_encode(&issue_title)
    );
    let encoded_body = pct_encode(markdown_body);
    if prefix.len() + encoded_body.len() <= MAX_GITHUB_URL_LEN {
        return (format!("{prefix}{encoded_body}"), false);
    }
    let note = pct_encode("\n\n_(Reporte completo copiado al portapapeles — pégalo aquí.)_");
    let budget = MAX_GITHUB_URL_LEN.saturating_sub(prefix.len() + note.len());
    let mut cut = budget.min(encoded_body.len());
    // Evitar cortar una secuencia `%XX`.
    if cut >= 2 && encoded_body.as_bytes().get(cut - 1) == Some(&b'%') {
        cut -= 1;
    } else if cut >= 3 && encoded_body.as_bytes().get(cut - 2) == Some(&b'%') {
        cut -= 2;
    }
    (format!("{prefix}{}{note}", &encoded_body[..cut]), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pen::{PenSource, TabletApi};

    #[test]
    fn redact_paths_hides_home_and_user() {
        if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
            let trimmed = home.trim_end_matches(['\\', '/']);
            if trimmed.len() >= 3 {
                let sample = format!("abriendo {trimmed}\\secret\\dibujo.oniri");
                let r = redact_paths(&sample);
                assert!(!r.contains(trimmed), "debió redactar {trimmed}: {r}");
                assert!(r.contains("<HOME>"), "{r}");
            }
        }
    }

    #[test]
    fn markdown_and_json_report_include_tablet_and_metrics_and_cap_github_url() {
        let mut sess = TelemetrySession::default();
        sess.record("tablet", "wintab abierto");
        let tablet = TabletDiagnostics {
            api: TabletApi::Wintab,
            active_source: PenSource::Wintab,
            wintab_dll_found: true,
            wintab_context_open: true,
            device_name: Some("GAOMON PD1560".into()),
            pressure_levels: 8192,
            winink_packets: 0,
            wintab_packets: 42,
        };
        let doc = DocSummary { width: 1920, height: 1080, fps: 24, layers: 3, animated_layers: 2, vector_layers: 1, tabs_open: 2 };
        let snap = sess.build_snapshot(
            doc,
            MetricsSnapshot::default(),
            tablet,
            ReportIncludeFlags { metrics: true, tablet: true, crash_log: false, events: true },
        );
        let md = build_markdown_report(BugCategory::Tablet, "Sin presión", "Detalle", "1. Dibujar", &snap);
        assert!(md.contains("GAOMON PD1560"));
        assert!(md.contains("8192"));
        assert!(md.contains("Wintab"));
        let json = serde_json::to_string(&snap).unwrap();
        assert!(json.contains("GAOMON PD1560"));

        let huge = "a".repeat(10_000);
        let (url, truncated) = build_github_issue_url(BugCategory::Tablet, "Bug largo", &huge);
        assert!(truncated);
        assert!(url.len() <= MAX_GITHUB_URL_LEN);
        assert!(url.starts_with("https://github.com/"));
    }

    #[test]
    fn read_latest_crash_parses_newest_entry_and_tracks_unseen() {
        let path = std::env::temp_dir().join(format!("oniri_crash_test_{}.log", std::process::id()));
        let content = "[unix:100] thread=main location=a.rs:1:1 panic=old\n[unix:200] thread=main location=b.rs:9:2 panic=boom\nbreadcrumb=1\n";
        std::fs::write(&path, content).unwrap();
        let (ts, excerpt) = read_latest_crash(&path).unwrap();
        assert_eq!(ts, 200);
        assert!(excerpt.contains("panic=boom") && !excerpt.contains("panic=old"));

        let mut sess = TelemetrySession::default();
        let prefs_path = std::env::temp_dir().join(format!("oniri_tel_prefs_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&prefs_path);
        sess.init(prefs_path.clone(), &path);
        assert!(sess.unseen_crash.is_some());
        sess.mark_crash_seen();
        assert!(sess.unseen_crash.is_none());

        let loaded = TelemetryPrefs::load_from(&prefs_path);
        assert_eq!(loaded.last_seen_crash_ts, Some(200));

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&prefs_path);
    }

    #[test]
    fn prefs_roundtrip_and_corrupt_fallback() {
        let path = std::env::temp_dir().join(format!("oniri_tel_rt_{}.json", std::process::id()));
        let prefs = TelemetryPrefs {
            collect_breadcrumbs: false,
            include_tablet_info: true,
            include_metrics: false,
            include_crash_log: true,
            last_seen_crash_ts: Some(42),
        };
        prefs.save_to(&path).unwrap();
        assert_eq!(TelemetryPrefs::load_from(&path), prefs);
        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(TelemetryPrefs::load_from(&path), TelemetryPrefs::default());
        let _ = std::fs::remove_file(&path);
    }
}
