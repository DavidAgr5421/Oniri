# Conectar una IA a Oniri (MCP)

Oniri incluye un puente **Model Context Protocol (MCP)** integrado en el mismo ejecutable (`Oniri.exe --mcp`). No requiere servidores externos ni puertos abiertos en la red: se comunica con la aplicación abierta a través de una **tubería con nombre local de Windows** (`\\.\pipe\oniri-mcp`) protegida con un testigo de sesión aleatorio.

## 1. Activar el puente en Oniri
1. Abre **Oniri**.
2. Ve a **Ventana › Puente IA (MCP)…**.
3. Pulsa **Iniciar puente MCP**.
4. Por seguridad, la opción **Permitir editar capas existentes** está desactivada por defecto: la IA crea sus propias capas (`IA - Trazos`, `IA - Color base`, `IA - Calco`, etc.) sin sobrescribir tu dibujo.

## 2. Configurar tu cliente MCP (Claude Desktop u otro)
Copia el bloque JSON que muestra la ventana **Puente IA (MCP)** dentro de tu configuración MCP (por ejemplo `%APPDATA%\Claude\claude_desktop_config.json`):

```json
{
  "mcpServers": {
    "oniri": {
      "command": "C:\\Ruta\\A\\Oniri.exe",
      "args": ["--mcp"]
    }
  }
}
```

## 3. Herramientas disponibles
- **Inspección**: `oniri_doc_info`, `oniri_list_layers`, `oniri_list_brushes`, `oniri_timeline_info`, `oniri_render`.
- **Intermedios (inbetweens)**: `oniri_render_keyframe_pair` (renderiza frame A, frame B y su superposición tipo papel cebolla con `t` y `fps`), `oniri_trace_image` (calca una imagen guía como borrador o trazos vectoriales/raster reales), `oniri_bake_vector_inbetween`.
- **Dibujo y movimiento**: `oniri_stroke_batch`, `oniri_fill`, `oniri_move_layer`.
- **Coloreado y sombreado estilo CSP**: `oniri_segment_regions`, `oniri_colorize_regions`, `oniri_shading_assist`.
- **Capas, cels e historial**: `oniri_create_layer`, `oniri_delete_layer`, `oniri_select_layer`, `oniri_set_layer_props`, `oniri_set_frame`, `oniri_new_cel`, `oniri_delete_cel`, `oniri_clear_cel`, `oniri_undo`, `oniri_redo`.
