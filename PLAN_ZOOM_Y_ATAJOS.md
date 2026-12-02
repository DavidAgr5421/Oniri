# Zoom, arrastre de la mano y atajos de teclado

Fecha: 2026-12-01. Prioridades: eficiencia, poca RAM, ejecutable pequeño (release 12 234 752 bytes; antes de este
cambio 12 165 120, +69 KB).

## Estudio de CSP (REA 7.0.0 por MCP + cadenas de recursos ya extraídas)
Evidencia VERIFICADA:
- Las bases de atajos del usuario (`Shortcut\default.khc`) están **vacías**: los atajos de fábrica van dentro del
  programa, no se pudieron leer. `DefaultToolModifyKey.tomd` guarda ~55 filas numéricas (entrada → operación → rango)
  sin nombres: solo confirma que el modelo es "tecla/ratón de entrada → operación de salida".
- Textos de CSP: Acercar, Alejar, 100 %, Ajustar a pantalla, Restablecer pantalla, Ajustar al Navegador, barra de
  desplazamiento, "Arrastrar para hacer zoom". Los atajos de teclas modificadoras **y de la rueda y el clic derecho**
  son configurables, y los ajustes propios de una herramienta tienen prioridad sobre los generales.
NO recuperado (decisión propia, no copiada de CSP): lista exacta de pasos de zoom, teclas por defecto, y la
fórmula de velocidad del arrastre de la mano.

## Hallazgo: el arrastre con Espacio se aplicaba dos veces
`handle_navigation` (viewport.rs) y `canvas_input` (main.rs) sumaban `drag_delta` con Espacio pulsado: el doble de
velocidad. La herramienta Mano solo lo hacía una vez. Ahora hay un único punto (`ViewportState::pan_by`).

## Qué hay ahora
- **Zoom:** pasos 6,25 · 8,3 · 12,5 · 16,7 · 25 · 33 · 50 · 67 · 100 · 150 · 200 · 300 · 400 · 600 · 800 · 1200 · 1600 ·
  2400 · 3200 · 4800 · 6400 % (`ZOOM_STEPS`; siempre pasa por 100 %). Ctrl++ / Ctrl+= / Ctrl+- avanzan un paso; la rueda
  es exponencial y sigue al cursor (×1,15 por muesca, ajustable); Espacio+Ctrl+arrastre = zoom anclado al punto de
  pulsación; el porcentaje de la barra inferior abre la lista de pasos. La rueda ya no hace zoom con el puntero sobre
  un panel lateral.
- **Mano:** el desplazamiento se multiplica por `(1/zoom)^k` desde 100 % (k = 0,5 por defecto, mínimo 8 %): a 400 %
  la vista se mueve la mitad, a 1600 % un cuarto. Ajustable de 0 % (sin atenuar) a 100 %. Vale para Espacio, botón
  central y herramienta Mano. Por debajo de 100 % sigue al cursor.
- **Atajos:** `src/shortcuts.rs` es el registro único (53 acciones, 2 asignaciones por acción, sin duplicados,
  teclas reservadas Esc y Ctrl+C/X/V). `ui/actions.rs` las ejecuta; los menús y ayudas muestran la tecla vigente.
  Edición › "Atajos de teclado y navegación…" (modal; Aceptar guarda, Cancelar restaura; clic = reasignar, clic
  derecho = quitar, ↺ = restablecer). Archivo: `%APPDATA%\Oniri\controls.json`, solo lo que cambió.
- Consume las teclas de más a menos específico (Ctrl+Mayús+S antes que Ctrl+S) y sin reservas por frame.

## Conjuntos de atajos (como en CSP) — 2026-12-02
- En la misma ventana: elegir conjunto, **Guardar como nuevo**, **Renombrar**, **Eliminar** (pide segundo clic),
  **Importar…** y **Exportar…** (`.oniriatajos`). "Predeterminado" son los de fábrica.
- Un archivo por conjunto en `%APPDATA%\Oniri\atajos\*.json` (máx. 64; solo lo que difiere de fábrica);
  `controls.json` guarda los ajustes en uso y el nombre del conjunto. Nada se mantiene en memoria.
- Aceptar actualiza el conjunto en uso; cambiar de conjunto guarda lo editado en el que se deja. Crear, renombrar,
  eliminar e importar son inmediatos (Cancelar no los deshace, pero restaura las teclas del conjunto de partida).
- Release: 12 276 224 bytes (+41 KB).

## Se queda fijo (no editable)
Esc, Intro, Ctrl+C/X/V, corchetes de tamaño (Difuminar, Licuar), flechas de una transformación, Ctrl+Mayús+1
(ajustar a regla). Siguen en el código de cada herramienta; migrarlos es una fase aparte.

## Pendiente de comprobar en pantalla
- [ ] La sensación del arrastre a 400 % / 1600 % (¿hace falta más o menos atenuación? el control está en la ventana).
- [ ] Zoom con rueda y Ctrl+Espacio+arrastre con ratón y con lápiz.
- [ ] La ventana de atajos: capturar teclas, buscar, restablecer; con teclado no inglés (Plus/Equals/Quote).
- [ ] Teclas con foco en un campo de texto (solo zoom, F3, cuadrícula y apariencia funcionan ahí, como antes).
