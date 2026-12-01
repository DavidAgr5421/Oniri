# Formas de punta y texturas: estudio de CSP y plan para Oniri

Fecha: 2026-11-30. CSP 5.1.5 instalado.

## Método y alcance
- Fuente principal: base de datos de fábrica `Settings\PAINT\Tool\english\EditImageTool.todb`
  (SQLite, copia de solo lectura): 203 subherramientas, 144 con pincel.
- REA 7.0.0 + Ghidra 12.2: inventario de `iswCoreTG.dll`. Una búsqueda de cadenas no halló en ella
  ningún parámetro de pincel (los nombres aparecen en `CLIPStudioPaint.exe`); lo que dicen `docs/csp_*.md`
  sobre esa DLL no queda respaldado. No se descompiló el motor de CSP.
- No se copian imágenes, texturas ni código de CSP: las puntas y texturas de Oniri son procedurales propias.

## Cómo define CSP una punta (confirmado en la base de datos)
Cada sello es un círculo **o** una imagen, con estos parámetros: grosor (y eje del grosor), ángulo,
fuente del ángulo y aleatoriedad, dureza, intervalo, cinta, espray, pincel doble, borde acuoso y
textura de papel (modo, escala, densidad, "aplicar al trazo").

De 144: 75 usan imagen, 26 textura, 22 espray, 18 cinta, 13 pincel doble.

| Subherramienta | Punta en CSP | Oniri antes |
|---|---|---|
| Calligraphy | círculo, grosor 18 %, 60° (elipse) | rectángulo 28 %, 45° |
| Flat marker | círculo, 30 %, 90° | rectángulo 30 %, 90° |
| Felt pen | círculo, 80 %, 90° | igual |
| Textured pen | círculo, 60 %, dureza 60 | imagen "borde áspero" |
| Real G-pen | imagen, 85 % | círculo 85 % |
| Flat watercolor | imagen, 45 % | círculo 45 % |
| Brush pen | imagen | círculo |
| Gouache / Dry / Thin | imagen, 45°/45°/63° + textura | círculo o cerdas |
| Oil / Thick oil | imagen, 115°/70° + textura | círculo / cerdas |
| Kneaded eraser | imagen + textura | gaussiana |
| Lápiz, carboncillo, tiza, crayón, pastel | imagen + textura al trazo | imagen propia (correcto) |

Sin verificar: significado de los códigos de fuente de ángulo y de modo de textura (son enteros sin
nombre); sentido del ángulo y eje del grosor en pantalla.

## Por qué en Oniri "todo es un círculo"
El cursor (`brush_outline`) solo dibuja rectángulo o elipse: una punta de imagen se ve como círculo.
Además varios presets que en CSP usan imagen pintan con círculo.

## Plan
| Fase | Cambio | Coste |
|---|---|---|
| 1 | Cursor con la silueta real de cada punta de imagen, calculada una vez y cacheada como polígonos | KB; sin coste al pintar |
| 2 | Imágenes de punta generadas solo cuando se usan (antes se generaban todas) | menos RAM (16 KB por punta) |
| 3 | Puntas propias nuevas: pincel plano, gouache, óleo, pincel-pluma, goma moldeable | 16 KB cada una en uso |
| 4 | Ajustar presets a la tabla | — |
| 5 | Modos de textura propios (multiplicar, restar, relieve) | tabla de 256 valores; sin RAM extra por documento |

## Estado (2026-11-30)
Fases 1 a 5 implementadas. 28 + 217 tests pasan (1 ignorado). Hoja de muestra revisada para los 14 pinceles
cambiados; después se corrigieron la acuarela plana (girada 90°) y el intervalo de la caligrafía, que no se
volvieron a renderizar. Bench release 1080p: 343 FPS, trazo 0,061 ms/evento, 116 MB (no usa las puntas
nuevas y no hay medida anterior en este equipo, así que no sirve de comparación).

Pendiente:
- Mechones visibles en el trazo del óleo; revisar en pantalla marcador plano, rotulador y gouache.
- Probar con lápiz (presión).
- El cursor no gira con la dirección del trazo (muestra el ángulo base) y usa solo la primera punta de las que alternan.
- Sin cambios: herramienta Difuminar, puntas de varias subherramientas de decoración y airbrush, modos de textura
  de CSP (sus códigos no se identificaron).

## REA
`.mcp.json` en la raíz (excluido de git en `.git/info/exclude`; rutas de este equipo). Carga al reiniciar la sesión.

## Comparación en pantalla con CSP 5.1.5 (2026-11-30, con ratón)
Regla observada: en las puntas geométricas, el ángulo de CSP gira en sentido horario desde la vertical
(grosor horizontal), así que en Oniri se suma 90°. Se confirmó con caligrafía (60° → -30°) y marcador plano (90° → 0°).

| Pincel | Observado en CSP | Ajuste | Visto en Oniri |
|---|---|---|---|
| Caligrafía | elipse "/" a 30° | -30° | coincide (cuatro direcciones y sello) |
| Marcador plano / rotulador | plano: elipse horizontal | 0° (rotulador por la misma regla, sin observar) | no revisado |
| Acuarela plana | punta vertical fija, no sigue el trazo | 90°, grosor 22 %, sin seguimiento | muy parecido |
| Pincel-pluma | gota "\" fija (su cursor en CSP es un círculo) | -135°, grosor 60 % | muy parecido |
| Óleo | sello "\" ~70°, trazo con mechones | 70°, grosor 65 % | forma parecida; los mechones casi no se ven |
| Óleo grueso | sello estrecho "\" ~70° | 70°, grosor 40 % | coincide |
| Gouache y gouache seco | casi isótropo | 45° | no revisado |

Los ángulos de las puntas de imagen se estimaron a ojo. Esto sustituye la elección de ángulos anotada arriba.
