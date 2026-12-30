//! Windows: número de secuencia del portapapeles y registro de Ctrl+V / Mayús+Insert.

use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, WM_KEYDOWN, WM_SYSKEYDOWN};

/// Número de secuencia del portapapeles: cambia con cada escritura de cualquier aplicación.
pub(super) fn sequence() -> u32 {
    // SAFETY: la función no recibe punteros ni argumentos.
    unsafe { GetClipboardSequenceNumber() }
}

/// Llamado desde el gancho de mensajes de winit para cada mensaje retirado de la cola.
pub fn on_key_message(msg: &MSG) {
    if msg.message != WM_KEYDOWN && msg.message != WM_SYSKEYDOWN {
        return;
    }
    if msg.lParam & (1 << 30) != 0 {
        return; // repetición automática de la tecla
    }
    // SAFETY: GetKeyState solo consulta el estado de las teclas.
    let down = |vk: u16| unsafe { GetKeyState(vk as i32) < 0 };
    let (ctrl, shift, alt) = (down(VK_CONTROL), down(VK_SHIFT), down(VK_MENU));
    if let Some(req) = super::frame_clip_chord(msg.wParam as u32, ctrl, shift, alt) {
        super::request_frame_clip(req);
    } else if super::is_paste_chord(msg.wParam as u32, ctrl, shift, alt) {
        super::request_paste();
    }
}
