//! Export Render: a picture of the model, drawn by Plonk's own renderer, saved
//! as a PNG. Pick the size, the background, each part's colour, the camera,
//! and drafting guides; preview it; save it.
//!
//! This file builds the request ([`RenderJob`]) and shows the result. The
//! offscreen renderer that turns a job into pixels lives with the viewport's
//! GPU code; the app hands it [`Panel::take_job`] and returns the picture
//! through [`Panel::finish`], with the PNG it encoded.
use cad_model::{Body, BodyId, Document, Point};

/// An sRGB colour with alpha, 0–255.
pub type Rgba = [u8; 4];

pub const fn hex(rgb: u32) -> Rgba {
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255]
}

/// One part and the colour to paint it.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: BodyId,
    pub body: Body,
    pub colour: Rgba,
}

/// A straight line drawn in the picture, in model space (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    pub a: Point,
    pub b: Point,
    pub colour: Rgba,
    /// Width in pixels at 1024 × 1024; scale it with the picture.
    pub width: f32,
}

/// Which way the picture looks, as the viewport's yaw and pitch (radians).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub yaw: f32,
    pub pitch: f32,
    /// Perspective instead of flat (orthographic).
    pub perspective: bool,
}

impl Look {
    /// The same view as a viewport camera, for the renderer's projection.
    pub fn camera(self) -> crate::camera::Camera {
        crate::camera::Camera {
            yaw: self.yaw,
            pitch: self.pitch,
            perspective: self.perspective,
            ..crate::camera::Camera::default()
        }
    }
}

/// Everything the renderer needs for one picture.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderJob {
    /// Pixels, width × height.
    pub size: [u32; 2],
    /// Which way it looks. The picture is framed by `frame`, not zoom or pan.
    pub look: Look,
    /// Fit this box (model space, mm) in the picture, with `margin` of the
    /// picture's shorter side left clear on every side.
    pub frame: (Point, Point),
    pub margin: f32,
    /// Background; alpha 0 for a see-through PNG.
    pub background: Rgba,
    pub parts: Vec<Part>,
    /// Edges of the parts, drawn as thin lines; None for none.
    pub edges: Option<(Rgba, f32)>,
    /// Drafting guides. Hidden behind parts where a part is in front.
    pub guides: Vec<Guide>,
    /// Soft studio light: where the key light comes from (model space,
    /// pointing towards the light), and how bright the shadowed side stays.
    pub light: Point,
    pub ambient: f32,
    /// Smooth edges: 1, 4 or 8 samples per pixel.
    pub samples: u32,
}

/// A finished picture: `rgba` is width × height × 4 bytes, top row first,
/// sRGB, straight (not premultiplied) alpha.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

// ---- The look --------------------------------------------------------------

pub const CHARCOAL: Rgba = hex(0x262A30);
pub const CLAY: Rgba = hex(0xF18B68);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Whatever the viewport shows now.
    Current,
    /// Looking down from above, tipped to show thickness.
    TippedTop,
    Top,
    Front,
    Iso,
}

impl View {
    pub const ALL: [View; 5] = [View::TippedTop, View::Current, View::Top, View::Front, View::Iso];
    pub fn label(self) -> &'static str {
        match self {
            View::Current => "Current view",
            View::TippedTop => "Tipped top",
            View::Top => "Top",
            View::Front => "Front",
            View::Iso => "Isometric",
        }
    }
}

/// The picture's settings, kept while the app is open.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub size: [u32; 2],
    pub background: Rgba,
    pub transparent: bool,
    /// One colour for every part, or each part's own below.
    pub part_colour: Rgba,
    pub own_colours: Vec<(BodyId, Rgba)>,
    pub view: View,
    /// Extra tip for the tipped top view, degrees.
    pub tilt: f32,
    pub perspective: bool,
    pub margin: f32,
    pub edges: bool,
    pub edge_colour: Rgba,
    pub guides: bool,
    pub guide_colour: Rgba,
    pub samples: u32,
}

impl Settings {
    /// A drafting preset with charcoal parts and a clay background.
    pub fn drafting() -> Self {
        Self {
            size: [1024, 1024],
            background: CLAY,
            transparent: false,
            part_colour: CHARCOAL,
            own_colours: Vec::new(),
            view: View::TippedTop,
            tilt: 14.,
            perspective: false,
            margin: 0.07,
            edges: true,
            edge_colour: hex(0x3C424B),
            guides: true,
            // Muted red-brown ink, softened against the background.
            guide_colour: [0x71, 0x3F, 0x37, 178],
            samples: 8,
        }
    }
}

impl Settings {
    /// A clean picture of the model: no guides, on a plain light background.
    pub fn clean() -> Self {
        Self {
            background: hex(0xF4F3F0),
            part_colour: hex(0x8A9099),
            view: View::Current,
            guides: false,
            ..Self::drafting()
        }
    }
}

impl Default for Settings {
    /// Off by default: plain renders have no guides.
    fn default() -> Self {
        Self::clean()
    }
}

fn bounds(parts: &[Part]) -> Option<(Point, Point)> {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in parts {
        let (l, h) = p.body.bounds();
        for i in 0..3 {
            low[i] = low[i].min(l[i]);
            high[i] = high[i].max(h[i]);
        }
    }
    low[0].is_finite().then_some((low, high))
}

/// A drafting frame on the ground plane, sized to the part. These marks
/// frame the picture and carry no measurements.
pub fn drafting_guides(low: Point, high: Point, colour: Rgba) -> Vec<Guide> {
    let z = low[2];
    let size = (high[0] - low[0]).max(high[1] - low[1]);
    let pad = 0.18 * size;
    let [left, right] = [low[0] - pad, high[0] + pad];
    let [bottom, top] = [low[1] - pad, high[1] + pad];
    let corner = 0.11 * size;
    let faded = |factor: f32| [colour[0], colour[1], colour[2], (colour[3] as f32 * factor) as u8];
    let mut out = Vec::new();
    let mut push = |a: [f64; 2], b: [f64; 2], colour, width| {
        let [ax, ay] = a;
        let [bx, by] = b;
        out.push(Guide { a: [ax, ay, z], b: [bx, by, z], colour, width });
    };

    // Four open corner brackets, with fine dashes inset from their edges.
    let inset = 0.045 * size;
    for (x, dx) in [(left, 1.), (right, -1.)] {
        for (y, dy) in [(bottom, 1.), (top, -1.)] {
            push([x, y], [x + dx * corner, y], colour, 3.2);
            push([x, y], [x, y + dy * corner], colour, 3.2);
        }
    }

    let mut dash = |start: f64, stop: f64, point: &dyn Fn(f64) -> [f64; 2]| {
        let count = ((stop - start) / (0.042 * size)).round().max(1.) as usize;
        let step = (stop - start) / count as f64;
        for i in 0..count {
            let at = start + i as f64 * step;
            push(point(at + 0.19 * step), point(at + 0.81 * step), faded(0.46), 1.4);
        }
    };
    for y in [bottom + inset, top - inset] {
        dash(left + inset, right - inset, &|x| [x, y]);
    }
    for x in [left + inset, right - inset] {
        dash(bottom + inset, top - inset, &|y| [x, y]);
    }

    for (y, direction) in [(bottom, 1.), (top, -1.)] {
        for i in 0..9 {
            let x = left + corner + (right - left - 2. * corner) * (i + 1) as f64 / 10.;
            let length = if i % 2 == 0 { 0.033 } else { 0.019 };
            push([x, y], [x, y + direction * length * size], faded(0.78), 1.8);
        }
    }
    for (x, direction) in [(left, 1.), (right, -1.)] {
        for t in [0.27, 0.5, 0.73] {
            let y = bottom + t * (top - bottom);
            push([x, y], [x + direction * 0.032 * size, y], faded(0.78), 1.8);
        }
    }

    // Small plain crosshairs near opposing corners.
    let offset = 0.096 * size;
    let arm = 0.020 * size;
    for (x, y) in [(right - offset, top - offset), (left + offset, bottom + offset)] {
        push([x - arm, y], [x + arm, y], colour, 1.8);
        push([x, y - arm], [x, y + arm], colour, 1.8);
    }
    out
}

/// A guide colour laid over the background, for renderers that draw lines
/// without see-through.
pub fn over(colour: Rgba, background: Rgba) -> [f32; 3] {
    let a = colour[3] as f32 / 255.;
    std::array::from_fn(|i| (colour[i] as f32 * a + background[i] as f32 * (1. - a)) / 255.)
}

/// The request for the document's shown parts with these settings.
pub fn job(doc: &Document, viewport: &crate::camera::Camera, s: &Settings) -> Option<RenderJob> {
    let parts: Vec<Part> = doc
        .ids()
        .zip(doc.bodies())
        .filter(|(id, _)| doc.is_body_shown(*id))
        .map(|(id, body)| Part {
            id,
            body: body.clone(),
            colour: s.own_colours.iter().find(|(o, _)| *o == id).map_or(s.part_colour, |(_, c)| *c),
        })
        .collect();
    let (low, high) = bounds(&parts)?;
    let guides = if s.guides { drafting_guides(low, high, s.guide_colour) } else { Vec::new() };
    let mut frame = (low, high);
    for g in &guides {
        for p in [g.a, g.b] {
            for ((lo, hi), v) in frame.0.iter_mut().zip(frame.1.iter_mut()).zip(p) {
                *lo = lo.min(v);
                *hi = hi.max(v);
            }
        }
    }
    use std::f32::consts::FRAC_PI_2;
    let angles = |a| crate::display::angles(a).unwrap_or((0., FRAC_PI_2));
    let (yaw, pitch) = match s.view {
        View::Current => (viewport.yaw, viewport.pitch),
        // Tilt away from top to show the sides.
        View::TippedTop => (0., FRAC_PI_2 - s.tilt.to_radians()),
        View::Top => angles(crate::commands::Action::ViewTop),
        View::Front => angles(crate::commands::Action::ViewFront),
        View::Iso => angles(crate::commands::Action::ViewIso),
    };
    let look = Look { yaw, pitch, perspective: s.perspective };
    let mut background = s.background;
    if s.transparent {
        background[3] = 0;
    }
    Some(RenderJob {
        size: s.size,
        look,
        frame,
        margin: s.margin,
        background,
        parts,
        edges: s.edges.then_some((s.edge_colour, 1.5)),
        guides,
        light: [-0.45, -0.6, 0.66],
        ambient: 0.42,
        samples: s.samples,
    })
}

// ---- Rendering ------------------------------------------------------------

fn linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn picture_view(job: &RenderJob) -> Result<crate::camera::View, String> {
    use crate::camera::View;
    let [width, height] = job.size.map(|n| n as f32);
    let aspect = width / height;
    let (lo, hi) = job.frame;
    let size = [hi[0] - lo[0], hi[1] - lo[1], (hi[2] - lo[2]).max(1e-3)];
    let frame = [Body::new(lo, size).map_err(str::to_owned)?];
    let mut camera = job.look.camera();
    let unit = View::new(&frame, &camera, aspect);
    let mut extent = [0_f32; 2];
    for x in [lo[0], hi[0]] {
        for y in [lo[1], hi[1]] {
            for z in [lo[2], hi[2]] {
                let p = unit.project([x, y, z]);
                for i in 0..2 {
                    extent[i] = extent[i].max(p[i].abs());
                }
            }
        }
    }
    let margin = 2. * job.margin * width.min(height);
    camera.zoom = ((1. - margin / width) / extent[0]).min((1. - margin / height) / extent[1]);
    Ok(View::new(&frame, &camera, aspect))
}

/// Render `job` with Plonk's GPU renderer. Returns the preview pixels and PNG.
pub fn render(job: &RenderJob, kernel: &cad_occt::OcctKernel) -> Result<(Picture, Vec<u8>), String> {
    use crate::camera::{project_scene_styled, Line};
    let [width, height] = job.size;
    for part in &job.parts {
        kernel.evaluate(&part.body).as_ref().as_ref().map_err(|e| format!("{}: {e}", part.id.number()))?;
    }
    let view = picture_view(job)?;
    let mut meshes = crate::display_mesh::DisplayMeshes::default();
    let mut scene = project_scene_styled(
        job.parts.iter().map(|p| (p.id, &p.body)),
        kernel,
        &mut meshes,
        |_| view,
        &[],
        None,
        false,
    );
    let bg = job.background;
    let paint = |c: [f32; 3]| c.map(linear);
    match job.edges {
        Some((colour, w)) => {
            for e in &mut scene.model_edges {
                e.color = paint(over(colour, bg));
                e.width = w;
            }
        }
        None => scene.model_edges.clear(),
    }
    let scale = width.min(height) as f32 / 1024.;
    for g in &job.guides {
        let behind_parts = |point| {
            let [x, y, _] = view.project(point);
            [x, y, 1.]
        };
        scene.lines.push(Line {
            a: behind_parts(g.a),
            b: behind_parts(g.b),
            color: paint(over(g.colour, bg)),
            width: g.width * scale,
            bias: 0.,
        });
    }
    let colour = job.parts.first().map(|p| [p.colour[0], p.colour[1], p.colour[2]]);
    let options = crate::offscreen::RenderOptions {
        width,
        height,
        background: if bg[3] == 0 { [bg[0], bg[1], bg[2], 0] } else { [bg[0], bg[1], bg[2], 255] },
        body_colour: colour,
        lines: true,
    };
    let rgba = crate::offscreen::render_rgba(&scene, &options)?;
    let png = crate::offscreen::png(width, height, &rgba);
    Ok((Picture { width, height, rgba }, png))
}

// ---- The window --------------------------------------------------------------

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub settings: Settings,
    /// A request waiting for the renderer.
    job: Option<RenderJob>,
    rendering: bool,
    picture: Option<Picture>,
    /// The PNG the renderer made for the last picture.
    png: Option<Vec<u8>>,
    texture: Option<egui::TextureHandle>,
    message: Option<Result<String, String>>,
    /// Save the next picture straight to a file.
    save_next: bool,
}

fn colour_row(ui: &mut egui::Ui, label: &str, colour: &mut Rgba) {
    ui.horizontal(|ui| {
        ui.label(label);
        let mut c = egui::Color32::from_rgba_unmultiplied(colour[0], colour[1], colour[2], colour[3]);
        if ui.color_edit_button_srgba(&mut c).changed() {
            *colour = c.to_srgba_unmultiplied();
        }
        ui.weak(format!("#{:02X}{:02X}{:02X}", colour[0], colour[1], colour[2]));
    });
}

impl Panel {
    /// The renderer takes the waiting request, if any.
    pub fn take_job(&mut self) -> Option<RenderJob> {
        self.job.take()
    }

    /// The renderer's answer: the pixels for the preview, and the PNG file
    /// it encoded from them.
    pub fn finish(&mut self, ctx: &egui::Context, result: Result<(Picture, Vec<u8>), String>) {
        self.rendering = false;
        match result {
            Ok((picture, png)) => {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [picture.width as usize, picture.height as usize],
                    &picture.rgba,
                );
                self.texture = Some(ctx.load_texture("render-preview", image, egui::TextureOptions::LINEAR));
                self.message = None;
                if std::mem::take(&mut self.save_next) {
                    self.save(&png);
                }
                self.picture = Some(picture);
                self.png = Some(png);
            }
            Err(e) => {
                self.save_next = false;
                self.message = Some(Err(e));
            }
        }
    }

    fn save(&mut self, png: &[u8]) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Save render")
            .set_file_name("Plonk render.png")
            .add_filter("PNG", &["png"])
            .save_file()
        else {
            return;
        };
        self.message = Some(
            crate::recovery::write_export(&path, png, None)
                .map(|()| format!("Saved {}", path.display()))
                .map_err(|e| format!("Couldn't save: {e}")),
        );
    }

    /// Whether a renderer is built into this copy of Plonk.
    pub fn ui(&mut self, ctx: &egui::Context, doc: &Document, viewport: &crate::camera::Camera, renderer: bool) {
        if !self.open {
            return;
        }
        let mut open = true;
        egui::Window::new("Export Render")
            .open(&mut open)
            .default_width(380.)
            .vscroll(true)
            .show(ctx, |ui| {
                let s = &mut self.settings;
                ui.horizontal(|ui| {
                    if ui.button("Clean render").on_hover_text("Just the model, no guides").clicked() {
                        *s = Settings::clean();
                    }
                    if ui.button("Drafting style").on_hover_text("Charcoal on clay, with drafting guides, 1024 × 1024").clicked() {
                        *s = Settings::drafting();
                    }
                });
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Size");
                    for n in [512, 1024, 2048] {
                        ui.selectable_value(&mut s.size, [n, n], format!("{n}²"));
                    }
                    ui.add(egui::DragValue::new(&mut s.size[0]).clamp_range(16..=8192).suffix(" w"));
                    ui.add(egui::DragValue::new(&mut s.size[1]).clamp_range(16..=8192).suffix(" h"));
                });
                ui.horizontal(|ui| {
                    ui.label("View");
                    for v in View::ALL {
                        ui.selectable_value(&mut s.view, v, v.label());
                    }
                });
                if s.view == View::TippedTop {
                    ui.add(egui::Slider::new(&mut s.tilt, 0. ..=45.).suffix("°").text("Tip"));
                }
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut s.perspective, false, "Flat");
                    ui.selectable_value(&mut s.perspective, true, "Perspective");
                    ui.add(egui::Slider::new(&mut s.margin, 0. ..=0.4).text("Margin"));
                });
                ui.separator();
                colour_row(ui, "Background", &mut s.background);
                ui.checkbox(&mut s.transparent, "See-through background");
                colour_row(ui, "Parts", &mut s.part_colour);
                ui.checkbox(&mut s.edges, "Edges");
                if s.edges {
                    colour_row(ui, "Edge colour", &mut s.edge_colour);
                }
                ui.checkbox(&mut s.guides, "Drafting guides");
                if s.guides {
                    colour_row(ui, "Guide colour", &mut s.guide_colour);
                }
                ui.horizontal(|ui| {
                    ui.label("Smooth edges");
                    for n in [1, 4, 8] {
                        ui.selectable_value(&mut s.samples, n, format!("{n}×"));
                    }
                });
                ui.separator();
                if !renderer {
                    ui.colored_label(egui::Color32::LIGHT_RED, "This copy of Plonk doesn't have the renderer built in yet.");
                }
                ui.horizontal(|ui| {
                    let ready = renderer && !self.rendering;
                    if ui.add_enabled(ready, egui::Button::new("Preview")).clicked() {
                        self.job = job(doc, viewport, &self.settings);
                        self.rendering = self.job.is_some();
                        if self.job.is_none() {
                            self.message = Some(Err("Nothing to render: no parts are shown.".into()));
                        }
                    }
                    if ui.add_enabled(ready, egui::Button::new("Save PNG…")).clicked() {
                        self.job = job(doc, viewport, &self.settings);
                        self.rendering = self.job.is_some();
                        self.save_next = self.job.is_some();
                    }
                    if self.rendering {
                        ui.spinner();
                    }
                });
                match &self.message {
                    Some(Ok(m)) => {
                        ui.weak(m);
                    }
                    Some(Err(m)) => {
                        ui.colored_label(egui::Color32::LIGHT_RED, m);
                    }
                    None => {}
                }
                if let Some(texture) = &self.texture {
                    let w = ui.available_width().min(360.);
                    let [tw, th] = texture.size();
                    ui.image((texture.id(), egui::vec2(w, w * th as f32 / tw.max(1) as f32)));
                }
            });
        self.open = open;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_occt::OcctKernel;

    const LOGO: &str = include_str!("../../../examples/logo/plonk-logo.cadscene");

    #[test]
    fn the_logo_fixture_is_one_clean_solid() {
        let doc = cad_io::decode(LOGO).unwrap();
        assert_eq!(doc.bodies().len(), 1);
        let kernel = OcctKernel::default();
        let e = kernel.evaluate(&doc.bodies()[0]);
        let facts = &e.as_ref().as_ref().unwrap().facts;
        assert!(facts.valid && facts.solids == 1);
        assert!((facts.volume - 16925.52).abs() < 0.1, "{}", facts.volume);
    }

    #[test]
    fn guides_are_off_for_clean_renders_and_never_cross_the_part() {
        let doc = cad_io::decode(LOGO).unwrap();
        let clean = job(&doc, &crate::camera::Camera::default(), &Settings::default()).unwrap();
        assert!(clean.guides.is_empty(), "clean is the default");
        let (low, high) = ([25., 0., 0.], [62.5, 62., 8.]);
        let guides = drafting_guides(low, high, Settings::drafting().guide_colour);
        let brackets: Vec<_> = guides.iter().filter(|g| g.width == 3.2).collect();
        assert_eq!(brackets.len(), 8);
        for pair in brackets.chunks_exact(2) {
            assert_eq!(pair[0].a, pair[1].a);
            assert_eq!(pair[0].a[1], pair[0].b[1]);
            assert_eq!(pair[1].a[0], pair[1].b[0]);
        }
        // Brackets, dashes, ruler marks and crosshairs leave the model box clear.
        for g in &guides {
            assert!(
                (g.a[0].max(g.b[0]) < low[0]) || (g.a[0].min(g.b[0]) > high[0])
                || (g.a[1].max(g.b[1]) < low[1]) || (g.a[1].min(g.b[1]) > high[1]),
                "{g:?} crosses the part"
            );
        }
        let c = over(Settings::drafting().guide_colour, CLAY);
        assert!((0..3).all(|i| c[i] < CLAY[i] as f32 / 255.), "{c:?}");
        assert_eq!(View::TippedTop.label(), "Tipped top");
    }

    #[test]
    fn the_logo_job_is_charcoal_on_clay_and_framed_around_its_guides() {
        let doc = cad_io::decode(LOGO).unwrap();
        let job = job(&doc, &crate::camera::Camera::default(), &Settings::drafting()).unwrap();
        assert_eq!(job.size, [1024, 1024]);
        assert_eq!(job.background, hex(0xF18B68));
        assert_eq!(job.parts.len(), 1);
        assert_eq!(job.parts[0].colour, hex(0x262A30));
        assert!(!job.guides.is_empty());
        // Every guide sits inside the frame, and the frame holds the whole P
        // (x 25 to 62.5, y 0 to 62).
        let (lo, hi) = job.frame;
        for g in &job.guides {
            for p in [g.a, g.b] {
                assert!((0..3).all(|i| p[i] >= lo[i] - 1e-9 && p[i] <= hi[i] + 1e-9));
            }
        }
        assert!(lo[0] <= 25. && hi[0] >= 62.5 && lo[1] <= 0. && hi[1] >= 62.);
        // Guides lie on the ground, under the 8 mm part.
        assert!(job.guides.iter().all(|g| g.a[2] == 0. && g.b[2] == 0.));
        // Seen mostly from above.
        assert!(job.look.pitch > 1.0);
        // See-through background clears alpha only.
        let s = Settings { transparent: true, ..Settings::drafting() };
        let clear = super::job(&doc, &crate::camera::Camera::default(), &s).unwrap();
        assert_eq!(clear.background, [0xF1, 0x8B, 0x68, 0]);
    }


    #[test]
    fn projected_frame_fits_wide_and_tall_pictures() {
        let doc = cad_io::decode(LOGO).unwrap();
        for size in [[1600, 480], [480, 1600]] {
            for view in [View::TippedTop, View::Iso, View::Front] {
                for perspective in [false, true] {
                    let settings = Settings { size, view, perspective, ..Settings::drafting() };
                    let job = job(&doc, &crate::camera::Camera::default(), &settings).unwrap();
                    let projection = picture_view(&job).unwrap();
                    let [w, h] = size.map(|n| n as f32);
                    let margin = settings.margin * w.min(h);
                    let (lo, hi) = job.frame;
                    for x in [lo[0], hi[0]] {
                        for y in [lo[1], hi[1]] {
                            for z in [lo[2], hi[2]] {
                                let [x, y, _] = projection.project([x, y, z]);
                                assert!(x.abs() <= 1. - 2. * margin / w + 1e-5);
                                assert!(y.abs() <= 1. - 2. * margin / h + 1e-5);
                            }
                        }
                    }
                }
            }
        }
    }

    /// Produce the transparent, Machined Clay icon's part layer. All P pixels
    /// are rendered by Plonk; the icon compositor only draws the plate behind it.
    #[test]
    #[ignore = "needs the Mac's GPU"]
    fn renders_the_native_icon_part() {
        let doc = cad_io::decode(LOGO).unwrap();
        let settings = Settings {
            transparent: true,
            guides: false,
            margin: 0.16,
            ..Settings::drafting()
        };
        let job = job(&doc, &crate::camera::Camera::default(), &settings).unwrap();
        let (raster, png) = render(&job, &OcctKernel::default()).unwrap();
        assert_eq!([raster.width, raster.height], [1024, 1024]);
        assert_eq!(raster.rgba[3], 0);
        assert!(raster.rgba.chunks_exact(4).filter(|p| p[3] == 255).count() > 100_000);
        if let Some(dir) = std::env::var_os("PLONK_RENDER_OUT").map(std::path::PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("native-p.png"), png).unwrap();
        }
    }

    /// Run the same render job used by Export Render, without opening a window.
    #[test]
    #[ignore = "needs the Mac's GPU"]
    fn renders_natively_with_and_without_guides() {
        let doc = cad_io::decode(LOGO).unwrap();
        let kernel = OcctKernel::default();
        let out = std::env::var_os("PLONK_RENDER_OUT").map(std::path::PathBuf::from);
        let camera = crate::camera::Camera::default();
        for (suffix, size) in [("square", [1024, 1024]), ("wide", [1360, 640]), ("tall", [640, 1360])] {
            let settings = Settings { size, ..Settings::drafting() };
            let guided = job(&doc, &camera, &settings).unwrap();
            let mut clean = job(&doc, &camera, &Settings { guides: false, ..settings }).unwrap();
            // Match framing so a pixel comparison isolates the guides.
            clean.frame = guided.frame;
            let (guided, guided_png) = render(&guided, &kernel).unwrap();
            let (clean, clean_png) = render(&clean, &kernel).unwrap();
            assert_eq!([guided.width, guided.height], size);
            assert!(guided_png.starts_with(b"\x89PNG") && clean_png.starts_with(b"\x89PNG"));
            let mut changed = 0;
            let mut solid = 0;
            for (a, b) in guided.rgba.chunks_exact(4).zip(clean.rgba.chunks_exact(4)) {
                if b[0] < 90 && b[1] < 90 && b[2] < 100 {
                    solid += 1;
                    assert_eq!(a, b, "guide painted over a solid pixel");
                }
                changed += usize::from(a != b);
            }
            assert!(solid > 40_000 && changed > 1_000, "{suffix}: {solid} solid, {changed} guide pixels");
            if let Some(dir) = &out {
                std::fs::create_dir_all(dir).unwrap();
                std::fs::write(dir.join(format!("drafting-{suffix}.png")), &guided_png).unwrap();
                std::fs::write(dir.join(format!("clean-{suffix}.png")), &clean_png).unwrap();
            }
        }
    }
}
