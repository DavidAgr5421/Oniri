# Oniri hybrid animation: CSP drawing + Animate-style vectors, tweens and bones

Date: 2026-12-09 · Branch: `feat/nuevo-archivo` · Status 2026-12-10: **phase 4 done (uncommitted)**
— 4a onion skin (`document/onion.rs`), 4b light table (`document/light_table.rs`,
`ui/light_table_ui.rs`); 449 + 28 tests green. Next: 5a. · Supersedes phases 6-7 of
[PLAN_ANIMACION.md](PLAN_ANIMACION.md). Phases 4-5 there ([PLAN_FASES_4_5.md](PLAN_FASES_4_5.md))
stay as written and come first: they are the base this plan builds on.

Goal: a midpoint between Clip Studio Paint (traditional cel animation, brush quality, light
table, vector lines that look like brush strokes) and Adobe Animate (vector shapes, classic,
motion and shape tweens, motion paths, symbols, bones). Principles, in priority order:
**performance, low RAM, customization.**

Studies (paraphrased, no code or text copied):
[docs/anicraft_animation_vector_study.md](docs/anicraft_animation_vector_study.md),
[docs/csp_animation_vector_study.md](docs/csp_animation_vector_study.md).

---

## 1. What we learned

### Clip Studio Paint (reference for the drawing side)
- **Vector lines are brush strokes with editable control points**: each point has Bezier
  handles, width and opacity; the brush tip, colour and thickness stay editable. Tools: Control
  point (move, add, delete, corner, width, opacity, split), Simplify, Pinch, Connect, Redraw line,
  Redraw width, Adjust width. Vector eraser modes: touched area, **up to intersection** (optionally
  using other layers' lines), whole line. Vector magnet joins a new line to an old one. Fill can
  stop at vector paths.
- **No shape tween, no 2D bones.** Puppet warp (4.0) is a one-shot transform, not a keyed rig.
  Keyframes move a whole layer: position, scale, rotation, rotation centre, opacity; Hold /
  Linear / Smooth; graph editor with unpairable handles; 2D camera folder.
- Onion skin: separate previous/next counts, colour / half colour / mono, start opacity + step.
  Light table: general and per cel, transformable, never edits the original.
- Performance: a played-frame cache dropped on any edit; "prefer speed" plays a lower-resolution
  cache on large canvases; memory grows with frame count.

### AniCraft (reference for the Animate side; Rust + egui like us, MIT/Apache-2.0)
- **Shapes** are paths (lines, quadratics, cubics) with optional fill and stroke. Flash-style
  merge drawing (touching shapes cut and join) plus object drawing. Strokes have width profiles
  and are turned into one filled outline.
- **Renderer**: its own CPU rasterizer that accumulates signed coverage per pixel, giving exact
  antialiasing without supersampling, in row bands with rayon; optional GPU stage; export always
  on CPU.
- **Tweens**: classic (transform per component, shorter-arc rotation, per-property eases), shape
  (pairs subpaths, equalizes segments, a-z hints), motion (per-property keys, per-segment eases,
  motion path with frame-pinned anchors, orient to path). Ease library: Penner families,
  classic strength -100..100, CSS cubic Bezier, custom multi-point curves saved per document.
- **Bones**: armature layer; bones join symbol instances or bend points inside a shape;
  painted weights; IK by dragging an end bone; angle limits, pin, joint translation, spring;
  poses keyed and tweened. Asset warp: keyed pin mesh. Layer parenting as a light cut-out rig.
- **Symbols**: graphic (loop, play once, single frame, first frame), nested up to depth 32.
- Weak spots we should not repeat: played frames cached **uncompressed** (768 MB budget), no
  spatial index.

### Oniri today
- Raster tile engine (`tiles.rs`): sparse tiles, lz4 packing, cold/hot cels with LRU residency
  (`document/cel.rs`). CPU compositor `render_rows` (`document/mod.rs:2115`), GPU only for upload.
- Animation folder = `Layer { animated, cels, exposure }`; timeline with drag/drop, ranges,
  negative frames (phases 0-3 done).
- **Text layers already use the pattern we need**: source data (`TextData`) regenerates the
  layer's pixels. Vector layers will follow it.
- Unused legacy math in `oniri-brush-core` (WASM era): `f_curve.rs` (Bezier tangents, curve
  evaluation: graph editor), `timeline_core.rs` (keys with Hold/Linear/Smooth/Bezier),
  `bone_ik.rs` (two-bone analytic IK, FK matrices), `bones.rs` (mesh build + linear blend
  skinning). They need tests and the `wasm_bindgen` layer removed before reuse.

---

## 2. Architecture decisions

1. **One evaluation function.** `evaluate(layer, frame) -> Eval { source, transform, opacity,
   deform }`, pure, used by canvas, playback, thumbnails, onion skin, export. `source` is a raster
   cel, a vector drawing (possibly interpolated), or a symbol instance. Everything below plugs
   into it.
2. **Vector content is source data; pixels are a disposable cache.** A vector drawing is a few
   KB. Its rasterized tiles are a cache keyed by `(drawing serial, frame, transform hash)`,
   evicted by LRU, never stored in undo history or in the file. Undo stores vector deltas.
3. **Two vector element kinds, one renderer:**
   - **Stroke (CSP-like)**: centreline of cubic Beziers, per-point width and opacity, brush preset
     reference. Rendered by stamping our existing brush engine along the curve, so vector lines
     look like our raster brushes. Fast path for plain round brushes: render as a filled outline.
   - **Shape (Animate-like)**: closed paths with fill (solid, later gradients) and optional
     outline stroke. Rendered by an analytic coverage rasterizer (signed area + prefix sum per
     row, rayon bands, premultiplied), written by us.
   - Curve math: `kurbo` (small, pure Rust). Boolean ops for merge drawing later: evaluate
     `i_overlay` when we get there. No heavy GPU vector stack now.
4. **A vector cel is a cel.** The exposure sheet, drag/drop, F5-F7, onion skin and light table
   work the same for raster and vector cels. A layer is raster or vector (not mixed) to keep
   tools simple; a vector layer can be animated.
5. **Keys stay on the track, independent of cels** (as decided in phase 5). Shape tweens live on
   the segment between two vector keys of the same layer.
6. **Bones drive transforms and points, not pixels, first.** Cut-out rigs (bones → layer
   transforms) and vector point skinning are cheap and exact. Raster mesh warp (puppet-warp
   keyed) comes last because it resamples pixels every frame.
7. **Playback frame cache, compressed.** Composited frames packed with the same lz4 tiles,
   user-set budget (default 512 MB), "prefer speed" half-resolution proxy for 4K. Invalidate only
   frames whose inputs changed (per-layer revision + key range), not the whole cache.
8. **Customization everywhere:** every new tool is a sub-tool with saveable presets (existing
   CSP-style tool system); all shortcuts rebindable; ease presets and onion/light-table settings
   saved per user (`animation.json`) and copyable into documents; graph editor, motion editor,
   symbol library and bone properties are dockable panels in the existing workspace system.

### File format
`.oniri` grows by versions as before (v6 motion keys; v7 vector drawings; v8 symbols; v9
armatures). Vector data stored as compact binary (f32 point arrays + small header) inside the
zip, one blob per drawing, deduplicated by serial. Older builds reject newer files.

---

## 3. Phases

Sizes: S < M < L < XL. Each phase ends with green `cargo test --workspace`, a release build, a
`--bench` screenshot, an Engram note, and a hands-on check list for you (mouse/pen interaction
can't be proven by screenshots).

### Phase 4: onion skin + light table (M) — as in PLAN_FASES_4_5, plus
- CSP options: colour / half colour / mono, start opacity + step, "edited cel only".
- Animate options: outlines mode, keyframes-only, per-track toggle.
- Light table: per-cel reference images (transformable, never edited), general table.

### Phase 5: transform keys (L, 5a/5b/5c) — as in PLAN_FASES_4_5, plus
- **5a** reuse `timeline_core.rs` key model ideas; add per-property ease (position, rotation,
  scale, opacity) like classic tweens.
- **5b** add the compressed playback frame cache and the half-resolution proxy (decision 7).
  Measure 4K, 24 fps, 10 layers before continuing.
- **5c** ease library: Penner families, classic strength, cubic Bezier, user presets
  (customization). Graph editor built on `f_curve.rs` (after porting and testing it).

### Phase 6: camera, parenting, motion paths (L)
- **6a 2D camera track**: position, zoom, rotation, pivot; camera frame defines export; optional
  layer depth/parallax.
- **6b Layer parenting**: a layer follows its parent's evaluated transform (cut-out rig with no
  bones). Cheap: matrix product in `evaluate`.
- **6c Motion paths**: Bezier path per layer, dot per frame, anchors pinnable to frames, orient to
  path.

### Phase 7: vector core (XL, in four steps)
- **7a Model + renderer, no UI**: `document/vector/` with `Drawing { elements: Vec<Element> }`,
  `Stroke`, `Shape`; coverage rasterizer; brush-stamped stroke renderer; tile cache; bounding-box
  grid index for hit tests. Benchmarks: 10k-point drawing rasterizes in < 8 ms at 4K tile-dirty.
- **7b Vector layer as cel content**: create vector layer / vector animation folder; save/load
  v7; undo with vector deltas; export; rasterize layer; thumbnails.
- **7c CSP-style stroke tools**: pen/pencil/brush write strokes on vector layers (same stabilizer
  and pressure); Control point tool (7 modes); vector eraser (touched, up to intersection with
  "refer other layers", whole line); Simplify, Pinch, Connect, Redraw width; vector magnet; fill
  that stops at vector paths. Hit testing uses the 7a index.
- **7d Animate-style shape tools**: rectangle, oval, polystar, line, Bezier pen (Ctrl-gestures on
  points), paint bucket / ink bottle on shapes, selection + subselection, free transform.
  Object drawing only at first; **merge drawing (cut/join on overlap) is optional 7e**, after
  you decide it is worth the boolean-ops complexity.

### Phase 8: vector tweens (L)
- **8a Point tween**: two vector keys whose strokes have matching structure interpolate point by
  point (positions, handles, width, opacity, colour). Covers most CSP-style inbetweening of
  line art when one drawing is a copy of the other.
- **8b Shape tween**: general case; pair elements, resample to equal point counts, align start
  point and winding; hints a-z to fix pairing. Per-segment ease.
- **8c "Inbetween to cel"**: bake a tweened frame into a new editable vector or raster cel
  (traditional workflow: tween, then clean up by hand).

### Phase 9: graphic symbols (M/L)
- A symbol is a reusable animation folder (raster or vector cels) stored once in a document
  library; instances on any layer with loop / play once / single frame, first frame, transform,
  colour effect (brightness, tint, alpha). Nesting with depth limit. "Convert to symbol" / "Break
  apart". RAM: instances share cels and their raster caches.
- Movie clips, buttons and filters on symbols: out of scope.

### Phase 10: bones (XL, three steps)
- **10a Armature + cut-out rig**: armature layer, bone tool, bones attached to layers or symbol
  instances (extends 6b). FK by rotating bones, IK by dragging an end bone (port `bone_ik.rs`;
  general chains via FABRIK or CCD), angle limits, pin. Poses are keys on the armature track,
  tweened with the normal eases.
- **10b Vector skinning**: bones inside a vector drawing deform its points (weights per point,
  bind tool with paint / typed weights). Cheap: deform points, then rasterize normally.
- **10c Raster mesh warp**: keyed pin/puppet warp and bone-driven mesh on raster cels (port
  `bones.rs` linear blend skinning; triangle resampler with rayon, cached per frame). Most
  expensive: proxy resolution during playback, full quality on export.

### Later / out of scope for now
Sound and lip-sync, Lottie/SVG sequence/sprite-sheet export, merge-drawing booleans (if 7e is
skipped), FLA/XFL import, scripting, movie clips, GPU vector rendering. Each can get its own plan.

Order: 4 → 5a → 5b → 5c → 6 → 7a → 7b → 7c → 8a → 7d → 8b → 8c → 9 → 10a → 10b → 10c.
(8a comes before 7d because it gives traditional animators value with the CSP tools alone.)

---

## 4. Performance and RAM budget (checked at the end of every phase)

| Item | Rule |
|---|---|
| Vector drawing | Source only in RAM (KB); tile cache evictable, LRU, shares the cel residency budget |
| Undo | Vector deltas and key diffs, never rasterized pixels of vector layers |
| Playback | lz4-packed frame cache, user budget, partial invalidation, proxy resolution option |
| Tweens / bones | Evaluated lazily for the dirty rect and current frame only; bake on export |
| Hit testing | Grid index per drawing, rebuilt incrementally |
| Threads | rayon bands for raster and vector; UI thread never rasterizes a full 4K frame |
| Metrics | Extend `metrics.rs` and `--bench`: ms per frame, cache MB, hot/cold cels |

## 5. Decisions that need your call

| Question | Proposed default |
|---|---|
| Which vector flavour first | CSP strokes (7c) before Animate shapes (7d) |
| Merge drawing (shapes cut and join) | Skip at first; decide after 7d |
| Bones priority | Cut-out rig + vector skinning before raster mesh warp |
| Symbols | Graphic symbols only |
| Sound / lip-sync | Out of scope for this plan |
| Mixed raster + vector in one layer | No: separate layers, same animation folder can hold either |
| Default playback cache budget | 512 MB, adjustable |

## 6. How the work is orchestrated
- I coordinate; **Sonnet subagents write code**, one writer at a time (shared files, uncommitted
  tree); a read-only Sonnet reviewer after risky steps (5a, 5b, 7a, 8b, 10a, 10c); Haiku for
  mechanical work (renames, test scaffolding, string extraction).
- Every writer gets: file list, done criteria, the tests to add, and starts with
  `codegraph_explore` on the symbols it touches. Rebuild the CodeGraph index first (it predates
  the current engine).
- After each step: build, tests, screenshot, Engram note (`architecture/animation-*` topics).
- Commits only with your approval, no Claude attribution.
