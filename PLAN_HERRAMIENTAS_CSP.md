# Oniri — Herramientas de CSP que faltan: lista y plan

Fecha: 2026-11-29. Fuente: base de datos de herramientas de CSP (`Settings\PAINT\Tool\english\EditImageTool.todb`,
254 nodos, parámetros de fábrica de cada subherramienta) + tablas de cadenas. REA no está instalado (requiere
Node ≥24.22.1, JDK nuevo y Ghidra 12.2); la base de datos da los parámetros reales de cada herramienta.
Volcados completos (local, no en el repo): `scratchpad\tools_study\{tree.txt, subtools_params.txt, compact2.txt}`.
**No copiar mapas de bits de CSP** (puntas, texturas, degradados): son materiales con licencia de Celsys → generar los nuestros.

## 1. Lista de herramientas que faltan

| Grupo CSP | Falta en Oniri | Prio | Tamaño |
|---|---|---|---|
| **Motor de pincel** (base de todo) | curvas de efecto (presión/inclinación/velocidad/aleatorio) por parámetro, punta de imagen, textura de papel, mezcla de color, pincel doble, borde acuoso, variación de tono, modo de fusión por trazo, espray, cinta | P1 | L |
| **Lápiz/boceto** | Portaminas, Carboncillo, Crayón, Pastel, Tiza (Lápiz parcial) | P1 | preset |
| **Pluma** | G-pen real, Plumilla, Pluma de nabo, Pluma áspera, Rotulador, Punto, Marcador plano (Milli/Textura parciales) | P1 | preset |
| **Acuarela** | Acuarela redonda/plana, Difuminado suave, Lavado húmedo/áspero, Salpicadura, Pincel aguado, Pincel‑pluma, Tinta seca/aguada/manchada | P1 | preset |
| **Pintura gruesa** | Pincel de mezcla, Gouache (normal/seco/fino), Óleo, Óleo grueso, Puntillismo, Mezclador gouache, Pintar y aplicar | P1 | preset |
| **Aerógrafo** | Espray, Gotas, Ruido, Espray corrido (Suave parcial) | P1 | preset |
| **Difuminar** | Difuminar, Desenfocar, Dedo, Mezclador pictórico, Mezclador húmedo, Mezclador texturizado, **Tampón de clonar** | P1 | M |
| **Licuar** | Empujar/expandir/contraer/girar + **Transformación de malla** | P1 | L |
| **Degradado** | Frente→transparente, frente→fondo, rayas, cielo/atardecer/arcoíris…, borrar con degradado; lineal/radial, repetir, tramado | P1 | M |
| **Reglas** | Simetría, Perspectiva (1/2/3 puntos), Lineal, Líneas de velocidad/concentración (motor `RulerCore` ya existe) | P1 | M |
| **Goma** | Goma maleable, Goma multicapa | P2 | S |
| **Selección** | Pluma de selección, Borrar selección, Lazo magnético, Encoger selección | P2 | S |
| **Relleno** | Encerrar y rellenar, Relleno con lazo, Pluma de huecos (motor existe) | P2 | S‑M |
| **Figura** | Curva, Curva continua, Bézier, rectángulo redondeado, polígono regular | P2 | S‑M |
| **Operación** | Seleccionar capa (clic en el dibujo), cuentagotas "desde la capa" | P2 | S |
| **Texto** | Texto, Texto circular (capa de texto) | P2 | L |
| **Corregir línea (raster)** | Quitar polvo, Rellenar restos | P3 | S |
| **Decoración** | 73 pinceles de imagen (efectos, fondos, ropa, tramas, líneas) — gratis cuando exista punta de imagen | P3 | M |
| **Líneas de efecto** | Destello, Concentración, Velocidad (generador) | P3 | M |
| **Degradado libre** | sombreado por contorno | P3 | M |

Omitidas: herramientas vectoriales (corregir línea vectorial, goma vectorial), objeto/3D, globos y viñetas de cómic, tienda de materiales.

## 2. Plan de implementación por lotes (subagentes en paralelo, archivos disjuntos)

| Lote | Alcance | Archivos | Depende de | Ola |
|---|---|---|---|---|
| **0+A Motor de pincel** | `BrushParams` + `Effector` (curvas presión/inclinación/velocidad/aleatorio), punta de imagen generada, espaciado CSP, textura de papel, borde acuoso, variación de tono, modo de fusión por trazo, espray, cinta; conserva los presets actuales | `brush.rs`, nuevo `brush_engine/`, brush‑core `lib.rs`/`color_blend.rs` | — | 1 |
| **D Licuar + malla** | Campo de desplazamiento (empujar, expandir, contraer, girar), confirmar al soltar; transformación de malla en Ctrl+T | nuevo `ui/tool_liquify.rs`, `document/liquify.rs`, `tool_transform.rs` | — | 1 |
| **E Degradado** | Paradas de color, editor, lineal/radial, repetir/reflejar, tramado, borrar con degradado, presets propios | nuevo `ui/tool_gradient.rs`, `document/gradient.rs` | — | 1 |
| **F Reglas** | Simetría, perspectiva, lineal, velocidad; superposición, edición de manejadores, anclaje del trazo | nuevo `ui/tool_ruler.rs`, `document/ruler.rs` | gancho pequeño en el trazo | 1 |
| **G Selección y relleno** | Pluma/borrar selección, relleno con lazo, encerrar y rellenar, pluma de huecos, quitar polvo | `tool_select.rs`, nuevo `ui/tool_fill_extra.rs` | — | 1 |
| **H Figuras** | Curva, curva continua, Bézier, esquinas redondeadas, polígono regular, rotar figura | `tool_shape.rs` | — | 1 |
| **B Mezcla y difuminar** | Mezcla de color (perceptual), difuminar, desenfocar, dedo, tampón de clonar | nuevo `ui/tool_blend.rs`, `brush_engine/mix.rs` | 0+A | 2 |
| **C Presets** | Todos los presets de lápiz, pluma, acuarela, pintura gruesa, aerógrafo, gomas, con valores de la BD; paneles de efecto/textura/pincel doble en el dock | nuevo `presets.rs`, `dock.rs` | 0+A, B | 3 |
| **I Decoración y líneas de efecto** | Puntas de imagen propias, pinceles de línea (cinta), generador de líneas de efecto | nuevo `ui/tool_decoration.rs` | 0+A | 3 |
| **J Texto** | Capa de texto, fuentes, texto circular | nuevo `ui/tool_text.rs`, `document/text.rs` | — | 3 |

Reglas para todos los lotes: cambios mínimos y aditivos en archivos compartidos (`main.rs` ToolMode/despacho,
`ui/rail.rs`, `ui/mod.rs`, `dock.rs`); mantener el crate compilando en todo momento; cada agente compila en su propio
`CARGO_TARGET_DIR`; tests por herramienta; medir con `--bench` fuera de pantalla.

## 3. Estado (2026-11-30)

Todas las olas implementadas; 198 tests OK; bench 1080p: 489 FPS, trazo 0,036 ms/evento, 183 MB.

| Lote | Estado | Código |
|---|---|---|
| 0+A Motor de pincel | ✅ 30 presets (Pluma, Lápiz, Acuarela, Tinta, Aerógrafo, Goma), curvas de efecto, puntas/texturas procedurales, opacidad por trazo, borde acuoso, espray, pincel doble | `brush_engine/`, `ui/brush_props.rs` |
| B Mezcla + Difuminar | ✅ mezcla OkLab, 7 presets "Pintura gruesa", difuminar/desenfocar/dedo/mezcladores/tampón | `brush_engine/mix.rs`, `ui/tool_blend.rs` |
| D Licuar + malla | ✅ 8 modos (0,77 ms/paso), Malla/Distorsionar/Sesgar | `document/liquify.rs`, `ui/tool_liquify.rs`, `tool_transform.rs` |
| E Degradado | ✅ lineal/radial/elíptico, editor de paradas, 9,3 ms 1080p | `document/gradient.rs`, `ui/tool_gradient.rs` |
| F Reglas | ✅ lineal, simetría, perspectiva 1/2/3, paralelas, radiales, círculo | `document/ruler.rs`, `ui/tool_ruler.rs` |
| G+H Selección/relleno/figuras | ✅ pluma de selección, encerrar y rellenar, relleno con lazo, rellenar restante, quitar polvo, curva/curva continua/Bézier | `document/fill_extra.rs`, `tool_select.rs`, `tool_shape.rs` |
| I Decoración | ✅ 35 presets, 28 puntas de patrón, pinceles de cinta, líneas de efecto | `brush_engine/decoration.rs`, `document/effect_lines.rs`, `ui/tool_decoration.rs` |
| J Texto | ✅ capas de texto, fuentes del sistema, vertical, circular | `document/text.rs`, `ui/tool_text.rs` |

Pendientes conocidos: inclinación del lápiz (egui no la expone), reglas no se guardan en .oniri, degradado manga,
lazo magnético, mezcladores 0,67–0,83 ms/evento (objetivo 0,5), texto se desincroniza tras transformar/licuar,
puntas de decoración solo monocolor, nada probado aún a mano en la ventana real.
