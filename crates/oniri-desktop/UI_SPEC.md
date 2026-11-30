# Especificación de UI — Oniri Desktop (egui)

Referencia: la app web de Oniri (`styles.css`, `src/tools/toolsView.ts`, `src/layers/layersView.ts`,
`src/animation/timelineView.ts`, `src/ui/defaultMenuConfig.ts`). Se conserva **la estructura y las
medidas** de la web y se cambia la paleta: el azul `#007acc` pasa a morado pastel y el cian
`#00e5ff` a azul pastel. Estilo más minimalista: menos bordes, sin sombras pesadas.

Colores: usar siempre las constantes de `theme::palette` (`pal::*`), nunca hex sueltos.

| Web | Oniri (`pal::`) |
|---|---|
| fondo app #181818 | `BG_DEEP` |
| riel #181818 | `BG_RAIL` |
| dock #161616 | `BG_DOCK` |
| cabecera de sección #1c1c1c | `BG_SECTION_HEADER` |
| lista #181818 | `BG_LIST` |
| fila #1e1e1e / carpeta #222 | `BG_ROW` / `BG_ROW_FOLDER` |
| fila de controles #232323 | `BG_CONTROL_ROW` |
| input #1a1a1a | `BG_INPUT` |
| botón #282828 / hover #363636 | `BG_WIDGET` / `BG_HOVER` |
| borde #383838 | `BORDER` |
| activo #007acc / borde #0098ff | `ACTIVE_FILL` / `ACTIVE_BORDER` |
| cian #00e5ff (valores, contador) | `HIGHLIGHT` |
| texto #e0e0e0 / #999 | `TEXT` / `TEXT_DIM` |
| cabezal #ff3b30 | `PLAYHEAD` |
| keyframe #ffd43b | `KEYFRAME` |
| cel #2a3a4c / borde #486581 | `CEL` / `CEL_BORDER` |
| cel activo #18527a / #0099ff | `CEL_ACTIVE` / `CEL_ACTIVE_BORDER` |
| punto de cel #62b0e8 | `CEL_DOT` |
| grilla #161616 / regla #202020 | `TIMELINE_GRID` / `RULER` |
| carpeta #e5a93c | `FOLDER` |
| marca de recorte #f06292 | `CLIP_MARK` |
| candado #fbbf24 / alfa #60a5fa | `LOCK_BADGE` / `ALPHA_LOCK_BADGE` |
| peligro | `DANGER` |

Tipografía: cabecera de sección 11 px MAYÚSCULAS `TEXT_DIM` con icono 13 px; etiquetas 11 px
`TEXT_DIM`; valores 11 px monoespaciada `TEXT` (o `HIGHLIGHT` si son editables); filas 11.5 px.

## Disposición (orden de paneles en `update`)

```
┌ menú 26px ─────────────────────────────────────────────────────────────┐
│ barra de comandos 30px (entre los docks)                               │
├──┬────────────┬───────────────────────────────────────────┬────────────┤
│R │ Dock izq.  │                Lienzo                     │  Capas     │
│i │ 250 px     │                                           │  250 px    │
│e │ (subherr., │                                           │            │
│l │  propiedad,├───────────────────────────────────────────┤            │
│48│  color)    │ Línea de tiempo 190 px (entre los docks)  │            │
├──┴────────────┴───────────────────────────────────────────┴────────────┤
│ barra de estado                                                        │
└────────────────────────────────────────────────────────────────────────┘
```

## Riel de herramientas (48 px) — `ui/rail.rs`
Botones 36×38, radio 5, icono 20 px y letra del atajo debajo (8 px `TEXT_DIM`). Hover `BG_HOVER`;
activo `ACTIVE_FILL` + borde `ACTIVE_BORDER`. Orden: Mover (V) · Selección (M) · Pluma (P) ·
Pincel (B) · Decoración (D) · Borrador (E) · Cuentagotas (I) · Relleno (G) · Figura (U) ·
Hueso (J) · Mano (H) · Rotar (R) — separador 28×1 — Deshacer, Rehacer — espacio — widget de
color (principal 22×22 arriba-izq., secundario abajo-der., botón de intercambio, activo con
borde `ACTIVE_BORDER`) — botón para plegar el dock. Herramientas aún no implementadas: visibles
pero deshabilitadas con tooltip "Próximamente".

## Menú (26 px) y barra de comandos (30 px) — `ui/menubar.rs`
Menús: Archivo, Edición, Animación, Capa, Selección, Ver, Regla, Filtro, Ventana, Ayuda (items en
el informe del diseño web; los no implementados, deshabilitados). Atajos alineados a la derecha
en `TEXT_DIM`. Barra de comandos: logo onigiri + "oniri", Deshacer, Rehacer | Borrar | Ajustar
vista, Zoom 100% | Métricas (F3).

## Dock izquierdo (250 px, redimensionable 200–500) — `ui/dock.rs`, `ui/color.rs`
Tres secciones con cabecera 28 px (`BG_SECTION_HEADER`, icono + MAYÚSCULAS + botones a la derecha):
1. **Subherramientas** (alto 140, 70–400): pestañas de grupo (Todas, Plumilla, Lápiz, Aerógrafo,
   Borrador) y filas: nombre + insignia de tamaño (mono 9.5 px sobre fondo oscuro, radio 3).
   Fila activa `ACTIVE_FILL` con borde `ACTIVE_BORDER`.
2. **Propiedad de herramienta**: tira de vista previa del trazo (pintada con el motor real), Tamaño
   (1–200 px, chips rápidos 3 5 8 12 18 28 45 70), Opacidad, Densidad (flujo), Dureza (5 puntos:
   0.1 0.35 0.6 0.8 1.0), Estabilización, Tamaño por presión, Opacidad por presión. Cada fila:
   etiqueta a la izquierda, valor a la derecha (clic = editar), slider debajo.
3. **Color**: pestañas Círculo / RGB / Muestras; rueda HSV con cuadrado S/V interior; entrada hex;
   colores recientes; muestras de paleta pastel por defecto.

## Capas (250 px) — `ui/layers.rs`
Pestaña "Capas" con borde superior 2 px `ACTIVE_BORDER`. Fila de controles (`BG_CONTROL_ROW`):
combo de modo de fusión + slider de opacidad 64 px + "100%". Barra de acciones (iconos 22×22):
recortar, bloquear alfa, bloquear capa, referencia, borrador | nueva raster, nueva animación,
duplicar, combinar abajo, borrar contenido, eliminar, subir, bajar. Filas de 34 px: ojo, miniatura
36×22 (borde `BORDER`, activa borde `TEXT`), marca de recorte 4×22 `CLIP_MARK`, nombre 11 px
(doble clic = renombrar), insignias (candado, alfa, referencia). Fila activa `ACTIVE_FILL`.

## Línea de tiempo (190 px, 90–600) — `ui/timeline.rs`
Cabecera 38 px: Primer frame, Anterior, Reproducir (32×26), Siguiente, Último, Bucle, contador
"actual / total" (mono 12 px `HIGHLIGHT` sobre `BG_INPUT`), | papel cebolla | zoom (celda 10–64 px,
24 por defecto) | fps. Columna de pistas 180 px: esquina 28 px, filas 38 px por capa animada
(ojo, nombre, insignia "Nc" con número de cels); fila seleccionada con barra izquierda 3 px
`ACTIVE_BORDER`. Regla 28 px (`RULER`): etiqueta cada 5 frames. Celdas con dibujo: bloque `CEL`
(radio 3, punto `CEL_DOT`, número del frame); activo `CEL_ACTIVE`. Cabezal 2 px `PLAYHEAD` con
tapa en la regla. Virtualizar: pintar solo columnas visibles.
