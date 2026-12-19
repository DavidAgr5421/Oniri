//! Transporte local por tubería con nombre de Windows (`\\.\pipe\oniri-mcp`).
//! Sin puertos TCP: solo accesible localmente para el usuario actual y con testigo de sesión.

use super::commands::{Command, CommandResponse};
use super::PendingCmd;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Duration;

#[derive(Serialize, Deserialize)]
pub struct WireRequest {
    pub token: String,
    pub command: Command,
}

/// Envía una orden a la instancia abierta de Oniri por la tubería local.
pub fn send_request(pipe_name: &str, token: &str, command: Command) -> Result<CommandResponse, String> {
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_name)
        .map_err(|e| format!("Oniri no está escuchando en {pipe_name} ({e}). Activa «Puente IA (MCP)» en Ventana."))?;
    let req = WireRequest { token: token.to_string(), command };
    let mut line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    line.push('\n');
    f.write_all(line.as_bytes()).map_err(|e| format!("error escribiendo pipe: {e}"))?;
    f.flush().map_err(|e| format!("error enviando pipe: {e}"))?;
    let mut reader = BufReader::new(f);
    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).map_err(|e| format!("error leyendo respuesta pipe: {e}"))?;
    serde_json::from_str(&resp_line).map_err(|e| format!("respuesta inválida de Oniri: {e}"))
}

pub fn wake_server(pipe_name: &str) -> std::io::Result<()> {
    let _ = std::fs::OpenOptions::new().read(true).write(true).open(pipe_name)?;
    Ok(())
}

#[cfg(windows)]
pub fn serve_loop(pipe_name: &str, expected_token: String, stop: Arc<AtomicBool>, tx: Sender<PendingCmd>) {
    use std::ffi::c_void;
    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;
    const ERROR_PIPE_CONNECTED: u32 = 535;
    const BUF_SIZE: u32 = 64 * 1024;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *mut c_void,
        ) -> Handle;
        fn ConnectNamedPipe(h_named_pipe: Handle, lp_overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(h_named_pipe: Handle) -> i32;
        fn ReadFile(h_file: Handle, lp_buffer: *mut u8, n_bytes: u32, read: *mut u32, overlapped: *mut c_void) -> i32;
        fn WriteFile(h_file: Handle, lp_buffer: *const u8, n_bytes: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
        fn GetLastError() -> u32;
    }

    let wide: Vec<u16> = pipe_name.encode_utf16().chain(std::iter::once(0)).collect();

    while !stop.load(Ordering::Relaxed) {
        let h = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                BUF_SIZE,
                BUF_SIZE,
                0,
                std::ptr::null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let connected = unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) != 0 || GetLastError() == ERROR_PIPE_CONNECTED };
        if !connected || stop.load(Ordering::Relaxed) {
            unsafe {
                DisconnectNamedPipe(h);
                CloseHandle(h);
            }
            continue;
        }

        // Lee una línea JSON (hasta 16 MB para imágenes PNG trace_image).
        let mut raw = Vec::new();
        let mut chunk = vec![0u8; 16 * 1024];
        loop {
            let mut n = 0u32;
            let ok = unsafe { ReadFile(h, chunk.as_mut_ptr(), chunk.len() as u32, &mut n, std::ptr::null_mut()) };
            if ok == 0 || n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n as usize]);
            if raw.contains(&b'\n') || raw.len() > 16 * 1024 * 1024 {
                break;
            }
        }

        let resp = if let Ok(line) = std::str::from_utf8(&raw) {
            match serde_json::from_str::<WireRequest>(line.trim()) {
                Ok(req) if req.token == expected_token => {
                    let (rtx, rrx) = mpsc::channel();
                    if tx.send(PendingCmd { cmd: req.command, reply: rtx }).is_ok() {
                        rrx.recv_timeout(Duration::from_secs(30))
                            .unwrap_or_else(|_| CommandResponse::err("tiempo de espera agotado ejecutando la orden en Oniri"))
                    } else {
                        CommandResponse::err("puente MCP cerrado")
                    }
                }
                Ok(_) => CommandResponse::err("testigo de sesión MCP inválido"),
                Err(e) => CommandResponse::err(format!("JSON inválido: {e}")),
            }
        } else {
            CommandResponse::err("codificación UTF-8 inválida")
        };

        if let Ok(mut out) = serde_json::to_string(&resp) {
            out.push('\n');
            let bytes = out.as_bytes();
            let mut off = 0usize;
            while off < bytes.len() {
                let mut written = 0u32;
                let ok = unsafe { WriteFile(h, bytes[off..].as_ptr(), (bytes.len() - off) as u32, &mut written, std::ptr::null_mut()) };
                if ok == 0 || written == 0 {
                    break;
                }
                off += written as usize;
            }
        }

        unsafe {
            DisconnectNamedPipe(h);
            CloseHandle(h);
        }
    }
}

#[cfg(not(windows))]
pub fn serve_loop(_pipe_name: &str, _expected_token: String, _stop: Arc<AtomicBool>, _tx: Sender<PendingCmd>) {}
