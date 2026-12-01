//! Captura en Windows (Windows Ink): gancho de mensajes de winit + `GetPointerPenInfoHistory`.

use super::{PenEntry, PenSample};
use windows_sys::Win32::UI::Input::Pointer::{
    GetPointerPenInfo, GetPointerPenInfoHistory, GetPointerType, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT,
    POINTER_FLAG_UP, POINTER_FLAG_UPDATE, POINTER_PEN_INFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MSG, PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE, PEN_MASK_ROTATION, PEN_MASK_TILT_X,
    PEN_MASK_TILT_Y, PT_PEN, WM_POINTERDOWN, WM_POINTERUP, WM_POINTERUPDATE,
};
use winit::platform::windows::EventLoopBuilderExtWindows;

/// Entradas de historial leídas por mensaje (si hay más, quedan las más recientes).
const HISTORY: usize = 64;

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

/// La información del puntero es válida mientras este sea el último mensaje retirado por el hilo,
/// es decir, justo aquí, antes del despacho (y antes de `SkipPointerFrameMessages` de winit).
unsafe fn on_message(msg: &MSG) {
    if !matches!(msg.message, WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP) {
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
    // Llegan en orden cronológico inverso.
    for info in history[..(count as usize).min(HISTORY)].iter().rev() {
        // Mismo filtro que winit: así hay un evento `Touch` por muestra.
        if info.pointerInfo.pointerFlags & (POINTER_FLAG_DOWN | POINTER_FLAG_UP | POINTER_FLAG_UPDATE) != 0 {
            super::push(PenEntry { pointer_id: id as u64, sample: sample_of(info) });
        }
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
