use std::{borrow::Cow, sync::Arc};
use wgpu::util::DeviceExt;
use winit::window::Window;

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    /// Multisample count for the 3D pass (4 when the adapter supports it).
    samples: u32,
    depth: wgpu::TextureView,
    /// Multisampled colour target, resolved into the swap-chain frame.
    msaa: Option<wgpu::TextureView>,
    ui: egui_wgpu::Renderer,
}

fn target(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    samples: u32,
    width: u32,
    height: u32,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("viewport target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
        .create_view(&Default::default())
}
impl Renderer {
    pub async fn new(window: Arc<Window>) -> Result<Self, Box<dyn std::error::Error>> {
        let size = window.inner_size();
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .ok_or("no compatible graphics adapter")?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await?;
        let config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("unsupported surface")?;
        surface.configure(&device, &config);
        // Smooth edges: 4x MSAA where the colour format allows it.
        let samples = if adapter
            .get_texture_format_features(config.format)
            .flags
            .sample_count_supported(4)
        {
            4
        } else {
            1
        };
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("solid shading"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("solid.wgsl"))),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("solid pipeline"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vertex",
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: 24,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0=>Float32x3,1=>Float32x3],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fragment",
                targets: &[Some(config.format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview: None,
        });
        let depth = target(
            &device,
            wgpu::TextureFormat::Depth32Float,
            samples,
            config.width,
            config.height,
        );
        let msaa = (samples > 1)
            .then(|| target(&device, config.format, samples, config.width, config.height));
        let ui = egui_wgpu::Renderer::new(&device, config.format, None, 1);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            samples,
            depth,
            msaa,
            ui,
        })
    }
    pub fn resize(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
        self.depth = target(
            &self.device,
            wgpu::TextureFormat::Depth32Float,
            self.samples,
            w,
            h,
        );
        self.msaa = (self.samples > 1)
            .then(|| target(&self.device, self.config.format, self.samples, w, h));
    }
    pub fn draw(
        &mut self,
        scene: &crate::camera::Projection,
        viewport: egui::Rect,
        ctx: &egui::Context,
        output: egui::FullOutput,
    ) -> Result<(), wgpu::SurfaceError> {
        for (id, delta) in &output.textures_delta.set {
            self.ui
                .update_texture(&self.device, &self.queue, *id, delta);
        }
        let frame = self.surface.get_current_texture()?;
        let view = frame.texture.create_view(&Default::default());
        let pixels = output.pixels_per_point;
        let x = (viewport.min.x * pixels).clamp(0., self.config.width as f32 - 1.);
        let y = (viewport.min.y * pixels).clamp(0., self.config.height as f32 - 1.);
        let w = (viewport.width() * pixels).clamp(1., self.config.width as f32 - x);
        let h = (viewport.height() * pixels).clamp(1., self.config.height as f32 - y);
        // Background: a soft vertical gradient at the far plane of the viewport.
        let [r, g, b] = crate::camera::BACKGROUND;
        let (top, bottom) = (
            [r * 1.45, g * 1.45, b * 1.45],
            [r * 0.55, g * 0.55, b * 0.55],
        );
        let corner = |x: f32, y: f32| {
            let c = if y > 0. { top } else { bottom };
            [x, y, 0.9999, c[0], c[1], c[2]]
        };
        let mut points = vec![
            corner(-1., -1.),
            corner(1., -1.),
            corner(1., 1.),
            corner(-1., -1.),
            corner(1., 1.),
            corner(-1., 1.),
        ];
        let full = [self.config.width as f32, self.config.height as f32];
        let to_full = |[cx, cy, depth]: [f32; 3]| {
            [
                (2. * x + (cx + 1.) * w) / full[0] - 1.,
                1. - (2. * y + (1. - cy) * h) / full[1],
                depth,
            ]
        };
        // Grid and geometry share a depth buffer. Only the grid and backdrop
        // extend below the toolbar and side panels.
        let ribbon = |a: [f32; 3], b: [f32; 3], color: [f32; 3], width: f32, bias: f32| {
            let dir = egui::vec2((b[0] - a[0]) * w, (b[1] - a[1]) * h);
            if dir.length_sq() < 1e-8 {
                return [[0.; 6]; 6];
            }
            let side = dir.normalized().rot90() * width * pixels;
            let vertex = |p: [f32; 3], sign: f32| {
                [
                    p[0] + sign * side.x / w,
                    p[1] + sign * side.y / h,
                    (p[2] - bias).max(0.),
                    color[0],
                    color[1],
                    color[2],
                ]
            };
            let [a0, a1, b0, b1] = [vertex(a, -1.), vertex(a, 1.), vertex(b, -1.), vertex(b, 1.)];
            [a0, b0, b1, a0, b1, a1]
        };
        for line in &scene.background_grid {
            points.extend(
                ribbon(line.a, line.b, line.color, line.width * 0.5, line.bias).map(
                    |[a, b, z, r, g, b2]| {
                        let [x, y, z] = to_full([a, b, z]);
                        [x, y, z, r, g, b2]
                    },
                ),
            );
        }
        let backdrop_end = points.len() as u32;
        points.extend_from_slice(&scene.vertices);
        for line in &scene.lines {
            points.extend(ribbon(
                line.a,
                line.b,
                line.color,
                line.width * 0.5,
                line.bias,
            ));
        }
        for &[a, b] in &scene.outline {
            points.extend(ribbon(a, b, [1., 0.74, 0.25], 1.1, 0.0008));
        }
        let buffer = (!points.is_empty()).then(|| {
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("scene triangles"),
                    contents: bytemuck::cast_slice(&points),
                    usage: wgpu::BufferUsages::VERTEX,
                })
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.msaa.as_ref().unwrap_or(&view),
                    resolve_target: self.msaa.as_ref().map(|_| &view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.024,
                            g: 0.034,
                            b: 0.044,
                            a: 1.,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if let Some(buffer) = &buffer {
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..backdrop_end, 0..1);
                pass.set_viewport(x, y, w, h, 0., 1.);
                pass.draw(backdrop_end..points.len() as u32, 0..1);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point: output.pixels_per_point,
        };
        let paint = ctx.tessellate(output.shapes, output.pixels_per_point);
        let uploads =
            self.ui
                .update_buffers(&self.device, &self.queue, &mut encoder, &paint, &screen);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("inspector"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.ui.render(&mut pass, &paint, &screen);
        }
        self.queue
            .submit(uploads.into_iter().chain([encoder.finish()]));
        for id in &output.textures_delta.free {
            self.ui.free_texture(id);
        }
        frame.present();
        Ok(())
    }
}
