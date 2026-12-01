# Recuperación de la Fase 5 local

Cambios locales del 2026-10-28 que no estaban (o estaban a medias) en `9bff6b2`.
Respaldo del código original: `git stash list` → "fase5-local-2026-10-28" (no hacer `git stash drop`).
Ver el diff: `git diff "stash@{0}^1" "stash@{0}"`.

## Lista

| # | Función | Estado tras el pull (revisión preliminar por búsqueda, sin compilar) |
|---|---|---|
| 1 | Color transparente como ranura de dibujo (tecla `C`) | No encontrado |
| 2 | Atajo `X` para alternar color principal/secundario | Hay botón; atajo no encontrado |
| 3 | `Ctrl+Alt+arrastrar` para cambiar el tamaño del pincel, con HUD de tamaño | No encontrado |
| 4 | Cursor de pincel: doble contorno negro/blanco, cruz central, forma de cincel a 45° en caligrafía | Solo círculo simple |
| 5 | Sin afinado artificial al inicio del trazo (`taper_start = 0`) en las plumas | Varios pinceles nuevos afinan el inicio |
| 6 | Estabilizador: inicio sin retraso, remate hasta el punto real de soltar, sin filtro con estabilización 0 | `stabilizer.rs` no cambió en el commit |
| 7 | Frames negativos (pre-roll) en la línea de tiempo | No encontrado |
| 8 | Panel de subherramientas/propiedades (categorías, tamaños rápidos, visibilidad, dinámicas de presión) | Rehecho; falta comparar en detalle |
| 9 | Notas de la Fase 5 en `OPTIMIZACION_Y_MIGRACION_NATIVA.md` | No están |

Ya presentes de otra forma: actualización parcial de la textura (dirty rect), distinción lápiz/ratón, tamaños rápidos.

## Estado de la implementación (2026-11-30)

Puntos 1–8 escritos. Compila (debug y release) y pasan los tests: 28 en brush-core y 213 en desktop (1 ignorado, usa .clip reales). **Falta la prueba a mano.**

Verificación pendiente:
- A mano: `C`, `X`, `Ctrl+Alt+arrastrar` (en teclado español, AltGr equivale a Ctrl+Alt), glifo `⌀`, cursor con vista rotada/volteada, sensación de las plumas y del final del trazo, frames negativos (línea de tiempo, exportación, `.oniri`, `.clip`).

Límites conocidos:
- El remate llega al último punto aceptado; puede quedar a menos de 0,25 px del punto de soltar.
- Con el editor de texto abierto pero sin foco, `C` y `X` actúan sobre el color.
- Si deshacer toca un cel en pre-roll oculto, la vista queda en el frame inicial.
- Con inicio 1 se guarda como `.oniri` v3.

## Resultado del estudio (análisis estático, sin compilar)

Fuentes sobre CSP: manual oficial (help.clip-studio.com, leído por resúmenes) y `docs/csp_*.md`.
REA no se ejecutó: en este equipo no se encontró CSP, Node ni Java (solo Ghidra 12.1.4).
Los docs "REA" revisados no muestran evidencia que respalde sus afirmaciones de comportamiento.

| # | Estado verificado | CSP | Decisión para Oniri |
|---|---|---|---|
| 1 `C` | No existe | Confirmado: ranura transparente, `C` alterna | Solo afecta al trazo de pincel/goma. `erase = (goma \|\| transparente) ^ máscara`. Sin mezcla de color en transparente. Elegir un color lo desactiva. Cubo, degradado, texto y rellenos usan el color real |
| 2 `X` | Solo botón | Confirmado | `swap_colors()` común. En transparente, `X` solo vuelve al color |
| 3 Ctrl+Alt | No existe | Confirmado | Solo Pincel/Goma. Como la versión local: `inicio + dx*0.5`, límite 1–200, HUD |
| 4 Cursor | Un círculo | Opciones de forma confirmadas; doble línea y cruz no | Diseño propio: contorno según punta (ángulo/grosor), doble línea, cruz; correcto con vista rotada/volteada |
| 5 Afinado | 7 plumas con taper | Sin confirmar | `taper_start = 0` en GPen, MaruPen, TexturedPen, Calligraphy, RealGPen, NibPen, RoughPen |
| 6 Estabilizador | "Inicio sin retraso" ya funcionaba | Algoritmo sin documentar | Con 0, salida = entrada. Remate Bézier `mid → last → raw`. Corregir el tope de alpha. No recalibrar 0.42 |
| 7 Pre-roll | No existe | Negativos sin confirmar: función propia | `start_frame` -240..=1; exporta `start..=end` (PNG numerados desde 0001); `.oniri` v4 solo si inicio < 1 |
| 8 Panel | Casi todo está | — | Añadir atajos `P` y `D` (anunciados pero sin funcionar) y que la pestaña siga a la herramienta. El 👁 antiguo no hacía nada |
| 9 Notas | No están | — | Actualizar al final |

## Plan de implementación

| Ola | Lote | Puntos | Archivos |
|---|---|---|---|
| 1 (en paralelo) | UI | 1, 2, 3, 4, 8 | `main.rs`, `ui/{rail,color,dock,tool_blend,tool_decoration}.rs` |
| 1 (en paralelo) | Trazo | 5, 6 | `brush_engine/{presets,tests}.rs`, `oniri-brush-core/src/{stabilizer,lib}.rs` |
| 2 (tras UI) | Pre-roll | 7 | `main.rs`, `document/mod.rs`, `ui/{timeline,io_ui,menubar}.rs`, `io.rs`, `io_clip/` |
| 3 | Verificación | todo | `cargo build` + `cargo test` + prueba a mano (requiere instalar Rust y MSVC Build Tools) |
