//! traço — pen drawing app. M0: pressure-sensitive strokes on a fixed canvas.

mod render;
mod stroke;

use std::sync::Arc;
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::event::{
    ButtonSource, ElementState, MouseButton, PointerKind, PointerSource, TabletToolButton,
    TabletToolData, TabletToolKind, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::platform::wayland::WindowAttributesWayland;
use winit::window::{Window, WindowAttributes, WindowId};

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
    committed: Vec<Segment>,
    active: Option<Stroke>,
    active_segments: Vec<Segment>,
    mouse_down: bool,
}

impl App {
    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn log(&self, msg: std::fmt::Arguments) {
        if self.log_input {
            println!("{:10.3} {msg}", self.now() * 1000.0);
        }
    }
}

fn tool_sample(x: f64, y: f64, data: &TabletToolData, t: f64) -> Sample {
    let pressure = data.force.map(|f| f.normalized(data.angle) as f32).unwrap_or(MOUSE_PRESSURE);
    let tilt = data.tilt.map(|t| [t.x as f32, t.y as f32]).unwrap_or([0.0, 0.0]);
    Sample { x: x as f32, y: y as f32, pressure, tilt, t }
}

fn describe(data: &TabletToolData) -> String {
    let p = data.force.map(|f| format!("{:.3}", f.normalized(data.angle))).unwrap_or("-".into());
    let tilt = data.tilt.map(|t| format!("{:+},{:+}", t.x, t.y)).unwrap_or("-".into());
    format!("pressure {p} tilt {tilt}")
}

impl Running {
    fn begin(&mut self, s: Sample) {
        self.active = Some(Stroke::new(PEN, s));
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
            committed: Vec::new(),
            active: None,
            active_segments: Vec::new(),
            mouse_down: false,
        });
    }

    fn window_event(&mut self, event_loop: &dyn ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let t = self.now();
        let log_input = self.log_input;
        let Some(run) = self.running.as_mut() else { return };
        // Logging borrows `self`, so collect the line and print it after `run` is done.
        let mut line: Option<String> = None;

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::SurfaceResized(size) => {
                run.renderer.resize(size.width, size.height);
                run.window.request_redraw();
            }
            WindowEvent::RedrawRequested => run.renderer.render(&run.committed, &run.active_segments),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Character(c) if c.eq_ignore_ascii_case("c") => {
                        run.committed.clear();
                        run.window.request_redraw();
                    }
                    _ => {}
                }
            }
            WindowEvent::PointerEntered { position, kind, .. } => {
                if log_input {
                    line = Some(format!("enter {kind:?} at {:.1},{:.1}", position.x, position.y));
                }
            }
            WindowEvent::PointerLeft { kind, .. } => {
                if log_input {
                    line = Some(format!("leave {kind:?}"));
                }
                if matches!(kind, PointerKind::TabletTool(_) | PointerKind::Mouse) {
                    run.mouse_down = false;
                    if let Some(stats) = run.end() {
                        line = Some(stroke_line(stats, "pointer left"));
                    }
                }
            }
            WindowEvent::PointerButton { state, position, button, .. } => {
                let down = state == ElementState::Pressed;
                match button {
                    ButtonSource::TabletTool { kind, button, data } => {
                        if log_input {
                            line = Some(format!(
                                "tool {kind:?} {button:?} {state:?} at {:.1},{:.1} {}",
                                position.x,
                                position.y,
                                describe(&data)
                            ));
                        }
                        if kind == TabletToolKind::Pen && button == TabletToolButton::Contact {
                            if down {
                                run.begin(tool_sample(position.x, position.y, &data, t));
                            } else if let Some(stats) = run.end() {
                                line = Some(format!("{}\n{:10.3} {}", line.unwrap_or_default(), t * 1000.0, stroke_line(stats, "lifted")));
                            }
                        }
                    }
                    ButtonSource::Mouse(MouseButton::Left) => {
                        run.mouse_down = down;
                        if down {
                            let s = Sample { x: position.x as f32, y: position.y as f32, pressure: MOUSE_PRESSURE, tilt: [0.0; 2], t };
                            run.begin(s);
                        } else {
                            run.end();
                        }
                    }
                    other => {
                        if log_input {
                            line = Some(format!("button {other:?} {state:?} at {:.1},{:.1}", position.x, position.y));
                        }
                    }
                }
            }
            WindowEvent::PointerMoved { position, source, .. } => match source {
                PointerSource::TabletTool { kind, data } => {
                    if log_input {
                        line = Some(format!("move {kind:?} {:.1},{:.1} {}", position.x, position.y, describe(&data)));
                    }
                    if kind == TabletToolKind::Pen {
                        run.extend(tool_sample(position.x, position.y, &data, t));
                    }
                }
                PointerSource::Mouse => {
                    if run.mouse_down {
                        let s = Sample { x: position.x as f32, y: position.y as f32, pressure: MOUSE_PRESSURE, tilt: [0.0; 2], t };
                        run.extend(s);
                    }
                }
                PointerSource::Touch { finger_id, force } => {
                    if log_input {
                        line = Some(format!("touch {finger_id:?} {:.1},{:.1} force {force:?}", position.x, position.y));
                    }
                }
                other => {
                    if log_input {
                        line = Some(format!("move {other:?}"));
                    }
                }
            },
            _ => {}
        }

        if let Some(l) = line {
            self.log(format_args!("{l}"));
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
                println!("keys: C clears the canvas, Esc quits");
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
