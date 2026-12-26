//! Mechanical features located from a PCB in its current scene placement.
use super::{apply_features, Target};
use crate::board::{self, Frame};
use cad_fit::enclosure::{self, Boss, Cutout};
use cad_fit::Allowance;
use cad_model::{Body, Document, Feature, Motion};
use cad_occt::OcctKernel;
use cad_pcb::{Footprint, Pcb, Side};
use glam::DVec3;

pub(super) struct Panel {
    clearance: f64,
    wall: f64,
    standoff: f64,
    connector: Option<String>,
    opening_gap: f64,
    file: Vec<String>,
    pcb: Option<Pcb>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            clearance: 1.,
            wall: 2.,
            standoff: 7.,
            connector: None,
            opening_gap: 0.5,
            file: Vec::new(),
            pcb: None,
        }
    }
}

impl Panel {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        doc: &mut Document,
        kernel: &OcctKernel,
        target: Option<&Target>,
        boss: Boss,
        allowance: Allowance,
        depth: Option<f64>,
    ) -> Option<Result<String, String>> {
        if doc.pcb().is_empty() {
            return None;
        }
        if self.file != doc.pcb() {
            self.file = doc.pcb().to_vec();
            self.pcb = board::scene_board(doc);
        }
        let target = target.filter(|face| {
            !board::is_board_piece(doc, face.body) && !doc.is_body_locked(face.body)
        });
        egui::CollapsingHeader::new("PCB box links").default_open(true).show(ui, |ui| {
            let Some(pcb) = self.pcb.as_ref() else {
                ui.colored_label(egui::Color32::LIGHT_RED, "The attached PCB could not be read.");
                return None;
            };
            let frame = match board::frame(doc, pcb) {
                Ok(frame) => frame,
                Err(error) => { ui.colored_label(egui::Color32::LIGHT_RED, error); return None; }
            };
            for (name, value, range) in [
                ("Side and top clearance", &mut self.clearance, 0.3..=20.),
                ("Wall thickness", &mut self.wall, 1. ..=10.),
                ("Minimum standoff", &mut self.standoff, 1. ..=40.),
            ] {
                ui.horizontal(|ui| {
                    ui.label(name);
                    ui.add(egui::DragValue::new(value).clamp_range(range).speed(0.1).suffix(" mm"));
                });
            }
            if ui.button("Make box around board").clicked() {
                return Some(make_box(doc, kernel, pcb, &frame, self.clearance, self.wall, self.standoff));
            }
            ui.weak("For bosses, select the inside floor. Screw size and fastening come from Screw bosses.");
            if ui.add_enabled(target.is_some(), egui::Button::new("Add PCB mounting bosses")).clicked() {
                let target = target.unwrap();
                return Some(apply_features(doc, kernel, target.body,
                    mounting_bosses(pcb, &frame, target, boss, allowance),
                    "Added bosses under the PCB mounting holes"));
            }

            let connectors: Vec<_> = pcb.footprints.iter().filter(|fp| is_connector(fp)).collect();
            let current = connectors.iter().copied().find(|fp| Some(&fp.reference) == self.connector.as_ref());
            let selected = current.or_else(|| connectors.first().copied());
            self.connector = selected.map(|fp| fp.reference.clone());
            if let Some(part) = selected {
                egui::ComboBox::from_id_source("pcb-wall-connector")
                    .selected_text(format!("{} · {}", part.reference, part.value)).show_ui(ui, |ui| {
                        for fp in &connectors {
                            ui.selectable_value(&mut self.connector, Some(fp.reference.clone()), format!("{} · {}", fp.reference, fp.value));
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label("Opening clearance");
                    ui.add(egui::DragValue::new(&mut self.opening_gap).clamp_range(0.1..=5.).speed(0.05).suffix(" mm"));
                });
                ui.weak("Select the wall next to the connector’s mating face. Check clearance with the actual plug.");
                if ui.add_enabled(target.is_some(), egui::Button::new("Cut opening for connector")).clicked() {
                    let target = target.unwrap();
                    let fp = connectors.into_iter().find(|fp| Some(&fp.reference) == self.connector.as_ref()).unwrap_or(part);
                    let feature = connector_opening(pcb, &frame, target, fp, self.opening_gap, depth.unwrap_or(target.wall));
                    return Some(apply_features(doc, kernel, target.body, feature.map(|f| vec![f]),
                        &format!("Cut an opening for {}", fp.reference)));
                }
            } else {
                ui.weak("No connector footprints with a 3D envelope were found.");
            }
            None
        }).body_returned.flatten()
    }
}

fn is_connector(fp: &Footprint) -> bool {
    let id = fp.lib_id.to_ascii_lowercase();
    fp.height_mm > 0.
        && board::footprint_corners(fp).is_some()
        && (id.starts_with("connector") || id.contains("usb") || id.contains("barreljack"))
}

fn make_box(
    doc: &mut Document,
    kernel: &OcctKernel,
    pcb: &Pcb,
    frame: &Frame,
    gap: f64,
    wall: f64,
    standoff: f64,
) -> Result<String, String> {
    let (mut lo, mut hi) = pcb.bounds().ok_or("The PCB has no outline.")?;
    let (mut above, mut below): (f64, f64) = (0., 0.);
    for part in &pcb.footprints {
        if part.height_mm <= 0. {
            continue;
        }
        if let Some(corners) = board::footprint_corners(part) {
            for corner in corners {
                lo = std::array::from_fn(|i| lo[i].min(corner[i]));
                hi = std::array::from_fn(|i| hi[i].max(corner[i]));
            }
            match part.side {
                Side::Top => above = above.max(part.height_mm),
                Side::Bottom => below = below.max(part.height_mm),
            }
        }
    }
    let floor = standoff.max(below + gap);
    let outer_low = [lo[0] - gap - wall, lo[1] - gap - wall];
    let size = [
        hi[0] - lo[0] + 2. * (gap + wall),
        hi[1] - lo[1] + 2. * (gap + wall),
        floor + wall + pcb.thickness_mm + above + gap,
    ];
    let origin = frame.at(outer_low, -floor - wall);
    // Build in the board's orientation, including tilted boards.
    let mut pose = frame.motion.placement();
    pose[9..].copy_from_slice(&origin.to_array());
    let start = Body::new([0.; 3], size)?.drawn();
    let shell = start
        .with_feature(Feature::Shell {
            point: [size[0] / 2., size[1] / 2., size[2]],
            normal: [0., 0., 1.],
            thickness: wall,
        })?
        .moved(&Motion::from_placement(pose))?;
    let evaluated = kernel.evaluate(&shell);
    let solid = evaluated.as_ref().as_ref().map_err(|error| error.clone())?;
    if !solid.facts.valid {
        return Err("The generated enclosure is invalid.".into());
    }
    let id = doc.add_all(vec![shell])[0];
    let mut info = doc.body_info(id);
    info.name = "PCB enclosure".into();
    doc.set_body_info(id, info);
    Ok(format!(
        "Made a {:.1} × {:.1} × {:.1} mm box with a {floor:.1} mm standoff gap.",
        size[0], size[1], size[2]
    ))
}

fn offsets(target: &Target, p: DVec3) -> [f64; 2] {
    let offset = p - DVec3::from_array(target.face.centre);
    [
        offset.dot(DVec3::from_array(target.face.u)),
        offset.dot(DVec3::from_array(target.face.v)),
    ]
}

fn mounting_bosses(
    pcb: &Pcb,
    frame: &Frame,
    target: &Target,
    mut boss: Boss,
    allowance: Allowance,
) -> Result<Vec<Feature>, String> {
    let n = DVec3::from_array(target.face.normal);
    let centre = DVec3::from_array(target.face.centre);
    if n.dot(frame.up()) < 1. - 1e-6 {
        return Err("Select the inside floor parallel to and below the PCB.".into());
    }
    let mut features = Vec::new();
    let mut spots: Vec<[f64; 2]> = Vec::new();
    for (hole, diameter) in pcb.mounting_holes() {
        if diameter < boss.screw.diameter() {
            return Err(format!(
                "A {:.2} mm mounting hole is too small for {}.",
                diameter,
                boss.screw.label()
            ));
        }
        let p = frame.at(hole, 0.);
        boss.height = (p - centre).dot(n);
        let spot = offsets(target, p);
        let radius = boss.outside(allowance) / 2.;
        if (0..2).any(|i| spot[i].abs() + radius > target.face.half[i]) {
            return Err(
                "A mounting boss would extend beyond the floor. Increase the box clearance.".into(),
            );
        }
        let collides = pcb
            .footprints
            .iter()
            .filter(|part| part.side == Side::Bottom && part.height_mm > 0.)
            .filter_map(board::footprint_corners)
            .any(|corners| {
                let (lo, hi) = footprint_range(corners);
                (0..2).all(|i| (lo[i] - radius..=hi[i] + radius).contains(&hole[i]))
            });
        if collides
            || spots
                .iter()
                .any(|&other| (spot[0] - other[0]).hypot(spot[1] - other[1]) < 2. * radius)
        {
            return Err("A mounting boss overlaps another boss or an underside component.".into());
        }
        features.extend(enclosure::bosses(&target.face, &[spot], &boss, allowance)?);
        spots.push(spot);
    }
    if features.is_empty() {
        return Err("The PCB has no mounting holes.".into());
    }
    Ok(features)
}

fn footprint_range(points: [[f64; 2]; 4]) -> ([f64; 2], [f64; 2]) {
    (
        std::array::from_fn(|i| points.iter().map(|p| p[i]).fold(f64::INFINITY, f64::min)),
        std::array::from_fn(|i| {
            points
                .iter()
                .map(|p| p[i])
                .fold(f64::NEG_INFINITY, f64::max)
        }),
    )
}

fn connector_opening(
    pcb: &Pcb,
    frame: &Frame,
    target: &Target,
    fp: &Footprint,
    gap: f64,
    depth: f64,
) -> Result<Feature, String> {
    let n = DVec3::from_array(target.face.normal);
    let middle = DVec3::from_array(target.face.centre);
    if n.dot(frame.up()).abs() > 0.05 {
        return Err("Select a side wall next to the connector.".into());
    }
    let corners =
        board::footprint_corners(fp).ok_or("The connector does not have a footprint envelope.")?;
    let heights = match fp.side {
        Side::Top => [pcb.thickness_mm, pcb.thickness_mm + fp.height_mm],
        Side::Bottom => [-fp.height_mm, 0.],
    };
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    let mut reach = f64::INFINITY;
    for z in heights {
        for corner in corners {
            let p = frame.at(corner, z);
            reach = reach.min((p - middle).dot(n).abs());
            let projected = offsets(target, p);
            lo = std::array::from_fn(|i| lo[i].min(projected[i]));
            hi = std::array::from_fn(|i| hi[i].max(projected[i]));
        }
    }
    if reach > depth + 6. {
        return Err(
            "The connector is too far from this wall. Select the adjacent inside wall.".into(),
        );
    }
    if (0..2).any(|i| lo[i] - gap <= -target.face.half[i] || hi[i] + gap >= target.face.half[i]) {
        return Err("The opening and clearance would cross the wall's edge. Increase box clearance or reduce the opening gap.".into());
    }
    let at = std::array::from_fn(|i| (lo[i] + hi[i]) / 2.);
    let size: [f64; 2] = std::array::from_fn(|i| hi[i] - lo[i] + 2. * gap);
    enclosure::cutout(
        &target.face,
        at,
        Cutout::Rectangle {
            width: size[0],
            height: size[1],
        },
        depth + 0.2,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cad_fit::enclosure::{Fastening, Screw};
    use cad_model::{BodyId, FaceId};

    fn volume(doc: &Document, kernel: &crate::test_engine::TestKernel, id: BodyId) -> f64 {
        kernel
            .evaluate(&doc.bodies()[doc.index_of(id).unwrap()])
            .as_ref()
            .as_ref()
            .unwrap()
            .facts
            .volume
    }

    fn face_at(doc: &Document, kernel: &crate::test_engine::TestKernel, id: BodyId, n: DVec3, p: DVec3) -> Target {
        let mesh = kernel.evaluate(&doc.bodies()[doc.index_of(id).unwrap()]);
        let mesh = &mesh.as_ref().as_ref().unwrap().mesh;
        let index = mesh
            .planes
            .iter()
            .position(|plane| {
                plane.is_some_and(|plane| {
                    (DVec3::from_array(plane.normal) - n).length() < 1e-6
                        && (DVec3::from_array(plane.origin) - p).dot(n).abs() < 1e-6
                })
            })
            .unwrap();
        super::super::target(doc, kernel, id, FaceId(index)).unwrap()
    }

    #[test]
    fn a_placed_board_gets_a_fitting_box_bosses_and_connector_opening() {
        let mut pcb = Pcb::rectangle(50., 30.);
        for (name, reference, at) in [
            ("USB_C_Power", "J1", [24., 26.]),
            ("MountingHole_M3", "H1", [5., 5.]),
            ("MountingHole_M3", "H2", [45., 25.]),
        ] {
            pcb.footprints
                .push(cad_pcb::library::part(name, reference, at, 0.).unwrap());
        }
        let kernel = crate::test_engine::kernel();
        let mut doc = Document::default();
        board::import(&mut doc, &kernel, &cad_pcb::kicad::write(&pcb), "example").unwrap();
        let placed = Motion::rotation(2, 38., [0.; 3]).then(&Motion::translation([40., -10., 13.]));
        for id in doc.ids().collect::<Vec<_>>() {
            let body = doc.bodies()[doc.index_of(id).unwrap()]
                .moved(&placed)
                .unwrap();
            doc.modify(id, body).unwrap();
        }
        let pcb = board::scene_board(&doc).unwrap();
        let frame = board::frame(&doc, &pcb).unwrap();
        make_box(&mut doc, &kernel, &pcb, &frame, 1., 2., 7.).unwrap();
        let enclosure = doc.ids().last().unwrap();
        let shell_volume = volume(&doc, &kernel, enclosure);
        let outer = 56. * 36. * 14.9;
        let void = 52. * 32. * 12.9;
        assert!(
            (shell_volume - (outer - void)).abs() < 1e-5,
            "{shell_volume}"
        );
        let floor = face_at(
            &doc,
            &kernel,
            enclosure,
            frame.up(),
            frame.at([25., 15.], -7.),
        );
        let allowance = Allowance {
            tight_below: 0.15,
            loose_above: 0.35,
        };
        let boss = Boss {
            screw: Screw::M3,
            fastening: Fastening::SelfTap,
            height: 0.,
        };
        let features = mounting_bosses(&pcb, &frame, &floor, boss, allowance).unwrap();
        assert_eq!(features.len(), 4);
        apply_features(&mut doc, &kernel, enclosure, Ok(features), "bosses").unwrap();
        let posts = volume(&doc, &kernel, enclosure);
        assert!(posts > shell_volume + 350.);
        let normal = DVec3::from_array(frame.motion.vector([0., -1., 0.]));
        let wall = face_at(&doc, &kernel, enclosure, normal, frame.at([24., 31.], 3.));
        let connector = pcb.footprint("J1").unwrap();
        let cut = connector_opening(&pcb, &frame, &wall, connector, 0.5, 2.).unwrap();
        apply_features(&mut doc, &kernel, enclosure, Ok(vec![cut]), "opening").unwrap();
        let removed = posts - volume(&doc, &kernel, enclosure);
        assert!((removed - 10.2 * 4.3 * 2.).abs() < 1e-5, "{removed}");
        doc.undo();
        assert!((volume(&doc, &kernel, enclosure) - posts).abs() < 1e-5);
        doc.undo();
        assert!((volume(&doc, &kernel, enclosure) - shell_volume).abs() < 1e-5);
    }
}
