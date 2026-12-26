//! "Save results…" for every simulation tab: one sheet of inputs, results,
//! the verdict line and any per-point data, written as CSV, plus a PNG of the
//! current view with a small legend underneath.
//!
//! A tab adds one line: it builds a `Sheet` from its own state and the panel
//! draws the menu with `Exports::menu`.

use crate::sim_hub::Verdict;

/// One row of the sheet: a name, its value and the unit.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    name: String,
    value: String,
    unit: String,
}

/// A colour ramp with its end labels, drawn under the PNG.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Legend {
    pub title: String,
    pub low: String,
    pub high: String,
    /// Evenly spaced sRGB colours from low to high.
    pub colours: Vec<[u8; 3]>,
}

/// Everything one simulation tab can save.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sheet {
    sim: String,
    inputs: Vec<Entry>,
    results: Vec<Entry>,
    verdict: Option<Verdict>,
    points_title: String,
    points_header: Vec<String>,
    points: Vec<Vec<String>>,
    pub legend: Option<Legend>,
}

/// A number with `places` decimals; empty when it is not a finite number.
pub(crate) fn num(value: f64, places: usize) -> String {
    if value.is_finite() {
        format!("{value:.places$}")
    } else {
        String::new()
    }
}

impl Sheet {
    pub fn new(sim: &str) -> Self {
        Self {
            sim: sim.into(),
            inputs: Vec::new(),
            results: Vec::new(),
            verdict: None,
            points_title: String::new(),
            points_header: Vec::new(),
            points: Vec::new(),
            legend: None,
        }
    }

    pub fn sim(&self) -> &str {
        &self.sim
    }

    pub fn input(mut self, name: &str, value: f64, places: usize, unit: &str) -> Self {
        self.inputs.push(Entry { name: name.into(), value: num(value, places), unit: unit.into() });
        self
    }

    pub fn input_text(mut self, name: &str, value: impl Into<String>) -> Self {
        self.inputs.push(Entry { name: name.into(), value: value.into(), unit: String::new() });
        self
    }

    pub fn result(mut self, name: &str, value: f64, places: usize, unit: &str) -> Self {
        self.results.push(Entry { name: name.into(), value: num(value, places), unit: unit.into() });
        self
    }

    pub fn result_text(mut self, name: &str, value: impl Into<String>) -> Self {
        self.results.push(Entry { name: name.into(), value: value.into(), unit: String::new() });
        self
    }

    pub fn verdict(mut self, verdict: Option<&Verdict>) -> Self {
        self.verdict = verdict.cloned();
        self
    }

    /// A table under the summary: one titled block with its own header row.
    pub fn points(mut self, title: &str, header: &[&str], rows: Vec<Vec<String>>) -> Self {
        self.points_title = title.into();
        self.points_header = header.iter().map(|h| (*h).into()).collect();
        self.points = rows;
        self
    }

    pub fn legend(mut self, legend: Legend) -> Self {
        self.legend = Some(legend);
        self
    }

    /// The lines of text drawn under the picture.
    fn caption(&self, scene: &str) -> Vec<String> {
        let mut lines = vec![format!("{scene} - {}", self.sim)];
        if let Some(verdict) = &self.verdict {
            lines.push(verdict.text.clone());
        }
        for entry in self.results.iter().take(4) {
            lines.push(if entry.unit.is_empty() {
                format!("{}: {}", entry.name, entry.value)
            } else {
                format!("{}: {} {}", entry.name, entry.value, entry.unit)
            });
        }
        lines
    }

    /// Header, inputs, results and the verdict, then the per-point table.
    /// Rows end with CRLF so Numbers and Excel agree.
    pub fn to_csv(&self, scene: &str) -> String {
        use cad_io::csv_field as f;
        let mut out = String::new();
        let mut line = |cells: &[&str]| {
            let cells: Vec<String> = cells.iter().map(|c| f(c)).collect();
            out.push_str(&cells.join(","));
            out.push_str("\r\n");
        };
        line(&["Scene", scene]);
        line(&["Simulation", &self.sim]);
        line(&["Section", "Name", "Value", "Unit"]);
        for e in &self.inputs {
            line(&["Input", &e.name, &e.value, &e.unit]);
        }
        for e in &self.results {
            line(&["Result", &e.name, &e.value, &e.unit]);
        }
        if let Some(v) = &self.verdict {
            line(&["Verdict", &v.text, "", ""]);
        }
        if !self.points_header.is_empty() {
            line(&[]);
            line(&[&self.points_title]);
            let header: Vec<&str> = self.points_header.iter().map(String::as_str).collect();
            line(&header);
            for row in &self.points {
                let row: Vec<&str> = row.iter().map(String::as_str).collect();
                line(&row);
            }
        }
        out
    }
}

/// "`<scene> – <sim> results.<ext>`", with characters file systems dislike swapped out.
pub(crate) fn file_name(scene: &str, sim: &str, ext: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '-' } else { c })
            .collect::<String>()
            .trim()
            .to_string()
    };
    let scene = clean(scene);
    let scene = if scene.is_empty() { "Untitled".into() } else { scene };
    format!("{scene} – {} results.{ext}", clean(sim))
}

/// A picture the app still has to draw: the file to write and what goes under it.
pub(crate) struct PngRequest {
    pub path: std::path::PathBuf,
    pub sheet: Sheet,
    pub scene: String,
}

/// Messages and pending work for the "Save results…" menu.
#[derive(Default)]
pub(crate) struct Exports {
    pub message: Option<String>,
    png: Option<PngRequest>,
}

impl Exports {
    /// The one line a tab needs: a "Save results…" menu with CSV and PNG.
    pub fn menu(&mut self, ui: &mut egui::Ui, sheet: &Sheet, scene: &str) {
        ui.menu_button("Save results…", |ui| {
            if ui.button("CSV (inputs, results, verdict)…").clicked() {
                ui.close_menu();
                self.message = save_csv(sheet, scene);
            }
            if ui
                .button("PNG (current view with legend)…")
                .on_hover_text("The view as it is now, with a caption and colour key. Result colours painted on the part are not included yet.")
                .clicked()
            {
                ui.close_menu();
                if let Some(path) = ask_path(scene, sheet.sim(), "png", "PNG") {
                    self.png = Some(PngRequest { path, sheet: sheet.clone(), scene: scene.into() });
                }
            }
        });
        if let Some(message) = &self.message {
            ui.weak(message);
        }
    }

    pub fn take_png(&mut self) -> Option<PngRequest> {
        self.png.take()
    }
}

fn ask_path(scene: &str, sim: &str, ext: &str, kind: &str) -> Option<std::path::PathBuf> {
    let path = rfd::FileDialog::new()
        .set_title(format!("Save {sim} results"))
        .set_file_name(file_name(scene, sim, ext))
        .add_filter(kind, &[ext])
        .save_file()?;
    Some(path.with_extension(ext))
}

fn saved(path: &std::path::Path, result: std::io::Result<()>) -> String {
    match result {
        Ok(()) => format!(
            "Saved {}",
            path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
        ),
        Err(error) => format!("Could not save: {error}"),
    }
}

fn save_csv(sheet: &Sheet, scene: &str) -> Option<String> {
    let path = ask_path(scene, sheet.sim(), "csv", "CSV")?;
    let result = crate::recovery::write_export(&path, sheet.to_csv(scene).as_bytes(), None);
    Some(saved(&path, result))
}

/// Draw the view the viewport shows (no result colours: the offscreen
/// renderer cannot paint them), add the caption, and write the PNG.
pub(crate) fn run_png(
    request: &PngRequest,
    ctx: &egui::Context,
    doc: &cad_model::Document,
    camera: &crate::camera::Camera,
    render: impl FnOnce(&crate::render_studio::RenderJob) -> Result<(crate::render_studio::Picture, Vec<u8>), String>,
) -> String {
    let mut settings = crate::render_studio::Settings::clean();
    settings.view = crate::render_studio::View::Current;
    settings.size = [1200, 800];
    let Some(job) = crate::render_studio::job(doc, camera, &settings) else {
        return "Nothing to draw: show a body first.".into();
    };
    let picture = match render(&job) {
        Ok((picture, _)) => picture,
        Err(error) => return format!("Could not draw the view: {error}"),
    };
    let (width, height, rgba) = with_caption(ctx, &picture.rgba, picture.width, picture.height, &request.sheet, &request.scene);
    let png = crate::offscreen::png(width, height, &rgba);
    saved(&request.path, crate::recovery::write_export(&request.path, &png, None))
}

const TEXT_PX: f32 = 15.;
const PAD: u32 = 12;
const LEGEND_H: u32 = 14;

/// The picture with a dark band under it holding the caption and colour key.
/// Returns the new width, height and pixels.
pub(crate) fn with_caption(
    ctx: &egui::Context,
    rgba: &[u8],
    width: u32,
    height: u32,
    sheet: &Sheet,
    scene: &str,
) -> (u32, u32, Vec<u8>) {
    let lines = sheet.caption(scene);
    let line_h = (TEXT_PX * 1.4).ceil() as u32;
    let legend_h = if sheet.legend.is_some() { LEGEND_H + line_h + PAD } else { 0 };
    let band = PAD * 2 + line_h * lines.len() as u32 + legend_h;
    let total = height + band;
    let mut out = vec![0u8; (width * total * 4) as usize];
    let picture = (width * height * 4) as usize;
    out[..picture].copy_from_slice(&rgba[..picture]);
    for px in out[picture..].chunks_exact_mut(4) {
        px.copy_from_slice(&[27, 31, 37, 255]);
    }
    let mut y = height + PAD;
    for (i, line) in lines.iter().enumerate() {
        let colour = match (i, &sheet.verdict) {
            (1, Some(v)) => {
                let c = v.colour();
                [c.r(), c.g(), c.b()]
            }
            _ => [225, 228, 232],
        };
        draw_text(ctx, &mut out, width, total, PAD, y, line, colour);
        y += line_h;
    }
    if let Some(legend) = &sheet.legend {
        draw_text(ctx, &mut out, width, total, PAD, y, &legend.title, [170, 176, 184]);
        y += line_h;
        let bar_w = (width / 3).clamp(120, 400);
        for x in 0..bar_w {
            let t = x as f32 / (bar_w - 1) as f32;
            let colour = ramp_colour(&legend.colours, t);
            for dy in 0..LEGEND_H {
                set(&mut out, width, total, PAD + x, y + dy, colour, 1.);
            }
        }
        draw_text(ctx, &mut out, width, total, PAD + bar_w + 8, y, &format!("{}  to  {}", legend.low, legend.high), [225, 228, 232]);
    }
    (width, total, out)
}

fn ramp_colour(colours: &[[u8; 3]], t: f32) -> [u8; 3] {
    match colours {
        [] => [128; 3],
        [one] => *one,
        _ => {
            let scaled = t.clamp(0., 1.) * (colours.len() - 1) as f32;
            let i = (scaled.floor() as usize).min(colours.len() - 2);
            let k = scaled - i as f32;
            std::array::from_fn(|c| (colours[i][c] as f32 * (1. - k) + colours[i + 1][c] as f32 * k).round() as u8)
        }
    }
}

fn set(out: &mut [u8], width: u32, height: u32, x: u32, y: u32, colour: [u8; 3], alpha: f32) {
    if x >= width || y >= height {
        return;
    }
    let at = ((y * width + x) * 4) as usize;
    for c in 0..3 {
        out[at + c] = (out[at + c] as f32 * (1. - alpha) + colour[c] as f32 * alpha).round() as u8;
    }
    out[at + 3] = 255;
}

/// Paint text by reading glyph coverage out of egui's own font atlas.
#[allow(clippy::too_many_arguments)]
fn draw_text(ctx: &egui::Context, out: &mut [u8], width: u32, height: u32, x: u32, y: u32, text: &str, colour: [u8; 3]) {
    let ppp = ctx.pixels_per_point();
    ctx.fonts(|fonts| {
        let galley = fonts.layout_no_wrap(text.to_string(), egui::FontId::proportional(TEXT_PX), egui::Color32::WHITE);
        let atlas = fonts.image();
        let [aw, ah] = atlas.size;
        for row in &galley.rows {
            let mesh = &row.visuals.mesh;
            for quad in mesh.indices.chunks_exact(6) {
                let corners: Vec<_> = quad.iter().map(|&i| mesh.vertices[i as usize]).collect();
                let (mut lo, mut hi) = (egui::pos2(f32::MAX, f32::MAX), egui::pos2(f32::MIN, f32::MIN));
                let (mut uv_lo, mut uv_hi) = (egui::pos2(f32::MAX, f32::MAX), egui::pos2(f32::MIN, f32::MIN));
                for v in &corners {
                    lo = lo.min(v.pos);
                    hi = hi.max(v.pos);
                    uv_lo = uv_lo.min(v.uv);
                    uv_hi = uv_hi.max(v.uv);
                }
                let (x0, x1) = ((lo.x * ppp).round() as i32, (hi.x * ppp).round() as i32);
                let (y0, y1) = ((lo.y * ppp).round() as i32, (hi.y * ppp).round() as i32);
                for py in y0..y1.max(y0 + 1) {
                    for px in x0..x1.max(x0 + 1) {
                        let fx = (px - x0) as f32 / (x1 - x0).max(1) as f32;
                        let fy = (py - y0) as f32 / (y1 - y0).max(1) as f32;
                        let u = ((uv_lo.x + (uv_hi.x - uv_lo.x) * fx) as usize).min(aw - 1);
                        let v = ((uv_lo.y + (uv_hi.y - uv_lo.y) * fy) as usize).min(ah - 1);
                        let coverage = atlas.pixels[v * aw + u].clamp(0., 1.);
                        if coverage > 0. {
                            let (dx, dy) = (x as i32 + px, y as i32 + py);
                            if dx >= 0 && dy >= 0 {
                                set(out, width, height, dx as u32, dy as u32, colour, coverage);
                            }
                        }
                    }
                }
            }
        }
    });
}

/// A heat-style legend from a ramp function over 0..=1.
pub(crate) fn ramp_legend(title: &str, low: String, high: String, ramp: impl Fn(f32) -> [u8; 3]) -> Legend {
    Legend { title: title.into(), low, high, colours: (0..=8).map(|i| ramp(i as f32 / 8.)).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim_hub::{Level, Verdict};

    fn sample() -> Sheet {
        Sheet::new("Heat")
            .input("Room temperature", 30., 1, "°C")
            .result("Hottest part", 54.26, 1, "°C")
            .verdict(Some(&Verdict::new(Level::Warn, "Close: regulator, 54 °C")))
            .points("Per part", &["Part", "Temperature (°C)"], vec![vec!["Chip, A".into(), "54.3".into()]])
    }

    #[test]
    fn csv_has_header_units_verdict_and_points() {
        let csv = sample().to_csv("Box");
        let lines: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(lines[2], "Section,Name,Value,Unit");
        assert!(csv.contains("Input,Room temperature,30.0,°C\r\n"));
        assert!(csv.contains("Result,Hottest part,54.3,°C\r\n"));
        assert!(csv.contains("Verdict,\"Close: regulator, 54 °C\""));
        assert!(csv.contains("\r\nPer part\r\nPart,Temperature (°C)\r\n"));
    }

    #[test]
    fn csv_quotes_commas_and_leaves_nan_empty() {
        let csv = sample().to_csv("Lid, v2");
        assert!(csv.starts_with("Scene,\"Lid, v2\"\r\n"));
        assert!(csv.contains("\"Chip, A\",54.3"));
        let nan = Sheet::new("Flex").result("Frequency", f64::NAN, 2, "Hz").to_csv("x");
        assert!(nan.contains("Result,Frequency,,Hz\r\n"));
    }

    #[test]
    fn file_names_follow_the_scene_and_sim() {
        assert_eq!(file_name("Box", "Heat", "csv"), "Box – Heat results.csv");
        assert_eq!(file_name("a/b:c", "Heat field", "png"), "a-b-c – Heat field results.png");
        assert_eq!(file_name("  ", "Pipe", "csv"), "Untitled – Pipe results.csv");
    }

    #[test]
    fn caption_adds_a_band_and_keeps_the_picture_size() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let (w, h) = (64u32, 40u32);
        let picture = vec![200u8; (w * h * 4) as usize];
        let sheet = sample().legend(ramp_legend("Temperature", "30 °C".into(), "60 °C".into(), |t| [(t * 255.) as u8, 0, 0]));
        let (nw, nh, pixels) = with_caption(&ctx, &picture, w, h, &sheet, "Box");
        assert_eq!(nw, w);
        assert!(nh > h);
        assert_eq!(pixels.len(), (nw * nh * 4) as usize);
        // Picture rows untouched, band is dark with some text ink in it.
        assert_eq!(&pixels[..4], &[200, 200, 200, 200]);
        let band = &pixels[(w * h * 4) as usize..];
        assert!(band.chunks_exact(4).any(|p| p[0] > 100 && p[1] > 100));
        let png = crate::offscreen::png(nw, nh, &pixels);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[16..20], &nw.to_be_bytes());
        assert_eq!(&png[20..24], &nh.to_be_bytes());
    }
}
