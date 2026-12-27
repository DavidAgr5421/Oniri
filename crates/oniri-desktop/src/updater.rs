//! Comprobador de actualizaciones integrado de Oniri (GitHub Releases y canal Dev por commits).
//!
//! - Sin crates externos: usa `winhttp.dll` nativo en Windows y `curl`/`wget` en Linux, siempre
//!   en hilos en segundo plano para no bloquear nunca el hilo de interfaz.
//! - Canal Estable: consulta únicamente GitHub Releases (`/releases/latest`) y compara SemVer.
//! - Canal Dev: consulta el último commit de la rama `master` y enriquece con el artefacto de la
//!   pre-release continua `dev` (Windows `.exe`/`.zip` y Linux `.tar.gz`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const BUILD_CHANNEL: &str = env!("ONIRI_BUILD_CHANNEL");
pub const BUILD_COMMIT_SHA: &str = env!("ONIRI_GIT_SHA");
pub const BUILD_COMMIT_SHORT: &str = env!("ONIRI_GIT_SHORT_SHA");
pub const REPO_OWNER: &str = "DavidAgr5421";
pub const REPO_NAME: &str = "Oniri";
pub const DEV_BRANCH: &str = "master";
pub const DEV_RELEASE_TAG: &str = "dev";

const MAX_JSON_BYTES: usize = 512 * 1024;
const MAX_ASSET_BYTES: usize = 256 * 1024 * 1024;

pub fn is_dev_build() -> bool {
    BUILD_CHANNEL == "dev"
}

pub fn display_version() -> String {
    if is_dev_build() {
        if BUILD_COMMIT_SHORT != "unknown" && !BUILD_COMMIT_SHORT.is_empty() {
            format!("v{CURRENT_VERSION}-dev ({BUILD_COMMIT_SHORT})")
        } else {
            format!("v{CURRENT_VERSION}-dev")
        }
    } else {
        format!("v{CURRENT_VERSION}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    Stable,
    Dev,
}

impl Default for UpdateChannel {
    fn default() -> Self {
        if is_dev_build() {
            Self::Dev
        } else {
            Self::Stable
        }
    }
}

impl UpdateChannel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "Estable (solo lanzamientos)",
            Self::Dev => "Dev (por commits)",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Stable => "ESTABLE",
            Self::Dev => "DEV",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub pre: Option<String>,
}

pub fn parse_version(raw: &str) -> Option<SemVer> {
    let s = raw.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) => (c, Some(p.to_string())),
        None => (s, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some(SemVer { major, minor, patch, pre })
}

pub fn is_newer(current: &str, candidate: &str) -> bool {
    let (Some(a), Some(b)) = (parse_version(current), parse_version(candidate)) else {
        return false;
    };
    match (a.major, a.minor, a.patch).cmp(&(b.major, b.minor, b.patch)) {
        std::cmp::Ordering::Less => true,
        std::cmp::Ordering::Greater => false,
        std::cmp::Ordering::Equal => match (a.pre, b.pre) {
            // 1.0.0 > 1.0.0-beta.1
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (Some(pa), Some(pb)) => pb > pa,
            (None, None) => false,
        },
    }
}

pub fn is_newer_commit(current_sha: &str, remote_sha: &str) -> bool {
    let cur = current_sha.trim().to_ascii_lowercase();
    let rem = remote_sha.trim().to_ascii_lowercase();
    if rem.is_empty() {
        return false;
    }
    if cur.is_empty() || cur == "unknown" {
        return true;
    }
    !(rem.starts_with(&cur) || cur.starts_with(&rem))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub title: String,
    pub notes: String,
    pub html_url: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size: u64,
    #[serde(default)]
    pub channel: UpdateChannel,
    #[serde(default)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
}

impl ReleaseInfo {
    pub fn short_commit(&self) -> Option<&str> {
        self.commit_sha.as_deref().map(|s| {
            let end = s.len().min(7);
            &s[..end]
        })
    }

    pub fn is_newer_than_current(&self) -> bool {
        is_update_available(self, CURRENT_VERSION, BUILD_COMMIT_SHA)
    }

    pub fn is_skipped(&self, prefs: &UpdaterPrefs) -> bool {
        match self.channel {
            UpdateChannel::Stable => prefs.skipped_version.as_deref() == Some(self.version.as_str()),
            UpdateChannel::Dev => match (prefs.skipped_commit.as_deref(), self.commit_sha.as_deref()) {
                (Some(skip), Some(sha)) => !is_newer_commit(skip, sha),
                _ => false,
            },
        }
    }

    pub fn badge_label(&self) -> String {
        match self.channel {
            UpdateChannel::Stable => format!("v{}", self.version),
            UpdateChannel::Dev => match self.short_commit() {
                Some(s) => format!("dev ({s})"),
                None => "dev".to_string(),
            },
        }
    }
}

pub fn is_update_available(info: &ReleaseInfo, current_version: &str, current_sha: &str) -> bool {
    match info.channel {
        UpdateChannel::Stable => is_newer(current_version, &info.version),
        UpdateChannel::Dev => info
            .commit_sha
            .as_deref()
            .is_some_and(|sha| is_newer_commit(current_sha, sha)),
    }
}

pub fn select_asset_for_platform(assets: &[serde_json::Value], is_windows: bool) -> (Option<String>, Option<String>, u64) {
    if is_windows {
        // Prioriza el instalador *setup*.exe; luego cualquier .exe; por último el .zip portátil.
        let mut best_setup: Option<(String, String, u64)> = None;
        let mut best_exe: Option<(String, String, u64)> = None;
        let mut best_zip: Option<(String, String, u64)> = None;
        for a in assets {
            let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let url = a.get("browser_download_url").and_then(|x| x.as_str()).unwrap_or("");
            let size = a.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
            let lo = name.to_lowercase();
            if lo.ends_with(".exe") && lo.contains("setup") && best_setup.is_none() {
                best_setup = Some((name.to_string(), url.to_string(), size));
            } else if lo.ends_with(".exe") && best_exe.is_none() {
                best_exe = Some((name.to_string(), url.to_string(), size));
            } else if lo.ends_with(".zip") && lo.contains("windows") && best_zip.is_none() {
                best_zip = Some((name.to_string(), url.to_string(), size));
            }
        }
        match best_setup.or(best_exe).or(best_zip) {
            Some((n, u, s)) => (Some(n), Some(u), s),
            None => (None, None, 0),
        }
    } else {
        // En Linux prioriza *linux*.tar.gz; luego cualquier .tar.gz; por último .appimage.
        let mut best_linux_tgz: Option<(String, String, u64)> = None;
        let mut best_tgz: Option<(String, String, u64)> = None;
        let mut best_appimage: Option<(String, String, u64)> = None;
        for a in assets {
            let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let url = a.get("browser_download_url").and_then(|x| x.as_str()).unwrap_or("");
            let size = a.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
            let lo = name.to_lowercase();
            if lo.ends_with(".tar.gz") && lo.contains("linux") && best_linux_tgz.is_none() {
                best_linux_tgz = Some((name.to_string(), url.to_string(), size));
            } else if lo.ends_with(".tar.gz") && best_tgz.is_none() {
                best_tgz = Some((name.to_string(), url.to_string(), size));
            } else if lo.ends_with(".appimage") && best_appimage.is_none() {
                best_appimage = Some((name.to_string(), url.to_string(), size));
            }
        }
        match best_linux_tgz.or(best_tgz).or(best_appimage) {
            Some((n, u, s)) => (Some(n), Some(u), s),
            None => (None, None, 0),
        }
    }
}

pub fn parse_github_release_json(json: &str) -> Result<ReleaseInfo, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("respuesta de GitHub inválida: {e}"))?;
    let tag = v.get("tag_name").and_then(|x| x.as_str()).ok_or("falta tag_name en la release")?.to_string();
    let version = tag.trim_start_matches(['v', 'V']).to_string();
    let title = v.get("name").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).unwrap_or(&tag).to_string();
    let notes = v.get("body").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let html_url = v
        .get("html_url")
        .and_then(|x| x.as_str())
        .unwrap_or(&format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/releases"))
        .to_string();
    let published_at = v.get("published_at").and_then(|x| x.as_str()).map(|s| s.to_string());

    let (asset_name, asset_url, asset_size) = match v.get("assets").and_then(|x| x.as_array()) {
        Some(assets) => select_asset_for_platform(assets, cfg!(windows)),
        None => (None, None, 0),
    };

    Ok(ReleaseInfo {
        version,
        tag,
        title,
        notes,
        html_url,
        asset_name,
        asset_url,
        asset_size,
        channel: UpdateChannel::Stable,
        commit_sha: None,
        published_at,
    })
}

pub fn parse_github_commit_json(json: &str) -> Result<ReleaseInfo, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("respuesta de commit inválida: {e}"))?;
    let sha = v
        .get("sha")
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .ok_or("falta sha en el commit de GitHub")?;
    let short: String = sha.chars().take(7).collect();
    let message = v
        .get("commit")
        .and_then(|c| c.get("message"))
        .and_then(|m| m.as_str())
        .unwrap_or("Sin mensaje de commit")
        .trim();
    let title = message.lines().next().unwrap_or(message).trim().to_string();
    let notes = message.to_string();
    let published_at = v
        .get("commit")
        .and_then(|c| c.get("committer").or_else(|| c.get("author")))
        .and_then(|a| a.get("date"))
        .and_then(|d| d.as_str())
        .map(|s| s.to_string());
    let html_url = v
        .get("html_url")
        .and_then(|x| x.as_str())
        .unwrap_or(&format!("https://github.com/{REPO_OWNER}/{REPO_NAME}/commits/{DEV_BRANCH}"))
        .to_string();

    Ok(ReleaseInfo {
        version: format!("dev-{short}"),
        tag: DEV_RELEASE_TAG.to_string(),
        title,
        notes,
        html_url,
        asset_name: None,
        asset_url: None,
        asset_size: 0,
        channel: UpdateChannel::Dev,
        commit_sha: Some(sha),
        published_at,
    })
}

fn extract_commit_from_body(body: &str) -> Option<String> {
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Commit:") {
            let token = rest.split_whitespace().next().unwrap_or("").trim();
            if !token.is_empty() {
                return Some(token.to_ascii_lowercase());
            }
        }
    }
    None
}

pub fn attach_dev_release_asset(info: &mut ReleaseInfo, release_json: &str, is_windows: bool) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(release_json) else {
        return;
    };
    if let Some(assets) = v.get("assets").and_then(|x| x.as_array()) {
        let (name, url, size) = select_asset_for_platform(assets, is_windows);
        if name.is_some() && url.is_some() {
            info.asset_name = name;
            info.asset_url = url;
            info.asset_size = size;
        }
    }
    let body = v.get("body").and_then(|x| x.as_str()).unwrap_or("");
    if let (Some(pkg_sha), Some(target_sha)) = (extract_commit_from_body(body), info.commit_sha.as_deref()) {
        if is_newer_commit(&pkg_sha, target_sha) {
            let pkg_short: String = pkg_sha.chars().take(7).collect();
            let note = format!(
                "\n\nNota: el paquete precompilado dev disponible corresponde al commit anterior ({pkg_short}) mientras termina la compilación en CI."
            );
            if !info.notes.contains("paquete precompilado dev") {
                info.notes.push_str(&note);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdaterPrefs {
    pub auto_check: bool,
    pub channel: UpdateChannel,
    pub skipped_version: Option<String>,
    pub skipped_commit: Option<String>,
}

impl Default for UpdaterPrefs {
    fn default() -> Self {
        Self {
            auto_check: true,
            channel: UpdateChannel::default(),
            skipped_version: None,
            skipped_commit: None,
        }
    }
}

impl UpdaterPrefs {
    pub fn default_path() -> PathBuf {
        crate::appearance::Appearance::config_path().with_file_name("updater.json")
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, json).map_err(|e| e.to_string())
    }
}

pub enum UpdateEvent {
    Checked(Result<ReleaseInfo, String>),
    Downloaded(Result<PathBuf, String>),
    Applied(Result<String, String>),
}

pub type WakeCallback = Box<dyn FnOnce() + Send>;

pub fn check_latest_async(channel: UpdateChannel, tx: Sender<UpdateEvent>, wake: Option<WakeCallback>) {
    let _ = std::thread::Builder::new().name("oniri-updater".into()).spawn(move || {
        let res = match channel {
            UpdateChannel::Stable => {
                let url = format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest");
                http_get_bytes(&url, MAX_JSON_BYTES, true)
                    .and_then(|b| String::from_utf8(b).map_err(|e| e.to_string()))
                    .and_then(|txt| parse_github_release_json(&txt))
            }
            UpdateChannel::Dev => {
                let commit_url = format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/commits/{DEV_BRANCH}");
                let mut parsed = http_get_bytes(&commit_url, MAX_JSON_BYTES, true)
                    .and_then(|b| String::from_utf8(b).map_err(|e| e.to_string()))
                    .and_then(|txt| parse_github_commit_json(&txt));
                if let Ok(ref mut info) = parsed {
                    let dev_rel_url =
                        format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/tags/{DEV_RELEASE_TAG}");
                    if let Ok(bytes) = http_get_bytes(&dev_rel_url, MAX_JSON_BYTES, true) {
                        if let Ok(rel_txt) = String::from_utf8(bytes) {
                            attach_dev_release_asset(info, &rel_txt, cfg!(windows));
                        }
                    }
                }
                parsed
            }
        };
        let _ = tx.send(UpdateEvent::Checked(res));
        if let Some(w) = wake {
            w();
        }
    });
}

pub fn download_asset_async(url: String, file_name: String, tx: Sender<UpdateEvent>, wake: Option<WakeCallback>) {
    let _ = std::thread::Builder::new().name("oniri-updater-dl".into()).spawn(move || {
        let safe_name = Path::new(&file_name)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
            .unwrap_or("oniri-update.bin");
        let dest = std::env::temp_dir().join(safe_name);
        let res = http_get_bytes(&url, MAX_ASSET_BYTES, false).and_then(|bytes| {
            std::fs::write(&dest, &bytes).map_err(|e| format!("error guardando actualización: {e}"))?;
            Ok(dest)
        });
        let _ = tx.send(UpdateEvent::Downloaded(res));
        if let Some(w) = wake {
            w();
        }
    });
}

pub fn apply_downloaded_update_async(path: PathBuf, tx: Sender<UpdateEvent>, wake: Option<WakeCallback>) {
    let _ = std::thread::Builder::new().name("oniri-updater-apply".into()).spawn(move || {
        let res = apply_downloaded_update(&path);
        let _ = tx.send(UpdateEvent::Applied(res));
        if let Some(w) = wake {
            w();
        }
    });
}

pub fn open_url_in_browser(url: &str) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

#[allow(dead_code)]
pub fn launch_installer(path: &Path) -> Result<(), String> {
    apply_downloaded_update(path).map(|_| ())
}

#[cfg(windows)]
fn apply_downloaded_update(path: &Path) -> Result<String, String> {
    let lo = path.to_string_lossy().to_lowercase();
    if lo.ends_with(".exe") {
        std::process::Command::new(path)
            .spawn()
            .map_err(|e| format!("no se pudo ejecutar el instalador: {e}"))?;
        Ok("Instalador iniciado. Sigue el asistente para completar la actualización.".into())
    } else if lo.ends_with(".zip") {
        let arg = format!("/select,{}", path.display());
        let _ = std::process::Command::new("explorer.exe").arg(arg).spawn();
        Ok("Archivo portátil abierto en el Explorador. Extrae y reemplaza Oniri.exe.".into())
    } else {
        std::process::Command::new(path)
            .spawn()
            .map_err(|e| format!("no se pudo ejecutar la actualización: {e}"))?;
        Ok("Actualización iniciada.".into())
    }
}

#[cfg(not(windows))]
fn find_install_script(extract_dir: &Path) -> Option<PathBuf> {
    let direct = extract_dir.join("install.sh");
    if direct.is_file() {
        return Some(direct);
    }
    let entries = std::fs::read_dir(extract_dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            let candidate = p.join("install.sh");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(not(windows))]
fn apply_downloaded_update(path: &Path) -> Result<String, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        let extract_dir = std::env::temp_dir().join("oniri-update-extract");
        let _ = std::fs::remove_dir_all(&extract_dir);
        std::fs::create_dir_all(&extract_dir)
            .map_err(|e| format!("no se pudo crear carpeta temporal: {e}"))?;

        let tar_status = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(path)
            .arg("-C")
            .arg(&extract_dir)
            .status()
            .map_err(|e| format!("no se pudo ejecutar tar para extraer: {e}"))?;
        if !tar_status.success() {
            return Err("falló la extracción del paquete .tar.gz".into());
        }

        if let Some(install_sh) = find_install_script(&extract_dir) {
            let status = std::process::Command::new("bash")
                .arg(&install_sh)
                .status();
            let _ = std::fs::remove_dir_all(&extract_dir);
            let status = status.map_err(|e| format!("no se pudo ejecutar install.sh: {e}"))?;
            if !status.success() {
                return Err(format!("install.sh terminó con error ({status})"));
            }
            return Ok(
                "Actualización instalada en ~/.local/bin/oniri. Reinicia Oniri para aplicar la nueva versión.".into(),
            );
        }
        let _ = std::fs::remove_dir_all(&extract_dir);
    }
    if let Some(parent) = path.parent() {
        let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
    }
    Ok("Paquete descargado. Se abrió la carpeta para instalarlo manualmente.".into())
}

/// Divide una URL `https://host/path` en `(host, port, path, secure)`.
#[cfg(windows)]
fn split_url(url: &str) -> Result<(String, u16, String, bool), String> {
    let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("esquema URL no soportado".into());
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().map_err(|_| "puerto inválido")?),
        None => (authority.to_string(), if secure { 443 } else { 80 }),
    };
    Ok((host, port, path, secure))
}

#[cfg(windows)]
fn http_get_bytes(url: &str, max_bytes: usize, accept_json: bool) -> Result<Vec<u8>, String> {
    use std::ffi::c_void;
    type HInternet = *mut c_void;
    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_OPTION_REDIRECT_POLICY: u32 = 88;
    const WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS: u32 = 2;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_HEADER_NAME_BY_INDEX: *const u16 = std::ptr::null();

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(agent: *const u16, access_type: u32, proxy: *const u16, bypass: *const u16, flags: u32) -> HInternet;
        fn WinHttpSetTimeouts(h: HInternet, resolve: i32, connect: i32, send: i32, receive: i32) -> i32;
        fn WinHttpConnect(h_session: HInternet, server: *const u16, port: u16, reserved: u32) -> HInternet;
        fn WinHttpOpenRequest(h_connect: HInternet, verb: *const u16, obj: *const u16, version: *const u16, referrer: *const u16, accept: *const *const u16, flags: u32) -> HInternet;
        fn WinHttpSetOption(h: HInternet, option: u32, buf: *const c_void, len: u32) -> i32;
        fn WinHttpAddRequestHeaders(h_req: HInternet, headers: *const u16, len: u32, modifiers: u32) -> i32;
        fn WinHttpSendRequest(h_req: HInternet, headers: *const u16, h_len: u32, optional: *const c_void, opt_len: u32, total_len: u32, ctx: usize) -> i32;
        fn WinHttpReceiveResponse(h_req: HInternet, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(h_req: HInternet, info_level: u32, name: *const u16, buf: *mut c_void, buf_len: *mut u32, index: *mut u32) -> i32;
        fn WinHttpQueryDataAvailable(h_req: HInternet, avail: *mut u32) -> i32;
        fn WinHttpReadData(h_req: HInternet, buf: *mut u8, to_read: u32, read: *mut u32) -> i32;
        fn WinHttpCloseHandle(h: HInternet) -> i32;
    }

    let w = |s: &str| -> Vec<u16> { s.encode_utf16().chain(std::iter::once(0)).collect() };
    let (host, port, path, secure) = split_url(url)?;

    unsafe {
        let ua = w(&format!("Oniri/{CURRENT_VERSION}"));
        let session = WinHttpOpen(ua.as_ptr(), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, std::ptr::null(), std::ptr::null(), 0);
        if session.is_null() {
            return Err("no se pudo inicializar WinHTTP".into());
        }
        WinHttpSetTimeouts(session, 10_000, 10_000, 15_000, 15_000);
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS;
        WinHttpSetOption(session, WINHTTP_OPTION_REDIRECT_POLICY, &policy as *const u32 as *const c_void, 4);

        let w_host = w(&host);
        let conn = WinHttpConnect(session, w_host.as_ptr(), port, 0);
        if conn.is_null() {
            WinHttpCloseHandle(session);
            return Err("no se pudo conectar con GitHub".into());
        }

        let verb = w("GET");
        let w_path = w(&path);
        let flags = if secure { WINHTTP_FLAG_SECURE } else { 0 };
        let req = WinHttpOpenRequest(conn, verb.as_ptr(), w_path.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), flags);
        if req.is_null() {
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(session);
            return Err("no se pudo crear la petición HTTPS".into());
        }

        if accept_json {
            let hdrs = w("Accept: application/vnd.github+json\r\n");
            WinHttpAddRequestHeaders(req, hdrs.as_ptr(), u32::MAX, 0x2000_0000);
        }

        let ok = WinHttpSendRequest(req, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) != 0
            && WinHttpReceiveResponse(req, std::ptr::null_mut()) != 0;
        if !ok {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(session);
            return Err("sin conexión o tiempo de espera agotado al consultar GitHub".into());
        }

        let mut status = 0u32;
        let mut status_len = 4u32;
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            WINHTTP_HEADER_NAME_BY_INDEX,
            &mut status as *mut u32 as *mut c_void,
            &mut status_len,
            std::ptr::null_mut(),
        );
        if status >= 400 {
            WinHttpCloseHandle(req);
            WinHttpCloseHandle(conn);
            WinHttpCloseHandle(session);
            return Err(format!("GitHub respondió HTTP {status}"));
        }

        let mut out = Vec::new();
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req, &mut avail) == 0 || avail == 0 {
                break;
            }
            let want = (avail as usize).min(64 * 1024);
            if out.len() + want > max_bytes {
                WinHttpCloseHandle(req);
                WinHttpCloseHandle(conn);
                WinHttpCloseHandle(session);
                return Err("la descarga excede el límite de tamaño".into());
            }
            let start = out.len();
            out.resize(start + want, 0);
            let mut read = 0u32;
            if WinHttpReadData(req, out[start..].as_mut_ptr(), want as u32, &mut read) == 0 {
                break;
            }
            out.truncate(start + read as usize);
        }

        WinHttpCloseHandle(req);
        WinHttpCloseHandle(conn);
        WinHttpCloseHandle(session);
        Ok(out)
    }
}

#[cfg(not(windows))]
fn read_bounded_stdout(mut child: std::process::Child, max_bytes: usize, tool: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut out = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        stdout
            .take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut out)
            .map_err(|e| format!("error leyendo salida de {tool}: {e}"))?;
    }
    if out.len() > max_bytes {
        let _ = child.kill();
        let _ = child.wait();
        return Err("la descarga excede el límite de tamaño".into());
    }
    let status = child.wait().map_err(|e| format!("error esperando a {tool}: {e}"))?;
    if !status.success() {
        let mut err_buf = String::new();
        if let Some(mut stderr) = child.stderr.take() {
            let _ = stderr.read_to_string(&mut err_buf);
        }
        let msg = err_buf.trim();
        return Err(if msg.is_empty() {
            format!("no se pudo consultar GitHub con {tool} ({status})")
        } else {
            format!("no se pudo consultar GitHub con {tool}: {msg}")
        });
    }
    Ok(out)
}

#[cfg(not(windows))]
fn http_get_bytes(url: &str, max_bytes: usize, accept_json: bool) -> Result<Vec<u8>, String> {
    use std::io::ErrorKind;
    use std::process::{Command, Stdio};

    let ua = format!("Oniri/{CURRENT_VERSION}");
    let curl_max_time = if accept_json { "20" } else { "300" };
    let mut curl_cmd = Command::new("curl");
    curl_cmd
        .args(["-fsSL", "--max-time", curl_max_time, "--connect-timeout", "10", "-A", &ua]);
    if accept_json {
        curl_cmd.args(["-H", "Accept: application/vnd.github+json"]);
    }
    curl_cmd.arg(url).stdout(Stdio::piped()).stderr(Stdio::piped());

    match curl_cmd.spawn() {
        Ok(child) => return read_bounded_stdout(child, max_bytes, "curl"),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(format!("no se pudo iniciar curl: {e}")),
    }

    let wget_timeout = if accept_json { "--timeout=20" } else { "--timeout=60" };
    let mut wget_cmd = Command::new("wget");
    wget_cmd.args(["-qO-", wget_timeout, &format!("--user-agent={ua}")]);
    if accept_json {
        wget_cmd.arg("--header=Accept: application/vnd.github+json");
    }
    wget_cmd.arg(url).stdout(Stdio::piped()).stderr(Stdio::piped());

    match wget_cmd.spawn() {
        Ok(child) => read_bounded_stdout(child, max_bytes, "wget"),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            Err("se requiere curl o wget instalado para comprobar actualizaciones en Linux".into())
        }
        Err(e) => Err(format!("no se pudo iniciar wget: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison() {
        assert!(is_newer("0.1.0", "v0.2.0"));
        assert!(is_newer("0.1.0", "0.1.1"));
        assert!(is_newer("0.1.0", "1.0.0"));
        assert!(is_newer("1.0.0-beta.1", "1.0.0"));
        assert!(!is_newer("0.2.0", "0.1.9"));
        assert!(!is_newer("0.2.0", "v0.2.0"));
        assert!(!is_newer("1.0.0", "1.0.0-rc.1"));
    }

    #[test]
    fn commit_sha_comparison() {
        assert!(!is_newer_commit("abc1234", "abc1234567890def"));
        assert!(!is_newer_commit("ABC1234567890DEF", "abc1234"));
        assert!(is_newer_commit("abc1234", "def5678901234abc"));
        assert!(is_newer_commit("unknown", "abc1234567890def"));
        assert!(is_newer_commit("", "abc1234567890def"));
        assert!(!is_newer_commit("abc1234", ""));
    }

    #[test]
    fn parse_github_release_prefers_exe_installer() {
        let sample = r#"{
            "tag_name": "v0.3.0",
            "name": "Oniri 0.3.0",
            "body": "Vectores, huesos y MCP.",
            "html_url": "https://github.com/DavidAgr5421/Oniri/releases/tag/v0.3.0",
            "published_at": "2026-12-22T01:00:00Z",
            "assets": [
                { "name": "Oniri-0.3.0-portable.exe", "browser_download_url": "https://example.com/portable.exe", "size": 150 },
                { "name": "Oniri-0.3.0-windows-x64-portable.zip", "browser_download_url": "https://example.com/p.zip", "size": 100 },
                { "name": "Oniri-Setup-0.3.0.exe", "browser_download_url": "https://example.com/s.exe", "size": 200 },
                { "name": "Oniri-0.3.0-linux-x64.tar.gz", "browser_download_url": "https://example.com/l.tar.gz", "size": 180 }
            ]
        }"#;
        let info = parse_github_release_json(sample).unwrap();
        assert_eq!(info.version, "0.3.0");
        assert_eq!(info.channel, UpdateChannel::Stable);
        assert_eq!(info.published_at.as_deref(), Some("2026-12-22T01:00:00Z"));
        if cfg!(windows) {
            assert_eq!(info.asset_name.as_deref(), Some("Oniri-Setup-0.3.0.exe"));
            assert_eq!(info.asset_size, 200);
        } else {
            assert_eq!(info.asset_name.as_deref(), Some("Oniri-0.3.0-linux-x64.tar.gz"));
            assert_eq!(info.asset_size, 180);
        }
    }

    #[test]
    fn select_asset_prefers_linux_tarball() {
        let assets: Vec<serde_json::Value> = serde_json::from_str(
            r#"[
                { "name": "Oniri-0.3.0-src.tar.gz", "browser_download_url": "https://example.com/src.tar.gz", "size": 50 },
                { "name": "Oniri-0.3.0-x64.AppImage", "browser_download_url": "https://example.com/app.AppImage", "size": 300 },
                { "name": "Oniri-0.3.0-linux-x64.tar.gz", "browser_download_url": "https://example.com/linux.tar.gz", "size": 180 },
                { "name": "Oniri-Setup-0.3.0.exe", "browser_download_url": "https://example.com/setup.exe", "size": 200 }
            ]"#,
        )
        .unwrap();
        let (name, url, size) = select_asset_for_platform(&assets, false);
        assert_eq!(name.as_deref(), Some("Oniri-0.3.0-linux-x64.tar.gz"));
        assert_eq!(url.as_deref(), Some("https://example.com/linux.tar.gz"));
        assert_eq!(size, 180);
    }

    #[test]
    fn parse_commit_and_attach_dev_release_asset() {
        let commit_json = r#"{
            "sha": "1234567890abcdef1234567890abcdef12345678",
            "html_url": "https://github.com/DavidAgr5421/Oniri/commit/1234567890abcdef",
            "commit": {
                "message": "feat: canal dev\n\nDetalles del cambio.",
                "committer": { "date": "2026-12-22T02:00:00Z" }
            }
        }"#;
        let mut info = parse_github_commit_json(commit_json).unwrap();
        assert_eq!(info.channel, UpdateChannel::Dev);
        assert_eq!(info.title, "feat: canal dev");
        assert_eq!(info.short_commit(), Some("1234567"));
        assert!(is_update_available(&info, "0.2.0", "deadbeef"));
        assert!(!is_update_available(&info, "0.2.0", "1234567"));

        let dev_rel_matching = r#"{
            "tag_name": "dev",
            "body": "Commit: 1234567890abcdef1234567890abcdef12345678\nBuild automática.",
            "assets": [
                { "name": "Oniri-Setup-0.2.0-dev.exe", "browser_download_url": "https://example.com/dev.exe", "size": 210 },
                { "name": "Oniri-0.2.0-dev-linux-x64.tar.gz", "browser_download_url": "https://example.com/dev.tar.gz", "size": 190 }
            ]
        }"#;
        attach_dev_release_asset(&mut info, dev_rel_matching, true);
        assert_eq!(info.asset_name.as_deref(), Some("Oniri-Setup-0.2.0-dev.exe"));
        assert!(!info.notes.contains("paquete precompilado dev"));

        let dev_rel_stale = r#"{
            "tag_name": "dev",
            "body": "Commit: aaaabbbbccccddddeeeeffff0000111122223333\nBuild anterior.",
            "assets": [
                { "name": "Oniri-0.2.0-dev-linux-x64.tar.gz", "browser_download_url": "https://example.com/dev-old.tar.gz", "size": 185 }
            ]
        }"#;
        attach_dev_release_asset(&mut info, dev_rel_stale, false);
        assert_eq!(info.asset_name.as_deref(), Some("Oniri-0.2.0-dev-linux-x64.tar.gz"));
        assert!(info.notes.contains("aaaabbb"));
    }

    #[test]
    fn updater_prefs_roundtrip_and_legacy_compat() {
        let path = std::env::temp_dir().join(format!("oniri_upd_prefs_{}.json", std::process::id()));
        let prefs = UpdaterPrefs {
            auto_check: false,
            channel: UpdateChannel::Dev,
            skipped_version: Some("0.2.0".into()),
            skipped_commit: Some("1234567".into()),
        };
        prefs.save_to(&path).unwrap();
        let loaded = UpdaterPrefs::load_from(&path);
        assert_eq!(loaded, prefs);

        let legacy = r#"{ "auto_check": true, "skipped_version": "0.1.0" }"#;
        std::fs::write(&path, legacy).unwrap();
        let loaded_legacy = UpdaterPrefs::load_from(&path);
        assert!(loaded_legacy.auto_check);
        assert_eq!(loaded_legacy.skipped_version.as_deref(), Some("0.1.0"));
        assert_eq!(loaded_legacy.skipped_commit, None);
        assert_eq!(loaded_legacy.channel, UpdateChannel::default());
        std::fs::remove_file(&path).ok();
    }
}
