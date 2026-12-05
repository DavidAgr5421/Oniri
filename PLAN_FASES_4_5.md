# Traspaso: fases 4 (papel cebolla) y 5 (interpolación)

Fecha: 2026-12-04 · Rama: `feat/nuevo-archivo` · Base: commit `33d8bc8`

Documento para el agente que continúe en otra sesión. El plan general está en
[PLAN_ANIMACION.md](PLAN_ANIMACION.md). Las líneas citadas corresponden a `33d8bc8`; confírmalas
con CodeGraph antes de editar.

## 0. Antes de empezar

**Reglas del usuario**
- Usar CodeGraph (`codegraph_explore`) antes de grep o lectura, y Engram (proyecto `oniri`).
  Tema de avance: `architecture/animation-progress`.
- Trabajar como orquestador: subagentes para estudiar y para programar.
- Commit y push solo cuando lo pida. **Nunca poner a Claude como coautor ni añadir firmas** en
  commits ni PRs.
- Responder en el idioma en que escriba el usuario.

**Reglas técnicas**
- Textos de UI y comentarios en español.
- Hay archivos LF y CRLF mezclados: conservar el de cada uno. No usar `sed -i` de Git Bash.
- No hay Python; sí Node.
- La fuente de egui no trae glifos como ▦ o ≡ (salen como cuadros): pintarlos.
- Capturas: modo `--bench [segundos] [salida.json]`, que guarda un PNG interno.
- Un solo agente escritor a la vez sobre el árbol. Comprobar que no haya otra sesión editando.
- No incluir en commits `dist/`, `node_modules/` ni `src-tauri/` (sin seguimiento).

**Verificación**
```powershell
cargo test --workspace
```
```powershell
cargo build --release -p oniri-desktop
```
Referencia: ver la sección 6.

## 1. Estado actual (fases 0 a 3 hechas)

| Pieza | Dónde |
|---|---|
| Hoja de exposición, cel automático, ajustes (`animation.json`) | `document/anim.rs` |
| Mover, copiar, insertar y portapapeles de frames | `document/anim_move.rs` (+ `anim_move_tests.rs`) |
| Línea de tiempo | `ui/timeline/{mod,header,grid,menu,select,commands}.rs` (+ `gesture_tests.rs`) |
| Rangos de reproducción y exportación (`Ranges`), frames desde -240 | `document/`, `io.rs` |
| Versiones de `.oniri` | `io.rs`: 3 base, 4 pre-roll, 5 rangos |

- Modelo: capa con `animated = true`, `cels: BTreeMap<u32, Cel>` y
  `exposure: BTreeMap<i32, Option<u32>>` (struct `Layer`, `document/mod.rs:451`).
- Los cels pueden estar comprimidos. Todo lo que vaya a leer uno debe estar en
  `required_cels` (`document/cel.rs:257`) o descomprimirlo.
- Un gesto del usuario equivale a un solo paso de deshacer.

## 2. Fase 4: papel cebolla (tamaño S/M)

### Hoy
- `OnionSkin { enabled, opacity, prev_tint, next_tint }` (`document/mod.rs:738`). Por defecto:
  activado, 0.35, rosa `[236,132,170]` y azul `[129,170,240]`.
- Muestra **un** cel anterior y **uno** siguiente, **solo de la capa activa**
  (`composite_dirty`, `document/mod.rs:1022`; `Layer::neighbor_cels`, `document/anim.rs:364`).
- Se pinta en `draw_onion` / `overlay_onion` (`document/mod.rs:2161` y siguientes); en modos gris
  y mono se superpone después de convertir.
- La UI solo permite activar o desactivar (atajo `O`, botón del encabezado, menú Animación).
- La exportación lo desactiva (`io.rs:364`).

### Objetivo
1. Cantidad anterior y posterior independiente (0 a 5; por defecto 1 y 1), contada en
   **dibujos distintos**, no en frames.
2. Tintes anterior y posterior editables; modo color, medio color o monocromo.
3. Opacidad base y caída por paso.
4. Corchetes arrastrables en la regla que fijan las cantidades y siguen al cabezal. Con Ctrl se
   mueven los dos lados. No deben chocar con los tiradores de rango de la fase 2.
5. Activación por pista, con Alt+clic para dejar solo una. Las capas bloqueadas no se muestran
   (comportamiento de Animate); dejarlo como opción.
6. Opción «solo claves».
7. Ventana pequeña de ajustes desde el botón de papel cebolla.
8. Persistir los ajustes junto a los de cel automático (`animation.json`).

### Cómo
- Sustituir `neighbor_cels` por una función que devuelva N anteriores y N siguientes, sin
  repetir el cel actual ni cels enlazados. Corregir de paso el desbordamiento de `frame + 1`
  cuando `frame == i32::MAX`.
- Ampliar `required_cels` con todos los vecinos visibles; vigilar el presupuesto de cels.
- Cambiar `RowEnv.onion` para llevar una opacidad por entrada.
- Pintar de lo más lejano a lo más cercano.

### Pruebas
Cantidades y huecos, cels enlazados repetidos, frames negativos, extremos de `i32`, cels
comprimidos, varias pistas, exportación sin papel cebolla, corchetes con eventos simulados de egui
(como en `ui/timeline/gesture_tests.rs`).

Después (fuera de esta fase): mesa de luz.

## 3. Fase 5: interpolación (tamaño L, en tres entregas)

No existe hoy ningún concepto de clave, transformación por capa ni interpolación.

### Modelo propuesto: `document/motion.rs`
```rust
pub struct MotionKey {
    pub pos: [f32; 2],
    pub scale: [f32; 2],
    pub rot: f32,        // radianes, sin normalizar (permite vueltas completas)
    pub anchor: [f32; 2],
    pub opacity: f32,    // multiplica la opacidad de la capa
    pub ease: Ease,      // curva del tramo que EMPIEZA en esta clave
}
pub enum Ease { Hold, Linear, Smooth, /* 5c: preajustes y Bezier */ }
// En Layer:
pub motion: BTreeMap<i32, MotionKey>,
```
- `eval(frame)` es pura. Antes de la primera clave y después de la última se mantiene el valor
  extremo. Sin claves, identidad.
- Un solo sistema de claves cubre las claves de CSP y las interpolaciones clásica y de
  movimiento de Flash. No exige convertir nada en símbolo.
- Las claves van en la pista y son **independientes de los cels**: mover cels no las mueve;
  insertar o quitar frames sí las desplaza. (Propuesta; confirmar con el usuario si duda.)

### 5a. Modelo y opacidad
- `HistoryEntry::Motion` (enum en `document/mod.rs:605`) y su cálculo de memoria.
- Guardado: `.oniri` v6, escrito solo si hay claves; campos con `serde(default)`.
- Conservar o transformar las claves en: duplicar capa, combinar capas (hornear o rechazar,
  nunca perderlas en silencio), cambio de tamaño y rotación del lienzo, árbol de carpetas.
- Insertar y quitar frames (`anim_move.rs`) desplaza las claves.
- Fila de claves en la línea de tiempo: añadir, arrastrar, Alt para copiar, borrar, elegir
  Hold / Linear / Smooth, también en varias a la vez.
- La opacidad es barata: se multiplica en el compositor.

### 5b. Transformación
- Pasada previa en el compositor que genere la superficie evaluada de cada capa transformada,
  tanto en `composite_dirty` como en `render_plan` (`document/mod.rs:1022` y `1061`).
- Remuestreador: `TransformResampleCore::resample_affine` y `compute_inverse_transform_matrix`
  (`crates/oniri-brush-core/src/resample.rs`); ejemplo de uso con el medio píxel en
  `commit_transform` (`document/transform.rs:144`). Es escalar y trabaja sobre un búfer plano:
  limitarlo al rectángulo afectado y paralelizar con rayon. Revisar halos con alfa no
  premultiplicado.
- Remuestrear **siempre desde el cel original**. Caché por (capa, cel, transformación).
- Controles en el lienzo reutilizando la matemática de `ui/tool_transform.rs`, en un
  `ui/tool_motion.rs` nuevo.
- Auto clave: apagada por defecto y bien visible cuando está encendida. Apagada, transformar una
  pista animada entre claves debe preguntar o desplazar la pista entera; nunca perder el cambio.
- Dibujar sobre una capa transformada: llevar el lápiz por la transformación inversa.
- Todo lector de `surface(frame)` debe ver lo mismo: referencia de relleno, copiar, levantar
  para transformar, selección desde capa, miniaturas, papel cebolla.
- Definir reglas para máscaras y para carpetas transformadas antes de programar.
- Medir con un lienzo 4K; si no llega, vista previa a menor resolución durante la reproducción.

### 5c. Sensación
- Preajustes de aceleración, editor de curva Bezier cúbica y tramos de interpolación coloreados.

### Pruebas
Evaluación en todos los extremos y con frames negativos, deshacer y rehacer exactos,
ida y vuelta de guardado y carga de v3 a v6, exportación PNG y GIF igual que el lienzo,
identidad sin claves (sin diferencia de píxeles con hoy), cels comprimidos.

### Fuera de la fase 5
Trayectorias de movimiento y cámara 2D (fase 6); vectores, interpolación de formas y símbolos
(fase 7, con estudio propio: Oniri no guarda hoy datos vectoriales).

## 4. Orden y reparto sugeridos

1. Fase 4 con un solo agente escritor.
2. 5a, revisión de solo lectura, 5b, revisión, 5c.
3. Tras cada escritor: tests, compilación, captura con `--bench` y nota en Engram.

Una revisión de solo lectura tras la fase 3 encontró seis fallos que las pruebas no veían:
conviene repetirla en 5a y 5b.

## 5. Pendientes y problemas conocidos

**Sin probar a mano:** arrastre de paneles y ventanas flotantes, diálogos de espacios de
trabajo, controles de cel automático, tiradores de rango y menú «Salida», arrastre y selección de
frames (incluido Alt al soltar en Windows), F5, F6 y F7.

**Decisiones del usuario pendientes:** si pegar una imagen en una capa animada debe crear un cel.

**Leídos en el código, sin corregir**
- `merge_down` ignora `clip_below` de la capa superior.
- `merge_down` conserva opacidad, fusión y visibilidad de la capa inferior; si no son neutras,
  el resultado puede cambiar.
- Combinar sobre una capa de texto parece conservar `TextData`; volver a editar el texto podría
  borrar lo combinado.
- `neighbor_cels` desborda en `i32::MAX` (se corrige en la fase 4).

**Limitaciones de la fase 3:** dos exposiciones contiguas del mismo cel se funden en un tramo; no
hay pegado en modo inserción; las entradas antiguas «Copiar/Pegar/Duplicar cel» conviven con las
nuevas de frames.

**Comportamiento a recordar:** el cel automático dura por defecto «hasta el siguiente»; los
`.clip` importados reproducen de 1 al final y dejan el pre-roll visible a la izquierda.

## 6. Última verificación

2026-12-04, sobre el código de `33d8bc8`, `cargo test --workspace`: `oniri-desktop` 406 pasados y 1 ignorado; `oniri-brush-core` 28 pasados. El ejecutable de release **no** se ha reconstruido desde las últimas correcciones.
