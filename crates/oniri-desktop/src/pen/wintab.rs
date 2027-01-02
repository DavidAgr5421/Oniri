//! Dynamic Wintab 1.1+ backend (`wintab32.dll`) for Windows tablets (e.g. Gaomon PD1560)
//! when Windows Ink is disabled or not emitting `WM_POINTER*` pen messages.
//!
//! Loaded dynamically at runtime so systems without a Wintab driver still run cleanly.

use super::PenSample;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

pub(super) const WT_PACKET: u32 = 0x7FF0;
pub(super) const WT_PROXIMITY: u32 = 0x7FF5;

const WTI_DEFSYSCTX: u32 = 4;
const WTI_DEVICES: u32 = 100;

const DVC_NAME: u32 = 1;
const DVC_NPRESSURE: u32 = 15;
const DVC_ORIENTATION: u32 = 17;

const CXO_SYSTEM: u32 = 0x0001;
const CXO_MESSAGES: u32 = 0x0004;

const TPS_INVERT: u32 = 0x0010;

const PK_STATUS: u32 = 0x0002;
const PK_TIME: u32 = 0x0004;
const PK_CHANGED: u32 = 0x0008;
const PK_CURSOR: u32 = 0x0020;
const PK_BUTTONS: u32 = 0x0040;
const PK_X: u32 = 0x0080;
const PK_Y: u32 = 0x0100;
const PK_NORMAL_PRESSURE: u32 = 0x0400;
const PK_ORIENTATION: u32 = 0x1000;

/// Packet fields requested from Wintab. Omitting `PK_CONTEXT` keeps every field 4-byte aligned
/// (44 bytes total on both x86 and x64 with zero handle padding ambiguity).
const PKT_DATA: u32 = PK_STATUS
    | PK_TIME
    | PK_CHANGED
    | PK_CURSOR
    | PK_BUTTONS
    | PK_X
    | PK_Y
    | PK_NORMAL_PRESSURE
    | PK_ORIENTATION;

const SM_XVIRTUALSCREEN: i32 = 76;
const SM_YVIRTUALSCREEN: i32 = 77;
const SM_CXVIRTUALSCREEN: i32 = 78;
const SM_CYVIRTUALSCREEN: i32 = 79;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinPoint {
    x: i32,
    y: i32,
}

#[link(name = "user32")]
extern "system" {
    fn ClientToScreen(hwnd: isize, lp_point: *mut WinPoint) -> i32;
    fn GetSystemMetrics(n_index: i32) -> i32;
}

pub(super) fn client_origin_screen(hwnd: isize) -> Option<[f32; 2]> {
    if hwnd == 0 {
        return None;
    }
    let mut pt = WinPoint { x: 0, y: 0 };
    // SAFETY: `pt` is a valid stack POINT passed to Win32 `ClientToScreen`.
    unsafe {
        if ClientToScreen(hwnd, &mut pt) != 0 {
            Some([pt.x as f32, pt.y as f32])
        } else {
            None
        }
    }
}

const MAX_BATCH: usize = 64;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Axis {
    ax_min: i32,
    ax_max: i32,
    ax_units: u32,
    ax_resolution: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Orientation {
    or_azimuth: i32,
    or_altitude: i32,
    or_twist: i32,
}

/// Exact Wintab `LOGCONTEXTW` ABI layout (212 bytes on x86 and x64).
#[repr(C)]
#[derive(Clone, Copy)]
struct LogContextW {
    lc_name: [u16; 40],
    lc_options: u32,
    lc_status: u32,
    lc_locks: u32,
    lc_msg_base: u32,
    lc_device: u32,
    lc_pkt_rate: u32,
    lc_pkt_data: u32,
    lc_pkt_mode: u32,
    lc_move_mask: u32,
    lc_btn_dn_mask: u32,
    lc_btn_up_mask: u32,
    lc_in_org_x: i32,
    lc_in_org_y: i32,
    lc_in_org_z: i32,
    lc_in_ext_x: i32,
    lc_in_ext_y: i32,
    lc_in_ext_z: i32,
    lc_out_org_x: i32,
    lc_out_org_y: i32,
    lc_out_org_z: i32,
    lc_out_ext_x: i32,
    lc_out_ext_y: i32,
    lc_out_ext_z: i32,
    lc_sens_x: u32,
    lc_sens_y: u32,
    lc_sens_z: u32,
    lc_sys_mode: i32,
    lc_sys_org_x: i32,
    lc_sys_org_y: i32,
    lc_sys_ext_x: i32,
    lc_sys_ext_y: i32,
    lc_sys_sens_x: u32,
    lc_sys_sens_y: u32,
}

/// Exact Wintab packet matching `PKT_DATA` ascending bit order (44 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Packet {
    pk_status: u32,
    pk_time: u32,
    pk_changed: u32,
    pk_cursor: u32,
    pk_buttons: u32,
    pk_x: i32,
    pk_y: i32,
    pk_normal_pressure: u32,
    pk_orientation: Orientation,
}

type FnWTInfoW = unsafe extern "system" fn(w_category: u32, n_index: u32, lp_output: *mut c_void) -> u32;
type FnWTOpenW = unsafe extern "system" fn(hwnd: isize, lp_log_ctx: *mut LogContextW, f_enable: i32) -> isize;
type FnWTClose = unsafe extern "system" fn(hctx: isize) -> i32;
type FnWTPacket = unsafe extern "system" fn(hctx: isize, w_serial: u32, lp_pkt: *mut c_void) -> i32;
type FnWTPacketsGet = unsafe extern "system" fn(hctx: isize, c_max_pkts: i32, lp_pkts: *mut c_void) -> i32;
type FnWTOverlap = unsafe extern "system" fn(hctx: isize, f_to_top: i32) -> i32;

struct WintabLib {
    wt_info: FnWTInfoW,
    wt_open: FnWTOpenW,
    wt_close: FnWTClose,
    wt_packet: FnWTPacket,
    wt_packets_get: FnWTPacketsGet,
    wt_overlap: Option<FnWTOverlap>,
}

impl WintabLib {
    unsafe fn load() -> Option<Self> {
        let name: Vec<u16> = "wintab32.dll\0".encode_utf16().collect();
        let module = LoadLibraryW(name.as_ptr());
        if module == 0 {
            return None;
        }
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let p = GetProcAddress(module, concat!($name, "\0").as_ptr());
                p.map(|f| std::mem::transmute::<_, $ty>(f))
            }};
        }
        Some(Self {
            wt_info: sym!("WTInfoW", FnWTInfoW)?,
            wt_open: sym!("WTOpenW", FnWTOpenW)?,
            wt_close: sym!("WTClose", FnWTClose)?,
            wt_packet: sym!("WTPacket", FnWTPacket)?,
            wt_packets_get: sym!("WTPacketsGet", FnWTPacketsGet)?,
            wt_overlap: sym!("WTOverlap", FnWTOverlap),
        })
    }
}

pub(super) struct WintabState {
    lib: WintabLib,
    hctx: isize,
    hwnd: isize,
    pub device_name: String,
    pub pressure_min: i32,
    pub pressure_max: i32,
    orient_az_max: i32,
    orient_alt_max: i32,
    out_org: [i32; 2],
    out_ext: [i32; 2],
    sys_org: [i32; 2],
    sys_ext: [i32; 2],
    last_pkt_time_ms: Option<u32>,
    last_time_us: u64,
    pub in_proximity: bool,
    pub packets_received: u64,
}

impl WintabState {
    pub(super) fn dll_available() -> bool {
        unsafe { WintabLib::load().is_some() }
    }

    pub(super) fn open(hwnd: isize) -> Option<Self> {
        if hwnd == 0 {
            return None;
        }
        // SAFETY: dynamic WinTab loader validates non-null module and required entry points.
        unsafe {
            let lib = WintabLib::load()?;
            let mut lc: LogContextW = zeroed();
            if (lib.wt_info)(WTI_DEFSYSCTX, 0, &mut lc as *mut LogContextW as *mut c_void) == 0 {
                return None;
            }
            let title: Vec<u16> = "Oniri\0".encode_utf16().collect();
            for (dst, src) in lc.lc_name.iter_mut().zip(title.iter()) {
                *dst = *src;
            }
            lc.lc_options |= CXO_MESSAGES | CXO_SYSTEM;
            lc.lc_msg_base = WT_PACKET;
            lc.lc_pkt_data = PKT_DATA;
            lc.lc_pkt_mode = 0;
            lc.lc_move_mask = PKT_DATA;
            lc.lc_btn_dn_mask = u32::MAX;
            lc.lc_btn_up_mask = u32::MAX;

            // Preserve full hardware resolution in output axes and map onto virtual desktop.
            let sys_org = if lc.lc_sys_ext_x > 0 && lc.lc_sys_ext_y > 0 {
                [lc.lc_sys_org_x, lc.lc_sys_org_y]
            } else {
                [GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN)]
            };
            let sys_ext = if lc.lc_sys_ext_x > 0 && lc.lc_sys_ext_y > 0 {
                [lc.lc_sys_ext_x, lc.lc_sys_ext_y]
            } else {
                [GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1), GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1)]
            };
            let out_org = [0, 0];
            let out_ext = [
                lc.lc_in_ext_x.abs().max(sys_ext[0]),
                lc.lc_in_ext_y.abs().max(sys_ext[1]),
            ];
            lc.lc_out_org_x = out_org[0];
            lc.lc_out_org_y = out_org[1];
            lc.lc_out_ext_x = out_ext[0];
            lc.lc_out_ext_y = out_ext[1];

            // Query device name (UTF-16).
            let mut name_buf = [0u16; 128];
            let name_bytes = (lib.wt_info)(WTI_DEVICES, DVC_NAME, name_buf.as_mut_ptr() as *mut c_void) as usize;
            let device_name = if name_bytes >= 2 {
                let len = (name_bytes / 2).min(name_buf.len());
                let end = name_buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
                String::from_utf16_lossy(&name_buf[..end]).trim().to_string()
            } else {
                String::new()
            };

            // Query hardware pressure axis (Gaomon PD1560 typically reports 0..=8191).
            let mut np: Axis = Axis::default();
            let (pressure_min, pressure_max) =
                if (lib.wt_info)(WTI_DEVICES, DVC_NPRESSURE, &mut np as *mut Axis as *mut c_void) != 0 && np.ax_max > np.ax_min {
                    (np.ax_min, np.ax_max)
                } else {
                    (0, 8191)
                };

            // Query orientation axes (azimuth, altitude, twist).
            let mut orient: [Axis; 3] = [Axis::default(); 3];
            let (orient_az_max, orient_alt_max) =
                if (lib.wt_info)(WTI_DEVICES, DVC_ORIENTATION, orient.as_mut_ptr() as *mut c_void) != 0 {
                    (orient[0].ax_max.max(0), orient[1].ax_max.max(0))
                } else {
                    (0, 0)
                };

            let hctx = (lib.wt_open)(hwnd, &mut lc, 1);
            if hctx == 0 {
                return None;
            }
            Some(Self {
                lib,
                hctx,
                hwnd,
                device_name,
                pressure_min,
                pressure_max,
                orient_az_max,
                orient_alt_max,
                out_org,
                out_ext,
                sys_org,
                sys_ext,
                last_pkt_time_ms: None,
                last_time_us: 0,
                in_proximity: false,
                packets_received: 0,
            })
        }
    }

    pub(super) fn pressure_levels(&self) -> u32 {
        let span = self.pressure_max.saturating_sub(self.pressure_min);
        if span >= 0 {
            (span as u32).saturating_add(1)
        } else {
            0
        }
    }

    pub(super) fn on_activate(&self, active: bool) {
        if self.hctx != 0 {
            if let Some(f) = self.lib.wt_overlap {
                // SAFETY: `self.hctx` is a live Wintab context handle owned by `Self`.
                unsafe {
                    f(self.hctx, if active { 1 } else { 0 });
                }
            }
        }
    }

    pub(super) fn drain_packets(&mut self, hctx_msg: isize, serial: u32, out: &mut Vec<PenSample>) {
        if self.hctx == 0 {
            return;
        }
        // SAFETY: `buf` holds `MAX_BATCH` initialized `Packet` structs matching `PKT_DATA`.
        let origin = client_origin_screen(self.hwnd);
        let now = super::now_us();
        unsafe {
            let mut buf = [Packet::default(); MAX_BATCH];
            let got = (self.lib.wt_packets_get)(self.hctx, MAX_BATCH as i32, buf.as_mut_ptr() as *mut c_void);
            if got > 0 {
                let n = (got as usize).min(MAX_BATCH);
                for pkt in &buf[..n] {
                    out.push(self.packet_to_sample(pkt, origin, now));
                }
                self.packets_received = self.packets_received.saturating_add(n as u64);
                return;
            }
            let target_ctx = if hctx_msg != 0 { hctx_msg } else { self.hctx };
            let mut single = Packet::default();
            if (self.lib.wt_packet)(target_ctx, serial, &mut single as *mut Packet as *mut c_void) != 0 {
                out.push(self.packet_to_sample(&single, origin, now));
                self.packets_received = self.packets_received.saturating_add(1);
            }
        }
    }

    fn packet_time_us(&mut self, pk_time_ms: u32, fallback_now_us: u64) -> u64 {
        let t = match self.last_pkt_time_ms {
            Some(prev_ms) if self.last_time_us > 0 => {
                let dms = pk_time_ms.wrapping_sub(prev_ms);
                if dms <= 500 {
                    self.last_time_us.saturating_add(dms as u64 * 1000).max(fallback_now_us.saturating_sub(250_000))
                } else {
                    fallback_now_us
                }
            }
            _ => fallback_now_us,
        };
        self.last_pkt_time_ms = Some(pk_time_ms);
        self.last_time_us = t;
        t
    }

    fn packet_to_sample(&mut self, pkt: &Packet, origin: Option<[f32; 2]>, fallback_now_us: u64) -> PenSample {
        let pressure = normalize_wintab_pressure(pkt.pk_normal_pressure, self.pressure_min, self.pressure_max);
        let in_contact = (pkt.pk_buttons & 0x01) != 0 || pressure > 0.0;
        let (tilt_x_deg, tilt_y_deg) = if self.orient_az_max > 0 && self.orient_alt_max > 0 {
            wintab_orientation_to_tilt_deg(
                pkt.pk_orientation.or_azimuth,
                pkt.pk_orientation.or_altitude,
                self.orient_az_max,
                self.orient_alt_max,
            )
        } else {
            (0.0, 0.0)
        };
        let client_pos_px = origin.and_then(|o| {
            wintab_xy_to_screen(pkt.pk_x, pkt.pk_y, self.out_org, self.out_ext, self.sys_org, self.sys_ext)
                .map(|s| [s[0] - o[0], s[1] - o[1]])
        });
        let time_us = self.packet_time_us(pkt.pk_time, fallback_now_us);
        PenSample {
            pressure,
            tilt_x_deg,
            tilt_y_deg,
            rotation_deg: 0.0,
            eraser: (pkt.pk_status & TPS_INVERT) != 0,
            barrel: (pkt.pk_buttons & 0x06) != 0,
            in_contact,
            client_pos_px,
            time_us,
        }
    }

    pub(super) fn close(&mut self) {
        if self.hctx != 0 {
            // SAFETY: closes the owned Wintab context handle once and clears it.
            unsafe {
                (self.lib.wt_close)(self.hctx);
            }
            self.hctx = 0;
        }
    }
}

impl Drop for WintabState {
    fn drop(&mut self) {
        self.close();
    }
}

/// Maps Wintab `(pk_x, pk_y)` (Y-up in output axis space) into sub-pixel virtual screen coords (Y-down).
pub(crate) fn wintab_xy_to_screen(
    pk_x: i32,
    pk_y: i32,
    out_org: [i32; 2],
    out_ext: [i32; 2],
    sys_org: [i32; 2],
    sys_ext: [i32; 2],
) -> Option<[f32; 2]> {
    if out_ext[0] <= 0 || out_ext[1] <= 0 || sys_ext[0] <= 0 || sys_ext[1] <= 0 {
        return None;
    }
    let nx = (pk_x - out_org[0]) as f64 / out_ext[0] as f64;
    let ny = (pk_y - out_org[1]) as f64 / out_ext[1] as f64;
    let sx = sys_org[0] as f64 + nx * sys_ext[0] as f64;
    let sy = sys_org[1] as f64 + (1.0 - ny) * sys_ext[1] as f64;
    if sx.is_finite() && sy.is_finite() {
        Some([sx as f32, sy as f32])
    } else {
        None
    }
}

/// Maps raw Wintab integer pressure into `[0.0, 1.0]`.
pub(crate) fn normalize_wintab_pressure(raw: u32, min: i32, max: i32) -> f32 {
    if max <= min {
        return 0.0;
    }
    let lo = min as f32;
    let hi = max as f32;
    let v = raw as i32 as f32;
    ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// Converts Wintab `(azimuth, altitude)` orientation values to screen-space `(tilt_x, tilt_y)` degrees.
pub(crate) fn wintab_orientation_to_tilt_deg(az: i32, alt: i32, az_max: i32, alt_max: i32) -> (f32, f32) {
    if az_max <= 0 || alt_max <= 0 {
        return (0.0, 0.0);
    }
    // Wintab altitude is 0 when flat on the tablet and `alt_max` when upright (90 deg).
    let alt_frac = (alt.abs() as f32 / alt_max as f32).clamp(0.0, 1.0);
    let lean_deg = (1.0 - alt_frac) * 90.0;
    if lean_deg < 0.5 {
        return (0.0, 0.0);
    }
    // Wintab azimuth runs clockwise from north (0 = up, 90° = right, 180° = down, 270° = left).
    let az_rad = (az as f32 / az_max as f32) * std::f32::consts::TAU;
    let tan_lean = lean_deg.min(85.0).to_radians().tan();
    let tilt_x = (az_rad.sin() * tan_lean).atan().to_degrees();
    let tilt_y = (-az_rad.cos() * tan_lean).atan().to_degrees();
    (tilt_x, tilt_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_wintab_pressure_8192_levels() {
        assert_eq!(normalize_wintab_pressure(0, 0, 8191), 0.0);
        assert_eq!(normalize_wintab_pressure(8191, 0, 8191), 1.0);
        assert_eq!(normalize_wintab_pressure(10000, 0, 8191), 1.0);
        assert!((normalize_wintab_pressure(4096, 0, 8191) - 0.5).abs() < 1e-3);
        assert_eq!(normalize_wintab_pressure(500, 100, 100), 0.0);
    }

    #[test]
    fn wintab_orientation_converts_azimuth_and_altitude_to_tilt_deg() {
        // Upright pen => zero tilt.
        assert_eq!(wintab_orientation_to_tilt_deg(0, 900, 3600, 900), (0.0, 0.0));
        // 45° east (azimuth 900/3600 = 90°).
        let (tx, ty) = wintab_orientation_to_tilt_deg(900, 450, 3600, 900);
        assert!((tx - 45.0).abs() < 0.2 && ty.abs() < 0.2, "{tx}, {ty}");
        // 45° south (azimuth 1800/3600 = 180°).
        let (tx, ty) = wintab_orientation_to_tilt_deg(1800, 450, 3600, 900);
        assert!(tx.abs() < 0.2 && (ty - 45.0).abs() < 0.2, "{tx}, {ty}");
        // 45° west (azimuth 2700/3600 = 270°).
        let (tx, ty) = wintab_orientation_to_tilt_deg(2700, 450, 3600, 900);
        assert!((tx + 45.0).abs() < 0.2 && ty.abs() < 0.2, "{tx}, {ty}");
        // 45° north (azimuth 0).
        let (tx, ty) = wintab_orientation_to_tilt_deg(0, 450, 3600, 900);
        assert!(tx.abs() < 0.2 && (ty + 45.0).abs() < 0.2, "{tx}, {ty}");
    }

    #[test]
    fn logcontextw_and_packet_sizes_match_win_abi() {
        assert_eq!(size_of::<LogContextW>(), 212);
        assert_eq!(size_of::<Axis>(), 16);
        assert_eq!(size_of::<Orientation>(), 12);
        assert_eq!(size_of::<Packet>(), 44);
    }

    #[test]
    fn wintab_xy_maps_with_y_inversion_and_subpixel_precision() {
        let out_org = [0, 0];
        let out_ext = [19200, 10800];
        let sys_org = [0, 0];
        let sys_ext = [1920, 1080];
        // Bottom-left in Wintab (0, 0) => (0, 1080) in Y-down screen coords.
        let bl = wintab_xy_to_screen(0, 0, out_org, out_ext, sys_org, sys_ext).unwrap();
        assert!((bl[0] - 0.0).abs() < 1e-3 && (bl[1] - 1080.0).abs() < 1e-3);
        // Sub-pixel position: 100.5, 540.25.
        let mid = wintab_xy_to_screen(1005, 5397, out_org, out_ext, sys_org, sys_ext).unwrap();
        assert!((mid[0] - 100.5).abs() < 0.01 && (mid[1] - 540.3).abs() < 0.01, "{mid:?}");
        // Negative multi-monitor virtual desktop origin.
        let mm = wintab_xy_to_screen(9600, 10800, out_org, out_ext, [-1920, 0], [3840, 1080]).unwrap();
        assert!((mm[0] - 0.0).abs() < 1e-3 && (mm[1] - 0.0).abs() < 1e-3, "{mm:?}");
        // Degenerate extents rejected.
        assert!(wintab_xy_to_screen(0, 0, out_org, [0, 100], sys_org, sys_ext).is_none());
    }
}
