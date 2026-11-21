use std::{borrow::Cow, sync::Arc};
use wgpu::util::DeviceExt;
use winit::window::Window;

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    depth: wgpu::TextureView,
    ui: egui_wgpu::Renderer,
}
fn depth(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("viewport depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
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
            multisample: Default::default(),
            multiview: None,
        });
        let depth = depth(&device, config.width, config.height);
        let ui = egui_wgpu::Renderer::new(&device, config.format, None, 1);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            depth,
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
        self.depth = depth(&self.device, w, h);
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
        let mut points = scene.vertices.clone();
        // Two-pixel silhouette ribbons share the solid depth buffer. Foreground
        // geometry hides the outline of a selected body behind it.
        for &[a, b] in &scene.outline {
            let dir = egui::vec2((b[0] - a[0]) * w, (b[1] - a[1]) * h);
            if dir.length_sq() < 1e-8 {
                continue;
            }
            let unit = dir.normalized();
            let vertex = |p: [f32; 3], side: f32| {
                [
                    p[0] - unit.y * side * 2.2 * pixels / w,
                    p[1] + unit.x * side * 2.2 * pixels / h,
                    (p[2] - 0.0003).max(0.),
                    1.,
                    0.74,
                    0.25,
                ]
            };
            let [a0, a1, b0, b1] = [vertex(a, -1.), vertex(a, 1.), vertex(b, -1.), vertex(b, 1.)];
            points.extend([a0, b0, b1, a0, b1, a1]);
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
                    view: &view,
                    resolve_target: None,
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
                pass.set_viewport(x, y, w, h, 0., 1.);
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                pass.draw(0..points.len() as u32, 0..1);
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
