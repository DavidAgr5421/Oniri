//! Background autosave and crash recovery.
//!
//! Captures lightweight project snapshots (`io::snapshot_project` without preview re-compositing)
//! when the user pauses editing, writes them on a worker thread to `<config>/Oniri/recovery/`,
//! and clears the session slot on manual save or clean exit. If Oniri terminates abnormally
//! (e.g. a `wgpu` device-lost panic or forced kill), the next launch offers to recover the work.

use super::prelude::*;
use super::session::DocStamp;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_INTERVAL_SECS: u64 = 30;
const MIN_INTERVAL_SECS: u64 = 10;
const MAX_INTERVAL_SECS: u64 = 600;
const FIRST_SAVE_DELAY_SECS: u64 = 15;
const IDLE_GRACE_MS: u64 = 1500;
const STALE_TMP_SECS: u64 = 60;
const MAX_RECOVERY_ENTRIES: usize = 10;
const MAX_RECOVERY_AGE_SECS: u64 = 14 * 86400;
const MAX_RECOVERY_BYTES: u64 = 512 * 1024 * 1024;
const INTERVAL_PRESETS: &[(u64, &str)] = &[
    (15, "15 s"),
    (30, "30 s"),
    (60, "1 min"),
    (120, "2 min"),
    (300, "5 min"),
];

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

fn now_unix_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn now_unix_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

fn new_session_id() -> String {
    let seq = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("s_{}_{}_{}", std::process::id(), now_unix_ms(), seq)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct AutosavePrefs {
    pub enabled: bool,
    pub interval_secs: u64,
}

impl Default for AutosavePrefs {
    fn default() -> Self {
        Self { enabled: true, interval_secs: DEFAULT_INTERVAL_SECS }
    }
}

impl AutosavePrefs {
    pub(crate) fn sanitize(&mut self) {
        self.interval_secs = self.interval_secs.clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS);
    }

    pub(crate) fn default_path() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("autosave.json")
    }

    pub(crate) fn recovery_default_dir() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("recovery")
    }

    pub(crate) fn load_from(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else { return Self::default() };
        let Ok(mut prefs) = serde_json::from_slice::<Self>(&bytes) else { return Self::default() };
        prefs.sanitize();
        prefs
    }

    pub(crate) fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
        }
        let mut clean = self.clone();
        clean.sanitize();
        let json = serde_json::to_vec_pretty(&clean).map_err(|e| e.to_string())?;
        let mut tmp_name = path.as_os_str().to_owned();
        tmp_name.push(".tmp");
        let tmp = PathBuf::from(tmp_name);
        if let Err(e) = std::fs::write(&tmp, &json) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecoveryMeta {
    pub session_id: String,
    pub pid: u32,
    pub saved_at_unix: u64,
    pub original_path: Option<PathBuf>,
    pub doc_name: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub layer_count: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct RecoveryEntry {
    pub meta: RecoveryMeta,
    pub oniri_path: PathBuf,
    pub meta_path: PathBuf,
}

struct AutosaveJob {
    session_id: String,
    rx: Receiver<Result<(DocStamp, f32), String>>,
    cancelled: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

pub(crate) struct AutosaveUi {
    pub prefs: AutosavePrefs,
    prefs_path: Option<PathBuf>,
    recovery_dir: Option<PathBuf>,
    session_id: String,
    last_autosaved: Option<DocStamp>,
    last_save_attempt: Option<Instant>,
    last_saved_at: Option<Instant>,
    dirty_since: Option<Instant>,
    last_pointer_down: Option<Instant>,
    in_flight: Option<AutosaveJob>,
    last_error: Option<String>,
    pub pending_recovery: Vec<RecoveryEntry>,
    recovery_modal_open: bool,
    recovery_error: Option<String>,
}

impl Default for AutosaveUi {
    fn default() -> Self {
        Self {
            prefs: AutosavePrefs::default(),
            prefs_path: None,
            recovery_dir: None,
            session_id: new_session_id(),
            last_autosaved: None,
            last_save_attempt: None,
            last_saved_at: None,
            dirty_since: None,
            last_pointer_down: None,
            in_flight: None,
            last_error: None,
            pending_recovery: Vec::new(),
            recovery_modal_open: false,
            recovery_error: None,
        }
    }
}

fn session_files(dir: &Path, session_id: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let oniri = dir.join(format!("{session_id}.oniri"));
    let oniri_tmp = dir.join(format!("{session_id}.oniri.tmp"));
    let meta = dir.join(format!("{session_id}.json"));
    let meta_tmp = dir.join(format!("{session_id}.json.tmp"));
    (oniri, oniri_tmp, meta, meta_tmp)
}

fn write_meta_atomic(meta_path: &Path, meta_tmp: &Path, meta: &RecoveryMeta) -> Result<(), String> {
    if let Some(dir) = meta_path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir).map_err(|e| format!("crear carpeta: {e}"))?;
        }
    }
    let json = serde_json::to_vec_pretty(meta).map_err(|e| format!("metadata: {e}"))?;
    if let Err(e) = std::fs::write(meta_tmp, &json) {
        let _ = std::fs::remove_file(meta_tmp);
        return Err(format!("escribir metadata: {e}"));
    }
    if let Err(e) = std::fs::rename(meta_tmp, meta_path) {
        let _ = std::fs::remove_file(meta_tmp);
        return Err(format!("renombrar metadata: {e}"));
    }
    Ok(())
}

fn remove_session_files(dir: &Path, session_id: &str) {
    let (oniri, oniri_tmp, meta, meta_tmp) = session_files(dir, session_id);
    for p in [oniri, oniri_tmp, meta, meta_tmp] {
        let _ = std::fs::remove_file(p);
    }
}

fn is_live_oniri_pid(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
            return comm.trim().to_ascii_lowercase().contains("oniri");
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        pid == std::process::id()
    }
}

fn tmp_owner_session(file_name: &str) -> Option<&str> {
    file_name.strip_suffix(".oniri.tmp").or_else(|| file_name.strip_suffix(".json.tmp"))
}

fn parse_pid_from_session_id(session_id: &str) -> Option<u32> {
    session_id.strip_prefix("s_")?.split('_').next()?.parse().ok()
}

fn is_old_enough(path: &Path, secs: u64) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|d| d >= Duration::from_secs(secs))
}

fn scan_recovery_entries(dir: &Path, own_session_id: &str) -> Vec<RecoveryEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<(RecoveryEntry, u64)> = Vec::new();
    let mut orphan_oniri: Vec<(String, PathBuf)> = Vec::new();
    let mut dead_corrupt_sids: Vec<String> = Vec::new();
    let mut valid_sids: std::collections::HashSet<String> = std::collections::HashSet::new();

    for item in rd.flatten() {
        let path = item.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if let Some(owner) = tmp_owner_session(name) {
            if owner == own_session_id {
                continue;
            }
            let owner_live = parse_pid_from_session_id(owner).is_some_and(is_live_oniri_pid);
            if is_old_enough(&path, STALE_TMP_SECS) || !owner_live {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        if let Some(sid) = name.strip_suffix(".oniri") {
            if sid != own_session_id {
                orphan_oniri.push((sid.to_string(), path));
            }
            continue;
        }
        if let Some(sid) = name.strip_suffix(".json") {
            if sid == own_session_id {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else { continue };
            let Ok(meta) = serde_json::from_slice::<RecoveryMeta>(&bytes) else {
                let owner_live = parse_pid_from_session_id(sid).is_some_and(is_live_oniri_pid);
                if !owner_live {
                    dead_corrupt_sids.push(sid.to_string());
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            };
            if meta.session_id.is_empty() || meta.session_id == own_session_id {
                continue;
            }
            if is_live_oniri_pid(meta.pid) {
                valid_sids.insert(meta.session_id);
                continue;
            }
            let oniri_path = dir.join(format!("{}.oniri", meta.session_id));
            let Ok(st) = std::fs::metadata(&oniri_path) else { continue };
            if !st.is_file() || st.len() == 0 {
                continue;
            }
            valid_sids.insert(meta.session_id.clone());
            entries.push((RecoveryEntry { meta, oniri_path, meta_path: path }, st.len()));
        }
    }

    // Remove orphaned `.oniri` files without a valid `.json` for non-live sessions.
    for (sid, oniri_path) in orphan_oniri {
        if valid_sids.contains(&sid) {
            continue;
        }
        let owner_live = parse_pid_from_session_id(&sid).is_some_and(is_live_oniri_pid);
        if owner_live {
            continue;
        }
        let corrupt = dead_corrupt_sids.iter().any(|c| c == &sid);
        let meta_exists = dir.join(format!("{sid}.json")).exists();
        if corrupt || (!meta_exists && is_old_enough(&oniri_path, STALE_TMP_SECS)) {
            let _ = std::fs::remove_file(&oniri_path);
        }
    }

    entries.sort_by(|a, b| b.0.meta.saved_at_unix.cmp(&a.0.meta.saved_at_unix));
    let now = now_unix_secs();
    let mut kept = Vec::with_capacity(entries.len().min(MAX_RECOVERY_ENTRIES));
    let mut total_bytes: u64 = 0;
    for (idx, (entry, size)) in entries.into_iter().enumerate() {
        let too_many = kept.len() >= MAX_RECOVERY_ENTRIES;
        let too_old = now.saturating_sub(entry.meta.saved_at_unix) > MAX_RECOVERY_AGE_SECS;
        let too_big = total_bytes.saturating_add(size) > MAX_RECOVERY_BYTES;
        if idx > 0 && (too_many || too_old || too_big) {
            let _ = std::fs::remove_file(&entry.oniri_path);
            let _ = std::fs::remove_file(&entry.meta_path);
            continue;
        }
        total_bytes = total_bytes.saturating_add(size);
        kept.push(entry);
    }
    kept
}

fn format_age_es(saved_at_unix: u64) -> String {
    let age = now_unix_secs().saturating_sub(saved_at_unix);
    if age < 60 {
        "hace unos segundos".into()
    } else if age < 3600 {
        format!("hace {} min", age / 60)
    } else if age < 86400 {
        format!("hace {} h", age / 3600)
    } else {
        format!("hace {} d", age / 86400)
    }
}

fn entry_title(meta: &RecoveryMeta) -> String {
    meta.original_path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| meta.doc_name.clone())
        .unwrap_or_else(|| "Sin título".into())
}

pub(super) fn new_autosave_session_id() -> String {
    new_session_id()
}

impl OniriApp {
    pub(crate) fn init_autosave(&mut self) {
        self.init_autosave_with_recovery_prompt(true);
    }

    pub(crate) fn init_autosave_with_recovery_prompt(&mut self, show_recovery_prompt: bool) {
        self.init_autosave_at(AutosavePrefs::default_path(), AutosavePrefs::recovery_default_dir());
        if !show_recovery_prompt {
            self.ui.autosave.recovery_modal_open = false;
        }
    }

    pub(super) fn take_autosave_slot(&mut self) -> (String, Option<DocStamp>, Option<Instant>) {
        let sid = std::mem::replace(&mut self.ui.autosave.session_id, new_session_id());
        let last = self.ui.autosave.last_autosaved.take();
        let dirty_since = self.ui.autosave.dirty_since.take();
        self.ui.autosave.last_save_attempt = None;
        self.ui.autosave.last_saved_at = None;
        self.ui.autosave.last_error = None;
        (sid, last, dirty_since)
    }

    pub(super) fn restore_autosave_slot(&mut self, session_id: String, last: Option<DocStamp>, dirty_since: Option<Instant>) {
        self.ui.autosave.session_id = session_id;
        self.ui.autosave.last_autosaved = last;
        self.ui.autosave.dirty_since = dirty_since;
        self.ui.autosave.last_save_attempt = None;
        self.ui.autosave.last_saved_at = None;
        self.ui.autosave.last_error = None;
    }

    pub(super) fn remove_autosave_session(&self, session_id: &str) {
        if let Some(dir) = &self.ui.autosave.recovery_dir {
            remove_session_files(dir, session_id);
        }
    }

    pub(super) fn current_autosave_session_id(&self) -> String {
        self.ui.autosave.session_id.clone()
    }

    pub(crate) fn init_autosave_at(&mut self, prefs_path: PathBuf, recovery_dir: PathBuf) {
        self.ui.autosave.prefs = AutosavePrefs::load_from(&prefs_path);
        self.ui.autosave.prefs_path = Some(prefs_path);
        self.ui.autosave.recovery_dir = Some(recovery_dir.clone());
        self.ui.autosave.session_id = new_session_id();
        self.ui.autosave.last_autosaved = None;
        self.ui.autosave.last_save_attempt = None;
        self.ui.autosave.last_saved_at = None;
        self.ui.autosave.dirty_since = None;
        self.ui.autosave.last_error = None;
        self.ui.autosave.recovery_error = None;
        let found = scan_recovery_entries(&recovery_dir, &self.ui.autosave.session_id);
        self.ui.autosave.recovery_modal_open = !found.is_empty();
        self.ui.autosave.pending_recovery = found;
    }

    pub(crate) fn recovery_open(&self) -> bool {
        self.ui.autosave.recovery_modal_open && !self.ui.autosave.pending_recovery.is_empty()
    }

    pub(crate) fn open_recovery_modal(&mut self) {
        let Some(dir) = self.ui.autosave.recovery_dir.clone() else {
            self.status_msg = "No hay respaldos de sesiones anteriores".into();
            return;
        };
        let found = scan_recovery_entries(&dir, &self.ui.autosave.session_id);
        self.ui.autosave.recovery_error = None;
        if found.is_empty() {
            self.ui.autosave.pending_recovery.clear();
            self.ui.autosave.recovery_modal_open = false;
            self.status_msg = "No hay respaldos de sesiones anteriores".into();
        } else {
            self.ui.autosave.pending_recovery = found;
            self.ui.autosave.recovery_modal_open = true;
        }
    }

    fn save_autosave_prefs(&mut self) {
        self.ui.autosave.prefs.sanitize();
        if let Some(p) = &self.ui.autosave.prefs_path {
            if let Err(e) = self.ui.autosave.prefs.save_to(p) {
                self.status_msg = format!("Error al guardar preferencias de respaldo: {e}");
            }
        }
    }

    fn spawn_autosave(&mut self, ctx: Option<&egui::Context>) {
        let Some(dir) = self.ui.autosave.recovery_dir.clone() else { return };
        if self.ui.autosave.in_flight.is_some() || self.edit_in_progress() {
            return;
        }
        let stamp = self.doc_stamp();
        let snap = match crate::io::snapshot_project(None, &self.doc, self.fps, self.frame_range(), false) {
            Ok(s) => s,
            Err(e) => {
                self.ui.autosave.last_error = Some(e);
                return;
            }
        };
        let session_id = self.ui.autosave.session_id.clone();
        let meta = RecoveryMeta {
            session_id: session_id.clone(),
            pid: std::process::id(),
            saved_at_unix: now_unix_secs(),
            original_path: self.ui.io.current_path.clone(),
            doc_name: self.ui.session.doc_name.clone(),
            width: self.doc.width,
            height: self.doc.height,
            fps: self.fps,
            layer_count: self.doc.layers.len(),
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_worker = cancelled.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let repaint = ctx.cloned();
        self.ui.autosave.last_save_attempt = Some(Instant::now());

        let job_sid = session_id.clone();
        let handle = std::thread::Builder::new()
            .name("oniri-autosave".into())
            .spawn(move || {
                let res = (|| -> Result<(DocStamp, f32), String> {
                    if cancel_worker.load(Ordering::Acquire) {
                        return Err("cancelado".into());
                    }
                    std::fs::create_dir_all(&dir).map_err(|e| format!("crear carpeta: {e}"))?;
                    let (oniri_path, _, meta_path, meta_tmp) = session_files(&dir, &session_id);
                    let ms = crate::io::write_snapshot(&oniri_path, &snap, Some(&cancel_worker))?;
                    if cancel_worker.load(Ordering::Acquire) {
                        remove_session_files(&dir, &session_id);
                        return Err("cancelado".into());
                    }
                    write_meta_atomic(&meta_path, &meta_tmp, &meta)?;
                    if cancel_worker.load(Ordering::Acquire) {
                        remove_session_files(&dir, &session_id);
                        return Err("cancelado".into());
                    }
                    Ok((stamp, ms))
                })();
                let _ = tx.send(res);
                if let Some(c) = repaint {
                    c.request_repaint();
                }
            })
            .ok();

        if handle.is_some() {
            self.ui.autosave.in_flight = Some(AutosaveJob { session_id: job_sid, rx, cancelled, handle });
        } else {
            self.ui.autosave.last_error = Some("No se pudo iniciar el hilo de respaldo".into());
        }
    }

    pub(crate) fn trigger_autosave_now(&mut self, ctx: Option<&egui::Context>) {
        if self.ui.autosave.recovery_dir.is_none() || self.ui.autosave.in_flight.is_some() || self.edit_in_progress() {
            return;
        }
        self.spawn_autosave(ctx);
    }

    pub(crate) fn autosave_tick(&mut self, ctx: &egui::Context) {
        if self.bench.is_some() || self.ui.autosave.recovery_dir.is_none() {
            return;
        }
        if ctx.input(|i| i.pointer.any_down()) {
            self.ui.autosave.last_pointer_down = Some(Instant::now());
        }
        if let Some(mut job) = self.ui.autosave.in_flight.take() {
            match job.rx.try_recv() {
                Ok(Ok((stamp, _ms))) => {
                    if let Some(h) = job.handle.take() {
                        let _ = h.join();
                    }
                    if job.session_id == self.ui.autosave.session_id {
                        self.ui.autosave.last_autosaved = Some(stamp);
                        self.ui.autosave.last_saved_at = Some(Instant::now());
                        self.ui.autosave.last_error = None;
                        self.ui.autosave.dirty_since = None;
                    } else {
                        self.record_background_tab_autosave(&job.session_id, stamp);
                    }
                }
                Ok(Err(e)) => {
                    if let Some(h) = job.handle.take() {
                        let _ = h.join();
                    }
                    if !job.cancelled.load(Ordering::Acquire) {
                        self.ui.autosave.last_error = Some(e);
                    }
                }
                Err(TryRecvError::Empty) => {
                    self.ui.autosave.in_flight = Some(job);
                    ctx.request_repaint_after(Duration::from_millis(250));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    if let Some(h) = job.handle.take() {
                        let _ = h.join();
                    }
                    if !job.cancelled.load(Ordering::Acquire) {
                        self.ui.autosave.last_error = Some("El respaldo terminó de forma inesperada".into());
                    }
                }
            }
        }

        if !self.ui.autosave.prefs.enabled {
            self.ui.autosave.dirty_since = None;
            return;
        }
        if self.edit_in_progress() || ctx.input(|i| i.pointer.any_down()) {
            if self.has_unsaved_changes() {
                self.ui.autosave.dirty_since.get_or_insert_with(Instant::now);
                ctx.request_repaint_after(Duration::from_secs(1));
            }
            return;
        }
        let stamp = self.doc_stamp();
        if self.ui.session.is_saved_stamp(&stamp) {
            self.ui.autosave.dirty_since = None;
            return;
        }
        if self.ui.autosave.last_autosaved.as_ref() == Some(&stamp) {
            self.ui.autosave.dirty_since = None;
            return;
        }
        let dirty_since = *self.ui.autosave.dirty_since.get_or_insert_with(Instant::now);
        let interval_secs = self.ui.autosave.prefs.interval_secs.clamp(MIN_INTERVAL_SECS, MAX_INTERVAL_SECS);
        let interval = Duration::from_secs(interval_secs);
        let due_wait = match self.ui.autosave.last_save_attempt {
            None => interval.min(Duration::from_secs(FIRST_SAVE_DELAY_SECS)).checked_sub(dirty_since.elapsed()),
            Some(t) => interval.checked_sub(t.elapsed()),
        };
        if let Some(remaining) = due_wait {
            ctx.request_repaint_after(remaining.min(Duration::from_secs(5)));
            return;
        }
        let overdue = self
            .ui
            .autosave
            .last_save_attempt
            .map(|t| t.elapsed() >= interval.saturating_mul(2))
            .unwrap_or_else(|| dirty_since.elapsed() >= interval.saturating_mul(2));
        if !overdue && self.ui.autosave.last_pointer_down.is_some_and(|t| t.elapsed() < Duration::from_millis(IDLE_GRACE_MS)) {
            ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        self.spawn_autosave(Some(ctx));
    }

    pub(crate) fn clear_session_autosave(&mut self) {
        let old_session = self.ui.autosave.session_id.clone();
        if let Some(job) = self.ui.autosave.in_flight.take() {
            job.cancelled.store(true, Ordering::Release);
            // Rotate session id so the still-finishing worker cannot collide with future saves.
            self.ui.autosave.session_id = new_session_id();
        }
        if let Some(dir) = &self.ui.autosave.recovery_dir {
            remove_session_files(dir, &old_session);
        }
        self.ui.autosave.last_autosaved = None;
        self.ui.autosave.dirty_since = None;
        self.ui.autosave.last_saved_at = None;
        self.ui.autosave.last_error = None;
        self.ui.autosave.last_save_attempt = None;
    }

    pub(crate) fn shutdown_autosave(&mut self) {
        if let Some(mut job) = self.ui.autosave.in_flight.take() {
            job.cancelled.store(true, Ordering::Release);
            if let Some(h) = job.handle.take() {
                let _ = h.join();
            }
        }
        if let Some(dir) = &self.ui.autosave.recovery_dir {
            remove_session_files(dir, &self.ui.autosave.session_id);
            for sid in self.all_tab_autosave_sessions() {
                remove_session_files(dir, &sid);
            }
        }
    }

    pub(crate) fn recover_entry(&mut self, index: usize) -> Result<(), String> {
        let Some(entry) = self.ui.autosave.pending_recovery.get(index).cloned() else {
            return Err("Respaldo no encontrado".into());
        };
        let (doc, fps, range, _ms) = crate::io::load_project(&entry.oniri_path)?;
        self.replace_document(doc, fps, range, entry.meta.original_path.clone(), entry.meta.doc_name.clone());
        self.mark_unsaved();

        // Adopt the recovered snapshot into the current session so an immediate second crash
        // still preserves the recovered work.
        if let Some(dir) = self.ui.autosave.recovery_dir.clone() {
            let sid = self.ui.autosave.session_id.clone();
            let (new_oniri, _, new_meta, new_meta_tmp) = session_files(&dir, &sid);
            if std::fs::create_dir_all(&dir).is_ok() {
                let moved = std::fs::rename(&entry.oniri_path, &new_oniri)
                    .or_else(|_| std::fs::copy(&entry.oniri_path, &new_oniri).map(|_| {
                        let _ = std::fs::remove_file(&entry.oniri_path);
                    }));
                if moved.is_ok() {
                    let meta = RecoveryMeta {
                        session_id: sid,
                        pid: std::process::id(),
                        saved_at_unix: now_unix_secs(),
                        original_path: self.ui.io.current_path.clone(),
                        doc_name: self.ui.session.doc_name.clone(),
                        width: self.doc.width,
                        height: self.doc.height,
                        fps: self.fps,
                        layer_count: self.doc.layers.len(),
                    };
                    if write_meta_atomic(&new_meta, &new_meta_tmp, &meta).is_ok() {
                        self.ui.autosave.last_autosaved = Some(self.doc_stamp());
                        self.ui.autosave.last_saved_at = Some(Instant::now());
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&entry.meta_path);
        self.ui.autosave.pending_recovery.remove(index);
        self.ui.autosave.recovery_error = None;
        if self.ui.autosave.pending_recovery.is_empty() {
            self.ui.autosave.recovery_modal_open = false;
        }
        self.status_msg = "Proyecto recuperado — recuerda guardar (Ctrl+S)".into();
        Ok(())
    }

    pub(crate) fn discard_recovery_entry(&mut self, index: usize) {
        if index >= self.ui.autosave.pending_recovery.len() {
            return;
        }
        let entry = self.ui.autosave.pending_recovery.remove(index);
        let _ = std::fs::remove_file(&entry.oniri_path);
        let _ = std::fs::remove_file(&entry.meta_path);
        self.ui.autosave.recovery_error = None;
        if self.ui.autosave.pending_recovery.is_empty() {
            self.ui.autosave.recovery_modal_open = false;
        }
    }

    fn save_recovery_copy(&mut self, index: usize) {
        let Some(entry) = self.ui.autosave.pending_recovery.get(index).cloned() else { return };
        let suggested = entry
            .meta
            .original_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .or_else(|| entry.meta.doc_name.clone())
            .unwrap_or_else(|| "recuperado".into());
        let Some(mut dest) = rfd::FileDialog::new()
            .add_filter("Proyecto Oniri", &["oniri"])
            .set_file_name(format!("{suggested}_recuperado.oniri"))
            .save_file()
        else {
            return;
        };
        if dest.extension().is_none() {
            dest.set_extension("oniri");
        }
        match std::fs::copy(&entry.oniri_path, &dest) {
            Ok(_) => {
                self.ui.autosave.recovery_error = None;
                self.status_msg = format!("Copia guardada en {}", dest.display());
            }
            Err(e) => {
                self.ui.autosave.recovery_error = Some(format!("Error al copiar: {e}"));
            }
        }
    }

    pub(crate) fn recovery_window(&mut self, ctx: &egui::Context) {
        if !self.recovery_open() || self.confirm_open() {
            return;
        }
        let entries = self.ui.autosave.pending_recovery.clone();
        let err_msg = self.ui.autosave.recovery_error.clone();
        let mut recover_idx = None;
        let mut copy_idx = None;
        let mut discard_idx = None;
        let mut close_later = false;

        egui::Modal::new(egui::Id::new("oniri_recovery")).show(ctx, |ui| {
            ui.set_width(500.0);
            ui.label(
                egui::RichText::new("Recuperación tras cierre inesperado")
                    .strong()
                    .size(15.0)
                    .color(pal::ACCENT_LAVENDER()),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Oniri encontró respaldos automáticos de una sesión que no se cerró correctamente.",
                )
                .color(pal::TEXT_DIM()),
            );
            if let Some(err) = &err_msg {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(err).color(pal::DANGER()));
            }
            ui.add_space(8.0);
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for (i, entry) in entries.iter().enumerate() {
                    let meta = &entry.meta;
                    egui::Frame::new()
                        .fill(pal::BG_PANEL())
                        .stroke(egui::Stroke::new(1.0_f32, pal::BORDER()))
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(entry_title(meta)).strong().color(pal::TEXT()));
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}×{} · {} fps · {} capas · {}",
                                    meta.width,
                                    meta.height,
                                    meta.fps,
                                    meta.layer_count,
                                    format_age_es(meta.saved_at_unix)
                                ))
                                .size(11.0)
                                .color(pal::TEXT_DIM()),
                            );
                            if let Some(orig) = &meta.original_path {
                                ui.label(
                                    egui::RichText::new(orig.to_string_lossy().into_owned())
                                        .size(10.5)
                                        .color(pal::TEXT_DIM()),
                                );
                            }
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                if ui.button("Recuperar").clicked() {
                                    recover_idx = Some(i);
                                }
                                if ui.button("Guardar copia…").clicked() {
                                    copy_idx = Some(i);
                                }
                                if ui.button(egui::RichText::new("Descartar").color(pal::DANGER())).clicked() {
                                    discard_idx = Some(i);
                                }
                            });
                        });
                    ui.add_space(6.0);
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("Más tarde").clicked() {
                    close_later = true;
                }
            });
        });

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            close_later = true;
        }
        if let Some(i) = recover_idx {
            if let Err(e) = self.recover_entry(i) {
                self.ui.autosave.recovery_error = Some(format!("Error al recuperar: {e}"));
            }
            ctx.request_repaint();
        } else if let Some(i) = copy_idx {
            self.save_recovery_copy(i);
            ctx.request_repaint();
        } else if let Some(i) = discard_idx {
            self.discard_recovery_entry(i);
            ctx.request_repaint();
        } else if close_later {
            self.ui.autosave.recovery_modal_open = false;
            ctx.request_repaint();
        }
    }

    pub(crate) fn menu_autosave(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.menu_button("Guardado automático", |ui| {
            ui.set_min_width(210.0);
            let mut enabled = self.ui.autosave.prefs.enabled;
            if ui.checkbox(&mut enabled, "Activado").changed() {
                self.ui.autosave.prefs.enabled = enabled;
                self.save_autosave_prefs();
            }
            ui.separator();
            ui.label(egui::RichText::new("Intervalo").size(11.0).color(pal::TEXT_DIM()));
            let mut current = self.ui.autosave.prefs.interval_secs;
            for &(secs, label) in INTERVAL_PRESETS {
                if ui.radio_value(&mut current, secs, label).changed() {
                    self.ui.autosave.prefs.interval_secs = secs;
                    self.save_autosave_prefs();
                }
            }
            ui.separator();
            let can_save_now = self.has_unsaved_changes() && self.ui.autosave.in_flight.is_none();
            if ui.add_enabled(can_save_now, egui::Button::new("Guardar respaldo ahora")).clicked() {
                self.trigger_autosave_now(Some(ctx));
                ui.close_menu();
            }
            if ui.button("Recuperar sesión anterior…").clicked() {
                self.open_recovery_modal();
                ui.close_menu();
            }
        });
    }

    pub(crate) fn autosave_status_chip(&self, ui: &mut egui::Ui) {
        if self.ui.autosave.in_flight.is_some() {
            super::widgets::info_chip(ui, "Respaldando…", pal::ACCENT_LAVENDER());
        } else if let Some(err) = &self.ui.autosave.last_error {
            let r = ui.label(egui::RichText::new("Respaldo ⚠").size(10.5).color(pal::DANGER()));
            r.on_hover_ui(|ui| {
                ui.label(format!("Error de guardado automático: {err}"));
            });
        } else if self.has_unsaved_changes() {
            if let Some(saved_at) = self.ui.autosave.last_saved_at {
                let r = ui.label(egui::RichText::new("Respaldado").size(10.5).color(pal::TEXT_DIM()));
                r.on_hover_ui(|ui| {
                    let secs = saved_at.elapsed().as_secs();
                    let when = if secs < 60 {
                        "hace unos segundos".to_string()
                    } else {
                        format!("hace {} min", secs / 60)
                    };
                    let dir_str = self
                        .ui
                        .autosave
                        .recovery_dir
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    ui.label(format!("Respaldo automático {when}\n{dir_str}"));
                });
            } else if !self.ui.autosave.prefs.enabled {
                ui.label(egui::RichText::new("Autoguardado off").size(10.5).color(pal::TEXT_DIM()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oniri_autosave_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_for_autosave(app: &mut OniriApp, ctx: &egui::Context) {
        for _ in 0..100 {
            if app.ui.autosave.in_flight.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
            app.autosave_tick(ctx);
        }
        assert!(app.ui.autosave.in_flight.is_none(), "autosave worker did not finish");
    }

    fn paint(app: &mut OniriApp) {
        app.stroke_begin(egui::pos2(16.0, 16.0), 1.0);
        app.stroke_move(egui::pos2(48.0, 32.0), 1.0, false);
        app.stroke_end();
    }

    #[test]
    fn prefs_roundtrip_and_clamp() {
        let dir = temp_dir("prefs");
        let p = dir.join("autosave.json");
        let prefs = AutosavePrefs { enabled: false, interval_secs: 1 };
        prefs.save_to(&p).unwrap();
        let loaded = AutosavePrefs::load_from(&p);
        assert_eq!(loaded, AutosavePrefs { enabled: false, interval_secs: MIN_INTERVAL_SECS });

        let too_big = AutosavePrefs { enabled: true, interval_secs: 9999 };
        too_big.save_to(&p).unwrap();
        assert_eq!(AutosavePrefs::load_from(&p).interval_secs, MAX_INTERVAL_SECS);

        std::fs::write(&p, b"{bad json").unwrap();
        assert_eq!(AutosavePrefs::load_from(&p), AutosavePrefs::default());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn autosave_writes_and_recovers_dirty_document() {
        let dir = temp_dir("recover");
        let prefs = dir.join("autosave.json");
        let rec = dir.join("recovery");
        let ctx = egui::Context::default();

        let mut app1 = OniriApp::new(None, crate::appearance::Appearance::default());
        app1.init_autosave_at(prefs.clone(), rec.clone());
        app1.ui.session.doc_name = Some("ZombieSketch".into());
        app1.doc.layers[1].name = "Ink".into();
        paint(&mut app1);
        let (w, h) = (app1.doc.width, app1.doc.height);
        let surf = app1.doc.layers[1]
            .static_surf
            .get_or_insert_with(|| crate::tiles::TiledSurface::new(w, h));
        let ti = surf.tile_index(10, 12);
        let off = ((12 % crate::tiles::TILE) * crate::tiles::TILE + (10 % crate::tiles::TILE)) as usize * 4;
        surf.tile_mut_or_create(ti)[off..off + 4].copy_from_slice(&[90, 120, 200, 255]);
        let old_session = app1.ui.autosave.session_id.clone();

        app1.trigger_autosave_now(Some(&ctx));
        wait_for_autosave(&mut app1, &ctx);
        assert!(app1.ui.autosave.last_error.is_none());
        let (oniri_path, _, meta_path, _) = session_files(&rec, &old_session);
        assert!(oniri_path.exists() && meta_path.exists());

        // Simulate crash: overwrite saved metadata PID to a dead PID (0 is never an oniri process).
        let mut meta: RecoveryMeta = serde_json::from_slice(&std::fs::read(&meta_path).unwrap()).unwrap();
        meta.pid = 0;
        std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();

        let mut app2 = OniriApp::new(None, crate::appearance::Appearance::default());
        app2.init_autosave_at(prefs, rec.clone());
        assert!(app2.recovery_open());
        assert_eq!(app2.ui.autosave.pending_recovery.len(), 1);
        app2.recover_entry(0).unwrap();
        assert!(!app2.recovery_open());
        assert!(app2.has_unsaved_changes());
        assert_eq!(app2.ui.session.doc_name.as_deref(), Some("ZombieSketch"));
        assert_eq!(app2.doc.layers[1].name, "Ink");
        assert_eq!(app2.doc.layers[1].static_surf.as_ref().unwrap().pixel(10, 12), [90, 120, 200, 255]);

        // Recovered snapshot is adopted into the new session's recovery slot.
        let (new_oniri, _, new_meta, _) = session_files(&rec, &app2.ui.autosave.session_id);
        assert!(new_oniri.exists() && new_meta.exists());
        assert!(!oniri_path.exists() && !meta_path.exists());

        app2.shutdown_autosave();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn manual_save_and_clean_exit_clear_recovery() {
        let dir = temp_dir("clear");
        let prefs = dir.join("autosave.json");
        let rec = dir.join("recovery");
        let ctx = egui::Context::default();

        let mut app = OniriApp::new(None, crate::appearance::Appearance::default());
        app.init_autosave_at(prefs, rec.clone());
        paint(&mut app);
        let sid1 = app.ui.autosave.session_id.clone();
        app.trigger_autosave_now(Some(&ctx));
        wait_for_autosave(&mut app, &ctx);
        let (oniri1, _, meta1, _) = session_files(&rec, &sid1);
        assert!(oniri1.exists() && meta1.exists());

        // Manual save clears recovery files.
        app.ui.io.current_path = Some(dir.join("saved.oniri"));
        assert!(app.io_save(false));
        assert!(!oniri1.exists() && !meta1.exists());

        // Another edit + autosave + clean exit clears recovery files too.
        paint(&mut app);
        let sid2 = app.ui.autosave.session_id.clone();
        app.trigger_autosave_now(Some(&ctx));
        wait_for_autosave(&mut app, &ctx);
        let (oniri2, _, meta2, _) = session_files(&rec, &sid2);
        assert!(oniri2.exists() && meta2.exists());
        app.shutdown_autosave();
        assert!(!oniri2.exists() && !meta2.exists());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn discard_recovery_deletes_files_and_closes_modal() {
        let dir = temp_dir("discard");
        let rec = dir.join("recovery");
        std::fs::create_dir_all(&rec).unwrap();
        let oniri = rec.join("s_dead_1_1.oniri");
        let meta_path = rec.join("s_dead_1_1.json");
        std::fs::write(&oniri, b"dummy").unwrap();
        let meta = RecoveryMeta {
            session_id: "s_dead_1_1".into(),
            pid: 0,
            saved_at_unix: now_unix_secs(),
            original_path: None,
            doc_name: Some("Old".into()),
            width: 32,
            height: 32,
            fps: 24,
            layer_count: 2,
        };
        std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();

        let mut app = OniriApp::new(None, crate::appearance::Appearance::default());
        app.init_autosave_at(dir.join("autosave.json"), rec);
        assert!(app.recovery_open());
        app.discard_recovery_entry(0);
        assert!(!app.recovery_open());
        assert!(!oniri.exists() && !meta_path.exists());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn scan_ignores_own_session_and_corrupt_or_missing_files() {
        let dir = temp_dir("scan");
        let own = "s_own_1_1";
        let write_pair = |sid: &str, pid: u32, with_oniri: bool, size: &[u8]| {
            if with_oniri {
                std::fs::write(dir.join(format!("{sid}.oniri")), size).unwrap();
            }
            let meta = RecoveryMeta {
                session_id: sid.into(),
                pid,
                saved_at_unix: 100,
                original_path: None,
                doc_name: None,
                width: 16,
                height: 16,
                fps: 12,
                layer_count: 1,
            };
            std::fs::write(dir.join(format!("{sid}.json")), serde_json::to_vec(&meta).unwrap()).unwrap();
        };

        write_pair(own, 0, true, b"abc");
        write_pair("s_missing_1_1", 0, false, b"");
        write_pair("s_empty_1_1", 0, true, b"");
        std::fs::write(dir.join("s_corrupt_1_1.json"), b"{broken").unwrap();
        write_pair("s_valid_1_1", 0, true, b"valid");
        std::fs::write(dir.join("s_99999999_1_1.oniri.tmp"), b"orphan").unwrap();

        let found = scan_recovery_entries(&dir, own);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].meta.session_id, "s_valid_1_1");
        assert!(!dir.join("s_99999999_1_1.oniri.tmp").exists());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn prune_recovery_caps_count_age_bytes_and_orphans() {
        let dir = temp_dir("prune");
        let now = now_unix_secs();
        let write_entry = |sid: &str, saved_at_unix: u64, data: &[u8]| {
            std::fs::write(dir.join(format!("{sid}.oniri")), data).unwrap();
            let meta = RecoveryMeta {
                session_id: sid.into(),
                pid: 0,
                saved_at_unix,
                original_path: None,
                doc_name: Some(sid.into()),
                width: 16,
                height: 16,
                fps: 12,
                layer_count: 1,
            };
            std::fs::write(dir.join(format!("{sid}.json")), serde_json::to_vec(&meta).unwrap()).unwrap();
        };

        // 12 recent entries -> cap at MAX_RECOVERY_ENTRIES (10), dropping the 2 oldest.
        for i in 0..12u64 {
            write_entry(&format!("s_recent_{i}"), now.saturating_sub(i * 10), b"ok");
        }
        // 1 very old entry beyond MAX_RECOVERY_AGE_SECS -> dropped (not newest).
        write_entry("s_too_old", now.saturating_sub(MAX_RECOVERY_AGE_SECS + 3600), b"old");
        // Corrupt metadata with dead PID + matching orphan .oniri -> both removed.
        std::fs::write(dir.join("s_99999998_1_1.json"), b"{bad").unwrap();
        std::fs::write(dir.join("s_99999998_1_1.oniri"), b"orphan").unwrap();

        let found = scan_recovery_entries(&dir, "s_own_0_0");
        assert_eq!(found.len(), MAX_RECOVERY_ENTRIES);
        assert_eq!(found[0].meta.session_id, "s_recent_0");
        assert!(!dir.join("s_recent_10.oniri").exists());
        assert!(!dir.join("s_recent_11.oniri").exists());
        assert!(!dir.join("s_too_old.oniri").exists());
        assert!(!dir.join("s_99999998_1_1.oniri").exists());
        assert!(!dir.join("s_99999998_1_1.json").exists());

        // Single expired entry that IS the newest -> always kept.
        let dir2 = temp_dir("prune_keep_newest");
        let meta = RecoveryMeta {
            session_id: "s_only_old".into(),
            pid: 0,
            saved_at_unix: now.saturating_sub(MAX_RECOVERY_AGE_SECS + 999),
            original_path: None,
            doc_name: None,
            width: 16,
            height: 16,
            fps: 12,
            layer_count: 1,
        };
        std::fs::write(dir2.join("s_only_old.oniri"), b"keep").unwrap();
        std::fs::write(dir2.join("s_only_old.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
        let found2 = scan_recovery_entries(&dir2, "s_own_0_0");
        assert_eq!(found2.len(), 1);
        assert_eq!(found2[0].meta.session_id, "s_only_old");

        std::fs::remove_dir_all(&dir).ok();
        std::fs::remove_dir_all(&dir2).ok();
    }
}
