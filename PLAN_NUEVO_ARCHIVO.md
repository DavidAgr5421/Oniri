# "New file" (Archivo > Nuevo…): CSP study and implementation plan

Date: 2026-11-30. UI strings stay in Spanish, like the rest of Oniri.

## 1. What CSP offers (CSP 5.1.5)

Evidence: **V** verified in local files (UI string tables, .clip/.cmc databases), **D** official docs,
**I** inferred. REA MCP did not load (`.mcp.json` is not valid JSON) and the study used static string
parsing and the .clip databases; REA's CLI was only used for `--help`. No dialog defaults were recovered.

Project types (V): Illustration, Webtoon, Comic, Printing of fanzine (EX), Show all comic settings, Animation.

| Area | CSP settings |
|---|---|
| Shared | name, saved presets, unit cm/mm/in/px/pt (V), swap W/H (D), 72/144/300/350/600/1200 dpi (V), color/gray/monochrome (V), paper color, template (V), timelapse (V), color profile (D) |
| Illustration | size presets (V), optional animated illustration: up to 24 cels + fps (D) |
| Webtoon | px only (D), page divisions splitting the height (D); presets 690×20000, 800×10000, 1380×20000/40000, 1600×20000 (V) |
| Comic | trim size, bleed 3/5 mm, inner border by size or margins, safety margin (V/D) |
| Multi-page (EX) | page count, binding left/right, start page, spreads, cover, story info, folio, .cmc folder (V/D) |
| Animation | output frame, title-safe area, overflow frame, blank space, fps 8/10/12/15/24/30/60/29.97/59.94, playback time, frame display (V/D) |

Stored (V): `Canvas` keeps size, unit, resolution and color type; `CropFrame*` keeps trim, bleed, inner border
and safety as canvas properties (not layers), and is reused for the animation output frame.

## 2. Oniri today

- "Nuevo" copies the current size, has no dialog, no confirmation, and **keeps `io.current_path`**, so Ctrl+S can
  overwrite the previously opened file. Ctrl+N is only a label. There is no unsaved-changes guard.
- `Document` has no DPI, color mode or page metadata, and `Document::new` does not validate the size.
- The canvas is one egui texture; wgpu is limited to 8192 px per side (read from source, not reproduced).
  Limits today: 16384 per side, 64 MP.
- Baseline: 262 tests pass, 1 ignored.

## 3. Scope of version 1

Types in the dialog: **Ilustración** (raster), **Cómic**, **Manga**, **Fanzine / Doujinshi**, **Webtoon**, **Animación**.
CSP has no "Manga" type; here it is a comic with manga defaults (monochrome, 600 dpi, B4 manuscript).
CSP's "Show all comic settings" is covered by the editable guide fields of the comic types.

Rule: no control that does nothing. Left out until Oniri supports them: multi-page (page count, binding,
spreads, cover, story, folio), templates, timelapse, color profiles, 29.97/59.94 fps and drop frame.

### Fields
- All: name, type, preset, unit (px, mm, cm, in, pt), width, height, swap, dpi, color mode, paper color or
  transparent, saved custom presets (`%APPDATA%\Oniri\newdoc.json`). Live summary: final px and estimated memory.
- Comic types: the canvas is the paper; trim size, bleed, inner border (centered size), safety margin.
- Webtoon: unit fixed to px, number of page divisions (guide lines).
- Animation: width/height = output frame, blank space (4 sides), title-safe margin, fps (integer 1–60), frame count.

### Presets
- Illustration: A4/A5/B5 at 350 dpi, A4 600, postcard 100×148 mm, 1920×1080, 3840×2160, 2048×2048, 1080×1920.
- Manga B4 commercial (V, from a local .clip): paper 257×364 mm, trim A4 210×297, bleed 3 mm, inner 180×268 mm, 600 mono.
- Doujinshi B5 (V, from a local .clip): paper A4, trim B5 182×257, bleed 5 mm, inner 149×219 mm, 600 mono.
- Other comic/fanzine sizes and every safety margin are **Oniri's own values**, not CSP's.
- Webtoon: 690×20000, 800×10000, 800×20000, 1380×20000, 1600×20000.
- Animation: 1280×720, 1920×1080, 1080×1920, 1080×1080; 8/10/12/15/24/30/60 fps. Margins are Oniri's own.

### What gets created
- Locked "Papel" layer (hidden when transparent, so layer indices do not change) + "Capa 1".
- "Capa 1" is animated only for Animation. Other types start with 1 frame.
- Guides are document metadata drawn as an overlay (never exported), with a toggle in the View menu.
- Gray / monochrome are a non-destructive conversion of the composite (screen and export); layers keep RGBA.
- Animation PNG-sequence and GIF export crop to the output frame.

## 4. Implementation batches (subagents, one after another: shared uncommitted tree)

| Batch | Content | Main files |
|---|---|---|
| A. Model + I/O | `DocMeta`/`PageGuides`, validated `Document::with_settings`, shared size limits (side 40000, 64 MP), color mode in composite, optional `doc_meta` in .oniri (no version bump), .clip fills DPI, export crop | `document/`, `io.rs`, `io_clip/` |
| B. Large canvas | split the canvas texture into tiles under the GPU limit, with partial uploads and no seams | `main.rs`, new `canvas_texture.rs` |
| C. Dialog + app | `ui/new_doc.rs` (types, presets, custom presets), one `replace_document` for New/Open/.clip that clears stale UI state, unsaved-changes guard (New, Open, import, close), Ctrl+N, modal input blocking, guide overlay | `ui/`, `main.rs` |
| D. Verify | tests, release build, run the app; independent review | — |

## Status (2026-12-01)

Batches A–C are implemented, and the four findings of an independent code review are fixed.
`cargo test --workspace`: 28 + 285 pass, 1 ignored; the release build succeeds. Not committed.

Differences from the text above:
- Opening and `.clip` import accept up to 256 MP (the previous 16384×16384); only new and resized canvases use 64 MP.
- Onion tints are drawn above the lines in gray and monochrome (below them in color).
- "Exportar frame como PNG" also crops to the output frame and leaves out onion skin and draft layers.
- Saving commits pending text, liquify and transform first. Undoing back to the saved state still asks to save.

**Not checked on screen** (computer use could not target the app):
- [ ] Dialog layout, dropdowns, color picker, Esc, small windows.
- [ ] Guide colors and alignment with zoom, rotation and flip.
- [ ] 1600×20000 canvas: no seams, also when painting across y = 4094 and 8188; "fit to window"; stroke latency.
- [ ] Unsaved prompt with the window X, Alt+F4, minimized window, and native file dialogs.
- [ ] Gray / monochrome look, including onion skin; animation export cropped to the output frame.

## 5. Later (not in this version)
1. Multi-page works: a project folder with one `.oniri` per page and a page manager, loading one page at a time.
2. Templates, folio/story info, print export (PDF, crop to trim, crop marks), webtoon slicing export.
