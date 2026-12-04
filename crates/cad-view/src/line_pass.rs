//! Lines for offscreen pictures: drafting guides and model edges, drawn as
//! thin ribbons with the viewport's flat-colour shader (`solid.wgsl`), depth
//! tested against the parts so nothing is drawn through them.
use crate::camera::Line;
use wgpu::util::DeviceExt;

pub(crate) struct LinePass {
    pipeline: wgpu::RenderPipeline,
}

/// Ribbons for `lines` in a `size` picture: two triangles per line, each
/// corner `[x, y, depth, r, g, b]` in clip space. Widths are pixels.
pub(crate) fn ribbons(lines: &[Line], size: [u32; 2]) -> Vec<[f32; 6]> {
    let (w, h) = (size[0] as f32, size[1] as f32);
    let mut out = Vec::with_capacity(lines.len() * 6);
    for line in lines {
        let (a, b) = (line.a, line.b);
        // In pixels, so the width doesn't stretch with the picture's shape.
        let dir = [(b[0] - a[0]) * w * 0.5, (b[1] - a[1]) * h * 0.5];
        let len = dir[0].hypot(dir[1]);
        if len < 1e-6 {
            continue;
        }
        let half = line.width * 0.5;
        let side = [-dir[1] / len * half, dir[0] / len * half];
        let corner = |p: [f32; 3], sign: f32| {
            [
                p[0] + sign * side[0] * 2. / w,
                p[1] + sign * side[1] * 2. / h,
                (p[2] - line.bias).max(0.),
                line.color[0],
                line.color[1],
                line.color[2],
            ]
        };
        let [a0, a1, b0, b1] = [corner(a, -1.), corner(a, 1.), corner(b, -1.), corner(b, 1.)];
        out.extend([a0, b0, b1, a0, b1, a1]);
    }
    out
}

impl LinePass {
    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat, samples: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("offscreen lines"),
            source: wgpu::ShaderSource::Wgsl(include_str!("solid.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("offscreen lines"),
            bind_group_layouts: &[],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("offscreen lines"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vertex",
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<[f32; 6]>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fragment",
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                // Lines don't hide each other, but parts hide them.
                depth_write_enabled: false,
                depth_compare: wgpu::CompareFunction::LessEqual,
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: samples, ..Default::default() },
            multiview: None,
        });
        Self { pipeline }
    }

    /// Upload the ribbons; draw them with [`LinePass::draw`].
    pub(crate) fn buffer(device: &wgpu::Device, ribbons: &[[f32; 6]]) -> Option<wgpu::Buffer> {
        (!ribbons.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("offscreen line ribbons"),
                contents: bytemuck::cast_slice(ribbons),
                usage: wgpu::BufferUsages::VERTEX,
            })
        })
    }

    pub(crate) fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, buffer: &'a wgpu::Buffer, count: u32) {
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..count, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ribbon_is_as_wide_as_asked_in_pixels() {
        let line = Line { a: [-0.5, 0., 0.5], b: [0.5, 0., 0.5], color: [1., 0., 0.], width: 4., bias: 0. };
        let r = ribbons(&[line], [1000, 500]);
        assert_eq!(r.len(), 6);
        // Across a horizontal line, the corners are 4 px apart: 4 / 500 × 2 in clip y.
        let spread = r.iter().map(|v| v[1]).fold(f32::MIN, f32::max) - r.iter().map(|v| v[1]).fold(f32::MAX, f32::min);
        assert!((spread - 4. * 2. / 500.).abs() < 1e-6, "{spread}");
        assert!(ribbons(&[Line { b: line.a, ..line }], [100, 100]).is_empty());
    }
}
