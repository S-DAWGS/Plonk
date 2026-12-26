//! Gerber X2, Excellon and assembly output for a two-layer board.
use super::route;
use cad_pcb::{PadKind, PadShape, Pcb, Side, Xy};
use std::{collections::BTreeMap, fmt::Write, fs, io, path::Path};

const MASK_SWELL: f64 = 0.05;

#[derive(Debug)]
pub struct Files {
    /// Copper, mask, silk, profile, plated drill and (if present) unplated drill.
    pub fabrication: BTreeMap<String, String>,
    pub bom: String,
    pub placement: String,
}

impl Files {
    /// The archive for the PCB fabrication step. JLCPCB takes assembly CSVs
    /// separately from the Gerber ZIP.
    pub fn gerber_zip(&self) -> io::Result<Vec<u8>> {
        zip(self
            .fabrication
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_bytes())))
    }

    /// Write an upload set into a new folder to avoid replacing another order.
    pub fn write(&self, folder: &Path) -> io::Result<()> {
        let archive = self.gerber_zip()?;
        fs::create_dir(folder)?;
        let ordered = (|| {
            fs::write(folder.join("gerbers.zip"), archive)?;
            fs::write(folder.join("bom.csv"), &self.bom)?;
            fs::write(folder.join("placement.csv"), &self.placement)
        })();
        if ordered.is_err() {
            for name in ["gerbers.zip", "bom.csv", "placement.csv"] {
                let _ = fs::remove_file(folder.join(name));
            }
            let _ = fs::remove_dir(folder);
        }
        ordered
    }
}

/// Export only after passing DRC. Missing LCSC codes can be selected in the
/// assembly portal.
pub fn files(pcb: &Pcb) -> Result<Files, String> {
    let issues = route::drc(pcb);
    if let Some(first) = issues.first() {
        return Err(format!(
            "Resolve {} design-rule issue(s) first. {}",
            issues.len(),
            first.detail
        ));
    }
    for foot in &pcb.footprints {
        for p in &foot.pads {
            if p.kind != PadKind::Smd && p.drill.is_none() {
                return Err(format!(
                    "{} pad {} has no drill diameter.",
                    foot.reference, p.number
                ));
            }
            if p.kind == PadKind::ThroughHole
                && p.drill.is_some_and(|d| d + 0.10 > p.size[0].min(p.size[1]))
            {
                return Err(format!(
                    "{} pad {} has less than 0.05 mm of annular ring.",
                    foot.reference, p.number
                ));
            }
        }
    }
    if pcb.footprints.iter().map(|foot| &foot.lcsc).any(|code| {
        !code.is_empty()
            && !code.strip_prefix('C').is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
            })
    }) {
        return Err("LCSC part numbers should be C followed by digits.".into());
    }
    let mut fabrication = BTreeMap::new();
    for (side, copper, mask, silk, code, layer) in [
        (
            Side::Top,
            "board.GTL",
            "board.GTS",
            "board.GTO",
            "Top",
            "L1",
        ),
        (
            Side::Bottom,
            "board.GBL",
            "board.GBS",
            "board.GBO",
            "Bot",
            "L2",
        ),
    ] {
        let mut conductor = Gerber::new(&format!("Copper,{layer},{code}"), "Positive");
        let mut soldermask = Gerber::new(&format!("Soldermask,{code}"), "Negative");
        for f in &pcb.footprints {
            for p in &f.pads {
                if !route::pad_on_layer(f, p, side) {
                    continue;
                }
                let at = f.pad_position(p);
                if p.kind != PadKind::Hole {
                    let aperture = pad_aperture(f, p, 0.);
                    conductor.flash(&aperture, at);
                }
                let aperture = if p.kind == PadKind::Hole {
                    Aperture::circle(p.drill.unwrap() + 2. * MASK_SWELL)
                } else {
                    pad_aperture(f, p, MASK_SWELL)
                };
                soldermask.flash(&aperture, at);
            }
        }
        for v in &pcb.vias {
            conductor.flash(&Aperture::circle(v.diameter), v.at);
            // Vias are tented unless the manufacturer overrides the mask.
        }
        for t in pcb.tracks.iter().filter(|t| t.side == side) {
            conductor.line(t.start, t.end, t.width);
        }
        let mut legend = Gerber::new(&format!("Legend,{code}"), "Positive");
        for (a, b) in route::silk_outline(pcb, side) {
            legend.line(a, b, 0.15);
        }
        fabrication.insert(copper.into(), conductor.finish());
        fabrication.insert(mask.into(), soldermask.finish());
        fabrication.insert(silk.into(), legend.finish());
    }
    let mut profile = Gerber::new("Profile,NP", "Positive");
    for poly in route::outline(pcb)? {
        for (&a, &b) in poly.iter().zip(poly.iter().cycle().skip(1)) {
            profile.line(a, b, 0.05);
        }
    }
    fabrication.insert("board.GKO".into(), profile.finish());

    let mut plated = Vec::new();
    let mut bare = Vec::new();
    for f in &pcb.footprints {
        for p in &f.pads {
            if let Some(diameter) = p.drill {
                let drill = (f.pad_position(p), diameter);
                match p.kind {
                    PadKind::Hole => bare.push(drill),
                    PadKind::ThroughHole => plated.push(drill),
                    PadKind::Smd => {
                        return Err(format!("{} has an SMD pad with a drill.", f.reference))
                    }
                }
            }
        }
    }
    plated.extend(pcb.vias.iter().map(|v| (v.at, v.drill)));
    for (layer, holes) in [("board-PTH.drl", plated), ("board-NPTH.drl", bare)] {
        if !holes.is_empty() {
            fabrication.insert(layer.into(), excellon(&holes));
        }
    }
    let (bom, placement) = assembly(pcb);
    Ok(Files {
        fabrication,
        bom,
        placement,
    })
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Aperture {
    Circle(i64),
    // Board-space shape relative to the pad centre, in 1 µm units.
    Polygon(Vec<[i64; 2]>),
}
impl Aperture {
    fn circle(diameter: f64) -> Self {
        Self::Circle(units(diameter))
    }
}

fn pad_aperture(f: &cad_pcb::Footprint, p: &cad_pcb::Pad, swell: f64) -> Aperture {
    if p.shape == PadShape::Circle {
        return Aperture::circle(p.size[0] + 2. * swell);
    }
    let at = f.pad_position(p);
    Aperture::Polygon(
        route::pad_outline(f, p, swell)
            .into_iter()
            .map(|a| [units(a[0] - at[0]), units(a[1] - at[1])])
            .collect(),
    )
}

fn units(mm: f64) -> i64 {
    (mm * 1_000_000.).round() as i64
}

struct Gerber {
    definitions: String,
    body: String,
    tools: BTreeMap<Aperture, usize>,
    selected: usize,
}

impl Gerber {
    fn new(function: &str, polarity: &str) -> Self {
        Self {
            definitions: format!("%TF.GenerationSoftware,Plonk,Plonk*%\n%TF.FileFunction,{function}*%\n%TF.FilePolarity,{polarity}*%\n%FSLAX46Y46*%\n%MOMM*%\n%LPD*%\n"),
            body: String::new(),tools:BTreeMap::new(),selected:0,
        }
    }

    fn select(&mut self, aperture: &Aperture) {
        let code = if let Some(&id) = self.tools.get(aperture) {
            id
        } else {
            let id = self.tools.len() + 10;
            match aperture {
                Aperture::Circle(diameter) => writeln!(
                    self.definitions,
                    "%ADD{id}C,{:.6}*%",
                    *diameter as f64 / 1e6
                )
                .unwrap(),
                Aperture::Polygon(points) => {
                    write!(self.definitions, "%AMPAD{id}*\n4,1,{}", points.len()).unwrap();
                    for &[x, y] in points.iter().chain(points.first()) {
                        write!(
                            self.definitions,
                            ",{:.6},{:.6}",
                            x as f64 / 1e6,
                            y as f64 / 1e6
                        )
                        .unwrap();
                    }
                    writeln!(self.definitions, ",0*%\n%ADD{id}PAD{id}*%").unwrap();
                }
            }
            self.tools.insert(aperture.clone(), id);
            id
        };
        if self.selected != code {
            writeln!(self.body, "D{code}*").unwrap();
            self.selected = code;
        }
    }

    fn flash(&mut self, aperture: &Aperture, at: Xy) {
        self.select(aperture);
        writeln!(self.body, "X{}Y{}D03*", units(at[0]), units(at[1])).unwrap();
    }

    fn line(&mut self, a: Xy, b: Xy, width: f64) {
        self.select(&Aperture::circle(width));
        writeln!(
            self.body,
            "X{}Y{}D02*\nX{}Y{}D01*",
            units(a[0]),
            units(a[1]),
            units(b[0]),
            units(b[1])
        )
        .unwrap();
    }

    fn finish(mut self) -> String {
        self.definitions.push_str("G01*\n");
        self.definitions.push_str(&self.body);
        self.definitions.push_str("M02*\n");
        self.definitions
    }
}

fn excellon(holes: &[(Xy, f64)]) -> String {
    let mut by_tool = BTreeMap::<i64, Vec<Xy>>::new();
    for &(point, diameter) in holes {
        by_tool.entry(units(diameter)).or_default().push(point);
    }
    let mut text = "M48\n; Plonk drill, absolute mm with explicit decimals\nMETRIC\n".to_owned();
    for (i, d) in by_tool.keys().enumerate() {
        writeln!(text, "T{:02}C{:.6}", i + 1, *d as f64 / 1e6).unwrap();
    }
    text.push_str("%\nG90\nG05\n");
    for (i, points) in by_tool.values().enumerate() {
        writeln!(text, "T{:02}", i + 1).unwrap();
        for &[x, y] in points {
            writeln!(text, "X{x:.6}Y{y:.6}").unwrap();
        }
    }
    text.push_str("M30\n");
    text
}

fn assembly(pcb: &Pcb) -> (String, String) {
    let mut bom = "Comment,Designator,Footprint,LCSC Part #\n".to_owned();
    let mut placement = "Designator,Mid X,Mid Y,Layer,Rotation\n".to_owned();
    let mut groups = BTreeMap::<(&str, &str, &str), Vec<&str>>::new();
    let mut parts: Vec<_> = pcb.footprints.iter().collect();
    parts.sort_by_key(|f| &f.reference);
    for f in parts {
        if !f.pads.iter().any(|p| p.kind != PadKind::Hole) {
            continue;
        }
        let package = f.lib_id.rsplit(':').next().unwrap_or(&f.lib_id);
        groups
            .entry((&f.value, package, &f.lcsc))
            .or_default()
            .push(&f.reference);
        let [x, y] = f.at;
        let layer = if f.side == Side::Top { "Top" } else { "Bottom" };
        let rotation = f.rotation_deg.rem_euclid(360.);
        writeln!(
            placement,
            "{},{x:.6}mm,{y:.6}mm,{layer},{rotation:.3}",
            csv(&f.reference)
        )
        .unwrap();
    }
    for ((value, package, code), refs) in groups {
        writeln!(
            bom,
            "{},{},{},{}",
            csv(value),
            csv(&refs.join(",")),
            csv(package),
            csv(code)
        )
        .unwrap();
    }
    (bom, placement)
}

fn csv(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

// Stored ZIP records avoid a runtime dependency or shell command at export.
fn zip<'a>(files: impl Iterator<Item = (&'a str, &'a [u8])>) -> io::Result<Vec<u8>> {
    let overflow = || io::Error::other("Export is too large for a classic ZIP archive");
    let mut out = Vec::new();
    let mut index = Vec::new();
    let mut count = 0_u16;
    for (name, data) in files {
        let len = u16::try_from(name.len()).map_err(|_| overflow())?;
        let size = u32::try_from(data.len()).map_err(|_| overflow())?;
        let offset = u32::try_from(out.len()).map_err(|_| overflow())?;
        let crc = crc32(data);
        count = count.checked_add(1).ok_or_else(overflow)?;
        u32le(&mut out, 0x0403_4b50);
        header(&mut out, crc, size, len);
        u16le(&mut out, 0);
        out.extend(name.as_bytes());
        out.extend(data);
        u32le(&mut index, 0x0201_4b50);
        u16le(&mut index, 20);
        header(&mut index, crc, size, len);
        for n in [0, 0, 0, 0] {
            u16le(&mut index, n);
        }
        u32le(&mut index, 0);
        u32le(&mut index, offset);
        index.extend(name.as_bytes());
    }
    let offset = u32::try_from(out.len()).map_err(|_| overflow())?;
    let size = u32::try_from(index.len()).map_err(|_| overflow())?;
    out.extend(index);
    u32le(&mut out, 0x0605_4b50);
    for n in [0, 0, count, count] {
        u16le(&mut out, n);
    }
    u32le(&mut out, size);
    u32le(&mut out, offset);
    u16le(&mut out, 0);
    Ok(out)
}
fn header(out: &mut Vec<u8>, crc: u32, size: u32, len: u16) {
    for n in [20, 0, 0, 0, 0x21] {
        u16le(out, n);
    }
    for n in [crc, size, size] {
        u32le(out, n);
    }
    u16le(out, len);
}
fn u16le(out: &mut Vec<u8>, n: u16) {
    out.extend(n.to_le_bytes());
}
fn u32le(out: &mut Vec<u8>, n: u32) {
    out.extend(n.to_le_bytes());
}
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_pcb::{library, NetId, Via};
    use std::collections::BTreeSet;

    fn parse_gerber(text: &str) -> (usize, Vec<Xy>, usize) {
        let mut definitions = BTreeSet::new();
        let mut code = None;
        let mut flashed = Vec::new();
        let mut draws = 0;
        assert_eq!(text.lines().last(), Some("M02*"));
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("%ADD") {
                let length = rest.bytes().take_while(u8::is_ascii_digit).count();
                assert!(definitions.insert(rest[..length].parse::<usize>().unwrap()));
            } else if let Some(rest) = line.strip_prefix('D') {
                let selected = rest.trim_end_matches('*').parse().unwrap();
                assert!(definitions.contains(&selected));
                code = Some(selected);
            } else if let Some(rest) = line.strip_prefix('X') {
                assert!(code.is_some());
                let (x, rest) = rest.split_once('Y').unwrap();
                let (y, op) = rest.split_once('D').unwrap();
                let xy = [x, y].map(|n| n.parse::<i64>().unwrap() as f64 / 1e6);
                match op {
                    "03*" => flashed.push(xy),
                    "01*" => draws += 1,
                    "02*" => {}
                    _ => panic!("unexpected operation {op}"),
                }
            }
        }
        (definitions.len(), flashed, draws)
    }

    fn parse_drill(text: &str) -> (usize, Vec<(Xy, f64)>) {
        assert!(text.starts_with("M48\n") && text.ends_with("M30\n"));
        let mut tools = BTreeMap::new();
        let mut current = None;
        let mut hits = Vec::new();
        for line in text.lines() {
            if let Some(tool) = line.strip_prefix('T') {
                if let Some((id, width)) = tool.split_once('C') {
                    tools.insert(id, width.parse::<f64>().unwrap());
                } else {
                    current = Some(tools[tool]);
                }
            } else if let Some(xy) = line.strip_prefix('X') {
                let (x, y) = xy.split_once('Y').unwrap();
                hits.push(([x, y].map(|n| n.parse().unwrap()), current.unwrap()));
            }
        }
        (tools.len(), hits)
    }

    #[test]
    fn assembly_export_uses_lcsc_from_the_reopened_board() {
        let mut pcb = Pcb::rectangle(40., 30.);
        pcb.footprints.extend([
            library::part("R_0805", "R1", [8., 6.], 0.).unwrap(),
            library::part("R_0805", "R2", [16., 6.], 0.).unwrap(),
        ]);
        pcb.footprints[0].lcsc = "C123".into();
        let mut pcb = cad_pcb::kicad::read(&cad_pcb::kicad::write(&pcb)).unwrap().pcb;

        let out = files(&pcb).unwrap();
        assert!(out.bom.contains("\"R1\",\"R_0805_2012Metric\",\"C123\""));
        assert!(out.bom.contains("\"R2\",\"R_0805_2012Metric\",\"\""));
        pcb.footprints[0].lcsc = "123".into();
        assert_eq!(files(&pcb).unwrap_err(), "LCSC part numbers should be C followed by digits.");
    }

    #[test]
    fn fabrication_geometry_round_trips_with_correct_apertures_flashes_and_holes() {
        let mut pcb = Pcb::rectangle(40., 30.);
        pcb.footprints.extend([
            library::part("R_0805", "R1", [8., 6.], 90.).unwrap(),
            library::part("PinHeader_1x04", "J1", [12., 15.], 0.).unwrap(),
            library::part("MountingHole_M3", "H1", [32., 22.], 0.).unwrap(),
        ]);
        pcb.vias.push(Via {
            at: [28., 10.],
            diameter: 0.6,
            drill: 0.3,
            net: NetId(0),
        });
        let out = files(&pcb).unwrap();
        let layers = &out.fabrication;
        let top = parse_gerber(&layers["board.GTL"]);
        let bottom = parse_gerber(&layers["board.GBL"]);
        let mask = parse_gerber(&layers["board.GTS"]);
        let edge = parse_gerber(&layers["board.GKO"]);
        assert_eq!(
            (
                top.0,
                top.1.len(),
                bottom.0,
                bottom.1.len(),
                mask.1.len(),
                edge.2
            ),
            (4, 7, 3, 5, 7, 4)
        );
        assert_eq!(top.1[0], [8., 5.05]);
        assert_eq!(top.1[1], [8., 6.95]);
        assert_eq!(bottom.1.last(), Some(&[28., 10.]));
        assert_eq!(
            parse_drill(&layers["board-PTH.drl"]),
            (
                2,
                vec![
                    ([28., 10.], 0.3),
                    ([8.19, 15.], 1.),
                    ([10.73, 15.], 1.),
                    ([13.27, 15.], 1.),
                    ([15.81, 15.], 1.)
                ]
            )
        );
        assert_eq!(
            parse_drill(&layers["board-NPTH.drl"]),
            (1, vec![([32., 22.], 3.2)])
        );
        assert!(out
            .placement
            .contains("\"R1\",8.000000mm,6.000000mm,Top,90.000"));
        assert!(!out.bom.contains("H1"));
        let zip = out.gerber_zip().unwrap();
        let mut cursor = 0;
        for (name, data) in &out.fabrication {
            assert_eq!(&zip[cursor..cursor + 4], b"PK\x03\x04");
            let checksum = u32::from_le_bytes(zip[cursor + 14..cursor + 18].try_into().unwrap());
            let size =
                u32::from_le_bytes(zip[cursor + 18..cursor + 22].try_into().unwrap()) as usize;
            let length =
                u16::from_le_bytes(zip[cursor + 26..cursor + 28].try_into().unwrap()) as usize;
            cursor += 30;
            assert_eq!(&zip[cursor..cursor + length], name.as_bytes());
            cursor += length;
            assert_eq!(&zip[cursor..cursor + size], data.as_bytes());
            assert_eq!(checksum, crc32(data.as_bytes()));
            cursor += size;
        }
        assert_eq!(&zip[cursor..cursor + 4], b"PK\x01\x02");
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        if let Some(path) = std::env::var_os("CASCADE_TEST_GERBER_ZIP") {
            fs::write(path, zip).unwrap();
        }
    }
}
