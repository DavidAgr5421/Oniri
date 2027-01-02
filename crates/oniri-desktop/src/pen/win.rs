//! Captura en Windows: soporte dual Windows Ink (`WM_POINTER*` + `GetPointerPenInfoHistory`) y
//! Wintab 1.1+ (`wintab32.dll` dinámico) para tabletas como Gaomon PD1560.

use super::wintab;

use super::{PenEntry, PenSample, PenSource, TabletApi, TabletDiagnostics, WINTAB_POINTER_ID};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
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
/// Subclase de ventana: desactiva gestos de sistema (mantener pulsado, flicks) para eliminar retraso.
const GWLP_WNDPROC: i32 = -4;
const WM_TABLET_QUERYSYSTEMGESTURESTATUS: u32 = 0x02CC;
const TABLET_DISABLE_PRESSANDHOLD: isize = 0x0000_0001;
const TABLET_DISABLE_PENTAPFEEDBACK: isize = 0x0000_0008;
const TABLET_DISABLE_PENBARRELFEEDBACK: isize = 0x0000_0010;
const TABLET_DISABLE_FLICKS: isize = 0x0001_0000;
const TABLET_DISABLE_SMOOTHSCROLLING: isize = 0x0008_0000;
const TABLET_GESTURE_MASK: isize = TABLET_DISABLE_PRESSANDHOLD
    | TABLET_DISABLE_PENTAPFEEDBACK
    | TABLET_DISABLE_PENBARRELFEEDBACK
    | TABLET_DISABLE_FLICKS
    | TABLET_DISABLE_SMOOTHSCROLLING;

type FnWndProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;
type FnTimePeriod = unsafe extern "system" fn(u32) -> u32;

#[link(name = "user32")]
extern "system" {
    fn GetPointerDeviceRects(device: isize, pointer_device_rect: *mut RECT, display_rect: *mut RECT) -> i32;
    fn SetWindowLongPtrW(hwnd: isize, index: i32, new_long: isize) -> isize;
    fn CallWindowProcW(prev: FnWndProc, hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
}

#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceFrequency(freq: *mut i64) -> i32;
}

static HWND_RAW: AtomicIsize = AtomicIsize::new(0);
static PREV_WNDPROC: AtomicIsize = AtomicIsize::new(0);
static TABLET_API: AtomicU8 = AtomicU8::new(TabletApi::Auto as u8);
static LAST_WININK_MS: AtomicU64 = AtomicU64::new(0);
static LAST_WINTAB_MS: AtomicU64 = AtomicU64::new(0);
static WININK_PACKETS: AtomicU64 = AtomicU64::new(0);
static WINTAB_PACKETS: AtomicU64 = AtomicU64::new(0);
static WINTAB_DLL_FOUND: AtomicBool = AtomicBool::new(false);
static TIMER_ACTIVE: AtomicBool = AtomicBool::new(false);

thread_local! {
    static WINTAB: RefCell<Option<wintab::WintabState>> = const { RefCell::new(None) };
    static WT_SCRATCH: RefCell<Vec<PenSample>> = RefCell::new(Vec::with_capacity(64));
}

struct WinmmTimer {
    begin: FnTimePeriod,
    end: FnTimePeriod,
}

fn winmm_timer() -> Option<&'static WinmmTimer> {
    static CACHE: OnceLock<Option<WinmmTimer>> = OnceLock::new();
    CACHE
        .get_or_init(|| unsafe {
            let name: Vec<u16> = "winmm.dll\0".encode_utf16().collect();
            let module = LoadLibraryW(name.as_ptr());
            if module == 0 {
                return None;
            }
            let b = GetProcAddress(module, b"timeBeginPeriod\0".as_ptr())?;
            let e = GetProcAddress(module, b"timeEndPeriod\0".as_ptr())?;
            Some(WinmmTimer {
                begin: std::mem::transmute::<_, FnTimePeriod>(b),
                end: std::mem::transmute::<_, FnTimePeriod>(e),
            })
        })
        .as_ref()
}

pub(super) fn set_high_res_timer(active: bool) {
    let was = TIMER_ACTIVE.swap(active, Ordering::Relaxed);
    if was == active {
        return;
    }
    if let Some(t) = winmm_timer() {
        // SAFETY: `timeBeginPeriod(1)` / `timeEndPeriod(1)` are paired via `TIMER_ACTIVE`.
        unsafe {
            if active {
                (t.begin)(1);
            } else {
                (t.end)(1);
            }
        }
    }
}

unsafe extern "system" fn tablet_wndproc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize {
    if msg == WM_TABLET_QUERYSYSTEMGESTURESTATUS {
        return TABLET_GESTURE_MASK;
    }
    let prev = PREV_WNDPROC.load(Ordering::Relaxed);
    if prev != 0 {
        let f: FnWndProc = std::mem::transmute(prev);
        CallWindowProcW(f, hwnd, msg, wparam, lparam)
    } else {
        0
    }
}

fn install_wndproc(hwnd: isize) {
    if hwnd == 0 || PREV_WNDPROC.load(Ordering::Relaxed) != 0 {
        return;
    }
    // SAFETY: subclass installed once on the UI thread owning `hwnd`, restored on `shutdown`.
    unsafe {
        let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, tablet_wndproc as *const () as isize);
        if prev != 0 {
            PREV_WNDPROC.store(prev, Ordering::Relaxed);
        }
    }
}

fn restore_wndproc() {
    let hwnd = HWND_RAW.load(Ordering::Relaxed);
    let prev = PREV_WNDPROC.swap(0, Ordering::Relaxed);
    if hwnd != 0 && prev != 0 {
        // SAFETY: restores the original WNDPROC saved during `install_wndproc`.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, prev);
        }
    }
}

fn qpc_freq() -> u64 {
    static FREQ: OnceLock<u64> = OnceLock::new();
    *FREQ.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: stack pointer for Win32 QPF.
        unsafe {
            if QueryPerformanceFrequency(&mut f) != 0 && f > 0 {
                f as u64
            } else {
                0
            }
        }
    })
}

fn qpc_to_us(count: u64, fallback_us: u64) -> u64 {
    let f = qpc_freq();
    if count == 0 || f == 0 {
        return fallback_us;
    }
    ((count as u128 * 1_000_000u128) / f as u128) as u64
}

fn now_ms() -> u64 {
    super::now_us() / 1000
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
            let hwnd = h.hwnd.get();
            HWND_RAW.store(hwnd, Ordering::Relaxed);
            install_wndproc(hwnd);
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
    set_high_res_timer(false);
    restore_wndproc();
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
                        time_us: super::now_us(),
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
            let mut pushed = 0u64;
            WT_SCRATCH.with(|scratch| {
                let Ok(mut samples) = scratch.try_borrow_mut() else { return };
                samples.clear();
                WINTAB.with(|slot| {
                    if let Ok(mut guard) = slot.try_borrow_mut() {
                        if let Some(st) = guard.as_mut() {
                            st.drain_packets(msg.lParam, msg.wParam as u32, &mut samples);
                        }
                    }
                });
                pushed = samples.len() as u64;
                for &sample in samples.iter() {
                    super::push(PenEntry { pointer_id: WINTAB_POINTER_ID, sample });
                }
                samples.clear();
            });
            if pushed > 0 {
                LAST_WINTAB_MS.store(now, Ordering::Relaxed);
                WINTAB_PACKETS.fetch_add(pushed, Ordering::Relaxed);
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
    let origin = wintab::client_origin_screen(HWND_RAW.load(Ordering::Relaxed));
    let fallback_us = super::now_us();
    let mut ptr_rect: RECT = std::mem::zeroed();
    let mut disp_rect: RECT = std::mem::zeroed();
    let src_dev = history[0].pointerInfo.sourceDevice;
    let has_himetric = src_dev != 0 && GetPointerDeviceRects(src_dev, &mut ptr_rect, &mut disp_rect) != 0;
    // Llegan en orden cronológico inverso.
    for info in history[..(count as usize).min(HISTORY)].iter().rev() {
        // Incluimos INCONTACT para no descartar muestras de contacto en controladores peculiares.
        if info.pointerInfo.pointerFlags & (POINTER_FLAG_DOWN | POINTER_FLAG_UP | POINTER_FLAG_UPDATE | POINTER_FLAG_INCONTACT) != 0 {
            let mut s = sample_of(info);
            s.client_pos_px = origin.map(|o| {
                let (sx, sy) = if has_himetric {
                    let pw = (ptr_rect.right - ptr_rect.left) as f64;
                    let ph = (ptr_rect.bottom - ptr_rect.top) as f64;
                    let dw = (disp_rect.right - disp_rect.left) as f64;
                    let dh = (disp_rect.bottom - disp_rect.top) as f64;
                    if pw > 0.0 && ph > 0.0 && dw > 0.0 && dh > 0.0 {
                        let hm = info.pointerInfo.ptHimetricLocationRaw;
                        let x = disp_rect.left as f64 + (hm.x as f64 - ptr_rect.left as f64) * dw / pw;
                        let y = disp_rect.top as f64 + (hm.y as f64 - ptr_rect.top as f64) * dh / ph;
                        (x as f32, y as f32)
                    } else {
                        (info.pointerInfo.ptPixelLocationRaw.x as f32, info.pointerInfo.ptPixelLocationRaw.y as f32)
                    }
                } else {
                    (info.pointerInfo.ptPixelLocationRaw.x as f32, info.pointerInfo.ptPixelLocationRaw.y as f32)
                };
                [sx - o[0], sy - o[1]]
            });
            s.time_us = qpc_to_us(info.pointerInfo.PerformanceCount, fallback_us);
            super::push(PenEntry { pointer_id: id as u64, sample: s });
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
        client_pos_px: None,
        time_us: 0,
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
