//! Puente AI / MCP de Oniri (`PLAN_CONEXION_IA.md`).
//!
//! - Apagado por defecto: cero hilos y cero memoria extra hasta que el usuario lo activa.
//! - Un único binario: `oniri-desktop.exe --mcp` actúa como puente stdio JSON-RPC hacia la
//!   instancia abierta mediante una tubería con nombre de Windows (`\\.\pipe\oniri-mcp`)
//!   protegida con un testigo de sesión aleatorio en `%APPDATA%\Oniri\mcp_session.json`.

pub mod commands;
pub mod pipe;
pub mod server;

use commands::{Command, CommandResponse};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

pub const PIPE_NAME: &str = r"\\.\pipe\oniri-mcp";
const MAX_LOG: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionFile {
    pub pipe: String,
    pub token: String,
    pub pid: u32,
}

pub fn session_path() -> PathBuf {
    crate::appearance::Appearance::config_path().with_file_name("mcp_session.json")
}

fn generate_token() -> String {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) as u64;
    let pid = std::process::id() as u64;
    let mut x = t ^ pid.rotate_left(17) ^ 0x9E37_79B9_7F4A_7C15;
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    format!("{x:016x}")
}

pub struct PendingCmd {
    pub cmd: Command,
    pub reply: Sender<CommandResponse>,
}

/// Estado del puente MCP en la aplicación de escritorio (apagado por defecto).
pub struct McpBridge {
    pub enabled: bool,
    pub paused: bool,
    pub allow_edit_existing: bool,
    pub token: String,
    pub log: VecDeque<String>,
    pub ai_layer_ids: HashSet<u32>,
    stop: Option<Arc<AtomicBool>>,
    rx: Option<Receiver<PendingCmd>>,
    handle: Option<JoinHandle<()>>,
}

impl Default for McpBridge {
    fn default() -> Self {
        Self {
            enabled: false,
            paused: false,
            allow_edit_existing: false,
            token: String::new(),
            log: VecDeque::new(),
            ai_layer_ids: HashSet::new(),
            stop: None,
            rx: None,
            handle: None,
        }
    }
}

impl Drop for McpBridge {
    fn drop(&mut self) {
        self.stop_bridge();
    }
}

impl McpBridge {
    pub fn start_bridge(&mut self) -> Result<(), String> {
        if self.enabled {
            return Ok(());
        }
        let token = generate_token();
        let sf = SessionFile {
            pipe: PIPE_NAME.to_string(),
            token: token.clone(),
            pid: std::process::id(),
        };
        let sp = session_path();
        if let Some(dir) = sp.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        std::fs::write(&sp, serde_json::to_string_pretty(&sf).map_err(|e| e.to_string())?)
            .map_err(|e| format!("no se pudo escribir mcp_session.json: {e}"))?;

        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let tok_bg = token.clone();
        let handle = std::thread::Builder::new()
            .name("oniri-mcp-pipe".into())
            .spawn(move || {
                pipe::serve_loop(PIPE_NAME, tok_bg, stop_bg, tx);
            })
            .map_err(|e| format!("no se pudo iniciar hilo MCP: {e}"))?;

        self.token = token;
        self.stop = Some(stop);
        self.rx = Some(rx);
        self.handle = Some(handle);
        self.enabled = true;
        self.paused = false;
        self.push_log("Puente MCP iniciado (tubería local)");
        Ok(())
    }

    pub fn stop_bridge(&mut self) {
        if let Some(s) = self.stop.take() {
            s.store(true, Ordering::Relaxed);
        }
        // Despierta al `ConnectNamedPipe` bloqueado con una conexión local vacía.
        let _ = pipe::wake_server(PIPE_NAME);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
        self.rx = None;
        if self.enabled {
            let _ = std::fs::remove_file(session_path());
            self.push_log("Puente MCP detenido");
        }
        self.enabled = false;
    }

    pub fn drain_pending(&mut self) -> Vec<PendingCmd> {
        let Some(rx) = &self.rx else { return Vec::new() };
        let mut out = Vec::new();
        while let Ok(item) = rx.try_recv() {
            out.push(item);
        }
        out
    }

    pub fn push_log(&mut self, msg: impl Into<String>) {
        if self.log.len() >= MAX_LOG {
            self.log.pop_front();
        }
        self.log.push_back(msg.into());
    }
}

// ---------------------------------------------------------------------------
// Base64 en Rust puro (sin dependencias adicionales)
// ---------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { B64[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[(n & 63) as usize] as char } else { '=' });
    }
    out
}

pub fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\n' | b'\r' | b'\t'))
        .collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 4 != 0 {
        return Err("longitud base64 inválida".into());
    }
    let val = |b: u8| -> Result<u32, String> {
        match b {
            b'A'..=b'Z' => Ok((b - b'A') as u32),
            b'a'..=b'z' => Ok((b - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((b - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("carácter base64 inválido: {}", b as char)),
        }
    };
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for c in clean.chunks_exact(4) {
        let a = val(c[0])?;
        let b = val(c[1])?;
        let pad2 = c[2] == b'=';
        let pad3 = c[3] == b'=';
        let cc = if pad2 { 0 } else { val(c[2])? };
        let dd = if pad3 { 0 } else { val(c[3])? };
        let n = (a << 18) | (b << 12) | (cc << 6) | dd;
        out.push(((n >> 16) & 0xFF) as u8);
        if !pad2 {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !pad3 {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b64_roundtrip() {
        for raw in [&b""[..], b"a", b"ab", b"abc", b"Oniri MCP bridge 2026!"] {
            let enc = b64_encode(raw);
            let dec = b64_decode(&enc).unwrap();
            assert_eq!(dec.as_slice(), raw);
        }
    }
}
