# Lápiz y tableta: estudio de CSP y plan para Oniri

Fecha: 2026-11-30. Prioridades: eficiencia, poca RAM, ejecutable pequeño (base: release 11 889 152 bytes).

## Estudio
Fuentes: REA 7.0.0 (`inspect-pe-imports`, por CLI) + búsqueda de cadenas en los binarios, y la base de
herramientas `EditImageTool.todb`. No se descompiló código ni se copian recursos.

- API de tableta: CSP importa/nombra **Windows Ink** (`GetPointerPenInfo`, `GetPointerType`,
  `GetRawPointerDeviceData`) y **Wintab** (`Wintab32.dll`, `WTOpenW`, `WTPacketsGet`).
- Cada parámetro de pincel tiene un "efector": bits de fuentes activas, **un mínimo por fuente** y curvas
  de varios puntos. 25 parámetros admiten efector.
  Bits (inferido por estructura): 0x10 presión, 0x20 inclinación, 0x40 velocidad, 0x80 aleatorio
  (0x80 solo nunca trae curva; el orden de mínimos coincide). Pendiente de confirmar en pantalla.
- La tabla `Manager` tiene columnas para una curva de presión por tipo de herramienta (vacía de fábrica).

## Oniri hoy
- winit 0.30 lee `WM_POINTER` con historial completo y presión, pero **descarta inclinación, giro y borrador**.
- **Error:** presión 0 llega como "sin dato" y `main.rs` la toma como 1.0 (presión máxima); además no
  mira la fase del evento `Touch`.
- `StrokeEngine::tilt` alimenta los efectores, pero nadie lo asigna.
- No hay ajuste global de presión.

## Plan
| Lote | Contenido |
|---|---|
| A. Captura y modelo | `src/pen/`: hook de mensajes de winit (`with_msg_hook`) + `GetPointerPenInfo[History]` vía `windows-sys` (ya presente en el árbol); búfer de tamaño fijo; stub fuera de Windows. Corregir el error de presión. Asignar inclinación al motor. Opción por pincel "ángulo según inclinación". Extremo borrador del lápiz. `PenSettings` (curva global, usar inclinación, borrador) en `%APPDATA%\Oniri\pen.json` (< 1 KB) |
| B. Sección "Lápiz y tableta" (tras A) | Ventana con datos en vivo (presión, inclinación, dirección, giro, borrador), zona de prueba, curva editable, ajustes suave/normal/duro, ajuste automático con trazos de prueba, restablecer |
| C. Pendientes de pinceles | Mechones visibles en el óleo; lista de subherramientas más alta |
| Después | Wintab (para tabletas sin Windows Ink); mínimo por fuente en los efectores |

## Confirmado en el manual oficial (leído mediante resúmenes)
- Fuentes de cada parámetro, en orden: presión, inclinación, velocidad, aleatorio; cada una con mínimo propio y
  gráfica (salvo aleatorio). Coincide con los bits inferidos arriba.
- `Archivo > Pen pressure settings`: ajuste global; se dibuja, se comprueba, se afina (más duro / más suave o gráfica) y se acepta.
- Preferencias de tableta: Wintab o Tablet PC.
- Ángulo de punta: "Direction of pen" (hacia donde se inclina), "Pen tilt" (según la torsión), dirección del trazo y aleatorio.
- Sin documentar: convención numérica de inclinación y azimut.
Fuentes: help.clip-studio.com/en-us/manual_en/240_brushes/Customizing_brush_tools.htm y Adjusting_pen_pressure.htm,
manual_en/720_preferences/Preferences.htm, manual_en/810_subtools/B.htm, tips.clip-studio.com/en-us/articles/563.

## Estado (2026-11-30)
Lotes A, B y C implementados. 28 + 234 tests pasan (1 ignorado). Release: 11 949 056 bytes (+59 904, ~58 KB).
Sin dependencias nuevas en el árbol (`windows-sys` y `winit` ya estaban).
- A: `src/pen/` (hook de mensajes + historial de `GetPointerPenInfo`, búfer fijo), corrección de presión 0,
  inclinación al motor, ángulo de punta según inclinación, borrador del extremo, ajustes en `%APPDATA%\Oniri\pen.json`.
- B: Edición > "Lápiz y tableta…" (datos en vivo, zona de prueba, curva global, ajuste automático).
- C: punta `OilTufts` para el óleo; lista de subherramientas más alta.

Sin verificar: lápiz o tableta reales, aspecto de la ventana y de la lista en pantalla, guardado desde la interfaz,
mechones frente a CSP. Límites: sin Wintab; el cursor no gira con la inclinación; las copias simétricas no reflejan
la inclinación; el mínimo de los efectores es único (CSP tiene uno por fuente).
