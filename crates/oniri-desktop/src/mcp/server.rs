//! Puente MCP (Model Context Protocol) JSON-RPC 2.0 sobre stdio (`oniri-desktop.exe --mcp`).
//!
//! No depende de ningún runtime async ni crates externos: lee una línea JSON-RPC por petición
//! desde `stdin`, la reenvía por tubería con nombre a la instancia abierta de Oniri y responde
//! por `stdout`.

use super::commands::Command;
use super::{pipe, session_path, SessionFile};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

pub fn tool_definitions() -> Value {
    json!([
        { "name": "oniri_doc_info", "description": "Devuelve tamaño, fps, frame actual y metadatos del documento abierto.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "oniri_list_layers", "description": "Lista todas las capas con sus ids, tipo (raster/vector/animada), opacidad y fusión.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "oniri_list_brushes", "description": "Lista los pinceles disponibles en Oniri.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "oniri_timeline_info", "description": "Devuelve las pistas animadas, sus cels, rangos y tweens vectoriales.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "oniri_render", "description": "Renderiza el lienzo actual (u otro frame) a PNG.", "inputSchema": { "type": "object", "properties": { "frame": { "type": "integer" }, "max_width": { "type": "integer" }, "include_onion": { "type": "boolean" } } } },
        { "name": "oniri_render_keyframe_pair", "description": "Renderiza frame A, frame B y su superposición tipo papel cebolla con el t exacto y fps para diseñar intermedios.", "inputSchema": { "type": "object", "required": ["frame_a", "frame_b", "target_frame"], "properties": { "layer_id": { "type": "integer" }, "frame_a": { "type": "integer" }, "frame_b": { "type": "integer" }, "target_frame": { "type": "integer" }, "max_width": { "type": "integer" } } } },
        { "name": "oniri_stroke_batch", "description": "Dibuja un lote de trazos reales (raster o vectoriales según la capa) con presión [x, y, presión].", "inputSchema": { "type": "object", "required": ["strokes"], "properties": { "layer_id": { "type": "integer" }, "strokes": { "type": "array", "items": { "type": "object" } } } } },
        { "name": "oniri_fill", "description": "Rellena con bote de pintura en (x, y) con color RGBA.", "inputSchema": { "type": "object", "required": ["x", "y", "color"], "properties": { "x": { "type": "number" }, "y": { "type": "number" }, "color": { "type": "array" }, "tolerance": { "type": "number" }, "refer_all_layers": { "type": "boolean" } } } },
        { "name": "oniri_move_layer", "description": "Añade o ajusta una clave de movimiento en la capa.", "inputSchema": { "type": "object", "required": ["dx", "dy"], "properties": { "layer_id": { "type": "integer" }, "dx": { "type": "number" }, "dy": { "type": "number" }, "rot_deg": { "type": "number" }, "scale": { "type": "array" }, "frame": { "type": "integer" } } } },
        { "name": "oniri_segment_regions", "description": "Segmenta regiones cerradas de la línea de arte para coloreado automático.", "inputSchema": { "type": "object", "properties": { "reference_layer_id": { "type": "integer" }, "min_area": { "type": "integer" }, "max_regions": { "type": "integer" } } } },
        { "name": "oniri_colorize_regions", "description": "Colorea múltiples regiones cerradas en una capa nueva.", "inputSchema": { "type": "object", "required": ["fills"], "properties": { "target_layer_name": { "type": "string" }, "fills": { "type": "array" }, "reference_layer_id": { "type": "integer" }, "tolerance": { "type": "number" } } } },
        { "name": "oniri_shading_assist", "description": "Ejecuta el asistente de sombreado estilo CSP con capa de sombra Multiplicar y línea de sombra separada.", "inputSchema": { "type": "object", "required": ["light_angle_deg", "depth", "cel", "shadow_color", "shadow_opacity", "separate_shadow_line", "shadow_line_color"], "properties": { "light_angle_deg": { "type": "number" }, "depth": { "type": "number" }, "cel": { "type": "boolean" }, "shadow_color": { "type": "array" }, "shadow_opacity": { "type": "number" }, "separate_shadow_line": { "type": "boolean" }, "shadow_line_color": { "type": "array" } } } },
        { "name": "oniri_trace_image", "description": "Calca una imagen PNG (base64) como guía borrador o trazos vectoriales/raster reales.", "inputSchema": { "type": "object", "required": ["png_base64"], "properties": { "png_base64": { "type": "string" }, "threshold": { "type": "integer" }, "target_layer_name": { "type": "string" }, "preset": { "type": "string" }, "size": { "type": "number" }, "color": { "type": "array" }, "as_vector": { "type": "boolean" }, "draft_guide": { "type": "boolean" } } } },
        { "name": "oniri_bake_vector_inbetween", "description": "Hornea un fotograma interpolado vectorial en un cel editable.", "inputSchema": { "type": "object", "required": ["frame"], "properties": { "layer_id": { "type": "integer" }, "frame": { "type": "integer" }, "ease": { "type": "string" } } } },
        { "name": "oniri_create_layer", "description": "Crea una capa raster, animada o vectorial.", "inputSchema": { "type": "object", "required": ["name"], "properties": { "name": { "type": "string" }, "animated": { "type": "boolean" }, "vector": { "type": "boolean" }, "blend": { "type": "string" }, "clip_below": { "type": "boolean" }, "draft": { "type": "boolean" } } } },
        { "name": "oniri_delete_layer", "description": "Elimina una capa por id.", "inputSchema": { "type": "object", "required": ["layer_id"], "properties": { "layer_id": { "type": "integer" } } } },
        { "name": "oniri_select_layer", "description": "Selecciona una capa activa por id.", "inputSchema": { "type": "object", "required": ["layer_id"], "properties": { "layer_id": { "type": "integer" } } } },
        { "name": "oniri_set_layer_props", "description": "Actualiza nombre, visibilidad, opacidad, fusión, recorte o borrador de una capa.", "inputSchema": { "type": "object", "required": ["layer_id"], "properties": { "layer_id": { "type": "integer" }, "name": { "type": "string" }, "visible": { "type": "boolean" }, "opacity": { "type": "number" }, "blend": { "type": "string" }, "clip_below": { "type": "boolean" }, "reference": { "type": "boolean" }, "draft": { "type": "boolean" } } } },
        { "name": "oniri_set_frame", "description": "Cambia el frame actual del cabezal.", "inputSchema": { "type": "object", "required": ["frame"], "properties": { "frame": { "type": "integer" } } } },
        { "name": "oniri_new_cel", "description": "Crea un cel nuevo (vacío o copia del anterior) en la capa animada activa.", "inputSchema": { "type": "object", "properties": { "frame": { "type": "integer" }, "copy_previous": { "type": "boolean" } } } },
        { "name": "oniri_delete_cel", "description": "Elimina un cel por id.", "inputSchema": { "type": "object", "required": ["cel_id"], "properties": { "cel_id": { "type": "integer" } } } },
        { "name": "oniri_clear_cel", "description": "Limpia el contenido del cel/capa activa.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "oniri_undo", "description": "Deshace el último paso.", "inputSchema": { "type": "object", "properties": {} } },
        { "name": "oniri_redo", "description": "Rehace el último paso.", "inputSchema": { "type": "object", "properties": {} } }
    ])
}

fn tool_to_command(name: &str, mut args: Value) -> Result<Command, String> {
    let op = name.strip_prefix("oniri_").unwrap_or(name);
    if !args.is_object() {
        args = json!({});
    }
    if let Some(map) = args.as_object_mut() {
        map.insert("op".into(), json!(op));
    }
    serde_json::from_value(args).map_err(|e| format!("argumentos inválidos para {name}: {e}"))
}

fn load_session() -> Result<SessionFile, String> {
    let p = session_path();
    let txt = std::fs::read_to_string(&p)
        .map_err(|_| "No hay sesión MCP activa. Abre Oniri y activa «Puente IA (MCP)» en Ventana.".to_string())?;
    serde_json::from_str(&txt).map_err(|e| format!("mcp_session.json corrupto: {e}"))
}

pub fn handle_jsonrpc_line(line: &str) -> Option<Value> {
    let req: Value = match serde_json::from_str(line.trim()) {
        Ok(v) => v,
        Err(e) => return Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("JSON inválido: {e}") } })),
    };
    let id = req.get("id").cloned();
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "oniri-mcp", "version": env!("CARGO_PKG_VERSION") }
        })),
        "notifications/initialized" | "initialized" => return None,
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let tool = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match tool_to_command(tool, args).and_then(|cmd| {
                let sess = load_session()?;
                pipe::send_request(&sess.pipe, &sess.token, cmd)
            }) {
                Ok(resp) if resp.ok => {
                    let mut content = Vec::new();
                    if let Some(data) = resp.data {
                        content.push(json!({ "type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default() }));
                    }
                    if let Some(b64) = resp.image_png_base64 {
                        content.push(json!({ "type": "image", "data": b64, "mimeType": "image/png" }));
                    }
                    Ok(json!({ "content": content, "isError": false }))
                }
                Ok(resp) => Ok(json!({
                    "content": [{ "type": "text", "text": resp.error.unwrap_or_else(|| "error desconocido".into()) }],
                    "isError": true
                })),
                Err(e) => Ok(json!({
                    "content": [{ "type": "text", "text": e }],
                    "isError": true
                })),
            }
        }
        other => Err((-32601, format!("método no soportado: {other}"))),
    };

    let id = id?;
    Some(match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    })
}

pub fn run_mcp_stdio() -> i32 {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_line(&line) {
            if serde_json::to_writer(&mut out, &resp).is_ok() {
                let _ = out.write_all(b"\n");
                let _ = out.flush();
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_initialize_and_tools_list() {
        let init = handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init["result"]["serverInfo"]["name"], "oniri-mcp");

        let ping = handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#).unwrap();
        assert!(ping["result"].is_object());

        let tools = handle_jsonrpc_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#).unwrap();
        let arr = tools["result"]["tools"].as_array().unwrap();
        assert!(arr.len() >= 20);
        assert!(arr.iter().any(|t| t["name"] == "oniri_render_keyframe_pair"));
        assert!(arr.iter().any(|t| t["name"] == "oniri_shading_assist"));
        assert!(handle_jsonrpc_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    }
}
