use crate::camera::BodyCamera;
use crate::display::DisplayMode;
use crate::display_mesh::{Corner, DisplayMesh};
use std::{borrow::Cow, collections::HashMap, rc::Rc, sync::Arc};
use wgpu::util::DeviceExt;
use winit::window::Window;

// Opaque linear-light colours. MSAA resolves partial coverage against the
// surface below; widths are in logical points and scale with the viewport.
const EDGE_INK: [f32; 3] = [0.012; 3];
const EDGE_RIM: [f32; 3] = [0.68; 3];
const EDGE_WIDTH: f32 = 1.25;
const EDGE_RIM_WIDTH: f32 = 2.15;
const HOVER_WIDTH: f32 = 1.9;
const HOVER_RIM_WIDTH: f32 = 3.1;
const SELECTED_WIDTH: f32 = 3.1;
const SELECTED_RIM_WIDTH: f32 = 4.9;
const GRADIENT: [f32; 2] = [1.45, 0.55];

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Keep the standard X/Y/Z hues, using saturated ink on light viewports
/// and brighter strokes on dark ones. Score both ends of the actual gradient.
pub(crate) fn viewport_axis_colours(palette: crate::theme::colours::Palette) -> [[f32; 3]; 3] {
    let dark_ink = [[161, 43, 30], [0, 101, 80], [34, 69, 146]];
    let light_ink = [[255, 128, 97], [69, 223, 168], [137, 183, 255]];
    let [high, low] = GRADIENT.map(|gain| {
        luminance(palette.linear(1).map(|channel| (channel * gain).min(1.)))
    });
    let linear = |rgb: [[u8; 3]; 3]| rgb.map(|colour| colour.map(egui::ecolor::linear_f32_from_gamma_u8));
    let score = |rgb: [[f32; 3]; 3]| {
        rgb.into_iter().map(|colour| {
            let ink = luminance(colour);
            let closest = ink.clamp(low, high);
            (ink.max(closest) + 0.05) / (ink.min(closest) + 0.05)
        }).fold(f32::INFINITY, f32::min)
    };
    let dark = linear(dark_ink);
    let light = linear(light_ink);
    if score(dark) >= score(light) { dark } else { light }
}

#[cfg(test)]
pub(crate) fn assert_grid_axis_contrast(palette: crate::theme::colours::Palette, name: &str) {
    for colour in viewport_axis_colours(palette) {
        let ink = luminance(colour);
        for sample in 0..=100 {
            let gain = GRADIENT[1] + (GRADIENT[0] - GRADIENT[1]) * sample as f32 / 100.;
            let bg = luminance(palette.linear(1).map(|channel| (channel * gain).min(1.)));
            assert!((ink.max(bg) + 0.05) / (ink.min(bg) + 0.05) >= 3., "{name}: {colour:?}");
        }
    }
}

fn selection_ink(accent: [f32; 3]) -> [f32; 3] {
    // Lift dark custom accents towards white while retaining their hue.
    let light = luminance(accent);
    let lift = ((0.48 - light) / (1. - light).max(0.01)).max(0.);
    accent.map(|channel| channel + (1. - channel) * lift)
}

fn edge_needs_rim(palette: crate::theme::colours::Palette, clay: bool) -> bool {
    // The lowest lit directional face is half its linear palette value.
    let dark_face = !clay && (2..=5).any(|i| 0.5 * luminance(palette.linear(i)) < 0.136);
    GRADIENT[1] * luminance(palette.linear(1)) < 0.136 || dark_face
}

#[cfg(test)]
pub(crate) fn assert_viewport_contrast(palette: crate::theme::colours::Palette, name: &str) {
    let contrast = |a: f32, b: f32| (a.max(b) + 0.05) / (a.min(b) + 0.05);
    let has_rim = edge_needs_rim(palette, false);
    let check = |rgb: [f32; 3], gain: f32| {
        let surface = luminance(rgb.map(|v| (v * gain).min(1.)));
        let core = contrast(surface, luminance(EDGE_INK));
        let rim = if has_rim {
            contrast(surface, luminance(EDGE_RIM))
        } else {
            1.
        };
        assert!(core.max(rim) >= 3., "{name}: {surface}");
    };
    for sample in 0..=100 {
        let t = sample as f32 / 100.;
        check(
            palette.linear(1),
            GRADIENT[1] + (GRADIENT[0] - GRADIENT[1]) * t,
        );
        for face in 2..=5 {
            check(palette.linear(face), 0.5 + 0.62 * t);
        }
    }
    assert!(
        contrast(
            luminance(selection_ink(palette.linear(0))),
            luminance(EDGE_INK)
        ) >= 8.
    );
}

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    depth_only: wgpu::RenderPipeline,
    translucent: wgpu::RenderPipeline,
    /// Multisample count for the 3D pass (4 when the adapter supports it).
    samples: u32,
    depth: wgpu::TextureView,
    /// Multisampled colour target, resolved into the swap-chain frame.
    msaa: Option<wgpu::TextureView>,
    ui: egui_wgpu::Renderer,
    /// Bodies, projected and lit on the GPU (`body.wgsl`).
    bodies: BodyPass,
    /// Background, CPU triangles and line ribbons, rewritten each frame into the
    /// same buffer (it only grows) instead of a fresh allocation per frame.
    scratch: Option<wgpu::Buffer>,
}

/// Pipelines and buffers for drawing bodies from their cached meshes.
pub(crate) struct BodyPass {
    pub(crate) shaded: wgpu::RenderPipeline,
    depth_only: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// One camera slot per body, each `stride` bytes apart (the GPU's alignment).
    cameras: wgpu::Buffer,
    cameras_group: wgpu::BindGroup,
    slots: usize,
    stride: u64,
    /// Each shown mesh's triangles on the GPU, uploaded once and kept while shown.
    /// The `Rc` keeps the pointer key valid.
    meshes: HashMap<*const DisplayMesh, (Rc<DisplayMesh>, wgpu::Buffer)>,
}

// Each dynamic offset must be a multiple of the device limit, even when the
// uniform itself is larger than that limit.
fn body_camera_stride(alignment: u32) -> u64 {
    let alignment = u64::from(alignment);
    (std::mem::size_of::<BodyCamera>() as u64).div_ceil(alignment) * alignment
}

#[test]
fn body_camera_slots_use_aligned_dynamic_offsets() {
    let size = std::mem::size_of::<BodyCamera>() as u64;
    for alignment in [16, 64, 128, 256, 512, 1024] {
        let stride = body_camera_stride(alignment);
        let alignment = u64::from(alignment);
        assert!(stride >= size && stride - size < alignment);
        for index in [1, 2, 15, 16, 31] {
            assert_eq!((index * stride) % alignment, 0);
        }
    }
}

impl BodyPass {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("body shading"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(include_str!("body.wgsl"))),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("body camera"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(
                        std::mem::size_of::<BodyCamera>() as u64
                    ),
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("body"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = |write_mask| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("body pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: "vertex",
                    buffers: &[wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Corner>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![
                            0 => Float32x3, 1 => Float32x3, 2 => Uint32, 3 => Uint32
                        ],
                    }],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: "fragment",
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask,
                    })],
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
            })
        };
        let stride = body_camera_stride(device.limits().min_uniform_buffer_offset_alignment);
        let (cameras, cameras_group) = Self::camera_slots(device, &layout, stride, 16);
        Self {
            shaded: pipeline(wgpu::ColorWrites::ALL),
            depth_only: pipeline(wgpu::ColorWrites::empty()),
            layout,
            cameras,
            cameras_group,
            slots: 16,
            stride,
            meshes: HashMap::new(),
        }
    }

    fn camera_slots(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        stride: u64,
        slots: usize,
    ) -> (wgpu::Buffer, wgpu::BindGroup) {
        let cameras = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("body cameras"),
            size: stride * slots as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("body cameras"),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &cameras,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<BodyCamera>() as u64),
                }),
            }],
        });
        (cameras, group)
    }

    /// Upload new meshes, let go of ones no longer shown, and write this frame's
    /// camera for each body. Returns the vertex count per body, in draw order.
    fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &crate::camera::Projection,
    ) -> Vec<(*const DisplayMesh, u32)> {
        self.prepare_with_colour(device, queue, scene, None, false)
    }

    pub(crate) fn prepare_with_colour(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &crate::camera::Projection,
        colour: Option<[f32; 3]>,
        clean: bool,
    ) -> Vec<(*const DisplayMesh, u32)> {
        let shown: std::collections::HashSet<_> =
            scene.bodies.iter().map(|b| Rc::as_ptr(&b.mesh)).collect();
        self.meshes.retain(|key, _| shown.contains(key));
        for body in &scene.bodies {
            self.meshes
                .entry(Rc::as_ptr(&body.mesh))
                .or_insert_with(|| {
                    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("body triangles"),
                        contents: bytemuck::cast_slice(&body.mesh.corners),
                        usage: wgpu::BufferUsages::VERTEX,
                    });
                    (body.mesh.clone(), buffer)
                });
        }
        if scene.bodies.len() > self.slots {
            self.slots = scene.bodies.len().next_power_of_two();
            (self.cameras, self.cameras_group) =
                Self::camera_slots(device, &self.layout, self.stride, self.slots);
        }
        if !scene.bodies.is_empty() {
            let mut bytes = vec![0u8; self.stride as usize * scene.bodies.len()];
            for (slot, body) in bytes
                .chunks_exact_mut(self.stride as usize)
                .zip(&scene.bodies)
            {
                let mut camera = body.view.uniform();
                let face = |f: Option<cad_model::FaceId>| f.map_or(-1., |f| f.0 as f32);
                camera.style[1] = f32::from(u8::from(scene.clay));
                if let Some(y) = body.brass_before_y {
                    camera.depth[2] = y;
                    camera.depth[3] = 1.;
                }
                if let Some([r, g, b]) = colour {
                    camera.colours[..4].fill([r, g, b, 1.]);
                    camera.style[1] = 0.;
                }
                camera.style[2] = if clean { -1. } else { face(body.hovered) };
                camera.style[3] = if clean { -1. } else { face(body.selected_face) };
                let size = std::mem::size_of::<BodyCamera>();
                slot[..size].copy_from_slice(bytemuck::bytes_of(&camera));
            }
            queue.write_buffer(&self.cameras, 0, &bytes);
        }
        scene
            .bodies
            .iter()
            .map(|b| (Rc::as_ptr(&b.mesh), b.mesh.corners.len() as u32))
            .collect()
    }

    /// Draw every body with `pipeline` (shaded, or depth only for wireframe).
    pub(crate) fn draw<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        pipeline: &'a wgpu::RenderPipeline,
        bodies: &[(*const DisplayMesh, u32)],
    ) {
        pass.set_pipeline(pipeline);
        for (index, (key, corners)) in bodies.iter().enumerate() {
            let (_, buffer) = &self.meshes[key];
            pass.set_bind_group(
                0,
                &self.cameras_group,
                &[(index as u64 * self.stride) as u32],
            );
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..*corners, 0..1);
        }
    }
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
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("unsupported surface")?;
        // Scripted UI screenshots read the frame back before it is shown.
        if crate::ui_shot::active()
            && surface.get_capabilities(&adapter).usages.contains(wgpu::TextureUsages::COPY_SRC)
        {
            config.usage |= wgpu::TextureUsages::COPY_SRC;
        }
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
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(concat!(
                include_str!("solid.wgsl"),
                "\n@fragment fn translucent(input: PixelInput) -> @location(0) vec4<f32> { return vec4<f32>(input.color, 0.23); }"
            ))),
        });
        let make_pipeline = |fragment, blend, write_mask, depth_write_enabled, depth_compare| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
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
                    entry_point: fragment,
                    targets: &[Some(wgpu::ColorTargetState {
                        format: config.format,
                        blend,
                        write_mask,
                    })],
                }),
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled,
                    depth_compare,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview: None,
            })
        };
        let pipeline = make_pipeline(
            "fragment",
            None,
            wgpu::ColorWrites::ALL,
            true,
            wgpu::CompareFunction::Less,
        );
        let depth_only = make_pipeline(
            "fragment",
            None,
            wgpu::ColorWrites::empty(),
            true,
            wgpu::CompareFunction::Less,
        );
        let translucent = make_pipeline(
            "translucent",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            wgpu::ColorWrites::ALL,
            false,
            wgpu::CompareFunction::Always,
        );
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
        let bodies = BodyPass::new(&device, config.format, samples);
        Ok(Self {
            bodies,
            scratch: None,
            surface,
            device,
            queue,
            config,
            pipeline,
            depth_only,
            translucent,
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
        style: DisplayMode,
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
        let palette = crate::theme::colours::active();
        let background @ [r, g, b] = palette.linear(1);
        let [top, bottom] = GRADIENT.map(|gain| background.map(|channel| channel * gain));
        let corner = |x: f32, y: f32| {
            let c = if y > 0. { top } else { bottom };
            [x, y, 0.9999, c[0], c[1], c[2]]
        };
        // Reserve the whole frame up front: six corners per ribbon, and model
        // edges drawn at most twice (rim and ink, or hidden and ink).
        let outlines =
            scene.hover_outline.len() + scene.outline.len() + scene.selected_outline.len();
        let mut points = Vec::with_capacity(
            6 + scene.vertices.len()
                + 6 * (scene.background_grid.len()
                    + scene.lines.len()
                    + 2 * scene.model_edges.len()
                    + 2 * outlines),
        );
        points.extend([
            corner(-1., -1.),
            corner(1., -1.),
            corner(1., 1.),
            corner(-1., -1.),
            corner(1., 1.),
            corner(-1., 1.),
        ]);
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
        // Faces worked out on the CPU. X-ray draws them see-through, so they go
        // back to front.
        let face_start = points.len() as u32;
        if style == DisplayMode::Xray {
            let mut triangles: Vec<_> = scene.vertices.chunks_exact(3).collect();
            let depth = |tri: &[[f32; 6]]| tri.iter().map(|v| v[2]).sum::<f32>();
            triangles.sort_by(|a, b| depth(b).total_cmp(&depth(a)));
            points.extend(triangles.into_iter().flatten().copied());
        } else {
            points.extend_from_slice(&scene.vertices);
        }
        let face_end = points.len() as u32;
        for line in &scene.lines {
            points.extend(ribbon(
                line.a,
                line.b,
                line.color,
                line.width * 0.5,
                line.bias,
            ));
        }
        let overlay_end = points.len() as u32;
        let background_light = luminance(background);
        let hidden_ink = if background_light < 0.179 {
            [0.48; 3]
        } else {
            [0.09; 3]
        };
        // Model edges hidden behind faces: faint in wireframe, visible through X-ray.
        if matches!(style, DisplayMode::Wireframe | DisplayMode::Xray) {
            for line in &scene.model_edges {
                let flatten = |[x, y, _]: [f32; 3]| [x, y, 0.004];
                points.extend(ribbon(
                    flatten(line.a),
                    flatten(line.b),
                    hidden_ink,
                    0.53,
                    0.,
                ));
            }
        }
        let hidden_end = points.len() as u32;
        if style == DisplayMode::ShadedEdges && edge_needs_rim(palette, scene.clay) {
            for line in &scene.model_edges {
                points.extend(ribbon(
                    line.a,
                    line.b,
                    EDGE_RIM,
                    EDGE_RIM_WIDTH,
                    line.bias * 0.5,
                ));
            }
        }
        if matches!(style, DisplayMode::ShadedEdges | DisplayMode::Wireframe) {
            let ink = if style == DisplayMode::Wireframe && background_light < 0.179 {
                EDGE_RIM
            } else {
                EDGE_INK
            };
            for line in &scene.model_edges {
                points.extend(ribbon(line.a, line.b, ink, EDGE_WIDTH, line.bias));
            }
        }
        let selected = selection_ink(palette.linear(0));
        for (is_selected, segments) in [
            (false, scene.hover_outline.as_slice()),
            (true, scene.outline.as_slice()),
            (true, scene.selected_outline.as_slice()),
        ] {
            let (width, rim_width, ink, bias) = if is_selected {
                (SELECTED_WIDTH, SELECTED_RIM_WIDTH, selected, 0.0011)
            } else {
                (HOVER_WIDTH, HOVER_RIM_WIDTH, [0.75; 3], 0.0007)
            };
            let at =
                |[x, y, z]: [f32; 3]| [x, y, if style == DisplayMode::Xray { 0.003 } else { z }];
            for (colour, width, bias) in [(EDGE_INK, rim_width, bias), (ink, width, bias + 0.0001)]
            {
                for &[a, b] in segments {
                    points.extend(ribbon(at(a), at(b), colour, width, bias));
                }
            }
        }
        let outline_end = points.len() as u32;
        let bytes: &[u8] = bytemuck::cast_slice(&points);
        if self
            .scratch
            .as_ref()
            .is_none_or(|b| b.size() < bytes.len() as u64)
        {
            self.scratch = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("scene triangles and lines"),
                size: (bytes.len() as u64).next_power_of_two(),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let buffer = self.scratch.as_ref().unwrap();
        self.queue.write_buffer(buffer, 0, bytes);
        let bodies = self.bodies.prepare(&self.device, &self.queue, scene);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: self.msaa.as_ref().unwrap_or(&view),
                    resolve_target: self.msaa.as_ref().map(|_| &view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: r.into(),
                            g: g.into(),
                            b: b.into(),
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
            {
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, buffer.slice(..));
                // Backdrop and grid fill the whole window, behind the glass panels.
                pass.draw(0..backdrop_end, 0..1);
                pass.set_viewport(x, y, w, h, 0., 1.);
                match style {
                    DisplayMode::Wireframe => {
                        // Draw faint edges without depth, then restore surface depth
                        // so only visible edges get the bright pass.
                        pass.draw(face_end..overlay_end, 0..1);
                        pass.set_pipeline(&self.translucent);
                        pass.draw(overlay_end..hidden_end, 0..1);
                        pass.set_pipeline(&self.depth_only);
                        pass.draw(face_start..face_end, 0..1);
                        self.bodies
                            .draw(&mut pass, &self.bodies.depth_only, &bodies);
                        pass.set_vertex_buffer(0, buffer.slice(..));
                        pass.set_pipeline(&self.pipeline);
                        pass.draw(hidden_end..outline_end, 0..1);
                    }
                    DisplayMode::Xray => {
                        pass.draw(face_end..overlay_end, 0..1);
                        pass.set_pipeline(&self.translucent);
                        pass.draw(face_start..face_end, 0..1);
                        pass.set_pipeline(&self.pipeline);
                        pass.draw(overlay_end..outline_end, 0..1);
                    }
                    _ => {
                        self.bodies.draw(&mut pass, &self.bodies.shaded, &bodies);
                        pass.set_vertex_buffer(0, buffer.slice(..));
                        pass.set_pipeline(&self.pipeline);
                        pass.draw(face_start..outline_end, 0..1);
                    }
                }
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
        if let Some(path) = crate::ui_shot::take_shot() {
            match self.read_back(&frame.texture) {
                Ok(rgba) => {
                    let png = crate::offscreen::png(self.config.width, self.config.height, &rgba);
                    match std::fs::write(&path, png) {
                        Ok(()) => println!("UI shot {}", path.display()),
                        Err(e) => eprintln!("UI script: couldn't save {}: {e}", path.display()),
                    }
                }
                Err(e) => eprintln!("UI script: {e}"),
            }
        }
        frame.present();
        Ok(())
    }

    /// Copy a finished frame back to the CPU as RGBA (scripted screenshots only).
    fn read_back(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, String> {
        if !self.config.usage.contains(wgpu::TextureUsages::COPY_SRC) {
            return Err("this display can't be read back".into());
        }
        let (w, h) = (self.config.width, self.config.height);
        let row = (4 * w).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ui shot"),
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::ImageCopyBuffer {
                buffer: &buffer,
                layout: wgpu::ImageDataLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (send, receive) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| { let _ = send.send(r); });
        self.device.poll(wgpu::Maintain::Wait);
        receive.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let data = slice.get_mapped_range();
        let mut pixels = Vec::with_capacity((4 * w * h) as usize);
        for y in 0..h as usize {
            let start = y * row as usize;
            pixels.extend_from_slice(&data[start..start + 4 * w as usize]);
        }
        drop(data);
        buffer.unmap();
        Ok(crate::ui_shot::to_rgba(self.config.format, pixels))
    }
}
