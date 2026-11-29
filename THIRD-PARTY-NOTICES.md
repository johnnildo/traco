# Third-party notices

traço's own code is MIT-licensed (see `LICENSE`). It includes or uses the following.

## winit-wayland (vendored)

`vendor/winit-wayland` is winit-wayland 0.31.0-beta.3 from the
[winit](https://github.com/rust-windowing/winit) project, under the Apache License 2.0
(`vendor/winit-wayland/LICENSE`), with one local change described in `vendor/README.md`.

## Uneven capsule distance function

`sd_uneven_capsule` in `src/segment.wgsl` follows the 2D distance function published by
Inigo Quilez (https://iquilezles.org/articles/distfunctions2d/).

## Crates

Other dependencies are used as crates from crates.io under their own licences
(MIT and/or Apache-2.0 for winit, wgpu, bytemuck, pollster, log, env_logger).
