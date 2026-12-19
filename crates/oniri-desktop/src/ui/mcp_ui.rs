//! Panel flotante de control del puente AI / MCP (`Ventana › Puente IA (MCP)…`).

use super::prelude::*;
use crate::mcp::commands::{execute_command, CommandResponse};
use crate::mcp::McpBridge;

#[derive(Default)]
pub(crate) struct McpUi {
    pub open: bool,
    pub bridge: McpBridge,
}

impl OniriApp {
    /// Drena órdenes MCP recibidas desde el hilo de la tubería local.
    pub(crate) fn poll_mcp(&mut self, ctx: &egui::Context) {
        if !self.ui.mcp.bridge.enabled {
            return;
        }
        let pending = self.ui.mcp.bridge.drain_pending();
        if pending.is_empty() {
            return;
        }
        for item in pending {
            if self.ui.mcp.bridge.paused {
                let _ = item.reply.send(CommandResponse::err("el puente MCP está en pausa"));
                continue;
            }
            let allow = self.ui.mcp.bridge.allow_edit_existing;
            let op_label = format!("{:?}", item.cmd);
            let short = op_label.split(['(', '{', ' ']).next().unwrap_or("op").to_string();
            let resp = execute_command(&mut self.doc, self.fps, allow, &mut self.ui.mcp.bridge.ai_layer_ids, item.cmd);
            self.ui.mcp.bridge.push_log(if resp.ok {
                format!("OK · {short}")
            } else {
                format!("ERR · {short}: {}", resp.error.as_deref().unwrap_or(""))
            });
            let _ = item.reply.send(resp);
        }
        ctx.request_repaint();
    }

    pub(crate) fn mcp_window(&mut self, ctx: &egui::Context) {
        if !self.ui.mcp.open {
            return;
        }
        let mut open = self.ui.mcp.open;
        egui::Window::new("Puente IA (MCP)")
            .open(&mut open)
            .resizable(true)
            .default_width(380.0)
            .show(ctx, |ui| {
                let active = self.ui.mcp.bridge.enabled;
                ui.horizontal(|ui| {
                    let badge = if active {
                        if self.ui.mcp.bridge.paused { ("EN PAUSA", pal::HIGHLIGHT()) } else { ("ACTIVO", egui::Color32::from_rgb(110, 210, 140)) }
                    } else {
                        ("APAGADO", pal::TEXT_DIM())
                    };
                    ui.label(egui::RichText::new(badge.0).strong().color(badge.1));
                    if active {
                        if ui.button(if self.ui.mcp.bridge.paused { "Reanudar" } else { "Pausar" }).clicked() {
                            self.ui.mcp.bridge.paused = !self.ui.mcp.bridge.paused;
                        }
                        if ui.button("Detener").clicked() {
                            self.ui.mcp.bridge.stop_bridge();
                        }
                    } else if ui.button("Iniciar puente MCP").clicked() {
                        if let Err(e) = self.ui.mcp.bridge.start_bridge() {
                            self.ui.mcp.bridge.push_log(format!("Error: {e}"));
                        }
                    }
                });

                ui.add_space(4.0);
                ui.checkbox(&mut self.ui.mcp.bridge.allow_edit_existing, "Permitir editar capas existentes")
                    .on_hover_text("Desactivado por seguridad: la IA crea sus propias capas sin tocar tu arte.");
                ui.label(
                    egui::RichText::new("Aviso: si conectas un modelo remoto, las imágenes enviadas por `oniri_render` salen del equipo.")
                        .size(10.5)
                        .color(pal::TEXT_DIM()),
                );

                ui.separator();
                let exe = std::env::current_exe()
                    .map(|p| p.to_string_lossy().replace('\\', "\\\\"))
                    .unwrap_or_else(|_| "oniri-desktop.exe".into());
                let mut cfg = format!(
                    "{{\n  \"mcpServers\": {{\n    \"oniri\": {{\n      \"command\": \"{exe}\",\n      \"args\": [\"--mcp\"]\n    }}\n  }}\n}}"
                );
                ui.label(egui::RichText::new("Configuración para Claude Desktop / cliente MCP:").size(11.0).color(pal::TEXT_DIM()));
                ui.add(egui::TextEdit::multiline(&mut cfg).font(egui::TextStyle::Monospace).desired_rows(8).desired_width(f32::INFINITY));
                if ui.small_button("Copiar JSON").clicked() {
                    ui.ctx().copy_text(cfg);
                }

                ui.separator();
                ui.label(egui::RichText::new("Registro de órdenes").size(11.0).color(pal::TEXT_DIM()));
                egui::ScrollArea::vertical().id_salt("mcp_log").max_height(140.0).show(ui, |ui| {
                    if self.ui.mcp.bridge.log.is_empty() {
                        ui.label(egui::RichText::new("Sin actividad todavía.").size(10.5).color(pal::TEXT_DIM()));
                    } else {
                        for line in self.ui.mcp.bridge.log.iter().rev() {
                            ui.label(egui::RichText::new(line).monospace().size(10.5));
                        }
                    }
                });
            });
        self.ui.mcp.open = open;
    }
}
