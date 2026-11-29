//! wgpu renderer: clears to paper and draws stroke segments as instanced capsules.

use std::sync::Arc;

use winit::window::Window;

use crate::camera::Camera;
use crate::stroke::Segment;

/// Paper and ink are linear RGB because the surface format is sRGB.
const PAPER: wgpu::Color = wgpu::Color { r: 0.913, g: 0.888, b: 0.823, a: 1.0 };

/// `Globals` in segment.wgsl: 12 f32s.
const GLOBALS_SIZE: u64 = 48;

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    committed: InstanceBuffer,
    active: InstanceBuffer,
}

impl Renderer {
    pub fn new(
        window: Arc<dyn Window>,
        display: Box<dyn wgpu::wgt::WgpuHasDisplayHandle>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle_from_env(display));
        let size = window.surface_size();
        let surface = instance.create_surface(window)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))?;
        let info = adapter.get_info();
        log::info!("adapter: {} ({:?}, driver {})", info.name, info.backend, info.driver_info);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("traco"),
            ..Default::default()
        }))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats.iter().copied().find(|f| f.is_srgb()).unwrap_or(caps.formats[0]);
        // Mailbox shows the newest frame without waiting a full vblank behind the pen.
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let alpha_mode = if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            wgpu::CompositeAlphaMode::Opaque
        } else {
            caps.alpha_modes[0]
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode,
            view_formats: vec![],
        };
        surface.configure(&device, &config);
        log::info!("surface: {format:?}, {present_mode:?}, {}x{}", config.width, config.height);

        let shader = device.create_shader_module(wgpu::include_wgsl!("segment.wgsl"));
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: GLOBALS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("segments"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("segments"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Segment>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2, 1 => Float32x2, 2 => Float32x2, 3 => Float32x4
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let committed = InstanceBuffer::new(&device, "committed", 16 * 1024);
        let active = InstanceBuffer::new(&device, "active", 4 * 1024);
        Ok(Self { surface, device, queue, config, pipeline, globals, bind_group, committed, active })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(&self.device, &self.config);
    }

    pub fn size(&self) -> [f64; 2] {
        [self.config.width as f64, self.config.height as f64]
    }

    fn write_globals(&self, camera: &Camera) {
        let [a, b, c, d, tx, ty] = camera.matrix();
        let data: [f32; 12] = [
            self.config.width as f32,
            self.config.height as f32,
            camera.scale as f32,
            0.0,
            a,
            b,
            c,
            d,
            tx,
            ty,
            0.0,
            0.0,
        ];
        self.queue.write_buffer(&self.globals, 0, bytemuck::cast_slice(&data));
    }

    /// Returns the time spent waiting for a surface texture, for slow-frame diagnostics.
    pub fn render(&mut self, camera: &Camera, committed: &[Segment], active: &[Segment]) -> std::time::Duration {
        self.write_globals(camera);
        self.committed.sync_append(&self.device, &self.queue, committed);
        self.active.replace(&self.device, &self.queue, active);

        let acquire_start = std::time::Instant::now();
        let acquired = self.surface.get_current_texture();
        let acquire = acquire_start.elapsed();
        let frame = match acquired {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return acquire;
            }
            other => {
                log::warn!("skipping frame: {other:?}");
                return acquire;
            }
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("canvas"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(PAPER), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            for buf in [&self.committed, &self.active] {
                if buf.len > 0 {
                    pass.set_vertex_buffer(0, buf.buffer.slice(..));
                    pass.draw(0..6, 0..buf.len as u32);
                }
            }
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(frame);
        acquire
    }
}

struct InstanceBuffer {
    label: &'static str,
    buffer: wgpu::Buffer,
    capacity: usize,
    len: usize,
}

impl InstanceBuffer {
    fn new(device: &wgpu::Device, label: &'static str, capacity: usize) -> Self {
        let buffer = Self::alloc(device, label, capacity);
        Self { label, buffer, capacity, len: 0 }
    }

    fn alloc(device: &wgpu::Device, label: &'static str, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (capacity * std::mem::size_of::<Segment>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn ensure(&mut self, device: &wgpu::Device, needed: usize) -> bool {
        if needed <= self.capacity {
            return false;
        }
        self.capacity = needed.next_power_of_two();
        self.buffer = Self::alloc(device, self.label, self.capacity);
        true
    }

    /// `data` only ever grows (committed strokes), so upload just the new tail.
    fn sync_append(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[Segment]) {
        if data.len() < self.len || self.ensure(device, data.len()) {
            self.len = 0;
        }
        if data.len() > self.len {
            let offset = (self.len * std::mem::size_of::<Segment>()) as u64;
            queue.write_buffer(&self.buffer, offset, bytemuck::cast_slice(&data[self.len..]));
        }
        self.len = data.len();
    }

    fn replace(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[Segment]) {
        self.ensure(device, data.len());
        if !data.is_empty() {
            queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(data));
        }
        self.len = data.len();
    }
}
