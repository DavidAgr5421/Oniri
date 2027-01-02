//! Captura nativa en Linux/Wayland mediante `zwp_tablet_v2`.
//!
//! `winit 0.30` no implementa `zwp_tablet_v2`, y compositores como Hyprland solo entregan
//! contacto, presión, inclinación, giro y botones del lápiz por ese protocolo. Este módulo se
//! conecta al mismo `wl_display` de `winit` usando una `wl_event_queue` privada (hilo aparte,
//! seguro frente a `winit` gracias a `wl_display_prepare_read_queue`) e inyecta los eventos
//! directamente en `egui::RawInput` (puntero + `Touch`) y en `pen::QUEUE`.

use super::{PenEntry, PenSample};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::collections::{HashMap, HashSet, VecDeque};
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2,
    zwp_tablet_pad_dial_v2::ZwpTabletPadDialV2,
    zwp_tablet_pad_group_v2::{self, ZwpTabletPadGroupV2},
    zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2,
    zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2,
    zwp_tablet_pad_v2::{self, ZwpTabletPadV2},
    zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
    zwp_tablet_tool_v2::{self, ZwpTabletToolV2},
    zwp_tablet_v2::{self, ZwpTabletV2},
};

/// Límite de eventos en cola entre frames (evita crecimiento sin tope si la UI se detiene).
const MAX_PENDING_EVENTS: usize = 2048;

/// Bit alto para separar los `TouchId` del lápiz de los IDs táctiles/ratón (0..).
const PEN_ID_TAG: u64 = 1u64 << 32;

/// Códigos de botón de Linux (`linux/input-event-codes.h`).
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const BTN_STYLUS: u32 = 0x14b;
const BTN_STYLUS2: u32 = 0x14c;

/// Códigos de tecla evdev (`linux/input-event-codes.h`).
const KEY_V: u32 = 47;
const KEY_INSERT: u32 = 110;

/// Máscaras XKB estándar en `wl_keyboard::modifiers`.
const MOD_SHIFT: u32 = 1 << 0;
const MOD_CTRL: u32 = 1 << 2;
const MOD_ALT: u32 = 1 << 3;
const MOD_LOGO: u32 = 1 << 6;

fn is_wayland_paste_key(evdev_key: u32, ctrl: bool, shift: bool, alt: bool, logo: bool) -> bool {
    !alt && !logo && ((evdev_key == KEY_V && ctrl && !shift) || (evdev_key == KEY_INSERT && shift && !ctrl))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum EventKind {
    Hover,
    Down,
    Move,
    Up,
    Button { button: u32, pressed: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WaylandPenEvent {
    pointer_id: u64,
    pos: [f64; 2],
    sample: PenSample,
    kind: EventKind,
}

#[derive(Debug)]
struct ToolState {
    pointer_id: u64,
    is_eraser: bool,
    has_pressure: bool,
    in_proximity: bool,
    in_contact: bool,
    pos: [f64; 2],
    pressure: f32,
    tilt_x_deg: f32,
    tilt_y_deg: f32,
    rotation_deg: f32,
    held_buttons: HashSet<u32>,

    pending_prox_in: bool,
    pending_prox_out: bool,
    pending_down: bool,
    pending_up: bool,
    pending_motion: bool,
    pending_axis: bool,
    pending_buttons: Vec<(u32, bool)>,
}

impl ToolState {
    fn new(protocol_id: u32) -> Self {
        Self {
            pointer_id: (protocol_id as u64) | PEN_ID_TAG,
            is_eraser: false,
            has_pressure: false,
            in_proximity: false,
            in_contact: false,
            pos: [0.0, 0.0],
            pressure: 0.0,
            tilt_x_deg: 0.0,
            tilt_y_deg: 0.0,
            rotation_deg: 0.0,
            held_buttons: HashSet::new(),
            pending_prox_in: false,
            pending_prox_out: false,
            pending_down: false,
            pending_up: false,
            pending_motion: false,
            pending_axis: false,
            pending_buttons: Vec::new(),
        }
    }

    fn sample(&self, in_contact: bool, pressure: f32) -> PenSample {
        PenSample {
            pressure,
            tilt_x_deg: self.tilt_x_deg,
            tilt_y_deg: self.tilt_y_deg,
            rotation_deg: self.rotation_deg,
            eraser: self.is_eraser,
            barrel: !self.held_buttons.is_empty(),
            in_contact,
            client_pos_px: None,
            time_us: super::now_us(),
        }
    }

    fn contact_pressure(&self) -> f32 {
        if self.has_pressure { self.pressure } else { 1.0 }
    }

    fn on_proximity_in(&mut self, on_main_surface: bool) {
        if on_main_surface {
            self.in_proximity = true;
            self.pending_prox_in = true;
        } else {
            self.on_proximity_out();
        }
    }

    fn on_proximity_out(&mut self) {
        self.in_proximity = false;
        self.pending_prox_out = true;
        if self.in_contact {
            self.in_contact = false;
            self.pending_up = true;
        }
        self.held_buttons.clear();
    }

    fn on_down(&mut self) {
        self.in_contact = true;
        self.pending_down = true;
    }

    fn on_up(&mut self) {
        self.in_contact = false;
        self.pending_up = true;
    }

    fn on_motion(&mut self, x: f64, y: f64) {
        self.pos = [x, y];
        self.pending_motion = true;
    }

    fn on_pressure(&mut self, raw: u32) {
        self.has_pressure = true;
        self.pressure = (raw as f32 / 65535.0).clamp(0.0, 1.0);
        self.pending_axis = true;
    }

    fn on_tilt(&mut self, tx: f64, ty: f64) {
        self.tilt_x_deg = tx as f32;
        self.tilt_y_deg = ty as f32;
        self.pending_axis = true;
    }

    fn on_rotation(&mut self, degrees: f64) {
        self.rotation_deg = degrees as f32;
        self.pending_axis = true;
    }

    fn on_button(&mut self, button: u32, pressed: bool) {
        if pressed {
            self.held_buttons.insert(button);
        } else {
            self.held_buttons.remove(&button);
        }
        self.pending_buttons.push((button, pressed));
    }

    fn commit_frame(&mut self, out: &mut Vec<WaylandPenEvent>) {
        let contact_p = self.contact_pressure();
        let active = self.in_proximity || self.pending_up;
        let contact_sample = self.sample(true, contact_p);
        let up_sample = self.sample(false, 0.0);
        let hover_sample = self.sample(false, self.pressure);

        if active {
            if self.pending_down && self.pending_up {
                // Toque rápido (down + up en el mismo frame).
                out.push(WaylandPenEvent {
                    pointer_id: self.pointer_id,
                    pos: self.pos,
                    sample: contact_sample,
                    kind: EventKind::Down,
                });
                for (button, pressed) in self.pending_buttons.drain(..) {
                    out.push(WaylandPenEvent {
                        pointer_id: self.pointer_id,
                        pos: self.pos,
                        sample: contact_sample,
                        kind: EventKind::Button { button, pressed },
                    });
                }
                out.push(WaylandPenEvent {
                    pointer_id: self.pointer_id,
                    pos: self.pos,
                    sample: up_sample,
                    kind: EventKind::Up,
                });
            } else if self.pending_down {
                out.push(WaylandPenEvent {
                    pointer_id: self.pointer_id,
                    pos: self.pos,
                    sample: contact_sample,
                    kind: EventKind::Down,
                });
                for (button, pressed) in self.pending_buttons.drain(..) {
                    out.push(WaylandPenEvent {
                        pointer_id: self.pointer_id,
                        pos: self.pos,
                        sample: contact_sample,
                        kind: EventKind::Button { button, pressed },
                    });
                }
            } else if self.pending_up {
                for (button, pressed) in self.pending_buttons.drain(..) {
                    out.push(WaylandPenEvent {
                        pointer_id: self.pointer_id,
                        pos: self.pos,
                        sample: up_sample,
                        kind: EventKind::Button { button, pressed },
                    });
                }
                out.push(WaylandPenEvent {
                    pointer_id: self.pointer_id,
                    pos: self.pos,
                    sample: up_sample,
                    kind: EventKind::Up,
                });
            } else if self.in_contact && (self.pending_motion || self.pending_axis) {
                out.push(WaylandPenEvent {
                    pointer_id: self.pointer_id,
                    pos: self.pos,
                    sample: contact_sample,
                    kind: EventKind::Move,
                });
                for (button, pressed) in self.pending_buttons.drain(..) {
                    out.push(WaylandPenEvent {
                        pointer_id: self.pointer_id,
                        pos: self.pos,
                        sample: contact_sample,
                        kind: EventKind::Button { button, pressed },
                    });
                }
            } else if self.in_proximity && (self.pending_prox_in || self.pending_motion || self.pending_axis) {
                out.push(WaylandPenEvent {
                    pointer_id: self.pointer_id,
                    pos: self.pos,
                    sample: hover_sample,
                    kind: EventKind::Hover,
                });
                for (button, pressed) in self.pending_buttons.drain(..) {
                    out.push(WaylandPenEvent {
                        pointer_id: self.pointer_id,
                        pos: self.pos,
                        sample: hover_sample,
                        kind: EventKind::Button { button, pressed },
                    });
                }
            } else if !self.pending_buttons.is_empty() {
                let sample = if self.in_contact { contact_sample } else { hover_sample };
                for (button, pressed) in self.pending_buttons.drain(..) {
                    out.push(WaylandPenEvent {
                        pointer_id: self.pointer_id,
                        pos: self.pos,
                        sample,
                        kind: EventKind::Button { button, pressed },
                    });
                }
            }
        } else {
            self.pending_buttons.clear();
        }

        if self.pending_up || self.pending_prox_out {
            self.pressure = 0.0;
        }
        self.pending_prox_in = false;
        self.pending_prox_out = false;
        self.pending_down = false;
        self.pending_up = false;
        self.pending_motion = false;
        self.pending_axis = false;
    }
}

struct TabletState {
    main_surface_id: u32,
    egui_ctx: egui::Context,
    events: Arc<Mutex<VecDeque<WaylandPenEvent>>>,
    seat: Option<WlSeat>,
    keyboard: Option<WlKeyboard>,
    keyboard_focused: bool,
    kb_shift: bool,
    kb_ctrl: bool,
    kb_alt: bool,
    kb_logo: bool,
    manager: Option<ZwpTabletManagerV2>,
    tablet_seat: Option<ZwpTabletSeatV2>,
    tools: HashMap<u32, ToolState>,
    scratch: Vec<WaylandPenEvent>,
}

impl Dispatch<WlRegistry, ()> for TabletState {
    fn event(state: &mut Self, registry: &WlRegistry, event: wayland_client::protocol::wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wayland_client::protocol::wl_registry::Event::Global { name, interface, version } = event {
            if interface == WlSeat::interface().name && state.seat.is_none() {
                state.seat = Some(registry.bind::<WlSeat, _, _>(name, version.min(1), qh, ()));
            } else if interface == ZwpTabletManagerV2::interface().name && state.manager.is_none() {
                state.manager = Some(registry.bind::<ZwpTabletManagerV2, _, _>(name, version.min(2), qh, ()));
            }
        }
    }
}

impl Dispatch<ZwpTabletSeatV2, ()> for TabletState {
    fn event(state: &mut Self, _: &ZwpTabletSeatV2, event: zwp_tablet_seat_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let zwp_tablet_seat_v2::Event::ToolAdded { id } = event {
            let pid = id.id().protocol_id();
            state.tools.insert(pid, ToolState::new(pid));
        }
    }

    event_created_child!(TabletState, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);
}

impl Dispatch<ZwpTabletV2, ()> for TabletState {
    fn event(_: &mut Self, tablet: &ZwpTabletV2, event: zwp_tablet_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if matches!(event, zwp_tablet_v2::Event::Removed) {
            tablet.destroy();
        }
    }
}

impl Dispatch<ZwpTabletPadV2, ()> for TabletState {
    fn event(_: &mut Self, pad: &ZwpTabletPadV2, event: zwp_tablet_pad_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if matches!(event, zwp_tablet_pad_v2::Event::Removed) {
            pad.destroy();
        }
    }

    event_created_child!(TabletState, ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for TabletState {
    fn event(_: &mut Self, _: &ZwpTabletPadGroupV2, _: zwp_tablet_pad_group_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}

    event_created_child!(TabletState, ZwpTabletPadGroupV2, [
        zwp_tablet_pad_group_v2::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
        zwp_tablet_pad_group_v2::EVT_DIAL_OPCODE => (ZwpTabletPadDialV2, ()),
    ]);
}

impl Dispatch<WlSeat, ()> for TabletState {
    fn event(state: &mut Self, seat: &WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<WlKeyboard, ()> for TabletState {
    fn event(state: &mut Self, _: &WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                state.keyboard_focused = surface.id().protocol_id() == state.main_surface_id;
            }
            wl_keyboard::Event::Leave { .. } => {
                state.keyboard_focused = false;
                state.kb_shift = false;
                state.kb_ctrl = false;
                state.kb_alt = false;
                state.kb_logo = false;
            }
            wl_keyboard::Event::Modifiers { mods_depressed, .. } => {
                state.kb_shift = mods_depressed & MOD_SHIFT != 0;
                state.kb_ctrl = mods_depressed & MOD_CTRL != 0;
                state.kb_alt = mods_depressed & MOD_ALT != 0;
                state.kb_logo = mods_depressed & MOD_LOGO != 0;
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(wl_keyboard::KeyState::Pressed), .. } => {
                // egui-winit descarta Ctrl+V cuando el portapapeles no tiene texto; registramos
                // la petición igual que el gancho de mensajes de Windows.
                if state.keyboard_focused && is_wayland_paste_key(key, state.kb_ctrl, state.kb_shift, state.kb_alt, state.kb_logo) {
                    crate::clipboard::request_paste();
                    state.egui_ctx.request_repaint();
                }
            }
            _ => {}
        }
    }
}

delegate_noop!(TabletState: ignore ZwpTabletManagerV2);
delegate_noop!(TabletState: ignore ZwpTabletPadRingV2);
delegate_noop!(TabletState: ignore ZwpTabletPadStripV2);
delegate_noop!(TabletState: ignore ZwpTabletPadDialV2);

impl Dispatch<ZwpTabletToolV2, ()> for TabletState {
    fn event(state: &mut Self, tool: &ZwpTabletToolV2, event: zwp_tablet_tool_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let pid = tool.id().protocol_id();
        if matches!(event, zwp_tablet_tool_v2::Event::Removed) {
            state.tools.remove(&pid);
            tool.destroy();
            return;
        }
        let Some(t) = state.tools.get_mut(&pid) else { return };
        match event {
            zwp_tablet_tool_v2::Event::Type { tool_type } => {
                t.is_eraser = matches!(tool_type, WEnum::Value(zwp_tablet_tool_v2::Type::Eraser));
            }
            zwp_tablet_tool_v2::Event::Capability { capability } => {
                if matches!(capability, WEnum::Value(zwp_tablet_tool_v2::Capability::Pressure)) {
                    t.has_pressure = true;
                }
            }
            zwp_tablet_tool_v2::Event::ProximityIn { surface, .. } => {
                t.on_proximity_in(surface.id().protocol_id() == state.main_surface_id);
            }
            zwp_tablet_tool_v2::Event::ProximityOut => {
                t.on_proximity_out();
            }
            zwp_tablet_tool_v2::Event::Down { .. } => {
                t.on_down();
            }
            zwp_tablet_tool_v2::Event::Up => {
                t.on_up();
            }
            zwp_tablet_tool_v2::Event::Motion { x, y } => {
                t.on_motion(x, y);
            }
            zwp_tablet_tool_v2::Event::Pressure { pressure } => {
                t.on_pressure(pressure);
            }
            zwp_tablet_tool_v2::Event::Tilt { tilt_x, tilt_y } => {
                t.on_tilt(tilt_x, tilt_y);
            }
            zwp_tablet_tool_v2::Event::Rotation { degrees } => {
                t.on_rotation(degrees);
            }
            zwp_tablet_tool_v2::Event::Button { button, state: btn_state, .. } => {
                if let WEnum::Value(s) = btn_state {
                    t.on_button(button, s == zwp_tablet_tool_v2::ButtonState::Pressed);
                }
            }
            zwp_tablet_tool_v2::Event::Frame { .. } => {
                state.scratch.clear();
                t.commit_frame(&mut state.scratch);
                if !state.scratch.is_empty() {
                    if let Ok(mut q) = state.events.lock() {
                        for ev in state.scratch.drain(..) {
                            if q.len() >= MAX_PENDING_EVENTS {
                                q.pop_front();
                            }
                            q.push_back(ev);
                        }
                    }
                    state.egui_ctx.request_repaint();
                }
            }
            _ => {}
        }
    }
}

struct ShutdownHandle {
    write_fd: libc::c_int,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    events: Arc<Mutex<VecDeque<WaylandPenEvent>>>,
    shutdown: ShutdownHandle,
}

static WAYLAND_STATE: Mutex<Option<Shared>> = Mutex::new(None);

pub(super) fn start(cc: &eframe::CreationContext) {
    let (Ok(dh), Ok(wh)) = (cc.display_handle(), cc.window_handle()) else { return };
    let (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(w)) = (dh.as_raw(), wh.as_raw()) else {
        return;
    };

    // Guard against double-start.
    if WAYLAND_STATE.lock().is_ok_and(|g| g.is_some()) {
        return;
    }

    // SAFETY: `eframe` mantiene vivos `wl_display` y `wl_surface` mientras la ventana exista, y
    // `shutdown()` une el hilo antes de que `winit` cierre la conexión en `on_exit`.
    let backend = unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) };
    let Ok(surface_id) = (unsafe { ObjectId::from_ptr(WlSurface::interface(), w.surface.as_ptr().cast()) }) else {
        return;
    };
    let main_surface_id = surface_id.protocol_id();
    let conn = Connection::from_backend(backend);

    let mut queue = conn.new_event_queue::<TabletState>();
    let qh = queue.handle();
    let events = Arc::new(Mutex::new(VecDeque::with_capacity(256)));
    let mut state = TabletState {
        main_surface_id,
        egui_ctx: cc.egui_ctx.clone(),
        events: events.clone(),
        seat: None,
        keyboard: None,
        keyboard_focused: false,
        kb_shift: false,
        kb_ctrl: false,
        kb_alt: false,
        kb_logo: false,
        manager: None,
        tablet_seat: None,
        tools: HashMap::new(),
        scratch: Vec::new(),
    };

    let _registry = conn.display().get_registry(&qh, ());
    if queue.roundtrip(&mut state).is_err() {
        return;
    }
    if state.seat.is_none() {
        return;
    }
    if let (Some(manager), Some(seat)) = (state.manager.clone(), state.seat.clone()) {
        state.tablet_seat = Some(manager.get_tablet_seat(&seat, &qh, ()));
    }
    if queue.roundtrip(&mut state).is_err() {
        return;
    }
    if state.tablet_seat.is_none() && state.keyboard.is_none() {
        return;
    }

    let mut fds = [0 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return;
    }
    let [read_fd, write_fd] = fds;
    for fd in [read_fd, write_fd] {
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }

    let thread = std::thread::Builder::new().name("oniri-wayland-tablet".into()).spawn(move || {
        loop {
            if queue.dispatch_pending(&mut state).is_err() {
                break;
            }
            if queue.flush().is_err() {
                break;
            }
            let Some(guard) = queue.prepare_read() else {
                continue;
            };
            let mut pfds = [
                libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: read_fd, events: libc::POLLIN, revents: 0 },
            ];
            let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
            if rc < 0 {
                // `EINTR` u otro error transitorio: suelta el guard (cancela la lectura) y reintenta.
                let err = std::io::Error::last_os_error();
                drop(guard);
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if pfds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
                drop(guard);
                break;
            }
            if pfds[0].revents & libc::POLLIN != 0 {
                match guard.read_without_dispatch() {
                    Ok(()) => {}
                    Err(wayland_client::backend::WaylandError::Io(ref e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => break,
                }
            } else if pfds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                drop(guard);
                break;
            }
            // Si no hubo `POLLIN`, `guard` se suelta y llama a `wl_display_cancel_read`.
        }
        unsafe {
            libc::close(read_fd);
        }
    });

    let Ok(thread) = thread else {
        unsafe {
            libc::close(read_fd);
            libc::close(write_fd);
        }
        return;
    };

    if let Ok(mut g) = WAYLAND_STATE.lock() {
        *g = Some(Shared { events, shutdown: ShutdownHandle { write_fd, thread: Some(thread) } });
    }
}

pub(super) fn shutdown() {
    let handle = WAYLAND_STATE.lock().ok().and_then(|mut g| g.take()).map(|s| s.shutdown);
    if let Some(mut s) = handle {
        let byte = [1u8; 1];
        unsafe {
            libc::write(s.write_fd, byte.as_ptr().cast(), 1);
            libc::close(s.write_fd);
        }
        if let Some(t) = s.thread.take() {
            let _ = t.join();
        }
    }
}

pub(super) fn inject_raw_input(ctx: &egui::Context, raw_input: &mut egui::RawInput) {
    let drained: Vec<WaylandPenEvent> = {
        let Ok(guard) = WAYLAND_STATE.lock() else { return };
        let Some(shared) = guard.as_ref() else { return };
        let Ok(mut q) = shared.events.lock() else { return };
        if q.is_empty() {
            return;
        }
        q.drain(..).collect()
    };

    let zoom = ctx.zoom_factor().max(0.01);
    let (pen_entries, egui_events) = translate_events(&drained, zoom, raw_input.modifiers);
    for entry in pen_entries {
        super::push(entry);
    }
    raw_input.events.extend(egui_events);
}

fn map_stylus_button(button: u32) -> Option<egui::PointerButton> {
    match button {
        BTN_STYLUS | BTN_RIGHT => Some(egui::PointerButton::Secondary),
        BTN_STYLUS2 | BTN_MIDDLE => Some(egui::PointerButton::Middle),
        _ => None,
    }
}

/// Convierte eventos de Wayland en `(pen_entries, egui_events)`.
///
/// Cuando el frame contiene eventos de contacto (`Down` / `Move` / `Up`), solo se emiten
/// `PenEntry` para esos eventos de contacto, manteniendo una correspondencia 1:1 con los
/// `egui::Event::Touch` que consume `pen::sample_for`.
fn translate_events(events: &[WaylandPenEvent], zoom: f32, modifiers: egui::Modifiers) -> (Vec<PenEntry>, Vec<egui::Event>) {
    let mut pen_entries = Vec::new();
    let mut egui_events = Vec::new();
    let to_pos = |p: [f64; 2]| egui::pos2(p[0] as f32 / zoom, p[1] as f32 / zoom);

    let has_contact = events.iter().any(|e| matches!(e.kind, EventKind::Down | EventKind::Move | EventKind::Up));
    let mut last_hover: Option<&WaylandPenEvent> = None;

    for ev in events {
        let pos = to_pos(ev.pos);
        match ev.kind {
            EventKind::Down => {
                pen_entries.push(PenEntry { pointer_id: ev.pointer_id, sample: ev.sample });
                egui_events.push(egui::Event::PointerMoved(pos));
                egui_events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                });
                egui_events.push(egui::Event::Touch {
                    device_id: egui::TouchDeviceId(ev.pointer_id),
                    id: egui::TouchId(ev.pointer_id),
                    phase: egui::TouchPhase::Start,
                    pos,
                    force: Some(ev.sample.pressure),
                });
            }
            EventKind::Move => {
                pen_entries.push(PenEntry { pointer_id: ev.pointer_id, sample: ev.sample });
                egui_events.push(egui::Event::PointerMoved(pos));
                egui_events.push(egui::Event::Touch {
                    device_id: egui::TouchDeviceId(ev.pointer_id),
                    id: egui::TouchId(ev.pointer_id),
                    phase: egui::TouchPhase::Move,
                    pos,
                    force: Some(ev.sample.pressure),
                });
            }
            EventKind::Up => {
                pen_entries.push(PenEntry { pointer_id: ev.pointer_id, sample: ev.sample });
                egui_events.push(egui::Event::PointerMoved(pos));
                egui_events.push(egui::Event::Touch {
                    device_id: egui::TouchDeviceId(ev.pointer_id),
                    id: egui::TouchId(ev.pointer_id),
                    phase: egui::TouchPhase::End,
                    pos,
                    force: Some(0.0),
                });
                egui_events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                });
            }
            EventKind::Hover => {
                last_hover = Some(ev);
            }
            EventKind::Button { button, pressed } => {
                if let Some(btn) = map_stylus_button(button) {
                    egui_events.push(egui::Event::PointerMoved(pos));
                    egui_events.push(egui::Event::PointerButton { pos, button: btn, pressed, modifiers });
                }
            }
        }
    }

    if !has_contact {
        if let Some(h) = last_hover {
            pen_entries.push(PenEntry { pointer_id: h.pointer_id, sample: h.sample });
            egui_events.push(egui::Event::PointerMoved(to_pos(h.pos)));
        }
    }

    (pen_entries, egui_events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_state_normalizes_axes_and_handles_fast_tap_and_proximity_out() {
        let mut t = ToolState::new(7);
        t.on_proximity_in(true);
        t.on_motion(100.0, 200.0);
        t.on_pressure(32768);
        t.on_tilt(-15.5, 22.25);
        t.on_rotation(90.0);
        t.on_button(BTN_STYLUS, true);
        t.is_eraser = true;

        let mut out = Vec::new();
        t.commit_frame(&mut out);
        assert_eq!(out.len(), 2); // Hover + Button
        assert_eq!(out[0].kind, EventKind::Hover);
        assert!((out[0].sample.pressure - 0.5).abs() < 1e-3);
        assert_eq!((out[0].sample.tilt_x_deg, out[0].sample.tilt_y_deg, out[0].sample.rotation_deg), (-15.5, 22.25, 90.0));
        assert!(out[0].sample.eraser && out[0].sample.barrel && !out[0].sample.in_contact);
        assert_eq!(out[1].kind, EventKind::Button { button: BTN_STYLUS, pressed: true });

        // Fast tap: Down + Up in the same frame.
        out.clear();
        t.on_down();
        t.on_pressure(65535);
        t.on_up();
        t.commit_frame(&mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].kind, EventKind::Down);
        assert_eq!(out[0].sample.pressure, 1.0);
        assert!(out[0].sample.in_contact);
        assert_eq!(out[1].kind, EventKind::Up);
        assert_eq!(out[1].sample.pressure, 0.0);
        assert!(!out[1].sample.in_contact);

        // Proximity out while in contact emits Up so strokes never stick.
        out.clear();
        t.on_down();
        t.commit_frame(&mut out);
        assert_eq!(out[0].kind, EventKind::Down);
        out.clear();
        t.on_proximity_out();
        t.commit_frame(&mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].kind, EventKind::Up);
    }

    #[test]
    fn tool_without_pressure_capability_uses_full_pressure_in_contact() {
        let mut t = ToolState::new(3);
        t.on_proximity_in(true);
        t.on_down();
        let mut out = Vec::new();
        t.commit_frame(&mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].sample.pressure, 1.0);
    }

    #[test]
    fn translate_events_keeps_contact_entries_one_to_one_and_scales_zoom() {
        let id = 42u64 | PEN_ID_TAG;
        let sample = |pressure, in_contact| PenSample { pressure, in_contact, ..Default::default() };
        let events = vec![
            WaylandPenEvent { pointer_id: id, pos: [20.0, 40.0], sample: sample(0.0, false), kind: EventKind::Hover },
            WaylandPenEvent { pointer_id: id, pos: [20.0, 40.0], sample: sample(0.25, true), kind: EventKind::Down },
            WaylandPenEvent { pointer_id: id, pos: [30.0, 50.0], sample: sample(0.75, true), kind: EventKind::Move },
            WaylandPenEvent { pointer_id: id, pos: [40.0, 60.0], sample: sample(0.0, false), kind: EventKind::Up },
            WaylandPenEvent { pointer_id: id, pos: [40.0, 60.0], sample: sample(0.0, false), kind: EventKind::Button { button: BTN_STYLUS2, pressed: true } },
        ];
        let (pens, evs) = translate_events(&events, 2.0, egui::Modifiers::SHIFT);
        // Hover before Down must NOT pollute pen_entries.
        assert_eq!(pens.len(), 3);
        assert_eq!(pens[0].sample.pressure, 0.25);
        assert_eq!(pens[1].sample.pressure, 0.75);
        assert_eq!(pens[2].sample.pressure, 0.0);

        let touches: Vec<_> = evs.iter().filter_map(|e| match e {
            egui::Event::Touch { phase, pos, .. } => Some((*phase, *pos)),
            _ => None,
        }).collect();
        assert_eq!(touches.len(), 3);
        assert_eq!(touches[0], (egui::TouchPhase::Start, egui::pos2(10.0, 20.0)));
        assert_eq!(touches[1], (egui::TouchPhase::Move, egui::pos2(15.0, 25.0)));
        assert_eq!(touches[2], (egui::TouchPhase::End, egui::pos2(20.0, 30.0)));

        let mid_btn = evs.iter().any(|e| matches!(e, egui::Event::PointerButton { button: egui::PointerButton::Middle, pressed: true, modifiers, .. } if modifiers.shift));
        assert!(mid_btn);
    }

    #[test]
    fn translate_events_hover_only_emits_single_pen_entry_and_no_touch() {
        let id = 9u64 | PEN_ID_TAG;
        let events = vec![
            WaylandPenEvent { pointer_id: id, pos: [1.0, 2.0], sample: PenSample { tilt_x_deg: 5.0, ..Default::default() }, kind: EventKind::Hover },
            WaylandPenEvent { pointer_id: id, pos: [10.0, 20.0], sample: PenSample { tilt_x_deg: 15.0, ..Default::default() }, kind: EventKind::Hover },
        ];
        let (pens, evs) = translate_events(&events, 1.0, egui::Modifiers::NONE);
        assert_eq!(pens.len(), 1);
        assert_eq!(pens[0].sample.tilt_x_deg, 15.0);
        assert!(evs.iter().all(|e| !matches!(e, egui::Event::Touch { .. })));
        assert!(evs.iter().any(|e| matches!(e, egui::Event::PointerMoved(p) if *p == egui::pos2(10.0, 20.0))));
    }

    #[test]
    fn wayland_paste_key_chords() {
        assert!(is_wayland_paste_key(KEY_V, true, false, false, false));
        assert!(is_wayland_paste_key(KEY_INSERT, false, true, false, false));
        assert!(!is_wayland_paste_key(KEY_V, false, false, false, false));
        assert!(!is_wayland_paste_key(KEY_V, true, true, false, false));
        assert!(!is_wayland_paste_key(KEY_V, true, false, true, false));
        assert!(!is_wayland_paste_key(KEY_V, true, false, false, true));
        assert!(!is_wayland_paste_key(KEY_INSERT, true, true, false, false));
    }
}
