# Conectar Oniri con una IA: diseño

Fecha: 2026-11-30. Estado: **diseño, nada implementado**. Parte del enfoque de `PLAN_FUNCIONALIDADES_RUST.md`:
la IA dibuja con trazos reales, y el resultado queda editable y en el historial.

## 1. Principios
- **La IA no vive dentro de Oniri.** Sin modelos, sin entorno de ejecución asíncrono, sin red externa. Oniri solo ofrece órdenes.
- **Apagado no cuesta nada:** sin hilo ni búferes hasta que el usuario lo active.
- **El trabajo pesado de píxeles lo hace Oniri; la IA decide.** Un modelo de lenguaje es impreciso dando miles de coordenadas.
- **El usuario manda:** todo se ve, se pausa y se deshace.

## 2. Arquitectura
```
Cliente de IA (Claude u otro)
   │ MCP (stdio)
oniri-desktop.exe --mcp        ← puente: el mismo ejecutable, sin ventana
   │ tubería con nombre de Windows (solo este usuario)
Oniri abierto: hilo de escucha → cola → se ejecuta en el hilo de la interfaz entre fotogramas
   │
Capa de órdenes → Document / StrokeEngine (el mismo camino que el lápiz)
```
- MCP es JSON-RPC: basta `serde_json`, que ya está en el proyecto.
- Se usa el mismo ejecutable como puente para no distribuir un segundo programa.
- Tubería con nombre en vez de puerto TCP: no es accesible desde la red ni desde una página web.

## 3. Capa de órdenes (la base de todo)
`enum Command` serializable que ejecuta la misma lógica que la interfaz. También sirve para macros, tests y repetir sesiones.

| Grupo | Órdenes |
|---|---|
| Ver | `doc_info`, `list_layers`, `list_brushes`, `timeline_info`, `render(frame, capas, región, escala)` → PNG reducido |
| Dibujar | `stroke(pincel, tamaño, color, puntos[x, y, presión, inclinación])`, lotes de trazos, `erase`, `fill` |
| Organizar | crear capa/carpeta, activar, fusión, recorte, referencia |
| Animar | `set_frame`, `new_cel`, `set_exposure`, `onion_render` |
| Control | `begin_batch(nombre)` / `commit_batch` / `rollback_batch` |

Cada lote es **un solo paso de deshacer**.

## 4. Las tres capacidades

### 4.1 Imagen → dibujo
1. La IA mira la referencia y decide qué dibujar y en qué capas.
2. Para calcar, Oniri extrae líneas centrales de la imagen y las convierte en polilíneas (`trace_image`).
3. La IA elige cuáles conservar y con qué pincel; Oniri las pinta con presión simulada (afinado en los extremos).
4. Bucle de corrección: `render` + superposición con la referencia → la IA corrige trazos concretos.

Sin el paso 2, el dibujo libre por coordenadas servirá para bocetos, no para línea final precisa.

### 4.2 Colorear
1. Oniri segmenta la línea en **regiones cerradas numeradas** (reutiliza el relleno con cierre de huecos).
2. Devuelve una vista con los números y, por región, área y caja.
3. La IA responde solo `{región: color}`.
4. Oniri rellena en una capa de color; sombras y luces van en capas con fusión y recorte.

Pocos datos, resultado exacto en los bordes. Es la **capacidad más barata y fiable: conviene hacerla primero**.

### 4.3 Intermedios (inbetweens)
Tu idea (generar la imagen intermedia y luego dibujarla) es posible, pero un generador de imágenes puede cambiar
proporciones y detalles entre fotogramas. Hay dos caminos que se complementan:

| | A. Por imagen | B. Por trazos |
|---|---|---|
| Cómo | un modelo de imagen externo genera la guía → `trace_image` → trazos | Oniri guarda los trazos de cada cel clave; se emparejan e interpolan |
| A favor | resuelve giros y partes nuevas | consistente, limpio, editable, casi sin RAM (unos bytes por punto) |
| En contra | puede no respetar el diseño | solo sirve si hay correspondencia entre trazos |

Propuesta: **B como motor y A como guía** en capa borrador para los casos difíciles. La IA decide qué trazo
corresponde con cuál y describe los arcos; Oniri calcula la interpolación. Requiere **registrar los trazos** al
dibujar (hoy solo quedan píxeles). Para cels ya rasterizados, primero hay que vectorizarlos con `trace_image`.

## 5. Seguridad y control
- Apagado por defecto; se activa en la aplicación y muestra un indicador visible con botón **Pausar/Desconectar**.
- Testigo de sesión además del permiso de la tubería.
- La IA escribe en capas nuevas salvo permiso explícito para editar las existentes.
- Sin órdenes de sistema ni rutas libres: abrir y exportar solo en carpetas que elija el usuario.
- Límites por lote (trazos, puntos, tamaño de `render`) para no congelar la interfaz; el lote se reparte entre fotogramas.
- Lo que `render` envía sale del equipo si el modelo es remoto: la aplicación debe avisarlo.

## 6. Fases
| Fase | Entrega | Cómo se comprueba |
|---|---|---|
| 0 | Capa de órdenes + tests sin ventana | un guion de órdenes produce los mismos píxeles que la interfaz |
| 1 | Tubería + `--mcp` con órdenes de solo lectura | una IA describe el documento abierto |
| 2 | Dibujar y lotes con deshacer | un lote se deshace de un paso |
| 3 | Coloreado por regiones | colorear una página de línea real |
| 4 | `trace_image` | calcar una referencia y medir la distancia entre líneas |
| 5 | Registro de trazos e intermedios | intermedio entre dos claves, revisado por un animador |

Presupuesto (objetivo, **sin medir**): apagado, 0 MB extra de RAM; ejecutable +0,3 MB como máximo en las fases 0–3.
Medir en cada fase.

## 7. Decisiones abiertas
1. ¿Qué cliente de IA primero? MCP sirve para Claude y otros clientes compatibles.
2. ¿La IA podrá editar capas del usuario o solo crear nuevas?
3. Para el camino A de intermedios: ¿qué generador de imágenes, y se aceptan servicios en la nube con tu arte?
4. ¿El registro de trazos se guarda dentro de `.oniri` (permite intermedios después de reabrir, pero ocupa algo más)?
