# Plan: interfaz de herramientas estilo CSP / Adobe

Estado: **implementado** (2026-12-04), sin commit. Riel con M / W, `ui/widgets.rs` y paneles de todas las herramientas; paleta morada conservada.

## 1. Selección en dos herramientas

| | **M · Área de selección** | **W · Selección automática** |
|---|---|---|
| Subherramientas | Rectángulo, Elipse, Lazo, Polilínea, Pluma de selección, Borrar selección | Referir a todas las capas, Solo la capa de edición, Capas de referencia |
| Propiedades | Modo de selección (4 iconos), antisuavizado, tamaño (pluma/borrar) | Modo de selección, solo píxeles contiguos, tolerancia, referencia, antisuavizado |
| Modo de código | `ToolMode::Select` | `ToolMode::AutoSelect` (nuevo) |

- Solo se muestran propiedades que el motor ya soporte; no se añaden controles sin efecto.
- Atajo nuevo `tool.wand` = `W` en `shortcuts.rs` (hoy sin asignar).
- Cada herramienta recuerda su subherramienta. Cambiar entre M y W cancela una polilínea a medias.
- `ToolMode::is_selection()` para las comprobaciones de `tool_select.rs`.
- Sustituir los índices fijos del riel (`rail.rs`, `actions.rs`, pruebas de `tool_memory.rs`) por un enum `RailTool`.
- Icono nuevo de varita. El riel tiene 18 botones: debe desplazarse o compactarse a 720 px de alto.

## 2. Sistema visual

Decisión del usuario (2026-12-04): **se mantiene la paleta morada** actual de `appearance.rs`. Cambian las formas y los controles, tomando la anatomía de la captura de referencia, CSP y ArtCraft.

| Token | Valor |
|---|---|
| Colores | tokens `pal::*` actuales; sin preset nuevo |
| Radio | 3 (controles), 4 (superficies), 0 (paneles); sin píldoras ni pulgares redondos |
| Altos | control 24, fila de lista 26, cabecera 28 |
| Texto | cuerpo 12, rótulo 11.5, pie 10.5, números monoespaciados 11.5 |

Un `appearance.json` guardado tiene prioridad sobre el radio por defecto (hoy 7): migrar quien conserve ese valor.

## 3. Componentes comunes (`ui/widgets.rs`)

- `section(título)`: rótulo y línea de 1 px.
- `prop_row(rótulo, control)`: rótulo a la izquierda, control a la derecha.
- `num_slider`: barra rellena plana + campo numérico + flechas arriba/abajo. Sustituye a `oniri_slider` y a `egui::Slider`.
- `icon_toggles`: fila de botones cuadrados. Sustituye a las píldoras (`chip()`, `selectable_label`).
- `check`: casilla cuadrada de 14 px con acento.
- `button_row`: botones planos que llenan el ancho a partes iguales.
- `select_field`: combo de ancho completo.
- `subtool_row`: fila densa con icono, separador de 1 px y selección sólida.
- Pie del panel con restablecer y llave inglesa (abre el modal actual de `subtool_cfg.rs`).

## 4. Orden de trabajo

1. Tema: radios, alturas, casillas y deslizadores.
2. `ui/widgets.rs` y `subtool_row`.
3. Selección M / W.
4. Propiedades por herramienta: pinceles y borrador, relleno, degradado, figura, mover/transformar, regla, licuar, mezclar, texto, decoración, modal de configuración.
5. Pruebas (`cargo test --workspace`; añadir `AutoSelect` a las listas de modos), release y revisión en pantalla.

## Fuentes y límites

- Subherramientas y atajos de CSP: leídos de `EditImageTool.todb` de la instalación. Las propiedades son inferidas por ID; disposición y colores de CSP, de memoria.
- ArtCraft: cadenas de los ejecutables y código público `storytold`; son apps egui, así que los patrones se portan directamente.
