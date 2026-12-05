# Oniri animation: implementation plan

Date: 2026-12-04 · Branch: `feat/nuevo-archivo` · Status: **phases 0 to 3 implemented, not committed** (tests: 399 passed, 1 ignored, plus 28; mouse and pen not checked by hand; paste into a cel pending a decision).

Goal: Clip Studio Paint drawing quality and cel workflow, plus Adobe Animate (Flash) style
interpolation, motion and, later, vector animation.

## 1. What the studies found

Sources: a read-only study of our code, a web study of CSP and Animate, and a static study of the
installed AniCraft 0.3.0 (REA `inspect_desktop_application`, `inspect_rust_binary`, and the user
guide and command list embedded in the executable). AniCraft was not run; none of its code or text
is copied here.

### Oniri today
| Request | State | Gap |
|---|---|---|
| Negative frames | Partial: `start_frame` -240..=1, tinted pre-roll, save/load, `.clip` import | Visible range = playback range = export range; cannot scroll left of start; start cannot exceed 1; range change not undoable; loop setting ignored |
| Drag and drop frames | Missing | Grid drag only scrubs; no multi-selection; only right-edge resize |
| New cel when drawing on blank | Exists in `Document::begin_stroke` | Two undo steps; an empty stroke leaves an empty cel and clears redo; clear, filters and liquify also create cels; always 1 frame |
| Interpolation / motion | Missing | No keyframes, per-layer transform, camera or vector layers |

Base model: an animation folder is a `Layer` with `animated = true`, raster `cels`, and
`exposure: BTreeMap<i32, Option<u32>>`. This already supports signed frames and explicit blanks, so
we extend it and do not replace it.

### References
- **CSP:** drag moves a cel on its track, Alt copies, Ctrl/Shift multi-selects, dropping on an
  occupied frame overwrites. Transform keys have Hold / Linear / Smooth and a graph editor.
  Drawing without an assigned cel is refused. Behaviour of negative frames is **not documented** in
  anything we could read, so ours is our own design.
- **Animate:** F5 / F6 / F7 (extend, key, blank key), Alt-drag copy, classic, motion and shape
  tweens, easing presets and custom curves, motion paths, onion-skin range markers, camera.
  Adobe's help pages refused fetches; these come from search summaries.
- **AniCraft** (open source, MIT or Apache-2.0, early alpha, also Rust + egui): tween stored on the
  starting keyframe; select-then-drag with a landing outline, one undo step; edge resize ripples;
  motion path points can be pinned to frames; one easing type shared by all tweens. It has no
  negative frames, and we found no auto-cel on drawing. Its layered "pure evaluate(frame)" design
  is the useful lesson.

## 2. Design decisions

1. **Cels stay CSP-like:** reusable named drawings referenced from the timeline.
2. **Three separate ranges:** timeline extent (what can be edited), playback range (start/end
   handles), export range (defaults to playback).
3. **Evaluation is pure:** `evaluate(layer, frame) -> (cel, transform, opacity)`. Canvas, playback,
   thumbnails and export all use it.
4. **One gesture, one undo step.**
5. **One keyframe system** covers CSP transform keys and Flash classic/motion tweens. The animation
   folder (or any layer) is the tweenable object; no symbol conversion is required.
6. **Sampling is non-destructive:** always resample from the source cel, never from a previous result.
7. **Shortcuts:** F5 extend, F6 duplicate cel at playhead, F7 blank cel, Shift+F5 remove frame
   (F5-F7 are currently unbound). All rebindable.

### Defaults that need your call
| Question | Proposed default |
|---|---|
| Drawing on a held frame | Edit the held cel. Options: new blank cel, or new copy of the cel |
| Drop on an occupied frame | Overwrite (CSP). Ctrl on release inserts and pushes later frames |
| Length of an auto-created cel | Until the next cel (option: 1 frame) |
| Drawing on a transformed layer | Map the pen back through the inverse transform |
| Auto key | Off; clearly lit when on |

## 3. Phases

Each phase ends with a green `cargo test --workspace` (baseline: 333 passed, 1 ignored, plus 28)
and a runnable build.

### Phase 0: groundwork (S)
- Checkpoint commit of the current uncommitted tree (**only with your approval**).
- Move exposure operations from `document/mod.rs` into `document/anim.rs`.
- Split `ui/timeline.rs` into `ui/timeline/{mod,header,grid,menu}.rs`.
- No behaviour change.

### Phase 1: auto-cel on blank frames (S)
- Keep the new cel pending in the stroke session; `end_stroke` emits one `HistoryEntry::Batch`.
- Discard it if nothing was painted or the stroke is cancelled; keep redo intact.
- Clear, filters and liquify do nothing on a blank frame.
- Settings: held-frame behaviour and new-cel length. Show a short "new cel" notice.
- Paste into a cel when an animation folder is active.
- Tests: single undo, empty stroke, cancel, each held-frame mode, negative frame.
- Files: `document/mod.rs`, `transform.rs`, `liquify.rs`, `filter_ops.rs`, `edit_ops.rs`.

### Phase 2: negative frames and ranges (M)
- Scroll left to frame -240 regardless of the playback start.
- Playback start/end handles in the ruler, separate from the extent; allow start above 1.
- Loop toggle that works; dimmed area outside the range; export uses the range.
- Range changes are undoable.
- `.oniri` v5 with new fields (`serde(default)`); older builds must reject it, not drop data.
- Files: `main.rs`, `ui/timeline/{header,grid}.rs`, `io.rs`, `ui/io_ui.rs`, `ui/session.rs`,
  `ui/new_doc.rs`, `ui/menubar.rs`.

### Phase 3: drag and drop and frame editing (M)
- `anim_move_spans` / `anim_copy_spans` in `document/anim.rs`.
- Click selects, Shift extends, Ctrl toggles; drag moves keeping spacing; Alt copies; Esc cancels.
- Ghost outline on the target; overwrite by default, Ctrl inserts.
- Same track reuses the cel; across tracks copies pixels into a new cel.
- Resize from both edges; optional ripple, with length shown in frames and seconds.
- Insert/remove frames, F5/F6/F7, range keying; check inherited layer locks.
- Tests: move, copy, overlap with itself, cross-track, negative range, undo; egui interaction test.
- Files: `document/anim.rs`, `ui/timeline/{grid,menu}.rs`, `shortcuts.rs`, `ui/actions.rs`.

### Phase 4: onion skin upgrade (S/M)
- Separate before/after counts, counted in drawings; two tints; base opacity and falloff.
- Draggable ruler brackets; per-track toggle.
- Files: onion code in `document/`, ruler in `ui/timeline/`, one small settings popup.
- Later: light table.

### Phase 5: transform tweens (L, in three steps)
New `document/motion.rs`: `Layer.motion: BTreeMap<i32, Key>`, where a key holds position, scale,
rotation, anchor, opacity and the easing of the segment that starts there.

- **5a. Model and opacity:** evaluation, `HistoryEntry::Motion`, save/load (v6), merge/copy/canvas
  resize keep keys, key row in the timeline (add, drag, Alt-copy, delete), Hold / Linear / Smooth.
- **5b. Transform:** compositor pre-pass using the existing affine resampler, cache by
  (layer, cel, transform), canvas gizmo, auto-key toggle, export. Measure on a 4K canvas before
  going further; add a lower-resolution playback preview if needed.
- **5c. Feel:** easing presets, custom cubic Bezier editor, colour-coded tween spans.

Risks: CPU compositing cost; every `surface(frame)` reader (fill reference, copy, lift, selection,
thumbnails) must agree on transformed content; masks and folder transforms need explicit rules.

### Phase 6: motion paths and camera (L)
- Editable Bezier path on canvas, a dot per frame, points pinnable to frames, orient to path.
- 2D camera track using the same keys; the camera frame defines export.
- Graph editor with unpairable handles.

### Phase 7: vector animation and symbols (XL, separate plan)
- Vector layer: stroke model with width profile, point editing, renderer that matches brush quality.
- Shape tween with correspondence hints.
- Graphic symbols (reusable looping cel groups).
Oniri has no persistent vector data today, so this is a new subsystem and gets its own study.
Bones, warp, scripting, FLA import and web export are out of scope.

## 4. How the work is orchestrated

- I coordinate; one coding subagent per phase or sub-step, each with its file list and done criteria.
- **Writers run one at a time:** the tree is uncommitted, so isolated worktrees would miss it, and
  most phases share `document/mod.rs` or the timeline.
- After each writer: build and tests, a review of the diff by a read-only subagent for risky phases
  (3, 5), a screenshot via `--bench`, and an Engram note.
- Mouse and pen interaction (drag, gizmo) needs a hands-on check by you; screenshots cannot prove it.

Order: 0 → 1 → 2 → 3 → 4 → 5a → 5b → 5c → 6 → 7.
Your four requests are covered by phases 1, 2, 3 and 5.

## 5. References
- https://help.clip-studio.com/en-us/manual_en/600_animation/Timeline_Palette.htm
- https://help.clip-studio.com/en-us/manual_en/600_animation/Assigning_cels_to_the_timeline.htm
- https://help.clip-studio.com/en-us/manual_en/600_animation/Using_keyframes.htm
- https://help.clip-studio.com/en-us/manual_en/600_animation/Using_the_Graph_Editor.htm
- https://help.clip-studio.com/en-us/manual_en/600_animation/Onion_skin.htm
- https://helpx.adobe.com/animate/desktop/animation/motion-tween-animation.html (search summary)
- https://helpx.adobe.com/animate/desktop/animation/shape-tweening.html (search summary)
