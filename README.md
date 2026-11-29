# traço

A pen drawing app for Linux tablets, written in Rust: an infinite canvas with pressure- and
tilt-sensitive vector strokes. Developed on a Surface Pro 7 running COSMIC on Wayland.

Built with heavy help from an AI coding assistant (Claude), under my direction and review.

Status: early. The canvas pans, zooms and rotates with touch gestures and draws
pressure-sensitive strokes; undo, the eraser, layers and export are next. See `DESIGN.md` for the
plan (v1 = milestones M0-M4).

## Build and run

```sh
cargo build --release
target/release/traco              # C clears the canvas, Esc quits
target/release/traco --log-input  # print every pen, touch and mouse event
```

Pen input uses the Wayland tablet protocol (`zwp_tablet_v2`) through winit.

## Licence

MIT, see `LICENSE` and `THIRD-PARTY-NOTICES.md`.
