# Plan de funcionalidades — Oniri Desktop (Rust puro, egui + wgpu)

> Fecha: 28-nov-2026 · Base: `crates/oniri-desktop` + `crates/oniri-brush-core`
> Método por funcionalidad: **1) estudio en Clip Studio Paint 1.5** (archivos instalados en
> `C:\Program Files\CELSYS\CLIP STUDIO 1.5`, solo lectura) → **2) diseño Oniri** (más minimalista)
> → **3) implementación con subagentes de bajo costo** → **4) prueba con métricas** (FPS, ms por trazo, RAM).

## Estado actual (diagnóstico)

| Área | Estado en desktop | Problema de rendimiento |
|---|---|---|
| Viewport (pan/zoom) | ✅ | — |
| Pinceles (8 presets, estabilizador) | ✅ | — |
| Timeline + papel cebolla | ✅ básico | — |
| **Capas** | ❌ un solo buffer por frame | — |
| Composición | recompone **todo** el lienzo en cada evento | ~8 MB de CPU→GPU por evento |
| Deshacer | clona el frame completo (8 MB × 30 = 240 MB) | RAM |

## Hoja de ruta (en orden de dependencia)

| # | Funcionalidad | Referencia CSP | Núcleo reutilizable | Estado |
|---|---|---|---|---|
| 1 | **Métricas HUD + modo benchmark** (`--bench`) | — | — | ✅ |
| 2 | **Capas raster**: visibilidad, opacidad, 26 modos de fusión, recorte a capa inferior, bloquear píxeles transparentes, bloquear capa, capa de referencia, capa borrador, color de capa | Paleta *Layer* / *Layer Property* | `FastLayerCompositor` (web) | ✅ |
| 3 | **Pipeline por regiones sucias**: composición del rect sucio en paralelo (rayon) + subida parcial a GPU (`set_partial`) | Block data + mipmaps (`CSVBlockData`, `RefreshMipmap`) | — | ✅ |
| 4 | **Deshacer por parches** (solo el rect tocado, tope por bytes) | — | `HistoryCompressorCore` (QOI) | ✅ |
| 5 | Tema Oniri (oscuro + pastel morado/azul) y logo onigiri | — | — | ✅ |
| 6 | Almacenamiento disperso en teselas (cels vacíos = 0 bytes) + mipmaps para zoom alejado | Block data | `SparseTileGrid` | ✅ |
| 7 | Carpetas de capas y carpeta de animación (cels por pista, exposiciones) | Animation folder, Layer folder | `TimelineCore` | ⏳ |
| 8 | Relleno (cubo, cierre de huecos, referencia a otras capas) | Fill / Refer other layers | `FloodFillCore`, `SmartFillCore` | ✅ |
| 9 | Selección (rect, lazo, varita) + transformar | Selection layer, Transform | `selection.rs`, `resample.rs` | ✅ |
| 10 | Máscaras de capa, capas de corrección (tono, curvas, HSL, mapa de degradado) | Correction layer, Layer mask | `filters.rs` | ⏳ |
| 11 | Archivos: `.oniri`, importación `.clip`, exportar PNG/GIF/secuencia | — | `clip_tiles.rs`, `gif.rs` | ✅ (sin importar .clip aún) |
| 12 | Reglas, simetría, perspectiva | Ruler layer | `ruler.rs` | ⏳ |
| 13 | Mesa de luz, curvas F, cámara 2D, huesos | 2D camera folder | `f_curve.rs`, `bones.rs`, `bone_ik.rs` | ⏳ |
| 14 | Paneles acoplables (egui_dock), rueda de color, paletas, navegador | — | `color_blend.rs` | ⏳ |
| 15 | Capas vectoriales (trazos editables, ideales para la IA) | Vector layer | — | ⏳ |
| 16 | **API para IA** (ver abajo) | — | todo lo anterior | ⏳ |

## Enfoque IA (diseño previsto desde ahora)

Todas las operaciones del documento se modelan como **comandos serializables** (crear capa,
trazo con puntos+presión+pincel, relleno, cambiar paleta, crear inbetween…). Eso permitirá:

- Un servidor local (JSON-RPC / MCP) para que una IA **dibuje con trazos reales** (no pegando píxeles):
  elige pincel, color, presión y estabilizador; el resultado queda editable y en el historial.
- Inbetweens: interpolar trazos vectoriales entre dos cels clave.
- Imagen → líneas: mapa de bordes / contraste → vectorización → trazos reproducidos con un pincel.
- Coloreado: relleno por regiones con referencia a la capa de línea + paletas e iluminación por capas
  de fusión (multiplicar para sombra, añadir (brillo) para luz).

## Resultados iteración 1 (28-nov-2026)

Medido con `oniri-desktop.exe --bench 12 salida.json` (lápiz simulado a 240 Hz, 4 capas:
papel + línea + sombras en *Multiplicar* recortadas + luces en *Añadir (brillo)*, cambio de
frame/capa cada 3 trazos, sin vsync). Portátil RTX 3050 + Iris Xe.

| Métrica | Antes (estimado del código) | Iteración 1 |
|---|---|---|
| Subida a GPU por frame | 8 MB (lienzo completo) | **~73 KB** (rect sucio) |
| Composición | lienzo completo, 1 hilo | **0.4–0.5 ms** (rect sucio, rayon) |
| Estampado por evento | — | **0.04 ms** (máx 0.26 ms) |
| Historial (10 trazos grandes) | hasta 240 MB (30 frames completos) | **10.3 MB** (teselas 64×64) |
| FPS sin vsync | — | **254–370** (GL) · 565 (DX12) · 778 (Vulkan) |
| RAM durante el bench | — | **224 MB** (GL) · 355 MB (DX12) · 507 MB (Vulkan) |
| RAM en reposo | — | **149 MB** (GL) |

Decisión: backend **GL por defecto** (`--gpu dx12|vulkan` para cambiar): cumple de sobra 120 FPS
con un tercio de la memoria. El driver Vulkan reserva ~300 MB por sí solo.

## Resultados iteración 2 — teselas dispersas (28-nov-2026)

Capas y cels en teselas de 64×64 (`tiles.rs`); tesela ausente = transparente. El trazo usa
copia-en-escritura por tesela (ya no copia 8 MB al empezar), el borrador no crea teselas y las
que quedan vacías se liberan.

| Métrica (bench 12 s, mismo escenario) | Iteración 1 | Iteración 2 |
|---|---|---|
| Píxeles de capas | 39.5 MB | **4.9 MB** (8× menos) |
| Historial | 10.3 MB | **5.4 MB** |
| RAM del proceso | 224 MB | **~172 MB** |
| Composición | 0.46 ms | 0.40–0.47 ms |
| FPS sin vsync | 254–368 | 262–288 |

Cel vacío: ≈4 KB (antes 8 MB). 24 cels con un punto cada uno: < 600 KB.

Nota: las mediciones de la iteración 2 se tomaron con un juego abierto compartiendo GPU; los
FPS absolutos están subestimados. `--bench` ahora corre fuera de pantalla, sin robar foco, y
guarda una captura interna `salida.png` junto al JSON (`--visible` para verlo).

## Iteración 3 — UI desde el diseño web + relleno (28-nov-2026)

- UI reconstruida con la disposición de la app web (`crates/oniri-desktop/UI_SPEC.md`): riel, dock de
  subherramientas/propiedad/color, capas con miniaturas, línea de tiempo con pistas y cels.
- Relleno (G) estudiado en Clip Studio (`Fill*` en `Settings\PAINT\Tool\english\EditImageTool.todb`):
  referencia (editada / referencia / todas), margen de color, cerrar huecos, escalado de área,
  excluir borradores. Reutiliza `SmartFillCore`; se aplica con copia-en-escritura (deshacible,
  respeta bloqueo de alfa). **2 M px en ~52–62 ms** a 1920×1080.
- Pendiente del relleno: "solo píxeles conectados" desactivado (relleno global), color objetivo,
  "Cerrar y rellenar" (lazo), antialias del borde, y optimizar (hoy recorre el lienzo completo).

## Iteración 4 — sensación del trazo + cels con duración (28-nov-2026)

**Pincel: comparación con Clip Studio** (valores por defecto leídos de `EditImageTool.todb`):

| Aspecto | Clip Studio (Pluma G) | Oniri antes | Oniri ahora |
|---|---|---|---|
| Primer sello | al presionar | al superar el umbral de arrastre, y de 0.5 px | al presionar, ≥ 30 % del tamaño |
| Inicio y fin | 20 px, desde 30 % | 25 px, desde 0 % | 20 px, desde 30 % (ajustable) |
| Estabilización | 6 (0–100) + por velocidad | 12 (lag notable) | 2.5 (equivalente suave) |
| Muestras | todas las del lápiz | 1 por frame de pantalla | todas las del frame, cada una con su presión |
| Latencia | — | trazo visible al frame siguiente | entrada antes de componer: mismo frame |
| Salir del lienzo | continúa | se perdían puntos (saltos) | continúa (coordenadas sin recortar) |

**Animación (estilo Clip Studio / Flash):** cada capa de animación es una carpeta con cels con
nombre + hoja de exposición (frame → cel o vacío). Un cel puede durar varios frames; se estira
arrastrando su borde en la línea de tiempo; menú contextual (nuevo, quitar, copiar, pegar,
duplicar, asignar cel, duración, eliminar). Los cels aparecen dentro de la carpeta en el panel de
capas. Dibujar en un frame vacío crea un cel de 1 frame (Flash); dibujar en un frame retenido edita
ese mismo cel (CSP). El papel cebolla usa los cels vecinos, no los frames vecinos.

## Iteración 5 — herramientas de Clip Studio (28-nov-2026)

Estudiadas en el árbol de herramientas de CSP (`EditImageTool.todb`: Node → Variant) y portadas:

| Herramienta | Oniri | Medido |
|---|---|---|
| Selección (M): rectángulo, elipse, lazo, polilínea, selección automática | máscara 0..255 con antialias; modos nueva/añadir/restar/intersecar; hormigas; limita pincel, relleno, filtros y borrar; Ctrl+A/D/Shift+I; expandir/contraer | elipse 1080p: 1.5 ms |
| Mover (V) y Transformar (Ctrl+T) | contenido flotante con vista previa en GPU (malla), 8 asas + rotación, interpolación bilineal/vecino/bicúbica/Lanczos, voltear, rotar 90°; 1 paso de deshacer | — |
| Figura (U): línea, polilínea, rectángulo, elipse, polígono | trazada con el motor de pincel real; línea / relleno / ambos; Shift ajusta ángulo, Alt desde el centro | — |
| Rotar vista (R) | arrastre, Shift = 45°, doble clic restablece; el lienzo se dibuja como malla rotada | sin coste |
| Filtro | invertir, brillo/contraste, tono/sat/lum, desenfoque gaussiano, binarizar, máscara de enfoque, extraer línea (respetan la selección) | — |
| Archivo | **guardar/abrir `.oniri` v2** (ZIP: manifest + teselas), exportar **secuencia PNG** y **GIF** | 1080p, 6 cels: guardar 126 ms, abrir 86 ms, 4.3 MB |

Pendiente: Decoración (D), Hueso (J), degradado, texto, globos/viñetas, regla, la selección no se
transforma junto con el contenido, voltear la vista, guardar en segundo plano, importar `.clip`.

## Objetivos de métricas (1920×1080)

| Métrica | Objetivo |
|---|---|
| FPS durante el trazo | ≥ 120 (limitado por vsync) |
| CPU por evento de trazo (estampado + composición + subida) | < 2 ms |
| RAM en reposo, documento vacío | < 150 MB |
| RAM por paso de deshacer | proporcional al área tocada (KB, no MB) |
