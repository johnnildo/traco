//! traço — pen drawing app. M1: infinite canvas with touch pan / zoom / rotate and palm rejection.

mod camera;
mod gesture;
mod render;
mod stroke;

use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::event::{
    ButtonSource, ElementState, FingerId, MouseButton, MouseScrollDelta, PointerKind, PointerSource,
    TabletToolButton, TabletToolData, TabletToolKind, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::wayland::WindowAttributesWayland;
use winit::window::{Window, WindowAttributes, WindowId};

use camera::Camera;
use gesture::{Action, Gestures};
use render::Renderer;
use stroke::{Brush, Sample, Segment, Stroke};

const PEN: Brush = Brush {
    max_radius: 5.0,
    min_frac: 0.08,
    gamma: 1.8,
    // #1d2433 in linear RGB
    color: [0.012, 0.018, 0.033, 1.0],
};

/// Mouse has no pressure; draw it at mid pressure so the app is usable without a pen.
const MOUSE_PRESSURE: f32 = 0.5;

struct App {
    log_input: bool,
    start: Instant,
    running: Option<Running>,
}

struct Running {
    window: Arc<dyn Window>,
    renderer: Renderer,
    camera: Camera,
    gestures: Gestures<FingerId>,
    committed: Vec<Segment>,
    active: Option<Stroke>,
    active_segments: Vec<Segment>,
    mouse_down: bool,
    /// Middle-button drag pans, for testing with a mouse.
    mouse_pan: bool,
    mouse_pos: [f64; 2],
}

impl App {
    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }
}

fn tool_pressure(data: &TabletToolData) -> f32 {
    data.force.map(|f| f.normalized(data.angle) as f32).unwrap_or(MOUSE_PRESSURE)
}

fn describe(data: &TabletToolData) -> String {
    let p = data.force.map(|f| format!("{:.3}", f.normalized(data.angle))).unwrap_or("-".into());
    let tilt = data.tilt.map(|t| format!("{:+},{:+}", t.x, t.y)).unwrap_or("-".into());
    format!("pressure {p} tilt {tilt}")
}

impl Running {
    fn sample(&self, x: f64, y: f64, pressure: f32, tilt: [f32; 2], t: f64) -> Sample {
        let [wx, wy] = self.camera.to_world([x, y]);
        Sample { x: wx as f32, y: wy as f32, pressure, tilt, t }
    }

    fn begin(&mut self, s: Sample) {
        self.active = Some(Stroke::new(PEN, s, self.camera.scale as f32));
        self.retessellate();
    }

    fn extend(&mut self, s: Sample) {
        if let Some(stroke) = &mut self.active {
            stroke.push(s);
            self.retessellate();
        }
    }

    /// Returns (samples, mean gap ms, min gap ms) for the input log.
    fn end(&mut self) -> Option<(usize, f64, f64)> {
        let stroke = self.active.take()?;
        stroke.tessellate(&mut self.committed);
        self.active_segments.clear();
        self.window.request_redraw();
        let gaps: Vec<f64> = stroke.samples.windows(2).map(|w| (w[1].t - w[0].t) * 1000.0).collect();
        let mean = if gaps.is_empty() { 0.0 } else { gaps.iter().sum::<f64>() / gaps.len() as f64 };
        let min = gaps.iter().copied().fold(f64::INFINITY, f64::min);
        Some((stroke.samples.len(), mean, min))
    }

    fn retessellate(&mut self) {
        self.active_segments.clear();
        if let Some(stroke) = &self.active {
            stroke.tessellate(&mut self.active_segments);
        }
        self.window.request_redraw();
    }

    fn center(&self) -> [f64; 2] {
        let [w, h] = self.renderer.size();
        [w * 0.5, h * 0.5]
    }

    /// Applies a gesture action; returns a line for the input log.
    fn apply(&mut self, action: Action) -> Option<String> {
        let line = match action {
            Action::Pan(d) => {
                self.camera.pan(d);
                None
            }
            Action::Pinch(p) => {
                self.camera.pinch(p.from, p.to, p.factor, p.turn);
                None
            }
            Action::Restore(cam) => {
                self.camera = cam;
                Some("palm: gesture cancelled, view restored".to_string())
            }
            Action::DoubleTapTwoFingers => {
                let c = self.center();
                self.camera.set_angle_about(c, 0.0);
                Some("two-finger double tap: rotation reset".to_string())
            }
            // Undo / redo arrive in M2.
            Action::Tap { fingers } => Some(format!("{fingers}-finger tap")),
        };
        self.window.request_redraw();
        line
    }
}

impl ApplicationHandler for App {
    fn can_create_surfaces(&mut self, event_loop: &dyn ActiveEventLoop) {
        if self.running.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title("traço")
            .with_maximized(true)
            .with_platform_attributes(Box::new(WindowAttributesWayland::default().with_name("traco", "")));
        let window: Arc<dyn Window> = match event_loop.create_window(attrs) {
            Ok(w) => Arc::from(w),
            Err(e) => {
                eprintln!("traco: cannot create window: {e}");
                event_loop.exit();
                return;
            }
        };
        log::info!("scale factor {}", window.scale_factor());
        // The pen tip is the cursor; an arrow under it hides the stroke being drawn.
        window.set_cursor_visible(false);
        let renderer = match Renderer::new(window.clone(), Box::new(event_loop.owned_display_handle())) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("traco: cannot start the renderer: {e}");
                event_loop.exit();
                return;
            }
        };
        window.request_redraw();
        self.running = Some(Running {
            window,
            renderer,
            camera: Camera::default(),
            gestures: Gestures::default(),
            committed: Vec::new(),
            active: None,
            active_segments: Vec::new(),
            mouse_down: false,
            mouse_pan: false,
            mouse_pos: [0.0, 0.0],
        });
    }

    fn window_event(&mut self, event_loop: &dyn ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let t = self.now();
        let log_input = self.log_input;
        let Some(run) = self.running.as_mut() else { return };
        let mut lines: Vec<String> = Vec::new();

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::SurfaceResized(size) => {
                run.renderer.resize(size.width, size.height);
                run.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let started = Instant::now();
                let acquire = run.renderer.render(&run.camera, &run.committed, &run.active_segments);
                let total = started.elapsed();
                // Always reported: a frame this slow is a bug whether or not input logging is on.
                if total.as_millis() >= 50 {
                    log::warn!(
                        "slow frame: {:.0} ms (waiting for the surface {:.0} ms), {} segments, zoom {:.2}",
                        total.as_secs_f64() * 1000.0,
                        acquire.as_secs_f64() * 1000.0,
                        run.committed.len() + run.active_segments.len(),
                        run.camera.scale
                    );
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Named(NamedKey::Home) => {
                        run.camera = Camera::default();
                        run.window.request_redraw();
                    }
                    Key::Character(c) if c.eq_ignore_ascii_case("c") => {
                        run.committed.clear();
                        run.window.request_redraw();
                    }
                    Key::Character(c) if c.eq_ignore_ascii_case("r") => {
                        let center = run.center();
                        run.camera.set_angle_about(center, 0.0);
                        run.window.request_redraw();
                    }
                    _ => {}
                }
            }
            WindowEvent::PointerEntered { position, kind, .. } => {
                if log_input {
                    lines.push(format!("enter {kind:?} at {:.1},{:.1}", position.x, position.y));
                }
                if let PointerKind::TabletTool(_) = kind
                    && let Some(action) = run.gestures.pen_proximity(true, t)
                {
                    lines.extend(run.apply(action));
                }
            }
            WindowEvent::PointerLeft { kind, .. } => {
                if log_input {
                    lines.push(format!("leave {kind:?}"));
                }
                match kind {
                    PointerKind::TabletTool(_) => {
                        run.gestures.pen_proximity(false, t);
                        if let Some(stats) = run.end() {
                            lines.push(stroke_line(stats, "pen left"));
                        }
                    }
                    PointerKind::Mouse => {
                        run.mouse_down = false;
                        run.mouse_pan = false;
                        run.end();
                    }
                    // Leaving without a release means the compositor cancelled the touch.
                    PointerKind::Touch(finger) => {
                        if let Some(action) = run.gestures.up(finger, t) {
                            lines.extend(run.apply(action));
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::PointerButton { state, position, button, .. } => {
                let down = state == ElementState::Pressed;
                let pos = [position.x, position.y];
                match button {
                    ButtonSource::TabletTool { kind, button, data } => {
                        if log_input {
                            lines.push(format!("tool {kind:?} {button:?} {state:?} at {:.1},{:.1} {}", pos[0], pos[1], describe(&data)));
                        }
                        if kind == TabletToolKind::Pen && button == TabletToolButton::Contact {
                            if down {
                                let tilt = data.tilt.map(|t| [t.x as f32, t.y as f32]).unwrap_or([0.0; 2]);
                                let s = run.sample(pos[0], pos[1], tool_pressure(&data), tilt, t);
                                run.begin(s);
                            } else if let Some(stats) = run.end() {
                                lines.push(stroke_line(stats, "lifted"));
                            }
                        }
                    }
                    ButtonSource::Touch { finger_id, .. } => {
                        if log_input {
                            lines.push(format!("touch {finger_id:?} {state:?} at {:.1},{:.1}", pos[0], pos[1]));
                        }
                        if down {
                            run.gestures.down(finger_id, pos, t, &run.camera);
                        } else {
                            if let Some(action) = run.gestures.up(finger_id, t) {
                                lines.extend(run.apply(action));
                            }
                            if log_input {
                                let c = run.camera;
                                lines.push(format!("view: zoom {:.2} angle {:.1} deg", c.scale, c.angle.to_degrees()));
                            }
                        }
                    }
                    ButtonSource::Mouse(MouseButton::Left) => {
                        run.mouse_down = down;
                        if down {
                            let s = run.sample(pos[0], pos[1], MOUSE_PRESSURE, [0.0; 2], t);
                            run.begin(s);
                        } else {
                            run.end();
                        }
                    }
                    ButtonSource::Mouse(MouseButton::Middle) => run.mouse_pan = down,
                    other => {
                        if log_input {
                            lines.push(format!("button {other:?} {state:?} at {:.1},{:.1}", pos[0], pos[1]));
                        }
                    }
                }
            }
            WindowEvent::PointerMoved { position, source, .. } => {
                let pos = [position.x, position.y];
                match source {
                    PointerSource::TabletTool { kind, data } => {
                        if log_input {
                            lines.push(format!("move {kind:?} {:.1},{:.1} {}", pos[0], pos[1], describe(&data)));
                        }
                        if kind == TabletToolKind::Pen {
                            let tilt = data.tilt.map(|t| [t.x as f32, t.y as f32]).unwrap_or([0.0; 2]);
                            let s = run.sample(pos[0], pos[1], tool_pressure(&data), tilt, t);
                            run.extend(s);
                        }
                    }
                    PointerSource::Touch { finger_id, .. } => {
                        if log_input {
                            lines.push(format!("touch {finger_id:?} move {:.1},{:.1}", pos[0], pos[1]));
                        }
                        if let Some(action) = run.gestures.moved(finger_id, pos, t) {
                            lines.extend(run.apply(action));
                        }
                    }
                    PointerSource::Mouse => {
                        let prev = run.mouse_pos;
                        run.mouse_pos = pos;
                        if run.mouse_pan {
                            run.camera.pan([pos[0] - prev[0], pos[1] - prev[1]]);
                            run.window.request_redraw();
                        } else if run.mouse_down {
                            let s = run.sample(pos[0], pos[1], MOUSE_PRESSURE, [0.0; 2], t);
                            run.extend(s);
                        }
                    }
                    other => {
                        if log_input {
                            lines.push(format!("move {other:?}"));
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y as f64,
                    MouseScrollDelta::PixelDelta(p) => p.y / 40.0,
                    _ => 0.0,
                };
                run.camera.zoom_about(run.mouse_pos, 1.15f64.powf(notches));
                run.window.request_redraw();
            }
            _ => {}
        }

        if log_input {
            let ms = self.now() * 1000.0;
            for l in lines {
                println!("{ms:10.3} {l}");
            }
        }
    }
}

fn stroke_line((samples, mean, min): (usize, f64, f64), why: &str) -> String {
    format!("stroke end ({why}): {samples} samples, mean gap {mean:.1} ms, min gap {min:.1} ms")
}

fn main() {
    let mut log_input = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--log-input" => log_input = true,
            "-h" | "--help" => {
                println!("usage: traco [--log-input]\n  --log-input  print every pen, touch and mouse event");
                println!("touch: one finger pans, two fingers pan/zoom/rotate, two-finger double tap resets rotation");
                println!("keys: C clears the canvas, R resets rotation, Home resets the view, Esc quits");
                return;
            }
            other => {
                eprintln!("traco: unknown argument {other} (try --help)");
                std::process::exit(2);
            }
        }
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("traco=info,wgpu=warn")).init();

    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("traco: cannot connect to the display: {e}");
            std::process::exit(1);
        }
    };
    let app = App { log_input, start: Instant::now(), running: None };
    if let Err(e) = event_loop.run_app(app) {
        eprintln!("traco: {e}");
        std::process::exit(1);
    }
}
