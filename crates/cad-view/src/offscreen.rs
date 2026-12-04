//! Clean offscreen image export through the same GPU body pass as the viewport.
use crate::{
    camera::{self, Camera, Projection, View},
    display_mesh::DisplayMeshes,
    render::BodyPass,
};
use std::{fs, path::PathBuf, sync::mpsc};

#[derive(Clone, Debug)]
pub struct RenderOptions {
    pub width: u32,
    pub height: u32,
    /// sRGB background; alpha must be 0 or 255.
    pub background: [u8; 4],
    /// An optional single sRGB material colour for all faces.
    pub body_colour: Option<[u8; 3]>,
    /// Also draw the scene's lines (drafting guides) and model edges, hidden
    /// behind faces. Off: solid geometry only.
    pub lines: bool,
}
impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 1024,
            background: [27, 31, 37, 255],
            body_colour: None,
            lines: false,
        }
    }
}
fn srgb(v: u8) -> f32 {
    let x = v as f32 / 255.;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
fn linear_to_u8(x: f32) -> u8 {
    let x = x.clamp(0., 1.);
    let x = if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    };
    (x * 255.).round() as u8
}
pub fn render_png(scene: &Projection, options: &RenderOptions) -> Result<Vec<u8>, String> {
    let rgba = render_rgba(scene, options)?;
    Ok(png(options.width, options.height, &rgba))
}

/// The picture's pixels: width × height × 4 bytes, top row first, sRGB,
/// straight alpha.
pub fn render_rgba(scene: &Projection, options: &RenderOptions) -> Result<Vec<u8>, String> {
    if options.width == 0 || options.height == 0 || options.width > 4096 || options.height > 4096 {
        return Err("Image dimensions must be between 1 and 4096 pixels".into());
    }
    if !matches!(options.background[3], 0 | 255) {
        return Err("Use either an opaque or transparent background".into());
    }
    if !scene.vertices.is_empty() {
        return Err("CPU-only simulation and X-ray triangles are not supported yet".into());
    }
    let (width, height) = (options.width, options.height);
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
    }))
    .ok_or("No graphics adapter available")?;
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default(), None))
            .map_err(|e| format!("Could not open graphics device: {e}"))?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let flags = adapter.get_texture_format_features(format).flags;
    let samples = if flags.sample_count_supported(4) {
        4
    } else {
        1
    };
    let extent = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = |format, samples, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("render image"),
            size: extent,
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let colour = texture(
        format,
        1,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let view = colour.create_view(&Default::default());
    let msaa =
        (samples > 1).then(|| texture(format, samples, wgpu::TextureUsages::RENDER_ATTACHMENT));
    let msaa_view = msaa.as_ref().map(|x| x.create_view(&Default::default()));
    let depth = texture(
        wgpu::TextureFormat::Depth32Float,
        samples,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let depth_view = depth.create_view(&Default::default());
    let mut bodies = BodyPass::new(&device, format, samples);
    let rgb = options.body_colour.map(|c| c.map(srgb));
    let body_buffers = bodies.prepare_with_colour(&device, &queue, scene, rgb, true);
    let lines = crate::line_pass::LinePass::new(&device, format, samples);
    let ribbons = if options.lines {
        let mut all = scene.model_edges.clone();
        all.extend(scene.lines.iter().cloned());
        crate::line_pass::ribbons(&all, [width, height])
    } else {
        Vec::new()
    };
    let ribbon_buffer = crate::line_pass::LinePass::buffer(&device, &ribbons);
    let stride = ((width * 4 + 255) / 256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("render image readback"),
        size: u64::from(stride) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let bg = options.background;
        let clear = if bg[3] == 0 {
            wgpu::Color::TRANSPARENT
        } else {
            wgpu::Color {
                r: srgb(bg[0]) as f64,
                g: srgb(bg[1]) as f64,
                b: srgb(bg[2]) as f64,
                a: 1.,
            }
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("offscreen model"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: msaa_view.as_ref().unwrap_or(&view),
                resolve_target: msaa_view.as_ref().map(|_| &view),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        bodies.draw(&mut pass, &bodies.shaded, &body_buffers);
        if let Some(buffer) = &ribbon_buffer {
            lines.draw(&mut pass, buffer, ribbons.len() as u32);
        }
    }
    encoder.copy_texture_to_buffer(
        wgpu::ImageCopyTexture {
            texture: &colour,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::ImageCopyBuffer {
            buffer: &buffer,
            layout: wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        extent,
    );
    queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    let (tx, rx) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    device.poll(wgpu::Maintain::Wait);
    rx.recv()
        .map_err(|e| format!("Image readback interrupted: {e}"))?
        .map_err(|e| format!("Image readback failed: {e}"))?;
    let mapped = slice.get_mapped_range();
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for row in mapped.chunks_exact(stride as usize).take(height as usize) {
        rgba.extend_from_slice(&row[..width as usize * 4]);
    }
    drop(mapped);
    buffer.unmap();
    // Resolved MSAA edges are premultiplied in linear light; PNG stores straight alpha.
    if options.background[3] == 0 && samples > 1 {
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3] as f32 / 255.;
            if a > 0. && a < 1. {
                for c in &mut px[..3] {
                    *c = linear_to_u8(srgb(*c) / a);
                }
            }
        }
    }
    Ok(rgba)
}

// PNG using uncompressed DEFLATE blocks: no runtime encoder dependency.
pub(crate) fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc = !0u32;
        for &b in kind.iter().chain(data) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
            }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    }
    let mut raw = Vec::with_capacity(rgba.len() + height as usize);
    for row in rgba.chunks_exact(width as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    let mut z = vec![0x78, 0x01];
    let n = raw.chunks(65535).len();
    for (i, block) in raw.chunks(65535).enumerate() {
        z.push(u8::from(i + 1 == n));
        let len = block.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(block);
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn hex(value: &str) -> Result<[u8; 3], String> {
    let s = value.strip_prefix('#').unwrap_or(value);
    if s.len() != 6 || !s.is_ascii() {
        return Err("Colour must be RRGGBB".into());
    }
    let mut v = [0; 3];
    for i in 0..3 {
        v[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).map_err(|_| "Colour must be RRGGBB")?;
    }
    Ok(v)
}
pub fn run_cli() -> Result<(), String> {
    let mut args = std::env::args_os().skip(2);
    let input = args.next().map(PathBuf::from).ok_or("Usage: cad-view --render SCENE OUT.png [--view top|iso] [--background RRGGBB|transparent] [--body RRGGBB] [--size N]")?;
    let output = args.next().map(PathBuf::from).ok_or("Missing output PNG")?;
    if input == output
        || (input.exists()
            && output.exists()
            && fs::canonicalize(&input).ok() == fs::canonicalize(&output).ok())
    {
        return Err("Output must not replace the input scene".into());
    }
    let mut opts = RenderOptions::default();
    let mut camera = Camera::default();
    while let Some(opt) = args.next() {
        let value = args
            .next()
            .ok_or("Missing option value")?
            .into_string()
            .map_err(|_| "Invalid option value")?;
        match opt.to_str() {
            Some("--view") => match value.as_str() {
                "top" => {
                    camera.pitch = std::f32::consts::FRAC_PI_2;
                    camera.yaw = 0.;
                }
                "iso" => {}
                _ => return Err("View must be top or iso".into()),
            },
            Some("--background") => {
                opts.background = if value == "transparent" {
                    [0, 0, 0, 0]
                } else {
                    let c = hex(&value)?;
                    [c[0], c[1], c[2], 255]
                };
            }
            Some("--body") => {
                opts.body_colour = if value == "default" {
                    None
                } else {
                    Some(hex(&value)?)
                };
            }
            Some("--size") => {
                let n: u32 = value.parse().map_err(|_| "Size must be a whole number")?;
                opts.width = n;
                opts.height = n;
            }
            _ => return Err("Unknown render option".into()),
        }
    }
    let text = fs::read_to_string(&input).map_err(|e| format!("Cannot read scene: {e}"))?;
    let doc = cad_io::decode(&text)?;
    let shown: Vec<_> = doc
        .ids()
        .zip(doc.bodies().iter())
        .filter(|(id, _)| doc.is_body_shown(*id))
        .collect();
    if shown.is_empty() {
        return Err("Scene contains no visible solid bodies".into());
    }
    let kernel = cad_occt::OcctKernel::default();
    for (index, (_, body)) in shown.iter().enumerate() {
        if let Err(err) = kernel.evaluate(body).as_ref() {
            return Err(format!("Body {}: {err}", index + 1));
        }
    }
    let bounds: Vec<_> = shown.iter().map(|(_, body)| (*body).clone()).collect();
    let view = View::new(&bounds, &camera, opts.width as f32 / opts.height as f32);
    let mut meshes = DisplayMeshes::default();
    let scene = camera::project_scene_styled(
        shown.into_iter(),
        &kernel,
        &mut meshes,
        |_| view,
        &[],
        None,
        false,
    );
    let png = render_png(&scene, &opts)?;
    fs::write(&output, png).map_err(|e| format!("Cannot write image: {e}"))?;
    println!(
        "Rendered {} × {} to {}",
        opts.width,
        opts.height,
        output.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn colours() {
        assert_eq!(hex("#F18B68").unwrap(), [241, 139, 104]);
        assert!(hex("fff").is_err());
        assert!(hex("GG0000").is_err());
        for v in [0, 1, 38, 128, 241, 255] {
            assert_eq!(linear_to_u8(srgb(v)), v);
        }
    }
    #[test]
    fn png_signature_and_size() {
        let p = png(1, 1, &[1, 2, 3, 255]);
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&p[16..24], &[0, 0, 0, 1, 0, 0, 0, 1]);
        assert_eq!(&p[p.len() - 8..p.len() - 4], b"IEND");
    }
}
