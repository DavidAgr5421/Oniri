# Oniri — Plan: menús de CSP faltantes + lectura/escritura de `.clip`

Fecha: 2026-11-28. Fuentes: tablas de cadenas de CSP (`resource\english\742DEA58…`, orden real de menús),
`src/storage/clipImporter.ts` (importador web previo), análisis de 4 `.clip` reales del equipo, clip_to_psd
(dobrokot), wamsoft/clipparse, crate `csp-format`.

Prioridad: **P1** esencial para ilustración/animación · **P2** útil · **P3** nicho (cómic, impresión, 3D, tienda) → no se hace.

---

## 1. Inventario: qué falta (P1/P2)

| Menú | Ya tiene Oniri | Falta P1 | Falta P2 |
|---|---|---|---|
| **Archivo** | Nuevo, abrir/guardar .oniri, importar imagen, PNG, secuencia PNG, GIF | Autoguardado, Revertir | Guardar como / duplicado, recientes, exportar JPG/WebP, APNG/WebP animado, MP4, exportar cels, nuevo desde portapapeles |
| **Edición** | Deshacer/rehacer, transformación libre, borrar, brillo/contraste, HSL, binarizar | Copiar/cortar/pegar, rellenar selección, **brillo → opacidad**, niveles, curva tonal, voltear H/V, rotar 90/180, tamaño de lienzo, resolución, recortar a selección, rotar/voltear lienzo | Borrar fuera de selección, contornear selección, convertir a color de dibujo, balance de color, mapa de degradado, posterizar, escalar numérico, sesgar/distorsionar/perspectiva, malla, deformación con chinchetas, panel de historial |
| **Animación** | Capa de animación, cels con duración, papel cebolla | Insertar/eliminar frame, asignar cel a frame, ajustes de papel cebolla, reproducción (bucle, tiempo real), ir a frame inicio/fin/anterior/siguiente, mesa de luz | Carpeta de cámara 2D, varias líneas de tiempo, cambiar fps, renombrar cels en orden, curvas/fotogramas clave, audio, vista solo cel editado |
| **Capa** | Raster, animación, duplicar, combinar abajo, eliminar, 28 fusiones, opacidad, recorte, bloqueo alfa, papel, borrador | **Carpetas**, **máscaras de capa**, combinar seleccionadas/visibles, acoplar, selección desde capa, **capa de referencia**, orden (subir/bajar/arriba/abajo), mostrar solo esta | Capas de corrección no destructivas, capas de relleno/degradado, color de capa, bloqueos (píxeles/posición), efecto borde, comps de capas, buscar capa, vectorial (P2 tardío) |
| **Selección** | Rect, elipse, lazo, polilínea, varita, todo, nada, invertir, crecer/encoger | **Reseleccionar**, **difuminar borde** | Borde de selección, gama de color, máscara rápida |
| **Ver** | Ajustar, 100%, rotar vista | Acercar/alejar/200%, rotar ±15°, **voltear vista H/V**, restablecer rotación/volteo, cuadrícula | Regla de píxeles, guías, ajustar a cuadrícula/regla, mostrar área transparente, lanzador de selección/transformación |
| **Filtro** | Invertir, gaussiano, máscara de enfoque, extraer línea | **Desenfoque de movimiento** | Desenfoque radial, lente, nitidez, mosaico, ruido, mediana, aplicar a "todas las capas visibles" |
| **Ventana** | Paneles fijos | Mostrar/ocultar paneles, Navegador, Subvista (referencias), restablecer disposición | Historial, juego de colores, auto‑acciones, ocultar todo (Tab) |
| **Regla** | Motor `RulerCore` existe (sin UI) | — | Regla recta/elipse, simetría, perspectiva, dibujar a lo largo de la regla |

---

## 2. Cómo encaja en la arquitectura de Oniri

Casi todo reutiliza piezas ya probadas; esto mantiene el código mínimo:

- **Operaciones de píxeles por cel** → `Document::apply_filter_with` (ya respeta selección, bloqueo alfa y deshacer en un paso).
  Niveles, curva, balance, mapa de degradado, posterizar, brillo→opacidad, convertir a color de dibujo, ruido, mosaico, mediana, desenfoques nuevos: **solo una función `fn(&mut [u8], w, h)` cada una** en `filter_ops.rs` / `oniri-brush-core::filters`.
- **Vista previa en vivo de filtros**: aplicar el filtro a un recorte reducido (≤512 px) en un hilo de rayon y mostrarlo como textura sobre el lienzo; confirmar ejecuta la versión completa. Una sola infraestructura para todos los diálogos.
- **Voltear/rotar capa o selección, pegar** → `lift_for_transform` + `commit_transform(XForm{sx:-1…})`. Pegar = crear `Floating` desde el portapapeles y entrar en modo transformación (como CSP).
- **Portapapeles**: interno (`Floating` + origen) y, además, imagen del sistema con el crate `arboard` (copiar a otras apps / pegar desde el navegador).
- **Tamaño de lienzo / resolución / rotar lienzo**: nuevo `HistoryEntry::Canvas { before: Vec<Layer>, w, h }` (operación global, poco frecuente; guardar el estado anterior completo es aceptable con el tope de 256 MB). Las teselas 64×64 hacen que ampliar el lienzo sea barato (solo cambian índices).
- **Carpetas de capa**: hoy `layers: Vec<Layer>` plano. Se añade `parent: Option<LayerId>` + `expanded` y un compositor recursivo (carpeta = sub‑composición con su fusión/opacidad, "pass‑through" por defecto). La carpeta de animación ya existe conceptualmente; se unifica.
- **Máscara de capa**: `mask: Option<TiledSurface>` de 1 canal (u8) por capa; el compositor multiplica alfa; el pincel pinta en la máscara cuando está activa (blanco/negro = mostrar/ocultar).
- **Capa de referencia**: un flag; `FillReference::ReferenceLayers` ya existe en el enum → solo cablearlo.
- **Voltear vista**: `CanvasView` gana `flip_x/flip_y`; `to_doc`/`to_screen` lo aplican; malla del papel con UVs invertidas. Cero coste.
- **Insertar/eliminar frame**: desplazar claves del `exposure` (`BTreeMap<i32,…>`) — `TimelineCore::shift_track_frames` ya lo hace en el núcleo.
- **Mesa de luz / Subvista**: textura extra (imagen o capa registrada) dibujada bajo/encima del lienzo con opacidad; Subvista = ventana egui flotante con imagen y cuentagotas.
- **Navegador**: miniatura del `composite` (ya generamos miniaturas por cobertura máxima) + rectángulo de vista arrastrable.
- **Ventana**: `UiState` ya tiene un struct por panel → añadir `visible: bool` por panel y el menú Ventana lo alterna; "Tab" oculta todo.
- **Autoguardado**: hilo en segundo plano con `save_project` cada N min sobre una instantánea (las teselas son copy‑on‑write → instantánea barata con `Arc`). Resuelve también "guardar síncrono" (limitación conocida).

---

## 3. Fases propuestas (orden de implementación)

Cada fase: subagentes baratos en paralelo (1 archivo por agente) → compilar → tests → `--bench` fuera de pantalla.

### Fase 1 — Edición rápida (alto valor, bajo riesgo)  ✅ HECHA (2026-11-28)
> Resultado bench 1080p: voltear 6,2 ms · rotar 180° 5,8 ms · copiar 1,1 ms · pegar+confirmar 6,9 ms ·
> difuminar 8 px 12,4 ms · 168 FPS · 173 MB. 47 tests OK. Código: `document/edit_ops.rs`, `document/selection.rs`
> (reselect, feather, select_from_layer, border), `ui/edit_menu.rs`, `viewport.rs` (flip_x/flip_y, zoom_step, grid).
> Atajos: Ctrl+C/X/V (también portapapeles del sistema con `arboard`), Ctrl+Shift+D reseleccionar, Alt+Supr rellenar,
> Ctrl+[ ] / Ctrl+Shift+[ ] orden de capa, F / Shift+F voltear vista, Ctrl+ +/- zoom, Ctrl+1 100 %, Ctrl+' cuadrícula, Tab paneles.
> Pendiente menor: "mostrar solo esta capa" sin marca de verificación en el menú.
Copiar/cortar/pegar (+ portapapeles del sistema), borrar fuera de selección, rellenar selección, brillo→opacidad,
convertir a color de dibujo, voltear H/V y rotar 90/180 (capa/selección), reseleccionar, difuminar borde,
orden de capas, mostrar solo esta, acercar/alejar/200 %, rotar ±15°, **voltear vista**, cuadrícula.
Medir: pegar 1080p < 30 ms, voltear < 20 ms.

### Fase 2 — Corrección tonal y filtros
Diálogos con vista previa en vivo: niveles (histograma), curva tonal (editor de curva con `f_curve.rs`),
balance de color, mapa de degradado, posterizar; desenfoque de movimiento y radial, mosaico, ruido, mediana, nitidez.
Medir: vista previa < 16 ms (proxy), aplicar 1080p < 150 ms.

### Fase 3 — Lienzo y estructura de capas  — carpetas y máscaras ✅ HECHAS (2026-11-29)
> Núcleo: `document/tree.rs` (carpetas, invariante: descendientes contiguos debajo de la carpeta; deshacer por
> metadatos sin copiar píxeles), `document/mask.rs` (alfa = cantidad oculta, disperso), compositor con grupos
> aislados y "Pasar a través", combinar carpeta / visibles / acoplar. UI: árbol con sangría, arrastrar a carpetas,
> miniatura de máscara (clic = editar máscara, Shift+clic = activar), Ctrl+G, Ctrl+Shift+E, pincel revela / borrador oculta.
> Formato .oniri v3 (lee v2). Bench: 540 FPS, composición 0,21 ms, combinar visibles 8,6 ms, 175 MB. 87 tests.
> Lienzo ✅ (2026-11-29): `document/canvas_ops.rs` + `ui/canvas_ui.rs` (Edición › Lienzo): tamaño con ancla 3×3,
> resolución (vecino/bilineal/bicúbico/Lanczos), recortar a selección, rotar 90/180, voltear. Un paso de deshacer.
> Bench: ampliar+deshacer 6,5 ms, rotar 90+deshacer 10,4 ms, resolución ½+deshacer 69 ms. 96 tests.
> Pendiente: capa de referencia en UI, bloqueos extra; la selección se descarta en operaciones de lienzo.
Tamaño de lienzo (ancla 3×3), resolución (remuestreo con `TransformResampleCore`), recortar a selección,
rotar/voltear lienzo, **carpetas**, **máscaras de capa**, combinar visibles / acoplar, selección desde capa,
capa de referencia, color de etiqueta, bloqueo de píxeles/posición.
(Es requisito previo para importar `.clip` con fidelidad: CSP usa carpetas y máscaras en todas partes.)

### Fase 4 — Animación
Insertar/eliminar frame, asignar cel a frame, ir a inicio/fin/anterior/siguiente, ajustes de papel cebolla
(nº antes/después, colores, opacidad), reproducción en bucle/tiempo real, mesa de luz, exportar cels, APNG/WebP animado.

### Fase 5 — Ventana y vista
Menú Ventana funcional (mostrar/ocultar paneles, restablecer), Navegador, Subvista, panel Historial,
juego de colores, guías y reglas (UI para `RulerCore`: recta, simetría, perspectiva), autoguardado + revertir,
guardar como, recientes.

### Fase 6 — `.clip` (ver §4)

---

## 4. Leer y guardar `.clip`

### 4.1 Formato (verificado sobre archivos .clip reales de CSP, hasta 762 capas)
- Contenedor big‑endian: `"CSFCHUNK"` + u64 tamaño + u64 24; chunks `[tipo 8B][u64 len][cuerpo]` en orden
  `CHNKHead`, `CHNKExta`×N (datos externos, id `extrnlid`+32 hex), `CHNKSQLi` (un SQLite completo), `CHNKFoot`.
- SQLite (21–22 tablas; **el esquema varía entre versiones → leer columnas por nombre, tolerar ausentes**):
  `Canvas` (tamaño, dpi, carpeta raíz), `Layer` (≈71–76 columnas), `Mipmap → MipmapInfo → Offscreen`,
  `ExternalChunk` (id → offset absoluto), `TimeLine`, `Track`, `AnimationCutBank`, `CanvasPreview` (PNG),
  `ParamScheme`/`ElemScheme` (el esquema se autodescribe).
- Árbol: `Canvas.CanvasRootFolder` → `LayerFirstChildIndex` (hijo **inferior**) → `LayerNextIndex` … 0.
  Opacidad 0..256, visibilidad `&1`, `LayerFolder&1` = carpeta, `AnimationFolder=1` = carpeta de animación
  (sus hijos son los cels), `LayerComposite` = id de fusión (0 normal, 2 multiplicar, 8 trama, 14 superponer, 30 pass‑through…).
- Píxeles: teselas **256×256**, zlib; descomprimido = 327 680 B = **plano alfa 65 536 B + 256×256 BGRX intercalado**
  (alfa recto). Tesela vacía = registro de 104 B. Tamaño de rejilla y desplazamiento vienen del BLOB `Offscreen.Attribute`,
  **no** del tamaño del lienzo (hay capas más grandes que el lienzo).
- Animación: `Track.LayerUuidWithTrack` = `LayerUuid` sin guiones → carpeta de animación.
  `TrackActionMixer(2)` → chunk externo zlib con XML binario "binc" (FCurve Frame→ImageCelName). Parcialmente descifrado.

### 4.2 Errores del importador web anterior (no copiarlos)
Leía RGB como 3 planos separados (incorrecto: es BGRX intercalado), forzaba capas a negro según `LayerColorTypeIndex`,
calculaba la rejilla con el tamaño del lienzo (perdía filas), ignoraba el modo de fusión, solo leía `TrackActionMixer`
v0100 con heurística, y el **escritor era un esbozo** que CSP no abriría (sin Layer/Mipmap/Offscreen/ExternalChunk).

### 4.3 Plan de lectura (`.clip` → Oniri) — viable, riesgo bajo  ✅ HECHO (2026-11-29)
> Lector propio en `src/io_clip/` (container, binc, mod, tests): mmap + SQLite en memoria (rusqlite bundled) +
> zlib en paralelo (rayon) directo a teselas 64². `csp-format` evaluado y descartado: 7–22 s por archivo vs 0,3–1,9 s,
> monohilo, imágenes completas en RAM. 5 muestras: PSNR 62–87 dB frente a CanvasPreview, 0 bloques fallidos.
> Animación: parser "binc" 0100/0110 (ImageCelName → exposiciones). CLI: `--import-clip <file> [out.json]`.
> Problema abierto: RAM ≈ 1,2–3,9 GB en archivos de 180–730 cels densos → siguiente paso: cels comprimidos en memoria
> (descomprimir solo frame actual ± papel cebolla).
1. **Spike de 1 día con el crate `csp-format`** (MIT, dice leer/escribir con ida‑y‑vuelta byte‑idéntica; requiere Rust ≥1.89,
   tenemos 1.99). Si lee bien los 4 archivos de prueba → usarlo detrás de un módulo `io/clip.rs` propio (fácil de sustituir).
2. Si no: implementación propia (~800 líneas): `rusqlite` (feature `bundled`, `deserialize` desde memoria) + `flate2`.
   - Recorrido de chunks con `memmap2` (archivos de 100–330 MB: no cargarlos a RAM).
   - Decodificar teselas en paralelo con rayon y convertir 256² → 4×4 teselas de 64² de `TiledSurface`
     (las vacías no se asignan → RAM proporcional al dibujo).
   - **Decodificación perezosa por cel**: al abrir, solo el frame actual; el resto en segundo plano (el archivo de 762 capas lo exige).
   - Mapear fusiones CSP → nuestras 28, carpetas → Fase 3, máscaras (`LayerLayerMaskMipmap`, 1 plano) → Fase 3.
   - Animación: parser real de "binc" (estructura nodo/atributos) para exposiciones; si falla, cels en orden numérico de nombre.
3. Validación automática: test que abre los 4 `.clip` locales y compara el render con `CanvasPreview` (PSNR > 30 dB a escala reducida).
   Medir tiempo de apertura y RAM (objetivo: 144 MB/336 capas → frame visible < 1,5 s).

### 4.4 Plan de escritura (Oniri → `.clip`) — viable con riesgo medio
Escribir desde cero es frágil (≈76 columnas por capa, checksum por bloque de algoritmo desconocido, CSP falla en silencio).
Estrategia:
1. **Plantilla**: incluir en `assets/` un `.clip` vacío guardado por CSP (o usar `csp-format::NewCanvas` si funciona).
   Se clonan sus filas de `Layer`/`Mipmap`/`MipmapInfo`/`Offscreen` como prototipo y solo se cambian los campos conocidos.
2. Reglas: `BlockCheckSum = 0` (reportado como "sin verificar"), tesela vacía = 104 B, `MipmapCount` = longitud real de la cadena,
   recalcular todos los `ExternalChunk.Offset` y el offset de `CHNKSQLi` en `CHNKHead`, mantener `ElemScheme.MaxIndex`
   y `sqlite_sequence`, `BlockData` como **BLOB** y `ExternalID` como **TEXT** (si se mezclan, CSP abre capas transparentes),
   regenerar `CanvasPreview` y miniaturas.
3. **Ida y vuelta con un `.clip` importado**: conservar todos los chunks/tablas que Oniri no entiende y reemplazar
   solo los bloques de capas modificadas → máxima compatibilidad (texto, vectores, 3D sobreviven).
4. Exposiciones de animación: escribir el XML "binc" del mixer — **es la parte de mayor riesgo**; primera versión
   puede exportar animación como carpetas de cels con nombres numéricos (CSP permite reasignarlos).
5. **Validación imprescindible con CSP real**: lo harás tú abriendo los archivos generados (yo no abro programas en tu
   escritorio). Además `csp-format::verify::check_clip` como comprobación automática.

### 4.5 Esfuerzo estimado
| Paso | Coste | Riesgo |
|---|---|---|
| Spike `csp-format` | 1 sesión | bajo |
| Lector raster + carpetas + fusiones | 1–2 sesiones | bajo |
| Lector de animación (binc) | 1 sesión | medio |
| Escritor raster (plantilla) | 2 sesiones | medio |
| Escritor de animación | 1–2 sesiones | alto |

---

## 5. Recomendación de orden
1. **Fase 1** (edición rápida) — lo que más se nota al dibujar.
2. **Fase 3** (carpetas + máscaras) — base necesaria para `.clip` fiel.
3. **Fase 6a**: lector `.clip` (con spike de `csp-format` primero).
4. Fase 2, 4, 5 según uso; **Fase 6b** (escritor) al final, con tus pruebas en CSP.

Fuera de alcance (P3): cómic/páginas/viñetas, impresión, CMYK, 3D, material/tienda, colorear con IA de CSP
(Oniri tendrá su propia IA), EPUB/Kindle, timelapse.
