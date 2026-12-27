//! Barra de título integrada (estilo Clip Studio / Adobe): la ventana se crea sin la
//! barra del sistema y la barra de menús de Oniri ocupa su lugar. El espacio libre de la
//! barra de menús arrastra la ventana (doble clic = maximizar) y a la derecha van los
//! botones minimizar / maximizar / cerrar. Los bordes permiten redimensionar.
use super::prelude::*;
use egui::{vec2, Color32, CursorIcon, Pos2, Rect, ResizeDirection, Sense, Stroke, ViewportCommand};

/// Ancho de cada botón de ventana (como en Windows 11).
const BTN_W: f32 = 46.0;
/// Grosor de la zona sensible de redimensionado en los bordes.
const EDGE: f32 = 5.0;

#[derive(Default)]
pub(crate) struct TitlebarUi {
    /// Estado de decoraciones ya enviado a la ventana (`None` = aún no sincronizado).
    applied: Option<bool>,
}

#[derive(Clone, Copy, PartialEq)]
enum WinBtn {
    Minimize,
    Maximize,
    Close,
}

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false))
}

impl OniriApp {
    /// ¿Se usa la barra de título integrada?
    pub(crate) fn custom_title_bar(&self) -> bool {
        self.appearance.layout.custom_title_bar && self.bench.is_none()
    }

    /// Sincroniza las decoraciones del sistema con la opción y gestiona el
    /// redimensionado por los bordes. Se llama al principio de cada fotograma.
    pub(crate) fn window_frame(&mut self, ctx: &egui::Context) {
        let custom = self.custom_title_bar();
        if self.ui.titlebar.applied != Some(custom) {
            if self.ui.titlebar.applied.is_some() || custom {
                ctx.send_viewport_cmd(ViewportCommand::Decorations(!custom));
            }
            self.ui.titlebar.applied = Some(custom);
        }
        if !custom || maximized(ctx) {
            return;
        }
        let screen = ctx.screen_rect();
        let Some(p) = ctx.input(|i| i.pointer.latest_pos()) else { return };
        let (l, r) = (p.x - screen.left() <= EDGE, screen.right() - p.x <= EDGE);
        let (t, b) = (p.y - screen.top() <= EDGE, screen.bottom() - p.y <= EDGE);
        let dir = match (l, r, t, b) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (_, true, true, _) => ResizeDirection::NorthEast,
            (true, _, _, true) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, ..) => ResizeDirection::West,
            (_, true, ..) => ResizeDirection::East,
            (_, _, true, _) => ResizeDirection::North,
            (.., true) => ResizeDirection::South,
            _ => return,
        };
        ctx.set_cursor_icon(match dir {
            ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
            ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
            ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
            _ => CursorIcon::ResizeNeSw,
        });
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }

    /// Borde fino alrededor de la ventana sin decoraciones (no maximizada).
    pub(crate) fn window_outline(&self, ctx: &egui::Context) {
        if !self.custom_title_bar() || maximized(ctx) {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("window_outline")));
        painter.rect_stroke(ctx.screen_rect().shrink(0.5), 0.0, Stroke::new(1.0_f32, pal::BORDER()), egui::StrokeKind::Inside);
    }

    /// Resto de la barra de menús: zona de arrastre con el título del documento y
    /// botones de ventana. Se llama dentro de `menu::bar`, después de los menús.
    pub(crate) fn title_bar_tail(&mut self, ui: &mut egui::Ui) {
        if !self.custom_title_bar() {
            return;
        }
        let ctx = ui.ctx().clone();
        let h = ui.available_height().max(ui.min_rect().height());
        let drag_w = (ui.available_width() - BTN_W * 3.0).max(0.0);
        let (drag_rect, resp) = ui.allocate_exact_size(vec2(drag_w, h), Sense::click_and_drag());

        let doc = self
            .ui
            .io
            .current_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .or_else(|| self.ui.session.doc_name.clone())
            .unwrap_or_else(|| "Sin título".into());
        let dirty = if self.has_unsaved_changes() { "• " } else { "" };
        let title = format!("{dirty}{doc}  ·  {}×{}", self.doc.width, self.doc.height);
        let font = egui::TextStyle::Small.resolve(ui.style());
        let galley = ui.painter().layout_no_wrap(title, font, pal::TEXT_DIM());
        // Centrado en la ventana si cabe; si no, al final de la zona libre.
        let mut x = ctx.screen_rect().center().x - galley.size().x * 0.5;
        if x < drag_rect.left() + 12.0 || x + galley.size().x > drag_rect.right() - 12.0 {
            x = drag_rect.right() - galley.size().x - 12.0;
        }
        if x > drag_rect.left() + 8.0 {
            ui.painter().with_clip_rect(drag_rect).galley(
                Pos2::new(x, drag_rect.center().y - galley.size().y * 0.5),
                galley,
                pal::TEXT_DIM(),
            );
        }

        if resp.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized(&ctx)));
        } else if resp.drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        for b in [WinBtn::Minimize, WinBtn::Maximize, WinBtn::Close] {
            let (rect, r) = ui.allocate_exact_size(vec2(BTN_W, h), Sense::click());
            let tip = match b {
                WinBtn::Minimize => "Minimizar",
                WinBtn::Maximize if maximized(&ctx) => "Restaurar",
                WinBtn::Maximize => "Maximizar",
                WinBtn::Close => "Cerrar",
            };
            paint_win_button(ui.painter(), rect, b, r.hovered(), r.is_pointer_button_down_on(), maximized(&ctx));
            if r.on_hover_text(tip).clicked() {
                match b {
                    WinBtn::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                    WinBtn::Maximize => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized(&ctx))),
                    WinBtn::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
                }
            }
        }
    }
}

fn paint_win_button(p: &egui::Painter, rect: Rect, b: WinBtn, hovered: bool, pressed: bool, is_max: bool) {
    let close = b == WinBtn::Close;
    let bg = match (close, hovered, pressed) {
        (true, true, true) => Color32::from_rgb(0x94, 0x1E, 0x14),
        (true, true, false) => Color32::from_rgb(0xC4, 0x2B, 0x1C),
        (false, true, true) => pal::BG_WIDGET(),
        (false, true, false) => pal::BG_HOVER(),
        _ => Color32::TRANSPARENT,
    };
    if bg != Color32::TRANSPARENT {
        p.rect_filled(rect, 0.0, bg);
    }
    let fg = if close && hovered { Color32::WHITE } else if hovered { pal::TEXT() } else { pal::TEXT_DIM() };
    let st = Stroke::new(1.0_f32, fg);
    let c = rect.center();
    let s = 5.0; // medio lado del glifo (10 px, como Windows)
    match b {
        WinBtn::Minimize => {
            p.line_segment([Pos2::new(c.x - s, c.y), Pos2::new(c.x + s, c.y)], st);
        }
        WinBtn::Maximize if is_max => {
            let front = Rect::from_center_size(c + vec2(-1.0, 1.0), vec2(8.0, 8.0));
            p.rect_stroke(front, 1.0, st, egui::StrokeKind::Inside);
            // Ventana trasera: sólo los tramos que asoman arriba y a la derecha.
            let (x0, y0, x1, y1) = (front.left() + 2.0, front.top() - 2.0, front.right() + 2.0, front.bottom() - 2.0);
            p.line(vec![Pos2::new(x0, front.top()), Pos2::new(x0, y0), Pos2::new(x1, y0), Pos2::new(x1, y1), Pos2::new(front.right(), y1)], st);
        }
        WinBtn::Maximize => {
            p.rect_stroke(Rect::from_center_size(c, vec2(2.0 * s, 2.0 * s)), 1.0, st, egui::StrokeKind::Inside);
        }
        WinBtn::Close => {
            p.line_segment([c + vec2(-s, -s), c + vec2(s, s)], st);
            p.line_segment([c + vec2(-s, s), c + vec2(s, -s)], st);
        }
    };
}
