//! Comprobador de actualizaciones integrado de Oniri (GitHub Releases API).
//!
//! - Sin crates externos: usa `winhttp.dll` nativo en Windows en hilos en segundo plano para no
//!   bloquear nunca el hilo de interfaz.
//! - Compara versiones semánticas (`v0.2.0 > 0.1.0`), permite omitir una versión, descargar el
//!   instalador `.exe` y abrir la página de lanzamientos en el navegador.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_OWNER: &str = "DavidAgr5421";
pub const REPO_NAME: &str = "Oniri";
const MAX_JSON_BYTES: usize = 512 * 1024;
const MAX_ASSET_BYTES: usize = 256 * 1024 * 1024;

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

    // Prioriza el instalador .exe de Windows; si no existe, toma el .zip portátil.
    let mut best_exe: Option<(String, String, u64)> = None;
    let mut best_zip: Option<(String, String, u64)> = None;
    if let Some(assets) = v.get("assets").and_then(|x| x.as_array()) {
        for a in assets {
            let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let url = a.get("browser_download_url").and_then(|x| x.as_str()).unwrap_or("");
            let size = a.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
            let lo = name.to_lowercase();
            if lo.ends_with(".exe") && best_exe.is_none() {
                best_exe = Some((name.to_string(), url.to_string(), size));
            } else if lo.ends_with(".zip") && lo.contains("windows") && best_zip.is_none() {
                best_zip = Some((name.to_string(), url.to_string(), size));
            }
        }
    }
    let (asset_name, asset_url, asset_size) = match best_exe.or(best_zip) {
        Some((n, u, s)) => (Some(n), Some(u), s),
        None => (None, None, 0),
    };

    Ok(ReleaseInfo { version, tag, title, notes, html_url, asset_name, asset_url, asset_size })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdaterPrefs {
    pub auto_check: bool,
    pub skipped_version: Option<String>,
}

impl Default for UpdaterPrefs {
    fn default() -> Self {
        Self { auto_check: true, skipped_version: None }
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
}

pub fn check_latest_async(tx: Sender<UpdateEvent>) {
    let _ = std::thread::Builder::new().name("oniri-updater".into()).spawn(move || {
        let url = format!("https://api.github.com/repos/{REPO_OWNER}/{REPO_NAME}/releases/latest");
        let res = http_get_bytes(&url, MAX_JSON_BYTES)
            .and_then(|b| String::from_utf8(b).map_err(|e| e.to_string()))
            .and_then(|txt| parse_github_release_json(&txt));
        let _ = tx.send(UpdateEvent::Checked(res));
    });
}

pub fn download_asset_async(url: String, file_name: String, tx: Sender<UpdateEvent>) {
    let _ = std::thread::Builder::new().name("oniri-updater-dl".into()).spawn(move || {
        let dest = std::env::temp_dir().join(file_name);
        let res = http_get_bytes(&url, MAX_ASSET_BYTES).and_then(|bytes| {
            std::fs::write(&dest, &bytes).map_err(|e| format!("error guardando instalador: {e}"))?;
            Ok(dest)
        });
        let _ = tx.send(UpdateEvent::Downloaded(res));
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

pub fn launch_installer(path: &Path) -> Result<(), String> {
    std::process::Command::new(path)
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar el instalador: {e}"))?;
    Ok(())
}

/// Divide una URL `https://host/path` en `(host, port, path, secure)`.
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
fn http_get_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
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

        let hdrs = w("Accept: application/vnd.github+json\r\n");
        WinHttpAddRequestHeaders(req, hdrs.as_ptr(), u32::MAX, 0x2000_0000);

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
fn http_get_bytes(_url: &str, _max_bytes: usize) -> Result<Vec<u8>, String> {
    Err("actualizador nativo disponible solo en Windows".into())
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
    fn parse_github_release_prefers_exe_installer() {
        let sample = r#"{
            "tag_name": "v0.3.0",
            "name": "Oniri 0.3.0",
            "body": "Vectores, huesos y MCP.",
            "html_url": "https://github.com/DavidAgr5421/Oniri/releases/tag/v0.3.0",
            "assets": [
                { "name": "Oniri-0.3.0-windows-x64-portable.zip", "browser_download_url": "https://example.com/p.zip", "size": 100 },
                { "name": "Oniri-Setup-0.3.0.exe", "browser_download_url": "https://example.com/s.exe", "size": 200 }
            ]
        }"#;
        let info = parse_github_release_json(sample).unwrap();
        assert_eq!(info.version, "0.3.0");
        assert_eq!(info.asset_name.as_deref(), Some("Oniri-Setup-0.3.0.exe"));
        assert_eq!(info.asset_size, 200);
    }

    #[test]
    fn updater_prefs_roundtrip() {
        let path = std::env::temp_dir().join(format!("oniri_upd_prefs_{}.json", std::process::id()));
        let prefs = UpdaterPrefs { auto_check: false, skipped_version: Some("0.2.0".into()) };
        prefs.save_to(&path).unwrap();
        let loaded = UpdaterPrefs::load_from(&path);
        assert_eq!(loaded, prefs);
        std::fs::remove_file(&path).ok();
    }
}
