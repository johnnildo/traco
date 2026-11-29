# Vendored crates

## winit-wayland 0.31.0-beta.3

Copied from crates.io and patched in `src/types/wp_tablet_input_v2.rs`: on tablet-tool
proximity-in, if the window's cursor is hidden, call `zwp_tablet_tool_v2.set_cursor(serial, None)`.
Upstream never sets a tablet-tool cursor, so the compositor draws its arrow under the pen.
Drop this patch when winit does it itself (check on every winit bump).
