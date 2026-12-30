//! Captura en Windows: soporte dual Windows Ink (`WM_POINTER*` + `GetPointerPenInfoHistory`) y
//! Wintab 1.1+ (`wintab32.dll` dinámico) para tabletas como Gaomon PD1560.

use super::wintab;

use super::{PenEntry, PenSample, PenSource, TabletApi, TabletDiagnostics, WINTAB_POINTER_ID};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::Instant;
use windows_sys::Win32::UI::Input::Pointer::{
    GetPointerPenInfo, GetPointerPenInfoHistory, GetPointerType, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT,
    POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_PEN_INFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE, PEN_MASK_ROTATION, PEN_MASK_TILT_X,
    PEN_MASK_TILT_Y, PT_PEN, WM_ACTIVATE, WM_POINTERDOWN, WM_POINTERUP, WM_POINTERUPDATE,
};
use winit::platform::windows::EventLoopBuilderExtWindows;

/// Entradas de historial leídas por mensaje (si hay más, quedan las más recientes).
const HISTORY: usize = 64;
/// Ventana (ms) durante la cual Windows Ink mantiene prioridad en modo `Auto`.
const WININK_PRIORITY_MS: u64 = 500;

static HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static TABLET_API: AtomicU8 = AtomicU8::new(TabletApi::Auto as u8);
static LAST_WININK_MS: AtomicU64 = AtomicU64::new(0);
static LAST_WINTAB_MS: AtomicU64 = AtomicU64::new(0);
static WININK_PACKETS: AtomicU64 = AtomicU64::new(0);
static WINTAB_PACKETS: AtomicU64 = AtomicU64::new(0);
static WINTAB_DLL_FOUND: AtomicBool = AtomicBool::new(false);

thread_local! {
    static WINTAB: RefCell<Option<wintab::WintabState>> = const { RefCell::new(None) };
}

fn now_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn current_api() -> TabletApi {
    match TABLET_API.load(Ordering::Relaxed) {
        1 => TabletApi::WindowsInk,
        2 => TabletApi::Wintab,
        _ => TabletApi::Auto,
    }
}

fn sync_wintab_context() {
    let api = current_api();
    let want_wintab = matches!(api, TabletApi::Auto | TabletApi::Wintab);
    let hwnd = HWND_RAW.load(Ordering::Relaxed);
    WINTAB.with(|slot| {
        let Ok(mut guard) = slot.try_borrow_mut() else { return };
        if !want_wintab {
            if let Some(mut st) = guard.take() {
                st.close();
            }
            return;
        }
        if guard.is_none() && hwnd != 0 {
            let opened = wintab::WintabState::open(hwnd);
            if opened.is_some() {
                WINTAB_DLL_FOUND.store(true, Ordering::Relaxed);
            }
            *guard = opened;
        }
    });
}

pub(super) fn install(options: &mut eframe::NativeOptions) {
    let previous = options.event_loop_builder.take();
    options.event_loop_builder = Some(Box::new(move |builder| {
        if let Some(hook) = previous {
            hook(builder);
        }
        builder.with_msg_hook(|msg| {
            // SAFETY: winit pasa un puntero válido al `MSG` que acaba de retirar de la cola.
            let msg = unsafe { &*(msg as *const MSG) };
            unsafe { on_message(msg) };
            crate::clipboard::on_key_message(msg); // Ctrl+V que winit descarta sin texto en el portapapeles
            false // winit sigue procesando el mensaje con normalidad
        });
    }));
}

pub(super) fn start(cc: &eframe::CreationContext) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(wh) = cc.window_handle() {
        if let RawWindowHandle::Win32(h) = wh.as_raw() {
            HWND_RAW.store(h.hwnd.get(), Ordering::Relaxed);
        }
    }
    WINTAB_DLL_FOUND.store(wintab::WintabState::dll_available(), Ordering::Relaxed);
    sync_wintab_context();
}

pub(super) fn apply_mode(api: TabletApi) {
    TABLET_API.store(api as u8, Ordering::Relaxed);
    sync_wintab_context();
}

pub(super) fn shutdown() {
    WINTAB.with(|slot| {
        if let Ok(mut guard) = slot.try_borrow_mut() {
            if let Some(mut st) = guard.take() {
                st.close();
            }
        }
    });
}

pub(super) fn diagnostics() -> TabletDiagnostics {
    let api = current_api();
    let wi_pkts = WININK_PACKETS.load(Ordering::Relaxed);
    let wt_pkts = WINTAB_PACKETS.load(Ordering::Relaxed);
    let wi_last = LAST_WININK_MS.load(Ordering::Relaxed);
    let wt_last = LAST_WINTAB_MS.load(Ordering::Relaxed);
    let mut diag = TabletDiagnostics {
        api,
        active_source: match api {
            TabletApi::Wintab if wt_pkts > 0 => PenSource::Wintab,
            TabletApi::WindowsInk if wi_pkts > 0 => PenSource::WindowsInk,
            _ if wt_pkts == 0 && wi_pkts == 0 => PenSource::None,
            _ if wt_last >= wi_last => PenSource::Wintab,
            _ => PenSource::WindowsInk,
        },
        wintab_dll_found: WINTAB_DLL_FOUND.load(Ordering::Relaxed),
        wintab_context_open: false,
        device_name: None,
        pressure_levels: 0,
        winink_packets: wi_pkts,
        wintab_packets: wt_pkts,
    };
    WINTAB.with(|slot| {
        if let Ok(guard) = slot.try_borrow() {
            if let Some(st) = guard.as_ref() {
                diag.wintab_context_open = true;
                if !st.device_name.is_empty() {
                    diag.device_name = Some(st.device_name.clone());
                }
                diag.pressure_levels = st.pressure_levels();
            }
        }
    });
    diag
}

/// La información del puntero es válida mientras este sea el último mensaje retirado por el hilo,
/// es decir, justo aquí, antes del despacho (y antes de `SkipPointerFrameMessages` de winit).
unsafe fn on_message(msg: &MSG) {
    match msg.message {
        WM_ACTIVATE => {
            let active = (msg.wParam & 0xFFFF) != 0;
            WINTAB.with(|slot| {
                if let Ok(guard) = slot.try_borrow() {
                    if let Some(st) = guard.as_ref() {
                        st.on_activate(active);
                    }
                }
            });
            return;
        }
        wintab::WT_PROXIMITY => {
            let entering = (msg.lParam & 0xFFFF) != 0;
            let mut emit_leave = false;
            WINTAB.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        st.in_proximity = entering;
                        emit_leave = !entering && current_api() != TabletApi::WindowsInk;
                    }
                }
            });
            if emit_leave {
                super::push(PenEntry {
                    pointer_id: WINTAB_POINTER_ID,
                    sample: PenSample {
                        in_contact: false,
                        pressure: 0.0,
                        ..Default::default()
                    },
                });
            }
            return;
        }
        wintab::WT_PACKET => {
            let api = current_api();
            if api == TabletApi::WindowsInk {
                return;
            }
            let now = now_ms();
            let wi_last = LAST_WININK_MS.load(Ordering::Relaxed);
            if api == TabletApi::Auto && wi_last > 0 && now.saturating_sub(wi_last) <= WININK_PRIORITY_MS {
                return;
            }
            let mut samples = Vec::new();
            WINTAB.with(|slot| {
                if let Ok(mut guard) = slot.try_borrow_mut() {
                    if let Some(st) = guard.as_mut() {
                        st.drain_packets(msg.lParam, msg.wParam as u32, &mut samples);
                    }
                }
            });
            if !samples.is_empty() {
                LAST_WINTAB_MS.store(now, Ordering::Relaxed);
                WINTAB_PACKETS.fetch_add(samples.len() as u64, Ordering::Relaxed);
                for sample in samples {
                    super::push(PenEntry { pointer_id: WINTAB_POINTER_ID, sample });
                }
            }
            return;
        }
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {}
        _ => return,
    }

    if current_api() == TabletApi::Wintab {
        return;
    }
    let id = (msg.wParam & 0xFFFF) as u32;
    let mut kind = 0;
    if GetPointerType(id, &mut kind) == 0 || kind != PT_PEN {
        return;
    }
    let mut history: [POINTER_PEN_INFO; HISTORY] = std::mem::zeroed();
    let mut count = HISTORY as u32;
    if GetPointerPenInfoHistory(id, &mut count, history.as_mut_ptr()) == 0 {
        if GetPointerPenInfo(id, history.as_mut_ptr()) == 0 {
            return;
        }
        count = 1;
    }
    let mut pushed = 0u64;
    // Llegan en orden cronológico inverso.
    for info in history[..(count as usize).min(HISTORY)].iter().rev() {
        // Incluimos INCONTACT para no descartar muestras de contacto en controladores peculiares.
        if info.pointerInfo.pointerFlags & (POINTER_FLAG_DOWN | POINTER_FLAG_UP | POINTER_FLAG_UPDATE | POINTER_FLAG_INCONTACT) != 0 {
            super::push(PenEntry { pointer_id: id as u64, sample: sample_of(info) });
            pushed += 1;
        }
    }
    if pushed > 0 {
        LAST_WININK_MS.store(now_ms(), Ordering::Relaxed);
        WININK_PACKETS.fetch_add(pushed, Ordering::Relaxed);
    }
}

fn sample_of(info: &POINTER_PEN_INFO) -> PenSample {
    let in_contact = info.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT != 0;
    let has = |bit: u32| info.penMask & bit != 0;
    PenSample {
        pressure: if has(PEN_MASK_PRESSURE) {
            info.pressure.min(1024) as f32 / 1024.0
        } else if in_contact {
            1.0 // sin sensor de presión
        } else {
            0.0
        },
        tilt_x_deg: if has(PEN_MASK_TILT_X) { info.tiltX as f32 } else { 0.0 },
        tilt_y_deg: if has(PEN_MASK_TILT_Y) { info.tiltY as f32 } else { 0.0 },
        rotation_deg: if has(PEN_MASK_ROTATION) { info.rotation as f32 } else { 0.0 },
        eraser: info.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED) != 0,
        barrel: info.penFlags & PEN_FLAG_BARREL != 0,
        in_contact,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_info_respects_mask_and_flags() {
        // SAFETY: estructura C de enteros y punteros; todo ceros es válido.
        let mut info: POINTER_PEN_INFO = unsafe { std::mem::zeroed() };
        info.pointerInfo.pointerFlags = POINTER_FLAG_INCONTACT;
        assert_eq!(sample_of(&info).pressure, 1.0); // sin sensor
        info.penMask = PEN_MASK_PRESSURE | PEN_MASK_TILT_X;
        info.tiltX = -30;
        info.tiltY = 20; // sin máscara: se ignora
        info.penFlags = PEN_FLAG_INVERTED;
        let s = sample_of(&info);
        assert_eq!((s.pressure, s.tilt_x_deg, s.tilt_y_deg), (0.0, -30.0, 0.0));
        assert!(s.eraser && s.in_contact && !s.barrel);
        info.pressure = 512;
        assert_eq!(sample_of(&info).pressure, 0.5);
    }
}
