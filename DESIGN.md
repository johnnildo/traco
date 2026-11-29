# traço — pen drawing app for the Surface Pro 7 (design proposal, 28-Nov-2026)

Working name `traco` ("traço" = stroke; sits next to `pauta`). Status: approved 28-Nov-2026; M0 built and running.

## 1. First usable version (v1)

| # | Feature | v1 behaviour |
|---|---|---|
| F1 | Infinite canvas | World coordinates in f64; each stroke stores its origin in f64 and its points in f32 relative to it, so zooming far out/in never loses precision. |
| F2 | Pressure-sensitive vector strokes | Width = brush size × pressure curve (adjustable gamma). Raw samples (x, y, pressure, tilt x/y, time) are kept, so a stroke can be re-smoothed or re-rendered later. |
| F3 | Tilt | Recorded on every sample from v1. Used by one brush: a flat "marker" nib whose width follows the pen angle. The round pen ignores it. |
| F4 | Smoothing | One-Euro filter on input (removes jitter without lag at speed), then Catmull-Rom resampling at a fixed screen-pixel spacing. Strength is a setting. |
| F5 | Pan / zoom / rotate | One finger pans; two fingers pan + pinch-zoom + rotate together (one similarity transform from the two contacts). Two-finger tap = undo, three-finger tap = redo. Double-tap with two fingers resets the rotation. |
| F6 | Palm rejection | In-app: while the pen is in proximity, and for 500 ms after it leaves, touch is ignored; touches that began just before the pen arrived are cancelled. iptsd's `DisableOnStylus` stays off so touch still works in other apps. |
| F7 | Eraser | Flipping the pen to its eraser end (or the eraser tool) deletes whole strokes it crosses. Partial erase comes later. |
| F8 | Undo / redo | Unlimited per session; a command stack (add stroke, erase, layer ops). |
| F9 | Layers | Add, delete, reorder, hide, opacity, rename. Every stroke belongs to one layer. |
| F10 | Toolbar | Slim, auto-hiding: brush, size, colour swatches + picker, layers panel, undo/redo, export. |
| F11 | Save | One file per drawing, autosaved on every change (debounced) to `~/Documents/Drawings/*.traco` on the Surface. A gallery screen lists them. |
| F12 | Export | PNG (rendered offscreen at 1×/2×/4×, cropped to the drawing, optional transparent background) and SVG (each stroke as a filled outline path, layers as `<g>`). |

Not in v1: selection/lasso, partial erase, grids/guides, shapes, images, infinite undo across restarts, sync.

## 2. Stack

| Concern | Choice | Why |
|---|---|---|
| Window + input | **winit 0.31.0-beta.3** (pinned exactly) | Its Wayland backend binds `zwp_tablet_v2` (checked in `winit-wayland/src/types/wp_tablet_input_v2.rs`): pen/eraser kind, pressure normalised 0–1, tilt in degrees, barrel button, proximity. Touch arrives on the same pointer API with a finger id. Also runs on Windows (pen through Windows Ink), so Windows parity comes nearly free. |
| Fallback if winit's beta bites | smithay-client-toolkit + `wayland-protocols` tablet-v2 directly | About 400 lines, the same code winit-wayland has. Decide only if needed. |
| Compositor side | COSMIC (cosmic-comp) | Forwards libinput tablet events to clients that bind tablet-v2 and pointer-emulates for the rest (`src/input/mod.rs`, `src/input/tablet_emu.rs`). |
| Rendering | **wgpu 30** on Vulkan (mesa `anv`, Iris Plus G4) | Strokes are drawn as instanced segments: each pair of samples is one quad whose fragment shader evaluates a tapered-capsule distance field (radius r0 → r1), so width varies smoothly and edges are anti-aliased with no tessellation. Only strokes whose bounding box is on screen are drawn, and only when something changes (no constant redraw = battery). |
| Not vello | | vello strokes are constant-width, so pressure strokes would need outline generation anyway; its compute pipeline is heavy for Ice Lake graphics. |
| Toolbar / panels | **egui + egui-wgpu**, fed from our own event translation | Gives the colour picker, sliders and layer list cheaply; we skip `egui-winit` so its winit version doesn't constrain ours. |
| Maths / files | glam, serde + postcard + zstd (`.traco`), png, kurbo (SVG outlines) | Small, pure-Rust. |

Precision/perf plan: if redraw of large drawings gets slow, add a tile cache of committed strokes per zoom level (v1.x, measured first).

Brush opacity is 100% in v1 (overlapping segments of one stroke would otherwise darken); layer opacity covers the translucent case. Translucent brushes come with the tile cache.

## 3. Where things live

- **Source and builds: on a desktop build machine** (rolling Arch), not on the Surface, whose i5/8 GB is slow to build on. `cargo build --release` there.
- **Deploy:** `scripts/deploy-surface.sh` copies the binary, a `.desktop` entry and the icon to the Surface (`~/.local/bin/traco`, `~/.local/share/applications/`). Both machines are rolling Arch on glibc 2.44; winit loads libwayland and wgpu loads Vulkan at runtime, so the binary built there runs on the Surface as long as both stay updated.
- **Drawings:** on the Surface, `~/Documents/Drawings/`. Backing them up to the build machine is a later step.
- **Diagnostics:** `traco --log-input` prints every pen/touch event (kind, pressure, tilt, proximity) so input problems can be pinned from logs.
- **Requirements:** `REQUIREMENTS.md` with a status count, created once this design is approved.

## 4. Milestones

| M | Delivers |
|---|---|
| **M0 (first build)** | Window on the Surface; pen draws pressure-width strokes on a fixed canvas; `--log-input`. |
| M1 | Pan / zoom / rotate gestures, palm rejection. |
| M2 | Smoothing, undo/redo, eraser. |
| M3 | Layers + toolbar. |
| M4 | Autosave, gallery, PNG/SVG export. **= v1** |

## 5. Pen check (prerequisite)

The `IPTSD Virtual Stylus 045E:099F` evdev device advertises X, Y, PRESSURE, TILT_X, TILT_Y, BTN_TOOL_PEN, BTN_TOOL_RUBBER, BTN_TOUCH and BTN_STYLUS (capability bits read from `/proc/bus/input/devices`, 28-Nov-2026). Live values: §6.

## 6. Pen check results

Capture 1, 28-Nov-2026 21:43 (`evtest` on `IPTSD Virtual Stylus`, 19 s):
- **Pressure works:** 0-4096, smooth spread across the range. Most samples sat at 3000-4096 under
  a firm press, so the default pressure curve needs a gamma that leaves headroom at the top.
- **Tilt works on both axes:** ABS_TILT_X/Y in 0.01 deg, range +/-90 deg, 631 distinct values,
  typical leans +/-15-60 deg. A few samples at exactly +/-90 deg (physically impossible) look like
  lift-off/proximity artefacts: clamp or drop them.
- Position: X 0-9600 (37 units/mm), Y 0-7200 (42 units/mm).
- **Report rate is low: ~38 Hz in contact (26 ms per report), ~47 Hz hovering.** Fast strokes
  will be visibly polygonal and laggy without interpolation; Catmull-Rom resampling (F4) is
  required, not optional.
- Eraser and barrel button did not fire in that capture, but **both work** in capture 2
  (21:43:55): BTN_STYLUS on 3 presses, BTN_TOOL_RUBBER on 2 eraser touches. Contact report gap
  there: mean 20 ms, min 5 ms (~50 Hz).
- The kernel also exposes `IPTS 045E:099F Stylus` (event28) with identical capabilities, but
  **it is silent**: in capture 3 (21:45, both devices recorded at once while scribbling) it sent
  nothing, while the iptsd virtual stylus sent 300 contact reports (mean 22.7 ms, min 10.8 ms).
  So there is one live pen; the app takes whichever tablet tool the compositor reports.
- Open (v1.x, not blocking): whether ~45 Hz is the panel firmware's rate or something iptsd or
  its config limits. Investigate with iptsd's own tools before tuning smoothing further.
- Raw captures: `docs/pen-captures/`.

## 7. Decisions made while building

- **M1, world precision:** strokes are stored and sent to the GPU as f32 world coordinates (1 unit =
  1 physical pixel at zoom 1), with zoom limited to 0.05x-40x, instead of the per-stroke f64 origin
  of F1. At these limits the error stays below half a pixel for drawings up to ~100,000 px across.
  Per-tile origins come with the tile cache if drawings outgrow that.
- **M1, brush size:** a stroke's width is fixed on screen at the zoom it was drawn at, so zooming in
  draws finer lines.
- **M1, taps:** two- and three-finger taps are detected and logged; they become undo / redo in M2. A
  two-finger double tap resets rotation. M2 must delay the single-tap undo by the double-tap window,
  or a double tap will also undo.
